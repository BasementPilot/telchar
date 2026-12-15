//! The PDF MAC token of ISO/TS 32004 clause 6: an AuthenticatedData object
//! (RFC 5652 9) whose key is wrapped with a key derived from the file
//! encryption key.

use crate::der::{self, Reader};
use crate::{Error, Result, key, oid};
use telchar_crypto::{Aes, Hash, Random, aes, equal};

/// The digests that a token authenticates (6.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Integrity {
    /// Digest of the bytes that the `ByteRange` covers.
    pub data: Vec<u8>,
    /// Digest of the signature value, if the token belongs to a signature.
    pub signature: Option<Vec<u8>>,
}

/// The key that wraps the MAC key (6.4).
fn wrapping_key(file_key: &[u8], salt: &[u8]) -> Result<Aes> {
    let key = Hash::Sha256.hkdf(salt, file_key, b"PDFMAC", 32);
    key.and_then(|key| Aes::new(&key)).ok_or_else(|| Error::Key("MAC key derivation".into()))
}

/// The parts of CMSAlgorithmProtection (RFC 6211) for a MAC: digestAlgorithm
/// and `[2]` macAlgorithm.
fn protection(hash: &[u8], mac: &[u8]) -> Vec<u8> {
    der::sequence(&[hash, &der::encode(der::context(2), &[mac])])
}

fn attribute(name: &str, value: &[u8]) -> Vec<u8> {
    der::sequence(&[&der::oid(name), &der::encode(der::SET, &[value])])
}

/// Creates a token.
///
/// `file_key` is the file encryption key, `salt` the value of `KDFSalt` and
/// `hash` the function that the digests in `integrity` were computed with.
/// All tokens for the same hash function and kind of location have the same
/// length.
pub fn create(file_key: &[u8], salt: &[u8], hash: Hash, integrity: &Integrity, random: &mut Random) -> Result<Vec<u8>> {
    if matches!(hash, Hash::Sha1 | Hash::Shake256) {
        return Err(Error::Key("this hash function is not allowed for a PDF MAC (ISO/TS 32004 Table 8)".into()));
    }
    let signature = integrity.signature.as_ref().map(|d| der::encode(der::implicit(0), &[d]));
    let content =
        der::sequence(&[&der::small(0), &der::octets(&integrity.data), signature.as_deref().unwrap_or_default()]);
    let mac_key = random.bytes::<32>();
    let wrapped = aes::wrap_key(&wrapping_key(file_key, salt)?, &mac_key)
        .ok_or_else(|| Error::Key("MAC key cannot be wrapped".into()))?;
    let recipient = [
        der::small(0),
        der::encode(der::context(0), &[&der::oid(oid::MAC_KDF)]),
        der::sequence(&[&der::oid(oid::AES256_WRAP)]),
        der::octets(&wrapped),
    ]
    .concat();
    let hash_name = key::encode_hash(hash);
    let mac_name = der::oid(oid::HMAC_SHA256);
    let mut attributes = der::set_of(
        der::SET,
        vec![
            attribute(oid::CONTENT_TYPE, &der::oid(oid::MAC_INTEGRITY_INFO)),
            attribute(oid::MESSAGE_DIGEST, &der::octets(&hash.digest(&content))),
            attribute(oid::ALGORITHM_PROTECTION, &protection(&hash_name, &mac_name)),
        ],
    );
    let mac = Hash::Sha256.hmac(&mac_key, &[&attributes]);
    attributes[0] = der::context(2);
    let token = der::sequence(&[
        &der::small(0),
        &der::encode(der::SET, &[&der::encode(der::context(3), &[&recipient])]),
        &der::sequence(&[&mac_name]),
        &der::encode(der::context(1), &[&der::oid(key::hash_oid(hash))]),
        &der::sequence(&[&der::oid(oid::MAC_INTEGRITY_INFO), &der::encode(der::context(0), &[&der::octets(&content)])]),
        &attributes,
        &der::octets(&mac),
    ]);
    Ok(der::sequence(&[&der::oid(oid::AUTHENTICATED_DATA), &der::encode(der::context(0), &[&token])]))
}

/// Why a token is not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Invalid {
    /// The token has a wrong structure or uses unsupported algorithms.
    Token(Error),
    /// The token was not made with the key of this file, or was changed.
    Mac,
    /// The covered data was changed.
    Data,
    /// The covered signature was changed.
    Signature,
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Token(e) => e.fmt(f),
            Self::Mac => f.write_str("the MAC was not created with the key of this file"),
            Self::Data => f.write_str("the data was changed after the MAC was created"),
            Self::Signature => f.write_str("the signature was changed after the MAC was created"),
        }
    }
}

impl From<Error> for Invalid {
    fn from(e: Error) -> Self {
        Self::Token(e)
    }
}

