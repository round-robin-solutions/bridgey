//! The background agent (`bridgey daemon`): one process per profile that owns the Connect anywhere node,
//! the sessions with paired devices, pending asks, code queries and transfers. Every other command talks to
//! it over `run/daemon.sock` (0600 in a 0700 folder, the caller's user checked), so commands running at the
//! same time share one session (Bridgey closes duplicate sessions from one device).
//!
//! It runs as the user service (`bridgey service install`, never exits), or is started by the first command
//! that needs it and exits after `daemon.idle_exit` (10 minutes) without use, like ssh's ControlMaster.

use crate::config::Config;
use crate::crypto::{self, SigningKey};
use crate::errors::CliError;
use crate::invite::Invite;
use crate::ipc::{self, Conn};
use crate::paths::{write_private, Paths};
use crate::session::{self, AuthPeer, Event, Handle, Local, Mode};
use crate::store::{Keys, Machine, Peer, Rights, Trust};
use crate::tailnet::{TailnetNode, Tailscale};
use crate::time::now_ms;
use crate::wire::Message;
use bridgey_connect::addrs::Route;
use bridgey_connect::node::{Learned, Node, PeerConfig, StartConfig};
use bridgey_connect_proto::derive;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, Notify};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Draft keys this command reads (the apps keep the same list in the same order, new keys last).
pub const OWN_FEATURES: &[(&str, bool)] = &[
    ("clipboard", true),
    ("files", true),
    ("notifications", false),
    ("battery", true),
    ("find_device", true),
    ("ping", true),
    ("links", false),
    ("media", false),
    ("calls", false),
    ("connect_draft1", true),
    ("agent_draft1", true),
    ("notify_draft1", true),
    ("ask_draft1", true),
    ("clipboard_request_draft1", true),
    ("agent_codes_draft1", true),
    // Detect codes: true only while this build has the model runner and a model is installed (detect.rs).
    ("codes_detect_draft1", false),
    ("agent_notifications_draft1", true),
    // Capabilities, as in the apps: binary file frames (core in protocol v1) and resuming files. `transfers.fast` and
    // `transfers.resume` in config.toml can turn them off for a test.
    ("files_fast_draft1", true),
    ("files_resume_draft1", true),
    // Single files up to 256 GiB with a device that shows it (docs/protocol.md "Large files"), sending and receiving.
    ("files_large_draft1", true),
    // Files between the person's own machines (docs/cli-machines.md): true only after `bridgey setup` here.
    ("machine_files_draft1", false),
];

/// Grant name (as `bridgey grants` shows it) to the phone's feature key and the words the phone uses.
pub const GRANTS: &[(&str, &str, &str, &str)] = &[
    ("files", "files", "Send you files", "To Download/Bridgey/<this device>"),
    ("clipboard", "clipboard", "Set your clipboard", "Text it copies lands on your phone"),
    ("clipboard_request", "clipboard_request_draft1", "Ask for your clipboard", "You tap Send each time"),
    ("notify", "notify_draft1", "Send you notifications", "In Agent messages"),
    ("ask", "ask_draft1", "Ask you questions", "In Agent questions, with answer buttons"),
    ("ring", "find_device", "Ring your phone", "Stops by itself after 60 seconds"),
    ("battery", "battery", "See battery", "Level and charging"),
    ("codes", "agent_codes_draft1", "Read codes", "One-time codes your Mac finds in messages and mail"),
    ("codes_detect", "codes_detect_draft1", "Detect codes", "Reads your code messages when no other device is reading"),
    ("notifications", "agent_notifications_draft1", "Read your notifications", "Current notifications allowed by the phone; read only"),
];

pub fn grant_wire(name: &str) -> Option<&'static str> {
    GRANTS.iter().find(|g| g.0 == name).map(|g| g.1)
}

pub fn grant_title(name: &str) -> &'static str {
    GRANTS.iter().find(|g| g.0 == name).map(|g| g.2).unwrap_or("that")
}

pub fn relay_name(id: &str) -> String {
    match id {
        "bom" => "Mumbai".into(),
        "sin" => "Singapore".into(),
        "sxb" => "Europe".into(),
        "cf" => "Cloudflare".into(),
        other => other.to_string(),
    }
}

#[derive(Clone)]
pub struct Reply {
    pub kind: String,
    pub message: Message,
    pub payload: Option<Value>,
    /// The decrypted bytes `payload` was read from (`files.resume` checks them as they came).
    pub plaintext: Option<Vec<u8>>,
}

struct Live {
    handle: Handle,
    tunnel: String,
    since: u64,
    /// Set on the connection a pairing between machines ran on: whether this end dialled it.
    dialled: Option<bool>,
}

struct PendingInvite {
    invite: Invite,
    /// This end joins someone else's invite (`bridgey pair --join LINK`).
    joining: bool,
    to_client: mpsc::UnboundedSender<InviteEvent>,
    session: Option<u64>,
}

pub enum InviteEvent {
    Code { code: String, peer_name: String, confirm: oneshot::Sender<bool>, machine: Option<session::Vouch> },
    Paired { peer: AuthPeer },
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Ask {
    pub device: String,
    pub expires_at: u64,
    pub state: String,
    pub answer: Option<Value>,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferInfo {
    pub transfer_id: String,
    pub device: String,
    pub name: String,
    pub bytes: u64,
    pub total: u64,
    pub state: String,
    pub started_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<u64>,
    /// A file a paired device sent here (the inbox), not one this install sent.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub incoming: bool,
    /// Where a received file was saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Bytes the receiver already had from an earlier attempt (files_resume_draft1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resumed_from: Option<u64>,
}

#[derive(Default)]
struct St {
    trust: Trust,
    sessions: HashMap<String, Live>,
    invites: HashMap<String, PendingInvite>,
    invite_sessions: HashMap<u64, String>,
    features: HashMap<String, Map<String, Value>>,
    battery: HashMap<String, (u8, bool, u64)>,
    waiters: HashMap<String, mpsc::UnboundedSender<Reply>>,
    asks: HashMap<String, Ask>,
    transfers: Vec<TransferInfo>,
    presence: String,
    online: Vec<String>,
    core_state: Option<Value>,
    rings: HashMap<String, String>,
    contributions: HashMap<String, [u8; 32]>,
    last_failure: HashMap<String, String>,
    /// What the last features.update said about Detect codes.
    detect_advertised: bool,
    /// Peers that sent agent.hello in their session: agents, never phones, so never a source of code candidates.
    agent_peers: std::collections::HashSet<String>,
    /// Pairings over the tailnet in progress: the session's local ID to the `bridgey pair` waiting for it.
    direct: HashMap<u64, mpsc::UnboundedSender<InviteEvent>>,
    /// Pairings between machines that Tailscale vouches for, by the session's local ID (machines.rs).
    machine_pairings: HashMap<u64, MachinePairing>,
    /// The last forget did not reach trust.json; housekeeping tries again.
    unsaved: bool,
}

/// A pairing the daemon confirms by itself. Nothing is saved, and no frame but the feature map is read, until the other
/// end shows that it moves files between machines.
struct MachinePairing {
    node: TailnetNode,
    /// What the person here asked for; None when the other machine dialled.
    rights: Option<Rights>,
    events: mpsc::UnboundedSender<InviteEvent>,
    /// The session ID and the other end's device ID of a dial from here, once the code is there: what a call back is
    /// answered from.
    dialling: Option<(String, String)>,
    /// This end's feature map went out: only after the rules let the other machine in.
    told: bool,
    /// Set once the session authenticated.
    ready: Option<(AuthPeer, Handle, String)>,
}

/// How long an authenticated machine has to show its feature map.
const MACHINE_FEATURES: Duration = Duration::from_secs(10);
/// Two machines that dial each other within this many milliseconds end up with two connections for one pairing.
const CROSSED_MS: u64 = 15_000;
/// How long the spare one of the two stays open, so the other end can finish reading it.
const SPARE: Duration = Duration::from_secs(5);
/// How long a pairing's own connection stays before the end with the higher device ID looks for a better one too. The
/// other end starts after [SPARE], so the two do not cross.
const PAIRING_KEPT: Duration = Duration::from_secs(120);

/// Code candidates read at once; more are answered `failed` with `busy`.
const DETECT_IN_FLIGHT: usize = 4;

pub struct Daemon {
    pub paths: Paths,
    pub config: Config,
    pub local: Arc<Local>,
    node_key: Arc<SigningKey>,
    pub node: Arc<Node>,
    st: Mutex<St>,
    pub changed: Notify,
    events: mpsc::UnboundedSender<Event>,
    next_local: AtomicU64,
    pub started: u64,
    pub service: bool,
    idle_exit: Option<Duration>,
    last_used: Mutex<Instant>,
    pub clients: AtomicUsize,
    pub stop: Notify,
    detector: std::sync::OnceLock<Arc<crate::detect::Detector>>,
    detect_slots: crate::detect::DetectSlots,
    /// Files paired devices send here.
    pub inbox: crate::files::Inbox,
    /// Files between the person's own machines (machine/mod.rs).
    pub engine: Arc<crate::machine::Engine>,
    pub switches: crate::files::Switches,
    /// Who is calling, when it comes to machines.
    pub tailscale: Tailscale,
    pub listener: crate::machines::Listener,
}

pub struct WaitGuard<'a> {
    daemon: &'a Daemon,
    keys: Vec<String>,
}

impl Drop for WaitGuard<'_> {
    fn drop(&mut self) {
        let mut st = self.daemon.st.lock().unwrap();
        for k in &self.keys {
            st.waiters.remove(k);
        }
    }
}

