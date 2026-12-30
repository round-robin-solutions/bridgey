//! This device's own screen on another device: the source side of both screen lanes, as the phone sends it
//! (android/.../screen/ScreenStream.kt, ScreenPacing.kt, ScreenRequests.kt) and as the Mac does (display.*). View only:
//! a stream never carries a control offer, and control asked for anyway is refused. The pattern every area follows is in
//! `phone.rs`; the viewers' side is `screen.rs` and `display.rs`. Nothing here is new on the wire.
//!
//! Two lanes, because the same feature key means different things to different apps:
//! - `phone` (`screen_draft1`, `screen.*`): a Mac, a Windows PC or a Linux computer, which show a phone's screen. The
//!   source may start on its own.
//! - `display` (`screen_control_draft1`, `display.*`): an Android phone, which shows a Mac's screen. A stream only ever
//!   answers the viewer's open request, so `start` waits for one.
//!
//! The host says which lane each device has (`role`); without one nothing here does anything, so a host that only watches
//! screens (Windows, Linux) behaves as before. While a device has a role, that lane's messages from it are a viewer's.
//!
//! - Asking: one open request per device, at most one every 3 s, expiring after 2 minutes. `waiting` goes back at once
//!   and the host asks the person, who starts the capture (`start`) or refuses (`answer`).
//! - A stream: the start, 5 s for the viewer's `started`, then frames the host has encoded (`bridgey_share_frame`), cut
//!   into parts and paced on the viewer's acknowledgements: at most 6 frames and max(64 KiB, 250 ms at the bit rate)
//!   unacknowledged, everything up to the next key frame dropped when one does not fit, the bit rate down by a quarter on
//!   a drop or a round trip 80 ms over its least, up by 15 percent after 2 seconds without either, 300 kb/s to 8 Mb/s.
//!   Stats once a second. 6 s without an acknowledgement ends it, and so does a disconnect: nothing resumes by itself.
//! - Every message of a stream takes its sequence and is queued under one lock, so the viewer sees them in order. They go
//!   to the session the stream started on, never to a later one.
//!
//! Host commands (`bridgey_phone`, area 7): role {lane: phone, display or off} | status | answer {requestId, status}
//!   | start {width, height} | geometry {width, height} | stop {reason: user, ended, locked, disabled or failed}.
//! Events (`BRIDGEY_EVENT_KIND_SHARE`, id = the stream): `request` (ask the person), `request_ended` (expired,
//!   disconnected or disabled), `started` (the viewer is ready: send frames, the first a key frame), `keyframe` (encode one
//!   now, also when the picture has not changed), `bitrate`, `stats`, `stopped` {reason, by}.

use crate::client::{ClientError, Inner};
use crate::phone::{self, boolean, integer, request_id, Area, Incoming};
use crate::screen::{self, Part};
use crate::session::{clock_ms, Handle};
use bridgey_connect_proto::screen_control as sc;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const MESSAGE: usize = 512;
const DISPLAY_REQUEST: usize = 1_024;
const PART: usize = 32_768;
const MAX_PARTS: usize = 64;
const MAX_SEQUENCE: u64 = 9_007_199_254_740_991;
const REQUEST_LIFETIME: Duration = Duration::from_secs(120);
const REQUEST_SPACING: Duration = Duration::from_secs(3);
const STARTED_TIMEOUT_MS: u64 = 5_000;
const ACK_TIMEOUT_MS: u64 = 6_000;
const FPS: u32 = 30;
const START_BITRATE: u64 = 4_000_000;
const MIN_BITRATE: u64 = 300_000;
const MAX_BITRATE: u64 = 8_000_000;
const MAX_IN_FLIGHT: usize = 6;
const MIN_WINDOW: usize = 64 * 1_024;
const WINDOW_MS: u64 = 250;
const RTT_GROWTH_MS: u64 = 80;
const DECREASE_SPACING_MS: u64 = 500;
const INCREASE_AFTER_MS: u64 = 2_000;
const KEY_SPACING_MS: u64 = 500;

/// Which app's viewer shows this device's screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// `screen.*`: a Mac, a Windows PC or a Linux computer.
    Phone,
    /// `display.*`: an Android phone.
    Display,
}

