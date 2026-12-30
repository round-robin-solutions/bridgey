//! The few IMAP commands this needs (RFC 3501, 2177, 4315), read-only: LOGIN or AUTHENTICATE PLAIN, EXAMINE, UID
//! FETCH with BODY.PEEK, IDLE and NOOP. There is no command here that changes a mailbox.

use crate::Failure;
use base64::Engine;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;
use zeroize::Zeroizing;

/// The longest line and the longest literal taken from a server, and the most one command may answer with, in lines and in
/// bytes: a mail's beginning is the most ever asked for. What a mailbox can make Bridgey hold is these together.
const MAXIMUM_LINE: usize = 16 * 1024;
const MAXIMUM_LITERAL: usize = 128 * 1024;
const MAXIMUM_LINES: usize = 1_000;
const MAXIMUM_ANSWER: usize = 256 * 1024;
/// How much of a mail is read: headers, the plain text and the start of the HTML.
pub const BODY_BYTES: usize = 64 * 1024;
const REPLY: Duration = Duration::from_secs(30);

/// One response: its line, with each literal left as `{n}` and kept apart, so a mail's text is never read as syntax.
#[derive(Debug, Default)]
pub struct Response {
    pub line: String,
    pub literals: Vec<Vec<u8>>,
}

/// What one command has answered so far.
#[derive(Default)]
struct Kept {
    lines: Vec<Response>,
    bytes: usize,
}

/// How a command ended.
struct Ended {
    ok: bool,
    /// The response code ("AUTHENTICATIONFAILED") and the text after the status word, for the failure word only.
    code: String,
    text: String,
    lines: Vec<Response>,
}

/// The mailbox as EXAMINE described it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inbox {
    pub validity: u64,
    pub next: u32,
}

/// A mail's number and when the server got it (Unix ms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrived {
    pub uid: u32,
    pub at: i64,
}

pub struct Imap<S> {
    stream: S,
    buffer: Vec<u8>,
    tag: u32,
    capabilities: Vec<String>,
    /// The server announced mail (EXISTS) since the last look.
    pub fresh: bool,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Imap<S> {
    /// Reads the server's greeting.
    pub async fn open(stream: S) -> Result<Imap<S>, Failure> {
        let mut imap = Imap { stream, buffer: Vec::new(), tag: 0, capabilities: Vec::new(), fresh: false };
        let hello = timeout(REPLY, imap.response()).await.map_err(|_| Failure::Offline)??;
        let line = hello.line.to_ascii_uppercase();
        if line.starts_with("* BYE") {
            return Err(Failure::Busy);
        }
        if !line.starts_with("* OK") {
            return Err(Failure::NotAMailServer);
        }
        imap.note(&hello);
        Ok(imap)
    }

    pub fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }

