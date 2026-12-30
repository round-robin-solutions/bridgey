//! Optional accounts and Continue with Tailscale (`account_draft1`, docs/session-client.md "Accounts"): the shared rules
//! (`bridgey_connect_proto::account`) on this device's stored state, and what they need around them here. This file keeps
//! the state, signs with the identity key, makes the paired devices match the list, carries `account.*` between devices and
//! asks this computer's Tailscale. It decides nothing about trust: the rules do, and Tailscale only for a check.
//!
//! The host asks for the screen lock, talks to the box service and shows the screens.

use crate::client::{Client, Inner, DEFAULT_PORT};
use crate::events::Event;
use crate::phone::{self, Area, Incoming};
use crate::trust::TrustedDevice;
use bridgey_connect_proto::account::engine::{self, Me};
use bridgey_connect_proto::account::{Io, FEATURE, HELD, MAX_MESSAGE};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const STORAGE_KEY: &str = "account";
/// The one kind a device takes that has not turned accounts on.
pub const INVITE: &str = "account.invite";
pub(crate) const KINDS: [&str; 5] = [INVITE, "account.join", "account.joined", "account.list", "account.key"];
/// A yes given with the code waits this long for the new device's request.
const YES_WAITS: Duration = Duration::from_secs(120);
/// How often a computer looks for the person's devices on Tailscale, and the host for a request at the service.
const TICK: Duration = Duration::from_secs(60);
const LOOK_EVERY: u32 = 5;
/// Ops the host may not send: they speak for a session or for another device, which only this file can.
const INTERNAL: [&str; 6] = ["paired", "join.paired", "vouched", "connected", "receive", "forget"];

