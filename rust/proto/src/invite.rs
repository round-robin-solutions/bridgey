//! Invites `v: 2`: pairing any two of a person's own devices away from each other (docs/mesh-and-codes.md 4.1,
//! docs/protocol.md "Invites for every device"). The one implementation: the core, the session client, the bridgey
//! command, Android and the Mac all make and read `v: 2` links here.
//!
//! ```text
//! link      = "bridgey://pair#" fragment
//! fragment  = base64url({"v":2,"s":secret,"c":control URL,"n":name,"p":platform,"x":expiry, Unix seconds})
//! rdv       = base64url(HMAC-SHA256(secret, "bridgey-invite-rdv-v2")[0..16])
//! sigKey    = HKDF-SHA256(secret, salt "", info "bridgey-invite-signal-v2", 32)
//! hash      = base64(SHA-256(fragment, as received))
//! transcript = bridgey-auth-v2 transcript \0 hash \0 initiator platform \0 responder platform
//! ```
//!
//! A `v: 1` server invite never reads as a `v: 2` one, nor the other way round, and neither falls back to the other.

use crate::{b64, derive};
use serde::Deserialize;
use serde_json::Value;

pub const LINK_PREFIX: &str = "bridgey://pair#";
/// How long an invite lasts, and how far the two clocks may differ.
pub const LIFETIME_S: u64 = 600;
pub const SKEW_S: u64 = 60;
/// The longest link or fragment read, and the longest name in characters.
pub const MAX_BYTES: usize = 1024;
pub const MAX_NAME: usize = 64;
/// The kinds of device an invite and a signed `pairing.confirm` may name. Anything else is refused.
pub const PLATFORMS: [&str; 5] = ["android", "macos", "windows", "linux", "cli"];

pub fn known_platform(platform: &str) -> bool {
    PLATFORMS.contains(&platform)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteError {
    /// Not a Bridgey invite, or not one this version reads.
    Invalid,
    /// A server's `v: 1` invite: its own path reads it.
    Version1,
    /// Past its expiry, or further ahead than an invite can be.
    Expired,
    /// Made for another control service than this device's.
    OtherService,
}

impl InviteError {
    pub fn as_str(self) -> &'static str {
        match self {
            InviteError::Invalid => "invalid",
            InviteError::Version1 => "version_1",
            InviteError::Expired => "expired",
            InviteError::OtherService => "other_service",
        }
    }
}

/// The fragment's JSON. Serde refuses a key given twice, a missing one and (here) an unknown one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    v: u64,
    s: String,
    c: String,
    n: String,
    p: String,
    x: u64,
}

#[derive(Clone)]
pub struct Invite {
    pub secret: [u8; 32],
    pub control_url: String,
    pub name: String,
    /// What the inviter says it is: only for the words before the code. The signed confirm decides.
    pub platform: String,
    pub expires_s: u64,
    /// The text after `#`, byte for byte as made or received. Both ends sign its hash.
    fragment: String,
}

/// Never the secret or the link: an invite in a log line would be the invite itself.
impl std::fmt::Debug for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Invite {{ platform: {}, expires_s: {} }}", self.platform, self.expires_s)
    }
}

impl Invite {
    /// `None` when `platform` is not on the fixed list, or the link would be too long to read back.
    pub fn new(secret: [u8; 32], control_url: &str, name: &str, platform: &str, now_ms: u64) -> Option<Invite> {
        if !known_platform(platform) || control_url.is_empty() {
            return None;
        }
        let name: String = name.chars().take(MAX_NAME).collect();
        let expires_s = now_ms / 1000 + LIFETIME_S;
        let s = |v: &str| Value::String(v.into()).to_string();
        // Keys in a fixed order, so one invite always gives one link.
        let json = format!("{{\"v\":2,\"s\":{},\"c\":{},\"n\":{},\"p\":{},\"x\":{expires_s}}}", s(&b64::url_encode(&secret)), s(control_url), s(&name), s(platform));
        let fragment = b64::url_encode(json.as_bytes());
        if LINK_PREFIX.len() + fragment.len() > MAX_BYTES {
            return None;
        }
        Some(Invite { secret, control_url: control_url.into(), name, platform: platform.into(), expires_s, fragment })
    }

