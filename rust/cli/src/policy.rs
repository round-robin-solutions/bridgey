//! Which folders machines may use here (docs/cli-machines.md, "Folders"): the home folder and the folders added with
//! `bridgey allow`, never the blocked places. Package P.
//!
//! Every path comes from another machine, so nothing in it is trusted. `resolve` follows the links itself, finds the
//! allowed folder the result is in by the folder's identity on disk, and checks the result against the blocked places.
//! What happens between this check and the use is `SafeDir`'s part: it follows no link at all, and asks the same
//! `Rules` again for every name it touches.

use crate::config::Config;
use crate::errors::CliError;
use crate::safedir::SafeDir;
use bridgey_core::resume::valid_part;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// A path a machine may use: `rel` beneath `root`, an allowed folder with its links resolved. `rel` has no `..`, no
/// leading slash, and names no blocked place. It may not exist yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub root: PathBuf,
    pub rel: PathBuf,
}

impl Allowed {
    pub fn path(&self) -> PathBuf {
        self.root.join(&self.rel)
    }
}

/// Closed in the person's own home folder: every hidden file and folder at its top, commands on the PATH, and on a Mac the
/// Library. Programs keep their logins, settings and start files there, and no list of names has them all. Hidden files
/// further down are not meant: a project's `.git` or `.npmrc` goes with the project.
const HOME: &[&str] = &[
    ".*", "bin", "go/bin", "snap",
    #[cfg(target_os = "macos")]
    "Library",
];

/// Closed at the top of any other folder too, which may be a second home or a copy of one. Only what is clearly a key, a
/// password store, a browser profile or something that starts by itself, since most such folders are projects. In the
/// home folder these stay closed when the hidden folder around them was added. A `*` may stand for any part of the last
/// name.
const BLOCKED: &[&str] = &[
    // Keys, tokens and passwords.
    ".ssh", ".gnupg", ".aws", ".azure", ".kube", ".config/gcloud", ".config/gh", ".netrc",
    ".git-credentials", ".config/git/credentials", ".password-store",
    // Keyrings.
    ".local/share/keyrings", ".gnome2/keyrings", ".local/share/kwalletd", ".kde/share/apps/kwallet", ".kde4/share/apps/kwallet",
    ".pki", "Library/Keychains",
    // Password managers.
    ".op", ".config/op", ".config/1Password", ".1password", ".config/Bitwarden*", ".config/keepassxc", ".config/KeePass", ".keepass*",
    ".local/share/KeePass", ".config/Enpass", ".local/share/Enpass", ".config/Dashlane", ".lastpass", ".config/lastpass",
    ".local/share/lpass", ".config/lpass", ".lpass", ".config/Proton Pass", ".local/share/gopass", ".config/gopass", ".config/rbw",
    ".local/share/rbw", "Library/Application Support/1Password*", "Library/Application Support/Bitwarden*",
    "Library/Application Support/KeePassXC", "Library/Application Support/Dashlane", "Library/Application Support/LastPass",
    "Library/Application Support/Enpass", "Library/Application Support/Proton Pass", "Library/Application Support/com.apple.TCC",
    "Library/Containers/com.1password*", "Library/Containers/com.agilebits*", "Library/Containers/com.bitwarden*",
    "Library/Containers/com.dashlane*", "Library/Containers/com.lastpass*", "Library/Containers/in.sinew.Enpass*",
    "Library/Group Containers/*1password", "Library/Group Containers/*agilebits", "Library/Group Containers/*bitwarden*",
    "Library/Group Containers/*sinew.enpass*",
    // Browser profiles, Linux.
    ".mozilla", ".config/mozilla", ".config/google-chrome*", ".config/chromium*", ".config/BraveSoftware", ".config/microsoft-edge*",
    ".config/vivaldi*", ".config/opera*", ".config/thorium*", ".librewolf", ".config/librewolf", ".waterfox", ".zen", ".config/zen",
    ".floorp", ".tor-browser*", ".local/share/torbrowser", ".local/share/epiphany", ".config/epiphany", ".local/share/qutebrowser",
    ".config/qutebrowser", ".config/falkon", ".var/app/org.mozilla.*", ".var/app/com.google.Chrome*", ".var/app/org.chromium.*",
    ".var/app/com.brave.*", ".var/app/com.microsoft.Edge*", ".var/app/com.vivaldi.*", ".var/app/com.opera.*",
    ".var/app/io.gitlab.librewolf*", ".var/app/app.zen_browser.*", ".var/app/net.waterfox.*", ".var/app/one.ablaze.floorp",
    ".var/app/org.torproject.*", ".var/app/org.gnome.Epiphany", ".var/app/com.bitwarden.*", ".var/app/org.keepassxc.*",
    ".var/app/com.onepassword.*", ".var/app/org.gnome.World.Secrets", "snap/firefox", "snap/chromium", "snap/brave", "snap/opera*",
    "snap/vivaldi", "snap/bitwarden", "snap/bw", "snap/keepassxc", "snap/1password",
    // Browser profiles, Mac.
    "Library/Safari", "Library/Cookies", "Library/Containers/com.apple.Safari*", "Library/Group Containers/*com.apple.Safari*",
    "Library/Application Support/Google/Chrome*", "Library/Application Support/Chromium", "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge*", "Library/Application Support/Firefox", "Library/Application Support/Mozilla",
    "Library/Application Support/Arc", "Library/Application Support/Dia", "Library/Application Support/Vivaldi",
    "Library/Application Support/com.operasoftware.*", "Library/Application Support/Orion", "Library/Application Support/zen",
    "Library/Application Support/LibreWolf", "Library/Application Support/Waterfox", "Library/Application Support/Floorp",
    "Library/Application Support/TorBrowser*", "Library/Application Support/Comet", "Library/Containers/com.duckduckgo*",
    "Library/Group Containers/*com.duckduckgo*",
    // Startup items: a file put here runs by itself.
    ".config/autostart", ".config/autostart-scripts", ".config/systemd", ".local/share/systemd", ".local/share/dbus-1",
    ".config/plasma-workspace", ".config/upstart", "Library/LaunchAgents", "Library/LaunchDaemons", "Library/StartupItems",
    ".local/share/applications",
    // Shell and session start files.
    ".profile", ".bash*", ".zsh*", ".zprofile", ".zlogin", ".zlogout", ".oh-my-zsh", ".login", ".logout", ".cshrc", ".tcshrc", ".kshrc",
    ".mkshrc", ".inputrc", ".xprofile", ".xinitrc", ".xsession*", ".xsessionrc", ".pam_environment", ".config/fish", ".config/zsh",
    ".config/nushell", ".config/powershell", ".config/environment.d",
    // The Bridgey app's own data.
    "Library/Application Support/in.roundrobin.bridgey*",
];

