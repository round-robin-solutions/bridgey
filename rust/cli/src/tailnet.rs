//! Pairing over the tailnet (docs/mesh-and-codes.md, phase 2): Bridgey devices on the same Tailscale tailnet find and
//! pair with each other directly, without being on the same local network. Discovery reads `tailscale status --json`
//! (the local tailscaled), a name or address can be given by hand, and the pairing itself is the normal protocol 2 first
//! pairing over plain TCP to port 42458 (commitment, reveal, the code compared at both ends, Allow pairing on the
//! receiving side). Nothing here is trusted until that pairing completes.
//!
//! The second half answers one question for trust between the person's own machines (docs/cli-machines.md, "Trust"):
//! is the other end of this connection a machine of the same Tailscale account? [decide] holds every rule.

use serde_json::Value;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

/// The apps' TCP port, and the one `bridgey pair --allow` listens on.
pub const PORT: u16 = 42458;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct TailnetPeer {
    pub name: String,
    pub dns: String,
    pub ips: Vec<String>,
    pub os: String,
    pub online: bool,
}

/// Tailscale's address ranges: 100.64.0.0/10 and fd7a:115c:a1e0::/48. A connection from anywhere else is not a
/// tailnet device (loopback is allowed for tests on one host).
pub fn is_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (o[1] & 0xc0) == 64
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_tailnet(IpAddr::V4(v4));
            }
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// A source `bridgey pair --allow` takes: a tailnet address, or loopback in debug builds only (tests on one host).
pub fn accepted_source(ip: IpAddr) -> bool {
    let loopback = ip.is_loopback() || matches!(ip, IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()));
    is_tailnet(ip) || (cfg!(debug_assertions) && loopback)
}

/// Text from `tailscale status` (names chosen by other tailnet nodes), without control or escape characters.
fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control() && !crate::session::invisible(*c)).take(max).collect()
}

/// This device's own tailnet addresses (`Self.TailscaleIPs`), the only ones `bridgey pair --allow` listens on.
pub fn self_ips(json: &Value) -> Vec<IpAddr> {
    json["Self"]["TailscaleIPs"].as_array().into_iter().flatten().filter_map(|i| i.as_str()?.parse::<IpAddr>().ok()).filter(|ip| is_tailnet(*ip)).collect()
}

