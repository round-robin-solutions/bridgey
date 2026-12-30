//! Against a scripted IMAP server in this process, over real TLS with a certificate made for the test. Every address,
//! password and mail here is made up; nothing connects anywhere else.

use crate::imap::{login_failure, parse, Imap, Inbox};
use crate::watch::{now_ms, Account, Timing, Watcher};
use crate::{message, microsoft, tls, Failure};
use base64::Engine;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::RootCertStore;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Notify};
use tokio::time::timeout;

const PASSWORD: &str = "abcdefghijklmnop";

fn mail(from: &str, subject: &str, body: &str) -> Vec<u8> {
    format!("From: {from}\r\nSubject: {subject}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n").into_bytes()
}

fn internal_date(ms: i64) -> String {
    let d = mail_parser::DateTime::from_timestamp(ms / 1000);
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][d.month as usize - 1];
    format!("{:02}-{month}-{} {:02}:{:02}:{:02} +0000", d.day, d.year, d.hour, d.minute, d.second)
}

/// One inbox over TLS. `idle` false: IDLE is not offered.
struct Server {
    port: u16,
    roots: RootCertStore,
    /// Number, time (Unix ms) and bytes of each mail.
    mails: Arc<Mutex<Vec<(u32, i64, Vec<u8>)>>>,
    arrived: Arc<Notify>,
    /// Every command, without its tag.
    log: Arc<Mutex<Vec<String>>>,
    /// Ends the open connection.
    drop_now: Arc<Notify>,
}

impl Server {
    async fn start(idle: bool) -> Server {
        let rcgen::CertifiedKey { cert, signing_key } = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.der().clone()).unwrap();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(signing_key.serialize_der()));
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key)
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("localhost:0").await.unwrap();
        let server = Server {
            port: listener.local_addr().unwrap().port(),
            roots,
            mails: Arc::default(),
            arrived: Arc::default(),
            log: Arc::default(),
            drop_now: Arc::default(),
        };
        let (mails, arrived, log, drop_now) = (server.mails.clone(), server.arrived.clone(), server.log.clone(), server.drop_now.clone());
        tokio::spawn(async move {
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let Ok(stream) = acceptor.accept(tcp).await else { continue };
                tokio::select! {
                    _ = serve(stream, idle, &mails, &arrived, &log) => {}
                    _ = drop_now.notified() => {}
                }
            }
        });
        server
    }

    fn deliver(&self, uid: u32, at: i64, raw: Vec<u8>) {
        self.mails.lock().unwrap().push((uid, at, raw));
        self.arrived.notify_one();
    }

    fn account(&self, password: &str) -> Account {
        serde_json::from_value(json!({"id": "a", "auth": "password", "host": "localhost", "port": self.port, "user": "sam@example.com", "secret": password})).unwrap()
    }

    fn watcher(&self, roots: RootCertStore) -> (Arc<Watcher>, mpsc::UnboundedReceiver<Value>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let ms = Duration::from_millis;
        let timing = Timing { poll: ms(50), renew: ms(60_000), patience: ms(2_000), retry_first: ms(20), retry_most: ms(200), refused: ms(60_000), settled: ms(0), pause: ms(5) };
        (Watcher::with(tls::config_with(roots), "", timing, Arc::new(move |e| drop(tx.send(e)))), rx)
    }
}

