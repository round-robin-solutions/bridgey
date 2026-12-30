//! The Files page without GTK: where the person is (`Page`), what a phone's answers list (`Item`), the thumbnails kept
//! in memory (`Cache`) and the transfers it runs (`Jobs`). The session client (rust/client/src/phone_files.rs) talks to
//! the phone; its commands and events are documented there. File names are never logged.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::i18n::{t, tf};

/// The most items one download names (`places.download`); more go as several downloads.
pub const MAX_DOWNLOAD: usize = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Folders,
    Photos,
    Documents,
    Recent,
}

pub const SECTIONS: [Section; 4] = [Section::Folders, Section::Photos, Section::Documents, Section::Recent];

impl Section {
    pub fn index(self) -> usize {
        SECTIONS.iter().position(|s| *s == self).unwrap_or(0)
    }

    pub fn title(self) -> &'static str {
        match self {
            Section::Folders => t("phone_files.section.folders"),
            Section::Photos => t("phone_files.section.photos"),
            Section::Documents => t("phone_files.section.documents"),
            Section::Recent => t("phone_files.section.recent"),
        }
    }

    /// `media.list`'s kind; None for the folders.
    fn kind(self) -> Option<&'static str> {
        match self {
            Section::Folders => None,
            Section::Photos => Some("media"),
            Section::Documents => Some("files"),
            Section::Recent => Some("recent"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    Modified,
    Size,
    Kind,
}

pub const SORTS: [Sort; 4] = [Sort::Name, Sort::Modified, Sort::Size, Sort::Kind];

impl Sort {
    fn key(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Modified => "modified",
            Sort::Size => "size",
            Sort::Kind => "kind",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Sort::Name => t("phone_files.sort.name"),
            Sort::Modified => t("phone_files.sort.modified"),
            Sort::Size => t("phone_files.sort.size"),
            Sort::Kind => t("phone_files.sort.kind"),
        }
    }
}

// ---- What a phone lists ----

/// A place, a folder, a file or a photo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// Unique in a listing, and the thumbnail cache's key: the same device, ref, modified and size are the same bytes.
    pub key: String,
    pub name: String,
    /// A place's ID. Places open; they can't be downloaded.
    pub place: Option<String>,
    pub available: bool,
    pub folder: bool,
    /// The phone's reference to it, sent back as it came.
    pub reference: Option<Value>,
    pub size: Option<u64>,
    pub modified: Option<i64>,
    pub taken: Option<i64>,
    pub mime: String,
    pub duration_ms: Option<i64>,
    pub location: String,
    pub thumb: bool,
}

impl Item {
    /// When it was taken, else changed: the order photos come in.
    pub fn at(&self) -> Option<i64> {
        self.taken.or(self.modified).filter(|t| *t > 0)
    }

    pub fn icon(&self) -> &'static str {
        if self.place.is_some() {
            "drive-harddisk-symbolic"
        } else if self.folder {
            "folder-symbolic"
        } else {
            match self.mime.split('/').next() {
                Some("image") => "image-x-generic-symbolic",
                Some("video") => "video-x-generic-symbolic",
                Some("audio") => "audio-x-generic-symbolic",
                _ => "text-x-generic-symbolic",
            }
        }
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn size(v: &Value) -> Option<u64> {
    v.as_i64().and_then(|n| u64::try_from(n).ok())
}

fn key(device: &str, reference: &Value, modified: Option<i64>, size: Option<u64>) -> String {
    format!("{device}|{reference}|{}|{}", modified.unwrap_or(0), size.unwrap_or(0))
}

/// The places of a `places` event; `size` is the free space.
pub fn places(d: &Value) -> Vec<Item> {
    d["places"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p["placeId"].as_str()?.to_string();
            let label = p["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(t("phone_files.place")).to_string();
            Some(Item { key: format!("place|{id}"), name: label, place: Some(id), available: p["available"].as_bool() == Some(true), folder: true, size: size(&p["freeBytes"]).filter(|n| *n > 0), ..Default::default() })
        })
        .collect()
}

/// The entries of a `list` event.
pub fn entries(device: &str, d: &Value) -> Vec<Item> {
    let (place, path) = (text(&d["placeId"]), text(&d["path"]));
    d["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let name = e["name"].as_str()?.to_string();
            let reference = json!({"placeId": place, "path": path, "name": name});
            let (bytes, modified) = (size(&e["size"]), e["modified"].as_i64());
            Some(Item {
                key: key(device, &reference, modified, bytes),
                name,
                available: true,
                folder: e["dir"].as_bool() == Some(true),
                reference: Some(reference),
                size: bytes,
                modified,
                mime: text(&e["mimeType"]),
                thumb: e["thumb"].as_bool() == Some(true),
                ..Default::default()
            })
        })
        .collect()
}

