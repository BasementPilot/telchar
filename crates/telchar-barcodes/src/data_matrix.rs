//! Data Matrix with ECC 200 (ISO/IEC 16022).

use crate::gs1::{self, Item};
use crate::reed_solomon::Field;
use crate::{Barcode, invalid, too_long};
use telchar_syntax::Result;

/// The shape of a Data Matrix code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DataMatrixShape {
    /// As wide as high.
    #[default]
    Square,
    /// About two to four times as wide as high. Only short texts fit.
    Rectangle,
}

struct Size {
    rows: usize,
    columns: usize,
    data: usize,
    correction: usize,
    /// Regions next to each other, and above each other.
    regions: (usize, usize),
    blocks: usize,
}

const fn size(
    (rows, columns): (usize, usize),
    (data, correction): (usize, usize),
    regions: (usize, usize),
    blocks: usize,
) -> Size {
    Size { rows, columns, data, correction, regions, blocks }
}

const SQUARES: [Size; 24] = [
    size((10, 10), (3, 5), (1, 1), 1),
    size((12, 12), (5, 7), (1, 1), 1),
    size((14, 14), (8, 10), (1, 1), 1),
    size((16, 16), (12, 12), (1, 1), 1),
    size((18, 18), (18, 14), (1, 1), 1),
    size((20, 20), (22, 18), (1, 1), 1),
    size((22, 22), (30, 20), (1, 1), 1),
    size((24, 24), (36, 24), (1, 1), 1),
    size((26, 26), (44, 28), (1, 1), 1),
    size((32, 32), (62, 36), (2, 2), 1),
    size((36, 36), (86, 42), (2, 2), 1),
    size((40, 40), (114, 48), (2, 2), 1),
    size((44, 44), (144, 56), (2, 2), 1),
    size((48, 48), (174, 68), (2, 2), 1),
    size((52, 52), (204, 84), (2, 2), 2),
    size((64, 64), (280, 112), (4, 4), 2),
    size((72, 72), (368, 144), (4, 4), 4),
    size((80, 80), (456, 192), (4, 4), 4),
    size((88, 88), (576, 224), (4, 4), 4),
    size((96, 96), (696, 272), (4, 4), 4),
    size((104, 104), (816, 336), (4, 4), 6),
    size((120, 120), (1050, 408), (6, 6), 6),
    size((132, 132), (1304, 496), (6, 6), 8),
    size((144, 144), (1558, 620), (6, 6), 10),
];

const RECTANGLES: [Size; 6] = [
    size((8, 18), (5, 7), (1, 1), 1),
    size((8, 32), (10, 11), (2, 1), 1),
    size((12, 26), (16, 14), (1, 1), 1),
    size((12, 36), (22, 18), (2, 1), 1),
    size((16, 36), (32, 24), (2, 1), 1),
    size((16, 48), (49, 28), (2, 1), 1),
];

/// More digits are not possible.
const MAX_LENGTH: usize = 3116;

const PAD: u8 = 129;
const LATCH_C40: u8 = 230;
const LATCH_BYTES: u8 = 231;
const FNC1: u8 = 232;
const UPPER_SHIFT: u8 = 235;
const LATCH_TEXT: u8 = 239;
const ECI: u8 = 241;
const UNLATCH: u8 = 254;

impl Barcode {
    /// A Data Matrix code with a text. Text beyond ASCII is marked as UTF-8
    /// (ECI 26), because many programs guess the encoding otherwise.
    pub fn data_matrix(text: &str, shape: DataMatrixShape) -> Result<Self> {
        let head: &[u8] = if text.is_ascii() { &[] } else { &[ECI, 27] };
        of_bytes(head, text.as_bytes(), shape, text.to_owned())
    }

    /// A Data Matrix code with bytes that are no text, or with text in
    /// another encoding. Without a mark, text is ISO 8859-1 (Latin-1).
    pub fn data_matrix_of_bytes(data: &[u8], shape: DataMatrixShape) -> Result<Self> {
        of_bytes(&[], data, shape, String::new())
    }

