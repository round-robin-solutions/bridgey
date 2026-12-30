//! The Calls page without GTK: which phone it shows and in which state, the rows and words, what a pasted number or a
//! `tel:` address means, and the call card. The same rules as the Windows app (CallsViewModel.cs); the list, the search
//! and the calls themselves are bridgey_core's (rust/client/src/calls.rs).
//!
//! Names and numbers are never logged.

use std::collections::{HashSet, VecDeque};

use bridgey_core::calls::normalized_number;
use gtk::glib;
use serde_json::Value;

use crate::i18n::{t, tf};
use crate::platform::NoticeKey;
use crate::state::{Device, PhoneNotice};

pub const DIALER: &str = "dialer_draft1";
pub const CALLS: &str = "calls";
/// Recent calls shown, as the Mac and Windows show unless told otherwise.
pub const RECENTS: u64 = 20;

// ---- Which phone, and what it offers ----

/// What the page shows for a phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// No phone is paired.
    NoPhone,
    /// Calls are off on this computer (for this phone).
    OffHere,
    NotConnected,
    /// The phone is away, with its contacts or call history kept on this computer: they show, and nothing can be called.
    Kept,
    /// Connected a moment ago: the phone has not said what it allows yet.
    Connecting,
    /// The phone does not allow this computer to call.
    OffOnPhone,
    /// The phone takes one number at a time (`calls`), without the Calls window.
    NumbersOnly,
    Ready,
}

impl View {
    pub fn can_call(self) -> bool {
        matches!(self, View::NumbersOnly | View::Ready)
    }

    /// There is a list to show.
    pub fn has_list(self) -> bool {
        self.can_call() || self == View::Kept
    }
}

/// `kept`: this computer has a copy of the phone's contacts or call history.
pub fn view(device: Option<&Device>, kept: bool) -> View {
    let Some(d) = device else { return View::NoPhone };
    let on = |key: &str| d.remote.get(key) == Some(&true);
    if !d.local_on(DIALER) && !d.local_on(CALLS) {
        View::OffHere
    } else if !d.connected {
        if kept { View::Kept } else { View::NotConnected }
    } else if d.remote.is_empty() {
        View::Connecting
    } else if d.ready(DIALER) {
        View::Ready
    } else if d.ready(CALLS) {
        View::NumbersOnly
    } else if on(DIALER) || on(CALLS) {
        View::OffHere
    } else {
        View::OffOnPhone
    }
}

fn is_phone(d: &Device) -> bool {
    d.may_be_phone() && d.platform.as_deref() != Some("cli")
}

/// The phone to show: the one the person chose while it is paired, else the first that can call, else the first
/// connected one.
pub fn pick(devices: &[Device], chosen: Option<&str>) -> Option<String> {
    let phones: Vec<&Device> = devices.iter().filter(|d| is_phone(d)).collect();
    chosen
        .and_then(|id| phones.iter().find(|d| d.id == id))
        .or_else(|| phones.iter().find(|d| d.calls_ready()))
        .or_else(|| phones.iter().find(|d| d.connected))
        .or_else(|| phones.first())
        .map(|d| d.id.clone())
}

/// The phones to choose between: those that can call now, those away with something `kept` here and the one shown; every
/// phone while none can.
pub fn choices<'a>(devices: &'a [Device], shown: Option<&str>, kept: &dyn Fn(&Device) -> bool) -> Vec<&'a Device> {
    let phones: Vec<&Device> = devices.iter().filter(|d| is_phone(d)).collect();
    if !phones.iter().any(|d| d.calls_ready()) {
        return phones;
    }
    phones.into_iter().filter(|d| d.calls_ready() || Some(d.id.as_str()) == shown || kept(d)).collect()
}

