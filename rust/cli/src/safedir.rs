//! Folder handles beneath an allowed root that never follow a link out of it (docs/cli-machines.md). Package P.
//!
//! Every step goes through a handle on the folder before it (`openat` and its family) and takes one name, with
//! `O_NOFOLLOW`. So a link swapped in after the policy looked, also in the middle of a path, is an error and never a way
//! out. Every name is asked about again too: a handle on the home folder does not open `.ssh`.

use crate::policy::{depth, rules_for, Allowed, Id, Rules};
use std::collections::BinaryHeap;
use std::ffi::{CStr, CString, OsStr};
use std::fs::{File, FileTimes, Permissions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Link,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub mtime_ms: u64,
    /// The owner may run it.
    pub exec: bool,
}

/// An open folder. Every name passed in is one path component.
pub struct SafeDir {
    fd: OwnedFd,
    path: PathBuf,
    rules: Arc<Rules>,
}

/// Opens a folder only to go through it, so a folder above that may not be listed (`/home` on some servers) is no
/// obstacle.
#[cfg(target_os = "linux")]
const PASS: libc::c_int = libc::O_PATH;
#[cfg(not(target_os = "linux"))]
const PASS: libc::c_int = libc::O_SEARCH;

#[derive(Debug)]
struct Blocked;

impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a protected place that other machines cannot use")
    }
}

impl std::error::Error for Blocked {}

fn blocked() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, Blocked)
}

/// Whether the error means `path_blocked`: the policy refused, not the system.
pub fn is_blocked(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|e| e.is::<Blocked>())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// One name: not empty, no slash, no `.` or `..`, no NUL.
fn one_name(name: &OsStr) -> io::Result<CString> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(invalid("not a single name"));
    }
    CString::new(bytes).map_err(|_| invalid("a name with a NUL"))
}

/// Runs a system call again when a signal cut it short.
fn call(mut f: impl FnMut() -> libc::c_int) -> io::Result<libc::c_int> {
    loop {
        let r = f();
        if r >= 0 {
            return Ok(r);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

fn open_at(dir: &OwnedFd, name: &CStr, flags: libc::c_int, mode: libc::c_uint) -> io::Result<OwnedFd> {
    let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let fd = call(|| unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, mode) })?;
    // The descriptor is new and only ours.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

struct Stat {
    entry: Entry,
    id: Id,
}

// The field types differ between Linux and Mac.
#[allow(clippy::unnecessary_cast)]
fn stat_at(dir: &OwnedFd, name: &CStr) -> io::Result<Option<Stat>> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    match call(|| unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) }) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        r => r?,
    };
    let mode = st.st_mode as u32;
    let kind = match mode & libc::S_IFMT as u32 {
        m if m == libc::S_IFREG as u32 => Kind::File,
        m if m == libc::S_IFDIR as u32 => Kind::Dir,
        m if m == libc::S_IFLNK as u32 => Kind::Link,
        _ => Kind::Other,
    };
    let entry = Entry {
        name: name.to_string_lossy().into_owned(),
        kind,
        size: if kind == Kind::File { st.st_size.max(0) as u64 } else { 0 },
        mtime_ms: (st.st_mtime as i64).saturating_mul(1000).saturating_add(st.st_mtime_nsec as i64 / 1_000_000).max(0) as u64,
        exec: kind == Kind::File && mode & 0o100 != 0,
    };
    Ok(Some(Stat { entry, id: (st.st_dev as u64, st.st_ino as u64) }))
}

/// Moves `from` to `to` only when there is no `to`, as one step of the system.
#[cfg(target_os = "linux")]
fn rename_new(dir: &OwnedFd, from: &CStr, to: &CStr) -> io::Result<()> {
    // By number: the release is built with a musl that has no renameat2 function.
    let fd = dir.as_raw_fd();
    call(|| unsafe { libc::syscall(libc::SYS_renameat2, fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_NOREPLACE) as libc::c_int }).map(|_| ())
}
#[cfg(not(target_os = "linux"))]
fn rename_new(dir: &OwnedFd, from: &CStr, to: &CStr) -> io::Result<()> {
    let fd = dir.as_raw_fd();
    call(|| unsafe { libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_EXCL) }).map(|_| ())
}