impl Lane {
    fn feature(self) -> &'static str {
        match self {
            Lane::Phone => screen::FEATURE,
            Lane::Display => crate::display::FEATURE,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Lane::Phone => "phone",
            Lane::Display => "display",
        }
    }
    fn status_kind(self) -> &'static str {
        match self {
            Lane::Phone => "screen.status",
            Lane::Display => "display.status",
        }
    }
    fn start_kind(self) -> &'static str {
        match self {
            Lane::Phone => "screen.start",
            Lane::Display => "display.start",
        }
    }
    fn frame_kind(self) -> &'static str {
        match self {
            Lane::Phone => "screen.frame",
            Lane::Display => "display.frame",
        }
    }
    fn stats_kind(self) -> &'static str {
        match self {
            Lane::Phone => "screen.stats",
            Lane::Display => "display.stats",
        }
    }
    fn stop_kind(self) -> &'static str {
        match self {
            Lane::Phone => "screen.stop",
            Lane::Display => "display.stop",
        }
    }
    /// Why the source ended a stream, in the lane's own words.
    pub(crate) fn stop_reason(self, reason: &str) -> &'static str {
        match (self, reason) {
            (Lane::Phone, "user") => "user",
            (Lane::Phone, "ended") => "ended",
            (Lane::Phone, "locked") => "screen_off",
            (Lane::Display, "user" | "ended") => "local_stop",
            (Lane::Display, "locked") => "locked",
            (_, "disabled") => "disabled",
            (_, "timeout") => "timeout",
            _ => "failed",
        }
    }
    /// The answers a request may get from the person or the host.
    fn answer(self, status: &str) -> Option<&'static str> {
        match (self, status) {
            (_, "declined") => Some("declined"),
            (_, "busy") => Some("busy"),
            (_, "disabled") => Some("disabled"),
            (_, "failed") => Some("failed"),
            (Lane::Display, "locked") => Some("locked"),
            (Lane::Display, "permission") => Some("permission"),
            _ => None,
        }
    }
}

/// What only a viewer sends. `stop` and `control` go both ways, so `screen.rs` and `display.rs` list them and hand them
/// over while the device has a role (`takes`).
pub fn incoming(kind: &str) -> Option<Incoming> {
    let (kind, feature, max): (&'static str, &'static str, usize) = match kind {
        "screen.request" => ("screen.request", screen::FEATURE, MESSAGE),
        "screen.started" => ("screen.started", screen::FEATURE, MESSAGE),
        "screen.ack" => ("screen.ack", screen::FEATURE, MESSAGE),
        "display.request" => ("display.request", crate::display::FEATURE, DISPLAY_REQUEST),
        "display.started" => ("display.started", crate::display::FEATURE, MESSAGE),
        "display.ack" => ("display.ack", crate::display::FEATURE, MESSAGE),
        _ => return None,
    };
    Some(Incoming { area: Area::Share, kind, feature, max, with_message_id: false })
}

fn lane_of(kind: &str) -> Lane {
    if kind.starts_with("display.") {
        Lane::Display
    } else {
        Lane::Phone
    }
}

// MARK: - The wire

fn header(o: &Map<String, Value>) -> Option<(String, u64)> {
    let sequence = integer(o.get("sequence")).filter(|v| *v >= 1 && *v as u64 <= MAX_SEQUENCE)? as u64;
    Some((request_id(o.get("streamId"))?, sequence))
}

/// The request's ID and whether the viewer can show the stream (a `display.request` says what it decodes).
pub fn decode_request(lane: Lane, plain: &[u8]) -> Option<(String, bool)> {
    let o = phone::versioned(plain, if lane == Lane::Display { DISPLAY_REQUEST } else { MESSAGE })?;
    let id = request_id(o.get("requestId"))?;
    match lane {
        Lane::Phone => Some((id, true)),
        Lane::Display => {
            let c = screen::capabilities(o.get("capabilities"))?;
            Some((id, c.screen_viewer && c.h264_decode))
        }
    }
}

