//! The ops (docs/protocol.md "Accounts", and the table in docs/session-client.md): one command on the stored state, and
//! everything the caller has to store, trust, send and show as the answer. No op does half of its work: an error leaves
//! the state as it was.

use super::data::{self, Own, Owns, Record, Settings};
use super::entry::{entry_name, key_id, uuid_bytes, uuid_text, Device, Entry, Fields, Id, MAX_KEEP};
use super::list::{self, List, Member, Relation, Via, View};
use super::lock::Lock;
use super::locked::{self, Contents};
use super::recovery::{self, RecoveryKey};
use super::sealing::Keys;
use super::{Fault, Io, MAX_DEVICES, MAX_LIST, MAX_MESSAGE};
use crate::b64;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

const STATE_VERSION: u32 = 1;
/// How long a device keeps what it had after it came off the list, and lets a removed one in to hear that it is.
pub const KEEP_MS: u64 = 30 * 24 * 60 * 60 * 1000;
pub const TOLD_MS: u64 = 60 * 60 * 1000;
/// A device that asked to join gives up after this long without an answer, as an invite does.
pub const JOIN_MS: u64 = 10 * 60 * 1000;
/// Device IDs remembered with their keys. Full, it learns no more, so that a flood cannot push out the ones it knows.
const MAX_SEATS: usize = 256;
/// After a No to a list started again, the same device can ask about another one after this long.
pub const ASK_MS: u64 = 24 * 60 * 60 * 1000;
/// Devices to drop that are remembered.
const MAX_DROPPED: usize = 128;
/// Settings and own data go out in messages of about this size.
const PART: usize = 32_000;
/// A list goes out in pieces of this many bytes, a multiple of 3 so that the pieces of base64url fit together.
const PIECE: usize = 30_000;
/// A list larger than this does not go into the box, which holds 64 KiB. Only a listed device doing harm makes one.
const BOX_LIST: usize = 40_000;

/// This device, as it pairs.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    pub device_id: String,
    /// The identity key, standard base64 as in `pairing.confirm`.
    pub key: String,
    pub platform: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Mode {
    #[default]
    Off,
    Joining,
    Waiting,
    On,
    Device,
    Removed,
    Reset,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Peer {
    device_id: String,
    key: String,
}

impl Peer {
    fn read(value: &Value) -> Result<Peer, Fault> {
        let peer: Peer = serde_json::from_value(value.clone()).map_err(|_| Fault::Invalid)?;
        let peer = Peer { device_id: peer.device_id.to_ascii_lowercase(), key: peer.key };
        peer.parts()?;
        Ok(peer)
    }

    fn of(device: &Device) -> Peer {
        Peer { device_id: uuid_text(&device.id), key: b64::std_encode(&device.key) }
    }

    fn parts(&self) -> Result<([u8; 16], [u8; 65]), Fault> {
        let key = b64::std_decode(&self.key).and_then(|k| <[u8; 65]>::try_from(k).ok()).filter(|k| k[0] == 4);
        Ok((uuid_bytes(&self.device_id).ok_or(Fault::Invalid)?, key.ok_or(Fault::Invalid)?))
    }

}

/// A device that asked to join, by its `account.join`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Join {
    peer: Peer,
    platform: String,
    seal: String,
    write: String,
    via: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

/// A paired device that was asked to join, or that asked this one, and by which way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invited {
    peer: Peer,
    via: String,
    #[serde(default)]
    again: bool,
    /// With `again`, on the device that is asked: which list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    list: Option<String>,
}

/// What the box at the service held when this device last read or wrote it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Server {
    revision: String,
    /// [List::digest], [data::digest], the box key's ID, the recovery key's write key.
    state: String,
    data: String,
    key: String,
    recovery: String,
    marks: Vec<String>,
    /// The service does not take this device's word for this box.
    shut: bool,
}

/// A device that came off the list, for the host to drop. `removal`: its membership, so another removal reads differently.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dropped {
    peer: Peer,
    removal: String,
    /// The membership whose removal took it off: its own or that of the one that brought it. And on which root.
    #[serde(default)]
    cause: Option<String>,
    #[serde(default)]
    root: String,
    at: u64,
    /// When it was last told. It is let in for that and nothing else, so not again for an hour.
    #[serde(default)]
    told: u64,
}

/// Whom this device knows by an ID. An ID and its key are made together and never part, so another key under the same ID is
/// somebody else, whatever a list says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Seat {
    key: String,
    member: String,
    /// A person compared its code here, or it has been connected with this key. Only seen on a list, it is whoever came first,
    /// and that can be a stolen device's word that was faster.
    sure: bool,
    /// As first seen here. Nobody but the device itself changes what is shown of it.
    name: String,
    at: u64,
    by: Option<String>,
    by_name: Option<String>,
    via: String,
}

/// What this device had when it came off the list, for a while: the recovery key can start again from it, and so can a
/// list that was started again with that key and names this device.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Last {
    at: u64,
    seed: String,
    list: String,
    keys: Vec<String>,
    tailscale: bool,
    settings: Settings,
    own: Owns,
}

/// The list this device left behind when it started again without the recovery key, for as long as the service has its box.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Earlier {
    list: String,
    seed: String,
    keys: Vec<String>,
}

/// The pieces of a list that have come so far.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Pieces {
    from: Peer,
    of: u64,
    got: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct State {
    version: u32,
    mode: Mode,
    account: bool,
    tailscale: bool,
    /// 32 random bytes behind this device's seal and write keys.
    seed: String,
    list: String,
    /// The box key in force, and the [View::out] it is good for.
    lock: Option<Lock>,
    lock_out: String,
    /// Box keys, the newest first. The older ones open a box that somebody wrote before hearing of the change.
    keys: Vec<String>,
    recovery_unsaved: bool,
    /// The recovery key until the person has saved it, so that closing the app does not lose it. Then gone from here.
    recovery_key: Option<String>,
    /// Deleted boxes the person said to leave.
    left: Vec<String>,
    unconfirmed: bool,
    /// When this device began to join.
    since: u64,
    /// The one device a joining device listens to, and the computers that may check it.
    expect: Option<Peer>,
    helpers: Vec<Peer>,
    /// Listed device: who asked to join, and which paired devices were invited to.
    joins: BTreeMap<String, Join>,
    invited: BTreeMap<String, Invited>,
    /// Devices the person forgot on this one alone.
    forgotten: Vec<String>,
    dropped: Vec<Dropped>,
    /// Memberships whose removal a person here answered by pairing the device again.
    repaired: Vec<String>,
    /// By device ID.
    seats: BTreeMap<String, Seat>,
    /// Second claims to an ID that the person has been told of.
    doubles: Vec<String>,
    /// Lists started again that the person said no to, by the device that asked: which, and when.
    refused: BTreeMap<String, (String, u64)>,
    last: Option<Last>,
    earlier: Option<Earlier>,
    pieces: Option<Pieces>,
    /// The write key of the recovery key before this one, until the service has a box that names the new one.
    writer: Option<String>,
    settings: Settings,
    own: Owns,
    /// Joined, and the settings the others share have not come yet: nothing here may be taken for a change to them.
    pending: bool,
    server: Option<Server>,
    writing: Option<Server>,
    extra: Vec<(u8, String)>,
}

struct Engine<'a> {
    me: Peer,
    platform: super::entry::Platform,
    name: String,
    now: u64,
    st: State,
    list: Option<List>,
    io: &'a mut dyn Io,
    send: Vec<Value>,
    news: Vec<Value>,
    reply: Map<String, Value>,
    /// Entries, settings and own data that changed here and go to the other listed devices.
    list_changed: bool,
    settings_changed: Vec<String>,
    own_changed: Vec<String>,
    /// The device a message came from: it has what it sent.
    from: Option<Peer>,
    /// Taken off by starting again, before anything of it is on the list here.
    struck: Vec<(Id, Device)>,
    own_member: std::cell::RefCell<Option<(String, Id)>>,
}

fn id_text(id: &Id) -> String {
    b64::url_encode(id)
}

fn id_read(text: &str) -> Option<Id> {
    b64::url_decode(text)?.try_into().ok()
}

fn array32(text: &str) -> Result<[u8; 32], Fault> {
    b64::url_decode(text).and_then(|b| b.try_into().ok()).ok_or(Fault::Invalid)
}

fn text<'v>(v: &'v Value, key: &str) -> &'v str {
    v[key].as_str().unwrap_or_default()
}

fn device_json(d: &Device) -> Value {
    json!({"deviceId": uuid_text(&d.id), "key": b64::std_encode(&d.key)})
}

/// Runs one op. The answer has `state` only when it changed: store it before acting on anything else in the answer.
pub fn run(me: &Me, state: Option<&str>, now: u64, cmd: &Value, io: &mut dyn Io) -> Value {
    match Engine::open(me, state, now, io).and_then(|e| e.run(state, cmd)) {
        Ok(reply) => reply,
        Err(e) => json!({"ok": false, "error": e.as_str()}),
    }
}

/// Whether this device shows `account_draft1` to its own paired devices.
pub fn shows(state: Option<&str>) -> bool {
    state.and_then(|s| serde_json::from_str::<State>(s).ok()).is_some_and(|s| s.last.is_some() || !matches!(s.mode, Mode::Off | Mode::Removed | Mode::Reset))
}