/// Bridgey's own keys and trust records: no `bridgey allow` opens these.
const NEVER: &str = ".config/bridgey";

/// System folders that cannot be added as a whole. A folder inside one can, except in the trees below.
const SYSTEM: &[&str] = &[
    "/", "/bin", "/boot", "/cores", "/dev", "/etc", "/home", "/lib", "/lib32", "/lib64", "/libexec", "/nix", "/nix/store", "/opt", "/proc",
    "/run", "/sbin", "/snap", "/sys", "/usr", "/usr/bin", "/usr/include", "/usr/lib", "/usr/lib64", "/usr/libexec", "/usr/local",
    "/usr/local/bin", "/usr/local/lib", "/usr/local/sbin", "/usr/sbin", "/usr/share", "/var", "/var/lib", "/var/run", "/Applications",
    "/Library", "/Network", "/System", "/Users", "/Volumes", "/private", "/private/etc", "/private/var", "/System/Volumes/Data",
    "/System/Volumes/Data/Users",
];
const SYSTEM_TREES: &[&str] = &["/dev", "/proc", "/sys", "/System"];

/// Device and inode: the same folder under any spelling, letter case or mount.
pub type Id = (u64, u64);

const MAX_LINKS: usize = 40;
const MAX_PATH: usize = 4096;

fn id(path: &Path) -> Option<Id> {
    std::fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

/// One spelling for every name a file system may treat as the same: no case, no ligatures or long s (upper case first
/// takes those apart), and none of the invisible characters HFS+ skips. Every blocked name is ASCII, and this maps every
/// letter that is canonically or by case equal to an ASCII one, so no further Unicode tables are needed. It is used on
/// Linux as well: a home folder can be on a file system without letter case, and too much blocked is the safe side.
fn fold(name: &str) -> String {
    let skipped = |c: char| {
        matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}')
    };
    name.chars().filter(|c| !skipped(*c)).flat_map(char::to_uppercase).flat_map(char::to_lowercase).collect()
}

fn folded(path: &Path) -> Vec<String> {
    path.components().filter_map(|c| if let Component::Normal(n) = c { Some(fold(&n.to_string_lossy())) } else { None }).collect()
}

fn name_matches(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        // `*x*`: anywhere in the name.
        Some(("", rest)) if rest.ends_with('*') => name.contains(rest.trim_end_matches('*')),
        Some((start, end)) => name.len() >= start.len() + end.len() && name.starts_with(start) && name.ends_with(end),
    }
}

