//! The commands between your own machines: machines, trust, send, get, ls (docs/cli-machines.md, "Commands"). Package C.
//!
//! The background process does the work. This side names paths from the root, shows progress on a terminal, and turns
//! the result into text, JSON and an exit code. Closing the socket, which Ctrl-C and a closed terminal do, cancels.

use crate::errors::{exit_for, CliError};
use crate::session::printable;
use crate::target::{self, Target};
use crate::{audit, client, config, policy, Ctx};
use serde_json::{json, Value};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncReadExt};

#[derive(clap::Args, Clone, Debug, Default)]
pub struct FileOptions {
    /// When a different file is already there: leave it and say so, skip it, replace it, or save under a new name
    #[arg(long, value_name = "error|skip|replace|rename", value_parser = ["error", "skip", "replace", "rename"])]
    pub if_exists: Option<String>,
    /// Leave out files and folders that match, for example '*.log' or node_modules (repeat for more)
    #[arg(long, value_name = "GLOB")]
    pub exclude: Vec<String>,
}

/// The daemon reads a request of up to 512 KiB.
const MAX_REQUEST: usize = 500 * 1024;
/// A listing comes as one line, longer than any other answer.
const MAX_ANSWER: u64 = 64 << 20;
/// Files named one by one after a transfer that left some out; `--json` has them all.
const MAX_NAMED: usize = 20;

// region Words and numbers

pub fn size(n: u64) -> String {
    match n {
        1 => "1 byte".into(),
        0..=999 => format!("{n} bytes"),
        1000..=999_499 => format!("{:.0} KB", n as f64 / 1e3),
        999_500..=999_949_999 => format!("{:.1} MB", n as f64 / 1e6),
        999_950_000..=999_949_999_999 => format!("{:.1} GB", n as f64 / 1e9),
        _ => format!("{:.1} TB", n as f64 / 1e12),
    }
}

fn files(n: u64) -> String {
    if n == 1 { "1 file".into() } else { format!("{n} files") }
}

fn time_left(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{} s left", seconds.max(1)),
        60..=3599 => format!("{} min left", seconds.div_ceil(60)),
        _ => format!("{} h {} min left", seconds / 3600, seconds % 3600 / 60),
    }
}

fn route(v: &Value) -> Option<&'static str> {
    match v.as_str()? {
        "lan" => Some("same network"),
        "tailscale" => Some("Tailscale"),
        "vpn" => Some("private network"),
        "direct" => Some("direct"),
        "relay" => Some("relay"),
        _ => None,
    }
}

/// A count, or a list that is counted.
fn count(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_array().map(|a| a.len() as u64)).unwrap_or(0)
}

pub fn access_text(m: &Value) -> &'static str {
    match (m["read"] == true, m["write"] == true) {
        (true, true) => "may put and fetch files here",
        (true, false) => "may fetch files here, not put any",
        (false, true) => "may put files here, not fetch any",
        _ => "may do nothing here",
    }
}

/// Rows with two spaces between columns as wide as their widest cell.
pub fn table(rows: impl IntoIterator<Item = Vec<String>>) -> String {
    let rows: Vec<Vec<String>> = rows.into_iter().collect();
    let wide = |i: usize| rows.iter().filter_map(|r| r.get(i)).map(|c| c.chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..rows.iter().map(Vec::len).max().unwrap_or(0)).map(wide).collect();
    rows.iter()
        .map(|r| {
            let line: String = r.iter().zip(widths.iter().copied()).map(|(c, w)| format!("  {c:<w$}")).collect();
            format!("{}\n", line.trim_end())
        })
        .collect()
}

/// `2026-12-28 09:12` on this machine's clock.
fn local_time(ms: u64) -> String {
    let secs = (ms / 1000) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return crate::time::rfc3339(ms);
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min)
}

// endregion

// region Asking the background process

/// What a person sees while it runs: one line on a terminal, warnings, or nothing at all with `--silent`.
struct Screen {
    jsonl: bool,
    text: bool,
    line: bool,
    shown: bool,
    /// "Sending" or "Fetching".
    doing: &'static str,
}

impl Screen {
    fn new(ctx: &Ctx, silent: bool, doing: &'static str) -> Screen {
        let text = !ctx.json && !ctx.jsonl && !silent;
        let dumb = std::env::var_os("TERM").is_none_or(|t| t == "dumb");
        Screen { jsonl: ctx.jsonl, text, line: text && !dumb && std::io::stderr().is_terminal(), shown: false, doing }
    }

    fn draw(&mut self, line: &str) {
        if self.line {
            let fits: String = line.chars().take(columns().saturating_sub(1)).collect();
            let _ = write!(std::io::stderr(), "\r\x1b[K{fits}");
            self.shown = true;
        }
    }

    fn clear(&mut self) {
        if std::mem::take(&mut self.shown) {
            let _ = write!(std::io::stderr(), "\r\x1b[K");
        }
    }

    fn say(&mut self, message: &str) {
        if self.text {
            self.clear();
            eprintln!("{message}");
        }
    }

    fn event(&mut self, e: &Value) {
        if self.jsonl {
            println!("{e}");
            return;
        }
        let message = e["message"].as_str().map(|m| printable(m, 400));
        match e["event"].as_str() {
            Some("plan") => self.draw(&format!("{} {}, {}", self.doing, files(count(&e["files"])), size(count(&e["bytes"])))),
            Some("progress") => self.draw(&progress_line(self.doing, e)),
            Some("reconnecting") => self.draw("The connection dropped. Reconnecting..."),
            Some("warning") => self.say(&format!("bridgey: {}", message.unwrap_or_default())),
            Some("waiting") => self.say(&message.unwrap_or_default()),
            _ => {}
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.clear();
    }
}

fn columns() -> usize {
    let mut w: libc::winsize = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, &mut w) } == 0;
    if ok && w.ws_col > 0 { w.ws_col.into() } else { 80 }
}

