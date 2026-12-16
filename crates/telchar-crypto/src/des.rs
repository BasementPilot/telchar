//! Triple DES (FIPS 46-3, withdrawn) with CBC decryption, for reading old
//! key files and encrypted keys of existing PDF files only.

type Table = [u8; 64];

/// The S-boxes, row by row.
const BOXES: [Table; 8] = [
    [
        14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12, 11, 9, 5, 3, 8, 4,
        1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9, 1, 7, 5, 11, 3, 14, 10, 0, 6, 13,
    ],
    [
        15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 14, 12, 0, 1, 10, 6, 9, 11, 5, 0,
        14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15, 4, 2, 11, 6, 7, 12, 0, 5, 14, 9,
    ],
    [
        10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5, 14, 12, 11, 15, 1, 13,
        6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6, 9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12,
    ],
    [
        7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2, 12, 1, 10, 14, 9, 10,
        6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10, 1, 13, 8, 9, 4, 5, 11, 12, 7, 2, 14,
    ],
    [
        2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15, 10, 3, 9, 8, 6, 4,
        2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14, 2, 13, 6, 15, 0, 9, 10, 4, 5, 3,
    ],
    [
        12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13, 14, 0, 11, 3, 8, 9,
        14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5, 15, 10, 11, 14, 1, 7, 6, 0, 8, 13,
    ],
    [
        4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5, 12, 2, 15, 8, 6, 1,
        4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4, 10, 7, 9, 5, 0, 15, 14, 2, 3, 12,
    ],
    [
        13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6, 11, 0, 14, 9, 2, 7,
        11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10, 8, 13, 15, 12, 9, 0, 3, 5, 6, 11,
    ],
];

const PERMUTATION: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19, 13, 30, 6, 22, 11, 4,
    25,
];
const CHOICE_1: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60, 52, 44, 36, 63, 55,
    47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 28, 20, 12, 4,
];
const CHOICE_2: [u8; 48] = [
    14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52, 31, 37, 47, 55, 30,
    40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];

/// Picks bits of a number of `width` bits, counted from 1 at the left.
fn permute(value: u64, width: u32, table: impl IntoIterator<Item = u8>) -> u64 {
    table.into_iter().fold(0, |out, bit| out << 1 | value >> (width - u32::from(bit)) & 1)
}

/// The initial permutation: columns from the bottom, even columns first.
fn initial() -> impl Iterator<Item = u8> {
    [58, 60, 62, 64, 57, 59, 61, 63].into_iter().flat_map(|first| (0..8).map(move |row| first - 8 * row))
}

fn schedule(key: [u8; 8]) -> [u64; 16] {
    let chosen = permute(u64::from_be_bytes(key), 64, CHOICE_1);
    let (mut c, mut d) = (chosen >> 28, chosen & 0xfff_ffff);
    std::array::from_fn(|round| {
        let shift = if matches!(round, 0 | 1 | 8 | 15) { 1 } else { 2 };
        let rotate = |half: u64| (half << shift | half >> (28 - shift)) & 0xfff_ffff;
        (c, d) = (rotate(c), rotate(d));
        permute(c << 28 | d, 56, CHOICE_2)
    })
}

fn round(half: u32, key: u64) -> u32 {
    // The expansion takes six neighbouring bits for each S-box.
    let wide = (u64::from(half) << 32 | u64::from(half)).rotate_left(31);
    let out = BOXES.iter().enumerate().fold(0u32, |out, (i, table)| {
        let bits = (wide >> (58 - 4 * i)) & 0x3f ^ (key >> (42 - 6 * i)) & 0x3f;
        let index = bits & 0x20 | (bits & 1) << 4 | bits >> 1 & 0x0f;
        out << 4 | u32::from(table[index as usize])
    });
    permute(u64::from(out), 32, PERMUTATION) as u32
}

/// Triple DES with three keys, or DES with three equal ones.
#[derive(Clone)]
pub struct TripleDes {
    keys: [[u64; 16]; 3],
}

impl std::fmt::Debug for TripleDes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TripleDes(..)")
    }
}

impl TripleDes {
    /// Expands a key of 8 (DES), 16 or 24 bytes; `None` for other lengths.
    /// The parity bits are ignored.
    #[must_use]
    pub fn new(key: &[u8]) -> Option<Self> {
        let parts = key.as_chunks::<8>();
        let [first, second, third] = match parts {
            (&[a], []) => [a, a, a],
            (&[a, b], []) => [a, b, a],
            (&[a, b, c], []) => [a, b, c],
            _ => return None,
        };
        Some(Self { keys: [first, second, third].map(schedule) })
    }

    fn decrypt_block(&self, block: [u8; 8]) -> [u8; 8] {
        let value = permute(u64::from_be_bytes(block), 64, initial());
        let (mut left, mut right) = ((value >> 32) as u32, value as u32);
        for (i, keys) in self.keys.iter().enumerate().rev() {
            for n in 0..16 {
                // The middle step runs in the other direction.
                let key = keys[if i == 1 { n } else { 15 - n }];
                (left, right) = (right, left ^ round(right, key));
            }
            (left, right) = (right, left);
        }
        let mut out = 0;
        let last = u64::from(left) << 32 | u64::from(right);
        for (i, bit) in initial().enumerate() {
            out |= (last >> (63 - i) & 1) << (64 - u32::from(bit));
        }
        out.to_be_bytes()
    }

    /// Decrypts in CBC mode and removes the padding of PKCS #7; `None` if
    /// the length or the padding is wrong.
    #[must_use]
    pub fn decrypt_cbc_padded(&self, iv: &[u8; 8], data: &[u8]) -> Option<Vec<u8>> {
        crate::rc2::cbc(iv, data, |block| self.decrypt_block(block))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex, unhex};

    /// Encrypted with OpenSSL.
    #[test]
    fn vectors() {
        for line in include_str!("../../../tests/fixtures/crypto/legacy.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            if !f[0].starts_with("des") {
                continue;
            }
            let cipher = TripleDes::new(&unhex(f[1])).unwrap();
            let iv = *unhex(f[2]).first_chunk().unwrap();
            let data = unhex(f[4]);
            assert_eq!(hex(&cipher.decrypt_cbc_padded(&iv, &data).unwrap()), f[3], "{}", f[0]);
            assert!(cipher.decrypt_cbc_padded(&iv, &data[1..]).is_none());
        }
        assert!(TripleDes::new(&[0; 7]).is_none() && TripleDes::new(&[0; 32]).is_none());
    }
}
