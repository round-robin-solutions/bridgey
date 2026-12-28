//! Files between machines: `machine.request` and `machine.response`, and the batches of files they set up
//! (docs/protocol.md, "Files between machines"). Package E.
//!
//! A batch is one command's files and folders. The sender lists them (`put`, `entries`), the receiver says what it needs
//! and where it goes (receive.rs), and each file then travels as an ordinary `files.offer` that names its batch (files.rs,
//! send.rs). A `get` turns the same thing round: the machine that has the files becomes the sender.
//!
//! A trusted machine may still be wrong or taken over. So the receiver decides every path, name and permission itself,
//! and the trust record, the switch and the policy are looked at again for every request and every file.

mod disk;
pub mod names;
mod receive;
mod send;

use crate::crypto;
use crate::config::Config;
use crate::daemon::{Daemon, Reply, TransferInfo};
use crate::errors::CliError;
use crate::files::{Batches, Inbox, Place, Switches};
use crate::ops::{arg_str, Out};
use crate::policy::{Access, Policy};
use crate::safedir::{is_blocked, Kind};
use crate::session::{printable, Handle};
use crate::store::Peer;
use crate::time::now_ms;
use crate::wire::Message;
use receive::{Batch, Expected, Work};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;
use tokio::io::{AsyncReadExt, BufReader};
use tokio::net::unix::OwnedReadHalf;
use tokio::sync::{mpsc, watch};

pub const FEATURE: &str = "machine_files_draft1";
/// A request or an answer, before encryption: with base64 around it the frame stays under its 65,536 bytes.
pub const MAX_MESSAGE: usize = 45_056;
/// Where a list inside a message is cut, so what goes around it fits too.
const FILL: usize = 40_000;
/// Entries in one `entries` message.
const PER_MESSAGE: usize = 500;
/// Files and folders in a batch, and the bytes their paths may take in memory.
const MAX_ENTRIES: usize = 200_000;
const MAX_NAMES: usize = 32 * 1024 * 1024;
/// Batches at once from one machine, and gets it has open here.
const MAX_BATCHES: usize = 8;
const MAX_LISTINGS: usize = 4;
/// Requests of one machine waiting for their turn. Its commands keep a few on the way each.
const MAX_ASKED: usize = 64;
/// Refused requests written to the log for one machine in a minute.
const MAX_REFUSALS: u32 = 10;
/// Pages of a list. The other machine puts hundreds of names in one.
const MAX_PAGES: usize = 1000;
/// Answers to `finish` kept for a sender that lost its session just then.
const MAX_FINISHED: usize = 32;
/// Paths in one command.
const MAX_SOURCES: usize = 256;
/// Files of one batch on the way at once.
const AT_ONCE: usize = 4;
/// How long a command goes on trying after a session drops.
const RECONNECT: Duration = Duration::from_secs(60);
/// Sessions lost one after the other without a byte in between.
const MAX_LOSSES: u32 = 5;
/// An answer, or a sign that it is being worked on. The other end gives one at least every 15 s.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(90);
const WORKING_EVERY: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_millis(500);
/// A list for a command goes over the agent socket as one line (256 KiB at most).
const MAX_LISTED: usize = 200_000;

// region Words

/// The codes a file can end with. One from the other machine that is not here is shown as `transfer_failed`.
const CODES: &[(&str, &str)] = &[
    ("exists", "a different file is there and was left alone"),
    ("path_blocked", "a protected place that other machines cannot use"),
    ("path_not_allowed", "not in a folder that machines may use there"),
    ("bad_name", "this name cannot be used on the other machine"),
    ("name_clash", "another name in this batch is the same one there"),
    ("parent_refused", "its folder was refused"),
    ("not_asked", "it was not asked for"),
    ("is_folder", "a folder with this name is there"),
    ("not_a_folder", "something that is not a folder is in the way"),
    ("not_a_file", "it is not a plain file"),
    ("link", "a link is in the way"),
    ("denied", "permission denied"),
    ("not_found", "it is gone"),
    ("insufficient_space", "not enough free space there: 2 GiB always stay free, or 1% of a small disk"),
    ("too_large", "it is over the largest file size"),
    ("storage", "the disk reported an error"),
    ("file_changed", "it changed while it was being sent"),
    ("verification_failed", "what arrived was not the same"),
    ("stalled", "it stopped moving"),
    ("not_sent", "it was not sent"),
    ("transfer_failed", "it could not be sent"),
];

fn known(code: &str) -> &'static str {
    CODES.iter().find(|c| c.0 == code).map(|c| c.0).unwrap_or("transfer_failed")
}

fn words(code: &str) -> &'static str {
    CODES.iter().find(|c| c.0 == code).map(|c| c.1).unwrap_or("it could not be sent")
}

fn io_code(e: &io::Error) -> &'static str {
    if is_blocked(e) {
        return "path_blocked";
    }
    match e.raw_os_error() {
        Some(libc::ENOTDIR) => "not_a_folder",
        Some(libc::ELOOP) => "link",
        Some(libc::EACCES | libc::EPERM | libc::EROFS) => "denied",
        Some(libc::ENOSPC | libc::EDQUOT) => "insufficient_space",
        Some(libc::ENAMETOOLONG | libc::EILSEQ) => "bad_name",
        _ if e.kind() == io::ErrorKind::NotFound => "not_found",
        _ if e.kind() == io::ErrorKind::AlreadyExists => "exists",
        _ if e.kind() == io::ErrorKind::InvalidInput => "not_a_file",
        _ => "storage",
    }
}

/// What did not go, for the result. Only so many are kept by name: the result is one line on the agent socket.
#[derive(Clone, Default)]
struct Failures {
    list: Vec<(String, &'static str)>,
    bytes: usize,
    more: u64,
    /// One of them, named or not, is something else than a different file left alone.
    other: bool,
}

impl Failures {
    fn add(&mut self, path: &str, code: &'static str) {
        self.other |= code != "exists";
        if self.list.len() < 500 && self.bytes + path.len() <= 64 * 1024 {
            self.bytes += path.len();
            self.list.push((path.to_string(), code));
        } else {
            self.more += 1;
        }
    }

    fn count(&self) -> u64 {
        self.list.len() as u64 + self.more
    }

    /// `ok`, `exists` when different files left alone are all there is, or `partial`.
    fn outcome(&self) -> &'static str {
        match self.other {
            _ if self.count() == 0 => "ok",
            false => "exists",
            true => "partial",
        }
    }

    /// Adds them to an answer for the other machine: paths and codes, as many as fit in a message, and what the rest is.
    fn to_wire(&self, answer: &mut Value) {
        let (mut out, mut size) = (Vec::new(), 0);
        for (path, code) in &self.list {
            let v = json!({"path": path, "code": code});
            size += v.to_string().len() + 1;
            if size > FILL {
                break;
            }
            out.push(v);
        }
        (answer["failedMore"], answer["failedOther"]) = (json!(self.count() - out.len() as u64), json!(self.other));
        answer["failed"] = Value::Array(out);
    }

    fn json(&self) -> Value {
        self.list.iter().map(|(path, code)| json!({"path": path, "code": code, "message": words(code)})).collect()
    }
}

/// Protected places a folder was sent without. The person hears of them once, with a few names.
#[derive(Clone, Default)]
struct Closed {
    names: Vec<String>,
    more: u64,
}

