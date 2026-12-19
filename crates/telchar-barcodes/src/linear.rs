//! Codes of bars: Code 128 (ISO/IEC 15417), EAN and UPC (ISO/IEC 15420),
//! Code 39 (ISO/IEC 16388) and Interleaved 2 of 5 (ISO/IEC 16390).

use crate::gs1::{self, Item, check_digit};
use crate::{Barcode, invalid, too_long};
use telchar_syntax::Result;

/// The widths of the bars and spaces of Code 128, by value.
const CODE_128: [u32; 107] = [
    212222, 222122, 222221, 121223, 121322, 131222, 122213, 122312, 132212, 221213, 221312, 231212, 112232, 122132,
    122231, 113222, 123122, 123221, 223211, 221132, 221231, 213212, 223112, 312131, 311222, 321122, 321221, 312212,
    322112, 322211, 212123, 212321, 232121, 111323, 131123, 131321, 112313, 132113, 132311, 211313, 231113, 231311,
    112133, 112331, 132131, 113123, 113321, 133121, 313121, 211331, 231131, 213113, 213311, 213131, 311123, 311321,
    331121, 312113, 312311, 332111, 314111, 221411, 431111, 111224, 111422, 121124, 121421, 141122, 141221, 112214,
    112412, 122114, 122411, 142112, 142211, 241211, 221114, 413111, 241112, 134111, 111242, 121142, 121241, 114212,
    124112, 124211, 411212, 421112, 421211, 212141, 214121, 412121, 111143, 111341, 131141, 114113, 114311, 411113,
    411311, 113141, 114131, 311141, 411131, 211412, 211214, 211232, 2331112,
];
/// The digits of EAN and UPC on the left, with an odd number of dark modules.
const EAN: [u8; 10] = [0x0D, 0x19, 0x13, 0x3D, 0x23, 0x31, 0x2F, 0x3B, 0x37, 0x0B];
/// Which digits on the left have an even number of dark modules, by the first
/// digit of an EAN-13 code.
const EAN_FIRST: [u8; 10] = [0x00, 0x0B, 0x0D, 0x0E, 0x13, 0x19, 0x1C, 0x15, 0x16, 0x1A];
const CODE_39_CHARACTERS: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%*";
/// The wide bars and spaces of Code 39.
const CODE_39: [u16; 44] = [
    0x034, 0x121, 0x061, 0x160, 0x031, 0x130, 0x070, 0x025, 0x124, 0x064, 0x109, 0x049, 0x148, 0x019, 0x118, 0x058,
    0x00D, 0x10C, 0x04C, 0x01C, 0x103, 0x043, 0x142, 0x013, 0x112, 0x052, 0x007, 0x106, 0x046, 0x016, 0x181, 0x0C1,
    0x1C0, 0x091, 0x190, 0x0D0, 0x085, 0x184, 0x0C4, 0x0A8, 0x0A2, 0x08A, 0x02A, 0x094,
];
/// The wide ones of the digits of Interleaved 2 of 5.
const ITF: [u8; 10] = [0x06, 0x11, 0x09, 0x18, 0x05, 0x14, 0x0C, 0x03, 0x12, 0x0A];
/// Longer codes of bars cannot be read by usual devices.
const MAX_LENGTH: usize = 80;
/// GS1-128 permits this many characters.
const MAX_GS1: usize = 48;
/// Wide bars are this many times as wide as narrow ones.
const WIDE: usize = 3;

#[derive(Default)]
struct Bars(Vec<bool>);

impl Bars {
    /// Bars and spaces in turn.
    fn widths(&mut self, widths: impl IntoIterator<Item = usize>) {
        for (i, width) in widths.into_iter().enumerate() {
            self.0.extend(std::iter::repeat_n(i.is_multiple_of(2), width));
        }
    }

    fn modules(&mut self, bits: u8, count: usize) {
        self.0.extend((0..count).rev().map(|i| bits >> i & 1 == 1));
    }
}

