//! `bridgey service install|uninstall|status`: a systemd user unit on Linux, a launchd agent on macOS. Both run
//! `bridgey daemon --service`, which never exits on idle, and restart it if it stops.

use crate::client;
use crate::paths::Paths;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const LABEL: &str = "in.roundrobin.bridgey.cli";

fn unit_name(paths: &Paths) -> String {
    if paths.profile == "default" { "bridgey.service".into() } else { format!("bridgey-{}.service", paths.profile) }
}

fn plist_label(paths: &Paths) -> String {
    if paths.profile == "default" { LABEL.into() } else { format!("{LABEL}.{}", paths.profile) }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

pub fn unit_path(paths: &Paths) -> PathBuf {
    if cfg!(target_os = "macos") {
        home().join("Library/LaunchAgents").join(format!("{}.plist", plist_label(paths)))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("systemd/user").join(unit_name(paths))
    }
}

/// This binary, when a service may name it.
pub fn exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| format!("cannot find this binary: {e}"))?;
    if exe.to_string_lossy().chars().any(|c| c.is_control()) {
        return Err("the binary's path has control characters".into());
    }
    if exe.starts_with("/tmp") || exe.to_string_lossy().contains("/target/") {
        return Err(format!("{} looks temporary; install bridgey (for example to ~/.local/bin) and run service install from there", exe.display()));
    }
    Ok(exe)
}

fn profile_args(paths: &Paths) -> Vec<String> {
    if paths.profile == "default" { vec![] } else { vec!["--profile".into(), paths.profile.clone()] }
}

/// One ExecStart word, quoted and escaped for systemd (`%` and `$` are its own specifiers).
fn systemd_word(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$"))
}

/// The folders the commands were told to use. The service must use the same: its settings are in the first, and keyrings
/// that must stay blocked may be in the second.
fn kept_env() -> Vec<(&'static str, String)> {
    ["XDG_CONFIG_HOME", "XDG_DATA_HOME"].into_iter().filter_map(|k| Some((k, std::env::var(k).ok().filter(|v| v.starts_with('/') && !v.chars().any(char::is_control))?))).collect()
}

pub fn systemd_unit(exe: &str, paths: &Paths) -> String {
    systemd_unit_with(exe, paths, &kept_env())
}

fn systemd_unit_with(exe: &str, paths: &Paths, env: &[(&str, String)]) -> String {
    let args = profile_args(paths).join(" ");
    let args = if args.is_empty() { String::new() } else { format!(" {args}") };
    let exe = systemd_word(exe);
    // Unlike ExecStart, Environment= takes a dollar sign as it is.
    let env: String = env.iter().map(|(k, v)| format!("Environment={}\n", systemd_word(&format!("{k}={v}")).replace("$$", "$"))).collect();
    format!(
        "[Unit]\n\
Description=Bridgey by Round Robin (profile {profile})\n\
Documentation=https://github.com/round-robin-solutions/bridgey/blob/rr/main/docs/agent-cli-setup.md\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=simple\n\
ExecStart={exe}{args} daemon --service\n\
Restart=always\n\
RestartSec=5\n\
{env}# Keys and state are in the bridgey config folder (0700). Mount sandboxing is left out: user managers often cannot set it up.\n\
NoNewPrivileges=yes\n\
UMask=0077\n\
\n\
[Install]\n\
WantedBy=default.target\n",
        profile = paths.profile,
    )
}

pub fn launchd_plist(exe: &str, paths: &Paths) -> String {
    launchd_plist_with(exe, paths, &kept_env())
}

