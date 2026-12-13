//! Rules shared by files and links (docs/protocol.md "Files (`files.v1`)" and "Quick actions"): what a received
//! file is called and where it lands, the hash both ends check, and which links may be sent or shown.
//!
//! The session (session.rs) runs the messages; this module has no network code.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// The JSON transport's chunk: 24 KiB of file bytes before encryption.
pub const FILE_CHUNK: usize = 24 * 1024;
/// The largest file every peer takes (the Mac's limit), and the only limit for clipboard items and folder entries.
pub const MAX_FILE: u64 = 10 * 1024 * 1024 * 1024;
/// The largest single file between two peers that show `files_large_draft1` (docs/protocol.md "Large files").
pub const MAX_FILE_LARGE: u64 = 256 * 1024 * 1024 * 1024;
/// Files over 10 GiB: a capability, advertised whenever this client supports it, used only on a protocol 2 session.
pub const LARGE_FEATURE: &str = "files_large_draft1";
/// Several single files at once (docs/protocol.md "Draft: parallel files"): a capability, advertised whenever this
/// client supports it. Between two devices that show it, up to `MAX_PARALLEL` single files are in progress at once.
pub const PARALLEL_FEATURE: &str = "files_parallel_draft1";
/// Single files in progress at once to or from a device that shows `files_parallel_draft1`.
pub const MAX_PARALLEL: usize = 4;

/// The largest single file (no clipboard purpose, not in a folder) with large files on (`large`) or off.
pub fn max_file(large: bool) -> u64 {
    if large {
        MAX_FILE_LARGE
    } else {
        MAX_FILE
    }
}

/// Large files with a peer: the session is on protocol 2 and the peer's latest map shows the key.
pub fn large_on(protocol2: bool, peer: &crate::features::FeatureMap) -> bool {
    protocol2 && peer.get(LARGE_FEATURE)
}

/// A limit in whole GB, as messages say it: "10" for 10 GiB.
pub fn limit_gb(limit: u64) -> u64 {
    limit / (1024 * 1024 * 1024)
}

/// A file queued with `queued` bytes, looked at again just before it is hashed: `changed` when its size moved (it is
/// still being written, as a download is), `too_large` when it is over the device's `limit` now.
pub fn recheck(queued: u64, now: u64, limit: u64) -> Result<(), &'static str> {
    if now != queued {
        Err("changed")
    } else if now > limit {
        Err("too_large")
    } else {
        Ok(())
    }
}
/// A received JSON chunk may be larger than this end's own (peers differ), never larger than a frame allows.
pub const MAX_CHUNK_IN: usize = 48 * 1024;
/// `quick.request` and `quick.result` plaintexts.
pub const QUICK_MAX: usize = 8 * 1024;
/// A link's longest form.
pub const LINK_MAX: usize = 4 * 1024;
/// A received file's name, in bytes, before any " 2" numbering.
const NAME_MAX: usize = 200;

/// The base64 SHA-256 of a file, read in 256 KiB pieces. Also returns its size.
pub fn hash_file(path: &Path) -> io::Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 256 * 1024];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        ctx.update(&buf[..n]);
    }
    Ok((crate::crypto::b64(ctx.finish().as_ref()), size))
}

/// A sender's display name as a safe file name on every system the client runs on: the last path component,
/// visible characters only, none of Windows' reserved characters, no leading dot (hidden files), no trailing dots or
/// spaces (Windows drops them), never a Windows device name (`CON`, `COM1`, ...), at most 200 bytes with the extension
/// kept. Never empty.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = last.chars().filter(|c| !crate::session::invisible(*c) && !matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')).collect();
    let trimmed = cleaned.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).trim();
    let mut out = if trimmed.is_empty() || trimmed == ".." { "file".to_string() } else { trimmed.to_string() };
    // Windows treats everything before the first dot as the device name: `NUL.tar.gz` is `NUL`.
    if reserved_on_windows(out.split('.').next().unwrap_or(&out)) {
        out = format!("_{out}");
    }
    if out.len() > NAME_MAX {
        let (stem, ext) = split_ext(&out);
        let ext = if ext.len() > 16 { "" } else { ext };
        let mut stem = stem.to_string();
        while stem.len() + ext.len() > NAME_MAX {
            stem.pop();
        }
        out = format!("{stem}{ext}");
    }
    out
}

