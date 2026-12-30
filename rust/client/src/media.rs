//! What plays on a paired computer, shown and controlled from this device (`media`, docs/protocol.md "Quick actions"): the
//! phone's side of upstream's media controls, for a host that shows other devices' players and has none of its own to
//! offer. iOS lets no app see or control what other apps play, so such a host turns `Client::set_media_viewer` on: this
//! device then never shows `media_peers_draft1`, never sends `media.state` and refuses media commands. The pattern every
//! area follows is in `phone.rs`.
//!
//! - One state per computer, its own latest `media.state`, in memory only; gone when it disconnects or Media goes off.
//! - One command per computer on its way at a time, 8 s for its answer. Up to 4 more wait, where a newer seek or volume
//!   replaces an older one.
//!
//! Host commands (`bridgey_phone`, area 8): status | command {action: toggle, pause, next, previous, seek or volume,
//!   value (seconds, or 0 to 100)}.
//! Events (`BRIDGEY_EVENT_KIND_MEDIA`): `state` (player, title, artist, playing, position, duration, volume, detail,
//!   controls, artwork), `cleared`, `result` {requestId, action, accepted}.
//!
//! Titles, artists and artwork are never logged.

use crate::client::Inner;
use crate::phone::{self, boolean, integer, Area, Incoming};
use crate::quick;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::time::Duration;

const FEATURE: &str = "media";
const TIMEOUT: Duration = Duration::from_secs(8);
const QUEUED: usize = 4;
/// Base64 of at most 16 KiB of JPEG.
const ARTWORK: usize = 21_848;

pub fn incoming(kind: &str) -> Option<Incoming> {
    (kind == "media.state").then_some(Incoming { area: Area::Media, kind: "media.state", feature: FEATURE, max: quick::MAX_MEDIA_STATE, with_message_id: false })
}

/// A computer's `media.state`, or None when it is malformed. Without `controls` (an older Mac) every command may be sent;
/// unknown control names and artwork over the limit are left out (QuickActions.kt, MediaDevices.swift).
pub fn decode_state(plain: &[u8]) -> Option<Value> {
    if plain.len() > quick::MAX_MEDIA_STATE {
        return None;
    }
    let Ok(Value::Object(o)) = serde_json::from_slice::<Value>(plain) else { return None };
    if integer(o.get("version")) != Some(1) {
        return None;
    }
    let number = |key: &str, max: i64| integer(o.get(key)).filter(|v| (0..=max).contains(v));
    let (position, duration, volume) = (number("position", 604_800)?, number("duration", 604_800)?, number("volume", 100)?);
    let playing = boolean(o.get("playing"))?;
    let controls: Vec<&str> = match o.get("controls") {
        None | Some(Value::Null) => quick::MEDIA_CONTROLS.to_vec(),
        Some(Value::Array(list)) => quick::MEDIA_CONTROLS.iter().copied().filter(|c| list.iter().take(16).any(|v| v.as_str() == Some(*c))).collect(),
        Some(_) => return None,
    };
    let text = |key: &str, max: usize| -> String { o.get(key).and_then(Value::as_str).unwrap_or("").chars().map(|c| if c.is_control() { ' ' } else { c }).take(max).collect() };
    let mut state = json!({
        "player": text("player", 64),
        "title": text("title", 256),
        "artist": text("artist", 256),
        "detail": text("detail", 256),
        "playing": playing,
        "position": position,
        "duration": duration,
        "volume": volume,
        "controls": controls,
    });
    if let Some(art) = o.get("artwork").and_then(Value::as_str).filter(|a| !a.is_empty() && a.len() <= ARTWORK) {
        state["artwork"] = json!(art);
    }
    Some(state)
}

