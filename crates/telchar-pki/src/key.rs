//! Keys and signature algorithms with their encodings.

use crate::der::{self, Reader, Value};
use crate::{Error, Result, oid};
use telchar_crypto::ecdsa::{self, Curve};
use telchar_crypto::eddsa::{self, EdwardsCurve};
use telchar_crypto::rsa::{self, Padding};
use telchar_crypto::{Aes, Hash, Random};

/// A signature algorithm of ISO 32000-2 Table 260 and ISO/TS 32002.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureAlgorithm {
    /// RSA with the padding of PKCS #1 v1.5.
    RsaPkcs1(Hash),
    /// RSA with PSS, MGF1 on the same hash and a salt of this length.
    RsaPss(Hash, usize),
    /// ECDSA.
    Ecdsa(Hash),
    /// Ed25519.
    Ed25519,
    /// Ed448.
    Ed448,
}

pub(crate) fn hash_oid(hash: Hash) -> &'static str {
    match hash {
        Hash::Sha1 => oid::SHA1,
        Hash::Sha256 => oid::SHA256,
        Hash::Sha384 => oid::SHA384,
        Hash::Sha512 => oid::SHA512,
        Hash::Sha3_256 => oid::SHA3_256,
        Hash::Sha3_384 => oid::SHA3_384,
        Hash::Sha3_512 => oid::SHA3_512,
        Hash::Shake256 => oid::SHAKE256,
    }
}

pub(crate) fn parse_hash(value: &Value<'_>) -> Result<Hash> {
    let name = value.reader().oid()?;
    Hash::ALL
        .into_iter()
        .find(|&h| hash_oid(h) == name)
        .ok_or_else(|| Error::Unsupported(format!("hash algorithm {name}")))
}

/// AlgorithmIdentifier of a hash function, without parameters (RFC 5754 2).
pub(crate) fn encode_hash(hash: Hash) -> Vec<u8> {
    der::sequence(&[&der::oid(hash_oid(hash))])
}

const RSA: [(Hash, &str); 7] = [
    (Hash::Sha1, oid::RSA_SHA1),
    (Hash::Sha256, oid::RSA_SHA256),
    (Hash::Sha384, oid::RSA_SHA384),
    (Hash::Sha512, oid::RSA_SHA512),
    (Hash::Sha3_256, oid::RSA_SHA3_256),
    (Hash::Sha3_384, oid::RSA_SHA3_384),
    (Hash::Sha3_512, oid::RSA_SHA3_512),
];
const ECDSA: [(Hash, &str); 7] = [
    (Hash::Sha1, oid::ECDSA_SHA1),
    (Hash::Sha256, oid::ECDSA_SHA256),
    (Hash::Sha384, oid::ECDSA_SHA384),
    (Hash::Sha512, oid::ECDSA_SHA512),
    (Hash::Sha3_256, oid::ECDSA_SHA3_256),
    (Hash::Sha3_384, oid::ECDSA_SHA3_384),
    (Hash::Sha3_512, oid::ECDSA_SHA3_512),
];

impl SignatureAlgorithm {
    /// The hash function, also for the message digest attribute.
    #[must_use]
    pub fn hash(self) -> Hash {
        match self {
            Self::RsaPkcs1(hash) | Self::RsaPss(hash, _) | Self::Ecdsa(hash) => hash,
            Self::Ed25519 => Hash::Sha512,
            Self::Ed448 => Hash::Shake256,
        }
    }

