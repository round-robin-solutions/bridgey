//! One entry of the list: its exact bytes, its ID and its signature. There is one encoding of every entry and the reader
//! takes nothing else, so an ID means the same thing on every device.

use super::Fault;
use crate::derive::sha256;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1, ED25519};

pub type Id = [u8; 32];

const DOMAIN: &[u8] = b"bridgey-account-entry-v1\0";
const DEVICE_DOMAIN: &[u8] = b"bridgey-account-device-v1\0";
const KEY_DOMAIN: &[u8] = b"bridgey-account-key-id-v1\0";
const VERSION: u8 = 1;
pub const MAX_PREV: usize = 16;
pub const MAX_NAME: usize = 64;

pub fn hash(domain: &[u8], parts: &[&[u8]]) -> Id {
    let mut all = domain.to_vec();
    for part in parts {
        all.extend_from_slice(part);
    }
    sha256(&all)
}

/// The kinds of device that can be on a list. There is none for a server or the `bridgey` command, so neither can be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Platform {
    Android = 1,
    Ios = 2,
    Macos = 3,
    Windows = 4,
    Linux = 5,
}

impl Platform {
    pub const ALL: [Platform; 5] = [Platform::Android, Platform::Ios, Platform::Macos, Platform::Windows, Platform::Linux];

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Android => "android",
            Platform::Ios => "ios",
            Platform::Macos => "macos",
            Platform::Windows => "windows",
            Platform::Linux => "linux",
        }
    }

    pub fn read(text: &str) -> Option<Platform> {
        Platform::ALL.into_iter().find(|p| p.as_str() == text)
    }

    /// A computer can ask its own Tailscale who is connecting; a phone cannot.
    pub fn computer(self) -> bool {
        matches!(self, Platform::Macos | Platform::Windows | Platform::Linux)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: [u8; 16],
    /// The identity key pinned at pairing: an uncompressed P-256 point.
    pub key: [u8; 65],
    /// X25519, for wrapping the box key.
    pub seal: [u8; 32],
    /// Ed25519, for writing the box to the service.
    pub write: [u8; 32],
    pub platform: Platform,
    pub name: String,
}

impl Device {
    pub fn target(&self) -> Id {
        target(&self.id, &self.key)
    }
}

/// How a removal and a check name a device: its ID and its key together.
pub fn target(id: &[u8; 16], key: &[u8; 65]) -> Id {
    hash(DEVICE_DOMAIN, &[id, key])
}

pub fn uuid_bytes(text: &str) -> Option<[u8; 16]> {
    let b = text.as_bytes();
    if b.len() != 36 || [8, 13, 18, 23].iter().any(|i| b[*i] != b'-') {
        return None;
    }
    let hex: Vec<u8> = b.iter().filter(|c| **c != b'-').map(|c| (*c as char).to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, pair) in hex.chunks(2).enumerate() {
        out[i] = pair[0] << 4 | pair[1];
    }
    Some(out)
}

pub fn uuid_text(b: &[u8; 16]) -> String {
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// A name as an entry may carry it: visible characters, trimmed, at most 64 bytes, never empty.
pub fn entry_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars().filter(|c| !crate::text::invisible(*c)) {
        if out.len() + c.len_utf8() > MAX_NAME {
            break;
        }
        out.push(c);
    }
    let out = out.trim().to_string();
    if out.is_empty() { "Bridgey device".into() } else { out }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signer {
    /// A start entry: the device in its own fields.
    Itself,
    /// The entry that put the signing device on the list.
    Device(Id),
    /// The entry that set the recovery key.
    Recovery(Id),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Account = 1,
    Tailscale = 2,
    Recovery = 3,
}

/// A box key made known without showing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewKey {
    pub epoch: u32,
    pub id: Id,
}

impl NewKey {
    pub fn new(epoch: u32, key: &[u8; 32]) -> NewKey {
        NewKey { epoch, id: key_id(key) }
    }
}

