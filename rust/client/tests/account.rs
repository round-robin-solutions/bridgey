//! Accounts between real clients on one machine (`account_draft1`): the code, the yes, the list reaching a device that was
//! never paired with the new one, and a removal reaching everybody. The rules have their own tests in rust/proto.

mod common;

use bridgey_core::phone::Area;
use bridgey_core::{Event, MemoryStorage, Storage};
use common::{connected, Codes, Peer};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn ok(p: &Peer, op: Value) -> Value {
    let reply = p.client.account(&op);
    assert_eq!(reply["ok"], true, "{op}: {reply}");
    for hidden in ["state", "send", "news"] {
        assert!(reply[hidden].is_null(), "{hidden} stays in the library");
    }
    reply
}

fn heard(p: &Peer, what: &str) -> Value {
    p.wait(what, |e| match e {
        Event::Phone { area: Area::Account, what: w, json, .. } if w == what => serde_json::from_str(json).ok(),
        _ => None,
    })
}

fn until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + common::WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// How `p` sees `other` in its snapshot.
fn device(p: &Peer, other: &str) -> Option<Value> {
    p.client.snapshot()["devices"].as_array().unwrap().iter().find(|d| d["deviceId"] == other).cloned()
}

fn state(p: &Peer) -> Value {
    p.client.snapshot()["account"]["state"].clone()
}

fn on(name: &str) -> Peer {
    Peer::with_accounts(name, Arc::new(MemoryStorage::default()))
}