#[derive(Default)]
pub(crate) struct State {
    /// This build has accounts (`ACCOUNTS_ENABLED`). Without them nothing here is read, stored, timed, sent or answered.
    on: bool,
    /// Held through one whole command, from reading the state to applying what it says, so two never cross. Taken before
    /// the client's other locks and never while holding one.
    turn: Mutex<()>,
    stored: Mutex<Option<String>>,
    /// `account_draft1` is shown: on a list, joining, waiting, or trusted by one device.
    shows: AtomicBool,
    mode: Mutex<String>,
    status: Mutex<Value>,
    /// Paired with a code in this run: a link's restrictions do not stop these from asking.
    fresh: Mutex<HashSet<String>>,
    /// The session each device was last greeted on.
    greeted: Mutex<HashMap<String, u64>>,
    /// The session each device had when it was dropped. It is ending, so nothing can be answered on it.
    ending: Mutex<HashMap<String, u64>>,
    yes: Mutex<HashMap<String, (Value, Instant)>>,
    checking: Mutex<HashSet<String>>,
    /// Devices this computer could check, and the kind the list says each is.
    waits: Mutex<Vec<(String, String)>>,
    /// Sessions opened over Tailscale only to see who is there. They never become the device's session.
    probes: Mutex<HashSet<u64>>,
    /// What the host has been told and is told again only when it changes: a device's other key, and why Tailscale did not
    /// confirm one, with the session and time of that look.
    differs: Mutex<HashMap<String, String>>,
    refused: Mutex<HashMap<String, (u64, Instant, &'static str)>>,
    /// What the last look over Tailscale found, so the host hears of a change and not of every look.
    found: Mutex<Value>,
    /// What settings sync was last told about the list: nothing yet, or that this device is on none.
    settings: Mutex<Option<Option<crate::settings_sync::ListData>>>,
    /// A restore whose box the service has not taken yet. Nothing of it is kept until it has.
    restoring: Mutex<Option<String>>,
}

impl State {
    pub(crate) fn new(on: bool) -> State {
        State { on, ..State::default() }
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn incoming(kind: &str) -> Option<Incoming> {
    let kind = KINDS.into_iter().find(|k| *k == kind)?;
    Some(Incoming { area: Area::Account, kind, feature: FEATURE, max: MAX_MESSAGE, with_message_id: false })
}

struct Keys<'a>(&'a crate::crypto::SigningKey);

impl Io for Keys<'_> {
    fn random(&mut self, out: &mut [u8]) {
        for chunk in out.chunks_mut(32) {
            chunk.copy_from_slice(&crate::crypto::random::<32>()[..chunk.len()]);
        }
    }
    fn sign(&mut self, data: &[u8]) -> Vec<u8> {
        self.0.sign(data)
    }
}

impl Client {
    /// The ops of docs/session-client.md "Accounts" (`bridgey_phone` with area 10 and an empty device ID).
    pub fn account(&self, op: &Value) -> Value {
        if self.inner().check().is_err() {
            return phone::error("stopped");
        }
        command(self.inner(), op)
    }
}

pub(crate) fn command(inner: &Inner, op: &Value) -> Value {
    if !inner.account.on {
        return phone::error("unavailable");
    }
    let name = phone::op(op).unwrap_or_default();
    if INTERNAL.contains(&name) {
        return phone::error("invalid");
    }
    if name == "tailscale" {
        inner.arc().account_look(true);
        return phone::ok(json!({}));
    }
    let mut op = op.clone();
    // The host names a device by its ID. Its key, name and kind are what this device knows of it, never the host's word.
    if matches!(name, "approve" | "decline" | "invite.paired" | "invite.answer") {
        let id = op["deviceId"].as_str().unwrap_or_default().to_ascii_lowercase();
        let Some(d) = inner.account_device(&id).filter(|d| !d.waiting()) else { return phone::error("unknown_device") };
        op["device"] = json!({"deviceId": d.device_id, "key": d.identity_key});
        op["name"] = json!(d.name);
        op["restricted"] = json!(!inner.account_eligible(&d));
        if let Some(platform) = &d.platform {
            op["platform"] = json!(platform);
        }
        if let Some(o) = op.as_object_mut() {
            o.remove("vouched");
        }
        if name == "decline" {
            inner.account.yes.lock().unwrap().remove(&id);
        }
        if name == "approve" && op["unlocked"] == true && op["restricted"] == false {
            // The yes may come before the request: the code is confirmed first and the request follows on the session.
            let reply = inner.account_run(&op);
            if reply["error"] == "unknown_device" {
                inner.account.yes.lock().unwrap().insert(id, (op, Instant::now()));
                return phone::ok(json!({"queued": true}));
            }
            inner.account_approved(&id, &op, &reply);
            return reply;
        }
    }
    if name == "own.put" && op["data"].is_object() && op["data"]["keeps"].is_null() {
        // The host's own part. What this device keeps different is settings sync's, and stays.
        let keeps = inner.account_own()["keeps"].clone();
        if keeps.is_object() {
            op["data"]["keeps"] = keeps;
        }
    }
    match name {
        "restore" if op["accept"] == true => return inner.account_restore(&op),
        "restore.cancel" => {
            *inner.account.restoring.lock().unwrap() = None;
            return phone::ok(json!({}));
        }
        "box.wrote" => {
            // The service has the restored box: now it is this device's.
            if let Some(state) = inner.account.restoring.lock().unwrap().take() {
                return inner.account_run_on(&op, Some(state));
            }
        }
        "box.read" => {
            let reply = inner.account_run(&op);
            // The box there is not this list's any more: somebody deleted it and made another, or this device came off.
            if let Some(why) = reply["error"].as_str().filter(|e| matches!(*e, "not_listed" | "other_list" | "cannot_open")) {
                phone::emit(inner, Area::Account, "", "box_lost", 0, json!({"why": why}));
            }
            return reply;
        }
        "start" | "join.start" => *inner.account.restoring.lock().unwrap() = None,
        _ => {}
    }
    inner.account_run(&op)
}

/// An `account.*` message, opened by the session.
pub(crate) fn receive(inner: &Inner, device_id: &str, kind: &str, plain: &[u8]) {
    if !inner.account.on {
        return;
    }
    let Some(d) = inner.account_device(device_id) else { return };
    let Ok(text) = std::str::from_utf8(plain) else { return };
    // A server, or a device paired by a link that the person has given nothing, does not get to ask.
    if !d.waiting() && !inner.account_eligible(&d) {
        return;
    }
    let reply = inner.account_run(&json!({"op": "receive", "device": {"deviceId": d.device_id, "key": d.identity_key}, "kind": kind, "plaintext": text}));
    // Only what a person has to know about: two clean lists, or a list by a newer version of Bridgey.
    if let Some(why) = reply["error"].as_str().filter(|e| matches!(*e, "conflict" | "newer")) {
        phone::emit(inner, Area::Account, device_id, "conflict", 0, json!({"deviceId": device_id, "error": why}));
    }
}

impl Inner {
    pub(crate) fn account_start(&self) {
        if !self.account.on {
            return;
        }
        match self.storage.load(STORAGE_KEY) {
            Ok(bytes) => *self.account.stored.lock().unwrap() = bytes.and_then(|b| String::from_utf8(b).ok()),
            Err(e) => return self.emit(Event::Error { text: format!("account: {e}") }),
        }
        if self.account.stored.lock().unwrap().is_some() {
            self.account_run(&json!({"op": "status"}));
            self.account_ask_host_to_look();
        }
        let me = std::sync::Arc::downgrade(&self.arc());
        self.rt.spawn(async move {
            let mut ticks = 0u32;
            loop {
                tokio::time::sleep(TICK).await;
                let Some(inner) = me.upgrade() else { return };
                ticks = ticks.wrapping_add(1);
                if ticks.is_multiple_of(LOOK_EVERY) {
                    inner.account_ask_host_to_look();
                }
                // Once an hour: what is kept for a month ends here. Every minute while joining, which ends after ten.
                let joining = *inner.account.mode.lock().unwrap() == "joining";
                if (joining || ticks.is_multiple_of(60)) && inner.account_shows() {
                    inner.account_run(&json!({"op": "status"}));
                }
                inner.account_look(false);
                inner.account_check_waiting();
            }
        });
    }

