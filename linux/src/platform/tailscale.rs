//! Whether this computer's Tailscale can be used, only to say what is missing. It decides nothing about who another
//! device is: the session client asks Tailscale that itself, with the check every platform shares.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;

const LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tailscale {
    Ready,
    Missing,
    /// Installed, and its service is not running.
    NoService,
    Stopped,
    SignedOut,
    /// The network's administrator has not approved this computer.
    NotApproved,
    /// This user may not ask it.
    NoRights,
}

impl Tailscale {
    /// What puts it right in a terminal: Tailscale has no window on Linux.
    pub fn command(self) -> &'static str {
        match self {
            Tailscale::NoService => "sudo systemctl enable --now tailscaled",
            Tailscale::Stopped | Tailscale::SignedOut => "sudo tailscale up",
            Tailscale::NoRights => "sudo tailscale set --operator=$USER",
            Tailscale::Ready | Tailscale::Missing | Tailscale::NotApproved => "",
        }
    }
}

/// Where packages put it first; a relative PATH entry never counts.
fn program() -> Option<PathBuf> {
    let known = ["/usr/bin/tailscale", "/usr/local/bin/tailscale", "/snap/bin/tailscale"];
    let path = std::env::var_os("PATH").unwrap_or_default();
    known.iter().map(PathBuf::from).chain(std::env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join("tailscale"))).find(|p| p.is_file())
}

fn read(output: &str, errors: &str) -> Tailscale {
    if let Some(state) = serde_json::from_str::<Value>(output).ok().as_ref().and_then(|v| v["BackendState"].as_str()) {
        return match state {
            "Running" => Tailscale::Ready,
            "NeedsLogin" => Tailscale::SignedOut,
            "NeedsMachineAuth" => Tailscale::NotApproved,
            "InUseOtherUser" => Tailscale::NoRights,
            _ => Tailscale::Stopped,
        };
    }
    let said = format!("{output}\n{errors}").to_lowercase();
    if said.contains("access denied") || said.contains("permission denied") || said.contains("operator") {
        Tailscale::NoRights
    } else {
        Tailscale::NoService
    }
}

fn run(program: &Path) -> std::io::Result<Tailscale> {
    let mut child = super::launch::command(&program.to_string_lossy()).args(["status", "--json", "--peers=false"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    // Small answers (no peers), read on their own threads so that neither pipe can fill up and hold it.
    fn all(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(pipe) = pipe {
                let _ = pipe.take(1 << 20).read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        })
    }
    let (output, errors) = (all(child.stdout.take()), all(child.stderr.take()));
    let until = Instant::now() + LIMIT;
    while child.try_wait()?.is_none() {
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Tailscale::NoService);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(read(&output.join().unwrap_or_default(), &errors.join().unwrap_or_default()))
}

/// Blocks for up to five seconds: call it off the main loop.
pub fn state() -> Tailscale {
    match program() {
        None => Tailscale::Missing,
        Some(p) => run(&p).unwrap_or(Tailscale::NoRights),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_is_missing() {
        assert_eq!(read(r#"{"BackendState":"Running"}"#, ""), Tailscale::Ready);
        assert_eq!(read(r#"{"BackendState":"NeedsLogin"}"#, ""), Tailscale::SignedOut);
        assert_eq!(read(r#"{"BackendState":"NeedsMachineAuth"}"#, ""), Tailscale::NotApproved);
        assert_eq!(read(r#"{"BackendState":"Stopped"}"#, ""), Tailscale::Stopped);
        assert_eq!(read("", "failed to connect to local tailscaled; it doesn't appear to be running"), Tailscale::NoService);
        assert_eq!(read("", "Access denied: status access denied"), Tailscale::NoRights);
    }
}
