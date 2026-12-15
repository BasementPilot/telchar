//! Arithmetic modulo odd numbers in Montgomery form.
//!
//! Numbers are vectors of 64-bit limbs, least significant first, with the
//! length of the modulus.

pub(crate) type Number = Vec<u64>;

/// Limbs of a big-endian number; `None` if it needs more than `limbs`.
pub(crate) fn from_be(bytes: &[u8], limbs: usize) -> Option<Number> {
    let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
    let bytes = &bytes[start..];
    if bytes.len() > limbs * 8 {
        return None;
    }
    let mut out = vec![0; limbs];
    for (i, &byte) in bytes.iter().rev().enumerate() {
        out[i / 8] |= u64::from(byte) << (8 * (i % 8));
    }
    Some(out)
}

/// Big-endian bytes, padded or cut to `length`.
pub(crate) fn to_be(number: &[u64], length: usize) -> Vec<u8> {
    let byte = |i: usize| number.get(i / 8).map_or(0, |limb| (limb >> (8 * (i % 8))) as u8);
    (0..length).rev().map(byte).collect()
}

pub(crate) fn is_zero(number: &[u64]) -> bool {
    number.iter().fold(0, |acc, limb| acc | limb) == 0
}

/// `a < b` for numbers of equal length.
pub(crate) fn less(a: &[u64], b: &[u64]) -> bool {
    a.iter().rev().cmp(b.iter().rev()).is_lt()
}

pub(crate) fn add_assign(a: &mut [u64], b: &[u64]) -> bool {
    let mut carry = false;
    for (x, y) in a.iter_mut().zip(b) {
        let (sum, c1) = x.overflowing_add(*y);
        let (sum, c2) = sum.overflowing_add(u64::from(carry));
        (*x, carry) = (sum, c1 | c2);
    }
    carry
}

fn sub_assign(a: &mut [u64], b: &[u64]) -> bool {
    let mut borrow = false;
    for (x, y) in a.iter_mut().zip(b) {
        let (difference, b1) = x.overflowing_sub(*y);
        let (difference, b2) = difference.overflowing_sub(u64::from(borrow));
        (*x, borrow) = (difference, b1 | b2);
    }
    borrow
}

/// `out + a * b` without reduction; `out` has the length of both together.
pub(crate) fn multiply_add(out: &mut [u64], a: &[u64], b: &[u64]) {
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0u128;
        for (slot, &y) in out[i..].iter_mut().zip(b.iter().chain(std::iter::repeat(&0))) {
            carry += u128::from(*slot) + u128::from(x) * u128::from(y);
            *slot = carry as u64;
            carry >>= 64;
        }
    }
}

/// An odd modulus greater than 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Modulus {
    n: Number,
    /// `-n^-1` modulo 2^64.
    inverse: u64,
    /// 1 in Montgomery form.
    one: Number,
    /// R^2 modulo n, where R = 2^(64 * limbs).
    square: Number,
}

impl Modulus {
    pub(crate) fn new(bytes: &[u8]) -> Option<Self> {
        let start = bytes.iter().position(|&b| b != 0)?;
        let bytes = &bytes[start..];
        let n = from_be(bytes, bytes.len().div_ceil(8))?;
        if n[0] & 1 == 0 || bytes == [1] {
            return None;
        }
        // Newton's iteration doubles the number of correct bits.
        let inverse = (0..6).fold(1u64, |x, _| x.wrapping_mul(2u64.wrapping_sub(n[0].wrapping_mul(x))));
        let mut modulus = Self { inverse: inverse.wrapping_neg(), one: Vec::new(), square: Vec::new(), n };
        let mut power = vec![0; modulus.n.len()];
        power[0] = 1;
        let bits = 64 * modulus.n.len();
        for i in 0..2 * bits {
            if i == bits {
                modulus.one.clone_from(&power);
            }
            power = modulus.add(&power, &power);
        }
        modulus.square = power;
        Some(modulus)
    }

    pub(crate) fn limbs(&self) -> usize {
        self.n.len()
    }

    pub(crate) fn number(&self) -> &[u64] {
        &self.n
    }

    pub(crate) fn bits(&self) -> usize {
        64 * self.n.len() - self.n.last().map_or(0, |limb| limb.leading_zeros() as usize)
    }

    /// The modulus minus a small number, as exponent.
    pub(crate) fn minus(&self, small: u64) -> Vec<u8> {
        let mut out = self.n.clone();
        let mut other = vec![0; out.len()];
        other[0] = small;
        sub_assign(&mut out, &other);
        to_be(&out, 8 * self.n.len())
    }

    pub(crate) fn one(&self) -> Number {
        self.one.clone()
    }

    pub(crate) fn zero(&self) -> Number {
        vec![0; self.n.len()]
    }

    /// Takes `b` if `choice`, without a branch.
    pub(crate) fn select(choice: bool, a: &[u64], b: &[u64]) -> Number {
        let mask = std::hint::black_box(u64::from(choice)).wrapping_neg();
        a.iter().zip(b).map(|(x, y)| x ^ (mask & (x ^ y))).collect()
    }

    /// Subtracts the modulus if `carry` or if the number is not smaller.
    fn reduce_once(&self, number: Number, carry: bool) -> Number {
        let mut reduced = number.clone();
        let borrow = sub_assign(&mut reduced, &self.n);
        Self::select(carry | !borrow, &number, &reduced)
    }

    pub(crate) fn add(&self, a: &[u64], b: &[u64]) -> Number {
        let mut out = a.to_vec();
        let carry = add_assign(&mut out, b);
        self.reduce_once(out, carry)
    }