fn launchd_plist_with(exe: &str, paths: &Paths, env: &[(&str, String)]) -> String {
    let mut args = vec![exe.to_string()];
    args.extend(profile_args(paths));
    args.push("daemon".into());
    args.push("--service".into());
    let program: String = args.iter().map(|a| format!("    <string>{}</string>\n", xml(a))).collect();
    let log = paths.state.join("daemon.log");
    let env: String = env.iter().map(|(k, v)| format!("    <key>{k}</key>\n    <string>{}</string>\n", xml(v))).collect();
    let env = if env.is_empty() { env } else { format!("  <key>EnvironmentVariables</key>\n  <dict>\n{env}  </dict>\n") };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n  <string>{label}</string>\n\
  <key>ProgramArguments</key>\n  <array>\n{program}  </array>\n\
{env}  <key>RunAtLoad</key>\n  <true/>\n\
  <key>KeepAlive</key>\n  <true/>\n\
  <key>ProcessType</key>\n  <string>Background</string>\n\
  <key>Umask</key>\n  <integer>63</integer>\n\
  <key>StandardErrorPath</key>\n  <string>{log}</string>\n\
  <key>StandardOutPath</key>\n  <string>{log}</string>\n\
</dict>\n\
</plist>\n",
        label = plist_label(paths),
        log = xml(&log.to_string_lossy()),
    )
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(cmd);
    command.args(args);
    // `systemctl --user` finds the user's systemd through this folder. A shell from su, sudo or cron may not name it.
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        if let Some(dir) = user_runtime() {
            command.env("XDG_RUNTIME_DIR", dir);
        }
    }
    let out = command.output().map_err(|e| format!("{cmd}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(format!("{cmd} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

fn user_runtime() -> Option<PathBuf> {
    let dir = PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() }));
    dir.is_dir().then_some(dir)
}

/// Whether the system can start this user's service now. Linux: systemd runs for the user while they are logged in or
/// linger. Mac: launchd takes the agent only while the user is logged in at the screen, which an ssh login is not.
pub fn can_start() -> bool {
    if cfg!(target_os = "macos") {
        run("launchctl", &["print", &format!("gui/{}", unsafe { libc::getuid() })]).is_ok()
    } else {
        user_runtime().is_some()
    }
}

/// The service file is there and names this binary and profile as `install` would write it.
pub fn is_current(paths: &Paths) -> bool {
    let Ok(exe) = exe() else { return false };
    let exe = exe.to_string_lossy();
    let want = if cfg!(target_os = "macos") { launchd_plist(&exe, paths) } else { systemd_unit(&exe, paths) };
    std::fs::read_to_string(unit_path(paths)).is_ok_and(|have| have == want)
}

/// Installs the service, or restarts it when it is there, so it reads the settings as they are now.
pub async fn install_fresh(paths: &Paths) -> Result<Value, String> {
    // A background process a command started holds the profile's lock: ask it to stop first.
    let _ = client::request(paths, "shutdown", json!({}), false, |_| {}).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    install(paths)
}

