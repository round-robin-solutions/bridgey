//! Optional accounts and Continue with Tailscale (docs/protocol.md "Accounts", `account_draft1`): a signed list of a
//! person's own devices that every device checks for itself, and the locked box that carries it.
//!
//! The one implementation: Windows, Linux and the iPhone use it through the session client, Android and the Mac through
//! the connect library. No network, no files, no clock and no log in here; the caller passes the time and the state.
//!
//! - [entry]: one signed entry, byte for byte.
//! - [list]: which entries count and who is listed.
//! - [lock]: which box key is in force.
//! - [recovery]: the recovery key's text and what is derived from it.
//! - [sealing]: HPKE for the box key, and the keys a device makes for the list.
//! - [locked]: the box.
//! - [data]: settings and each device's own switches.
//! - [engine]: the ops an app or the session client calls, on the stored state.
//! - [call]: the same ops as JSON for a host that keeps the identity key itself (Android Keystore).

pub mod call;
pub mod data;
pub mod engine;
pub mod entry;
pub mod list;
pub mod lock;
pub mod locked;
pub mod recovery;
pub mod sealing;

#[cfg(test)]
mod hostile;
#[cfg(test)]
mod tests;

/// Whether this build has accounts and Continue with Tailscale at all (`ACCOUNTS_ENABLED` in rr-edition.properties). Where it is
/// off, the hosts of these rules (`rust/client`, `rust/core`) answer `unavailable` and do nothing else.
pub const ENABLED: bool = env!("BRIDGEY_ACCOUNTS_ENABLED").as_bytes()[0] == b'1';
/// The feature key (`features.update`), on only while a device is on a list, joining or waiting.
pub const FEATURE: &str = "account_draft1";
/// The largest plaintext of an `account.*` message.
pub const MAX_MESSAGE: usize = 45_056;
/// The most a list can grow to, in bytes, while a listed device does its worst, and where this device stops adding to one.
pub const MAX_LIST: usize = 262_144;
pub const FULL_LIST: usize = 24_576;
pub const MAX_DEVICES: usize = 20;
/// Off for a device this one trusts through the list until the person turns them on here.
pub const HELD: [&str; 5] = ["screen_draft1", "screen_control_draft1", "phone_control_draft1", "remote_input_draft1", "mac_actions_draft1"];

/// Why something was refused. The text is the wire and API error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Invalid,
    NeedsUnlock,
    Off,
    NotListed,
    UnknownDevice,
    Restricted,
    RemoveFirst,
    Full,
    TooMany,
    Length,
    Characters,
    Check,
    WrongKey,
    CannotOpen,
    NoKey,
    OtherList,
    Conflict,
    Newer,
    Expired,
    State,
}

impl Fault {
    pub fn as_str(self) -> &'static str {
        match self {
            Fault::Invalid => "invalid",
            Fault::NeedsUnlock => "needs_unlock",
            Fault::Off => "off",
            Fault::NotListed => "not_listed",
            Fault::UnknownDevice => "unknown_device",
            Fault::Restricted => "restricted",
            Fault::RemoveFirst => "remove_first",
            Fault::Full => "full",
            Fault::TooMany => "too_many",
            Fault::Length => "length",
            Fault::Characters => "characters",
            Fault::Check => "check",
            Fault::WrongKey => "wrong_key",
            Fault::CannotOpen => "cannot_open",
            Fault::NoKey => "no_key",
            Fault::OtherList => "other_list",
            Fault::Conflict => "conflict",
            Fault::Newer => "newer",
            Fault::Expired => "expired",
            Fault::State => "state",
        }
    }
}

/// What the rules need from outside: randomness, and signatures by this device's identity key.
pub trait Io {
    fn random(&mut self, out: &mut [u8]);
    /// ECDSA P-256 with SHA-256, DER, over `data`.
    fn sign(&mut self, data: &[u8]) -> Vec<u8>;
}
