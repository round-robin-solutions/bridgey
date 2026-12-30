//! One Bridgey session on a Connect anywhere tunnel (the core's loopback bridge), the way the apps run it
//! (PairingCoordinator.kt, SessionSecurity.kt): protocol 2 only, so every frame after pairing carries its
//! envelope tag and passes the replay window.
//!
//! - **Reconnect** to a paired device: the QUIC client offers its key (no commitment), the other side answers,
//!   both confirm without a prompt, signatures bind the tunnel's exporter and the pinned identity key.
//! - **Invite** (remote pairing, docs/protocol.md "agent devices"): this end is the responder of exactly one
//!   committed first pairing from a device it does not trust. The code is shown to the person at the terminal,
//!   who must confirm it; the transcript also binds the invite secret.
//!
//! Once authenticated the session also reads binary frames (files_fast_draft1, docs/protocol.md "Fast transfers"),
//! with the session client's codec (`bridgey_core::fast`) and its stream reader, and sends file chunks as binary
//! frames when the sender asks for them.

use crate::crypto::{self, Ephemeral, SigningKey};
use crate::wire::{read_frames, AbortOnDrop, Message, ReadFrame, MAX_FRAME, READ_BUDGET, READ_QUEUE};
use bridgey_core::fast;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};

const HEARTBEAT: Duration = Duration::from_secs(25);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(75);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const CODE_TIMEOUT: Duration = Duration::from_secs(120);
/// Between machines nobody reads a code, so both waits are short: 10 s to get to the code, then one more Tailscale
/// lookup at each end and the call back.
const MACHINE_START: Duration = Duration::from_secs(10);
const MACHINE_CODE: Duration = Duration::from_secs(20);
const MAX_BAD_FRAMES: u32 = 16;
const REPLAY_WINDOW: usize = 256;

#[derive(Clone, Debug)]
pub enum Mode {
    /// A paired device; `expected` is the device the core reached (the tunnel's peer).
    Reconnect { expected: Option<String> },
    /// One first pairing from an invite; the value is base64(SHA-256(invite secret)), or for an invite `v: 2` the hash of
    /// its link, with `second` set.
    Invite { invite_hash: String, second: Option<Second> },
    /// The joining end of an invite (`bridgey pair --join LINK`): this end commits, reveals and is the initiator, as
    /// the phone is. Its person compares the code too.
    Join { invite_hash: String, second: Option<Second> },
    /// Pairing over the tailnet (docs/mesh-and-codes.md, phase 2): this end dialled another device's address over
    /// plain TCP and makes a normal protocol 2 first pairing as the initiator (commit, reveal, the code at both ends).
    Dial,
    /// Pairing over the tailnet: this end allowed pairing (`bridgey pair --allow`) and answers exactly one committed
    /// first pairing from a device it does not trust, on a connection that came in over plain TCP.
    Listen,
    /// Trust between the person's own machines (machines.rs): [Dial] and [Listen] with the daemon confirming the code
    /// after Tailscale vouched for the other end. A device already paired may pair again, only with its pinned key.
    MachineDial,
    MachineListen,
}

/// An invite `v: 2` (docs/protocol.md "Invites for every device"): both ends say which kind of device they are and sign
/// both kinds. The joining end holds the inviter to the kind its link named.
#[derive(Clone, Debug, Default)]
pub struct Second {
    pub expected: Option<String>,
}

/// What this install signs as its own kind.
const OWN_PLATFORM: &str = "cli";

impl Mode {
    fn second(&self) -> Option<&Second> {
        match self {
            Mode::Invite { second, .. } | Mode::Join { second, .. } => second.as_ref(),
            _ => None,
        }
    }

    /// A first pairing over plain TCP: the transcript is `bridgey-auth-v1`, as on the local network.
    pub fn direct(&self) -> bool {
        matches!(self, Mode::Dial | Mode::Listen) || self.machine()
    }

    /// Confirmed by the daemon, not by a person.
    pub fn machine(&self) -> bool {
        matches!(self, Mode::MachineDial | Mode::MachineListen)
    }

    /// The end that commits first in a first pairing.
    fn commits(&self) -> bool {
        matches!(self, Mode::Join { .. } | Mode::Dial | Mode::MachineDial)
    }
}

pub struct Local {
    pub device_id: String,
    pub device_name: std::sync::RwLock<String>,
    pub identity: Arc<SigningKey>,
    pub identity_public: String,
}

impl Local {
    pub fn name(&self) -> String {
        self.device_name.read().unwrap().clone()
    }
}

/// A trusted device's pinned identity key, looked up when its confirm arrives.
pub type PinLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

#[derive(Clone, Debug)]
pub struct AuthPeer {
    pub device_id: String,
    pub name: String,
    pub identity_key: String,
    /// The kind of device it signed, with an invite `v: 2` only.
    pub platform: Option<String>,
}

pub enum Outgoing {
    /// An encrypted payload: kind, the plaintext, the messageId, and an optional outer transferId / sequence.
    Encrypted { kind: String, plaintext: Vec<u8>, message_id: String, transfer_id: Option<String>, sequence: Option<i64> },
    /// A files.chunk: outer transferId, sequence and a fresh messageId, and the encrypted chunk.
    Chunk { transfer_id: String, sequence: i64, plaintext: Vec<u8> },
    /// A file chunk as a binary frame (files_fast_draft1), sealed with the frame key.
    FastChunk { transfer_id: String, sequence: u64, plaintext: Vec<u8> },
    /// An outer-only message (acks, files.accept, ...); sessionId is filled in.
    Plain(Box<Message>),
    Close(&'static str),
}

#[derive(Clone)]
pub struct Handle {
    pub local_id: u64,
    tx: mpsc::UnboundedSender<Outgoing>,
}

impl Handle {
    pub fn send_encrypted(&self, kind: &str, plaintext: Vec<u8>, transfer_id: Option<String>) -> String {
        let message_id = crypto::uuid4();
        let _ = self.tx.send(Outgoing::Encrypted { kind: kind.into(), plaintext, message_id: message_id.clone(), transfer_id, sequence: None });
        message_id
    }

