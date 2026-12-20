//! Lossless WebP images (RFC 9649 3).

use super::{err, tables::NEAR};
use telchar_syntax::Result;

/// The order of the lengths of codes for lengths (3.7.2.1.2).
const LENGTH_ORDER: [usize; 19] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
/// How many symbols the codes of a group have, without those of the cache.
const ALPHABETS: [usize; 5] = [256 + 24, 256, 256, 256, 40];
const MAX_LENGTH: usize = 15;
const BLACK: u32 = 0xFF00_0000;

/// Reads bits, the lowest one of each byte first.
pub(super) struct Bits<'a> {
    data: &'a [u8],
    next: usize,
    value: u64,
    count: u32,
    /// Bits that were read after the end.
    missing: u32,
}

impl<'a> Bits<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, next: 0, value: 0, count: 0, missing: 0 }
    }

    /// Makes sure that 32 bits are there; after the end, zeros.
    fn fill(&mut self) {
        while self.count <= 56 {
            if let Some(byte) = self.data.get(self.next) {
                self.value |= u64::from(*byte) << self.count;
                self.next += 1;
            } else {
                self.missing = self.missing.saturating_add(8);
            }
            self.count += 8;
        }
    }

    fn skip(&mut self, count: u32) {
        self.value >>= count;
        self.count -= count;
    }

    pub(super) fn read(&mut self, count: u32) -> u32 {
        self.fill();
        let value = self.value & ((1 << count) - 1);
        self.skip(count);
        value as u32
    }

    fn flag(&mut self) -> bool {
        self.read(1) == 1
    }

    /// An error if more was read than there is.
    fn check(&self) -> Result<()> {
        if self.missing > self.count { Err(err("the picture is not complete")) } else { Ok(()) }
    }
}

/// A prefix code (3.7.2).
#[derive(Default)]
struct Code {
    /// The symbols in the order of their codes.
    symbols: Vec<u16>,
    /// How many codes have each length.
    counts: [u16; MAX_LENGTH + 1],
    /// Symbols and lengths by the next bits, for short codes.
    short: Vec<(u16, u8)>,
}

const SHORT: u32 = 8;