/// Follows every link in `rest` beneath `start`, which has none. The end may be missing, also behind a dangling link:
/// then the result is where it would be made. `..` counts only where links have been followed up to it.
fn follow(start: &Path, rest: &Path) -> io::Result<PathBuf> {
    fn parts(path: &Path) -> impl DoubleEndedIterator<Item = OsString> + '_ {
        path.components().filter(|c| matches!(c, Component::Normal(_) | Component::ParentDir)).map(|c| c.as_os_str().to_os_string())
    }
    let mut at = if rest.is_absolute() { PathBuf::from("/") } else { start.to_path_buf() };
    let mut todo: VecDeque<OsString> = parts(rest).collect();
    let (mut links, mut missing) = (0, false);
    while let Some(name) = todo.pop_front() {
        if name == ".." {
            if missing {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            at.pop();
            continue;
        }
        let next = at.join(&name);
        if missing {
            at = next;
            continue;
        }
        match std::fs::symlink_metadata(&next) {
            Ok(m) if m.file_type().is_symlink() => {
                links += 1;
                if links > MAX_LINKS {
                    return Err(io::Error::from_raw_os_error(libc::ELOOP));
                }
                let target = std::fs::read_link(&next)?;
                if target.is_absolute() {
                    at = PathBuf::from("/");
                }
                parts(&target).rev().for_each(|p| todo.push_front(p));
            }
            Ok(_) => at = next,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                missing = true;
                at = next;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(at)
}

/// The home folder and the places the environment moved.
#[derive(Clone, Debug, Default)]
struct Places {
    home: Option<PathBuf>,
    config: Option<PathBuf>,
    data: Option<PathBuf>,
    /// More of Bridgey's own places.
    own: Vec<PathBuf>,
}

impl Places {
    fn from_env() -> Places {
        let dir = |key: &str| std::env::var_os(key).map(PathBuf::from).filter(|p| p.is_absolute());
        let config = dir("XDG_CONFIG_HOME");
        let mut own: Vec<PathBuf> = config.iter().map(|c| c.join("bridgey")).collect();
        if let Ok(paths) = crate::paths::Paths::resolve(None) {
            own.extend([paths.root, paths.config]);
        }
        Places { home: dir("HOME"), config, data: dir("XDG_DATA_HOME"), own }
    }
}

/// Blocked names beneath one folder.
#[derive(Clone, Debug)]
struct Group {
    base: Vec<String>,
    never: bool,
    /// Empty: `base` itself is the place.
    names: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Rules {
    /// The home folder, its links followed.
    home: Option<PathBuf>,
    roots: Vec<PathBuf>,
    groups: Vec<Group>,
    /// The blocked places that exist, for a spelling or a mount the names above do not cover. True: never opened.
    ids: HashMap<Id, bool>,
}

impl Rules {
    fn build(places: &Places, roots: Vec<PathBuf>) -> Rules {
        let mut rules = Rules { roots, ..Rules::default() };
        let mut listed = HashMap::new();
        let home = places.home.as_deref().and_then(|h| follow(Path::new("/"), h).ok());
        rules.home = home.clone();
        if let Some(home) = &home {
            rules.block(home, HOME, false, &mut listed);
            rules.block(home, BLOCKED, false, &mut listed);
            rules.block(home, &[NEVER], true, &mut listed);
        }
        for (moved, usual) in [(&places.config, ".config/"), (&places.data, ".local/share/")] {
            if let Some(dir) = moved.as_deref().and_then(|d| follow(Path::new("/"), d).ok()) {
                let names: Vec<&str> = BLOCKED.iter().filter_map(|b| b.strip_prefix(usual)).collect();
                rules.block(&dir, &names, false, &mut listed);
                // `~/.config` under another name is as closed as `~/.config`.
                if let (Some(top), Some(name)) = (dir.parent(), dir.file_name().and_then(|n| n.to_str())) {
                    if !rules.holds_home(&dir) {
                        rules.block(top, &[name], false, &mut listed);
                    }
                }
            }
        }
        for own in &places.own {
            if let (Some(dir), Some(name)) = (own.parent().and_then(|p| follow(Path::new("/"), p).ok()), own.file_name().and_then(|n| n.to_str())) {
                rules.block(&dir, &[name], true, &mut listed);
            }
        }
        for root in rules.roots.clone() {
            if home.as_ref().is_none_or(|h| !root.starts_with(h)) {
                rules.block(&root, BLOCKED, false, &mut listed);
                rules.block(&root, &[NEVER], true, &mut listed);
            }
        }
        rules
    }

    /// Whether the home folder is `path` or in it: nothing may close that.
    fn holds_home(&self, path: &Path) -> bool {
        self.home.as_ref().is_some_and(|h| h.starts_with(path))
    }

    /// Whether `path` is in the home folder. New files there are for their owner alone.
    pub(crate) fn at_home(&self, path: &Path) -> bool {
        self.home.as_ref().is_none_or(|h| path.starts_with(h))
    }

    /// Blocks `names` beneath `base` (no links in it). Where a link is part of a place, or is the place, what it points
    /// to is blocked too, or `~/dotfiles/config/gh` would open what `~/.config/gh` closes.
    fn block(&mut self, base: &Path, names: &[&str], never: bool, listed: &mut HashMap<PathBuf, Vec<String>>) {
        let split: Vec<Vec<String>> = names.iter().map(|n| n.split('/').map(fold).collect()).collect();
        self.groups.push(Group { base: folded(base), never, names: split });
        for place in names {
            let parts: Vec<&str> = place.split('/').collect();
            let (last, folders) = parts.split_last().expect("a name");
            let mut at = base.to_path_buf();
            let mut there = true;
            for (i, folder) in folders.iter().enumerate() {
                let next = at.join(folder);
                match follow(&at, Path::new(folder)) {
                    Ok(real) => {
                        if real != next {
                            let rest = parts[i + 1..].iter().map(|p| fold(p)).collect();
                            self.groups.push(Group { base: folded(&real), never, names: vec![rest] });
                        }
                        at = real;
                    }
                    Err(_) => there = false,
                }
                if !there || id(&at).is_none() {
                    there = false;
                    break;
                }
            }
            // Other apps' containers are only matched by name: macOS asks the person when something looks into them.
            if !there || place.starts_with("Library/Containers/") || place.starts_with("Library/Group Containers/") {
                continue;
            }
            let found: Vec<String> = if last.contains('*') {
                let pattern = fold(last);
                let names = listed.entry(at.clone()).or_insert_with(|| {
                    std::fs::read_dir(&at).map(|d| d.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()).unwrap_or_default()
                });
                names.iter().filter(|n| name_matches(&pattern, &fold(n)) && !valid_part(n)).cloned().collect()
            } else {
                vec![last.to_string()]
            };
            for name in found {
                let Ok(real) = follow(&at, Path::new(&name)) else { continue };
                if self.holds_home(&real) {
                    continue;
                }
                if real != at.join(&name) {
                    self.groups.push(Group { base: folded(&real), never, names: vec![Vec::new()] });
                }
                if let Some(id) = id(&real) {
                    *self.ids.entry(id).or_default() |= never;
                }
            }
        }
    }

    /// Whether `path` (absolute, links followed) is a blocked place or in one. `ids` are the folders on the way to it and
    /// what is there itself, each with the number of names up to it.
    pub(crate) fn blocked(&self, path: &Path, ids: &[(usize, Id)]) -> bool {
        self.closed(path, ids).is_some()
    }

    /// The same, saying whether the place can never be opened.
    fn closed(&self, path: &Path, ids: &[(usize, Id)]) -> Option<bool> {
        let names = folded(path);
        let mut closed = None;
        let mut close = |never: bool, depth: usize| {
            if never || !self.added(path, depth) {
                closed = Some(never || closed == Some(true));
            }
        };
        for (depth, id) in ids {
            if let Some(never) = self.ids.get(id) {
                close(*never, *depth);
            }
        }
        for group in self.groups.iter().filter(|g| names.starts_with(&g.base)) {
            let rest = &names[group.base.len()..];
            // This command's own partials are hidden too, and land in the home folder like the files they become.
            let part = |p: &[String]| p.len() == 1 && rest.len() == 1 && p[0] == ".*" && valid_part(&rest[0]);
            for place in group.names.iter().filter(|p| p.len() <= rest.len() && p.iter().zip(rest).all(|(p, n)| name_matches(p, n)) && !part(p)) {
                close(group.never, group.base.len() + place.len());
            }
        }
        closed
    }

    /// Whether the blocked place that is the first `depth` names of `path` was added by name, or a folder inside it that
    /// `path` is in.
    fn added(&self, path: &Path, depth: usize) -> bool {
        self.roots.iter().any(|r| path.starts_with(r) && self::depth(r) >= depth)
    }
}

/// The identity of everything on the way to `path` that is there, for `Rules::blocked`.
fn ids_to(path: &Path) -> Vec<(usize, Id)> {
    path.ancestors().filter_map(|p| Some((depth(p), id(p)?))).collect()
}

/// How many names a full path has.
pub(crate) fn depth(path: &Path) -> usize {
    path.components().filter(|c| matches!(c, Component::Normal(_))).count()
}

/// A folder of `machines.folders`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    /// Why it is not in use now: gone, or a link since it was added.
    pub problem: Option<String>,
}

/// What `bridgey allow FOLDER` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    /// The folder with its links followed, as it is kept.
    pub path: PathBuf,
    /// It was allowed before, so nothing changed.
    pub already: bool,
    /// It is in a place that is blocked by default, such as `.ssh`. Worth a warning.
    pub sensitive: bool,
}

/// Why `path` (links followed, there) cannot be an allowed folder.
fn refused(path: &Path, rules: &Rules) -> Option<String> {
    let here = id(path);
    let names = folded(path);
    let same = |s: &&&str| names == folded(Path::new(s)) || (here.is_some() && here == id(Path::new(s)));
    if let Some(system) = SYSTEM.iter().find(same) {
        return Some(format!("{system} is a system folder; name the folder inside it that you need"));
    }
    if let Some(tree) = SYSTEM_TREES.iter().find(|t| names.starts_with(&folded(Path::new(t)))) {
        return Some(format!("{tree} belongs to the system"));
    }
    if rules.closed(path, &ids_to(path)) == Some(true) {
        return Some("Bridgey's own settings and keys are never shared".into());
    }
    None
}

/// `~`, `~/x` or `/x` as a path; anything else is None.
fn full(text: &str, home: Option<&Path>) -> Option<PathBuf> {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => home.map(|h| h.join(rest.trim_start_matches('/'))),
        _ => Some(PathBuf::from(text)).filter(|p| p.is_absolute()),
    }
}

