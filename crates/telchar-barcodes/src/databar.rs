//! GS1 DataBar (ISO/IEC 24724): Omnidirectional for a GTIN, Expanded for
//! GS1 element strings, each in one row.

use crate::gs1::{self, Item, check_digit};
use crate::{Barcode, invalid, too_long};
use telchar_syntax::Result;

/// The finder patterns of DataBar Omnidirectional, by value.
const OMNI_FINDERS: [[usize; 5]; 9] = [
    [3, 8, 2, 1, 1],
    [3, 5, 5, 1, 1],
    [3, 3, 7, 1, 1],
    [3, 1, 9, 1, 1],
    [2, 7, 4, 1, 1],
    [2, 5, 6, 1, 1],
    [2, 3, 8, 1, 1],
    [1, 5, 7, 1, 1],
    [1, 3, 9, 1, 1],
];

/// The groups of characters of DataBar Omnidirectional: first value, number
/// of values with the same odd elements, modules and widest element of the
/// odd and the even elements. Groups 0 to 4 are outside, 5 to 8 inside.
const OMNI_GROUPS: [(usize, usize, usize, usize, usize, usize); 9] = [
    (0, 1, 12, 8, 4, 1),
    (161, 10, 10, 6, 6, 3),
    (961, 34, 8, 4, 8, 5),
    (2015, 70, 6, 3, 10, 6),
    (2715, 126, 4, 1, 12, 8),
    (0, 4, 5, 2, 10, 7),
    (336, 20, 7, 4, 8, 5),
    (1036, 48, 9, 6, 6, 3),
    (1516, 81, 11, 8, 4, 1),
];

/// The finder patterns of DataBar Expanded: A1, A2, B1, ... F2. Those with
/// 2 are mirrored.
const EXPANDED_FINDERS: [[usize; 5]; 12] = [
    [1, 8, 4, 1, 1],
    [1, 1, 4, 8, 1],
    [3, 6, 4, 1, 1],
    [1, 1, 4, 6, 3],
    [3, 4, 6, 1, 1],
    [1, 1, 6, 4, 3],
    [3, 2, 8, 1, 1],
    [1, 1, 8, 2, 3],
    [2, 6, 5, 1, 1],
    [1, 1, 5, 6, 2],
    [2, 2, 9, 1, 1],
    [1, 1, 9, 2, 2],
];

/// The letters of the finder patterns of DataBar Expanded, by their number
/// (from 2 to 11). Those in odd places are mirrored.
const SEQUENCES: [&[u8]; 10] =
    [b"AA", b"ABB", b"ACBD", b"AEBDC", b"AEBDDF", b"AEBDEFF", b"AABBCCDD", b"AABBCCDEE", b"AABBCCDEFF", b"AABBCDDEEFF"];

/// The groups of characters of DataBar Expanded, as in [`OMNI_GROUPS`].
const EXPANDED_GROUPS: [(usize, usize, usize, usize, usize, usize); 5] = [
    (0, 4, 12, 7, 5, 2),
    (348, 20, 10, 5, 7, 4),
    (1388, 52, 8, 4, 9, 5),
    (2948, 104, 6, 3, 11, 6),
    (3988, 204, 4, 1, 13, 8),
];

/// Data characters of DataBar Expanded in one row: at least 3, at most 21.
const MIN_BITS: usize = 36;
const MAX_BITS: usize = 252;

