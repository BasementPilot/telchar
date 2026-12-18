//! RSA signatures and encryption (RFC 8017): PKCS #1 v1.5, PSS and OAEP.

use crate::hash::Hash;
use crate::modular::{Modulus, Number, add_assign, multiply_add, to_be};
use crate::{Random, equal};

/// The largest supported modulus in bits. ISO 32000-2 Table 260 names 4096;
/// the limit keeps hostile certificates from costing much time.
pub const MAX_BITS: usize = 8192;
/// The smallest supported modulus in bits.
pub const MIN_BITS: usize = 1024;

/// How the digest is encoded before the RSA operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Padding {
    /// RSASSA-PKCS1-v1_5.
    Pkcs1,
    /// RSASSA-PSS with MGF1 on the same hash and a salt of this length.
    Pss(usize),
}

/// How a key is encoded before it is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptionPadding {
    /// RSAES-PKCS1-v1_5.
    Pkcs1,
    /// RSAES-OAEP with this hash function, the hash function of MGF1 and an
    /// empty label.
    Oaep(Hash, Hash),
}

fn strip(bytes: &[u8]) -> &[u8] {
    &bytes[bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len())..]
}

/// A public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    modulus: Modulus,
    exponent: u64,
}

impl PublicKey {
    /// A key from big-endian modulus and public exponent. `None` if the
    /// modulus has fewer than 1024 or more than 8192 bits, or the exponent
    /// is even, 1 or longer than 64 bits.
    #[must_use]
    pub fn new(modulus: &[u8], exponent: &[u8]) -> Option<Self> {
        let (modulus, exponent) = (strip(modulus), strip(exponent));
        if modulus.len() * 8 > MAX_BITS || exponent.len() > 8 {
            return None;
        }
        let modulus = Modulus::new(modulus)?;
        let exponent = exponent.iter().fold(0, |acc, &b| acc << 8 | u64::from(b));
        (modulus.bits() >= MIN_BITS && exponent >= 3 && exponent & 1 == 1).then_some(Self { modulus, exponent })
    }

    /// Length of the modulus in bits.
    #[must_use]
    pub fn bits(&self) -> usize {
        self.modulus.bits()
    }

    /// Length of signatures in bytes.
    #[must_use]
    pub fn size(&self) -> usize {
        self.bits().div_ceil(8)
    }

    /// The modulus as a big-endian number.
    #[must_use]
    pub fn modulus(&self) -> Vec<u8> {
        to_be(self.modulus.number(), self.size())
    }

    /// The public exponent.
    #[must_use]
    pub fn exponent(&self) -> u64 {
        self.exponent
    }

    /// RSAVP1; `None` if the signature has the wrong length or size.
    fn open(&self, signature: &[u8]) -> Option<Vec<u8>> {
        if signature.len() != self.size() {
            return None;
        }
        let number = self.modulus.parse(signature)?;
        let power = self.modulus.pow(&number, strip(&self.exponent.to_be_bytes()));
        Some(to_be(&self.modulus.leave(&power), self.size()))
    }

    /// Encrypts a short message, such as the key of a cipher. `None` if it
    /// is too long for the key and the padding.
    #[must_use]
    pub fn encrypt(&self, padding: EncryptionPadding, message: &[u8], random: &mut Random) -> Option<Vec<u8>> {
        let size = self.size();
        let encoded = match padding {
            EncryptionPadding::Pkcs1 => {
                let mut filler = vec![0; size.checked_sub(message.len() + 3).filter(|&n| n >= 8)?];
                for byte in &mut filler {
                    while *byte == 0 {
                        [*byte] = random.bytes();
                    }
                }
                [&[0, 2][..], &filler, &[0], message].concat()
            }
            EncryptionPadding::Oaep(hash, mgf) => {
                let filler = size.checked_sub(message.len() + 2 * hash.size() + 2)?;
                let mut data = [&hash.digest(&[])[..], &vec![0; filler], &[1], message].concat();
                let mut seed = vec![0; hash.size()];
                random.fill(&mut seed);
                mask(mgf, &seed, &mut data);
                mask(mgf, &data, &mut seed);
                [&[0][..], &seed, &data].concat()
            }
        };
        self.open(&encoded)
    }

