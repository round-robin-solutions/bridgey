//! Whose device is at the other end of a Tailscale connection, by the answers of the Tailscale on this computer
//! (docs/cli-machines.md "Trust", docs/protocol.md "Continue with Tailscale"). [decide] holds every rule, once, for the
//! `bridgey` command and for the apps. It reads answers and asks nobody: the callers run Tailscale.

use crate::account::entry::Platform;
use crate::text::clean;
use serde_json::{json, Value};
use std::net::IpAddr;
use std::path::PathBuf;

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

/// The app capability a tailnet policy grants to let tagged machines trust each other (docs/cli-machines.md).
pub const CAPABILITY: &str = "roundrobin.in/cap/bridgey";

/// A tailnet machine that passed [decide]: Tailscale's stable node ID, its MagicDNS name for display only, every address
/// of its own as the answer gives them, and this machine's own addresses at the time (both for the call back).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TailnetNode {
    pub id: String,
    pub name: String,
    pub addrs: Vec<IpAddr>,
    pub here: Vec<IpAddr>,
}

/// The systems the `bridgey` command runs on, as Tailscale writes them. A phone or a TV of the same account is no machine.
pub fn computer(os: &str) -> bool {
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
    /// Not the kind of device it says it is.
    OtherSystem,
}

/// Who counts as the same person's device. Everything else about the check is the same for both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// The `bridgey` command: a Mac or a Linux machine, and a tagged one if the tailnet policy names Bridgey for it.
    Machine,
    /// The apps, and only after a person compared the code: any kind of device that runs Bridgey, never a tagged one.
    Person(Platform),
}

impl Rule {
    fn system(self, os: Option<&str>) -> Result<(), Refusal> {
        let ok = match self {
            Rule::Machine => return os.is_some_and(computer).then_some(()).ok_or(Refusal::NotComputer),
            Rule::Person(Platform::Android) => os == Some("android"),
            Rule::Person(Platform::Ios) => os == Some("iOS"),
            Rule::Person(Platform::Macos) => os == Some("macOS"),
            Rule::Person(Platform::Windows) => os == Some("windows"),
            Rule::Person(Platform::Linux) => os == Some("linux"),
        };
        ok.then_some(()).ok_or(Refusal::OtherSystem)
    }
}

impl Refusal {
    /// For the apps, which have their own words for it.
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::NoAnswer => "no_answer",
            Refusal::Unreadable => "unreadable",
            Refusal::NotRunning => "not_running",
            Refusal::NotTailnet => "not_tailnet",
            Refusal::WrongAddress => "wrong_address",
            Refusal::ThisMachine => "this_machine",
            Refusal::Shared => "shared",
            Refusal::NotComputer => "not_computer",
            Refusal::OtherAccount => "other_account",
            Refusal::TaggedThere => "tagged_there",
            Refusal::TaggedHere => "tagged_here",
            Refusal::OtherSystem => "other_system",
        }
    }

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
            Refusal::OtherSystem => "Tailscale knows it as another kind of device than it says it is",
        }
    }
}

/// None when `Tags` is not a list of tags at all, which must not read as "no tags".
pub fn tagged(node: &Value) -> Option<bool> {
    match node.get("Tags") {
        None | Some(Value::Null) => Some(false),
        Some(Value::Array(tags)) => Some(!tags.is_empty()),
        Some(_) => None,
    }
}

