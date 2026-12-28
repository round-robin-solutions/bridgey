//! `bridgey setup`: name the machine, start the background process, and trust your other machines
//! (docs/cli-machines.md, "Setup"). Package C.
//!
//! Each question is asked once, on the terminal itself. An answer that is already in config.toml is not asked for
//! again, so a second run changes only what its options say. Without a terminal, or with `--json`, nothing is asked:
//! what no option answers stays as it is, and `--yes` never answers the Tailscale question.

use crate::config::Config;
use crate::errors::CliError;
use crate::machine_cli::{access_text, half_text, table};
use crate::session::printable;
use crate::{client, service, Ctx};
use serde_json::{json, Value};
use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

/// The port the route race listens on, so machines behind a firewall can open one port (42458 belongs to the apps).
const UDP_PORT: &str = "42460";

#[derive(clap::Args)]
pub struct SetupArgs {
    /// What your other machines call this one
    #[arg(long)]
    name: Option<String>,
    /// Let machines signed in to your Tailscale account ask to be trusted, without a code. You still say yes to each
    #[arg(long, value_name = "yes|no", value_parser = ["yes", "no"])]
    trust_tailscale: Option<String>,
    /// Set up without asking. It never says yes to Tailscale: that needs --trust-tailscale yes
    #[arg(long)]
    yes: bool,
}

/// What Tailscale says about this machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Net {
    /// Why there is none, when it is not running.
    pub error: Option<String>,
    pub account: Option<String>,
    /// A tagged machine has no account of its own in Tailscale.
    pub tagged: bool,
}

impl Net {
    pub fn read(status: Result<Value, String>) -> Net {
        match status {
            Err(e) => Net { error: Some(e), ..Default::default() },
            Ok(j) => {
                let me = &j["Self"];
                let tagged = me["Tags"].as_array().is_some_and(|t| !t.is_empty());
                let account = me["UserID"].as_u64().and_then(|id| j["User"][id.to_string()]["LoginName"].as_str()).filter(|_| !tagged).map(|a| printable(a, 128));
                Net { error: None, account, tagged }
            }
        }
    }

    pub async fn here() -> Net {
        let status = tokio::task::spawn_blocking(crate::tailnet::status_json).await.unwrap_or_else(|e| Err(e.to_string()));
        Net::read(status)
    }
}

/// Where the questions go.
pub trait Ask {
    /// A line of text; the default when the person only presses Enter.
    fn text(&mut self, question: &str, default: &str) -> Result<String, CliError>;
    /// Yes only for a typed yes.
    fn yes(&mut self, question: &str) -> Result<bool, CliError>;
}

/// The terminal itself (/dev/tty), so a pipe cannot answer for the person.
struct Terminal(std::io::BufReader<std::fs::File>, std::fs::File);

impl Terminal {
    fn open() -> Option<Terminal> {
        if !std::io::stdin().is_terminal() {
            return None;
        }
        let tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").ok()?;
        Some(Terminal(std::io::BufReader::new(tty.try_clone().ok()?), tty))
    }

    fn line(&mut self, prompt: &str) -> Result<String, CliError> {
        let _ = write!(self.1, "{prompt}");
        let _ = self.1.flush();
        let mut s = String::new();
        match self.0.read_line(&mut s) {
            Ok(n) if n > 0 => Ok(s.trim().to_string()),
            _ => Err(CliError::new("interrupted", "Setup was cancelled.")),
        }
    }
}

impl Ask for Terminal {
    fn text(&mut self, question: &str, default: &str) -> Result<String, CliError> {
        let answer = self.line(&format!("{question} [{default}] "))?;
        Ok(if answer.is_empty() { default.into() } else { answer })
    }

    fn yes(&mut self, question: &str) -> Result<bool, CliError> {
        Ok(is_yes(&self.line(&format!("{question} [y/N] "))?))
    }
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

fn tailscale_question(net: &Net) -> String {
    let who = if net.tagged {
        "This machine is tagged in Tailscale, so it belongs to no account.\nUse Tailscale instead of a code to trust the machines your Tailscale policy names for Bridgey?\nYes lets those machines".into()
    } else {
        format!("Use Tailscale instead of a code to trust your other machines?\nYes lets Macs and Linux machines signed in as {}", net.account.as_deref().unwrap_or("this account"))
    };
    format!("\n{who} ask to be trusted. Each gets nothing until you run bridgey trust for it here. Anyone who can control Bridgey or its port on a machine you trust counts as that machine.")
}

/// What this run changes. None: leave it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answers {
    pub enable: bool,
    pub name: Option<String>,
    pub tailscale: Option<bool>,
}

