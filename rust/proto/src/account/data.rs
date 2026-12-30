//! What else the box carries: the settings the devices share, and each device's own switches and notification app choices,
//! which only that device writes. Both are read by a fixed list of names and types, so nothing else can get in: no code, no
//! message, no password and no key, even by mistake.

use super::entry::{hash, uuid_bytes, Device, Id};
use super::list::View;
use super::Fault;
use crate::b64;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::cmp::Ordering;
use std::collections::BTreeMap;

const OWN_DOMAIN: &[u8] = b"bridgey-account-own-v1\0";
pub const MAX_OWN: usize = 4_096;
const MAX_SAFE: u64 = 9_007_199_254_740_991;
/// A record further ahead than this came from a broken clock and would win for good.
const FUTURE_MS: u64 = 365 * 24 * 60 * 60 * 1000;

/// Settings sync's schema 1 keys (docs/protocol.md "Settings sync"). With words: the values a string setting takes.
const SETTINGS: [(&str, &[&str]); 28] = [
    ("files.folder_destination", &["sender_picks", "receiver_asks", "fixed"]),
    ("files.folder_conflict", &["ask", "merge", "replace", "new_folder"]),
    ("activity.previews", &[]),
    ("display.reduce_motion", &[]),
    ("feature.clipboard", &[]),
    ("feature.files", &[]),
    ("feature.notifications", &[]),
    ("feature.battery", &[]),
    ("feature.find_device", &[]),
    ("feature.ping", &[]),
    ("feature.links", &[]),
    ("feature.media", &[]),
    ("feature.calls", &[]),
    ("feature.remote_input", &[]),
    ("feature.mac_actions", &[]),
    ("feature.camera", &[]),
    ("clipboard.automatic", &[]),
    ("clipboard.files", &[]),
    ("focus.share", &[]),
    ("focus.follow", &[]),
    ("codes.enabled", &[]),
    ("feature.screen", &[]),
    ("feature.sms", &[]),
    ("updates.auto_all", &[]),
    ("connect.away", &[]),
    ("files.folder_include_hidden", &[]),
    ("files.folder_include_system", &[]),
    ("codes.email", &[]),
];

pub fn setting_keys() -> impl Iterator<Item = &'static str> {
    SETTINGS.iter().map(|(k, _)| *k)
}

const SETTING_DOMAIN: &[u8] = b"bridgey-account-setting-v1\0";
const MAX_SETTINGS: usize = 64;
/// Records of a newer version among them, which nobody here can check.
const MAX_NEWER: usize = 16;
const RECORD_VERSION: u64 = 1;

/// One setting, signed by the device where the person changed it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Record {
    pub v: u64,
    pub value: Value,
    pub changed_at: u64,
    pub version: u64,
    /// The signer's membership, base64url. It counts only while that is on the list: one that was taken off never is again,
    /// so a signer listed now was listed when it signed.
    pub by: String,
    pub sig: String,
}

/// Key to record. A record of a newer version is kept as it came.
pub type Settings = BTreeMap<String, Value>;

fn word(text: &str) -> bool {
    text.len() <= 64 && text.starts_with(|c: char| c.is_ascii_lowercase()) && text.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// Known settings take only their own values. A setting of a newer build is passed on if it can only be a name and a choice.
pub fn setting_ok(key: &str, value: &Value) -> bool {
    match (SETTINGS.iter().find(|(k, _)| *k == key), value) {
        (Some((_, words)), Value::Bool(_)) => words.is_empty(),
        (Some((_, words)), Value::String(s)) => words.contains(&s.as_str()),
        (None, value) => {
            let name = !key.is_empty() && key.len() <= 64 && key.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_'));
            name && (value.is_boolean() || value.as_str().is_some_and(word))
        }
        _ => false,
    }
}

pub fn setting_signed(list: &Id, by: &Id, key: &str, value: &Value, changed_at: u64, version: u64) -> Vec<u8> {
    let mut out = [SETTING_DOMAIN, list, by, &changed_at.to_be_bytes(), &version.to_be_bytes(), &[key.len() as u8], key.as_bytes()].concat();
    match value {
        Value::Bool(on) => out.push(u8::from(*on)),
        value => {
            let text = value.as_str().unwrap_or_default();
            out.extend_from_slice(&[2, text.len() as u8]);
            out.extend_from_slice(text.as_bytes());
        }
    }
    out
}

pub fn record(value: &Value) -> Option<Record> {
    serde_json::from_value::<Record>(value.clone()).ok().filter(|r| r.v == RECORD_VERSION)
}

impl Record {
    /// Signs a value with this device's key. `by` is its own entry.
    pub fn sign(list: &Id, by: &Id, key: &str, value: Value, changed_at: u64, version: u64, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Record {
        let sig = b64::url_encode(&sign(&setting_signed(list, by, key, &value, changed_at, version)));
        Record { v: RECORD_VERSION, value, changed_at, version, by: b64::url_encode(by), sig }
    }

    pub fn by(&self) -> Option<Id> {
        b64::url_decode(&self.by)?.try_into().ok()
    }

    /// The device that signed it, if that device is on the list now and the record is what it signed.
    pub fn counts<'a>(&self, key: &str, list: &Id, view: &'a View, now: u64) -> Option<&'a Device> {
        let by = self.by()?;
        let device = &view.member(&by)?.device;
        let sane = setting_ok(key, &self.value) && self.changed_at <= now.saturating_add(FUTURE_MS).min(MAX_SAFE) && self.version <= MAX_SAFE;
        let signed = setting_signed(list, &by, key, &self.value, self.changed_at, self.version);
        let sig = b64::url_decode(&self.sig)?;
        (sane && UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, device.key).verify(&signed, &sig).is_ok()).then_some(device)
    }

    /// The later change, then the higher version, then the larger entry ID.
    fn order(&self, other: &Record) -> Ordering {
        (self.changed_at, self.version, self.by()).cmp(&(other.changed_at, other.version, other.by()))
    }
}