/// `Sending 3 of 12 files, 35%, 1.2 GB of 3.4 GB, 12.3 MB/s, 3 min left, same network`.
fn progress_line(doing: &str, e: &Value) -> String {
    let (bytes, total, rate) = (count(&e["bytes"]), count(&e["total"]), count(&e["rate"]));
    let all = count(&e["files"]);
    let mut parts = vec![if all == 1 { format!("{doing} 1 file") } else { format!("{doing} {} of {}", count(&e["filesDone"]), files(all)) }];
    if total > 0 {
        parts.push(format!("{}%", (bytes.min(total) as u128 * 100 / total as u128)));
        parts.push(format!("{} of {}", size(bytes), size(total)));
    }
    if rate > 0 {
        parts.push(format!("{}/s", size(rate)));
        if total > bytes {
            parts.push(time_left((total - bytes) / rate));
        }
    }
    parts.extend(route(&e["route"]).map(str::to_string));
    parts.join(", ")
}

/// One request, its events shown as they come. Ctrl-C drops the connection, and the background process stops the work.
async fn call(ctx: &Ctx, cmd: &str, mut args: Value, screen: &mut Screen) -> Result<Value, CliError> {
    if let Some(ms) = ctx.connect_ms {
        args["connectTimeoutMs"] = json!(ms);
    }
    let request = json!({"cmd": cmd, "args": args, "caller": audit::caller()});
    if request.to_string().len() > MAX_REQUEST {
        return Err(CliError::new("usage", "Too many paths for one command. Send the folder they are in, or split them over a few commands."));
    }
    let mut conn = client::connect(&ctx.paths, true).await?;
    conn.send(&request).await.map_err(|e| CliError::new("failed", e.to_string()))?;
    // The writing half stays open until the answer is here: closing it cancels.
    let (mut reader, _writer) = conn.split();
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    loop {
        let mut line = Vec::new();
        let mut limited = (&mut reader).take(MAX_ANSWER);
        let read = tokio::select! {
            r = limited.read_until(b'\n', &mut line) => r,
            Ok(()) = &mut stop => return Err(CliError::new("interrupted", "Cancelled.")),
        };
        if read.unwrap_or(0) == 0 {
            return Err(CliError::new("failed", "The background process stopped before it answered. bridgey doctor shows its state."));
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else {
            return Err(CliError::new("failed", "The background process gave an answer that cannot be read. Is it the same version? bridgey service install restarts it."));
        };
        if let Some(r) = v.get("result") {
            return Ok(r.clone());
        }
        if let Some(e) = v.get("error") {
            return Err(CliError::from_json(e));
        }
        screen.event(&v);
    }
}

/// Every command here needs `bridgey setup` first. Checked before a background process starts.
fn set_up(ctx: &Ctx) -> Result<(), CliError> {
    if ctx.config.switched_on("machines.enabled") {
        return Ok(());
    }
    Err(CliError::new("not_set_up", "This machine is not set up for your other machines yet.").with("next", "bridgey setup"))
}

/// What to do about an error, when its message does not already name the command.
fn next_step(code: &str, message: &str, machine: &str, me: &str) -> Option<String> {
    if code == "not_trusted" && message.contains("was not trusted") {
        return None; // That was `bridgey trust` itself, and its message says why.
    }
    let (word, step) = match code {
        "not_set_up" => ("bridgey setup", format!("On {machine}: bridgey setup")),
        "not_trusted" => ("bridgey trust", format!("Here: bridgey trust \"{machine}\". On {machine}: bridgey trust \"{me}\"")),
        "access_denied" => ("bridgey trust", format!("On {machine}: bridgey trust \"{me}\"")),
        "not_a_machine" => ("bridgey send", "bridgey send PATH... without a machine sends to your phone".into()),
        "unknown_device" | "not_paired" => ("bridgey machines", "bridgey machines lists the names you can use".into()),
        "path_blocked" | "path_not_allowed" => ("bridgey allow", format!("On {machine}: bridgey allow FOLDER")),
        "exists" => ("--if-exists", "Run it again with --if-exists skip, replace or rename".into()),
        "interrupted_resumable" => ("again", "Run the same command again. It goes on from what arrived.".into()),
        "unreachable" => ("bridgey doctor", "bridgey doctor shows what is wrong".into()),
        "incompatible" => ("update", format!("Install the newest bridgey on {machine}")),
        _ => return None,
    };
    (!message.contains(word)).then_some(step)
}

fn with_next(ctx: &Ctx, e: CliError, machine: &str) -> CliError {
    let me = ctx.config.str("device_name").unwrap_or_else(config::default_device_name);
    if ctx.command == "get" && matches!(e.code.as_str(), "path_blocked" | "path_not_allowed") && !e.message.contains("bridgey allow") {
        // It can be the place there, or the one here that a file would land in.
        return e.with("next", format!("If the place is on {machine}, run there: bridgey allow FOLDER. If it is in the folder you save to, run it here."));
    }
    match next_step(&e.code, &e.message, machine, &me) {
        Some(step) if !e.extra.contains_key("next") => e.with("next", step),
        _ => e,
    }
}

// endregion

// region Files

fn here() -> Result<(PathBuf, Option<PathBuf>), CliError> {
    let cwd = std::env::current_dir().map_err(|e| CliError::new("usage", format!("the folder this runs in: {e}")))?;
    Ok((cwd, std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute())))
}

fn exclude(o: &FileOptions) -> Result<&[String], CliError> {
    if o.exclude.iter().any(|g| g.trim().is_empty()) {
        return Err(CliError::new("usage", "--exclude needs a pattern, for example '*.log'"));
    }
    Ok(&o.exclude)
}

