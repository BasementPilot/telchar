//! CCITTFaxDecode (ISO 32000-2 7.4.6): Group 3 and Group 4 facsimile
//! coding (ITU-T T.4 and T.6) of black-and-white images.
//!
//! A line is represented by its changing elements: the columns at which the
//! colour differs from that of the column before. Lines begin with white, so
//! that elements with an even index begin black runs.

use crate::bits::{BitReader, BitWriter};
use crate::ccitt_tables::{BLACK, EXTENDED, WHITE};
use std::sync::OnceLock;
use telchar_syntax::{Dictionary, Error, ErrorKind, Object, Result};

/// The parameters of CCITTFaxDecode (Table 11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CcittParams {
    /// Below 0: Group 4. 0: Group 3, one-dimensional. Above 0: Group 3 with
    /// at most `k` - 1 two-dimensional lines behind each one-dimensional one.
    pub k: i32,
    /// Whether every line begins with an end-of-line pattern. When decoding,
    /// these are always accepted.
    pub end_of_line: bool,
    /// Whether every line begins at a byte boundary.
    pub byte_align: bool,
    /// The width in pixels.
    pub columns: u32,
    /// The height in pixels, 0 if it is not known.
    pub rows: u32,
    /// Whether a pattern ends the data. If not, `rows` or the end of the
    /// data does.
    pub end_of_block: bool,
    /// Whether the value 1 is black in the decoded data.
    pub black_is_1: bool,
    /// How many damaged lines are replaced when decoding Group 3 data with
    /// end-of-line patterns.
    pub damaged_rows: u32,
}

impl Default for CcittParams {
    fn default() -> Self {
        Self {
            k: 0,
            end_of_line: false,
            byte_align: false,
            columns: 1728,
            rows: 0,
            end_of_block: true,
            black_is_1: false,
            damaged_rows: 0,
        }
    }
}

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, message)
}

impl CcittParams {
    /// Parameters for Group 4 data, the usual choice for scans.
    #[must_use]
    pub fn group4(columns: u32, rows: u32) -> Self {
        Self { k: -1, columns, rows, ..Self::default() }
    }

    /// Reads a parameter dictionary (Table 11).
    pub fn from_dict(dict: Option<&Dictionary>) -> Result<Self> {
        let mut out = Self::default();
        let Some(dict) = dict else { return Ok(out) };
        let flag = |key: &str, value: &mut bool| match dict.get(key) {
            None | Some(Object::Null) => Ok(()),
            Some(Object::Boolean(b)) => {
                *value = *b;
                Ok(())
            }
            Some(_) => Err(bad(format!("{key} of CCITTFaxDecode shall be a boolean (Table 11)"))),
        };
        flag("EndOfLine", &mut out.end_of_line)?;
        flag("EncodedByteAlign", &mut out.byte_align)?;
        flag("EndOfBlock", &mut out.end_of_block)?;
        flag("BlackIs1", &mut out.black_is_1)?;
        let number = |key: &str, value: &mut u32| match dict.get(key) {
            None | Some(Object::Null) => Ok::<_, Error>(()),
            Some(object) => {
                let number = object.as_integer().and_then(|n| u32::try_from(n).ok()).filter(|n| *n <= i32::MAX as u32);
                *value = number.ok_or_else(|| bad(format!("{key} of CCITTFaxDecode is not valid (Table 11)")))?;
                Ok(())
            }
        };
        number("Columns", &mut out.columns)?;
        number("Rows", &mut out.rows)?;
        number("DamagedRowsBeforeError", &mut out.damaged_rows)?;
        match dict.get("K") {
            None | Some(Object::Null) => {}
            // Only the sign matters.
            Some(Object::Integer(k)) => out.k = (*k).clamp(-1, i64::from(i32::MAX)) as i32,
            Some(_) => return Err(bad("K of CCITTFaxDecode shall be an integer (Table 11)")),
        }
        if out.columns == 0 {
            return Err(bad("Columns of CCITTFaxDecode shall be positive (Table 11)"));
        }
        Ok(out)
    }

