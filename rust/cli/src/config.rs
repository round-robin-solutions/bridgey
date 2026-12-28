//! `config.toml`: the one settings file (agent-cli.md section 10). Unknown keys are kept as they are.

use crate::paths::{write_private, Paths};
use std::time::Duration;
use toml::{Table, Value};

/// The edition's control service (`CONNECT_CONTROL_URL` in rr-edition.properties).
pub const DEFAULT_CONTROL_URL: &str = "wss://connect.roundrobin.in/v1/ws";

pub const KEYS: &[(&str, &str)] = &[
    ("device_name", "the name your other devices show for this install"),
    ("default_device", "the device commands use without -d"),
    ("control_url", "the Connect anywhere control service"),
    ("udp_port", "0 = any free port; 42458 lets your devices reach this host directly when the firewall allows it"),
    ("output", "text or json"),
    ("timeouts.connect", "how long a command waits for a route (10s)"),
    ("timeouts.ask", "how long ask waits by default (30m)"),
    ("tcp_port", "the port bridgey pair --allow listens on (42458)"),
    ("daemon.idle_exit", "how long a background process started by a command stays after its last use (10m); the service never exits"),
    ("inbox.receive", "on: take files paired devices send this install; off refuses them"),
    ("inbox.dir", "where received files land (~/bridgey-inbox)"),
    ("inbox.min_free", "free space a received file must leave on the inbox's volume: a size (2G, 500M) or a share (10%); unset: 2G or 5%, whichever is more"),
    ("transfers.fast", "on: binary frames with devices that read them; off sends JSON chunks (for tests)"),
    ("transfers.bbr", "on: direct connections send at the speed they measure, which is faster over long or lossy links; off slows down at every lost packet"),
    ("machines.enabled", "on after bridgey setup: this machine and your trusted machines can move files between each other"),
    ("machines.tailscale", "on: machines signed in to your Tailscale account may ask to be trusted without a code; bridgey trust says yes to each (default off)"),
    ("machines.port", "the TCP port machines on your tailnet are trusted through (42461)"),
    ("transfers.resume", "on: interrupted files continue from what the receiver kept; off starts them again"),
];

/// Where received files land without `inbox.dir`.
pub const DEFAULT_INBOX: &str = "~/bridgey-inbox";

#[derive(Clone, Debug)]
pub struct Config {
    pub table: Table,
}