    pub fn link(&self) -> String {
        format!("{LINK_PREFIX}{}", self.fragment)
    }

    /// Reads a link, or the bare fragment, for a device that uses `own_control_url`. White space around a pasted link is
    /// not part of it; every other byte is.
    pub fn read(text: &str, own_control_url: &str, now_ms: u64) -> Result<Invite, InviteError> {
        let text = text.trim();
        if text.len() > MAX_BYTES {
            return Err(InviteError::Invalid);
        }
        let fragment = match text.get(..LINK_PREFIX.len()) {
            Some(prefix) if prefix.eq_ignore_ascii_case(LINK_PREFIX) => &text[LINK_PREFIX.len()..],
            _ => text,
        };
        // A `v: 1` link may carry base64 padding; this version's own links never do.
        let bytes = b64::url_decode(fragment.trim_end_matches('=')).filter(|b| b.first() == Some(&b'{')).ok_or(InviteError::Invalid)?;
        let wire: Wire = match serde_json::from_slice(&bytes) {
            Ok(wire) => wire,
            // Only to say which path reads it: the `v: 1` readers have their own rules for the rest.
            Err(_) if serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| v["v"].as_u64() == Some(1)) => return Err(InviteError::Version1),
            Err(_) => return Err(InviteError::Invalid),
        };
        match wire.v {
            1 => return Err(InviteError::Version1),
            2 if !fragment.ends_with('=') => {}
            _ => return Err(InviteError::Invalid),
        }
        let secret: [u8; 32] = b64::url_decode(&wire.s).and_then(|s| s.try_into().ok()).ok_or(InviteError::Invalid)?;
        if !known_platform(&wire.p) || wire.n.chars().count() > MAX_NAME || wire.c.is_empty() {
            return Err(InviteError::Invalid);
        }
        // The two meet at the service this device already uses; a link never moves it to another one.
        if own_control_url.is_empty() || wire.c != own_control_url {
            return Err(InviteError::OtherService);
        }
        let expires_ms = wire.x.saturating_mul(1000);
        if expires_ms <= now_ms || expires_ms > now_ms.saturating_add((LIFETIME_S + SKEW_S) * 1000) {
            return Err(InviteError::Expired);
        }
        Ok(Invite { secret, control_url: wire.c, name: wire.n, platform: wire.p, expires_s: wire.x, fragment: fragment.into() })
    }

    /// What a link says, for showing before it is used: name, platform and expiry in Unix ms. `read` decides if it is any good.
    pub fn peek(link: &str) -> Option<(String, String, u64)> {
        let link = link.trim();
        let fragment = link.strip_prefix(LINK_PREFIX).filter(|_| link.len() <= MAX_BYTES)?;
        let wire: Wire = serde_json::from_slice(&b64::url_decode(fragment)?).ok()?;
        (wire.v == 2 && known_platform(&wire.p)).then(|| (wire.n, wire.p, wire.x.saturating_mul(1000)))
    }

    pub fn rdv(&self) -> String {
        rdv_id(&self.secret)
    }

    /// The core's label for the invite peer. Its own prefix, so no code path can take it for a `v: 1` invite.
    pub fn label(&self) -> String {
        format!("{LABEL_PREFIX}{}", self.rdv())
    }

    /// base64(SHA-256(fragment)): what binds every byte of the link to the pairing.
    pub fn hash(&self) -> String {
        b64::std_encode(&derive::sha256(self.fragment.as_bytes()))
    }
}

pub const LABEL_PREFIX: &str = "invite2:";