fn check_folder(path: &Path, rules: &Rules) -> Option<String> {
    match std::fs::symlink_metadata(path) {
        Err(_) => Some("it is not there now".into()),
        Ok(_) if follow(Path::new("/"), path).ok().as_deref() != Some(path) => Some("it is a link now, or is behind one; remove it and add it again".into()),
        Ok(m) if !m.is_dir() => Some("it is not a folder".into()),
        Ok(_) => refused(path, rules),
    }
}

fn list_with(config: &Config, places: &Places) -> Vec<Folder> {
    let rules = Rules::build(places, Vec::new());
    let folder = |text: &String| {
        let path = full(text, places.home.as_deref());
        let problem = match &path {
            Some(path) => check_folder(path, &rules),
            None => Some("it is not a full path".into()),
        };
        Folder { path: path.unwrap_or_else(|| text.into()), problem }
    };
    config.machine_folders().iter().map(folder).collect()
}

/// The folders added with `bridgey allow`, for `bridgey allow` alone and for doctor. The home folder is not in it.
pub fn folders(config: &Config) -> Vec<Folder> {
    list_with(config, &Places::from_env())
}

fn typed(text: &str, places: &Places) -> Result<PathBuf, CliError> {
    if text.is_empty() {
        return Err(CliError::new("usage", "name a folder"));
    }
    full(text, places.home.as_deref())
        .or_else(|| std::env::current_dir().ok().map(|d| d.join(text)))
        .ok_or_else(|| CliError::new("usage", format!("{text}: use a full path")))
}

fn add_with(config: &mut Config, text: &str, places: &Places) -> Result<Added, CliError> {
    // The path goes into config.toml, which holds text.
    let path = std::fs::canonicalize(typed(text, places)?).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => CliError::new("not_found", format!("{text}: no such folder")),
        _ => CliError::new("usage", format!("{text}: {e}")),
    })?;
    if !path.is_dir() {
        return Err(CliError::new("usage", format!("{text} is not a folder")));
    }
    let bare = Rules::build(places, Vec::new());
    if let Some(why) = refused(&path, &bare) {
        return Err(CliError::new("path_not_allowed", format!("{text} cannot be allowed: {why}")));
    }
    let Some(kept) = path.to_str().map(str::to_string) else {
        return Err(CliError::new("usage", format!("{text}: the name is not readable text")));
    };
    let sensitive = bare.blocked(&path, &ids_to(&path));
    let mut all = config.machine_folders();
    let policy = Policy::with(places.clone(), &all.iter().map(PathBuf::from).collect::<Vec<_>>())?;
    let already = policy.find(&path).is_ok();
    if !already {
        // An entry that stopped working is replaced, not doubled.
        all.retain(|f| *f != kept);
        all.push(kept);
        config.set_machine_folders(&all)?;
    }
    Ok(Added { path, already, sensitive })
}

/// Adds a folder to `machines.folders`; the caller saves the config. `~/x`, `/x`, or beneath the current folder. Errors:
/// `not_found`, `usage`, `path_not_allowed`.
pub fn add_folder(config: &mut Config, text: &str) -> Result<Added, CliError> {
    add_with(config, text, &Places::from_env())
}