fn rename_over(dir: &OwnedFd, from: &CStr, to: &CStr) -> io::Result<()> {
    let fd = dir.as_raw_fd();
    call(|| unsafe { libc::renameat(fd, from.as_ptr(), fd, to.as_ptr()) }).map(|_| ())
}

fn unlink(dir: &OwnedFd, name: &CStr) -> io::Result<()> {
    call(|| unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) }).map(|_| ())
}

/// `rename_new` for a file system that has no such rename (FAT, some network folders). Both ways let the system refuse
/// an existing name: a second name for the file, or an empty file that holds the name until the real one takes it.
fn rename_new_slowly(dir: &OwnedFd, from: &CStr, to: &CStr) -> io::Result<()> {
    let fd = dir.as_raw_fd();
    match call(|| unsafe { libc::linkat(fd, from.as_ptr(), fd, to.as_ptr(), 0) }) {
        Ok(_) => return unlink(dir, from),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {}
    }
    open_at(dir, to, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)?;
    rename_over(dir, from, to).inspect_err(|_| {
        let _ = unlink(dir, to);
    })
}

fn unsupported(e: &io::Error) -> bool {
    e.raw_os_error().is_some_and(|c| [libc::EINVAL, libc::ENOSYS, libc::ENOTSUP, libc::EOPNOTSUPP].contains(&c))
}

/// Closes the listing on every way out.
struct Listing(*mut libc::DIR);

impl Drop for Listing {
    fn drop(&mut self) {
        unsafe { libc::closedir(self.0) };
    }
}

fn clear_errno() {
    #[cfg(target_os = "linux")]
    unsafe {
        *libc::__errno_location() = 0
    };
    #[cfg(not(target_os = "linux"))]
    unsafe {
        *libc::__error() = 0
    };
}

impl SafeDir {
    /// Opens `at` (a folder), making missing folders 0700 when `create`. Knows `at.root` as the only added folder; with a
    /// `Policy` at hand use `Policy::open`.
    pub fn open(at: &Allowed, create: bool) -> io::Result<SafeDir> {
        SafeDir::open_with(at, create, rules_for(&at.root))
    }

    pub(crate) fn open_with(at: &Allowed, create: bool, rules: Arc<Rules>) -> io::Result<SafeDir> {
        if !at.root.is_absolute() {
            return Err(invalid("not a full path"));
        }
        // From the very top: a link swapped in above the allowed folder is refused as well.
        let top = call(|| unsafe { libc::open(c"/".as_ptr(), PASS | libc::O_DIRECTORY | libc::O_CLOEXEC) })?;
        let top = SafeDir { fd: unsafe { OwnedFd::from_raw_fd(top) }, path: PathBuf::from("/"), rules };
        let beneath = at.root.strip_prefix("/").map_err(|_| invalid("not a full path"))?;
        top.walk(&beneath.join(&at.rel), create)
    }

    /// A folder beneath this one, component by component.
    pub fn sub(&self, rel: &Path, create: bool) -> io::Result<SafeDir> {
        self.walk(rel, create)
    }

