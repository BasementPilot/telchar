//! AES (FIPS 197) and the CBC mode of NIST SP 800-38A.

/// The block size in bytes.
pub const BLOCK: usize = 16;

const fn double(x: u8) -> u8 {
    (x << 1) ^ (if x & 0x80 != 0 { 0x1b } else { 0 })
}

const fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        a = double(a);
        b >>= 1;
    }
    product
}

/// The S-box: the inverse in GF(2^8) followed by an affine map (5.1.1).
const SBOX: [u8; 256] = {
    let mut table = [0x63; 256];
    // 3 generates the multiplicative group and 0xf6 is its inverse.
    let (mut p, mut inverse) = (1u8, 1u8);
    loop {
        let i = inverse;
        table[p as usize] = i ^ i.rotate_left(1) ^ i.rotate_left(2) ^ i.rotate_left(3) ^ i.rotate_left(4) ^ 0x63;
        p = multiply(p, 3);
        inverse = multiply(inverse, 0xf6);
        if p == 1 {
            break;
        }
    }
    table
};

const INVERSE_SBOX: [u8; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        table[SBOX[i] as usize] = i as u8;
        i += 1;
    }
    table
};

/// SubBytes and MixColumns of one byte in the first row.
static ENCRYPT: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let s = SBOX[i];
        table[i] = u32::from_be_bytes([multiply(s, 2), s, s, multiply(s, 3)]);
        i += 1;
    }
    table
};

/// InvMixColumns of one byte in the first row.
const fn inverse_mix(s: u8) -> u32 {
    u32::from_be_bytes([multiply(s, 14), multiply(s, 9), multiply(s, 13), multiply(s, 11)])
}

/// InvSubBytes and InvMixColumns of one byte in the first row.
static DECRYPT: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = inverse_mix(INVERSE_SBOX[i]);
        i += 1;
    }
    table
};

/// An expanded AES key.
#[derive(Clone)]
pub struct Aes {
    encrypt: Vec<[u32; 4]>,
    decrypt: Vec<[u32; 4]>,
}

impl std::fmt::Debug for Aes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Aes(..)")
    }
}

fn substitute(word: u32) -> u32 {
    u32::from_be_bytes(word.to_be_bytes().map(|b| SBOX[usize::from(b)]))
}

fn load(block: &[u8; BLOCK]) -> [u32; 4] {
    let words = block.as_chunks::<4>().0;
    std::array::from_fn(|i| u32::from_be_bytes(words[i]))
}

fn store(state: [u32; 4]) -> [u8; BLOCK] {
    let mut out = [0; BLOCK];
    for (o, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *o = word.to_be_bytes();
    }
    out
}

/// Runs the rounds. `shift` is the column distance of ShiftRows: 1 for the
/// cipher, 3 for its inverse.
fn rounds(keys: &[[u32; 4]], table: &[u32; 256], last: &[u8; 256], shift: usize, block: &[u8; BLOCK]) -> [u8; BLOCK] {
    let add = |state: [u32; 4], key: &[u32; 4]| -> [u32; 4] { std::array::from_fn(|i| state[i] ^ key[i]) };
    let [first, middle @ .., end] = keys else { return *block };
    let mut state = add(load(block), first);
    let byte = |s: &[u32; 4], column: usize, row: usize| usize::from(s[(column + row * shift) % 4].to_be_bytes()[row]);
    for key in middle {
        let mixed = std::array::from_fn(|c| {
            table[byte(&state, c, 0)]
                ^ table[byte(&state, c, 1)].rotate_right(8)
                ^ table[byte(&state, c, 2)].rotate_right(16)
                ^ table[byte(&state, c, 3)].rotate_right(24)
        });
        state = add(mixed, key);
    }
    let substituted =
        std::array::from_fn(|c| u32::from_be_bytes(std::array::from_fn(|row| last[byte(&state, c, row)])));
    store(add(substituted, end))
}

impl Aes {
    /// Expands a key of 16, 24 or 32 bytes (5.2); `None` for other lengths.
    #[must_use]
    pub fn new(key: &[u8]) -> Option<Self> {
        if !matches!(key.len(), 16 | 24 | 32) {
            return None;
        }
        let nk = key.len() / 4;
        let mut words: Vec<u32> = key.as_chunks::<4>().0.iter().map(|b| u32::from_be_bytes(*b)).collect();
        let mut round_constant = 1u8;
        for i in nk..4 * (nk + 7) {
            let mut t = words[i - 1];
            if i % nk == 0 {
                t = substitute(t.rotate_left(8)) ^ (u32::from(round_constant) << 24);
                round_constant = double(round_constant);
            } else if nk == 8 && i % nk == 4 {
                t = substitute(t);
            }
            words.push(words[i - nk] ^ t);
        }
        let encrypt = words.as_chunks::<4>().0.to_vec();
        // The equivalent inverse cipher (5.3.5).
        let mut decrypt: Vec<[u32; 4]> = encrypt.iter().rev().copied().collect();
        let count = decrypt.len();
        for key in &mut decrypt[1..count - 1] {
            *key = key.map(|word| {
                let bytes = word.to_be_bytes();
                (0..4).fold(0, |acc, row| acc ^ inverse_mix(bytes[row]).rotate_right(8 * row as u32))
            });
        }
        Some(Self { encrypt, decrypt })
    }

