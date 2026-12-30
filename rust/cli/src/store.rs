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
    /// The Tailscale node it was paired over with a code, from this machine's own Tailscale. It tells the device from
    /// another one that takes its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_node: Option<String>,
    /// `invite` for a device paired by an invite `v: 2`, whatever kind it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_by: Option<String>,
}

impl Peer {
    /// The Tailscale node this device is known to be, never from what the device says itself.
    pub fn node(&self) -> Option<&str> {
        self.machine.as_ref().and_then(|m| m.tailnet_id.as_deref()).or(self.paired_node.as_deref())
    }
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
    /// Machines one yes short of trust. They are no peers: no session, no files, no place in any list of machines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<Request>,
}

/// Half of a trust by Tailscale. Every check passed and the keys are proven, but only one of the two people's yeses is
/// there. It goes after a day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub device_id: String,
    pub name: String,
    pub identity_key: String,
    pub tailnet_id: String,
    pub tailnet_name: String,
    pub at: u64,
    /// What the person here allows it once the other side agrees. None: it asked, and nobody here has said yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yes: Option<Rights>,
}

impl Request {
    /// The name to show and to type: Tailscale's, not the one the machine gives itself.
    pub fn label(&self) -> &str {
        self.tailnet_name.split('.').next().filter(|l| !l.is_empty()).unwrap_or(&self.name)
    }

    pub fn live(&self, now: u64) -> bool {
        now.abs_diff(self.at) < REQUEST_MS
    }
}

const REQUEST_MS: u64 = 24 * 3600 * 1000;
/// Machines that may wait for a yes here at once.
pub const WAITING: usize = 16;
/// An ask repeated within this time is not written down again: the other side dials every 30 seconds while it waits.
const REFRESH_MS: u64 = 10 * 60 * 1000;

