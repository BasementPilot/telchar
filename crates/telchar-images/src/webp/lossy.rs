//! Lossy WebP images: a key frame of VP8 (RFC 6386).

use super::err;
use super::predict::{DC, HD, HE, HU, LD, RD, TM, VE, VL, VR, large_block, small_block};
use super::tables::{AC_STEPS, DC_STEPS, MODES, TOKEN_CHANGES, TOKENS};
use telchar_syntax::{Error, Result};

/// The band of each coefficient; the last one is never used.
const BANDS: [usize; 17] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 0];
const ZIGZAG: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
/// The probabilities of the bits of large numbers (13.2).
const LARGE: [&[u8]; 4] = [
    &[173, 148, 140],
    &[176, 155, 140, 135],
    &[180, 157, 141, 134, 130],
    &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129],
];

/// The decoder of booleans (7).
struct Bools<'a> {
    data: &'a [u8],
    value: u32,
    range: u32,
    /// How many bits of `value` are there after the first eight.
    bits: i32,
    missing: u32,
}

impl<'a> Bools<'a> {
    fn new(data: &'a [u8]) -> Self {
        let mut out = Self { data, value: 0, range: 255, bits: -8, missing: 0 };
        out.fill();
        out
    }

    fn fill(&mut self) {
        while self.bits < 0 {
            let byte = if let Some((first, rest)) = self.data.split_first() {
                self.data = rest;
                *first
            } else {
                self.missing = self.missing.saturating_add(1);
                0
            };
            self.value = self.value << 8 | u32::from(byte);
            self.bits += 8;
        }
    }

    fn bool(&mut self, probability: u8) -> bool {
        let split = 1 + (((self.range - 1) * u32::from(probability)) >> 8);
        let high = split << self.bits;
        let bit = self.value >= high;
        if bit {
            self.value -= high;
            self.range -= split;
        } else {
            self.range = split;
        }
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.bits -= shift as i32;
        self.fill();
        bit
    }

    fn flag(&mut self) -> bool {
        self.bool(128)
    }

    fn number(&mut self, bits: u32) -> i32 {
        (0..bits).fold(0, |value, _| value << 1 | i32::from(self.flag()))
    }

    fn signed(&mut self, bits: u32) -> i32 {
        let value = self.number(bits);
        if self.flag() { -value } else { value }
    }

    /// A number with its sign after a flag, or 0.
    fn optional(&mut self, bits: u32) -> i32 {
        if self.flag() { self.signed(bits) } else { 0 }
    }
}

/// The steps of the coefficients: the first one and the others.
#[derive(Clone, Copy, Default)]
struct Steps {
    small: [i32; 2],
    second: [i32; 2],
    chroma: [i32; 2],
}

/// What the filter of the edges has to know of a macroblock.
#[derive(Clone, Copy, Default)]
struct Filter {
    level: i32,
    has_inner: bool,
}

/// A plane with whole macroblocks.
pub(super) struct Plane {
    pub(super) data: Vec<u8>,
    pub(super) stride: usize,
}

/// The decoded planes: brightness, and two of colours with half the size.
pub(super) struct Frame {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) planes: [Plane; 3],
}

/// The size of an image, from its header (9.1).
pub(super) fn size(data: &[u8]) -> Result<(usize, usize)> {
    let &[tag, _, _, 0x9D, 0x01, 0x2A, w0, w1, h0, h1, ..] = data else {
        return Err(err("the lossy picture has no key frame"));
    };
    if tag & 1 != 0 {
        return Err(err("the lossy picture is no key frame"));
    }
    let of = |low, high| usize::from(u16::from_le_bytes([low, high]) & 0x3FFF);
    let (width, height) = (of(w0, w1), of(h0, h1));
    if width == 0 || height == 0 {
        return Err(err("the picture is empty"));
    }
    Ok((width, height))
}