    /// Reads an AlgorithmIdentifier. CMS may name only the kind of key; the
    /// hash function is then `digest`.
    pub(crate) fn parse(value: &Value<'_>, digest: Option<Hash>) -> Result<Self> {
        let mut reader = value.reader();
        let name = reader.oid()?;
        let unsupported = || Error::Unsupported(format!("signature algorithm {name}"));
        let lookup = |table: &[(Hash, &str)]| table.iter().find(|(_, oid)| *oid == name).map(|(hash, _)| *hash);
        if let Some(hash) = lookup(&RSA) {
            return Ok(Self::RsaPkcs1(hash));
        }
        if let Some(hash) = lookup(&ECDSA) {
            return Ok(Self::Ecdsa(hash));
        }
        match name.as_str() {
            oid::RSA => digest.map(Self::RsaPkcs1).ok_or_else(unsupported),
            oid::EC_PUBLIC_KEY => digest.map(Self::Ecdsa).ok_or_else(unsupported),
            oid::RSA_PSS => Self::parse_pss(reader.sequence()?),
            oid::ED25519 => Ok(Self::Ed25519),
            oid::ED448 => Ok(Self::Ed448),
            _ => Err(unsupported()),
        }
    }

    /// RSASSA-PSS-params (RFC 8017 A.2.3).
    fn parse_pss(mut reader: Reader<'_>) -> Result<Self> {
        let hash = match reader.optional(der::context(0))? {
            Some(v) => parse_hash(&v.reader().next()?)?,
            None => Hash::Sha1,
        };
        let mask = match reader.optional(der::context(1))? {
            Some(v) => {
                let mut inner = v.reader().sequence()?;
                if inner.oid()? != oid::MGF1 {
                    return Err(Error::Unsupported("mask generation function of RSASSA-PSS".into()));
                }
                parse_hash(&inner.next()?)?
            }
            None => Hash::Sha1,
        };
        if mask != hash {
            return Err(Error::Unsupported("RSASSA-PSS with two hash functions".into()));
        }
        let salt = match reader.optional(der::context(2))? {
            Some(v) => usize::try_from(v.reader().small()?).unwrap_or(usize::MAX),
            None => 20,
        };
        if let Some(v) = reader.optional(der::context(3))?
            && v.reader().small()? != 1
        {
            return Err(Error::Unsupported("trailer field of RSASSA-PSS".into()));
        }
        Ok(Self::RsaPss(hash, salt))
    }

    pub(crate) fn encode(self) -> Vec<u8> {
        let find =
            |table: &[(Hash, &'static str)], hash| table.iter().find(|(h, _)| *h == hash).map_or("", |(_, oid)| *oid);
        match self {
            // RFC 8017 A.2.4 requires NULL.
            Self::RsaPkcs1(hash) => der::sequence(&[&der::oid(find(&RSA, hash)), &der::NULL]),
            Self::RsaPss(hash, salt) => {
                let hash = der::sequence(&[&der::oid(hash_oid(hash)), &der::NULL]);
                let mask = der::sequence(&[&der::oid(oid::MGF1), &hash]);
                let parameters = der::sequence(&[
                    &der::encode(der::context(0), &[&hash]),
                    &der::encode(der::context(1), &[&mask]),
                    &der::encode(der::context(2), &[&der::small(salt as u64)]),
                ]);
                der::sequence(&[&der::oid(oid::RSA_PSS), &parameters])
            }
            Self::Ecdsa(hash) => der::sequence(&[&der::oid(find(&ECDSA, hash))]),
            Self::Ed25519 => der::sequence(&[&der::oid(oid::ED25519)]),
            Self::Ed448 => der::sequence(&[&der::oid(oid::ED448)]),
        }
    }
}

impl std::fmt::Display for SignatureAlgorithm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RsaPkcs1(hash) => write!(f, "RSA with {}", hash_name(*hash)),
            Self::RsaPss(hash, _) => write!(f, "RSA-PSS with {}", hash_name(*hash)),
            Self::Ecdsa(hash) => write!(f, "ECDSA with {}", hash_name(*hash)),
            Self::Ed25519 => f.write_str("Ed25519"),
            Self::Ed448 => f.write_str("Ed448"),
        }
    }
}

