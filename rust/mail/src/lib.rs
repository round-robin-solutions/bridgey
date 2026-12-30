//! Codes from email accounts (docs/codes-from-email.md, "Email accounts on this computer").
//!
//! Watches a person's own mailbox from their own computer and hands the app the few hundred characters of a new
//! mail that may hold a one-time code. The app's code reader and guard decide the rest.
//!
//! What it promises, and where it is kept:
//! - TLS always, on a port that starts with TLS, and the certificate always checked ([`tls`]). There is no switch.
//! - The mailbox is opened with `EXAMINE` and read with `BODY.PEEK`, so nothing is marked as read, moved or deleted
//!   ([`imap`]). Microsoft accounts use Graph with `Mail.Read`, which cannot change mail ([`microsoft`]).
//! - Only mail that arrives while watching is read: at most five of the newest, none older than ten minutes, and at
//!   most the first 64 KiB of each ([`watch`]).
//! - Mail without a code-shaped token near a code word goes no further than this crate ([`message`]).
//! - Nothing is written to disk and nothing is logged. Failures are fixed words, never the server's text.
//!
//! [`ffi`] is the app's way in: JSON commands, JSON events, as in the Connect core.

pub mod ffi;
mod http;
pub mod imap;
pub mod message;
pub mod microsoft;
pub mod providers;
pub mod tls;
pub mod watch;

#[cfg(test)]
mod tests;

/// Why an account is not being read. The word is all the app gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No network, no answer, or the connection dropped.
    Offline,
    /// The provider asked to try again later (too many connections, a short outage).
    Busy,
    /// The provider refused the address and password.
    WrongPassword,
    /// The account's own password was typed where the provider wants an app password.
    AppPasswordNeeded,
    /// The provider or the organisation does not allow this kind of access.
    Blocked,
    /// The server's certificate is not valid for its name.
    Certificate,
    /// The server does not speak IMAP over TLS on that port, or answered with something else.
    NotAMailServer,
    /// Microsoft: the sign-in ended (expired, revoked or a changed password).
    SignInAgain,
}

impl Failure {
    pub fn word(self) -> &'static str {
        match self {
            Failure::Offline => "offline",
            Failure::Busy => "busy",
            Failure::WrongPassword => "wrong_password",
            Failure::AppPasswordNeeded => "app_password_needed",
            Failure::Blocked => "blocked",
            Failure::Certificate => "certificate",
            Failure::NotAMailServer => "not_a_mail_server",
            Failure::SignInAgain => "sign_in_again",
        }
    }

    /// Trying again by itself cannot help, and repeated refusals can lock an account.
    pub fn needs_person(self) -> bool {
        matches!(self, Failure::WrongPassword | Failure::AppPasswordNeeded | Failure::SignInAgain)
    }
}
