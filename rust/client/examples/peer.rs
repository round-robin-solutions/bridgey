//! A scripted Bridgey device for tests of apps built on the session client (the Windows UI tests pair with it on
//! the CI runner). It confirms every code, writes one JSON line per event to stdout, can send clipboard text once
//! connected, and takes commands on stdin, one per line, for the device it is connected to:
//!
//!   clipboard <text>         send text
//!   file <path>              send a file
//!   battery <level> <0|1>    report its battery (level 0 to 100, charging)
//!   ring | stop-ring         ring the other device, or stop it
//!   stopped                  it stopped ringing itself (after the other device rang it)
//!   notify <json>            post a notification (the notifications.post payload)
//!   unnotify <id>            the notification went away on the phone
//!   codes-status <status>    allowed, hidden or not_linked
//!   link <url> | link-open <url>   send a link (kept for Open, or opened right away)
//!   media <action> [value]   a media button (toggle, pause, next, previous, seek, volume)
//!   feature <key> <0|1>      this device's switch for the connected device (sms_draft1, ...)
//!   phone <area> <json>      a command for one of the phone's features as a desktop (area 1 text messages, 2 calls,
//!                            3 phone files, 4 screen, 5 or display a Mac's screen); the answer and the area's events
//!                            are written out
//!   display-change           (--mac) the simulated display changes size: a new geometry for the viewer
//!
//!   peer --name "Test phone" --port 42470 --allow [--send "text"] [--pair 127.0.0.1:42458] [--discover]
//!        [--receive-dir <folder>] [--seconds 300] [--phone | --mac]
//!
//! `--phone` answers the other device's requests for the phone's own features as a phone would, with canned
//! conversations (Text messages), an address book and call log (the Calls window), a few folders and files (Phone
//! files: browsing, thumbnails, downloads, and uploads into the receive folder), and a synthetic screen clip it can be
//! controlled through, so an app's windows for them can be tested without a phone.
//! `--mac` is a Mac (platform `macos`) whose screen the other device may see and control (screen_control_draft1, Allow
//! without asking): the same synthetic clip as its display, control answered at once, and the input it gets written out
//! as `sim_input` events. It offers none of a phone's features.
//!   peer --sign-update <file>    a test release key's signature over a file (self-update tests), then exit
//!
//! Files, battery, find device and notifications (with routing, presence and code status) are on. It never touches a real device's settings: identity and trust live in
//! memory and end with the process.

use bridgey_core::{Client, Config, Event, MemoryStorage, Next};
use serde_json::json;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn out(v: serde_json::Value) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{v}");
    let _ = stdout.flush();
}

