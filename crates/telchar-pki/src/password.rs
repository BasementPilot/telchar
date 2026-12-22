//! Decryption with passwords (RFC 8018, RFC 7292) and the ciphers that keys
//! and enveloped data use.

use crate::der::{self, Reader, Value};
use crate::{Error, Result, oid};
use telchar_crypto::{Aes, Hash, des::TripleDes, rc2::Rc2, rc4::rc4};

/// Iterations of hostile files could block the program for hours.
const MAX_ITERATIONS: u64 = 10_000_000;

fn unsupported(what: &str, name: &str) -> Error {
    Error::Unsupported(format!("{what} {name}"))
}

/// A cipher with its initialization vector.
#[derive(Debug, Clone)]
pub(crate) enum Cipher {
    /// AES in CBC mode with a key of this many bytes.
    Aes(usize, [u8; 16]),
    /// DES or triple DES in CBC mode with a key of this many bytes.
    Des(usize, [u8; 8]),
    /// RC2 in CBC mode with this many effective bits.
    Rc2(usize, [u8; 8]),
    Rc4,
}

impl Cipher {
    /// Reads the AlgorithmIdentifier of a cipher (RFC 3565, RFC 3370).
    pub(crate) fn parse(value: &Value<'_>) -> Result<Self> {
        fn vector<const N: usize>(reader: &mut Reader<'_>) -> Result<[u8; N]> {
            let bytes = reader.octets()?;
            bytes.try_into().map_err(|_| Error::Malformed("initialization vector of a cipher".into()))
        }
        let mut reader = value.reader();
        let name = reader.oid()?;
        match name.as_str() {
            oid::AES128_CBC => Ok(Self::Aes(16, vector(&mut reader)?)),
            oid::AES192_CBC => Ok(Self::Aes(24, vector(&mut reader)?)),
            oid::AES256_CBC => Ok(Self::Aes(32, vector(&mut reader)?)),
            oid::DES_EDE3_CBC => Ok(Self::Des(24, vector(&mut reader)?)),
            oid::DES_CBC => Ok(Self::Des(8, vector(&mut reader)?)),
            oid::RC2_CBC => {
                let mut parameters = reader.sequence()?;
                // RFC 2268 6: the lengths of short keys have arbitrary numbers.
                let bits = match parameters.optional(der::INTEGER)? {
                    None => 32,
                    Some(value) => match Reader::new(value.encoded).small()? {
                        160 => 40,
                        120 => 64,
                        58 => 128,
                        bits @ 256..=1024 => bits as usize,
                        other => return Err(unsupported("RC2 parameter version", &other.to_string())),
                    },
                };
                Ok(Self::Rc2(bits, vector(&mut parameters)?))
            }
            oid::RC4 => Ok(Self::Rc4),
            _ => Err(unsupported("cipher", &name)),
        }
    }

    /// The length of the key in bytes, if the cipher determines it.
    fn key_size(&self) -> Option<usize> {
        match self {
            Self::Aes(size, _) | Self::Des(size, _) => Some(*size),
            Self::Rc2(..) | Self::Rc4 => None,
        }
    }

    /// `None` if the key has the wrong length or the padding is wrong.
    pub(crate) fn decrypt(&self, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
        if self.key_size().is_some_and(|size| size != key.len()) {
            return None;
        }
        match self {
            Self::Aes(_, iv) => Aes::new(key)?.decrypt_cbc_padded(iv, data),
            Self::Des(_, iv) => TripleDes::new(key)?.decrypt_cbc_padded(iv, data),
            Self::Rc2(bits, iv) => Rc2::new(key, *bits)?.decrypt_cbc_padded(iv, data),
            Self::Rc4 => (1..=256).contains(&key.len()).then(|| rc4(key, data)),
        }
    }
}

/// PBKDF2 (RFC 8018 5.2).
fn pbkdf2(hash: Hash, password: &[u8], salt: &[u8], iterations: u64, length: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for block in 1u32.. {
        let mut u = hash.hmac(password, &[salt, &block.to_be_bytes()]);
        let mut t = u.clone();
        for _ in 1..iterations {
            u = hash.hmac(password, &[&u]);
            t.iter_mut().zip(&u).for_each(|(a, b)| *a ^= b);
        }
        out.extend_from_slice(&t);
        if out.len() >= length {
            break;
        }
    }
    out.truncate(length);
    out
}

/// What the key derivation of RFC 7292 B.3 creates.
#[derive(Clone, Copy)]
pub(crate) enum Use {
    Key = 1,
    Vector = 2,
    Mac = 3,
}

/// The encodings of a password for RFC 7292: UTF-16 with a final zero. An
/// empty password may also be no bytes at all.
pub(crate) fn wide(password: &str) -> Vec<Vec<u8>> {
    let mut out = vec![password.encode_utf16().chain([0]).flat_map(u16::to_be_bytes).collect()];
    if password.is_empty() {
        out.push(Vec::new());
    }
    out
}

/// The key derivation of RFC 7292 B.2.
pub(crate) fn derive(hash: Hash, password: &[u8], (salt, count): (&[u8], u64), purpose: Use, length: usize) -> Vec<u8> {
    let block = hash.block();
    let stretch =
        |data: &[u8]| -> Vec<u8> { data.iter().copied().cycle().take(data.len().div_ceil(block) * block).collect() };
    let mut input = [stretch(salt), stretch(password)].concat();
    let diversifier = vec![purpose as u8; block];
    let mut out = Vec::new();
    while out.len() < length {
        let mut a = hash.digest_parts(&[&diversifier, &input]);
        for _ in 1..count {
            a = hash.digest(&a);
        }
        // Each block of the input plus the stretched digest plus 1.
        for part in input.chunks_mut(block) {
            let mut carry = 1;
            for (i, byte) in part.iter_mut().enumerate().rev() {
                carry += u16::from(*byte) + u16::from(a[i % a.len()]);
                *byte = carry as u8;
                carry >>= 8;
            }
        }
        out.extend_from_slice(&a);
    }
    out.truncate(length);
    out
}

