//! Contacts and call history kept on this device (`contacts_sync_draft1` and `call_history_sync_draft1`,
//! docs/protocol.md "Draft: contacts and call history on a computer"), as the Mac keeps them
//! (macos/Sources/BridgeyMac/PhonebookProtocol.swift, Phonebook.swift, PhonebookStore.swift). The pattern every area
//! follows is in `phone.rs`.
//!
//! - One way, from the phone: this device never changes the phone's contacts or history. Two switches, each needed at
//!   both ends and for each device; a host turns a key on with `set_feature(Some(device), key, true)`, never as the
//!   default for every device, and never for a server, an agent or another phone.
//! - Sync: when the phone says it may be read, and after each change, pages from the last cursor until there are no more
//!   (the cursor is the phone's own; an interrupted copy goes on where it stopped). Photos follow, eight at a time,
//!   starred contacts first.
//! - The cache: at most 10,000 contacts, 1,000 photos and the newest 1,000 calls per phone, in the host's storage
//!   (`contacts-<device>`, `contact-photos-<device>`, `calllog-<device>`; DPAPI on Windows, owner-only files on Linux),
//!   written at most once a second. Each goes at once when its switch goes off at either end, when the phone's permission
//!   goes, and when the phone is forgotten.
//! - Names: a conversation (`sms.rs`), a recent call (`calls.rs`) and a notification title that is only a number show the
//!   contact's name with nothing for the host to do. The Calls window's rows and the new-message search answer from here
//!   while the phone is away.
//!
//! Host commands (`bridgey_phone`, area 6), each answered at once and with the phone away too:
//!   state                      -> contacts and history, each {on, available, access, syncing, kept, count, problem}
//!   search {query, limit?}     -> contacts [{id, name, starred, numbers [{address, label}], photo}], starred first; an
//!                                 empty query lists everyone
//!   recents {limit?, query?}   -> calls [{id, address, name, type, date, duration, sim}], newest first
//!   name {address}             -> name, or null
//!   photo {id}                 -> data (base64 JPEG), or null
//!   refresh                    asks the phone for changes now
//!   delete {what?}             Delete now: contacts, history, or both without `what`. A new copy starts when the phone next
//!                              connects, unless the switch is turned off
//! `on` is this device's switch for the phone, `available` that both ends have it on and the phone is connected, `kept`
//! that there is a copy here. `access` is the phone's permission: on, off, unavailable, or null before it says.
//! Events (`BRIDGEY_EVENT_KIND_PHONEBOOK`): `changed` {contacts, history} (which one: ask again), `photos` {ids} (those
//! contacts' photos arrived). The text messages and Calls areas also say `changed` when names may read differently.
//!
//! Names and numbers are never logged.

use crate::client::Inner;
use crate::phone::{self, boolean, integer, non_negative, request_id, utf16_len, Area, Incoming};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

pub(crate) const CONTACTS: &str = "contacts_sync_draft1";
pub(crate) const HISTORY: &str = "call_history_sync_draft1";

const PAGE: usize = 40_960;
const REQUEST: usize = 1_024;
const SMALL: usize = 256;
const MAX_PAGE: usize = 200;
const MAX_REMOVED: usize = 2_000;
const MAX_RANGES: usize = 1_000;
const MAX_CURSOR: usize = 128;
const MAX_NUMBERS: usize = 8;
const NAME: usize = 128;
const ADDRESS: usize = 64;
const LABEL: usize = 32;
const PHOTO_VALUE: usize = 32;
const SIM_LABEL: usize = 64;
const PHOTO_BYTES: usize = 3_072;
const PHOTOS_PER_REQUEST: usize = 8;

const MAX_CONTACTS: usize = 10_000;
const MAX_PHOTOS: usize = 1_000;
const MAX_CALLS: usize = 1_000;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// After `rate_limited`, the phone's window has passed.
const RATE_WAIT: Duration = Duration::from_secs(10);
/// A copy that never ends (a phone that keeps saying more) stops here and goes on after the next change.
const MAX_PAGES: u32 = 400;
/// Photos are written after this many new ones, and when the last one arrived.
const PHOTOS_PER_SAVE: u32 = 80;

pub fn incoming(kind: &str) -> Option<Incoming> {
    let (kind, feature, max): (&'static str, &'static str, usize) = match kind {
        "contacts.status" => ("contacts.status", CONTACTS, SMALL),
        "contacts.changed" => ("contacts.changed", CONTACTS, SMALL),
        "contacts.page" => ("contacts.page", CONTACTS, PAGE),
        "contacts.photos_result" => ("contacts.photos_result", CONTACTS, PAGE),
        "calllog.status" => ("calllog.status", HISTORY, SMALL),
        "calllog.changed" => ("calllog.changed", HISTORY, SMALL),
        "calllog.page" => ("calllog.page", HISTORY, PAGE),
        _ => return None,
    };
    Some(Incoming { area: Area::Phonebook, kind, feature, max, with_message_id: false })
}

