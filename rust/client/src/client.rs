//! The session client a new platform runs: it listens on the Bridgey port, finds devices, pairs with
//! protocol 2, reconnects to trusted devices, keeps one session per device, and reports what happens as
//! events. The rules are the apps' (docs/protocol.md, docs/reconnect-reliability.md); the values are in one
//! place below.

use crate::events::{Event, EventQueue, Next, SendStatus};
use crate::fast;
use crate::features::FeatureMap;
use crate::guest;
use crate::resume;
use crate::session::{self, Admission, Authenticated, Handle, Local, Offer, OutgoingFile, Role};
use crate::trust::{Identity, KnownAddress, Storage, TrustStore, TrustedDevice};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Notify};

/// Bridgey's port, unchanged from upstream.
pub const DEFAULT_PORT: u16 = 42_458;
/// Delays between reconnect attempts after a drop; the last repeats for the rest of the fast phase (Reconnect.kt).
const FAST_DELAYS: [u64; 5] = [2, 5, 15, 30, 60];
const FAST_PHASE: Duration = Duration::from_secs(3_600);
const SLOW_DELAY: Duration = Duration::from_secs(600);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// A live session silent this long loses to a new one for the same device, whichever side dialled.
const STALE_SESSION: Duration = Duration::from_secs(15);
/// Waiting for the other end's Allow pairing: a new dial every 3 s for two minutes.
const ALLOW_RETRY: Duration = Duration::from_secs(3);
const ALLOW_WAIT: Duration = Duration::from_secs(120);
/// Allow pairing lasts two minutes by default and never more than ten.
pub const ALLOW_DEFAULT: Duration = Duration::from_secs(120);
const ALLOW_MAX: Duration = Duration::from_secs(600);
/// Committed offers answered from devices this end does not trust: at most three a minute.
const OFFERS_PER_MINUTE: usize = 3;
/// A "wants to pair" card at most this often per device.
const REQUEST_SPACING: Duration = Duration::from_secs(10);
/// Senders give up on an acknowledgement after this long rather than show "sending" forever.
const ACK_TIMEOUT: Duration = Duration::from_secs(10);
const PING_TIMEOUT: Duration = Duration::from_secs(5);
/// Quick actions (links) are "not confirmed" after eight seconds (docs/protocol.md "Quick actions").
const QUICK_TIMEOUT: Duration = Duration::from_secs(8);
/// Connections that have not authenticated yet, at once.
const MAX_PENDING: usize = 16;
/// Connect away from home's feature key (docs/protocol.md "Connect anywhere").
pub const CONNECT_FEATURE: &str = "connect_draft1";

/// `connect.setup.ack`: informational, the sender holds the new pair secret. Receivers read nothing from it.
pub(crate) fn connect_setup_ack_payload() -> String {
    json!({"version": 1}).to_string()
}

pub struct Config {
    pub device_name: String,
    /// `windows`, `linux`, `ios`: the DNS-SD `platform` value.
    pub platform: String,
    /// 0 picks a free port (tests); the apps use 42458.
    pub port: u16,
    pub listen: bool,
    pub discovery: bool,
    pub event_capacity: usize,
    /// This device's switches for devices that have none of their own.
    pub defaults: FeatureMap,
    /// Where received files are saved. None refuses files (`files.rejected`), whatever the switches say.
    pub receive_dir: Option<PathBuf>,
    /// Connect only to devices named with `connect` (a share extension), instead of keeping every trusted device
    /// connected.
    pub manual_connect: bool,
    /// Binary file frames (files_fast_draft1) with devices that show them.
    pub fast_transfers: bool,
    /// Resume interrupted files from their last verified chunk (files_resume_draft1) with devices that show it.
    pub file_resume: bool,
    /// Single files up to 256 GiB instead of 10 GiB (files_large_draft1) with devices that show it.
    pub large_files: bool,
    /// Up to 4 single files at once (files_parallel_draft1) with devices that show it.
    pub parallel_files: bool,
    /// Files and folders a dropped connection or a restart interrupted go on by themselves when the device is back
    /// (sends.rs). Off, an interrupted file fails with `interrupted`, and an interrupted folder waits for a retry.
    pub auto_resume: bool,
    /// Accounts and Continue with Tailscale, as the edition has them. Only the tests of accounts set it themselves.
    pub accounts: bool,
}

impl Config {
    pub fn new(device_name: &str, platform: &str) -> Config {
        let mut defaults = FeatureMap::all_off();
        defaults.set("clipboard", true);
        defaults.set("ping", true);
        Config {
            device_name: device_name.into(),
            platform: platform.into(),
            port: DEFAULT_PORT,
            listen: true,
            discovery: true,
            event_capacity: 1024,
            defaults,
            receive_dir: None,
            manual_connect: false,
            fast_transfers: true,
            file_resume: true,
            large_files: true,
            parallel_files: true,
            auto_resume: true,
            accounts: bridgey_connect_proto::account::ENABLED,
        }
    }
}

/// What an acknowledgement is waited for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Clipboard,
    Ping,
    Link,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ClientError {
    InvalidArgument(&'static str),
    NotConnected,
    FeatureOff,
    TooLarge,
    UnknownDevice,
    Stopped,
    Storage(String),
    Io(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            ClientError::InvalidArgument(w) => write!(f, "invalid argument: {w}"),
            ClientError::NotConnected => f.write_str("not connected"),
            ClientError::FeatureOff => f.write_str("feature off on one of the devices"),
            ClientError::TooLarge => f.write_str("too large"),
            ClientError::UnknownDevice => f.write_str("unknown device"),
            ClientError::Stopped => f.write_str("stopped"),
            ClientError::Storage(e) => write!(f, "storage: {e}"),
            ClientError::Io(e) => write!(f, "{e}"),
        }
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The same host whatever form the address came in (an IPv4-mapped IPv6 address is its IPv4 address).
fn same_host(a: IpAddr, b: IpAddr) -> bool {
    let canon = |ip: IpAddr| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    };
    canon(a) == canon(b)
}

fn host_text(ip: IpAddr) -> String {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(|v4| v4.to_string()).unwrap_or_else(|| v6.to_string()),
        IpAddr::V4(v4) => v4.to_string(),
    }
}

struct Live {
    handle: Handle,
    device_id: Option<String>,
    dialled: bool,
    authenticated: bool,
    code_shown: bool,
    replaced: bool,
    /// The person's pairing this session belongs to.
    attempt: Option<u64>,
    /// The person confirmed the code as a guest link, for this many seconds.
    guest: Option<u64>,
    watch: Option<mpsc::UnboundedSender<Outcome>>,
    /// The other end's address and this one's, once authenticated.
    addresses: Option<(SocketAddr, Option<SocketAddr>)>,
}

#[derive(Debug)]
enum Outcome {
    Authenticated,
    Closed { reason: String, answered: bool },
}

struct Attempt {
    id: u64,
    expected: Option<String>,
    name: String,
    addrs: Vec<SocketAddr>,
    session: Option<u64>,
    /// An offer from the device being paired with that this end answered instead (crossed pairing).
    adopted: Option<u64>,
    cancelled: bool,
    wake: Arc<Notify>,
}

struct Discovered {
    device_id: Option<String>,
    name: String,
    platform: Option<String>,
    addrs: Vec<SocketAddr>,
}

#[derive(Default)]
struct State {
    sessions: HashMap<u64, Live>,
    connected: HashMap<String, u64>,
    armed_until: Option<Instant>,
    pairing: Option<Attempt>,
    /// The session with a first pairing in progress that this end answered.
    incoming_pairing: Option<u64>,
    offers: VecDeque<Instant>,
    requests: HashMap<String, Instant>,
    discovered: HashMap<String, Discovered>,
    remote: HashMap<String, FeatureMap>,
    /// Waiting for an answer, by message ID (clipboard, ping) or request ID (links).
    pending: HashMap<String, (u64, String, Pending)>,
    loops: HashMap<String, Arc<Notify>>,
    /// Transfers in either direction and the device each is with, for cancelling.
    transfers: HashMap<u64, String>,
    /// With manual_connect: the devices the host asked to connect to.
    wanted: HashSet<String>,
    /// Each device's files waiting to be hashed, in the order they were sent.
    hashing: HashMap<String, mpsc::UnboundedSender<HashJob>>,
    /// Files sent but not handed to a session yet (still hashing or waiting to be).
    unhanded: HashSet<u64>,
    /// Each connected device's battery, as it last said.
    battery: HashMap<String, (u8, bool)>,
    /// Connected devices that said they are ringing.
    ringing: HashSet<String>,
    /// presence.state per device: the session it went on, the last sequence, when and what was sent.
    presence: HashMap<String, (u64, u64, Instant, crate::notifications::Presence)>,
    /// When a link was last opened right away, per device (at most one every 3 seconds).
    opened_links: HashMap<String, Instant>,
    /// The last media.state sent to each device and when.
    media_sent: HashMap<String, (String, Instant)>,
    /// Devices kept off (`hold`): no session with them, whichever end dials.
    held: HashSet<String>,
    /// The invite made or being joined here, at most one.
    invite: Option<crate::invite::Pending>,
    /// Guests in their grace period: a file already moving may finish.
    guests_ending: HashSet<String>,
}

/// A file to hash before it is offered.
struct HashJob {
    transfer: u64,
    path: PathBuf,
    name: String,
    mime: String,
    /// Its size when it was queued: a file whose size changes before or while it is hashed is still being written.
    size: u64,
}

/// Connect away from home: the core's node while the setting is on, and what it reports.
#[derive(Default)]
struct Connect {
    /// The control service in use, which an invite must name.
    control_url: Option<String>,
    node: Option<Arc<bridgey_connect::node::Node>>,
    /// off, disabled (no control service: learned addresses only), connecting, unreachable, online.
    presence: String,
    /// Paired devices the control service says are online.
    online: Vec<String>,
    /// connect.setup contributions this end sent and has not had answered, per device.
    contributions: HashMap<String, [u8; 32]>,
    /// Sessions running on a tunnel: session to tunnel ID.
    tunnels: HashMap<u64, String>,
    /// The node's last timing steps (race, dial, tunnel), for diagnostics.
    trace: std::collections::VecDeque<String>,
}

pub(crate) struct Inner {
    local: Local,
    platform: String,
    port: AtomicU64,
    pub(crate) storage: Arc<dyn Storage>,
    defaults: RwLock<FeatureMap>,
    receive_dir: RwLock<Option<PathBuf>>,
    pub(crate) manual: bool,
    fast_transfers: AtomicBool,
    /// files_resume_draft1: the switch, and the partials kept for a later attempt (their records in `storage`).
    file_resume: AtomicBool,
    pub(crate) resume: Mutex<resume::Store>,
    /// files_large_draft1: the switch (a capability, on unless a test turns it off).
    large_files: AtomicBool,
    /// files_parallel_draft1: the switch (a capability, on unless a test turns it off).
    parallel_files: AtomicBool,
    pub(crate) auto_resume: AtomicBool,
    pub(crate) host_keeps_files: AtomicBool,
    /// What this device was sending, for after an interruption (sends.rs).
    pub(crate) sends: Mutex<crate::sends::Sends>,
    /// Tests only: the size of the chunks sent (0: the protocol's).
    chunk_size: AtomicUsize,
    /// Tests only: senders stop after this many bytes of a file (0: never).
    send_limit: AtomicU64,
    /// Tests only: the files_resume_draft1 answer window, wait interval and held-back re-read (None: the protocol's).
    resume_timing: Mutex<Option<(Duration, Duration, Duration)>>,
    /// Tests only: when a folder is offered again to a busy device (the first wait, the longest).
    busy_retry: Mutex<Option<(Duration, Duration)>>,
    /// Tests only: every folder offered here is refused as `busy`, as an Android phone or a Mac may do.
    pub(crate) folders_busy: AtomicBool,
    /// This device's battery, sent to devices that show Battery.
    battery: Mutex<Option<(u8, bool)>>,
    pub(crate) trust: Mutex<TrustStore>,
    /// What each guest has used of its limits, and the clock guests end by (guest.rs).
    guests: Mutex<HashMap<String, guest::Usage>>,
    guest_clock: Mutex<guest::Clock>,
    state: Mutex<State>,
    /// The person's own list of devices (account.rs).
    pub(crate) account: crate::account::State,
    events: EventQueue,
    ids: AtomicU64,
    pub(crate) stopped: AtomicBool,
    /// Codes from messages, and Also read codes in email (both off by default).
    codes: Mutex<(bool, bool)>,
    /// This device's activity, for presence.state.
    activity: Mutex<crate::notifications::Presence>,
    /// Open links from other devices right away (on by default, as the Mac).
    links_open: AtomicBool,
    /// This device's player, as media.state (None: no player).
    media: Mutex<Option<String>>,
    connect: Mutex<Connect>,
    /// Tests only: off stops local network connections, so a session can only come up over a tunnel.
    lan: AtomicBool,
    pub(crate) rt: tokio::runtime::Handle,
    pub(crate) me: Weak<Inner>,
    #[cfg(feature = "mdns")]
    discovery: Mutex<Option<crate::discovery::Discovery>>,
    /// The phone's own features (phone.rs), each area's state.
    pub(crate) phone: crate::phone::State,
    /// Tests and the scripted peer: phone requests from the other device are answered as a phone would.
    pub(crate) simulating: AtomicBool,
    /// This device shows other devices' players and has none to offer (media.rs).
    pub(crate) media_viewer: AtomicBool,
    /// The only features this client offers (`set_features_only`); None: whatever the switches say.
    only: RwLock<Option<HashSet<String>>>,
    /// Tests only: this end takes no notice of being a guest, as a hostile or broken device would.
    ignores_guest: AtomicBool,
}

pub struct Client {
    inner: Arc<Inner>,
    runtime: Mutex<Option<tokio::runtime::Runtime>>,
}