impl Barcode {
    /// GS1 DataBar Omnidirectional with a GTIN of 13 digits, or of 14 with
    /// its check digit, which is verified. The text for people is the
    /// element string, `(01)` with 14 digits.
    pub fn gs1_databar(gtin: &str) -> Result<Self> {
        if !gtin.bytes().all(|b| b.is_ascii_digit()) || !(13..=14).contains(&gtin.len()) {
            return Err(invalid("a GS1 DataBar needs a GTIN of 13 or 14 digits"));
        }
        let number = &gtin[..13];
        let check = char::from(check_digit(number));
        if gtin.len() == 14 && !gtin.ends_with(check) {
            return Err(invalid(format!("the GTIN shall end with the check digit {check}")));
        }
        let value: u64 = number.bytes().fold(0, |sum, b| sum * 10 + u64::from(b - b'0'));
        let (left, right) = (value / 4_537_077, value % 4_537_077);
        let values = [left / 1597, left % 1597, right / 1597, right % 1597].map(|v| v as usize);
        // Elements of the characters: odd ones at even places.
        let mut characters = [[0; 8]; 4];
        for (i, &value) in values.iter().enumerate() {
            let is_outside = i % 2 == 0;
            let groups = if is_outside { &OMNI_GROUPS[..5] } else { &OMNI_GROUPS[5..] };
            let Some(&(first, count, odd, widest_odd, even, widest_even)) =
                groups.iter().rev().find(|group| group.0 <= value)
            else {
                return Err(invalid("the GTIN cannot be written"));
            };
            let rest = value - first;
            // Outside, the odd elements count; inside, the even ones.
            let (odd_value, even_value) =
                if is_outside { (rest / count, rest % count) } else { (rest % count, rest / count) };
            let odd = widths(odd_value, odd, widest_odd, is_outside);
            let even = widths(even_value, even, widest_even, !is_outside);
            for j in 0..4 {
                characters[i][2 * j] = odd[j];
                characters[i][2 * j + 1] = even[j];
            }
        }
        // The check sum gives the finder patterns.
        let weights = powers(79, 32);
        let mut sum = 0;
        for (i, character) in characters.iter().enumerate() {
            sum += character.iter().zip(&weights[8 * i..]).map(|(w, f)| w * f).sum::<usize>();
        }
        let mut sum = sum % 79;
        sum += usize::from(sum >= 8);
        sum += usize::from(sum >= 72);
        let (finder_left, finder_right) = (OMNI_FINDERS[sum / 9], OMNI_FINDERS[sum % 9]);
        let mut elements = vec![1, 1];
        elements.extend(characters[0]);
        elements.extend(finder_left);
        elements.extend(characters[1].iter().rev());
        elements.extend(characters[3]);
        elements.extend(finder_right.iter().rev());
        elements.extend(characters[2].iter().rev());
        elements.extend([1, 1]);
        let text = format!("(01){number}{check}");
        Ok(Self::bars(modules(&elements), (0, 0), text))
    }

    /// GS1 DataBar Expanded, in one row: application identifiers with their
    /// values, such as `[("01", "09501101530003"), ("3103", "001750")]`,
    /// up to 74 digits or 41 letters. Check digits are verified.
    pub fn gs1_databar_expanded(elements: &[(&str, &str)]) -> Result<Self> {
        let (items, text) = gs1::items(elements)?;
        let mut bits = Bits::default();
        // No composite component.
        bits.push(0, 1);
        let (rest, length_field) = match elements.first() {
            Some(&("01", gtin)) => {
                // The GTIN without its check digit.
                bits.push(1, 1);
                bits.push(0, 2);
                let digits: Vec<usize> = gtin.bytes().map(|b| usize::from(b - b'0')).collect();
                bits.push(digits[0], 4);
                for group in digits[1..13].chunks(3) {
                    bits.push(group[0] * 100 + group[1] * 10 + group[2], 10);
                }
                (&items[16..], 2)
            }
            _ => {
                bits.push(0, 4);
                (&items[..], 3)
            }
        };
        let ends_numeric = general(rest, &mut bits);
        if bits.0.len() > MAX_BITS {
            return Err(too_long("GS1 DataBar Expanded"));
        }
        let size = bits.0.len().next_multiple_of(12).max(MIN_BITS);
        let mut padding = Bits::default();
        if !rest.is_empty() && ends_numeric {
            padding.push(0, 4);
        }
        while padding.0.len() < size - bits.0.len() {
            padding.push(0b00100, 5);
        }
        padding.0.truncate(size - bits.0.len());
        bits.0.extend(padding.0);
        // Whether the number of symbol characters is odd, and larger than 14.
        let count = size / 12 + 1;
        bits.0[length_field] = count % 2 == 1;
        bits.0[length_field + 1] = count > 14;
        let values: Vec<usize> = bits.0.chunks(12).map(|c| c.iter().fold(0, |v, b| v * 2 + usize::from(*b))).collect();
        Ok(Self::bars(modules(&expanded(&values)), (0, 0), text))
    }
}

