//! The rules of docs/protocol.md "Accounts", each with the attack it is there for.

use super::engine::{self, Me};
use super::entry::*;
use super::list::{self, List};
use super::lock::Lock;
use super::recovery::{self, RecoveryKey};
use super::sealing::Keys;
use super::*;
use crate::b64;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct Identity {
    pub id: [u8; 16],
    pub pair: EcdsaKeyPair,
    pkcs8: Vec<u8>,
}

impl Identity {
    pub fn new(n: u8) -> Identity {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        Identity::from(pkcs8.as_ref().to_vec(), n)
    }

    fn from(pkcs8: Vec<u8>, n: u8) -> Identity {
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &pkcs8, &SystemRandom::new()).unwrap();
        Identity { id: [n; 16], pair, pkcs8 }
    }

    /// The same key again.
    pub fn copy(&self) -> Identity {
        Identity::from(self.pkcs8.clone(), self.id[0])
    }

    fn key(&self) -> [u8; 65] {
        self.pair.public_key().as_ref().try_into().unwrap()
    }

    pub fn sign(&self, data: &[u8]) -> Vec<u8> {
        self.pair.sign(&SystemRandom::new(), data).unwrap().as_ref().to_vec()
    }

    pub fn device(&self, platform: Platform) -> Device {
        let keys = Keys::device(&[self.id[0]; 32]);
        Device { id: self.id, key: self.key(), seal: keys.seal, write: keys.write_public(), platform, name: format!("Device {}", self.id[0]) }
    }
}

impl Io for &Identity {
    fn random(&mut self, out: &mut [u8]) {
        SystemRandom::new().fill(out).unwrap();
    }
    fn sign(&mut self, data: &[u8]) -> Vec<u8> {
        Identity::sign(self, data)
    }
}

// MARK: recovery key

#[test]
fn recovery_keys_read_back_and_a_slip_is_caught() {
    let mut who = &Identity::new(1);
    for _ in 0..50 {
        let key = RecoveryKey::new(&mut who);
        let text = key.text();
        assert_eq!(text.len(), 34);
        let read = |t: &str| RecoveryKey::read(t).map(|k| k.text());
        assert_eq!(read(&text).as_deref(), Ok(text.as_str()));
        assert_eq!(read(&format!(" {} ", text.to_lowercase().replace('-', " "))).as_deref(), Ok(text.as_str()));
        assert_eq!(read(&text.replace('0', "O").replace('1', "l")).as_deref(), Ok(text.as_str()));
        assert_eq!(read(&text[..33]), Err(Fault::Length));
        assert_eq!(read(&format!("{text}7")), Err(Fault::Length));
        assert_eq!(read(&text.replacen(&text[..1], "U", 1)), Err(Fault::Characters));
    }
    // 12 bits: one slip in 4,096 gets through and then opens nothing.
    let text = RecoveryKey::from_bytes([0x5a; 16]).text();
    let wrong = (0..text.len()).filter(|i| text.as_bytes()[*i] != b'-').map(|i| {
        let mut t = text.clone().into_bytes();
        t[i] = if t[i] == b'7' { b'8' } else { b'7' };
        RecoveryKey::read(std::str::from_utf8(&t).unwrap()).is_err()
    });
    assert!(wrong.filter(|bad| *bad).count() >= 27);
}

// MARK: whole devices

struct Sim {
    who: Identity,
    me: Me,
    state: Option<String>,
    now: u64,
    news: Vec<Value>,
    trust: Value,
    status: Value,
}

impl Sim {
    fn new(n: u8, platform: &str) -> Sim {
        let who = Identity::new(n);
        let me = Me { device_id: uuid_text(&who.id), key: b64::std_encode(&who.key()), platform: platform.into(), name: format!("Device {n}") };
        Sim { who, me, state: None, now: 1_800_000_000_000, news: vec![], trust: Value::Null, status: Value::Null }
    }

    fn peer(&self) -> Value {
        json!({"deviceId": self.me.device_id, "key": self.me.key})
    }

    fn run(&mut self, cmd: Value) -> Value {
        let mut io = &self.who;
        let reply = engine::run(&self.me, self.state.as_deref(), self.now, &cmd, &mut io);
        if reply["ok"] == true {
            if let Some(s) = reply["state"].as_str() {
                self.state = Some(s.into());
            }
            self.news.extend(reply["news"].as_array().unwrap().iter().cloned());
            (self.trust, self.status) = (reply["trust"].clone(), reply["status"].clone());
        }
        reply
    }

    fn ok(&mut self, cmd: Value) -> Value {
        let reply = self.run(cmd.clone());
        assert_eq!(reply["ok"], true, "{:.200}: {:.300}", cmd.to_string(), reply.to_string());
        reply
    }

    fn error(&mut self, cmd: Value) -> String {
        let before = self.state.clone();
        let reply = self.run(cmd);
        assert_eq!(reply["ok"], false, "{:.300}", reply.to_string());
        assert_eq!(self.state, before);
        reply["error"].as_str().unwrap().into()
    }

    fn members(&self) -> Vec<String> {
        self.trust["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap().to_string()).collect()
    }

    fn stored(&self) -> Value {
        serde_json::from_str(self.state.as_ref().unwrap()).unwrap()
    }

    /// The list as this device keeps it.
    fn list(&self) -> List {
        List::load(&b64::url_decode(self.stored()["list"].as_str().unwrap()).unwrap()).unwrap()
    }

    /// Its list as a message, with nothing held back and nothing asked.
    fn says(&self, blob: &[u8]) -> Value {
        json!({"version": 1, "list": b64::url_encode(&self.list().first), "state": "", "lock": null, "key": null, "data": "", "answer": true, "entries": b64::url_encode(blob)})
    }

    /// The same device in a second place, to try something out.
    fn twin(&self) -> Sim {
        Sim { who: self.who.copy(), me: self.me.clone(), state: self.state.clone(), now: self.now, news: vec![], trust: self.trust.clone(), status: self.status.clone() }
    }

    fn heard(&self, what: &str) -> Option<&Value> {
        self.news.iter().rev().find(|n| n["what"] == what)
    }
}

/// Carries every message until nobody has anything more to say. `cut`: pairs that cannot reach each other.
fn carry(sims: &mut [&mut Sim], from: usize, reply: &Value, cut: &[(usize, usize)]) -> usize {
    let mut queue: Vec<(usize, Value)> = reply["send"].as_array().unwrap().iter().map(|m| (from, m.clone())).collect();
    let mut carried = 0;
    while !queue.is_empty() {
        let (from, m) = queue.remove(0);
        let Some(to) = sims.iter().position(|s| s.me.device_id == m["to"].as_str().unwrap()) else { continue };
        if cut.contains(&(from, to)) || cut.contains(&(to, from)) {
            continue;
        }
        carried += 1;
        assert!(carried < 200, "two devices never stop talking");
        assert!(m["plaintext"].as_str().unwrap().len() <= MAX_MESSAGE);
        let peer = sims[from].peer();
        let answer = sims[to].run(json!({"op": "receive", "device": peer, "kind": m["kind"], "plaintext": m["plaintext"]}));
        if answer["ok"] == true {
            queue.extend(answer["send"].as_array().unwrap().iter().map(|m| (to, m.clone())));
        }
    }
    carried
}

fn meet(sims: &mut [&mut Sim], a: usize, b: usize) {
    for (from, to) in [(a, b), (b, a)] {
        let peer = sims[to].peer();
        let reply = sims[from].ok(json!({"op": "connected", "device": peer}));
        carry(sims, from, &reply, &[]);
    }
}

/// The code was compared: N asks, L answers with `scope`.
fn join(sims: &mut [&mut Sim], n: usize, l: usize, via: &str, scope: &str, vouched: bool) -> Value {
    sims[n].ok(json!({"op": "join.start", "via": via}));
    let (peer_l, peer_n) = (sims[l].peer(), sims[n].peer());
    let reply = sims[n].ok(json!({"op": "join.paired", "device": peer_l}));
    carry(sims, n, &reply, &[]);
    assert!(sims[l].heard("join_request").is_some());
    let approve = json!({"op": "approve", "device": peer_n, "name": sims[n].me.name, "platform": sims[n].me.platform, "scope": scope, "restricted": false, "unlocked": true, "vouched": vouched});
    let reply = sims[l].ok(approve);
    carry(sims, l, &reply, &[]);
    reply
}

fn put(sim: &mut Sim, server: &mut Option<(String, Value)>, reply: &Value) -> Result<(), &'static str> {
    use ring::signature::{UnparsedPublicKey, ED25519};
    let write = &reply["write"];
    let body: Value = serde_json::from_str(write["body"].as_str().unwrap()).unwrap();
    let (key, sig) = (b64::url_decode(write["writer"].as_str().unwrap()).unwrap(), b64::url_decode(write["signature"].as_str().unwrap()).unwrap());
    let signed = [&b"bridgey-accounts-write-v1\n"[..], write["body"].as_str().unwrap().as_bytes()].concat();
    UnparsedPublicKey::new(&ED25519, key).verify(&signed, &sig).expect("signed");
    let now = server.as_ref().map(|s| &s.1).unwrap_or(&body);
    let listed = now["writers"].as_array().unwrap().contains(&write["writer"]) || now["recoveryWriter"] == write["writer"];
    if !listed {
        return Err("not_a_writer");
    }
    // A new recovery key is taken only from the one before it.
    if server.is_some() && now["recoveryWriter"] != body["recoveryWriter"] && now["recoveryWriter"] != write["writer"] {
        return Err("not_a_writer");
    }
    if body["previous"].as_str() != server.as_ref().map(|s| s.0.as_str()) {
        return Err("changed");
    }
    let mut revision = [0u8; 16];
    SystemRandom::new().fill(&mut revision).unwrap();
    let revision = b64::url_encode(&revision);
    *server = Some((revision.clone(), body));
    sim.ok(json!({"op": "box.wrote", "revision": revision}));
    Ok(())
}

fn write(sim: &mut Sim, server: &mut Option<(String, Value)>) {
    let reply = sim.ok(json!({"op": "box.write"}));
    put(sim, server, &reply).unwrap();
}

fn read(server: &Option<(String, Value)>) -> Value {
    let (revision, body) = server.as_ref().unwrap();
    json!({"op": "box.read", "box": body["box"], "revision": revision})
}

/// Hands a message over as if it had come from `from`.
fn tell(to: &mut Sim, from: &Value, kind: &str, body: Value) -> Value {
    to.run(json!({"op": "receive", "device": from, "kind": kind, "plaintext": body.to_string()}))
}

/// The list as `from` would send it, or what it makes of one.
fn pass(sims: &mut [Sim], from: usize, to: usize, body: Value) -> Value {
    let peer = sims[from].peer();
    tell(&mut sims[to], &peer, "account.list", body)
}

/// Everybody listed, all of them having met.
fn started(names: &[&str]) -> (Vec<Sim>, String, Option<(String, Value)>) {
    let mut sims: Vec<Sim> = names.iter().enumerate().map(|(i, p)| Sim::new(i as u8 + 1, p)).collect();
    let key = sims[0].ok(json!({"op": "start", "via": "account"}))["recoveryKey"].as_str().unwrap().to_string();
    let mut all: Vec<&mut Sim> = sims.iter_mut().collect();
    for n in 1..all.len() {
        join(&mut all, n, 0, "account", "all", false);
    }
    for n in 1..all.len() {
        meet(&mut all, 0, n);
    }
    let mut server = None;
    write(&mut sims[0], &mut server);
    (sims, key, server)
}

/// Its own membership, now or until it came off, from the keys it made.
fn entry(s: &Sim) -> String {
    let stored = s.stored();
    let seed = stored["last"]["seed"].as_str().unwrap_or(stored["seed"].as_str().unwrap());
    // On no list, now or lately.
    let Ok(seed) = b64::url_decode(seed).unwrap().try_into() else { return String::new() };
    let k = Keys::device(&seed);
    let device = Device { id: s.who.id, key: s.who.key(), seal: k.seal, write: k.write_public(), platform: Platform::read(&s.me.platform).unwrap(), name: "x".into() };
    b64::url_encode(&device.member())
}

fn refs(sims: &mut [Sim]) -> Vec<&mut Sim> {
    sims.iter_mut().collect()
}

