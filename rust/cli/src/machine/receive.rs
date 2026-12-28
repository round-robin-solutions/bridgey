//! The receiving end of a batch. It decides the place of the whole batch once (`put`), what it needs of each entry
//! (`entries`), and where each file lands (`place`, asked by the inbox for every offer). The other machine's words are
//! only ever a relative path, a size, a time and one bit.

use super::disk::{self, Volumes};
use super::names::{self, Mark};
use super::{io_code, unknown_batch, Answer, Engine, Failures, Host, IfExists, Tally, AT_ONCE, FILL, MAX_BATCHES, MAX_ENTRIES, MAX_NAMES, PER_MESSAGE, WORKING_EVERY};
use crate::config::Config;
use crate::crypto;
use crate::daemon::TransferInfo;
use crate::errors::CliError;
use crate::files::Place;
use crate::policy::{Access, Allowed, Policy};
use crate::safedir::{Kind, SafeDir};
use crate::session::printable;
use crate::store::Peer;
use crate::time::now_ms;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Notify};

/// How long a batch waits for its sender to come back: a little longer than the sender goes on trying.
const ABANDONED: Duration = Duration::from_secs(90);
/// How long a batch may do nothing on a live session. Its sender may be hashing a very large file.
const IDLE: Duration = Duration::from_secs(60 * 60);
/// Requests of one batch waiting for their turn. The sender keeps four on the way.
const QUEUE: usize = 16;
/// How long a small file waits for others before its group goes to the disk.
const GATHER: Duration = Duration::from_secs(1);
/// Pairs of an entry and a code in one part of the answer to `finish`.
const PER_PART: usize = 1000;

/// A get this end's command waits for: the only thing that lets a machine write here without the right to, and it
/// settles where, what the files may be called and what happens to the ones that are there.
pub struct Expected {
    pub dest: String,
    pub if_exists: IfExists,
    pub names: Vec<String>,
    pub batch: Mutex<Option<Arc<Batch>>>,
}

pub enum Work {
    Entries(Answer, Value, Config),
    Same(Answer, Value),
    Finish(Answer),
}

/// The folder a batch lands in.
enum Base {
    /// For a put: every folder beneath it goes through the policy again, links in it included.
    Allowed(RwLock<Held>, String),
    /// For a get: the folder the person here named. Beneath it no link is followed.
    Chosen(Box<Policy>, Allowed, OnceLock<SafeDir>),
}

/// The policy a batch goes by, and the folders it was made from.
struct Held {
    policy: Policy,
    folders: Vec<String>,
    at: Instant,
}

impl Held {
    fn new(host: &dyn Host, config: &Config) -> Result<Held, String> {
        Ok(Held { policy: host.policy(config)?, folders: config.machine_folders(), at: Instant::now() })
    }
}

impl Base {
    fn open(&self, rel: &str, create: bool) -> Result<SafeDir, &'static str> {
        match self {
            Base::Allowed(held, folder) => {
                let policy = &held.read().unwrap().policy;
                let text = if rel.is_empty() { folder.clone() } else { format!("{folder}/{rel}") };
                let at = policy.resolve(&text, Access::Write).map_err(|e| refusal(&e))?;
                policy.open(&at, create).map_err(|e| io_code(&e))
            }
            Base::Chosen(policy, at, top) => {
                if top.get().is_none() {
                    let _ = top.set(policy.open(at, create).map_err(|e| io_code(&e))?);
                }
                top.get().ok_or("storage")?.sub(Path::new(rel), create).map_err(|e| io_code(&e))
            }
        }
    }

    /// Whether `rel` may be written, for a place that is not there yet.
    fn check(&self, rel: &str) -> Result<(), &'static str> {
        match self {
            Base::Allowed(held, folder) => held.read().unwrap().policy.resolve(&format!("{folder}/{rel}"), Access::Write).map(|_| ()).map_err(|e| refusal(&e)),
            // Asked again when the folder is made, by the handle itself.
            Base::Chosen(..) => Ok(()),
        }
    }
}