pub async fn send(ctx: &Ctx, sources: &[String], to: &Target, o: &FileOptions, silent: bool) -> Result<(Value, String), CliError> {
    set_up(ctx)?;
    let (cwd, home) = here()?;
    let args = json!({
        "machine": to.machine, "paths": target::local_sources(sources, &cwd, home.as_deref())?, "dest": to.dest(),
        "ifExists": o.if_exists.as_deref().unwrap_or("error"), "exclude": exclude(o)?, "caller": audit::caller(),
    });
    transfer(ctx, "machine-send", args, &to.machine, silent).await
}

pub async fn get(ctx: &Ctx, words: Vec<String>, o: &FileOptions, silent: bool) -> Result<(Value, String), CliError> {
    let (cwd, home) = here()?;
    let (machine, paths, dest) = target::get(words, &cwd)?;
    set_up(ctx)?;
    let args = json!({
        "machine": machine, "paths": paths, "dest": target::local_dest(&dest, &cwd, home.as_deref())?,
        "ifExists": o.if_exists.as_deref().unwrap_or("error"), "exclude": exclude(o)?, "caller": audit::caller(),
    });
    transfer(ctx, "machine-get", args, &machine, silent).await
}

async fn transfer(ctx: &Ctx, cmd: &str, args: Value, machine: &str, silent: bool) -> Result<(Value, String), CliError> {
    let sending = cmd == "machine-send";
    let mut screen = Screen::new(ctx, silent, if sending { "Sending" } else { "Fetching" });
    let result = call(ctx, cmd, args, &mut screen).await;
    drop(screen);
    let result = result.and_then(|v| {
        if !ctx.json && !ctx.jsonl {
            left_out(&v).iter().for_each(|l| eprintln!("{l}"));
        }
        outcome(sending, v)
    });
    match result {
        Ok((v, text)) => Ok((v, if silent { String::new() } else { text })),
        Err(e) => Err(with_next(ctx, e, machine)),
    }
}

/// The files that did not go, one line each.
fn left_out(v: &Value) -> Vec<String> {
    let failed = v["failed"].as_array().map(Vec::as_slice).unwrap_or_default();
    if failed.len() < 2 {
        return Vec::new();
    }
    let mut lines: Vec<String> = failed.iter().take(MAX_NAMED).map(|f| format!("  {}", failure(f))).collect();
    let more = count(&v["failedMore"]);
    let unnamed = (failed.len() - lines.len()) as u64 + more;
    if unnamed > 0 {
        lines.push(format!("  and {unnamed} more ({})", if more == 0 { "--json lists them all".into() } else { format!("--json lists the first {}", failed.len()) }));
    }
    lines
}

fn failure(f: &Value) -> String {
    let code = f["code"].as_str().unwrap_or("failed");
    let why = f["message"].as_str().filter(|m| !m.is_empty()).unwrap_or(match code {
        "exists" => "a different file is there",
        "path_blocked" => "this place is blocked there",
        "path_not_allowed" => "this place is not allowed there",
        "insufficient_space" => "there is not enough space",
        other => other,
    });
    let path = printable(f["path"].as_str().unwrap_or("?"), 512);
    let why = printable(why, 300);
    if why.contains(&path) { why } else { format!("{path}: {why}") }
}

/// The result as an answer or an error. Some files left out is an error, with the whole result beside its code:
/// `exists` when all of them were different files left alone, one shared code when nothing arrived, else `partial`.
fn outcome(sending: bool, v: Value) -> Result<(Value, String), CliError> {
    let (done, skipped) = (count(&v["files"]), count(&v["skipped"]));
    let failed = v["failed"].as_array().cloned().unwrap_or_default();
    let name = printable(v["machine"]["name"].as_str().unwrap_or("the other machine"), 64);
    let root = printable(v["root"].as_str().unwrap_or(""), 1024);
    if !failed.is_empty() {
        // The background process names a limited number of files, and says of the rest whether they are all just different.
        let more = count(&v["failedMore"]);
        let total = failed.len() as u64 + more;
        let first = failed[0]["code"].as_str().unwrap_or("failed");
        let same = failed.iter().all(|f| f["code"].as_str().unwrap_or("failed") == first) && (more == 0 || (first == "exists" && v["failedOther"] != true));
        let code = match (same, done + skipped) {
            (true, _) if first == "exists" => "exists",
            (true, 0) if exit_for(first) != 1 => first,
            (_, 0) => "transfer_failed",
            _ => "partial",
        };
        let message = match failed.as_slice() {
            [only] if more == 0 => failure(only),
            _ if code == "exists" => format!("{} left alone because a different file is there. {} went.", files(total), files(done)),
            _ => format!("{total} of {} did not go.", files(done + skipped + total)),
        };
        let mut e = CliError::new(code, message);
        for (k, x) in v.as_object().into_iter().flatten() {
            e = e.with(k, x.clone());
        }
        return Err(e);
    }
    let place = if sending { format!("{name}:{root}") } else { root };
    let mut text = match (done, skipped) {
        (0, 0) => format!("There was nothing to {}.", if sending { "send" } else { "fetch" }),
        (0, _) => format!("Nothing new: {} already in {place}.", if skipped == 1 { "the file is".into() } else { format!("all {skipped} files are") }),
        _ => {
            let from = if sending { String::new() } else { format!(" from {name}") };
            let by = route(&v["route"]).map(|r| format!(" ({r})")).unwrap_or_default();
            format!("{} {} ({}){from} to {place}{by}.", if sending { "Sent" } else { "Fetched" }, files(done), size(count(&v["bytes"])))
        }
    };
    if done > 0 && skipped > 0 {
        text.push_str(&format!(" {} already there.", if skipped == 1 { "1 was".into() } else { format!("{skipped} were") }));
    }
    match count(&v["renamed"]) {
        0 => {}
        1 => text.push_str(" 1 got a new name."),
        n => text.push_str(&format!(" {n} got new names.")),
    }
    text.push_str(&not_sent(&v));
    text.push('\n');
    Ok((v, text))
}

