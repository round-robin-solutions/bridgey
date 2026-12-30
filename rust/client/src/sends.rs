//! What this device was sending, kept on disk so that a dropped connection or a restart of the app does not lose it
//! (docs/file-resume.md, "After a restart"). Single files here; folders have their own journal (phone_files/journal.rs),
//! and both share the list of cancels the other device has not heard yet.
//!
//! - A file is on the list from `send_file` until it is saved over there, fails, or is cancelled. An interruption leaves
//!   it there, `waiting`: the host hears `FileFailed` with the reason `waiting`, and the same transfer goes on by itself
//!   when the device is back with Files on and files_resume_draft1, for 24 hours.
//! - It is hashed again before it goes on, so a file that changed meanwhile is sent whole: the receiver finds no partial of
//!   the new content and drops the old one.
//! - The list holds paths, names, sizes and times, never contents. It is the host's private storage (owner-only files).
//!
//! `Store` is pure bookkeeping; the `Inner` methods below run it.

use crate::client::Inner;
use crate::crypto;
use crate::events::Event;
use crate::resume::LIFETIME_MS;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// The storage key of the list.
pub const STORAGE_KEY: &str = "send-resume";
/// The few files whose last byte has gone, by ID. Its own key, so it can be written before each `files.complete` without
/// writing the list.
pub const CONFIRMING_KEY: &str = "send-confirming";
/// More than this many files are sent as before, but only the first of them outlive a restart.
pub(crate) const MAX_ITEMS: usize = 1_000;
const MAX_CANCELS: usize = 200;
/// The list is written this long after a change, so queueing a thousand files writes it a few times.
const SAVE_DELAY: Duration = Duration::from_millis(250);
/// A file that stopped while its device stays connected (it stopped answering, or a second connection took over) is tried
/// again this much later, this often. After that it waits for the next connection or for `retry_file`.
pub(crate) const TRY_AGAIN: Duration = Duration::from_secs(2);
pub(crate) const TRIES: u32 = 3;

/// One file being sent, or waiting to go on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub peer: String,
    pub path: PathBuf,
    pub name: String,
    pub mime: String,
    pub size: u64,
    /// When it was queued or last interrupted (Unix ms): the 24 hours count from here.
    pub updated: u64,
    /// The `transferId` of its last offer, so a cancel can name it.
    pub wire: String,
}

/// Something cancelled here while the other device was away: told once when it is back, so what it kept goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cancel {
    pub peer: String,
    pub folder: bool,
    pub id: String,
    pub at: u64,
}