fn remove_with(config: &mut Config, text: &str, places: &Places) -> Result<PathBuf, CliError> {
    let path = typed(text, places)?;
    // As typed too: the folder may be gone, or a link by now.
    let real = std::fs::canonicalize(&path).ok();
    let all = config.machine_folders();
    let is_it = |f: &String| full(f, places.home.as_deref()).is_some_and(|f| f == path || Some(&f) == real.as_ref());
    let Some(gone) = all.iter().find(|f| is_it(f)).cloned() else {
        let home = places.home.as_deref().and_then(|h| std::fs::canonicalize(h).ok());
        return Err(match home.is_some() && real == home {
            true => CliError::new("usage", "the home folder is always allowed; bridgey trust and bridgey forget decide who may use it"),
            false => CliError::new("not_found", format!("{text} was not added; bridgey allow lists the folders that were")),
        });
    };
    config.set_machine_folders(&all.into_iter().filter(|f| !is_it(f)).collect::<Vec<_>>())?;
    Ok(gone.into())
}

/// Takes a folder out of `machines.folders`, also one that is gone; the caller saves the config. Errors: `not_found`,
/// `usage`.
pub fn remove_folder(config: &mut Config, text: &str) -> Result<PathBuf, CliError> {
    remove_with(config, text, &Places::from_env())
}

/// Load it for each request: it is cheap, and links and blocked places can change.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    home: PathBuf,
    places: Places,
    rules: Arc<Rules>,
}

impl Policy {
    pub fn load(config: &Config) -> Result<Policy, String> {
        let folders: Vec<PathBuf> = config.machine_folders().iter().map(PathBuf::from).collect();
        Policy::with(Places::from_env(), &folders)
    }

    /// A policy for any home folder, without the environment (tests).
    #[cfg(test)]
    pub fn new(home: &Path, folders: &[PathBuf]) -> Result<Policy, String> {
        Policy::with(Places { home: Some(home.into()), ..Places::default() }, folders)
    }

    /// A folder with a problem is left out. It must not stop the others.
    fn with(places: Places, folders: &[PathBuf]) -> Result<Policy, String> {
        let home = places.home.as_deref().ok_or("HOME is not set")?;
        let home = follow(Path::new("/"), home).map_err(|e| format!("{}: {e}", home.display()))?;
        if home == Path::new("/") || !home.is_dir() {
            return Err(format!("{} cannot be the home folder", home.display()));
        }
        let bare = Rules::build(&places, Vec::new());
        let mut roots = vec![home.clone()];
        for folder in folders {
            let folder = folder.to_str().and_then(|t| full(t, Some(&home)));
            roots.extend(folder.filter(|f| check_folder(f, &bare).is_none()));
        }
        let rules = Arc::new(Rules::build(&places, roots));
        Ok(Policy { home, places, rules })
    }

    /// `~/x`, `/abs/x`, or `x` (beneath the home folder), as the other machine wrote it. Errors: `path_blocked`,
    /// `path_not_allowed`, `usage`.
    pub fn resolve(&self, text: &str, access: Access) -> Result<Allowed, CliError> {
        if text.len() > MAX_PATH || text.chars().any(char::is_control) {
            return Err(CliError::new("usage", "a path is at most 4096 bytes, without control characters"));
        }
        // One answer for everything outside: whether it is there is not the other machine's business.
        let outside = || CliError::new("path_not_allowed", format!("{text} is not in a folder that machines may use here; bridgey allow FOLDER adds one"));
        if text.split('/').any(|p| p == "..") {
            return Err(CliError::new("path_not_allowed", format!("{text}: .. is not accepted in a path")));
        }
        let path = match full(text, Some(&self.home)) {
            Some(path) => path,
            None if text.starts_with('~') => return Err(CliError::new("usage", format!("{text}: only ~/ is known here; use ./{text} for a name that starts with ~"))),
            None => self.home.join(text),
        };
        let real = follow(Path::new("/"), &path).map_err(|_| outside())?;
        match self.find(&real) {
            Ok(at) => Ok(at),
            Err(false) => Err(outside()),
            Err(true) => {
                let verb = if access == Access::Read { "read" } else { "written" };
                Err(CliError::new("path_blocked", format!("{text} is a protected place and cannot be {verb} by other machines")))
            }
        }
    }

    /// Finds the allowed folder `real` (links followed) is in. Err(true): it is in one, and blocked.
    fn find(&self, real: &Path) -> Result<Allowed, bool> {
        // An allowed folder that is a link by now, or is behind one, is another folder than the one that was allowed.
        let same = |r: &&PathBuf| follow(Path::new("/"), r).is_ok_and(|now| now == **r);
        let roots: Vec<(Id, &PathBuf)> = self.rules.roots.iter().filter(same).filter_map(|r| Some((id(r)?, r))).collect();
        // The deepest one, by identity: the letter case and the Unicode form of `real` are the other machine's. The path
        // is then put together from the folder's own name, so a wrong match could still not lead out of it.
        let found = real.ancestors().find_map(|p| {
            let here = id(p)?;
            roots.iter().find(|(root, _)| *root == here).map(|(_, root)| (*root, p))
        });
        let (root, top) = found.ok_or(false)?;
        let at = Allowed { root: root.clone(), rel: real.strip_prefix(top).map_err(|_| false)?.to_path_buf() };
        if self.blocks(&at.path()) {
            return Err(true);
        }
        Ok(at)
    }

    /// Whether `path` (absolute, links followed) is a blocked place or in one.
    pub fn blocks(&self, path: &Path) -> bool {
        self.rules.blocked(path, &ids_to(path))
    }

