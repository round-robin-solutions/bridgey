//! The person's own machines: which ones there are, how they come to be trusted, and the tailnet listener
//! (docs/cli-machines.md, "Trust"). Package T.
//!
//! Trust by Tailscale stands in for a person comparing a code, so every doubt refuses. Each end asks its own Tailscale
//! who the other is before it says anything (`tailnet::decide`), asks again when the code is there, and only then
//! confirms it. The keys are pinned as in any pairing, and the rules about keys, IDs and nodes are `Trust::admit`.
//!
//! **A yes on both machines.** Passing every check only lets a machine ask. It becomes one when the person has run
//! `bridgey trust` on both, in either order: the side that dials keeps its yes, the side that is dialled notes the ask
//! (`store::Request`), and the second `bridgey trust` dials and finds the first yes there.
//!
//! **The call back.** Tailscale names a machine, not a program: a container or another user there goes out with the same
//! address. So once the caller has proven its identity key, the listening end connects to every Tailscale address of that
//! machine, on this machine's own `machines.port`, and asks the daemon there whether that dial is its own. One must say
//! yes, and each of the others must say yes as well or have nothing there: a program that got hold of one address is
//! given away by Bridgey on the other. One line each way, never part of the protocol of the apps:
//!
//! ```text
//! bridgey-dialling-1 SESSION_ID DEVICE_ID IDENTITY_KEY NONCE     the caller's three values as the asker saw them
//! yes SIGNATURE                                                  or: no
//! ```
//!
//! The signature is the caller's identity key over the question and the asker's device ID ([yes_text]), so a yes counts
//! for one question about one session. A no says nothing about why.

use crate::daemon::{log, short, Daemon, InviteEvent};
use crate::errors::CliError;
use crate::ops::{arg_str, read_line, Out};
use crate::crypto;
use crate::session::{printable, Vouch};
use crate::store::{Peer, Rights, Trust};
use crate::tailnet::{self, Seen, TailnetNode};
use crate::time::now_ms;
use crate::wire::{AbortOnDrop, Message};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedReadHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, Notify, Semaphore};
use tokio::time::{timeout, timeout_at, Instant};

/// Pairings answered at once, over all addresses. Call backs have as many places of their own.
const AT_ONCE: usize = 4;
/// Pairings one address may start in a minute, and questions it may ask.
const PER_MINUTE: usize = 5;
const QUESTIONS_PER_MINUTE: usize = 20;
/// Connections that have not said yet what they want: over all addresses, and from one (a pairing, a call back and a look
/// from `bridgey machines` can come together).
const WAITING: usize = 16;
const WAITING_EACH: usize = 3;
/// How long a caller has to send its first byte. The dialling end asks its Tailscale first, which takes up to 5 s.
const FIRST_BYTE: Duration = Duration::from_secs(10);
/// A whole pairing. Each step has its own shorter limit; this one is for whatever they miss.
const PAIRING: Duration = Duration::from_secs(50);
/// The whole call back, with the caller's own Tailscale lookup in it.
const CALL_BACK: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 6 });
/// The first word of the question. Its first byte tells it from a pairing, which starts with `{`.
const QUESTION: &str = "bridgey-dialling-1";
/// How often the listener looks at the settings and this machine's addresses.
const TICK: Duration = Duration::from_secs(10);
/// The longest `bridgey trust` waits for the yes on the other machine; the command says how long it wants to.
const PATIENCE: Duration = Duration::from_secs(300);
/// While it waits it dials again this often. Usually the other side dials first, and nothing more is needed.
const AGAIN: Duration = Duration::from_secs(30);
/// Without waiting: a moment for a yes that is on its way.
const MOMENT: Duration = Duration::from_secs(2);
/// One probe of `bridgey machines`, and how many run at once.
const PROBE: Duration = Duration::from_millis(900);
const PROBES: usize = 64;

/// What a connection to the listener is for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Lane {
    Pairing,
    Question,
}

/// The callers the listener has seen: from each address one pairing and one question at a time, and a few a minute. The
/// two are counted apart, so the call back of one pairing never waits for a place another one holds.
#[derive(Default)]
struct Gate {
    waiting: HashMap<IpAddr, usize>,
    busy: HashSet<(Lane, IpAddr)>,
    tries: HashMap<(Lane, IpAddr), VecDeque<Instant>>,
}

impl Gate {
    fn wait(&mut self, ip: IpAddr) -> bool {
        let n = self.waiting.entry(ip).or_default();
        *n += 1;
        if *n > WAITING_EACH {
            *n -= 1;
            return false;
        }
        true
    }

    fn enter(&mut self, lane: Lane, ip: IpAddr) -> bool {
        self.busy.insert((lane, ip))
    }

    fn leave(&mut self, lane: Option<Lane>, ip: IpAddr) {
        match (lane, self.waiting.get_mut(&ip)) {
            (Some(lane), _) => drop(self.busy.remove(&(lane, ip))),
            (None, Some(n)) if *n > 1 => *n -= 1,
            (None, _) => drop(self.waiting.remove(&ip)),
        }
    }

    /// Counts a try, unless the address had its share of the last minute.
    fn count(&mut self, lane: Lane, ip: IpAddr, now: Instant) -> bool {
        self.tries.retain(|_, t| {
            t.retain(|at| now.duration_since(*at) < Duration::from_secs(60));
            !t.is_empty()
        });
        let tries = self.tries.entry((lane, ip)).or_default();
        if tries.len() >= if lane == Lane::Pairing { PER_MINUTE } else { QUESTIONS_PER_MINUTE } {
            return false;
        }
        tries.push_back(now);
        true
    }
}

/// The gate and the places behind it, shared by the listeners on all addresses.
struct Door {
    gate: Mutex<Gate>,
    waiting: Arc<Semaphore>,
    pairings: Arc<Semaphore>,
    questions: Arc<Semaphore>,
}

/// An address's place in the gate (None: not known yet what for), given back however the connection ends.
struct Place(Arc<Door>, Option<Lane>, IpAddr);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.gate.lock().unwrap().leave(self.1, self.2);
    }
}

/// Whether this machine can be called back: `bridgey trust` waits for it before it dials.
#[derive(Default)]
pub struct Listener {
    bound: AtomicUsize,
    /// Why not every Tailscale address of this machine is Bridgey's. Then it is not ready, though it listens on the rest.
    problem: Mutex<Option<String>>,
    look: Notify,
}

impl Listener {
    fn ready(&self) -> bool {
        self.bound.load(Ordering::Relaxed) > 0 && self.problem().is_none()
    }

    fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }
}

/// What `bridgey trust` came to.
enum Trusted {
    Yes(Box<Peer>, String),
    /// The yes given here is kept. The person has to give one on the other machine too.
    Waiting(Seen, String),
}

/// How one dial to a tailnet machine ended.
enum Dial {
    Trusted(Box<Peer>),
    NotThere,
    /// It answered, and nobody there has said yes.
    Waiting,
    /// Both said yes at the same time; the next dial finds them.
    Crossed,
    /// It closed without a word: another pairing with this machine is still ending there, or it had too many.
    Busy(CliError),
}

/// Ends the pairing when whoever waits for it goes away (Ctrl-C, a timeout). One that is saved stays.
struct Attempt<'a>(&'a Daemon, u64);

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        self.0.end_machine_pairing(self.1, "trust_cancelled");
    }
}

/// Why a pairing with `name` failed, from its reason code: this end's own, or the other's (`cancelled_remote:`).
fn explain(reason: &str, name: &str, me: &str) -> CliError {
    let (there, code) = match reason.strip_prefix("cancelled_remote:") {
        Some(r) => (true, r),
        None => (false, reason),
    };
    let not_trusted = |m: String| CliError::new("not_trusted", m).with("reason", printable(code, 32));
    match (code, there) {
        ("trust_off", true) => not_trusted(format!("Trust by Tailscale was turned off on {name}. Nothing was trusted.")),
        ("trust_off", false) => not_trusted("Trust by Tailscale was turned off here. Nothing was trusted.".into()),
        ("trust_refused" | "mismatch", true) => not_trusted(format!("{name} refused this machine: its Tailscale did not confirm that both use the same account. The log there says why.")),
        ("trust_no_call_back", _) => not_trusted(format!("{name} called this machine back to ask whether it is really dialling, and got no yes. Run bridgey setup here, say yes to trust by Tailscale, and use the same machines.port on both machines.")),
        ("trust_key_changed" | "identity_changed", true) => not_trusted(format!("{name} knows this machine by another key. Run bridgey forget {me} there, then bridgey trust {me} there.")),
        ("trust_key_changed" | "identity_changed", false) => not_trusted(format!("{name} has another key than the one paired here before. If you set it up again, run bridgey forget {name}, then bridgey trust {name}.")),
        ("trust_node_taken" | "trust_node_changed", true) => not_trusted(format!("{name} already trusts another Bridgey under this Tailscale machine, or this one under another. Forget the old one there first (bridgey machines shows it).")),
        ("trust_node_taken" | "trust_node_changed", false) => not_trusted(format!("Another trusted machine here has {name}'s place in Tailscale. Forget the old one first (bridgey machines shows it).")),
        ("trust_same_device" | "malformed_answer", _) => not_trusted(format!("{name} is this machine, or a copy of its Bridgey folder. A copy needs its own keys.")),
        ("trust_not_a_machine", true) => not_trusted("This machine is not set up to move files. Run bridgey setup here first.".into()),
        ("trust_not_a_machine", false) => CliError::new("not_a_machine", format!("{name} is not set up to move files between machines. Run bridgey setup there.")),
        ("trust_not_saved", _) => CliError::new("failed", "The trust record could not be saved."),
        _ => CliError::new("failed", format!("Trusting {name} did not finish ({}). Try again in a minute.", printable(reason, 64))),
    }
}

impl Daemon {
    /// Starts what machines need when the daemon starts: the tailnet listener, which follows `machines.enabled`,
    /// `machines.tailscale` and this machine's tailnet addresses.
    pub fn start_machines(self: &Arc<Self>) {
        let d = self.clone();
        tokio::spawn(async move { d.listen_for_machines().await });
    }