async fn serve<S: tokio::io::AsyncRead + tokio::io::AsyncWrite>(stream: S, idle: bool, mails: &Mutex<Vec<(u32, i64, Vec<u8>)>>, arrived: &Notify, log: &Mutex<Vec<String>>) -> std::io::Result<()> {
    let (reader, mut out) = tokio::io::split(stream);
    let mut lines = BufReader::new(reader).lines();
    out.write_all(b"* OK ready\r\n").await?;
    let mut known = 0;
    while let Some(line) = lines.next_line().await? {
        let (tag, command) = line.split_once(' ').unwrap_or((&line, ""));
        log.lock().unwrap().push(command.to_string());
        let mut reply = String::new();
        if command == "CAPABILITY" {
            reply = format!("* CAPABILITY IMAP4rev1 AUTH=PLAIN{}\r\n", if idle { " IDLE" } else { "" });
        } else if command == "AUTHENTICATE PLAIN" {
            out.write_all(b"+ \r\n").await?;
            let answer = lines.next_line().await?.unwrap_or_default();
            if base64::engine::general_purpose::STANDARD.decode(answer).unwrap() != format!("\0sam@example.com\0{PASSWORD}").as_bytes() {
                out.write_all(format!("{tag} NO [AUTHENTICATIONFAILED] Invalid credentials\r\n").as_bytes()).await?;
                continue;
            }
        } else if command == "EXAMINE INBOX" {
            let mails = mails.lock().unwrap();
            known = mails.len();
            reply = format!("* {known} EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n* OK [UIDNEXT {}] ok\r\n", mails.last().map_or(1, |m| m.0 + 1));
        } else if command == "NOOP" {
            let count = mails.lock().unwrap().len();
            if count > known {
                known = count;
                reply = format!("* {count} EXISTS\r\n");
            }
        } else if command == "IDLE" {
            out.write_all(b"+ idling\r\n").await?;
            loop {
                let count = mails.lock().unwrap().len();
                if count > known {
                    known = count;
                    out.write_all(format!("* {count} EXISTS\r\n").as_bytes()).await?;
                }
                tokio::select! {
                    done = lines.next_line() => { assert_eq!(done?.as_deref(), Some("DONE")); break }
                    _ = arrived.notified() => {}
                }
            }
        } else if let Some(from) = command.strip_prefix("UID FETCH ").and_then(|c| c.strip_suffix(":* (UID INTERNALDATE)")) {
            let from: u32 = from.parse().unwrap();
            let mails = mails.lock().unwrap();
            for (index, (uid, at, _)) in mails.iter().enumerate().filter(|(i, m)| m.0 >= from || i + 1 == mails.len()) {
                reply += &format!("* {} FETCH (UID {uid} INTERNALDATE \"{}\")\r\n", index + 1, internal_date(*at));
            }
        } else if let Some(uid) = command.strip_prefix("UID FETCH ").and_then(|c| c.strip_suffix(" (UID BODY.PEEK[]<0.65536>)")) {
            let raw = mails.lock().unwrap().iter().find(|m| m.0 == uid.parse::<u32>().unwrap()).unwrap().2.clone();
            let raw = &raw[..raw.len().min(65_536)];
            out.write_all(format!("* 1 FETCH (UID {uid} BODY[]<0> {{{}}}\r\n", raw.len()).as_bytes()).await?;
            out.write_all(raw).await?;
            reply = ")\r\n".into();
        } else {
            reply = format!("{tag} BAD not in the script\r\n");
        }
        out.write_all(format!("{reply}{tag} OK done\r\n").as_bytes()).await?;
    }
    Ok(())
}

async fn next(events: &mut mpsc::UnboundedReceiver<Value>, kind: &str) -> Value {
    loop {
        let event = timeout(Duration::from_secs(10), events.recv()).await.expect("an event in time").unwrap();
        if event["e"] == kind {
            return event;
        }
    }
}

async fn state(events: &mut mpsc::UnboundedReceiver<Value>, wanted: &str) {
    while next(events, "status").await["state"] != wanted {}
}

/// Only mail that arrives while watching, the text cut to what the reader takes, nothing marked as read, and on from
/// the same place after a dropped connection.
#[tokio::test]
async fn watches_with_idle_and_reads_only_new_mail() {
    let server = Server::start(true).await;
    server.deliver(4, now_ms(), mail("Old <old@example.com>", "Your code", "Your verification code is 111111."));
    let (watcher, mut events) = server.watcher(server.roots.clone());
    watcher.set_accounts(vec![server.account(PASSWORD)]);
    state(&mut events, "connected").await;
    server.deliver(5, now_ms(), mail("Shop <news@example.com>", "20% off", "Use promo code SAVE2026 today. Unsubscribe here."));
    server.deliver(6, now_ms() - 60 * 60 * 1000, mail("Late <late@example.com>", "Your code", "Your verification code is 222222."));
    server.deliver(7, now_ms(), mail("GitHub <noreply@example.com>", "Sign in", "Your verification code is 482913."));
    let found = next(&mut events, "mail").await;
    assert_eq!((found["id"].as_str(), found["sender"].as_str(), found["address"].as_str()), (Some("a"), Some("GitHub"), Some("noreply@example.com")));
    assert_eq!(found["text"], "Sign in\nYour verification code is 482913.");

    server.drop_now.notify_one();
    state(&mut events, "connected").await;
    server.deliver(8, now_ms(), mail("GitHub <noreply@example.com>", "Sign in", "Your verification code is 739104."));
    assert!(next(&mut events, "mail").await["text"].as_str().unwrap().contains("739104"));

    let log = server.log.lock().unwrap().clone();
    assert!(!log.iter().any(|c| c.contains("FETCH 4 ") || c.contains("FETCH 6 ")), "old mail is never opened");
    for command in log {
        assert!(["CAPABILITY", "AUTHENTICATE PLAIN", "EXAMINE INBOX", "UID FETCH ", "IDLE", "NOOP"].iter().any(|c| command.starts_with(c)), "{command}");
        assert!(!command.contains("BODY["), "BODY without PEEK marks mail as read");
    }
}