impl<'a> Engine<'a> {
    fn open(me: &Me, state: Option<&str>, now: u64, io: &'a mut dyn Io) -> Result<Engine<'a>, Fault> {
        let peer = Peer { device_id: me.device_id.to_ascii_lowercase(), key: me.key.clone() };
        peer.parts()?;
        let platform = list::platform(&me.platform)?;
        // Kept as it is when it cannot be read: a new state in its place would lose the list.
        let mut st: State = match state.filter(|s| !s.is_empty()) {
            Some(s) => serde_json::from_str(s).ok().filter(|s: &State| (1..=STATE_VERSION).contains(&s.version)).ok_or(Fault::State)?,
            None => State { version: STATE_VERSION, ..State::default() },
        };
        let list = match st.list.as_str() {
            "" => None,
            blob => Some(b64::url_decode(blob).ok_or(Fault::State).and_then(|b| List::load(&b).map_err(|_| Fault::State))?),
        };
        if st.last.as_ref().is_some_and(|l| now.saturating_sub(l.at) >= KEEP_MS) {
            st.last = None;
        }
        Ok(Engine {
            me: peer,
            platform,
            name: entry_name(&me.name),
            now,
            st,
            list,
            io,
            send: vec![],
            news: vec![],
            reply: Map::new(),
            list_changed: false,
            settings_changed: vec![],
            own_changed: vec![],
            from: None,
            struck: vec![],
            own_member: Default::default(),
        })
    }

    fn run(mut self, before: Option<&str>, cmd: &Value) -> Result<Value, Fault> {
        let was = self.view();
        let had = self.lock(&was).map(|l| l.key.clone());
        let op = text(cmd, "op");
        if self.st.mode == Mode::Joining && self.now.saturating_sub(self.st.since) >= JOIN_MS {
            self.wipe(Mode::Off);
            self.news.push(json!({"what": "expired"}));
        }
        let mode = self.st.mode;
        // Adding, removing and recovery keys ask for the screen lock: the app says it just did.
        let locked = matches!(op, "approve" | "invite.paired" | "remove" | "recovery.new" | "recovery.show") || op == "restore" && cmd["accept"] == true;
        if locked && cmd["unlocked"] != true {
            return Err(Fault::NeedsUnlock);
        }
        match op {
            "status" => {}
            "start" => self.start(cmd)?,
            "recovery.check" => {
                RecoveryKey::read(text(cmd, "recoveryKey"))?;
            }
            "recovery.saved" => self.recovery_saved()?,
            "recovery.show" => {
                let key = self.st.recovery_key.clone().ok_or(Fault::Off)?;
                self.reply.insert("recoveryKey".into(), json!(key));
            }
            "recovery.new" => self.recovery_new(cmd)?,
            "join.start" => self.join_start(cmd)?,
            "join.cancel" => self.join_cancel()?,
            "paired" => self.paired(Peer::read(&cmd["device"])?)?,
            "join.paired" => self.join_paired(Peer::read(&cmd["device"])?)?,
            "approve" => self.approve(cmd)?,
            "decline" => self.decline(cmd)?,
            "invite.paired" => self.invite_paired(cmd)?,
            "invite.answer" => self.invite_answer(cmd)?,
            "vouched" => self.vouched(Peer::read(&cmd["device"])?)?,
            "remove" => {
                if let Some(ask) = self.remove(cmd)? {
                    return Ok(ask);
                }
            }
            "forget" => self.forget(text(cmd, "deviceId"))?,
            "leave" => self.leave()?,
            "restore" => self.restore(cmd)?,
            "connected" => self.connected(Peer::read(&cmd["device"])?)?,
            "receive" => self.receive(cmd)?,
            "settings.put" => self.settings_put(cmd)?,
            "settings.check" => self.settings_check(cmd)?,
            "signer" => self.signer(cmd)?,
            "pair.secret" => self.pair_secret(cmd)?,
            "own.put" => self.own_put(cmd)?,
            "data" => self.data()?,
            "box.read" => self.box_read(cmd)?,
            "box.write" => self.box_write()?,
            "box.wrote" => self.box_wrote(cmd)?,
            "box.call" => self.box_call(cmd)?,
            "box.none" => {
                self.on()?;
                let lost = self.st.server.is_some();
                self.reply.insert("lost".into(), json!(lost));
                if lost {
                    self.news.push(json!({"what": "box_lost", "why": "no_box"}));
                }
            }
            "box.deleted" => self.box_deleted(cmd)?,
            "box.gone" => {
                self.on()?;
                (self.st.server, self.st.writing) = (None, None);
            }
            "request.make" => self.request_make(cmd)?,
            "request.read" => self.request_read(cmd)?,
            "export" => self.export()?,
            _ => return Err(Fault::Invalid),
        }
        self.settle(mode, &was, had)?;
        let view = self.view();
        self.reply.insert("ok".into(), json!(true));
        let status = self.status(&view);
        if op == "box.read" {
            self.reply.insert("write".into(), status["write"].clone());
        }
        self.reply.insert("status".into(), status);
        self.reply.insert("trust".into(), self.trust(&view));
        self.reply.insert("send".into(), Value::Array(std::mem::take(&mut self.send)));
        self.reply.insert("news".into(), Value::Array(std::mem::take(&mut self.news)));
        self.st.list = self.list.as_ref().map(|l| b64::url_encode(&l.encode())).unwrap_or_default();
        let state = serde_json::to_string(&self.st).map_err(|_| Fault::State)?;
        if before != Some(state.as_str()) {
            self.reply.insert("state".into(), json!(state));
        }
        Ok(Value::Object(self.reply))
    }

    // MARK: what everything uses

    /// The list as this device goes by it: one device for each ID.
    fn view(&self) -> View {
        self.sorted().0
    }

    /// The list, and the memberships that only claim an ID. An ID belongs to the key this device knows it with; where it knows
    /// none, to the first device of the list, then to the only one there is. Where two are left, to neither.
    fn sorted(&self) -> (View, Vec<Member>) {
        let Some(list) = self.list.as_ref().filter(|_| self.st.mode == Mode::On) else { return Default::default() };
        let mut view = list.view();
        let (me, root) = (self.mine(), list.root().fields.device().map(Device::member));
        let mut holders: BTreeMap<[u8; 16], Option<Id>> = BTreeMap::new();
        for m in &view.members {
            let all: Vec<&Member> = view.members.iter().filter(|o| o.device.id == m.device.id).collect();
            holders.entry(m.device.id).or_insert_with(|| self.holder(&all, me, root));
        }
        let mut doubles: Vec<Member> = vec![];
        let mut only = |list: &mut Vec<Member>, holds: &dyn Fn(&Member) -> bool| {
            let (stay, other) = std::mem::take(list).into_iter().partition(|m| holds(m));
            *list = stay;
            doubles.extend::<Vec<Member>>(other);
        };
        only(&mut view.members, &|m| holders.get(&m.device.id) == Some(&Some(m.id)));
        let waiting = view.waiting.clone();
        only(&mut view.waiting, &|m| {
            let all: Vec<&Member> = waiting.iter().filter(|o| o.device.id == m.device.id).collect();
            !holders.contains_key(&m.device.id) && self.holder(&all, me, root) == Some(m.id)
        });
        for m in view.members.iter_mut().chain(&mut view.waiting).chain(&mut doubles) {
            self.known(m, &self.st.own);
        }
        (view, doubles)
    }

    fn holder(&self, all: &[&Member], me: Option<Id>, root: Option<Id>) -> Option<Id> {
        let has = |id: Option<Id>| id.filter(|id| all.iter().any(|m| m.id == *id));
        let first = all.first()?;
        if has(me).is_some() {
            return me;
        }
        let only = |all: Vec<&&Member>| if all.len() == 1 { Some(all[0].id) } else { None };
        let Some(seat) = self.st.seats.get(&uuid_text(&first.device.id)) else { return has(root).or_else(|| only(all.iter().collect())) };
        let held = has(id_read(&seat.member));
        if seat.sure {
            return held.or_else(|| only(all.iter().filter(|m| b64::std_encode(&m.device.key) == seat.key).collect()));
        }
        has(root).or(held).or_else(|| only(all.iter().collect()))
    }

    /// What is shown of a device: the name it signed itself, else what this device first saw. An `add` is somebody else's word.
    fn known(&self, m: &mut Member, own: &Owns) {
        if let Some(seat) = self.st.seats.get(&uuid_text(&m.device.id)).filter(|s| s.member == id_text(&m.id) && !s.via.is_empty()) {
            m.device.name = seat.name.clone();
            m.at = seat.at;
            m.by = seat.by.as_deref().and_then(id_read);
            m.via = match seat.via.as_str() {
                "start" => Via::Start,
                "tailscale" => Via::Tailscale,
                "recovery" => Via::Recovery,
                _ => Via::Account,
            };
        }
        if let Some(name) = own_name(own, &m.id) {
            m.device.name = name;
        }
    }

    /// A person compared this device's code: the ID is its.
    fn seat(&mut self, peer: &Peer) {
        let seat = self.st.seats.entry(peer.device_id.clone()).or_default();
        if seat.key != peer.key {
            *seat = Seat { key: peer.key.clone(), ..Seat::default() };
        }
        seat.sure = true;
    }

    /// A listed device is on a connection, which proves its key. `me`: which of its memberships it says is its own.
    fn met(&mut self, peer: &Peer, me: Option<Id>) {
        let view = self.view();
        let Some(m) = self.listed(&view, peer) else { return };
        self.learn(&view);
        let real = me.filter(|me| self.list.as_ref().is_some_and(|l| l.view().member(me).is_some_and(|r| r.device.is(&m.device.id, &m.device.key))));
        let Some(seat) = self.st.seats.get_mut(&peer.device_id).filter(|s| s.key == peer.key) else { return };
        seat.sure = true;
        if let Some(real) = real.map(|r| id_text(&r)).filter(|r| *r != seat.member) {
            *seat = Seat { key: peer.key.clone(), member: real, sure: true, ..Seat::default() };
        }
    }

    /// Every ID on the list is somebody's, as far as this device can tell.
    fn settled(&self) -> bool {
        let (view, doubles) = self.sorted();
        doubles.iter().all(|d| view.members.iter().chain(&view.waiting).any(|m| m.device.id == d.device.id) || self.stranger(&Peer::of(&d.device)))
    }

    /// Somebody else holds this ID here.
    fn stranger(&self, peer: &Peer) -> bool {
        self.st.seats.get(&peer.device_id).is_some_and(|s| s.sure && s.key != peer.key)
    }

    /// This device's membership, once it has made its keys.
    fn mine(&self) -> Option<Id> {
        // Worked out once for each seed: it takes three key pairs, and every step asks.
        let mut own = self.own_member.borrow_mut();
        if own.as_ref().is_none_or(|(seed, _)| *seed != self.st.seed) {
            *own = Some((self.st.seed.clone(), self.my_device(&self.keys().ok()?).ok()?.member()));
        }
        own.as_ref().map(|(_, id)| *id)
    }

    /// This device's own place on the list.
    fn on(&self) -> Result<Member, Fault> {
        if self.st.mode != Mode::On {
            return Err(Fault::Off);
        }
        self.mine().and_then(|me| self.view().member(&me).cloned()).ok_or(Fault::NotListed)
    }

    fn listed(&self, view: &View, peer: &Peer) -> Option<Member> {
        let (id, key) = peer.parts().ok()?;
        view.device(&id, &key).cloned()
    }

    fn list(&mut self) -> Result<&mut List, Fault> {
        self.list.as_mut().ok_or(Fault::Off)
    }

    fn keys(&self) -> Result<Keys, Fault> {
        Ok(Keys::device(&array32(&self.st.seed).map_err(|_| Fault::State)?))
    }

    /// Makes this device's seed, once for each time it starts or joins.
    fn seed(&mut self) -> Result<Keys, Fault> {
        let mut seed = [0u8; 32];
        self.io.random(&mut seed);
        self.st.seed = b64::url_encode(&seed);
        self.keys()
    }

    fn my_device(&self, keys: &Keys) -> Result<Device, Fault> {
        let (id, key) = self.me.parts()?;
        Ok(Device { id, key, seal: keys.seal, write: keys.write_public(), platform: self.platform, name: self.name.clone() })
    }

    fn new_box_key(&mut self) -> [u8; 32] {
        let mut key = [0u8; 32];
        self.io.random(&mut key);
        self.hold(key);
        key
    }

    fn hold(&mut self, key: [u8; 32]) {
        let key = b64::url_encode(&key);
        self.st.keys.retain(|k| *k != key);
        self.st.keys.insert(0, key);
        self.st.keys.truncate(4);
    }

    fn held(&self) -> Vec<[u8; 32]> {
        self.st.keys.iter().filter_map(|k| array32(k).ok()).collect()
    }

    /// The note of the box key in force. It was checked when it came or made here.
    fn lock(&self, view: &View) -> Option<&Lock> {
        self.st.lock.as_ref().filter(|_| self.st.lock_out == id_text(&view.out)).filter(|l| id_read(&l.by).is_some_and(|by| view.member(&by).is_some()))
    }

    /// Takes a note that holds if it goes before the one here.
    fn adopt(&mut self, theirs: &Value, view: &View) {
        let Ok(theirs) = serde_json::from_value::<Lock>(theirs.clone()) else { return };
        if self.lock(view).is_none_or(|ours| theirs.over(ours)) && theirs.holds(view) {
            (self.st.lock, self.st.lock_out) = (Some(theirs), id_text(&view.out));
        }
    }

    /// The box key in force, if it has arrived.
    fn box_key(&self, view: &View) -> Option<[u8; 32]> {
        let key = self.lock(view)?.key_id()?;
        self.held().into_iter().find(|k| key_id(k) == key)
    }

    /// Signs an entry as this device.
    fn entry(&mut self, fields: Fields) -> Result<(), Fault> {
        self.on()?;
        let (now, io) = (self.now, &mut *self.io);
        let list = self.list.as_mut().ok_or(Fault::Off)?;
        let root = list.root().id;
        list.put(Entry::new(&root, now, fields, |d| io.sign(d)));
        self.list_changed = true;
        Ok(())
    }

    fn message(&mut self, to: &str, kind: &str, body: Value) {
        let plaintext = body.to_string();
        debug_assert!(plaintext.len() <= MAX_MESSAGE, "{kind}: {}", plaintext.len());
        self.send.push(json!({"to": to, "kind": kind, "plaintext": plaintext}));
    }

    fn list_message(&self, view: &View) -> Value {
        let list = self.list.as_ref().expect("on");
        json!({
            "version": 1,
            "list": id_text(&list.first),
            "state": id_text(&list.digest()),
            "me": self.mine().map(|m| id_text(&m)),
            "lock": self.lock(view),
            "key": self.box_key(view).map(|k| id_text(&key_id(&k))),
            "data": data::digest(&self.st.settings, &self.st.own),
        })
    }

    fn send_list(&mut self, to: &str, answer: bool) {
        let mut body = self.list_message(&self.view());
        if answer {
            body["answer"] = json!(true);
        }
        let blob = self.list.as_ref().expect("on").encode();
        self.send_pieces(to, body, &blob);
    }

    fn send_pieces(&mut self, to: &str, mut body: Value, blob: &[u8]) {
        let of = blob.len().div_ceil(PIECE);
        for (n, piece) in blob.chunks(PIECE).enumerate() {
            if of > 1 {
                body["part"] = json!([n, of]);
            }
            body["entries"] = json!(b64::url_encode(piece));
            self.message(to, "account.list", body.clone());
        }
    }

    /// Who is off, for one that is: it cannot hear it any other way.
    fn send_notice(&mut self, to: &str) {
        let now = self.now;
        self.st.dropped.iter_mut().filter(|d| d.peer.device_id == to).for_each(|d| d.told = now);
        let Some(d) = self.st.dropped.iter().rev().find(|d| d.peer.device_id == to).cloned() else { return };
        let list = self.list.as_ref().expect("on");
        let body = json!({"version": 1, "list": id_text(&list.first), "state": id_text(&list.digest()), "answer": true});
        let cause = d.cause.as_deref().and_then(id_read);
        // Started again since: the new root says it. Else what took it off, if that is still there to show.
        let off = list.view().removed;
        let shows = d.root != id_text(&list.root().id) || cause.is_some_and(|c| off.iter().any(|(m, _)| *m == c));
        let blob = list.notice(if shows { Some(cause.as_ref().unwrap_or(&[0; 32])) } else { None });
        self.send_pieces(to, body, &blob);
    }

    fn send_key(&mut self, to: &str) {
        if let Some(key) = self.box_key(&self.view()) {
            self.message(to, "account.key", json!({"version": 1, "key": b64::url_encode(&key)}));
        }
    }

    /// Settings and own data, in as many messages as they need. `None`: all of them.
    fn send_data(&mut self, to: &str, only: Option<(&[String], &[String])>) {
        let head = self.list_message(&self.view());
        let mut parts: Vec<(Map<String, Value>, Map<String, Value>)> = vec![Default::default()];
        let mut size = 0;
        let settings = self.st.settings.iter().filter(|(k, _)| only.is_none_or(|(s, _)| s.contains(k))).map(|(k, v)| (true, k.clone(), v.clone()));
        let own = self.st.own.iter().filter(|(k, _)| only.is_none_or(|(_, o)| o.contains(k))).map(|(k, v)| (false, k.clone(), json!(v)));
        for (setting, key, value) in settings.chain(own) {
            let more = key.len() + value.to_string().len() + 8;
            if size > 0 && size + more > PART {
                parts.push(Default::default());
                size = 0;
            }
            size += more;
            let (settings, own) = parts.last_mut().expect("one");
            if setting { settings.insert(key, value) } else { own.insert(key, value) };
        }
        let last = parts.len();
        for (n, (settings, own)) in parts.into_iter().enumerate().filter(|(_, (s, o))| !s.is_empty() || !o.is_empty()) {
            let mut body = head.clone();
            if only.is_none() && n + 1 == last && !self.st.pending {
                body["all"] = json!(true);
            }
            body["settings"] = Value::Object(settings);
            body["own"] = Value::Object(own);
            self.message(to, "account.list", body);
        }
    }

    /// Everything a device that is on the list now needs.
    fn hand_over(&mut self, to: &str) {
        self.send_list(to, true);
        self.send_key(to);
        self.message(to, "account.joined", json!({"version": 1, "scope": "all"}));
        self.send_data(to, None);
    }

    // MARK: starting and recovery keys

    fn free(&self) -> Result<(), Fault> {
        if matches!(self.st.mode, Mode::On | Mode::Waiting) { Err(Fault::Invalid) } else { Ok(()) }
    }

    /// An empty state, with what the host has still to drop. Coming off the list keeps what was here for a while.
    fn wipe(&mut self, mode: Mode) {
        let was = std::mem::take(&mut self.st);
        let list = self.list.take().map(|l| b64::url_encode(&l.encode()));
        let last = match (mode, list) {
            (Mode::Removed | Mode::Reset, Some(list)) => Some(Last { at: self.now, seed: was.seed, list, keys: was.keys, tailscale: was.tailscale, settings: was.settings, own: was.own }),
            _ => None,
        };
        // Whose an ID is stays true whatever list this device is on. A device that joins learns it afresh.
        let seats = if matches!(mode, Mode::Off | Mode::Joining) { BTreeMap::new() } else { was.seats };
        self.st = State { version: STATE_VERSION, mode, dropped: was.dropped, repaired: was.repaired, last, seats, ..State::default() };
    }

    fn via(&mut self, cmd: &Value) -> Result<(), Fault> {
        match text(cmd, "via") {
            "account" => self.st.account = true,
            "tailscale" => self.st.tailscale = true,
            _ => return Err(Fault::Invalid),
        }
        Ok(())
    }

    fn start(&mut self, cmd: &Value) -> Result<(), Fault> {
        self.free()?;
        self.wipe(Mode::On);
        self.via(cmd)?;
        let new = self.st.account.then(|| RecoveryKey::new(self.io));
        self.first_root(new)
    }

    /// A new list with this device alone on it.
    fn first_root(&mut self, new: Option<RecoveryKey>) -> Result<(), Fault> {
        let keys = self.seed()?;
        let device = self.my_device(&keys)?;
        let mut random = [0u8; 16];
        self.io.random(&mut random);
        let fields = Fields::Start { device, recovery: new.as_ref().map(|k| recovery::public(&k.keys())), random };
        let io = &mut *self.io;
        let mut root = Entry::new(&[0; 32], self.now, fields, |d| io.sign(d));
        if let Some(new) = new {
            root = root.cosigned(|d| new.keys().sign.sign(d).as_ref().to_vec());
            self.show_key(&new);
        }
        self.list = Some(List::start(root));
        Ok(())
    }

    fn show_key(&mut self, new: &RecoveryKey) {
        self.st.account = true;
        self.st.recovery_unsaved = true;
        self.st.recovery_key = Some(new.text());
        self.reply.insert("recoveryKey".into(), json!(new.text()));
    }

    /// Now the others are asked to a list started again: before this it could still come to nothing.
    fn recovery_saved(&mut self) -> Result<(), Fault> {
        let first = std::mem::take(&mut self.st.recovery_unsaved);
        self.st.recovery_key = None;
        let again: Vec<Peer> = self.st.invited.values().filter(|i| first && i.again).map(|i| i.peer.clone()).collect();
        again.iter().for_each(|p| self.send_invite(p));
        Ok(())
    }

    /// With the key there is now, the list goes on under a new one and nobody is asked. Without it nobody can tell this
    /// device from a stolen one, so it starts a list of its own and every other device asks its person.
    fn recovery_new(&mut self, cmd: &Value) -> Result<(), Fault> {
        self.on()?;
        let view = self.view();
        if let Some(old) = cmd["oldKey"].as_str() {
            let old = RecoveryKey::read(old)?.keys();
            if view.recovery.is_none_or(|r| r.sign != old.sign_public()) {
                return Err(Fault::WrongKey);
            }
            let device = self.my_device(&self.keys()?)?;
            let list = self.list.take().ok_or(Fault::Off)?;
            let keep = view.members.iter().map(|m| (m.device.clone(), false)).chain(view.waiting.iter().map(|m| (m.device.clone(), true))).collect();
            self.reset(list, &old, device, keep)?;
            self.list_changed = true;
            return Ok(());
        }
        let me = self.on()?.id;
        // From the second time on, the box is still that of the list before all of them.
        let first = id_text(&self.list()?.first);
        let earlier = self.st.earlier.take().or_else(|| self.st.account.then(|| Earlier { list: first, seed: self.st.seed.clone(), keys: self.st.keys.clone() }));
        let (settings, own, tailscale) = (std::mem::take(&mut self.st.settings), self.st.own.get(&id_text(&me)).cloned(), self.st.tailscale);
        self.wipe(Mode::On);
        (self.st.tailscale, self.st.earlier) = (tailscale, earlier);
        let new = RecoveryKey::new(self.io);
        self.first_root(Some(new))?;
        self.st.settings = settings;
        self.own_again(own)?;
        let mut asked = vec![];
        for m in view.members.iter().filter(|m| m.id != me) {
            let peer = Peer::of(&m.device);
            asked.push(peer.device_id.clone());
            self.invite(peer, "account", &m.device.name, true);
        }
        self.reply.insert("asked".into(), json!(asked));
        Ok(())
    }

    /// Starts `list` again with its recovery key: this device and `keep` (true: still to be checked), a new recovery key,
    /// and nothing else of what was on it. Every device of the old list takes it for that key alone.
    fn reset(&mut self, mut list: List, old: &Keys, device: Device, keep: Vec<(Device, bool)>) -> Result<(), Fault> {
        let new = RecoveryKey::new(self.io);
        let mut random = [0u8; 16];
        self.io.random(&mut random);
        let me = device.member();
        let fields = Fields::Reset { before: list.root().id, device, recovery: recovery::public(&new.keys()), random };
        let root = Entry::new(&[0; 32], self.now, fields, |d| old.sign.sign(d).as_ref().to_vec()).cosigned(|d| new.keys().sign.sign(d).as_ref().to_vec());
        let id = root.id;
        list.restart(root);
        for (device, check) in keep.into_iter().filter(|(d, _)| d.member() != me) {
            let io = &mut *self.io;
            list.put(Entry::new(&id, self.now, Fields::Add { by: Some(me), device, check }, |d| io.sign(d)));
        }
        self.list = Some(list);
        // The service takes a new recovery key only from the one before it.
        self.st.writer = Some(b64::url_encode(&old.write_seed));
        self.show_key(&new);
        Ok(())
    }

    /// This device's own data under its new membership.
    fn own_again(&mut self, own: Option<Own>) -> Result<(), Fault> {
        let Some(json) = own.and_then(|o| serde_json::from_str::<Value>(&o.json).ok()) else { return Ok(()) };
        self.own_put(&json!({"data": json}))
    }

    // MARK: joining, on the new device

    fn join_start(&mut self, cmd: &Value) -> Result<(), Fault> {
        self.free()?;
        self.wipe(Mode::Joining);
        self.st.since = self.now;
        self.via(cmd)?;
        self.seed()?;
        Ok(())
    }

    fn join_cancel(&mut self) -> Result<(), Fault> {
        if !matches!(self.st.mode, Mode::Joining | Mode::Waiting) {
            return Err(Fault::Off);
        }
        self.wipe(Mode::Off);
        Ok(())
    }

    /// A person just compared the code with a device: an earlier removal is not applied to it any more. The next one is.
    fn paired(&mut self, peer: Peer) -> Result<(), Fault> {
        self.seat(&peer);
        let (id, key) = peer.parts()?;
        let off = self.view().removed.into_iter().filter(|(_, d)| d.is(&id, &key)).map(|(m, _)| id_text(&m));
        let mut again: Vec<String> = self.st.dropped.iter().filter(|d| d.peer == peer).map(|d| d.removal.clone()).chain(off).collect();
        self.st.dropped.retain(|d| d.peer != peer);
        self.st.repaired.append(&mut again);
        self.st.repaired.sort_unstable();
        self.st.repaired.dedup();
        let many = self.st.repaired.len().saturating_sub(MAX_DROPPED);
        self.st.repaired.drain(..many);
        Ok(())
    }

    /// A person just compared the code with this device: from now on it is the only one listened to.
    fn join_paired(&mut self, peer: Peer) -> Result<(), Fault> {
        if self.st.mode != Mode::Joining {
            return Err(Fault::Off);
        }
        self.ask(peer)
    }

    fn ask(&mut self, peer: Peer) -> Result<(), Fault> {
        let keys = self.keys()?;
        let via = if self.st.account { "account" } else { "tailscale" };
        self.message(
            &peer.device_id,
            "account.join",
            json!({"version": 1, "via": via, "platform": self.platform.as_str(), "seal": b64::url_encode(&keys.seal), "write": b64::url_encode(&keys.write_public())}),
        );
        self.seat(&peer);
        self.st.expect = Some(peer);
        Ok(())
    }

    fn invite_answer(&mut self, cmd: &Value) -> Result<(), Fault> {
        let peer = Peer::read(&cmd["device"])?;
        let invited = self.st.invited.remove(&peer.device_id).filter(|i| i.peer == peer).ok_or(Fault::UnknownDevice)?;
        if cmd["yes"] != true {
            if let Some(list) = invited.list.filter(|_| invited.again) {
                self.st.refused.insert(peer.device_id.clone(), (list, self.now));
            }
            // So that it does not ask again every time the two meet.
            self.message(&peer.device_id, "account.joined", json!({"version": 1, "scope": "none"}));
            return Ok(());
        }
        // On a list already: a listed device started again and asks whether this one comes along.
        if !(self.st.mode == Mode::On && self.listed(&self.view(), &peer).is_some()) {
            self.free()?;
        }
        self.wipe(Mode::Joining);
        self.st.since = self.now;
        self.via(&json!({"via": invited.via}))?;
        self.seed()?;
        self.ask(peer)
    }

    // MARK: approving, on a listed device

    fn approve(&mut self, cmd: &Value) -> Result<(), Fault> {
        let peer = Peer::read(&cmd["device"])?;
        if cmd["restricted"] != false {
            return Err(Fault::Restricted);
        }
        if let Some(p) = cmd["platform"].as_str() {
            list::platform(p)?;
        }
        if cmd["scope"] == "all" {
            self.on()?;
        }
        let mut join = self.st.joins.get(&peer.device_id).filter(|j| j.peer == peer).cloned().ok_or(Fault::UnknownDevice)?;
        join.name = Some(entry_name(text(cmd, "name")));
        match text(cmd, "scope") {
            "device" => {
                // Nothing is signed, and nobody else hears of it.
                self.message(&peer.device_id, "account.joined", json!({"version": 1, "scope": "device"}));
                self.st.joins.insert(peer.device_id.clone(), join);
                Ok(())
            }
            "all" => self.add(join, cmd["vouched"] == true),
            _ => Err(Fault::Invalid),
        }
    }

    /// Not me: the device that asked is told, and may ask again only after a new code.
    fn decline(&mut self, cmd: &Value) -> Result<(), Fault> {
        let peer = Peer::read(&cmd["device"])?;
        self.st.joins.remove(&peer.device_id).filter(|j| j.peer == peer).ok_or(Fault::UnknownDevice)?;
        self.message(&peer.device_id, "account.joined", json!({"version": 1, "scope": "none"}));
        Ok(())
    }

    fn add(&mut self, join: Join, vouched: bool) -> Result<(), Fault> {
        let me = self.on()?.id;
        let (id, key) = join.peer.parts()?;
        let platform = list::platform(&join.platform)?;
        let device = Device { id, key, seal: array32(&join.seal)?, write: array32(&join.write)?, platform, name: join.name.clone().unwrap_or_else(|| entry_name("")) };
        let member = device.member();
        let view = self.list()?.view();
        if view.removed.iter().any(|(m, _)| *m == member) {
            // A device that joins again makes new keys. These are off for good.
            return Err(Fault::Invalid);
        }
        let there: Vec<Member> = view.members.iter().chain(&view.waiting).filter(|m| m.device.id == id).cloned().collect();
        // One ID, one key. The old one is not taken off without a word, unless this device knows the new one as its owner.
        if there.iter().any(|m| m.device.key != key) && self.st.seats.get(&join.peer.device_id).is_none_or(|s| !s.sure || s.key != join.peer.key) {
            return Err(Fault::RemoveFirst);
        }
        let there: Vec<(Id, bool)> = there.iter().map(|m| (m.id, m.device.key == key)).collect();
        self.seat(&join.peer);
        if !there.iter().any(|(m, _)| *m == member) {
            // The same device came back with new keys: the old one goes first, and what it brought stays.
            for (old, same) in there {
                self.take_off(old, |_| same)?;
            }
            self.list()?.room(Some(&me))?;
            // Without a recovery key there is no account, whatever the new device says, so nobody skips the check that way.
            let check = join.via != "account" || view.recovery.is_none();
            self.entry(Fields::Add { by: Some(me), device, check })?;
        }
        // Its keys came over the connection whose code was compared.
        if let Some(seat) = self.st.seats.get_mut(&join.peer.device_id).filter(|s| s.member != id_text(&member)) {
            *seat = Seat { key: seat.key.clone(), member: id_text(&member), sure: true, ..Seat::default() };
        }
        self.st.forgotten.retain(|t| *t != id_text(&member));
        self.st.joins.remove(&join.peer.device_id);
        self.st.invited.remove(&join.peer.device_id);
        if vouched {
            self.check(member)?;
        }
        self.introduce(&join.peer.device_id, &member);
        Ok(())
    }

    fn check(&mut self, member: Id) -> Result<(), Fault> {
        let by = self.on()?.id;
        if self.platform.computer() && self.view().waiting.iter().any(|m| m.id == member) {
            self.entry(Fields::Check { by, member })?;
        }
        Ok(())
    }

    /// Tells a new device where it stands. While it waits it learns which computers may check it, and nothing else.
    fn introduce(&mut self, to: &str, member: &Id) {
        let view = self.view();
        let waiting = view.member(member).is_none();
        self.reply.insert("waiting".into(), json!(waiting));
        if !waiting {
            return self.hand_over(to);
        }
        let helpers: Vec<Value> = view.members.iter().filter(|m| m.device.platform.computer()).map(|m| device_json(&m.device)).collect();
        self.message(to, "account.joined", json!({"version": 1, "scope": "all", "waiting": true, "helpers": helpers}));
    }

    /// The Tailscale on this computer named the device on this connection as the same person.
    fn vouched(&mut self, peer: Peer) -> Result<(), Fault> {
        self.on()?;
        if !self.platform.computer() {
            return Err(Fault::Invalid);
        }
        let view = self.view();
        let (id, key) = peer.parts()?;
        let member = view.waiting.iter().find(|m| m.device.is(&id, &key)).or(view.device(&id, &key)).map(|m| m.id).ok_or(Fault::UnknownDevice)?;
        self.check(member)?;
        self.introduce(&peer.device_id, &member);
        Ok(())
    }

    fn invite_paired(&mut self, cmd: &Value) -> Result<(), Fault> {
        self.on()?;
        let peer = Peer::read(&cmd["device"])?;
        if cmd["restricted"] != false {
            return Err(Fault::Restricted);
        }
        // Often not known yet; its own request names it.
        if let Some(p) = cmd["platform"].as_str() {
            list::platform(p)?;
        }
        if self.listed(&self.view(), &peer).is_some() {
            return Err(Fault::Invalid);
        }
        let via = if self.st.account { "account" } else { "tailscale" };
        self.invite(peer, via, text(cmd, "name"), false);
        Ok(())
    }

    /// `again`: for a device of the list this one has just left behind.
    fn invite(&mut self, peer: Peer, via: &str, name: &str, again: bool) {
        // Its name, as the person saw it when choosing it.
        self.st.joins.insert(peer.device_id.clone(), Join { peer: peer.clone(), platform: String::new(), seal: String::new(), write: String::new(), via: via.into(), name: Some(entry_name(name)) });
        self.st.invited.insert(peer.device_id.clone(), Invited { peer: peer.clone(), via: via.into(), again, list: None });
        self.send_invite(&peer);
    }

    fn send_invite(&mut self, peer: &Peer) {
        let Some(i) = self.st.invited.get(&peer.device_id).filter(|i| !(i.again && self.st.recovery_unsaved)) else { return };
        let mut body = json!({"version": 1, "via": i.via});
        if let Some(list) = self.list.as_ref().filter(|_| i.again) {
            body["again"] = json!(true);
            body["list"] = json!(id_text(&list.first));
        }
        self.message(&peer.device_id, "account.invite", body);
    }

    // MARK: removing

    /// Signs a removal. `stays`: whether a device it brought stays.
    fn take_off(&mut self, member: Id, stays: impl Fn(&Id) -> bool) -> Result<(), Fault> {
        let by = self.on()?.id;
        let mut keep: Vec<Id> = self.list()?.signed_by(&member).into_iter().filter(|(_, to)| stays(to)).map(|(entry, _)| entry).collect();
        keep.truncate(MAX_KEEP);
        self.entry(Fields::Remove { by, member, keep })
    }

    /// The settings of devices that are gone, as last held here, now signed by this device.
    fn sign_again(&mut self, view: &View) -> Result<(), Fault> {
        let me = self.on()?;
        let theirs: Vec<(String, Record)> = self
            .st
            .settings
            .iter()
            .filter_map(|(k, v)| data::record(v).map(|r| (k.clone(), r)))
            .filter(|(_, r)| r.by().is_none_or(|by| view.member(&by).is_none()))
            .collect();
        let first = self.list()?.first;
        for (key, r) in theirs {
            let io = &mut *self.io;
            let new = Record::sign(&first, &me.id, &key, r.value, r.changed_at, r.version + 1, |d| io.sign(d));
            self.st.settings.insert(key.clone(), json!(new));
            self.settings_changed.push(key);
        }
        Ok(())
    }

    /// Takes a device off, and with it what it brought, unless `keep` names it. When it brought any and `keep` is not
    /// there, nothing is done and the answer lists them for the person.
    fn remove(&mut self, cmd: &Value) -> Result<Option<Value>, Fault> {
        let me = self.on()?.id;
        let view = self.list()?.view();
        let all = || view.members.iter().chain(&view.waiting);
        // One membership, for a second claim to an ID; or everything under an ID.
        let there: Vec<Id> = if cmd["entry"].is_string() {
            let entry = id_read(text(cmd, "entry")).ok_or(Fault::Invalid)?;
            all().filter(|m| m.id == entry).map(|m| m.id).collect()
        } else {
            let id = uuid_bytes(text(cmd, "deviceId")).ok_or(Fault::Invalid)?;
            if id == self.me.parts()?.0 {
                return Err(Fault::Invalid);
            }
            all().filter(|m| m.device.id == id).map(|m| m.id).collect()
        };
        if there.contains(&me) {
            return Err(Fault::Invalid);
        }
        let ids: Option<Vec<[u8; 16]>> = match &cmd["keep"] {
            Value::Null => None,
            keep => Some(keep.as_array().ok_or(Fault::Invalid)?.iter().map(|k| k.as_str().and_then(uuid_bytes).ok_or(Fault::Invalid)).collect::<Result<_, _>>()?),
        };
        if there.is_empty() {
            return Err(Fault::UnknownDevice);
        }
        let list = self.list()?.clone();
        // Who falls, less those this device itself stands on.
        let mut path: Vec<Id> = vec![];
        let (mut falls, mut needed): (Vec<Member>, Vec<Member>) = (vec![], vec![]);
        for member in &there {
            let all = list.falls_with(member, vec![]);
            // Of what it signed, the one device that leads to this one.
            let signed = list.signed_by(member);
            let of = |to: &Id| signed.iter().filter(|(_, t)| t == to).map(|(e, _)| *e).collect::<Vec<Id>>();
            let own = all.iter().any(|m| m.id == me).then(|| signed.iter().map(|(_, to)| *to).find(|to| !list.falls_with(member, of(to)).iter().any(|m| m.id == me))).flatten();
            let rest = own.map(|own| list.falls_with(member, of(&own))).unwrap_or_else(|| all.clone());
            needed.extend(all.into_iter().filter(|m| m.id != me && !rest.contains(m)));
            falls.extend(rest);
            path.extend(own);
        }
        falls.retain(|m| m.id != me && !there.contains(&m.id));
        // What the person knows of: a device that only took another one's ID goes without a question.
        let (known, _) = self.sorted();
        needed.retain(|m| known.member(&m.id).is_some());
        let Some(ids) = ids.or_else(|| (!falls.iter().any(|m| known.member(&m.id).is_some())).then(Vec::new)) else {
            let show = |m: &Member, needed: bool| {
                let m = known.member(&m.id).unwrap_or(m);
                let mut v = json!({"deviceId": uuid_text(&m.device.id), "name": m.device.name, "platform": m.device.platform.as_str(), "addedAt": m.at});
                if needed {
                    v["needed"] = json!(true);
                }
                v
            };
            let devices: Vec<Value> = falls.iter().filter(|m| known.member(&m.id).is_some()).map(|m| show(m, false)).chain(needed.iter().map(|m| show(m, true))).collect();
            return Ok(Some(json!({"ok": false, "error": "brought", "devices": devices})));
        };
        let named = |m: &Member| ids.contains(&m.device.id) && known.members.iter().chain(&known.waiting).any(|k| k.id == m.id);
        let stays: Vec<Member> = falls.iter().filter(|m| named(m)).cloned().collect();
        path.extend(stays.iter().map(|m| m.id));
        let gone: Vec<Peer> = all().filter(|m| there.contains(&m.id)).map(|m| Peer::of(&m.device)).collect();
        let mut off = there;
        off.extend(falls.iter().filter(|m| !named(m)).map(|m| m.id));
        for member in off {
            let now = self.list()?.view();
            if now.members.iter().chain(&now.waiting).any(|m| m.id == member) {
                self.take_off(member, |to| path.contains(to))?;
            }
        }
        // What stays but was brought by something that does not: this device brings it now.
        for m in stays {
            let now = self.list()?.view();
            let check = view.member(&m.id).is_none();
            if now.member(&m.id).is_none() && !(check && now.waiting.iter().any(|n| n.id == m.id)) {
                self.entry(Fields::Add { by: Some(me), device: m.device, check })?;
            }
        }
        self.st.joins.retain(|_, j| !gone.contains(&j.peer));
        Ok(None)
    }

    fn forget(&mut self, device_id: &str) -> Result<(), Fault> {
        let id = uuid_bytes(device_id).ok_or(Fault::Invalid)?;
        for m in self.view().members.iter().filter(|m| m.device.id == id) {
            let t = id_text(&m.id);
            if !self.st.forgotten.contains(&t) {
                self.st.forgotten.push(t);
            }
        }
        self.st.joins.remove(&device_id.to_ascii_lowercase());
        Ok(())
    }

    fn leave(&mut self) -> Result<(), Fault> {
        if self.on().is_ok() {
            // What it added stays. Whoever is left makes a box key this device never sees.
            let others = self.others();
            if let Some(me) = self.mine().filter(|_| !others.is_empty()) {
                self.take_off(me, |_| true)?;
                for to in others {
                    self.send_list(&to, true);
                }
            }
        }
        self.list_changed = false;
        self.wipe(Mode::Off);
        Ok(())
    }

    /// The other listed devices' IDs, less the one a message came from.
    fn others(&self) -> Vec<String> {
        let me = self.mine();
        self.view().members.iter().filter(|m| Some(m.id) != me && Some(Peer::of(&m.device)) != self.from).map(|m| uuid_text(&m.device.id)).collect()
    }

    // MARK: restoring with the recovery key

    fn restore(&mut self, cmd: &Value) -> Result<(), Fault> {
        let old = RecoveryKey::read(text(cmd, "recoveryKey"))?.keys();
        let accept = cmd["accept"] == true;
        // Who comes along to a clean list, this device apart. A device that was taken off can be one of them.
        // By membership: a stolen device can put its own key under another one's ID.
        let keep: Vec<Id> = cmd["keep"].as_array().into_iter().flatten().map(|k| k.as_str().and_then(id_read).ok_or(Fault::Invalid)).collect::<Result<_, _>>()?;
        let clean = cmd["clean"] == true || cmd["keep"].is_array();
        let contents = match cmd["box"].as_str() {
            Some(b) => Some(locked::open(&b64::url_decode(b).ok_or(Fault::Invalid)?, &old, &[]).map_err(|e| if e == Fault::NotListed { Fault::WrongKey } else { e })?),
            None => None,
        };
        // What this device holds itself, or held until it came off the list.
        let ours = match (&self.list, &self.st.last) {
            (Some(list), _) => Some((list.clone(), self.st.settings.clone(), self.st.own.clone(), self.st.tailscale)),
            (None, Some(l)) => Some((b64::url_decode(&l.list).ok_or(Fault::State).and_then(|b| List::load(&b).map_err(|_| Fault::State))?, l.settings.clone(), l.own.clone(), l.tailscale)),
            _ => None,
        };
        let (list, mut settings, mut own, tailscale) = match (&contents, ours) {
            (Some(c), ours) => {
                let theirs = List::anchor(&c.list).map_err(|e| if e == Fault::Newer { e } else { Fault::CannotOpen })?;
                holds_key(c, &theirs.view())?;
                match ours.filter(|o| o.0.first == theirs.first) {
                    // What this device knows still counts: the box may be an old one.
                    Some(mut ours) => {
                        ours.0.merge(&c.list)?;
                        ours
                    }
                    None => (theirs, Settings::new(), Owns::new(), false),
                }
            }
            (None, Some(ours)) if clean => ours,
            (None, None) if clean => return Err(Fault::Off),
            _ => return Err(Fault::Invalid),
        };
        let view = list.view();
        if view.recovery.is_none_or(|r| r.sign != old.sign_public()) {
            return Err(Fault::WrongKey);
        }
        // Judged by the list as it was: a clean one may list none of the devices that signed these.
        if let Some(c) = &contents {
            data::merge_settings(&mut settings, &c.settings, &list.first, &view, self.now);
            merge_own(&mut own, &c.own, &view, self.now);
        }
        // Everybody there is and was. What claims an ID this device knows with another key is shown apart.
        let mine = self.me.clone();
        let listed = view.members.iter().cloned().map(|m| (m, true));
        let off = view.removed.iter().filter_map(|(id, _)| list.about(id)).map(|m| (m, false));
        let mut rows: Vec<(Member, bool)> = listed.chain(off).filter(|(m, _)| Peer::of(&m.device) != mine).collect();
        rows.iter_mut().for_each(|(m, _)| self.known(m, &own));
        rows.sort_by_key(|(m, _)| (m.device.id, m.id));
        let held = |m: &Member| self.st.seats.get(&uuid_text(&m.device.id)).is_some_and(|s| s.member == id_text(&m.id));
        // Of the memberships one device had here, the one this device knows.
        let earlier: Vec<Id> = rows.iter().filter(|(m, _)| !held(m) && rows.iter().any(|(o, _)| held(o) && o.device.is(&m.device.id, &m.device.key))).map(|(m, _)| m.id).collect();
        rows.retain(|(m, _)| !earlier.contains(&m.id));
        let (doubles, rows): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(m, _)| self.stranger(&Peer::of(&m.device)) || uuid_text(&m.device.id) == mine.device_id);
        let names = |t: &Id| rows.iter().chain(&doubles).find(|(m, _)| m.id == *t).map(|(m, _)| m.device.name.clone());
        let show = |on: bool, of: &[(Member, bool)]| -> Vec<Value> {
            of.iter()
                .filter(|(_, listed)| *listed == on)
                .map(|(m, _)| {
                    let mut v = member_json(m, &view);
                    v["addedByName"] = json!(m.by.as_ref().and_then(names));
                    if rows.iter().any(|(o, _)| o.device.id == m.device.id && o.id != m.id) {
                        v["same"] = json!(true);
                    }
                    v
                })
                .collect()
        };
        let (on, off) = (show(true, &rows), show(false, &rows));
        let mut claims = show(true, &doubles);
        claims.extend(show(false, &doubles));
        self.reply.insert("devices".into(), json!(on));
        self.reply.insert("removed".into(), json!(off));
        self.reply.insert("doubles".into(), json!(claims));
        self.reply.insert("lastChange".into(), json!(view.last_change));
        if !accept {
            return Ok(());
        }
        if !clean {
            self.free()?;
        }
        let mut held = self.held();
        held.extend(self.st.last.iter().flat_map(|l| &l.keys).filter_map(|k| array32(k).ok()));
        self.wipe(Mode::On);
        (self.st.account, self.st.tailscale) = (true, tailscale);
        let keys = self.seed()?;
        let device = self.my_device(&keys)?;
        let before: Vec<Id> = view.members.iter().chain(&view.waiting).filter(|m| m.device.is(&device.id, &device.key)).map(|m| m.id).collect();
        let mine = before.iter().find_map(|m| own.get(&id_text(m)).cloned());
        for key in held.into_iter().rev().chain(contents.as_ref().map(|c| c.key)) {
            self.hold(key);
        }
        if clean {
            let mut stay: Vec<(Device, bool)> = vec![];
            for id in &keep {
                let (m, _) = rows.iter().find(|(m, _)| m.id == *id).ok_or(Fault::UnknownDevice)?;
                if stay.iter().any(|(d, _)| d.id == m.device.id) {
                    return Err(Fault::Invalid);
                }
                stay.push((m.device.clone(), false));
            }
            let gone = view.members.iter().chain(&view.waiting).map(|m| (m.id, m.device.clone())).chain(view.removed.clone());
            self.struck.extend(gone.filter(|(_, d)| !d.is(&device.id, &device.key)));
            self.reset(list, &old, device, stay)?;
        } else {
            if view.members.iter().chain(&view.waiting).any(|m| m.device.id == device.id && m.device.key != device.key) {
                // This device is still on it under its old keys. Only a listed device takes one off.
                return Err(Fault::RemoveFirst);
            }
            let mut list = list.clone();
            list.room(None)?;
            let root = list.root().id;
            list.put(Entry::new(&root, self.now, Fields::Add { by: None, device, check: false }, |d| old.sign.sign(d).as_ref().to_vec()));
            self.list = Some(list);
            self.st.unconfirmed = true;
            if let Some(c) = &contents {
                self.adopt(&json!(c.lock), &self.view());
            }
            // Its place from before, whose keys it has lost.
            for old in before {
                self.take_off(old, |_| true)?;
            }
        }
        (self.st.settings, self.st.own) = (settings, own);
        self.own_again(mine)?;
        self.tidy()?;
        // The service knows the recovery key's writer, not this device yet. A first box is signed by who is in it.
        let previous = cmd["revision"].as_str().map(str::to_string);
        self.st.writer = previous.as_ref().map(|_| b64::url_encode(&old.write_seed)).or(self.st.writer.take());
        self.st.server = previous.map(|revision| Server { revision, recovery: b64::url_encode(&old.write_public()), ..Server::default() });
        self.write_box()
    }

