//! `bridgey doctor`: what works from this host, one line per check (connect-anywhere 12.2 plus this install).
//!
//! Binary and version; config and key permissions; daemon and service; the control service (and the clock,
//! from its Date header); every relay's STUN from this host and the daemon's relay allocation; the route to
//! each paired device; and what each device granted. After `bridgey setup` also your own machines: the folders they
//! may use, the ports, Tailscale, and whether Tailscale reaches each one directly (docs/cli-machines.md).

use crate::client;
use crate::config::Config;
use crate::paths::{mode, Paths};
use crate::session::printable;
use crate::setup::Net;
use crate::time::now_ms;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

pub struct Check {
    pub name: String,
    pub level: Level,
    pub detail: String,
    pub data: Value,
}

fn check(name: &str, level: Level, detail: impl Into<String>, data: Value) -> Check {
    Check { name: name.into(), level, detail: detail.into(), data }
}

fn perm_check(name: &str, path: &std::path::Path, want: u32) -> Check {
    match mode(path) {
        None => check(name, Level::Warn, format!("{} does not exist yet", path.display()), json!({"path": path})),
        Some(m) if m & 0o077 == 0 => check(name, Level::Ok, format!("{} ({:o})", path.display(), m), json!({"path": path, "mode": format!("{m:o}")})),
        Some(m) => check(name, Level::Fail, format!("{} is {:o}; run chmod {:o} {}", path.display(), m, want, path.display()), json!({"path": path, "mode": format!("{m:o}")})),
    }
}

/// WebSocket handshake to the control service: (milliseconds, server clock skew in ms).
async fn control(url: &str) -> Result<(u64, Option<i64>), String> {
    let started = Instant::now();
    let connect = tokio_tungstenite::connect_async(url);
    let (mut ws, response) = tokio::time::timeout(Duration::from_secs(8), connect).await.map_err(|_| "timed out after 8 s".to_string())?.map_err(|e| e.to_string())?;
    let ms = started.elapsed().as_millis() as u64;
    let skew = response.headers().get("date").and_then(|d| d.to_str().ok()).and_then(parse_http_date).map(|server| server as i64 - now_ms() as i64);
    let _ = ws.close(None).await;
    Ok((ms, skew))
}

/// `Tue, 03 Nov 2026 12:04:31 GMT` to Unix ms.
fn parse_http_date(text: &str) -> Option<u64> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() < 5 {
        return None;
    }
    let day: i64 = parts[1].parse().ok()?;
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|m| *m == parts[2])? as i64 + 1;
    let year: i64 = parts[3].parse().ok()?;
    let hms: Vec<i64> = parts[4].split(':').filter_map(|x| x.parse().ok()).collect();
    if hms.len() != 3 {
        return None;
    }
    // Days from civil (Howard Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + hms[0] * 3600 + hms[1] * 60 + hms[2]) * 1000) as u64)
}

/// One STUN binding from a fresh socket: the round trip and our public address as the relay sees it.
async fn stun(addr: &str) -> Result<(u64, String), String> {
    use bridgey_connect::stun::{Message, ATTR_XOR_MAPPED_ADDRESS, BINDING};
    let target = tokio::net::lookup_host(addr).await.map_err(|e| e.to_string())?.find(|a| a.is_ipv4()).ok_or("no IPv4 address")?;
    let sock = tokio::net::UdpSocket::bind("0.0.0.0:0").await.map_err(|e| e.to_string())?;
    let m = Message::request(BINDING);
    let packet = m.encode(None, true);
    let started = Instant::now();
    let mut buf = [0u8; 1500];
    for attempt in 0..3 {
        sock.send_to(&packet, target).await.map_err(|e| e.to_string())?;
        if let Ok(Ok((n, _))) = tokio::time::timeout(Duration::from_millis(500 * (attempt + 1)), sock.recv_from(&mut buf)).await {
            if let Some(reply) = Message::decode(&buf[..n]).filter(|r| r.txid == m.txid) {
                let mapped = reply.xor_address(ATTR_XOR_MAPPED_ADDRESS).map(|a| a.to_string()).unwrap_or_default();
                return Ok((started.elapsed().as_millis() as u64, mapped));
            }
        }
    }
    Err("no answer (UDP blocked?)".into())
}

