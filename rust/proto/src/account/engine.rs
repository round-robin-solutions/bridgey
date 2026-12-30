//! The ops (docs/protocol.md "Accounts", and the table in docs/session-client.md): one command on the stored state, and
//! everything the caller has to store, trust, send and show as the answer. No op does half of its work: an error leaves
//! the state as it was.

use super::data::{self, Own, Owns, Record, Settings};
use super::entry::{entry_name, key_id, uuid_bytes, uuid_text, Device, Fields, Id, NewKey, Signer, Via};
use super::list::{self, List, Member, Relation, View};
use super::locked::{self, Contents};
use super::recovery::{self, RecoveryKey};
use super::sealing::Keys;
use super::{Fault, Io, MAX_DEVICES, MAX_MESSAGE};
use crate::b64;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

const STATE_VERSION: u32 = 1;
/// How long every device shows a recovery key that another one made before the older key ends.
pub const NOTICE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// A device that asked to join gives up after this long without an answer, as an invite does.
pub const JOIN_MS: u64 = 10 * 60 * 1000;
/// Settings and own data go out in messages of about this size.
const PART: usize = 32_000;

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
        peer.target()?;
        Ok(peer)
    }

    fn of(device: &Device) -> Peer {
        Peer { device_id: uuid_text(&device.id), key: b64::std_encode(&device.key) }
    }

    fn parts(&self) -> Result<([u8; 16], [u8; 65]), Fault> {
        let key = b64::std_decode(&self.key).and_then(|k| <[u8; 65]>::try_from(k).ok()).filter(|k| k[0] == 4);
        Ok((uuid_bytes(&self.device_id).ok_or(Fault::Invalid)?, key.ok_or(Fault::Invalid)?))
    }

    fn target(&self) -> Result<Id, Fault> {
        let (id, key) = self.parts()?;
        Ok(super::entry::target(&id, &key))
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
}

/// What the box at the service held when this device last read or wrote it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Server {
    revision: String,
    heads: Vec<String>,
    data: String,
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
    /// Box keys, the newest first. The older ones open a box that somebody wrote before hearing of the change.
    keys: Vec<String>,
    recovery_unsaved: bool,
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
    /// Devices a clean list left behind, still to be dropped by the host.
    dropped: Vec<Peer>,
    /// Devices a person here paired again after they came off the list, and which removal that was.
    repaired: BTreeMap<String, String>,
    /// When this device first showed a recovery key another one made.
    notices: BTreeMap<String, u64>,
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
    from: Option<Id>,
}

fn id_text(id: &Id) -> String {
    b64::url_encode(id)
}

fn id_read(text: &str) -> Option<Id> {
    b64::url_decode(text)?.try_into().ok()
}

fn heads_text(list: &List) -> Vec<String> {
    list.heads().iter().map(id_text).collect()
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
    state.and_then(|s| serde_json::from_str::<State>(s).ok()).is_some_and(|s| !matches!(s.mode, Mode::Off | Mode::Removed | Mode::Reset))
}