// MARK: - Model

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Number {
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub starred: bool,
    pub numbers: Vec<Number>,
    /// Changes when the photo does; None without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub id: i64,
    /// Empty for a private or unknown number.
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// incoming, outgoing, missed, rejected, blocked or voicemail.
    pub kind: String,
    pub date: i64,
    pub duration: i64,
    /// The SIM's label, on a phone with two.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sim: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactsPage {
    pub request_id: String,
    pub contacts: Vec<Contact>,
    pub removed: Vec<i64>,
    pub cursor: Option<String>,
    pub more: bool,
    pub reset: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallsPage {
    pub request_id: String,
    pub calls: Vec<Call>,
    /// The call IDs the phone still has, as ranges; only on the last page.
    pub present: Option<Vec<(i64, i64)>>,
    pub cursor: Option<String>,
    pub more: bool,
    pub reset: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Photo {
    /// The contact's `photo` value these bytes belong to.
    pub photo: String,
    /// Base64 JPEG.
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhotosResult {
    pub request_id: String,
    pub photos: Vec<(i64, Photo)>,
    pub error: Option<String>,
}

// MARK: - Decoding (phone to this device)

/// An optional string: Err when present with the wrong type or too long; empty reads as absent.
fn optional_text(value: Option<&Value>, max: usize) -> Result<Option<String>, ()> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(t)) if utf16_len(t) <= max => Ok((!t.is_empty()).then(|| t.clone())),
        _ => Err(()),
    }
}

fn positive(value: Option<&Value>) -> Option<i64> {
    integer(value).filter(|n| *n >= 1)
}

fn page_error(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    Some(if matches!(text, "disabled" | "permission" | "unavailable" | "rate_limited") { text } else { "unavailable" }.to_string())
}

/// The phone's cursor: opaque, 1 to 128 printable ASCII characters.
fn cursor(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    ((1..=MAX_CURSOR).contains(&text.len()) && text.bytes().all(|b| (0x21..=0x7e).contains(&b))).then(|| text.to_string())
}

/// Both status kinds: on, off or unavailable; an unknown value reads as off.
pub fn decode_status(plain: &[u8]) -> Option<String> {
    let o = phone::versioned(plain, SMALL)?;
    let text = o.get("access")?.as_str()?;
    Some(if matches!(text, "on" | "off" | "unavailable") { text } else { "off" }.to_string())
}

pub fn decode_contact(value: &Value) -> Option<Contact> {
    let o = value.as_object()?;
    let id = positive(o.get("id"))?;
    let name = o.get("name")?.as_str().filter(|n| (1..=NAME).contains(&utf16_len(n)))?;
    let starred = match o.get("starred") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool()?,
    };
    let list = o.get("numbers")?.as_array().filter(|l| (1..=MAX_NUMBERS).contains(&l.len()))?;
    let mut numbers = Vec::new();
    for entry in list {
        let n = entry.as_object()?;
        let address = n.get("address")?.as_str().filter(|a| (1..=ADDRESS).contains(&utf16_len(a)))?;
        numbers.push(Number { address: address.to_string(), label: optional_text(n.get("label"), LABEL).ok()? });
    }
    Some(Contact { id, name: name.to_string(), starred, numbers, photo: optional_text(o.get("photo"), PHOTO_VALUE).ok()? })
}

/// `contacts.page`: too many entries or no cursor is malformed; an invalid entry is dropped; an error empties the page.
pub fn decode_contacts_page(plain: &[u8]) -> Option<ContactsPage> {
    let o = phone::versioned(plain, PAGE)?;
    let request_id = request_id(o.get("requestId"))?;
    let list = o.get("contacts")?.as_array().filter(|l| l.len() <= MAX_PAGE)?;
    if let Some(error) = page_error(o.get("error")) {
        return Some(ContactsPage { request_id, contacts: vec![], removed: vec![], cursor: None, more: false, reset: false, error: Some(error) });
    }
    let removed = match o.get("removed") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(l)) if l.len() <= MAX_REMOVED => l.iter().filter_map(|v| positive(Some(v))).collect(),
        Some(_) => return None,
    };
    Some(ContactsPage {
        request_id,
        contacts: list.iter().filter_map(decode_contact).collect(),
        removed,
        cursor: Some(cursor(o.get("cursor"))?),
        more: boolean(o.get("more")) == Some(true),
        reset: boolean(o.get("reset")) == Some(true),
        error: None,
    })
}

/// `contacts.photos_result`: more than eight is malformed; an invalid photo is dropped.
pub fn decode_photos_result(plain: &[u8]) -> Option<PhotosResult> {
    use base64::Engine;
    let o = phone::versioned(plain, PAGE)?;
    let request_id = request_id(o.get("requestId"))?;
    let list = o.get("photos")?.as_array().filter(|l| l.len() <= PHOTOS_PER_REQUEST)?;
    if let Some(error) = page_error(o.get("error")) {
        return Some(PhotosResult { request_id, photos: vec![], error: Some(error) });
    }
    let photos = list
        .iter()
        .filter_map(|v| {
            let p = v.as_object()?;
            let id = positive(p.get("id"))?;
            let photo = optional_text(p.get("photo"), PHOTO_VALUE).ok()??;
            let data = p.get("data")?.as_str()?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
            (1..=PHOTO_BYTES).contains(&bytes.len()).then(|| (id, Photo { photo, data: data.to_string() }))
        })
        .collect();
    Some(PhotosResult { request_id, photos, error: None })
}

pub fn decode_call(value: &Value) -> Option<Call> {
    let o = value.as_object()?;
    let id = positive(o.get("id"))?;
    let address = o.get("address")?.as_str().filter(|a| utf16_len(a) <= ADDRESS)?;
    let raw = o.get("type")?.as_str()?;
    let kind = if matches!(raw, "incoming" | "outgoing" | "missed" | "rejected" | "blocked" | "voicemail") { raw } else { "incoming" };
    Some(Call {
        id,
        address: address.to_string(),
        name: optional_text(o.get("name"), NAME).ok()?,
        kind: kind.to_string(),
        date: non_negative(o.get("date"))?,
        duration: non_negative(o.get("duration"))?,
        sim: optional_text(o.get("sim"), SIM_LABEL).ok()?,
    })
}

