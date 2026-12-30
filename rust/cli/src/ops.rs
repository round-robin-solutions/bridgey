//! What each command does inside the daemon. A client sends `{"cmd": ..., "args": {...}}`; each op streams
//! events and returns its result, which `serve` writes and records in the audit log.

use crate::daemon::{not_granted, refusal, relay_name, Ask, Daemon, InviteEvent, Reply, TransferInfo, GRANTS};
use crate::errors::CliError;
use crate::ipc::Conn;
use crate::payloads;
use crate::store::Peer;
use crate::time::now_ms;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;

pub struct Out {
    writer: OwnedWriteHalf,
}

impl Out {
    #[cfg(test)]
    pub fn new(writer: OwnedWriteHalf) -> Out {
        Out { writer }
    }

    pub async fn event(&mut self, v: Value) {
        let mut line = v.to_string();
        line.push('\n');
        let _ = self.writer.write_all(line.as_bytes()).await;
    }
}

pub async fn read_line(reader: &mut BufReader<OwnedReadHalf>) -> Option<Value> {
    read_line_max(reader, 4096).await
}

async fn read_line_max(reader: &mut BufReader<OwnedReadHalf>, max: u64) -> Option<Value> {
    let mut line = String::new();
    let mut limited = reader.take(max);
    match limited.read_line(&mut line).await {
        Ok(0) | Err(_) => None,
        Ok(_) => serde_json::from_str(line.trim_end()).ok(),
    }
}

/// Who ran the command: user and process from the socket (the kernel's word), the parent's name and
/// BRIDGEY_CALLER as the client said, bounded.
fn caller(claimed: &Value, (uid, pid): (u32, Option<i32>)) -> Value {
    let text = |k: &str, n: usize| claimed[k].as_str().map(|s| crate::session::printable(s, n));
    json!({"uid": uid, "pid": pid, "user": text("user", 32), "parent": text("parent", 32), "label": text("label", 64)})
}

pub fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().filter(|s| !s.is_empty())
}

fn arg_ms(args: &Value, key: &str, default: u64) -> u64 {
    args[key].as_u64().unwrap_or(default)
}

fn usage(message: String) -> CliError {
    CliError::new("usage", message)
}

fn device_json(p: &Peer) -> Value {
    json!({"id": p.device_id, "name": p.name})
}

/// A reply, or timeout. Refusals (agent.request_result) become errors.
async fn next_reply(rx: &mut mpsc::UnboundedReceiver<Reply>, timeout: Duration, peer: &Peer, me: &str) -> Result<Reply, CliError> {
    match tokio::time::timeout(timeout, rx.recv()).await {
        Ok(Some(r)) if r.kind == "agent.request_result" => match refusal(r.payload.as_ref().unwrap_or(&Value::Null), &peer.name, me) {
            None => Ok(r),
            Some(e) => Err(e),
        },
        Ok(Some(r)) => Ok(r),
        Ok(None) => Err(CliError::new("unreachable", "the session ended")),
        Err(_) => Err(CliError::new("timeout", format!("{} did not answer in time", peer.name))),
    }
}

impl Daemon {
    pub async fn serve(self: Arc<Self>, conn: Conn, peer: (u32, Option<i32>)) {
        self.clients.fetch_add(1, Ordering::Relaxed);
        self.used();
        let (mut reader, writer) = conn.split();
        let mut out = Out { writer };
        // The request (a clipboard text escaped as JSON fits), within 10 seconds of connecting.
        let first = tokio::time::timeout(Duration::from_secs(10), read_line_max(&mut reader, 512 * 1024)).await.ok().flatten();
        if let Some(req) = first {
            let cmd = req["cmd"].as_str().unwrap_or("").to_string();
            let mut args = req["args"].clone();
            // Batches between machines write their own line, one for each, with who ran them (machine/mod.rs).
            let machine = matches!(cmd.as_str(), "machine-send" | "machine-get" | "machine-ls");
            if machine && args.is_object() {
                args["caller"] = caller(&req["caller"], peer);
            }
            let result = self.clone().dispatch(&cmd, &args, &req, &mut reader, &mut out).await;
            let (outcome, device) = match &result {
                Ok(v) => ("ok".to_string(), v["device"]["name"].as_str().map(str::to_string)),
                Err(e) => (e.code.clone(), self.resolve(arg_str(&args, "device")).ok().map(|p| p.name)),
            };
            // A machine command names its machine; it is never the default device.
            let device = arg_str(&args, "machine").map(|m| crate::session::printable(m, 64)).or(device);
            if !machine && !matches!(cmd.as_str(), "status" | "devices" | "machines" | "transfers" | "ping-daemon") {
                crate::audit::record(
                    &self.paths,
                    json!({"at": now_ms(), "command": cmd, "device": device.or_else(|| args["device"].as_str().map(str::to_string)), "outcome": outcome, "argsHash": crate::audit::args_hash(&self.paths, &args), "caller": caller(&req["caller"], peer)}),
                );
            }
            match result {
                Ok(v) => out.event(json!({"result": v})).await,
                Err(e) => out.event(json!({"error": e.to_json()})).await,
            }
        }
        self.used();
        self.clients.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn connect_timeout(&self, args: &Value) -> Duration {
        args["connectTimeoutMs"].as_u64().map(Duration::from_millis).unwrap_or_else(|| self.config.duration("timeouts.connect", Duration::from_secs(10)))
    }

    async fn dispatch(self: Arc<Self>, cmd: &str, args: &Value, _req: &Value, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<Value, CliError> {
        match cmd {
            "shutdown" => {
                let d = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    d.stop.notify_one();
                });
                Ok(json!({"stopping": true}))
            }
            "ping-daemon" => Ok(json!({"version": crate::daemon::VERSION, "pid": std::process::id(), "service": self.service})),
            "status" => Ok(self.status_json()),
            "devices" => Ok(self.op_devices()),
            "device-status" => self.op_device_status(args).await,
            "grants" => self.op_grants(args).await,
            "grants-request" => self.op_grants_request(args).await,
            "pair" => self.op_pair(args, reader, out).await,
            "forget" => {
                let peer = self.to_forget(arg_str(args, "device"))?;
                self.forget(&peer.device_id)?;
                Ok(json!({"device": device_json(&peer), "forgotten": true}))
            }
            "notify" => self.op_notify(args).await,
            "ask" => self.op_ask(args, out).await,
            "wait" => self.op_wait(args, out).await,
            "ring" => self.op_ring(args).await,
            "battery" => self.op_battery(args).await,
            "ping" => self.op_ping(args).await,
            "clip-set" => self.op_clip_set(args).await,
            "clip-get" => self.op_clip_get(args).await,
            "send" => self.op_send(args, out).await,
            "machines" => self.op_machines(args).await,
            "trust" => self.op_trust(args, reader, out).await,
            "machine-send" => self.op_machine_send(args, reader, out).await,
            "machine-get" => self.op_machine_get(args, reader, out).await,
            "machine-ls" => self.op_machine_ls(args, reader, out).await,
            "transfers" => Ok(json!({"transfers": self.transfers()})),
            "codes" => self.op_codes(args, out).await,
            "notifications" => self.op_notifications(args).await,
            _ => Err(CliError::new("usage", format!("unknown command {cmd}"))),
        }
    }

