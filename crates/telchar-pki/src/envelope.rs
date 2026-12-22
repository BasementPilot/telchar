//! Data that only the holders of certain private keys can read: the
//! EnvelopedData of CMS (RFC 5652 6) with RSA (RFC 3370, RFC 4055) or
//! elliptic curves (RFC 5753).

use crate::der::{self, Value};
use crate::names::same_name;
use crate::password::Cipher;
use crate::pkcs12::KeyStore;
use crate::{Certificate, Error, PrivateKey, PublicKey, Result, key, oid};
pub use telchar_crypto::rsa::EncryptionPadding;
use telchar_crypto::{Aes, Hash, Random, aes, ecdsa};

/// Somebody who can decrypt data encrypted for their certificate.
///
/// [`KeyRecipient`] uses a [`PrivateKey`]. Implement this trait for keys in
/// smart cards or hardware security modules.
pub trait Recipient {
    /// The certificate that the data was encrypted for.
    fn certificate(&self) -> &Certificate;

    /// Decrypts a short message with an RSA key.
    fn decrypt(&mut self, padding: EncryptionPadding, encrypted: &[u8]) -> Result<Vec<u8>>;

    /// The secret that a key on an elliptic curve shares with another one:
    /// the x coordinate of the common point.
    fn agree(&mut self, other: &ecdsa::PublicKey) -> Result<Vec<u8>>;
}

/// A recipient with a private key in memory.
#[derive(Debug, Clone)]
pub struct KeyRecipient {
    key: PrivateKey,
    certificate: Certificate,
    random: Random,
}

impl KeyRecipient {
    /// A recipient; `random` supplies the blinding of RSA. The key must
    /// belong to the certificate.
    pub fn new(key: PrivateKey, certificate: Certificate, random: Random) -> Result<Self> {
        if certificate.public_key()? != &key.public_key()? {
            return Err(Error::Key("the private key does not belong to the certificate".into()));
        }
        Ok(Self { key, certificate, random })
    }

    /// A recipient from PEM texts: the private key, and the certificates, of
    /// which the first one belongs to the key.
    pub fn from_pem(key: &str, certificate: &str, random: Random) -> Result<Self> {
        let certificate = Certificate::from_pem(certificate)?.into_iter().next();
        let certificate = certificate.ok_or_else(|| Error::Malformed("no certificate in the PEM text".into()))?;
        Self::new(PrivateKey::from_pem(key)?, certificate, random)
    }

    /// A recipient from a PKCS #12 file.
    pub fn from_pkcs12(file: &[u8], password: &str, random: Random) -> Result<Self> {
        let (key, certificate, _) = KeyStore::from_der(file, password)?.identity()?;
        Self::new(key, certificate, random)
    }
}

impl Recipient for KeyRecipient {
    fn certificate(&self) -> &Certificate {
        &self.certificate
    }

    fn decrypt(&mut self, padding: EncryptionPadding, encrypted: &[u8]) -> Result<Vec<u8>> {
        let plain = match &self.key {
            PrivateKey::Rsa(key) => key.decrypt(padding, encrypted, &mut self.random),
            _ => None,
        };
        plain.ok_or_else(|| Error::Key("the data cannot be decrypted with this key".into()))
    }

    fn agree(&mut self, other: &ecdsa::PublicKey) -> Result<Vec<u8>> {
        let secret = match &self.key {
            PrivateKey::Ec(key) => key.agree(other),
            _ => None,
        };
        secret.ok_or_else(|| Error::Key("the keys belong to different curves".into()))
    }
}

/// The key derivation of ANSI X9.63 with the ECC-CMS-SharedInfo of RFC 5753
/// 7.2. `wrap` is the AlgorithmIdentifier of the key wrapping algorithm.
fn derive(hash: Hash, secret: &[u8], wrap: &[u8], user: Option<&[u8]>, length: usize) -> Vec<u8> {
    let user = user.map(|u| der::encode(der::context(0), &[&der::octets(u)])).unwrap_or_default();
    let bits = (8 * length as u32).to_be_bytes();
    let shared = der::sequence(&[wrap, &user, &der::encode(der::context(2), &[&der::octets(&bits)])]);
    let mut out = Vec::new();
    for counter in 1u32.. {
        if out.len() >= length {
            break;
        }
        out.extend(hash.digest_parts(&[secret, &counter.to_be_bytes(), &shared]));
    }
    out.truncate(length);
    out
}