impl Closed {
    fn add(&mut self, path: &str) {
        if self.names.len() < 20 {
            self.names.push(path.to_string());
        } else {
            self.more += 1;
        }
    }
}

/// What a finished batch comes to.
#[derive(Default)]
struct Tally {
    root: String,
    /// `root`, or for a single file the folder it is in: the log has no file names.
    folder: String,
    files: u64,
    bytes: u64,
    skipped: u64,
    renamed: u64,
    /// Links and special files, which are not sent.
    left: u64,
    closed: Closed,
    failed: Failures,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IfExists {
    Error,
    Skip,
    Replace,
    Rename,
}

impl IfExists {
    fn parse(v: &Value) -> Result<IfExists, CliError> {
        Ok(match v.as_str() {
            None if v.is_null() => IfExists::Error,
            Some("error") => IfExists::Error,
            Some("skip") => IfExists::Skip,
            Some("replace") => IfExists::Replace,
            Some("rename") => IfExists::Rename,
            _ => return Err(CliError::new("usage", "ifExists is error, skip, replace or rename")),
        })
    }

    fn word(self) -> &'static str {
        match self {
            IfExists::Error => "error",
            IfExists::Skip => "skip",
            IfExists::Replace => "replace",
            IfExists::Rename => "rename",
        }
    }
}

// endregion

// region The daemon, as this module needs it

type Connecting<'a> = Pin<Box<dyn Future<Output = Result<Handle, CliError>> + Send + 'a>>;

/// What the engine asks of the daemon. The tests put two of these together without one.
pub trait Host: Send + Sync {
    /// config.toml as it is now, read for each request: a folder taken away with `bridgey allow --remove`, or
    /// `machines.enabled` turned off, counts at once and not when the service restarts.
    fn config(&self) -> Result<Config, String>;
    fn policy(&self, config: &Config) -> Result<Policy, String>;
    /// This install's name.
    fn name(&self) -> String;
    /// The trust record as it is now.
    fn peer(&self, id: &str) -> Option<Peer>;
    fn session(&self, id: &str) -> Option<Handle>;
    fn connect<'a>(&'a self, peer: &'a Peer, timeout: Duration) -> Connecting<'a>;
    /// `timeouts.connect`.
    fn patience(&self) -> Duration;
    fn features(&self, id: &str) -> Map<String, Value>;
    fn switches(&self) -> Switches;
    fn route(&self, id: &str) -> Option<String>;
    /// A row of `bridgey transfers`, new or changed.
    fn transfer(&self, info: TransferInfo);
    fn audit(&self, entry: Value);
}

impl Host for Daemon {
    fn config(&self) -> Result<Config, String> {
        Config::load(&self.paths)
    }

    fn policy(&self, config: &Config) -> Result<Policy, String> {
        Policy::load(config)
    }

    fn name(&self) -> String {
        self.local.name()
    }

    fn peer(&self, id: &str) -> Option<Peer> {
        self.trust().peers.remove(id)
    }

    fn session(&self, id: &str) -> Option<Handle> {
        self.handle_for(id)
    }

    fn connect<'a>(&'a self, peer: &'a Peer, timeout: Duration) -> Connecting<'a> {
        Box::pin(self.ensure(peer, timeout))
    }

    fn patience(&self) -> Duration {
        self.connect_timeout(&Value::Null)
    }

    fn features(&self, id: &str) -> Map<String, Value> {
        Daemon::features(self, id)
    }

    fn switches(&self) -> Switches {
        self.switches
    }

    fn route(&self, id: &str) -> Option<String> {
        self.route_to(id).map(str::to_string)
    }

    fn transfer(&self, info: TransferInfo) {
        self.transfer_update(info);
    }

    fn audit(&self, entry: Value) {
        crate::audit::record(&self.paths, entry);
    }
}

// endregion

// region Asking and answering

/// Where the answer to one request goes.
#[derive(Clone)]
struct Answer {
    handle: Handle,
    id: String,
}

impl Answer {
    fn send(&self, last: bool, body: Value) {
        let mut v = json!({"version": 1, "id": self.id, "ok": true, "last": last});
        if let (Some(v), Value::Object(body)) = (v.as_object_mut(), body) {
            v.extend(body);
        }
        // Never over the frame's limit: that would close the session at the other end.
        if v.to_string().len() > MAX_MESSAGE {
            return self.error(&CliError::new("too_large", "the answer does not fit in a message"));
        }
        self.handle.send_json("machine.response", &v);
    }

    /// More comes: this end is still working on it.
    fn part(&self, body: Value) {
        self.send(false, body);
    }

    fn done(&self, body: Value) {
        self.send(true, body);
    }

    /// An answer in parts, the last one last.
    fn all(&self, parts: Vec<Value>) {
        let count = parts.len();
        parts.into_iter().enumerate().for_each(|(n, p)| self.send(n + 1 == count, p));
    }

    fn error(&self, e: &CliError) {
        let message: String = e.message.chars().take(1000).collect();
        self.handle.send_json("machine.response", &json!({"version": 1, "id": self.id, "ok": false, "last": true, "error": {"code": e.code, "message": message}}));
    }
}

/// Why a request has no answer.
enum Lost {
    /// The session ended, or nothing came for too long: worth another try on a new one.
    Session,
    Refused(CliError),
}

/// The refusal in an answer, made safe to show.
fn refused(v: &Value) -> CliError {
    let code = v["error"]["code"].as_str().filter(|c| !c.is_empty() && c.len() <= 32 && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')).unwrap_or("failed");
    let message = printable(v["error"]["message"].as_str().unwrap_or(""), 1000);
    CliError::new(code, if message.is_empty() { "the other machine refused".to_string() } else { message })
}

/// Ends a command's work from outside: its socket closed, the other machine cancelled, or it was forgotten.
#[derive(Clone)]
pub struct Stop(Arc<watch::Sender<Option<&'static str>>>);

impl Default for Stop {
    fn default() -> Stop {
        Stop(Arc::new(watch::channel(None).0))
    }
}

impl Stop {
    pub fn stop(&self, why: &'static str) {
        self.0.send_if_modified(|now| {
            let first = now.is_none();
            if first {
                *now = Some(why);
            }
            first
        });
    }

    async fn stopped(&self) -> &'static str {
        let mut rx = self.0.subscribe();
        let why = rx.wait_for(Option::is_some).await.ok().and_then(|w| *w);
        why.unwrap_or("cancelled")
    }

    fn error(why: &str, peer: &str) -> CliError {
        match why {
            "cancelled_there" => CliError::new("transfer_failed", format!("{peer} ended the transfer")),
            "forgotten" => CliError::new("not_trusted", format!("{peer} was forgotten while files were on the way")),
            _ => CliError::new("interrupted", "cancelled"),
        }
    }
}

// endregion

#[derive(Default)]
struct State {
    /// Requests this end waits on: `peer|id`, with the session each went out on.
    answers: HashMap<String, (u64, mpsc::UnboundedSender<Value>)>,
    /// Files this end is sending: `peer|transfer ID`.
    files: HashMap<String, (u64, mpsc::UnboundedSender<Reply>)>,
    /// Batches coming in, batches going out and the gets this end's commands wait for: `peer|batch`.
    incoming: HashMap<String, Arc<Batch>>,
    outgoing: HashMap<String, Stop>,
    expected: HashMap<String, Arc<Expected>>,
    /// Lists being read and places being looked up now, by machine and which of the two.
    looking: HashMap<String, usize>,
    /// The requests of each trusted machine, in the order they came.
    asked: HashMap<String, mpsc::Sender<(Answer, Value)>>,
    /// When the current minute of refusals began, and how many were written down since.
    refusals: HashMap<String, (std::time::Instant, u32)>,
    /// `peer|batch`, where it landed, and the answer to `finish`.
    finished: std::collections::VecDeque<(String, Value, Vec<Value>)>,
    #[cfg(test)]
    trip: Option<&'static str>,
}

/// Device IDs come in both letter cases.
fn key(peer: &str, id: &str) -> String {
    format!("{}|{}", peer.to_ascii_lowercase(), id.to_ascii_lowercase())
}

fn of_peer(key: &str, peer: &str) -> bool {
    key.split('|').next().is_some_and(|p| p.eq_ignore_ascii_case(peer))
}

/// Runs when it goes out of scope, however that happens.
struct Finally<F: FnMut()>(F);

impl<F: FnMut()> Drop for Finally<F> {
    fn drop(&mut self) {
        (self.0)()
    }
}

/// One of the few lists or places a machine may have looked up at the same time.
struct Looking {
    engine: Arc<Engine>,
    key: String,
}

impl Drop for Looking {
    fn drop(&mut self) {
        let mut st = self.engine.lock();
        if let Some(n) = st.looking.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                st.looking.remove(&self.key);
            }
        }
    }
}