struct Decoder {
    /// The width in macroblocks.
    across: usize,
    planes: [Plane; 3],
    filters: Vec<Filter>,
}

/// Decodes a key frame.
pub(super) fn decode(data: &[u8]) -> Result<Frame> {
    let incomplete = || err("the picture is not complete");
    let (width, height) = size(data)?;
    if data[0] >> 1 & 7 > 3 {
        return Err(Error::unsupported("RFC 6386", "WebP: other versions of VP8"));
    }
    let first = (u32::from_le_bytes([data[0], data[1], data[2], 0]) >> 5) as usize;
    let (header, rest) = data[10..].split_at_checked(first).ok_or_else(incomplete)?;
    let mut header = Bools::new(header);
    // The colour space, and whether clamping is necessary.
    header.number(2);
    let has_segments = header.flag();
    let mut segment_map = None;
    let (mut quantizers, mut levels, mut is_absolute) = ([0; 4], [0; 4], true);
    if has_segments {
        let has_map = header.flag();
        if header.flag() {
            is_absolute = header.flag();
            quantizers.iter_mut().for_each(|value| *value = header.optional(7));
            levels.iter_mut().for_each(|value| *value = header.optional(6));
        }
        if has_map {
            let mut probability = || if header.flag() { header.number(8) as u8 } else { 255 };
            segment_map = Some([probability(), probability(), probability()]);
        }
    }
    let is_simple = header.flag();
    let (level, sharpness) = (header.number(6), header.number(3));
    // Only those of intra prediction and of small blocks matter.
    let (mut for_frame, mut for_small) = (0, 0);
    let has_changes = header.flag();
    if has_changes && header.flag() {
        for i in 0..8 {
            let value = header.optional(6);
            match i {
                0 => for_frame = value,
                4 => for_small = value,
                _ => {}
            }
        }
    }
    let count = 1 << header.number(2);
    let (sizes, mut rest) = rest.split_at_checked(3 * (count - 1)).ok_or_else(incomplete)?;
    let mut parts = Vec::with_capacity(count);
    for size in sizes.as_chunks::<3>().0 {
        let size = u32::from_le_bytes([size[0], size[1], size[2], 0]) as usize;
        let (part, others) = rest.split_at(size.min(rest.len()));
        parts.push(Bools::new(part));
        rest = others;
    }
    parts.push(Bools::new(rest));

    let base = header.number(7);
    let changes: [i32; 5] = std::array::from_fn(|_| header.optional(4));
    let steps: [Steps; 4] = std::array::from_fn(|segment| {
        let base = match (has_segments, is_absolute) {
            (false, _) => base,
            (true, true) => quantizers[segment],
            (true, false) => base + quantizers[segment],
        };
        let dc = |change: i32, last: i32| i32::from(DC_STEPS[(base + change).clamp(0, last) as usize]);
        let ac = |change: i32| i32::from(AC_STEPS[(base + change).clamp(0, 127) as usize]);
        Steps {
            small: [dc(changes[0], 127), ac(0)],
            second: [dc(changes[1], 127) * 2, (ac(changes[2]) * 155 / 100).max(8)],
            chroma: [dc(changes[3], 117), ac(changes[4])],
        }
    });
    // Whether probabilities stay for later frames, which do not exist.
    header.flag();
    let mut tokens = TOKENS;
    let all = tokens.as_flattened_mut().as_flattened_mut().as_flattened_mut();
    for (token, change) in all.iter_mut().zip(TOKEN_CHANGES.as_flattened().as_flattened().as_flattened()) {
        if header.bool(*change) {
            *token = header.number(8) as u8;
        }
    }
    let skip = if header.flag() { Some(header.number(8) as u8) } else { None };

    let (across, down) = (width.div_ceil(16), height.div_ceil(16));
    let plane = |size: usize| Plane { data: vec![0; across * size * down * size], stride: across * size };
    let mut decoder = Decoder { across, planes: [plane(16), plane(8), plane(8)], filters: Vec::new() };
    let mut above = vec![Edge::default(); across];
    for y in 0..down {
        let part = &mut parts[y % count];
        let mut left = Edge::default();
        for (x, above) in above.iter_mut().enumerate() {
            let segment = segment_map.map_or(0, |[first, low, high]| {
                if header.bool(first) { 2 + usize::from(header.bool(high)) } else { usize::from(header.bool(low)) }
            });
            let is_skipped = skip.is_some_and(|skip| header.bool(skip));
            let modes = Modes::read(&mut header, &mut above.modes, &mut left.modes);
            let has_small = modes.large.is_none();
            let mut residue = Residue::default();
            let mut has_inner = has_small;
            if is_skipped {
                for edge in [&mut *above, &mut left] {
                    edge.flags[..8].fill(false);
                    edge.flags[8] &= has_small;
                }
            } else {
                has_inner |= residue.read(part, &tokens, &steps[segment], has_small, above, &mut left);
            }
            let mut strength = match (has_segments, is_absolute) {
                (false, _) => level,
                (true, true) => levels[segment],
                (true, false) => level + levels[segment],
            };
            if has_changes {
                strength += for_frame + if has_small { for_small } else { 0 };
            }
            decoder.filters.push(Filter { level: strength.clamp(0, 63), has_inner });
            decoder.reconstruct(x, y, &modes, &residue);
        }
        if header.missing > 2 || part.missing > 2 {
            return Err(incomplete());
        }
    }
    // Without a level, the segments have none either (9.6).
    if level > 0 {
        decoder.filter(is_simple, sharpness);
    }
    Ok(Frame { width, height, planes: decoder.planes })
}