/// The items of a `media` event.
pub fn media(device: &str, d: &Value) -> Vec<Item> {
    d["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let name = m["name"].as_str()?.to_string();
            let reference = m.get("ref").filter(|r| r.is_object())?.clone();
            let (bytes, modified) = (size(&m["size"]), m["modified"].as_i64());
            Some(Item {
                key: key(device, &reference, modified, bytes),
                name,
                available: true,
                reference: Some(reference),
                size: bytes,
                modified,
                taken: m["taken"].as_i64(),
                mime: text(&m["mimeType"]),
                duration_ms: m["durationMs"].as_i64().filter(|n| *n > 0),
                location: text(&m["location"]),
                thumb: m["thumb"].as_bool() == Some(true),
                ..Default::default()
            })
        })
        .collect()
}

// ---- Where the person is ----

/// A step of the way back up: its name and the path below the place ("" is the place itself); None is the list of places.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub title: String,
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub section: Section,
    /// The place being browsed: (ID, label). None is the list of places.
    pub place: Option<(String, String)>,
    pub path: String,
    pub sort: Sort,
    pub descending: bool,
    /// Where the next page starts; None when everything is listed.
    pub cursor: Option<String>,
    /// The listing asked for and not answered yet.
    pub request: Option<String>,
    /// The phone lets other devices change files in this folder; None until it answers.
    pub writable: Option<bool>,
}

impl Page {
    /// Inside a place (not the list of places).
    pub fn in_place(&self) -> bool {
        self.section == Section::Folders && self.place.is_some()
    }

    pub fn can_upload(&self) -> bool {
        self.in_place() && self.writable == Some(true)
    }

    fn moved(&mut self) {
        self.cursor = None;
        self.writable = None;
    }

    pub fn set_section(&mut self, section: Section) {
        self.section = section;
        self.moved();
    }

    /// Opens a place or a folder; false for a file.
    pub fn open(&mut self, item: &Item) -> bool {
        if let Some(id) = &item.place {
            self.place = Some((id.clone(), item.name.clone()));
            self.path.clear();
        } else if item.folder && self.in_place() {
            if !self.path.is_empty() {
                self.path.push('/');
            }
            self.path.push_str(&item.name);
        } else {
            return false;
        }
        self.moved();
        true
    }

    /// One level up: the parent folder, then the list of places. Gives the name of what was left.
    pub fn up(&mut self) -> Option<String> {
        if !self.in_place() {
            return None;
        }
        let left = if self.path.is_empty() {
            self.place.take().map(|(_, label)| label)
        } else {
            let at = self.path.rfind('/');
            let name = self.path[at.map_or(0, |i| i + 1)..].to_string();
            self.path.truncate(at.unwrap_or(0));
            Some(name)
        };
        self.moved();
        left
    }

    pub fn go(&mut self, crumb: &Crumb) {
        match &crumb.path {
            Some(path) => self.path = path.clone(),
            None => {
                self.place = None;
                self.path.clear();
            }
        }
        self.moved();
    }

