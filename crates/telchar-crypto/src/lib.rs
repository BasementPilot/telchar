//! Cryptographic primitives that ISO 32000-2 7.6 and 12.8 and ISO/TS 32001
//! to 32004 need, written in safe Rust without dependencies.
//!
//! - [`sha2`]: SHA-256, SHA-384, SHA-512 (FIPS 180-4)
//! - [`aes`]: AES (FIPS 197) with CBC mode (NIST SP 800-38A) and padding
//! - [`gcm`]: the GCM mode of AES (NIST SP 800-38D)
//! - [`md5`], [`rc4`]: for files of earlier PDF versions only; both are broken
//! - [`hash`]: the hash functions of signatures including SHA-3, HMAC, HKDF
//! - [`rsa`], [`ecdsa`], [`eddsa`]: signatures
//! - [`des`], [`rc2`]: decryption for old key files only
//! - [`random`]: random bytes from the operating system
//! - [`saslprep`]: password preparation (RFC 4013)
//!
//! The implementations are tested with the published vectors. They are not
//! hardened against local side channels: AES uses lookup tables, so its
//! timing depends on the key and data. Signing avoids branches on secrets and
//! blinds RSA, but the compiler does not guarantee constant time. Key
//! material is not wiped from memory. Do not use this crate to build a network service that encrypts
//! for untrusted parties.
#![forbid(unsafe_code)]

pub mod aes;
mod curve_constants;
pub mod des;
pub mod ecdsa;
pub mod eddsa;
pub mod gcm;
pub mod hash;
pub mod md5;
mod modular;
pub mod random;
pub mod rc2;
pub mod rc4;
pub mod rsa;
pub mod saslprep;
pub mod sha2;
mod sha2_constants;
mod sha3;
mod stringprep_tables;

pub use aes::Aes;
pub use hash::{Hash, Hasher};
pub use random::{EntropyUnavailable, Random};

/// Compares two byte strings without stopping at the first difference.
#[must_use]
pub fn equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
pub(crate) fn unhex(s: &str) -> Vec<u8> {
    let digits: Vec<u8> = s.chars().filter_map(|c| c.to_digit(16)).map(|d| d as u8).collect();
    digits.chunks(2).map(|p| (p[0] << 4) | p[1]).collect()
}

#[cfg(test)]
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