/// A Windows device name, whatever the extension and case: `CON`, `PRN`, `AUX`, `NUL`, `COM1` to `COM9`, `LPT1` to
/// `LPT9` (and the superscript digits Windows also reserves).
fn reserved_on_windows(stem: &str) -> bool {
    let upper = stem.trim_end().to_ascii_uppercase();
    let device = |prefix: &str| upper.starts_with(prefix) && upper.chars().count() == 4 && upper.chars().nth(3).is_some_and(|c| c.is_ascii_digit() && c != '0' || matches!(c, '¹' | '²' | '³'));
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || device("COM") || device("LPT")
}

/// "photo.jpg" -> ("photo", ".jpg"); a leading dot or none -> (name, "").
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// The n-th candidate for a name: "photo.jpg", then "photo 2.jpg", "photo 3.jpg" (Finder's numbering, as the Mac);
/// on Windows "photo (1).jpg", "photo (2).jpg", as Windows names downloads.
pub fn numbered(name: &str, n: u32) -> String {
    if n <= 1 {
        return name.to_string();
    }
    let (stem, ext) = split_ext(name);
    if cfg!(windows) {
        format!("{stem} ({}){ext}", n - 1)
    } else {
        format!("{stem} {n}{ext}")
    }
}

/// Moves a verified partial file to the first free name in `dir`, never over an existing file. Returns its path.
/// A partial that is no longer a plain file (something replaced it with a link) is refused: linking it would put
/// the link, not the received bytes, in the folder.
pub fn place(part: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    if !fs::symlink_metadata(part)?.file_type().is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the partial is not a plain file"));
    }
    for n in 1..10_000u32 {
        let target = dir.join(numbered(name, n));
        // A hard link fails when the name exists, so nothing is ever overwritten, even by a racing writer.
        match fs::hard_link(part, &target) {
            Ok(()) => {
                let _ = fs::remove_file(part);
                return Ok(target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                // A file system without hard links: check, then rename.
                if target.exists() {
                    continue;
                }
                fs::rename(part, &target)?;
                return Ok(target);
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free name"))
}

/// Opens a kept partial to resume it, read and write, without following a link at its name, and only when it is a
/// plain file of this user with no other name: anything with write access to the receive folder could otherwise
/// swap the partial for a link to another file during the hours it waits, and the resume would cut that file and
/// write into it (security review 1.0, F1). Every later read and write goes through this handle, never the path.
pub fn open_partial(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: a symbolic link or junction is opened itself, and refused below.
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    let refused = |why: &str| Err(io::Error::new(io::ErrorKind::InvalidData, format!("partial refused: {why}")));
    if !meta.file_type().is_file() {
        return refused("not a plain file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        if meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
            return refused("another name or owner");
        }
    }
    Ok(file)
}

/// Marks a received file as from another device before it is placed (Windows' mark of the web, zone 3, in the
/// `Zone.Identifier` stream), so SmartScreen, Office's Protected View and the attachment checks treat it as a
/// download, as the Mac's quarantine attribute does (0.10 M3; security review 1.0, F2). Nothing on other systems,
/// and nothing on volumes without streams (FAT).
pub fn mark_from_elsewhere(part: &Path) {
    #[cfg(windows)]
    {
        let mut stream = part.as_os_str().to_os_string();
        stream.push(":Zone.Identifier");
        let _ = fs::write(stream, b"[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(not(windows))]
    let _ = part;
}

/// Bytes free for this user on the volume holding `dir`, or `None` when the system does not say.
pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: a zeroed statvfs is a valid out value and `path` is a NUL-terminated string that outlives the call.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
            return None;
        }
        #[allow(clippy::unnecessary_cast)]
        return Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(directory: *const u16, free_to_caller: *mut u64, total: *mut u64, total_free: *mut u64) -> i32;
        }
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free = 0u64;
        // SAFETY: `wide` is NUL-terminated and outlives the call; null is allowed for the totals.
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        return (ok != 0).then_some(free);
    }
    #[allow(unreachable_code)]
    {
        let _ = dir;
        None
    }
}

/// Room kept free on the receiving volume beyond what the files arriving need (the Mac's rule, 0.10 M6).
pub const FREE_SPACE_MARGIN: u64 = 64 * 1024 * 1024;

/// The hidden partial file for a transfer, beside where the file will land.
pub fn part_path(dir: &Path, transfer_id: &str) -> PathBuf {
    dir.join(format!(".bridgey-{transfer_id}.part"))
}

/// A MIME type from a file name, for `files.offer` when the host does not know one.
pub fn mime_for(name: &str) -> &'static str {
    let ext = split_ext(name).1.trim_start_matches('.').to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "log" | "md" => "text/plain",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "heic" => "image/heic",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        _ => "application/octet-stream",
    }
}

