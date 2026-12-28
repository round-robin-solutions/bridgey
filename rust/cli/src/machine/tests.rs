//! Two installs, each with its own home folder, engine and inbox, over real sessions on loopback. The daemon's part
//! (which session is current, who gets which frame) is in `Site::serve`, as in daemon.rs.

use super::*;
use crate::crypto::SigningKey;
use crate::daemon::own_features;
use crate::files::{route, InboxConfig, MinFree, PeerKeys};
use crate::policy::Temp;
use crate::session::{self, Event, Local, Mode, PinLookup, Spec};
use crate::store::Machine;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Instant, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

const MIB: usize = 1024 * 1024;
const WAIT: Duration = Duration::from_secs(30);

// region Two installs

struct Site {
    temp: Temp,
    local: Arc<Local>,
    engine: Arc<Engine>,
    inbox: OnceLock<Inbox>,
    config: Mutex<String>,
    peers: Mutex<HashMap<String, Peer>>,
    sessions: Mutex<HashMap<String, Handle>>,
    maps: Mutex<HashMap<String, Map<String, Value>>>,
    audit: Mutex<Vec<Value>>,
    rows: Mutex<HashMap<String, TransferInfo>>,
    /// Free bytes on its disk, as the inbox is told.
    free: Arc<AtomicU64>,
    link: OnceLock<Arc<Link>>,
    next_id: AtomicU64,
}

/// The way between them. Each connection closes once as many bytes went through it as `cuts` says, if it says so.
struct Link {
    sites: [Weak<Site>; 2],
    cuts: Mutex<Vec<u64>>,
    up: AtomicBool,
    /// Bytes that went through it, both ways, over every connection.
    moved: Arc<AtomicU64>,
    joining: tokio::sync::Mutex<()>,
}

struct Pair {
    a: Arc<Site>,
    b: Arc<Site>,
    link: Arc<Link>,
}

impl Site {
    fn new(name: &str) -> Arc<Site> {
        let identity = SigningKey::from_pkcs8(&SigningKey::generate_pkcs8()).unwrap();
        let identity_public = crypto::b64(&identity.public_raw());
        let local = Arc::new(Local { device_id: crypto::uuid4(), device_name: std::sync::RwLock::new(name.into()), identity: Arc::new(identity), identity_public });
        let temp = Temp::new();
        let (report, _) = mpsc::unbounded_channel();
        let free = Arc::new(AtomicU64::new(1 << 40));
        let left = free.clone();
        let inbox = Inbox::new(
            InboxConfig { dir: temp.0.join("inbox"), receive: false, resume: true, records: Some(temp.0.join("file-resume.json")), min_free: MinFree::Default, space: Arc::new(move |_: &Path| Some((left.load(Ordering::Relaxed), 2 << 40))) },
            report,
        );
        let site = Arc::new(Site {
            temp,
            local,
            engine: Arc::default(),
            inbox: OnceLock::new(),
            config: Mutex::new("[machines]\nenabled = \"on\"\n".into()),
            peers: Mutex::default(),
            sessions: Mutex::default(),
            maps: Mutex::default(),
            audit: Mutex::default(),
            rows: Mutex::default(),
            free,
            link: OnceLock::new(),
            next_id: AtomicU64::new(1),
        });
        let host: Arc<dyn Host> = site.clone();
        site.engine.attach(&host, &inbox);
        let _ = site.inbox.set(inbox);
        site
    }

    fn id(&self) -> &str {
        &self.local.device_id
    }

    fn home(&self) -> PathBuf {
        self.temp.home()
    }

    fn inbox(&self) -> &Inbox {
        self.inbox.get().unwrap()
    }

    fn trust(&self, other: &Site, read: bool, write: bool) {
        let machine = Machine { read, write, via: "code".into(), ..Default::default() };
        self.peers.lock().unwrap().insert(other.id().into(), Peer { device_id: other.id().into(), name: other.local.name(), machine: Some(machine), ..Default::default() });
    }

    fn peer_of(&self, other: &Site) -> Peer {
        self.peers.lock().unwrap()[other.id()].clone()
    }

    /// One session's events, as the daemon handles them.
    fn serve(self: &Arc<Self>, stream: TcpStream, mode: Mode) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let pins: PinLookup = Arc::new(|_| None);
        let local_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let spec = Spec { local_id, port: 0, token: String::new(), exporter: String::new(), tunnel: "test".into(), quic_client: matches!(mode, Mode::Dial), mode, direct: Some(stream) };
        session::spawn(spec, self.local.clone(), pins, tx);
        let site = self.clone();
        tokio::spawn(async move {
            while let Some(e) = rx.recv().await {
                match e {
                    Event::Code { confirm, .. } => {
                        let _ = confirm.send(true);
                    }
                    Event::Authenticated { handle, peer, .. } => {
                        handle.send_json("features.update", &own_features(false, Switches::default(), true));
                        site.sessions.lock().unwrap().insert(peer.device_id, handle);
                    }
                    Event::Frame { local_id, peer_id, message, plaintext } => {
                        let Some(h) = site.sessions.lock().unwrap().get(&peer_id).filter(|h| h.local_id == local_id).cloned() else { continue };
                        let payload: Option<Value> = plaintext.as_ref().and_then(|p| serde_json::from_slice(p).ok());
                        match message.kind.as_str() {
                            "features.update" => {
                                site.maps.lock().unwrap().insert(peer_id, payload.unwrap()["features"].as_object().unwrap().clone());
                            }
                            "machine.request" => site.engine.on_request(&peer_id, h, payload),
                            "machine.response" => site.engine.on_response(&peer_id, payload),
                            _ => {
                                let keys = || PeerKeys::of(&Host::features(&*site, &peer_id));
                                route(site.inbox(), &h, local_id, &peer_id, keys, &message, plaintext.as_deref());
                            }
                        }
                    }
                    Event::Chunk { local_id, peer_id, transfer_id, sequence, data } => site.inbox().chunk(local_id, &peer_id, &transfer_id, Some(sequence), &data, bridgey_core::fast::MAX_PLAINTEXT),
                    Event::Closed { local_id, peer_id, reason, .. } => {
                        if let Some(p) = peer_id {
                            if site.sessions.lock().unwrap().get(&p).is_some_and(|h| h.local_id == local_id) {
                                site.sessions.lock().unwrap().remove(&p);
                                site.maps.lock().unwrap().remove(&p);
                            }
                        }
                        site.inbox().closed(local_id, &reason);
                        return;
                    }
                }
            }
        });
    }

    fn lines(&self, command: &str) -> Vec<Value> {
        self.audit.lock().unwrap().iter().filter(|l| l["command"] == command).cloned().collect()
    }
}

impl Host for Site {
    fn config(&self) -> Result<Config, String> {
        self.config.lock().unwrap().parse().map(|table| Config { table }).map_err(|e: toml::de::Error| e.to_string())
    }

    fn policy(&self, config: &Config) -> Result<Policy, String> {
        Policy::new(&self.home(), &config.machine_folders().iter().map(PathBuf::from).collect::<Vec<_>>())
    }

    fn name(&self) -> String {
        self.local.name()
    }

    fn peer(&self, id: &str) -> Option<Peer> {
        self.peers.lock().unwrap().get(id).cloned()
    }

    fn session(&self, id: &str) -> Option<Handle> {
        self.sessions.lock().unwrap().get(id).filter(|h| h.is_open()).cloned()
    }

