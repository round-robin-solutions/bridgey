//! This device's own screen on another device, between two session clients: an "iPhone" that shares (share.rs) and a
//! viewer that is the shipped viewing side, a computer's (screen.rs) or an Android phone's contract (display.rs). Also what
//! an iOS host needs around it: a device kept off, a session that offers one feature, and a computer's player.

mod common;

use bridgey_core::phone::Area;
use bridgey_core::share::FrameError;
use bridgey_core::Event;
use common::{connected, pair, Peer};
use serde_json::{json, Value};
use std::time::Duration;

fn setup(key: &str, lane: &str) -> (Peer, Peer) {
    let (iphone, viewer) = (Peer::new("Test iPhone"), Peer::new("Test viewer"));
    for p in [&iphone, &viewer] {
        p.client.set_feature(None, key, true).unwrap();
    }
    pair(&viewer, &iphone);
    let on = |p: &Peer| p.wait("the screen key", |e| matches!(e, Event::Features { remote, .. } if remote.get(key)).then_some(()));
    on(&iphone);
    on(&viewer);
    ok(&iphone, Area::Share, &viewer, json!({"op": "role", "lane": lane}));
    (iphone, viewer)
}

fn ok(from: &Peer, area: Area, to: &Peer, command: Value) -> Value {
    let answer = from.client.phone(area, &to.id(), &command);
    assert_eq!(answer["ok"], json!(true), "{command}: {answer}");
    answer
}

fn wait(peer: &Peer, area: Area, what: &str) -> Value {
    peer.wait(what, |e| match e {
        Event::Phone { area: a, what: w, json, .. } if *a == area && w == what => Some(serde_json::from_str(json).unwrap()),
        _ => None,
    })
}

fn stream_of(v: &Value) -> u64 {
    v["stream"].as_u64().unwrap()
}

#[test]
fn a_computer_asks_and_sees_this_devices_screen() {
    let (iphone, pc) = setup("screen_draft1", "phone");
    let request = ok(&pc, Area::Screen, &iphone, json!({"op": "request"}))["requestId"].clone();
    assert_eq!(wait(&iphone, Area::Share, "request")["requestId"], request, "the person is asked");
    assert_eq!(wait(&pc, Area::Screen, "status")["status"], json!("waiting"));
    ok(&iphone, Area::Share, &pc, json!({"op": "start", "width": 96, "height": 160}));
    let shown = wait(&pc, Area::Screen, "started");
    assert_eq!((shown["width"].as_u64(), shown["height"].as_u64()), (Some(96), Some(160)));
    assert_eq!((&shown["screenshots"], &shown["control"]["capable"]), (&json!(false), &json!(false)), "video, view only");
    let stream = stream_of(&wait(&iphone, Area::Share, "started"));
    wait(&iphone, Area::Share, "keyframe");

    let frames = bridgey_core::screen::sim_frames();
    assert_eq!(iphone.client.share_frame(stream, &frames[1].2, false, 0, 0), Ok(false), "nothing before a key frame");
    assert_eq!(iphone.client.share_frame(stream, b"not annex b", true, 0, 0), Err(FrameError::Invalid));
    for (n, (key, _, data)) in frames.iter().enumerate().take(5) {
        assert_eq!(iphone.client.share_frame(stream, data, *key, n as i64 * 33_000, 5), Ok(true), "frame {n}");
        let got = pc.client.screen_frame(stream_of(&shown), Duration::from_secs(5), 64 * 1024).unwrap().expect("the frame arrives");
        assert_eq!((&got.data, got.key, got.capture_micros), (data, *key, n as i64 * 33_000));
    }
    assert!(wait(&pc, Area::Screen, "stats")["fps"].as_u64().is_some());

    // The device turns: only a key frame may go next.
    iphone.clear();
    ok(&iphone, Area::Share, &pc, json!({"op": "geometry", "width": 160, "height": 96}));
    wait(&iphone, Area::Share, "keyframe");
    assert_eq!(iphone.client.share_frame(stream, &frames[1].2, false, 200_000, 0), Ok(false));
    assert_eq!(iphone.client.share_frame(stream, &frames[0].2, true, 233_000, 0), Ok(true));

    ok(&iphone, Area::Share, &pc, json!({"op": "stop", "reason": "ended"}));
    let stopped = wait(&pc, Area::Screen, "stopped");
    assert_eq!((&stopped["reason"], &stopped["by"]), (&json!("ended"), &json!("phone")));
    assert_eq!(iphone.client.share_frame(stream, &frames[0].2, true, 0, 0), Err(FrameError::Ended));
    iphone.stop();
    pc.stop();
}

#[test]
fn this_device_starts_and_the_viewer_stops() {
    let (iphone, pc) = setup("screen_draft1", "phone");
    ok(&iphone, Area::Share, &pc, json!({"op": "start", "width": 96, "height": 160}));
    wait(&pc, Area::Screen, "started");
    wait(&iphone, Area::Share, "started");
    ok(&pc, Area::Screen, &iphone, json!({"op": "stop"}));
    let stopped = wait(&iphone, Area::Share, "stopped");
    assert_eq!((&stopped["reason"], &stopped["by"]), (&json!("closed"), &json!("viewer")));
    assert_eq!(ok(&iphone, Area::Share, &pc, json!({"op": "status"}))["capturing"], json!(false));
    iphone.stop();
    pc.stop();
}

