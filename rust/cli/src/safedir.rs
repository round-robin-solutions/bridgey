//! Folder handles beneath an allowed root that never follow a link out of it (docs/cli-machines.md). Package P.

use crate::policy::Allowed;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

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
pub struct SafeDir {}

fn unbuilt<T>() -> io::Result<T> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "not built yet"))
}

impl SafeDir {
    /// Opens `at` (a folder), making missing folders 0700 when `create`.
    pub fn open(_at: &Allowed, _create: bool) -> io::Result<SafeDir> { unbuilt() }
    /// A folder beneath this one, component by component.
    pub fn sub(&self, _rel: &Path, _create: bool) -> io::Result<SafeDir> { unbuilt() }
    /// Where it is, for display and for the transfer code's partials.
    pub fn path(&self) -> PathBuf { PathBuf::new() }
    /// What is in it, sorted by name, at most `max` entries; true when there were more.
    pub fn list(&self, _max: usize) -> io::Result<(Vec<Entry>, bool)> { unbuilt() }
    /// One entry, a link not followed; None when there is none.
    pub fn stat(&self, _name: &str) -> io::Result<Option<Entry>> { unbuilt() }
    /// An existing plain file for reading, never through a link.
    pub fn open_file(&self, _name: &str) -> io::Result<File> { unbuilt() }
    /// A new file, 0600, never through a link and never over an existing name.
    pub fn create_new(&self, _name: &str) -> io::Result<File> { unbuilt() }
    /// Moves `from` in this folder to `to` in this folder. Without `replace` an existing `to` is an AlreadyExists error,
    /// checked by the system in the same step. With `replace`, only a plain file is replaced.
    pub fn rename(&self, _from: &str, _to: &str, _replace: bool) -> io::Result<()> { unbuilt() }
    /// Sets the modified time and the owner's executable bit (0600 or 0700) on an open file.
    pub fn set_meta(_file: &File, _mtime_ms: u64, _exec: bool) -> io::Result<()> { unbuilt() }
    /// Removes a plain file.
    pub fn remove(&self, _name: &str) -> io::Result<()> { unbuilt() }
}
