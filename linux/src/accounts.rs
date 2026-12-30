//! The two services behind an account: sign-in, and the locked box with its approval requests. Neither decides which
//! devices trust each other; the session client does. The refresh token is kept like the pairing data (an owner-only file
//! beside it), the access token only in memory, and nothing here writes a log.
//!
//! Every call blocks: they run on a thread of their own (`account::off`). An error is one word: `offline`, `signed_out`,
//! `unavailable`, `browser`, `browser_cancelled`, `cancelled`, or the service's own code.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use bridgey_core::{crypto, Storage};
use serde_json::{json, Value};

use crate::edition;
use crate::paths;

const CLIENT: &str = "desktop";
const CALLBACK: &str = "/oauth/callback";
/// Signing in inside the app names the client with this; nothing listens there.
const IN_APP_REDIRECT: &str = "http://127.0.0.1/oauth/callback";
const SCOPES: &str = "openid email offline_access";
const STORE_KEY: &str = "signin";
/// After a deletion the service refuses tokens made before it for this long.
const AFTER_DELETION: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 6 });
const MAX_ANSWER: u64 = 8 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub sign_up: bool,
    pub google: bool,
    pub min_password: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { sign_up: true, google: true, min_password: 1 }
    }
}

/// The locked box as the service has it. Only the session client reads what is inside.
#[derive(Clone, Debug, PartialEq)]
pub struct LockedBox {
    pub sealed: String,
    pub revision: String,
    /// Everything the service said about it, for the session client.
    pub answer: Value,
    /// The signed call that puts it back first, for one that was deleted.
    pub put_back: Option<Signed>,
}

/// A call to the box service that the session client signed, sent byte for byte.
#[derive(Clone, Debug, PartialEq)]
pub struct Signed {
    pub method: &'static str,
    pub path: String,
    pub body: String,
    pub writer: String,
    pub signature: String,
}

impl Signed {
    /// One the session client made whole.
    pub fn read(call: &Value) -> Option<Signed> {
        let method = ["GET", "PUT", "POST", "DELETE"].into_iter().find(|m| call["method"] == *m)?;
        let part = |k: &str| call[k].as_str().unwrap_or_default().to_string();
        Some(Signed { method, path: text(call, "path")?, body: part("body"), writer: part("writer"), signature: part("signature") })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    Box(LockedBox),
    /// Nothing changed since the revision asked about.
    Same,
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    pub id: String,
    pub state: String,
    pub offer: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Wrote {
    Written(String),
    /// Someone wrote first: read, merge and write again.
    Changed,
    /// This computer was removed, or was never listed. Not tried again.
    NotAWriter,
}

pub struct Request {
    method: &'static str,
    url: String,
    headers: Vec<(&'static str, String)>,
    /// Its type and text.
    body: Option<(&'static str, String)>,
}

pub struct Reply {
    status: u16,
    body: Value,
}

type Transport = Box<dyn Fn(&Request) -> Result<Reply, String> + Send + Sync>;
type Core = Box<dyn Fn(Value) -> Value + Send + Sync>;

pub struct Service {
    sign_in: String,
    boxes: String,
    store: Box<dyn Storage>,
    transport: Transport,
    kept: Mutex<Option<Value>>,
    access: Mutex<Option<(String, Instant)>>,
    refreshing: Mutex<()>,
    /// The service refused to renew the sign-in, and nobody has been told yet.
    ended: AtomicBool,
    /// One box job at a time, and the revision last read or written.
    revision: Mutex<Option<String>>,
    /// The session client, which signs the calls that only a listed device may make.
    core: OnceLock<Core>,
}

fn base(url: &str) -> String {
    if url.starts_with("https://") && url.len() > "https://".len() { url.trim_end_matches('/').to_string() } else { String::new() }
}

/// Https only and no redirects: a password or token goes to the address in the edition file or nowhere.
fn http() -> Transport {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .user_agent(format!("Bridgey-Linux/{}", edition::VERSION_NAME))
        .build()
        .into();
    Box::new(move |r| {
        let answer = match &r.body {
            // A deletion signed with its revision carries a body too.
            Some((kind, text)) if r.method == "DELETE" => {
                let mut q = agent.delete(&r.url).force_send_body().header("content-type", *kind);
                for (name, value) in &r.headers {
                    q = q.header(*name, value.as_str());
                }
                q.send(text.as_str())
            }
            Some((kind, text)) => {
                let mut q = if r.method == "PUT" { agent.put(&r.url) } else { agent.post(&r.url) };
                q = q.header("content-type", *kind);
                for (name, value) in &r.headers {
                    q = q.header(*name, value.as_str());
                }
                q.send(text.as_str())
            }
            None if r.method == "POST" => {
                let mut q = agent.post(&r.url);
                for (name, value) in &r.headers {
                    q = q.header(*name, value.as_str());
                }
                q.send_empty()
            }
            None => {
                let mut q = if r.method == "DELETE" { agent.delete(&r.url) } else { agent.get(&r.url) };
                for (name, value) in &r.headers {
                    q = q.header(*name, value.as_str());
                }
                q.call()
            }
        };
        let mut answer = answer.map_err(|_| "offline".to_string())?;
        let status = answer.status().as_u16();
        let text = answer.body_mut().with_config().limit(MAX_ANSWER).read_to_string().map_err(|_| "offline".to_string())?;
        Ok(Reply { status, body: serde_json::from_str(&text).unwrap_or(Value::Null) })
    })
}

/// One part of a query or a form (RFC 3986 unreserved characters stay).
fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn decode(text: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let digit = |b: Option<u8>| (b? as char).to_digit(16);
                (digit(bytes.next())? * 16 + digit(bytes.next())?) as u8
            }
            b => b,
        });
    }
    String::from_utf8(out).ok()
}