/// What stayed behind on purpose: links and special files, and protected places. Said once, with a name or two.
fn not_sent(v: &Value) -> String {
    let mut t = match count(&v["left"]) {
        0 => String::new(),
        1 => " 1 link or special file was left out.".into(),
        n => format!(" {n} links and special files were left out."),
    };
    let names: Vec<String> = v["closed"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|n| printable(n, 200)).collect();
    match (names.len() as u64 + count(&v["closedMore"]), names.as_slice()) {
        (0, _) => {}
        (1, [one]) => t.push_str(&format!(" The protected place {one} was left out.")),
        (n, some) => t.push_str(&format!(" {n} protected places were left out, such as {}.", some.iter().take(2).cloned().collect::<Vec<_>>().join(" and "))),
    }
    t
}

pub async fn ls(ctx: &Ctx, text: &str, silent: bool) -> Result<(Value, String), CliError> {
    let t = target::ls(text)?;
    set_up(ctx)?;
    let mut screen = Screen::new(ctx, silent, "");
    let v = call(ctx, "machine-ls", json!({"machine": t.machine, "path": t.folder()}), &mut screen).await.map_err(|e| with_next(ctx, e, &t.machine))?;
    let text = listing(&v);
    Ok((v, text))
}

fn listing(v: &Value) -> String {
    let entries = v["entries"].as_array().map(Vec::as_slice).unwrap_or_default();
    let rows = entries.iter().map(|e| {
        let folder = matches!(e["kind"].as_str(), Some("dir" | "folder"));
        let mut name = printable(e["name"].as_str().unwrap_or("?"), 512);
        if folder {
            name.push('/');
        }
        match e["kind"].as_str() {
            Some("link") => name.push_str("  (link)"),
            Some("other") => name.push_str("  (not a file)"),
            _ => {}
        }
        if e["blocked"] == true {
            name.push_str("  (blocked)");
        }
        let bytes = if folder { "-".into() } else { e["size"].as_u64().map(size).unwrap_or_else(|| "-".into()) };
        let when = e["mtimeMs"].as_u64().filter(|t| *t > 0).map(local_time).unwrap_or_else(|| "-".into());
        vec![format!("{bytes:>10}"), when, name]
    });
    let mut t = table(rows);
    if entries.is_empty() {
        t.push_str("  empty\n");
    }
    if v["truncated"] == true {
        t.push_str(&format!("  Only the first {} are shown.\n", entries.len()));
    }
    t
}

// endregion

// region Machines

pub async fn machines(ctx: &Ctx) -> Result<(Value, String), CliError> {
    let mut v = call(ctx, "machines", json!({}), &mut Screen::new(ctx, false, "")).await?;
    let set_up = ctx.config.switched_on("machines.enabled");
    v["setUp"] = json!(set_up);
    let text = machines_text(&v);
    Ok((v, text))
}

/// What to do about half a trust, for the lists of `machines` and `setup`.
pub fn half_text(m: &Value, me: &str) -> Option<String> {
    let name = printable(m["name"].as_str().unwrap_or("?"), 64);
    if m["waiting"] == true {
        Some(format!("asks to be trusted: bridgey trust \"{name}\""))
    } else if m["approved"] == true {
        Some(format!("needs your yes there: bridgey trust \"{me}\""))
    } else {
        None
    }
}

fn machines_text(v: &Value) -> String {
    let list = v["machines"].as_array().map(Vec::as_slice).unwrap_or_default();
    let me = printable(v["thisMachine"].as_str().unwrap_or("NAME"), 64);
    let mut t = table(list.iter().map(|m| {
        let name = printable(m["name"].as_str().unwrap_or("?"), 32);
        let state = match (m["online"] == true, route(&m["route"])) {
            (true, Some(r)) => format!("online, {r}"),
            (true, None) => "online".into(),
            _ => "away".into(),
        };
        let what = if m["trusted"] == true {
            access_text(m).to_string()
        } else if let Some(half) = half_text(m, &me) {
            half
        } else if m["bridgey"] == true {
            format!("not trusted yet: bridgey trust \"{name}\"")
        } else if m["online"] == true {
            // Only a machine with trust by Tailscale on answers.
            "not trusted, and not set up for trust by Tailscale".into()
        } else {
            "not trusted".into()
        };
        vec![name, state, what]
    }));
    if v["setUp"] == false {
        t.push_str("This machine is not set up yet. Run bridgey setup.\n");
    } else if list.is_empty() {
        t.push_str("No other machines yet. Run bridgey setup on each, then bridgey trust NAME.\n");
    }
    if list.iter().any(|m| m["waiting"] == true) {
        t.push_str("\nA machine that asks has no access. Trust it only if it is yours. To refuse it: bridgey forget NAME. The request ends after 24 hours.\n");
    }
    let ts = &v["tailscale"];
    if ts["running"] == true {
        let account = ts["account"].as_str().map(|a| format!(" for {}", printable(a, 128))).unwrap_or_default();
        t.push_str(&format!("\nTailscale is running. Trust without a code is {}.\n", if ts["trust"] == true { format!("on{account}") } else { "off".into() }));
        if let Some(e) = ts["listener"]["error"].as_str() {
            t.push_str(&format!("This machine cannot be trusted that way now: {}. See bridgey doctor.\n", printable(e, 200)));
        }
    } else if ts["trust"] == true {
        t.push_str(&format!("\nTrust by Tailscale is on, but {}.\n", printable(ts["error"].as_str().unwrap_or("Tailscale is not running here"), 200)));
    }
    t
}

