//! The providers the app offers, with their servers filled in. The app has the words (names, steps) for each `id`.

use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    /// Empty: the person types the server.
    pub host: &'static str,
    pub port: u16,
    /// `password` (an app password over IMAP) or `microsoft` (sign-in, then Graph).
    pub auth: &'static str,
    /// Where an app password is made, or how.
    pub help_url: &'static str,
    /// App passwords are shown in groups with spaces that are not part of them.
    pub strip_spaces: bool,
}

pub const MICROSOFT: &str = "microsoft";

pub const PROVIDERS: &[Provider] = &[
    Provider { id: "gmail", name: "Gmail", host: "imap.gmail.com", port: 993, auth: "password", help_url: "https://myaccount.google.com/apppasswords", strip_spaces: true },
    Provider { id: "icloud", name: "iCloud Mail", host: "imap.mail.me.com", port: 993, auth: "password", help_url: "https://support.apple.com/102654", strip_spaces: true },
    Provider { id: "yahoo", name: "Yahoo Mail", host: "imap.mail.yahoo.com", port: 993, auth: "password", help_url: "https://help.yahoo.com/kb/SLN15241.html", strip_spaces: true },
    Provider { id: "fastmail", name: "Fastmail", host: "imap.fastmail.com", port: 993, auth: "password", help_url: "https://www.fastmail.help/hc/en-us/articles/360058752854-App-passwords", strip_spaces: true },
    Provider { id: MICROSOFT, name: "Outlook.com or Microsoft 365", host: "graph.microsoft.com", port: 443, auth: "microsoft", help_url: "", strip_spaces: false },
    Provider { id: "other", name: "", host: "", port: 993, auth: "password", help_url: "", strip_spaces: false },
];

pub fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}
