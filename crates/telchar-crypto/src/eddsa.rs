//! Ed25519 and Ed448 (RFC 8032), as used by ISO/TS 32002.

use crate::modular::{Modulus, Number, from_be, is_zero, less, to_be};
use crate::sha2::sha512;
use crate::sha3::shake256;
use std::sync::OnceLock;

/// The two Edwards curves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdwardsCurve {
    /// Ed25519 with SHA-512.
    Ed25519,
    /// Ed448 with SHAKE256.
    Ed448,
}

type Point = [Number; 3];

struct Parameters {
    field: Modulus,
    order: Modulus,
    a: Number,
    d: Number,
    base: Point,
    /// The exponent for square roots.
    root: Vec<u8>,
    /// The square root of -1, if roots may need it as a factor.
    correction: Option<Number>,
}

fn bytes(digits: &str) -> Vec<u8> {
    let digit = |b: u8| char::from(b).to_digit(16).unwrap_or(0) as u8;
    digits.as_bytes().as_chunks::<2>().0.iter().map(|[a, b]| digit(*a) << 4 | digit(*b)).collect()
}

impl EdwardsCurve {
    /// Length of keys and of each half of a signature.
    #[must_use]
    pub const fn size(self) -> usize {
        match self {
            Self::Ed25519 => 32,
            Self::Ed448 => 57,
        }
    }

    fn parameters(self) -> Option<&'static Parameters> {
        static CACHE: [OnceLock<Option<Parameters>>; 2] = [const { OnceLock::new() }; 2];
        match self {
            Self::Ed25519 => CACHE[0].get_or_init(Parameters::ed25519),
            Self::Ed448 => CACHE[1].get_or_init(Parameters::ed448),
        }
        .as_ref()
    }

    /// The hash function of the scheme with its prefix.
    fn hash(self, parts: &[&[u8]]) -> Vec<u8> {
        match self {
            Self::Ed25519 => sha512(&parts.concat()).to_vec(),
            Self::Ed448 => shake256(&[&[&b"SigEd448\0\0"[..]], parts].concat(), 114),
        }
    }
}

impl Parameters {
    fn ed25519() -> Option<Self> {
        let ff = "ff".repeat(30);
        // 2^255 - 19
        let field = Modulus::new(&bytes(&format!("7f{ff}ed")))?;
        let small = |n: u32| field.reduce(&n.to_be_bytes());
        let negative = |n: &Number| field.sub(&field.zero(), n);
        let order = Modulus::new(&bytes("1000000000000000000000000000000014def9dea2f79cd65812631a5cf5d3ed"))?;
        // The base point has y = 4/5 and an even x.
        let y = field.mul(&small(4), &field.invert(&small(5)));
        Self {
            a: negative(&field.one()),
            d: negative(&field.mul(&small(121_665), &field.invert(&small(121_666)))),
            base: [field.zero(), y, field.one()],
            // (p + 3) / 8 = 2^252 - 2
            root: bytes(&format!("0f{ff}fe")),
            // 2^((p - 1) / 4), where the exponent is 2^253 - 5
            correction: Some(field.pow(&small(2), &bytes(&format!("1f{ff}fb")))),
            field,
            order,
        }
        .complete()
    }

    fn ed448() -> Option<Self> {
        // 2^448 - 2^224 - 1
        let field = Modulus::new(&bytes(&format!("{}fe{}", "ff".repeat(27), "ff".repeat(28))))?;
        let y = field.parse(&bytes(concat!(
            "693f46716eb6bc248876203756c9c7624bea73736ca3984087789c1e",
            "05a0c2d73ad3ff1ce67c39c4fdbd132c4ed7c8ad9808795bf230fa14"
        )))?;
        let order = Modulus::new(&bytes(concat!(
            "3fffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "7cca23e9c44edb49aed63690216cc2728dc58f552378c292ab5844f3"
        )))?;
        Self {
            a: field.one(),
            d: field.sub(&field.zero(), &field.reduce(&39_081u32.to_be_bytes())),
            base: [field.zero(), y, field.one()],
            // (p + 1) / 4 = 2^446 - 2^222
            root: bytes(&format!("3f{}c0{}", "ff".repeat(27), "00".repeat(27))),
            correction: None,
            field,
            order,
        }
        .complete()
    }

    /// Computes the x coordinate of the base point, which is even.
    fn complete(mut self) -> Option<Self> {
        self.base[0] = self.recover(&self.base[1], false)?;
        Some(self)
    }

