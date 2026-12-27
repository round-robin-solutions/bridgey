//! Self-update, the Windows way (rust/client/src/update.rs): the edition's channel feed (`linux` entry), then the
//! package's size, SHA-256 and the release key's Ed25519 signature checked before anything is installed, and only when
//! the person says Install. Bridgey ships as a .deb and an .rpm; the feed has one asset per format and architecture
//! (`deb-x86_64`, `rpm-aarch64`, ...). The checked package is installed with the system's own tool through pkexec (the
//! desktop's administrator prompt), then Bridgey restarts. A source build only says that a new version exists.

use std::io::Read;
use std::path::{Path, PathBuf};

use bridgey_core::update::{self, Offer};

use crate::edition;
use crate::paths;

/// Where the packages install the app.
pub const PACKAGE_BIN: &str = "/usr/bin/bridgey-linux";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Deb,
    Rpm,
}

impl Format {
    fn name(self) -> &'static str {
        match self {
            Format::Deb => "deb",
            Format::Rpm => "rpm",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "deb" => Some(Format::Deb),
            "rpm" => Some(Format::Rpm),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Source {
    pub feed_base: String,
    pub trusted_prefix: String,
    pub public_key: String,
    pub format: Option<Format>,
    pub current_build: u64,
    /// A test profile's stand-in for pkexec and the package tool: called with the package's path.
    pub installer: Option<String>,
}

pub fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        _ => "x86_64",
    }
}

/// The feed's key for this install: `deb-x86_64`, `rpm-aarch64`.
pub fn asset_key(format: Format) -> String {
    format!("{}-{}", format.name(), arch())
}

/// How this copy was installed: the packages write `package-format` (deb or rpm) beside the app's files.
fn installed_format() -> Option<Format> {
    std::fs::read_to_string(paths::resources().join("package-format")).ok().as_deref().and_then(Format::parse)
}

/// A .deb or .rpm install, not an AppImage.
pub fn from_package() -> bool {
    installed_format().is_some()
}

/// The edition's feeds, download prefix and release key. A test profile may point them at a local server and name
/// the package format and installer; a normal install never reads these overrides.
pub fn source() -> Source {
    let test = |name: &str| -> Option<String> { paths::is_separate_profile().then(|| std::env::var(name).ok()).flatten().filter(|v| !v.is_empty()) };
    let env = |name: &str, fallback: &str| -> String { test(name).unwrap_or_else(|| fallback.to_string()) };
    Source {
        feed_base: env("BRIDGEY_UPDATE_FEED_BASE", edition::UPDATE_FEED_BASE),
        trusted_prefix: env("BRIDGEY_UPDATE_TRUSTED_PREFIX", edition::UPDATE_ASSET_PREFIX),
        public_key: env("BRIDGEY_UPDATE_PUBLIC_KEY", edition::UPDATE_PUBLIC_KEY),
        format: test("BRIDGEY_PACKAGE_FORMAT").as_deref().map_or_else(installed_format, Format::parse),
        current_build: env("BRIDGEY_UPDATE_CURRENT_BUILD", "").parse().unwrap_or(edition::BUILD_NUMBER),
        installer: test("BRIDGEY_UPDATE_INSTALLER"),
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(600)))
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        .user_agent(format!("Bridgey-Linux/{}", edition::VERSION_NAME))
        .build()
        .into()
}

/// Asks the channel's feed (blocking: call it off the main loop). A source build looks for the .deb's entry, only to
/// say that a new version exists.
pub fn check(src: &Source, channel: &str) -> Result<Option<Offer>, String> {
    let url = format!("{}/{}.json", src.feed_base.trim_end_matches('/'), channel);
    let mut res = agent().get(&url).call().map_err(|e| e.to_string())?;
    let feed = res.body_mut().with_config().limit(1024 * 1024).read_to_string().map_err(|e| e.to_string())?;
    let key = asset_key(src.format.unwrap_or(Format::Deb));
    update::check_platform(&feed, "linux", edition::APP_ID, channel, &key, src.current_build, &src.trusted_prefix)
}

/// Whether Bridgey can install the update itself: it came from a package, and pkexec is there to ask for the password.
pub fn installable(src: &Source) -> bool {
    src.format.is_some() && (src.installer.is_some() || Path::new("/usr/bin/pkexec").exists())
}