impl<'a> Engine<'a> {
    fn open(me: &Me, state: Option<&str>, now: u64, io: &'a mut dyn Io) -> Result<Engine<'a>, Fault> {
        let peer = Peer { device_id: me.device_id.to_ascii_lowercase(), key: me.key.clone() };
        peer.target()?;
        let platform = list::platform(&me.platform)?;
        // Kept as it is when it cannot be read: a new state in its place would lose the list.
        let st: State = match state.filter(|s| !s.is_empty()) {
            Some(s) => serde_json::from_str(s).ok().filter(|s: &State| (1..=STATE_VERSION).contains(&s.version)).ok_or(Fault::State)?,
            None => State { version: STATE_VERSION, ..State::default() },
        };
        let list = match st.list.as_str() {
            "" => None,
            blob => Some(b64::url_decode(blob).ok_or(Fault::State).and_then(|b| List::anchor(&b).map_err(|_| Fault::State))?),
        };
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
        })
    }

    fn run(mut self, before: Option<&str>, cmd: &Value) -> Result<Value, Fault> {
        let was = self.view();
        let op = text(cmd, "op");
        if self.st.mode == Mode::Joining && self.now.saturating_sub(self.st.since) >= JOIN_MS {
            self.wipe(Mode::Off);
            self.news.push(json!({"what": "expired"}));
        }
        let mode = self.st.mode;
        // Adding, removing and recovery keys ask for the screen lock: the app says it just did.
        let locked = matches!(op, "approve" | "invite.paired" | "remove" | "recovery.new") || op == "restore" && cmd["accept"] == true;
        if locked && cmd["unlocked"] != true {
            return Err(Fault::NeedsUnlock);
        }
        match op {
            "status" => {}
            "start" => self.start(cmd)?,
            "recovery.check" => {
                RecoveryKey::read(text(cmd, "recoveryKey"))?;
            }
            "recovery.saved" => self.st.recovery_unsaved = false,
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
            "remove" => self.remove(text(cmd, "deviceId"))?,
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
            "box.gone" => {
                self.on()?;
                (self.st.server, self.st.writing) = (None, None);
            }
            "request.make" => self.request_make(cmd)?,
            "request.read" => self.request_read(cmd)?,
            "export" => self.export()?,
            _ => return Err(Fault::Invalid),
        }
        self.settle(mode, &was)?;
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

    fn view(&self) -> View {
        self.list.as_ref().filter(|_| self.st.mode == Mode::On).map(List::view).unwrap_or_default()
    }

    fn my_target(&self) -> Id {
        self.me.target().expect("checked when opened")
    }

    /// This device's own place on the list.
    fn on(&self) -> Result<Member, Fault> {
        if self.st.mode != Mode::On {
            return Err(Fault::Off);
        }
        self.view().member(&self.my_target()).cloned().ok_or(Fault::NotListed)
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

    /// The box key in force, if it has arrived.
    fn box_key(&self, view: &View) -> Option<[u8; 32]> {
        let key = view.key?;
        self.held().into_iter().find(|k| key_id(k) == key.id)
    }

    /// Signs an entry as this device.
    fn entry(&mut self, fields: Fields) -> Result<Id, Fault> {
        let me = self.on()?;
        let (now, io) = (self.now, &mut *self.io);
        let list = self.list.as_mut().ok_or(Fault::Off)?;
        let id = list.append(Signer::Device(me.entry), now, fields, |d| io.sign(d))?;
        self.list_changed = true;
        Ok(id)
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
            "heads": heads_text(list),
            "key": self.box_key(view).map(|k| id_text(&key_id(&k))),
            "data": data::digest(&self.st.settings, &self.st.own),
        })
    }

    fn send_list(&mut self, to: &str, answer: bool) {
        let mut body = self.list_message(&self.view());
        body["entries"] = json!(b64::url_encode(&self.list.as_ref().expect("on").encode()));
        if answer {
            body["answer"] = json!(true);
        }
        self.message(to, "account.list", body);
    }

    fn send_key(&mut self, to: &str) {
        let view = self.view();
        if let (Some(key), Some(named)) = (self.box_key(&view), view.key) {
            self.message(to, "account.key", json!({"version": 1, "epoch": named.epoch, "key": b64::url_encode(&key)}));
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

    /// An empty state, with what the host has still to drop.
    fn wipe(&mut self, mode: Mode) {
        self.st = State { version: STATE_VERSION, mode, dropped: std::mem::take(&mut self.st.dropped), ..State::default() };
        self.list = None;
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
        let keys = self.seed()?;
        let device = self.my_device(&keys)?;
        let mut random = [0u8; 16];
        self.io.random(&mut random);
        let key = self.new_box_key();
        let body = super::entry::Body { signer: Signer::Itself, at: self.now, prev: vec![], fields: Fields::Start { device, random, key: NewKey::new(1, &key) } };
        let io = &mut *self.io;
        self.list = Some(List::start(super::entry::Entry::new(body, |d| io.sign(d))));
        if self.st.account {
            self.recovery_new(&Value::Null)?;
        }
        Ok(())
    }

    fn recovery_new(&mut self, cmd: &Value) -> Result<(), Fault> {
        self.on()?;
        let new = RecoveryKey::new(self.io);
        let fields = Fields::Recovery { keys: recovery::public(&new.keys()) };
        match cmd["oldKey"].as_str() {
            Some(old) => {
                let old = RecoveryKey::read(old)?.keys();
                let set = self.view().recovery.iter().find(|r| r.keys.sign == old.sign_public()).map(|r| r.entry).ok_or(Fault::WrongKey)?;
                let now = self.now;
                self.list()?.append(Signer::Recovery(set), now, fields, |d| old.sign.sign(d).as_ref().to_vec())?;
                self.list_changed = true;
            }
            None => {
                self.entry(fields)?;
            }
        }
        self.st.account = true;
        self.st.recovery_unsaved = true;
        self.reply.insert("recoveryKey".into(), json!(new.text()));
        Ok(())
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
        let target = peer.target()?;
        self.st.dropped.retain(|p| *p != peer);
        if let Some(list) = self.list.as_ref().filter(|_| self.st.mode == Mode::On) {
            if list.view().removed.iter().any(|d| d.target() == target) {
                self.st.repaired.insert(id_text(&target), id_text(&list.removal(&target)));
            }
        }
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
        self.st.expect = Some(peer);
        Ok(())
    }

    fn invite_answer(&mut self, cmd: &Value) -> Result<(), Fault> {
        let peer = Peer::read(&cmd["device"])?;
        let invited = self.st.invited.remove(&peer.device_id).filter(|i| i.peer == peer).ok_or(Fault::UnknownDevice)?;
        if cmd["yes"] != true {
            // So that it does not ask again every time the two meet.
            self.message(&peer.device_id, "account.joined", json!({"version": 1, "scope": "none"}));
            return Ok(());
        }
        self.free()?;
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
        self.on()?;
        let (id, key) = join.peer.parts()?;
        let platform = list::platform(&join.platform)?;
        let device = Device { id, key, seal: array32(&join.seal)?, write: array32(&join.write)?, platform, name: join.name.clone().unwrap_or_else(|| entry_name("")) };
        let target = device.target();
        let view = self.view();
        let there: Vec<Device> = view.members.iter().chain(&view.waiting).map(|m| &m.device).filter(|d| d.id == id).cloned().collect();
        if !there.iter().any(|d| d.target() == target && d.seal == device.seal && d.write == device.write) {
            // The same device came back with new keys, or its ID with another identity: the old one goes first.
            for old in there {
                self.take_off(&old)?;
            }
            // Without a recovery key there is no account, whatever the new device says, so nobody skips the check that way.
            let via = if join.via == "account" && !self.view().recovery.is_empty() { Via::Account } else { Via::Tailscale };
            self.entry(Fields::Add { device, via })?;
        }
        self.st.forgotten.retain(|t| *t != id_text(&target));
        self.st.joins.remove(&join.peer.device_id);
        self.st.invited.remove(&join.peer.device_id);
        if vouched {
            self.check(target)?;
        }
        self.introduce(&join.peer.device_id, &target);
        Ok(())
    }

    fn check(&mut self, target: Id) -> Result<(), Fault> {
        if self.platform.computer() && self.view().waiting.iter().any(|m| m.device.target() == target) {
            self.entry(Fields::Check { target })?;
        }
        Ok(())
    }

    /// Tells a new device where it stands. While it waits it learns which computers may check it, and nothing else.
    fn introduce(&mut self, to: &str, target: &Id) {
        let view = self.view();
        let waiting = view.member(target).is_none();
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
        let target = peer.target()?;
        self.check(target)?;
        if self.view().member(&target).is_none() {
            return Err(Fault::UnknownDevice);
        }
        self.introduce(&peer.device_id, &target);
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
        if self.view().member(&peer.target()?).is_some() {
            return Err(Fault::Invalid);
        }
        let via = if self.st.account { "account" } else { "tailscale" };
        self.message(&peer.device_id, "account.invite", json!({"version": 1, "via": via}));
        // Its name, as the person saw it when choosing it.
        self.st.joins.insert(peer.device_id.clone(), Join { peer: peer.clone(), platform: String::new(), seal: String::new(), write: String::new(), via: via.into(), name: Some(entry_name(text(cmd, "name"))) });
        self.st.invited.insert(peer.device_id.clone(), Invited { peer, via: via.into() });
        Ok(())
    }

    // MARK: removing

    /// Signs the removal with a new box key, and signs again the settings the device had set.
    fn take_off(&mut self, device: &Device) -> Result<(), Fault> {
        let epoch = self.list()?.next_epoch();
        let key = self.new_box_key();
        let target = device.target();
        self.entry(Fields::Remove { target, key: Some(NewKey::new(epoch, &key)) })?;
        self.sign_again(&[target])
    }

    /// The settings of devices that are gone, as last held here, now signed by this device.
    fn sign_again(&mut self, gone: &[Id]) -> Result<(), Fault> {
        let me = self.on()?;
        let list = self.list.as_ref().ok_or(Fault::Off)?;
        let theirs: Vec<(String, Record)> = self
            .st
            .settings
            .iter()
            .filter_map(|(k, v)| data::record(v).map(|r| (k.clone(), r)))
            .filter(|(_, r)| r.by().and_then(|by| list.added(&by)).is_some_and(|d| gone.contains(&d.target())))
            .collect();
        let first = list.first;
        for (key, r) in theirs {
            let io = &mut *self.io;
            let new = Record::sign(&first, &me.entry, &key, r.value, r.changed_at, r.version + 1, |d| io.sign(d));
            self.st.settings.insert(key.clone(), json!(new));
            self.settings_changed.push(key);
        }
        Ok(())
    }

    fn remove(&mut self, device_id: &str) -> Result<(), Fault> {
        self.on()?;
        let id = uuid_bytes(device_id).ok_or(Fault::Invalid)?;
        if device_id.eq_ignore_ascii_case(&self.me.device_id) {
            return Err(Fault::Invalid);
        }
        let view = self.view();
        let there: Vec<Device> = view.members.iter().chain(&view.waiting).map(|m| m.device.clone()).chain(view.clashing).filter(|d| d.id == id).collect();
        if there.is_empty() {
            return Err(Fault::UnknownDevice);
        }
        for device in there {
            self.take_off(&device)?;
        }
        self.st.joins.remove(&device_id.to_ascii_lowercase());
        Ok(())
    }

    fn forget(&mut self, device_id: &str) -> Result<(), Fault> {
        let id = uuid_bytes(device_id).ok_or(Fault::Invalid)?;
        for m in self.view().members.iter().filter(|m| m.device.id == id) {
            let t = id_text(&m.device.target());
            if !self.st.forgotten.contains(&t) {
                self.st.forgotten.push(t);
            }
        }
        self.st.joins.remove(&device_id.to_ascii_lowercase());
        Ok(())
    }

    fn leave(&mut self) -> Result<(), Fault> {
        if self.on().is_ok() {
            // Without a new key: whoever stays makes one this device never sees.
            let others = self.others();
            if !others.is_empty() {
                self.entry(Fields::Remove { target: self.my_target(), key: None })?;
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
        let me = self.my_target();
        self.view().members.iter().filter(|m| m.device.target() != me && Some(m.device.target()) != self.from).map(|m| uuid_text(&m.device.id)).collect()
    }

    // MARK: restoring with the recovery key

    fn restore(&mut self, cmd: &Value) -> Result<(), Fault> {
        let old = RecoveryKey::read(text(cmd, "recoveryKey"))?.keys();
        let (clean, accept) = (cmd["clean"] == true, cmd["accept"] == true);
        let mut contents = match cmd["box"].as_str() {
            Some(b) => locked::open(&b64::url_decode(b).ok_or(Fault::Invalid)?, &old, &[]).map(Some).map_err(|e| if e == Fault::NotListed { Fault::WrongKey } else { e })?,
            // A listed device can start clean from what it holds itself.
            None if clean && self.list.is_some() => None,
            None => return Err(Fault::Invalid),
        };
        let mut list = match &contents {
            Some(c) => {
                let list = List::anchor(&c.list).map_err(|e| if e == Fault::Newer { e } else { Fault::CannotOpen })?;
                named_key(&list.view(), &c.key)?;
                match self.list.clone().filter(|l| l.first == list.first) {
                    // What this device knows still counts: the box may be an old one.
                    Some(mut ours) => {
                        ours.merge(&c.list)?;
                        ours
                    }
                    None => list,
                }
            }
            None => self.list.clone().ok_or(Fault::Off)?,
        };
        let view = list.view();
        let set = view.recovery.iter().find(|r| r.keys.sign == old.sign_public()).map(|r| r.entry).ok_or(Fault::WrongKey)?;
        let all: Vec<Value> = view.members.iter().map(|m| member_json(m, &view)).collect();
        self.reply.insert("devices".into(), json!(all));
        self.reply.insert("lastChange".into(), json!(view.last_change));
        if !accept {
            return Ok(());
        }
        if !clean {
            self.free()?;
        }
        let (settings, own) = (std::mem::take(&mut self.st.settings), std::mem::take(&mut self.st.own));
        let (mut held, tailscale) = (self.held(), self.st.tailscale);
        self.wipe(Mode::On);
        (self.st.account, self.st.tailscale, self.st.settings, self.st.own) = (true, tailscale, settings, own);
        let keys = self.seed()?;
        let device = self.my_device(&keys)?;
        let sign = |d: &[u8]| old.sign.sign(d).as_ref().to_vec();
        let (settings, own) = contents.as_mut().map(|c| (c.settings.take(), c.own.take())).unwrap_or_default();
        // Judged by the list as it was: a clean one lists none of the devices that signed these.
        data::merge_settings(&mut self.st.settings, &settings, &list.first, &view, self.now);
        merge_own(&mut self.st.own, &own, &view, self.now);
        let first = list.first;
        if clean {
            let new = RecoveryKey::new(self.io);
            let mut random = [0u8; 16];
            self.io.random(&mut random);
            let key = self.new_box_key();
            let me = device.target();
            let fields = Fields::Reset { device, random, key: NewKey::new(list.next_epoch(), &key), recovery: recovery::public(&new.keys()) };
            let entry = list.reset(set, self.now, fields, sign)?;
            for d in view.members.iter().chain(&view.waiting).map(|m| &m.device).chain(&view.removed).filter(|d| d.target() != me) {
                self.st.dropped.push(Peer::of(d));
            }
            // Everybody is off the list, so every value is signed again by the one that is on it.
            for (key, r) in self.st.settings.clone().into_iter().filter_map(|(k, v)| data::record(&v).map(|r| (k, r))) {
                let io = &mut *self.io;
                let r = Record::sign(&first, &entry, &key, r.value, r.changed_at, r.version + 1, |d| io.sign(d));
                self.st.settings.insert(key, json!(r));
            }
            self.st.recovery_unsaved = true;
            self.reply.insert("recoveryKey".into(), json!(new.text()));
        } else {
            if let Some(c) = &contents {
                held.insert(0, c.key);
            }
            for key in held.into_iter().rev() {
                self.hold(key);
            }
            for d in view.members.iter().chain(&view.waiting).map(|m| &m.device).filter(|d| d.id == device.id) {
                // This device is still on it under its old keys. Only a listed device takes one off.
                if d.key != device.key {
                    return Err(Fault::RemoveFirst);
                }
            }
            list.append(Signer::Recovery(set), self.now, Fields::Add { device, via: Via::Recovery }, sign)?;
            self.st.unconfirmed = true;
        }
        self.list = Some(list);
        self.tidy()?;
        // The service knows the recovery key's writer, not this device yet. A first box is signed by who is in it.
        let previous = cmd["revision"].as_str().map(str::to_string);
        self.st.server = previous.clone().map(|revision| Server { revision, ..Server::default() });
        let writer = if previous.is_some() { &old.write } else { &keys.write };
        self.write_box(writer)
    }

    // MARK: the box

    fn write_box(&mut self, writer: &ring::signature::Ed25519KeyPair) -> Result<(), Fault> {
        use ring::signature::KeyPair;
        self.on()?;
        let view = self.view();
        let key = self.box_key(&view).ok_or(Fault::NoKey)?;
        let list = self.list.as_ref().ok_or(Fault::Off)?;
        let extra: Vec<(u8, Vec<u8>)> = self.st.extra.iter().filter_map(|(t, b)| Some((*t, b64::url_decode(b)?))).collect();
        let bytes = locked::lock(&view, &key, &list.encode(), &self.st.settings, &self.st.own, &extra, self.io)?;
        let mut writers: Vec<String> = view.members.iter().map(|m| b64::url_encode(&m.device.write)).collect();
        if writers.len() > MAX_DEVICES {
            return Err(Fault::TooMany);
        }
        // The service keeps one recovery writer: the older key. A new one that is not settled goes with the devices.
        let mut recovery: Vec<&list::Recovery> = view.recovery.iter().collect();
        recovery.sort_by_key(|r| (r.unsettled, r.entry));
        let first = recovery.first().map(|r| b64::url_encode(&r.keys.write));
        for r in recovery.iter().skip(1).take(MAX_DEVICES - writers.len()) {
            writers.push(b64::url_encode(&r.keys.write));
        }
        writers.sort_unstable();
        writers.dedup();
        let previous = self.st.server.as_ref().map(|s| s.revision.clone());
        let body = json!({"previous": previous, "box": b64::url_encode(&bytes), "writers": writers, "recoveryWriter": first}).to_string();
        let signature = writer.sign(&[&b"bridgey-accounts-write-v1\n"[..], body.as_bytes()].concat());
        self.reply.insert("write".into(), json!({"body": body, "writer": b64::url_encode(writer.public_key().as_ref()), "signature": b64::url_encode(signature.as_ref())}));
        self.st.writing = Some(Server { revision: String::new(), heads: heads_text(list), data: data::digest(&self.st.settings, &self.st.own) });
        Ok(())
    }

    fn box_write(&mut self) -> Result<(), Fault> {
        self.on()?;
        if !self.st.account {
            return Err(Fault::Off);
        }
        // Never locked with a key a removed device may hold.
        self.tidy()?;
        let keys = self.keys()?;
        self.write_box(&keys.write)
    }

    fn box_wrote(&mut self, cmd: &Value) -> Result<(), Fault> {
        let revision = text(cmd, "revision");
        let writing = self.st.writing.take().filter(|_| !revision.is_empty()).ok_or(Fault::Invalid)?;
        self.st.server = Some(Server { revision: revision.into(), ..writing });
        Ok(())
    }

    fn box_read(&mut self, cmd: &Value) -> Result<(), Fault> {
        self.on()?;
        let bytes = b64::url_decode(text(cmd, "box")).ok_or(Fault::Invalid)?;
        let revision = text(cmd, "revision");
        let c: Contents = locked::open(&bytes, &self.keys()?, &self.held())?;
        let theirs = List::anchor(&c.list).map_err(|e| if e == Fault::Newer { e } else { Fault::CannotOpen })?;
        // A key somebody wrapped is only a box key if the signed list inside says so.
        named_key(&theirs.view(), &c.key)?;
        let before = self.st.server.take();
        let relation = self.list()?.merge(&c.list)?;
        if matches!(relation, Relation::Ahead | Relation::Both) {
            self.list_changed = true;
        }
        let started_again = |list: &List| list.view().members.is_empty();
        let rolled_back = before.as_ref().is_some_and(|s| s.revision != revision && !started_again(&theirs) && s.heads.iter().filter_map(|h| id_read(h)).any(|h| self.list.as_ref().is_some_and(|l| l.has(&h)) && !theirs.has(&h)));
        let view = self.view();
        let mut seen = (Settings::new(), Owns::new());
        // Under an older key a removed device could have written these.
        if view.key.is_some_and(|k| k.id == key_id(&c.key)) {
            self.hold(c.key);
            let first = theirs.first;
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
        self.st.server = Some(Server { revision: revision.into(), heads: heads_text(&theirs), data });
        self.reply.insert("relation".into(), json!(relation.as_str()));
        self.reply.insert("rolledBack".into(), json!(rolled_back));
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
            if view.member(&peer.target()?).is_some() {
                let body = self.list_message(&view);
                self.message(&peer.device_id, "account.list", body);
            } else if let Some(p) = self.st.invited.get(&peer.device_id).filter(|i| i.peer == peer) {
                let (to, via) = (p.peer.device_id.clone(), p.via.clone());
                self.message(&to, "account.invite", json!({"version": 1, "via": via}));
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
        self.from = Some(peer.target()?);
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
        let target = peer.target()?;
        if view.members.iter().chain(&view.waiting).any(|d| d.device.target() == target && d.device.seal == seal && d.device.write == write) {
            self.introduce(&peer.device_id, &target);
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
        if self.free().is_ok() && self.st.mode != Mode::Joining {
            self.st.invited.insert(peer.device_id.clone(), Invited { peer: peer.clone(), via: via.into() });
            self.news.push(json!({"what": "invited", "deviceId": peer.device_id, "via": via}));
        }
        Ok(())
    }

    fn on_list(&mut self, peer: Peer, m: &Value) -> Result<(), Fault> {
        let entries = match m["entries"].as_str() {
            Some(e) => Some(b64::url_decode(e).ok_or(Fault::Invalid)?),
            None => None,
        };
        if self.guide(&peer) {
            let Some(blob) = entries else { return Ok(()) };
            return self.first_list(&peer, &blob, text(m, "data"));
        }
        let target = peer.target()?;
        self.on()?;
        if self.view().member(&target).is_none() {
            return Err(Fault::UnknownDevice);
        }
        if text(m, "list") != id_text(&self.list()?.first) {
            return Err(Fault::OtherList);
        }
        self.st.unconfirmed = false;
        let heads: Vec<&str> = m["heads"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if let Some(blob) = &entries {
            let relation = self.list()?.merge(blob)?;
            // Before answering, so that the answer has what this device signs because of what just came.
            let tidied = self.on().is_ok() && self.tidy()?;
            self.reply.insert("relation".into(), json!(relation.as_str()));
            if matches!(relation, Relation::Ahead | Relation::Both) {
                self.list_changed = true;
            }
            // Once: an answer is never answered with the list again, or two devices could go on for ever.
            if tidied || matches!(relation, Relation::Behind | Relation::Both) && m["answer"] != true {
                self.send_list(&peer.device_id, true);
            }
        } else if heads != heads_text(self.list()?) {
            self.send_list(&peer.device_id, false);
        }
        let view = self.view();
        if view.member(&target).is_none() {
            return Ok(());
        }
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
        let theirs = m["key"].as_str();
        if !holding && theirs != view.key.map(|k| id_text(&k.id)).as_deref() {
            self.send_key(&peer.device_id);
        }
        // This device lacks the key: say so to the one that is here.
        if entries.is_some() && self.box_key(&view).is_none() {
            let body = self.list_message(&view);
            self.message(&peer.device_id, "account.list", body);
        }
        Ok(())
    }

    /// The list a joining device starts from. The sender is the device whose code a person compared, or one it named.
    fn first_list(&mut self, peer: &Peer, blob: &[u8], data: &str) -> Result<(), Fault> {
        let list = List::anchor(blob)?;
        let view = list.view();
        let me = self.my_device(&self.keys()?)?;
        let mine = view.member(&me.target()).filter(|m| m.device.seal == me.seal && m.device.write == me.write);
        if view.member(&peer.target()?).is_none() || mine.is_none() {
            return Err(Fault::NotListed);
        }
        self.st.account |= !view.recovery.is_empty();
        self.list = Some(list);
        self.st.mode = Mode::On;
        (self.st.expect, self.st.helpers, self.st.invited) = (None, vec![], BTreeMap::new());
        self.st.pending = data != data::digest(&Settings::new(), &Owns::new());
        self.news.push(json!({"what": "joined", "scope": "all", "waiting": false}));
        // The one that approved it may only be passing the list on after another computer's check. Ask for the rest.
        let body = self.list_message(&view);
        self.message(&peer.device_id, "account.list", body);
        Ok(())
    }

    fn on_key(&mut self, peer: Peer, m: &Value) -> Result<(), Fault> {
        self.on()?;
        let view = self.view();
        if view.member(&peer.target()?).is_none() {
            return Err(Fault::UnknownDevice);
        }
        let key = array32(text(m, "key"))?;
        // Only the key the signed list names, whoever sends it.
        if view.key.is_some_and(|k| k.id == key_id(&key)) {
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
            let record = Record::sign(&first, &me.entry, key, value.clone(), at, version, |d| io.sign(d));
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
        let device = id_read(text(cmd, "entry")).and_then(|e| view.listed_by(&e));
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
        let other = view.members.iter().find(|m| m.device.id == id && m.entry != me.entry).ok_or(Fault::UnknownDevice)?;
        let secret = self.keys()?.pair_secret(&other.device.seal, (&self.me.device_id, &uuid_text(&id))).ok_or(Fault::Invalid)?;
        self.reply.insert("pairSecret".into(), json!(b64::std_encode(&secret)));
        Ok(())
    }

    fn own_put(&mut self, cmd: &Value) -> Result<(), Fault> {
        self.on()?;
        let json = data::own_json(&cmd["data"])?;
        let target = self.my_target();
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
            let Some(d) = r.by().and_then(|by| view.listed_by(&by)) else { continue };
            settings.insert(key.clone(), json!({"value": r.value, "changedAt": r.changed_at, "version": r.version, "deviceId": uuid_text(&d.id)}));
        }
        let mut own = Map::new();
        for m in &view.members {
            if let Some(o) = self.st.own.get(&id_text(&m.device.target())) {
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

    /// What a listed device does by itself: a new box key when the present one may be known to a device that is gone, and
    /// the end of an older recovery key once its notice has been up long enough.
    /// True when it signed something.
    fn tidy(&mut self) -> Result<bool, Fault> {
        if self.on().is_err() {
            return Ok(false);
        }
        let before = self.list()?.len();
        let me = self.my_target();
        let view = self.view();
        let others: Vec<&list::Recovery> = view.recovery.iter().filter(|r| r.unsettled && r.by != Some(me)).collect();
        self.st.notices.retain(|e, _| others.iter().any(|r| id_text(&r.entry) == *e));
        for r in others {
            let seen = self.st.notices.entry(id_text(&r.entry)).or_insert(self.now);
            // A clock that went back starts the wait again; it never shortens it.
            *seen = (*seen).min(self.now);
            if self.now - *seen >= NOTICE_MS {
                self.st.notices.remove(&id_text(&r.entry));
                self.entry(Fields::Settle { recovery: r.entry })?;
            }
        }
        if !self.view().key_clean {
            let epoch = self.list()?.next_epoch();
            let key = self.new_box_key();
            self.entry(Fields::Key { key: NewKey::new(epoch, &key) })?;
            let left = self.list()?.left();
            self.sign_again(&left)?;
        }
        Ok(self.list()?.len() > before)
    }

    fn settle(&mut self, mode: Mode, was: &View) -> Result<(), Fault> {
        let me = self.my_target();
        if self.st.mode == Mode::On && self.list.as_ref().is_some_and(|l| l.view().member(&me).is_none()) {
            // Somebody took this device off, or started the list again without it.
            let now_listed = self.view().members;
            let reset = now_listed.iter().any(|m| m.via.is_none() && !was.members.iter().any(|w| w.entry == m.entry));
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
        // Whoever added the account: the list has a recovery key, so it goes into a box. Being signed in is the app's matter.
        self.st.account |= !view.recovery.is_empty();
        let first = self.list()?.first;
        // What a device that is gone signed stops counting, here as everywhere.
        let now = self.now;
        self.st.settings.retain(|k, v| data::record(v).is_none_or(|r| r.counts(k, &first, &view, now).is_some()));
        self.st.own.retain(|t, _| view.members.iter().any(|m| id_text(&m.device.target()) == *t));
        let settings: Vec<String> = dedup(&self.settings_changed).into_iter().filter(|k| self.st.settings.contains_key(k)).collect();
        let own: Vec<String> = dedup(&self.own_changed).into_iter().filter(|k| self.st.own.contains_key(k)).collect();
        if mode == Mode::On {
            for to in self.others() {
                if self.list_changed && !self.send.iter().any(|s| s["to"] == to.as_str() && s["plaintext"].as_str().is_some_and(|p| p.contains("\"entries\":"))) {
                    self.send_list(&to, true);
                    if was.key != view.key {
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
            if let Some(m) = view.members.iter().find(|m| id_text(&m.device.target()) == *name) {
                self.news.push(json!({"what": "own", "deviceId": uuid_text(&m.device.id)}));
            }
        }
        Ok(())
    }

    fn tell(&mut self, was: &View, view: &View) {
        let here = self.from.is_none() && !self.reply.contains_key("relation");
        let by = |t: &Option<Id>| t.and_then(|t| view.members.iter().chain(&was.members).find(|m| m.device.target() == t)).map(|m| uuid_text(&m.device.id));
        for m in view.members.iter().filter(|m| was.member(&m.device.target()).is_none()) {
            self.news.push(json!({"what": "added", "deviceId": uuid_text(&m.device.id), "name": m.device.name, "entry": id_text(&m.entry), "by": by(&m.by), "here": here}));
        }
        for m in was.members.iter().filter(|m| view.member(&m.device.target()).is_none()) {
            self.news.push(json!({"what": "removed", "deviceId": uuid_text(&m.device.id), "name": m.device.name, "entry": id_text(&m.entry), "here": here}));
        }
        for r in view.recovery.iter().filter(|r| !was.recovery.iter().any(|w| w.entry == r.entry) && !here) {
            self.news.push(json!({"what": "recovery_changed", "by": by(&r.by), "endsAt": r.unsettled.then(|| self.now + NOTICE_MS)}));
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
        let write = list.is_some_and(|l| self.st.account && self.st.server.as_ref().is_none_or(|s| s.heads != heads_text(l) || s.data != data::digest(&self.st.settings, &self.st.own)));
        let notice = view.recovery.iter().filter_map(|r| Some((r, self.st.notices.get(&id_text(&r.entry))?))).map(|(r, seen)| {
            let by = view.members.iter().find(|m| Some(m.device.target()) == r.by);
            json!({"by": by.map(|m| json!({"deviceId": uuid_text(&m.device.id), "name": m.device.name})), "endsAt": seen + NOTICE_MS})
        });
        json!({
            "state": self.st.mode,
            "list": list.map(|l| id_text(&l.first)),
            "via": via,
            "devices": view.members.len(),
            "lastChange": view.last_change,
            "recovery": if view.recovery.is_empty() { "none" } else if self.st.recovery_unsaved { "unsaved" } else { "set" },
            "recoveryNotice": notice.min_by_key(|n| n["endsAt"].as_u64()),
            "unconfirmed": self.st.unconfirmed,
            "keyMissing": list.is_some() && self.box_key(view).is_none(),
            "write": write,
        })
    }

    fn trust(&self, view: &View) -> Value {
        let me = self.my_target();
        let forgotten = |d: &Device| self.st.forgotten.contains(&id_text(&d.target()));
        let members: Vec<Value> = view
            .members
            .iter()
            .filter(|m| !forgotten(&m.device))
            .map(|m| {
                let mut v = member_json(m, view);
                v["self"] = json!(m.device.target() == me);
                v
            })
            .collect();
        // The devices to take `account.*` from and nothing else. On a computer: those it can check. On the new device: who can.
        let waiting: Vec<Value> = match self.st.mode {
            Mode::On if self.platform.computer() => view
                .waiting
                .iter()
                .map(|m| {
                    let mut v = device_json(&m.device);
                    // What its Tailscale has to call it (`tailscale.check`).
                    v["platform"] = json!(m.device.platform.as_str());
                    v
                })
                .collect(),
            Mode::Waiting => self.st.helpers.iter().map(|h| json!(h)).collect(),
            _ => vec![],
        };
        let listed = |p: &Peer| view.members.iter().any(|m| Peer::of(&m.device) == *p);
        let removal = |d: &Device| self.list.as_ref().map(|l| id_text(&l.removal(&d.target()))).unwrap_or_default();
        let gone = view.removed.iter().filter(|d| d.target() != me).map(|d| (d, removal(d))).filter(|(d, r)| self.st.repaired.get(&id_text(&d.target())) != Some(r)).map(|(d, r)| {
            let mut v = device_json(d);
            v["removal"] = json!(r);
            v
        });
        // Left behind by a clean list: that list is the removal.
        let first = self.list.as_ref().map(|l| id_text(&l.first)).unwrap_or_default();
        let dropped = self.st.dropped.iter().filter(|p| !listed(p)).map(|p| json!({"deviceId": p.device_id, "key": p.key, "removal": first}));
        let removed: Vec<Value> = gone.chain(dropped).collect();
        json!({"members": members, "waiting": waiting, "removed": removed})
    }
}

fn dedup(keys: &[String]) -> Vec<String> {
    let mut keys = keys.to_vec();
    keys.sort_unstable();
    keys.dedup();
    keys
}

fn named_key(view: &View, key: &[u8; 32]) -> Result<(), Fault> {
    view.key.filter(|k| k.id == key_id(key)).map(|_| ()).ok_or(Fault::CannotOpen)
}

fn merge_own(ours: &mut Owns, theirs: &Value, view: &View, now: u64) -> Vec<String> {
    let before = ours.clone();
    data::merge_own(ours, theirs, |t| view.member(t).map(|m| m.device.key), now);
    ours.iter().filter(|(k, v)| before.get(*k) != Some(v)).map(|(k, _)| k.clone()).collect()
}

fn member_json(m: &Member, view: &View) -> Value {
    let by = m.by.and_then(|t| view.members.iter().map(|m| &m.device).chain(&view.removed).find(|d| d.target() == t)).map(|d| uuid_text(&d.id));
    let via = match m.via {
        None => "start",
        Some(Via::Account) => "account",
        Some(Via::Tailscale) => "tailscale",
        Some(Via::Recovery) => "recovery",
    };
    json!({
        "deviceId": uuid_text(&m.device.id), "key": b64::std_encode(&m.device.key), "platform": m.device.platform.as_str(), "name": m.device.name,
        "entry": id_text(&m.entry), "addedAt": m.at, "addedBy": by, "via": via,
    })
}
