//! Aztec codes (ISO/IEC 24778).

use crate::reed_solomon::Field;
use crate::{Barcode, invalid, too_long};
use telchar_syntax::Result;

/// How an Aztec code is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AztecOptions {
    /// How much of the code is for error correction, in percent, from 5 to
    /// 95. The standard recommends 23.
    pub correction_percent: u8,
}

impl Default for AztecOptions {
    fn default() -> Self {
        Self { correction_percent: 23 }
    }
}

impl Barcode {
    /// An Aztec code with a text. Text beyond ASCII is marked as UTF-8
    /// (ECI 26). These codes need no quiet zone.
    pub fn aztec(text: &str, options: &AztecOptions) -> Result<Self> {
        symbol(!text.is_ascii(), text.as_bytes(), options, text.to_owned())
    }

    /// An Aztec code with bytes that are no text, or with text in another
    /// encoding. Without a mark, text is ISO 8859-1 (Latin-1).
    pub fn aztec_of_bytes(data: &[u8], options: &AztecOptions) -> Result<Self> {
        symbol(false, data, options, String::new())
    }
}

/// The modes of the encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Upper,
    Lower,
    Mixed,
    Signs,
    Digit,
}
use Mode::{Digit, Lower, Mixed, Signs, Upper};

const MODES: [Mode; 5] = [Upper, Lower, Mixed, Signs, Digit];
const MIXED: &[u8] = b"\x01\x02\x03\x04\x05\x06\x07\x08\t\n\x0B\x0C\r\x1B\x1C\x1D\x1E\x1F@\\^_`|~\x7F";
const SIGNS: &[u8] = b"!\"#$%&'()*+,-./:;<=>?[]{}";
const PAIRS: [&[u8; 2]; 4] = [b"\r\n", b". ", b", ", b": "];

impl Mode {
    fn width(self) -> u32 {
        if self == Digit { 4 } else { 5 }
    }

    fn value(self, byte: u8) -> Option<u32> {
        let place = |set: &[u8], first: u32| set.iter().position(|b| *b == byte).map(|at| at as u32 + first);
        match (self, byte) {
            (Signs, b'\r') => Some(1),
            (Signs, _) => place(SIGNS, 6),
            (_, b' ') => Some(1),
            (Upper, b'A'..=b'Z') => Some(u32::from(byte - b'A') + 2),
            (Lower, b'a'..=b'z') => Some(u32::from(byte - b'a') + 2),
            (Mixed, _) => place(MIXED, 2),
            (Digit, _) => place(b"0123456789,.", 2),
            _ => None,
        }
    }