impl Client {
    /// Loads (or creates) the identity, loads the trusted devices, binds the port, starts discovery and
    /// reconnects to every trusted device.
    pub fn start(config: Config, storage: Arc<dyn Storage>) -> Result<Client, ClientError> {
        let identity = Identity::load_or_create(storage.as_ref()).map_err(ClientError::Storage)?;
        // Guests whose time ran out while Bridgey was off are deleted here, before anything can connect.
        let trust = TrustStore::load(storage.as_ref(), now_ms()).map_err(ClientError::Storage)?;
        let seen = trust.all().iter().filter_map(|d| d.guest_seen_at).max().unwrap_or(0);
        let name = session::sanitized_name(Some(&config.device_name));
        let platform: String = config.platform.chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-').take(16).collect();
        if platform.is_empty() {
            return Err(ClientError::InvalidArgument("platform"));
        }
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("bridgey-client").enable_all().build().map_err(|e| ClientError::Io(e.to_string()))?;
        let inner = Arc::new_cyclic(|me| Inner {
            local: Local { device_id: identity.device_id.clone(), name: RwLock::new(name), identity: identity.key, identity_public: identity.public },
            platform,
            port: AtomicU64::new(0),
            storage,
            defaults: RwLock::new(config.defaults.clone()),
            receive_dir: RwLock::new(config.receive_dir.clone()),
            manual: config.manual_connect,
            fast_transfers: AtomicBool::new(config.fast_transfers),
            file_resume: AtomicBool::new(config.file_resume),
            resume: Mutex::new(resume::Store::default()),
            large_files: AtomicBool::new(config.large_files),
            parallel_files: AtomicBool::new(config.parallel_files),
            auto_resume: AtomicBool::new(config.auto_resume),
            host_keeps_files: AtomicBool::new(false),
            sends: Mutex::new(Default::default()),
            chunk_size: AtomicUsize::new(0),
            send_limit: AtomicU64::new(0),
            resume_timing: Mutex::new(None),
            busy_retry: Mutex::new(None),
            folders_busy: AtomicBool::new(false),
            battery: Mutex::new(None),
            trust: Mutex::new(trust),
            guests: Mutex::new(HashMap::new()),
            guest_clock: Mutex::new(guest::Clock::new(now_ms(), guest::counter_ms(), seen)),
            state: Mutex::new(State::default()),
            account: crate::account::State::new(config.accounts),
            events: EventQueue::new(config.event_capacity),
            ids: AtomicU64::new(1),
            stopped: AtomicBool::new(false),
            codes: Mutex::new((false, false)),
            activity: Mutex::new(crate::notifications::Presence::Unknown),
            links_open: AtomicBool::new(true),
            media: Mutex::new(None),
            connect: Mutex::new(Connect { presence: "off".into(), ..Default::default() }),
            lan: AtomicBool::new(true),
            rt: runtime.handle().clone(),
            me: me.clone(),
            #[cfg(feature = "mdns")]
            discovery: Mutex::new(None),
            phone: Default::default(),
            simulating: AtomicBool::new(false),
            media_viewer: AtomicBool::new(false),
            only: RwLock::new(None),
            ignores_guest: AtomicBool::new(false),
        });
        if config.listen {
            let listener = runtime.block_on(bind(config.port)).map_err(|e| ClientError::Io(format!("port {}: {e}", config.port)))?;
            inner.port.store(u64::from(listener.0.local_addr().map(|a| a.port()).unwrap_or(config.port)), Ordering::Relaxed);
            for l in [Some(listener.0), listener.1].into_iter().flatten() {
                let me = inner.clone();
                runtime.spawn(async move { me.accept_loop(l).await });
            }
        }
        #[cfg(feature = "mdns")]
        if config.discovery {
            let port = inner.port() ;
            match crate::discovery::Discovery::start(Arc::downgrade(&inner), &inner.local.device_id, &inner.local.name(), &inner.platform, port, config.listen) {
                Ok(d) => *inner.discovery.lock().unwrap() = Some(d),
                Err(e) => inner.emit(Event::Error { text: format!("discovery: {e}") }),
            }
        }
        inner.load_partials();
        inner.sends_load();
        crate::phone_files::load(&inner);
        inner.account_start();
        let trusted: Vec<String> = inner.trust.lock().unwrap().all().iter().map(|d| d.device_id.clone()).collect();
        for id in trusted {
            inner.ensure_loop(&id);
        }
        {
            let me = Arc::downgrade(&inner);
            runtime.spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let Some(inner) = me.upgrade() else { return };
                    inner.guest_tick();
                    // The presence keepalive, even when the host stops sampling.
                    // What waited 24 hours to go on ends here.
                    inner.sends_expire();
                    crate::phone_files::expire(&inner);
                    let connected: Vec<String> = inner.state.lock().unwrap().connected.keys().cloned().collect();
                    for id in connected {
                        inner.send_presence(&id, false);
                        inner.send_media_state(&id, false);
                    }
                }
            });
        }
        Ok(Client { inner, runtime: Mutex::new(Some(runtime)) })
    }

    pub(crate) fn inner(&self) -> &Inner {
        &self.inner
    }

    pub fn device_id(&self) -> &str {
        &self.inner.local.device_id
    }

    pub fn port(&self) -> u16 {
        self.inner.port()
    }

    pub fn next_event(&self, timeout: Duration) -> Next {
        self.inner.events.next(timeout)
    }

    /// Stops listening, discovery and every session, and wakes every `next_event`.
    pub fn stop(&self) {
        if self.inner.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(feature = "mdns")]
        if let Some(d) = self.inner.discovery.lock().unwrap().take() {
            d.stop();
        }
        // Connect away from home: the node releases its relay allocation. No state event: the queue closes next.
        self.inner.shutdown_connect();
        self.inner.events.close();
        let sessions: Vec<Handle> = self.inner.state.lock().unwrap().sessions.values().map(|l| l.handle.clone()).collect();
        let waiting = !sessions.is_empty();
        for h in sessions {
            h.close("stopped");
        }
        // Each session deletes its partial files as it ends. Shutting the runtime down drops a session task that has not
        // got to its close yet, which left a partial file behind (seen on the Windows runner), so give them a moment.
        if waiting {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < deadline && !self.inner.state.lock().unwrap().sessions.is_empty() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        self.inner.sends_save();
        if let Some(rt) = self.runtime.lock().unwrap().take() {
            rt.shutdown_timeout(Duration::from_millis(500));
        }
    }

    pub fn set_device_name(&self, name: &str) -> Result<(), ClientError> {
        let name = session::sanitized_name(Some(name));
        *self.inner.local.name.write().unwrap() = name.clone();
        #[cfg(feature = "mdns")]
        if let Some(d) = self.inner.discovery.lock().unwrap().as_mut() {
            d.rename(&name);
        }
        Ok(())
    }

    /// Lets another device pair with this one for `duration` (zero turns it off). A pairing screen being open
    /// counts as allowing pairing, so hosts call this when it opens and closes.
    pub fn allow_pairing(&self, duration: Duration) {
        let mut st = self.inner.state.lock().unwrap();
        st.armed_until = if duration.is_zero() { None } else { Some(Instant::now() + duration.min(ALLOW_MAX)) };
    }

    /// Pairs with a device: its discovered ID and addresses, or an address typed in. Returns the pairing ID
    /// that events carry and that `confirm_pairing` and `cancel_pairing` take.
    pub fn pair(&self, device_id: Option<&str>, host: Option<&str>, port: u16) -> Result<u64, ClientError> {
        self.inner.check()?;
        let expected = device_id.filter(|d| crate::crypto::is_uuid(d)).map(|d| d.to_ascii_lowercase());
        if expected.as_deref() == Some(self.inner.local.device_id.as_str()) {
            return Err(ClientError::InvalidArgument("that is this device"));
        }
        let mut addrs: Vec<SocketAddr> = Vec::new();
        let mut name = String::new();
        if let Some(host) = host.filter(|h| !h.trim().is_empty()) {
            let port = if port == 0 { DEFAULT_PORT } else { port };
            let ip: IpAddr = host.trim().trim_start_matches('[').trim_end_matches(']').parse().map_err(|_| ClientError::InvalidArgument("host must be an IP address"))?;
            addrs.push(SocketAddr::new(ip, port));
            name = host.to_string();
        }
        {
            let st = self.inner.state.lock().unwrap();
            if let Some(id) = &expected {
                for d in st.discovered.values().filter(|d| d.device_id.as_deref() == Some(id.as_str())) {
                    name = d.name.clone();
                    for a in &d.addrs {
                        if !addrs.contains(a) {
                            addrs.push(*a);
                        }
                    }
                }
            }
        }
        if let Some(id) = &expected {
            if let Some(t) = self.inner.trust.lock().unwrap().get(id) {
                if name.is_empty() {
                    name = t.name.clone();
                }
                for a in &t.addresses {
                    if let Ok(ip) = a.host.parse::<IpAddr>() {
                        let s = SocketAddr::new(ip, a.port);
                        if !addrs.contains(&s) {
                            addrs.push(s);
                        }
                    }
                }
            }
        }
        if addrs.is_empty() {
            return Err(ClientError::UnknownDevice);
        }
        let id = self.inner.next_id();
        let wake = Arc::new(Notify::new());
        let previous = {
            let mut st = self.inner.state.lock().unwrap();
            st.pairing.replace(Attempt { id, expected, name: if name.is_empty() { "Bridgey device".into() } else { name }, addrs, session: None, adopted: None, cancelled: false, wake })
        };
        if let Some(p) = previous {
            self.inner.finish_attempt_quietly(p);
        }
        let me = self.inner.clone();
        self.inner.rt.spawn(async move { me.attempt_loop(id).await });
        Ok(id)
    }

    /// The person's answer to the code (true: it matches).
    pub fn confirm_pairing(&self, pairing: u64, accept: bool) -> Result<(), ClientError> {
        let handle = self.inner.pairing_session(pairing).ok_or(ClientError::UnknownDevice)?;
        handle.confirm(accept);
        Ok(())
    }

    /// The code matches, but the other device is a guest here: for `seconds` it may send files, links and text and get
    /// what this device sends it, nothing else, on this network only. The code check is the same one. The other person
    /// chooses for their own side.
    pub fn confirm_pairing_as_guest(&self, pairing: u64, seconds: u64) -> Result<(), ClientError> {
        if seconds == 0 {
            return Err(ClientError::InvalidArgument("guest time"));
        }
        // An invite is for a permanent device of one's own, and guests need the same network.
        if self.inner.state.lock().unwrap().invite.as_ref().is_some_and(|i| i.id == pairing) {
            return Err(ClientError::FeatureOff);
        }
        let handle = self.inner.pairing_session(pairing).ok_or(ClientError::UnknownDevice)?;
        if let Some(l) = self.inner.state.lock().unwrap().sessions.get_mut(&handle.session) {
            l.guest = Some(seconds);
        }
        handle.confirm(true);
        Ok(())
    }

    /// Ends a guest link now: the session closes and the record and keys are deleted here.
    pub fn end_guest(&self, device_id: &str) -> Result<(), ClientError> {
        self.inner.check()?;
        if !self.inner.trust.lock().unwrap().get(device_id).is_some_and(|d| d.guest) {
            return Err(ClientError::UnknownDevice);
        }
        self.inner.remove_guest(&device_id.to_ascii_lowercase(), false)
    }

    /// An hour more for a guest chosen on this device, at most 24 hours from now. `FeatureOff` when the other device chose.
    pub fn extend_guest(&self, device_id: &str) -> Result<(), ClientError> {
        self.inner.check()?;
        let id = device_id.to_ascii_lowercase();
        let now = self.inner.guest_now();
        {
            let mut trust = self.inner.trust.lock().unwrap();
            let d = trust.get_mut(&id).filter(|d| d.guest).ok_or(ClientError::UnknownDevice)?;
            let own = d.own_ends_at.ok_or(ClientError::FeatureOff)?;
            d.own_ends_at = Some(guest::extended(now, own));
            d.expires_at = guest::earliest(d.own_ends_at, d.peer_ends_at);
            d.guest_seen_at = Some(now);
            trust.save(self.inner.storage.as_ref()).map_err(ClientError::Storage)?;
        }
        if self.inner.state.lock().unwrap().guests_ending.remove(&id) {
            self.inner.send_policy(&id);
        }
        self.inner.send_guest_state(&id);
        self.inner.emit(Event::GuestChanged { device_id: id });
        Ok(())
    }

    /// The person's answer to `GuestFile`. `all`: also every other file from this guest until the link ends.
    pub fn answer_guest_file(&self, transfer: u64, accept: bool, all: bool) -> Result<(), ClientError> {
        self.inner.check()?;
        let device = self.inner.state.lock().unwrap().transfers.get(&transfer).cloned().ok_or(ClientError::UnknownDevice)?;
        if accept && all {
            return self.accept_all_from_guest(&device, true);
        }
        let handle = self.inner.connected_session(&device)?;
        if handle.answer_guest_file(transfer, accept) { Ok(()) } else { Err(ClientError::NotConnected) }
    }

    /// Accept every file from this guest without asking, until the link ends; the limits still hold.
    pub fn accept_all_from_guest(&self, device_id: &str, on: bool) -> Result<(), ClientError> {
        self.inner.check()?;
        let id = device_id.to_ascii_lowercase();
        if !self.inner.trust.lock().unwrap().get(&id).is_some_and(|d| d.own_ends_at.is_some()) {
            return Err(ClientError::UnknownDevice);
        }
        self.inner.guests.lock().unwrap().entry(id.clone()).or_default().accept_all = on;
        if on {
            if let Ok(handle) = self.inner.connected_session(&id) {
                handle.accept_all_from_guest();
            }
        }
        self.inner.emit(Event::GuestChanged { device_id: id });
        Ok(())
    }

    /// Sends text over a guest link: the other person reads it and copies it if they want to. The result arrives as
    /// `ClipboardSent`. `FeatureOff` when the other device is older and does not know guests: send it a file or a link.
    pub fn send_guest_text(&self, device_id: &str, text: &str) -> Result<u64, ClientError> {
        self.inner.check()?;
        if text.is_empty() {
            return Err(ClientError::InvalidArgument("empty text"));
        }
        if text.len() > guest::MAX_TEXT {
            return Err(ClientError::TooLarge);
        }
        let (handle, id) = self.inner.feature_session(device_id, guest::FEATURE)?;
        if !self.inner.trust.lock().unwrap().get(&id).is_some_and(|d| d.guest) {
            return Err(ClientError::FeatureOff);
        }
        let message_id = crate::crypto::uuid4();
        let request = self.inner.next_id();
        self.inner.state.lock().unwrap().pending.insert(message_id.clone(), (request, id, Pending::Clipboard));
        if !handle.send_encrypted(guest::TEXT, guest::text_payload(text).into_bytes(), message_id.clone()) {
            self.inner.state.lock().unwrap().pending.remove(&message_id);
            return Err(ClientError::NotConnected);
        }
        self.inner.expire(message_id, ACK_TIMEOUT);
        Ok(request)
    }

    pub fn cancel_pairing(&self, pairing: u64) -> Result<(), ClientError> {
        if self.inner.end_invite(pairing, "cancelled") {
            return Ok(());
        }
        let mut st = self.inner.state.lock().unwrap();
        if let Some(a) = st.pairing.as_mut().filter(|a| a.id == pairing) {
            a.cancelled = true;
            a.wake.notify_one();
            let sessions: Vec<u64> = [a.session, a.adopted].into_iter().flatten().collect();
            for s in sessions {
                if let Some(l) = st.sessions.get(&s).filter(|l| !l.authenticated) {
                    l.handle.close("cancelled");
                }
            }
            return Ok(());
        }
        if let Some(l) = st.sessions.get(&pairing).filter(|l| !l.authenticated) {
            l.handle.close("cancelled");
            return Ok(());
        }
        Err(ClientError::UnknownDevice)
    }

    /// Forgets a trusted device: its pin, its switches and its addresses. A new pairing is needed to connect again.
    pub fn forget(&self, device_id: &str) -> Result<(), ClientError> {
        if self.inner.trust.lock().unwrap().get(device_id).is_some_and(|d| d.guest) {
            return self.inner.remove_guest(&device_id.to_ascii_lowercase(), false);
        }
        let listed = self.inner.trust.lock().unwrap().get(device_id).is_some_and(|d| d.account.is_some());
        self.inner.remove_device(device_id, "forgotten")?;
        if listed {
            // On this device alone: the list would bring it back otherwise.
            self.inner.account_run(&json!({"op": "forget", "deviceId": device_id}));
        }
        Ok(())
    }

    /// Sends text to a connected device's clipboard. The result arrives as `ClipboardSent` with the request ID.
    pub fn send_clipboard(&self, device_id: &str, text: &str) -> Result<u64, ClientError> {
        self.inner.check()?;
        if text.is_empty() {
            return Err(ClientError::InvalidArgument("empty text"));
        }
        if text.len() > session::CLIPBOARD_MAX {
            return Err(ClientError::TooLarge);
        }
        let (handle, id) = self.inner.feature_session(device_id, "clipboard")?;
        let message_id = crate::crypto::uuid4();
        let request = self.inner.next_id();
        self.inner.state.lock().unwrap().pending.insert(message_id.clone(), (request, id.clone(), Pending::Clipboard));
        if !handle.send_clipboard(text.to_string(), message_id.clone()) {
            self.inner.state.lock().unwrap().pending.remove(&message_id);
            return Err(ClientError::NotConnected);
        }
        self.inner.expire(message_id, ACK_TIMEOUT);
        Ok(request)
    }

    /// One short sound on the other device (`ping.v1`); the result arrives as `PingResult`.
    pub fn ping(&self, device_id: &str) -> Result<u64, ClientError> {
        self.inner.check()?;
        let (handle, id) = self.inner.feature_session(device_id, "ping")?;
        let message_id = crate::crypto::uuid4();
        let request = self.inner.next_id();
        self.inner.state.lock().unwrap().pending.insert(message_id.clone(), (request, id, Pending::Ping));
        if !handle.ping(message_id.clone()) {
            self.inner.state.lock().unwrap().pending.remove(&message_id);
            return Err(ClientError::NotConnected);
        }
        self.inner.expire(message_id, PING_TIMEOUT);
        Ok(request)
    }

    /// The largest single file `device_id` takes now: 256 GiB while both ends show `files_large_draft1`, else 10 GiB.
    /// Apps say it when a file is too large ("Bridgey sends files up to 10 GB").
    pub fn file_limit(&self, device_id: &str) -> u64 {
        self.inner.file_limit(&device_id.to_ascii_lowercase())
    }

    /// Sends a file to a connected device: hashed first, then offered, then sent in chunks once accepted. Files to
    /// one device are offered in order, up to 4 at once with a device that shows files_parallel_draft1. The result arrives as `FileDone` or `FileFailed` with the returned
    /// transfer ID, with `FileProgress` meanwhile. `name` defaults to the file's own name and `mime` to one from it.
    /// A file over the device's limit (`file_limit`) is refused at once with `TooLarge`, before anything reads it.
    pub fn send_file(&self, device_id: &str, path: &Path, name: Option<&str>, mime: Option<&str>) -> Result<u64, ClientError> {
        self.inner.check()?;
        let meta = std::fs::metadata(path).map_err(|e| ClientError::InvalidArgument(if e.kind() == std::io::ErrorKind::NotFound { "no such file" } else { "unreadable file" }))?;
        if !meta.is_file() {
            return Err(ClientError::InvalidArgument("not a file"));
        }
        if meta.len() > crate::transfer::MAX_FILE_LARGE {
            return Err(ClientError::TooLarge);
        }
        let (_, id) = self.inner.feature_session(device_id, "files")?;
        if meta.len() > self.inner.file_limit(&id) {
            return Err(ClientError::TooLarge);
        }
        let own = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = crate::transfer::safe_name(name.filter(|n| !n.trim().is_empty()).unwrap_or(&own));
        let mime = mime.filter(|m| !m.is_empty() && m.len() <= 128).map(str::to_string).unwrap_or_else(|| crate::transfer::mime_for(&name).to_string());
        let transfer = self.inner.next_id();
        self.inner.sends_track(transfer, &id, path, &name, &mime, meta.len());
        self.inner.queue_hash(&id, transfer, path.to_path_buf(), name, mime, meta.len());
        Ok(transfer)
    }

    /// Retry for a file that waits to go on (`FileFailed` with `waiting`): it goes now, when its device is connected.
    pub fn retry_file(&self, transfer: u64) -> Result<(), ClientError> {
        self.inner.check()?;
        self.inner.sends_retry(transfer)
    }

    /// Whether interrupted files and folders go on by themselves when their device is back (on by default).
    /// Interrupted single files fail with `interrupted` for the host, which keeps a list of its own (iOS, whose app is
    /// suspended); folders still go on by themselves. Two lists would send a file twice.
    pub fn set_host_keeps_files(&self, on: bool) {
        self.inner.host_keeps_files.store(on, Ordering::Relaxed);
        if on {
            self.inner.sends_stop_waiting();
        }
    }

    pub fn set_auto_resume(&self, on: bool) {
        if self.inner.auto_resume.swap(on, Ordering::Relaxed) && !on {
            self.inner.sends_stop_waiting();
        }
    }

    /// Stops a transfer in either direction; the other device is told. `FileFailed` follows with `cancelled`.
    pub fn cancel_file(&self, transfer: u64) -> Result<(), ClientError> {
        self.inner.check()?;
        // Waiting to go on: it leaves the list, and the other device drops what it kept.
        if self.inner.sends_cancel(transfer) {
            return Ok(());
        }
        let device = {
            let mut st = self.inner.state.lock().unwrap();
            let device = st.transfers.get(&transfer).cloned().ok_or(ClientError::UnknownDevice)?;
            // Not with a session yet: it ends here.
            if st.unhanded.remove(&transfer) {
                st.transfers.remove(&transfer);
                drop(st);
                self.inner.send_failed(transfer, device, String::new(), "cancelled");
                return Ok(());
            }
            device
        };
        let handle = {
            let st = self.inner.state.lock().unwrap();
            st.connected.get(&device).and_then(|s| st.sessions.get(s)).map(|l| l.handle.clone())
        };
        match handle {
            Some(h) if h.cancel_file(transfer) => Ok(()),
            _ => {
                // Still hashing (no session has it yet), or the session ended: it fails here.
                let removed = self.inner.state.lock().unwrap().transfers.remove(&transfer);
                if removed.is_some() {
                    self.inner.send_failed(transfer, device, String::new(), "cancelled");
                }
                Ok(())
            }
        }
    }

    /// Sends a link (http or https) to a connected device with Links on at both ends. It is queued there for the
    /// person to open; a Mac with "Open links from other devices right away" opens it. The result arrives as
    /// `LinkSent` with the returned request ID.
    pub fn send_link(&self, device_id: &str, url: &str) -> Result<u64, ClientError> {
        self.inner.check()?;
        let url = url.trim();
        if !crate::transfer::valid_link(url) {
            return Err(ClientError::InvalidArgument("not an http or https link"));
        }
        let (handle, id) = self.inner.feature_session(device_id, "links")?;
        // A Mac that shows links_open_draft1 understands "open" (Send to device); others queue an "offer".
        let open = self.inner.state.lock().unwrap().remote.get(&id).is_some_and(|r| r.get("links_open_draft1"));
        let request_id = crate::crypto::uuid4();
        let request = self.inner.next_id();
        self.inner.state.lock().unwrap().pending.insert(request_id.clone(), (request, id, Pending::Link));
        if !handle.send_link(url.to_string(), request_id.clone(), open) {
            self.inner.state.lock().unwrap().pending.remove(&request_id);
            return Err(ClientError::NotConnected);
        }
        self.inner.expire(request_id, QUICK_TIMEOUT);
        Ok(request)
    }

    /// Connects to a trusted device now and keeps it connected (needed with `manual_connect`; elsewhere it retries
    /// at once, like a network change).
    pub fn connect(&self, device_id: &str) -> Result<(), ClientError> {
        self.inner.check()?;
        let id = device_id.to_ascii_lowercase();
        if self.inner.trust.lock().unwrap().get(&id).is_none() {
            return Err(ClientError::UnknownDevice);
        }
        self.inner.state.lock().unwrap().wanted.insert(id.clone());
        self.inner.ensure_loop(&id);
        Ok(())
    }

    /// Keeps a trusted device off (`on`) until it is let go: its session closes, this end stops dialling it and a session
    /// it starts is refused. For Disconnect, and while another process of this device holds the session (iOS's broadcast
    /// extension). In memory only, so a host that keeps it across starts says it again right after `start`.
    pub fn hold(&self, device_id: &str, on: bool) -> Result<(), ClientError> {
        self.inner.check()?;
        let id = device_id.to_ascii_lowercase();
        if self.inner.trust.lock().unwrap().get(&id).is_none() {
            return Err(ClientError::UnknownDevice);
        }
        let (sessions, wake) = {
            let mut st = self.inner.state.lock().unwrap();
            let changed = if on { st.held.insert(id.clone()) } else { st.held.remove(&id) };
            if !changed {
                return Ok(());
            }
            let sessions: Vec<Handle> = if on { st.sessions.values().filter(|l| l.device_id.as_deref() == Some(id.as_str())).map(|l| l.handle.clone()).collect() } else { vec![] };
            (sessions, st.loops.get(&id).cloned())
        };
        for s in sessions {
            s.close("held");
        }
        if on {
            if let Some(n) = wake {
                n.notify_one();
            }
        } else {
            self.inner.ensure_loop(&id);
        }
        if self.inner.connect.lock().unwrap().node.is_some() {
            self.inner.sync_peers();
        }
        Ok(())
    }

    /// Offers only these feature keys, whatever the switches say; None lifts it. A broadcast extension's session shares the
    /// screen and nothing else.
    pub fn set_features_only(&self, keys: Option<&[&str]>) {
        *self.inner.only.write().unwrap() = keys.map(|k| k.iter().map(|k| k.to_string()).collect());
        let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
        for id in connected {
            self.inner.send_policy(&id);
            self.inner.phone_features_changed(&id);
        }
    }

    /// This device shows and controls other devices' players and offers none of its own (iOS): with Media on it never shows
    /// `media_peers_draft1`, sends no `media.state` and refuses media commands (media.rs). Off by default.
    pub fn set_media_viewer(&self, on: bool) {
        self.inner.media_viewer.store(on, Ordering::Relaxed);
        let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
        for id in connected {
            self.inner.send_policy(&id);
        }
    }

    /// Where received files go from now on; None refuses files.
    pub fn set_receive_dir(&self, dir: Option<&Path>) {
        *self.inner.receive_dir.write().unwrap() = dir.map(Path::to_path_buf);
    }

    /// Turns one of this device's switches on or off, for one trusted device or (without one) as the default.
    /// Connected devices get the new map at once.
    pub fn set_feature(&self, device_id: Option<&str>, key: &str, on: bool) -> Result<(), ClientError> {
        if device_id.is_some_and(|id| self.inner.trust.lock().unwrap().get(id).is_some_and(|d| d.by_invite() && d.platform.as_deref() == Some("cli"))) {
            // A server gets nothing here, whoever invited it.
            return Err(ClientError::FeatureOff);
        }
        if key.is_empty() || key.len() > 64 || !key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
            return Err(ClientError::InvalidArgument("feature key"));
        }
        let targets: Vec<String> = match device_id {
            Some(id) => {
                let mut trust = self.inner.trust.lock().unwrap();
                let d = trust.get_mut(id).ok_or(ClientError::UnknownDevice)?;
                // A guest has the guest list and no switches.
                if d.guest {
                    return Err(ClientError::FeatureOff);
                }
                d.features.insert(key.into(), on);
                let id = d.device_id.clone();
                trust.save(self.inner.storage.as_ref()).map_err(ClientError::Storage)?;
                vec![id]
            }
            None => {
                self.inner.defaults.write().unwrap().set(key, on);
                self.inner.state.lock().unwrap().connected.keys().cloned().collect()
            }
        };
        for id in targets {
            self.inner.send_policy(&id);
            self.inner.phone_features_changed(&id);
        }
        Ok(())
    }

    /// A device found by the host's own discovery (Bonjour on iOS, or an address the person typed).
    pub fn add_discovered(&self, device_id: Option<&str>, name: &str, platform: Option<&str>, host: &str, port: u16) -> Result<(), ClientError> {
        let ip: IpAddr = host.trim().parse().map_err(|_| ClientError::InvalidArgument("host must be an IP address"))?;
        let port = if port == 0 { DEFAULT_PORT } else { port };
        let key = format!("host:{}", SocketAddr::new(ip, port));
        self.inner.discovered(key, device_id.map(str::to_string), name.to_string(), platform.map(str::to_string), vec![SocketAddr::new(ip, port)]);
        Ok(())
    }

    /// A device the host found itself has gone (its Bonjour service was removed).
    pub fn remove_discovered(&self, host: &str, port: u16) -> Result<(), ClientError> {
        let ip: IpAddr = host.trim().parse().map_err(|_| ClientError::InvalidArgument("host must be an IP address"))?;
        let port = if port == 0 { DEFAULT_PORT } else { port };
        self.inner.lost(&format!("host:{}", SocketAddr::new(ip, port)));
        Ok(())
    }

    /// This device's battery (None: no battery). Sent at once to connected devices that show Battery, and to each
    /// device when it connects.
    pub fn set_battery(&self, battery: Option<(u8, bool)>) {
        let battery = battery.map(|(level, charging)| (level.min(100), charging));
        let changed = {
            let mut b = self.inner.battery.lock().unwrap();
            let changed = *b != battery;
            *b = battery;
            changed
        };
        if changed {
            let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
            for id in connected {
                self.inner.send_battery(&id);
            }
        }
    }

    /// Rings a connected device until someone stops it (`ring`), or stops it. Its answer arrives as `FindState`.
    pub fn find(&self, device_id: &str, ring: bool) -> Result<(), ClientError> {
        self.inner.check()?;
        let handle = if ring { self.inner.feature_session(device_id, "find_device")?.0 } else { self.inner.connected_session(device_id)? };
        let kind = if ring { "find.start" } else { "find.stop" };
        if handle.send_encrypted(kind, session::find_payload().into_bytes(), crate::crypto::uuid4()) {
            Ok(())
        } else {
            Err(ClientError::NotConnected)
        }
    }

    /// This device stopped ringing (the person pressed Stop): the device that rang it is told.
    pub fn find_stopped(&self, device_id: &str) -> Result<(), ClientError> {
        let handle = self.inner.connected_session(device_id)?;
        if handle.send_encrypted("find.stopped", session::find_payload().into_bytes(), crate::crypto::uuid4()) {
            Ok(())
        } else {
            Err(ClientError::NotConnected)
        }
    }

    /// Binary file frames with devices that show them (on by default). Off sends 24 KiB JSON chunks.
    pub fn set_fast_transfers(&self, on: bool) {
        self.inner.fast_transfers.store(on, Ordering::Relaxed);
        let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
        for id in connected {
            self.inner.send_policy(&id);
        }
    }

    /// Resume interrupted files with devices that show it (on by default). Off: an interrupted file starts again from
    /// byte zero, and partial files are not kept.
    pub fn set_file_resume(&self, on: bool) {
        self.inner.file_resume.store(on, Ordering::Relaxed);
        let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
        for id in connected {
            self.inner.send_policy(&id);
        }
    }

    /// Single files up to 256 GiB with devices that show files_large_draft1 (on by default). Off keeps every device to
    /// 10 GiB, as a build without it.
    pub fn set_large_files(&self, on: bool) {
        self.inner.large_files.store(on, Ordering::Relaxed);
        let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
        for id in connected {
            self.inner.send_policy(&id);
        }
    }

    /// Up to 4 single files at once with devices that show files_parallel_draft1 (on by default). Off sends one file at a
    /// time, as a build without it.
    pub fn set_parallel_files(&self, on: bool) {
        self.inner.parallel_files.store(on, Ordering::Relaxed);
        let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
        for id in connected {
            self.inner.send_policy(&id);
        }
    }

    /// Dismisses a phone notification on the phone (`notifications.dismiss`).
    pub fn dismiss_notification(&self, device_id: &str, notification_id: &str) -> Result<(), ClientError> {
        self.inner.encrypted_to(device_id, "notifications", "notifications.dismiss", crate::notifications::dismiss_payload(notification_id))
    }

    /// Runs one of a phone notification's actions, with a reply where the action takes one (`notifications.action`).
    pub fn notification_action(&self, device_id: &str, notification_id: &str, token: &str, reply: Option<&str>) -> Result<(), ClientError> {
        if token.is_empty() || token.chars().count() > 64 || notification_id.is_empty() {
            return Err(ClientError::InvalidArgument("action"));
        }
        self.inner.encrypted_to(device_id, "notifications", "notifications.action", crate::notifications::action_payload(notification_id, token, reply))
    }

    /// Codes from messages and Also read codes in email, on this device.
    pub fn set_codes(&self, sms: bool, email: bool) {
        *self.inner.codes.lock().unwrap() = (sms, email);
    }

    /// Asks the phone to show its "link this phone" prompt (`codes.link_request`).
    pub fn codes_link_request(&self, device_id: &str) -> Result<(), ClientError> {
        self.inner.encrypted_to(device_id, crate::notifications::SMS_CODES, "codes.link_request", serde_json::json!({"version": 1}).to_string())
    }

    /// Whether the Bluetooth LE advertisement the phone asked for started (`codes.advertise_result`).
    pub fn codes_advertise_result(&self, device_id: &str, service_uuid: &str, ok: bool, reason: Option<&str>) -> Result<(), ClientError> {
        if !crate::crypto::is_uuid(service_uuid) {
            return Err(ClientError::InvalidArgument("service UUID"));
        }
        self.inner.encrypted_to(device_id, crate::notifications::SMS_CODES, "codes.advertise_result", crate::notifications::advertise_result_payload(service_uuid, ok, reason))
    }

    /// This device's activity (the host samples it every two seconds). Phones that show device presence get it when
    /// it changes and every ten seconds, so they can send alerts to the device in use.
    pub fn set_presence(&self, presence: crate::notifications::Presence) {
        *self.inner.activity.lock().unwrap() = presence;
        let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
        for id in connected {
            self.inner.send_presence(&id, false);
        }
    }

    /// Open links right away (on by default): a link a device asks to open at once is opened by the host, at most one
    /// every 3 s per device; off offers each for Open or Dismiss.
    pub fn set_links_open(&self, on: bool) {
        self.inner.links_open.store(on, Ordering::Relaxed);
    }

    /// The answer to a MediaCommand: whether the player did it.
    pub fn media_result(&self, device_id: &str, request_id: &str, accepted: bool) -> Result<(), ClientError> {
        self.inner.encrypted_to(device_id, "media", "quick.result", crate::quick::result_payload(request_id, "media", accepted, None, None))
    }

    /// This device's player for phones and Macs that show Media (`media.state`, JSON: player, title, artist, playing, position,
    /// duration, volume, controls, detail, artwork); None when nothing plays. Sent when it changes and every ten
    /// seconds while playing.
    pub fn set_media_state(&self, state: Option<&str>) -> Result<(), ClientError> {
        let payload = match state {
            Some(s) => Some(crate::quick::media_state_payload(s).ok_or(ClientError::InvalidArgument("media state"))?),
            None => None,
        };
        *self.inner.media.lock().unwrap() = payload;
        let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
        for id in connected {
            self.inner.send_media_state(&id, false);
        }
        Ok(())
    }

    /// Connect away from home (docs/connect-anywhere.md): starts or stops the core's node. `control_url` is the
    /// control service (the edition's `CONNECT_CONTROL_URL`); without one, devices meet only at the addresses they
    /// learned from each other. Devices set it up between themselves (connect.setup) once both have it on.
    pub fn set_connect(&self, on: bool, control_url: Option<&str>) -> Result<(), ClientError> {
        self.inner.check()?;
        if on {
            self.inner.start_connect(control_url)?;
        } else {
            self.inner.stop_connect();
        }
        let connected: Vec<String> = self.inner.state.lock().unwrap().connected.keys().cloned().collect();
        for id in connected {
            self.inner.send_policy(&id);
        }
        Ok(())
    }

    /// Tests only (not in the C ABI): the node's status, this device's addresses, each device's learned addresses and
    /// the node's recent timing steps, to explain a tunnel that did not come up.
    #[doc(hidden)]
    pub fn connect_debug_for_tests(&self) -> Value {
        let (node, trace) = {
            let c = self.inner.connect.lock().unwrap();
            (c.node.clone(), c.trace.iter().cloned().collect::<Vec<_>>())
        };
        let learned: Vec<Value> = self.inner.trust.lock().unwrap().all().iter().map(|d| json!({"device": d.device_id, "port": d.learned_port, "addrs": d.learned.iter().map(|a| a.a.clone()).collect::<Vec<_>>(), "secret": d.pair_secret.is_some()})).collect();
        json!({"status": node.as_ref().map(|n| n.status()), "addresses": node.as_ref().map(|n| n.addresses()), "learned": learned, "trace": trace})
    }

    /// Tests only (`bridgey_set_lan_for_tests` in the C ABI): off stops local network connections (TCP), so sessions can
    /// only come up over Connect anywhere tunnels; the current local sessions close.
    #[doc(hidden)]
    pub fn set_lan_for_tests(&self, on: bool) {
        self.inner.lan.store(on, Ordering::Relaxed);
        if !on {
            let st = self.inner.state.lock().unwrap();
            let tunnels: HashSet<u64> = self.inner.connect.lock().unwrap().tunnels.keys().copied().collect();
            for (id, l) in st.sessions.iter().filter(|(id, _)| !tunnels.contains(id)) {
                let _ = id;
                l.handle.close("lan_off");
            }
        }
    }

    /// Tests only: this end takes no notice of `guest.state`, as a hostile or broken device would.
    #[doc(hidden)]
    pub fn ignore_guest_for_tests(&self) {
        self.inner.ignores_guest.store(true, Ordering::Relaxed);
    }

    /// Tests only: any encrypted message to a connected device, whatever the switches say.
    #[doc(hidden)]
    pub fn send_raw_for_tests(&self, device_id: &str, kind: &'static str, payload: &str) -> Result<(), ClientError> {
        let handle = self.inner.connected_session(device_id)?;
        if handle.send_encrypted(kind, payload.as_bytes().to_vec(), crate::crypto::uuid4()) { Ok(()) } else { Err(ClientError::NotConnected) }
    }

    /// Tests and the scripted peer only (`bridgey_send_as_phone_for_tests` in the C ABI, never called by the apps): sends
    /// what a phone sends, so a desktop client can be tested against it. `payload` is the JSON plaintext.
    #[doc(hidden)]
    pub fn send_as_phone_for_tests(&self, device_id: &str, kind: &str, payload: &str) -> Result<(), ClientError> {
        let (kind, feature): (&'static str, &str) = match kind {
            "notifications.post" => ("notifications.post", "notifications"),
            "notifications.remove" => ("notifications.remove", "notifications"),
            "codes.status" => ("codes.status", crate::notifications::SMS_CODES),
            "quick.request" => ("quick.request", "links"),
            "codes.advertise" => ("codes.advertise", crate::notifications::SMS_CODES),
            "codes.advertise_stop" => ("codes.advertise_stop", crate::notifications::SMS_CODES),
            _ => return Err(ClientError::InvalidArgument("kind")),
        };
        self.inner.encrypted_to(device_id, feature, kind, payload.to_string())
    }

    /// Tests only: offers the file at `path` to `device_id` as if it had `size` bytes, without reading it (a stubbed
    /// reader): what each end does with an offer of that size, with no such file on disk. Sending stops at the end of
    /// the real file, and the transfer ends as any other that comes up short.
    #[doc(hidden)]
    pub fn offer_as_size_for_tests(&self, device_id: &str, path: &Path, size: u64) -> Result<u64, ClientError> {
        let (_, id) = self.inner.feature_session(device_id, "files")?;
        let transfer = self.inner.next_id();
        let file = OutgoingFile {
            transfer,
            path: path.to_path_buf(),
            name: "large-offer".into(),
            mime: "application/octet-stream".into(),
            size,
            sha256: crate::crypto::b64(&[0u8; 32]),
            blocks: resume::Blocks::default(),
            folder: None,
        };
        if self.inner.send_hashed_file(&id, file) {
            Ok(transfer)
        } else {
            Err(ClientError::NotConnected)
        }
    }

    /// Tests and recorded vectors only: chunks of this many bytes (0: the protocol's 24 KiB or 256 KiB).
    #[doc(hidden)]
    pub fn set_chunk_size_for_tests(&self, bytes: usize) {
        self.inner.chunk_size.store(bytes, Ordering::Relaxed);
    }

    /// Tests only: senders stop sending a file after this many bytes (0: never), so a test can cut a transfer at a
    /// known place.
    #[doc(hidden)]
    pub fn set_send_limit_for_tests(&self, bytes: u64) {
        self.inner.send_limit.store(bytes, Ordering::Relaxed);
    }

    /// Tests only: this client waits `answer` for the answer to a resumable offer, sends `files.resume.wait` every
    /// quarter of it while it re-reads a kept partial, and holds each re-read back by `held` first.
    #[doc(hidden)]
    pub fn set_resume_timing_for_tests(&self, answer: Duration, held: Duration) {
        *self.inner.resume_timing.lock().unwrap() = Some((answer, answer / 4, held));
    }

    /// Tests only: a folder that a busy device refused is offered again after `first`, then less often, at most every `most`.
    #[doc(hidden)]
    pub fn set_busy_retry_for_tests(&self, first: Duration, most: Duration) {
        *self.inner.busy_retry.lock().unwrap() = Some((first, most));
    }

    /// Tests only: refuses every folder as `busy`.
    #[doc(hidden)]
    pub fn set_folders_busy_for_tests(&self, on: bool) {
        self.inner.folders_busy.store(on, Ordering::Relaxed);
    }

    /// The network changed: try every trusted device that is not connected again, from the fast delays.
    pub fn network_changed(&self) {
        self.inner.account_ask_host_to_look();
        let node = self.inner.connect.lock().unwrap().node.clone();
        if let Some(node) = node {
            let _guard = self.inner.rt.enter();
            node.network_changed("network", None);
        }
        let loops: Vec<Arc<Notify>> = self.inner.state.lock().unwrap().loops.values().cloned().collect();
        for n in loops {
            n.notify_one();
        }
    }

    /// Everything the host shows, for its first screen and after a `Dropped` event.
    pub fn snapshot(&self) -> Value {
        self.inner.snapshot()
    }

    /// A command for one of the phone's own features (phone.rs): text messages, the Calls window, the phone's files
    /// or its screen. The answer is JSON, `{"ok": true, ...}` or `{"ok": false, "error": ...}`.
    pub fn phone(&self, area: crate::phone::Area, device_id: &str, command: &Value) -> Value {
        if self.inner.check().is_err() {
            return crate::phone::error("stopped");
        }
        if area == crate::phone::Area::Account {
            return crate::account::command(&self.inner, command);
        }
        let id = device_id.to_ascii_lowercase();
        // Settings are about every device at once.
        if area != crate::phone::Area::Settings && self.inner.trust.lock().unwrap().get(&id).is_none() {
            return crate::phone::error("unknown_device");
        }
        crate::phone::command(&self.inner, area, &id, command)
    }

    /// One encoded frame of this device's own screen for a stream this end started (share.rs; `stream` is the id of its
    /// `started` event): Ok(true) when it went, Ok(false) when it was left out.
    pub fn share_frame(&self, stream: u64, data: &[u8], key: bool, capture_micros: i64, age_ms: u32) -> Result<bool, crate::share::FrameError> {
        if self.inner.check().is_err() {
            return Err(crate::share::FrameError::Ended);
        }
        crate::share::frame(&self.inner, stream, data, key, capture_micros, age_ms)
    }

    /// The next whole frame of a phone's or a Mac's screen stream (screen.rs, display.rs; `stream` is the id of its
    /// `started` event), waiting up to `timeout`: Ok(None) after it, Err(None) once the stream has ended, Err(Some(size))
    /// when `capacity` is too small (the frame stays next). Taking a frame acknowledges it to the device.
    pub fn screen_frame(&self, stream: u64, timeout: Duration, capacity: usize) -> Result<Option<crate::screen::Frame>, Option<usize>> {
        if self.inner.check().is_err() {
            return Err(None);
        }
        if crate::display::owns(&self.inner, stream) {
            return crate::display::take(&self.inner, stream, timeout, capacity);
        }
        crate::screen::take(&self.inner, stream, timeout, capacity)
    }

    /// Tests and the scripted peer only (`bridgey_simulate_phone_for_tests` in the C ABI, never called by the apps):
    /// phone requests from other devices are answered with canned conversations, calls, files and a test screen, as a
    /// phone would answer them, and requests for a Mac's screen as a Mac would (display.rs).
    #[doc(hidden)]
    pub fn simulate_phone_for_tests(&self, on: bool) {
        self.inner.simulating.store(on, Ordering::Relaxed);
    }

    /// Tests only: the simulated Mac's display streamed to `device_id` changes size (a new geometry generation). False
    /// when no simulated stream runs to that device.
    #[doc(hidden)]
    pub fn simulate_display_change_for_tests(&self, device_id: &str) -> bool {
        crate::display::sim_change_geometry(&self.inner, &device_id.to_ascii_lowercase())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn bind(port: u16) -> std::io::Result<(TcpListener, Option<TcpListener>)> {
    let v4 = TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))).await?;
    let port = v4.local_addr()?.port();
    // IPv6 as well where the system keeps the two apart (Windows); where it does not, this bind fails quietly.
    let v6 = TcpListener::bind(SocketAddr::from(([0u16; 8], port))).await.ok();
    Ok((v4, v6))
}