#[test]
fn a_refused_request_says_so() {
    let (iphone, pc) = setup("screen_draft1", "phone");
    let request = ok(&pc, Area::Screen, &iphone, json!({"op": "request"}))["requestId"].clone();
    wait(&iphone, Area::Share, "request");
    ok(&iphone, Area::Share, &pc, json!({"op": "answer", "requestId": request, "status": "declined"}));
    pc.wait("declined", |e| matches!(e, Event::Phone { area: Area::Screen, what, json, .. } if what == "status" && json.contains("declined")).then_some(()));
    assert_eq!(iphone.client.phone(Area::Share, &pc.id(), &json!({"op": "answer", "requestId": request, "status": "declined"}))["error"], json!("expired"));
    iphone.stop();
    pc.stop();
}

#[test]
fn an_android_phone_gets_a_stream_only_when_it_asks() {
    let (iphone, phone) = setup("screen_control_draft1", "display");
    assert_eq!(ok(&iphone, Area::Share, &phone, json!({"op": "start", "width": 96, "height": 160}))["waiting"], json!(true));
    ok(&phone, Area::Display, &iphone, json!({"op": "request"}));
    let shown = wait(&phone, Area::Display, "started");
    assert_eq!((&shown["width"], &shown["control"]["allowed"]), (&json!(96), &json!(false)));
    let stream = stream_of(&wait(&iphone, Area::Share, "started"));
    let frames = bridgey_core::screen::sim_frames();
    assert_eq!(iphone.client.share_frame(stream, &frames[0].2, true, 0, 0), Ok(true));
    assert!(phone.client.screen_frame(stream_of(&shown), Duration::from_secs(5), 64 * 1024).unwrap().is_some());
    ok(&iphone, Area::Share, &phone, json!({"op": "geometry", "width": 160, "height": 96}));
    let turned = wait(&phone, Area::Display, "geometry");
    assert_eq!((&turned["generation"], &turned["width"], &turned["height"]), (&json!(2), &json!(160), &json!(96)));
    ok(&phone, Area::Display, &iphone, json!({"op": "stop", "reason": "left_screen"}));
    assert_eq!(wait(&iphone, Area::Share, "stopped")["reason"], json!("left_screen"));
    iphone.stop();
    phone.stop();
}

#[test]
fn a_disconnect_ends_the_share() {
    let (iphone, pc) = setup("screen_draft1", "phone");
    ok(&iphone, Area::Share, &pc, json!({"op": "start", "width": 96, "height": 160}));
    wait(&iphone, Area::Share, "started");
    pc.stop();
    assert_eq!(wait(&iphone, Area::Share, "stopped")["reason"], json!("disconnected"));
    iphone.stop();
}

#[test]
fn a_held_device_stays_off_until_it_is_let_go() {
    let (iphone, pc) = setup("screen_draft1", "phone");
    iphone.client.hold(&pc.id(), true).unwrap();
    pc.wait("the session ends", |e| matches!(e, Event::Disconnected { .. }).then_some(()));
    iphone.clear();
    pc.client.network_changed();
    std::thread::sleep(Duration::from_secs(3));
    assert!(!iphone.saw(|e| matches!(e, Event::Connected { .. })), "neither end brings it back");
    assert_eq!(iphone.client.snapshot()["devices"][0]["held"], json!(true));
    iphone.client.hold(&pc.id(), false).unwrap();
    iphone.wait("connected again", connected(&pc.id()));
    iphone.stop();
    pc.stop();
}

#[test]
fn a_limited_session_offers_one_feature() {
    let (iphone, pc) = setup("screen_draft1", "phone");
    pc.clear();
    iphone.client.set_features_only(Some(&["screen_draft1"]));
    pc.wait("only the screen", |e| matches!(e, Event::Features { remote, .. } if remote.get("screen_draft1") && !remote.get("clipboard") && !remote.get("files_fast_draft1")).then_some(()));
    pc.clear();
    iphone.client.set_features_only(None);
    pc.wait("the switches again", |e| matches!(e, Event::Features { remote, .. } if remote.get("clipboard")).then_some(()));
    iphone.stop();
    pc.stop();
}

#[test]
fn a_computers_player_is_shown_and_controlled() {
    let (iphone, pc) = (Peer::new("Test iPhone"), Peer::new("Test PC"));
    iphone.client.set_media_viewer(true);
    for p in [&iphone, &pc] {
        p.client.set_feature(None, "media", true).unwrap();
    }
    pair(&iphone, &pc);
    pc.wait("no player of its own", |e| matches!(e, Event::Features { remote, .. } if remote.get("media") && !remote.get("media_peers_draft1")).then_some(()));
    pc.client.set_media_state(Some(&json!({"player": "Spotify", "title": "Song", "artist": "Band", "playing": true, "position": 5, "duration": 200, "volume": 40, "controls": ["toggle", "seek"]}).to_string())).unwrap();
    iphone.wait("the state", |e| matches!(e, Event::Phone { area: Area::Media, what, json, .. } if what == "state" && json.contains("Spotify")).then_some(()));
    assert_eq!(iphone.client.phone(Area::Media, &pc.id(), &json!({"op": "command", "action": "next"}))["error"], json!("unsupported"));
    ok(&iphone, Area::Media, &pc, json!({"op": "command", "action": "seek", "value": 95}));
    let request = pc.wait("the command", |e| match e {
        Event::MediaCommand { request_id, action, value: Some(95), .. } if action == "seek" => Some(request_id.clone()),
        _ => None,
    });
    pc.client.media_result(&iphone.id(), &request, true).unwrap();
    let result = wait(&iphone, Area::Media, "result");
    assert_eq!((&result["requestId"], &result["accepted"]), (&json!(request), &json!(true)));
    assert!(!pc.saw(|e| matches!(e, Event::Phone { area: Area::Media, .. })), "this device never says it plays something");
    pc.client.set_feature(None, "media", false).unwrap();
    wait(&iphone, Area::Media, "cleared");
    iphone.stop();
    pc.stop();
}
