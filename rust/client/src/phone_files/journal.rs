//! What survives of a folder transfer when the connection drops or the app restarts (docs/file-resume.md, "Folders"), in
//! the host's private storage: names, paths, sizes, change times, hashes and progress, never contents.
//!
//! - `folder-receives`: one header per folder coming in, written when it is accepted.
//! - `folder-receive-<id>`: which entries are done, and folders that landed under another name. Written before each
//!   `files.complete.ack`, so a finished file is never asked for again. The interrupted file's partial has its record with
//!   the single files' (resume.rs, `Record::folder`).
//! - `folder-sends`: one header per folder going out.
//! - `folder-send-<id>`: its manifest and where each file is on this computer, written before each offer.
//!
//! All of it is checked again when it is read: a name or path from here passes the rules a new one does.

use crate::client::{now_ms, Inner};
use crate::crypto::{is_uuid, unb64};
use crate::folders::{self, Entry};
use crate::resume::LIFETIME_MS;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

const RECEIVES: &str = "folder-receives";
const SENDS: &str = "folder-sends";
/// More folders than this at once are received and sent as before, without a journal.
const MAX_FOLDERS: usize = 64;

/// One writer at a time per process, so an older snapshot of the same key never lands on a newer one.
static WRITING: Mutex<()> = Mutex::new(());

pub(super) fn expired(at: u64, now: u64) -> bool {
    now >= at.saturating_add(LIFETIME_MS) || at > now.saturating_add(LIFETIME_MS)
}

/// A folder coming in, as it was accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Incoming {
    pub id: String,
    pub peer: String,
    /// The download it answers.
    pub request: Option<String>,
    pub into: bool,
    /// Where it lands, and its own folder there (the same with `into`).
    pub folder: PathBuf,
    pub root: PathBuf,
    pub root_name: String,
    pub choice: String,
    pub manifest: String,
    pub layout: String,
    /// `into`: top-level names that were taken, and what those entries are called here.
    pub top_names: HashMap<String, String>,
    pub files: usize,
    pub folders: usize,
    pub total: u64,
    pub accepted: u64,
    // Its own key, `folder-receive-<id>`.
    pub done: HashSet<usize>,
    /// Folders whose path below the root differs from the manifest's.
    pub dirs: HashMap<usize, String>,
    pub done_files: usize,
    pub done_bytes: u64,
    pub updated: u64,
}

/// A path below the root as this journal keeps it, always with `/`: plain names only, never a way out of the folder.
pub(super) fn relative(rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || !folders::is_existing_path(rel) || (cfg!(windows) && rel.contains(['\\', ':'])) {
        return None;
    }
    let path = PathBuf::from(rel);
    path.components().all(|c| matches!(c, Component::Normal(_))).then_some(path)
}