/// Whether the other end of a connection is one of this person's own machines: the answers to `tailscale whois --json`
/// about `remote` and to `tailscale status --json` here, and the connection's own two addresses. The names in the
/// answers never count, and anything missing or odd refuses.
///
/// `on_tailnet` is [is_tailnet] everywhere but in the command's own tests, which run on loopback.
pub fn decide(rule: Rule, whois: Option<&Value>, status: Option<&Value>, remote: IpAddr, local: IpAddr, on_tailnet: fn(IpAddr) -> bool) -> Result<TailnetNode, Refusal> {
    let me = status.filter(|s| s["BackendState"] == "Running").map(|s| &s["Self"]).ok_or(Refusal::NotRunning)?;
    let my_id = me["ID"].as_str().filter(|i| !i.is_empty()).ok_or(Refusal::NotRunning)?;
    // Both ends must be tailnet addresses, and the near one must be ours. A 100.64/10 address reached over a carrier's
    // network instead of Tailscale has another near end.
    if !on_tailnet(remote) || !own_ips(me, on_tailnet).contains(&local) {
        return Err(Refusal::NotTailnet);
    }
    let whois = whois.ok_or(Refusal::NoAnswer)?;
    let node = &whois["Node"];
    let id = node["StableID"].as_str().filter(|i| !i.is_empty()).ok_or(Refusal::Unreadable)?;
    let addresses = node["Addresses"].as_array().ok_or(Refusal::Unreadable)?;
    let whole = |(ip, bits): (&str, &str)| ip.parse::<IpAddr>().ok().filter(|ip| bits == if ip.is_ipv4() { "32" } else { "128" });
    let addrs: Vec<IpAddr> = addresses.iter().filter_map(|a| whole(a.as_str()?.split_once('/')?)).filter(|ip| on_tailnet(*ip)).collect();
    if !addrs.contains(&remote) {
        return Err(Refusal::WrongAddress);
    }
    if id == my_id {
        return Err(Refusal::ThisMachine);
    }
    if node.get("Sharer").is_some_and(|s| !s.is_null()) {
        return Err(Refusal::Shared);
    }
    rule.system(node["Hostinfo"]["OS"].as_str())?;
    let there = tagged(node).ok_or(Refusal::Unreadable)?;
    let here = tagged(me).ok_or(Refusal::Unreadable)?;
    if there || here {
        // A tagged machine has no account to compare. Only the tailnet policy can speak for it: the capability at the
        // top of the answer (what the caller may do here), never the node's own CapMap.
        let granted = whois["CapMap"][CAPABILITY].as_array().is_some_and(|rules| rules.iter().any(|r| r["trust"] == true));
        if !granted || rule != Rule::Machine {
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
    Ok(TailnetNode { id: id.into(), name: clean(node["Name"].as_str().unwrap_or("").trim_end_matches('.'), 253), addrs, here: own_ips(me, on_tailnet) })
}

/// This machine's own tailnet addresses, from the `Self` of a status.
pub fn own_ips(me: &Value, on_tailnet: fn(IpAddr) -> bool) -> Vec<IpAddr> {
    me["TailscaleIPs"].as_array().into_iter().flatten().filter_map(|i| i.as_str()?.parse::<IpAddr>().ok()).filter(|ip| on_tailnet(*ip)).collect()
}

/// The places Tailscale installs to come first and a relative PATH entry never counts: its answer decides who is
/// trusted, so a file called tailscale in some project's folder must not give it.
pub fn binary() -> Option<PathBuf> {
    let candidates = ["/Applications/Tailscale.app/Contents/MacOS/Tailscale", "/usr/bin/tailscale", "/usr/local/bin/tailscale", "/opt/homebrew/bin/tailscale", r"C:\Program Files\Tailscale\tailscale.exe"];
    let name = if cfg!(windows) { "tailscale.exe" } else { "tailscale" };
    let path = std::env::var_os("PATH").unwrap_or_default();
    candidates.iter().map(PathBuf::from).chain(std::env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join(name))).find(|p| p.is_file())
}

/// The person's own devices in a full `tailscale status --json`, that are on now: name, system and addresses. Nobody else's,
/// none shared with them and no tagged one. Only a place to look: being here trusts nothing.
pub fn own_devices(status: &Value) -> Vec<(String, String, Vec<IpAddr>)> {
    let Some(me) = status["Self"]["UserID"].as_u64().filter(|u| *u > 0 && status["BackendState"] == "Running") else { return vec![] };
    let mut found: Vec<_> = status["Peer"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|p| p["UserID"].as_u64() == Some(me) && p["Online"] == true && p["ShareeNode"] != true && tagged(p) == Some(false))
        .map(|p| (clean(p["HostName"].as_str().unwrap_or(""), 64), clean(p["OS"].as_str().unwrap_or(""), 32), own_ips(p, is_tailnet)))
        .filter(|(_, _, ips)| !ips.is_empty())
        .collect();
    found.sort();
    found
}

/// The apps' question: the answers of `tailscale whois --json <remote>` and `tailscale status --json --peers=false`, the
/// connection's two addresses, and the kind of device the other end says it is.
pub fn same_person(whois: Option<&Value>, status: Option<&Value>, remote: IpAddr, local: IpAddr, platform: Platform) -> Result<TailnetNode, Refusal> {
    decide(Rule::Person(platform), whois, status, remote.to_canonical(), local.to_canonical(), is_tailnet)
}

/// `{"c":"tailscale.check",...}` for the Mac; `None` for any other command.
pub fn command(call: &Value) -> Option<Value> {
    if call["c"] != "tailscale.check" {
        return None;
    }
    let ip = |key: &str| call[key].as_str().and_then(|a| a.parse::<IpAddr>().ok());
    let answer = |key: &str| Some(&call[key]).filter(|v| v.is_object());
    let (Some(remote), Some(local), Some(platform)) = (ip("remote"), ip("local"), call["platform"].as_str().and_then(Platform::read)) else {
        return Some(json!({"ok": false, "error": "invalid"}));
    };
    Some(match same_person(answer("whois"), answer("status"), remote, local, platform) {
        Ok(node) => json!({"ok": true, "name": node.name}),
        Err(e) => json!({"ok": false, "error": e.as_str(), "reason": e.reason()}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Value {
        json!({"BackendState": "Running", "Self": {"ID": "nodeHere", "UserID": 11, "TailscaleIPs": ["100.64.0.1"]}})
    }

    fn them(os: &str) -> Value {
        json!({
            "Node": {"StableID": "nodeThere", "Name": "there.example.ts.net.", "User": 11, "Addresses": ["100.64.0.2/32"], "Hostinfo": {"OS": os}},
            "UserProfile": {"ID": 11},
        })
    }

    fn check(whois: &Value, status: &Value, platform: Platform) -> Result<TailnetNode, Refusal> {
        same_person(Some(whois), Some(status), "100.64.0.2".parse().unwrap(), "100.64.0.1".parse().unwrap(), platform)
    }

    /// The rules both share are tested where they came from (rust/cli/src/tailnet.rs). These are the apps' own.
    #[test]
    fn every_kind_of_device_that_runs_bridgey_and_only_as_itself() {
        for (os, platform) in [("android", Platform::Android), ("iOS", Platform::Ios), ("macOS", Platform::Macos), ("windows", Platform::Windows), ("linux", Platform::Linux)] {
            assert!(check(&them(os), &me(), platform).is_ok(), "{os}");
            for other in Platform::ALL.into_iter().filter(|p| *p != platform) {
                assert_eq!(check(&them(os), &me(), other), Err(Refusal::OtherSystem), "{os} as {other:?}");
            }
        }
        assert_eq!(check(&them("tvOS"), &me(), Platform::Ios), Err(Refusal::OtherSystem));
    }

    #[test]
    fn a_tagged_shared_or_foreign_device_is_never_the_same_person() {
        let mut tagged = them("linux");
        tagged["Node"]["Tags"] = json!(["tag:server"]);
        // The policy rule that lets tagged machines trust each other is the command's alone.
        tagged["CapMap"] = json!({CAPABILITY: [{"trust": true}]});
        assert_eq!(check(&tagged, &me(), Platform::Linux), Err(Refusal::TaggedThere));
        let mut here = me();
        here["Self"]["Tags"] = json!(["tag:server"]);
        assert_eq!(check(&them("linux"), &here, Platform::Linux), Err(Refusal::TaggedHere));
        let mut shared = them("macOS");
        shared["Node"]["Sharer"] = json!(12);
        assert_eq!(check(&shared, &me(), Platform::Macos), Err(Refusal::Shared));
        let mut other = them("android");
        (other["Node"]["User"], other["UserProfile"]["ID"]) = (json!(12), json!(12));
        assert_eq!(check(&other, &me(), Platform::Android), Err(Refusal::OtherAccount));
        // Loopback is no tailnet address here, in tests or out of them.
        assert_eq!(same_person(Some(&them("linux")), Some(&me()), "127.0.0.1".parse().unwrap(), "127.0.0.1".parse().unwrap(), Platform::Linux), Err(Refusal::NotTailnet));
    }

    #[test]
    fn the_macs_command_reads_the_same() {
        let call = |remote: &str| command(&json!({"c": "tailscale.check", "status": me(), "whois": them("android"), "remote": remote, "local": "100.64.0.1", "platform": "android"})).unwrap();
        assert_eq!(call("100.64.0.2"), json!({"ok": true, "name": "there.example.ts.net"}));
        assert_eq!(call("100.64.0.3")["error"], "wrong_address");
        assert_eq!(call("there")["error"], "invalid");
        assert!(command(&json!({"c": "peers"})).is_none());
    }
}
