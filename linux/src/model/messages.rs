//! What the Messages page shows, worked out from what the session client answers (rust/client/src/sms.rs), kept apart
//! from GTK so it can be tested on its own: conversations and messages read from its JSON, which state the page is in,
//! the words for each problem, links in a message, drafts, and when to ask the phone for older ones.

use std::collections::HashMap;
use std::ops::Range;

use bridgey_core::phone::utf16_len;
use bridgey_core::sms::{normalized_address, same_number};
use serde_json::Value;

use crate::i18n::{t, tf};

/// The longest text the phone sends, in UTF-16 units.
pub const LIMIT: usize = 2_000;
/// The session client keeps this many conversations, and this many messages of each; older ones stay on the phone.
pub const KEPT: usize = 200;

/// Text from the phone as GTK takes it: no control characters (a NUL ends a C string and Pango's markup refuses the
/// rest), line breaks and tabs kept.
pub fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

fn text(v: &Value) -> String {
    clean(v.as_str().unwrap_or(""))
}

/// `clean` on one line, for the list.
fn line(v: &Value) -> String {
    text(v).split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Conversation {
    pub thread: i64,
    pub title: String,
    pub snippet: String,
    pub date: i64,
    pub unread: i64,
    pub group: bool,
    /// (number, name or number) of everyone in it.
    pub people: Vec<(String, String)>,
    /// The SIM it uses.
    pub sim: Option<i64>,
}

impl Conversation {
    pub fn read(v: &Value) -> Option<Conversation> {
        let people: Vec<(String, String)> = v["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let (address, name) = (line(&p["address"]), line(&p["name"]));
                (address.clone(), if name.is_empty() { address } else { name })
            })
            .collect();
        Some(Conversation {
            thread: v["threadId"].as_i64().filter(|t| *t >= 1)?,
            title: line(&v["title"]),
            snippet: line(&v["snippet"]),
            date: v["date"].as_i64().unwrap_or(0),
            unread: v["unread"].as_i64().unwrap_or(0).max(0),
            group: v["group"].as_bool().unwrap_or(false),
            people,
            sim: v["subId"].as_i64(),
        })
    }

    /// The number of a conversation with one person.
    pub fn address(&self) -> Option<&str> {
        if self.group {
            return None;
        }
        self.people.first().map(|p| p.0.as_str()).filter(|a| !a.is_empty())
    }

    /// The number under the title, when the title is a name.
    pub fn subtitle(&self) -> &str {
        self.address().filter(|a| *a != self.title).unwrap_or("")
    }

    /// Who in a group wrote a message.
    pub fn name_of(&self, address: &str) -> String {
        self.people.iter().find(|(a, _)| same_number(a, address)).map(|(_, n)| n.clone()).unwrap_or_else(|| address.to_string())
    }

    pub fn is_with(&self, address: &str) -> bool {
        self.address().is_some_and(|a| same_number(a, address))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Received, or sent with nothing more to say.
    Quiet,
    Sending,
    Sent,
    Delivered,
    Failed,
    /// The phone never said how it went, so it may have been sent.
    Unconfirmed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    /// The phone's message ID, or `out:` and the request ID for a text this computer is sending.
    pub key: String,
    /// This computer's send, until the phone's own list has it.
    pub request: Option<String>,
    pub incoming: bool,
    pub address: String,
    pub body: String,
    pub date: i64,
    pub pictures: Vec<String>,
    pub delivery: Delivery,
    /// Why it was not sent.
    pub reason: Option<String>,
    /// The phone sent only the start of a long message.
    pub cut: bool,
}

impl Message {
    pub fn read(v: &Value) -> Option<Message> {
        let incoming = v["direction"].as_str() == Some("in");
        Some(Message {
            key: v["id"].as_str().filter(|i| !i.is_empty())?.to_string(),
            request: None,
            incoming,
            address: line(&v["address"]),
            body: text(&v["body"]),
            date: v["date"].as_i64().unwrap_or(0),
            pictures: v["parts"].as_array().into_iter().flatten().filter_map(|p| p["partId"].as_str().map(str::to_string)).collect(),
            delivery: match v["status"].as_str() {
                _ if incoming => Delivery::Quiet,
                Some("pending") => Delivery::Sending,
                Some("failed") => Delivery::Failed,
                Some("delivered") => Delivery::Delivered,
                _ => Delivery::Quiet,
            },
            reason: None,
            cut: v["truncated"].as_bool().unwrap_or(false),
        })
    }

    pub fn sending(v: &Value) -> Option<Message> {
        let request = v["requestId"].as_str()?.to_string();
        Some(Message {
            key: format!("out:{request}"),
            request: Some(request),
            incoming: false,
            address: line(&v["address"]),
            body: text(&v["body"]),
            date: v["date"].as_i64().unwrap_or(0),
            pictures: vec![],
            delivery: match v["state"].as_str() {
                _ if v["unconfirmed"].as_bool() == Some(true) => Delivery::Unconfirmed,
                Some("sending") => Delivery::Sending,
                Some("sent") => Delivery::Sent,
                Some("delivered") => Delivery::Delivered,
                _ => Delivery::Failed,
            },
            reason: v["reason"].as_str().map(str::to_string),
            cut: false,
        })
    }

    /// Try again and Delete are offered: a send of this computer's that did not go, or may not have.
    pub fn can_retry(&self) -> bool {
        self.request.is_some() && matches!(self.delivery, Delivery::Failed | Delivery::Unconfirmed)
    }

    /// What stands next to the time.
    pub fn state_text(&self, phone: &str) -> String {
        match self.delivery {
            Delivery::Quiet => String::new(),
            Delivery::Sending => t("messages.state.sending").into(),
            Delivery::Sent => t("messages.state.sent").into(),
            Delivery::Delivered => t("messages.state.delivered").into(),
            Delivery::Failed if self.request.is_some() => format!("{}. {}", t("messages.state.failed"), send_problem(self.reason.as_deref(), phone)),
            Delivery::Failed => t("messages.state.failed").into(),
            Delivery::Unconfirmed => tf("messages.unconfirmed", &[phone]),
        }
    }
}

/// A conversation's page (`open`, `messages`), oldest first, then what is still on its way.
pub fn read_messages(answer: &Value) -> Vec<Message> {
    let mut list: Vec<Message> = answer["messages"].as_array().into_iter().flatten().filter_map(Message::read).collect();
    list.reverse();
    list.extend(answer["outgoing"].as_array().into_iter().flatten().filter_map(Message::sending));
    list
}

/// Why a text did not go.
pub fn send_problem(reason: Option<&str>, phone: &str) -> String {
    match reason {
        Some("disabled") => tf("messages.problem.disabled", &[phone]),
        Some("permission") => tf("messages.problem.permission", &[phone]),
        Some("group") => tf("messages.problem.group", &[phone]),
        Some("no_sim") => tf("messages.problem.no_sim", &[phone]),
        Some("rate_limited") => t("messages.problem.rate_limited").into(),
        Some("radio_off" | "no_service") => tf("messages.problem.no_signal", &[phone]),
        Some("invalid") => tf("messages.problem.invalid", &[phone]),
        Some("not_found") => tf("messages.problem.not_found", &[phone]),
        _ => tf("messages.problem.failed", &[phone]),
    }
}

/// What Mark as read or Block on phone did, when there is something to say.
pub fn notice_text(d: &Value, phone: &str) -> Option<String> {
    match d["kind"].as_str() {
        Some("mark_read") => {
            if d["noAnswer"].as_bool() == Some(true) {
                return Some(tf("messages.read.no_answer", &[phone]));
            }
            if d["disabled"].as_bool() == Some(true) {
                return Some(tf("messages.problem.disabled", &[phone]));
            }
            let left = d["total"].as_i64().unwrap_or(0) - d["marked"].as_i64().unwrap_or(0);
            (left > 0).then(|| tf("messages.read.left", &[phone]))
        }
        Some("blocked") => Some(match d["result"].as_str() {
            Some("opened") => tf("messages.block.opened", &[phone]),
            Some("notified") => tf("messages.block.notified", &[phone]),
            Some("unavailable") => tf("messages.block.unavailable", &[phone]),
            _ => tf("messages.no_answer", &[phone]),
        }),
        _ => None,
    }
}

/// What the page knows about the phone it shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facts {
    /// Text messages is on here for it.
    pub here: bool,
    pub connected: bool,
    /// Its own switch, once it has said.
    pub there: Option<bool>,
    /// It may read its texts, once it has said.
    pub may_read: Option<bool>,
    /// This computer has conversations of it.
    pub kept: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    OffHere,
    OffThere,
    NotConnected,
    Waiting,
    NeedsPermission,
    Conversations,
}