/// The peers in `tailscale status --json` (never this device), online first.
pub fn parse_status(json: &Value) -> Vec<TailnetPeer> {
    let mut peers: Vec<TailnetPeer> = json["Peer"]
        .as_object()
        .map(|m| {
            m.values()
                .filter_map(|p| {
                    let name = clean(p["HostName"].as_str()?, 64);
                    let ips: Vec<String> = p["TailscaleIPs"].as_array()?.iter().filter_map(|i| i.as_str()?.parse::<IpAddr>().ok().filter(|ip| is_tailnet(*ip)).map(|ip| ip.to_string())).collect();
                    if ips.is_empty() {
                        return None;
                    }
                    Some(TailnetPeer {
                        name,
                        dns: clean(p["DNSName"].as_str().unwrap_or("").trim_end_matches('.'), 253),
                        ips,
                        os: clean(p["OS"].as_str().unwrap_or(""), 32),
                        online: p["Online"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    peers.sort_by(|a, b| b.online.cmp(&a.online).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    peers
}

/// The peer a name means: its host name, its MagicDNS name, or the first label of it (case-insensitive). A name that
/// more than one peer answers to means none: a node that took another's name cannot be dialled by mistake.
pub fn find<'a>(peers: &'a [TailnetPeer], name: &str) -> Option<&'a TailnetPeer> {
    let wanted = name.trim().trim_end_matches('.').to_lowercase();
    let mut matches = peers.iter().filter(|p| {
        p.name.to_lowercase() == wanted || p.dns.to_lowercase() == wanted || p.dns.split('.').next().is_some_and(|first| first.to_lowercase() == wanted)
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// The full status (peers and this device's addresses), or why there is none.
pub fn status_json() -> Result<Value, String> {
    let bin = binary().ok_or("Tailscale is not installed here (no tailscale command)")?;
    let mut child = std::process::Command::new(bin)
        .args(["status", "--json"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    // A tailscale that hangs is stopped after 5 seconds; nothing waits on it forever.
    let mut stdout = child.stdout.take().ok_or("no output")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = std::io::Read::read_to_end(&mut std::io::Read::take(&mut stdout, 4 << 20), &mut bytes);
        bytes
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("tailscale did not answer within 5 seconds".into());
            }
        }
    };
    let bytes = reader.join().unwrap_or_default();
    if !status.success() {
        return Err("Tailscale is not running here".into());
    }
    let json: Value = serde_json::from_slice(&bytes).map_err(|_| "unreadable tailscale status")?;
    if json["BackendState"].as_str().is_some_and(|s| s != "Running") {
        return Err("Tailscale is not running here".into());
    }
    Ok(json)
}

/// The places Tailscale installs to come first and a relative PATH entry never counts: its answer decides who is
/// trusted, so a file called tailscale in some project's folder must not give it.
fn binary() -> Option<PathBuf> {
    let candidates = ["/Applications/Tailscale.app/Contents/MacOS/Tailscale", "/usr/bin/tailscale", "/usr/local/bin/tailscale", "/opt/homebrew/bin/tailscale"];
    let path = std::env::var_os("PATH").unwrap_or_default();
    candidates.iter().map(PathBuf::from).chain(std::env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join("tailscale"))).find(|p| p.is_file())
}

/// This device's tailnet peers, or an error saying why there are none (no Tailscale, not running).
pub fn status() -> Result<Vec<TailnetPeer>, String> {
    status_json().map(|json| parse_status(&json))
}

/// `host`, `host:port`, an address, or a tailnet name, to an address to dial (IPv4 first). Only tailnet addresses
/// (and loopback in debug builds): pairing over plain TCP to an address outside the tailnet is refused.
pub async fn resolve(target: &str) -> Result<SocketAddr, String> {
    let addr = resolve_any(target).await?;
    if accepted_source(addr.ip()) {
        Ok(addr)
    } else {
        Err(format!("{target} is not on your tailnet ({}); pair devices elsewhere with an invite (bridgey pair)", addr.ip()))
    }
}

async fn resolve_any(target: &str) -> Result<SocketAddr, String> {
    let target = target.trim();
    if let Ok(addr) = target.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(ip) = target.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, PORT));
    }
    let (host, port) = match target.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() && !h.contains(':') => (h, p.parse::<u16>().unwrap()),
        _ => (target, PORT),
    };
    if let Ok(Ok(peers)) = tokio::task::spawn_blocking(status).await {
        if let Some(peer) = find(&peers, host) {
            let ip = peer.ips.iter().filter_map(|i| i.parse::<IpAddr>().ok()).min_by_key(|ip| ip.is_ipv6()).ok_or("no address")?;
            return Ok(SocketAddr::new(ip, port));
        }
    }
    tokio::net::lookup_host((host, port)).await.map_err(|e| format!("{host}: {e}"))?.min_by_key(|a| a.is_ipv6()).ok_or_else(|| format!("{host}: no address"))
}

/// Whether something answers on Bridgey's port there (a short TCP connect, nothing sent).
pub async fn probe(addr: SocketAddr, timeout: Duration) -> bool {
    matches!(tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr)).await, Ok(Ok(_)))
}

// MARK: - Who is at the other end

/// The app capability a tailnet policy grants to let tagged machines trust each other (docs/cli-machines.md).
pub const CAPABILITY: &str = "roundrobin.in/cap/bridgey";

/// How long the local Tailscale has to answer. A later answer is never read.
const LOOKUP: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// A tailnet machine that passed [decide]: Tailscale's stable node ID, its MagicDNS name for display only, every address
/// of its own as the answer gives them, and this machine's own addresses at the time (both for the call back).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TailnetNode {
    pub id: String,
    pub name: String,
    pub addrs: Vec<IpAddr>,
    pub here: Vec<IpAddr>,
}

/// The systems the command runs on, as Tailscale writes them. A phone or a TV of the same account is no machine.
fn computer(os: &str) -> bool {
    matches!(os, "linux" | "macOS")
}

/// Why the other end of a connection is not trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoAnswer,
    Unreadable,
    NotRunning,
    NotTailnet,
    WrongAddress,
    ThisMachine,
    Shared,
    NotComputer,
    OtherAccount,
    TaggedThere,
    TaggedHere,
}

impl Refusal {
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::NoAnswer => "Tailscale on this machine did not say who it is",
            Refusal::Unreadable => "Tailscale's answer about it could not be read",
            Refusal::NotRunning => "Tailscale is not running or not signed in on this machine",
            Refusal::NotTailnet => "the connection does not run over Tailscale",
            Refusal::WrongAddress => "Tailscale's answer is about another address",
            Refusal::ThisMachine => "it is this machine",
            Refusal::Shared => "it is shared from another tailnet",
            Refusal::NotComputer => "Tailscale does not know it as a Mac or a Linux machine",
            Refusal::OtherAccount => "it is signed in to another Tailscale account",
            Refusal::TaggedThere => "it is a tagged machine and no rule in the tailnet policy names Bridgey for it. Pair it once with a code",
            Refusal::TaggedHere => "this machine is tagged and no rule in the tailnet policy names Bridgey for the other one. Pair them once with a code",
        }
    }
}

