//! Settings that stay the same on a person's devices (`settings_sync_draft1`, docs/folders-and-settings-sync.md 8), as the
//! phone and the Mac keep them (SettingsSync.kt, SettingsSync.swift). The pattern every area follows is in `phone.rs`.
//!
//! - Each setting has a record: its value, when and by which device it was last chosen. The later change wins. A record nobody
//!   chose never wins over one somebody did.
//! - Between two paired devices the records travel in `settings.*` messages, and go on to a third where all are the person's
//!   own. Between devices on one list (accounts) they travel signed, in `account.*`, and the core checks them (`list_changed`).
//! - Remote control, Mac actions and screen sharing are each device's own (`CONTROL`).
//!
//! Host commands (`bridgey_phone`, area 9, with an empty device ID), each answered at once:
//!   start {values, defaults}   the settings this app has, by key, with what they are now and what they are until chosen. Call
//!                              it once after bridgey_start; nothing syncs before
//!   set {values}               the person changed these here
//!   state                      -> rows {key: {pinned, here, there [{name, value}]}} (only keys with something to show; `there`
//!                                 is empty while nothing differs), questions [{deviceId, name}]
//!   apply_to_all {key}         this value on every device
//!   pin {key, on}              only on this computer; off takes the others' value
//!   answer {device, use}       "Use the same settings as <name>?" (`device` is `list` for all devices on the list)
//! Events (`BRIDGEY_EVENT_KIND_SETTINGS`): `apply` {values, from} (other devices changed these: write them, and do not call `set`
//! for them), `changed` {} (ask for `state` again), `question` {}.
//! The switch is `settings_sync_draft1`: `set_feature(None, ...)` for all devices, `set_feature(Some(device), ...)` for one.

use crate::client::Inner;
use crate::phone::{self, boolean, integer, Area, Incoming};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::time::{Duration, Instant};

pub(crate) const FEATURE: &str = "settings_sync_draft1";

/// DECISION 1 (docs/folders-and-settings-sync.md 8.6): whether `CONTROL` syncs at all. False: each device decides for itself.
/// True: those settings sync between two devices paired with each other, as in 1.1. The same line is in SettingsSync.kt and
/// SettingsSync.swift.
pub(crate) const CONTROL_KEYS_SYNC: bool = false;

/// DECISION 2 (docs/folders-and-settings-sync.md 8.6): whether a device that was off takes a newer value by itself, the later
/// change winning where both changed. False: it keeps its own and shows the difference, as in 1.1. The same line is in
/// SettingsSync.kt and SettingsSync.swift.
pub(crate) const CATCH_UP_TAKES_NEWER: bool = true;

/// Remote control, Mac actions and screen sharing let one device see or control another. A change to one never passes through a
/// third device and never goes in the signed records, whatever `CONTROL_KEYS_SYNC` says.
pub(crate) const CONTROL: [&str; 3] = ["feature.remote_input", "feature.mac_actions", "feature.screen"];

/// The schema 1 keys. With words: the values a string setting takes.
const KEYS: [(&str, &[&str]); 28] = [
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

const SCHEMA: i64 = 1;
const PAYLOAD: usize = 16_384;
const REPLY: usize = 8_192;
const MAX_RECORDS: usize = 32;
const MAX_CHANGED_BY: usize = 128;
const MAX_SAFE: i64 = 9_007_199_254_740_991;
/// A record stamped further ahead of this clock than this is broken or hostile: not stored, not passed on.
const FUTURE_MS: i64 = 365 * 24 * 60 * 60 * 1000;
/// A signed record that arrives this long after the change was made: this device was away (DECISION 2).
const LATE_MS: i64 = 60_000;
/// Changes made together go out together.
const DEBOUNCE: Duration = Duration::from_millis(500);
const RATE: usize = 20;
const RATE_WINDOW: Duration = Duration::from_secs(10);
const MAX_IN_FLIGHT: usize = 64;
const STORAGE_KEY: &str = "settings-sync";
/// Before an origin whose changes stop here. Kept with the record: the device may be forgotten before the next launch.
const NOT_PASSED_ON: &str = "!";
const LIST: &str = "list";

pub fn incoming(kind: &str) -> Option<Incoming> {
    let (kind, max): (&'static str, usize) = match kind {
        "settings.snapshot" => ("settings.snapshot", PAYLOAD),
        "settings.update" => ("settings.update", PAYLOAD),
        "settings.ack" => ("settings.ack", REPLY),
        "settings.error" => ("settings.error", REPLY),
        _ => return None,
    };
    Some(Incoming { area: Area::Settings, kind, feature: FEATURE, max, with_message_id: true })
}

// MARK: - Records

pub(crate) fn key_of(name: &str) -> Option<&'static str> {
    KEYS.iter().find(|(k, _)| *k == name).map(|(k, _)| *k)
}

fn accepts(key: &str, value: &Value) -> bool {
    KEYS.iter().find(|(k, _)| *k == key).is_some_and(|(_, words)| match value {
        Value::Bool(_) => words.is_empty(),
        Value::String(s) => words.contains(&s.as_str()),
        _ => false,
    })
}

/// Who changed a record and when: the later change, then the higher version, then the larger device ID in byte order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    pub changed_at: i64,
    pub version: i64,
    pub changed_by: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub value: Value,
    pub changed_at: i64,
    pub version: i64,
    pub changed_by: String,
}

impl Record {
    fn unchosen(value: Value) -> Record {
        Record { value, changed_at: 0, version: 0, changed_by: String::new() }
    }

    /// Someone chose this value; version 0 was never chosen.
    fn chosen(&self) -> bool {
        self.version > 0
    }

    fn stamp(&self) -> Stamp {
        Stamp { changed_at: self.changed_at, version: self.version, changed_by: self.changed_by.clone() }
    }

    fn read(key: &str, value: &Value) -> Option<Record> {
        let o = value.as_object()?;
        let safe = |name: &str| integer(o.get(name)).filter(|n| (0..=MAX_SAFE).contains(n));
        let (changed_at, version) = (safe("changedAt")?, safe("version")?);
        let changed_by = o.get("changedBy")?.as_str().filter(|s| s.len() <= MAX_CHANGED_BY)?.to_string();
        let value = o.get("value").filter(|v| accepts(key, v))?.clone();
        Some(Record { value, changed_at, version, changed_by })
    }

    /// What a change here makes: time never goes backwards and the version always grows.
    fn changed(&self, value: Value, now: i64, me: &str) -> Record {
        Record { value, changed_at: now.max(self.changed_at.saturating_add(1)).min(MAX_SAFE), version: (self.version + 1).min(MAX_SAFE), changed_by: me.into() }
    }
}

type Records = BTreeMap<String, Record>;

/// Whether a device that was away takes `remote` over the value chosen here (settings-sync-1.2.json, catchUp). `settled`: the
/// newest change this device already answered with Keep mine. Upgrade stamps (`changedAt` 1) never win this way.
pub fn takes_newer(local: &Stamp, remote: &Stamp, settled: i64) -> bool {
    remote.version > 0 && remote.changed_at > settled.max(1) && remote > local
}

/// Where a record came from, seen from the device that holds it. `Blocked`: a guest, a server, an agent, a device paired by link,
/// or the signed list, which has its own way on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Here,
    ThatPeer,
    OwnDevice,
    Blocked,
}