    /// A GS1 DataMatrix: application identifiers with their values, for
    /// example `[("01", "09501101530003"), ("10", "AB-123")]`.
    pub fn gs1_data_matrix(elements: &[(&str, &str)], shape: DataMatrixShape) -> Result<Self> {
        let (items, text) = gs1::items(elements)?;
        symbol(&[FNC1], &items, shape, text)
    }
}

fn of_bytes(head: &[u8], data: &[u8], shape: DataMatrixShape, text: String) -> Result<Barcode> {
    if data.is_empty() {
        return Err(invalid("a Data Matrix code needs a content"));
    }
    if data.len() > MAX_LENGTH {
        return Err(too_long("Data Matrix code"));
    }
    let items: Vec<Item> = data.iter().copied().map(Item::Byte).collect();
    symbol(head, &items, shape, text)
}

/// States of the encoder: ASCII, and C40 or Text with 0 to 2 values that
/// have no codewords yet.
const STATES: usize = 7;

/// The values of an item in the encodation C40, or Text with small letters.
fn values(item: Item, is_text: bool) -> Vec<u8> {
    let Item::Byte(byte) = item else { return vec![1, 27] };
    if byte > 127 {
        let mut out = vec![1, 30];
        out.extend(values(Item::Byte(byte - 128), is_text));
        return out;
    }
    let swapped = if is_text && byte.is_ascii_alphabetic() { byte ^ 0x20 } else { byte };
    match swapped {
        b' ' => vec![3],
        b'0'..=b'9' => vec![swapped - b'0' + 4],
        b'A'..=b'Z' => vec![swapped - b'A' + 14],
        0..=31 => vec![0, swapped],
        b'!'..=b'/' => vec![1, swapped - b'!'],
        b':'..=b'@' => vec![1, swapped - b':' + 15],
        b'['..=b'_' => vec![1, swapped - b'[' + 22],
        _ => vec![2, swapped - b'`'],
    }
}

/// How codewords end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// In ASCII, after values of C40 or Text, or only ASCII.
    Ascii,
    /// In C40 or Text.
    Values,
    /// With bytes of Base 256, whose number is given: then ASCII follows.
    Counted,
}

/// The shortest codewords in ASCII, C40 and Text, and how they end.
fn compact(items: &[Item]) -> (Vec<u8>, End) {
    const FAR: usize = usize::MAX / 2;
    // The shortest way to each place and state: its length, and the place
    // and state before.
    let mut ways = vec![[(FAR, 0, 0); STATES]; items.len() + 1];
    ways[0][0].0 = 0;
    let digit = |at: usize| match items.get(at) {
        Some(Item::Byte(b)) if b.is_ascii_digit() => Some(b - b'0'),
        _ => None,
    };
    for at in 0..=items.len() {
        let improve = |ways: &mut Vec<[(usize, usize, usize); STATES]>, from: usize, to: (usize, usize), cost| {
            let length = ways[at][from].0 + cost;
            if length < ways[to.0][to.1].0 {
                ways[to.0][to.1] = (length, at, from);
            }
        };
        // Changes of the encodation.
        improve(&mut ways, 1, (at, 0), 1);
        improve(&mut ways, 4, (at, 0), 1);
        improve(&mut ways, 0, (at, 1), 1);
        improve(&mut ways, 0, (at, 4), 1);
        let Some(&item) = items.get(at) else { break };
        let cost = if matches!(item, Item::Byte(128..)) { 2 } else { 1 };
        improve(&mut ways, 0, (at + 1, 0), cost);
        if digit(at).is_some() && digit(at + 1).is_some() {
            improve(&mut ways, 0, (at + 2, 0), 1);
        }
        for (first, is_text) in [(1, false), (4, true)] {
            let count = values(item, is_text).len();
            for pending in 0..3 {
                let sum = pending + count;
                improve(&mut ways, first + pending, (at + 1, first + sum % 3), sum / 3 * 2);
            }
        }
    }
    // Without values that are left over.
    let mut state = [0, 1, 4].into_iter().min_by_key(|&s| ways[items.len()][s].0).unwrap_or(0);
    let end = if state == 0 { End::Ascii } else { End::Values };
    let mut at = items.len();
    let mut steps = Vec::new();
    while (at, state) != (0, 0) {
        let (_, from, before) = ways[at][state];
        steps.push((from, before, at, state));
        (at, state) = (from, before);
    }
    let mut out = Vec::new();
    let mut pending = Vec::new();
    for (from, before, at, state) in steps.into_iter().rev() {
        if from == at {
            out.push(match state {
                0 => UNLATCH,
                1 => LATCH_C40,
                _ => LATCH_TEXT,
            });
        } else if before == 0 {
            match (digit(from), digit(from + 1), items[from]) {
                (Some(a), Some(b), _) if at == from + 2 => out.push(130 + 10 * a + b),
                (.., Item::Byte(b)) if b > 127 => out.extend([UPPER_SHIFT, b - 127]),
                (.., Item::Byte(b)) => out.push(b + 1),
                (.., Item::Separator) => out.push(FNC1),
            }
        } else {
            pending.extend(values(items[from], before > 3));
            let (triples, rest) = pending.as_chunks::<3>();
            for &[a, b, c] in triples {
                out.extend((1600 * u16::from(a) + 40 * u16::from(b) + u16::from(c) + 1).to_be_bytes());
            }
            pending = rest.to_vec();
        }
    }
    (out, end)
}