/// Checks a token (Annex B.3). `digests` computes the actual digests of the
/// covered data and signature with the hash function of the token.
pub fn verify(
    token: &[u8],
    file_key: &[u8],
    salt: &[u8],
    digests: impl FnOnce(Hash) -> Integrity,
) -> std::result::Result<(), Invalid> {
    let malformed = |m: &str| Invalid::Token(Error::Malformed(format!("MAC token: {m}")));
    let unsupported = |m: &str| Invalid::Token(Error::Unsupported(format!("MAC token: {m}")));
    let mut info = der::open(token)?;
    if info.oid()? != oid::AUTHENTICATED_DATA {
        return Err(malformed("wrong content type"));
    }
    let mut fields = info.expect(der::context(0))?.reader().sequence()?;
    if fields.small()? != 0 {
        return Err(unsupported("version"));
    }
    let recipients = fields.expect(der::SET)?.reader().values()?;
    let [recipient] = recipients[..] else { return Err(malformed("not exactly one recipient")) };
    let mac_algorithm = fields.expect(der::SEQUENCE)?;
    let hash_name = fields.expect(der::context(1))?;
    let mut encapsulated = fields.sequence()?;
    let attributes = fields.expect(der::context(2))?;
    let mac = fields.octets()?;
    // Unauthenticated attributes are forbidden (6.3.7).
    fields.finish()?;

    if recipient.tag != der::context(3) {
        return Err(unsupported("kind of recipient"));
    }
    let mut recipient = recipient.reader();
    recipient.small()?;
    if recipient.expect(der::context(0))?.reader().oid()? != oid::MAC_KDF {
        return Err(unsupported("key derivation"));
    }
    if recipient.sequence()?.oid()? != oid::AES256_WRAP {
        return Err(unsupported("key wrapping"));
    }
    if mac_algorithm.reader().oid()? != oid::HMAC_SHA256 {
        return Err(unsupported("MAC algorithm"));
    }
    let hash = key::parse_hash(&hash_name)?;
    let mac_key = aes::unwrap_key(&wrapping_key(file_key, salt)?, recipient.octets()?).ok_or(Invalid::Mac)?;
    let signed = der::encode(der::SET, &[attributes.content]);
    if !equal(&Hash::Sha256.hmac(&mac_key, &[&signed]), mac) {
        return Err(Invalid::Mac);
    }

    if encapsulated.oid()? != oid::MAC_INTEGRITY_INFO {
        return Err(malformed("wrong type of the authenticated content"));
    }
    let content = encapsulated.expect(der::context(0))?.reader().octets()?;
    let single = |name: &str| -> std::result::Result<Option<&[u8]>, Invalid> {
        let mut found = None;
        for value in attributes.reader().values()? {
            let mut reader = value.reader();
            if reader.oid()? == name {
                let values = reader.expect(der::SET)?.reader().values()?;
                let ([value], None) = (&values[..], found) else {
                    return Err(malformed("attribute with several values"));
                };
                found = Some(value.encoded);
            }
        }
        Ok(found)
    };
    if single(oid::CONTENT_TYPE)? != Some(&der::oid(oid::MAC_INTEGRITY_INFO))
        || single(oid::MESSAGE_DIGEST)? != Some(&der::octets(&hash.digest(content)))
    {
        return Err(malformed("the attributes do not describe the content"));
    }
    let hash_algorithm = der::sequence(&[hash_name.content]);
    if single(oid::ALGORITHM_PROTECTION)?.is_some_and(|v| v != protection(&hash_algorithm, mac_algorithm.content)) {
        return Err(malformed("the attributes name another algorithm"));
    }

    let mut integrity: Reader<'_> = der::open(content)?;
    if integrity.small()? != 0 {
        return Err(unsupported("version of the integrity information"));
    }
    let data = integrity.octets()?;
    let signature = integrity.optional(der::implicit(0))?.map(|v| v.content);
    let actual = digests(hash);
    if data != actual.data {
        return Err(Invalid::Data);
    }
    if signature != actual.signature.as_deref() {
        return Err(Invalid::Signature);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];
    const SALT: [u8; 32] = [9; 32];

    fn integrity(hash: Hash, signature: Option<&[u8]>) -> Integrity {
        Integrity { data: hash.digest(b"data"), signature: signature.map(|s| hash.digest(s)) }
    }

    #[test]
    fn round_trip() {
        let mut random = Random::from_seed(b"mac");
        for hash in [Hash::Sha256, Hash::Sha384, Hash::Sha512, Hash::Sha3_256, Hash::Sha3_384, Hash::Sha3_512] {
            for signature in [None, Some(&b"signature"[..])] {
                let token = create(&KEY, &SALT, hash, &integrity(hash, signature), &mut random).unwrap();
                assert_eq!(verify(&token, &KEY, &SALT, |h| integrity(h, signature)), Ok(()));
                let other = create(&KEY, &SALT, hash, &integrity(hash, signature), &mut random).unwrap();
                assert!(token != other && token.len() == other.len());
                assert_eq!(verify(&token, &[8; 32], &SALT, |h| integrity(h, signature)), Err(Invalid::Mac));
                assert_eq!(verify(&token, &KEY, &[8; 32], |h| integrity(h, signature)), Err(Invalid::Mac));
                assert_eq!(verify(&token, &KEY, &SALT, |h| integrity(h, Some(b"x"))), Err(Invalid::Signature));
                let changed = |h: Hash| Integrity { data: h.digest(b"x"), ..integrity(h, signature) };
                assert_eq!(verify(&token, &KEY, &SALT, changed), Err(Invalid::Data));
            }
        }
        assert!(create(&KEY, &SALT, Hash::Sha1, &integrity(Hash::Sha1, None), &mut random).is_err());
    }

    /// Every change is noticed.
    #[test]
    fn changed_tokens() {
        let token =
            create(&KEY, &SALT, Hash::Sha256, &integrity(Hash::Sha256, None), &mut Random::from_seed(b"mac")).unwrap();
        for i in 0..token.len() {
            let mut bad = token.clone();
            bad[i] ^= 1;
            let result = verify(&bad, &KEY, &SALT, |h| integrity(h, None));
            // RFC 5652 does not give the version of the recipient a meaning
            // that must be checked.
            assert!(result.is_err() || bad[i - 2..=i] == [2, 1, 1], "byte {i}");
            assert!(verify(&token[..i], &KEY, &SALT, |h| integrity(h, None)).is_err());
        }
    }
}
