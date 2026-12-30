//! The HTTP side: who is asking, how often, and the answers. Answers never depend on another person's data, and
//! nothing takes an email address, so they cannot tell anyone whether somebody has an account.

use crate::limits::{PerAddress, REFUSED_COST};
use crate::store::{self, Refusal, Write, MAX_BOX, MAX_DEVICES, MAX_NOTE};
use crate::token::{Person, Refused, Verifier};
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, ETAG, IF_NONE_MATCH, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use deadpool_postgres::{Object, Pool};
use ring::hmac;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1, ED25519};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

/// A full box in base64, 21 keys and the JSON around them.
const MAX_BODY: usize = 96 * 1024;
/// Reading the request included, so a slow sender cannot hold a connection open.
const TIMEOUT: Duration = Duration::from_secs(20);
const WRITE_CONTEXT: &[u8] = b"bridgey-accounts-write-v1\n";
/// Signs every other call that only a listed device may make: this, the method, a space, the path, a newline, the body.
const CALL_CONTEXT: &str = "bridgey-accounts-call-v1\n";

pub struct App {
    pub pool: Pool,
    pub verifier: Arc<Verifier>,
    pub addresses: PerAddress,
    pub trust_proxy: bool,
    pub internal_token: Option<String>,
}

type Shared = State<Arc<App>>;
type Answer = Result<Response, Refusal>;

pub fn public(app: Arc<App>) -> Router {
    let people = Router::new()
        .route("/v1/box", get(read_box).put(write_box))
        .route("/v1/box/deleted", get(deleted_boxes))
        .route("/v1/box/deleted/{revision}/restore", post(put_back))
        .route("/v1/box/versions", get(versions))
        .route("/v1/box/versions/{revision}", get(read_version))
        .route("/v1/approvals", get(waiting).post(ask))
        .route("/v1/approvals/{id}", get(approval).delete(cancel))
        .route("/v1/approvals/{id}/answer", post(answer))
        .route("/v1/approvals/{id}/decline", post(decline))
        .route("/v1/export", get(export))
        .route("/v1/account", delete(delete_box))
        .layer(from_fn_with_state(app.clone(), sign_in));
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/health/ready", get(ready))
        .merge(people)
        .fallback(|| async { error(StatusCode::NOT_FOUND, "not_found") })
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(from_fn(finish))
        .with_state(app)
}

/// For the sign-in service, on its own port that is never published.
pub fn internal(app: Arc<App>) -> Router {
    Router::new()
        .route("/internal/v1/accounts/{subject}", delete(delete_person))
        .fallback(|| async { error(StatusCode::NOT_FOUND, "not_found") })
        .layer(from_fn(finish))
        .with_state(app)
}

fn error(status: StatusCode, code: &str) -> Response {
    (status, Json(serde_json::json!({ "error": code }))).into_response()
}

fn later(status: StatusCode, code: &str, seconds: i64) -> Response {
    let mut response = error(status, code);
    response.headers_mut().insert(RETRY_AFTER, HeaderValue::from(seconds.max(1)));
    response
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        match self {
            Refusal::NoBox => error(StatusCode::NOT_FOUND, "no_box"),
            Refusal::NotFound => error(StatusCode::NOT_FOUND, "not_found"),
            Refusal::NotAWriter => error(StatusCode::FORBIDDEN, "not_a_writer"),
            Refusal::RecoveryKeyOnly => error(StatusCode::FORBIDDEN, "recovery_key_only"),
            Refusal::SignInAgain => error(StatusCode::FORBIDDEN, "sign_in_again"),
            Refusal::Changed => error(StatusCode::PRECONDITION_FAILED, "changed"),
            Refusal::Deleted => error(StatusCode::GONE, "deleted"),
            Refusal::ApprovalWaiting => error(StatusCode::CONFLICT, "approval_waiting"),
            Refusal::AlreadyAnswered => error(StatusCode::CONFLICT, "already_answered"),
            Refusal::Blocked(s) => later(StatusCode::FORBIDDEN, "approvals_blocked", s),
            Refusal::SlowDown(s) => later(StatusCode::TOO_MANY_REQUESTS, "slow_down", s),
            Refusal::Unavailable => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        }
    }
}

