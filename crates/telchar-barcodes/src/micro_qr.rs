//! Micro QR Code (ISO/IEC 18004), versions M1 to M4: one finder pattern, for
//! a few characters in little room.

use crate::qr::{Bits, QrLevel, divide};
use crate::reed_solomon::Field;
use crate::{Barcode, invalid, too_long};
use telchar_syntax::Result;

/// For each symbol: version, level, bits for data, error correction
/// codewords. The number of the symbol in the format is its place here.
/// M1 only detects errors.
const SYMBOLS: [(usize, QrLevel, usize, usize); 8] = [
    (1, QrLevel::Low, 20, 2),
    (2, QrLevel::Low, 40, 5),
    (2, QrLevel::Medium, 32, 6),
    (3, QrLevel::Low, 84, 6),
    (3, QrLevel::Medium, 68, 8),
    (4, QrLevel::Low, 128, 8),
    (4, QrLevel::Medium, 112, 10),
    (4, QrLevel::Quartile, 80, 14),
];

/// Bits of the number of characters, by mode and version; 0 where a mode
/// cannot be used.
const COUNT_BITS: [[usize; 4]; 3] = [[3, 4, 5, 6], [0, 3, 4, 5], [0, 0, 4, 5]];

impl Barcode {
    /// A Micro QR code, for short texts: up to 35 digits, 21 capital letters
    /// or 15 other bytes. It takes the smallest symbol with at least
    /// `level`: [`QrLevel::Low`] permits M1, which only detects errors,
    /// [`QrLevel::Quartile`] needs M4, and [`QrLevel::High`] does not exist.
    /// Text beyond ASCII is UTF-8, without a mark, which these codes do not
    /// have.
    pub fn micro_qr_code(text: &str, level: QrLevel) -> Result<Self> {
        if text.is_empty() {
            return Err(invalid("a Micro QR code needs a text"));
        }
        if level == QrLevel::High {
            return Err(invalid("Micro QR codes have no level High"));
        }
        let mut can_be_written = false;
        for (number, &(version, own, capacity, correction)) in SYMBOLS.iter().enumerate() {
            if (own as usize) < level as usize {
                continue;
            }
            let Some(bits) = data_bits(text, version) else { continue };
            can_be_written = true;
            if bits.0.len() <= capacity {
                let codewords = codewords(bits, version, capacity, correction);
                return Ok(draw(version, number, capacity, &codewords, text.to_owned()));
            }
        }
        if !can_be_written {
            return Err(invalid("a Micro QR code of this level cannot have these characters"));
        }
        Err(too_long("Micro QR code"))
    }
}

/// The parts of the text, without the terminator. `None` if a character
/// cannot be written in this version.
fn data_bits(text: &str, version: usize) -> Option<Bits> {
    let indicator = version - 1;
    let heads = [0, 1, 2].map(|mode| {
        let count = COUNT_BITS[mode][version - 1];
        (count > 0).then_some(indicator + count)
    });
    let mut bits = Bits::default();
    // The fields for the counts are large enough for all that fits.
    for (mode, part) in divide(text, heads, false)? {
        let i = mode as usize;
        mode.write(part, (i, indicator), COUNT_BITS[i][version - 1], false, &mut bits);
    }
    Some(bits)
}

/// The data with terminator and padding, and the error correction. In M1
/// and M3, the last codeword of data has 4 bits, the high ones of its byte.
fn codewords(Bits(mut bits): Bits, version: usize, capacity: usize, correction: usize) -> Vec<u8> {
    let terminator = 2 * version + 1;
    bits.resize((bits.len() + terminator).min(capacity), false);
    bits.resize(bits.len().next_multiple_of(8).min(capacity), false);
    for pad in [0xEC, 0x11].into_iter().cycle() {
        if bits.len() + 8 > capacity {
            break;
        }
        bits.extend((0..8).rev().map(|i| pad >> i & 1 == 1));
    }
    bits.resize(capacity, false);
    let byte = |bits: &[bool]| bits.iter().enumerate().fold(0, |byte, (i, &bit)| byte | u8::from(bit) << (7 - i));
    let data: Vec<u8> = bits.chunks(8).map(byte).collect();
    let field = Field::new(8, 0x11D);
    let generator = field.generator(correction, 0);
    let check = field.correction(data.iter().map(|b| u16::from(*b)), &generator);
    data.into_iter().chain(check.into_iter().map(|c| c as u8)).collect()
}

struct Grid {
    side: usize,
    dark: Vec<bool>,
    is_function: Vec<bool>,
}

impl Grid {
    fn new(version: usize) -> Self {
        let side = 9 + 2 * version;
        let mut grid = Self { side, dark: vec![false; side * side], is_function: vec![false; side * side] };
        // The finder pattern with light modules right of it and below it.
        for y in 0..8 {
            for x in 0..8 {
                grid.set(x, y, !matches!(x.abs_diff(3).max(y.abs_diff(3)), 2 | 4));
            }
        }
        // Timing patterns along the top and the left edge.
        for i in 8..side {
            grid.set(i, 0, i % 2 == 0);
            grid.set(0, i, i % 2 == 0);
        }
        grid.format(0);
        grid
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        let at = y * self.side + x;
        self.dark[at] = dark;
        self.is_function[at] = true;
    }