pub(crate) fn iterations(reader: &mut Reader<'_>) -> Result<u64> {
    let count = reader.small()?;
    if (1..=MAX_ITERATIONS).contains(&count) { Ok(count) } else { Err(unsupported("iteration count", "of a key")) }
}

/// Decrypts data with a key derived from a password as `algorithm`, an
/// AlgorithmIdentifier, says: PBES2 or the schemes of PKCS #12. The result
/// is the encoding of one ASN.1 value.
pub(crate) fn decrypt(algorithm: &Value<'_>, data: &[u8], password: &str) -> Result<Vec<u8>> {
    let wrong = || Error::Key("wrong password for the key".into());
    let valid = |plain: &Vec<u8>| der::from_ber(plain).is_ok();
    let mut reader = algorithm.reader();
    let name = reader.oid()?;
    if name == oid::PBES2 {
        let mut parameters = reader.sequence()?;
        let mut derivation = parameters.sequence()?;
        let cipher = Cipher::parse(&parameters.expect(der::SEQUENCE)?)?;
        let function = derivation.oid()?;
        if function != oid::PBKDF2 {
            return Err(unsupported("key derivation", &function));
        }
        let mut derivation = derivation.sequence()?;
        let salt = derivation.octets()?;
        let count = iterations(&mut derivation)?;
        let length = derivation.optional(der::INTEGER)?.map(|v| Reader::new(v.encoded).small()).transpose()?;
        let hash = match derivation.optional(der::SEQUENCE)? {
            None => Hash::Sha1,
            Some(value) => match value.reader().oid()?.as_str() {
                oid::HMAC_SHA1 => Hash::Sha1,
                oid::HMAC_SHA256 => Hash::Sha256,
                oid::HMAC_SHA384 => Hash::Sha384,
                oid::HMAC_SHA512 => Hash::Sha512,
                other => return Err(unsupported("key derivation with", other)),
            },
        };
        let length = match (cipher.key_size(), length) {
            (Some(size), _) => size,
            (None, Some(length @ 1..=128)) => length as usize,
            _ => return Err(Error::Malformed("the length of a derived key is missing".into())),
        };
        let key = pbkdf2(hash, password.as_bytes(), salt, count, length);
        return cipher.decrypt(&key, data).filter(valid).ok_or_else(wrong);
    }
    // RFC 7292 C
    let (size, two_keys) = match name.as_str() {
        oid::PKCS12_3DES => (24, false),
        oid::PKCS12_2DES => (16, true),
        oid::PKCS12_RC4_128 | oid::PKCS12_RC2_128 => (16, false),
        oid::PKCS12_RC4_40 | oid::PKCS12_RC2_40 => (5, false),
        _ => return Err(unsupported("encryption scheme", &name)),
    };
    let mut parameters = reader.sequence()?;
    let salt = (parameters.octets()?, iterations(&mut parameters)?);
    for password in wide(password) {
        let derive = |purpose, length| derive(Hash::Sha1, &password, salt, purpose, length);
        let mut key = derive(Use::Key, size);
        let iv: [u8; 8] = derive(Use::Vector, 8).try_into().map_err(|_| wrong())?;
        let cipher = match name.as_str() {
            oid::PKCS12_RC4_128 | oid::PKCS12_RC4_40 => Cipher::Rc4,
            oid::PKCS12_RC2_128 | oid::PKCS12_RC2_40 => Cipher::Rc2(8 * size, iv),
            _ => Cipher::Des(24, iv),
        };
        if two_keys {
            key.extend_from_within(..8);
        }
        if let Some(plain) = cipher.decrypt(&key, data).filter(valid) {
            return Ok(plain);
        }
    }
    Err(wrong())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7914 11 (PBKDF2 with HMAC-SHA-256).
    #[test]
    fn pbkdf2_vector() {
        let out = pbkdf2(Hash::Sha256, b"passwd", b"salt", 1, 64);
        assert_eq!(out[..8], [0x55, 0xac, 0x04, 0x6e, 0x56, 0xe3, 0x08, 0x9f]);
        assert_eq!(out[60..], [0xd3, 0xa1, 0x97, 0x83]);
    }

    /// The blocks of SHA-3 have other lengths than those of SHA-2 (values of
    /// OpenSSL).
    #[test]
    fn pkcs12_derivation_with_sha3() {
        let salt = [0x0A, 0x58, 0xCF, 0x64, 0x53, 0x0D, 0x82, 0x3F];
        let cases = [
            (Hash::Sha3_256, [0xDE, 0x5B, 0xF5, 0x79], [0xD1, 0xD4, 0x07, 0xB8]),
            (Hash::Sha3_384, [0x22, 0x56, 0x27, 0x6F], [0xFA, 0x55, 0xF5, 0x33]),
            (Hash::Sha3_512, [0x13, 0x46, 0x6B, 0xBC], [0x11, 0x53, 0x7B, 0x73]),
        ];
        for (hash, start, end) in cases {
            let out = derive(hash, &wide("smeg")[0], (&salt, 3), Use::Mac, 40);
            assert_eq!((&out[..4], &out[36..]), (&start[..], &end[..]), "{hash:?}");
        }
    }
}