    fn connect<'a>(&'a self, peer: &'a Peer, timeout: Duration) -> Connecting<'a> {
        Box::pin(async move {
            let link = self.link.get().unwrap();
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline && link.up.load(Ordering::Relaxed) {
                link.join().await;
                if let Some(h) = self.session(&peer.device_id).filter(|_| self.maps.lock().unwrap().contains_key(&peer.device_id)) {
                    return Ok(h);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(CliError::new("unreachable", "no way there"))
        })
    }

    fn patience(&self) -> Duration {
        WAIT
    }

    fn features(&self, id: &str) -> Map<String, Value> {
        self.maps.lock().unwrap().get(id).cloned().unwrap_or_default()
    }

    fn switches(&self) -> Switches {
        Switches::default()
    }

    fn route(&self, _id: &str) -> Option<String> {
        Some("lan".into())
    }

    fn transfer(&self, info: TransferInfo) {
        self.rows.lock().unwrap().insert(info.transfer_id.clone(), info);
    }

    fn audit(&self, entry: Value) {
        self.audit.lock().unwrap().push(entry);
    }
}

impl Link {
    /// Connects the two when they are not.
    async fn join(&self) {
        let _one = self.joining.lock().await;
        let (Some(a), Some(b)) = (self.sites[0].upgrade(), self.sites[1].upgrade()) else { return };
        let ready = || a.session(b.id()).is_some() && b.session(a.id()).is_some() && !Host::features(&*a, b.id()).is_empty() && !Host::features(&*b, a.id()).is_empty();
        if ready() {
            return;
        }
        let (outer, inner) = (TcpListener::bind("127.0.0.1:0").await.unwrap(), TcpListener::bind("127.0.0.1:0").await.unwrap());
        let dialled = TcpStream::connect(outer.local_addr().unwrap()).await.unwrap();
        let mut near = outer.accept().await.unwrap().0;
        let mut far = TcpStream::connect(inner.local_addr().unwrap()).await.unwrap();
        let accepted = inner.accept().await.unwrap().0;
        let mut left = self.cuts.lock().unwrap().pop().unwrap_or(u64::MAX);
        let moved = self.moved.clone();
        tokio::spawn(async move {
            let (mut x, mut y) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
            while left > 0 {
                let n = tokio::select! {
                    n = near.read(&mut x) => { let n = n.unwrap_or(0); if n > 0 && far.write_all(&x[..n]).await.is_err() { return } n }
                    n = far.read(&mut y) => { let n = n.unwrap_or(0); if n > 0 && near.write_all(&y[..n]).await.is_err() { return } n }
                };
                if n == 0 {
                    return;
                }
                left = left.saturating_sub(n as u64);
                moved.fetch_add(n as u64, Ordering::Relaxed);
            }
        });
        b.serve(accepted, Mode::Listen);
        a.serve(dialled, Mode::Dial);
        until("a session", ready).await;
    }
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "{what}: not seen");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// `a` and `b` trust each other with everything.
async fn pair() -> Pair {
    let (a, b) = (Site::new("here"), Site::new("there"));
    a.trust(&b, true, true);
    b.trust(&a, true, true);
    let link = Arc::new(Link { sites: [Arc::downgrade(&a), Arc::downgrade(&b)], cuts: Mutex::default(), up: AtomicBool::new(true), moved: Arc::default(), joining: Default::default() });
    let _ = (a.link.set(link.clone()), b.link.set(link.clone()));
    Pair { a, b, link }
}

type Run = (Result<Value, CliError>, Vec<Value>);

impl Pair {
    async fn send_with(&self, paths: &[&Path], dest: &str, more: Value, stop: &Stop) -> Run {
        let mut args = json!({"paths": paths, "dest": dest, "caller": {"label": "test run"}});
        args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let r = tokio::time::timeout(WAIT * 2, self.a.engine.send(&self.a.peer_of(&self.b), &args, &tx, stop)).await.expect("it ends");
        (r, std::iter::from_fn(|| rx.try_recv().ok()).collect())
    }

    async fn send(&self, paths: &[&Path], dest: &str, more: Value) -> Value {
        self.send_with(paths, dest, more, &Stop::default()).await.0.unwrap()
    }

    async fn send_error(&self, paths: &[&Path], dest: &str) -> String {
        self.send_with(paths, dest, json!({}), &Stop::default()).await.0.unwrap_err().code
    }

    /// `a` fetches from `b`.
    async fn get(&self, paths: &[&str], dest: &Path, more: Value) -> Run {
        let mut args = json!({"paths": paths, "dest": dest, "caller": {"label": "test run"}});
        args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let r = tokio::time::timeout(WAIT * 2, self.a.engine.get(&self.a.peer_of(&self.b), &args, &tx, &Stop::default())).await.expect("it ends");
        (r, std::iter::from_fn(|| rx.try_recv().ok()).collect())
    }

    /// A request `a` makes up itself, as a machine that was taken over would.
    async fn raw(&self, body: Value) -> Result<Value, String> {
        ask_raw(&self.a, &self.b, body).await
    }

    /// A batch of `a` at `b` with these entries, ready for its files. The plan, one word each.
    async fn plan(&self, batch: &str, dest: &str, entries: &[(&str, &str)]) -> Vec<String> {
        self.raw(json!({"op": "put", "batch": batch, "dest": dest, "single": false, "trailingSlash": true, "ifExists": "error"})).await.unwrap();
        let entries: Vec<Value> = entries.iter().enumerate().map(|(i, (kind, path))| json!({"i": i, "path": path, "kind": kind, "size": 3, "mtimeMs": 1000, "exec": false})).collect();
        let v = self.raw(json!({"op": "entries", "batch": batch, "seq": 0, "last": true, "entries": entries})).await.unwrap();
        v["plan"].as_array().unwrap().iter().map(|p| p["code"].as_str().or(p["do"].as_str()).unwrap().to_string()).collect()
    }
}

async fn ask_raw(from: &Arc<Site>, to: &Arc<Site>, body: Value) -> Result<Value, String> {
    let h = from.connect(&from.peer_of(to), WAIT).await.unwrap();
    match from.engine.ask(to.id(), &h, body).await {
        Ok(mut parts) => Ok(parts.pop().unwrap()),
        Err(Lost::Refused(e)) => Err(e.code),
        Err(Lost::Session) => Err("session".into()),
    }
}

fn put(path: &Path, data: &[u8], mtime_ms: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
    fs::File::options().write(true).open(path).unwrap().set_modified(UNIX_EPOCH + Duration::from_millis(mtime_ms)).unwrap();
}

fn pattern(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| ((i + seed) * 31 % 251) as u8).collect()
}

/// A path, and for a file its contents, time and executable bit.
type Seen = (String, Option<(Vec<u8>, u64, bool)>);

/// Every file and folder beneath `dir`, with contents, time and the executable bit; partials would show too.
fn tree(dir: &Path) -> Vec<Seen> {
    fn walk(top: &Path, dir: &Path, out: &mut Vec<Seen>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            // A partial may go while this looks.
            let (path, Ok(meta)) = (e.path(), e.metadata()) else { continue };
            let name = path.strip_prefix(top).unwrap().to_str().unwrap().to_string();
            if meta.is_dir() {
                out.push((name, None));
                walk(top, &path, out);
            } else if meta.is_file() {
                let mtime = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
                let Ok(bytes) = fs::read(&path) else { continue };
                out.push((name, Some((bytes, mtime, meta.permissions().mode() & 0o100 != 0))));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn codes(v: &Value) -> Vec<(String, String)> {
    v["failed"].as_array().unwrap().iter().map(|f| (f["path"].as_str().unwrap().to_string(), f["code"].as_str().unwrap().to_string())).collect()
}

fn no_partials(dir: &Path) {
    let left: Vec<String> = tree(dir).into_iter().map(|e| e.0).filter(|n| n.contains(".bridgey-")).collect();
    assert_eq!(left, Vec::<String>::new());
}

fn sample(dir: &Path) {
    put(&dir.join("read me.txt"), b"hello", 1_700_000_000_123);
    put(&dir.join("sub/run.sh"), b"#!/bin/sh\n", 1_600_000_000_000);
    fs::set_permissions(dir.join("sub/run.sh"), fs::Permissions::from_mode(0o4755)).unwrap();
    put(&dir.join("sub/deep/big.bin"), &pattern(3 * MIB + 17, 0), 1_500_000_000_999);
    put(&dir.join("sub/empty.txt"), b"", 1_500_000_000_000);
    fs::create_dir_all(dir.join("nothing in it")).unwrap();
}

// endregion

// region Whole commands

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_goes_there_and_comes_back() {
    let p = pair().await;
    let source = p.a.home().join("photos");
    sample(&source);
    let before = tree(&source);
    symlink("/etc/hosts", source.join("a link")).unwrap();

    let (r, events) = p.send_with(&[&source], "~/in/", json!({}), &Stop::default()).await;
    let r = r.unwrap();
    let there = p.b.home().join("in/photos");
    assert_eq!(tree(&there), before, "contents, times and the executable bit");
    assert_eq!(fs::metadata(there.join("sub/run.sh")).unwrap().permissions().mode() & 0o7777, 0o700, "never setuid, and only for its owner");
    assert_eq!((r["files"].as_u64(), r["skipped"].as_u64(), r["root"].as_str(), r["route"].as_str()), (Some(4), Some(0), there.to_str(), Some("lan")));
    assert_eq!(r["bytes"].as_u64(), Some(3 * MIB as u64 + 17 + 5 + 10));
    assert_eq!(codes(&r), vec![]);
    assert!(events.iter().any(|e| e["event"] == "plan" && e["files"] == 4 && e["skipped"] == 0));
    assert_eq!((r["left"].as_u64(), &r["closed"]), (Some(1), &json!([])), "the link, on its own");

    // Again: nothing to do.
    let r = p.send(&[&source], "~/in/", json!({})).await;
    assert_eq!((r["files"].as_u64(), r["skipped"].as_u64()), (Some(0), Some(4)));

    // And back, to a new name.
    let back = p.a.home().join("back");
    let (r, events) = p.get(&["~/in/photos"], &back, json!({})).await;
    let r = r.unwrap();
    assert_eq!(tree(&back), before);
    assert_eq!((r["files"].as_u64(), r["root"].as_str()), (Some(4), back.to_str()));
    assert!(events.iter().any(|e| e["event"] == "plan" && e["files"] == 4));
    let (r, _) = p.get(&["~/in/photos"], &back, json!({})).await;
    assert_eq!(r.unwrap()["files"], 4, "the folder is there now, so it goes into it, as cp -r does");
    assert_eq!(tree(&back.join("photos")), before);

    // One line each time, on both machines: the folder, the totals and who ran it, and no file names.
    for (site, command, folder) in [(&p.a, "machine.put", &there), (&p.b, "machine.put", &p.b.home().join("in")), (&p.a, "machine.get", &back), (&p.b, "machine.get", &there)] {
        let lines = site.lines(command);
        assert_eq!(lines.len(), 2, "{command}");
        assert_eq!((lines[0]["files"].as_u64(), lines[0]["outcome"].as_str(), lines[0]["folder"].as_str(), lines[0]["caller"]["label"].as_str()), (Some(4), Some("ok"), folder.to_str(), Some("test run")), "{command}");
        assert!(!lines[0].to_string().contains("run.sh"));
    }
    for site in [&p.a, &p.b] {
        assert!(site.rows.lock().unwrap().values().all(|r| r.state == "done" && r.ended_at.is_some()));
        let st = site.engine.lock();
        assert!(st.incoming.is_empty() && st.outgoing.is_empty() && st.expected.is_empty() && st.files.is_empty() && st.answers.is_empty(), "nothing is kept");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_different_file_is_left_alone_then_replaced_then_renamed() {
    let p = pair().await;
    let (from, to) = (p.a.home().join("d"), p.b.home().join("d"));
    for (name, here, there) in [("other.txt", "new words", "old"), ("size.txt", "abc", "xyz"), ("touched.txt", "same", "same")] {
        put(&from.join(name), here.as_bytes(), 2_000_000);
        put(&to.join(name), there.as_bytes(), 1_000_000);
    }
    put(&from.join("fresh.txt"), b"fresh", 2_000_000);

    let r = p.send(&[&from], "~", json!({})).await;
    let mut failed = codes(&r);
    failed.sort();
    assert_eq!(failed, [("d/other.txt".to_string(), "exists".to_string()), ("d/size.txt".into(), "exists".into())], "by size, and by hash when the size is the same");
    assert_eq!((r["files"].as_u64(), r["skipped"].as_u64()), (Some(1), Some(1)), "the rest goes, and equal contents are skipped whatever the time");
    assert_eq!(fs::read(to.join("other.txt")).unwrap(), b"old");
    assert_eq!(fs::read(to.join("size.txt")).unwrap(), b"xyz");
    assert_eq!(p.b.lines("machine.put")[0]["outcome"], "exists");

    let r = p.send(&[&from], "~", json!({"ifExists": "skip"})).await;
    assert_eq!((codes(&r).len(), r["files"].as_u64(), r["skipped"].as_u64()), (0, Some(0), Some(4)));

    let r = p.send(&[&from], "~", json!({"ifExists": "rename"})).await;
    assert_eq!((codes(&r).len(), r["files"].as_u64(), r["renamed"].as_u64()), (0, Some(2), Some(2)));
    assert_eq!(fs::read(to.join("other 2.txt")).unwrap(), b"new words");
    assert_eq!(fs::read(to.join("size 2.txt")).unwrap(), b"abc");
    assert_eq!(fs::read(to.join("other.txt")).unwrap(), b"old");

    // The same for a get, where the one who asks chooses.
    let (r, _) = p.get(&["~/d/other.txt"], &from, json!({})).await;
    assert_eq!(codes(&r.unwrap()), [("other.txt".to_string(), "exists".to_string())]);
    let r = p.send(&[&from], "~", json!({"ifExists": "replace"})).await;
    assert_eq!((codes(&r).len(), r["files"].as_u64()), (0, Some(2)));
    assert_eq!(fs::read(to.join("other.txt")).unwrap(), b"new words");
    assert_eq!(fs::read(to.join("size.txt")).unwrap(), b"abc");
    let (r, _) = p.get(&["~/d/other 2.txt"], &from.join("other.txt"), json!({"ifExists": "rename"})).await;
    assert_eq!(r.unwrap()["skipped"], 1, "equal by now");
    no_partials(&p.b.home());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_file_is_placed_as_cp_places_it() {
    let p = pair().await;
    let file = p.a.home().join("a.txt");
    put(&file, b"one", 5000);
    let home = p.b.home();
    fs::create_dir_all(home.join("dir")).unwrap();
    for (dest, lands) in [("~/dir", "dir/a.txt"), ("~/new.txt", "new.txt"), ("~/made/for it.txt", "made/for it.txt"), ("~/slash/", "slash/a.txt"), ("", "a.txt")] {
        let r = p.send(&[&file], dest, json!({})).await;
        assert_eq!((r["files"].as_u64(), r["root"].as_str()), (Some(1), home.join(lands).to_str()), "{dest}");
        assert_eq!(fs::read(home.join(lands)).unwrap(), b"one", "{dest}");
    }
    // The log has the folder and not the name of the file.
    assert!(p.a.lines("machine.put").iter().chain(&p.b.lines("machine.put")).all(|l| !l["folder"].as_str().unwrap().contains(".txt")));
    // A link named on the command line is followed, and keeps the link's name.
    symlink(&file, p.a.home().join("latest")).unwrap();
    p.send(&[&p.a.home().join("latest")], "~/dir", json!({})).await;
    assert_eq!(fs::read(home.join("dir/latest")).unwrap(), b"one");
    // A folder cannot take the place of a file, and two sources need a folder.
    assert_eq!(p.send_error(&[&p.a.home()], "~/new.txt").await, "usage");
    assert_eq!(p.send_error(&[&file, &p.a.home().join("latest")], "~/new.txt").await, "usage");
    assert_eq!(p.send_error(&[&file, &file], "~/dir").await, "usage");
    assert_eq!(p.send_error(&[&p.a.home().join("gone")], "~").await, "not_found");
    // Left out by pattern.
    put(&p.a.home().join("src/keep.rs"), b"k", 1);
    put(&p.a.home().join("src/target/x.o"), b"x", 1);
    p.send(&[&p.a.home().join("src")], "~", json!({"exclude": ["target/"]})).await;
    assert_eq!(tree(&home.join("src")).iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["keep.rs"]);
}

/// The link drops twice in the middle: the command goes on by itself from what the other end has.
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_session_goes_on() {
    let p = pair().await;
    let from = p.a.home().join("much");
    for i in 0..6 {
        put(&from.join(format!("{i}.bin")), &pattern(4 * MIB + i, i), 1_000_000 + i as u64);
    }
    *p.link.cuts.lock().unwrap() = vec![8 * MIB as u64, 9 * MIB as u64];
    let (r, events) = p.send_with(&[&from], "~", json!({}), &Stop::default()).await;
    let r = r.unwrap();
    assert_eq!((r["files"].as_u64(), codes(&r).len()), (Some(6), 0));
    assert_eq!(tree(&p.b.home().join("much")), tree(&from));
    assert_eq!(events.iter().filter(|e| e["event"] == "reconnecting").count(), 2);
    let lines = p.b.lines("machine.put");
    assert_eq!((lines.len(), lines[0]["files"].as_u64()), (1, Some(6)), "one batch, each file once");

    *p.link.cuts.lock().unwrap() = vec![8 * MIB as u64];
    p.a.sessions.lock().unwrap().values().for_each(|h| h.close("test"));
    until("the session to end", || p.a.sessions.lock().unwrap().is_empty() && p.b.sessions.lock().unwrap().is_empty()).await;
    let back = p.a.home().join("back");
    let (r, events) = p.get(&["much"], &back, json!({})).await;
    assert_eq!(r.unwrap()["files"], 6);
    assert_eq!(tree(&back), tree(&from));
    assert_eq!(events.iter().filter(|e| e["event"] == "reconnecting").count(), 1);
    no_partials(&p.b.home());
}

/// A large file goes on from the bytes the other end kept, and does not start again.
#[tokio::test(flavor = "multi_thread")]
async fn a_large_file_continues_where_it_stopped() {
    let p = pair().await;
    let file = p.a.home().join("large.bin");
    put(&file, &pattern(24 * MIB, 5), 1_000_000);
    *p.link.cuts.lock().unwrap() = vec![16 * MIB as u64];
    let r = p.send(&[&file], "~", json!({})).await;
    assert_eq!((r["files"].as_u64(), codes(&r).len()), (Some(1), 0));
    assert_eq!(fs::read(p.b.home().join("large.bin")).unwrap(), fs::read(&file).unwrap());
    let moved = p.link.moved.load(Ordering::Relaxed) as usize;
    assert!(moved < 34 * MIB, "{moved} bytes: starting again would take 40 MiB");
    no_partials(&p.b.home());
}

/// Thousands of tiny files in one batch: every one arrives, in its own place.
#[tokio::test(flavor = "multi_thread")]
async fn thousands_of_tiny_files() {
    let p = pair().await;
    let from = p.a.home().join("many");
    for i in 0..2000 {
        put(&from.join(format!("{}/{i}.txt", i % 50)), format!("file {i}").as_bytes(), 1_000_000 + i);
    }
    let r = p.send(&[&from], "~", json!({})).await;
    assert_eq!((r["files"].as_u64(), codes(&r).len()), (Some(2000), 0));
    assert_eq!(tree(&p.b.home().join("many")), tree(&from));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_comes_in_pages_and_marks_blocked_places() {
    let p = pair().await;
    let many = p.b.home().join("many");
    fs::create_dir_all(&many).unwrap();
    for i in 0..1200 {
        fs::write(many.join(format!("a rather long name for a file {i:04}.txt")), b"").unwrap();
    }
    fs::create_dir_all(p.b.home().join(".ssh")).unwrap();
    let ls = |path: &'static str| {
        let (engine, peer) = (p.a.engine.clone(), p.a.peer_of(&p.b));
        async move { engine.list(&peer, &json!({"path": path})).await }
    };
    let v = ls("many").await.unwrap();
    let names: Vec<&str> = v["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!((names.len(), v["truncated"].as_bool()), (1200, Some(false)));
    assert!(names.windows(2).all(|w| w[0] < w[1]));
    let v = ls("").await.unwrap();
    let entry = |name: &str| v["entries"].as_array().unwrap().iter().find(|e| e["name"] == name).unwrap().clone();
    assert_eq!((entry(".ssh")["blocked"].as_bool(), entry("many").get("blocked")), (Some(true), None));
    assert_eq!(ls("many/a rather long name for a file 0007.txt").await.unwrap()["entries"].as_array().unwrap().len(), 1);
    assert_eq!(ls("~/.ssh").await.unwrap_err().code, "path_blocked");
    assert_eq!(ls("/etc").await.unwrap_err().code, "path_not_allowed");
    assert_eq!(ls("gone").await.unwrap_err().code, "not_found");
    assert_eq!(p.b.lines("machine.list").len(), 6, "one for each look, not for each page");
}

// endregion

// region Who may do what

#[tokio::test(flavor = "multi_thread")]
async fn trust_and_the_switch_decide_first() {
    let p = pair().await;
    let file = p.a.home().join("a.txt");
    put(&file, b"one", 5000);
    let got = p.a.home().join("got");
    put(&p.b.home().join("b.txt"), b"two", 5000);

    p.b.trust(&p.a, true, false);
    assert_eq!(p.send_error(&[&file], "~").await, "access_denied");
    assert_eq!(p.get(&["b.txt"], &got, json!({})).await.0.unwrap()["files"], 1);
    p.b.trust(&p.a, false, true);
    assert_eq!(p.get(&["b.txt"], &got, json!({})).await.0.unwrap_err().code, "access_denied");
    assert_eq!(p.raw(json!({"op": "list", "path": "~"})).await.unwrap_err(), "access_denied");
    assert_eq!(p.send(&[&file], "~", json!({})).await["files"], 1);

    // A machine that may not read is not told what a file here is: the same size gets no fingerprint.
    put(&p.b.home().join("pin"), b"123", 1);
    assert_eq!(p.plan(&crypto::uuid4(), "~", &[("file", "pin")]).await, ["exists"]);
    p.b.trust(&p.a, true, true);
    assert_eq!(p.plan(&crypto::uuid4(), "~", &[("file", "pin")]).await, ["hash"]);

    p.b.peers.lock().unwrap().get_mut(p.a.id()).unwrap().machine = None;
    assert_eq!(p.send_error(&[&file], "~").await, "not_trusted");
    p.b.trust(&p.a, true, true);
    for (config, code) in [("", "not_set_up"), ("[machines]\nenabled = \"off\"\n", "not_set_up"), ("not [ toml", "not_set_up")] {
        *p.b.config.lock().unwrap() = config.into();
        for body in [json!({"op": "list", "path": "~"}), json!({"op": "put", "batch": crypto::uuid4(), "dest": "~"}), json!({"op": "get", "batch": crypto::uuid4(), "paths": ["b.txt"]})] {
            assert_eq!(p.raw(body).await.unwrap_err(), code, "{config:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_outside_or_blocked_is_refused() {
    let p = pair().await;
    let file = p.a.home().join("authorized_keys");
    put(&file, b"key", 5000);
    let outside = p.b.temp.dir("outside");
    symlink(&outside, p.b.home().join("way out")).unwrap();
    fs::create_dir_all(p.b.home().join(".ssh")).unwrap();
    for (dest, code) in [("~/.ssh/", "path_blocked"), ("~/.bashrc", "path_blocked"), ("/etc/", "path_not_allowed"), ("~/../outside/", "path_not_allowed"), ("~/way out/", "path_not_allowed"), (outside.to_str().unwrap(), "path_not_allowed")] {
        assert_eq!(p.send_error(&[&file], dest).await, code, "{dest}");
    }
    // The same places inside a batch that begins in a fine one.
    let acts = p.plan(&crypto::uuid4(), "~", &[("dir", "way out"), ("file", "way out/x"), ("dir", ".ssh"), ("file", ".ssh/authorized_keys"), ("file", ".zshrc"), ("file", "fine.txt")]).await;
    assert_eq!(acts, ["path_not_allowed", "parent_refused", "path_blocked", "parent_refused", "path_blocked", "send"]);
    assert_eq!(p.get(&["~/.ssh"], &p.a.home().join("x"), json!({})).await.0.unwrap_err().code, "path_blocked");
    // A folder with a blocked place in it comes without it, and says so.
    put(&p.b.home().join(".ssh/id"), b"secret", 1);
    let (r, _) = p.get(&["~"], &p.a.home().join("all"), json!({"exclude": ["way out"]})).await;
    let r = r.unwrap();
    assert_eq!((codes(&r).len(), &r["closed"]), (0, &json!(["home/.ssh"])), "once, and not as a failure");
    assert!(!p.a.home().join("all/.ssh").exists());
    assert!(fs::read_dir(&outside).unwrap().next().is_none() && fs::read_dir(p.b.home().join(".ssh")).unwrap().count() == 1);
}

/// `bridgey allow --remove` counts at once, also for a batch that is under way.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_removed_while_running_is_closed_at_once() {
    let p = pair().await;
    let extra = p.b.temp.dir("extra");
    put(&extra.join("there.txt"), b"abc", 1);
    let dest = format!("{}/", extra.display());
    let with = format!("[machines]\nenabled = \"on\"\nfolders = [\"{}\"]\n", extra.display());
    *p.b.config.lock().unwrap() = with.clone();
    let batch = crypto::uuid4();
    assert_eq!(p.plan(&batch, &dest, &[("file", "one.txt"), ("file", "two.txt")]).await, ["send", "send"]);
    let place = |i: u64| p.b.engine.place(p.a.id(), &json!({"batch": batch, "i": i}), 3).map(|_| ()).err();
    assert_eq!(place(0), None);
    *p.b.config.lock().unwrap() = "[machines]\nenabled = \"on\"\n".into();
    assert_eq!(place(1), Some("path_not_allowed"));
    assert_eq!(p.raw(json!({"op": "list", "path": dest})).await.unwrap_err(), "path_not_allowed");
    assert_eq!(p.raw(json!({"op": "put", "batch": crypto::uuid4(), "dest": dest})).await.unwrap_err(), "path_not_allowed");
    assert_eq!(p.get(&[extra.to_str().unwrap()], &p.a.home().join("x"), json!({})).await.0.unwrap_err().code, "path_not_allowed");
    // Trust taken away, or settings nobody can read, close it as well.
    *p.b.config.lock().unwrap() = with;
    assert_eq!(place(1), None);
    let batch2 = crypto::uuid4();
    p.plan(&batch2, "~", &[("file", "x")]).await;
    p.b.trust(&p.a, true, false);
    assert_eq!(p.b.engine.place(p.a.id(), &json!({"batch": batch2, "i": 0}), 3).err(), Some("denied"));
    p.b.trust(&p.a, true, true);
    *p.b.config.lock().unwrap() = "not [ toml".into();
    assert_eq!(p.b.engine.place(p.a.id(), &json!({"batch": batch2, "i": 0}), 3).err(), Some("denied"));
}

/// The floor of free space holds for a batch as it does for the inbox, file by file.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_without_room_is_refused_and_the_rest_goes() {
    let p = pair().await;
    let from = p.a.home().join("d");
    put(&from.join("large.bin"), &pattern(2 * MIB, 1), 1);
    put(&from.join("small.txt"), b"small", 1);
    // 2 GiB stay free; one MiB more than that is there.
    p.b.free.store((2 << 30) + MIB as u64, Ordering::Relaxed);
    let r = p.send(&[&from], "~", json!({})).await;
    assert_eq!((codes(&r), r["files"].as_u64()), (vec![("d/large.bin".to_string(), "insufficient_space".to_string())], Some(1)));
    assert_eq!(tree(&p.b.home().join("d")).iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["small.txt"]);
    assert_eq!(p.b.lines("machine.put")[0]["outcome"], "partial");
}

// endregion

// region A machine that is wrong or taken over

#[tokio::test(flavor = "multi_thread")]
async fn names_that_mean_another_place_or_clash_are_refused() {
    let p = pair().await;
    let long = "x".repeat(300);
    let acts = p
        .plan(
            &crypto::uuid4(),
            "~/in/",
            &[
                ("file", "../up"), ("file", "/etc/x"), ("file", "a//b"), ("file", "."), ("file", "nul\0"), ("file", &long), ("socket", "s"), ("file", "no folder/x"),
                ("file", "Photo.jpg"), ("file", "photo.JPG"), ("file", "caf\u{e9}"), ("file", "cafe\u{301}"),
                ("dir", "Sub"), ("dir", "sub"), ("file", "sub/x"), ("file", "Sub/x"), ("file", "Sub/X"), ("dir", "Photo.jpg"),
            ],
        )
        .await;
    assert_eq!(
        acts,
        [
            "bad_name", "bad_name", "bad_name", "bad_name", "bad_name", "bad_name", "not_a_file", "parent_refused",
            "send", "name_clash", "send", "name_clash",
            "skip", "name_clash", "parent_refused", "send", "name_clash", "name_clash",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_needs_a_place_in_a_plan() {
    let p = pair().await;
    let batch = crypto::uuid4();
    put(&p.b.home().join("in/there.txt"), b"other words", 1);
    assert_eq!(p.plan(&batch, "~/in", &[("file", "a.txt"), ("file", "there.txt"), ("dir", "d")]).await, ["send", "exists", "skip"]);
    let place = |machine: Value, size: u64| p.b.engine.place(p.a.id(), &machine, size).map(|_| ()).err();
    assert_eq!(place(json!({"batch": crypto::uuid4(), "i": 0}), 3), Some("unknown_batch"));
    assert_eq!(place(json!("x"), 3), Some("unknown_batch"));
    assert_eq!(place(json!({"batch": batch, "i": 3}), 3), Some("not_asked"));
    assert_eq!(place(json!({"batch": batch, "i": 1}), 3), Some("not_asked"), "left alone, whatever the other end thinks");
    assert_eq!(place(json!({"batch": batch, "i": 2}), 3), Some("not_asked"));
    assert_eq!(place(json!({"batch": batch, "i": 0}), 4), Some("file_changed"));
    // Another trusted machine has no part in it.
    let other = Site::new("other");
    p.b.trust(&other, true, true);
    assert_eq!(p.b.engine.place(other.id(), &json!({"batch": batch, "i": 0}), 3).err(), Some("unknown_batch"));

    // A file that took the name after the plan is never written over.
    let slot = p.b.engine.place(p.a.id(), &json!({"batch": batch, "i": 0}), 3).unwrap();
    assert_eq!(place(json!({"batch": batch, "i": 0}), 3), Some("busy"));
    let part = ".bridgey-00000000-0000-4000-8000-000000000001.part";
    let mut f = slot.create(part).unwrap();
    std::io::Write::write_all(&mut f, b"abc").unwrap();
    fs::write(p.b.home().join("in/a.txt"), b"mine").unwrap();
    // It arrived, and waits for its name. `finish` says what came of it.
    slot.save(f, part).unwrap();
    assert_eq!(place(json!({"batch": batch, "i": 0}), 3), Some("saved"));
    let v = p.raw(json!({"op": "finish", "batch": batch})).await.unwrap();
    assert_eq!(v["saved"], 0);
    assert!(v["failed"].as_array().unwrap().contains(&json!({"path": "a.txt", "code": "exists"})), "{v}");
    assert_eq!(fs::read(p.b.home().join("in/a.txt")).unwrap(), b"mine");
    no_partials(&p.b.home());
    // Nor is a partial given a name that is no longer the file that was written.
    let batch = crypto::uuid4();
    p.plan(&batch, "~/in", &[("file", "b.txt")]).await;
    let slot = p.b.engine.place(p.a.id(), &json!({"batch": batch, "i": 0}), 3).unwrap();
    let mut f = slot.create(part).unwrap();
    std::io::Write::write_all(&mut f, b"abc").unwrap();
    fs::rename(p.b.home().join("in").join(part), p.b.home().join("in/kept")).unwrap();
    fs::write(p.b.home().join("in").join(part), b"abc").unwrap();
    slot.save(f, part).unwrap();
    let v = p.raw(json!({"op": "finish", "batch": batch})).await.unwrap();
    assert_eq!(v["failed"][0]["code"], "storage");
    assert!(!p.b.home().join("in/b.txt").exists());
}

/// Only the answer to `finish` says that files are saved. When the other end lost the batch before it, small files that
/// had arrived are sent again. When only the answer was lost it is given again, and nothing is sent or renamed twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_finish_loses_no_file() {
    for (lost, rule, again) in [("batch", "error", true), ("answer", "error", false), ("answer", "rename", false)] {
        let p = pair().await;
        let from = p.a.home().join("d");
        for i in 0..20 {
            put(&from.join(format!("{i}.txt")), format!("file {i}").as_bytes(), 1_000_000 + i);
        }
        if rule == "rename" {
            put(&p.b.home().join("d/3.txt"), b"another", 1);
        }
        p.b.engine.lock().trip = Some(lost);
        let (r, events) = p.send_with(&[&from], "~", json!({"ifExists": rule}), &Stop::default()).await;
        let r = r.unwrap();
        assert_eq!((r["files"].as_u64(), r["skipped"].as_u64(), codes(&r).len()), (Some(20), Some(0), 0), "{lost} {rule}");
        assert_eq!(r["renamed"].as_u64(), Some(u64::from(rule == "rename")), "{lost} {rule}");
        assert_eq!(tree(&p.b.home().join("d")).len(), if rule == "rename" { 21 } else { 20 }, "{lost} {rule}");
        assert_eq!(fs::read(p.b.home().join("d/7.txt")).unwrap(), b"file 7");
        assert_eq!(events.iter().filter(|e| e["event"] == "reconnecting").count(), 1);
        assert_eq!(p.b.lines("machine.put").len(), if again { 2 } else { 1 }, "{lost} {rule}");
        no_partials(&p.b.home());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_get_takes_only_what_was_asked_for() {
    let p = pair().await;
    // `b` may do nothing at `a`: only the get lets it answer.
    p.a.trust(&p.b, false, false);
    let (batch, dest) = (crypto::uuid4(), p.a.home().join("dest"));
    // A link where a folder of the batch would be: not followed, also when it stays in the home folder.
    fs::create_dir_all(dest.join("photos")).unwrap();
    symlink(p.a.home(), dest.join("photos/out")).unwrap();
    let expected = |names: &[&str]| Arc::new(Expected { dest: format!("{}/", dest.display()), if_exists: IfExists::Error, names: names.iter().map(|n| n.to_string()).collect(), batch: Mutex::new(None) });
    let put = |name: &str, kind: &str| json!({"op": "put", "batch": batch, "dest": p.a.home().join("elsewhere"), "ifExists": "replace", "single": true, "sourceName": name, "sourceKind": kind});
    assert_eq!(ask_raw(&p.b, &p.a, put("photos", "dir")).await.unwrap_err(), "access_denied", "no command waits for it");

    p.a.engine.lock().expected.insert(key(p.b.id(), &batch), expected(&["photos"]));
    assert_eq!(ask_raw(&p.b, &p.a, put(".ssh", "dir")).await.unwrap_err(), "usage", "another name");
    let v = ask_raw(&p.b, &p.a, put("photos", "dir")).await.unwrap();
    assert_eq!((v["root"].as_str(), v["ifExists"].as_str()), (dest.join("photos").to_str(), Some("error")), "the place and the rule are the asker's");
    let entry = |i: u64, kind: &str, path: &str| json!({"i": i, "path": path, "kind": kind, "size": 3, "mtimeMs": 1, "exec": false});
    let entries = json!([entry(0, "dir", "photos"), entry(1, "file", "photos/a.jpg"), entry(2, "file", "extra.txt"), entry(3, "dir", ".config"), entry(4, "dir", "photos/out"), entry(5, "file", "photos/out/x"), entry(6, "file", "photos/out")]);
    let v = ask_raw(&p.b, &p.a, json!({"op": "entries", "batch": batch, "seq": 0, "last": true, "entries": entries})).await.unwrap();
    let acts: Vec<&str> = v["plan"].as_array().unwrap().iter().map(|a| a["code"].as_str().or(a["do"].as_str()).unwrap()).collect();
    assert_eq!(acts, ["skip", "send", "not_asked", "not_asked", acts[4], "parent_refused", "name_clash"]);
    assert!(["link", "not_a_folder"].contains(&acts[4]), "{}", acts[4]);
    assert!(!p.a.home().join("elsewhere").exists());
    // The command ended: nothing is taken for that batch any more.
    p.a.engine.lock().expected.remove(&key(p.b.id(), &batch));
    let b = p.a.engine.lock().incoming.values().next().cloned().unwrap();
    p.a.engine.end(&b, "cancelled");
    assert_eq!(p.a.engine.place(p.b.id(), &json!({"batch": batch, "i": 1}), 3).err(), Some("unknown_batch"));
    assert_eq!(ask_raw(&p.b, &p.a, put("photos", "dir")).await.unwrap_err(), "access_denied");
    assert_eq!(ask_raw(&p.b, &p.a, json!({"op": "put", "batch": crypto::uuid4()})).await.unwrap_err(), "access_denied");
}

#[tokio::test(flavor = "multi_thread")]
async fn plans_out_of_order_and_too_many_batches_end() {
    let p = pair().await;
    let entry = |i: u64| json!({"i": i, "path": format!("{i}"), "kind": "file", "size": 1, "mtimeMs": 1, "exec": false});
    for (seq, entries) in [(1, json!([entry(0)])), (0, json!([entry(5)])), (0, json!("none")), (0, (0..501).map(entry).collect())] {
        let batch = crypto::uuid4();
        p.raw(json!({"op": "put", "batch": batch, "dest": "~"})).await.unwrap();
        // 501 entries do not even fit in a message.
        let r = p.raw(json!({"op": "entries", "batch": batch, "seq": seq, "last": true, "entries": entries})).await;
        assert!(["usage", "too_large"].contains(&r.unwrap_err().as_str()));
        let _ = p.raw(json!({"op": "cancel", "batch": batch})).await;
        assert_eq!(p.raw(json!({"op": "finish", "batch": batch})).await.unwrap_err(), "unknown_batch");
    }
    for _ in 0..MAX_BATCHES {
        p.raw(json!({"op": "put", "batch": crypto::uuid4(), "dest": "~"})).await.unwrap();
    }
    assert_eq!(p.raw(json!({"op": "put", "batch": crypto::uuid4(), "dest": "~"})).await.unwrap_err(), "rate_limited");
    assert_eq!(p.raw(json!({"op": "nonsense", "batch": crypto::uuid4()})).await.unwrap_err(), "unsupported");
}

// endregion

// region Ending early

/// Runs a send of one large file until its bytes arrive at the other end, then `then`; gives the command's error.
async fn interrupted_by(p: &Pair, then: impl FnOnce(&Stop)) -> String {
    let from = p.a.home().join("big");
    put(&from.join("big.bin"), &pattern(96 * MIB, 3), 1);
    let (stop, big) = (Stop::default(), [from.as_path()]);
    let run = p.send_with(&big, "~", json!({}), &stop);
    let act = async {
        until("bytes at the other end", || p.b.engine.lock().incoming.values().any(|b| b.here() > 0)).await;
        then(&stop);
    };
    let ((r, _), ()) = tokio::join!(run, act);
    r.unwrap_err().code
}

/// Nothing of the batch is left at either end: no file, no partial, no state.
async fn nothing_left(p: &Pair) {
    until("the batch to end", || p.b.engine.lock().incoming.is_empty()).await;
    until("the partial to go", || tree(&p.b.home()).iter().all(|e| e.1.is_none())).await;
    until("its line in the log", || !p.b.lines("machine.put").is_empty()).await;
    let st = p.a.engine.lock();
    assert!(st.outgoing.is_empty() && st.files.is_empty() && st.looking.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_command_leaves_nothing() {
    let p = pair().await;
    assert_eq!(interrupted_by(&p, |stop| stop.stop("cancelled")).await, "interrupted");
    nothing_left(&p).await;
    assert_eq!(p.b.lines("machine.put")[0]["outcome"], "cancelled");
    assert_eq!(p.a.lines("machine.put")[0]["outcome"], "interrupted");
}

#[tokio::test(flavor = "multi_thread")]
async fn forgetting_a_machine_ends_its_batches() {
    let p = pair().await;
    // As the daemon's `forget`: the record, the session, then the inbox, which tells the engine.
    let code = interrupted_by(&p, |_| {
        p.b.peers.lock().unwrap().remove(p.a.id());
        if let Some(h) = p.b.sessions.lock().unwrap().remove(p.a.id()) {
            h.close("forgotten");
        }
        p.b.inbox().forget(p.a.id());
    })
    .await;
    assert_eq!(code, "not_trusted");
    nothing_left(&p).await;
    assert_eq!(p.b.lines("machine.put")[0]["outcome"], "forgotten");

    // And at the sending end.
    p.b.trust(&p.a, true, true);
    let code = interrupted_by(&p, |_| {
        p.a.peers.lock().unwrap().remove(p.b.id());
        p.a.inbox().forget(p.b.id());
    })
    .await;
    assert_eq!(code, "not_trusted");
    nothing_left(&p).await;
}

/// The command's own socket closing (Ctrl-C, a closed terminal) stops its work.
#[tokio::test]
async fn a_closed_command_socket_stops_the_work() {
    let (daemon, client) = tokio::net::UnixStream::pair().unwrap();
    let (read, write) = daemon.into_split();
    let (mut reader, mut out) = (BufReader::new(read), Out::new(write));
    let ((tx, rx), stop) = (mpsc::unbounded_channel(), Stop::default());
    let work = async {
        tx.send(json!({"event": "plan"})).unwrap();
        Err(Stop::error(stop.stopped().await, "there"))
    };
    let close = async {
        let mut client = BufReader::new(client);
        let mut line = String::new();
        tokio::io::AsyncBufReadExt::read_line(&mut client, &mut line).await.unwrap();
        line
    };
    let (r, line) = tokio::join!(drive(work, rx, &stop, &mut reader, &mut out), close);
    assert_eq!((r.unwrap_err().code.as_str(), line.as_str()), ("interrupted", "{\"event\":\"plan\"}\n"));
}

// endregion

/// A project outside the home folder, as on a Mac with its code on another volume.
#[tokio::test(flavor = "multi_thread")]
async fn a_project_outside_the_home_folder_goes_whole() {
    let p = pair().await;
    let project = p.a.temp.dir("work/app");
    for f in ["bin/run.sh", ".npmrc", "src/main.rs"] {
        fs::create_dir_all(project.join(f).parent().unwrap()).unwrap();
        fs::write(project.join(f), b"x").unwrap();
    }
    let v = p.send(&[&project], "~/", json!({})).await;
    assert_eq!(codes(&v), vec![], "left out of the project");
}

/// The same on the receiving side, into a folder that was added.
#[tokio::test(flavor = "multi_thread")]
async fn a_bin_folder_lands_in_an_added_folder() {
    let p = pair().await;
    let app = p.b.temp.dir("srv/app");
    *p.b.config.lock().unwrap() = format!("[machines]\nenabled = \"on\"\nfolders = [{:?}]\n", app.display().to_string());
    let bin = p.a.home().join("project/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("run.sh"), b"x").unwrap();
    let r = p.send_with(&[&bin], &format!("{}/", app.display()), json!({}), &Stop::default()).await.0;
    assert_eq!(r.map(|v| codes(&v)).map_err(|e| e.code), Ok(vec![]));
}

/// More than 500 files left alone, then one that failed for another reason: the result and the other machine hear of it.
#[test]
fn a_failure_after_the_first_500_is_not_hidden() {
    let mut f = Failures::default();
    (0..500).for_each(|i| f.add(&format!("f{i}"), "exists"));
    f.add("last", "denied");
    assert_eq!((f.outcome(), f.count()), ("partial", 501));
    let mut v = json!({});
    f.to_wire(&mut v);
    assert_eq!((v["failedMore"].as_u64(), v["failedOther"].as_bool()), (Some(1), Some(true)));
}

/// The owner in a get, which may not read here, is not told what a local file's hash is.
#[tokio::test(flavor = "multi_thread")]
async fn a_get_tells_no_hash_to_a_machine_that_may_not_read() {
    let p = pair().await;
    p.a.trust(&p.b, false, true);
    let dest = p.a.home().join("in");
    put(&dest.join("docs/secret"), b"abc", 5_000);
    let batch = crypto::uuid4();
    let e = Arc::new(Expected { dest: format!("{}/", dest.display()), if_exists: IfExists::Error, names: vec!["docs".into()], batch: Mutex::new(None) });
    p.a.engine.lock().expected.insert(key(p.b.id(), &batch), e);
    ask_raw(&p.b, &p.a, json!({"op": "put", "batch": batch, "single": true, "sourceKind": "dir", "sourceName": "docs"})).await.unwrap();
    let entries = json!([{"i": 0, "path": "docs", "kind": "dir"}, {"i": 1, "path": "docs/secret", "kind": "file", "size": 3, "mtimeMs": 1000}]);
    let v = ask_raw(&p.b, &p.a, json!({"op": "entries", "batch": batch, "seq": 0, "last": true, "entries": entries})).await.unwrap();
    assert!(v["plan"][1]["sha256"].is_null(), "told: {}", v["plan"][1]);
}

/// What a machine tried and was refused leaves a line in the log, for lack of trust or access too. Not without end.
#[tokio::test(flavor = "multi_thread")]
async fn refused_requests_are_in_the_log() {
    let p = pair().await;
    let r = p.raw(json!({"op": "put", "batch": crypto::uuid4(), "dest": "~/.ssh/", "single": true, "sourceKind": "file", "sourceName": "authorized_keys", "trailingSlash": true})).await;
    assert_eq!(r.unwrap_err(), "path_blocked");
    assert_eq!(p.b.lines("machine.put").len(), 1, "no line about the refused put");
    assert_eq!((p.b.lines("machine.put")[0]["folder"].as_str(), p.b.lines("machine.put")[0]["outcome"].as_str()), (Some("~/.ssh/"), Some("path_blocked")));
    p.b.trust(&p.a, false, true);
    assert_eq!(p.raw(json!({"op": "list", "path": "~/x"})).await.unwrap_err(), "access_denied");
    assert_eq!(p.raw(json!({"op": "get", "batch": crypto::uuid4(), "paths": ["docs"]})).await.unwrap_err(), "access_denied");
    p.b.peers.lock().unwrap().get_mut(p.a.id()).unwrap().machine = None;
    assert_eq!(p.raw(json!({"op": "put", "batch": crypto::uuid4(), "dest": "~"})).await.unwrap_err(), "not_trusted");
    let refused = |what: &str| p.b.lines(what).iter().map(|l| l["outcome"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!((refused("machine.list"), refused("machine.get"), refused("machine.put")), (vec!["access_denied".into()], vec!["access_denied".into()], vec!["path_blocked".into(), "not_trusted".into()]));
    for _ in 0..30 {
        assert_eq!(p.raw(json!({"op": "list", "path": "~"})).await.unwrap_err(), "not_trusted");
    }
    assert_eq!(p.b.audit.lock().unwrap().len(), MAX_REFUSALS as usize);
}

/// Replacing a file others may read keeps it readable for them, and gives nobody more: no setuid bit comes along.
#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_file_keeps_its_permissions() {
    let p = pair().await;
    let (from, to) = (p.a.home().join("index.html"), p.b.home().join("index.html"));
    put(&from, b"new page", 9_000);
    put(&to, b"old", 1_000);
    for (old, new) in [(0o644, "644"), (0o4755, "755"), (0o600, "600")] {
        fs::set_permissions(&to, fs::Permissions::from_mode(old)).unwrap();
        p.send(&[&from], "~/", json!({"ifExists": "replace"})).await;
        assert_eq!((format!("{:o}", fs::metadata(&to).unwrap().permissions().mode() & 0o7777).as_str(), fs::read(&to).unwrap().len()), (new, 8));
        put(&to, b"old", 1_000);
    }
}

/// A list whose pages never end stops.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // Holding it is what keeps the real `b` silent.
async fn a_list_without_an_end_stops() {
    let p = pair().await;
    let (a, peer) = (p.a.clone(), p.a.peer_of(&p.b));
    a.connect(&peer, WAIT).await.unwrap();
    // The real b stays silent: it waits for its settings. The answers are those of a machine that was taken over.
    let silent = p.b.config.lock().unwrap();
    let pages = Arc::new(AtomicU64::new(0));
    let (n, a2) = (pages.clone(), a.clone());
    let answering = tokio::spawn(async move {
        loop {
            let open: Vec<String> = a2.engine.lock().answers.keys().cloned().collect();
            for k in open {
                let (from, id) = k.split_once('|').unwrap();
                let i = n.fetch_add(1, Ordering::Relaxed);
                a2.engine.on_response(from, Some(json!({"version": 1, "id": id, "ok": true, "last": true, "entries": [], "next": format!("{i:012}")})));
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    let r = tokio::time::timeout(Duration::from_secs(4), a.engine.list(&peer, &json!({"path": "~"}))).await;
    answering.abort();
    drop(silent);
    assert!(r.is_ok(), "still asking after {} empty pages", pages.load(Ordering::Relaxed));
}

/// A link that was left out is not a file that was there already. It has a count of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_left_out_does_not_count_as_already_there() {
    let p = pair().await;
    let dir = p.a.home().join("docs");
    fs::create_dir_all(&dir).unwrap();
    symlink("elsewhere", dir.join("current")).unwrap();
    let v = p.send(&[&dir], "~/", json!({})).await;
    assert_eq!((v["files"].as_u64(), v["skipped"].as_u64(), v["left"].as_u64()), (Some(0), Some(0), Some(1)), "{v}");
}

/// A disk of 2 TiB with 100 GiB free takes a file of one byte: 2 GiB stay free, and not a share of the disk.
#[tokio::test(flavor = "multi_thread")]
async fn a_small_file_fits_on_a_large_disk_with_100_gib_free() {
    let p = pair().await;
    let f = p.a.home().join("note.txt");
    put(&f, b"x", 1_000);
    p.b.free.store(100 << 30, Ordering::Relaxed);
    assert_eq!(codes(&p.send(&[&f], "~/", json!({})).await), vec![]);
}

/// Credentials of tools that no list of names would have: every hidden place at the top of the home folder is closed.
#[test]
fn credentials_no_list_would_name_are_closed() {
    let t = Temp::new();
    let p = t.policy(&[]);
    let open: Vec<&str> = [".oci/config", ".config/rclone/rclone.conf", ".claude/.credentials.json", ".codex/auth.json", ".gemini/oauth_creds.json", ".config/.wrangler/config/default.toml", ".android/adbkey", ".pgpass", ".cargo/credentials.toml", ".vault-token", ".terraform.d/credentials.tfrc.json"]
        .into_iter().filter(|f| p.resolve(f, crate::policy::Access::Read).is_ok()).collect();
    assert!(open.is_empty(), "readable by a trusted machine: {open:?}");
}