/// The codewords with padding, if they fit.
fn fit(head: &[u8], (codes, end): &(Vec<u8>, End), size: usize) -> Option<Vec<u8>> {
    let mut out = [head, codes].concat();
    // The last codeword of a symbol is always ASCII.
    if out.len() == size + 1 && *end == End::Ascii && codes.len() > 2 && codes[codes.len() - 2] == UNLATCH {
        // A codeword with this value can also be a part of C40 values, but
        // not at this place, because each change is a codeword of its own.
        out.remove(size - 1);
    }
    if out.len() > size {
        return None;
    }
    if *end == End::Values && out.len() + 1 < size {
        out.push(UNLATCH);
    }
    if out.len() < size {
        out.push(PAD);
    }
    while out.len() < size {
        let value = 149 * (out.len() + 1) % 253 + 1 + usize::from(PAD);
        out.push(if value > 254 { value - 254 } else { value } as u8);
    }
    Some(out)
}

/// All as bytes (Base 256).
fn bytes(head: &[u8], items: &[Item]) -> Option<(Vec<u8>, End)> {
    let data: Vec<u8> =
        items.iter().map(|i| if let Item::Byte(b) = i { Some(*b) } else { None }).collect::<Option<_>>()?;
    let length = match data.len() {
        n @ 0..250 => vec![n as u8],
        n => vec![u8::try_from(n / 250 + 249).ok()?, (n % 250) as u8],
    };
    let mut out = vec![LATCH_BYTES];
    for byte in length.into_iter().chain(data) {
        let place = head.len() + out.len() + 1;
        out.push(((149 * place % 255 + 1 + usize::from(byte)) % 256) as u8);
    }
    Some((out, End::Counted))
}

fn symbol(head: &[u8], items: &[Item], shape: DataMatrixShape, text: String) -> Result<Barcode> {
    let sizes: &[Size] = match shape {
        DataMatrixShape::Square => &SQUARES,
        DataMatrixShape::Rectangle => &RECTANGLES,
    };
    let compact = compact(items);
    let bytes = bytes(head, items);
    for size in sizes {
        let ways = [Some(&compact), bytes.as_ref()];
        if let Some(data) = ways.into_iter().flatten().find_map(|codes| fit(head, codes, size.data)) {
            return Ok(Barcode::matrix(size.columns, draw(size, &correct(data, size)), 1, text));
        }
    }
    Err(too_long("Data Matrix code"))
}

