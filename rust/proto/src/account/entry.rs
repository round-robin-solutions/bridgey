//! One entry of the list: its exact bytes, its ID and its signature. There is one encoding of every entry and the reader
//! takes nothing else, so an ID means the same thing on every device.
//!
//! No entry says what its signer had seen, or when. A stolen device chooses its own words, so nothing may rest on them.

use super::Fault;
use crate::derive::sha256;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1, ED25519};

pub type Id = [u8; 32];

const DOMAIN: &[u8] = b"bridgey-account-entry-v1\0";
const DEVICE_DOMAIN: &[u8] = b"bridgey-account-device-v1\0";
const KEY_DOMAIN: &[u8] = b"bridgey-account-key-id-v1\0";
const ROOT_DOMAIN: &[u8] = b"bridgey-account-root-v1\0";
const VERSION: u8 = 1;
/// How many entries of the removed device a removal can name that stay.
pub const MAX_KEEP: usize = 24;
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
    /// This device's membership: what every entry names it by. All its keys are in it and it makes new ones each time it
    /// joins, so a device that comes back is somebody else to the list, and a removal can be final.
    pub fn member(&self) -> Id {
        hash(DEVICE_DOMAIN, &[&self.id, &self.key, &self.seal, &self.write, &[self.platform as u8]])
    }

    /// The device behind it, whichever time it joined: its ID and identity key, as pairing records have them.
    pub fn is(&self, id: &[u8; 16], key: &[u8; 65]) -> bool {
        self.id == *id && self.key == *key
    }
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

/// Makes a box key known without showing it.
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
    /// The first entry of a list: one device and, with an account, the recovery key for good.
    Start { device: Device, recovery: Option<RecoveryKeys>, random: [u8; 16] },
    /// A list begun again with the recovery key of the one before.
    Reset { before: Id, device: Device, recovery: RecoveryKeys, random: [u8; 16] },
    /// `by`: a listed device, or None for the recovery key. `check`: a listed computer still has to say that Tailscale
    /// calls it the same person's.
    Add { by: Option<Id>, device: Device, check: bool },
    /// For good. `keep`: the adds and checks it signed that count all the same. Those very entries, so nothing it signs later does.
    Remove { by: Id, member: Id, keep: Vec<Id> },
    Check { by: Id, member: Id },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: Id,
    /// Unix ms by the signer's clock. Shown, never used by a rule.
    pub at: u64,
    pub fields: Fields,
    /// The membership of the device this entry brings, worked out once.
    pub brings: Option<Id>,
    bytes: Vec<u8>,
    signature: Vec<u8>,
    /// On a root with a recovery key: that key's own signature, so nobody can make a list in its name.
    cosign: Vec<u8>,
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

fn put_recovery(out: &mut Vec<u8>, keys: &RecoveryKeys) {
    for key in [&keys.sign, &keys.seal, &keys.write] {
        out.extend_from_slice(key);
    }
}

impl Fields {
    fn number(&self) -> u8 {
        match self {
            Fields::Start { .. } => 1,
            Fields::Reset { .. } => 2,
            Fields::Add { .. } => 3,
            Fields::Remove { .. } => 4,
            Fields::Check { .. } => 5,
        }
    }

    /// The device this entry brings.
    pub fn device(&self) -> Option<&Device> {
        match self {
            Fields::Start { device, .. } | Fields::Add { device, .. } | Fields::Reset { device, .. } => Some(device),
            _ => None,
        }
    }

    pub fn recovery(&self) -> Option<&RecoveryKeys> {
        match self {
            Fields::Start { recovery, .. } => recovery.as_ref(),
            Fields::Reset { recovery, .. } => Some(recovery),
            _ => None,
        }
    }

    pub fn root(&self) -> bool {
        matches!(self, Fields::Start { .. } | Fields::Reset { .. })
    }

    fn encode(&self, at: u64) -> Vec<u8> {
        let mut out = vec![VERSION, self.number()];
        out.extend_from_slice(&at.to_be_bytes());
        match self {
            Fields::Start { device, recovery, random } => {
                put_device(&mut out, device);
                out.push(u8::from(recovery.is_some()));
                if let Some(keys) = recovery {
                    put_recovery(&mut out, keys);
                }
                out.extend_from_slice(random);
            }
            Fields::Reset { before, device, recovery, random } => {
                out.extend_from_slice(before);
                put_device(&mut out, device);
                put_recovery(&mut out, recovery);
                out.extend_from_slice(random);
            }
            Fields::Add { by, device, check } => {
                out.extend_from_slice(&by.unwrap_or([0; 32]));
                put_device(&mut out, device);
                out.push(u8::from(*check));
            }
            Fields::Remove { by, member, keep } => {
                out.extend_from_slice(by);
                out.extend_from_slice(member);
                out.push(keep.len() as u8);
                for id in keep {
                    out.extend_from_slice(id);
                }
            }
            Fields::Check { by, member } => {
                out.extend_from_slice(by);
                out.extend_from_slice(member);
            }
        }
        out
    }
}

