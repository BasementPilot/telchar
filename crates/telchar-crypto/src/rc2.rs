//! RC2 (RFC 2268) with CBC decryption, for reading old key files and
//! encrypted keys of existing PDF files only.

/// The first 256 distinct digits of pi, as a permutation.
const PI: [u8; 256] = [
    0xd9, 0x78, 0xf9, 0xc4, 0x19, 0xdd, 0xb5, 0xed, 0x28, 0xe9, 0xfd, 0x79, 0x4a, 0xa0, 0xd8, 0x9d, 0xc6, 0x7e, 0x37,
    0x83, 0x2b, 0x76, 0x53, 0x8e, 0x62, 0x4c, 0x64, 0x88, 0x44, 0x8b, 0xfb, 0xa2, 0x17, 0x9a, 0x59, 0xf5, 0x87, 0xb3,
    0x4f, 0x13, 0x61, 0x45, 0x6d, 0x8d, 0x09, 0x81, 0x7d, 0x32, 0xbd, 0x8f, 0x40, 0xeb, 0x86, 0xb7, 0x7b, 0x0b, 0xf0,
    0x95, 0x21, 0x22, 0x5c, 0x6b, 0x4e, 0x82, 0x54, 0xd6, 0x65, 0x93, 0xce, 0x60, 0xb2, 0x1c, 0x73, 0x56, 0xc0, 0x14,
    0xa7, 0x8c, 0xf1, 0xdc, 0x12, 0x75, 0xca, 0x1f, 0x3b, 0xbe, 0xe4, 0xd1, 0x42, 0x3d, 0xd4, 0x30, 0xa3, 0x3c, 0xb6,
    0x26, 0x6f, 0xbf, 0x0e, 0xda, 0x46, 0x69, 0x07, 0x57, 0x27, 0xf2, 0x1d, 0x9b, 0xbc, 0x94, 0x43, 0x03, 0xf8, 0x11,
    0xc7, 0xf6, 0x90, 0xef, 0x3e, 0xe7, 0x06, 0xc3, 0xd5, 0x2f, 0xc8, 0x66, 0x1e, 0xd7, 0x08, 0xe8, 0xea, 0xde, 0x80,
    0x52, 0xee, 0xf7, 0x84, 0xaa, 0x72, 0xac, 0x35, 0x4d, 0x6a, 0x2a, 0x96, 0x1a, 0xd2, 0x71, 0x5a, 0x15, 0x49, 0x74,
    0x4b, 0x9f, 0xd0, 0x5e, 0x04, 0x18, 0xa4, 0xec, 0xc2, 0xe0, 0x41, 0x6e, 0x0f, 0x51, 0xcb, 0xcc, 0x24, 0x91, 0xaf,
    0x50, 0xa1, 0xf4, 0x70, 0x39, 0x99, 0x7c, 0x3a, 0x85, 0x23, 0xb8, 0xb4, 0x7a, 0xfc, 0x02, 0x36, 0x5b, 0x25, 0x55,
    0x97, 0x31, 0x2d, 0x5d, 0xfa, 0x98, 0xe3, 0x8a, 0x92, 0xae, 0x05, 0xdf, 0x29, 0x10, 0x67, 0x6c, 0xba, 0xc9, 0xd3,
    0x00, 0xe6, 0xcf, 0xe1, 0x9e, 0xa8, 0x2c, 0x63, 0x16, 0x01, 0x3f, 0x58, 0xe2, 0x89, 0xa9, 0x0d, 0x38, 0x34, 0x1b,
    0xab, 0x33, 0xff, 0xb0, 0xbb, 0x48, 0x0c, 0x5f, 0xb9, 0xb1, 0xcd, 0x2e, 0xc5, 0xf3, 0xdb, 0x47, 0xe5, 0xa5, 0x9c,
    0x77, 0x0a, 0xa6, 0x20, 0x68, 0xfe, 0x7f, 0xc1, 0xad,
];

/// An expanded key.
#[derive(Clone)]
pub struct Rc2 {
    key: [u16; 64],
}

impl std::fmt::Debug for Rc2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rc2(..)")
    }
}

impl Rc2 {
    /// Expands a key of 1 to 128 bytes, of which `bits` (1 to 1024) count.
    #[must_use]
    pub fn new(key: &[u8], bits: usize) -> Option<Self> {
        if !(1..=128).contains(&key.len()) || !(1..=1024).contains(&bits) {
            return None;
        }
        let mut l = [0u8; 128];
        l[..key.len()].copy_from_slice(key);
        let pi = |i: u8| PI[usize::from(i)];
        for i in key.len()..128 {
            l[i] = pi(l[i - 1].wrapping_add(l[i - key.len()]));
        }
        let size = bits.div_ceil(8);
        l[128 - size] = pi(l[128 - size] & 0xff >> (8 * size - bits));
        for i in (0..128 - size).rev() {
            l[i] = pi(l[i + 1] ^ l[i + size]);
        }
        Some(Self { key: std::array::from_fn(|i| u16::from_le_bytes([l[2 * i], l[2 * i + 1]])) })
    }

