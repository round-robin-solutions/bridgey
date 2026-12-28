//! The sending end of a batch: finds the files, sends the list, and then the files the receiver wants, four at a time.
//! When the session drops it goes on over the next one. `bridgey send` runs it, and so does the machine a `get` asks.

use super::names::{self, Exclude};
use super::{io_code, known, Closed, Engine, Failures, Finally, Host, IfExists, Lost, Speed, Stop, Tally, AT_ONCE, FILL, MAX_ENTRIES, MAX_LOSSES, MAX_NAMES, MAX_SOURCES, PER_MESSAGE};
use crate::config::Config;
use crate::crypto;
use crate::daemon::TransferInfo;
use crate::errors::CliError;
use crate::files::{self, InBatch, Plan, Progress, Switches};
use crate::policy::{Access, Policy, Rules};
use crate::safedir::{Kind, SafeDir};
use crate::session::{printable, Handle};
use crate::store::Peer;
use crate::time::now_ms;
use bridgey_core::fast::{self, Pacer};
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

/// `entries` messages on the way at once.
const PLANNING: usize = 4;
/// A file that stalled or arrived damaged is tried this often in all.
const TRIES: u32 = 3;
/// The receiver still has the last session's files open: how often, and how long between.
const BUSY_TRIES: u32 = 120;
const BUSY_WAIT: Duration = Duration::from_millis(500);
/// How often the receiver hears that this end is still comparing. It lets go of a batch that is silent for an hour.
const STILL_HERE: Duration = Duration::from_secs(60);

/// One path of the command, open.
struct Source {
    /// Its name at the other end.
    name: String,
    /// The path as a machine asked for it (a get).
    asked: Option<String>,
    at: At,
}

enum At {
    Folder(SafeDir),
    /// A file: its folder and its name in it, which a link may have called something else.
    File(SafeDir, String),
}

struct Found {
    source: usize,
    path: Box<str>,
    folder: bool,
    size: u64,
    mtime_ms: u64,
    exec: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Todo {
    Unknown,
    Send { renamed: bool },
    /// The receiver has a file of this size, with this SHA-256.
    Compare(String),
    Skip,
    /// It arrived. Whether it is saved, the answer to `finish` says.
    Done { renamed: bool },
    Failed,
}

struct Batch {
    engine: Arc<Engine>,
    host: Arc<dyn Host>,
    peer: Peer,
    id: String,
    /// The `put` without its batch; its `dest` is missing for a get.
    put: Value,
    for_get: bool,
    if_exists: IfExists,
    events: Option<mpsc::UnboundedSender<Value>>,
    reader: Arc<Reader>,
    found: Vec<Found>,
    todo: Vec<Todo>,
    /// Compared and equal, not yet told.
    same: Vec<usize>,
    /// The hashes of files here that were compared, for when the list has to be sent again.
    hashed: HashMap<usize, String>,
    /// Files that arrived before the list was sent again, and whether they got a new name.
    arrived: HashMap<usize, bool>,
    root: String,
    title: String,
    started_at: u64,
    files: u64,
    bytes: u64,
    renamed: u64,
    failed: Failures,
    /// Bytes sent, of finished files and of those on the way.
    live: AtomicU64,
    /// The most `live` came to on this session.
    reached: AtomicU64,
}

/// What opening a file takes, for the threads that may wait for a disk.
struct Reader {
    engine: Arc<Engine>,
    host: Arc<dyn Host>,
    peer: String,
    /// The settings a get began with.
    for_get: Option<Config>,
    sources: Vec<Source>,
}

impl Reader {
    fn open(&self, source: usize, path: &str) -> Result<File, &'static str> {
        let s = &self.sources[source];
        match &s.at {
            At::File(dir, name) => dir.open_file(name),
            At::Folder(top) => {
                let (within, name) = names::split(path.get(s.name.len() + 1..).unwrap_or(""));
                top.sub(Path::new(within), false).and_then(|dir| dir.open_file(name))
            }
        }
        .map_err(|e| io_code(&e))
    }

    /// Whether another machine may still read this, for a get that runs for hours: trust, the switch and the folders are
    /// looked at again for each file.
    fn readable(&self, source: usize) -> Result<(), &'static str> {
        let Some(then) = &self.for_get else { return Ok(()) };
        let (_, now) = self.engine.allow(&self.peer, Some(Access::Read)).map_err(|_| "denied")?;
        if now.machine_folders() == then.machine_folders() {
            return Ok(());
        }
        let policy = self.host.policy(&now).map_err(|_| "denied")?;
        let asked = self.sources[source].asked.as_deref().unwrap_or("");
        policy.resolve(asked, Access::Read).map(|_| ()).map_err(|e| known(&e.code))
    }
}