fn fields(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={}", encode(v))).collect::<Vec<_>>().join("&")
}

fn secret() -> String {
    crypto::b64url(&crypto::random::<32>())
}

fn challenge(verifier: &str) -> String {
    crypto::b64url(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()).as_ref())
}

fn text(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn expect(reply: Reply) -> Result<Value, String> {
    match reply.status {
        200..=299 => Ok(reply.body),
        500.. => Err("unavailable".into()),
        // The two services write this one differently.
        _ => Err(text(&reply.body, "code").or_else(|| text(&reply.body, "error")).map(|c| if c == "SIGN_IN_AGAIN" { "sign_in_again".into() } else { c }).unwrap_or_else(|| "unavailable".into())),
    }
}

/// The address (for the screen) or the person in the ID token, which came straight from the token endpoint over TLS.
fn claim_in(id_token: &str, claim: &str) -> String {
    let claims = id_token.split('.').nth(1).and_then(crypto::unb64url).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    claims.and_then(|c| text(&c, claim)).unwrap_or_default()
}

/// The authorisation code in the browser's return, when it answers our own request to the right service.
fn code_in(query: &str, state: &str, issuer: &str) -> Result<String, String> {
    let mut values: std::collections::HashMap<String, String> = Default::default();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (Some(k), Some(v)) = (decode(k), decode(v)) else { return Err("browser".into()) };
        // A value given twice could be read two ways.
        if values.insert(k, v).is_some() {
            return Err("browser".into());
        }
    }
    let get = |k: &str| values.get(k).map(String::as_str).unwrap_or_default();
    if !crypto::ct_eq(get("state").as_bytes(), state.as_bytes()) || get("iss") != issuer {
        return Err("browser".into());
    }
    match (get("error"), get("code")) {
        ("access_denied", _) => Err("browser_cancelled".into()),
        ("", code) if !code.is_empty() => Ok(code.to_string()),
        _ => Err("browser".into()),
    }
}

/// The query of a request for the return address, or None for any other request.
fn callback_query(line: &str) -> Option<&str> {
    let mut parts = line.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if method != "GET" || !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return None;
    }
    target.strip_prefix(CALLBACK)?.strip_prefix('?')
}

/// The first line of a request, once its head has arrived whole.
fn first_line(stream: &mut TcpStream) -> Option<String> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    while head.len() < 16 * 1024 && !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf) {
            Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
            _ => return None,
        }
    }
    let end = head.windows(2).position(|w| w == b"\r\n")?;
    String::from_utf8(head[..end].to_vec()).ok()
}

fn answer(stream: &mut TcpStream, status: &str, words: &str) {
    let page = format!("<!doctype html><meta charset=\"utf-8\"><title>Bridgey</title><p style=\"font:18px system-ui;margin:3em\">{words}</p>");
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        page.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(page.as_bytes()));
}

impl Service {
    /// The services the edition names (none for now: Google and email are hidden). A test profile may name others.
    pub fn new(store: Box<dyn Storage>) -> Service {
        let env = |name: &str, fallback: &str| paths::is_separate_profile().then(|| std::env::var(name).ok()).flatten().filter(|v| !v.is_empty()).unwrap_or_else(|| fallback.to_string());
        Service::with(&env("BRIDGEY_ACCOUNTS_SIGN_IN_URL", edition::ACCOUNTS_SIGN_IN_URL), &env("BRIDGEY_ACCOUNTS_BOX_URL", edition::ACCOUNTS_BOX_URL), store, http())
    }

    fn with(sign_in: &str, boxes: &str, store: Box<dyn Storage>, transport: Transport) -> Service {
        let kept = store.load(STORE_KEY).ok().flatten().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(|v| v["refresh"].is_string());
        Service { sign_in: base(sign_in), boxes: base(boxes), store, transport, kept: Mutex::new(kept), access: Mutex::default(), refreshing: Mutex::default(), ended: AtomicBool::new(false), revision: Mutex::default(), core: OnceLock::new() }
    }

    pub fn set_core(&self, core: impl Fn(Value) -> Value + Send + Sync + 'static) {
        let _ = self.core.set(Box::new(core));
    }

    /// False while the edition names no services: Google and email are hidden.
    pub fn available(&self) -> bool {
        !self.sign_in.is_empty() && !self.boxes.is_empty()
    }

    pub fn signed_in(&self) -> bool {
        self.available() && self.kept.lock().unwrap().is_some()
    }

    pub fn email(&self) -> String {
        self.kept.lock().unwrap().as_ref().and_then(|k| text(k, "email")).unwrap_or_default()
    }