/// Ascending ranges that do not touch each other's ends; None when the list is malformed.
fn decode_ranges(value: &Value) -> Option<Vec<(i64, i64)>> {
    let list = value.as_array().filter(|l| l.len() <= MAX_RANGES)?;
    let mut out: Vec<(i64, i64)> = Vec::with_capacity(list.len());
    for entry in list {
        let pair = entry.as_array().filter(|p| p.len() == 2)?;
        let (first, last) = (positive(pair.first())?, positive(pair.get(1))?);
        if last < first || out.last().is_some_and(|(_, previous)| first <= *previous) {
            return None;
        }
        out.push((first, last));
    }
    Some(out)
}

/// `calllog.page`, as `decode_contacts_page`; a malformed `present` makes the page malformed, so nothing goes by mistake.
pub fn decode_calls_page(plain: &[u8]) -> Option<CallsPage> {
    let o = phone::versioned(plain, PAGE)?;
    let request_id = request_id(o.get("requestId"))?;
    let list = o.get("calls")?.as_array().filter(|l| l.len() <= MAX_PAGE)?;
    if let Some(error) = page_error(o.get("error")) {
        return Some(CallsPage { request_id, calls: vec![], present: None, cursor: None, more: false, reset: false, error: Some(error) });
    }
    let more = boolean(o.get("more")) == Some(true);
    let present = match o.get("present") {
        None | Some(Value::Null) => None,
        Some(v) => Some(decode_ranges(v)?).filter(|_| !more),
    };
    Some(CallsPage {
        request_id,
        calls: list.iter().filter_map(decode_call).collect(),
        present,
        cursor: Some(cursor(o.get("cursor"))?),
        more,
        reset: boolean(o.get("reset")) == Some(true),
        error: None,
    })
}

// MARK: - Requests (this device to the phone)

pub fn sync_request(id: &str, since: Option<&str>) -> Value {
    let mut v = json!({"version": 1, "requestId": id, "limit": MAX_PAGE});
    if let Some(since) = since {
        v["since"] = json!(since);
    }
    v
}

pub fn photos_request(id: &str, ids: &[i64]) -> Value {
    json!({"version": 1, "requestId": id, "ids": ids})
}

// MARK: - Numbers and search (shared vectors: numberKey, search)

/// What two ways of writing one number share: the last 10 digits, or all of them when there are fewer. None for text that
/// is not a phone number (a sender name, a short word), so a name is never looked up as a number.
pub fn number_key(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if !trimmed.chars().all(|c| c.is_ascii_digit() || c.is_whitespace() || "+-()./".contains(c)) || trimmed.rfind('+').is_some_and(|at| at > 0) {
        return None;
    }
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    (3..=20).contains(&digits.len()).then(|| digits[digits.len().saturating_sub(10)..].to_string())
}

/// Every word of the query starts a word of the name, or the query is at least two digits that are in the number.
fn matches(query: &str, name: &str, numbers: &mut dyn Iterator<Item = &str>) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    if digits.len() >= 2 && trimmed.chars().all(|c| c.is_ascii_digit() || c.is_whitespace() || "+-().".contains(c)) {
        for number in numbers {
            if number.chars().filter(char::is_ascii_digit).collect::<String>().contains(&digits) {
                return true;
            }
        }
    }
    let split = |text: &str| -> Vec<String> { text.to_lowercase().split(|c: char| c.is_whitespace() || c == '-').filter(|w| !w.is_empty()).map(str::to_string).collect() };
    let (asked, words) = (split(trimmed), split(name));
    !asked.is_empty() && asked.iter().all(|a| words.iter().any(|w| w.starts_with(a.as_str())))
}

// MARK: - The caches

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactsCache {
    pub version: u32,
    pub cursor: Option<String>,
    pub contacts: BTreeMap<i64, Contact>,
}

impl ContactsCache {
    /// A page: what is gone, then what is new or changed. Beyond 10,000 only contacts already here change.
    pub fn apply(&mut self, page: &ContactsPage) {
        for id in &page.removed {
            self.contacts.remove(id);
        }
        for c in &page.contacts {
            if self.contacts.len() < MAX_CONTACTS || self.contacts.contains_key(&c.id) {
                self.contacts.insert(c.id, c.clone());
            }
        }
        self.cursor = page.cursor.clone();
    }

    /// Starred first, then by name.
    fn ordered(&self) -> Vec<i64> {
        let mut list: Vec<(bool, String, i64)> = self.contacts.values().map(|c| (!c.starred, c.name.to_lowercase(), c.id)).collect();
        list.sort();
        list.into_iter().map(|(_, _, id)| id).collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryCache {
    pub version: u32,
    pub cursor: Option<String>,
    pub calls: BTreeMap<i64, Call>,
}

impl HistoryCache {
    pub fn apply(&mut self, page: &CallsPage) {
        for c in &page.calls {
            self.calls.insert(c.id, c.clone());
        }
        if let Some(present) = &page.present {
            self.calls.retain(|id, _| {
                let at = present.partition_point(|(first, _)| first <= id);
                at > 0 && present[at - 1].1 >= *id
            });
        }
        if self.calls.len() > MAX_CALLS {
            let keep: HashSet<i64> = self.newest().into_iter().take(MAX_CALLS).map(|c| c.id).collect();
            self.calls.retain(|id, _| keep.contains(id));
        }
        self.cursor = page.cursor.clone();
    }

    pub fn newest(&self) -> Vec<Call> {
        let mut list: Vec<Call> = self.calls.values().cloned().collect();
        list.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.id.cmp(&a.id)));
        list
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct PhotoCache {
    version: u32,
    photos: BTreeMap<i64, Photo>,
}

// MARK: - The engine

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Book {
    Contacts,
    History,
}

impl Book {
    const ALL: [Book; 2] = [Book::Contacts, Book::History];

    fn feature(self) -> &'static str {
        match self {
            Book::Contacts => CONTACTS,
            Book::History => HISTORY,
        }
    }

    fn sync_kind(self) -> &'static str {
        match self {
            Book::Contacts => "contacts.sync",
            Book::History => "calllog.sync",
        }
    }
}

