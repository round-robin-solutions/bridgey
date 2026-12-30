//! Connect anywhere, shared by the core and the control service (docs/connect-anywhere.md).
//!
//! Every wire string here is unbranded (`bridgey-*-v1`) so the protocol can be offered upstream.

pub mod account;
pub mod b64;
pub mod derive;
pub mod invite;
pub mod rdv;
pub mod seal;
pub mod screen_control;
pub mod signal;
pub mod tailnet;
pub mod text;
pub mod vectors;