/// Adds the codewords for error correction. The codewords belong to the
/// blocks in turn, also where a block has one less.
fn correct(mut data: Vec<u8>, size: &Size) -> Vec<u8> {
    let field = Field::new(8, 0x12D);
    let generator = field.generator(size.correction / size.blocks, 1);
    let blocks: Vec<Vec<u16>> = (0..size.blocks)
        .map(|block| field.correction(data.iter().skip(block).step_by(size.blocks).map(|b| u16::from(*b)), &generator))
        .collect();
    let mut used = vec![0; size.blocks];
    for at in size.data..size.data + size.correction {
        let block = at % size.blocks;
        data.push(blocks[block][used[block]] as u8);
        used[block] += 1;
    }
    data
}

/// Where the bits of the codewords are, without the borders of the regions.
struct Places {
    rows: isize,
    columns: isize,
    modules: Vec<Option<bool>>,
}

impl Places {
    fn at(&self, row: isize, column: isize) -> usize {
        (row * self.columns + column) as usize
    }

    /// Places the bits of a codeword, the highest one first. Those beyond the
    /// left or upper edge are on the other side.
    fn place(&mut self, byte: u8, places: [(isize, isize); 8]) {
        for (i, (mut row, mut column)) in places.into_iter().enumerate() {
            if row < 0 {
                row += self.rows;
                column += 4 - (self.rows + 4) % 8;
            }
            if column < 0 {
                column += self.columns;
                row += 4 - (self.columns + 4) % 8;
            }
            let at = self.at(row, column);
            self.modules[at] = Some(byte >> (7 - i) & 1 == 1);
        }
    }

    /// The order of the standard (Annex F): diagonally up and down, with four
    /// special shapes for corners.
    fn fill(&mut self, codewords: &[u8]) {
        let (rows, columns) = (self.rows, self.columns);
        let mut codewords = codewords.iter().copied();
        let mut next = || codewords.next().unwrap_or(0);
        let shape = |r: isize, c: isize| {
            [(-2, -2), (-2, -1), (-1, -2), (-1, -1), (-1, 0), (0, -2), (0, -1), (0, 0)].map(|(y, x)| (r + y, c + x))
        };
        let (bottom, right) = (rows - 1, columns - 1);
        let (mut row, mut column) = (4, 0);
        while row < rows || column < columns {
            let corner = if row == rows && column == 0 {
                let start = [(bottom, 0), (bottom, 1), (bottom, 2), (0, right - 1)];
                Some([start, [(0, right), (1, right), (2, right), (3, right)]])
            } else if row == rows - 2 && column == 0 && columns % 4 != 0 {
                let start = [(bottom - 2, 0), (bottom - 1, 0), (bottom, 0), (0, right - 3)];
                Some([start, [(0, right - 2), (0, right - 1), (0, right), (1, right)]])
            } else if row == rows - 2 && column == 0 && columns % 8 == 4 {
                let start = [(bottom - 2, 0), (bottom - 1, 0), (bottom, 0), (0, right - 1)];
                Some([start, [(0, right), (1, right), (2, right), (3, right)]])
            } else if row == rows + 4 && column == 2 && columns % 8 == 0 {
                let start = [(bottom, 0), (bottom, right), (0, right - 2), (0, right - 1)];
                Some([start, [(0, right), (1, right - 2), (1, right - 1), (1, right)]])
            } else {
                None
            };
            if let Some([[a, b, c, d], [e, f, g, h]]) = corner {
                self.place(next(), [a, b, c, d, e, f, g, h]);
            }
            loop {
                if row < rows && column >= 0 && self.modules[self.at(row, column)].is_none() {
                    self.place(next(), shape(row, column));
                }
                (row, column) = (row - 2, column + 2);
                if row < 0 || column >= columns {
                    break;
                }
            }
            (row, column) = (row + 1, column + 3);
            loop {
                if row >= 0 && column < columns && self.modules[self.at(row, column)].is_none() {
                    self.place(next(), shape(row, column));
                }
                (row, column) = (row + 2, column - 2);
                if row >= rows || column < 0 {
                    break;
                }
            }
            (row, column) = (row + 3, column + 1);
        }
        // Some sizes have four modules more than the codewords need.
        if self.modules.last() == Some(&None) {
            for (y, x, dark) in [(0, 0, true), (1, 1, true), (0, 1, false), (1, 0, false)] {
                let at = self.at(bottom - y, right - x);
                self.modules[at] = Some(dark);
            }
        }
    }
}

