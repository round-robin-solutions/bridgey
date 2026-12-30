//! The devices' own rules (`rust/proto/src/account`) against this service, through the real routes and a real Postgres:
//! every box, signature and answer here is what the apps send. `server/accounts/test.sh` starts a throwaway database.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use axum::routing::any;
use axum::{Json, Router};
use bridgey_accounts::api::{self, App};
use bridgey_accounts::limits::PerAddress;
use bridgey_accounts::token::Verifier;
use bridgey_accounts::{encode, store, unix_ms};
use bridgey_connect_proto::account::engine::{self, Me};
use bridgey_connect_proto::account::Io;
use bridgey_connect_proto::b64;
use bridgey_connect_proto::invite::Invite;
use http_body_util::BodyExt;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use tower::ServiceExt;

const AUDIENCE: &str = "https://accounts.example.test";
const ISSUER: &str = "https://bridgey.example.test/api/auth";

struct Service {
    app: Arc<App>,
    key: Ed25519KeyPair,
}

impl Service {
    async fn start() -> Service {
        let base = std::env::var("BRIDGEY_ACCOUNTS_TEST_DATABASE_URL").expect("BRIDGEY_ACCOUNTS_TEST_DATABASE_URL: run server/accounts/test.sh");
        let mut random = [0u8; 40];
        SystemRandom::new().fill(&mut random).unwrap();
        let name = format!("devices_{}", random[32..].iter().map(|b| format!("{b:02x}")).collect::<String>());
        store::pool(&base, 1).unwrap().get().await.expect("the test Postgres answers").batch_execute(&format!("create database {name}")).await.unwrap();
        let pool = store::pool(&format!("{}/{name}", base.rsplit_once('/').unwrap().0), 4).unwrap();
        store::migrate(&mut *pool.get().await.unwrap()).await.unwrap();
        let key = Ed25519KeyPair::from_seed_unchecked(&random[..32]).unwrap();
        let set = json!({"keys": [{"kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "kid": "k1", "x": encode(key.public_key().as_ref())}]});
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let jwks = format!("http://{}/jwks", listener.local_addr().unwrap());
        let router = Router::new().route("/jwks", any(move || async move { Json(set) }));
        tokio::spawn(async move { axum::serve(listener, router).await });
        let verifier = Verifier::new(ISSUER, AUDIENCE, &["app".into()], &jwks);
        Service { app: Arc::new(App { pool, verifier, addresses: PerAddress::new(10_000), trust_proxy: false, internal_token: None }), key }
    }

    /// The person's token on one device, signed in some minutes ago.
    fn token(&self, device: &str, minutes_ago: i64) -> String {
        let now = unix_ms() / 1_000;
        let claims = json!({"iss": ISSUER, "aud": [AUDIENCE], "sub": "person", "azp": "app", "client_id": "app", "sid": device, "signed_in_at": now - minutes_ago * 60, "iat": now, "exp": now + 300});
        let signed = format!("{}.{}", encode(json!({"typ": "at+jwt", "alg": "EdDSA", "kid": "k1"}).to_string().as_bytes()), encode(claims.to_string().as_bytes()));
        format!("{signed}.{}", encode(self.key.sign(signed.as_bytes()).as_ref()))
    }

    /// `by`: `writer` and `signature` as an op answered them.
    async fn send(&self, method: &str, path: &str, token: &str, by: Option<&Value>, body: &str) -> (u16, Value) {
        let mut request = Request::builder().method(method).uri(path).extension(ConnectInfo(SocketAddr::from(([203, 0, 113, 7], 40_000)))).header("authorization", format!("Bearer {token}"));
        if let Some(by) = by {
            request = request.header("bridgey-writer", by["writer"].as_str().unwrap()).header("bridgey-signature", by["signature"].as_str().unwrap());
        }
        let response = api::public(self.app.clone()).oneshot(request.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// Tokens from before a deletion are refused for a few seconds. The tests do not wait for them.
    async fn a_moment_later(&self) {
        self.app.pool.get().await.unwrap().batch_execute("update deletion set deleted_at = deleted_at - interval '2 minutes'").await.unwrap();
    }
}

struct Device {
    pair: EcdsaKeyPair,
    me: Me,
    state: Option<String>,
    status: Value,
    trust: Value,
    news: Vec<Value>,
    token: String,
}

struct Hands<'a>(&'a EcdsaKeyPair);

impl Io for Hands<'_> {
    fn random(&mut self, out: &mut [u8]) {
        SystemRandom::new().fill(out).unwrap();
    }
    fn sign(&mut self, data: &[u8]) -> Vec<u8> {
        self.0.sign(&SystemRandom::new(), data).unwrap().as_ref().to_vec()
    }
}

impl Device {
    fn new(s: &Service, n: u8, platform: &str) -> Device {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng).unwrap();
        let me = Me { device_id: format!("{n:08x}-0000-4000-8000-000000000000"), key: b64::std_encode(pair.public_key().as_ref()), platform: platform.into(), name: format!("Device {n}") };
        Device { pair, me, state: None, status: Value::Null, trust: Value::Null, news: vec![], token: s.token(&format!("device {n}"), 0) }
    }

    fn peer(&self) -> Value {
        json!({"deviceId": self.me.device_id, "key": self.me.key})
    }

    fn run(&mut self, cmd: Value) -> Value {
        let reply = engine::run(&self.me, self.state.as_deref(), unix_ms() as u64, &cmd, &mut Hands(&self.pair));
        if reply["ok"] == true {
            if let Some(state) = reply["state"].as_str() {
                self.state = Some(state.into());
            }
            self.news.extend(reply["news"].as_array().unwrap().iter().cloned());
            (self.status, self.trust) = (reply["status"].clone(), reply["trust"].clone());
        }
        reply
    }

    fn ok(&mut self, cmd: Value) -> Value {
        let reply = self.run(cmd.clone());
        assert_eq!(reply["ok"], true, "{}: {}", cmd["op"], reply["error"]);
        reply
    }

    fn members(&self) -> Vec<&str> {
        self.trust["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect()
    }

    fn heard(&self, what: &str) -> bool {
        self.news.iter().any(|n| n["what"] == what)
    }

    /// `PUT` with a `write` as an op answered it, and `box.wrote` after a yes.
    async fn put(&mut self, s: &Service, write: &Value) -> (u16, Value) {
        let (status, answer) = s.send("PUT", "/v1/box", &self.token, Some(write), write["body"].as_str().unwrap()).await;
        if status == 200 {
            self.ok(json!({"op": "box.wrote", "revision": answer["revision"]}));
        }
        (status, answer)
    }

    async fn write(&mut self, s: &Service) -> (u16, Value) {
        let write = self.ok(json!({"op": "box.write"}))["write"].clone();
        self.put(s, &write).await
    }

    /// `GET`, and the whole answer to `box.read`.
    async fn read(&mut self, s: &Service) -> Value {
        let (status, mut there) = s.send("GET", "/v1/box", &self.token, None, "").await;
        assert_eq!(status, 200, "{there}");
        there["op"] = json!("box.read");
        self.run(there)
    }

    /// A call for listed devices only, signed with `box.call`.
    async fn call(&mut self, s: &Service, method: &str, path: &str, body: &str) -> (u16, Value) {
        let by = self.ok(json!({"op": "box.call", "method": method, "path": path, "body": body}));
        s.send(method, path, &self.token, Some(&by), body).await
    }
}

/// Carries messages between devices until nobody has more to say.
fn carry(all: &mut [&mut Device], from: usize, reply: &Value) {
    let mut queue: Vec<(usize, Value)> = reply["send"].as_array().unwrap().iter().map(|m| (from, m.clone())).collect();
    while !queue.is_empty() {
        let (from, m) = queue.remove(0);
        let Some(to) = all.iter().position(|d| m["to"] == d.me.device_id.as_str()) else { continue };
        let peer = all[from].peer();
        let answer = all[to].run(json!({"op": "receive", "device": peer, "kind": m["kind"], "plaintext": m["plaintext"]}));
        queue.extend(answer["send"].as_array().into_iter().flatten().map(|m| (to, m.clone())));
    }
}

/// The code was compared on both, and the person at `all[0]` said yes.
fn join(all: &mut [&mut Device; 2]) {
    let (listed, new) = (all[0].peer(), all[1].peer());
    if all[1].status["state"] != "joining" {
        all[1].ok(json!({"op": "join.start", "via": "account"}));
    }
    let asks = all[1].ok(json!({"op": "join.paired", "device": listed}));
    carry(all, 1, &asks);
    let name = all[1].me.name.clone();
    let yes = all[0].ok(json!({"op": "approve", "device": new, "name": name, "platform": all[1].me.platform, "scope": "all", "restricted": false, "unlocked": true}));
    carry(all, 0, &yes);
    assert_eq!(all[1].status["state"], "on");
}

/// A Mac with an account and its first box.
async fn first(s: &Service) -> (Device, String) {
    let mut mac = Device::new(s, 1, "macos");
    let key = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].as_str().unwrap().to_string();
    mac.ok(json!({"op": "recovery.saved"}));
    assert_eq!(mac.write(s).await.0, 200);
    (mac, key)
}

async fn put_back(d: &mut Device, s: &Service) -> Value {
    let (status, mut kept) = s.send("GET", "/v1/box/deleted", &d.token, None, "").await;
    assert_eq!(status, 200);
    kept["op"] = json!("box.deleted");
    let found = d.ok(kept)["found"].clone();
    assert!(found["deletedAt"].is_number() && found["keptUntil"].is_number(), "{found}");
    let call = &found["call"];
    assert_eq!(s.send(call["method"].as_str().unwrap(), call["path"].as_str().unwrap(), &d.token, Some(call), call["body"].as_str().unwrap()).await.0, 200);
    found
}

#[tokio::test]
async fn first_box_a_new_device_a_removal_and_a_restore() {
    let s = Service::start().await;
    let (mut mac, key) = first(&s).await;
    assert_eq!(mac.read(&s).await["relation"], "same");
    assert_eq!((mac.status["write"].clone(), mac.heard("box_lost")), (json!(false), false));

    // The phone asks. Its token shows it nothing of requests; the Mac's signature does.
    let mut phone = Device::new(&s, 2, "android");
    phone.ok(json!({"op": "join.start", "via": "account"}));
    let link = Invite::new([7; 32], "wss://example.test/v1/ws", "", "android", unix_ms() as u64).unwrap().link();
    let offer = phone.ok(json!({"op": "request.make", "link": link}))["offer"].clone();
    let (status, asked) = s.send("POST", "/v1/approvals", &phone.token, None, &json!({"offer": offer}).to_string()).await;
    assert_eq!(status, 201, "{asked}");
    assert_eq!(s.send("GET", "/v1/approvals", &phone.token, None, "").await, (403, json!({"error": "not_a_writer"})));
    let (status, waiting) = mac.call(&s, "GET", "/v1/approvals", "").await;
    assert_eq!((status, waiting["approvals"][0]["id"].clone()), (200, asked["id"].clone()));
    assert_eq!(mac.ok(json!({"op": "request.read", "offer": waiting["approvals"][0]["offer"]}))["link"], json!(link));
    let path = format!("/v1/approvals/{}", asked["id"].as_str().unwrap());
    let reply = json!({"reply": encode(br#"{"v":1}"#)}).to_string();
    assert_eq!(mac.call(&s, "POST", &format!("{path}/answer"), &reply).await.0, 204);
    assert_eq!(s.send("GET", &path, &phone.token, None, "").await.1["state"], "answered");
    join(&mut [&mut mac, &mut phone]);

    // Listed among themselves, and at the service once the Mac has written.
    assert_eq!(phone.write(&s).await, (412, json!({"error": "changed"})));
    // That box is from before it joined: it can open it, and waits for the Mac to name it there.
    assert_eq!(phone.read(&s).await["relation"], "behind");
    assert_eq!((phone.status["write"].clone(), phone.heard("box_lost")), (json!(false), false));
    assert_eq!(phone.write(&s).await, (403, json!({"error": "not_a_writer"})));
    assert_eq!(mac.write(&s).await.0, 200);
    assert_eq!(phone.read(&s).await["ok"], true);
    phone.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    assert_eq!(phone.write(&s).await.0, 200);
    // Both write at once: one reads and writes again.
    mac.ok(json!({"op": "settings.put", "values": {"display.reduce_motion": true}}));
    assert_eq!(mac.write(&s).await, (412, json!({"error": "changed"})));
    assert_eq!(mac.read(&s).await["ok"], true);
    assert_eq!(mac.write(&s).await.0, 200);

    // Off, and the box written at once: the phone's word is worth nothing here any more. It is still signed in, since some
    // hours; with the password, somebody could delete the box and no more.
    phone.token = s.token("device 2", 180);
    mac.ok(json!({"op": "remove", "deviceId": phone.me.device_id, "unlocked": true}));
    assert_eq!(mac.write(&s).await.0, 200);
    assert_eq!(phone.write(&s).await, (403, json!({"error": "not_a_writer"})));
    let revision = s.send("GET", "/v1/box", &phone.token, None, "").await.1["revision"].clone();
    for (method, path, body) in [("GET", "/v1/approvals", String::new()), ("DELETE", "/v1/account", json!({"revision": revision}).to_string())] {
        assert_eq!(phone.call(&s, method, path, &body).await, (403, json!({"error": "not_a_writer"})), "{path}");
    }
    assert_eq!(phone.read(&s).await["error"], "not_listed");

    // The recovery key alone, on a new phone: its first write is signed with it, the next one by the phone.
    let mut new = Device::new(&s, 3, "ios");
    let there = s.send("GET", "/v1/box", &new.token, None, "").await.1;
    let mut cmd = json!({"op": "restore", "recoveryKey": key, "box": there["box"], "revision": there["revision"]});
    assert_eq!(new.ok(cmd.clone())["devices"].as_array().unwrap().len(), 1);
    (cmd["accept"], cmd["unlocked"]) = (json!(true), json!(true));
    let write = new.ok(cmd)["write"].clone();
    assert_eq!(new.put(&s, &write).await.0, 200);
    assert_eq!(new.ok(json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"], "merge");
    new.ok(json!({"op": "own.put", "data": {"name": "New phone"}}));
    assert_eq!(new.write(&s).await.0, 200);
    mac.read(&s).await;
    assert_eq!(mac.members(), ["Device 1", "New phone"], "by the name it gave itself");
}

#[tokio::test]
async fn a_stolen_device_deletes_the_box_and_makes_another() {
    let s = Service::start().await;
    let (mut mac, key) = first(&s).await;
    let mut stolen = Device::new(&s, 2, "android");
    join(&mut [&mut mac, &mut stolen]);
    assert_eq!(mac.write(&s).await.0, 200);
    stolen.read(&s).await;
    // It is listed, so it can delete the box; and it was signed in just now, so it can make one: the same list, with
    // itself where the recovery key's writer belongs.
    let revision = s.send("GET", "/v1/box", &stolen.token, None, "").await.1["revision"].clone();
    assert_eq!(stolen.call(&s, "DELETE", "/v1/account", &json!({"revision": revision}).to_string()).await.0, 204);
    s.a_moment_later().await;
    assert_eq!(s.send("GET", "/v1/box", &mac.token, None, "").await, (404, json!({"error": "no_box"})));
    assert_eq!(mac.ok(json!({"op": "box.none"}))["lost"], true);
    stolen.ok(json!({"op": "box.gone"}));
    let mut write = stolen.ok(json!({"op": "box.write"}))["write"].clone();
    let mut body: Value = serde_json::from_str(write["body"].as_str().unwrap()).unwrap();
    body["writers"] = json!([write["writer"]]);
    body["recoveryWriter"] = Value::Null;
    // Signed with its write key, as the thief can.
    write["body"] = json!(body.to_string());
    let seed = b64::url_decode(serde_json::from_str::<Value>(stolen.state.as_ref().unwrap()).unwrap()["seed"].as_str().unwrap()).unwrap();
    let keys = bridgey_connect_proto::account::sealing::Keys::device(&seed.try_into().unwrap());
    write["signature"] = json!(encode(keys.write.sign(format!("bridgey-accounts-write-v1\n{}", body).as_bytes()).as_ref()));
    assert_eq!(stolen.put(&s, &write).await.0, 200);

    // The Mac reads the same list and notices who may write. After a yes it puts the real one back.
    mac.news.clear();
    assert_eq!(mac.read(&s).await["ok"], true);
    assert!(mac.heard("box_lost"));
    assert_eq!(mac.status["write"], false);
    assert_eq!(mac.write(&s).await, (403, json!({"error": "not_a_writer"})), "it shut the Mac out");
    let found = put_back(&mut mac, &s).await;
    assert_eq!((found["revision"].clone(), found["devices"].clone()), (revision, json!(["Device 1", "Device 2"])));
    s.a_moment_later().await;
    mac.news.clear();
    assert_eq!(mac.read(&s).await["ok"], true);
    assert!(!mac.heard("box_lost"));
    mac.ok(json!({"op": "remove", "deviceId": stolen.me.device_id, "unlocked": true}));
    assert_eq!(mac.write(&s).await.0, 200);
    assert_eq!(stolen.write(&s).await.0, 403);

    // With every device gone the recovery key does the same, and then starts clean from what it put back.
    let (revision, delete) = (s.send("GET", "/v1/box", &mac.token, None, "").await.1["revision"].clone(), "/v1/account");
    assert_eq!(mac.call(&s, "DELETE", delete, &json!({"revision": revision}).to_string()).await.0, 204);
    s.a_moment_later().await;
    let mut new = Device::new(&s, 5, "ios");
    let (_, mut kept) = s.send("GET", "/v1/box/deleted", &new.token, None, "").await;
    (kept["op"], kept["recoveryKey"]) = (json!("box.deleted"), json!(key));
    let call = new.ok(kept)["found"]["call"].clone();
    assert_eq!(s.send("POST", call["path"].as_str().unwrap(), &new.token, Some(&call), "").await.0, 200);
    s.a_moment_later().await;
    let there = s.send("GET", "/v1/box", &new.token, None, "").await.1;
    let write = new.ok(json!({"op": "restore", "recoveryKey": key, "box": there["box"], "revision": there["revision"], "keep": [], "accept": true, "unlocked": true}))["write"].clone();
    assert_eq!(new.put(&s, &write).await.0, 200);
    assert_eq!(new.members(), ["Device 5"]);
}

#[tokio::test]
async fn a_new_recovery_key_with_and_without_the_old_one() {
    let s = Service::start().await;
    let (mut mac, key) = first(&s).await;
    let mut phone = Device::new(&s, 2, "android");
    join(&mut [&mut mac, &mut phone]);
    assert_eq!(mac.write(&s).await.0, 200);
    phone.read(&s).await;
    // Typed in: the list goes on, and only the Mac can tell the service.
    let made = mac.ok(json!({"op": "recovery.new", "oldKey": key, "unlocked": true}));
    let second = made["recoveryKey"].as_str().unwrap().to_string();
    carry(&mut [&mut mac, &mut phone], 0, &made);
    assert_eq!((phone.members().len(), phone.status["write"].clone()), (2, json!(false)));
    assert_eq!(phone.write(&s).await, (403, json!({"error": "recovery_key_only"})));
    assert_eq!(mac.write(&s).await.0, 200);
    assert_eq!(phone.read(&s).await["ok"], true);
    phone.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    assert_eq!(phone.write(&s).await.0, 200);

    // Lost, and the app was closed before the new box was written: the Mac knows the old box as that of its earlier list, and
    // can still have it deleted.
    let third = mac.ok(json!({"op": "recovery.new", "unlocked": true}));
    assert_eq!((third["asked"].clone(), mac.status["startedAgain"].clone()), (json!([phone.me.device_id]), json!(true)));
    let asks = mac.ok(json!({"op": "recovery.saved"}));
    assert_eq!(mac.write(&s).await, (412, json!({"error": "changed"})));
    let earlier = mac.read(&s).await;
    assert_eq!(earlier["earlier"], true);
    let call = &earlier["call"];
    assert_eq!(s.send(call["method"].as_str().unwrap(), call["path"].as_str().unwrap(), &mac.token, Some(call), call["body"].as_str().unwrap()).await.0, 204);
    s.a_moment_later().await;
    assert_eq!(mac.write(&s).await.0, 200);
    carry(&mut [&mut mac, &mut phone], 0, &asks);
    // The phone reads a box it is not in. It could put the old one back, and says that the Mac asks something, which explains it.
    assert_eq!(phone.read(&s).await["error"], "not_listed");
    let (_, mut kept) = s.send("GET", "/v1/box/deleted", &phone.token, None, "").await;
    assert_eq!(kept["boxes"].as_array().unwrap().len(), 1);
    kept["op"] = json!("box.deleted");
    let both = phone.ok(kept);
    assert!(both["found"].is_object() && both["asked"]["name"] == "Device 1");
    let yes = phone.ok(json!({"op": "invite.answer", "device": mac.peer(), "yes": true}));
    carry(&mut [&mut mac, &mut phone], 1, &yes);
    assert_eq!(phone.members(), ["Device 1", "Device 2"]);
    assert_eq!(mac.write(&s).await.0, 200);
    assert_eq!(phone.read(&s).await["relation"], "same");
    let there = s.send("GET", "/v1/box", &mac.token, None, "").await.1;
    let with = |key: &str| json!({"op": "restore", "recoveryKey": key, "box": there["box"], "revision": there["revision"]});
    let mut other = Device::new(&s, 6, "linux");
    assert_eq!(other.run(with(&second))["error"], "wrong_key");
    other.ok(with(third["recoveryKey"].as_str().unwrap()));
}