    pub fn crumbs(&self) -> Vec<Crumb> {
        let Some((_, label)) = self.place.as_ref().filter(|_| self.in_place()) else { return vec![] };
        let mut out = vec![Crumb { title: t("phone_files.places").into(), path: None }, Crumb { title: label.clone(), path: Some(String::new()) }];
        let mut walked = String::new();
        for part in self.path.split('/').filter(|p| !p.is_empty()) {
            if !walked.is_empty() {
                walked.push('/');
            }
            walked.push_str(part);
            out.push(Crumb { title: part.into(), path: Some(walked.clone()) });
        }
        out
    }

    /// The command that lists this place, folder or section; with `more`, the next page of it.
    pub fn command(&self, more: bool) -> Value {
        let mut c = match (self.section.kind(), &self.place) {
            (Some(kind), _) => json!({"op": "media", "kind": kind}),
            (None, None) => return json!({"op": "places"}),
            (None, Some((id, _))) => json!({"op": "list", "placeId": id, "path": self.path, "sort": self.sort.key(), "descending": self.descending}),
        };
        if let Some(cursor) = self.cursor.as_ref().filter(|_| more) {
            c["cursor"] = json!(cursor);
        }
        c
    }
}

// ---- Thumbnails in memory ----

/// Decoded thumbnails, least recently used out first once they pass `limit` bytes.
pub struct Cache<T> {
    map: HashMap<String, (T, usize, u64)>,
    bytes: usize,
    limit: usize,
    tick: u64,
}

impl<T: Clone> Cache<T> {
    pub fn new(limit: usize) -> Cache<T> {
        Cache { map: HashMap::new(), bytes: 0, limit, tick: 0 }
    }

    pub fn has(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    pub fn get(&mut self, key: &str) -> Option<T> {
        self.tick += 1;
        let entry = self.map.get_mut(key)?;
        entry.2 = self.tick;
        Some(entry.0.clone())
    }

    pub fn put(&mut self, key: &str, value: T, bytes: usize) {
        self.tick += 1;
        if let Some((_, old, _)) = self.map.insert(key.to_string(), (value, bytes, self.tick)) {
            self.bytes -= old;
        }
        self.bytes += bytes;
        while self.bytes > self.limit && self.map.len() > 1 {
            let Some(oldest) = self.map.iter().min_by_key(|(_, e)| e.2).map(|(k, _)| k.clone()) else { return };
            if let Some((_, size, _)) = self.map.remove(&oldest) {
                self.bytes -= size;
            }
        }
    }
}

// ---- Transfers ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    /// Files and folders from the phone.
    Download,
    /// Files into the folder being browsed.
    Upload,
    /// A whole folder to a device, which decides where it lands.
    SendFolder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    /// Waits here for another transfer in its direction: a phone takes one at a time (`busy` otherwise).
    Queued,
    Running,
    /// Cut off: it goes on by itself when the device is back, and nothing waits behind it.
    Paused,
    Done,
    /// Some of it arrived.
    Partial,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub key: u64,
    pub device: String,
    pub kind: JobKind,
    /// The session client's ID, once it started.
    pub id: Option<String>,
    pub title: String,
    pub command: Value,
    pub state: JobState,
    /// The line below the title: how far it is, or how it ended.
    pub detail: String,
    /// The same in a word or two for Activity, whose progress bar says the rest.
    pub short: String,
    pub progress: (u64, u64),
    pub saved: Vec<PathBuf>,
    /// A folder the phone sent on its own.
    pub pushed: bool,
    /// Where an upload goes: (place ID, path).
    pub destination: Option<(String, String)>,
}

impl Job {
    pub fn active(&self) -> bool {
        matches!(self.state, JobState::Queued | JobState::Running | JobState::Paused)
    }