pub fn view(f: Facts) -> View {
    if !f.here {
        return View::OffHere;
    }
    if !f.connected {
        return if f.kept { View::Conversations } else { View::NotConnected };
    }
    match (f.there, f.may_read) {
        (Some(false), _) => View::OffThere,
        (_, Some(false)) => View::NeedsPermission,
        (Some(true), Some(true)) => View::Conversations,
        _ if f.kept => View::Conversations,
        _ => View::Waiting,
    }
}

/// Where a new message goes: the contact picked, or the number typed.
pub fn recipient(typed: &str, picked: Option<&str>) -> Option<String> {
    normalized_address(picked.unwrap_or(typed).trim())
}

/// Whether what is typed is a name to look up on the phone.
pub fn is_name(typed: &str) -> bool {
    typed.trim().chars().count() >= 2 && !typed.chars().any(|c| c.is_ascii_digit())
}

/// How far a text is over the limit (0: it fits).
pub fn over(body: &str) -> usize {
    utf16_len(body).saturating_sub(LIMIT)
}

/// The web links in a message: where each stands and what it opens.
pub fn links(body: &str) -> Vec<(Range<usize>, String)> {
    let mut found = Vec::new();
    let mut at = 0;
    for word in body.split(char::is_whitespace) {
        let start = at;
        // Every separator is one character; its length is read from the text.
        at += word.len();
        at += body[at..].chars().next().map(char::len_utf8).unwrap_or(0);
        let lower = word.to_ascii_lowercase();
        let Some(from) = lower.find("https://").or_else(|| lower.find("http://")).or_else(|| {
            let lead = word.len() - word.trim_start_matches(['(', '[', '<', '"', '\'', '«', '“']).len();
            lower[lead..].starts_with("www.").then_some(lead)
        }) else {
            continue;
        };
        let mut link = &word[from..];
        loop {
            let shorter = link.trim_end_matches(['.', ',', ';', ':', '!', '?', '"', '\'', '>', ']', '»', '”', '…']);
            // A closing bracket belongs to the link only when it opened there.
            let shorter = if shorter.ends_with(')') && shorter.matches(')').count() > shorter.matches('(').count() { &shorter[..shorter.len() - 1] } else { shorter };
            if shorter.len() == link.len() {
                break;
            }
            link = shorter;
        }
        let url = if lower[from..].starts_with("www.") { format!("https://{link}") } else { link.to_string() };
        if let Some(url) = bridgey_core::quick::validated_web_link(&url) {
            found.push((start + from..start + from + link.len(), url));
        }
    }
    found
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A message as Pango markup, its links clickable.
pub fn markup(body: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (range, url) in links(body) {
        out.push_str(&escape(&body[at..range.start]));
        out.push_str(&format!("<a href=\"{}\">{}</a>", escape(&url), escape(&body[range.clone()])));
        at = range.end;
    }
    out.push_str(&escape(&body[at..]));
    out
}

/// What was typed and not sent, per phone and conversation (0: a new message). In memory only.
#[derive(Default)]
pub struct Drafts(HashMap<(String, i64), String>);

impl Drafts {
    pub fn get(&self, device: &str, thread: i64) -> &str {
        self.0.get(&(device.to_string(), thread)).map(String::as_str).unwrap_or("")
    }

    pub fn set(&mut self, device: &str, thread: i64, text: &str) {
        let key = (device.to_string(), thread);
        if text.trim().is_empty() {
            self.0.remove(&key);
        } else {
            self.0.insert(key, text.to_string());
        }
    }

    /// The phone was forgotten, or its messages were.
    pub fn forget(&mut self, device: &str) {
        self.0.retain(|(d, _), _| d != device);
    }
}

/// Scrolling asks for older ones once per page: if the phone's answer brings nothing older (or none comes), scrolling
/// does not ask again, and the button does.
#[derive(Default)]
pub struct Pager(Option<String>);

impl Pager {
    pub fn ask(&mut self, oldest: &str, more: bool, loading: bool) -> bool {
        if !more || loading || oldest.is_empty() || self.0.as_deref() == Some(oldest) {
            return false;
        }
        self.0 = Some(oldest.to_string());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_conversation_reads_oldest_first_with_sends_at_the_end() {
        let answer = json!({
            "messages": [
                {"id": "s3", "direction": "out", "status": "delivered", "date": 3, "address": "+447700900123", "body": "Three"},
                {"id": "m2", "direction": "in", "status": "received", "date": 2, "address": "+447700900123", "body": "", "parts": [{"partId": "p1"}, {"partId": "p2"}]},
            ],
            "outgoing": [
                {"requestId": "a", "body": "Four", "state": "sending", "date": 4},
                {"requestId": "b", "body": "Five", "state": "failed", "reason": "no_service", "date": 5},
                {"requestId": "c", "body": "Six", "state": "failed", "reason": "failed", "unconfirmed": true, "date": 6},
            ],
        });
        let list = read_messages(&answer);
        assert_eq!(list.iter().map(|m| m.key.as_str()).collect::<Vec<_>>(), ["m2", "s3", "out:a", "out:b", "out:c"]);
        assert_eq!(list[0].pictures, ["p1", "p2"]);
        assert_eq!(list.iter().map(|m| m.can_retry()).collect::<Vec<_>>(), [false, false, false, true, true]);
        assert_eq!(list[4].delivery, Delivery::Unconfirmed, "it may have been sent, so it is not called a failure");
    }

    #[test]
    fn the_page_says_what_is_missing() {
        let ready = Facts { here: true, connected: true, there: Some(true), may_read: Some(true), kept: true };
        assert_eq!(view(ready), View::Conversations);
        assert_eq!(view(Facts { here: false, ..ready }), View::OffHere);
        assert_eq!(view(Facts { there: Some(false), ..ready }), View::OffThere);
        assert_eq!(view(Facts { may_read: Some(false), ..ready }), View::NeedsPermission);
        assert_eq!(view(Facts { connected: false, there: None, may_read: None, ..ready }), View::Conversations, "kept conversations can be read away from the phone");
        assert_eq!(view(Facts { connected: false, there: None, may_read: None, kept: false, ..ready }), View::NotConnected);
        assert_eq!(view(Facts { there: None, may_read: None, kept: false, ..ready }), View::Waiting, "a phone that has not said yet is not called off");
    }

    #[test]
    fn links_open_what_they_show_and_text_stays_text() {
        let url = |s: &str| links(s).into_iter().map(|(r, u)| (s[r].to_string(), u)).collect::<Vec<_>>();
        assert_eq!(url("See https://example.com/a?b=1&c=2, ok"), [("https://example.com/a?b=1&c=2".to_string(), "https://example.com/a?b=1&c=2".to_string())]);
        assert_eq!(url("(www.example.com)."), [("www.example.com".to_string(), "https://www.example.com".to_string())]);
        assert_eq!(url("https://example.com/x_(y)")[0].0, "https://example.com/x_(y)");
        assert_eq!(url("Привет\u{a0}http://example.com…")[0].0, "http://example.com");
        assert!(url("https://user@example.com javascript:alert(1) http:// 12.30").is_empty());
        assert_eq!(markup("a <b> & https://example.com/?a=1&b=2"), "a &lt;b&gt; &amp; <a href=\"https://example.com/?a=1&amp;b=2\">https://example.com/?a=1&amp;b=2</a>");
        assert_eq!(clean("a\0b\u{1}\nc"), "ab\nc");
    }

    #[test]
    fn drafts_stay_with_their_conversation_and_phone() {
        let mut d = Drafts::default();
        d.set("a", 1, "one");
        d.set("a", 2, "two");
        d.set("b", 1, "other phone");
        d.set("a", 2, "  ");
        assert_eq!((d.get("a", 1), d.get("a", 2), d.get("b", 1)), ("one", "", "other phone"));
        d.forget("a");
        assert_eq!((d.get("a", 1), d.get("b", 1)), ("", "other phone"));
    }

    #[test]
    fn scrolling_asks_once_for_each_page() {
        let mut p = Pager::default();
        assert!(!p.ask("s9", false, false));
        assert!(!p.ask("s9", true, true));
        assert!(p.ask("s9", true, false));
        assert!(!p.ask("s9", true, false), "nothing older came: the core keeps 200, so asking again would never end");
        assert!(p.ask("s4", true, false));
    }

    #[test]
    fn a_new_message_goes_to_a_number() {
        assert_eq!(recipient("+44 7700 900-123", None).as_deref(), Some("+447700900123"));
        assert_eq!(recipient("Asha", Some("07700 900123")).as_deref(), Some("07700900123"));
        assert_eq!(recipient("Asha", None), None);
        assert!(is_name("Asha") && !is_name("A") && !is_name("0770"));
        assert_eq!((over(&"a".repeat(2_000)), over(&"😀".repeat(1_001))), (0, 2));
    }
}