#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn push(&mut self, value: usize, count: usize) {
        self.0.extend((0..count).rev().map(|i| value >> i & 1 == 1));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Numeric,
    Alphanumeric,
    Iso646,
}

/// What a symbol of the general purpose field is: a digit (10 for FNC1).
fn digit(item: Item) -> Option<usize> {
    match item {
        Item::Byte(b) if b.is_ascii_digit() => Some(usize::from(b - b'0')),
        Item::Separator => Some(10),
        Item::Byte(_) => None,
    }
}

/// The value and bits of a character in alphanumeric mode.
fn alphanumeric(b: u8) -> Option<(usize, usize)> {
    match b {
        b'0'..=b'9' => Some((usize::from(b - b'0') + 5, 5)),
        b'A'..=b'Z' => Some((usize::from(b - b'A') + 32, 6)),
        b'*' => Some((58, 6)),
        b',' => Some((59, 6)),
        b'-' => Some((60, 6)),
        b'.' => Some((61, 6)),
        b'/' => Some((62, 6)),
        _ => None,
    }
}

/// The value and bits of a character in ISO/IEC 646 mode.
fn iso_646(b: u8) -> Option<(usize, usize)> {
    match b {
        b'0'..=b'9' => Some((usize::from(b - b'0') + 5, 5)),
        b'A'..=b'Z' => Some((usize::from(b - b'A') + 64, 7)),
        b'a'..=b'z' => Some((usize::from(b - b'a') + 90, 7)),
        _ => b"!\"%&'()*+,-./:;<=>?_ ".iter().position(|c| *c == b).map(|i| (232 + i, 8)),
    }
}

/// The general purpose field (ISO/IEC 24724 7.2.5.5). Separators go in
/// numeric mode, with the digit that follows them. Returns whether it ends
/// in numeric mode.
fn general(items: &[Item], bits: &mut Bits) -> bool {
    let mut mode = Mode::Numeric;
    let mut i = 0;
    // The number of digits and separators from `i` on.
    let run = |i: usize| items[i..].iter().take_while(|item| digit(**item).is_some()).count();
    while i < items.len() {
        let rest = run(i);
        match mode {
            Mode::Numeric if rest >= 2 => {
                let (a, b) = (digit(items[i]).unwrap_or(0), digit(items[i + 1]).unwrap_or(0));
                bits.push(11 * a + b + 8, 7);
                i += 2;
            }
            Mode::Numeric if rest == 1 && i + 1 == items.len() => {
                // The last digit: alone in 4 bits where fewer than 7 bits
                // remain, else with FNC1.
                let value = digit(items[i]).unwrap_or(0);
                let size = (bits.0.len() + 4).next_multiple_of(12).max(MIN_BITS);
                if (4..7).contains(&(size - bits.0.len())) {
                    bits.push(value + 1, 4);
                } else {
                    bits.push(11 * value + 10 + 8, 7);
                }
                i += 1;
            }
            Mode::Numeric => {
                bits.push(0, 4);
                mode = Mode::Alphanumeric;
            }
            _ if items[i] == Item::Separator || rest >= 6 || rest >= 4 && i + rest == items.len() => {
                bits.push(0, 3);
                mode = Mode::Numeric;
            }
            Mode::Alphanumeric => {
                let Item::Byte(b) = items[i] else { break };
                if let Some((value, count)) = alphanumeric(b) {
                    bits.push(value, count);
                    i += 1;
                } else {
                    bits.push(0b00100, 5);
                    mode = Mode::Iso646;
                }
            }
            Mode::Iso646 => {
                let Item::Byte(b) = items[i] else { break };
                // Back to alphanumeric mode before several characters that
                // it has.
                let ahead = items[i..].iter().take(4).take_while(|item| match item {
                    Item::Byte(b) => alphanumeric(*b).is_some(),
                    Item::Separator => false,
                });
                let ahead = ahead.count();
                if ahead >= 4 {
                    bits.push(0b00100, 5);
                    mode = Mode::Alphanumeric;
                } else {
                    let (value, count) = iso_646(b).unwrap_or((252, 8));
                    bits.push(value, count);
                    i += 1;
                }
            }
        }
    }
    mode == Mode::Numeric
}

