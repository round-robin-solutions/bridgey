//! Watching: one task per account, from connecting to the next mail, with waits that suit the reason a connection ended.

use crate::imap::{Imap, BODY_BYTES};
use crate::microsoft::{Graph, Seen};
use crate::{message, tls, Failure};
use rustls::ClientConfig;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use zeroize::Zeroizing;

pub const MAXIMUM_ACCOUNTS: usize = 10;
/// The newest mails read when several arrive at once.
const NEWEST: usize = 5;
/// Older mail is never read, also after sleep: a code card lives ten minutes.
const OLDEST_MS: i64 = 10 * 60 * 1000;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    /// `password` or `microsoft`.
    pub auth: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    /// The app password, or Microsoft's refresh token.
    pub secret: String,
}

impl Account {
    fn same_mailbox(&self, other: &Account) -> bool {
        (&self.id, &self.auth, &self.host, self.port, &self.user) == (&other.id, &other.auth, &other.host, other.port, &other.user)
    }
}

/// The waits, shorter in tests.
#[derive(Clone, Copy)]
pub struct Timing {
    /// Between looks where the server cannot announce mail.
    pub poll: Duration,
    /// How long one IDLE lasts. The standard allows 29 minutes; routers and some providers drop a quiet connection
    /// sooner, and each renewal is also the check that the connection still lives.
    pub renew: Duration,
    /// How long a server has to answer after sleep or a network change.
    pub patience: Duration,
    /// The first wait after a dropped connection; it doubles up to `retry_most`.
    pub retry_first: Duration,
    pub retry_most: Duration,
    /// Between tries when the provider blocks access or its certificate is wrong.
    pub refused: Duration,
    /// A connection that lasted this long worked.
    pub settled: Duration,
    /// Between two looks, for a server that announces mail all the time.
    pub pause: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            poll: Duration::from_secs(20),
            renew: Duration::from_secs(9 * 60),
            patience: Duration::from_secs(6),
            retry_first: Duration::from_secs(2),
            retry_most: Duration::from_secs(5 * 60),
            refused: Duration::from_secs(30 * 60),
            settled: Duration::from_secs(60),
            pause: Duration::from_secs(1),
        }
    }
}

/// Counters the tasks wait on: a wake or network change, and a person's Try again.
#[derive(Clone, Copy, Default)]
struct Nudge {
    network: u64,
    person: u64,
}

struct Watched {
    account: Account,
    secret: Arc<Mutex<Zeroizing<String>>>,
    nudge: watch::Sender<Nudge>,
    task: JoinHandle<()>,
}

impl Drop for Watched {
    fn drop(&mut self) {
        self.task.abort();
    }
}

type Emit = Arc<dyn Fn(Value) + Send + Sync>;

pub struct Watcher {
    pub(crate) tls: Arc<ClientConfig>,
    pub(crate) client_id: String,
    pub(crate) timing: Timing,
    pub(crate) emit: Emit,
    watched: Mutex<HashMap<String, Watched>>,
}

impl Watcher {
    pub fn new(client_id: &str, emit: Emit) -> Arc<Watcher> {
        Watcher::with(tls::config(), client_id, Timing::default(), emit)
    }

    pub(crate) fn with(tls: Arc<ClientConfig>, client_id: &str, timing: Timing, emit: Emit) -> Arc<Watcher> {
        Arc::new(Watcher { tls, client_id: client_id.into(), timing, emit, watched: Mutex::new(HashMap::new()) })
    }

    /// Watches exactly these accounts. One that did not change keeps its connection. Call inside the runtime.
    pub fn set_accounts(self: &Arc<Self>, accounts: Vec<Account>) {
        let mut watched = self.watched.lock().unwrap();
        watched.retain(|id, w| accounts.iter().any(|a| a.id == *id && a.same_mailbox(&w.account) && a.secret == **w.secret.lock().unwrap()));
        for account in accounts.into_iter().take(MAXIMUM_ACCOUNTS) {
            if watched.contains_key(&account.id) {
                continue;
            }
            let secret = Arc::new(Mutex::new(Zeroizing::new(account.secret.clone())));
            let (nudge, nudged) = watch::channel(Nudge::default());
            let task = tokio::spawn(self.clone().run(account.clone(), secret.clone(), nudged));
            watched.insert(account.id.clone(), Watched { account, secret, nudge, task });
        }
    }

