//! Files over this command's sessions (docs/protocol.md "Files", "Fast transfers" and "Resuming files"): what
//! `bridgey send` runs, and the inbox, where files paired devices send here land.
//!
//! The binary frames, the sender's byte window, the resume records and the rules for names and partial files are the
//! session client's (`bridgey_core::fast`, `resume` and `transfer`, checked against the shared vectors); this module
//! runs them over the CLI's sessions (session.rs), whose daemon routes the replies.

use crate::crypto;
use crate::daemon::{refusal, Reply};
use crate::errors::CliError;
use crate::session::Handle;
use crate::time::now_ms;
use crate::wire::Message;
use bridgey_core::fast::{self, Pacer};
use bridgey_core::resume::{self, Blocks, Running};
use bridgey_core::transfer;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;

// region Sending

/// How long a device has to accept a file, and to confirm it after the last chunk.
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(60);
/// A resumable offer: the receiver may first read what it kept again (up to 256 GiB); each `files.resume.wait` starts
/// this again.
const RESUME_ANSWER_TIMEOUT: Duration = Duration::from_secs(120);
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(60);
/// A transfer whose acknowledgements stop for this long has stalled.
const ACK_STALL: Duration = Duration::from_secs(30);
/// JSON chunks unacknowledged at most, as this command always kept (the apps' 64).
const JSON_WINDOW: i64 = 64;

/// This install's file switches (`transfers.fast` and `transfers.resume` in config.toml): on unless turned off, for a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches {
    pub fast: bool,
    pub resume: bool,
}

impl Default for Switches {
    fn default() -> Switches {
        Switches { fast: true, resume: true }
    }
}

/// How one file goes to one device, decided once as it starts: a sender keeps that form for the whole transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Binary frames of 256 KiB paced by a byte window; else JSON chunks of 24 KiB, 64 unacknowledged at most.
    pub fast: bool,
    /// Offered `resumable`: the receiver may continue after what it kept of an earlier attempt.
    pub resumable: bool,
}

impl Plan {
    /// From the device's latest map (`true` only for JSON true) and this install's switches.
    pub fn new(peer: &Map<String, Value>, size: u64, switches: Switches) -> Plan {
        let shows = |key: &str| peer.get(key) == Some(&Value::Bool(true));
        Plan { fast: switches.fast && shows(fast::FEATURE), resumable: switches.resume && shows(resume::FEATURE) && size > resume::BLOCK }
    }

    pub fn chunk(&self) -> usize {
        if self.fast {
            fast::CHUNK
        } else {
            transfer::FILE_CHUNK
        }
    }
}

/// What a device's latest map shows that the inbox needs (`true` only for JSON true). This command's sessions are
/// always protocol 2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerKeys {
    /// files_resume_draft1: its files may continue after what the inbox kept.
    pub resume: bool,
    /// files_large_draft1: a single file may be up to 256 GiB instead of 10 GiB.
    pub large: bool,
}

impl PeerKeys {
    pub fn of(peer: &Map<String, Value>) -> PeerKeys {
        let shows = |key: &str| peer.get(key) == Some(&Value::Bool(true));
        PeerKeys { resume: shows(resume::FEATURE), large: shows(transfer::LARGE_FEATURE) }
    }
}

/// The largest single file a device takes from `bridgey send`: 256 GiB when its map shows files_large_draft1.
pub fn send_limit(peer: &Map<String, Value>) -> u64 {
    transfer::max_file(PeerKeys::of(peer).large)
}

/// Why `bridgey send` stops before reading a file: over the device's limit.
pub fn too_large(path: &str, limit: u64) -> CliError {
    CliError::new("too_large", format!("{path}: Too large: Bridgey sends files up to {} GB", transfer::limit_gb(limit)))
}

/// Why `bridgey send` stops when the other end refuses the offer: a phone's permission, or a server's inbox that is off.
pub fn files_refused(peer: &str, me: &str) -> CliError {
    CliError::new(
        "not_granted",
        format!("{peer} is not taking files from this device. If it is a phone, turn on \"Send you files\" there: Bridgey, Devices, {me}, Permissions. If it is a server, run this on it: bridgey config set inbox.receive on"),
    )
    .with("feature", "files")
}

/// Why `bridgey send` stops after hashing a file: its length changed while it was read (a download still running).
pub fn changed(path: &str) -> CliError {
    CliError::new("file_changed", format!("{path}: The file changed while Bridgey was reading it. Try again when it has finished."))
}

/// A file hashed for its offer: its SHA-256, size and the prefix hash at every 1 MiB, which answers a `files.resume`
/// without reading the file again.
pub struct Prepared {
    pub sha256: String,
    pub size: u64,
    pub blocks: Blocks,
}

/// [prepare] through an open handle, so the file that is offered is the very file that was opened.
/// `gone` stops it between two reads.
pub async fn prepare_file(mut file: File, gone: Arc<AtomicBool>) -> io::Result<(File, Prepared)> {
    tokio::task::spawn_blocking(move || {
        let mut hasher = Running::new(true);
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if gone.load(Ordering::Relaxed) {
                return Err(io::Error::other("cancelled"));
            }
            match read_full(&mut file, &mut buf)? {
                0 => break,
                n => hasher.update(&buf[..n]),
            }
        }
        file.seek(SeekFrom::Start(0))?;
        let (size, blocks) = (hasher.length(), hasher.blocks());
        Ok((file, Prepared { sha256: crypto::b64(&hasher.finish()), size, blocks }))
    })
    .await
    .map_err(io::Error::other)?
}

pub async fn prepare(path: &Path) -> io::Result<Prepared> {
    let path = path.to_path_buf();
    let (sha256, size, blocks) = tokio::task::spawn_blocking(move || resume::hash_file(&path)).await.map_err(io::Error::other)??;
    Ok(Prepared { sha256, size, blocks })
}

pub struct Outgoing<'a> {
    pub transfer_id: &'a str,
    /// The offer's messageId: a refusal (`agent.request_result`) names it.
    pub offer_id: &'a str,
    pub path: &'a Path,
    pub name: &'a str,
    pub mime: &'a str,
    pub file: &'a Prepared,
    pub plan: Plan,
    /// For messages: the device's name and this install's.
    pub peer_name: &'a str,
    pub me: &'a str,
}

/// What a file of a batch between machines adds to an ordinary send (machine/send.rs).
pub struct InBatch {
    /// The open file, already hashed: read instead of `Outgoing::path`.
    pub file: File,
    /// The offer's `machine` field: the batch and the entry the receiver places it by.
    pub machine: Value,
    /// One window for the files a batch has under way, each with its own tag, so four files together keep no more
    /// unacknowledged than one does.
    pub pacer: Arc<Mutex<Pacer>>,
    pub tag: u64,
}

/// Takes a file's chunks out of the shared window however its send ends.
struct Leave<'a>(&'a Mutex<Pacer>, u64);

impl Drop for Leave<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().forget(self.1);
    }
}

/// What the sender reports while it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Accepted; chunks start after `from` bytes (0, or what the receiver kept).
    Accepted { from: u64 },
    Sent(u64),
}

/// A send that did not finish: the transfer's last state (`rejected`, `cancelled`, `interrupted`, `failed`) and the
/// command's error.
#[derive(Debug)]
pub struct Failed {
    pub state: &'static str,
    pub error: CliError,
    /// Why, in one word, when the receiver's `files.cancel` or this end's own check said so.
    pub code: Option<String>,
}

fn failed(state: &'static str, code: &str, message: impl Into<String>) -> Failed {
    Failed { state, error: CliError::new(code, message), code: None }
}

impl Failed {
    fn because(mut self, code: Option<String>) -> Failed {
        self.code = code;
        self
    }
}