/// The computer named a player, has nothing to explain and takes this command.
fn allows(state: &Value, action: &str) -> bool {
    let player = state["player"].as_str().unwrap_or("");
    !player.is_empty() && player != "Off" && state["detail"].as_str() == Some("") && state["controls"].as_array().is_some_and(|c| c.iter().any(|v| v.as_str() == Some(action)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Command {
    id: String,
    action: String,
    value: Option<i64>,
}

#[derive(Default)]
struct Computer {
    state: Option<Value>,
    sent: Option<Command>,
    waiting: VecDeque<Command>,
}

#[derive(Default)]
pub struct State {
    computers: HashMap<String, Computer>,
}

fn with<R>(inner: &Inner, device_id: &str, f: impl FnOnce(&mut Computer) -> R) -> R {
    f(inner.phone.media.lock().unwrap().computers.entry(device_id.to_string()).or_default())
}

pub(crate) fn receive(inner: &Inner, device_id: &str, _kind: &str, plain: &[u8]) {
    if !inner.media_viewer.load(Ordering::Relaxed) {
        return;
    }
    let Some(state) = decode_state(plain) else { return };
    with(inner, device_id, |c| c.state = Some(state.clone()));
    phone::emit(inner, Area::Media, device_id, "state", 0, state);
}

fn result(inner: &Inner, device_id: &str, command: &Command, accepted: bool) {
    phone::emit(inner, Area::Media, device_id, "result", 0, json!({"requestId": command.id, "action": command.action, "accepted": accepted}));
}

/// Sends the next waiting command when none is on its way.
fn send_next(inner: &Inner, device_id: &str) {
    loop {
        let Some(next) = with(inner, device_id, |c| {
            if c.sent.is_some() {
                return None;
            }
            c.sent = c.waiting.pop_front();
            c.sent.clone()
        }) else {
            return;
        };
        let value = next.value.map(|v| v.to_string()).unwrap_or_default();
        if inner.feature_session(device_id, FEATURE).is_ok_and(|(link, _)| link.send_media(next.action.clone(), value, next.id.clone())) {
            let device = device_id.to_string();
            phone::after(inner, TIMEOUT, move |inner| answered(inner, &device, &next.id, false));
            return;
        }
        with(inner, device_id, |c| c.sent = None);
        result(inner, device_id, &next, false);
    }
}

/// The computer's `quick.result` for a media command, or no answer in time. Anything else is ignored.
pub(crate) fn answered(inner: &Inner, device_id: &str, id: &str, accepted: bool) {
    let Some(command) = with(inner, device_id, |c| c.sent.take_if(|s| s.id == id)) else { return };
    result(inner, device_id, &command, accepted);
    send_next(inner, device_id);
}

pub(crate) fn command(inner: &Inner, device_id: &str, command: &Value) -> Value {
    match phone::op(command) {
        Some("status") => with(inner, device_id, |c| phone::ok(json!({"state": c.state, "busy": c.sent.is_some()}))),
        Some("command") => {
            let action = command.get("action").and_then(Value::as_str).unwrap_or("");
            let value = integer(command.get("value")).map(|v| v.to_string()).unwrap_or_default();
            let Some((action, value)) = quick::media_command(action, &value) else { return phone::error("invalid") };
            if inner.feature_session(device_id, FEATURE).is_err() {
                return phone::error(if inner.connected_handle(device_id).is_none() { "not_connected" } else { "feature_off" });
            }
            let id = crate::crypto::uuid4();
            let taken = with(inner, device_id, |c| {
                if !c.state.as_ref().is_some_and(|s| allows(s, &action)) {
                    return Err("unsupported");
                }
                let next = Command { id: id.clone(), action: action.clone(), value };
                if matches!(action.as_str(), "seek" | "volume") {
                    c.waiting.retain(|w| w.action != action);
                }
                if c.waiting.len() >= QUEUED {
                    return Err("busy");
                }
                c.waiting.push_back(next);
                Ok(())
            });
            if let Err(e) = taken {
                return phone::error(e);
            }
            send_next(inner, device_id);
            phone::ok(json!({"requestId": id}))
        }
        _ => phone::error("invalid"),
    }
}

/// Nothing of a computer's player is kept once it is gone or Media is off at either end.
fn clear(inner: &Inner, device_id: &str) {
    let had = inner.phone.media.lock().unwrap().computers.remove(device_id).is_some_and(|c| c.state.is_some());
    if had {
        phone::emit(inner, Area::Media, device_id, "cleared", 0, json!({}));
    }
}

pub(crate) fn features_changed(inner: &Inner, device_id: &str) {
    if inner.feature_session(device_id, FEATURE).is_err() {
        clear(inner, device_id);
    }
}

pub(crate) fn disconnected(inner: &Inner, device_id: &str) {
    clear(inner, device_id);
}

pub(crate) fn forgotten(inner: &Inner, device_id: &str) {
    clear(inner, device_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// protocol/test-vectors/media-peers-v1.json, as Android and the Mac read it.
    #[test]
    fn states_match_the_vectors() {
        let all: Value = serde_json::from_str(include_str!("../../../protocol/test-vectors/media-peers-v1.json")).unwrap();
        for v in all["state"].as_array().unwrap() {
            let name = &v["name"];
            let got = decode_state(v["plaintext"].to_string().as_bytes());
            let Value::Object(expect) = &v["expect"] else {
                assert!(got.is_none(), "{name}");
                continue;
            };
            let got = got.unwrap_or_else(|| panic!("{name}: decodes"));
            for (key, want) in expect {
                match key.as_str() {
                    "artwork" => assert_eq!(got.get("artwork").is_some(), want.as_bool().unwrap(), "{name}: artwork"),
                    "controls" => {
                        let mut names: Vec<&str> = got["controls"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
                        names.sort_unstable();
                        assert_eq!(json!(names), *want, "{name}: controls");
                    }
                    _ => assert_eq!(&got[key.as_str()], want, "{name}: {key}"),
                }
            }
        }
    }

    #[test]
    fn commands_need_a_player_that_takes_them() {
        let state = json!({"player": "Music", "detail": "", "controls": ["toggle"]});
        assert!(allows(&state, "toggle") && !allows(&state, "next"));
        assert!(!allows(&json!({"player": "Off", "detail": "", "controls": ["toggle"]}), "toggle"));
        assert!(!allows(&json!({"player": "Music", "detail": "Choose a player", "controls": ["toggle"]}), "toggle"));
    }
}