    /// The modes to which one value changes.
    fn latches(self) -> &'static [(Mode, u32)] {
        match self {
            Upper => &[(Lower, 28), (Mixed, 29), (Digit, 30)],
            Lower => &[(Mixed, 29), (Digit, 30)],
            Mixed => &[(Lower, 28), (Upper, 29), (Signs, 30)],
            Signs => &[(Upper, 31)],
            Digit => &[(Upper, 14)],
        }
    }

    /// The value for a single character of another mode.
    fn shift(self, to: Mode) -> Option<u32> {
        match (self, to) {
            (Upper | Lower | Mixed | Digit, Signs) => Some(0),
            (Lower, Upper) => Some(28),
            (Digit, Upper) => Some(15),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Start,
    Latch(u32),
    Value(u32),
    /// The value of the shift, and of the character.
    Shift(u32, u32),
    /// Bytes as they are.
    Bytes,
}

/// The shortest way to a place and a mode: its bits, and the last step.
#[derive(Clone, Copy)]
struct Way {
    cost: u32,
    from: (usize, Mode),
    step: Step,
}

/// The most bytes in a row.
const MAX_BYTES: usize = 2047 + 31;

/// The shortest bits for the data.
fn encode(is_utf8: bool, data: &[u8]) -> Vec<bool> {
    let none = Way { cost: u32::MAX, from: (0, Upper), step: Step::Start };
    let mut ways = vec![[none; 5]; data.len() + 1];
    ways[0][Upper as usize].cost = 0;
    for at in 0..=data.len() {
        // Three changes lead to every mode.
        for _ in 0..3 {
            for from in MODES {
                let cost = ways[at][from as usize].cost.saturating_add(from.width());
                for &(to, value) in from.latches() {
                    let way = &mut ways[at][to as usize];
                    if cost < way.cost {
                        *way = Way { cost, from: (at, from), step: Step::Latch(value) };
                    }
                }
            }
        }
        let Some(&byte) = data.get(at) else { break };
        let pair = PAIRS.iter().position(|pair| data[at..].starts_with(*pair)).map(|i| i as u32 + 2);
        for from in MODES {
            let before = ways[at][from as usize].cost;
            let mut improve = |to: (usize, Mode), bits: u32, step: Step| {
                let way = &mut ways[to.0][to.1 as usize];
                let cost = before.saturating_add(bits);
                if cost < way.cost {
                    *way = Way { cost, from: (at, from), step };
                }
            };
            for to in MODES {
                let found = [(1, to.value(byte)), (2, pair.filter(|_| to == Signs))];
                for (count, value) in found.into_iter().filter_map(|(count, value)| Some((count, value?))) {
                    if to == from {
                        improve((at + count, to), to.width(), Step::Value(value));
                    } else if let Some(shift) = from.shift(to) {
                        improve((at + count, from), from.width() + to.width(), Step::Shift(shift, value));
                    }
                }
            }
            if matches!(from, Upper | Lower | Mixed) {
                for count in 1..=(data.len() - at).min(MAX_BYTES) {
                    let head = if count > 31 { 21 } else { 10 };
                    improve((at + count, from), head + 8 * count as u32, Step::Bytes);
                }
            }
        }
    }
    let mut steps = Vec::new();
    let end = MODES.into_iter().min_by_key(|mode| ways[data.len()][*mode as usize].cost).unwrap_or(Upper);
    let mut place = (data.len(), end);
    while place != (0, Upper) {
        let way = ways[place.0][place.1 as usize];
        steps.push((way, place.0));
        place = way.from;
    }
    let mut out: Vec<bool> = Vec::new();
    let mut put = |value: u32, width: u32| out.extend((0..width).rev().map(|i| value >> i & 1 == 1));
    if is_utf8 {
        // A sign that announces two digits: ECI 26.
        [(0, 5), (0, 5), (2, 3), (4, 4), (8, 4)].into_iter().for_each(|(value, width)| put(value, width));
    }
    for (Way { from: (start, mode), step, .. }, end) in steps.into_iter().rev() {
        match step {
            Step::Start => {}
            Step::Latch(value) | Step::Value(value) => put(value, mode.width()),
            Step::Shift(shift, value) => {
                put(shift, mode.width());
                put(value, 5);
            }
            Step::Bytes => {
                put(31, 5);
                match (end - start) as u32 {
                    count @ ..=31 => put(count, 5),
                    count => {
                        put(0, 5);
                        put(count - 31, 11);
                    }
                }
                data[start..end].iter().for_each(|byte| put(u32::from(*byte), 8));
            }
        }
    }
    out
}

/// Words that are neither 0 nor all ones, so that readers can find places
/// without data. The last one is filled with ones.
fn words(bits: &[bool], size: usize) -> Vec<u16> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < bits.len() {
        let bit = |i: usize| u16::from(bits.get(at + i).copied().unwrap_or(true));
        let high = (0..size - 1).fold(0, |value, i| value << 1 | bit(i));
        if high == 0 || high == (1 << (size - 1)) - 1 {
            out.push(high << 1 | u16::from(high == 0));
            at += size - 1;
        } else {
            out.push(high << 1 | bit(size - 1));
            at += size;
        }
    }
    out
}

fn word_size(layers: usize) -> usize {
    match layers {
        0..=2 => 6,
        3..=8 => 8,
        9..=22 => 10,
        _ => 12,
    }
}

fn bits_of(words: &[u16], size: usize) -> impl Iterator<Item = bool> {
    words.iter().flat_map(move |word| (0..size).rev().map(move |i| word >> i & 1 == 1))
}

/// Words with those for error correction.
fn corrected(words: &[u16], size: usize, total: usize) -> Vec<u16> {
    let field = match size {
        4 => Field::new(4, 0x13),
        6 => Field::new(6, 0x43),
        8 => Field::new(8, 0x12D),
        10 => Field::new(10, 0x409),
        _ => Field::new(12, 0x1069),
    };
    let generator = field.generator(total - words.len(), 1);
    [words, &field.correction(words.iter().copied(), &generator)].concat()
}