pub async fn run(paths: &Paths, config: &Config, connect_ms: u64) -> Vec<Check> {
    let mut checks = Vec::new();
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    checks.push(check("binary", Level::Ok, format!("bridgey {} ({} {}) at {exe}", crate::daemon::VERSION, std::env::consts::OS, std::env::consts::ARCH), json!({"version": crate::daemon::VERSION, "path": exe, "os": std::env::consts::OS, "arch": std::env::consts::ARCH})));
    // Files and permissions.
    checks.push(perm_check("config folder", &paths.root, 0o700));
    if paths.config.exists() {
        checks.push(perm_check("config.toml", &paths.config, 0o600));
    }
    checks.push(perm_check("keys folder", &paths.keys, 0o700));
    for k in ["identity.p8", "node.p8"] {
        checks.push(perm_check(&format!("key {k}"), &paths.keys.join(k), 0o600));
    }
    checks.push(perm_check("trust records", &paths.state.join("trust.json"), 0o600));
    // Daemon and service.
    let svc = crate::service::status(paths);
    let was_running = client::request(paths, "status", json!({}), false, |_| {}).await.is_ok();
    // Start one if needed (as any command would), and give a fresh one a moment to sign in for the relay list.
    let mut daemon = client::request(paths, "status", json!({}), true, |_| {}).await;
    for _ in 0..30 {
        match &daemon {
            Ok(s) if s["coreState"]["relays"].as_array().is_none_or(|r| r.is_empty()) && s["control"] != "unreachable" => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                daemon = client::request(paths, "status", json!({}), false, |_| {}).await;
            }
            _ => break,
        }
    }
    match &daemon {
        Ok(s) => checks.push(check(
            "daemon",
            Level::Ok,
            format!(
                "running (pid {}, {}{})",
                s["pid"],
                if s["service"] == true { "service" } else { "started by a command, stops when idle" },
                if was_running { format!(", up {}", crate::time::relative(s["startedAt"].as_u64().unwrap_or(0), now_ms()).replace(" ago", "")) } else { ", just started".into() }
            ),
            s.clone(),
        )),
        Err(_) => checks.push(check("daemon", Level::Warn, "not running (a command starts one; bridgey service install keeps one)", Value::Null)),
    }
    let svc_level = if svc["active"] == true { Level::Ok } else if svc["installed"] == true { Level::Fail } else { Level::Warn };
    let mut svc_detail = match (svc["installed"].as_bool(), svc["active"].as_bool()) {
        (Some(true), Some(true)) => format!("{} active and enabled", svc["path"].as_str().unwrap_or("")),
        (Some(true), _) => format!("installed but not running; see journalctl --user -u {}", svc["unit"].as_str().unwrap_or("bridgey")),
        _ => "not installed (bridgey service install)".into(),
    };
    if svc["linger"] == false {
        svc_detail.push_str("; lingering is off, so it stops when you log out (loginctl enable-linger)");
    }
    checks.push(check("service", if svc["linger"] == false && svc_level == Level::Ok { Level::Warn } else { svc_level }, svc_detail, svc));
    // Control service and the clock.
    let url = config.control_url();
    match control(&url).await {
        Ok((ms, skew)) => {
            checks.push(check("control service", Level::Ok, format!("{url} reached in {ms} ms"), json!({"url": url, "ms": ms})));
            match skew {
                Some(s) if s.abs() > 60_000 => checks.push(check("clock", Level::Fail, format!("{} s off the control service (sealed signals older than 5 minutes are dropped); fix NTP", s / 1000), json!({"skewMs": s}))),
                Some(s) if s.abs() > 5_000 => checks.push(check("clock", Level::Warn, format!("{} s off the control service", s / 1000), json!({"skewMs": s}))),
                Some(s) => checks.push(check("clock", Level::Ok, format!("within {} s of the control service", (s.abs() / 1000).max(1)), json!({"skewMs": s}))),
                None => checks.push(check("clock", Level::Warn, "the control service sent no Date header", Value::Null)),
            }
        }
        Err(e) => checks.push(check("control service", Level::Fail, format!("{url}: {e}"), json!({"url": url, "error": e}))),
    }
    // Relays: the pool comes from the daemon's last sign-in.
    if let Ok(s) = &daemon {
        let relays = s["coreState"]["relays"].as_array().cloned().unwrap_or_default();
        if relays.is_empty() {
            checks.push(check("relays", Level::Warn, "the daemon has no relay list yet (no sign-in to the control service)", Value::Null));
        }
        for r in relays {
            let id = r["id"].as_str().unwrap_or("?").to_string();
            let addr = r["addr"].as_str().unwrap_or("").to_string();
            let name = format!("relay {} ({id})", crate::daemon::relay_name(&id));
            match stun(&addr).await {
                Ok((ms, mapped)) => checks.push(check(&name, Level::Ok, format!("STUN {ms} ms; this host is {mapped} from there"), json!({"id": id, "addr": addr, "ms": ms, "mapped": mapped}))),
                Err(e) => checks.push(check(&name, Level::Fail, format!("STUN to {addr}: {e}"), json!({"id": id, "addr": addr, "error": e}))),
            }
        }
        let warm = &s["coreState"]["warm"];
        if warm.is_object() {
            checks.push(check("relay allocation", Level::Ok, format!("TURN allocation held on {}", crate::daemon::relay_name(warm["relay"].as_str().unwrap_or("?"))), json!({"relay": warm["relay"]})));
        } else {
            checks.push(check("relay allocation", Level::Warn, "no TURN allocation held yet (made when needed)", Value::Null));
        }
    }
    // Detect codes: the build, the model.
    let detect = crate::detect::status(paths);
    let (level, detail) = match (crate::detect::BUILT_WITH_DETECTOR, detect["installed"].is_object()) {
        (false, _) => (Level::Ok, "this build cannot detect codes (built without the model runner)".to_string()),
        (true, false) => (Level::Ok, "no code model; bridgey codes model download --accept-terms to detect codes for the phone".to_string()),
        (true, true) => (Level::Ok, format!("ready: {} (switch Detect codes on for this install on the phone)", detect["installed"]["name"].as_str().unwrap_or("model"))),
    };
    checks.push(check("detect codes", level, detail, detect));
    let machines = if config.switched_on("machines.enabled") {
        machine_checks(paths, config, daemon.as_ref().ok(), &mut checks).await
    } else {
        checks.push(check("machines", Level::Ok, "not set up; bridgey setup moves files between your own machines", Value::Null));
        Vec::new()
    };
    // Routes and grants per device.
    let devices = client::request(paths, "devices", json!({}), true, |_| {}).await.ok().and_then(|d| d["devices"].as_array().cloned()).unwrap_or_default();
    if devices.is_empty() {
        checks.push(check("devices", Level::Warn, "nothing paired yet (bridgey pair)", Value::Null));
    }
    for d in devices {
        let name = d["name"].as_str().unwrap_or("?").to_string();
        let id = d["id"].as_str().unwrap_or("").to_string();
        let machine = machines.contains(&id);
        let st = client::request(paths, "device-status", json!({"device": id, "connectTimeoutMs": connect_ms}), true, |_| {}).await;
        match st {
            Ok(s) => {
                let route = match s["route"].as_str() {
                    Some("relay") => format!("relay ({})", s["relayName"].as_str().unwrap_or("?")),
                    Some("vpn") => "private network".into(),
                    Some("lan") => "same network".into(),
                    Some("tailscale") => "Tailscale".into(),
                    Some(r) => r.to_string(),
                    None => "?".into(),
                };
                let detail = match s["rttMs"].as_f64() {
                    Some(ms) => format!("{route}, round trip {ms:.0} ms"),
                    None => route,
                };
                checks.push(check(&format!("route to {name}"), Level::Ok, detail, s.clone()));
            }
            // A laptop that sleeps is nothing wrong with this host.
            Err(e) => checks.push(check(&format!("route to {name}"), if machine { Level::Warn } else { Level::Fail }, e.message.clone(), e.to_json())),
        }
        if machine {
            continue; // Your machines have no phone permissions to grant.
        }
        if let Ok(g) = client::request(paths, "grants", json!({"device": id, "connectTimeoutMs": 2000}), true, |_| {}).await {
            let on: Vec<String> = g["grants"].as_array().map(|a| a.iter().filter(|x| x["state"] == "on").filter_map(|x| x["key"].as_str().map(str::to_string)).collect()).unwrap_or_default();
            let waiting = g["grants"].as_array().map(|a| a.iter().filter(|x| x["state"] == "waiting").count()).unwrap_or(0);
            let detail = if on.is_empty() { format!("nothing granted yet; turn permissions on in Bridgey on {name}") } else { format!("on: {}", on.join(", ")) };
            let detail = if waiting > 0 { format!("{detail}; {waiting} waiting for you") } else { detail };
            checks.push(check(&format!("grants from {name}"), if on.is_empty() { Level::Warn } else { Level::Ok }, detail, g));
        }
    }
    checks
}