    // MARK: the box

    /// The key that signs for the service: this device's, or that of the recovery key while the service still goes by it.
    fn write_box(&mut self) -> Result<(), Fault> {
        use ring::signature::KeyPair;
        self.on()?;
        let view = self.view();
        // A box without one of the two that claim an ID would shut out the real one.
        if !self.settled() {
            return Err(Fault::RemoveFirst);
        }
        // Only a list with an account has a box, and every box names the recovery key that can always write it.
        let recovery = b64::url_encode(&view.recovery.ok_or(Fault::Off)?.write);
        let key = self.box_key(&view).ok_or(Fault::NoKey)?;
        let lock = self.lock(&view).ok_or(Fault::NoKey)?.clone();
        let list = self.list.as_ref().ok_or(Fault::Off)?;
        let extra: Vec<(u8, Vec<u8>)> = self.st.extra.iter().filter_map(|(t, b)| Some((*t, b64::url_decode(b)?))).collect();
        let bytes = locked::lock(&view, &key, &lock, &list.encode(), &self.st.settings, &self.st.own, &extra, self.io)?;
        let mut writers: Vec<String> = view.members.iter().map(|m| b64::url_encode(&m.device.write)).collect();
        if writers.len() > MAX_DEVICES {
            return Err(Fault::TooMany);
        }
        writers.sort_unstable();
        writers.dedup();
        let previous = self.st.server.as_ref().map(|s| s.revision.clone());
        let body = json!({"previous": previous, "box": b64::url_encode(&bytes), "writers": writers, "recoveryWriter": recovery}).to_string();
        let keys = self.keys()?;
        let before = self.st.writer.as_ref().filter(|_| previous.is_some()).and_then(|w| array32(w).ok()).and_then(|w| ring::signature::Ed25519KeyPair::from_seed_unchecked(&w).ok());
        let writer = before.as_ref().unwrap_or(&keys.write);
        let signature = writer.sign(&[&b"bridgey-accounts-write-v1\n"[..], body.as_bytes()].concat());
        self.reply.insert("write".into(), json!({"body": body, "writer": b64::url_encode(writer.public_key().as_ref()), "signature": b64::url_encode(signature.as_ref())}));
        self.st.writing = self.now_at(&view, String::new());
        Ok(())
    }

