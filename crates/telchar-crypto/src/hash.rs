//! The hash functions of PDF signatures (ISO 32000-2 Table 260 and
//! ISO/TS 32001), with HMAC and HKDF.

use crate::sha2::{Sha256, Sha512Core};
use crate::sha3::Sponge;

/// SHA-1 (FIPS 180-4). Broken; only for checking existing signatures and
/// for the keys of validation data (ISO 32000-2 Table 261).
#[derive(Clone)]
struct Sha1 {
    state: [u32; 5],
    buffer: Vec<u8>,
    length: u64,
}

impl Sha1 {
    fn new() -> Self {
        let state = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
        Self { state, buffer: Vec::new(), length: 0 }
    }

    fn update(&mut self, data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        let mut rest = data;
        if !self.buffer.is_empty() {
            let (head, tail) = data.split_at((64 - self.buffer.len()).min(data.len()));
            self.buffer.extend_from_slice(head);
            rest = tail;
            if self.buffer.len() < 64 {
                return;
            }
            let buffer = std::mem::take(&mut self.buffer);
            self.blocks(&buffer);
        }
        let whole = rest.len() - rest.len() % 64;
        self.blocks(&rest[..whole]);
        self.buffer.extend_from_slice(&rest[whole..]);
    }

    fn finish(mut self) -> Vec<u8> {
        let mut tail = std::mem::take(&mut self.buffer);
        tail.push(0x80);
        tail.resize((tail.len() + 8).next_multiple_of(64) - 8, 0);
        tail.extend_from_slice(&self.length.wrapping_mul(8).to_be_bytes());
        self.blocks(&tail);
        self.state.iter().flat_map(|w| w.to_be_bytes()).collect()
    }

    fn blocks(&mut self, data: &[u8]) {
        for block in data.as_chunks::<64>().0 {
            let mut w = [0u32; 80];
            for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
                *word = u32::from_be_bytes(*bytes);
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let [mut a, mut b, mut c, mut d, mut e] = self.state;
            for (i, word) in w.iter().enumerate() {
                let (f, k) = match i / 20 {
                    0 => ((b & c) | (!b & d), 0x5a82_7999),
                    1 => (b ^ c ^ d, 0x6ed9_eba1),
                    2 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                    _ => (b ^ c ^ d, 0xca62_c1d6_u32),
                };
                let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
                (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
            }
            for (s, v) in self.state.iter_mut().zip([a, b, c, d, e]) {
                *s = s.wrapping_add(v);
            }
        }
    }
}

/// A hash function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Hash {
    /// SHA-1: broken, only for checking old signatures.
    Sha1,
    /// SHA-256.
    Sha256,
    /// SHA-384.
    Sha384,
    /// SHA-512.
    Sha512,
    /// SHA3-256.
    Sha3_256,
    /// SHA3-384.
    Sha3_384,
    /// SHA3-512.
    Sha3_512,
    /// SHAKE256 with 512 bits of output (RFC 8419 2.3).
    Shake256,
}

impl Hash {
    /// All hash functions.
    pub const ALL: [Self; 8] = [
        Self::Sha1,
        Self::Sha256,
        Self::Sha384,
        Self::Sha512,
        Self::Sha3_256,
        Self::Sha3_384,
        Self::Sha3_512,
        Self::Shake256,
    ];

    /// Length of the digest in bytes.
    #[must_use]
    pub const fn size(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 | Self::Sha3_256 => 32,
            Self::Sha384 | Self::Sha3_384 => 48,
            Self::Sha512 | Self::Sha3_512 | Self::Shake256 => 64,
        }
    }

    /// Length of the blocks that HMAC and the key derivation of PKCS #12 use.
    #[must_use]
    pub const fn block(self) -> usize {
        match self {
            Self::Sha1 | Self::Sha256 => 64,
            Self::Sha384 | Self::Sha512 => 128,
            Self::Sha3_256 | Self::Shake256 => 136,
            Self::Sha3_384 => 104,
            Self::Sha3_512 => 72,
        }
    }

    /// The digest of `data`.
    #[must_use]
    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        self.digest_parts(&[data])
    }

    /// The digest of the concatenated `parts`.
    #[must_use]
    pub fn digest_parts(self, parts: &[&[u8]]) -> Vec<u8> {
        let mut hasher = Hasher::new(self);
        for part in parts {
            hasher.update(part);
        }
        hasher.finish()
    }

    /// HMAC (RFC 2104) of the concatenated `parts`.
    #[must_use]
    pub fn hmac(self, key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
        let mut padded = if key.len() > self.block() { self.digest(key) } else { key.to_vec() };
        padded.resize(self.block(), 0);
        let pad = |byte: u8| padded.iter().map(|b| b ^ byte).collect::<Vec<_>>();
        let mut inner = Hasher::new(self);
        inner.update(&pad(0x36));
        for part in parts {
            inner.update(part);
        }
        self.digest_parts(&[&pad(0x5c), &inner.finish()])
    }

    /// HKDF (RFC 5869). `None` if more than 255 digests are requested.
    #[must_use]
    pub fn hkdf(self, salt: &[u8], key: &[u8], info: &[u8], length: usize) -> Option<Vec<u8>> {
        let secret = self.hmac(salt, &[key]);
        let (mut out, mut last) = (Vec::with_capacity(length), Vec::new());
        let mut counter = 1u8;
        while out.len() < length {
            last = self.hmac(&secret, &[&last, info, &[counter]]);
            out.extend_from_slice(&last);
            if out.len() < length {
                counter = counter.checked_add(1)?;
            }
        }
        out.truncate(length);
        Some(out)
    }
}