/// A link the apps send and show: http or https, a host, no user name or password, no spaces, control characters
/// or backslashes, a valid port if any, at most 4,096 bytes (docs/protocol.md, `links` / `offer`).
pub fn valid_link(url: &str) -> bool {
    if url.is_empty() || url.len() > LINK_MAX || url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        &url[url.len() - r.len()..]
    } else if let Some(r) = lower.strip_prefix("http://") {
        &url[url.len() - r.len()..]
    } else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        match v6.split_once(']') {
            Some((h, p)) => (h, p.strip_prefix(':')),
            None => return false,
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if host.is_empty() {
        return false;
    }
    match port {
        None => true,
        Some(p) => !p.is_empty() && p.len() <= 5 && p.chars().all(|c| c.is_ascii_digit()) && p.parse::<u32>().is_ok_and(|n| (1..=65_535).contains(&n)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("C:\\Users\\a\\photo.jpg"), "photo.jpg");
        assert_eq!(safe_name(".hidden"), "hidden");
        assert_eq!(safe_name("  "), "file");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name("a\u{202E}b.txt"), "ab.txt");
        let long = format!("{}.jpeg", "x".repeat(400));
        let s = safe_name(&long);
        assert!(s.len() <= 200 && s.ends_with(".jpeg"));
        // Windows: device names, trailing dots and spaces.
        assert_eq!(safe_name("CON.txt"), "_CON.txt");
        assert_eq!(safe_name("com1"), "_com1");
        assert_eq!(safe_name("LPT9.log"), "_LPT9.log");
        assert_eq!(safe_name("COM0.txt"), "COM0.txt");
        assert_eq!(safe_name("console.txt"), "console.txt");
        assert_eq!(safe_name("notes. . "), "notes");
        // Security review 1.0, L: Windows takes the device name up to the first dot.
        assert_eq!(safe_name("NUL.tar.gz"), "_NUL.tar.gz");
        assert_eq!(safe_name("CON.txt.exe"), "_CON.txt.exe");
        assert_eq!(safe_name("com1.a.b"), "_com1.a.b");
        assert_eq!(safe_name("AUX .x.y"), "_AUX .x.y");
        assert_eq!(safe_name("nullable.tar.gz"), "nullable.tar.gz");
    }

    #[test]
    #[cfg(unix)]
    fn a_partial_swapped_for_a_link_is_never_written_through() {
        // Security review 1.0, F1: a link put in place of a kept partial made the resume cut and overwrite its target.
        let dir = std::env::temp_dir().join(format!("bridgey-partial-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim");
        fs::write(&victim, b"keep me").unwrap();
        let part = part_path(&dir, "00000000-0000-4000-8000-000000000000");
        std::os::unix::fs::symlink(&victim, &part).unwrap();
        assert!(open_partial(&part).is_err());
        // A second name for the same file (a hard link) is refused too.
        let hard = dir.join("hard.part");
        fs::hard_link(&victim, &hard).unwrap();
        assert!(open_partial(&hard).is_err());
        // And place() never moves a link into the folder as if it were the received file.
        assert!(place(&part, &dir, "photo.jpg").is_err());
        assert!(!dir.join("photo.jpg").exists());
        assert_eq!(fs::read(&victim).unwrap(), b"keep me");
        // A plain partial of this user opens as before.
        let plain = dir.join("plain.part");
        fs::write(&plain, b"abc").unwrap();
        assert!(open_partial(&plain).is_ok());
        assert!(free_space(&dir).is_some_and(|f| f > 0));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[cfg(not(windows))]
    fn numbering_follows_finder() {
        assert_eq!(numbered("photo.jpg", 1), "photo.jpg");
        assert_eq!(numbered("photo.jpg", 2), "photo 2.jpg");
        assert_eq!(numbered("README", 3), "README 3");
        assert_eq!(numbered("archive.tar.gz", 2), "archive.tar 2.gz");
    }

    #[test]
    #[cfg(windows)]
    fn numbering_follows_windows() {
        assert_eq!(numbered("photo.jpg", 1), "photo.jpg");
        assert_eq!(numbered("photo.jpg", 2), "photo (1).jpg");
        assert_eq!(numbered("README", 3), "README (2)");
    }

    #[test]
    fn placing_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("bridgey-place-{}", crate::crypto::uuid4()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), b"old").unwrap();
        let part = part_path(&dir, "t1");
        fs::write(&part, b"new").unwrap();
        let placed = place(&part, &dir, "a.txt").unwrap();
        assert_eq!(placed.file_name().unwrap(), numbered("a.txt", 2).as_str());
        assert_eq!(fs::read(dir.join("a.txt")).unwrap(), b"old");
        assert_eq!(fs::read(&placed).unwrap(), b"new");
        assert!(!part.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn links_follow_the_apps_rules() {
        for ok in ["https://example.com", "http://example.com:8080/a?b#c", "https://[::1]:443/x", "HTTPS://Example.com/Path"] {
            assert!(valid_link(ok), "{ok}");
        }
        for bad in [
            "",
            "ftp://example.com",
            "https://",
            "https://user:pass@example.com",
            "https://example.com/a b",
            "https://example.com\\x",
            "https://example.com:99999",
            "https://example.com:",
            "javascript:alert(1)",
            "https://:80",
        ] {
            assert!(!valid_link(bad), "{bad}");
        }
        assert!(!valid_link(&format!("https://example.com/{}", "a".repeat(LINK_MAX))));
    }

    #[test]
    fn hashing_matches_ring() {
        let path = std::env::temp_dir().join(format!("bridgey-hash-{}", crate::crypto::uuid4()));
        fs::write(&path, b"abc").unwrap();
        let (hash, size) = hash_file(&path).unwrap();
        assert_eq!(size, 3);
        assert_eq!(hash, "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=");
        fs::remove_file(&path).unwrap();
    }

    /// protocol/test-vectors/files-large-v1.json: the limits, when large files are on, and which sizes an offer may have.
    #[test]
    fn large_file_vectors() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../protocol/test-vectors/files-large-v1.json");
        let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(v["feature"], LARGE_FEATURE);
        assert_eq!(v["limits"]["standard"], MAX_FILE);
        assert_eq!(v["limits"]["large"], MAX_FILE_LARGE);
        for case in v["negotiation"].as_array().unwrap() {
            let mut features = serde_json::json!({"clipboard": true, "files": true, "notifications": true, "battery": true, "find_device": true});
            for (k, value) in case["peer"].as_object().unwrap() {
                features[k] = value.clone();
            }
            let plaintext = serde_json::json!({"version": 1, "features": features}).to_string();
            let crate::features::Decoded::State(map) = crate::features::decode(plaintext.as_bytes()) else { panic!("{case}") };
            assert_eq!(large_on(case["protocol2"].as_bool().unwrap(), &map), case["expect"].as_bool().unwrap(), "{}", case["name"]);
        }
        for case in v["offerSize"].as_array().unwrap() {
            let fits = case["size"].as_u64().unwrap() <= max_file(case["large"].as_bool().unwrap());
            assert_eq!(fits, case["expect"].as_bool().unwrap(), "{}", case["name"]);
        }
        assert_eq!(limit_gb(MAX_FILE), 10);
        assert_eq!(limit_gb(MAX_FILE_LARGE), 256);
    }

    #[test]
    fn a_queued_file_is_looked_at_again_before_it_is_hashed() {
        assert_eq!(recheck(5, 5, MAX_FILE), Ok(()));
        assert_eq!(recheck(5, 6, MAX_FILE), Err("changed"), "still being written");
        assert_eq!(recheck(5, 4, MAX_FILE), Err("changed"));
        let film = 18 * 1024 * 1024 * 1024;
        assert_eq!(recheck(film, film, MAX_FILE), Err("too_large"), "the device lost the key since it was queued");
        assert_eq!(recheck(film, film, MAX_FILE_LARGE), Ok(()));
    }
}