/// The first 8 characters of an ID, for log lines.
pub fn short(id: &str) -> String {
    crate::session::printable(id, 8)
}

pub(crate) fn log(msg: &str) {
    eprintln!("{} {msg}", crate::time::rfc3339(now_ms()));
}

impl Daemon {
    pub async fn run(paths: Paths, service: bool) -> Result<(), String> {
        let (daemon, lock) = Self::start(paths, service, Tailscale::default()).await?;
        daemon.start_machines();
        let socket = daemon.paths.socket();
        let _ = std::fs::remove_file(&socket);
        let listener = ipc::listen(&socket).map_err(|e| format!("{}: {e}", socket.display()))?;
        let shutdown = async {
            #[cfg(unix)]
            {
                let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
                let mut int = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).expect("signal");
                tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
            }
        };
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                _ = &mut shutdown => break,
                _ = daemon.stop.notified() => { log("asked to stop"); break }
                _ = daemon.idle_wait() => { log("idle, exiting"); break }
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { continue };
                    if !ipc::same_user(&stream) {
                        continue;
                    }
                    let peer = ipc::peer(&stream);
                    let d = daemon.clone();
                    tokio::spawn(async move { d.serve(Conn::new(stream), peer).await });
                }
            }
        }
        let _ = std::fs::remove_file(&socket);
        if let Some(detector) = daemon.detector.get() {
            detector.shutdown();
        }
        daemon.save_core_state();
        daemon.node.shutdown().await;
        drop(lock);
        log("stopped");
        Ok(())
    }

    /// The daemon and its tasks, without the agent socket. The file is the profile's lock: keep it as long as the daemon.
    pub(crate) async fn start(paths: Paths, service: bool, tailscale: Tailscale) -> Result<(Arc<Daemon>, std::fs::File), String> {
        paths.ensure().map_err(|e| e.to_string())?;
        let lock = acquire_lock(&paths)?;
        let config = Config::load(&paths)?;
        let keys = Keys::load(&paths)?;
        let trust = Trust::load(&paths)?;
        let name = config.str("device_name").unwrap_or_else(crate::config::default_device_name);
        let local = Arc::new(Local { device_id: trust.device_id.clone(), device_name: std::sync::RwLock::new(name), identity_public: keys.identity_public(), identity: Arc::new(keys.identity) });
        let node_key = Arc::new(keys.node);
        let (core_tx, mut core_rx) = mpsc::unbounded_channel::<String>();
        let sink: bridgey_connect::node::EventSink = Arc::new(move |e: String| {
            let _ = core_tx.send(e);
        });
        let control = config.control_url();
        let start = StartConfig {
            port: config.udp_port(),
            control_url: Some(control).filter(|c| !c.is_empty()),
            app: format!("bridgey-rr-cli/{VERSION} {}", std::env::consts::OS),
            node_key: crypto::b64url(&node_key.public_raw()),
            relay_only: std::env::var("BRIDGEY_RELAY_ONLY").is_ok_and(|v| v == "1"),
            state: std::fs::read(paths.state.join("core.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()),
            relay_keepalive_s: 25,
            bbr: config.bbr(),
        };
        let node = Node::start(start, sink).await?;
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<Event>();
        let idle_exit = if service { None } else { Some(config.duration("daemon.idle_exit", Duration::from_secs(600))) };
        // Open questions from an earlier run, so an answer the phone delivers at the next session is kept.
        let asks: HashMap<String, Ask> = std::fs::read(paths.state.join("asks.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|a| {
                let id = a["askId"].as_str()?.to_string();
                let expires_at = a["expiresAt"].as_u64()?;
                (expires_at + 86_400_000 > now_ms()).then(|| (id, Ask { device: a["device"].as_str().unwrap_or("").to_string(), expires_at, state: match a["state"].as_str() {
                    // The answer itself was never written down: ask the phone again (it keeps answers 24 hours).
                    Some("answered") | None => "sent".to_string(),
                    Some(s) => s.to_string(),
                }, answer: None }))
            })
            .collect();
        let switches = config.file_switches();
        let (report_tx, mut report_rx) = mpsc::unbounded_channel::<crate::files::Report>();
        let inbox = crate::files::Inbox::new(
            crate::files::InboxConfig {
                dir: config.inbox_dir(),
                receive: config.switch("inbox.receive"),
                resume: switches.resume,
                records: Some(paths.state.join("file-resume.json")),
                min_free: config.min_free(),
                space: Arc::new(crate::files::volume_space),
            },
            report_tx,
        );
        let daemon = Arc::new(Daemon {
            paths: paths.clone(),
            config,
            local,
            node_key,
            node,
            st: Mutex::new(St { trust, asks, presence: "connecting".into(), ..Default::default() }),
            changed: Notify::new(),
            events: ev_tx,
            next_local: AtomicU64::new(1),
            started: now_ms(),
            service,
            idle_exit,
            last_used: Mutex::new(Instant::now()),
            clients: AtomicUsize::new(0),
            stop: Notify::new(),
            detector: std::sync::OnceLock::new(),
            detect_slots: crate::detect::DetectSlots::new(DETECT_IN_FLIGHT),
            inbox,
            engine: Arc::default(),
            switches,
            tailscale,
            listener: Default::default(),
        });
        let host: Arc<dyn crate::machine::Host> = daemon.clone();
        daemon.engine.attach(&host, &daemon.inbox);
        log(&format!("bridgey {VERSION} daemon started (profile {}, device {}, udp {}, {})", paths.profile, short(&daemon.local.device_id), daemon.node.udp_port(), if service { "service" } else { "on demand" }));
        daemon.sync_peers();
        {
            let d = daemon.clone();
            tokio::spawn(async move {
                while let Some(e) = core_rx.recv().await {
                    d.on_core(&e);
                }
            });
        }
        {
            let d = daemon.clone();
            tokio::spawn(async move {
                while let Some(e) = ev_rx.recv().await {
                    d.on_session(e);
                }
            });
        }
        {
            let d = daemon.clone();
            tokio::spawn(async move { d.housekeeping().await });
        }
        {
            let d = daemon.clone();
            tokio::spawn(async move {
                while let Some(r) = report_rx.recv().await {
                    d.on_inbox(r);
                }
            });
        }
        Ok((daemon, lock))
    }

    async fn idle_wait(&self) {
        let Some(idle) = self.idle_exit else { return std::future::pending().await };
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let busy = self.clients.load(Ordering::Relaxed) > 0 || {
                let st = self.st.lock().unwrap();
                !st.waiters.is_empty() || !st.invites.is_empty() || st.transfers.iter().any(|t| t.state == "sending" || t.state == "receiving")
            };
            if busy {
                *self.last_used.lock().unwrap() = Instant::now();
            } else if self.last_used.lock().unwrap().elapsed() >= idle {
                return;
            }
        }
    }

    fn save_core_state(&self) {
        if let Some(state) = self.st.lock().unwrap().core_state.clone() {
            let _ = write_private(&self.paths.state.join("core.json"), state.to_string().as_bytes());
        }
    }

    /// Ends requests that are over, and writes down a forget that could not be saved.
    pub(crate) fn tidy(&self) {
        let mut st = self.st.lock().unwrap();
        if st.trust.expire(now_ms()) || st.unsaved {
            st.unsaved = st.trust.save(&self.paths).is_err();
        }
    }

    /// Two machines keep the connection they were trusted on, and while it lives the core looks for no other. It is one
    /// TCP connection inside Tailscale, often many times slower than the core's own over the same or a public address, and
    /// it stays slow once its first moments went badly. So with the secret and addresses exchanged, the core dials the
    /// addresses it learned. The session that comes up takes over. Never a relay: Tailscale is better than that.
    pub(crate) fn leave_pairings(&self, now: u64) {
        let due: Vec<String> = {
            let st = self.st.lock().unwrap();
            st.sessions
                .iter()
                .filter(|(id, l)| {
                    let wait = if self.local.device_id < **id { SPARE } else { PAIRING_KEPT };
                    l.tunnel.starts_with("tailnet")
                        && now.saturating_sub(l.since) >= wait.as_millis() as u64
                        && st.trust.peers.get(*id).is_some_and(|p| p.machine.is_some() && p.pair_secret.is_some() && !p.learned.addrs.is_empty())
                        // Files on their way would only have to start over from what arrived.
                        && !st.transfers.iter().any(|t| t.device == **id && t.ended_at.is_none())
                })
                .map(|(id, _)| id.clone())
                .collect()
        };
        for id in due {
            self.node.clone().race(id, "pairing".into(), Some(Route::Relay));
        }
    }

    async fn housekeeping(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        loop {
            tick.tick().await;
            self.tidy();
            self.leave_pairings(now_ms());
            let now = now_ms();
            let mut st = self.st.lock().unwrap();
            st.invites.retain(|_, i| i.invite.expires_s.saturating_mul(1000) > now || i.session.is_some());
            st.asks.retain(|_, a| a.expires_at + 86_400_000 > now);
            if st.transfers.len() > 50 {
                let extra = st.transfers.len() - 50;
                st.transfers.drain(..extra);
            }
            let detect = crate::detect::available(&self.paths);
            if detect != st.detect_advertised {
                // A model was downloaded or removed: every connected phone hears it now.
                let handles: Vec<Handle> = st.sessions.values().map(|l| l.handle.clone()).collect();
                drop(st);
                let features = self.own_features();
                for h in handles {
                    h.send_json("features.update", &features);
                }
            }
        }
    }

    /// This install's features.update: the fixed map, with Detect codes as it stands now.
    fn own_features(&self) -> Value {
        let detect = crate::detect::available(&self.paths);
        self.st.lock().unwrap().detect_advertised = detect;
        own_features(detect, self.switches, self.setting_on("machines.enabled"))
    }

    /// A file the inbox took, saved or lost: `bridgey transfers`, the log and the audit log (sizes, never names).
    fn on_inbox(&self, r: crate::files::Report) {
        use crate::files::Report;
        let mut st = self.st.lock().unwrap();
        let find = |st: &mut St, id: &str| st.transfers.iter().position(|t| t.transfer_id == id);
        // The audit log names devices as the commands' entries do.
        let name_of = |st: &St, id: &str| st.trust.peers.get(id).map(|p| p.name.clone()).unwrap_or_else(|| short(id));
        match r.clone() {
            Report::Incoming { transfer_id, device, name, size } => {
                let info = TransferInfo { transfer_id, device, name, bytes: 0, total: size, state: "receiving".into(), started_at: now_ms(), ended_at: None, incoming: true, path: None, resumed_from: None };
                st.transfers.push(info);
            }
            Report::Progress { transfer_id, bytes } => {
                if let Some(i) = find(&mut st, &transfer_id) {
                    st.transfers[i].bytes = bytes;
                }
            }
            Report::Saved { transfer_id, device, path, size, resumed_from, .. } => {
                if let Some(i) = find(&mut st, &transfer_id) {
                    let t = &mut st.transfers[i];
                    (t.bytes, t.state, t.ended_at, t.path) = (size, "done".into(), Some(now_ms()), Some(path.display().to_string()));
                    t.resumed_from = (resumed_from > 0).then_some(resumed_from);
                }
                let who = name_of(&st, &device);
                drop(st);
                if let Some(line) = r.log_line(&short(&device)) {
                    log(&line);
                }
                crate::audit::record(&self.paths, json!({"at": now_ms(), "command": "files.receive", "device": who, "outcome": "saved", "detail": format!("{size} bytes")}));
            }
            Report::Failed { transfer_id, device, reason, .. } => {
                if let Some(i) = find(&mut st, &transfer_id) {
                    let t = &mut st.transfers[i];
                    let state = if reason.starts_with("cancelled") { "cancelled" } else if reason == "interrupted" { "interrupted" } else { "failed" };
                    (t.state, t.ended_at) = (state.into(), Some(now_ms()));
                }
                let who = name_of(&st, &device);
                drop(st);
                if let Some(line) = r.log_line(&short(&device)) {
                    log(&line);
                }
                crate::audit::record(&self.paths, json!({"at": now_ms(), "command": "files.receive", "device": who, "outcome": crate::session::printable(&reason, 32)}));
            }
            Report::NoSpace { ref transfer_id, ref device, ref name, size, needed, free, floor, during } => {
                match find(&mut st, transfer_id) {
                    Some(i) => (st.transfers[i].state, st.transfers[i].ended_at) = ("refused".into(), Some(now_ms())),
                    None => st.transfers.push(TransferInfo {
                        transfer_id: transfer_id.clone(),
                        device: device.clone(),
                        name: name.clone(),
                        bytes: 0,
                        total: size,
                        state: "refused".into(),
                        started_at: now_ms(),
                        ended_at: Some(now_ms()),
                        incoming: true,
                        path: None,
                        resumed_from: None,
                    }),
                }
                let who = name_of(&st, device);
                drop(st);
                if let Some(line) = r.log_line(&short(device)) {
                    log(&line);
                }
                let detail = format!("{} {needed} bytes to come, {free} free, floor {floor}", if during { "stopped" } else { "refused" });
                crate::audit::record(&self.paths, json!({"at": now_ms(), "command": "files.receive", "device": who, "outcome": "insufficient_space", "detail": detail}));
            }
        }
    }

    /// `codes.candidate` from a phone that granted Detect codes: read it with the shared reader off the async threads,
    /// answer `codes.detected`, and write one audit entry (phone, app, outcome; never the text or the code).
    fn on_candidate(self: &Arc<Self>, peer: &str, handle: Handle, payload: Option<Value>) {
        let (granted, from_phone) = {
            let st = self.st.lock().unwrap();
            let granted = st.features.get(peer).and_then(|f| f.get("codes_detect_draft1")) == Some(&Value::Bool(true));
            let platform = st.trust.peers.get(peer).map(|p| p.platform.clone()).unwrap_or_default();
            (granted, crate::detect::candidate_allowed(&platform, st.agent_peers.contains(peer)))
        };
        // Only a phone sends candidates; anything else is dropped without an answer.
        if !from_phone {
            return;
        }
        let Some(candidate) = payload.as_ref().and_then(crate::detect::decode_candidate) else { return };
        let record = |outcome: &str, d: &Daemon| {
            crate::audit::record(&d.paths, json!({"at": now_ms(), "command": "codes.detect", "device": peer, "outcome": outcome, "detail": format!("{} {}", candidate.source, candidate.app)}));
        };
        if !granted || !crate::detect::available(&self.paths) {
            // Not granted here (a stale map) or no model: say so, so the phone stops waiting. No slot is taken.
            let reason = if granted { bridgey_codes::Failure::ModelMissing } else { bridgey_codes::Failure::NotConfigured };
            handle.send_json("codes.detected", &crate::detect::detected_payload(&candidate.id, &bridgey_codes::Outcome::Fallback(reason)));
            record(reason.wire(), self);
            return;
        }
        // The slot is held by its guard until the read is answered, whatever path it takes.
        let Some(slot) = self.detect_slots.take() else {
            handle.send_json("codes.detected", &json!({"version": 1, "candidateId": candidate.id, "outcome": "failed", "reason": "busy"}));
            record("busy", self);
            return;
        };
        let detector = self.detector.get_or_init(|| Arc::new(crate::detect::Detector::new(&self.paths))).clone();
        let d = self.clone();
        let peer = peer.to_string();
        tokio::spawn(async move {
            let _slot = slot;
            let c = candidate.clone();
            let outcome = tokio::task::spawn_blocking(move || detector.read(&c)).await.unwrap_or(bridgey_codes::Outcome::Fallback(bridgey_codes::Failure::Unavailable));
            handle.send_json("codes.detected", &crate::detect::detected_payload(&candidate.id, &outcome));
            crate::audit::record(&d.paths, json!({"at": now_ms(), "command": "codes.detect", "device": peer, "outcome": outcome.word(), "detail": format!("{} {}", candidate.source, candidate.app)}));
            log(&format!("codes.detect from {}: {}", short(&peer), outcome.word()));
        });
    }

    // region Core and sessions

    pub fn sync_peers(&self) {
        let list: Vec<PeerConfig> = {
            let st = self.st.lock().unwrap();
            let mut list: Vec<PeerConfig> = st
                .trust
                .peers
                .values()
                .filter_map(|p| {
                    let secret = p.pair_secret.clone()?;
                    let addresses = p
                        .learned
                        .addrs
                        .iter()
                        .filter_map(|a| Some(Learned { a: a["a"].as_str()?.to_string(), p: p.learned.port, kind: a["kind"].as_str().unwrap_or("").to_string(), vpn: a["vpn"].as_str().map(str::to_string) }))
                        .collect();
                    Some(PeerConfig { id: p.device_id.clone(), side: derive::side(&self.local.device_id, &p.device_id), pair_secret: secret, addresses, connected: st.sessions.contains_key(&p.device_id), invite: false, invite_version: 0 })
                })
                .collect();
            for (label, i) in &st.invites {
                list.push(PeerConfig { id: label.clone(), side: if i.joining { 0 } else { 1 }, pair_secret: crypto::b64(&i.invite.secret), addresses: vec![], connected: i.session.is_some(), invite: true, invite_version: if i.invite.second.is_some() { 2 } else { 1 } });
            }
            list
        };
        if let Err(e) = self.node.set_peers(list) {
            log(&format!("core peers: {e}"));
        }
    }

    fn on_core(self: &Arc<Self>, text: &str) {
        let Ok(e) = serde_json::from_str::<Value>(text) else { return };
        match e["e"].as_str().unwrap_or("") {
            "sign" => {
                let data = e["data"].as_str().and_then(crypto::unb64).unwrap_or_default();
                let sig = self.node_key.sign(&data);
                self.node.sign_result(e["id"].as_u64().unwrap_or(0), Some(sig));
            }
            "tunnel" => self.on_tunnel(&e),
            "presence" => {
                let mut st = self.st.lock().unwrap();
                st.presence = e["state"].as_str().unwrap_or("").to_string();
                st.online = e["peers"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default();
                drop(st);
                self.changed.notify_waiters();
            }
            "state" => {
                self.st.lock().unwrap().core_state = Some(e["state"].clone());
                self.save_core_state();
            }
            "connect.failed" => {
                if let Some(p) = e["peer"].as_str().filter(|p| self.st.lock().unwrap().trust.peers.contains_key(*p)) {
                    self.st.lock().unwrap().last_failure.insert(p.to_string(), e["reason"].as_str().unwrap_or("unreachable").chars().take(32).collect());
                    self.changed.notify_waiters();
                }
            }
            "tunnel.closed" => {}
            "log" if std::env::var("BRIDGEY_DEBUG").is_ok() => log(&format!("core: {}", e["msg"].as_str().unwrap_or(""))),
            _ => {}
        }
    }

    fn on_tunnel(self: &Arc<Self>, e: &Value) {
        let tunnel = e["tunnel"].as_str().unwrap_or("").to_string();
        let peer = e["peer"].as_str().map(str::to_string);
        let quic_client = e["quicClient"].as_bool().unwrap_or(false);
        let local_id = self.next_local.fetch_add(1, Ordering::Relaxed);
        let mode = match &peer {
            Some(label) if label.starts_with("invite:") || label.starts_with(bridgey_connect_proto::invite::LABEL_PREFIX) => {
                let mut st = self.st.lock().unwrap();
                match st.invites.get_mut(label) {
                    Some(i) if i.session.is_none() && quic_client == i.joining => {
                        i.session = Some(local_id);
                        let hash = i.invite.hash();
                        let joining = i.joining;
                        let second = i.invite.second.as_ref().map(|s| session::Second { expected: joining.then(|| s.platform.clone()) });
                        st.invite_sessions.insert(local_id, label.clone());
                        if joining { Mode::Join { invite_hash: hash, second } } else { Mode::Invite { invite_hash: hash, second } }
                    }
                    _ => {
                        drop(st);
                        self.node.close_tunnel(&tunnel);
                        return;
                    }
                }
            }
            Some(p) => Mode::Reconnect { expected: Some(p.clone()) },
            None => Mode::Reconnect { expected: None },
        };
        log(&format!("tunnel {tunnel} route={} relay={} quic_client={quic_client}", e["route"].as_str().unwrap_or(""), e["relay"].as_str().unwrap_or("-")));
        let spec = session::Spec {
            local_id,
            port: e["port"].as_u64().unwrap_or(0) as u16,
            token: e["token"].as_str().unwrap_or("").to_string(),
            exporter: e["exporter"].as_str().unwrap_or("").to_string(),
            tunnel,
            quic_client,
            mode,
            direct: None,
        };
        let d = self.clone();
        let pins: session::PinLookup = Arc::new(move |id: &str| d.st.lock().unwrap().trust.peers.values().find(|p| p.device_id.eq_ignore_ascii_case(id)).map(|p| p.identity_key.clone()));
        session::spawn(spec, self.local.clone(), pins, self.events.clone());
    }

    fn on_session(self: &Arc<Self>, e: Event) {
        match e {
            Event::Code { local_id, code, peer_name, confirm, machine } => {
                let mut st = self.st.lock().unwrap();
                if let (Some(v), Some(p)) = (&machine, st.machine_pairings.get_mut(&local_id)) {
                    p.dialling = p.rights.is_some().then(|| (v.session_id.clone(), v.peer_id.clone()));
                }
                let tx = st.invite_sessions.get(&local_id).and_then(|l| st.invites.get(l)).map(|i| i.to_client.clone()).or_else(|| st.direct.get(&local_id).cloned()).or_else(|| st.machine_pairings.get(&local_id).map(|p| p.events.clone()));
                drop(st);
                match tx {
                    Some(tx) => {
                        let _ = tx.send(InviteEvent::Code { code, peer_name, confirm, machine });
                    }
                    None => {
                        let _ = confirm.send(false);
                    }
                }
            }
            Event::Authenticated { local_id, peer, handle, invite, direct, tunnel } => {
                if !direct {
                    self.node.tunnel_authenticated(&tunnel);
                }
                let mut st = self.st.lock().unwrap();
                if st.machine_pairings.contains_key(&local_id) {
                    drop(st);
                    return self.machine_authenticated(local_id, peer, handle, tunnel);
                }
                let waited_for = st.direct.contains_key(&local_id) || st.invite_sessions.get(&local_id).is_some_and(|l| st.invites.contains_key(l));
                if (direct || invite) && !waited_for {
                    // A pairing whose `bridgey pair` gave up (its window ended, or it was cancelled): never saved.
                    drop(st);
                    handle.close("pairing_window_ended");
                    return;
                }
                // The session checked the pinned key, but another pairing or a forget may have run since: a key is never
                // replaced here, and a device forgotten in between is not let back in.
                let pinned = st.trust.peers.values().find(|p| p.device_id.eq_ignore_ascii_case(&peer.device_id)).map(|p| p.identity_key == peer.identity_key);
                let refused = match pinned {
                    Some(false) => Some("identity_changed"),
                    None if !direct && !invite => Some("not_trusted"),
                    _ => None,
                };
                if let Some(why) = refused {
                    drop(st);
                    handle.close(why);
                    return;
                }
                if direct || invite {
                    // A person compared the code: a device forgotten earlier is welcome again.
                    st.trust.forgotten.retain(|f| *f != peer.identity_key);
                }
                if direct {
                    // A first pairing over the tailnet: a device of a kind this end does not know yet ("tailnet"); its own
                    // features.update says "cli" if it is another server. Never "phone", so it never sends candidates here.
                    let now = now_ms();
                    let previous = st.trust.peers.get(&peer.device_id).cloned();
                    st.trust.peers.insert(
                        peer.device_id.clone(),
                        Peer { device_id: peer.device_id.clone(), name: peer.name.clone(), platform: "tailnet".into(), identity_key: peer.identity_key.clone(), paired_at: now, last_seen_at: now, ..previous.unwrap_or_default() },
                    );
                    let _ = st.trust.save(&self.paths);
                    if let Some(tx) = st.direct.remove(&local_id) {
                        let _ = tx.send(InviteEvent::Paired { peer: peer.clone() });
                    }
                }
                if invite {
                    let signed = peer.platform.as_deref().map(|p| if p == "android" { "phone" } else { p });
                    let label = st.invite_sessions.remove(&local_id);
                    // This end joined another install's invite: the peer is a server, not a phone.
                    // With an invite `v: 2` the kind is the one it signed.
                    let joined = label.as_ref().and_then(|l| st.invites.get(l)).is_some_and(|i| i.joining);
                    let platform = signed.unwrap_or(if joined { "cli" } else { "phone" }).to_string();
                    let now = now_ms();
                    let previous = st.trust.peers.get(&peer.device_id).cloned();
                    st.trust.peers.insert(
                        peer.device_id.clone(),
                        Peer { device_id: peer.device_id.clone(), name: peer.name.clone(), platform, paired_by: peer.platform.as_ref().map(|_| "invite".into()), identity_key: peer.identity_key.clone(), paired_at: now, last_seen_at: now, ..previous.unwrap_or_default() },
                    );
                    let _ = st.trust.save(&self.paths);
                    if let Some(i) = label.and_then(|l| st.invites.remove(&l)) {
                        let _ = i.to_client.send(InviteEvent::Paired { peer: peer.clone() });
                    }
                }
                if let Some(old) = st.sessions.insert(peer.device_id.clone(), Live { handle: handle.clone(), tunnel, since: now_ms(), dialled: None }) {
                    if old.handle.local_id != handle.local_id {
                        old.handle.close("superseded");
                    }
                }
                if let Some(p) = st.trust.peers.get_mut(&peer.device_id) {
                    p.last_seen_at = now_ms();
                    if !peer.name.is_empty() {
                        p.name = peer.name.clone();
                    }
                }
                let _ = st.trust.save(&self.paths);
                st.last_failure.remove(&peer.device_id);
                drop(st);
                log(&format!("session with {} authenticated", short(&peer.device_id)));
                self.introduce(&handle);
                self.sync_peers();
                self.changed.notify_waiters();
            }
            Event::Frame { local_id, peer_id, message, plaintext } => self.on_frame(local_id, &peer_id, *message, plaintext),
            Event::Chunk { local_id, peer_id, transfer_id, sequence, data } => {
                if self.current(&peer_id, local_id).is_some() {
                    self.inbox.chunk(local_id, &peer_id, &transfer_id, Some(sequence), &data, bridgey_core::fast::MAX_PLAINTEXT);
                }
            }
            Event::Closed { local_id, peer_id, reason, authenticated } => {
                let mut st = self.st.lock().unwrap();
                if let Some(tx) = st.direct.remove(&local_id) {
                    let _ = tx.send(InviteEvent::Failed(reason.clone()));
                }
                if let Some(p) = st.machine_pairings.remove(&local_id) {
                    let reason = self.keep_yes(&mut st.trust, &p, &reason).unwrap_or(&reason);
                    let _ = p.events.send(InviteEvent::Failed(reason.to_string()));
                }
                if let Some(label) = st.invite_sessions.remove(&local_id) {
                    if let Some(i) = st.invites.get_mut(&label) {
                        let _ = i.to_client.send(InviteEvent::Failed(reason.clone()));
                        i.session = None;
                    }
                }
                if let Some(p) = &peer_id {
                    if st.sessions.get(p).is_some_and(|l| l.handle.local_id == local_id) {
                        st.sessions.remove(p);
                        st.features.remove(p);
                        st.agent_peers.remove(p);
                    }
                    if !authenticated && st.trust.peers.contains_key(p) {
                        st.last_failure.insert(p.clone(), crate::session::printable(&reason, 64));
                    }
                }
                drop(st);
                // Files coming in on this session: resumable ones keep what is verified, the rest go.
                self.inbox.closed(local_id, &reason);
                log(&format!("session {local_id} closed: {}", crate::session::printable(&reason, 64)));
                self.sync_peers();
                self.changed.notify_waiters();
            }
        }
    }

    fn current(&self, peer: &str, local_id: u64) -> Option<Handle> {
        self.st.lock().unwrap().sessions.get(peer).filter(|l| l.handle.local_id == local_id).map(|l| l.handle.clone())
    }

    fn on_frame(self: &Arc<Self>, local_id: u64, peer: &str, m: Message, plaintext: Option<Vec<u8>>) {
        let payload: Option<Value> = plaintext.as_ref().and_then(|p| serde_json::from_slice(p).ok());
        if m.kind == "features.update" {
            self.admit_machine(local_id, payload.as_ref());
        }
        let Some(handle) = self.current(peer, local_id) else { return };
        match m.kind.as_str() {
            "machine.request" => return self.on_machine_request(local_id, peer, handle, payload),
            "machine.response" => return self.on_machine_response(local_id, peer, payload),
            "features.update" => {
                let Some(map) = payload.as_ref().filter(|p| p["version"] == 1).and_then(|p| p["features"].as_object()).cloned() else { return };
                let connect = map.get("connect_draft1") == Some(&Value::Bool(true));
                self.st.lock().unwrap().features.insert(peer.to_string(), map);
                self.changed.notify_waiters();
                if connect {
                    self.send_addresses(peer, &handle);
                }
                return;
            }
            "connect.addresses" => {
                let Some(p) = payload else { return };
                let theirs = p["pairCheck"].as_str().map(str::to_string);
                let mine = {
                    let mut st = self.st.lock().unwrap();
                    let Some(rec) = st.trust.peers.get_mut(peer) else { return };
                    let port = p["port"].as_u64().filter(|v| (1..=65535).contains(v)).unwrap_or(42458) as u16;
                    let addrs: Vec<Value> = p["addrs"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| {
                                    let ip = x["a"].as_str()?.parse::<std::net::IpAddr>().ok()?;
                                    let kind = x["kind"].as_str().filter(|k| ["lan", "vpn", "public6"].contains(k))?;
                                    let mut o = json!({"a": ip.to_string(), "kind": kind});
                                    if let Some(v) = x["vpn"].as_str().filter(|v| ["tailscale", "other"].contains(v)) { o["vpn"] = json!(v); }
                                    Some(o)
                                })
                                .take(16)
                                .collect()
                        })
                        .unwrap_or_default();
                    let changed = rec.learned.port != port || rec.learned.addrs != addrs;
                    rec.learned.port = port;
                    rec.learned.addrs = addrs;
                    let mine = rec.pair_secret.as_deref().and_then(crypto::unb64).map(|s| derive::pair_check(&s));
                    if changed {
                        let _ = st.trust.save(&self.paths);
                    }
                    mine
                };
                self.sync_peers();
                if (mine.is_none() || mine != theirs) && self.local.device_id.as_str() < peer {
                    let contribution = crypto::random::<32>();
                    self.st.lock().unwrap().contributions.insert(peer.to_string(), contribution);
                    handle.send_json("connect.setup", &json!({"version": 1, "contribution": crypto::b64(&contribution), "rotate": mine.is_some()}));
                }
                return;
            }
            "connect.setup" => {
                let Some(p) = payload else { return };
                let Some(theirs) = p["contribution"].as_str().and_then(crypto::unb64).filter(|c| c.len() == 32) else { return };
                let pending = self.st.lock().unwrap().contributions.remove(peer);
                let mine = match pending {
                    Some(c) => c,
                    None => {
                        let c = crypto::random::<32>();
                        handle.send_json("connect.setup", &json!({"version": 1, "contribution": crypto::b64(&c), "rotate": p["rotate"].as_bool().unwrap_or(false)}));
                        c
                    }
                };
                let local = self.local.device_id.as_str();
                let (low, high) = derive::ordered(local, peer);
                let (c_low, c_high) = if local < peer { (mine.as_slice(), theirs.as_slice()) } else { (theirs.as_slice(), mine.as_slice()) };
                let secret = derive::pair_secret(c_low, c_high, low, high);
                {
                    let mut st = self.st.lock().unwrap();
                    if let Some(rec) = st.trust.peers.get_mut(peer) {
                        rec.pair_secret = Some(crypto::b64(&secret));
                    }
                    let _ = st.trust.save(&self.paths);
                }
                handle.send_json("connect.setup.ack", &json!({"version": 1}));
                log(&format!("pair secret set with {}", short(peer)));
                self.sync_peers();
                self.changed.notify_waiters();
                return;
            }
            "battery.update" => {
                if let Some(p) = payload {
                    if let (Some(level), Some(charging)) = (p["level"].as_u64().filter(|l| *l <= 100), p["isCharging"].as_bool()) {
                        self.st.lock().unwrap().battery.insert(peer.to_string(), (level as u8, charging, now_ms()));
                        self.changed.notify_waiters();
                    }
                }
                return;
            }
            "agent.hello" => {
                let mut st = self.st.lock().unwrap();
                st.agent_peers.insert(peer.to_string());
                // Only another install of this command says hello, so this is what tells it from a phone or a Mac, over
                // the tailnet and by invite alike (a phone that granted notifications has the same feature map). It is a
                // label: what a machine may do comes from its own record.
                if let Some(p) = st.trust.peers.get_mut(peer).filter(|p| p.platform != "cli") {
                    p.platform = "cli".into();
                    let _ = st.trust.save(&self.paths);
                }
                drop(st);
                self.changed.notify_waiters();
                return;
            }
            "codes.candidate" => {
                self.on_candidate(peer, handle, payload);
                return;
            }
            // Files a paired device sends here (the inbox); answers to this install's own sends go to their waiters.
            k if k.starts_with("files.") => {
                let keys = || crate::files::PeerKeys::of(&self.features(peer));
                if crate::files::route(&self.inbox, &handle, local_id, peer, keys, &m, plaintext.as_deref()) {
                    return;
                }
            }
            "agent.grants" => {
                // Known grant names and fields only, bounded: the phone's words are shown, never trusted.
                if let Some(grants) = payload.as_ref().and_then(crate::payloads::grants) {
                    let mut st = self.st.lock().unwrap();
                    let mut changed = false;
                    if let Some(rec) = st.trust.peers.get_mut(peer) {
                        changed = rec.grants.as_ref() != Some(&Value::Array(grants.clone()));
                        rec.grants = Some(Value::Array(grants));
                        rec.grants_at = now_ms();
                    }
                    if changed {
                        let _ = st.trust.save(&self.paths);
                    }
                    drop(st);
                    self.changed.notify_waiters();
                }
                return;
            }
            _ => {}
        }
        // Answers to requests: route by the IDs the request registered. The agent kinds are read as the vectors say
        // (payloads.rs); one the contract calls invalid is dropped, and the request waits for its timeout.
        let p = payload.clone().unwrap_or(Value::Null);
        let (key, payload) = match m.kind.as_str() {
            "ping.ack" | "clipboard.ack" | "clipboard.rejected" => (m.message_id.as_ref().map(|i| format!("msg:{i}")), payload),
            "agent.request_result" => match crate::payloads::request_result(&p) {
                Some(r) => (r["ref"].as_str().map(|r| format!("msg:{r}")), Some(r)),
                None => return,
            },
            "notify.result" => match crate::payloads::notify_result(&p) {
                Some(r) => (r["notifyId"].as_str().map(|i| format!("notify:{i}")), Some(r)),
                None => return,
            },
            "ask.posted" | "ask.answer" | "ask.dismissed" | "ask.expired" | "ask.cancelled" => {
                let read = if m.kind == "ask.answer" { crate::payloads::ask_answer(&p) } else { crate::payloads::ask_ref_of(&p).map(|id| json!({"askId": id})) };
                let Some(r) = read else { return };
                let id = r["askId"].as_str().unwrap_or("").to_string();
                self.update_ask(&id, peer, &m.kind, &r);
                (Some(format!("ask:{id}")), Some(r))
            }
            "find.started" | "find.stopped" => (p["alertId"].as_str().map(|i| format!("find:{i}")), payload),
            "clipboard.response" => match crate::payloads::clipboard_response(&p) {
                Some(r) => (r["requestId"].as_str().map(|i| format!("cliprq:{i}")), Some(r)),
                None => return,
            },
            "codes.result" => match crate::payloads::codes_result(&p) {
                Some(r) => (r["queryId"].as_str().map(|i| format!("codes:{i}")), Some(r)),
                None => return,
            },
            "agent.notifications.result" => (p["queryId"].as_str().map(|i| format!("notifications:{i}")), payload),
            k if k.starts_with("files.") => (m.transfer_id.as_ref().map(|t| format!("xfer:{t}")), payload),
            _ => (None, payload),
        };
        let Some(key) = key.map(|k| format!("{peer}|{k}")) else { return };
        let tx = self.st.lock().unwrap().waiters.get(&key).cloned();
        if let Some(tx) = tx {
            let _ = tx.send(Reply { kind: m.kind.clone(), message: m, payload, plaintext });
        }
    }

    fn update_ask(&self, id: &str, peer: &str, kind: &str, p: &Value) {
        if !crate::crypto::is_uuid(id) {
            return;
        }
        let mut st = self.st.lock().unwrap();
        // An answer to an ask this run never saw (asked before a restart): keep it for bridgey wait, up to 256.
        if !st.asks.contains_key(id) {
            if kind != "ask.answer" || st.asks.len() >= 256 {
                return;
            }
            st.asks.insert(id.to_string(), Ask { device: peer.to_string(), expires_at: now_ms() + 86_400_000, state: "sent".into(), answer: None });
        }
        if st.asks.get(id).is_some_and(|a| a.device != peer) {
            return;
        }
        if let Some(a) = st.asks.get_mut(id) {
            if a.state == "answered" || a.state == "dismissed" || a.state == "expired" || a.state == "cancelled" {
                return;
            }
            a.state = match kind {
                "ask.posted" => "posted",
                "ask.answer" => "answered",
                "ask.dismissed" => "dismissed",
                "ask.expired" => "expired",
                _ => "cancelled",
            }
            .into();
            if kind == "ask.answer" {
                a.answer = Some(json!({"option": p["option"].as_str().map(|o| crate::session::printable(o, 32)), "text": p["text"], "answeredAt": p["answeredAt"]}));
            }
        }
        drop(st);
        self.save_asks();
    }

    pub fn save_asks(&self) {
        // IDs, devices and states only: answers stay in memory.
        let asks: Vec<Value> = self.st.lock().unwrap().asks.iter().map(|(id, a)| json!({"askId": id, "device": a.device, "expiresAt": a.expires_at, "state": a.state})).collect();
        let _ = write_private(&self.paths.state.join("asks.json"), Value::Array(asks).to_string().as_bytes());
    }

    fn send_addresses(&self, peer: &str, handle: &Handle) {
        let reply = self.node.addresses();
        let addrs: Vec<Value> = reply["addrs"].as_array().cloned().unwrap_or_default().into_iter().take(16).collect();
        let mut payload = json!({"version": 1, "port": reply["port"], "addrs": addrs});
        let secret = self.st.lock().unwrap().trust.peers.get(peer).and_then(|p| p.pair_secret.clone());
        if let Some(s) = secret.as_deref().and_then(crypto::unb64) {
            payload["pairCheck"] = json!(derive::pair_check(&s));
        }
        handle.send_json("connect.addresses", &payload);
    }

    // endregion

    // region Helpers for commands

    pub fn trust(&self) -> Trust {
        self.st.lock().unwrap().trust.clone()
    }

    pub fn resolve(&self, query: Option<&str>) -> Result<Peer, CliError> {
        let st = self.st.lock().unwrap();
        if st.trust.peers.is_empty() {
            return Err(CliError::new("not_paired", "This install is not paired yet. Run bridgey pair."));
        }
        let query = query.map(str::to_string).or_else(|| self.config.str("default_device"));
        match query {
            Some(q) => st.trust.find(&q).cloned().map_err(|m| CliError::new("unknown_device", m)),
            None if st.trust.peers.len() == 1 => Ok(st.trust.peers.values().next().unwrap().clone()),
            // Devices paired over the tailnet (Macs, other servers) do not make the phone ambiguous.
            None if st.trust.peers.values().filter(|p| p.platform == "phone").count() == 1 => Ok(st.trust.peers.values().find(|p| p.platform == "phone").unwrap().clone()),
            None => Err(CliError::new("usage", "More than one device is paired: choose one with -d or BRIDGEY_DEVICE (see bridgey devices).")),
        }
    }

    pub fn handle_for(&self, peer: &str) -> Option<Handle> {
        self.st.lock().unwrap().sessions.get(peer).map(|l| l.handle.clone()).filter(Handle::is_open)
    }

    /// The session with `peer`, connecting if needed, within `timeout`; then its feature map (waits briefly).
    pub async fn ensure(&self, peer: &Peer, timeout: Duration) -> Result<Handle, CliError> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut asked = false;
        loop {
            let notified = self.changed.notified();
            if let Some(h) = self.handle_for(&peer.device_id) {
                if self.st.lock().unwrap().features.contains_key(&peer.device_id) {
                    return Ok(h);
                }
            } else if !asked {
                asked = true;
                if peer.pair_secret.is_none() && self.trust().peers.get(&peer.device_id).is_some_and(|p| p.pair_secret.is_none()) {
                    return Err(CliError::new("unreachable", format!("{} has no Connect anywhere secret with this install yet; pair again with bridgey pair", peer.name)));
                }
                self.node.connect(&peer.device_id);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                if let Some(h) = self.handle_for(&peer.device_id) {
                    return Ok(h);
                }
                let failure = self.st.lock().unwrap().last_failure.get(&peer.device_id).cloned();
                let presence = self.st.lock().unwrap().presence.clone();
                let mut hint = if presence != "online" { " The Round Robin control service can't be reached from this host (see bridgey doctor).".to_string() } else { " Is Bridgey running on it, with Connect away from home on?".to_string() };
                if let Some(f) = failure {
                    hint.push_str(&format!(" Last attempt: {f}."));
                }
                return Err(CliError::new("unreachable", format!("Could not reach {} within {} s.{hint}", peer.name, timeout.as_secs())));
            }
        }
    }

    pub fn features(&self, peer: &str) -> Map<String, Value> {
        self.st.lock().unwrap().features.get(peer).cloned().unwrap_or_default()
    }

    /// Fails with not_granted (exit 5) unless the phone's latest map shows the grant; incompatible (exit 10)
    /// when the phone does not know agent devices at all.
    pub fn require(&self, peer: &Peer, grant: &str) -> Result<(), CliError> {
        let map = self.features(&peer.device_id);
        if map.get("agent_draft1") != Some(&Value::Bool(true)) {
            return Err(no_agent_devices(peer));
        }
        let key = grant_wire(grant).unwrap_or(grant);
        if map.get(key) == Some(&Value::Bool(true)) {
            return Ok(());
        }
        Err(not_granted(&peer.name, grant, &self.local.name()))
    }

    /// Registers reply keys before a request goes out; the guard removes them.
    /// Keys are scoped to the device the request went to: another paired device cannot answer it.
    pub fn wait_for(&self, peer: &str, keys: Vec<String>) -> (WaitGuard<'_>, mpsc::UnboundedReceiver<Reply>) {
        let keys: Vec<String> = keys.into_iter().map(|k| format!("{peer}|{k}")).collect();
        let (tx, rx) = mpsc::unbounded_channel();
        let mut st = self.st.lock().unwrap();
        for k in &keys {
            st.waiters.insert(k.clone(), tx.clone());
        }
        (WaitGuard { daemon: self, keys }, rx)
    }

    pub fn battery(&self, peer: &str) -> Option<(u8, bool, u64)> {
        self.st.lock().unwrap().battery.get(peer).cloned()
    }

    pub fn add_ask(&self, id: &str, ask: Ask) {
        self.st.lock().unwrap().asks.insert(id.into(), ask);
        self.save_asks();
    }

    pub fn ask(&self, id: &str) -> Option<Ask> {
        self.st.lock().unwrap().asks.get(id).cloned()
    }

    pub fn set_ring(&self, peer: &str, alert: Option<String>) {
        let mut st = self.st.lock().unwrap();
        match alert {
            Some(a) => st.rings.insert(peer.into(), a),
            None => st.rings.remove(peer),
        };
    }

    pub fn ring_alert(&self, peer: &str) -> Option<String> {
        self.st.lock().unwrap().rings.get(peer).cloned()
    }

    pub fn transfers(&self) -> Vec<TransferInfo> {
        self.st.lock().unwrap().transfers.clone()
    }

    pub fn transfer_update(&self, info: TransferInfo) {
        let mut st = self.st.lock().unwrap();
        match st.transfers.iter_mut().find(|t| t.transfer_id == info.transfer_id) {
            Some(t) => *t = info,
            None => st.transfers.push(info),
        }
    }

    pub fn status_json(&self) -> Value {
        let core = self.node.status();
        let st = self.st.lock().unwrap();
        let sessions: Vec<Value> = st
            .sessions
            .iter()
            .map(|(peer, l)| {
                let tunnel = core["tunnels"].as_array().and_then(|ts| ts.iter().find(|t| t["tunnel"] == l.tunnel.as_str())).cloned().unwrap_or(Value::Null);
                json!({"device": peer, "since": l.since, "tunnel": l.tunnel, "route": tunnel["route"], "relay": tunnel["relay"], "rttMs": tunnel["rttMs"]})
            })
            .collect();
        json!({
            "version": VERSION,
            "profile": self.paths.profile,
            "deviceId": self.local.device_id,
            "deviceName": self.local.name(),
            "pid": std::process::id(),
            "startedAt": self.started,
            "service": self.service,
            "controlUrl": self.config.control_url(),
            "control": st.presence,
            "online": st.online,
            "udpPort": core["udpPort"],
            "core": core,
            "coreState": st.core_state,
            "sessions": sessions,
        })
    }

    // endregion

    // region Pairing

    /// A new invite to show, or (`join`) someone else's invite to answer.
    pub fn start_invite(&self, join: Option<Invite>) -> (Invite, mpsc::UnboundedReceiver<InviteEvent>) {
        let joining = join.is_some();
        self.begin_invite(join.unwrap_or_else(|| Invite::new(&self.config.control_url(), &self.local.name(), now_ms())), joining)
    }

    pub fn begin_invite(&self, invite: Invite, joining: bool) -> (Invite, mpsc::UnboundedReceiver<InviteEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        self.st.lock().unwrap().invites.insert(invite.label(), PendingInvite { invite: invite.clone(), joining, to_client: tx, session: None });
        self.sync_peers();
        (invite, rx)
    }

    /// One pairing over the tailnet on a direct TCP connection (dialled or accepted); its code and result go to `tx`.
    pub fn start_direct(self: &Arc<Self>, stream: tokio::net::TcpStream, mode: session::Mode, tx: mpsc::UnboundedSender<InviteEvent>) -> u64 {
        let local_id = self.next_local.fetch_add(1, Ordering::Relaxed);
        self.st.lock().unwrap().direct.insert(local_id, tx);
        let dialled = matches!(mode, session::Mode::Dial);
        let spec = session::Spec { local_id, port: 0, token: String::new(), exporter: String::new(), tunnel: format!("tailnet{local_id}"), quic_client: dialled, mode, direct: Some(stream) };
        let d = self.clone();
        let pins: session::PinLookup = Arc::new(move |id: &str| d.st.lock().unwrap().trust.peers.values().find(|p| p.device_id.eq_ignore_ascii_case(id)).map(|p| p.identity_key.clone()));
        session::spawn(spec, self.local.clone(), pins, self.events.clone());
        local_id
    }

    /// A setting as config.toml has it now, off when it cannot be read: a trust decision never rests on what the file
    /// said when the daemon started.
    pub fn setting_on(&self, key: &str) -> bool {
        Config::load(&self.paths).is_ok_and(|c| c.switched_on(key))
    }

    /// Both settings that let Tailscale vouch for a machine.
    pub fn trusts_tailscale(&self) -> bool {
        self.setting_on("machines.enabled") && self.setting_on("machines.tailscale")
    }

    /// A pairing with a machine that passed the Tailscale check. Its code goes to `events` for the caller to confirm
    /// after a second check; what follows is [machine_authenticated] and [admit_machine].
    pub fn start_machine_pairing(self: &Arc<Self>, stream: tokio::net::TcpStream, node: TailnetNode, rights: Option<Rights>, events: mpsc::UnboundedSender<InviteEvent>) -> u64 {
        let local_id = self.next_local.fetch_add(1, Ordering::Relaxed);
        let mode = if rights.is_some() { Mode::MachineDial } else { Mode::MachineListen };
        self.st.lock().unwrap().machine_pairings.insert(local_id, MachinePairing { node, rights, events, dialling: None, told: false, ready: None });
        let spec = session::Spec { local_id, port: 0, token: String::new(), exporter: String::new(), tunnel: format!("tailnet{local_id}"), quic_client: rights.is_some(), mode, direct: Some(stream) };
        let d = self.clone();
        let pins: session::PinLookup = Arc::new(move |id: &str| d.st.lock().unwrap().trust.peers.values().find(|p| p.device_id.eq_ignore_ascii_case(id)).map(|p| p.identity_key.clone()));
        session::spawn(spec, self.local.clone(), pins, self.events.clone());
        local_id
    }

    /// The dial a call back asks about, if it is open here now: the node it goes to and that machine's device ID. The
    /// three values asked about must be the ones this install holds itself.
    pub fn open_dial(&self, session: &str, device: &str, key: &str) -> Option<(String, String)> {
        if device != self.local.device_id || key != self.local.identity_public {
            return None;
        }
        let st = self.st.lock().unwrap();
        st.machine_pairings.values().find_map(|p| p.dialling.as_ref().filter(|(s, _)| s == session).map(|(_, peer)| (p.node.id.clone(), peer.clone())))
    }

    /// Ends a pairing between machines that has not been saved; nothing happens to one that has.
    pub fn end_machine_pairing(&self, local_id: u64, why: &'static str) {
        let ended = self.st.lock().unwrap().machine_pairings.remove(&local_id);
        if let Some(p) = ended {
            if let Some((_, handle, _)) = p.ready {
                handle.close(why);
            }
            let _ = p.events.send(InviteEvent::Failed(why.into()));
        }
    }

    /// A dial from here ended because nobody at the other machine has said yes. The yes given here stays, so that person
    /// can finish it. The reason is another one when the two said yes at the same time, or it could not be saved.
    fn keep_yes(&self, trust: &mut Trust, p: &MachinePairing, reason: &str) -> Option<&'static str> {
        let (Some(rights), Some((peer, _, _))) = (p.rights, &p.ready) else { return None };
        if !matches!(reason, "cancelled_remote:trust_waiting" | "cancelled_remote:trust_forgotten") {
            return None;
        }
        let before = trust.clone();
        let asked = trust.say_yes(&peer.device_id, &peer.name, &peer.identity_key, &p.node, rights, now_ms());
        if trust.save(&self.paths).is_err() {
            *trust = before;
            return Some("trust_not_saved");
        }
        asked.then_some("trust_crossed")
    }

    fn introduce(&self, handle: &Handle) {
        handle.send_json("features.update", &self.own_features());
        handle.send_json("agent.hello", &crate::payloads::hello(&format!("bridgey {VERSION}"), &format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)));
    }

    /// Both ends proved their keys. The rules run once now, so a refused machine never sees this one's features, and the
    /// other end gets 10 seconds to show its own. One that only lacks a yes here shows them too, but sees nothing.
    fn machine_authenticated(self: &Arc<Self>, local_id: u64, peer: AuthPeer, handle: Handle, tunnel: String) {
        let on = self.trusts_tailscale();
        let verdict = {
            let mut st = self.st.lock().unwrap();
            let mut trial = st.trust.clone();
            match st.machine_pairings.get_mut(&local_id) {
                None => return handle.close("cancelled"),
                Some(p) => {
                    p.ready = Some((peer.clone(), handle.clone(), tunnel));
                    if on { trial.admit(&peer.device_id, &peer.name, &peer.identity_key, &p.node, p.rights, now_ms()) } else { Err("trust_off") }
                }
            }
        };
        match verdict {
            Ok(()) => {
                self.introduce(&handle);
                if let Some(p) = self.st.lock().unwrap().machine_pairings.get_mut(&local_id) {
                    p.told = true;
                }
            }
            Err("trust_waiting") => {}
            Err(why) => return self.end_machine_pairing(local_id, why),
        }
        let d = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(MACHINE_FEATURES).await;
            d.end_machine_pairing(local_id, "trust_not_a_machine");
        });
    }

    /// The first feature map of a pairing between machines: saves the machine, notes that it asks to be one, or refuses.
    /// Whatever is not a yes ends the session with the reason.
    /// Does nothing for any other session.
    fn admit_machine(&self, local_id: u64, payload: Option<&Value>) {
        if !self.st.lock().unwrap().machine_pairings.contains_key(&local_id) {
            return;
        }
        let shown = payload.is_some_and(|p| p["version"] == 1 && p["features"]["machine_files_draft1"] == true);
        let on = self.trusts_tailscale();
        let mut late = None;
        let refused = {
            let mut st = self.st.lock().unwrap();
            let Some(p) = st.machine_pairings.get(&local_id) else { return };
            let Some((peer, handle, tunnel)) = p.ready.clone() else { return };
            let (node, rights, told) = (p.node.clone(), p.rights, p.told);
            let before = st.trust.clone();
            let saved = if !on {
                Err("trust_off")
            } else if !shown {
                Err("trust_not_a_machine")
            } else {
                st.trust.admit(&peer.device_id, &peer.name, &peer.identity_key, &node, rights, now_ms())
            }
            .and_then(|()| st.trust.save(&self.paths).map_err(|_| "trust_not_saved"));
            match saved {
                Err(why) => {
                    st.trust = before;
                    if why == "trust_waiting" && st.trust.ask(&peer.device_id, &peer.name, &peer.identity_key, &node, now_ms()) {
                        let who = if node.name.is_empty() { node.id.clone() } else { node.name.clone() };
                        let saved = st.trust.save(&self.paths).is_ok();
                        log(&format!("trust by Tailscale: {who} asks to be trusted and has no access. bridgey trust on this machine lets it in{}", if saved { "" } else { " (not saved)" }));
                        crate::audit::record(&self.paths, json!({"at": now_ms(), "command": "trust", "device": who, "outcome": "waiting", "detail": "asked by that machine, checked with Tailscale"}));
                    }
                    Some(why)
                }
                Ok(()) => {
                    if !told {
                        // The yes came while this session was on its way.
                        late = Some(handle.clone());
                    }
                    // Both ends keep the same one of two crossed connections: the one the lower device ID dialled. The
                    // spare stays open a moment, or its close could overtake what the other end still has to read.
                    let (mine, keep) = (Some(rights.is_some()), Some(self.local.device_id < peer.device_id));
                    let crossed = st.sessions.get(&peer.device_id).is_some_and(|l| l.handle.is_open() && l.dialled.is_some() && l.dialled != mine && now_ms().saturating_sub(l.since) < CROSSED_MS);
                    let spare = if crossed && mine != keep {
                        Some(handle)
                    } else {
                        st.sessions.insert(peer.device_id.clone(), Live { handle, tunnel, since: now_ms(), dialled: mine }).map(|old| old.handle)
                    };
                    if let Some(spare) = spare {
                        tokio::spawn(async move {
                            tokio::time::sleep(if crossed { SPARE } else { Duration::ZERO }).await;
                            spare.close("superseded");
                        });
                    }
                    st.last_failure.remove(&peer.device_id);
                    if let Some(p) = st.machine_pairings.remove(&local_id) {
                        let _ = p.events.send(InviteEvent::Paired { peer });
                    }
                    None
                }
            }
        };
        if let Some(why) = refused {
            return self.end_machine_pairing(local_id, why);
        }
        if let Some(handle) = late {
            self.introduce(&handle);
        }
        self.sync_peers();
        self.changed.notify_waiters();
    }

    /// `bridgey trust` for a device already paired: its machine record, set or changed by the person here.
    pub fn set_machine(&self, id: &str, rights: Rights) -> Result<Peer, CliError> {
        let mut st = self.st.lock().unwrap();
        let before = st.trust.clone();
        let Some(p) = st.trust.peers.get_mut(id) else { return Err(CliError::new("unknown_device", "that device is no longer paired")) };
        let old = p.machine.take().unwrap_or(Machine { via: "code".into(), trusted_at: now_ms(), ..Default::default() });
        p.machine = Some(Machine { read: rights.read, write: rights.write, ..old });
        let peer = p.clone();
        if let Err(e) = st.trust.save(&self.paths) {
            st.trust = before;
            return Err(CliError::new("failed", e));
        }
        Ok(peer)
    }

    /// Notes the Tailscale node a device was paired over with a code, from this machine's own Tailscale.
    pub async fn note_node(&self, id: &str, ip: std::net::IpAddr) {
        let Some(node) = self.tailscale.status_full().await.ok().and_then(|s| crate::tailnet::node_at(&s, ip.to_canonical())) else { return };
        let mut st = self.st.lock().unwrap();
        if let Some(p) = st.trust.peers.get_mut(id) {
            p.paired_node = Some(node);
            let _ = st.trust.save(&self.paths);
        }
    }

    pub fn end_direct(&self, local_id: u64) {
        self.st.lock().unwrap().direct.remove(&local_id);
    }

    /// The requests as they are this many milliseconds from now (tests).
    #[cfg(test)]
    pub fn age_requests(&self, ms: u64) {
        self.st.lock().unwrap().trust.requests.iter_mut().for_each(|r| r.at -= ms);
    }

    #[cfg(test)]
    pub fn insert_peer(&self, peer: Peer) {
        self.st.lock().unwrap().trust.peers.insert(peer.device_id.clone(), peer);
    }

    pub fn has_invite(&self, label: &str) -> bool {
        self.st.lock().unwrap().invites.contains_key(label)
    }

    pub fn end_invite(&self, label: &str) {
        let removed = self.st.lock().unwrap().invites.remove(label);
        if removed.is_some() {
            self.sync_peers();
        }
    }

    /// Forgets a device, or a machine that only asked. It is out at once; the error says when that is not on disk yet.
    pub fn forget(&self, peer: &str) -> Result<bool, CliError> {
        let mut st = self.st.lock().unwrap();
        let had = st.trust.forget(peer).is_some() || st.trust.forget_request(peer);
        let saved = st.trust.save(&self.paths);
        st.unsaved = saved.is_err();
        if let Some(l) = st.sessions.remove(peer) {
            l.handle.close("forgotten");
        }
        st.features.remove(peer);
        st.battery.remove(peer);
        drop(st);
        // Partials it sent for a later attempt go with it.
        self.inbox.forget(peer);
        self.sync_peers();
        saved.map(|()| had).map_err(|e| {
            CliError::new("failed", format!("It is out for now, but that could not be saved ({e}). Bridgey keeps trying while it runs. If it stops first, the device is back. Free some space or make the folder writable, then look with bridgey machines."))
        })
    }

    pub fn rename(&self, name: &str) {
        *self.local.device_name.write().unwrap() = name.chars().take(64).collect();
    }

    pub fn used(&self) {
        *self.last_used.lock().unwrap() = Instant::now();
    }

    // endregion
}