/// The usual name of a hash function, which is also the value of
/// `DigestMethod` for SHA-3 (ISO/TS 32001 5.1.3).
#[must_use]
pub fn hash_name(hash: Hash) -> &'static str {
    match hash {
        Hash::Sha1 => "SHA-1",
        Hash::Sha256 => "SHA-256",
        Hash::Sha384 => "SHA-384",
        Hash::Sha512 => "SHA-512",
        Hash::Sha3_256 => "SHA3-256",
        Hash::Sha3_384 => "SHA3-384",
        Hash::Sha3_512 => "SHA3-512",
        Hash::Shake256 => "SHAKE256",
    }
}

/// A public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublicKey {
    /// RSA.
    Rsa(rsa::PublicKey),
    /// A point on a curve for ECDSA.
    Ec(ecdsa::PublicKey),
    /// Ed25519 or Ed448.
    Edwards(EdwardsCurve, Vec<u8>),
}

const CURVES: [(Curve, &str); 6] = [
    (Curve::P256, oid::P256),
    (Curve::P384, oid::P384),
    (Curve::P521, oid::P521),
    (Curve::BrainpoolP256, oid::BRAINPOOL_P256),
    (Curve::BrainpoolP384, oid::BRAINPOOL_P384),
    (Curve::BrainpoolP512, oid::BRAINPOOL_P512),
];

/// ECParameters; ISO/TS 32002 5.1.3 allows named curves only.
fn parse_curve(reader: &mut Reader<'_>) -> Result<Curve> {
    if reader.peek() != Some(der::OID) {
        return Err(Error::Unsupported("elliptic curves without a name (ISO/TS 32002 5.1.3)".into()));
    }
    let name = reader.oid()?;
    let found = CURVES.iter().find(|(_, oid)| *oid == name).map(|(curve, _)| *curve);
    found.ok_or_else(|| Error::Unsupported(format!("elliptic curve {name}")))
}

impl PublicKey {
    /// Reads a SubjectPublicKeyInfo.
    pub(crate) fn parse(value: &Value<'_>) -> Result<Self> {
        let mut reader = value.reader();
        let mut algorithm = reader.sequence()?;
        let key = reader.next()?.bit_string()?;
        let bad = |what: &str| Error::Malformed(format!("invalid {what} public key"));
        let name = algorithm.oid()?;
        match name.as_str() {
            oid::RSA | oid::RSA_PSS => {
                let mut numbers = Reader::new(key).sequence()?;
                let (modulus, exponent) = (numbers.unsigned()?, numbers.unsigned()?);
                rsa::PublicKey::new(modulus, exponent)
                    .map(Self::Rsa)
                    .ok_or_else(|| Error::Unsupported("RSA key with unusual numbers or size".into()))
            }
            oid::EC_PUBLIC_KEY => {
                let curve = parse_curve(&mut algorithm)?;
                ecdsa::PublicKey::from_bytes(curve, key).map(Self::Ec).ok_or_else(|| bad("elliptic curve"))
            }
            oid::ED25519 | oid::ED448 => {
                let curve = if name == oid::ED448 { EdwardsCurve::Ed448 } else { EdwardsCurve::Ed25519 };
                if !eddsa::is_public_key(curve, key) {
                    return Err(bad("Edwards curve"));
                }
                Ok(Self::Edwards(curve, key.to_vec()))
            }
            _ => Err(Error::Unsupported(format!("public key algorithm {name}"))),
        }
    }

    /// Checks a signature of `message`.
    #[must_use]
    pub fn verify(&self, algorithm: SignatureAlgorithm, message: &[u8], signature: &[u8]) -> bool {
        match (self, algorithm) {
            (Self::Edwards(curve, key), SignatureAlgorithm::Ed25519 | SignatureAlgorithm::Ed448) => {
                (*curve == EdwardsCurve::Ed25519) == (algorithm == SignatureAlgorithm::Ed25519)
                    && eddsa::verify(*curve, key, message, signature)
            }
            _ => self.verify_digest(algorithm, &algorithm.hash().digest(message), signature),
        }
    }