/// Opens and hashes one file off the async threads. Dropped, it stops at the next read.
async fn prepare(reader: Arc<Reader>, source: usize, path: String) -> Result<(File, files::Prepared), &'static str> {
    let gone = Arc::new(AtomicBool::new(false));
    let stop = gone.clone();
    let _dropped = Finally(|| stop.store(true, Ordering::Relaxed));
    let file = tokio::task::spawn_blocking(move || reader.readable(source).and_then(|()| reader.open(source, &path))).await.map_err(|_| "transfer_failed")??;
    files::prepare_file(file, gone).await.map_err(|e| io_code(&e))
}

fn not_found(path: &str, e: &io::Error) -> CliError {
    match io_code(e) {
        "not_found" => CliError::new("not_found", format!("{path}: no such file or folder")),
        "path_blocked" => CliError::new("path_blocked", format!("{path} is a protected place")),
        code => CliError::new("usage", format!("{path}: {}", super::words(code))),
    }
}

/// A path of `bridgey send`: the person's own, so it may be anywhere. A link named here is followed.
fn open_own(policy: &Policy, path: &str) -> Result<Source, CliError> {
    if !Path::new(path).is_absolute() {
        return Err(CliError::new("usage", format!("{path}: the daemon takes absolute paths")));
    }
    let real = std::fs::canonicalize(path).map_err(|e| not_found(path, &e))?;
    let meta = std::fs::metadata(&real).map_err(|e| not_found(path, &e))?;
    let name = Path::new(path).file_name().or(real.file_name()).and_then(|n| n.to_str()).filter(|n| names::component(n)).ok_or_else(|| CliError::new("usage", format!("{path}: it has no name that can be sent")))?.to_string();
    let at = if meta.is_dir() {
        // Keys and the like inside it stay behind, unless the folder itself is such a place.
        At::Folder(Policy::local(&real).and_then(|at| policy.open(&at, false)).map_err(|e| not_found(path, &e))?)
    } else if meta.is_file() {
        let (Some(folder), Some(file)) = (real.parent(), real.file_name().and_then(|n| n.to_str())) else { return Err(CliError::new("usage", format!("{path}: it has no name that can be sent"))) };
        // This very file was named, so no list stands in its way.
        let folder = Policy::local(folder).and_then(|at| SafeDir::open_with(&at, false, Arc::new(Rules::default()))).map_err(|e| not_found(path, &e))?;
        At::File(folder, file.to_string())
    } else {
        return Err(CliError::new("usage", format!("{path} is not a file or a folder")));
    };
    Ok(Source { name, asked: None, at })
}

/// A path another machine asks for.
fn open_asked(policy: &Policy, path: &str) -> Result<Source, CliError> {
    let name = names::source_name(path).ok_or_else(|| CliError::new("usage", format!("{path}: name the file or folder itself")))?;
    let at = policy.resolve(path, Access::Read)?;
    let at = match policy.open(&at, false) {
        Ok(dir) => At::Folder(dir),
        Err(e) if io_code(&e) == "not_a_folder" => {
            let (dir, file) = super::parent_of(policy, &at).map_err(|e| not_found(path, &e))?;
            match dir.stat(&file).map_err(|e| not_found(path, &e))? {
                Some(e) if e.kind == Kind::File => At::File(dir, file),
                Some(_) => return Err(CliError::new("usage", format!("{path} is not a file or a folder"))),
                None => return Err(not_found(path, &io::ErrorKind::NotFound.into())),
            }
        }
        Err(e) => return Err(not_found(path, &e)),
    };
    Ok(Source { name, asked: Some(path.to_string()), at })
}

/// Everything beneath the sources, folders before what is in them.
#[derive(Default)]
struct Walked {
    found: Vec<Found>,
    names: usize,
    failed: Failures,
    /// Links and special files.
    left: u64,
    closed: Closed,
}