#[test]
fn an_account_from_the_first_device_to_the_third_and_off_again() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    let mut server = None;
    let started = mac.ok(json!({"op": "start", "via": "account"}));
    assert_eq!(started["status"]["recovery"], "unsaved");
    assert_eq!(started["status"]["write"], true);
    mac.ok(json!({"op": "recovery.saved"}));
    write(&mut mac, &mut server);
    assert_eq!(mac.ok(json!({"op": "status"}))["status"]["write"], false);

    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    assert_eq!(phone.status["state"], "on");
    assert_eq!(phone.status["keyMissing"], false);
    assert_eq!(phone.members(), ["Device 1", "Device 2"]);
    assert_eq!(phone.heard("joined").unwrap()["scope"], "all");
    assert_eq!(mac.heard("added").unwrap()["here"], true);
    // The phone may write once the box that lists it is there.
    let early = phone.ok(json!({"op": "box.write"}));
    assert_eq!(put(&mut phone, &mut server.clone(), &early), Err("not_a_writer"));
    write(&mut mac, &mut server);
    phone.ok(read(&server));
    write(&mut phone, &mut server);

    // The phone approves the computer; the Mac hears of it from the phone.
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 1, "account", "all", false);
    meet(&mut [&mut mac, &mut phone, &mut pc], 0, 1);
    for d in [&mac, &phone, &pc] {
        assert_eq!(d.members(), ["Device 1", "Device 2", "Device 3"]);
    }
    assert_eq!(mac.heard("added").unwrap()["by"], json!(phone.me.device_id));

    // Off again, with the PC away. It learns it from the service: the box is not for it any more.
    let peer = pc.me.device_id.clone();
    let reply = mac.ok(json!({"op": "remove", "deviceId": peer, "unlocked": true}));
    let gone = &reply["trust"]["removed"][0];
    assert_eq!((gone["deviceId"].clone(), gone["key"].clone()), (json!(pc.me.device_id), json!(pc.me.key)));
    assert!(gone["removal"].is_string());
    carry(&mut [&mut mac, &mut phone, &mut pc], 0, &reply, &[(0, 2)]);
    assert_eq!(phone.members(), ["Device 1", "Device 2"]);
    assert_eq!(phone.status["keyMissing"], false, "the new box key came with the list");
    mac.ok(read(&server));
    write(&mut mac, &mut server);
    assert_eq!(pc.error(read(&server)), "not_listed");
    let late = pc.ok(json!({"op": "box.write"}));
    assert_eq!(put(&mut pc, &mut server.clone(), &late), Err("not_a_writer"));
    // And if it hears the list itself, it takes itself off.
    let list = mac.ok(json!({"op": "status"}));
    assert_eq!(list["status"]["devices"], 2);
}

#[test]
fn a_device_that_was_away_for_months_catches_up_from_the_box_or_from_a_device() {
    let (mut mac, mut phone, mut pc, mut old) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"), Sim::new(4, "linux"));
    let mut server = None;
    mac.ok(json!({"op": "start", "via": "account"}));
    write(&mut mac, &mut server);
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 0, "account", "all", false);
    join(&mut [&mut mac, &mut phone, &mut pc, &mut old], 3, 0, "account", "all", false);
    meet(&mut [&mut mac, &mut pc], 0, 1);
    // Two box keys later.
    for gone in [&old.me.device_id, &phone.me.device_id] {
        mac.ok(json!({"op": "remove", "deviceId": gone, "unlocked": true}));
    }
    write(&mut mac, &mut server);
    pc.now += 200 * 24 * 3_600_000;
    let mut by_box = pc.twin();
    let reply = by_box.ok(read(&server));
    assert_eq!(reply["relation"], "ahead");
    assert_eq!(by_box.members(), ["Device 1", "Device 3"]);
    assert_eq!(by_box.status["keyMissing"], false, "wrapped for it, though it was away");
    meet(&mut [&mut mac, &mut pc], 0, 1);
    assert_eq!(pc.members(), ["Device 1", "Device 3"]);
    assert_eq!(pc.status["keyMissing"], false);
}

#[test]
fn only_this_device_signs_nothing_and_tells_the_new_one_nothing() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    let reply = join(&mut [&mut mac, &mut phone], 1, 0, "account", "device", false);
    assert_eq!(reply["send"].as_array().unwrap().len(), 1);
    assert_eq!(reply["send"][0]["plaintext"], json!({"version": 1, "scope": "device"}).to_string());
    assert_eq!(mac.members(), ["Device 1"]);
    assert_eq!(phone.status["state"], "device");
    // It approves for itself only.
    let mut third = Sim::new(3, "linux");
    third.ok(json!({"op": "join.start", "via": "account"}));
    let reply = third.ok(json!({"op": "join.paired", "device": phone.peer()}));
    carry(&mut [&mut phone, &mut third], 1, &reply, &[]);
    let ask = |scope: &str, d: &Sim| json!({"op": "approve", "device": d.peer(), "name": "x", "platform": "linux", "scope": scope, "restricted": false, "unlocked": true});
    assert_eq!(phone.error(ask("all", &third)), "off");
    phone.ok(ask("device", &third));
    // Later, without a new code.
    let reply = mac.ok(json!({"op": "approve", "device": phone.peer(), "name": "Device 2", "platform": "android", "scope": "all", "restricted": false, "unlocked": true}));
    carry(&mut [&mut mac, &mut phone], 0, &reply, &[]);
    assert_eq!((phone.status["state"].clone(), phone.members().len()), (json!("on"), 2));
}

#[test]
fn servers_guests_and_an_unlocked_screen_get_nowhere() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    phone.ok(json!({"op": "join.start", "via": "account"}));
    let reply = phone.ok(json!({"op": "join.paired", "device": mac.peer()}));
    carry(&mut [&mut mac, &mut phone], 1, &reply, &[]);
    let base = json!({"op": "approve", "device": phone.peer(), "name": "x", "platform": "android", "scope": "all", "restricted": false, "unlocked": true});
    let with = |key: &str, v: Value| { let mut c = base.clone(); c[key] = v; c };
    assert_eq!(mac.error(with("unlocked", json!(false))), "needs_unlock");
    assert_eq!(mac.error(with("restricted", json!(true))), "restricted");
    assert_eq!(mac.error(with("restricted", Value::Null)), "restricted", "left out is not no");
    assert_eq!(mac.error(with("platform", json!("cli"))), "restricted");
    // Another key under the same device ID than the one that asked.
    assert_eq!(mac.error(with("device", json!({"deviceId": phone.me.device_id, "key": mac.me.key}))), "unknown_device");
    for op in ["remove", "recovery.new", "invite.paired"] {
        assert_eq!(mac.error(json!({"op": op, "deviceId": phone.me.device_id})), "needs_unlock");
    }
    // A server that says it is one cannot even ask.
    let ask = json!({"version": 1, "via": "account", "platform": "cli", "seal": b64::url_encode(&[1; 32]), "write": b64::url_encode(&[1; 32])});
    assert_eq!(mac.error(json!({"op": "receive", "device": phone.peer(), "kind": "account.join", "plaintext": ask.to_string()})), "restricted");
    let server = Me { platform: "cli".into(), ..phone.me.clone() };
    assert_eq!(engine::run(&server, None, 1, &json!({"op": "start", "via": "account"}), &mut &phone.who)["error"], "restricted");
}

#[test]
fn a_new_device_listens_only_to_the_one_whose_code_was_compared() {
    let (mut mac, mut phone, mut evil) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(9, "linux"));
    mac.ok(json!({"op": "start", "via": "account"}));
    phone.ok(json!({"op": "join.start", "via": "account"}));
    evil.ok(json!({"op": "start", "via": "account"}));
    let ask = phone.ok(json!({"op": "join.paired", "device": mac.peer()}));
    // The same request reaches another device, which adds the phone to its own list.
    let m = &ask["send"][0];
    evil.ok(json!({"op": "receive", "device": phone.peer(), "kind": m["kind"], "plaintext": m["plaintext"]}));
    let theirs = evil.ok(json!({"op": "approve", "device": phone.peer(), "name": "x", "platform": "android", "scope": "all", "restricted": false, "unlocked": true}));
    for m in theirs["send"].as_array().unwrap() {
        phone.run(json!({"op": "receive", "device": evil.peer(), "kind": m["kind"], "plaintext": m["plaintext"]}));
        assert_eq!(phone.status["state"], "joining");
    }
    // From the right device, a list the phone is not on.
    let empty = mac.ok(json!({"op": "status"}));
    assert_eq!(empty["status"]["devices"], 1);
    let body = json!({"version": 1, "list": "", "key": null, "data": "", "entries": serde_json::from_str::<Value>(mac.state.as_ref().unwrap()).unwrap()["list"]});
    assert_eq!(phone.error(json!({"op": "receive", "device": mac.peer(), "kind": "account.list", "plaintext": body.to_string()})), "not_listed");
}

#[test]
fn a_phone_approves_over_tailscale_and_a_computer_checks() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    let started = mac.ok(json!({"op": "start", "via": "tailscale"}));
    assert!(started["recoveryKey"].is_null() && started["status"]["write"] == false, "nothing for the service");
    // The Mac saw the phone on its own Tailscale: it approves and checks at once.
    join(&mut [&mut mac, &mut phone], 1, 0, "tailscale", "all", true);
    assert_eq!(phone.status["state"], "on");
    // The PC says it uses an account, which would need no check. This list has none.
    let reply = join(&mut [&mut mac, &mut phone, &mut pc], 2, 1, "account", "all", true);
    assert_eq!(reply["waiting"], true, "a phone's word that Tailscale vouched counts for nothing");
    assert_eq!(pc.status["state"], "waiting");
    assert_eq!(pc.trust["waiting"], json!([{"deviceId": mac.me.device_id, "key": mac.me.key, "why": "helper"}]));
    assert!(pc.members().is_empty());
    assert!(!pc.state.as_ref().unwrap().contains("Device 2"), "no names before the check");
    meet(&mut [&mut mac, &mut phone, &mut pc], 0, 1);
    assert_eq!(mac.trust["waiting"], json!([{"deviceId": pc.me.device_id, "key": pc.me.key, "platform": "windows", "why": "check"}]));
    assert_eq!(mac.members().len(), 2);
    // The computer checked it on a connection of its own, which is gone. The next time they meet the PC asks, and is told.
    let reply = mac.ok(json!({"op": "vouched", "device": pc.peer()}));
    let mut by_phone = pc.twin();
    let (mac_was, phone_was) = (mac.state.clone(), phone.state.clone());
    // The phone that approved it hears of the check and passes the list on.
    carry(&mut [&mut mac, &mut phone, &mut by_phone], 0, &reply, &[(0, 2)]);
    assert_eq!((by_phone.members().len(), by_phone.status["keyMissing"].clone()), (3, json!(false)));
    (mac.state, phone.state) = (mac_was, phone_was);
    // Without the phone, the computer that checked it tells it.
    carry(&mut [&mut mac, &mut phone, &mut pc], 0, &reply, &[(0, 2), (1, 2)]);
    assert_eq!(pc.status["state"], "waiting");
    meet(&mut [&mut mac, &mut phone, &mut pc], 0, 2);
    for d in [&mac, &phone, &pc] {
        assert_eq!(d.members().len(), 3);
    }
    assert_eq!(pc.status["keyMissing"], false);
}

#[test]
fn a_device_paired_again_after_a_removal_stays_until_the_next_one() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    let id = phone.me.device_id.clone();
    mac.ok(json!({"op": "remove", "deviceId": id, "unlocked": true}));
    let removed = |s: &Sim| s.trust["removed"].as_array().unwrap().iter().map(|r| r["removal"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let first = removed(&mac);
    mac.ok(json!({"op": "status"}));
    assert_eq!((first.len(), removed(&mac)), (1, first.clone()), "the same one, however often it is read");
    // Paired again by a person, for this device alone.
    mac.ok(json!({"op": "paired", "device": phone.peer()}));
    assert!(removed(&mac).is_empty());
    mac.ok(json!({"op": "settings.put", "values": {"display.reduce_motion": true}}));
    assert!(removed(&mac).is_empty(), "and it stays");
    // On the list again and off again: a new removal.
    phone.state = None;
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    assert_eq!(mac.members().len(), 2);
    mac.ok(json!({"op": "remove", "deviceId": id, "unlocked": true}));
    let second = removed(&mac);
    assert!(second.len() == 1 && second != first);
}

#[test]
fn not_me_and_no_answer_both_end_the_wait() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    let ask = |phone: &mut Sim, mac: &mut Sim| {
        phone.ok(json!({"op": "join.start", "via": "account"}));
        let reply = phone.ok(json!({"op": "join.paired", "device": mac.peer()}));
        carry(&mut [mac, phone], 1, &reply, &[]);
    };
    ask(&mut phone, &mut mac);
    let reply = mac.ok(json!({"op": "decline", "device": phone.peer()}));
    carry(&mut [&mut mac, &mut phone], 0, &reply, &[]);
    assert_eq!(phone.status["state"], "off");
    assert_eq!(phone.heard("declined").unwrap()["deviceId"], json!(mac.me.device_id));
    let late = json!({"op": "approve", "device": phone.peer(), "name": "x", "platform": "android", "scope": "all", "restricted": false, "unlocked": true});
    assert_eq!(mac.error(late), "unknown_device", "a new code first");
    ask(&mut phone, &mut mac);
    phone.now += engine::JOIN_MS - 1;
    phone.ok(json!({"op": "status"}));
    assert_eq!(phone.status["state"], "joining");
    phone.now += 1;
    phone.ok(json!({"op": "status"}));
    assert_eq!(phone.status["state"], "off");
    assert!(phone.heard("expired").is_some());
    // The other way round: a paired device that says no is not asked again.
    let reply = mac.ok(json!({"op": "invite.paired", "device": phone.peer(), "name": "x", "platform": "android", "restricted": false, "unlocked": true}));
    carry(&mut [&mut mac, &mut phone], 0, &reply, &[]);
    let reply = phone.ok(json!({"op": "invite.answer", "device": mac.peer(), "yes": false}));
    carry(&mut [&mut mac, &mut phone], 1, &reply, &[]);
    assert!(mac.heard("declined").is_some());
    let again = mac.ok(json!({"op": "connected", "device": phone.peer()}));
    assert!(again["send"].as_array().unwrap().is_empty());
}