/// The elements of DataBar Expanded: guards, pairs of characters around
/// finder patterns, the check character first.
fn expanded(values: &[usize]) -> Vec<usize> {
    let characters: Vec<[usize; 8]> = values.iter().map(|&v| expanded_character(v)).collect();
    let count = values.len() + 1;
    let finders = count.div_ceil(2);
    let sequence = SEQUENCES[finders - 2];
    let finder = |place: usize| usize::from(sequence[place] - b'A') * 2 + place % 2;
    // The weights of a data character depend on its finder pattern, and on
    // its side of it. The check character has none.
    let weights = powers(211, 184);
    let mut sum = 0;
    for (i, character) in characters.iter().enumerate() {
        let place = i + 1;
        let row = 2 * finder(place / 2) + place % 2 - 1;
        sum += character.iter().zip(&weights[8 * row..]).map(|(w, f)| w * f).sum::<usize>();
    }
    let check = expanded_character(211 * (count - 4) + sum % 211);
    let mut elements = vec![1, 1];
    for pair in 0..finders {
        let left = if pair == 0 { Some(check) } else { characters.get(2 * pair - 1).copied() };
        elements.extend(left.unwrap_or_default());
        elements.extend(EXPANDED_FINDERS[finder(pair)]);
        if let Some(right) = characters.get(2 * pair) {
            elements.extend(right.iter().rev());
        }
    }
    elements.extend([1, 1]);
    elements
}

fn expanded_character(value: usize) -> [usize; 8] {
    let group = EXPANDED_GROUPS.iter().rev().find(|group| group.0 <= value);
    let &(first, count, odd, widest_odd, even, widest_even) = group.unwrap_or(&EXPANDED_GROUPS[0]);
    let rest = value - first;
    let odd = widths(rest / count, odd, widest_odd, false);
    let even = widths(rest % count, even, widest_even, true);
    let mut out = [0; 8];
    for j in 0..4 {
        out[2 * j] = odd[j];
        out[2 * j + 1] = even[j];
    }
    out
}

/// 3 to the powers 0, 1, ... modulo `base`: the weights of the check sums.
fn powers(base: usize, count: usize) -> Vec<usize> {
    std::iter::successors(Some(1), |p| Some(p * 3 % base)).take(count).collect()
}

/// The number of ways to choose `r` of `n`.
fn combinations(n: i64, r: i64) -> i64 {
    if r < 0 || r > n {
        return 0;
    }
    (0..r.min(n - r)).fold(1, |c, i| c * (n - i) / (i + 1))
}

/// The widths of 4 elements with `modules` modules together, none wider
/// than `widest`: those with this number among all such widths in their
/// order. Unless `narrow_optional`, at least one is 1 module wide.
fn widths(value: usize, modules: usize, widest: usize, narrow_optional: bool) -> [usize; 4] {
    const ELEMENTS: i64 = 4;
    let (mut value, mut modules, widest) = (value as i64, modules as i64, widest as i64);
    let mut out = [0; 4];
    let mut has_narrow = false;
    for bar in 0..ELEMENTS - 1 {
        let left = ELEMENTS - bar - 1;
        let mut width = 1;
        loop {
            // All ways for the other elements.
            let mut ways = combinations(modules - width - 1, left - 1);
            // Less those without a narrow element.
            if !narrow_optional && !has_narrow && width > 1 && modules - width - left >= left {
                ways -= combinations(modules - width - left - 1, left - 1);
            }
            // Less those with an element that is too wide.
            if left > 1 {
                let mut wide = 0;
                let mut largest = modules - width - (left - 1);
                while largest > widest {
                    wide += combinations(modules - width - largest - 1, left - 2);
                    largest -= 1;
                }
                ways -= wide * left;
            } else if modules - width > widest {
                ways -= 1;
            }
            if value < ways || width >= modules {
                break;
            }
            value -= ways;
            width += 1;
        }
        has_narrow |= width == 1;
        modules -= width;
        out[bar as usize] = width as usize;
    }
    out[3] = modules.max(0) as usize;
    out
}