    pub(crate) fn sub(&self, a: &[u64], b: &[u64]) -> Number {
        let mut out = a.to_vec();
        let borrow = sub_assign(&mut out, b);
        let mut corrected = out.clone();
        add_assign(&mut corrected, &self.n);
        Self::select(borrow, &out, &corrected)
    }

    /// `a * b / R`. One factor may be any number below R.
    pub(crate) fn mul(&self, a: &[u64], b: &[u64]) -> Number {
        let size = self.n.len();
        let mut t = vec![0u64; size + 2];
        for &x in a {
            let mut carry = 0u128;
            for (slot, &y) in t.iter_mut().zip(b) {
                carry += u128::from(*slot) + u128::from(x) * u128::from(y);
                *slot = carry as u64;
                carry >>= 64;
            }
            carry += u128::from(t[size]);
            (t[size], t[size + 1]) = (carry as u64, (carry >> 64) as u64);
            let m = t[0].wrapping_mul(self.inverse);
            let mut carry = (u128::from(t[0]) + u128::from(m) * u128::from(self.n[0])) >> 64;
            for j in 1..size {
                carry += u128::from(t[j]) + u128::from(m) * u128::from(self.n[j]);
                t[j - 1] = carry as u64;
                carry >>= 64;
            }
            carry += u128::from(t[size]);
            t[size - 1] = carry as u64;
            t[size] = t[size + 1] + (carry >> 64) as u64;
        }
        let carry = t[size] != 0;
        t.truncate(size);
        self.reduce_once(t, carry)
    }

    pub(crate) fn enter(&self, number: &[u64]) -> Number {
        self.mul(number, &self.square)
    }

    pub(crate) fn leave(&self, number: &[u64]) -> Number {
        let mut one = self.zero();
        one[0] = 1;
        self.mul(number, &one)
    }

    /// Any big-endian number modulo n, in Montgomery form.
    pub(crate) fn reduce(&self, bytes: &[u8]) -> Number {
        let size = 8 * self.n.len();
        let first = bytes.len() % size;
        let mut out = self.zero();
        let rest = bytes[first..].chunks(size);
        for chunk in std::iter::once(&bytes[..first]).chain(rest) {
            let chunk = from_be(chunk, self.n.len()).unwrap_or_default();
            // out * R + chunk, all in Montgomery form.
            out = self.add(&self.mul(&out, &self.square), &self.enter(&chunk));
        }
        out
    }

    /// A big-endian number that shall be smaller than the modulus, in
    /// Montgomery form.
    pub(crate) fn parse(&self, bytes: &[u8]) -> Option<Number> {
        let number = from_be(bytes, self.n.len())?;
        less(&number, &self.n).then(|| self.enter(&number))
    }

    /// `base` to a big-endian exponent. The sequence of operations depends
    /// only on the length of the exponent.
    pub(crate) fn pow(&self, base: &[u64], exponent: &[u8]) -> Number {
        let mut table = vec![self.one()];
        for i in 1..16 {
            table.push(self.mul(&table[i - 1], base));
        }
        let mut out = self.one();
        for nibble in exponent.iter().flat_map(|b| [b >> 4, b & 15]) {
            for _ in 0..4 {
                out = self.mul(&out, &out);
            }
            let mut factor = self.zero();
            for (i, entry) in table.iter().enumerate() {
                factor = Self::select(i == usize::from(nibble), &factor, entry);
            }
            out = self.mul(&out, &factor);
        }
        out
    }

    /// The inverse modulo a prime (Fermat).
    pub(crate) fn invert(&self, number: &[u64]) -> Number {
        self.pow(number, &self.minus(2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small(modulus: &Modulus, value: u64) -> Number {
        modulus.reduce(&value.to_be_bytes())
    }

    #[test]
    fn small_moduli() {
        for n in [3u64, 5, 97, 65537, 0xffff_ffff_ffff_ffc5] {
            let m = Modulus::new(&n.to_be_bytes()).unwrap();
            assert_eq!(m.bits(), 64 - n.leading_zeros() as usize);
            for a in [0u64, 1, 2, 50, n - 1, n / 2, u64::MAX] {
                for b in [0u64, 1, 3, n - 1, n / 3] {
                    let (x, y) = (small(&m, a), small(&m, b));
                    let wide = |v: u128| (v % u128::from(n)) as u64;
                    let (a, b) = (u128::from(a) % u128::from(n), u128::from(b));
                    assert_eq!(m.leave(&m.mul(&x, &y)), [wide(a * b)]);
                    assert_eq!(m.leave(&m.add(&x, &y)), [wide(a + b)]);
                    assert_eq!(m.leave(&m.sub(&x, &y)), [wide(a + u128::from(n) - b)]);
                }
                if u128::from(a) % u128::from(n) != 0 {
                    assert_eq!(m.mul(&m.invert(&small(&m, a)), &small(&m, a)), m.one());
                }
            }
        }
        assert!(Modulus::new(&[4]).is_none() && Modulus::new(&[0, 1]).is_none() && Modulus::new(&[]).is_none());
    }

    #[test]
    fn bytes() {
        let m = Modulus::new(&[0xff; 24]).unwrap();
        assert!(m.parse(&[0xff; 24]).is_none());
        assert!(m.parse(&[0xfe; 24]).is_some());
        assert!(from_be(&[1; 25], 3).is_none());
        assert_eq!(to_be(&from_be(&[0, 0, 1, 2], 1).unwrap(), 3), [0, 1, 2]);
        // 2^192 - 1 = 0, so 2^192 = 1.
        let mut power = vec![0; 25];
        power[0] = 1;
        assert_eq!(m.reduce(&power), m.one());
        assert!(is_zero(&m.reduce(&[0xff; 48])));
    }
}