/// The reason inside a `files.cancel` (`insufficient_space`, `busy`, ...), when it has one.
fn cancel_code(r: &Reply) -> Option<String> {
    let code = r.payload.as_ref()?.get("code")?.as_str()?;
    (!code.is_empty() && code.len() <= 32 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')).then(|| code.to_string())
}

enum Next {
    Reply(Box<Reply>),
    Timeout,
    Ended,
}

/// The next reply before `deadline`; `Ended` as soon as the session is gone.
async fn next(rx: &mut mpsc::UnboundedReceiver<Reply>, h: &Handle, deadline: Instant) -> Next {
    loop {
        let tick = (Instant::now() + Duration::from_secs(1)).min(deadline);
        match tokio::time::timeout_at(tick, rx.recv()).await {
            Ok(Some(r)) => return Next::Reply(Box::new(r)),
            Ok(None) => return Next::Ended,
            Err(_) if !h.is_open() => return Next::Ended,
            Err(_) if Instant::now() >= deadline => return Next::Timeout,
            Err(_) => {}
        }
    }
}

/// Reads until `buf` is full or the file ends.
fn read_full(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match file.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Sends one file after `files.offer`: `rx` gets the replies for its transfer ID and offer messageId (the daemon's
/// waiters). JSON chunks or binary frames as the plan says; a resumable offer may continue after what the receiver
/// kept, once the prefix hashes agree. Progress goes to `progress`.
pub async fn send(h: &Handle, rx: &mut mpsc::UnboundedReceiver<Reply>, o: &Outgoing<'_>, progress: &mpsc::UnboundedSender<Progress>) -> Result<u64, Failed> {
    let report = |p: Progress| {
        let _ = progress.send(p);
    };
    send_with(h, rx, o, None, &report).await
}

/// [send], for a file of a batch between machines when `batch` is set.
pub async fn send_with(h: &Handle, rx: &mut mpsc::UnboundedReceiver<Reply>, o: &Outgoing<'_>, batch: Option<InBatch>, progress: &(dyn Fn(Progress) + Send + Sync)) -> Result<u64, Failed> {
    let (id, size, peer) = (o.transfer_id, o.file.size, o.peer_name);
    // A resumable file that stops moving keeps what the receiver has: it ends without files.cancel (as the apps do),
    // and sending it again continues from there.
    let interrupted = |what: &str| {
        if o.plan.resumable {
            Failed { state: "interrupted", error: CliError::new("interrupted_resumable", format!("{what}; send the same file again to continue from what {peer} kept")).with("transferId", id), code: None }
        } else {
            failed("interrupted", "transfer_failed", what)
        }
    };
    let mut offer = json!({"transferId": id, "name": o.name, "mimeType": o.mime, "size": size, "sha256": o.file.sha256});
    let (mut reader, shared) = match batch {
        Some(b) => {
            offer["machine"] = b.machine;
            (b.file, Some((b.pacer, b.tag)))
        }
        // Opened before the offer, so a file that can no longer be read is never offered.
        None => (File::open(o.path).map_err(|e| failed("failed", "transfer_failed", format!("{}: {e}", o.path.display())))?, None),
    };
    if o.plan.resumable {
        offer["resumable"] = Value::Bool(true);
    }
    h.send_json_id("files.offer", &offer, o.offer_id, Some(id.to_string()));
    let mut deadline = Instant::now() + if o.plan.resumable { RESUME_ANSWER_TIMEOUT } else { ACCEPT_TIMEOUT };
    let offset = loop {
        let r = match next(rx, h, deadline).await {
            Next::Reply(r) => r,
            Next::Ended => return Err(interrupted("the session ended")),
            Next::Timeout => {
                h.send_outer("files.cancel", id, None);
                return Err(failed("failed", "timeout", format!("{peer} did not accept the file in time")));
            }
        };
        match r.kind.as_str() {
            "files.accept" => break 0,
            "files.rejected" => return Err(Failed { state: "rejected", error: files_refused(peer, o.me), code: None }),
            "agent.request_result" => {
                if let Some(e) = refusal(r.payload.as_ref().unwrap_or(&Value::Null), peer, o.me) {
                    return Err(Failed { state: "rejected", error: e, code: None });
                }
            }
            "files.resume" if o.plan.resumable => {
                // Continue after the receiver's bytes only when their SHA-256 is this file's own over the same length.
                let sha256 = crypto::unb64(&o.file.sha256).unwrap_or_default();
                let plain = r.plaintext.as_deref().unwrap_or_default();
                let (mut at, mut reason) = resume::sender_answer(plain, id, size, &sha256, &o.file.blocks);
                if at > 0 && reader.seek(SeekFrom::Start(at)).is_err() {
                    (at, reason) = (0, Some("unreadable"));
                    let _ = reader.seek(SeekFrom::Start(0));
                }
                h.send_encrypted("files.resume.ack", resume::ack_payload(id, at, reason), Some(id.to_string()));
                break at;
            }
            "files.resume" => {
                // Never offered resumable: the receiver broke the rules, so the file ends here.
                h.send_outer("files.cancel", id, None);
                return Err(failed("failed", "transfer_failed", format!("{peer} answered with a resume this file was not offered for")));
            }
            // The receiver is still reading what it kept of this file: wait for its answer a while longer.
            "files.resume.wait" if o.plan.resumable => deadline = Instant::now() + RESUME_ANSWER_TIMEOUT,
            "files.cancel" => return Err(failed("cancelled", "transfer_failed", format!("cancelled on {peer}")).because(cancel_code(&r))),
            _ => {}
        }
    };
    progress(Progress::Accepted { from: offset });
    let chunk = o.plan.chunk();
    let (pacer, tag) = shared.unwrap_or_else(|| (Arc::new(Mutex::new(Pacer::new(o.plan.fast, chunk, None))), 0));
    let _leave = Leave(&pacer, tag);
    let (mut sequence, mut acked, mut sent) = (0u64, -1i64, offset);
    let mut stall = Instant::now() + ACK_STALL;
    let mut buf = vec![0u8; chunk];
    loop {
        // Acknowledgements that are here already, then a wait while the window is full.
        loop {
            let full = if o.plan.fast { !pacer.lock().unwrap().room_for(tag, chunk) } else { sequence as i64 - acked > JSON_WINDOW };
            let r = if full {
                match next(rx, h, stall).await {
                    Next::Reply(r) => r,
                    Next::Ended => return Err(interrupted("the session ended")),
                    Next::Timeout => {
                        if !o.plan.resumable {
                            h.send_outer("files.cancel", id, None);
                        }
                        return Err(interrupted("the transfer stalled"));
                    }
                }
            } else {
                match rx.try_recv() {
                    Ok(r) => Box::new(r),
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => return Err(interrupted("the session ended")),
                }
            };
            match r.kind.as_str() {
                "files.chunk.ack" => {
                    if let Some(s) = r.message.sequence {
                        acked = acked.max(s.min(sequence as i64 - 1));
                        if o.plan.fast && s >= 0 {
                            pacer.lock().unwrap().acknowledged_for(tag, s as u64, std::time::Instant::now());
                        }
                        stall = Instant::now() + ACK_STALL;
                    }
                }
                "files.cancel" => return Err(failed("cancelled", "transfer_failed", format!("cancelled on {peer}")).because(cancel_code(&r))),
                _ => {}
            }
        }
        let n = read_full(&mut reader, &mut buf).map_err(|e| failed("failed", "transfer_failed", e.to_string()))?;
        if (n == 0 && sent != size) || sent + n as u64 > size {
            // The file changed since it was hashed: tell the other device to let go.
            h.send_outer("files.cancel", id, None);
            return Err(failed("failed", "transfer_failed", "the file changed while it was being sent").because(Some("file_changed".into())));
        }
        if n == 0 {
            break;
        }
        let ok = if o.plan.fast {
            pacer.lock().unwrap().sent_for(tag, sequence, n, std::time::Instant::now());
            h.send_fast_chunk(id, sequence, buf[..n].to_vec())
        } else {
            h.send_chunk(id, sequence as i64, buf[..n].to_vec())
        };
        if !ok {
            return Err(interrupted("the session ended"));
        }
        sequence += 1;
        sent += n as u64;
        progress(Progress::Sent(sent));
    }
    h.send_json_id("files.complete", &json!({"transferId": id, "sha256": o.file.sha256}), &crypto::uuid4(), Some(id.to_string()));
    let deadline = Instant::now() + COMPLETE_TIMEOUT;
    loop {
        match next(rx, h, deadline).await {
            Next::Reply(r) if r.kind == "files.complete.ack" => return Ok(offset),
            Next::Reply(r) if r.kind == "files.cancel" => return Err(failed("failed", "transfer_failed", format!("{peer} could not verify the file")).because(cancel_code(&r))),
            Next::Reply(_) => {}
            // Every byte went: a resumable file's receiver kept them all, and sending it again finishes at once.
            Next::Ended => return Err(interrupted("the session ended before the file was confirmed")),
            Next::Timeout => return Err(failed("failed", "transfer_failed", format!("no confirmation from {peer}"))),
        }
    }
}

// endregion

// region Receiving

/// Where one file of a batch between machines lands (machine/receive.rs). The batch settled all of it before the offer
/// came; the inbox only writes the bytes. `part` is the hidden partial's name in the folder.
pub trait Place: Send + Sync {
    fn batch(&self) -> &str;
    /// The open folder's path, for the partial's record and the free-space check.
    fn folder(&self) -> PathBuf;
    /// What tells this file from the others of the same device in the partials' records.
    fn label(&self) -> String;
    fn create(&self, part: &str) -> io::Result<File>;
    /// A partial kept from an earlier attempt, to go on with.
    fn reopen(&self, part: &str) -> io::Result<File>;
    /// `part` in the folder is the very file open as `file`.
    fn holds(&self, part: &str, file: &File) -> bool;
    fn remove(&self, part: &str);
    /// Takes the verified partial: its time, its permissions, its bytes on the disk, then its final name. The place may
    /// put off the last two for a group of small files (machine/receive.rs). The error is the word the sender gets.
    fn save(&self, file: File, part: &str) -> Result<(), &'static str>;
    /// Bytes here so far, those of an earlier attempt included.
    fn progress(&self, bytes: u64);
    /// It did not arrive.
    fn failed(&self, why: &str);
}

/// The batches between machines, as the inbox sees them (machine/mod.rs).
pub trait Batches: Send + Sync {
    /// The place for an offer that names a batch, or the word it is refused with. Nothing else in the offer counts.
    fn place(&self, peer: &str, machine: &Value, size: u64) -> Result<Box<dyn Place>, &'static str>;
    /// An answer to a file this end is sending in a batch. False when it is not one.
    fn reply(&self, peer: &str, m: &Message, plaintext: Option<&[u8]>) -> bool;
    /// A session ended.
    fn closed(&self, local_id: u64);
    /// A device was unpaired.
    fn forgotten(&self, peer: &str);
}

/// Files coming in at once from one device (the session client's limit).
const MAX_INCOMING: usize = 4;
/// Progress for a file coming in is reported at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(500);
/// How often a receiver reading a kept partial again sends `files.resume.wait`, well inside the sender's 120 s.
const RESUME_WAIT_EVERY: Duration = Duration::from_secs(30);
/// While a file comes in, free space is checked again after this many bytes.
const SPACE_CHECK_EVERY: u64 = 4 * 1024 * 1024;
/// The default floor: at least this much free on the inbox's volume...
const MIN_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// ...or this share of the volume, whichever is more.
const MIN_FREE_PERCENT: f64 = 5.0;

/// What stays free for files between the person's own machines: 2 GiB, or 1% of a disk where that is less. The person
/// asked for these files, so the inbox's share of a large disk would only be in the way.
fn machine_floor(total: u64) -> u64 {
    MIN_FREE_BYTES.min(total / 100)
}

/// What the inbox keeps free on its volume (`inbox.min_free`): a file is refused when taking it would leave less, and
/// stopped when, while it comes in, what is still to arrive would.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MinFree {
    /// Not set: 2 GiB or 5% of the volume, whichever is more.
    Default,
    Bytes(u64),
    /// A share of the volume, 0 to 100.
    Percent(f64),
}

impl MinFree {
    /// `2G`, `500M`, `1T`, `4096` (bytes; K, M, G and T are powers of 1,024) or `10%`.
    pub fn parse(raw: &str) -> Option<MinFree> {
        let raw = raw.trim();
        if let Some(p) = raw.strip_suffix('%') {
            return p.trim().parse::<f64>().ok().filter(|p| (0.0..=100.0).contains(p)).map(MinFree::Percent);
        }
        let (digits, unit) = match raw.find(|c: char| !c.is_ascii_digit()) {
            Some(i) => raw.split_at(i),
            None => (raw, ""),
        };
        let shift = match unit.trim().to_ascii_uppercase().trim_end_matches("IB").trim_end_matches('B') {
            "" => 0,
            "K" => 10,
            "M" => 20,
            "G" => 30,
            "T" => 40,
            _ => return None,
        };
        digits.parse::<u64>().ok()?.checked_mul(1u64 << shift).map(MinFree::Bytes)
    }

    /// The floor on a volume of `total` bytes; never under the apps' 64 MiB margin.
    pub fn floor(&self, total: u64) -> u64 {
        let share = |p: f64| (total as f64 * p / 100.0) as u64;
        let floor = match *self {
            MinFree::Default => MIN_FREE_BYTES.max(share(MIN_FREE_PERCENT)),
            MinFree::Bytes(b) => b,
            MinFree::Percent(p) => share(p),
        };
        floor.max(transfer::FREE_SPACE_MARGIN)
    }
}

/// Free and total bytes for this user on the volume holding a folder, or None when the system does not say.
pub type SpaceProbe = Arc<dyn Fn(&Path) -> Option<(u64, u64)> + Send + Sync>;

/// statvfs(3): what this user may still write (`f_bavail`), and the volume's size.
pub fn volume_space(dir: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: a zeroed statvfs is a valid out value and `path` is a NUL-terminated string that outlives the call.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)]
    let (frsize, avail, blocks) = (stat.f_frsize as u64, stat.f_bavail as u64, stat.f_blocks as u64);
    Some((avail.saturating_mul(frsize), blocks.saturating_mul(frsize)))
}