// ---- What the phone says (the core's `state`) ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sim {
    pub sub_id: i64,
    pub slot: i64,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhoneState {
    /// The phone has said what it allows (dialer.status).
    pub known: bool,
    /// What this computer keeps of the phone, also while it is away.
    pub kept_contacts: bool,
    pub kept_history: bool,
    pub contacts: String,
    pub recents: String,
    pub whatsapp: bool,
    pub sims: Vec<Sim>,
    pub calling: bool,
    pub searching: bool,
    pub contacts_query: String,
    pub contacts_error: Option<String>,
    pub loading_recents: bool,
    pub recents_loaded: bool,
    pub recents_error: Option<String>,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn some_text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}

impl PhoneState {
    pub fn read(v: &Value) -> PhoneState {
        let p = &v["phone"];
        PhoneState {
            known: p.is_object(),
            kept_contacts: flag(&v["kept"]["contacts"]),
            kept_history: flag(&v["kept"]["history"]),
            contacts: text(&p["contacts"]),
            recents: text(&p["recents"]),
            whatsapp: flag(&p["whatsapp"]),
            sims: sims(&p["sims"]),
            calling: flag(&v["calling"]),
            searching: flag(&v["searching"]),
            contacts_query: text(&v["contactsQuery"]),
            contacts_error: some_text(&v["contactsError"]),
            loading_recents: flag(&v["loadingRecents"]),
            recents_loaded: flag(&v["recentsLoaded"]),
            recents_error: some_text(&v["recentsError"]),
        }
    }
}

/// The phone's SIMs by name; "SIM 1" for one without a name, and both when two share a name.
fn sims(v: &Value) -> Vec<Sim> {
    let read: Vec<(i64, i64, String)> = v.as_array().into_iter().flatten().filter_map(|s| Some((s["subId"].as_i64()?, s["slot"].as_i64()?, text(&s["label"])))).collect();
    read.iter()
        .map(|(sub_id, slot, name)| {
            let number = tf("calls.sim", &[&(slot + 1).to_string()]);
            let label = if name.trim().is_empty() {
                number
            } else if read.iter().filter(|r| r.2 == *name).count() > 1 {
                format!("{name} ({number})")
            } else {
                name.clone()
            };
            Sim { sub_id: *sub_id, slot: *slot, label }
        })
        .collect()
}

/// The setting (`callsSim`) that remembers a SIM by its slot; a phone's third or fourth is remembered until Bridgey quits.
pub fn sim_setting(slot: i64) -> Option<&'static str> {
    match slot {
        0 => Some("sim1"),
        1 => Some("sim2"),
        _ => None,
    }
}

/// The SIM the next call uses, as the core decides it: the one picked here while the phone has it, then the remembered
/// slot; None asks.
pub fn chosen_sim(sims: &[Sim], setting: &str, picked: Option<i64>) -> Option<usize> {
    picked.and_then(|p| sims.iter().position(|s| s.sub_id == p)).or_else(|| sims.iter().position(|s| sim_setting(s.slot) == Some(setting)))
}

// ---- Numbers ----

/// What was typed or pasted, as the core should read it. A number copied from a page or a document often carries
/// no-break spaces, typographic hyphens or invisible marks, or a whole `tel:` address; anything that is not a number
/// stays as it is (a name to search).
pub fn typed(value: &str) -> String {
    let tidy = tidy(value);
    if normalized_number(&tidy).is_some() {
        return tidy;
    }
    number_from_tel(value).unwrap_or_else(|| value.trim().to_string())
}

fn tidy(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}' => {}
            '\u{2010}'..='\u{2015}' | '\u{2212}' => out.push('-'),
            c if c.is_whitespace() => out.push(' '),
            c => out.push(c),
        }
    }
    out.trim().to_string()
}

pub fn is_number(value: &str) -> bool {
    normalized_number(value).is_some()
}

pub fn is_tel(value: &str) -> bool {
    value.trim().get(..4).is_some_and(|p| p.eq_ignore_ascii_case("tel:"))
}

/// The number of a `tel:` address (RFC 3966, without its parameters), or None when Bridgey could not call it.
pub fn number_from_tel(value: &str) -> Option<String> {
    if !is_tel(value) {
        return None;
    }
    let rest = &value.trim()[4..];
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let number = tidy(&unescape(rest.split([';', '?', '#']).next()?)?);
    is_number(&number).then_some(number)
}