    /// What a box with everything this device has now holds.
    fn now_at(&self, view: &View, revision: String) -> Option<Server> {
        let list = self.list.as_ref()?;
        Some(Server {
            revision,
            state: id_text(&list.digest()),
            data: data::digest(&self.st.settings, &self.st.own),
            key: self.lock(view).map(|l| l.key.clone()).unwrap_or_default(),
            recovery: view.recovery.map(|r| b64::url_encode(&r.write)).unwrap_or_default(),
            marks: list.marks().into_iter().collect(),
            shut: false,
        })
    }

    /// Signs a call to the service that is for listed devices only.
    fn box_call(&mut self, cmd: &Value) -> Result<(), Fault> {
        let (method, path, body) = (text(cmd, "method"), text(cmd, "path"), text(cmd, "body"));
        if !matches!(method, "GET" | "POST" | "PUT" | "DELETE") || !path.starts_with("/v1/") || path.bytes().any(|b| !(b'!'..=b'~').contains(&b) || matches!(b, b'?' | b'#')) {
            return Err(Fault::Invalid);
        }
        let keys = match cmd["recoveryKey"].as_str() {
            Some(key) => RecoveryKey::read(key)?.keys(),
            None => {
                self.on()?;
                self.keys()?
            }
        };
        let call = signed_call(&keys, method, path, body);
        self.reply.insert("writer".into(), call["writer"].clone());
        self.reply.insert("signature".into(), call["signature"].clone());
        Ok(())
    }