fn refusal(e: &CliError) -> &'static str {
    match e.code.as_str() {
        "path_blocked" => "path_blocked",
        "path_not_allowed" => "path_not_allowed",
        _ => "bad_name",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// A folder, skipped, refused or left alone: nothing more comes for it.
    Settled,
    /// Wanted; `why` is how the last try ended.
    /// `told`: the sender had heard that it arrived, so `finish` has to take that back.
    Want { replace: bool, why: Option<&'static str>, told: bool },
    /// Its hash went to the sender. Different means `if_exists`; not a word more, and it is left alone.
    Compare,
    Moving,
    /// Whole and checked, as a partial that waits for its group (disk.rs).
    Arrived,
    Saved,
}

/// A small file that arrived, without anything open: a group may be larger than the number of files a process may have.
struct Waiting {
    i: usize,
    part: String,
    /// Its folder beneath the base, and its name there.
    within: String,
    name: String,
    replace: bool,
    size: u64,
    volume: u64,
    inode: u64,
}

struct Item {
    path: Box<str>,
    size: u64,
    mtime_ms: u64,
    exec: bool,
    state: State,
}

/// What only the planning needs.
#[derive(Default)]
struct Names {
    /// Every path, folded: two entries for one name are never merged.
    taken: HashSet<Mark>,
    /// The folders that were made or found, as they were spelled. An entry needs its folder here.
    folders: HashSet<Mark>,
    bytes: usize,
    next_seq: u64,
}

struct Stage {
    items: Vec<Item>,
    sealed: bool,
    finished: bool,
    moving: usize,
    waiting: Vec<Waiting>,
    waiting_since: Instant,
    /// Files with their name, and the ones that wait for it.
    here: u64,
    /// The folders that got new names since those were last put on the disk.
    named: BTreeSet<String>,
    /// What the plan asked for.
    wanted: u64,
    wanted_bytes: u64,
    saved: u64,
    saved_bytes: u64,
    skipped: u64,
    renamed: u64,
    failed: Failures,
    /// Paths saved in this batch, kept when the sender has to plan it again.
    done: HashSet<Mark>,
    touched: Instant,
    shown: Instant,
}

pub struct Batch {
    pub peer: Peer,
    pub id: String,
    /// It answers a get from here.
    pub ours: bool,
    base: Base,
    /// The source's own name gives way to this one: a single source sent to a new name.
    rename: Option<String>,
    /// The only names there may be at the top.
    tops: Option<Vec<String>>,
    /// Where it lands, for people.
    pub root: String,
    /// The folder of that, for the log.
    pub folder: String,
    pub caller: String,
    title: String,
    if_exists: IfExists,
    started_at: u64,
    over: AtomicBool,
    /// Bytes here so far, of finished files and of those on the way.
    live: AtomicU64,
    names: Mutex<Names>,
    volumes: Volumes,
    /// A group is full.
    full: Notify,
    st: Mutex<Stage>,
    work: mpsc::Sender<Work>,
}

/// What a sealed plan came to, and how far it is.
pub struct Planned {
    pub files: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub saved: u64,
    pub here: u64,
}

/// `put`: a new batch, or the sender of a known one coming back after a dropped session.
pub async fn put(engine: &Arc<Engine>, peer: Peer, config: &Config, id: String, p: &Value, expected: Option<Arc<Expected>>) -> Result<Value, CliError> {
    let host = engine.host()?;
    let key = super::key(&peer.device_id, &id);
    let known = engine.lock().incoming.get(&key).cloned();
    let answer = |b: &Batch, resumed: bool| b.place_json(resumed);
    if let Some(b) = &known {
        // Its sender has the whole plan as well, so both go on from there.
        if p["resume"] == true && b.lock().sealed && !b.over() {
            b.lock().touched = Instant::now();
            return Ok(answer(b, true));
        }
    }
    let single = p["single"] == true;
    let folder_source = p["sourceKind"] == "dir";
    let source = p["sourceName"].as_str().unwrap_or("").to_string();
    if single && !names::component(&source) {
        return Err(CliError::new("usage", "the source has no name"));
    }
    if let Some(e) = &expected {
        // What the person here asked for, whatever the other machine says it is sending.
        if single != (e.names.len() == 1) || (single && source != e.names[0]) {
            return Err(CliError::new("usage", "that is not what was asked for"));
        }
    }
    let (dest, trailing, if_exists) = match &expected {
        Some(e) => (e.dest.clone(), e.dest.ends_with('/'), e.if_exists),
        None => {
            // Without a place it answers a get, and that get is over.
            let dest = p["dest"].as_str().ok_or_else(unknown_batch)?.to_string();
            let trailing = p["trailingSlash"] == true || dest.is_empty() || dest.ends_with('/');
            (dest, trailing, IfExists::parse(&p["ifExists"])?)
        }
    };
    let ours = expected.is_some();
    let (h, s, c) = (host.clone(), source.clone(), config.clone());
    let place = tokio::task::spawn_blocking(move || settle(&*h, &c, ours, &dest, trailing, single, folder_source, &s)).await.map_err(|_| CliError::new("failed", "stopped"))??;
    let (work, queue) = mpsc::channel(QUEUE);
    let now = Instant::now();
    let mut stage = Stage {
        items: Vec::new(),
        sealed: false,
        finished: false,
        moving: 0,
        waiting: Vec::new(),
        waiting_since: now,
        here: 0,
        named: BTreeSet::new(),
        wanted: 0,
        wanted_bytes: 0,
        saved: 0,
        saved_bytes: 0,
        skipped: 0,
        renamed: 0,
        failed: Failures::default(),
        done: HashSet::new(),
        touched: now,
        shown: now,
    };
    if let Some(old) = known {
        // Planned again from the start. What it saved stays saved, and is not counted as skipped. The old one stops
        // first, with the files it still had on the way.
        old.over.store(true, Ordering::Relaxed);
        if let Some(inbox) = engine.inbox.get() {
            inbox.drop_batch(&peer.device_id, &id);
        }
        let o = old.clone();
        let _ = tokio::task::spawn_blocking(move || o.discard()).await;
        let mut old = old.lock();
        (stage.saved, stage.saved_bytes, stage.renamed, stage.here) = (old.saved, old.saved_bytes, old.renamed, old.saved);
        stage.done = std::mem::take(&mut old.done);
        stage.named = std::mem::take(&mut old.named);
    }
    let title = if single { source } else { format!("{} files", p["files"].as_u64().unwrap_or(0)) };
    let batch = Arc::new(Batch {
        ours,
        base: place.base,
        rename: place.rename,
        tops: match &expected {
            Some(e) => Some(e.names.clone()),
            None => single.then(|| vec![title.clone()]),
        },
        root: place.root,
        folder: place.folder,
        caller: printable(p["caller"].as_str().unwrap_or(""), 64),
        title,
        if_exists,
        started_at: now_ms(),
        over: AtomicBool::new(false),
        live: AtomicU64::new(stage.saved_bytes),
        names: Mutex::default(),
        volumes: Volumes::default(),
        full: Notify::new(),
        st: Mutex::new(stage),
        work,
        peer,
        id,
    });
    {
        let mut st = engine.lock();
        if !st.incoming.contains_key(&key) && st.incoming.keys().filter(|k| super::of_peer(k, &batch.peer.device_id)).count() >= MAX_BATCHES {
            return Err(CliError::new("rate_limited", "too many transfers at once"));
        }
        // The command may have gone while the place was looked up.
        if ours && !st.expected.contains_key(&key) {
            return Err(unknown_batch());
        }
        // The same batch twice at once: the last one counts, and the other must not go on by itself.
        if let Some(other) = st.incoming.insert(key, batch.clone()) {
            other.close();
        }
    }
    // From here on it counts as work, so a background process that stops when unused does not.
    host.transfer(batch.row("receiving"));
    if let Some(e) = expected {
        *e.batch.lock().unwrap() = Some(batch.clone());
    }
    tokio::spawn(batch.clone().run(engine.clone(), queue));
    Ok(answer(&batch, false))
}

struct Settled {
    base: Base,
    rename: Option<String>,
    root: String,
    folder: String,
}

/// Where a batch lands, as `cp -r` has it: into a folder that is there, or one named with a slash at the end; else the
/// single source gets the last name of `dest`.
#[allow(clippy::too_many_arguments)]
fn settle(host: &dyn Host, config: &Config, ours: bool, dest: &str, trailing: bool, single: bool, folder_source: bool, source: &str) -> Result<Settled, CliError> {
    let failed = |code: &'static str| CliError::new(code, format!("{dest}: {}", super::words(code)));
    let held = Held::new(host, config).map_err(|e| CliError::new("failed", e))?;
    let at = if ours { Policy::local(Path::new(dest)).map_err(|e| failed(io_code(&e)))? } else { held.policy.resolve(dest, Access::Write)? };
    let (opened, path) = (held.policy.open(&at, false), at.path());
    // Without the slash that an empty rest leaves at the end.
    let path: PathBuf = path.components().collect();
    let into = match opened {
        Ok(_) => true,
        Err(e) => match io_code(&e) {
            "not_found" => trailing || !single,
            // A file is there: another file may take its name, as `if_exists` says.
            "not_a_folder" if single && !folder_source && !trailing => false,
            "not_a_folder" => return Err(CliError::new("usage", format!("{dest} is not a folder"))),
            code => return Err(failed(code)),
        },
    };
    let text = |p: &Path| p.to_str().map(str::to_string).ok_or_else(|| CliError::new("usage", format!("{dest}: the name of a folder there is not readable text")));
    let (top, rename) = if into {
        (path.clone(), None)
    } else {
        let name = path.file_name().and_then(|n| n.to_str()).filter(|n| names::component(n)).ok_or_else(|| failed("bad_name"))?;
        (path.parent().unwrap_or(Path::new("/")).to_path_buf(), Some(name.to_string()))
    };
    let root = match (&rename, single) {
        (None, true) => text(&path.join(source))?,
        _ => text(&path)?,
    };
    let folder = if rename.is_some() && !folder_source { text(&top)? } else { text(&path)? };
    let base = if ours {
        let at = Policy::local(&top).map_err(|e| failed(io_code(&e)))?;
        Base::Chosen(Box::new(held.policy), at, OnceLock::new())
    } else {
        Base::Allowed(RwLock::new(held), text(&top)?)
    };
    Ok(Settled { base, rename, root, folder })
}

/// One entry's answer in the plan, and what the batch remembers of it.
struct Verdict {
    state: State,
    act: Value,
    code: Option<&'static str>,
}

impl Verdict {
    fn new(state: State, act: Value) -> Verdict {
        Verdict { state, act, code: None }
    }

    fn refused(code: &'static str) -> Verdict {
        Verdict { state: State::Settled, act: json!({"do": "refused", "code": code}), code: Some(code) }
    }
}

impl Batch {
    fn lock(&self) -> MutexGuard<'_, Stage> {
        self.st.lock().unwrap()
    }

    fn over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// The answer to `put`.
    pub fn place_json(&self, resumed: bool) -> Value {
        json!({"root": self.root, "ifExists": self.if_exists.word(), "resumed": resumed})
    }

    /// True the first time.
    pub fn close(&self) -> bool {
        !self.over.swap(true, Ordering::Relaxed)
    }

    /// Goes by the folders as they are allowed now. A changed list counts at once; links and blocked places that came
    /// since are looked for every few seconds, as building the policy takes longer than placing a small file.
    pub fn refresh(&self, host: &dyn Host, config: &Config) -> Result<(), &'static str> {
        let Base::Allowed(held, _) = &self.base else { return Ok(()) };
        let old = {
            let held = held.read().unwrap();
            held.folders != config.machine_folders() || held.at.elapsed() > Duration::from_secs(5)
        };
        if old {
            let new = Held::new(host, config).map_err(|_| "denied")?;
            *held.write().unwrap() = new;
        }
        Ok(())
    }

    pub fn queue(&self, work: Work) -> Result<(), CliError> {
        self.work.try_send(work).map_err(|_| CliError::new("rate_limited", "too many requests for this transfer at once"))
    }

    /// The path beneath the base folder that an entry's path stands for.
    fn landing(&self, path: &str) -> String {
        match (&self.rename, path.split_once('/')) {
            (Some(new), Some((_, rest))) => format!("{new}/{rest}"),
            (Some(new), None) => new.clone(),
            (None, _) => path.to_string(),
        }
    }

    /// Takes the batch's requests one after the other, puts small files on the disk in groups, and lets go of the batch
    /// when its sender does not come back.
    async fn run(self: Arc<Self>, engine: Arc<Engine>, mut queue: mpsc::Receiver<Work>) {
        let mut stashed: VecDeque<Work> = VecDeque::new();
        self.work_through(&engine, &mut queue, &mut stashed).await;
        // Nobody asks in vain: what came while the batch ended is answered too.
        queue.close();
        while let Some(work) = stashed.pop_front().or_else(|| queue.try_recv().ok()) {
            engine.late(&self, work);
        }
    }

    async fn work_through(self: &Arc<Self>, engine: &Arc<Engine>, queue: &mut mpsc::Receiver<Work>, stashed: &mut VecDeque<Work>) {
        let mut tick = super::ticks();
        let mut last_seen = Instant::now();
        while !self.over() {
            let work = match stashed.pop_front() {
                Some(w) => Some(w),
                None => tokio::select! {
                    w = queue.recv() => w,
                    () = self.full.notified() => {
                        self.working(|b| b.commit(), queue, stashed, None).await;
                        continue;
                    }
                    _ = tick.tick() => {
                        let Ok(host) = engine.host() else { return };
                        if host.session(&self.peer.device_id).is_some() {
                            last_seen = Instant::now();
                        }
                        let (idle, gathered) = {
                            let st = self.lock();
                            (st.touched.elapsed(), !st.waiting.is_empty() && st.waiting_since.elapsed() >= GATHER)
                        };
                        if gathered {
                            self.working(|b| b.commit(), queue, stashed, None).await;
                        }
                        if last_seen.elapsed() > ABANDONED || idle > IDLE {
                            engine.end(self, "interrupted");
                            return;
                        }
                        self.show(&*host);
                        continue;
                    }
                },
            };
            let Some(work) = work else { return };
            self.lock().touched = Instant::now();
            match work {
                Work::Entries(answer, p, config) => {
                    let Ok(host) = engine.host() else { return };
                    let a = answer.clone();
                    let plan = move |b: &Arc<Batch>| {
                        b.refresh(&*host, &config).map_err(|_| CliError::new("access_denied", "the folders that machines may use there cannot be read"))?;
                        b.entries(&a, &p)
                    };
                    let done = self.working(plan, queue, stashed, None).await.unwrap_or_else(|| Err(CliError::new("failed", "stopped")));
                    match done {
                        Ok(v) => answer.done(v),
                        // A plan that broke the rules ends the batch: nothing in it can be trusted to line up.
                        Err(e) => {
                            engine.end(self, &e.code);
                            answer.error(&e);
                        }
                    }
                }
                Work::Same(answer, p) => {
                    self.same(&p);
                    answer.done(json!({}));
                }
                Work::Finish(answer) => {
                    let done = self.working(|b| b.finish(), queue, stashed, Some(&answer)).await.unwrap_or_else(|| Err(CliError::new("failed", "stopped")));
                    match done {
                        Ok(parts) => {
                            // Kept for a sender that did not hear it, before the batch goes.
                            engine.finished(self, &parts);
                            engine.end(self, "ok");
                            answer.all(parts);
                        }
                        Err(e) => {
                            engine.end(self, &e.code);
                            answer.error(&e);
                        }
                    }
                }
            }
        }
    }

    /// Work on the disk, off the async threads. Requests that come meanwhile wait in `stashed`, and hear now and then that
    /// they are not forgotten: a large sync can take minutes on a slow disk.
    async fn working<T: Send + 'static>(self: &Arc<Self>, work: impl FnOnce(&Arc<Batch>) -> T + Send + 'static, queue: &mut mpsc::Receiver<Work>, stashed: &mut VecDeque<Work>, now: Option<&Answer>) -> Option<T> {
        let b = self.clone();
        let mut job = tokio::task::spawn_blocking(move || work(&b));
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + WORKING_EVERY, WORKING_EVERY);
        loop {
            tokio::select! {
                r = &mut job => return r.ok(),
                Some(w) = queue.recv(), if stashed.len() < QUEUE => stashed.push_back(w),
                _ = tick.tick() => {
                    let waiting = stashed.iter().map(|w| match w {
                        Work::Entries(a, ..) | Work::Same(a, _) | Work::Finish(a) => a,
                    });
                    now.into_iter().chain(waiting).for_each(|a| a.part(json!({})));
                }
            }
        }
    }

    // region Saving

    /// Gives the files that arrived their names, in one go: their bytes first, for all of them together (disk.rs).
    fn commit(&self) {
        let group = std::mem::take(&mut self.lock().waiting);
        if group.is_empty() {
            return;
        }
        let near: Mutex<Option<(String, Arc<SafeDir>)>> = Mutex::new(None);
        let folder = |within: &str| -> Result<Arc<SafeDir>, &'static str> {
            let mut near = near.lock().unwrap();
            if let Some((_, dir)) = near.as_ref().filter(|n| n.0 == within) {
                return Ok(dir.clone());
            }
            let dir = Arc::new(self.base.open(within, true)?);
            *near = Some((within.to_string(), dir.clone()));
            Ok(dir)
        };
        let volumes: Vec<u64> = group.iter().map(|w| w.volume).collect();
        let bad = if self.over() { Vec::new() } else { self.volumes.bytes(&volumes, |n| folder(&group[n].within).map_err(io::Error::other)?.open_file(&group[n].part)) };
        for (n, w) in group.iter().enumerate() {
            let named = folder(&w.within).and_then(|dir| {
                // Only while the partial's name still names the file that arrived.
                let holds = |name: &str| dir.open_file(name).and_then(|f| f.metadata()).is_ok_and(|m| (m.dev(), m.ino(), m.len()) == (w.volume, w.inode, w.size));
                let r = if self.over() {
                    Err("not_sent")
                } else if bad.binary_search(&n).is_ok() {
                    Err("storage")
                } else {
                    self.publish(&dir, &w.part, &w.name, w.replace, &holds)
                };
                if r.is_err() && holds(&w.part) {
                    let _ = dir.remove(&w.part);
                }
                r
            });
            self.settled(w.i, w.size, &w.within, w.replace, named, true);
        }
    }

    /// Moves a partial to its name, or with `rename` to the first free one after it. True when it got another name.
    fn publish(&self, dir: &SafeDir, part: &str, wanted: &str, replace: bool, holds: &dyn Fn(&str) -> bool) -> Result<bool, &'static str> {
        if !holds(part) {
            return Err("storage");
        }
        let mut n = 1;
        let name = loop {
            let name = bridgey_core::transfer::numbered(wanted, n);
            match dir.rename(part, &name, replace) {
                Ok(()) => break name,
                // Free when the plan was made and taken since: never over it.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && self.if_exists == IfExists::Rename && n < 10_000 => n += 1,
                Err(e) => return Err(io_code(&e)),
            }
        };
        if !holds(&name) {
            if !replace {
                let _ = dir.remove(&name);
            }
            return Err("storage");
        }
        Ok(n > 1)
    }

    /// Writes down how entry `i` ended: under its name (true: a new one), or why not.
    fn settled(&self, i: usize, size: u64, within: &str, replace: bool, how: Result<bool, &'static str>, told: bool) {
        let mut st = self.lock();
        st.touched = Instant::now();
        if how.is_ok() {
            st.saved += 1;
            st.saved_bytes += size;
            st.renamed += u64::from(how == Ok(true));
            st.named.insert(within.to_string());
        }
        if told && how.is_err() {
            st.here = st.here.saturating_sub(1);
            self.live.fetch_sub(size, Ordering::Relaxed);
        }
        // None once the batch is finished.
        let Some(item) = st.items.get_mut(i) else { return };
        match how {
            Ok(_) => {
                item.state = State::Saved;
                let mark = names::mark(&std::mem::take(&mut item.path));
                st.done.insert(mark);
            }
            Err(code) => item.state = State::Want { replace, why: Some(super::known(code)), told },
        }
    }

    /// The names given since the last time, on the disk.
    fn sync_names(&self) -> Result<(), &'static str> {
        let named = std::mem::take(&mut self.lock().named);
        if named.is_empty() || (named.len() > disk::FEW && self.volumes.names()) {
            return Ok(());
        }
        // Each folder, and the ones above it that may be new themselves.
        let mut folders: BTreeSet<&str> = BTreeSet::from([""]);
        for within in &named {
            let mut at = within.as_str();
            while !at.is_empty() && folders.insert(at) {
                at = names::split(at).0;
            }
        }
        for f in folders {
            self.base.open(f, false)?.sync().map_err(|e| io_code(&e))?;
        }
        Ok(())
    }

    /// Lets go of the partials that wait, when the batch ended without `finish`.
    pub fn discard(&self) {
        let waiting = std::mem::take(&mut self.lock().waiting);
        for w in waiting {
            if let Ok(dir) = self.base.open(&w.within, false) {
                let _ = dir.remove(&w.part);
            }
            self.settled(w.i, w.size, &w.within, w.replace, Err("not_sent"), true);
        }
    }

    // endregion

    /// The row in `bridgey transfers`, now and then.
    fn show(&self, host: &dyn Host) {
        {
            let mut st = self.lock();
            if st.shown.elapsed() < Duration::from_secs(1) {
                return;
            }
            st.shown = Instant::now();
        }
        host.transfer(self.row("receiving"));
    }

    pub fn row(&self, state: &str) -> TransferInfo {
        let total = {
            let st = self.lock();
            st.wanted_bytes.max(st.saved_bytes)
        };
        super::row(&self.id, &self.peer, self.title.clone(), self.here(), total, state, self.started_at, true, &self.root)
    }

    pub fn here(&self) -> u64 {
        self.live.load(Ordering::Relaxed)
    }

    pub fn finished(&self) -> bool {
        self.lock().finished
    }

    pub fn planned(&self) -> Option<Planned> {
        let st = self.lock();
        st.sealed.then(|| Planned { files: st.wanted, bytes: st.wanted_bytes, skipped: st.skipped, saved: st.here, here: self.here() })
    }

    pub fn tally(&self) -> Tally {
        let st = self.lock();
        Tally { root: self.root.clone(), folder: self.folder.clone(), files: st.saved, bytes: st.saved_bytes, skipped: st.skipped, renamed: st.renamed, failed: st.failed.clone(), ..Tally::default() }
    }

    // region The plan

    fn entries(&self, answer: &Answer, p: &Value) -> Result<Value, CliError> {
        let broken = |what: &str| CliError::new("usage", format!("the list of files is not in order: {what}"));
        let list = p["entries"].as_array().ok_or_else(|| broken("no entries"))?;
        let mut names = self.names.lock().unwrap();
        let first = {
            let st = self.lock();
            if st.sealed || p["seq"].as_u64() != Some(names.next_seq) || list.len() > PER_MESSAGE {
                return Err(broken("a part is missing"));
            }
            st.items.len()
        };
        names.next_seq += 1;
        if first + list.len() > MAX_ENTRIES {
            return Err(CliError::new("too_large", format!("more than {MAX_ENTRIES} files and folders in one command")));
        }
        let mut plan: Vec<Value> = Vec::new();
        let (mut size, mut told) = (0, Instant::now());
        // The folder of the last file, which is mostly the folder of the next one.
        let mut near: Option<(String, Result<Option<SafeDir>, &'static str>)> = None;
        for (n, e) in list.iter().enumerate() {
            let i = first + n;
            if e["i"].as_u64() != Some(i as u64) {
                return Err(broken("an entry is missing"));
            }
            let path = e["path"].as_str().unwrap_or("");
            names.bytes += path.len();
            if names.bytes > MAX_NAMES {
                return Err(CliError::new("too_large", "the names of the files in this command are too long together"));
            }
            let mut item = Item { path: "".into(), size: e["size"].as_u64().unwrap_or(0), mtime_ms: e["mtimeMs"].as_u64().unwrap_or(0), exec: e["exec"] == true, state: State::Settled };
            let folder = e["kind"] == "dir";
            let v = if !folder && e["kind"] != "file" {
                Verdict::refused("not_a_file")
            } else {
                self.judge(&mut names, &mut near, path, folder, &item, &mut |waiting| {
                    if self.over() {
                        return false;
                    }
                    if waiting || told.elapsed() >= WORKING_EVERY / 2 {
                        answer.part(json!({"plan": std::mem::take(&mut plan)}));
                        (size, told) = (0, Instant::now());
                    }
                    true
                })
            };
            if self.over() {
                return Err(unknown_batch());
            }
            item.state = v.state;
            let mut st = self.lock();
            match v.state {
                State::Settled if folder || v.code.is_some() => {}
                State::Settled if st.done.contains(&names::mark(path)) => {}
                State::Settled => st.skipped += 1,
                State::Want { .. } | State::Compare => {
                    // Only what may still come keeps its name.
                    item.path = path.into();
                    st.wanted += 1;
                    st.wanted_bytes += item.size;
                }
                State::Moving | State::Arrived | State::Saved => {}
            }
            if let Some(code) = v.code {
                st.failed.add(&printable(path, names::MAX_PATH), code);
            }
            st.items.push(item);
            drop(st);
            let mut act = v.act;
            act["i"] = json!(i);
            size += act.to_string().len() + 1;
            plan.push(act);
            if size > FILL {
                answer.part(json!({"plan": std::mem::take(&mut plan)}));
                (size, told) = (0, Instant::now());
            }
        }
        if p["last"] == true {
            let mut st = self.lock();
            st.sealed = true;
            st.items.shrink_to_fit();
            drop(st);
            *names = Names { next_seq: names.next_seq, ..Names::default() };
        }
        Ok(json!({"plan": plan}))
    }

    /// What to do with one entry. `going` says now and then that this end is still at it, and is false when the batch is
    /// over.
    fn judge(&self, names: &mut Names, near: &mut Option<(String, Result<Option<SafeDir>, &'static str>)>, path: &str, folder: bool, item: &Item, going: &mut dyn FnMut(bool) -> bool) -> Verdict {
        if !names::valid(path) {
            return Verdict::refused("bad_name");
        }
        let (parent, own) = names::split(path);
        // The names of partials are this end's.
        if bridgey_core::resume::valid_part(own) {
            return Verdict::refused("bad_name");
        }
        let top = path.split('/').next().unwrap_or(path);
        if self.tops.as_ref().is_some_and(|t| !t.iter().any(|t| t == top)) {
            return Verdict::refused("not_asked");
        }
        if !parent.is_empty() && !names.folders.contains(&names::mark(parent)) {
            return Verdict::refused("parent_refused");
        }
        if !names.taken.insert(names::folded(path)) {
            return Verdict::refused("name_clash");
        }
        let landing = self.landing(path);
        if folder {
            return match self.base.open(&landing, true) {
                Ok(dir) => {
                    dir.clear_stale();
                    names.folders.insert(names::mark(path));
                    Verdict::new(State::Settled, json!({"do": "skip"}))
                }
                Err(code) => Verdict::refused(code),
            };
        }
        if item.size > bridgey_core::transfer::MAX_FILE_LARGE {
            return Verdict::refused("too_large");
        }
        if self.lock().done.contains(&names::mark(path)) {
            return Verdict::new(State::Settled, json!({"do": "skip"}));
        }
        let (within, name) = names::split(&landing);
        if near.as_ref().is_none_or(|n| n.0 != within) {
            let opened = match self.base.open(within, false) {
                Ok(dir) => {
                    // The folders of the batch were looked through when they came up.
                    if parent.is_empty() {
                        dir.clear_stale();
                    }
                    Ok(Some(dir))
                }
                Err("not_found") => Ok(None),
                Err(code) => Err(code),
            };
            *near = Some((within.to_string(), opened));
        }
        let send = |replace: bool| Verdict::new(State::Want { replace, why: None, told: false }, json!({"do": "send"}));
        let dir = match near.as_ref().map(|n| &n.1) {
            Some(Ok(Some(dir))) => dir,
            Some(Err(code)) => return Verdict::refused(code),
            _ => return self.base.check(&landing).map(|()| send(false)).unwrap_or_else(Verdict::refused),
        };
        let there = match dir.stat(name) {
            Ok(None) => return send(false),
            Ok(Some(there)) => there,
            Err(e) => return Verdict::refused(io_code(&e)),
        };
        match there.kind {
            Kind::File => {}
            Kind::Dir => return Verdict::refused("is_folder"),
            Kind::Link => return Verdict::refused("link"),
            Kind::Other => return Verdict::refused("not_a_file"),
        }
        let same_size = there.size == item.size;
        if (same_size && there.mtime_ms == item.mtime_ms) || self.if_exists == IfExists::Skip {
            return Verdict::new(State::Settled, json!({"do": "skip"}));
        }
        // The fingerprint of a file here is told only to a machine that may read it.
        if same_size && self.peer.machine.as_ref().is_some_and(|m| m.read) {
            return match hash(dir, name, going) {
                Ok(sha256) => Verdict::new(State::Compare, json!({"do": "hash", "sha256": sha256})),
                Err(e) => Verdict::refused(io_code(&e)),
            };
        }
        match self.if_exists {
            IfExists::Replace => send(true),
            IfExists::Rename => {
                let mut v = send(false);
                v.act["renamed"] = json!(true);
                v
            }
            _ => Verdict { state: State::Settled, act: json!({"do": "exists"}), code: Some("exists") },
        }
    }

    fn same(&self, p: &Value) {
        let mut st = self.lock();
        for i in p["i"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
            let Some(item) = usize::try_from(i).ok().and_then(|i| st.items.get_mut(i)).filter(|i| i.state == State::Compare) else { continue };
            item.state = State::Settled;
            let size = item.size;
            st.skipped += 1;
            st.wanted -= 1;
            st.wanted_bytes -= size;
        }
    }

    /// Everything that arrived gets its name, and the names go to the disk: from here on the files are saved, and the
    /// answer may say so. Its parts name the entries (`unsaved`) of which the sender had heard more than was true.
    fn finish(&self) -> Result<Vec<Value>, CliError> {
        // One that is on its way to the partials now was not waited for, and counts as not sent.
        while !self.lock().waiting.is_empty() {
            self.commit();
        }
        self.sync_names().map_err(|code| CliError::new("failed", format!("{}: {}", self.root, super::words(code))))?;
        let mut st = self.lock();
        let mut unsaved = Vec::new();
        let mut left: Vec<(String, &'static str)> = Vec::new();
        for (i, item) in st.items.iter().enumerate() {
            let code = match item.state {
                State::Want { why, told, .. } => {
                    let code = why.unwrap_or("not_sent");
                    if told {
                        unsaved.push(json!([i, code]));
                    }
                    code
                }
                State::Compare => "exists",
                State::Moving | State::Arrived => "not_sent",
                State::Settled | State::Saved => continue,
            };
            left.push((item.path.to_string(), code));
        }
        for (path, code) in left {
            st.failed.add(&path, code);
        }
        st.items = Vec::new();
        st.finished = true;
        let mut parts: Vec<Value> = unsaved.chunks(PER_PART).map(|c| json!({"unsaved": c})).collect();
        let mut last = json!({"saved": st.saved, "bytes": st.saved_bytes, "skipped": st.skipped, "renamed": st.renamed});
        st.failed.to_wire(&mut last);
        parts.push(last);
        Ok(parts)
    }

    // endregion

    /// The place for entry `i`, which must be one the plan asked for.
    pub fn place(self: &Arc<Self>, i: usize, size: u64) -> Result<Box<dyn Place>, &'static str> {
        if self.over() {
            return Err("unknown_batch");
        }
        let (path, mtime_ms, exec, replace, before) = {
            let mut st = self.lock();
            if !st.sealed || st.finished {
                return Err("unknown_batch");
            }
            let busy = st.moving >= AT_ONCE;
            let item = st.items.get_mut(i).ok_or("not_asked")?;
            let replace = match item.state {
                State::Want { replace, .. } => replace,
                State::Compare => match self.if_exists {
                    IfExists::Replace => true,
                    IfExists::Rename => false,
                    _ => return Err("exists"),
                },
                State::Moving => return Err("busy"),
                State::Arrived | State::Saved => return Err("saved"),
                State::Settled => return Err("not_asked"),
            };
            if busy {
                return Err("busy");
            }
            if item.size != size {
                return Err("file_changed");
            }
            let before = item.state;
            item.state = State::Moving;
            let found = (item.path.to_string(), item.mtime_ms, item.exec, replace, before);
            st.moving += 1;
            st.touched = Instant::now();
            found
        };
        let landing = self.landing(&path);
        let (parent, name) = names::split(&landing);
        let opened = self.base.open(parent, true).and_then(|dir| match dir.stat(name) {
            Ok(Some(e)) if e.kind == Kind::Dir => Err("is_folder"),
            Ok(Some(e)) if e.kind == Kind::Link => Err("link"),
            Ok(_) => Ok(dir),
            Err(e) => Err(io_code(&e)),
        });
        match opened {
            Ok(dir) => Ok(Box::new(Slot {
                batch: self.clone(),
                i,
                label: dir.path().join(name).to_string_lossy().into_owned(),
                within: parent.to_string(),
                name: name.to_string(),
                dir,
                size,
                mtime_ms,
                exec,
                replace,
                here: AtomicU64::new(0),
            })),
            Err(code) => {
                let mut st = self.lock();
                st.moving -= 1;
                st.items[i].state = match before {
                    State::Want { replace, told, .. } => State::Want { replace, why: Some(code), told },
                    other => other,
                };
                Err(code)
            }
        }
    }
}

/// The SHA-256 of a file that is there, base64.
fn hash(dir: &SafeDir, name: &str, going: &mut dyn FnMut(bool) -> bool) -> io::Result<String> {
    let mut file = dir.open_file(name)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => return Ok(crypto::b64(ctx.finish().as_ref())),
            Ok(n) => ctx.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
        if !going(false) {
            return Err(io::Error::other("cancelled"));
        }
    }
}