/// The hash function for new agreements on keys, of the strength of the curve.
fn agreement(curve: ecdsa::Curve) -> (Hash, &'static str) {
    match curve.size() {
        32 => (Hash::Sha256, oid::ECDH_SHA256),
        48 => (Hash::Sha384, oid::ECDH_SHA384),
        _ => (Hash::Sha512, oid::ECDH_SHA512),
    }
}

/// The AlgorithmIdentifier of RSA encryption.
fn encode_padding(padding: EncryptionPadding) -> Vec<u8> {
    match padding {
        EncryptionPadding::Pkcs1 => der::sequence(&[&der::oid(oid::RSA), &der::NULL]),
        EncryptionPadding::Oaep(hash, mask) => {
            // RSAES-OAEP-params, whose defaults are SHA-1.
            let digest = match hash {
                Hash::Sha1 => Vec::new(),
                _ => der::encode(der::context(0), &[&key::encode_hash(hash)]),
            };
            let mask = match mask {
                Hash::Sha1 => Vec::new(),
                _ => der::encode(der::context(1), &[&der::sequence(&[&der::oid(oid::MGF1), &key::encode_hash(mask)])]),
            };
            der::sequence(&[&der::oid(oid::RSA_OAEP), &der::sequence(&[&digest, &mask])])
        }
    }
}

fn parse_padding(algorithm: &Value<'_>) -> Result<EncryptionPadding> {
    let mut reader = algorithm.reader();
    let name = reader.oid()?;
    match name.as_str() {
        oid::RSA => Ok(EncryptionPadding::Pkcs1),
        oid::RSA_OAEP => {
            let (mut hash, mut mask) = (Hash::Sha1, Hash::Sha1);
            if !reader.is_empty() {
                let mut parameters = reader.sequence()?;
                if let Some(value) = parameters.optional(der::context(0))? {
                    hash = key::parse_hash(&value.reader().next()?)?;
                }
                if let Some(value) = parameters.optional(der::context(1))? {
                    let mut function = value.reader().sequence()?;
                    let name = function.oid()?;
                    if name != oid::MGF1 {
                        return Err(Error::Unsupported(format!("mask function {name}")));
                    }
                    mask = key::parse_hash(&function.next()?)?;
                }
                // The label may be written although it is empty (RFC 4055 4.1).
                let default = der::sequence(&[&der::oid(oid::P_SPECIFIED), &der::octets(&[])]);
                let label = parameters.optional(der::context(2))?;
                if label.is_some_and(|value| value.content != default) || !parameters.is_empty() {
                    return Err(Error::Unsupported("RSA encryption with a label".into()));
                }
            }
            Ok(EncryptionPadding::Oaep(hash, mask))
        }
        _ => Err(Error::Unsupported(format!("encryption {name} of a key"))),
    }
}

/// Whether the key usage of `certificate` permits encryption for it (RFC
/// 5280 4.2.1.3).
#[must_use]
pub fn can_receive(certificate: &Certificate) -> bool {
    match certificate.public_key() {
        Ok(PublicKey::Rsa(_)) => certificate.key_usage().is_none_or(|u| u.key_encipherment()),
        Ok(PublicKey::Ec(_)) => certificate.key_usage().is_none_or(|u| u.key_agreement()),
        _ => false,
    }
}