    /// Checks a signature of a message with this digest. Always fails for
    /// Ed25519 and Ed448, which do not sign digests.
    #[must_use]
    pub fn verify_digest(&self, algorithm: SignatureAlgorithm, digest: &[u8], signature: &[u8]) -> bool {
        match (self, algorithm) {
            (Self::Rsa(key), SignatureAlgorithm::RsaPkcs1(hash)) => key.verify(Padding::Pkcs1, hash, digest, signature),
            (Self::Rsa(key), SignatureAlgorithm::RsaPss(hash, salt)) => {
                key.verify(Padding::Pss(salt), hash, digest, signature)
            }
            (Self::Ec(key), SignatureAlgorithm::Ecdsa(_)) => {
                parse_ecdsa(signature).is_ok_and(|s| key.verify(digest, &s))
            }
            _ => false,
        }
    }

    /// A short description such as "RSA 2048" or "P-256".
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Rsa(key) => format!("RSA {}", key.bits()),
            Self::Ec(key) => match key.curve() {
                Curve::P256 => "P-256",
                Curve::P384 => "P-384",
                Curve::P521 => "P-521",
                Curve::BrainpoolP256 => "brainpoolP256r1",
                Curve::BrainpoolP384 => "brainpoolP384r1",
                Curve::BrainpoolP512 => "brainpoolP512r1",
            }
            .into(),
            Self::Edwards(EdwardsCurve::Ed25519, _) => "Ed25519".into(),
            Self::Edwards(EdwardsCurve::Ed448, _) => "Ed448".into(),
        }
    }

    /// The algorithm to use unless the application selects another one.
    #[must_use]
    pub fn default_algorithm(&self) -> SignatureAlgorithm {
        match self {
            Self::Rsa(_) => SignatureAlgorithm::RsaPkcs1(Hash::Sha256),
            Self::Ec(key) => SignatureAlgorithm::Ecdsa(match key.curve().size() {
                32 => Hash::Sha256,
                48 => Hash::Sha384,
                _ => Hash::Sha512,
            }),
            Self::Edwards(EdwardsCurve::Ed25519, _) => SignatureAlgorithm::Ed25519,
            Self::Edwards(EdwardsCurve::Ed448, _) => SignatureAlgorithm::Ed448,
        }
    }

    /// Whether the standards allow new signatures with this key and
    /// algorithm (ISO 32000-2 Table 260, ISO/TS 32002 Tables 3 and 4).
    #[must_use]
    pub fn allows(&self, algorithm: SignatureAlgorithm) -> bool {
        let hash = algorithm.hash();
        match (self, algorithm) {
            (Self::Rsa(_), SignatureAlgorithm::RsaPkcs1(_)) => hash != Hash::Sha1 && hash != Hash::Shake256,
            (Self::Rsa(_), SignatureAlgorithm::RsaPss(..)) => hash != Hash::Sha1 && hash != Hash::Shake256,
            (Self::Ec(key), SignatureAlgorithm::Ecdsa(_)) => {
                let strength = key.curve().size().min(64);
                let brainpool =
                    matches!(key.curve(), Curve::BrainpoolP256 | Curve::BrainpoolP384 | Curve::BrainpoolP512);
                hash != Hash::Shake256 && (hash.size() == strength || (brainpool && hash.size() > strength))
            }
            (Self::Edwards(curve, _), SignatureAlgorithm::Ed25519) => *curve == EdwardsCurve::Ed25519,
            (Self::Edwards(curve, _), SignatureAlgorithm::Ed448) => *curve == EdwardsCurve::Ed448,
            _ => false,
        }
    }
}

/// ECDSA-Sig-Value (RFC 5753 7.2).
fn parse_ecdsa(bytes: &[u8]) -> Result<ecdsa::Signature> {
    let value = der::single(bytes)?;
    if value.tag != der::SEQUENCE {
        return Err(Error::Malformed("ECDSA signature".into()));
    }
    let mut reader = value.reader();
    let (r, s) = (reader.unsigned()?.to_vec(), reader.unsigned()?.to_vec());
    reader.finish()?;
    Ok(ecdsa::Signature { r, s })
}

