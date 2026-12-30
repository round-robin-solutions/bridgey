//! The rules that protect people, checked through the real routes against a real Postgres. `server/accounts/test.sh`
//! starts a throwaway one and runs these. Every test has its own database.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use axum::routing::any;
use axum::{Json, Router};
use bridgey_accounts::api::{self, App};
use bridgey_accounts::config::SignIn;
use bridgey_accounts::limits::PerAddress;
use bridgey_accounts::signin::Scope;
use bridgey_accounts::token::Verifier;
use bridgey_accounts::{encode, store, unix_ms, upkeep};
use http_body_util::BodyExt;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const AUDIENCE: &str = "https://accounts.example.test";
const INTERNAL: &str = "internal-token-for-tests-0123456789";

// region Stand-ins

fn ed25519() -> Ed25519KeyPair {
    let mut seed = [0u8; 32];
    SystemRandom::new().fill(&mut seed).unwrap();
    Ed25519KeyPair::from_seed_unchecked(&seed).unwrap()
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await });
    base
}

/// A realm of the sign-in service: its key set, and the tokens it issues.
struct Realm {
    key: Ed25519KeyPair,
    issuer: String,
    jwks_url: String,
}

impl Realm {
    async fn new(issuer: &str) -> Realm {
        let key = ed25519();
        let set = json!({ "keys": [{ "kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "kid": "k1", "x": encode(key.public_key().as_ref()) }] });
        let base = serve(Router::new().route("/jwks", any(move || async move { Json(set) }))).await;
        Realm { key, issuer: issuer.into(), jwks_url: format!("{base}/jwks") }
    }

    fn claims(&self, subject: &str) -> Value {
        let now = unix_ms() / 1_000;
        json!({ "iss": self.issuer, "aud": [AUDIENCE, format!("{}/oauth2/userinfo", self.issuer)], "sub": subject, "azp": "phone", "client_id": "phone", "sid": "this sign-in", "signed_in_at": now, "iat": now, "exp": now + 300 })
    }

    fn sign(&self, header: Value, claims: &Value) -> String {
        let signed = format!("{}.{}", encode(header.to_string().as_bytes()), encode(claims.to_string().as_bytes()));
        format!("{signed}.{}", encode(self.key.sign(signed.as_bytes()).as_ref()))
    }

    fn token(&self, subject: &str) -> String {
        self.sign(header(), &self.claims(subject))
    }

    /// The token of another device of the same person, signed in some minutes ago and refreshed since.
    fn signed_in(&self, subject: &str, minutes_ago: i64) -> String {
        let mut claims = self.claims(subject);
        claims["sid"] = json!(format!("signed in {minutes_ago} minutes ago"));
        claims["signed_in_at"] = json!(unix_ms() / 1_000 - minutes_ago * 60);
        self.sign(header(), &claims)
    }
}

fn header() -> Value {
    json!({ "typ": "at+jwt", "alg": "EdDSA", "kid": "k1" })
}

struct Service {
    app: Arc<App>,
    realm: Realm,
}

impl Service {
    async fn start() -> Service {
        Service::with(10_000, false).await
    }

    async fn with(requests_per_minute: u32, trust_proxy: bool) -> Service {
        let base = std::env::var("BRIDGEY_ACCOUNTS_TEST_DATABASE_URL").expect("BRIDGEY_ACCOUNTS_TEST_DATABASE_URL: run server/accounts/test.sh");
        let mut name = [0u8; 8];
        SystemRandom::new().fill(&mut name).unwrap();
        let name = format!("test_{}", name.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let admin = store::pool(&base, 1).unwrap().get().await.expect("the test Postgres answers");
        admin.batch_execute(&format!("create database {name}")).await.unwrap();
        let (server, _) = base.rsplit_once('/').unwrap();
        let pool = store::pool(&format!("{server}/{name}"), 4).unwrap();
        store::migrate(&mut *pool.get().await.unwrap()).await.unwrap();
        let realm = Realm::new("https://bridgey.example.test/api/auth").await;
        let verifier = Verifier::new(&realm.issuer, AUDIENCE, &["phone".into(), "desktop".into()], &realm.jwks_url);
        Service { app: Arc::new(App { pool, verifier, addresses: PerAddress::new(requests_per_minute), trust_proxy, internal_token: Some(INTERNAL.into()) }), realm }
    }

    async fn sql(&self, text: &str) {
        self.app.pool.get().await.unwrap().batch_execute(text).await.unwrap();
    }

    async fn count(&self, query: &str) -> i64 {
        self.app.pool.get().await.unwrap().query_one(query, &[]).await.unwrap().get(0)
    }

    async fn raw(&self, request: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Value) {
        let (parts, body) = api::public(self.app.clone()).oneshot(request).await.unwrap().into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        (parts.status, parts.headers, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn call(&self, method: &str, path: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = request(method, path, token).body(body.map_or_else(Body::empty, |b| Body::from(b.to_string()))).unwrap();
        let (status, _, value) = self.raw(request).await;
        (status, value)
    }

    /// A call signed by a device's write key.
    async fn signed(&self, method: &str, path: &str, token: &str, device: &Device, body: Option<Value>) -> (StatusCode, Value) {
        let text = body.map_or_else(String::new, |b| b.to_string());
        let request = request(method, path, token)
            .header("bridgey-writer", device.public())
            .header("bridgey-signature", device.sign_bytes(&format!("bridgey-accounts-call-v1\n{method} {path}\n{text}")))
            .body(Body::from(text))
            .unwrap();
        let (status, _, value) = self.raw(request).await;
        (status, value)
    }

    async fn write(&self, token: &str, device: &Device, body: &Value) -> (StatusCode, Value) {
        let text = body.to_string();
        let request = request("PUT", "/v1/box", token)
            .header("bridgey-writer", device.public())
            .header("bridgey-signature", device.sign(&text))
            .body(Body::from(text))
            .unwrap();
        let (status, _, value) = self.raw(request).await;
        (status, value)
    }

    /// Makes the first box, and returns its revision.
    async fn first_box(&self, token: &str, devices: &[&Device]) -> String {
        let (status, value) = self.write(token, devices[0], &content(None, b"first", devices)).await;
        assert_eq!(status, 200, "{value}");
        value["revision"].as_str().unwrap().into()
    }

    async fn internal(&self, subject: &str, token: &str) -> StatusCode {
        let request = Request::delete(format!("/internal/v1/accounts/{subject}")).header("authorization", format!("Bearer {token}")).body(Body::empty()).unwrap();
        api::internal(self.app.clone()).oneshot(request).await.unwrap().status()
    }
}

fn request(method: &str, path: &str, token: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .extension(ConnectInfo(SocketAddr::from(([203, 0, 113, 7], 40_000))))
        .header("authorization", format!("Bearer {token}"))
}

enum Device {
    P256(EcdsaKeyPair),
    Ed25519(Ed25519KeyPair),
}

impl Device {
    fn new() -> Device {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        Device::P256(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng).unwrap())
    }

    fn recovery() -> Device {
        Device::Ed25519(ed25519())
    }

    fn public(&self) -> String {
        match self {
            Device::P256(k) => encode(k.public_key().as_ref()),
            Device::Ed25519(k) => encode(k.public_key().as_ref()),
        }
    }

    fn sign(&self, body: &str) -> String {
        self.sign_bytes(&format!("bridgey-accounts-write-v1\n{body}"))
    }

    fn sign_bytes(&self, message: &str) -> String {
        match self {
            Device::P256(k) => encode(k.sign(&SystemRandom::new(), message.as_bytes()).unwrap().as_ref()),
            Device::Ed25519(k) => encode(k.sign(message.as_bytes()).as_ref()),
        }
    }
}

fn content(previous: Option<&str>, body: &[u8], writers: &[&Device]) -> Value {
    json!({ "previous": previous, "box": encode(body), "writers": writers.iter().map(|d| d.public()).collect::<Vec<_>>(), "recoveryWriter": null })
}

// endregion

// region Writing

#[tokio::test]
async fn of_two_writes_at_once_only_one_lands() {
    let s = Service::start().await;
    let token = s.realm.token("anna");
    let (phone, mac) = (Device::new(), Device::new());
    let first = s.first_box(&token, &[&phone, &mac]).await;
    let (from_phone, from_mac) = (content(Some(&first), b"phone", &[&phone, &mac]), content(Some(&first), b"mac", &[&phone, &mac]));
    let (a, b) = tokio::join!(s.write(&token, &phone, &from_phone), s.write(&token, &mac, &from_mac));
    let (winner, body, loser) = if a.0 == 200 { (a.1, "phone", b) } else { (b.1, "mac", a) };
    assert_eq!((loser.0.as_u16(), loser.1), (412, json!({ "error": "changed" })));
    let (status, now) = s.call("GET", "/v1/box", &token, None).await;
    assert_eq!(status, 200);
    assert_eq!(now["revision"], winner["revision"]);
    assert_eq!(now["box"], encode(body.as_bytes()));
    // Making a "first" box never replaces one that is there.
    assert_eq!(s.write(&token, &phone, &content(None, b"again", &[&phone])).await.0, 412);
    // Two devices turning accounts on at once: one box, not two.
    let ben = s.realm.token("ben");
    let (one, two) = (content(None, b"phone", &[&phone]), content(None, b"mac", &[&mac]));
    let (a, b) = tokio::join!(s.write(&ben, &phone, &one), s.write(&ben, &mac, &two));
    let mut both = [a.0.as_u16(), b.0.as_u16()];
    both.sort();
    assert_eq!(both, [200, 412]);
}

#[tokio::test]
async fn only_a_listed_key_writes_and_a_removed_one_stops() {
    let s = Service::start().await;
    let token = s.realm.token("anna");
    let (phone, mac, thief, recovery) = (Device::new(), Device::new(), Device::new(), Device::recovery());
    let mut first = content(None, b"first", &[&phone, &mac]);
    first["recoveryWriter"] = json!(recovery.public());
    // The first box is signed by one of its own keys.
    assert_eq!(s.write(&token, &thief, &first).await.0, 403);
    let first = s.write(&token, &phone, &first).await.1["revision"].as_str().unwrap().to_string();

    // Someone with the password, but no listed device, cannot add themselves or change anything.
    let add = content(Some(&first), b"mine", &[&phone, &mac, &thief]);
    assert_eq!(s.write(&token, &thief, &add).await, (StatusCode::FORBIDDEN, json!({ "error": "not_a_writer" })));
    // Naming a listed key without its signature, and changing a signed request, both fail.
    for (signed, sent) in [("something else".to_string(), add.to_string()), (add.to_string(), add.to_string().replace(&encode(b"mine"), &encode(b"evil")))] {
        let forged = request("PUT", "/v1/box", &token).header("bridgey-writer", phone.public()).header("bridgey-signature", phone.sign(&signed)).body(Body::from(sent)).unwrap();
        assert_eq!(s.raw(forged).await.0, 403);
    }

    // The phone removes the Mac: the Mac is told so, even with the newest revision.
    let second = s.write(&token, &phone, &json!({ "previous": first, "box": encode(b"second"), "writers": [phone.public()], "recoveryWriter": recovery.public() })).await.1;
    let second = second["revision"].as_str().unwrap();
    assert_eq!(s.write(&token, &mac, &content(Some(second), b"back", &[&mac])).await, (StatusCode::FORBIDDEN, json!({ "error": "not_a_writer" })));
    // The recovery key still writes.
    assert_eq!(s.write(&token, &recovery, &content(Some(second), b"clean", &[&mac])).await.0, 200);
    assert_eq!(s.write(&token, &phone, &content(Some(second), b"late", &[&phone])).await.0, 403);
}

#[tokio::test]
async fn a_listed_device_cannot_lock_the_recovery_key_out() {
    let s = Service::start().await;
    let token = s.realm.token("anna");
    let (phone, stolen, recovery, theirs) = (Device::new(), Device::new(), Device::recovery(), Device::recovery());
    let body = |previous: Option<&str>, writers: &[&Device], key: Option<&Device>| {
        let mut body = content(previous, b"box", writers);
        body["recoveryWriter"] = json!(key.map(|k| k.public()));
        body
    };
    let revision = |written: (StatusCode, Value)| {
        assert_eq!(written.0, 200, "{}", written.1);
        written.1["revision"].as_str().unwrap().to_string()
    };
    // A list that began without a recovery key gets one from a listed device.
    let first = revision(s.write(&token, &phone, &body(None, &[&phone, &stolen], None)).await);
    let now = revision(s.write(&token, &phone, &body(Some(&first), &[&phone, &stolen], Some(&recovery))).await);

    // From then on a listed device can neither drop it, replace it, nor make a device of it.
    let refused = (StatusCode::FORBIDDEN, json!({ "error": "recovery_key_only" }));
    assert_eq!(s.write(&token, &stolen, &body(Some(&now), &[&stolen], None)).await, refused);
    assert_eq!(s.write(&token, &stolen, &body(Some(&now), &[&stolen], Some(&theirs))).await, refused);
    assert_eq!(s.write(&token, &stolen, &body(Some(&now), &[&stolen, &recovery], Some(&theirs))).await, refused);
    assert_eq!(s.call("GET", "/v1/box", &token, None).await.1["revision"], now, "nothing was written");
    // A device that is only behind hears that, and one that keeps the key writes as before.
    assert_eq!(s.write(&token, &phone, &body(Some(&first), &[&phone], None)).await.0, 412);
    let now = revision(s.write(&token, &stolen, &body(Some(&now), &[&stolen], Some(&recovery))).await);

    // So the recovery key always has the last word, and may name the next one.
    let now = revision(s.write(&token, &recovery, &body(Some(&now), &[&phone], Some(&theirs))).await);
    assert_eq!(s.write(&token, &recovery, &body(Some(&now), &[&phone], Some(&recovery))).await.1["error"], "not_a_writer");

    // Started again without the old key: delete, signed, and then a first box. The old key can still bring the old one back.
    assert_eq!(s.signed("DELETE", "/v1/account", &token, &phone, Some(json!({ "revision": now }))).await.0, 204);
    s.sql("update deletion set deleted_at = deleted_at - interval '2 minutes'").await;
    revision(s.write(&token, &phone, &body(None, &[&phone], Some(&recovery))).await);
    assert_eq!(s.signed("POST", &format!("/v1/box/deleted/{now}/restore"), &token, &theirs, None).await.0, 200);
}

#[tokio::test]
async fn size_device_and_hourly_limits() {
    let s = Service::start().await;
    let token = s.realm.token("anna");
    let phone = Device::new();
    let others: Vec<Device> = (0..20).map(|_| Device::new()).collect();
    let all: Vec<&Device> = std::iter::once(&phone).chain(&others).collect();
    let full = vec![7u8; store::MAX_BOX];
    assert_eq!(s.write(&token, &phone, &content(None, &[full.clone(), vec![7]].concat(), &all[..20])).await.0, 413);
    assert_eq!(s.write(&token, &phone, &content(None, &full, &all)).await.0, 413, "21 devices");
    assert_eq!(s.write(&token, &phone, &content(None, &full, &[&phone, &phone])).await.0, 400, "the same key twice");
    assert_eq!(s.write(&token, &phone, &content(None, &full, &[])).await.0, 400, "nobody could write");
    let mut most = content(None, &full, &all[..20]);
    most["recoveryWriter"] = json!(others[19].public());
    let (status, value) = s.write(&token, &phone, &most).await;
    assert_eq!(status, 200, "a full box, 20 devices and a recovery key fit: {value}");

    // 59 more this hour are allowed, the 61st is not, and a refused write changes nothing.
    s.sql("insert into recent_use (subject, kind, at) select 'anna', 'write', now() - interval '30 minutes' from generate_series(1, 58)").await;
    let mut next = content(value["revision"].as_str(), b"sixtieth", &[&phone]);
    next["recoveryWriter"] = most["recoveryWriter"].clone();
    let (status, sixtieth) = s.write(&token, &phone, &next).await;
    assert_eq!(status, 200);
    let mut more = content(sixtieth["revision"].as_str(), b"more", &[&phone]);
    more["recoveryWriter"] = most["recoveryWriter"].clone();
    let text = more.to_string();
    let request = request("PUT", "/v1/box", &token).header("bridgey-writer", phone.public()).header("bridgey-signature", phone.sign(&text)).body(Body::from(text)).unwrap();
    let (status, headers, _) = s.raw(request).await;
    assert_eq!(status, 429);
    let wait: i64 = headers["retry-after"].to_str().unwrap().parse().unwrap();
    assert!((1_700..=1_800).contains(&wait), "{wait}");
    assert_eq!(s.call("GET", "/v1/box", &token, None).await.1["revision"], sixtieth["revision"]);
    s.sql("update recent_use set at = at - interval '31 minutes'").await;
    assert_eq!(s.write(&token, &phone, &more).await.0, 200);
}

#[tokio::test]
async fn the_last_five_and_one_a_day_for_thirty_days() {
    let s = Service::start().await;
    let token = s.realm.token("anna");
    let phone = Device::new();
    let mut revision: Option<String> = None;
    let mut n = 0u8;
    // Three boxes two days ago, two yesterday and six today. Each box holds its own number.
    for (days_ago, boxes) in [(2, 3), (1, 2), (0, 6)] {
        for _ in 0..boxes {
            n += 1;
            let (status, value) = s.write(&token, &phone, &content(revision.as_deref(), &[n], &[&phone])).await;
            assert_eq!(status, 200, "{value}");
            revision = Some(value["revision"].as_str().unwrap().into());
            s.sql(&format!(
                "update box_version set written_at = (date_trunc('day', now() at time zone 'UTC') at time zone 'UTC') - interval '{days_ago} days' where position = {n}"
            ))
            .await;
        }
    }
    let revision = revision.unwrap();
    let held = |export: Value| export["boxes"].as_array().unwrap().iter().map(|b| b["box"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let numbers = |list: &[u8]| list.iter().map(|n| encode(&[*n])).collect::<Vec<_>>();
    // Six quick changes today did not push out yesterday's last box or the one from the day before.
    assert_eq!(held(s.call("GET", "/v1/export", &token, None).await.1), numbers(&[11, 10, 9, 8, 7, 5, 3]));
    let list = s.call("GET", "/v1/box/versions", &token, None).await.1["versions"].as_array().unwrap().clone();
    assert_eq!((list.len(), &list[0]["revision"]), (7, &json!(revision)));
    let oldest = format!("/v1/box/versions/{}", list[6]["revision"].as_str().unwrap());
    assert_eq!(s.call("GET", &oldest, &token, None).await.1["box"], encode(&[3]));

    // A full box on each of 25 days before that is more than 1 MB: the oldest go, never the newer ones.
    s.sql(
        "insert into box_version (revision, subject, position, body, written_at, replaced_at)
         select substring(sha256(d::text::bytea) for 16), 'anna', -d, convert_to(repeat('x', 65536), 'UTF8'), now() - (d + 2) * interval '1 day', now() - (d + 1) * interval '1 day'
         from generate_series(1, 25) d",
    )
    .await;
    let (status, twelfth) = s.write(&token, &phone, &content(Some(&revision), &[12], &[&phone])).await;
    assert_eq!(status, 200);
    let boxes = held(s.call("GET", "/v1/export", &token, None).await.1);
    assert_eq!(boxes[..7], numbers(&[12, 11, 10, 9, 8, 5, 3]));
    assert_eq!(boxes.len(), 7 + 15);
    assert_eq!(s.count("select -min(position) from box_version").await, 15);
    assert!(s.count("select sum(octet_length(body))::bigint from box_version").await <= 1024 * 1024);

    // Each goes 30 days after it was replaced; the current box stays however old it is.
    s.sql("update box_version set written_at = written_at - interval '1 year', replaced_at = now() - interval '29 days 23 hours'").await;
    s.sql("update box_version set replaced_at = null where position = 12").await;
    upkeep::tidy(&*s.app.client().await.unwrap()).await.unwrap();
    assert_eq!(s.count("select count(*) from box_version").await, 22);
    s.sql("update box_version set replaced_at = replaced_at - interval '1 hour'").await;
    upkeep::tidy(&*s.app.client().await.unwrap()).await.unwrap();
    assert_eq!(s.count("select count(*) from box_version").await, 1);
    assert_eq!(s.call("GET", "/v1/box", &token, None).await.1["revision"], twelfth["revision"]);

    // Deleting takes the daily boxes too.
    s.sql("insert into box_version (revision, subject, position, body, written_at, replaced_at) select substring(sha256('old') for 16), 'anna', 1, 'old', now() - interval '9 days', now() - interval '8 days'").await;
    assert_eq!(s.call("DELETE", "/v1/account", &token, None).await.0, 204);
    assert_eq!(s.count("select count(*) from box_version").await, 0);
}

// endregion

// region Approvals

#[tokio::test]
async fn approvals_introduce_and_add_nobody() {
    let s = Service::start().await;
    let token = s.realm.token("anna");
    let offer = json!({ "offer": encode(b"find me") });
    assert_eq!(s.call("POST", "/v1/approvals", &token, Some(offer.clone())).await, (StatusCode::NOT_FOUND, json!({ "error": "no_box" })));
    let phone = Device::new();
    s.first_box(&token, &[&phone]).await;
    let before = s.call("GET", "/v1/box", &token, None).await.1;

    let (status, asked) = s.call("POST", "/v1/approvals", &token, Some(offer.clone())).await;
    assert_eq!(status, 201);
    let path = format!("/v1/approvals/{}", asked["id"].as_str().unwrap());
    assert_eq!(s.call("POST", "/v1/approvals", &token, Some(offer.clone())).await.0, 409, "one at a time");
    assert_eq!(s.signed("GET", "/v1/approvals", &token, &phone, None).await.1["approvals"][0]["offer"], offer["offer"]);
    let reply = json!({ "reply": encode(b"here I am") });
    assert_eq!(s.signed("POST", &format!("{path}/answer"), &token, &phone, Some(reply.clone())).await.0, 204);
    let seen = s.call("GET", &path, &token, None).await.1;
    assert_eq!((&seen["state"], &seen["reply"]), (&json!("answered"), &reply["reply"]));
    assert_eq!(s.signed("POST", &format!("{path}/decline"), &token, &phone, None).await.0, 409, "an answer is final");
    assert_eq!(s.call("GET", "/v1/box", &token, None).await.1, before, "the service added nobody");

    // Gone after 15 minutes, even before the clean-up runs.
    let life = asked["expiresAt"].as_i64().unwrap() - unix_ms();
    assert!((14 * 60_000..=15 * 60_000 + 5_000).contains(&life), "{life}");
    let (_, second) = s.call("POST", "/v1/approvals", &token, Some(offer.clone())).await;
    s.sql("update approval set expires_at = now()").await;
    let second = format!("/v1/approvals/{}", second["id"].as_str().unwrap());
    assert_eq!(s.call("GET", &second, &token, None).await.0, 404);
    assert_eq!(s.signed("POST", &format!("{second}/answer"), &token, &phone, Some(reply)).await.0, 404);

    // Five an hour, cancelled ones included.
    for _ in 3..=5 {
        let (status, asked) = s.call("POST", "/v1/approvals", &token, Some(offer.clone())).await;
        assert_eq!(status, 201);
        assert_eq!(s.call("DELETE", &format!("/v1/approvals/{}", asked["id"].as_str().unwrap()), &token, None).await.0, 204);
    }
    assert_eq!(s.call("POST", "/v1/approvals", &token, Some(offer)).await, (StatusCode::TOO_MANY_REQUESTS, json!({ "error": "slow_down" })));
}

#[tokio::test]
async fn not_me_blocks_for_a_day() {
    let s = Service::start().await;
    let token = s.realm.token("anna");
    let phone = Device::new();
    s.first_box(&token, &[&phone]).await;
    let offer = json!({ "offer": encode(b"let me in") });
    let id = s.call("POST", "/v1/approvals", &token, Some(offer.clone())).await.1["id"].as_str().unwrap().to_string();
    assert_eq!(s.signed("POST", &format!("/v1/approvals/{id}/decline"), &token, &phone, None).await.0, 204);
    assert_eq!(s.call("GET", &format!("/v1/approvals/{id}"), &token, None).await.1["state"], "declined");
    let blocked = (StatusCode::FORBIDDEN, json!({ "error": "approvals_blocked" }));
    assert_eq!(s.call("POST", "/v1/approvals", &token, Some(offer.clone())).await, blocked);
    s.sql("update account set approvals_blocked_until = approvals_blocked_until - interval '23 hours 59 minutes'").await;
    assert_eq!(s.call("POST", "/v1/approvals", &token, Some(offer.clone())).await, blocked);
    s.sql("update account set approvals_blocked_until = approvals_blocked_until - interval '1 minute'").await;
    assert_eq!(s.call("POST", "/v1/approvals", &token, Some(offer)).await.0, 201);
}

// endregion

// region Who is asking

#[tokio::test]
async fn tokens_for_anything_else_are_refused_alike() {
    let s = Service::start().await;
    s.first_box(&s.realm.token("anna"), &[&Device::new()]).await;
    let other = Realm::new("https://other.example.test/api/auth").await;
    let now = unix_ms() / 1_000;
    let with = |field: &str, value: Value| {
        let mut claims = s.realm.claims("anna");
        claims[field] = value;
        s.realm.sign(header(), &claims)
    };
    let without = |field: &str| {
        let mut claims = s.realm.claims("anna");
        claims.as_object_mut().unwrap().remove(field);
        s.realm.sign(header(), &claims)
    };
    let headed = |header: Value| s.realm.sign(header, &s.realm.claims("anna"));
    let good = s.realm.token("anna");
    let (signed, _) = good.rsplit_once('.').unwrap();
    let mut someone_else: Vec<&str> = good.split('.').collect();
    let changed = encode(s.realm.claims("ben").to_string().as_bytes());
    someone_else[1] = &changed;
    let cases = [
        ("no token", String::new()),
        ("not a token", "anna@example.test".into()),
        ("another realm", other.token("anna")),
        ("another realm's key under our issuer", other.sign(header(), &s.realm.claims("anna"))),
        ("our key, another issuer", with("iss", json!(other.issuer))),
        ("another service", with("aud", json!("https://api.example.test"))),
        ("another app of the realm", with("client_id", json!("other-app"))),
        ("another app under its other name", with("azp", json!("other-app"))),
        ("expired", with("exp", json!(now - 6))),
        ("no expiry", without("exp")),
        ("no sign-in", without("sid")),
        ("from the future", with("iat", json!(now + 60))),
        ("an ID token", headed(json!({ "alg": "EdDSA", "kid": "k1" }))),
        ("a logout token", headed(json!({ "typ": "logout+jwt", "alg": "EdDSA", "kid": "k1" }))),
        ("no algorithm", headed(json!({ "typ": "at+jwt", "alg": "none", "kid": "k1" }))),
        ("another algorithm", headed(json!({ "typ": "at+jwt", "alg": "HS256", "kid": "k1" }))),
        ("an unknown key", headed(json!({ "typ": "at+jwt", "alg": "EdDSA", "kid": "k2" }))),
        ("no signature", format!("{signed}.")),
        ("the person changed after signing", someone_else.join(".")),
        ("an odd subject", with("sub", json!("../anna"))),
    ];
    for (case, token) in cases {
        for (method, path) in [("GET", "/v1/box"), ("GET", "/v1/export"), ("DELETE", "/v1/account")] {
            assert_eq!(s.call(method, path, &token, None).await, (StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })), "{case}: {method} {path}");
        }
    }
    assert_eq!(s.call("GET", "/v1/box", &good, None).await.0, 200, "nothing above touched the box");
}

#[tokio::test]
async fn one_person_never_reaches_another() {
    let s = Service::start().await;
    let (anna, ben) = (s.realm.token("anna"), s.realm.token("ben"));
    let (phone, thief) = (Device::new(), Device::new());
    let revision = s.first_box(&anna, &[&phone]).await;
    s.first_box(&ben, &[&thief]).await;
    let id = s.call("POST", "/v1/approvals", &anna, Some(json!({ "offer": encode(b"offer") }))).await.1["id"].as_str().unwrap().to_string();
    // Ben knows every ID of Anna's, and still gets what he would get for one that does not exist.
    let nothing = (StatusCode::NOT_FOUND, json!({ "error": "not_found" }));
    let unknown = encode(&[0u8; 16]);
    for id in [&id, &unknown] {
        assert_eq!(s.call("GET", &format!("/v1/approvals/{id}"), &ben, None).await, nothing);
        assert_eq!(s.signed("POST", &format!("/v1/approvals/{id}/answer"), &ben, &thief, Some(json!({ "reply": encode(b"me") }))).await, nothing);
        assert_eq!(s.signed("POST", &format!("/v1/approvals/{id}/decline"), &ben, &thief, None).await, nothing);
        assert_eq!(s.call("DELETE", &format!("/v1/approvals/{id}"), &ben, None).await.0, 204);
    }
    for revision in [&revision, &unknown] {
        assert_eq!(s.call("GET", &format!("/v1/box/versions/{revision}"), &ben, None).await, nothing);
        assert_eq!(s.signed("POST", &format!("/v1/box/deleted/{revision}/restore"), &ben, &thief, None).await, nothing);
    }
    assert_eq!(s.write(&ben, &thief, &content(Some(&revision), b"over", &[&thief])).await.0, 412);
    assert!(!s.call("GET", "/v1/export", &ben, None).await.1.to_string().contains(&revision));
    assert_eq!(s.call("DELETE", "/v1/account", &ben, None).await.0, 204);
    assert_eq!(s.call("GET", "/v1/box", &anna, None).await.1["revision"], revision);
    assert_eq!(s.call("GET", &format!("/v1/approvals/{id}"), &anna, None).await.1["state"], "waiting");
}

#[tokio::test]
async fn nobody_learns_whether_an_account_exists() {
    let s = Service::start().await;
    s.first_box(&s.realm.token("anna"), &[&Device::new()]).await;
    // Without a valid token, someone with an account and someone without look the same, headers included.
    let stranger = Realm::new("https://bridgey.example.test/api/auth").await;
    let mut answers = Vec::new();
    for subject in ["anna", "nobody"] {
        for (method, path) in [("GET", "/v1/box"), ("POST", "/v1/approvals"), ("GET", "/v1/export"), ("DELETE", "/v1/account")] {
            answers.push((path, method, s.raw(request(method, path, &stranger.token(subject)).body(Body::empty()).unwrap()).await));
        }
    }
    let (known, unknown) = answers.split_at(4);
    assert_eq!(known, unknown);
    assert!(known.iter().all(|(_, _, (status, _, _))| *status == 401));
    // The sign-in service's deletion does not say either, and needs its own token.
    assert_eq!(s.internal("anna", "a wrong token, long enough to be real").await, 401);
    assert_eq!(s.internal("anna", &s.realm.token("anna")).await, 401);
    assert_eq!(s.count("select count(*) from account").await, 1);
    assert_eq!((s.internal("anna", INTERNAL).await, s.internal("nobody", INTERNAL).await), (StatusCode::NO_CONTENT, StatusCode::NO_CONTENT));
    // The internal route is not on the public port.
    assert_eq!(s.call("DELETE", "/internal/v1/accounts/anna", INTERNAL, None).await.0, 404);
}

#[tokio::test]
async fn each_address_has_a_limit_it_cannot_choose() {
    let s = Service::with(20, true).await;
    let from = |peer: [u8; 4], claimed: &str| {
        Request::get("/v1/box").extension(ConnectInfo(SocketAddr::from((peer, 1)))).header("x-real-ip", claimed.to_string()).body(Body::empty()).unwrap()
    };
    // A wrong token costs six, so four of them use up twenty.
    for _ in 0..4 {
        assert_eq!(s.raw(from([10, 0, 0, 2], "203.0.113.1")).await.0, 401);
    }
    let (status, headers, _) = s.raw(from([10, 0, 0, 2], "203.0.113.1")).await;
    assert_eq!(status, 429);
    assert!(headers.contains_key("retry-after"));
    assert_eq!(s.raw(from([10, 0, 0, 2], "203.0.113.2")).await.0, 401, "another address behind the proxy");
    // Reaching the port directly, a made-up header does not buy a new allowance.
    for n in 0..4 {
        assert_eq!(s.raw(from([198, 51, 100, 7], &format!("203.0.113.{}", 10 + n))).await.0, 401);
    }
    assert_eq!(s.raw(from([198, 51, 100, 7], "203.0.113.99")).await.0, 429);
}

// endregion

// region Deleting

#[tokio::test]
async fn deletion_leaves_nothing_and_cannot_be_undone_by_an_old_token() {
    let s = Service::start().await;
    let phone = Device::new();
    let mut claims = s.realm.claims("anna-0123456789");
    claims["iat"] = json!(unix_ms() / 1_000 - 60);
    let old = s.realm.sign(header(), &claims);
    let first = s.first_box(&old, &[&phone]).await;
    s.write(&old, &phone, &content(Some(&first), b"second", &[&phone])).await;
    s.call("POST", "/v1/approvals", &old, Some(json!({ "offer": encode(b"offer") }))).await;
    let held = s.call("GET", "/v1/export", &old, None).await.1;
    assert_eq!((held["boxes"].as_array().unwrap().len(), held["approvals"].as_array().unwrap().len(), held["writers"].as_array().unwrap().len()), (2, 1, 1));

    // A deleted box that is still kept goes with the account as well.
    assert_eq!(s.call("DELETE", "/v1/account", &old, None).await.0, 204);
    assert_eq!(s.call("GET", "/v1/box", &old, None).await.0, 410);
    s.sql("update deletion set deleted_at = deleted_at - interval '2 minutes'").await;
    s.first_box(&old, &[&phone]).await;

    // A write in flight and the deletion: whichever comes first, nothing is left.
    let late = content(None, b"late", &[&phone]);
    let (deleted, _) = tokio::join!(s.internal("anna-0123456789", INTERNAL), s.write(&old, &phone, &late));
    assert_eq!(deleted, 204);
    let client = s.app.client().await.unwrap();
    for table in client.query("select table_name::text from information_schema.tables where table_schema = 'public'", &[]).await.unwrap() {
        let table: String = table.get(0);
        let rows: i64 = client.query_one(&format!("select count(*) from {table}"), &[]).await.unwrap().get(0);
        if table != "schema_migration" {
            assert_eq!(rows, i64::from(table == "deletion"), "{table}");
        }
    }
    let named: i64 = client.query_one("select count(*) from deletion d where d::text like '%anna-0123456789%'", &[]).await.unwrap().get(0);
    assert_eq!(named, 0, "the deletion record does not name the person");

    let gone = (StatusCode::GONE, json!({ "error": "deleted" }));
    assert_eq!(s.write(&old, &phone, &late).await, gone);
    assert_eq!(s.call("GET", "/v1/box", &old, None).await, gone);
    // Signing in again later starts fresh.
    s.sql("update deletion set deleted_at = deleted_at - interval '2 minutes'").await;
    let fresh = s.realm.token("anna-0123456789");
    assert_eq!(s.call("GET", "/v1/box/deleted", &fresh, None).await.1, json!({ "boxes": [] }));
    assert_eq!(s.call("GET", "/v1/box", &fresh, None).await, (StatusCode::NOT_FOUND, json!({ "error": "no_box" })));
    assert_eq!(s.write(&fresh, &phone, &late).await.0, 200);

    // When the sign-in account goes, a device that never made a box cannot make one with the token it still has.
    let mut claims = s.realm.claims("ben");
    claims["iat"] = json!(unix_ms() / 1_000 - 60);
    let ben = s.realm.sign(header(), &claims);
    assert_eq!(s.internal("ben", INTERNAL).await, 204);
    assert_eq!(s.write(&ben, &phone, &late).await, gone);
    // The records go once the last backup from before the deletion is gone.
    s.sql("update deletion set deleted_at = deleted_at - interval '15 days'").await;
    upkeep::tidy(&*s.app.client().await.unwrap()).await.unwrap();
    assert_eq!(s.count("select count(*) from deletion").await, 0);
}

/// The Mac is removed from the box, and is still signed in: an old sign-in with fresh tokens.
#[tokio::test]
async fn a_removed_device_that_is_still_signed_in_can_only_look() {
    let s = Service::start().await;
    let (anna, removed, late) = (s.realm.token("anna"), s.realm.signed_in("anna", 61), s.realm.signed_in("anna", 30));
    let (phone, mac) = (Device::new(), Device::new());
    let first = s.first_box(&anna, &[&phone, &mac]).await;
    let now = s.write(&anna, &phone, &content(Some(&first), b"without the Mac", &[&phone])).await.1["revision"].as_str().unwrap().to_string();
    let (not_listed, sign_in_again) = ((StatusCode::FORBIDDEN, json!({ "error": "not_a_writer" })), (StatusCode::FORBIDDEN, json!({ "error": "sign_in_again" })));

    // The box: not without a signature, not with its own, and not half an hour after signing in.
    for token in [&removed, &late] {
        assert_eq!(s.call("DELETE", "/v1/account", token, None).await, sign_in_again);
        assert_eq!(s.signed("DELETE", "/v1/account", token, &mac, Some(json!({ "revision": now }))).await, not_listed);
    }
    // Requests: it takes up no place, reads no offer, answers nothing, cancels nothing and presses no "Not me".
    let offer = json!({ "offer": encode(b"find me") });
    assert_eq!(s.call("POST", "/v1/approvals", &removed, Some(offer.clone())).await, sign_in_again);
    let id = s.call("POST", "/v1/approvals", &late, Some(offer)).await.1["id"].as_str().unwrap().to_string();
    let path = format!("/v1/approvals/{id}");
    assert_eq!(s.call("GET", "/v1/approvals", &removed, None).await, not_listed);
    assert_eq!(s.signed("GET", "/v1/approvals", &removed, &mac, None).await, not_listed);
    assert_eq!(s.call("GET", &path, &removed, None).await.0, 404);
    let reply = json!({ "reply": encode(b"to nowhere") });
    assert_eq!(s.call("POST", &format!("{path}/answer"), &removed, Some(reply.clone())).await, not_listed);
    assert_eq!(s.signed("POST", &format!("{path}/answer"), &removed, &mac, Some(reply.clone())).await, not_listed);
    assert_eq!(s.call("POST", &format!("{path}/decline"), &removed, None).await, not_listed);
    assert_eq!(s.signed("POST", &format!("{path}/decline"), &removed, &mac, None).await, not_listed);
    assert_eq!(s.call("DELETE", &path, &removed, None).await.0, 204);
    assert_eq!(s.call("GET", &path, &late, None).await.1["state"], "waiting", "the device that asked still waits");
    // A listed device's signature for one call is no good for another.
    let forged = request("POST", &format!("{path}/decline"), &removed)
        .header("bridgey-writer", phone.public())
        .header("bridgey-signature", phone.sign_bytes(&format!("bridgey-accounts-call-v1\nPOST {path}/answer\n")))
        .body(Body::empty())
        .unwrap();
    assert_eq!(s.raw(forged).await.0, 403);
    // The listed phone needs no recent sign-in for any of it.
    assert_eq!(s.signed("POST", &format!("{path}/answer"), &removed, &phone, Some(reply)).await.0, 204);

    // The phone deletes the box, for the version it has seen. The Mac does not get to make the next one.
    assert_eq!(s.signed("DELETE", "/v1/account", &removed, &phone, Some(json!({ "revision": first }))).await.0, 412);
    assert_eq!(s.signed("DELETE", "/v1/account", &removed, &phone, Some(json!({ "revision": now }))).await.0, 204);
    s.sql("update deletion set deleted_at = deleted_at - interval '2 minutes'").await;
    assert_eq!(s.write(&removed, &mac, &content(None, b"mine now", &[&mac])).await, sign_in_again);
    assert_eq!(s.signed("POST", &format!("/v1/box/deleted/{now}/restore"), &removed, &mac, None).await, not_listed);
    assert_eq!(s.write(&removed, &phone, &content(None, b"a new start", &[&phone])).await.0, 200);
}

#[tokio::test]
async fn a_deleted_box_comes_back_for_seven_days() {
    let s = Service::start().await;
    let (anna, old) = (s.realm.token("anna"), s.realm.signed_in("anna", 11));
    let (phone, recovery, thief) = (Device::new(), Device::recovery(), Device::new());
    let mut body = content(None, b"first", &[&phone]);
    body["recoveryWriter"] = json!(recovery.public());
    let first = s.write(&anna, &phone, &body).await.1["revision"].as_str().unwrap().to_string();
    body["previous"] = json!(first);
    let real = s.write(&anna, &phone, &body).await.1["revision"].as_str().unwrap().to_string();
    s.sql("update account set created_at = now() - interval '1 month'").await;
    let before = s.call("GET", "/v1/box", &anna, None).await.1;
    let past = || s.sql("update deletion set deleted_at = deleted_at - interval '2 minutes'");

    // Someone with the password deletes it and makes boxes of their own, again and again. The real one stays.
    for _ in 0..5 {
        assert_eq!(s.call("DELETE", "/v1/account", &anna, None).await.0, 204);
        past().await;
        s.first_box(&anna, &[&thief]).await;
    }
    assert_eq!(s.count("select count(*) from deleted_box").await, 3);
    let kept = s.call("GET", "/v1/box/deleted", &old, None).await.1["boxes"].as_array().unwrap().clone();
    let entry = kept.iter().find(|b| b["revision"] == real.as_str()).expect("the real box is kept");
    assert_eq!((&entry["box"], &entry["recoveryWriter"]), (&before["box"], &json!(recovery.public())));
    assert_eq!(entry["keptUntil"].as_i64().unwrap() - entry["deletedAt"].as_i64().unwrap(), 7 * 86_400_000);
    assert!(s.call("GET", "/v1/export", &anna, None).await.1["deletedBoxes"].to_string().contains(&real));

    // Back, over another box: a key the real one lists, from someone who has just signed in. Both, not one.
    let path = format!("/v1/box/deleted/{real}/restore");
    assert_eq!(s.call("POST", &path, &anna, None).await.0, 403);
    assert_eq!(s.signed("POST", &path, &anna, &thief, None).await.1["error"], "not_a_writer");
    assert_eq!(s.signed("POST", &path, &old, &recovery, None).await.1["error"], "sign_in_again");
    assert_eq!(s.signed("POST", &path, &anna, &recovery, None).await.0, 200);
    assert_eq!(s.call("GET", "/v1/box", &anna, None).await.1, before, "the same box, keys and revision");
    assert_eq!(s.call("GET", "/v1/box/versions", &anna, None).await.1["versions"].as_array().unwrap().len(), 2, "and its versions");
    assert_eq!(s.count("select count(*) from deletion").await, 0, "so restoring a backup does not delete it again");
    body["previous"] = json!(real);
    let real = s.write(&anna, &phone, &body).await.1["revision"].as_str().unwrap().to_string();

    // With no other box in the way the listed key is enough. After 7 days it is gone.
    assert_eq!(s.call("DELETE", "/v1/account", &anna, None).await.0, 204);
    past().await;
    let path = format!("/v1/box/deleted/{real}/restore");
    assert_eq!(s.signed("POST", &path, &old, &phone, None).await.0, 200);
    assert_eq!(s.call("DELETE", "/v1/account", &anna, None).await.0, 204);
    s.sql("update deletion set deleted_at = deleted_at - interval '2 minutes'; update deleted_box set deleted_at = deleted_at - interval '7 days'").await;
    assert_eq!(s.signed("POST", &path, &anna, &phone, None).await.0, 404);
    assert_eq!(s.call("GET", "/v1/box/deleted", &anna, None).await.1, json!({ "boxes": [] }));
    upkeep::tidy(&*s.app.client().await.unwrap()).await.unwrap();
    assert_eq!(s.count("select (select count(*) from deleted_box) + (select count(*) from deleted_version) + (select count(*) from deleted_writer)").await, 0);
}

/// The box is an hour old. A stolen, listed device with an old sign-in deletes it, and then boxes of its own that each stayed
/// for a day.
#[tokio::test]
async fn a_young_box_is_not_pushed_out() {
    let s = Service::start().await;
    let (anna, old) = (s.realm.token("anna"), s.realm.signed_in("anna", 600));
    let (mac, thief) = (Device::new(), Device::new());
    let real = s.first_box(&anna, &[&mac, &thief]).await;
    s.sql("update account set created_at = now() - interval '1 hour'").await;
    let mut revision = real.clone();
    for n in 0..5u8 {
        assert_eq!(s.signed("DELETE", "/v1/account", &old, &thief, Some(json!({ "revision": revision }))).await.0, 204);
        s.sql("update deletion set deleted_at = deleted_at - interval '2 minutes'").await;
        let (status, made) = s.write(&old, &thief, &content(None, &[n], &[&thief])).await;
        assert_eq!(status, 200, "{made}");
        revision = made["revision"].as_str().unwrap().into();
        s.sql("update account set created_at = created_at - interval '1 day'; update deleted_box set created_at = created_at - interval '1 day', deleted_at = deleted_at - interval '1 day'").await;
    }
    let kept = s.call("GET", "/v1/box/deleted", &anna, None).await.1;
    assert!(kept.to_string().contains(&real) && kept["boxes"].as_array().unwrap().len() <= 4);
    assert_eq!(s.signed("POST", &format!("/v1/box/deleted/{real}/restore"), &anna, &mac, None).await.0, 200);
}

#[tokio::test]
async fn a_token_that_does_not_say_when_is_never_recent() {
    let s = Service::start().await;
    let phone = Device::new();
    for signed_in_at in [Value::Null, json!(unix_ms() / 1_000 + 60)] {
        let mut claims = s.realm.claims("anna");
        claims["signed_in_at"] = signed_in_at;
        let token = s.realm.sign(header(), &claims);
        assert_eq!(s.write(&token, &phone, &content(None, b"first", &[&phone])).await.1["error"], "sign_in_again");
    }
}

/// The sign-in service's internal API: what it was asked, and what it answers next.
#[derive(Clone)]
struct FakeSignIn {
    asked: Arc<Mutex<Vec<String>>>,
    answer: Arc<Mutex<(StatusCode, Value)>>,
    /// Whether looking a person up finds them.
    knows: Arc<Mutex<bool>>,
}

impl FakeSignIn {
    async fn start() -> (FakeSignIn, SignIn) {
        let fake = FakeSignIn { asked: Arc::default(), knows: Arc::new(Mutex::new(true)), answer: Arc::new(Mutex::new((StatusCode::ACCEPTED, json!({})))) };
        let state = fake.clone();
        let router = Router::new().fallback(move |method: Method, uri: axum::http::Uri, headers: axum::http::HeaderMap, body: String| async move {
            if headers["authorization"] != format!("Bearer {INTERNAL}").as_str() {
                return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "unauthorized" })));
            }
            if method == Method::GET && ![404, 503].contains(&state.answer.lock().unwrap().0.as_u16()) {
                let known = *state.knows.lock().unwrap();
                return (StatusCode::OK, Json(json!({ "realm": "bridgey", "exists": known })));
            }
            state.asked.lock().unwrap().push(format!("{method} {} {body}", uri.path()).trim().to_string());
            let (status, value) = state.answer.lock().unwrap().clone();
            (status, Json(value))
        });
        let url = serve(router).await;
        (fake, SignIn { url, token: INTERNAL.into(), realm: "bridgey".into() })
    }

    fn answers(&self, status: u16, value: Value) {
        *self.answer.lock().unwrap() = (StatusCode::from_u16(status).unwrap(), value);
    }

    fn knows(&self, known: bool) {
        *self.knows.lock().unwrap() = known;
    }

    fn taken(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

#[tokio::test]
async fn unused_accounts_are_emailed_twice_and_never_deleted_from_here() {
    let s = Service::start().await;
    let (fake, sign_in) = FakeSignIn::start().await;
    let token = s.realm.token("anna");
    s.first_box(&token, &[&Device::new()]).await;
    let mut client = s.app.client().await.unwrap();
    let users = "/internal/realms/bridgey/users/anna";
    let day = |ahead: i32| format!("select (current_date + {ahead})::text");
    let (in_60, in_30): (String, String) = (client.query_one(&day(60), &[]).await.unwrap().get(0), client.query_one(&day(30), &[]).await.unwrap().get(0));

    s.sql("update account set last_used_on = current_date - interval '24 months 2 days'").await;
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert!(fake.taken().is_empty(), "a day early");

    s.sql("update account set last_used_on = current_date - interval '24 months 3 days'").await;
    fake.answers(503, json!({}));
    assert!(upkeep::unused(&mut client, &sign_in).await.is_err());
    fake.taken();
    fake.answers(202, json!({}));
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert_eq!(fake.taken(), [format!("POST {users}/unused-notice {{\"deleteOn\":\"{in_60}\",\"notice\":1}}")], "an email that failed does not count, and one is enough");

    s.sql("update account set last_notice_on = current_date - 30").await;
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert_eq!(fake.taken(), [format!("POST {users}/unused-notice {{\"deleteOn\":\"{in_30}\",\"notice\":2}}")]);

    // Any call starts the 24 months again.
    assert_eq!(s.call("GET", "/v1/box", &token, None).await.0, 200);
    s.sql("update account set last_notice_on = current_date - 30 where notices > 0").await;
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert!(fake.taken().is_empty());

    // A 404 because the route is missing, or from a proxy, is not an answer about a person: nobody goes without emails.
    for not_found in [json!({ "error": "not_found" }), json!({ "error": "no such route" })] {
        for notices in 0..=2 {
            s.sql(&format!("update account set last_used_on = current_date - interval '26 months', notices = {notices}, last_notice_on = current_date - 60")).await;
            fake.answers(404, not_found.clone());
            assert!(upkeep::unused(&mut client, &sign_in).await.is_err());
            assert_eq!(s.count("select count(*) from account").await, 1);
        }
    }

    // The sign-in service deletes the account on the day and says so; until then the box stays, whatever the date.
    let state = |notices: i32, days: i32| {
        format!("update account set last_used_on = current_date - interval '26 months', notices = {notices}, last_notice_on = current_date - {days}")
    };
    fake.answers(200, json!({}));
    s.sql(&state(2, 59)).await;
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert_eq!(s.count("select notices::bigint from account").await, 2);
    // Still there a month after the day: they used it, so the 24 months start again. "In use" does the same.
    let again = "select count(*) from account where notices = 0 and last_notice_on is null and last_used_on = current_date";
    s.sql(&state(2, 60)).await;
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert_eq!(s.count(again).await, 1);
    s.sql(&state(1, 30)).await;
    fake.answers(409, json!({ "error": "in_use" }));
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert_eq!(s.count(again).await, 1);
    // The sign-in service lost its record of the first email: it is sent again.
    s.sql(&state(1, 30)).await;
    fake.answers(409, json!({ "error": "first_notice_missing" }));
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert_eq!(s.count("select count(*) from account where notices = 0 and last_used_on < current_date").await, 1);
    // Nobody is deleted from there; someone already gone goes here too, by either answer.
    assert!(fake.taken().iter().all(|asked| !asked.starts_with("DELETE")));
    fake.answers(404, json!({ "error": "no_such_user" }));
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert_eq!(s.count("select count(*) from account").await, 0);
    s.sql("update deletion set deleted_at = deleted_at - interval '2 minutes'").await;
    s.first_box(&token, &[&Device::new()]).await;
    s.sql(&state(2, 60)).await;
    fake.answers(200, json!({}));
    fake.knows(false);
    upkeep::unused(&mut client, &sign_in).await.unwrap();
    assert_eq!(s.count("select count(*) from account").await, 0);
}

#[tokio::test]
async fn the_wide_sign_in_token_is_refused() {
    // The realm's own token gets as far as the missing parameter; one made for this service is turned away.
    let answers = |status: u16| async move {
        let url = serve(Router::new().route("/internal/realms/bridgey/clients/none/grants", any(move || async move { StatusCode::from_u16(status).unwrap() }))).await;
        SignIn { url, token: INTERNAL.into(), realm: "bridgey".into() }.scope().await
    };
    for wide in [400, 404, 200] {
        assert_eq!(answers(wide).await, Ok(Scope::TooWide), "{wide}");
    }
    assert_eq!(answers(403).await, Ok(Scope::Narrow));
    for unknown in [401, 503] {
        assert!(answers(unknown).await.is_err(), "{unknown}: not known, so not used");
    }
}

#[tokio::test]
async fn a_restored_backup_does_not_bring_anyone_back() {
    let s = Service::start().await;
    let (fake, sign_in) = FakeSignIn::start().await;
    for subject in ["box-deleted", "started-again", "account-deleted"] {
        s.first_box(&s.realm.token(subject), &[&Device::new()]).await;
    }
    // As after a restore: the rows are back, and the deletions since the backup are known from the database it replaced.
    s.sql(
        "update account set created_at = now() - interval '2 days' where subject <> 'started-again';
         insert into deletion select sha256(convert_to(s, 'UTF8')), now() - interval '1 day' from unnest(array['box-deleted', 'started-again']) s",
    )
    .await;
    let mut client = s.app.client().await.unwrap();
    fake.answers(503, json!({}));
    assert!(upkeep::after_restore(&mut client, &sign_in).await.is_err(), "not finished while the sign-in service is away");
    assert_eq!(s.count("select count(*) from account where subject = 'box-deleted'").await, 0);
    fake.answers(200, json!({}));
    assert_eq!(upkeep::after_restore(&mut client, &sign_in).await, Ok(0));
    assert_eq!(s.count("select count(*) from account where subject = 'started-again'").await, 1, "a box made after the deletion stays");
    fake.knows(false);
    assert_eq!(upkeep::after_restore(&mut client, &sign_in).await, Ok(2));
    assert_eq!(s.count("select count(*) from account").await, 0);
}

// endregion
