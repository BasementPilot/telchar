//! PDF417 (ISO/IEC 15438).

mod patterns;

use crate::{Barcode, invalid, too_long};
use patterns::PATTERNS;
use telchar_syntax::Result;

/// The number of codewords; all calculations are modulo it.
const PRIME: u32 = 929;
/// All codewords of a symbol.
const MAX_CODEWORDS: usize = 928;

const START: u32 = 0x1FEA8;
const STOP: u32 = 0x3FA29;
const PAD: u16 = 900;
const LATCH_TEXT: u16 = 900;
const LATCH_BYTES: u16 = 901;
const LATCH_SIXES: u16 = 924;
const LATCH_NUMBERS: u16 = 902;
const SHIFT_BYTE: u16 = 913;
const ECI: u16 = 927;

/// How a PDF417 code is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pdf417Options {
    /// Columns of data, from 1 to 30. `None` chooses as many that the code is
    /// about three times as wide as high.
    pub columns: Option<usize>,
    /// The level of error correction, from 0 to 8: each has twice as many
    /// codewords for it as the one before, beginning with 2. `None` chooses
    /// one for the length as the standard recommends.
    pub level: Option<u8>,
    /// The height of the rows, in modules; at least 3.
    pub row_height: usize,
}

impl Default for Pdf417Options {
    fn default() -> Self {
        Self { columns: None, level: None, row_height: 3 }
    }
}

impl Barcode {
    /// A PDF417 code with a text. Text beyond ASCII is marked as UTF-8
    /// (ECI 26).
    pub fn pdf417(text: &str, options: &Pdf417Options) -> Result<Self> {
        let head: &[u16] = if text.is_ascii() { &[] } else { &[ECI, 26] };
        symbol(head, text.as_bytes(), options, text.to_owned())
    }

    /// A PDF417 code with bytes that are no text, or with text in another
    /// encoding. Without a mark, text is ISO 8859-1 (Latin-1).
    pub fn pdf417_of_bytes(data: &[u8], options: &Pdf417Options) -> Result<Self> {
        symbol(&[], data, options, String::new())
    }
}

fn symbol(head: &[u16], data: &[u8], options: &Pdf417Options, text: String) -> Result<Barcode> {
    if data.is_empty() {
        return Err(invalid("a PDF417 code needs a content"));
    }
    if options.columns.is_some_and(|columns| !(1..=30).contains(&columns)) {
        return Err(invalid("a PDF417 code has 1 to 30 columns"));
    }
    if options.level.is_some_and(|level| level > 8) {
        return Err(invalid("the levels of error correction of PDF417 are 0 to 8"));
    }
    if !(3..=100).contains(&options.row_height) {
        return Err(invalid("the rows of a PDF417 code are at least 3 modules high, and here at most 100"));
    }
    // More never fits: these are digits only.
    if data.len() > 2800 {
        return Err(too_long("PDF417 code"));
    }
    let data = [head, &compact(data)].concat();
    // With the codeword for the length.
    let used = data.len() + 1;
    let level = options.level.unwrap_or(match used {
        0..=40 => 2,
        41..=160 => 3,
        161..=320 => 4,
        _ => 5,
    });
    let correction = 2 << level;
    let rows_of = |columns: usize| (used + correction).div_ceil(columns).max(3);
    let fits = |columns: &usize| rows_of(*columns) <= 90 && rows_of(*columns) * columns <= MAX_CODEWORDS;
    let distance = |columns: usize| (69 + 17 * columns).abs_diff(3 * options.row_height * rows_of(columns));
    let columns = match options.columns {
        Some(columns) => Some(columns).filter(fits),
        None => (1..=30).filter(fits).min_by_key(|columns| distance(*columns)),
    };
    let columns = columns.ok_or_else(|| too_long("PDF417 code"))?;
    let rows = rows_of(columns);

    let space = rows * columns - correction;
    let mut words = vec![space as u16];
    words.extend(data);
    words.resize(space, PAD);
    words.extend(correct(&words, correction));

    let mut modules = Vec::with_capacity((69 + 17 * columns) * rows * options.row_height);
    for (row, words) in words.chunks_exact(columns).enumerate() {
        let patterns = &PATTERNS[row % 3];
        // Both sides of each row say one of three things about the code.
        let height = (rows - 1) / 3;
        let kind = usize::from(level) * 3 + (rows - 1) % 3;
        let (left, right) = match row % 3 {
            0 => (height, columns - 1),
            1 => (kind, height),
            _ => (columns - 1, kind),
        };
        let start = modules.len();
        let mut put = |bits: u32, count: u32| modules.extend((0..count).rev().map(|i| bits >> i & 1 == 1));
        put(START, 17);
        let side = |value: usize| (30 * (row / 3) + value) as u16;
        for word in [side(left)].iter().chain(words).chain(&[side(right)]) {
            put(1 << 16 | u32::from(patterns[usize::from(*word)]), 17);
        }
        put(STOP, 18);
        let line = start..modules.len();
        for _ in 1..options.row_height {
            modules.extend_from_within(line.clone());
        }
    }
    Ok(Barcode::matrix(69 + 17 * columns, modules, 2, text))
}