/// Where files land and what the inbox takes (config.toml `inbox.*`, `transfers.resume`).
#[derive(Clone)]
pub struct InboxConfig {
    /// `inbox.dir`, `~/bridgey-inbox` by default.
    pub dir: PathBuf,
    /// `inbox.receive`: off answers every offer `files.rejected`.
    pub receive: bool,
    /// `transfers.resume`: keep what came of an interrupted file and continue it on the next attempt.
    pub resume: bool,
    /// The kept partials' records (`state/file-resume.json`, 0600); None keeps them in memory.
    pub records: Option<PathBuf>,
    /// `inbox.min_free`.
    pub min_free: MinFree,
    /// Free space on the inbox's volume: `volume_space`, or a stand-in in tests.
    pub space: SpaceProbe,
}

/// What the inbox tells the daemon, for `bridgey transfers`, the log and the audit log. Never file contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    Incoming { transfer_id: String, device: String, name: String, size: u64 },
    Progress { transfer_id: String, bytes: u64 },
    Saved { transfer_id: String, device: String, name: String, path: PathBuf, size: u64, resumed_from: u64 },
    Failed { transfer_id: String, device: String, name: String, reason: String },
    /// Refused (`during` false) or stopped (`during` true) because it would leave less than `floor` free: `needed`
    /// bytes still to come for it and the files already arriving, `free` on the volume.
    NoSpace { transfer_id: String, device: String, name: String, size: u64, needed: u64, free: u64, floor: u64, during: bool },
}