/// Without the old key nobody can tell the owner from a thief, so a new one makes a new list and every person is asked.
#[test]
fn an_account_added_later_or_a_lost_recovery_key_starts_the_list_again() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    mac.ok(json!({"op": "start", "via": "tailscale"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "tailscale", "all", true);
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 0, "tailscale", "all", true);
    meet(&mut [&mut mac, &mut phone, &mut pc], 0, 1);
    phone.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    phone.ok(json!({"op": "own.put", "data": {"name": "Phone"}}));
    assert_eq!(mac.error(json!({"op": "box.write"})), "off");
    let old = mac.status["list"].clone();
    let made = phone.ok(json!({"op": "recovery.new", "unlocked": true}));
    // Nobody is asked before the key is saved. Until then it can be shown again, and then it is gone.
    assert!(made["send"].as_array().unwrap().is_empty());
    assert_eq!(phone.error(json!({"op": "recovery.show"})), "needs_unlock");
    assert_eq!(phone.ok(json!({"op": "recovery.show", "unlocked": true}))["recoveryKey"], made["recoveryKey"]);
    let mut reply = phone.ok(json!({"op": "recovery.saved"}));
    assert_eq!(phone.error(json!({"op": "recovery.show", "unlocked": true})), "off");
    assert!(!phone.state.as_ref().unwrap().contains(made["recoveryKey"].as_str().unwrap()));
    (reply["asked"], reply["recoveryKey"]) = (made["asked"].clone(), made["recoveryKey"].clone());
    assert_eq!(reply["asked"], json!([mac.me.device_id, pc.me.device_id]));
    assert!(reply["recoveryKey"].is_string() && phone.status["via"] == json!(["account", "tailscale"]) && phone.status["list"] != old);
    assert_eq!(phone.members(), ["Phone"]);
    assert!(phone.trust["removed"].as_array().unwrap().is_empty(), "nobody is dropped; they are asked");
    assert_eq!(phone.trust["waiting"].as_array().unwrap().iter().map(|w| w["why"].clone()).collect::<Vec<_>>(), ["again", "again"]);
    let kept = phone.ok(json!({"op": "data"}));
    assert_eq!((kept["settings"]["files.folder_conflict"]["value"].clone(), kept["own"][&phone.me.device_id]["name"].clone()), (json!("merge"), json!("Phone")));
    let mut server = None;
    write(&mut phone, &mut server);
    // Only the PC is there, and says yes. The two that had the old list go on with it until then.
    carry(&mut [&mut mac, &mut phone, &mut pc], 1, &reply, &[(0, 1)]);
    assert_eq!((pc.heard("invited").unwrap()["again"].clone(), pc.members().len()), (json!(true), 3));
    let yes = pc.ok(json!({"op": "invite.answer", "device": phone.peer(), "yes": true}));
    assert_eq!(pc.trust["waiting"][0]["deviceId"], json!(phone.me.device_id), "the only one it listens to now");
    carry(&mut [&mut mac, &mut phone, &mut pc], 2, &yes, &[]);
    assert_eq!((pc.members(), pc.status["list"].clone()), (vec!["Phone".into(), "Device 3".into()], phone.status["list"].clone()));
    assert_eq!(pc.ok(json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"], "merge");
    // The Mac hears of it the next time the two meet, and says no. It keeps the list it had.
    meet(&mut [&mut mac, &mut phone], 0, 1);
    assert!(mac.heard("invited").is_some());
    let no = mac.ok(json!({"op": "invite.answer", "device": phone.peer(), "yes": false}));
    carry(&mut [&mut mac, &mut phone], 0, &no, &[]);
    assert_eq!((mac.status["list"].clone(), phone.members().len()), (old, 2));
    assert!(phone.trust["waiting"].as_array().unwrap().is_empty());
}

#[test]
fn restoring_twice_on_one_device_leaves_it_on_the_list_once_with_its_new_keys() {
    let (mut mac, mut new) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    let mut server = None;
    let key = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].clone();
    write(&mut mac, &mut server);
    // The first time the app ended after the box was written and before it kept the state.
    for _ in 0..3 {
        new.state = None;
        let (revision, body) = server.clone().unwrap();
        let reply = new.ok(json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision, "accept": true, "unlocked": true}));
        put(&mut new, &mut server, &reply).unwrap();
        assert_eq!(new.members(), ["Device 1", "Device 2"]);
        write(&mut new, &mut server);
        assert_eq!(new.ok(read(&server))["relation"], "same");
    }
    mac.ok(read(&server));
    assert_eq!(mac.members(), ["Device 1", "Device 2"]);
}

#[test]
fn an_already_paired_device_is_added_only_after_its_own_yes() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    let ask = json!({"op": "invite.paired", "device": phone.peer(), "name": "Device 2", "platform": "android", "restricted": false, "unlocked": true});
    let mut no = ask.clone();
    no["restricted"] = json!(true);
    assert_eq!(mac.error(no), "restricted");
    let reply = mac.ok(ask);
    carry(&mut [&mut mac, &mut phone], 0, &reply, &[]);
    assert_eq!(mac.members(), ["Device 1"]);
    assert_eq!(phone.heard("invited").unwrap()["deviceId"], json!(mac.me.device_id));
    let reply = phone.ok(json!({"op": "invite.answer", "device": mac.peer(), "yes": true}));
    carry(&mut [&mut mac, &mut phone], 1, &reply, &[]);
    assert_eq!((mac.members().len(), phone.members().len()), (2, 2));
    assert!(mac.members().contains(&"Device 2".to_string()));
}

#[test]
fn restoring_with_the_recovery_key_alone() {
    let (mut mac, mut new) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    let mut server = None;
    let key = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].clone();
    mac.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    write(&mut mac, &mut server);
    let (revision, body) = server.clone().unwrap();
    let mut cmd = json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision});
    let shown = new.ok(cmd.clone());
    assert_eq!(shown["devices"][0]["name"], "Device 1");
    assert_eq!(shown["lastChange"], json!(mac.now));
    assert_eq!(new.status["state"], "off", "showing changes nothing");
    cmd["accept"] = json!(true);
    assert_eq!(new.error(cmd.clone()), "needs_unlock");
    cmd["unlocked"] = json!(true);
    let reply = new.ok(cmd.clone());
    put(&mut new, &mut server, &reply).unwrap();
    assert_eq!(new.members().len(), 2);
    assert_eq!(new.status["unconfirmed"], true);
    assert_eq!(new.ok(json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"], "merge");
    mac.ok(read(&server));
    assert_eq!(mac.heard("added").unwrap()["name"], "Device 2");
    meet(&mut [&mut mac, &mut new], 0, 1);
    assert_eq!(new.status["unconfirmed"], false);
    // Another key opens nothing, and a slip is told apart from it.
    cmd["recoveryKey"] = json!(RecoveryKey::from_bytes([9; 16]).text());
    let mut other = Sim::new(3, "linux");
    assert_eq!(other.error(cmd.clone()), "wrong_key");
    cmd["recoveryKey"] = json!("ABCD");
    assert_eq!(other.error(cmd), "length");
}

#[test]
fn starting_clean_after_a_theft() {
    let (mut mac, mut stolen, mut new) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "android"));
    let mut server = None;
    let key = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].clone();
    mac.ok(json!({"op": "settings.put", "values": {"display.reduce_motion": true}}));
    join(&mut [&mut mac, &mut stolen], 1, 0, "account", "all", false);
    write(&mut mac, &mut server);
    let (revision, body) = server.clone().unwrap();
    let cmd = json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision, "clean": true, "accept": true, "unlocked": true});
    let reply = new.ok(cmd.clone());
    let fresh = reply["recoveryKey"].clone();
    assert!(fresh.is_string() && fresh != key);
    put(&mut new, &mut server, &reply).unwrap();
    assert_eq!(new.members(), ["Device 3"]);
    assert_eq!(new.trust["removed"].as_array().unwrap().len(), 2);
    assert_eq!(new.ok(json!({"op": "data"}))["settings"]["display.reduce_motion"]["value"], true, "signed again by the one that is left");
    // The others cannot open it, and the old key does nothing more.
    assert_eq!(stolen.error(read(&server)), "not_listed");
    let (revision, body) = server.clone().unwrap();
    let mut again = cmd;
    (again["box"], again["revision"]) = (body["box"].clone(), json!(revision));
    assert_eq!(Sim::new(4, "linux").error(again), "wrong_key");
    // One that reads the new list goes to `reset`, trusts nobody on it, and can join again.
    let list = serde_json::from_str::<Value>(new.state.as_ref().unwrap()).unwrap()["list"].clone();
    let id = new.status["list"].clone();
    let m = json!({"version": 1, "list": id, "key": null, "data": "", "entries": list});
    mac.ok(json!({"op": "receive", "device": stolen.peer(), "kind": "account.list", "plaintext": m.to_string()}));
    assert_eq!(mac.status["state"], "reset");
    assert!(mac.members().is_empty());
    join(&mut [&mut mac, &mut new], 0, 1, "account", "all", false);
    assert_eq!(mac.members(), ["Device 1", "Device 3"]);
}