impl Inner {
    /// At start: the partials kept for a later attempt, less those that can no longer be resumed (expired, nothing
    /// verified, their file gone or cut short), whose files are deleted (files_resume_draft1).
    fn load_partials(&self) {
        let mut store = resume::Store::decode(&self.storage.load(resume::STORAGE_KEY).ok().flatten().unwrap_or_default());
        // symlink_metadata: a link where a partial was is not the partial (security review 1.0, F1).
        let gone = store.sweep(now_ms(), |p| std::fs::symlink_metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len()));
        if !gone.is_empty() {
            self.partials_changed(&store, gone);
        }
        *self.resume.lock().unwrap() = store;
    }

    /// Queues a file to be hashed, then offered. One queue per device, so files go in the order they were sent.
    pub(crate) fn queue_hash(&self, id: &str, transfer: u64, path: PathBuf, name: String, mime: String, size: u64) {
        let job = HashJob { transfer, path, name, mime, size };
        let mut st = self.state.lock().unwrap();
        st.transfers.insert(transfer, id.to_string());
        st.unhanded.insert(transfer);
        let queue = st.hashing.entry(id.to_string()).or_insert_with(|| {
            let (tx, rx) = mpsc::unbounded_channel();
            self.rt.spawn(self.arc().hash_loop(id.to_string(), rx));
            tx
        });
        if let Err(e) = queue.send(job) {
            st.transfers.remove(&transfer);
            st.unhanded.remove(&transfer);
            st.hashing.remove(id);
            drop(st);
            self.send_failed(transfer, id.to_string(), e.0.name, "stopped");
        }
    }

    /// Deletes the partial files that went and saves the records in private storage.
    pub(crate) fn partials_changed(&self, store: &resume::Store, gone: Vec<PathBuf>) {
        for part in gone {
            // Only names this client gives partials (`resume::valid_part`); records with any other name never load.
            let _ = std::fs::remove_file(part);
        }
        let _ = self.storage.store(resume::STORAGE_KEY, &store.encode());
    }

    pub(crate) fn arc(&self) -> Arc<Inner> {
        self.me.upgrade().expect("client alive")
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.ids.fetch_add(1, Ordering::Relaxed)
    }

    fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed) as u16
    }

    pub(crate) fn check(&self) -> Result<(), ClientError> {
        if self.stopped.load(Ordering::SeqCst) {
            Err(ClientError::Stopped)
        } else {
            Ok(())
        }
    }

    pub(crate) fn invite_slot<T>(&self, f: impl FnOnce(&mut Option<crate::invite::Pending>) -> T) -> T {
        f(&mut self.state.lock().unwrap().invite)
    }

    pub(crate) fn device_name(&self) -> String {
        self.local.name()
    }

    pub(crate) fn platform(&self) -> &str {
        &self.platform
    }

    /// This device's ID, lowercase.
    pub(crate) fn device_id(&self) -> &str {
        &self.local.device_id
    }

    pub(crate) fn connected_ids(&self) -> Vec<String> {
        self.state.lock().unwrap().connected.keys().cloned().collect()
    }

    pub(crate) fn close_unauthenticated(&self, session: u64) {
        if let Some(l) = self.state.lock().unwrap().sessions.get(&session).filter(|l| !l.authenticated) {
            l.handle.close("cancelled");
        }
    }

    /// Turn on the usual features, for a device paired by an invite.
    pub(crate) fn usual_features(&self, device_id: &str) -> Result<(), &'static str> {
        let id = {
            let mut trust = self.trust.lock().unwrap();
            let d = trust.get_mut(device_id).filter(|d| d.by_invite()).ok_or("unknown")?;
            if d.platform.as_deref() == Some("cli") {
                return Err("server");
            }
            d.usual_features = true;
            let id = d.device_id.clone();
            trust.save(self.storage.as_ref()).map_err(|_| "storage")?;
            id
        };
        self.send_policy(&id);
        self.phone_features_changed(&id);
        Ok(())
    }

    pub(crate) fn emit(&self, event: Event) {
        self.events.push(event);
    }

    pub(crate) fn policy_for(&self, device_id: &str) -> FeatureMap {
        let defaults = self.defaults.read().unwrap().clone();
        let device = self.trust.lock().unwrap().get(device_id).cloned();
        let mut policy = match &device {
            Some(d) if d.guest => {
                // The guest list, whole: none of the capabilities below are added to it. In the grace period nothing
                // new starts, so files and links read off.
                let mut policy = d.policy(&defaults);
                if self.guest_phase(d) != guest::Phase::Open {
                    policy.set("files", false);
                    policy.set("links", false);
                }
                policy.set(guest::FEATURE, self.shows_guests());
                // A session limited to some keys (iOS's broadcast extension) offers a guest no more than those.
                if let Some(only) = self.only.read().unwrap().as_ref() {
                    policy.limit(only);
                }
                return policy;
            }
            Some(d) => d.policy(&defaults),
            None => defaults,
        };
        // The person's own list: only while this device has something to do with one, and only to their own devices.
        let account = self.account_shows() && device.as_ref().is_some_and(|d| self.account_eligible(d));
        policy.set(bridgey_connect_proto::account::FEATURE, account);
        if device.is_some_and(|d| d.waiting()) {
            return policy;
        }
        // A capability: this device understands guest.* messages.
        policy.set(guest::FEATURE, self.shows_guests());
        // A capability, not a setting: this client reads binary frames whenever it supports them.
        policy.set(fast::FEATURE, self.fast_transfers.load(Ordering::Relaxed));
        // Also a capability: resuming needs nothing from the person.
        policy.set(resume::FEATURE, self.file_resume.load(Ordering::Relaxed));
        // And files over 10 GiB (files_large_draft1), used only on a protocol 2 session.
        policy.set(crate::transfer::LARGE_FEATURE, self.large_files.load(Ordering::Relaxed));
        // And several single files at once (files_parallel_draft1).
        policy.set(crate::transfer::PARALLEL_FEATURE, self.parallel_files.load(Ordering::Relaxed));
        // Connect away from home: while the node runs, for every peer.
        policy.set(CONNECT_FEATURE, self.connect.lock().unwrap().node.is_some());
        // Macs may show and control this device's player as phones do: exactly while Media is on for the device.
        let media = policy.get("media");
        policy.set(crate::quick::MEDIA_PEERS, media && !self.media_viewer.load(Ordering::Relaxed));
        if let Some(only) = self.only.read().unwrap().as_ref() {
            policy.limit(only);
        }
        policy
    }

    /// The list took a device off (account.rs): the same as forgetting it, less telling the list.
    pub(crate) fn drop_device(&self, device_id: &str) {
        self.account_ending(device_id);
        if let Err(ClientError::Storage(e)) = self.remove_device(device_id, "forgotten") {
            self.emit(Event::Error { text: format!("could not save trusted devices: {e}") });
        }
        self.sync_peers();
    }

    /// The two ends of a device's session: its address, and this device's on that connection.
    pub(crate) fn session_addresses(&self, device_id: &str) -> Option<(SocketAddr, Option<SocketAddr>)> {
        let st = self.state.lock().unwrap();
        st.sessions.get(st.connected.get(device_id)?)?.addresses
    }

    pub(crate) fn waiting_devices(&self) -> Vec<String> {
        self.trust.lock().unwrap().all().iter().filter(|d| d.waiting()).map(|d| d.device_id.clone()).collect()
    }

    /// Whether a paired device has been seen at this address.
    pub(crate) fn knows_address(&self, ip: IpAddr) -> bool {
        let text = host_text(ip);
        self.trust.lock().unwrap().all().iter().any(|d| !d.waiting() && (d.addresses.iter().any(|a| a.host == text) || d.learned.iter().any(|a| a.a == text)))
    }

    /// A session that only finds out who is at an address (account.rs). The device's own session is left alone.
    pub(crate) fn run_probe(&self, session: u64, stream: TcpStream, device_id: &str) {
        let handle = session::spawn(session, stream, Role::Reconnect { device_id: device_id.into() }, self.arc());
        self.register(session, handle, true, None, None, None);
    }

    /// Places where a device might be, for its reconnect loop. Its key decides whether it is.
    pub(crate) fn try_addresses(&self, device_id: &str, addrs: &[SocketAddr]) {
        if addrs.is_empty() {
            return;
        }
        let found = Discovered { device_id: Some(device_id.into()), name: String::new(), platform: None, addrs: addrs.to_vec() };
        self.state.lock().unwrap().discovered.insert(format!("tailnet:{device_id}"), found);
        self.ensure_loop(device_id);
    }

    /// The session of a connected device, whatever its switches.
    pub(crate) fn connected_session(&self, device_id: &str) -> Result<Handle, ClientError> {
        let id = device_id.to_ascii_lowercase();
        let st = self.state.lock().unwrap();
        let session = st.connected.get(&id).ok_or(ClientError::NotConnected)?;
        Ok(st.sessions.get(session).ok_or(ClientError::NotConnected)?.handle.clone())
    }

    fn send_battery(&self, device_id: &str) {
        let Some((level, charging)) = *self.battery.lock().unwrap() else { return };
        if let Ok((handle, _)) = self.feature_session(device_id, "battery") {
            handle.send_encrypted("battery.update", session::battery_payload(level, charging).into_bytes(), crate::crypto::uuid4());
        }
    }

    pub(crate) fn feature_session(&self, device_id: &str, feature: &str) -> Result<(Handle, String), ClientError> {
        let id = device_id.to_ascii_lowercase();
        let st = self.state.lock().unwrap();
        let session = st.connected.get(&id).ok_or(ClientError::NotConnected)?;
        let handle = st.sessions.get(session).ok_or(ClientError::NotConnected)?.handle.clone();
        let remote_on = st.remote.get(&id).is_some_and(|r| r.get(feature));
        drop(st);
        if !remote_on || !self.policy_for(&id).get(feature) {
            return Err(ClientError::FeatureOff);
        }
        Ok((handle, id))
    }

    pub(crate) fn send_policy(&self, device_id: &str) {
        let (handle, remote) = {
            let st = self.state.lock().unwrap();
            let Some(s) = st.connected.get(device_id) else { return };
            let Some(l) = st.sessions.get(s) else { return };
            (l.handle.clone(), st.remote.get(device_id).cloned())
        };
        handle.send_features();
        if let Some(remote) = remote {
            self.emit(Event::Features { device_id: device_id.into(), local: self.policy_for(device_id), remote });
        }
    }

    fn expire(&self, message_id: String, after: Duration) {
        let me = self.arc();
        self.rt.spawn(async move {
            tokio::time::sleep(after).await;
            let pending = me.state.lock().unwrap().pending.remove(&message_id);
            if let Some((request, device_id, what)) = pending {
                me.emit(answer(what, request, device_id, SendStatus::TimedOut));
            }
        });
    }

    fn pairing_session(&self, pairing: u64) -> Option<Handle> {
        let st = self.state.lock().unwrap();
        let session = match (st.pairing.as_ref().filter(|a| a.id == pairing), st.invite.as_ref().filter(|i| i.id == pairing)) {
            (Some(a), _) => a.adopted.or(a.session)?,
            (None, Some(i)) => i.session?,
            (None, None) => pairing,
        };
        st.sessions.get(&session).filter(|l| !l.authenticated).map(|l| l.handle.clone())
    }

    fn register(&self, session: u64, handle: Handle, dialled: bool, attempt: Option<u64>, device_id: Option<String>, watch: Option<mpsc::UnboundedSender<Outcome>>) {
        let live = Live { handle, device_id, dialled, authenticated: false, code_shown: false, replaced: false, attempt, guest: None, watch, addresses: None };
        self.state.lock().unwrap().sessions.insert(session, live);
    }

    async fn accept_loop(self: Arc<Self>, listener: TcpListener) {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            };
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            if !self.lan.load(Ordering::Relaxed) {
                continue;
            }
            let pending = self.state.lock().unwrap().sessions.values().filter(|l| !l.authenticated).count();
            if pending >= MAX_PENDING {
                continue;
            }
            let session = self.next_id();
            let handle = session::spawn(session, stream, Role::Accept, self.clone());
            self.register(session, handle, false, None, None, None);
        }
    }

    async fn dial(addrs: &[SocketAddr]) -> Option<TcpStream> {
        for addr in addrs {
            if let Ok(Ok(s)) = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
                return Some(s);
            }
        }
        None
    }

    /// The person's pairing: dial, and while the other end has not allowed pairing, dial again every 3 s.
    async fn attempt_loop(self: Arc<Self>, id: u64) {
        let (tx, mut rx) = mpsc::unbounded_channel::<Outcome>();
        let mut waiting_since: Option<Instant> = None;
        let finish = |me: &Arc<Inner>, reason: &str| {
            let taken = me.state.lock().unwrap().pairing.take_if(|a| a.id == id);
            if let Some(a) = taken {
                me.emit(Event::PairingFinished { pairing: id, device_id: a.expected.clone(), name: Some(a.name.clone()), ok: false, reason: reason.into() });
            }
        };
        loop {
            let (addrs, wake, cancelled, busy) = {
                let st = self.state.lock().unwrap();
                let Some(a) = st.pairing.as_ref().filter(|a| a.id == id) else { return };
                // Dial only when neither this end's own dial nor an answered crossed offer is still running.
                let busy = a.adopted.is_some() || a.session.is_some_and(|s| st.sessions.contains_key(&s));
                (a.addrs.clone(), a.wake.clone(), a.cancelled, busy)
            };
            if cancelled {
                return finish(&self, "cancelled");
            }
            if !busy {
                let Some(stream) = Self::dial(&addrs).await else { return finish(&self, "unreachable") };
                let session = self.next_id();
                let handle = session::spawn(session, stream, Role::Pair, self.clone());
                let expected = self.state.lock().unwrap().pairing.as_ref().and_then(|a| a.expected.clone());
                self.register(session, handle, true, Some(id), expected, Some(tx.clone()));
                match self.state.lock().unwrap().pairing.as_mut().filter(|a| a.id == id) {
                    Some(a) => a.session = Some(session),
                    None => return,
                }
            }
            // The outcome of this dial; a wake means a cancel, or the crossed offer this end answered ended.
            let outcome = tokio::select! {
                o = rx.recv() => o,
                _ = wake.notified() => None,
            };
            let (cancelled, adopted) = {
                let st = self.state.lock().unwrap();
                match st.pairing.as_ref().filter(|a| a.id == id) {
                    Some(a) => (a.cancelled, a.adopted.is_some()),
                    None => return,
                }
            };
            if cancelled {
                return finish(&self, "cancelled");
            }
            match outcome {
                Some(Outcome::Authenticated) => {
                    self.state.lock().unwrap().pairing.take_if(|a| a.id == id);
                    return;
                }
                // This end answered the other device's own offer instead: wait for that session.
                Some(Outcome::Closed { .. }) if adopted => continue,
                Some(Outcome::Closed { reason, answered, .. }) if reason == "cancelled_remote:not_armed" && !answered => {
                    if waiting_since.is_none() {
                        waiting_since = Some(Instant::now());
                        let name = self.state.lock().unwrap().pairing.as_ref().map(|a| a.name.clone()).unwrap_or_default();
                        self.emit(Event::PairingWaiting { pairing: id, name });
                    }
                    if waiting_since.is_some_and(|t| t.elapsed() >= ALLOW_WAIT) {
                        return finish(&self, "not_allowed");
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(ALLOW_RETRY) => {}
                        _ = wake.notified() => {}
                    }
                }
                Some(Outcome::Closed { reason, .. }) => return finish(&self, &reason),
                None => {}
            }
        }
    }

    /// Ends a pairing the person replaced with a new one, without an event.
    fn finish_attempt_quietly(&self, a: Attempt) {
        let st = self.state.lock().unwrap();
        for s in [a.session, a.adopted].into_iter().flatten() {
            if let Some(l) = st.sessions.get(&s).filter(|l| !l.authenticated) {
                l.handle.close("cancelled");
            }
        }
        a.wake.notify_one();
    }

    /// Hashes one device's files in order and hands each to its session, which offers them in that order.
    async fn hash_loop(self: Arc<Self>, device_id: String, mut jobs: mpsc::UnboundedReceiver<HashJob>) {
        while let Some(job) = jobs.recv().await {
            let HashJob { transfer, path, name, mime, size: queued } = job;
            let fail = |reason: &str| {
                let mut st = self.state.lock().unwrap();
                st.transfers.remove(&transfer);
                // Cancelled meanwhile: that already said so.
                if st.unhanded.remove(&transfer) {
                    drop(st);
                    self.send_failed(transfer, device_id.clone(), name.clone(), reason);
                }
            };
            // Cancelled before its turn.
            if !self.state.lock().unwrap().unhanded.contains(&transfer) {
                continue;
            }
            // Looked at again before reading it: still being written, or over the device's limit now.
            let now = match std::fs::metadata(&path) {
                Ok(m) => m.len(),
                Err(_) => {
                    fail("unreadable");
                    continue;
                }
            };
            if let Err(reason) = crate::transfer::recheck(queued, now, self.file_limit(&device_id)) {
                fail(reason);
                continue;
            }
            let hashed = {
                let path = path.clone();
                tokio::task::spawn_blocking(move || resume::hash_file(&path)).await
            };
            let Ok(Ok((sha256, size, blocks))) = hashed else {
                fail("unreadable");
                continue;
            };
            // Its length changed while it was hashed (a download still running): the hash describes no file.
            if size != queued {
                fail("changed");
                continue;
            }
            let file = OutgoingFile { transfer, path, name: name.clone(), mime, size, sha256, blocks, folder: None };
            match self.feature_session(&device_id, "files") {
                Ok((handle, _)) => {
                    // Handed over under the lock, so a cancel goes either here or to the session, never neither.
                    let mut st = self.state.lock().unwrap();
                    if !st.unhanded.remove(&transfer) {
                        continue;
                    }
                    if !handle.send_file(file) {
                        st.transfers.remove(&transfer);
                        drop(st);
                        self.send_failed(transfer, device_id.clone(), name.clone(), "not_connected");
                    }
                }
                Err(ClientError::NotConnected) => fail("not_connected"),
                Err(_) => fail("rejected"),
            }
        }
    }

    pub(crate) fn ensure_loop(&self, device_id: &str) {
        if self.trust.lock().unwrap().get(device_id).is_some_and(|d| d.told_only()) {
            return;
        }
        let mut st = self.state.lock().unwrap();
        // A share extension keeps only the devices it was asked for connected.
        if (self.manual && !st.wanted.contains(device_id)) || st.held.contains(device_id) {
            return;
        }
        if let Some(n) = st.loops.get(device_id) {
            n.notify_one();
            return;
        }
        let notify = Arc::new(Notify::new());
        st.loops.insert(device_id.to_string(), notify.clone());
        drop(st);
        let me = self.arc();
        let id = device_id.to_string();
        self.rt.spawn(async move { me.reconnect_loop(id, notify).await });
    }

    fn addresses_for(&self, device_id: &str) -> Vec<SocketAddr> {
        let mut out: Vec<SocketAddr> = Vec::new();
        if let Some(d) = self.trust.lock().unwrap().get(device_id) {
            for a in &d.addresses {
                if let Ok(ip) = a.host.parse::<IpAddr>() {
                    out.push(SocketAddr::new(ip, a.port));
                }
            }
        }
        for d in self.state.lock().unwrap().discovered.values().filter(|d| d.device_id.as_deref() == Some(device_id)) {
            for a in &d.addrs {
                if !out.contains(a) {
                    out.push(*a);
                }
            }
        }
        out
    }

    /// Keeps one trusted device connected: try at once, then on the apps' schedule; discovery, a network change
    /// or a drop starts the fast delays again.
    async fn reconnect_loop(self: Arc<Self>, device_id: String, notify: Arc<Notify>) {
        let mut attempts = 0usize;
        let mut fast_since = Instant::now();
        let mut first = true;
        loop {
            let known = self.trust.lock().unwrap().get(&device_id).is_some();
            {
                // Checked and taken off under one lock, so a device let go (`hold`) meanwhile finds this loop or starts one.
                let mut st = self.state.lock().unwrap();
                if self.stopped.load(Ordering::SeqCst) || !known || st.held.contains(&device_id) {
                    st.loops.remove(&device_id);
                    return;
                }
            }
            if self.state.lock().unwrap().connected.contains_key(&device_id) {
                notify.notified().await;
                attempts = 0;
                fast_since = Instant::now();
                first = false;
                continue;
            }
            if !first {
                let delay = if fast_since.elapsed() >= FAST_PHASE { SLOW_DELAY } else { Duration::from_secs(FAST_DELAYS[attempts.min(FAST_DELAYS.len() - 1)]) };
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = notify.notified() => { attempts = 0; fast_since = Instant::now(); }
                }
                if self.state.lock().unwrap().connected.contains_key(&device_id) {
                    continue;
                }
            }
            first = false;
            let addrs = if self.lan.load(Ordering::Relaxed) { self.addresses_for(&device_id) } else { Vec::new() };
            let mut connected = false;
            for addr in addrs {
                if self.state.lock().unwrap().connected.contains_key(&device_id) {
                    connected = true;
                    break;
                }
                let Ok(Ok(stream)) = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await else { continue };
                if self.state.lock().unwrap().held.contains(&device_id) {
                    break;
                }
                let (tx, mut rx) = mpsc::unbounded_channel();
                let session = self.next_id();
                let handle = session::spawn(session, stream, Role::Reconnect { device_id: device_id.clone() }, self.clone());
                self.register(session, handle, true, None, Some(device_id.clone()), Some(tx));
                if let Some(Outcome::Authenticated) = rx.recv().await {
                    connected = true;
                    break;
                }
            }
            if !connected {
                attempts += 1;
            }
        }
    }

    fn discovered(&self, key: String, device_id: Option<String>, name: String, platform: Option<String>, addrs: Vec<SocketAddr>) {
        let device_id = device_id.filter(|d| crate::crypto::is_uuid(d)).map(|d| d.to_ascii_lowercase());
        if device_id.as_deref() == Some(self.local.device_id.as_str()) || addrs.is_empty() {
            return;
        }
        let name = session::sanitized_name(Some(&name));
        let first = addrs[0];
        {
            let mut st = self.state.lock().unwrap();
            st.discovered.insert(key, Discovered { device_id: device_id.clone(), name: name.clone(), platform: platform.clone(), addrs });
        }
        self.emit(Event::Found { device_id: device_id.clone(), name, platform, host: host_text(first.ip()), port: first.port() });
        if let Some(id) = device_id {
            let trusted = {
                let mut trust = self.trust.lock().unwrap();
                match trust.get_mut(&id) {
                    Some(d) => {
                        d.remember(KnownAddress { host: host_text(first.ip()), port: first.port(), source: "discovery".into(), last_seen_ms: now_ms() });
                        true
                    }
                    None => false,
                }
            };
            if trusted {
                self.ensure_loop(&id);
            }
        }
    }

    pub(crate) fn lost(&self, key: &str) {
        let removed = self.state.lock().unwrap().discovered.remove(key);
        if let Some(d) = removed {
            if let Some(a) = d.addrs.first() {
                self.emit(Event::Lost { device_id: d.device_id, host: host_text(a.ip()), port: a.port() });
            }
        }
    }

    #[cfg(feature = "mdns")]
    pub(crate) fn found(&self, key: String, device_id: Option<String>, name: String, platform: Option<String>, addrs: Vec<SocketAddr>) {
        self.discovered(key, device_id, name, platform, addrs);
    }

    fn snapshot(&self) -> Value {
        let st = self.state.lock().unwrap();
        let trust = self.trust.lock().unwrap();
        let defaults = self.defaults.read().unwrap().clone();
        let armed = st.armed_until.map(|t| t.saturating_duration_since(Instant::now()).as_secs()).unwrap_or(0);
        let devices: Vec<Value> = trust
            .all()
            .iter()
            .filter(|d| !d.waiting())
            .map(|d| {
                json!({
                    "deviceId": d.device_id,
                    "name": d.name,
                    "platform": d.platform,
                    "connected": st.connected.contains_key(&d.device_id),
                    "pairedAtMs": d.paired_at_ms,
                    "lastConnectedMs": d.last_connected_ms,
                    "local": d.policy(&defaults).to_json(),
                    "remote": st.remote.get(&d.device_id).map(FeatureMap::to_json),
                    "battery": st.battery.get(&d.device_id).map(|(level, charging)| json!({"level": level, "charging": charging})),
                    "away": d.pair_secret.is_some(),
                    "pairedBy": d.paired_by,
                    "account": d.account_scope() == Some("all"),
                    "accountScope": d.account_scope(),
                    "usualFeatures": !d.by_invite() || d.usual_features,
                    "guest": self.guest_json(d),
                    "ringing": st.ringing.contains(&d.device_id),
                    "held": st.held.contains(&d.device_id),
                })
            })
            .collect();
        let mut seen = HashSet::new();
        let nearby: Vec<Value> = st
            .discovered
            .values()
            .filter(|d| d.device_id.as_ref().is_none_or(|id| seen.insert(id.clone())))
            .map(|d| {
                json!({
                    "deviceId": d.device_id,
                    "name": d.name,
                    "platform": d.platform,
                    "host": d.addrs.first().map(|a| host_text(a.ip())),
                    "port": d.addrs.first().map(|a| a.port()),
                    "trusted": d.device_id.as_ref().is_some_and(|id| trust.get(id).is_some()),
                })
            })
            .collect();
        json!({
            "deviceId": self.local.device_id,
            "name": self.local.name(),
            "platform": self.platform,
            "port": self.port(),
            "allowPairingSeconds": armed,
            "invite": st.invite.as_ref().map(crate::invite::Pending::to_json),
            "account": self.account_snapshot(),
            "defaults": defaults.to_json(),
            "devices": devices,
            "nearby": nearby,
            // Files that wait to go on (`FileFailed` with `waiting`), for a host that lost the events.
            "waiting": self.sends_waiting(),
            "connect": {
                "state": self.connect.lock().unwrap().presence,
                "online": self.connect.lock().unwrap().online,
                "tunnels": self.connect.lock().unwrap().tunnels.len(),
            },
        })
    }

    fn platform_hint(&self, device_id: &str) -> Option<String> {
        self.state.lock().unwrap().discovered.values().find(|d| d.device_id.as_deref() == Some(device_id)).and_then(|d| d.platform.clone())
    }

    fn listening_port_of(&self, device_id: &str, ip: IpAddr) -> u16 {
        let st = self.state.lock().unwrap();
        st.discovered
            .values()
            .filter(|d| d.device_id.as_deref() == Some(device_id))
            .flat_map(|d| d.addrs.iter())
            .find(|a| same_host(a.ip(), ip))
            .map(|a| a.port())
            .unwrap_or(DEFAULT_PORT)
    }
}