/// A record from a newer build: kept and passed on, never applied, and it never wins over one this build reads.
fn newer(key: &str, value: &Value) -> bool {
    value["v"].as_u64().is_some_and(|v| v > RECORD_VERSION) && key.len() <= 64 && key.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_')) && value.to_string().len() <= 512
}

/// Whether the device a record names is on the list. All that can be said about one of a newer version.
pub fn listed(value: &Value, view: &View) -> bool {
    value["by"].as_str().and_then(b64::url_decode).and_then(|b| Id::try_from(b).ok()).is_some_and(|by| view.member(&by).is_some())
}

/// Takes the records that count and win. A bad one is skipped on its own. The keys that changed.
pub fn merge_settings(ours: &mut Settings, theirs: &Value, list: &Id, view: &View, now: u64) -> Vec<String> {
    let mut changed = Vec::new();
    for (key, value) in theirs.as_object().into_iter().flatten() {
        let old = ours.get(key).and_then(record);
        let take = match record(value) {
            Some(new) => old.as_ref().is_none_or(|old| new.order(old) == Ordering::Greater) && new.counts(key, list, view, now).is_some(),
            None => newer(key, value) && listed(value, view) && !ours.contains_key(key) && ours.values().filter(|v| record(v).is_none()).count() < MAX_NEWER,
        };
        if take && (ours.contains_key(key) || ours.len() < MAX_SETTINGS) {
            ours.insert(key.clone(), value.clone());
            changed.push(key.clone());
        }
    }
    changed
}

/// One device's own data, signed by it. `json` is kept as it was signed.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Own {
    pub changed_at: u64,
    pub json: String,
    pub signature: String,
}

/// By device target, base64url.
pub type Owns = BTreeMap<String, Own>;

pub fn own_signed(target: &Id, changed_at: u64, json: &str) -> Vec<u8> {
    [OWN_DOMAIN, target, &changed_at.to_be_bytes(), json.as_bytes()].concat()
}

/// Only a name, switches by device, choices by app and settings kept different, each with values of its own kind.
pub fn own_json(data: &Value) -> Result<String, Fault> {
    let feature = |k: &str| !k.is_empty() && k.len() <= 64 && k.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_');
    let package = |k: &str| !k.is_empty() && k.len() <= 255 && k.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'));
    let yes_no = |m: &Map<String, Value>, name: &dyn Fn(&str) -> bool| m.iter().all(|(k, v)| name(k) && v.is_boolean());
    let ok = data.as_object().is_some_and(|o| {
        o.iter().all(|(k, v)| match k.as_str() {
            "name" => v.as_str().is_some_and(|n| n == super::entry::entry_name(n)),
            "switches" => v.as_object().is_some_and(|m| m.iter().all(|(id, s)| uuid_bytes(id).is_some() && s.as_object().is_some_and(|s| yes_no(s, &feature)))),
            "apps" => v.as_object().is_some_and(|m| yes_no(m, &package)),
            // Settings this device keeps different from the shared value: shown by the others, never applied.
            "keeps" => v.as_object().is_some_and(|m| m.iter().all(|(k, v)| setting_ok(k, v))),
            _ => false,
        })
    });
    let json = data.to_string();
    if ok && json.len() <= MAX_OWN { Ok(json) } else { Err(Fault::Invalid) }
}

impl Own {
    /// Written by that device and holding nothing it should not.
    pub fn valid(&self, target: &Id, key: &[u8; 65], now: u64) -> bool {
        self.changed_at <= now.saturating_add(FUTURE_MS)
            && serde_json::from_str::<Value>(&self.json).is_ok_and(|v| own_json(&v).is_ok())
            && self.json.len() <= MAX_OWN
            && b64::std_decode(&self.signature).is_some_and(|s| UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key).verify(&own_signed(target, self.changed_at, &self.json), &s).is_ok())
    }
}

/// Takes newer data of the devices `key_of` knows (the listed ones).
pub fn merge_own(ours: &mut Owns, theirs: &Value, key_of: impl Fn(&Id) -> Option<[u8; 65]>, now: u64) -> bool {
    let mut changed = false;
    for (name, value) in theirs.as_object().into_iter().flatten() {
        let Some(target) = b64::url_decode(name).and_then(|t| Id::try_from(t).ok()) else { continue };
        let (Some(key), Ok(own)) = (key_of(&target), serde_json::from_value::<Own>(value.clone())) else { continue };
        if ours.get(name).is_none_or(|old| own.changed_at > old.changed_at) && own.valid(&target, &key, now) {
            ours.insert(name.clone(), own);
            changed = true;
        }
    }
    changed
}

/// Tells two devices whether they hold the same settings and own data, without sending them.
pub fn digest(settings: &Settings, own: &Owns) -> String {
    let text = serde_json::to_vec(&(settings, own)).expect("JSON");
    b64::url_encode(&hash(b"bridgey-account-data-v1\0", &[&text])[..16])
}