/// What a signature covers. Everything but a root names the root it belongs to, so it means nothing on another list.
fn signed(root: &Id, bytes: &[u8]) -> Vec<u8> {
    [DOMAIN, root, bytes].concat()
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

    fn yes_no(&mut self) -> Result<bool, Fault> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Fault::Invalid),
        }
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

    fn recovery(&mut self) -> Result<RecoveryKeys, Fault> {
        Ok(RecoveryKeys { sign: self.array()?, seal: self.array()?, write: self.array()? })
    }
}

fn decode(bytes: &[u8]) -> Result<(u64, Fields), Fault> {
    let mut r = Reader(bytes);
    // Never skipped: what a newer entry means for trust is not this build's to guess.
    let (version, number) = (r.u8()?, r.u8()?);
    if version != VERSION || !(1..=5).contains(&number) {
        return Err(Fault::Newer);
    }
    let at = u64::from_be_bytes(r.array()?);
    let fields = match number {
        1 => Fields::Start { device: r.device()?, recovery: if r.yes_no()? { Some(r.recovery()?) } else { None }, random: r.array()? },
        2 => Fields::Reset { before: r.array()?, device: r.device()?, recovery: r.recovery()?, random: r.array()? },
        3 => Fields::Add { by: Some(r.array()?).filter(|by| *by != [0; 32]), device: r.device()?, check: r.yes_no()? },
        4 => {
            let (by, member) = (r.array()?, r.array()?);
            let n = usize::from(r.u8()?);
            if n > MAX_KEEP {
                return Err(Fault::Invalid);
            }
            let keep: Vec<Id> = (0..n).map(|_| r.array()).collect::<Result<_, _>>()?;
            if keep.windows(2).any(|w| w[0] >= w[1]) {
                return Err(Fault::Invalid);
            }
            Fields::Remove { by, member, keep }
        }
        _ => Fields::Check { by: r.array()?, member: r.array()? },
    };
    if !r.0.is_empty() || fields.encode(at) != bytes {
        return Err(Fault::Invalid);
    }
    Ok((at, fields))
}

impl Entry {
    /// Signs `fields` for the list with this `root` (zeros for a root itself).
    pub fn new(root: &Id, at: u64, mut fields: Fields, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Entry {
        if let Fields::Remove { keep, .. } = &mut fields {
            keep.sort_unstable();
            keep.dedup();
        }
        let bytes = fields.encode(at);
        let signed = signed(root, &bytes);
        Entry { id: sha256(&signed), at, signature: sign(&signed), brings: fields.device().map(Device::member), fields, bytes, cosign: vec![] }
    }

    /// A root with its own recovery key's signature.
    pub fn cosigned(mut self, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Entry {
        self.cosign = sign(&[ROOT_DOMAIN, &self.id].concat());
        self
    }

    pub fn encoded_len(&self) -> usize {
        6 + self.bytes.len() + self.signature.len() + self.cosign.len()
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        for part in [&self.bytes, &self.signature, &self.cosign] {
            out.extend_from_slice(&(part.len() as u16).to_be_bytes());
            out.extend_from_slice(part);
        }
    }

    /// `root`: of the list it came with. An entry for another one gets an ID nobody else has, and a signature that fails.
    pub(super) fn read(r: &mut Reader, root: &Id) -> Result<Entry, Fault> {
        let bytes = r.sized()?.to_vec();
        let (signature, cosign) = (r.sized()?.to_vec(), r.sized()?.to_vec());
        let (at, fields) = decode(&bytes)?;
        // A DER signature by P-256 is at most 72 bytes, an Ed25519 one 64.
        if signature.is_empty() || signature.len() > 72 || cosign.len() != if fields.root() && fields.recovery().is_some() { 64 } else { 0 } {
            return Err(Fault::Invalid);
        }
        let of = if fields.root() { [0; 32] } else { *root };
        Ok(Entry { id: hash(DOMAIN, &[&of, &bytes]), at, brings: fields.device().map(Device::member), fields, bytes, signature, cosign })
    }

    pub fn signed_by_device(&self, root: &Id, key: &[u8; 65]) -> bool {
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key).verify(&signed(root, &self.bytes), &self.signature).is_ok()
    }

    pub fn signed_by_recovery(&self, root: &Id, key: &[u8; 32]) -> bool {
        UnparsedPublicKey::new(&ED25519, key).verify(&signed(root, &self.bytes), &self.signature).is_ok()
    }

    /// Whether the recovery key a root names stands behind it. True for one without.
    pub fn stands(&self) -> bool {
        self.fields.recovery().is_none_or(|k| UnparsedPublicKey::new(&ED25519, &k.sign).verify(&[ROOT_DOMAIN, &self.id].concat(), &self.cosign).is_ok())
    }
}