impl session::Host for Inner {
    fn local(&self) -> &Local {
        &self.local
    }

    fn next_id(&self) -> u64 {
        Inner::next_id(self)
    }

    fn receive_dir(&self) -> Option<PathBuf> {
        self.receive_dir.read().unwrap().clone()
    }

    fn resume_claim(&self, peer: &str, size: u64, sha256: &str, name: &str, dir: &Path) -> Option<resume::Record> {
        let mut store = self.resume.lock().unwrap();
        let (found, gone) = store.claim(peer, size, sha256, name, dir, now_ms());
        if !gone.is_empty() {
            self.partials_changed(&store, gone);
        }
        found
    }

    fn resume_save(&self, record: resume::Record) {
        let mut store = self.resume.lock().unwrap();
        let gone = store.save(record, now_ms());
        self.partials_changed(&store, gone);
    }

    fn resume_release(&self, part: &Path, keep: bool) {
        let mut store = self.resume.lock().unwrap();
        if store.release(part, keep) {
            self.partials_changed(&store, Vec::new());
        }
    }

    fn resume_cancelled(&self, peer: &str, transfer_id: &str) {
        let mut store = self.resume.lock().unwrap();
        let gone = store.drop_transfer(peer, transfer_id);
        if !gone.is_empty() {
            self.partials_changed(&store, gone);
        }
    }

