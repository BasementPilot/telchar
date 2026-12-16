//! ECDSA (FIPS 186-5) and the agreement on keys (NIST SP 800-56A) on the
//! curves of ISO/TS 32002 Table 3.

use crate::curve_constants as constants;
use crate::hash::Hash;
use crate::modular::{Modulus, Number, add_assign, from_be, is_zero, less, to_be};
use std::sync::OnceLock;

/// An elliptic curve for ECDSA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Curve {
    /// NIST P-256 (secp256r1).
    P256,
    /// NIST P-384 (secp384r1).
    P384,
    /// NIST P-521 (secp521r1).
    P521,
    /// brainpoolP256r1.
    BrainpoolP256,
    /// brainpoolP384r1.
    BrainpoolP384,
    /// brainpoolP512r1.
    BrainpoolP512,
}

/// A projective point (X : Y : Z); the point at infinity is (0 : 1 : 0).
type Point = [Number; 3];

struct Parameters {
    field: Modulus,
    order: Modulus,
    a: Number,
    b: Number,
    /// 3b
    b3: Number,
    generator: Point,
}

/// The bytes of a hexadecimal number.
fn bytes(digits: &str) -> Vec<u8> {
    let digit = |b: u8| char::from(b).to_digit(16).unwrap_or(0) as u8;
    digits.as_bytes().as_chunks::<2>().0.iter().map(|[a, b]| digit(*a) << 4 | digit(*b)).collect()
}

impl Parameters {
    fn new(constants: &constants::Constants) -> Option<Self> {
        let field = Modulus::new(&bytes(constants[0]))?;
        let order = Modulus::new(&bytes(constants[5]))?;
        let element = |i: usize| field.parse(&bytes(constants[i]));
        let (a, b, x, y) = (element(1)?, element(2)?, element(3)?, element(4)?);
        let b3 = field.add(&field.add(&b, &b), &b);
        Some(Self { generator: [x, y, field.one()], a, b, b3, order, field })
    }

    fn infinity(&self) -> Point {
        [self.field.zero(), self.field.one(), self.field.zero()]
    }

    /// Complete addition for curves of odd order (Renes, Costello, Batina,
    /// "Complete addition formulas for prime order elliptic curves",
    /// Algorithm 1). Also doubles points; there are no exceptional cases.
    fn add(&self, [x1, y1, z1]: &Point, [x2, y2, z2]: &Point) -> Point {
        let f = &self.field;
        let (xx, yy, zz) = (f.mul(x1, x2), f.mul(y1, y2), f.mul(z1, z2));
        // a1 b2 + a2 b1
        let cross =
            |a1, b1, a2, b2, aa: &Number, bb: &Number| f.sub(&f.mul(&f.add(a1, b1), &f.add(a2, b2)), &f.add(aa, bb));
        let xy = cross(x1, y1, x2, y2, &xx, &yy);
        let xz = cross(x1, z1, x2, z2, &xx, &zz);
        let yz = cross(y1, z1, y2, z2, &yy, &zz);
        let t = f.add(&f.mul(&self.b3, &zz), &f.mul(&self.a, &xz));
        let (low, high) = (f.sub(&yy, &t), f.add(&yy, &t));
        let a_zz = f.mul(&self.a, &zz);
        let slope = f.add(&f.add(&f.add(&xx, &xx), &xx), &a_zz);
        let rest = f.add(&f.mul(&self.b3, &xz), &f.mul(&self.a, &f.sub(&xx, &a_zz)));
        [
            f.sub(&f.mul(&xy, &low), &f.mul(&yz, &rest)),
            f.add(&f.mul(&low, &high), &f.mul(&slope, &rest)),
            f.add(&f.mul(&yz, &high), &f.mul(&xy, &slope)),
        ]
    }

