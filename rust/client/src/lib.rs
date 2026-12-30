//! Bridgey session client (`bridgey_core`): what a new platform needs to be a Bridgey device next to the
//! Android and Mac apps. Discovery, protocol 2 pairing, the trust store, the encrypted session, the strict
//! frame codec, feature negotiation and clipboard text, reported as events through a C ABI
//! (`include/bridgey_core.h`, docs/session-client.md).
//!
//! The codec and cryptography are the ones the agent CLI has spoken with both apps since 0.10; the CLI now
//! uses them from here.

pub mod account;
pub mod calls;
pub mod client;
pub mod codes;
pub mod crypto;
pub mod display;
#[cfg(feature = "mdns")]
mod discovery;
pub mod events;
pub mod fast;
pub mod features;
pub mod invite;
pub mod ffi;
pub mod folders;
pub mod guest;
mod h264;
pub mod media;
pub mod notifications;
pub mod phone;
pub mod phonebook;
pub mod phone_files;
pub mod quick;
pub mod resume;
pub mod screen;
pub(crate) mod sends;
pub mod session;
pub mod settings_sync;
pub mod share;
mod sim;
pub mod sms;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod tailscale;
pub mod transfer;
pub mod trust;
pub mod update;
#[cfg(test)]
mod vectors;
pub mod wire;

pub use client::{Client, ClientError, Config};
pub use events::{Event, Next, SendStatus};
pub use features::FeatureMap;
pub use trust::{FileStorage, MemoryStorage, Storage};

/// The C ABI's version. Bumped on any incompatible change to `include/bridgey_core.h`.
pub const ABI_VERSION: u32 = ffi::BRIDGEY_ABI_VERSION;
