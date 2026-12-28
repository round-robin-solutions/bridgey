//! Getting files onto the disk, so that a power cut cannot take back what the sender was told.
//!
//! What holds: a file the sender was told is saved is whole, and there under its name. Only the answer to `finish` tells
//! it that. Before that answer the batch does two things, in this order:
//! 1. The bytes of a file are on the disk before the file gets its name. So a name never stands for half a file, not even
//!    one that nobody was told about. That matters, because the next run would skip it by its size and time.
//! 2. The names are on the disk before `finish` answers.
//!
//! A file of 1 MiB or more is synced by itself. For smaller ones a sync each would take longer than the transfer, so they
//! wait as partials for each other, and one sync covers the group:
//! - Linux has syncfs, which writes all that is waiting for one volume. It reports an error only for what went wrong since
//!   its handle was opened, so the handle is the first partial the batch made there (`Volumes`).
//! - A Mac has no such call. fsync hands a file to the drive, which is quick. F_FULLFSYNC, which `sync_all` is, then makes
//!   the drive write out all it was handed, so one for the last file does it for the group.

use std::collections::HashMap;
use std::fs::File;
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;

/// Files under this size wait for a group.
pub const SMALL: u64 = 1024 * 1024;
/// A group this large does not wait for more.
pub const GROUP: usize = 256;
/// Up to so many are synced one by one: syncfs also writes what other programs have waiting.
pub const FEW: usize = 4;

/// One open handle for each volume the batch writes to, from before its first small file there was written.
#[derive(Default)]
pub struct Volumes(Mutex<HashMap<u64, File>>);

impl Volumes {
    pub fn saw(&self, first: &File) {
        let Ok(volume) = first.metadata().map(|m| m.dev()) else { return };
        if cfg!(target_os = "linux") {
            if let (std::collections::hash_map::Entry::Vacant(e), Ok(file)) = (self.0.lock().unwrap().entry(volume), first.try_clone()) {
                e.insert(file);
            }
        }
    }

    /// Writes out everything on `volume`. False when that is not to be had here, and each file needs its own sync.
    #[cfg(target_os = "linux")]
    fn whole(&self, volume: u64) -> bool {
        let volumes = self.0.lock().unwrap();
        // SAFETY: the descriptor is open for as long as `volumes` is held.
        volumes.get(&volume).is_some_and(|f| unsafe { libc::syncfs(f.as_raw_fd()) } == 0)
    }

    /// Puts the names on every volume of the batch on the disk. False: do it folder by folder.
    #[cfg(target_os = "linux")]
    pub fn names(&self) -> bool {
        let volumes: Vec<u64> = self.0.lock().unwrap().keys().copied().collect();
        !volumes.is_empty() && volumes.into_iter().all(|v| self.whole(v))
    }
    #[cfg(not(target_os = "linux"))]
    pub fn names(&self) -> bool {
        false
    }

    /// Puts the bytes of a group on the disk; `open` opens the n-th of its files, each on the volume `volumes` says. Gives
    /// back the ones that may not be there.
    pub fn bytes(&self, volumes: &[u64], open: impl Fn(usize) -> io::Result<File>) -> Vec<usize> {
        let all = 0..volumes.len();
        #[cfg(target_os = "linux")]
        if volumes.len() > FEW {
            let mut done: HashMap<u64, bool> = HashMap::new();
            // Where it failed, each file says for itself whether it is the one.
            return all.filter(|n| !*done.entry(volumes[*n]).or_insert_with(|| self.whole(volumes[*n])) && open(*n).and_then(|f| f.sync_all()).is_err()).collect();
        }
        #[cfg(target_os = "macos")]
        if volumes.len() > FEW {
            let mut last: HashMap<u64, File> = HashMap::new();
            let mut bad: Vec<usize> = Vec::new();
            for n in all {
                // SAFETY: the descriptor is open for as long as `f` lives.
                match open(n) {
                    Ok(f) if unsafe { libc::fsync(std::os::fd::AsRawFd::as_raw_fd(&f)) } == 0 => drop(last.insert(volumes[n], f)),
                    _ => bad.push(n),
                }
            }
            for (volume, file) in last {
                if file.sync_all().is_err() {
                    bad.extend((0..volumes.len()).filter(|n| volumes[*n] == volume));
                }
            }
            bad.sort_unstable();
            bad.dedup();
            return bad;
        }
        all.filter(|n| open(*n).and_then(|f| f.sync_all()).is_err()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group is on the disk after one call, and a file that is gone is named and not lost among the others.
    #[test]
    fn a_group_says_which_file_did_not_make_it() {
        let dir = std::env::temp_dir().join(format!("bridgey-cli-disk-{}", crate::crypto::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let v = Volumes::default();
        let volumes: Vec<u64> = (0..9)
            .map(|n| {
                let f = File::create(dir.join(n.to_string())).unwrap();
                v.saw(&f);
                f.metadata().unwrap().dev()
            })
            .collect();
        let open = |n: usize| File::open(dir.join(n.to_string()));
        for n in [2, 9] {
            assert_eq!(v.bytes(&volumes[..n], open), Vec::<usize>::new());
        }
        std::fs::remove_file(dir.join("1")).unwrap();
        assert_eq!(v.bytes(&volumes[..2], open), [1]);
        if cfg!(not(target_os = "linux")) {
            assert_eq!(v.bytes(&volumes, open), [1]);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