impl Report {
    /// The daemon's log line for a file that ended, or None. Sizes and the device only: never a name or contents.
    pub fn log_line(&self, device_name: &str) -> Option<String> {
        Some(match self {
            Report::Saved { size, resumed_from, .. } if *resumed_from > 0 => format!("file from {device_name} saved ({size} bytes, {resumed_from} kept from before)"),
            Report::Saved { size, .. } => format!("file from {device_name} saved ({size} bytes)"),
            Report::Failed { reason, .. } => format!("file from {device_name} not saved: {}", crate::session::printable(reason, 32)),
            Report::NoSpace { needed, free, floor, during, .. } => format!(
                "file from {device_name} {}: insufficient_space ({needed} bytes still to come, {free} free, keeping {floor} free)",
                if *during { "stopped" } else { "refused" }
            ),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Reading a kept partial again, whose record says this many verified bytes with this SHA-256.
    Checking { length: u64, prefix: [u8; 32] },
    /// `files.resume` sent for this offset; waiting for `files.resume.ack`.
    Proposed(u64),
    Receiving,
}

/// A file coming in: written to a hidden partial in the inbox through one handle, and hashed as it arrives.
struct Incoming {
    local_id: u64,
    peer: String,
    handle: Handle,
    name: String,
    size: u64,
    sha256: Vec<u8>,
    received: u64,
    next_sequence: u64,
    dir: PathBuf,
    part: PathBuf,
    file: File,
    hasher: Running,
    resumable: bool,
    phase: Phase,
    /// `received` when the record was last written.
    checkpoint: u64,
    resumed_from: u64,
    reported: Instant,
    /// Bytes written since free space was last checked.
    unchecked: u64,
    /// The volume it is written to.
    volume: u64,
    /// A file of a batch between machines: where it lands. None for the inbox.
    place: Option<Box<dyn Place>>,
}

impl Incoming {
    fn remove_part(&self) {
        match (&self.place, self.part.file_name().and_then(|n| n.to_str())) {
            (Some(place), Some(part)) => place.remove(part),
            _ => {
                let _ = fs::remove_file(&self.part);
            }
        }
    }

    /// The record of this partial with `verified` bytes and their SHA-256.
    fn record(&self, verified: (u64, [u8; 32])) -> Option<resume::Record> {
        Some(resume::Record {
            peer: self.peer.clone(),
            size: self.size,
            sha256: crypto::b64(&self.sha256),
            length: verified.0,
            prefix: crypto::b64(&verified.1),
            dir: self.dir.clone(),
            part: self.part.file_name()?.to_str()?.to_string(),
            name: self.name.clone(),
            updated: 0,
            folder: None,
            transfer: String::new(),
        })
    }
}

/// An offer whose place is still being looked up, off the async threads.
struct Pending {
    local_id: u64,
    peer: String,
    batch: Option<String>,
    /// Its session, its batch or its sender gave up meanwhile, and why.
    dropped: Option<&'static str>,
}

/// An interrupted file whose bytes are on their way to the disk, so that its record may name them.
struct Keeping {
    ticket: u64,
    peer: String,
    /// The device was unpaired meanwhile: it goes instead.
    dropped: bool,
}

struct InboxState {
    incoming: HashMap<String, Incoming>,
    pending: HashMap<String, Pending>,
    keeping: Vec<Keeping>,
    tickets: u64,
    /// Transfers that ended here, so an offer cannot reuse one.
    ended: VecDeque<String>,
    store: resume::Store,
    records: Arc<Records>,
    /// The version of the records that `records` was last asked to write.
    version: u64,
    aside: Aside,
}

/// The kept partials' records on disk. Written off the lock, so an older write that comes late is dropped.
struct Records {
    path: Option<PathBuf>,
    written: Mutex<u64>,
}

impl Records {
    fn write(&self, version: u64, bytes: &[u8]) {
        let Some(path) = &self.path else { return };
        let mut written = self.written.lock().unwrap();
        if version > *written {
            *written = version;
            let _ = crate::paths::write_private(path, bytes);
        }
    }
}

/// Runs what may take long off the async threads and off the inbox's lock: a sync, or a folder that does not answer.
/// Every session shares the loop that calls the inbox, so one slow disk would stop them all.
#[derive(Clone, Default)]
struct Aside(Arc<(Mutex<usize>, Condvar)>);

impl Aside {
    fn run(&self, work: impl FnOnce() + Send + 'static) {
        struct Done(Aside);
        impl Drop for Done {
            fn drop(&mut self) {
                *self.0 .0 .0.lock().unwrap() -= 1;
                self.0 .0 .1.notify_all();
            }
        }
        *self.0 .0.lock().unwrap() += 1;
        let done = Done(self.clone());
        let work = move || {
            let _done = done;
            work();
        };
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => drop(rt.spawn_blocking(work)),
            Err(_) => work(),
        }
    }

    /// Waits until nothing is left to do.
    #[cfg(test)]
    fn quiet(&self) {
        let mut n = self.0 .0.lock().unwrap();
        while *n > 0 {
            n = self.0 .1.wait(n).unwrap();
        }
    }
}

/// The files paired devices send here. One per daemon; cheap to clone.
#[derive(Clone)]
pub struct Inbox {
    config: Arc<InboxConfig>,
    state: Arc<Mutex<InboxState>>,
    /// An interrupted file is on the disk, or gone.
    kept: Arc<Condvar>,
    batches: Arc<OnceLock<Weak<dyn Batches>>>,
    report: mpsc::UnboundedSender<Report>,
}

/// A new partial: `O_CREAT | O_EXCL | O_NOFOLLOW`, 0600. A name that exists, a dangling link included, is never
/// opened, so a new part is this user's own file with one name and needs no owner or link check (security review
/// 1.0, F1 and its follow-up).
fn create_partial(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)
}

/// Moves a verified partial to the first free name, only while its name still names the very file written through
/// `file`, and checks the saved name the same way afterwards: a link or another file put in the partial's place, even
/// between the check and the move, is never published (security review 1.0, F1).
fn publish(file: &File, part: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    let ours = file.metadata()?;
    let same = |m: &fs::Metadata| m.file_type().is_file() && m.dev() == ours.dev() && m.ino() == ours.ino();
    if !same(&fs::symlink_metadata(part)?) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the partial was replaced"));
    }
    let target = transfer::place(part, dir, name)?;
    if !fs::symlink_metadata(&target).is_ok_and(|m| same(&m)) {
        let _ = fs::remove_file(&target);
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the partial was replaced"));
    }
    Ok(target)
}

/// The inbox folder, made 0700 when this creates it (an existing folder keeps its mode).
fn ensure_dir(dir: &Path) -> io::Result<()> {
    if !dir.exists() {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    if fs::metadata(dir)?.is_dir() {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, "not a folder"))
    }
}

impl InboxState {
    /// Deletes the partials whose records went and saves the records.
    fn partials_changed(&mut self, gone: Vec<PathBuf>) {
        self.version += 1;
        let (records, version, bytes) = (self.records.clone(), self.version, self.store.encode());
        self.aside.run(move || {
            for part in gone {
                // Only names this command gives partials (`resume::valid_part`); records with any other name never load.
                let _ = fs::remove_file(part);
            }
            records.write(version, &bytes);
        });
    }

    fn save_record(&mut self, record: resume::Record) {
        let gone = self.store.save(record, now_ms());
        self.partials_changed(gone);
    }

    fn release(&mut self, part: &Path, keep: bool) {
        if self.store.release(part, keep) {
            self.partials_changed(Vec::new());
        }
    }

    fn ended(&mut self, id: &str) {
        self.ended.push_back(id.to_string());
        if self.ended.len() > 64 {
            self.ended.pop_front();
        }
    }

    /// Taking `needed` more bytes, with what the files arriving on the same volume still need, would leave less than the
    /// floor free on it: (still to come, free, floor). Unknown free space takes the file, as the apps do.
    fn short_of_room(&self, room: &Room, needed: u64) -> Option<(u64, u64, u64)> {
        let (free, floor) = room.space?;
        let arriving: u64 = self.incoming.values().filter(|i| room.volume.is_none_or(|v| v == i.volume)).map(|i| i.size.saturating_sub(i.received)).sum();
        let coming = needed.saturating_add(arriving);
        (free < coming.saturating_add(floor)).then_some((coming, free, floor))
    }
}