/// How long `bridgey trust` waits for the yes on the other machine when a person is watching. A script gets the state.
const TRUST_WAIT_MS: u64 = 5 * 60 * 1000;

pub async fn trust(ctx: &Ctx, machine: &str, read: bool, write: bool) -> Result<(Value, String), CliError> {
    set_up(ctx)?;
    // `bridgey trust "MacBook Pro:"` is a slip of the hand, not another name.
    let machine = machine.trim().trim_end_matches(':');
    let mut screen = Screen::new(ctx, false, "");
    let person = !ctx.json && !ctx.jsonl && std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let args = json!({"machine": machine, "read": read, "write": write, "waitMs": if person { TRUST_WAIT_MS } else { 0 }});
    // The next step for a machine that is not trusted would be this same command. The message says what is wrong.
    let v = call(ctx, "trust", args, &mut screen).await.map_err(|e| if e.code == "not_trusted" { e } else { with_next(ctx, e, machine) })?;
    drop(screen);
    let me = ctx.config.str("device_name").unwrap_or_else(config::default_device_name);
    let text = trust_text(&v, machine, &me, read, write);
    Ok((v, text))
}

fn trust_text(v: &Value, asked: &str, me: &str, read: bool, write: bool) -> String {
    let name = printable(v["machine"]["name"].as_str().unwrap_or(asked), 64);
    let me = printable(v["thisMachine"].as_str().unwrap_or(me), 64);
    let access = access_text(&json!({"read": read, "write": write}));
    if v["state"] == "waiting" {
        return format!("{name} is not trusted yet. It needs your yes too. Run on {name}: bridgey trust \"{me}\"\nYour yes here is kept for 24 hours. Once you have done that, {name} {access}. To take it back: bridgey forget \"{name}\"\n");
    }
    let mut t = format!("Trusted {name}. It {access}.\n");
    let via = v["via"].as_str().or_else(|| v["machine"]["via"].as_str());
    if via == Some("tailscale") {
        t.push_str(&format!("What this machine may do on {name} was chosen there. To change it, run on {name}: bridgey trust \"{me}\", with --read-only or --write-only if you want less.\n"));
    } else {
        t.push_str(&format!("What this machine may do on {name} is chosen there. If you have not done that, run on {name}: bridgey trust \"{me}\"\n"));
    }
    t
}

/// `bridgey allow`: the folders machines may use here, one more, or one less.
pub async fn allow(ctx: &Ctx, folder: Option<String>, remove: Option<String>) -> Result<(Value, String), CliError> {
    let mut config = ctx.config.clone();
    let mut text = String::new();
    let mut changed = false;
    if let Some(f) = folder {
        let added = policy::add_folder(&mut config, &f)?;
        changed = !added.already;
        text = format!("{} {}.\n", if added.already { "Already allowed:" } else { "Your machines may now use" }, added.path.display());
        if added.sensitive {
            text.push_str("This place is blocked unless you add it, because it can hold keys or passwords, or make programs run. Every machine you trust can use it now.\n");
        }
    } else if let Some(f) = remove {
        let path = policy::remove_folder(&mut config, &f)?;
        changed = true;
        text = format!("Your machines may no longer use {}.\n", path.display());
    }
    if changed {
        config.save(&ctx.paths)?;
    }
    let folders = policy::folders(&config);
    if text.is_empty() {
        text = folders_text(&folders);
    }
    let list: Vec<Value> = folders.iter().map(|f| json!({"path": f.path, "problem": f.problem})).collect();
    Ok((json!({"home": true, "folders": list, "changed": changed}), text))
}

fn folders_text(folders: &[policy::Folder]) -> String {
    let mut t = String::from("Your machines may use:\n  your home folder\n");
    for f in folders {
        let problem = f.problem.as_ref().map(|p| format!("  (not in use: {p})")).unwrap_or_default();
        t.push_str(&format!("  {}{problem}\n", f.path.display()));
    }
    let library = if cfg!(target_os = "macos") { ", Library" } else { "" };
    t.push_str(&format!("In the home folder every hidden file and folder is closed, and so are bin, go/bin{library} and snap. Adding one by name opens it.\n"));
    t
}

/// The log line of a batch between machines (`bridgey audit`): the folder, files and size as well. None for the others.
pub fn audit_line(e: &Value) -> Option<String> {
    let command = e["command"].as_str().filter(|c| c.starts_with("machine."))?;
    let first = |keys: &[&str]| keys.iter().find_map(|k| e[*k].as_str().or_else(|| e[*k]["name"].as_str())).unwrap_or("-");
    let caller = e["caller"]["label"].as_str().or(e["caller"]["parent"].as_str()).unwrap_or("");
    let amount = if e["files"].is_null() { String::new() } else { format!("{}, {}", files(count(&e["files"])), size(count(&e["bytes"]))) };
    let cells = [printable(first(&["device", "machine"]), 64), printable(first(&["outcome", "result"]), 32), printable(first(&["folder"]), 512), amount, printable(caller, 64)];
    let cells: Vec<String> = cells.into_iter().filter(|c| !c.is_empty()).collect();
    Some(format!("{}  {command:<14} {}\n", crate::time::rfc3339(e["at"].as_u64().unwrap_or(0)), cells.join("  ")))
}

// endregion

#[cfg(test)]
mod tests {
    use super::*;

