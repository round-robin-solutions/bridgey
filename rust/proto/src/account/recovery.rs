//! The recovery key: 128 random bits and a 12-bit check as 28 characters, and the three key pairs derived from it.

use super::entry::{hash, RecoveryKeys};
use super::sealing::Keys;
use super::{Fault, Io};

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const LENGTH: usize = 28;

pub struct RecoveryKey([u8; 16]);

fn check(secret: &[u8; 16]) -> u16 {
    let h = hash(b"bridgey-recovery-check-v1\0", &[secret]);
    u16::from(h[0]) << 4 | u16::from(h[1]) >> 4
}

impl RecoveryKey {
    pub fn new(io: &mut dyn Io) -> RecoveryKey {
        let mut secret = [0u8; 16];
        io.random(&mut secret);
        RecoveryKey(secret)
    }

    pub fn from_bytes(secret: [u8; 16]) -> RecoveryKey {
        RecoveryKey(secret)
    }

    /// Seven groups of four, for the screen.
    pub fn text(&self) -> String {
        // 128 bits and 12 bits of check are exactly 28 characters of 5 bits.
        let value = u128::from_be_bytes(self.0);
        let mut bits: Vec<u8> = (0..128).rev().map(|i| (value >> i & 1) as u8).collect();
        bits.extend((0..12).rev().map(|i| (check(&self.0) >> i & 1) as u8));
        let chars: String = bits.chunks(5).map(|c| ALPHABET[c.iter().fold(0usize, |n, b| n << 1 | usize::from(*b))] as char).collect();
        chars.as_bytes().chunks(4).map(|g| std::str::from_utf8(g).expect("ASCII")).collect::<Vec<_>>().join("-")
    }

    pub fn read(text: &str) -> Result<RecoveryKey, Fault> {
        let mut bits: Vec<u8> = Vec::new();
        for c in text.chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '\u{2010}'..='\u{2015}')) {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let v = ALPHABET.iter().position(|a| *a as char == c).ok_or(Fault::Characters)?;
            bits.extend((0..5).rev().map(|i| (v >> i & 1) as u8));
            if bits.len() > LENGTH * 5 {
                return Err(Fault::Length);
            }
        }
        if bits.len() != LENGTH * 5 {
            return Err(Fault::Length);
        }
        let mut secret = [0u8; 16];
        for (i, byte) in bits[..128].chunks(8).enumerate() {
            secret[i] = byte.iter().fold(0, |n, b| n << 1 | b);
        }
        let given = bits[128..].iter().fold(0u16, |n, b| n << 1 | u16::from(*b));
        if given != check(&secret) {
            return Err(Fault::Check);
        }
        Ok(RecoveryKey(secret))
    }

    pub fn keys(&self) -> Keys {
        Keys::derive(&self.0, b"bridgey-recovery-v1")
    }
}

pub fn public(keys: &Keys) -> RecoveryKeys {
    RecoveryKeys { sign: keys.sign_public(), seal: keys.seal, write: keys.write_public() }
}