#[tokio::test]
async fn polls_when_the_server_has_no_idle() {
    let server = Server::start(false).await;
    let (watcher, mut events) = server.watcher(server.roots.clone());
    watcher.set_accounts(vec![server.account(PASSWORD)]);
    state(&mut events, "connected").await;
    server.deliver(1, now_ms(), mail("Bank <a@example.com>", "OTP", "Your OTP is 604417."));
    assert!(next(&mut events, "mail").await["text"].as_str().unwrap().contains("604417"));
    assert!(!server.log.lock().unwrap().iter().any(|c| c == "IDLE"));
}

/// A certificate that does not check out ends the connection before the server hears the password.
#[tokio::test]
async fn refuses_a_certificate_it_cannot_check() {
    let server = Server::start(true).await;
    let (watcher, _events) = server.watcher(RootCertStore::empty());
    assert_eq!(watcher.test(&server.account(PASSWORD)).await, Err(Failure::Certificate));
    assert!(server.log.lock().unwrap().is_empty());
}

/// One refusal, then nothing until the person acts: repeated wrong passwords lock accounts.
#[tokio::test]
async fn a_wrong_password_is_not_tried_again() {
    let server = Server::start(true).await;
    let (watcher, mut events) = server.watcher(server.roots.clone());
    watcher.set_accounts(vec![server.account("wrong")]);
    state(&mut events, "wrong_password").await;
    watcher.network_changed();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let tries = || server.log.lock().unwrap().iter().filter(|c| *c == "AUTHENTICATE PLAIN").count();
    assert_eq!(tries(), 1);
    watcher.set_accounts(vec![server.account(PASSWORD)]);
    state(&mut events, "connected").await;
    assert_eq!(tries(), 2);
}

#[test]
fn refusals_get_the_word_that_helps() {
    for (code, text, word) in [
        ("AUTHENTICATIONFAILED", "[authenticationfailed] invalid credentials (failure)", Failure::WrongPassword),
        ("ALERT", "[alert] application-specific password required: https://support.example.com (failure)", Failure::AppPasswordNeeded),
        ("ALERT", "[alert] please log in via your web browser", Failure::Blocked),
        ("CONTACTADMIN", "[contactadmin] ask your administrator", Failure::Blocked),
        ("UNAVAILABLE", "[unavailable] temporary authentication failure", Failure::Busy),
        ("ALERT", "[alert] too many simultaneous connections. (failure)", Failure::Busy),
    ] {
        assert_eq!(login_failure(code, text), word, "{text}");
    }
}

/// A mail's own text is a literal: brackets, tags and "EXISTS" in it are never read as the server's.
#[test]
fn literals_are_not_syntax() {
    let raw = b"* 1 FETCH (UID 9 BODY[]<0> {22}\r\n)\r\nB2 OK\r\n* 5 EXISTS\r\n)\r\nB2 OK done\r\n";
    for cut in 0..58 {
        assert!(parse(&raw[..cut]).unwrap().is_none(), "{cut}");
    }
    let (response, used) = parse(raw).unwrap().unwrap();
    assert_eq!(response.literals, vec![raw[33..55].to_vec()]);
    assert_eq!(&raw[used..], b"B2 OK done\r\n");
    assert!(parse(b"* 1 FETCH (BODY[] {999999999}\r\n").is_err(), "a size over the cap is refused, not waited for");
    assert!(parse(&vec![b'x'; 20_000]).is_err(), "so is a line without an end");
}