    /// Encrypts one block (ECB).
    #[must_use]
    pub fn encrypt_block(&self, block: &[u8; BLOCK]) -> [u8; BLOCK] {
        rounds(&self.encrypt, &ENCRYPT, &SBOX, 1, block)
    }

    /// Decrypts one block (ECB).
    #[must_use]
    pub fn decrypt_block(&self, block: &[u8; BLOCK]) -> [u8; BLOCK] {
        rounds(&self.decrypt, &DECRYPT, &INVERSE_SBOX, 3, block)
    }

    /// CBC encryption without padding; `None` unless `data` consists of
    /// whole blocks.
    #[must_use]
    pub fn encrypt_cbc(&self, iv: &[u8; BLOCK], data: &[u8]) -> Option<Vec<u8>> {
        let (blocks, []) = data.as_chunks::<BLOCK>() else { return None };
        let mut out = Vec::with_capacity(data.len());
        let mut previous = *iv;
        for block in blocks {
            previous = self.encrypt_block(&std::array::from_fn(|i| block[i] ^ previous[i]));
            out.extend_from_slice(&previous);
        }
        Some(out)
    }

    /// CBC decryption without padding; `None` unless `data` consists of
    /// whole blocks.
    #[must_use]
    pub fn decrypt_cbc(&self, iv: &[u8; BLOCK], data: &[u8]) -> Option<Vec<u8>> {
        let (blocks, []) = data.as_chunks::<BLOCK>() else { return None };
        let mut out = Vec::with_capacity(data.len());
        let mut previous = iv;
        for block in blocks {
            let plain = self.decrypt_block(block);
            out.extend(plain.iter().zip(previous).map(|(a, b)| a ^ b));
            previous = block;
        }
        Some(out)
    }

    /// CBC encryption with the padding of RFC 8018: 1 to 16 bytes holding
    /// their own number.
    #[must_use]
    pub fn encrypt_cbc_padded(&self, iv: &[u8; BLOCK], data: &[u8]) -> Vec<u8> {
        let pad = BLOCK - data.len() % BLOCK;
        let mut padded = Vec::with_capacity(data.len() + pad);
        padded.extend_from_slice(data);
        padded.resize(data.len() + pad, pad as u8);
        self.encrypt_cbc(iv, &padded).unwrap_or_default()
    }

    /// Inverse of [`Aes::encrypt_cbc_padded`]; `None` if the length or the
    /// padding is wrong.
    #[must_use]
    pub fn decrypt_cbc_padded(&self, iv: &[u8; BLOCK], data: &[u8]) -> Option<Vec<u8>> {
        let mut out = self.decrypt_cbc(iv, data)?;
        let pad = usize::from(*out.last()?);
        let start = out.len().checked_sub(pad)?;
        if pad == 0 || pad > BLOCK || out[start..].iter().any(|&b| usize::from(b) != pad) {
            return None;
        }
        out.truncate(start);
        Some(out)
    }
}

const WRAP_CHECK: [u8; 8] = [0xa6; 8];

/// AES key wrapping without padding (RFC 3394). `None` if the key is shorter
/// than 16 bytes or its length is no multiple of 8.
#[must_use]
pub fn wrap_key(aes: &Aes, key: &[u8]) -> Option<Vec<u8>> {
    let (chunks, []) = key.as_chunks::<8>() else { return None };
    if chunks.len() < 2 {
        return None;
    }
    let (mut check, mut blocks) = (WRAP_CHECK, chunks.to_vec());
    let mut step = 0u64;
    for _ in 0..6 {
        for block in &mut blocks {
            step += 1;
            let sealed = aes.encrypt_block(&std::array::from_fn(|i| if i < 8 { check[i] } else { block[i - 8] }));
            let counter = step.to_be_bytes();
            check = std::array::from_fn(|i| sealed[i] ^ counter[i]);
            *block = std::array::from_fn(|i| sealed[i + 8]);
        }
    }
    Some([&check[..], blocks.as_flattened()].concat())
}