fn decide(args: &SetupArgs, config: &Config, default_name: &str, net: &Net, mut ask: Option<&mut dyn Ask>) -> Result<Answers, CliError> {
    let mut a = Answers::default();
    if !config.switched_on("machines.enabled") {
        a.enable = match &mut ask {
            _ if args.yes => true,
            Some(t) => t.yes("Let the machines you trust put files in your home folder here and fetch them?")?,
            None => return Err(CliError::new("usage", "Setup has questions and there is no terminal to ask on. Answer them with options: bridgey setup --yes --trust-tailscale no (or yes).")),
        };
        if !a.enable {
            return Err(CliError::new("declined", "Nothing was changed. Run bridgey setup when you want it."));
        }
    }
    let configured = config.str("device_name");
    a.name = match (&args.name, &configured) {
        (Some(n), _) => Some(n.trim().to_string()).filter(|n| Some(n) != configured.as_ref()),
        (None, Some(_)) => None,
        (None, None) => Some(match &mut ask {
            Some(t) if !args.yes => t.text("Name for this machine:", default_name)?,
            _ => default_name.to_string(),
        }),
    };
    a.tailscale = match (args.trust_tailscale.as_deref(), config.str("machines.tailscale")) {
        (Some(flag), now) => Some(flag == "yes").filter(|v| *v != (now.as_deref() == Some("on")) || now.is_none()),
        (None, Some(_)) => None,
        (None, None) => match &mut ask {
            Some(t) if !args.yes && net.error.is_none() => Some(t.yes(&tailscale_question(net))?),
            // Not asked, so not answered: it stays off, and a later setup can still ask.
            _ => None,
        },
    };
    Ok(a)
}

/// Writes the answers into `config`; the keys that changed.
fn apply(config: &mut Config, a: &Answers) -> Result<Vec<&'static str>, String> {
    let mut changed = Vec::new();
    let mut set = |key: &'static str, value: &str| -> Result<(), String> {
        config.set(key, value)?;
        changed.push(key);
        Ok(())
    };
    if let Some(n) = &a.name {
        set("device_name", n)?;
    }
    if a.enable {
        set("machines.enabled", "on")?;
    }
    if let Some(on) = a.tailscale {
        set("machines.tailscale", if on { "on" } else { "off" })?;
    }
    if config.get("udp_port").is_none() {
        config.set("udp_port", UDP_PORT)?;
        changed.push("udp_port");
    }
    Ok(changed)
}

/// Why the service is not running after setup, and what to do about it.
fn cannot_start(mac: bool, can_start: bool, user: &str, error: &str) -> String {
    match (mac, can_start) {
        (true, false) => "The service is installed, but macOS starts it only when you log in at this Mac's screen, and nobody is logged in there now. Until then a background process runs, and it stops after 10 minutes unused.".into(),
        (false, false) => format!("The service cannot start yet: {user} has no login session here. Run: sudo loginctl enable-linger {user}\nThen run bridgey setup again. Until then a background process runs, and it stops after 10 minutes unused."),
        _ => format!("The service did not start ({error}). Until it does, a background process runs, and it stops after 10 minutes unused. bridgey service install tries again."),
    }
}