    /// Try again is offered: a download goes on when the phone sends it again.
    pub fn can_retry(&self) -> bool {
        self.state == JobState::Paused && !self.download()
    }

    pub fn download(&self) -> bool {
        self.kind == JobKind::Download
    }

    fn end(&mut self, state: JobState, detail: String) {
        self.state = state;
        self.short = match state {
            JobState::Done if self.download() => t("activity.saved").into(),
            JobState::Done => String::new(),
            _ => detail.clone(),
        };
        self.detail = detail;
    }

    /// It could not go on: `code` is the protocol's.
    pub fn fail(&mut self, code: &str, phone: &str) {
        if code == "cancelled" {
            return self.end(JobState::Cancelled, t("phone_files.job.cancelled").into());
        }
        let detail = match (self.kind, code) {
            (_, "expired") => t("file.expired").into(),
            (JobKind::SendFolder, "feature_off") => tf("phone_files.folder.off", &[phone]),
            (JobKind::SendFolder, "invalid" | "unreadable" | "not_found") => t("phone_files.folder.unreadable").into(),
            (JobKind::SendFolder, "timeout" | "declined" | "policy") => tf("phone_files.folder.not_accepted", &[phone]),
            (JobKind::Upload, "invalid" | "unreadable") => t("phone_files.upload.unreadable").into(),
            _ => problem(code, phone),
        };
        self.end(JobState::Failed, detail);
    }

    fn update(&mut self, d: &Value, phone: &str) {
        let n = |k: &str| d[k].as_u64().unwrap_or(0);
        let (files, done, bytes, total) = (n("files"), n("filesDone"), n("bytes"), n("total"));
        if total > 0 {
            self.progress = (bytes.min(total), total);
        }
        if let Some(saved) = d["saved"].as_array() {
            self.saved = saved.iter().filter_map(Value::as_str).map(PathBuf::from).collect();
        }
        let mut say = |detail: String, short: &str| {
            self.state = JobState::Running;
            self.detail = detail;
            self.short = short.into();
        };
        match d["state"].as_str().unwrap_or("") {
            "paused" => {
                self.state = JobState::Paused;
                self.detail = t("file.waiting").into();
                self.short = self.detail.clone();
            }
            // Until something moves: how much was there already.
            "receiving" | "sending" if n("already") > 0 && bytes == n("already") => {
                let text = tf("file.continuing", &[&bytes_text(bytes)]);
                say(text.clone(), &text);
            }
            "queued" => say(t("phone_files.job.queued").into(), t("phone_files.job.queued")),
            "hashing" | "started" => say(t("phone_files.job.hashing").into(), t("phone_files.job.hashing")),
            "offered" | "waiting" => say(tf("phone_files.job.waiting", &[phone]), t("phone_files.job.queued")),
            state @ ("receiving" | "sending") => {
                let sizes = tf("activity.progress", &[&bytes_text(bytes), &bytes_text(total)]);
                let detail = if files > 1 { tf("phone_files.job.files", &[&done.to_string(), &files.to_string(), &sizes]) } else { sizes };
                say(detail, if state == "receiving" { t("activity.receiving") } else { t("activity.sending") });
            }
            "finishing" => say(t("phone_files.job.finishing").into(), t("phone_files.job.finishing")),
            "done" => self.end(JobState::Done, t("phone_files.job.done").into()),
            "incomplete" => {
                let failed = n("failed").max(d["result"]["failedCount"].as_u64().unwrap_or(0));
                let state = if done == 0 { JobState::Failed } else { JobState::Partial };
                self.end(state, if d["error"] == "expired" { t("file.expired").into() } else if failed > 0 { tf("phone_files.job.some_failed", &[&failed.to_string()]) } else { t("phone_files.job.stopped").into() });
            }
            "cancelled" => self.fail("cancelled", phone),
            _ => self.fail(d["error"].as_str().unwrap_or(""), phone),
        }
    }
}

