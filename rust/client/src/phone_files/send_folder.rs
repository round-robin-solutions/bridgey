//! A folder on this computer, made ready to send whole (folders_draft1, docs/protocol.md "Folder transfer"; no `into`, so
//! the receiving device's own folder destination mode says where it lands). The walk follows the Mac's rules
//! (docs/folders-and-settings-sync.md D7 to D10, D18, D19): links are skipped, hidden and system files too, and so are
//! files that live only in the cloud (OneDrive's "online-only"), files over 10 GiB, files Bridgey can't open and paths
//! past the limits; each is counted for the offer's `skipped`. Names become portable, and siblings that clash after
//! that are numbered.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::folders;

const MAX_DEPTH: usize = 32;
const MAX_PATH_BYTES: usize = 1_024;

/// What the walk left out, by the offer's `skipped` counters.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Skipped {
    pub links: u64,
    pub hidden: u64,
    pub system: u64,
    pub unreadable: u64,
    pub too_large: u64,
    pub not_downloaded: u64,
    pub too_long: u64,
}

impl Skipped {
    /// The offer's `skipped` object, or None when nothing was left out.
    pub fn to_json(&self) -> Option<Value> {
        let mut m = Map::new();
        for (key, n) in [
            ("links", self.links),
            ("hidden", self.hidden),
            ("system", self.system),
            ("unreadable", self.unreadable),
            ("tooLarge", self.too_large),
            ("notDownloaded", self.not_downloaded),
            ("tooLong", self.too_long),
        ] {
            if n > 0 {
                m.insert(key.into(), n.into());
            }
        }
        (!m.is_empty()).then_some(Value::Object(m))
    }
}

/// A walked folder: its portable name, then every folder (`None`) and file inside it by its path below the root, in
/// the order found (the sender sorts them into manifest order).
#[derive(Debug)]
pub(crate) struct Walked {
    pub root_name: String,
    pub items: Vec<(String, Option<PathBuf>)>,
    pub skipped: Skipped,
}

/// Why a name is left out, if it is: macOS and Windows housekeeping files always; other hidden files by default.
fn left_out(name: &str, meta: &std::fs::Metadata) -> Option<Kind> {
    let lower = name.to_lowercase();
    if lower == ".ds_store" || name.starts_with("._") || lower == "thumbs.db" || lower == "desktop.ini" || lower == "$recycle.bin" || lower == "system volume information" {
        return Some(Kind::System);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        const OFFLINE: u32 = 0x1000;
        const RECALL_ON_OPEN: u32 = 0x40000;
        const RECALL_ON_DATA_ACCESS: u32 = 0x400000;
        let a = meta.file_attributes();
        if a & SYSTEM != 0 {
            return Some(Kind::System);
        }
        if a & HIDDEN != 0 {
            return Some(Kind::Hidden);
        }
        if !meta.is_dir() && a & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0 {
            return Some(Kind::NotDownloaded);
        }
    }
    #[cfg(not(windows))]
    let _ = meta;
    if name.starts_with('.') {
        return Some(Kind::Hidden);
    }
    None
}

enum Kind {
    Hidden,
    System,
    /// Only Windows marks files that are kept in the cloud.
    #[cfg_attr(not(windows), allow(dead_code))]
    NotDownloaded,
}

/// Walks `root`. Err `not_found` when it is not a folder, `limit_exceeded` past 10,000 files or 2,000 folders.
pub(crate) fn walk(root: &Path) -> Result<Walked, &'static str> {
    let meta = std::fs::symlink_metadata(root).map_err(|_| "not_found")?;
    if !meta.is_dir() {
        return Err("not_found");
    }
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".into());
    let mut out = Walked { root_name: folders::portable_name(&name), items: vec![], skipped: Skipped::default() };
    let (mut files, mut dirs) = (0usize, 0usize);
    // (folder on disk, its path below the root, its depth)
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, rel, depth)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            out.skipped.unreadable += 1;
            continue;
        };
        let mut kept: Vec<(String, PathBuf, std::fs::Metadata)> = vec![];
        for entry in read.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                out.skipped.unreadable += 1;
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if meta.file_type().is_symlink() {
                out.skipped.links += 1;
                continue;
            }
            match left_out(&name, &meta) {
                Some(Kind::Hidden) => out.skipped.hidden += 1,
                Some(Kind::System) => out.skipped.system += 1,
                Some(Kind::NotDownloaded) => out.skipped.not_downloaded += 1,
                None if !meta.is_dir() && meta.len() > folders::MAX_FILE_SIZE => out.skipped.too_large += 1,
                None if !meta.is_dir() && std::fs::File::open(&path).is_err() => out.skipped.unreadable += 1,
                None => kept.push((folders::portable_name(&name), path, meta)),
            }
        }
        let names: Vec<(String, bool)> = kept.iter().map(|(n, _, m)| (n.clone(), m.is_dir())).collect();
        for (i, final_name) in folders::resolve_siblings(&names) {
            let (_, path, meta) = &kept[i];
            let child = if rel.is_empty() { final_name } else { format!("{rel}/{final_name}") };
            if depth + 1 > MAX_DEPTH || child.len() > MAX_PATH_BYTES {
                out.skipped.too_long += 1;
                continue;
            }
            if meta.is_dir() {
                dirs += 1;
                if dirs > folders::MAX_FOLDERS {
                    return Err("limit_exceeded");
                }
                out.items.push((child.clone(), None));
                stack.push((path.clone(), child, depth + 1));
            } else {
                files += 1;
                if files > folders::MAX_FILES {
                    return Err("limit_exceeded");
                }
                out.items.push((child, Some(path.clone())));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Unix only: the names it starts from (":" and "?") can't be made on Windows.
    #[cfg(unix)]
    #[test]
    fn walks_a_folder_with_portable_names_and_counts_what_it_skips() {
        let root = std::env::temp_dir().join(format!("bridgey-walk-{}", crate::crypto::uuid4()));
        let top = root.join("Photos: 2026");
        std::fs::create_dir_all(top.join("Trip/Empty")).unwrap();
        std::fs::write(top.join("Trip/a.jpg"), b"a").unwrap();
        std::fs::write(top.join("notes?.txt"), b"n").unwrap();
        std::fs::write(top.join(".secret"), b"s").unwrap();
        std::fs::write(top.join(".DS_Store"), b"x").unwrap();
        std::os::unix::fs::symlink(top.join("Trip/a.jpg"), top.join("link.jpg")).unwrap();

        let w = walk(&top).unwrap();
        assert_eq!(w.root_name, "Photos_ 2026");
        let mut paths: Vec<(&str, bool)> = w.items.iter().map(|(p, f)| (p.as_str(), f.is_some())).collect();
        paths.sort();
        assert_eq!(paths, [("Trip", false), ("Trip/Empty", false), ("Trip/a.jpg", true), ("notes_.txt", true)]);
        assert_eq!((w.skipped.hidden, w.skipped.system), (1, 1));
        assert_eq!(w.skipped.links, 1);
        assert!(w.skipped.to_json().is_some());
        assert_eq!(walk(&top.join("notes?.txt")).unwrap_err(), "not_found");
        std::fs::remove_dir_all(root).unwrap();
    }
}