/// The checks for your own machines; the IDs of those trusted here.
async fn machine_checks(paths: &Paths, config: &Config, daemon: Option<&Value>, checks: &mut Vec<Check>) -> Vec<String> {
    let folders = crate::policy::folders(config);
    let bad: Vec<String> = folders.iter().filter_map(|f| f.problem.as_ref().map(|p| format!("{}: {p}", f.path.display()))).collect();
    let detail = match (folders.len(), bad.is_empty()) {
        (0, _) => "your home folder".to_string(),
        (n, true) => format!("your home folder and {n} more (bridgey allow)"),
        _ => format!("not in use: {} (bridgey allow --remove FOLDER)", bad.join("; ")),
    };
    checks.push(check("folders", if bad.is_empty() { Level::Ok } else { Level::Warn }, detail, json!({"added": folders.len(), "problems": bad})));

    // The core takes any free port when the chosen one is in use.
    if let Some(have) = daemon.and_then(|d| d["udpPort"].as_u64()) {
        let want = u64::from(config.udp_port());
        let (level, detail) = udp_port(want, have);
        checks.push(check("port", level, detail, json!({"wanted": want, "used": have})));
    }

    let trust = config.switched_on("machines.tailscale");
    let status = tokio::task::spawn_blocking(crate::tailnet::status_json).await.unwrap_or_else(|e| Err(e.to_string()));
    let net = Net::read(status.clone());
    let (level, detail) = tailscale_state(&net, trust, status.as_ref().ok());
    checks.push(check("tailscale", level, detail, json!({"running": net.error.is_none(), "error": net.error, "account": net.account, "tagged": net.tagged, "trust": trust})));
    let port = config.machines_port();
    let asked = client::request(paths, "machines", json!({}), true, |_| {});
    let asked = tokio::time::timeout(Duration::from_secs(20), asked).await;
    if let (true, Ok(j)) = (trust, &status) {
        // Knocking alone cannot tell whose port it is, so the background process says whether it holds every address.
        let knocks = crate::tailnet::self_ips(j).into_iter().map(|ip| async move { (ip, crate::tailnet::probe(std::net::SocketAddr::new(ip, port), Duration::from_secs(2)).await) });
        let open: Vec<(std::net::IpAddr, bool)> = futures_util::future::join_all(knocks).await;
        let listener = asked.as_ref().ok().and_then(|r| r.as_ref().ok()).map(|v| v["tailscale"]["listener"].clone()).unwrap_or(Value::Null);
        let (level, detail) = trust_port(port, &open, &listener);
        let data: Vec<Value> = open.iter().map(|(ip, open)| json!({"address": ip.to_string(), "open": open})).collect();
        checks.push(check("tailscale port", level, detail, json!({"port": port, "addresses": data, "ready": listener["ready"], "error": listener["error"]})));
    }
    let list = match asked {
        Ok(Ok(v)) => v["machines"].as_array().cloned().unwrap_or_default(),
        Ok(Err(e)) => {
            checks.push(check("machines", Level::Fail, e.message.clone(), e.to_json()));
            return Vec::new();
        }
        Err(_) => {
            checks.push(check("machines", Level::Fail, "the background process did not list them within 20 s", Value::Null));
            return Vec::new();
        }
    };
    let trusted: Vec<&Value> = list.iter().filter(|m| m["trusted"] == true).collect();
    for m in &list {
        let name = printable(m["name"].as_str().unwrap_or("?"), 64);
        if m["waiting"] == true {
            checks.push(check(&format!("machine {name}"), Level::Warn, format!("asks to be trusted and has no access. If it is yours: bridgey trust \"{name}\". If not: bridgey forget \"{name}\""), m.clone()));
        } else if m["approved"] == true {
            checks.push(check(&format!("machine {name}"), Level::Warn, "you said yes here, and it needs your yes there too: run bridgey trust on it, with the name of this machine", m.clone()));
        }
    }
    if trusted.is_empty() {
        checks.push(check("machines", Level::Warn, "none trusted yet (bridgey machines, then bridgey trust NAME)", Value::Null));
    }
    for m in &trusted {
        let name = printable(m["name"].as_str().unwrap_or("?"), 64);
        checks.push(check(&format!("machine {name}"), Level::Ok, crate::machine_cli::access_text(m), (*m).clone()));
    }
    if status.is_ok() {
        tailscale_paths(&trusted, trust, port, checks).await;
    }
    trusted.iter().filter_map(|m| m["id"].as_str().map(str::to_string)).collect()
}

