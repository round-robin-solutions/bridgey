//! This device's identity and the devices it trusts, kept through a storage the host provides (Credential
//! Locker or DPAPI on Windows, the Keychain on iOS), as two values: `identity` and `trust`.
//!
//! A trusted device is pinned to the identity key it confirmed with and to protocol 2: a later session that
//! confirms with another key is refused, and only a new pairing with a code replaces the pin.

use crate::crypto::{self, SigningKey};
use crate::features::FeatureMap;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// Where the identity and the trusted devices are kept. Called from the client's own threads.
pub trait Storage: Send + Sync {
    fn load(&self, key: &str) -> Result<Option<Vec<u8>>, String>;
    fn store(&self, key: &str, value: &[u8]) -> Result<(), String>;
    fn remove(&self, key: &str) -> Result<(), String>;
}

/// Nothing survives the process: tests and throwaway peers.
#[derive(Default)]
pub struct MemoryStorage(Mutex<HashMap<String, Vec<u8>>>);

impl Storage for MemoryStorage {
    fn load(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn store(&self, key: &str, value: &[u8]) -> Result<(), String> {
        self.0.lock().unwrap().insert(key.into(), value.to_vec());
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

/// Owner-only files in a directory (Linux, and hosts without a secure store).
pub struct FileStorage {
    dir: PathBuf,
}

impl FileStorage {
    pub fn new(dir: impl Into<PathBuf>) -> Result<FileStorage, String> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir).map_err(|e| format!("data folder: {e}"))?;
        Ok(FileStorage { dir })
    }

    fn path(&self, key: &str) -> Result<PathBuf, String> {
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err("bad storage key".into());
        }
        Ok(self.dir.join(format!("{key}.json")))
    }
}