    fn box_write(&mut self) -> Result<(), Fault> {
        self.on()?;
        if !self.st.account {
            return Err(Fault::Off);
        }
        // Never locked with a key a removed device may hold.
        self.tidy()?;
        self.write_box()
    }

    fn box_wrote(&mut self, cmd: &Value) -> Result<(), Fault> {
        let revision = text(cmd, "revision");
        let writing = self.st.writing.take().filter(|_| !revision.is_empty()).ok_or(Fault::Invalid)?;
        self.st.server = Some(Server { revision: revision.into(), ..writing });
        (self.st.writer, self.st.earlier) = (None, None);
        Ok(())
    }

    fn box_read(&mut self, cmd: &Value) -> Result<(), Fault> {
        let bytes = b64::url_decode(text(cmd, "box")).ok_or(Fault::Invalid)?;
        let revision = text(cmd, "revision");
        if let Some(last) = self.st.last.clone().filter(|_| self.st.mode != Mode::On) {
            // Off the list, but a list that was started again may name this device.
            let c = locked::open(&bytes, &Keys::device(&array32(&last.seed).map_err(|_| Fault::State)?), &[])?;
            self.revive(&b64::url_encode(&c.list))?;
        }
        self.on()?;
        if self.earlier(&bytes, revision)? {
            return Ok(());
        }
        let c: Contents = locked::open(&bytes, &self.keys()?, &self.held())?;
        let theirs = List::anchor(&c.list).map_err(|e| if e == Fault::Newer { e } else { Fault::CannotOpen })?;
        // A key somebody wrapped is only a box key if a device listed inside says so.
        let inside = theirs.view();
        holds_key(&c, &inside)?;
        let before = self.st.server.take();
        let relation = self.list()?.merge(&c.list)?;
        if matches!(relation, Relation::Ahead | Relation::Both) {
            self.list_changed = true;
        }
        let list = self.list()?;
        let (has, had) = (theirs.marks(), list.marks());
        let rolled_back = before.as_ref().is_some_and(|s| s.revision != revision && s.marks.iter().any(|m| had.contains(m) && !has.contains(m)));
        let (first, view) = (list.first, self.view());
        self.adopt(&json!(c.lock), &view);
        // The service's word on who may write, when the app passed it on. A listed device can delete the box and make another
        // with the same list in it and only itself, or its own recovery key, in this place.
        let recovery = inside.recovery.map(|r| b64::url_encode(&r.write)).unwrap_or_default();
        let named = cmd.get("recoveryWriter").map(|n| n.as_str().unwrap_or_default().to_string()).unwrap_or(recovery.clone());
        let me = self.on()?;
        let shut = cmd["writers"].as_array().is_some_and(|w| !w.iter().any(|w| *w == b64::url_encode(&me.device.write)));
        let why = if !named.is_empty() && named != recovery { Some("recovery_writer") } else { (shut && inside.member(&me.id).is_some()).then_some("writers") };
        if let Some(why) = why {
            self.news.push(json!({"what": "box_lost", "why": why}));
        }
        let mut seen = (Settings::new(), Owns::new());
        // Under an older key a removed device could have written these.
        if c.lock.holds(&view) {
            self.hold(c.key);
            data::merge_settings(&mut seen.0, &c.settings, &first, &view, self.now);
            merge_own(&mut seen.1, &c.own, &view, self.now);
            self.settings_changed.extend(data::merge_settings(&mut self.st.settings, &c.settings, &first, &view, self.now));
            self.own_changed.extend(merge_own(&mut self.st.own, &c.own, &view, self.now));
            self.st.extra = c.extra.iter().map(|(t, b)| (*t, b64::url_encode(b))).collect();
            self.st.pending = false;
        }
        // A full box leaves own data out. That is not a reason to write it again, by every device in turn.
        let full = bytes.len() + 4_096 > locked::MAX_BOX && seen.0 == self.st.settings;
        let data = if full { data::digest(&self.st.settings, &self.st.own) } else { data::digest(&seen.0, &seen.1) };
        self.st.server = Some(Server {
            revision: revision.into(),
            state: id_text(&theirs.digest()),
            data,
            key: c.lock.key.clone(),
            recovery: named,
            marks: has.into_iter().collect(),
            shut,
        });
        self.reply.insert("relation".into(), json!(relation.as_str()));
        self.reply.insert("rolledBack".into(), json!(rolled_back));
        Ok(())
    }

    /// The box of the list this device left by starting again: nothing is taken from it, and the call that deletes it is
    /// signed as the device it was there.
    fn earlier(&mut self, bytes: &[u8], revision: &str) -> Result<bool, Fault> {
        let Some(e) = self.st.earlier.clone() else { return Ok(false) };
        let keys = Keys::device(&array32(&e.seed).map_err(|_| Fault::State)?);
        let held: Vec<[u8; 32]> = e.keys.iter().filter_map(|k| array32(k).ok()).collect();
        let theirs = locked::open(bytes, &keys, &held).ok().and_then(|c| List::anchor(&c.list).ok());
        if theirs.is_none_or(|l| id_text(&l.first) != e.list) {
            return Ok(false);
        }
        let body = json!({"revision": revision}).to_string();
        self.reply.insert("earlier".into(), json!(true));
        self.reply.insert("call".into(), signed_call(&keys, "DELETE", "/v1/account", &body));
        Ok(true)
    }

