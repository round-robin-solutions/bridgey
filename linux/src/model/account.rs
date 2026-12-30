//! What the Account page shows: turning it on, one step at a time (`Step`), a question from another device (`Ask`), or
//! the list of the person's own devices. The session client holds the list and makes and checks every signature; this
//! only turns its answers into words. The flows are in `account.rs`, the widgets in `ui/account.rs`.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use serde_json::Value;

use crate::accounts::{LockedBox, Options};
use crate::i18n::{t, tf};
use crate::platform::tailscale::Tailscale;
use crate::settings::AppSettings;
use crate::state::Device;
use crate::ui::pair::format_code;

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// A device on the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub entry: String,
    pub added_at: i64,
    pub this: bool,
}

/// The session client's `status` and the members of `trust`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// off, joining, waiting, on, device, removed or reset. Empty before the first answer.
    pub state: String,
    /// `account`, `tailscale` or both.
    via: Vec<String>,
    /// none, unsaved or set.
    recovery: String,
    key_missing: bool,
    unconfirmed: bool,
    pub write: bool,
    /// Who made a new recovery key (a device ID or an entry), and when the old one stops (Unix ms).
    notice: Option<(String, i64)>,
    pub members: Vec<Member>,
}

impl Status {
    pub fn read(answer: &Value) -> Option<Status> {
        if answer["ok"] != true {
            return None;
        }
        let s = &answer["status"];
        let mut members: Vec<Member> = answer["trust"]["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["deviceId"].is_string())
            .map(|m| Member {
                id: text(m, "deviceId"),
                name: text(m, "name"),
                platform: text(m, "platform"),
                entry: text(m, "entry"),
                added_at: m["addedAt"].as_i64().unwrap_or(0),
                this: m["self"] == true,
            })
            .collect();
        members.sort_by(|a, b| b.this.cmp(&a.this).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let notice = s["recoveryNotice"].as_object().map(|n| {
            let by = &n.get("by").cloned().unwrap_or_default();
            let by = by.as_str().map(str::to_string).unwrap_or_else(|| if by["deviceId"].is_string() { text(by, "deviceId") } else { text(by, "entry") });
            (by, n.get("endsAt").and_then(Value::as_i64).unwrap_or(0))
        });
        Some(Status {
            state: text(s, "state"),
            via: s["via"].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(str::to_string)).collect(),
            recovery: text(s, "recovery"),
            key_missing: s["keyMissing"] == true,
            unconfirmed: s["unconfirmed"] == true,
            write: s["write"] == true,
            notice,
            members,
        })
    }

    pub fn on(&self) -> bool {
        self.state == "on"
    }

    /// With an account, not Tailscale alone. Whether this computer is signed in is another matter.
    pub fn by_account(&self) -> bool {
        self.via.iter().any(|w| w == "account")
    }

    pub fn by_tailscale(&self) -> bool {
        self.via.iter().any(|w| w == "tailscale")
    }

    pub fn has_key(&self) -> bool {
        matches!(self.recovery.as_str(), "unsaved" | "set")
    }

    pub fn key_unsaved(&self) -> bool {
        self.recovery == "unsaved"
    }
}

/// How this computer is getting onto a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Account,
    Tailscale,
}

/// This computer is on its way to a list.
#[derive(Clone, Debug)]
pub struct Joining {
    /// Tells one attempt from the next, for the timers.
    pub id: u64,
    pub via: Via,
    pub pairing: Option<u64>,
    /// The invite in the request, still good while another way is tried.
    pub invite: Option<u64>,
    pub approval: Option<String>,
    /// The device whose code is on the screen, and from then on the one the session client listens to.
    pub with: Option<String>,
}

/// A device being added here: from the yes, or the code, until the session client has signed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adding {
    pub pairing: u64,
    pub device_id: String,
    pub name: String,
    pub only_here: bool,
}

/// A device of the person's that Tailscale shows and this computer has not paired with.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    pub platform: String,
    pub host: String,
    pub port: u16,
}

