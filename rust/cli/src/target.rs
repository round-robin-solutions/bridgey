//! `MACHINE:FOLDER` on the command line (docs/cli-machines.md, "Commands"). Package C.
//!
//! A file name may have a colon in it too. What decides: `/`, `./`, `../` and `~/` start a local path, a colon after
//! a slash belongs to the path, and where a local path could stand a file that exists is that file. Anything else with
//! a colon names a machine. Names may have spaces; a machine whose name has a colon or a slash goes by its ID.

use crate::errors::CliError;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub machine: String,
    /// As written after the colon; empty is the home folder there.
    pub path: String,
}

impl Target {
    /// `MACHINE:PATH` by its form alone, whatever files there are here.
    pub fn parse(text: &str) -> Option<Target> {
        if text.starts_with(['/', '.', '~']) {
            return None;
        }
        let (machine, path) = text.split_once(':')?;
        if machine.trim().is_empty() || machine.contains('/') {
            return None;
        }
        Some(Target { machine: machine.trim().into(), path: path.into() })
    }

    /// Where files go: the home folder with a slash, so what is sent keeps its name.
    pub fn dest(&self) -> String {
        if self.path.is_empty() || self.path == "~" { "~/".into() } else { self.path.clone() }
    }

    /// What to list.
    pub fn folder(&self) -> String {
        if self.path.is_empty() { "~".into() } else { self.path.clone() }
    }
}

fn usage(message: String) -> CliError {
    CliError::new("usage", message)
}

fn exists(cwd: &Path, text: &str) -> bool {
    std::fs::symlink_metadata(cwd.join(text)).is_ok()
}

/// What `bridgey send` was asked: the paths here, and the machine they go to (None: the phone, as always).
#[derive(Debug, PartialEq, Eq)]
pub struct Send {
    pub sources: Vec<String>,
    pub to: Option<Target>,
    /// The last word, when it is a file here but could have been meant as a machine.
    pub ambiguous: Option<String>,
}

pub fn send(mut paths: Vec<String>, to: Option<&str>, cwd: &Path) -> Result<Send, CliError> {
    if let Some(to) = to {
        let target = Target::parse(to).ok_or_else(|| usage(format!("--to {to}: write MACHINE:FOLDER, for example --to \"MacBook Pro:Downloads\". MACHINE: alone is its home folder.")))?;
        return Ok(Send { sources: paths, to: Some(target), ambiguous: None });
    }
    let last = paths.last().cloned().unwrap_or_default();
    let Some(target) = Target::parse(&last) else { return Ok(Send { sources: paths, to: None, ambiguous: None }) };
    if exists(cwd, &last) {
        return Ok(Send { sources: paths, to: None, ambiguous: Some(last) });
    }
    paths.pop();
    if paths.is_empty() {
        return Err(usage(format!("{last} is no file here, and as a machine it leaves nothing to send. Write bridgey send PATH... MACHINE:FOLDER.")));
    }
    Ok(Send { sources: paths, to: Some(target), ambiguous: None })
}

/// Said with an error about `last`, a word read as a file here that also has the form of a machine.
pub fn read_as_file(last: &str) -> String {
    format!("{last} is a file here, so it was read as a file to send. For the machine write --to \"{last}\".")
}

/// Said when no machine has the name in `text`, which may be a mistyped file.
pub fn read_as_machine(text: &str) -> String {
    format!("{text} was read as MACHINE:FOLDER because no file here has that name. For a file write ./{text}.")
}

/// `bridgey get MACHINE:PATH... FOLDER`: the machine, the paths there, and where they go here.
pub fn get(mut args: Vec<String>, cwd: &Path) -> Result<(String, Vec<String>, String), CliError> {
    let dest = args.pop().unwrap_or_default();
    if let Some(t) = Target::parse(&dest).filter(|_| !exists(cwd, &dest)) {
        return Err(usage(format!("Say where to put it: the last word is a folder here, for example . for this one. {dest} was read as a path on {}. For a folder here with that name write ./{dest}.", t.machine)));
    }
    if args.is_empty() {
        return Err(usage(format!("{dest} is on this machine. Write bridgey get MACHINE:PATH... FOLDER.")));
    }
    let mut machine: Option<String> = None;
    let mut paths = Vec::new();
    for a in &args {
        let t = Target::parse(a).ok_or_else(|| usage(format!("{a} is on this machine, and get fetches from another one. Write MACHINE:PATH.")))?;
        if t.path.is_empty() {
            return Err(usage(format!("{a} names no path. Write {a}PATH, or {a}~ for the whole home folder.")));
        }
        match &machine {
            Some(m) if *m != t.machine => return Err(usage(format!("One machine at a time: {m} and {} need a command each.", t.machine))),
            _ => machine = Some(t.machine),
        }
        paths.push(t.path);
    }
    Ok((machine.unwrap_or_default(), paths, dest))
}