fn expired(at: u64, now: u64) -> bool {
    // A stamp far in the future means the clock went back: it counts as expired too.
    now >= at.saturating_add(LIFETIME_MS) || at > now.saturating_add(LIFETIME_MS)
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Store {
    pub items: Vec<Item>,
    pub cancels: Vec<Cancel>,
}

impl Store {
    pub fn encode(&self) -> Vec<u8> {
        json!({
            "version": 1,
            "files": self.items.iter().map(|i| json!({
                "id": i.id, "peer": i.peer, "path": i.path.to_string_lossy(), "name": i.name, "mime": i.mime, "size": i.size,
                "updated": i.updated, "wire": i.wire,
            })).collect::<Vec<_>>(),
            "cancels": self.cancels.iter().map(|c| json!({"peer": c.peer, "folder": c.folder, "id": c.id, "at": c.at})).collect::<Vec<_>>(),
        })
        .to_string()
        .into_bytes()
    }

    /// A list this build cannot read starts empty; one bad entry is left out on its own.
    pub fn decode(bytes: &[u8]) -> Store {
        let Some(v) = serde_json::from_slice::<Value>(bytes).ok().filter(|v| v.get("version").and_then(Value::as_u64) == Some(1)) else {
            return Store::default();
        };
        let list = |key: &str| v.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
        let uuid = |v: &Value, key: &str| text(v, key).filter(|t| crypto::is_uuid(t)).map(|t| t.to_ascii_lowercase());
        let items = list("files")
            .iter()
            .filter_map(|v| {
                Some(Item {
                    id: uuid(v, "id")?,
                    peer: uuid(v, "peer")?,
                    path: text(v, "path").map(PathBuf::from).filter(|p| p.is_absolute())?,
                    name: text(v, "name").map(|n| crate::transfer::safe_name(&n))?,
                    mime: text(v, "mime").filter(|m| m.len() <= 128).unwrap_or_else(|| "application/octet-stream".into()),
                    size: v.get("size").and_then(Value::as_u64)?,
                    updated: v.get("updated").and_then(Value::as_u64)?,
                    wire: uuid(v, "wire").unwrap_or_default(),
                })
            })
            .take(MAX_ITEMS)
            .collect();
        let cancels = list("cancels")
            .iter()
            .filter_map(|v| {
                Some(Cancel { peer: uuid(v, "peer")?, folder: v.get("folder").and_then(Value::as_bool)?, id: uuid(v, "id")?, at: v.get("at").and_then(Value::as_u64)? })
            })
            .take(MAX_CANCELS)
            .collect();
        Store { items, cancels }
    }

    pub fn cancel(&mut self, c: Cancel) {
        self.cancels.retain(|o| o.id != c.id);
        self.cancels.push(c);
        if self.cancels.len() > MAX_CANCELS {
            self.cancels.remove(0);
        }
    }

    /// The cancels `peer` has not heard yet; they leave the list.
    pub fn take_cancels(&mut self, peer: &str, now: u64) -> Vec<Cancel> {
        let (mine, rest) = std::mem::take(&mut self.cancels).into_iter().filter(|c| !expired(c.at, now)).partition(|c: &Cancel| c.peer == peer);
        self.cancels = rest;
        mine
    }
}

/// The list and what runs from it.
#[derive(Default)]
pub struct Sends {
    store: Store,
    /// This run's transfers, by the list's IDs.
    transfers: HashMap<u64, String>,
    waiting: HashSet<u64>,
    /// IDs whose last byte has gone (`CONFIRMING_KEY`).
    confirming: HashSet<String>,
    /// How often each was tried again without a new connection (`TRIES`).
    tries: HashMap<String, u32>,
    save_scheduled: bool,
}

impl Sends {
    fn item(&mut self, transfer: u64) -> Option<&mut Item> {
        let id = self.transfers.get(&transfer)?;
        self.store.items.iter_mut().find(|i| &i.id == id)
    }

    fn remove(&mut self, transfer: u64) -> Option<Item> {
        self.waiting.remove(&transfer);
        let id = self.transfers.remove(&transfer)?;
        self.tries.remove(&id);
        let i = self.store.items.iter().position(|i| i.id == id)?;
        Some(self.store.items.remove(i))
    }
}

/// How an interrupted transfer ends in a `FileFailed` that is not the end of it.
pub const WAITING: &str = "waiting";

impl Inner {
    fn sends_on(&self) -> bool {
        !self.manual && self.auto_resume.load(Ordering::Relaxed) && !self.host_keeps_files.load(Ordering::Relaxed)
    }

    /// Writes the list soon, however many changes come before then.
    fn sends_save_soon(&self, sends: &mut Sends) {
        if std::mem::replace(&mut sends.save_scheduled, true) {
            return;
        }
        let me = self.me.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(SAVE_DELAY).await;
            if let Some(inner) = me.upgrade() {
                let _ = tokio::task::spawn_blocking(move || inner.sends_save()).await;
            }
        });
    }

    /// Writes the list now. One lock over the snapshot and the write, so an older list never lands on a newer one.
    pub(crate) fn sends_save(&self) {
        if self.manual {
            return;
        }
        let mut sends = self.sends.lock().unwrap();
        sends.save_scheduled = false;
        let _ = self.storage.store(STORAGE_KEY, &sends.store.encode());
    }

    /// At start: what the last run left waits again, under new transfers. A file whose every byte had gone may have
    /// arrived, so it is reported and not sent again.
    pub(crate) fn sends_load(&self) {
        if self.manual {
            return;
        }
        let load = |key: &str| self.storage.load(key).ok().flatten().unwrap_or_default();
        let store = Store::decode(&load(STORAGE_KEY));
        let confirming: HashSet<String> = serde_json::from_slice::<Vec<String>>(&load(CONFIRMING_KEY)).unwrap_or_default().into_iter().collect();
        if store == Store::default() && confirming.is_empty() {
            return;
        }
        let (now, auto) = (crate::client::now_ms(), self.sends_on());
        let known = |peer: &str| self.trust.lock().unwrap().get(peer).is_some();
        let mut events = Vec::new();
        {
            let mut sends = self.sends.lock().unwrap();
            sends.store.cancels = store.cancels.into_iter().filter(|c| known(&c.peer) && !expired(c.at, now)).collect();
            for i in store.items.into_iter().filter(|i| known(&i.peer)) {
                let transfer = self.next_id();
                let reason = if confirming.contains(&i.id) {
                    "not_confirmed"
                } else if expired(i.updated, now) {
                    "expired"
                } else if !auto {
                    "interrupted"
                } else {
                    WAITING
                };
                events.push(Event::FileFailed { transfer, device_id: i.peer.clone(), incoming: false, name: i.name.clone(), reason: reason.into() });
                if reason == WAITING {
                    sends.transfers.insert(transfer, i.id.clone());
                    sends.waiting.insert(transfer);
                    sends.store.items.push(i);
                }
            }
        }
        let _ = self.storage.remove(CONFIRMING_KEY);
        self.sends_save();
        for e in events {
            self.emit(e);
        }
    }

    /// A file was queued: from here a restart finds it.
    pub(crate) fn sends_track(&self, transfer: u64, peer: &str, path: &Path, name: &str, mime: &str, size: u64) {
        // A guest link resumes nothing: its files end with the connection.
        if !self.sends_on() || self.trust.lock().unwrap().get(peer).is_some_and(|d| d.guest) {
            return;
        }
        // Kept absolute: the next run may start in another folder.
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let mut sends = self.sends.lock().unwrap();
        if sends.store.items.len() >= MAX_ITEMS {
            return;
        }
        let id = crypto::uuid4();
        sends.transfers.insert(transfer, id.clone());
        sends.store.items.push(Item { id, peer: peer.into(), path, name: name.into(), mime: mime.into(), size, updated: crate::client::now_ms(), wire: String::new() });
        self.sends_save_soon(&mut sends);
    }

    pub(crate) fn sends_offered(&self, transfer: u64, wire: &str) {
        let mut sends = self.sends.lock().unwrap();
        if let Some(i) = sends.item(transfer) {
            i.wire = wire.into();
            self.sends_save_soon(&mut sends);
        }
    }

    pub(crate) fn sends_confirming(&self, transfer: u64) {
        let mut sends = self.sends.lock().unwrap();
        let Some(id) = sends.transfers.get(&transfer).cloned() else { return };
        sends.confirming.insert(id);
        self.save_confirming(&sends);
    }

    fn save_confirming(&self, sends: &Sends) {
        let _ = self.storage.store(CONFIRMING_KEY, json!(sends.confirming).to_string().as_bytes());
    }

    /// A send ended. True when it only stopped here and waits to go on: the connection dropped, or it stopped moving.
    pub(crate) fn sends_ended(&self, transfer: u64, failure: Option<&str>) -> bool {
        let interrupted = matches!(failure, Some("interrupted" | "stopped" | "not_connected"));
        // This app is stopping: the list on disk is what the next run starts from.
        if interrupted && self.stopped.load(Ordering::SeqCst) {
            return false;
        }
        let waits = interrupted && self.sends_on();
        let mut sends = self.sends.lock().unwrap();
        let Some(id) = sends.transfers.get(&transfer).cloned() else { return false };
        if sends.confirming.remove(&id) {
            self.save_confirming(&sends);
        }
        if waits {
            let peer = sends.item(transfer).map(|i| {
                i.updated = crate::client::now_ms();
                i.peer.clone()
            });
            sends.waiting.insert(transfer);
            let tries = sends.tries.entry(id).or_default();
            *tries += 1;
            if let Some(peer) = peer.filter(|_| *tries <= TRIES) {
                let me = self.me.clone();
                self.rt.spawn(async move {
                    tokio::time::sleep(TRY_AGAIN).await;
                    let Some(inner) = me.upgrade() else { return };
                    // Nothing to do when the device is away: `sends_ready` comes when it is back.
                    if inner.sends_on() && inner.feature_session(&peer, "files").is_ok() && inner.shows_resume(&peer) {
                        inner.sends_continue(&peer, Some(transfer));
                    }
                });
            }
        } else {
            sends.remove(transfer);
        }
        self.sends_save_soon(&mut sends);
        waits
    }

    /// `FileFailed` for a file this device sends, or its wait when it will go on by itself.
    pub(crate) fn send_failed(&self, transfer: u64, device_id: String, name: String, reason: &str) {
        let reason = if self.sends_ended(transfer, Some(reason)) { WAITING } else { reason };
        self.emit(Event::FileFailed { transfer, device_id, incoming: false, name, reason: reason.into() });
    }

    /// The device is back and shows what it can do: it hears what was cancelled meanwhile, then its files go on, in the
    /// order they were sent.
    pub(crate) fn sends_ready(&self, peer: &str) {
        if !self.policy_for(peer).get("files") || !self.shows_resume(peer) {
            return;
        }
        let cancels = {
            let mut sends = self.sends.lock().unwrap();
            let cancels = sends.store.take_cancels(peer, crate::client::now_ms());
            if !cancels.is_empty() {
                self.sends_save_soon(&mut sends);
            }
            cancels
        };
        for c in cancels {
            self.tell_cancel(&c);
        }
        if self.sends_on() {
            self.sends_continue(peer, None);
        }
    }

    /// Both ends show files_resume_draft1 and the other end takes files.
    pub(crate) fn shows_resume(&self, peer: &str) -> bool {
        self.policy_for(peer).get(crate::resume::FEATURE) && self.remote_features(peer).is_some_and(|r| r.get("files") && r.get(crate::resume::FEATURE))
    }

    /// Puts the waiting files of `peer` (or only `one`) back in its queue. How many went.
    fn sends_continue(&self, peer: &str, one: Option<u64>) -> usize {
        let due: Vec<(u64, Item)> = {
            let mut sends = self.sends.lock().unwrap();
            let by_id: HashMap<String, u64> = sends.waiting.iter().filter(|t| one.is_none_or(|o| o == **t)).filter_map(|t| Some((sends.transfers.get(t)?.clone(), *t))).collect();
            let due: Vec<(u64, Item)> = sends.store.items.iter().filter(|i| i.peer == peer).filter_map(|i| Some((*by_id.get(&i.id)?, i.clone()))).collect();
            for (t, _) in &due {
                sends.waiting.remove(t);
            }
            due
        };
        let count = due.len();
        for (transfer, i) in due {
            // Its size as it is now: a file that changed meanwhile is hashed and sent as what it is.
            match std::fs::metadata(&i.path) {
                Ok(m) if m.is_file() => self.queue_hash(peer, transfer, i.path, i.name, i.mime, m.len()),
                _ => self.send_failed(transfer, peer.to_string(), i.name, "unreadable"),
            }
        }
        count
    }

    /// Retry: a waiting file goes on now, when its device is connected.
    pub(crate) fn sends_retry(&self, transfer: u64) -> Result<(), crate::client::ClientError> {
        let peer = {
            let mut sends = self.sends.lock().unwrap();
            if !sends.waiting.contains(&transfer) {
                return Err(crate::client::ClientError::UnknownDevice);
            }
            sends.item(transfer).map(|i| i.peer.clone()).unwrap_or_default()
        };
        self.feature_session(&peer, "files")?;
        self.sends_continue(&peer, Some(transfer));
        Ok(())
    }

    /// Cancel for a waiting file: it leaves the list, and the other device drops what it kept, now or when it is back.
    pub(crate) fn sends_cancel(&self, transfer: u64) -> bool {
        let item = {
            let mut sends = self.sends.lock().unwrap();
            if !sends.waiting.contains(&transfer) {
                return false;
            }
            let Some(item) = sends.remove(transfer) else { return false };
            self.sends_save_soon(&mut sends);
            item
        };
        if !item.wire.is_empty() {
            self.cancel_kept(Cancel { peer: item.peer.clone(), folder: false, id: item.wire, at: crate::client::now_ms() });
        }
        self.emit(Event::FileFailed { transfer, device_id: item.peer, incoming: false, name: item.name, reason: "cancelled".into() });
        true
    }

    /// Something the other device may keep a partial of was cancelled here: it hears now, or when it is back.
    pub(crate) fn cancel_kept(&self, c: Cancel) {
        if self.connected_handle(&c.peer).is_some() && self.tell_cancel(&c) {
            return;
        }
        let mut sends = self.sends.lock().unwrap();
        sends.store.cancel(c);
        self.sends_save_soon(&mut sends);
    }

    fn tell_cancel(&self, c: &Cancel) -> bool {
        let Some(h) = self.connected_handle(&c.peer) else { return false };
        if c.folder {
            let v = json!({"version": 1, "folderTransferId": c.id, "reason": "user", "code": "cancelled"});
            h.send_encrypted_transfer("folders.cancel", v.to_string().into_bytes(), c.id.clone())
        } else {
            h.send_outer("files.cancel", c.id.clone())
        }
    }

    /// Files that waited 24 hours for their device end here.
    pub(crate) fn sends_expire(&self) {
        let now = crate::client::now_ms();
        let late: Vec<(u64, Item)> = {
            let mut sends = self.sends.lock().unwrap();
            let due: Vec<u64> = sends.waiting.iter().copied().collect();
            let late: Vec<(u64, Item)> = due
                .into_iter()
                .filter(|t| sends.item(*t).is_none_or(|i| expired(i.updated, now)))
                .collect::<Vec<_>>()
                .into_iter()
                .filter_map(|t| Some((t, sends.remove(t)?)))
                .collect();
            if !late.is_empty() {
                self.sends_save_soon(&mut sends);
            }
            late
        };
        for (transfer, i) in late {
            self.emit(Event::FileFailed { transfer, device_id: i.peer, incoming: false, name: i.name, reason: "expired".into() });
        }
    }

    /// The device was unpaired: nothing waits for it any more.
    pub(crate) fn sends_forget(&self, peer: &str) {
        let gone: Vec<(u64, Item)> = {
            let mut sends = self.sends.lock().unwrap();
            sends.store.cancels.retain(|c| c.peer != peer);
            let waiting: Vec<u64> = sends.waiting.iter().copied().collect();
            let gone = waiting.into_iter().filter(|t| sends.item(*t).is_some_and(|i| i.peer == peer)).collect::<Vec<_>>();
            let gone = gone.into_iter().filter_map(|t| Some((t, sends.remove(t)?))).collect();
            sends.store.items.retain(|i| i.peer != peer);
            gone
        };
        self.sends_save();
        for (transfer, i) in gone {
            self.emit(Event::FileFailed { transfer, device_id: i.peer, incoming: false, name: i.name, reason: "cancelled".into() });
        }
    }

    /// Automatic resume was turned off: what waits ends as an interruption did before, for the host to send again.
    pub(crate) fn sends_stop_waiting(&self) {
        let gone: Vec<(u64, Item)> = {
            let mut sends = self.sends.lock().unwrap();
            let waiting: Vec<u64> = sends.waiting.iter().copied().collect();
            waiting.into_iter().filter_map(|t| Some((t, sends.remove(t)?))).collect()
        };
        self.sends_save();
        for (transfer, i) in gone {
            self.emit(Event::FileFailed { transfer, device_id: i.peer, incoming: false, name: i.name, reason: "interrupted".into() });
        }
    }

    /// The files that wait, for the snapshot.
    pub(crate) fn sends_waiting(&self) -> Vec<Value> {
        let sends = self.sends.lock().unwrap();
        let by_id: HashMap<&String, u64> = sends.waiting.iter().filter_map(|t| Some((sends.transfers.get(t)?, *t))).collect();
        sends.store.items.iter().filter_map(|i| Some(json!({"transfer": by_id.get(&i.id)?, "deviceId": i.peer, "name": i.name, "size": i.size}))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: &str = "7e57d00d-0000-4000-8000-0000000000aa";
    const OTHER: &str = "7e57d00d-0000-4000-8000-0000000000bb";

    /// protocol/test-vectors/migrations/client/send-resume.json: the list as this build first wrote it, with entries no
    /// build should follow.
    #[test]
    fn the_stored_list_loads_and_leaves_bad_entries_out() {
        let bytes = include_bytes!("../../../protocol/test-vectors/migrations/client/send-resume.json");
        let store = Store::decode(bytes);
        if cfg!(unix) {
            assert_eq!(store.items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["film.mov", "passwd"], "a name is made safe again");
            assert_eq!((store.items[0].size, store.items[0].updated), (6_303_801, 1_798_600_000_000));
        }
        assert_eq!(store.cancels.len(), 1);
        assert_eq!(Store::decode(&store.encode()), store, "it reads back what it writes");
        assert_eq!(Store::decode(b"{\"version\": 2, \"files\": []}"), Store::default());
        assert_eq!(Store::decode(b"not json"), Store::default());
    }

    #[test]
    fn a_cancel_is_told_once_and_only_for_a_day() {
        let mut s = Store::default();
        let c = |peer: &str, id: &str, at| Cancel { peer: peer.into(), folder: true, id: id.into(), at };
        s.cancel(c(PEER, "1", 1_000));
        s.cancel(c(PEER, "1", 2_000));
        s.cancel(c(OTHER, "2", 2_000));
        assert_eq!(s.take_cancels(PEER, 3_000), vec![c(PEER, "1", 2_000)]);
        assert!(s.take_cancels(PEER, 3_000).is_empty());
        assert!(s.take_cancels(OTHER, 2_000 + LIFETIME_MS).is_empty(), "the other end's partial is gone by itself by then");
    }
}