/// Reverses [`wrap_key`]; `None` if the wrapped key was changed.
#[must_use]
pub fn unwrap_key(aes: &Aes, wrapped: &[u8]) -> Option<Vec<u8>> {
    let (chunks, []) = wrapped.as_chunks::<8>() else { return None };
    let (first, rest) = chunks.split_first()?;
    if rest.len() < 2 {
        return None;
    }
    let (mut check, mut blocks) = (*first, rest.to_vec());
    let mut step = 6 * blocks.len() as u64;
    for _ in 0..6 {
        for block in blocks.iter_mut().rev() {
            let counter = step.to_be_bytes();
            let opened =
                aes.decrypt_block(&std::array::from_fn(|i| if i < 8 { check[i] ^ counter[i] } else { block[i - 8] }));
            check = std::array::from_fn(|i| opened[i]);
            *block = std::array::from_fn(|i| opened[i + 8]);
            step -= 1;
        }
    }
    crate::equal(&check, &WRAP_CHECK).then(|| blocks.as_flattened().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex, unhex};

    fn block(s: &str) -> [u8; BLOCK] {
        unhex(s).try_into().unwrap()
    }

    /// FIPS 197 appendix C.
    #[test]
    fn fips_197_examples() {
        let plain = block("00112233445566778899aabbccddeeff");
        let key: Vec<u8> = (0..32).collect();
        for (len, expected) in [
            (16, "69c4e0d86a7b0430d8cdb78070b4c55a"),
            (24, "dda97ca4864cdfe06eaf70a0ec0d7191"),
            (32, "8ea2b7ca516745bfeafc49904b496089"),
        ] {
            let aes = Aes::new(&key[..len]).unwrap();
            let cipher = aes.encrypt_block(&plain);
            assert_eq!(hex(&cipher), expected);
            assert_eq!(aes.decrypt_block(&cipher), plain);
        }
        assert!(Aes::new(&key[..20]).is_none() && Aes::new(&[]).is_none());
    }

    /// NIST SP 800-38A F.2.1 and F.2.5.
    #[test]
    fn cbc_examples() {
        let iv = block("000102030405060708090a0b0c0d0e0f");
        let plain = unhex(
            "6bc1bee22e409f96e93d7e117393172a ae2d8a571e03ac9c9eb76fac45af8e51
             30c81c46a35ce411e5fbc1191a0a52ef f69f2445df4f9b17ad2b417be66c3710",
        );
        for (key, expected) in [
            (
                "2b7e151628aed2a6abf7158809cf4f3c",
                "7649abac8119b246cee98e9b12e9197d 5086cb9b507219ee95db113a917678b2
                 73bed6b8e3c1743b7116e69e22229516 3ff1caa1681fac09120eca307586e1a7",
            ),
            (
                "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
                "f58c4c04d6e5f1ba779eabfb5f7bfbd6 9cfc4e967edb808d679f777bc6702c7d
                 39f23369a9d9bacfa530e26304231461 b2eb05e2c39be9fcda6c19078c6a9d1b",
            ),
        ] {
            let aes = Aes::new(&unhex(key)).unwrap();
            let cipher = aes.encrypt_cbc(&iv, &plain).unwrap();
            assert_eq!(cipher, unhex(expected));
            assert_eq!(aes.decrypt_cbc(&iv, &cipher).unwrap(), plain);
        }
        let aes = Aes::new(&[0; 16]).unwrap();
        assert!(aes.encrypt_cbc(&iv, &[0; 15]).is_none() && aes.decrypt_cbc(&iv, &[0; 17]).is_none());
    }

    #[test]
    fn padding() {
        let aes = Aes::new(&[7; 32]).unwrap();
        let iv = [9; 16];
        for len in 0..50 {
            let data = vec![0xab; len];
            let cipher = aes.encrypt_cbc_padded(&iv, &data);
            // Always at least one byte of padding (ISO 32000-2 7.6.3.1 EXAMPLE).
            assert_eq!(cipher.len(), (len / 16 + 1) * 16);
            assert_eq!(aes.decrypt_cbc_padded(&iv, &cipher).unwrap(), data);
        }
        let bad = |last: [u8; 16]| aes.decrypt_cbc_padded(&iv, &aes.encrypt_cbc(&iv, &last).unwrap());
        assert_eq!(bad([0; 16]), None, "zero");
        assert_eq!(bad([17; 16]), None, "more than a block");
        let mut uneven = [3; 16];
        uneven[14] = 2;
        assert_eq!(bad(uneven), None, "different values");
        assert_eq!(bad([16; 16]), Some(vec![]));
        assert_eq!(aes.decrypt_cbc_padded(&iv, &[]), None);
    }

    /// Cases computed by OpenSSL.
    #[test]
    fn key_wrapping() {
        for line in include_str!("../../../tests/fixtures/crypto/keywrap.txt").lines() {
            let f: Vec<Vec<u8>> = line.split(' ').map(unhex).collect();
            let aes = Aes::new(&f[0]).unwrap();
            assert_eq!(wrap_key(&aes, &f[1]).unwrap(), f[2]);
            assert_eq!(unwrap_key(&aes, &f[2]).unwrap(), f[1]);
            let mut bad = f[2].clone();
            bad[9] ^= 1;
            assert!(unwrap_key(&aes, &bad).is_none());
        }
        let aes = Aes::new(&[0; 32]).unwrap();
        assert!(wrap_key(&aes, &[0; 8]).is_none() && wrap_key(&aes, &[0; 20]).is_none());
        assert!(unwrap_key(&aes, &[]).is_none() && unwrap_key(&aes, &[0; 16]).is_none());
    }
}