    /// One listener per tailnet address of this machine, never on 0.0.0.0. Turning trust off closes them.
    async fn listen_for_machines(self: Arc<Self>) {
        let places = |n| Arc::new(Semaphore::new(n));
        let door = Arc::new(Door { gate: Default::default(), waiting: places(WAITING), pairings: places(AT_ONCE), questions: places(AT_ONCE) });
        let mut bound: HashMap<SocketAddr, AbortOnDrop> = HashMap::new();
        // The interface addresses the listeners were made for; None when they are to be looked at again.
        let mut made_for: Option<Vec<IpAddr>> = None;
        let mut told = String::new();
        loop {
            let mut wait = TICK;
            let here = if self.trusts_tailscale() { self.tailscale.interface_ips(&self.node) } else { vec![] };
            if here.is_empty() {
                bound.clear();
                made_for = None;
                *self.listener.problem.lock().unwrap() = None;
            } else if made_for.as_ref() != Some(&here) {
                // An address in Tailscale's range can be a carrier's: only the ones Tailscale calls its own are used.
                let own = self.tailscale.status().await.map(|s| tailnet::machine_ips(&s["Self"]));
                let problem = match own {
                    Err(e) => {
                        bound.clear();
                        wait = TICK * 6;
                        Some(e)
                    }
                    Ok(ips) => {
                        let wanted: HashSet<SocketAddr> = ips.into_iter().map(|ip| SocketAddr::new(ip, self.config.machines_port())).collect();
                        bound.retain(|a, _| wanted.contains(a));
                        let mut problem = None;
                        for addr in wanted {
                            if bound.contains_key(&addr) {
                                continue;
                            }
                            match TcpListener::bind(addr).await {
                                Ok(l) => {
                                    let (d, door) = (self.clone(), door.clone());
                                    bound.insert(addr, AbortOnDrop(tokio::spawn(async move { d.accept_machines(l, door).await })));
                                }
                                // An address no interface has (IPv6 turned off, say): nobody else can hold it either.
                                Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable => {}
                                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => problem = Some(format!("another program holds port {} on this machine's Tailscale address {}", addr.port(), addr.ip())),
                                Err(e) => problem = Some(format!("port {} on {}: {e}", addr.port(), addr.ip())),
                            }
                        }
                        problem
                    }
                };
                made_for = problem.is_none().then_some(here);
                *self.listener.problem.lock().unwrap() = problem.clone();
                let now = problem.unwrap_or_else(|| format!("listening on port {} of {} tailnet address(es)", self.config.machines_port(), bound.len()));
                if now != told {
                    log(&format!("trust by Tailscale: {now}"));
                    told = now;
                }
            }
            self.listener.bound.store(bound.len(), Ordering::Relaxed);
            let _ = timeout(wait, self.listener.look.notified()).await;
        }
    }

    /// The other machine calls back before it trusts this one, so nothing is dialled until this one can answer on every
    /// address it has.
    async fn need_listener(&self) -> Result<(), CliError> {
        for i in 0..80 {
            if self.listener.ready() {
                return Ok(());
            }
            if i % 10 == 0 {
                self.listener.look.notify_one();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let port = self.config.machines_port();
        let why = self.listener.problem().unwrap_or_else(|| format!("port {port} is not open on its Tailscale address"));
        Err(CliError::new("failed", format!("This machine cannot be called back: {why}. Close the other program, or set another machines.port on every machine and run bridgey service install. bridgey doctor checks it.")))
    }

    async fn accept_machines(self: Arc<Self>, listener: TcpListener, door: Arc<Door>) {
        loop {
            let Ok((stream, from)) = listener.accept().await else {
                // Out of file handles, say: the listener itself is fine.
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            };
            let ip = from.ip().to_canonical();
            // Whatever is over the limits is closed at once, before it costs a Tailscale lookup.
            if !tailnet::machine_address(ip) || !door.gate.lock().unwrap().wait(ip) {
                continue;
            }
            let place = Place(door.clone(), None, ip);
            let Ok(slot) = door.waiting.clone().try_acquire_owned() else { continue };
            let (d, door) = (self.clone(), door.clone());
            tokio::spawn(async move {
                let Some((lane, _held)) = sort_caller(&stream, ip, &door).await else { return };
                // It has a place of its kind now; the one it waited in is free again.
                drop((place, slot));
                let Ok(local) = stream.local_addr() else { return };
                match lane {
                    Lane::Pairing => d.answer_machine(stream, from, local).await,
                    Lane::Question => d.answer_call_back(stream, from, local).await,
                }
            });
        }
    }

    /// One pairing on the listener.
    async fn answer_machine(self: &Arc<Self>, stream: TcpStream, from: SocketAddr, local: SocketAddr) {
        let node = match self.vouched(from, local).await {
            Ok(node) => node,
            Err(why) => {
                log(&format!("trust by Tailscale: refused a caller: {why}"));
                return turn_away(stream, "trust_refused").await;
            }
        };
        let who = if node.name.is_empty() { node.id.clone() } else { node.name.clone() };
        let outcome = match self.pair_machine(stream, from, local, node, None).await {
            Ok(peer) => {
                log(&format!("trust by Tailscale: {} ({}) is now a trusted machine", printable(&peer.name, 64), short(&peer.device_id)));
                "ok".to_string()
            }
            // Written down where it was noted, once and not at every dial.
            Err(reason) if reason == "trust_waiting" => return,
            Err(reason) => {
                log(&format!("trust by Tailscale: {who} was not trusted: {}", printable(&reason, 64)));
                printable(&reason, 64)
            }
        };
        crate::audit::record(&self.paths, json!({"at": now_ms(), "command": "trust", "device": who, "outcome": outcome, "detail": "asked by that machine, checked with Tailscale"}));
    }

    /// The Tailscale check with the setting read on both sides of it: a lookup takes a moment, and trust can be turned
    /// off in it.
    async fn vouched(&self, remote: SocketAddr, local: SocketAddr) -> Result<TailnetNode, String> {
        let off = || "trust by Tailscale is off here".to_string();
        if !self.trusts_tailscale() {
            return Err(off());
        }
        let node = self.tailscale.check(remote, local).await.map_err(|r| r.reason().to_string())?;
        if self.trusts_tailscale() { Ok(node) } else { Err(off()) }
    }

    /// Pairs with the machine at the other end of `stream`, which passed the check as `node`. The error is a reason code.
    async fn pair_machine(self: &Arc<Self>, stream: TcpStream, remote: SocketAddr, local: SocketAddr, node: TailnetNode, rights: Option<Rights>) -> Result<Peer, String> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let attempt = Attempt(self, self.start_machine_pairing(stream, node.clone(), rights, tx));
        let deadline = Instant::now() + PAIRING;
        loop {
            match timeout_at(deadline, rx.recv()).await {
                Ok(Some(InviteEvent::Code { confirm, machine: Some(vouch), .. })) => {
                    // This is where a person would compare the code. The same connection must still be the same node.
                    let again = self.vouched(remote, local).await;
                    if !again.as_ref().is_ok_and(|n| n.id == node.id) {
                        log(&format!("trust by Tailscale: the second check refused: {}", again.err().unwrap_or_else(|| "another machine has that address now".into())));
                        let off = !self.trusts_tailscale();
                        turn_down(vouch, confirm, &mut rx, if off { "trust_off" } else { "trust_refused" }).await;
                        return Err(if off { "trust_off" } else { "trust_refused_here" }.into());
                    }
                    if rights.is_none() {
                        if let Err(why) = self.call_back(&node, &vouch).await {
                            log(&format!("trust by Tailscale: called the machine back, and {why}. Run bridgey setup there, and use the same machines.port on both machines"));
                            turn_down(vouch, confirm, &mut rx, "trust_no_call_back").await;
                            return Err("trust_no_call_back".into());
                        }
                    }
                    let _ = confirm.send(true);
                }
                Ok(Some(InviteEvent::Code { .. })) => return Err("trust_cancelled".into()),
                Ok(Some(InviteEvent::Paired { peer })) => {
                    drop(attempt);
                    return self.trust().peers.get(&peer.device_id).cloned().ok_or_else(|| "forgotten".into());
                }
                Ok(Some(InviteEvent::Failed(reason))) => return Err(reason),
                Ok(None) | Err(_) => return Err("timeout".into()),
            }
        }
    }

    /// Asks at every address of the caller's machine whether this pairing is its own dial. Only a signed yes to this very
    /// question passes; the error says what came instead, for the log.
    async fn call_back(&self, node: &TailnetNode, caller: &Vouch) -> Result<(), &'static str> {
        let key = caller.peer_key.as_deref().ok_or("it has not proven its key")?;
        let asks = node.addrs.iter().map(|ip| async move { timeout(CALL_BACK, self.ask_address(*ip, node, key, caller)).await.unwrap_or(Err("it did not answer in time on one of its addresses")) });
        let mut yes = false;
        for answer in futures_util::future::join_all(asks).await {
            yes |= answer?;
        }
        if yes { Ok(()) } else { Err("nothing answers on that port there") }
    }