/// Every answer is private to one person, and no request runs for ever.
async fn finish(request: Request, next: Next) -> Response {
    let mut response = tokio::time::timeout(TIMEOUT, next.run(request)).await.unwrap_or_else(|_| error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"));
    response.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers.get(AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")
}

/// The address limit, then the token, then the deletion check. A handler only ever sees a checked [Person].
async fn sign_in(State(app): Shared, ConnectInfo(peer): ConnectInfo<SocketAddr>, mut request: Request, next: Next) -> Response {
    let ip = client_ip(app.trust_proxy, peer.ip(), request.headers());
    if let Err(wait) = app.addresses.take(ip, 1.0) {
        return later(StatusCode::TOO_MANY_REQUESTS, "slow_down", wait as i64);
    }
    let person = match bearer(request.headers()) {
        Some(token) => app.verifier.verify(token).await,
        None => Err(Refused::Unauthorised),
    };
    let person = match person {
        Ok(person) => person,
        Err(Refused::Unavailable) => return Refusal::Unavailable.into_response(),
        Err(Refused::Unauthorised) => {
            let _ = app.addresses.take(ip, REFUSED_COST);
            return error(StatusCode::UNAUTHORIZED, "unauthorized");
        }
    };
    let arrived = match app.client().await {
        Ok(client) => store::arrive(&client, &person).await,
        Err(refusal) => Err(refusal),
    };
    if let Err(refusal) = arrived {
        return refusal.into_response();
    }
    request.extensions_mut().insert(person);
    next.run(request).await
}

/// The client's address: `X-Real-IP` when behind the proxy and the connection comes from it, else the peer. A
/// connection from a public address bypassed the proxy, so its header is not believed.
fn client_ip(trust_proxy: bool, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    if !trust_proxy || !from_proxy(peer) {
        return peer;
    }
    headers.get("x-real-ip").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok()).unwrap_or(peer)
}

fn from_proxy(peer: IpAddr) -> bool {
    match peer {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => from_proxy(IpAddr::V4(v4)),
            None => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
        },
    }
}

impl App {
    pub async fn client(&self) -> Result<Object, Refusal> {
        self.pool.get().await.map_err(|_| {
            eprintln!("database: no connection");
            Refusal::Unavailable
        })
    }
}

async fn ready(State(app): Shared) -> Response {
    let database = match app.client().await {
        Ok(client) => client.simple_query("select 1").await.is_ok(),
        Err(_) => false,
    };
    match (database, app.verifier.has_keys()) {
        (true, true) => "ready".into_response(),
        (false, _) => (StatusCode::SERVICE_UNAVAILABLE, "no database").into_response(),
        (_, false) => (StatusCode::SERVICE_UNAVAILABLE, "no sign-in keys").into_response(),
    }
}

// region Requests

fn bad_request() -> Response {
    error(StatusCode::BAD_REQUEST, "bad_request")
}

fn too_large() -> Response {
    error(StatusCode::PAYLOAD_TOO_LARGE, "too_large")
}

/// The body as `T`. Its own errors, because the framework's quote the request.
fn parse<T: DeserializeOwned>(body: Result<Bytes, BytesRejection>) -> Result<(Bytes, T), Response> {
    let body = body.map_err(|e| if e.status() == StatusCode::PAYLOAD_TOO_LARGE { too_large() } else { bad_request() })?;
    let value = serde_json::from_slice(&body).map_err(|_| bad_request())?;
    Ok((body, value))
}

