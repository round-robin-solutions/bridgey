//! Guests (docs/protocol.md "Guests", `guest_draft1`): a device paired for a while, for sending things and nothing else.
//!
//! The rules live here, apart from the session that applies them: which kinds a guest link carries (an allow list, both
//! ways), when it ends, how much a guest may send and where it may connect from. The side that chose guest enforces all
//! of it by itself, so it holds against a device that does not know guests or does not keep to the rules.

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::IpAddr;
use std::time::Duration;

/// The capability key: this device understands `guest.*` messages. It gives a peer nothing by itself.
pub const FEATURE: &str = "guest_draft1";
pub const STATE: &str = "guest.state";
pub const TEXT: &str = "guest.text";
pub const TEXT_ACK: &str = "guest.text.ack";
pub const WAIT: &str = "guest.wait";

pub(crate) const HOUR_MS: u64 = 3_600_000;
/// The longest a guest link lasts from now, also after Extend.
pub(crate) const MAX_MS: u64 = 24 * HOUR_MS;
/// A file already moving at the end time may finish within this. Nothing new starts, and it is never extended.
pub(crate) const GRACE_MS: u64 = 120_000;
/// How far a clock may be behind the last time this device saw before a restart counts as "the clock moved back".
pub(crate) const CLOCK_SLACK_MS: u64 = 120_000;
/// The largest file, the most files and the most bytes a guest may send during one guest link.
pub(crate) const MAX_FILE: u64 = 2 << 30;
pub(crate) const MAX_FILES: u32 = 200;
pub(crate) const MAX_BYTES: u64 = 10 << 30;
/// Files waiting for the person's answer at once.
pub(crate) const MAX_ASKS: usize = 4;
/// How long the person has to answer; the sender waits a little longer (`guest.wait`).
pub(crate) const ASK_WINDOW: Duration = Duration::from_secs(120);
pub(crate) const ASK_WAIT: Duration = Duration::from_secs(130);
/// Links and texts together, in a minute.
pub(crate) const MAX_NOTES_PER_MINUTE: usize = 20;
/// The text one `guest.text` carries, before encryption.
pub(crate) const MAX_TEXT: usize = 32_768;

/// Every kind a guest link carries, in either direction. Anything else is dropped where it arrives and never sent.
const OPEN: [&str; 19] = [
    "heartbeat.ping", "heartbeat.pong", "features.update", "files.offer", "files.accept", "files.chunk", "files.chunk.ack",
    "files.complete", "files.complete.ack", "files.rejected", "files.cancel", "files.cancel.ack", "quick.request",
    "quick.result", STATE, TEXT, TEXT_ACK, WAIT, "pairing.cancel",
];
/// What is left in the grace period: a file already moving finishes, or is cancelled.
const ENDING: [&str; 11] = [
    "heartbeat.ping", "heartbeat.pong", "files.chunk", "files.chunk.ack", "files.complete", "files.complete.ack",
    "files.rejected", "files.cancel", "files.cancel.ack", STATE, "pairing.cancel",
];

/// The features a guest link shows, whatever the device's switches say. Everything else reads off.
pub const SHOWN: [&str; 5] = ["files", "links", FEATURE, crate::fast::FEATURE, crate::transfer::PARALLEL_FEATURE];

/// The other device's map as a guest link reads it: every key outside `SHOWN` is off, so nothing a host looks at (Phone
/// files, folders, screens, contacts) is offered for a guest.
pub fn mask(map: &mut crate::features::FeatureMap) {
    map.limit(&SHOWN.iter().map(|k| k.to_string()).collect());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Open,
    /// Past the end time, inside the grace period.
    Ending,
    Over,
}

pub fn phase(now: u64, expires_at: u64) -> Phase {
    if now < expires_at {
        Phase::Open
    } else if now < expires_at.saturating_add(GRACE_MS) {
        Phase::Ending
    } else {
        Phase::Over
    }
}

pub fn allowed(kind: &str, phase: Phase) -> bool {
    match phase {
        Phase::Open => OPEN.contains(&kind),
        Phase::Ending => ENDING.contains(&kind),
        Phase::Over => false,
    }
}

/// A stored guest that must not come back after a start: its time is over, the clock is behind the last time this
/// device saw, or its end is further away than any guest link lasts (the clock moved back, or the record is damaged).
pub fn over_at_start(wall: u64, expires_at: u64, seen_at: u64) -> bool {
    wall >= expires_at || wall.saturating_add(CLOCK_SLACK_MS) < seen_at || expires_at > wall.saturating_add(MAX_MS + CLOCK_SLACK_MS)
}

