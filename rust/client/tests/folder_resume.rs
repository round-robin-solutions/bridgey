//! Folders and files that go on after an interruption (docs/file-resume.md, "Folders" and "After a restart"): from inside
//! the cut-off file, after either end restarts, past files that changed, and what a cancel leaves behind. A sender stops
//! at a known byte (`set_send_limit_for_tests`), so where a transfer is cut never depends on timing.

mod common;

use bridgey_core::phone::Area;
use bridgey_core::{Event, MemoryStorage, Storage};
use common::{connected, pair, Codes, Peer};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MIB: u64 = 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const FILM: usize = 6 * 1024 * 1024 + 12_345;
/// Two chunks past 3 MiB, so the receiver's record says 3 MiB.
const CUT: u64 = 3 * MIB + 2 * CHUNK as u64;
const RESUME: &str = "files_resume_draft1";

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bridgey-folder-resume-{tag}-{}", bridgey_core::crypto::uuid4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn bytes(len: usize, salt: u8) -> Vec<u8> {
    (0..len).map(|i| ((i * 31 % 251) as u8) ^ salt).collect()
}

fn start(name: &str, storage: &Arc<dyn Storage>, port: u16, inbox: Option<&Path>) -> Peer {
    let p = Peer::start_with(name, storage.clone(), port, Codes::Accept, true);
    p.client.set_receive_dir(inbox);
    p.client.set_chunk_size_for_tests(CHUNK);
    p.client.set_feature(None, "folders_receive_draft1", true).unwrap();
    p.client.set_feature(None, "files", true).unwrap();
    p
}

struct Pair {
    a: Peer,
    b: Peer,
    storage_a: Arc<dyn Storage>,
    storage_b: Arc<dyn Storage>,
    inbox: PathBuf,
    /// `Trip`: a small file first, then the film, then a note.
    source: PathBuf,
}

fn setup(tag: &str) -> Pair {
    let storage_a: Arc<dyn Storage> = Arc::new(MemoryStorage::default());
    let storage_b: Arc<dyn Storage> = Arc::new(MemoryStorage::default());
    let inbox = temp(&format!("{tag}-inbox"));
    let (a, b) = (start("Sender", &storage_a, 0, None), start("Receiver", &storage_b, 0, Some(&inbox)));
    pair(&a, &b);
    ready(&a, &b);
    let source = temp(&format!("{tag}-source")).join("Trip");
    std::fs::create_dir_all(source.join("Day 1")).unwrap();
    std::fs::write(source.join("Day 1/a small.bin"), bytes(100_000, 1)).unwrap();
    std::fs::write(source.join("Day 1/b film.bin"), bytes(FILM, 0)).unwrap();
    std::fs::write(source.join("note.txt"), b"first").unwrap();
    Pair { a, b, storage_a, storage_b, inbox, source }
}

/// Each sees that the other takes files and folders.
fn ready(a: &Peer, b: &Peer) {
    for (p, other) in [(a, b.id()), (b, a.id())] {
        p.wait("features", |e| matches!(e, Event::Features { device_id, local, remote } if *device_id == other && local.get("files") && remote.get("files") && remote.get("folders_receive_draft1")).then_some(()));
    }
}

fn command(p: &Peer, other: &Peer, v: Value) -> Value {
    p.client.phone(Area::PhoneFiles, &other.id(), &v)
}

fn folder_event(p: &Peer, what: &str, state: &str) -> Value {
    p.wait(&format!("{what} {state}"), |e| match e {
        Event::Phone { area: Area::PhoneFiles, what: w, json, .. } if w == what => {
            let v: Value = serde_json::from_str(json).unwrap();
            (v["state"] == json!(state)).then_some(v)
        }
        _ => None,
    })
}

fn parts(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(parts(&p));
        } else if p.to_string_lossy().ends_with(".part") {
            out.push(p);
        }
    }
    out
}

fn until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + common::WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Sends the folder and stops inside the film: the small file is saved, the film's first bytes are there.
fn send_until_cut(p: &Pair) -> String {
    p.a.client.set_send_limit_for_tests(CUT);
    let answer = command(&p.a, &p.b, json!({"op": "send_folder", "path": p.source.to_string_lossy()}));
    let id = answer["uploadId"].as_str().unwrap_or_else(|| panic!("{answer}")).to_string();
    until("the film was never cut", || parts(&p.inbox).iter().any(|f| std::fs::metadata(f).is_ok_and(|m| m.len() >= CUT)));
    id
}