/// This install's features.update: the fixed map, with Detect codes as `detect` says and the file capabilities as the
/// switches say.
pub fn own_features(detect: bool, switches: crate::files::Switches, machines: bool) -> Value {
    let value = |k: &str, v: bool| match k {
        "codes_detect_draft1" => detect,
        "files_fast_draft1" => switches.fast,
        "files_resume_draft1" => switches.resume,
        "machine_files_draft1" => machines,
        _ => v,
    };
    let features: Map<String, Value> = OWN_FEATURES.iter().map(|(k, v)| (k.to_string(), Value::Bool(value(k, *v)))).collect();
    json!({"version": 1, "features": features})
}

/// The error for a refusal in `agent.request_result`, or None for `ok`.
pub fn refusal(p: &Value, peer: &str, me: &str) -> Option<CliError> {
    Some(match p["status"].as_str().unwrap_or("") {
        "ok" => return None,
        "not_granted" => not_granted(peer, p["grant"].as_str().unwrap_or("that"), me),
        "rate_limited" => CliError::new("rate_limited", format!("{peer} is limiting requests from this device; try again later")).with("retryAfterMs", p["retryAfterMs"].as_u64().unwrap_or(0)),
        "busy" => CliError::new("rate_limited", format!("{peer} already has too many open requests from this device")).with("retryAfterMs", 0),
        "invalid" => CliError::new("usage", format!("{peer} refused the request as invalid (a field over its limit?)")),
        "unknown" => CliError::new("failed", format!("{peer} does not know that request")),
        other => CliError::new("incompatible", format!("{peer} cannot do this ({})", crate::session::printable(other, 32))),
    })
}