impl Place {
    pub fn read(d: &Value) -> Option<Place> {
        let host = text(d, "host");
        let port = d["port"].as_u64().and_then(|p| u16::try_from(p).ok())?;
        (!host.is_empty() && d["paired"] != true).then(|| Place { name: Some(text(d, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| host.clone()), platform: text(d, "platform"), host, port })
    }
}

/// What a button does after something went wrong.
#[derive(Clone, Debug, PartialEq)]
pub enum Then {
    /// Back to where it happened.
    Back(Option<Box<Step>>),
    Close,
    SignIn,
    /// The account answers, but its devices are still to be found.
    FindDevices,
    Join(Via),
    UseKey,
    TurnOnConnect(Box<Then>),
    Meet { id: String, link: String },
    SignOut,
    Approve(Adding),
}

/// One step of what the person is doing.
#[derive(Clone, Debug)]
pub enum Step {
    /// Continue with Google; setting the flag cancels it.
    Browser(Arc<AtomicBool>),
    EmailCode,
    ResetSent,
    Looking,
    NothingThere,
    /// Tailscale: is this the first device, or one more?
    FirstOrNext,
    Tailscale(Tailscale),
    Stored,
    /// The recovery key, shown once: it lives only here and is gone when the step is.
    Key { key: String, offer: bool },
    NewKey,
    Waiting { note: String },
    TheirCode { name: String, code: String },
    WaitingFor { name: String, joining: bool },
    /// A phone said yes on the Tailscale way; a listed computer still has to see this one on its own Tailscale.
    WaitForCheck,
    UseKey,
    Preview { key: String, found: LockedBox, names: Vec<String>, changed: i64, clean: bool },
    Connecting,
    /// Pairing with a device that Tailscale shows.
    Meeting { name: String },
    MyCode { code: String },
    /// Approved before its request to join arrived.
    Queued(Adding),
    Added { name: String, waits: bool, unchecked: bool },
    /// News that needs no answer.
    Told(String),
    Offer(Vec<(String, String)>),
    Asked { name: String },
    Delete { browser: bool },
    Problem { text: String, button: String, then: Then },
}

impl PartialEq for Step {
    fn eq(&self, other: &Self) -> bool {
        format!("{self:?}") == format!("{other:?}")
    }
}

/// A question from another device. It waits until the person's own step is done.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// A request at the service: which kind of device, and its invite.
    Request { id: String, link: String, platform: String },
    /// A paired device wants to join, and no code is on the screen any more.
    Question(Adding),
    /// A code that came while the person was on another step.
    Code { adding: Adding, code: String },
    /// A paired device offers its list to this computer.
    Invited { from: String, name: String },
}

impl Ask {
    pub fn id(&self) -> &str {
        match self {
            Ask::Request { id, .. } => id,
            Ask::Question(a) => &a.device_id,
            Ask::Code { .. } => "code",
            Ask::Invited { from, .. } => from,
        }
    }

    pub fn title(&self) -> String {
        match self {
            Ask::Request { platform, .. } => t(match platform.as_str() {
                "android" => "account.add.android",
                "ios" => "account.add.ios",
                "macos" => "account.add.macos",
                "windows" => "account.add.windows",
                "linux" => "account.add.linux",
                _ => "account.add.other",
            })
            .to_string(),
            Ask::Question(a) | Ask::Code { adding: a, .. } => tf("account.add.name", &[&a.name]),
            Ask::Invited { name, .. } => tf("account.invited", &[name]),
        }
    }
}

/// The page's state. What is typed is here too, so a page drawn again keeps it.
#[derive(Default)]
pub struct Account {
    pub status: Status,
    /// The services are named in this edition.
    pub services: bool,
    pub signed_in: bool,
    pub signed_email: String,
    pub options: Options,
    pub step: Option<Step>,
    pub asks: VecDeque<Ask>,
    pub email: String,
    pub password: String,
    /// The one field of a step.
    pub value: String,
    pub only_here: bool,
    /// Devices turned off in Offer.
    pub skip: HashSet<String>,
    pub error: String,
    pub working: bool,
    pub signing_in: bool,
    pub restoring: bool,
    pub box_gone: bool,
    pub went_back: bool,
    pub conflict: bool,
    /// Why the list can't be brought up to date, when waiting will not help.
    pub trouble: String,
    pub write_due: bool,
    pub syncing: bool,
    pub joining: Option<Joining>,
    pub adding: Option<Adding>,
    /// The person's own devices on Tailscale that are not paired with this computer.
    pub places: Vec<Place>,
    /// Paired devices that the list knows by another key.
    pub differs: Vec<String>,
    pub next_id: u64,
}