#[derive(Default)]
pub struct Jobs {
    list: Vec<Job>,
    next: u64,
}

impl Jobs {
    pub fn add(&mut self, device: &str, kind: JobKind, title: String, command: Value) -> u64 {
        self.next += 1;
        let destination = (kind == JobKind::Upload).then(|| (text(&command["placeId"]), text(&command["path"])));
        self.list.push(Job {
            key: self.next,
            device: device.into(),
            kind,
            id: None,
            title,
            command,
            state: JobState::Queued,
            detail: t("phone_files.job.queued").into(),
            short: t("phone_files.job.queued").into(),
            progress: (0, 0),
            saved: vec![],
            pushed: false,
            destination,
        });
        self.next
    }

    pub fn get(&self, key: u64) -> Option<&Job> {
        self.list.iter().find(|j| j.key == key)
    }

    pub fn get_mut(&mut self, key: u64) -> Option<&mut Job> {
        self.list.iter_mut().find(|j| j.key == key)
    }

    /// Newest first.
    pub fn newest(&self) -> impl Iterator<Item = &Job> {
        self.list.iter().rev()
    }

    pub fn remove(&mut self, key: u64) {
        self.list.retain(|j| j.key != key);
    }

    /// The next job that may start: the oldest waiting one with nothing running in its direction on its device. A whole
    /// folder starts at once, because the session client queues those itself.
    pub fn startable(&self) -> Option<u64> {
        let running = |w: &Job| self.list.iter().any(|j| j.state == JobState::Running && j.device == w.device && j.download() == w.download());
        self.list.iter().find(|j| j.state == JobState::Queued && (j.kind == JobKind::SendFolder || !running(j))).map(|j| j.key)
    }

    pub fn started(&mut self, key: u64, id: &str) {
        if let Some(j) = self.get_mut(key) {
            j.id = Some(id.into());
            j.state = JobState::Running;
        }
    }

    /// A `download` or `upload` event. Gives the job it belongs to; a folder the phone sends on its own becomes one.
    pub fn apply(&mut self, device: &str, download: bool, d: &Value, phone: &str) -> Option<u64> {
        let id = d[if download { "requestId" } else { "uploadId" }].as_str()?;
        let known = self.list.iter().find(|j| j.device == device && j.download() == download && j.id.as_deref() == Some(id)).map(|j| (j.key, j.active()));
        let key = match known {
            Some((_, false)) => return None,
            Some((key, true)) => key,
            // Also one the last run left: it waits to go on.
            None if (download && d["pushed"].as_bool() == Some(true)) || d["state"] == "paused" => {
                let kind = match (download, d["destination"].is_object()) {
                    (true, _) => JobKind::Download,
                    (false, true) => JobKind::Upload,
                    (false, false) => JobKind::SendFolder,
                };
                let unnamed = || if kind == JobKind::Upload { tf("phone_files.items", &[&d["files"].as_u64().unwrap_or(0).to_string()]) } else { t("phone_files.folder").to_string() };
                let title = d["rootName"].as_str().filter(|n| !n.is_empty()).map_or_else(unnamed, str::to_string);
                let command = if d["destination"].is_object() { d["destination"].clone() } else { Value::Null };
                let key = self.add(device, kind, title, command);
                self.started(key, id);
                self.get_mut(key)?.pushed = d["pushed"].as_bool() == Some(true);
                key
            }
            None => return None,
        };
        self.get_mut(key)?.update(d, phone);
        Some(key)
    }
}