/// `started`: the stream and the viewer's sequence.
pub fn decode_started(plain: &[u8]) -> Option<(String, u64)> {
    header(&phone::versioned(plain, MESSAGE)?)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ack {
    pub stream_id: String,
    pub sequence: u64,
    pub frame: u32,
    pub decode_ms: u64,
    pub keyframe: bool,
}

pub fn decode_ack(plain: &[u8]) -> Option<Ack> {
    let o = phone::versioned(plain, MESSAGE)?;
    let (stream_id, sequence) = header(&o)?;
    let frame = integer(o.get("frame")).filter(|v| (1..=i64::from(u32::MAX)).contains(v))? as u32;
    let decode_ms = integer(o.get("decodeMs")).filter(|v| (0..=60_000).contains(v))? as u64;
    let keyframe = match o.get("keyframe") {
        None | Some(Value::Null) => false,
        v => boolean(v)?,
    };
    Some(Ack { stream_id, sequence, frame, decode_ms, keyframe })
}

pub fn status_payload(request_id: &str, status: &str) -> Value {
    json!({"version": 1, "requestId": request_id, "status": status})
}

fn geometry_json(generation: u64, width: u32, height: u32) -> Value {
    json!({"generation": generation, "source": 1, "kind": "display", "width": width, "height": height})
}

/// What this device says it is: a source of its whole screen, asked about every time, that takes no input.
pub fn source_capabilities() -> Value {
    json!({"v": sc::VERSION, "screenSource": true, "fullDisplaySource": true, "h264Encode": true, "captureRequiresPrompt": true})
}

/// The start of a stream, the source's sequence 1. Never a control offer: this device is view only.
pub fn start_payload(lane: Lane, stream_id: &str, request_id: Option<&str>, width: u32, height: u32, bitrate: u64) -> Value {
    let mut v = json!({"version": 1, "streamId": stream_id, "sequence": 1, "codec": "h264", "fps": FPS, "bitrate": bitrate});
    if let Some(id) = request_id {
        v["requestId"] = json!(id);
    }
    match lane {
        Lane::Phone => {
            v["width"] = json!(width);
            v["height"] = json!(height);
        }
        Lane::Display => {
            v["stream"] = json!(1);
            v["transport"] = json!(1);
            v["geometry"] = geometry_json(1, width, height);
            v["capabilities"] = source_capabilities();
            v["control"] = json!(false);
        }
    }
    v
}

fn valid_side(v: Option<&Value>) -> Option<u32> {
    integer(v).filter(|n| (16..=4_096).contains(n) && n % 2 == 0).map(|n| n as u32)
}

// MARK: - Pacing (ScreenPacing.kt)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Send,
    /// Waiting for a key frame: this one would not decode. No sign of congestion.
    Skip,
    /// The window is full: congestion.
    Drop,
}

struct InFlight {
    frame: u32,
    bytes: usize,
    captured: u64,
    queued: u64,
}

/// Frames sent and not acknowledged yet, and the rule for the next one. An empty pipe always takes a key frame, whatever
/// its size.
pub(crate) struct FramePacer {
    in_flight: VecDeque<InFlight>,
    bytes: usize,
    pub(crate) waiting_for_key: bool,
}

impl FramePacer {
    pub(crate) fn new() -> FramePacer {
        FramePacer { in_flight: VecDeque::new(), bytes: 0, waiting_for_key: true }
    }

    pub(crate) fn window(bitrate: u64) -> usize {
        MIN_WINDOW.max((bitrate * WINDOW_MS / 1_000 / 8) as usize)
    }

    pub(crate) fn admit(&mut self, bytes: usize, key: bool, bitrate: u64) -> Verdict {
        if self.waiting_for_key && !key {
            return Verdict::Skip;
        }
        let fits = self.in_flight.is_empty() || (self.in_flight.len() < MAX_IN_FLIGHT && self.bytes + bytes <= Self::window(bitrate));
        if !fits {
            self.waiting_for_key = true;
            return Verdict::Drop;
        }
        self.waiting_for_key = false;
        Verdict::Send
    }

    pub(crate) fn sent(&mut self, frame: u32, bytes: usize, captured: u64, now: u64) {
        self.in_flight.push_back(InFlight { frame, bytes, captured, queued: now });
        self.bytes += bytes;
    }

    /// The viewer has `frame` and every earlier one: the round trip (less decoding) and the latency from capture (less
    /// the acknowledgement's way back), or None when it says nothing new.
    pub(crate) fn acknowledge(&mut self, frame: u32, decode_ms: u64, now: u64) -> Option<(u64, u64)> {
        let mut newest = None;
        while self.in_flight.front().is_some_and(|f| f.frame <= frame) {
            let f = self.in_flight.pop_front()?;
            self.bytes -= f.bytes;
            newest = Some(f);
        }
        let f = newest.filter(|f| f.frame == frame)?;
        let rtt = now.saturating_sub(f.queued).saturating_sub(decode_ms);
        Some((rtt, now.saturating_sub(f.captured).saturating_sub(rtt / 2)))
    }

    fn oldest(&self) -> Option<u64> {
        self.in_flight.front().map(|f| f.queued)
    }
}

/// The bit rate's way down and up; each call returns the new rate when it changed.
pub(crate) struct Rate {
    pub(crate) bitrate: u64,
    least_rtt: Option<u64>,
    last_decrease: Option<u64>,
    steady_since: u64,
}

impl Rate {
    pub(crate) fn new(now: u64) -> Rate {
        Rate { bitrate: START_BITRATE, least_rtt: None, last_decrease: None, steady_since: now }
    }

    pub(crate) fn on_rtt(&mut self, rtt: u64, now: u64) -> Option<u64> {
        let least = self.least_rtt.map_or(rtt, |l| l.min(rtt));
        self.least_rtt = Some(least);
        if rtt > least + RTT_GROWTH_MS {
            self.congested(now)
        } else {
            self.grow(now)
        }
    }