/// A step or a question, ready to draw. Every one has the same shape, so none is without its Cancel, its error or its
/// waiting state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub title: String,
    pub text: String,
    /// The six digits as "482 913".
    pub code: String,
    pub busy: bool,
    pub lines: Vec<String>,
    pub key: Vec<String>,
    /// For a terminal.
    pub command: &'static str,
    pub field: &'static str,
    pub secret: bool,
    pub choices: Vec<(String, String)>,
    pub scope: bool,
    /// Devices on this network to ask directly.
    pub nearby: bool,
    pub primary: String,
    pub secondary: &'static str,
    pub link: &'static str,
    pub danger: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub platform: String,
    pub remove: bool,
    /// "Add" or "Trust on all my devices".
    pub add: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    Remove,
    NewKey,
    SignIn,
    RemakeBox,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    Key(i64),
    WentBack,
    Conflict,
    Differs,
}

/// Something about the account that needs the person, with at most one action.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    pub fix: Option<(String, Fix)>,
    pub close: Option<Close>,
    /// Said on Home too: it can cost the person their devices.
    pub home: bool,
}

pub fn date(ms: i64) -> String {
    gtk::glib::DateTime::from_unix_local(ms / 1000).and_then(|d| d.format("%e %B %Y")).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// A recovery key's last four characters as typed: any case, O for 0, I and L for 1.
pub fn last_four(typed: &str) -> String {
    let plain: Vec<char> = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    plain[plain.len().saturating_sub(4)..].iter().collect()
}

/// One sentence for a refusal by the session client or one of the services.
pub fn problem(code: &str) -> &'static str {
    t(match code {
        "offline" => "account.error.offline",
        "signed_out" => "account.error.signed_out",
        "invalid_grant" | "INVALID_EMAIL_OR_PASSWORD" => "account.error.password",
        "INVALID_CODE" | "INVALID_SETUP_TOKEN" => "account.error.code",
        "ACCOUNT_MISMATCH" | "INVALID_PASSWORD" => "account.error.password_only",
        "ACCOUNT_DISABLED" => "account.error.disabled",
        "SIGN_UP_DISABLED" => "account.error.closed",
        "SIGN_UP_DAILY_LIMIT" => "account.error.daily",
        "slow_down" => "account.error.slow_down",
        "browser" => "account.error.browser",
        "browser_cancelled" => "account.error.browser_cancelled",
        "approval_waiting" => "account.error.approval_waiting",
        "approvals_blocked" => "account.error.blocked",
        "no_box" => "account.nothing_there",
        "length" => "account.error.length",
        "characters" => "account.error.characters",
        "check" => "account.error.check",
        "wrong_key" | "cannot_open" => "account.error.wrong_key",
        "not_connected" => "account.error.not_connected",
        "full" => "account.error.full",
        "too_many" => "account.error.too_many",
        "remove_first" => "account.error.remove_first",
        "restricted" => "account.error.restricted",
        "newer" => "account.error.newer",
        "expired" | "not_found" | "already_answered" => "account.error.expired",
        "other_list" => "account.error.other_list",
        "state" => "account.error.state",
        "storage" => "account.error.storage",
        "unavailable" => "account.error.unavailable",
        "no_lock" => "account.error.no_lock",
        "connect_off" => "account.error.connect_off",
        "declined" => "account.declined",
        "save" => "account.error.save",
        _ => "account.error.other",
    })
}

/// Not offered: a server, a guest, or a device by a link that has not been given the usual features. The session client
/// refuses them itself.
pub fn restricted(d: &Device) -> bool {
    d.guest.is_some() || d.usual_off || d.platform.as_deref() == Some("cli")
}

impl Account {
    /// The card on the page: the person's own step first, then questions from other devices.
    pub fn card(&self) -> Option<Card> {
        match (&self.step, self.asks.front()) {
            (Some(step), _) => Some(self.step_card(step)),
            (None, Some(ask)) => Some(ask_card(ask)),
            _ => None,
        }
    }

