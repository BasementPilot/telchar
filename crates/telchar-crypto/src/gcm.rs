//! AES-GCM with 96-bit initialization vectors and 128-bit tags (NIST SP
//! 800-38D), as ISO/TS 32003 uses it.

use crate::aes::{Aes, BLOCK};

/// Length of the initialization vector in bytes.
pub const IV: usize = 12;
/// Length of the authentication tag in bytes.
pub const TAG: usize = 16;
/// Longest plaintext in bytes: 2^39 - 256 bits (5.2.1.1).
pub const MAX_PLAINTEXT: u64 = (1 << 36) - 32;

/// The polynomial of 6.3: 1 + a + a^2 + a^7 + a^128 with reflected bits.
const REDUCTION: u128 = 0xe1 << 120;

fn times_a(v: u128) -> u128 {
    (v >> 1) ^ (if v & 1 != 0 { REDUCTION } else { 0 })
}

/// Multiplication with the hash key H, four bits at a time.
struct Ghash {
    /// Products of H with every polynomial of four bits.
    products: [u128; 16],
    /// What four bits shifted out at the end contribute.
    carry: [u128; 16],
    state: u128,
}

impl Ghash {
    fn new(h: u128) -> Self {
        let mut products = [0; 16];
        let mut power = h;
        for bit in [8, 4, 2, 1] {
            for (i, product) in products.iter_mut().enumerate() {
                if i & bit != 0 {
                    *product ^= power;
                }
            }
            power = times_a(power);
        }
        let carry = std::array::from_fn(|i| (0..4).fold(i as u128, |v, _| times_a(v)));
        Self { products, carry, state: 0 }
    }

    fn block(&mut self, block: u128) {
        let x = self.state ^ block;
        self.state = (0..32)
            .fold(0, |z, i| (z >> 4) ^ self.carry[(z & 15) as usize] ^ self.products[((x >> (4 * i)) & 15) as usize]);
    }

    /// Hashes `data`, filled up with zeros to whole blocks.
    fn update(&mut self, data: &[u8]) {
        let (blocks, rest) = data.as_chunks::<BLOCK>();
        for block in blocks {
            self.block(u128::from_be_bytes(*block));
        }
        if !rest.is_empty() {
            let mut last = [0; BLOCK];
            last[..rest.len()].copy_from_slice(rest);
            self.block(u128::from_be_bytes(last));
        }
    }
}

fn tag(aes: &Aes, iv: &[u8; IV], aad: &[u8], cipher: &[u8]) -> [u8; TAG] {
    let mut hash = Ghash::new(u128::from_be_bytes(aes.encrypt_block(&[0; BLOCK])));
    hash.update(aad);
    hash.update(cipher);
    hash.block(((aad.len() as u128 * 8) << 64) | (cipher.len() as u128 * 8));
    (hash.state ^ u128::from_be_bytes(aes.encrypt_block(&counter(iv, 1)))).to_be_bytes()
}

fn counter(iv: &[u8; IV], n: u32) -> [u8; BLOCK] {
    let mut block = [0; BLOCK];
    block[..IV].copy_from_slice(iv);
    block[IV..].copy_from_slice(&n.to_be_bytes());
    block
}

fn apply_key_stream(aes: &Aes, iv: &[u8; IV], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + TAG);
    for (n, block) in data.chunks(BLOCK).enumerate() {
        let key = aes.encrypt_block(&counter(iv, (n as u32).wrapping_add(2)));
        out.extend(block.iter().zip(key).map(|(a, b)| a ^ b));
    }
    out
}

/// Encrypts `data` and returns the ciphertext followed by the tag; `None`
/// if `data` is longer than [`MAX_PLAINTEXT`].
///
/// An initialization vector shall never be used twice with the same key:
/// doing so reveals the plaintexts and allows forgeries.
#[must_use]
pub fn seal(aes: &Aes, iv: &[u8; IV], aad: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if data.len() as u64 > MAX_PLAINTEXT {
        return None;
    }
    let mut out = apply_key_stream(aes, iv, data);
    let tag = tag(aes, iv, aad, &out);
    out.extend_from_slice(&tag);
    Some(out)
}