#[derive(Clone)]
enum State {
    Sha1(Sha1),
    Sha256(Sha256),
    Sha512(Sha512Core),
    Sponge(Sponge),
}

impl std::fmt::Debug for Hasher {
    /// Without the state: the data may be secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hasher").field("hash", &self.hash).finish_non_exhaustive()
    }
}

/// Incremental computation of a digest.
#[derive(Clone)]
pub struct Hasher {
    hash: Hash,
    state: State,
}

impl Hasher {
    /// Starts a digest.
    #[must_use]
    pub fn new(hash: Hash) -> Self {
        let state = match hash {
            Hash::Sha1 => State::Sha1(Sha1::new()),
            Hash::Sha256 => State::Sha256(Sha256::default()),
            Hash::Sha384 => State::Sha512(Sha512Core::sha384()),
            Hash::Sha512 => State::Sha512(Sha512Core::sha512()),
            Hash::Sha3_256 | Hash::Sha3_384 | Hash::Sha3_512 => State::Sponge(Sponge::sha3(hash.size())),
            Hash::Shake256 => State::Sponge(Sponge::shake256()),
        };
        Self { hash, state }
    }

    /// Feeds bytes.
    pub fn update(&mut self, data: &[u8]) {
        match &mut self.state {
            State::Sha1(h) => h.update(data),
            State::Sha256(h) => h.update(data),
            State::Sha512(h) => h.update(data),
            State::Sponge(h) => h.update(data),
        }
    }

    /// Finishes and returns the digest.
    #[must_use]
    pub fn finish(self) -> Vec<u8> {
        let size = self.hash.size();
        match self.state {
            State::Sha1(h) => h.finish(),
            State::Sha256(h) => h.finish().to_vec(),
            State::Sha512(h) => {
                let mut out = h.finish().to_vec();
                out.truncate(size);
                out
            }
            State::Sponge(h) => h.finish(size),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex, unhex};

    /// Cases computed by Python's hashlib and hmac.
    #[test]
    fn digests_and_hmacs() {
        let cases = include_str!("../../../tests/fixtures/crypto/hashes.txt");
        let mut count = 0;
        for line in cases.lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let hash = Hash::ALL[f[0].parse::<usize>().unwrap()];
            let length: usize = f[1].parse().unwrap();
            let data: Vec<u8> = (0..length).map(|i| (i * 7 + length) as u8).collect();
            assert_eq!(hex(&hash.digest(&data)), f[2], "{hash:?} {length}");
            assert_eq!(hash.digest(&data).len(), hash.size());
            let key = &data[..length / 2];
            assert_eq!(hex(&hash.hmac(key, &[&data])), f[3], "HMAC {hash:?} {length}");
            let mut pieces = Hasher::new(hash);
            data.chunks(37).for_each(|c| pieces.update(c));
            assert_eq!(hex(&pieces.finish()), f[2], "{hash:?} {length} in pieces");
            count += 1;
        }
        assert!(count > 100);
    }

    /// RFC 5869 A.1 and A.3.
    #[test]
    fn hkdf_vectors() {
        let out = Hash::Sha256
            .hkdf(&unhex("000102030405060708090a0b0c"), &[0x0b; 22], &unhex("f0f1f2f3f4f5f6f7f8f9"), 42)
            .unwrap();
        assert_eq!(hex(&out), "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865");
        let out = Hash::Sha256.hkdf(&[], &[0x0b; 22], &[], 42).unwrap();
        assert_eq!(hex(&out), "8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8");
        assert!(Hash::Sha256.hkdf(&[], &[], &[], 255 * 32).is_some());
        assert!(Hash::Sha256.hkdf(&[], &[], &[], 255 * 32 + 1).is_none());
    }
}