    fn file_offered(&self, transfer: u64, transfer_id: &str) {
        self.sends_offered(transfer, transfer_id);
    }

    fn file_confirming(&self, transfer: u64) {
        self.sends_confirming(transfer);
    }

    fn folder_checking(&self, peer: &str, folder_transfer_id: &str) {
        crate::phone_files::checking(self, peer, folder_transfer_id);
    }

    fn send_limit(&self) -> u64 {
        self.send_limit.load(Ordering::Relaxed)
    }

    fn resume_timing(&self) -> (Duration, Duration, Duration) {
        self.resume_timing.lock().unwrap().unwrap_or((session::RESUME_ANSWER_TIMEOUT, session::RESUME_WAIT_EVERY, Duration::ZERO))
    }

    fn chunk_size(&self, fast: bool) -> usize {
        match self.chunk_size.load(Ordering::Relaxed) {
            0 if fast => fast::CHUNK,
            0 => crate::transfer::FILE_CHUNK,
            n if fast => n.min(fast::MAX_PLAINTEXT),
            n => n.min(crate::transfer::FILE_CHUNK),
        }
    }

    fn folder_entry(&self, peer: &str, offer: &session::FolderEntryOffer) -> Option<session::FolderTarget> {
        crate::phone_files::folder_entry(self, peer, offer)
    }

    fn phone_kind(&self, kind: &str) -> Option<crate::phone::Incoming> {
        crate::phone::incoming(kind).or_else(|| if self.simulating.load(Ordering::Relaxed) { crate::sim::incoming(kind) } else { None })
    }