/// The folder as it arrived is the folder as it is at its source, under one name and with nothing left over.
fn arrived(p: &Pair) {
    let trip = p.inbox.join("Trip");
    for file in ["Day 1/a small.bin", "Day 1/b film.bin", "note.txt"] {
        assert_eq!(std::fs::read(trip.join(file)).unwrap(), std::fs::read(p.source.join(file)).unwrap(), "{file}");
    }
    assert_eq!(std::fs::read_dir(&p.inbox).unwrap().count(), 1, "one folder");
    assert_eq!(std::fs::read_dir(trip.join("Day 1")).unwrap().count(), 2, "no copies, no partials");
}

fn stop(p: Pair) {
    p.a.stop();
    p.b.stop();
}

#[test]
fn a_folder_goes_on_inside_its_file_after_the_sender_restarts() {
    let mut p = setup("sender");
    let id = send_until_cut(&p);
    let small = p.inbox.join("Trip/Day 1/a small.bin");
    let saved = std::fs::metadata(&small).unwrap().modified().unwrap();
    let port = p.a.client.port();
    p.a.stop();
    let paused = folder_event(&p.b, "download", "paused");
    assert_eq!((paused["filesDone"].as_u64(), paused["files"].as_u64()), (Some(1), Some(3)));
    assert_eq!(parts(&p.inbox).len(), 1, "the film's first bytes are kept");
    p.b.clear();

    p.a = start("Sender", &p.storage_a, port, None);
    assert_eq!(folder_event(&p.a, "upload", "paused")["uploadId"], json!(id), "it waits, and says so");
    let done = folder_event(&p.a, "upload", "done");
    assert_eq!(done["uploadId"], json!(id));
    assert_eq!(done["already"], json!(100_000 + 3 * MIB), "the small file and the film's first 3 MiB did not go again");
    folder_event(&p.b, "download", "done");
    assert_eq!(std::fs::metadata(&small).unwrap().modified().unwrap(), saved, "a finished file is left alone");
    arrived(&p);
    for (storage, key) in [(&p.storage_a, "folder-sends"), (&p.storage_b, "folder-receives")] {
        let v: Value = serde_json::from_slice(&storage.load(key).unwrap().unwrap()).unwrap();
        assert_eq!(v["folders"], json!([]), "{key}: nothing waits any more");
    }
    stop(p);
}

#[test]
fn a_folder_goes_on_after_the_receiver_restarts() {
    let mut p = setup("receiver");
    send_until_cut(&p);
    let port = p.b.client.port();
    p.b.stop();
    folder_event(&p.a, "upload", "paused");
    p.a.client.set_send_limit_for_tests(0);
    p.a.clear();
    p.b = start("Receiver", &p.storage_b, port, Some(&p.inbox));
    assert_eq!(folder_event(&p.b, "download", "paused")["rootName"], json!("Trip"));
    let done = folder_event(&p.a, "upload", "done");
    assert_eq!(done["already"], json!(100_000 + 3 * MIB));
    arrived(&p);
    stop(p);
}

/// The device is back before it noticed that the old connection broke, or takes another folder: it answers `busy` and never
/// says when it is free. The folder is offered again until it is taken, and `busy` does not start its 24 hours again.
#[test]
fn a_busy_device_is_asked_again_and_the_day_runs_on() {
    let p = setup("busy");
    let updated = || {
        let v: Value = serde_json::from_slice(&p.storage_a.load("folder-sends").unwrap().unwrap()).unwrap();
        v["folders"][0]["updated"].as_u64().unwrap()
    };
    send_until_cut(&p);
    p.a.client.set_busy_retry_for_tests(Duration::from_millis(100), Duration::from_millis(200));
    p.b.client.set_folders_busy_for_tests(true);
    p.b.client.set_lan_for_tests(false);
    folder_event(&p.a, "upload", "paused");
    let interrupted = updated();
    p.a.client.set_send_limit_for_tests(0);
    p.b.client.set_lan_for_tests(true);
    p.a.client.network_changed();
    // More often than a folder that merely stopped is tried again.
    for _ in 0..6 {
        p.a.clear();
        folder_event(&p.a, "upload", "paused");
    }
    assert_eq!(updated(), interrupted);
    p.b.client.set_folders_busy_for_tests(false);
    let done = folder_event(&p.a, "upload", "done");
    assert_eq!(done["already"], json!(100_000 + 3 * MIB));
    arrived(&p);
    stop(p);
}