/// An address on the tailnet; loopback only in this crate's own tests, never in a build anyone runs.
pub fn machine_address(ip: IpAddr) -> bool {
    is_tailnet(ip) || (cfg!(test) && ip.is_loopback())
}

/// None when `Tags` is not a list of tags at all, which must not read as "no tags".
fn tagged(node: &Value) -> Option<bool> {
    match node.get("Tags") {
        None | Some(Value::Null) => Some(false),
        Some(Value::Array(tags)) => Some(!tags.is_empty()),
        Some(_) => None,
    }
}

/// Whether the other end of a connection is one of this person's own machines: the answers to `tailscale whois --json`
/// about `remote` and to `tailscale status --json` here, and the connection's own two addresses. The names in the
/// answers never count, and anything missing or odd refuses.
pub fn decide(whois: Option<&Value>, status: Option<&Value>, remote: IpAddr, local: IpAddr) -> Result<TailnetNode, Refusal> {
    let me = status.filter(|s| s["BackendState"] == "Running").map(|s| &s["Self"]).ok_or(Refusal::NotRunning)?;
    let my_id = me["ID"].as_str().filter(|i| !i.is_empty()).ok_or(Refusal::NotRunning)?;
    // Both ends must be tailnet addresses, and the near one must be ours. A 100.64/10 address reached over a carrier's
    // network instead of Tailscale has another near end.
    if !machine_address(remote) || !machine_ips(me).contains(&local) {
        return Err(Refusal::NotTailnet);
    }
    let whois = whois.ok_or(Refusal::NoAnswer)?;
    let node = &whois["Node"];
    let id = node["StableID"].as_str().filter(|i| !i.is_empty()).ok_or(Refusal::Unreadable)?;
    let addresses = node["Addresses"].as_array().ok_or(Refusal::Unreadable)?;
    let whole = |(ip, bits): (&str, &str)| ip.parse::<IpAddr>().ok().filter(|ip| bits == if ip.is_ipv4() { "32" } else { "128" });
    let addrs: Vec<IpAddr> = addresses.iter().filter_map(|a| whole(a.as_str()?.split_once('/')?)).filter(|ip| machine_address(*ip)).collect();
    if !addrs.contains(&remote) {
        return Err(Refusal::WrongAddress);
    }
    if id == my_id {
        return Err(Refusal::ThisMachine);
    }
    if node.get("Sharer").is_some_and(|s| !s.is_null()) {
        return Err(Refusal::Shared);
    }
    if !node["Hostinfo"]["OS"].as_str().is_some_and(computer) {
        return Err(Refusal::NotComputer);
    }
    let there = tagged(node).ok_or(Refusal::Unreadable)?;
    let here = tagged(me).ok_or(Refusal::Unreadable)?;
    if there || here {
        // A tagged machine has no account to compare. Only the tailnet policy can speak for it: the capability at the
        // top of the answer (what the caller may do here), never the node's own CapMap.
        let granted = whois["CapMap"][CAPABILITY].as_array().is_some_and(|rules| rules.iter().any(|r| r["trust"] == true));
        if !granted {
            return Err(if there { Refusal::TaggedThere } else { Refusal::TaggedHere });
        }
    } else {
        let mine = me["UserID"].as_u64().filter(|u| *u > 0).ok_or(Refusal::NotRunning)?;
        let theirs = node["User"].as_u64().filter(|u| *u > 0).ok_or(Refusal::Unreadable)?;
        if whois["UserProfile"]["ID"].as_u64() != Some(theirs) {
            return Err(Refusal::Unreadable);
        }
        if mine != theirs {
            return Err(Refusal::OtherAccount);
        }
    }
    Ok(TailnetNode { id: id.into(), name: clean(node["Name"].as_str().unwrap_or("").trim_end_matches('.'), 253), addrs, here: machine_ips(me) })
}

/// This machine's own tailnet addresses, from the `Self` of a status.
pub fn machine_ips(me: &Value) -> Vec<IpAddr> {
    me["TailscaleIPs"].as_array().into_iter().flatten().filter_map(|i| i.as_str()?.parse::<IpAddr>().ok()).filter(|ip| machine_address(*ip)).collect()
}