    /// One address: true for a yes, false when nothing listens there.
    async fn ask_address(&self, ip: IpAddr, node: &TailnetNode, key: &str, caller: &Vouch) -> Result<bool, &'static str> {
        use std::io::ErrorKind::{AddrNotAvailable, ConnectionRefused, HostUnreachable, NetworkUnreachable};
        let addr = SocketAddr::new(ip, self.tailscale.their_port(self.config.machines_port()));
        let mut stream = match TcpStream::connect(addr).await {
            Ok(s) => s,
            Err(e) if matches!(e.kind(), ConnectionRefused | HostUnreachable | NetworkUnreachable | AddrNotAvailable) => return Ok(false),
            Err(_) => return Err("one of its addresses could not be asked"),
        };
        // Out through Tailscale, as the pairing came in.
        if !stream.local_addr().is_ok_and(|a| node.here.contains(&a.ip().to_canonical())) {
            return Err("the way there does not run over Tailscale");
        }
        let nonce = crypto::b64(&crypto::random::<16>());
        let question = format!("{QUESTION} {} {} {key} {nonce}\n", caller.session_id, caller.peer_id);
        stream.write_all(question.as_bytes()).await.map_err(|_| "it closed the connection")?;
        let answer = short_line(&mut stream).await.ok_or("it gave no answer")?;
        let signature = answer.strip_prefix("yes ").ok_or("it did not say yes")?;
        let text = yes_text(&caller.session_id, &caller.peer_id, key, &self.local.device_id, &nonce);
        if crypto::verify_signature(key, &text, signature) { Ok(true) } else { Err("its yes was not for this pairing") }
    }

    /// A question on the listener.
    async fn answer_call_back(&self, mut stream: TcpStream, from: SocketAddr, local: SocketAddr) {
        let Ok(Some(question)) = timeout(Duration::from_secs(2), short_line(&mut stream)).await else { return };
        let answer = match self.own_dial(&question, from, local).await {
            Some(signature) => format!("yes {signature}\n"),
            None => "no\n".to_string(),
        };
        let _ = stream.write_all(answer.as_bytes()).await;
        let _ = stream.shutdown().await;
    }

    /// The signature for a yes: the question names a dial that is open here now, and this machine's own Tailscale says the
    /// asker is the machine it goes to. Anything without such a dial is a no before it costs a lookup.
    async fn own_dial(&self, question: &str, from: SocketAddr, local: SocketAddr) -> Option<String> {
        let [word, session, device, key, nonce] = question.split(' ').collect::<Vec<_>>().try_into().ok()?;
        if word != QUESTION || nonce.is_empty() {
            return None;
        }
        let dial = self.open_dial(session, device, key)?;
        let asker = self.vouched(from, local).await.ok()?;
        // The lookup took a moment: the dial must still be there.
        if asker.id != dial.0 || self.open_dial(session, device, key).as_ref() != Some(&dial) {
            return None;
        }
        Some(crypto::b64(&self.local.identity.sign(&yes_text(session, device, key, &dial.1, nonce))))
    }

    /// A trusted machine by name, tailnet name (short or full) or ID. Errors: `not_set_up` (no bridgey setup here),
    /// `unknown_device`, `not_trusted`, `not_a_machine` (a phone or an app).
    pub fn machine(&self, query: &str) -> Result<Peer, CliError> {
        self.need_setup()?;
        pick_machine(&self.trust(), query)
    }

    fn need_setup(&self) -> Result<(), CliError> {
        if self.setting_on("machines.enabled") { Ok(()) } else { Err(CliError::new("not_set_up", "This machine is not set up to move files. Run bridgey setup first.")) }
    }

    /// The device `bridgey forget` means: a machine by its Tailscale name, a device as every command finds one, or a
    /// machine that only asked to be trusted.
    pub fn to_forget(&self, query: Option<&str>) -> Result<Peer, CliError> {
        let trust = self.trust();
        if let Some([one]) = query.filter(|q| !trust.peers.contains_key(*q)).map(|q| trust.by_tailnet_name(q)).as_deref() {
            return Ok((*one).clone());
        }
        self.resolve(query).or_else(|e| {
            let r = query.and_then(|q| find_request(&trust, q)).ok_or(e)?;
            Ok(Peer { device_id: r.device_id.clone(), name: r.label().into(), platform: "cli".into(), ..Default::default() })
        })
    }

    /// The live route to a device in plain words: lan, tailscale, direct or relay. None without a session.
    pub fn route_to(&self, id: &str) -> Option<&'static str> {
        let status = self.status_json();
        let session = status["sessions"].as_array()?.iter().find(|s| s["device"] == id)?.clone();
        if session["tunnel"].as_str().is_some_and(|t| t.starts_with("tailnet")) {
            return Some("tailscale");
        }
        Some(match session["route"].as_str()? {
            "lan" => "lan",
            "relay" => "relay",
            // The core says vpn for any private network. It is Tailscale when the machine has such an address.
            "vpn" if self.trust().peers.get(id).is_some_and(|p| !learned_tailnet(p).is_empty()) => "tailscale",
            _ => "direct",
        })
    }

    fn machine_json(&self, peer: &Peer, seen: Option<&Seen>, bridgey: Value) -> Value {
        let m = peer.machine.as_ref();
        let route = self.route_to(&peer.device_id);
        let online = route.is_some() || seen.is_some_and(|s| s.online) || self.status_json()["online"].as_array().is_some_and(|o| o.iter().any(|i| i == peer.device_id.as_str()));
        let mut v = json!({
            "id": peer.device_id, "name": peer.name, "platform": peer.platform, "trusted": m.is_some(),
            "read": m.is_some_and(|m| m.read), "write": m.is_some_and(|m| m.write), "online": online, "bridgey": bridgey,
        });
        let mut put = |k: &str, t: Option<&str>| {
            if let Some(t) = t.filter(|t| !t.is_empty()) {
                v[k] = json!(t);
            }
        };
        put("via", m.map(|m| m.via.as_str()));
        put("tailnetName", seen.map(|s| s.dns.as_str()).or(m.and_then(|m| m.tailnet_name.as_deref())));
        put("os", seen.map(|s| s.os.as_str()));
        put("route", route);
        v
    }

    pub async fn op_machines(self: &Arc<Self>, _args: &Value) -> Result<Value, CliError> {
        let status = self.tailscale.status_full().await;
        let seen: Vec<Seen> = status.as_ref().map(tailnet::machines_in).unwrap_or_default().into_iter().filter(Seen::computer).collect();
        // Every machine is asked at once: one that is asleep costs its timeout, not everyone's.
        let slots = Arc::new(Semaphore::new(PROBES));
        let port = self.tailscale.their_port(self.config.machines_port());
        let mut probes = tokio::task::JoinSet::new();
        for s in seen.iter().filter(|s| s.online) {
            let (id, ip, slots) = (s.id.clone(), first_ip(s), slots.clone());
            probes.spawn(async move {
                let _slot = slots.acquire_owned().await;
                (id, tailnet::probe(SocketAddr::new(ip, port), PROBE).await)
            });
        }
        let mut answers: HashMap<String, bool> = HashMap::new();
        while let Some(done) = probes.join_next().await {
            if let Ok((id, up)) = done {
                answers.insert(id, up);
            }
        }
        let mut shown: HashSet<&str> = HashSet::new();
        let trust = self.trust();
        let mut machines: Vec<Value> = Vec::new();
        // Half a trust: `waiting` asked for a yes here, `approved` has one and still needs its own.
        let half = |node: &str, v: &mut Value| {
            if let Some(r) = trust.requests.iter().find(|r| r.tailnet_id == node && r.live(now_ms())) {
                v[if r.yes.is_none() { "waiting" } else { "approved" }] = json!(true);
                v["id"] = json!(v["id"].as_str().unwrap_or(&r.device_id));
            }
        };
        for p in trust.peers.values().filter(|p| p.machine.is_some() || p.platform == "cli") {
            // The node ID it was trusted with, else (paired by code) an address it told us, which only joins two lines.
            let node = p.node();
            let told = learned_tailnet(p);
            let row = seen.iter().find(|s| if let Some(n) = node { s.id == n } else { s.ips.iter().any(|ip| told.contains(ip)) }).filter(|s| !shown.contains(s.id.as_str()));
            if let Some(s) = row {
                shown.insert(&s.id);
            }
            let mut v = self.machine_json(p, row, json!(true));
            if let Some(node) = node.or(row.map(|s| s.id.as_str())) {
                half(node, &mut v);
            }
            machines.push(v);
        }
        for s in seen.iter().filter(|s| !shown.contains(s.id.as_str())) {
            let mut v = json!({
                "name": s.label(), "tailnetName": s.dns, "os": s.os, "platform": "tailnet", "trusted": false, "read": false, "write": false,
                "online": s.online, "bridgey": answers.get(&s.id),
            });
            half(&s.id, &mut v);
            machines.push(v);
        }
        // One that asked and has left Tailscale since.
        let known: HashSet<&str> = seen.iter().map(|s| s.id.as_str()).chain(trust.peers.values().filter_map(Peer::node)).collect();
        for r in trust.requests.iter().filter(|r| r.live(now_ms()) && !known.contains(r.tailnet_id.as_str())) {
            let mut v = json!({"name": r.label(), "tailnetName": r.tailnet_name, "platform": "tailnet", "trusted": false, "read": false, "write": false, "online": false, "bridgey": null});
            half(&r.tailnet_id, &mut v);
            machines.push(v);
        }
        // Stable: the rest stays online first, then by name.
        machines.sort_by_key(|m| match (m["trusted"] == true, m["waiting"] == true || m["approved"] == true) {
            (true, _) => (0, m["name"].as_str().unwrap_or("").to_lowercase()),
            (_, true) => (1, m["name"].as_str().unwrap_or("").to_lowercase()),
            _ => (2, String::new()),
        });
        let mut tailscale = json!({"running": status.is_ok(), "trust": self.trusts_tailscale()});
        if self.trusts_tailscale() {
            tailscale["listener"] = json!({"ready": self.listener.ready(), "error": self.listener.problem()});
        }
        match &status {
            Ok(s) => {
                let account = s["Self"]["UserID"].as_u64().and_then(|u| s["User"][u.to_string()]["LoginName"].as_str());
                if let Some(a) = account {
                    tailscale["account"] = json!(printable(a, 128));
                }
            }
            Err(e) => tailscale["error"] = json!(e),
        }
        Ok(json!({"thisMachine": status.as_ref().ok().and_then(tailnet::own_label).unwrap_or_else(|| self.local.name()), "machines": machines, "tailscale": tailscale}))
    }

    pub async fn op_trust(self: &Arc<Self>, args: &Value, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<Value, CliError> {
        self.need_setup()?;
        let query = arg_str(args, "machine").ok_or_else(|| CliError::new("usage", "bridgey trust MACHINE (see bridgey machines)"))?;
        let rights = Rights { read: args["read"] == true, write: args["write"] == true };
        if !rights.read && !rights.write {
            return Err(CliError::new("usage", "A trusted machine may read, write or both."));
        }
        // A command with a person in front of it waits for the other machine; any other gets the state as it is.
        let wait = Duration::from_millis(args["waitMs"].as_u64().unwrap_or(0)).min(PATIENCE);
        let gone = async { while read_line(reader).await.is_some() {} };
        let done = tokio::select! {
            r = self.trust_machine(query, rights, wait, out) => r?,
            _ = gone => return Err(CliError::new("interrupted", "cancelled")),
        };
        Ok(match done {
            Trusted::Yes(peer, via) => {
                // What to call this machine there: its Tailscale name when that is how the two know each other.
                let label = if via == "tailscale" { self.tailscale.status().await.ok().and_then(|s| tailnet::own_label(&s)) } else { None };
                json!({"state": "trusted", "machine": self.machine_json(&peer, None, json!(true)), "via": via, "thisMachine": label.unwrap_or_else(|| self.local.name())})
            }
            Trusted::Waiting(s, me) => json!({
                "state": "waiting", "via": "tailscale", "next": format!("On {}: bridgey trust \"{me}\"", s.label()), "thisMachine": me,
                "machine": {"name": s.label(), "tailnetName": s.dns, "os": s.os, "platform": "tailnet", "trusted": false, "approved": true, "read": false, "write": false, "online": s.online, "bridgey": true},
            }),
        })
    }

    /// Finds the machine a person means and trusts it. What a device says about itself, its Bridgey name first of all,
    /// never decides here: an ID or a Tailscale name does. A name of its own counts only while no Tailscale machine has it.
    async fn trust_machine(self: &Arc<Self>, query: &str, rights: Rights, wait: Duration, out: &mut Out) -> Result<Trusted, CliError> {
        let trust = self.trust();
        let ready = |p: &Peer| p.pair_secret.is_some() || self.handle_for(&p.device_id).is_some();
        let install = |p: &&Peer| p.machine.is_some() || p.platform == "cli";
        let by_id = trust.peers.contains_key(query);
        if let Some(p) = trust.peers.get(query).filter(install) {
            return self.trust_paired(p, rights, out).await;
        }
        let status = self.tailscale.status_full().await;
        let all: Vec<Seen> = status.as_ref().map(tailnet::machines_in).unwrap_or_default();
        // One that asked is found by the ID the list shows as well.
        let asked = trust.requests.iter().find(|r| r.device_id == query && r.live(now_ms()));
        let seen = match asked {
            Some(r) => all.iter().find(|s| s.id == r.tailnet_id),
            None => tailnet::find_seen(&all, query).filter(|_| !by_id),
        };
        match trust.by_tailnet_name(query).as_slice() {
            [] => {}
            [p] if seen.is_none_or(|s| p.node() == Some(&s.id)) => {
                if ready(p) || seen.is_none() {
                    return self.trust_paired(p, rights, out).await;
                }
            }
            [p] => return Err(CliError::new("unknown_device", format!("Another machine is called {query} in Tailscale now. To change the one you trusted under that name: bridgey trust {}. To trust the new one, forget the old one first: bridgey forget {}", p.device_id, p.device_id))),
            many => return Err(ambiguous(query, many)),
        }
        let paired: Vec<Peer> = trust.matching(query).into_iter().cloned().collect();
        let installs: Vec<&Peer> = paired.iter().filter(install).collect();
        if let Some(s) = seen {
            // Trusted under this node, or paired by code over it: the same machine, whatever it calls itself.
            if let Some(p) = trust.peers.values().filter(install).find(|p| p.node() == Some(&s.id) && ready(p)) {
                return self.trust_paired(p, rights, out).await;
            }
            let other = installs.first().map(|p| p.device_id.as_str());
            if self.trusts_tailscale() && s.computer() {
                let me = status.as_ref().ok().and_then(tailnet::own_label).unwrap_or_else(|| self.local.name());
                return self.trust_tailnet(s, &me, rights, wait, out).await.map_err(|e| with_id(e, s.label(), other));
            }
            if let Some(id) = other {
                return Err(CliError::new("unknown_device", format!("{query} is a machine in Tailscale, and Bridgey cannot tell whether it is the device you paired under that name. If it is: bridgey trust {id}")));
            }
            if paired.is_empty() && !s.computer() {
                return Err(CliError::new("not_a_machine", format!("{} is not a Mac or a Linux machine. Only those can run the bridgey command.", s.label())));
            }
        }
        if installs.len() > 1 {
            return Err(ambiguous(query, &installs));
        }
        if let (Err(e), true) = (&status, self.trusts_tailscale()) {
            return Err(match installs.first() {
                Some(p) => CliError::new("unreachable", format!("Tailscale could not be asked whether another machine is called {query}: {e}. To trust the device you paired under that name: bridgey trust {}", p.device_id)),
                None => CliError::new("unreachable", format!("Tailscale could not be asked about {query}: {e}.")),
            });
        }
        if let Some(p) = installs.first() {
            return self.trust_paired(p, rights, out).await;
        }
        match paired.as_slice() {
            [] => {
                let more = if self.trusts_tailscale() { "See bridgey machines." } else { "Pair with it by code first (bridgey pair), or let Tailscale vouch for your machines (bridgey setup)." };
                Err(CliError::new("unknown_device", format!("No machine is called {query}. {more}")))
            }
            [p] => {
                // Paired, but it never said what it is: another install does in every session.
                let _ = self.ensure(p, Duration::from_secs(10)).await;
                let until = Instant::now() + Duration::from_secs(3);
                loop {
                    let changed = self.changed.notified();
                    if let Some(p) = self.trust().peers.get(&p.device_id).filter(|p| p.platform == "cli") {
                        return self.trust_paired(p, rights, out).await;
                    }
                    if self.handle_for(&p.device_id).is_none() || timeout_at(until, changed).await.is_err() {
                        break;
                    }
                }
                Err(CliError::new("not_a_machine", format!("{} is a phone or the Bridgey app, or it is not reachable to say otherwise. Only computers with the bridgey command can be trusted.", p.name)))
            }
            many => Err(ambiguous(query, &many.iter().collect::<Vec<_>>())),
        }
    }

    /// A device a person paired by code, or a machine whose rights change. Nobody else has to agree.
    async fn trust_paired(&self, peer: &Peer, rights: Rights, out: &mut Out) -> Result<Trusted, CliError> {
        let peer = self.set_machine(&peer.device_id, rights)?;
        if self.features(&peer.device_id).get("machine_files_draft1").is_some_and(|v| *v == false) {
            out.event(json!({"event": "waiting", "message": format!("Trusted here. Now run bridgey setup on {}, then bridgey trust there.", peer.name)})).await;
        }
        let via = peer.machine.as_ref().map(|m| m.via.clone()).unwrap_or_default();
        Ok(Trusted::Yes(Box::new(peer), via))
    }

    /// Dials a tailnet machine. When nobody there has said yes, the yes given here stays, and this waits for theirs for as
    /// long as `wait`.
    async fn trust_tailnet(self: &Arc<Self>, seen: &Seen, me: &str, rights: Rights, wait: Duration, out: &mut Out) -> Result<Trusted, CliError> {
        let name = seen.label();
        if !seen.online {
            return Err(CliError::new("unreachable", format!("{name} is offline in Tailscale. Run this again when it is on.")));
        }
        self.need_listener().await?;
        out.event(json!({"event": "dialling"})).await;
        let deadline = Instant::now() + wait;
        let (mut said, mut told, mut again) = (false, false, 0);
        loop {
            match self.dial_machine(seen, me, rights).await? {
                Dial::Trusted(peer) => return self.settled(&peer.device_id, name).await,
                Dial::Crossed | Dial::Busy(_) if again < 3 => {
                    again += 1;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                Dial::Busy(e) if !said => return Err(e),
                Dial::NotThere if Instant::now() >= deadline && !said => {
                    return Err(CliError::new("unreachable", format!("Bridgey does not answer on {name}. Run bridgey setup there and say yes to trust by Tailscale. Then run this again.")));
                }
                Dial::NotThere if !said => {
                    if !told {
                        told = true;
                        out.event(json!({"event": "waiting", "message": format!("Bridgey does not answer on {name}. Run bridgey setup there and say yes to trust by Tailscale. Waiting {}.", minutes(wait))})).await;
                    }
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
                Dial::Waiting | Dial::Crossed | Dial::NotThere | Dial::Busy(_) => {
                    if !said && !wait.is_zero() {
                        out.event(json!({"event": "waiting", "message": format!("{name} needs your yes too. Run this there: bridgey trust \"{me}\". Waiting {}.", minutes(wait))})).await;
                    }
                    said = true;
                    // That command dials this machine, finds the yes given here, and the machine appears.
                    let until = deadline.max(Instant::now() + MOMENT).min(Instant::now() + AGAIN);
                    loop {
                        let changed = self.changed.notified();
                        let there = self.trust().peers.into_values().find(|p| p.machine.as_ref().is_some_and(|m| m.tailnet_id.as_deref() == Some(&seen.id)) && self.handle_for(&p.device_id).is_some());
                        if let Some(p) = there {
                            return self.settled(&p.device_id, name).await;
                        }
                        if timeout_at(until, changed).await.is_err() {
                            break;
                        }
                    }
                    if Instant::now() >= deadline {
                        return Ok(Trusted::Waiting(seen.clone(), me.to_string()));
                    }
                }
            }
        }
    }

    async fn dial_machine(self: &Arc<Self>, seen: &Seen, me: &str, rights: Rights) -> Result<Dial, CliError> {
        let name = seen.label();
        let addr = SocketAddr::new(first_ip(seen), self.tailscale.their_port(self.config.machines_port()));
        let Ok(Ok(stream)) = timeout(Duration::from_secs(5), TcpStream::connect(addr)).await else { return Ok(Dial::NotThere) };
        let (Ok(remote), Ok(local)) = (stream.peer_addr(), stream.local_addr()) else { return Ok(Dial::NotThere) };
        // Before a byte goes out: a stranger at that address does not even learn this machine's name.
        let node = self.vouched(remote, local).await.map_err(|why| CliError::new("not_trusted", format!("{name} was not trusted: {why}.")))?;
        if node.id != seen.id {
            return Err(CliError::new("not_trusted", format!("{name} was not trusted: another machine has its address now.")));
        }
        match self.pair_machine(stream, remote, local, node, Some(rights)).await {
            Ok(peer) => Ok(Dial::Trusted(Box::new(peer))),
            Err(r) => match r.as_str() {
                "trust_crossed" => Ok(Dial::Crossed),
                // One that forgot this machine needs the same: a yes from the person there.
                "cancelled_remote:trust_waiting" | "cancelled_remote:trust_forgotten" => Ok(Dial::Waiting),
                "trust_refused_here" => Err(CliError::new("not_trusted", format!("{name} was not trusted: the second Tailscale check did not pass. The log here says why."))),
                r @ ("closed_before_pairing" | "closed_by_peer" | "read_failed" | "send" | "send_failed") => Ok(Dial::Busy(explain(r, name, me))),
                r => Err(explain(r, name, me)),
            },
        }
    }

    /// The pair secret and the addresses follow within moments. With them the two reconnect over any route.
    async fn settled(&self, id: &str, name: &str) -> Result<Trusted, CliError> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let changed = self.changed.notified();
            match self.trust().peers.get(id) {
                Some(p) if p.pair_secret.is_some() && p.learned.port != 0 => return Ok(Trusted::Yes(Box::new(p.clone()), "tailscale".into())),
                Some(_) if self.handle_for(id).is_some() && timeout_at(until, changed).await.is_ok() => {}
                _ => return Err(CliError::new("failed", format!("{name} is trusted, but the connection ended before the two could agree on how to meet again. Run bridgey trust {name} once more."))),
            }
        }
    }
}