#[test]
fn files_that_changed_meanwhile_go_whole_and_finished_ones_stay() {
    let mut p = setup("changed");
    send_until_cut(&p);
    let port = p.a.client.port();
    p.a.stop();
    folder_event(&p.b, "download", "paused");
    // The cut-off film and the note that had not gone yet are other files now, and so is the one that arrived.
    std::fs::write(p.source.join("Day 1/b film.bin"), bytes(FILM + 1, 9)).unwrap();
    std::fs::write(p.source.join("note.txt"), b"second version").unwrap();
    std::fs::write(p.source.join("Day 1/a small.bin"), bytes(90_000, 7)).unwrap();
    p.b.clear();
    p.a = start("Sender", &p.storage_a, port, None);
    let done = folder_event(&p.a, "upload", "done");
    assert_eq!(done["already"].as_u64().unwrap() / MIB, 0, "nothing of the old film was used: {done}");
    let trip = p.inbox.join("Trip");
    assert_eq!(std::fs::read(trip.join("Day 1/b film.bin")).unwrap(), bytes(FILM + 1, 9));
    assert_eq!(std::fs::read(trip.join("note.txt")).unwrap(), b"second version");
    assert_eq!(std::fs::read(trip.join("Day 1/a small.bin")).unwrap(), bytes(100_000, 1), "what arrived is never touched");
    assert_eq!(std::fs::read_dir(trip.join("Day 1")).unwrap().count(), 2);
    stop(p);
}

#[test]
fn a_cancel_while_away_takes_the_partial_there_too() {
    let p = setup("cancel");
    let id = send_until_cut(&p);
    p.b.client.set_lan_for_tests(false);
    folder_event(&p.a, "upload", "paused");
    folder_event(&p.b, "download", "paused");
    assert_eq!(command(&p.a, &p.b, json!({"op": "cancel_upload", "uploadId": id}))["ok"], json!(true));
    folder_event(&p.a, "upload", "cancelled");
    assert_eq!(parts(&p.inbox).len(), 1, "the other device has not heard yet");
    p.b.client.set_lan_for_tests(true);
    p.a.client.network_changed();
    folder_event(&p.b, "download", "incomplete");
    until("the partial stayed", || parts(&p.inbox).is_empty());
    assert!(p.inbox.join("Trip/Day 1/a small.bin").is_file(), "what arrived stays");
    assert_eq!(command(&p.b, &p.a, json!({"op": "waiting"}))["downloads"], json!([]));
    stop(p);
}

/// A device without files_resume_draft1: the folder goes on file by file, and the cut-off file from byte zero.
#[test]
fn an_older_device_gets_the_cut_off_file_again_from_the_start() {
    let p = setup("older");
    send_until_cut(&p);
    p.b.client.set_lan_for_tests(false);
    folder_event(&p.a, "upload", "paused");
    p.a.client.set_send_limit_for_tests(0);
    p.b.client.set_file_resume(false);
    p.a.clear();
    p.b.client.set_lan_for_tests(true);
    p.a.client.network_changed();
    p.a.wait("without the key", |e| matches!(e, Event::Features { remote, .. } if !remote.get(RESUME)).then_some(()));
    let done = folder_event(&p.a, "upload", "done");
    assert_eq!(done["already"], json!(100_000), "only the finished file");
    arrived(&p);
    stop(p);
}