/// What a protocol error code means, in plain words (the Mac's and Windows').
pub fn problem(code: &str, phone: &str) -> String {
    match code {
        "not_connected" => tf("phone_files.problem.not_connected", &[phone]),
        "timeout" => tf("phone_files.problem.timeout", &[phone]),
        "interrupted" => tf("phone_files.problem.interrupted", &[phone]),
        "read_only" => tf("phone_files.problem.read_only", &[phone]),
        "not_found" => tf("phone_files.problem.not_found", &[phone]),
        "place_unavailable" => tf("phone_files.problem.place", &[phone]),
        "busy" => tf("phone_files.problem.busy", &[phone]),
        "insufficient_space" => t("phone_files.problem.space").into(),
        "limit_exceeded" => t("phone_files.problem.limit").into(),
        "policy" | "feature_off" => tf("phone_files.problem.policy", &[phone]),
        "no_folder" => t("phone_files.problem.no_folder").into(),
        _ => tf("phone_files.problem.other", &[phone]),
    }
}

fn bytes_text(bytes: u64) -> String {
    crate::ui::widgets::size(bytes)
}

/// "0:42", "12:05", "1:02:03".
pub fn duration(ms: i64) -> String {
    let s = (ms + 500) / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_open_and_go_back_up_and_lists_continue_from_the_cursor() {
        let mut p = Page::default();
        assert_eq!(p.command(false), json!({"op": "places"}));
        assert!(p.open(&Item { name: "Phone".into(), place: Some("default".into()), folder: true, ..Default::default() }));
        for name in ["DCIM", "Camera"] {
            assert!(p.open(&Item { name: name.into(), folder: true, ..Default::default() }));
        }
        assert!(!p.open(&Item { name: "a.jpg".into(), ..Default::default() }), "a file opens nothing");
        assert_eq!(p.path, "DCIM/Camera");
        p.cursor = Some("c2".into());
        assert_eq!(p.command(true)["cursor"], "c2");
        assert!(p.command(false).get("cursor").is_none());
        let crumbs = p.crumbs();
        assert_eq!(crumbs.iter().map(|c| c.path.as_deref()).collect::<Vec<_>>(), [None, Some(""), Some("DCIM"), Some("DCIM/Camera")]);
        p.writable = Some(true);
        assert_eq!(p.up().as_deref(), Some("Camera"));
        assert_eq!((p.path.as_str(), p.cursor.clone(), p.can_upload()), ("DCIM", None, false), "nothing is kept from the folder left");
        p.go(&crumbs[1]);
        assert_eq!(p.up().as_deref(), Some("Phone"));
        assert!(!p.in_place());
        p.set_section(Section::Documents);
        assert_eq!(p.command(false), json!({"op": "media", "kind": "files"}));
    }

    #[test]
    fn listings_give_items_the_phone_can_find_again() {
        let list = entries("p1", &json!({"placeId": "default", "path": "A", "entries": [
            {"name": "B", "dir": true, "size": null, "modified": 5}, {"name": "c.png", "dir": false, "size": 9, "modified": 7, "mimeType": "image/png", "thumb": true}]}));
        assert!(list[0].folder && !list[1].folder && list[1].thumb);
        assert_eq!(list[1].reference, Some(json!({"placeId": "default", "path": "A", "name": "c.png"})));
        let photos = media("p1", &json!({"items": [{"ref": {"mediaId": "4"}, "name": "x.mp4", "taken": 10, "modified": 20, "durationMs": 62000}, {"name": "no ref"}]}));
        assert_eq!(photos.len(), 1);
        assert_eq!((photos[0].at(), duration(photos[0].duration_ms.unwrap())), (Some(10), "1:02".to_string()));
        assert_ne!(photos[0].key, media("p2", &json!({"items": [{"ref": {"mediaId": "4"}, "name": "x.mp4", "modified": 20}]}))[0].key, "two phones never share a thumbnail");
    }

    #[test]
    fn the_thumbnail_cache_stays_within_its_limit() {
        let mut c = Cache::new(100);
        c.put("a", 1, 40);
        c.put("b", 2, 40);
        assert_eq!(c.get("a"), Some(1));
        c.put("c", 3, 40);
        assert!(c.has("a") && !c.has("b") && c.has("c"), "the least recently used goes");
        c.put("a", 4, 60);
        assert_eq!((c.get("a"), c.bytes), (Some(4), 100));
    }

    #[test]
    fn transfers_wait_their_turn_and_say_how_they_ended() {
        let mut jobs = Jobs::default();
        let a = jobs.add("p1", JobKind::Download, "a".into(), json!({}));
        let b = jobs.add("p1", JobKind::Download, "b".into(), json!({}));
        let up = jobs.add("p1", JobKind::Upload, "c".into(), json!({"placeId": "default", "path": "A"}));
        assert_eq!(jobs.startable(), Some(a));
        jobs.started(a, "r1");
        assert_eq!(jobs.startable(), Some(up), "the other direction does not wait");
        jobs.started(up, "u1");
        assert_eq!(jobs.startable(), None);
        jobs.apply("p1", true, &json!({"requestId": "r1", "state": "receiving", "files": 2, "filesDone": 1, "bytes": 5, "total": 10}), "Pixel");
        assert_eq!(jobs.get(a).unwrap().progress, (5, 10));
        assert_eq!(jobs.apply("p1", true, &json!({"requestId": "r1", "state": "incomplete", "filesDone": 1, "failed": 1, "saved": ["/tmp/a"]}), "Pixel"), Some(a));
        assert_eq!((jobs.get(a).unwrap().state, jobs.get(a).unwrap().saved.len()), (JobState::Partial, 1));
        assert_eq!(jobs.startable(), Some(b));
        assert_eq!(jobs.apply("p1", false, &json!({"uploadId": "u1", "state": "failed", "error": "cancelled"}), "Pixel"), Some(up));
        assert_eq!(jobs.get(up).unwrap().state, JobState::Cancelled);
        // A folder the phone sends on its own appears; an answer nobody asked for does not.
        let pushed = jobs.apply("p1", true, &json!({"requestId": "f1", "pushed": true, "state": "receiving", "rootName": "Trip"}), "Pixel").unwrap();
        assert!(jobs.get(pushed).unwrap().pushed);
        assert_eq!(jobs.apply("p1", true, &json!({"requestId": "zz", "state": "receiving"}), "Pixel"), None);
    }

    #[test]
    fn a_cut_off_folder_waits_blocks_nothing_and_comes_back_after_a_restart() {
        let mut jobs = Jobs::default();
        let up = jobs.add("p1", JobKind::Upload, "a".into(), json!({"placeId": "default", "path": "A"}));
        jobs.started(up, "u1");
        let next = jobs.add("p1", JobKind::Upload, "b".into(), json!({"placeId": "default", "path": "A"}));
        assert_eq!(jobs.startable(), None);
        jobs.apply("p1", false, &json!({"uploadId": "u1", "state": "paused", "error": "interrupted"}), "Pixel");
        let paused = jobs.get(up).unwrap();
        assert!(paused.active() && paused.can_retry(), "not the end: Try again and Cancel");
        assert_eq!(jobs.startable(), Some(next));
        jobs.apply("p1", false, &json!({"uploadId": "u1", "state": "sending", "files": 1, "bytes": 2048, "already": 2048, "total": 4096}), "Pixel");
        assert_eq!((jobs.get(up).unwrap().state, jobs.get(up).unwrap().detail.clone()), (JobState::Running, tf("file.continuing", &[&bytes_text(2048)])));
        // After a restart the session client says what the last run left.
        let folder = jobs.apply("p1", false, &json!({"uploadId": "u9", "state": "paused", "rootName": "Trip", "destination": null}), "Pixel").unwrap();
        assert_eq!((jobs.get(folder).unwrap().kind, jobs.get(folder).unwrap().title.as_str()), (JobKind::SendFolder, "Trip"));
        jobs.apply("p1", false, &json!({"uploadId": "u9", "state": "failed", "error": "expired"}), "Pixel");
        assert_eq!(jobs.get(folder).unwrap().detail, t("file.expired"));
    }
}