    /// The x coordinate for y (RFC 8032 5.1.3, 5.2.3).
    fn recover(&self, y: &Number, odd: bool) -> Option<Number> {
        let f = &self.field;
        // x^2 = (y^2 - 1) / (d y^2 - a)
        let y2 = f.mul(y, y);
        let square = f.mul(&f.sub(&y2, &f.one()), &f.invert(&f.sub(&f.mul(&self.d, &y2), &self.a)));
        let mut x = f.pow(&square, &self.root);
        if f.mul(&x, &x) != square
            && let Some(correction) = &self.correction
        {
            x = f.mul(&x, correction);
        }
        if f.mul(&x, &x) != square || (odd && is_zero(&x)) {
            return None;
        }
        let flip = (f.leave(&x)[0] & 1 == 1) != odd;
        Some(if flip { f.sub(&f.zero(), &x) } else { x })
    }

    /// Complete addition on twisted Edwards curves (add-2008-bbjlp).
    fn add(&self, [x1, y1, z1]: &Point, [x2, y2, z2]: &Point) -> Point {
        let f = &self.field;
        let a = f.mul(z1, z2);
        let b = f.mul(&a, &a);
        let (c, d) = (f.mul(x1, x2), f.mul(y1, y2));
        let e = f.mul(&self.d, &f.mul(&c, &d));
        let (minus, plus) = (f.sub(&b, &e), f.add(&b, &e));
        let cross = f.sub(&f.mul(&f.add(x1, y1), &f.add(x2, y2)), &f.add(&c, &d));
        [
            f.mul(&f.mul(&a, &minus), &cross),
            f.mul(&f.mul(&a, &plus), &f.sub(&d, &f.mul(&self.a, &c))),
            f.mul(&minus, &plus),
        ]
    }

    fn multiply(&self, scalar: &[u8], point: &Point) -> Point {
        let mut out = [self.field.zero(), self.field.one(), self.field.one()];
        for bit in scalar.iter().flat_map(|byte| (0..8).rev().map(move |i| byte >> i & 1)) {
            out = self.add(&out, &out);
            let sum = self.add(&out, point);
            out = std::array::from_fn(|i| Modulus::select(bit == 1, &out[i], &sum[i]));
        }
        out
    }

    fn encode(&self, [x, y, z]: &Point, size: usize) -> Vec<u8> {
        let inverse = self.field.invert(z);
        let affine = |v| self.field.leave(&self.field.mul(v, &inverse));
        let mut out = to_be(&affine(y), size);
        out.reverse();
        out[size - 1] |= (affine(x)[0] as u8 & 1) << 7;
        out
    }

    fn decode(&self, encoded: &[u8]) -> Option<Point> {
        let mut big: Vec<u8> = encoded.iter().rev().copied().collect();
        let odd = big.first()? & 0x80 != 0;
        big[0] &= 0x7f;
        let y = self.field.parse(&big)?;
        Some([self.recover(&y, odd)?, y, self.field.one()])
    }

    /// A little-endian number modulo the order.
    fn scalar(&self, little: &[u8]) -> Number {
        let big: Vec<u8> = little.iter().rev().copied().collect();
        self.order.reduce(&big)
    }

    fn scalar_bytes(&self, scalar: &Number) -> Vec<u8> {
        to_be(&self.order.leave(scalar), 8 * self.order.limbs())
    }
}

/// Checks a signature of `message` with a public key of the curve's size.
#[must_use]
pub fn verify(curve: EdwardsCurve, public: &[u8], message: &[u8], signature: &[u8]) -> bool {
    check(curve, public, message, signature).unwrap_or(false)
}

fn check(curve: EdwardsCurve, public: &[u8], message: &[u8], signature: &[u8]) -> Option<bool> {
    let size = curve.size();
    if public.len() != size || signature.len() != 2 * size {
        return None;
    }
    let parameters = curve.parameters()?;
    let (r, s) = signature.split_at(size);
    let key = parameters.decode(public)?;
    let s: Vec<u8> = s.iter().rev().copied().collect();
    let number = from_be(&s, parameters.order.limbs())?;
    if !less(&number, parameters.order.number()) {
        return None;
    }
    // S B = R + k A, or R = S B + k (-A).
    let k = parameters.scalar(&curve.hash(&[r, public, message]));
    let negative = [parameters.field.sub(&parameters.field.zero(), &key[0]), key[1].clone(), key[2].clone()];
    let sum = parameters
        .add(&parameters.multiply(&s, &parameters.base), &parameters.multiply(&parameters.scalar_bytes(&k), &negative));
    Some(parameters.encode(&sum, size) == r)
}