fn minutes(wait: Duration) -> String {
    match wait.as_secs() {
        s @ 0..=90 => format!("up to {s} seconds"),
        s => format!("up to {} minutes", s.div_ceil(60)),
    }
}

/// A machine that asked, or that has this side's yes, by its ID or its Tailscale name.
fn find_request<'a>(trust: &'a Trust, query: &str) -> Option<&'a crate::store::Request> {
    let q = query.trim().trim_end_matches('.').to_lowercase();
    trust.requests.iter().find(|r| r.live(now_ms()) && (r.device_id == query || r.label().to_lowercase() == q || r.tailnet_name.to_lowercase() == q))
}

/// Waits for a caller's first byte, which tells a pairing from a call back, and finds it a place of that kind. None when
/// it said nothing, wants something else, or is over a limit.
async fn sort_caller(stream: &TcpStream, ip: IpAddr, door: &Arc<Door>) -> Option<(Lane, (Place, tokio::sync::OwnedSemaphorePermit))> {
    let mut first = [0u8; 1];
    let lane = match timeout(FIRST_BYTE, stream.peek(&mut first)).await {
        // `bridgey machines` on another machine, looking whether Bridgey is here.
        Ok(Ok(0) | Err(_)) => return None,
        Ok(Ok(_)) if first[0] == QUESTION.as_bytes()[0] => Lane::Question,
        // Silence and noise count against the address as a pairing would.
        _ => Lane::Pairing,
    };
    let mut gate = door.gate.lock().unwrap();
    if !gate.count(lane, ip, Instant::now()) || (lane == Lane::Pairing && first[0] != b'{') || !gate.enter(lane, ip) {
        return None;
    }
    drop(gate);
    let place = Place(door.clone(), Some(lane), ip);
    let slots = if lane == Lane::Pairing { &door.pairings } else { &door.questions };
    Some((lane, (place, slots.clone().try_acquire_owned().ok()?)))
}

/// One short line, complete with its line feed.
async fn short_line(stream: &mut TcpStream) -> Option<String> {
    let mut line = String::new();
    BufReader::new(stream.take(512)).read_line(&mut line).await.ok()?;
    line.strip_suffix('\n').map(str::to_string)
}

/// What a yes signs: the question's values, and the asker the dial goes to as the answering machine knows it. The first
/// field keeps it apart from everything else the identity key signs.
fn yes_text(session: &str, caller: &str, caller_key: &str, asker: &str, nonce: &str) -> Vec<u8> {
    [QUESTION, "yes", session, caller, caller_key, asker, nonce].join("\0").into_bytes()
}