    /// The Mac woke, or the network changed: check every connection now.
    pub fn network_changed(&self) {
        for w in self.watched.lock().unwrap().values() {
            w.nudge.send_modify(|n| n.network += 1);
        }
    }

    /// Try again, on one account.
    pub fn retry(&self, id: &str) {
        if let Some(w) = self.watched.lock().unwrap().get(id) {
            w.nudge.send_modify(|n| n.person += 1);
        }
    }

    pub fn stop(&self) {
        self.watched.lock().unwrap().clear();
    }

    /// Connects, signs in and opens the inbox once, and reads no mail.
    pub async fn test(&self, account: &Account) -> Result<(), Failure> {
        let mut imap = Imap::open(tls::connect(&self.tls, &account.host, account.port).await?).await?;
        imap.login(&account.user, &account.secret).await?;
        imap.examine().await.map(|_| ())
    }

    fn status(&self, id: &str, state: &str) {
        (self.emit)(json!({"e": "status", "id": id, "state": state}));
    }

    fn found(&self, id: &str, mail: message::Mail, at: i64) {
        (self.emit)(json!({"e": "mail", "id": id, "sender": mail.sender, "address": mail.address, "text": mail.text, "at": at}));
    }

    async fn run(self: Arc<Self>, account: Account, secret: Arc<Mutex<Zeroizing<String>>>, mut nudged: watch::Receiver<Nudge>) {
        let mut progress = Progress::default();
        let mut wait = self.timing.retry_first;
        let mut refusals = 0;
        self.status(&account.id, "connecting");
        loop {
            let ended = if account.auth == crate::providers::MICROSOFT {
                self.microsoft(&account, &secret, &mut progress, &mut nudged).await
            } else {
                self.imap(&account, &secret, &mut progress, &mut nudged).await
            };
            let Err(failure) = ended;
            // Only a connection that lasted starts the waits over: a server that drops each one at once is asked less
            // and less often.
            let lasted = progress.connected.take().is_some_and(|since| since.elapsed() >= self.timing.settled);
            if lasted {
                wait = self.timing.retry_first;
                refusals = 0;
            }
            // A connection that worked and dropped is ordinary: say "connecting", not "offline", for the first try.
            let quiet = lasted && matches!(failure, Failure::Offline | Failure::Busy);
            self.status(&account.id, if quiet { "connecting" } else { failure.word() });
            // Providers now and then refuse a password that is right. One that has worked gets two more tries.
            let again = failure == Failure::WrongPassword && progress.place.is_some() && refusals < 2;
            refusals += u32::from(again);
            if failure.needs_person() && !again {
                // Asking again by itself could lock the account. A new password starts a new task.
                let before = nudged.borrow_and_update().person;
                while nudged.borrow_and_update().person == before {
                    if nudged.changed().await.is_err() {
                        return;
                    }
                }
                self.status(&account.id, "connecting");
                refusals = 0;
                continue;
            }
            let pause = match failure {
                Failure::Offline | Failure::Busy => wait,
                Failure::WrongPassword => self.timing.retry_most,
                _ => self.timing.refused,
            };
            nudged.borrow_and_update();
            match timeout(pause, nudged.changed()).await {
                Err(_) => wait = (wait * 2).min(self.timing.retry_most),
                Ok(Ok(())) => {
                    // Interfaces settle a moment after the change is reported.
                    sleep(self.timing.retry_first.min(Duration::from_secs(1))).await;
                    wait = self.timing.retry_first;
                }
                Ok(Err(_)) => return,
            }
        }
    }