/// Where one book's sync stands.
#[derive(Default)]
struct Run {
    access: Option<String>,
    /// The sync request waiting for its page.
    pending: Option<String>,
    syncing: bool,
    pages: u32,
    /// The phone changed again while this ran.
    again: bool,
    /// The phone answered reset in this run already.
    reset: bool,
    /// Delete now: nothing is copied again until the phone next connects.
    paused: bool,
    problem: Option<String>,
    save_scheduled: bool,
}

#[derive(Default)]
struct PhoneData {
    contacts: ContactsCache,
    photos: PhotoCache,
    history: HistoryCache,
    contacts_run: Run,
    history_run: Run,
    /// Contact IDs in list order and the number index, rebuilt after a change.
    index: Option<(Vec<i64>, HashMap<String, i64>)>,
    photo_request: Option<(String, Vec<i64>)>,
    /// Asked for in this session and not on the phone.
    no_photo: HashSet<i64>,
    unsaved_photos: u32,
}

impl PhoneData {
    fn run(&mut self, book: Book) -> &mut Run {
        match book {
            Book::Contacts => &mut self.contacts_run,
            Book::History => &mut self.history_run,
        }
    }

    fn cursor(&self, book: Book) -> Option<String> {
        match book {
            Book::Contacts => self.contacts.cursor.clone(),
            Book::History => self.history.cursor.clone(),
        }
    }

    /// The copy goes; where the sync stands stays.
    fn clear(&mut self, book: Book) {
        match book {
            Book::Contacts => {
                self.contacts = ContactsCache { version: 1, ..Default::default() };
                self.photos = PhotoCache { version: 1, ..Default::default() };
                self.photo_request = None;
                self.no_photo.clear();
                self.unsaved_photos = 0;
                self.index = None;
            }
            Book::History => self.history = HistoryCache { version: 1, ..Default::default() },
        }
    }

    fn index(&mut self) -> &(Vec<i64>, HashMap<String, i64>) {
        let contacts = &self.contacts;
        self.index.get_or_insert_with(|| {
            let order = contacts.ordered();
            let mut numbers = HashMap::new();
            for id in &order {
                for key in contacts.contacts[id].numbers.iter().filter_map(|n| number_key(&n.address)) {
                    // A number two people share goes to the first in the list.
                    numbers.entry(key).or_insert(*id);
                }
            }
            (order, numbers)
        })
    }

    fn name_for(&mut self, address: &str) -> Option<String> {
        let key = number_key(address)?;
        let id = *self.index().1.get(&key)?;
        self.contacts.contacts.get(&id).map(|c| c.name.clone())
    }

    /// The next contacts whose photo is not here.
    fn wanted_photos(&mut self) -> Vec<i64> {
        let order = self.index().0.clone();
        let full = self.photos.photos.len() >= MAX_PHOTOS;
        order
            .into_iter()
            .filter(|id| {
                let Some(value) = &self.contacts.contacts[id].photo else { return false };
                let have = self.photos.photos.get(id);
                have.map(|p| &p.photo) != Some(value) && !self.no_photo.contains(id) && (!full || have.is_some())
            })
            .take(PHOTOS_PER_REQUEST)
            .collect()
    }

    /// Photos of contacts that went or have none now.
    fn prune_photos(&mut self) {
        let contacts = &self.contacts.contacts;
        self.photos.photos.retain(|id, _| contacts.get(id).is_some_and(|c| c.photo.is_some()));
    }
}

/// Every phone's contacts and call history, by device ID.
#[derive(Default)]
pub struct State {
    phones: HashMap<String, PhoneData>,
}

fn storage_key(prefix: &str, device_id: &str) -> String {
    let safe: String = device_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect();
    format!("{prefix}-{}", if safe.is_empty() { "phone" } else { &safe })
}

fn storage_keys(book: Book, device_id: &str) -> Vec<String> {
    match book {
        Book::Contacts => vec![storage_key("contacts", device_id), storage_key("contact-photos", device_id)],
        Book::History => vec![storage_key("calllog", device_id)],
    }
}

/// This device's switch for that phone.
fn on_here(inner: &Inner, device_id: &str, book: Book) -> bool {
    inner.policy_for(device_id).get(book.feature())
}

/// Both ends have it on, the phone is connected, and it is not an agent.
fn available(inner: &Inner, device_id: &str, book: Book) -> bool {
    let Some(remote) = inner.remote_features(device_id) else { return false };
    !remote.get("agent_draft1") && remote.get(book.feature()) && on_here(inner, device_id, book)
}

/// What is stored for the phone, for the books that are on here.
fn load(inner: &Inner, device_id: &str) -> PhoneData {
    fn read<T: for<'a> Deserialize<'a>>(inner: &Inner, key: &str) -> Option<T> {
        let bytes = inner.storage.load(key).ok().flatten()?;
        serde_json::from_slice(&bytes).ok()
    }
    let mut data = PhoneData::default();
    Book::ALL.into_iter().for_each(|b| data.clear(b));
    if on_here(inner, device_id, Book::Contacts) {
        if let Some(c) = read::<ContactsCache>(inner, &storage_key("contacts", device_id)).filter(|c| c.version == 1) {
            data.contacts = c;
        }
        if let Some(p) = read::<PhotoCache>(inner, &storage_key("contact-photos", device_id)).filter(|p| p.version == 1) {
            data.photos = p;
        }
        data.prune_photos();
    }
    if on_here(inner, device_id, Book::History) {
        if let Some(h) = read::<HistoryCache>(inner, &storage_key("calllog", device_id)).filter(|h| h.version == 1) {
            data.history = h;
        }
    }
    data
}