    pub(crate) fn account_shows(&self) -> bool {
        self.account.shows.load(Ordering::Relaxed)
    }

    pub(crate) fn account_joining(&self) -> bool {
        *self.account.mode.lock().unwrap() == "joining"
    }

    fn account_device(&self, device_id: &str) -> Option<TrustedDevice> {
        self.trust.lock().unwrap().get(device_id).cloned()
    }

    /// One of the person's own devices, as far as this one knows: never a server, and not a device paired by a link that
    /// has been given nothing, unless a person compared its code just now or it is on the list.
    pub(crate) fn account_eligible(&self, d: &TrustedDevice) -> bool {
        !d.guest && d.platform.as_deref() != Some("cli") && (!d.by_invite() || d.usual_features || d.account.is_some() || self.account.fresh.lock().unwrap().contains(&d.device_id))
    }

    /// `account` in the snapshot.
    pub(crate) fn account_snapshot(&self) -> Value {
        self.account.status.lock().unwrap().clone()
    }

    /// Tells the host to look for a request to join at the service. Nothing is pushed (docs/session-client.md).
    pub(crate) fn account_ask_host_to_look(&self) {
        let status = self.account_snapshot();
        if status["state"] == "on" && status["via"].as_array().is_some_and(|v| v.iter().any(|v| v == "account")) {
            phone::emit(self, Area::Account, "", "look", 0, json!({}));
        }
    }

    fn account_rules(&self, state: Option<&str>, op: &Value) -> Value {
        let local = crate::session::Host::local(self);
        let me = Me { device_id: local.device_id.clone(), key: local.identity_public.clone(), platform: self.platform().into(), name: local.name() };
        engine::run(&me, state, now_ms(), op, &mut Keys(&local.identity))
    }

    /// Works a restore out and keeps it aside. `box.wrote` makes it real; anything else leaves this device as it was, so a
    /// refused or interrupted write is simply tried again from the start.
    fn account_restore(&self, op: &Value) -> Value {
        let _turn = self.account.turn.lock().unwrap();
        let before = self.account.stored.lock().unwrap().clone();
        let mut reply = self.account_rules(before.as_deref(), op);
        *self.account.restoring.lock().unwrap() = reply["state"].as_str().filter(|_| reply["ok"] == true).map(str::to_string);
        if let Some(o) = reply.as_object_mut() {
            for inner in ["state", "send", "news", "trust", "status"] {
                o.remove(inner);
            }
        }
        reply
    }

    /// One op: run the rules, keep the state, then do what they say.
    pub(crate) fn account_run(&self, op: &Value) -> Value {
        self.account_run_on(op, None)
    }