/// Ends a pairing that is not confirmed, with the reason for the other end. Dropping `confirm` is a no as well, but one
/// without a reason, so it waits until the session is over.
async fn turn_down(vouch: Vouch, confirm: oneshot::Sender<bool>, rx: &mut mpsc::UnboundedReceiver<InviteEvent>, why: &'static str) {
    vouch.handle.close(why);
    let over = async { while rx.recv().await.is_some_and(|e| !matches!(e, InviteEvent::Failed(_))) {} };
    let _ = timeout(Duration::from_secs(2), over).await;
    drop(confirm);
}

/// Tells a caller why before closing. What it already sent is read first, or the close would cut the reason off.
async fn turn_away(mut stream: TcpStream, why: &str) {
    let mut cancel = Message::new("pairing.cancel", "");
    cancel.reason = Some(why.into());
    let _ = stream.write_all(format!("{}\n", cancel.encode()).as_bytes()).await;
    let _ = stream.shutdown().await;
    let mut rest = (&mut stream).take(64 * 1024);
    let _ = timeout(Duration::from_secs(1), tokio::io::copy(&mut rest, &mut tokio::io::sink())).await;
}

/// Tailscale could not vouch for a machine, and a device paired by code has the same name. It may well be the same one (a
/// tagged server, say), but only the person can tell: the ID says which is meant.
fn with_id(mut e: CliError, name: &str, by_code: Option<&str>) -> CliError {
    if let Some(id) = by_code {
        e.message.push_str(&format!(" A device you paired by code is called {name} too. To trust that one: bridgey trust {id}"));
    }
    e
}

fn ambiguous(query: &str, devices: &[&Peer]) -> CliError {
    let list: Vec<String> = devices.iter().take(8).map(|p| format!("{} is {}", p.name, p.device_id)).collect();
    CliError::new("unknown_device", format!("{query} means more than one device. Use the ID: {}", list.join(", ")))
}

/// A machine among the paired devices. An ID or the Tailscale name it was trusted under wins over names the devices give
/// themselves. Of those, trusted ones come first, so a phone that takes a machine's name changes nothing.
fn pick_machine(trust: &Trust, query: &str) -> Result<Peer, CliError> {
    match trust.by_tailnet_name(query).as_slice() {
        _ if trust.peers.contains_key(query) => {}
        [one] => return Ok((*one).clone()),
        [] => {}
        many => return Err(ambiguous(query, many)),
    }
    let matches = trust.matching(query);
    let trusted: Vec<&Peer> = matches.iter().copied().filter(|p| p.machine.is_some()).collect();
    match (trusted.as_slice(), matches.first()) {
        ([one], _) => Ok((*one).clone()),
        ([_, _, ..], _) => Err(ambiguous(query, &trusted)),
        ([], Some(p)) if matches.iter().any(|p| p.platform == "cli") => Err(CliError::new("not_trusted", format!("{} is paired but not trusted with files. Run bridgey trust {} here.", p.name, p.name))),
        ([], Some(p)) => Err(CliError::new("not_a_machine", format!("{} is a phone or the Bridgey app, not a machine with the bridgey command.", p.name))),
        ([], None) if find_request(trust, query).is_some_and(|r| r.yes.is_none()) => Err(CliError::new("not_trusted", format!("{query} asked to be trusted and has no access yet. If it is yours, run bridgey trust {query} here."))),
        ([], None) if find_request(trust, query).is_some() => Err(CliError::new("not_trusted", format!("{query} still needs your yes: run bridgey trust there, with the name of this machine."))),
        ([], None) => Err(CliError::new("unknown_device", format!("No trusted machine is called {query}. See bridgey machines, then bridgey trust {query}."))),
    }
}

/// The tailnet addresses a device told us about. Good for a label, never for a decision.
fn learned_tailnet(peer: &Peer) -> Vec<IpAddr> {
    peer.learned.addrs.iter().filter_map(|a| a["a"].as_str()?.parse().ok()).filter(|ip| tailnet::is_tailnet(*ip)).collect()
}