    /// Checks a signature of a message digest.
    #[must_use]
    pub fn verify(&self, padding: Padding, hash: Hash, digest: &[u8], signature: &[u8]) -> bool {
        let Some(encoded) = self.open(signature) else { return false };
        if digest.len() != hash.size() {
            return false;
        }
        match padding {
            // RFC 8017 A.2.4: also accept absent parameters.
            Padding::Pkcs1 => [true, false]
                .iter()
                .any(|&null| pkcs1(hash, digest, encoded.len(), null).is_some_and(|e| equal(&e, &encoded))),
            Padding::Pss(salt) => check_pss(hash, digest, &encoded, self.bits() - 1, salt).unwrap_or(false),
        }
    }
}

/// EMSA-PKCS1-v1_5 (RFC 8017 9.2).
fn pkcs1(hash: Hash, digest: &[u8], size: usize, null: bool) -> Option<Vec<u8>> {
    let nist = |last: u8| vec![0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, last];
    let oid = match hash {
        Hash::Sha1 => vec![0x2b, 14, 3, 2, 26],
        Hash::Sha256 => nist(1),
        Hash::Sha384 => nist(2),
        Hash::Sha512 => nist(3),
        Hash::Sha3_256 => nist(8),
        Hash::Sha3_384 => nist(9),
        Hash::Sha3_512 => nist(10),
        // Has no identifier for this scheme.
        Hash::Shake256 => return None,
    };
    // DigestInfo; all lengths are below 128.
    let parameters: &[u8] = if null { &[5, 0] } else { &[] };
    let algorithm = [&[6, oid.len() as u8], &oid[..], parameters].concat();
    let body = [&[0x30, algorithm.len() as u8], &algorithm[..], &[4, digest.len() as u8], digest].concat();
    let info = [&[0x30, body.len() as u8], &body[..]].concat();
    let filler = size.checked_sub(info.len() + 3).filter(|&n| n >= 8)?;
    Some([&[0, 1][..], &vec![0xff; filler], &[0], &info].concat())
}

/// MGF1 (RFC 8017 B.2.1) applied to `data`.
fn mask(hash: Hash, seed: &[u8], data: &mut [u8]) {
    for (counter, chunk) in (0u32..).zip(data.chunks_mut(hash.size())) {
        for (byte, mask) in chunk.iter_mut().zip(hash.digest_parts(&[seed, &counter.to_be_bytes()])) {
            *byte ^= mask;
        }
    }
}

/// EMSA-PSS-ENCODE (RFC 8017 9.1.1).
fn pss(hash: Hash, digest: &[u8], salt: &[u8], bits: usize) -> Option<Vec<u8>> {
    let size = bits.div_ceil(8);
    let filler = size.checked_sub(hash.size() + salt.len() + 2)?;
    let h = hash.digest_parts(&[&[0; 8], digest, salt]);
    let mut out = [&vec![0; filler][..], &[1], salt].concat();
    mask(hash, &h, &mut out);
    out[0] &= 0xff >> (8 * size - bits);
    out.extend_from_slice(&h);
    out.push(0xbc);
    Some(out)
}

/// EMSA-PSS-VERIFY (RFC 8017 9.1.2).
fn check_pss(hash: Hash, digest: &[u8], encoded: &[u8], bits: usize, salt: usize) -> Option<bool> {
    let size = bits.div_ceil(8);
    let (extra, encoded) = encoded.split_at(encoded.len() - size);
    let data = size.checked_sub(hash.size() + 1)?;
    let filler = data.checked_sub(salt.checked_add(1)?)?;
    let (masked, rest) = encoded.split_at(data);
    let (h, trailer) = rest.split_at(hash.size());
    let allowed = 0xffu8 >> (8 * size - bits);
    if extra.iter().any(|&b| b != 0) || trailer != [0xbc] || masked[0] & !allowed != 0 {
        return None;
    }
    let mut block = masked.to_vec();
    mask(hash, h, &mut block);
    block[0] &= allowed;
    if block[..filler].iter().any(|&b| b != 0) || block[filler] != 1 {
        return None;
    }
    Some(equal(&hash.digest_parts(&[&[0; 8], digest, &block[filler + 1..]]), h))
}