fn draw(size: &Size, codewords: &[u8]) -> Vec<bool> {
    let (across, down) = size.regions;
    // Each region has a border of one module.
    let (rows, columns) = (size.rows - 2 * down, size.columns - 2 * across);
    let mut places = Places { rows: rows as isize, columns: columns as isize, modules: vec![None; rows * columns] };
    places.fill(codewords);
    let (height, width) = (size.rows / down, size.columns / across);
    let module = |row: usize, column: usize| {
        let (y, x) = (row % height, column % width);
        if x == 0 || y == height - 1 {
            true
        } else if y == 0 {
            x % 2 == 0
        } else if x == width - 1 {
            y % 2 == 1
        } else {
            let (row, column) = (row - 2 * (row / height) - 1, column - 2 * (column / width) - 1);
            places.modules[row * columns + column].unwrap_or(false)
        }
    };
    (0..size.rows)
        .flat_map(|row| (0..size.columns).map(move |column| (row, column)))
        .map(|(r, c)| module(r, c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(text: &str) -> Vec<Item> {
        text.bytes().map(Item::Byte).collect()
    }

    #[test]
    fn codewords() {
        // The example of the standard.
        assert_eq!(compact(&items("123456")), (vec![142, 164, 186], End::Ascii));
        // Capital letters are three in two codewords, also before the last
        // characters.
        let (codes, _) = compact(&items("AIMAIMAIMAIM"));
        assert_eq!(codes[..3], [230, 91, 11]);
        assert_eq!(codes.len(), 9);
        assert_eq!(compact(&items("aimaimaimaim")).0[..3], [239, 91, 11]);
        // The end of C40 is not necessary before the last codeword.
        let codes = (vec![230, 91, 11, 254, 66], End::Ascii);
        assert_eq!(fit(&[], &codes, 4), Some(vec![230, 91, 11, 66]));
        assert_eq!(fit(&[], &codes, 5), Some(vec![230, 91, 11, 254, 66]));
        assert_eq!(fit(&[], &(vec![230, 91, 11], End::Values), 3), Some(vec![230, 91, 11]));
        assert_eq!(fit(&[], &(vec![230, 91, 11], End::Values), 4), Some(vec![230, 91, 11, 129]));
        assert_eq!(fit(&[], &(vec![230, 91, 11], End::Values), 5), Some(vec![230, 91, 11, 254, 129]));
        assert_eq!(fit(&[], &codes, 3), None);
    }

    #[test]
    fn sizes() {
        for size in SQUARES.iter().chain(&RECTANGLES) {
            let (rows, columns) = (size.rows - 2 * size.regions.1, size.columns - 2 * size.regions.0);
            assert_eq!(rows * columns / 8, size.data + size.correction, "{} {}", size.rows, size.columns);
        }
    }

    /// Bytes of Base 256 that fill all but one codeword of the 32 × 32
    /// symbol, of which the second last is 254 after scrambling: it is no
    /// unlatch of C40 values.
    #[test]
    fn bytes_that_look_like_an_unlatch() {
        let hex = "3234c39cc384c3a7c3a7c2a7c396c396c2b0c2b0c396c3a8c39cc396c3b1c3a4c3a7c3a8c3bcc39c696f66c3a4c39cc396c384c3a7c384c384c3b1";
        let bytes: Vec<u8> =
            (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let items: Vec<Item> = bytes.iter().copied().map(Item::Byte).collect();
        let (codes, end) = super::bytes(&[ECI, 27], &items).unwrap();
        assert_eq!((codes.len() + 2, codes[codes.len() - 2], end), (63, UNLATCH, End::Counted));
        // It does not fit, and the next size is taken.
        assert_eq!(fit(&[ECI, 27], &(codes, end), 62), None);
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(Barcode::data_matrix(&text, DataMatrixShape::Square).unwrap().width(), 36);
    }
}
