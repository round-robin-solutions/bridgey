//! Which box key is in force: the one a listed device names in a signed note, for exactly the devices that are off the list
//! now. When another one comes off, the note stops counting by itself and a listed device writes a new one, with a key the
//! removed device never had. It is no part of the list, so it cannot fill it, and it cannot get in the way of a removal.

use super::entry::Id;
use super::list::View;
use crate::b64;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};
use serde::{Deserialize, Serialize};

const DOMAIN: &[u8] = b"bridgey-account-lock-v1\0";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    /// The membership of the device that signed it, base64url.
    pub by: String,
    /// The ID of the box key.
    pub key: String,
    pub sig: String,
}

fn signed(view: &View, by: &Id, key: &Id) -> Vec<u8> {
    [DOMAIN, &view.root, by, &view.out, key].concat()
}

fn id(text: &str) -> Option<Id> {
    b64::url_decode(text)?.try_into().ok()
}

impl Lock {
    pub fn sign(view: &View, by: &Id, key: &Id, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Lock {
        Lock { by: b64::url_encode(by), key: b64::url_encode(key), sig: b64::url_encode(&sign(&signed(view, by, key))) }
    }

    pub fn key_id(&self) -> Option<Id> {
        id(&self.key)
    }

    /// Signed by a device on this list, for the list as it is.
    pub fn holds(&self, view: &View) -> bool {
        let (Some(by), Some(key), Some(sig)) = (id(&self.by), self.key_id(), b64::url_decode(&self.sig)) else { return false };
        view.member(&by).is_some_and(|m| UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, m.device.key).verify(&signed(view, &by, &key), &sig).is_ok())
    }

    /// Of two that hold, the one every device takes.
    pub fn over(&self, other: &Lock) -> bool {
        (&self.key, &self.by) < (&other.key, &other.by)
    }
}