/// Encrypts `content` with AES-256-CBC for the holders of `certificates`.
///
/// RSA keys use `padding`. Keys on elliptic curves use an ephemeral key and
/// AES-256 key wrapping. Whether the certificates are trusted and valid is
/// not checked, but their key usage is.
pub fn encrypt(
    content: &[u8],
    certificates: &[Certificate],
    padding: EncryptionPadding,
    random: &mut Random,
) -> Result<Vec<u8>> {
    if certificates.is_empty() {
        return Err(Error::Key("encryption needs at least one certificate".into()));
    }
    let content_key = random.bytes::<32>();
    let mut recipients = Vec::new();
    let mut version = 0;
    for certificate in certificates {
        let name = certificate.common_name();
        if !can_receive(certificate) {
            return Err(Error::Key(format!("the certificate of {name} is not meant for encryption")));
        }
        let identifier = der::sequence(&[certificate.issuer(), &der::encode(der::INTEGER, &[certificate.serial()])]);
        let failed = || Error::Key(format!("the key of {name} cannot be used for encryption"));
        recipients.push(match certificate.public_key()? {
            PublicKey::Rsa(key) => {
                let encrypted = key.encrypt(padding, &content_key, random).ok_or_else(failed)?;
                der::sequence(&[&der::small(0), &identifier, &encode_padding(padding), &der::octets(&encrypted)])
            }
            PublicKey::Ec(key) => {
                version = 2;
                let ephemeral = ecdsa::PrivateKey::generate(key.curve(), random).ok_or_else(failed)?;
                let (hash, scheme) = agreement(key.curve());
                let wrap = der::sequence(&[&der::oid(oid::AES256_WRAP)]);
                let secret = ephemeral.agree(key).ok_or_else(failed)?;
                let wrapped = Aes::new(&derive(hash, &secret, &wrap, None, 32));
                let wrapped = wrapped.and_then(|key| aes::wrap_key(&key, &content_key)).ok_or_else(failed)?;
                let point = ephemeral.public_key().ok_or_else(failed)?.to_bytes();
                // The parameters may be absent (RFC 5753 3.1.1), but some
                // programs need them.
                let curve = key::CURVES.iter().find(|(curve, _)| *curve == key.curve()).map(|(_, name)| der::oid(name));
                let algorithm = [der::oid(oid::EC_PUBLIC_KEY), curve.unwrap_or_default()].concat();
                let originator = der::encode(
                    der::context(1),
                    &[&der::sequence(&[&algorithm]), &der::encode(der::BIT_STRING, &[&[0], &point])],
                );
                let keys = der::sequence(&[&der::sequence(&[&identifier, &der::octets(&wrapped)])]);
                der::encode(
                    der::context(1),
                    &[
                        &der::small(3),
                        &der::encode(der::context(0), &[&originator]),
                        &der::sequence(&[&der::oid(scheme), &wrap]),
                        &keys,
                    ],
                )
            }
            PublicKey::Edwards(..) => return Err(failed()),
        });
    }
    let iv = random.bytes::<16>();
    let encrypted = Aes::new(&content_key).map(|aes| aes.encrypt_cbc_padded(&iv, content)).unwrap_or_default();
    let data = der::sequence(&[
        &der::small(version),
        &der::set_of(der::SET, recipients),
        &der::sequence(&[
            &der::oid(oid::DATA),
            &der::sequence(&[&der::oid(oid::AES256_CBC), &der::octets(&iv)]),
            &der::encode(der::implicit(0), &[&encrypted]),
        ]),
    ]);
    Ok(der::sequence(&[&der::oid(oid::ENVELOPED_DATA), &der::encode(der::context(0), &[&data])]))
}

/// Whether a RecipientIdentifier, or the form of it in KeyAgreeRecipientInfo,
/// names this certificate.
fn names(identifier: &Value<'_>, certificate: &Certificate) -> Result<bool> {
    let key = match identifier.tag {
        der::SEQUENCE => {
            let mut reader = identifier.reader();
            let issuer = reader.expect(der::SEQUENCE)?.encoded;
            return Ok(reader.integer()? == certificate.serial() && same_name(issuer, certificate.issuer()));
        }
        // SubjectKeyIdentifier, or RecipientKeyIdentifier with one.
        0x80 => identifier.content,
        0xa0 => identifier.reader().octets()?,
        _ => return Err(Error::Malformed("recipient identifier".into())),
    };
    Ok(certificate.subject_key_id() == Some(key))
}

/// The key of the content from a KeyTransRecipientInfo.
fn transported(info: &Value<'_>, recipient: &mut dyn Recipient) -> Result<Option<Vec<u8>>> {
    let mut reader = info.reader();
    reader.small()?;
    if !names(&reader.next()?, recipient.certificate())? {
        return Ok(None);
    }
    let padding = parse_padding(&reader.expect(der::SEQUENCE)?)?;
    recipient.decrypt(padding, reader.octets()?).map(Some)
}