    /// `scalar * point`, with the same operations for every scalar of the
    /// same length.
    fn multiply(&self, scalar: &[u8], point: &Point) -> Point {
        let mut out = self.infinity();
        for bit in scalar.iter().flat_map(|byte| (0..8).rev().map(move |i| byte >> i & 1)) {
            out = self.add(&out, &out);
            let sum = self.add(&out, point);
            out = std::array::from_fn(|i| Modulus::select(bit == 1, &out[i], &sum[i]));
        }
        out
    }

    /// `u * generator + v * point`; its duration depends on the scalars.
    fn combine(&self, u: &[u8], v: &[u8], point: &Point) -> Point {
        let both = self.add(&self.generator, point);
        let mut out = self.infinity();
        for (x, y) in u.iter().zip(v) {
            for i in (0..8).rev() {
                out = self.add(&out, &out);
                match (x >> i & 1, y >> i & 1) {
                    (1, 1) => out = self.add(&out, &both),
                    (1, _) => out = self.add(&out, &self.generator),
                    (_, 1) => out = self.add(&out, point),
                    _ => {}
                }
            }
        }
        out
    }

    /// Affine coordinates as numbers; `None` for the point at infinity.
    fn affine(&self, [x, y, z]: &Point) -> Option<(Number, Number)> {
        if is_zero(z) {
            return None;
        }
        let inverse = self.field.invert(z);
        let coordinate = |v| self.field.leave(&self.field.mul(v, &inverse));
        Some((coordinate(x), coordinate(y)))
    }

    /// `x^3 + a x + b`
    fn right_side(&self, x: &Number) -> Number {
        let f = &self.field;
        f.add(&f.mul(&f.add(&f.mul(x, x), &self.a), x), &self.b)
    }

    /// A square root. Every prime here is 3 modulo 4, so it is the power
    /// (p + 1) / 4.
    fn root(&self, square: &Number) -> Option<Number> {
        let f = &self.field;
        let mut exponent = f.number().to_vec();
        let mut carry = 0;
        for limb in exponent.iter_mut().rev() {
            (*limb, carry) = (*limb >> 2 | carry << 62, *limb & 3);
        }
        let mut one = f.zero();
        one[0] = 1;
        add_assign(&mut exponent, &one);
        let root = f.pow(square, &to_be(&exponent, 8 * exponent.len()));
        (f.mul(&root, &root) == *square).then_some(root)
    }

    /// The leftmost bits of a digest as an element of the scalar field.
    fn digest(&self, digest: &[u8]) -> Number {
        // All orders but that of P-521 have a multiple of 8 bits, and no
        // digest is as long as the order of P-521.
        self.order.reduce(&digest[..digest.len().min(self.order.bits().div_ceil(8))])
    }
}

impl Curve {
    /// All curves.
    pub const ALL: [Self; 6] =
        [Self::P256, Self::P384, Self::P521, Self::BrainpoolP256, Self::BrainpoolP384, Self::BrainpoolP512];

    fn parameters(self) -> Option<&'static Parameters> {
        static CACHE: [OnceLock<Option<Parameters>>; 6] = [const { OnceLock::new() }; 6];
        let (slot, constants) = match self {
            Self::P256 => (0, &constants::P256),
            Self::P384 => (1, &constants::P384),
            Self::P521 => (2, &constants::P521),
            Self::BrainpoolP256 => (3, &constants::BRAINPOOL_P256),
            Self::BrainpoolP384 => (4, &constants::BRAINPOOL_P384),
            Self::BrainpoolP512 => (5, &constants::BRAINPOOL_P512),
        };
        CACHE[slot].get_or_init(|| Parameters::new(constants)).as_ref()
    }

    /// Length of coordinates, private keys and signature halves in bytes.
    #[must_use]
    pub const fn size(self) -> usize {
        match self {
            Self::P256 | Self::BrainpoolP256 => 32,
            Self::P384 | Self::BrainpoolP384 => 48,
            Self::BrainpoolP512 => 64,
            Self::P521 => 66,
        }
    }
}