/// The volume a folder is on, as it was looked at just now: free bytes and the floor.
struct Room {
    volume: Option<u64>,
    space: Option<(u64, u64)>,
}

/// An offer that kept to the rules, on its way to a place.
struct Offer {
    h: Handle,
    local_id: u64,
    peer: String,
    id: String,
    name: String,
    size: u64,
    sha256: Vec<u8>,
    resumable: bool,
    machine: Option<Value>,
}

/// `files.cancel` with the encrypted reason, `insufficient_space` or `busy`, so the sender can say why.
fn refuse_with(h: &Handle, id: &str, code: &str) {
    h.send_encrypted("files.cancel", json!({"version": 1, "transferId": id, "code": code}).to_string().into_bytes(), Some(id.into()));
}

impl Inbox {
    /// The inbox, with the records of partials kept from an earlier run, less those that can no longer be resumed
    /// (expired, nothing verified, gone or shorter than recorded), whose files are deleted.
    pub fn new(config: InboxConfig, report: mpsc::UnboundedSender<Report>) -> Inbox {
        let mut store = config.records.as_ref().and_then(|p| fs::read(p).ok()).map(|b| resume::Store::decode(&b)).unwrap_or_default();
        // symlink_metadata: a link where a partial was is not the partial.
        let gone = store.sweep(now_ms(), |p| fs::symlink_metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len()));
        let records = Arc::new(Records { path: config.records.clone(), written: Mutex::new(0) });
        let mut state = InboxState { incoming: HashMap::new(), pending: HashMap::new(), keeping: Vec::new(), tickets: 0, ended: VecDeque::new(), store, records, version: 0, aside: Aside::default() };
        if !gone.is_empty() {
            state.partials_changed(gone);
        }
        Inbox { config: Arc::new(config), state: Arc::new(Mutex::new(state)), kept: Arc::default(), batches: Arc::default(), report }
    }

    /// Files whose offer names a batch go where `batches` says. Set once, when the daemon starts.
    pub fn set_batches(&self, batches: Weak<dyn Batches>) {
        let _ = self.batches.set(batches);
    }

    fn batches(&self) -> Option<Arc<dyn Batches>> {
        self.batches.get()?.upgrade()
    }

    /// A batch ended before its files did: those still coming in go, partials included.
    pub fn drop_batch(&self, peer: &str, batch: &str) {
        let mut st = self.lock();
        let ids: Vec<String> = st.incoming.iter().filter(|(_, i)| i.peer.eq_ignore_ascii_case(peer) && i.place.as_ref().is_some_and(|p| p.batch() == batch)).map(|(id, _)| id.clone()).collect();
        for id in ids {
            let i = st.incoming.remove(&id).unwrap();
            self.drop_incoming(&mut st, &id, i, "cancelled");
        }
        for p in st.pending.values_mut().filter(|p| p.peer.eq_ignore_ascii_case(peer) && p.batch.as_deref() == Some(batch)) {
            p.dropped = Some("cancelled");
        }
    }

    /// Lets go of partials kept too long, also when no transfer comes to do it.
    pub fn tidy(&self) {
        let mut st = self.lock();
        let gone = st.store.expire(now_ms());
        if !gone.is_empty() {
            st.partials_changed(gone);
        }
    }

    fn room(&self, dir: &Path, machine: bool) -> Room {
        let floor = |total: u64| if machine { machine_floor(total) } else { self.config.min_free.floor(total) };
        Room { volume: fs::metadata(dir).map(|m| m.dev()).ok(), space: (self.config.space)(dir).map(|(free, total)| (free, floor(total))) }
    }

    fn lock(&self) -> MutexGuard<'_, InboxState> {
        self.state.lock().unwrap()
    }

    fn tell(&self, r: Report) {
        let _ = self.report.send(r);
    }

    fn failed(&self, id: &str, i: &Incoming, reason: &str) {
        if let Some(place) = &i.place {
            return place.failed(reason);
        }
        self.tell(Report::Failed { transfer_id: id.into(), device: i.peer.clone(), name: i.name.clone(), reason: reason.into() });
    }

    /// Ends an incoming file and deletes its partial (a cancel always does).
    fn drop_incoming(&self, st: &mut InboxState, id: &str, i: Incoming, reason: &str) {
        if i.resumable {
            st.release(&i.part, false);
        }
        st.ended(id);
        self.discard(st, id, i, reason);
    }

    /// Removes the partial and says why. In a batch its folder may be on a disk that does not answer.
    fn discard(&self, st: &InboxState, id: &str, i: Incoming, reason: &str) {
        if i.place.is_none() {
            i.remove_part();
            return self.failed(id, &i, reason);
        }
        let (inbox, id, reason) = (self.clone(), id.to_string(), reason.to_string());
        st.aside.run(move || {
            i.remove_part();
            inbox.failed(&id, &i, &reason);
        });
    }

    /// An interrupted resumable file: its verified bytes are synced and recorded, and the partial stays for the next
    /// attempt. Nothing verified, or a write that fails, and it goes as any other. An offer from the same device waits
    /// for this, so it finds what was kept.
    fn keep_incoming(&self, st: &mut InboxState, id: &str, i: Incoming, reason: &str) {
        // Checking or proposed: the partial is as its record says, not touched yet or cut back to the offset proposed.
        if i.phase != Phase::Receiving {
            st.release(&i.part, true);
            st.ended(id);
            return self.failed(id, &i, reason);
        }
        let verified = i.hasher.checkpoint(i.size);
        let Some(record) = (verified.0 > 0).then(|| i.record(verified)).flatten() else { return self.drop_incoming(st, id, i, reason) };
        st.ended(id);
        st.tickets += 1;
        let ticket = st.tickets;
        st.keeping.push(Keeping { ticket, peer: i.peer.clone(), dropped: false });
        let (inbox, id, reason) = (self.clone(), id.to_string(), reason.to_string());
        st.aside.run(move || {
            let synced = i.file.sync_data().is_ok();
            let mut st = inbox.lock();
            let dropped = st.keeping.iter().position(|k| k.ticket == ticket).is_none_or(|n| st.keeping.swap_remove(n).dropped);
            if synced && !dropped {
                st.save_record(record);
                st.release(&i.part, true);
                inbox.failed(&id, &i, &reason);
            } else {
                inbox.drop_incoming(&mut st, &id, i, &reason);
            }
            drop(st);
            inbox.kept.notify_all();
        });
    }

    /// `files.offer` from `peer` on session `local_id`. Accepted into a new partial, resumed from a kept one (after it
    /// is read again), rejected while the inbox is off, or cancelled when it breaks a rule.
    pub fn offer(&self, h: &Handle, local_id: u64, peer: &str, keys: PeerKeys, m: &Message, plain: Option<&[u8]>) {
        let Some(outer) = m.transfer_id.clone() else { return };
        let mut st = self.lock();
        let offer = plain.and_then(|p| serde_json::from_slice::<Value>(p).ok());
        let o = offer.as_ref().and_then(Value::as_object);
        let field = |k: &str| o.and_then(|o| o.get(k));
        // A file of a batch between machines: the batch's own checks stand in for the inbox's switch.
        let machine = field("machine").filter(|m| !m.is_null());
        if machine.is_none() && !self.config.receive {
            h.send_outer("files.rejected", &outer, None);
            return;
        }
        let cancel = || {
            h.send_outer("files.cancel", &outer, None);
        };
        let transfer_id = field("transferId").and_then(Value::as_str).unwrap_or("");
        let name = field("name").and_then(Value::as_str).unwrap_or("");
        let size = field("size").and_then(Value::as_u64);
        let sha256 = field("sha256").and_then(Value::as_str).and_then(crypto::unb64).filter(|h| h.len() == 32);
        // Clipboard files and folders are drafts this command does not advertise.
        let other_purpose = field("purpose").is_some_and(|p| !p.is_null()) || field("folderTransferId").is_some_and(|p| !p.is_null());
        let (Some(size), Some(sha256)) = (size, sha256) else { return cancel() };
        // Over 10 GiB only from a device that shows files_large_draft1 (this command always does).
        if other_purpose || transfer_id != outer || !crypto::is_uuid(transfer_id) || name.is_empty() || size > transfer::max_file(keys.large) {
            return cancel();
        }
        if st.incoming.contains_key(transfer_id) || st.pending.contains_key(transfer_id) || st.ended.iter().any(|e| e == transfer_id) {
            return cancel();
        }
        // A batch counts its own files at once (machine/receive.rs), apart from the inbox's.
        let coming = st.incoming.values().filter(|i| i.peer == peer && i.place.is_none()).count() + st.pending.values().filter(|p| p.peer == peer && p.batch.is_none()).count();
        if machine.is_none() && coming >= MAX_INCOMING {
            return refuse_with(h, &outer, "busy");
        }
        // files_resume_draft1: the sender marked it, both show the key, and it is more than one block.
        let resumable = field("resumable") == Some(&Value::Bool(true)) && size > resume::BLOCK && self.config.resume && keys.resume;
        let o = Offer { h: h.clone(), local_id, peer: peer.into(), id: outer, name: name.into(), size, sha256, resumable, machine: machine.cloned() };
        // The place in a batch takes this machine's settings and its folders to find. And what the last session left has
        // to be on the disk before it can be found.
        let waits = resumable && st.keeping.iter().any(|k| k.peer.eq_ignore_ascii_case(peer));
        if o.machine.is_some() || waits {
            let batch = o.machine.as_ref().map(|m| m["batch"].as_str().unwrap_or("").to_string());
            st.pending.insert(o.id.clone(), Pending { local_id, peer: o.peer.clone(), batch, dropped: None });
            let inbox = self.clone();
            st.aside.run(move || inbox.take(o));
        } else {
            drop(st);
            self.take(o);
        }
    }

    /// Finds the offer's place, its room and its partial. The lock is held between the steps on the disk, not during them.
    fn take(&self, o: Offer) {
        let place = match &o.machine {
            Some(m) => match self.batches().ok_or("unknown_batch").and_then(|b| b.place(&o.peer, m, o.size)) {
                Ok(place) => Some(place),
                Err(code) => {
                    self.lock().pending.remove(&o.id);
                    return refuse_with(&o.h, &o.id, code);
                }
            },
            None => None,
        };
        let (name, dir) = match &place {
            Some(p) => (p.label(), p.folder()),
            None => (transfer::safe_name(&o.name), self.config.dir.clone()),
        };
        let refuse = |place: Option<Box<dyn Place>>, reason: &str| {
            self.lock().pending.remove(&o.id);
            match place {
                Some(p) => {
                    p.failed(reason);
                    refuse_with(&o.h, &o.id, reason);
                }
                None => {
                    self.tell(Report::Failed { transfer_id: o.id.clone(), device: o.peer.clone(), name: name.clone(), reason: reason.into() });
                    o.h.send_outer("files.cancel", &o.id, None);
                }
            }
        };
        let no_room = |place: Option<Box<dyn Place>>, (needed, free, floor): (u64, u64, u64)| {
            self.lock().pending.remove(&o.id);
            match place {
                Some(p) => p.failed("insufficient_space"),
                None => self.tell(Report::NoSpace { transfer_id: o.id.clone(), device: o.peer.clone(), name: name.clone(), size: o.size, needed, free, floor, during: false }),
            }
            refuse_with(&o.h, &o.id, "insufficient_space");
        };
        if place.is_none() && ensure_dir(&dir).is_err() {
            return refuse(place, "storage");
        }
        let room = self.room(&dir, place.is_some());
        let new = |part: PathBuf, file: File, phase: Phase, verified: u64, place: Option<Box<dyn Place>>| Incoming {
            local_id: o.local_id,
            peer: o.peer.to_ascii_lowercase(),
            handle: o.h.clone(),
            name: name.clone(),
            size: o.size,
            sha256: o.sha256.clone(),
            received: 0,
            next_sequence: 0,
            dir: dir.clone(),
            part,
            volume: file.metadata().map(|m| m.dev()).unwrap_or_default(),
            file,
            hasher: Running::new(false),
            resumable: o.resumable,
            phase,
            checkpoint: verified,
            resumed_from: 0,
            reported: Instant::now(),
            unchecked: 0,
            place,
        };
        if o.resumable {
            // Only this device's partial of this very content, in the folder files land in now; never a path or ID from
            // the sender. Its bytes are read again, through the handle that will write it, before anything is offered.
            let (found, short) = {
                let mut st = self.lock();
                while st.pending.contains_key(&o.id) && st.keeping.iter().any(|k| k.peer.eq_ignore_ascii_case(&o.peer)) {
                    st = self.kept.wait(st).unwrap();
                }
                let (found, gone) = st.store.claim(&o.peer, o.size, &crypto::b64(&o.sha256), &name, &dir, now_ms());
                if !gone.is_empty() {
                    st.partials_changed(gone);
                }
                // Only what is left of it has to fit; refused, the partial stays for a later attempt.
                let short = found.as_ref().and_then(|r| st.short_of_room(&room, o.size.saturating_sub(r.length)));
                if let Some(r) = found.as_ref().filter(|_| short.is_some()) {
                    st.release(&r.part_path(), true);
                }
                (found, short)
            };
            if let Some(short) = short {
                return no_room(place, short);
            }
            if let Some(r) = found {
                let part = r.part_path();
                let prefix: Option<[u8; 32]> = crypto::unb64(&r.prefix).and_then(|b| b.try_into().ok());
                // Not through a link, and only a plain file of this user with one name (security review 1.0, F1).
                let opened = match &place {
                    Some(p) => p.reopen(&r.part),
                    None => transfer::open_partial(&part),
                }
                .and_then(|file| Ok((file.try_clone()?, file)));
                match (opened, prefix) {
                    (Ok((reader, file)), Some(prefix)) => {
                        let ordinary = place.is_none();
                        let i = new(part, file, Phase::Checking { length: r.length, prefix }, r.length, place);
                        let Some(st) = self.insert(&o, i) else { return };
                        drop(st);
                        if ordinary {
                            self.tell(Report::Incoming { transfer_id: o.id.clone(), device: o.peer.clone(), name: name.clone(), size: o.size });
                        }
                        self.check_partial(o.h.clone(), o.id.clone(), reader, r.length);
                        return;
                    }
                    _ => {
                        let _ = fs::remove_file(&part);
                        self.lock().release(&part, false);
                    }
                }
            }
        }
        // Room for this file and the ones already arriving, and the floor kept free on a server's volume
        // (`inbox.min_free`; never less than the apps' 64 MiB margin, 0.10 M6). Refused as the apps refuse a file they
        // cannot take: `files.cancel`.
        let short = self.lock().short_of_room(&room, o.size);
        if let Some(short) = short {
            return no_room(place, short);
        }
        let part = transfer::part_path(&dir, &o.id);
        let created = match (&place, part.file_name().and_then(|n| n.to_str())) {
            (Some(p), Some(name)) => p.create(name),
            _ => create_partial(&part),
        };
        let Ok(file) = created else { return refuse(place, "storage") };
        let ordinary = place.is_none();
        let i = new(part, file, Phase::Receiving, 0, place);
        // A record from the start, so a crash before the first checkpoint leaves nothing behind: the next start sweeps
        // records with nothing verified, and their files.
        let record = o.resumable.then(|| i.record(i.hasher.checkpoint(o.size))).flatten();
        let Some(mut st) = self.insert(&o, i) else { return };
        if let Some(r) = record {
            st.save_record(r);
        }
        drop(st);
        if ordinary {
            self.tell(Report::Incoming { transfer_id: o.id.clone(), device: o.peer.clone(), name, size: o.size });
        }
        o.h.send_outer("files.accept", &o.id, None);
    }

    /// The file is coming in from here on, unless its sender gave up while its place was looked up.
    fn insert(&self, o: &Offer, i: Incoming) -> Option<MutexGuard<'_, InboxState>> {
        let mut st = self.lock();
        match st.pending.remove(&o.id).and_then(|p| p.dropped) {
            None => {
                st.incoming.insert(o.id.clone(), i);
                Some(st)
            }
            // A kept partial stays for the next attempt, but not after a cancel or `forget`.
            Some(reason) if reason == "interrupted" && i.phase != Phase::Receiving => {
                self.keep_incoming(&mut st, &o.id, i, reason);
                None
            }
            Some(reason) => {
                self.drop_incoming(&mut st, &o.id, i, reason);
                None
            }
        }
    }

    /// Reads a kept partial's verified bytes again off the async threads, through the handle the transfer writes with;
    /// meanwhile `files.resume.wait` every 30 seconds keeps the sender waiting instead of cancelling.
    fn check_partial(&self, h: Handle, id: String, mut part: File, length: u64) {
        let inbox = self.clone();
        tokio::spawn(async move {
            let mut read = tokio::task::spawn_blocking(move || resume::hash_prefix_of(&mut part, length).ok());
            let mut tick = tokio::time::interval_at(Instant::now() + RESUME_WAIT_EVERY, RESUME_WAIT_EVERY);
            let prefix = loop {
                tokio::select! {
                    done = &mut read => break done.ok().flatten(),
                    _ = tick.tick() => {
                        if !h.send_outer("files.resume.wait", &id, None) {
                            return;
                        }
                    }
                }
            };
            inbox.checked(&id, prefix);
        });
    }

    /// A kept partial was read again. Its bytes match its record: propose resuming after them (`files.resume`). They do
    /// not (changed, damaged, unreadable): the file comes from byte zero (`files.accept`).
    fn checked(&self, id: &str, prefix: Option<(ring::digest::Context, [u8; 32])>) {
        let mut st = self.lock();
        let Some(i) = st.incoming.get_mut(id) else { return };
        let Phase::Checking { length, prefix: recorded } = i.phase else { return };
        let good = prefix.filter(|(_, d)| crypto::ct_eq(d, &recorded));
        match good {
            Some((ctx, digest)) if i.file.set_len(length).is_ok() && i.file.seek(SeekFrom::End(0)).is_ok() => {
                i.hasher = Running::resumed(ctx, length, digest);
                i.received = length;
                i.checkpoint = length;
                i.resumed_from = length;
                i.phase = Phase::Proposed(length);
                i.handle.send_encrypted("files.resume", resume::resume_payload(id, length, &digest), Some(id.to_string()));
            }
            _ => {
                let h = i.handle.clone();
                if self.restart(&mut st, id) {
                    h.send_outer("files.accept", id, None);
                } else {
                    h.send_outer("files.cancel", id, None);
                }
            }
        }
    }

    /// The partial of an incoming file starts again from byte zero, its record saying nothing is verified. False when
    /// it could not be cut back (it has gone, failed with `storage`).
    fn restart(&self, st: &mut InboxState, id: &str) -> bool {
        let Some(i) = st.incoming.get_mut(id) else { return false };
        if i.file.set_len(0).is_ok() && i.file.seek(SeekFrom::Start(0)).is_ok() {
            i.hasher = Running::new(false);
            i.received = 0;
            i.checkpoint = 0;
            i.resumed_from = 0;
            i.phase = Phase::Receiving;
            let record = i.record(i.hasher.checkpoint(i.size));
            if let Some(r) = record {
                st.save_record(r);
            }
            return true;
        }
        let i = st.incoming.remove(id).unwrap();
        self.drop_incoming(st, id, i, "storage");
        false
    }

    /// The incoming file `id`, only on the session and from the device it came with.
    fn take_if_ours(st: &mut InboxState, local_id: u64, peer: &str, id: &str) -> Option<Incoming> {
        st.incoming.get(id).filter(|i| i.local_id == local_id && i.peer.eq_ignore_ascii_case(peer))?;
        st.incoming.remove(id)
    }

    /// `files.resume.ack` for a file this end proposed to resume: chunks follow from the offset proposed, or from byte
    /// zero. Anything else cancels the file.
    pub fn resume_ack(&self, local_id: u64, peer: &str, id: &str, plain: Option<&[u8]>) {
        let mut st = self.lock();
        let Some(i) = st.incoming.get_mut(id).filter(|i| i.local_id == local_id && i.peer.eq_ignore_ascii_case(peer)) else { return };
        let answer = match (i.phase, plain) {
            (Phase::Proposed(proposed), Some(plain)) => resume::parse_ack(plain, id, proposed).map(|n| (n, proposed)),
            _ => None,
        };
        let h = i.handle.clone();
        match answer {
            Some((n, proposed)) if n == proposed => i.phase = Phase::Receiving,
            Some(_) => {
                if !self.restart(&mut st, id) {
                    h.send_outer("files.cancel", id, None);
                }
            }
            None => {
                let i = st.incoming.remove(id).unwrap();
                self.drop_incoming(&mut st, id, i, "invalid");
                h.send_outer("files.cancel", id, None);
            }
        }
    }

    /// One chunk of an incoming file, JSON (`max` 48 KiB) or a binary frame (`max` 1 MiB): in order, within the offered
    /// size, written and hashed, then acknowledged. Anything else cancels the file; a chunk for a file that is not
    /// coming in (ended here, or never offered) is dropped.
    pub fn chunk(&self, local_id: u64, peer: &str, id: &str, sequence: Option<u64>, data: &[u8], max: usize) {
        let mut st = self.lock();
        let Some(i) = st.incoming.get_mut(id).filter(|i| i.local_id == local_id && i.peer.eq_ignore_ascii_case(peer)) else { return };
        let fits = i.phase == Phase::Receiving && sequence == Some(i.next_sequence) && !data.is_empty() && data.len() <= max && i.received + data.len() as u64 <= i.size;
        if !fits || i.file.write_all(data).is_err() {
            let reason = if fits { "storage" } else { "invalid" };
            let i = st.incoming.remove(id).unwrap();
            let h = i.handle.clone();
            self.drop_incoming(&mut st, id, i, reason);
            h.send_outer("files.cancel", id, None);
            return;
        }
        i.hasher.update(data);
        i.received += data.len() as u64;
        i.next_sequence += 1;
        i.unchecked += data.len() as u64;
        // Something else may be filling the volume: every few MiB, the rest of this file and the others arriving must
        // still leave the floor free, or this one stops and its partial goes (resumable or not).
        if i.unchecked >= SPACE_CHECK_EVERY {
            i.unchecked = 0;
            let (dir, machine) = (i.dir.clone(), i.place.is_some());
            let room = self.room(&dir, machine);
            if let Some((needed, free, floor)) = st.short_of_room(&room, 0) {
                let i = st.incoming.remove(id).unwrap();
                let h = i.handle.clone();
                if i.resumable {
                    st.release(&i.part, false);
                }
                st.ended(id);
                if machine {
                    self.discard(&st, id, i, "insufficient_space");
                } else {
                    i.remove_part();
                    self.tell(Report::NoSpace { transfer_id: id.into(), device: i.peer.clone(), name: i.name.clone(), size: i.size, needed, free, floor, during: true });
                }
                drop(st);
                refuse_with(&h, id, "insufficient_space");
                return;
            }
        }
        let Some(i) = st.incoming.get_mut(id) else { return };
        let h = i.handle.clone();
        let (received, sequence) = (i.received, i.next_sequence - 1);
        if let Some(place) = &i.place {
            place.progress(received);
        }
        let report = i.place.is_none() && i.reported.elapsed() >= PROGRESS_EVERY;
        if report {
            i.reported = Instant::now();
        }
        // A resumable file's record follows it every 64 MiB, once its bytes are on stable storage, so a crash loses at
        // most that much. Bytes that come meanwhile are not in the record, so they do not have to wait for it.
        if i.resumable && i.received - i.checkpoint >= resume::CHECKPOINT_EVERY {
            i.checkpoint = i.received;
            if let (Some(r), Ok(file)) = (i.record(i.hasher.checkpoint(i.size)), i.file.try_clone()) {
                let (inbox, id) = (self.clone(), id.to_string());
                st.aside.run(move || {
                    let synced = file.sync_data().is_ok();
                    let mut st = inbox.lock();
                    // Not once it ended, and never over the record of a later checkpoint.
                    let part = r.part_path();
                    let newer = st.store.records().iter().any(|o| o.part_path() == part && o.length >= r.length);
                    if synced && !newer && st.incoming.get(&id).is_some_and(|i| i.part == part) {
                        st.save_record(r);
                    }
                });
            }
        }
        drop(st);
        if report {
            self.tell(Report::Progress { transfer_id: id.into(), bytes: received });
        }
        // Every chunk is acknowledged: a fast sender paces itself by the acknowledgements' round trip.
        h.send_outer("files.chunk.ack", id, Some(sequence as i64));
    }

    /// `files.complete`: saved under the first free name in the inbox once every byte is here and the whole file's
    /// SHA-256 is the offer's, then confirmed with `files.complete.ack`.
    pub fn complete(&self, local_id: u64, peer: &str, plain: Option<&[u8]>) {
        let Some(Value::Object(o)) = plain.and_then(|p| serde_json::from_slice::<Value>(p).ok()) else { return };
        // Android repeats the transfer ID only inside.
        let Some(id) = o.get("transferId").and_then(Value::as_str).map(str::to_string) else { return };
        let hash = o.get("sha256").and_then(Value::as_str).and_then(crypto::unb64);
        let mut st = self.lock();
        let Some(i) = Self::take_if_ours(&mut st, local_id, peer, &id) else { return };
        st.ended(&id);
        let inbox = self.clone();
        st.aside.run(move || inbox.finish(id, i, hash));
    }

    /// Checks and saves a file that is all here. Its partial stays claimed until the end, so nothing else touches it.
    fn finish(&self, id: String, mut i: Incoming, hash: Option<Vec<u8>>) {
        let h = i.handle.clone();
        let digest = std::mem::replace(&mut i.hasher, Running::new(false)).finish();
        let verified = i.phase == Phase::Receiving && i.received == i.size && crypto::ct_eq(&digest, &i.sha256) && hash.as_deref().is_some_and(|x| crypto::ct_eq(x, &i.sha256));
        // Saved or failed, this partial is never resumed again.
        let release = |part: &Path| {
            if i.resumable {
                self.lock().release(part, false);
            }
        };
        if let Some(place) = &i.place {
            let part = i.part.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let saved = match verified {
                true => i.file.try_clone().map_err(|_| "storage").and_then(|file| place.save(file, part)),
                false => Err("verification_failed"),
            };
            if let Err(why) = saved {
                if place.holds(part, &i.file) {
                    place.remove(part);
                }
                place.failed(why);
                refuse_with(&h, &id, why);
            } else {
                h.send_outer("files.complete.ack", &id, None);
            }
            return release(&i.part);
        }
        let flushed = verified && i.file.sync_all().is_ok();
        if !flushed {
            i.remove_part();
            release(&i.part);
            self.failed(&id, &i, if verified { "storage" } else { "verification_failed" });
            h.send_outer("files.cancel", &id, None);
            return;
        }
        match publish(&i.file, &i.part, &i.dir, &i.name) {
            Ok(path) => {
                release(&i.part);
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| i.name.clone());
                self.tell(Report::Saved { transfer_id: id.clone(), device: i.peer.clone(), name, path, size: i.size, resumed_from: i.resumed_from });
                h.send_outer("files.complete.ack", &id, None);
            }
            Err(_) => {
                // The partial goes only while its name is still the file written; a link or another file that took
                // its place stays as it is.
                let ours = i.file.metadata().ok();
                if fs::symlink_metadata(&i.part).is_ok_and(|m| m.is_file() && ours.as_ref().is_some_and(|o| o.dev() == m.dev() && o.ino() == m.ino())) {
                    let _ = fs::remove_file(&i.part);
                }
                release(&i.part);
                self.failed(&id, &i, "storage");
                h.send_outer("files.cancel", &id, None);
            }
        }
    }

    /// `files.cancel` from the sender: the partial goes. True when the file was coming in here.
    pub fn cancel(&self, local_id: u64, peer: &str, id: &str) -> bool {
        let mut st = self.lock();
        if let Some(p) = st.pending.get_mut(id).filter(|p| p.local_id == local_id && p.peer.eq_ignore_ascii_case(peer)) {
            p.dropped = Some("cancelled_remote");
            return true;
        }
        let Some(i) = Self::take_if_ours(&mut st, local_id, peer, id) else { return false };
        let h = i.handle.clone();
        self.drop_incoming(&mut st, id, i, "cancelled_remote");
        h.send_outer("files.cancel.ack", id, None);
        true
    }

    /// A session ended: its resumable files keep their verified bytes for the next attempt, the rest go. A device that
    /// was forgotten takes its partials with it.
    pub fn closed(&self, local_id: u64, reason: &str) {
        let mut st = self.lock();
        let ids: Vec<String> = st.incoming.iter().filter(|(_, i)| i.local_id == local_id).map(|(id, _)| id.clone()).collect();
        for id in ids {
            let i = st.incoming.remove(&id).unwrap();
            if i.resumable && reason != "forgotten" {
                self.keep_incoming(&mut st, &id, i, "interrupted");
            } else {
                self.drop_incoming(&mut st, &id, i, "interrupted");
            }
        }
        for p in st.pending.values_mut().filter(|p| p.local_id == local_id) {
            p.dropped = Some(if reason == "forgotten" { "forgotten" } else { "interrupted" });
        }
        drop(st);
        if let Some(b) = self.batches() {
            b.closed(local_id);
        }
    }

    /// The device was unpaired: its kept partials go.
    pub fn forget(&self, peer: &str) {
        let mut st = self.lock();
        for k in st.keeping.iter_mut().filter(|k| k.peer.eq_ignore_ascii_case(peer)) {
            k.dropped = true;
        }
        for p in st.pending.values_mut().filter(|p| p.peer.eq_ignore_ascii_case(peer)) {
            p.dropped = Some("forgotten");
        }
        let gone = st.store.forget(peer);
        st.partials_changed(gone);
        drop(st);
        if let Some(b) = self.batches() {
            b.forgotten(peer);
        }
    }

    /// Waits for the work on the disk.
    #[cfg(test)]
    pub fn quiet(&self) {
        let aside = self.lock().aside.clone();
        aside.quiet();
    }

    #[cfg(test)]
    fn kept(&self) -> Vec<resume::Record> {
        self.quiet();
        self.lock().store.records().to_vec()
    }
}