impl Barcode {
    /// Code 128 for text in ASCII, up to 80 characters. Digits take half of
    /// the room.
    pub fn code_128(text: &str) -> Result<Self> {
        if text.is_empty() || !text.is_ascii() {
            return Err(invalid("a Code 128 needs a text in ASCII"));
        }
        if text.len() > MAX_LENGTH {
            return Err(too_long("Code 128"));
        }
        let items: Vec<Item> = text.bytes().map(Item::Byte).collect();
        Ok(Self::bars(code_128(&items), (10, 10), text.to_owned()))
    }

    /// GS1-128 (formerly EAN-128), for example for transport units:
    /// application identifiers with their values, such as
    /// `[("00", "340123450000000000")]`. Check digits are verified.
    pub fn gs1_128(elements: &[(&str, &str)]) -> Result<Self> {
        let (mut items, text) = gs1::items(elements)?;
        if items.len() > MAX_GS1 {
            return Err(too_long("GS1-128"));
        }
        items.insert(0, Item::Separator);
        Ok(Self::bars(code_128(&items), (10, 10), text))
    }

    /// EAN-13, for goods and books (ISBN): 12 digits, or 13 with the check
    /// digit.
    pub fn ean_13(digits: &str) -> Result<Self> {
        let digits = with_check_digit(digits, 13)?;
        let first = digits[0];
        Ok(Self::bars(ean(&digits[1..], EAN_FIRST[usize::from(first)]), (11, 7), printed(&digits)))
    }

    /// UPC-A, for goods in North America: 11 digits, or 12 with the check
    /// digit.
    pub fn upc_a(digits: &str) -> Result<Self> {
        let digits = with_check_digit(digits, 12)?;
        Ok(Self::bars(ean(&digits, 0), (9, 9), printed(&digits)))
    }

    /// EAN-8, for small goods: 7 digits, or 8 with the check digit.
    pub fn ean_8(digits: &str) -> Result<Self> {
        let digits = with_check_digit(digits, 8)?;
        Ok(Self::bars(ean(&digits, 0), (7, 7), printed(&digits)))
    }

    /// Code 39: capital letters, digits, spaces and `-.$/+%`, up to 80
    /// characters. Code 128 is shorter. Some readers take `$`, `/`, `+` or `%`
    /// before a letter for another character ("Full ASCII").
    pub fn code_39(text: &str) -> Result<Self> {
        let find = |c| CODE_39_CHARACTERS.find(c).filter(|_| c != '*');
        let values: Option<Vec<usize>> = text.chars().map(find).collect();
        let values = values.filter(|v| !v.is_empty());
        let values =
            values.ok_or_else(|| invalid("a Code 39 needs a text of capital letters, digits, spaces and -.$/+%"))?;
        if values.len() > MAX_LENGTH {
            return Err(too_long("Code 39"));
        }
        let mut bars = Bars::default();
        // An asterisk is at the beginning and at the end.
        for value in [43].into_iter().chain(values).chain([43]) {
            let bits = CODE_39[value];
            bars.widths((0..9).rev().map(|i| if bits >> i & 1 == 1 { WIDE } else { 1 }));
            bars.0.push(false);
        }
        bars.0.pop();
        Ok(Self::bars(bars.0, (10, 10), text.to_owned()))
    }