#[test]
fn a_single_file_goes_on_by_itself_after_a_restart() {
    let mut p = setup("single");
    let film = p.source.join("Day 1/b film.bin");
    p.a.client.set_send_limit_for_tests(CUT);
    p.a.client.send_file(&p.b.id(), &film, None, None).unwrap();
    until("the film was never cut", || parts(&p.inbox).iter().any(|f| std::fs::metadata(f).is_ok_and(|m| m.len() >= CUT)));
    let port = p.a.client.port();
    p.a.stop();
    p.b.wait("interrupted", |e| matches!(e, Event::FileFailed { incoming: true, .. }).then_some(()));
    p.b.clear();
    p.a = start("Sender", &p.storage_a, port, None);
    let t = p.a.wait("it waits", |e| match e {
        Event::FileFailed { transfer, incoming: false, reason, name, .. } if reason == "waiting" && name == "b film.bin" => Some(*transfer),
        _ => None,
    });
    p.a.wait("sent", |e| matches!(e, Event::FileDone { transfer, incoming: false, .. } if *transfer == t).then_some(()));
    let first = p.b.wait("progress", |e| match e {
        Event::FileProgress { incoming: true, bytes, .. } => Some(*bytes),
        _ => None,
    });
    assert_eq!(first, 3 * MIB, "from where it stopped");
    assert_eq!(std::fs::read(p.inbox.join("b film.bin")).unwrap(), bytes(FILM, 0));

    // Cancelled while its device is away: the list forgets it, and the device drops what it kept once it is back.
    p.a.client.set_send_limit_for_tests(CUT);
    std::fs::write(&film, bytes(FILM, 3)).unwrap();
    let t = p.a.client.send_file(&p.b.id(), &film, None, None).unwrap();
    until("the second film was never cut", || parts(&p.inbox).iter().any(|f| std::fs::metadata(f).is_ok_and(|m| m.len() >= CUT)));
    p.a.clear();
    p.b.client.set_lan_for_tests(false);
    p.a.wait("waits", |e| matches!(e, Event::FileFailed { transfer, reason, .. } if *transfer == t && reason == "waiting").then_some(()));
    p.a.client.cancel_file(t).unwrap();
    p.a.clear();
    p.b.client.set_lan_for_tests(true);
    p.a.client.network_changed();
    p.a.wait("reconnected", connected(&p.b.id()));
    until("the partial stayed", || parts(&p.inbox).is_empty());
    stop(p);
}

/// iOS keeps its own list of files to send again (`bridgey_set_auto_resume` 2): with two lists a file would go twice.
#[test]
fn a_host_with_its_own_list_of_files_gets_them_back_and_folders_still_go_on() {
    let p = setup("own-list");
    p.a.client.set_host_keeps_files(true);
    let film = p.source.join("Day 1/b film.bin");
    p.a.client.set_send_limit_for_tests(CUT);
    let t = p.a.client.send_file(&p.b.id(), &film, None, None).unwrap();
    until("the film was never cut", || parts(&p.inbox).iter().any(|f| std::fs::metadata(f).is_ok_and(|m| m.len() >= CUT)));
    p.b.client.set_lan_for_tests(false);
    p.a.wait("the host hears the end", |e| matches!(e, Event::FileFailed { transfer, reason, .. } if *transfer == t && reason == "interrupted").then_some(()));
    assert_eq!(p.a.client.snapshot()["waiting"], json!([]));
    p.a.clear();
    p.b.client.set_lan_for_tests(true);
    p.a.client.network_changed();
    p.a.wait("reconnected", connected(&p.b.id()));
    std::thread::sleep(Duration::from_secs(1));
    assert!(!p.a.saw(|e| matches!(e, Event::FileProgress { transfer, .. } if *transfer == t)), "it does not go by itself");
    // A folder does.
    send_until_cut(&p);
    p.b.client.set_lan_for_tests(false);
    folder_event(&p.a, "upload", "paused");
    p.a.client.set_send_limit_for_tests(0);
    p.b.client.set_lan_for_tests(true);
    p.a.client.network_changed();
    folder_event(&p.a, "upload", "done");
    stop(p);
}

/// Forget takes everything that waited for the device, on the disk too.
#[test]
fn a_forgotten_device_leaves_nothing_waiting() {
    let p = setup("forget");
    send_until_cut(&p);
    p.a.client.send_file(&p.b.id(), &p.source.join("note.txt"), None, None).unwrap();
    p.b.client.set_lan_for_tests(false);
    folder_event(&p.a, "upload", "paused");
    p.a.client.forget(&p.b.id()).unwrap();
    folder_event(&p.a, "upload", "cancelled");
    let stored = |key: &str| p.storage_a.load(key).unwrap().map(|b| String::from_utf8(b).unwrap()).unwrap_or_default();
    until("something of the device is still on the disk", || !stored("folder-sends").contains(&p.b.id()) && !stored("send-resume").contains(&p.b.id()));
    stop(p);
}