    /// The same, on `other` instead of the stored state.
    fn account_run_on(&self, op: &Value, other: Option<String>) -> Value {
        let turn = self.account.turn.lock().unwrap();
        // Asked under the lock: the device may have been dropped while this waited for it.
        if matches!(op["op"].as_str(), Some("receive" | "connected")) && !op["device"]["deviceId"].as_str().is_some_and(|id| self.account_hears(id)) {
            return phone::error("not_connected");
        }
        let before = other.or_else(|| self.account.stored.lock().unwrap().clone());
        let mut reply = self.account_rules(before.as_deref(), op);
        if reply["ok"] != true {
            return reply;
        }
        // First of all, or a crash could leave this device trusting what it does not remember.
        if let Some(state) = reply["state"].as_str().map(str::to_string) {
            if let Err(e) = self.storage.store(STORAGE_KEY, state.as_bytes()) {
                self.emit(Event::Error { text: format!("account: {e}") });
                return phone::error("storage");
            }
            *self.account.stored.lock().unwrap() = Some(state);
        }
        let shows = engine::shows(self.account.stored.lock().unwrap().as_deref());
        let flipped = self.account.shows.swap(shows, Ordering::Relaxed) != shows;
        // Before anyone is dropped: a device that leaves still says so.
        self.account_send(&reply["send"]);
        *self.account.mode.lock().unwrap() = reply["status"]["state"].as_str().unwrap_or("off").into();
        self.account_apply(&reply["trust"]);
        let news = reply["news"].as_array().cloned().unwrap_or_default();
        let status = reply["status"].clone();
        let was = std::mem::replace(&mut *self.account.status.lock().unwrap(), status.clone());
        // The host gets its answer, not the store's contents or what travelled between devices.
        if let Some(o) = reply.as_object_mut() {
            for inner in ["state", "send", "news"] {
                o.remove(inner);
            }
        }
        let settings = self.account_settings(&reply["trust"]);
        drop(turn);
        self.account_news(news);
        if let Some(settings) = settings {
            crate::settings_sync::list_changed(self, settings);
        }
        if was["state"] == "joining" && status["state"] != "joining" {
            // A question about one device's settings waited for this.
            phone::emit(self, Area::Settings, "", "question", 0, json!({}));
        }
        if status != was {
            phone::emit(self, Area::Account, "", "status", 0, status.clone());
            if status["write"] == true && was["write"] != true {
                phone::emit(self, Area::Account, "", "write", 0, json!({}));
            }
        }
        if flipped {
            self.account_shown();
        }
        reply
    }

    pub(crate) fn account_ending(&self, id: &str) {
        if let Some(handle) = self.connected_handle(id) {
            self.account.ending.lock().unwrap().insert(id.into(), handle.session);
        }
    }

    /// Whether an answer can still reach the device on the session it has. One that was dropped may have a last message under
    /// way: answering that would count as having told it that it is off the list, and it would not be let in again for an hour.
    fn account_hears(&self, id: &str) -> bool {
        self.connected_handle(id).is_some_and(|h| self.account.ending.lock().unwrap().get(id) != Some(&h.session))
    }

    /// What the list says about settings, when that is something else than settings sync was told before.
    fn account_settings(&self, trust: &Value) -> Option<Option<crate::settings_sync::ListData>> {
        let on = *self.account.mode.lock().unwrap() == "on";
        let state = self.account.stored.lock().unwrap().clone();
        let data = on.then(|| self.account_rules(state.as_deref(), &json!({"op": "data"})));
        if data.as_ref().is_some_and(|d| d["pending"] == true) {
            // Just joined: an empty list would look as if nobody had chosen anything, and this device's old choices would go to all.
            return None;
        }
        let now = data.map(|data| {
            let others = trust["members"].as_array().into_iter().flatten().filter(|m| m["self"] != true).filter_map(|m| Some((m["deviceId"].as_str()?.to_string(), m["name"].as_str()?.to_string())));
            crate::settings_sync::ListData::read(&data, others.collect())
        });
        let mut told = self.account.settings.lock().unwrap();
        if told.as_ref() == Some(&now) || (told.is_none() && now.is_none()) {
            return None;
        }
        *told = Some(now.clone());
        Some(now)
    }

    /// This device's own data as the list has it.
    fn account_own(&self) -> Value {
        let state = self.account.stored.lock().unwrap().clone();
        self.account_rules(state.as_deref(), &json!({"op": "data"}))["own"][self.device_id()].clone()
    }

    /// Settings the person changed here: signed and sent on.
    pub(crate) fn account_change(&self, values: serde_json::Map<String, Value>) {
        self.account_run(&json!({"op": "settings.put", "values": values}));
    }

    /// The settings this device keeps different, for the others to show. The rest of its own data stays.
    pub(crate) fn account_keeps(&self, keeps: serde_json::Map<String, Value>) {
        let mut own = self.account_own();
        if !own.is_object() {
            own = json!({});
        }
        if own["keeps"].as_object().map_or(keeps.is_empty(), |old| *old == keeps) {
            return;
        }
        own["keeps"] = Value::Object(keeps);
        self.account_run(&json!({"op": "own.put", "data": own}));
    }