/// What the next macroblocks have to know.
#[derive(Clone, Default)]
struct Edge {
    modes: [u8; 4],
    /// Whether blocks have coefficients: four of brightness, two of each
    /// colour, and the second order.
    flags: [bool; 9],
}

struct Modes {
    /// One for the whole macroblock.
    large: Option<u8>,
    small: [u8; 16],
    chroma: u8,
}

impl Modes {
    /// 11.2, 11.3
    fn read(bits: &mut Bools<'_>, above: &mut [u8; 4], left: &mut [u8; 4]) -> Self {
        let mut small = [DC; 16];
        let large = if bits.bool(145) {
            let mode = if bits.bool(156) {
                if bits.bool(128) { TM } else { HE }
            } else if bits.bool(163) {
                VE
            } else {
                DC
            };
            (*above, *left) = ([mode; 4], [mode; 4]);
            Some(mode)
        } else {
            for (i, mode) in small.iter_mut().enumerate() {
                let (above, left) = (&mut above[i % 4], &mut left[i / 4]);
                *mode = small_mode(bits, &MODES[usize::from(*above)][usize::from(*left)]);
                (*above, *left) = (*mode, *mode);
            }
            None
        };
        let chroma = if !bits.bool(142) {
            DC
        } else if !bits.bool(114) {
            VE
        } else if bits.bool(183) {
            TM
        } else {
            HE
        };
        Self { large, small, chroma }
    }
}

fn small_mode(bits: &mut Bools<'_>, p: &[u8; 9]) -> u8 {
    if !bits.bool(p[0]) {
        DC
    } else if !bits.bool(p[1]) {
        TM
    } else if !bits.bool(p[2]) {
        VE
    } else if !bits.bool(p[3]) {
        match (bits.bool(p[4]), p[5]) {
            (false, _) => HE,
            (true, p) => [RD, VR][usize::from(bits.bool(p))],
        }
    } else if !bits.bool(p[6]) {
        LD
    } else if !bits.bool(p[7]) {
        VL
    } else {
        [HD, HU][usize::from(bits.bool(p[8]))]
    }
}

/// The coefficients of a macroblock: 16 blocks of brightness and four of each
/// colour.
#[derive(Default)]
struct Residue([[i32; 16]; 24]);