    /// Sends with a messageId chosen by the caller (it registered its reply keys first).
    pub fn send_json_id(&self, kind: &str, payload: &serde_json::Value, message_id: &str, transfer_id: Option<String>) -> bool {
        self.tx.send(Outgoing::Encrypted { kind: kind.into(), plaintext: payload.to_string().into_bytes(), message_id: message_id.into(), transfer_id, sequence: None }).is_ok()
    }

    pub fn send_raw_id(&self, kind: &str, plaintext: Vec<u8>, message_id: &str) -> bool {
        self.tx.send(Outgoing::Encrypted { kind: kind.into(), plaintext, message_id: message_id.into(), transfer_id: None, sequence: None }).is_ok()
    }

    pub fn send_json(&self, kind: &str, payload: &serde_json::Value) -> String {
        self.send_encrypted(kind, payload.to_string().into_bytes(), None)
    }


    pub fn send_chunk(&self, transfer_id: &str, sequence: i64, plaintext: Vec<u8>) -> bool {
        self.tx.send(Outgoing::Chunk { transfer_id: transfer_id.into(), sequence, plaintext }).is_ok()
    }

    /// A file chunk as a binary frame; only to a peer whose latest map shows files_fast_draft1.
    pub fn send_fast_chunk(&self, transfer_id: &str, sequence: u64, plaintext: Vec<u8>) -> bool {
        self.tx.send(Outgoing::FastChunk { transfer_id: transfer_id.into(), sequence, plaintext }).is_ok()
    }

    /// A transfer control message with nothing encrypted (`files.accept`, `files.chunk.ack`, `files.cancel`, ...).
    pub fn send_outer(&self, kind: &str, transfer_id: &str, sequence: Option<i64>) -> bool {
        let mut m = Message::new(kind, "");
        m.transfer_id = Some(transfer_id.into());
        m.sequence = sequence;
        self.tx.send(Outgoing::Plain(Box::new(m))).is_ok()
    }


    pub fn close(&self, why: &'static str) {
        let _ = self.tx.send(Outgoing::Close(why));
    }

    pub fn is_open(&self) -> bool {
        !self.tx.is_closed()
    }

    /// A handle with no session behind it: what goes out arrives on the receiver (tests).
    #[cfg(test)]
    pub fn for_tests(local_id: u64) -> (Handle, mpsc::UnboundedReceiver<Outgoing>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Handle { local_id, tx }, rx)
    }
}

/// What the daemon goes by when it confirms a pairing between machines itself.
pub struct Vouch {
    pub session_id: String,
    pub peer_id: String,
    /// At the listening end the key the peer has already proven; the dialling end confirms first and has None.
    pub peer_key: Option<String>,
    /// To end the session with a reason instead of a plain no.
    pub handle: Handle,
}

pub enum Event {
    /// Invite pairing: compare this code; answer through `confirm` (true to confirm). `machine` is set when the daemon
    /// answers instead of a person.
    Code { local_id: u64, code: String, peer_name: String, confirm: oneshot::Sender<bool>, machine: Option<Vouch> },
    Authenticated { local_id: u64, peer: AuthPeer, handle: Handle, invite: bool, direct: bool, tunnel: String },
    /// A frame that passed the tag and replay checks; `plaintext` when it had an encrypted payload that opened.
    Frame { local_id: u64, peer_id: String, message: Box<Message>, plaintext: Option<Vec<u8>> },
    /// A file chunk that came as a binary frame: its tag verified and its sequence rose for this transfer ID.
    Chunk { local_id: u64, peer_id: String, transfer_id: String, sequence: u64, data: Vec<u8> },
    Closed { local_id: u64, peer_id: Option<String>, reason: String, authenticated: bool },
}

struct State {
    id: String,
    initiated: bool,
    eph: Ephemeral,
    remote_eph: String,
    /// The kind the other end of an invite `v: 2` says it is.
    remote_platform: Option<String>,
    remote_id: String,
    remote_name: String,
    remote_protocol: i64,
    remote_commitment: Option<String>,
    prk: Option<[u8; 32]>,
    key: Option<[u8; 32]>,
    envelope: Option<[u8; 32]>,
    /// The binary frame key (files_fast_draft1), from the session key; protocol 2 only.
    fast_key: Option<[u8; 32]>,
    fast_replay: fast::ReplayGuard,
    local_confirmed: bool,
    remote_confirmed: bool,
    remote_identity: Option<String>,
    authenticated: bool,
    answered: bool,
    offers_seen: u32,
    bad_frames: u32,
    seen: HashSet<String>,
    order: VecDeque<String>,
    /// [Mode::MachineListen]: the code waits here until the peer proved its identity key, which the daemon asks about.
    held: Option<(String, oneshot::Sender<bool>)>,
}

pub struct Spec {
    pub local_id: u64,
    pub port: u16,
    pub token: String,
    pub exporter: String,
    pub tunnel: String,
    pub quic_client: bool,
    pub mode: Mode,
    /// A direct connection (Dial or Listen) instead of the core's loopback bridge.
    pub direct: Option<TcpStream>,
}

pub fn spawn(spec: Spec, local: Arc<Local>, pins: PinLookup, events: mpsc::UnboundedSender<Event>) {
    tokio::spawn(async move {
        let local_id = spec.local_id;
        let (reason, peer, authenticated) = match run(spec, local, pins, events.clone()).await {
            Ok((reason, peer, auth)) => (reason, peer, auth),
            Err((reason, peer, auth)) => (reason, peer, auth),
        };
        let _ = events.send(Event::Closed { local_id, peer_id: peer, reason, authenticated });
    });
}

type Outcome = (String, Option<String>, bool);