/// Whether the bytes are the encoding of a point.
#[must_use]
pub fn is_public_key(curve: EdwardsCurve, public: &[u8]) -> bool {
    public.len() == curve.size() && curve.parameters().is_some_and(|p| p.decode(public).is_some())
}

/// A private key.
#[derive(Clone)]
pub struct PrivateKey {
    curve: EdwardsCurve,
    scalar: Vec<u8>,
    prefix: Vec<u8>,
    public: Vec<u8>,
}

impl std::fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PrivateKey({:?}, ..)", self.curve)
    }
}

impl PrivateKey {
    /// A key from its secret bytes, which have the curve's size.
    #[must_use]
    pub fn from_bytes(curve: EdwardsCurve, secret: &[u8]) -> Option<Self> {
        let size = curve.size();
        if secret.len() != size {
            return None;
        }
        let digest = match curve {
            EdwardsCurve::Ed25519 => sha512(secret).to_vec(),
            EdwardsCurve::Ed448 => shake256(&[secret], 114),
        };
        let (scalar, prefix) = digest.split_at(size);
        let mut scalar = scalar.to_vec();
        match curve {
            EdwardsCurve::Ed25519 => {
                scalar[0] &= 0xf8;
                scalar[31] = scalar[31] & 0x7f | 0x40;
            }
            EdwardsCurve::Ed448 => {
                scalar[0] &= 0xfc;
                scalar[55] |= 0x80;
                scalar[56] = 0;
            }
        }
        scalar.reverse();
        let parameters = curve.parameters()?;
        let public = parameters.encode(&parameters.multiply(&scalar, &parameters.base), size);
        Some(Self { curve, scalar, prefix: prefix.to_vec(), public })
    }

    /// The curve.
    #[must_use]
    pub fn curve(&self) -> EdwardsCurve {
        self.curve
    }

    /// The public key.
    #[must_use]
    pub fn public_key(&self) -> &[u8] {
        &self.public
    }

    /// Signs a message (not its digest).
    #[must_use]
    pub fn sign(&self, message: &[u8]) -> Option<Vec<u8>> {
        let parameters = self.curve.parameters()?;
        let order = &parameters.order;
        let size = self.curve.size();
        let r = parameters.scalar(&self.curve.hash(&[&self.prefix, message]));
        let mut out = parameters.encode(&parameters.multiply(&parameters.scalar_bytes(&r), &parameters.base), size);
        let k = parameters.scalar(&self.curve.hash(&[&out, &self.public, message]));
        let s = order.add(&r, &order.mul(&k, &order.reduce(&self.scalar)));
        let mut s = to_be(&order.leave(&s), size);
        s.reverse();
        out.extend_from_slice(&s);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex, unhex};

    /// Keys and signatures of OpenSSL.
    #[test]
    fn vectors() {
        for line in include_str!("../../../tests/fixtures/crypto/eddsa.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let curve = if f[0] == "255" { EdwardsCurve::Ed25519 } else { EdwardsCurve::Ed448 };
            let key = PrivateKey::from_bytes(curve, &unhex(f[1])).unwrap();
            assert_eq!(hex(key.public_key()), f[2], "{curve:?}");
            let message = unhex(f[3]);
            let signature = key.sign(&message).unwrap();
            assert_eq!(hex(&signature), f[4], "{curve:?}");
            assert!(verify(curve, key.public_key(), &message, &signature));
            for i in [0, curve.size() - 1, curve.size(), 2 * curve.size() - 2] {
                let mut bad = signature.clone();
                bad[i] ^= 4;
                assert!(!verify(curve, key.public_key(), &message, &bad), "{curve:?} {i}");
            }
            assert!(!verify(curve, key.public_key(), &[&message[..], b"x"].concat(), &signature));
            assert!(!verify(curve, &key.public_key()[1..], &message, &signature));
        }
    }

    /// RFC 8032 7.1 TEST 1, and encodings that are no points.
    #[test]
    fn public_keys() {
        let secret = unhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        assert_eq!(
            hex(PrivateKey::from_bytes(EdwardsCurve::Ed25519, &secret).unwrap().public_key()),
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
        );
        assert!(PrivateKey::from_bytes(EdwardsCurve::Ed448, &secret).is_none());
        assert!(is_public_key(EdwardsCurve::Ed25519, &[0; 32]));
        assert!(!is_public_key(EdwardsCurve::Ed25519, &[0xff; 32]), "y is not reduced");
        let mut other = [0; 32];
        other[0] = 2;
        assert!(!is_public_key(EdwardsCurve::Ed25519, &other), "no point has this y");
    }
}