impl Walked {
    fn add(&mut self, f: Found) -> Result<(), CliError> {
        self.names += f.path.len();
        if self.found.len() >= MAX_ENTRIES || self.names > MAX_NAMES {
            return Err(CliError::new("too_large", format!("more than {MAX_ENTRIES} files and folders in one command; send the folders inside it one by one")));
        }
        self.found.push(f);
        Ok(())
    }

    fn walk(sources: &[Source], exclude: &Exclude, gone: &AtomicBool) -> Result<Walked, CliError> {
        let mut w = Walked::default();
        for (source, s) in sources.iter().enumerate() {
            let top = match &s.at {
                At::File(dir, name) => {
                    let e = dir.stat(name).map_err(|e| not_found(&s.name, &e))?.filter(|e| e.kind == Kind::File).ok_or_else(|| not_found(&s.name, &io::ErrorKind::NotFound.into()))?;
                    w.add(Found { source, path: s.name.as_str().into(), folder: false, size: e.size, mtime_ms: e.mtime_ms, exec: e.exec })?;
                    continue;
                }
                At::Folder(dir) => dir,
            };
            w.add(Found { source, path: s.name.as_str().into(), folder: true, size: 0, mtime_ms: 0, exec: false })?;
            let mut todo = vec![String::new()];
            while let Some(rel) = todo.pop() {
                if gone.load(Ordering::Relaxed) {
                    return Err(CliError::new("interrupted", "cancelled"));
                }
                let here = if rel.is_empty() { s.name.clone() } else { format!("{}/{rel}", s.name) };
                let listed = top.sub(Path::new(&rel), false).and_then(|dir| dir.list(MAX_ENTRIES + 1 - w.found.len()).map(|l| (dir, l)));
                let (dir, (entries, more)) = match listed {
                    Ok(l) => l,
                    Err(e) => {
                        w.failed.add(&here, io_code(&e));
                        continue;
                    }
                };
                if more {
                    return Err(CliError::new("too_large", format!("more than {MAX_ENTRIES} files and folders in one command; send the folders inside it one by one")));
                }
                for e in entries {
                    let path = format!("{here}/{}", e.name);
                    let folder = e.kind == Kind::Dir;
                    // This command's own partials, from a transfer into this folder.
                    if exclude.matches(&path, folder) || bridgey_core::resume::valid_part(&e.name) {
                        continue;
                    }
                    if !matches!(e.kind, Kind::File | Kind::Dir) {
                        w.left += 1;
                    } else if dir.blocks(&e.name) {
                        w.closed.add(&printable(&path, names::MAX_PATH));
                    } else if !names::valid(&path) {
                        w.failed.add(&printable(&path, names::MAX_PATH), "bad_name");
                    } else {
                        if folder {
                            todo.push(path[s.name.len() + 1..].to_string());
                        }
                        w.add(Found { source, path: path.into(), folder, size: e.size, mtime_ms: if folder { 0 } else { e.mtime_ms }, exec: e.exec })?;
                    }
                }
            }
        }
        Ok(w)
    }
}

/// `bridgey send PATH... MACHINE:FOLDER`.
pub async fn for_put(engine: &Arc<Engine>, host: &Arc<dyn Host>, peer: &Peer, args: &Value, events: &mpsc::UnboundedSender<Value>, stop: &Stop) -> Result<Tally, CliError> {
    let paths = super::args_paths(args)?;
    let exclude = Exclude::new(&super::args_exclude(args)).map_err(|e| CliError::new("usage", e))?;
    let if_exists = IfExists::parse(&args["ifExists"])?;
    let dest = args["dest"].as_str().unwrap_or("").to_string();
    let put = json!({"dest": dest, "trailingSlash": dest.is_empty() || dest.ends_with('/'), "ifExists": if_exists.word(), "caller": super::label(args)});
    let id = crypto::uuid4();
    // So that `cancel` from the other machine and `forget` here reach it.
    let key = super::key(&peer.device_id, &id);
    engine.lock().outgoing.insert(key.clone(), stop.clone());
    let _gone = Finally(|| {
        engine.lock().outgoing.remove(&key);
    });
    let h = host.clone();
    let open = move || {
        let policy = h.config().and_then(|c| h.policy(&c)).map_err(|e| CliError::new("failed", e))?;
        paths.iter().map(|p| open_own(&policy, p)).collect()
    };
    let work = Batch::run(engine, host, peer, &id, put, None, if_exists, Some(events.clone()), open, exclude);
    let r = tokio::select! {
        r = work => r.map(|(t, _)| t),
        why = stop.stopped() => Err(Stop::error(why, &peer.name)),
    };
    if r.is_err() {
        engine.tell_cancelled(host, &peer.device_id, &id);
    }
    r
}

