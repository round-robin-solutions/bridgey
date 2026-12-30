//! Checks access tokens from the sign-in service's `bridgey` realm: signature, type, issuer, audience and expiry.
//!
//! Other realms sign with their own keys and name another issuer, so their tokens fail twice over. ID tokens share the
//! realm's keys; the `at+jwt` type is what keeps them out.

use hyper::Method;
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

const SKEW_S: i64 = 5;
const MAX_TOKEN: usize = 4_096;
/// A flood of tokens with unknown key IDs must not become a flood of requests to the sign-in service.
const MIN_FETCH_GAP: Duration = Duration::from_secs(30);
/// Keys are read again this often, so a retired one stops working.
const FRESH_FOR: Duration = Duration::from_secs(3_600);
/// While the sign-in service cannot be reached, its last keys are trusted this long.
const USABLE_FOR: Duration = Duration::from_secs(86_400);

#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub subject: String,
    /// Unix seconds.
    pub issued_at: i64,
    /// When the person last gave their password or used Google for this sign-in, in Unix seconds. A refresh does not
    /// change it. `None`: the sign-in service did not say, which never counts as recent.
    pub signed_in_at: Option<i64>,
    /// SHA-256 of the sign-in's ID, the same for all its tokens.
    pub sign_in: Vec<u8>,
}

impl Person {
    /// Whether the person signed in within the last `seconds`. A device that was removed is still signed in, but its
    /// sign-in is old.
    pub fn signed_in_within(&self, seconds: i64) -> bool {
        let now = crate::unix_ms() / 1_000;
        self.signed_in_at.is_some_and(|t| t <= now + SKEW_S && t > now - seconds)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refused {
    /// The token is not valid here. Deliberately says no more.
    Unauthorised,
    /// The realm's keys could not be read, so no token can be checked.
    Unavailable,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    typ: Option<String>,
    kid: Option<String>,
    crit: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Audience,
    sub: String,
    sid: String,
    signed_in_at: Option<i64>,
    exp: i64,
    iat: i64,
    nbf: Option<i64>,
    /// The app that asked, under either of its names.
    azp: Option<String>,
    client_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Default)]
struct Keys {
    by_id: HashMap<String, Vec<u8>>,
    read_at: Option<Instant>,
}

pub struct Verifier {
    issuer: String,
    audience: String,
    clients: Vec<String>,
    jwks_url: String,
    keys: RwLock<Keys>,
    last_attempt: tokio::sync::Mutex<Option<Instant>>,
}

impl Verifier {
    pub fn new(issuer: &str, audience: &str, clients: &[String], jwks_url: &str) -> Arc<Verifier> {
        Arc::new(Verifier {
            issuer: issuer.into(),
            audience: audience.into(),
            clients: clients.to_vec(),
            jwks_url: jwks_url.into(),
            keys: RwLock::default(),
            last_attempt: tokio::sync::Mutex::new(None),
        })
    }

    pub fn has_keys(&self) -> bool {
        self.keys.read().unwrap().read_at.is_some_and(|t| t.elapsed() < USABLE_FOR)
    }

    /// Reads the realm's keys, at most once per [MIN_FETCH_GAP]. A failure keeps the keys we have.
    pub async fn refresh(&self) {
        let mut last = self.last_attempt.lock().await;
        if last.is_some_and(|t| t.elapsed() < MIN_FETCH_GAP) {
            return;
        }
        *last = Some(Instant::now());
        match self.fetch().await {
            Ok(by_id) => *self.keys.write().unwrap() = Keys { by_id, read_at: Some(Instant::now()) },
            Err(e) => eprintln!("sign-in keys not read: {e}"),
        }
    }

    async fn fetch(&self) -> Result<HashMap<String, Vec<u8>>, String> {
        let (status, body) = crate::http::send(Method::GET, &self.jwks_url, None, None).await?;
        if status != 200 {
            return Err(format!("answered {status}"));
        }
        parse_keys(&body)
    }