fn symbol(is_utf8: bool, data: &[u8], options: &AztecOptions, text: String) -> Result<Barcode> {
    if data.is_empty() {
        return Err(invalid("an Aztec code needs a content"));
    }
    if !(5..=95).contains(&options.correction_percent) {
        return Err(invalid("the error correction of an Aztec code is 5 to 95 percent"));
    }
    // More never fits: these are digits only.
    if data.len() > 5000 {
        return Err(too_long("Aztec code"));
    }
    let bits = encode(is_utf8, data);
    // The small kind has up to 4 layers around a smaller pattern.
    for (is_small, layers) in (1..=4).map(|layers| (true, layers)).chain((1..=32).map(|layers| (false, layers))) {
        let space = (if is_small { 88 } else { 112 } + 16 * layers) * layers;
        let size = word_size(layers);
        let total = space / size;
        // Three words more than the percentage.
        let correction = (total * usize::from(options.correction_percent)).div_ceil(100) + 3;
        if bits.len() > space {
            continue;
        }
        let words = words(&bits, size);
        if words.len() + correction > total || (is_small && words.len() > 64) {
            continue;
        }
        let mut modules = vec![false; space % size];
        modules.extend(bits_of(&corrected(&words, size, total), size));
        return Ok(draw(is_small, layers, words.len(), &modules, text));
    }
    Err(too_long("Aztec code"))
}

struct Canvas {
    side: usize,
    modules: Vec<bool>,
}

impl Canvas {
    fn set(&mut self, x: usize, y: usize, dark: bool) {
        self.modules[y * self.side + x] = dark;
    }
}

fn draw(is_small: bool, layers: usize, words: usize, bits: &[bool], text: String) -> Barcode {
    // Without the reference grid of large codes.
    let inner = if is_small { 11 } else { 14 } + 4 * layers;
    let side = if is_small { inner } else { inner + 1 + 2 * ((inner / 2 - 1) / 15) };
    let centre = side / 2;
    let place = |at: usize| {
        if is_small {
            return at;
        }
        // A line of the grid is after every 15 modules from the centre.
        if at >= inner / 2 {
            let distance = at - inner / 2;
            centre + distance + distance / 15 + 1
        } else {
            let distance = inner / 2 - 1 - at;
            centre - distance - distance / 15 - 1
        }
    };
    let mut canvas = Canvas { side, modules: vec![false; side * side] };
    if !is_small {
        for x in 0..side {
            for y in 0..side {
                let is_line = x.abs_diff(centre) % 16 == 0 || y.abs_diff(centre) % 16 == 0;
                canvas.set(x, y, is_line && (x + y) % 2 == 0);
            }
        }
    }
    // Two modules wide, from the outside to the inside, in four sides each.
    let mut bits = bits.iter().copied();
    for layer in 0..layers {
        let length = (layers - layer) * 4 + if is_small { 9 } else { 12 };
        let (low, high) = (2 * layer, inner - 1 - 2 * layer);
        for side in 0..4 {
            for along in 0..length {
                for across in 0..2 {
                    let dark = bits.next().unwrap_or(false);
                    let (x, y) = match side {
                        0 => (low + across, low + along),
                        1 => (low + along, high - across),
                        2 => (high - across, high - along),
                        _ => (high - along, low + across),
                    };
                    canvas.set(place(x), place(y), dark);
                }
            }
        }
    }
    // The rings of the pattern in the middle, and the marks at its corners.
    let radius = if is_small { 5 } else { 7 };
    let (low, high) = (centre - radius, centre + radius);
    for y in low..=high {
        for x in low..=high {
            let distance = x.abs_diff(centre).max(y.abs_diff(centre));
            canvas.set(x, y, distance < radius && distance % 2 == 0);
        }
    }
    for (x, y) in [(low, low), (low + 1, low), (low, low + 1), (high, low), (high, low + 1), (high, high - 1)] {
        canvas.set(x, y, true);
    }
    // The size of the code, around the rings.
    let (shift, count, total) = if is_small { (6, 2, 7) } else { (11, 4, 10) };
    let message = (layers - 1) << shift | (words - 1);
    let message: Vec<u16> = (0..count).rev().map(|i| (message >> (4 * i) & 15) as u16).collect();
    let message: Vec<bool> = bits_of(&corrected(&message, 4, total), 4).collect();
    for (side, bits) in message.chunks_exact(total).enumerate() {
        for (i, dark) in bits.iter().enumerate() {
            // The grid divides the sides of large codes.
            let along = low + 2 + i + if is_small { 0 } else { i / 5 };
            let back = low + high - along;
            let (x, y) = match side {
                0 => (along, low),
                1 => (high, along),
                2 => (back, high),
                _ => (low, back),
            };
            canvas.set(x, y, *dark);
        }
    }
    Barcode::matrix(side, canvas.modules, 0, text)
}