fn unescape(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(value.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The address that opens a number's chat in WhatsApp on this computer.
pub fn whatsapp_here(number: &str) -> Option<String> {
    Some(format!("whatsapp://send?phone={}", normalized_number(number)?.trim_start_matches('+')))
}

// ---- The list ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Number,
    Contact,
    Recent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    /// The contact's ID, for its photo.
    pub contact: Option<i64>,
    /// What Call on this row dials.
    pub number: Option<String>,
    /// Every number of a contact that has several: (label, number).
    pub numbers: Vec<(String, String)>,
    pub voice: Option<i64>,
    pub video: Option<i64>,
    /// A missed, declined or blocked call.
    pub missed: bool,
    pub icon: Option<&'static str>,
}

pub fn rows(answer: &Value, now: &glib::DateTime) -> Vec<Row> {
    answer["rows"].as_array().into_iter().flatten().map(|r| row(r, now)).collect()
}

fn join(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

fn row(v: &Value, now: &glib::DateTime) -> Row {
    let id = text(&v["rowId"]);
    let number = some_text(&v["number"]);
    let address = text(&v["address"]);
    let empty = Row { id, kind: Kind::Number, title: String::new(), detail: String::new(), contact: None, number, numbers: vec![], voice: None, video: None, missed: false, icon: None };
    match v["kind"].as_str() {
        Some("number") => Row { title: tf("calls.row.number", &[&address]), ..empty },
        Some("contact") => {
            let numbers: Vec<(String, String)> = v["numbers"].as_array().into_iter().flatten().map(|n| (text(&n["label"]), text(&n["address"]))).collect();
            let whatsapp = |key: &str| v["whatsapp"].as_array().into_iter().flatten().find_map(|w| w[key].as_i64());
            let detail = numbers.first().map(|(label, number)| join(&[label, number])).unwrap_or_else(|| t("calls.row.whatsapp_only").to_string());
            Row { kind: Kind::Contact, title: text(&v["name"]), detail, contact: v["id"].as_i64(), voice: whatsapp("voice"), video: whatsapp("video"), numbers: if numbers.len() > 1 { numbers } else { vec![] }, ..empty }
        }
        _ => {
            let title = some_text(&v["name"]).or_else(|| some_text(&v["address"])).unwrap_or_else(|| t("calls.row.private").to_string());
            let (word, icon, missed) = match v["type"].as_str().unwrap_or("") {
                "outgoing" => (t("calls.type.outgoing"), "call-outgoing-symbolic", false),
                "missed" => (t("calls.type.missed"), "call-missed-symbolic", true),
                "rejected" => (t("calls.type.declined"), "call-missed-symbolic", true),
                "blocked" => (t("calls.type.blocked"), "call-missed-symbolic", true),
                "voicemail" => (t("calls.type.voicemail"), "call-incoming-symbolic", false),
                _ => (t("calls.type.incoming"), "call-incoming-symbolic", false),
            };
            let detail = join(&[word, &relative(v["date"].as_i64().unwrap_or(0), now), &duration(v["duration"].as_i64().unwrap_or(0)), v["sim"].as_str().unwrap_or("")]);
            Row { kind: Kind::Recent, title, detail, missed, icon: Some(icon), ..empty }
        }
    }
}

/// "Just now", "5 min ago", "14:20", "Yesterday", "Mon", "12 Nov".
pub fn relative(at_ms: i64, now: &glib::DateTime) -> String {
    let Ok(at) = glib::DateTime::from_unix_local(at_ms / 1000) else { return String::new() };
    let seconds = now.to_unix() - at.to_unix();
    if seconds < 60 {
        return t("calls.time.now").to_string();
    }
    if seconds < 3_600 {
        return tf("calls.time.minutes", &[&(seconds / 60).to_string()]);
    }
    let format = if at.ymd() == now.ymd() {
        "%H:%M"
    } else if now.add_days(-1).is_ok_and(|y| y.ymd() == at.ymd()) {
        return t("calls.time.yesterday").to_string();
    } else if seconds < 6 * 86_400 {
        "%a"
    } else if at.year() == now.year() {
        "%e %b"
    } else {
        "%e %b %Y"
    };
    at.format(format).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// "3 min 4 s", "45 s"; empty when the call did not connect.
pub fn duration(seconds: i64) -> String {
    let n = |v: i64| v.to_string();
    match seconds {
        ..=0 => String::new(),
        1..=59 => tf("calls.duration.s", &[&n(seconds)]),
        60..=3_599 => tf("calls.duration.min", &[&n(seconds / 60), &n(seconds % 60)]),
        _ => tf("calls.duration.h", &[&n(seconds / 3_600), &n(seconds % 3_600 / 60)]),
    }
}

/// What an empty list says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Empty {
    Loading,
    Text(String),
    /// Something the phone did not answer: with Try again.
    Retry(String),
}

pub fn empty(view: View, s: &PhoneState, query: &str, phone: &str) -> Empty {
    if view == View::NumbersOnly {
        return Empty::Text(tf("calls.empty.numbers_only", &[phone]));
    }
    if view == View::Kept {
        let (kept, text) = if query.trim().is_empty() { (s.kept_history, "calls.empty.no_recents") } else { (s.kept_contacts, "calls.empty.no_match") };
        return Empty::Text(if kept { t(text).to_string() } else { String::new() });
    }
    if !s.known {
        return Empty::Loading;
    }
    let permission = |e: &Option<String>| e.as_deref() == Some("permission");
    let query = query.trim();
    if !query.is_empty() {
        return if s.contacts == "off" || permission(&s.contacts_error) {
            Empty::Text(tf("calls.empty.contacts_off", &[phone]))
        } else if s.contacts != "on" {
            Empty::Text(tf("calls.empty.contacts_unavailable", &[phone]))
        } else if s.searching {
            Empty::Loading
        } else if s.contacts_error.is_some() || s.contacts_query != query {
            Empty::Retry(tf("calls.empty.search_failed", &[phone]))
        } else {
            Empty::Text(t("calls.empty.no_match").to_string())
        };
    }
    if s.recents == "off" || permission(&s.recents_error) {
        Empty::Text(tf("calls.empty.recents_off", &[phone]))
    } else if s.recents != "on" {
        Empty::Text(tf("calls.empty.recents_unavailable", &[phone]))
    } else if s.loading_recents {
        Empty::Loading
    } else if !s.recents_loaded || s.recents_error.is_some() {
        Empty::Retry(tf("calls.empty.recents_failed", &[phone]))
    } else {
        Empty::Text(t("calls.empty.no_recents").to_string())
    }
}

// ---- What happened to a call ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub good: bool,
}

impl Notice {
    pub fn bad(text: impl Into<String>) -> Notice {
        Notice { text: text.into(), good: false }
    }
}

/// The line after a call request (an area event `call`).
pub fn notice(result: &str, via: &str, reason: &str, phone: &str) -> Option<Notice> {
    let text = match result {
        "sent" => tf("calls.notice.sent", &[phone]),
        "started" if via.starts_with("whatsapp") => tf("calls.notice.whatsapp", &[phone]),
        "started" => tf("calls.notice.started", &[phone]),
        "confirm" => tf("calls.notice.confirm", &[phone]),
        "no_answer" => tf("calls.notice.no_answer", &[phone]),
        "refused" => match reason {
            "disabled" => tf("calls.notice.disabled", &[phone]),
            "permission" => tf("calls.notice.permission", &[phone]),
            "invalid" => t("calls.notice.invalid").to_string(),
            "emergency" => t("calls.notice.emergency").to_string(),
            "no_sim" => tf("calls.notice.no_sim", &[phone]),
            "rate_limited" => t("calls.notice.wait").to_string(),
            "not_found" => tf("calls.notice.not_found", &[phone]),
            "unavailable" => tf("calls.notice.unavailable", &[phone]),
            _ => tf("calls.notice.failed", &[phone]),
        },
        _ => return None,
    };
    Some(Notice { text, good: matches!(result, "sent" | "started" | "confirm") })
}

/// Why a call did not leave this computer (the error of the core's `call` or `whatsapp`).
pub fn problem(error: &str, phone: &str) -> Notice {
    Notice::bad(match error {
        "too_soon" | "busy" => t("calls.notice.wait").to_string(),
        "invalid" => t("calls.notice.invalid").to_string(),
        _ => tf("calls.notice.not_connected", &[phone]),
    })
}

// ---- The phone's own call: the card and the banner ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Answer,
    End,
    Other,
}