/// A `files.*` frame from `peer`: the inbox takes the kinds of a file coming in, and a cancel for one. False for the
/// rest (answers to this install's own sends), which the daemon gives to their waiters.
pub fn route(inbox: &Inbox, h: &Handle, local_id: u64, peer: &str, keys: impl FnOnce() -> PeerKeys, m: &Message, plaintext: Option<&[u8]>) -> bool {
    match m.kind.as_str() {
        "files.offer" => inbox.offer(h, local_id, peer, keys(), m, plaintext),
        "files.chunk" => {
            if let Some(id) = &m.transfer_id {
                inbox.chunk(local_id, peer, id, m.sequence.and_then(|s| u64::try_from(s).ok()), plaintext.unwrap_or_default(), transfer::MAX_CHUNK_IN);
            }
        }
        "files.complete" => inbox.complete(local_id, peer, plaintext),
        "files.resume.ack" => {
            if let Some(id) = &m.transfer_id {
                inbox.resume_ack(local_id, peer, id, plaintext);
            }
        }
        "files.cancel" if m.transfer_id.as_ref().is_some_and(|id| inbox.cancel(local_id, peer, id)) => {}
        _ => return inbox.batches().is_some_and(|b| b.reply(peer, m, plaintext)),
    }
    true
}

// endregion

#[cfg(test)]
mod tests;