#[test]
fn with_the_recovery_key_typed_in_the_list_goes_on_under_a_new_one() {
    let (mut s, old, mut server) = started(&["macos", "android", "windows"]);
    let list = s[0].status["list"].clone();
    s[1].ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    meet(&mut refs(&mut s), 0, 1);
    write(&mut s[0], &mut server);
    s[2].ok(read(&server));
    s[1].news.clear();
    let reply = s[0].ok(json!({"op": "recovery.new", "unlocked": true, "oldKey": old}));
    let new = reply["recoveryKey"].as_str().unwrap().to_string();
    assert!(new != old && reply["asked"].is_null() && s[0].members().len() == 3);
    carry(&mut refs(&mut s), 0, &reply, &[(0, 2), (1, 2)]);
    assert_eq!((s[1].members().len(), s[1].status["list"].clone(), s[1].status["keyMissing"].clone()), (3, list, json!(false)));
    assert_eq!(s[1].heard("restarted").unwrap()["by"], json!(s[0].me.device_id));
    assert!(s[1].heard("removed").is_none() && s[1].heard("added").is_none(), "nobody came or went");
    // The service takes the new key only from the device that had the old one. The phone waits for that.
    s[1].ok(read(&server));
    assert_eq!(s[1].status["write"], false);
    let early = s[1].ok(json!({"op": "box.write"}));
    assert_eq!(put(&mut s[1], &mut server.clone(), &early), Err("not_a_writer"));
    // Somebody else wrote in between: read, and write again. It still has what it needs for that.
    write(&mut s[2], &mut server);
    let lost = s[0].ok(json!({"op": "box.write"}));
    assert_eq!(put(&mut s[0], &mut server.clone(), &lost), Err("changed"));
    s[0].ok(read(&server));
    write(&mut s[0], &mut server);
    assert!(s[0].stored()["writer"].is_null(), "and forgets it after");
    // The PC was away, and finds it in the box. Then it writes like any other.
    s[2].ok(read(&server));
    assert_eq!((s[2].members().len(), s[2].ok(json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"].clone()), (3, json!("merge")));
    write(&mut s[2], &mut server);
    // The old key is spent, for the list and for the box.
    let (revision, body) = server.clone().unwrap();
    let with = |key: &str| json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision, "accept": true, "unlocked": true});
    assert_eq!(Sim::new(5, "linux").error(with(&old)), "wrong_key");
    Sim::new(5, "linux").ok(with(&new));
    assert_eq!(s[0].error(json!({"op": "recovery.new", "unlocked": true, "oldKey": old})), "wrong_key");
}

/// The recovery key through a stolen, unlocked phone: by the op, twice, with one of its own, and through the box.
#[test]
fn a_stolen_phone_cannot_touch_the_recovery_key() {
    let (mut s, key, mut server) = started(&["macos", "android", "linux"]);
    assert_eq!(s[1].error(json!({"op": "recovery.new", "unlocked": true, "oldKey": RecoveryKey::from_bytes([9; 16]).text()})), "wrong_key");
    // All it can do is begin a list of its own and ask. Twice makes no difference.
    let mut thief = s[1].twin();
    for _ in 0..2 {
        thief.ok(json!({"op": "recovery.new", "unlocked": true}));
        let own = thief.ok(json!({"op": "recovery.saved"}));
        for m in own["send"].as_array().unwrap() {
            tell(&mut s[0], &thief.peer(), m["kind"].as_str().unwrap(), serde_json::from_str(m["plaintext"].as_str().unwrap()).unwrap());
        }
        assert_eq!((s[0].members().len(), s[0].heard("invited").unwrap()["again"].clone()), (3, json!(true)));
        assert_eq!(s[0].error(read(&{ let mut theirs = None; write(&mut thief, &mut theirs); theirs })), "not_listed");
    }
    // A list started again with a key of its own, in a box that opens and in a message.
    let ours = s[1].list();
    let (mine, me) = (RecoveryKey::from_bytes([9; 16]), s[1].who.copy());
    let device = ours.view().device(&me.id, &me.key()).unwrap().device.clone();
    let member = device.member();
    let mut taken = ours.clone();
    let reset = |by: &RecoveryKey, named: RecoveryKeys| Entry::new(&[0; 32], 9, Fields::Reset { before: ours.root().id, device: device.clone(), recovery: named, random: [0; 16] }, |d| by.keys().sign.sign(d).as_ref().to_vec()).cosigned(|d| by.keys().sign.sign(d).as_ref().to_vec());
    taken.restart(reset(&mine, recovery::public(&mine.keys())));
    let view = taken.view();
    let lock = Lock::sign(&view, &member, &key_id(&[7; 32]), |d| me.sign(d));
    // For the Mac to open it at all, the thief wraps the key for it too.
    let mut wide = view.clone();
    wide.members = ours.view().members;
    let forged = locked::lock(&wide, &[7; 32], &lock, &taken.encode(), &BTreeMap::new(), &BTreeMap::new(), &[], &mut &me).unwrap();
    let before = s[0].state.clone();
    assert_eq!(s[0].error(json!({"op": "box.read", "box": b64::url_encode(&forged), "revision": "z"})), "cannot_open");
    assert_eq!({ let m = s[1].says(&taken.encode()); pass(&mut s, 1, 0, m) }["ok"], false);
    assert_eq!(s[0].state, before);
    // A box planted for the owner to restore from: a list the thief started, in the name of the owner's recovery key.
    let public = ours.view().recovery.unwrap();
    let start = Entry::new(&[0; 32], 9, Fields::Start { device: device.clone(), recovery: Some(public), random: [0; 16] }, |d| me.sign(d)).cosigned(|d| mine.keys().sign.sign(d).as_ref().to_vec());
    let planted = List::start(start);
    let view = planted.view();
    let lock = Lock::sign(&view, &member, &key_id(&[7; 32]), |d| me.sign(d));
    let forged = locked::lock(&view, &[7; 32], &lock, &planted.encode(), &BTreeMap::new(), &BTreeMap::new(), &[], &mut &me).unwrap();
    assert_eq!(Sim::new(7, "ios").error(json!({"op": "restore", "recoveryKey": key, "box": b64::url_encode(&forged)})), "cannot_open");
    // The owner's key does what it always did.
    let id = s[2].me.device_id.clone();
    assert_eq!(s[0].error(json!({"op": "restore", "recoveryKey": key, "keep": [id], "accept": true, "unlocked": true})), "invalid", "by membership only");
    let pc = entry(&s[2]);
    let clean = s[0].ok(json!({"op": "restore", "recoveryKey": key, "keep": [pc], "accept": true, "unlocked": true}));
    assert!(clean["recoveryKey"].is_string());
    s[0].ok(read(&server));
    write(&mut s[0], &mut server);
    assert_eq!(s[0].members(), ["Device 1", "Device 3"]);
}

/// The thief is first: it takes off everybody. The recovery key brings them all back, with nobody asked for a code.
#[test]
fn a_thief_that_takes_everybody_off_is_undone_with_the_recovery_key() {
    let (mut s, key, server) = started(&["macos", "android", "linux", "windows"]);
    for n in [0, 2, 3] {
        let id = s[n].me.device_id.clone();
        let mut cmd = json!({"op": "remove", "deviceId": id, "unlocked": true});
        let ask = s[1].run(cmd.clone());
        if ask["error"] == "brought" {
            cmd["keep"] = json!(ask["devices"].as_array().unwrap().iter().map(|d| d["deviceId"].clone()).collect::<Vec<_>>());
            s[1].ok(cmd);
        }
    }
    assert_eq!(s[1].members(), ["Device 2"]);
    // It tells the Mac and the PC, and the Linux computer it does not get to.
    let notice = s[1].list().encode();
    for n in [0, 3] {
        let m = s[1].says(&notice);
        assert_eq!(pass(&mut s, 1, n, m)["ok"], true);
        assert_eq!((s[n].status["state"].clone(), s[n].members().len()), (json!("removed"), 0));
    }
    // From what the Mac still has, with no box and no server: whom it names is on again, struck or not.
    let shown = s[0].ok(json!({"op": "restore", "recoveryKey": key, "clean": true}));
    // This device itself is not among them: it always comes along.
    assert_eq!((shown["devices"].as_array().unwrap().len(), shown["removed"].as_array().unwrap().len()), (1, 2));
    assert_eq!((shown["removed"][0]["name"].clone(), shown["removed"][0]["addedByName"].clone()), (json!("Device 3"), Value::Null));
    let keep = json!([entry(&s[2]), shown["removed"][1]["entry"]]);
    s[0].ok(json!({"op": "restore", "recoveryKey": key, "keep": keep, "accept": true, "unlocked": true}));
    assert_eq!(s[0].members(), ["Device 1", "Device 3", "Device 4"]);
    assert_eq!(s[0].trust["removed"][0]["deviceId"], json!(s[1].me.device_id));
    // The Linux computer takes it like any change. The PC is off, still listens for this, and is on again: from the Mac
    // itself, or from the box.
    assert_eq!(s[3].trust["waiting"].as_array().unwrap().iter().filter(|w| w["why"] == "removed").count(), 3);
    let mut by_box = s[3].twin();
    let mut all = refs(&mut s);
    meet(&mut all, 0, 2);
    meet(&mut all, 0, 3);
    let mut server = server;
    s[0].ok(read(&server));
    write(&mut s[0], &mut server);
    by_box.ok(read(&server));
    for d in [&s[2], &s[3], &by_box] {
        assert_eq!((d.members(), d.status["keyMissing"].clone()), (vec!["Device 1".into(), "Device 3".into(), "Device 4".into()], json!(false)));
    }
    assert!([&s[3], &by_box].iter().all(|d| d.heard("joined").unwrap()["again"] == true));
    // The thief has nothing left to say to any of them.
    for n in [0, 2, 3] {
        let m = s[1].says(&notice);
        pass(&mut s, 1, n, m);
        assert_eq!(s[n].members().len(), 3);
    }
    s[1].error(read(&server));
}

/// A device that was taken off keeps what the recovery key needs for a month, and then nothing.
#[test]
fn a_device_that_came_off_forgets_the_list_after_a_month() {
    let (mut s, key, _) = started(&["macos", "android"]);
    let id = s[0].me.device_id.clone();
    s[1].ok(json!({"op": "remove", "deviceId": id, "keep": [], "unlocked": true}));
    let m = s[1].says(&s[1].list().encode());
    pass(&mut s, 1, 0, m);
    assert_eq!(s[0].status["state"], "removed");
    s[0].now += engine::KEEP_MS - 1;
    s[0].ok(json!({"op": "restore", "recoveryKey": key, "clean": true}));
    s[0].now += 1;
    assert_eq!(s[0].error(json!({"op": "restore", "recoveryKey": key, "clean": true})), "off");
    s[0].ok(json!({"op": "status"}));
    assert!(s[0].stored()["last"].is_null() && s[0].trust["waiting"].as_array().unwrap().is_empty());
}

/// Taken off while it was away, it hears so from any device it meets, and not only from the one that did it.
#[test]
fn a_removed_device_is_told_that_it_is_off() {
    let (mut s, _, _) = started(&["macos", "android", "linux"]);
    let id = s[1].me.device_id.clone();
    let reply = s[0].ok(json!({"op": "remove", "deviceId": id, "unlocked": true}));
    assert_eq!(s[0].trust["waiting"], json!([{"deviceId": id, "key": s[1].me.key, "why": "removed"}]));
    carry(&mut refs(&mut s), 0, &reply, &[(0, 1)]);
    let phone = s[1].peer();
    let told = s[2].ok(json!({"op": "connected", "device": phone}));
    assert_eq!(told["send"].as_array().unwrap().len(), 1);
    // The connection has done what it was for. It gets another in an hour.
    assert!(told["trust"]["waiting"].as_array().unwrap().is_empty());
    s[2].now += engine::TOLD_MS;
    s[2].ok(json!({"op": "status"}));
    assert_eq!(s[2].trust["waiting"][0]["why"], "removed");
    // What it brings itself is not looked at.
    let peer = s[2].peer();
    let hello = s[1].ok(json!({"op": "connected", "device": peer}));
    let before = s[2].list().digest();
    carry(&mut refs(&mut s), 1, &hello, &[]);
    assert_eq!(s[2].list().digest(), before);
    assert_eq!((s[1].status["state"].clone(), s[1].members().len()), (json!("removed"), 0));
    // After a month nobody waits for it any more.
    s[2].now += engine::KEEP_MS;
    s[2].ok(json!({"op": "status"}));
    assert!(s[2].trust["waiting"].as_array().unwrap().is_empty() && s[2].trust["removed"].as_array().unwrap().len() == 1);
}

/// The Mac added the phone, which brought a tablet, which brought a watch-like second phone, and a computer.
#[test]
fn removing_a_device_asks_about_what_it_brought() {
    let mut s: Vec<Sim> = [(1, "macos"), (2, "android"), (3, "ios"), (4, "android"), (5, "linux")].iter().map(|(n, p)| Sim::new(*n, p)).collect();
    s[0].ok(json!({"op": "start", "via": "account"}));
    for (n, l) in [(1, 0), (2, 1), (3, 2), (4, 1)] {
        let mut all = refs(&mut s);
        join(&mut all, n, l, "account", "all", false);
        for _ in 0..2 {
            for other in 1..=n { meet(&mut all, 0, other); }
        }
    }
    assert_eq!(s[0].members().len(), 5);
    let id: Vec<String> = s.iter().map(|d| d.me.device_id.clone()).collect();
    let cmd = json!({"op": "remove", "deviceId": id[1], "unlocked": true});
    let before = s[0].state.clone();
    let ask = s[0].run(cmd.clone());
    assert_eq!((ask["error"].clone(), s[0].state.clone()), (json!("brought"), before), "nothing has happened yet");
    assert_eq!(ask["devices"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Device 3", "Device 4", "Device 5"]);
    assert_eq!(ask["devices"][0]["needed"], Value::Null);
    let with = |keep: Value| { let mut c = cmd.clone(); c["keep"] = keep; c };
    for (keep, left) in [(json!([]), vec![1]), (json!([id[2], id[3], id[4]]), vec![1, 3, 4, 5]), (json!([id[2]]), vec![1, 3]), (json!([id[3]]), vec![1, 4]), (json!([id[4], id[3]]), vec![1, 4, 5])] {
        let mut mac = s[0].twin();
        let reply = mac.ok(with(keep.clone()));
        assert_eq!(mac.members(), left.iter().map(|n| format!("Device {n}")).collect::<Vec<_>>(), "{keep}");
        assert_eq!(reply["trust"]["removed"].as_array().unwrap().len(), 5 - left.len());
        assert_eq!(mac.status["keyMissing"], false);
        // One that stays hears it and says the same, even the thief being there first with what it wants.
        if let Some(n) = left.iter().find(|n| **n > 1) {
            let mut other = s[*n as usize - 1].twin();
            carry(&mut [&mut mac, &mut other], 0, &reply, &[]);
            assert_eq!(other.members(), mac.members());
        }
    }
    // The tablet stands on the phone it takes off. It stays, and does not have to be asked about.
    let gone = s[2].run(cmd.clone());
    assert_eq!(gone["devices"].as_array().unwrap().iter().map(|d| (d["name"].as_str().unwrap(), d["needed"] == true)).collect::<Vec<_>>(), [("Device 5", false), ("Device 4", true)]);
    s[2].ok(with(json!([])));
    assert_eq!(s[2].members(), ["Device 1", "Device 3", "Device 4"]);
    // The phone leaves by itself: what it brought stays.
    let mut phone = s[1].twin();
    let reply = phone.ok(json!({"op": "leave"}));
    let mut mac = s[0].twin();
    carry(&mut [&mut mac, &mut phone], 1, &reply, &[]);
    assert_eq!(mac.members(), ["Device 1", "Device 3", "Device 4", "Device 5"]);
}

// One ID, one key: what a stolen device tries with the names and IDs of others.

/// Something a stolen device signs, and its list with it.
fn forge(t: &Sim, fields: Fields) -> Entry {
    Entry::new(&t.list().root().id, 5, fields, |d| t.who.sign(d))
}

fn with(t: &Sim, some: &[&Entry]) -> Value {
    let mut blob = t.list().encode();
    some.iter().for_each(|e| e.encode(&mut blob));
    t.says(&blob)
}

fn member(s: &Sim) -> Device {
    s.list().view().device(&s.who.id, &s.who.key()).unwrap().device.clone()
}

/// A device under `victim`'s ID and name with another identity key, or with keys of its own beside the victim's, whose
/// membership sorts first.
fn twin_of(key: [u8; 65], victim: &Device) -> Device {
    loop {
        let mut seed = [0; 32];
        SystemRandom::new().fill(&mut seed).unwrap();
        let k = Keys::device(&seed);
        let d = Device { key, seal: k.seal, write: k.write_public(), ..victim.clone() };
        if d.member() < victim.member() {
            return d;
        }
    }
}

/// The keys a device trusts under an ID.
fn keys_at(s: &Sim, of: &Sim) -> Vec<String> {
    s.trust["members"].as_array().unwrap().iter().filter(|m| m["deviceId"] == of.me.device_id.as_str()).map(|m| m["key"].as_str().unwrap().to_string()).collect()
}

fn adds(t: &Sim, device: &Device) -> Entry {
    forge(t, Fields::Add { by: Some(member(t).member()), device: device.clone(), check: false })
}

#[test]
fn a_second_claim_to_an_id_never_takes_its_place_and_is_told() {
    for own_key in [true, false] {
        let (mut s, _, _) = started(&["macos", "android", "windows", "linux"]);
        let pc = member(&s[2]);
        let twin = twin_of(if own_key { s[1].who.key() } else { pc.key }, &pc);
        let m = with(&s[1], &[&adds(&s[1], &twin)]);
        s[0].news.clear();
        assert_eq!(pass(&mut s, 1, 0, m.clone())["ok"], true);
        // The Mac knows the PC. The second one is told, once, and is shown apart.
        assert_eq!(keys_at(&s[0], &s[2]), [s[2].me.key.clone()]);
        let told = s[0].heard("same_id").unwrap().clone();
        assert_eq!((told["name"].clone(), told["byName"].clone(), told["entry"].clone()), (json!("Device 3"), json!("Device 2"), json!(b64::url_encode(&twin.member()))));
        assert_eq!((s[0].trust["doubles"].as_array().unwrap().len(), s[0].trust["doubles"][0]["addedByName"].clone()), (1, json!("Device 2")));
        s[0].news.clear();
        s[0].ok(json!({"op": "status"}));
        assert!(s[0].heard("same_id").is_none());
        // No message of it counts and no box is locked for it.
        let peer = json!({"deviceId": s[2].me.device_id, "key": b64::std_encode(&twin.key)});
        if own_key {
            assert_eq!(tell(&mut s[0], &peer, "account.key", json!({"version": 1, "key": ""}))["error"], "unknown_device");
        }
        let body: Value = serde_json::from_str(s[0].ok(json!({"op": "box.write"}))["write"]["body"].as_str().unwrap()).unwrap();
        assert!(!body["writers"].as_array().unwrap().contains(&json!(b64::url_encode(&twin.write))) && body["writers"].as_array().unwrap().len() == 4);
        // A new laptop that joins through the Mac knows neither, and trusts neither. It leaves the box alone meanwhile.
        let mut new = Sim::new(9, "linux");
        join(&mut [&mut s[0], &mut new], 1, 0, "account", "all", false);
        assert_eq!((keys_at(&new, &s[2]).len(), new.trust["doubles"].as_array().unwrap().len(), new.status["write"].clone()), (0, 2, json!(false)));
        assert_eq!(keys_at(&new, &s[0]), [s[0].me.key.clone()]);
        // The PC hears of it, and nobody knows better than the PC whose ID that is.
        meet(&mut refs(&mut s), 0, 2);
        meet(&mut [&mut s[0], &mut new], 0, 1);
        for d in [&s[0], &s[2], &new] {
            assert!(d.trust["doubles"].as_array().unwrap().is_empty());
            assert_eq!(keys_at(d, &s[2]), [s[2].me.key.clone()]);
        }
        assert_eq!(new.status["write"], true);
        // Brought again it is off for good.
        pass(&mut s, 1, 0, m);
        assert!(s[0].trust["doubles"].as_array().unwrap().is_empty());
    }
}

/// The first device's ID is its own on every device, also on one that has just joined.
#[test]
fn nobody_takes_the_id_of_the_first_device() {
    let (mut s, _, _) = started(&["macos", "android", "windows"]);
    let mac = member(&s[0]);
    let m = with(&s[1], &[&adds(&s[1], &twin_of(s[1].who.key(), &mac))]);
    pass(&mut s, 1, 2, m);
    let mut new = Sim::new(4, "linux");
    join(&mut [&mut s[2], &mut new], 1, 0, "account", "all", false);
    assert_eq!((keys_at(&new, &s[0]), keys_at(&s[2], &s[0])), (vec![s[0].me.key.clone()], vec![s[0].me.key.clone()]));
    assert_eq!(new.heard("same_id").is_some() || new.trust["doubles"].as_array().unwrap().len() == 1, true);
    let body: Value = serde_json::from_str(new.ok(json!({"op": "box.write"}))["write"]["body"].as_str().unwrap()).unwrap();
    assert!(body["writers"].as_array().unwrap().contains(&json!(b64::url_encode(&mac.write))));
}

/// The stolen phone hides its key under the Mac's ID, may take the Mac off too, and leaves. Then the owner starts clean.
#[test]
fn a_clean_start_never_keeps_a_hidden_key() {
    for strike in [false, true] {
        let (mut s, key, server) = started(&["macos", "android", "windows"]);
        let (mac, me) = (member(&s[0]), member(&s[1]).member());
        let twin = twin_of(s[1].who.key(), &mac);
        let hidden = adds(&s[1], &twin);
        let hit = forge(&s[1], Fields::Remove { by: me, member: mac.member(), keep: s[1].list().signed_by(&mac.member()).into_iter().map(|(e, _)| e).collect() });
        let bye = forge(&s[1], Fields::Remove { by: me, member: me, keep: vec![hidden.id] });
        let some: Vec<&Entry> = if strike { vec![&hidden, &hit, &bye] } else { vec![&hidden, &bye] };
        let m = with(&s[1], &some);
        s[2].news.clear();
        pass(&mut s, 1, 2, m);
        assert!(!keys_at(&s[2], &s[0]).contains(&s[1].me.key));
        assert!(s[2].heard("same_id").is_some() && s[2].heard("removed").is_some());
        // On the PC, which knows the Mac: one Mac to tick, and it is the Mac.
        let look = s[2].ok(json!({"op": "restore", "recoveryKey": key, "clean": true}));
        let rows: Vec<Value> = [&look["devices"], &look["removed"]].iter().flat_map(|l| l.as_array().unwrap().clone()).filter(|r| r["deviceId"] == s[0].me.device_id.as_str()).collect();
        assert_eq!((rows.len(), rows[0]["key"].clone(), rows[0]["same"].clone()), (1, json!(s[0].me.key), Value::Null));
        assert_eq!(look["doubles"][0]["entry"], json!(b64::url_encode(&twin.member())));
        assert_eq!(s[2].error(json!({"op": "restore", "recoveryKey": key, "keep": [look["doubles"][0]["entry"]], "accept": true, "unlocked": true})), "unknown_device");
        // On a new phone with nothing but the key, what is in the box: both, marked, and no more than one of them.
        let mut there = s[2].twin();
        let mut server = server.clone();
        there.ok(read(&server));
        write(&mut there, &mut server);
        let (revision, body) = server.unwrap();
        let mut new = Sim::new(8, "ios");
        let cmd = |keep: Value| json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision, "keep": keep, "accept": true, "unlocked": true});
        let look = new.ok(json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision}));
        let rows: Vec<Value> = [&look["devices"], &look["removed"]].iter().flat_map(|l| l.as_array().unwrap().clone()).filter(|r| r["deviceId"] == s[0].me.device_id.as_str()).collect();
        assert!(rows.len() == 2 && rows.iter().all(|r| r["same"] == true));
        assert!(rows.iter().any(|r| r["addedByName"] == "Device 2" && r["key"] == s[1].me.key.as_str()));
        assert_eq!(new.error(cmd(json!([rows[0]["entry"], rows[1]["entry"]]))), "invalid");
        // The clean list from the PC, with the Mac on it. The Mac takes it, however it stood before.
        s[2].ok(json!({"op": "restore", "recoveryKey": key, "keep": [b64::url_encode(&mac.member())], "accept": true, "unlocked": true}));
        assert_eq!(keys_at(&s[2], &s[0]), [s[0].me.key.clone()]);
        meet(&mut refs(&mut s), 0, 2);
        assert_eq!((s[0].members(), keys_at(&s[0], &s[2])), (vec!["Device 1".to_string(), "Device 3".into()], vec![s[2].me.key.clone()]));
        assert!(s[2].trust["doubles"].as_array().unwrap().is_empty());
    }
}