fn udp_port(want: u64, have: u64) -> (Level, String) {
    if want == 0 {
        (Level::Ok, format!("UDP {have}, any free port each time (udp_port is 0)"))
    } else if want == have {
        (Level::Ok, format!("UDP {have}; open it in a firewall for direct connections"))
    } else {
        (Level::Warn, format!("UDP {want} is in use by another program, so Bridgey uses {have} for now. Direct connections through a firewall may fail. Close the other program and run bridgey service install, or choose another port with bridgey config set udp_port"))
    }
}

/// The port the other machines call back on: every Tailscale address of this machine must be Bridgey's.
fn trust_port(port: u16, open: &[(std::net::IpAddr, bool)], listener: &Value) -> (Level, String) {
    let same = format!("machines.port must be {port} on your other machines too");
    if let Some(e) = listener["error"].as_str() {
        return (Level::Fail, format!("{}, so this machine cannot be trusted without a code, and that program could answer in its place. Close it, or set another machines.port on every machine. Then run bridgey service install", printable(e, 200)));
    }
    let closed: Vec<String> = open.iter().filter(|(_, o)| !o).map(|(ip, _)| ip.to_string()).collect();
    // An address that is off on this machine (IPv6, say) is closed and nobody else's either: the process knows.
    if listener["ready"] == true {
        (Level::Ok, format!("TCP {port} is Bridgey's on this machine's Tailscale addresses, for trust without a code. {same}"))
    } else if closed.is_empty() && !open.is_empty() {
        (Level::Warn, format!("TCP {port} answers, but Bridgey does not say that it holds the port. bridgey service install restarts it. {same}"))
    } else {
        (Level::Fail, format!("nothing answers on TCP {port} at {}, so this machine cannot be trusted without a code. bridgey service install restarts Bridgey", if closed.is_empty() { "this machine's Tailscale addresses".into() } else { closed.join(" and ") }))
    }
}