    fn step_card(&self, step: &Step) -> Card {
        let cancel = t("common.cancel");
        let done = t("common.done").to_string();
        let with_account = self.joining.as_ref().is_some_and(|j| j.via == Via::Account);
        let use_key = if with_account { t("account.use_key") } else { "" };
        let wait = |title: String| Card { title, busy: true, secondary: cancel, ..Default::default() };
        match step {
            Step::Browser(_) => wait(t("account.browser").into()),
            Step::Looking => Card { title: t("account.looking").into(), busy: true, ..Default::default() },
            Step::Connecting => wait(t("account.connecting").into()),
            Step::WaitForCheck => wait(t("account.check_this").into()),
            Step::Meeting { name } => wait(tf("account.open_on", &[name])),
            Step::Queued(a) => wait(tf("account.waiting_for", &[&a.name])),
            Step::Told(news) => Card { title: news.clone(), primary: done, ..Default::default() },
            Step::WaitingFor { name, .. } => wait(tf("account.waiting_for", &[name])),
            Step::EmailCode => Card {
                title: tf("account.email_code", &[self.email.trim()]),
                field: t("account.six_digits"),
                primary: t("account.continue").into(),
                secondary: cancel,
                link: t("account.send_again"),
                ..Default::default()
            },
            Step::ResetSent => Card { title: tf("account.reset_sent", &[self.email.trim()]), primary: done, ..Default::default() },
            Step::NothingThere => Card { title: t("account.nothing_there").into(), primary: t("account.start_here").into(), secondary: cancel, ..Default::default() },
            Step::FirstOrNext => Card {
                title: t("account.first_or_next").into(),
                primary: t("account.next").into(),
                secondary: t("account.first"),
                link: cancel,
                ..Default::default()
            },
            Step::Tailscale(state) => Card {
                title: t(match state {
                    Tailscale::Missing => "account.tailscale.missing",
                    Tailscale::SignedOut => "account.tailscale.signed_out",
                    Tailscale::NotApproved => "account.tailscale.not_approved",
                    Tailscale::NoRights => "account.tailscale.no_rights",
                    _ => "account.tailscale.stopped",
                })
                .into(),
                command: state.command(),
                primary: t(if *state == Tailscale::Missing { "account.tailscale.get" } else { "pair.try_again" }).into(),
                secondary: cancel,
                ..Default::default()
            },
            Step::Stored => Card {
                title: t("account.stored").into(),
                lines: if self.services {
                    vec![t("account.stored.sign_in").into(), t("account.stored.box").into(), t("account.stored.tailscale").into()]
                } else {
                    vec![t("account.stored.only_tailscale").into()]
                },
                primary: done,
                ..Default::default()
            },
            Step::Key { key, .. } => Card {
                title: t("account.key").into(),
                text: t("account.key.detail").into(),
                key: key.split('-').map(str::to_string).collect(),
                field: t("account.key.last_four"),
                primary: done,
                ..Default::default()
            },
            Step::NewKey => Card {
                title: t("account.new_key").into(),
                text: t("account.new_key.detail").into(),
                field: t("account.new_key.old"),
                primary: t("account.continue").into(),
                secondary: cancel,
                ..Default::default()
            },
            Step::Waiting { note } => Card {
                title: t("account.open_another").into(),
                text: note.clone(),
                busy: note.is_empty(),
                nearby: true,
                secondary: cancel,
                link: use_key,
                ..Default::default()
            },
            Step::TheirCode { name, code } => Card {
                title: tf("account.their_code", &[name]),
                code: format_code(code),
                primary: t("pair.match").into(),
                secondary: cancel,
                link: use_key,
                ..Default::default()
            },
            Step::UseKey => Card {
                title: t("account.use_your_key").into(),
                field: t("account.recovery_key"),
                primary: t("account.continue").into(),
                secondary: cancel,
                ..Default::default()
            },
            Step::Preview { names, changed, clean, .. } => Card {
                title: t(if *clean { "account.older_only" } else { "account.restore_these" }).into(),
                text: if *clean {
                    t("account.new_list.detail").into()
                } else if *changed > 0 {
                    tf("account.last_changed", &[&date(*changed)])
                } else {
                    String::new()
                },
                lines: names.clone(),
                primary: t(if *clean { "account.new_list" } else { "account.restore" }).into(),
                secondary: cancel,
                link: if *clean { "" } else { t("account.new_list_instead") },
                ..Default::default()
            },
            Step::MyCode { code } => code_card(self.adding.as_ref().map(|a| a.name.as_str()).unwrap_or_default(), code),
            Step::Added { name, waits, unchecked } => Card {
                title: tf(if *waits { "account.check_other" } else { "account.added" }, &[name]),
                text: match (waits, unchecked) {
                    (false, _) => t("account.added.detail").into(),
                    (true, true) => t("account.check_failed").into(),
                    (true, false) => String::new(),
                },
                primary: done,
                ..Default::default()
            },
            Step::Offer(devices) => Card {
                title: t("account.offer").into(),
                choices: devices.clone(),
                primary: t("account.add").into(),
                secondary: t("common.not_now"),
                ..Default::default()
            },
            Step::Asked { name } => Card {
                title: if name.is_empty() { t("account.asked.all").into() } else { tf("account.asked", &[name]) },
                primary: done,
                ..Default::default()
            },
            Step::Delete { browser } => Card {
                title: t("account.delete.title").into(),
                text: t("account.delete.detail").into(),
                field: if *browser { "" } else { t("account.password") },
                secret: true,
                primary: t(if *browser { "account.delete.browser" } else { "account.delete" }).into(),
                secondary: cancel,
                danger: true,
                ..Default::default()
            },
            Step::Problem { text, button, .. } => Card { title: text.clone(), primary: button.clone(), secondary: cancel, ..Default::default() },
        }
    }