    pub async fn login(&mut self, user: &str, password: &str) -> Result<(), Failure> {
        if self.capabilities.is_empty() {
            self.command("CAPABILITY").await?;
        }
        if self.has("LOGINDISABLED") && !self.has("AUTH=PLAIN") {
            return Err(Failure::Blocked);
        }
        let ended = if self.has("AUTH=PLAIN") {
            let plain = Zeroizing::new(format!("\0{user}\0{password}"));
            let answer = Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(plain.as_bytes()));
            self.with_continuations("AUTHENTICATE PLAIN", &[&answer]).await?
        } else if quotable(user) && quotable(password) {
            let line = Zeroizing::new(format!("LOGIN {} {}", quoted(user), quoted(password)));
            self.command(&line).await?
        } else {
            // Not plain ASCII: as literals, each sent once the server asks for it.
            let rest = Zeroizing::new(format!("{user} {{{}}}", password.len()));
            self.with_continuations(&format!("LOGIN {{{}}}", user.len()), &[&rest, password]).await?
        };
        if !ended.ok {
            return Err(login_failure(&ended.code, &ended.text));
        }
        // What a server offers can change after the login.
        self.capabilities.clear();
        for line in &ended.lines {
            self.note(line);
        }
        self.capabilities_from(&ended.code.clone());
        if self.capabilities.is_empty() {
            self.command("CAPABILITY").await?;
        }
        Ok(())
    }

    /// Opens the inbox read-only.
    pub async fn examine(&mut self) -> Result<Inbox, Failure> {
        let ended = self.command("EXAMINE INBOX").await?;
        if !ended.ok {
            return Err(login_failure(&ended.code, &ended.text).max_blocked());
        }
        let number = |key: &str| {
            ended.lines.iter().find_map(|r| {
                let upper = r.line.to_ascii_uppercase();
                let at = upper.find(&format!("[{key} "))? + key.len() + 2;
                upper[at..].split(']').next()?.trim().parse::<u64>().ok()
            })
        };
        let validity = number("UIDVALIDITY").unwrap_or(0);
        let next = match number("UIDNEXT").and_then(|n| u32::try_from(n).ok()) {
            Some(next) => next,
            // Optional in the standard: the last mail's number, and one more.
            None => {
                let ended = self.command("UID FETCH * (UID)").await?;
                ended.lines.iter().filter_map(|r| field(&r.line, "UID ")?.parse::<u32>().ok()).max().unwrap_or(0).saturating_add(1)
            }
        };
        self.fresh = false;
        Ok(Inbox { validity, next })
    }

    /// The mails from number `from` on: numbers and times only.
    pub async fn arrived(&mut self, from: u32) -> Result<Vec<Arrived>, Failure> {
        let ended = self.command(&format!("UID FETCH {from}:* (UID INTERNALDATE)")).await?;
        // "n:*" always gives the last mail, also when its number is below n.
        let mut mails: Vec<Arrived> = ended.lines.iter().filter_map(|r| {
            let uid = field(&r.line, "UID ")?.parse().ok()?;
            let at = r.line.split_once("INTERNALDATE \"").and_then(|(_, rest)| rest.split('"').next()).and_then(internal_date)?;
            Some(Arrived { uid, at })
        }).filter(|m| m.uid >= from).collect();
        mails.sort_by_key(|m| m.uid);
        mails.dedup_by_key(|m| m.uid);
        Ok(mails)
    }

    /// The beginning of one mail, without marking it as read. `None` when it is gone.
    pub async fn beginning(&mut self, uid: u32) -> Result<Option<Vec<u8>>, Failure> {
        let mut ended = self.command(&format!("UID FETCH {uid} (UID BODY.PEEK[]<0.{BODY_BYTES}>)")).await?;
        Ok(ended.lines.iter_mut().find(|r| r.line.to_ascii_uppercase().contains("BODY[]") && !r.literals.is_empty()).map(|r| r.literals.swap_remove(0)))
    }

    /// Asks for news where IDLE is missing.
    pub async fn noop(&mut self) -> Result<(), Failure> {
        self.command("NOOP").await.map(|_| ())
    }

    /// Waits in IDLE until the server announces mail or `until` ends, then leaves it. A server that does not confirm
    /// within `patience` is gone (a connection that died during sleep). `false`: the server refused IDLE.
    pub async fn idle(&mut self, until: impl std::future::Future<Output = ()>, patience: Duration) -> Result<bool, Failure> {
        let tag = self.send("IDLE").await?;
        let started = async {
            loop {
                let response = self.response().await?;
                if response.line.starts_with('+') {
                    return Ok(true);
                }
                if response.line.starts_with(&format!("{tag} ")) {
                    return Ok(false);
                }
                self.note(&response);
            }
        };
        if !timeout(REPLY, started).await.map_err(|_| Failure::Offline)?? {
            return Ok(false);
        }
        tokio::pin!(until);
        while !self.fresh {
            tokio::select! {
                response = self.response() => {
                    let response = response?;
                    self.note(&response);
                    if response.line.to_ascii_uppercase().starts_with("* BYE") {
                        return Err(Failure::Offline);
                    }
                }
                _ = &mut until => break,
            }
        }
        self.write(b"DONE\r\n").await?;
        timeout(patience, self.finish(&tag, Kept::default())).await.map_err(|_| Failure::Offline)??;
        Ok(true)
    }

    // Lines and commands.

    async fn command(&mut self, text: &str) -> Result<Ended, Failure> {
        self.with_continuations(text, &[]).await
    }

    /// Sends a command, and each of `answers` when the server asks to continue.
    async fn with_continuations(&mut self, text: &str, answers: &[&str]) -> Result<Ended, Failure> {
        let tag = self.send(text).await?;
        let mut kept = Kept::default();
        for answer in answers {
            loop {
                let response = timeout(REPLY, self.response()).await.map_err(|_| Failure::Offline)??;
                if response.line.starts_with('+') {
                    let line = Zeroizing::new(format!("{answer}\r\n"));
                    self.write(line.as_bytes()).await?;
                    break;
                }
                if let Some(ended) = self.ended(&tag, &response) {
                    return Ok(Ended { lines: kept.lines, ..ended });
                }
                self.keep(&mut kept, response)?;
            }
        }
        timeout(REPLY, self.finish(&tag, kept)).await.map_err(|_| Failure::Offline)?
    }

    /// Reads up to the tagged answer, after what the command has answered already.
    async fn finish(&mut self, tag: &str, mut kept: Kept) -> Result<Ended, Failure> {
        loop {
            let response = self.response().await?;
            if let Some(ended) = self.ended(tag, &response) {
                return Ok(Ended { lines: kept.lines, ..ended });
            }
            self.keep(&mut kept, response)?;
        }
    }

    fn keep(&mut self, kept: &mut Kept, response: Response) -> Result<(), Failure> {
        self.note(&response);
        kept.bytes += response.line.len() + response.literals.iter().map(Vec::len).sum::<usize>();
        if kept.lines.len() >= MAXIMUM_LINES || kept.bytes > MAXIMUM_ANSWER {
            return Err(Failure::NotAMailServer);
        }
        kept.lines.push(response);
        Ok(())
    }

    fn ended(&self, tag: &str, response: &Response) -> Option<Ended> {
        let rest = response.line.strip_prefix(tag)?.strip_prefix(' ')?;
        let (status, text) = rest.split_once(' ').unwrap_or((rest, ""));
        let code = text.strip_prefix('[').and_then(|t| t.split(']').next()).unwrap_or("").to_ascii_uppercase();
        Some(Ended { ok: status.eq_ignore_ascii_case("OK"), code, text: text.to_ascii_lowercase(), lines: Vec::new() })
    }

    /// What any untagged line may say: new mail, or what the server can do.
    fn note(&mut self, response: &Response) {
        let line = response.line.to_ascii_uppercase();
        if line.starts_with("* ") && line.ends_with(" EXISTS") {
            self.fresh = true;
        } else if let Some(list) = line.strip_prefix("* ") {
            let list = list.split_once('[').map(|(_, code)| code.split(']').next().unwrap_or("")).unwrap_or(list).to_string();
            self.capabilities_from(&list);
        }
    }

    fn capabilities_from(&mut self, list: &str) {
        if let Some(names) = list.strip_prefix("CAPABILITY ") {
            self.capabilities = names.split_whitespace().map(str::to_string).collect();
        }
    }

    async fn send(&mut self, text: &str) -> Result<String, Failure> {
        self.tag += 1;
        let tag = format!("B{}", self.tag);
        let line = Zeroizing::new(format!("{tag} {text}\r\n"));
        self.write(line.as_bytes()).await?;
        Ok(tag)
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        let write = async {
            self.stream.write_all(bytes).await?;
            self.stream.flush().await
        };
        timeout(REPLY, write).await.map_err(|_| Failure::Offline)?.map_err(|_| Failure::Offline)
    }

    /// The next whole response. Safe to drop halfway: what was read stays in the buffer.
    async fn response(&mut self) -> Result<Response, Failure> {
        loop {
            if let Some((response, used)) = parse(&self.buffer)? {
                self.buffer.drain(..used);
                return Ok(response);
            }
            match self.stream.read_buf(&mut self.buffer).await {
                Ok(0) | Err(_) => return Err(Failure::Offline),
                Ok(_) => {}
            }
        }
    }
}