/// An ID from a path. Anything malformed is simply not there.
fn id(text: &str) -> Result<Vec<u8>, Refusal> {
    crate::decode(text).filter(|b| b.len() == 16).ok_or(Refusal::NotFound)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WriteBody {
    previous: Option<String>,
    r#box: String,
    writers: Vec<String>,
    recovery_writer: Option<String>,
}

fn public_key(text: &str) -> Option<Vec<u8>> {
    crate::decode(text).filter(|k| k.len() == 32 || (k.len() == 65 && k[0] == 4))
}

/// The key in the header, if it signed this very call. Whether the box lists it is checked with the data.
fn caller(headers: &HeaderMap, method: &Method, uri: &Uri, body: &[u8]) -> Option<Vec<u8>> {
    signer(headers, &[format!("{CALL_CONTEXT}{method} {}\n", uri.path()).as_bytes(), body].concat())
}

fn signer(headers: &HeaderMap, message: &[u8]) -> Option<Vec<u8>> {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let key = public_key(header("bridgey-writer")?)?;
    let signature = crate::decode(header("bridgey-signature")?)?;
    let valid = if key.len() == 32 {
        UnparsedPublicKey::new(&ED25519, &key).verify(message, &signature)
    } else {
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, &key).verify(message, &signature)
    };
    valid.is_ok().then_some(key)
}

fn read_write(headers: &HeaderMap, body: Result<Bytes, BytesRejection>) -> Result<Write, Response> {
    let (bytes, body) = parse::<WriteBody>(body)?;
    let content = crate::decode(&body.r#box).filter(|b| !b.is_empty()).ok_or_else(bad_request)?;
    if content.len() > MAX_BOX || body.writers.len() > MAX_DEVICES {
        return Err(too_large());
    }
    let previous = body.previous.map(|p| crate::decode(&p).filter(|b| b.len() == 16).ok_or_else(bad_request)).transpose()?;
    let writers = body.writers.iter().map(|k| public_key(k)).collect::<Option<Vec<_>>>().ok_or_else(bad_request)?;
    let recovery_writer = body.recovery_writer.map(|k| public_key(&k).ok_or_else(bad_request)).transpose()?;
    let mut all: Vec<_> = writers.iter().chain(&recovery_writer).collect();
    let named = all.len();
    all.sort();
    all.dedup();
    // Nobody left who can write would lock the person out.
    if named == 0 || all.len() != named {
        return Err(bad_request());
    }
    let signer = signer(headers, &[WRITE_CONTEXT, &bytes].concat()).ok_or_else(|| Refusal::NotAWriter.into_response())?;
    Ok(Write { previous, body: content, writers, recovery_writer, signer })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    offer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    reply: String,
}

fn note(text: &str) -> Result<Vec<u8>, Response> {
    let bytes = crate::decode(text).filter(|b| !b.is_empty()).ok_or_else(bad_request)?;
    if bytes.len() > MAX_NOTE {
        return Err(too_large());
    }
    Ok(bytes)
}

// endregion

async fn read_box(State(app): Shared, Extension(person): Extension<Person>, headers: HeaderMap) -> Answer {
    let value = store::read_box(&mut *app.client().await?, &person.subject).await?;
    let etag = format!("\"{}\"", value["revision"].as_str().unwrap_or_default());
    let same = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str());
    let mut response = if same { StatusCode::NOT_MODIFIED.into_response() } else { Json(value).into_response() };
    if let Ok(etag) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(ETAG, etag);
    }
    Ok(response)
}

async fn write_box(State(app): Shared, Extension(person): Extension<Person>, headers: HeaderMap, body: Result<Bytes, BytesRejection>) -> Answer {
    let write = match read_write(&headers, body) {
        Ok(write) => write,
        Err(response) => return Ok(response),
    };
    Ok(Json(store::write_box(&mut *app.client().await?, &person, &write).await?).into_response())
}

async fn versions(State(app): Shared, Extension(person): Extension<Person>) -> Answer {
    Ok(Json(store::versions(&*app.client().await?, &person.subject).await?).into_response())
}

async fn read_version(State(app): Shared, Extension(person): Extension<Person>, Path(revision): Path<String>) -> Answer {
    Ok(Json(store::read_version(&mut *app.client().await?, &person.subject, &id(&revision)?).await?).into_response())
}

async fn ask(State(app): Shared, Extension(person): Extension<Person>, body: Result<Bytes, BytesRejection>) -> Answer {
    let offer = match parse::<Offer>(body).and_then(|(_, b)| note(&b.offer)) {
        Ok(offer) => offer,
        Err(response) => return Ok(response),
    };
    let value = store::ask(&mut *app.client().await?, &person, &offer).await?;
    Ok((StatusCode::CREATED, Json(value)).into_response())
}