/// The key of the content from a KeyAgreeRecipientInfo.
fn agreed(info: &Value<'_>, recipient: &mut dyn Recipient) -> Result<Option<Vec<u8>>> {
    let mut reader = info.reader();
    reader.small()?;
    let originator = reader.expect(der::context(0))?.reader().next()?;
    let user = reader.optional(der::context(1))?;
    let user = user.map(|v| v.reader().octets()).transpose()?;
    let mut algorithm = reader.sequence()?;
    let mut found = None;
    for value in reader.sequence()?.values()? {
        let mut entry = value.reader();
        if names(&entry.next()?, recipient.certificate())? {
            found = Some(entry.octets()?);
            break;
        }
    }
    let Some(wrapped) = found else { return Ok(None) };
    let scheme = algorithm.oid()?;
    // The curves have the cofactor 1, so the schemes with and without it are
    // the same.
    let hash = match scheme.as_str() {
        oid::ECDH_SHA1 | oid::ECDH_COFACTOR_SHA1 => Hash::Sha1,
        oid::ECDH_SHA256 | oid::ECDH_COFACTOR_SHA256 => Hash::Sha256,
        oid::ECDH_SHA384 | oid::ECDH_COFACTOR_SHA384 => Hash::Sha384,
        oid::ECDH_SHA512 | oid::ECDH_COFACTOR_SHA512 => Hash::Sha512,
        _ => return Err(Error::Unsupported(format!("agreement on a key {scheme}"))),
    };
    let wrap = algorithm.expect(der::SEQUENCE)?;
    let length = match wrap.reader().oid()?.as_str() {
        oid::AES128_WRAP => 16,
        oid::AES192_WRAP => 24,
        oid::AES256_WRAP => 32,
        other => return Err(Error::Unsupported(format!("key wrapping {other}"))),
    };
    if originator.tag != der::context(1) {
        return Err(Error::Unsupported("agreement with a permanent key of the sender".into()));
    }
    let Ok(PublicKey::Ec(own)) = recipient.certificate().public_key() else {
        return Err(Error::Malformed("agreement on a key for another kind of key".into()));
    };
    // The sender's key is on the curve of the recipient (RFC 5753 3.1.1).
    let curve = own.curve();
    let mut fields = originator.reader();
    fields.expect(der::SEQUENCE)?;
    let other = ecdsa::PublicKey::from_bytes(curve, fields.next()?.bit_string()?)
        .ok_or_else(|| Error::Malformed("key of the sender".into()))?;
    let secret = recipient.agree(&other)?;
    Aes::new(&derive(hash, &secret, wrap.encoded, user, length))
        .and_then(|key| aes::unwrap_key(&key, wrapped))
        .map(Some)
        .ok_or_else(|| Error::Key("the data cannot be decrypted with this key".into()))
}