impl Failure {
    /// Opening the inbox was refused: never the password's fault.
    fn max_blocked(self) -> Failure {
        if self == Failure::Busy { self } else { Failure::Blocked }
    }
}

/// The first whole response in `buffer` and its length; `None` while more has to come.
pub fn parse(buffer: &[u8]) -> Result<Option<(Response, usize)>, Failure> {
    let mut response = Response::default();
    let mut at = 0;
    loop {
        let rest = &buffer[at..];
        let Some(end) = rest.windows(2).take(MAXIMUM_LINE).position(|w| w == b"\r\n") else {
            return if rest.len() > MAXIMUM_LINE { Err(Failure::NotAMailServer) } else { Ok(None) };
        };
        let line = String::from_utf8_lossy(&rest[..end]);
        response.line.push_str(&line);
        at += end + 2;
        // Only FETCH answers carry literals here; "{5}" at the end of a status text is just text.
        let fetch = response.line.starts_with("* ") && response.line.to_ascii_uppercase().contains(" FETCH ");
        let literal = fetch.then(|| line.strip_suffix('}').and_then(|l| l.rsplit_once('{')).and_then(|(_, n)| n.parse::<usize>().ok())).flatten();
        let Some(length) = literal else { return Ok(Some((response, at))) };
        // The only one ever asked for is a mail's text, one in each answer.
        if length > MAXIMUM_LITERAL || !response.literals.is_empty() || !response.line.to_ascii_uppercase().contains("BODY[]") {
            return Err(Failure::NotAMailServer);
        }
        if buffer.len() < at + length {
            return Ok(None);
        }
        response.literals.push(buffer[at..at + length].to_vec());
        at += length;
    }
}