    fn account_send(&self, messages: &Value) {
        for m in messages.as_array().into_iter().flatten() {
            let (Some(to), Some(kind), Some(plain)) = (m["to"].as_str(), KINDS.into_iter().find(|k| m["kind"] == *k), m["plaintext"].as_str()) else { continue };
            // Not connected, or it does not know accounts: the next time the two meet they compare lists again.
            let knows = kind == INVITE || self.remote_features(to).is_some_and(|f| f.get(FEATURE));
            if let Some(handle) = self.connected_handle(to).filter(|_| knows) {
                handle.send_encrypted(kind, plain.as_bytes().to_vec(), crate::crypto::uuid4());
            }
        }
    }

    /// Makes the pairing records match the list (docs/protocol.md "What a device does with the list"). It is the whole picture
    /// every time, so doing it twice changes nothing.
    fn account_apply(&self, trust: &Value) {
        let list = |key: &str| trust[key].as_array().cloned().unwrap_or_default();
        let peer = |v: &Value| Some((v["deviceId"].as_str()?.to_string(), v["key"].as_str()?.to_string()));
        for (id, key) in list("removed").iter().filter_map(peer) {
            // With this very key: a device paired again since then has another one.
            if self.account_device(&id).is_some_and(|d| d.identity_key == key && !d.waiting()) {
                self.drop_device(&id);
            }
        }
        let members: Vec<Value> = list("members").into_iter().filter(|m| m["self"] != true).collect();
        let waiting: Vec<(String, String, &str)> = list("waiting").iter().filter_map(|w| Some((peer(w)?, if w["why"] == "removed" { "removed" } else { "waiting" }))).map(|((id, key), mark)| (id, key, mark)).collect();
        *self.account.waits.lock().unwrap() = list("waiting").iter().filter_map(|w| Some((w["deviceId"].as_str()?.to_string(), w["platform"].as_str()?.to_string()))).collect();
        let named: HashSet<String> = members.iter().filter_map(peer).map(|(id, _)| id).collect();
        let marked: Vec<(String, String)> = self.trust.lock().unwrap().all().iter().filter_map(|d| Some((d.device_id.clone(), d.account.clone()?))).collect();
        for (id, mark) in marked.into_iter().filter(|(id, _)| !named.contains(id)) {
            // Told apart from a listed device: one that was asked to a new list is only that until it has said yes.
            if mark == "device" || waiting.iter().any(|(w, _, as_)| *w == id && *as_ == mark) {
                continue;
            }
            if mark == "code" {
                self.account_edit(&id, |d| d.account = None);
            } else {
                self.drop_device(&id);
            }
        }
        for m in &members {
            let Some((id, key)) = peer(m) else { continue };
            match self.account_device(&id) {
                Some(d) if d.identity_key != key => {
                    // A person confirmed that key with a code. A list does not replace it. Said once.
                    if self.account.differs.lock().unwrap().insert(id.clone(), key.clone()).as_ref() != Some(&key) {
                        phone::emit(self, Area::Account, &id, "key_differs", 0, json!({"deviceId": id, "name": d.name}));
                    }
                }
                // Here for a while only. When that ends it comes back as what the list says.
                Some(d) if d.guest => {}
                Some(d) if d.account_scope() == Some("all") => {
                    // The list made it, before it had heard from the device itself what it is called.
                    let name = crate::session::sanitized_name(m["name"].as_str());
                    if d.account.as_deref() == Some("list") && d.name != name {
                        self.account_edit(&id, |d| d.name = name.clone());
                        self.emit(Event::TrustChanged { device_id: id.clone(), name, trusted: true });
                    }
                }
                Some(d) => {
                    // Paired here before, or checked just now.
                    let checked = d.waiting();
                    let mark = if d.waiting() { "list" } else { "code" };
                    let new = d.waiting() || self.account.fresh.lock().unwrap().contains(&id);
                    self.account_edit(&id, |d| {
                        d.account = Some(mark.into());
                        own_device(d, new);
                    });
                    let name = if checked { crate::session::sanitized_name(m["name"].as_str()) } else { d.name.clone() };
                    if checked {
                        self.account_edit(&id, |d| (d.name, d.platform) = (name.clone(), m["platform"].as_str().map(str::to_string)));
                    }
                    self.account_listed(&id, &name);
                    if checked && self.connected_handle(&id).is_some() {
                        // Kept quiet while it waited.
                        self.emit(Event::Connected { device_id: id.clone(), name });
                    }
                }
                None => {
                    let mut d: TrustedDevice = serde_json::from_value(json!({
                        "deviceId": id, "name": crate::session::sanitized_name(m["name"].as_str()), "platform": m["platform"], "identityKey": key, "protocol": 2, "pairedAtMs": now_ms(), "account": "list",
                    }))
                    .expect("a record");
                    own_device(&mut d, true);
                    let name = d.name.clone();
                    self.account_put(d);
                    self.account_listed(&id, &name);
                }
            }
        }
        self.account.differs.lock().unwrap().retain(|id, key| members.iter().any(|m| m["deviceId"] == id.as_str() && m["key"] == key.as_str()) && self.account_device(id).is_some_and(|d| d.identity_key != *key));
        for (id, key, mark) in waiting {
            if self.account_device(&id).is_none() {
                let d = json!({"deviceId": id, "name": "", "identityKey": key, "protocol": 2, "pairedAtMs": now_ms(), "account": mark});
                self.account_put(serde_json::from_value(d).expect("a record"));
                self.ensure_loop(&id);
            }
        }
    }