/// The two rights a machine can have here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// asked for; None when the other machine dialled. Then the person's word must be here already: a machine record, which
    /// keeps its rights, or a yes for this very key and node. Without one the answer is `trust_waiting`.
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
        let said = || self.requests.iter().find(|r| r.live(now) && r.device_id == device_id && r.identity_key == identity_key && r.tailnet_id == node.id)?.yes;
        let Rights { read, write } = rights.or(had).or_else(said).ok_or("trust_waiting")?;
        self.requests.retain(|r| r.tailnet_id != node.id && r.identity_key != identity_key);
        self.forgotten.retain(|f| *f != node.id && f != identity_key);
        let previous = existing.cloned().unwrap_or(Peer { paired_at: now, ..Default::default() });
        let machine = Machine { read, write, via: "tailscale".into(), trusted_at: now, tailnet_id: Some(node.id.clone()), tailnet_name: Some(node.name.clone()).filter(|n| !n.is_empty()) };
        self.peers.insert(
            device_id.into(),
            Peer { device_id: device_id.into(), name: name.into(), platform: "cli".into(), identity_key: identity_key.into(), last_seen_at: now, machine: Some(machine), ..previous },
        );
        Ok(())
    }

    /// Notes that a machine asked to be trusted. The first one of a Tailscale machine stays until it ends: another key on
    /// that machine, or one more than fits, is not written down and replaces nothing. True when there is something to save.
    pub fn ask(&mut self, device_id: &str, name: &str, identity_key: &str, node: &crate::tailnet::TailnetNode, now: u64) -> bool {
        self.requests.retain(|r| r.live(now));
        if let Some(r) = self.requests.iter_mut().find(|r| r.tailnet_id == node.id || r.identity_key == identity_key) {
            let same = r.yes.is_none() && r.tailnet_id == node.id && r.identity_key == identity_key;
            if same && now.saturating_sub(r.at) > REFRESH_MS {
                (r.at, r.name) = (now, name.into());
                return true;
            }
            return false;
        }
        if self.requests.iter().filter(|r| r.yes.is_none()).count() >= WAITING {
            return false;
        }
        self.requests.push(Request { device_id: device_id.into(), name: name.into(), identity_key: identity_key.into(), tailnet_id: node.id.clone(), tailnet_name: node.name.clone(), at: now, yes: None });
        true
    }

    /// Keeps the yes of the person here for a machine that has not agreed yet. True when that very machine had asked: it
    /// said yes at the same time, so one more try settles it.
    pub fn say_yes(&mut self, device_id: &str, name: &str, identity_key: &str, node: &crate::tailnet::TailnetNode, rights: Rights, now: u64) -> bool {
        let asked = self.requests.iter().any(|r| r.live(now) && r.yes.is_none() && r.identity_key == identity_key && r.tailnet_id == node.id);
        self.requests.retain(|r| r.live(now) && r.tailnet_id != node.id && r.identity_key != identity_key);
        self.forgotten.retain(|f| *f != node.id && f != identity_key);
        self.requests.push(Request { device_id: device_id.into(), name: name.into(), identity_key: identity_key.into(), tailnet_id: node.id.clone(), tailnet_name: node.name.clone(), at: now, yes: Some(rights) });
        asked
    }

    /// Drops requests that are over; true when there were any.
    pub fn expire(&mut self, now: u64) -> bool {
        let before = self.requests.len();
        self.requests.retain(|r| r.live(now));
        self.requests.len() != before
    }

    /// The person's no to a request, or a yes taken back. The machine is forgotten like a trusted one.
    pub fn forget_request(&mut self, device_id: &str) -> bool {
        let Some(i) = self.requests.iter().position(|r| r.device_id == device_id) else { return false };
        let r = self.requests.remove(i);
        self.mark_forgotten([r.tailnet_id, r.identity_key]);
        true
    }

    fn mark_forgotten(&mut self, marks: impl IntoIterator<Item = String>) {
        for mark in marks {
            if !self.forgotten.contains(&mark) {
                self.forgotten.push(mark);
            }
        }
        let extra = self.forgotten.len().saturating_sub(FORGOTTEN);
        self.forgotten.drain(..extra);
    }

    /// Machines whose Tailscale name, as recorded when they were trusted, is this one (short or full).
    pub fn by_tailnet_name(&self, query: &str) -> Vec<&Peer> {
        let q = query.trim().trim_end_matches('.').to_lowercase();
        let named = |p: &Peer| p.machine.as_ref().and_then(|m| m.tailnet_name.as_deref()).is_some_and(|n| n.to_lowercase() == q || n.to_lowercase().split('.').next() == Some(q.as_str()));
        self.peers.values().filter(|p| !q.is_empty() && named(p)).collect()
    }

    /// Removes a device and its machine record. A machine (or another install) is also remembered as forgotten.
    pub fn forget(&mut self, device_id: &str) -> Option<Peer> {
        let peer = self.peers.remove(device_id)?;
        if peer.machine.is_some() || peer.platform == "cli" {
            let node = peer.node().map(str::to_string);
            self.requests.retain(|r| Some(&r.tailnet_id) != node.as_ref() && r.identity_key != peer.identity_key);
            self.mark_forgotten(node.into_iter().chain([peer.identity_key.clone()]));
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
        TailnetNode { id: id.into(), name: format!("{id}.example.ts.net"), addrs: vec![], here: vec![] }
    }

    fn trust() -> Trust {
        let mut t = Trust { device_id: "me".into(), ..Default::default() };
        t.admit("dev-a", "A", "key-a", &node("n1"), Some(BOTH), 1).unwrap();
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
        assert!(t.admit("dev-b", "B", "key-b", &node("n2"), Some(BOTH), 2).is_ok());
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
    fn a_machine_that_dials_waits_for_a_yes_here() {
        let mut t = Trust { device_id: "me".into(), ..Default::default() };
        assert_eq!(t.admit("dev-a", "A", "key-a", &node("n1"), None, 5), Err("trust_waiting"));
        assert!(t.ask("dev-a", "A", "key-a", &node("n1"), 5));
        assert_eq!(t.admit("dev-a", "A", "key-a", &node("n1"), None, 6), Err("trust_waiting"), "asking is no yes");
        assert!(t.peers.is_empty());
        // The yes is for this key on this node, with the rights the person chose.
        assert!(t.say_yes("dev-a", "A", "key-a", &node("n1"), Rights { read: true, write: false }, 7), "it had asked");
        for (id, key, n) in [("dev-a", "key-x", "n1"), ("dev-a", "key-a", "n2"), ("dev-x", "key-a", "n1")] {
            assert_eq!(t.admit(id, "A", key, &node(n), None, 8), Err("trust_waiting"), "{id} {key} {n}");
        }
        t.admit("dev-a", "A", "key-a", &node("n1"), None, 8).unwrap();
        let m = t.peers["dev-a"].machine.clone().unwrap();
        assert!(m.read && !m.write && t.requests.is_empty());
    }

    #[test]
    fn requests_end_after_a_day_and_replace_nothing() {
        let mut t = Trust { device_id: "me".into(), ..Default::default() };
        t.ask("dev-a", "A", "key-a", &node("n1"), 0);
        assert!(!t.ask("dev-x", "X", "key-x", &node("n1"), 1), "another key on the same machine");
        assert!(!t.ask("dev-x", "X", "key-a", &node("n9"), 1), "the same key on another machine");
        assert!(!t.ask("dev-a", "A", "key-a", &node("n1"), 30_000), "asked again within minutes");
        for i in 2..=WAITING {
            assert!(t.ask(&format!("dev-{i}"), "", &format!("key-{i}"), &node(&format!("n-{i}")), 1));
        }
        assert!(!t.ask("dev-z", "", "key-z", &node("n-z"), 1), "full");
        assert_eq!((t.requests.len(), t.requests[0].device_id.as_str()), (WAITING, "dev-a"));
        assert!(!t.say_yes("dev-y", "Y", "key-y", &node("n-y"), BOTH, 1), "a yes from here always has room");
        assert!(!t.expire(REQUEST_MS - 1));
        let mut late = t.clone();
        assert_eq!(late.admit("dev-y", "Y", "key-y", &node("n-y"), None, REQUEST_MS + 1), Err("trust_waiting"), "a yes ends as well");
        assert!(t.expire(REQUEST_MS + 1) && t.requests.is_empty());
        // A no is remembered, and a machine record is not touched by an ask.
        t.ask("dev-a", "A", "key-a", &node("n1"), 1);
        assert!(t.forget_request("dev-a"));
        assert_eq!(t.admit("dev-a", "A", "key-a", &node("n1"), None, 2), Err("trust_forgotten"));
    }

    #[test]
    fn a_name_finds_a_machine_by_its_tailnet_name_too() {
        let t = trust();
        for q in ["a", "n1", "N1.example.ts.net", "dev-a"] {
            assert_eq!(t.matching(q).len(), 1, "{q}");
        }
        assert!(t.matching("").is_empty() && t.matching("n2").is_empty());
        assert_eq!((t.by_tailnet_name("n1").len(), t.by_tailnet_name("a").len(), t.by_tailnet_name("").len()), (1, 0, 0), "not by the name it gives itself");
    }
}