/// Downloads the offer into the cache and checks it. `progress(bytes, total)` is called as it goes.
pub fn download(src: &Source, offer: &Offer, progress: &dyn Fn(u64, u64)) -> Result<PathBuf, String> {
    let dir = paths::cache_dir().join("update");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = offer.url.rsplit('/').next().filter(|n| !n.is_empty() && !n.contains("..")).unwrap_or("Bridgey.pkg");
    let path = dir.join(name);
    let mut res = agent().get(&offer.url).call().map_err(|e| e.to_string())?;
    let mut reader = res.body_mut().with_config().limit(update::MAX_SIZE + 1).reader();
    let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > offer.size {
            return Err("the download is larger than the feed says".into());
        }
        std::io::Write::write_all(&mut file, &buf[..n]).map_err(|e| e.to_string())?;
        progress(got, offer.size);
    }
    drop(file);
    update::verify_file(&path, &offer.sha256, offer.size, &offer.signature, &src.public_key).map_err(str::to_string)?;
    Ok(path)
}

/// The command that installs a checked package: the distribution's tool, which also brings any new dependency,
/// through pkexec.
pub fn install_command(format: Format, package: &Path, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
    let pkg = package.display().to_string();
    let tool: Vec<&str> = match format {
        Format::Deb if exists("/usr/bin/apt-get") => vec!["/usr/bin/apt-get", "install", "-y"],
        Format::Deb => vec!["/usr/bin/dpkg", "-i"],
        Format::Rpm if exists("/usr/bin/dnf") => vec!["/usr/bin/dnf", "install", "-y"],
        Format::Rpm if exists("/usr/bin/zypper") => vec!["/usr/bin/zypper", "--non-interactive", "install", "--allow-unsigned-rpm"],
        Format::Rpm => vec!["/usr/bin/rpm", "-U"],
    };
    std::iter::once("/usr/bin/pkexec").chain(tool).map(str::to_string).chain(std::iter::once(pkg)).collect()
}

/// Installs a checked package (blocking: the person answers the password prompt meanwhile). Returns the program to
/// restart.
pub fn install(src: &Source, package: &Path) -> Result<PathBuf, String> {
    let format = src.format.ok_or("this copy of Bridgey did not come from a package")?;
    let command = match &src.installer {
        Some(test) => vec![test.clone(), package.display().to_string()],
        None => install_command(format, package, &|p| Path::new(p).exists()),
    };
    let status = std::process::Command::new(&command[0]).args(&command[1..]).status().map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(package);
    if !status.success() {
        // pkexec exits 126 when the person cancels the prompt, 127 when they aren't allowed.
        return Err(match status.code() {
            Some(126) | Some(127) => "the update was not authorised".into(),
            _ => format!("the package tool failed ({status})"),
        });
    }
    Ok(PathBuf::from(PACKAGE_BIN))
}

/// Whether a check is due when Bridgey opens: at most every six hours.
pub fn due(last_check: u64, now: u64) -> bool {
    now.saturating_sub(last_check) >= 6 * 3600
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_wait_six_hours() {
        assert!(due(0, 1_800_000_000));
        assert!(!due(1_800_000_000, 1_800_000_000 + 3600));
        assert!(due(1_800_000_000, 1_800_000_000 + 6 * 3600));
    }

    #[test]
    fn packages_install_with_the_distributions_tool() {
        let pkg = Path::new("/tmp/b.deb");
        let all = |_: &str| true;
        let none = |_: &str| false;
        assert_eq!(install_command(Format::Deb, pkg, &all), ["/usr/bin/pkexec", "/usr/bin/apt-get", "install", "-y", "/tmp/b.deb"]);
        assert_eq!(install_command(Format::Deb, pkg, &none), ["/usr/bin/pkexec", "/usr/bin/dpkg", "-i", "/tmp/b.deb"]);
        assert_eq!(install_command(Format::Rpm, pkg, &all)[1], "/usr/bin/dnf");
        assert_eq!(install_command(Format::Rpm, pkg, &none)[1..3], ["/usr/bin/rpm", "-U"]);
        assert_eq!(asset_key(Format::Rpm), format!("rpm-{}", arch()));
    }
}