    pub(crate) fn congested(&mut self, now: u64) -> Option<u64> {
        self.steady_since = now;
        if self.last_decrease.is_some_and(|t| now.saturating_sub(t) < DECREASE_SPACING_MS) {
            return None;
        }
        self.last_decrease = Some(now);
        self.set(self.bitrate * 3 / 4)
    }

    pub(crate) fn grow(&mut self, now: u64) -> Option<u64> {
        if now.saturating_sub(self.steady_since) < INCREASE_AFTER_MS {
            return None;
        }
        self.steady_since = now;
        self.set(self.bitrate * 115 / 100)
    }

    fn set(&mut self, value: u64) -> Option<u64> {
        let next = value.clamp(MIN_BITRATE, MAX_BITRATE);
        if next == self.bitrate {
            return None;
        }
        self.bitrate = next;
        Some(next)
    }
}

/// The current second's numbers for `stats`.
struct Second {
    since: u64,
    frames: u64,
    dropped: u64,
    bytes: u64,
    latency_sum: u64,
    latencies: u64,
    last_latency: u64,
    last_rtt: u64,
}

impl Second {
    fn new(now: u64) -> Second {
        Second { since: now, frames: 0, dropped: 0, bytes: 0, latency_sum: 0, latencies: 0, last_latency: 0, last_rtt: 0 }
    }

    /// The numbers within the wire's limits, and the next second begins.
    fn take(&mut self, now: u64, bitrate: u64) -> Map<String, Value> {
        let elapsed = now.saturating_sub(self.since).max(1);
        let latency = self.latency_sum.checked_div(self.latencies).unwrap_or(self.last_latency);
        let numbers = [
            ("latencyMs", latency.min(60_000)),
            ("rttMs", self.last_rtt.min(60_000)),
            ("bitrate", bitrate),
            ("sentBitrate", (self.bytes * 8 * 1_000 / elapsed).min(50_000_000)),
            ("fps", ((self.frames * 1_000 + elapsed / 2) / elapsed).min(120)),
            ("dropped", self.dropped.min(1_000)),
        ];
        *self = Second { last_latency: self.last_latency, last_rtt: self.last_rtt, ..Second::new(now) };
        numbers.into_iter().map(|(k, v)| (k.to_string(), json!(v))).collect()
    }
}

// MARK: - The engine

struct Stream {
    handle: u64,
    lane: Lane,
    stream_id: String,
    /// The session it started on.
    link: Handle,
    sequence: u64,
    viewer_sequence: u64,
    /// The viewer answered `started`.
    running: bool,
    width: u32,
    height: u32,
    generation: u64,
    frame: u32,
    pacer: FramePacer,
    rate: Rate,
    second: Second,
    last_key: Option<u64>,
    started_at: u64,
    last_ack: u64,
}

