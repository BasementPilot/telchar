//! Cryptographic primitives that ISO 32000-2 7.6 and ISO/TS 32003 need,
//! written in safe Rust without dependencies.
//!
//! - [`sha2`]: SHA-256, SHA-384, SHA-512 (FIPS 180-4)
//! - [`aes`]: AES (FIPS 197) with CBC mode (NIST SP 800-38A) and padding
//! - [`gcm`]: the GCM mode of AES (NIST SP 800-38D)
//! - [`md5`], [`rc4`]: for files of earlier PDF versions only; both are broken
//! - [`random`]: random bytes from the operating system
//! - [`saslprep`]: password preparation (RFC 4013)
//!
//! The implementations are tested with the published vectors. They are not
//! hardened against local side channels: AES uses lookup tables, so its
//! timing depends on the key and data, and key material is not wiped from
//! memory. Do not use this crate to build a network service that encrypts
//! for untrusted parties.
#![forbid(unsafe_code)]

pub mod aes;
pub mod gcm;
pub mod md5;
pub mod random;
pub mod rc4;
pub mod saslprep;
pub mod sha2;
mod sha2_constants;
mod stringprep_tables;

pub use aes::Aes;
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