    fn decrypt_block(&self, block: [u8; 8]) -> [u8; 8] {
        let mut r: [u16; 4] = std::array::from_fn(|i| u16::from_le_bytes([block[2 * i], block[2 * i + 1]]));
        for (round, keys) in self.key.as_chunks::<4>().0.iter().enumerate().rev() {
            for i in (0..4).rev() {
                let (a, b, c) = (r[(i + 3) % 4], r[(i + 2) % 4], r[(i + 1) % 4]);
                r[i] =
                    r[i].rotate_right([1, 2, 3, 5][i]).wrapping_sub(keys[i]).wrapping_sub(a & b).wrapping_sub(!a & c);
            }
            if matches!(round, 5 | 11) {
                for i in (0..4).rev() {
                    r[i] = r[i].wrapping_sub(self.key[usize::from(r[(i + 3) % 4] & 63)]);
                }
            }
        }
        std::array::from_fn(|i| r[i / 2].to_le_bytes()[i % 2])
    }

    /// Decrypts in CBC mode and removes the padding of PKCS #7; `None` if
    /// the length or the padding is wrong.
    #[must_use]
    pub fn decrypt_cbc_padded(&self, iv: &[u8; 8], data: &[u8]) -> Option<Vec<u8>> {
        cbc(iv, data, |block| self.decrypt_block(block))
    }
}

/// CBC decryption with blocks of 8 bytes and the padding of PKCS #7.
pub(crate) fn cbc(iv: &[u8; 8], data: &[u8], decrypt: impl Fn([u8; 8]) -> [u8; 8]) -> Option<Vec<u8>> {
    let (blocks, []) = data.as_chunks::<8>() else { return None };
    let mut previous = iv;
    let mut out = Vec::with_capacity(data.len());
    for block in blocks {
        out.extend(decrypt(*block).iter().zip(previous).map(|(a, b)| a ^ b));
        previous = block;
    }
    let padding = *out.last()?;
    let rest = out.len().checked_sub(usize::from(padding))?;
    if !(1..=8).contains(&padding) || out[rest..].iter().any(|&b| b != padding) {
        return None;
    }
    out.truncate(rest);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex, unhex};

    /// Encrypted with OpenSSL; the key length in bits is eight times that in
    /// bytes there.
    #[test]
    fn vectors() {
        let mut seen: Vec<u8> = PI.to_vec();
        seen.sort_unstable();
        assert!(seen.iter().enumerate().all(|(i, &b)| i == usize::from(b)), "a permutation");
        for line in include_str!("../../../tests/fixtures/crypto/legacy.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            if !f[0].starts_with("rc2") {
                continue;
            }
            let key = unhex(f[1]);
            let cipher = Rc2::new(&key, 8 * key.len()).unwrap();
            let iv = *unhex(f[2]).first_chunk().unwrap();
            assert_eq!(hex(&cipher.decrypt_cbc_padded(&iv, &unhex(f[4])).unwrap()), f[3], "{}", f[0]);
        }
        // RFC 2268 5: 63 effective bits.
        let block = |key: &[u8], bits, data: &str| {
            hex(&Rc2::new(key, bits).unwrap().decrypt_block(*unhex(data).first_chunk().unwrap()))
        };
        assert_eq!(block(&[0; 8], 63, "ebb773f993278eff"), "0000000000000000");
        assert_eq!(block(&[0x88], 64, "61a8a244adacccf0"), "0000000000000000");
        assert!(Rc2::new(&[], 8).is_none() && Rc2::new(&[1], 0).is_none() && Rc2::new(&[1], 1025).is_none());
    }

    #[test]
    fn padding() {
        let plain = |bytes: [u8; 8]| cbc(&[0; 8], &bytes, |b| b);
        assert_eq!(plain([1, 2, 3, 4, 5, 3, 3, 3]).unwrap(), [1, 2, 3, 4, 5]);
        assert_eq!(plain([8; 8]).unwrap(), []);
        for bad in [[0; 8], [9; 8], [1, 2, 3, 4, 5, 2, 3, 3]] {
            assert!(plain(bad).is_none());
        }
        assert!(cbc(&[0; 8], &[], |b| b).is_none());
    }
}