    fn account_put(&self, d: TrustedDevice) {
        let mut trust = self.trust.lock().unwrap();
        trust.put(d);
        self.account_save(&trust);
    }

    fn account_edit(&self, id: &str, edit: impl FnOnce(&mut TrustedDevice)) {
        let mut trust = self.trust.lock().unwrap();
        if let Some(d) = trust.get_mut(id) {
            edit(d);
        }
        self.account_save(&trust);
    }

    fn account_save(&self, trust: &crate::trust::TrustStore) {
        if let Err(e) = trust.save(self.storage.as_ref()) {
            self.emit(Event::Error { text: format!("could not save trusted devices: {e}") });
        }
    }

    /// A device came onto the list: this one can find it away from home, and connects to it.
    fn account_listed(&self, id: &str, name: &str) {
        let has_secret = self.account_device(id).is_some_and(|d| d.pair_secret.is_some());
        if !has_secret {
            let state = self.account.stored.lock().unwrap().clone();
            let reply = self.account_rules(state.as_deref(), &json!({"op": "pair.secret", "deviceId": id}));
            if let Some(secret) = reply["pairSecret"].as_str() {
                self.account_edit(id, |d| d.pair_secret = Some(secret.into()));
            }
        }
        self.sync_peers();
        self.emit(Event::TrustChanged { device_id: id.into(), name: name.into(), trusted: true });
        self.send_policy(id);
        self.ensure_loop(id);
    }

    fn account_approved(&self, id: &str, op: &Value, reply: &Value) {
        if reply["ok"] != true {
            return;
        }
        if op["scope"] == "device" {
            self.account_only_here(id);
        }
        self.account_check_waiting();
    }

    /// Only this device: an ordinary pairing on both ends, with what every new device starts without.
    fn account_only_here(&self, id: &str) {
        self.account_edit(id, |d| {
            own_device(d, true);
            d.account = Some("device".into());
        });
        self.send_policy(id);
    }

    fn account_news(&self, news: Vec<Value>) {
        for n in news {
            let what = n["what"].as_str().unwrap_or_default().to_string();
            let id = n["deviceId"].as_str().unwrap_or_default().to_string();
            let mut detail = n.clone();
            if let Some(o) = detail.as_object_mut() {
                o.remove("what");
            }
            if matches!(what.as_str(), "join_request" | "invited") {
                if let Some(d) = self.account_device(&id) {
                    detail["name"] = json!(d.name);
                }
            }
            if what == "joined" && n["scope"] == "device" {
                self.account_only_here(&id);
            }
            if what == "join_request" {
                let yes = self.account.yes.lock().unwrap().remove(&id).filter(|(_, at)| at.elapsed() < YES_WAITS);
                if let Some((op, _)) = yes {
                    let reply = self.account_run(&op);
                    self.account_approved(&id, &op, &reply);
                    // The answer the host did not get when it gave the yes.
                    let mut detail = json!({"deviceId": id, "scope": op["scope"], "waiting": reply["waiting"] == true});
                    if let Some(e) = reply["error"].as_str() {
                        detail["error"] = json!(e);
                    }
                    phone::emit(self, Area::Account, &id, "approved", 0, detail);
                    continue;
                }
            }
            phone::emit(self, Area::Account, &id, &what, 0, detail);
        }
    }

    // MARK: sessions