    /// Signed in through the browser, so this app may have no password to ask for.
    pub fn by_browser(&self) -> bool {
        self.kept.lock().unwrap().as_ref().is_some_and(|k| k["browser"] == true)
    }

    /// True once after the service ended the sign-in. Not when the person signed out.
    pub fn take_ended(&self) -> bool {
        self.ended.swap(false, Ordering::Relaxed)
    }

    fn issuer(&self) -> String {
        format!("{}/api/auth", self.sign_in)
    }

    pub fn delete_page(&self) -> String {
        format!("{}/delete-account", self.sign_in)
    }

    // ---- Requests ----

    fn send(&self, r: Request) -> Result<Reply, String> {
        if !self.available() {
            return Err("unavailable".into());
        }
        (self.transport)(&r)
    }

    fn native(&self, path: &str, body: Value) -> Request {
        Request { method: "POST", url: format!("{}/native/v1/{path}", self.sign_in), headers: vec![], body: Some(("application/json", body.to_string())) }
    }

    fn form(&self, path: &str, pairs: &[(&str, &str)]) -> Request {
        Request { method: "POST", url: format!("{}{path}", self.issuer()), headers: vec![], body: Some(("application/x-www-form-urlencoded", fields(pairs))) }
    }

    fn signed(&self, call: &Signed) -> Request {
        Request {
            method: call.method,
            url: format!("{}{}", self.boxes, call.path),
            headers: vec![("bridgey-writer", call.writer.clone()), ("bridgey-signature", call.signature.clone())],
            body: (!call.body.is_empty()).then(|| ("application/json", call.body.clone())),
        }
    }

    /// A call for listed devices, signed for this very method, path and body. The session client signs it, or says that
    /// this computer is on no list.
    pub fn sign(&self, method: &'static str, path: String, body: String) -> Result<Signed, String> {
        let core = self.core.get().ok_or("unavailable")?;
        let answer = core(json!({"op": "box.call", "method": method, "path": path, "body": body}));
        if answer["ok"] != true {
            return Err("not_a_writer".into());
        }
        let part = |k: &str| answer[k].as_str().unwrap_or_default().to_string();
        Ok(Signed { method, path, body, writer: part("writer"), signature: part("signature") })
    }

    fn listed(&self, method: &'static str, path: String, body: Option<Value>) -> Result<Value, String> {
        let call = self.sign(method, path, body.map(|b| b.to_string()).unwrap_or_default())?;
        self.send_signed(&call)
    }

    pub fn send_signed(&self, call: &Signed) -> Result<Value, String> {
        expect(self.authorised(|| self.signed(call))?)
    }

    fn boxed(&self, method: &'static str, path: &str, body: Option<Value>) -> Request {
        Request { method, url: format!("{}{path}", self.boxes), headers: vec![], body: body.map(|b| ("application/json", b.to_string())) }
    }

    /// With the access token: renewed once when it is refused, and once after a deletion elsewhere.
    fn authorised(&self, make: impl Fn() -> Request) -> Result<Reply, String> {
        let mut token = self.token(None)?;
        for again in [false, true] {
            let mut r = make();
            r.headers.push(("authorization", format!("Bearer {token}")));
            let reply = self.send(r)?;
            match (reply.status, again) {
                (401 | 410, false) => {
                    if reply.status == 410 {
                        std::thread::sleep(AFTER_DELETION);
                    }
                    token = self.token(Some(&token))?;
                }
                (401, true) => break,
                _ => return Ok(reply),
            }
        }
        self.forget();
        self.ended.store(true, Ordering::Relaxed);
        Err("signed_out".into())
    }