/// Somebody else's `add` changes nothing that is shown of a device: not its name, nor who added it and when.
#[test]
fn a_listed_device_names_itself_only() {
    let (mut s, _, _) = started(&["macos", "android", "windows"]);
    let before: Vec<Value> = s.iter().map(|d| d.trust["members"].clone()).collect();
    for victim in [0usize, 2] {
        let mut d = member(&s[victim]);
        d.name = "Old laptop".into();
        let first = s[0].list().signed_by(&member(&s[0]).member()).into_iter().find(|(_, to)| *to == d.member()).map_or([255; 32], |(e, _)| e);
        let root = s[1].list().root().id;
        let me = member(&s[1]).member();
        let e = (0..).map(|at| Entry::new(&root, at, Fields::Add { by: Some(me), device: d.clone(), check: false }, |x| s[1].who.sign(x))).find(|e| e.id < first).unwrap();
        let m = with(&s[1], &[&e]);
        for to in [0, 2] {
            pass(&mut s, 1, to, m.clone());
            assert_eq!(s[to].trust["members"].as_array().unwrap().iter().map(|m| (&m["name"], &m["addedBy"], &m["addedAt"])).collect::<Vec<_>>(), before[to].as_array().unwrap().iter().map(|m| (&m["name"], &m["addedBy"], &m["addedAt"])).collect::<Vec<_>>());
        }
    }
    // A device that joins now, with both adds before it, hears the names from the devices themselves.
    let mut new = Sim::new(4, "linux");
    join(&mut [&mut s[0], &mut new], 1, 0, "account", "all", false);
    assert_eq!(new.members(), ["Device 1", "Device 2", "Device 3", "Device 4"]);
    // The device itself does change it.
    let reply = s[2].ok(json!({"op": "own.put", "data": {"name": "Study PC"}}));
    carry(&mut refs(&mut s), 2, &reply, &[]);
    s[0].ok(json!({"op": "status"}));
    assert_eq!(s[0].members(), ["Device 1", "Device 2", "Study PC", "Device 4"]);
}

/// An approval never puts a second key under an ID, and takes nobody off to do so.
#[test]
fn an_id_on_the_list_is_not_approved_for_another_key() {
    let (mut s, _, _) = started(&["macos", "android"]);
    let mut other = Sim::new(2, "android");
    other.ok(json!({"op": "join.start", "via": "account"}));
    let mac = s[0].peer();
    let asks = other.ok(json!({"op": "join.paired", "device": mac}));
    let from = other.peer();
    tell(&mut s[0], &from, "account.join", serde_json::from_str(asks["send"][0]["plaintext"].as_str().unwrap()).unwrap());
    let yes = json!({"op": "approve", "device": from, "name": "x", "platform": "android", "scope": "all", "restricted": false, "unlocked": true});
    assert_eq!(s[0].error(yes.clone()), "remove_first");
    let id = s[1].me.device_id.clone();
    s[0].ok(json!({"op": "remove", "deviceId": id, "unlocked": true}));
    s[0].ok(yes);
    assert_eq!(keys_at(&s[0], &other), [other.me.key.clone()]);
}

/// A new start sent alone, without the one before it: only the recovery key of the list that is here is asked.
#[test]
fn a_new_start_needs_the_old_key_however_it_comes() {
    let (mut s, _, _) = started(&["macos", "android", "windows"]);
    let own = RecoveryKey::from_bytes([9; 16]);
    let list = s[0].list();
    let root = Entry::new(&[0; 32], 5, Fields::Reset { before: list.root().id, device: member(&s[1]), recovery: recovery::public(&own.keys()), random: [1; 16] }, |x| own.keys().sign.sign(x).as_ref().to_vec()).cosigned(|x| own.keys().sign.sign(x).as_ref().to_vec());
    let mut alone = list.first.to_vec();
    root.encode(&mut alone);
    let m = s[1].says(&alone);
    assert_eq!((pass(&mut s, 1, 0, m)["error"].clone(), s[0].members().len()), (json!("other_list"), 3));
}

/// What a device added stays when it leaves by itself, and the others are told so and by whom it came.
#[test]
fn a_device_that_leaves_says_what_it_brought() {
    let (mut s, _, _) = started(&["macos", "android", "windows"]);
    let mut tablet = Sim::new(9, "ios");
    join(&mut [&mut s[1], &mut tablet], 1, 0, "account", "all", false);
    s[0].news.clear();
    let bye = s[1].ok(json!({"op": "leave"}));
    carry(&mut refs(&mut s), 1, &bye, &[]);
    let gone = s[0].heard("removed").unwrap();
    assert_eq!((gone["left"].clone(), gone["brought"].clone()), (json!(true), json!([{"deviceId": tablet.me.device_id, "name": "Device 9"}])));
    let row = s[0].trust["members"].as_array().unwrap().iter().find(|m| m["name"] == "Device 9").unwrap().clone();
    assert_eq!((row["adderLeft"].clone(), row["addedByName"].clone()), (json!(true), json!("Device 2")));
    assert!(s[0].trust["members"].as_array().unwrap().iter().filter(|m| m["name"] != "Device 9").all(|m| m["adderLeft"].is_null()));
}