/// Guest time: the wall clock, except that it never runs backwards. While Bridgey runs, a clock moved back is made up
/// for by a counter that also counts sleep; a clock moved forward ends guests early, never late.
pub struct Clock {
    at: u64,
    counter: u64,
}

impl Clock {
    pub fn new(wall: u64, counter: u64, seen_at: u64) -> Clock {
        Clock { at: wall.max(seen_at), counter }
    }

    pub fn now(&mut self, wall: u64, counter: u64) -> u64 {
        self.at = wall.max(self.at.saturating_add(counter.saturating_sub(self.counter)));
        self.counter = counter;
        self.at
    }
}

/// Milliseconds that only go up and count time asleep. `Instant` stops during sleep on Linux and Apple systems.
pub fn counter_ms() -> u64 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;
    #[cfg(unix)]
    {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: `t` is a valid timespec for the call to fill.
        if unsafe { libc::clock_gettime(CLOCK, &mut t) } == 0 {
            return (t.tv_sec as u64).saturating_mul(1_000).saturating_add(t.tv_nsec as u64 / 1_000_000);
        }
    }
    crate::session::clock_ms()
}

/// The end time of a guest link chosen here for `seconds`: at least a minute, at most 24 hours.
pub fn ends_at(now: u64, seconds: u64) -> u64 {
    now.saturating_add(seconds.saturating_mul(1_000).clamp(60_000, MAX_MS))
}

/// Extend: an hour more, never past 24 hours from now.
pub fn extended(now: u64, ends_at: u64) -> u64 {
    ends_at.max(now).saturating_add(HOUR_MS).min(now.saturating_add(MAX_MS))
}