    /// The parameter dictionary, without entries that have their default.
    #[must_use]
    pub fn to_dict(&self) -> Dictionary {
        let default = Self::default();
        let mut dict = Dictionary::new();
        if self.k != default.k {
            dict.set("K", self.k);
        }
        for (key, value, usual) in [
            ("Columns", self.columns, default.columns),
            ("Rows", self.rows, default.rows),
            ("DamagedRowsBeforeError", self.damaged_rows, default.damaged_rows),
        ] {
            if value != usual {
                dict.set(key, value);
            }
        }
        for (key, value, usual) in [
            // Group 4 data never have these patterns, and some readers would
            // look for them.
            ("EndOfLine", self.end_of_line && self.k >= 0, default.end_of_line),
            ("EncodedByteAlign", self.byte_align, default.byte_align),
            ("EndOfBlock", self.end_of_block, default.end_of_block),
            ("BlackIs1", self.black_is_1, default.black_is_1),
        ] {
            if value != usual {
                dict.set(key, value);
            }
        }
        dict
    }

    fn row_bytes(&self) -> usize {
        (self.columns as usize).div_ceil(8)
    }
}

/// The run and the length of the code at the beginning of 13 bits; the
/// length 0 says that there is none.
type RunTable = Vec<(u16, u8)>;

/// The runs of a table with their codes.
fn runs(codes: &'static [&'static str]) -> impl Iterator<Item = (u16, &'static str)> {
    let first = codes.iter().enumerate().map(|(i, code)| (if i < 64 { i } else { (i - 63) * 64 } as u16, *code));
    first.chain(EXTENDED.iter().enumerate().map(|(i, code)| ((1792 + i * 64) as u16, *code)))
}

fn code_value(code: &str) -> u32 {
    code.bytes().fold(0, |value, bit| value << 1 | u32::from(bit == b'1'))
}

fn run_table(black: bool) -> &'static RunTable {
    static TABLES: [OnceLock<RunTable>; 2] = [OnceLock::new(), OnceLock::new()];
    TABLES[usize::from(black)].get_or_init(|| {
        let mut table = vec![(0, 0); 1 << 13];
        for (run, code) in runs(if black { &BLACK } else { &WHITE }) {
            let free = 13 - code.len();
            let start = (code_value(code) as usize) << free;
            table[start..start + (1 << free)].fill((run, code.len() as u8));
        }
        table
    })
}

/// Reads the length of a run: make-up codes and one terminating code.
fn read_run(bits: &mut BitReader<'_>, black: bool, most: usize) -> Result<usize> {
    let table = run_table(black);
    let mut total = 0;
    loop {
        let (run, length) = table[bits.peek(13) as usize];
        if length == 0 {
            return Err(bad("a run of fax data has an unknown code (T.4, Table 2)"));
        }
        bits.at += usize::from(length);
        total += usize::from(run);
        if total > most {
            return Err(bad("a line of fax data is longer than Columns"));
        }
        if run < 64 {
            return Ok(total);
        }
    }
}

/// Adds a changing element. Two at the same place are none.
fn change(line: &mut Vec<usize>, at: usize) {
    if line.last() == Some(&at) {
        line.pop();
    } else {
        line.push(at);
    }
}

/// The index of b1: the first changing element of the reference line to the
/// right of a0 that begins a run of the other colour. `from` is the result
/// for an element further to the left.
fn find_b1(reference: &[usize], from: usize, a0: Option<usize>, black: bool) -> usize {
    let right = |i: usize| a0.is_none_or(|a0| reference[i] > a0);
    let mut i = from.min(reference.len());
    while i > 0 && right(i - 1) {
        i -= 1;
    }
    while i < reference.len() && (!right(i) || (i % 2 == 1) != black) {
        i += 1;
    }
    i
}