    /// A person compared this device's code.
    /// Before the pairing is written down, or an old removal would take it away again.
    pub(crate) fn account_paired(&self, device_id: &str, key: &str) {
        if self.account.stored.lock().unwrap().is_some() {
            self.account_run(&json!({"op": "paired", "device": {"deviceId": device_id, "key": key}}));
        }
        self.account.fresh.lock().unwrap().insert(device_id.into());
        self.account.greeted.lock().unwrap().remove(device_id);
    }

    /// Both ends show accounts on this session: compare lists, or ask to join. Once for each session.
    pub(crate) fn account_ready(&self, device_id: &str) {
        let both = self.account_shows() && self.remote_features(device_id).is_some_and(|f| f.get(FEATURE));
        let invited = !both && self.account_shows();
        let Some(d) = self.account_device(device_id).filter(|d| (both || invited) && self.account_eligible(d)) else { return };
        let Some(session) = self.connected_handle(device_id).map(|h| h.session) else { return };
        if both && self.account.greeted.lock().unwrap().insert(device_id.into(), session) == Some(session) {
            return;
        }
        let device = json!({"deviceId": d.device_id, "key": d.identity_key});
        let joining = *self.account.mode.lock().unwrap() == "joining" && self.account.fresh.lock().unwrap().contains(device_id);
        self.account_run(&json!({"op": if both && joining { "join.paired" } else { "connected" }, "device": device}));
    }

    /// This device began or stopped showing accounts: every connected device hears it, and those that already did are met.
    fn account_shown(&self) {
        let connected = self.connected_ids();
        for id in &connected {
            self.send_policy(id);
        }
        if self.account_shows() {
            let me = self.arc();
            // Not from inside the command that turned it on.
            self.rt.spawn(async move {
                for id in connected {
                    me.account_ready(&id);
                }
            });
        }
    }

    // MARK: Tailscale

    /// For each device that waits for a check and is connected over Tailscale: ask this computer's Tailscale who is there.
    pub(crate) fn account_check_waiting(&self) {
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        for (id, platform) in self.account_waits() {
            let Some((remote, Some(local))) = self.session_addresses(&id) else { continue };
            let Some(session) = self.connected_handle(&id).map(|h| h.session) else { continue };
            // A connection is asked about once a minute, not after every op.
            if self.account.refused.lock().unwrap().get(&id).is_some_and(|(s, at, _)| *s == session && at.elapsed() < TICK / 2) {
                continue;
            }
            self.account_ask_tailscale(id, platform, session, remote, local);
        }
    }

    /// Asks about a connection whose other end has proved the waiting device's key, and signs the check.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn account_ask_tailscale(&self, id: String, platform: bridgey_connect_proto::account::entry::Platform, session: u64, remote: SocketAddr, local: SocketAddr) {
        // The local network says nothing about whose device it is; the minute's look finds the way over Tailscale.
        if !bridgey_connect_proto::tailnet::is_tailnet(remote.ip().to_canonical()) || !self.account.checking.lock().unwrap().insert(id.clone()) {
            return;
        }
        let Some(key) = self.account_device(&id).map(|d| d.identity_key) else { return };
        let me = self.arc();
        self.rt.spawn(async move {
            let vouched = crate::tailscale::check(remote, local, platform).await;
            me.account.checking.lock().unwrap().remove(&id);
            match vouched {
                Ok(_) => {
                    me.account_run(&json!({"op": "vouched", "device": {"deviceId": id, "key": key}}));
                    me.try_addresses(&id, &[SocketAddr::new(remote.ip(), DEFAULT_PORT)]);
                }
                Err(why) => {
                    let told = me.account.refused.lock().unwrap().insert(id.clone(), (session, Instant::now(), why.as_str()));
                    if told.is_none_or(|(_, _, before)| before != why.as_str()) {
                        phone::emit(&me, Area::Account, &id, "not_checked", 0, json!({"deviceId": id, "error": why.as_str()}));
                    }
                }
            }
        });
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    async fn account_probe(&self, id: &str, addr: SocketAddr) {
        let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(addr)).await else { return };
        let session = self.next_id();
        self.account.probes.lock().unwrap().insert(session);
        self.run_probe(session, stream, id);
        tokio::time::sleep(Duration::from_secs(10)).await;
        // It reached another device, or nobody.
        if self.account.probes.lock().unwrap().remove(&session) {
            self.close_unauthenticated(session);
        }
    }