    fn op_devices(&self) -> Value {
        let trust = self.trust();
        let status = self.status_json();
        let devices: Vec<Value> = trust
            .peers
            .values()
            .map(|p| {
                let s = status["sessions"].as_array().and_then(|a| a.iter().find(|s| s["device"] == p.device_id.as_str())).cloned();
                let map = self.features(&p.device_id);
                let granted: Vec<&str> = GRANTS.iter().filter(|g| map.get(g.1) == Some(&Value::Bool(true))).map(|g| g.0).collect();
                let granted_cached: Vec<String> = p.grants.as_ref().and_then(|g| g.as_array()).map(|a| a.iter().filter(|g| g["state"] == "on").filter_map(|g| g["key"].as_str().map(str::to_string)).collect()).unwrap_or_default();
                json!({
                    "id": p.device_id, "name": p.name, "platform": p.platform, "pairedAt": p.paired_at, "lastSeenAt": p.last_seen_at,
                    "online": s.is_some(), "route": s.as_ref().map(|s| s["route"].clone()), "relay": s.as_ref().map(|s| s["relay"].clone()), "rttMs": s.as_ref().map(|s| s["rttMs"].clone()),
                    "granted": if s.is_some() { json!(granted) } else { json!(granted_cached) },
                    "connectAnywhere": p.pair_secret.is_some(),
                })
            })
            .collect();
        json!({"devices": devices})
    }