/// `ACCOUNTS_ENABLED=0`: nothing of accounts is shown to another device, stored, answered or told to the app, also when that
/// device has them and asks.
#[test]
fn without_the_switch_nothing_of_accounts_exists() {
    let storage = Arc::new(MemoryStorage::default());
    let mut config = bridgey_core::Config::new("Off", "linux");
    (config.port, config.discovery, config.accounts) = (0, false, false);
    let (off, asks) = (Peer::with(config, storage.clone(), Codes::Accept), on("On"));
    for op in ["status", "start", "join.start", "tailscale", "data", "own.put"] {
        assert_eq!(off.client.account(&json!({"op": op, "via": "account"}))["error"], "unavailable", "{op}");
        assert_eq!(off.client.phone(Area::Account, "", &json!({"op": op, "via": "account"}))["error"], "unavailable", "{op}");
    }
    ok(&asks, json!({"op": "start", "via": "account"}));
    off.client.allow_pairing(Duration::from_secs(60));
    asks.client.pair(None, Some("127.0.0.1"), off.client.port()).unwrap();
    asks.wait("connected", connected(&off.id()));
    ok(&asks, json!({"op": "invite.paired", "deviceId": off.id(), "unlocked": true}));
    for kind in ["account.invite", "account.join", "account.list"] {
        asks.client.send_raw_for_tests(&off.id(), kind, r#"{"version":1,"via":"account"}"#).unwrap();
    }
    std::thread::sleep(Duration::from_millis(500));
    // Not even as off: the key is not in what it sends.
    assert!(device(&asks, &off.id()).unwrap()["remote"].as_object().unwrap().keys().all(|k| k != "account_draft1"));
    assert!(state(&off).is_null() && storage.load("account").unwrap().is_none());
    assert!(!off.saw(|e| matches!(e, Event::Phone { area: Area::Account | Area::Settings, .. })));
    assert_eq!(ok(&asks, json!({"op": "status"}))["trust"]["members"].as_array().unwrap().len(), 1);
    asks.stop();
    off.stop();
}

/// `b` joins through `a`, which gives its yes together with the code, before the request can have come.
fn join(a: &Peer, b: &Peer, scope: &str) {
    ok(b, json!({"op": "join.start", "via": "account"}));
    b.client.allow_pairing(Duration::from_secs(60));
    let pairing = a.client.pair(None, Some("127.0.0.1"), b.client.port()).unwrap();
    a.wait("paired", |e| matches!(e, Event::PairingFinished { pairing: p, ok: true, .. } if *p == pairing).then_some(()));
    ok(a, json!({"op": "approve", "deviceId": b.id(), "scope": scope, "unlocked": true}));
    heard(b, "joined");
}

#[test]
fn a_yes_on_one_device_reaches_the_others_and_so_does_a_removal() {
    let (a, b, c) = (on("First"), on("Second"), on("Third"));
    assert!(!a.client.snapshot()["account"]["state"].is_string(), "nothing before it is turned on");
    let started = ok(&a, json!({"op": "start", "via": "account"}));
    assert_eq!(started["recoveryKey"].as_str().unwrap().len(), 34);
    heard(&a, "write");
    join(&a, &b, "all");
    until("B is on the list", || state(&b) == "on");
    // C joins through B. A and C never compare a code and never pair.
    join(&b, &c, "all");
    until("A knows C, and could find it away from home", || device(&a, &c.id()).is_some_and(|d| d["away"] == true));
    until("C knows A", || device(&c, &a.id()).is_some());
    assert_eq!(heard(&a, "added")["here"], true);
    let at_a = device(&a, &c.id()).unwrap();
    assert_eq!((at_a["account"].clone(), at_a["name"].clone(), at_a["away"].clone()), (json!(true), json!("Third"), json!(true)));
    // Ordinary defaults, and no screen: a changed default does not turn it on either.
    assert_eq!(at_a["local"]["clipboard"], true);
    a.client.set_feature(None, "screen_control_draft1", true).unwrap();
    for held in ["screen_draft1", "screen_control_draft1", "phone_control_draft1", "remote_input_draft1", "mac_actions_draft1"] {
        assert_eq!(device(&a, &c.id()).unwrap()["local"][held], false, "{held}");
    }
    // They connect with the keys the list gave them.
    a.client.add_discovered(Some(&c.id()), "Third", Some("linux"), "127.0.0.1", c.client.port()).unwrap();
    a.wait("A and C", connected(&c.id()));

    // B brought C. The person is asked about that, and until then nothing happens.
    let ask = a.client.account(&json!({"op": "remove", "deviceId": b.id(), "unlocked": true}));
    assert_eq!((ask["error"].clone(), ask["devices"][0]["deviceId"].clone()), (json!("brought"), json!(c.id())));
    assert!(device(&a, &b.id()).is_some());
    ok(&a, json!({"op": "remove", "deviceId": b.id(), "keep": [c.id()], "unlocked": true}));
    assert!(device(&a, &b.id()).is_none(), "at once here");
    assert!(device(&a, &c.id()).is_some());
    until("C drops B", || device(&c, &b.id()).is_none());
    assert_eq!(heard(&c, "removed")["deviceId"], json!(b.id()));
    // B has not heard of it. The next time it reaches one of them it is told, and nothing else gets through.
    b.client.network_changed();
    assert_eq!(heard(&b, "removed")["deviceId"], json!(b.id()));
    until("B is off", || state(&b) == "removed");
    until("and let go", || a.client.snapshot()["devices"].as_array().unwrap().len() == 1 && device(&a, &b.id()).is_none());
    let met = |p: &Peer| p.saw(|e| matches!(e, Event::Connected { device_id, .. } if *device_id == b.id()));
    a.clear();
    c.clear();
    std::thread::sleep(Duration::from_millis(500));
    assert!(!met(&a) && !met(&c));
    for p in [a, b, c] {
        p.stop();
    }
}

#[test]
fn only_this_device_stays_there_and_the_host_cannot_speak_for_others() {
    let (a, b, c) = (on("First"), on("Second"), on("Third"));
    ok(&a, json!({"op": "start", "via": "account"}));
    join(&a, &c, "all");
    until("C is on", || state(&c) == "on");
    join(&a, &b, "device");
    until("B hears its scope", || state(&b) == "device");
    std::thread::sleep(Duration::from_millis(300));
    assert!(device(&c, &b.id()).is_none(), "nobody else hears of it");
    for (at, other) in [(&a, &b), (&b, &a)] {
        let seen = device(at, &other.id()).unwrap();
        assert_eq!((seen["account"].clone(), seen["accountScope"].clone()), (json!(false), json!("device")));
    }
    for op in ["join.paired", "vouched", "connected", "receive", "forget"] {
        assert_eq!(a.client.account(&json!({"op": op, "device": {"deviceId": b.id(), "key": "x"}}))["error"], "invalid", "{op}");
    }
    assert_eq!(a.client.account(&json!({"op": "approve", "deviceId": b.id(), "scope": "all"}))["error"], "needs_unlock");
    // Later, for all of them, with no new code.
    ok(&a, json!({"op": "approve", "deviceId": b.id(), "scope": "all", "unlocked": true}));
    until("C knows B", || device(&c, &b.id()).is_some());
    until("and B is for all", || device(&a, &b.id()).unwrap()["accountScope"] == "all" && device(&b, &a.id()).unwrap()["accountScope"] == "all");
    // Forgetting is for one device alone, and the list does not bring it back.
    c.client.forget(&b.id()).unwrap();
    ok(&c, json!({"op": "status"}));
    assert!(device(&c, &b.id()).is_none() && device(&a, &b.id()).is_some());
    for p in [a, b, c] {
        p.stop();
    }
}

#[test]
fn the_list_survives_a_restart_and_an_unreadable_one_is_kept() {
    let storage = Arc::new(MemoryStorage::default());
    let a = Peer::with_accounts("First", storage.clone());
    let b = on("Second");
    ok(&a, json!({"op": "start", "via": "tailscale"}));
    ok(&b, json!({"op": "join.start", "via": "tailscale"}));
    b.client.allow_pairing(Duration::from_secs(60));
    a.client.pair(None, Some("127.0.0.1"), b.client.port()).unwrap();
    heard(&a, "join_request");
    // Two computers on one machine: its Tailscale cannot vouch for a loopback address, so B waits and gets nothing.
    let reply = ok(&a, json!({"op": "approve", "deviceId": b.id(), "scope": "all", "unlocked": true}));
    assert_eq!(reply["waiting"], true);
    until("B waits", || state(&b) == "waiting");
    assert_eq!(reply["trust"]["members"].as_array().unwrap().len(), 1);
    a.stop();
    let a = Peer::with_accounts("First", storage.clone());
    assert_eq!(state(&a), "on");
    a.stop();
    storage.store("account", br#"{"version":99}"#).unwrap();
    let a = Peer::with_accounts("First", storage.clone());
    assert_eq!(a.client.account(&json!({"op": "start", "via": "account"}))["error"], "state");
    assert_eq!(storage.load("account").unwrap().unwrap(), br#"{"version":99}"#);
    a.stop();
    b.stop();
}

/// Through an account the link goes by the box service, which must not learn a name (`request.make` refuses one).
#[test]
fn an_invite_can_leave_the_name_out() {
    let a = on("Ana's laptop");
    a.client.set_connect(true, Some("ws://127.0.0.1:9/v1/ws")).unwrap();
    ok(&a, json!({"op": "join.start", "via": "account"}));
    let named = a.client.invite(&json!({"op": "make"}));
    assert_eq!(a.client.account(&json!({"op": "request.make", "link": named["link"]}))["error"], "invalid");
    let bare = a.client.invite(&json!({"op": "make", "name": ""}));
    assert_eq!(bare["ok"], true, "{bare}");
    let offer = ok(&a, json!({"op": "request.make", "link": bare["link"]}))["offer"].clone();
    assert_eq!(ok(&a, json!({"op": "request.read", "offer": offer}))["link"], bare["link"]);
    a.stop();
}

/// A person pairs a device again that the list took off: it stays, for this device alone.
#[test]
fn pairing_again_after_a_removal_holds() {
    let (a, b) = (on("First"), on("Second"));
    ok(&a, json!({"op": "start", "via": "account"}));
    join(&a, &b, "all");
    until("B is on", || state(&b) == "on");
    ok(&a, json!({"op": "remove", "deviceId": b.id(), "unlocked": true}));
    assert!(device(&a, &b.id()).is_none());
    a.clear();
    b.clear();
    a.client.allow_pairing(Duration::from_secs(60));
    b.client.pair(None, Some("127.0.0.1"), a.client.port()).unwrap();
    a.wait("paired again", |e| matches!(e, Event::PairingFinished { ok: true, .. }).then_some(()));
    for _ in 0..3 {
        ok(&a, json!({"op": "status"}));
    }
    assert!(device(&a, &b.id()).is_some());
    assert_eq!(device(&a, &b.id()).unwrap()["account"], false);
    a.stop();
    b.stop();
}

/// A device with choices of its own joins: it is asked, and until then nothing of it reaches the others.
#[test]
fn joining_never_puts_old_choices_over_the_lists() {
    let (a, b) = (on("First"), on("Second"));
    ok(&a, json!({"op": "start", "via": "account"}));
    let begin = |d: &Peer, value: &str| d.client.phone(Area::Settings, "", &json!({"op": "start", "values": {"files.folder_conflict": value}, "defaults": {"files.folder_conflict": "ask"}}));
    assert_eq!(begin(&a, "merge")["ok"], true);
    assert_eq!(begin(&b, "replace")["ok"], true);
    until("A's choice is on the list", || ok(&a, json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"] == "merge");
    join(&a, &b, "all");
    let open = || b.client.phone(Area::Settings, "", &json!({"op": "state"}))["questions"].clone();
    until("B is asked about the list, and about no single device", || open() == json!([{"deviceId": "list", "name": ""}]));
    assert_eq!(ok(&a, json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"], "merge");
    assert_eq!(b.client.phone(Area::Settings, "", &json!({"op": "answer", "device": "list", "use": true}))["ok"], true);
    b.wait("A's value at B", |e| matches!(e, Event::Phone { area: Area::Settings, what, json, .. } if what == "apply" && json.contains("merge")).then_some(()));
    a.stop();
    b.stop();
}

/// Settings sync over the list: B and C never pair with a code, and a setting changed on one reaches the other signed.
#[test]
fn a_setting_changed_on_one_device_reaches_all_on_the_list() {
    let (a, b, c) = (on("First"), on("Second"), on("Third"));
    ok(&a, json!({"op": "start", "via": "account"}));
    for d in [&a, &b, &c] {
        let begun = d.client.phone(Area::Settings, "", &json!({"op": "start", "values": {"files.folder_conflict": "ask"}, "defaults": {"files.folder_conflict": "ask"}}));
        assert_eq!(begun["ok"], true, "{begun}");
    }
    join(&a, &b, "all");
    join(&a, &c, "all");
    until("all three", || [&a, &b, &c].iter().all(|d| d.client.snapshot()["account"]["devices"] == 3));
    let set = b.client.phone(Area::Settings, "", &json!({"op": "set", "values": {"files.folder_conflict": "merge"}}));
    assert_eq!(set["ok"], true, "{set}");
    let applied = c.wait("the setting at C", |e| match e {
        Event::Phone { area: Area::Settings, what, json, .. } if what == "apply" => serde_json::from_str::<Value>(json).ok().filter(|j| j["values"]["files.folder_conflict"] == "merge"),
        _ => None,
    });
    assert!(applied.is_object());
    let signed = ok(&c, json!({"op": "data"}))["settings"]["files.folder_conflict"].clone();
    assert_eq!((signed["value"].clone(), signed["deviceId"].clone()), (json!("merge"), json!(b.id())));
    for d in [a, b, c] {
        d.stop();
    }
}