    /// Interleaved 2 of 5: an even number of digits, up to 80. For ITF-14 on
    /// cartons, use 14 digits; [`Barcode::itf_14`] adds the check digit.
    pub fn itf(digits: &str) -> Result<Self> {
        let is_valid = !digits.is_empty() && digits.len().is_multiple_of(2);
        if !is_valid || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid("Interleaved 2 of 5 needs an even number of digits"));
        }
        if digits.len() > MAX_LENGTH {
            return Err(too_long("Interleaved 2 of 5"));
        }
        let mut bars = Bars::default();
        bars.widths([1, 1, 1, 1]);
        for &[a, b] in digits.as_bytes().as_chunks::<2>().0 {
            let [a, b] = [a, b].map(|b| ITF[usize::from(b - b'0')]);
            let width = |bits: u8, i: u8| if bits >> i & 1 == 1 { WIDE } else { 1 };
            // The first digit is in the bars, the second in the spaces.
            bars.widths((0..5).rev().flat_map(|i| [width(a, i), width(b, i)]));
        }
        bars.widths([WIDE, 1, 1]);
        Ok(Self::bars(bars.0, (10, 10), digits.to_owned()))
    }

    /// ITF-14, for cartons: 13 digits, or 14 with the check digit. The frame
    /// that some printers need around it is not part of the code.
    pub fn itf_14(digits: &str) -> Result<Self> {
        Self::itf(&printed(&with_check_digit(digits, 14)?))
    }
}

fn with_check_digit(digits: &str, length: usize) -> Result<Vec<u8>> {
    let is_complete = digits.len() == length;
    if !digits.bytes().all(|b| b.is_ascii_digit()) || !is_complete && digits.len() + 1 != length {
        return Err(invalid(format!("this code has {} digits and a check digit", length - 1)));
    }
    let check = check_digit(&digits[..length - 1]);
    if is_complete && !digits.ends_with(char::from(check)) {
        return Err(invalid(format!("the check digit of {digits} shall be {}", char::from(check))));
    }
    Ok(digits[..length - 1].bytes().chain([check]).map(|b| b - b'0').collect())
}

fn printed(digits: &[u8]) -> String {
    digits.iter().map(|&d| char::from(b'0' + d)).collect()
}

/// The bars of EAN and UPC. `even` has a bit for each digit on the left.
fn ean(digits: &[u8], even: u8) -> Vec<bool> {
    let mut bars = Bars::default();
    let (left, right) = digits.split_at(digits.len() / 2);
    bars.modules(0b101, 3);
    for (i, &digit) in left.iter().enumerate() {
        let odd = EAN[usize::from(digit)];
        let is_even = even >> (left.len() - 1 - i) & 1 == 1;
        // The even ones are those of the right side from the other end.
        bars.modules(if is_even { (!odd & 0x7F).reverse_bits() >> 1 } else { odd }, 7);
    }
    bars.modules(0b01010, 5);
    right.iter().for_each(|&digit| bars.modules(!EAN[usize::from(digit)] & 0x7F, 7));
    bars.modules(0b101, 3);
    bars.0
}

/// The value of an item in the code sets A, B and C of Code 128.
fn value(items: &[Item], at: usize, set: usize) -> Option<(usize, usize)> {
    let byte = match items.get(at)? {
        Item::Separator => return Some((102, 1)),
        Item::Byte(b) => usize::from(*b),
    };
    match set {
        0 if byte < 32 => Some((byte + 64, 1)),
        0 if byte < 96 => Some((byte - 32, 1)),
        1 if byte >= 32 => Some((byte - 32, 1)),
        2 => match items.get(at + 1)? {
            Item::Byte(next) if next.is_ascii_digit() && (48..58).contains(&byte) => {
                Some(((byte - 48) * 10 + usize::from(next - b'0'), 2))
            }
            _ => None,
        },
        _ => None,
    }
}