impl Storage for FileStorage {
    fn load(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(self.path(key)?) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn store(&self, key: &str, value: &[u8]) -> Result<(), String> {
        let path = self.path(key)?;
        let tmp = path.with_extension("tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        {
            use std::io::Write;
            let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
            file.write_all(value).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    fn remove(&self, key: &str) -> Result<(), String> {
        match std::fs::remove_file(self.path(key)?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentityRecord {
    version: u32,
    device_id: String,
    /// Base64 PKCS#8 of the P-256 signing key.
    pkcs8: String,
}

pub struct Identity {
    pub device_id: String,
    pub key: SigningKey,
    /// Base64 of the uncompressed public point, as `identityKey` carries it.
    pub public: String,
}

impl Identity {
    /// The stored identity, or a new one (a random device ID and signing key) saved first.
    pub fn load_or_create(storage: &dyn Storage) -> Result<Identity, String> {
        if let Some(bytes) = storage.load("identity")? {
            let record: IdentityRecord = serde_json::from_slice(&bytes).map_err(|_| "stored identity is unreadable".to_string())?;
            let pkcs8 = crypto::unb64(&record.pkcs8).ok_or("stored identity is unreadable")?;
            let key = SigningKey::from_pkcs8(&pkcs8).ok_or("stored identity is unreadable")?;
            if !crypto::is_uuid(&record.device_id) {
                return Err("stored identity is unreadable".into());
            }
            let public = crypto::b64(&key.public_raw());
            return Ok(Identity { device_id: record.device_id.to_ascii_lowercase(), key, public });
        }
        let pkcs8 = SigningKey::generate_pkcs8();
        let record = IdentityRecord { version: 1, device_id: crypto::uuid4(), pkcs8: crypto::b64(&pkcs8) };
        storage.store("identity", &serde_json::to_vec(&record).unwrap())?;
        let key = SigningKey::from_pkcs8(&pkcs8).ok_or("new identity")?;
        let public = crypto::b64(&key.public_raw());
        Ok(Identity { device_id: record.device_id, key, public })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KnownAddress {
    pub host: String,
    pub port: u16,
    /// `discovery` (a hint), `outbound` or `inbound` (a connection there authenticated).
    pub source: String,
    pub last_seen_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedDevice {
    pub device_id: String,
    pub name: String,
    #[serde(default)]
    pub platform: Option<String>,
    /// The pinned identity key (base64 uncompressed P-256 point).
    pub identity_key: String,
    /// Always 2: this client pairs only on protocol 2, and a device paired on it is pinned to it.
    pub protocol: u32,
    pub paired_at_ms: u64,
    #[serde(default)]
    pub last_connected_ms: Option<u64>,
    /// Most recent first, at most four.
    #[serde(default)]
    pub addresses: Vec<KnownAddress>,
    /// This device's own switches for that device (per-device grants). Missing keys use the client's defaults.
    #[serde(default)]
    pub features: HashMap<String, bool>,
    /// Connect away from home: the pair secret both devices derived with connect.setup (standard base64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_secret: Option<String>,
    /// The device's own addresses and UDP port from connect.addresses, for direct tunnels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learned_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub learned: Vec<LearnedAddress>,
    /// `invite` for a device paired by an invite `v: 2` (mesh_draft1). A fact of its own, kept for good, never folded
    /// into the platform: everything is off for such a device until the person turns it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_by: Option<String>,
    /// The person chose Turn on the usual features for a device paired by an invite: it follows the defaults from then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub usual_features: bool,
    /// On the person's own list (account.rs): `list` when the list brought it here, `code` when it was paired here before.
    /// `device`: on no list, trusted through an account by this device alone (Only this device).
    /// `waiting`: not on it, here only for `account.*` until a computer has checked it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Paired for a while only (guest.rs). A record without the field is a permanent device.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guest: bool,
    /// When a guest ends (Unix ms): the earlier of the two choices below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// The end chosen on this device, and the one the other device chose (`guest.state`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_ends_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_ends_at: Option<u64>,
    /// The latest time this device saw while the guest was paired, so a clock moved back while Bridgey is off ends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_seen_at: Option<u64>,
}

/// One of a device's own addresses (connect.addresses): an IP, `lan`, `vpn` or `public6`, and the VPN's name.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LearnedAddress {
    pub a: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vpn: Option<String>,
}

/// The Connect anywhere node's key (P-256), separate from the identity: the control service sees only this one.
pub fn node_key(storage: &dyn Storage) -> Result<SigningKey, String> {
    if let Some(bytes) = storage.load("node")? {
        let pkcs8 = crypto::unb64(std::str::from_utf8(&bytes).map_err(|_| "stored node key is unreadable")?).ok_or("stored node key is unreadable")?;
        return SigningKey::from_pkcs8(&pkcs8).ok_or_else(|| "stored node key is unreadable".to_string());
    }
    let pkcs8 = SigningKey::generate_pkcs8();
    storage.store("node", crypto::b64(&pkcs8).as_bytes())?;
    SigningKey::from_pkcs8(&pkcs8).ok_or_else(|| "new node key".to_string())
}

pub const ADDRESSES_PER_DEVICE: usize = 4;

impl TrustedDevice {
    pub fn remember(&mut self, address: KnownAddress) {
        self.addresses.retain(|a| !(a.host == address.host && a.port == address.port));
        self.addresses.insert(0, address);
        self.addresses.truncate(ADDRESSES_PER_DEVICE);
    }

    pub fn by_invite(&self) -> bool {
        self.paired_by.as_deref() == Some("invite")
    }

    /// How far the person's yes went, for the snapshot: `all`, `device`, or nothing for an ordinary pairing.
    pub fn account_scope(&self) -> Option<&'static str> {
        match self.account.as_deref()? {
            "list" | "code" => Some("all"),
            "device" => Some("device"),
            _ => None,
        }
    }

    pub fn waiting(&self) -> bool {
        matches!(self.account.as_deref(), Some("waiting" | "removed"))
    }

    /// Off the list, and let in only to hear that it is. Nobody goes looking for it.
    pub fn told_only(&self) -> bool {
        self.account.as_deref() == Some("removed")
    }

    /// The local policy for this device: defaults overlaid with its own switches. A guest gets the guest list only,
    /// whatever either says. A device paired by an invite has no defaults until the person turns on the usual features, and
    /// a server paired by one gets nothing at all.
    pub fn policy(&self, defaults: &FeatureMap) -> FeatureMap {
        if self.guest {
            let mut map = FeatureMap::all_off();
            for key in crate::guest::SHOWN {
                map.set(key, true);
            }
            return map;
        }
        if self.waiting() || self.by_invite() && self.platform.as_deref() == Some("cli") {
            return FeatureMap::all_off();
        }
        let mut map = if self.by_invite() && !self.usual_features { FeatureMap::all_off() } else { defaults.clone() };
        for (key, on) in &self.features {
            map.set(key, *on);
        }
        map
    }
}

#[derive(Serialize, Deserialize, Default)]
struct TrustRecord {
    version: u32,
    devices: Vec<TrustedDevice>,
    /// Guests, apart from the devices: a build from before guests skips this list, so going back to one never turns a
    /// guest into a permanent device.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    guests: Vec<TrustedDevice>,
}

/// The trusted devices, saved after every change.
pub struct TrustStore {
    devices: Vec<TrustedDevice>,
}

impl TrustStore {
    /// The stored devices, less the guests whose time is over (`now`, the wall clock in ms): those are deleted here,
    /// before anything can connect.
    pub fn load(storage: &dyn Storage, now: u64) -> Result<TrustStore, String> {
        let devices: Vec<TrustedDevice> = match storage.load("trust")? {
            None => Vec::new(),
            Some(bytes) => {
                let record: TrustRecord = serde_json::from_slice(&bytes).map_err(|_| "stored trust is unreadable".to_string())?;
                record
                    .devices
                    .into_iter()
                    .filter(|d| !d.guest)
                    .chain(record.guests.into_iter().filter(|d| d.guest))
                    .filter(|d| crypto::is_uuid(&d.device_id) && d.protocol >= 2)
                    .map(|mut d| {
                        d.device_id = d.device_id.to_ascii_lowercase();
                        d
                    })
                    .collect()
            }
        };
        let before = devices.len();
        let devices: Vec<TrustedDevice> =
            devices.into_iter().filter(|d| !d.guest || d.expires_at.is_some_and(|end| !crate::guest::over_at_start(now, end, d.guest_seen_at.unwrap_or(d.paired_at_ms)))).collect();
        let ended = devices.len() != before;
        let store = TrustStore { devices };
        if ended {
            store.save(storage)?;
        }
        Ok(store)
    }

    pub fn save(&self, storage: &dyn Storage) -> Result<(), String> {
        // A device that waits for a check is not trusted, and an older build would read it as if it were.
        let (guests, devices) = self.devices.iter().filter(|d| !d.waiting()).cloned().partition(|d| d.guest);
        let record = TrustRecord { version: 1, devices, guests };
        storage.store("trust", &serde_json::to_vec(&record).unwrap())
    }

    pub fn get(&self, device_id: &str) -> Option<&TrustedDevice> {
        self.devices.iter().find(|d| d.device_id.eq_ignore_ascii_case(device_id))
    }

    pub fn get_mut(&mut self, device_id: &str) -> Option<&mut TrustedDevice> {
        self.devices.iter_mut().find(|d| d.device_id.eq_ignore_ascii_case(device_id))
    }

    pub fn all(&self) -> &[TrustedDevice] {
        &self.devices
    }

    /// Adds or replaces (a new pairing with a code replaces the pin and keeps the device's switches). A device paired by an
    /// invite, now or before, keeps that label and the kind it signed, however it pairs again, and starts with everything
    /// off: also under a new key, since the device ID is its own choice.
    pub fn put(&mut self, mut device: TrustedDevice) {
        // A guest starts with nothing, and what a guest had never carries over to a permanent device.
        if let Some(old) = self.get(&device.device_id).filter(|old| !old.guest && !device.guest) {
            if old.by_invite() && !device.by_invite() {
                device.paired_by = old.paired_by.clone();
                device.platform = old.platform.clone();
            }
            if !device.by_invite() {
                for (k, v) in &old.features {
                    device.features.entry(k.clone()).or_insert(*v);
                }
            }
            for a in old.addresses.clone().into_iter().rev() {
                if !device.addresses.iter().any(|x| x.host == a.host && x.port == a.port) {
                    device.addresses.push(a);
                }
            }
            device.addresses.truncate(ADDRESSES_PER_DEVICE);
            // A pairing again with the same identity keeps Connect away from home; a new identity sets it up again.
            if old.identity_key == device.identity_key && device.account.is_none() {
                device.account = old.account.clone().filter(|a| a != "waiting");
            }
            if old.identity_key == device.identity_key && device.pair_secret.is_none() {
                device.pair_secret = old.pair_secret.clone();
                device.learned_port = old.learned_port;
                device.learned = old.learned.clone();
            }
        }
        self.devices.retain(|d| !d.device_id.eq_ignore_ascii_case(&device.device_id));
        self.devices.push(device);
    }

    pub fn remove(&mut self, device_id: &str) -> bool {
        let before = self.devices.len();
        self.devices.retain(|d| !d.device_id.eq_ignore_ascii_case(device_id));
        before != self.devices.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_created_once_and_reloaded() {
        let storage = MemoryStorage::default();
        let a = Identity::load_or_create(&storage).unwrap();
        let b = Identity::load_or_create(&storage).unwrap();
        assert_eq!(a.device_id, b.device_id);
        assert_eq!(a.public, b.public);
        assert!(crypto::is_uuid(&a.device_id));
    }

    #[test]
    fn unreadable_identity_is_an_error_not_a_new_identity() {
        let storage = MemoryStorage::default();
        storage.store("identity", b"{}").unwrap();
        assert!(Identity::load_or_create(&storage).is_err());
    }

    #[test]
    fn a_device_paired_by_an_invite_gets_nothing_until_the_person_turns_it_on() {
        let mut defaults = FeatureMap::all_off();
        defaults.set("clipboard", true);
        let record = |platform: &str| -> TrustedDevice {
            serde_json::from_value(serde_json::json!({"deviceId": crypto::uuid4(), "name": "x", "platform": platform, "identityKey": "k", "protocol": 2, "pairedAtMs": 1, "pairedBy": "invite"})).unwrap()
        };
        let mut pc = record("windows");
        assert!(!pc.policy(&defaults).get("clipboard"));
        pc.features.insert("files".into(), true);
        assert!(pc.policy(&defaults).get("files") && !pc.policy(&defaults).get("clipboard"));
        pc.usual_features = true;
        assert!(pc.policy(&defaults).get("clipboard"));
        // A server never gets anything here, whatever a record says.
        let mut server = record("cli");
        server.usual_features = true;
        server.features.insert("files".into(), true);
        assert!(!server.policy(&defaults).get("clipboard") && !server.policy(&defaults).get("files"));
        assert!(serde_json::to_string(&pc).unwrap().contains("\"pairedBy\":\"invite\""));
    }

    /// Security review 1.2, G3: pairing it again on the local network dropped the label and turned everything usual on.
    #[test]
    fn a_device_paired_by_an_invite_keeps_its_label_when_it_pairs_again() {
        let mut defaults = FeatureMap::all_off();
        defaults.set("clipboard", true);
        let id = crypto::uuid4();
        let record = |platform: &str, key: &str, by: Option<&str>| -> TrustedDevice {
            serde_json::from_value(serde_json::json!({"deviceId": id, "name": "x", "platform": platform, "identityKey": key, "protocol": 2, "pairedAtMs": 1, "pairedBy": by})).unwrap()
        };
        for key in ["same key", "new key"] {
            let mut store = TrustStore { devices: vec![] };
            store.put(record("windows", "same key", Some("invite")));
            let first = store.get_mut(&id).unwrap();
            first.usual_features = true;
            first.features.insert("files".into(), true);
            // The local network's own hint says another kind.
            store.put(record("macos", key, None));
            let again = store.get(&id).unwrap();
            assert_eq!((again.paired_by.as_deref(), again.platform.as_deref(), again.identity_key.as_str()), (Some("invite"), Some("windows"), key));
            assert!(!again.policy(&defaults).get("clipboard") && !again.policy(&defaults).get("files"), "{key}");
        }
        // The other way round: a device of the local network paired again by an invite starts with everything off too.
        let mut store = TrustStore { devices: vec![] };
        store.put(record("windows", "k", None));
        store.get_mut(&id).unwrap().features.insert("files".into(), true);
        store.put(record("windows", "k", Some("invite")));
        assert!(!store.get(&id).unwrap().policy(&defaults).get("files"));
    }

    #[test]
    fn trust_round_trips_and_repairing_keeps_switches() {
        let storage = MemoryStorage::default();
        let mut store = TrustStore::load(&storage, 0).unwrap();
        let id = crypto::uuid4();
        let device = |key: &str| TrustedDevice {
            device_id: id.clone(),
            name: "Phone".into(),
            platform: Some("android".into()),
            identity_key: key.into(),
            protocol: 2,
            paired_at_ms: 1,
            last_connected_ms: None,
            addresses: vec![],
            features: HashMap::new(),
            pair_secret: None,
            learned_port: None,
            learned: vec![],
            paired_by: None,
            usual_features: false,
            account: None,
            guest: false,
            expires_at: None,
            own_ends_at: None,
            peer_ends_at: None,
            guest_seen_at: None,
        };
        store.put(device("k1"));
        store.get_mut(&id).unwrap().features.insert("clipboard".into(), false);
        store.save(&storage).unwrap();
        let mut again = TrustStore::load(&storage, 0).unwrap();
        assert_eq!(again.get(&id).unwrap().identity_key, "k1");
        again.put(device("k2"));
        assert_eq!(again.get(&id).unwrap().identity_key, "k2");
        assert_eq!(again.get(&id).unwrap().features.get("clipboard"), Some(&false));
        assert!(again.remove(&id));
        assert!(again.get(&id).is_none());
    }

    /// protocol/test-vectors/migrations/core: a record from before guests, and one with a guest in it.
    #[test]
    fn older_records_stay_permanent_and_an_ended_guest_is_deleted_at_start() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../protocol/test-vectors/migrations/core");
        let storage = MemoryStorage::default();
        storage.store("trust", &std::fs::read(format!("{dir}/trust.1.1.json")).unwrap()).unwrap();
        let old = TrustStore::load(&storage, 1_800_000_000_000).unwrap();
        assert_eq!(old.all().len(), 2);
        assert!(old.all().iter().all(|d| !d.guest && d.expires_at.is_none()), "nobody becomes a guest by updating");

        storage.store("trust", &std::fs::read(format!("{dir}/trust.guest.json")).unwrap()).unwrap();
        let now = TrustStore::load(&storage, 1_800_000_060_000).unwrap();
        assert_eq!(now.all().len(), 2);
        let guest = now.all().iter().find(|d| d.guest).unwrap();
        assert_eq!(guest.expires_at, Some(1_800_003_600_000));
        assert!(!guest.policy(&FeatureMap::all_off()).get("clipboard"));
        // Other code finds guests by these names (invites, Update all, settings sync): a rename would let them through.
        now.save(&storage).unwrap();
        let written: serde_json::Value = serde_json::from_slice(&storage.load("trust").unwrap().unwrap()).unwrap();
        assert_eq!((&written["guests"][0]["guest"], &written["guests"][0]["expiresAt"]), (&serde_json::json!(true), &serde_json::json!(1_800_003_600_000u64)));

        let later = TrustStore::load(&storage, 1_800_003_600_000).unwrap();
        assert!(later.all().iter().all(|d| !d.guest));
        let stored = String::from_utf8(storage.load("trust").unwrap().unwrap()).unwrap();
        assert!(!stored.contains("guest"), "the key is gone from the disk too");
        assert_eq!(later.all().len(), 1, "the permanent device stays");
    }

    /// Records from before accounts have no `account`, and one that waits for a check is never written down.
    #[test]
    fn a_record_without_an_account_loads_and_a_waiting_one_is_not_kept() {
        let storage = MemoryStorage::default();
        let (old, waiting) = (crypto::uuid4(), crypto::uuid4());
        let record = |id: &str| serde_json::json!({"deviceId": id, "name": "x", "identityKey": "k", "protocol": 2, "pairedAtMs": 1});
        storage.store("trust", serde_json::json!({"version": 1, "devices": [record(&old)]}).to_string().as_bytes()).unwrap();
        let mut store = TrustStore::load(&storage, 0).unwrap();
        assert_eq!(store.get(&old).unwrap().account, None);
        let mut d: TrustedDevice = serde_json::from_value(record(&waiting)).unwrap();
        d.account = Some("waiting".into());
        let mut on = FeatureMap::all_off();
        on.set("clipboard", true);
        assert!(!d.policy(&on).get("clipboard"), "nothing until it is checked");
        store.put(d);
        store.save(&storage).unwrap();
        let again = TrustStore::load(&storage, 0).unwrap();
        assert!(again.get(&old).is_some() && again.get(&waiting).is_none());
    }

    #[test]
    fn addresses_are_most_recent_first_and_bounded() {
        let mut d = TrustedDevice {
            device_id: crypto::uuid4(),
            name: String::new(),
            platform: None,
            identity_key: String::new(),
            protocol: 2,
            paired_at_ms: 0,
            last_connected_ms: None,
            addresses: vec![],
            features: HashMap::new(),
            pair_secret: None,
            learned_port: None,
            learned: vec![],
            paired_by: None,
            usual_features: false,
            account: None,
            guest: false,
            expires_at: None,
            own_ends_at: None,
            peer_ends_at: None,
            guest_seen_at: None,
        };
        for i in 0..6 {
            d.remember(KnownAddress { host: format!("10.0.0.{i}"), port: 42458, source: "outbound".into(), last_seen_ms: i });
        }
        d.remember(KnownAddress { host: "10.0.0.3".into(), port: 42458, source: "inbound".into(), last_seen_ms: 9 });
        assert_eq!(d.addresses.len(), ADDRESSES_PER_DEVICE);
        assert_eq!(d.addresses[0].host, "10.0.0.3");
    }

    #[test]
    fn file_storage_is_owner_only() {
        let dir = std::env::temp_dir().join(format!("bridgey-client-test-{}", crypto::uuid4()));
        let storage = FileStorage::new(&dir).unwrap();
        storage.store("trust", b"{}").unwrap();
        assert_eq!(storage.load("trust").unwrap().unwrap(), b"{}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("trust.json")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(storage.store("../x", b"").is_err());
        storage.remove("trust").unwrap();
        assert!(storage.load("trust").unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