fn with<R>(inner: &Inner, device_id: &str, f: impl FnOnce(&mut PhoneData) -> R) -> R {
    // Read before the lock: storage and the switches have locks of their own.
    let known = inner.phone.phonebook.lock().unwrap().phones.contains_key(device_id);
    let stored = (!known).then(|| load(inner, device_id));
    let mut st = inner.phone.phonebook.lock().unwrap();
    f(st.phones.entry(device_id.to_string()).or_insert_with(|| stored.unwrap_or_default()))
}

/// Tells the host, and the areas that show names.
fn changed(inner: &Inner, device_id: &str, book: Book) {
    phone::emit(inner, Area::Phonebook, device_id, "changed", 0, json!({"contacts": book == Book::Contacts, "history": book == Book::History}));
    phone::emit(inner, Area::Calls, device_id, "changed", 0, json!({}));
    if book == Book::Contacts && inner.policy_for(device_id).get(crate::sms::FEATURE) {
        phone::emit(inner, Area::Sms, device_id, "changed", 0, json!({"threads": true}));
    }
}

/// The copy goes, in memory and in storage.
fn forget(inner: &Inner, device_id: &str, book: Book) {
    let had = {
        let mut st = inner.phone.phonebook.lock().unwrap();
        st.phones.get_mut(device_id).is_some_and(|p| {
            let had = p.cursor(book).is_some();
            p.clear(book);
            let paused = p.run(book).paused;
            *p.run(book) = Run { paused, ..Default::default() };
            had
        })
    };
    for key in storage_keys(book, device_id) {
        let _ = inner.storage.remove(&key);
    }
    if had {
        changed(inner, device_id, book);
    }
}

/// Writes the copy at most once a second.
fn persist(inner: &Inner, device_id: &str, book: Book) {
    if with(inner, device_id, |p| std::mem::replace(&mut p.run(book).save_scheduled, true)) {
        return;
    }
    let device = device_id.to_string();
    phone::after(inner, Duration::from_secs(1), move |inner| flush(inner, &device, book));
}

fn flush(inner: &Inner, device_id: &str, book: Book) {
    let data = {
        let mut st = inner.phone.phonebook.lock().unwrap();
        let Some(p) = st.phones.get_mut(device_id) else { return };
        if !std::mem::take(&mut p.run(book).save_scheduled) {
            return;
        }
        match book {
            Book::Contacts => serde_json::to_vec(&p.contacts).ok(),
            Book::History => serde_json::to_vec(&p.history).ok(),
        }
    };
    // Turned off meanwhile: nothing is written back.
    if let Some(bytes) = data.filter(|_| on_here(inner, device_id, book)) {
        let _ = inner.storage.store(&storage_keys(book, device_id)[0], &bytes);
    }
}

fn save_photos(inner: &Inner, device_id: &str) {
    let data = {
        let mut st = inner.phone.phonebook.lock().unwrap();
        let Some(p) = st.phones.get_mut(device_id) else { return };
        if std::mem::take(&mut p.unsaved_photos) == 0 {
            return;
        }
        serde_json::to_vec(&p.photos).ok()
    };
    if let Some(bytes) = data.filter(|_| on_here(inner, device_id, Book::Contacts)) {
        let _ = inner.storage.store(&storage_key("contact-photos", device_id), &bytes);
    }
}

/// Brings the copy up to date: pages from the cursor until the phone has no more.
fn start(inner: &Inner, device_id: &str, book: Book) {
    if !available(inner, device_id, book) {
        return;
    }
    let go = with(inner, device_id, |p| {
        let run = p.run(book);
        if run.paused || run.access.as_deref() != Some("on") {
            return false;
        }
        if run.syncing {
            run.again = true;
            return false;
        }
        (run.syncing, run.pages, run.again, run.reset, run.problem) = (true, 0, false, false, None);
        true
    });
    if go {
        send_sync(inner, device_id, book);
    }
}

fn send_sync(inner: &Inner, device_id: &str, book: Book) {
    let id = crate::crypto::uuid4();
    let since = with(inner, device_id, |p| {
        p.run(book).pending = Some(id.clone());
        p.cursor(book)
    });
    if inner.encrypted_to(device_id, book.feature(), book.sync_kind(), sync_request(&id, since.as_deref()).to_string()).is_err() {
        stopped(inner, device_id, book, &id);
        return;
    }
    let device = device_id.to_string();
    phone::after(inner, REQUEST_TIMEOUT, move |inner| stopped(inner, &device, book, &id));
}

/// The request `id` got no answer: what arrived stays, and the next change or connection goes on from there.
fn stopped(inner: &Inner, device_id: &str, book: Book, id: &str) {
    let ended = with(inner, device_id, |p| {
        let run = p.run(book);
        if run.pending.as_deref() != Some(id) {
            return false;
        }
        run.pending = None;
        run.syncing = false;
        true
    });
    if ended {
        changed(inner, device_id, book);
    }
}

fn start_later(inner: &Inner, device_id: &str, book: Book) {
    let device = device_id.to_string();
    phone::after(inner, RATE_WAIT, move |inner| start(inner, &device, book));
}