/// Titles are only a hint: Android sends the call's own actions first, in its own order.
pub fn role(title: &str) -> Role {
    const ANSWER: [&str; 4] = ["answer", "accept", "ответить", "принять"];
    const END: [&str; 8] = ["decline", "reject", "hang up", "hangup", "end call", "отклонить", "сбросить", "завершить"];
    let title = title.to_lowercase();
    if END.iter().any(|w| title.contains(w)) {
        Role::End
    } else if ANSWER.iter().any(|w| title.contains(w)) {
        Role::Answer
    } else {
        Role::Other
    }
}

/// The first `limit` of a call's buttons (by index), with one that ends the call kept in when it comes later.
pub fn call_actions(n: &PhoneNotice, limit: usize) -> Vec<usize> {
    let all: Vec<usize> = n.n.actions.iter().enumerate().filter(|(_, a)| !a.allows_reply).map(|(i, _)| i).collect();
    let ends = |i: &usize| role(&n.n.actions[*i].title) == Role::End;
    let mut shown: Vec<usize> = all.iter().take(limit).copied().collect();
    if !shown.is_empty() && !shown.iter().any(ends) {
        if let Some(end) = all.iter().skip(limit).find(|i| ends(i)) {
            *shown.last_mut().expect("not empty") = *end;
        }
    }
    shown
}