/// One per daemon. Its locks are taken after the inbox's, and never held while the inbox or the daemon is called.
#[derive(Default)]
pub struct Engine {
    host: OnceLock<Weak<dyn Host>>,
    inbox: OnceLock<Inbox>,
    st: Mutex<State>,
}

impl Engine {
    /// Joins the engine to the daemon and its inbox, once, as the daemon starts.
    pub fn attach(self: &Arc<Self>, host: &Arc<dyn Host>, inbox: &Inbox) {
        let _ = self.host.set(Arc::downgrade(host));
        let _ = self.inbox.set(inbox.clone());
        let batches: Arc<dyn Batches> = self.clone();
        inbox.set_batches(Arc::downgrade(&batches));
        // Before anything in this process changes it for a moment.
        crate::safedir::umask();
        let (engine, inbox) = (Arc::downgrade(self), inbox.clone());
        tokio::spawn(async move {
            let mut hourly = tokio::time::interval(Duration::from_secs(60 * 60));
            loop {
                hourly.tick().await;
                if engine.strong_count() == 0 {
                    return;
                }
                let inbox = inbox.clone();
                let _ = tokio::task::spawn_blocking(move || inbox.tidy()).await;
            }
        });
    }

    fn host(&self) -> Result<Arc<dyn Host>, CliError> {
        self.host.get().and_then(Weak::upgrade).ok_or_else(|| CliError::new("failed", "the background process is stopping"))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap()
    }

    fn looking(self: &Arc<Self>, peer: &Peer, what: &str, most: usize) -> Result<Looking, CliError> {
        let key = key(&peer.device_id, what);
        let mut st = self.lock();
        let n = st.looking.entry(key.clone()).or_default();
        if *n >= most {
            return Err(CliError::new("rate_limited", "too many requests at once"));
        }
        *n += 1;
        drop(st);
        Ok(Looking { engine: self.clone(), key })
    }

    /// The checks that come before any request is read: set up here, trusted here, and trusted with this.
    /// Settings that cannot be read allow nothing.
    fn allow(&self, peer: &str, access: Option<Access>) -> Result<(Peer, Config), CliError> {
        let host = self.host()?;
        let me = host.name();
        let config = host.config().map_err(|_| CliError::new("not_set_up", format!("{me} cannot read its own settings. Run this there: bridgey doctor")))?;
        if !config.switched_on("machines.enabled") {
            return Err(CliError::new("not_set_up", format!("{me} is not set up for files between machines. Run this there: bridgey setup")));
        }
        let peer = host.peer(peer).ok_or_else(|| CliError::new("not_trusted", format!("{me} does not know this machine")))?;
        let Some(machine) = &peer.machine else {
            return Err(CliError::new("not_trusted", format!("{me} does not trust this machine yet. Run this there: bridgey trust \"{}\"", peer.name)));
        };
        match access {
            Some(Access::Read) if !machine.read => Err(CliError::new("access_denied", format!("{me} does not let this machine list or fetch files"))),
            Some(Access::Write) if !machine.write => Err(CliError::new("access_denied", format!("{me} does not let this machine put files there"))),
            _ => Ok((peer, config)),
        }
    }

    // region Requests from the other machine

    /// A request from the loop that serves every session. Reading the settings and looking at folders happens elsewhere, in
    /// the order the requests came: a disk that does not answer must not stop anything but its own command.
    pub fn on_request(self: &Arc<Self>, peer: &str, handle: Handle, payload: Option<Value>) {
        let Some(p) = payload.filter(|p| p["version"] == 1) else { return };
        let Some(id) = p["id"].as_str().filter(|i| crypto::is_uuid(i)) else { return };
        let answer = Answer { handle, id: id.to_string() };
        let Ok(host) = self.host() else { return };
        let Some(known) = host.peer(peer) else { return answer.error(&CliError::new("not_trusted", format!("{} does not know this machine", host.name()))) };
        if known.machine.is_none() {
            // Refused anyway, so there is no order to keep. A few at a time.
            let Ok(looking) = self.looking(&known, "refused", MAX_LISTINGS) else { return };
            let (engine, peer) = (self.clone(), peer.to_string());
            tokio::task::spawn_blocking(move || {
                let _looking = looking;
                engine.answer(&peer, &answer, p);
            });
            return;
        }
        let queue = {
            let mut st = self.lock();
            st.asked.entry(peer.to_string()).or_insert_with(|| self.serve(peer)).clone()
        };
        if let Err(mpsc::error::TrySendError::Full((answer, _))) = queue.try_send((answer, p)) {
            answer.error(&CliError::new("rate_limited", "too many requests at once"));
        }
    }

    /// Takes one machine's requests one after the other, until it is forgotten.
    fn serve(self: &Arc<Self>, peer: &str) -> mpsc::Sender<(Answer, Value)> {
        let (tx, mut rx) = mpsc::channel::<(Answer, Value)>(MAX_ASKED);
        let (engine, peer) = (Arc::downgrade(self), peer.to_string());
        tokio::spawn(async move {
            while let Some((answer, p)) = rx.recv().await {
                let Some(engine) = engine.upgrade() else { return };
                let peer = peer.clone();
                let _ = tokio::task::spawn_blocking(move || engine.answer(&peer, &answer, p)).await;
            }
        });
        tx
    }

    fn answer(self: &Arc<Self>, peer: &str, answer: &Answer, p: Value) {
        let asked = json!({"op": p["op"], "path": p["path"], "dest": p["dest"], "paths": p["paths"], "caller": p["caller"]});
        if let Err(e) = self.request(peer, answer, p) {
            self.log_refusal(peer, &asked, &e.code);
            answer.error(&e);
        }
    }