#[test]
fn reads_html_encoded_and_cut_mails() {
    let html = "<html><head><style>p{color:#112233}</style></head><body><p>Your verification code</p><table><tr><td>4</td><td>8</td><td>2</td><td>9</td><td>1</td><td>3</td></tr></table><p>It works for 10&nbsp;minutes.</p>";
    let raw = format!("From: =?utf-8?B?0JHQsNC90Lo=?= <a@example.com>\r\nSubject: =?utf-8?Q?=D0=9A=D0=BE=D0=B4?=\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}");
    let found = message::read(raw.as_bytes(), false).expect("a code");
    assert_eq!(found.sender, "\u{411}\u{430}\u{43d}\u{43a}");
    assert!(found.text.starts_with("\u{41a}\u{43e}\u{434}\nYour verification code\n482913\n"), "{}", found.text);
    assert_eq!(message::html_to_text("482913</td><td>This &lt;b&gt; <!-- 999999 -->a < b").trim(), "482913  This <b> a < b");

    // The mail's beginning only, cut inside a nested base64 part.
    let body = base64::engine::general_purpose::STANDARD.encode(format!("<p>Your sign-in code is 7Q3-9XT</p>{}", "<p>More words follow here.</p>".repeat(400)));
    let folded = body.as_bytes().chunks(76).map(|l| std::str::from_utf8(l).unwrap()).collect::<Vec<_>>().join("\r\n");
    let raw = format!("From: a@example.com\r\nSubject: Hello\r\nContent-Type: multipart/mixed; boundary=\"out\"\r\n\r\n--out\r\nContent-Type: multipart/alternative; boundary=in\r\n\r\n--in\r\nContent-Type: text/plain\r\n\r\nOpen this mail in a browser.\r\n--in\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: base64\r\n\r\n{folded}");
    let found = message::read(&raw.as_bytes()[..6_001], true).expect("a code in the part that arrived");
    assert_eq!(found.sender, "example.com");
    assert!(found.text.contains("7Q3-9XT") && found.text.encode_utf16().count() <= 600);

    // A code far down a long mail comes with the subject and the words around it.
    let long = format!("{}\nYour one-time code is 905162. Do not share it.\n{}", "Thank you for your order of many things. ".repeat(40), "Kind regards from all of us. ".repeat(60));
    let found = message::read(&mail("Shop <a@example.com>", "Welcome", &long), false).expect("a code");
    assert!(found.text.starts_with("Welcome\n") && found.text.contains("one-time code is 905162") && found.text.encode_utf16().count() <= 600);
    assert!(message::read(&mail("Shop <a@example.com>", "Order 482913 shipped", "Track it on our site."), false).is_none());
}

/// The page a person is sent to is Microsoft's own, and the permission is the read-only one.
#[test]
fn microsoft_sign_in_is_checked() {
    let reply = |url: &str| json!({"verification_uri": url, "user_code": "ABCD-EFGH", "device_code": "d", "expires_in": 900, "interval": 5});
    assert_eq!(microsoft::device_code(200, &reply("https://www.microsoft.com/link")).ok().map(|c| c.code), Some("ABCD-EFGH".to_string()));
    for url in ["http://microsoft.com/link", "https://microsoft.com.example.com/link", "https://example.com/microsoft.com"] {
        assert_eq!(microsoft::device_code(200, &reply(url)).err(), Some(Failure::Blocked), "{url}");
    }
    assert!(microsoft::SCOPE.contains("Mail.Read ") && !microsoft::SCOPE.contains("Write") && !microsoft::SCOPE.contains("IMAP"));
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"preferred_username":"sam@example.com"}"#);
    assert_eq!(microsoft::user_name(&format!("h.{claims}.s")).as_deref(), Some("sam@example.com"));
}

/// One command may bring 256 KiB in all, and the only literal taken is a mail's text (security review 1.2, E1: a hostile
/// server reached 509 MB).
#[tokio::test]
async fn a_server_cannot_fill_the_memory() {
    async fn examine(answer: String) -> Result<Inbox, Failure> {
        let (client, mut server) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let mut asked = [0; 64];
            let _ = server.write_all(b"* OK ready\r\n").await;
            let _ = server.read(&mut asked).await;
            let _ = server.write_all(answer.as_bytes()).await;
            let _ = server.read(&mut asked).await;
        });
        Imap::open(client).await?.examine().await
    }
    let lines = |count: usize| format!("* OK {}\r\n", "x".repeat(8_000)).repeat(count) + "* OK [UIDVALIDITY 7] ok\r\n* OK [UIDNEXT 3] ok\r\nB1 OK done\r\n";
    assert_eq!(examine(lines(20)).await, Ok(Inbox { validity: 7, next: 3 }));
    assert_eq!(examine(lines(40)).await, Err(Failure::NotAMailServer));
    assert!(parse(b"* 1 FETCH (ENVELOPE {5}\r\nhello)\r\n").is_err(), "not a mail's text");
    assert!(parse(b"* 1 FETCH (BODY[] {5}\r\nhello BODY[] {5}\r\nhello)\r\n").is_err(), "one literal in an answer");
}
