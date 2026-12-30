//! The box: the list, the settings and each device's own data, locked with the box key. The key itself is wrapped inside
//! for every listed device and for the recovery key, so a device that was away while it changed can still open the box.
//! The service that keeps it sees a version, a hash of the key, how many can open it, and the size.

use super::data::{Owns, Settings};
use super::entry::{hash, key_id, Id, Reader};
use super::list::View;
use super::lock::Lock;
use super::sealing::{self, Keys, ENC, SEALED};
use super::{Fault, Io};
use crate::derive::hkdf_sha256;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde_json::Value;

const MAGIC: &[u8; 5] = b"BRGB\x01";
pub const MAX_BOX: usize = 65_536;
const BUCKET: usize = 4_096;
const LIST: u8 = 1;
const SETTINGS: u8 = 2;
const OWN: u8 = 3;
const LOCK: u8 = 4;

pub struct Contents {
    pub key: [u8; 32],
    pub lock: Lock,
    pub list: Vec<u8>,
    pub settings: Value,
    pub own: Value,
    /// Sections of a newer build, kept so that this one does not lose them.
    pub extra: Vec<(u8, Vec<u8>)>,
}

fn info(id: &Id) -> Vec<u8> {
    [&b"bridgey-account-wrap-v1\0"[..], id].concat()
}

fn tag(seal: &[u8; 32], id: &Id) -> [u8; 8] {
    hash(b"bridgey-account-wrap-v1\0", &[seal, id])[..8].try_into().expect("8 bytes")
}

fn cipher(key: &[u8; 32]) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &hkdf_sha256(key, b"", b"bridgey-account-box-v1", 32)).expect("32 bytes"))
}

fn section(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) {
    out.push(tag);
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// Locks the box for everyone `view` lists. `lock` names `key` and holds for `view`, which the caller has seen to.
#[allow(clippy::too_many_arguments)]
pub fn lock(view: &View, key: &[u8; 32], lock: &Lock, list: &[u8], settings: &Settings, own: &Owns, extra: &[(u8, Vec<u8>)], io: &mut dyn Io) -> Result<Vec<u8>, Fault> {
    let id = key_id(key);
    if lock.key_id() != Some(id) {
        return Err(Fault::NoKey);
    }
    let to: Vec<[u8; 32]> = view.members.iter().map(|m| m.device.seal).chain(view.recovery.iter().map(|r| r.seal)).collect();
    if to.len() > usize::from(u8::MAX) {
        return Err(Fault::TooMany);
    }
    let mut header = MAGIC.to_vec();
    header.extend_from_slice(&id);
    let mut wraps = Vec::new();
    for seal in &to {
        // A device that gave a key nothing can be locked to only shuts itself out.
        let Some((enc, sealed)) = sealing::seal(seal, key, &info(&id), io) else { continue };
        wraps.push([&tag(seal, &id)[..], &enc, &sealed].concat());
    }
    header.push(wraps.len() as u8);
    header.extend(wraps.concat());

    let room = MAX_BOX - header.len() - 12 - 16;
    let mut own: Vec<_> = own.iter().collect();
    own.sort_by_key(|(_, o)| std::cmp::Reverse(o.changed_at));
    let mut plain = loop {
        let mut plain = Vec::new();
        section(&mut plain, LIST, list);
        section(&mut plain, LOCK, &serde_json::to_vec(lock).expect("JSON"));
        section(&mut plain, SETTINGS, &serde_json::to_vec(settings).expect("JSON"));
        section(&mut plain, OWN, &serde_json::to_vec(&own.iter().cloned().collect::<std::collections::BTreeMap<_, _>>()).expect("JSON"));
        // Another build's sections go first when there is no room, then own data, the oldest first. The list always fits.
        for (tag, bytes) in extra {
            if plain.len() + 5 + bytes.len() <= room {
                section(&mut plain, *tag, bytes);
            }
        }
        if plain.len() <= room {
            break plain;
        }
        if own.pop().is_none() {
            return Err(Fault::Full);
        }
    };
    // Zeros up to the next 4 KiB, so the size says less.
    let padded = (plain.len().div_ceil(BUCKET) * BUCKET).min(room);
    plain.resize(padded, 0);

    let mut nonce = [0u8; 12];
    io.random(&mut nonce);
    cipher(key).seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(&header), &mut plain).map_err(|_| Fault::Invalid)?;
    let out = [&header[..], &nonce, &plain].concat();
    debug_assert!(out.len() <= MAX_BOX);
    Ok(out)
}

/// Opens a box with a key this device already has or with the one wrapped for `keys`. The caller still has to find the
/// key in the signed list inside: anyone could have wrapped one.
pub fn open(bytes: &[u8], keys: &Keys, known: &[[u8; 32]]) -> Result<Contents, Fault> {
    if bytes.len() > MAX_BOX || bytes.len() < MAGIC.len() {
        return Err(Fault::CannotOpen);
    }
    if bytes[..4] == MAGIC[..4] && bytes[4] > MAGIC[4] {
        return Err(Fault::Newer);
    }
    parse(bytes, keys, known).map_err(|e| if e == Fault::NotListed { e } else { Fault::CannotOpen })
}

fn parse(bytes: &[u8], keys: &Keys, known: &[[u8; 32]]) -> Result<Contents, Fault> {
    let mut r = Reader(bytes);
    if r.take(MAGIC.len())? != MAGIC {
        return Err(Fault::CannotOpen);
    }
    let id: Id = r.array()?;
    let mine = tag(&keys.seal, &id);
    let mut key = known.iter().find(|k| key_id(k) == id).copied();
    for _ in 0..r.u8()? {
        let (tag, enc, sealed) = (r.take(8)?, r.array::<ENC>()?, r.take(SEALED)?);
        if key.is_none() && tag == mine {
            key = keys.open(&enc, sealed, &info(&id)).filter(|k| key_id(k) == id);
        }
    }
    let header = &bytes[..bytes.len() - r.0.len()];
    // Nothing wrapped for this device: it was taken off, or was never on.
    let key = key.ok_or(Fault::NotListed)?;
    let nonce = r.array()?;
    let mut data = r.0.to_vec();
    let plain = cipher(&key).open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(header), &mut data).map_err(|_| Fault::CannotOpen)?;
    let mut r = Reader(plain);
    let mut lock = None;
    let (mut list, mut settings, mut own, mut extra) = (Vec::new(), Value::Null, Value::Null, Vec::new());
    while !r.0.is_empty() {
        let tag = r.u8()?;
        if tag == 0 {
            // The padding: zeros to the end.
            if r.0.iter().any(|b| *b != 0) {
                return Err(Fault::CannotOpen);
            }
            break;
        }
        let n = r.u32()? as usize;
        let body = r.take(n)?;
        match tag {
            LIST => list = body.to_vec(),
            LOCK => lock = Some(serde_json::from_slice(body).map_err(|_| Fault::CannotOpen)?),
            SETTINGS => settings = serde_json::from_slice(body).map_err(|_| Fault::CannotOpen)?,
            OWN => own = serde_json::from_slice(body).map_err(|_| Fault::CannotOpen)?,
            _ => extra.push((tag, body.to_vec())),
        }
    }
    Ok(Contents { key, lock: lock.ok_or(Fault::CannotOpen)?, list, settings, own, extra })
}