/// What a page says about going on, whichever book it is from.
struct Step<'a> {
    request_id: &'a str,
    cursor: Option<&'a str>,
    more: bool,
    reset: bool,
    error: Option<&'a str>,
}

enum After {
    Nothing,
    More,
    Done { again: bool },
    Failed { retry: bool },
}

fn page_arrived(inner: &Inner, device_id: &str, book: Book, step: Step, apply: impl FnOnce(&mut PhoneData)) {
    let after = with(inner, device_id, |p| {
        if p.run(book).pending.as_deref() != Some(step.request_id) {
            return After::Nothing;
        }
        p.run(book).pending = None;
        if let Some(error) = step.error {
            let run = p.run(book);
            run.syncing = false;
            run.problem = Some(error.to_string());
            return After::Failed { retry: error == "rate_limited" };
        }
        if step.reset {
            p.clear(book);
            let run = p.run(book);
            // Twice in one run would never end.
            if std::mem::replace(&mut run.reset, true) {
                run.syncing = false;
                return After::Failed { retry: false };
            }
            return After::More;
        }
        let before = p.cursor(book);
        apply(p);
        let run = p.run(book);
        run.pages += 1;
        if step.more && before.as_deref() != step.cursor && run.pages < MAX_PAGES {
            return After::More;
        }
        run.syncing = false;
        After::Done { again: std::mem::take(&mut run.again) }
    });
    match after {
        After::Nothing => return,
        After::More => send_sync(inner, device_id, book),
        After::Done { again } => {
            if again {
                start(inner, device_id, book);
            }
            if book == Book::Contacts {
                pump_photos(inner, device_id);
            }
        }
        After::Failed { retry } => {
            if retry {
                start_later(inner, device_id, book);
            }
        }
    }
    persist(inner, device_id, book);
    changed(inner, device_id, book);
}

/// Asks for the next photos; one request at a time, after the names.
fn pump_photos(inner: &Inner, device_id: &str) {
    if !available(inner, device_id, Book::Contacts) {
        return;
    }
    let id = crate::crypto::uuid4();
    let ids = with(inner, device_id, |p| {
        if p.photo_request.is_some() || p.contacts_run.paused {
            return None;
        }
        let ids = p.wanted_photos();
        if !ids.is_empty() {
            p.photo_request = Some((id.clone(), ids.clone()));
        }
        Some(ids)
    });
    let Some(ids) = ids else { return };
    if ids.is_empty() {
        save_photos(inner, device_id);
        return;
    }
    if inner.encrypted_to(device_id, CONTACTS, "contacts.photos", photos_request(&id, &ids).to_string()).is_err() {
        with(inner, device_id, |p| p.photo_request = None);
        return;
    }
    let device = device_id.to_string();
    phone::after(inner, REQUEST_TIMEOUT, move |inner| {
        let late = with(inner, &device, |p| {
            if p.photo_request.as_ref().is_some_and(|(open, _)| *open == id) {
                // Not again in this session; the names matter more.
                p.no_photo.extend(p.photo_request.take().map(|(_, ids)| ids).unwrap_or_default());
                return true;
            }
            false
        });
        if late {
            pump_photos(inner, &device);
        }
    });
}

fn photos_arrived(inner: &Inner, device_id: &str, r: PhotosResult) {
    enum Next {
        Ignore,
        Wait,
        Go { new: Vec<i64>, save: bool },
    }
    let next = with(inner, device_id, |p| {
        let Some((_, asked)) = p.photo_request.take_if(|(id, _)| *id == r.request_id) else { return Next::Ignore };
        if r.error.as_deref() == Some("rate_limited") {
            return Next::Wait;
        }
        let mut new = Vec::new();
        for (id, photo) in r.photos {
            // Only what was asked for, for a contact still here.
            if asked.contains(&id) && p.contacts.contacts.get(&id).is_some_and(|c| c.photo.is_some()) {
                p.photos.photos.insert(id, photo);
                new.push(id);
            }
        }
        // What still does not match (no photo there now, or a newer one than the last page said) waits for the next change.
        for id in asked {
            if p.photos.photos.get(&id).map(|x| &x.photo) != p.contacts.contacts.get(&id).and_then(|c| c.photo.as_ref()) {
                p.no_photo.insert(id);
            }
        }
        p.unsaved_photos += new.len() as u32;
        Next::Go { new, save: p.unsaved_photos >= PHOTOS_PER_SAVE }
    });
    match next {
        Next::Ignore => {}
        Next::Wait => {
            let device = device_id.to_string();
            phone::after(inner, RATE_WAIT, move |inner| pump_photos(inner, &device));
        }
        Next::Go { new, save } => {
            if save {
                save_photos(inner, device_id);
            }
            if !new.is_empty() {
                phone::emit(inner, Area::Phonebook, device_id, "photos", 0, json!({"ids": new}));
            }
            pump_photos(inner, device_id);
        }
    }
}