/// Whether a record may go to a peer without a list (settings-sync-1.2.json, passOn). `relays`: the peer is a device of one's own
/// in full.
pub fn may_send(key: &str, source: Source, relays: bool) -> bool {
    match source {
        Source::Here | Source::ThatPeer => true,
        Source::OwnDevice => relays && !CONTROL.contains(&key),
        Source::Blocked => false,
    }
}

/// Who asks "Use the same settings as <device>?" on a first connect (protocol-v1.json, settingsAsker).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    Local,
    Remote,
    Nobody,
}

pub fn asker(local_first: bool, local_new: bool, asks_first: bool, remote_first: bool, remote_new: bool) -> Asker {
    match (local_first && remote_first, local_new, remote_new) {
        (true, true, false) => Asker::Local,
        (true, false, true) => Asker::Remote,
        (true, true, true) if asks_first => Asker::Local,
        (true, true, true) => Asker::Remote,
        _ => Asker::Nobody,
    }
}

/// A settings.snapshot or settings.update.
#[derive(Debug, Default, PartialEq)]
pub struct Payload {
    records: Records,
    first: bool,
    new: bool,
    answered: bool,
}

/// The payload, or the code to answer with.
pub fn decode(plain: &[u8]) -> Result<Payload, &'static str> {
    let invalid = "invalid_message";
    let Some(Value::Object(o)) = (plain.len() <= PAYLOAD).then(|| phone::strict(plain)).flatten() else { return Err(invalid) };
    let schema = integer(o.get("schema")).ok_or(invalid)?;
    let Some(Value::Object(entries)) = o.get("records") else { return Err(invalid) };
    if schema != SCHEMA {
        return Err("unsupported_schema");
    }
    let waiting = o.get("waiting").and_then(Value::as_array).map_or(0, Vec::len);
    if entries.len() > MAX_RECORDS || waiting > MAX_RECORDS {
        return Err(invalid);
    }
    let records = entries.iter().filter_map(|(k, v)| Some((key_of(k)?.to_string(), Record::read(k, v)?))).collect();
    let yes = |name: &str| o.get(name) == Some(&Value::Bool(true));
    Ok(Payload { records, first: yes("first"), new: yes("new"), answered: yes("answered") })
}

// MARK: - Engine

/// What is kept between launches.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Kept {
    version: u32,
    records: Records,
    /// Which device each record arrived from; none for one made here. Not `changedBy`, which is what the sender wrote.
    origins: BTreeMap<String, String>,
    /// Keep mine: the time of the other value this device declined. Only a later change is taken by itself.
    settled: BTreeMap<String, i64>,
    /// Only on this computer.
    pinned: BTreeSet<String>,
    /// First-connect answers by device: use, keep, peer or auto.
    answers: BTreeMap<String, String>,
    /// The signed records already dealt with; none before the first time on this list.
    seen: Option<BTreeMap<String, String>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Normal,
    /// This device's person is asked.
    Asking,
    /// The other device asks; nothing is taken until its answer.
    Waiting,
}

/// One connected device. A record goes out only when it is neither what was sent nor what came, so nothing goes round.
#[derive(Default)]
struct Peer {
    ready: bool,
    phase: Phase,
    sent: BTreeMap<String, Stamp>,
    received: BTreeMap<String, Stamp>,
    known: Records,
    in_flight: VecDeque<(String, Records)>,
    send_answered: bool,
    /// Taken on Use these: sent back once, so the other device knows they match.
    echo: BTreeSet<String>,
    first: bool,
    new: bool,
    arrivals: VecDeque<Instant>,
    warned: Option<Instant>,
}

/// What the engine needs to know about the paired devices, read before it is locked.
#[derive(Clone, Debug, Default)]
struct Facts {
    /// Guests, servers and devices paired by link: they hear only what was chosen here, and what they say goes no further.
    blocked: HashSet<String>,
}

/// A setting signed by a device on the list, as the core's `data` gives it (accounts-contract A10).
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub value: Value,
    pub changed_at: i64,
    pub version: i64,
    pub device_id: String,
}

/// What the device list says about settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListData {
    records: BTreeMap<String, Listed>,
    keeps: BTreeMap<String, BTreeMap<String, Value>>,
    /// The other listed devices, by ID, with their names.
    others: BTreeMap<String, String>,
}

impl ListData {
    /// The core's answer to `data`, and the other members of `trust`. Settings this build does not know stay in the core.
    pub fn read(data: &Value, others: BTreeMap<String, String>) -> ListData {
        let mut list = ListData { others, ..Default::default() };
        for (key, r) in data["settings"].as_object().into_iter().flatten().filter(|(k, _)| key_of(k).is_some()) {
            let (Some(changed_at), Some(version), Some(device)) = (integer(r.get("changedAt")), integer(r.get("version")), r["deviceId"].as_str()) else { continue };
            if accepts(key, &r["value"]) {
                list.records.insert(key.clone(), Listed { value: r["value"].clone(), changed_at, version, device_id: device.into() });
            }
        }
        for (device, own) in data["own"].as_object().into_iter().flatten() {
            let kept = own["keeps"].as_object().into_iter().flatten().filter(|(k, v)| accepts(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect();
            list.keeps.insert(device.clone(), kept);
        }
        list
    }
}

/// What the account core is asked to do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListWork {
    /// `settings.put`: signs and sends these values.
    pub put: Map<String, Value>,
    /// `own.put` with these `keeps`, when they changed.
    pub keep: Option<Map<String, Value>>,
}

/// Something for the outside: a message to a device.
#[derive(Debug, PartialEq)]
struct Out {
    device: String,
    kind: &'static str,
    id: String,
    payload: Value,
}

#[derive(Debug, Default)]
struct Engine {
    me: String,
    kept: Kept,
    /// The settings this app has, and what they are now. Any other key is only stored and passed on.
    have: BTreeMap<String, Value>,
    started: bool,
    peers: BTreeMap<String, Peer>,
    list: Option<ListData>,
    list_asking: bool,
    keeps_sent: Option<Map<String, Value>>,
}

impl std::fmt::Debug for Peer {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Peer({:?}, ready {})", self.phase, self.ready)
    }
}

type Changes = BTreeMap<String, Value>;

impl Engine {
    fn record(&self, key: &str) -> Record {
        self.kept.records.get(key).cloned().unwrap_or_else(|| Record::unchosen(self.have.get(key).cloned().unwrap_or(Value::Bool(false))))
    }

    /// The setting already does what `value` means here. One this app does not have never differs.
    fn same(&self, key: &str, value: &Value) -> bool {
        self.have.get(key).is_none_or(|mine| mine == value)
    }

    fn pinned(&self, key: &str) -> bool {
        self.kept.pinned.contains(key)
    }

    fn on_list(&self, peer: &str) -> bool {
        self.list.as_ref().is_some_and(|l| l.others.contains_key(peer))
    }

    fn relays(&self, device: &str, facts: &Facts) -> bool {
        // On a list, only signed changes are passed on, and the core does that.
        self.list.is_none() && !facts.blocked.contains(device)
    }