fn read_line_1d(bits: &mut BitReader<'_>, columns: usize) -> Result<Vec<usize>> {
    let (mut line, mut at, mut black) = (Vec::new(), 0, false);
    while at < columns {
        at += read_run(bits, black, columns - at)?;
        change(&mut line, at);
        black = !black;
    }
    Ok(line)
}

fn read_line_2d(bits: &mut BitReader<'_>, reference: &[usize], columns: usize) -> Result<Vec<usize>> {
    let mut line = Vec::new();
    // `None` is the place before the first column.
    let mut a0: Option<usize> = None;
    let (mut black, mut index) = (false, 0);
    while a0.unwrap_or(0) < columns {
        index = find_b1(reference, index, a0, black);
        let element = |i: usize| reference.get(i).copied().unwrap_or(columns);
        // T.6, Table 1.
        let code = bits.peek(7);
        let (length, offset) = match code {
            0b100_0000.. => (1, 0),
            0b011_0000.. => (3, 1),
            0b010_0000.. => (3, -1),
            0b001_0000.. => {
                bits.at += 3;
                let start = a0.unwrap_or(0);
                let a1 = start + read_run(bits, black, columns - start)?;
                let a2 = a1 + read_run(bits, !black, columns - a1)?;
                change(&mut line, a1);
                change(&mut line, a2);
                a0 = Some(a2);
                continue;
            }
            0b000_1000.. => {
                bits.at += 4;
                a0 = Some(element(index + 1));
                continue;
            }
            0b000_0110.. => (6, 2),
            0b000_0100.. => (6, -2),
            0b000_0011 => (7, 3),
            0b000_0010 => (7, -3),
            0b000_0001 => {
                return Err(Error::unsupported("7.4.6", "the uncompressed mode of fax data (T.6, 2.3.1)"));
            }
            _ => return Err(bad("a line of fax data has an unknown code (T.6, Table 1)")),
        };
        bits.at += length;
        let a1 = element(index).checked_add_signed(offset).filter(|a1| *a1 <= columns && *a1 >= a0.unwrap_or(0));
        let a1 = a1.ok_or_else(|| bad("a changing element of fax data is outside of its line"))?;
        change(&mut line, a1);
        a0 = Some(a1);
        black = !black;
    }
    Ok(line)
}

/// Reads an end-of-line pattern with the fill before it.
fn read_end_of_line(bits: &mut BitReader<'_>) -> bool {
    match bits.zeros() {
        Some(zeros) if zeros >= 11 => {
            bits.at += zeros + 1;
            true
        }
        _ => false,
    }
}

/// Decodes fax data to rows of whole bytes with one bit for each pixel.
///
/// Data that ends within a line is an error, as are unknown codes; lines
/// are only replaced if [`CcittParams::damaged_rows`] permits it. The
/// uncompressed mode, an option of T.4 and T.6, raises `Unsupported`.
pub fn decode_ccitt(data: &[u8], params: &CcittParams, max_output: usize) -> Result<Vec<u8>> {
    let columns = params.columns as usize;
    if columns == 0 {
        return Err(bad("Columns of CCITTFaxDecode shall be positive (Table 11)"));
    }
    let end_of_line = params.end_of_line && params.k >= 0;
    let mut bits = BitReader::new(data);
    let mut out = Vec::new();
    let mut reference: Vec<usize> = Vec::new();
    let (mut rows, mut damaged, mut after_damage) = (0, 0, false);
    loop {
        let complete = params.rows > 0 && rows >= params.rows;
        if complete && !params.end_of_block {
            break;
        }
        let end = bits.peek(24) == 0x00_1001;
        // Before such a pattern, the fill is part of it.
        if params.byte_align && !end_of_line && !end {
            bits.align();
        }
        let start = bits.at;
        // A pattern that stands alone can only be the rest of an end.
        if read_end_of_line(&mut bits) && params.k < 0 {
            break;
        }
        let two_dimensional = params.k < 0 || (params.k > 0 && !bits.bit());
        if bits.at > start && read_end_of_line(&mut bits) {
            break;
        }
        if bits.zeros().is_none() {
            break;
        }
        let line = match two_dimensional {
            true => read_line_2d(&mut bits, &reference, columns),
            false => read_line_1d(&mut bits, columns),
        };
        let line = match line {
            Ok(_) if bits.is_over() => Err(bad("fax data ends within a line")),
            line => line,
        };
        match line {
            Ok(line) => {
                reference = line;
                after_damage = false;
            }
            // What follows the image is not a line.
            Err(_) if complete => break,
            Err(error) => {
                if !end_of_line || damaged >= params.damaged_rows {
                    return Err(error);
                }
                damaged += 1;
                if after_damage {
                    reference.clear();
                }
                after_damage = true;
                // The next line begins with the next pattern.
                while bits.zeros().is_some_and(|zeros| zeros < 11) {
                    bits.at += bits.zeros().unwrap_or(0) + 1;
                }
            }
        }
        if out.len() + params.row_bytes() > max_output {
            return Err(Error::new(ErrorKind::LimitExceeded, "decoded stream exceeds the size limit"));
        }
        paint(&mut out, &reference, params);
        rows += 1;
    }
    Ok(out)
}