/// The one rendezvous ID both ends of a `v: 2` invite register.
pub fn rdv_id(secret: &[u8]) -> String {
    let mac = derive::hmac_sha256(secret, &[b"bridgey-invite-rdv-v2"]);
    b64::url_encode(&mac[..16])
}

/// The key that seals a `v: 2` invite's signalling.
pub fn sig_key(secret: &[u8]) -> [u8; 32] {
    let okm = derive::hkdf_sha256(secret, b"", b"bridgey-invite-signal-v2", 32);
    let mut out = [0u8; 32];
    out.copy_from_slice(&okm);
    out
}

/// What each end signs: the tunnel's `bridgey-auth-v2` transcript, the link's hash, then both kinds of device.
pub fn transcript(tunnel: &[u8], invite_hash: &str, initiator_platform: &str, responder_platform: &str) -> Vec<u8> {
    let mut out = tunnel.to_vec();
    for field in [invite_hash, initiator_platform, responder_platform] {
        out.push(0);
        out.extend_from_slice(field.as_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vectors() -> Value {
        serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../protocol/test-vectors/invite-v2.json")).unwrap()).unwrap()
    }

    #[test]
    fn shared_vectors() {
        let v = vectors();
        let (url, now) = (v["controlUrl"].as_str().unwrap(), v["nowMs"].as_u64().unwrap());
        let i = &v["invite"];
        let secret: [u8; 32] = b64::std_decode(i["secret"].as_str().unwrap()).unwrap().try_into().unwrap();
        let made = Invite::new(secret, url, "Office Mac", "macos", now).unwrap();
        assert_eq!((made.link(), made.label(), made.rdv(), made.hash()), (text(&i["link"]), text(&i["label"]), text(&i["rdv"]), text(&i["hash"])));
        assert_eq!(b64::std_encode(&sig_key(&secret)), text(&i["sigKey"]));
        assert_eq!(v["platforms"], serde_json::json!(PLATFORMS));
        let t = &v["transcript"];
        let signed = transcript(&b64::std_decode(t["tunnel"].as_str().unwrap()).unwrap(), &made.hash(), t["initiatorPlatform"].as_str().unwrap(), t["responderPlatform"].as_str().unwrap());
        assert_eq!(b64::std_encode(&signed), text(&t["expected"]));
        for case in v["links"].as_array().unwrap() {
            let got = Invite::read(case["link"].as_str().unwrap(), url, now);
            assert_eq!(got.as_ref().map(|_| "ok").unwrap_or_else(|e| e.as_str()), case["expect"].as_str().unwrap(), "{}", case["name"]);
        }
    }

    fn text(v: &Value) -> String {
        v.as_str().unwrap().to_string()
    }

    #[test]
    fn a_v2_secret_is_useless_on_the_v1_path() {
        let secret = [7u8; 32];
        assert_ne!(rdv_id(&secret), derive::invite_rdv_id(&secret));
        assert_ne!(sig_key(&secret), derive::invite_sig_key(&secret));
    }

    #[test]
    fn an_edited_link_never_has_the_same_hash() {
        let invite = Invite::new([1; 32], "wss://a/v1/ws", "Office Mac", "macos", 0).unwrap();
        let json = String::from_utf8(b64::url_decode(invite.link().strip_prefix(LINK_PREFIX).unwrap()).unwrap()).unwrap();
        let read = |json: &str| Invite::read(&b64::url_encode(json.as_bytes()), "wss://a/v1/ws", 0).unwrap();
        for edited in [json.replace("macos", "cli"), json.replace("Office", "Home"), json.replace("{\"v\"", "{ \"v\"")] {
            assert_ne!(read(&edited).hash(), invite.hash(), "{edited}");
        }
        assert_eq!(read(&json).hash(), invite.hash());
        assert!(!format!("{invite:?}").contains(&b64::url_encode(&invite.secret)));
    }
}
