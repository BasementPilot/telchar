//! QR Code (ISO/IEC 18004), in all versions from 1 to 40, also with GS1
//! element strings.

use crate::gs1::{self, Item};
use crate::reed_solomon::Field;
use crate::{Barcode, invalid, too_long};
use telchar_syntax::Result;

/// How much of a QR code can be damaged or covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QrLevel {
    /// About 7 % of the codewords.
    Low,
    /// About 15 %, which is usual.
    #[default]
    Medium,
    /// About 25 %.
    Quartile,
    /// About 30 %.
    High,
}

/// How a QR code is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrOptions {
    /// The error correction level.
    pub level: QrLevel,
    /// The smallest version that is used, from 1 to 40, for example so that
    /// several codes have the same size. A version has 17 + 4 · version
    /// modules on each side.
    pub min_version: u8,
    /// Whether text beyond ASCII is marked as UTF-8 (ECI 26). The standard
    /// wants that, because other text is ISO 8859-1 (Latin-1). Set it to
    /// `false` if rules for the content define the encoding themselves, as
    /// for payments; most readers recognize UTF-8 without the mark.
    pub mark_utf8: bool,
    /// Leaves a light square in the middle for a logo, with this part of the
    /// side of the code, in percent; 0 for none. About 20 to 25 is usual,
    /// with [`QrLevel::High`]. The code gets larger if necessary, so that at
    /// most half of the error correction is used up. It is an error if that
    /// is not possible.
    pub logo_percent: u8,
}

impl Default for QrOptions {
    fn default() -> Self {
        Self { level: QrLevel::Medium, min_version: 1, mark_utf8: true, logo_percent: 0 }
    }
}

const LAST_VERSION: usize = 40;
/// More digits are not possible.
const MAX_LENGTH: usize = 7089;

