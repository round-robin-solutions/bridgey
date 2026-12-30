//! Asks the Tailscale on this computer. What its answers mean is decided in `bridgey_connect_proto::tailnet`, for the apps
//! and the `bridgey` command alike.

use bridgey_connect_proto::account::entry::Platform;
use bridgey_connect_proto::tailnet::{self, Refusal, TailnetNode};
use serde_json::Value;
use std::net::SocketAddr;
use std::time::Duration;

const LOOKUP: Duration = Duration::from_secs(5);

/// One question, with an answer in `within` or none: a late answer is never read.
pub async fn ask(args: &[&str], within: Duration) -> Result<Value, String> {
    let bin = tailnet::binary().ok_or("Tailscale is not installed here (no tailscale command)")?;
    let mut command = tokio::process::Command::new(bin);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // No console window.
    let mut child = command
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
    tokio::time::timeout(within, answer).await.map_err(|_| "tailscale did not answer in time".to_string())?
}

/// Whether the other end of a live connection is a device of the same person, by this computer's Tailscale.
pub async fn check(remote: SocketAddr, local: SocketAddr, platform: Platform) -> Result<TailnetNode, Refusal> {
    let remote = SocketAddr::new(remote.ip().to_canonical(), remote.port());
    if !tailnet::is_tailnet(remote.ip()) {
        return Err(Refusal::NotTailnet);
    }
    let asked = remote.to_string();
    let (this, there) = (["status", "--json", "--peers=false"], ["whois", "--json", asked.as_str()]);
    let (status, whois) = tokio::join!(ask(&this, LOOKUP), ask(&there, LOOKUP));
    tailnet::same_person(whois.ok().as_ref(), status.ok().as_ref(), remote.ip(), local.ip(), platform)
}

/// Why this computer's Tailscale cannot be used: `not_installed`, `no_service`, `stopped`, `signed_out`, `not_approved` (the
/// network's administrator has to) or `no_rights` (this user may not ask it). Only for words on a screen.
pub async fn trouble() -> &'static str {
    let Some(bin) = tailnet::binary() else { return "not_installed" };
    let mut command = tokio::process::Command::new(bin);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // No console window.
    command.args(["status", "--json", "--peers=false"]).env("TAILSCALE_BE_CLI", "1").stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(LOOKUP, command.output()).await {
        Ok(Ok(out)) => read_trouble(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr)),
        _ => "no_service",
    }
}

fn read_trouble(output: &str, errors: &str) -> &'static str {
    if let Some(state) = serde_json::from_str::<Value>(output).ok().as_ref().and_then(|v| v["BackendState"].as_str()) {
        return match state {
            "NeedsLogin" => "signed_out",
            "NeedsMachineAuth" => "not_approved",
            "InUseOtherUser" => "no_rights",
            _ => "stopped",
        };
    }
    let said = format!("{output}\n{errors}").to_lowercase();
    if ["access denied", "permission denied", "operator"].iter().any(|w| said.contains(w)) { "no_rights" } else { "no_service" }
}

pub async fn status_full() -> Result<Value, String> {
    ask(&["status", "--json"], LOOKUP).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_wrong_with_tailscale() {
        let state = |s: &str| read_trouble(&format!(r#"{{"BackendState":"{s}"}}"#), "");
        assert_eq!([state("NeedsLogin"), state("NeedsMachineAuth"), state("InUseOtherUser"), state("Stopped")], ["signed_out", "not_approved", "no_rights", "stopped"]);
        assert_eq!(read_trouble("", "failed to connect to local tailscaled; it doesn't appear to be running"), "no_service");
        assert_eq!(read_trouble("", "Access denied: status access denied"), "no_rights");
    }
}