/// An ECDSA signature (r, s): big-endian numbers, with [`Curve::size`] bytes
/// when created here. Leading zeros do not matter for verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// The x coordinate of the random point modulo the order.
    pub r: Vec<u8>,
    /// The proof.
    pub s: Vec<u8>,
}

/// A public key: a point on a curve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    curve: Curve,
    x: Vec<u8>,
    y: Vec<u8>,
}

impl PublicKey {
    /// Parses an uncompressed or compressed point (SEC 1 2.3.4) and checks
    /// that it is on the curve.
    #[must_use]
    pub fn from_bytes(curve: Curve, bytes: &[u8]) -> Option<Self> {
        let parameters = curve.parameters()?;
        let field = &parameters.field;
        let (&form, rest) = bytes.split_first()?;
        let size = curve.size();
        let (x, y) = match form {
            4 if rest.len() == 2 * size => {
                let (x, y) = (field.parse(&rest[..size])?, field.parse(&rest[size..])?);
                if field.mul(&y, &y) != parameters.right_side(&x) {
                    return None;
                }
                (x, y)
            }
            2 | 3 if rest.len() == size => {
                let x = field.parse(rest)?;
                let root = parameters.root(&parameters.right_side(&x))?;
                let odd = field.leave(&root)[0] & 1 == 1;
                (x, if odd == (form == 3) { root } else { field.sub(&field.zero(), &root) })
            }
            _ => return None,
        };
        Some(Self { curve, x: to_be(&field.leave(&x), size), y: to_be(&field.leave(&y), size) })
    }

    /// The uncompressed point.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        [&[4][..], &self.x, &self.y].concat()
    }

    /// The curve.
    #[must_use]
    pub fn curve(&self) -> Curve {
        self.curve
    }

    /// Checks a signature of a message digest (FIPS 186-5 6.4.2).
    #[must_use]
    pub fn verify(&self, digest: &[u8], signature: &Signature) -> bool {
        self.check(digest, signature).unwrap_or(false)
    }

    fn check(&self, digest: &[u8], signature: &Signature) -> Option<bool> {
        let parameters = self.curve.parameters()?;
        let (field, order) = (&parameters.field, &parameters.order);
        let scalar = |bytes: &[u8]| order.parse(bytes).filter(|n| !is_zero(n));
        let (r, s) = (scalar(&signature.r)?, scalar(&signature.s)?);
        let w = order.invert(&s);
        let size = self.curve.size();
        let factor = |v: &Number| to_be(&order.leave(&order.mul(v, &w)), size);
        let point = [field.parse(&self.x)?, field.parse(&self.y)?, field.one()];
        let sum = parameters.combine(&factor(&parameters.digest(digest)), &factor(&r), &point);
        let (x, _) = parameters.affine(&sum)?;
        Some(order.reduce(&to_be(&x, size)) == r)
    }
}

/// A private key.
#[derive(Clone)]
pub struct PrivateKey {
    curve: Curve,
    secret: Vec<u8>,
}

impl std::fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PrivateKey({:?}, ..)", self.curve)
    }
}

impl PrivateKey {
    /// A key from its big-endian number, which shall be between 0 and the
    /// order of the curve.
    #[must_use]
    pub fn from_bytes(curve: Curve, secret: &[u8]) -> Option<Self> {
        let order = &curve.parameters()?.order;
        let number = from_be(secret, order.limbs())?;
        (!is_zero(&number) && less(&number, order.number()))
            .then(|| Self { curve, secret: to_be(&number, curve.size()) })
    }

    /// The curve.
    #[must_use]
    pub fn curve(&self) -> Curve {
        self.curve
    }