    fn pin(&self, device_id: &str) -> Option<String> {
        // A guest past its end time is a stranger, also before the next tick deletes it.
        self.trust.lock().unwrap().get(device_id).filter(|d| !d.guest || self.guest_phase(d) == guest::Phase::Open).map(|d| d.identity_key.clone())
    }

    fn guest(&self, device_id: &str) -> Option<guest::Phase> {
        self.trust.lock().unwrap().get(device_id).filter(|d| d.guest).map(|d| self.guest_phase(d))
    }

    fn guest_asks(&self, device_id: &str) -> bool {
        // Only the side that chose guest asks: to the guest, this is a device they paired with.
        self.guest_is_own(device_id) && !self.guests.lock().unwrap().get(device_id).is_some_and(|u| u.accept_all)
    }

    fn guest_file(&self, device_id: &str, size: u64, take: bool) -> bool {
        if !self.guest_is_own(device_id) {
            return true;
        }
        let mut guests = self.guests.lock().unwrap();
        let usage = guests.entry(device_id.to_string()).or_default();
        if take { usage.take(size) } else { usage.fits(size) }
    }

    fn guest_note(&self, device_id: &str) -> bool {
        let now = guest::counter_ms();
        self.guests.lock().unwrap().entry(device_id.to_string()).or_default().note(now)
    }

    fn admit(&self, offer: &Offer) -> Admission {
        let mut st = self.state.lock().unwrap();
        let now = Instant::now();
        while st.offers.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60)) {
            st.offers.pop_front();
        }
        // Crossed pairing: both people started pairing with each other. The dial from the lower device ID goes
        // on; the higher end answers it (its own dial is parked), the lower end refuses without a card.
        let crossed = st.pairing.as_ref().filter(|a| {
            !a.cancelled
                && a.expected.as_deref() == Some(offer.device_id)
                && a.addrs.iter().any(|x| same_host(x.ip(), offer.peer.ip()))
                && !a.session.and_then(|s| st.sessions.get(&s)).is_some_and(|l| l.code_shown)
        });
        if let Some((attempt, own)) = crossed.map(|a| (a.id, a.session)) {
            if self.local.device_id.as_str() < offer.device_id {
                return Admission::Refuse("not_armed");
            }
            if st.offers.len() >= OFFERS_PER_MINUTE {
                return Admission::Refuse("rate_limited");
            }
            st.offers.push_back(now);
            if let Some(a) = st.pairing.as_mut() {
                a.adopted = Some(offer.session);
            }
            if let Some(l) = st.sessions.get_mut(&offer.session) {
                l.attempt = Some(attempt);
            }
            if let Some(l) = own.and_then(|s| st.sessions.get(&s)) {
                l.handle.close("crossed");
            }
            return Admission::Answer;
        }
        // The device this end is already pairing with dialled too, but this end's pairing is past the answer (its code
        // shows): its offer is redundant. Refuse it as busy, with no "wants to pair" card for a device mid-pairing.
        if st.pairing.as_ref().is_some_and(|a| !a.cancelled && a.expected.as_deref() == Some(offer.device_id)) {
            return Admission::Refuse("busy");
        }
        let busy = st.incoming_pairing.is_some_and(|s| s != offer.session && st.sessions.contains_key(&s)) || st.pairing.as_ref().is_some_and(|a| !a.cancelled);
        let armed = st.armed_until.is_some_and(|t| t > now);
        if !armed {
            let card = st.requests.get(offer.device_id).is_none_or(|t| now.duration_since(*t) >= REQUEST_SPACING);
            if card {
                st.requests.insert(offer.device_id.to_string(), now);
                drop(st);
                self.emit(Event::PairingRequest { device_id: offer.device_id.to_string(), name: offer.name.to_string() });
            }
            return Admission::Refuse("not_armed");
        }
        if busy {
            return Admission::Refuse("busy");
        }
        if st.offers.len() >= OFFERS_PER_MINUTE {
            return Admission::Refuse("rate_limited");
        }
        st.offers.push_back(now);
        st.incoming_pairing = Some(offer.session);
        Admission::Answer
    }

    fn policy(&self, device_id: &str) -> FeatureMap {
        self.policy_for(device_id)
    }

    fn authenticated(&self, auth: Authenticated) -> bool {
        let device = auth.device_id.clone();
        if self.account_probed(auth.session, &device, auth.peer, auth.local) {
            return false;
        }
        let chosen = if auth.paired { self.state.lock().unwrap().sessions.get(&auth.session).and_then(|l| l.guest) } else { None };
        let is_guest = chosen.is_some() || (!auth.paired && self.trust.lock().unwrap().get(&device).is_some_and(|d| d.guest));
        let tunnelled = self.connect.lock().unwrap().tunnels.contains_key(&auth.session);
        if is_guest && (tunnelled || !guest::same_network(auth.peer.ip(), auth.local.map(|a| a.ip()))) {
            if auth.paired {
                let attempt = {
                    let mut st = self.state.lock().unwrap();
                    let attempt = st.sessions.get(&auth.session).and_then(|l| l.attempt);
                    st.pairing.take_if(|p| Some(p.id) == attempt);
                    attempt
                };
                self.emit(Event::PairingFinished { pairing: attempt.unwrap_or(auth.session), device_id: Some(device), name: Some(auth.name), ok: false, reason: "guest_other_network".into() });
            }
            return false;
        }
        let (attempt, watch) = {
            let mut st = self.state.lock().unwrap();
            if auth.invited.is_some() {
                // An invite cancelled or expired while the code was up pairs nothing.
                if st.invite.take_if(|i| i.session == Some(auth.session) && i.live()).is_none() {
                    return false;
                }
            }
            if auth.paired {
                // Pairing again is choosing to connect.
                st.held.remove(&device);
            } else if st.held.contains(&device) {
                return false;
            }
            // One session per device: when both ends dialled, keep the one dialled by the lower device ID (the newer
            // one if the same side dialled both), unless the live one has gone silent; then the new one wins.
            if let Some(&old) = st.connected.get(&device) {
                if old != auth.session {
                    if let Some(o) = st.sessions.get(&old) {
                        let dialler = |dialled: bool| if dialled { self.local.device_id.clone() } else { device.clone() };
                        let silent = o.handle.silent_for() > STALE_SESSION;
                        let (old_d, new_d) = (dialler(o.dialled), dialler(auth.dialled));
                        let keep_new = silent || old_d == new_d || new_d < old_d;
                        if !keep_new {
                            return false;
                        }
                        o.handle.close("replaced");
                    }
                    if let Some(o) = st.sessions.get_mut(&old) {
                        o.replaced = true;
                    }
                }
            }
            st.connected.insert(device.clone(), auth.session);
            let live = st.sessions.get_mut(&auth.session);
            let (attempt, watch) = match live {
                Some(l) => {
                    l.authenticated = true;
                    l.addresses = Some((auth.peer, auth.local));
                    l.device_id = Some(device.clone());
                    (l.attempt, l.watch.clone())
                }
                None => (None, None),
            };
            if auth.paired {
                st.armed_until = None;
                if st.incoming_pairing == Some(auth.session) {
                    st.incoming_pairing = None;
                }
            }
            (attempt, watch)
        };
        if auth.paired {
            self.account_paired(&device, &auth.identity_key);
        }
        let host = host_text(auth.peer.ip());
        let port = if auth.dialled { auth.peer.port() } else { self.listening_port_of(&device, auth.peer.ip()) };
        let address = KnownAddress { host, port, source: if auth.dialled { "outbound" } else { "inbound" }.into(), last_seen_ms: now_ms() };
        let saved = {
            let mut trust = self.trust.lock().unwrap();
            if auth.paired {
                let now = self.guest_now();
                let ends = chosen.map(|seconds| guest::ends_at(now, seconds));
                self.guests.lock().unwrap().remove(&device);
                let mut d = TrustedDevice {
                    device_id: device.clone(),
                    name: auth.name.clone(),
                    // By invite: the kind it signed, never the link's word or a discovery hint.
                    platform: auth.invited.clone().or_else(|| self.platform_hint(&device)),
                    paired_by: auth.invited.as_ref().map(|_| "invite".to_string()),
                    usual_features: false,
                    account: None,
                    identity_key: auth.identity_key.clone(),
                    protocol: 2,
                    paired_at_ms: now_ms(),
                    last_connected_ms: Some(now_ms()),
                    addresses: vec![],
                    features: HashMap::new(),
                    pair_secret: None,
                    learned_port: None,
                    learned: vec![],
                    guest: ends.is_some(),
                    expires_at: ends,
                    own_ends_at: ends,
                    peer_ends_at: None,
                    guest_seen_at: ends.map(|_| now),
                };
                // A tunnel's address is this device's own loopback bridge.
                if auth.invited.is_none() {
                    d.remember(address);
                }
                trust.put(d);
            } else if let Some(d) = trust.get_mut(&device) {
                d.name = auth.name.clone();
                d.last_connected_ms = Some(now_ms());
                d.remember(address);
                if d.platform.is_none() {
                    d.platform = self.platform_hint(&device);
                }
            }
            trust.save(self.storage.as_ref())
        };
        if let Err(e) = saved {
            self.emit(Event::Error { text: format!("could not save trusted devices: {e}") });
        }
        // A guest hears it before anything else, the switches included, so its side never opens up first. Every released
        // version ignores a kind it does not know (docs/protocol-v1.md).
        if let Some(end) = self.trust.lock().unwrap().get(&device).and_then(|d| d.own_ends_at) {
            let seconds = end.saturating_sub(self.guest_now()).div_ceil(1_000).clamp(1, guest::MAX_MS / 1_000);
            auth.handle.send_encrypted(guest::STATE, guest::state_payload(seconds).into_bytes(), crate::crypto::uuid4());
        }
        let waiting = self.trust.lock().unwrap().get(&device).is_some_and(TrustedDevice::waiting);
        if auth.paired {
            self.emit(Event::TrustChanged { device_id: device.clone(), name: auth.name.clone(), trusted: true });
            self.emit(Event::PairingFinished { pairing: attempt.unwrap_or(auth.session), device_id: Some(device.clone()), name: Some(auth.name.clone()), ok: true, reason: "paired".into() });
        }
        if !waiting {
            self.emit(Event::Connected { device_id: device.clone(), name: auth.name });
        }
        let tunnel = self.connect.lock().unwrap().tunnels.get(&auth.session).cloned();
        let node = self.connect.lock().unwrap().node.clone();
        if let (Some(tunnel), Some(node)) = (tunnel, node.as_ref()) {
            node.tunnel_authenticated(&tunnel);
        }
        if node.is_some() {
            self.sync_peers();
        }
        if let Some(w) = watch {
            let _ = w.send(Outcome::Authenticated);
        }
        // An attempt that adopted the other device's offer hears about it through its own channel.
        if let Some(a) = attempt {
            let st = self.state.lock().unwrap();
            if let Some(p) = st.pairing.as_ref().filter(|p| p.id == a && p.adopted == Some(auth.session)) {
                p.wake.notify_one();
            }
        }
        if auth.paired {
            self.state.lock().unwrap().pairing.take_if(|p| Some(p.id) == attempt);
        }
        self.ensure_loop(&device);
        true
    }

    fn event(&self, event: session::Event) {
        // A file of a folder the phone's files feature sends or receives: its own bookkeeping, no file events for the host.
        if let session::Event::FileIncoming { transfer, .. } | session::Event::FileProgress { transfer, .. } | session::Event::FileDone { transfer, .. } | session::Event::FileFailed { transfer, .. } = &event {
            if crate::phone_files::owns(self, *transfer) {
                match &event {
                    session::Event::FileIncoming { transfer, device_id, .. } => {
                        self.state.lock().unwrap().transfers.insert(*transfer, device_id.clone());
                    }
                    session::Event::FileDone { transfer, .. } | session::Event::FileFailed { transfer, .. } => {
                        self.state.lock().unwrap().transfers.remove(transfer);
                    }
                    _ => {}
                }
                crate::phone_files::file_event(self, event);
                return;
            }
        }
        match event {
            session::Event::Code { session, device_id, name, code, platform } => {
                self.invite_code_shown(session, &name, platform);
                let pairing = {
                    let mut st = self.state.lock().unwrap();
                    let attempt = st.sessions.get_mut(&session).map(|l| {
                        l.code_shown = true;
                        l.device_id = Some(device_id.clone());
                        l.attempt
                    });
                    attempt.flatten().unwrap_or(session)
                };
                self.emit(Event::PairingCode { pairing, device_id, name, code });
            }
            session::Event::Features { device_id, mut features, .. } => {
                if self.trust.lock().unwrap().get(&device_id).is_some_and(|d| d.guest) {
                    guest::mask(&mut features);
                }
                let battery = features.get("battery");
                let features_copy = features.clone();
                self.state.lock().unwrap().remote.insert(device_id.clone(), features.clone());
                self.emit(Event::Features { local: self.policy_for(&device_id), device_id: device_id.clone(), remote: features });
                if battery {
                    self.send_battery(&device_id);
                }
                self.send_presence(&device_id, true);
                self.send_media_state(&device_id, true);
                if features_copy.get(guest::FEATURE) {
                    self.send_guest_state(&device_id);
                }
                if features_copy.get(CONNECT_FEATURE) {
                    self.send_addresses(&device_id);
                }
                self.phone_features_changed(&device_id);
                // Before other features find their feet: a list that says a device is gone counts from here on.
                self.account_ready(&device_id);
                self.account_check_waiting();
                self.sends_ready(&device_id);
            }
            session::Event::Battery { device_id, level, charging } => {
                self.state.lock().unwrap().battery.insert(device_id.clone(), (level, charging));
                self.emit(Event::Battery { device_id, level, charging });
            }
            session::Event::Find { device_id, ring } => self.emit(Event::FindRequested { device_id, ring }),
            session::Event::Payload { device_id, kind, plain } => self.payload(device_id, kind, &plain),
            session::Event::GuestFile { transfer, device_id, name, size } => {
                self.state.lock().unwrap().transfers.insert(transfer, device_id.clone());
                self.emit(Event::GuestFile { transfer, device_id, name, size });
            }
            session::Event::GuestLimit { device_id } => {
                let first = !std::mem::replace(&mut self.guests.lock().unwrap().entry(device_id.clone()).or_default().limit_told, true);
                if first {
                    self.emit(Event::GuestLimit { device_id });
                }
            }
            session::Event::GuestText { device_id, text } => self.emit(Event::GuestText { device_id, text }),
            session::Event::GuestState { device_id, seconds_left } => self.guest_state(&device_id, seconds_left),
            session::Event::Quick { device_id, request } => self.quick(device_id, request),
            session::Event::FindAck { device_id, ringing } => {
                {
                    let mut st = self.state.lock().unwrap();
                    if ringing {
                        st.ringing.insert(device_id.clone());
                    } else {
                        st.ringing.remove(&device_id);
                    }
                }
                self.emit(Event::FindState { device_id, ringing });
            }
            session::Event::Clipboard { device_id, text, html, .. } => self.emit(Event::Clipboard { device_id, text, html }),
            session::Event::ClipboardResult { message_id, delivered, .. } => {
                let pending = self.state.lock().unwrap().pending.remove_entry(&message_id);
                match pending {
                    Some((_, (request, device_id, Pending::Clipboard))) => {
                        self.emit(Event::ClipboardSent { request, device_id, status: if delivered { SendStatus::Delivered } else { SendStatus::Rejected } });
                    }
                    Some((k, v)) => {
                        self.state.lock().unwrap().pending.insert(k, v);
                    }
                    None => {}
                }
            }
            session::Event::Ping { device_id } => self.emit(Event::Ping { device_id }),
            session::Event::PingAck { message_id, .. } => {
                let pending = self.state.lock().unwrap().pending.remove_entry(&message_id);
                match pending {
                    Some((_, (request, device_id, Pending::Ping))) => self.emit(Event::PingResult { request, device_id, status: SendStatus::Delivered }),
                    Some((k, v)) => {
                        self.state.lock().unwrap().pending.insert(k, v);
                    }
                    None => {}
                }
            }
            session::Event::QuickResult { device_id, request_id, accepted, opened } => {
                crate::media::answered(self, &device_id, &request_id, accepted);
                let mut st = self.state.lock().unwrap();
                // Only the device the link went to can answer for it.
                if st.pending.get(&request_id).is_some_and(|p| p.2 == Pending::Link && p.1 == device_id) {
                    let (request, device_id, _) = st.pending.remove(&request_id).unwrap();
                    drop(st);
                    self.emit(Event::LinkSent { request, device_id, status: if accepted { SendStatus::Delivered } else { SendStatus::Rejected }, opened });
                }
            }
            session::Event::Link { device_id, url } => self.emit(Event::Link { device_id, url, open: false }),
            session::Event::FileIncoming { transfer, device_id, name, size, mime } => {
                self.state.lock().unwrap().transfers.insert(transfer, device_id.clone());
                self.emit(Event::FileIncoming { transfer, device_id, name, size, mime });
            }
            session::Event::FileProgress { transfer, device_id, incoming, bytes, total } => self.emit(Event::FileProgress { transfer, device_id, incoming, bytes, total }),
            session::Event::FileDone { transfer, device_id, incoming, name, path, size } => {
                self.state.lock().unwrap().transfers.remove(&transfer);
                if !incoming {
                    self.sends_ended(transfer, None);
                }
                self.emit(Event::FileDone { transfer, device_id, incoming, name, path, size });
            }
            session::Event::FileFailed { transfer, device_id, incoming, name, reason } => {
                self.state.lock().unwrap().transfers.remove(&transfer);
                if incoming {
                    self.emit(Event::FileFailed { transfer, device_id, incoming, name, reason });
                } else {
                    self.send_failed(transfer, device_id, name, &reason);
                }
            }
            session::Event::Closed { session, device_id, reason, authenticated, paired, answered } => self.closed(session, device_id, reason, authenticated, paired, answered),
        }
    }
}

