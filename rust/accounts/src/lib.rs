//! bridgey-accounts: the small service behind Bridgey's optional accounts.
//!
//! It keeps one encrypted box per person, which it cannot open, and introduces a new device to the devices the person
//! already has. It approves nothing: the devices decide that among themselves. It is separate from the Connect
//! service, which must not learn who anyone is.
//!
//! Nothing here logs a request, a token, an address or a box.

pub mod api;
pub mod config;
pub mod http;
pub mod limits;
pub mod signin;
pub mod store;
pub mod token;
pub mod upkeep;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Strict: no padding, no other alphabet, no stray bits.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

pub fn unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