    /// What the messages with `peer` leave out, apart from the pinned settings.
    fn left_out(&self, key: &str, peer: &str) -> bool {
        let control = CONTROL.contains(&key);
        if self.on_list(peer) { !(control && CONTROL_KEYS_SYNC) } else { control && !CONTROL_KEYS_SYNC }
    }

    fn may_go(&self, key: &str, record: &Record, peer: &str, facts: &Facts) -> bool {
        let by = (!record.changed_by.is_empty() && record.changed_by != self.me).then_some(&record.changed_by);
        let source = match self.kept.origins.get(key).or(by) {
            None => Source::Here,
            Some(o) if o.strip_prefix(NOT_PASSED_ON).unwrap_or(o) == peer => Source::ThatPeer,
            Some(o) if o.starts_with(NOT_PASSED_ON) || !self.relays(o, facts) => Source::Blocked,
            Some(_) => Source::OwnDevice,
        };
        may_send(key, source, self.relays(peer, facts))
    }

    /// The app says which settings it has. A value that is not the default, from before this build synced, counts as chosen.
    /// A chosen record that the app does not match (it stopped before it could write the value) is applied again.
    fn start(&mut self, values: &Map<String, Value>, defaults: &Map<String, Value>) -> Changes {
        self.have = values.iter().filter(|(k, v)| accepts(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect();
        self.started = true;
        let mut changes = Changes::new();
        for (key, value) in self.have.clone() {
            match self.kept.records.get(&key) {
                Some(r) if r.chosen() => {
                    if r.value != value {
                        changes.insert(key.clone(), r.value.clone());
                        self.have.insert(key, r.value.clone());
                    }
                }
                _ if defaults.get(&key).is_some_and(|d| *d != value) => {
                    self.kept.records.insert(key, Record { value, changed_at: 1, version: 1, changed_by: self.me.clone() });
                }
                _ => {
                    self.kept.records.insert(key, Record::unchosen(value));
                }
            }
        }
        changes
    }

    /// The person changed these here.
    fn set(&mut self, values: &Map<String, Value>, now: i64) -> bool {
        let mut any = false;
        for (key, value) in values.iter().filter(|(k, v)| accepts(k, v)) {
            self.have.insert(key.clone(), value.clone());
            let old = self.record(key);
            if old.chosen() && old.value == *value {
                continue;
            }
            self.kept.records.insert(key.clone(), old.changed(value.clone(), now, &self.me));
            self.kept.origins.remove(key);
            any = true;
        }
        any
    }

    fn take(&mut self, key: &str, record: Record, origin: String, changes: &mut Changes) {
        if let Some(mine) = self.have.get_mut(key).filter(|mine| **mine != record.value) {
            *mine = record.value.clone();
            changes.insert(key.into(), record.value.clone());
        }
        self.kept.records.insert(key.into(), record);
        self.kept.origins.insert(key.into(), origin);
    }

    fn came_from(&self, peer: &str, facts: &Facts) -> String {
        if self.relays(peer, facts) { peer.into() } else { format!("{NOT_PASSED_ON}{peer}") }
    }

    fn connect(&mut self, peer: &str, facts: &Facts) -> Out {
        let out: Records = KEYS
            .iter()
            .map(|(k, _)| (k.to_string(), self.record(k)))
            .filter(|(k, r)| self.kept.records.contains_key(k) && !self.pinned(k) && !self.left_out(k, peer) && self.may_go(k, r, peer, facts))
            .collect();
        let id = crate::crypto::uuid4();
        let mut p = Peer { first: !self.kept.answers.contains_key(peer), new: self.kept.answers.is_empty(), ..Default::default() };
        p.sent = out.iter().map(|(k, r)| (k.clone(), r.stamp())).collect();
        let payload = json!({"schema": SCHEMA, "maxSchema": SCHEMA, "records": out, "waiting": [], "first": p.first, "new": p.new});
        p.in_flight.push_back((id.clone(), out));
        self.peers.insert(peer.into(), p);
        Out { device: peer.into(), kind: "settings.snapshot", id, payload }
    }

    /// Settings that differ between this device and `peer`: what Use these would change.
    fn differing(&self, peer: &str) -> Vec<String> {
        let Some(p) = self.peers.get(peer) else { return Vec::new() };
        p.known.iter().filter(|(k, r)| !self.pinned(k) && !self.left_out(k, peer) && !self.same(k, &r.value)).map(|(k, _)| k.clone()).collect()
    }

    /// Keep mine, here or there: what differs stays as it is on both sides, and only a later change is taken by itself.
    fn keep_differing(&mut self, peer: &str) {
        for key in self.differing(peer) {
            let declined = self.peers[peer].known[&key].changed_at;
            let settled = self.kept.settled.entry(key.clone()).or_default();
            *settled = declined.max(*settled);
            self.hold(&key);
            let stamp = self.record(&key).stamp();
            if let Some(p) = self.peers.get_mut(peer) {
                p.sent.insert(key, stamp);
            }
        }
    }

    /// A value nobody chose becomes chosen, so no snapshot replaces it quietly.
    fn hold(&mut self, key: &str) {
        let r = self.record(key);
        if !r.chosen() {
            self.kept.records.insert(key.into(), Record { value: r.value, changed_at: 1, version: 1, changed_by: self.me.clone() });
            self.kept.origins.remove(key);
        }
    }

    fn receive(&mut self, peer: &str, snapshot: bool, payload: Payload, asks_first: bool, facts: &Facts) -> Received {
        let mut done = Received::default();
        let Some(p) = self.peers.get(peer) else { return done };
        let (first, new, phase) = (p.first, p.new, p.phase);
        let incoming: Records = payload.records.into_iter().filter(|(k, _)| !self.left_out(k, peer)).collect();
        if let Some(p) = self.peers.get_mut(peer) {
            for (key, r) in &incoming {
                p.received.insert(key.clone(), r.stamp());
                p.known.insert(key.clone(), r.clone());
            }
        }
        if snapshot {
            match asker(first, new, asks_first, payload.first, payload.new) {
                Asker::Remote => {
                    self.peer(peer).phase = Phase::Waiting;
                    return done;
                }
                Asker::Local if !self.differing(peer).is_empty() => {
                    self.peer(peer).phase = Phase::Asking;
                    done.question = true;
                    return done;
                }
                Asker::Local => {
                    self.kept.answers.insert(peer.into(), "use".into());
                    self.peer(peer).send_answered = true;
                }
                Asker::Nobody => {
                    self.kept.answers.entry(peer.into()).or_insert_with(|| "auto".into());
                }
            }
            self.peer(peer).ready = true;
        } else if !self.peer(peer).ready {
            if phase != Phase::Waiting || !payload.answered {
                return done;
            }
            // The person there answered: this side never pushes over it.
            self.keep_differing(peer);
            self.kept.answers.insert(peer.into(), "peer".into());
            let p = self.peer(peer);
            (p.phase, p.ready) = (Phase::Normal, true);
        }
        let origin = self.came_from(peer, facts);
        for (key, remote) in incoming {
            if self.pinned(&key) {
                continue;
            }
            let (local, theirs) = (self.record(&key), remote.stamp());
            let mine = local.stamp();
            let takes = if snapshot {
                let newer = CATCH_UP_TAKES_NEWER && takes_newer(&mine, &theirs, self.kept.settled.get(&key).copied().unwrap_or(0));
                newer || (!local.chosen() && remote.chosen())
            } else {
                theirs > mine
            };
            if takes {
                self.take(&key, remote, origin.clone(), &mut done.changes);
                done.applied.push(key);
            } else if mine != theirs && (!snapshot || (local.chosen() && remote.chosen() && !self.same(&key, &remote.value))) {
                done.kept.push(key);
            }
        }
        done
    }

    fn peer(&mut self, id: &str) -> &mut Peer {
        self.peers.entry(id.into()).or_default()
    }

    fn answer(&mut self, peer: &str, take: bool, facts: &Facts) -> Changes {
        let mut changes = Changes::new();
        if self.peers.get(peer).is_none_or(|p| p.phase != Phase::Asking) {
            return changes;
        }
        if take {
            let origin = self.came_from(peer, facts);
            for key in self.differing(peer) {
                let theirs = self.peers[peer].known[&key].clone();
                self.take(&key, theirs, origin.clone(), &mut changes);
                self.peer(peer).echo.insert(key);
            }
        } else {
            self.keep_differing(peer);
        }
        self.kept.answers.insert(peer.into(), if take { "use" } else { "keep" }.into());
        let p = self.peer(peer);
        (p.phase, p.ready, p.send_answered) = (Phase::Normal, true, true);
        changes
    }

    /// What each ready device has not seen yet, marked as sent.
    fn flush(&mut self, facts: &Facts) -> Vec<Out> {
        let mut all = Vec::new();
        let ids: Vec<String> = self.peers.iter().filter(|(_, p)| p.ready).map(|(id, _)| id.clone()).collect();
        for id in ids {
            let p = &self.peers[&id];
            let out: Records = self
                .kept
                .records
                .iter()
                .filter(|(k, r)| {
                    let stamp = Some(r.stamp());
                    let unseen = p.sent.get(*k) != stamp.as_ref() && p.received.get(*k) != stamp.as_ref() && self.may_go(k, r, &id, facts);
                    (unseen || p.echo.contains(*k)) && !self.pinned(k) && !self.left_out(k, &id)
                })
                .map(|(k, r)| (k.clone(), r.clone()))
                .collect();
            if out.is_empty() && !p.send_answered {
                continue;
            }
            let message = crate::crypto::uuid4();
            let mut payload = json!({"schema": SCHEMA, "records": out, "waiting": []});
            let p = self.peer(&id);
            if std::mem::take(&mut p.send_answered) {
                payload["answered"] = json!(true);
            }
            p.echo.clear();
            p.sent.extend(out.iter().map(|(k, r)| (k.clone(), r.stamp())));
            p.in_flight.push_back((message.clone(), out));
            if p.in_flight.len() > MAX_IN_FLIGHT {
                p.in_flight.pop_front();
            }
            all.push(Out { device: id, kind: "settings.update", id: message, payload });
        }
        all
    }

    /// The device holds what it applied from that message.
    fn acknowledged(&mut self, peer: &str, message: &str, applied: &[&str]) {
        let Some(p) = self.peers.get_mut(peer) else { return };
        let Some(at) = p.in_flight.iter().position(|(id, _)| id == message) else { return };
        let Some((_, sent)) = p.in_flight.remove(at) else { return };
        p.known.extend(sent.into_iter().filter(|(k, _)| applied.contains(&k.as_str())));
    }

    /// This value on every device. A device that keeps its own is left alone.
    fn apply_to_all(&mut self, key: &str, now: i64) {
        let Some(value) = self.have.get(key).cloned() else { return };
        self.kept.pinned.remove(key);
        let mut base = self.record(key);
        for known in self.peers.values().filter_map(|p| p.known.get(key)) {
            if known.stamp() > base.stamp() {
                base = known.clone();
            }
        }
        let me = self.me.clone();
        self.kept.records.insert(key.into(), base.changed(value, now, &me));
        self.kept.origins.remove(key);
    }

    /// Only on this computer. Off again takes the newest value another device has, or, with none here, the next one's.
    fn pin(&mut self, key: &str, on: bool, facts: &Facts) -> Changes {
        let mut changes = Changes::new();
        if on {
            self.kept.pinned.insert(key.into());
            return changes;
        }
        if !self.kept.pinned.remove(key) {
            return changes;
        }
        let shared = self.list.as_ref().and_then(|l| l.records.get(key)).cloned().filter(|_| !CONTROL.contains(&key));
        let newest = self
            .peers
            .iter()
            .filter(|(id, p)| p.ready && !self.left_out(key, id))
            .filter_map(|(id, p)| p.known.get(key).filter(|r| r.chosen()).map(|r| (id.clone(), r.clone())))
            .max_by_key(|(_, r)| r.stamp());
        if let Some(shared) = shared {
            self.take(key, shared.record(), format!("{NOT_PASSED_ON}{LIST}"), &mut changes);
        } else if let Some((id, r)) = newest {
            let origin = self.came_from(&id, facts);
            self.take(key, r, origin, &mut changes);
        } else {
            let value = self.record(key).value;
            self.kept.records.insert(key.into(), Record { value, changed_at: 1, version: 1, changed_by: self.me.clone() });
            self.kept.origins.remove(key);
            self.kept.settled.remove(key);
        }
        changes
    }

    // MARK: The signed records of the device list. The core checks and merges them; this applies them.

    /// Changed here since the list's own change, and not declined.
    fn made_here_after(&self, key: &str, listed: Option<&Listed>) -> bool {
        let local = self.record(key);
        if !self.have.contains_key(key) || !local.chosen() || self.kept.origins.contains_key(key) {
            return false;
        }
        listed.is_none_or(|l| local.changed_at > l.changed_at.max(self.kept.settled.get(key).copied().unwrap_or(0)) && !self.same(key, &l.value))
    }

    /// Nobody has chosen a setting on this device yet, as on one just set up: it takes the list's without a question.
    fn untouched(&self) -> bool {
        !self.kept.records.iter().any(|(k, r)| r.chosen() && !CONTROL.contains(&k.as_str()) && !self.kept.origins.contains_key(k))
    }

    /// Listed settings whose value here differs.
    fn keeps(&self) -> Map<String, Value> {
        let records = self.list.iter().flat_map(|l| &l.records);
        records.filter(|(k, l)| !CONTROL.contains(&k.as_str()) && !self.same(k, &l.value)).filter_map(|(k, _)| Some((k.clone(), self.have.get(k)?.clone()))).collect()
    }

    /// The list's settings, what a device keeps, or who is listed changed. `None`: this device is on no list.
    fn list_changed(&mut self, list: Option<ListData>, now: i64) -> Changes {
        let mut changes = Changes::new();
        self.list = list;
        let Some(list) = self.list.clone() else {
            // Off the list: every value stays. Joining one again asks again.
            (self.kept.seen, self.list_asking, self.keeps_sent) = (None, false, None);
            return changes;
        };
        if !self.started {
            return changes;
        }
        if self.kept.seen.is_none() {
            self.list_asking = !self.untouched() && self.keeps().keys().any(|k| !self.pinned(k));
            if self.list_asking {
                return changes;
            }
        }
        // After a clean start with the recovery key this device signed every record itself, without having the values yet.
        let first = self.kept.seen.is_none();
        let seen = self.kept.seen.take().unwrap_or_default();
        for (key, listed) in &list.records {
            let away = !CATCH_UP_TAKES_NEWER && now - listed.changed_at > LATE_MS && self.record(key).chosen();
            let known = seen.get(key) == Some(&listed.stamp()) || (listed.device_id == self.me && !first);
            if !known && !away && !CONTROL.contains(&key.as_str()) && !self.pinned(key) && !self.made_here_after(key, Some(listed)) {
                self.take(key, listed.record(), format!("{NOT_PASSED_ON}{LIST}"), &mut changes);
            }
        }
        self.kept.seen = Some(list.stamps());
        changes
    }

    fn answer_list(&mut self, take: bool) -> Changes {
        let mut changes = Changes::new();
        let Some(list) = self.list.clone().filter(|_| self.list_asking) else { return changes };
        self.list_asking = false;
        for key in self.keeps().keys().filter(|k| !self.kept.pinned.contains(*k)).cloned().collect::<Vec<_>>() {
            let listed = &list.records[&key];
            if take {
                self.take(&key, listed.record(), format!("{NOT_PASSED_ON}{LIST}"), &mut changes);
            } else {
                self.hold(&key);
                self.kept.settled.insert(key.clone(), listed.changed_at.max(self.record(&key).changed_at));
            }
        }
        self.kept.seen = Some(list.stamps());
        changes
    }

    /// What the core is to sign and send for this device.
    fn list_work(&mut self) -> ListWork {
        let mut work = ListWork::default();
        if self.list.is_none() || self.list_asking || !self.started {
            return work;
        }
        for (key, value) in &self.have {
            let listed = self.list.as_ref().and_then(|l| l.records.get(key));
            if !CONTROL.contains(&key.as_str()) && !self.pinned(key) && self.made_here_after(key, listed) {
                work.put.insert(key.clone(), value.clone());
            }
        }
        let keeps = self.keeps();
        if self.keeps_sent.as_ref() != Some(&keeps) {
            self.keeps_sent = Some(keeps.clone());
            work.keep = Some(keeps);
        }
        work
    }

    /// Rows with something to show, for the settings this app has.
    fn rows(&self, name: &dyn Fn(&str) -> String) -> Map<String, Value> {
        let mut rows = Map::new();
        for (key, here) in self.have.iter().filter(|(k, _)| CONTROL_KEYS_SYNC || !CONTROL.contains(&k.as_str())) {
            let mut there: Vec<(String, Value)> = self
                .peers
                .iter()
                .filter(|(id, p)| p.ready && !self.left_out(key, id))
                .filter_map(|(id, p)| Some((name(id), p.known.get(key)?.value.clone())))
                .collect();
            if let Some(list) = self.list.as_ref().filter(|_| !self.list_asking) {
                if let Some(shared) = list.records.get(key) {
                    there.extend(list.others.iter().map(|(id, n)| (n.clone(), list.keeps.get(id).and_then(|k| k.get(key)).unwrap_or(&shared.value).clone())));
                }
            }
            if !there.iter().any(|(_, v)| v != here) {
                there.clear();
            }
            if self.pinned(key) || !there.is_empty() {
                let there: Vec<Value> = there.into_iter().map(|(name, value)| json!({"name": name, "value": value})).collect();
                rows.insert(key.clone(), json!({"pinned": self.pinned(key), "here": here, "there": there}));
            }
        }
        rows
    }

    /// More than 20 messages in 10 seconds: the extras are dropped. The second value: say so, once a window.
    fn admit(&mut self, peer: &str, now: Instant) -> (bool, bool) {
        let Some(p) = self.peers.get_mut(peer) else { return (false, false) };
        while p.arrivals.front().is_some_and(|t| now.duration_since(*t) >= RATE_WINDOW) {
            p.arrivals.pop_front();
        }
        if p.arrivals.len() < RATE {
            p.arrivals.push_back(now);
            return (true, false);
        }
        let warn = p.warned.is_none_or(|t| now.duration_since(t) >= RATE_WINDOW);
        if warn {
            p.warned = Some(now);
        }
        (false, warn)
    }
}

/// What a snapshot or update did.
#[derive(Debug, Default)]
struct Received {
    applied: Vec<String>,
    kept: Vec<String>,
    changes: Changes,
    question: bool,
}

impl Listed {
    fn record(&self) -> Record {
        Record { value: self.value.clone(), changed_at: self.changed_at, version: self.version, changed_by: self.device_id.clone() }
    }

    fn stamp(&self) -> String {
        format!("{}.{}.{}", self.changed_at, self.version, self.device_id)
    }
}

impl ListData {
    fn stamps(&self) -> BTreeMap<String, String> {
        self.records.iter().map(|(k, l)| (k.clone(), l.stamp())).collect()
    }
}

// MARK: - The client's side

#[derive(Default)]
pub struct State {
    engine: Option<Engine>,
    /// What is in storage, so nothing is written twice.
    saved: Vec<u8>,
    /// Devices that cannot read this schema, until their next session.
    refused: HashSet<String>,
    flush_scheduled: bool,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Never a guest, a server or an agent.
fn may_sync(inner: &Inner, device_id: &str) -> bool {
    let known = inner.trust.lock().unwrap().get(device_id).is_some_and(|d| !d.guest && d.platform.as_deref() != Some("cli"));
    known && inner.policy_for(device_id).get(FEATURE) && inner.remote_features(device_id).is_some_and(|r| r.get(FEATURE) && !r.get("agent_draft1"))
}

fn facts(inner: &Inner) -> Facts {
    let trust = inner.trust.lock().unwrap();
    Facts { blocked: trust.all().iter().filter(|d| d.guest || d.by_invite() || d.platform.as_deref() == Some("cli")).map(|d| d.device_id.clone()).collect() }
}

fn name_of(inner: &Inner, device_id: &str) -> String {
    inner.trust.lock().unwrap().get(device_id).map(|d| d.name.clone()).unwrap_or_default()
}

/// Both devices new to settings sync: a phone asks, a Mac waits, and between two computers the lower device ID asks.
fn asks_first(inner: &Inner, device_id: &str) -> bool {
    match inner.trust.lock().unwrap().get(device_id).and_then(|d| d.platform.clone()).as_deref() {
        Some("android") => false,
        Some("windows" | "linux" | "ios") => inner.device_id() < device_id,
        _ => true,
    }
}

/// Runs `f` on the engine and saves what is kept. The facts are read first: trust has a lock of its own.
fn with<R>(inner: &Inner, f: impl FnOnce(&mut Engine, &Facts) -> R) -> R {
    let facts = facts(inner);
    let mut state = inner.phone.settings.lock().unwrap();
    let State { engine, saved, .. } = &mut *state;
    let engine = engine.get_or_insert_with(|| {
        let kept = inner.storage.load(STORAGE_KEY).ok().flatten().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Engine { me: inner.device_id().to_string(), kept, ..Default::default() }
    });
    let result = f(engine, &facts);
    engine.kept.version = 1;
    if let Some(bytes) = serde_json::to_vec(&engine.kept).ok().filter(|b| b != saved) {
        let _ = inner.storage.store(STORAGE_KEY, &bytes);
        *saved = bytes;
    }
    result
}

fn send(inner: &Inner, out: Out) {
    if let Ok((handle, _)) = inner.feature_session(&out.device, FEATURE) {
        let _ = handle.send_encrypted(out.kind, out.payload.to_string().into_bytes(), out.id);
    }
}

fn reply(inner: &Inner, device_id: &str, kind: &'static str, payload: Value) {
    send(inner, Out { device: device_id.into(), kind, id: crate::crypto::uuid4(), payload });
}

fn fault(inner: &Inner, device_id: &str, code: &str) {
    reply(inner, device_id, "settings.error", json!({"schema": SCHEMA, "code": code, "maxSchema": SCHEMA}));
}

fn flush(inner: &Inner) {
    inner.phone.settings.lock().unwrap().flush_scheduled = false;
    for out in with(inner, |e, facts| e.flush(facts)) {
        send(inner, out);
    }
}

fn flush_soon(inner: &Inner) {
    if std::mem::replace(&mut inner.phone.settings.lock().unwrap().flush_scheduled, true) {
        return;
    }
    phone::after(inner, DEBOUNCE, flush);
}

/// Tells the app what to write, and that its rows may read differently.
fn tell(inner: &Inner, from: &str, changes: Changes) {
    if !changes.is_empty() {
        phone::emit(inner, Area::Settings, "", "apply", 0, json!({"values": changes, "from": from}));
    }
    phone::emit(inner, Area::Settings, "", "changed", 0, json!({}));
}

/// Hands this device's changes to the list, which signs them and sends them on (account.rs). The list then answers with
/// `list_changed`, where they are no longer new, so this comes to an end.
fn give_to_list(inner: &Inner) {
    let work = with(inner, |e, _| e.list_work());
    if !work.put.is_empty() {
        inner.account_change(work.put);
    }
    if let Some(keep) = work.keep {
        inner.account_keeps(keep);
    }
}

/// From the account core: what `data` says now, or None when this device is on no list.
pub(crate) fn list_changed(inner: &Inner, list: Option<ListData>) {
    let (changes, asking) = with(inner, |e, _| (e.list_changed(list, now_ms()), e.list_asking));
    if asking {
        phone::emit(inner, Area::Settings, "", "question", 0, json!({}));
    }
    tell(inner, "", changes);
    give_to_list(inner);
}

pub(crate) fn features_changed(inner: &Inner, device_id: &str) {
    let refused = inner.phone.settings.lock().unwrap().refused.contains(device_id);
    let available = !refused && may_sync(inner, device_id);
    let out = with(inner, |e, facts| match (available && e.started, e.peers.contains_key(device_id)) {
        (true, false) => Some(e.connect(device_id, facts)),
        (false, true) => {
            e.peers.remove(device_id);
            None
        }
        _ => None,
    });
    if let Some(out) = out {
        send(inner, out);
    }
}

pub(crate) fn disconnected(inner: &Inner, device_id: &str) {
    inner.phone.settings.lock().unwrap().refused.remove(device_id);
    if with(inner, |e, _| e.peers.remove(device_id).is_some()) {
        tell(inner, "", Changes::new());
    }
}

/// The device's answer goes; every value stays.
pub(crate) fn forgotten(inner: &Inner, device_id: &str) {
    disconnected(inner, device_id);
    with(inner, |e, _| e.kept.answers.remove(device_id));
}

pub(crate) fn receive(inner: &Inner, device_id: &str, kind: &str, plain: &[u8]) {
    let Ok(wrapped) = serde_json::from_slice::<Value>(plain) else { return };
    let (Some(message), Some(text)) = (wrapped["messageId"].as_str(), wrapped["plaintext"].as_str()) else { return };
    let (admitted, warn) = with(inner, |e, _| e.admit(device_id, Instant::now()));
    if warn {
        fault(inner, device_id, "rate_limited");
    }
    if !admitted {
        return;
    }
    match kind {
        "settings.snapshot" | "settings.update" => receive_records(inner, device_id, kind == "settings.snapshot", message, text.as_bytes()),
        "settings.ack" => {
            let Some(Value::Object(o)) = phone::strict(text.as_bytes()) else { return };
            let applied: Vec<&str> = o.get("applied").and_then(Value::as_array).into_iter().flatten().take(MAX_RECORDS).filter_map(Value::as_str).collect();
            if let Some(of) = o.get("ackOf").and_then(Value::as_str) {
                with(inner, |e, _| e.acknowledged(device_id, of, &applied));
                tell(inner, "", Changes::new());
            }
        }
        "settings.error" => {
            let Some(Value::Object(o)) = phone::strict(text.as_bytes()) else { return };
            // Only a schema the other device cannot read stops this, until its next session.
            if o.get("code").and_then(Value::as_str) == Some("unsupported_schema") {
                inner.phone.settings.lock().unwrap().refused.insert(device_id.into());
                with(inner, |e, _| e.peers.remove(device_id));
            }
        }
        _ => {}
    }
}

fn receive_records(inner: &Inner, device_id: &str, snapshot: bool, message: &str, plain: &[u8]) {
    let mut payload = match decode(plain) {
        Ok(payload) => payload,
        Err(code) => return fault(inner, device_id, code),
    };
    let (latest, count) = (now_ms() + FUTURE_MS, payload.records.len());
    payload.records.retain(|_, r| r.changed_at <= latest);
    if payload.records.len() != count {
        fault(inner, device_id, "invalid_message");
    }
    let first = asks_first(inner, device_id);
    let done = with(inner, |e, facts| e.receive(device_id, snapshot, payload, first, facts));
    reply(inner, device_id, "settings.ack", json!({"schema": SCHEMA, "ackOf": message, "applied": done.applied, "kept": done.kept}));
    if done.question {
        phone::emit(inner, Area::Settings, "", "question", 0, json!({}));
    }
    tell(inner, &name_of(inner, device_id), done.changes);
    // What won here goes on, and a value this device kept goes back once.
    flush(inner);
}

pub(crate) fn command(inner: &Inner, command: &Value) -> Value {
    let key = || command["key"].as_str().and_then(key_of);
    match phone::op(command) {
        Some("start") => {
            let (Some(values), Some(defaults)) = (command["values"].as_object(), command["defaults"].as_object()) else { return phone::error("invalid") };
            let changes = with(inner, |e, _| e.start(values, defaults));
            tell(inner, "", changes);
            inner.connected_ids().iter().for_each(|id| features_changed(inner, id));
            give_to_list(inner);
            phone::ok(json!({}))
        }
        Some("set") => {
            let Some(values) = command["values"].as_object() else { return phone::error("invalid") };
            if with(inner, |e, _| e.started && e.set(values, now_ms())) {
                flush_soon(inner);
                give_to_list(inner);
                tell(inner, "", Changes::new());
            }
            phone::ok(json!({}))
        }
        Some("state") => {
            let names: BTreeMap<String, String> = inner.trust.lock().unwrap().all().iter().map(|d| (d.device_id.clone(), d.name.clone())).collect();
            let name = |id: &str| names.get(id).cloned().unwrap_or_default();
            let joining = inner.account_joining();
            let (rows, mut questions, asking) = with(inner, |e, _| {
                // The list settles what a device on it would ask, and soon also while this one is joining.
                let open: Vec<Value> = e.peers.iter().filter(|(id, p)| p.phase == Phase::Asking && !joining && !e.on_list(id)).map(|(id, _)| json!({"deviceId": id, "name": name(id)})).collect();
                (e.rows(&name), open, e.list_asking)
            });
            if asking {
                questions.push(json!({"deviceId": LIST, "name": ""}));
            }
            phone::ok(json!({"rows": rows, "questions": questions}))
        }
        Some("apply_to_all") => {
            let Some(key) = key() else { return phone::error("invalid") };
            with(inner, |e, _| e.apply_to_all(key, now_ms()));
            after_choice(inner, Changes::new())
        }
        Some("pin") => {
            let (Some(key), Some(on)) = (key(), boolean(command.get("on"))) else { return phone::error("invalid") };
            let changes = with(inner, |e, facts| e.pin(key, on, facts));
            after_choice(inner, changes)
        }
        Some("answer") => {
            let (Some(device), Some(take)) = (command["device"].as_str(), boolean(command.get("use"))) else { return phone::error("invalid") };
            let changes = with(inner, |e, facts| if device == LIST { e.answer_list(take) } else { e.answer(&device.to_ascii_lowercase(), take, facts) });
            after_choice(inner, changes)
        }
        _ => phone::error("invalid"),
    }
}

fn after_choice(inner: &Inner, changes: Changes) -> Value {
    tell(inner, "", changes);
    flush(inner);
    give_to_list(inner);
    phone::ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_600_000_000;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn device(id: &str) -> Engine {
        let mut e = Engine { me: id.into(), ..Default::default() };
        // Not the first device it ever met.
        e.kept.answers.insert("earlier".into(), "auto".into());
        let all: Map<String, Value> = KEYS.iter().map(|(k, words)| (k.to_string(), words.first().map_or(json!(false), |w| json!(w)))).collect();
        e.start(&all, &all);
        e
    }

    /// Devices that hear each other over ordered links, as sessions do.
    #[derive(Default)]
    struct Net {
        devices: BTreeMap<String, Engine>,
        links: Vec<(String, String)>,
        facts: BTreeMap<String, Facts>,
        queue: VecDeque<(String, Out)>,
    }

    impl Net {
        fn add(&mut self, id: &str) {
            self.devices.insert(id.into(), device(id));
        }

        fn link(&mut self, a: &str, b: &str) {
            for (x, y) in [(a, b), (b, a)] {
                self.links.push((x.into(), y.into()));
                let facts = self.facts.entry(x.into()).or_default().clone();
                let out = self.devices.get_mut(x).unwrap().connect(y, &facts);
                self.queue.push_back((x.into(), out));
            }
            self.run();
        }

        fn unlink(&mut self, a: &str, b: &str) {
            self.links.retain(|(x, y)| !(x == a && y == b) && !(x == b && y == a));
            self.devices.get_mut(a).unwrap().peers.remove(b);
            self.devices.get_mut(b).unwrap().peers.remove(a);
        }

        fn edit(&mut self, id: &str, key: &str, value: Value, at: i64) {
            self.devices.get_mut(id).unwrap().set(&object(json!({ key: value })), at);
            self.flush(id);
            self.run();
        }

        fn flush(&mut self, id: &str) {
            let facts = self.facts.entry(id.into()).or_default().clone();
            for out in self.devices.get_mut(id).unwrap().flush(&facts) {
                self.queue.push_back((id.into(), out));
            }
        }

        fn run(&mut self) {
            for _ in 0..200 {
                let Some((from, out)) = self.queue.pop_front() else { return };
                if !self.links.contains(&(from.clone(), out.device.clone())) {
                    continue;
                }
                let payload = decode(out.payload.to_string().as_bytes()).unwrap();
                let facts = self.facts.entry(out.device.clone()).or_default().clone();
                let to = self.devices.get_mut(&out.device).unwrap();
                let first = out.device < from;
                let done = to.receive(&from, out.kind == "settings.snapshot", payload, first, &facts);
                let applied: Vec<&str> = done.applied.iter().map(String::as_str).collect();
                self.devices.get_mut(&from).unwrap().acknowledged(&out.device, &out.id, &applied);
                self.flush(&out.device);
            }
            panic!("messages keep going round");
        }

        fn value(&self, id: &str, key: &str) -> Value {
            self.devices[id].have[key].clone()
        }
    }

    #[test]
    fn the_shared_rules() {
        let vectors: Value = serde_json::from_str(include_str!("../../../protocol/test-vectors/settings-sync-1.2.json")).unwrap();
        let stamp = |v: &Value| Stamp { changed_at: v["changedAt"].as_i64().unwrap(), version: v["version"].as_i64().unwrap(), changed_by: v["changedBy"].as_str().unwrap().into() };
        for c in vectors["catchUp"].as_array().unwrap() {
            assert_eq!(takes_newer(&stamp(&c["local"]), &stamp(&c["remote"]), c["settled"].as_i64().unwrap()), c["expect"].as_bool().unwrap(), "{}", c["name"]);
        }
        for c in vectors["passOn"].as_array().unwrap() {
            let source = match c["source"].as_str().unwrap() {
                "here" => Source::Here,
                "that_peer" => Source::ThatPeer,
                "own_device" => Source::OwnDevice,
                _ => Source::Blocked,
            };
            assert_eq!(may_send(c["key"].as_str().unwrap(), source, c["relays"].as_bool().unwrap()), c["expect"].as_bool().unwrap(), "{}", c["name"]);
        }
        assert_eq!(vectors["controlKeys"], json!(CONTROL));
        assert_eq!(vectors["futureLimitMs"], json!(FUTURE_MS));
    }

    /// The frozen vectors every platform reads the same way.
    #[test]
    fn the_frozen_vectors() {
        let v: Value = serde_json::from_str(include_str!("../../../protocol/test-vectors/protocol-v1.json")).unwrap();
        for c in v["settingsAsker"].as_array().unwrap() {
            let (l, r) = (&c["local"], &c["remote"]);
            let yes = |v: &Value| v.as_bool().unwrap();
            let got = match asker(yes(&l["first"]), yes(&l["new"]), yes(&l["phone"]), yes(&r["first"]), yes(&r["new"])) {
                Asker::Local => "local",
                Asker::Remote => "remote",
                Asker::Nobody => "none",
            };
            assert_eq!(got, c["expect"], "{}", c["name"]);
        }
        for c in v["settingsPayload"].as_array().unwrap() {
            let plain = c["plaintextString"].as_str().map(str::to_string).unwrap_or_else(|| c["plaintext"].to_string());
            match (decode(plain.as_bytes()), &c["expect"]) {
                (Err(code), expect) => assert_eq!(code == "invalid_message", expect.as_str() == Some("invalid"), "{}", c["name"]),
                (Ok(p), expect) => {
                    let records = expect["records"].as_object().unwrap_or_else(|| panic!("{}: read, but {expect} was expected", c["name"]));
                    assert_eq!(p.records.keys().collect::<BTreeSet<_>>(), records.keys().collect::<BTreeSet<_>>(), "{}", c["name"]);
                }
            }
        }
    }

    #[test]
    fn a_change_crosses_a_device_of_ones_own_but_control_never_does() {
        let mut net = Net::default();
        ["a", "b", "c"].iter().for_each(|d| net.add(d));
        net.link("a", "b");
        net.link("b", "c");
        net.edit("a", "feature.links", json!(true), NOW);
        assert_eq!(net.value("c", "feature.links"), json!(true));
        for key in CONTROL {
            net.edit("a", key, json!(true), NOW);
            assert_eq!(net.value("b", key), json!(CONTROL_KEYS_SYNC));
            assert_eq!(net.value("c", key), json!(false));
        }
    }

    /// Not in an update, not in a snapshot, and not after a restart that no longer knows the device.
    #[test]
    fn a_device_paired_by_link_changes_nothing_on_a_third() {
        let mut net = Net::default();
        ["a", "b", "linked"].iter().for_each(|d| net.add(d));
        net.facts.insert("b".into(), Facts { blocked: HashSet::from(["linked".to_string()]) });
        net.link("linked", "b");
        net.edit("linked", "feature.links", json!(true), NOW);
        assert_eq!(net.value("b", "feature.links"), json!(true));
        net.facts.clear();
        let kept = serde_json::to_vec(&net.devices["b"].kept).unwrap();
        net.devices.get_mut("b").unwrap().kept = serde_json::from_slice(&kept).unwrap();
        net.link("a", "b");
        assert_eq!(net.value("a", "feature.links"), json!(false));
    }

    #[test]
    fn a_device_that_was_away_takes_the_later_change() {
        let mut net = Net::default();
        ["a", "b"].iter().for_each(|d| net.add(d));
        net.edit("a", "feature.links", json!(true), NOW);
        net.edit("b", "feature.links", json!(true), NOW + 1);
        net.edit("b", "feature.links", json!(false), NOW + 2);
        net.link("a", "b");
        assert_eq!((net.value("a", "feature.links"), net.value("b", "feature.links")), (json!(false), json!(false)));
        assert!(net.devices["a"].rows(&|id| id.into()).is_empty());
    }

    #[test]
    fn keep_mine_holds_until_a_later_change() {
        let mut net = Net::default();
        ["a", "b"].iter().for_each(|d| net.add(d));
        net.devices.get_mut("a").unwrap().kept.answers.clear();
        net.edit("b", "feature.links", json!(true), NOW);
        net.link("a", "b");
        assert_eq!(net.devices["a"].peers["b"].phase, Phase::Asking);
        assert!(net.devices.get_mut("a").unwrap().answer("b", false, &Facts::default()).is_empty());
        net.flush("a");
        net.run();
        net.unlink("a", "b");
        net.link("a", "b");
        assert_eq!(net.value("a", "feature.links"), json!(false));
        assert_eq!(net.devices["a"].rows(&|id| id.into())["feature.links"]["there"], json!([{"name": "b", "value": true}]));
        net.edit("b", "feature.links", json!(false), NOW + 1);
        net.edit("b", "feature.links", json!(true), NOW + 2);
        assert_eq!(net.value("a", "feature.links"), json!(true));
    }

    #[test]
    fn only_on_this_computer() {
        let mut net = Net::default();
        ["a", "b"].iter().for_each(|d| net.add(d));
        net.link("a", "b");
        net.devices.get_mut("a").unwrap().pin("feature.links", true, &Facts::default());
        net.edit("b", "feature.links", json!(true), NOW);
        assert_eq!(net.value("a", "feature.links"), json!(false));
        assert_eq!(net.devices["a"].rows(&|id| id.into())["feature.links"]["pinned"], json!(true));
        // Shared again takes the others' value; Apply to all gives them this one.
        let changes = net.devices.get_mut("a").unwrap().pin("feature.links", false, &Facts::default());
        assert_eq!(changes["feature.links"], json!(true));
        net.devices.get_mut("a").unwrap().pin("feature.links", true, &Facts::default());
        net.edit("a", "feature.links", json!(false), NOW + 1);
        assert_eq!(net.value("b", "feature.links"), json!(true));
        net.devices.get_mut("a").unwrap().apply_to_all("feature.links", NOW + 2);
        net.flush("a");
        net.run();
        assert_eq!(net.value("b", "feature.links"), json!(false));
    }

    fn list(settings: Value, own: Value) -> Option<ListData> {
        Some(ListData::read(&json!({"settings": settings, "own": own}), BTreeMap::from([("b".to_string(), "Office PC".to_string())])))
    }

    #[test]
    fn a_device_where_nothing_was_chosen_takes_the_list_without_a_question() {
        let shared = json!({"feature.media": {"value": true, "changedAt": NOW, "version": 1, "deviceId": "b"}});
        let mut a = device("a");
        assert_eq!(a.list_changed(list(shared.clone(), json!({})), NOW)["feature.media"], json!(true));
        assert!(!a.list_asking && a.list_work().put.is_empty());
        // Also what it signed again itself, when it started the list clean with the recovery key.
        let mut again = device("b");
        assert_eq!(again.list_changed(list(shared.clone(), json!({})), NOW)["feature.media"], json!(true));
        // One choice made here is enough to be asked.
        let mut b = device("c");
        b.set(&object(json!({"feature.links": true})), NOW);
        assert!(b.list_changed(list(shared, json!({})), NOW).is_empty() && b.list_asking);
    }

    #[test]
    fn the_signed_list() {
        let mut a = device("a");
        a.set(&object(json!({"feature.links": true, "feature.screen": true})), NOW);
        let shared = json!({"feature.media": {"value": true, "changedAt": NOW, "version": 1, "deviceId": "b"}});
        // Joining asks, and nothing moves before the answer.
        assert!(a.list_changed(list(shared.clone(), json!({})), NOW).is_empty());
        assert!(a.list_asking);
        assert_eq!(a.list_work(), ListWork::default());
        assert_eq!(a.answer_list(true)["feature.media"], json!(true));
        // What only this device chose is signed; a control setting never is.
        let work = a.list_work();
        assert_eq!(work.put, object(json!({"feature.links": true})));
        assert_eq!(work.keep, Some(Map::new()));
        // A signed change goes to no device outside the list, and one from outside is never signed.
        a.connect("old", &Facts::default());
        assert_eq!(a.peers["old"].in_flight[0].1.get("feature.media"), None);
        // A value kept on the other device shows, and this device's own is told.
        a.pin("feature.media", true, &Facts::default());
        a.set(&object(json!({"feature.media": false})), NOW + 1);
        assert_eq!(a.list_work(), ListWork { put: object(json!({"feature.links": true})), keep: Some(object(json!({"feature.media": false}))) });
        // A record that stops counting changes nothing by itself.
        assert!(a.list_changed(list(json!({}), json!({})), NOW + 2).is_empty());
        assert_eq!(a.have["feature.media"], json!(false));
    }

    #[test]
    fn the_first_start_and_a_missed_write() {
        let mut e = Engine { me: "a".into(), ..Default::default() };
        let defaults = object(json!({"feature.links": true, "feature.media": false}));
        assert!(e.start(&object(json!({"feature.links": false, "feature.media": false})), &defaults).is_empty());
        assert!(e.record("feature.links").chosen(), "changed before this build");
        assert!(!e.record("feature.media").chosen());
        e.set(&object(json!({"feature.media": true})), NOW);
        // The app stopped before it wrote the value: it is asked to again.
        assert_eq!(e.start(&object(json!({"feature.links": false, "feature.media": false})), &defaults)["feature.media"], json!(true));
    }
}