/// `rel` below `root` when every step on the way is a folder and none is a link.
pub(super) fn existing_dir(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut at = root.to_path_buf();
    for c in relative(rel)?.components() {
        at.push(c);
        if !std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) {
            return None;
        }
    }
    Some(at)
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn number(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn uuid(v: &Value, key: &str) -> Option<String> {
    text(v, key).filter(|t| is_uuid(t)).map(|t| t.to_ascii_lowercase())
}

fn hash(v: &Value, key: &str) -> Option<String> {
    text(v, key).filter(|h| unb64(h).is_some_and(|b| b.len() == 32))
}

fn absolute(v: &Value, key: &str) -> Option<PathBuf> {
    text(v, key).map(PathBuf::from).filter(|p| p.is_absolute())
}

impl Incoming {
    fn header(&self) -> Value {
        json!({
            "id": self.id, "peer": self.peer, "request": self.request, "into": self.into, "folder": self.folder.to_string_lossy(),
            "root": self.root.to_string_lossy(), "rootName": self.root_name, "choice": self.choice, "manifest": self.manifest,
            "layout": self.layout, "topNames": self.top_names, "files": self.files, "folders": self.folders, "total": self.total,
            "accepted": self.accepted,
        })
    }

    fn progress(&self) -> Value {
        let dirs: Map<String, Value> = self.dirs.iter().map(|(i, p)| (i.to_string(), json!(p))).collect();
        json!({
            "version": 1, "done": folders::bitmap(self.files + self.folders, |i| self.done.contains(&i)), "dirs": dirs,
            "files": self.done_files, "bytes": self.done_bytes, "updated": self.updated,
        })
    }

    /// A header read back, or None when anything in it is out of place.
    pub(super) fn from_json(v: &Value) -> Option<Incoming> {
        let into = v.get("into").and_then(Value::as_bool)?;
        let (folder, root, root_name) = (absolute(v, "folder")?, absolute(v, "root")?, text(v, "rootName")?);
        // The folder's own root is the folder it lands in, or exactly one name below it.
        let own = if into { root == folder } else { folders::is_existing_name(&root_name) && root == folder.join(&root_name) };
        let (files, dirs) = (number(v, "files")? as usize, number(v, "folders")? as usize);
        if !own || files > folders::MAX_FILES || dirs > folders::MAX_FOLDERS {
            return None;
        }
        let mut top_names = HashMap::new();
        for (from, to) in v.get("topNames").and_then(Value::as_object)? {
            let to = to.as_str().filter(|n| folders::is_existing_name(n) && relative(n).is_some())?;
            top_names.insert(from.clone(), to.to_string());
        }
        let accepted = number(v, "accepted")?;
        Some(Incoming {
            id: uuid(v, "id")?,
            peer: uuid(v, "peer")?,
            request: uuid(v, "request"),
            into,
            folder,
            root,
            root_name,
            choice: text(v, "choice").filter(|c| matches!(c.as_str(), "none" | "new_folder"))?,
            manifest: hash(v, "manifest")?,
            layout: hash(v, "layout")?,
            top_names,
            files,
            folders: dirs,
            total: number(v, "total")?,
            accepted,
            done: HashSet::new(),
            dirs: HashMap::new(),
            done_files: 0,
            done_bytes: 0,
            updated: accepted,
        })
    }

    /// Its progress read back. One that cannot be read counts as nothing done.
    pub(super) fn read_progress(&mut self, v: &Value) {
        if number(v, "version") != Some(1) {
            return;
        }
        let size = self.files + self.folders;
        let Some(done) = text(v, "done").and_then(|d| folders::parse_bitmap(&d, size)) else { return };
        self.done = done;
        for (i, p) in v.get("dirs").and_then(Value::as_object).into_iter().flatten() {
            if let (Ok(i), Some(p)) = (i.parse::<usize>(), p.as_str().filter(|p| relative(p).is_some())) {
                self.dirs.insert(i, p.to_string());
            }
        }
        self.done_files = (number(v, "files").unwrap_or(0) as usize).min(self.files);
        self.done_bytes = number(v, "bytes").unwrap_or(0).min(self.total);
        self.updated = number(v, "updated").unwrap_or(0).max(self.accepted);
    }
}

/// A folder going out.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Outgoing {
    pub id: String,
    pub peer: String,
    pub root_name: String,
    pub into: bool,
    pub destination: Option<(String, String)>,
    pub request: Option<String>,
    pub skipped: Option<Value>,
    /// The folder on this computer, for one that was not read yet.
    pub origin: Option<PathBuf>,
    /// The other device accepted it, so it may be resumed there. Until then it is offered as new.
    pub accepted: bool,
    pub updated: u64,
}

impl Outgoing {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "peer": self.peer, "rootName": self.root_name, "into": self.into, "request": self.request, "skipped": self.skipped,
            "destination": self.destination.as_ref().map(|(place, path)| json!({"placeId": place, "path": path})),
            "origin": self.origin.as_ref().map(|p| p.to_string_lossy()), "accepted": self.accepted, "updated": self.updated,
        })
    }

    pub(super) fn from_json(v: &Value) -> Option<Outgoing> {
        let destination = match v.get("destination").filter(|d| !d.is_null()) {
            Some(d) => Some((text(d, "placeId").filter(|p| super::is_place_id(p))?, text(d, "path").filter(|p| folders::is_existing_path(p))?)),
            None => None,
        };
        Some(Outgoing {
            id: uuid(v, "id")?,
            peer: uuid(v, "peer")?,
            root_name: text(v, "rootName").filter(|n| n.is_empty() || folders::is_portable(n))?,
            into: v.get("into").and_then(Value::as_bool)?,
            destination,
            request: uuid(v, "request"),
            skipped: v.get("skipped").filter(|s| s.is_object()).cloned(),
            origin: absolute(v, "origin"),
            accepted: v.get("accepted").and_then(Value::as_bool)?,
            updated: number(v, "updated")?,
        })
    }
}

/// An outgoing folder's manifest with the file behind each entry.
pub(super) type Manifest = Vec<(Entry, Option<PathBuf>)>;

fn manifest_json(list: &Manifest) -> Value {
    let entries: Vec<Value> = list
        .iter()
        .map(|(e, p)| match p {
            None => json!([e.path]),
            Some(p) => json!([e.path, e.size, e.sha256, e.modified, p.to_string_lossy()]),
        })
        .collect();
    json!({"version": 1, "entries": entries})
}

