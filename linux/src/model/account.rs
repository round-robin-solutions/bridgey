//! What the Account page shows: turning it on, one step at a time (`Step`), a question from another device (`Ask`), or
//! the list of the person's own devices. The session client holds the list and makes and checks every signature; this
//! only turns its answers into words. The flows are in `account.rs`, the widgets in `ui/account.rs`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Map, Value};

use crate::accounts::{LockedBox, Options, Signed};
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
    /// Who added it, when that device has taken itself off since.
    pub adder_left: Option<String>,
}

/// A device that claims the ID of another one. Shown, and never trusted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Double {
    pub entry: String,
    pub name: String,
    pub platform: String,
    /// Who added it, when that device is on the list.
    pub by: Option<String>,
    pub by_name: Option<String>,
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
    /// One device fills the list, and nothing more goes into the box.
    full: bool,
    pub members: Vec<Member>,
    pub doubles: Vec<Double>,
}

impl Status {
    pub fn read(answer: &Value) -> Option<Status> {
        if answer["ok"] != true {
            return None;
        }
        let s = &answer["status"];
        let trust = &answer["trust"];
        let mut members: Vec<Member> = trust["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["deviceId"].is_string())
            .map(|m| Member {
                id: text(m, "deviceId"),
                name: device_name(m),
                platform: text(m, "platform"),
                entry: text(m, "entry"),
                added_at: m["addedAt"].as_i64().unwrap_or(0),
                this: m["self"] == true,
                adder_left: (m["adderLeft"] == true).then(|| m["addedByName"].as_str().unwrap_or(t("account.a_device")).to_string()),
            })
            .collect();
        members.sort_by(|a, b| b.this.cmp(&a.this).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let doubles = trust["doubles"].as_array().into_iter().flatten().filter(|d| d["entry"].is_string());
        let doubles = doubles.map(|d| {
            let by = d["addedBy"].as_str().filter(|id| members.iter().any(|m| m.id == *id && !m.this)).map(str::to_string);
            let by_name = d["addedByName"].as_str().map(str::to_string);
            Double { entry: text(d, "entry"), name: device_name(d), platform: text(d, "platform"), by, by_name }
        });
        let doubles = doubles.collect();
        Some(Status {
            state: text(s, "state"),
            via: s["via"].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(str::to_string)).collect(),
            recovery: text(s, "recovery"),
            key_missing: s["keyMissing"] == true,
            unconfirmed: s["unconfirmed"] == true,
            write: s["write"] == true,
            full: s["full"] == true,
            doubles,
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
    /// Work that the service wanted a fresh sign-in for.
    Write,
    /// Without a call right after a fresh sign-in, which does the same.
    ReplaceEarlier(Option<Signed>),
    PutBack(Signed),
    SignOutOthers,
    Accept { key: String, found: LockedBox, keep: Option<Vec<String>> },
}

/// A device with a tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub id: String,
    pub name: String,
    /// Who added it and when: what tells two devices of one name apart.
    pub detail: String,
    /// It only claims to be another one: shown, and never ticked.
    pub off: bool,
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
    /// The recovery key. It lives only here, and the session client keeps it until it is saved, so closing Bridgey loses
    /// nothing. `first`: of a new list, so the other devices are offered next; a list started again asks them itself.
    Key { key: String, first: bool },
    NewKey,
    /// Without the present key nobody can tell this computer from a stolen one: it starts a list of its own, and each other
    /// device asks its person. The same when a list that began with Tailscale gets an account.
    StartAgain { account: bool },
    Waiting { note: String },
    TheirCode { name: String, code: String },
    WaitingFor { name: String, joining: bool },
    /// A phone said yes on the Tailscale way; a listed computer still has to see this one on its own Tailscale.
    WaitForCheck,
    UseKey,
    Preview { key: String, found: LockedBox, names: Vec<String>, changed: i64, rows: Vec<(Choice, String)> },
    /// A list started again: who comes along.
    Who { key: String, found: LockedBox, rows: Vec<(Choice, String)> },
    Connecting,
    /// Pairing with a device that Tailscale shows.
    Meeting { name: String },
    MyCode { code: String },
    /// Approved before its request to join arrived.
    Queued(Adding),
    Added { name: String, waits: bool, unchecked: bool },
    /// News that needs no answer.
    Told(String),
    Offer(Vec<Choice>),
    /// The device to remove added others, and nothing is removed yet.
    Brought { which: &'static str, id: String, name: String, devices: Vec<Choice>, yes: Instant },
    SignOutOthers,
    SignInAgain { browser: bool, then: Then },
    /// A careful question that the person opened.
    Open(Ask),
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
    /// A paired device offers its list to this computer. `again`: it started the list anew.
    Invited { from: String, name: String, again: bool },
    /// A device took itself off. What it had added stays, unless the person says otherwise.
    Left { key: String, name: String, id: String, added: String },
    /// Somebody deleted the box, or put another in its place.
    BoxDeleted { on: i64, devices: Vec<String>, revision: String, call: Signed },
}

impl Ask {
    pub fn id(&self) -> &str {
        match self {
            Ask::Request { id, .. } => id,
            Ask::Question(a) => &a.device_id,
            Ask::Code { .. } => "code",
            Ask::Invited { from, .. } => from,
            Ask::Left { key, .. } => key,
            Ask::BoxDeleted { .. } => "box",
        }
    }

    /// Answered only on purpose, as a stolen device can bring it about: it waits among the notices until it is opened, and no
    /// button takes the keyboard by itself.
    pub fn careful(&self) -> bool {
        matches!(self, Ask::Invited { again: true, .. } | Ask::BoxDeleted { .. })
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
            Ask::Invited { name, again, .. } => tf(if *again { "account.again.join" } else { "account.invited" }, &[name]),
            Ask::Left { name, added, .. } => tf("account.left.added", &[name, added]),
            Ask::BoxDeleted { on, .. } => tf("account.box_deleted", &[&date(*on)]),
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
    /// The devices with a tick, on a step that has them.
    pub chosen: HashSet<String>,
    pub error: String,
    pub working: bool,
    pub signing_in: bool,
    pub restoring: bool,
    pub box_gone: bool,
    pub went_back: bool,
    pub conflict: bool,
    /// The account still has the box of the list this computer left behind when it started again. Inside: the call that takes
    /// it away.
    pub earlier: Option<Option<Signed>>,
    /// The service wants a fresh sign-in before it takes a first box.
    pub wants_sign_in: bool,
    /// Who started the list again with the recovery key; said once.
    pub restarted: Option<String>,
    /// The deletion of the box of a list left behind, signed while this computer was still on it. Sent once the new recovery
    /// key is saved, and never written down.
    pub leaves: Option<Signed>,
    /// Looking for a deleted box.
    pub looking: bool,
    /// This computer was set up again: the choices of the person's newest other Linux computer come first.
    pub takes_own: bool,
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
    pub choices: Vec<Choice>,
    pub scope: bool,
    /// Devices on this network to ask directly.
    pub nearby: bool,
    pub primary: String,
    pub secondary: &'static str,
    pub link: &'static str,
    pub danger: bool,
    /// The keyboard goes to neither button.
    pub careful: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub platform: String,
    pub remove: bool,
    /// "Add", "Trust on all my devices", or for a second device with another one's ID to remove who added it.
    pub add: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fix {
    SignIn,
    SignInAgain,
    RemakeBox,
    ReplaceEarlier,
    UseKey,
    /// Opens a careful question.
    Answer(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    Restarted,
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
        "signed_out" | "sign_in_again" => "account.error.signed_out",
        "other_person" => "account.error.other_person",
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
    /// The card on the page: the person's own step, then a key that is still to be saved, then what other devices ask.
    pub fn card(&self) -> Option<Card> {
        match &self.step {
            Some(step) => Some(self.step_card(step)),
            None if self.save_first() => Some(Card { title: t("account.key").into(), text: t("account.key.detail").into(), primary: t("account.key.show").into(), ..Default::default() }),
            None => self.asked().map(ask_card),
        }
    }

    /// Bridgey was closed before the recovery key was saved: that comes before everything else on the page.
    pub fn save_first(&self) -> bool {
        self.status.on() && self.status.key_unsaved()
    }

    /// The oldest question that shows by itself.
    pub fn asked(&self) -> Option<&Ask> {
        self.asks.iter().find(|q| !q.careful())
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
                field: t("account.new_key.old"),
                primary: t("account.continue").into(),
                secondary: cancel,
                link: t("account.new_key.lost"),
                ..Default::default()
            },
            Step::StartAgain { account } => Card {
                title: t(if *account { "account.again.account" } else { "account.again" }).into(),
                text: t("account.again.detail").into(),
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
            Step::Preview { names, changed, .. } => Card {
                title: t("account.restore_these").into(),
                text: if *changed > 0 { tf("account.last_changed", &[&date(*changed)]) } else { String::new() },
                lines: names.clone(),
                primary: t("account.restore").into(),
                secondary: cancel,
                link: t("account.who.some"),
                ..Default::default()
            },
            Step::Who { rows, .. } => Card {
                title: t(if rows.is_empty() { "account.who.none" } else { "account.who" }).into(),
                text: t(if rows.is_empty() { "account.who.key" } else { "account.who.detail" }).into(),
                choices: rows.iter().map(|(row, _)| row.clone()).collect(),
                primary: t("account.who.start").into(),
                secondary: cancel,
                ..Default::default()
            },
            Step::Brought { name, devices, .. } => Card {
                title: tf("account.brought", &[name]),
                choices: devices.clone(),
                primary: t("account.remove").into(),
                secondary: cancel,
                danger: true,
                ..Default::default()
            },
            Step::SignOutOthers => Card {
                title: t("account.others").into(),
                text: t("account.others.detail").into(),
                primary: t("account.sign_out").into(),
                secondary: t("common.not_now"),
                ..Default::default()
            },
            Step::SignInAgain { browser, .. } => Card {
                title: t("account.sign_in_again").into(),
                text: self.signed_email.clone(),
                field: if *browser { "" } else { t("account.password") },
                secret: true,
                primary: t(if *browser { "account.google" } else { "account.continue" }).into(),
                secondary: cancel,
                ..Default::default()
            },
            Step::Open(ask) => ask_card(ask),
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
    pub fn rows(&self, paired: &[Device]) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .status
            .members
            .iter()
            .map(|m| {
                let here = paired.iter().find(|d| d.id == m.id);
                Row {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    detail: match here {
                        _ if m.this => t("settings.this_computer").into(),
                        _ if m.adder_left.is_some() => tf("account.adder_left", &[m.adder_left.as_deref().unwrap_or_default()]),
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
        rows.extend(self.status.doubles.iter().map(|d| Row {
            id: d.entry.clone(),
            name: tf("account.second", &[&d.name]),
            detail: not_trusted(d.by_name.as_deref()),
            platform: d.platform.clone(),
            remove: true,
            add: d.by.as_ref().and(d.by_name.as_ref()).map(|by| tf("account.remove_name", &[by])),
        }));
        if self.status.on() {
            rows.extend(self.may_add(paired).map(|d| Row {
                id: d.id.clone(),
                name: d.name.clone(),
                detail: t("account.only_here").into(),
                platform: d.platform.clone().unwrap_or_default(),
                remove: false,
                add: Some(t(if d.only_here { "account.trust_everywhere" } else { "account.add" }).into()),
            }));
            rows.extend(self.places.iter().map(|p| Row {
                id: p.host.clone(),
                name: p.name.clone(),
                detail: t("account.on_tailscale").into(),
                platform: p.platform.clone(),
                remove: false,
                add: Some(t("account.add").into()),
            }));
        }
        rows
    }

    pub fn may_add<'a>(&'a self, paired: &'a [Device]) -> impl Iterator<Item = &'a Device> {
        paired.iter().filter(|d| !restricted(d) && matches!(d.platform.as_deref(), Some("android" | "ios" | "macos" | "windows" | "linux")) && !self.status.members.iter().any(|m| m.id == d.id))
    }

    pub fn notices(&self, settings: &AppSettings) -> Vec<Notice> {
        let plain = |text: String| Notice { text, fix: None, close: None, home: false };
        let mut out: Vec<Notice> = self
            .asks
            .iter()
            .filter(|q| q.careful())
            .map(|q| Notice { fix: Some((t("account.answer").into(), Fix::Answer(q.id().to_string()))), ..plain(q.title()) })
            .collect();
        if !self.status.on() || self.asked().is_some() {
            return out;
        }
        // These can cost the person their devices, so Home says them too.
        if let Some(who) = &self.restarted {
            out.push(Notice { close: Some(Close::Restarted), home: true, ..plain(tf("account.restarted", &[who])) });
        }
        if self.status.full {
            out.push(Notice { fix: Some((t("account.use_key").into(), Fix::UseKey)), home: true, ..plain(t("account.full").into()) });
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
        if self.earlier.is_some() {
            out.push(Notice { fix: Some((t("account.earlier.fix").into(), Fix::ReplaceEarlier)), ..plain(t("account.earlier").into()) });
        }
        if self.wants_sign_in {
            out.push(Notice { fix: Some((t("account.sign_in").into(), Fix::SignInAgain)), ..plain(t("account.wants_sign_in").into()) });
        }
        if self.went_back {
            out.push(Notice { close: Some(Close::WentBack), ..plain(t("account.went_back").into()) });
        }
        if self.conflict {
            out.push(Notice { close: Some(Close::Conflict), ..plain(t("account.conflict").into()) });
        }
        out
    }

    /// One line on Home while something about the account waits for the person.
    pub fn home(&self, settings: &AppSettings) -> Option<String> {
        if self.save_first() {
            return Some(t("account.key").into());
        }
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
        Ask::Invited { again: false, .. } => Card { title: ask.title(), primary: t("account.add").into(), secondary: t("account.not_me"), ..Default::default() },
        Ask::Invited { name, again: true, .. } => Card {
            title: ask.title(),
            text: t("account.again.only_you").into(),
            primary: tf("account.again.join_name", &[name]),
            secondary: t("account.no"),
            link: t("common.not_now"),
            careful: true,
            ..Default::default()
        },
        Ask::Left { .. } => Card { title: ask.title(), primary: t("account.keep").into(), secondary: t("account.remove"), ..Default::default() },
        Ask::BoxDeleted { devices, .. } => Card {
            title: ask.title(),
            lines: devices.clone(),
            primary: t("account.put_back").into(),
            secondary: t("account.no"),
            link: t("common.not_now"),
            careful: true,
            ..Default::default()
        },
        Ask::Code { adding, code } => code_card(&adding.name, code),
    }
}

/// The devices in an answer, with their names.
pub fn choices(devices: &Value) -> Vec<Choice> {
    devices.as_array().into_iter().flatten().filter(|d| d["deviceId"].is_string()).map(|d| Choice { id: text(d, "deviceId"), name: device_name(d), ..Default::default() }).collect()
}

fn device_name(d: &Value) -> String {
    Some(text(d, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| t("device.unnamed").into())
}

/// Who can come along when the list starts again, and the device ID behind each row. Each row is one entry on the list, so a
/// second one with a known device's ID shows, with who added it and when.
pub fn who(found: &Value) -> Vec<(Choice, String)> {
    let mut out = vec![];
    for key in ["devices", "removed"] {
        for d in found[key].as_array().into_iter().flatten().filter(|d| d["entry"].is_string() && d["deviceId"].is_string()) {
            let when = d["addedAt"].as_i64().filter(|at| *at > 0).map(date);
            let added = match (d["addedByName"].as_str(), when) {
                (Some(by), Some(when)) => tf("account.added_by_on", &[by, &when]),
                (Some(by), None) => tf("account.added_by", &[by]),
                (None, Some(when)) => tf("account.added_on", &[&when]),
                _ => String::new(),
            };
            let lines = [if key == "removed" { t("account.who.removed") } else { "" }, &added, if d["same"] == true { t("account.who.same") } else { "" }];
            let detail = lines.into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
            out.push((Choice { id: text(d, "entry"), name: device_name(d), detail, off: false }, text(d, "deviceId")));
        }
    }
    for d in found["doubles"].as_array().into_iter().flatten() {
        out.push((Choice { id: text(d, "entry"), name: tf("account.second", &[&device_name(d)]), detail: not_trusted(d["addedByName"].as_str()), off: true }, text(d, "deviceId")));
    }
    out
}

fn not_trusted(by: Option<&str>) -> String {
    by.map_or_else(|| t("account.second.not_trusted").into(), |by| tf("account.second.by", &[by]))
}

// ---- This computer's own data on the list: which apps are muted, and each device's switches set by hand ----

/// The switches in Settings > Devices that come back on a computer that is set up again. Not the ones that show or control a
/// screen, and not calls, contacts and call history, which the phone has to allow for each computer, as on the Mac.
const KEPT: [&str; 10] = ["clipboard", "files", "battery", "find_device", "ping", "notifications", "links", "media", "settings_sync_draft1", "sms_draft1"];
/// One device's own data has 4 KB on the list, and the session client adds its part.
const OWN_BYTES: usize = 3_000;

fn is_package(name: &str) -> bool {
    (1..=255).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
}

/// The person's own choices: the switches of listed devices that are not where the default has them.
fn switches(members: &[Member], devices: &[Device], defaults: &HashMap<String, bool>) -> Map<String, Value> {
    let mut out = Map::new();
    for d in devices.iter().filter(|d| members.iter().any(|m| m.id == d.id)) {
        let set = KEPT.iter().filter_map(|k| d.local.get(*k).filter(|on| **on != defaults.get(*k).copied().unwrap_or(false)).map(|on| (k.to_string(), json!(on))));
        let set: Map<String, Value> = set.collect();
        if !set.is_empty() {
            out.insert(d.id.clone(), Value::Object(set));
        }
    }
    out
}

/// What to put on the list for this computer, or None when it is there already.
pub fn own_data(there: &Value, members: &[Member], devices: &[Device], defaults: &HashMap<String, bool>, muted: &[String]) -> Option<Value> {
    let size = |m: &Map<String, Value>| Value::Object(m.clone()).to_string().len();
    let mut switches = switches(members, devices, defaults);
    let mut muted: Vec<&String> = muted.iter().filter(|p| is_package(p)).collect();
    muted.sort();
    // The apps go first.
    while !muted.is_empty() && muted.iter().map(|p| p.len() + 9).sum::<usize>() + size(&switches) > OWN_BYTES {
        muted.truncate(muted.len() / 2);
    }
    if size(&switches) > OWN_BYTES {
        switches.clear();
    }
    let apps: Map<String, Value> = muted.into_iter().map(|p| (p.clone(), json!(false))).collect();
    let empty = Map::new();
    let had = |key: &str| there[key].as_object().unwrap_or(&empty).clone();
    if had("apps") == apps && had("switches") == switches {
        return None;
    }
    let mut own = there.as_object().cloned().unwrap_or_default();
    // What this computer keeps different is the session client's part; it puts that back itself.
    own.remove("keeps");
    own.insert("apps".into(), Value::Object(apps));
    own.insert("switches".into(), Value::Object(switches));
    Some(Value::Object(own))
}

/// What a computer that was set up again takes over: the apps to mute, and the switches (device, key, on) where nothing was
/// chosen here.
pub fn own_before(own: &Value, me: &str, members: &[Member], devices: &[Device], defaults: &HashMap<String, bool>) -> (Vec<String>, Vec<(String, String, bool)>) {
    let mut others: Vec<&Member> = members.iter().filter(|m| !m.this && m.platform == "linux" && own[&m.id].is_object()).collect();
    others.sort_by_key(|m| -m.added_at);
    let before = if own[me].is_object() { &own[me] } else { others.first().map_or(&Value::Null, |m| &own[&m.id]) };
    let muted = before["apps"].as_object().into_iter().flatten().filter(|(_, shown)| **shown == false).map(|(p, _)| p.clone()).collect();
    let made = switches(members, devices, defaults);
    let mut set = vec![];
    for m in members.iter().filter(|m| !m.this) {
        for (key, on) in before["switches"][&m.id].as_object().into_iter().flatten() {
            let chosen = made.get(&m.id).is_some_and(|d| d.get(key).is_some());
            if let (Some(on), true, false) = (on.as_bool(), KEPT.contains(&key.as_str()), chosen) {
                set.push((m.id.clone(), key.clone(), on));
            }
        }
    }
    (muted, set)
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

    fn phone(id: &str) -> Device {
        Device { id: id.into(), name: "Pixel 9".into(), platform: Some("android".into()), connected: true, ..Default::default() }
    }

    fn on(recovery: &str) -> Account {
        let status = Status::read(&json!({
            "ok": true,
            "status": {"state": "on", "via": ["account"], "recovery": recovery, "full": recovery == "full"},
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
        let a = on("set");
        let server = Device { platform: Some("cli".into()), ..phone("s") };
        let guest = Device { guest: Some(Default::default()), ..phone("g") };
        let by_link = Device { usual_off: true, ..phone("l") };
        let unknown = Device { platform: None, ..phone("u") };
        let paired = [phone("p"), server, guest, by_link, unknown, phone("b")];
        assert_eq!(a.may_add(&paired).map(|d| d.id.as_str()).collect::<Vec<_>>(), ["p"]);
        let rows = a.rows(&paired);
        assert_eq!(rows.iter().map(|r| (r.id.as_str(), r.remove, r.add.is_some())).collect::<Vec<_>>(), [("a", false, false), ("b", true, false), ("p", false, true)]);
    }

    #[test]
    fn a_device_for_this_computer_only_is_offered_to_all() {
        let paired = [Device { only_here: true, ..phone("p") }];
        assert_eq!(on("set").rows(&paired)[2].add.as_deref(), Some(t("account.trust_everywhere")));
    }

    /// Closed before the key was saved: nothing else on the page comes first, and there is no way past it.
    #[test]
    fn an_unsaved_key_comes_before_everything_else() {
        let mut a = on("unsaved");
        a.asks.push_back(Ask::Invited { from: "p".into(), name: "Pixel 9".into(), again: false });
        let card = a.card().unwrap();
        assert_eq!((card.title.as_str(), card.secondary, card.link), (t("account.key"), "", ""));
        assert_eq!(a.home(&AppSettings::default()).as_deref(), Some(t("account.key")));
        a.step = Some(Step::Key { key: "7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6ZGA".into(), first: true });
        let card = a.card().unwrap();
        assert_eq!((card.key.len(), card.secondary, card.link), (7, "", ""));
        a.step = None;
        a.status = on("set").status;
        assert!(a.card().unwrap().title.contains("Pixel 9"));
    }

    /// A stolen device can bring these about: each waits as a notice, neither hides the other, and no button has the keyboard.
    #[test]
    fn careful_questions_wait_until_they_are_opened() {
        let mut a = on("set");
        let call = Signed { method: "POST", path: "/v1/box/deleted/v7".into(), body: "{}".into(), writer: "w".into(), signature: "s".into() };
        a.asks.push_back(Ask::Invited { from: "m".into(), name: "Study Mac".into(), again: true });
        a.asks.push_back(Ask::BoxDeleted { on: 1_767_400_000_000, devices: vec!["Laptop".into()], revision: "v7".into(), call });
        assert!(a.card().is_none());
        let fixes: Vec<_> = a.notices(&AppSettings::default()).into_iter().filter_map(|n| n.fix.map(|f| f.1)).collect();
        assert_eq!(fixes, [Fix::Answer("m".into()), Fix::Answer("box".into())]);
        a.step = Some(Step::Open(a.asks[0].clone()));
        let card = a.card().unwrap();
        assert!(card.careful && card.title.starts_with("Study Mac") && !card.text.is_empty());
        // Also while this computer is on no list.
        a.step = None;
        a.status = Status::default();
        assert_eq!(a.notices(&AppSettings::default()).len(), 2);
    }

    #[test]
    fn a_new_key_made_elsewhere_and_a_full_list_are_said() {
        let mut a = on("full");
        a.restarted = Some("Work Mac".into());
        let notices = a.notices(&AppSettings::default());
        assert!(notices[0].text.contains("Work Mac") && notices[0].close == Some(Close::Restarted));
        assert_eq!(notices[1].fix.as_ref().map(|f| f.1.clone()), Some(Fix::UseKey));
        assert_eq!(a.home(&AppSettings::default()), Some(notices[0].text.clone()));
    }

    /// A row for each entry, two with one ID too, and a new one has its own date.
    #[test]
    fn starting_clean_has_a_row_for_each_entry() {
        let rows = who(
            &json!({
                "devices": [{"deviceId": "m", "name": "Mac", "entry": "e1"}, {"deviceId": "m", "name": "Mac", "entry": "e2", "addedByName": "Phone", "addedAt": 1_767_400_000_000i64, "same": true}],
                "removed": [{"deviceId": "t", "name": "Tablet", "entry": "e3"}],
                "doubles": [{"deviceId": "x", "name": "Laptop", "entry": "e4"}]
            }),
        );
        assert_eq!(rows.iter().map(|(c, id)| (c.id.as_str(), id.as_str())).collect::<Vec<_>>(), [("e1", "m"), ("e2", "m"), ("e3", "t"), ("e4", "x")]);
        assert_eq!(rows[0].0.detail, "");
        assert!(rows[1].0.detail.contains("Phone") && rows[1].0.detail.ends_with(t("account.who.same")));
        assert_eq!(rows[2].0.detail, t("account.who.removed"));
        assert_eq!(rows.iter().map(|(c, _)| c.off).collect::<Vec<_>>(), [false, false, false, true]);
    }

    /// A second device with a listed one's ID is shown, marked, with Remove for it and for the one that added it.
    #[test]
    fn a_second_device_with_one_id_is_shown_and_marked() {
        let trust = json!({
            "members": [{"deviceId": "p", "name": "Phone", "adderLeft": true}],
            "doubles": [
                {"entry": "e9", "deviceId": "m", "name": "Study Mac", "platform": "macos", "addedBy": "p", "addedByName": "Phone"},
                {"entry": "e8", "deviceId": "m", "name": "Study Mac", "platform": "macos", "addedBy": "gone", "addedByName": null}
            ]
        });
        let rows = Account { status: Status::read(&json!({"ok": true, "status": {"state": "on"}, "trust": trust})).unwrap(), ..Default::default() }.rows(&[]);
        assert_eq!(rows[0].detail, tf("account.adder_left", &[t("account.a_device")]));
        assert_eq!((rows[1].id.as_str(), rows[1].remove, rows[1].add.clone()), ("e9", true, Some(tf("account.remove_name", &["Phone"]))));
        assert_eq!(rows[1].detail, tf("account.second.by", &["Phone"]));
        assert_eq!((rows[2].detail.as_str(), rows[2].add.clone()), (t("account.second.not_trusted"), None));
    }

    /// The switches set by hand and the muted apps go along; the screen's never do.
    #[test]
    fn own_data_has_the_choices_made_by_hand() {
        let a = on("set");
        let defaults = HashMap::from([("clipboard".to_string(), true), ("files".to_string(), true)]);
        let local = HashMap::from([("clipboard".to_string(), false), ("files".to_string(), true), ("screen_draft1".to_string(), true)]);
        let devices = [Device { local: local.clone(), ..phone("b") }, Device { local, ..phone("not listed") }];
        let muted = ["org.example.chat".to_string(), "not a package".to_string()];
        let own = own_data(&json!({"name": "Laptop", "keeps": {"a": "b"}}), &a.status.members, &devices, &defaults, &muted).unwrap();
        assert_eq!(own, json!({"name": "Laptop", "apps": {"org.example.chat": false}, "switches": {"b": {"clipboard": false}}}));
        assert_eq!(own_data(&own, &a.status.members, &devices, &defaults, &muted), None);
        let many: Vec<String> = (0..500).map(|n| format!("org.example.app{n}")).collect();
        assert!(own_data(&Value::Null, &a.status.members, &devices, &defaults, &many).unwrap().to_string().len() < 4_000);
    }

    /// Taken from the newest other Linux computer, except where something was chosen here.
    #[test]
    fn a_computer_set_up_again_takes_its_choices_back() {
        let mut a = on("set");
        for (id, at) in [("old", 1), ("new", 2)] {
            a.status.members.push(Member { id: id.into(), platform: "linux".into(), added_at: at, ..Default::default() });
        }
        let defaults = HashMap::from([("clipboard".to_string(), true)]);
        let devices = [Device { local: HashMap::from([("clipboard".to_string(), false)]), ..phone("b") }];
        let own = json!({
            "old": {"apps": {"org.example.old": false}},
            "new": {"apps": {"org.example.chat": false, "org.example.mail": true}, "switches": {"b": {"clipboard": true, "files": false, "screen_draft1": true}, "gone": {"files": false}}}
        });
        let (muted, set) = own_before(&own, "a", &a.status.members, &devices, &defaults);
        assert_eq!(muted, ["org.example.chat"]);
        assert_eq!(set, [("b".to_string(), "files".to_string(), false)]);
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