pub fn key_id(key: &[u8; 32]) -> Id {
    hash(KEY_DOMAIN, &[key])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryKeys {
    pub sign: [u8; 32],
    pub seal: [u8; 32],
    pub write: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fields {
    Start { device: Device, random: [u8; 16], key: NewKey },
    Add { device: Device, via: Via },
    /// No key when a device removes itself: whoever stays makes the next one.
    Remove { target: Id, key: Option<NewKey> },
    Check { target: Id },
    Recovery { keys: RecoveryKeys },
    Reset { device: Device, random: [u8; 16], key: NewKey, recovery: RecoveryKeys },
    Key { key: NewKey },
    /// A recovery key a device made has been shown on this one long enough: the older one ends.
    Settle { recovery: Id },
}

impl Fields {
    fn number(&self) -> u8 {
        match self {
            Fields::Start { .. } => 1,
            Fields::Add { .. } => 2,
            Fields::Remove { .. } => 3,
            Fields::Check { .. } => 4,
            Fields::Recovery { .. } => 5,
            Fields::Reset { .. } => 6,
            Fields::Key { .. } => 7,
            Fields::Settle { .. } => 8,
        }
    }

    /// The device this entry puts on the list.
    pub fn device(&self) -> Option<&Device> {
        match self {
            Fields::Start { device, .. } | Fields::Add { device, .. } | Fields::Reset { device, .. } => Some(device),
            _ => None,
        }
    }

    pub fn new_key(&self) -> Option<NewKey> {
        match self {
            Fields::Start { key, .. } | Fields::Reset { key, .. } | Fields::Key { key } => Some(*key),
            Fields::Remove { key, .. } => *key,
            _ => None,
        }
    }

    pub fn recovery(&self) -> Option<&RecoveryKeys> {
        match self {
            Fields::Recovery { keys } => Some(keys),
            Fields::Reset { recovery, .. } => Some(recovery),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Body {
    pub signer: Signer,
    /// Unix ms by the signer's clock. Shown, never used by a rule.
    pub at: u64,
    /// The newest entries the signer had, ascending.
    pub prev: Vec<Id>,
    pub fields: Fields,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: Id,
    pub body: Body,
    bytes: Vec<u8>,
    signature: Vec<u8>,
}

fn put_device(out: &mut Vec<u8>, d: &Device) {
    out.extend_from_slice(&d.id);
    out.extend_from_slice(&d.key);
    out.extend_from_slice(&d.seal);
    out.extend_from_slice(&d.write);
    out.push(d.platform as u8);
    out.push(d.name.len() as u8);
    out.extend_from_slice(d.name.as_bytes());
}

fn put_key(out: &mut Vec<u8>, key: &NewKey) {
    out.extend_from_slice(&key.epoch.to_be_bytes());
    out.extend_from_slice(&key.id);
}

fn put_recovery(out: &mut Vec<u8>, keys: &RecoveryKeys) {
    for key in [&keys.sign, &keys.seal, &keys.write] {
        out.extend_from_slice(key);
    }
}

impl Body {
    fn encode(&self) -> Vec<u8> {
        let mut out = vec![VERSION, self.fields.number()];
        match &self.signer {
            Signer::Itself => out.push(0),
            Signer::Device(id) => {
                out.push(1);
                out.extend_from_slice(id);
            }
            Signer::Recovery(id) => {
                out.push(2);
                out.extend_from_slice(id);
            }
        }
        out.extend_from_slice(&self.at.to_be_bytes());
        out.push(self.prev.len() as u8);
        for id in &self.prev {
            out.extend_from_slice(id);
        }
        match &self.fields {
            Fields::Start { device, random, key } => {
                put_device(&mut out, device);
                out.extend_from_slice(random);
                put_key(&mut out, key);
            }
            Fields::Add { device, via } => {
                put_device(&mut out, device);
                out.push(*via as u8);
            }
            Fields::Remove { target, key } => {
                out.extend_from_slice(target);
                match key {
                    Some(key) => put_key(&mut out, key),
                    None => out.extend_from_slice(&[0; 36]),
                }
            }
            Fields::Check { target } => out.extend_from_slice(target),
            Fields::Recovery { keys } => put_recovery(&mut out, keys),
            Fields::Reset { device, random, key, recovery } => {
                put_device(&mut out, device);
                out.extend_from_slice(random);
                put_key(&mut out, key);
                put_recovery(&mut out, recovery);
            }
            Fields::Key { key } => put_key(&mut out, key),
            Fields::Settle { recovery } => out.extend_from_slice(recovery),
        }
        out
    }

    /// The exact bytes a signature covers.
    pub fn signed(&self) -> Vec<u8> {
        [DOMAIN, &self.encode()].concat()
    }
}

pub(super) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], Fault> {
        if self.0.len() < n {
            return Err(Fault::Invalid);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], Fault> {
        Ok(self.take(N)?.try_into().expect("length"))
    }

    pub fn u8(&mut self) -> Result<u8, Fault> {
        Ok(self.take(1)?[0])
    }

    pub fn u32(&mut self) -> Result<u32, Fault> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    fn sized(&mut self) -> Result<&'a [u8], Fault> {
        let n = u16::from_be_bytes(self.array()?);
        self.take(usize::from(n))
    }

    fn device(&mut self) -> Result<Device, Fault> {
        let (id, key, seal, write) = (self.array()?, self.array::<65>()?, self.array()?, self.array()?);
        let platform = self.u8()?;
        let platform = Platform::ALL.into_iter().find(|p| *p as u8 == platform).ok_or(Fault::Invalid)?;
        let n = usize::from(self.u8()?);
        let name = std::str::from_utf8(self.take(n)?).map_err(|_| Fault::Invalid)?.to_string();
        if key[0] != 4 || name != entry_name(&name) {
            return Err(Fault::Invalid);
        }
        Ok(Device { id, key, seal, write, platform, name })
    }

    fn new_key(&mut self) -> Result<NewKey, Fault> {
        Ok(NewKey { epoch: self.u32()?, id: self.array()? })
    }

    fn recovery(&mut self) -> Result<RecoveryKeys, Fault> {
        Ok(RecoveryKeys { sign: self.array()?, seal: self.array()?, write: self.array()? })
    }
}

fn decode(bytes: &[u8]) -> Result<Body, Fault> {
    let mut r = Reader(bytes);
    // Never skipped: what a newer entry means for trust is not this build's to guess.
    let (version, number) = (r.u8()?, r.u8()?);
    if version != VERSION || !(1..=8).contains(&number) {
        return Err(Fault::Newer);
    }
    let signer = match r.u8()? {
        0 => Signer::Itself,
        1 => Signer::Device(r.array()?),
        2 => Signer::Recovery(r.array()?),
        _ => return Err(Fault::Invalid),
    };
    let at = u64::from_be_bytes(r.array()?);
    let n = usize::from(r.u8()?);
    if n > MAX_PREV {
        return Err(Fault::Invalid);
    }
    let prev: Vec<Id> = (0..n).map(|_| r.array()).collect::<Result<_, _>>()?;
    if prev.windows(2).any(|w| w[0] >= w[1]) {
        return Err(Fault::Invalid);
    }
    let fields = match number {
        1 => Fields::Start { device: r.device()?, random: r.array()?, key: r.new_key()? },
        2 => {
            let device = r.device()?;
            let via = match r.u8()? {
                1 => Via::Account,
                2 => Via::Tailscale,
                3 => Via::Recovery,
                _ => return Err(Fault::Invalid),
            };
            Fields::Add { device, via }
        }
        3 => {
            let target = r.array()?;
            let key = r.new_key()?;
            Fields::Remove { target, key: Some(key).filter(|k| k.epoch != 0 || k.id != [0; 32]) }
        }
        4 => Fields::Check { target: r.array()? },
        5 => Fields::Recovery { keys: r.recovery()? },
        6 => Fields::Reset { device: r.device()?, random: r.array()?, key: r.new_key()?, recovery: r.recovery()? },
        7 => Fields::Key { key: r.new_key()? },
        _ => Fields::Settle { recovery: r.array()? },
    };
    let body = Body { signer, at, prev, fields };
    // The start of a list, and only it, signs for itself and has seen nothing.
    let start = matches!(body.fields, Fields::Start { .. });
    if !r.0.is_empty() || start != (body.signer == Signer::Itself) || start != body.prev.is_empty() || body.encode() != bytes {
        return Err(Fault::Invalid);
    }
    Ok(body)
}

impl Entry {
    pub fn new(mut body: Body, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Entry {
        body.prev.sort_unstable();
        let signed = body.signed();
        Entry { id: sha256(&signed), bytes: signed[DOMAIN.len()..].to_vec(), signature: sign(&signed), body }
    }

    pub fn encoded_len(&self) -> usize {
        4 + self.bytes.len() + self.signature.len()
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        for part in [&self.bytes, &self.signature] {
            out.extend_from_slice(&(part.len() as u16).to_be_bytes());
            out.extend_from_slice(part);
        }
    }

    pub(super) fn read(r: &mut Reader) -> Result<Entry, Fault> {
        let bytes = r.sized()?.to_vec();
        let signature = r.sized()?.to_vec();
        let body = decode(&bytes)?;
        // A DER signature by P-256 is at most 72 bytes, an Ed25519 one 64.
        if signature.is_empty() || signature.len() > 72 {
            return Err(Fault::Invalid);
        }
        Ok(Entry { id: hash(DOMAIN, &[&bytes]), body, bytes, signature })
    }

    pub fn signed_by_device(&self, key: &[u8; 65]) -> bool {
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key).verify(&self.body.signed(), &self.signature).is_ok()
    }

    pub fn signed_by_recovery(&self, key: &[u8; 32]) -> bool {
        UnparsedPublicKey::new(&ED25519, key).verify(&self.body.signed(), &self.signature).is_ok()
    }
}