    fn walk(&self, rel: &Path, create: bool) -> io::Result<SafeDir> {
        if rel.is_absolute() || rel.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
            return Err(invalid("not a path beneath the folder"));
        }
        let target: PathBuf = self.path.join(rel).components().collect();
        // Before anything is made on the way.
        if self.rules.blocked(&target, &[]) {
            return Err(blocked());
        }
        let mut fd = self.fd.try_clone()?;
        let mut path = self.path.clone();
        for part in rel.components().filter(|c| matches!(c, Component::Normal(_))) {
            let name = one_name(part.as_os_str())?;
            let flags = PASS | libc::O_DIRECTORY;
            fd = match open_at(&fd, &name, flags, 0) {
                Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                    match call(|| unsafe { libc::mkdirat(fd.as_raw_fd(), name.as_ptr(), 0o700) }) {
                        // Another file of the same batch may have made it just now.
                        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                        _ => open_at(&fd, &name, flags, 0)?,
                    }
                }
                r => r?,
            };
            path.push(part);
            // What was really opened, whatever its name looks like.
            let id = id_of(&fd)?;
            if self.rules.blocked(&target, &[(depth(&path), id)]) {
                return Err(blocked());
            }
        }
        Ok(SafeDir { fd, path: target, rules: self.rules.clone() })
    }

    /// Where it is, for display and for the transfer code's partials. Opening files through this path gives up what the
    /// handle protects; use `create_new`, `open_file` and `reopen`.
    pub fn path(&self) -> PathBuf {
        self.path.clone()
    }

    /// Whether `name` in this folder is a blocked place, to mark it in a list. Using it is refused anyway.
    pub fn blocks(&self, name: &str) -> bool {
        match self.look(OsStr::new(name)) {
            Ok(_) => false,
            Err(e) => is_blocked(&e),
        }
    }

    /// The checked name, and what is there now.
    fn look(&self, name: &OsStr) -> io::Result<(CString, Option<Stat>)> {
        let c = one_name(name)?;
        let path = self.path.join(name);
        if self.rules.blocked(&path, &[]) {
            return Err(blocked());
        }
        let there = stat_at(&self.fd, &c)?;
        if there.as_ref().is_some_and(|s| self.rules.blocked(&path, &[(depth(&path), s.id)])) {
            return Err(blocked());
        }
        Ok((c, there))
    }

    /// What is in it, sorted by name, at most `max` entries; true when there were more.
    pub fn list(&self, max: usize) -> io::Result<(Vec<Entry>, bool)> {
        self.list_after(None, max)
    }

    /// The same, from the first name after `after` on, for a list in pages. Blocked places are in it; see `blocks`. A name
    /// that is not UTF-8 cannot be asked for, so it is shown as well as it can be, as `Kind::Other`.
    pub fn list_after(&self, after: Option<&str>, max: usize) -> io::Result<(Vec<Entry>, bool)> {
        // A handle of its own: the place in the list belongs to the handle.
        let fd = open_at(&self.fd, c".", libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        let dir = unsafe { libc::fdopendir(fd.as_raw_fd()) };
        if dir.is_null() {
            return Err(io::Error::last_os_error());
        }
        // The listing closes it from here on.
        std::mem::forget(fd);
        let dir = Listing(dir);
        // The first `max` names, never more than that in memory.
        let mut names: BinaryHeap<CString> = BinaryHeap::new();
        let mut more = false;
        loop {
            clear_errno();
            let entry = unsafe { libc::readdir(dir.0) };
            if entry.is_null() {
                match io::Error::last_os_error() {
                    e if e.raw_os_error() == Some(0) => break,
                    e => return Err(e),
                }
            }
            let name = unsafe { CStr::from_ptr(std::ptr::addr_of!((*entry).d_name).cast()) };
            let bytes = name.to_bytes();
            if bytes == b"." || bytes == b".." || after.is_some_and(|a| bytes <= a.as_bytes()) {
                continue;
            }
            names.push(name.to_owned());
            if names.len() > max {
                names.pop();
                more = true;
            }
        }
        let mut entries = Vec::with_capacity(names.len());
        for name in names.into_sorted_vec() {
            // None: gone since.
            if let Some(mut stat) = stat_at(&self.fd, &name)? {
                if name.to_str().is_err() {
                    stat.entry.kind = Kind::Other;
                }
                entries.push(stat.entry);
            }
        }
        Ok((entries, more))
    }

    /// One entry, a link not followed; None when there is none.
    pub fn stat(&self, name: &str) -> io::Result<Option<Entry>> {
        Ok(self.look(OsStr::new(name))?.1.map(|s| s.entry))
    }

    /// An existing plain file for reading, never through a link.
    pub fn open_file(&self, name: &str) -> io::Result<File> {
        self.open_plain(name, libc::O_RDONLY).map(|(file, _)| file)
    }

    /// An existing plain file for reading and writing, to go on with a partial. A file with a second name elsewhere is
    /// refused, since writing would change that one too.
    pub fn reopen(&self, name: &str) -> io::Result<File> {
        match self.open_plain(name, libc::O_RDWR)? {
            (file, 1) => Ok(file),
            _ => Err(invalid("the file has other names")),
        }
    }

    fn open_plain(&self, name: &str, flags: libc::c_int) -> io::Result<(File, u64)> {
        // Looked at first, because opening a device can already do something.
        let (c, there) = self.look(OsStr::new(name))?;
        match there {
            None => return Err(io::ErrorKind::NotFound.into()),
            Some(s) if s.entry.kind != Kind::File => return Err(invalid("not a plain file")),
            Some(_) => {}
        }
        // It can be another one by now: without O_NONBLOCK a FIFO would hold this thread until someone writes to it.
        let file = File::from(open_at(&self.fd, &c, flags | libc::O_NONBLOCK | libc::O_NOCTTY, 0)?);
        let m = file.metadata()?;
        if !m.is_file() {
            return Err(invalid("not a plain file"));
        }
        let path = self.path.join(name);
        if self.rules.blocked(&path, &[(depth(&path), (m.dev(), m.ino()))]) {
            return Err(blocked());
        }
        let now = call(|| unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) })?;
        call(|| unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, now & !libc::O_NONBLOCK) })?;
        Ok((file, m.nlink()))
    }

    /// A new file, 0600, never through a link and never over an existing name.
    pub fn create_new(&self, name: &str) -> io::Result<File> {
        let (c, _) = self.look(OsStr::new(name))?;
        Ok(File::from(open_at(&self.fd, &c, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL, 0o600)?))
    }

    /// Moves `from` in this folder to `to` in this folder. Without `replace` an existing `to` is an AlreadyExists error,
    /// checked by the system in the same step. With `replace`, only a plain file is replaced.
    pub fn rename(&self, from: &str, to: &str, replace: bool) -> io::Result<()> {
        let (from, source) = self.look(OsStr::new(from))?;
        let (to, there) = self.look(OsStr::new(to))?;
        match source.map(|s| s.entry.kind) {
            None => return Err(io::ErrorKind::NotFound.into()),
            Some(Kind::File) => {}
            Some(_) => return Err(invalid("not a plain file")),
        }
        match there.map(|s| s.entry.kind) {
            // A link that takes the place now is replaced itself; the system does not follow it. A folder is refused.
            Some(Kind::File) if replace => return rename_over(&self.fd, &from, &to),
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None => {}
        }
        match rename_new(&self.fd, &from, &to) {
            Err(e) if unsupported(&e) => rename_new_slowly(&self.fd, &from, &to),
            r => r,
        }
    }

    /// Sets the modified time and the owner's executable bit (0600 or 0700) on an open file.
    pub fn set_meta(file: &File, mtime_ms: u64, exec: bool) -> io::Result<()> {
        // The number is the other machine's; no system keeps a time past i64 seconds.
        let time = i64::try_from(mtime_ms).ok().and_then(|_| UNIX_EPOCH.checked_add(Duration::from_millis(mtime_ms)));
        let times = FileTimes::new().set_modified(time.ok_or_else(|| invalid("not a time"))?);
        file.set_permissions(Permissions::from_mode(if exec { 0o700 } else { 0o600 }))?;
        file.set_times(times)
    }

    /// Removes a plain file.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        match self.look(OsStr::new(name))? {
            (_, None) => Err(io::ErrorKind::NotFound.into()),
            (c, Some(s)) if s.entry.kind == Kind::File => unlink(&self.fd, &c),
            _ => Err(invalid("not a plain file")),
        }
    }
}