/// A private key.
#[derive(Debug, Clone)]
pub enum PrivateKey {
    /// RSA.
    Rsa(Box<rsa::PrivateKey>),
    /// ECDSA.
    Ec(ecdsa::PrivateKey),
    /// Ed25519 or Ed448.
    Edwards(eddsa::PrivateKey),
}

impl PrivateKey {
    /// Reads an unencrypted key in PEM: PKCS #8 (`PRIVATE KEY`), PKCS #1
    /// (`RSA PRIVATE KEY`) or SEC 1 (`EC PRIVATE KEY`).
    pub fn from_pem(text: &str) -> Result<Self> {
        Self::from_encrypted_pem(text, "")
    }

    /// Like [`PrivateKey::from_pem`], and reads keys encrypted according to
    /// PKCS #8 (`ENCRYPTED PRIVATE KEY`) with PBKDF2 and AES (PBES2).
    pub fn from_encrypted_pem(text: &str, password: &str) -> Result<Self> {
        for (label, bytes) in crate::pem::decode(text)? {
            match label.as_str() {
                "PRIVATE KEY" => return Self::from_pkcs8(&bytes),
                "RSA PRIVATE KEY" => return Self::from_pkcs1(&bytes),
                "EC PRIVATE KEY" => return Self::from_sec1(&bytes, None),
                "ENCRYPTED PRIVATE KEY" => return Self::from_pkcs8(&decrypt(&bytes, password)?),
                _ => {}
            }
        }
        Err(Error::Malformed("no private key in the PEM text".into()))
    }

    /// Reads a PKCS #8 PrivateKeyInfo in DER (RFC 5958).
    pub fn from_pkcs8(bytes: &[u8]) -> Result<Self> {
        let mut reader = Reader::new(bytes).sequence()?;
        reader.small()?;
        let mut algorithm = reader.sequence()?;
        let key = reader.octets()?;
        let name = algorithm.oid()?;
        match name.as_str() {
            oid::RSA | oid::RSA_PSS => Self::from_pkcs1(key),
            oid::EC_PUBLIC_KEY => Self::from_sec1(key, Some(parse_curve(&mut algorithm)?)),
            oid::ED25519 | oid::ED448 => {
                let curve = if name == oid::ED448 { EdwardsCurve::Ed448 } else { EdwardsCurve::Ed25519 };
                eddsa::PrivateKey::from_bytes(curve, Reader::new(key).octets()?)
                    .map(Self::Edwards)
                    .ok_or_else(|| Error::Malformed("invalid private key".into()))
            }
            _ => Err(Error::Unsupported(format!("private key algorithm {name}"))),
        }
    }

    /// RSAPrivateKey (RFC 8017 A.1.2).
    fn from_pkcs1(bytes: &[u8]) -> Result<Self> {
        let mut reader = Reader::new(bytes).sequence()?;
        if reader.small()? != 0 {
            return Err(Error::Unsupported("RSA keys with more than two primes".into()));
        }
        let mut next = || reader.unsigned();
        let (modulus, exponent) = (next()?, next()?);
        next()?;
        let numbers = rsa::PrivateNumbers {
            modulus,
            exponent,
            p: next()?,
            q: next()?,
            dp: next()?,
            dq: next()?,
            q_inverse: next()?,
        };
        rsa::PrivateKey::new(&numbers)
            .map(|key| Self::Rsa(Box::new(key)))
            .ok_or_else(|| Error::Unsupported("RSA key with unusual or inconsistent numbers".into()))
    }

    /// ECPrivateKey (RFC 5915).
    fn from_sec1(bytes: &[u8], curve: Option<Curve>) -> Result<Self> {
        let mut reader = Reader::new(bytes).sequence()?;
        reader.small()?;
        let secret = reader.octets()?;
        let curve = match (curve, reader.optional(der::context(0))?) {
            (Some(curve), _) => curve,
            (None, Some(value)) => parse_curve(&mut value.reader())?,
            (None, None) => return Err(Error::Malformed("the private key does not name its curve".into())),
        };
        ecdsa::PrivateKey::from_bytes(curve, secret)
            .map(Self::Ec)
            .ok_or_else(|| Error::Malformed("invalid private key".into()))
    }