/// A removed device hears of its own removal and of nobody who came later.
#[test]
fn a_notice_names_nobody_but_who_it_is_for() {
    let (mut s, _, _) = started(&["macos", "android", "windows"]);
    // The phone brought a tablet, which goes with it.
    let mut tablet = Sim::new(5, "ios");
    join(&mut [&mut s[1], &mut tablet], 1, 0, "account", "all", false);
    meet(&mut refs(&mut s), 0, 1);
    let id = s[1].me.device_id.clone();
    s[0].ok(json!({"op": "remove", "deviceId": id, "keep": [], "unlocked": true}));
    let mut new = Sim::new(7, "linux");
    join(&mut [&mut s[0], &mut new], 1, 0, "account", "all", false);
    let pc = s[2].me.device_id.clone();
    new.ok(json!({"op": "remove", "deviceId": pc, "unlocked": true}));
    meet(&mut [&mut s[0], &mut new], 0, 1);
    for d in [&mut s[1].twin(), &mut tablet] {
        let told = s[0].twin().ok(json!({"op": "connected", "device": d.peer()}));
        let m: Value = serde_json::from_str(told["send"][0]["plaintext"].as_str().unwrap()).unwrap();
        let blob = b64::url_decode(m["entries"].as_str().unwrap()).unwrap();
        assert!(!blob.windows(8).any(|w| w == b"Device 7"));
        let from = s[0].peer();
        tell(d, &from, "account.list", m);
        assert_eq!((d.status["state"].clone(), d.members().len()), (json!("removed"), 0));
    }
}

/// Started again without the old key, and closed before the new box was written: the device still knows whose box that is.
#[test]
fn the_box_of_the_earlier_list_is_known_as_that() {
    let (mut s, _, server) = started(&["macos", "android"]);
    s[0].ok(read(&server));
    let writer = s[0].ok(json!({"op": "box.call", "method": "GET", "path": "/v1/box"}))["writer"].clone();
    s[0].ok(json!({"op": "recovery.new", "unlocked": true}));
    s[0].ok(json!({"op": "recovery.new", "unlocked": true}));
    assert_eq!(s[0].status["startedAgain"], true);
    let state = s[0].stored()["list"].clone();
    let old = s[0].ok(read(&server));
    assert_eq!((old["earlier"].clone(), old["call"]["method"].clone(), old["call"]["writer"].clone()), (json!(true), json!("DELETE"), writer));
    assert_eq!(serde_json::from_str::<Value>(old["call"]["body"].as_str().unwrap()).unwrap()["revision"], json!(server.as_ref().unwrap().0));
    assert_eq!(s[0].stored()["list"], state);
    // Another person's box is not that.
    let (_, _, other) = started(&["macos"]);
    assert_eq!(s[0].error(read(&other)), "not_listed");
    let mut new = None;
    write(&mut s[0], &mut new);
    assert_eq!((s[0].status["startedAgain"].clone(), s[0].error(read(&server))), (json!(false), "not_listed".into()));
}

/// A stolen device can ask "Join?". It cannot go on asking, and a new list from it does not help within a day.
#[test]
fn a_no_to_a_list_started_again_lasts() {
    let (mut s, _, _) = started(&["macos", "android"]);
    let phone = s[1].peer();
    let ask = |s: &mut [Sim], list: &str| {
        s[0].news.clear();
        tell(&mut s[0], &phone, "account.invite", json!({"version": 1, "via": "account", "again": true, "list": list}));
        s[0].heard("invited").is_some()
    };
    assert!(ask(&mut s, "one"));
    s[0].ok(json!({"op": "invite.answer", "device": phone, "yes": false}));
    assert!(!ask(&mut s, "one") && !ask(&mut s, "two"));
    s[0].now += engine::ASK_MS;
    assert!(!ask(&mut s, "one"), "that one never again");
    assert!(ask(&mut s, "two"));
}

/// A listed device makes the list as large as it can. It goes in pieces, the box waits, and one removal ends it.
#[test]
fn a_flooded_list_travels_in_pieces_until_the_device_is_off() {
    let (mut s, _, mut server) = started(&["macos", "android", "linux"]);
    let mut list = s[1].list();
    let root = list.root().id;
    let phone = list.view().device(&s[1].who.id, &s[1].who.key()).unwrap().id;
    let fakes: Vec<(Identity, Device)> = (50..85).map(|n| { let i = Identity::new(n); let d = i.device(Platform::Linux); (i, d) }).collect();
    for (_, d) in &fakes {
        list.put(Entry::new(&root, 0, Fields::Add { by: Some(phone), device: d.clone(), check: false }, |x| s[1].who.sign(x)));
    }
    let ids: Vec<Id> = fakes.iter().map(|(_, d)| d.member()).collect();
    for (n, (i, d)) in fakes.iter().enumerate() {
        for m in 1..3 {
            let to = ids[(n + m) % ids.len()];
            let keep = ids.iter().skip(m).take(MAX_KEEP).copied().collect();
            list.put(Entry::new(&root, 0, Fields::Remove { by: d.member(), member: to, keep }, |x| i.sign(x)));
        }
    }
    let blob = list.encode();
    let pieces: Vec<&[u8]> = blob.chunks(30_000).collect();
    assert!(pieces.len() > 2, "{}", blob.len());
    let piece = |n: usize| { let mut m = s[1].says(pieces[n]); m["part"] = json!([n, pieces.len()]); m };
    let from = s[1].peer();
    let mut mac = s[0].twin();
    // Out of order, or from the middle, they come to nothing.
    tell(&mut mac, &from, "account.list", piece(1));
    tell(&mut mac, &from, "account.list", piece(0));
    tell(&mut mac, &from, "account.list", piece(2));
    assert_eq!(mac.list().len(), s[0].list().len());
    for n in 0..pieces.len() {
        assert_eq!(tell(&mut mac, &from, "account.list", piece(n))["ok"], true);
    }
    assert!(mac.list().encode().len() > 60_000 && mac.members().contains(&"Device 3".to_string()));
    assert_eq!((mac.status["full"].clone(), mac.status["write"].clone()), (json!(true), json!(false)));
    assert_eq!(mac.error(json!({"op": "box.write"})), "full");
    // It goes on to the PC in pieces, and so does the end of it.
    s[0] = mac;
    let mut all = refs(&mut s);
    meet(&mut all, 0, 2);
    assert_eq!(s[2].list().digest(), s[0].list().digest());
    let id = s[1].me.device_id.clone();
    let reply = s[0].ok(json!({"op": "remove", "deviceId": id, "keep": [], "unlocked": true}));
    carry(&mut refs(&mut s), 0, &reply, &[(0, 1)]);
    for n in [0, 2] {
        assert_eq!(s[n].members(), ["Device 1", "Device 3"]);
        assert!(s[n].list().encode().len() < 20_000 && s[n].status["full"] == false);
    }
    s[0].ok(read(&server));
    write(&mut s[0], &mut server);
}

#[test]
fn calls_to_the_service_are_signed_as_a_listed_device_or_with_the_recovery_key() {
    use ring::signature::{UnparsedPublicKey, ED25519};
    let (mut s, key, server) = started(&["macos"]);
    let body = &server.as_ref().unwrap().1;
    let mut cmd = json!({"op": "box.call", "method": "POST", "path": "/v1/approvals/abc/answer", "body": "{\"reply\":\"x\"}"});
    let signed = b"bridgey-accounts-call-v1\nPOST /v1/approvals/abc/answer\n{\"reply\":\"x\"}";
    for writer in [&body["writers"][0], &body["recoveryWriter"]] {
        let reply = s[0].ok(cmd.clone());
        assert_eq!(reply["writer"], *writer);
        UnparsedPublicKey::new(&ED25519, b64::url_decode(writer.as_str().unwrap()).unwrap()).verify(signed, &b64::url_decode(reply["signature"].as_str().unwrap()).unwrap()).unwrap();
        cmd["recoveryKey"] = json!(key);
    }
    // A device with nothing of its own yet can use the recovery key, and nothing else.
    let mut new = Sim::new(4, "ios");
    new.ok(cmd.clone());
    cmd["recoveryKey"] = Value::Null;
    assert_eq!(new.error(cmd.clone()), "off");
    for (k, v) in [("path", "/native/v1/sign-out"), ("path", "/v1/box?x=1"), ("path", "/v1/box\nx"), ("method", "PATCH")] {
        let mut bad = cmd.clone();
        bad[k] = json!(v);
        assert_eq!(s[0].error(bad), "invalid");
    }
}

/// A stolen, still listed device deletes the box: and makes one of its own, one with the same list and itself as the recovery
/// writer, or none.
#[test]
fn a_deleted_box_is_noticed_and_can_be_put_back_after_a_yes() {
    let (mut s, key, server) = started(&["macos", "android", "linux"]);
    s[0].ok(read(&server));
    let (revision, body) = server.clone().unwrap();
    let deleted = |revision: &str, body: &Value, at: u64| json!({"revision": revision, "writtenAt": at, "deletedAt": 7, "keptUntil": 8, "box": body["box"], "writers": body["writers"], "recoveryWriter": body["recoveryWriter"]});
    // None: the core knows that there was one, says so, and does not make another by itself.
    let none = s[0].ok(json!({"op": "box.none"}));
    assert_eq!((none["lost"].clone(), s[0].heard("box_lost").unwrap()["why"].clone(), s[0].status["write"].clone()), (json!(true), json!("no_box"), json!(false)));
    assert_eq!(Sim::new(9, "linux").error(json!({"op": "box.none"})), "off");
    // One of its own.
    let mut thief = s[1].twin();
    thief.ok(json!({"op": "recovery.new", "unlocked": true}));
    let mut theirs = None;
    write(&mut thief, &mut theirs);
    assert_eq!(s[0].error(read(&theirs)), "not_listed");
    // The same list, and its own key where the recovery key's belongs.
    let mut cmd = read(&server);
    cmd["recoveryWriter"] = body["writers"][0].clone();
    s[0].news.clear();
    s[0].ok(cmd.clone());
    assert_eq!(s[0].heard("box_lost").unwrap()["why"], "recovery_writer");
    // Or nobody there but itself. With nobody in the recovery key's place alone, this device's next write puts it right.
    for (writers, lost) in [(json!([body["writers"][1]]), true), (body["writers"].clone(), false)] {
        s[0].news.clear();
        (cmd["recoveryWriter"], cmd["writers"]) = (Value::Null, writers);
        let mine = cmd["writers"].as_array().unwrap().contains(&s[0].ok(json!({"op": "box.call", "method": "GET", "path": "/v1/box"}))["writer"]);
        s[0].ok(cmd.clone());
        assert_eq!((s[0].heard("box_lost").is_some(), s[0].status["write"].clone()), (!mine, json!(mine)));
        assert!(lost || mine);
    }
    cmd["recoveryWriter"] = body["writers"][0].clone();
    s[0].ok(cmd);
    s[0].ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    assert_eq!(s[0].status["write"], false, "the service would refuse it");
    let mut good = read(&server);
    good["recoveryWriter"] = body["recoveryWriter"].clone();
    s[0].news.clear();
    s[0].ok(good);
    assert!(s[0].heard("box_lost").is_none() && s[0].status["write"] == true);
    // What the service still has: a stranger's, the thief's, the swapped one, an older one of ours and ours.
    let mut fake = body.clone();
    fake["recoveryWriter"] = body["writers"][0].clone();
    let their_body = &theirs.as_ref().unwrap().1;
    let boxes = json!([deleted("dGhl", their_body, 90), deleted("c3dh", &fake, 80), deleted("b2xk", &body, 40), deleted(&revision, &body, 50), deleted("a/../b", &body, 95)]);
    let found = s[0].ok(json!({"op": "box.deleted", "boxes": boxes}))["found"].clone();
    assert_eq!((found["revision"].clone(), found["devices"].clone(), found["deletedAt"].clone()), (json!(revision), json!(["Device 1", "Device 2", "Device 3"]), json!(7)));
    assert_eq!(found["call"]["path"], json!(format!("/v1/box/deleted/{revision}/restore")));
    let same = s[0].ok(json!({"op": "box.call", "method": "POST", "path": found["call"]["path"]}));
    assert_eq!((same["writer"].clone(), same["signature"].clone()), (found["call"]["writer"].clone(), found["call"]["signature"].clone()));
    // With nothing but the recovery key, too. Another device's key finds nothing.
    let by_key = Sim::new(8, "ios").ok(json!({"op": "box.deleted", "boxes": boxes, "recoveryKey": key}))["found"].clone();
    assert_eq!((by_key["revision"].clone(), by_key["call"]["writer"].clone()), (json!(revision), body["recoveryWriter"].clone()));
    assert!(thief.ok(json!({"op": "box.deleted", "boxes": [deleted(&revision, &body, 50)]}))["found"].is_null());
    // A no is remembered for that box.
    s[0].ok(json!({"op": "box.deleted", "no": revision}));
    assert_eq!(s[0].ok(json!({"op": "box.deleted", "boxes": boxes}))["found"]["revision"], "b2xk");
    // While a listed device asks this one to a new list, that may be the reason, and it says so. It does not hide the box.
    let ask = thief.ok(json!({"op": "recovery.saved"}))["send"][0]["plaintext"].clone();
    let from = s[1].peer();
    tell(&mut s[0], &from, "account.invite", serde_json::from_str(ask.as_str().unwrap()).unwrap());
    let both = s[0].ok(json!({"op": "box.deleted", "boxes": boxes}));
    assert_eq!((both["found"].is_object(), both["asked"].clone()), (true, json!({"deviceId": from["deviceId"], "name": "Device 2"})));
    s[0].ok(json!({"op": "invite.answer", "device": from, "yes": false}));
    assert!(s[0].ok(json!({"op": "box.deleted", "boxes": boxes}))["asked"].is_null());
}

