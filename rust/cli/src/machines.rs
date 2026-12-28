//! The person's own machines: which ones there are, how they come to be trusted, and the tailnet listener
//! (docs/cli-machines.md, "Trust"). Package T.
//!
//! Trust by Tailscale stands in for a person comparing a code, so every doubt refuses. Each end asks its own Tailscale
//! who the other is before it says anything (`tailnet::decide`), asks again when the code is there, and only then
//! confirms it. The keys are pinned as in any pairing, and the rules about keys, IDs and nodes are `Trust::admit`.

use crate::daemon::{log, short, Daemon, InviteEvent};
use crate::errors::CliError;
use crate::ops::{arg_str, read_line, Out};
use crate::session::printable;
use crate::store::{Peer, Rights, Trust};
use crate::tailnet::{self, Seen, TailnetNode};
use crate::time::now_ms;
use crate::wire::{AbortOnDrop, Message};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedReadHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio::time::{timeout, timeout_at, Instant};

/// Pairings answered at once, over all addresses.
const AT_ONCE: usize = 4;
/// Pairings one address may start in a minute.
const PER_MINUTE: usize = 5;
/// How long a caller has to send its first byte. The dialling end asks its Tailscale first, which takes up to 5 s.
const FIRST_BYTE: Duration = Duration::from_secs(10);
/// A whole pairing. Each step has its own shorter limit; this one is for whatever they miss.
const PAIRING: Duration = Duration::from_secs(50);
/// How often the listener looks at the settings and this machine's addresses.
const TICK: Duration = Duration::from_secs(10);
/// How long `bridgey trust` keeps trying while the other machine is not ready.
const PATIENCE: Duration = Duration::from_secs(120);
/// One probe of `bridgey machines`, and how many run at once.
const PROBE: Duration = Duration::from_millis(900);
const PROBES: usize = 64;

/// The callers the listener has seen: one pairing at a time and a few a minute from each address.
#[derive(Default)]
struct Gate {
    busy: HashSet<IpAddr>,
    tries: HashMap<IpAddr, VecDeque<Instant>>,
}

impl Gate {
    fn enter(&mut self, ip: IpAddr) -> bool {
        self.busy.insert(ip)
    }

    /// Counts a try, unless the address had its share of the last minute.
    fn count(&mut self, ip: IpAddr, now: Instant) -> bool {
        self.tries.retain(|_, t| {
            t.retain(|at| now.duration_since(*at) < Duration::from_secs(60));
            !t.is_empty()
        });
        let tries = self.tries.entry(ip).or_default();
        if tries.len() >= PER_MINUTE {
            return false;
        }
        tries.push_back(now);
        true
    }
}