type Tokens = [[[[u8; 11]; 3]; 8]; 4];

impl Residue {
    /// Reads all (13), and says whether there are any, even if they are zero.
    fn read(
        &mut self,
        bits: &mut Bools<'_>,
        tokens: &Tokens,
        steps: &Steps,
        has_small: bool,
        above: &mut Edge,
        left: &mut Edge,
    ) -> bool {
        let mut has_any = false;
        let (mut kind, mut first) = (3, 0);
        if !has_small {
            let context = usize::from(above.flags[8]) + usize::from(left.flags[8]);
            let mut second = [0; 16];
            let has = coefficients(bits, &tokens[1], context, steps.second, 0, &mut second) > 0;
            (above.flags[8], left.flags[8]) = (has, has);
            for (block, value) in self.0.iter_mut().zip(walsh(&second)) {
                block[0] = i32::from(value as i16);
            }
            (kind, first) = (0, 1);
        }
        for (i, block) in self.0.iter_mut().enumerate() {
            // Where the flags of the two edges are.
            let (column, row) = match i {
                0..16 => (i % 4, i / 4),
                16..20 => (4 + i % 2, 4 + (i - 16) / 2),
                _ => (6 + i % 2, 6 + (i - 20) / 2),
            };
            let (above, left) = (&mut above.flags[column], &mut left.flags[row]);
            let context = usize::from(*above) + usize::from(*left);
            let end = if i < 16 {
                coefficients(bits, &tokens[kind], context, steps.small, first, block)
            } else {
                coefficients(bits, &tokens[2], context, steps.chroma, 0, block)
            };
            has_any |= end > 1 || block[0] != 0;
            let has = end > if i < 16 { first } else { 0 };
            (*above, *left) = (has, has);
        }
        has_any
    }
}

/// Reads the coefficients of a block, and says where they end.
fn coefficients(
    bits: &mut Bools<'_>,
    tokens: &[[[u8; 11]; 3]; 8],
    context: usize,
    steps: [i32; 2],
    first: usize,
    out: &mut [i32; 16],
) -> usize {
    let mut p = &tokens[BANDS[first]][context];
    let mut at = first;
    while at < 16 {
        if !bits.bool(p[0]) {
            return at;
        }
        while !bits.bool(p[1]) {
            at += 1;
            if at == 16 {
                return 16;
            }
            p = &tokens[BANDS[at]][0];
        }
        let next = &tokens[BANDS[at + 1]];
        let value = if bits.bool(p[2]) {
            let value = large(bits, p);
            p = &next[2];
            value
        } else {
            p = &next[1];
            1
        };
        let value = if bits.flag() { -value } else { value };
        // Too large products only keep 16 bits, as in other programs.
        out[ZIGZAG[at]] = i32::from((value * steps[usize::from(at > 0)]) as i16);
        at += 1;
    }
    16
}

/// A number from 2 (13.2).
fn large(bits: &mut Bools<'_>, p: &[u8; 11]) -> i32 {
    if !bits.bool(p[3]) {
        if bits.bool(p[4]) { 3 + i32::from(bits.bool(p[5])) } else { 2 }
    } else if !bits.bool(p[6]) {
        if bits.bool(p[7]) {
            let high = i32::from(bits.bool(165));
            7 + 2 * high + i32::from(bits.bool(145))
        } else {
            5 + i32::from(bits.bool(159))
        }
    } else {
        let high = usize::from(bits.bool(p[8]));
        let kind = 2 * high + usize::from(bits.bool(p[9 + high]));
        let value = LARGE[kind].iter().fold(0, |value, p| value << 1 | i32::from(bits.bool(*p)));
        value + 3 + (8 << kind)
    }
}