/// Decodes rows of Group 4 data for JBIG2 (ITU-T T.88, 6.2.6): the changing
/// elements of each row, and the number of bytes, with the optional pattern
/// at the end.
pub(crate) fn decode_mmr(data: &[u8], columns: usize, rows: usize) -> Result<(Vec<Vec<usize>>, usize)> {
    let mut bits = BitReader::new(data);
    let mut lines: Vec<Vec<usize>> = Vec::new();
    for _ in 0..rows {
        let line = read_line_2d(&mut bits, lines.last().map_or(&[], Vec::as_slice), columns)?;
        if bits.is_over() {
            return Err(bad("fax data ends within a line"));
        }
        lines.push(line);
    }
    if bits.peek(24) == 0x00_1001 {
        bits.at += 24;
    }
    Ok((lines, bits.at.div_ceil(8)))
}

/// Adds a row with black runs.
fn paint(out: &mut Vec<u8>, line: &[usize], params: &CcittParams) {
    let start = out.len();
    out.resize(start + params.row_bytes(), 0);
    let row = &mut out[start..];
    for run in line.chunks(2) {
        let (from, to) = (run[0], run.get(1).copied().unwrap_or(params.columns as usize));
        if from >= to {
            continue;
        }
        let (first, last) = (from / 8, (to - 1) / 8);
        let (left, right) = (0xFF >> (from % 8), 0xFF << (7 - (to - 1) % 8));
        if first == last {
            row[first] |= left & right;
        } else {
            row[first] |= left;
            row[first + 1..last].fill(0xFF);
            row[last] |= right;
        }
    }
    if !params.black_is_1 {
        row.iter_mut().for_each(|byte| *byte = !*byte);
    }
}

/// The changing elements of a row of packed pixels.
fn changes(row: &[u8], params: &CcittParams) -> Vec<usize> {
    let (mut line, mut before) = (Vec::new(), 0);
    for (i, byte) in row.iter().enumerate() {
        let byte = if params.black_is_1 { *byte } else { !*byte };
        let mut differs = byte ^ (byte >> 1 | before << 7);
        while differs != 0 {
            let bit = differs.leading_zeros() as usize;
            differs &= !(0x80 >> bit);
            let at = i * 8 + bit;
            if at < params.columns as usize {
                line.push(at);
            }
        }
        before = byte & 1;
    }
    line
}

/// The codes of all runs: values and lengths.
fn run_codes(black: bool) -> &'static Vec<(u32, u32)> {
    static CODES: [OnceLock<Vec<(u32, u32)>>; 2] = [OnceLock::new(), OnceLock::new()];
    CODES[usize::from(black)].get_or_init(|| {
        let table = if black { &BLACK } else { &WHITE };
        runs(table).map(|(_, code)| (code_value(code), code.len() as u32)).collect()
    })
}