    /// A set up install in a folder of its own, without a background process.
    fn ctx(enabled: bool) -> Ctx {
        // Short: a socket's path has little room on a Mac.
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!("bc-{}", &crate::crypto::uuid4()[..8]));
        let paths = crate::paths::Paths { profile: "default".into(), config: root.join("config.toml"), keys: root.join("keys"), state: root.join("state"), run: root.join("run"), root };
        paths.ensure().unwrap();
        let mut config = config::Config { table: toml::Table::new() };
        if enabled {
            config.set("machines.enabled", "on").unwrap();
        }
        config.set("device_name", "box").unwrap();
        Ctx { paths, config, json: true, jsonl: false, command: "send".into(), device: Some("phone".into()), connect_ms: Some(5000) }
    }

    /// Answers one request with these lines and gives back what was asked.
    fn daemon(ctx: &Ctx, lines: Vec<Value>) -> tokio::task::JoinHandle<Value> {
        // Not ipc::listen: its umask holds for the whole process, and folders other tests make meanwhile could not be entered.
        let listener = tokio::net::UnixListener::bind(ctx.paths.socket()).unwrap();
        tokio::spawn(async move {
            let mut conn = crate::ipc::Conn::new(listener.accept().await.unwrap().0);
            let asked = conn.recv().await.unwrap();
            for l in &lines {
                conn.send(l).await.unwrap();
            }
            asked
        })
    }

    #[tokio::test]
    async fn send_and_get_ask_the_daemon_as_agreed() {
        let c = ctx(true);
        let file = c.paths.root.join("a b.txt");
        std::fs::write(&file, "x").unwrap();
        let done = json!({"machine": {"id": "i", "name": "My Mac"}, "root": "/in", "files": 1, "bytes": 1, "skipped": 0, "renamed": 0, "failed": [], "route": "lan"});
        let asked = daemon(&c, vec![json!({"event": "plan", "files": 1, "bytes": 1, "skipped": 0}), json!({"event": "progress", "files": 1, "filesDone": 1, "bytes": 1, "total": 1, "rate": 1, "route": "lan"}), json!({"result": done})]);
        let to = Target::parse("My Mac:").unwrap();
        let options = FileOptions { if_exists: None, exclude: vec!["*.log".into()] };
        let (v, text) = send(&c, &[file.display().to_string()], &to, &options, true).await.unwrap();
        assert_eq!((v, text.as_str()), (done.clone(), ""), "silent prints nothing when it works");
        let asked = asked.await.unwrap();
        assert_eq!(asked["cmd"], "machine-send");
        let args = &asked["args"];
        assert_eq!((&args["machine"], &args["dest"], &args["ifExists"], &args["exclude"]), (&json!("My Mac"), &json!("~/"), &json!("error"), &json!(["*.log"])));
        assert_eq!((&args["paths"], &args["connectTimeoutMs"]), (&json!([file]), &json!(5000)));
        assert!(args["device"].is_null() && args["caller"].is_object(), "the phone chosen with -d is not part of it");

        std::fs::remove_file(c.paths.socket()).unwrap();
        let asked = daemon(&c, vec![json!({"error": {"code": "not_trusted", "message": "My Mac is not trusted here.", "exit": 8}})]);
        let dest = format!("{}/new/", c.paths.root.display());
        let e = get(&c, vec!["My Mac:logs/x".into(), dest.clone()], &FileOptions { if_exists: Some("replace".into()), exclude: vec![] }, false).await.unwrap_err();
        assert_eq!((e.code.as_str(), e.exit), ("not_trusted", 8));
        assert!(e.to_json()["next"].as_str().unwrap().contains("bridgey trust \"My Mac\""));
        let asked = asked.await.unwrap();
        assert_eq!((&asked["cmd"], &asked["args"]["paths"], &asked["args"]["dest"], &asked["args"]["ifExists"]), (&json!("machine-get"), &json!(["logs/x"]), &json!(dest), &json!("replace")));
        std::fs::remove_dir_all(&c.paths.root).unwrap();
    }

    #[tokio::test]
    async fn nothing_starts_before_setup() {
        let c = ctx(false);
        let to = Target::parse("mac:x").unwrap();
        let options = FileOptions::default();
        for e in [
            send(&c, &["/".into()], &to, &options, true).await.unwrap_err(),
            get(&c, vec!["mac:x".into(), ".".into()], &options, true).await.unwrap_err(),
            ls(&c, "mac:", true).await.unwrap_err(),
            trust(&c, "mac", true, true).await.unwrap_err(),
        ] {
            assert_eq!((e.code.as_str(), e.exit, e.to_json()["next"].as_str()), ("not_set_up", 8, Some("bridgey setup")));
        }
        assert!(!c.paths.socket().exists() && !c.paths.state.join("daemon.log").exists(), "no background process");
        std::fs::remove_dir_all(&c.paths.root).unwrap();
    }

    #[tokio::test]
    async fn allow_adds_lists_and_removes() {
        let mut c = ctx(true);
        let folder = c.paths.root.join("shared");
        std::fs::create_dir(&folder).unwrap();
        let name = folder.display().to_string();
        let (v, _) = allow(&c, Some(name.clone()), None).await.unwrap();
        assert_eq!((&v["changed"], &v["folders"][0]["path"]), (&json!(true), &json!(name)));
        c.config = config::Config::load(&c.paths).unwrap();
        assert_eq!(allow(&c, Some(name.clone()), None).await.unwrap().0["changed"], false, "again changes nothing");
        assert!(allow(&c, None, None).await.unwrap().1.contains(&name));
        assert_eq!(allow(&c, Some("/".into()), None).await.unwrap_err().exit, 5);
        assert_eq!(allow(&c, None, Some(name)).await.unwrap().0["folders"], json!([]));
        std::fs::remove_dir_all(&c.paths.root).unwrap();
    }

    #[test]
    fn sizes_times_and_the_progress_line() {
        assert_eq!([0, 1, 999, 1000, 999_499, 999_500, 1_234_567, 3_400_000_000, 2_000_000_000_000].map(size), ["0 bytes", "1 byte", "999 bytes", "1 KB", "999 KB", "1.0 MB", "1.2 MB", "3.4 GB", "2.0 TB"]);
        assert_eq!([0, 59, 61, 7500].map(time_left), ["1 s left", "59 s left", "2 min left", "2 h 5 min left"]);
        let e = json!({"event": "progress", "files": 12, "filesDone": 3, "bytes": 1_200_000_000u64, "total": 3_400_000_000u64, "rate": 12_300_000, "route": "lan"});
        assert_eq!(progress_line("Sending", &e), "Sending 3 of 12 files, 35%, 1.2 GB of 3.4 GB, 12.3 MB/s, 3 min left, same network");
        assert_eq!(["lan", "tailscale", "vpn", "direct", "relay"].map(|r| route(&json!(r)).is_some()), [true; 5], "every route has words");
        assert_eq!(progress_line("Fetching", &json!({"files": 1, "filesDone": 0, "bytes": 0, "total": 0, "rate": 0})), "Fetching 1 file", "nothing known yet, nothing divided by zero");
    }

    #[test]
    fn a_whole_transfer_keeps_the_result_as_it_came() {
        let v = json!({"machine": {"id": "i", "name": "MacBook Pro"}, "root": "/Users/me/in", "files": 2, "bytes": 5000, "skipped": 1, "renamed": 0, "failed": [], "route": "vpn"});
        let (out, text) = outcome(true, v.clone()).unwrap();
        assert_eq!(out, v);
        assert_eq!(text, "Sent 2 files (5 KB) to MacBook Pro:/Users/me/in (private network). 1 was already there.\n");
        let (_, text) = outcome(false, v).unwrap();
        assert_eq!(text, "Fetched 2 files (5 KB) from MacBook Pro to /Users/me/in (private network). 1 was already there.\n");
        let none = json!({"machine": {"name": "m"}, "root": "/r", "files": 0, "bytes": 0, "skipped": 4, "failed": []});
        assert_eq!(outcome(true, none).unwrap().1, "Nothing new: all 4 files are already in m:/r.\n");
    }

    #[test]
    fn what_did_not_go_decides_the_exit_code() {
        let result = |done: u64, codes: &[&str]| {
            let failed: Vec<Value> = codes.iter().enumerate().map(|(i, c)| json!({"path": format!("f{i}"), "code": c, "message": ""})).collect();
            outcome(true, json!({"machine": {"name": "m"}, "root": "/r", "files": done, "bytes": 1, "skipped": 0, "failed": failed})).unwrap_err()
        };
        let code = |e: &CliError| (e.code.clone(), e.exit);
        assert_eq!(code(&result(3, &["exists", "exists"])), ("exists".into(), 12));
        assert_eq!(code(&result(0, &["exists"])), ("exists".into(), 12));
        assert_eq!(code(&result(3, &["exists", "path_blocked"])), ("partial".into(), 9));
        assert_eq!(code(&result(3, &["path_blocked"])), ("partial".into(), 9));
        assert_eq!(code(&result(0, &["path_blocked"])), ("path_blocked".into(), 5), "nothing arrived, for one reason");
        assert_eq!(code(&result(0, &["odd"])), ("transfer_failed".into(), 9));
        let e = result(3, &["exists", "path_blocked"]);
        assert_eq!(e.message, "2 of 5 files did not go.");
        assert_eq!((e.to_json()["files"].as_u64(), e.to_json()["failed"].as_array().unwrap().len()), (Some(3), 2), "the whole result is beside the code");
        assert_eq!(result(0, &["exists"]).message, "f0: a different file is there");
        let many = json!({"failed": (0..25).map(|i| json!({"path": format!("f{i}"), "code": "exists"})).collect::<Vec<_>>()});
        assert_eq!((left_out(&many).len(), left_out(&many)[20].as_str()), (21, "  and 5 more (--json lists them all)"));
    }

    #[test]
    fn errors_say_what_to_do_once() {
        assert_eq!(next_step("not_trusted", "no", "mac", "box").unwrap(), "Here: bridgey trust \"mac\". On mac: bridgey trust \"box\"");
        assert_eq!(next_step("not_trusted", "Run bridgey trust mac.", "mac", "box"), None, "the message already says it");
        assert!(next_step("path_blocked", "blocked", "mac", "box").unwrap().contains("bridgey allow"));
        assert!(next_step("interrupted_resumable", "dropped", "mac", "box").is_some());
        assert_eq!(next_step("failed", "x", "mac", "box"), None);
    }

    #[test]
    fn a_listing() {
        let v = json!({"entries": [{"name": "in\u{1b}[2J", "kind": "dir", "size": 0, "mtimeMs": 0}, {"name": "a b.txt", "kind": "file", "size": 1500, "mtimeMs": 1_800_000_000_000u64}, {"name": ".ssh", "kind": "dir", "blocked": true}], "truncated": true});
        let t = listing(&v);
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[0].ends_with("in[2J/") && !t.contains('\u{1b}'), "no escape characters from the other machine");
        assert!(lines[1].contains("2 KB") && lines[1].contains("2027-01-1") && lines[1].ends_with("a b.txt"));
        assert!(lines[2].ends_with(".ssh/  (blocked)") && lines[3].contains("first 3"));
    }

    #[test]
    fn the_log_shows_the_folder_of_a_batch() {
        let e = json!({"at": 0, "command": "machine.put", "device": "mac", "outcome": "ok", "folder": "/home/me/in", "files": 2, "bytes": 5000, "caller": {"parent": "bash"}});
        assert_eq!(audit_line(&e).unwrap(), "1970-01-01T00:00:00Z  machine.put    mac  ok  /home/me/in  2 files, 5 KB  bash\n");
        assert!(audit_line(&json!({"command": "notify"})).is_none());
    }

    #[test]
    fn the_machine_list_and_what_trust_says() {
        let v = json!({"setUp": true, "machines": [
            {"id": "1", "name": "MacBook Pro", "tailnetName": "mbp.tail1.ts.net", "trusted": true, "read": true, "write": true, "online": true, "route": "lan", "bridgey": true},
            {"name": "srv", "tailnetName": "srv.tail1.ts.net", "trusted": false, "online": true, "bridgey": true},
            {"name": "nas", "trusted": false, "online": true, "bridgey": false}
        ], "tailscale": {"running": true, "account": "me@example.com", "trust": true}});
        let t = machines_text(&v);
        assert!(t.contains("MacBook Pro  online, same network  may put and fetch files here"));
        assert!(!t.contains("bridgey trust \"nas\"") && t.contains("not set up for trust by Tailscale"));
        assert!(t.contains("bridgey trust \"srv\"") && t.contains("on for me@example.com"));
        assert!(machines_text(&json!({"setUp": false, "machines": [], "tailscale": {"running": false, "trust": false}})).contains("bridgey setup"));
        assert!(trust_text(&json!({"machine": {"name": "mac"}, "via": "code"}), "mac", "box", true, false).contains("bridgey trust \"box\""));
        // Both directions: what it may do here, and where the other half is decided.
        let t = trust_text(&json!({"machine": {"name": "mac"}, "via": "tailscale", "state": "trusted", "thisMachine": "box-1"}), "mac", "box", true, false);
        assert!(t.contains("It may fetch files here, not put any.") && t.contains("on mac was chosen there") && t.contains("run on mac: bridgey trust \"box-1\""), "{t}");
        let t = trust_text(&json!({"machine": {"name": "mac"}, "state": "waiting", "thisMachine": "box-1"}), "mac", "box", true, true);
        assert!(t.contains("not trusted yet") && t.contains("Run on mac: bridgey trust \"box-1\"") && t.contains("24 hours"));
    }

    #[test]
    fn the_list_says_what_a_waiting_machine_needs() {
        let v = json!({"thisMachine": "box", "machines": [
            {"name": "alpha", "trusted": false, "waiting": true, "online": true, "bridgey": true},
            {"name": "gamma", "trusted": false, "approved": true, "online": true, "bridgey": true}
        ], "tailscale": {"running": true, "trust": true, "listener": {"ready": false, "error": "another program holds port 42461"}}});
        let t = machines_text(&v);
        assert!(t.contains("asks to be trusted: bridgey trust \"alpha\"") && t.contains("has no access") && t.contains("bridgey forget"));
        assert!(t.contains("needs your yes there: bridgey trust \"box\"") && t.contains("another program holds port 42461"));
    }

    #[tokio::test]
    async fn trust_from_a_script_does_not_wait_and_ends_well() {
        let c = ctx(true);
        let answer = json!({"state": "waiting", "machine": {"name": "mac", "trusted": false}, "via": "tailscale", "thisMachine": "box", "next": "On mac: bridgey trust \"box\""});
        let asked = daemon(&c, vec![json!({"event": "dialling"}), json!({"result": answer})]);
        let (v, _) = trust(&c, "mac", true, false).await.unwrap();
        assert_eq!((&v["state"], &v["next"]), (&json!("waiting"), &answer["next"]));
        let args = asked.await.unwrap()["args"].clone();
        assert_eq!((&args["waitMs"], &args["read"], &args["write"]), (&json!(0), &json!(true), &json!(false)));
        std::fs::remove_dir_all(&c.paths.root).unwrap();
    }

    /// The daemon names 500 files at most. The rest count as well, and may be there for another reason.
    #[test]
    fn files_beyond_the_list_count() {
        let failed: Vec<Value> = (0..500).map(|i| json!({"path": format!("f{i}"), "code": "exists"})).collect();
        let e = outcome(true, json!({"machine": {"name": "m"}, "root": "/r", "files": 10, "bytes": 1, "skipped": 0, "failed": failed, "failedMore": 1500})).unwrap_err();
        assert!(e.message.contains("2000"), "{}", e.message);
        assert_eq!(e.code, "exists");
        let failed: Vec<Value> = (0..500).map(|i| json!({"path": format!("f{i}"), "code": "exists"})).collect();
        let v = json!({"machine": {"name": "m"}, "root": "/r", "files": 10, "bytes": 1, "skipped": 0, "failed": failed, "failedMore": 1500, "failedOther": true});
        assert_eq!(left_out(&v).last().unwrap(), "  and 1980 more (--json lists the first 500)");
        let e = outcome(true, v).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit), ("partial", 9), "one that is not named failed for another reason");
    }

    /// What stays behind on purpose is no failure and no file that was there already, and the text says it once.
    #[test]
    fn what_was_left_out_is_said() {
        let v = |left: u64, closed: Value, more: u64| json!({"machine": {"name": "m"}, "root": "/r", "files": 0, "bytes": 0, "skipped": 0, "failed": [], "left": left, "closed": closed, "closedMore": more});
        let text = |v| outcome(true, v).unwrap().1;
        assert_eq!(text(v(1, json!([]), 0)), "There was nothing to send. 1 link or special file was left out.\n");
        assert_eq!(text(v(0, json!(["me/.ssh"]), 0)), "There was nothing to send. The protected place me/.ssh was left out.\n");
        assert_eq!(text(v(2, json!(["me/.a", "me/.b", "me/.c"]), 40)), "There was nothing to send. 2 links and special files were left out. 43 protected places were left out, such as me/.a and me/.b.\n");
    }

    /// A trust that Tailscale refused does not advise the same command again.
    #[test]
    fn a_refused_trust_does_not_advise_itself() {
        assert_eq!(next_step("not_trusted", "srv was not trusted: it is shared from another tailnet.", "srv", "box"), None);
    }
}