/// One file on its way in.
struct Slot {
    batch: Arc<Batch>,
    i: usize,
    dir: SafeDir,
    within: String,
    name: String,
    label: String,
    size: u64,
    mtime_ms: u64,
    exec: bool,
    replace: bool,
    here: AtomicU64,
}

impl Slot {
    /// The time and the permissions the file will have. One that takes another's place takes over what that one allowed.
    fn stamp(&self, file: &File) {
        let old = self.dir.mode(&self.name).ok().flatten().filter(|_| self.replace);
        if let Some(old) = old {
            SafeDir::set_group(file, old.group);
        }
        // Some file systems keep no times or no permissions. The bytes are what counts.
        let _ = SafeDir::set_meta(file, self.mtime_ms, old.map(|o| o.bits).unwrap_or_else(|| self.dir.new_mode(self.exec)));
    }

    fn left(&self, st: &mut Stage) {
        st.moving = st.moving.saturating_sub(1);
        st.touched = Instant::now();
    }
}

impl Place for Slot {
    fn batch(&self) -> &str {
        &self.batch.id
    }

    fn folder(&self) -> PathBuf {
        self.dir.path()
    }

    fn label(&self) -> String {
        self.label.clone()
    }

    fn create(&self, part: &str) -> io::Result<File> {
        let file = self.dir.create_new(part)?;
        self.batch.volumes.saw(&file);
        Ok(file)
    }