    /// Of the boxes the service still has after somebody deleted them, the newest that was this list's, with the signed call
    /// that puts it back. Only after the person says so. `no`: the one they said to leave.
    fn box_deleted(&mut self, cmd: &Value) -> Result<(), Fault> {
        if let Some(no) = cmd["no"].as_str() {
            self.on()?;
            self.st.left.retain(|l| l != no);
            self.st.left.push(no.into());
            let many = self.st.left.len().saturating_sub(8);
            self.st.left.drain(..many);
            return Ok(());
        }
        let typed = cmd["recoveryKey"].as_str().map(RecoveryKey::read).transpose()?.map(|k| k.keys());
        let (keys, first) = match typed {
            Some(keys) => (keys, None),
            None => {
                self.on()?;
                (self.keys()?, Some(self.list()?.first))
            }
        };
        self.reply.insert("found".into(), Value::Null);
        // A listed device started again and asks: that may be why the box is gone. Or a thief asks so that this is not seen.
        let view = self.view();
        let asked = self.st.invited.values().filter(|i| i.again && first.is_some()).find_map(|i| self.listed(&view, &i.peer));
        if let Some(m) = asked {
            self.reply.insert("asked".into(), json!({"deviceId": uuid_text(&m.device.id), "name": m.device.name}));
        }
        let writer = b64::url_encode(&keys.write_public());
        let mut best: Option<(u64, Value)> = None;
        for b in cmd["boxes"].as_array().ok_or(Fault::Invalid)?.iter().take(10) {
            let revision = text(b, "revision");
            let mine = text(b, "recoveryWriter") == writer || b["writers"].as_array().is_some_and(|w| w.iter().any(|w| *w == writer));
            let plain = !revision.is_empty() && revision.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'));
            if !mine || !plain || self.st.left.iter().any(|l| l == revision) {
                continue;
            }
            let Some(c) = b64::url_decode(text(b, "box")).and_then(|bytes| locked::open(&bytes, &keys, &self.held()).ok()) else { continue };
            let Ok(list) = List::anchor(&c.list) else { continue };
            let view = list.view();
            let right = view.recovery.is_some_and(|r| text(b, "recoveryWriter") == b64::url_encode(&r.write));
            let at = b["writtenAt"].as_u64().unwrap_or(0);
            if first.is_some_and(|f| f != list.first) || holds_key(&c, &view).is_err() || !right || best.as_ref().is_some_and(|(t, _)| *t >= at) {
                continue;
            }
            let path = format!("/v1/box/deleted/{revision}/restore");
            let call = signed_call(&keys, "POST", &path, "");
            let own: Owns = serde_json::from_value(c.own.clone()).unwrap_or_default();
            let mut signed = Owns::new();
            merge_own(&mut signed, &json!(own), &view, self.now);
            let names: Vec<String> = view.members.iter().map(|m| own_name(&signed, &m.id).unwrap_or(m.device.name.clone())).collect();
            best = Some((at, json!({"revision": revision, "writtenAt": at, "deletedAt": b["deletedAt"], "keptUntil": b["keptUntil"], "devices": names, "call": call})));
        }
        if let Some((_, found)) = best {
            self.reply.insert("found".into(), found);
        }
        Ok(())
    }

    /// Back on after all: a list started again with the recovery key names this device as it was.
    fn revive(&mut self, blob: &str) -> Result<(), Fault> {
        let last = self.st.last.clone().filter(|_| matches!(self.st.mode, Mode::Removed | Mode::Reset)).ok_or(Fault::Off)?;
        let mut list = List::load(&b64::url_decode(&last.list).ok_or(Fault::State)?).map_err(|_| Fault::State)?;
        let root = list.root().id;
        list.merge(&b64::url_decode(blob).ok_or(Fault::Invalid)?)?;
        let me = self.my_device(&Keys::device(&array32(&last.seed).map_err(|_| Fault::State)?))?.member();
        if list.root().id == root || list.view().member(&me).is_none() {
            return Err(Fault::NotListed);
        }
        self.wipe(Mode::On);
        (self.st.account, self.st.tailscale, self.st.seed, self.st.keys) = (true, last.tailscale, last.seed, last.keys);
        (self.st.settings, self.st.own, self.st.pending) = (last.settings, last.own, true);
        self.list = Some(list);
        self.news.push(json!({"what": "joined", "scope": "all", "waiting": false, "again": true}));
        Ok(())
    }

    // MARK: between devices

    fn connected(&mut self, peer: Peer) -> Result<(), Fault> {
        if matches!(self.st.mode, Mode::Joining | Mode::Waiting) && self.guide(&peer) {
            // The connection dropped before the answer, or a computer has checked this device since: ask (again).
            let expect = self.st.expect.clone();
            self.ask(peer)?;
            self.st.expect = expect;
            return Ok(());
        }
        if self.st.mode == Mode::On {
            let view = self.view();
            if self.listed(&view, &peer).is_some() {
                self.met(&peer, None);
                let body = self.list_message(&view);
                self.message(&peer.device_id, "account.list", body);
            } else if self.st.invited.get(&peer.device_id).is_some_and(|i| i.peer == peer) {
                self.send_invite(&peer);
            } else if self.st.dropped.iter().any(|d| d.peer == peer) {
                self.send_notice(&peer.device_id);
            }
        }
        Ok(())
    }

    fn receive(&mut self, cmd: &Value) -> Result<(), Fault> {
        let peer = Peer::read(&cmd["device"])?;
        let plain = text(cmd, "plaintext");
        if plain.len() > MAX_MESSAGE {
            return Err(Fault::Invalid);
        }
        let m: Value = serde_json::from_str(plain).map_err(|_| Fault::Invalid)?;
        if m["version"] != 1 {
            return Err(Fault::Newer);
        }
        self.from = Some(peer.clone());
        match text(cmd, "kind") {
            "account.join" => self.on_join(peer, &m),
            "account.joined" => self.on_joined(peer, &m),
            "account.invite" => self.on_invite(peer, &m),
            "account.list" => self.on_list(peer, &m),
            "account.key" => self.on_key(peer, &m),
            _ => Err(Fault::Invalid),
        }
    }

    /// The device this one joins through, or a computer it named for the check.
    fn guide(&self, peer: &Peer) -> bool {
        matches!(self.st.mode, Mode::Joining | Mode::Waiting | Mode::Device) && (self.st.expect.as_ref() == Some(peer) || self.st.helpers.contains(peer))
    }

    fn on_join(&mut self, peer: Peer, m: &Value) -> Result<(), Fault> {
        let platform = list::platform(text(m, "platform"))?;
        let via = text(m, "via");
        if !matches!(via, "account" | "tailscale") {
            return Err(Fault::Invalid);
        }
        let (seal, write) = (array32(text(m, "seal"))?, array32(text(m, "write"))?);
        let name = self.st.joins.get(&peer.device_id).filter(|j| j.peer == peer).and_then(|j| j.name.clone());
        let join = Join { peer: peer.clone(), platform: platform.as_str().into(), seal: b64::url_encode(&seal), write: b64::url_encode(&write), via: via.into(), name };
        // Its answer was lost on the way: it is on the list with these keys already.
        let view = self.view();
        let (id, key) = peer.parts()?;
        let device = Device { id, key, seal, write, platform, name: String::new() };
        if view.members.iter().chain(&view.waiting).any(|m| m.id == device.member()) {
            self.introduce(&peer.device_id, &device.member());
            return Ok(());
        }
        let invited = self.st.invited.get(&peer.device_id).is_some_and(|i| i.peer == peer);
        self.st.joins.insert(peer.device_id.clone(), join.clone());
        while self.st.joins.len() > MAX_DEVICES {
            self.st.joins.pop_first();
        }
        if invited && self.on().is_ok() {
            // The person here chose it, and its own person just said yes.
            return self.add(join, false);
        }
        self.news.push(json!({"what": "join_request", "deviceId": peer.device_id, "platform": platform.as_str(), "via": via}));
        Ok(())
    }

    fn on_joined(&mut self, peer: Peer, m: &Value) -> Result<(), Fault> {
        if text(m, "scope") == "none" && self.st.invited.get(&peer.device_id).is_some_and(|i| i.peer == peer) {
            self.st.invited.remove(&peer.device_id);
            self.st.joins.remove(&peer.device_id);
            self.news.push(json!({"what": "declined", "deviceId": peer.device_id}));
            return Ok(());
        }
        if !self.guide(&peer) {
            return Err(Fault::UnknownDevice);
        }
        match (text(m, "scope"), m["waiting"] == true) {
            ("none", _) if self.st.mode == Mode::Joining => {
                self.wipe(Mode::Off);
                self.news.push(json!({"what": "declined", "deviceId": peer.device_id}));
            }
            ("device", _) if self.st.mode == Mode::Joining => {
                self.st.mode = Mode::Device;
                self.news.push(json!({"what": "joined", "scope": "device", "waiting": false, "deviceId": peer.device_id}));
            }
            ("all", true) if self.st.mode != Mode::Waiting => {
                let helpers = m["helpers"].as_array().into_iter().flatten().take(MAX_DEVICES).map(Peer::read).collect::<Result<Vec<_>, _>>()?;
                self.st.helpers = helpers.into_iter().filter(|h| *h != self.me).collect();
                self.st.mode = Mode::Waiting;
                self.news.push(json!({"what": "joined", "scope": "all", "waiting": true}));
            }
            // The list came just before, and said it.
            _ => {}
        }
        Ok(())
    }

    fn on_invite(&mut self, peer: Peer, m: &Value) -> Result<(), Fault> {
        let via = text(m, "via");
        if !matches!(via, "account" | "tailscale") {
            return Err(Fault::Invalid);
        }
        // From a device on this very list: it started again, and asks whether this one comes along.
        let again = m["again"] == true && self.st.mode == Mode::On && self.listed(&self.view(), &peer).is_some();
        let list = m["list"].as_str().unwrap_or_default().chars().take(64).collect::<String>();
        if again && self.st.refused.get(&peer.device_id).is_some_and(|(l, at)| *l == list || self.now.saturating_sub(*at) < ASK_MS) {
            // The person said no. A stolen device could ask until somebody taps the wrong button.
            return Ok(());
        }
        if again || self.free().is_ok() && self.st.mode != Mode::Joining {
            self.st.invited.insert(peer.device_id.clone(), Invited { peer: peer.clone(), via: via.into(), again, list: again.then_some(list) });
            let mut news = json!({"what": "invited", "deviceId": peer.device_id, "via": via});
            if again {
                news["again"] = json!(true);
            }
            self.news.push(news);
        }
        Ok(())
    }

    /// The list in a message, once all its pieces are here.
    fn gather(&mut self, peer: &Peer, m: &Value) -> Result<Option<String>, Fault> {
        let piece = m["entries"].as_str().ok_or(Fault::Invalid)?;
        if m["part"].is_null() {
            self.st.pieces = None;
            return Ok(Some(piece.into()));
        }
        let (n, of) = (m["part"][0].as_u64().ok_or(Fault::Invalid)?, m["part"][1].as_u64().ok_or(Fault::Invalid)?);
        if n >= of || of > (2 * MAX_LIST).div_ceil(PIECE) as u64 {
            return Err(Fault::Invalid);
        }
        if n == 0 {
            self.st.pieces = Some(Pieces { from: peer.clone(), of, got: vec![] });
        }
        let Some(p) = self.st.pieces.as_mut().filter(|p| p.from == *peer && p.of == of && p.got.len() as u64 == n) else { return Ok(None) };
        p.got.push(piece.into());
        Ok((n + 1 == of).then(|| self.st.pieces.take().expect("just there").got.concat()))
    }