    pub fn turn_on_title(&self) -> &'static str {
        t(match self.status.state.as_str() {
            _ if self.signing_in => "account.sign_in",
            "removed" => "account.removed",
            "reset" => "account.reset",
            _ if self.restoring => "account.restore_this",
            _ => "account.turn_on",
        })
    }

    /// The page with the list, rather than the one that turns it on.
    pub fn manages(&self) -> bool {
        !self.signing_in && matches!(self.status.state.as_str(), "on" | "device")
    }

    pub fn may_create(&self) -> bool {
        self.services && self.options.sign_up && !self.signing_in && !self.restoring && !self.signed_in
    }

    pub fn manage_title(&self) -> String {
        if self.signed_in && !self.signed_email.is_empty() {
            return self.signed_email.clone();
        }
        t(match self.status.state.as_str() {
            "device" => "account.one_device",
            _ if self.status.by_account() => "account.your_devices",
            _ => "account.your_devices.tailscale",
        })
        .into()
    }

    /// The list, then the paired devices that are not on it.
    pub fn rows(&self, paired: &[Device], settings: &AppSettings) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .status
            .members
            .iter()
            .map(|m| {
                let here = paired.iter().find(|d| d.id == m.id);
                Row {
                    id: m.id.clone(),
                    name: here.map(|d| d.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| m.name.clone()),
                    detail: match here {
                        _ if m.this => t("settings.this_computer").into(),
                        Some(d) if d.connected => t("device.connected").into(),
                        _ if m.added_at > 0 => tf("account.added_on", &[&date(m.added_at)]),
                        _ => String::new(),
                    },
                    platform: m.platform.clone(),
                    remove: !m.this,
                    add: None,
                }
            })
            .collect();
        if self.status.on() {
            rows.extend(self.may_add(paired).map(|d| Row {
                id: d.id.clone(),
                name: d.name.clone(),
                detail: t("account.only_here").into(),
                platform: d.platform.clone().unwrap_or_default(),
                remove: false,
                add: Some(t(if settings.account_only_here.contains(&d.id) { "account.trust_everywhere" } else { "account.add" })),
            }));
            rows.extend(self.places.iter().map(|p| Row {
                id: p.host.clone(),
                name: p.name.clone(),
                detail: t("account.on_tailscale").into(),
                platform: p.platform.clone(),
                remove: false,
                add: Some(t("account.add")),
            }));
        }
        rows
    }

    pub fn may_add<'a>(&'a self, paired: &'a [Device]) -> impl Iterator<Item = &'a Device> {
        paired.iter().filter(|d| !restricted(d) && matches!(d.platform.as_deref(), Some("android" | "ios" | "macos" | "windows" | "linux")) && !self.status.members.iter().any(|m| m.id == d.id))
    }

    pub fn notices(&self, settings: &AppSettings) -> Vec<Notice> {
        let mut out = Vec::new();
        if !self.status.on() {
            return out;
        }
        let plain = |text: String| Notice { text, fix: None, close: None, home: false };
        if let Some(n) = self.key_notice(settings) {
            out.push(n);
        }
        if self.status.key_unsaved() {
            out.push(Notice { fix: Some((t("account.make_new_key").into(), Fix::NewKey)), home: true, ..plain(t("account.key_unsaved").into()) });
        }
        if self.services && !self.signed_in && settings.account_sign_in_ended {
            out.push(Notice { fix: Some((t("account.sign_in").into(), Fix::SignIn)), ..plain(t("account.signed_out").into()) });
        }
        if let Some(name) = self.differs.first() {
            out.push(Notice { close: Some(Close::Differs), ..plain(tf("account.differs", &[name])) });
        }
        if !self.trouble.is_empty() {
            out.push(plain(self.trouble.clone()));
        }
        if self.status.key_missing {
            out.push(plain(t("account.key_missing").into()));
        }
        if self.status.unconfirmed {
            out.push(plain(t("account.unconfirmed").into()));
        }
        if self.box_gone {
            out.push(Notice { fix: Some((t("account.box_gone.fix").into(), Fix::RemakeBox)), ..plain(t("account.box_gone").into()) });
        }
        if self.went_back {
            out.push(Notice { close: Some(Close::WentBack), ..plain(t("account.went_back").into()) });
        }
        if self.conflict {
            out.push(Notice { close: Some(Close::Conflict), ..plain(t("account.conflict").into()) });
        }
        out
    }

    /// The device that made the new recovery key, when it is another one.
    pub fn key_maker(&self) -> Option<&Member> {
        let (by, _) = self.status.notice.as_ref()?;
        self.status.members.iter().find(|m| !m.this && (&m.id == by || &m.entry == by))
    }

    /// A recovery key made on another device: who, when the old one stops, and Remove for that device.
    pub fn key_notice(&self, settings: &AppSettings) -> Option<Notice> {
        let ends = self.status.notice.as_ref()?.1;
        if settings.account_key_notice_seen == ends {
            return None;
        }
        let maker = self.key_maker();
        Some(Notice {
            text: match maker {
                Some(m) => tf("account.key_changed", &[&m.name, &date(ends)]),
                None => tf("account.key_stops", &[&date(ends)]),
            },
            fix: maker.map(|m| (tf("account.remove_name", &[&m.name]), Fix::Remove)),
            close: Some(Close::Key(ends)),
            home: true,
        })
    }

    /// One line on Home while something about the account waits for the person.
    pub fn home(&self, settings: &AppSettings) -> Option<String> {
        if let Some(ask) = self.asks.front() {
            return Some(ask.title());
        }
        self.notices(settings).into_iter().find(|n| n.home && self.step.is_none()).map(|n| n.text)
    }
}