pub(super) fn manifest_from_json(v: &Value) -> Option<Manifest> {
    if number(v, "version") != Some(1) {
        return None;
    }
    v.get("entries")?
        .as_array()?
        .iter()
        .map(|e| {
            let e = e.as_array()?;
            let path = e.first()?.as_str().filter(|p| folders::is_manifest_path(p))?.to_string();
            if e.len() == 1 {
                return Some((Entry { dir: true, path, size: 0, sha256: String::new(), modified: None }, None));
            }
            let sha256 = e.get(2)?.as_str().filter(|h| unb64(h).is_some_and(|b| b.len() == 32))?.to_string();
            let source = PathBuf::from(e.get(4)?.as_str()?);
            Some((Entry { dir: false, path, size: e.get(1)?.as_u64()?, sha256, modified: e.get(3)?.as_i64() }, Some(source).filter(|p| p.is_absolute())))
        })
        .collect()
}

/// Every folder this device can go on with.
#[derive(Default)]
pub(super) struct Journals {
    pub incoming: HashMap<String, Incoming>,
    pub outgoing: HashMap<String, Outgoing>,
}

fn read(inner: &Inner, key: &str) -> Option<Value> {
    serde_json::from_slice(&inner.storage.load(key).ok()??).ok()
}

fn write(inner: &Inner, key: &str, value: impl FnOnce() -> Option<Value>) {
    if inner.manual {
        return;
    }
    let _one = WRITING.lock().unwrap();
    let _ = match value() {
        Some(v) => inner.storage.store(key, v.to_string().as_bytes()),
        None => inner.storage.remove(key),
    };
}

fn journals<R>(inner: &Inner, f: impl FnOnce(&mut Journals) -> R) -> R {
    f(&mut inner.phone.files.lock().unwrap().journals)
}

fn write_receives(inner: &Inner) {
    write(inner, RECEIVES, || Some(json!({"version": 1, "folders": journals(inner, |j| j.incoming.values().map(Incoming::header).collect::<Vec<_>>())})));
}

fn write_sends(inner: &Inner) {
    write(inner, SENDS, || Some(json!({"version": 1, "folders": journals(inner, |j| j.outgoing.values().map(Outgoing::to_json).collect::<Vec<_>>())})));
}

/// The folder was accepted: from here it goes on after an interruption. False when it cannot be kept.
pub(super) fn accepted(inner: &Inner, folder: Incoming) -> bool {
    let id = folder.id.clone();
    let kept = !inner.manual
        && journals(inner, |j| {
            let room = j.incoming.len() < MAX_FOLDERS || j.incoming.contains_key(&id);
            if room {
                j.incoming.insert(id.clone(), folder);
            }
            room
        });
    if kept {
        write_receives(inner);
        progressed(inner, &id, |_| {});
    }
    kept
}

/// Something of it arrived: on disk before the other device hears so.
pub(super) fn progressed(inner: &Inner, id: &str, change: impl FnOnce(&mut Incoming)) {
    let known = journals(inner, |j| {
        j.incoming.get_mut(id).map(|f| {
            change(f);
            f.updated = now_ms();
        })
    });
    if known.is_some() {
        write(inner, &format!("folder-receive-{id}"), || journals(inner, |j| j.incoming.get(id).map(Incoming::progress)));
    }
}

/// A folder coming in ended for good: its journal goes, and so does what is left of its interrupted file.
pub(super) fn receive_ended(inner: &Inner, id: &str) {
    if journals(inner, |j| j.incoming.remove(id)).is_some() {
        write_receives(inner);
        write(inner, &format!("folder-receive-{id}"), || None);
    }
    drop_partials(inner, |_, folder| folder == id);
}

pub(super) fn drop_partials(inner: &Inner, gone: impl Fn(&str, &str) -> bool) {
    let mut store = inner.resume.lock().unwrap();
    let parts = store.drop_folders(gone);
    if !parts.is_empty() {
        inner.partials_changed(&store, parts);
    }
}

/// Writes an outgoing folder's header, and its manifest when there is one now.
pub(super) fn save_send(inner: &Inner, folder: Outgoing, manifest: Option<&Manifest>) {
    let id = folder.id.clone();
    let kept = !inner.manual
        && journals(inner, |j| {
            let room = j.outgoing.len() < MAX_FOLDERS || j.outgoing.contains_key(&id);
            if room {
                j.outgoing.insert(id.clone(), folder);
            }
            room
        });
    if !kept {
        return;
    }
    if let Some(m) = manifest {
        write(inner, &format!("folder-send-{id}"), || Some(manifest_json(m)));
    }
    write_sends(inner);
}

pub(super) fn send_ended(inner: &Inner, id: &str) {
    if journals(inner, |j| j.outgoing.remove(id)).is_some() {
        write_sends(inner);
        write(inner, &format!("folder-send-{id}"), || None);
    }
}