    /// The public key.
    #[must_use]
    pub fn public_key(&self) -> Option<PublicKey> {
        let parameters = self.curve.parameters()?;
        let (x, y) = parameters.affine(&parameters.multiply(&self.secret, &parameters.generator))?;
        let size = self.curve.size();
        Some(PublicKey { curve: self.curve, x: to_be(&x, size), y: to_be(&y, size) })
    }

    /// A new random key.
    #[must_use]
    pub fn generate(curve: Curve, random: &mut crate::Random) -> Option<Self> {
        let order = &curve.parameters()?.order;
        (0..1000).find_map(|_| {
            let mut secret = vec![0; curve.size()];
            random.fill(&mut secret);
            shift_right(&mut secret, 8 * curve.size() - order.bits());
            Self::from_bytes(curve, &secret)
        })
    }

    /// The secret shared with the owner of `other`: the x coordinate of the
    /// common point (SP 800-56A 5.7.1.2). `None` if the keys belong to
    /// different curves.
    #[must_use]
    pub fn agree(&self, other: &PublicKey) -> Option<Vec<u8>> {
        if self.curve != other.curve {
            return None;
        }
        let parameters = self.curve.parameters()?;
        let field = &parameters.field;
        let point = [field.parse(&other.x)?, field.parse(&other.y)?, field.one()];
        let (x, _) = parameters.affine(&parameters.multiply(&self.secret, &point))?;
        Some(to_be(&x, self.curve.size()))
    }

    /// Signs a message digest. The secret number is derived from key and
    /// digest with `hash` (RFC 6979), so no random source is needed and the
    /// result is reproducible. `None` does not occur in practice.
    #[must_use]
    pub fn sign(&self, hash: Hash, digest: &[u8]) -> Option<Signature> {
        let parameters = self.curve.parameters()?;
        let order = &parameters.order;
        let size = self.curve.size();
        let z = parameters.digest(digest);
        let secret = order.parse(&self.secret)?;
        // RFC 6979 3.2.
        let seed = [&self.secret[..], &to_be(&order.leave(&z), size)].concat();
        let (mut v, mut k) = (vec![1; hash.size()], vec![0; hash.size()]);
        for step in [0, 1] {
            k = hash.hmac(&k, &[&v, &[step], &seed]);
            v = hash.hmac(&k, &[&v]);
        }
        for _ in 0..64 {
            let mut candidate = Vec::new();
            while candidate.len() < size {
                v = hash.hmac(&k, &[&v]);
                candidate.extend_from_slice(&v);
            }
            candidate.truncate(size);
            shift_right(&mut candidate, 8 * size - order.bits());
            if let Some(nonce) = order.parse(&candidate).filter(|n| !is_zero(n)) {
                let (x, _) = parameters.affine(&parameters.multiply(&candidate, &parameters.generator))?;
                let r = order.reduce(&to_be(&x, size));
                let s = order.mul(&order.invert(&nonce), &order.add(&z, &order.mul(&r, &secret)));
                if !is_zero(&r) && !is_zero(&s) {
                    return Some(Signature { r: to_be(&order.leave(&r), size), s: to_be(&order.leave(&s), size) });
                }
            }
            k = hash.hmac(&k, &[&v, &[0]]);
            v = hash.hmac(&k, &[&v]);
        }
        None
    }
}