/// A private key with the values of the Chinese remainder theorem.
#[derive(Clone)]
pub struct PrivateKey {
    public: PublicKey,
    p: Modulus,
    q: Modulus,
    dp: Vec<u8>,
    dq: Vec<u8>,
    /// q^-1 modulo p, in Montgomery form.
    inverse: Number,
}

impl std::fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PrivateKey({} bits, ..)", self.public.bits())
    }
}

impl std::fmt::Debug for PrivateNumbers<'_> {
    /// Without the numbers, which are secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateNumbers").finish_non_exhaustive()
    }
}

/// The big-endian numbers of a private key (RFC 8017 3.2).
#[derive(Clone, Copy)]
pub struct PrivateNumbers<'a> {
    /// Modulus n.
    pub modulus: &'a [u8],
    /// Public exponent e.
    pub exponent: &'a [u8],
    /// First prime p.
    pub p: &'a [u8],
    /// Second prime q.
    pub q: &'a [u8],
    /// d modulo p - 1.
    pub dp: &'a [u8],
    /// d modulo q - 1.
    pub dq: &'a [u8],
    /// q^-1 modulo p.
    pub q_inverse: &'a [u8],
}

impl PrivateKey {
    /// A key from its numbers; `None` if they do not belong together.
    #[must_use]
    pub fn new(numbers: &PrivateNumbers<'_>) -> Option<Self> {
        let public = PublicKey::new(numbers.modulus, numbers.exponent)?;
        if [numbers.p, numbers.q, numbers.dp, numbers.dq].iter().any(|n| strip(n).len() > public.size()) {
            return None;
        }
        let (p, q) = (Modulus::new(numbers.p)?, Modulus::new(numbers.q)?);
        let mut product = vec![0; p.limbs() + q.limbs()];
        multiply_add(&mut product, p.number(), q.number());
        if strip(&to_be(&product, 8 * product.len())) != public.modulus() {
            return None;
        }
        let inverse = p.parse(numbers.q_inverse)?;
        if p.mul(&inverse, &p.reduce(numbers.q)) != p.one() {
            return None;
        }
        Some(Self { public, p, q, dp: numbers.dp.to_vec(), dq: numbers.dq.to_vec(), inverse })
    }

    /// The public key.
    #[must_use]
    pub fn public_key(&self) -> &PublicKey {
        &self.public
    }

    /// `encoded^d` modulo one of the primes. The base is multiplied by a
    /// random number, so that the timing reveals nothing about it.
    fn half(&self, prime: &Modulus, exponent: &[u8], encoded: &[u8], random: &mut Random) -> Number {
        let mut blind = vec![0; 8 * prime.limbs()];
        random.fill(&mut blind);
        let blind = prime.reduce(&blind);
        // (m r^e)^d r^-1 = m^d
        let hidden = prime.pow(&blind, &self.public.exponent.to_be_bytes());
        let power = prime.pow(&prime.mul(&prime.reduce(encoded), &hidden), exponent);
        prime.mul(&power, &prime.invert(&blind))
    }

    /// Signs a message digest. `random` supplies the salt of PSS and the
    /// blinding. `None` if the key is too short for the encoding.
    #[must_use]
    pub fn sign(&self, padding: Padding, hash: Hash, digest: &[u8], random: &mut Random) -> Option<Vec<u8>> {
        if digest.len() != hash.size() {
            return None;
        }
        let encoded = match padding {
            Padding::Pkcs1 => pkcs1(hash, digest, self.public.size(), true)?,
            Padding::Pss(length) => {
                let mut salt = vec![0; length];
                random.fill(&mut salt);
                pss(hash, digest, &salt, self.public.bits() - 1)?
            }
        };
        self.apply(&encoded, random)
    }