/// Decrypts a ContentInfo with EnvelopedData. `None` if it is not encrypted
/// for this recipient. Data after it is ignored.
pub fn decrypt(bytes: &[u8], recipient: &mut dyn Recipient) -> Result<Option<Vec<u8>>> {
    let (bytes, _) = der::from_ber(bytes)?;
    let mut info = der::open(&bytes)?;
    let name = info.oid()?;
    if name != oid::ENVELOPED_DATA {
        return Err(Error::Malformed(format!("expected EnvelopedData, found content type {name}")));
    }
    let mut fields = info.expect(der::context(0))?.reader().sequence()?;
    fields.small()?;
    fields.optional(der::context(0))?;
    let recipients = fields.expect(der::SET)?.reader().values()?;
    let mut content = fields.sequence()?;
    content.expect(der::OID)?;
    let cipher = content.expect(der::SEQUENCE)?;
    let data = der::implicit_octets(&content.next()?, 0)?;
    for info in &recipients {
        let key = match info.tag {
            der::SEQUENCE => transported(info, recipient)?,
            0xa1 => agreed(info, recipient)?,
            // Keys shared in advance, passwords and other kinds.
            _ => None,
        };
        if let Some(key) = key {
            let plain = Cipher::parse(&cipher)?.decrypt(&key, &data);
            return plain.map(Some).ok_or_else(|| Error::Key("the encrypted data is damaged".into()));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x509::tests::{certificate, fixture};

    fn recipient(name: &str) -> KeyRecipient {
        let text = |file: String| String::from_utf8(fixture(&file)).unwrap();
        let key = text(format!("{}.key", name.strip_prefix("to-").unwrap_or(name)));
        KeyRecipient::from_pem(&key, &text(format!("{name}.pem")), Random::from_seed(b"recipient")).unwrap()
    }

    const CONTENT: &[u8] = b"Telchar signs this content.\n";

    /// Encrypted with OpenSSL, some with indefinite lengths.
    #[test]
    fn files_of_openssl() {
        let cases = [
            ("rsa", "to-rsa"),
            ("rsa-ber", "to-rsa"),
            ("oaep", "to-rsa"),
            ("oaep-sha256", "to-rsa"),
            ("key-id", "to-rsa"),
            ("aes128", "to-rsa"),
            ("aes192", "to-rsa"),
            ("3des", "to-rsa"),
            ("des", "to-rsa"),
            ("rc2", "to-rsa"),
            ("rc4", "to-rsa"),
            ("p256", "to-p256"),
            ("p384", "to-p384"),
            ("bp512", "to-bp512"),
            ("several", "to-rsa"),
            ("several", "to-p256"),
        ];
        for (file, name) in cases {
            let bytes = fixture(&format!("{file}.p7m"));
            let plain = decrypt(&bytes, &mut recipient(name)).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!(plain.as_deref(), Some(CONTENT), "{file}");
        }
        assert_eq!(decrypt(&fixture("rsa.p7m"), &mut recipient("to-p256")).unwrap(), None);
        assert!(decrypt(&fixture("openssl-rsa.p7s"), &mut recipient("to-rsa")).is_err());
    }

    /// The empty label is the default and may be written (RFC 4055 4.1).
    #[test]
    fn oaep_with_explicit_empty_label() {
        let parse = |label: &[u8]| {
            let source = der::sequence(&[&der::oid(oid::P_SPECIFIED), &der::octets(label)]);
            let parameters = der::sequence(&[&der::encode(der::context(2), &[&source])]);
            let algorithm = der::sequence(&[&der::oid(oid::RSA_OAEP), &parameters]);
            parse_padding(&der::Reader::new(&algorithm).next().unwrap())
        };
        assert_eq!(parse(b"").unwrap(), EncryptionPadding::Oaep(Hash::Sha1, Hash::Sha1));
        assert!(matches!(parse(b"label"), Err(Error::Unsupported(_))));
    }

    #[test]
    fn round_trips() {
        let mut random = Random::from_seed(b"envelope");
        let names = ["to-rsa", "to-p256", "to-p384", "to-p521", "to-bp256", "to-bp384", "to-bp512"];
        let certificates: Vec<Certificate> = names.iter().map(|n| certificate(n)).collect();
        for padding in [
            EncryptionPadding::Pkcs1,
            EncryptionPadding::Oaep(Hash::Sha1, Hash::Sha1),
            EncryptionPadding::Oaep(Hash::Sha256, Hash::Sha256),
            EncryptionPadding::Oaep(Hash::Sha512, Hash::Sha1),
        ] {
            let message = encrypt(CONTENT, &certificates, padding, &mut random).unwrap();
            for name in names {
                assert_eq!(decrypt(&message, &mut recipient(name)).unwrap().as_deref(), Some(CONTENT), "{name}");
            }
        }
        // The usage of the key does not include encryption.
        for name in ["rsa", "p256", "ed25519"] {
            assert!(!can_receive(&certificate(name)));
            let result = encrypt(CONTENT, &[certificate(name)], EncryptionPadding::Pkcs1, &mut random);
            assert!(matches!(result, Err(Error::Key(_))), "{name}");
        }
        assert!(encrypt(CONTENT, &[], EncryptionPadding::Pkcs1, &mut random).is_err());
    }

    #[test]
    fn damaged_data_does_not_panic() {
        for (file, name) in [("several", "to-p256"), ("rsa-ber", "to-rsa")] {
            let (bytes, mut recipient) = (fixture(&format!("{file}.p7m")), recipient(name));
            for i in (0..bytes.len()).step_by(3) {
                let mut bad = bytes.clone();
                bad[i] ^= 0x41;
                let _ = decrypt(&bad, &mut recipient);
                let _ = decrypt(&bytes[..i], &mut recipient);
            }
        }
    }
}
