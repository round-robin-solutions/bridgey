//! A guest link between two clients on one machine (docs/protocol.md "Guests"): the side that chose guest asks for each
//! file, takes text to read, drops everything else also from a device that ignores being a guest, and ends the link with
//! the record on both sides. The rules on their own (allow list, clock, restart) are in src/guest.rs and src/trust.rs.

use bridgey_core::{Client, ClientError, Config, Event, MemoryStorage, Next, SendStatus, Storage};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct Peer {
    client: Arc<Client>,
    storage: Arc<MemoryStorage>,
    log: Arc<(Mutex<Vec<Event>>, Condvar)>,
    pump: Option<std::thread::JoinHandle<()>>,
    dir: PathBuf,
}

impl Peer {
    /// `guest`: this person confirms the code as a guest, for an hour.
    fn new(name: &str, guest: bool) -> Peer {
        let dir = std::env::temp_dir().join(format!("bridgey-guest-{}", bridgey_core::crypto::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = Config::new(name, "linux");
        config.accounts = true;
        config.port = 0;
        config.discovery = false;
        config.receive_dir = Some(dir.join("received"));
        config.defaults.set("files", true);
        config.defaults.set("links", true);
        let storage = Arc::new(MemoryStorage::default());
        let client = Arc::new(Client::start(config, storage.clone()).expect("client starts"));
        let log: Arc<(Mutex<Vec<Event>>, Condvar)> = Arc::default();
        let pump = {
            let (client, log) = (client.clone(), log.clone());
            std::thread::spawn(move || loop {
                match client.next_event(Duration::from_millis(200)) {
                    Next::Event(e) => {
                        if let Event::PairingCode { pairing, .. } = &e {
                            let _ = if guest { client.confirm_pairing_as_guest(*pairing, 3_600) } else { client.confirm_pairing(*pairing, true) };
                        }
                        log.0.lock().unwrap().push(e);
                        log.1.notify_all();
                    }
                    Next::Timeout => {}
                    Next::Closed => return,
                }
            })
        };
        Peer { client, storage, log, pump: Some(pump), dir }
    }

    fn id(&self) -> String {
        self.client.device_id().to_string()
    }

    fn wait<T>(&self, what: &str, f: impl Fn(&Event) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut events = self.log.0.lock().unwrap();
        loop {
            if let Some(found) = events.iter().find_map(&f) {
                return found;
            }
            let now = Instant::now();
            assert!(now < deadline, "{what}: not seen; events: {:#?}", *events);
            events = self.log.1.wait_timeout(events, deadline - now).unwrap().0;
        }
    }

    fn saw(&self, f: impl Fn(&Event) -> bool) -> bool {
        self.log.0.lock().unwrap().iter().any(f)
    }

    fn guest(&self) -> serde_json::Value {
        self.client.snapshot()["devices"][0]["guest"].clone()
    }

    fn stop(mut self) {
        self.client.stop();
        if let Some(p) = self.pump.take() {
            p.join().unwrap();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn pair(guest: &Peer, host: &Peer) {
    host.client.allow_pairing(Duration::from_secs(120));
    guest.client.pair(None, Some("127.0.0.1"), host.client.port()).unwrap();
    host.wait("connected", |e| matches!(e, Event::Connected { .. }).then_some(()));
    host.wait("the guest's features", |e| matches!(e, Event::Features { remote, .. } if remote.get("files")).then_some(()));
    guest.wait("the host's features", |e| matches!(e, Event::Features { remote, .. } if remote.get("files")).then_some(()));
}

/// Fails if a guest gets onto the person's own list, is asked to join it, or even learns that there is one.
#[test]
fn a_guest_stays_out_of_the_persons_list() {
    let (host, guest) = (Peer::new("Host", true), Peer::new("Guest", false));
    assert_eq!(host.client.account(&serde_json::json!({"op": "start", "via": "account"}))["ok"], true);
    pair(&guest, &host);
    for op in [
        serde_json::json!({"op": "approve", "deviceId": guest.id(), "scope": "all", "restricted": false, "unlocked": true}),
        serde_json::json!({"op": "approve", "deviceId": guest.id(), "scope": "device", "restricted": false, "unlocked": true}),
        serde_json::json!({"op": "invite.paired", "deviceId": guest.id(), "restricted": false, "unlocked": true}),
    ] {
        // Whatever the app says about it: the library knows that it is a guest.
        assert_eq!(host.client.account(&op)["error"], "restricted", "{op}");
    }
    assert_ne!(guest.client.snapshot()["devices"][0]["remote"]["account_draft1"], true);
    // A guest that asks all the same is not heard.
    assert_eq!(guest.client.account(&serde_json::json!({"op": "join.start", "via": "account"}))["ok"], true);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(host.client.snapshot()["account"]["devices"], 1);
    assert_eq!(guest.client.snapshot()["account"]["state"], "joining");
    assert!(!host.guest().is_null() && host.client.snapshot()["devices"][0]["account"] == false);
    host.stop();
    guest.stop();
}

#[test]
fn a_guest_sends_a_file_after_an_answer_and_text_and_both_sides_clean_up() {
    let (host, guest) = (Peer::new("Host", true), Peer::new("Guest", false));
    pair(&guest, &host);
    guest.wait("the guest hears it is one", |e| matches!(e, Event::GuestChanged { .. }).then_some(()));
    assert_eq!((host.guest()["own"].as_bool(), guest.guest()["own"].as_bool()), (Some(true), Some(false)));
    assert!((3_500..=3_600).contains(&guest.guest()["secondsLeft"].as_u64().unwrap()));

    let path = guest.dir.join("photo.jpg");
    std::fs::write(&path, b"a photo").unwrap();
    let sent = guest.client.send_file(&host.id(), &path, None, None).unwrap();
    let ask = host.wait("the file asks first", |e| match e {
        Event::GuestFile { transfer, name, size: 7, .. } if name == "photo.jpg" => Some(*transfer),
        _ => None,
    });
    assert!(!host.saw(|e| matches!(e, Event::FileIncoming { .. })), "nothing is taken before the answer");
    host.client.answer_guest_file(ask, true, false).unwrap();
    host.wait("saved under the same transfer", |e| matches!(e, Event::FileDone { transfer, .. } if *transfer == ask).then_some(()));
    guest.wait("confirmed", |e| matches!(e, Event::FileDone { transfer, .. } if *transfer == sent).then_some(()));

    let request = guest.client.send_guest_text(&host.id(), "Platform 4").unwrap();
    host.wait("the text to read", |e| matches!(e, Event::GuestText { text, .. } if text == "Platform 4").then_some(()));
    guest.wait("delivered", |e| matches!(e, Event::ClipboardSent { request: r, status: SendStatus::Delivered, .. } if *r == request).then_some(()));
    assert_eq!(guest.client.extend_guest(&host.id()), Err(ClientError::FeatureOff), "only the side that chose guest extends it");
    host.client.extend_guest(&guest.id()).unwrap();
    assert!(host.guest()["secondsLeft"].as_u64().unwrap() > 7_000);

    host.client.end_guest(&guest.id()).unwrap();
    guest.wait("ended there", |e| matches!(e, Event::GuestEnded { by_peer: true, .. }).then_some(()));
    for p in [&host, &guest] {
        assert_eq!(p.client.snapshot()["devices"].as_array().unwrap().len(), 0);
        let stored = String::from_utf8(p.storage.load("trust").unwrap().unwrap()).unwrap();
        assert!(!stored.contains("identityKey"), "the key is gone from the disk");
    }
    host.stop();
    guest.stop();
}

/// A guest resumes nothing: a file that was cut off ends there, and no list keeps it for later.
#[test]
fn a_file_to_a_guest_does_not_wait_to_go_on() {
    let (host, guest) = (Peer::new("Host", true), Peer::new("Guest", false));
    pair(&guest, &host);
    let path = host.dir.join("film.bin");
    std::fs::write(&path, vec![7u8; 6 << 20]).unwrap();
    host.client.set_send_limit_for_tests(2 << 20);
    let sent = host.client.send_file(&guest.id(), &path, None, None).unwrap();
    host.wait("some of it went", |e| matches!(e, Event::FileProgress { transfer, bytes, .. } if *transfer == sent && *bytes > 0).then_some(()));
    guest.client.set_lan_for_tests(false);
    let reason = host.wait("it ends", |e| match e {
        Event::FileFailed { transfer, reason, .. } if *transfer == sent => Some(reason.clone()),
        _ => None,
    });
    assert_ne!(reason, "waiting");
    let list = host.storage.load("send-resume").unwrap().map(|b| String::from_utf8(b).unwrap()).unwrap_or_default();
    assert!(!list.contains(&guest.id()), "{list}");
    host.stop();
    guest.stop();
}

#[test]
fn a_device_that_ignores_being_a_guest_gets_nothing_more() {
    let (host, guest) = (Peer::new("Host", true), Peer::new("Hostile", false));
    guest.client.ignore_guest_for_tests();
    pair(&guest, &host);
    let to = host.id();
    for (kind, payload) in [
        ("clipboard.update", "stolen focus"),
        ("ping.request", r#"{"version":1}"#),
        ("find.start", r#"{"alertId":"active"}"#),
        ("battery.update", r#"{"level":50,"isCharging":false}"#),
        ("notifications.post", "{}"),
        ("connect.addresses", r#"{"version":1,"port":42458,"addrs":[]}"#),
        // Update all, settings sync and the newer features: none of it for a guest.
        ("updates.start", r#"{"version":1,"requestId":"7f0c0c3e-9d2b-4a63-8a5e-0f4b3c1d2e6f","runId":"7e57d00d-0000-4000-8000-0000000000b1","forward":true}"#),
        ("settings.update", r#"{"version":1,"schema":1,"settings":{}}"#),
        ("contacts.status", r#"{"version":1,"access":"on"}"#),
        ("calllog.status", r#"{"version":1,"access":"on"}"#),
        ("screen.request", r#"{"version":1,"requestId":"7f0c0c3e-9d2b-4a63-8a5e-0f4b3c1d2e6f"}"#),
        ("media.state", r#"{"version":1,"playing":true,"position":0,"duration":0,"volume":10}"#),
        ("places.list", r#"{"version":1,"requestId":"7f0c0c3e-9d2b-4a63-8a5e-0f4b3c1d2e6f","purpose":"browse"}"#),
    ] {
        guest.client.send_raw_for_tests(&to, kind, payload).unwrap();
    }
    // A link still arrives after all of that, and only waits for the person, though it asks to be opened.
    let link = r#"{"version":1,"requestId":"7f0c0c3e-9d2b-4a63-8a5e-0f4b3c1d2e6f","feature":"links","action":"open","value":"https://example.com","sequence":1}"#;
    guest.client.send_raw_for_tests(&to, "quick.request", link).unwrap();
    host.wait("the link, not opened", |e| matches!(e, Event::Link { open: false, .. }).then_some(()));
    // The library's own word that Phone files does not work with this device is no message from it.
    let own_word = |e: &Event| matches!(e, Event::Phone { area: bridgey_core::phone::Area::PhoneFiles, what, json, .. } if what == "status" && json.contains(r#""available":false"#));
    assert!(!host.saw(|e| !own_word(e) && matches!(e, Event::Clipboard { .. } | Event::Ping { .. } | Event::FindRequested { .. } | Event::Battery { .. } | Event::Notification { .. } | Event::Phone { .. } | Event::Error { .. })));
    // What either side shows as on for the other is the guest list, so no host offers Phone files, folders or screens.
    let device = &host.client.snapshot()["devices"][0];
    for map in ["local", "remote"] {
        for (key, on) in device[map].as_object().unwrap() {
            assert!(on == false || bridgey_core::guest::SHOWN.contains(&key.as_str()), "{map} {key}");
        }
    }
    for key in ["contacts_sync_draft1", "call_history_sync_draft1", "sms_draft1", "screen_draft1"] {
        assert_eq!(host.client.set_feature(Some(&guest.id()), key, true), Err(ClientError::FeatureOff), "{key}");
    }
    // The host's own clipboard does not go out, whatever its default switches say.
    assert_eq!(host.client.send_clipboard(&guest.id(), "mine"), Err(ClientError::FeatureOff));

    host.client.end_guest(&guest.id()).unwrap();
    guest.wait("disconnected", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
    // It still holds its own record and dials again: a stranger now.
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(host.client.snapshot()["devices"].as_array().unwrap().len(), 0);
    host.stop();
    guest.stop();
}