    /// Decrypts a message. `None` if it was not encrypted with this key and
    /// padding.
    ///
    /// With PKCS #1 v1.5, somebody who can submit many messages and learns
    /// which of them fail can decrypt others. This does not matter for files
    /// that a user opens, but do not offer it as a service.
    #[must_use]
    pub fn decrypt(&self, padding: EncryptionPadding, encrypted: &[u8], random: &mut Random) -> Option<Vec<u8>> {
        let size = self.public.size();
        if encrypted.len() != size {
            return None;
        }
        self.public.modulus.parse(encrypted)?;
        let encoded = self.apply(encrypted, random)?;
        match padding {
            EncryptionPadding::Pkcs1 => {
                let end = 2 + encoded.get(2..)?.iter().position(|&b| b == 0)?;
                (encoded[..2] == [0, 2] && end >= 10).then(|| encoded[end + 1..].to_vec())
            }
            EncryptionPadding::Oaep(hash, mgf) => {
                if size < 2 * hash.size() + 2 {
                    return None;
                }
                let (seed, data) = encoded[1..].split_at(hash.size());
                let (mut seed, mut data) = (seed.to_vec(), data.to_vec());
                mask(mgf, &data, &mut seed);
                mask(mgf, &seed, &mut data);
                let (label, rest) = data.split_at(hash.size());
                let start = rest.iter().position(|&b| b != 0)?;
                let valid = encoded[0] == 0 && equal(label, &hash.digest(&[])) && rest[start] == 1;
                valid.then(|| rest[start + 1..].to_vec())
            }
        }
    }

    /// `encoded^d`
    fn apply(&self, encoded: &[u8], random: &mut Random) -> Option<Vec<u8>> {
        let m1 = self.half(&self.p, &self.dp, encoded, random);
        let mut m2 = self.q.leave(&self.half(&self.q, &self.dq, encoded, random));
        // m = m2 + q ((m1 - m2) q^-1 mod p)
        let difference = self.p.sub(&m1, &self.p.reduce(&to_be(&m2, 8 * m2.len())));
        let h = self.p.leave(&self.p.mul(&difference, &self.inverse));
        let mut out = vec![0; self.p.limbs() + self.q.limbs()];
        multiply_add(&mut out, &h, self.q.number());
        m2.resize(out.len(), 0);
        add_assign(&mut out, &m2);
        let signature = to_be(&out, self.public.size());
        // A wrong result, for example from inconsistent exponents, could
        // reveal the primes.
        let opened = self.public.open(&signature)?;
        (strip(&opened) == strip(encoded)).then_some(signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex, unhex};

    /// Keys and signatures of OpenSSL.
    #[test]
    fn vectors() {
        let mut random = Random::from_seed(b"rsa test");
        let mut key = None;
        for line in include_str!("../../../tests/fixtures/crypto/rsa.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            if f[0] == "key" {
                let v: Vec<Vec<u8>> = f[1..].iter().map(|s| unhex(s)).collect();
                let numbers = PrivateNumbers {
                    modulus: &v[0],
                    exponent: &v[1],
                    p: &v[3],
                    q: &v[4],
                    dp: &v[5],
                    dq: &v[6],
                    q_inverse: &v[7],
                };
                assert!(PrivateKey::new(&PrivateNumbers { p: &v[4], ..numbers }).is_none());
                assert!(PrivateKey::new(&PrivateNumbers { q_inverse: &[2], ..numbers }).is_none());
                // Wrong exponents are found before the signature is released.
                let wrong = PrivateKey::new(&PrivateNumbers { dp: &v[6], ..numbers }).unwrap();
                assert!(wrong.sign(Padding::Pkcs1, Hash::Sha256, &[0; 32], &mut random).is_none());
                key = PrivateKey::new(&numbers);
                assert!(key.is_some());
                continue;
            }
            let key = key.as_ref().unwrap();
            let hash = Hash::ALL[f[1].parse::<usize>().unwrap()];
            let digest = hash.digest(&unhex(f[2]));
            let signature = unhex(f[3]);
            let padding = if f[0] == "pss" { Padding::Pss(hash.size()) } else { Padding::Pkcs1 };
            let public = key.public_key();
            assert!(public.verify(padding, hash, &digest, &signature), "{padding:?} {hash:?}");
            let own = key.sign(padding, hash, &digest, &mut random).unwrap();
            if padding == Padding::Pkcs1 {
                assert_eq!(hex(&own), f[3]);
            }
            assert!(public.verify(padding, hash, &digest, &own));
            for i in [0, signature.len() / 2, signature.len() - 1] {
                let mut bad = signature.clone();
                bad[i] ^= 1;
                assert!(!public.verify(padding, hash, &digest, &bad));
            }
            assert!(!public.verify(padding, hash, &digest, &signature[1..]));
            assert!(!public.verify(Padding::Pss(1), hash, &digest, &signature));
            assert!(!public.verify(padding, hash, &digest[1..], &signature));
        }
    }