/// The codewords for error correction: the negative rest of the division by a
/// polynomial with the powers of 3 as its roots.
fn correct(data: &[u16], count: usize) -> Vec<u16> {
    // Without the first coefficient, which is 1.
    let mut generator = vec![0u32; count];
    if let Some(last) = generator.last_mut() {
        *last = 1;
    }
    let mut root = 1;
    for _ in 0..count {
        root = root * 3 % PRIME;
        for i in 0..count {
            let next = generator.get(i + 1).copied().unwrap_or(0);
            generator[i] = (next + (PRIME - root) * generator[i]) % PRIME;
        }
    }
    let mut rest = vec![0u32; count];
    for word in data {
        let factor = (u32::from(*word) + rest.first().copied().unwrap_or(0)) % PRIME;
        rest.rotate_left(1);
        if let Some(last) = rest.last_mut() {
            *last = 0;
        }
        for (value, coefficient) in rest.iter_mut().zip(&generator) {
            *value = (*value + (PRIME - factor) * coefficient) % PRIME;
        }
    }
    rest.into_iter().map(|value| ((PRIME - value) % PRIME) as u16).collect()
}

/// Shorter runs of digits are not worth a change of the mode.
const MIN_DIGITS: usize = 13;
/// The same for texts between bytes.
const MIN_TEXT: usize = 5;

/// The codewords of the data.
fn compact(data: &[u8]) -> Vec<u16> {
    let digits = |at: usize| data[at..].iter().take_while(|b| b.is_ascii_digit()).count();
    let text = |at: usize| {
        let mut end = at;
        while data.get(end).is_some_and(|b| is_text(*b)) {
            match digits(end) {
                count if count >= MIN_DIGITS => break,
                count => end += count.max(1),
            }
        }
        end - at
    };
    let mut out = Vec::new();
    // A code begins with the mode for text.
    let mut is_in_text = true;
    let mut set = Set::Upper;
    let mut at = 0;
    while at < data.len() {
        let count = digits(at);
        if count >= MIN_DIGITS {
            numbers(&data[at..at + count], &mut out);
            (at, is_in_text) = (at + count, false);
            continue;
        }
        let count = text(at);
        if count >= MIN_TEXT || (count > 0 && (is_in_text || at + count == data.len())) {
            if !is_in_text {
                out.push(LATCH_TEXT);
                (is_in_text, set) = (true, Set::Upper);
            }
            letters(&data[at..at + count], &mut set, &mut out);
            at += count;
            continue;
        }
        // Up to the next long text or number.
        let mut end = at + count.max(1);
        while end < data.len() && digits(end) < MIN_DIGITS && text(end) < MIN_TEXT {
            end += 1;
        }
        if is_in_text && end == at + 1 {
            out.extend([SHIFT_BYTE, u16::from(data[at])]);
        } else {
            bytes(&data[at..end], &mut out);
            is_in_text = false;
        }
        at = end;
    }
    out
}

/// Six bytes become five codewords.
fn bytes(data: &[u8], out: &mut Vec<u16>) {
    let (sixes, rest) = data.as_chunks::<6>();
    out.push(if rest.is_empty() { LATCH_SIXES } else { LATCH_BYTES });
    for six in sixes {
        let mut value = six.iter().fold(0u64, |value, byte| value << 8 | u64::from(*byte));
        let mut words = [0; 5];
        for word in words.iter_mut().rev() {
            (*word, value) = ((value % 900) as u16, value / 900);
        }
        out.extend(words);
    }
    out.extend(rest.iter().map(|byte| u16::from(*byte)));
}

/// Up to 44 digits become a number with the base 900.
fn numbers(data: &[u8], out: &mut Vec<u16>) {
    out.push(LATCH_NUMBERS);
    for part in data.chunks(44) {
        // The last codeword first, with a 1 before the digits.
        let mut words = vec![1u32];
        for digit in part {
            let mut carry = u32::from(digit - b'0');
            for word in &mut words {
                let value = *word * 10 + carry;
                (*word, carry) = (value % 900, value / 900);
            }
            if carry > 0 {
                words.push(carry);
            }
        }
        out.extend(words.iter().rev().map(|word| *word as u16));
    }
}

/// The sets of characters of the mode for text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Set {
    Upper,
    Lower,
    Mixed,
    Signs,
}

const MIXED: &[u8] = b"0123456789&\r\t,:#-.$/+%*=^";
const SIGNS: &[u8] = b";<>@[\\]_`~!\r\t,:\n-.$/\"|*()?{}'";
/// For one character from the signs.
const SHIFT_SIGN: u8 = 29;

