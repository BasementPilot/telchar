//! SHA-256, SHA-384 and SHA-512 (FIPS 180-4).

use crate::sha2_constants::{H256, H384, H512, K256, K512};

macro_rules! hasher {
    ($name:ident, $word:ty, $block:literal, $rounds:literal, $k:ident, $length:ty,
     $s0:expr, $s1:expr, $e0:expr, $e1:expr) => {
        impl std::fmt::Debug for $name {
            /// Without the state: the data may be secret.
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }

        /// Incremental hasher.
        #[derive(Clone)]
        pub struct $name {
            state: [$word; 8],
            buffer: Vec<u8>,
            length: $length,
        }

        impl $name {
            fn start(state: [$word; 8]) -> Self {
                Self { state, buffer: Vec::with_capacity($block), length: 0 }
            }

            /// Feeds bytes.
            pub fn update(&mut self, mut data: &[u8]) {
                self.length = self.length.wrapping_add(data.len() as $length);
                if !self.buffer.is_empty() {
                    let take = ($block - self.buffer.len()).min(data.len());
                    self.buffer.extend_from_slice(&data[..take]);
                    data = &data[take..];
                    if self.buffer.len() < $block {
                        return;
                    }
                    let buffer = std::mem::take(&mut self.buffer);
                    self.blocks(&buffer);
                }
                let whole = data.len() - data.len() % $block;
                self.blocks(&data[..whole]);
                self.buffer.extend_from_slice(&data[whole..]);
            }

            fn end(mut self) -> [$word; 8] {
                const LENGTH: usize = size_of::<$length>();
                let bits = self.length.wrapping_mul(8);
                let mut tail = std::mem::take(&mut self.buffer);
                tail.push(0x80);
                let padded = (tail.len() + LENGTH).next_multiple_of($block) - LENGTH;
                tail.resize(padded, 0);
                tail.extend_from_slice(&bits.to_be_bytes());
                self.blocks(&tail);
                self.state
            }

            fn blocks(&mut self, data: &[u8]) {
                const SIZE: usize = size_of::<$word>();
                let (s0, s1, e0, e1) = ($s0, $s1, $e0, $e1);
                for block in data.as_chunks::<$block>().0 {
                    let mut w = [0 as $word; $rounds];
                    for (word, bytes) in w.iter_mut().zip(block.as_chunks::<SIZE>().0) {
                        *word = <$word>::from_be_bytes(*bytes);
                    }
                    for i in 16..$rounds {
                        w[i] = s1(w[i - 2]).wrapping_add(w[i - 7]).wrapping_add(s0(w[i - 15])).wrapping_add(w[i - 16]);
                    }
                    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
                    for i in 0..$rounds {
                        let t1 = h
                            .wrapping_add(e1(e))
                            .wrapping_add((e & f) ^ (!e & g))
                            .wrapping_add($k[i])
                            .wrapping_add(w[i]);
                        let t2 = e0(a).wrapping_add((a & b) ^ (a & c) ^ (b & c));
                        (h, g, f, e) = (g, f, e, d.wrapping_add(t1));
                        (d, c, b, a) = (c, b, a, t1.wrapping_add(t2));
                    }
                    for (s, v) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
                        *s = s.wrapping_add(v);
                    }
                }
            }
        }
    };
}

hasher!(
    Sha256,
    u32,
    64,
    64,
    K256,
    u64,
    |x: u32| x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3),
    |x: u32| x.rotate_right(17) ^ x.rotate_right(19) ^ (x >> 10),
    |x: u32| x.rotate_right(2) ^ x.rotate_right(13) ^ x.rotate_right(22),
    |x: u32| x.rotate_right(6) ^ x.rotate_right(11) ^ x.rotate_right(25)
);
hasher!(
    Sha512Core,
    u64,
    128,
    80,
    K512,
    u128,
    |x: u64| x.rotate_right(1) ^ x.rotate_right(8) ^ (x >> 7),
    |x: u64| x.rotate_right(19) ^ x.rotate_right(61) ^ (x >> 6),
    |x: u64| x.rotate_right(28) ^ x.rotate_right(34) ^ x.rotate_right(39),
    |x: u64| x.rotate_right(14) ^ x.rotate_right(18) ^ x.rotate_right(41)
);

impl Default for Sha256 {
    fn default() -> Self {
        Self::start(H256)
    }
}

impl Sha256 {
    /// Finishes and returns the digest.
    #[must_use]
    pub fn finish(self) -> [u8; 32] {
        join(&self.end().map(u32::to_be_bytes))
    }
}

fn join<const PART: usize, const N: usize>(parts: &[[u8; PART]]) -> [u8; N] {
    let mut out = [0; N];
    for (o, b) in out.iter_mut().zip(parts.as_flattened()) {
        *o = *b;
    }
    out
}

/// SHA-256 of `data`.
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::default();
    h.update(data);
    h.finish()
}

impl Sha512Core {
    /// Starts SHA-384; the digest is the first 48 bytes.
    #[must_use]
    pub fn sha384() -> Self {
        Self::start(H384)
    }

    /// Starts SHA-512.
    #[must_use]
    pub fn sha512() -> Self {
        Self::start(H512)
    }

    /// Finishes and returns the whole state.
    #[must_use]
    pub fn finish(self) -> [u8; 64] {
        join(&self.end().map(u64::to_be_bytes))
    }
}

/// SHA-384 of `data`.
#[must_use]
pub fn sha384(data: &[u8]) -> [u8; 48] {
    let mut h = Sha512Core::start(H384);
    h.update(data);
    join(&h.end().map(u64::to_be_bytes))
}

/// SHA-512 of `data`.
#[must_use]
pub fn sha512(data: &[u8]) -> [u8; 64] {
    let mut h = Sha512Core::start(H512);
    h.update(data);
    join(&h.end().map(u64::to_be_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex, unhex};

    /// The examples NIST publishes for FIPS 180-4.
    #[test]
    fn nist_examples() {
        let two = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        let long = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmn\
                     hijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(two)), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
        let expected = unhex(
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded163
             1a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
        );
        assert_eq!(sha384(b"abc").to_vec(), expected);
        let expected = unhex(
            "09330c33f71147e83d192fc782cd1b4753111b173b3b05d2
             2fa08086e3b0f712fcc7c71a557e2db966c3e9fa91746039",
        );
        assert_eq!(sha384(long).to_vec(), expected);
        let expected = unhex(
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
        );
        assert_eq!(sha512(b"abc").to_vec(), expected);
        let expected = unhex(
            "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018
             501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909",
        );
        assert_eq!(sha512(long).to_vec(), expected);
        let million = vec![b'a'; 1_000_000];
        assert_eq!(hex(&sha256(&million)), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    /// Every buffer state, including the lengths around the padding limits.
    #[test]
    fn incremental_equals_one_shot() {
        let data: Vec<u8> = (0..300u32).map(|i| (i * 7) as u8).collect();
        for len in 0..data.len() {
            for split in [0, len / 3, len / 2, len] {
                let mut a = Sha256::default();
                a.update(&data[..split]);
                a.update(&data[split..len]);
                assert_eq!(a.finish(), sha256(&data[..len]));
                let mut b = Sha512Core::start(H512);
                b.update(&data[..split]);
                b.update(&data[split..len]);
                assert_eq!(join::<8, 64>(&b.end().map(u64::to_be_bytes)), sha512(&data[..len]));
            }
        }
    }
}