/// The word after `key` in a FETCH line, up to a space or a bracket.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let at = [format!("({key}"), format!(" {key}")].iter().find_map(|k| line.find(k.as_str()).map(|i| i + k.len()))?;
    line[at..].split([' ', ')']).next()
}

/// INTERNALDATE ("17-Jul-2026 02:44:25 -0700") as Unix ms.
fn internal_date(text: &str) -> Option<i64> {
    let (day, rest) = text.trim().split_once(' ')?;
    let date = mail_parser::DateTime::parse_rfc822(&format!("{} {rest}\n", day.replace('-', " ")))?;
    date.is_valid().then(|| date.to_timestamp() * 1000)
}

fn quotable(text: &str) -> bool {
    text.bytes().all(|b| (0x20..0x7F).contains(&b))
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The failure word for a refused login, from the response code (RFC 5530) and the text providers send with it.
pub fn login_failure(code: &str, text: &str) -> Failure {
    let says = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if says(&["application-specific password", "app-specific password", "app password", "application password"]) {
        return Failure::AppPasswordNeeded;
    }
    if matches!(code, "UNAVAILABLE" | "INUSE" | "LIMIT" | "SERVERBUG") || says(&["too many", "try again later", "temporar"]) {
        return Failure::Busy;
    }
    if matches!(code, "AUTHORIZATIONFAILED" | "CONTACTADMIN" | "PRIVACYREQUIRED" | "NOPERM")
        || says(&["web browser", "not enabled for imap", "imap access is disabled", "imap is disabled", "basicauthblocked", "basic authentication", "logondenied"])
    {
        return Failure::Blocked;
    }
    Failure::WrongPassword
}