impl Set {
    fn value(self, byte: u8) -> Option<u8> {
        let place = |set: &[u8]| set.iter().position(|b| *b == byte).map(|at| at as u8);
        match (self, byte) {
            (Self::Upper | Self::Lower | Self::Mixed, b' ') => Some(26),
            (Self::Upper, b'A'..=b'Z') => Some(byte - b'A'),
            (Self::Lower, b'a'..=b'z') => Some(byte - b'a'),
            (Self::Mixed, _) => place(MIXED),
            (Self::Signs, _) => place(SIGNS),
            _ => None,
        }
    }

    /// The values that change to another set.
    fn change(self, to: Self) -> &'static [u8] {
        match (self, to) {
            (Self::Upper | Self::Mixed, Self::Lower) => &[27],
            (Self::Upper | Self::Lower, Self::Mixed) | (Self::Mixed, Self::Upper) => &[28],
            (Self::Lower, Self::Upper) => &[28, 28],
            (Self::Mixed, Self::Signs) => &[25],
            (Self::Upper | Self::Lower, Self::Signs) => &[28, 25],
            (Self::Signs, Self::Upper) => &[29],
            (Self::Signs, Self::Lower) => &[29, 27],
            (Self::Signs, Self::Mixed) => &[29, 28],
            _ => &[],
        }
    }
}

const SETS: [Set; 4] = [Set::Upper, Set::Lower, Set::Mixed, Set::Signs];

fn is_text(byte: u8) -> bool {
    SETS.iter().any(|set| set.value(byte).is_some())
}

/// Two characters become a codeword, in the shortest way.
fn letters(data: &[u8], set: &mut Set, out: &mut Vec<u16>) {
    // For each set that is active afterwards: how long the values are, the set
    // before, and whether a shift was used.
    let mut ways = vec![[(usize::MAX, Set::Upper, false); 4]; data.len() + 1];
    ways[0][*set as usize].0 = 0;
    for (at, byte) in data.iter().enumerate() {
        for from in SETS {
            let length = ways[at][from as usize].0;
            if length == usize::MAX {
                continue;
            }
            let mut improve = |to: Set, cost: usize, is_shift: bool| {
                let way = &mut ways[at + 1][to as usize];
                if length + cost < way.0 {
                    *way = (length + cost, from, is_shift);
                }
            };
            for to in SETS {
                if to.value(*byte).is_some() {
                    improve(to, from.change(to).len() + 1, false);
                }
            }
            let is_sign = from != Set::Signs && Set::Signs.value(*byte).is_some();
            if is_sign || (from == Set::Lower && byte.is_ascii_uppercase()) {
                improve(from, 2, true);
            }
        }
    }
    let mut steps = Vec::new();
    let Some(last) = SETS.into_iter().min_by_key(|set| ways[data.len()][*set as usize].0) else { return };
    let mut to = last;
    for (at, byte) in data.iter().enumerate().rev() {
        let (_, from, is_shift) = ways[at + 1][to as usize];
        steps.push((*byte, from, to, is_shift));
        to = from;
    }
    let mut values = Vec::new();
    for (byte, from, to, is_shift) in steps.into_iter().rev() {
        if is_shift {
            let (shift, set) = if byte.is_ascii_uppercase() { (27, Set::Upper) } else { (SHIFT_SIGN, Set::Signs) };
            values.push(shift);
            values.extend(set.value(byte));
        } else {
            values.extend(from.change(to));
            values.extend(to.value(byte));
        }
    }
    *set = last;
    if values.len() % 2 == 1 {
        // Among the signs, this value changes back to capital letters.
        values.push(SHIFT_SIGN);
        if last == Set::Signs {
            *set = Set::Upper;
        }
    }
    out.extend(values.as_chunks::<2>().0.iter().map(|[a, b]| u16::from(*a) * 30 + u16::from(*b)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correction() {
        // The example "PDF417" of the standard, with the level 1.
        assert_eq!(compact(b"PDF417"), [453, 178, 121, 239]);
        assert_eq!(correct(&[5, 453, 178, 121, 239], 4), [452, 327, 657, 619]);
    }

    #[test]
    fn modes() {
        // The examples of the standard for numbers and for bytes.
        assert_eq!(compact(b"000213298174000"), [902, 1, 624, 434, 632, 282, 200]);
        assert_eq!(compact(&[231, 101, 11, 97, 205, 2]), [924, 387, 700, 208, 213, 302]);
        assert_eq!(compact(&[200]), [913, 200]);
        assert_eq!(compact(&[200, 201]), [901, 200, 201]);
        // Back to text, which begins with capital letters again.
        assert_eq!(compact(b"\x80\x81ABCDEF")[3..], [900, 1, 63, 125]);
    }
}