    /// The number of the symbol and the mask, with error correction, below
    /// and right of the finder pattern.
    fn format(&mut self, data: usize) {
        let mut rest = data;
        for _ in 0..10 {
            rest = (rest << 1) ^ ((rest >> 9) * 0x537);
        }
        let bits = (data << 10 | rest) ^ 0x4445;
        // From bit 14 along the row below the finder pattern, then up the
        // column right of it.
        for i in 0..15 {
            let (x, y) = if i < 8 { (1 + i, 8) } else { (8, 15 - i) };
            self.set(x, y, bits >> (14 - i) & 1 == 1);
        }
    }

    /// The modules for data, in their order: columns of two modules, upwards
    /// and downwards in turn, from the right.
    fn places(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut upwards = true;
        for right in (2..self.side).rev().step_by(2) {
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
                    0 => y % 2,
                    1 => (y / 2 + x / 3) % 2,
                    2 => (x * y % 2 + x * y % 3) % 2,
                    _ => ((x + y) % 2 + x * y % 3) % 2,
                } == 0;
                let at = y * self.side + x;
                self.dark[at] ^= inverts && !self.is_function[at];
            }
        }
    }

    /// How well the symbol can be read: dark modules on the right and the
    /// lower edge, where there is no timing pattern. Larger is better.
    fn score(&self) -> usize {
        let last = self.side - 1;
        let right = (1..self.side).filter(|&y| self.dark[y * self.side + last]).count();
        let below = (1..self.side).filter(|&x| self.dark[last * self.side + x]).count();
        right.min(below) * 16 + right.max(below)
    }
}

fn draw(version: usize, number: usize, capacity: usize, codewords: &[u8], text: String) -> Barcode {
    let mut grid = Grid::new(version);
    // The data, of which the last codeword may have 4 bits, then the error
    // correction.
    let data = capacity.div_ceil(8);
    let bits = codewords.iter().enumerate().flat_map(|(i, &byte)| {
        let count = if i + 1 == data && capacity % 8 == 4 { 4 } else { 8 };
        (8 - count..8).rev().map(move |shift| byte >> shift & 1 == 1)
    });
    for (at, bit) in grid.places().into_iter().zip(bits) {
        grid.dark[at] = bit;
    }
    let score = |mask: usize, grid: &mut Grid| {
        grid.mask(mask);
        let score = grid.score();
        grid.mask(mask);
        score
    };
    // The first of the best ones.
    let best = (0..4).rev().max_by_key(|&mask| score(mask, &mut grid)).unwrap_or(0);
    grid.format(number << 2 | best);
    grid.mask(best);
    Barcode { finder: 7, ..Barcode::matrix(grid.side, grid.dark, 2, text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        // Data and error correction fill the room.
        for &(version, _, capacity, correction) in &SYMBOLS {
            assert_eq!(Grid::new(version).places().len(), capacity + 8 * correction, "M{version}");
        }
        for (text, level, side) in
            [("12345", QrLevel::Low, 11), ("123456", QrLevel::Low, 13), ("12345", QrLevel::Medium, 13)]
        {
            assert_eq!(Barcode::micro_qr_code(text, level).unwrap().width(), side, "{text}");
        }
        // The largest contents.
        let digits = "1".repeat(35);
        assert_eq!(Barcode::micro_qr_code(&digits, QrLevel::Low).unwrap().width(), 17);
        assert!(Barcode::micro_qr_code(&(digits + "1"), QrLevel::Low).is_err());
        assert_eq!(Barcode::micro_qr_code(&"A".repeat(21), QrLevel::Low).unwrap().width(), 17);
        assert_eq!(Barcode::micro_qr_code(&"a".repeat(15), QrLevel::Low).unwrap().width(), 17);
        assert!(Barcode::micro_qr_code(&"a".repeat(16), QrLevel::Low).is_err());
        assert_eq!(Barcode::micro_qr_code(&"1".repeat(21), QrLevel::Quartile).unwrap().width(), 17);
    }

    #[test]
    fn errors() {
        let error = |text: &str, level| Barcode::micro_qr_code(text, level).unwrap_err().to_string();
        assert!(error("", QrLevel::Low).contains("needs a text"));
        assert!(error("1", QrLevel::High).contains("level High"));
        assert!(error(&"1".repeat(22), QrLevel::Quartile).contains("too long"));
    }

    #[test]
    fn padding() {
        // M1 with "1": mode-less digits, count 1, the digit, the terminator.
        let bits = data_bits("1", 1).unwrap();
        assert_eq!(bits.0.len(), 3 + 4);
        let words = codewords(bits, 1, 20, 2);
        assert_eq!(words.len(), 5);
        // 001 0001 000 0 | 0000 0000 (pad to bytes) | last 4 bits
        assert_eq!(&words[..3], [0b0010_0010, 0, 0]);
        // In M3, the last codeword of data has 4 bits.
        let words = codewords(data_bits("1", 3).unwrap(), 3, 84, 6);
        assert_eq!((words.len(), words[9], words[10]), (17, 0xEC, 0x00));
    }
}