/// What another machine's `bridgey get` asked for: the tally, and how many of its failures were never in the list of
/// files. Also gives the folder it came from, for the log.
#[allow(clippy::too_many_arguments)]
pub async fn for_get(engine: &Arc<Engine>, host: &Arc<dyn Host>, peer: &Peer, config: Config, id: &str, paths: Vec<String>, exclude: Vec<String>, stop: &Stop) -> (String, Result<(Tally, u64), CliError>) {
    let folder = match paths.as_slice() {
        [one] => one.clone(),
        many => format!("{} and {} more", many.first().map(String::as_str).unwrap_or(""), many.len().saturating_sub(1)),
    };
    let folder = printable(&folder, 1024);
    if paths.is_empty() || paths.len() > MAX_SOURCES {
        return (folder, Err(CliError::new("usage", format!("name 1 to {MAX_SOURCES} paths"))));
    }
    let exclude = match Exclude::new(&exclude) {
        Ok(e) => e,
        Err(e) => return (folder, Err(CliError::new("usage", e))),
    };
    let (h, c) = (host.clone(), config.clone());
    // A file is logged by the folder it is in: the log has no file names.
    let logged = Arc::new(Mutex::new(folder));
    let log = logged.clone();
    let open = move || {
        let policy = h.policy(&c).map_err(|e| CliError::new("failed", e))?;
        let sources: Vec<Source> = paths.iter().map(|p| open_asked(&policy, p)).collect::<Result<_, CliError>>()?;
        if let Some(first) = sources.first() {
            let (At::Folder(dir) | At::File(dir, _)) = &first.at;
            let more = if sources.len() > 1 { format!(" and {} more", sources.len() - 1) } else { String::new() };
            *log.lock().unwrap() = format!("{}{more}", dir.path().display());
        }
        Ok(sources)
    };
    let work = Batch::run(engine, host, peer, id, json!({}), Some(config), IfExists::Error, None, open, exclude);
    let r = tokio::select! {
        r = work => r,
        why = stop.stopped() => Err(Stop::error(why, &peer.name)),
    };
    let folder = logged.lock().unwrap().clone();
    (folder, r)
}