async fn run(mut spec: Spec, local: Arc<Local>, pins: PinLookup, events: mpsc::UnboundedSender<Event>) -> Result<Outcome, Outcome> {
    let fail = |r: &str| -> Outcome { (r.to_string(), None, false) };
    let stream = match spec.direct.take() {
        Some(direct) => direct,
        None => {
            let mut bridge = TcpStream::connect(("127.0.0.1", spec.port)).await.map_err(|_| fail("bridge"))?;
            bridge.write_all(format!("{}\n", spec.token).as_bytes()).await.map_err(|_| fail("bridge"))?;
            bridge
        }
    };
    let _ = stream.set_nodelay(true);
    let (read, mut write) = stream.into_split();
    let reader = BufReader::with_capacity(MAX_FRAME + 2, read);
    let (tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
    let mut st = State {
        id: if spec.quic_client { crypto::uuid4() } else { String::new() },
        initiated: spec.quic_client,
        eph: Ephemeral::generate(),
        remote_eph: String::new(),
        remote_platform: None,
        remote_id: String::new(),
        remote_name: String::new(),
        remote_protocol: 1,
        remote_commitment: None,
        prk: None,
        key: None,
        envelope: None,
        fast_key: None,
        fast_replay: fast::ReplayGuard::default(),
        local_confirmed: false,
        remote_confirmed: false,
        remote_identity: None,
        authenticated: false,
        answered: false,
        offers_seen: 0,
        bad_frames: 0,
        seen: HashSet::new(),
        order: VecDeque::new(),
        held: None,
    };
    let invite_hash = match &spec.mode {
        Mode::Invite { invite_hash, .. } | Mode::Join { invite_hash, .. } => Some(invite_hash.clone()),
        Mode::Reconnect { .. } | Mode::Dial | Mode::Listen | Mode::MachineDial | Mode::MachineListen => None,
    };
    if spec.quic_client && spec.mode.commits() {
        let mut offer = Message::new("pairing.offer", &st.id);
        offer.device_id = Some(local.device_id.clone());
        offer.device_name = Some(local.name());
        offer.commitment = Some(crypto::commitment(&st.id, &st.eph.public));
        offer.platform = spec.mode.second().map(|_| OWN_PLATFORM.into());
        offer.protocol_version = Some(crypto::PROTOCOL_VERSION);
        write_frame(&mut write, &offer).await.map_err(|_| fail("send"))?;
    } else if spec.quic_client {
        // Reconnects dial; an invite tunnel's QUIC client is the joining end.
        let Mode::Reconnect { expected: Some(expected) } = &spec.mode else { return Err(fail("no_peer_to_dial")) };
        let mut offer = Message::new("pairing.offer", &st.id);
        offer.device_id = Some(local.device_id.clone());
        offer.device_name = Some(local.name());
        offer.public_key = Some(st.eph.public.clone());
        offer.target_device_id = Some(expected.clone());
        offer.protocol_version = Some(crypto::PROTOCOL_VERSION);
        write_frame(&mut write, &offer).await.map_err(|_| fail("send"))?;
    }
    let (code_tx, mut code_rx) = mpsc::unbounded_channel::<bool>();
    let (start_limit, code_limit) = if spec.mode.machine() { (MACHINE_START, MACHINE_CODE) } else { (HANDSHAKE_TIMEOUT, CODE_TIMEOUT) };
    let handshake_deadline = tokio::time::sleep(start_limit);
    tokio::pin!(handshake_deadline);
    let mut code_deadline: Option<tokio::time::Instant> = None;
    let mut heartbeat = tokio::time::interval(HEARTBEAT);
    heartbeat.tick().await;
    let mut last_heard = tokio::time::Instant::now();
    // Reads run in their own task, as in the session client: reading a frame is not cancel-safe, and a binary frame
    // of up to 1 MiB takes many reads while other branches of the loop below win.
    let (frames_tx, mut frames) = mpsc::channel::<(ReadFrame, Option<tokio::sync::OwnedSemaphorePermit>)>(READ_QUEUE);
    let _reading = AbortOnDrop(tokio::spawn(read_frames(reader, frames_tx, Arc::new(tokio::sync::Semaphore::new(READ_BUDGET)))));
    loop {
        let code_wait = async {
            match code_deadline {
                Some(d) => tokio::time::sleep_until(d).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            read = frames.recv() => {
                // The permit goes back to the reader's budget once this frame is handled.
                let Some((read, _permit)) = read else { return Err(("read_failed".into(), peer_of(&st), st.authenticated)) };
                let step = match read {
                    ReadFrame::End => return Err((if st.authenticated { "closed_by_peer".into() } else { "closed_before_pairing".into() }, peer_of(&st), st.authenticated)),
                    ReadFrame::Failed(reason) => return Err((reason.into(), peer_of(&st), st.authenticated)),
                    ReadFrame::Line(line) => {
                        last_heard = tokio::time::Instant::now();
                        let message = match Message::decode(&line) {
                            Ok(m) => m,
                            Err(_) => return Err(("bad_frame".into(), peer_of(&st), st.authenticated)),
                        };
                        receive(&mut st, &spec, &local, &pins, &invite_hash, message, &mut write, &events, &tx, &code_tx).await
                    }
                    ReadFrame::Binary { kind, body } => {
                        // Before authentication the marker is just an invalid JSON frame, as it always was.
                        if !st.authenticated {
                            return Err(("bad_frame".into(), peer_of(&st), false));
                        }
                        last_heard = tokio::time::Instant::now();
                        binary(&mut st, &spec, kind, &body, &events)
                    }
                };
                match step {
                    Step::Continue => if st.authenticated { code_deadline = None },
                    Step::AwaitCode => code_deadline = Some(tokio::time::Instant::now() + code_limit),
                    Step::Close(reason) => {
                        if spec.mode.machine() && reason == "identity_changed" {
                            // The person at the other machine is waiting for a reason they can act on.
                            say_why(&mut write, &st, &local, "trust_key_changed").await;
                        }
                        return Err((reason, peer_of(&st), st.authenticated));
                    }
                }
            }
            Some(confirmed) = code_rx.recv() => {
                if !confirmed {
                    let mut cancel = Message::new("pairing.cancel", &st.id);
                    cancel.reason = Some("mismatch".into());
                    let _ = write_frame(&mut write, &cancel).await;
                    return Err(("code_rejected".into(), peer_of(&st), false));
                }
                if let Err(reason) = confirm(&mut st, &local, &invite_hash, &spec, &mut write).await {
                    return Err((reason, peer_of(&st), false));
                }
                if let Some(o) = complete(&mut st, &spec, &events, &tx) { return Err(o) }
                // Still waiting for the person at the phone: the same two minutes keep running.
                if st.authenticated { code_deadline = None }
            }
            _ = code_wait => {
                let mut cancel = Message::new("pairing.cancel", &st.id);
                cancel.reason = Some("timeout".into());
                let _ = write_frame(&mut write, &cancel).await;
                return Err(("code_timeout".into(), peer_of(&st), false));
            }
            _ = &mut handshake_deadline, if !st.authenticated && code_deadline.is_none() => {
                return Err(("handshake_timeout".into(), peer_of(&st), false));
            }
            out = rx.recv() => {
                let Some(out) = out else { continue };
                let m = match out {
                    Outgoing::Close(why) => {
                        if spec.mode.machine() && why.starts_with("trust_") {
                            say_why(&mut write, &st, &local, why).await;
                        }
                        return Ok((why.into(), peer_of(&st), st.authenticated));
                    }
                    Outgoing::FastChunk { transfer_id, sequence, plaintext } => {
                        // Sealed with the frame key: the AES-GCM tag stands in for the envelope tag.
                        let Some(key) = st.fast_key else { continue };
                        let Some(frame) = fast::seal(fast::KIND_CHUNK, &transfer_id, sequence, &plaintext, &key, &local.device_id, None) else { continue };
                        if write.write_all(&frame).await.is_err() {
                            return Err(("send_failed".into(), peer_of(&st), st.authenticated));
                        }
                        continue;
                    }
                    Outgoing::Plain(m) => { let mut m = *m; m.session_id = st.id.clone(); m }
                    Outgoing::Chunk { transfer_id, sequence, plaintext } => {
                        let Some(key) = st.key else { continue };
                        let (nonce, ciphertext) = crypto::encrypt(&key, &plaintext);
                        let mut m = Message::new("files.chunk", &st.id);
                        // The apps take a chunk only with its own messageId (into the replay window).
                        m.message_id = Some(crypto::uuid4());
                        m.transfer_id = Some(transfer_id);
                        m.sequence = Some(sequence);
                        m.nonce = Some(nonce);
                        m.ciphertext = Some(ciphertext);
                        m
                    }
                    Outgoing::Encrypted { kind, plaintext, message_id, transfer_id, sequence } => {
                        let Some(key) = st.key else { continue };
                        let (nonce, ciphertext) = crypto::encrypt(&key, &plaintext);
                        let mut m = Message::new(&kind, &st.id);
                        m.message_id = Some(message_id);
                        m.nonce = Some(nonce);
                        m.ciphertext = Some(ciphertext);
                        m.transfer_id = transfer_id;
                        m.sequence = sequence;
                        m
                    }
                };
                let m = tagged(&st, &local, m);
                if write_frame(&mut write, &m).await.is_err() {
                    return Err(("send_failed".into(), peer_of(&st), st.authenticated));
                }
            }
            _ = heartbeat.tick(), if st.authenticated => {
                if last_heard.elapsed() > HEARTBEAT_TIMEOUT {
                    return Err(("heartbeat_timeout".into(), peer_of(&st), true));
                }
                let mut ping = Message::new("heartbeat.ping", &st.id);
                ping.message_id = Some(crypto::uuid4());
                let ping = tagged(&st, &local, ping);
                if write_frame(&mut write, &ping).await.is_err() {
                    return Err(("send_failed".into(), peer_of(&st), true));
                }
            }
        }
    }
}

fn peer_of(st: &State) -> Option<String> {
    Some(st.remote_id.clone()).filter(|s| !s.is_empty())
}

/// Tags every frame once there is an envelope key, except pairing frames other than pairing.cancel.
fn tagged(st: &State, local: &Local, mut m: Message) -> Message {
    if let Some(key) = st.envelope {
        if !m.kind.starts_with("pairing.") || m.kind == "pairing.cancel" {
            m.tag = Some(m.compute_tag(&key, &local.device_id));
        }
    }
    m
}

/// Asks for the code to be confirmed, by the person or (between machines) by the daemon.
fn ask_code(st: &State, spec: &Spec, code: String, confirm: oneshot::Sender<bool>, events: &mpsc::UnboundedSender<Event>, tx: &mpsc::UnboundedSender<Outgoing>) {
    let machine = spec.mode.machine().then(|| Vouch {
        session_id: st.id.clone(),
        peer_id: st.remote_id.clone(),
        peer_key: st.remote_identity.clone(),
        handle: Handle { local_id: spec.local_id, tx: tx.clone() },
    });
    let _ = events.send(Event::Code { local_id: spec.local_id, code, peer_name: st.remote_name.clone(), confirm, machine });
}

/// Ends the session with a reason the other end can show.
async fn say_why(write: &mut tokio::net::tcp::OwnedWriteHalf, st: &State, local: &Local, why: &str) {
    let mut cancel = Message::new("pairing.cancel", &st.id);
    cancel.reason = Some(why.into());
    let _ = write_frame(write, &tagged(st, local, cancel)).await;
}

async fn write_frame(write: &mut tokio::net::tcp::OwnedWriteHalf, m: &Message) -> std::io::Result<()> {
    let mut text = m.encode();
    text.push('\n');
    write.write_all(text.as_bytes()).await
}

enum Step {
    Continue,
    AwaitCode,
    Close(String),
}

/// The kind of device the other end of an invite `v: 2` says it is; None on every other path, where the field is ignored.
fn theirs(spec: &Spec, m: &Message) -> Result<Option<String>, ()> {
    let Some(second) = spec.mode.second() else { return Ok(None) };
    let platform = m.platform.clone().filter(|p| bridgey_connect_proto::invite::known_platform(p)).ok_or(())?;
    match &second.expected {
        Some(expected) if *expected != platform => Err(()),
        _ => Ok(Some(platform)),
    }
}

fn transcript(st: &State, local: &Local, spec: &Spec, invite_hash: &Option<String>) -> Vec<u8> {
    let (init_id, resp_id, init_eph, resp_eph) = if st.initiated {
        (local.device_id.as_str(), st.remote_id.as_str(), st.eph.public.as_str(), st.remote_eph.as_str())
    } else {
        (st.remote_id.as_str(), local.device_id.as_str(), st.remote_eph.as_str(), st.eph.public.as_str())
    };
    // Plain TCP (pairing over the tailnet) has no tunnel exporter: the apps' `bridgey-auth-v1` transcript.
    if spec.mode.direct() {
        return transcript_v1(&st.id, init_id, resp_id, init_eph, resp_eph);
    }
    let exporter = spec.exporter.as_str();
    let mut fields = vec!["bridgey-auth-v2", &st.id, init_id, resp_id, init_eph, resp_eph, exporter];
    if let (Some(h), Some(_)) = (invite_hash, spec.mode.second()) {
        let theirs = st.remote_platform.as_deref().unwrap_or("");
        let (initiator, responder) = if st.initiated { (OWN_PLATFORM, theirs) } else { (theirs, OWN_PLATFORM) };
        return bridgey_connect_proto::invite::transcript(fields.join("\0").as_bytes(), h, initiator, responder);
    }
    if let Some(h) = invite_hash {
        fields.push(h);
    }
    fields.join("\0").into_bytes()
}

/// `bridgey-auth-v1` \0 sessionId \0 initiator \0 responder \0 initiator key \0 responder key (PairingCoordinator.kt).
pub fn transcript_v1(session: &str, init_id: &str, resp_id: &str, init_eph: &str, resp_eph: &str) -> Vec<u8> {
    ["bridgey-auth-v1", session, init_id, resp_id, init_eph, resp_eph].join("\0").into_bytes()
}

async fn confirm(st: &mut State, local: &Local, invite_hash: &Option<String>, spec: &Spec, write: &mut tokio::net::tcp::OwnedWriteHalf) -> Result<(), String> {
    if st.local_confirmed {
        return Ok(());
    }
    let key = st.key.ok_or("no key")?;
    st.local_confirmed = true;
    let mut m = Message::new("pairing.confirm", &st.id);
    m.device_id = Some(local.device_id.clone());
    m.identity_key = Some(local.identity_public.clone());
    m.proof = Some(crypto::confirmation_proof(&key, &st.id, &local.device_id, &local.identity_public));
    m.signature = Some(crypto::b64(&local.identity.sign(&transcript(st, local, spec, invite_hash))));
    m.platform = spec.mode.second().map(|_| OWN_PLATFORM.into());
    write_frame(write, &m).await.map_err(|_| "send_failed".to_string())
}

fn complete(st: &mut State, spec: &Spec, events: &mpsc::UnboundedSender<Event>, tx: &mpsc::UnboundedSender<Outgoing>) -> Option<Outcome> {
    if !st.local_confirmed || !st.remote_confirmed || st.authenticated {
        return None;
    }
    st.authenticated = true;
    let handle = Handle { local_id: spec.local_id, tx: tx.clone() };
    let peer = AuthPeer { device_id: st.remote_id.clone(), name: st.remote_name.clone(), identity_key: st.remote_identity.clone().unwrap_or_default(), platform: st.remote_platform.clone() };
    let _ = events.send(Event::Authenticated { local_id: spec.local_id, peer, handle, invite: matches!(spec.mode, Mode::Invite { .. } | Mode::Join { .. }), direct: spec.mode.direct(), tunnel: spec.tunnel.clone() });
    None
}

/// Control, format (bidi, zero-width, tags), separator and private-use characters cannot be shown safely.
pub fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E000}'..='\u{F8FF}' | '\u{E0000}'..='\u{E007F}' | '\u{F0000}'..='\u{10FFFF}')
}