    #[test]
    fn unsuitable_keys() {
        assert!(PublicKey::new(&[0xff; 64], &[3]).is_none(), "512 bits");
        assert!(PublicKey::new(&[0xff; 128], &[1]).is_none());
        assert!(PublicKey::new(&[0xff; 128], &[4]).is_none());
        assert!(PublicKey::new(&[0xff; 128], &[3; 9]).is_none());
        assert!(PublicKey::new(&[0xff; 1025], &[3]).is_none());
        assert!(PublicKey::new(&[0xfe; 128], &[3]).is_none(), "even");
        assert!(PublicKey::new(&[&[0][..], &[0xff; 128]].concat(), &[0, 3]).is_some());
    }

    /// Messages encrypted with the package cryptography.
    #[test]
    fn encryption() {
        let mut random = Random::from_seed(b"rsa encryption");
        let mut key = None;
        for line in include_str!("../../../tests/fixtures/crypto/rsa-encryption.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            if f[0] == "key" {
                let v: Vec<Vec<u8>> = f[1..].iter().map(|s| unhex(s)).collect();
                let [modulus, exponent, p, q, dp, dq, q_inverse] = &v[..] else { panic!() };
                key = PrivateKey::new(&PrivateNumbers { modulus, exponent, p, q, dp, dq, q_inverse });
                continue;
            }
            let key = key.as_ref().unwrap();
            let padding = match f[0] {
                "pkcs1" => EncryptionPadding::Pkcs1,
                "oaep-sha1" => EncryptionPadding::Oaep(Hash::Sha1, Hash::Sha1),
                "oaep-sha256" => EncryptionPadding::Oaep(Hash::Sha256, Hash::Sha256),
                _ => EncryptionPadding::Oaep(Hash::Sha512, Hash::Sha1),
            };
            let (message, encrypted) = (unhex(f[1]), unhex(f[2]));
            assert_eq!(key.decrypt(padding, &encrypted, &mut random), Some(message.clone()), "{}", f[0]);
            let own = key.public_key().encrypt(padding, &message, &mut random).unwrap();
            assert_ne!(own, encrypted);
            assert_eq!(key.decrypt(padding, &own, &mut random), Some(message));
            let mut bad = encrypted.clone();
            bad[100] ^= 1;
            assert!(key.decrypt(padding, &bad, &mut random).is_none());
            assert!(key.decrypt(padding, &encrypted[1..], &mut random).is_none());
            assert!(key.decrypt(padding, &[0xff; 256], &mut random).is_none());
            assert!(key.public_key().encrypt(padding, &[1; 250], &mut random).is_none());
        }
    }

    #[test]
    fn no_room_for_the_encoding() {
        assert!(pkcs1(Hash::Sha512, &[0; 64], 60, true).is_none());
        assert!(pss(Hash::Sha512, &[0; 64], &[0; 64], 1023).is_none());
        assert!(pkcs1(Hash::Shake256, &[0; 64], 512, true).is_none());
    }
}