/// A machine on the tailnet that could be the person's own: the same account, or a tag (the policy decides those).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub id: String,
    pub name: String,
    pub dns: String,
    pub ips: Vec<IpAddr>,
    pub os: String,
    pub online: bool,
}

impl Seen {
    pub fn computer(&self) -> bool {
        computer(&self.os)
    }

    /// The name to show and to type: the first label of its MagicDNS name, else its host name.
    pub fn label(&self) -> &str {
        self.dns.split('.').next().filter(|l| !l.is_empty()).unwrap_or(&self.name)
    }
}

/// The machines in a full status that could be trusted. Other people's and shared machines are left out.
pub fn machines_in(status: &Value) -> Vec<Seen> {
    let me = &status["Self"];
    let own = me["UserID"].as_u64().filter(|u| *u > 0);
    let here = tagged(me).unwrap_or(false);
    let mut seen: Vec<Seen> = status["Peer"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|p| p["ShareeNode"] != true && (here || tagged(p) == Some(true) || (own.is_some() && p["UserID"].as_u64() == own)))
        .filter_map(|p| {
            let ips = machine_ips(p);
            Some(Seen {
                id: p["ID"].as_str().filter(|i| !i.is_empty())?.into(),
                name: clean(p["HostName"].as_str().unwrap_or(""), 64),
                dns: clean(p["DNSName"].as_str().unwrap_or("").trim_end_matches('.'), 253),
                os: clean(p["OS"].as_str().unwrap_or(""), 32),
                online: p["Online"] == true,
                ips: Some(ips).filter(|i| !i.is_empty())?,
            })
        })
        .collect();
    seen.sort_by_key(|s| (!s.online, s.label().to_lowercase()));
    seen
}

/// The name other machines on the tailnet find this one by: the first label of its MagicDNS name, else its host name.
pub fn own_label(status: &Value) -> Option<String> {
    let me = &status["Self"];
    [me["DNSName"].as_str().and_then(|n| n.split('.').next()), me["HostName"].as_str()].into_iter().flatten().map(|n| clean(n, 64)).find(|n| !n.is_empty())
}

/// The stable ID of the node with this address, whoever it belongs to.
pub fn node_at(status: &Value, ip: IpAddr) -> Option<String> {
    let has = |p: &Value| p["TailscaleIPs"].as_array().is_some_and(|l| l.iter().any(|i| i.as_str().and_then(|i| i.parse().ok()) == Some(ip)));
    status["Peer"].as_object()?.values().find(|p| has(p))?["ID"].as_str().filter(|i| !i.is_empty()).map(str::to_string)
}

/// The machine a name or address means. A MagicDNS name (one per tailnet) comes before a host name, which its owner
/// picks; a name two machines answer to means neither.
pub fn find_seen<'a>(seen: &'a [Seen], query: &str) -> Option<&'a Seen> {
    let q = query.trim().trim_end_matches('.').to_lowercase();
    let one = |matches: &dyn Fn(&Seen) -> bool| {
        let mut found = seen.iter().filter(|s| matches(s));
        let first = found.next()?;
        found.next().is_none().then_some(first)
    };
    if q.is_empty() {
        return None;
    }
    if let Ok(ip) = q.parse::<IpAddr>() {
        return one(&|s| s.ips.contains(&ip));
    }
    let by_dns = |s: &Seen| s.dns.to_lowercase() == q || (!s.dns.is_empty() && s.label().to_lowercase() == q);
    if seen.iter().any(by_dns) {
        return one(&by_dns);
    }
    one(&|s| s.name.to_lowercase() == q)
}

/// The local Tailscale, asked with its own command. Tests put their answers here: the field exists only in a test build,
/// so no release or debug binary has a way to be told what Tailscale said.
#[derive(Clone, Default)]
pub struct Tailscale {
    #[cfg(test)]
    pub fake: Option<std::sync::Arc<Fake>>,
}

#[cfg(test)]
#[derive(Default)]
pub struct Fake {
    pub status: std::sync::Mutex<Value>,
    /// Answers to whois in order; the last one stays.
    pub whois: std::sync::Mutex<Vec<Value>>,
    pub delay: Duration,
    pub asked: std::sync::atomic::AtomicUsize,
    /// Two installs on one loopback address cannot share a port as two machines do: the other one's.
    pub their_port: std::sync::Mutex<Option<u16>>,
}

