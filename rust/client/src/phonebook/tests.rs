//! Contacts and call history against protocol/test-vectors/contacts-sync-v1.json (what this device reads from the phone
//! and writes to it, number keys and search), and what a page does to the copy kept here.

use super::*;

const ID: &str = "5b6c7d8e-9f01-4a2b-8c3d-4e5f60718293";

fn doc() -> Value {
    serde_json::from_str(include_str!("../../../../protocol/test-vectors/contacts-sync-v1.json")).unwrap()
}

fn plaintext(v: &Value) -> Vec<u8> {
    match v.get("plaintextString").and_then(Value::as_str) {
        Some(raw) => raw.as_bytes().to_vec(),
        None => serde_json::to_vec(&v["plaintext"]).unwrap(),
    }
}

fn reads(group: &str, decode: impl Fn(&[u8]) -> Option<Value>) {
    let doc = doc();
    let list = doc[group].as_array().unwrap();
    assert!(list.len() > 5, "{group}");
    for v in list {
        assert_eq!(decode(&plaintext(v)).unwrap_or(json!("reject")), v["expect"], "{group}: {}", v["name"]);
    }
}

fn number_json(n: &Number) -> Value {
    json!({"address": n.address, "label": n.label})
}

#[test]
fn what_the_phone_sends_reads_as_the_vectors_say() {
    reads("status", |p| decode_status(p).map(|access| json!({"access": access})));
    reads("contactsPage", |p| {
        decode_contacts_page(p).map(|r| {
            let contacts: Vec<Value> =
                r.contacts.iter().map(|c| json!({"id": c.id, "name": c.name, "starred": c.starred, "numbers": c.numbers.iter().map(number_json).collect::<Vec<_>>(), "photo": c.photo})).collect();
            json!({"requestId": r.request_id, "contacts": contacts, "removed": r.removed, "cursor": r.cursor, "more": r.more, "reset": r.reset, "error": r.error})
        })
    });
    reads("photos", |p| {
        use base64::Engine;
        decode_photos_result(p).map(|r| {
            let photos: Vec<Value> =
                r.photos.iter().map(|(id, x)| json!({"id": id, "photo": x.photo, "bytes": base64::engine::general_purpose::STANDARD.decode(&x.data).unwrap().len()})).collect();
            json!({"requestId": r.request_id, "photos": photos, "error": r.error})
        })
    });
    reads("callsPage", |p| decode_calls_page(p).map(|r| {
        let calls: Vec<Value> = r.calls.iter().map(call_json).collect();
        json!({"requestId": r.request_id, "calls": calls, "present": r.present, "cursor": r.cursor, "more": r.more, "reset": r.reset, "error": r.error})
    }));
}

#[test]
fn requests_match_the_vectors_the_phone_decodes() {
    let doc = doc();
    let list = doc["request"].as_array().unwrap();
    let vector = |name: &str| list.iter().find(|v| v["name"] == json!(name)).unwrap_or_else(|| panic!("{name}"))["plaintext"].clone();
    assert_eq!(sync_request(ID, None), vector("contacts.sync, from the start"));
    assert_eq!(sync_request(ID, None), vector("calllog.sync, from the start"));
    assert_eq!(sync_request(ID, Some("1.9.0.7.0"))["since"], json!("1.9.0.7.0"));
    assert_eq!(photos_request(ID, &[7, 9]), vector("photos, two"));
}

#[test]
fn numbers_and_search_follow_the_vectors() {
    let doc = doc();
    for v in doc["numberKey"].as_array().unwrap() {
        assert_eq!(json!(number_key(v["number"].as_str().unwrap())), v["key"], "{}", v["name"]);
    }
    let mut cache = ContactsCache::default();
    for c in doc["search"]["contacts"].as_array().unwrap() {
        let numbers = c["numbers"].as_array().unwrap().iter().map(|n| Number { address: n.as_str().unwrap().into(), label: None }).collect();
        let id = c["id"].as_i64().unwrap();
        cache.contacts.insert(id, Contact { id, name: c["name"].as_str().unwrap().into(), starred: c["starred"].as_bool().unwrap(), numbers, photo: None });
    }
    for v in doc["search"]["queries"].as_array().unwrap() {
        let query = v["query"].as_str().unwrap();
        let found: Vec<i64> =
            cache.ordered().into_iter().filter(|id| matches(query, &cache.contacts[id].name, &mut cache.contacts[id].numbers.iter().map(|n| n.address.as_str()))).collect();
        assert_eq!(json!(found), v["ids"], "{}", v["name"]);
    }
}

fn call(id: i64, date: i64) -> Call {
    Call { id, address: "100200".into(), name: None, kind: "incoming".into(), date, duration: 0, sim: None }
}

fn calls_page(calls: Vec<Call>, present: Option<Vec<(i64, i64)>>) -> CallsPage {
    CallsPage { request_id: ID.into(), calls, present, cursor: Some("c".into()), more: false, reset: false, error: None }
}

/// A call deleted on the phone goes here; a page that says nothing about what is left deletes nothing.
#[test]
fn deleted_calls_go() {
    let mut cache = HistoryCache::default();
    cache.apply(&calls_page(vec![call(1, 10), call(2, 20), call(3, 30), call(7, 70)], None));
    assert_eq!(cache.newest().iter().map(|c| c.id).collect::<Vec<_>>(), [7, 3, 2, 1]);
    cache.apply(&calls_page(vec![], None));
    assert_eq!(cache.calls.len(), 4);
    cache.apply(&calls_page(vec![], Some(vec![(2, 3), (8, 9)])));
    assert_eq!(cache.newest().iter().map(|c| c.id).collect::<Vec<_>>(), [3, 2]);
    cache.apply(&calls_page(vec![], Some(vec![])));
    assert!(cache.calls.is_empty());
}

#[test]
fn only_the_newest_calls_are_kept() {
    let mut cache = HistoryCache::default();
    cache.apply(&calls_page((1..=MAX_CALLS as i64 + 5).map(|n| call(n, n)).collect(), None));
    assert_eq!(cache.calls.len(), MAX_CALLS);
    assert!(!cache.calls.contains_key(&5) && cache.calls.contains_key(&6));
}