    fn on_list(&mut self, peer: Peer, m: &Value) -> Result<(), Fault> {
        let guide = self.guide(&peer);
        let listed = self.listed(&self.view(), &peer).is_some();
        let once = self.st.last.as_ref().filter(|_| self.st.mode != Mode::On).and_then(|l| List::load(&b64::url_decode(&l.list)?).ok()).is_some_and(|l| everyone(&l.view()).contains(&peer));
        if !guide && !listed && !once {
            // What a device says that is off the list is not looked at. It is told, and that is all.
            if self.on().is_ok() && m["answer"] != true && self.st.dropped.iter().any(|d| d.peer == peer) {
                self.send_notice(&peer.device_id);
                return Ok(());
            }
            self.on()?;
            return Err(Fault::UnknownDevice);
        }
        let entries = if m["entries"].is_null() {
            None
        } else {
            let Some(all) = self.gather(&peer, m)? else { return Ok(()) };
            Some(all)
        };
        if guide {
            let Some(blob) = entries else { return Ok(()) };
            return self.first_list(&peer, &b64::url_decode(&blob).ok_or(Fault::Invalid)?, m);
        }
        if once {
            let Some(blob) = entries else { return Ok(()) };
            self.revive(&blob)?;
            // The rest of what is new: ask for it.
            let view = self.view();
            self.adopt(&m["lock"], &view);
            let body = self.list_message(&view);
            self.message(&peer.device_id, "account.list", body);
            return Ok(());
        }
        if text(m, "list") != id_text(&self.list()?.first) {
            return Err(Fault::OtherList);
        }
        self.st.unconfirmed = false;
        self.met(&peer, id_read(text(m, "me")));
        let answer = m["answer"] == true;
        if let Some(blob) = &entries {
            let relation = self.list()?.merge(&b64::url_decode(blob).ok_or(Fault::Invalid)?)?;
            self.reply.insert("relation".into(), json!(relation.as_str()));
            if matches!(relation, Relation::Ahead | Relation::Both) {
                self.list_changed = true;
            }
        }
        if self.on().is_err() {
            return Ok(());
        }
        self.met(&peer, id_read(text(m, "me")));
        let view = self.view();
        let list_here = self.listed(&view, &peer).is_some();
        if list_here {
            self.adopt(&m["lock"], &view);
        }
        // Before answering, so that the answer has what this device signs because of what just came.
        let tidied = self.tidy()?;
        if !list_here {
            return Ok(());
        }
        let same = text(m, "state") == id_text(&self.list()?.digest());
        // Once: an answer is never answered with the list again, or two devices could go on for ever.
        let whole = if entries.is_some() { tidied || !same && !answer } else { !same };
        if whole {
            self.send_list(&peer.device_id, entries.is_some());
        }
        let view = self.view();
        let first = self.list()?.first;
        let holding = !m["settings"].is_null() || !m["own"].is_null();
        if holding {
            self.settings_changed.extend(data::merge_settings(&mut self.st.settings, &m["settings"], &first, &view, self.now));
            self.own_changed.extend(merge_own(&mut self.st.own, &m["own"], &view, self.now));
            self.st.pending &= m["all"] != true;
        } else if entries.is_none() {
            if text(m, "data") == data::digest(&self.st.settings, &self.st.own) {
                self.st.pending = false;
            } else {
                self.send_data(&peer.device_id, None);
            }
        }
        let key = self.lock(&view).map(|l| l.key.clone());
        if !holding {
            // The one that goes by another note hears of this one, unless it just came along with the list.
            if !whole && !answer && m["lock"] != json!(self.lock(&view)) {
                let mut body = self.list_message(&view);
                body["answer"] = json!(true);
                self.message(&peer.device_id, "account.list", body);
            }
            if m["key"].as_str() != key.as_deref() {
                self.send_key(&peer.device_id);
            }
        }
        // This device lacks the key: say so to the one that is here, if that one has it.
        if self.box_key(&view).is_none() && (entries.is_some() || m["key"].as_str() == key.as_deref()) {
            let body = self.list_message(&view);
            self.message(&peer.device_id, "account.list", body);
        }
        Ok(())
    }

    /// The list a joining device starts from. The sender is the device whose code a person compared, or one it named.
    fn first_list(&mut self, peer: &Peer, blob: &[u8], m: &Value) -> Result<(), Fault> {
        let list = List::anchor(blob)?;
        let view = list.view();
        if self.listed(&view, peer).is_none() || self.mine().is_none_or(|me| view.member(&me).is_none()) {
            return Err(Fault::NotListed);
        }
        self.st.account |= view.recovery.is_some();
        self.list = Some(list);
        self.st.mode = Mode::On;
        (self.st.expect, self.st.helpers, self.st.invited) = (None, vec![], BTreeMap::new());
        self.adopt(&m["lock"], &view);
        self.st.pending = text(m, "data") != data::digest(&Settings::new(), &Owns::new());
        self.news.push(json!({"what": "joined", "scope": "all", "waiting": false}));
        // The one that approved it may only be passing the list on after another computer's check. Ask for the rest.
        let body = self.list_message(&self.view());
        self.message(&peer.device_id, "account.list", body);
        Ok(())
    }

    fn on_key(&mut self, peer: Peer, m: &Value) -> Result<(), Fault> {
        self.on()?;
        let view = self.view();
        if self.listed(&view, &peer).is_none() {
            return Err(Fault::UnknownDevice);
        }
        let key = array32(text(m, "key"))?;
        // Only the key the note in force names, whoever sends it.
        if self.lock(&view).is_some_and(|l| l.key_id() == Some(key_id(&key))) {
            self.hold(key);
        }
        Ok(())
    }

    // MARK: settings and own data

    fn settings_put(&mut self, cmd: &Value) -> Result<(), Fault> {
        let me = self.on()?;
        let values = cmd["values"].as_object().filter(|v| !v.is_empty() && v.len() <= 32).ok_or(Fault::Invalid)?;
        if values.iter().any(|(k, v)| !data::setting_ok(k, v)) {
            return Err(Fault::Invalid);
        }
        let first = self.list()?.first;
        for (key, value) in values {
            let old = self.st.settings.get(key).and_then(data::record);
            let (at, version) = old.map(|r| (self.now.max(r.changed_at + 1), r.version + 1)).unwrap_or((self.now, 1));
            let io = &mut *self.io;
            let record = Record::sign(&first, &me.id, key, value.clone(), at, version, |d| io.sign(d));
            self.st.settings.insert(key.clone(), json!(record));
            self.settings_changed.push(key.clone());
        }
        Ok(())
    }

    fn settings_check(&mut self, cmd: &Value) -> Result<(), Fault> {
        self.on()?;
        let view = self.view();
        let first = self.list()?.first;
        let record = data::record(&cmd["record"]);
        let device = record.as_ref().and_then(|r| r.counts(text(cmd, "key"), &first, &view, self.now));
        self.reply.insert("counts".into(), json!(device.is_some()));
        if let Some(d) = device {
            self.reply.insert("deviceId".into(), json!(uuid_text(&d.id)));
            self.reply.insert("name".into(), json!(d.name));
        }
        Ok(())
    }

    fn signer(&mut self, cmd: &Value) -> Result<(), Fault> {
        self.on()?;
        let view = self.view();
        let device = id_read(text(cmd, "entry")).and_then(|e| view.member(&e)).map(|m| &m.device);
        self.reply.insert("listed".into(), json!(device.is_some()));
        if let Some(d) = device {
            self.reply.insert("deviceId".into(), json!(uuid_text(&d.id)));
            self.reply.insert("name".into(), json!(d.name));
        }
        Ok(())
    }

    fn pair_secret(&mut self, cmd: &Value) -> Result<(), Fault> {
        let me = self.on()?;
        let view = self.view();
        let id = uuid_bytes(text(cmd, "deviceId")).ok_or(Fault::Invalid)?;
        let other = view.members.iter().find(|m| m.device.id == id && m.id != me.id).ok_or(Fault::UnknownDevice)?;
        let secret = self.keys()?.pair_secret(&other.device.seal, (&self.me.device_id, &uuid_text(&id))).ok_or(Fault::Invalid)?;
        self.reply.insert("pairSecret".into(), json!(b64::std_encode(&secret)));
        Ok(())
    }

    fn own_put(&mut self, cmd: &Value) -> Result<(), Fault> {
        let target = self.on()?.id;
        let mut data = cmd["data"].clone();
        data::own_json(&data)?;
        if data["name"].is_null() {
            data["name"] = json!(self.name);
        }
        let json = data::own_json(&data).or_else(|_| data::own_json(&cmd["data"]))?;
        let name = id_text(&target);
        let changed_at = self.now.max(self.st.own.get(&name).map(|o| o.changed_at + 1).unwrap_or(0));
        let signature = b64::std_encode(&self.io.sign(&data::own_signed(&target, changed_at, &json)));
        self.st.own.insert(name.clone(), Own { changed_at, json, signature });
        self.own_changed.push(name);
        Ok(())
    }

    fn data(&mut self) -> Result<(), Fault> {
        self.on()?;
        let view = self.view();
        let mut settings = Map::new();
        for (key, value) in &self.st.settings {
            let Some(r) = data::record(value) else { continue };
            let Some(d) = r.by().and_then(|by| view.member(&by)).map(|m| &m.device) else { continue };
            settings.insert(key.clone(), json!({"value": r.value, "changedAt": r.changed_at, "version": r.version, "deviceId": uuid_text(&d.id)}));
        }
        let mut own = Map::new();
        for m in &view.members {
            if let Some(o) = self.st.own.get(&id_text(&m.id)) {
                own.insert(uuid_text(&m.device.id), serde_json::from_str(&o.json).unwrap_or(Value::Null));
            }
        }
        self.reply.insert("settings".into(), Value::Object(settings));
        self.reply.insert("own".into(), Value::Object(own));
        if self.st.pending {
            self.reply.insert("pending".into(), json!(true));
        }
        Ok(())
    }

    fn export(&mut self) -> Result<(), Fault> {
        self.data()?;
        let view = self.view();
        let devices: Vec<Value> = view.members.iter().map(|m| json!({"name": m.device.name, "platform": m.device.platform.as_str(), "deviceId": uuid_text(&m.device.id), "addedAt": m.at})).collect();
        let (settings, own) = (self.reply.remove("settings"), self.reply.remove("own"));
        self.reply.insert("copy".into(), json!({"version": 1, "devices": devices, "settings": settings, "own": own, "lastChange": view.last_change}));
        Ok(())
    }

    // MARK: the request at the service

    /// What the service passes on, unread by it but readable by us: only a link, and never one with a name in it.
    fn request_make(&mut self, cmd: &Value) -> Result<(), Fault> {
        let link = text(cmd, "link");
        let (name, ..) = crate::invite::Invite::peek(link).ok_or(Fault::Invalid)?;
        if self.st.mode != Mode::Joining || !name.is_empty() {
            return Err(Fault::Invalid);
        }
        self.reply.insert("offer".into(), json!(b64::url_encode(json!({"v": 1, "link": link}).to_string().as_bytes())));
        Ok(())
    }

    fn request_read(&mut self, cmd: &Value) -> Result<(), Fault> {
        let offer: Value = b64::url_decode(text(cmd, "offer")).filter(|o| o.len() <= 4_096).and_then(|o| serde_json::from_slice(&o).ok()).ok_or(Fault::Invalid)?;
        let link = text(&offer, "link");
        let (name, platform, expires) = crate::invite::Invite::peek(link).ok_or(Fault::Invalid)?;
        if offer["v"] != 1 || !name.is_empty() || expires <= self.now {
            return Err(if expires <= self.now { Fault::Expired } else { Fault::Invalid });
        }
        self.reply.insert("link".into(), json!(link));
        self.reply.insert("platform".into(), json!(platform));
        self.reply.insert("expiresAt".into(), json!(expires));
        Ok(())
    }

    // MARK: after every op

    /// What a listed device does by itself: a new box key when somebody came off the list since the last one, and the
    /// settings of whoever is gone signed again. True when it did.
    fn tidy(&mut self) -> Result<bool, Fault> {
        let Ok(me) = self.on() else { return Ok(false) };
        // Nobody else can know as surely who claims this device's ID. Under its own identity key that is itself from before,
        // or keys a stolen device made up for it: what it signed itself stays.
        let raw = self.list()?.view();
        let claims: Vec<(Id, bool)> = raw.members.iter().chain(&raw.waiting).filter(|m| m.device.id == me.device.id && m.id != me.id).map(|m| (m.id, m.device.key == me.device.key)).collect();
        for (claim, same) in &claims {
            self.take_off(*claim, |_| *same)?;
        }
        // A device names itself, so that nobody else has to.
        if own_name(&self.st.own, &me.id).is_none() {
            let mut data: Value = self.st.own.get(&id_text(&me.id)).and_then(|o| serde_json::from_str(&o.json).ok()).unwrap_or_else(|| json!({}));
            data["name"] = json!(self.name);
            // Full of other things: then it keeps the name it was given.
            if data::own_json(&data).is_ok() {
                self.own_put(&json!({"data": data}))?;
            }
        }
        let view = self.view();
        if self.lock(&view).is_some() {
            return Ok(!claims.is_empty());
        }
        let key = self.new_box_key();
        let io = &mut *self.io;
        self.st.lock = Some(Lock::sign(&view, &me.id, &key_id(&key), |d| io.sign(d)));
        self.st.lock_out = id_text(&view.out);
        self.sign_again(&view)?;
        self.list_changed = true;
        Ok(true)
    }

    fn settle(&mut self, mode: Mode, was: &View, had: Option<String>) -> Result<(), Fault> {
        if self.st.mode == Mode::On && self.on().is_err() {
            // Somebody took this device off, or started the list again without it.
            let reset = self.list.as_ref().is_some_and(|l| l.root().id != was.root);
            self.wipe(if reset { Mode::Reset } else { Mode::Removed });
            self.news.push(if reset { json!({"what": "reset"}) } else { json!({"what": "removed", "deviceId": self.me.device_id, "name": self.name, "here": false}) });
            (self.list_changed, self.settings_changed, self.own_changed) = (false, vec![], vec![]);
            self.reply.remove("write");
            return Ok(());
        }
        if self.st.mode != Mode::On {
            return Ok(());
        }
        self.tidy()?;
        let view = self.view();
        // Whoever has the account: the list has a recovery key, so it goes into a box. Being signed in is the app's matter.
        self.st.account |= view.recovery.is_some();
        self.learn(&view);
        self.drop_gone(was, &view);
        let first = self.list()?.first;
        // What a device that is gone signed stops counting, here as everywhere.
        let now = self.now;
        self.st.settings.retain(|k, v| match data::record(v) {
            Some(r) => r.counts(k, &first, &view, now).is_some(),
            None => data::listed(v, &view),
        });
        self.st.own.retain(|t, _| view.members.iter().any(|m| id_text(&m.id) == *t));
        let settings: Vec<String> = dedup(&self.settings_changed).into_iter().filter(|k| self.st.settings.contains_key(k)).collect();
        let own: Vec<String> = dedup(&self.own_changed).into_iter().filter(|k| self.st.own.contains_key(k)).collect();
        if mode == Mode::On {
            let key = self.lock(&view).map(|l| l.key.clone());
            for to in self.others() {
                if self.list_changed && !self.send.iter().any(|s| s["to"] == to.as_str() && s["plaintext"].as_str().is_some_and(|p| p.contains("\"entries\":"))) {
                    self.send_list(&to, true);
                    if key != had {
                        self.send_key(&to);
                    }
                }
                if !settings.is_empty() || !own.is_empty() {
                    self.send_data(&to, Some((&settings, &own)));
                }
            }
            self.tell(was, &view);
        }
        if !settings.is_empty() && (self.from.is_some() || self.reply.contains_key("relation")) {
            self.news.push(json!({"what": "settings", "keys": settings}));
        }
        for name in own.iter().filter(|_| self.from.is_some() || self.reply.contains_key("relation")) {
            if let Some(m) = view.members.iter().find(|m| id_text(&m.id) == *name) {
                self.news.push(json!({"what": "own", "deviceId": uuid_text(&m.device.id)}));
            }
        }
        Ok(())
    }