    /// A line for a list, a put or a get that was refused, so the person can see what a machine tried. Only so many in a
    /// minute: the log is not to be filled from outside.
    fn log_refusal(&self, peer: &str, asked: &Value, code: &str) {
        let (command, place) = match asked["op"].as_str() {
            Some("list") => ("machine.list", asked["path"].as_str()),
            Some("put") => ("machine.put", asked["dest"].as_str()),
            Some("get") => ("machine.get", asked["paths"][0].as_str()),
            _ => return,
        };
        let Ok(host) = self.host() else { return };
        {
            let mut st = self.lock();
            let now = std::time::Instant::now();
            let (since, count) = st.refusals.entry(peer.to_string()).or_insert((now, 0));
            if since.elapsed() > Duration::from_secs(60) {
                (*since, *count) = (now, 0);
            }
            *count += 1;
            if *count > MAX_REFUSALS {
                return;
            }
        }
        let name = host.peer(peer).map(|p| p.name).unwrap_or_else(|| crate::daemon::short(peer));
        let caller = printable(asked["caller"].as_str().unwrap_or(""), 64);
        host.audit(crate::audit::batch(command, &name, place.unwrap_or(""), 0, 0, code, json!({"label": caller})));
    }

    fn request(self: &Arc<Self>, from: &str, answer: &Answer, p: Value) -> Result<(), CliError> {
        let op = p["op"].as_str().unwrap_or("").to_string();
        let batch = p["batch"].as_str().filter(|b| crypto::is_uuid(b)).map(str::to_string);
        // Finished a moment ago, and its sender did not hear so: it gets the same answer again.
        if let Some((root, parts)) = batch.as_ref().and_then(|b| self.answered(&key(from, b))) {
            self.allow(from, None)?;
            match op.as_str() {
                "put" if p["resume"] == true => {
                    answer.done(root);
                    return Ok(());
                }
                "finish" => {
                    answer.all(parts);
                    return Ok(());
                }
                _ => {}
            }
        }
        // A batch this end's own command asked for needs no leave to write; its place was chosen here.
        let expected = batch.as_ref().and_then(|b| self.lock().expected.get(&key(from, b)).cloned());
        let (peer, config) = self.allow(
            from,
            match op.as_str() {
                "list" | "get" => Some(Access::Read),
                "put" | "entries" | "same" | "finish" if expected.is_none() => Some(Access::Write),
                _ => None,
            },
        )?;
        if op == "list" {
            return self.on_list(peer, config, answer.clone(), &p);
        }
        let batch = batch.ok_or_else(|| CliError::new("usage", "a request names its batch"))?;
        let key = key(from, &batch);
        match op.as_str() {
            "get" => self.on_get(peer, config, batch, answer.clone(), p),
            "put" => {
                let (engine, answer, from) = (self.clone(), answer.clone(), from.to_string());
                let looking = self.looking(&peer, "put", MAX_BATCHES)?;
                tokio::spawn(async move {
                    let _looking = looking;
                    match receive::put(&engine, peer, &config, batch, &p, expected).await {
                        Ok(v) => answer.done(v),
                        Err(e) => {
                            if p["dest"].is_string() {
                                engine.log_refusal(&from, &p, &e.code);
                            }
                            answer.error(&e);
                        }
                    }
                });
                Ok(())
            }
            "entries" | "same" | "finish" => {
                #[cfg(test)]
                if op == "finish" {
                    self.trip(answer, &key);
                }
                let b = self.lock().incoming.get(&key).cloned().ok_or_else(unknown_batch)?;
                let work = match op.as_str() {
                    "entries" => Work::Entries(answer.clone(), p, config),
                    "same" => Work::Same(answer.clone(), p),
                    _ => Work::Finish(answer.clone()),
                };
                b.queue(work)
            }
            "cancel" => {
                let (coming, going) = {
                    let st = self.lock();
                    (st.incoming.get(&key).cloned(), st.outgoing.get(&key).cloned())
                };
                if let Some(b) = coming {
                    self.end(&b, "cancelled");
                }
                if let Some(stop) = going {
                    stop.stop("cancelled_there");
                }
                answer.done(json!({}));
                Ok(())
            }
            _ => Err(CliError::new("unsupported", "this version does not know that request")),
        }
    }

    fn on_list(self: &Arc<Self>, peer: Peer, config: Config, answer: Answer, p: &Value) -> Result<(), CliError> {
        let host = self.host()?;
        let path = p["path"].as_str().unwrap_or("").to_string();
        let cursor = p["cursor"].as_str().map(str::to_string);
        let caller = printable(p["caller"].as_str().unwrap_or(""), 64);
        let looking = self.looking(&peer, "list", MAX_LISTINGS)?;
        tokio::task::spawn_blocking(move || {
            let _looking = looking;
            let listed = host.policy(&config).map_err(|e| CliError::new("failed", e)).and_then(|policy| list_here(&policy, &path, cursor.as_deref()));
            // The pages after the first belong to the same look.
            if cursor.is_none() {
                let outcome = listed.as_ref().map(|_| "ok").unwrap_or_else(|e| e.code.as_str());
                host.audit(crate::audit::batch("machine.list", &peer.name, &path, 0, 0, outcome, json!({"label": caller})));
            }
            match listed {
                Ok(v) => answer.done(v),
                Err(e) => answer.error(&e),
            }
        });
        Ok(())
    }

    /// The other machine asks for files here: this end sends them, as a batch towards it.
    fn on_get(self: &Arc<Self>, peer: Peer, config: Config, batch: String, answer: Answer, p: Value) -> Result<(), CliError> {
        let host = self.host()?;
        let texts = |k: &str| -> Vec<String> { p[k].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default() };
        let (paths, exclude) = (texts("paths"), texts("exclude"));
        let caller = printable(p["caller"].as_str().unwrap_or(""), 64);
        let stop = Stop::default();
        let key = key(&peer.device_id, &batch);
        {
            let mut st = self.lock();
            // Asked again after a dropped session: it is still being sent, and answers at the end.
            if st.outgoing.contains_key(&key) {
                return Ok(());
            }
            if st.outgoing.keys().filter(|k| of_peer(k, &peer.device_id)).count() >= MAX_BATCHES {
                return Err(CliError::new("rate_limited", "too many transfers at once"));
            }
            st.outgoing.insert(key.clone(), stop.clone());
        }
        let engine = self.clone();
        tokio::spawn(async move {
            let _gone = Finally(|| {
                engine.lock().outgoing.remove(&key);
            });
            let working = async {
                loop {
                    tokio::time::sleep(WORKING_EVERY).await;
                    if let Some(handle) = host.session(&peer.device_id) {
                        Answer { handle, id: answer.id.clone() }.part(json!({}));
                    }
                }
            };
            let sent = tokio::select! {
                r = send::for_get(&engine, &host, &peer, config, &batch, paths, exclude, &stop) => r,
                () = working => unreachable!("it never ends"),
            };
            let (folder, r) = sent;
            let (files, bytes, outcome) = match &r {
                Ok((t, _)) => (t.files, t.bytes, t.failed.outcome().to_string()),
                Err(e) => (0, 0, e.code.clone()),
            };
            host.audit(crate::audit::batch("machine.get", &peer.name, &folder, files, bytes, &outcome, json!({"label": caller})));
            // The session may be another one by now.
            let Some(handle) = host.session(&peer.device_id) else { return };
            let answer = Answer { handle, id: answer.id };
            match r {
                Ok((t, unlisted)) => {
                    let mut v = json!({"files": t.files, "bytes": t.bytes, "skipped": t.skipped, "left": t.left, "unlisted": unlisted, "closed": t.closed.names, "closedMore": t.closed.more});
                    t.failed.to_wire(&mut v);
                    answer.done(v);
                }
                Err(e) => answer.error(&e),
            }
        });
        Ok(())
    }