    async fn imap(&self, account: &Account, secret: &Mutex<Zeroizing<String>>, progress: &mut Progress, nudged: &mut watch::Receiver<Nudge>) -> Result<Infallible, Failure> {
        let mut imap = Imap::open(tls::connect(&self.tls, &account.host, account.port).await?).await?;
        let password = secret.lock().unwrap().clone();
        imap.login(&account.user, &password).await?;
        drop(password);
        let inbox = imap.examine().await?;
        // Mail from before watching started is never looked at. After a dropped connection it goes on where it was.
        let mut next = match progress.place {
            Some((validity, next)) if validity == inbox.validity => next,
            _ => inbox.next,
        };
        progress.place = Some((inbox.validity, next));
        progress.connected = Some(Instant::now());
        self.status(&account.id, "connected");
        let mut idle = imap.has("IDLE");
        let mut look = next < inbox.next;
        let mut looked: Option<Instant> = None;
        loop {
            if look || imap.fresh {
                // The first look is at once; the next ones keep their distance.
                if let Some(left) = looked.and_then(|at| self.timing.pause.checked_sub(at.elapsed())) {
                    sleep(left).await;
                }
                looked = Some(Instant::now());
                imap.fresh = false;
                let arrived = imap.arrived(next).await?;
                let oldest = now_ms() - OLDEST_MS;
                for mail in arrived.iter().rev().filter(|m| m.at >= oldest).take(NEWEST) {
                    let Some(raw) = imap.beginning(mail.uid).await? else { continue };
                    if let Some(found) = message::read(&raw, raw.len() >= BODY_BYTES) {
                        self.found(&account.id, found, mail.at);
                    }
                }
                // Only now: a connection that drops while reading starts these again.
                if let Some(last) = arrived.last() {
                    next = last.uid.saturating_add(1);
                    progress.place = Some((inbox.validity, next));
                }
                look = false;
                // Announced while reading: look again before waiting.
                if imap.fresh {
                    continue;
                }
            }
            nudged.borrow_and_update();
            if idle {
                let until = async {
                    let _ = timeout(self.timing.renew, nudged.changed()).await;
                };
                idle = imap.idle(until, self.timing.patience).await?;
                // Each renewal looks once itself, for servers that forget to announce.
                look = true;
            } else {
                let woken = timeout(self.timing.poll, nudged.changed()).await.is_ok();
                let check = imap.noop();
                if woken {
                    timeout(self.timing.patience, check).await.map_err(|_| Failure::Offline)??;
                } else {
                    check.await?;
                }
            }
        }
    }

    async fn microsoft(&self, account: &Account, secret: &Mutex<Zeroizing<String>>, progress: &mut Progress, nudged: &mut watch::Receiver<Nudge>) -> Result<Infallible, Failure> {
        let mut graph = Graph::new(&self.tls, &self.client_id);
        loop {
            let mut token = secret.lock().unwrap().clone();
            let (changed, list) = graph.newest(&mut token, now_ms() - OLDEST_MS, NEWEST).await;
            if changed {
                *secret.lock().unwrap() = token.clone();
                (self.emit)(json!({"e": "secret", "id": account.id, "secret": token.as_str()}));
            }
            let list = list?;
            if progress.connected.is_none() {
                progress.connected = Some(Instant::now());
                self.status(&account.id, "connected");
            }
            for listed in list {
                if progress.seen.contains(&listed.id) {
                    continue;
                }
                // What was there when watching started is known, not read.
                if progress.started {
                    if let Some(found) = graph.mail(&listed.id).await? {
                        self.found(&account.id, found, listed.at);
                    }
                }
                progress.seen.insert(listed.id);
            }
            progress.started = true;
            nudged.borrow_and_update();
            let _ = timeout(self.timing.poll, nudged.changed()).await;
        }
    }
}

/// What a task remembers between connections.
#[derive(Default)]
struct Progress {
    /// Since when, while connected.
    connected: Option<Instant>,
    /// IMAP: UIDVALIDITY and the next mail's number.
    place: Option<(u64, u32)>,
    /// Microsoft: the mails already seen, and whether the first look is done.
    seen: Seen,
    started: bool,
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