    fn reopen(&self, part: &str) -> io::Result<File> {
        let file = self.dir.reopen(part)?;
        self.batch.volumes.saw(&file);
        Ok(file)
    }

    fn holds(&self, part: &str, file: &File) -> bool {
        let id = |f: &File| f.metadata().map(|m| (m.dev(), m.ino())).ok();
        self.dir.open_file(part).is_ok_and(|f| id(&f).is_some() && id(&f) == id(file))
    }

    fn remove(&self, part: &str) {
        let _ = self.dir.remove(part);
    }

    /// A small file waits for its group; a larger one goes to the disk now. The sender hears the same about both: that it
    /// arrived. Whether it is saved, it hears from `finish`.
    fn save(&self, file: File, part: &str) -> Result<(), &'static str> {
        self.stamp(&file);
        let b = &self.batch;
        if self.size < disk::SMALL {
            let meta = file.metadata().map_err(|e| io_code(&e))?;
            let mut st = b.lock();
            // Under the lock: whoever ends the batch takes what waits after this, or this sees that it ended.
            if b.over() || st.finished {
                return Err("unknown_batch");
            }
            if st.waiting.is_empty() {
                st.waiting_since = Instant::now();
            }
            st.waiting.push(Waiting { i: self.i, part: part.to_string(), within: self.within.clone(), name: self.name.clone(), replace: self.replace, size: self.size, volume: meta.dev(), inode: meta.ino() });
            if let Some(item) = st.items.get_mut(self.i) {
                item.state = State::Arrived;
            }
            st.here += 1;
            self.left(&mut st);
            if st.waiting.len() >= disk::GROUP {
                b.full.notify_one();
            }
            drop(st);
            self.progress(self.size);
            return Ok(());
        }
        file.sync_all().map_err(|e| io_code(&e))?;
        if b.over() {
            return Err("unknown_batch");
        }
        let numbered = b.publish(&self.dir, part, &self.name, self.replace, &|name| self.holds(name, &file))?;
        self.progress(self.size);
        b.settled(self.i, self.size, &self.within, self.replace, Ok(numbered), false);
        let mut st = b.lock();
        st.here += 1;
        self.left(&mut st);
        Ok(())
    }

    fn progress(&self, bytes: u64) {
        let before = self.here.swap(bytes, Ordering::Relaxed);
        self.batch.live.fetch_add(bytes.wrapping_sub(before), Ordering::Relaxed);
    }

    fn failed(&self, why: &str) {
        self.progress(0);
        let mut st = self.batch.lock();
        self.left(&mut st);
        if let Some(item) = st.items.get_mut(self.i) {
            item.state = State::Want { replace: self.replace, why: Some(if why == "interrupted" { "not_sent" } else { super::known(why) }), told: false };
        }
    }
}
