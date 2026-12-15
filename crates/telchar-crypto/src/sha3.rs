//! SHA-3 and SHAKE256 (FIPS 202).

/// Rotation offsets and lane order of the steps rho and pi.
const RHO: [u32; 24] = [1, 3, 6, 10, 15, 21, 28, 36, 45, 55, 2, 14, 27, 41, 56, 8, 25, 43, 62, 18, 39, 61, 20, 44];
const PI: [usize; 24] = [10, 7, 11, 17, 18, 3, 5, 16, 8, 21, 24, 4, 15, 23, 19, 13, 12, 2, 20, 14, 22, 9, 6, 1];

/// Keccak in the sponge construction.
#[derive(Clone)]
pub(crate) struct Sponge {
    state: [u64; 25],
    buffer: Vec<u8>,
    rate: usize,
    suffix: u8,
}

/// The round constants, from the feedback register of FIPS 202 3.2.5.
fn round_constants() -> [u64; 24] {
    let mut register = 1u8;
    std::array::from_fn(|_| {
        (0..7).fold(0, |constant, j| {
            let bit = u64::from(register & 1);
            register = (register << 1) ^ if register & 0x80 != 0 { 0x71 } else { 0 };
            constant | bit << ((1u32 << j) - 1)
        })
    })
}

fn permute(a: &mut [u64; 25], constants: &[u64; 24]) {
    for constant in constants {
        let c: [u64; 5] = std::array::from_fn(|x| a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20]);
        for (i, lane) in a.iter_mut().enumerate() {
            *lane ^= c[(i + 4) % 5] ^ c[(i + 1) % 5].rotate_left(1);
        }
        let mut last = a[1];
        for (&target, &offset) in PI.iter().zip(&RHO) {
            last = std::mem::replace(&mut a[target], last.rotate_left(offset));
        }
        for row in a.as_chunks_mut::<5>().0 {
            let old = *row;
            for x in 0..5 {
                row[x] = old[x] ^ (!old[(x + 1) % 5] & old[(x + 2) % 5]);
            }
        }
        a[0] ^= constant;
    }
}

impl Sponge {
    /// SHA3 with a digest of `size` bytes.
    pub(crate) fn sha3(size: usize) -> Self {
        Self { state: [0; 25], buffer: Vec::new(), rate: 200 - 2 * size, suffix: 0x06 }
    }

    /// SHAKE256.
    pub(crate) fn shake256() -> Self {
        Self { state: [0; 25], buffer: Vec::new(), rate: 136, suffix: 0x1f }
    }

    fn absorb(&mut self, data: &[u8], constants: &[u64; 24]) {
        for block in data.chunks_exact(self.rate) {
            for (lane, bytes) in self.state.iter_mut().zip(block.as_chunks::<8>().0) {
                *lane ^= u64::from_le_bytes(*bytes);
            }
            permute(&mut self.state, constants);
        }
    }

    pub(crate) fn update(&mut self, mut data: &[u8]) {
        let constants = round_constants();
        if !self.buffer.is_empty() {
            let (head, rest) = data.split_at((self.rate - self.buffer.len()).min(data.len()));
            self.buffer.extend_from_slice(head);
            data = rest;
            if self.buffer.len() < self.rate {
                return;
            }
            let buffer = std::mem::take(&mut self.buffer);
            self.absorb(&buffer, &constants);
        }
        let whole = data.len() - data.len() % self.rate;
        self.absorb(&data[..whole], &constants);
        self.buffer.extend_from_slice(&data[whole..]);
    }

    pub(crate) fn finish(mut self, size: usize) -> Vec<u8> {
        let constants = round_constants();
        let mut block = std::mem::take(&mut self.buffer);
        block.push(self.suffix);
        block.resize(self.rate, 0);
        block[self.rate - 1] |= 0x80;
        self.absorb(&block, &constants);
        let mut out = Vec::with_capacity(size + self.rate);
        loop {
            out.extend(self.state.iter().flat_map(|lane| lane.to_le_bytes()).take(self.rate));
            if out.len() >= size {
                out.truncate(size);
                return out;
            }
            permute(&mut self.state, &constants);
        }
    }
}

/// SHAKE256 of the concatenated `parts` with `size` bytes of output.
pub(crate) fn shake256(parts: &[&[u8]], size: usize) -> Vec<u8> {
    let mut sponge = Sponge::shake256();
    for part in parts {
        sponge.update(part);
    }
    sponge.finish(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex;

    #[test]
    fn known_constants() {
        let constants = round_constants();
        assert_eq!(constants[0], 1);
        assert_eq!(constants[1], 0x8082);
        assert_eq!(constants[23], 0x8000_0000_8000_8008);
    }

    /// SHAKE256 of the empty message (NIST example), longer than one block.
    #[test]
    fn long_output() {
        let out = shake256(&[], 300);
        assert_eq!(hex(&out[..32]), "46b9dd2b0ba88d13233b3feb743eeb243fcd52ea62b81b82b50c27646ed5762f");
        assert_eq!(out[..100], shake256(&[b"", b""], 100));
    }
}
