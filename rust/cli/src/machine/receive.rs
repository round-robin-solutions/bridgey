//! The receiving end of a batch. It decides the place of the whole batch once (`put`), what it needs of each entry
//! (`entries`), and where each file lands (`place`, asked by the inbox for every offer). The other machine's words are
//! only ever a relative path, a size, a time and one bit.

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
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// How long a batch waits for its sender to come back: a little longer than the sender goes on trying.
const ABANDONED: Duration = Duration::from_secs(90);
/// How long a batch may do nothing on a live session. Its sender may be hashing a very large file.
const IDLE: Duration = Duration::from_secs(60 * 60);
/// Requests of one batch waiting for their turn. The sender keeps four on the way.
const QUEUE: usize = 16;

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
    Chosen(Allowed, OnceLock<SafeDir>),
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
            Base::Chosen(at, top) => {
                if top.get().is_none() {
                    let _ = top.set(SafeDir::open(at, create).map_err(|e| io_code(&e))?);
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
    Want { replace: bool, why: Option<&'static str> },
    /// Its hash went to the sender. Different means `if_exists`; not a word more, and it is left alone.
    Compare,
    Moving { replace: bool },
    Saved,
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
    let answer = |b: &Batch, resumed: bool| json!({"root": b.root, "ifExists": b.if_exists.word(), "resumed": resumed});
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
        let mut old = old.lock();
        (stage.saved, stage.saved_bytes, stage.renamed) = (old.saved, old.saved_bytes, old.renamed);
        stage.done = std::mem::take(&mut old.done);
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
    let (policy, opened, path) = if ours {
        let at = Policy::local(Path::new(dest)).map_err(|e| failed(io_code(&e)))?;
        (None, SafeDir::open(&at, false), at.path())
    } else {
        let held = Held::new(host, config).map_err(|e| CliError::new("failed", e))?;
        let at = held.policy.resolve(dest, Access::Write)?;
        let opened = held.policy.open(&at, false);
        (Some(held), opened, at.path())
    };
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
    let base = match policy {
        Some(held) => Base::Allowed(RwLock::new(held), text(&top)?),
        None => {
            let at = Policy::local(&top).map_err(|e| failed(io_code(&e)))?;
            Base::Chosen(at, OnceLock::new())
        }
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

    /// Takes the batch's requests one after the other, and lets go of it when its sender does not come back.
    async fn run(self: Arc<Self>, engine: Arc<Engine>, mut queue: mpsc::Receiver<Work>) {
        let mut tick = super::ticks();
        let mut last_seen = Instant::now();
        while !self.over() {
            let work = tokio::select! {
                w = queue.recv() => w,
                _ = tick.tick() => {
                    let Ok(host) = engine.host() else { return };
                    if host.session(&self.peer.device_id).is_some() {
                        last_seen = Instant::now();
                    }
                    let idle = self.lock().touched.elapsed();
                    if last_seen.elapsed() > ABANDONED || idle > IDLE {
                        engine.end(&self, "interrupted");
                        return;
                    }
                    self.show(&*host);
                    continue;
                }
            };
            let Some(work) = work else { return };
            self.lock().touched = Instant::now();
            match work {
                Work::Entries(answer, p, config) => {
                    let Ok(host) = engine.host() else { return };
                    let b = self.clone();
                    let a = answer.clone();
                    let done = tokio::task::spawn_blocking(move || {
                        b.refresh(&*host, &config).map_err(|_| CliError::new("access_denied", "the folders that machines may use there cannot be read"))?;
                        b.entries(&a, &p)
                    })
                    .await.unwrap_or_else(|_| Err(CliError::new("failed", "stopped")));
                    match done {
                        Ok(v) => answer.done(v),
                        // A plan that broke the rules ends the batch: nothing in it can be trusted to line up.
                        Err(e) => {
                            engine.end(&self, &e.code);
                            answer.error(&e);
                        }
                    }
                }
                Work::Same(answer, p) => {
                    self.same(&p);
                    answer.done(json!({}));
                }
                Work::Finish(answer) => {
                    let v = self.finish();
                    engine.end(&self, "ok");
                    answer.done(v);
                }
            }
        }
    }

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
        st.sealed.then(|| Planned { files: st.wanted, bytes: st.wanted_bytes, skipped: st.skipped, saved: st.saved, here: self.here() })
    }

    pub fn tally(&self) -> Tally {
        let st = self.lock();
        let mut failed = Failures { more: st.failed.more, ..Failures::default() };
        for (path, code) in &st.failed.list {
            failed.add(path, code);
        }
        Tally { root: self.root.clone(), folder: self.folder.clone(), files: st.saved, bytes: st.saved_bytes, skipped: st.skipped, renamed: st.renamed, failed }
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
                State::Moving { .. } | State::Saved => {}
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
        let (parent, _) = names::split(path);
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
                Ok(_) => {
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
                Ok(dir) => Ok(Some(dir)),
                Err("not_found") => Ok(None),
                Err(code) => Err(code),
            };
            *near = Some((within.to_string(), opened));
        }
        let send = |replace: bool| Verdict::new(State::Want { replace, why: None }, json!({"do": "send"}));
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
        if same_size && (self.ours || self.peer.machine.as_ref().is_some_and(|m| m.read)) {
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

    fn finish(&self) -> Value {
        let mut st = self.lock();
        let left: Vec<(String, &'static str)> = st
            .items
            .iter()
            .filter_map(|i| match i.state {
                State::Want { why, .. } => Some((i.path.to_string(), why.unwrap_or("not_sent"))),
                State::Compare => Some((i.path.to_string(), "exists")),
                State::Moving { .. } => Some((i.path.to_string(), "not_sent")),
                _ => None,
            })
            .collect();
        for (path, code) in left {
            st.failed.add(&path, code);
        }
        st.items = Vec::new();
        st.finished = true;
        let (failed, more) = st.failed.wire();
        json!({"saved": st.saved, "bytes": st.saved_bytes, "skipped": st.skipped, "renamed": st.renamed, "failed": failed, "failedMore": more})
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
                State::Moving { .. } => return Err("busy"),
                State::Saved => return Err("saved"),
                State::Settled => return Err("not_asked"),
            };
            if busy {
                return Err("busy");
            }
            if item.size != size {
                return Err("file_changed");
            }
            let before = item.state;
            item.state = State::Moving { replace };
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
                name: name.to_string(),
                dir,
                size,
                mtime_ms,
                exec,
                replace,
                here: AtomicU64::new(0),
                numbered: AtomicBool::new(false),
            })),
            Err(code) => {
                let mut st = self.lock();
                st.moving -= 1;
                st.items[i].state = match before {
                    State::Want { replace, .. } => State::Want { replace, why: Some(code) },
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
    name: String,
    label: String,
    size: u64,
    mtime_ms: u64,
    exec: bool,
    replace: bool,
    here: AtomicU64,
    numbered: AtomicBool,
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
        self.dir.create_new(part)
    }

    fn reopen(&self, part: &str) -> io::Result<File> {
        self.dir.reopen(part)
    }

    fn holds(&self, part: &str, file: &File) -> bool {
        let id = |f: &File| f.metadata().map(|m| (m.dev(), m.ino())).ok();
        self.dir.open_file(part).is_ok_and(|f| id(&f).is_some() && id(&f) == id(file))
    }

    fn remove(&self, part: &str) {
        let _ = self.dir.remove(part);
    }

    fn stamp(&self, file: &File) {
        // Some file systems keep no times or no permissions. The bytes are what counts.
        let _ = SafeDir::set_meta(file, self.mtime_ms, self.exec);
    }

    fn publish(&self, file: &File, part: &str) -> Result<(), &'static str> {
        // As in the inbox: only while the partial's name still names the file that was written.
        if self.batch.over() || !self.holds(part, file) {
            return Err("storage");
        }
        let mut n = 1;
        let name = loop {
            let name = bridgey_core::transfer::numbered(&self.name, n);
            match self.dir.rename(part, &name, self.replace) {
                Ok(()) => break name,
                // Free when the plan was made and taken since: never over it.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && self.batch.if_exists == IfExists::Rename && n < 10_000 => n += 1,
                Err(e) => return Err(io_code(&e)),
            }
        };
        if !self.holds(&name, file) {
            if !self.replace {
                self.remove(&name);
            }
            return Err("storage");
        }
        self.numbered.store(n > 1, Ordering::Relaxed);
        Ok(())
    }

    fn progress(&self, bytes: u64) {
        let before = self.here.swap(bytes, Ordering::Relaxed);
        self.batch.live.fetch_add(bytes.wrapping_sub(before), Ordering::Relaxed);
    }

    fn ended(&self, how: Result<(), &str>) {
        self.progress(if how.is_ok() { self.size } else { 0 });
        let mut st = self.batch.lock();
        st.moving = st.moving.saturating_sub(1);
        st.touched = Instant::now();
        // None once the batch is finished.
        let Some(item) = st.items.get_mut(self.i) else { return };
        match how {
            Ok(()) => {
                item.state = State::Saved;
                let mark = names::mark(&std::mem::take(&mut item.path));
                st.done.insert(mark);
                st.saved += 1;
                st.saved_bytes += self.size;
                st.renamed += u64::from(self.numbered.load(Ordering::Relaxed));
            }
            Err(code) => item.state = State::Want { replace: self.replace, why: Some(if code == "interrupted" { "not_sent" } else { super::known(code) }) },
        }
    }
}