/// Settings of a newer version cannot be checked here, so they are few and go with the device they name.
#[test]
fn settings_nobody_can_check_do_not_fill_the_place_of_others() {
    let (mut s, _, _) = started(&["macos", "android"]);
    let by = |n: usize, s: &[Sim]| b64::url_encode(&s[n].list().view().device(&s[n].who.id, &s[n].who.key()).unwrap().id);
    let (phone, own) = (by(1, &s), by(0, &s));
    let later = |by: &str, from: usize| json!((from..from + 60).map(|i| (format!("later.k{i}"), json!({"v": 2, "by": by, "x": "y"}))).collect::<serde_json::Map<_, _>>());
    let mut m = s[1].says(&[]);
    m["entries"] = Value::Null;
    m["settings"] = later(&b64::url_encode(&[5; 32]), 0);
    pass(&mut s, 1, 0, m.clone());
    assert_eq!(s[0].stored()["settings"], json!({}), "from nobody on the list");
    m["settings"] = later(&phone, 0);
    pass(&mut s, 1, 0, m);
    assert_eq!(s[0].stored()["settings"].as_object().unwrap().len(), 16);
    s[0].ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    let id = s[1].me.device_id.clone();
    s[0].ok(json!({"op": "remove", "deviceId": id, "unlocked": true}));
    let left = s[0].stored()["settings"].clone();
    assert_eq!((left.as_object().unwrap().len(), left["files.folder_conflict"]["by"].clone()), (1, json!(own)));
}

#[test]
fn a_box_deleted_or_replaced_at_the_service() {
    let (mut mac, mut evil) = (Sim::new(1, "macos"), Sim::new(9, "linux"));
    let mut server = None;
    let key = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].clone();
    write(&mut mac, &mut server);
    let kept = server.clone().unwrap();
    // Somebody with the password makes a new box. It is not ours, and we do not take it.
    let mut theirs = None;
    evil.ok(json!({"op": "start", "via": "account"}));
    write(&mut evil, &mut theirs);
    assert_eq!(mac.error(read(&theirs)), "not_listed");
    // Gone: nothing is remade until the person says so.
    let reply = mac.ok(json!({"op": "box.write"}));
    assert_eq!(put(&mut mac, &mut theirs.clone(), &reply), Err("not_a_writer"));
    mac.ok(json!({"op": "box.gone"}));
    let mut server = None;
    write(&mut mac, &mut server);
    // With every device gone: an older version of the box, a clean list, and no box to follow.
    let mut new = Sim::new(3, "android");
    let reply = new.ok(json!({"op": "restore", "recoveryKey": key, "box": kept.1["box"], "clean": true, "accept": true, "unlocked": true}));
    let mut empty = None;
    put(&mut new, &mut empty, &reply).unwrap();
    assert_eq!(new.members(), ["Device 3"]);
}

#[test]
fn a_replayed_old_box_changes_nothing_and_is_noticed() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    let mut server = None;
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    write(&mut mac, &mut server);
    let old = server.clone();
    mac.ok(json!({"op": "remove", "deviceId": phone.me.device_id, "unlocked": true}));
    write(&mut mac, &mut server);
    assert_eq!(mac.ok(read(&server))["rolledBack"], false);
    let reply = mac.ok(read(&old));
    assert_eq!((reply["rolledBack"].clone(), reply["relation"].clone()), (json!(true), json!("behind")));
    assert_eq!(mac.members(), ["Device 1"], "the removed phone stays off");
    assert_eq!(reply["status"]["write"], true);
}

#[test]
fn a_box_is_taken_only_whole_and_only_under_the_key_the_list_names() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    let mut server = None;
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    write(&mut mac, &mut server);
    let good = b64::url_decode(server.as_ref().unwrap().1["box"].as_str().unwrap()).unwrap();
    assert!(good.len() % 4096 < 512, "padded");
    for i in (0..good.len()).step_by(97) {
        let mut bad = good.clone();
        bad[i] ^= 1;
        let e = phone.run(json!({"op": "box.read", "box": b64::url_encode(&bad), "revision": "r"}));
        assert_eq!(e["ok"], false, "byte {i}");
    }
    // A device that was removed knows the seal keys of the others and the list. It locks the list and settings of its own
    // under a key of its own, and says for it what a listed device says.
    let (list, me) = (phone.list(), phone.who.copy());
    let view = list.view();
    let by = view.device(&me.id, &me.key()).unwrap().id;
    let forge = |lock: &Lock, with: &Value| {
        let settings = with.as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        json!({"op": "box.read", "box": b64::url_encode(&locked::lock(&view, &[7; 32], lock, &list.encode(), &settings, &BTreeMap::new(), &[], &mut &me).unwrap()), "revision": "r"})
    };
    phone.now += 5;
    phone.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "replace"}}));
    let theirs = phone.stored()["settings"].clone();
    mac.ok(json!({"op": "remove", "deviceId": phone.me.device_id, "unlocked": true}));
    let before = mac.ok(json!({"op": "data"}));
    let reply = mac.ok(forge(&Lock::sign(&view, &by, &key_id(&[7; 32]), |d| me.sign(d)), &theirs));
    assert_eq!((reply["relation"].clone(), mac.ok(json!({"op": "data"}))["settings"].clone()), (json!("behind"), before["settings"].clone()));
    assert_ne!(mac.stored()["keys"][0], json!(b64::url_encode(&[7; 32])));
    // In the Mac's name, or for a key that is not the one it is locked with.
    let first = view.members.iter().find(|m| m.id != by).unwrap().id;
    assert_eq!(mac.error(forge(&Lock::sign(&view, &first, &key_id(&[7; 32]), |d| me.sign(d)), &theirs)), "cannot_open");
    // A box for a newer build says so.
    let mut newer = good;
    newer[4] = 2;
    assert_eq!(mac.error(json!({"op": "box.read", "box": b64::url_encode(&newer), "revision": "r"})), "newer");
}

#[test]
fn a_box_that_is_too_full_leaves_own_data_out_and_stops_there() {
    let mut mac = Sim::new(1, "macos");
    let mut server = None;
    mac.ok(json!({"op": "start", "via": "account"}));
    let mut others: Vec<Sim> = (2..=20).map(|n| Sim::new(n, "linux")).collect();
    let apps: serde_json::Map<String, Value> = (0..80).map(|i| (format!("org.example.{i:03}.{}", "a".repeat(24)), json!(false))).collect();
    for o in &mut others {
        join(&mut [&mut mac, o], 1, 0, "account", "all", false);
        let reply = o.ok(json!({"op": "own.put", "data": {"apps": apps}}));
        carry(&mut [&mut mac, o], 1, &reply, &[]);
    }
    write(&mut mac, &mut server);
    let bytes = b64::url_decode(server.as_ref().unwrap().1["box"].as_str().unwrap()).unwrap();
    assert!(bytes.len() <= locked::MAX_BOX && bytes.len() > 60_000);
    assert_eq!(server.as_ref().unwrap().1["writers"].as_array().unwrap().len(), 20);
    assert_eq!(mac.ok(read(&server))["status"]["write"], false, "not written again and again");
}

#[test]
fn settings_are_signed_and_go_through_any_listed_device() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 0, "account", "all", false);
    // The PC and the phone never meet: the Mac passes it on.
    let reply = pc.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge", "a_later.setting": "blue"}}));
    carry(&mut [&mut mac, &mut phone, &mut pc], 2, &reply, &[(1, 2)]);
    let data = phone.ok(json!({"op": "data"}));
    assert_eq!(data["settings"]["files.folder_conflict"]["value"], "merge");
    assert_eq!(data["settings"]["files.folder_conflict"]["deviceId"], json!(pc.me.device_id));
    assert_eq!(data["settings"]["a_later.setting"]["value"], "blue", "one this build does not know is passed on");
    assert_eq!(phone.heard("settings").unwrap()["keys"], json!(["a_later.setting", "files.folder_conflict"]));
    // Nothing but settings.
    for bad in [json!({"files.folder_conflict": "delete"}), json!({"display.reduce_motion": "yes"}), json!({"x": 123456}), json!({"x": "123456"}), json!({"x": "Hello there"}), json!({"A B": true}), json!({"x": {"a": 1}}), json!({})] {
        assert_eq!(mac.error(json!({"op": "settings.put", "values": bad})), "invalid");
    }
    for bad in [json!({"password": "x"}), json!({"name": "a\u{202e}b"}), json!({"apps": {"org.example": "123456"}}), json!({"switches": {"x": {}}}), json!({"keeps": {"display.reduce_motion": 5}}), json!([])] {
        assert_eq!(mac.error(json!({"op": "own.put", "data": bad})), "invalid");
    }
    mac.ok(json!({"op": "own.put", "data": {"name": "Device 1", "switches": {pc.me.device_id.clone(): {"files": true}}, "apps": {"org.example.app": false}, "keeps": {"files.folder_conflict": "ask"}}}));
}

/// The list comes first and the settings after it: until then a joining device must not take the others for having none.
#[test]
fn a_joining_device_knows_when_the_settings_have_come() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    assert!(mac.ok(json!({"op": "data"}))["pending"].is_null(), "the first device has nobody to wait for");
    mac.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    phone.ok(json!({"op": "join.start", "via": "account"}));
    let (peer_l, peer_n) = (mac.peer(), phone.peer());
    let asked = phone.ok(json!({"op": "join.paired", "device": peer_l}));
    mac.ok(json!({"op": "receive", "device": peer_n, "kind": "account.join", "plaintext": asked["send"][0]["plaintext"]}));
    let answer = mac.ok(json!({"op": "approve", "device": peer_n, "name": "Device 2", "platform": "android", "scope": "all", "restricted": false, "unlocked": true}));
    let mut waited = false;
    for m in answer["send"].as_array().unwrap().iter().filter(|m| m["to"] == peer_n["deviceId"]) {
        // On the list already, it has no use for the `account.joined` behind it.
        phone.run(json!({"op": "receive", "device": peer_l, "kind": m["kind"], "plaintext": m["plaintext"]}));
        if phone.status["state"] == "on" {
            let data = phone.ok(json!({"op": "data"}));
            assert_eq!(data["pending"] == true, data["settings"] == json!({}), "{data}");
            waited |= data["pending"] == true;
        }
    }
    assert!(waited);
    assert_eq!(phone.ok(json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"], "merge");
    // Two that have nothing to say do not wait for each other.
    let (mut a, mut b) = (Sim::new(3, "macos"), Sim::new(4, "android"));
    a.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut a, &mut b], 1, 0, "account", "all", false);
    assert!(b.ok(json!({"op": "data"}))["pending"].is_null());
}

#[test]
fn a_removed_devices_settings_stop_counting_and_the_remover_keeps_what_it_had() {
    let (mut mac, mut stolen, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut stolen], 1, 0, "account", "all", false);
    join(&mut [&mut mac, &mut stolen, &mut pc], 2, 0, "account", "all", false);
    let reply = stolen.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    carry(&mut [&mut mac, &mut stolen, &mut pc], 1, &reply, &[]);
    let value = |s: &mut Sim| s.ok(json!({"op": "data"}))["settings"]["files.folder_conflict"].clone();
    let state = |s: &Sim| serde_json::from_str::<Value>(s.state.as_ref().unwrap()).unwrap();
    let honest = state(&mac)["settings"]["files.folder_conflict"].clone();
    let entry = honest["by"].clone();
    assert_eq!(mac.ok(json!({"op": "signer", "entry": entry}))["deviceId"], json!(stolen.me.device_id));
    assert_eq!(mac.ok(json!({"op": "settings.check", "key": "files.folder_conflict", "record": honest}))["counts"], true);
    assert_eq!(mac.ok(json!({"op": "settings.check", "key": "files.folder_destination", "record": honest}))["counts"], false, "for one setting only");

    let reply = mac.ok(json!({"op": "remove", "deviceId": stolen.me.device_id, "unlocked": true}));
    // The thief changes it once more and reaches the PC, which has not heard.
    stolen.now += 1_000;
    let late = stolen.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "replace"}}));
    let n = late["send"].as_array().unwrap().len();
    // With the Mac in reach the PC would pass it on, and get the removal back in the same breath.
    let carried = carry(&mut [&mut mac, &mut stolen, &mut pc], 1, &late, &[(0, 1), (0, 2)]);
    assert_eq!((n, carried), (2, 1), "{}", late["send"]);
    assert_eq!(value(&mut pc)["value"], "replace", "until it hears");
    carry(&mut [&mut mac, &mut stolen, &mut pc], 0, &reply, &[(0, 1)]);
    meet(&mut [&mut mac, &mut pc], 0, 1);
    for s in [&mut mac, &mut pc] {
        assert_eq!(value(s)["value"], "merge");
        assert_eq!(value(s)["deviceId"], json!(uuid_text(&[1; 16])));
        assert_eq!(s.ok(json!({"op": "signer", "entry": entry}))["listed"], false);
        assert_eq!(s.ok(json!({"op": "settings.check", "key": "files.folder_conflict", "record": honest}))["counts"], false);
    }
}