/// Who is calling: the notification's title, else the phone app's name.
pub fn caller(n: &PhoneNotice) -> String {
    let title = n.n.title.trim();
    if title.is_empty() { n.n.application_name.trim().to_string() } else { title.to_string() }
}

/// "Incoming call on Pixel 9".
pub fn call_status(n: &PhoneNotice) -> String {
    let key = match n.n.call_type.as_deref() {
        Some("incoming") => "calls.card.incoming",
        Some("ongoing") => "calls.card.ongoing",
        Some("screening") => "calls.card.screening",
        _ => "calls.card.call",
    };
    tf(key, &[&n.device_name])
}

/// A hidden call: another caller under the same notification ID is a new call.
pub type Hidden = HashSet<(NoticeKey, String)>;

/// The call the card shows: the newest incoming one, else the newest; quiet and hidden calls never show.
pub fn card<'a>(notices: &'a VecDeque<PhoneNotice>, hidden: &Hidden) -> Option<&'a PhoneNotice> {
    let shown = || notices.iter().filter(|n| n.n.call_type.is_some() && !n.n.quiet && !hidden.contains(&(n.key(), caller(n))));
    shown().find(|n| n.n.call_type.as_deref() == Some("incoming")).or_else(|| shown().next())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn device(id: &str, connected: bool, local: &[&str], remote: &[&str]) -> Device {
        let map = |keys: &[&str]| keys.iter().map(|k| (k.to_string(), true)).collect();
        Device { id: id.into(), name: id.into(), platform: Some("android".into()), connected, local: map(local), remote: map(remote), ..Default::default() }
    }

    #[test]
    fn each_phone_says_why_it_cannot_call() {
        let v = |d: &Device| view(Some(d), false);
        assert_eq!(view(None, false), View::NoPhone);
        // Kept contacts or calls show with the phone away, and only then.
        assert_eq!(view(Some(&device("a", false, &["dialer_draft1", "calls"], &[])), true), View::Kept);
        assert!(!View::Kept.can_call() && View::Kept.has_list());
        assert_eq!(view(Some(&device("a", true, &["dialer_draft1", "calls"], &["ping"])), true), View::OffOnPhone);
        assert_eq!(v(&device("a", true, &[], &["dialer_draft1", "calls"])), View::OffHere);
        assert_eq!(v(&device("a", false, &["dialer_draft1", "calls"], &[])), View::NotConnected);
        assert_eq!(v(&device("a", true, &["dialer_draft1", "calls"], &[])), View::Connecting);
        assert_eq!(v(&device("a", true, &["dialer_draft1", "calls"], &["ping"])), View::OffOnPhone);
        assert_eq!(v(&device("a", true, &["dialer_draft1", "calls"], &["calls"])), View::NumbersOnly);
        assert_eq!(v(&device("a", true, &["dialer_draft1", "calls"], &["calls", "dialer_draft1"])), View::Ready);
    }

    #[test]
    fn the_chosen_phone_stays_and_otherwise_one_that_can_call_shows() {
        let keys = ["dialer_draft1", "calls"];
        let mac = Device { platform: Some("macos".into()), ..device("mac", true, &keys, &keys) };
        let devices = [mac, device("off", true, &keys, &["ping"]), device("ready", true, &keys, &keys), device("away", false, &keys, &[])];
        assert_eq!(pick(&devices, None).as_deref(), Some("ready"));
        assert_eq!(pick(&devices, Some("away")).as_deref(), Some("away"));
        assert_eq!(pick(&devices, Some("forgotten")).as_deref(), Some("ready"));
        let ids = |shown| choices(&devices, shown, &|_| false).iter().map(|d| d.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(Some("ready")), ["ready"]);
        assert_eq!(ids(Some("away")), ["ready", "away"]);
        assert_eq!(choices(&devices, Some("ready"), &|d| d.id == "away").len(), 2, "a phone with something kept here stays in the list");
        let guest = Device { guest: Some(Default::default()), ..device("guest", true, &keys, &keys) };
        let iphone = Device { platform: Some("ios".into()), ..device("iphone", true, &keys, &keys) };
        assert_eq!(pick(&[guest, iphone], None), None, "neither a guest nor an iPhone is called through");
    }

    #[test]
    fn pasted_numbers_and_tel_addresses_are_read() {
        assert_eq!(typed("\u{202A}+44\u{A0}7700\u{2011}900123\u{202C}\n"), "+44 7700-900123");
        assert_eq!(typed(" tel:+447700900123 "), "+447700900123");
        assert_eq!(typed("  Jean\u{2011}Luc "), "Jean\u{2011}Luc", "a name stays as it is");
        assert_eq!(number_from_tel("TEL:+44%207700%20900123").as_deref(), Some("+44 7700 900123"));
        assert_eq!(number_from_tel("tel://020-7946-0000;ext=12").as_deref(), Some("020-7946-0000"));
        for bad in ["tel:", "tel:*100%23", "tel:alice", "tel:12", "tel:%zz", "https://example.com", "123456"] {
            assert_eq!(number_from_tel(bad), None, "{bad}");
        }
        assert_eq!(whatsapp_here("+44 7700 900123").as_deref(), Some("whatsapp://send?phone=447700900123"));
    }

    #[test]
    fn the_sim_is_the_one_picked_then_the_one_remembered_then_asked() {
        let s = PhoneState::read(&json!({"phone": {"sims": [{"subId": 5, "slot": 0, "label": "EE"}, {"subId": 7, "slot": 1, "label": "EE"}, {"subId": 9, "slot": 2, "label": ""}]}}));
        assert_eq!(s.sims.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["EE (SIM 1)", "EE (SIM 2)", "SIM 3"]);
        assert_eq!(chosen_sim(&s.sims, "ask", None), None);
        assert_eq!(chosen_sim(&s.sims, "sim2", None), Some(1));
        assert_eq!(chosen_sim(&s.sims, "sim2", Some(5)), Some(0));
        assert_eq!(chosen_sim(&s.sims, "sim2", Some(99)), Some(1), "a SIM no longer in the phone");
    }

    #[test]
    fn an_empty_list_says_why() {
        let ready = PhoneState { known: true, contacts: "on".into(), recents: "on".into(), recents_loaded: true, ..Default::default() };
        let say = |s: &PhoneState, q: &str| empty(View::Ready, s, q, "Pixel");
        assert_eq!(say(&PhoneState::default(), ""), Empty::Loading);
        assert_eq!(say(&ready, ""), Empty::Text(t("calls.empty.no_recents").into()));
        assert_eq!(say(&PhoneState { recents: "off".into(), ..ready.clone() }, ""), Empty::Text(tf("calls.empty.recents_off", &["Pixel"])));
        assert_eq!(say(&PhoneState { contacts: "off".into(), ..ready.clone() }, "an"), Empty::Text(tf("calls.empty.contacts_off", &["Pixel"])));
        assert_eq!(say(&PhoneState { contacts_query: "an".into(), ..ready.clone() }, "an "), Empty::Text(t("calls.empty.no_match").into()));
        assert!(matches!(say(&ready, "an"), Empty::Retry(_)), "the phone never answered this search");
        assert!(matches!(say(&PhoneState { recents_loaded: false, ..ready }, ""), Empty::Retry(_)));
    }

    #[test]
    fn rows_read_as_on_windows() {
        let now = glib::DateTime::from_unix_local(1_793_091_600 + 120).unwrap();
        let answer = json!({"rows": [
            {"rowId": "n:112", "kind": "number", "address": "112", "number": "112"},
            {"rowId": "c:7", "kind": "contact", "name": "Anna Kapoor", "number": "+44 1", "numbers": [{"address": "+44 1", "label": "Mobile"}, {"address": "+44 2", "label": null}], "whatsapp": [{"address": "x", "voice": null, "video": 5}, {"address": "y", "voice": 4, "video": 6}]},
            {"rowId": "r:1", "kind": "recent", "address": "", "number": null, "type": "missed", "date": 1_793_091_600_000i64, "duration": 0},
        ]});
        let rows = rows(&answer, &now);
        assert_eq!((rows[1].detail.as_str(), rows[1].voice, rows[1].video, rows[1].numbers.len()), ("Mobile · +44 1", Some(4), Some(5), 2));
        assert_eq!((rows[2].title.as_str(), rows[2].detail.as_str(), rows[2].missed), ("Private number", "Missed · 2 min ago", true));
        assert_eq!(rows[2].number, None);
        assert_eq!([duration(0), duration(45), duration(184), duration(3_720)], ["", "45 s", "3 min 4 s", "1 h 2 min"].map(String::from));
    }

    fn call(id: &str, title: &str, kind: &str, actions: &[&str]) -> PhoneNotice {
        let actions: Vec<Value> = actions.iter().enumerate().map(|(i, a)| json!({"actionToken": i.to_string().repeat(64), "title": a})).collect();
        let post = json!({"notificationId": id, "packageName": "com.phone", "applicationName": "Phone", "title": title, "text": "", "timestamp": 1, "callType": kind, "actions": actions});
        let n = bridgey_core::notifications::decode_post(post.to_string().as_bytes(), false).unwrap();
        PhoneNotice { device_id: "p".into(), device_name: "Pixel".into(), n, received_ms: 0 }
    }

    #[test]
    fn the_card_prefers_a_ringing_call_and_keeps_the_button_that_ends_it() {
        let notices: VecDeque<PhoneNotice> = [call("2", "Rohan", "ongoing", &["Mute", "Speaker", "Hang up"]), call("1", "Anna", "incoming", &["Decline", "Answer"])].into();
        let mut hidden = Hidden::new();
        assert_eq!(caller(card(&notices, &hidden).unwrap()), "Anna");
        hidden.insert((notices[1].key(), "Anna".into()));
        let second = card(&notices, &hidden).unwrap();
        assert_eq!((caller(second).as_str(), call_actions(second, 2)), ("Rohan", vec![0, 2]));
        hidden.insert((notices[0].key(), "Someone else".into()));
        assert!(card(&notices, &hidden).is_some(), "another caller is another call");
        assert_eq!([role("Answer"), role("Отклонить"), role("Speaker")], [Role::Answer, Role::End, Role::Other]);
    }
}
