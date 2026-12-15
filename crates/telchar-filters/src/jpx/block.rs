//! Code-blocks: the coding passes over the bit-planes (T.800, Annex D).

use super::{bad, unsupported};
use crate::mq::{Context, MqDecoder};
use telchar_syntax::Result;

// The bits of `Coding::passes` (Table A.19).
const BYPASS: u8 = 1;
const RESET: u8 = 2;
const TERMINATE: u8 = 4;
const CAUSAL: u8 = 8;
const SEGMENTATION: u8 = 32;

/// The passes before arithmetic coding is bypassed (Table D.9).
const BEFORE_BYPASS: u32 = 10;

/// How many passes a codeword segment can have that starts with pass `first`
/// (D.4, D.6).
pub(super) fn passes_in_segment(style: u8, first: u32) -> u32 {
    if style & TERMINATE != 0 {
        1
    } else if style & BYPASS == 0 {
        u32::MAX
    } else if first < BEFORE_BYPASS {
        BEFORE_BYPASS - first
    } else if (first - BEFORE_BYPASS).is_multiple_of(3) {
        2
    } else {
        1
    }
}

// What is known about a coefficient: which neighbours are significant, which
// of these are negative, and its own state.
const W: u16 = 0x01;
const E: u16 = 0x02;
const N: u16 = 0x04;
const S: u16 = 0x08;
const NW: u16 = 0x10;
const NE: u16 = 0x20;
const SW: u16 = 0x40;
const SE: u16 = 0x80;
const NEIGHBOURS: u16 = 0xFF;
/// Moves the bits of W, E, N and S to those for negative neighbours.
const NEGATIVE: u32 = 8;
const SIGNIFICANT: u16 = 0x1000;
const VISITED: u16 = 0x2000;
const REFINED: u16 = 0x4000;
/// What is not looked at with vertically causal contexts (D.7).
const BELOW: u16 = S | SW | SE | S << NEGATIVE;

/// The kinds of sub-bands. The first word is for the horizontal filter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Band {
    LowLow,
    HighLow,
    LowHigh,
    HighHigh,
}

/// Contexts for significance (Table D.1), for LL and LH, HL, and HH.
const SIGNIFICANCE: [[u8; 256]; 3] = [significance(0), significance(1), significance(2)];

const fn significance(kind: usize) -> [u8; 256] {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let bits = i as u16;
        let across = (bits & (W | E)).count_ones();
        let down = (bits & (N | S)).count_ones();
        let diagonal = (bits & (NW | NE | SW | SE)).count_ones();
        let (h, v) = if kind == 1 { (down, across) } else { (across, down) };
        table[i] = if kind == 2 {
            match (diagonal, h + v) {
                (3.., _) => 8,
                (2, 1..) => 7,
                (2, 0) => 6,
                (1, 2..) => 5,
                (1, 1) => 4,
                (1, 0) => 3,
                (_, 2..) => 2,
                (_, sides) => sides as u8,
            }
        } else {
            match (h, v, diagonal) {
                (2, _, _) => 8,
                (1, 1.., _) => 7,
                (1, 0, 1..) => 6,
                (1, 0, 0) => 5,
                (_, 2, _) => 4,
                (_, 1, _) => 3,
                (_, _, 2..) => 2,
                (_, _, d) => d as u8,
            }
        };
        i += 1;
    }
    table
}

const FIRST_SIGN: usize = 9;
const FIRST_REFINEMENT: usize = 14;
const RUN_LENGTH: usize = 17;
const UNIFORM: usize = 18;

/// Table D.7. The lowest bit of a context is the more probable symbol.
const CONTEXTS: [Context; 19] = {
    let mut contexts = [0; 19];
    contexts[0] = 4 << 1;
    contexts[RUN_LENGTH] = 3 << 1;
    contexts[UNIFORM] = 46 << 1;
    contexts
};

/// Context and XOR bit for a sign (Tables D.2 and D.3).
fn sign_context(state: u16) -> (usize, u32) {
    let contribution = |first: u16, second: u16| {
        let one = |bit: u16| match (state & bit != 0, state & bit << NEGATIVE != 0) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => -1,
        };
        (one(first) + one(second)).clamp(-1, 1)
    };
    // From 0 for (0, 0) to 4 for (1, 1); the opposite has the same context.
    let sum: i32 = 3 * contribution(W, E) + contribution(N, S);
    (FIRST_SIGN + sum.unsigned_abs() as usize, u32::from(sum < 0))
}

/// Bits without arithmetic coding (D.6).
struct RawBits<'a> {
    data: &'a [u8],
    at: usize,
    byte: u8,
    left: u32,
}

impl RawBits<'_> {
    fn bit(&mut self) -> u32 {
        if self.left == 0 {
            // After 0xFF, the first bit is stuffed. Missing bytes are 0xFF.
            self.left = if self.byte == 0xFF { 7 } else { 8 };
            self.byte = self.data.get(self.at).copied().unwrap_or(0xFF);
            self.at += 1;
        }
        self.left -= 1;
        u32::from(self.byte >> self.left & 1)
    }
}