fn code_card(name: &str, code: &str) -> Card {
    Card {
        title: tf("account.add.name", &[name]),
        code: format_code(code),
        scope: true,
        primary: t("pair.match").into(),
        secondary: t("account.not_me"),
        ..Default::default()
    }
}

fn ask_card(ask: &Ask) -> Card {
    match ask {
        Ask::Request { .. } => Card { title: ask.title(), primary: t("account.continue").into(), secondary: t("account.not_me"), ..Default::default() },
        Ask::Question(_) => Card { title: ask.title(), scope: true, primary: t("account.add").into(), secondary: t("account.not_me"), ..Default::default() },
        Ask::Invited { .. } => Card { title: ask.title(), primary: t("account.add").into(), secondary: t("account.not_me"), ..Default::default() },
        Ask::Code { adding, code } => code_card(&adding.name, code),
    }
}

/// One page with the recovery key, as a PDF made here: nothing else sees the key.
pub fn key_pdf(key: &str) -> Vec<u8> {
    let groups: Vec<&str> = key.split('-').collect();
    let (first, rest) = groups.split_at(groups.len().min(4));
    // Letters and digits only, so nothing needs escaping inside the brackets.
    let page = format!("BT /F1 22 Tf 72 740 Td (Bridgey recovery key) Tj ET\nBT /F2 24 Tf 72 680 Td ({}) Tj 0 -40 Td ({}) Tj ET", first.join("   "), rest.join("   "));
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R /F2 6 0 R >> >> /Contents 4 0 R >>".to_string(),
        format!("<< /Length {} >>\nstream\n{page}\nendstream", page.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier-Bold >>".to_string(),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let table = pdf.len();
    pdf += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        pdf += &format!("{offset:010} 00000 n \n");
    }
    pdf += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", objects.len() + 1);
    pdf.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn phone(id: &str) -> Device {
        Device { id: id.into(), name: "Pixel 9".into(), platform: Some("android".into()), connected: true, ..Default::default() }
    }

    fn on(notice: Value) -> Account {
        let status = Status::read(&json!({
            "ok": true,
            "status": {"state": "on", "via": ["account"], "recovery": "set", "recoveryNotice": notice},
            "trust": {"members": [
                {"deviceId": "b", "name": "Work Mac", "platform": "macos", "entry": "e2"},
                {"deviceId": "a", "name": "Laptop", "platform": "linux", "entry": "e1", "self": true}
            ]}
        }));
        Account { status: status.unwrap(), ..Default::default() }
    }

    #[test]
    fn without_services_only_tailscale_is_left() {
        let a = Account::default();
        assert!(!a.may_create() && !a.manages());
        assert_eq!(Account { step: Some(Step::Stored), ..Default::default() }.card().unwrap().lines.len(), 1);
    }

    #[test]
    fn servers_guests_and_restricted_devices_are_never_offered() {
        let a = on(Value::Null);
        let server = Device { platform: Some("cli".into()), ..phone("s") };
        let guest = Device { guest: Some(Default::default()), ..phone("g") };
        let by_link = Device { usual_off: true, ..phone("l") };
        let unknown = Device { platform: None, ..phone("u") };
        let paired = [phone("p"), server, guest, by_link, unknown, phone("b")];
        assert_eq!(a.may_add(&paired).map(|d| d.id.as_str()).collect::<Vec<_>>(), ["p"]);
        let rows = a.rows(&paired, &AppSettings::default());
        assert_eq!(rows.iter().map(|r| (r.id.as_str(), r.remove, r.add.is_some())).collect::<Vec<_>>(), [("a", false, false), ("b", true, false), ("p", false, true)]);
    }

    #[test]
    fn a_replaced_recovery_key_names_its_maker_until_it_is_closed() {
        let a = on(json!({"by": "b", "endsAt": 1_800_000_000_000i64}));
        let mut settings = AppSettings::default();
        let n = &a.notices(&settings)[0];
        assert!(n.text.contains("Work Mac") && n.fix.as_ref().is_some_and(|f| f.1 == Fix::Remove) && n.home);
        // Made here: nothing to remove.
        assert!(on(json!({"by": "a", "endsAt": 1})).key_notice(&settings).unwrap().fix.is_none());
        settings.account_key_notice_seen = 1_800_000_000_000;
        assert!(a.key_notice(&settings).is_none());
    }

    /// A question from elsewhere never takes the place of a key that is shown only once.
    #[test]
    fn a_question_waits_for_the_persons_own_step() {
        let mut a = on(Value::Null);
        a.asks.push_back(Ask::Invited { from: "p".into(), name: "Pixel 9".into() });
        a.step = Some(Step::Key { key: "7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6ZGA".into(), offer: true });
        assert_eq!(a.card().unwrap().key.len(), 7);
        a.step = None;
        assert!(a.card().unwrap().title.contains("Pixel 9"));
    }

    #[test]
    fn last_four_reads_like_the_key() {
        assert_eq!(last_four("6z ga"), "6ZGA");
        assert_eq!(last_four("7K2M-Q9XR-o1lI"), "0111");
        assert_eq!(last_four(""), "");
    }

    #[test]
    fn the_pdf_points_at_its_own_objects() {
        let pdf = String::from_utf8(key_pdf("7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6ZGA")).unwrap();
        assert!(pdf.contains("(8PDC   J5FY   6ZGA)"));
        let table: usize = pdf.split("startxref\n").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
        assert!(pdf[table..].starts_with("xref"));
        let first: usize = pdf[table..].lines().nth(3).unwrap()[..10].parse().unwrap();
        assert!(pdf[first..].starts_with("1 0 obj"));
    }
}