impl Config {
    pub fn load(paths: &Paths) -> Result<Config, String> {
        match std::fs::read_to_string(&paths.config) {
            Ok(text) => text.parse::<Table>().map(|table| Config { table }).map_err(|e| format!("{}: {e}", paths.config.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config { table: Table::new() }),
            Err(e) => Err(format!("{}: {e}", paths.config.display())),
        }
    }

    pub fn save(&self, paths: &Paths) -> Result<(), String> {
        paths.ensure().map_err(|e| format!("{}: {e}", paths.root.display()))?;
        let text = toml::to_string(&self.table).map_err(|e| e.to_string())?;
        write_private(&paths.config, text.as_bytes()).map_err(|e| format!("{}: {e}", paths.config.display()))
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        let mut parts = key.split('.');
        let first = parts.next()?;
        let mut v = self.table.get(first)?;
        for p in parts {
            v = v.as_table()?.get(p)?;
        }
        Some(v)
    }

    pub fn str(&self, key: &str) -> Option<String> {
        self.get(key).and_then(Value::as_str).map(str::to_string).filter(|s| !s.is_empty())
    }

    pub fn set(&mut self, key: &str, raw: &str) -> Result<(), String> {
        if !KEYS.iter().any(|(k, _)| *k == key) {
            return Err(format!("unknown key {key}; keys: {}", KEYS.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ")));
        }
        let value = match key {
            "udp_port" => Value::Integer(raw.parse::<u16>().map_err(|_| "udp_port is 0 to 65535")?.into()),
            "tcp_port" => Value::Integer(raw.parse::<u16>().ok().filter(|p| *p > 0).ok_or("tcp_port is 1 to 65535")?.into()),
            "output" if raw != "text" && raw != "json" => return Err("output is text or json".into()),
            "timeouts.connect" | "timeouts.ask" | "daemon.idle_exit" => {
                crate::time::parse_duration(raw)?;
                Value::String(raw.into())
            }
            "control_url" if !(raw.starts_with("wss://") || raw.starts_with("ws://") || raw.is_empty()) => return Err("control_url starts with wss://".into()),
            "machines.port" => Value::Integer(raw.parse::<u16>().ok().filter(|p| *p > 0).ok_or("machines.port is 1 to 65535")?.into()),
            "machines.enabled" | "machines.tailscale" | "inbox.receive" | "transfers.fast" | "transfers.bbr" | "transfers.resume" if raw != "on" && raw != "off" => return Err(format!("{key} is on or off")),
            "inbox.dir" if !(raw.starts_with('/') || raw.starts_with("~/")) => return Err("inbox.dir is a full path (or starts with ~/)".into()),
            "inbox.min_free" if crate::files::MinFree::parse(raw).is_none() => return Err("inbox.min_free is a size such as 2G or 500M, or a share such as 10%".into()),
            "device_name" if raw.chars().count() > 64 || raw.trim().is_empty() => return Err("device_name is 1 to 64 characters".into()),
            _ => Value::String(raw.into()),
        };
        let (section, name) = match key.split_once('.') {
            Some((s, n)) => (Some(s), n),
            None => (None, key),
        };
        let table = match section {
            Some(s) => self.table.entry(s).or_insert_with(|| Value::Table(Table::new())).as_table_mut().ok_or("not a table")?,
            None => &mut self.table,
        };
        table.insert(name.into(), value);
        Ok(())
    }

    pub fn control_url(&self) -> String {
        match self.get("control_url").and_then(Value::as_str) {
            Some(url) => url.to_string(),
            None => DEFAULT_CONTROL_URL.into(),
        }
    }

    pub fn bbr(&self) -> bool {
        self.str("transfers.bbr").as_deref() != Some("off")
    }

    pub fn udp_port(&self) -> u16 {
        self.get("udp_port").and_then(Value::as_integer).and_then(|p| u16::try_from(p).ok()).unwrap_or(0)
    }

    pub fn duration(&self, key: &str, default: Duration) -> Duration {
        self.str(key).and_then(|s| crate::time::parse_duration(&s).ok()).unwrap_or(default)
    }

    pub fn json_output(&self) -> bool {
        self.str("output").as_deref() == Some("json")
    }

    /// An on/off key: on unless it says off.
    pub fn switch(&self, key: &str) -> bool {
        self.str(key).as_deref() != Some("off")
    }

    /// An on/off key that is off unless it says on.
    pub fn switched_on(&self, key: &str) -> bool {
        self.str(key).as_deref() == Some("on")
    }

    pub fn machines_port(&self) -> u16 {
        self.get("machines.port").and_then(Value::as_integer).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(42461)
    }

    /// `machines.folders`: what `bridgey allow` added. An entry that is not text is left out, so it opens nothing.
    pub fn machine_folders(&self) -> Vec<String> {
        let list = self.table.get("machines").and_then(|m| m.get("folders")).and_then(Value::as_array);
        list.into_iter().flatten().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).collect()
    }

    /// Through `policy::add_folder` and `policy::remove_folder`, which check the folders.
    pub fn set_machine_folders(&mut self, folders: &[String]) -> Result<(), String> {
        let machines = self.table.entry("machines").or_insert_with(|| Value::Table(Table::new())).as_table_mut().ok_or("machines is not a table")?;
        machines.insert("folders".into(), Value::Array(folders.iter().cloned().map(Value::String).collect()));
        Ok(())
    }

    pub fn file_switches(&self) -> crate::files::Switches {
        crate::files::Switches { fast: self.switch("transfers.fast"), resume: self.switch("transfers.resume") }
    }

    /// `inbox.min_free`, or the default floor when it is unset or unreadable.
    pub fn min_free(&self) -> crate::files::MinFree {
        self.str("inbox.min_free").and_then(|v| crate::files::MinFree::parse(&v)).unwrap_or(crate::files::MinFree::Default)
    }

    /// `inbox.dir` with `~/` as the home folder.
    pub fn inbox_dir(&self) -> std::path::PathBuf {
        let raw = self.str("inbox.dir").unwrap_or_else(|| DEFAULT_INBOX.into());
        match raw.strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_else(|| "/".into()).join(rest),
            None => raw.into(),
        }
    }
}

/// The default name: the pretty hostname (`hostnamectl --pretty`; macOS: `scutil --get ComputerName`), else the
/// hostname.
pub fn default_device_name() -> String {
    let run = |cmd: &str, args: &[&str]| {
        std::process::Command::new(cmd)
            .args(args)
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let pretty = if cfg!(target_os = "macos") { run("scutil", &["--get", "ComputerName"]) } else { run("hostnamectl", &["--pretty"]) };
    let name = pretty
        .or_else(|| {
            std::fs::read_to_string("/etc/machine-info")
                .ok()
                .and_then(|t| t.lines().find_map(|l| l.strip_prefix("PRETTY_HOSTNAME=").map(|v| v.trim_matches('"').to_string())))
                .filter(|s| !s.is_empty())
        })
        .or_else(|| run("hostname", &[]))
        .unwrap_or_else(|| "bridgey server".into());
    name.chars().take(64).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_url_matches_the_edition() {
        let props = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../rr-edition.properties")).unwrap();
        let url = props.lines().find_map(|l| l.strip_prefix("CONNECT_CONTROL_URL=")).unwrap();
        assert_eq!(url, DEFAULT_CONTROL_URL);
    }

    #[test]
    fn set_and_get() {
        let mut c = Config { table: Table::new() };
        c.set("timeouts.connect", "20s").unwrap();
        c.set("udp_port", "42458").unwrap();
        assert!(c.bbr(), "on unless the person turns it off");
        c.set("transfers.bbr", "off").unwrap();
        assert!(!c.bbr());
        assert_eq!(c.duration("timeouts.connect", Duration::ZERO), Duration::from_secs(20));
        assert_eq!(c.udp_port(), 42458);
        // What is not text opens nothing, and the other settings of the section stay.
        c.set("machines.port", "42499").unwrap();
        c.set_machine_folders(&["/srv/a".into(), "~/b".into()]).unwrap();
        assert_eq!((c.machine_folders(), c.machines_port()), (vec!["/srv/a".to_string(), "~/b".to_string()], 42499));
        c = Config { table: "[machines]\nfolders = [\"/srv/a\", 7, \"\"]".parse().unwrap() };
        assert_eq!(c.machine_folders(), ["/srv/a"]);
        c = Config { table: "udp_port = 42458\n[machines]\nfolders = \"/\"\n[timeouts]\nconnect = \"20s\"".parse().unwrap() };
        assert!(c.machine_folders().is_empty());
        assert!(c.set("nope", "x").is_err());
        assert!(c.set("output", "xml").is_err());
        assert_eq!(c.control_url(), DEFAULT_CONTROL_URL);
        // File switches are on until turned off; the inbox defaults to ~/bridgey-inbox.
        assert_eq!(c.file_switches(), crate::files::Switches { fast: true, resume: true });
        assert!(c.switch("inbox.receive"));
        c.set("transfers.fast", "off").unwrap();
        c.set("inbox.receive", "off").unwrap();
        assert!(!c.file_switches().fast && c.file_switches().resume && !c.switch("inbox.receive"));
        assert!(c.set("transfers.resume", "maybe").is_err());
        assert!(c.inbox_dir().ends_with("bridgey-inbox"));
        assert!(c.set("inbox.dir", "relative/dir").is_err());
        c.set("inbox.dir", "/srv/in").unwrap();
        assert_eq!(c.inbox_dir(), std::path::PathBuf::from("/srv/in"));
        assert_eq!(c.min_free(), crate::files::MinFree::Default);
        c.set("inbox.min_free", "10%").unwrap();
        assert_eq!(c.min_free(), crate::files::MinFree::Percent(10.0));
        c.set("inbox.min_free", "500M").unwrap();
        assert_eq!(c.min_free(), crate::files::MinFree::Bytes(500 * 1024 * 1024));
        for bad in ["lots", "-1G", "120%", "2X", ""] {
            assert!(c.set("inbox.min_free", bad).is_err(), "{bad}");
        }
    }
}