    async fn op_device_status(&self, args: &Value) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let started = std::time::Instant::now();
        self.ensure(&peer, self.connect_timeout(args)).await?;
        let connect_ms = started.elapsed().as_millis() as u64;
        let status = self.status_json();
        let s = status["sessions"].as_array().and_then(|a| a.iter().find(|s| s["device"] == peer.device_id.as_str())).cloned().unwrap_or(Value::Null);
        // The friendly route word (same as bridgey machines): the raw session route does not tell a tailnet apart.
        let route = (!s.is_null()).then(|| self.route_to(&peer.device_id)).flatten();
        let battery = self.battery(&peer.device_id).map(|(l, c, at)| json!({"level": l, "charging": c, "at": at}));
        let map = self.features(&peer.device_id);
        Ok(json!({
            "device": device_json(&peer), "route": route.map(Value::from).unwrap_or(s["route"].clone()), "relay": s["relay"], "relayName": s["relay"].as_str().map(relay_name), "rttMs": s["rttMs"],
            "connectMs": connect_ms, "since": s["since"], "battery": battery, "control": status["control"],
            "granted": GRANTS.iter().filter(|g| map.get(g.1) == Some(&Value::Bool(true))).map(|g| g.0).collect::<Vec<_>>(),
        }))
    }

    async fn op_grants(&self, args: &Value) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let live = match self.ensure(&peer, self.connect_timeout(args)).await {
            Ok(_) => {
                // The phone sends agent.grants right after features.update; give it a moment on a fresh session.
                for _ in 0..20 {
                    if self.trust().peers.get(&peer.device_id).is_some_and(|p| p.grants_at >= p.last_seen_at.saturating_sub(1000)) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                true
            }
            Err(e) if e.code == "unreachable" => false,
            Err(e) => return Err(e),
        };
        let rec = self.trust().peers.get(&peer.device_id).cloned().unwrap_or(peer.clone());
        let map = self.features(&peer.device_id);
        let listed = rec.grants.clone().unwrap_or(Value::Array(vec![]));
        let grants: Vec<Value> = GRANTS
            .iter()
            .map(|(name, wire, title, detail)| {
                let from_phone = listed.as_array().and_then(|a| a.iter().find(|g| g["key"] == *name)).cloned().unwrap_or(Value::Null);
                let state = match from_phone["state"].as_str() {
                    Some(s) => s.to_string(),
                    None if live && map.get(*wire) == Some(&Value::Bool(true)) => "on".into(),
                    None => "off".into(),
                };
                let detail = detail.replace("<this device>", &self.local.name());
                json!({"key": name, "title": title, "detail": from_phone["scope"].as_str().map(|s| format!("To {s}")).unwrap_or(detail), "state": state,
                       "window": from_phone["window"], "grantedAt": from_phone["grantedAt"], "expiresAt": from_phone["expiresAt"], "scope": from_phone["scope"]})
            })
            .collect();
        Ok(json!({"device": device_json(&peer), "live": live, "asOf": if rec.grants_at > 0 { json!(rec.grants_at) } else { Value::Null }, "grants": grants}))
    }

    async fn op_grants_request(&self, args: &Value) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let keys: Vec<String> = args["keys"].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let payload = payloads::grant_request(&crate::crypto::uuid4(), &keys, arg_str(args, "note")).map_err(usage)?;
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        if self.features(&peer.device_id).get("agent_draft1") != Some(&Value::Bool(true)) {
            return Err(crate::daemon::no_agent_devices(&peer));
        }
        let mid = crate::crypto::uuid4();
        let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("msg:{mid}")]);
        let before = self.trust().peers.get(&peer.device_id).map(|p| p.grants_at).unwrap_or(0);
        h.send_json_id("agent.grant_request", &payload, &mid, None);
        next_reply(&mut rx, Duration::from_secs(10), &peer, &self.local.name()).await?;
        // The phone follows with agent.grants showing them waiting; a grants right after this sees it.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while self.trust().peers.get(&peer.device_id).map(|p| p.grants_at).unwrap_or(0) <= before {
            if tokio::time::timeout_at(deadline, self.changed.notified()).await.is_err() {
                break;
            }
        }
        Ok(json!({"device": device_json(&peer), "requested": keys, "status": "waiting"}))
    }

    async fn op_pair(self: Arc<Self>, args: &Value, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<Value, CliError> {
        if let Some(name) = arg_str(args, "name") {
            self.rename(name);
        }
        if arg_str(args, "to").is_some() || args.get("allowMs").and_then(Value::as_u64).is_some() {
            return self.op_pair_direct(args, reader, out).await;
        }
        let join = match arg_str(args, "join") {
            Some(link) => Some(self.check_join(crate::invite::Invite::read(link, &self.config.control_url(), now_ms()).map_err(|e| CliError::new("usage", format!("that invite cannot be used: {e}")))?)?),
            None => None,
        };
        let joining = join.is_some();
        let (invite, mut rx) = if args["any"] == true {
            let made = crate::invite::Invite::for_any(&self.config.control_url(), &self.local.name(), now_ms()).ok_or_else(|| CliError::new("failed", "this install's name or control URL is too long for an invite"))?;
            self.begin_invite(made, false)
        } else {
            self.start_invite(join)
        };
        let label = invite.label();
        // An invite ends when it says so, at the end that made it and at the end that joins it.
        let left = invite.expires_s.saturating_mul(1000).saturating_sub(now_ms()).min(crate::invite::LIFETIME_S * 1000);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(left);
        if joining {
            out.event(json!({"event": "joining", "name": crate::session::printable(&invite.name, 64), "expiresAt": invite.expires_s.saturating_mul(1000)})).await;
        } else {
            out.event(json!({"event": "invite", "link": invite.link(), "expiresAt": invite.expires_s.saturating_mul(1000), "name": invite.name, "qr": if args["linkOnly"] == true { Value::Null } else { json!(crate::invite::qr(&invite.link())) }})).await;
        }
        let mut shown = false;
        let result = loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break Err(CliError::new("timeout", "The invite expired (10 minutes). Run bridgey pair again.")),
                line = read_line(reader) => {
                    if line.is_none() {
                        break Err(CliError::new("interrupted", "pairing cancelled"));
                    }
                }
                ev = rx.recv() => match ev {
                    Some(InviteEvent::Code { code, peer_name, confirm, .. }) => {
                        shown = true;
                        out.event(json!({"event": "code", "code": code, "peer": peer_name})).await;
                        // The answer comes from the person at the terminal; there is no flag that skips it.
                        let answer = tokio::time::timeout(Duration::from_secs(120), read_line(reader)).await;
                        match answer {
                            // The client repeats the code it showed: a line written blind, before the code, never confirms.
                            Ok(Some(v)) if v["confirm"] == true && v["code"].as_str() == Some(code.as_str()) => { let _ = confirm.send(true); out.event(json!({"event": "confirmed"})).await; }
                            Ok(Some(_)) => { let _ = confirm.send(false); break Err(CliError::new("declined", "The codes did not match; nothing was paired.")); }
                            Ok(None) => { let _ = confirm.send(false); break Err(CliError::new("interrupted", "pairing cancelled")); }
                            Err(_) => { let _ = confirm.send(false); break Err(CliError::new("timeout", "No answer to the code within 2 minutes.")); }
                        }
                    }
                    Some(InviteEvent::Paired { peer }) => break Ok(peer),
                    Some(InviteEvent::Failed(reason)) if shown => break Err(CliError::new("declined", format!("Pairing did not finish ({reason}); the invite is used up. Run bridgey pair again."))),
                    Some(InviteEvent::Failed(reason)) => {
                        // The phone hung up or the code was refused there; a new tunnel may still come within the invite's time.
                        out.event(json!({"event": "attempt_failed", "reason": reason})).await;
                        if reason.starts_with("cancelled_remote") || reason == "code_rejected" || reason == "authentication_failed" {
                            break Err(CliError::new("declined", format!("Pairing did not finish ({reason}).")));
                        }
                    }
                    None => break Err(CliError::new("failed", "pairing ended")),
                }
            }
        };
        self.end_invite(&label);
        let peer = result?;
        // The pair secret (connect.setup) lets the two reconnect anywhere; it follows within moments.
        out.event(json!({"event": "paired", "device": {"id": peer.device_id, "name": peer.name}})).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while self.trust().peers.get(&peer.device_id).is_some_and(|p| p.pair_secret.is_none()) {
            if tokio::time::timeout_at(deadline, self.changed.notified()).await.is_err() {
                break;
            }
        }
        let secret = self.trust().peers.get(&peer.device_id).is_some_and(|p| p.pair_secret.is_some());
        Ok(json!({"device": {"id": peer.device_id, "name": peer.name}, "connectAnywhere": secret, "thisDevice": {"id": self.local.device_id, "name": self.local.name()}}))
    }

    /// What a joining install checks before it uses someone's link.
    pub(crate) fn check_join(&self, invite: crate::invite::Invite) -> Result<crate::invite::Invite, CliError> {
        let refuse = |why: &str| Err(CliError::new("usage", format!("that invite cannot be used: {why}")));
        // The two meet at the control service this install is set to; a link never moves it to another one.
        if invite.control_url != self.config.control_url() {
            return refuse("it is for another control service");
        }
        if self.has_invite(&invite.label()) {
            return refuse("it was made on this machine, or is being joined here already");
        }
        Ok(invite)
    }

    /// Pairing over the tailnet (docs/mesh-and-codes.md, phase 2): `to` dials another device's address and pairs as the
    /// initiator (redialling every 3 s for up to 2 minutes while that device has not allowed pairing); `allowMs` listens
    /// on port 42458 for that long and answers one committed first pairing from a tailnet address. Either way the code is
    /// confirmed at this terminal and on the other device, and nothing is granted to anyone.
    async fn op_pair_direct(self: Arc<Self>, args: &Value, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<Value, CliError> {
        let (tx, mut rx) = mpsc::unbounded_channel::<InviteEvent>();
        let mut current: Option<u64> = None;
        let mut over = None;
        let result: Result<crate::session::AuthPeer, CliError> = if let Some(to) = arg_str(args, "to") {
            let addr = crate::tailnet::resolve(to).await.map_err(|e| CliError::new("unreachable", e))?;
            over = Some(addr.ip());
            out.event(json!({"event": "dialling", "address": addr.to_string(), "tailnet": crate::tailnet::is_tailnet(addr.ip())})).await;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
            let mut told_wait = false;
            loop {
                if tokio::time::Instant::now() >= deadline {
                    break Err(CliError::new("timeout", format!("{to} did not allow pairing within 2 minutes. Tap Allow pairing there, then run this again.")));
                }
                let stream = match tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(addr)).await {
                    Ok(Ok(s)) => s,
                    _ => break Err(CliError::new("unreachable", format!("Nothing answers on {addr} (Bridgey not running there, or not on your tailnet)."))),
                };
                current = Some(self.start_direct(stream, crate::session::Mode::Dial, tx.clone()));
                match self.direct_events(&mut rx, reader, out).await {
                    Err(e) if e.message.contains("not_armed") => {
                        if !told_wait {
                            out.event(json!({"event": "waiting", "message": format!("Tap Allow pairing on {to}.")})).await;
                            told_wait = true;
                        }
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                    other => break other,
                }
            }
        } else {
            let allow = Duration::from_millis(args["allowMs"].as_u64().unwrap_or(120_000).clamp(10_000, 600_000));
            let port = self.config.get("tcp_port").and_then(|v| v.as_integer()).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(crate::tailnet::PORT);
            // Only this device's own tailnet addresses (never a public interface); loopback too in debug builds (tests).
            let own = tokio::task::spawn_blocking(crate::tailnet::status_json).await.ok().and_then(Result::ok);
            let mut addrs: Vec<std::net::SocketAddr> = own.map(|j| crate::tailnet::self_ips(&j)).unwrap_or_default()
                .into_iter().map(|ip| std::net::SocketAddr::new(ip, port)).collect();
            if cfg!(debug_assertions) {
                addrs.push(std::net::SocketAddr::from(([127, 0, 0, 1], port)));
            }
            if addrs.is_empty() {
                return Err(CliError::new("unreachable", "This device is not on a tailnet (Tailscale is not running here)."));
            }
            // A small queue: connections are checked (source, three a minute from each) as they are accepted, and any
            // beyond two waiting are closed at once, so no node can pile up sockets or hold the slot with a backlog.
            let (conn_tx, mut conn_rx) = mpsc::channel::<(tokio::net::TcpStream, std::net::SocketAddr)>(2);
            let per_source: Arc<std::sync::Mutex<HashMap<std::net::IpAddr, std::collections::VecDeque<tokio::time::Instant>>>> = Default::default();
            let mut acceptors = Vec::new();
            for addr in &addrs {
                let Ok(listener) = tokio::net::TcpListener::bind(addr).await else { continue };
                let tx = conn_tx.clone();
                let per_source = per_source.clone();
                acceptors.push(tokio::spawn(async move {
                    while let Ok((stream, from)) = listener.accept().await {
                        let now = tokio::time::Instant::now();
                        let admitted = crate::tailnet::accepted_source(from.ip()) && {
                            let mut map = per_source.lock().unwrap();
                            let tries = map.entry(from.ip()).or_default();
                            tries.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
                            let ok = tries.len() < 3;
                            if ok {
                                tries.push_back(now);
                            }
                            ok
                        };
                        if admitted && tx.try_send((stream, from)).is_err() && tx.is_closed() {
                            break;
                        }
                    }
                }));
            }
            drop(conn_tx);
            if acceptors.is_empty() {
                return Err(CliError::new("failed", format!("port {port} is in use on this device's tailnet address")));
            }
            out.event(json!({"event": "listening", "port": port, "addresses": addrs.iter().map(|a| a.ip().to_string()).collect::<Vec<_>>(), "untilMs": now_ms() + allow.as_millis() as u64})).await;
            let deadline = tokio::time::Instant::now() + allow;
            let outcome = loop {
                let accepted = tokio::select! {
                    biased;
                    _ = tokio::time::sleep_until(deadline) => break Err(CliError::new("timeout", "Nobody paired in time. Run bridgey pair --allow again.")),
                    line = read_line(reader) => { if line.is_none() { break Err(CliError::new("interrupted", "pairing cancelled")) } continue }
                    a = conn_rx.recv() => a,
                };
                let Some((stream, from)) = accepted else { break Err(CliError::new("failed", "the listener stopped")) };
                over = Some(from.ip());
                out.event(json!({"event": "incoming", "address": from.ip().to_string()})).await;
                current = Some(self.start_direct(stream, crate::session::Mode::Listen, tx.clone()));
                // The attempt ends with the window, whatever stage it is in.
                match tokio::time::timeout_at(deadline, self.direct_events(&mut rx, reader, out)).await {
                    Err(_) => {
                        // The attempt is dropped: a pairing that completes after the window is never saved.
                        if let Some(id) = current.take() {
                            self.end_direct(id);
                        }
                        break Err(CliError::new("timeout", "The pairing window ended. Run bridgey pair --allow again."));
                    }
                    Ok(Ok(peer)) => break Ok(peer),
                    Ok(Err(e)) if e.code == "declined" || e.code == "interrupted" => break Err(e),
                    Ok(Err(e)) => out.event(json!({"event": "attempt_failed", "reason": e.message})).await,
                }
            };
            acceptors.iter().for_each(|a| a.abort());
            outcome
        };
        if let Some(id) = current {
            self.end_direct(id);
        }
        let peer = result?;
        out.event(json!({"event": "paired", "device": {"id": peer.device_id, "name": peer.name}})).await;
        if let Some(ip) = over {
            self.note_node(&peer.device_id, ip).await;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while self.trust().peers.get(&peer.device_id).is_some_and(|p| p.pair_secret.is_none()) {
            if tokio::time::timeout_at(deadline, self.changed.notified()).await.is_err() {
                break;
            }
        }
        let secret = self.trust().peers.get(&peer.device_id).is_some_and(|p| p.pair_secret.is_some());
        Ok(json!({"device": {"id": peer.device_id, "name": peer.name}, "connectAnywhere": secret, "tailnet": true, "thisDevice": {"id": self.local.device_id, "name": self.local.name()}}))
    }

    /// The events of one direct pairing attempt: the code is confirmed at the terminal (the client repeats it).
    async fn direct_events(&self, rx: &mut mpsc::UnboundedReceiver<InviteEvent>, reader: &mut BufReader<OwnedReadHalf>, out: &mut Out) -> Result<crate::session::AuthPeer, CliError> {
        loop {
            // The client is watched too: a closed terminal (Ctrl-C) ends the attempt at once.
            let event = tokio::select! {
                e = tokio::time::timeout(Duration::from_secs(150), rx.recv()) => e,
                line = read_line(reader) => {
                    if line.is_none() {
                        return Err(CliError::new("interrupted", "pairing cancelled"));
                    }
                    continue;
                }
            };
            match event {
                Err(_) | Ok(None) => return Err(CliError::new("timeout", "The other device did not answer.")),
                Ok(Some(InviteEvent::Code { code, peer_name, confirm, .. })) => {
                    out.event(json!({"event": "code", "code": code, "peer": peer_name})).await;
                    match tokio::time::timeout(Duration::from_secs(120), read_line(reader)).await {
                        Ok(Some(v)) if v["confirm"] == true && v["code"].as_str() == Some(code.as_str()) => {
                            let _ = confirm.send(true);
                            out.event(json!({"event": "confirmed"})).await;
                        }
                        Ok(Some(_)) => {
                            let _ = confirm.send(false);
                            return Err(CliError::new("declined", "The codes did not match; nothing was paired."));
                        }
                        Ok(None) => {
                            let _ = confirm.send(false);
                            return Err(CliError::new("interrupted", "pairing cancelled"));
                        }
                        Err(_) => {
                            let _ = confirm.send(false);
                            return Err(CliError::new("timeout", "No answer to the code within 2 minutes."));
                        }
                    }
                }
                Ok(Some(InviteEvent::Paired { peer })) => return Ok(peer),
                Ok(Some(InviteEvent::Failed(reason))) => return Err(CliError::new("failed", format!("Pairing did not finish ({reason})."))),
            }
        }
    }

    async fn op_notify(&self, args: &Value) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        self.require(&peer, "notify")?;
        let id = crate::crypto::uuid4();
        let mid = crate::crypto::uuid4();
        let payload = payloads::notify_post(&id, args["title"].as_str().unwrap_or(""), arg_str(args, "body"), arg_str(args, "priority").unwrap_or("normal"), arg_str(args, "tag"), arg_str(args, "from"))
            .map_err(usage)?;
        let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("notify:{id}"), format!("msg:{mid}")]);
        h.send_json_id("notify.post", &payload, &mid, None);
        next_reply(&mut rx, Duration::from_secs(10), &peer, &self.local.name()).await?;
        Ok(json!({"device": device_json(&peer), "notifyId": id, "status": "posted"}))
    }

    async fn op_ask(&self, args: &Value, out: &mut Out) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        self.require(&peer, "ask")?;
        let id = crate::crypto::uuid7();
        let timeout = arg_ms(args, "timeoutMs", 30 * 60_000).min(86_400_000);
        let now = now_ms();
        let expires = now + timeout;
        let text = payloads::AskText { title: args["title"].as_str().unwrap_or(""), body: arg_str(args, "body"), text_hint: arg_str(args, "textHint"), from: arg_str(args, "from") };
        let options = args["options"].as_array().cloned().unwrap_or_default();
        let payload = payloads::ask_request(&id, &text, &options, args["allowText"] == true, args["requireUnlock"] == true, expires, now).map_err(usage)?;
        let mid = crate::crypto::uuid4();
        let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("ask:{id}"), format!("msg:{mid}")]);
        self.add_ask(&id, Ask { device: peer.device_id.clone(), expires_at: expires, state: "sent".into(), answer: None });
        h.send_json_id("ask.request", &payload, &mid, None);
        let posted = next_reply(&mut rx, Duration::from_secs(15), &peer, &self.local.name()).await;
        if let Err(e) = posted {
            self.update_ask_state(&id, "failed");
            return Err(e);
        }
        out.event(json!({"event": "posted", "askId": id})).await;
        if args["noWait"] == true {
            return Ok(json!({"device": device_json(&peer), "askId": id, "status": "posted"}));
        }
        drop(_g);
        self.wait_answer(&peer, &id, Duration::from_millis(timeout), args, out).await
    }

    fn update_ask_state(&self, id: &str, state: &str) {
        if let Some(mut a) = self.ask(id) {
            a.state = state.into();
            self.add_ask(id, a);
        }
    }

    /// Waits for the ask's end. A timeout cancels it on the phone unless `keepOnTimeout`.
    async fn wait_answer(&self, peer: &Peer, id: &str, timeout: Duration, args: &Value, out: &mut Out) -> Result<Value, CliError> {
        let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("ask:{id}")]);
        let deadline = tokio::time::Instant::now() + timeout;
        let mut asked_status = false;
        loop {
            if let Some(a) = self.ask(id) {
                match a.state.as_str() {
                    "answered" => {
                        let answer = a.answer.clone().unwrap_or(Value::Null);
                        let option = answer["option"].as_str().map(str::to_string);
                        let mut result = json!({"device": device_json(peer), "askId": id, "answer": answer});
                        if let Some(label) = option.as_ref().and_then(|o| args["options"].as_array().and_then(|opts| opts.iter().find(|x| x["id"] == o.as_str()))).map(|x| x["label"].clone()) {
                            result["answer"]["label"] = label;
                        }
                        if let Some(want) = arg_str(args, "failUnless") {
                            if option.as_deref() != Some(want) {
                                return Err(CliError::new("declined", format!("The answer was {}, not {want}", option.as_deref().unwrap_or("text"))).with("answer", result["answer"].clone()).with("askId", id));
                            }
                        }
                        return Ok(result);
                    }
                    "dismissed" => return Err(CliError::new("dismissed", format!("The question was dismissed on {}", peer.name)).with("askId", id)),
                    "expired" => return Err(CliError::new("timeout", "The question expired").with("askId", id)),
                    "cancelled" => return Err(CliError::new("declined", "The question was cancelled").with("askId", id)),
                    _ => {}
                }
            }
            // A daemon that restarted, or a session that came back: ask the phone where the question stands.
            if !asked_status {
                if let Some(h) = self.handle_for(&peer.device_id) {
                    if self.ask(id).is_none() {
                        self.add_ask(id, Ask { device: peer.device_id.clone(), expires_at: now_ms() + timeout.as_millis() as u64, state: "sent".into(), answer: None });
                    }
                    if let Ok(p) = payloads::ask_ref(id) {
                        h.send_json("ask.status", &p);
                    }
                    asked_status = true;
                }
            }
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(_)) => continue,
                Ok(None) => {}
                Err(_) => {
                    if args["keepOnTimeout"] != true {
                        if let (Some(h), Ok(p)) = (self.handle_for(&peer.device_id), payloads::ask_ref(id)) {
                            h.send_json("ask.cancel", &p);
                        }
                    }
                    out.event(json!({"event": "timeout", "askId": id})).await;
                    return Err(CliError::new("timeout", "No answer in time").with("askId", id));
                }
            }
            if self.handle_for(&peer.device_id).is_none() {
                // Keep waiting; reconnect in the background and ask again when the session is back.
                asked_status = false;
                let _ = self.ensure(peer, Duration::from_secs(10)).await;
            }
        }
    }

    async fn op_wait(&self, args: &Value, out: &mut Out) -> Result<Value, CliError> {
        let id = arg_str(args, "askId").filter(|i| crate::crypto::is_uuid(i)).ok_or_else(|| CliError::new("usage", "bridgey wait ASK_ID (the askId that ask --no-wait printed)"))?.to_string();
        let peer = match self.ask(&id) {
            Some(a) => self.trust().peers.get(&a.device).cloned().ok_or_else(|| CliError::new("unknown_device", "that ask's device is no longer paired"))?,
            None => self.resolve(arg_str(args, "device"))?,
        };
        let _ = self.ensure(&peer, self.connect_timeout(args)).await;
        let timeout = Duration::from_millis(arg_ms(args, "timeoutMs", 30 * 60_000).min(86_400_000));
        self.wait_answer(&peer, &id, timeout, args, out).await
    }

    async fn op_ring(&self, args: &Value) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        self.require(&peer, "ring")?;
        if args["stop"] == true {
            let alert = self.ring_alert(&peer.device_id).unwrap_or_else(|| FIND_ALERT.to_string());
            let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("find:{alert}")]);
            h.send_json("find.stop", &json!({"alertId": alert}));
            let _ = next_reply(&mut rx, Duration::from_secs(5), &peer, &self.local.name()).await;
            self.set_ring(&peer.device_id, None);
            return Ok(json!({"device": device_json(&peer), "ringing": false}));
        }
        let duration = arg_ms(args, "durationMs", 30_000).clamp(1000, 60_000);
        // Both apps use the one alert scope "active" and answer with it (protocol.md, Find device).
        let alert = FIND_ALERT.to_string();
        let mid = crate::crypto::uuid4();
        let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("find:{alert}"), format!("msg:{mid}")]);
        h.send_json_id("find.start", &json!({"alertId": alert}), &mid, None);
        let r = next_reply(&mut rx, Duration::from_secs(8), &peer, &self.local.name()).await?;
        if r.kind != "find.started" {
            return Err(CliError::new("failed", format!("{} did not start ringing", peer.name)));
        }
        self.set_ring(&peer.device_id, Some(alert.clone()));
        let h2 = h.clone();
        let stop_alert = alert.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(duration)).await;
            h2.send_json("find.stop", &json!({"alertId": stop_alert}));
        });
        Ok(json!({"device": device_json(&peer), "ringing": true, "alertId": alert, "durationMs": duration}))
    }

    async fn op_battery(&self, args: &Value) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        self.ensure(&peer, self.connect_timeout(args)).await?;
        self.require(&peer, "battery")?;
        for _ in 0..50 {
            if let Some((level, charging, at)) = self.battery(&peer.device_id) {
                return Ok(json!({"device": device_json(&peer), "level": level, "charging": charging, "at": at}));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(CliError::new("timeout", format!("{} has not sent its battery state yet", peer.name)))
    }

    async fn op_ping(&self, args: &Value) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        self.require(&peer, "ring")?;
        let mid = crate::crypto::uuid4();
        let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("msg:{mid}")]);
        let started = std::time::Instant::now();
        h.send_json_id("ping.request", &json!({"version": 1}), &mid, None);
        next_reply(&mut rx, Duration::from_secs(5), &peer, &self.local.name()).await?;
        Ok(json!({"device": device_json(&peer), "delivered": true, "rttMs": started.elapsed().as_millis() as u64}))
    }

    async fn op_clip_set(&self, args: &Value) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        self.require(&peer, "clipboard")?;
        let text = args["text"].as_str().unwrap_or("");
        let html = arg_str(args, "html");
        if text.is_empty() {
            return Err(CliError::new("usage", "nothing to copy"));
        }
        if text.len() + html.map(str::len).unwrap_or(0) > 32 * 1024 {
            return Err(CliError::new("usage", "text and HTML together are at most 32 KiB"));
        }
        let mid = crate::crypto::uuid4();
        let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("msg:{mid}")]);
        match html {
            Some(html) => h.send_json_id("clipboard.rich", &json!({"version": 1, "text": text, "html": html}), &mid, None),
            None => h.send_raw_id("clipboard.update", text.as_bytes().to_vec(), &mid),
        };
        let r = next_reply(&mut rx, Duration::from_secs(10), &peer, &self.local.name()).await?;
        if r.kind == "clipboard.rejected" {
            return Err(not_granted(&peer.name, "clipboard", &self.local.name()));
        }
        Ok(json!({"device": device_json(&peer), "delivered": true, "bytes": text.len()}))
    }

    async fn op_clip_get(&self, args: &Value) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        self.require(&peer, "clipboard_request")?;
        let timeout = arg_ms(args, "timeoutMs", 120_000).min(600_000);
        let id = crate::crypto::uuid4();
        let mid = crate::crypto::uuid4();
        let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("cliprq:{id}"), format!("msg:{mid}")]);
        let now = now_ms();
        let payload = payloads::clipboard_request(&id, now + timeout, now).map_err(usage)?;
        h.send_json_id("clipboard.request", &payload, &mid, None);
        let r = next_reply(&mut rx, Duration::from_millis(timeout + 5000), &peer, &self.local.name()).await?;
        let p = r.payload.unwrap_or(Value::Null);
        match p["status"].as_str().unwrap_or("") {
            "sent" => Ok(json!({"device": device_json(&peer), "text": p["text"], "html": p["html"]})),
            "declined" => Err(CliError::new("declined", format!("Declined on {}", peer.name))),
            _ => Err(CliError::new("timeout", "Nobody tapped Send in time")),
        }
    }

    async fn op_notifications(&self, args: &Value) -> Result<Value, CliError> {
        let limit = args["limit"].as_u64().filter(|n| (1..=20).contains(n))
            .ok_or_else(|| CliError::new("usage", "limit must be an integer from 1 to 20"))?;
        let peer = self.resolve(arg_str(args, "device"))?;
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        if !self.features(&peer.device_id).contains_key("agent_notifications_draft1") {
            return Err(CliError::new("incompatible", format!("{} cannot share its notifications here. If it is a phone, update Bridgey on it.", peer.name)));
        }
        self.require(&peer, "notifications")?;
        let query = crate::crypto::uuid4();
        let mid = crate::crypto::uuid4();
        let (_guard, mut rx) = self.wait_for(&peer.device_id, vec![format!("notifications:{query}"), format!("msg:{mid}")]);
        h.send_json_id("agent.notifications.query", &payloads::notifications_query(&query, limit).map_err(usage)?, &mid, None);
        let reply = next_reply(&mut rx, Duration::from_secs(10), &peer, &self.local.name()).await?;
        let payload = crate::notifications::validate_result(reply.payload.unwrap_or(Value::Null), &query, limit as usize)?;
        Ok(json!({"device": device_json(&peer), "notifications": payload["notifications"], "truncated": payload["truncated"]}))
    }

    async fn op_codes(&self, args: &Value, out: &mut Out) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        self.require(&peer, "codes")?;
        let wait_ms = arg_ms(args, "waitMs", 0).min(3_600_000);
        let since = arg_ms(args, "sinceMs", 600_000).min(3_600_000);
        let newer_than = if wait_ms > 0 { Some(arg_ms(args, "newerThan", now_ms())) } else { None };
        let deadline = now_ms() + wait_ms;
        let mut first = true;
        loop {
            let id = crate::crypto::uuid4();
            let mid = crate::crypto::uuid4();
            let this_wait = deadline.saturating_sub(now_ms()).min(600_000);
            let query = payloads::CodesQuery { service: arg_str(args, "service"), since_ms: since, newer_than, wait_ms: this_wait, latest_only: args["latest"] == true };
            let payload = payloads::codes_query(&id, &query).map_err(usage)?;
            let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("codes:{id}"), format!("msg:{mid}")]);
            h.send_json_id("codes.query", &payload, &mid, None);
            let r = next_reply(&mut rx, Duration::from_millis(this_wait + 10_000), &peer, &self.local.name()).await;
            let r = match r {
                Err(e) if e.code == "timeout" || e.code == "unreachable" => {
                    if let (Some(h), Ok(p)) = (self.handle_for(&peer.device_id), payloads::codes_cancel(&id)) {
                        h.send_json("codes.cancel", &p);
                    }
                    return Err(e);
                }
                other => other?,
            };
            let p = r.payload.unwrap_or(Value::Null);
            let readers = p["readers"].as_u64().unwrap_or(0);
            if first && readers == 0 {
                out.event(json!({"event": "warning", "message": format!("Nothing is reading codes for {} right now: no Mac is awake with Codes from messages on, and no server with Detect codes is connected. New codes will not show until one is.", peer.name)})).await;
            }
            first = false;
            let codes = p["codes"].as_array().cloned().unwrap_or_default();
            if !codes.is_empty() || wait_ms == 0 || now_ms() >= deadline {
                if wait_ms > 0 && codes.is_empty() {
                    return Err(CliError::new("timeout", "No new code arrived in time").with("readers", readers));
                }
                return Ok(json!({"device": device_json(&peer), "codes": codes, "readers": readers}));
            }
        }
    }

    async fn op_send(&self, args: &Value, out: &mut Out) -> Result<Value, CliError> {
        let peer = self.resolve(arg_str(args, "device"))?;
        let paths: Vec<String> = args["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if paths.is_empty() {
            return Err(CliError::new("usage", "bridgey send PATH..."));
        }
        let mut files = Vec::new();
        for p in &paths {
            if !std::path::Path::new(p).is_absolute() {
                return Err(CliError::new("usage", format!("{p}: the daemon takes absolute paths")));
            }
            let meta = std::fs::metadata(p).map_err(|e| CliError::new("usage", format!("{p}: {e}")))?;
            if meta.is_dir() {
                return Err(CliError::new("usage", format!("{p} is a folder: this version sends files only (folders come with the transfer engine)")));
            }
            files.push((p.clone(), meta.len()));
        }
        let h = self.ensure(&peer, self.connect_timeout(args)).await?;
        self.require(&peer, "files")?;
        // Every file within the device's limit before any is read: 10 GiB, or 256 GiB when it shows files_large_draft1.
        let limit = crate::files::send_limit(&self.features(&peer.device_id));
        if let Some((path, _)) = files.iter().find(|(_, size)| *size > limit) {
            return Err(crate::files::too_large(path, limit));
        }
        let mut sent = Vec::new();
        let mut total = 0u64;
        for (path, size) in files {
            let r = self.send_one(&peer, &h, &path, size, out).await;
            match r {
                Ok(v) => {
                    total += size;
                    sent.push(v);
                }
                Err(e) => return Err(e.with("sent", Value::Array(sent))),
            }
        }
        if args["noWait"] == true {
            // Files are offered one at a time and the phone acknowledges each; nothing is left running here.
        }
        Ok(json!({"device": device_json(&peer), "files": sent.len(), "bytes": total, "transfers": sent}))
    }

    async fn send_one(&self, peer: &Peer, h: &crate::session::Handle, path: &str, size: u64, out: &mut Out) -> Result<Value, CliError> {
        let name = std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
        let file = crate::files::prepare(std::path::Path::new(path)).await.map_err(|e| CliError::new("usage", format!("{path}: {e}")))?;
        // Its length moved while it was hashed (or since it was listed): the hash describes no file to send.
        if file.size != size {
            return Err(crate::files::changed(path));
        }
        // Binary frames and a resumable offer when the device shows them, decided once for the whole file.
        let plan = crate::files::Plan::new(&self.features(&peer.device_id), file.size, self.switches);
        let id = crate::crypto::uuid4();
        let mid = crate::crypto::uuid4();
        let mime = mime_for(&name);
        let mut info = TransferInfo {
            transfer_id: id.clone(),
            device: peer.device_id.clone(),
            name: name.clone(),
            bytes: 0,
            total: file.size,
            state: "offered".into(),
            started_at: now_ms(),
            ended_at: None,
            incoming: false,
            path: None,
            resumed_from: None,
        };
        self.transfer_update(info.clone());
        let (_g, mut rx) = self.wait_for(&peer.device_id, vec![format!("xfer:{id}"), format!("msg:{mid}")]);
        let me = self.local.name();
        let o = crate::files::Outgoing { transfer_id: &id, offer_id: &mid, path: std::path::Path::new(path), name: &name, mime, file: &file, plan, peer_name: &peer.name, me: &me };
        let (progress_tx, mut progress) = mpsc::unbounded_channel();
        let sending = crate::files::send(h, &mut rx, &o, &progress_tx);
        tokio::pin!(sending);
        let mut last_event = std::time::Instant::now();
        let mut started = std::time::Instant::now();
        let mut from = 0u64;
        let result = loop {
            tokio::select! {
                r = &mut sending => break r,
                Some(p) = progress.recv() => match p {
                    crate::files::Progress::Accepted { from: f } => {
                        (info.state, info.bytes, from, started) = ("sending".into(), f, f, std::time::Instant::now());
                        info.resumed_from = (f > 0).then_some(f);
                        self.transfer_update(info.clone());
                    }
                    crate::files::Progress::Sent(bytes) => {
                        info.bytes = bytes;
                        if last_event.elapsed() > Duration::from_millis(500) {
                            last_event = std::time::Instant::now();
                            self.transfer_update(info.clone());
                            let rate = ((bytes - from) as f64 / started.elapsed().as_secs_f64().max(0.001)) as u64;
                            out.event(json!({"event": "progress", "transferId": id, "bytes": bytes, "total": file.size, "rate": rate})).await;
                        }
                    }
                },
            }
        };
        match result {
            Ok(resumed_from) => {
                (info.state, info.bytes, info.ended_at) = ("done".into(), file.size, Some(now_ms()));
                self.transfer_update(info);
                let mut v = json!({"transferId": id, "name": name, "bytes": file.size, "sha256": file.sha256});
                if resumed_from > 0 {
                    v["resumedFrom"] = json!(resumed_from);
                }
                Ok(v)
            }
            Err(f) => {
                (info.state, info.ended_at) = (f.state.into(), Some(now_ms()));
                self.transfer_update(info);
                Err(f.error)
            }
        }
    }
}

const FIND_ALERT: &str = "active";

fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "log" | "md" => "text/plain",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "apk" => "application/vnd.android.package-archive",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        _ => "application/octet-stream",
    }
}