/// Shifts a big-endian number by fewer than 8 bits.
fn shift_right(bytes: &mut [u8], bits: usize) {
    let mut carry = 0;
    for byte in bytes {
        let wide = u16::from(carry) << 8 | u16::from(*byte);
        carry = *byte;
        *byte = (wide >> bits) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex, unhex};

    /// Keys and signatures of OpenSSL; deterministic signatures of the
    /// Python package ecdsa.
    #[test]
    fn vectors() {
        let hashes = [Hash::Sha256, Hash::Sha384, Hash::Sha512];
        for line in include_str!("../../../tests/fixtures/crypto/ecdsa.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let curve = Curve::ALL[f[0].parse::<usize>().unwrap()];
            let key = PrivateKey::from_bytes(curve, &unhex(f[1])).unwrap();
            let public = key.public_key().unwrap();
            assert_eq!(hex(&public.to_bytes()), f[2], "{curve:?}");
            assert_eq!(PublicKey::from_bytes(curve, &unhex(f[2])).unwrap(), public);
            let digest = unhex(f[3]);
            let split = |text: &str| {
                let bytes = unhex(text);
                let (r, s) = bytes.split_at(curve.size());
                Signature { r: r.to_vec(), s: s.to_vec() }
            };
            let signature = split(f[4]);
            assert!(public.verify(&digest, &signature), "{curve:?}");
            for i in [0, curve.size() - 1] {
                let mut bad = signature.clone();
                bad.s[i] ^= 1;
                assert!(!public.verify(&digest, &bad));
                let mut bad = signature.clone();
                bad.r[i] ^= 1;
                assert!(!public.verify(&digest, &bad));
            }
            let mut other = digest.clone();
            other[0] ^= 1;
            assert!(!public.verify(&other, &signature));
            let hash = hashes.into_iter().find(|h| h.size() == digest.len()).unwrap();
            assert_eq!(key.sign(hash, &digest).unwrap(), split(f[5]), "{curve:?}");
        }
    }

    /// Secrets computed with the package cryptography.
    #[test]
    fn agreement() {
        let mut random = crate::Random::from_seed(b"agreement");
        for line in include_str!("../../../tests/fixtures/crypto/ecdh.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let curve = Curve::ALL[f[0].parse::<usize>().unwrap()];
            let key = PrivateKey::from_bytes(curve, &unhex(f[1])).unwrap();
            let other = PublicKey::from_bytes(curve, &unhex(f[2])).unwrap();
            assert_eq!(hex(&key.agree(&other).unwrap()), f[3], "{curve:?}");
            let new = PrivateKey::generate(curve, &mut random).unwrap();
            assert_eq!(new.agree(&key.public_key().unwrap()), key.agree(&new.public_key().unwrap()));
            let foreign = if curve == Curve::P256 { Curve::P384 } else { Curve::P256 };
            assert!(PrivateKey::generate(foreign, &mut random).unwrap().agree(&other).is_none());
        }
    }

    #[test]
    fn points() {
        for curve in Curve::ALL {
            let key = PrivateKey::from_bytes(curve, &[7]).unwrap();
            let public = key.public_key().unwrap();
            let mut bytes = public.to_bytes();
            let compressed = [&[2 + (bytes[bytes.len() - 1] & 1)], &public.x[..]].concat();
            assert_eq!(PublicKey::from_bytes(curve, &compressed).unwrap(), public, "{curve:?}");
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
            assert!(PublicKey::from_bytes(curve, &bytes).is_none(), "not on the curve");
            assert!(PublicKey::from_bytes(curve, &bytes[..last]).is_none());
            assert!(PublicKey::from_bytes(curve, &[0]).is_none(), "infinity");
            assert!(PublicKey::from_bytes(curve, &[]).is_none());
            let order = &curve.parameters().unwrap().order;
            assert!(PrivateKey::from_bytes(curve, &[0]).is_none());
            assert!(PrivateKey::from_bytes(curve, &order.minus(0)).is_none());
            let zero = Signature { r: vec![0], s: vec![0] };
            assert!(!public.verify(&[1; 32], &zero));
            // s + order is not accepted.
            let signature = key.sign(Hash::Sha256, &[1; 32]).unwrap();
            let mut s = from_be(&signature.s, order.limbs()).unwrap();
            if !add_assign(&mut s, order.number()) {
                assert!(!public.verify(&[1; 32], &Signature { r: signature.r, s: to_be(&s, 8 * s.len()) }));
            }
        }
        assert!(!format!("{:?}", PrivateKey::from_bytes(Curve::P256, &[77]).unwrap()).contains("77"));
    }
}