/// IPv4 first, as the pairing by code dials.
fn first_ip(seen: &Seen) -> IpAddr {
    seen.ips.iter().copied().min_by_key(|ip| ip.is_ipv6()).expect("a listed machine has an address")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{self, Event, Local, Mode, Spec};
    use crate::store::Machine;
    use crate::tailnet::{Fake, Tailscale};

    struct Install {
        daemon: Arc<Daemon>,
        fake: Arc<Fake>,
        dir: std::path::PathBuf,
        _lock: std::fs::File,
    }

    impl Drop for Install {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Install {
        fn id(&self) -> String {
            self.daemon.local.device_id.clone()
        }

        fn peers(&self) -> Vec<Peer> {
            self.daemon.trust().peers.into_values().collect()
        }

        fn set(&self, key: &str, value: &str) {
            let mut c = crate::config::Config::load(&self.daemon.paths).unwrap();
            c.set(key, value).unwrap();
            c.save(&self.daemon.paths).unwrap();
        }
    }

    /// What Tailscale says about the machine `them`, whose connections come from loopback here.
    fn whois(them: &str, user: u64) -> Value {
        json!({"Node": {"StableID": them, "Name": format!("{them}.example.ts.net."), "User": user, "Addresses": ["127.0.0.1/32"], "Hostinfo": {"OS": "linux"}}, "UserProfile": {"ID": user}, "CapMap": null})
    }

    /// An install in a temporary folder whose Tailscale is `me` on account 7 and sees `them` on the same one.
    async fn install(me: &str, them: &str, port: u16) -> Install {
        let dir = std::env::temp_dir().join(format!("bridgey-trust-{}", crate::crypto::uuid4()));
        let paths = crate::paths::Paths { profile: "test".into(), config: dir.join("config.toml"), keys: dir.join("keys"), state: dir.join("state"), run: dir.join("run"), root: dir.clone() };
        let mut config = crate::config::Config { table: Default::default() };
        config.table.insert("control_url".into(), toml::Value::String(String::new()));
        for (k, v) in [("device_name", me), ("machines.enabled", "on"), ("machines.tailscale", "on"), ("machines.port", &port.to_string())] {
            config.set(k, v).unwrap();
        }
        config.save(&paths).unwrap();
        let peer = json!({"ID": them, "HostName": them, "DNSName": format!("{them}.example.ts.net."), "TailscaleIPs": ["127.0.0.1"], "UserID": 7, "OS": "linux", "Online": true});
        let status = json!({"BackendState": "Running", "Self": {"ID": me, "DNSName": format!("{me}.example.ts.net."), "UserID": 7, "TailscaleIPs": ["127.0.0.1"]}, "Peer": {"k": peer}, "User": {"7": {"LoginName": "someone@example.com"}}});
        let fake = Arc::new(Fake { status: Mutex::new(status), whois: Mutex::new(vec![whois(them, 7)]), ..Default::default() });
        let (daemon, _lock) = Daemon::start(paths, true, Tailscale { fake: Some(fake.clone()) }).await.unwrap();
        Install { daemon, fake, dir, _lock }
    }

    /// Two installs that never met, each listening. The ports differ because they share one loopback address.
    async fn two() -> (Install, Install) {
        let free = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (x, y) = (free(), free());
        let (pa, pb) = (x.local_addr().unwrap().port(), y.local_addr().unwrap().port());
        drop((x, y));
        let (a, b) = (install("alpha", "beta", pa).await, install("beta", "alpha", pb).await);
        *a.fake.their_port.lock().unwrap() = Some(pb);
        *b.fake.their_port.lock().unwrap() = Some(pa);
        for i in [&a, &b] {
            i.daemon.start_machines();
            i.daemon.need_listener().await.unwrap();
        }
        (a, b)
    }

    /// What the machine at the caller's address says when it is called back.
    #[derive(Clone, Copy, Debug)]
    enum Says {
        Yes,
        No,
        Nothing,
        YesForAnotherSession,
        YesToAnotherQuestion,
        YesWithAnotherKey,
        Noise,
        Closed,
        NoListener,
    }

    /// Dials `b` as a program that is not the daemon would, with `says` at the port `b` calls back, and shows `features`
    /// once it is authenticated. Returns why the session ended.
    async fn rogue(b: &Install, says: Says, features: Value, then: impl Fn()) -> String {
        let key = || crypto::SigningKey::from_pkcs8(&crypto::SigningKey::generate_pkcs8()).unwrap();
        let identity = key();
        let identity_public = crypto::b64(&identity.public_raw());
        let me = Arc::new(Local { device_id: crypto::uuid4(), device_name: std::sync::RwLock::new("rogue".into()), identity: Arc::new(identity), identity_public });
        let port = TcpListener::bind("127.0.0.1:0").await.unwrap();
        *b.fake.their_port.lock().unwrap() = Some(port.local_addr().unwrap().port());
        let (caller, asker) = (me.clone(), b.id());
        let _answering = AbortOnDrop(tokio::spawn(async move {
            if matches!(says, Says::NoListener) {
                return;
            }
            let (mut stream, _) = port.accept().await.unwrap();
            let question = short_line(&mut stream).await.unwrap();
            let [_, session, device, k, nonce] = question.split(' ').collect::<Vec<_>>().try_into().unwrap();
            assert_eq!((device, k), (caller.device_id.as_str(), caller.identity_public.as_str()));
            let other = crypto::uuid4();
            let yes = |session: &str, nonce: &str, by: &crypto::SigningKey| format!("yes {}\n", crypto::b64(&by.sign(&yes_text(session, device, k, &asker, nonce))));
            let answer = match says {
                Says::Yes => yes(session, nonce, &caller.identity),
                Says::YesForAnotherSession => yes(&other, nonce, &caller.identity),
                Says::YesToAnotherQuestion => yes(session, "bm9uY2U=", &caller.identity),
                Says::YesWithAnotherKey => yes(session, nonce, &key()),
                Says::No => "no\n".into(),
                Says::Noise => "yes\n".into(),
                Says::Nothing => std::future::pending().await,
                Says::Closed | Says::NoListener => return,
            };
            let _ = stream.write_all(answer.as_bytes()).await;
        }));
        let stream = TcpStream::connect(("127.0.0.1", b.daemon.config.machines_port())).await.unwrap();
        let spec = Spec { local_id: 1, port: 0, token: String::new(), exporter: String::new(), tunnel: "test".into(), quic_client: true, mode: Mode::MachineDial, direct: Some(stream) };
        let (tx, mut rx) = mpsc::unbounded_channel();
        session::spawn(spec, me, Arc::new(|_| None), tx);
        loop {
            match rx.recv().await.expect("the session ends with a reason") {
                Event::Code { confirm, .. } => drop(confirm.send(true)),
                Event::Authenticated { handle, .. } => {
                    then();
                    handle.send_json("features.update", &features);
                }
                Event::Closed { reason, .. } => return reason,
                _ => {}
            }
        }
    }

    fn features(machines: bool) -> Value {
        crate::daemon::own_features(false, crate::files::Switches { fast: true, resume: true }, machines)
    }

    /// `bridgey trust NAME` as the socket would run it, waiting for the other side this long; and the events it sent.
    async fn trust_for(on: &Install, name: &str, read: bool, write: bool, wait_ms: u64) -> (Result<Value, CliError>, String) {
        let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
        let (mut reader, writer) = crate::ipc::Conn::new(server).split();
        let mut out = Out::new(writer);
        let result = on.daemon.op_trust(&json!({"machine": name, "read": read, "write": write, "waitMs": wait_ms}), &mut reader, &mut out).await;
        drop((out, reader));
        let mut events = String::new();
        client.read_to_string(&mut events).await.unwrap();
        (result, events)
    }

    async fn trust(on: &Install, name: &str, read: bool, write: bool) -> Result<Value, CliError> {
        trust_for(on, name, read, write, 0).await.0
    }

    /// Who has asked `on` to be trusted, or has its yes, as (Tailscale node, the yes).
    fn requests(on: &Install) -> Vec<(String, Option<Rights>)> {
        on.daemon.trust().requests.into_iter().map(|r| (r.tailnet_id, r.yes)).collect()
    }

    /// The same install after a restart: a new process with the files of the old one, on another port.
    async fn restarted(old: &Install, peer: &Install) -> Install {
        fn copy(from: &std::path::Path, to: &std::path::Path) {
            std::fs::create_dir_all(to).unwrap();
            for e in std::fs::read_dir(from).unwrap().flatten() {
                match e.file_type().unwrap() {
                    t if t.is_dir() => copy(&e.path(), &to.join(e.file_name())),
                    _ => drop(std::fs::copy(e.path(), to.join(e.file_name())).unwrap()),
                }
            }
        }
        let dir = std::env::temp_dir().join(format!("bridgey-trust-{}", crypto::uuid4()));
        copy(&old.dir, &dir);
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let paths = crate::paths::Paths { profile: "test".into(), config: dir.join("config.toml"), keys: dir.join("keys"), state: dir.join("state"), run: dir.join("run"), root: dir.clone() };
        let mut c = crate::config::Config::load(&paths).unwrap();
        c.set("machines.port", &port.to_string()).unwrap();
        c.save(&paths).unwrap();
        let (daemon, _lock) = Daemon::start(paths, true, Tailscale { fake: Some(old.fake.clone()) }).await.unwrap();
        *peer.fake.their_port.lock().unwrap() = Some(port);
        daemon.start_machines();
        daemon.need_listener().await.unwrap();
        Install { daemon, fake: old.fake.clone(), dir, _lock }
    }

    async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{what}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_installs_trust_each_other_and_can_reconnect() {
        let (a, b) = two().await;
        assert_eq!(trust(&a, "beta", true, false).await.unwrap()["state"], "waiting");
        let v = trust(&b, "alpha", true, true).await.unwrap();
        assert_eq!((v["state"].as_str(), v["via"].as_str(), v["machine"]["id"].as_str()), (Some("trusted"), Some("tailscale"), Some(a.id().as_str())));
        assert_eq!((v["machine"]["route"].as_str(), v["thisMachine"].as_str()), (Some("tailscale"), Some("beta")));
        until("both ends have the pair secret and addresses", || [&a, &b].iter().all(|i| i.peers().first().is_some_and(|p| p.pair_secret.is_some() && p.learned.port != 0))).await;
        let (at_a, at_b) = (a.peers().remove(0), b.peers().remove(0));
        assert_eq!(at_a.pair_secret, at_b.pair_secret);
        assert_eq!((at_a.identity_key.as_str(), at_b.identity_key.as_str()), (b.daemon.local.identity_public.as_str(), a.daemon.local.identity_public.as_str()));
        // Each side sets its own record: a's --read-only says nothing about what b allows.
        let (ma, mb) = (at_a.machine.unwrap(), at_b.machine.unwrap());
        assert_eq!((ma.read, ma.write, ma.via.as_str(), ma.tailnet_id.as_deref()), (true, false, "tailscale", Some("beta")));
        assert_eq!((mb.read, mb.write, mb.via.as_str(), mb.tailnet_id.as_deref()), (true, true, "tailscale", Some("alpha")));
        assert!(b.fake.asked.load(std::sync::atomic::Ordering::Relaxed) >= 2, "asked again before the code was confirmed");
        assert_eq!(a.daemon.machine("beta.example.ts.net").unwrap().device_id, b.id());
        // The pairing's own connection goes. The core brings the two together again with what they exchanged.
        a.daemon.handle_for(&b.id()).unwrap().close("test");
        until("the session ended", || a.daemon.handle_for(&b.id()).is_none()).await;
        if a.daemon.node.addresses()["addrs"].as_array().is_some_and(|l| !l.is_empty()) {
            a.daemon.ensure(&a.daemon.machine("beta").unwrap(), Duration::from_secs(15)).await.unwrap();
            assert_ne!(a.daemon.route_to(&b.id()), None);
        }
        // b forgets a, record and all. a cannot let itself back in, or even ask; b's own word does it.
        assert!(b.daemon.forget(&a.id()).unwrap());
        assert!(b.peers().is_empty());
        a.daemon.forget(&b.id()).unwrap();
        assert_eq!(trust(&a, "beta", true, true).await.unwrap()["state"], "waiting");
        assert!(b.peers().is_empty() && requests(&b).is_empty());
        assert_eq!(trust(&b, "alpha", false, true).await.unwrap()["state"], "trusted");
        assert!(!b.peers()[0].machine.as_ref().unwrap().read);
    }

    /// The connection two machines were trusted on is one slow TCP connection. They leave it for the core's own, but not
    /// at once and not while files are on their way.
    #[tokio::test(flavor = "multi_thread")]
    async fn trusted_machines_leave_the_pairing_connection() {
        let (a, b) = two().await;
        trust(&a, "beta", true, true).await.unwrap();
        trust(&b, "alpha", true, true).await.unwrap();
        until("both ends have the pair secret and addresses", || [&a, &b].iter().all(|i| i.peers().first().is_some_and(|p| p.pair_secret.is_some() && p.learned.port != 0))).await;
        if a.daemon.node.addresses()["addrs"].as_array().is_none_or(|l| l.is_empty()) {
            return;
        }
        let on_pairing = |i: &Install| i.daemon.status_json()["sessions"].as_array().is_some_and(|s| s.iter().any(|s| s["tunnel"].as_str().is_some_and(|t| t.starts_with("tailnet"))));
        let (low, high) = if a.id() < b.id() { (&a, &b) } else { (&b, &a) };
        let row = |ended_at| crate::daemon::TransferInfo { transfer_id: "t".into(), device: high.id(), name: "f".into(), bytes: 0, total: 1, state: "sending".into(), started_at: now_ms(), ended_at, incoming: false, path: None, resumed_from: None };
        low.daemon.leave_pairings(now_ms());
        low.daemon.transfer_update(row(None));
        low.daemon.leave_pairings(now_ms() + 10_000);
        high.daemon.leave_pairings(now_ms() + 10_000);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(on_pairing(low) && on_pairing(high), "too early, busy, or the other end's turn");
        low.daemon.transfer_update(row(Some(now_ms())));
        low.daemon.leave_pairings(now_ms() + 10_000);
        until("both ends moved to the core's connection", || [low, high].iter().all(|i| !on_pairing(i) && i.daemon.status_json()["sessions"].as_array().is_some_and(|s| s.len() == 1))).await;
        assert!(low.daemon.handle_for(&high.id()).is_some() && high.daemon.handle_for(&low.id()).is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_check_on_either_end_saves_nothing() {
        let (a, b) = two().await;
        // b's Tailscale says the caller is on another account.
        *b.fake.whois.lock().unwrap() = vec![whois("alpha", 8)];
        assert_eq!(trust(&a, "beta", true, true).await.unwrap_err().extra["reason"], "trust_refused");
        // The first check passes and the second does not: another node has the address by then.
        *b.fake.whois.lock().unwrap() = vec![whois("alpha", 7), whois("gamma", 7)];
        assert_eq!(trust(&a, "beta", true, true).await.unwrap_err().code, "not_trusted");
        // a's own Tailscale has no answer about the machine it dialled.
        *b.fake.whois.lock().unwrap() = vec![whois("alpha", 7)];
        *a.fake.whois.lock().unwrap() = vec![Value::Null];
        assert_eq!(trust(&a, "beta", true, true).await.unwrap_err().code, "not_trusted");
        // The address answers as another node than the one the name stands for.
        *a.fake.whois.lock().unwrap() = vec![whois("gamma", 7)];
        assert_eq!(trust(&a, "beta", true, true).await.unwrap_err().code, "not_trusted");
        assert!(a.peers().is_empty() && b.peers().is_empty() && requests(&a).is_empty() && requests(&b).is_empty(), "not even an ask is noted");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn turning_the_setting_off_stops_a_pairing_that_runs() {
        // Off after every check and the call back passed: the last look at the setting is when it saves.
        let (a, b) = two().await;
        let port = *b.fake.their_port.lock().unwrap();
        assert_eq!(rogue(&b, Says::Yes, features(true), || b.set("machines.tailscale", "off")).await, "cancelled_remote:trust_off");
        assert!(b.peers().is_empty());
        // Off at the dialling end while the other one checks: it no longer answers the call back.
        b.set("machines.tailscale", "on");
        *b.fake.their_port.lock().unwrap() = port;
        let (confirm, _vouch, mut rx) = dial(&a, &b).await;
        a.set("machines.tailscale", "off");
        let _ = confirm.send(true);
        assert!(matches!(rx.recv().await, Some(InviteEvent::Failed(r)) if r == "cancelled_remote:trust_no_call_back"));
        assert!(a.peers().is_empty() && b.peers().is_empty());
    }

    /// `a` dials `b` and stops at the code, before it confirms.
    async fn dial(a: &Install, b: &Install) -> (oneshot::Sender<bool>, Vouch, mpsc::UnboundedReceiver<InviteEvent>) {
        let stream = TcpStream::connect(("127.0.0.1", b.daemon.config.machines_port())).await.unwrap();
        let node = a.daemon.vouched(stream.peer_addr().unwrap(), stream.local_addr().unwrap()).await.unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        a.daemon.start_machine_pairing(stream, node, Some(Rights { read: true, write: true }), tx);
        let Some(InviteEvent::Code { confirm, machine: Some(vouch), .. }) = rx.recv().await else { panic!("no code") };
        (confirm, vouch, rx)
    }

    /// A container or another user on the caller's machine: Tailscale vouches for the address, the daemon there does not.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_caller_its_own_machine_does_not_own_up_to_is_refused() {
        // One install each, so the limit of five a minute stays out of it, and all at once: silence takes its timeout.
        let mut cases = tokio::task::JoinSet::new();
        for says in [Says::No, Says::Nothing, Says::YesForAnotherSession, Says::YesToAnotherQuestion, Says::YesWithAnotherKey, Says::Noise, Says::Closed, Says::NoListener] {
            cases.spawn(async move {
                let (_a, b) = two().await;
                assert_eq!(rogue(&b, says, features(true), || ()).await, "cancelled_remote:trust_no_call_back", "{says:?}");
                assert!(b.peers().is_empty(), "{says:?}");
            });
        }
        while let Some(done) = cases.join_next().await {
            done.unwrap();
        }
        // The same caller passes when its machine says yes, so it is the answer that decides.
        let (_a, b) = two().await;
        let own = Arc::new(Mutex::new(0));
        let _ = timeout(Duration::from_secs(2), rogue(&b, Says::Yes, features(true), || *own.lock().unwrap() += 1)).await;
        assert_eq!((*own.lock().unwrap(), b.peers().len(), requests(&b)), (1, 0, vec![("alpha".to_string(), None)]), "it may ask, and that is all");
        // The real daemon there, which is not dialling, gives the refusal the person sees.
        let e = explain("cancelled_remote:trust_no_call_back", "beta", "alpha");
        assert!(e.code == "not_trusted" && e.message.contains("bridgey setup") && e.message.contains("machines.port"));
    }

    /// The asked daemon says yes only to the machine it dials, about that dial, while it is open.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_back_is_answered_only_for_an_open_dial() {
        let (a, b) = two().await;
        let (_confirm, vouch, _rx) = dial(&a, &b).await;
        assert_eq!(vouch.peer_id, b.id());
        let (id, key) = (a.id(), a.daemon.local.identity_public.clone());
        let ask = |question: String| {
            let port = a.daemon.config.machines_port();
            async move {
                let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                s.write_all(question.as_bytes()).await.unwrap();
                short_line(&mut s).await
            }
        };
        let good = format!("{QUESTION} {} {id} {key} bm9uY2U=\n", vouch.session_id);
        let yes = ask(good.clone()).await.unwrap();
        let text = |asker: &str| yes_text(&vouch.session_id, &id, &key, asker, "bm9uY2U=");
        let signature = yes.strip_prefix("yes ").unwrap();
        assert!(crypto::verify_signature(&key, &text(&b.id()), signature) && !crypto::verify_signature(&key, &text(&crypto::uuid4()), signature));
        let looked = a.fake.asked.load(Ordering::Relaxed);
        for (from, to) in [(vouch.session_id.as_str(), crypto::uuid4()), (id.as_str(), b.id()), (key.as_str(), b.daemon.local.identity_public.clone())] {
            assert_eq!(ask(good.replace(from, &to)).await.as_deref(), Some("no"));
        }
        assert_eq!(ask(format!("{QUESTION} x\n")).await.as_deref(), Some("no"));
        assert_eq!(a.fake.asked.load(Ordering::Relaxed), looked, "a wrong question costs no lookup");
        // Another machine asks about it.
        *a.fake.whois.lock().unwrap() = vec![whois("gamma", 7)];
        assert_eq!(ask(good.clone()).await.as_deref(), Some("no"));
        *a.fake.whois.lock().unwrap() = vec![whois("beta", 7)];
        assert!(ask(good.clone()).await.unwrap().starts_with("yes "));
        a.daemon.end_machine_pairing(vouch.handle.local_id, "trust_cancelled");
        assert_eq!(ask(good).await.as_deref(), Some("no"), "the dial is over");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_machines_that_dial_each_other_at_once_end_up_trusted() {
        // A race, so a few pairs of machines, side by side.
        let round = || async {
            let (a, b) = two().await;
            let (x, y) = tokio::join!(trust(&a, "beta", true, false), trust(&b, "alpha", true, true));
            assert_eq!((&x.unwrap()["state"], &y.unwrap()["state"]), (&json!("trusted"), &json!("trusted")));
            until("one pair secret", || a.peers()[0].pair_secret.is_some() && a.peers()[0].pair_secret == b.peers()[0].pair_secret).await;
            let m = a.peers()[0].machine.clone().unwrap();
            assert_eq!((m.read, m.write), (true, false), "the other's dial does not widen what this end chose");
            // Both keep the same connection, and it outlives the spare one.
            tokio::time::sleep(Duration::from_millis(5500)).await;
            assert!(a.daemon.handle_for(&b.id()).is_some() && b.daemon.handle_for(&a.id()).is_some());
        };
        tokio::join!(round(), round(), round());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_changed_key_and_an_install_that_is_not_set_up_are_refused() {
        let (a, b) = two().await;
        // b has a under another key (a was set up again).
        let old = json!({"deviceId": a.id(), "name": "alpha", "platform": "cli", "identityKey": "old", "pairedAt": 1});
        b.daemon.insert_peer(serde_json::from_value(old).unwrap());
        assert_eq!(trust(&a, "beta", true, true).await.unwrap_err().extra["reason"], "trust_key_changed");
        assert_eq!((b.peers()[0].identity_key.as_str(), &b.peers()[0].machine), ("old", &None));
        b.daemon.forget(&a.id()).unwrap();
        // A peer with the right account whose feature map shows no files between machines (an app, or no setup there).
        assert_eq!(rogue(&b, Says::Yes, features(false), || ()).await, "cancelled_remote:trust_not_a_machine");
        assert!(b.peers().is_empty());
        a.set("machines.enabled", "off");
        assert_eq!(a.daemon.machine("beta").unwrap_err().code, "not_set_up");
    }

    /// A paired device that takes the name of a tailnet machine is not trusted in its place; its ID still works.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_paired_device_cannot_take_a_tailnet_machines_name() {
        let (a, b) = two().await;
        let id = crate::crypto::uuid4();
        a.daemon.insert_peer(Peer { device_id: id.clone(), name: "beta".into(), platform: "cli".into(), identity_key: "k".into(), pair_secret: Some(crate::crypto::b64(&[1; 32])), ..Default::default() });
        *a.fake.whois.lock().unwrap() = vec![whois("beta", 8)];
        let e = trust(&a, "beta", true, true).await.unwrap_err();
        assert!(e.code == "not_trusted" && e.message.contains(&id), "{}", e.message);
        assert!(a.peers()[0].machine.is_none());
        let v = trust(&a, &id, false, true).await.unwrap();
        assert_eq!((v["via"].as_str(), &v["machine"]["read"], &v["machine"]["write"]), (Some("code"), &json!(false), &json!(true)));
        // Known by code over that very Tailscale machine, the name is enough: nothing has to be dialled.
        a.daemon.insert_peer(Peer { device_id: id.clone(), name: "whatever".into(), platform: "cli".into(), identity_key: "k".into(), pair_secret: Some(crypto::b64(&[1; 32])), paired_node: Some("beta".into()), ..Default::default() });
        assert_eq!(trust(&a, "beta", true, true).await.unwrap()["machine"]["id"], json!(id));
        drop(b);
    }

    /// One yes gives nothing at all; the second one, on the other machine, gives what each side chose.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_waiting_machine_gets_nothing_until_it_is_approved_here() {
        let (a, b) = two().await;
        let v = trust(&a, "beta", true, false).await.unwrap();
        assert_eq!((v["state"].as_str(), v["next"].as_str(), v["machine"]["trusted"].as_bool()), (Some("waiting"), Some("On beta: bridgey trust \"alpha\""), Some(false)));
        assert_eq!((requests(&a), requests(&b)), (vec![("beta".into(), Some(Rights { read: true, write: false }))], vec![("alpha".into(), None)]));
        // No session, no record, no place among the machines, at either end.
        for (i, other, id) in [(&a, "beta", b.id()), (&b, "alpha", a.id())] {
            assert!(i.peers().is_empty() && i.daemon.handle_for(&id).is_none());
            assert_eq!(i.daemon.machine(other).unwrap_err().code, "not_trusted");
            assert_eq!(i.daemon.machine(&id).unwrap_err().code, "not_trusted");
        }
        let row = |v: Value| v["machines"].as_array().unwrap().iter().map(|m| (m["name"].as_str().unwrap().to_string(), m["trusted"] == true, m["waiting"] == true, m["approved"] == true)).collect::<Vec<_>>();
        assert_eq!(row(b.daemon.op_machines(&json!({})).await.unwrap()), [("alpha".to_string(), false, true, false)]);
        assert_eq!(row(a.daemon.op_machines(&json!({})).await.unwrap()), [("beta".to_string(), false, false, true)]);
        // Asking again changes nothing. The yes on the other machine settles it, by the ID the list shows too.
        assert_eq!(trust(&a, "beta", true, false).await.unwrap()["state"], "waiting");
        assert_eq!(trust(&b, &a.id(), false, true).await.unwrap()["state"], "trusted");
        until("both saved", || a.peers().len() == 1 && b.peers().len() == 1).await;
        let may = |i: &Install| i.peers()[0].machine.as_ref().map(|m| (m.read, m.write)).unwrap();
        assert_eq!((may(&a), may(&b)), ((true, false), (false, true)), "each side allows what its own person chose");
        assert!(requests(&a).is_empty() && requests(&b).is_empty());
    }

    /// The person was at the other machine first: the dial from here then finds that yes, at once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_approved_before_it_dials_is_trusted_at_once() {
        let (a, b) = two().await;
        assert_eq!(trust(&b, "alpha", true, false).await.unwrap()["state"], "waiting");
        let started = Instant::now();
        assert_eq!(trust(&a, "beta", true, true).await.unwrap()["state"], "trusted");
        assert!(started.elapsed() < MOMENT, "no waiting");
        assert_eq!(b.peers()[0].machine.as_ref().map(|m| (m.read, m.write)), Some((true, false)));
    }

    /// `bridgey trust` at a terminal says what to run on the other machine and goes on when that is done.
    #[tokio::test(flavor = "multi_thread")]
    async fn trust_waits_for_the_yes_on_the_other_machine() {
        let (a, b) = two().await;
        let second = async {
            until("alpha asked", || !requests(&b).is_empty()).await;
            trust(&b, "alpha", true, true).await.unwrap()
        };
        let ((v, events), w) = tokio::join!(trust_for(&a, "beta", true, true, 20_000), second);
        assert_eq!((&v.unwrap()["state"], &w["state"]), (&json!("trusted"), &json!("trusted")));
        assert!(events.contains("\"waiting\"") && events.contains("bridgey trust \\\"alpha\\\""), "{events}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn waiting_survives_a_restart_and_ends_after_a_day() {
        let (a, b) = two().await;
        assert_eq!(trust(&a, "beta", true, true).await.unwrap()["state"], "waiting");
        // Both processes start again: the ask is there on one side and the yes on the other.
        let b2 = restarted(&b, &a).await;
        let a2 = restarted(&a, &b2).await;
        assert_eq!((requests(&a2).len(), requests(&b2)), (1, vec![("alpha".into(), None)]));
        assert_eq!(trust(&b2, "alpha", true, true).await.unwrap()["state"], "trusted");
        assert_eq!(a2.peers().len(), 1);
        // A day later neither the ask nor the yes counts.
        let (a, b) = two().await;
        assert_eq!(trust(&a, "beta", true, true).await.unwrap()["state"], "waiting");
        for i in [&a, &b] {
            i.daemon.age_requests(24 * 3600 * 1000 + 1);
        }
        let rows = b.daemon.op_machines(&json!({})).await.unwrap();
        assert!(rows["machines"][0]["waiting"].is_null());
        assert_eq!(trust(&b, "alpha", true, true).await.unwrap()["state"], "waiting", "the old yes at alpha is over");
        assert!(a.peers().is_empty() && b.peers().is_empty());
        assert_eq!(requests(&a), [("beta".to_string(), None)], "now beta is the one that asked");
        // A no to it is a forget: it cannot ask again.
        let r = a.daemon.to_forget(Some("beta")).unwrap();
        assert!(a.daemon.forget(&r.device_id).unwrap() && requests(&a).is_empty());
        assert_eq!(trust(&b, "alpha", true, true).await.unwrap()["state"], "waiting");
        assert!(requests(&a).is_empty());
    }

    /// While another program holds the port on one of this machine's own addresses, it is not ready to be trusted.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_port_held_by_another_program_is_said() {
        let held = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let a = install("alpha", "beta", held.local_addr().unwrap().port()).await;
        a.daemon.start_machines();
        let e = trust(&a, "beta", true, true).await.unwrap_err();
        assert!(e.message.contains("another program holds port"), "{}", e.message);
        let v = a.daemon.op_machines(&json!({})).await.unwrap();
        assert!(v["tailscale"]["listener"]["ready"] == false && v["tailscale"]["listener"]["error"].as_str().unwrap().contains("127.0.0.1"));
        drop(held);
        a.daemon.need_listener().await.unwrap();
    }

    /// `bridgey pair --join` takes a link for this install's own control service, and never this install's own invite.
    #[tokio::test]
    async fn a_join_checks_the_invite_first() {
        let a = install("alpha", "beta", 1).await;
        let refused = |i: crate::invite::Invite| a.daemon.check_join(i).unwrap_err().code;
        assert_eq!(refused(crate::invite::Invite::new("wss://example.com/v1/ws", "x", now_ms())), "usage");
        assert!(a.daemon.check_join(crate::invite::Invite::new("", "x", now_ms())).is_ok());
        let (own, _rx) = a.daemon.start_invite(None);
        assert_eq!(refused(own), "usage");
    }

    #[test]
    fn floods_stop_at_the_gate() {
        let mut gate = Gate::default();
        let (a, b): (IpAddr, IpAddr) = ("100.64.0.2".parse().unwrap(), "100.64.0.3".parse().unwrap());
        let (pair, ask) = (Lane::Pairing, Lane::Question);
        assert!((0..WAITING_EACH).all(|_| gate.wait(a)) && !gate.wait(a) && gate.wait(b));
        gate.leave(None, a);
        assert!(gate.wait(a) && !gate.wait(a));
        assert!(gate.enter(pair, a) && !gate.enter(pair, a) && gate.enter(pair, b), "one at a time from each address");
        assert!(gate.enter(ask, a), "a call back does not need the pairing's place");
        gate.leave(Some(pair), a);
        assert!(gate.enter(pair, a));
        let now = Instant::now();
        assert!((0..PER_MINUTE).all(|_| gate.count(pair, a, now)));
        assert!(!gate.count(pair, a, now) && gate.count(pair, b, now) && gate.count(ask, a, now));
        assert!(gate.count(pair, a, now + Duration::from_secs(61)));
        assert_eq!(gate.tries.len(), 1, "old addresses are dropped");
    }

    #[test]
    fn a_name_means_a_trusted_machine_only() {
        let peer = |id: &str, name: &str, platform: &str, trusted: bool| Peer {
            device_id: id.into(),
            name: name.into(),
            platform: platform.into(),
            machine: trusted.then(|| Machine { read: true, via: "code".into(), ..Default::default() }),
            ..Default::default()
        };
        let mut t = Trust::default();
        for p in [peer("id-1", "desk", "cli", true), peer("id-2", "desk", "phone", false), peer("id-3", "srv", "cli", false), peer("id-4", "pocket", "phone", false), peer("id-5", "twin", "cli", true), peer("id-6", "twin", "cli", true)] {
            t.peers.insert(p.device_id.clone(), p);
        }
        let code = |q: &str| pick_machine(&t, q).map(|p| p.device_id).map_err(|e| e.code);
        assert_eq!(code("Desk"), Ok("id-1".into()), "a phone with a machine's name changes nothing");
        assert_eq!(code("srv"), Err("not_trusted".into()));
        assert_eq!(code("pocket"), Err("not_a_machine".into()));
        assert_eq!(code("id-2"), Err("not_a_machine".into()));
        assert_eq!(code("twin"), Err("unknown_device".into()));
        assert_eq!(code("id-6"), Ok("id-6".into()));
        let e = pick_machine(&t, "twin").unwrap_err();
        assert!(e.message.contains("id-5") && e.message.contains("id-6"), "it lists the IDs");
        // The Tailscale name a machine was trusted under wins over the name another one gives itself.
        let mut named = t.clone();
        named.peers.get_mut("id-1").unwrap().machine.as_mut().unwrap().tailnet_name = Some("twin.example.ts.net".into());
        assert_eq!(pick_machine(&named, "twin").unwrap().device_id, "id-1");
        assert_eq!(code("nobody"), Err("unknown_device".into()));
    }

    /// A program on a phone of the same account cannot even ask, whatever it answers to the call back.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_program_on_a_phone_cannot_ask_to_be_trusted() {
        let (_a, b) = two().await;
        let mut phone = whois("pocket", 7);
        phone["Node"]["Hostinfo"] = json!({"OS": "android"});
        *b.fake.whois.lock().unwrap() = vec![phone];
        let _ = timeout(Duration::from_secs(3), rogue(&b, Says::Yes, features(true), || ())).await;
        let got: Vec<_> = b.peers().iter().map(|p| p.machine.as_ref().map(|m| (m.read, m.write))).collect();
        assert!(got.is_empty(), "a program on a phone became a machine: (read, write) {got:?}");
        assert!(requests(&b).is_empty());
    }

    /// A machine that may only read calls itself "beta"; the person then trusts the tailnet machine beta, and means it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_that_takes_a_name_gets_none_of_its_rights() {
        let (a, b) = two().await;
        let id = crate::crypto::uuid4();
        let machine = Machine { read: true, write: false, via: "code".into(), ..Default::default() };
        a.daemon.insert_peer(Peer { device_id: id.clone(), name: "beta".into(), platform: "cli".into(), identity_key: "k".into(), pair_secret: Some(crate::crypto::b64(&[1; 32])), machine: Some(machine), ..Default::default() });
        let v = trust(&a, "beta", true, true).await;
        let other = a.peers().into_iter().find(|p| p.device_id == id).unwrap().machine.unwrap();
        assert!(!other.write, "the read-only machine may write now; trust answered {v:?}");
        // The real beta was dialled, and files for beta go to it once both agreed.
        assert_eq!(requests(&b), [("alpha".to_string(), None)]);
        trust(&b, "alpha", true, true).await.unwrap();
        until("beta is a machine", || a.peers().len() == 2).await;
        assert_eq!(a.daemon.machine("beta").unwrap().device_id, b.id());
    }

    /// The caller's own Bridgey runs and holds the port on IPv4; another program there holds it on IPv6 and dials. Bridgey
    /// on the first address gives it away.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_program_on_one_address_is_given_away_by_the_other() {
        let free = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (x, y) = (free(), free());
        let (pa, pb) = (x.local_addr().unwrap().port(), y.local_addr().unwrap().port());
        drop((x, y));
        let both = json!(["127.0.0.1", "::1"]);
        // The other program took [::1]:pa before a's Bridgey started.
        let taken = TcpListener::bind(("::1", pa)).await.unwrap();
        let (a, b) = (install("alpha", "beta", pa).await, install("beta", "alpha", pb).await);
        for i in [&a, &b] {
            i.fake.status.lock().unwrap()["Self"]["TailscaleIPs"] = both.clone();
        }
        let mut node = whois("alpha", 7);
        node["Node"]["Addresses"] = json!(["127.0.0.1/32", "::1/128"]);
        *b.fake.whois.lock().unwrap() = vec![node];
        *b.fake.their_port.lock().unwrap() = Some(pa);
        for i in [&a, &b] {
            i.daemon.start_machines();
        }
        b.daemon.need_listener().await.unwrap();
        until("a listens on one", || a.daemon.listener.bound.load(Ordering::Relaxed) == 1).await;
        assert!(!a.daemon.listener.ready(), "and does not count as ready");
        until("b listens on both", || b.daemon.listener.bound.load(Ordering::Relaxed) == 2).await;
        assert_eq!(a.daemon.listener.bound.load(Ordering::Relaxed), 1, "a runs with one of its two addresses");
        let identity = crypto::SigningKey::from_pkcs8(&crypto::SigningKey::generate_pkcs8()).unwrap();
        let identity_public = crypto::b64(&identity.public_raw());
        let me = Arc::new(Local { device_id: crypto::uuid4(), device_name: std::sync::RwLock::new("rogue".into()), identity: Arc::new(identity), identity_public });
        let (caller, asker) = (me.clone(), b.id());
        let _answering = AbortOnDrop(tokio::spawn(async move {
            let (mut stream, _) = taken.accept().await.unwrap();
            let question = short_line(&mut stream).await.unwrap();
            let [_, session, device, k, nonce] = question.split(' ').collect::<Vec<_>>().try_into().unwrap();
            let answer = format!("yes {}\n", crypto::b64(&caller.identity.sign(&yes_text(session, device, k, &asker, nonce))));
            let _ = stream.write_all(answer.as_bytes()).await;
        }));
        let stream = TcpStream::connect(("::1", pb)).await.unwrap();
        let spec = Spec { local_id: 1, port: 0, token: String::new(), exporter: String::new(), tunnel: "test".into(), quic_client: true, mode: Mode::MachineDial, direct: Some(stream) };
        let (tx, mut rx) = mpsc::unbounded_channel();
        session::spawn(spec, me, Arc::new(|_| None), tx);
        let _ = timeout(Duration::from_secs(4), async {
            while let Some(e) = rx.recv().await {
                match e {
                    Event::Code { confirm, .. } => drop(confirm.send(true)),
                    Event::Authenticated { handle, .. } => drop(handle.send_json("features.update", &features(true))),
                    Event::Closed { .. } => return,
                    _ => {}
                }
            }
        })
        .await;
        assert!(b.peers().is_empty() && requests(&b).is_empty(), "known as alpha while alpha's own Bridgey ran");
    }

    /// A forget that could not be written says so, holds while Bridgey runs, and is written later.
    #[tokio::test]
    async fn a_forget_that_is_not_saved_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let a = install("alpha", "beta", 1).await;
        let id = crate::crypto::uuid4();
        a.daemon.insert_peer(Peer { device_id: id.clone(), name: "x".into(), platform: "cli".into(), identity_key: "k".into(), ..Default::default() });
        a.daemon.set_machine(&id, Rights { read: true, write: true }).unwrap();
        let state = a.daemon.paths.state.clone();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500)).unwrap();
        let said = a.daemon.forget(&id);
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        let on_disk = std::fs::read_to_string(state.join("trust.json")).unwrap().contains(&id);
        assert!(on_disk && said.unwrap_err().message.contains("could not be saved"));
        assert!(a.peers().is_empty(), "out in memory");
        a.daemon.tidy();
        assert!(!std::fs::read_to_string(state.join("trust.json")).unwrap().contains(&id));
    }
}