impl Tailscale {
    async fn ask(&self, args: &[&str]) -> Result<Value, String> {
        let late = |_| "tailscale did not answer in time".to_string();
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            let answer = async {
                tokio::time::sleep(fake.delay).await;
                if args[0] == "status" {
                    return fake.status.lock().unwrap().clone();
                }
                fake.asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let mut answers = fake.whois.lock().unwrap();
                if answers.len() > 1 { answers.remove(0) } else { answers.first().cloned().unwrap_or(Value::Null) }
            };
            let v = tokio::time::timeout(LOOKUP, answer).await.map_err(late)?;
            return if v.is_null() { Err("no answer".into()) } else { Ok(v) };
        }
        let bin = binary().ok_or("Tailscale is not installed here (no tailscale command)")?;
        let mut child = tokio::process::Command::new(bin)
            .args(args)
            // The Mac app's binary is also its command; this says which is meant when no terminal is there.
            .env("TAILSCALE_BE_CLI", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| e.to_string())?;
        let stdout = child.stdout.take().ok_or("no output")?;
        let answer = async {
            let mut bytes = Vec::new();
            tokio::io::AsyncReadExt::read_to_end(&mut tokio::io::AsyncReadExt::take(stdout, 8 << 20), &mut bytes).await.map_err(|e| e.to_string())?;
            if !child.wait().await.map_err(|e| e.to_string())?.success() {
                return Err("Tailscale is not running here, or does not know that address".to_string());
            }
            serde_json::from_slice(&bytes).map_err(|_| "unreadable answer from tailscale".to_string())
        };
        tokio::time::timeout(LOOKUP, answer).await.map_err(late)?
    }

    /// This machine alone.
    pub async fn status(&self) -> Result<Value, String> {
        Self::running(self.ask(&["status", "--json", "--peers=false"]).await?)
    }

    /// This machine and every peer.
    pub async fn status_full(&self) -> Result<Value, String> {
        Self::running(self.ask(&["status", "--json"]).await?)
    }

    fn running(status: Value) -> Result<Value, String> {
        if status["BackendState"] == "Running" { Ok(status) } else { Err("Tailscale is not running here".into()) }
    }

    /// Asks who is at the other end of a connection and decides. No answer, a late one or an odd one refuses.
    pub async fn check(&self, remote: SocketAddr, local: SocketAddr) -> Result<TailnetNode, Refusal> {
        let (remote, local) = (SocketAddr::new(remote.ip().to_canonical(), remote.port()), local.ip().to_canonical());
        if !machine_address(remote.ip()) {
            return Err(Refusal::NotTailnet);
        }
        let asked = remote.to_string();
        let (status, whois) = tokio::join!(self.status(), async { self.ask(&["whois", "--json", &asked]).await });
        decide(whois.ok().as_ref(), status.ok().as_ref(), remote.ip(), local)
    }

    /// The port the other machine listens on: this machine's own setting, never one the other names.
    pub fn their_port(&self, own: u16) -> u16 {
        #[cfg(test)]
        if let Some(port) = self.fake.as_ref().and_then(|f| *f.their_port.lock().unwrap()) {
            return port;
        }
        own
    }

    /// The tailnet addresses on this machine's interfaces now: cheap, so the listener can watch for a change and ask
    /// Tailscale only then.
    pub fn interface_ips(&self, node: &bridgey_connect::node::Node) -> Vec<IpAddr> {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return machine_ips(&fake.status.lock().unwrap()["Self"]);
        }
        node.addresses()["addrs"].as_array().into_iter().flatten().filter_map(|a| a["a"].as_str()?.parse().ok()).filter(|ip| is_tailnet(*ip)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tailnet_ranges() {
        assert!(is_tailnet("100.77.183.42".parse().unwrap()));
        assert!(is_tailnet("100.64.0.1".parse().unwrap()));
        assert!(is_tailnet("100.127.255.254".parse().unwrap()));
        assert!(!is_tailnet("100.128.0.1".parse().unwrap()));
        assert!(!is_tailnet("100.63.255.255".parse().unwrap()));
        assert!(!is_tailnet("192.168.1.10".parse().unwrap()));
        assert!(is_tailnet("fd7a:115c:a1e0::9833:b72b".parse().unwrap()));
        assert!(!is_tailnet("fd7a:115c:a1e1::1".parse().unwrap()));
        assert!(is_tailnet("::ffff:100.77.183.42".parse().unwrap()));
        assert_eq!(accepted_source("127.0.0.1".parse().unwrap()), cfg!(debug_assertions), "loopback only in debug builds");
        assert!(!accepted_source("203.0.113.9".parse().unwrap()));
    }

    #[test]
    fn status_peers_and_names() {
        let status = json!({"BackendState": "Running", "Self": {"HostName": "contabo-europe", "TailscaleIPs": ["100.121.85.33"]}, "Peer": {
            "a": {"HostName": "personal", "DNSName": "personal.tail1234.ts.net.", "TailscaleIPs": ["100.77.183.42", "fd7a:115c:a1e0::9833:b72b"], "OS": "macOS", "Online": true},
            "b": {"HostName": "OnePlus 11 5G", "DNSName": "oneplus-11-5g.tail1234.ts.net.", "TailscaleIPs": ["100.80.1.2"], "OS": "android", "Online": false},
            "c": {"HostName": "odd", "TailscaleIPs": ["8.8.8.8"], "Online": true},
            "d": {"HostName": "work\u{7}", "DNSName": "work.tail1234.ts.net.", "TailscaleIPs": ["100.90.0.3"], "OS": "mac\u{1b}]52;c;aGk=\u{7}OS", "Online": true},
            "e": {"HostName": "twin", "DNSName": "twin-a.tail1234.ts.net.", "TailscaleIPs": ["100.90.0.4"], "OS": "linux", "Online": true},
            "f": {"HostName": "twin", "DNSName": "twin-b.tail1234.ts.net.", "TailscaleIPs": ["100.90.0.5"], "OS": "linux", "Online": true}
        }});
        let peers = parse_status(&status);
        assert_eq!(peers.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["personal", "twin", "twin", "work", "OnePlus 11 5G"], "online first, no self, no outside address, no control characters");
        assert!(peers.iter().all(|p| !p.os.contains('\u{1b}') && !p.os.contains('\u{7}')), "no escape sequences from another node's OS string");
        assert!(find(&peers, "twin").is_none(), "a name two peers answer to dials neither");
        assert_eq!(find(&peers, "twin-a").unwrap().ips[0], "100.90.0.4");
        assert_eq!(self_ips(&status), vec!["100.121.85.33".parse::<IpAddr>().unwrap()]);
        assert_eq!(find(&peers, "Personal").unwrap().ips[0], "100.77.183.42");
        assert_eq!(find(&peers, "personal.tail1234.ts.net").unwrap().name, "personal");
        assert_eq!(find(&peers, "oneplus-11-5g").unwrap().os, "android");
        assert!(find(&peers, "contabo-europe").is_none());
    }

    const HERE: &str = "100.64.0.1";
    const THERE: &str = "100.64.0.2";

    fn me() -> Value {
        json!({"BackendState": "Running", "Self": {"ID": "nodeHere", "UserID": 11, "TailscaleIPs": [HERE, "fd7a:115c:a1e0::1"]}})
    }

    fn them() -> Value {
        json!({
            "Node": {"ID": 2, "StableID": "nodeThere", "Name": "there.example.ts.net.", "User": 11, "Addresses": ["100.64.0.2/32", "fd7a:115c:a1e0::2/128"], "Hostinfo": {"OS": "linux"}},
            "UserProfile": {"ID": 11, "LoginName": "someone@example.com"},
            "CapMap": null
        })
    }

    fn verdict(whois: &Value, status: &Value) -> Result<TailnetNode, Refusal> {
        decide(Some(whois), Some(status), THERE.parse().unwrap(), HERE.parse().unwrap())
    }

    /// `them()` or `me()` with one field changed.
    fn with(mut v: Value, pointer: &str, value: Value) -> Value {
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        v.pointer_mut(parent).unwrap()[key] = value;
        v
    }

    #[test]
    fn the_same_account_on_an_untagged_machine_is_accepted() {
        let ips = |l: [&str; 2]| l.iter().map(|i| i.parse().unwrap()).collect::<Vec<IpAddr>>();
        let node = TailnetNode { id: "nodeThere".into(), name: "there.example.ts.net".into(), addrs: ips([THERE, "fd7a:115c:a1e0::2"]), here: ips([HERE, "fd7a:115c:a1e0::1"]) };
        assert_eq!(verdict(&them(), &me()), Ok(node), "with every address of both, for the call back");
        let v6 = decide(Some(&them()), Some(&me()), "fd7a:115c:a1e0::2".parse().unwrap(), "fd7a:115c:a1e0::1".parse().unwrap());
        assert_eq!(v6.unwrap().id, "nodeThere");
        // A newer Tailscale may send an empty list where it sent nothing.
        assert!(verdict(&with(them(), "/Node/Tags", json!([])), &with(me(), "/Self/Tags", json!(null))).is_ok());
    }

    #[test]
    fn another_account_a_shared_machine_and_this_machine_are_refused() {
        let other = with(with(them(), "/Node/User", json!(12)), "/UserProfile/ID", json!(12));
        assert_eq!(verdict(&other, &me()), Err(Refusal::OtherAccount));
        // The policy rule speaks for tagged machines only: it never makes another person's machine this person's own.
        assert_eq!(verdict(&with(other, "/CapMap", json!({CAPABILITY: [{"trust": true}]})), &me()), Err(Refusal::OtherAccount));
        assert_eq!(verdict(&with(them(), "/Node/Sharer", json!(12)), &me()), Err(Refusal::Shared));
        let shared_and_granted = with(with(with(them(), "/Node/Sharer", json!(12)), "/Node/Tags", json!(["tag:x"])), "/CapMap", json!({CAPABILITY: [{"trust": true}]}));
        assert_eq!(verdict(&shared_and_granted, &me()), Err(Refusal::Shared));
        assert_eq!(verdict(&with(them(), "/Node/StableID", json!("nodeHere")), &me()), Err(Refusal::ThisMachine));
    }

    #[test]
    fn only_a_mac_or_a_linux_machine_is_a_machine() {
        assert!(verdict(&with(them(), "/Node/Hostinfo/OS", json!("macOS")), &me()).is_ok());
        let granted = with(with(them(), "/Node/Tags", json!(["tag:x"])), "/CapMap", json!({CAPABILITY: [{"trust": true}]}));
        for node in [them(), granted] {
            for os in [json!("android"), json!("iOS"), json!("tvOS"), json!("windows"), json!("Linux"), json!(""), json!(null), json!(["linux"])] {
                assert_eq!(verdict(&with(node.clone(), "/Node/Hostinfo/OS", os.clone()), &me()), Err(Refusal::NotComputer), "{os}");
            }
            assert_eq!(verdict(&with(node, "/Node/Hostinfo", json!(null)), &me()), Err(Refusal::NotComputer));
        }
    }

    #[test]
    fn a_tagged_machine_needs_the_policy_rule() {
        let tagged = with(them(), "/Node/Tags", json!(["tag:server"]));
        assert_eq!(verdict(&tagged, &me()), Err(Refusal::TaggedThere), "even with the same user number");
        let rule = |r: Value| with(tagged.clone(), "/CapMap", json!({CAPABILITY: r}));
        assert!(verdict(&rule(json!([{"other": 1}, {"trust": true}])), &me()).is_ok());
        for bad in [json!([]), json!([{}]), json!(null), json!([{"trust": false}]), json!([{"trust": "true"}]), json!([{"trust": 1}]), json!({"trust": true}), json!([true])] {
            assert_eq!(verdict(&rule(bad.clone()), &me()), Err(Refusal::TaggedThere), "{bad}");
        }
        assert_eq!(verdict(&with(tagged.clone(), "/CapMap", json!({"example.com/cap/other": [{"trust": true}]})), &me()), Err(Refusal::TaggedThere));
        // The node's own capabilities are not the caller's.
        assert_eq!(verdict(&with(tagged, "/Node/CapMap", json!({CAPABILITY: [{"trust": true}]})), &me()), Err(Refusal::TaggedThere));
    }

    #[test]
    fn a_tag_on_this_machine_needs_the_rule_too() {
        let here = with(me(), "/Self/Tags", json!(["tag:server"]));
        assert_eq!(verdict(&them(), &here), Err(Refusal::TaggedHere));
        assert!(verdict(&with(them(), "/CapMap", json!({CAPABILITY: [{"trust": true}]})), &here).is_ok());
    }

    #[test]
    fn a_missing_or_odd_answer_is_refused() {
        let (there, here): (IpAddr, IpAddr) = (THERE.parse().unwrap(), HERE.parse().unwrap());
        assert_eq!(decide(None, Some(&me()), there, here), Err(Refusal::NoAnswer));
        assert_eq!(decide(Some(&them()), None, there, here), Err(Refusal::NotRunning));
        assert_eq!(verdict(&them(), &with(me(), "/BackendState", json!("NeedsLogin"))), Err(Refusal::NotRunning));
        assert_eq!(verdict(&them(), &with(me(), "/Self/UserID", json!(0))), Err(Refusal::NotRunning));
        assert_eq!(verdict(&them(), &with(me(), "/Self/ID", json!(""))), Err(Refusal::NotRunning));
        // Two missing users must not count as equal.
        assert_eq!(verdict(&with(them(), "/Node/User", json!(null)), &with(me(), "/Self/UserID", json!(null))), Err(Refusal::NotRunning));
        for (field, value) in [
            ("/Node/User", json!(null)),
            ("/Node/User", json!("11")),
            ("/Node/User", json!(0)),
            ("/Node/StableID", json!(null)),
            ("/Node/StableID", json!("")),
            ("/Node/Addresses", json!(null)),
            ("/Node/Tags", json!("tag:server")),
            ("/UserProfile/ID", json!(12)),
        ] {
            assert_eq!(verdict(&with(them(), field, value.clone()), &me()), Err(Refusal::Unreadable), "{field} {value}");
        }
        for whole in [json!({}), json!([]), json!("ok"), json!(null)] {
            assert_eq!(verdict(&whole, &me()), Err(Refusal::Unreadable));
        }
    }

    #[test]
    fn the_connection_itself_must_run_over_tailscale() {
        let at = |remote: &str, local: &str| decide(Some(&them()), Some(&me()), remote.parse().unwrap(), local.parse().unwrap());
        assert_eq!(at("192.168.1.5", HERE), Err(Refusal::NotTailnet));
        // The right address reached some other way: the near end is not this machine's tailnet address.
        assert_eq!(at(THERE, "192.168.1.4"), Err(Refusal::NotTailnet));
        assert_eq!(at(THERE, "100.64.0.9"), Err(Refusal::NotTailnet));
        // An answer about another node, or a node that only routes for the address.
        assert_eq!(at("100.64.0.3", HERE), Err(Refusal::WrongAddress));
        assert_eq!(verdict(&with(them(), "/Node/Addresses", json!(["100.64.0.0/24"])), &me()), Err(Refusal::WrongAddress));
    }

    #[tokio::test]
    async fn a_late_answer_is_never_used() {
        let status = with(me(), "/Self/TailscaleIPs", json!([HERE]));
        let fake = |delay| Tailscale { fake: Some(std::sync::Arc::new(Fake { status: std::sync::Mutex::new(status.clone()), whois: std::sync::Mutex::new(vec![them()]), delay, ..Default::default() })) };
        let (there, here) = (SocketAddr::new(THERE.parse().unwrap(), 5), SocketAddr::new(HERE.parse().unwrap(), 6));
        assert!(fake(Duration::ZERO).check(there, here).await.is_ok());
        assert!(fake(LOOKUP + Duration::from_millis(500)).check(there, here).await.is_err());
    }

    #[test]
    fn listed_machines_are_the_persons_own_and_names_mean_one() {
        let peer = |id: &str, host: &str, dns: &str, ip: &str, user: u64| json!({"ID": id, "HostName": host, "DNSName": dns, "TailscaleIPs": [ip], "UserID": user, "OS": "linux", "Online": true});
        let mut status = me();
        status["Peer"] = json!({
            "a": peer("n1", "desk", "desk.example.ts.net.", "100.64.0.2", 11),
            // Takes the first one's host name; Tailscale gives it another MagicDNS name.
            "b": peer("n2", "desk", "desk-1.example.ts.net.", "100.64.0.3", 11),
            "c": peer("n3", "theirs", "theirs.example.ts.net.", "100.64.0.4", 12),
            "d": peer("n4", "twin", "", "100.64.0.5", 11),
            "e": peer("n5", "twin", "", "100.64.0.6", 11),
            "f": {"ID": "n6", "HostName": "srv", "DNSName": "srv.example.ts.net.", "TailscaleIPs": ["100.64.0.7"], "UserID": 99, "Tags": ["tag:server"], "OS": "linux"},
        });
        let seen = machines_in(&status);
        assert!(seen.iter().all(|s| s.id != "n3"), "another person's machine is never listed");
        assert!(seen.iter().any(|s| s.id == "n6"));
        assert_eq!(node_at(&status, "100.64.0.4".parse().unwrap()).as_deref(), Some("n3"));
        assert_eq!(node_at(&status, "100.64.0.99".parse().unwrap()), None);
        assert_eq!(find_seen(&seen, "Desk").unwrap().id, "n1");
        assert_eq!(find_seen(&seen, "desk-1.example.ts.net").unwrap().id, "n2");
        assert_eq!(find_seen(&seen, "100.64.0.3").unwrap().id, "n2");
        assert!(find_seen(&seen, "twin").is_none() && find_seen(&seen, "theirs").is_none() && find_seen(&seen, "").is_none());
    }
}