fn tailscale_state(net: &Net, trust: bool, status: Option<&Value>) -> (Level, String) {
    if let Some(e) = &net.error {
        return if trust {
            (Level::Warn, format!("{e}, so no machine can be trusted without a code. Start Tailscale and sign in. Machines you already trust still connect another way"))
        } else {
            (Level::Ok, format!("not used: {e}"))
        };
    }
    let trusting = if trust { "trust without a code is on" } else { "trust without a code is off (bridgey setup --trust-tailscale yes)" };
    let who = match (&net.account, net.tagged) {
        (Some(a), _) => format!("running as {a}"),
        (None, true) => "running, and this machine is tagged, so only a rule in your Tailscale policy can trust it without a code".into(),
        _ => "running".into(),
    };
    // Tailscale's own words about what is wrong on this machine, such as a sign-in about to end or UDP blocked.
    let health: Vec<String> = status.and_then(|s| s["Health"].as_array()).map(|h| h.iter().filter_map(Value::as_str).map(|t| printable(t, 200)).collect()).unwrap_or_default();
    if health.is_empty() {
        (Level::Ok, format!("{who}; {trusting}"))
    } else {
        (Level::Warn, format!("{who}; {trusting}. Tailscale reports: {}", health.join("; ")))
    }
}

/// How Tailscale reaches a node, from `tailscale status --json`.
#[derive(Debug, PartialEq, Eq)]
enum Reach {
    Direct,
    Relayed(String),
    Offline,
    Expired,
    /// No traffic lately, so Tailscale has no path to report.
    Idle,
}