enum Source<'a> {
    Coded(MqDecoder<'a>),
    Raw(RawBits<'a>),
}

/// The data of a code-block.
#[derive(Debug, Clone, Default)]
pub(super) struct Segments {
    pub(super) data: Vec<u8>,
    /// The number of passes and of bytes of each codeword segment.
    pub(super) parts: Vec<(u32, usize)>,
}

/// Decodes code-blocks. The memory is used again for each of them.
#[derive(Default)]
pub(super) struct BlockDecoder {
    width: usize,
    height: usize,
    /// With a margin of one, so that neighbours always exist.
    states: Vec<u16>,
    magnitudes: Vec<u64>,
    negative: Vec<bool>,
}

impl BlockDecoder {
    /// Decodes a block with `planes` bit-planes that are not all zero. The
    /// results are magnitudes with one binary place, in the middle of what is
    /// possible (E-6, E-8 with r = 1/2), and whether they are negative.
    pub(super) fn decode(
        &mut self,
        (width, height): (usize, usize),
        band: Band,
        style: u8,
        planes: u32,
        segments: &Segments,
    ) -> Result<(&[u64], &[bool])> {
        (self.width, self.height) = (width, height);
        self.states.clear();
        self.states.resize((width + 2) * (height + 2), 0);
        self.magnitudes.clear();
        self.magnitudes.resize(width * height, 0);
        self.negative.clear();
        self.negative.resize(width * height, false);
        if planes > 62 {
            return Err(unsupported("JPEG 2000 code-blocks with more than 62 bit-planes are not supported"));
        }
        let table = match band {
            Band::LowLow | Band::LowHigh => &SIGNIFICANCE[0],
            Band::HighLow => &SIGNIFICANCE[1],
            Band::HighHigh => &SIGNIFICANCE[2],
        };
        let mut contexts = CONTEXTS;
        let (mut pass, mut start) = (0, 0);
        for &(passes, length) in &segments.parts {
            let data = segments.data.get(start..start + length).ok_or_else(|| bad("a code-block has no data"))?;
            start += length;
            let is_raw = style & BYPASS != 0 && pass >= BEFORE_BYPASS && (pass + 2) % 3 != 2;
            let mut source = if is_raw {
                Source::Raw(RawBits { data, at: 0, byte: 0, left: 0 })
            } else {
                Source::Coded(MqDecoder::new(data))
            };
            for _ in 0..passes {
                let plane = planes.checked_sub(1 + pass.div_ceil(3)).ok_or_else(|| bad("there are too many passes"))?;
                let mut run = Pass { block: self, table, contexts: &mut contexts, source: &mut source, plane, style };
                // The first pass is a cleanup pass.
                match (pass + 2) % 3 {
                    0 => run.propagation(),
                    1 => run.refinement(),
                    _ => run.cleanup()?,
                }
                if style & RESET != 0 {
                    contexts = CONTEXTS;
                }
                pass += 1;
            }
        }
        Ok((&self.magnitudes, &self.negative))
    }
}

/// One coding pass.
struct Pass<'a, 'b, 'd> {
    block: &'a mut BlockDecoder,
    table: &'static [u8; 256],
    contexts: &'b mut [Context; 19],
    source: &'b mut Source<'d>,
    plane: u32,
    style: u8,
}