/// `bridgey ls MACHINE:[PATH]`.
pub fn ls(text: &str) -> Result<Target, CliError> {
    Target::parse(text).ok_or_else(|| usage(format!("{text}: write MACHINE:FOLDER, or MACHINE: for its home folder.")))
}

/// A path here as the background process needs it: from the root, without `.` or `..`. Links stay as they were typed
/// (the sender follows a named one once), except beneath `..`, which means the parent of the real folder.
pub fn absolute(text: &str, cwd: &Path, home: Option<&Path>) -> PathBuf {
    // A shell expands ~ itself. A program that starts bridgey without one gets the same folder.
    let expanded = match (text, home) {
        ("~", Some(h)) if !exists(cwd, text) => h.to_path_buf(),
        (t, Some(h)) if t.starts_with("~/") && !exists(cwd, "~") => h.join(t[2..].trim_start_matches('/')),
        _ => PathBuf::from(text),
    };
    let mut out = PathBuf::from("/");
    for part in cwd.join(expanded).components() {
        match part {
            Component::Normal(n) => out.push(n),
            Component::ParentDir => {
                if let Ok(real) = out.canonicalize() {
                    out = real;
                }
                out.pop();
            }
            _ => {}
        }
    }
    out
}

/// The files and folders to send, each of which must be here.
pub fn local_sources(sources: &[String], cwd: &Path, home: Option<&Path>) -> Result<Vec<String>, CliError> {
    sources
        .iter()
        .map(|s| {
            let path = absolute(s, cwd, home);
            if let Err(e) = std::fs::symlink_metadata(&path) {
                if let Some(t) = Target::parse(s) {
                    return Err(CliError::new("not_found", format!("{s} is not a file here. To fetch it from {} use bridgey get.", t.machine)));
                }
                let why = if e.kind() == std::io::ErrorKind::NotFound { "there is no such file or folder here".to_string() } else { e.to_string() };
                return Err(CliError::new("not_found", format!("{s}: {why}")));
            }
            text(&path)
        })
        .collect()
}

/// Where fetched files go. A slash at the end is kept: it means "into this folder", which need not exist yet.
pub fn local_dest(dest: &str, cwd: &Path, home: Option<&Path>) -> Result<String, CliError> {
    if dest.is_empty() {
        return Err(usage("The folder here is empty. Write . for this one.".into()));
    }
    let mut out = text(&absolute(dest, cwd, home))?;
    let into = dest.ends_with('/') || matches!(Path::new(dest).components().next_back(), Some(Component::CurDir | Component::ParentDir)) || dest.ends_with("/.");
    if into && !out.ends_with('/') {
        out.push('/');
    }
    Ok(out)
}