/// The inverse Walsh-Hadamard transform (14.3).
fn walsh(input: &[i32; 16]) -> [i32; 16] {
    let pass = |a: i32, b: i32, c: i32, d: i32| {
        let (outer, inner, less, rest) = (a + d, b + c, b - c, a - d);
        [outer + inner, rest + less, outer - inner, rest - less]
    };
    let mut columns = [0; 16];
    for i in 0..4 {
        let values = pass(input[i], input[4 + i], input[8 + i], input[12 + i]);
        values.into_iter().enumerate().for_each(|(j, value)| columns[4 * j + i] = value);
    }
    let mut out = [0; 16];
    for (line, out) in columns.as_chunks::<4>().0.iter().zip(out.as_chunks_mut::<4>().0) {
        out.copy_from_slice(&pass(line[0] + 3, line[1], line[2], line[3]).map(|value| value >> 3));
    }
    out
}

/// Adds the inverse cosine transform of a block (14.4).
fn add_block(data: &mut [u8], stride: usize, input: &[i32; 16]) {
    if input.iter().all(|value| *value == 0) {
        return;
    }
    let one = |a: i32| (a.wrapping_mul(20091) >> 16) + a;
    let two = |a: i32| a.wrapping_mul(35468) >> 16;
    let pass = |a: i32, b: i32, c: i32, d: i32| {
        let (sum, difference) = (a + c, a - c);
        let (low, high) = (two(b) - one(d), one(b) + two(d));
        [sum + high, difference + low, difference - low, sum - high]
    };
    let mut columns = [0; 16];
    for i in 0..4 {
        let values = pass(input[i], input[4 + i], input[8 + i], input[12 + i]);
        values.into_iter().enumerate().for_each(|(j, value)| columns[4 * j + i] = value);
    }
    for (line, out) in columns.as_chunks::<4>().0.iter().zip(data.chunks_mut(stride)) {
        let values = pass(line[0] + 4, line[1], line[2], line[3]);
        for (pixel, value) in out.iter_mut().zip(values) {
            *pixel = (i32::from(*pixel) + (value >> 3)).clamp(0, 255) as u8;
        }
    }
}

impl Decoder {
    /// Predicts a macroblock and adds its coefficients (12).
    fn reconstruct(&mut self, x: usize, y: usize, modes: &Modes, residue: &Residue) {
        let across = self.across;
        let [luma, first, second] = &mut self.planes;
        match modes.large {
            Some(mode) => {
                large_block(luma, x, y, 16, mode);
                for (i, block) in residue.0[..16].iter().enumerate() {
                    let at = (y * 16 + i / 4 * 4) * luma.stride + x * 16 + i % 4 * 4;
                    add_block(&mut luma.data[at..], luma.stride, block);
                }
            }
            None => {
                // The four pixels above and right of the macroblock also count
                // for the blocks at its right edge below.
                let stride = luma.stride;
                let next = if y == 0 {
                    [127; 4]
                } else {
                    let line = (y * 16 - 1) * stride + x * 16;
                    if x + 1 < across {
                        let next = &luma.data[line + 16..line + 20];
                        [next[0], next[1], next[2], next[3]]
                    } else {
                        [luma.data[line + 15]; 4]
                    }
                };
                for (i, (mode, block)) in modes.small.iter().zip(&residue.0).enumerate() {
                    let (left, top) = (x * 16 + i % 4 * 4, y * 16 + i / 4 * 4);
                    small_block(luma, left, top, *mode, (i % 4 == 3).then_some(next));
                    add_block(&mut luma.data[top * stride + left..], stride, block);
                }
            }
        }
        for (plane, blocks) in [(first, &residue.0[16..20]), (second, &residue.0[20..])] {
            large_block(plane, x, y, 8, modes.chroma);
            for (i, block) in blocks.iter().enumerate() {
                let at = (y * 8 + i / 2 * 4) * plane.stride + x * 8 + i % 2 * 4;
                add_block(&mut plane.data[at..], plane.stride, block);
            }
        }
    }