    pub async fn verify(self: &Arc<Self>, raw: &str) -> Result<Person, Refused> {
        let now = crate::unix_ms() / 1_000;
        let unsigned = self.read(raw, now).ok_or(Refused::Unauthorised)?;
        if self.key(&unsigned.key_id).is_none() {
            self.refresh().await;
        } else if self.keys.read().unwrap().read_at.is_some_and(|t| t.elapsed() > FRESH_FOR) {
            let verifier = self.clone();
            tokio::spawn(async move { verifier.refresh().await });
        }
        if !self.has_keys() {
            return Err(Refused::Unavailable);
        }
        let key = self.key(&unsigned.key_id).ok_or(Refused::Unauthorised)?;
        UnparsedPublicKey::new(&ED25519, key).verify(unsigned.signed.as_bytes(), &unsigned.signature).map_err(|_| Refused::Unauthorised)?;
        Ok(unsigned.person)
    }

    fn key(&self, id: &str) -> Option<Vec<u8>> {
        self.keys.read().unwrap().by_id.get(id).cloned()
    }

    /// Everything but the signature. `None` for anything that could never be a token for this service.
    fn read<'a>(&self, raw: &'a str, now: i64) -> Option<Unsigned<'a>> {
        if raw.len() > MAX_TOKEN {
            return None;
        }
        let (signed, signature) = raw.rsplit_once('.')?;
        let (header, claims) = signed.split_once('.')?;
        let header: Header = serde_json::from_slice(&crate::decode(header)?).ok()?;
        if header.alg != "EdDSA" || !header.typ.is_some_and(|t| t.eq_ignore_ascii_case("at+jwt")) || header.crit.is_some() {
            return None;
        }
        let claims: Claims = serde_json::from_slice(&crate::decode(claims)?).ok()?;
        let for_us = match &claims.aud {
            Audience::One(a) => *a == self.audience,
            Audience::Many(list) => list.contains(&self.audience),
        };
        let mut apps = claims.azp.iter().chain(&claims.client_id).peekable();
        let from_client = self.clients.is_empty() || (apps.peek().is_some() && apps.all(|c| self.clients.contains(c)));
        let in_time = claims.exp > now.saturating_sub(SKEW_S) && claims.iat <= now + SKEW_S && claims.nbf.is_none_or(|t| t <= now + SKEW_S);
        let subject_ok = (1..=128).contains(&claims.sub.len()) && claims.sub.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
        if claims.sid.is_empty() || claims.iss != self.issuer || !for_us || !from_client || !in_time || !subject_ok {
            return None;
        }
        Some(Unsigned {
            signed,
            signature: crate::decode(signature)?,
            key_id: header.kid?,
            person: Person {
                subject: claims.sub,
                issued_at: claims.iat,
                signed_in_at: claims.signed_in_at,
                sign_in: ring::digest::digest(&ring::digest::SHA256, claims.sid.as_bytes()).as_ref().to_vec(),
            },
        })
    }
}

struct Unsigned<'a> {
    signed: &'a str,
    signature: Vec<u8>,
    key_id: String,
    person: Person,
}

fn parse_keys(body: &[u8]) -> Result<HashMap<String, Vec<u8>>, String> {
    #[derive(Deserialize)]
    struct Set {
        keys: Vec<serde_json::Value>,
    }
    let set: Set = serde_json::from_slice(body).map_err(|_| "not a key set")?;
    let keys: HashMap<_, _> = set
        .keys
        .iter()
        .filter_map(|k| {
            let field = |name: &str| k.get(name).and_then(|v| v.as_str());
            if field("kty") != Some("OKP") || field("crv") != Some("Ed25519") {
                return None;
            }
            let key = crate::decode(field("x")?).filter(|x| x.len() == 32)?;
            Some((field("kid")?.to_string(), key))
        })
        .collect();
    if keys.is_empty() {
        return Err("no usable keys".into());
    }
    Ok(keys)
}