    /// Remembers whom an ID belongs to, and what was shown of that device first.
    fn learn(&mut self, view: &View) {
        for m in &view.members {
            let (id, key) = (uuid_text(&m.device.id), b64::std_encode(&m.device.key));
            let there = self.st.seats.get(&id);
            let sure = there.is_some_and(|s| s.sure && s.key == key);
            // Known, or known only as the one a person or a connection named.
            if there.is_some_and(|s| s.member == id_text(&m.id) && !s.via.is_empty()) || there.is_none() && self.st.seats.len() >= MAX_SEATS {
                continue;
            }
            let by_name = m.by.and_then(|by| name_in(view, &by));
            self.st.seats.insert(id, Seat { key, member: id_text(&m.id), sure, name: m.device.name.clone(), at: m.at, by: m.by.map(|b| id_text(&b)), by_name, via: via_text(m.via).into() });
        }
    }

    /// Writes down who came off, for the host: a list started again, or one that forgot them, does not say it.
    fn drop_gone(&mut self, was: &View, view: &View) {
        let here = |id: &Id, d: &Device| view.members.iter().chain(&view.waiting).any(|m| m.id == *id || m.device.is(&d.id, &d.key));
        let left = was.members.iter().chain(&was.waiting).map(|m| (m.id, m.device.clone()));
        let (id, key) = self.me.parts().expect("checked when opened");
        // One that fell with another: whose removal that was.
        let cause = |member: &Id| {
            let mut at = *member;
            for _ in 0..64 {
                if view.removed.iter().any(|(m, _)| *m == at) {
                    return Some(id_text(&at));
                }
                at = was.members.iter().chain(&was.waiting).find(|m| m.id == at)?.by?;
            }
            None
        };
        let root = id_text(&view.root);
        for (member, device) in view.removed.iter().cloned().chain(left).chain(std::mem::take(&mut self.struck)) {
            let (peer, removal) = (Peer::of(&device), id_text(&member));
            let known = self.st.repaired.contains(&removal) || self.st.dropped.iter().any(|d| d.removal == removal);
            let asked = self.st.invited.get(&peer.device_id).is_some_and(|i| i.peer == peer);
            // Who only claimed an ID was never trusted here, and the host knows another device by it.
            if !known && !asked && !here(&member, &device) && !device.is(&id, &key) && !self.stranger(&peer) {
                let at_root = if was.root == view.root { root.clone() } else { id_text(&was.root) };
                self.st.dropped.push(Dropped { peer, removal, cause: cause(&member), root: at_root, at: self.now, told: 0 });
            }
        }
        self.st.dropped.retain(|d| d.peer.parts().is_ok_and(|(id, key)| !view.members.iter().chain(&view.waiting).any(|m| m.device.is(&id, &key))));
        let many = self.st.dropped.len().saturating_sub(MAX_DROPPED);
        self.st.dropped.drain(..many);
    }

    fn tell(&mut self, was: &View, view: &View) {
        let here = self.from.is_none() && !self.reply.contains_key("relation");
        let by = |t: &Option<Id>| t.and_then(|t| view.members.iter().chain(&was.members).find(|m| m.id == t)).map(|m| uuid_text(&m.device.id));
        for m in view.members.iter().filter(|m| was.member(&m.id).is_none()) {
            self.news.push(json!({"what": "added", "deviceId": uuid_text(&m.device.id), "name": m.device.name, "entry": id_text(&m.id), "by": by(&m.by), "here": here}));
        }
        for m in was.members.iter().filter(|m| view.member(&m.id).is_none()) {
            let mut news = json!({"what": "removed", "deviceId": uuid_text(&m.device.id), "name": m.device.name, "entry": id_text(&m.id), "here": here});
            if view.left.contains(&m.id) {
                // It went by itself and said what stays. The person may see that otherwise.
                news["left"] = json!(true);
                news["brought"] = view.members.iter().filter(|o| o.by == Some(m.id)).map(|o| json!({"deviceId": uuid_text(&o.device.id), "name": o.device.name})).collect();
            }
            self.news.push(news);
        }
        let doubles = self.sorted().1;
        self.st.doubles.retain(|d| doubles.iter().any(|m| id_text(&m.id) == *d));
        for m in &doubles {
            if !self.st.doubles.contains(&id_text(&m.id)) {
                self.st.doubles.push(id_text(&m.id));
                let name = m.by.and_then(|t| view.member(&t)).map(|m| m.device.name.clone());
                self.news.push(json!({"what": "same_id", "deviceId": uuid_text(&m.device.id), "name": m.device.name, "entry": id_text(&m.id), "by": by(&m.by), "byName": name}));
            }
        }
        if view.root != was.root && !here {
            // Somebody typed in the recovery key, and it is another one now.
            let who = view.members.iter().find(|m| m.via == Via::Start).map(|m| uuid_text(&m.device.id));
            self.news.push(json!({"what": "restarted", "by": who}));
        }
    }

    fn status(&self, view: &View) -> Value {
        let list = self.list.as_ref().filter(|_| self.st.mode == Mode::On);
        let mut via = vec![];
        if self.st.account {
            via.push("account");
        }
        if self.st.tailscale {
            via.push("tailscale");
        }
        let full = list.is_some_and(|l| l.encode().len() > BOX_LIST);
        let write = self.st.account && !full && self.settled() && list.and_then(|_| self.now_at(view, String::new())).is_some_and(|now| {
            self.st.server.as_ref().is_none_or(|s| {
                // After a new recovery key the service takes the next box only from the device that has the one before, and a
                // device that just joined waits for the one that let it in to say so there.
                let may = !s.shut && (s.recovery.is_empty() || s.recovery == now.recovery) || self.st.writer.is_some();
                may && (&s.state, &s.data, &s.key, &s.recovery) != (&now.state, &now.data, &now.key, &now.recovery)
            })
        });
        json!({
            "state": self.st.mode,
            "list": list.map(|l| id_text(&l.first)),
            "via": via,
            "devices": view.members.len(),
            "lastChange": view.last_change,
            "recovery": if view.recovery.is_none() { "none" } else if self.st.recovery_unsaved { "unsaved" } else { "set" },
            // Nobody but the recovery key can make another one now. Here for the builds that still read it.
            "recoveryNotice": null,
            "unconfirmed": self.st.unconfirmed,
            "keyMissing": list.is_some() && self.box_key(view).is_none(),
            "full": full,
            "startedAgain": self.st.earlier.is_some(),
            "write": write,
        })
    }

    fn trust(&self, view: &View) -> Value {
        let me = self.mine();
        let members: Vec<Value> = view
            .members
            .iter()
            .filter(|m| !self.st.forgotten.contains(&id_text(&m.id)))
            .map(|m| {
                let mut v = member_json(m, view);
                v["self"] = json!(Some(m.id) == me);
                v
            })
            .collect();
        // The devices to take `account.*` from and nothing else, and why.
        let mut waiting: Vec<Value> = vec![];
        let mut wait = |peer: &Peer, why: &str| {
            let there = waiting.iter().any(|w| w["deviceId"] == peer.device_id.as_str());
            if !there && *peer != self.me && !view.members.iter().any(|m| uuid_text(&m.device.id) == peer.device_id) {
                waiting.push(json!({"deviceId": peer.device_id, "key": peer.key, "why": why}));
            }
        };
        match self.st.mode {
            Mode::On => {
                if self.platform.computer() {
                    view.waiting.iter().for_each(|m| wait(&Peer::of(&m.device), "check"));
                }
                self.st.invited.values().filter(|i| i.again).for_each(|i| wait(&i.peer, "again"));
                // It was away when it came off the list, and nobody else may be left who can tell it.
                let now = self.now;
                self.st.dropped.iter().filter(|d| now.saturating_sub(d.at) < KEEP_MS && now.saturating_sub(d.told) >= TOLD_MS).for_each(|d| wait(&d.peer, "removed"));
            }
            Mode::Joining => self.st.expect.iter().for_each(|p| wait(p, "again")),
            Mode::Waiting => self.st.helpers.iter().for_each(|h| wait(h, "helper")),
            Mode::Removed | Mode::Reset => {
                let list = self.st.last.as_ref().and_then(|l| List::load(&b64::url_decode(&l.list)?).ok());
                list.iter().flat_map(|l| everyone(&l.view())).for_each(|p| wait(&p, "removed"));
            }
            _ => {}
        }
        for w in &mut waiting {
            // What its Tailscale has to call it (`tailscale.check`).
            if let Some(m) = view.waiting.iter().find(|m| w["why"] == "check" && w["deviceId"] == uuid_text(&m.device.id)) {
                w["platform"] = json!(m.device.platform.as_str());
            }
        }
        let removed: Vec<Value> = self.st.dropped.iter().map(|d| json!({"deviceId": d.peer.device_id, "key": d.peer.key, "removal": d.removal})).collect();
        let doubles: Vec<Value> = if self.st.mode == Mode::On { self.sorted().1.iter().map(|m| member_json(m, view)).collect() } else { vec![] };
        let mut trust = json!({"members": members, "waiting": waiting, "removed": removed, "doubles": doubles});
        // One that has gone has no name on the list any more.
        for m in trust["members"].as_array_mut().into_iter().flatten().filter(|m| m["addedByName"].is_null()) {
            let seat = m["deviceId"].as_str().and_then(|id| self.st.seats.get(id));
            m["addedByName"] = json!(seat.and_then(|s| s.by_name.clone()));
        }
        trust
    }
}

/// Whoever is or was on a list.
fn everyone(view: &View) -> Vec<Peer> {
    view.members.iter().map(|m| &m.device).chain(view.removed.iter().map(|(_, d)| d)).map(Peer::of).collect()
}

fn dedup(keys: &[String]) -> Vec<String> {
    let mut keys = keys.to_vec();
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// A call to the service that is for listed devices only.
fn signed_call(keys: &Keys, method: &str, path: &str, body: &str) -> Value {
    let signature = keys.write.sign(format!("bridgey-accounts-call-v1\n{method} {path}\n{body}").as_bytes());
    json!({"method": method, "path": path, "body": body, "writer": b64::url_encode(&keys.write_public()), "signature": b64::url_encode(signature.as_ref())})
}

/// The key a box was locked with is the one a device listed inside vouches for.
fn holds_key(c: &Contents, view: &View) -> Result<(), Fault> {
    if c.lock.key_id() == Some(key_id(&c.key)) && c.lock.holds(view) { Ok(()) } else { Err(Fault::CannotOpen) }
}

fn merge_own(ours: &mut Owns, theirs: &Value, view: &View, now: u64) -> Vec<String> {
    let before = ours.clone();
    data::merge_own(ours, theirs, |t| view.member(t).map(|m| m.device.key), now);
    ours.iter().filter(|(k, v)| before.get(*k) != Some(v)).map(|(k, _)| k.clone()).collect()
}

fn member_json(m: &Member, view: &View) -> Value {
    let by = m.by.and_then(|t| view.members.iter().map(|m| (m.id, &m.device)).chain(view.removed.iter().map(|(id, d)| (*id, d))).find(|(id, _)| *id == t)).map(|(_, d)| uuid_text(&d.id));
    let by_name = m.by.and_then(|t| name_in(view, &t));
    let mut v =     json!({
        "deviceId": uuid_text(&m.device.id), "key": b64::std_encode(&m.device.key), "platform": m.device.platform.as_str(), "name": m.device.name,
        "entry": id_text(&m.id), "addedAt": m.at, "addedBy": by, "addedByName": by_name, "via": via_text(m.via),
    });
    if m.by.is_some_and(|by| view.left.contains(&by)) {
        v["adderLeft"] = json!(true);
    }
    v
}

fn via_text(via: Via) -> &'static str {
    match via {
        Via::Start => "start",
        Via::Account => "account",
        Via::Tailscale => "tailscale",
        Via::Recovery => "recovery",
    }
}

fn name_in(view: &View, id: &Id) -> Option<String> {
    view.member(id).map(|m| &m.device).or(view.removed.iter().find(|(m, _)| m == id).map(|(_, d)| d)).map(|d| d.name.clone())
}

/// The name a device gave itself, from data it signed.
fn own_name(own: &Owns, member: &Id) -> Option<String> {
    let data: Value = serde_json::from_str(&own.get(&id_text(member))?.json).ok()?;
    data["name"].as_str().map(str::to_string)
}