/// The values of the shortest Code 128, with start, check and stop.
fn code_128_values(items: &[Item]) -> Vec<usize> {
    const SWITCH: [usize; 3] = [101, 100, 99];
    const SHIFT: usize = 98;
    // For each place and code set: the number of symbols until the end, and
    // what comes next: the symbols, the next place and set.
    type Way = (usize, Vec<usize>, usize, usize);
    let mut ways: Vec<[Option<Way>; 3]> = vec![[None, None, None]; items.len() + 1];
    ways[items.len()] = [0, 1, 2].map(|set| Some((0, Vec::new(), items.len(), set)));
    for at in (0..items.len()).rev() {
        let mut direct: [Option<Way>; 3] = [None, None, None];
        for (set, best) in direct.iter_mut().enumerate() {
            let mut options = Vec::new();
            if let Some((value, count)) = value(items, at, set) {
                options.push((vec![value], at + count, set));
            }
            if set < 2
                && let Some((value, 1)) = value(items, at, 1 - set)
            {
                options.push((vec![SHIFT, value], at + 1, set));
            }
            let length = |next: usize, set: usize| ways[next][set].as_ref().map(|way| way.0);
            let found = options
                .into_iter()
                .filter_map(|(symbols, next, set)| Some((length(next, set)? + symbols.len(), symbols, next, set)));
            *best = found.min_by_key(|way| way.0);
        }
        ways[at] = std::array::from_fn(|set| {
            let others = (0..3).filter(|&other| other != set).filter_map(|other| {
                let (length, symbols, next, after) = direct[other].as_ref()?;
                let symbols = [SWITCH[other]].into_iter().chain(symbols.iter().copied()).collect();
                Some((length + 1, symbols, *next, *after))
            });
            direct[set].clone().into_iter().chain(others).min_by_key(|way| way.0)
        });
    }
    let length = |set: usize| ways[0][set].as_ref().map_or(usize::MAX, |way| way.0);
    let mut set = [2, 1, 0].into_iter().min_by_key(|&set| length(set)).unwrap_or(1);
    let mut out = vec![103 + set];
    let mut at = 0;
    while at < items.len() {
        let Some((_, symbols, next, after)) = &ways[at][set] else { break };
        out.extend(symbols);
        (at, set) = (*next, *after);
    }
    let check = out.iter().enumerate().map(|(i, value)| i.max(1) * value).sum::<usize>() % 103;
    out.extend([check, 106]);
    out
}

fn code_128(items: &[Item]) -> Vec<bool> {
    let mut bars = Bars::default();
    for value in code_128_values(items) {
        let widths = CODE_128[value].to_string();
        bars.widths(widths.bytes().map(|b| usize::from(b - b'0')));
    }
    bars.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(text: &str) -> Vec<usize> {
        code_128_values(&text.bytes().map(Item::Byte).collect::<Vec<_>>())
    }

    #[test]
    fn code_sets() {
        // Every symbol has 11 modules, and the end has 13.
        for (i, widths) in CODE_128.iter().enumerate() {
            let sum: u32 = widths.to_string().bytes().map(|b| u32::from(b - b'0')).sum();
            assert_eq!(sum, if i == 106 { 13 } else { 11 });
        }
        assert_eq!(values("1234"), [105, 12, 34, (105 + 12 + 2 * 34) % 103, 106]);
        assert_eq!(values("ab")[..3], [104, 65, 66]);
        assert_eq!(values("\t\n")[..3], [103, 73, 74]);
        // One control character needs no other code set.
        assert_eq!(values("ab\tcd").len(), 1 + 6 + 2);
        // Digits at the end: a change is worth it for four.
        assert_eq!(values("ab1234")[..6], [104, 65, 66, 99, 12, 34]);
        assert_eq!(values("ab12")[..5], [104, 65, 66, 17, 18]);
    }

    #[test]
    fn check_digits() {
        assert_eq!(Barcode::ean_13("4006381333931").unwrap().text(), "4006381333931");
        assert_eq!(Barcode::ean_8("9638507").unwrap().text(), "96385074");
        assert_eq!(Barcode::upc_a("03600029145").unwrap().text(), "036000291452");
        assert_eq!(Barcode::itf_14("1540014128876").unwrap().text(), "15400141288763");
        let error = Barcode::ean_13("4006381333930").unwrap_err();
        assert!(error.message.contains("shall be 1"), "{error}");
        for wrong in ["", "40063813339", "40063813339311", "40063813339x", "４００６"] {
            assert!(Barcode::ean_13(wrong).is_err(), "{wrong}");
        }
        assert_eq!(Barcode::ean_13("400638133393").unwrap().width(), 95);
        assert_eq!(Barcode::ean_8("9638507").unwrap().width(), 67);
    }
}