fn write_run(bits: &mut BitWriter, black: bool, mut run: usize) {
    let codes = run_codes(black);
    let mut put = |index: usize| bits.push(codes[index].0, codes[index].1);
    while run >= 2560 {
        put(63 + 2560 / 64);
        run -= 2560;
    }
    if run >= 64 {
        put(63 + run / 64);
    }
    put(run % 64);
}

fn write_line_1d(bits: &mut BitWriter, line: &[usize], columns: usize) {
    let (mut at, mut black) = (0, false);
    for end in line.iter().copied().chain([columns]) {
        write_run(bits, black, end - at);
        (at, black) = (end, !black);
    }
}

fn write_line_2d(bits: &mut BitWriter, line: &[usize], reference: &[usize], columns: usize) {
    let mut a0: Option<usize> = None;
    // `next` is the index of a1.
    let (mut next, mut index) = (0, 0);
    while a0.unwrap_or(0) < columns {
        let black = next % 2 == 1;
        let element = |line: &[usize], i: usize| line.get(i).copied().unwrap_or(columns);
        index = find_b1(reference, index, a0, black);
        let (a1, b1, b2) = (element(line, next), element(reference, index), element(reference, index + 1));
        if b2 < a1 {
            bits.push(0b0001, 4);
            a0 = Some(b2);
            continue;
        }
        let (code, length) = match a1 as i64 - b1 as i64 {
            0 => (0b1, 1),
            1 => (0b011, 3),
            2 => (0b00_0011, 6),
            3 => (0b000_0011, 7),
            -1 => (0b010, 3),
            -2 => (0b00_0010, 6),
            -3 => (0b000_0010, 7),
            _ => {
                let a2 = element(line, next + 1);
                bits.push(0b001, 3);
                write_run(bits, black, a1 - a0.unwrap_or(0));
                write_run(bits, !black, a2 - a1);
                a0 = Some(a2);
                next += 2;
                continue;
            }
        };
        bits.push(code, length);
        a0 = Some(a1);
        next += 1;
    }
}

/// Encodes rows of whole bytes with one bit for each pixel.
///
/// ```
/// use telchar_filters::{CcittParams, decode_ccitt, encode_ccitt};
///
/// let rows = [0xFF, 0x0F, 0xF0, 0x0F];
/// let params = CcittParams::group4(16, 2);
/// let data = encode_ccitt(&rows, &params).unwrap();
/// assert_eq!(decode_ccitt(&data, &params, 1000).unwrap(), rows);
/// ```
pub fn encode_ccitt(data: &[u8], params: &CcittParams) -> Result<Vec<u8>> {
    let columns = params.columns as usize;
    if columns == 0 || !data.len().is_multiple_of(params.row_bytes()) {
        return Err(bad("the data to encode shall consist of whole rows"));
    }
    if params.rows != 0 && data.len() / params.row_bytes() != params.rows as usize {
        return Err(bad("the data to encode does not have the given number of rows"));
    }
    let mut bits = BitWriter::default();
    let mut reference = Vec::new();
    let tag = u32::from(params.k > 0);
    let end_of_line = params.end_of_line && params.k >= 0;
    for (i, row) in data.chunks_exact(params.row_bytes()).enumerate() {
        let one_dimensional = params.k >= 0 && (params.k == 0 || i % params.k as usize == 0);
        if params.byte_align {
            bits.align_before(if end_of_line { 12 } else { 0 });
        }
        if end_of_line {
            bits.push(1, 12);
        }
        bits.push(u32::from(one_dimensional), tag);
        let line = changes(row, params);
        match one_dimensional {
            true => write_line_1d(&mut bits, &line, columns),
            false => write_line_2d(&mut bits, &line, &reference, columns),
        }
        reference = line;
    }
    if params.end_of_block {
        if params.byte_align && !end_of_line {
            bits.align_before(0);
        }
        // End of facsimile block, or return to control.
        for _ in 0..if params.k < 0 { 2 } else { 6 } {
            bits.push(1, 12);
            bits.push(1, tag);
        }
    }
    Ok(bits.data)
}