    /// A folder the person at this machine named, such as where `bridgey get` puts things. It needs no permission, so it
    /// may be anywhere and may be missing. What the other machine then names beneath it is still kept out of the blocked
    /// places, unless the folder is itself in one. `path` is absolute.
    pub fn local(path: &Path) -> io::Result<Allowed> {
        if !path.is_absolute() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a full path"));
        }
        Ok(Allowed { root: follow(Path::new("/"), path)?, rel: PathBuf::new() })
    }

    /// Opens a folder `resolve` allowed. Unlike `SafeDir::open` it also knows the other added folders, so an added folder
    /// inside a blocked place can be reached from above.
    pub fn open(&self, at: &Allowed, create: bool) -> io::Result<SafeDir> {
        if self.rules.roots.contains(&at.root) {
            return SafeDir::open_with(at, create, self.rules.clone());
        }
        let mut roots = self.rules.roots.clone();
        roots.push(at.root.clone());
        SafeDir::open_with(at, create, Arc::new(Rules::build(&self.places, roots)))
    }
}

/// The rules for a folder opened without a `Policy`.
#[cfg(test)]
pub(crate) fn rules_for(root: &Path) -> Arc<Rules> {
    Arc::new(Rules::build(&Places::from_env(), vec![root.to_path_buf()]))
}