/// An address's place in the gate, given back however the attempt ends.
struct Place(Arc<Mutex<Gate>>, IpAddr);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.lock().unwrap().busy.remove(&self.1);
    }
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
        ("trust_key_changed" | "identity_changed", true) => not_trusted(format!("{name} knows this machine by another key. Run bridgey forget {me} there, then bridgey trust {me} there.")),
        ("trust_key_changed" | "identity_changed", false) => not_trusted(format!("{name} has another key than the one paired here before. If you set it up again, run bridgey forget {name}, then bridgey trust {name}.")),
        ("trust_forgotten", _) => not_trusted(format!("{name} has forgotten this machine. Run bridgey trust {me} there.")),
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
        let gate: Arc<Mutex<Gate>> = Default::default();
        let slots = Arc::new(Semaphore::new(AT_ONCE));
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
                                    let (d, gate, slots) = (self.clone(), gate.clone(), slots.clone());
                                    bound.insert(addr, AbortOnDrop(tokio::spawn(async move { d.accept_machines(l, gate, slots).await })));
                                }
                                Err(e) => problem = Some(format!("port {}: {e}", addr.port())),
                            }
                        }
                        problem
                    }
                };
                made_for = problem.is_none().then_some(here);
                let now = problem.unwrap_or_else(|| format!("listening on port {} of {} tailnet address(es)", self.config.machines_port(), bound.len()));
                if now != told {
                    log(&format!("trust by Tailscale: {now}"));
                    told = now;
                }
            }
            tokio::time::sleep(wait).await;
        }
    }

    async fn accept_machines(self: Arc<Self>, listener: TcpListener, gate: Arc<Mutex<Gate>>, slots: Arc<Semaphore>) {
        loop {
            let Ok((stream, from)) = listener.accept().await else {
                // Out of file handles, say: the listener itself is fine.
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            };
            let ip = from.ip().to_canonical();
            // Whatever is over the limits is closed at once, before it costs a Tailscale lookup.
            if !tailnet::machine_address(ip) || !gate.lock().unwrap().enter(ip) {
                continue;
            }
            let place = Place(gate.clone(), ip);
            let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
            let (d, gate) = (self.clone(), gate.clone());
            tokio::spawn(async move {
                let _held = (place, slot);
                d.answer_machine(stream, from, ip, &gate).await;
            });
        }
    }

    /// One caller on the listener.
    async fn answer_machine(self: &Arc<Self>, stream: TcpStream, from: SocketAddr, ip: IpAddr, gate: &Mutex<Gate>) {
        let first = timeout(FIRST_BYTE, stream.peek(&mut [0u8; 1])).await;
        if matches!(first, Ok(Ok(0) | Err(_))) {
            // `bridgey machines` on another machine, looking whether Bridgey is here.
            return;
        }
        if !gate.lock().unwrap().count(ip, Instant::now()) || first.is_err() {
            return;
        }
        let Ok(local) = stream.local_addr() else { return };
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
                Ok(Some(InviteEvent::Code { confirm, .. })) => {
                    // This is where a person would compare the code. The same connection must still be the same node.
                    let again = self.vouched(remote, local).await;
                    let same = again.as_ref().is_ok_and(|n| n.id == node.id);
                    let _ = confirm.send(same);
                    if !same {
                        log(&format!("trust by Tailscale: the second check refused: {}", again.err().unwrap_or_else(|| "another machine has that address now".into())));
                        return Err(if self.trusts_tailscale() { "trust_refused_here" } else { "trust_off" }.into());
                    }
                }
                Ok(Some(InviteEvent::Paired { peer })) => {
                    drop(attempt);
                    return self.trust().peers.get(&peer.device_id).cloned().ok_or_else(|| "forgotten".into());
                }
                Ok(Some(InviteEvent::Failed(reason))) => return Err(reason),
                Ok(None) | Err(_) => return Err("timeout".into()),
            }
        }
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

    /// The device `bridgey forget` means: as every command finds one, or a machine by its tailnet name.
    pub fn to_forget(&self, query: Option<&str>) -> Result<Peer, CliError> {
        self.resolve(query).or_else(|e| {
            let trust = self.trust();
            match query.map(|q| trust.matching(q)).as_deref() {
                Some([one]) => Ok((*one).clone()),
                _ => Err(e),
            }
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
        let seen: Vec<Seen> = status.as_ref().map(tailnet::machines_in).unwrap_or_default().into_iter().filter(|s| !s.phone()).collect();
        // Every machine is asked at once: one that is asleep costs its timeout, not everyone's.
        let slots = Arc::new(Semaphore::new(PROBES));
        let port = self.config.machines_port();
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
        for p in trust.peers.values().filter(|p| p.machine.is_some() || p.platform == "cli") {
            // The node ID it was trusted with, else (paired by code) an address it told us, which only joins two lines.
            let node = p.machine.as_ref().and_then(|m| m.tailnet_id.as_deref());
            let told = learned_tailnet(p);
            let row = seen.iter().find(|s| if let Some(n) = node { s.id == n } else { s.ips.iter().any(|ip| told.contains(ip)) }).filter(|s| !shown.contains(s.id.as_str()));
            if let Some(s) = row {
                shown.insert(&s.id);
            }
            machines.push(self.machine_json(p, row, json!(true)));
        }
        machines.sort_by_key(|m| (m["trusted"] != true, m["name"].as_str().unwrap_or("").to_lowercase()));
        for s in seen.iter().filter(|s| !shown.contains(s.id.as_str())) {
            machines.push(json!({
                "name": s.label(), "tailnetName": s.dns, "os": s.os, "platform": "tailnet", "trusted": false, "read": false, "write": false,
                "online": s.online, "bridgey": answers.get(&s.id),
            }));
        }
        let mut tailscale = json!({"running": status.is_ok(), "trust": self.trusts_tailscale()});
        match &status {
            Ok(s) => {
                let account = s["Self"]["UserID"].as_u64().and_then(|u| s["User"][u.to_string()]["LoginName"].as_str());
                if let Some(a) = account {
                    tailscale["account"] = json!(printable(a, 128));
                }
            }
            Err(e) => tailscale["error"] = json!(e),
        }
        Ok(json!({"machines": machines, "tailscale": tailscale}))
    }

    pub async fn op_trust(self: &Arc<Self>, args: &Value, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<Value, CliError> {
        self.need_setup()?;
        let query = arg_str(args, "machine").ok_or_else(|| CliError::new("usage", "bridgey trust MACHINE (see bridgey machines)"))?;
        let rights = Rights { read: args["read"] == true, write: args["write"] == true };
        if !rights.read && !rights.write {
            return Err(CliError::new("usage", "A trusted machine may read, write or both."));
        }
        let gone = async { while read_line(reader).await.is_some() {} };
        let (peer, via) = tokio::select! {
            r = self.trust_machine(query, rights, out) => r?,
            _ = gone => return Err(CliError::new("interrupted", "cancelled")),
        };
        Ok(json!({"machine": self.machine_json(&peer, None, json!(true)), "via": via}))
    }

    async fn trust_machine(self: &Arc<Self>, query: &str, rights: Rights, out: &mut Out) -> Result<(Peer, String), CliError> {
        let trust = self.trust();
        let paired: Vec<Peer> = trust.matching(query).into_iter().cloned().collect();
        let installs: Vec<&Peer> = paired.iter().filter(|p| p.machine.is_some() || p.platform == "cli").collect();
        if installs.len() > 1 {
            return Err(ambiguous(query));
        }
        let by_id = trust.peers.contains_key(query);
        let ready = |p: &Peer| p.pair_secret.is_some() || self.handle_for(&p.device_id).is_some();
        // A machine already: only what it may do changes. One named by its ID is meant for sure.
        if let Some(p) = installs.first().filter(|p| (p.machine.is_some() && ready(p)) || by_id) {
            return self.trust_paired(p, rights, out).await;
        }
        // A tailnet machine comes before a paired one of the same name. A device picks its own Bridgey name, so a name
        // alone must not lead from the machine the person sees in Tailscale to another device.
        if self.trusts_tailscale() {
            match self.tailscale.status_full().await {
                Ok(status) => {
                    let seen = tailnet::machines_in(&status);
                    if let Some(s) = tailnet::find_seen(&seen, query) {
                        if !s.phone() {
                            let by_code = installs.first().filter(|p| p.machine.is_none()).map(|p| p.device_id.as_str());
                            return self.trust_tailnet(s, rights, out).await.map_err(|e| with_id(e, s.label(), by_code));
                        }
                        if paired.is_empty() {
                            return Err(CliError::new("not_a_machine", format!("{} is a phone. Only computers with the bridgey command can be trusted.", s.label())));
                        }
                    }
                }
                Err(e) if paired.is_empty() => return Err(CliError::new("unreachable", format!("No paired device is called {query}, and Tailscale could not be asked: {e}."))),
                Err(_) => {}
            }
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
            _ => Err(ambiguous(query)),
        }
    }

    /// A device a person paired by code, or a machine whose rights change. Nobody else has to agree.
    async fn trust_paired(&self, peer: &Peer, rights: Rights, out: &mut Out) -> Result<(Peer, String), CliError> {
        let peer = self.set_machine(&peer.device_id, rights)?;
        if self.features(&peer.device_id).get("machine_files_draft1").is_some_and(|v| *v == false) {
            out.event(json!({"event": "waiting", "message": format!("Trusted here. Now run bridgey setup on {}, then bridgey trust there.", peer.name)})).await;
        }
        let via = peer.machine.as_ref().map(|m| m.via.clone()).unwrap_or_default();
        Ok((peer, via))
    }

    /// Dials a tailnet machine until it is ready to trust this one, for up to two minutes.
    async fn trust_tailnet(self: &Arc<Self>, seen: &Seen, rights: Rights, out: &mut Out) -> Result<(Peer, String), CliError> {
        let name = seen.label().to_string();
        if !seen.online {
            return Err(CliError::new("unreachable", format!("{name} is offline in Tailscale.")));
        }
        let me = self.local.name();
        let addr = SocketAddr::new(first_ip(seen), self.config.machines_port());
        out.event(json!({"event": "dialling"})).await;
        let deadline = Instant::now() + PATIENCE;
        let mut told = false;
        let peer = loop {
            match timeout(Duration::from_secs(5), TcpStream::connect(addr)).await {
                Ok(Ok(stream)) => {
                    let (Ok(remote), Ok(local)) = (stream.peer_addr(), stream.local_addr()) else { continue };
                    // Before a byte goes out: a stranger at that address does not even learn this machine's name.
                    let node = self.vouched(remote, local).await.map_err(|why| CliError::new("not_trusted", format!("{name} was not trusted: {why}.")))?;
                    if node.id != seen.id {
                        return Err(CliError::new("not_trusted", format!("{name} was not trusted: another machine has its address now.")));
                    }
                    break self.pair_machine(stream, remote, local, node, Some(rights)).await.map_err(|r| match r.as_str() {
                        "trust_refused_here" => CliError::new("not_trusted", format!("{name} was not trusted: the second Tailscale check did not pass. The log here says why.")),
                        r => explain(r, &name, &me),
                    })?;
                }
                _ if Instant::now() >= deadline => {
                    return Err(CliError::new("timeout", format!("{name} was not ready within 2 minutes. Run bridgey setup there and say yes to trust by Tailscale, then try again.")));
                }
                _ => {
                    if !told {
                        told = true;
                        out.event(json!({"event": "waiting", "message": format!("Run bridgey setup on {name} and say yes to trust by Tailscale. Waiting up to 2 minutes.")})).await;
                    }
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            }
        };
        // The pair secret and the addresses follow within moments. With them the two reconnect over any route.
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let changed = self.changed.notified();
            match self.trust().peers.get(&peer.device_id) {
                Some(p) if p.pair_secret.is_some() && p.learned.port != 0 => return Ok((p.clone(), "tailscale".into())),
                Some(_) if self.handle_for(&peer.device_id).is_some() && timeout_at(until, changed).await.is_ok() => {}
                _ => return Err(CliError::new("failed", format!("{name} is trusted, but the connection ended before the two could agree on how to meet again. Run bridgey trust {name} once more."))),
            }
        }
    }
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

fn ambiguous(query: &str) -> CliError {
    CliError::new("unknown_device", format!("{query} means more than one device. Use an ID from bridgey machines."))
}

/// A machine among the paired devices. Trusted ones come first, so a phone that takes a machine's name changes nothing.
fn pick_machine(trust: &Trust, query: &str) -> Result<Peer, CliError> {
    let matches = trust.matching(query);
    let trusted: Vec<&&Peer> = matches.iter().filter(|p| p.machine.is_some()).collect();
    match (trusted.as_slice(), matches.first()) {
        ([one], _) => Ok((**one).clone()),
        ([_, _, ..], _) => Err(ambiguous(query)),
        ([], Some(p)) if matches.iter().any(|p| p.platform == "cli") => Err(CliError::new("not_trusted", format!("{} is paired but not trusted with files. Run bridgey trust {} here.", p.name, p.name))),
        ([], Some(p)) => Err(CliError::new("not_a_machine", format!("{} is a phone or the Bridgey app, not a machine with the bridgey command.", p.name))),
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
        json!({"Node": {"StableID": them, "Name": format!("{them}.example.ts.net."), "User": user, "Addresses": ["127.0.0.1/32"]}, "UserProfile": {"ID": user}, "CapMap": null})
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
        let status = json!({"BackendState": "Running", "Self": {"ID": me, "UserID": 7, "TailscaleIPs": ["127.0.0.1"]}, "Peer": {"k": peer}, "User": {"7": {"LoginName": "someone@example.com"}}});
        let fake = Arc::new(Fake { status: Mutex::new(status), whois: Mutex::new(vec![whois(them, 7)]), ..Default::default() });
        let (daemon, _lock) = Daemon::start(paths, true, Tailscale { fake: Some(fake.clone()) }).await.unwrap();
        Install { daemon, fake, dir, _lock }
    }

    /// Two installs that never met; the second one listens.
    async fn two() -> (Install, Install) {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (a, b) = (install("alpha", "beta", port).await, install("beta", "alpha", port).await);
        b.daemon.start_machines();
        for _ in 0..100 {
            if tailnet::probe(SocketAddr::from(([127, 0, 0, 1], port)), PROBE).await {
                return (a, b);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the listener did not start");
    }

    /// `bridgey trust NAME` as the socket would run it.
    async fn trust(on: &Install, name: &str, read: bool, write: bool) -> Result<Value, CliError> {
        let (client, server) = tokio::net::UnixStream::pair().unwrap();
        let (mut reader, writer) = crate::ipc::Conn::new(server).split();
        let result = on.daemon.op_trust(&json!({"machine": name, "read": read, "write": write}), &mut reader, &mut Out::new(writer)).await;
        drop(client);
        result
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
        let v = trust(&a, "beta", true, false).await.unwrap();
        assert_eq!((v["via"].as_str(), v["machine"]["id"].as_str()), (Some("tailscale"), Some(b.id().as_str())));
        assert_eq!(v["machine"]["route"], "tailscale");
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
        // b forgets a, record and all. a cannot let itself back in; b's own word does.
        assert!(b.daemon.forget(&a.id()));
        assert!(b.peers().is_empty());
        a.daemon.forget(&b.id());
        let refused = trust(&a, "beta", true, true).await.unwrap_err();
        assert_eq!((refused.code.as_str(), refused.extra["reason"].as_str()), ("not_trusted", Some("trust_forgotten")));
        assert!(b.peers().is_empty());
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
        assert!(a.peers().is_empty() && b.peers().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn turning_the_setting_off_stops_a_pairing_that_runs() {
        let (a, b) = two().await;
        let stream = TcpStream::connect(("127.0.0.1", b.daemon.config.machines_port())).await.unwrap();
        let (remote, local) = (stream.peer_addr().unwrap(), stream.local_addr().unwrap());
        let node = a.daemon.vouched(remote, local).await.unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        a.daemon.start_machine_pairing(stream, node, Some(Rights { read: true, write: true }), tx);
        let Some(InviteEvent::Code { confirm, .. }) = rx.recv().await else { panic!("no code") };
        // Both checks have passed at b by now, or are about to: the last look at the setting is when it saves.
        b.set("machines.tailscale", "off");
        let _ = confirm.send(true);
        assert!(matches!(rx.recv().await, Some(InviteEvent::Failed(_))));
        assert!(a.peers().is_empty() && b.peers().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_changed_key_and_an_install_that_is_not_set_up_are_refused() {
        let (a, b) = two().await;
        // b has a under another key (a was set up again).
        let old = json!({"deviceId": a.id(), "name": "alpha", "platform": "cli", "identityKey": "old", "pairedAt": 1});
        b.daemon.insert_peer(serde_json::from_value(old).unwrap());
        assert_eq!(trust(&a, "beta", true, true).await.unwrap_err().extra["reason"], "trust_key_changed");
        assert_eq!((b.peers()[0].identity_key.as_str(), &b.peers()[0].machine), ("old", &None));
        b.daemon.forget(&a.id());
        // A peer with the right account whose feature map shows no files between machines (an app, or no setup there).
        let stream = TcpStream::connect(("127.0.0.1", b.daemon.config.machines_port())).await.unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let spec = Spec { local_id: 1, port: 0, token: String::new(), exporter: String::new(), tunnel: "test".into(), quic_client: true, mode: Mode::MachineDial, direct: Some(stream) };
        let identity = crate::crypto::SigningKey::from_pkcs8(&crate::crypto::SigningKey::generate_pkcs8()).unwrap();
        let identity_public = crate::crypto::b64(&identity.public_raw());
        let app = Local { device_id: crate::crypto::uuid4(), device_name: std::sync::RwLock::new("app".into()), identity: Arc::new(identity), identity_public };
        session::spawn(spec, Arc::new(app), Arc::new(|_| None), tx);
        let reason = loop {
            match rx.recv().await.expect("the session ends with a reason") {
                Event::Code { confirm, .. } => drop(confirm.send(true)),
                Event::Authenticated { handle, .. } => drop(handle.send_json("features.update", &crate::daemon::own_features(false, Default::default(), false))),
                Event::Closed { reason, .. } => break reason,
                _ => {}
            }
        };
        assert_eq!(reason, "cancelled_remote:trust_not_a_machine");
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
        drop(b);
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
        assert!(gate.enter(a) && !gate.enter(a) && gate.enter(b), "one at a time from each address");
        let now = Instant::now();
        assert!((0..PER_MINUTE).all(|_| gate.count(a, now)));
        assert!(!gate.count(a, now) && gate.count(b, now));
        assert!(gate.count(a, now + Duration::from_secs(61)));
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
        assert_eq!(code("nobody"), Err("unknown_device".into()));
    }
}