    /// The public key.
    pub fn public_key(&self) -> Result<PublicKey> {
        match self {
            Self::Rsa(key) => Ok(PublicKey::Rsa(key.public_key().clone())),
            Self::Ec(key) => {
                key.public_key().map(PublicKey::Ec).ok_or_else(|| Error::Malformed("invalid private key".into()))
            }
            Self::Edwards(key) => Ok(PublicKey::Edwards(key.curve(), key.public_key().to_vec())),
        }
    }

    /// Signs `message`; the result is encoded as in certificates and CMS.
    pub fn sign(&self, algorithm: SignatureAlgorithm, message: &[u8], random: &mut Random) -> Result<Vec<u8>> {
        let digest = |hash: Hash| hash.digest(message);
        match (self, algorithm) {
            (Self::Rsa(key), SignatureAlgorithm::RsaPkcs1(hash)) => {
                key.sign(Padding::Pkcs1, hash, &digest(hash), random)
            }
            (Self::Rsa(key), SignatureAlgorithm::RsaPss(hash, salt)) => {
                key.sign(Padding::Pss(salt), hash, &digest(hash), random)
            }
            (Self::Ec(key), SignatureAlgorithm::Ecdsa(hash)) => {
                key.sign(hash, &digest(hash)).map(|s| der::sequence(&[&der::unsigned(&s.r), &der::unsigned(&s.s)]))
            }
            (Self::Edwards(key), SignatureAlgorithm::Ed25519 | SignatureAlgorithm::Ed448)
                if (key.curve() == EdwardsCurve::Ed25519) == (algorithm == SignatureAlgorithm::Ed25519) =>
            {
                key.sign(message)
            }
            _ => None,
        }
        .ok_or_else(|| Error::Key(format!("the key cannot sign with {algorithm}")))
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

/// EncryptedPrivateKeyInfo with PBES2 (RFC 8018 A.4).
fn decrypt(bytes: &[u8], password: &str) -> Result<Vec<u8>> {
    const MAX_ITERATIONS: u64 = 10_000_000;
    let unsupported = |what: &str| Error::Unsupported(format!("{what} of an encrypted private key"));
    let mut reader = Reader::new(bytes).sequence()?;
    let mut algorithm = reader.sequence()?;
    let data = reader.octets()?;
    if algorithm.oid()? != oid::PBES2 {
        return Err(unsupported("encryption scheme"));
    }
    let mut parameters = algorithm.sequence()?;
    let (mut derivation, mut cipher) = (parameters.sequence()?, parameters.sequence()?);
    if derivation.oid()? != oid::PBKDF2 {
        return Err(unsupported("key derivation"));
    }
    let mut derivation = derivation.sequence()?;
    let (salt, iterations) = (derivation.octets()?, derivation.small()?);
    derivation.optional(der::INTEGER)?;
    let hash = match derivation.optional(der::SEQUENCE)? {
        None => Hash::Sha1,
        Some(value) => match value.reader().oid()?.as_str() {
            oid::HMAC_SHA1 => Hash::Sha1,
            oid::HMAC_SHA256 => Hash::Sha256,
            oid::HMAC_SHA384 => Hash::Sha384,
            oid::HMAC_SHA512 => Hash::Sha512,
            _ => return Err(unsupported("key derivation")),
        },
    };
    let length = match cipher.oid()?.as_str() {
        oid::AES128_CBC => 16,
        oid::AES256_CBC => 32,
        _ => return Err(unsupported("cipher")),
    };
    if iterations == 0 || iterations > MAX_ITERATIONS {
        return Err(unsupported("iteration count"));
    }
    let iv = cipher.octets()?;
    let key = pbkdf2(hash, password.as_bytes(), salt, iterations, length);
    Aes::new(&key)
        .zip(iv.first_chunk::<16>())
        .and_then(|(aes, iv)| aes.decrypt_cbc_padded(iv, data))
        .filter(|plain| der::single(plain).is_ok())
        .ok_or_else(|| Error::Key("wrong password for the private key".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [(&str, &str); 9] = [
        ("rsa", include_str!("../../../tests/fixtures/pki/rsa.key")),
        ("p256", include_str!("../../../tests/fixtures/pki/p256.key")),
        ("p384", include_str!("../../../tests/fixtures/pki/p384.key")),
        ("p521", include_str!("../../../tests/fixtures/pki/p521.key")),
        ("bp256", include_str!("../../../tests/fixtures/pki/bp256.key")),
        ("bp384", include_str!("../../../tests/fixtures/pki/bp384.key")),
        ("bp512", include_str!("../../../tests/fixtures/pki/bp512.key")),
        ("ed25519", include_str!("../../../tests/fixtures/pki/ed25519.key")),
        ("ed448", include_str!("../../../tests/fixtures/pki/ed448.key")),
    ];

    #[test]
    fn keys_sign_and_verify() {
        let mut random = Random::from_seed(b"keys");
        for (name, pem) in KEYS {
            let key = PrivateKey::from_pem(pem).unwrap();
            let public = key.public_key().unwrap();
            let mut tried = 0;
            let hashes = Hash::ALL;
            let algorithms = hashes
                .iter()
                .flat_map(|&h| {
                    [
                        SignatureAlgorithm::RsaPkcs1(h),
                        SignatureAlgorithm::RsaPss(h, h.size()),
                        SignatureAlgorithm::Ecdsa(h),
                    ]
                })
                .chain([SignatureAlgorithm::Ed25519, SignatureAlgorithm::Ed448]);
            for algorithm in algorithms {
                if !public.allows(algorithm) {
                    continue;
                }
                let signature = key.sign(algorithm, b"message", &mut random).unwrap();
                assert!(public.verify(algorithm, b"message", &signature), "{name} {algorithm}");
                assert!(!public.verify(algorithm, b"messagf", &signature));
                let encoded = algorithm.encode();
                assert_eq!(SignatureAlgorithm::parse(&der::single(&encoded).unwrap(), None).unwrap(), algorithm);
                tried += 1;
            }
            assert!(public.allows(public.default_algorithm()));
            // ISO/TS 32002 Table 3; RSA: two schemes with six functions.
            let expected = match name {
                "rsa" => 12,
                "bp256" => 6,
                "bp384" => 4,
                "ed25519" | "ed448" => 1,
                _ => 2,
            };
            assert_eq!(tried, expected, "{name}");
        }
    }

    #[test]
    fn other_encodings() {
        let load = |pem| PrivateKey::from_pem(pem).unwrap().public_key().unwrap();
        let traditional = include_str!("../../../tests/fixtures/pki/rsa-traditional.key");
        assert_eq!(load(traditional), load(KEYS[0].1));
        let traditional = include_str!("../../../tests/fixtures/pki/p256-traditional.key");
        assert_eq!(load(traditional), load(KEYS[1].1));
        let encrypted = include_str!("../../../tests/fixtures/pki/p256-encrypted.key");
        let key = PrivateKey::from_encrypted_pem(encrypted, "secret").unwrap();
        assert_eq!(key.public_key().unwrap(), load(KEYS[1].1));
        assert!(matches!(PrivateKey::from_encrypted_pem(encrypted, "wrong"), Err(Error::Key(_))));
        assert!(PrivateKey::from_pem("nothing").is_err());
    }

    /// RFC 7914 11 (PBKDF2 with HMAC-SHA-256).
    #[test]
    fn pbkdf2_vector() {
        let out = pbkdf2(Hash::Sha256, b"passwd", b"salt", 1, 64);
        assert_eq!(out[..8], [0x55, 0xac, 0x04, 0x6e, 0x56, 0xe3, 0x08, 0x9f]);
        assert_eq!(out[60..], [0xd3, 0xa1, 0x97, 0x83]);
    }
}