    // endregion

    // region Requests to the other machine

    pub fn on_response(&self, peer: &str, payload: Option<Value>) {
        let Some(p) = payload.filter(|p| p["version"] == 1) else { return };
        let Some(id) = p["id"].as_str() else { return };
        let tx = self.lock().answers.get(&key(peer, id)).map(|w| w.1.clone());
        if let Some(tx) = tx {
            let _ = tx.send(p);
        }
    }

    /// Sends one request and waits for its answer: the parts that carry something, then the last one.
    async fn ask(&self, peer: &str, h: &Handle, mut body: Value) -> Result<Vec<Value>, Lost> {
        let id = body["id"].as_str().map(str::to_string).unwrap_or_else(crypto::uuid4);
        (body["version"], body["id"]) = (json!(1), json!(id));
        if body.to_string().len() > MAX_MESSAGE {
            return Err(Lost::Refused(CliError::new("too_large", "too many paths or patterns for one command")));
        }
        let key = key(peer, &id);
        let (tx, mut rx) = mpsc::unbounded_channel();
        self.lock().answers.insert(key.clone(), (h.local_id, tx));
        let _gone = Finally(|| {
            self.lock().answers.remove(&key);
        });
        if !h.is_open() {
            return Err(Lost::Session);
        }
        h.send_json("machine.request", &body);
        let mut parts = Vec::new();
        loop {
            let deadline = tokio::time::Instant::now() + ANSWER_TIMEOUT;
            let v = loop {
                // A session that ended before the wait began has no `closed` to come.
                let look = (tokio::time::Instant::now() + Duration::from_secs(1)).min(deadline);
                match tokio::time::timeout_at(look, rx.recv()).await {
                    Ok(Some(v)) => break v,
                    Ok(None) => return Err(Lost::Session),
                    Err(_) if !h.is_open() || tokio::time::Instant::now() >= deadline => return Err(Lost::Session),
                    Err(_) => {}
                }
            };
            if v["ok"] != true {
                return Err(Lost::Refused(refused(&v)));
            }
            let last = v["last"] != false;
            if last || ["plan", "unsaved"].iter().any(|k| v[*k].as_array().is_some_and(|p| !p.is_empty())) {
                parts.push(v);
            }
            if last {
                return Ok(parts);
            }
            // More parts than entries is no plan.
            if parts.len() > PER_MESSAGE {
                return Err(Lost::Refused(CliError::new("incompatible", "the other machine's answer never ended")));
            }
        }
    }

    /// The session with `peer`, and that it is set up for this at all.
    async fn reach(&self, host: &Arc<dyn Host>, peer: &Peer, timeout: Duration) -> Result<Handle, CliError> {
        let h = host.connect(peer, timeout).await?;
        if host.features(&peer.device_id).get(FEATURE) != Some(&Value::Bool(true)) {
            return Err(CliError::new("not_set_up", format!("{} is not set up for files between machines. Run this there: bridgey setup", peer.name)));
        }
        Ok(h)
    }