#[cfg(test)]
pub(crate) use tests::Temp;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    /// A temporary folder with its links followed (`/var` is a link on a Mac), gone at the end.
    pub(crate) struct Temp(pub PathBuf);

    impl Temp {
        pub(crate) fn new() -> Temp {
            let dir = std::env::temp_dir().join(format!("bridgey-cli-policy-{}", crate::crypto::uuid4()));
            fs::create_dir_all(dir.join("home")).unwrap();
            Temp(fs::canonicalize(dir).unwrap())
        }
        pub(crate) fn home(&self) -> PathBuf {
            self.0.join("home")
        }
        /// Makes a folder beneath the temporary one.
        pub(crate) fn dir(&self, rel: &str) -> PathBuf {
            fs::create_dir_all(self.0.join(rel)).unwrap();
            self.0.join(rel)
        }
        pub(crate) fn file(&self, rel: &str) -> PathBuf {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"x").unwrap();
            path
        }
        pub(crate) fn policy(&self, folders: &[PathBuf]) -> Policy {
            Policy::new(&self.home(), folders).unwrap()
        }
        fn places(&self) -> Places {
            Places { home: Some(self.home()), ..Places::default() }
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn code(policy: &Policy, text: &str) -> String {
        [Access::Read, Access::Write].map(|a| policy.resolve(text, a).map_or_else(|e| e.code, |_| "ok".into())).join(" ").replace("ok ok", "ok")
    }

    const BLOCKED_BOTH: &str = "path_blocked path_blocked";
    const OUTSIDE_BOTH: &str = "path_not_allowed path_not_allowed";

    #[test]
    fn paths_as_the_other_machine_writes_them() {
        let t = Temp::new();
        t.dir("home/docs");
        let p = t.policy(&[]);
        for (text, rel) in [("", ""), ("~", ""), ("~/", ""), ("docs", "docs"), ("~/docs/new/file", "docs/new/file"), ("./docs//x/", "docs/x"), ("./~odd", "~odd"), ("~//docs", "docs")] {
            assert_eq!(p.resolve(text, Access::Write).unwrap(), Allowed { root: t.home(), rel: rel.into() }, "{text}");
        }
        assert_eq!(p.resolve(t.home().join("docs/a").to_str().unwrap(), Access::Read).unwrap().path(), t.home().join("docs/a"));
        for text in ["~root/x", "a\0b", "a\nb", &"x/".repeat(3000)] {
            assert_eq!(code(&p, text), "usage usage", "{text:?}");
        }
        for text in ["..", "docs/../docs", "~/../x", "docs/..", "/", "/etc/passwd", "/nowhere/at/all", t.0.to_str().unwrap()] {
            assert_eq!(code(&p, text), OUTSIDE_BOTH, "{text}");
        }
        // A name that only starts like the home folder is another folder.
        t.dir("home2");
        assert_eq!(code(&p, t.0.join("home2/x").to_str().unwrap()), OUTSIDE_BOTH);
    }

    #[test]
    fn blocked_places_there_or_not() {
        let t = Temp::new();
        let p = t.policy(&[]);
        for text in [
            ".ssh", "~/.ssh/authorized_keys", ".gnupg/x", ".aws/credentials", ".config/gcloud/x", ".config/gh/hosts.yml", ".netrc", ".npmrc", ".local/bin/ls", "~/bin/x", ".gitconfig", ".vimrc", ".bashrc",
            ".bash_profile", ".zshenv", ".profile", ".config/fish/config.fish", ".config/environment.d/x.conf", ".config/autostart/x.desktop",
            ".config/systemd/user/x.service", ".local/share/applications/x.desktop", "Library/LaunchAgents/x.plist", "Library/Keychains/login.keychain-db",
            "Library/Application Support/Google/Chrome/Default/Cookies", "Library/Application Support/Google/Chrome Beta", ".mozilla/firefox",
            ".config/google-chrome-beta/x", "Library/Group Containers/2BUA8C4S2C.com.1password/x", ".config/bridgey/state/trust.json",
            "Library/Application Support/in.roundrobin.bridgey.mac/x", ".password-store/x.gpg", ".local/share/keyrings/login.keyring",
        ] {
            assert_eq!(code(&p, text), BLOCKED_BOTH, "{text}");
        }
        // No list: every hidden name at the top, the ones nobody thought of too.
        for text in [".config", ".config/ghostty/config", ".sshx", ".local/share", ".somebodys-new-tool/token", ".env", "go/bin/x", "snap/x"] {
            assert_eq!(code(&p, text), BLOCKED_BOTH, "{text}");
        }
        for text in ["projects/.npmrc", "projects/.git/config", "projects/.github/x", "projects/.ssh-notes", "projects/bin/x", "go/src/x", "bash", "bin2"] {
            assert_eq!(code(&p, text), "ok", "{text}");
        }
        assert_eq!(code(&p, "Library/Application Support"), if cfg!(target_os = "macos") { BLOCKED_BOTH } else { "ok" });
        // A partial on its way to the home folder itself, and nothing that only looks like one.
        assert_eq!(code(&p, ".bridgey-7e57d00d-0000-4000-8000-0000000000aa.part"), "ok");
        assert_eq!(code(&p, ".bridgey-x.part"), BLOCKED_BOTH);
    }

    #[test]
    fn letter_case_and_unicode_forms() {
        let t = Temp::new();
        let p = t.policy(&[]);
        // Kelvin sign, long s, sharp s, ligature, zero-width characters.
        for text in [".SSH/x", ".Ssh", ".\u{17f}\u{17f}h/x", ".\u{df}h", ".s\u{200d}sh/x", ".\u{feff}ssh", ".\u{212a}ube/config", ".CONFIG/Gh", ".ba\u{17f}hrc", ".con\u{fb01}g/gh", "library/launchagents/x"] {
            assert_eq!(code(&p, text), BLOCKED_BOTH, "{text:?}");
        }
        // The same once the place is there, when a Mac finds it under each of these names.
        t.dir("home/.ssh");
        for text in [".SSH/x", ".\u{17f}\u{17f}h/x", ".\u{df}h/x"] {
            assert_eq!(code(&t.policy(&[]), text), BLOCKED_BOTH, "{text:?}");
        }
        // An added folder under another spelling: the kept name wins where the system says it is the same folder.
        let added = t.dir("Caf\u{e9}");
        let p = t.policy(std::slice::from_ref(&added));
        let other = t.0.join("cafe\u{301}/x");
        if fs::symlink_metadata(other.parent().unwrap()).is_ok() {
            assert_eq!(p.resolve(other.to_str().unwrap(), Access::Read).unwrap(), Allowed { root: added, rel: "x".into() });
        } else {
            assert_eq!(code(&p, other.to_str().unwrap()), OUTSIDE_BOTH);
        }
    }

    #[test]
    fn links_are_followed_before_the_check() {
        let t = Temp::new();
        let (home, outside) = (t.home(), t.dir("outside"));
        t.dir("home/.ssh");
        t.dir("home/docs/deep");
        symlink(&outside, home.join("out")).unwrap();
        symlink("../../outside", home.join("docs/out")).unwrap();
        symlink(outside.join("missing"), home.join("dangling")).unwrap();
        symlink(".ssh", home.join("keys")).unwrap();
        symlink(".bashrc", home.join("start")).unwrap();
        symlink("docs/deep", home.join("short")).unwrap();
        symlink("loop", home.join("loop")).unwrap();
        symlink("nowhere/../../outside", home.join("tricky")).unwrap();
        t.file("home/plain");
        let p = t.policy(&[]);
        for text in ["out", "out/x", "docs/out/x/y", "dangling", "dangling/x", "loop", "loop/x", "tricky", "plain/x"] {
            assert_eq!(code(&p, text), OUTSIDE_BOTH, "{text}");
        }
        for text in ["keys", "keys/id", "start"] {
            assert_eq!(code(&p, text), BLOCKED_BOTH, "{text}");
        }
        assert_eq!(p.resolve("short/new", Access::Write).unwrap().rel, Path::new("docs/deep/new"));
    }

    #[test]
    fn what_a_blocked_link_points_to_is_blocked() {
        let t = Temp::new();
        t.dir("home/dotfiles/config/other");
        t.dir("home/dotfiles/ssh");
        symlink("dotfiles/ssh", t.home().join(".ssh")).unwrap();
        symlink("dotfiles/config", t.home().join(".config")).unwrap();
        symlink("dotfiles/bashrc", t.home().join(".bashrc")).unwrap();
        let p = t.policy(&[]);
        for text in ["dotfiles/ssh/x", ".ssh/x", "dotfiles/config/gh/x", ".config/gh", "dotfiles/config/autostart/x", "dotfiles/bashrc", "dotfiles/config/bridgey/x"] {
            assert_eq!(code(&p, text), BLOCKED_BOTH, "{text}");
        }
        assert_eq!(code(&p, "dotfiles/config/other/x"), BLOCKED_BOTH, "all of what .config is");
        assert_eq!(code(&p, "dotfiles/zshrc"), "ok");
        // A hidden link to the home folder, or to one above it, does not close everything.
        symlink(t.home(), t.home().join(".me")).unwrap();
        symlink("/", t.home().join(".top")).unwrap();
        assert_eq!(code(&t.policy(&[]), "docs/x"), "ok");
    }

    #[test]
    fn added_folders_open_what_they_name() {
        let t = Temp::new();
        let (data, keys, unit) = (t.dir("data"), t.dir("home/.ssh"), t.dir("home/.config/systemd/user"));
        t.dir("home/.config/bridgey/keys");
        let p = t.policy(&[data.clone(), keys.clone(), unit.clone(), t.home().join(".config/bridgey/keys")]);
        assert_eq!(p.resolve("~/.ssh/config", Access::Read).unwrap(), Allowed { root: keys, rel: "config".into() });
        assert_eq!(p.resolve(".config/systemd/user/x", Access::Read).unwrap().root, unit);
        assert_eq!(p.resolve(data.join("a/b").to_str().unwrap(), Access::Write).unwrap(), Allowed { root: data.clone(), rel: "a/b".into() });
        for text in [".config/systemd", ".config/systemd/system/x", ".aws", ".config/bridgey", ".config/bridgey/keys/x"] {
            assert_eq!(code(&p, text), BLOCKED_BOTH, "{text}");
        }
        // Another folder may be a second home: keys, browser data and what starts by itself stay closed. The rest of a
        // project does not.
        for name in [".ssh/x", ".gnupg/x", ".mozilla/x", ".bashrc", ".config/autostart/x", ".config/bridgey/x"] {
            assert_eq!(code(&p, data.join(name).to_str().unwrap()), BLOCKED_BOTH, "{name}");
        }
        for name in ["bin/x", ".npmrc", ".docker/x", ".github/x", ".env", ".config/x", ".gitconfig", "snap/x"] {
            assert_eq!(code(&p, data.join(name).to_str().unwrap()), "ok", "{name}");
        }
        // A hidden folder that was added opens as a whole, less the places of keys in it.
        let p = t.policy(&[t.home().join(".config")]);
        assert_eq!((code(&p, ".config/ghostty/x").as_str(), code(&p, ".config/gh/x").as_str(), code(&p, ".config/bridgey/x").as_str()), ("ok", BLOCKED_BOTH, BLOCKED_BOTH));
    }

    #[test]
    fn a_folder_replaced_by_a_link_is_out() {
        let t = Temp::new();
        let (work, inner) = (t.dir("work"), t.dir("up/inner"));
        let outside = t.dir("outside/inner");
        let folders = [work.clone(), inner.clone()];
        let before = t.policy(&folders);
        let file = work.join("x");
        assert_eq!(code(&before, file.to_str().unwrap()), "ok");
        fs::remove_dir(&work).unwrap();
        symlink(&outside, &work).unwrap();
        // In the middle of the path as well.
        fs::rename(t.0.join("up"), t.0.join("up.old")).unwrap();
        symlink(t.0.join("outside"), t.0.join("up")).unwrap();
        for p in [before, t.policy(&folders)] {
            for text in [&file, &outside.join("x"), &inner.join("x")] {
                assert_eq!(code(&p, text.to_str().unwrap()), OUTSIDE_BOTH, "{text:?}");
            }
        }
    }

    #[test]
    fn add_list_and_remove() {
        let t = Temp::new();
        let (data, places) = (t.dir("data"), t.places());
        let mut c = Config { table: Default::default() };
        let text = data.to_str().unwrap();
        assert_eq!(add_with(&mut c, text, &places).unwrap(), Added { path: data.clone(), already: false, sensitive: false });
        assert!(add_with(&mut c, &format!("{text}/"), &places).unwrap().already);
        t.dir("data/in");
        t.dir("home/docs");
        assert!(add_with(&mut c, &format!("{text}/in"), &places).unwrap().already);
        assert!(add_with(&mut c, "~/docs", &places).unwrap().already);
        t.dir("home/.ssh");
        assert_eq!(add_with(&mut c, "~/.ssh", &places).unwrap(), Added { path: t.home().join(".ssh"), already: false, sensitive: true });
        // Kept with its links followed.
        symlink(t.dir("real"), t.0.join("alias")).unwrap();
        assert_eq!(add_with(&mut c, t.0.join("alias").to_str().unwrap(), &places).unwrap().path, t.0.join("real"));
        assert_eq!(c.machine_folders().len(), 3);

        t.dir("home/.config/bridgey/state");
        let plain = t.file("plain");
        for (text, code) in [
            ("", "usage"), (plain.to_str().unwrap(), "usage"), ("~/none", "not_found"), ("/", "path_not_allowed"), ("/etc", "path_not_allowed"),
            ("/usr", "path_not_allowed"), ("/usr/../etc/", "path_not_allowed"), ("/dev", "path_not_allowed"), ("~/.config/bridgey", "path_not_allowed"),
            ("~/.config/bridgey/state", "path_not_allowed"),
        ] {
            assert_eq!(add_with(&mut c, text, &places).unwrap_err().code, code, "{text}");
        }
        #[cfg(target_os = "macos")]
        for text in ["/System", "/Library", "/system/library", "/Users", "/private/etc", "/System/Volumes/Data"] {
            assert_eq!(add_with(&mut c, text, &places).unwrap_err().code, "path_not_allowed", "{text}");
        }
        assert_eq!(c.machine_folders().len(), 3);

        // Written by hand, or gone since: listed with the reason, not in use, and still removable.
        fs::remove_dir(t.0.join("real")).unwrap();
        c.set_machine_folders(&[c.machine_folders(), vec!["/".into(), "relative".into()]].concat()).unwrap();
        let problems: Vec<bool> = list_with(&c, &places).iter().map(|f| f.problem.is_some()).collect();
        assert_eq!(problems, [false, false, true, true, true]);
        let p = Policy::with(places.clone(), &c.machine_folders().iter().map(PathBuf::from).collect::<Vec<_>>()).unwrap();
        assert_eq!(p.rules.roots.len(), 3);
        assert_eq!(code(&p, "/etc/hosts"), OUTSIDE_BOTH);
        for text in [t.0.join("real").to_str().unwrap(), "/", "~/.ssh", text] {
            remove_with(&mut c, text, &places).unwrap();
        }
        assert_eq!(c.machine_folders(), ["relative"]);
        assert_eq!(remove_with(&mut c, text, &places).unwrap_err().code, "not_found");
        assert_eq!(remove_with(&mut c, "~", &places).unwrap_err().code, "usage");
    }

    #[test]
    fn moved_settings_folders_are_blocked_where_they_are() {
        let t = Temp::new();
        let config = t.dir("home/cfg");
        let p = Policy::with(Places { config: Some(config.clone()), own: vec![config.join("bridgey")], ..t.places() }, &[]).unwrap();
        for text in ["cfg/gh/x", "cfg/bridgey/config.toml", ".config/gh"] {
            assert_eq!(code(&p, text), BLOCKED_BOTH, "{text}");
        }
        assert_eq!(code(&p, "cfg/other"), BLOCKED_BOTH, "as closed as ~/.config");
        assert!(Policy::with(Places::default(), &[]).is_err());
        assert!(Policy::new(Path::new("/"), &[]).is_err());
        assert_eq!(code(&Policy::default(), "/tmp/x"), OUTSIDE_BOTH);
    }
}