/// The service with the settings as they are now: left alone when nothing changed and it runs this version.
async fn start(ctx: &Ctx, changed: bool, notes: &mut Vec<String>) -> Result<Value, CliError> {
    let paths = &ctx.paths;
    let running = client::request(paths, "ping-daemon", json!({}), false, |_| {}).await.ok();
    let same = running.as_ref().is_some_and(|r| r["service"] == true && r["version"] == crate::daemon::VERSION);
    let mut status = service::status(paths);
    if changed || !same || status["active"] != true || !service::is_current(paths) {
        match service::install_fresh(paths).await {
            Ok(_) => {
                // It needs a moment to open its socket.
                for _ in 0..50 {
                    if client::connect(paths, false).await.is_ok() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                status = service::status(paths);
            }
            Err(e) => {
                notes.push(cannot_start(cfg!(target_os = "macos"), service::can_start(), &service::user().unwrap_or_else(|| "$USER".into()), &e));
                status = service::status(paths);
                status["error"] = json!(e);
                client::connect(paths, true).await?;
            }
        }
    }
    if status["linger"] == false && status["active"] == true {
        notes.push(format!("The service stops when you log out. To keep it running: loginctl enable-linger {}", service::user().unwrap_or_else(|| "$USER".into())));
    }
    Ok(status)
}

pub async fn run(ctx: &Ctx, args: SetupArgs) -> Result<(Value, String), CliError> {
    if unsafe { libc::geteuid() } == 0 {
        return Err(CliError::new("usage", "Run bridgey setup as yourself, not as root or with sudo. Machines you trust reach the files of the user who runs it."));
    }
    // Before any question: a service must not point at a build that will be gone.
    service::exe()?;
    let quiet = ctx.json || ctx.jsonl;
    let mut terminal = if quiet || args.yes { None } else { Terminal::open() };
    let net = Net::here().await;
    let default_name = crate::config::default_device_name();
    let answers = decide(&args, &ctx.config, &default_name, &net, terminal.as_mut().map(|t| t as &mut dyn Ask))?;
    let mut config = ctx.config.clone();
    let changed = apply(&mut config, &answers).map_err(|e| CliError::new("usage", e))?;
    if !changed.is_empty() {
        config.save(&ctx.paths)?;
    }
    let mut notes = Vec::new();
    let status = start(ctx, !changed.is_empty(), &mut notes).await?;
    let by_tailscale = config.switched_on("machines.tailscale");
    match (&net.error, by_tailscale) {
        (Some(e), true) => notes.push(format!("Trust by Tailscale is on, but {e}. It works once Tailscale runs.")),
        (None, false) if config.get("machines.tailscale").is_none() => notes.push("Trust by Tailscale is off. To turn it on: bridgey setup --trust-tailscale yes".into()),
        _ => {}
    }
    if answers.tailscale == Some(false) && ctx.config.switched_on("machines.tailscale") {
        notes.push("Machines you already trust stay trusted. bridgey forget MACHINE removes one.".into());
    }
    let mut machines = list(ctx).await;
    if let Some(t) = terminal.as_mut().filter(|_| !changed.is_empty()) {
        offer(ctx, t, &machines).await?;
        machines = list(ctx).await;
    }
    let name = config.str("device_name").unwrap_or(default_name);
    let text = summary(&name, &changed, &status, by_tailscale, &net, &machines, &notes);
    let tailscale = json!({"running": net.error.is_none(), "error": net.error, "account": net.account, "tagged": net.tagged, "trust": by_tailscale});
    Ok((json!({"name": name, "changed": changed, "udpPort": config.udp_port(), "service": status, "tailscale": tailscale, "machines": machines, "notes": notes}), text))
}

async fn list(ctx: &Ctx) -> Vec<Value> {
    let asked = client::request(&ctx.paths, "machines", json!({}), true, |_| {});
    match tokio::time::timeout(Duration::from_secs(20), asked).await {
        Ok(Ok(v)) => v["machines"].as_array().cloned().unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The machines that run Bridgey and are not trusted yet, one question each. Those that asked come first in the list.
async fn offer(ctx: &Ctx, ask: &mut dyn Ask, machines: &[Value]) -> Result<(), CliError> {
    for m in machines.iter().filter(|m| m["trusted"] != true && m["approved"] != true && (m["bridgey"] == true || m["waiting"] == true)) {
        let name = printable(m["name"].as_str().unwrap_or(""), 64);
        let asks = if m["waiting"] == true { format!("{name} asks to be trusted. ") } else { String::new() };
        if !ask.yes(&format!("\n{asks}Trust {name}? It can then put files here and fetch them."))? {
            continue;
        }
        let who = ["id", "tailnetName", "name"].iter().find_map(|k| m[*k].as_str()).unwrap_or("");
        let r = client::request(&ctx.paths, "trust", json!({"machine": who, "read": true, "write": true}), true, |e| {
            if let Some(m) = e["message"].as_str() {
                eprintln!("{}", printable(m, 200));
            }
        })
        .await;
        match r {
            Ok(v) if v["state"] == "waiting" => eprintln!("{name} needs your yes too. {}", printable(v["next"].as_str().unwrap_or(""), 200)),
            Ok(_) => eprintln!("Trusted {name}."),
            Err(e) => eprintln!("{name} is not trusted yet: {}", e.message),
        }
    }
    Ok(())
}

fn summary(name: &str, changed: &[&str], service: &Value, by_tailscale: bool, net: &Net, machines: &[Value], notes: &[String]) -> String {
    let mut t = if changed.is_empty() { format!("This machine is already set up as {name}. Nothing changed.\n") } else { format!("This machine is set up as {name}.\n") };
    let state = if service["active"] == true { "running" } else { "not running" };
    t.push_str(&format!("  Service    {state}\n"));
    let trust = match (by_tailscale, &net.account) {
        (true, Some(a)) => format!("on, for {a}"),
        (true, None) => "on".into(),
        _ => "off".into(),
    };
    t.push_str(&format!("  Tailscale  trust without a code is {trust}\n"));
    t.push_str("  Folders    your home folder (bridgey allow FOLDER adds one)\n");
    // The rest of the tailnet is in bridgey machines.
    let ready: Vec<&Value> = machines.iter().filter(|m| ["trusted", "bridgey", "waiting", "approved"].iter().any(|k| m[*k] == true)).collect();
    if !ready.is_empty() {
        t.push_str("\nYour machines:\n");
        t.push_str(&table(ready.iter().map(|m| {
            let trusted = m["trusted"] == true;
            let half = || half_text(m, "NAME").unwrap_or_else(|| "not trusted yet".into());
            vec![printable(m["name"].as_str().unwrap_or("?"), 32), if trusted { format!("trusted, {}", access_text(m)) } else { half() }]
        })));
    }
    for n in notes {
        t.push_str(&format!("\n{n}\n"));
    }
    if !machines.iter().any(|m| m["trusted"] == true) {
        t.push_str("\nNext: run bridgey setup on your other machine, then bridgey machines here.\n");
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers in order; a question too many fails the test.
    struct Script(Vec<&'static str>, Vec<String>);

    impl Script {
        fn new(answers: &[&'static str]) -> Script {
            Script(answers.iter().rev().copied().collect(), Vec::new())
        }
        fn next(&mut self, q: &str) -> &'static str {
            self.1.push(q.into());
            self.0.pop().unwrap_or_else(|| panic!("asked too much: {q}"))
        }
    }

    impl Ask for Script {
        fn text(&mut self, q: &str, default: &str) -> Result<String, CliError> {
            let a = self.next(q);
            Ok(if a.is_empty() { default.into() } else { a.into() })
        }
        fn yes(&mut self, q: &str) -> Result<bool, CliError> {
            Ok(is_yes(self.next(q)))
        }
    }

    fn config(pairs: &[(&str, &str)]) -> Config {
        let mut c = Config { table: toml::Table::new() };
        for (k, v) in pairs {
            c.set(k, v).unwrap();
        }
        c
    }

    fn args(name: Option<&str>, tailscale: Option<&str>, yes: bool) -> SetupArgs {
        SetupArgs { name: name.map(Into::into), trust_tailscale: tailscale.map(Into::into), yes }
    }

    fn net() -> Net {
        Net { error: None, account: Some("me@example.com".into()), tagged: false }
    }

    #[test]
    fn asks_each_thing_once_and_enter_means_no() {
        let mut c = config(&[]);
        let mut s = Script::new(&["y", "", ""]);
        let a = decide(&args(None, None, false), &c, "box", &net(), Some(&mut s)).unwrap();
        assert_eq!(a, Answers { enable: true, name: Some("box".into()), tailscale: Some(false) });
        assert!(s.1[2].contains("signed in as me@example.com ask to be trusted") && s.1[2].contains("nothing until you run bridgey trust"), "says what yes allows");
        assert!(s.1[2].contains("control Bridgey or its port"), "and who counts as a machine");
        assert_eq!(apply(&mut c, &a).unwrap(), ["device_name", "machines.enabled", "machines.tailscale", "udp_port"]);
        assert_eq!(c.udp_port(), 42460);
        // Again: everything is answered, so nothing is asked and nothing changes.
        let again = decide(&args(None, None, false), &c, "other", &net(), Some(&mut Script::new(&[]))).unwrap();
        assert_eq!(again, Answers::default());
        assert!(apply(&mut c, &again).unwrap().is_empty());
        // No to the first question changes nothing at all.
        let e = decide(&args(None, None, false), &config(&[]), "box", &net(), Some(&mut Script::new(&[""]))).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit), ("declined", 7));
    }

    #[test]
    fn without_a_terminal_it_needs_the_options() {
        let c = config(&[]);
        assert_eq!(decide(&args(None, Some("yes"), false), &c, "box", &net(), None).unwrap_err().exit, 2);
        let a = decide(&args(None, None, true), &c, "box", &net(), None).unwrap();
        assert_eq!(a, Answers { enable: true, name: Some("box".into()), tailscale: None }, "--yes is no yes to Tailscale");
        assert!(!config(&[]).switched_on("machines.tailscale"));
        let a = decide(&args(Some("srv"), Some("yes"), true), &c, "box", &net(), None).unwrap();
        assert_eq!(a, Answers { enable: true, name: Some("srv".into()), tailscale: Some(true) });
    }

    #[test]
    fn a_second_run_changes_only_what_its_options_say() {
        let set = &[("machines.enabled", "on"), ("device_name", "box"), ("machines.tailscale", "on"), ("udp_port", "0")];
        let mut c = config(set);
        assert_eq!(decide(&args(None, None, true), &c, "x", &net(), None).unwrap(), Answers::default());
        assert_eq!(decide(&args(Some("box"), Some("yes"), true), &c, "x", &net(), None).unwrap(), Answers::default(), "the same answers again");
        let a = decide(&args(None, Some("no"), false), &c, "x", &net(), None).unwrap();
        assert_eq!(a, Answers { tailscale: Some(false), ..Default::default() });
        assert_eq!(apply(&mut c, &a).unwrap(), ["machines.tailscale"], "a chosen udp_port stays");
        assert_eq!(c.udp_port(), 0);
    }

    #[test]
    fn tailscale_is_asked_about_only_where_it_runs() {
        let off = Net { error: Some("Tailscale is not running here".into()), ..Default::default() };
        let a = decide(&args(None, None, false), &config(&[]), "box", &off, Some(&mut Script::new(&["yes", "n1"]))).unwrap();
        assert_eq!(a, Answers { enable: true, name: Some("n1".into()), tailscale: None });
        let status = json!({"Self": {"UserID": 7}, "User": {"7": {"LoginName": "me@example.com"}}});
        assert_eq!(Net::read(Ok(status)), net());
        let tagged = Net::read(Ok(json!({"Self": {"UserID": 8, "Tags": ["tag:server"]}, "User": {"8": {"LoginName": "tagged-devices"}}})));
        assert!(tagged.tagged && tagged.account.is_none() && tailscale_question(&tagged).contains("policy"));
    }

    #[test]
    fn the_summary_names_only_machines_that_are_ready() {
        let list = [json!({"name": "mac", "trusted": true, "read": true, "write": true, "bridgey": true}), json!({"name": "srv", "trusted": false, "bridgey": true}), json!({"name": "tv", "trusted": false, "bridgey": false})];
        let t = summary("box", &["machines.enabled"], &json!({"active": true}), true, &net(), &list, &[]);
        assert!(t.contains("set up as box") && t.contains("mac") && t.contains("srv  not trusted yet") && !t.contains("tv"));
        assert!(t.contains("on, for me@example.com") && !t.contains("Next:"));
        let asks = [json!({"name": "srv", "trusted": false, "waiting": true, "bridgey": null})];
        assert!(summary("box", &[], &json!({}), true, &net(), &asks, &[]).contains("srv  asks to be trusted: bridgey trust \"srv\""));
        assert!(summary("box", &[], &json!({}), false, &net(), &[], &[]).contains("Nothing changed"));
    }

    #[test]
    fn says_what_to_do_when_the_service_cannot_start() {
        assert!(cannot_start(false, false, "me", "x").contains("sudo loginctl enable-linger me"));
        assert!(cannot_start(true, false, "me", "x").contains("log in at this Mac's screen"));
        assert!(cannot_start(false, true, "me", "unit failed").contains("unit failed"));
    }
}