    /// `refused` is the token the service just refused, so that two calls at once renew it once.
    fn token(&self, refused: Option<&str>) -> Result<String, String> {
        let _one = self.refreshing.lock().unwrap();
        let kept = self.kept.lock().unwrap().clone().ok_or("signed_out")?;
        if let Some((token, until)) = self.access.lock().unwrap().as_ref() {
            if Some(token.as_str()) != refused && Instant::now() < *until {
                return Ok(token.clone());
            }
        }
        let refresh = text(&kept, "refresh").ok_or("signed_out")?;
        let reply = self.send(self.form("/oauth2/token", &[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", CLIENT), ("resource", &self.boxes)]))?;
        // Signed out meanwhile, or signed in anew: this answer belongs to a sign-in that is over, and saving it would look like
        // a stolen token to the service.
        if self.kept.lock().unwrap().as_ref() != Some(&kept) {
            return Err("signed_out".into());
        }
        if reply.body["error"] == "invalid_grant" {
            self.forget();
            self.ended.store(true, Ordering::Relaxed);
            return Err("signed_out".into());
        }
        self.take(&expect(reply)?, kept.clone(), Some(&kept))
    }

    /// Keeps the new refresh token before anything uses the access token that came with it. `of`: the sign-in it renews, which
    /// has to be the one still there.
    fn take(&self, answer: &Value, mut record: Value, of: Option<&Value>) -> Result<String, String> {
        let access = text(answer, "access_token").ok_or("unavailable")?;
        for (from, to) in [("refresh_token", "refresh"), ("id_token", "id")] {
            if let Some(v) = text(answer, from) {
                record[to] = json!(v);
            }
        }
        if !record["refresh"].is_string() {
            return Err("unavailable".into());
        }
        {
            let mut kept = self.kept.lock().unwrap();
            if of.is_some() && kept.as_ref() != of {
                return Err("signed_out".into());
            }
            self.store.store(STORE_KEY, record.to_string().as_bytes()).map_err(|_| "storage")?;
            *kept = Some(record);
        }
        let seconds = answer["expires_in"].as_u64().unwrap_or(60).saturating_sub(30);
        *self.access.lock().unwrap() = Some((access.clone(), Instant::now() + Duration::from_secs(seconds)));
        Ok(access)
    }

    fn forget(&self) {
        let mut kept = self.kept.lock().unwrap();
        *kept = None;
        *self.access.lock().unwrap() = None;
        let _ = self.store.remove(STORE_KEY);
    }

    // ---- Signing in ----

    pub fn options(&self) -> Result<Options, String> {
        let body = expect(self.send(Request { method: "GET", url: format!("{}/native/v1/config?client_id={CLIENT}", self.sign_in), headers: vec![], body: None })?)?;
        Ok(Options { sign_up: body["sign_up"] == true, google: body["google"] == true, min_password: body["password"]["min_length"].as_u64().unwrap_or(1) as usize })
    }

    /// Emails a six-digit code. The answer is the same whether or not the address has an account.
    pub fn sign_up(&self, email: &str) -> Result<(), String> {
        expect(self.send(self.native("sign-up", json!({"client_id": CLIENT, "email": email})))?).map(|_| ())
    }

    /// Emails a link to choose a new password.
    pub fn reset_password(&self, email: &str) -> Result<(), String> {
        expect(self.send(self.native("password-reset", json!({"client_id": CLIENT, "email": email})))?).map(|_| ())
    }

    pub fn password(&self, email: &str, password: &str) -> Result<(), String> {
        self.in_app(json!({"type": "password", "email": email, "password": password}))
    }

    /// Finishes making an account with the emailed code.
    pub fn email_code(&self, email: &str, code: &str, password: &str) -> Result<(), String> {
        self.in_app(json!({"type": "email_code", "email": email, "code": code, "password": password}))
    }

    fn in_app(&self, credential: Value) -> Result<(), String> {
        let (verifier, state) = (secret(), secret());
        let answer = expect(self.send(self.native(
            "authorize",
            json!({
                "client_id": CLIENT, "redirect_uri": IN_APP_REDIRECT, "scope": SCOPES, "resource": self.boxes,
                "code_challenge": challenge(&verifier), "code_challenge_method": "S256", "state": state, "credential": credential,
            }),
        ))?)?;
        let code = text(&answer, "authorization_code").filter(|_| answer["state"] == state.as_str() && answer["iss"] == self.issuer().as_str()).ok_or("unavailable")?;
        self.redeem(&code, &verifier, IN_APP_REDIRECT, false)
    }

    /// Continue with Google: the system browser, back to a loopback address with PKCE. One answer and no more.
    pub fn browser(&self, open: impl FnOnce(String), cancel: &AtomicBool) -> Result<(), String> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| "browser")?;
        let port = listener.local_addr().map_err(|_| "browser")?.port();
        listener.set_nonblocking(true).map_err(|_| "browser")?;
        let redirect = format!("http://127.0.0.1:{port}{CALLBACK}");
        let (verifier, state) = (secret(), secret());
        open(format!(
            "{}/oauth2/authorize?{}",
            self.issuer(),
            fields(&[
                ("response_type", "code"),
                ("client_id", CLIENT),
                ("redirect_uri", &redirect),
                ("scope", SCOPES),
                ("resource", &self.boxes),
                ("code_challenge", &challenge(&verifier)),
                ("code_challenge_method", "S256"),
                ("state", &state),
            ])
        ));
        let until = Instant::now() + Duration::from_secs(600);
        let query = loop {
            if cancel.load(Ordering::Relaxed) || Instant::now() > until {
                return Err("cancelled".into());
            }
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            match first_line(&mut stream).as_deref().and_then(callback_query) {
                Some(query) => {
                    answer(&mut stream, "200 OK", crate::i18n::t("account.browser_done"));
                    break query.to_string();
                }
                None => answer(&mut stream, "404 Not Found", "Not found."),
            }
        };
        drop(listener);
        let code = code_in(&query, &state, &self.issuer())?;
        self.redeem(&code, &verifier, &redirect, true)
    }

    fn redeem(&self, code: &str, verifier: &str, redirect: &str, browser: bool) -> Result<(), String> {
        let answer = expect(self.send(self.form(
            "/oauth2/token",
            &[("grant_type", "authorization_code"), ("code", code), ("code_verifier", verifier), ("redirect_uri", redirect), ("client_id", CLIENT), ("resource", &self.boxes)],
        ))?)?;
        let claim = |c: &str| text(&answer, "id_token").map(|t| claim_in(&t, c)).unwrap_or_default();
        let record = json!({"email": claim("email"), "person": claim("sub"), "browser": browser});
        let before = {
            // Nothing else touches the sign-in while one takes the place of another.
            let _one = self.refreshing.lock().unwrap();
            let before = self.kept.lock().unwrap().clone();
            if before.as_ref().is_some_and(|b| b["person"] != record["person"]) {
                // Asked to sign in again, and somebody else did: this computer stays with the account it has.
                self.revoke(&answer, "refresh_token");
                return Err("other_person".into());
            }
            self.take(&answer, record, None)?;
            before
        };
        *self.revision.lock().unwrap() = None;
        // The new one is saved; the one it replaces would stay until it runs out.
        if let Some(before) = before {
            self.revoke(&before, "refresh");
        }
        Ok(())
    }

    /// Ends one sign-in at the service, when it can be reached.
    fn revoke(&self, record: &Value, key: &str) {
        if let Some(refresh) = text(record, key) {
            let _ = self.send(self.form("/oauth2/revoke", &[("token", &refresh), ("token_type_hint", "refresh_token"), ("client_id", CLIENT)]));
        }
    }

    /// Ends this sign-in here in any case, and at the service when it can be reached.
    pub fn sign_out(&self) {
        let kept = self.kept.lock().unwrap().clone();
        self.forget();
        self.reset();
        if let Some(kept) = kept.filter(|_| self.available()) {
            self.revoke(&kept, "refresh");
        }
    }

    /// Ends every sign-in but this one. Without a password only within ten minutes of signing in, else `sign_in_again`.
    pub fn sign_out_others(&self) -> Result<(), String> {
        expect(self.authorised(|| self.native("sign-out", json!({"client_id": CLIENT, "keep_this": true})))?).map(|_| ())
    }

    /// Deletes the account and, through the sign-in service, the box.
    pub fn delete(&self, password: &str) -> Result<(), String> {
        expect(self.authorised(|| self.native("account/delete", json!({"client_id": CLIENT, "credential": {"type": "password", "password": password}})))?)?;
        self.forget();
        Ok(())
    }

    /// What both services hold about the person, for Save a copy.
    pub fn export(&self) -> Result<Value, String> {
        let sign_in = expect(self.authorised(|| Request { method: "GET", url: format!("{}/native/v1/account/export?client_id={CLIENT}", self.sign_in), headers: vec![], body: None })?)?;
        let held = expect(self.authorised(|| self.boxed("GET", "/v1/export", None))?)?;
        Ok(json!({"signIn": sign_in, "box": held}))
    }

    // ---- The box ----

    /// `known` is a revision already read: `Same` when it has not changed.
    pub fn read_box(&self, known: Option<&str>) -> Result<Found, String> {
        let reply = self.authorised(|| {
            let mut r = self.boxed("GET", "/v1/box", None);
            if let Some(known) = known {
                r.headers.push(("if-none-match", format!("\"{known}\"")));
            }
            r
        })?;
        match reply.status {
            304 => Ok(Found::Same),
            404 => Ok(Found::None),
            _ => locked(&expect(reply)?).map(Found::Box),
        }
    }

    /// Another list, another account or a box put back: what was read before says nothing any more.
    pub fn reset(&self) {
        *self.revision.lock().unwrap() = None;
    }

    fn put(&self, write: &Value) -> Result<Wrote, String> {
        let part = |k: &str| write[k].as_str().unwrap_or_default().to_string();
        let call = Signed { method: "PUT", path: "/v1/box".into(), body: part("body"), writer: part("writer"), signature: part("signature") };
        let reply = self.authorised(|| self.signed(&call))?;
        match reply.status {
            412 => Ok(Wrote::Changed),
            403 if matches!(reply.body["error"].as_str(), Some("not_a_writer" | "recovery_key_only")) => Ok(Wrote::NotAWriter),
            _ => text(&expect(reply)?, "revision").map(Wrote::Written).ok_or_else(|| "unavailable".into()),
        }
    }

    /// The boxes somebody deleted that the service still has, as it answers.
    pub fn deleted(&self) -> Result<Vec<Value>, String> {
        Ok(expect(self.authorised(|| self.boxed("GET", "/v1/box/deleted", None))?)?["boxes"].as_array().cloned().unwrap_or_default())
    }

    /// Deletes the box of a list that this computer has left behind; the sign-in stays. Signed by a listed device, or
    /// without `call` only within ten minutes of signing in (`sign_in_again`). Only after the person said so.
    pub fn delete_box(&self, call: Option<&Signed>) -> Result<(), String> {
        expect(self.authorised(|| call.map_or_else(|| self.boxed("DELETE", "/v1/account", None), |c| self.signed(c)))?)?;
        std::thread::sleep(AFTER_DELETION);
        let old = self.access.lock().unwrap().as_ref().map(|(t, _)| t.clone());
        self.token(old.as_deref()).map(|_| ())
    }

    /// Brings the box and this computer together. The session client merges, decides and signs; this moves bytes and
    /// answers 412 by reading again. With `key_unsaved` a box under that key waits until it is saved.
    pub fn sync(&self, core: &dyn Fn(Value) -> Value, mut write: bool, key_unsaved: bool) -> Result<BoxState, String> {
        let mut revision = self.revision.lock().unwrap();
        let mut state = BoxState::Fine;
        for _ in 0..4 {
            let found = self.read_box(revision.as_deref())?;
            if let Found::Box(b) = &found {
                let read = core(b.read("box.read"));
                if read["ok"] != true {
                    let error = read["error"].as_str().unwrap_or("invalid");
                    return if matches!(error, "other_list" | "not_listed" | "cannot_open") { Ok(BoxState::Lost) } else { Err(error.into()) };
                }
                if read["earlier"] == true {
                    return Ok(BoxState::Earlier(Signed::read(&read["call"])));
                }
                *revision = Some(b.revision.clone());
                if read["rolledBack"] == true {
                    state = BoxState::WentBack;
                }
                write |= read["write"] == true;
            }
            // There was one, and it was deleted. Never made again without asking.
            if found == Found::None && core(json!({"op": "box.none"}))["lost"] == true {
                return Ok(BoxState::Lost);
            }
            if !write || key_unsaved {
                return Ok(state);
            }
            let made = core(json!({"op": "box.write"}));
            if made["ok"] != true || !made["write"].is_object() {
                return Ok(state);
            }
            match self.put(&made["write"])? {
                Wrote::Written(new) => {
                    core(json!({"op": "box.wrote", "revision": new}));
                    *revision = Some(new);
                    return Ok(state);
                }
                // Somebody wrote first, or removed this computer: read what there is now.
                Wrote::Changed => write = true,
                Wrote::NotAWriter => write = false,
            }
            *revision = None;
        }
        Err("unavailable".into())
    }

    /// The box a restore made, already signed. A refusal leaves everything as it was.
    pub fn put_restored(&self, core: &dyn Fn(Value) -> Value, write: &Value) -> Result<Wrote, String> {
        let mut revision = self.revision.lock().unwrap();
        let wrote = self.put(write)?;
        if let Wrote::Written(new) = &wrote {
            core(json!({"op": "box.wrote", "revision": new}));
            *revision = Some(new.clone());
        }
        Ok(wrote)
    }

    // ---- Approval requests ----

    pub fn ask(&self, offer: &str) -> Result<String, String> {
        text(&expect(self.authorised(|| self.boxed("POST", "/v1/approvals", Some(json!({"offer": offer}))))?)?, "id").ok_or_else(|| "unavailable".into())
    }

    pub fn approvals(&self) -> Result<Vec<Approval>, String> {
        let body = self.listed("GET", "/v1/approvals".into(), None)?;
        Ok(body["approvals"].as_array().into_iter().flatten().filter_map(approval).collect())
    }

    /// None once the request is gone: expired or cancelled.
    pub fn approval(&self, id: &str) -> Result<Option<Approval>, String> {
        let reply = self.authorised(|| self.boxed("GET", &format!("/v1/approvals/{}", encode(id)), None))?;
        if reply.status == 404 {
            return Ok(None);
        }
        Ok(approval(&expect(reply)?))
    }

    /// Lets the asking device know that this one is on its way. It adds nobody.
    pub fn answer(&self, id: &str) -> Result<(), String> {
        self.listed("POST", format!("/v1/approvals/{}/answer", encode(id)), Some(json!({"reply": crypto::b64url(br#"{"v":1}"#)}))).map(|_| ())
    }

    /// Not me: the service refuses new requests for a day.
    pub fn decline(&self, id: &str) -> Result<(), String> {
        self.listed("POST", format!("/v1/approvals/{}/decline", encode(id)), None).map(|_| ())
    }

    pub fn withdraw(&self, id: &str) -> Result<(), String> {
        expect(self.authorised(|| self.boxed("DELETE", &format!("/v1/approvals/{}", encode(id)), None))?).map(|_| ())
    }
}

/// What bringing the locked box and this computer together came to.
#[derive(Clone, Debug, PartialEq)]
pub enum BoxState {
    /// Both have the same, or there was nothing to do.
    Fine,
    /// The box is gone, or is not this list's any more. The session client says so with `box_lost`; nothing is written.
    Lost,
    /// The service lacks what it had before.
    WentBack,
    /// The box is of the list this computer left behind when it started again. The call takes it away.
    Earlier(Option<Signed>),
}

impl LockedBox {
    /// To the session client, with everything the service said about it.
    fn read(&self, op: &str) -> Value {
        let mut command = json!({"op": op, "box": self.sealed, "revision": self.revision});
        for key in ["writers", "recoveryWriter"] {
            if let Some(v) = self.answer.get(key) {
                command[key] = v.clone();
            }
        }
        command
    }
}

pub fn locked(body: &Value) -> Result<LockedBox, String> {
    match (text(body, "box"), text(body, "revision")) {
        (Some(sealed), Some(revision)) => Ok(LockedBox { sealed, revision, answer: body.clone(), put_back: None }),
        _ => Err("unavailable".into()),
    }
}

fn approval(a: &Value) -> Option<Approval> {
    Some(Approval { id: text(a, "id")?, state: text(a, "state")?, offer: text(a, "offer").unwrap_or_default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridgey_core::MemoryStorage;
    use std::sync::Arc;

    type Log = Arc<Mutex<Vec<(String, String)>>>;

    fn service(signed_in: bool, script: impl Fn(&str, &str) -> (u16, Value) + Send + Sync + 'static) -> (Service, Log) {
        let store = MemoryStorage::default();
        if signed_in {
            store.store(STORE_KEY, br#"{"refresh":"r0","email":"a@example.test"}"#).unwrap();
        }
        let log = Log::default();
        let asked = log.clone();
        let transport: Transport = Box::new(move |r| {
            let path = r.url.split("example.test").nth(1).unwrap_or_default();
            let call = format!("{} {}", r.method, path.split('?').next().unwrap_or_default());
            let body = r.body.as_ref().map(|b| b.1.clone()).unwrap_or_default();
            asked.lock().unwrap().push((call.clone(), body.clone()));
            let (status, body) = script(&call, &body);
            Ok(Reply { status, body })
        });
        (Service::with("https://auth.example.test", "https://box.example.test/", Box::new(store), transport), log)
    }

    fn tokens() -> Value {
        json!({"access_token": "a1", "refresh_token": "r1", "expires_in": 300})
    }

    #[test]
    fn a_password_sign_in_binds_the_code_to_this_app_and_keeps_only_the_refresh_token() {
        let (s, log) = service(false, |call, body| match call {
            "POST /native/v1/authorize" => {
                let asked: Value = serde_json::from_str(body).unwrap();
                (200, json!({"authorization_code": "c1", "state": asked["state"], "iss": "https://auth.example.test/api/auth"}))
            }
            _ => (200, tokens()),
        });
        s.password("a@example.test", "long password").unwrap();
        let log = log.lock().unwrap();
        let asked: Value = serde_json::from_str(&log[0].1).unwrap();
        let verifier = log[1].1.split('&').find_map(|p| p.strip_prefix("code_verifier=")).unwrap();
        assert_eq!(asked["code_challenge"], challenge(verifier).as_str());
        assert_eq!(asked["resource"], "https://box.example.test");
        let kept = String::from_utf8(s.store.load(STORE_KEY).unwrap().unwrap()).unwrap();
        assert!(kept.contains("r1") && !kept.contains("a1") && !kept.contains("long password"));
    }

    #[test]
    fn an_answer_for_another_request_is_refused() {
        let (s, log) = service(false, |_, _| (200, json!({"authorization_code": "c1", "state": "another", "iss": "https://auth.example.test/api/auth"})));
        assert!(s.password("a@example.test", "x").is_err());
        assert_eq!(log.lock().unwrap().len(), 1);
        assert!(!s.signed_in());
    }

    #[test]
    fn an_ended_sign_in_is_forgotten() {
        let (s, _) = service(true, |call, _| if call.ends_with("token") { (400, json!({"error": "invalid_grant"})) } else { (401, Value::Null) });
        assert!(s.signed_in());
        assert_eq!(s.read_box(None), Err("signed_out".into()));
        assert!(!s.signed_in() && s.take_ended() && !s.take_ended());
        assert_eq!(s.store.load(STORE_KEY).unwrap(), None);
    }

    /// Signed out while a refresh was on its way: its answer is dropped, not saved.
    #[test]
    fn the_answer_to_a_refresh_is_dropped_once_signed_out() {
        let there: Arc<std::sync::OnceLock<std::sync::Weak<Service>>> = Arc::default();
        let inside = there.clone();
        let (s, _) = service(true, move |call, _| {
            if call.ends_with("token") {
                inside.get().and_then(std::sync::Weak::upgrade).unwrap().forget();
            }
            (200, tokens())
        });
        let s = Arc::new(s);
        there.set(Arc::downgrade(&s)).unwrap();
        assert_eq!(s.read_box(None), Err("signed_out".into()));
        assert!(!s.signed_in() && !s.take_ended());
        assert_eq!(s.store.load(STORE_KEY).unwrap(), None);
    }

    #[test]
    fn the_browsers_answer_must_be_ours() {
        assert_eq!(code_in("code=c%2F1&state=s&iss=i", "s", "i"), Ok("c/1".into()));
        for bad in ["code=c&state=x&iss=i", "code=c&state=s", "code=c&state=s&state=s&iss=i", "state=s&iss=i", "code=c&state=s&iss=%zz"] {
            assert_eq!(code_in(bad, "s", "i"), Err("browser".into()), "{bad}");
        }
        assert_eq!(code_in("error=access_denied&state=s&iss=i", "s", "i"), Err("browser_cancelled".into()));
        assert_eq!(callback_query("GET /oauth/callback?code=1 HTTP/1.1"), Some("code=1"));
        assert_eq!(callback_query("GET /favicon.ico HTTP/1.1"), None);
        assert_eq!(callback_query("POST /oauth/callback?code=1 HTTP/1.1"), None);
    }

    /// A box that disappeared is not made again by itself, and a box under a new recovery key waits until it is saved.
    #[test]
    fn the_box_is_written_only_when_it_may_be() {
        let script = |call: &str, _: &str| match call {
            "POST /api/auth/oauth2/token" => (200, tokens()),
            "PUT /v1/box" => (200, json!({"revision": "v1"})),
            _ => (404, json!({"error": "no_box"})),
        };
        let core = |lost: bool| {
            move |c: Value| match c["op"].as_str() {
                Some("box.write") => json!({"ok": true, "write": {"body": "{}", "writer": "w", "signature": "s"}}),
                Some("box.none") => json!({"ok": true, "lost": lost}),
                _ => json!({"ok": true}),
            }
        };
        let puts = |log: &Log| log.lock().unwrap().iter().filter(|(c, _)| c == "PUT /v1/box").count();

        let (s, log) = service(true, script);
        assert_eq!(s.sync(&core(true), true, false), Ok(BoxState::Lost));
        assert_eq!(s.sync(&core(false), true, true), Ok(BoxState::Fine));
        assert_eq!(puts(&log), 0);
        assert_eq!(s.sync(&core(false), true, false), Ok(BoxState::Fine));
        assert_eq!(puts(&log), 1);
    }

    /// The whole answer goes to the session client, which sees from it who may write the box now.
    #[test]
    fn a_box_of_another_list_is_lost_and_read_whole() {
        let (s, log) = service(true, |call, _| if call.ends_with("token") { (200, tokens()) } else { (200, json!({"box": "b", "revision": "v1", "writers": ["w1"], "recoveryWriter": "r1"})) });
        let seen = Mutex::new(Value::Null);
        let core = |c: Value| {
            *seen.lock().unwrap() = c;
            json!({"ok": false, "error": "not_listed"})
        };
        assert_eq!(s.sync(&core, true, false), Ok(BoxState::Lost));
        assert_eq!(*seen.lock().unwrap(), json!({"op": "box.read", "box": "b", "revision": "v1", "writers": ["w1"], "recoveryWriter": "r1"}));
        assert!(!log.lock().unwrap().iter().any(|(c, _)| c.starts_with("PUT")));
    }

    /// Bridgey was closed before the earlier list's box was replaced: nothing is written over it.
    #[test]
    fn the_box_of_the_earlier_list_is_left_alone() {
        let (s, log) = service(true, |call, _| if call.ends_with("token") { (200, tokens()) } else { (200, json!({"box": "b", "revision": "v1"})) });
        let core = |_| json!({"ok": true, "earlier": true, "call": {"method": "DELETE", "path": "/v1/account", "body": "{}", "writer": "w", "signature": "s"}});
        let Ok(BoxState::Earlier(Some(call))) = s.sync(&core, true, false) else { panic!() };
        assert_eq!((call.method, call.path.as_str()), ("DELETE", "/v1/account"));
        assert!(!log.lock().unwrap().iter().any(|(c, _)| c.starts_with("PUT") || c.starts_with("DELETE")));
    }

    #[test]
    fn calls_for_listed_devices_are_signed_by_the_session_client() {
        let (s, log) = service(true, |call, _| if call.ends_with("token") { (200, tokens()) } else { (200, json!({"approvals": []})) });
        s.set_core(|c| if c["path"] == "/v1/approvals" { json!({"ok": true, "writer": "w", "signature": "s"}) } else { json!({"ok": false, "error": "off"}) });
        assert_eq!(s.approvals(), Ok(vec![]));
        assert_eq!(s.decline("a1"), Err("not_a_writer".into()));
        assert!(!log.lock().unwrap().iter().any(|(c, _)| c.ends_with("/decline")));
    }

    /// Asked to sign in again, and somebody else did: the account stays. The same person's new sign-in ends the old one.
    #[test]
    fn signing_in_again_stays_with_the_same_person() {
        for (person, kept, ended) in [("p1", "r1", "r0"), ("p2", "r0", "r1")] {
            let token = format!("h.{}.s", crypto::b64url(json!({"sub": person, "email": "a@example.test"}).to_string().as_bytes()));
            let (s, log) = service(false, move |call, body| match call {
                "POST /native/v1/authorize" => {
                    let asked: Value = serde_json::from_str(body).unwrap();
                    (200, json!({"authorization_code": "c1", "state": asked["state"], "iss": "https://auth.example.test/api/auth"}))
                }
                "POST /api/auth/oauth2/token" => (200, json!({"access_token": "a1", "refresh_token": "r1", "id_token": token, "expires_in": 300})),
                _ => (200, Value::Null),
            });
            *s.kept.lock().unwrap() = Some(json!({"refresh": "r0", "person": "p1"}));
            assert_eq!(s.password("a@example.test", "x").err().as_deref(), (person == "p2").then_some("other_person"));
            assert_eq!(s.kept.lock().unwrap().as_ref().unwrap()["refresh"], kept);
            let log = log.lock().unwrap();
            let revoked: Vec<_> = log.iter().filter(|(c, _)| c.ends_with("/revoke")).collect();
            assert!(revoked.len() == 1 && revoked[0].1.contains(&format!("token={ended}&")));
        }
    }

    #[test]
    fn both_services_ask_for_a_new_sign_in_with_one_word() {
        let refused = |body: Value| expect(Reply { status: 403, body }).unwrap_err();
        assert_eq!(refused(json!({"code": "SIGN_IN_AGAIN"})), "sign_in_again");
        assert_eq!(refused(json!({"error": "sign_in_again"})), "sign_in_again");
    }
}