/// At start: what the last run left, less what is too old, damaged or from a device no longer trusted. Outgoing folders
/// come with their manifest, or without one when they had not been read yet.
pub(super) fn load(inner: &Inner) -> (Vec<Incoming>, Vec<(Outgoing, Manifest)>) {
    let list = |key: &str| {
        read(inner, key).filter(|v| number(v, "version") == Some(1)).and_then(|v| v.get("folders").and_then(Value::as_array).cloned()).unwrap_or_default()
    };
    let known = |peer: &str| inner.trust.lock().unwrap().get(peer).is_some();
    let now = now_ms();
    // A long file keeps its folder alive through its own record.
    let grew: HashMap<String, u64> = inner.resume.lock().unwrap().records().iter().filter_map(|r| Some((r.folder.clone()?, r.updated))).collect();
    let (mut incoming, mut outgoing) = (Vec::new(), Vec::new());
    for v in list(RECEIVES) {
        let id = uuid(&v, "id");
        let kept = Incoming::from_json(&v).map(|mut f| {
            if let Some(p) = read(inner, &format!("folder-receive-{}", f.id)) {
                f.read_progress(&p);
            }
            f.updated = f.updated.max(grew.get(&f.id).copied().unwrap_or(0));
            f
        });
        match kept.filter(|f| known(&f.peer) && !expired(f.updated, now)) {
            Some(f) => incoming.push(f),
            None => id.iter().for_each(|id| write(inner, &format!("folder-receive-{id}"), || None)),
        }
    }
    for v in list(SENDS) {
        let id = uuid(&v, "id");
        let kept = Outgoing::from_json(&v).filter(|f| known(&f.peer) && !expired(f.updated, now)).and_then(|f| {
            let manifest = read(inner, &format!("folder-send-{}", f.id)).and_then(|m| manifest_from_json(&m)).unwrap_or_default();
            // Nothing to go on from: neither read, nor a folder to read again.
            (!manifest.is_empty() || f.origin.is_some()).then_some((f, manifest))
        });
        match kept {
            Some(f) => outgoing.push(f),
            None => id.iter().for_each(|id| write(inner, &format!("folder-send-{id}"), || None)),
        }
    }
    let had = journals(inner, |j| {
        j.incoming = incoming.iter().map(|f| (f.id.clone(), f.clone())).collect();
        j.outgoing = outgoing.iter().map(|(f, _)| (f.id.clone(), f.clone())).collect();
        !j.incoming.is_empty() || !j.outgoing.is_empty()
    });
    if had || !list(RECEIVES).is_empty() || !list(SENDS).is_empty() {
        write_receives(inner);
        write_sends(inner);
    }
    // Partials of folders nothing here knows any more.
    let ids: HashSet<String> = incoming.iter().map(|f| f.id.clone()).collect();
    drop_partials(inner, |_, folder| !ids.contains(folder));
    (incoming, outgoing)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// protocol/test-vectors/migrations/client/folder-journals.json: both journals as this build first wrote them, and
    /// entries no build should follow.
    #[test]
    fn stored_journals_load_and_hostile_ones_do_not() {
        let v: Value = serde_json::from_str(include_str!("../../../../protocol/test-vectors/migrations/client/folder-journals.json")).unwrap();
        if cfg!(windows) {
            return; // The paths are Unix ones.
        }
        for case in v["receives"].as_array().unwrap() {
            let read = Incoming::from_json(&case["header"]).map(|mut f| {
                f.read_progress(&case["progress"]);
                f
            });
            assert_eq!(read.is_some(), case["loads"] == json!(true), "{}", case["name"]);
            if let Some(f) = read {
                let mut done: Vec<usize> = f.done.iter().copied().collect();
                done.sort();
                assert_eq!(json!(done), case["done"], "{}", case["name"]);
                assert_eq!(f.dirs.len() as u64, case["dirs"].as_u64().unwrap(), "{}", case["name"]);
                let mut again = Incoming::from_json(&f.header()).unwrap();
                again.read_progress(&f.progress());
                assert_eq!(again, f, "it reads back what it writes");
            }
        }
        for case in v["sends"].as_array().unwrap() {
            let read = Outgoing::from_json(&case["header"]);
            let manifest = manifest_from_json(&case["manifest"]);
            assert_eq!(read.is_some() && manifest.is_some(), case["loads"] == json!(true), "{}", case["name"]);
            if let (Some(f), Some(m)) = (read, manifest) {
                assert_eq!(Outgoing::from_json(&f.to_json()), Some(f));
                assert_eq!(manifest_from_json(&manifest_json(&m)), Some(m));
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_folder_swapped_for_a_link_is_not_followed() {
        let root = std::env::temp_dir().join(format!("bridgey-journal-{}", crate::crypto::uuid4()));
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::os::unix::fs::symlink("/", root.join("link")).unwrap();
        assert_eq!(existing_dir(&root, "a/b"), Some(root.join("a/b")));
        for bad in ["link", "link/etc", "../a", "a/../b", "/etc", "", "a//b", "a/missing"] {
            assert_eq!(existing_dir(&root, bad), None, "{bad}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