impl Inner {
    fn closed(&self, session: u64, device_id: Option<String>, reason: String, authenticated: bool, paired: bool, answered: bool) {
        let mut st = self.state.lock().unwrap();
        let Some(live) = st.sessions.remove(&session) else { return };
        let mut disconnected = None;
        if let Some(id) = device_id.clone().or(live.device_id.clone()) {
            if st.connected.get(&id) == Some(&session) {
                st.connected.remove(&id);
                st.remote.remove(&id);
                st.battery.remove(&id);
                st.ringing.remove(&id);
                st.presence.remove(&id);
                st.media_sent.remove(&id);
                st.guests_ending.remove(&id);
                disconnected = Some(id);
            }
        }
        if st.incoming_pairing == Some(session) {
            st.incoming_pairing = None;
        }
        let failed: Vec<(String, u64, String, Pending)> = match &disconnected {
            Some(id) => st.pending.iter().filter(|(_, v)| &v.1 == id).map(|(k, v)| (k.clone(), v.0, v.1.clone(), v.2)).collect(),
            None => vec![],
        };
        for (k, ..) in &failed {
            st.pending.remove(k);
        }
        let adopted_by = live.attempt.and_then(|a| st.pairing.as_ref().filter(|p| p.id == a && p.adopted == Some(session)).map(|p| p.wake.clone()));
        let loop_notify = disconnected.as_ref().and_then(|id| st.loops.get(id).cloned());
        drop(st);
        if let Some(w) = &live.watch {
            let _ = w.send(Outcome::Closed { reason: reason.clone(), answered });
        }
        if let Some(wake) = adopted_by {
            // The other device's own offer that this end answered ended: before its code, the parked pairing
            // goes on; after it, the pairing is over.
            if live.code_shown {
                self.emit(Event::PairingFinished { pairing: live.attempt.unwrap(), device_id: device_id.clone(), name: None, ok: false, reason: reason.clone() });
                self.state.lock().unwrap().pairing.take_if(|p| Some(p.id) == live.attempt);
            } else if let Some(a) = self.state.lock().unwrap().pairing.as_mut().filter(|p| Some(p.id) == live.attempt) {
                a.adopted = None;
            }
            wake.notify_one();
        }
        for (_, request, device, what) in failed {
            self.emit(answer(what, request, device, SendStatus::Failed));
        }
        // An offer this end answered that ended before pairing finished.
        if !authenticated {
            self.invite_session_ended(session, &reason);
        }
        if !authenticated && paired && answered && !live.dialled && live.attempt.is_none() {
            self.emit(Event::PairingFinished { pairing: session, device_id: device_id.clone(), name: None, ok: false, reason: reason.clone() });
        }
        self.connect.lock().unwrap().tunnels.remove(&session);
        if disconnected.is_some() && self.connect.lock().unwrap().node.is_some() {
            self.sync_peers();
        }
        if let Some(id) = disconnected {
            crate::phone::disconnected(self, &id);
            if !live.replaced && !self.waiting_devices().contains(&id) {
                self.emit(Event::Disconnected { device_id: id.clone(), reason });
            }
            if let Some(n) = loop_notify {
                n.notify_one();
            }
        }
    }
}

/// Guests (guest.rs, docs/protocol.md "Guests").
impl Inner {
    /// The time guests end by: the wall clock, never running backwards.
    fn guest_now(&self) -> u64 {
        self.guest_clock.lock().unwrap().now(now_ms(), guest::counter_ms())
    }

    /// A guest without an end time (a damaged record) is over.
    fn guest_phase(&self, d: &TrustedDevice) -> guest::Phase {
        d.expires_at.map_or(guest::Phase::Over, |end| guest::phase(self.guest_now(), end))
    }

    /// When a folder is offered again to a device that answered `busy`: the first wait, and the longest.
    pub(crate) fn busy_retry(&self) -> (Duration, Duration) {
        self.busy_retry.lock().unwrap().unwrap_or((Duration::from_secs(5), Duration::from_secs(60)))
    }

    /// The iOS app has no guest screens yet, so it does not ask for texts it would acknowledge and never show. `guest.state`
    /// comes without the key, so an iPhone that is someone's guest still ends and cleans up on time.
    fn shows_guests(&self) -> bool {
        self.platform != "ios"
    }

    fn guest_is_own(&self, device_id: &str) -> bool {
        self.trust.lock().unwrap().get(device_id).is_some_and(|d| d.own_ends_at.is_some())
    }

    /// Every five seconds: remembers the time, starts the grace period of a guest whose time is up, and deletes it once
    /// nothing is moving or the grace period is over. The session refuses new things from the end time on by itself.
    fn guest_tick(&self) {
        let now = self.guest_now();
        let guests: Vec<(String, u64)> = {
            let mut trust = self.trust.lock().unwrap();
            let ids: Vec<(String, u64)> = trust.all().iter().filter(|d| d.guest).map(|d| (d.device_id.clone(), d.expires_at.unwrap_or(0))).collect();
            let mut save = false;
            for (id, _) in &ids {
                if let Some(d) = trust.get_mut(id).filter(|d| now.saturating_sub(d.guest_seen_at.unwrap_or(0)) >= 60_000) {
                    d.guest_seen_at = Some(now);
                    save = true;
                }
            }
            if save {
                let _ = trust.save(self.storage.as_ref());
            }
            ids
        };
        for (id, end) in guests {
            match guest::phase(now, end) {
                guest::Phase::Open => {}
                guest::Phase::Ending => {
                    let (handle, first, moving) = {
                        let mut st = self.state.lock().unwrap();
                        let handle = st.connected.get(&id).and_then(|s| st.sessions.get(s)).map(|l| l.handle.clone());
                        let first = handle.is_some() && st.guests_ending.insert(id.clone());
                        (handle, first, st.transfers.values().any(|d| *d == id))
                    };
                    match handle {
                        Some(handle) if first => {
                            handle.guest_ending();
                            self.send_policy(&id);
                            self.emit(Event::GuestChanged { device_id: id });
                        }
                        Some(_) if moving => {}
                        _ => {
                            let _ = self.remove_guest(&id, false);
                        }
                    }
                }
                guest::Phase::Over => {
                    let _ = self.remove_guest(&id, false);
                }
            }
        }
    }

    /// Tells a device that knows guests how long is left, when this device chose guest.
    fn send_guest_state(&self, device_id: &str) {
        let now = self.guest_now();
        let Some(end) = self.trust.lock().unwrap().get(device_id).and_then(|d| d.own_ends_at) else { return };
        // Rounded up, so 0 only ever means it ended.
        let seconds = end.saturating_sub(now).div_ceil(1_000).clamp(1, guest::MAX_MS / 1_000);
        let _ = self.encrypted_to_peer(device_id, guest::FEATURE, guest::STATE, guest::state_payload(seconds).into_bytes(), true);
    }

    /// `guest.state` from the other device: it chose guest, so this side becomes a guest link too, ends when that one
    /// does (or earlier, by this side's own choice) and cleans up. It can only take away what that device had here.
    fn guest_state(&self, device_id: &str, seconds_left: u64) {
        if seconds_left == 0 {
            if self.trust.lock().unwrap().get(device_id).is_some_and(|d| d.guest) {
                let _ = self.remove_guest(device_id, true);
            }
            return;
        }
        if self.ignores_guest.load(Ordering::Relaxed) {
            return;
        }
        let now = self.guest_now();
        let became = {
            let mut trust = self.trust.lock().unwrap();
            let Some(d) = trust.get_mut(device_id) else { return };
            let became = !d.guest;
            d.guest = true;
            d.peer_ends_at = Some(guest::ends_at(now, seconds_left));
            d.expires_at = guest::earliest(d.own_ends_at, d.peer_ends_at);
            d.guest_seen_at = Some(now);
            // Nothing a permanent device had stays: its switches, and what Connect away from home learned.
            d.features.clear();
            d.pair_secret = None;
            d.learned_port = None;
            d.learned.clear();
            let _ = trust.save(self.storage.as_ref());
            became
        };
        if became {
            if let Some(remote) = self.state.lock().unwrap().remote.get_mut(device_id) {
                guest::mask(remote);
            }
            // A guest resumes nothing: what waited to go on for it, or was kept of what it sent, goes.
            {
                let mut store = self.resume.lock().unwrap();
                let gone = store.forget(device_id);
                self.partials_changed(&store, gone);
            }
            self.sends_forget(device_id);
            crate::phone_files::forgotten(self, device_id);
            if self.connect.lock().unwrap().node.is_some() {
                self.sync_peers();
            }
            self.send_policy(device_id);
            self.phone_features_changed(device_id);
        }
        self.emit(Event::GuestChanged { device_id: device_id.to_string() });
    }

    /// The end of a guest link: the other device hears it (when it knows guests), then the record, the key and the
    /// usage go and the session closes.
    fn remove_guest(&self, device_id: &str, by_peer: bool) -> Result<(), ClientError> {
        if !by_peer {
            let _ = self.encrypted_to_peer(device_id, guest::FEATURE, guest::STATE, guest::state_payload(0).into_bytes(), true);
        }
        let name = self.remove_device(device_id, "guest_ended")?;
        self.guests.lock().unwrap().remove(device_id);
        self.emit(Event::GuestEnded { device_id: device_id.to_string(), name, by_peer });
        Ok(())
    }

    /// Deletes a device's pin, switches, addresses and partial files, and closes its sessions. Returns its name.
    fn remove_device(&self, device_id: &str, why: &'static str) -> Result<String, ClientError> {
        let (removed, name, saved, waiting) = {
            let mut trust = self.trust.lock().unwrap();
            let (name, waiting) = trust.get(device_id).map(|d| (d.name.clone(), d.waiting())).unwrap_or_default();
            let removed = trust.remove(device_id);
            let saved = if removed { trust.save(self.storage.as_ref()) } else { Ok(()) };
            (removed, name, saved, waiting)
        };
        if !removed {
            return Err(ClientError::UnknownDevice);
        }
        let id = device_id.to_ascii_lowercase();
        {
            let mut store = self.resume.lock().unwrap();
            let gone = store.forget(&id);
            self.partials_changed(&store, gone);
        }
        {
            let mut st = self.state.lock().unwrap();
            for l in st.sessions.values().filter(|l| l.device_id.as_deref() == Some(id.as_str())) {
                l.handle.close(why);
            }
            if let Some(n) = st.loops.remove(&id) {
                n.notify_one();
            }
            st.wanted.remove(&id);
            st.held.remove(&id);
            st.guests_ending.remove(&id);
        }
        crate::phone::forgotten(self, &id);
        self.sends_forget(&id);
        // The host never saw a device that waited for a check.
        if !waiting {
            self.emit(Event::TrustChanged { device_id: id, name: name.clone(), trusted: false });
        }
        // It is untrusted in memory and its sessions are closed whatever the disk did; the caller still hears about it.
        saved.map_err(ClientError::Storage)?;
        Ok(name)
    }

    /// The snapshot's `guest`: null for a permanent device.
    fn guest_json(&self, d: &TrustedDevice) -> Value {
        if !d.guest {
            return Value::Null;
        }
        let now = self.guest_now();
        let end = d.expires_at.unwrap_or(0);
        json!({
            "secondsLeft": end.saturating_sub(now).div_ceil(1_000),
            "ending": guest::phase(now, end) != guest::Phase::Open,
            // Chosen on this device: Extend and Accept all are offered here.
            "own": d.own_ends_at.is_some(),
            "acceptAll": self.guests.lock().unwrap().get(&d.device_id).is_some_and(|u| u.accept_all),
        })
    }
}

/// Notifications, codes and presence (docs/session-client.md).
impl Inner {
    pub(crate) fn encrypted_to(&self, device_id: &str, feature: &str, kind: &'static str, plaintext: String) -> Result<(), ClientError> {
        self.check()?;
        let (handle, _) = self.feature_session(device_id, feature)?;
        if handle.send_encrypted(kind, plaintext.into_bytes(), crate::crypto::uuid4()) {
            Ok(())
        } else {
            Err(ClientError::NotConnected)
        }
    }

    /// An encrypted message to a connected device that shows `feature`, whatever this device's own switch says now, with
    /// or without a messageId (screen.rs: `screen.stop` once Show phone screens went off here, and `screen.frame`).
    pub(crate) fn encrypted_to_peer(&self, device_id: &str, feature: &str, kind: &'static str, plaintext: Vec<u8>, message_id: bool) -> Result<(), ClientError> {
        self.check()?;
        let id = device_id.to_ascii_lowercase();
        if !self.state.lock().unwrap().remote.get(&id).is_some_and(|r| r.get(feature)) {
            return Err(ClientError::FeatureOff);
        }
        let handle = self.connected_session(&id)?;
        if handle.send_encrypted(kind, plaintext, if message_id { crate::crypto::uuid4() } else { String::new() }) {
            Ok(())
        } else {
            Err(ClientError::NotConnected)
        }
    }

    /// The device's latest feature map, while it is connected.
    pub(crate) fn remote_features(&self, device_id: &str) -> Option<FeatureMap> {
        self.state.lock().unwrap().remote.get(device_id).cloned()
    }

    /// The largest single file `device_id` (lowercase) takes now. Devices show files_large_draft1 only on protocol 2
    /// sessions; the session checks that again before it offers a file.
    pub(crate) fn file_limit(&self, device_id: &str) -> u64 {
        let remote = self.remote_features(device_id).is_some_and(|r| r.get(crate::transfer::LARGE_FEATURE));
        crate::transfer::max_file(remote && self.policy_for(device_id).get(crate::transfer::LARGE_FEATURE))
    }

    /// A connected device's session, whatever the switches.
    pub(crate) fn connected_handle(&self, device_id: &str) -> Option<Handle> {
        self.connected_session(device_id).ok()
    }

    /// Hands a hashed file to a device's session (the phone's files feature sends folders this way). False when it is
    /// not connected.
    pub(crate) fn send_hashed_file(&self, device_id: &str, file: OutgoingFile) -> bool {
        let Some(handle) = self.connected_handle(device_id) else { return false };
        let transfer = file.transfer;
        self.state.lock().unwrap().transfers.insert(transfer, device_id.to_string());
        if handle.send_file(file) {
            return true;
        }
        self.state.lock().unwrap().transfers.remove(&transfer);
        false
    }

    /// Stops a transfer in either direction (the session tells the other device).
    pub(crate) fn cancel_transfer(&self, transfer: u64) {
        let device = self.state.lock().unwrap().transfers.get(&transfer).cloned();
        if let Some(handle) = device.and_then(|d| self.connected_handle(&d)) {
            handle.cancel_file(transfer);
        }
    }

    /// The screen control contract's connection nonce of the device's current session (screen.rs).
    pub(crate) fn screen_connection(&self, device_id: &str) -> Option<[u8; 16]> {
        self.connected_session(device_id).ok()?.screen_connection()
    }

    /// Either side's switches changed for a device: each phone feature looks again.
    fn phone_features_changed(&self, device_id: &str) {
        crate::phone::features_changed(self, device_id);
    }

    /// presence.state to one device that shows device presence at both ends: when the state changed, every ten
    /// seconds as a keepalive (the phone forgets a sample after 20), or at once (`force`, after its features arrive).
    fn send_presence(&self, device_id: &str, force: bool) {
        use crate::notifications::{presence_payload, Presence, PRESENCE};
        let Ok((handle, _)) = self.feature_session(device_id, PRESENCE) else { return };
        let presence = *self.activity.lock().unwrap();
        let payload = {
            let mut st = self.state.lock().unwrap();
            let Some(&session) = st.connected.get(device_id) else { return };
            let entry = st.presence.entry(device_id.to_string()).or_insert((session, 0, Instant::now() - Duration::from_secs(60), Presence::Unknown));
            if entry.0 != session {
                *entry = (session, 0, Instant::now() - Duration::from_secs(60), Presence::Unknown);
            }
            // Active idle seconds change every sample; the class (active, idle, locked) is what counts as a change.
            let class = |p: Presence| match p {
                Presence::Input { idle } if idle < 120 => 0,
                Presence::Input { .. } => 1,
                Presence::Locked => 2,
                Presence::Unknown => 3,
            };
            let due = force || entry.1 == 0 || class(entry.3) != class(presence) || entry.2.elapsed() >= Duration::from_secs(10);
            if !due {
                return;
            }
            entry.1 += 1;
            entry.2 = Instant::now();
            entry.3 = presence;
            presence_payload(entry.1, presence)
        };
        handle.send_encrypted("presence.state", payload.into_bytes(), crate::crypto::uuid4());
    }