impl Pass<'_, '_, '_> {
    fn bit(&mut self, context: usize) -> u32 {
        match self.source {
            Source::Coded(decoder) => decoder.decode(&mut self.contexts[context]),
            Source::Raw(bits) => bits.bit(),
        }
    }

    fn at(&self, x: usize, y: usize) -> usize {
        (y + 1) * (self.block.width + 2) + x + 1
    }

    /// The state of a coefficient for its contexts.
    fn state(&self, x: usize, y: usize) -> u16 {
        let state = self.block.states[self.at(x, y)];
        if self.style & CAUSAL != 0 && y % 4 == 3 { state & !BELOW } else { state }
    }

    /// Decodes the sign of a coefficient that becomes significant.
    fn sign(&mut self, x: usize, y: usize) {
        let is_negative = if let Source::Raw(bits) = self.source {
            bits.bit() != 0
        } else {
            let (context, flip) = sign_context(self.state(x, y));
            self.bit(context) != flip
        };
        let at = self.at(x, y);
        let stride = self.block.width + 2;
        let states = &mut self.block.states;
        states[at] |= SIGNIFICANT;
        let mut tell = |at: usize, bit: u16| {
            states[at] |= bit | if is_negative { (bit & (W | E | N | S)) << NEGATIVE } else { 0 };
        };
        tell(at - 1, E);
        tell(at + 1, W);
        tell(at - stride, S);
        tell(at + stride, N);
        tell(at - stride - 1, SE);
        tell(at - stride + 1, SW);
        tell(at + stride - 1, NE);
        tell(at + stride + 1, NW);
        let index = y * self.block.width + x;
        self.block.negative[index] = is_negative;
        // The bit, and half of it: 1.5 * 2^plane with one binary place.
        self.block.magnitudes[index] = 3 << self.plane;
    }

    /// Calls `f` for the coefficients in the order of D.1.
    fn scan(&mut self, mut f: impl FnMut(&mut Self, usize, usize)) {
        for top in (0..self.block.height).step_by(4) {
            for x in 0..self.block.width {
                for y in top..(top + 4).min(self.block.height) {
                    f(self, x, y);
                }
            }
        }
    }

    /// D.3.1.
    fn propagation(&mut self) {
        self.scan(|pass, x, y| {
            let state = pass.state(x, y);
            if state & SIGNIFICANT == 0 && state & NEIGHBOURS != 0 {
                if pass.bit(pass.table[usize::from(state & NEIGHBOURS)].into()) != 0 {
                    pass.sign(x, y);
                }
                let at = pass.at(x, y);
                pass.block.states[at] |= VISITED;
            }
        });
    }

    /// D.3.3.
    fn refinement(&mut self) {
        self.scan(|pass, x, y| {
            let state = pass.state(x, y);
            if state & (SIGNIFICANT | VISITED) == SIGNIFICANT {
                let context = match (state & REFINED != 0, state & NEIGHBOURS != 0) {
                    (true, _) => 2,
                    (false, true) => 1,
                    (false, false) => 0,
                };
                let bit = pass.bit(FIRST_REFINEMENT + context);
                // The value was in the middle: half a bit of this bit-plane
                // is added or subtracted.
                let value = &mut pass.block.magnitudes[y * pass.block.width + x];
                let half = 1 << pass.plane;
                *value = if bit != 0 { *value + half } else { *value - half };
                let at = pass.at(x, y);
                pass.block.states[at] |= REFINED;
            }
        });
    }

    /// D.3.4.
    fn cleanup(&mut self) -> Result<()> {
        for top in (0..self.block.height).step_by(4) {
            for x in 0..self.block.width {
                let mut first = top;
                let is_run = top + 4 <= self.block.height
                    && (top..top + 4).all(|y| self.state(x, y) & (NEIGHBOURS | SIGNIFICANT | VISITED) == 0);
                if is_run {
                    if self.bit(RUN_LENGTH) == 0 {
                        continue;
                    }
                    let zeros = self.bit(UNIFORM) << 1 | self.bit(UNIFORM);
                    self.sign(x, top + zeros as usize);
                    first = top + zeros as usize + 1;
                }
                for y in first..(top + 4).min(self.block.height) {
                    let state = self.state(x, y);
                    if state & (SIGNIFICANT | VISITED) == 0
                        && self.bit(self.table[usize::from(state & NEIGHBOURS)].into()) != 0
                    {
                        self.sign(x, y);
                    }
                }
            }
        }
        self.block.states.iter_mut().for_each(|state| *state &= !VISITED);
        if self.style & SEGMENTATION != 0 {
            let symbol = (0..4).fold(0, |symbol, _| symbol << 1 | self.bit(UNIFORM));
            if symbol != 0xA {
                return Err(bad("a code-block is damaged: the segmentation symbol is wrong"));
            }
        }
        if let Source::Coded(decoder) = self.source
            && decoder.is_over()
        {
            return Err(bad("the data of a code-block are too short"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two code-blocks of T.800, J.10.4.
    #[test]
    fn example_of_the_standard() {
        let mut decoder = BlockDecoder::default();
        let mut decode = |size, data: &[u8], band, planes, passes| {
            let segments = Segments { data: data.to_vec(), parts: vec![(passes, data.len())] };
            let (magnitudes, negative) = decoder.decode(size, band, 0, planes, &segments).unwrap();
            let values = magnitudes.iter().zip(negative).map(|(m, n)| (m >> 1) as i32 * if *n { -1 } else { 1 });
            values.collect::<Vec<_>>()
        };
        let low = decode((1, 5), &[0x01, 0x8F, 0x0D, 0xC8, 0x75, 0x5D], Band::LowLow, 6, 16);
        assert_eq!(low, [-26, -22, -30, -32, -19]);
        let high = decode((1, 4), &[0x0F, 0xB1, 0x76], Band::LowHigh, 3, 7);
        assert_eq!(high, [1, 5, 1, 0]);
    }

    #[test]
    fn segments() {
        assert_eq!(passes_in_segment(0, 5), u32::MAX);
        assert_eq!(passes_in_segment(TERMINATE | BYPASS, 5), 1);
        assert_eq!([0, 10, 12, 13].map(|first| passes_in_segment(BYPASS, first)), [10, 2, 1, 2]);
    }
}