pub fn not_granted(phone: &str, grant: &str, me: &str) -> CliError {
    CliError::new(
        "not_granted",
        format!("{phone} has not allowed \"{}\" for this device. Turn it on in Bridgey there: Devices, {me}, Permissions (or ask with: bridgey grants request {grant}).", grant_title(grant)),
    )
    .with("feature", grant)
}

/// One daemon per profile: an exclusive lock on `run/daemon.lock`, held for the process's life.
fn acquire_lock(paths: &Paths) -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let path = paths.run.join("daemon.lock");
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("another bridgey daemon is already running for this profile".into());
    }
    Ok(file)
}

/// The refusal when a peer's map has no agent devices: a device paired over the tailnet keeps this install
/// restricted (not granted) until someone trusts it there; anything else runs an older Bridgey.
pub fn no_agent_devices(peer: &Peer) -> CliError {
    if peer.platform == "tailnet" {
        CliError::new(
            "not_granted",
            format!("{} keeps this install restricted (paired over your tailnet): nothing is allowed until someone chooses \"Trust as my device\" there", peer.name),
        )
    } else {
        CliError::new("incompatible", format!("The Bridgey on {} is too old to work with the bridgey command; update it there", peer.name))
    }
}

#[cfg(test)]
mod no_agent_devices_tests {
    use super::*;

    #[test]
    fn a_tailnet_peer_is_not_granted_and_an_old_phone_is_incompatible() {
        let mac = Peer { name: "Mac".into(), platform: "tailnet".into(), ..Default::default() };
        let e = no_agent_devices(&mac);
        assert_eq!(e.code, "not_granted");
        assert!(e.message.contains("Trust as my device"));
        let phone = Peer { name: "Phone".into(), platform: "phone".into(), ..Default::default() };
        assert_eq!(no_agent_devices(&phone).code, "incompatible");
    }
}