fn reach(node: &Value) -> Reach {
    let text = |k: &str| node[k].as_str().filter(|s| !s.is_empty());
    if node["Expired"] == true {
        Reach::Expired
    } else if node["Online"] == false {
        Reach::Offline
    } else if text("CurAddr").is_some() {
        Reach::Direct
    } else if node["Active"] != true {
        Reach::Idle
    } else {
        Reach::Relayed(printable(text("PeerRelay").or(text("Relay")).unwrap_or("?"), 64))
    }
}

fn tailnet_node<'a>(status: &'a Value, name: &str) -> Option<&'a Value> {
    let clean = |s: &str| s.trim_end_matches('.').to_lowercase();
    status["Peer"].as_object()?.values().find(|p| p["DNSName"].as_str().is_some_and(|d| !name.is_empty() && clean(d) == clean(name)))
}

/// Tailscale decides between a direct path and a relay once there is traffic: knock on each machine, wait a moment, ask.
async fn tailscale_paths(trusted: &[&Value], trust: bool, port: u16, checks: &mut Vec<Check>) {
    let on_tailnet: Vec<(String, String)> = trusted.iter().filter_map(|m| Some((printable(m["name"].as_str()?, 64), m["tailnetName"].as_str()?.to_string()))).collect();
    if on_tailnet.is_empty() {
        return;
    }
    let read = || async { tokio::task::spawn_blocking(crate::tailnet::status_json).await.ok().and_then(Result::ok) };
    let Some(before) = read().await else { return };
    let knocks = on_tailnet.iter().filter_map(|(_, dns)| Some((dns, tailnet_node(&before, dns)?))).filter(|(_, n)| n["Online"] == true).filter_map(|(dns, n)| {
        let ip = n["TailscaleIPs"].as_array()?.iter().find_map(|i| i.as_str()?.parse::<std::net::IpAddr>().ok())?;
        Some(async move { (dns.as_str(), crate::tailnet::probe(std::net::SocketAddr::new(ip, port), Duration::from_secs(2)).await) })
    });
    let answers: std::collections::HashMap<&str, bool> = futures_util::future::join_all(knocks).await.into_iter().collect();
    // Two machines that trust by Tailscale ask each other on this port. One paired by code may keep it closed.
    for m in trusted.iter().filter(|m| trust && m["via"] == "tailscale") {
        if let (Some(name), Some(open)) = (m["name"].as_str(), m["tailnetName"].as_str().and_then(|dns| answers.get(dns))) {
            let (level, detail) = peer_port(*open, port);
            checks.push(check(&format!("trust port on {}", printable(name, 64)), level, detail, json!({"port": port, "open": open})));
        }
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let Some(after) = read().await else { return };
    for (name, dns) in &on_tailnet {
        let title = format!("tailscale to {name}");
        let Some(node) = tailnet_node(&after, dns) else {
            checks.push(check(&title, Level::Warn, "it is not in your Tailscale network now. It may have left, been renamed, or your policy hides it", json!({"tailnetName": dns})));
            continue;
        };
        let (level, detail) = reach_text(&reach(node));
        checks.push(check(&title, level, detail, json!({"tailnetName": dns, "direct": node["CurAddr"].as_str().is_some_and(|a| !a.is_empty()), "relay": node["Relay"], "online": node["Online"]})));
    }
}

fn peer_port(open: bool, port: u16) -> (Level, String) {
    if open {
        (Level::Ok, format!("TCP {port} answers"))
    } else {
        (Level::Warn, format!("nothing answers on TCP {port} there. machines.port must be the same on every machine, bridgey must run there with trust by Tailscale on, and your Tailscale policy must allow the port. Files still go to it while the two trust each other"))
    }
}

fn reach_text(r: &Reach) -> (Level, String) {
    match r {
        Reach::Direct => (Level::Ok, "direct".into()),
        Reach::Relayed(by) => (Level::Warn, format!("relayed through {by}, which is slower. The two machines cannot reach each other directly, usually because a firewall or router blocks UDP. Allow UDP 41641 to one of them. Bridgey also tries its own direct route")),
        Reach::Offline => (Level::Warn, "that machine is off, asleep, or not connected to Tailscale".into()),
        Reach::Expired => (Level::Warn, "its Tailscale sign-in has expired. Sign in to Tailscale again there".into()),
        Reach::Idle => (Level::Ok, "connected; Tailscale has not picked a path yet".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailscale_paths_in_plain_words() {
        let node = |v: Value| reach(&v);
        assert_eq!(node(json!({"Online": true, "Active": true, "CurAddr": "192.0.2.1:41641", "Relay": "blr"})), Reach::Direct);
        assert_eq!(node(json!({"Online": true, "Active": true, "CurAddr": "", "Relay": "blr"})), Reach::Relayed("blr".into()));
        assert_eq!(node(json!({"Online": true, "Active": false, "CurAddr": "", "Relay": "blr"})), Reach::Idle, "no traffic is not a relay");
        assert_eq!(node(json!({"Online": false, "Relay": "blr"})), Reach::Offline);
        assert_eq!(node(json!({"Online": false, "Expired": true})), Reach::Expired);
        let (level, text) = reach_text(&Reach::Relayed("blr".into()));
        assert!(level == Level::Warn && text.contains("blr") && text.contains("firewall"));
        let status = json!({"Peer": {"k": {"DNSName": "Mac.tail1.ts.net.", "Online": true}}});
        assert!(tailnet_node(&status, "mac.tail1.ts.net").is_some() && tailnet_node(&status, "").is_none());
    }

    #[test]
    fn tailscale_and_port_checks_say_why() {
        let gone = Net { error: Some("Tailscale is not running here".into()), ..Default::default() };
        assert!(tailscale_state(&gone, false, None).0 == Level::Ok, "not needed, so nothing is wrong");
        let (level, text) = tailscale_state(&gone, true, None);
        assert!(level == Level::Warn && text.contains("Start Tailscale"));
        let on = Net { account: Some("me@example.com".into()), ..Default::default() };
        assert!(tailscale_state(&on, true, Some(&json!({"Health": []}))).0 == Level::Ok);
        let (level, text) = tailscale_state(&on, true, Some(&json!({"Health": ["UDP is blocked"]})));
        assert!(level == Level::Warn && text.contains("Tailscale reports: UDP is blocked"));
        let (level, text) = peer_port(false, 42461);
        assert!(level == Level::Warn && text.contains("42461") && text.contains("the same on every machine"));
        assert!(peer_port(true, 42461).0 == Level::Ok);
        assert!(udp_port(42460, 42460).0 == Level::Ok && udp_port(0, 5000).0 == Level::Ok);
        let (level, text) = udp_port(42460, 5000);
        assert!(level == Level::Warn && text.contains("in use by another program"));
    }

    /// Another program on one of the two addresses answers a knock as well as Bridgey does.
    #[test]
    fn the_trust_port_must_be_bridgeys_on_every_address() {
        let (v4, v6) = ("100.64.0.1".parse().unwrap(), "fd7a:115c:a1e0::1".parse().unwrap());
        let both = [(v4, true), (v6, true)];
        assert!(trust_port(42461, &both, &json!({"ready": true, "error": null})).0 == Level::Ok);
        let (level, text) = trust_port(42461, &both, &json!({"ready": false, "error": "another program holds port 42461 on this machine's Tailscale address fd7a:115c:a1e0::1"}));
        assert!(level == Level::Fail && text.contains("another program holds port 42461") && text.contains("Close it"));
        let (level, text) = trust_port(42461, &[(v4, true), (v6, false)], &json!({"ready": false, "error": null}));
        assert!(level == Level::Fail && text.contains("fd7a:115c:a1e0::1") && !text.contains("100.64.0.1"));
        assert!(trust_port(42461, &both, &Value::Null).0 == Level::Warn, "an answer alone proves nothing");
    }

    #[test]
    fn http_dates() {
        assert_eq!(super::parse_http_date("Sat, 25 Oct 2025 13:46:40 GMT"), Some(1_761_400_000_000));
    }
}