pub(crate) fn receive(inner: &Inner, device_id: &str, kind: &str, plain: &[u8]) {
    let book = if kind.starts_with("calllog") { Book::History } else { Book::Contacts };
    if !available(inner, device_id, book) {
        return;
    }
    match kind {
        "contacts.status" | "calllog.status" => {
            let Some(access) = decode_status(plain) else { return };
            let on = access == "on";
            if !on {
                // The phone may not read them any more, so this device does not keep them either.
                forget(inner, device_id, book);
            }
            with(inner, device_id, |p| p.run(book).access = Some(access));
            if on {
                start(inner, device_id, book);
            }
            changed(inner, device_id, book);
        }
        "contacts.changed" | "calllog.changed" => {
            if phone::versioned(plain, SMALL).is_some() {
                if book == Book::Contacts {
                    with(inner, device_id, |p| p.no_photo.clear());
                }
                start(inner, device_id, book);
            }
        }
        "contacts.page" => {
            let Some(page) = decode_contacts_page(plain) else { return };
            let step = Step { request_id: &page.request_id, cursor: page.cursor.as_deref(), more: page.more, reset: page.reset, error: page.error.as_deref() };
            page_arrived(inner, device_id, book, step, |p| {
                p.contacts.apply(&page);
                p.index = None;
                let photos = p.photos.photos.len();
                p.prune_photos();
                p.unsaved_photos += (photos - p.photos.photos.len()) as u32;
            });
        }
        "calllog.page" => {
            let Some(page) = decode_calls_page(plain) else { return };
            let step = Step { request_id: &page.request_id, cursor: page.cursor.as_deref(), more: page.more, reset: page.reset, error: page.error.as_deref() };
            page_arrived(inner, device_id, book, step, |p| p.history.apply(&page));
        }
        "contacts.photos_result" => {
            if let Some(r) = decode_photos_result(plain) {
                photos_arrived(inner, device_id, r);
            }
        }
        _ => {}
    }
}

// MARK: - What the other areas ask

/// The contact's name for a number, from this phone's own contacts; None without a copy, a match, or a number at all.
pub(crate) fn name_for(inner: &Inner, device_id: &str, address: &str) -> Option<String> {
    number_key(address)?;
    if !on_here(inner, device_id, Book::Contacts) {
        return None;
    }
    with(inner, device_id, |p| p.name_for(address))
}

/// The contacts kept here that match, or None when none are kept.
pub(crate) fn search(inner: &Inner, device_id: &str, query: &str, limit: usize) -> Option<Vec<Contact>> {
    if !on_here(inner, device_id, Book::Contacts) {
        return None;
    }
    with(inner, device_id, |p| {
        p.contacts.cursor.as_ref()?;
        let order = p.index().0.clone();
        let contacts = &p.contacts.contacts;
        Some(order.iter().map(|id| &contacts[id]).filter(|c| matches(query, &c.name, &mut c.numbers.iter().map(|n| n.address.as_str()))).take(limit).cloned().collect())
    })
}