async fn waiting(State(app): Shared, Extension(person): Extension<Person>, method: Method, uri: Uri, headers: HeaderMap) -> Answer {
    let signer = caller(&headers, &method, &uri, b"");
    Ok(Json(store::waiting(&*app.client().await?, &person.subject, signer.as_deref()).await?).into_response())
}

async fn approval(State(app): Shared, Extension(person): Extension<Person>, Path(request): Path<String>) -> Answer {
    Ok(Json(store::approval(&*app.client().await?, &person, &id(&request)?).await?).into_response())
}

async fn answer(
    State(app): Shared,
    Extension(person): Extension<Person>,
    Path(request): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Answer {
    let (signer, reply) = match parse::<Reply>(body).and_then(|(raw, b)| Ok((caller(&headers, &method, &uri, &raw), note(&b.reply)?))) {
        Ok(signed) => signed,
        Err(response) => return Ok(response),
    };
    store::settle(&mut *app.client().await?, &person, signer.as_deref(), &id(&request)?, Some(&reply)).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn decline(State(app): Shared, Extension(person): Extension<Person>, Path(request): Path<String>, method: Method, uri: Uri, headers: HeaderMap) -> Answer {
    let signer = caller(&headers, &method, &uri, b"");
    store::settle(&mut *app.client().await?, &person, signer.as_deref(), &id(&request)?, None).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn cancel(State(app): Shared, Extension(person): Extension<Person>, Path(request): Path<String>) -> Answer {
    if let Ok(request) = id(&request) {
        store::cancel(&*app.client().await?, &person, &request).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn export(State(app): Shared, Extension(person): Extension<Person>) -> Answer {
    Ok(Json(store::export(&mut *app.client().await?, &person.subject).await?).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteBody {
    revision: String,
}

/// With an empty body from someone who has just signed in, or signed by a listed device for the revision it has seen.
async fn delete_box(State(app): Shared, Extension(person): Extension<Person>, method: Method, uri: Uri, headers: HeaderMap, body: Result<Bytes, BytesRejection>) -> Answer {
    let signed = match body {
        Ok(body) if body.is_empty() => None,
        body => match parse::<DeleteBody>(body) {
            Ok((raw, body)) => Some((caller(&headers, &method, &uri, &raw).ok_or(Refusal::NotAWriter)?, id(&body.revision)?)),
            Err(response) => return Ok(response),
        },
    };
    store::delete_box(&mut *app.client().await?, &person, signed.as_ref().map(|(key, revision)| (key.as_slice(), revision.as_slice()))).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn deleted_boxes(State(app): Shared, Extension(person): Extension<Person>) -> Answer {
    Ok(Json(store::deleted_boxes(&mut *app.client().await?, &person.subject).await?).into_response())
}

async fn put_back(State(app): Shared, Extension(person): Extension<Person>, Path(revision): Path<String>, method: Method, uri: Uri, headers: HeaderMap) -> Answer {
    let signer = caller(&headers, &method, &uri, b"");
    Ok(Json(store::put_back(&mut *app.client().await?, &person, signer.as_deref(), &id(&revision)?).await?).into_response())
}

async fn delete_person(State(app): Shared, Path(subject): Path<String>, headers: HeaderMap) -> Answer {
    // An HMAC of both under a throwaway key compares them in the same time whatever they hold.
    let allowed = match (&app.internal_token, bearer(&headers)) {
        (Some(expected), Some(given)) => {
            let key = hmac::Key::generate(hmac::HMAC_SHA256, &ring::rand::SystemRandom::new()).map_err(|_| Refusal::Unavailable)?;
            hmac::verify(&key, given.as_bytes(), hmac::sign(&key, expected.as_bytes()).as_ref()).is_ok()
        }
        _ => false,
    };
    if !allowed {
        return Ok(error(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    if subject.is_empty() || subject.len() > 128 {
        return Ok(bad_request());
    }
    store::erase(&mut *app.client().await?, &subject).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
