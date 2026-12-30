//! One mail, from raw bytes to the few hundred characters the app's code reader takes.

use bridgey_codes::email::email_excerpt;
use mail_parser::{MessageParser, PartType};

/// What the app gets of one mail. `text` is at most 600 UTF-16 units.
#[derive(Clone, PartialEq, Eq)]
pub struct Mail {
    /// The sender's name, else the domain of the address.
    pub sender: String,
    pub address: String,
    pub text: String,
}

const SENDER_LENGTH: usize = 128;

/// The mail in `raw`, or `None` when it holds nothing that looks like a code. `truncated`: `raw` is only the
/// beginning of the mail.
pub fn read(raw: &[u8], truncated: bool) -> Option<Mail> {
    let closed;
    let raw = if truncated {
        closed = close_truncated(raw);
        closed.as_slice()
    } else {
        raw
    };
    let message = MessageParser::default().parse(raw)?;
    let subject = message.subject().unwrap_or("");
    let from = message.from().and_then(|a| a.first());
    let name = from.and_then(|a| a.name.as_deref()).unwrap_or("");
    let address = from.and_then(|a| a.address.as_deref()).unwrap_or("");
    // The plain text first; a mail whose plain part only says "open this in a browser" has its code in the HTML.
    let plain = message.parts.iter().find_map(|p| if let PartType::Text(t) = &p.body { Some(t.to_string()) } else { None });
    let html = || message.parts.iter().find_map(|p| if let PartType::Html(h) = &p.body { Some(html_to_text(h)) } else { None });
    let text = plain.and_then(|t| excerpt(subject, &t)).or_else(|| excerpt(subject, &html().unwrap_or_default()))?;
    Some(mail(name, address, text))
}

/// A mail whose parts are already apart (Microsoft Graph).
pub fn read_parts(name: &str, address: &str, subject: &str, body: &str) -> Option<Mail> {
    excerpt(subject, body).map(|text| mail(name, address, text))
}

fn mail(name: &str, address: &str, text: String) -> Mail {
    let name = visible(name).trim().to_string();
    let domain = address.rsplit('@').next().unwrap_or("");
    let sender = if name.is_empty() { domain } else { name.as_str() };
    Mail { sender: sender.chars().take(SENDER_LENGTH).collect(), address: address.chars().take(SENDER_LENGTH).collect(), text }
}

fn excerpt(subject: &str, body: &str) -> Option<String> {
    email_excerpt(&visible(subject), &join_digit_lines(&visible(body)))
}

/// Without the invisible characters mails pad their preview with.
fn visible(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, '\u{AD}' | '\u{34F}' | '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FEFF}')).collect()
}

/// A code drawn as one box per digit, each on a line of its own, back on one line ("4 8 2 9 1 3").
fn join_digit_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut after_digit = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let digit = line.len() == 1 && line.as_bytes()[0].is_ascii_digit();
        if !out.is_empty() {
            out.push(if digit && after_digit { ' ' } else { '\n' });
        }
        out.push_str(line);
        after_digit = digit;
    }
    out
}

/// A mail cut in the middle has no closing boundaries, and a base64 part may end inside a group. Ends it at its last
/// whole line and closes every boundary, innermost first, so the parser reads the parts that did arrive.
fn close_truncated(raw: &[u8]) -> Vec<u8> {
    let end = raw.windows(2).rposition(|w| w == b"\r\n").unwrap_or(raw.len());
    let mut out = raw[..end].to_vec();
    let text = String::from_utf8_lossy(raw);
    let mut boundaries: Vec<&str> = Vec::new();
    let lower = text.to_ascii_lowercase();
    for (at, key) in lower.match_indices("boundary=") {
        let value = &text[at + key.len()..];
        let boundary = match value.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next(),
            None => value.split(|c: char| c == ';' || c.is_whitespace()).next(),
        };
        if let Some(boundary) = boundary.filter(|b| !b.is_empty() && b.len() <= 70 && !boundaries.contains(b)) {
            boundaries.push(boundary);
        }
    }
    for boundary in boundaries.iter().rev() {
        out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    }
    out
}

/// The text of an HTML body. Blocks end lines and table cells end words, so "482913</td><td>This code" does not
/// become one word; styles, scripts and the head are left out.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 4);
    let mut rest = html;
    let mut skipping: Option<&'static str> = None;
    while let Some(open) = rest.find('<') {
        let (text, tail) = rest.split_at(open);
        if skipping.is_none() {
            push_text(&mut out, text);
        }
        if let Some(comment) = tail.strip_prefix("<!--") {
            rest = comment.find("-->").map(|end| &comment[end + 3..]).unwrap_or("");
            continue;
        }
        if !tail[1..].starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')) {
            if skipping.is_none() {
                out.push('<');
            }
            rest = &tail[1..];
            continue;
        }
        let Some(close) = tag_end(tail) else {
            rest = "";
            break;
        };
        let tag = &tail[1..close];
        rest = &tail[close + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag.trim_start_matches('/').chars().take_while(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
        if let Some(skipped) = skipping {
            if (closing && name == skipped) || (skipped == "head" && name == "body") {
                skipping = None;
            }
            continue;
        }
        if !closing && !tag.ends_with('/') {
            skipping = ["head", "style", "script", "title", "template"].into_iter().find(|s| *s == name);
        }
        match name.as_str() {
            "br" | "p" | "div" | "tr" | "li" | "ul" | "ol" | "table" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "hr" | "section" | "article" | "header"
            | "footer" | "blockquote" | "center" | "pre" => out.push('\n'),
            "td" | "th" => out.push(' '),
            _ => {}
        }
    }
    if skipping.is_none() {
        push_text(&mut out, rest);
    }
    out
}

/// The `>` that ends the tag at the start of `tail`, not one inside a quoted attribute.
fn tag_end(tail: &str) -> Option<usize> {
    let mut quote = None;
    for (index, c) in tail.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(index),
            None => {}
        }
    }
    // A quote that never closes: the first ">" will have to do.
    tail.find('>')
}

fn push_text(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '&' {
            if let Some((decoded, length)) = entity(rest) {
                out.extend(decoded);
                rest = &rest[length..];
                continue;
            }
        }
        // Line breaks in the source are only spaces.
        out.push(if c.is_whitespace() { ' ' } else { c });
        rest = &rest[c.len_utf8()..];
    }
}

/// The entity at the start of `text`: its character (none for an invisible one) and its length.
fn entity(text: &str) -> Option<(Option<char>, usize)> {
    let end = text.char_indices().take(12).find(|(_, c)| *c == ';')?.0;
    let name = &text[1..end];
    let decoded = match name {
        "nbsp" | "ensp" | "emsp" | "thinsp" => Some(' '),
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" | "rsquo" | "lsquo" => Some('\''),
        "ndash" | "mdash" => Some('-'),
        "copy" => Some('\u{A9}'),
        "zwnj" | "zwj" | "shy" => None,
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            let c = char::from_u32(code)?;
            Some(if c.is_whitespace() { ' ' } else { c })
        }
    };
    Some((decoded, end + 1))
}