/// Error correction codewords in each block, by level and version.
const CORRECTION: [[u8; LAST_VERSION]; 4] = [
    [
        7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28,
        28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    ],
    [
        13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30, 30, 30, 28, 30, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
];

/// The number of blocks, by level and version.
const BLOCKS: [[u8; LAST_VERSION]; 4] = [
    [
        1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18,
        19, 19, 20, 21, 22, 24, 25,
    ],
    [
        1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31,
        33, 35, 37, 38, 40, 43, 45, 47, 49,
    ],
    [
        1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29, 34, 34, 35, 38, 40,
        43, 45, 48, 51, 53, 56, 59, 62, 65, 68,
    ],
    [
        1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45, 48,
        51, 54, 57, 60, 63, 66, 70, 74, 77, 81,
    ],
];

impl Barcode {
    /// A QR code with a text. Parts with digits or capital letters take less
    /// room than others.
    pub fn qr_code(text: &str, options: &QrOptions) -> Result<Self> {
        if text.is_empty() {
            return Err(invalid("a QR code needs a text"));
        }
        let length = text.chars().count();
        if length > MAX_LENGTH {
            return Err(too_long("QR code"));
        }
        let is_marked = options.mark_utf8 && !text.is_ascii();
        let parts = |version: usize| {
            let mut bits = Bits::default();
            if is_marked {
                bits.push(0b0111, 4);
                bits.push(26, 8);
            }
            write_parts(text, version, false, &mut bits);
            bits
        };
        symbol(parts, options, text.to_owned())
    }

    /// A QR code with GS1 element strings: application identifiers with
    /// their values, such as `[("01", "09501101530003"), ("10", "AB-123")]`
    /// (GS1 QR Code). Check digits are verified. For links that phones open,
    /// see [`crate::gs1_digital_link`].
    pub fn gs1_qr_code(elements: &[(&str, &str)], options: &QrOptions) -> Result<Self> {
        let (items, text) = gs1::items(elements)?;
        // The separator is the character GS, as in GS1 codes of bytes.
        let data: String = items
            .iter()
            .map(|item| match item {
                Item::Byte(b) => char::from(*b),
                Item::Separator => SEPARATOR,
            })
            .collect();
        let parts = |version: usize| {
            let mut bits = Bits::default();
            // FNC1 in the first position.
            bits.push(0b0101, 4);
            write_parts(&data, version, true, &mut bits);
            bits
        };
        symbol(parts, &QrOptions { mark_utf8: false, ..options.clone() }, text)
    }

    /// A QR code with bytes that are no text. Programs that read it may
    /// take them for text in any encoding.
    pub fn qr_code_of_bytes(data: &[u8], options: &QrOptions) -> Result<Self> {
        if data.is_empty() {
            return Err(invalid("a QR code needs data"));
        }
        if data.len() > MAX_LENGTH {
            return Err(too_long("QR code"));
        }
        symbol(|version| byte_bits(data, version), options, String::new())
    }
}

/// A code in which the whole text is bytes in UTF-8, without a mark for it.
pub(crate) fn bytes_with_text(text: String, options: &QrOptions) -> Result<Barcode> {
    symbol(|version| byte_bits(text.as_bytes(), version), options, text.clone())
}

fn byte_bits(data: &[u8], version: usize) -> Bits {
    let mut bits = Bits::default();
    write_bytes(data, version, &mut bits);
    bits
}

/// The separator of GS1 element strings in the text of a code.
pub(crate) const SEPARATOR: char = '\u{1d}';

fn write_parts(text: &str, version: usize, is_gs1: bool, bits: &mut Bits) {
    let heads = MODES.map(|mode| Some(4 + mode.count_bits(version)));
    // Bytes take every character.
    for (mode, part) in divide(text, heads, is_gs1).unwrap_or_default() {
        let indicator = [0b0001, 0b0010, 0b0100][mode as usize];
        mode.write(part, (indicator, 4), mode.count_bits(version), is_gs1, bits);
    }
}

#[derive(Default)]
pub(crate) struct Bits(pub(crate) Vec<bool>);

impl Bits {
    pub(crate) fn push(&mut self, value: usize, count: usize) {
        self.0.extend((0..count).rev().map(|i| value >> i & 1 == 1));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Digits,
    Capitals,
    Bytes,
}

const MODES: [Mode; 3] = [Mode::Digits, Mode::Capitals, Mode::Bytes];

impl Mode {
    /// The bits of the field with the number of characters.
    fn count_bits(self, version: usize) -> usize {
        let sizes = match self {
            Self::Digits => [10, 12, 14],
            Self::Capitals => [9, 11, 13],
            Self::Bytes => [8, 16, 16],
        };
        sizes[usize::from(version > 9) + usize::from(version > 26)]
    }

    /// The size of a character in sixths of a bit. In GS1 codes, capitals
    /// show the separator as `%`, and `%` as `%%` (ISO/IEC 18004 7.4.8.1).
    fn cost(self, c: char, is_gs1: bool) -> Option<usize> {
        match self {
            Self::Digits => c.is_ascii_digit().then_some(20),
            Self::Capitals if is_gs1 && c == '%' => Some(66),
            Self::Capitals if is_gs1 && c == SEPARATOR => Some(33),
            Self::Capitals => capital(c).map(|_| 33),
            Self::Bytes => Some(48 * c.len_utf8()),
        }
    }

    /// Writes a part with its indicator (value and bits) and the number of
    /// its characters.
    pub(crate) fn write(self, part: &str, indicator: (usize, usize), count: usize, is_gs1: bool, bits: &mut Bits) {
        let values: Vec<usize> = match self {
            Self::Bytes => {
                bits.push(indicator.0, indicator.1);
                bits.push(part.len(), count);
                return part.bytes().for_each(|b| bits.push(b.into(), 8));
            }
            Self::Digits => part.bytes().map(|b| usize::from(b - b'0')).collect(),
            Self::Capitals => part
                .chars()
                .flat_map(|c| match c {
                    '%' if is_gs1 => [capital('%'), capital('%')],
                    SEPARATOR => [capital('%'), None],
                    c => [capital(c), None],
                })
                .flatten()
                .collect(),
        };
        let (size, base) = if self == Self::Digits { (3, 10) } else { (2, 45) };
        bits.push(indicator.0, indicator.1);
        bits.push(values.len(), count);
        for group in values.chunks(size) {
            let count = if size == 3 { [4, 7, 10][group.len() - 1] } else { [6, 11][group.len() - 1] };
            bits.push(group.iter().fold(0, |sum, v| sum * base + v), count);
        }
    }
}

fn write_bytes(data: &[u8], version: usize, bits: &mut Bits) {
    bits.push(0b0100, 4);
    bits.push(data.len(), Mode::Bytes.count_bits(version));
    data.iter().for_each(|&b| bits.push(b.into(), 8));
}

/// The value in the mode for capital letters.
pub(crate) fn capital(c: char) -> Option<usize> {
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:".find(c)
}

/// The division of a text into parts that needs the fewest bits. `heads`
/// are the bits of the indicator and the count of each mode, `None` for
/// modes that cannot be used. `None` if a character fits in no mode.
pub(crate) fn divide(text: &str, heads: [Option<usize>; 3], is_gs1: bool) -> Option<Vec<(Mode, &str)>> {
    // For each character and mode: the mode before it on the shortest way.
    let mut before = Vec::with_capacity(text.len());
    let heads = heads.map(|head| head.map_or(usize::MAX, |bits| 6 * bits));
    let mut costs = heads;
    for c in text.chars() {
        let mut next = [usize::MAX; 3];
        let mut from = [0; 3];
        for (to, mode) in MODES.into_iter().enumerate() {
            let Some(cost) = mode.cost(c, is_gs1).filter(|_| heads[to] != usize::MAX) else { continue };
            for (old, &sum) in costs.iter().enumerate().filter(|(_, sum)| **sum != usize::MAX) {
                // Parts end with a whole bit.
                let sum = if old == to { sum } else { sum.div_ceil(6) * 6 + heads[to] } + cost;
                if sum < next[to] {
                    (next[to], from[to]) = (sum, old);
                }
            }
        }
        before.push(from);
        costs = next;
    }
    let mut mode = (0..3).min_by_key(|&m| costs[m].div_ceil(6)).unwrap_or(2);
    if costs[mode] == usize::MAX {
        return None;
    }
    let mut modes = vec![mode; before.len()];
    for (at, from) in before.iter().enumerate().rev() {
        modes[at] = mode;
        mode = from[mode];
    }
    let mut parts: Vec<(Mode, &str)> = Vec::new();
    let mut start = 0;
    for ((at, c), pair) in text.char_indices().zip(modes.windows(2).map(Some).chain([None])) {
        if pair.is_none_or(|pair| pair[0] != pair[1]) {
            let end = at + c.len_utf8();
            let mode = pair.map_or(modes.last(), |pair| pair.first()).copied().unwrap_or(2);
            parts.push((MODES[mode], &text[start..end]));
            start = end;
        }
    }
    Some(parts)
}

/// The codewords that a version has room for.
fn capacity(version: usize) -> usize {
    let side = 17 + 4 * version;
    let aligned = if version > 1 { version / 7 + 2 } else { 0 };
    // Finder patterns with their formats, and timing patterns.
    let mut used = 3 * 64 + 31 + 2 * (side - 16);
    if aligned > 0 {
        // Some alignment patterns would be in finder patterns, and others
        // have 5 modules in common with a timing pattern.
        used += 25 * (aligned * aligned - 3) - 10 * (aligned - 2);
    }
    if version > 6 {
        used += 36;
    }
    (side * side - used) / 8
}

fn symbol(parts: impl Fn(usize) -> Bits, options: &QrOptions, text: String) -> Result<Barcode> {
    let first = usize::from(options.min_version);
    if !(1..=LAST_VERSION).contains(&first) {
        return Err(invalid("the version of a QR code shall be 1 to 40"));
    }
    let level = options.level as usize;
    let mut bits = parts(first);
    let mut is_covered = false;
    for version in first..=LAST_VERSION {
        if version > first && matches!(version, 10 | 27) {
            // The numbers of characters have more bits now.
            bits = parts(version);
        }
        let (blocks, correction) =
            (usize::from(BLOCKS[level][version - 1]), usize::from(CORRECTION[level][version - 1]));
        let data = capacity(version) - blocks * correction;
        if bits.0.len() <= data * 8 {
            let logo = logo_space(version, options.logo_percent);
            if logo > 0 && !leaves_reserve(version, logo, blocks, correction) {
                is_covered = true;
                continue;
            }
            let codewords = interleave(&fill(bits, data), blocks, correction);
            return Ok(draw(version, options.level, &codewords, logo, text));
        }
    }
    if is_covered {
        return Err(invalid("the space for the logo is too large for the error correction of the QR code"));
    }
    Err(too_long("QR code"))
}

/// The side of the space for a logo in modules. It is odd, like the side of
/// the code, to be in the middle.
fn logo_space(version: usize, percent: u8) -> usize {
    let side = 17 + 4 * version;
    (side * usize::from(percent)).div_ceil(100) | usize::from(percent > 0)
}

/// Whether the logo covers only data, and in each block at most half of the
/// codewords that can be corrected.
fn leaves_reserve(version: usize, logo: usize, blocks: usize, correction: usize) -> bool {
    let grid = Grid::new(version);
    let start = grid.side.saturating_sub(logo) / 2;
    // Formats and timing patterns end before the modules with this number.
    if start < 9 {
        return false;
    }
    let total = capacity(version);
    let mut is_lost = vec![false; total];
    for (i, at) in grid.places().into_iter().enumerate().take(total * 8) {
        is_lost[i / 8] |= is_in_logo(at, grid.side, logo);
    }
    let data = total - blocks * correction;
    let (size, long) = (data / blocks, data % blocks);
    // The codewords are from the blocks in turn. Only the last blocks have
    // the last one of the data.
    let block_of = |i: usize| match i {
        i if i < size * blocks => i % blocks,
        i if i < data => blocks - long + i - size * blocks,
        i => (i - data) % blocks,
    };
    let mut lost = vec![0; blocks];
    (0..total).filter(|&i| is_lost[i]).for_each(|i| lost[block_of(i)] += 1);
    // Two codewords correct one.
    lost.iter().all(|count| count * 4 <= correction)
}

fn is_in_logo(at: usize, side: usize, logo: usize) -> bool {
    let start = (side - logo) / 2;
    [at % side, at / side].iter().all(|i| (start..start + logo).contains(i))
}

/// The data with the end mark and padding, as codewords.
fn fill(Bits(mut bits): Bits, size: usize) -> Vec<u8> {
    bits.resize((bits.len() + 4).min(size * 8), false);
    let byte = |bits: &[bool]| bits.iter().enumerate().fold(0, |byte, (i, &bit)| byte | u8::from(bit) << (7 - i));
    let mut out: Vec<u8> = bits.chunks(8).map(byte).collect();
    let missing = size - out.len();
    out.extend([0xEC, 0x11].into_iter().cycle().take(missing));
    out
}

fn interleave(data: &[u8], count: usize, correction: usize) -> Vec<u8> {
    let field = Field::new(8, 0x11D);
    let generator = field.generator(correction, 0);
    let (size, long) = (data.len() / count, data.len() % count);
    let mut blocks = Vec::with_capacity(count);
    let mut rest = data;
    for block in 0..count {
        // The last blocks have one more.
        let (own, after) = rest.split_at(size + usize::from(block >= count - long));
        blocks.push((own, field.correction(own.iter().map(|b| u16::from(*b)), &generator)));
        rest = after;
    }
    let of_data = (0..=size).flat_map(|i| blocks.iter().filter_map(move |(data, _)| data.get(i).copied()));
    let of_correction =
        (0..correction).flat_map(|i| blocks.iter().filter_map(move |(_, codes)| codes.get(i).map(|c| *c as u8)));
    of_data.chain(of_correction).collect()
}

struct Grid {
    side: usize,
    dark: Vec<bool>,
    /// Modules that have no data.
    is_function: Vec<bool>,
}

impl Grid {
    /// A symbol without data.
    fn new(version: usize) -> Self {
        let side = 17 + 4 * version;
        let mut grid = Self { side, dark: vec![false; side * side], is_function: vec![false; side * side] };
        grid.patterns(version);
        grid.format(QrLevel::Low, 0);
        grid
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        let at = y * self.side + x;
        self.dark[at] = dark;
        self.is_function[at] = true;
    }

    fn patterns(&mut self, version: usize) {
        for i in 0..self.side {
            self.set(6, i, i % 2 == 0);
            self.set(i, 6, i % 2 == 0);
        }
        let last = self.side - 7;
        for (left, top) in [(0, 0), (last, 0), (0, last)] {
            // With the light modules around them.
            for y in top.max(1) - 1..(top + 8).min(self.side) {
                for x in left.max(1) - 1..(left + 8).min(self.side) {
                    let distance = x.abs_diff(left + 3).max(y.abs_diff(top + 3));
                    self.set(x, y, !matches!(distance, 2 | 4));
                }
            }
        }
        let centres = alignment(version);
        for (i, &x) in centres.iter().enumerate() {
            for (j, &y) in centres.iter().enumerate() {
                let end = centres.len() - 1;
                if !matches!((i, j), (0, 0)) && (i, j) != (0, end) && (i, j) != (end, 0) {
                    for (dx, dy) in (0..25).map(|n| (n % 5, n / 5)) {
                        self.set(x + dx - 2, y + dy - 2, dx.abs_diff(2).max(dy.abs_diff(2)) != 1);
                    }
                }
            }
        }
        if version > 6 {
            let mut rest = version;
            for _ in 0..12 {
                rest = (rest << 1) ^ ((rest >> 11) * 0x1F25);
            }
            let bits = version << 12 | rest;
            for i in 0..18 {
                let (a, b) = (self.side - 11 + i % 3, i / 3);
                self.set(a, b, bits >> i & 1 == 1);
                self.set(b, a, bits >> i & 1 == 1);
            }
        }
    }

    fn format(&mut self, level: QrLevel, mask: usize) {
        let level = [1, 0, 3, 2][level as usize];
        let data = level << 3 | mask;
        let mut rest = data;
        for _ in 0..10 {
            rest = (rest << 1) ^ ((rest >> 9) * 0x537);
        }
        let bits = (data << 10 | rest) ^ 0x5412;
        let bit = |i: usize| bits >> i & 1 == 1;
        for i in 0..15 {
            // Around the first finder pattern, without the timing patterns.
            let (x, y) = match i {
                0..=5 => (8, i),
                6 => (8, 7),
                7 => (8, 8),
                8 => (7, 8),
                _ => (14 - i, 8),
            };
            self.set(x, y, bit(i));
            let (x, y) = if i < 8 { (self.side - 1 - i, 8) } else { (8, self.side - 15 + i) };
            self.set(x, y, bit(i));
        }
        self.set(8, self.side - 8, true);
    }

    /// The modules for data, in their order: columns of two modules, upwards
    /// and downwards in turn, from the right.
    fn places(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut upwards = true;
        for right in (1..self.side).rev().step_by(2).map(|x| if x <= 6 { x - 1 } else { x }).filter(|&x| x > 0) {
            for step in 0..self.side {
                let y = if upwards { self.side - 1 - step } else { step };
                out.extend(
                    [right, right - 1].map(|x| y * self.side + x).into_iter().filter(|&at| !self.is_function[at]),
                );
            }
            upwards = !upwards;
        }
        out
    }

    fn mask(&mut self, mask: usize) {
        for y in 0..self.side {
            for x in 0..self.side {
                let inverts = match mask {
                    0 => (x + y) % 2,
                    1 => y % 2,
                    2 => x % 3,
                    3 => (x + y) % 3,
                    4 => (x / 3 + y / 2) % 2,
                    5 => x * y % 2 + x * y % 3,
                    6 => (x * y % 2 + x * y % 3) % 2,
                    _ => ((x + y) % 2 + x * y % 3) % 2,
                } == 0;
                let at = y * self.side + x;
                self.dark[at] ^= inverts && !self.is_function[at];
            }
        }
    }

    /// How difficult the symbol is to read: long runs, blocks, what looks
    /// like a finder pattern, and too many dark or light modules.
    fn penalty(&self) -> usize {
        let side = self.side;
        let mut sum = 0;
        for line in 0..2 * side {
            let module = |i: usize| self.dark[if line < side { line * side + i } else { i * side + line - side }];
            let (mut run, mut last) = (0, None);
            // The modules before, with light ones around the symbol.
            let mut window = 0u32;
            for i in 0..side + 4 {
                let dark = i < side && module(i);
                window = (window << 1 | u32::from(dark)) & 0x7FF;
                if matches!(window, 0b101_1101_0000 | 0b000_0101_1101) {
                    sum += 40;
                }
                if i < side {
                    run = if last == Some(dark) { run + 1 } else { 1 };
                    last = Some(dark);
                    sum += match run {
                        5 => 3,
                        6.. => 1,
                        _ => 0,
                    };
                }
            }
        }
        for y in 1..side {
            for x in 1..side {
                let at = y * side + x;
                let dark = self.dark[at];
                if self.dark[at - 1] == dark && self.dark[at - side] == dark && self.dark[at - side - 1] == dark {
                    sum += 3;
                }
            }
        }
        let dark = self.dark.iter().filter(|d| **d).count();
        // Ten points for each 5 % of difference from one half.
        let total = side * side;
        sum + (dark * 20).abs_diff(total * 10) / total * 10
    }
}

/// The centres of the alignment patterns in each direction.
fn alignment(version: usize) -> Vec<usize> {
    if version == 1 {
        return Vec::new();
    }
    let count = version / 7 + 2;
    let last = 10 + 4 * version;
    // Even steps, with any difference before the second one.
    let step = if version == 32 { 26 } else { (4 * version + 4).div_ceil(2 * count - 2) * 2 };
    let mut out: Vec<usize> = (0..count - 1).map(|i| last - i * step).collect();
    out.push(6);
    out.reverse();
    out
}

fn draw(version: usize, level: QrLevel, codewords: &[u8], logo: usize, text: String) -> Barcode {
    let mut grid = Grid::new(version);
    let side = grid.side;
    // Some versions have a few modules that stay light.
    let bits = codewords.iter().flat_map(|byte| (0..8).rev().map(move |i| byte >> i & 1 == 1));
    for (at, bit) in grid.places().into_iter().zip(bits) {
        grid.dark[at] = bit;
    }
    let penalty = |mask: usize, grid: &mut Grid| {
        grid.format(level, mask);
        grid.mask(mask);
        let penalty = grid.penalty();
        grid.mask(mask);
        penalty
    };
    let best = (0..8).min_by_key(|&mask| penalty(mask, &mut grid)).unwrap_or(0);
    grid.format(level, best);
    grid.mask(best);
    if logo > 0 {
        (0..side * side).filter(|&at| is_in_logo(at, side, logo)).for_each(|at| grid.dark[at] = false);
    }
    Barcode { finder: 7, logo_space: logo, ..Barcode::matrix(side, grid.dark, 4, text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_places() {
        assert_eq!([1, 2, 7, 14, 40].map(capacity), [26, 44, 196, 581, 3706]);
        assert_eq!(alignment(2), [6, 18]);
        assert_eq!(alignment(7), [6, 22, 38]);
        assert_eq!(alignment(32), [6, 34, 60, 86, 112, 138]);
        assert_eq!(alignment(36), [6, 24, 50, 76, 102, 128, 154]);
        assert_eq!(alignment(40), [6, 30, 58, 86, 114, 142, 170]);
        for version in 1..=LAST_VERSION {
            assert_eq!(Grid::new(version).places().len() / 8, capacity(version), "{version}");
        }
    }

    fn parts_of(text: &str, version: usize, is_gs1: bool) -> Vec<(Mode, &str)> {
        divide(text, MODES.map(|mode| Some(4 + mode.count_bits(version))), is_gs1).unwrap()
    }

    #[test]
    fn parts() {
        use Mode::{Bytes, Capitals, Digits};
        let divide = |text, version| parts_of(text, version, false);
        assert_eq!(divide("0123456789", 1), [(Digits, "0123456789")]);
        assert_eq!(divide("ABC-12", 1), [(Capitals, "ABC-12")]);
        // Another part is not worth it for a few characters.
        assert_eq!(divide("abc12", 1), [(Bytes, "abc12")]);
        let text = "https://example.org/ 1234567890123456";
        assert_eq!(divide(text, 1), [(Bytes, "https://example.org/ "), (Digits, "1234567890123456")]);
        assert_eq!(divide("ÄÖ", 40), [(Bytes, "ÄÖ")]);
        // Modes that cannot be used, and characters that fit in none.
        let digits = [Some(7), None, None];
        assert_eq!(super::divide("123", digits, false), Some(vec![(Digits, "123")]));
        assert_eq!(super::divide("12A", digits, false), None);
    }

    #[test]
    fn gs1_parts() {
        use Mode::{Capitals, Digits};
        // The separator and % among capitals.
        let text = "10AB%\u{1d}2112345678901234";
        let parts = parts_of(text, 1, true);
        assert_eq!(parts, [(Capitals, "10AB%\u{1d}"), (Digits, "2112345678901234")]);
        let mut bits = Bits::default();
        Capitals.write("A%\u{1d}", (0b0010, 4), 9, true, &mut bits);
        // A and %, % and % as the separator: 4 values.
        let value =
            |from: usize, count: usize| bits.0[from..from + count].iter().fold(0, |v, b| v * 2 + usize::from(*b));
        assert_eq!((value(4, 9), value(13, 11), value(24, 11)), (4, 10 * 45 + 38, 38 * 45 + 38));
    }

    /// The example of the standard (Annex I).
    #[test]
    fn example_of_the_standard() {
        let mut bits = Bits::default();
        write_parts("01234567", 1, false, &mut bits);
        let data = [16, 32, 12, 86, 97, 128, 236, 17, 236, 17, 236, 17, 236, 17, 236, 17];
        assert_eq!(fill(bits, 16), data);
    }
}
