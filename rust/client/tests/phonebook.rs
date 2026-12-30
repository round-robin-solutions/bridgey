//! Contacts and call history kept here, between two session clients: a "PC" and a simulated phone that answers contacts.*
//! and calllog.* with a canned address book and call log (Client::simulate_phone_for_tests).

mod common;

use bridgey_core::phone::Area;
use bridgey_core::{MemoryStorage, Storage};
use common::{features, pair, Codes, Peer};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

const CONTACTS: &str = "contacts_sync_draft1";
const HISTORY: &str = "call_history_sync_draft1";

/// A PC that keeps `keys` for the phone, connected, with the phone's own switches on.
fn setup(keys: &[&str]) -> (Peer, Peer, Arc<MemoryStorage>) {
    let storage = Arc::new(MemoryStorage::default());
    let (pc, phone) = (Peer::start("Windows PC", storage.clone(), 0, Codes::Accept), Peer::new("Test phone"));
    phone.client.simulate_phone_for_tests(true);
    for key in [CONTACTS, HISTORY, "sms_draft1"] {
        phone.client.set_feature(None, key, true).unwrap();
    }
    pc.client.set_feature(None, "sms_draft1", true).unwrap();
    pair(&pc, &phone);
    for key in keys {
        pc.client.set_feature(Some(&phone.id()), key, true).unwrap();
    }
    (pc, phone, storage)
}

fn ask(pc: &Peer, phone: &Peer, area: Area, command: Value) -> Value {
    let answer = pc.client.phone(area, &phone.id(), &command);
    assert_eq!(answer["ok"], json!(true), "{command}: {answer}");
    answer
}

fn state(pc: &Peer, phone: &Peer) -> Value {
    ask(pc, phone, Area::Phonebook, json!({"op": "state"}))
}

fn wait_for(what: &str, f: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + common::WAIT;
    while !f() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn names_and_calls_work_with_the_phone_away() {
    let (pc, phone, _) = setup(&[CONTACTS, HISTORY]);
    wait_for("both copies", || {
        let s = state(&pc, &phone);
        s["contacts"]["count"] == json!(2) && s["history"]["count"] == json!(2) && s["contacts"]["syncing"] == json!(false)
    });
    wait_for("Anna's photo", || ask(&pc, &phone, Area::Phonebook, json!({"op": "photo", "id": 7}))["data"].is_string());

    let id = phone.id();
    phone.stop();
    wait_for("the phone is away", || pc.client.phone(Area::Phonebook, &id, &json!({"op": "state"}))["contacts"]["available"] == json!(false));
    let away = |area: Area, command: Value| pc.client.phone(area, &id, &command);
    let found = away(Area::Phonebook, json!({"op": "search", "query": "kap"}));
    assert_eq!(found["contacts"][0]["name"], json!("Anna Kapoor"));
    assert_eq!(away(Area::Phonebook, json!({"op": "name", "address": "07700 900123"}))["name"], json!("Anna Kapoor"));
    // The Calls window: the kept history, with the contact's name, and contacts for what is typed.
    let rows = away(Area::Calls, json!({"op": "rows", "query": ""}));
    assert_eq!(rows["rows"][0]["name"], json!("Anna Kapoor"));
    assert_eq!(rows["rows"][0]["sim"], json!("EE"));
    assert_eq!(away(Area::Calls, json!({"op": "rows", "query": "rohan"}))["rows"][0]["rowId"], json!("c:9"));
    // New message: names without the phone.
    assert_eq!(away(Area::Sms, json!({"op": "contacts", "query": "rohan"}))["ok"], json!(true));
}

/// Each switch has its own copy, and turning one off deletes that copy at once, in storage too.
#[test]
fn a_switch_off_deletes_its_copy_only() {
    let (pc, phone, storage) = setup(&[CONTACTS, HISTORY]);
    wait_for("both copies", || state(&pc, &phone)["contacts"]["kept"] == json!(true) && state(&pc, &phone)["history"]["kept"] == json!(true));
    let stored = |prefix: &str| storage.load(&format!("{prefix}-{}", phone.id())).unwrap().is_some();
    wait_for("stored", || stored("contacts") && stored("calllog"));

    pc.client.set_feature(Some(&phone.id()), CONTACTS, false).unwrap();
    assert!(!stored("contacts") && !stored("contact-photos"));
    let s = state(&pc, &phone);
    assert_eq!((&s["contacts"]["count"], &s["history"]["count"]), (&json!(0), &json!(2)));

    // Off on the phone does the same here.
    phone.client.set_feature(None, HISTORY, false).unwrap();
    wait_for("the history is gone", || !stored("calllog") && state(&pc, &phone)["history"]["kept"] == json!(false));
}

/// Nothing is asked for or kept until this device's own switch for that phone is on.
#[test]
fn off_until_chosen_here() {
    let (pc, phone, _) = setup(&[]);
    pc.wait("the phone's map", features(&phone.id()));
    std::thread::sleep(Duration::from_millis(300));
    let s = state(&pc, &phone);
    assert_eq!((&s["contacts"]["kept"], &s["history"]["kept"]), (&json!(false), &json!(false)));
    assert_eq!((&s["contacts"]["access"], &s["history"]["access"]), (&Value::Null, &Value::Null));
}

/// Delete now: gone, and not copied again while the phone stays connected.
#[test]
fn delete_now_stays_empty_until_the_next_connection() {
    let (pc, phone, _) = setup(&[CONTACTS]);
    wait_for("contacts", || state(&pc, &phone)["contacts"]["count"] == json!(2));
    ask(&pc, &phone, Area::Phonebook, json!({"op": "delete", "what": "contacts"}));
    ask(&pc, &phone, Area::Phonebook, json!({"op": "refresh"}));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(state(&pc, &phone)["contacts"]["count"], json!(0));
}