fn text(path: &Path) -> Result<String, CliError> {
    path.to_str().map(str::to_string).ok_or_else(|| usage(format!("{} is not a UTF-8 path, and those cannot be sent", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let d = std::env::temp_dir().join(format!("bridgey-target-{}", crate::crypto::uuid4()));
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    fn t(machine: &str, path: &str) -> Target {
        Target { machine: machine.into(), path: path.into() }
    }

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_machine_and_its_path_by_form() {
        assert_eq!(Target::parse("mac:~/Downloads"), Some(t("mac", "~/Downloads")));
        assert_eq!(Target::parse("MacBook Pro:My Files/2026: plans"), Some(t("MacBook Pro", "My Files/2026: plans")), "spaces, and only the first colon counts");
        assert_eq!(Target::parse("mac:"), Some(t("mac", "")));
        assert_eq!(t("mac", "").dest(), "~/");
        assert_eq!(t("mac", "").folder(), "~");
        for local in ["notes.txt", "./a:b", "../a:b", "/tmp/a:b", "~/a:b", "dir/a:b", ":x", " :x", ""] {
            assert_eq!(Target::parse(local), None, "{local}");
        }
    }

    #[test]
    fn a_file_with_a_colon_is_a_file() {
        let d = folder();
        std::fs::write(d.join("mac:notes"), "x").unwrap();
        let here = send(words(&["a.txt", "mac:notes"]), None, &d).unwrap();
        assert_eq!((here.to, here.sources.len(), here.ambiguous.as_deref()), (None, 2, Some("mac:notes")), "it exists, so it goes to the phone as before");
        assert!(read_as_file("mac:notes").contains("--to \"mac:notes\""));
        let named = send(words(&["a.txt"]), Some("mac:notes"), &d).unwrap();
        assert_eq!(named.to, Some(t("mac", "notes")), "--to always names a machine");
        let machine = send(words(&["a.txt", "mac:other"]), None, &d).unwrap();
        assert_eq!((machine.to, machine.sources), (Some(t("mac", "other")), words(&["a.txt"])));
        assert_eq!(send(words(&["./mac:other"]), None, &d).unwrap().to, None, "./ is always local");
        assert_eq!(send(words(&["a.txt", "b.txt"]), None, &d).unwrap().to, None, "no machine: the phone");
        assert_eq!(send(words(&["mac:other"]), None, &d).unwrap_err().exit, 2, "nothing to send");
        assert_eq!(send(words(&["a.txt"]), Some("mac"), &d).unwrap_err().exit, 2, "--to needs the colon");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn get_takes_one_machine_and_a_folder_here() {
        let d = folder();
        assert_eq!(get(words(&["my mac:a b.txt", "my mac:~/c", "."]), &d).unwrap(), ("my mac".into(), words(&["a b.txt", "~/c"]), ".".into()));
        for bad in [&["mac:a"][..], &["mac:a", "mac:b"], &["mac:a", "pc:b", "."], &["a.txt", "."], &["./mac:a", "."], &["mac:", "."], &["."]] {
            assert_eq!(get(words(bad), &d).unwrap_err().code, "usage", "{bad:?}");
        }
        std::fs::create_dir(d.join("mac:b")).unwrap();
        assert_eq!(get(words(&["mac:a", "mac:b"]), &d).unwrap().2, "mac:b", "a folder here that exists");
        assert_eq!(ls("mac:x").unwrap(), t("mac", "x"));
        assert!(ls("mac").is_err() && ls("/etc").is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn local_paths_are_made_absolute() {
        let d = folder();
        std::fs::create_dir_all(d.join("real/deep")).unwrap();
        std::fs::write(d.join("a file.txt"), "x").unwrap();
        std::os::unix::fs::symlink(d.join("real/deep"), d.join("link")).unwrap();
        let abs = |s: &str| absolute(s, &d, Some(Path::new("/home/me")));
        assert_eq!(abs("a file.txt"), d.join("a file.txt"));
        assert_eq!(abs("./real/./deep/"), d.join("real/deep"));
        assert_eq!(abs("."), d);
        assert_eq!(abs("link"), d.join("link"), "a named link keeps its name");
        assert_eq!(abs("link/.."), d.join("real"), ".. is the parent of the real folder");
        assert_eq!(abs("missing/../x"), d.join("x"));
        assert_eq!(abs("~/x"), Path::new("/home/me/x"));
        assert_eq!(abs("/a/b"), Path::new("/a/b"));
        assert_eq!(local_sources(&words(&["a file.txt", "link"]), &d, None).unwrap(), vec![d.join("a file.txt").display().to_string(), d.join("link").display().to_string()]);
        let e = local_sources(&words(&["nope"]), &d, None).unwrap_err();
        assert_eq!((e.code.as_str(), e.exit), ("not_found", 2));
        assert!(local_sources(&words(&["mac:nope"]), &d, None).unwrap_err().message.contains("bridgey get"));
        assert_eq!(local_dest("new/", &d, None).unwrap(), format!("{}/", d.join("new").display()), "the slash stays");
        assert_eq!(local_dest("new", &d, None).unwrap(), d.join("new").display().to_string());
        assert_eq!(local_dest(".", &d, None).unwrap(), format!("{}/", d.display()));
        assert_eq!(local_dest("/", &d, None).unwrap(), "/");
        assert!(local_dest("", &d, None).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }
}