    /// A session again after one dropped, within a minute.
    async fn reach_again(&self, host: &Arc<dyn Host>, peer: &Peer) -> Result<Handle, CliError> {
        let deadline = tokio::time::Instant::now() + RECONNECT;
        loop {
            // Forgotten meanwhile: nothing to go on with.
            if host.peer(&peer.device_id).is_none_or(|p| p.machine.is_none()) {
                return Err(Stop::error("forgotten", &peer.name));
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return Err(interrupted(&peer.name));
            }
            if let Ok(h) = host.connect(peer, left).await {
                if h.is_open() && host.features(&peer.device_id).get(FEATURE) == Some(&Value::Bool(true)) {
                    return Ok(h);
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Tells the other machine that a batch is over. Nothing waits for its answer.
    fn tell_cancelled(&self, host: &Arc<dyn Host>, peer: &str, batch: &str) {
        if let Some(h) = host.session(peer) {
            h.send_json("machine.request", &json!({"version": 1, "id": crypto::uuid4(), "op": "cancel", "batch": batch}));
        }
    }

    // endregion

    // region Commands

    /// `bridgey send PATH... MACHINE:FOLDER`.
    pub async fn send(self: &Arc<Self>, peer: &Peer, args: &Value, events: &mpsc::UnboundedSender<Value>, stop: &Stop) -> Result<Value, CliError> {
        let host = self.host()?;
        let dest = args["dest"].as_str().unwrap_or("");
        let sent = send::for_put(self, &host, peer, args, events, stop).await;
        let outcome = |r: &Result<Tally, CliError>| match r {
            Ok(t) => t.failed.outcome().to_string(),
            Err(e) => e.code.clone(),
        };
        let (folder, files, bytes) = match &sent {
            Ok(t) => (t.folder.as_str(), t.files, t.bytes),
            Err(_) => (dest, 0, 0),
        };
        host.audit(crate::audit::batch("machine.put", &peer.name, folder, files, bytes, &outcome(&sent), args["caller"].clone()));
        Ok(result(&host, peer, sent?))
    }

    /// `bridgey get MACHINE:PATH... FOLDER`.
    pub async fn get(self: &Arc<Self>, peer: &Peer, args: &Value, events: &mpsc::UnboundedSender<Value>, stop: &Stop) -> Result<Value, CliError> {
        let host = self.host()?;
        let got = tokio::select! {
            r = self.fetch(&host, peer, args, events) => r,
            why = stop.stopped() => Err(Stop::error(why, &peer.name)),
        };
        let (folder, files, bytes, outcome) = match &got {
            Ok(t) => (t.folder.clone(), t.files, t.bytes, t.failed.outcome().to_string()),
            Err(e) => (args["dest"].as_str().unwrap_or("").to_string(), 0, 0, e.code.clone()),
        };
        host.audit(crate::audit::batch("machine.get", &peer.name, &folder, files, bytes, &outcome, args["caller"].clone()));
        Ok(result(&host, peer, got?))
    }

    async fn fetch(self: &Arc<Self>, host: &Arc<dyn Host>, peer: &Peer, args: &Value, events: &mpsc::UnboundedSender<Value>) -> Result<Tally, CliError> {
        let paths = args_paths(args)?;
        let names: Vec<String> = paths.iter().map(|p| names::source_name(p).ok_or_else(|| CliError::new("usage", format!("{p}: name the file or folder itself")))).collect::<Result<_, _>>()?;
        distinct(&names)?;
        let dest = args["dest"].as_str().unwrap_or("");
        if !Path::new(dest).is_absolute() || dest.split('/').any(|p| p == "..") {
            return Err(CliError::new("usage", format!("{dest}: the daemon takes absolute paths")));
        }
        let batch = crypto::uuid4();
        let expected = Arc::new(Expected { dest: dest.to_string(), if_exists: IfExists::parse(&args["ifExists"])?, names, batch: Mutex::new(None) });
        // Rules in the patterns are checked where they are used; this end only says so sooner.
        names::Exclude::new(&args_exclude(args)).map_err(|e| CliError::new("usage", e))?;
        let key = key(&peer.device_id, &batch);
        self.lock().expected.insert(key.clone(), expected.clone());
        let over = std::sync::atomic::AtomicBool::new(false);
        // However this ends, from here on nothing for this batch is taken any more.
        let _closed = Finally(|| {
            self.lock().expected.remove(&key);
            let b = expected.batch.lock().unwrap().clone();
            if let Some(b) = b {
                self.end(&b, "cancelled");
            }
            if !over.load(std::sync::atomic::Ordering::Relaxed) {
                self.tell_cancelled(host, &peer.device_id, &batch);
            }
        });
        let body = json!({"op": "get", "id": crypto::uuid4(), "batch": batch, "paths": paths, "exclude": args_exclude(args), "caller": label(args)});
        let mut h = self.reach(host, peer, host.patience()).await?;
        let (mut losses, mut seen, mut planned) = (0, 0, false);
        let mut speed = Speed::default();
        let last = loop {
            let mut tick = ticks();
            let mut asking = Box::pin(self.ask(&peer.device_id, &h, body.clone()));
            let r = loop {
                tokio::select! {
                    r = &mut asking => break r,
                    _ = tick.tick() => {
                        let b = expected.batch.lock().unwrap().clone();
                        let Some(b) = b else { continue };
                        if let Some(plan) = b.planned() {
                            if !std::mem::replace(&mut planned, true) {
                                let _ = events.send(json!({"event": "plan", "files": plan.files, "bytes": plan.bytes, "skipped": plan.skipped}));
                            }
                            let _ = events.send(speed.event(host, &peer.device_id, plan.files, plan.saved, plan.here, plan.bytes));
                        }
                    }
                }
            };
            drop(asking);
            match r {
                Ok(mut parts) => break parts.pop().unwrap_or(Value::Null),
                Err(Lost::Refused(e)) => return Err(e),
                // Everything came, only the last word did not.
                Err(Lost::Session) if expected.batch.lock().unwrap().as_ref().is_some_and(|b| b.finished()) => break Value::Null,
                Err(Lost::Session) => {}
            }
            let here = expected.batch.lock().unwrap().as_ref().map(|b| b.here()).unwrap_or(0);
            losses = if here > seen { 1 } else { losses + 1 };
            seen = here;
            if losses > MAX_LOSSES {
                return Err(interrupted(&peer.name));
            }
            let _ = events.send(json!({"event": "reconnecting"}));
            h = self.reach_again(host, peer).await?;
        };
        over.store(true, std::sync::atomic::Ordering::Relaxed);
        let b = expected.batch.lock().unwrap().clone().ok_or_else(|| CliError::new("transfer_failed", format!("{} sent nothing", peer.name)))?;
        // A quick one is over before the first look at it.
        if let Some(plan) = b.planned().filter(|_| !planned) {
            let _ = events.send(json!({"event": "plan", "files": plan.files, "bytes": plan.bytes, "skipped": plan.skipped}));
        }
        let mut t = b.tally();
        t.left = last["left"].as_u64().unwrap_or(0);
        let text = |v: &Value| v.as_str().filter(|p| names::valid(p)).map(str::to_string);
        t.closed = Closed { names: last["closed"].as_array().into_iter().flatten().filter_map(text).take(20).collect(), more: last["closedMore"].as_u64().unwrap_or(0) };
        // The sender knows why a file never came, and which ones it could not even list (`unlisted`).
        let theirs: HashMap<&str, &'static str> = last["failed"].as_array().into_iter().flatten().filter_map(|f| Some((f["path"].as_str().filter(|p| names::valid(p))?, known(f["code"].as_str()?)))).collect();
        let mut failed = Failures::default();
        for (path, code) in &t.failed.list {
            failed.add(path, if *code == "not_sent" { theirs.get(path.as_str()).copied().unwrap_or(code) } else { code });
        }
        let ours: std::collections::HashSet<&str> = t.failed.list.iter().map(|f| f.0.as_str()).collect();
        for (path, code) in theirs.iter().filter(|(p, _)| !ours.contains(*p)) {
            failed.add(path, code);
        }
        failed.list.sort();
        let unlisted = last["unlisted"].as_u64().unwrap_or(0);
        failed.other |= t.failed.other || unlisted > 0;
        failed.more = (t.failed.count() + unlisted).saturating_sub(failed.list.len() as u64);
        t.failed = failed;
        Ok(t)
    }

    /// `bridgey ls MACHINE:[PATH]`.
    pub async fn list(self: &Arc<Self>, peer: &Peer, args: &Value) -> Result<Value, CliError> {
        let host = self.host()?;
        let path = arg_str(args, "path").unwrap_or("~").to_string();
        let r = self.list_there(&host, peer, &path, args).await;
        let outcome = r.as_ref().map(|_| "ok").unwrap_or_else(|e| e.code.as_str());
        host.audit(crate::audit::batch("machine.list", &peer.name, &path, 0, 0, outcome, args["caller"].clone()));
        r
    }

    async fn list_there(&self, host: &Arc<dyn Host>, peer: &Peer, path: &str, args: &Value) -> Result<Value, CliError> {
        let h = self.reach(host, peer, host.patience()).await?;
        let (mut entries, mut size, mut cursor, mut pages) = (Vec::new(), 0, None::<String>, 0);
        let truncated = loop {
            let mut body = json!({"op": "list", "path": path, "caller": label(args)});
            if let Some(c) = &cursor {
                body["cursor"] = json!(c);
            }
            let v = match self.ask(&peer.device_id, &h, body).await {
                Ok(mut parts) => parts.pop().unwrap_or(Value::Null),
                Err(Lost::Refused(e)) => return Err(e),
                Err(Lost::Session) => return Err(CliError::new("unreachable", format!("the session with {} ended", peer.name))),
            };
            let before = entries.len();
            for e in v["entries"].as_array().into_iter().flatten() {
                let kind = e["kind"].as_str().filter(|k| ["file", "dir", "link", "other"].contains(k)).unwrap_or("other");
                let name: String = e["name"].as_str().unwrap_or("").chars().take(255).collect();
                let mut entry = json!({"name": name, "kind": kind, "size": e["size"].as_u64(), "mtimeMs": e["mtimeMs"].as_u64(), "exec": e["exec"] == true});
                if e["blocked"] == true {
                    entry["blocked"] = json!(true);
                }
                size += entry.to_string().len() + 1;
                if size > MAX_LISTED {
                    break;
                }
                entries.push(entry);
            }
            pages += 1;
            match v["next"].as_str() {
                None => break size > MAX_LISTED,
                // A list that goes on without a name in it, or for ever, is none.
                Some(_) if size > MAX_LISTED || entries.len() == before || pages >= MAX_PAGES => break true,
                Some(next) => cursor = Some(next.chars().take(1024).collect()),
            }
        };
        Ok(json!({"machine": {"id": peer.device_id, "name": peer.name}, "path": path, "entries": entries, "truncated": truncated}))
    }

    // endregion

    /// The kept answers to `put` and `finish` of a batch that is over.
    fn answered(&self, key: &str) -> Option<(Value, Vec<Value>)> {
        self.lock().finished.iter().find(|f| f.0 == key).map(|f| (f.1.clone(), f.2.clone()))
    }

    /// Requests that came too late for their batch.
    fn late(&self, b: &Batch, work: Work) {
        match (work, self.answered(&key(&b.peer.device_id, &b.id))) {
            (Work::Finish(answer), Some((_, parts))) => answer.all(parts),
            (Work::Finish(answer) | Work::Same(answer, _) | Work::Entries(answer, ..), _) => answer.error(&unknown_batch()),
        }
    }

    /// Loses the batch, or the answer, the next time a sender says `finish`.
    #[cfg(test)]
    fn trip(&self, answer: &Answer, key: &str) {
        let trip = self.lock().trip.take();
        match trip {
            Some("batch") => {
                let b = self.lock().incoming.get(key).cloned().unwrap();
                self.end(&b, "interrupted");
            }
            Some("answer") => answer.handle.close("test"),
            _ => {}
        }
    }

    /// Keeps the answer to `finish` for a while.
    fn finished(&self, b: &Batch, parts: &[Value]) {
        let mut st = self.lock();
        if st.finished.len() >= MAX_FINISHED {
            st.finished.pop_front();
        }
        st.finished.push_back((key(&b.peer.device_id, &b.id), b.place_json(true), parts.to_vec()));
    }

    /// A batch coming in ends, once: no more files for it, partials gone, its line in the log.
    fn end(&self, b: &Arc<Batch>, outcome: &str) {
        if !b.close() {
            return;
        }
        {
            let mut st = self.lock();
            let key = key(&b.peer.device_id, &b.id);
            if st.incoming.get(&key).is_some_and(|now| Arc::ptr_eq(now, b)) {
                st.incoming.remove(&key);
            }
        }
        if let Some(inbox) = self.inbox.get() {
            inbox.drop_batch(&b.peer.device_id, &b.id);
        }
        // The partials that wait for their names.
        let waiting = b.clone();
        tokio::task::spawn_blocking(move || waiting.discard());
        let Ok(host) = self.host() else { return };
        let t = b.tally();
        let outcome = if outcome == "ok" { t.failed.outcome() } else { outcome };
        host.transfer(b.row(match outcome {
            "ok" | "exists" | "partial" => "done",
            "cancelled" => "cancelled",
            _ => "interrupted",
        }));
        // A get has its line from the command that asked for it.
        if !b.ours {
            host.audit(crate::audit::batch("machine.put", &b.peer.name, &b.folder, t.files, t.bytes, outcome, json!({"label": b.caller})));
        }
    }
}

/// Offers, answers to sent files and ended sessions, from the inbox (files.rs).
impl Batches for Engine {
    fn place(&self, peer: &str, machine: &Value, size: u64) -> Result<Box<dyn Place>, &'static str> {
        let (Some(batch), Some(i)) = (machine["batch"].as_str(), machine["i"].as_u64()) else { return Err("unknown_batch") };
        let b = self.lock().incoming.get(&key(peer, batch)).cloned().ok_or("unknown_batch")?;
        // As it stands now: trust, the switch or the folders may have changed since the batch began.
        let (_, config) = self.allow(peer, (!b.ours).then_some(Access::Write)).map_err(|_| "denied")?;
        b.refresh(&*self.host().map_err(|_| "denied")?, &config)?;
        b.place(usize::try_from(i).map_err(|_| "unknown_batch")?, size)
    }

    fn reply(&self, peer: &str, m: &Message, plaintext: Option<&[u8]>) -> bool {
        let Some(id) = &m.transfer_id else { return false };
        let tx = self.lock().files.get(&key(peer, id)).map(|w| w.1.clone());
        let Some(tx) = tx else { return false };
        let payload = plaintext.and_then(|p| serde_json::from_slice(p).ok());
        let _ = tx.send(Reply { kind: m.kind.clone(), message: m.clone(), payload, plaintext: plaintext.map(<[u8]>::to_vec) });
        true
    }

    fn closed(&self, local_id: u64) {
        let mut st = self.lock();
        st.answers.retain(|_, w| w.0 != local_id);
        st.files.retain(|_, w| w.0 != local_id);
    }

    fn forgotten(&self, peer: &str) {
        let (coming, going): (Vec<Arc<Batch>>, Vec<Stop>) = {
            let mut st = self.lock();
            st.asked.retain(|p, _| !p.eq_ignore_ascii_case(peer));
            st.finished.retain(|f| !of_peer(&f.0, peer));
            (st.incoming.iter().filter(|(k, _)| of_peer(k, peer)).map(|(_, b)| b.clone()).collect(), st.outgoing.iter().filter(|(k, _)| of_peer(k, peer)).map(|(_, s)| s.clone()).collect())
        };
        for b in coming {
            self.end(&b, "forgotten");
        }
        for stop in going {
            stop.stop("forgotten");
        }
    }
}

// region Small parts

/// Twice a second at most, also after a pause.
fn ticks() -> tokio::time::Interval {
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick
}

fn unknown_batch() -> CliError {
    CliError::new("unknown_batch", "that transfer is over")
}

fn interrupted(peer: &str) -> CliError {
    CliError::new("interrupted_resumable", format!("The connection to {peer} was lost. Run the same command again to go on from there."))
}

/// Who runs the command, in one word for the other machine's log.
fn label(args: &Value) -> String {
    printable(args["caller"]["label"].as_str().or(args["caller"]["parent"].as_str()).unwrap_or(""), 64)
}

fn args_paths(args: &Value) -> Result<Vec<String>, CliError> {
    let paths: Vec<String> = args["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect();
    match paths.len() {
        0 => Err(CliError::new("usage", "name at least one file or folder")),
        n if n > MAX_SOURCES => Err(CliError::new("usage", format!("at most {MAX_SOURCES} paths in one command; send their folder instead"))),
        _ => Ok(paths),
    }
}

fn args_exclude(args: &Value) -> Vec<String> {
    args["exclude"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect()
}

/// Two sources with one name would be merged where they land.
fn distinct(names: &[String]) -> Result<(), CliError> {
    let mut seen = std::collections::HashSet::new();
    match names.iter().find(|n| !seen.insert(names::folded(n))) {
        Some(n) => Err(CliError::new("usage", format!("two of the paths are called {n}; use one command for each"))),
        None => Ok(()),
    }
}

fn result(host: &Arc<dyn Host>, peer: &Peer, t: Tally) -> Value {
    let mut v = json!({
        "machine": {"id": peer.device_id, "name": peer.name}, "root": t.root, "files": t.files, "bytes": t.bytes, "skipped": t.skipped,
        "renamed": t.renamed, "left": t.left, "closed": t.closed.names, "failed": t.failed.json(), "route": host.route(&peer.device_id),
    });
    if t.closed.more > 0 {
        v["closedMore"] = json!(t.closed.more);
    }
    if t.failed.more > 0 {
        (v["failedMore"], v["failedOther"]) = (json!(t.failed.more), json!(t.failed.other));
    }
    v
}

fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::File => "file",
        Kind::Dir => "dir",
        Kind::Link => "link",
        Kind::Other => "other",
    }
}

/// One page of a folder here, or the one file `path` names.
fn list_here(policy: &Policy, path: &str, cursor: Option<&str>) -> Result<Value, CliError> {
    // The last name of the page before, as bytes: not every name on Linux is text.
    let after = cursor.map(|c| crypto::unb64url(c).ok_or_else(|| CliError::new("usage", "that is not a place in a list"))).transpose()?;
    let failed = |e: io::Error| match io_code(&e) {
        "not_found" => CliError::new("not_found", format!("{path}: no such file or folder")),
        "path_blocked" => CliError::new("path_blocked", format!("{path} is a protected place")),
        code => CliError::new("failed", format!("{path}: {}", words(code))),
    };
    let at = policy.resolve(path, Access::Read)?;
    let entry = |dir: &crate::safedir::SafeDir, e: crate::safedir::Entry| {
        if dir.blocks(&e.name) {
            return json!({"name": e.name, "kind": kind_word(e.kind), "size": 0, "mtimeMs": 0, "exec": false, "blocked": true});
        }
        json!({"name": e.name, "kind": kind_word(e.kind), "size": e.size, "mtimeMs": e.mtime_ms, "exec": e.exec})
    };
    let dir = match policy.open(&at, false) {
        Ok(dir) => dir,
        Err(e) if io_code(&e) == "not_a_folder" => {
            let (dir, name) = parent_of(policy, &at).map_err(failed)?;
            let e = dir.stat(&name).map_err(failed)?.ok_or_else(|| failed(io::ErrorKind::NotFound.into()))?;
            return Ok(json!({"entries": [entry(&dir, e)]}));
        }
        Err(e) => return Err(failed(e)),
    };
    // Every name takes well over 60 bytes in the message.
    let (list, more) = dir.list_after(after.as_deref(), FILL / 60).map_err(failed)?;
    let (mut entries, mut size, mut next, count) = (Vec::new(), 0, None, list.len());
    for e in list {
        let name = crypto::b64url(e.cursor());
        let v = entry(&dir, e);
        size += v.to_string().len() + 1;
        if size > FILL {
            break;
        }
        entries.push(v);
        next = Some(name);
    }
    let mut v = json!({"entries": entries});
    if let Some(next) = next.filter(|_| more || entries_len(&v) < count) {
        v["next"] = json!(next);
    }
    Ok(v)
}

fn entries_len(v: &Value) -> usize {
    v["entries"].as_array().map(Vec::len).unwrap_or(0)
}

/// The open folder a file is in, and its name there.
fn parent_of(policy: &Policy, at: &crate::policy::Allowed) -> io::Result<(crate::safedir::SafeDir, String)> {
    let name = at.rel.file_name().and_then(|n| n.to_str()).ok_or(io::ErrorKind::NotFound)?;
    let parent = crate::policy::Allowed { root: at.root.clone(), rel: at.rel.parent().unwrap_or(Path::new("")).to_path_buf() };
    Ok((policy.open(&parent, false)?, name.to_string()))
}

/// The speed over the last few seconds, for the progress events.
#[derive(Default)]
struct Speed {
    seen: std::collections::VecDeque<(std::time::Instant, u64)>,
    route: Option<(std::time::Instant, Option<String>)>,
}

impl Speed {
    fn event(&mut self, host: &Arc<dyn Host>, peer: &str, files: u64, done: u64, bytes: u64, total: u64) -> Value {
        let now = std::time::Instant::now();
        // Fewer bytes than before: a file started again.
        if self.seen.back().is_some_and(|b| b.1 > bytes) {
            self.seen.clear();
        }
        self.seen.push_back((now, bytes));
        while self.seen.len() > 10 {
            self.seen.pop_front();
        }
        let first = self.seen.front().copied().unwrap_or((now, bytes));
        let seconds = now.duration_since(first.0).as_secs_f64();
        let rate = if seconds > 0.0 { ((bytes - first.1) as f64 / seconds) as u64 } else { 0 };
        if self.route.as_ref().is_none_or(|r| r.0.elapsed() > Duration::from_secs(5)) {
            self.route = Some((now, host.route(peer)));
        }
        json!({"event": "progress", "files": files, "filesDone": done, "bytes": bytes, "total": total, "rate": rate, "route": self.route.as_ref().and_then(|r| r.1.clone())})
    }
}

/// A row of `bridgey transfers` for a whole batch.
#[allow(clippy::too_many_arguments)]
fn row(batch: &str, peer: &Peer, name: String, bytes: u64, total: u64, state: &str, started_at: u64, incoming: bool, path: &str) -> TransferInfo {
    let live = state == "sending" || state == "receiving";
    TransferInfo {
        transfer_id: batch.to_string(),
        device: peer.device_id.clone(),
        name,
        bytes,
        total,
        state: state.into(),
        started_at,
        ended_at: (!live).then(now_ms),
        incoming,
        path: Some(path.to_string()).filter(|p| incoming && !p.is_empty()),
        resumed_from: None,
    }
}

// endregion

// region In the daemon

/// Runs a command's work while its events go out. The command's socket closing stops it.
async fn drive(work: impl Future<Output = Result<Value, CliError>>, mut events: mpsc::UnboundedReceiver<Value>, stop: &Stop, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<Value, CliError> {
    tokio::pin!(work);
    let mut buf = [0u8; 256];
    let mut open = true;
    loop {
        tokio::select! {
            r = &mut work => {
                while let Ok(e) = events.try_recv() {
                    out.event(e).await;
                }
                return r;
            }
            Some(e) = events.recv() => out.event(e).await,
            r = reader.read(&mut buf), if open => if !matches!(r, Ok(n) if n > 0) {
                open = false;
                stop.stop("cancelled");
            },
        }
    }
}

impl Daemon {
    pub fn on_machine_request(self: &Arc<Self>, _local_id: u64, peer: &str, handle: Handle, payload: Option<Value>) {
        self.engine.on_request(peer, handle, payload);
    }

    pub fn on_machine_response(self: &Arc<Self>, _local_id: u64, peer: &str, payload: Option<Value>) {
        self.engine.on_response(peer, payload);
    }

    fn machine_arg(&self, args: &Value) -> Result<Peer, CliError> {
        self.machine(arg_str(args, "machine").ok_or_else(|| CliError::new("usage", "name a machine"))?)
    }

    pub async fn op_machine_send(self: &Arc<Self>, args: &Value, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<Value, CliError> {
        let peer = self.machine_arg(args)?;
        let ((tx, rx), stop) = (mpsc::unbounded_channel(), Stop::default());
        drive(self.engine.send(&peer, args, &tx, &stop), rx, &stop, reader, out).await
    }

    pub async fn op_machine_get(self: &Arc<Self>, args: &Value, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<Value, CliError> {
        let peer = self.machine_arg(args)?;
        let ((tx, rx), stop) = (mpsc::unbounded_channel(), Stop::default());
        drive(self.engine.get(&peer, args, &tx, &stop), rx, &stop, reader, out).await
    }

    pub async fn op_machine_ls(self: &Arc<Self>, args: &Value, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<Value, CliError> {
        let peer = self.machine_arg(args)?;
        let ((_tx, rx), stop) = (mpsc::unbounded_channel(), Stop::default());
        let work = async {
            tokio::select! {
                r = self.engine.list(&peer, args) => r,
                why = stop.stopped() => Err(Stop::error(why, &peer.name)),
            }
        };
        drive(work, rx, &stop, reader, out).await
    }
}

// endregion

#[cfg(test)]
mod tests;