/// The identity of an open folder.
#[allow(clippy::unnecessary_cast)]
fn id_of(fd: &OwnedFd) -> io::Result<Id> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    call(|| unsafe { libc::fstat(fd.as_raw_fd(), &mut st) })?;
    Ok((st.st_dev as u64, st.st_ino as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{Access, Policy, Temp};
    use std::fs;
    use std::io::{Read, Write};
    use std::os::unix::fs::symlink;

    fn home(t: &Temp) -> SafeDir {
        let p = t.policy(&[]);
        p.open(&p.resolve("~", Access::Write).unwrap(), false).unwrap()
    }

    fn kind<T>(r: io::Result<T>) -> io::ErrorKind {
        r.err().expect("an error").kind()
    }

    fn put(dir: &SafeDir, name: &str, text: &str) {
        dir.create_new(name).unwrap().write_all(text.as_bytes()).unwrap();
    }

    fn fifo(path: &Path) {
        let c = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }

    #[test]
    fn opens_and_makes_folders() {
        let t = Temp::new();
        let p = t.policy(&[]);
        let at = p.resolve("a/b/c", Access::Write).unwrap();
        assert_eq!(kind(p.open(&at, false)), io::ErrorKind::NotFound);
        let dir = p.open(&at, true).unwrap();
        assert_eq!(dir.path(), t.home().join("a/b/c"));
        assert_eq!(fs::metadata(t.home().join("a")).unwrap().mode() & 0o7777, 0o700);
        put(&dir, "f", "x");
        // Without a policy at hand, and from a folder above.
        assert!(SafeDir::open(&at, false).unwrap().stat("f").unwrap().is_some());
        assert!(home(&t).sub(Path::new("a/./b/c/"), false).unwrap().stat("f").unwrap().is_some());
        for bad in ["..", "a/../..", "/etc", "a/b/c/f"] {
            assert!(home(&t).sub(Path::new(bad), true).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_name_is_one_component() {
        let t = Temp::new();
        let dir = home(&t);
        for bad in ["", ".", "..", "a/b", "/etc", "a\0b", "a/"] {
            assert_eq!(kind(dir.stat(bad)), io::ErrorKind::InvalidInput, "{bad:?}");
            assert_eq!(kind(dir.open_file(bad)), io::ErrorKind::InvalidInput, "{bad:?}");
            assert_eq!(kind(dir.create_new(bad)), io::ErrorKind::InvalidInput, "{bad:?}");
            assert_eq!(kind(dir.remove(bad)), io::ErrorKind::InvalidInput, "{bad:?}");
            assert_eq!(kind(dir.rename("x", bad, true)), io::ErrorKind::InvalidInput, "{bad:?}");
        }
    }

    #[test]
    fn a_link_swapped_in_after_the_check_leads_nowhere() {
        let t = Temp::new();
        let outside = t.dir("outside/in");
        let p = t.policy(&[]);
        t.dir("home/work/in");
        let deep = p.resolve("work/in/new", Access::Write).unwrap();
        let work = p.open(&p.resolve("work", Access::Write).unwrap(), false).unwrap();
        // The folder in the middle, the last one, and the allowed folder itself.
        fs::rename(t.home().join("work"), t.home().join("moved")).unwrap();
        symlink(t.0.join("outside"), t.home().join("work")).unwrap();
        assert!(p.open(&deep, true).is_err());
        symlink(&outside, t.home().join("last")).unwrap();
        assert!(home(&t).sub(Path::new("last"), true).is_err());
        // A handle opened before stays on the folder it opened.
        put(&work, "f", "x");
        assert!(t.home().join("moved/f").exists());
        fs::rename(t.home(), t.0.join("gone")).unwrap();
        symlink(t.0.join("outside"), t.home()).unwrap();
        assert!(p.open(&Allowed { root: t.home(), rel: "in".into() }, true).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        assert_eq!(fs::read_dir(t.0.join("outside")).unwrap().count(), 1);
    }

    #[test]
    fn links_are_never_read_written_or_replaced() {
        let t = Temp::new();
        let secret = t.file("outside/secret");
        symlink(&secret, t.home().join("link")).unwrap();
        symlink(t.0.join("outside/new"), t.home().join("dangling")).unwrap();
        let dir = home(&t);
        put(&dir, "f", "mine");
        assert!(dir.open_file("link").is_err() && dir.reopen("link").is_err() && dir.remove("link").is_err());
        assert_eq!(dir.stat("link").unwrap().unwrap().kind, Kind::Link);
        for name in ["link", "dangling"] {
            assert_eq!(kind(dir.create_new(name)), io::ErrorKind::AlreadyExists);
            assert_eq!(kind(dir.rename("f", name, true)), io::ErrorKind::AlreadyExists);
            assert_eq!(kind(dir.rename("f", name, false)), io::ErrorKind::AlreadyExists);
        }
        assert_eq!(fs::read(&secret).unwrap(), b"x");
        assert!(!t.0.join("outside/new").exists());
    }

    #[test]
    fn blocked_places_are_closed_from_above() {
        let t = Temp::new();
        t.file("home/.ssh/id");
        t.file("home/.bashrc");
        t.file("home/f");
        // The same file under a harmless name.
        fs::hard_link(t.home().join(".bashrc"), t.home().join("twin")).unwrap();
        let p = t.policy(&[]);
        let at = p.resolve("~", Access::Write).unwrap();
        for dir in [p.open(&at, false).unwrap(), SafeDir::open(&at, false).unwrap()] {
            for rel in [".ssh", ".SSH", ".\u{17f}sh", ".config/gh", ".config/bridgey/keys"] {
                assert!(is_blocked(&dir.sub(Path::new(rel), true).err().unwrap()), "{rel}");
            }
            // Nothing was made on the way to a refusal.
            assert!(!t.home().join(".config").exists());
            for name in [".bashrc", ".BASHRC", ".zshrc", ".netrc", "twin"] {
                assert!(is_blocked(&dir.stat(name).unwrap_err()), "{name}");
                assert!(is_blocked(&dir.open_file(name).unwrap_err()), "{name}");
                assert!(is_blocked(&dir.create_new(name).unwrap_err()), "{name}");
                assert!(is_blocked(&dir.remove(name).unwrap_err()), "{name}");
                assert!(is_blocked(&dir.rename("f", name, true).unwrap_err()), "{name}");
                assert!(is_blocked(&dir.rename(name, "g", false).unwrap_err()), "{name}");
            }
            assert!(dir.blocks(".ssh") && !dir.blocks("f") && !dir.blocks(".."));
            assert_eq!(dir.list(10).unwrap().0.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), [".bashrc", ".ssh", "f", "twin"]);
        }
        // Added by name, it opens from above too.
        let p = t.policy(&[t.home().join(".ssh")]);
        assert!(p.open(&Allowed { root: t.home(), rel: "".into() }, false).unwrap().sub(Path::new(".ssh"), false).unwrap().open_file("id").is_ok());
    }

    #[test]
    fn a_folder_the_person_chose_may_be_anywhere() {
        let t = Temp::new();
        t.dir("real");
        symlink("real", t.0.join("alias")).unwrap();
        let at = Policy::local(&t.0.join("alias/new")).unwrap();
        assert_eq!(at.root, t.0.join("real/new"));
        for (i, dir) in [t.policy(&[]).open(&at, true).unwrap(), SafeDir::open(&at, true).unwrap()].iter().enumerate() {
            put(dir, &format!("f{i}"), "x");
            assert!(is_blocked(&dir.create_new(".bashrc").unwrap_err()));
        }
        assert!(Policy::local(Path::new("x")).is_err());
    }

    #[test]
    fn plain_files_only_and_no_waiting() {
        let t = Temp::new();
        fifo(&t.home().join("fifo"));
        t.dir("home/d");
        let dir = home(&t);
        for name in ["fifo", "d"] {
            assert!(dir.open_file(name).is_err() && dir.reopen(name).is_err() && dir.remove(name).is_err(), "{name}");
            assert!(dir.rename(name, "z", false).is_err(), "{name}");
        }
        put(&dir, "f", "text");
        for name in ["fifo", "d"] {
            assert_eq!(kind(dir.rename("f", name, true)), io::ErrorKind::AlreadyExists);
        }
        assert_eq!(dir.stat("fifo").unwrap().unwrap().kind, Kind::Other);
        assert!(dir.stat("none").unwrap().is_none());
        // Reading a file does not come back early: O_NONBLOCK is off again.
        let mut file = dir.open_file("f").unwrap();
        assert_eq!(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) } & libc::O_NONBLOCK, 0);
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, "text");
        dir.reopen("f").unwrap().write_all(b"T").unwrap();
        fs::hard_link(t.home().join("f"), t.home().join("g")).unwrap();
        assert!(dir.reopen("f").is_err() && dir.open_file("f").is_ok());
    }

    #[test]
    fn moves_into_place() {
        let t = Temp::new();
        let dir = home(&t);
        put(&dir, "a", "a");
        put(&dir, "b", "b");
        let read = |name: &str| fs::read_to_string(t.home().join(name)).unwrap();
        assert_eq!(kind(dir.rename("a", "b", false)), io::ErrorKind::AlreadyExists);
        assert_eq!((read("a"), read("b")), ("a".into(), "b".into()));
        dir.rename("a", "c", false).unwrap();
        dir.rename("c", "b", true).unwrap();
        assert_eq!(read("b"), "a");
        assert_eq!(kind(dir.rename("a", "d", false)), io::ErrorKind::NotFound);
        dir.rename("b", "new", true).unwrap();
        // The system refuses by itself, and so do both ways without its help.
        put(&dir, "x", "x");
        let (x, new, y) = (c"x", c"new", c"y");
        assert_eq!(kind(rename_new(&dir.fd, x, new)), io::ErrorKind::AlreadyExists);
        assert_eq!(kind(rename_new_slowly(&dir.fd, x, new)), io::ErrorKind::AlreadyExists);
        rename_new_slowly(&dir.fd, x, y).unwrap();
        assert_eq!((read("y"), read("new")), ("x".into(), "a".into()));
        assert!(!t.home().join("x").exists());
        dir.remove("y").unwrap();
        assert_eq!(kind(dir.remove("y")), io::ErrorKind::NotFound);
    }

    #[test]
    fn times_and_the_executable_bit() {
        let t = Temp::new();
        let dir = home(&t);
        let file = dir.create_new("f").unwrap();
        assert_eq!(file.metadata().unwrap().mode() & 0o7777, 0o600);
        file.set_permissions(Permissions::from_mode(0o6777)).unwrap();
        SafeDir::set_meta(&file, 1_600_000_000_123, true).unwrap();
        assert_eq!(file.metadata().unwrap().mode() & 0o7777, 0o700);
        let entry = dir.stat("f").unwrap().unwrap();
        assert_eq!((entry.mtime_ms, entry.exec, entry.kind), (1_600_000_000_123, true, Kind::File));
        SafeDir::set_meta(&file, 0, false).unwrap();
        assert_eq!((file.metadata().unwrap().mode() & 0o7777, dir.stat("f").unwrap().unwrap().mtime_ms), (0o600, 0));
        assert!(SafeDir::set_meta(&file, u64::MAX, false).is_err());
    }

    #[test]
    fn lists_in_order_and_in_pages() {
        let t = Temp::new();
        let dir = home(&t);
        for name in ["c", "a", "e", "b", "d"] {
            put(&dir, name, "12");
        }
        let names = |(entries, more): (Vec<Entry>, bool)| (entries.into_iter().map(|e| e.name).collect::<String>(), more);
        assert_eq!(names(dir.list(5).unwrap()), ("abcde".into(), false));
        assert_eq!(names(dir.list(2).unwrap()), ("ab".into(), true));
        assert_eq!(names(dir.list_after(Some("b"), 2).unwrap()), ("cd".into(), true));
        assert_eq!(names(dir.list_after(Some("d"), 2).unwrap()), ("e".into(), false));
        assert_eq!(dir.list(1).unwrap().0[0].size, 2);
    }
}