#[test]
fn a_device_that_leaves_hands_over_nothing_it_can_still_read() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    mac.ok(json!({"op": "start", "via": "tailscale"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "tailscale", "all", true);
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 0, "tailscale", "all", true);
    meet(&mut [&mut mac, &mut phone, &mut pc], 0, 1);
    let set = phone.ok(json!({"op": "settings.put", "values": {"display.reduce_motion": true}}));
    carry(&mut [&mut mac, &mut phone, &mut pc], 1, &set, &[]);
    let old = serde_json::from_str::<Value>(phone.state.as_ref().unwrap()).unwrap()["keys"].clone();
    let reply = phone.ok(json!({"op": "leave"}));
    assert_eq!(phone.status["state"], "off");
    carry(&mut [&mut mac, &mut phone, &mut pc], 1, &reply, &[]);
    meet(&mut [&mut mac, &mut pc], 0, 1);
    for s in [&mut mac, &mut pc] {
        assert_eq!(s.members(), ["Device 1", "Device 3"]);
        assert_eq!(s.status["keyMissing"], false);
        let keys = serde_json::from_str::<Value>(s.state.as_ref().unwrap()).unwrap()["keys"].clone();
        assert!(!old.as_array().unwrap().contains(&keys[0]), "a box key it never had");
        assert_eq!(s.ok(json!({"op": "data"}))["settings"]["display.reduce_motion"]["value"], true);
    }
}

#[test]
fn a_box_key_from_anywhere_but_the_list_is_not_taken() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    let before = mac.state.clone();
    let m = json!({"version": 1, "key": b64::url_encode(&[7; 32])}).to_string();
    mac.ok(json!({"op": "receive", "device": phone.peer(), "kind": "account.key", "plaintext": m}));
    assert_eq!(mac.state, before);
    assert_eq!(mac.error(json!({"op": "receive", "device": Sim::new(8, "linux").peer(), "kind": "account.key", "plaintext": m})), "unknown_device");
}

#[test]
fn clocks_change_nothing_about_trust() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    (mac.now, phone.now) = (0, u64::MAX / 4);
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    assert_eq!(phone.members().len(), 2);
    // A setting from a clock that is years ahead would win for good. It is not taken.
    let far = phone.ok(json!({"op": "settings.put", "values": {"display.reduce_motion": true}}));
    carry(&mut [&mut mac, &mut phone], 1, &far, &[]);
    assert!(mac.ok(json!({"op": "data"}))["settings"]["display.reduce_motion"].is_null());
    let reply = phone.ok(json!({"op": "remove", "deviceId": mac.me.device_id, "unlocked": true}));
    // A removed device is not told: it is refused. If the list reaches it all the same, it takes itself off.
    assert!(reply["send"].as_array().unwrap().is_empty());
    let list = serde_json::from_str::<Value>(phone.state.as_ref().unwrap()).unwrap()["list"].clone();
    let m = json!({"version": 1, "list": phone.status["list"], "key": null, "data": "", "entries": list});
    mac.ok(json!({"op": "receive", "device": phone.peer(), "kind": "account.list", "plaintext": m.to_string()}));
    assert_eq!(mac.status["state"], "removed");
    assert!(mac.members().is_empty());
}

#[test]
fn an_approval_request_carries_no_name() {
    let mut phone = Sim::new(2, "android");
    phone.ok(json!({"op": "join.start", "via": "account"}));
    let link = |name: &str| crate::invite::Invite::new([1; 32], "wss://a/v1/ws", name, "android", 1_800_000_000_000).unwrap().link();
    assert_eq!(phone.error(json!({"op": "request.make", "link": link("Ana's phone")})), "invalid");
    let offer = phone.ok(json!({"op": "request.make", "link": link("")}))["offer"].clone();
    let mut mac = Sim::new(1, "macos");
    let read = mac.ok(json!({"op": "request.read", "offer": offer}));
    assert_eq!((read["link"].clone(), read["platform"].clone()), (json!(link("")), json!("android")));
    mac.now += 601_000;
    assert_eq!(mac.error(json!({"op": "request.read", "offer": offer})), "expired");
    assert_eq!(mac.error(json!({"op": "request.read", "offer": "AAAA"})), "invalid");
}

#[test]
fn nothing_secret_is_shown_and_an_unreadable_state_is_kept() {
    let mut mac = Sim::new(1, "macos");
    mac.ok(json!({"op": "start", "via": "account"}));
    let state: Value = serde_json::from_str(mac.state.as_ref().unwrap()).unwrap();
    let copy = mac.ok(json!({"op": "export"}))["copy"].to_string();
    for secret in [state["seed"].as_str().unwrap(), state["keys"][0].as_str().unwrap()] {
        assert!(!copy.contains(secret) && !mac.status.to_string().contains(secret) && !mac.trust.to_string().contains(secret));
    }
    mac.ok(json!({"op": "recovery.saved"}));
    assert!(mac.stored()["recoveryKey"].is_null());
    for broken in ["{", "[]", r#"{"version":2}"#, r#"{"version":1,"mode":"on","list":"AAAA"}"#] {
        assert_eq!(engine::run(&mac.me, Some(broken), 1, &json!({"op": "status"}), &mut &mac.who)["error"], "state", "{broken}");
    }
}

#[test]
fn two_listed_devices_share_a_secret_nobody_else_has() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 0, "account", "all", false);
    let with = |a: &mut Sim, b: &str| a.ok(json!({"op": "pair.secret", "deviceId": b}))["pairSecret"].clone();
    let ids: Vec<String> = [&mac, &phone, &pc].iter().map(|s| s.me.device_id.clone()).collect();
    assert_eq!(with(&mut mac, &ids[1]), with(&mut phone, &ids[0]));
    assert_ne!(with(&mut mac, &ids[1]), with(&mut mac, &ids[2]));
    assert_eq!(mac.error(json!({"op": "pair.secret", "deviceId": ids[0]})), "unknown_device");
    assert!(Keys::device(&[1; 32]).pair_secret(&[0; 32], ("a", "b")).is_none());
}

// MARK: hosts that sign themselves

#[test]
fn a_host_signs_with_its_own_key_in_two_steps() {
    let who = Identity::new(1);
    let me = json!({"deviceId": uuid_text(&who.id), "key": b64::std_encode(&who.key()), "platform": "android", "name": "Phone"});
    let call = json!({"c": "account", "state": null, "me": me, "now": 5, "cmd": {"op": "start", "via": "account"}});
    let ask = call::command(&call).unwrap();
    let to_sign: Vec<Vec<u8>> = ask["sign"].as_array().unwrap().iter().map(|s| b64::std_decode(s.as_str().unwrap()).unwrap()).collect();
    assert_eq!(to_sign.len(), 3, "the start, the name and the box key");
    assert!(ask["state"].is_null() && ask["recoveryKey"].is_null(), "nothing has happened yet");
    let finish = |signatures: Vec<String>| call::command(&json!({"c": "account.signed", "resume": ask["resume"], "signatures": signatures})).unwrap();
    let good: Vec<String> = to_sign.iter().map(|d| b64::std_encode(&who.sign(d))).collect();
    let done = finish(good.clone());
    assert_eq!(done["ok"], true);
    assert!(done["state"].is_string() && done["recoveryKey"].is_string());
    let list = List::anchor(&b64::url_decode(serde_json::from_str::<Value>(done["state"].as_str().unwrap()).unwrap()["list"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(list.view().members.len(), 1, "the signatures hold");
    let other = Identity::new(2);
    for bad in [vec![], vec![good[0].clone()], vec![good[1].clone(), good[0].clone(), good[2].clone()], to_sign.iter().map(|d| b64::std_encode(&other.sign(d))).collect()] {
        assert_eq!(finish(bad)["error"], "invalid");
    }
    let status = call::command(&json!({"c": "account", "state": done["state"], "me": me, "now": 6, "cmd": {"op": "status"}})).unwrap();
    assert!(status["sign"].is_null() && status["status"]["state"] == "on");
    assert!(call::command(&json!({"c": "invite.make"})).is_none());
}

// MARK: vectors made by protocol/tools/account_vectors.py, which shares no code with this

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../../protocol/test-vectors/account-v1.json")).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    b64::url_decode(v.as_str().unwrap()).unwrap()
}

#[test]
fn vectors_recovery_key_and_device_keys() {
    let v = vectors();
    for r in v["recovery"].as_array().unwrap() {
        let key = RecoveryKey::from_bytes(bytes(&r["secret"]).try_into().unwrap());
        assert_eq!(key.text(), r["text"].as_str().unwrap());
        let public = recovery::public(&key.keys());
        assert_eq!(json!([b64::url_encode(&public.sign), b64::url_encode(&public.seal), b64::url_encode(&public.write)]), json!([r["sign"], r["seal"], r["write"]]));
    }
    for r in v["recoveryTexts"].as_array().unwrap() {
        let got = RecoveryKey::read(r["text"].as_str().unwrap()).map(|_| "ok").unwrap_or_else(|e| e.as_str());
        assert_eq!(got, r["expect"].as_str().unwrap(), "{}", r["text"]);
    }
    for d in v["devices"].as_array().unwrap() {
        let keys = Keys::device(&bytes(&d["seed"]).try_into().unwrap());
        assert_eq!((b64::url_encode(&keys.seal), b64::url_encode(&keys.write_public())), (d["seal"].as_str().unwrap().into(), d["write"].as_str().unwrap().into()));
        let platform = Platform::read(d["platform"].as_str().unwrap()).unwrap();
        let key = b64::std_decode(d["key"].as_str().unwrap()).unwrap().try_into().unwrap();
        let device = Device { id: uuid_bytes(d["deviceId"].as_str().unwrap()).unwrap(), key, seal: keys.seal, write: keys.write_public(), platform, name: "x".into() };
        assert_eq!(b64::url_encode(&device.member()), d["member"].as_str().unwrap());
    }
}

#[test]
fn vectors_lists() {
    for l in vectors()["lists"].as_array().unwrap() {
        let name = l["name"].as_str().unwrap();
        let blob = bytes(&l["blob"]);
        if let Some(e) = l["error"].as_str() {
            assert_eq!(List::anchor(&blob).map(|_| "read").unwrap_or_else(|f| f.as_str()), e, "{name}");
            continue;
        }
        let list = List::anchor(&blob).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(b64::url_encode(&list.encode()), l["kept"].as_str().unwrap(), "{name}: one encoding, and nothing that says nothing");
        let v = list.view();
        let names = |m: &[list::Member]| json!(m.iter().map(|m| m.device.name.clone()).collect::<Vec<_>>());
        assert_eq!(names(&v.members), l["members"], "{name}");
        assert_eq!(names(&v.waiting), l["waiting"], "{name}");
        let mut removed: Vec<String> = v.removed.iter().map(|(_, d)| d.name.clone()).collect();
        removed.sort_unstable();
        assert_eq!(json!(removed), l["removed"], "{name}");
        assert_eq!(json!(v.recovery.map(|r| b64::url_encode(&r.sign))), l["recovery"], "{name}");
        assert_eq!(json!(b64::url_encode(&v.out)), l["out"], "{name}");
    }
}

#[test]
fn vectors_box_and_signed_data() {
    let v = vectors();
    let b = &v["box"];
    let device = Keys::device(&bytes(&b["seed"]).try_into().unwrap());
    let paper = RecoveryKey::read(b["recoveryKey"].as_str().unwrap()).unwrap().keys();
    for keys in [&device, &paper] {
        let c = locked::open(&bytes(&b["bytes"]), keys, &[]).unwrap();
        assert_eq!(b64::url_encode(&c.key), b["boxKey"].as_str().unwrap());
        assert_eq!((b64::url_encode(&c.list), json!(c.lock)), (b["list"].as_str().unwrap().into(), b["lock"].clone()));
        assert_eq!((c.settings, c.own), (b["settings"].clone(), b["own"].clone()));
        assert_eq!(c.extra, vec![(200, b"later".to_vec())], "a section of a newer build is kept");
        let list = List::anchor(&c.list).unwrap();
        let view = list.view();
        assert!(c.lock.holds(&view) && c.lock.key_id() == Some(key_id(&c.key)));
        let (mut settings, mut own) = (BTreeMap::new(), BTreeMap::new());
        assert_eq!(data::merge_settings(&mut settings, &b["settings"], &list.first, &view, b["now"].as_u64().unwrap()).len(), b["settingsThatCount"].as_u64().unwrap() as usize);
        assert!(data::merge_own(&mut own, &b["own"], |t| view.member(t).map(|m| m.device.key), b["now"].as_u64().unwrap()));
    }
    assert_eq!(locked::open(&bytes(&b["bytes"]), &Keys::device(&[0; 32]), &[]).err(), Some(Fault::NotListed));
}

/// The stored state as the first build with accounts wrote it (docs/upgrade-policy.md). Never edit the fixture: add one.
#[test]
fn migration_state_v1_is_read_whole() {
    let f: Value = serde_json::from_str(include_str!("../../../../protocol/test-vectors/migrations/client/account.v1.json")).unwrap();
    let me: Me = serde_json::from_value(f["me"].clone()).unwrap();
    let who = Identity::new(1);
    let run = |op: Value| engine::run(&me, Some(&f["state"].to_string()), f["now"].as_u64().unwrap(), &op, &mut &who);
    let status = run(json!({"op": "status"}));
    assert_eq!((status["ok"].clone(), status["status"]["state"].clone()), (json!(true), json!("on")), "{status}");
    assert_eq!(status["status"]["keyMissing"], false);
    assert_eq!(json!(status["trust"]["members"].as_array().unwrap().iter().map(|m| m["name"].clone()).collect::<Vec<_>>()), f["members"]);
    assert_eq!(run(json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"], "merge");
}

mod whole;