/// Text from a peer, safe for a terminal or a log line.
pub fn printable(text: &str, max: usize) -> String {
    text.chars().filter(|c| !invisible(*c)).take(max).collect()
}

fn sanitized_name(name: Option<&str>) -> String {
    let cleaned: String = name.unwrap_or("").chars().filter(|c| !invisible(*c)).collect();
    let t: String = cleaned.trim().chars().take(64).collect();
    if t.is_empty() { "Bridgey device".into() } else { t }
}

#[allow(clippy::too_many_arguments)]
async fn receive(
    st: &mut State,
    spec: &Spec,
    local: &Local,
    pins: &PinLookup,
    invite_hash: &Option<String>,
    m: Message,
    write: &mut tokio::net::tcp::OwnedWriteHalf,
    events: &mpsc::UnboundedSender<Event>,
    tx: &mpsc::UnboundedSender<Outgoing>,
    code_tx: &mpsc::UnboundedSender<bool>,
) -> Step {
    let pairing = m.kind.starts_with("pairing.");
    // Admission (PairingRules.admitFrame): pairing frames before authentication, everything else after, tagged.
    if pairing {
        if st.authenticated && m.kind != "pairing.cancel" {
            return bad(st);
        }
        if m.kind == "pairing.cancel" && st.envelope.is_some() && m.tag.is_some() && !m.tag_matches(st.envelope.as_ref().unwrap(), &st.remote_id) {
            return bad(st);
        }
        if st.authenticated && m.kind == "pairing.cancel" && (m.session_id != st.id || !m.tag_matches(st.envelope.as_ref().unwrap(), &st.remote_id)) {
            return bad(st);
        }
    } else {
        if !st.authenticated || m.session_id != st.id {
            return bad(st);
        }
        let Some(key) = st.envelope else { return bad(st) };
        if !m.tag_matches(&key, &st.remote_id) {
            return bad(st);
        }
    }
    match m.kind.as_str() {
        "pairing.offer" => {
            if st.initiated || st.key.is_some() || st.remote_commitment.is_some() {
                return Step::Continue;
            }
            st.offers_seen += 1;
            if st.offers_seen > 1 {
                return Step::Close("second_offer".into());
            }
            if m.target_device_id.as_deref().is_some_and(|t| !t.eq_ignore_ascii_case(&local.device_id)) {
                return Step::Close("not_for_this_device".into());
            }
            let Some(remote_id) = m.device_id.clone().filter(|d| crypto::is_uuid(d)) else { return Step::Close("malformed_offer".into()) };
            if !crypto::is_uuid(&m.session_id) || remote_id.eq_ignore_ascii_case(&local.device_id) {
                return Step::Close("malformed_offer".into());
            }
            let protocol = m.protocol_version.unwrap_or(1);
            if protocol < crypto::PROTOCOL_VERSION {
                return Step::Close("needs_protocol_2".into());
            }
            let trusted = pins(&remote_id).is_some();
            match (&spec.mode, m.public_key.is_none(), m.commitment.is_some()) {
                (Mode::Invite { .. } | Mode::Listen, true, true) if !trusted => {}
                // Paired already is fine between machines: pairing.confirm holds the peer to its pinned key.
                (Mode::MachineListen, true, true) => {}
                (Mode::Invite { .. } | Mode::Join { .. } | Mode::Listen | Mode::Dial | Mode::MachineListen | Mode::MachineDial, _, _) => return Step::Close("invite_untrusted_offer".into()),
                (Mode::Reconnect { expected }, false, false) if trusted && expected.as_ref().is_none_or(|e| remote_id.eq_ignore_ascii_case(e)) => {}
                (Mode::Reconnect { .. }, _, _) => return Step::Close("tunnel_untrusted".into()),
            }
            let Ok(platform) = theirs(spec, &m) else { return Step::Close("invite_platform".into()) };
            st.remote_platform = platform;
            st.id = m.session_id.clone();
            st.remote_id = remote_id;
            st.remote_name = sanitized_name(m.device_name.as_deref());
            st.remote_protocol = protocol;
            let mut answer = Message::new("pairing.answer", &st.id);
            answer.device_id = Some(local.device_id.clone());
            answer.device_name = Some(local.name());
            answer.public_key = Some(st.eph.public.clone());
            answer.protocol_version = Some(crypto::PROTOCOL_VERSION);
            answer.platform = spec.mode.second().map(|_| OWN_PLATFORM.into());
            st.answered = true;
            if let Some(revealed) = m.public_key.clone() {
                st.remote_eph = revealed;
                let Some((prk, key)) = st.eph.agree(&st.remote_eph.clone(), &st.id) else { return Step::Close("bad_key".into()) };
                set_key(st, prk, key);
                if write_frame(write, &answer).await.is_err() {
                    return Step::Close("send_failed".into());
                }
                // A plain reconnect to a trusted device: confirm without a prompt.
                if let Err(e) = confirm(st, local, invite_hash, spec, write).await {
                    return Step::Close(e);
                }
                return Step::Continue;
            }
            st.remote_commitment = m.commitment.clone();
            if write_frame(write, &answer).await.is_err() {
                return Step::Close("send_failed".into());
            }
            Step::Continue
        }
        "pairing.reveal" => {
            if st.initiated || st.key.is_some() || m.session_id != st.id {
                return Step::Continue;
            }
            let Some(commitment) = st.remote_commitment.clone() else { return Step::Continue };
            let Some(revealed) = m.public_key.clone() else { return Step::Close("commitment_mismatch".into()) };
            if !crypto::commitment_matches(&commitment, &st.id, &revealed) {
                return Step::Close("commitment_mismatch".into());
            }
            st.remote_eph = revealed;
            let Some((prk, key)) = st.eph.agree(&st.remote_eph.clone(), &st.id) else { return Step::Close("bad_key".into()) };
            set_key(st, prk, key);
            let code = crypto::sas_code(&prk, &st.remote_eph, &st.eph.public);
            let (confirm_tx, confirm_rx) = oneshot::channel();
            let forward = code_tx.clone();
            tokio::spawn(async move {
                let answer = confirm_rx.await.unwrap_or(false);
                let _ = forward.send(answer);
            });
            if matches!(spec.mode, Mode::MachineListen) {
                st.held = Some((code, confirm_tx));
            } else {
                ask_code(st, spec, code, confirm_tx, events, tx);
            }
            Step::AwaitCode
        }
        "pairing.answer" => {
            if !st.initiated || st.key.is_some() || m.session_id != st.id {
                return Step::Continue;
            }
            let joining = spec.mode.commits();
            let (Some(remote_id), Some(remote_eph)) = (m.device_id.clone().filter(|d| crypto::is_uuid(d)), m.public_key.clone()) else { return Step::Close("malformed_answer".into()) };
            // The responder refuses its own ID in an offer; the committing end holds the answer to the same rule.
            if remote_id.eq_ignore_ascii_case(&local.device_id) {
                return Step::Close("malformed_answer".into());
            }
            match &spec.mode {
                Mode::MachineDial => {}
                Mode::Reconnect { expected: Some(expected) } if remote_id.eq_ignore_ascii_case(expected) => {}
                Mode::Join { .. } | Mode::Dial if pins(&remote_id).is_none() => {}
                _ => return Step::Close("wrong_device".into()),
            }
            if m.protocol_version.unwrap_or(1) < crypto::PROTOCOL_VERSION {
                return Step::Close("needs_protocol_2".into());
            }
            let Ok(platform) = theirs(spec, &m) else { return Step::Close("invite_platform".into()) };
            st.remote_platform = platform;
            st.remote_id = remote_id;
            st.remote_name = sanitized_name(m.device_name.as_deref());
            st.remote_eph = remote_eph;
            st.remote_protocol = m.protocol_version.unwrap_or(1);
            st.answered = true;
            let local_eph = st.eph.public.clone();
            let Some((prk, key)) = st.eph.agree(&st.remote_eph.clone(), &st.id) else { return Step::Close("bad_key".into()) };
            set_key(st, prk, key);
            if joining {
                let mut reveal = Message::new("pairing.reveal", &st.id);
                reveal.public_key = Some(local_eph.clone());
                if write_frame(write, &reveal).await.is_err() {
                    return Step::Close("send_failed".into());
                }
                let code = crypto::sas_code(&prk, &local_eph, &st.remote_eph);
                let (confirm_tx, confirm_rx) = oneshot::channel();
                let forward = code_tx.clone();
                tokio::spawn(async move {
                    let answer = confirm_rx.await.unwrap_or(false);
                    let _ = forward.send(answer);
                });
                ask_code(st, spec, code, confirm_tx, events, tx);
                return Step::AwaitCode;
            }
            if let Err(e) = confirm(st, local, invite_hash, spec, write).await {
                return Step::Close(e);
            }
            Step::Continue
        }
        "pairing.confirm" => {
            if m.session_id != st.id || st.key.is_none() || st.remote_confirmed {
                return Step::Continue;
            }
            let (Some(remote_id), Some(identity_key), Some(proof), Some(signature)) = (m.device_id.clone(), m.identity_key.clone(), m.proof.clone(), m.signature.clone()) else {
                return Step::Close("invalid_confirm".into());
            };
            if remote_id != st.remote_id {
                return Step::Close("invalid_confirm".into());
            }
            if let Some(pinned) = pins(&remote_id) {
                if pinned != identity_key {
                    return Step::Close("identity_changed".into());
                }
            } else if matches!(spec.mode, Mode::Reconnect { .. }) {
                return Step::Close("not_trusted".into());
            }
            // The kind it signs is the kind it showed before the code; the signature covers both.
            if spec.mode.second().is_some() && (m.platform.is_none() || m.platform != st.remote_platform) {
                return Step::Close("invite_platform".into());
            }
            let key = st.key.unwrap();
            if !crypto::proof_matches(&key, &st.id, &remote_id, &identity_key, &proof) || !crypto::verify_signature(&identity_key, &transcript(st, local, spec, invite_hash), &signature) {
                return Step::Close("authentication_failed".into());
            }
            st.remote_identity = Some(identity_key);
            st.remote_confirmed = true;
            if let Some((code, confirm_tx)) = st.held.take() {
                ask_code(st, spec, code, confirm_tx, events, tx);
            }
            match complete(st, spec, events, tx) {
                Some((r, _, _)) => Step::Close(r),
                None => Step::Continue,
            }
        }
        "pairing.cancel" => {
            let reason: String = m.reason.as_deref().unwrap_or("cancelled").chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_').take(32).collect();
            Step::Close(format!("cancelled_remote:{reason}"))
        }
        _ => {
            // Replay window for every message with a messageId (heartbeats and acks included).
            if m.message_id.as_ref().is_some_and(|i| i.len() > 128) {
                return bad(st);
            }
            if let Some(id) = m.message_id.clone() {
                let replayable = !matches!(m.kind.as_str(), "heartbeat.pong" | "ping.ack" | "clipboard.ack");
                if replayable {
                    if st.seen.contains(&id) {
                        return Step::Continue;
                    }
                    st.seen.insert(id.clone());
                    st.order.push_back(id);
                    if st.order.len() > REPLAY_WINDOW {
                        if let Some(old) = st.order.pop_front() {
                            st.seen.remove(&old);
                        }
                    }
                }
            }
            if m.kind == "heartbeat.ping" {
                let mut pong = Message::new("heartbeat.pong", &st.id);
                pong.message_id = m.message_id.clone();
                let _ = tx.send(Outgoing::Plain(Box::new(pong)));
                return Step::Continue;
            }
            if m.kind == "heartbeat.pong" {
                return Step::Continue;
            }
            let plaintext = match (&m.nonce, &m.ciphertext, st.key) {
                (Some(n), Some(c), Some(k)) => match crypto::decrypt(&k, n, c) {
                    Some(p) => Some(p),
                    None => return bad(st),
                },
                _ => None,
            };
            let _ = events.send(Event::Frame { local_id: spec.local_id, peer_id: st.remote_id.clone(), message: Box::new(m), plaintext });
            Step::Continue
        }
    }
}