type Events = Vec<(&'static str, u64, Value)>;

impl Stream {
    fn next(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    fn send(&self, kind: &'static str, v: &Value) -> bool {
        self.link.send_encrypted(kind, v.to_string().into_bytes(), crate::crypto::uuid4())
    }

    /// Asks the host for a key frame, at most every 500 ms unless `force`.
    fn want_key(&mut self, now: u64, force: bool, events: &mut Events) {
        if !force && self.last_key.is_some_and(|t| now.saturating_sub(t) < KEY_SPACING_MS) {
            return;
        }
        self.last_key = Some(now);
        events.push(("keyframe", self.handle, json!({"stream": self.handle})));
    }

    fn rate_changed(&self, changed: Option<u64>, events: &mut Events) {
        if let Some(bitrate) = changed {
            events.push(("bitrate", self.handle, json!({"stream": self.handle, "bitrate": bitrate})));
        }
    }

    /// A frame that did not go because the link is behind: nothing up to the next key frame goes either.
    fn congested(&mut self, now: u64, events: &mut Events) {
        self.second.dropped += 1;
        self.pacer.waiting_for_key = true;
        let changed = self.rate.congested(now);
        self.rate_changed(changed, events);
        self.want_key(now, false, events);
    }

    fn json(&self) -> Value {
        json!({"stream": self.handle, "streamId": self.stream_id, "running": self.running, "width": self.width, "height": self.height, "fps": FPS, "bitrate": self.rate.bitrate})
    }
}

struct Request {
    id: String,
    at: Instant,
}

#[derive(Default)]
struct Peer {
    lane: Option<Lane>,
    open: Option<Request>,
    last_request: Option<Instant>,
    /// The host is capturing for this device, at this size.
    capture: Option<(u32, u32)>,
    stream: Option<Stream>,
}

/// Every device that may see this one's screen.
#[derive(Default)]
pub struct State {
    peers: HashMap<String, Peer>,
    ticking: bool,
}

/// Messages go out inside the lock (they are only queued on the session, and must keep their order); the host hears
/// about it after.
fn with<R>(inner: &Inner, device_id: &str, f: impl FnOnce(&mut Peer, &mut Events) -> R) -> R {
    let mut events = Events::new();
    let r = {
        let mut st = inner.phone.share.lock().unwrap();
        f(st.peers.entry(device_id.to_string()).or_default(), &mut events)
    };
    for (what, id, v) in events {
        phone::emit(inner, Area::Share, device_id, what, id, v);
    }
    r
}

/// The device watches this one's screen on `lane`, so that lane's messages from it are a viewer's.
pub(crate) fn takes(inner: &Inner, device_id: &str, lane: Lane) -> bool {
    inner.phone.share.lock().unwrap().peers.get(device_id).is_some_and(|p| p.lane == Some(lane))
}

/// Ends the stream here and tells the host.
fn end(peer: &mut Peer, events: &mut Events, reason: &str, by: &str) {
    if let Some(s) = peer.stream.take() {
        events.push(("stopped", s.handle, json!({"stream": s.handle, "reason": reason, "by": by})));
    }
}

/// Tells the viewer why and ends the stream.
fn stop(peer: &mut Peer, events: &mut Events, reason: &str) {
    if let Some(s) = peer.stream.as_mut() {
        let sequence = s.next();
        s.send(s.lane.stop_kind(), &screen::stop_payload(&s.stream_id, sequence, s.lane.stop_reason(reason)));
    }
    end(peer, events, reason, "here");
}

/// Sends the start of a new stream over `link`, answering the open request if there is one.
fn begin(peer: &mut Peer, events: &mut Events, lane: Lane, link: Handle, handle: u64, (width, height): (u32, u32)) -> bool {
    end(peer, events, "replaced", "here");
    let request = peer.open.take();
    let now = clock_ms();
    let stream = Stream {
        handle,
        lane,
        stream_id: crate::crypto::uuid4(),
        link,
        sequence: 1,
        viewer_sequence: 0,
        running: false,
        width,
        height,
        generation: 1,
        frame: 0,
        pacer: FramePacer::new(),
        rate: Rate::new(now),
        second: Second::new(now),
        last_key: None,
        started_at: now,
        last_ack: now,
    };
    let start = start_payload(lane, &stream.stream_id, request.as_ref().map(|r| r.id.as_str()), width, height, stream.rate.bitrate);
    let sent = stream.send(lane.start_kind(), &start);
    if sent {
        peer.stream = Some(stream);
    }
    sent
}

pub(crate) fn receive(inner: &Inner, device_id: &str, kind: &str, plain: &[u8]) {
    if inner.simulating.load(Ordering::Relaxed) {
        crate::sim::receive(inner, device_id, kind, plain);
        return;
    }
    let lane = lane_of(kind);
    if !takes(inner, device_id, lane) {
        return;
    }
    match kind {
        "screen.request" | "display.request" => requested(inner, device_id, lane, plain),
        "screen.started" | "display.started" => {
            let Some((stream_id, sequence)) = decode_started(plain) else { return };
            with(inner, device_id, |p, events| {
                let Some(s) = p.stream.as_mut().filter(|s| s.stream_id == stream_id && sequence > s.viewer_sequence) else { return };
                s.viewer_sequence = sequence;
                if s.running {
                    return;
                }
                let now = clock_ms();
                s.running = true;
                s.last_ack = now;
                s.second = Second::new(now);
                events.push(("started", s.handle, s.json()));
                s.want_key(now, true, events);
            });
        }
        "screen.ack" | "display.ack" => {
            let Some(ack) = decode_ack(plain) else { return };
            with(inner, device_id, |p, events| {
                let Some(s) = p.stream.as_mut().filter(|s| s.stream_id == ack.stream_id && ack.sequence > s.viewer_sequence) else { return };
                let now = clock_ms();
                s.viewer_sequence = ack.sequence;
                s.last_ack = now;
                if let Some((rtt, latency)) = s.pacer.acknowledge(ack.frame, ack.decode_ms, now) {
                    s.second.latency_sum += latency;
                    s.second.latencies += 1;
                    s.second.last_latency = latency;
                    s.second.last_rtt = rtt;
                    let changed = s.rate.on_rtt(rtt, now);
                    s.rate_changed(changed, events);
                }
                if ack.keyframe {
                    s.pacer.waiting_for_key = true;
                    s.want_key(now, false, events);
                }
            });
        }
        "screen.stop" | "display.stop" => {
            let decoded = if lane == Lane::Phone { screen::decode_stop(plain) } else { crate::display::decode_stop(plain) };
            let Some((stream_id, sequence, reason)) = decoded else { return };
            with(inner, device_id, |p, events| {
                if p.stream.as_ref().is_some_and(|s| s.stream_id == stream_id && sequence > s.viewer_sequence) {
                    p.capture = None;
                    end(p, events, &reason, "viewer");
                }
            });
        }
        "display.control" => {
            // Never offered. A viewer that asks anyway hears so rather than wait.
            let Some(o) = phone::versioned(plain, MESSAGE) else { return };
            let Some((stream_id, sequence)) = header(&o) else { return };
            let begins = o.get("action").and_then(Value::as_str) == Some("begin");
            with(inner, device_id, |p, _| {
                let Some(s) = p.stream.as_mut().filter(|s| s.stream_id == stream_id && sequence > s.viewer_sequence) else { return };
                s.viewer_sequence = sequence;
                if begins {
                    let sequence = s.next();
                    s.send("display.control", &json!({"version": 1, "streamId": s.stream_id, "sequence": sequence, "state": "refused", "reason": "permission"}));
                }
            });
        }
        // screen.start, frames and the rest of a source's messages: this device is the source here.
        _ => {}
    }
}

fn requested(inner: &Inner, device_id: &str, lane: Lane, plain: &[u8]) {
    let Some((id, can_show)) = decode_request(lane, plain) else { return };
    let Ok((link, _)) = inner.feature_session(device_id, lane.feature()) else { return };
    let handle = inner.next_id();
    let live = with(inner, device_id, |p, events| {
        let answer = |status: &str| link.send_encrypted(lane.status_kind(), status_payload(&id, status).to_string().into_bytes(), crate::crypto::uuid4());
        let soon = p.last_request.is_some_and(|t| t.elapsed() < REQUEST_SPACING);
        p.last_request = Some(Instant::now());
        if !can_show {
            answer("failed");
            return false;
        }
        // An Android viewer that asks again wants a new stream; the old one ends here (docs/protocol.md "Asking"). Others
        // hear that this device is busy.
        if soon || p.open.is_some() || (p.stream.is_some() && lane == Lane::Phone) {
            answer("busy");
            return p.open.is_some() || p.stream.is_some();
        }
        p.open = Some(Request { id: id.clone(), at: Instant::now() });
        if let Some(size) = p.capture {
            // The person already said yes on this device and iOS is capturing: this is what the capture waited for.
            return begin(p, events, lane, link.clone(), handle, size);
        }
        answer("waiting");
        events.push(("request", 0, json!({"requestId": id, "lane": lane.name()})));
        true
    });
    if live {
        ensure_ticking(inner);
    }
}

/// Why a frame could not be taken at all.
#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// Not an Annex B access unit.
    Invalid,
    /// The stream has ended.
    Ended,
}

/// One encoded access unit from the host (Annex B; a key frame starts with its SPS and PPS), captured `age_ms` ago.
/// Ok(true) when it went, Ok(false) when it was left out: a `keyframe` event follows when one is needed.
pub(crate) fn frame(inner: &Inner, stream: u64, data: &[u8], key: bool, capture_micros: i64, age_ms: u32) -> Result<bool, FrameError> {
    if !screen::starts_with_start_code(data) || capture_micros < 0 {
        return Err(FrameError::Invalid);
    }
    let device = {
        let st = inner.phone.share.lock().unwrap();
        st.peers.iter().find(|(_, p)| p.stream.as_ref().is_some_and(|s| s.handle == stream)).map(|(d, _)| d.clone())
    };
    let Some(device) = device else { return Err(FrameError::Ended) };
    with(inner, &device, |p, events| {
        let Some(s) = p.stream.as_mut().filter(|s| s.handle == stream) else { return Err(FrameError::Ended) };
        if !s.running {
            return Ok(false);
        }
        let now = clock_ms();
        if data.len() > PART * MAX_PARTS {
            s.congested(now, events);
            return Ok(false);
        }
        match s.pacer.admit(data.len(), key, s.rate.bitrate) {
            Verdict::Send => {}
            Verdict::Skip => {
                s.second.dropped += 1;
                s.want_key(now, false, events);
                return Ok(false);
            }
            Verdict::Drop => {
                s.congested(now, events);
                return Ok(false);
            }
        }
        s.frame += 1;
        let body = if data.starts_with(&[0, 0, 0, 1]) { 4 } else { 3 };
        let parameter_sets = data.get(body).is_some_and(|b| b & 0x1f == 7);
        let count = data.len().div_ceil(PART);
        for (n, chunk) in data.chunks(PART).enumerate() {
            let part = Part {
                stream_id: s.stream_id.clone(),
                sequence: s.next(),
                frame: s.frame,
                part: n as u16,
                key,
                parameter_sets,
                last: n + 1 == count,
                capture_micros,
                payload: chunk.to_vec(),
            };
            // No messageId: the header carries the stream's sequence.
            if !s.link.send_encrypted(s.lane.frame_kind(), screen::encode_part(&part), String::new()) {
                if !s.link.is_open() {
                    p.capture = None;
                    end(p, events, "disconnected", "here");
                    return Err(FrameError::Ended);
                }
                // The session's queue is full. What went of this frame is lost to the viewer, which waits for a key frame.
                s.congested(now, events);
                return Ok(false);
            }
        }
        s.pacer.sent(s.frame, data.len(), now.saturating_sub(u64::from(age_ms)), now);
        s.second.frames += 1;
        s.second.bytes += data.len() as u64;
        Ok(true)
    })
}

fn ensure_ticking(inner: &Inner) {
    {
        let mut st = inner.phone.share.lock().unwrap();
        if st.ticking {
            return;
        }
        st.ticking = true;
    }
    phone::after(inner, Duration::from_secs(1), tick);
}

/// Once a second while anything is open: expiry, timeouts, the bit rate's growth and `stats`.
fn tick(inner: &Inner) {
    let devices: Vec<String> = inner.phone.share.lock().unwrap().peers.keys().cloned().collect();
    for d in devices {
        with(inner, &d, |p, events| {
            if p.open.as_ref().is_some_and(|r| r.at.elapsed() >= REQUEST_LIFETIME) {
                if let Some(r) = p.open.take() {
                    events.push(("request_ended", 0, json!({"requestId": r.id, "reason": "expired"})));
                }
            }
            let now = clock_ms();
            let Some(s) = p.stream.as_mut() else { return };
            let silent = if s.running {
                s.pacer.oldest().is_some_and(|t| now.saturating_sub(t) >= ACK_TIMEOUT_MS) && now.saturating_sub(s.last_ack) >= ACK_TIMEOUT_MS
            } else {
                now.saturating_sub(s.started_at) >= STARTED_TIMEOUT_MS
            };
            if silent {
                p.capture = None;
                stop(p, events, "timeout");
                return;
            }
            if !s.running {
                return;
            }
            let changed = s.rate.grow(now);
            s.rate_changed(changed, events);
            // A still screen sends nothing by itself, so a key frame still owed is asked for again.
            if s.pacer.waiting_for_key {
                s.want_key(now, false, events);
            }
            let mut stats = s.second.take(now, s.rate.bitrate);
            let mut shown = stats.clone();
            shown.insert("stream".into(), json!(s.handle));
            stats.insert("version".into(), json!(1));
            stats.insert("streamId".into(), json!(s.stream_id));
            stats.insert("sequence".into(), json!(s.next()));
            s.send(s.lane.stats_kind(), &Value::Object(stats));
            events.push(("stats", s.handle, Value::Object(shown)));
        });
    }
    let again = {
        let mut st = inner.phone.share.lock().unwrap();
        st.ticking = st.peers.values().any(|p| p.open.is_some() || p.stream.is_some());
        st.ticking
    };
    if again {
        phone::after(inner, Duration::from_secs(1), tick);
    }
}

pub(crate) fn command(inner: &Inner, device_id: &str, command: &Value) -> Value {
    let size = || Some((valid_side(command.get("width"))?, valid_side(command.get("height"))?));
    match phone::op(command) {
        Some("role") => {
            let lane = match command.get("lane").and_then(Value::as_str) {
                Some("phone") => Some(Lane::Phone),
                Some("display") => Some(Lane::Display),
                Some("off") => None,
                _ => return phone::error("invalid"),
            };
            with(inner, device_id, |p, events| {
                if p.lane != lane {
                    stop(p, events, "disabled");
                    p.open = None;
                    p.capture = None;
                    p.lane = lane;
                }
            });
            phone::ok(json!({}))
        }
        Some("status") => {
            let lane = with(inner, device_id, |p, _| p.lane);
            let available = lane.is_some_and(|l| inner.feature_session(device_id, l.feature()).is_ok());
            with(inner, device_id, |p, _| {
                phone::ok(json!({
                    "lane": lane.map(Lane::name),
                    "available": available,
                    "capturing": p.capture.is_some(),
                    "request": p.open.as_ref().map(|r| r.id.clone()),
                    "stream": p.stream.as_ref().map(Stream::json),
                }))
            })
        }
        Some("answer") => {
            let Some(lane) = with(inner, device_id, |p, _| p.lane) else { return phone::error("invalid") };
            let (Some(id), Some(status)) = (request_id(command.get("requestId")), command.get("status").and_then(Value::as_str).and_then(|s| lane.answer(s))) else {
                return phone::error("invalid");
            };
            if !with(inner, device_id, |p, _| p.open.take_if(|r| r.id == id).is_some()) {
                return phone::error("expired");
            }
            match inner.encrypted_to(device_id, lane.feature(), lane.status_kind(), status_payload(&id, status).to_string()) {
                Ok(()) => phone::ok(json!({})),
                Err(_) => phone::error("not_connected"),
            }
        }
        Some("start") => {
            let Some(size) = size() else { return phone::error("invalid") };
            let Some(lane) = with(inner, device_id, |p, _| p.lane) else { return phone::error("invalid") };
            let link = match inner.feature_session(device_id, lane.feature()) {
                Ok((link, _)) => link,
                Err(ClientError::FeatureOff) => return phone::error("feature_off"),
                Err(_) => return phone::error("not_connected"),
            };
            let handle = inner.next_id();
            let answer = with(inner, device_id, |p, events| {
                if let Some(s) = &p.stream {
                    return phone::ok(json!({"stream": s.handle}));
                }
                p.capture = Some(size);
                // An Android phone takes a stream only as the answer to its own request.
                if lane == Lane::Display && p.open.is_none() {
                    return phone::ok(json!({"waiting": true}));
                }
                if begin(p, events, lane, link, handle, size) {
                    phone::ok(json!({"stream": handle}))
                } else {
                    p.capture = None;
                    phone::error("not_connected")
                }
            });
            ensure_ticking(inner);
            answer
        }
        Some("geometry") => {
            // The device turned: the next frame is a key frame of the new size. A phone lane's viewer reads the size from
            // it; an Android viewer is told first.
            let Some(size) = size() else { return phone::error("invalid") };
            with(inner, device_id, |p, events| {
                if p.capture.is_none() {
                    return phone::error("invalid");
                }
                p.capture = Some(size);
                if let Some(s) = p.stream.as_mut().filter(|s| (s.width, s.height) != size) {
                    (s.width, s.height) = size;
                    s.generation += 1;
                    if s.lane == Lane::Display {
                        let sequence = s.next();
                        let geometry = geometry_json(s.generation, s.width, s.height);
                        s.send("display.geometry", &json!({"version": 1, "streamId": s.stream_id, "sequence": sequence, "geometry": geometry}));
                    }
                    s.pacer.waiting_for_key = true;
                    if s.running {
                        s.want_key(clock_ms(), true, events);
                    }
                }
                phone::ok(json!({}))
            })
        }
        Some("stop") => {
            let reason = match command.get("reason").and_then(Value::as_str) {
                None | Some("user") => "user",
                Some("ended") => "ended",
                Some("locked") => "locked",
                Some("disabled") => "disabled",
                Some("failed") => "failed",
                Some(_) => return phone::error("invalid"),
            };
            with(inner, device_id, |p, events| {
                p.capture = None;
                stop(p, events, reason);
            });
            phone::ok(json!({}))
        }
        _ => phone::error("invalid"),
    }
}

/// The host turned sharing off for the device, or the device stopped showing screens.
pub(crate) fn features_changed(inner: &Inner, device_id: &str) {
    let Some(lane) = inner.phone.share.lock().unwrap().peers.get(device_id).and_then(|p| p.lane) else { return };
    let local = inner.policy_for(device_id).get(lane.feature());
    let remote = inner.remote_features(device_id).map(|r| r.get(lane.feature()));
    if local && remote != Some(false) {
        return;
    }
    with(inner, device_id, |p, events| {
        if let Some(r) = p.open.take() {
            events.push(("request_ended", 0, json!({"requestId": r.id, "reason": "disabled"})));
        }
        p.capture = None;
        if !local {
            stop(p, events, "disabled");
        } else {
            end(p, events, "disabled", "viewer");
        }
    });
}

pub(crate) fn disconnected(inner: &Inner, device_id: &str) {
    if !inner.phone.share.lock().unwrap().peers.contains_key(device_id) {
        return;
    }
    with(inner, device_id, |p, events| {
        if let Some(r) = p.open.take() {
            events.push(("request_ended", 0, json!({"requestId": r.id, "reason": "disconnected"})));
        }
        // The viewer's next session may ask at once.
        p.last_request = None;
        p.capture = None;
        end(p, events, "disconnected", "here");
    });
}

pub(crate) fn forgotten(inner: &Inner, device_id: &str) {
    disconnected(inner, device_id);
    inner.phone.share.lock().unwrap().peers.remove(device_id);
}

#[cfg(test)]
mod tests;