/// How one try at one file ended.
enum End {
    Done,
    /// Worth another try; the wait before it.
    Again(&'static str, Duration),
    Failed(&'static str),
    /// The session went with it.
    Lost,
}

impl Batch {
    /// The whole batch: the tally, and how many of its failures were never in the list of files.
    #[allow(clippy::too_many_arguments)]
    async fn run(
        engine: &Arc<Engine>, host: &Arc<dyn Host>, peer: &Peer, id: &str, mut put: Value, for_get: Option<Config>, if_exists: IfExists, events: Option<mpsc::UnboundedSender<Value>>,
        open: impl FnOnce() -> Result<Vec<Source>, CliError> + Send + 'static, exclude: Exclude,
    ) -> Result<(Tally, u64), CliError> {
        let gone = Arc::new(AtomicBool::new(false));
        let stopping = gone.clone();
        let _stop = Finally(|| gone.store(true, Ordering::Relaxed));
        let (sources, walked) = tokio::task::spawn_blocking(move || {
            let sources = open()?;
            super::distinct(&sources.iter().map(|s| s.name.clone()).collect::<Vec<_>>())?;
            let walked = Walked::walk(&sources, &exclude, &stopping)?;
            Ok::<_, CliError>((sources, walked))
        })
        .await
        .map_err(|_| CliError::new("failed", "stopped"))??;
        let count = walked.found.iter().filter(|f| !f.folder).count();
        let title = if sources.len() == 1 { sources[0].name.clone() } else { format!("{count} files") };
        put["op"] = json!("put");
        put["batch"] = json!(id);
        put["single"] = json!(sources.len() == 1);
        put["sourceKind"] = json!(if matches!(sources[0].at, At::Folder(_)) { "dir" } else { "file" });
        put["sourceName"] = json!(sources[0].name);
        put["files"] = json!(count);
        put["bytes"] = json!(walked.found.iter().map(|f| f.size).sum::<u64>());
        let mut b = Batch {
            engine: engine.clone(),
            host: host.clone(),
            peer: peer.clone(),
            id: id.to_string(),
            put,
            for_get: for_get.is_some(),
            if_exists,
            events,
            reader: Arc::new(Reader { engine: engine.clone(), host: host.clone(), peer: peer.device_id.clone(), for_get, sources }),
            todo: vec![Todo::Unknown; walked.found.len()],
            found: walked.found,
            same: Vec::new(),
            hashed: HashMap::new(),
            arrived: HashMap::new(),
            root: String::new(),
            title,
            started_at: now_ms(),
            files: 0,
            bytes: 0,
            renamed: 0,
            failed: walked.failed.clone(),
            live: AtomicU64::new(0),
            reached: AtomicU64::new(0),
        };
        // The row ends whichever way this does, being dropped included.
        let row = Arc::new(Mutex::new(None::<TransferInfo>));
        let ending = row.clone();
        let _row = Finally(|| {
            if let Some(mut info) = ending.lock().unwrap().take() {
                (info.state, info.ended_at) = ("interrupted".into(), Some(now_ms()));
                host.transfer(info);
            }
        });
        let info = b.row("sending");
        *row.lock().unwrap() = Some(info.clone());
        host.transfer(info);
        b.go(&row).await?;
        *row.lock().unwrap() = None;
        host.transfer(b.row("done"));
        let skipped = b.found.iter().zip(&b.todo).filter(|(f, t)| !f.folder && **t == Todo::Skip).count() as u64;
        let one_file = matches!(b.reader.sources.as_slice(), [Source { at: At::File(..), .. }]);
        let folder = Path::new(&b.root).parent().filter(|_| one_file).map(|p| p.display().to_string()).unwrap_or_else(|| b.root.clone());
        let t = Tally { root: std::mem::take(&mut b.root), folder, files: b.files, bytes: b.bytes, skipped, renamed: b.renamed, left: walked.left, closed: walked.closed, failed: std::mem::take(&mut b.failed) };
        Ok((t, walked.failed.count()))
    }

    fn row(&self, state: &str) -> TransferInfo {
        super::row(&self.id, &self.peer, self.title.clone(), self.live.load(Ordering::Relaxed), self.wanted().1, state, self.started_at, false, "")
    }

    /// Files and bytes that go, or went.
    fn wanted(&self) -> (u64, u64) {
        self.found.iter().zip(&self.todo).filter(|(_, t)| matches!(t, Todo::Send { .. } | Todo::Done { .. })).fold((0, 0), |(n, b), (f, _)| (n + 1, b + f.size))
    }

    fn event(&self, v: Value) {
        if let Some(events) = &self.events {
            let _ = events.send(v);
        }
    }

    fn fail(&mut self, i: usize, code: &'static str) {
        self.todo[i] = Todo::Failed;
        self.failed.add(&self.found[i].path, code);
    }

    async fn go(&mut self, row: &Mutex<Option<TransferInfo>>) -> Result<(), CliError> {
        let mut h = self.engine.reach(&self.host, &self.peer, self.host.patience()).await?;
        let (mut planned, mut told) = (false, false);
        let (mut losses, mut seen) = (0, 0);
        loop {
            match self.once(&h, &mut planned, &mut told, row).await {
                Ok(()) => return Ok(()),
                Err(Lost::Refused(e)) => return Err(e),
                Err(Lost::Session) => {}
            }
            // Further than the last time: the next loss is the first again. One large file may take many sessions.
            let here = self.reached.swap(0, Ordering::Relaxed).max(self.bytes);
            losses = if here > seen { 1 } else { losses + 1 };
            seen = seen.max(here);
            // What was under way is not counted until the receiver says how much of it it kept.
            self.live.store(self.bytes, Ordering::Relaxed);
            if losses > MAX_LOSSES {
                return Err(super::interrupted(&self.peer.name));
            }
            self.event(json!({"event": "reconnecting"}));
            h = self.engine.reach_again(&self.host, &self.peer).await?;
        }
    }

    /// As far as one session goes.
    async fn once(&mut self, h: &Handle, planned: &mut bool, told: &mut bool, row: &Mutex<Option<TransferInfo>>) -> Result<(), Lost> {
        let mut put = self.put.clone();
        put["resume"] = json!(*planned);
        let v = self.engine.ask(&self.peer.device_id, h, put).await?.pop().unwrap_or(Value::Null);
        self.root = printable(v["root"].as_str().unwrap_or(""), 4096);
        if self.for_get {
            // The other machine's person chose it.
            self.if_exists = IfExists::parse(&v["ifExists"]).map_err(Lost::Refused)?;
        }
        if v["resumed"] != true {
            self.plan(h).await?;
            *planned = true;
        }
        self.compare(h).await?;
        self.tell_same(h).await?;
        if !std::mem::replace(told, true) {
            let (files, bytes) = self.wanted();
            let skipped = self.found.iter().zip(&self.todo).filter(|(f, t)| !f.folder && **t == Todo::Skip).count();
            self.event(json!({"event": "plan", "files": files, "bytes": bytes, "skipped": skipped}));
        }
        self.transfer(h, row).await?;
        // Only this says that the files are saved: until then the receiver may hold small ones back, and a power cut there
        // may take them. Not heard, it is asked again on the next session.
        let parts = match self.engine.ask(&self.peer.device_id, h, json!({"op": "finish", "batch": self.id})).await {
            Err(Lost::Refused(e)) if e.code == "unknown_batch" => {
                *planned = false;
                return Err(Lost::Session);
            }
            r => r?,
        };
        for v in parts.iter().filter_map(|p| p["unsaved"].as_array()).flatten() {
            let (Some(i), Some(code)) = (v[0].as_u64().and_then(|i| usize::try_from(i).ok()), v[1].as_str()) else { continue };
            let Some(Todo::Done { renamed }) = self.todo.get(i).cloned() else { continue };
            self.undo(i, renamed);
            self.fail(i, known(code));
        }
        Ok(())
    }

    /// A file that arrived does not count after all.
    fn undo(&mut self, i: usize, renamed: bool) {
        self.files -= 1;
        self.bytes -= self.found[i].size;
        self.renamed -= u64::from(renamed);
    }

    fn done(&mut self, i: usize, renamed: bool) {
        self.todo[i] = Todo::Done { renamed };
        self.files += 1;
        self.bytes += self.found[i].size;
        self.renamed += u64::from(renamed);
    }

    // region The plan

    async fn plan(&mut self, h: &Handle) -> Result<(), Lost> {
        for i in 0..self.todo.len() {
            match self.todo[i] {
                Todo::Failed => continue,
                // The receiver does not know the batch any more, so it may not have kept the file either: its list says.
                Todo::Done { renamed } => {
                    self.undo(i, renamed);
                    self.arrived.insert(i, renamed);
                }
                _ => {}
            }
            self.todo[i] = Todo::Unknown;
        }
        self.same.clear();
        let engine = self.engine.clone();
        let peer = self.peer.device_id.clone();
        let mut asking = FuturesUnordered::new();
        let (mut next, mut seq) = (0, 0);
        loop {
            while asking.len() < PLANNING && next < self.found.len() {
                let first = next;
                let (mut entries, mut size) = (Vec::new(), 0);
                while let Some(f) = self.found.get(next).filter(|_| entries.len() < PER_MESSAGE) {
                    let e = json!({"i": next, "path": f.path, "kind": if f.folder { "dir" } else { "file" }, "size": f.size, "mtimeMs": f.mtime_ms, "exec": f.exec});
                    size += e.to_string().len() + 1;
                    // One entry always fits: a path is at most 1,024 bytes.
                    if size > FILL && !entries.is_empty() {
                        break;
                    }
                    entries.push(e);
                    next += 1;
                }
                let body = json!({"op": "entries", "batch": self.id, "seq": seq, "last": next == self.found.len(), "entries": entries});
                seq += 1;
                let (engine, peer, last) = (&engine, &peer, next);
                asking.push(async move { engine.ask(peer, h, body).await.map(|parts| (first..last, parts)) });
            }
            let Some(r) = asking.next().await else { return Ok(()) };
            let (range, parts) = r?;
            for act in parts.iter().filter_map(|p| p["plan"].as_array()).flatten() {
                let Some(i) = act["i"].as_u64().and_then(|i| usize::try_from(i).ok()).filter(|i| range.contains(i)) else { continue };
                if self.todo[i] != Todo::Unknown {
                    continue;
                }
                match act["do"].as_str().unwrap_or("") {
                    "skip" => match self.arrived.get(&i).copied() {
                        Some(renamed) => self.done(i, renamed),
                        None => self.todo[i] = Todo::Skip,
                    },
                    "send" if !self.found[i].folder => self.todo[i] = Todo::Send { renamed: act["renamed"] == true },
                    "hash" if !self.found[i].folder => self.todo[i] = Todo::Compare(act["sha256"].as_str().unwrap_or("").chars().take(44).collect()),
                    "exists" => self.fail(i, "exists"),
                    _ => self.fail(i, known(act["code"].as_str().unwrap_or(""))),
                }
            }
            for i in range {
                if self.todo[i] == Todo::Unknown {
                    self.fail(i, "transfer_failed");
                }
            }
        }
    }

    /// Files of the same size and another time: equal ones are skipped, different ones go by `ifExists`. This can take
    /// hours for very large files, so the receiver hears from time to time that this end is still there.
    async fn compare(&mut self, h: &Handle) -> Result<(), Lost> {
        let mut told = tokio::time::Instant::now();
        for i in 0..self.todo.len() {
            let Todo::Compare(theirs) = &self.todo[i] else { continue };
            let theirs = theirs.clone();
            let ours = match self.hashed.get(&i) {
                Some(ours) => Ok(ours.clone()),
                None => {
                    let hashing = prepare(self.reader.clone(), self.found[i].source, self.found[i].path.to_string());
                    tokio::pin!(hashing);
                    loop {
                        tokio::select! {
                            r = &mut hashing => break r.map(|(_, p)| if p.size == self.found[i].size { p.sha256 } else { String::new() }),
                            () = tokio::time::sleep_until(told + STILL_HERE) => {
                                self.engine.ask(&self.peer.device_id, h, json!({"op": "same", "batch": self.id, "i": []})).await?;
                                told = tokio::time::Instant::now();
                            }
                        }
                    }
                }
            };
            match ours {
                Ok(ours) if ours == theirs => {
                    self.todo[i] = Todo::Skip;
                    self.same.push(i);
                    self.hashed.insert(i, ours);
                }
                Ok(ours) => {
                    self.hashed.insert(i, ours);
                    match self.if_exists {
                        IfExists::Replace => self.todo[i] = Todo::Send { renamed: false },
                        IfExists::Rename => self.todo[i] = Todo::Send { renamed: true },
                        IfExists::Skip => self.todo[i] = Todo::Skip,
                        IfExists::Error => self.fail(i, "exists"),
                    }
                }
                Err(code) => self.fail(i, code),
            }
        }
        Ok(())
    }

    async fn tell_same(&mut self, h: &Handle) -> Result<(), Lost> {
        while !self.same.is_empty() {
            let n = self.same.len().min(PER_MESSAGE);
            self.engine.ask(&self.peer.device_id, h, json!({"op": "same", "batch": self.id, "i": self.same[..n]})).await?;
            self.same.drain(..n);
        }
        Ok(())
    }

    // endregion

    // region The files

    async fn transfer(&mut self, h: &Handle, row: &Mutex<Option<TransferInfo>>) -> Result<(), Lost> {
        let mut queue: VecDeque<(usize, Duration)> = self.todo.iter().enumerate().filter(|(_, t)| matches!(t, Todo::Send { .. })).map(|(i, _)| (i, Duration::ZERO)).collect();
        let (files, total) = self.wanted();
        let (features, switches) = (self.host.features(&self.peer.device_id), self.host.switches());
        let pacer = Arc::new(Mutex::new(Pacer::new(true, fast::CHUNK, None)));
        let mut tries: HashMap<usize, (u32, u32)> = HashMap::new();
        let mut tag = 0;
        let mut tick = super::ticks();
        let mut speed = Speed::default();
        let me = self.host.name();
        // How each file ended, written down once the futures that borrow this batch are gone.
        let mut ended: Vec<(usize, Result<(), &'static str>)> = Vec::new();
        let (mut done, mut lost) = (0, false);
        {
            let this = &*self;
            let mut sending = FuturesUnordered::new();
            while !lost {
                while sending.len() < AT_ONCE {
                    let Some((i, wait)) = queue.pop_front() else { break };
                    tag += 1;
                    sending.push(this.file(h, i, wait, tag, pacer.clone(), &features, switches, &me));
                }
                if sending.is_empty() {
                    break;
                }
                tokio::select! {
                    Some((i, end)) = sending.next() => match end {
                        End::Done => {
                            done += 1;
                            ended.push((i, Ok(())));
                        }
                        End::Lost => lost = true,
                        End::Failed(code) => ended.push((i, Err(code))),
                        End::Again(code, wait) => {
                            let t = tries.entry(i).or_default();
                            let (count, most) = if code == "busy" { (&mut t.1, BUSY_TRIES) } else { (&mut t.0, TRIES) };
                            *count += 1;
                            if *count < most {
                                queue.push_back((i, wait));
                            } else {
                                ended.push((i, Err(known(code))));
                            }
                        }
                    },
                    _ = tick.tick() => {
                        lost = !h.is_open();
                        let here = this.live.load(Ordering::Relaxed);
                        this.event(speed.event(&this.host, &this.peer.device_id, files, this.files + done, here, total));
                        let info = super::row(&this.id, &this.peer, this.title.clone(), here, total, "sending", this.started_at, false, "");
                        *row.lock().unwrap() = Some(info.clone());
                        this.host.transfer(info);
                    }
                }
            }
        }
        for (i, how) in ended {
            match how {
                Ok(()) => self.done(i, self.todo[i] == (Todo::Send { renamed: true })),
                Err(code) => self.fail(i, code),
            }
        }
        if lost {
            return Err(Lost::Session);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn file(&self, h: &Handle, i: usize, wait: Duration, tag: u64, pacer: Arc<Mutex<Pacer>>, features: &Map<String, Value>, switches: Switches, me: &str) -> (usize, End) {
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        (i, self.try_file(h, i, tag, pacer, features, switches, me).await)
    }

    #[allow(clippy::too_many_arguments)]
    async fn try_file(&self, h: &Handle, i: usize, tag: u64, pacer: Arc<Mutex<Pacer>>, features: &Map<String, Value>, switches: Switches, me: &str) -> End {
        let f = &self.found[i];
        let (file, prepared) = match prepare(self.reader.clone(), f.source, f.path.to_string()).await {
            Ok(p) => p,
            Err(code) => return End::Failed(code),
        };
        if prepared.size != f.size {
            return End::Failed("file_changed");
        }
        if prepared.size > files::send_limit(features) {
            return End::Failed("too_large");
        }
        let (id, offer) = (crypto::uuid4(), crypto::uuid4());
        let key = super::key(&self.peer.device_id, &id);
        let (tx, mut rx) = mpsc::unbounded_channel();
        self.engine.lock().files.insert(key.clone(), (h.local_id, tx));
        let _gone = Finally(|| {
            self.engine.lock().files.remove(&key);
        });
        let name = names::split(&f.path).1;
        let o = files::Outgoing {
            transfer_id: &id,
            offer_id: &offer,
            path: Path::new(name),
            name,
            mime: bridgey_core::transfer::mime_for(name),
            file: &prepared,
            plan: Plan::new(features, f.size, switches),
            peer_name: &self.peer.name,
            me,
        };
        let batch = InBatch { file, machine: json!({"batch": self.id, "i": i}), pacer, tag };
        let here = AtomicU64::new(0);
        let progress = |p: Progress| {
            let (Progress::Accepted { from: now } | Progress::Sent(now)) = p;
            let before = here.swap(now, Ordering::Relaxed);
            let step = now.wrapping_sub(before);
            let live = self.live.fetch_add(step, Ordering::Relaxed).wrapping_add(step);
            self.reached.fetch_max(live, Ordering::Relaxed);
        };
        let r = files::send_with(h, &mut rx, &o, Some(batch), &progress).await;
        let Err(e) = r else { return End::Done };
        // An earlier session brought it and only the answer was lost.
        if e.code.as_deref() == Some("saved") {
            progress(Progress::Sent(f.size));
            return End::Done;
        }
        progress(Progress::Sent(0));
        if !h.is_open() {
            return End::Lost;
        }
        let stalled = e.state == "interrupted" || e.error.code == "timeout";
        match e.code.as_deref() {
            Some("busy") => End::Again("busy", BUSY_WAIT),
            Some("verification_failed") => End::Again("verification_failed", Duration::ZERO),
            // The batch is gone there: nothing else in it will be taken either.
            Some("unknown_batch") => End::Lost,
            Some(code) => End::Failed(known(code)),
            None if stalled => {
                // The receiver would keep it open for more.
                h.send_outer("files.cancel", &id, None);
                End::Again("stalled", BUSY_WAIT)
            }
            None => End::Failed("transfer_failed"),
        }
    }

    // endregion
}