fn set_key(st: &mut State, prk: [u8; 32], key: [u8; 32]) {
    st.prk = Some(prk);
    st.key = Some(key);
    if st.remote_protocol >= crypto::PROTOCOL_VERSION {
        st.envelope = Some(crypto::envelope_key(&key));
        st.fast_key = Some(fast::frame_key(&key));
    }
}

/// A binary frame on an authenticated session (files_fast_draft1). A frame that fails its tag, is malformed inside or
/// replays counts as a bad frame; speed test bytes and unknown kinds whose tag verifies are skipped (this command
/// never runs a speed test). A file chunk goes to the daemon, which checks it belongs to a file coming in.
fn binary(st: &mut State, spec: &Spec, kind: u8, body: &[u8], events: &mpsc::UnboundedSender<Event>) -> Step {
    let Some(key) = st.fast_key else { return bad(st) };
    let frame = match fast::open_body(kind, body, &key, &st.remote_id) {
        Ok(f) => f,
        Err(_) => return bad(st),
    };
    if frame.kind != fast::KIND_CHUNK {
        return Step::Continue;
    }
    if !st.fast_replay.accept(frame.kind, &frame.id, frame.sequence) {
        return bad(st);
    }
    let _ = events.send(Event::Chunk { local_id: spec.local_id, peer_id: st.remote_id.clone(), transfer_id: frame.id, sequence: frame.sequence, data: frame.plaintext });
    Step::Continue
}