    /// The filter of the edges (15).
    fn filter(&mut self, is_simple: bool, sharpness: i32) {
        for (i, filter) in self.filters.iter().enumerate() {
            let level = filter.level;
            if level == 0 {
                continue;
            }
            let (x, y) = (i % self.across, i / self.across);
            let mut inner = level >> i32::from(sharpness > 0) >> i32::from(sharpness > 4);
            if sharpness > 0 {
                inner = inner.min(9 - sharpness);
            }
            let inner = inner.max(1);
            let limit = 2 * level + inner;
            let variance = i32::from(level >= 15) + i32::from(level >= 40);
            for (number, plane) in self.planes.iter_mut().enumerate() {
                if is_simple && number > 0 {
                    break;
                }
                let size = if number == 0 { 16 } else { 8 };
                let stride = plane.stride;
                let start = y * size * stride + x * size;
                // First the edges from top to bottom.
                for (step, along, has_outer) in [(1, stride, x > 0), (stride, 1, y > 0)] {
                    let edges = (0..size).step_by(4).filter(|at| if *at == 0 { has_outer } else { filter.has_inner });
                    for at in edges {
                        let limit = if at == 0 { limit + 4 } else { limit };
                        for i in 0..size {
                            let place = start + at * step + i * along;
                            if is_simple {
                                simple_edge(&mut plane.data, place, step, limit);
                            } else {
                                edge(&mut plane.data, place, step, at == 0, [limit, inner, variance]);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn clamp(value: i32) -> i32 {
    value.clamp(-128, 127)
}

/// Changes the two pixels at an edge, and says by how much.
fn change(data: &mut [u8], at: usize, step: usize, difference: i32) -> i32 {
    let (a, b) = (clamp(difference + 4) >> 3, clamp(difference + 3) >> 3);
    put(data, at, -a);
    put(data, at - step, b);
    a
}

fn put(data: &mut [u8], at: usize, change: i32) {
    data[at] = (i32::from(data[at]) + change).clamp(0, 255) as u8;
}

/// 15.2
fn simple_edge(data: &mut [u8], at: usize, step: usize, limit: i32) {
    let [p1, p0, q0, q1] = [at - 2 * step, at - step, at, at + step].map(|at| i32::from(data[at]));
    if (p0 - q0).abs() * 2 + (p1 - q1).abs() / 2 <= limit {
        change(data, at, step, clamp(clamp(p1 - q1) + 3 * (q0 - p0)));
    }
}

/// 15.3
fn edge(data: &mut [u8], at: usize, step: usize, is_outer: bool, [limit, inner, variance]: [i32; 3]) {
    let p: [i32; 4] = std::array::from_fn(|i| i32::from(data[at - (i + 1) * step]));
    let q: [i32; 4] = std::array::from_fn(|i| i32::from(data[at + i * step]));
    let is_flat = |side: &[i32; 4]| side.windows(2).all(|pair| (pair[0] - pair[1]).abs() <= inner);
    if (p[0] - q[0]).abs() * 2 + (p[1] - q[1]).abs() / 2 > limit || !is_flat(&p) || !is_flat(&q) {
        return;
    }
    let difference = 3 * (q[0] - p[0]);
    if (p[1] - p[0]).abs() > variance || (q[1] - q[0]).abs() > variance {
        change(data, at, step, clamp(clamp(p[1] - q[1]) + difference));
    } else if is_outer {
        let value = clamp(clamp(p[1] - q[1]) + difference);
        for (i, factor) in [27, 18, 9].into_iter().enumerate() {
            let a = (factor * value + 63) >> 7;
            put(data, at + i * step, -a);
            put(data, at - (i + 1) * step, a);
        }
    } else {
        let a = (change(data, at, step, clamp(difference)) + 1) >> 1;
        put(data, at + step, -a);
        put(data, at - 2 * step, a);
    }
}