/// The end both choices give: the earlier one.
pub fn earliest(own: Option<u64>, peer: Option<u64>) -> Option<u64> {
    match (own, peer) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

pub fn state_payload(seconds_left: u64) -> String {
    json!({"version": 1, "secondsLeft": seconds_left}).to_string()
}

/// `guest.state`: whole seconds left, 0 when it ended. Nothing for a value out of range.
pub fn decode_state(plain: &[u8]) -> Option<u64> {
    let Ok(Value::Object(o)) = serde_json::from_slice::<Value>(plain) else { return None };
    if o.get("version").and_then(Value::as_i64) != Some(1) {
        return None;
    }
    o.get("secondsLeft")?.as_u64().filter(|s| *s <= MAX_MS / 1_000)
}

pub fn text_payload(text: &str) -> String {
    json!({"version": 1, "text": text}).to_string()
}

/// `guest.text`: 1 to 32,768 bytes of text.
pub fn decode_text(plain: &[u8]) -> Option<String> {
    let Ok(Value::Object(o)) = serde_json::from_slice::<Value>(plain) else { return None };
    if o.get("version").and_then(Value::as_i64) != Some(1) {
        return None;
    }
    o.get("text")?.as_str().filter(|t| !t.is_empty() && t.len() <= MAX_TEXT).map(str::to_string)
}

/// What one guest has used of its limits, kept for as long as the link lasts (a reconnect does not start it again).
#[derive(Default)]
pub struct Usage {
    files: u32,
    bytes: u64,
    notes: VecDeque<u64>,
    /// "Accept all from this guest".
    pub accept_all: bool,
    /// The limit has been reported once.
    pub limit_told: bool,
}

impl Usage {
    pub fn fits(&self, size: u64) -> bool {
        size <= MAX_FILE && self.files < MAX_FILES && self.bytes.saturating_add(size) <= MAX_BYTES
    }

    /// Counts an accepted file by its offered size, whether or not it arrives.
    pub fn take(&mut self, size: u64) -> bool {
        if !self.fits(size) {
            return false;
        }
        self.files += 1;
        self.bytes += size;
        true
    }

    /// A link or a text: false past the rate.
    pub fn note(&mut self, now: u64) -> bool {
        while self.notes.front().is_some_and(|t| now.saturating_sub(*t) >= 60_000) {
            self.notes.pop_front();
        }
        if self.notes.len() >= MAX_NOTES_PER_MINUTE {
            return false;
        }
        self.notes.push_back(now);
        true
    }
}

/// Guests connect on the same network only: a private or link-local address, or one in this device's own subnet. Never
/// the tailnet, a public address or a relay (tunnels are refused before this).
pub fn same_network(peer: IpAddr, local: Option<IpAddr>) -> bool {
    let canon = |ip: IpAddr| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    };
    match (canon(peer), local.map(canon)) {
        (IpAddr::V4(p), local) => {
            let o = p.octets();
            if o[0] == 100 && (64..128).contains(&o[1]) {
                return false;
            }
            p.is_loopback() || p.is_private() || p.is_link_local() || matches!(local, Some(IpAddr::V4(l)) if l.octets()[..3] == o[..3])
        }
        (IpAddr::V6(p), local) => {
            let s = p.segments();
            if s[..3] == [0xfd7a, 0x115c, 0xa1e0] {
                return false;
            }
            p.is_loopback() || s[0] & 0xffc0 == 0xfe80 || matches!(local, Some(IpAddr::V6(l)) if l.segments()[..4] == s[..4])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared vectors every platform checks its own copy of the rules against.
    fn vectors() -> Value {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../protocol/test-vectors/guest-v1.json");
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn strings(v: &Value) -> Vec<&str> {
        v.as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect()
    }

    #[test]
    fn only_the_listed_kinds_pass() {
        let v = vectors();
        let contract: Value = serde_json::from_slice(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../protocol/messages.json")).unwrap()).unwrap();
        let mut kinds: Vec<&str> = contract["messages"].as_array().unwrap().iter().map(|m| m["kind"].as_str().unwrap()).collect();
        kinds.extend(["input.pointer", "speed.start", "not.a.kind"]);
        let (open, ending) = (strings(&v["allowed"]["open"]), strings(&v["allowed"]["ending"]));
        for kind in kinds {
            assert_eq!(allowed(kind, Phase::Open), open.contains(&kind), "{kind} while open");
            assert_eq!(allowed(kind, Phase::Ending), ending.contains(&kind), "{kind} while ending");
            assert!(!allowed(kind, Phase::Over), "{kind} after the end");
        }
        for kind in open {
            assert!(allowed(kind, Phase::Open), "{kind}");
        }
    }

    #[test]
    fn a_restart_never_brings_back_or_lengthens_a_guest() {
        for c in vectors()["start"].as_array().unwrap() {
            let n = |k: &str| c[k].as_u64().unwrap();
            assert_eq!(over_at_start(n("wall"), n("expiresAt"), n("seenAt")), c["over"].as_bool().unwrap(), "{}", c["name"]);
        }
    }

    #[test]
    fn a_clock_moved_back_does_not_add_time() {
        for c in vectors()["clock"].as_array().unwrap() {
            let first = &c["steps"][0];
            let mut clock = Clock::new(first["wall"].as_u64().unwrap(), first["counter"].as_u64().unwrap(), 0);
            for step in c["steps"].as_array().unwrap() {
                let now = clock.now(step["wall"].as_u64().unwrap(), step["counter"].as_u64().unwrap());
                assert_eq!(now, step["now"].as_u64().unwrap(), "{}", c["name"]);
            }
        }
    }

    #[test]
    fn limits_and_networks_match_the_vectors() {
        let v = vectors();
        assert_eq!(v["limits"]["fileBytes"], MAX_FILE);
        assert_eq!(v["limits"]["files"], MAX_FILES);
        assert_eq!(v["limits"]["totalBytes"], MAX_BYTES);
        assert_eq!(v["limits"]["graceMs"], GRACE_MS);
        for c in v["networks"].as_array().unwrap() {
            let local = c["local"].as_str().map(|l| l.parse().unwrap());
            assert_eq!(same_network(c["peer"].as_str().unwrap().parse().unwrap(), local), c["same"].as_bool().unwrap(), "{}", c["peer"]);
        }
        let mut usage = Usage::default();
        assert!(!usage.take(MAX_FILE + 1));
        for _ in 0..5 {
            assert!(usage.take(MAX_FILE));
        }
        assert!(!usage.take(1), "10 GiB in all");
    }

    #[test]
    fn extend_and_end_times_stay_inside_a_day() {
        assert_eq!(ends_at(1_000, 3_600), 1_000 + HOUR_MS);
        assert_eq!(ends_at(0, u64::MAX), MAX_MS);
        assert_eq!(extended(10, 10 + HOUR_MS), 10 + 2 * HOUR_MS);
        assert_eq!(extended(10, 10 + MAX_MS), 10 + MAX_MS);
        assert_eq!(earliest(Some(5), Some(3)), Some(3));
        assert_eq!(phase(9, 10), Phase::Open);
        assert_eq!(phase(10, 10), Phase::Ending);
        assert_eq!(phase(10 + GRACE_MS, 10), Phase::Over);
    }
}
