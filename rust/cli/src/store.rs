//! Keys and trust records on disk, owner-only (0600 files in 0700 folders).

use crate::crypto::{self, SigningKey};
use crate::paths::{mode, write_private, Paths};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub struct Keys {
    pub identity: SigningKey,
    pub node: SigningKey,
}

fn load_or_create(path: &std::path::Path) -> Result<SigningKey, String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            if let Some(m) = mode(path) {
                if m & 0o077 != 0 {
                    return Err(format!("{} is readable by others (mode {m:o}); run chmod 600 on it", path.display()));
                }
            }
            SigningKey::from_pkcs8(&bytes).ok_or_else(|| format!("{} is not a P-256 key", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let pkcs8 = SigningKey::generate_pkcs8();
            write_private(path, &pkcs8).map_err(|e| format!("{}: {e}", path.display()))?;
            SigningKey::from_pkcs8(&pkcs8).ok_or_else(|| "key".to_string())
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

impl Keys {
    pub fn load(paths: &Paths) -> Result<Keys, String> {
        paths.ensure().map_err(|e| format!("{}: {e}", paths.root.display()))?;
        let identity = paths.keys.join("identity.p8");
        // A lost identity with pairings left would make every phone refuse this install: never replace it silently.
        if !identity.exists() && Trust::load_existing(paths)?.is_some_and(|t| !t.peers.is_empty()) {
            return Err(format!("{} is missing but devices are paired; restore it, or pair again after removing state/trust.json", identity.display()));
        }
        Ok(Keys { identity: load_or_create(&identity)?, node: load_or_create(&paths.keys.join("node.p8"))? })
    }

    pub fn identity_public(&self) -> String {
        crypto::b64(&self.identity.public_raw())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Learned {
    pub port: u16,
    #[serde(default)]
    pub addrs: Vec<Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    pub device_id: String,
    pub name: String,
    #[serde(default)]
    pub platform: String,
    pub identity_key: String,
    pub paired_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_secret: Option<String>,
    #[serde(default)]
    pub learned: Learned,
    #[serde(default)]
    pub last_seen_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_route: Option<String>,
    /// The phone's last `agent.grants` (no secrets), so `bridgey grants` can answer while it is away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grants: Option<Value>,
    #[serde(default)]
    pub grants_at: u64,
    /// Set by `bridgey trust` (or Tailscale trust): this device is one of the person's own machines and may move files
    /// here (docs/cli-machines.md). None for phones, the apps and servers that are only paired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Machine>,
}

/// What a trusted machine may do here, and how it came to be trusted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    /// It may list and fetch files here.
    pub read: bool,
    /// It may put files here.
    pub write: bool,
    /// `tailscale` (same account, checked on both ends) or `code` (paired by a code a person compared).
    pub via: String,
    pub trusted_at: u64,
    /// Tailscale's stable node ID and MagicDNS name when it was trusted. The ID is the check, the name is for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailnet_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailnet_name: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trust {
    pub device_id: String,
    pub created_at: u64,
    #[serde(default)]
    pub peers: BTreeMap<String, Peer>,
    /// Machines the person forgot here: their Tailscale node IDs and identity keys. One that calls again is not taken
    /// back until the person trusts it from this machine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forgotten: Vec<String>,
}

/// The two rights a machine can have here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rights {
    pub read: bool,
    pub write: bool,
}

/// Forgotten marks kept: far more than anyone forgets, and a bound on the file.
const FORGOTTEN: usize = 1024;

impl Trust {
    pub fn path(paths: &Paths) -> std::path::PathBuf {
        paths.state.join("trust.json")
    }

    fn load_existing(paths: &Paths) -> Result<Option<Trust>, String> {
        let path = Self::path(paths);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| format!("{}: {e}", path.display())),
            Err(_) => Ok(None),
        }
    }

    pub fn load(paths: &Paths) -> Result<Trust, String> {
        let path = Self::path(paths);
        // Pair secrets live here: refuse a file others can read, as for the keys.
        if let Some(m) = mode(&path).filter(|m| m & 0o077 != 0) {
            return Err(format!("{} is readable by others (mode {m:o}); run chmod 600 on it", path.display()));
        }
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let t = Trust { device_id: crypto::uuid4(), created_at: crate::time::now_ms(), ..Default::default() };
                t.save(paths)?;
                Ok(t)
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self, paths: &Paths) -> Result<(), String> {
        let path = Self::path(paths);
        write_private(&path, &serde_json::to_vec_pretty(self).expect("trust")).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// A device by ID, ID prefix (at least 4 characters) or name (case-insensitive).
    pub fn find(&self, query: &str) -> Result<&Peer, String> {
        if let Some(p) = self.peers.get(query) {
            return Ok(p);
        }
        let q = query.to_lowercase();
        let matches: Vec<&Peer> = self.peers.values().filter(|p| p.name.to_lowercase() == q || (q.len() >= 4 && p.device_id.starts_with(&q))).collect();
        match matches.len() {
            1 => Ok(matches[0]),
            0 => Err(format!("no paired device called {query}; see bridgey devices")),
            _ => Err(format!("{query} matches more than one device; use its ID from bridgey devices")),
        }
    }

    /// Every paired device a query can mean: its ID, or its name, an ID prefix (at least 4 characters) or its tailnet
    /// name (short or full).
    pub fn matching(&self, query: &str) -> Vec<&Peer> {
        if let Some(p) = self.peers.get(query) {
            return vec![p];
        }
        let q = query.trim().trim_end_matches('.').to_lowercase();
        if q.is_empty() {
            return vec![];
        }
        let tailnet = |p: &Peer| {
            p.machine.as_ref().and_then(|m| m.tailnet_name.as_deref()).is_some_and(|n| {
                let n = n.to_lowercase();
                n == q || n.split('.').next() == Some(q.as_str())
            })
        };
        self.peers.values().filter(|p| p.name.to_lowercase() == q || (q.len() >= 4 && p.device_id.to_lowercase().starts_with(&q)) || tailnet(p)).collect()
    }

    /// Makes an authenticated device a machine because Tailscale vouched for its node. `rights` is what the person here
    /// asked for; None when the other machine dialled, which keeps what an existing record allows and never widens it.
    /// The error is a reason code (`machines.rs`).
    pub fn admit(&mut self, device_id: &str, name: &str, identity_key: &str, node: &crate::tailnet::TailnetNode, rights: Option<Rights>, now: u64) -> Result<(), &'static str> {
        if device_id.eq_ignore_ascii_case(&self.device_id) {
            return Err("trust_same_device");
        }
        // One ID and one key belong together for as long as the pairing lasts, however the ID is written.
        if self.peers.values().any(|p| p.device_id.eq_ignore_ascii_case(device_id) != (p.identity_key == identity_key) || (p.device_id != device_id && p.device_id.eq_ignore_ascii_case(device_id))) {
            return Err("trust_key_changed");
        }
        let node_of = |p: &Peer| p.machine.as_ref().and_then(|m| m.tailnet_id.clone());
        // One Tailscale machine is one install: another user or a container on that machine has the same address there.
        if self.peers.values().any(|p| p.device_id != device_id && node_of(p).as_deref() == Some(&node.id)) {
            return Err("trust_node_taken");
        }
        let existing = self.peers.get(device_id);
        if existing.and_then(node_of).is_some_and(|id| id != node.id) {
            return Err("trust_node_changed");
        }
        if rights.is_none() && self.forgotten.iter().any(|f| *f == node.id || f == identity_key) {
            return Err("trust_forgotten");
        }
        let had = existing.and_then(|p| p.machine.as_ref()).map(|m| Rights { read: m.read, write: m.write });
        let Rights { read, write } = rights.or(had).unwrap_or(Rights { read: true, write: true });
        self.forgotten.retain(|f| *f != node.id && f != identity_key);
        let previous = existing.cloned().unwrap_or(Peer { paired_at: now, ..Default::default() });
        let machine = Machine { read, write, via: "tailscale".into(), trusted_at: now, tailnet_id: Some(node.id.clone()), tailnet_name: Some(node.name.clone()).filter(|n| !n.is_empty()) };
        self.peers.insert(
            device_id.into(),
            Peer { device_id: device_id.into(), name: name.into(), platform: "cli".into(), identity_key: identity_key.into(), last_seen_at: now, machine: Some(machine), ..previous },
        );
        Ok(())
    }

    /// Removes a device and its machine record. A machine (or another install) is also remembered as forgotten.
    pub fn forget(&mut self, device_id: &str) -> Option<Peer> {
        let peer = self.peers.remove(device_id)?;
        if peer.machine.is_some() || peer.platform == "cli" {
            let node = peer.machine.as_ref().and_then(|m| m.tailnet_id.clone());
            for mark in node.into_iter().chain([peer.identity_key.clone()]) {
                if !self.forgotten.contains(&mark) {
                    self.forgotten.push(mark);
                }
            }
            let extra = self.forgotten.len().saturating_sub(FORGOTTEN);
            self.forgotten.drain(..extra);
        }
        Some(peer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tailnet::TailnetNode;

    const BOTH: Rights = Rights { read: true, write: true };

    fn node(id: &str) -> TailnetNode {
        TailnetNode { id: id.into(), name: format!("{id}.example.ts.net"), addr: "100.64.0.2".parse().unwrap() }
    }

    fn trust() -> Trust {
        let mut t = Trust { device_id: "me".into(), ..Default::default() };
        t.admit("dev-a", "A", "key-a", &node("n1"), None, 1).unwrap();
        t
    }

    #[test]
    fn a_pinned_key_is_never_replaced_and_an_id_never_taken() {
        let mut t = trust();
        let before = t.peers["dev-a"].clone();
        for (id, key, n) in [("dev-a", "key-x", "n1"), ("DEV-A", "key-a", "n1"), ("DEV-A", "key-x", "n9"), ("dev-b", "key-a", "n9")] {
            assert_eq!(t.admit(id, "X", key, &node(n), Some(BOTH), 2), Err("trust_key_changed"), "{id} {key}");
        }
        assert_eq!(t.admit("ME", "X", "key-x", &node("n9"), Some(BOTH), 2), Err("trust_same_device"));
        assert_eq!(t.peers.len(), 1);
        assert_eq!((t.peers["dev-a"].name.as_str(), &t.peers["dev-a"].machine), ("A", &before.machine));
        // A phone's ID is as safe as a machine's.
        t.peers.insert("phone".into(), Peer { device_id: "phone".into(), platform: "phone".into(), identity_key: "key-p".into(), ..Default::default() });
        assert_eq!(t.admit("phone", "X", "key-x", &node("n9"), None, 2), Err("trust_key_changed"));
    }

    #[test]
    fn one_tailnet_node_is_one_install() {
        let mut t = trust();
        assert_eq!(t.admit("dev-b", "B", "key-b", &node("n1"), Some(BOTH), 2), Err("trust_node_taken"));
        assert_eq!(t.admit("dev-a", "A", "key-a", &node("n2"), Some(BOTH), 2), Err("trust_node_changed"));
        assert!(t.admit("dev-b", "B", "key-b", &node("n2"), None, 2).is_ok());
    }

    #[test]
    fn a_machine_that_dials_never_widens_its_rights() {
        let mut t = trust();
        let rights = |t: &Trust| t.peers["dev-a"].machine.as_ref().map(|m| (m.read, m.write)).unwrap();
        assert_eq!(rights(&t), (true, true));
        t.peers.get_mut("dev-a").unwrap().pair_secret = Some("s".into());
        t.admit("dev-a", "A", "key-a", &node("n1"), Some(Rights { read: true, write: false }), 2).unwrap();
        t.admit("dev-a", "A", "key-a", &node("n1"), None, 3).unwrap();
        assert_eq!(rights(&t), (true, false));
        assert_eq!(t.peers["dev-a"].pair_secret.as_deref(), Some("s"));
    }

    #[test]
    fn a_forgotten_machine_comes_back_only_when_asked_for_here() {
        let mut t = trust();
        assert!(t.forget("dev-a").unwrap().machine.is_some());
        assert!(t.peers.is_empty());
        assert_eq!(t.admit("dev-a", "A", "key-a", &node("n1"), None, 2), Err("trust_forgotten"));
        assert_eq!(t.admit("dev-z", "A", "key-z", &node("n1"), None, 2), Err("trust_forgotten"), "a new identity on the same node");
        assert_eq!(t.admit("dev-a", "A", "key-a", &node("n7"), None, 2), Err("trust_forgotten"), "the same identity on another node");
        t.admit("dev-a", "A", "key-a", &node("n1"), Some(BOTH), 2).unwrap();
        assert!(t.forgotten.is_empty());
    }

    #[test]
    fn a_name_finds_a_machine_by_its_tailnet_name_too() {
        let t = trust();
        for q in ["a", "n1", "N1.example.ts.net", "dev-a"] {
            assert_eq!(t.matching(q).len(), 1, "{q}");
        }
        assert!(t.matching("").is_empty() && t.matching("n2").is_empty());
    }
}