fn main() {
    let mut name = "Bridgey test peer".to_string();
    let mut port = 0u16;
    let mut allow = false;
    let mut send: Option<String> = None;
    let mut pair: Option<String> = None;
    let mut seconds = 300u64;
    let mut discover = false;
    let mut receive_dir: Option<String> = None;
    let mut phone = false;
    let mut mac = false;
    let mut args = std::env::args().skip(1);
    if std::env::args().nth(1).as_deref() == Some("--sign-update") {
        // A fixed test key, never the release key: self-update tests serve a feed signed by it.
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let path = std::env::args().nth(2).expect("--sign-update needs a file");
        let key = Ed25519KeyPair::from_seed_unchecked(&[0x42; 32]).expect("test key");
        let data = std::fs::read(&path).expect("file");
        let b64 = |b: &[u8]| bridgey_core::crypto::b64(b);
        out(json!({"publicKey": b64(key.public_key().as_ref()), "signature": b64(key.sign(&data).as_ref())}));
        return;
    }
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("{arg} needs a value"));
        match arg.as_str() {
            "--name" => name = value(),
            "--port" => port = value().parse().expect("port"),
            "--allow" => allow = true,
            "--send" => send = Some(value()),
            "--pair" => pair = Some(value()),
            "--seconds" => seconds = value().parse().expect("seconds"),
            "--discover" => discover = true,
            "--receive-dir" => receive_dir = Some(value()),
            "--phone" => phone = true,
            "--mac" => mac = true,
            other => panic!("unknown argument {other}"),
        }
    }
    assert!(!(phone && mac), "--phone or --mac, not both");
    let mut config = Config::new(&name, if mac { "macos" } else { "android" });
    config.port = port;
    config.discovery = discover;
    for key in ["files", "battery", "find_device", "notifications", "notification_routing_draft1", "device_presence_draft1", "sms_codes_draft1", "links", "media"] {
        config.defaults.set(key, true);
    }
    if phone {
        config.defaults.set("sms_draft1", true);
        config.defaults.set("dialer_draft1", true);
        config.defaults.set("calls", true);
        config.defaults.set("files_browse_draft1", true);
        config.defaults.set("screen_draft1", true);
        config.defaults.set("phone_control_draft1", true);
    }
    if mac {
        // See this Mac's screen and control it; a Mac shows none of a phone's features.
        config.defaults.set("screen_control_draft1", true);
    }
    let client = Arc::new(Client::start(config, Arc::new(MemoryStorage::default())).expect("peer starts"));
    client.simulate_phone_for_tests(phone || mac);
    if let Some(dir) = &receive_dir {
        client.set_receive_dir(Some(std::path::Path::new(dir)));
    }
    out(json!({"event": "ready", "deviceId": client.device_id(), "port": client.port()}));
    if allow {
        client.allow_pairing(Duration::from_secs(600));
    }
    if let Some(target) = pair {
        let (host, port) = target.rsplit_once(':').map(|(h, p)| (h.to_string(), p.parse().expect("port"))).unwrap_or((target, 0));
        client.pair(None, Some(&host), port).expect("pair");
    }
    let connected: Arc<Mutex<Option<String>>> = Arc::default();
    let sequence = Arc::new(std::sync::atomic::AtomicU64::new(0));
    {
        let (client, connected, sequence) = (client.clone(), connected.clone(), sequence.clone());
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { return };
                let Some(device) = connected.lock().unwrap().clone() else {
                    out(json!({"event": "command", "ok": false, "error": "not connected", "line": line}));
                    continue;
                };
                let (command, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
                let result = match command {
                    "clipboard" => client.send_clipboard(&device, rest).map(|_| ()),
                    "file" => client.send_file(&device, std::path::Path::new(rest), None, None).map(|_| ()),
                    "battery" => {
                        let mut parts = rest.split_whitespace();
                        let level = parts.next().and_then(|l| l.parse().ok()).unwrap_or(50);
                        let charging = parts.next() == Some("1");
                        client.set_battery(Some((level, charging)));
                        Ok(())
                    }
                    "ring" => client.find(&device, true),
                    "stop-ring" => client.find(&device, false),
                    "stopped" => client.find_stopped(&device),
                    "feature" => {
                        let (key, on) = rest.split_once(' ').unwrap_or((rest, "1"));
                        client.set_feature(Some(&device), key, on == "1")
                    }
                    "phone" => {
                        let (area, command) = rest.split_once(' ').unwrap_or((rest, "{}"));
                        let area = match area {
                            "1" | "sms" => bridgey_core::phone::Area::Sms,
                            "2" | "calls" => bridgey_core::phone::Area::Calls,
                            "3" | "files" => bridgey_core::phone::Area::PhoneFiles,
                            "4" | "screen" => bridgey_core::phone::Area::Screen,
                            "5" | "display" => bridgey_core::phone::Area::Display,
                            "6" | "phonebook" => bridgey_core::phone::Area::Phonebook,
                            "7" | "share" => bridgey_core::phone::Area::Share,
                            "8" | "media" => bridgey_core::phone::Area::Media,
                            _ => {
                                out(json!({"event": "command", "ok": false, "error": "unknown area", "line": line}));
                                continue;
                            }
                        };
                        let command: serde_json::Value = serde_json::from_str(command).unwrap_or_default();
                        out(json!({"event": "phone", "answer": client.phone(area, &device, &command)}));
                        Ok(())
                    }
                    "display-change" => {
                        out(json!({"event": "displayChange", "ok": client.simulate_display_change_for_tests(&device)}));
                        Ok(())
                    }
                    "notify" => client.send_as_phone_for_tests(&device, "notifications.post", rest),
                    "unnotify" => client.send_as_phone_for_tests(&device, "notifications.remove", &json!({"notificationId": rest}).to_string()),
                    "codes-status" => client.send_as_phone_for_tests(&device, "codes.status", &json!({"version": 1, "status": rest}).to_string()),
                    "link" | "link-open" | "media" => {
                        let (feature, action, value) = match command {
                            "link" => ("links", "offer", rest.to_string()),
                            "link-open" => ("links", "open", rest.to_string()),
                            _ => {
                                let (a, v) = rest.split_once(' ').unwrap_or((rest, ""));
                                ("media", a, v.to_string())
                            }
                        };
                        let seq = sequence.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        let payload = json!({"version": 1, "requestId": bridgey_core::crypto::uuid4(), "feature": feature, "action": action, "value": value, "sequence": seq});
                        client.send_as_phone_for_tests(&device, "quick.request", &payload.to_string())
                    }
                    _ => {
                        out(json!({"event": "command", "ok": false, "error": "unknown command", "line": line}));
                        continue;
                    }
                };
                out(json!({"event": "command", "command": command, "ok": result.is_ok(), "error": result.err().map(|e| e.to_string())}));
            }
        });
    }
    let deadline = Instant::now() + Duration::from_secs(seconds);
    // Devices the --send text went to: each new device gets it once (UI tests pair a fresh app identity each run).
    let mut sent: std::collections::HashSet<String> = Default::default();
    while Instant::now() < deadline {
        let Next::Event(e) = client.next_event(Duration::from_millis(200)) else { continue };
        match e {
            Event::PairingCode { pairing, code, name, .. } => {
                out(json!({"event": "code", "code": code, "name": name}));
                let _ = client.confirm_pairing(pairing, true);
            }
            Event::PairingFinished { ok, reason, .. } => {
                out(json!({"event": "paired", "ok": ok, "reason": reason}));
                // A pairing ends Allow pairing, as it does in the apps; UI tests pair a fresh app each run, so it opens again.
                if allow {
                    client.allow_pairing(Duration::from_secs(600));
                }
            }
            Event::Connected { device_id, name } => {
                *connected.lock().unwrap() = Some(device_id.clone());
                out(json!({"event": "connected", "deviceId": device_id, "name": name}));
            }
            Event::Disconnected { device_id, reason } => {
                // An older device going away never takes the commands from the one connected since.
                let mut current = connected.lock().unwrap();
                if current.as_deref() == Some(device_id.as_str()) {
                    *current = None;
                }
                drop(current);
                out(json!({"event": "disconnected", "deviceId": device_id, "reason": reason}));
            }
            Event::Features { device_id, remote, .. } => {
                out(json!({"event": "features", "deviceId": device_id, "remote": remote.to_json()}));
                if let (Some(text), false, true) = (&send, sent.contains(&device_id), remote.get("clipboard")) {
                    // Give the app a moment to show the device before the text arrives.
                    std::thread::sleep(Duration::from_millis(1500));
                    let r = client.send_clipboard(&device_id, text);
                    out(json!({"event": "sending", "ok": r.is_ok()}));
                    sent.insert(device_id.clone());
                }
            }
            Event::Clipboard { device_id, text, .. } => out(json!({"event": "clipboard", "deviceId": device_id, "text": text})),
            Event::ClipboardSent { status, .. } => out(json!({"event": "sent", "status": format!("{status:?}")})),
            Event::Ping { device_id } => out(json!({"event": "ping", "deviceId": device_id})),
            // Transfers in one shape for the UI tests: direction, state (receiving, sending, done, failed), name, path.
            Event::FileIncoming { transfer, device_id, name, size, .. } => out(json!({"event": "transfer", "transfer": transfer, "deviceId": device_id, "direction": "receive", "state": "receiving", "name": name, "bytes": 0, "total": size})),
            Event::FileProgress { transfer, device_id, incoming, bytes, total } => out(json!({"event": "transfer", "transfer": transfer, "deviceId": device_id, "direction": if incoming { "receive" } else { "send" }, "state": if incoming { "receiving" } else { "sending" }, "bytes": bytes, "total": total})),
            Event::FileDone { transfer, device_id, incoming, name, path, size } => out(json!({"event": "transfer", "transfer": transfer, "deviceId": device_id, "direction": if incoming { "receive" } else { "send" }, "state": "done", "name": name, "path": path, "bytes": size, "total": size})),
            Event::FileFailed { transfer, device_id, incoming, name, reason } => out(json!({"event": "transfer", "transfer": transfer, "deviceId": device_id, "direction": if incoming { "receive" } else { "send" }, "state": "failed", "name": name, "reason": reason})),
            Event::Battery { level, charging, .. } => out(json!({"event": "battery", "level": level, "charging": charging})),
            Event::FindRequested { ring, .. } => out(json!({"event": "find", "ring": ring})),
            Event::FindState { ringing, .. } => out(json!({"event": "ringing", "ringing": ringing})),
            Event::Link { url, open, .. } => out(json!({"event": "link", "url": url, "open": open})),
            Event::Phone { area, what, json, .. } => out(json!({"event": "phoneEvent", "area": format!("{area:?}"), "what": what, "detail": serde_json::from_str::<serde_json::Value>(&json).unwrap_or_default()})),
            _ => {}
        }
    }
    client.stop();
}