/// Verifies and decrypts the output of [`seal`]; `None` if it is not
/// authentic.
#[must_use]
pub fn open(aes: &Aes, iv: &[u8; IV], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let (cipher, expected) = sealed.split_last_chunk::<TAG>()?;
    if cipher.len() as u64 > MAX_PLAINTEXT || !crate::equal(&tag(aes, iv, aad, cipher), expected) {
        return None;
    }
    Some(apply_key_stream(aes, iv, cipher))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex, unhex};

    struct Case {
        key: String,
        iv: &'static str,
        aad: &'static str,
        plain: String,
        cipher: &'static str,
        tag: &'static str,
    }

    /// Test cases 1 to 4 and 13 to 16 of the GCM specification by McGrew
    /// and Viega.
    fn cases() -> Vec<Case> {
        const KEY: &str = "feffe9928665731c6d6a8f9467308308";
        const IV1: &str = "cafebabefacedbaddecaf888";
        const AAD: &str = "feedfacedeadbeeffeedfacedeadbeefabaddad2";
        const PLAIN: &str = "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72\
                             1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255";
        const ZERO: &str = "00000000000000000000000000000000";
        let case = |key: &str, repeat, iv, aad, plain: &str, cipher, tag| Case {
            key: key.repeat(repeat),
            iv,
            aad,
            plain: plain.into(),
            cipher,
            tag,
        };
        let zero_iv = "000000000000000000000000";
        let c128 = "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e\
                    21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091473f5985";
        let c256 = "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa\
                    8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662898015ad";
        vec![
            case(ZERO, 1, zero_iv, "", "", "", "58e2fccefa7e3061367f1d57a4e7455a"),
            case(ZERO, 1, zero_iv, "", ZERO, "0388dace60b6a392f328c2b971b2fe78", "ab6e47d42cec13bdf53a67b21257bddf"),
            case(KEY, 1, IV1, "", PLAIN, c128, "4d5c2af327cd64a62cf35abd2ba6fab4"),
            case(KEY, 1, IV1, AAD, &PLAIN[..120], &c128[..120], "5bc94fbc3221a5db94fae95ae7121a47"),
            case(ZERO, 2, zero_iv, "", "", "", "530f8afbc74536b9a963b4f1c4cb738b"),
            case(ZERO, 2, zero_iv, "", ZERO, "cea7403d4d606b6e074ec5d3baf39d18", "d0d1c8a799996bf0265b98b5d48ab919"),
            case(KEY, 2, IV1, "", PLAIN, c256, "b094dac5d93471bdec1a502270e3cc6c"),
            case(KEY, 2, IV1, AAD, &PLAIN[..120], &c256[..120], "76fc6ece0f4e1768cddf8853bb2d551b"),
        ]
    }

    #[test]
    fn specification_test_cases() {
        for case in cases() {
            let aes = Aes::new(&unhex(&case.key)).unwrap();
            let iv: [u8; IV] = unhex(case.iv).try_into().unwrap();
            let (aad, plain) = (unhex(case.aad), unhex(&case.plain));
            let sealed = seal(&aes, &iv, &aad, &plain).unwrap();
            assert_eq!(hex(&sealed), format!("{}{}", case.cipher, case.tag));
            assert_eq!(open(&aes, &iv, &aad, &sealed).unwrap(), plain);
            // Any change is detected.
            for i in 0..sealed.len() {
                let mut forged = sealed.clone();
                forged[i] ^= 1;
                assert_eq!(open(&aes, &iv, &aad, &forged), None);
            }
            assert_eq!(open(&aes, &iv, b"other", &sealed), None);
            assert_eq!(open(&aes, &iv, &aad, &sealed[..sealed.len() - 1]), None);
        }
        assert_eq!(open(&Aes::new(&[0; 16]).unwrap(), &[0; IV], b"", &[0; 15]), None);
    }
}