    /// media.state to one device that shows Media at both ends: when it changed, every ten seconds while playing, or
    /// at once (`force`, after its features arrive).
    fn send_media_state(&self, device_id: &str, force: bool) {
        if self.media_viewer.load(Ordering::Relaxed) {
            return;
        }
        let Ok((handle, _)) = self.feature_session(device_id, "media") else { return };
        let payload = match self.media.lock().unwrap().clone() {
            Some(p) => p,
            None => crate::quick::media_state_payload(r#"{"player":"Off","detail":"Nothing is playing on this computer","controls":[]}"#).unwrap_or_default(),
        };
        {
            let mut st = self.state.lock().unwrap();
            let playing = payload.contains("\"playing\":true");
            let due = match st.media_sent.get(device_id) {
                None => true,
                Some((last, at)) => force || *last != payload || (playing && at.elapsed() >= Duration::from_secs(10)),
            };
            if !due {
                return;
            }
            st.media_sent.insert(device_id.to_string(), (payload.clone(), Instant::now()));
        }
        handle.send_encrypted("media.state", payload.into_bytes(), crate::crypto::uuid4());
    }

    /// A link or a media command from a device.
    fn quick(&self, device_id: String, r: crate::quick::Request) {
        let handle = self.connected_session(&device_id).ok();
        let reply = |payload: String| {
            if let Some(handle) = &handle {
                handle.send_encrypted("quick.result", payload.into_bytes(), crate::crypto::uuid4());
            }
        };
        match r.feature.as_str() {
            // A link the device asks to open at once (the session handed over only those, with Links and
            // links_open_draft1 on here): opened now unless Open links right away is off or one opened in the last 3 s.
            "links" => {
                let url = r.value.trim().to_string();
                let now = self.links_open.load(Ordering::Relaxed) && {
                    let mut st = self.state.lock().unwrap();
                    let recent = st.opened_links.get(&device_id).is_some_and(|t| t.elapsed() < Duration::from_secs(3));
                    if !recent {
                        st.opened_links.insert(device_id.clone(), Instant::now());
                    }
                    !recent
                };
                self.emit(Event::Link { device_id, url, open: now });
                reply(crate::quick::result_payload(&r.request_id, "links", true, Some(now), None))
            }
            "media" => {
                let command = crate::quick::media_command(&r.action, &r.value).filter(|_| self.policy_for(&device_id).get("media") && !self.media_viewer.load(Ordering::Relaxed));
                match command {
                    Some((action, value)) => self.emit(Event::MediaCommand { device_id, request_id: r.request_id, action, value }),
                    None => reply(crate::quick::result_payload(&r.request_id, "media", false, None, None)),
                }
            }
            _ => {}
        }
    }

    /// A notification, codes or phone feature message the session opened.
    fn payload(&self, device_id: String, kind: &str, plain: &[u8]) {
        use crate::notifications as n;
        if let Some(spec) = crate::phone::incoming(kind) {
            crate::phone::receive(self, spec.area, &device_id, kind, plain);
            return;
        }
        if self.simulating.load(Ordering::Relaxed) && crate::sim::receive(self, &device_id, kind, plain) {
            return;
        }
        match kind {
            "connect.addresses" => self.connect_addresses(&device_id, plain),
            "connect.setup" => self.connect_setup(&device_id, plain),
            "connect.setup.ack" => {}
            "notifications.post" => {
                let routing = self.policy_for(&device_id).get(n::ROUTING) && self.state.lock().unwrap().remote.get(&device_id).is_some_and(|r| r.get(n::ROUTING));
                let Some(mut notification) = n::decode_post(plain, routing) else { return };
                let (sms, email) = *self.codes.lock().unwrap();
                if sms {
                    let fields = bridgey_codes::NotificationFields {
                        package_name: notification.package_name.clone(),
                        sms_default_app: notification.sms_default_app,
                        redacted: notification.redacted,
                        text: notification.text.clone(),
                        email_app: notification.email_app,
                        preview: notification.preview.clone(),
                        email_codes: email,
                    };
                    notification.code = crate::codes::find(&fields, &notification.title, &notification.application_name);
                }
                // A text or call from a number the phone showed no name for: the contact kept here (phonebook.rs).
                if let Some(name) = crate::phonebook::name_for(self, &device_id, &notification.title) {
                    notification.title = name;
                }
                self.emit(Event::Notification { device_id, notification: Box::new(notification) });
            }
            "notifications.remove" => {
                if let Some((notification_id, call_ended)) = n::decode_remove(plain) {
                    self.emit(Event::NotificationRemoved { device_id, notification_id, call_ended });
                }
            }
            "codes.status" => {
                if let Some(status) = n::decode_codes_status(plain) {
                    self.emit(Event::CodesStatus { device_id, status });
                }
            }
            "codes.advertise" | "codes.advertise_stop" => {
                if let Some((service_uuid, linked)) = n::decode_advertise(plain) {
                    self.emit(Event::CodesAdvertise { device_id, service_uuid, start: kind == "codes.advertise", linked: linked.unwrap_or(false) });
                }
            }
            _ => {}
        }
    }
}

/// The event that answers a send: its result, whatever the send was.
fn answer(what: Pending, request: u64, device_id: String, status: SendStatus) -> Event {
    match what {
        Pending::Clipboard => Event::ClipboardSent { request, device_id, status },
        Pending::Ping => Event::PingResult { request, device_id, status },
        Pending::Link => Event::LinkSent { request, device_id, status, opened: false },
    }
}


/// Connect away from home: the core's node, tunnels, pair secrets and the addresses devices learn from each other
/// (docs/connect-anywhere.md, rust/cli/src/daemon.rs runs the same for the agent).
impl Inner {
    fn start_connect(&self, control_url: Option<&str>) -> Result<(), ClientError> {
        if self.connect.lock().unwrap().node.is_some() {
            return Ok(());
        }
        let key = crate::trust::node_key(self.storage.as_ref()).map_err(ClientError::Storage)?;
        let state = self.storage.load("connect-state").ok().flatten().and_then(|b| serde_json::from_slice(&b).ok());
        let config = bridgey_connect::node::StartConfig {
            port: 42_458,
            control_url: control_url.map(str::trim).filter(|u| !u.is_empty()).map(str::to_string),
            app: format!("bridgey-rr/{} {}", env!("CARGO_PKG_VERSION"), self.platform),
            node_key: crate::crypto::b64url(&key.public_raw()),
            relay_only: false,
            state,
            relay_keepalive_s: 25,
            bbr: false,
        };
        let has_control = config.control_url.is_some();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let sink: bridgey_connect::node::EventSink = Arc::new(move |e: String| {
            let _ = tx.send(e);
        });
        let (done, wait) = std::sync::mpsc::channel();
        self.rt.spawn(async move {
            let _ = done.send(bridgey_connect::node::Node::start(config, sink).await);
        });
        let node = wait.recv().map_err(|_| ClientError::Stopped)?.map_err(ClientError::Io)?;
        {
            let mut c = self.connect.lock().unwrap();
            c.node = Some(node);
            c.control_url = control_url.map(str::trim).filter(|u| !u.is_empty()).map(str::to_string);
            c.presence = if has_control { "connecting" } else { "disabled" }.into();
        }
        let me = self.me.clone();
        let key = Arc::new(key);
        self.rt.spawn(async move {
            while let Some(text) = rx.recv().await {
                let Some(inner) = me.upgrade() else { return };
                inner.node_event(&text, &key);
            }
        });
        self.sync_peers();
        self.emit_connect_state();
        Ok(())
    }

    fn stop_connect(&self) {
        self.shutdown_connect();
        self.emit_connect_state();
    }

    fn shutdown_connect(&self) {
        let node = {
            let mut c = self.connect.lock().unwrap();
            c.presence = "off".into();
            c.online.clear();
            c.node.take()
        };
        if let Some(node) = node {
            let (done, wait) = std::sync::mpsc::channel();
            self.rt.spawn(async move {
                node.shutdown().await;
                let _ = done.send(());
            });
            let _ = wait.recv_timeout(Duration::from_secs(5));
        }
    }

    /// The control service the running node uses, or None while Connect away from home is off or has none.
    pub(crate) fn connect_service(&self) -> Option<String> {
        let c = self.connect.lock().unwrap();
        c.node.as_ref()?;
        c.control_url.clone()
    }

    fn emit_connect_state(&self) {
        let (state, online) = {
            let c = self.connect.lock().unwrap();
            (c.presence.clone(), c.online.clone())
        };
        self.emit(Event::ConnectState { state, online });
    }

    /// The core's list of paired devices: those with a pair secret, their learned addresses, and whether a session
    /// is up already (then the node does not race for one).
    pub(crate) fn sync_peers(&self) {
        let Some(node) = self.connect.lock().unwrap().node.clone() else { return };
        let (connected, held): (HashSet<String>, HashSet<String>) = {
            let st = self.state.lock().unwrap();
            (st.connected.keys().cloned().collect(), st.held.clone())
        };
        // Before the trust lock: everything else takes the state's lock first.
        let invite = self.invite_peer();
        let list: Vec<bridgey_connect::node::PeerConfig> = self
            .trust
            .lock()
            .unwrap()
            .all()
            .iter()
            // Guests work on the same network only.
            .filter(|d| !d.guest && !held.contains(&d.device_id))
            .filter_map(|d| {
                let secret = d.pair_secret.clone()?;
                let port = d.learned_port.unwrap_or(DEFAULT_PORT);
                let addresses = d.learned.iter().map(|a| bridgey_connect::node::Learned { a: a.a.clone(), p: port, kind: a.kind.clone(), vpn: a.vpn.clone() }).collect();
                Some(bridgey_connect::node::PeerConfig {
                    id: d.device_id.clone(),
                    side: bridgey_connect_proto::derive::side(&self.local.device_id, &d.device_id),
                    pair_secret: secret,
                    addresses,
                    connected: connected.contains(&d.device_id),
                    invite: false,
                    invite_version: 0,
                })
            })
            .chain(invite)
            .collect();
        let _guard = self.rt.enter();
        if let Err(e) = node.set_peers(list) {
            self.emit(Event::Error { text: format!("connect: {e}") });
        }
    }

    fn node_event(&self, text: &str, key: &crate::crypto::SigningKey) {
        let Ok(e) = serde_json::from_str::<Value>(text) else { return };
        let Some(node) = self.connect.lock().unwrap().node.clone() else { return };
        match e["e"].as_str().unwrap_or("") {
            "sign" => {
                let data = e["data"].as_str().and_then(crate::crypto::unb64).unwrap_or_default();
                node.sign_result(e["id"].as_u64().unwrap_or(0), Some(key.sign(&data)));
            }
            "tunnel" => self.on_tunnel(&e, &node),
            "presence" => {
                {
                    let mut c = self.connect.lock().unwrap();
                    c.presence = e["state"].as_str().unwrap_or("").chars().take(16).collect();
                    c.online = e["peers"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default();
                }
                self.emit_connect_state();
            }
            "state" => {
                let _ = self.storage.store("connect-state", e["state"].to_string().as_bytes());
            }
            "timing" => {
                let mut c = self.connect.lock().unwrap();
                if c.trace.len() == 64 {
                    c.trace.pop_front();
                }
                c.trace.push_back(text.chars().take(400).collect());
            }
            _ => {}
        }
    }

    /// A tunnel the core brought up: connect to its loopback bridge, hand over its token, and run a protocol 2 reconnect
    /// on it (the QUIC client dials, as on the local network).
    fn on_tunnel(&self, e: &Value, node: &Arc<bridgey_connect::node::Node>) {
        let tunnel = e["tunnel"].as_str().unwrap_or("").to_string();
        let port = e["port"].as_u64().unwrap_or(0) as u16;
        let token = e["token"].as_str().unwrap_or("").to_string();
        let exporter = e["exporter"].as_str().unwrap_or("").to_string();
        let quic_client = e["quicClient"].as_bool().unwrap_or(false);
        if let Some(label) = e["peer"].as_str().filter(|p| p.starts_with(bridgey_connect_proto::invite::LABEL_PREFIX)) {
            let session = self.next_id();
            match self.claim_invite(label, quic_client, session) {
                Some((id, invite)) => self.run_tunnel(node, session, port, token, tunnel, exporter, if quic_client { Role::Pair } else { Role::Accept }, quic_client, Some(id), None, Some(invite)),
                None => node.close_tunnel(&tunnel),
            }
            return;
        }
        let peer = e["peer"].as_str().map(|p| p.to_ascii_lowercase()).filter(|p| self.trust.lock().unwrap().get(p).is_some_and(|d| !d.guest));
        let role = match (quic_client, &peer) {
            (true, Some(p)) => Role::Reconnect { device_id: p.clone() },
            (true, None) => {
                node.close_tunnel(&tunnel);
                return;
            }
            (false, _) => Role::Accept,
        };
        self.run_tunnel(node, self.next_id(), port, token, tunnel, exporter, role, quic_client, None, peer, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn run_tunnel(&self, node: &Arc<bridgey_connect::node::Node>, session: u64, port: u16, token: String, tunnel: String, exporter: String, role: Role, quic_client: bool, attempt: Option<u64>, peer: Option<String>, invite: Option<session::InviteTunnel>) {
        let me = self.arc();
        let node = node.clone();
        self.rt.spawn(async move {
            use tokio::io::AsyncWriteExt;
            let Ok(Ok(mut stream)) = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(("127.0.0.1", port))).await else {
                node.close_tunnel(&tunnel);
                me.invite_session_ended(session, "unreachable");
                return;
            };
            if stream.write_all(format!("{token}\n").as_bytes()).await.is_err() {
                node.close_tunnel(&tunnel);
                me.invite_session_ended(session, "unreachable");
                return;
            }
            let handle = session::spawn_on(session, stream, role, me.clone(), Some(session::Tunnel { id: tunnel.clone(), exporter, invite }));
            me.connect.lock().unwrap().tunnels.insert(session, tunnel);
            me.register(session, handle, quic_client, attempt, peer, None);
        });
    }

    /// This device's addresses and UDP port, and the pair check, to a device that shows Connect away from home.
    fn send_addresses(&self, device_id: &str) {
        let Some(node) = self.connect.lock().unwrap().node.clone() else { return };
        let Ok((handle, _)) = self.feature_session(device_id, CONNECT_FEATURE) else { return };
        let reply = node.addresses();
        let addrs: Vec<Value> = reply["addrs"].as_array().cloned().unwrap_or_default().into_iter().take(16).collect();
        let mut payload = json!({"version": 1, "port": reply["port"], "addrs": addrs});
        let secret = self.trust.lock().unwrap().get(device_id).and_then(|d| d.pair_secret.clone());
        if let Some(s) = secret.as_deref().and_then(crate::crypto::unb64) {
            payload["pairCheck"] = json!(bridgey_connect_proto::derive::pair_check(&s));
        }
        handle.send_encrypted("connect.addresses", payload.to_string().into_bytes(), crate::crypto::uuid4());
    }

    fn send_setup(&self, device_id: &str, contribution: &[u8; 32], rotate: bool) {
        if let Ok((handle, _)) = self.feature_session(device_id, CONNECT_FEATURE) {
            let payload = json!({"version": 1, "contribution": crate::crypto::b64(contribution), "rotate": rotate});
            handle.send_encrypted("connect.setup", payload.to_string().into_bytes(), crate::crypto::uuid4());
        }
    }

    /// connect.addresses: keep the device's addresses; when the pair checks differ (or either side has none), the
    /// lower device ID starts connect.setup.
    fn connect_addresses(&self, device_id: &str, plain: &[u8]) {
        let Ok(Value::Object(p)) = serde_json::from_slice::<Value>(plain) else { return };
        if p.get("version").and_then(Value::as_i64) != Some(1) {
            return;
        }
        let port = p.get("port").and_then(Value::as_u64).filter(|v| (1..=65_535).contains(v)).unwrap_or(42_458) as u16;
        let addrs: Vec<crate::trust::LearnedAddress> = p
            .get("addrs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        let ip = x.get("a")?.as_str()?.parse::<IpAddr>().ok()?;
                        let kind = x.get("kind")?.as_str().filter(|k| ["lan", "vpn", "public6"].contains(k))?;
                        let vpn = x.get("vpn").and_then(Value::as_str).filter(|v| ["tailscale", "other"].contains(v)).map(str::to_string);
                        Some(crate::trust::LearnedAddress { a: ip.to_string(), kind: kind.to_string(), vpn })
                    })
                    .take(16)
                    .collect()
            })
            .unwrap_or_default();
        let theirs = p.get("pairCheck").and_then(Value::as_str).map(str::to_string);
        let mine = {
            let mut trust = self.trust.lock().unwrap();
            let Some(d) = trust.get_mut(device_id) else { return };
            let changed = d.learned_port != Some(port) || d.learned != addrs;
            d.learned_port = Some(port);
            d.learned = addrs;
            let mine = d.pair_secret.as_deref().and_then(crate::crypto::unb64).map(|s| bridgey_connect_proto::derive::pair_check(&s));
            if changed {
                let _ = trust.save(self.storage.as_ref());
            }
            mine
        };
        self.sync_peers();
        if (mine.is_none() || mine != theirs) && self.local.device_id.as_str() < device_id {
            let contribution = crate::crypto::random::<32>();
            self.connect.lock().unwrap().contributions.insert(device_id.to_string(), contribution);
            self.send_setup(device_id, &contribution, mine.is_some());
        }
    }

    /// connect.setup: answer with this side's contribution if it had not sent one, then both derive the pair secret
    /// (HKDF over both contributions, the lower device ID's first) and acknowledge.
    fn connect_setup(&self, device_id: &str, plain: &[u8]) {
        let Ok(Value::Object(p)) = serde_json::from_slice::<Value>(plain) else { return };
        if p.get("version").and_then(Value::as_i64) != Some(1) {
            return;
        }
        let Some(theirs) = p.get("contribution").and_then(Value::as_str).and_then(crate::crypto::unb64).filter(|c| c.len() == 32) else { return };
        let pending = self.connect.lock().unwrap().contributions.remove(device_id);
        let mine = match pending {
            Some(c) => c,
            None => {
                let c = crate::crypto::random::<32>();
                self.send_setup(device_id, &c, p.get("rotate").and_then(Value::as_bool).unwrap_or(false));
                c
            }
        };
        let local = self.local.device_id.as_str();
        let (low, high) = bridgey_connect_proto::derive::ordered(local, device_id);
        let (c_low, c_high) = if local < device_id { (mine.as_slice(), theirs.as_slice()) } else { (theirs.as_slice(), mine.as_slice()) };
        let secret = bridgey_connect_proto::derive::pair_secret(c_low, c_high, low, high);
        {
            let mut trust = self.trust.lock().unwrap();
            let Some(d) = trust.get_mut(device_id) else { return };
            d.pair_secret = Some(crate::crypto::b64(&secret));
            let _ = trust.save(self.storage.as_ref());
        }
        if let Ok((handle, _)) = self.feature_session(device_id, CONNECT_FEATURE) {
            handle.send_encrypted("connect.setup.ack", connect_setup_ack_payload().into_bytes(), crate::crypto::uuid4());
        }
        self.sync_peers();
    }
}