pub fn install(paths: &Paths) -> Result<Value, String> {
    let exe = exe()?;
    let exe_s = exe.to_string_lossy().to_string();
    let path = unit_path(paths);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    paths.ensure().map_err(|e| e.to_string())?;
    if cfg!(target_os = "macos") {
        std::fs::write(&path, launchd_plist(&exe_s, paths)).map_err(|e| format!("{}: {e}", path.display()))?;
        let uid = unsafe { libc::getuid() };
        let domain = format!("gui/{uid}");
        let _ = run("launchctl", &["bootout", &format!("{domain}/{}", plist_label(paths))]);
        // bootout returns before the old process is gone, and until then bootstrap fails.
        let mut tries = 0;
        while let Err(e) = run("launchctl", &["bootstrap", &domain, &path.to_string_lossy()]) {
            tries += 1;
            if tries == 5 || !can_start() {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        Ok(json!({"installed": path.to_string_lossy(), "manager": "launchd", "label": plist_label(paths), "binary": exe_s}))
    } else {
        std::fs::write(&path, systemd_unit(&exe_s, paths)).map_err(|e| format!("{}: {e}", path.display()))?;
        run("systemctl", &["--user", "daemon-reload"])?;
        run("systemctl", &["--user", "enable", &unit_name(paths)])?;
        run("systemctl", &["--user", "restart", &unit_name(paths)])?;
        let linger = linger();
        Ok(json!({"installed": path.to_string_lossy(), "manager": "systemd", "unit": unit_name(paths), "binary": exe_s, "linger": linger}))
    }
}

pub fn uninstall(paths: &Paths) -> Result<Value, String> {
    let path = unit_path(paths);
    if cfg!(target_os = "macos") {
        let uid = unsafe { libc::getuid() };
        let _ = run("launchctl", &["bootout", &format!("gui/{uid}/{}", plist_label(paths))]);
    } else {
        let _ = run("systemctl", &["--user", "disable", "--now", &unit_name(paths)]);
    }
    let existed = std::fs::remove_file(&path).is_ok();
    if !cfg!(target_os = "macos") {
        let _ = run("systemctl", &["--user", "daemon-reload"]);
    }
    Ok(json!({"removed": existed, "path": path.to_string_lossy()}))
}

/// The user's name, for the commands a message tells them to run.
pub fn user() -> Option<String> {
    ["USER", "LOGNAME"].iter().find_map(|k| std::env::var(k).ok().filter(|u| !u.is_empty())).or_else(|| run("id", &["-un"]).ok()).filter(|u| !u.contains('/'))
}

/// Linger: whether the user's services run without a login session (Linux).
pub fn linger() -> Option<bool> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let user = user()?;
    run("loginctl", &["show-user", &user, "--property=Linger", "--value"]).ok().map(|v| v == "yes").or_else(|| {
        // loginctl knows only users who are logged in or linger; the setting itself is a file.
        let dir = Path::new("/var/lib/systemd/linger");
        dir.is_dir().then(|| dir.join(&user).exists())
    })
}

pub fn status(paths: &Paths) -> Value {
    let path = unit_path(paths);
    let installed = path.exists();
    if cfg!(target_os = "macos") {
        let uid = unsafe { libc::getuid() };
        let running = run("launchctl", &["print", &format!("gui/{uid}/{}", plist_label(paths))]).map(|o| o.contains("state = running")).unwrap_or(false);
        json!({"manager": "launchd", "installed": installed, "path": path.to_string_lossy(), "active": running, "enabled": installed})
    } else {
        let active = run("systemctl", &["--user", "is-active", &unit_name(paths)]).map(|s| s == "active").unwrap_or(false);
        let enabled = run("systemctl", &["--user", "is-enabled", &unit_name(paths)]).map(|s| s == "enabled").unwrap_or(false);
        json!({"manager": "systemd", "installed": installed, "path": path.to_string_lossy(), "unit": unit_name(paths), "active": active, "enabled": enabled, "linger": linger()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_files_name_the_profile() {
        let paths = Paths::resolve(Some("ci")).unwrap();
        let unit = systemd_unit("/home/u/.local/bin/bridgey", &paths);
        assert!(unit.contains("ExecStart=\"/home/u/.local/bin/bridgey\" --profile ci daemon --service"));
        assert_eq!(systemd_word("/a b/100%$x"), "\"/a b/100%%$$x\"");
        assert!(unit.contains("WantedBy=default.target"));
        let plist = launchd_plist("/usr/local/bin/bridgey", &paths);
        assert!(plist.contains("<string>in.roundrobin.bridgey.cli.ci</string>"));
        assert!(plist.contains("<string>--service</string>"));
    }

    /// Setup and the service look in the same folders on both systems.
    #[test]
    fn the_service_gets_the_folders_of_the_commands() {
        let paths = Paths::resolve(Some("ci")).unwrap();
        let env = [("XDG_CONFIG_HOME", "/srv/a & $b/100%".to_string()), ("XDG_DATA_HOME", "/srv/data".to_string())];
        let unit = systemd_unit_with("/b", &paths, &env);
        assert!(unit.contains("Environment=\"XDG_CONFIG_HOME=/srv/a & $b/100%%\"\nEnvironment=\"XDG_DATA_HOME=/srv/data\"\n"), "{unit}");
        let plist = launchd_plist_with("/b", &paths, &env);
        assert!(plist.contains("<key>EnvironmentVariables</key>\n  <dict>\n    <key>XDG_CONFIG_HOME</key>\n    <string>/srv/a &amp; $b/100%</string>\n    <key>XDG_DATA_HOME</key>\n    <string>/srv/data</string>\n  </dict>"), "{plist}");
        assert!(!launchd_plist_with("/b", &paths, &[]).contains("EnvironmentVariables"));
    }
}