fn bad(st: &mut State) -> Step {
    st.bad_frames += 1;
    if st.bad_frames >= MAX_BAD_FRAMES {
        Step::Close("bad_frames".into())
    } else {
        Step::Continue
    }
}

#[cfg(test)]
mod tailnet_pairing_tests {
    use super::*;

    fn local(name: &str) -> Arc<Local> {
        let identity = SigningKey::from_pkcs8(&SigningKey::generate_pkcs8()).unwrap();
        let identity_public = crypto::b64(&identity.public_raw());
        Arc::new(Local { device_id: crypto::uuid4(), device_name: std::sync::RwLock::new(name.into()), identity: Arc::new(identity), identity_public })
    }

    fn spec(local_id: u64, mode: Mode, stream: TcpStream) -> Spec {
        let dial = mode.commits();
        Spec { local_id, port: 0, token: String::new(), exporter: String::new(), tunnel: "tailnet".into(), quic_client: dial, mode, direct: Some(stream) }
    }

    /// Runs one side; confirms the code it is shown (when `accept`) and reports (code seen, authenticated peer).
    async fn side(local: Arc<Local>, spec: Spec, accept: bool) -> (Option<String>, Option<AuthPeer>, String) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let pins: PinLookup = Arc::new(|_| None);
        spawn(spec, local, pins, tx);
        let mut code = None;
        let mut peer = None;
        while let Some(e) = rx.recv().await {
            match e {
                Event::Code { code: c, confirm, .. } => {
                    code = Some(c);
                    let _ = confirm.send(accept);
                }
                Event::Authenticated { peer: p, handle, direct, invite, .. } => {
                    assert!(direct != invite);
                    peer = Some(p);
                    handle.close("done");
                }
                Event::Closed { reason, .. } => return (code, peer, reason),
                Event::Frame { .. } | Event::Chunk { .. } => {}
            }
        }
        (code, peer, "events_ended".into())
    }

    /// A dialler and a listener on the tailnet pair over plain TCP: both are shown the same code, both confirm, and each
    /// authenticates the other's identity (the `bridgey-auth-v1` transcript, as on the local network).
    #[tokio::test]
    async fn two_installs_pair_over_plain_tcp() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (a, b) = (local("contabo-europe"), local("ovh-singapore"));
        let (a_id, b_id, b_key) = (a.device_id.clone(), b.device_id.clone(), b.identity_public.clone());
        let accept = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            side(b, spec(2, Mode::Listen, stream), true).await
        });
        let dial = side(a, spec(1, Mode::Dial, TcpStream::connect(addr).await.unwrap()), true).await;
        let listen = accept.await.unwrap();
        assert!(dial.0.is_some() && dial.0 == listen.0, "the same six-digit code on both ends");
        let dialled = dial.1.expect("the dialler authenticated");
        assert_eq!(dialled.device_id, b_id);
        assert_eq!(dialled.identity_key, b_key);
        assert_eq!(listen.1.expect("the listener authenticated").device_id, a_id);
    }

    /// A code refused at either end pairs nothing.
    #[tokio::test]
    async fn a_refused_code_pairs_nothing() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (a, b) = (local("a"), local("b"));
        let accept = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            side(b, spec(2, Mode::Listen, stream), false).await
        });
        let dial = side(a, spec(1, Mode::Dial, TcpStream::connect(addr).await.unwrap()), true).await;
        let listen = accept.await.unwrap();
        assert!(dial.1.is_none() && listen.1.is_none());
    }

    /// Two installs by invite (`bridgey pair` and `bridgey pair --join LINK`): both people compare the same code, a no at
    /// the joining end pairs nothing, and a joiner without the invite's secret cannot authenticate.
    #[tokio::test]
    async fn the_joining_end_is_as_strict_as_the_inviting_end() {
        // An invite `v: 2` also holds the inviter to the kind its link named: an edited `p` pairs nothing.
        let named = |p: &str| Some(Second { expected: Some(p.into()) });
        let any = Some(Second::default());
        for (secret, accept, pairs, second, joining) in [
            ("s", true, true, None, None),
            ("s", false, false, None, None),
            ("other", true, false, None, None),
            ("s", true, true, any.clone(), named("cli")),
            ("other", true, false, any.clone(), named("cli")),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let inviting = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                side(local("a"), spec(2, Mode::Invite { invite_hash: "s".into(), second }, stream), true).await
            });
            let join = side(local("b"), spec(1, Mode::Join { invite_hash: secret.into(), second: joining }, TcpStream::connect(addr).await.unwrap()), accept).await;
            let invite = inviting.await.unwrap();
            assert!(join.0.is_some() && join.0 == invite.0, "the same code at both ends");
            assert_eq!((join.1.is_some(), invite.1.is_some()), (pairs, pairs), "{secret} {accept}");
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let inviting = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            side(local("a"), spec(2, Mode::Invite { invite_hash: "s".into(), second: any }, stream), true).await
        });
        let join = side(local("b"), spec(1, Mode::Join { invite_hash: "s".into(), second: named("macos") }, TcpStream::connect(addr).await.unwrap()), true).await;
        assert!(join.0.is_none() && join.1.is_none(), "no code for a link that names another kind");
        assert!(inviting.await.unwrap().1.is_none());
    }

    /// Runs the shared session client's event pump on a thread: confirms its code, returns (code, connected peer).
    fn shared_pump(client: Arc<bridgey_core::Client>) -> std::thread::JoinHandle<(Option<String>, Option<String>)> {
        std::thread::spawn(move || {
            let mut code = None;
            loop {
                match client.next_event(Duration::from_secs(20)) {
                    bridgey_core::Next::Event(bridgey_core::Event::PairingCode { pairing, code: c, .. }) => {
                        code = Some(c);
                        let _ = client.confirm_pairing(pairing, true);
                    }
                    bridgey_core::Next::Event(bridgey_core::Event::Connected { device_id, .. }) => return (code, Some(device_id)),
                    bridgey_core::Next::Event(_) => {}
                    _ => return (code, None),
                }
            }
        })
    }

    async fn shared_client() -> Arc<bridgey_core::Client> {
        tokio::task::spawn_blocking(|| {
            let mut config = bridgey_core::Config::new("Shared client", "linux");
            config.port = 0;
            config.discovery = false;
            Arc::new(bridgey_core::Client::start(config, Arc::new(bridgey_core::MemoryStorage::default())).unwrap())
        })
        .await
        .unwrap()
    }

    /// The CLI's session, which has paired with both apps since 0.10, and the shared session client (rust/client)
    /// pair over plain TCP: the client answers the CLI's dial with the same code, and both authenticate each other.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_cli_pairs_with_the_shared_session_client() {
        let client = shared_client().await;
        client.allow_pairing(Duration::from_secs(60));
        let pump = shared_pump(client.clone());
        let a = local("cli");
        let a_id = a.device_id.clone();
        let dial = side(a, spec(1, Mode::Dial, TcpStream::connect(("127.0.0.1", client.port())).await.unwrap()), true).await;
        let (code, connected) = tokio::task::spawn_blocking(move || pump.join().unwrap()).await.unwrap();
        assert!(dial.0.is_some() && dial.0 == code, "the same six-digit code on both ends");
        assert_eq!(dial.1.expect("the CLI authenticated the client").device_id, client.device_id());
        assert_eq!(connected.as_deref(), Some(a_id.as_str()));
        tokio::task::spawn_blocking(move || client.stop()).await.unwrap();
    }

    /// ...and the other way round: the client dials, the CLI listens (`bridgey pair --allow`).
    #[tokio::test(flavor = "multi_thread")]
    async fn the_shared_session_client_pairs_with_the_cli() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let b = local("cli listening");
        let b_id = b.device_id.clone();
        let accept = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            side(b, spec(2, Mode::Listen, stream), true).await
        });
        let client = shared_client().await;
        let pump = shared_pump(client.clone());
        client.pair(None, Some("127.0.0.1"), port).unwrap();
        let listen = accept.await.unwrap();
        let (code, connected) = tokio::task::spawn_blocking(move || pump.join().unwrap()).await.unwrap();
        assert!(listen.0.is_some() && listen.0 == code);
        assert_eq!(listen.1.expect("the CLI authenticated the client").device_id, client.device_id());
        assert_eq!(connected.as_deref(), Some(b_id.as_str()));
        tokio::task::spawn_blocking(move || client.stop()).await.unwrap();
    }

    /// The transcript on plain TCP is the apps' v1 form.
    #[test]
    fn v1_transcript() {
        assert_eq!(transcript_v1("s", "i", "r", "I", "R"), b"bridgey-auth-v1\0s\0i\0r\0I\0R".to_vec());
    }
}
