//! Locking the box key to one device or to the recovery key, so a device that was away can open the box after the key
//! changed. HPKE (RFC 9180) in base mode with X25519, HKDF-SHA256 and AES-256-GCM, from the `hpke` crate: ring, which does
//! the rest, has no Diffie-Hellman with a stored key. Base mode does not say who sealed, so nobody trusts a wrapped key
//! until a listed device has signed for it (lock.rs).

use super::Io;
use crate::derive::hkdf_sha256;
use hpke::{aead::AesGcm256, kdf::HkdfSha256, kem::X25519HkdfSha256, Deserializable, Kem, OpModeR, OpModeS, Serializable};
use ring::signature::{Ed25519KeyPair, KeyPair};

pub const ENC: usize = 32;
pub const SEALED: usize = 48;

/// The key pairs behind one secret: a device's seed or the recovery key.
pub struct Keys {
    pub sign: Ed25519KeyPair,
    pub write: Ed25519KeyPair,
    /// Behind `write`, for the one time it has to be kept (engine.rs, `writer`).
    pub write_seed: [u8; 32],
    seal_private: <X25519HkdfSha256 as Kem>::PrivateKey,
    pub seal: [u8; 32],
}

impl Keys {
    pub fn derive(secret: &[u8], salt: &[u8]) -> Keys {
        let part = |info: &[u8]| hkdf_sha256(secret, salt, info, 32);
        let ed = |info: &[u8]| Ed25519KeyPair::from_seed_unchecked(&part(info)).expect("32 bytes");
        let (seal_private, seal) = X25519HkdfSha256::derive_keypair(&part(b"seal"));
        Keys { sign: ed(b"sign"), write: ed(b"write"), write_seed: part(b"write").try_into().expect("32 bytes"), seal_private, seal: seal.to_bytes().into() }
    }

    pub fn device(seed: &[u8; 32]) -> Keys {
        Keys::derive(seed, b"bridgey-account-device-v1")
    }

    pub fn write_public(&self) -> [u8; 32] {
        self.write.public_key().as_ref().try_into().expect("32 bytes")
    }

    pub fn sign_public(&self) -> [u8; 32] {
        self.sign.public_key().as_ref().try_into().expect("32 bytes")
    }

    /// The secret this device shares with one other listed device and nobody else, for finding each other away from home
    /// before they have ever met: X25519 of the two seal keys, both vouched for by the signed list. Its own label keeps it
    /// apart from every wrapped key.
    pub fn pair_secret(&self, theirs: &[u8; 32], ids: (&str, &str)) -> Option<[u8; 32]> {
        let private: [u8; 32] = self.seal_private.to_bytes().into();
        let shared = x25519_dalek::StaticSecret::from(private).diffie_hellman(&x25519_dalek::PublicKey::from(*theirs));
        // A public key made to give everyone the same answer is no secret.
        if !shared.was_contributory() {
            return None;
        }
        let (low, high) = crate::derive::ordered(ids.0, ids.1);
        hkdf_sha256(shared.as_bytes(), b"bridgey-account-pair-v1", format!("{low}\0{high}").as_bytes(), 32).try_into().ok()
    }

    pub fn open(&self, enc: &[u8; ENC], sealed: &[u8], info: &[u8]) -> Option<[u8; 32]> {
        let enc = <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(enc).ok()?;
        let plain = hpke::single_shot_open::<AesGcm256, HkdfSha256, X25519HkdfSha256>(&OpModeR::Base, &self.seal_private, &enc, info, sealed, b"").ok()?;
        plain.try_into().ok()
    }
}

struct Random<'a>(&'a mut dyn Io);

impl hpke::rand_core::RngCore for Random<'_> {
    fn next_u32(&mut self) -> u32 {
        hpke::rand_core::impls::next_u32_via_fill(self)
    }
    fn next_u64(&mut self) -> u64 {
        hpke::rand_core::impls::next_u64_via_fill(self)
    }
    fn fill_bytes(&mut self, out: &mut [u8]) {
        self.0.random(out);
    }
}

impl hpke::rand_core::CryptoRng for Random<'_> {}

/// `None` for a public key that is not one (all zeros, for example).
pub fn seal(to: &[u8; 32], key: &[u8; 32], info: &[u8], io: &mut dyn Io) -> Option<([u8; ENC], Vec<u8>)> {
    let to = <X25519HkdfSha256 as Kem>::PublicKey::from_bytes(to).ok()?;
    let (enc, sealed) = hpke::single_shot_seal::<AesGcm256, HkdfSha256, X25519HkdfSha256, _>(&OpModeS::Base, &to, info, key, b"", &mut Random(io)).ok()?;
    Some((enc.to_bytes().into(), sealed))
}