    /// A session opened to see who is at a Tailscale address proved its key. True: it was one, and ends now.
    pub(crate) fn account_probed(&self, session: u64, id: &str, remote: SocketAddr, local: Option<SocketAddr>) -> bool {
        if !self.account.probes.lock().unwrap().remove(&session) {
            return false;
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        if let (Some((_, platform)), Some(local)) = (self.account_waits().into_iter().find(|(w, _)| w == id), local) {
            self.account_ask_tailscale(id.into(), platform, session, remote, local);
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let _ = (id, remote, local);
        true
    }

    /// The devices this computer could check, with the kind of device the signed list says each is.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn account_waits(&self) -> Vec<(String, bridgey_connect_proto::account::entry::Platform)> {
        use bridgey_connect_proto::account::entry::Platform;
        let waiting = self.account.waits.lock().unwrap().clone();
        waiting.into_iter().filter_map(|(id, platform)| Some((id, Platform::read(&platform)?))).collect()
    }

    /// The person's own devices on this computer's Tailscale: places to look, for a device that waits for a check and for
    /// one to pair with. `asked`: the host wants to know what Tailscale says now.
    fn account_look(&self, asked: bool) {
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            let tailscale = self.account_snapshot()["via"].as_array().is_some_and(|v| v.iter().any(|v| v == "tailscale"));
            if !asked && !(self.account_shows() && tailscale) {
                return;
            }
            let me = self.arc();
            self.rt.spawn(async move {
                let status = crate::tailscale::status_full().await;
                let why = if status.as_ref().is_ok_and(|s| s["BackendState"] == "Running") { None } else { Some(crate::tailscale::trouble().await) };
                let mut found = Vec::new();
                for (name, os, ips) in status.as_ref().map(bridgey_connect_proto::tailnet::own_devices).unwrap_or_default().into_iter().take(32) {
                    let Some(ip) = ips.iter().copied().min_by_key(IpAddr::is_ipv6) else { continue };
                    let addr = SocketAddr::new(ip, DEFAULT_PORT);
                    if !matches!(tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(addr)).await, Ok(Ok(_))) {
                        continue;
                    }
                    found.push((name, bridgey_platform(&os), addr));
                }
                let addrs: Vec<SocketAddr> = found.iter().map(|f| f.2).collect();
                // Whichever of them it is: a dial that reaches another device ends at its key.
                let checks = me.account_waits();
                if checks.is_empty() {
                    // This one waits: a computer that can check it is one of these.
                    for id in me.waiting_devices() {
                        // Nothing for one that is only told it is off.
                        me.try_addresses(&id, &addrs);
                    }
                }
                for (id, _) in checks {
                    // Beside any connection the two have on the local network, which goes on.
                    for addr in addrs.iter().copied() {
                        let (me, id) = (me.clone(), id.clone());
                        me.clone().rt.spawn(async move { me.account_probe(&id, addr).await });
                    }
                }
                let devices: Vec<Value> = found.iter().map(|(name, platform, addr)| json!({"name": name, "platform": platform, "host": addr.ip().to_string(), "port": addr.port(), "paired": me.knows_address(addr.ip())})).collect();
                let state = match why {
                    None => "running",
                    Some("not_installed") => "not_installed",
                    Some(_) => "not_running",
                };
                let answer = json!({"state": state, "why": why, "devices": devices});
                let was = std::mem::replace(&mut *me.account.found.lock().unwrap(), answer.clone());
                if asked || was != answer {
                    phone::emit(&me, Area::Account, "", "tailscale", 0, answer);
                }
            });
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if asked {
            phone::emit(self, Area::Account, "", "tailscale", 0, json!({"state": "unknown", "why": null, "devices": []}));
        }
    }
}

/// How Bridgey calls the system Tailscale names.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn bridgey_platform(os: &str) -> Option<&'static str> {
    match os {
        "android" => Some("android"),
        "iOS" => Some("ios"),
        "macOS" => Some("macos"),
        "windows" => Some("windows"),
        "linux" => Some("linux"),
        _ => None,
    }
}

/// A device of the person's own: the usual switches from now on, but never seeing or controlling a screen until the person
/// turns that on here. Written down for the device, so that a changed default or a synced setting does not turn it on.
fn own_device(d: &mut TrustedDevice, new: bool) {
    let restricted = d.by_invite() && !d.usual_features;
    if new || restricted {
        d.usual_features = d.by_invite();
        for key in HELD {
            d.features.entry(key.into()).or_insert(false);
        }
    }
}