/// The calls kept here, newest first and with the contact's name where the call has none; None when none are kept.
pub(crate) fn recents(inner: &Inner, device_id: &str, query: &str, limit: usize) -> Option<Vec<Call>> {
    if !on_here(inner, device_id, Book::History) {
        return None;
    }
    let names = on_here(inner, device_id, Book::Contacts);
    with(inner, device_id, |p| {
        p.history.cursor.as_ref()?;
        let mut out = Vec::new();
        for mut call in p.history.newest() {
            if call.name.is_none() && names {
                call.name = p.name_for(&call.address);
            }
            if matches(query, call.name.as_deref().unwrap_or(""), &mut std::iter::once(call.address.as_str())) {
                out.push(call);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Some(out)
    })
}

// MARK: - Commands

fn contact_json(c: &Contact) -> Value {
    json!({"id": c.id, "name": c.name, "starred": c.starred, "photo": c.photo.is_some(),
           "numbers": c.numbers.iter().map(|n| json!({"address": n.address, "label": n.label})).collect::<Vec<_>>()})
}

fn call_json(c: &Call) -> Value {
    json!({"id": c.id, "address": c.address, "name": c.name, "type": c.kind, "date": c.date, "duration": c.duration, "sim": c.sim})
}

fn state_json(inner: &Inner, device_id: &str) -> Value {
    let mut out = Map::new();
    for (name, book) in [("contacts", Book::Contacts), ("history", Book::History)] {
        let (on, available) = (on_here(inner, device_id, book), available(inner, device_id, book));
        let detail = with(inner, device_id, |p| {
            let count = if book == Book::Contacts { p.contacts.contacts.len() } else { p.history.calls.len() };
            let kept = p.cursor(book).is_some();
            let run = p.run(book);
            json!({"on": on, "available": available, "access": run.access, "syncing": run.syncing, "kept": on && kept, "count": count, "problem": run.problem})
        });
        out.insert(name.into(), detail);
    }
    phone::ok(Value::Object(out))
}

pub(crate) fn command(inner: &Inner, device_id: &str, command: &Value) -> Value {
    let query = command.get("query").and_then(Value::as_str).unwrap_or("");
    let limit = |fallback: u64, most: u64| command.get("limit").and_then(Value::as_u64).unwrap_or(fallback).clamp(1, most) as usize;
    match phone::op(command) {
        Some("state") => state_json(inner, device_id),
        Some("search") => {
            let found = search(inner, device_id, query, limit(20, MAX_CONTACTS as u64)).unwrap_or_default();
            phone::ok(json!({"contacts": found.iter().map(contact_json).collect::<Vec<_>>()}))
        }
        Some("recents") => {
            let found = recents(inner, device_id, query, limit(50, MAX_CALLS as u64)).unwrap_or_default();
            phone::ok(json!({"calls": found.iter().map(call_json).collect::<Vec<_>>()}))
        }
        Some("name") => match command.get("address").and_then(Value::as_str) {
            Some(address) => phone::ok(json!({"name": name_for(inner, device_id, address)})),
            None => phone::error("invalid"),
        },
        Some("photo") => {
            let Some(id) = positive(command.get("id")) else { return phone::error("invalid") };
            let data = if on_here(inner, device_id, Book::Contacts) { with(inner, device_id, |p| p.photos.photos.get(&id).map(|x| x.data.clone())) } else { None };
            phone::ok(json!({"data": data}))
        }
        Some("refresh") => {
            Book::ALL.into_iter().for_each(|b| start(inner, device_id, b));
            phone::ok(json!({}))
        }
        Some("delete") => {
            let books: &[Book] = match command.get("what").and_then(Value::as_str) {
                None => &Book::ALL,
                Some("contacts") => &[Book::Contacts],
                Some("history") => &[Book::History],
                Some(_) => return phone::error("invalid"),
            };
            let connected = inner.remote_features(device_id).is_some();
            for book in books {
                with(inner, device_id, |p| p.run(*book).paused = connected);
                forget(inner, device_id, *book);
            }
            phone::ok(json!({}))
        }
        _ => phone::error("invalid"),
    }
}

// MARK: - Lifecycle

pub(crate) fn features_changed(inner: &Inner, device_id: &str) {
    if inner.simulating.load(std::sync::atomic::Ordering::Relaxed) {
        sim_features(inner, device_id);
        return;
    }
    let remote = inner.remote_features(device_id);
    for book in Book::ALL {
        let off_there = remote.as_ref().is_some_and(|r| !r.get(book.feature()) || r.get("agent_draft1"));
        if !on_here(inner, device_id, book) {
            // Off here: also what an earlier run stored. On again is a new choice, so Delete now no longer holds it back.
            forget(inner, device_id, book);
            if let Some(p) = inner.phone.phonebook.lock().unwrap().phones.get_mut(device_id) {
                p.run(book).paused = false;
            }
        } else if off_there {
            forget(inner, device_id, book);
        }
        // On at both ends: the phone's status, sent after each map, starts the sync.
    }
}

pub(crate) fn disconnected(inner: &Inner, device_id: &str) {
    let known = {
        let mut st = inner.phone.phonebook.lock().unwrap();
        match st.phones.get_mut(device_id) {
            Some(p) => {
                for book in Book::ALL {
                    let run = p.run(book);
                    let save_scheduled = run.save_scheduled;
                    *run = Run { save_scheduled, ..Default::default() };
                }
                p.photo_request = None;
                p.no_photo.clear();
                true
            }
            None => false,
        }
    };
    if known {
        Book::ALL.into_iter().for_each(|b| flush(inner, device_id, b));
        save_photos(inner, device_id);
        phone::emit(inner, Area::Phonebook, device_id, "changed", 0, json!({"contacts": true, "history": true}));
    }
}

pub(crate) fn forgotten(inner: &Inner, device_id: &str) {
    Book::ALL.into_iter().for_each(|b| forget(inner, device_id, b));
    inner.phone.phonebook.lock().unwrap().phones.remove(device_id);
}

// MARK: - A simulated phone (sim.rs): a canned address book and call log for tests and the scripted peer

pub(crate) fn sim_incoming(kind: &str) -> Option<Incoming> {
    let (kind, feature): (&'static str, &'static str) = match kind {
        "contacts.sync" => ("contacts.sync", CONTACTS),
        "contacts.photos" => ("contacts.photos", CONTACTS),
        "calllog.sync" => ("calllog.sync", HISTORY),
        _ => return None,
    };
    Some(Incoming { area: Area::Phonebook, kind, feature, max: REQUEST, with_message_id: false })
}

/// The start of a JPEG: enough for a stand-in nobody draws.
const SIM_PHOTO: &str = "/9j/4AAQSkZJRgABAQ==";

pub(crate) fn sim_receive(inner: &Inner, device_id: &str, kind: &str, plain: &[u8]) -> bool {
    let Some(spec) = sim_incoming(kind) else { return false };
    let Some(o) = phone::versioned(plain, spec.max) else { return true };
    let Some(id) = request_id(o.get("requestId")) else { return true };
    let since = o.get("since").and_then(Value::as_str);
    let (answer, payload) = match kind {
        // Two pages, so a copy follows more.
        "contacts.sync" => {
            let (contacts, cursor, more) = match since {
                None => (json!([{"id": 7, "name": "Anna Kapoor", "starred": true, "numbers": [{"address": "+44 7700 900123", "label": "Mobile"}], "photo": "31.1"}]), "1", true),
                Some("1") => (json!([{"id": 9, "name": "Rohan Mehta", "numbers": [{"address": "+44 20 7946 0000", "label": "Work"}]}]), "2", false),
                _ => (json!([]), "2", false),
            };
            ("contacts.page", json!({"version": 1, "requestId": id, "contacts": contacts, "removed": [], "cursor": cursor, "more": more, "reset": false}))
        }
        "contacts.photos" => ("contacts.photos_result", json!({"version": 1, "requestId": id, "photos": [{"id": 7, "photo": "31.1", "data": SIM_PHOTO}]})),
        _ => {
            let calls = if since.is_some() { json!([]) } else {
                json!([{"id": 501, "address": "+447700900123", "type": "outgoing", "date": 1_793_091_600_000i64, "duration": 184, "sim": "EE"},
                       {"id": 500, "address": "", "type": "missed", "date": 1_793_091_000_000i64, "duration": 0}])
            };
            ("calllog.page", json!({"version": 1, "requestId": id, "calls": calls, "present": [[500, 501]], "cursor": "1", "more": false, "reset": false}))
        }
    };
    let _ = inner.encrypted_to(device_id, spec.feature, answer, payload.to_string());
    true
}

pub(crate) fn sim_features(inner: &Inner, device_id: &str) {
    for (book, kind) in [(Book::Contacts, "contacts.status"), (Book::History, "calllog.status")] {
        if available(inner, device_id, book) {
            let _ = inner.encrypted_to(device_id, book.feature(), kind, json!({"version": 1, "access": "on"}).to_string());
        }
    }
}

#[cfg(test)]
mod tests;