impl Code {
    /// A code with the lengths of all symbols.
    fn new(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0; MAX_LENGTH + 1];
        for length in lengths {
            counts[usize::from(*length)] += 1;
        }
        counts[0] = 0;
        let mut symbols = Vec::new();
        for length in 1..=MAX_LENGTH as u8 {
            if counts[usize::from(length)] > 0 {
                symbols.extend((0u16..).zip(lengths).filter(|(_, l)| **l == length).map(|(symbol, _)| symbol));
            }
        }
        if symbols.is_empty() {
            return Err(err("a code has no symbols"));
        }
        if symbols.len() == 1 {
            // It has no bits.
            return Ok(Self { symbols, counts, short: Vec::new() });
        }
        let used: u32 = (1..=MAX_LENGTH).map(|length| u32::from(counts[length]) << (MAX_LENGTH - length)).sum();
        if used != 1 << MAX_LENGTH {
            return Err(err("a code is not complete"));
        }
        let longest = (1..=MAX_LENGTH).rev().find(|length| counts[*length] > 0).unwrap_or(1) as u32;
        let bits = longest.min(SHORT);
        let mut out = Self { symbols, counts, short: Vec::new() };
        out.short = (0..1u64 << bits).map(|value| out.find(value, bits as usize).unwrap_or((0, 0))).collect();
        Ok(out)
    }

    fn single(symbol: u16) -> Self {
        Self { symbols: vec![symbol], ..Self::default() }
    }

    /// The symbol for the next bits and its length.
    fn find(&self, mut value: u64, longest: usize) -> Option<(u16, u8)> {
        let (mut code, mut first, mut index) = (0, 0, 0);
        for length in 1..=longest {
            code |= (value & 1) as usize;
            value >>= 1;
            let count = usize::from(self.counts[length]);
            if code < first + count {
                return Some((self.symbols[index + code - first], length as u8));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }

    fn read(&self, bits: &mut Bits<'_>) -> usize {
        if self.short.is_empty() {
            return usize::from(self.symbols[0]);
        }
        bits.fill();
        let (mut symbol, mut length) = self.short[bits.value as usize & (self.short.len() - 1)];
        if length == 0 {
            (symbol, length) = self.find(bits.value, MAX_LENGTH).unwrap_or((0, 1));
        }
        bits.skip(u32::from(length));
        usize::from(symbol)
    }

    /// Reads a code (3.7.2.1).
    fn parse(bits: &mut Bits<'_>, size: usize) -> Result<Self> {
        if bits.flag() {
            let has_two = bits.flag();
            let width = if bits.flag() { 8 } else { 1 };
            let first = bits.read(width) as usize;
            let second = if has_two { bits.read(8) as usize } else { first };
            if first.max(second) >= size {
                return Err(err("a code has a wrong symbol"));
            }
            if first == second {
                return Ok(Self::single(first as u16));
            }
            let mut lengths = vec![0; first.max(second) + 1];
            (lengths[first], lengths[second]) = (1, 1);
            return Self::new(&lengths);
        }
        let mut lengths = [0; 19];
        for at in LENGTH_ORDER.iter().take(bits.read(4) as usize + 4) {
            lengths[*at] = bits.read(3) as u8;
        }
        let code = Self::new(&lengths)?;
        let mut left = if bits.flag() {
            let width = 2 + 2 * bits.read(3);
            2 + bits.read(width) as usize
        } else {
            size
        };
        let mut lengths = Vec::with_capacity(size);
        let mut last = 8;
        while lengths.len() < size && left > 0 {
            left -= 1;
            let (length, count) = match code.read(bits) {
                16 => (last, 3 + bits.read(2)),
                17 => (0, 3 + bits.read(3)),
                18 => (0, 11 + bits.read(7)),
                length => (length as u8, 1),
            };
            if length != 0 {
                last = length;
            }
            if lengths.len() + count as usize > size {
                return Err(err("a code has too many symbols"));
            }
            lengths.extend((0..count).map(|_| length));
        }
        bits.check()?;
        Self::new(&lengths)
    }
}

/// How pixels were changed before (3.5).
enum Transform {
    Predict {
        bits: u32,
        modes: Vec<u32>,
    },
    Color {
        bits: u32,
        factors: Vec<u32>,
    },
    SubtractGreen,
    /// The colours, how many bits of x select a part of a pixel, and the
    /// width before.
    Index {
        colors: Vec<u32>,
        bits: u32,
        width: usize,
    },
}

fn blocks(size: usize, bits: u32) -> usize {
    size.div_ceil(1 << bits)
}

/// The sum of each component.
fn add(a: u32, b: u32) -> u32 {
    let odd = (a & 0xFF00_FF00).wrapping_add(b & 0xFF00_FF00) & 0xFF00_FF00;
    odd | (a & 0x00FF_00FF).wrapping_add(b & 0x00FF_00FF) & 0x00FF_00FF
}

/// Decodes the pixels of an image as alpha, red, green and blue. `bits` is
/// after the header.
pub(super) fn decode(bits: &mut Bits<'_>, width: usize, height: usize) -> Result<Vec<u32>> {
    let mut transforms: Vec<Transform> = Vec::new();
    let mut across = width;
    while bits.flag() {
        let transform = match bits.read(2) {
            kind @ (0 | 1) => {
                let size = bits.read(3) + 2;
                let data = pixels(bits, blocks(across, size), blocks(height, size), false)?;
                if kind == 0 {
                    Transform::Predict { bits: size, modes: data }
                } else {
                    Transform::Color { bits: size, factors: data }
                }
            }
            2 => Transform::SubtractGreen,
            _ => {
                let count = bits.read(8) as usize + 1;
                let mut colors = pixels(bits, count, 1, false)?;
                for i in 1..count {
                    colors[i] = add(colors[i], colors[i - 1]);
                }
                let packed = match count {
                    0..=2 => 3,
                    3..=4 => 2,
                    5..=16 => 1,
                    _ => 0,
                };
                let before = across;
                across = blocks(across, packed);
                Transform::Index { colors, bits: packed, width: before }
            }
        };
        if transforms.iter().any(|t| std::mem::discriminant(t) == std::mem::discriminant(&transform)) {
            return Err(err("a transformation is there twice"));
        }
        transforms.push(transform);
    }
    let mut out = pixels(bits, across, height, true)?;
    for transform in transforms.iter().rev() {
        match transform {
            Transform::Predict { bits, modes } => predict(&mut out, across, *bits, modes),
            Transform::Color { bits, factors } => color(&mut out, across, *bits, factors),
            Transform::SubtractGreen => {
                for pixel in &mut out {
                    let green = *pixel >> 8 & 0xFF;
                    *pixel = add(*pixel, green << 16 | green);
                }
            }
            Transform::Index { colors, bits, width } => {
                (out, across) = (look_up(&out, across, colors, *bits, *width), *width);
            }
        }
    }
    Ok(out)
}

/// The pixels of indices, of which up to eight are in one.
fn look_up(data: &[u32], across: usize, colors: &[u32], bits: u32, width: usize) -> Vec<u32> {
    let size = 8 >> bits;
    let mut out = Vec::with_capacity(width * (data.len() / across));
    for line in data.chunks_exact(across) {
        out.extend((0..width).map(|x| {
            let part = (x & ((1 << bits) - 1)) * size;
            let index = line[x >> bits] >> (8 + part) & ((1 << size) - 1);
            // Others are transparent (3.5.4).
            colors.get(index as usize).copied().unwrap_or(0)
        }));
    }
    out
}

/// The transformation of colours (3.5.2).
fn color(data: &mut [u32], across: usize, bits: u32, factors: &[u32]) {
    let delta = |factor: u32, value: u32| ((i32::from(factor as u8 as i8) * i32::from(value as u8 as i8)) >> 5) as u32;
    for (y, line) in data.chunks_exact_mut(across).enumerate() {
        let factors = &factors[(y >> bits) * blocks(across, bits)..];
        for (x, pixel) in line.iter_mut().enumerate() {
            let factor = factors[x >> bits];
            let green = *pixel >> 8;
            let red = (*pixel >> 16).wrapping_add(delta(factor, green)) & 0xFF;
            let blue = pixel.wrapping_add(delta(factor >> 8, green)).wrapping_add(delta(factor >> 16, red)) & 0xFF;
            *pixel = *pixel & 0xFF00_FF00 | red << 16 | blue;
        }
    }
}

/// The transformation with predictions (3.5.1).
fn predict(data: &mut [u32], across: usize, bits: u32, modes: &[u32]) {
    let columns = blocks(across, bits);
    for at in 0..data.len() {
        let (x, y) = (at % across, at / across);
        let expected = match (x, y) {
            (0, 0) => BLACK,
            (_, 0) => data[at - 1],
            (0, _) => data[at - across],
            _ => {
                let (left, top) = (data[at - 1], data[at - across]);
                // In the last column, this is the first pixel of the same row.
                let (corner, next) = (data[at - across - 1], data[at - across + 1]);
                let mode = modes[(y >> bits) * columns + (x >> bits)] >> 8 & 0xF;
                prediction(mode, left, top, corner, next)
            }
        };
        data[at] = add(data[at], expected);
    }
}

fn average(a: u32, b: u32) -> u32 {
    ((a ^ b) & 0xFEFE_FEFE) / 2 + (a & b)
}

fn prediction(mode: u32, left: u32, top: u32, corner: u32, next: u32) -> u32 {
    let each = |f: fn(i32, i32, i32) -> i32| {
        let part = |color: u32, shift: u32| (color >> shift & 0xFF) as i32;
        [0, 8, 16, 24].into_iter().fold(0, |sum, shift| {
            let value = f(part(left, shift), part(top, shift), part(corner, shift));
            sum | (value.clamp(0, 255) as u32) << shift
        })
    };
    match mode {
        1 => left,
        2 => top,
        3 => next,
        4 => corner,
        5 => average(average(left, next), top),
        6 => average(left, corner),
        7 => average(left, top),
        8 => average(corner, top),
        9 => average(top, next),
        10 => average(average(left, corner), average(top, next)),
        11 => {
            let distance = |a: u32, b: u32| -> u32 {
                a.to_le_bytes().into_iter().zip(b.to_le_bytes()).map(|(a, b)| u32::from(a.abs_diff(b))).sum()
            };
            if distance(top, corner) < distance(left, corner) { left } else { top }
        }
        12 => each(|left, top, corner| left + top - corner),
        13 => each(|left, top, corner| {
            let middle = (left + top) / 2;
            middle + (middle - corner) / 2
        }),
        _ => BLACK,
    }
}

/// A length or a distance (3.6.2).
fn number(symbol: usize, bits: &mut Bits<'_>) -> usize {
    if symbol < 4 {
        return symbol + 1;
    }
    let extra = (symbol as u32 - 2) >> 1;
    ((2 + (symbol & 1)) << extra) + bits.read(extra) as usize + 1
}

/// Decodes the entropy-coded part of an image (3.6, 3.7). Only the `main` one
/// can have several groups of codes.
fn pixels(bits: &mut Bits<'_>, width: usize, height: usize, main: bool) -> Result<Vec<u32>> {
    let cache_bits = if bits.flag() { bits.read(4) } else { 0 };
    if cache_bits > 11 {
        return Err(err("the cache for colours is too large"));
    }
    let (mut group_bits, mut numbers) = (0, Vec::new());
    if main && bits.flag() {
        group_bits = bits.read(3) + 2;
        numbers = pixels(bits, blocks(width, group_bits), blocks(height, group_bits), false)?;
        numbers.iter_mut().for_each(|pixel| *pixel = *pixel >> 8 & 0xFFFF);
    }
    let count = numbers.iter().max().map_or(1, |last| *last as usize + 1);
    let mut groups = Vec::new();
    for _ in 0..count {
        let mut codes: [Code; 5] = Default::default();
        for (i, (code, size)) in codes.iter_mut().zip(ALPHABETS).enumerate() {
            let cache = if i == 0 && cache_bits > 0 { 1 << cache_bits } else { 0 };
            *code = Code::parse(bits, size + cache)?;
        }
        bits.check()?;
        groups.push(codes);
    }

    let total = width * height;
    let columns = blocks(width, group_bits);
    let mut cache = vec![0u32; if cache_bits > 0 { 1 << cache_bits } else { 0 }];
    let place = |color: u32| (color.wrapping_mul(0x1E35_A7BD) >> (32 - cache_bits)) as usize;
    let mut out: Vec<u32> = Vec::new();
    // Colours get into the cache when somebody looks for one.
    let mut cached = 0;
    let mut group = &groups[0];
    while out.len() < total {
        if !numbers.is_empty() {
            let (x, y) = (out.len() % width, out.len() / width);
            group = &groups[numbers[(y >> group_bits) * columns + (x >> group_bits)] as usize];
        }
        let symbol = group[0].read(bits);
        if symbol < 256 {
            let red = group[1].read(bits);
            let blue = group[2].read(bits);
            let alpha = group[3].read(bits);
            out.push((alpha << 24 | red << 16 | symbol << 8 | blue) as u32);
        } else if symbol < ALPHABETS[0] {
            let length = number(symbol - 256, bits);
            let distance = number(group[4].read(bits), bits);
            let distance = match NEAR.get(distance - 1) {
                Some(near) => {
                    let (above, left) = (usize::from(near >> 4), 8 - (near & 0xF) as isize);
                    (above * width).checked_add_signed(left).unwrap_or(0).max(1)
                }
                None => distance - NEAR.len(),
            };
            if distance > out.len() || length > total - out.len() {
                return Err(err("a copy is outside of the picture"));
            }
            let start = out.len() - distance;
            for i in start..start + length {
                out.push(out[i]);
            }
        } else {
            for color in &out[cached..] {
                cache[place(*color)] = *color;
            }
            cached = out.len();
            out.push(cache[symbol - ALPHABETS[0]]);
        }
        bits.check()?;
    }
    Ok(out)
}