/// Light and dark modules: the first element is light.
fn modules(elements: &[usize]) -> Vec<bool> {
    elements.iter().enumerate().flat_map(|(i, &width)| std::iter::repeat_n(i % 2 == 1, width)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All widths with a sum, none wider than `widest`, by brute force.
    fn all_widths(modules: usize, widest: usize, narrow_optional: bool) -> Vec<[usize; 4]> {
        let range = || 1..=widest.min(modules);
        let mut out = Vec::new();
        for a in range() {
            for b in range() {
                for c in range() {
                    let d = modules.saturating_sub(a + b + c);
                    let w = [a, b, c, d];
                    if a + b + c < modules && d <= widest && (narrow_optional || w.contains(&1)) {
                        out.push(w);
                    }
                }
            }
        }
        out
    }

    #[test]
    fn weights_and_widths() {
        assert_eq!(&powers(79, 32)[..12], [1, 3, 9, 27, 2, 6, 18, 54, 4, 12, 36, 29]);
        assert_eq!(&powers(211, 184)[..8], [1, 3, 9, 27, 81, 32, 96, 77]);
        assert_eq!((combinations(10, 3), combinations(3, 4), combinations(5, -1)), (120, 0, 0));
        // The values of each group are the first of all widths, in their
        // order, which the standard selects.
        let ends = [348, 1388, 2948, 3988, 4192];
        for (i, &(first, count, odd, widest_odd, even, widest_even)) in EXPANDED_GROUPS.iter().enumerate() {
            let expected = all_widths(odd, widest_odd, false);
            let n = (ends[i] - first) / count;
            let found: Vec<[usize; 4]> = (0..n).map(|v| widths(v, odd, widest_odd, false)).collect();
            assert_eq!(found, expected[..n], "group {i}");
            let expected = all_widths(even, widest_even, true);
            let found: Vec<[usize; 4]> = (0..count).map(|v| widths(v, even, widest_even, true)).collect();
            assert_eq!(found, expected[..count], "group {i}");
        }
        // Omnidirectional: outside, the even elements need a narrow one;
        // inside, the odd ones.
        let ends = [161, 961, 2015, 2715, 2841, 336, 1036, 1516, 1597];
        for (i, &(first, count, odd, widest_odd, even, widest_even)) in OMNI_GROUPS.iter().enumerate() {
            let is_outside = i < 5;
            let (n, m) =
                if is_outside { ((ends[i] - first) / count, count) } else { (count, (ends[i] - first) / count) };
            let expected = all_widths(odd, widest_odd, is_outside);
            let found: Vec<[usize; 4]> = (0..n).map(|v| widths(v, odd, widest_odd, is_outside)).collect();
            assert_eq!(found, expected[..n], "group {i}");
            let expected = all_widths(even, widest_even, !is_outside);
            let found: Vec<[usize; 4]> = (0..m).map(|v| widths(v, even, widest_even, !is_outside)).collect();
            assert_eq!(found, expected[..m], "group {i}");
        }
    }

    #[test]
    fn omnidirectional() {
        let code = Barcode::gs1_databar("0950110153000").unwrap();
        assert_eq!((code.width(), code.text()), (96, "(01)09501101530003"));
        assert_eq!(Barcode::gs1_databar("09501101530003").unwrap(), code);
        for wrong in ["09501101530004", "123", "095011015300a", "095011015300033"] {
            assert!(Barcode::gs1_databar(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn expanded_sizes() {
        // GTIN alone: 48 bits, 4 data characters, 3 finder patterns.
        let code = Barcode::gs1_databar_expanded(&[("01", "09501101530003")]).unwrap();
        assert_eq!(code.width(), 4 + 5 * 17 + 3 * 15);
        let long = [("01", "09501101530003"), ("10", &"1".repeat(30)), ("21", &"2".repeat(30))];
        assert!(Barcode::gs1_databar_expanded(&long[..2]).is_ok());
        assert!(Barcode::gs1_databar_expanded(&long).unwrap_err().to_string().contains("too long"));
    }
}
