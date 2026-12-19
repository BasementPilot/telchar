//! DCTDecode (ISO 32000-2 7.4.8): JPEG images according to ITU-T T.81 |
//! ISO/IEC 10918-1, baseline and progressive. Extended sequential images with
//! Huffman codes and 8 bits only differ by their number of tables and are
//! decoded as well. PDF permits no other processes of T.81.
//!
//! Clauses and annexes in comments of this module are those of T.81.

use telchar_syntax::{Dictionary, Error, ErrorKind, Object, Result};

/// The most scans of an image. Each can take time without taking data.
const MOST_SCANS: usize = 1000;

/// The position of each coefficient of the zigzag sequence (Figure A.6).
pub(crate) const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54,
    47, 55, 62, 63,
];

fn bad(message: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("JPEG: {message}"))
}

fn unsupported(message: &str) -> Error {
    Error::unsupported("7.4.8", message)
}

fn early() -> Error {
    bad("the data end too early")
}

/// A decoded JPEG image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JpegSamples {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Samples of each pixel, 1 to 4.
    pub components: usize,
    /// One byte for each sample, pixel by pixel.
    pub samples: Vec<u8>,
}

/// A Huffman table (Annex C), with the codes of up to 9 bits in a table.
#[derive(Clone)]
struct Huffman {
    /// Length and value for the next 9 bits; length 0 if the code is longer.
    short: Vec<(u8, u8)>,
    /// For each length, the end of the codes as 16 bits, and what leads from a
    /// code to the index of its value.
    ends: [(u32, i32); 17],
    values: Vec<u8>,
}

impl Huffman {
    const SHORT: usize = 9;

    fn new(counts: &[u8], values: &[u8]) -> Result<Self> {
        let mut short = vec![(0, 0); 1 << Self::SHORT];
        let mut ends = [(0, 0); 17];
        let (mut code, mut index) = (0u32, 0usize);
        for (length, count) in (1..=16).zip(counts) {
            let count = usize::from(*count);
            if code + count as u32 > 1 << length {
                return Err(bad("a Huffman table has too many codes"));
            }
            ends[length].1 = index as i32 - code as i32;
            for value in &values[index..index + count] {
                if length <= Self::SHORT {
                    let first = (code as usize) << (Self::SHORT - length);
                    short[first..first + (1 << (Self::SHORT - length))].fill((length as u8, *value));
                }
                code += 1;
            }
            index += count;
            ends[length].0 = code << (16 - length);
            code <<= 1;
        }
        Ok(Self { short, ends, values: values.to_vec() })
    }
}

/// The bits of the entropy-coded data up to the next marker (F.2.2.5).
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    /// The next bits, from the highest one.
    next: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at, next: 0, count: 0 }
    }

    fn fill(&mut self) {
        while self.count <= 56 {
            let Some(&byte) = self.data.get(self.at) else { return };
            if byte == 0xFF {
                if self.data.get(self.at + 1) != Some(&0) {
                    return;
                }
                self.at += 1;
            }
            self.at += 1;
            self.next |= u64::from(byte) << (56 - self.count);
            self.count += 8;
        }
    }

    fn skip(&mut self, count: u32) -> Result<()> {
        self.count = self.count.checked_sub(count).ok_or_else(early)?;
        self.next <<= count;
        Ok(())
    }

    /// Up to 16 bits (F.2.2.4).
    fn receive(&mut self, count: u32) -> Result<i32> {
        if count == 0 {
            return Ok(0);
        }
        if self.count < count {
            self.fill();
        }
        let value = (self.next >> (64 - count)) as i32;
        self.skip(count)?;
        Ok(value)
    }

    fn bit(&mut self) -> Result<bool> {
        Ok(self.receive(1)? == 1)
    }

    /// A value with a sign in a category (F.2.2.1, EXTEND).
    fn signed(&mut self, category: u8) -> Result<i32> {
        let category = u32::from(category);
        if category == 0 {
            return Ok(0);
        }
        let value = self.receive(category)?;
        Ok(if value < 1 << (category - 1) { value - (1 << category) + 1 } else { value })
    }

    /// F.2.2.3.
    fn decode(&mut self, table: &Huffman) -> Result<u8> {
        if self.count < 16 {
            self.fill();
        }
        let (length, value) = table.short[(self.next >> (64 - Huffman::SHORT)) as usize];
        if length > 0 {
            self.skip(length.into())?;
            return Ok(value);
        }
        let bits = (self.next >> 48) as u32;
        for (length, (end, offset)) in table.ends.iter().enumerate().skip(Huffman::SHORT + 1) {
            if bits < *end {
                let code = (bits >> (16 - length)) as i32;
                self.skip(length as u32)?;
                return table.values.get((code + offset) as usize).copied().ok_or_else(|| bad("a code is invalid"));
            }
        }
        Err(if self.count < 16 { early() } else { bad("a code is not in the Huffman table") })
    }

    /// The position of the next marker.
    fn marker(&self) -> Option<usize> {
        next_marker(self.data, self.at)
    }
}

/// The position of a marker in or after entropy-coded data.
fn next_marker(data: &[u8], from: usize) -> Option<usize> {
    let rest = data.get(from..)?;
    rest.windows(2).position(|w| w[0] == 0xFF && !matches!(w[1], 0 | 0xFF)).map(|i| from + i)
}

/// A component of the frame (B.2.2).
struct Component {
    id: u8,
    /// Sampling factors.
    h: usize,
    v: usize,
    /// The selector of its quantization table, and the table once it is used.
    selector: u8,
    quantization: Option<[u16; 64]>,
    /// The size in samples (A.1.1) and in blocks, with those that only fill
    /// the last MCUs.
    size: (usize, usize),
    blocks: (usize, usize),
    /// Quantized coefficients in zigzag order.
    coefficients: Vec<[i16; 64]>,
    /// How many low-order bits of each coefficient are still missing; `None`
    /// if there was no scan with it.
    missing: [Option<u8>; 64],
}

struct Frame {
    progressive: bool,
    width: usize,
    height: usize,
    /// The greatest sampling factors.
    h: usize,
    v: usize,
    components: Vec<Component>,
}

impl Frame {
    /// `lines` is the height from a `DNL` segment.
    fn new(header: &[u8], progressive: bool, lines: Option<u16>, max_output: usize) -> Result<Self> {
        let [precision, y1, y0, x1, x0, count, specification @ ..] = header else {
            return Err(bad("the frame header is too short"));
        };
        match precision {
            8 => {}
            12 => return Err(unsupported("DCTDecode delivers 8 bits for each sample, the JPEG image has 12")),
            _ => return Err(bad("the precision is invalid")),
        }
        let height = usize::from(lines.unwrap_or(u16::from_be_bytes([*y1, *y0])));
        let width = usize::from(u16::from_be_bytes([*x1, *x0]));
        if width == 0 || height == 0 {
            return Err(bad("the image is empty"));
        }
        let count = usize::from(*count);
        if !(1..=4).contains(&count) || specification.len() != 3 * count {
            return Err(bad("the number of components is invalid"));
        }
        let output = (width * height).checked_mul(count);
        if output.is_none_or(|size| size > max_output) {
            return Err(Error::new(ErrorKind::LimitExceeded, "the JPEG image exceeds the size limit"));
        }
        let factors = |c: &[u8; 3]| (usize::from(c[1] >> 4), usize::from(c[1] & 15));
        let specification = specification.as_chunks::<3>().0.iter();
        let (mut h, mut v) = (1, 1);
        for (a, b) in specification.clone().map(factors) {
            if !(1..=4).contains(&a) || !(1..=4).contains(&b) {
                return Err(bad("a sampling factor is invalid"));
            }
            (h, v) = (h.max(a), v.max(b));
        }
        let mut components: Vec<Component> = Vec::with_capacity(count);
        for c in specification {
            if components.iter().any(|other| other.id == c[0]) {
                return Err(bad("two components have the same identifier"));
            }
            let (own_h, own_v) = factors(c);
            let size = ((width * own_h).div_ceil(h), (height * own_v).div_ceil(v));
            let blocks = (width.div_ceil(8 * h) * own_h, height.div_ceil(8 * v) * own_v);
            components.push(Component {
                id: c[0],
                h: own_h,
                v: own_v,
                selector: c[2],
                quantization: None,
                size,
                blocks,
                coefficients: vec![[0; 64]; blocks.0 * blocks.1],
                missing: [None; 64],
            });
        }
        Ok(Self { progressive, width, height, h, v, components })
    }
}

/// What a scan codes (B.2.3).
struct Scan<'a> {
    first: usize,
    last: usize,
    refine: bool,
    low: u8,
    /// The index of each component, and its tables for DC and AC coefficients.
    parts: Vec<(usize, Option<&'a Huffman>, Option<&'a Huffman>)>,
}

#[derive(Default)]
struct Tables {
    quantization: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    /// MCUs between restart markers, or 0.
    restart: usize,
}

impl Tables {
    /// B.2.4.1.
    fn read_quantization(&mut self, mut segment: &[u8]) -> Result<()> {
        while let [head, rest @ ..] = segment {
            let size = match head >> 4 {
                0 => 1,
                1 => 2,
                _ => return Err(bad("the precision of a quantization table is invalid")),
            };
            let target = self.quantization.get_mut(usize::from(head & 15));
            let target = target.ok_or_else(|| bad("the number of a quantization table is invalid"))?;
            let (values, rest) = rest.split_at_checked(64 * size).ok_or_else(early)?;
            let mut table = [0u16; 64];
            for (to, from) in table.iter_mut().zip(values.chunks_exact(size)) {
                *to = from.iter().fold(0, |v, b| v << 8 | u16::from(*b));
            }
            *target = Some(table);
            segment = rest;
        }
        Ok(())
    }

    /// B.2.4.2.
    fn read_huffman(&mut self, mut segment: &[u8]) -> Result<()> {
        while let [head, rest @ ..] = segment {
            let tables = match head >> 4 {
                0 => &mut self.dc,
                1 => &mut self.ac,
                _ => return Err(bad("the class of a Huffman table is invalid")),
            };
            let target = tables.get_mut(usize::from(head & 15));
            let target = target.ok_or_else(|| bad("the number of a Huffman table is invalid"))?;
            let (counts, rest) = rest.split_at_checked(16).ok_or_else(early)?;
            let total = counts.iter().map(|c| usize::from(*c)).sum();
            let (values, rest) = rest.split_at_checked(total).ok_or_else(early)?;
            *target = Some(Huffman::new(counts, values)?);
            segment = rest;
        }
        Ok(())
    }

    /// Reads the header of a scan, and checks it against those before it.
    fn scan(&self, header: &[u8], frame: &mut Frame) -> Result<Scan<'_>> {
        let invalid = || bad("a scan header is invalid");
        let (count, rest) = header.split_first().ok_or_else(invalid)?;
        let count = usize::from(*count);
        if !(1..=4).contains(&count) || rest.len() != 2 * count + 3 {
            return Err(invalid());
        }
        let (selectors, rest) = rest.split_at(2 * count);
        let (first, last, refine, low) = if frame.progressive {
            let (first, last) = (usize::from(rest[0]), usize::from(rest[1]));
            let (high, low) = (rest[2] >> 4, rest[2] & 15);
            // G.1.1.1.1: DC coefficients have scans of their own, and only
            // these can have several components.
            let band = if first == 0 { last == 0 } else { first <= last && last < 64 && count == 1 };
            if !band || low > 13 || (high != 0 && high != low + 1) {
                return Err(invalid());
            }
            (first, last, high != 0, low)
        } else {
            (0, 63, false, 0)
        };
        let mut parts: Vec<(usize, _, _)> = Vec::with_capacity(count);
        for selector in selectors.as_chunks::<2>().0 {
            let index = frame.components.iter().position(|c| c.id == selector[0]).ok_or_else(invalid)?;
            if parts.iter().any(|p| p.0 == index) {
                return Err(invalid());
            }
            let component = &mut frame.components[index];
            for missing in &mut component.missing[first..=last] {
                // G.1.1.1.2: each scan adds one bit.
                if *missing != refine.then_some(low + 1) {
                    return Err(bad("the scans of the image do not fit together"));
                }
                *missing = Some(low);
            }
            if component.quantization.is_none() {
                let table = self.quantization.get(usize::from(component.selector)).copied().flatten();
                component.quantization = Some(table.ok_or_else(|| bad("a quantization table is missing"))?);
            }
            let dc = table(&self.dc, selector[1] >> 4);
            let ac = table(&self.ac, selector[1] & 15);
            if (dc.is_none() && first == 0 && !refine) || (ac.is_none() && last > 0) {
                return Err(bad("a Huffman table is missing"));
            }
            parts.push((index, dc, ac));
        }
        // B.2.3.
        let units: usize = parts.iter().map(|p| frame.components[p.0].h * frame.components[p.0].v).sum();
        if count > 1 && units > 10 {
            return Err(bad("a scan has too many blocks in an MCU"));
        }
        Ok(Scan { first, last, refine, low, parts })
    }
}

fn table(tables: &[Option<Huffman>; 4], number: u8) -> Option<&Huffman> {
    tables.get(usize::from(number))?.as_ref()
}

impl Scan<'_> {
    /// Decodes the scan, which begins at `at`. Returns the position behind it.
    fn decode(&self, frame: &mut Frame, data: &[u8], at: usize, restart: usize) -> Result<usize> {
        // A.2: one component alone has no blocks that only fill MCUs.
        let alone = self.parts.len() == 1;
        let (columns, rows) = if alone {
            let (width, height) = frame.components[self.parts[0].0].size;
            (width.div_ceil(8), height.div_ceil(8))
        } else {
            (frame.width.div_ceil(8 * frame.h), frame.height.div_ceil(8 * frame.v))
        };
        let total = columns * rows;
        let mut bits = Bits::new(data, at);
        let mut predictions = [0i32; 4];
        let mut run = 0u32;
        let mut expected = 0u8;
        let mut mcu = 0;
        while mcu < total {
            if restart > 0 && mcu > 0 && mcu % restart == 0 {
                // F.2.1.3.1, G.1.2.2: everything starts again.
                let marker = bits.marker().ok_or_else(early)?;
                if data[marker + 1] != 0xD0 + expected {
                    return Err(bad("a restart marker is missing"));
                }
                expected = (expected + 1) % 8;
                bits = Bits::new(data, marker + 2);
                predictions = [0; 4];
                run = 0;
            }
            let (x, y) = (mcu % columns, mcu / columns);
            for ((index, dc, ac), prediction) in self.parts.iter().zip(&mut predictions) {
                let component = &mut frame.components[*index];
                let (h, v) = if alone { (1, 1) } else { (component.h, component.v) };
                for block in 0..h * v {
                    let at = (y * v + block / h) * component.blocks.0 + x * h + block % h;
                    let block = &mut component.coefficients[at];
                    if frame.progressive {
                        self.progressive_block(&mut bits, block, *dc, *ac, prediction, &mut run)?;
                    } else {
                        sequential_block(&mut bits, block, *dc, *ac, prediction)?;
                    }
                }
            }
            mcu += 1;
            if run > 0 && !self.refine && self.first > 0 {
                // Blocks without coefficients need no visit.
                let until = if restart > 0 { (mcu.div_ceil(restart) * restart).min(total) } else { total };
                let skipped = (until - mcu).min(run as usize);
                mcu += skipped;
                run -= skipped as u32;
            }
        }
        Ok(bits.marker().unwrap_or(data.len()))
    }

    fn progressive_block(
        &self,
        bits: &mut Bits<'_>,
        block: &mut [i16; 64],
        dc: Option<&Huffman>,
        ac: Option<&Huffman>,
        prediction: &mut i32,
        run: &mut u32,
    ) -> Result<()> {
        let missing = || bad("a Huffman table is missing");
        if self.first == 0 {
            if self.refine {
                if bits.bit()? {
                    block[0] |= 1 << self.low;
                }
            } else {
                dc_difference(bits, dc.ok_or_else(missing)?, prediction)?;
                block[0] = scaled(*prediction, self.low);
            }
            return Ok(());
        }
        let ac = ac.ok_or_else(missing)?;
        if self.refine {
            return self.refine_block(bits, block, ac, run);
        }
        // G.1.2.2.
        if *run > 0 {
            *run -= 1;
            return Ok(());
        }
        let mut k = self.first;
        while k <= self.last {
            let code = bits.decode(ac)?;
            let (zeros, category) = (code >> 4, code & 15);
            if category == 0 {
                if zeros < 15 {
                    *run = (1 << zeros) - 1 + bits.receive(zeros.into())? as u32;
                    break;
                }
                k += 16;
                continue;
            }
            k += usize::from(zeros);
            let value = bits.signed(category)?;
            if k > self.last {
                return Err(bad("a block has too many coefficients"));
            }
            block[k] = scaled(value, self.low);
            k += 1;
        }
        Ok(())
    }

    /// Adds a bit to the coefficients of a band (G.1.2.3).
    fn refine_block(&self, bits: &mut Bits<'_>, block: &mut [i16; 64], ac: &Huffman, run: &mut u32) -> Result<()> {
        let unit = 1i16 << self.low;
        let correct = |bits: &mut Bits<'_>, value: &mut i16| -> Result<()> {
            if bits.bit()? {
                *value = value.saturating_add(if *value < 0 { -unit } else { unit });
            }
            Ok(())
        };
        let mut k = self.first;
        if *run == 0 {
            while k <= self.last {
                let code = bits.decode(ac)?;
                let (mut zeros, category) = (code >> 4, code & 15);
                let new = match category {
                    0 if zeros < 15 => {
                        // This block is part of the run.
                        *run = (1 << zeros) + bits.receive(zeros.into())? as u32;
                        break;
                    }
                    0 => 0,
                    1 if bits.bit()? => unit,
                    1 => -unit,
                    _ => return Err(bad("a new coefficient in a later scan shall be 1 or -1")),
                };
                loop {
                    let Some(value) = block[..=self.last].get_mut(k) else {
                        if new != 0 {
                            return Err(bad("a block has too many coefficients"));
                        }
                        break;
                    };
                    k += 1;
                    if *value != 0 {
                        correct(bits, value)?;
                    } else if zeros == 0 {
                        *value = new;
                        break;
                    } else {
                        zeros -= 1;
                    }
                }
            }
        }
        if *run > 0 {
            for value in block[..=self.last].iter_mut().skip(k).filter(|v| **v != 0) {
                correct(bits, value)?;
            }
            *run -= 1;
        }
        Ok(())
    }
}

fn scaled(value: i32, low: u8) -> i16 {
    (value << low).clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

/// F.2.2.1.
fn dc_difference(bits: &mut Bits<'_>, table: &Huffman, prediction: &mut i32) -> Result<()> {
    let category = bits.decode(table)?;
    if category > 15 {
        return Err(bad("a DC coefficient is too large"));
    }
    let value = *prediction + bits.signed(category)?;
    *prediction = value.clamp(i16::MIN.into(), i16::MAX.into());
    Ok(())
}

/// F.2.2.1 and F.2.2.2.
fn sequential_block(
    bits: &mut Bits<'_>,
    block: &mut [i16; 64],
    dc: Option<&Huffman>,
    ac: Option<&Huffman>,
    prediction: &mut i32,
) -> Result<()> {
    let (Some(dc), Some(ac)) = (dc, ac) else { return Err(bad("a Huffman table is missing")) };
    dc_difference(bits, dc, prediction)?;
    block[0] = *prediction as i16;
    let mut k = 1;
    while k < 64 {
        let code = bits.decode(ac)?;
        let (zeros, category) = (usize::from(code >> 4), code & 15);
        if category == 0 {
            if zeros < 15 {
                break;
            }
            k += 16;
            continue;
        }
        k += zeros;
        let value = bits.signed(category)?;
        *block.get_mut(k).ok_or_else(|| bad("a block has too many coefficients"))? = value as i16;
        k += 1;
    }
    Ok(())
}

/// Half of the inverse DCT (A.3.3): the factor of each frequency at the first
/// four places; the others follow from the symmetry.
fn cosines() -> [[f32; 8]; 4] {
    std::array::from_fn(|x| {
        std::array::from_fn(|u| {
            let angle = (2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / 16.0;
            let scale = if u == 0 { std::f64::consts::FRAC_1_SQRT_2 } else { 1.0 };
            (angle.cos() * scale / 2.0) as f32
        })
    })
}

type Block = [[f32; 8]; 8];

/// The inverse DCT down all columns.
fn inverse(from: &Block, cosines: &[[f32; 8]; 4]) -> Block {
    let mut to = [[0.0; 8]; 8];
    for (x, factors) in cosines.iter().enumerate() {
        let (mut even, mut odd) = ([0.0; 8], [0.0; 8]);
        for u in 0..4 {
            for i in 0..8 {
                even[i] += factors[2 * u] * from[2 * u][i];
                odd[i] += factors[2 * u + 1] * from[2 * u + 1][i];
            }
        }
        for i in 0..8 {
            to[x][i] = even[i] + odd[i];
            to[7 - x][i] = even[i] - odd[i];
        }
    }
    to
}

fn transposed(block: &Block) -> Block {
    std::array::from_fn(|y| std::array::from_fn(|x| block[x][y]))
}

/// The samples of a component, with those of whole blocks.
fn plane(component: &Component, cosines: &[[f32; 8]; 4]) -> Vec<u8> {
    let stride = component.blocks.0 * 8;
    let mut plane = vec![0; stride * component.blocks.1 * 8];
    let table = component.quantization.unwrap_or([0; 64]);
    for (index, coefficients) in component.coefficients.iter().enumerate() {
        let at = index / component.blocks.0 * 8 * stride + index % component.blocks.0 * 8;
        let rows = plane[at..].chunks_mut(stride).take(8);
        // A.3.1, A.3.4: dequantization, level shift, rounding. The conversion
        // to u8 limits the values.
        let byte = |v: f32| (v + 128.5) as u8;
        if coefficients[1..].iter().all(|v| *v == 0) {
            let value = byte(f32::from(coefficients[0]) * f32::from(table[0]) / 8.0);
            rows.for_each(|row| row[..8].fill(value));
            continue;
        }
        let mut block = [[0.0; 8]; 8];
        for ((value, step), place) in coefficients.iter().zip(&table).zip(&ZIGZAG) {
            block[usize::from(place / 8)][usize::from(place % 8)] = f32::from(*value) * f32::from(*step);
        }
        let columns = inverse(&block, cosines);
        let samples = transposed(&inverse(&transposed(&columns), cosines));
        for (row, values) in rows.zip(&samples) {
            row[..8].iter_mut().zip(values).for_each(|(to, v)| *to = byte(*v));
        }
    }
    plane
}

/// Where the samples of a component with a sampling factor are for a pixel:
/// two neighbours, and the weight of the second one in parts of `2 * most`.
/// Samples are in the middle of the pixels that they stand for (A.1.1 leaves
/// this open; it is what JFIF files and other decoders do).
fn places(count: usize, own: usize, most: usize, size: usize) -> Vec<(u32, u32, i32)> {
    let last = size as i64 - 1;
    let parts = 2 * most as i64;
    let place = |x: usize| {
        let at = (2 * x as i64 + 1) * own as i64 - most as i64;
        let (first, weight) = (at.div_euclid(parts), at.rem_euclid(parts));
        (first.clamp(0, last) as u32, (first + 1).clamp(0, last) as u32, weight as i32)
    };
    (0..count).map(place).collect()
}

impl Frame {
    /// The pixels of the image. `transform`: whether luminance and chrominance
    /// become RGB, and the first three of four components CMY.
    fn pixels(mut self, transform: bool) -> JpegSamples {
        let cosines = cosines();
        let count = self.components.len();
        let mut samples = vec![0u8; self.width * self.height * count];
        for (c, component) in self.components.iter_mut().enumerate() {
            let plane = plane(component, &cosines);
            component.coefficients = Vec::new();
            let stride = component.blocks.0 * 8;
            let rows = samples.chunks_mut(self.width * count);
            if (component.h, component.v) == (self.h, self.v) {
                for (to, from) in rows.zip(plane.chunks(stride)) {
                    to[c..].iter_mut().step_by(count).zip(from).for_each(|(to, from)| *to = *from);
                }
                continue;
            }
            let columns = places(self.width, component.h, self.h, component.size.0);
            let lines = places(self.height, component.v, self.v, component.size.1);
            let (across, down) = (2 * self.h as i32, 2 * self.v as i32);
            let total = across * down;
            let mut mixed = vec![0i32; component.size.0];
            for (to, (first, second, weight)) in rows.zip(&lines) {
                let line = |y: &u32| &plane[*y as usize * stride..];
                for ((m, a), b) in mixed.iter_mut().zip(line(first)).zip(line(second)) {
                    *m = i32::from(*a) * (down - weight) + i32::from(*b) * weight;
                }
                for (to, (a, b, weight)) in to[c..].iter_mut().step_by(count).zip(&columns) {
                    let sum = mixed[*a as usize] * (across - weight) + mixed[*b as usize] * weight;
                    *to = ((sum + total / 2) / total) as u8;
                }
            }
        }
        if transform && count >= 3 {
            for pixel in samples.chunks_exact_mut(count) {
                let rgb = ycc_to_rgb([pixel[0], pixel[1], pixel[2]]);
                // Table 13: CMYK is the complement of RGB.
                let rgb = if count == 4 { rgb.map(|v| 255 - v) } else { rgb };
                pixel[..3].copy_from_slice(&rgb);
            }
        }
        JpegSamples { width: self.width as u32, height: self.height as u32, components: count, samples }
    }
}

/// The transformation of ITU-R BT.601 for the whole range of values.
fn ycc_to_rgb([y, b, r]: [u8; 3]) -> [u8; 3] {
    let (y, b, r) = (i32::from(y) << 16, i32::from(b) - 128, i32::from(r) - 128);
    let byte = |v: i32| ((v + 0x8000) >> 16).clamp(0, 255) as u8;
    // 1.402, 0.344136, 0.714136 and 1.772, times 65536.
    [byte(y + 91_881 * r), byte(y - 22_553 * b - 46_802 * r), byte(y + 116_130 * b)]
}

/// The entry `ColorTransform` of the filter parameters (Table 13).
pub fn jpeg_color_transform(params: Option<&Dictionary>) -> Result<Option<bool>> {
    match params.and_then(|d| d.get("ColorTransform")) {
        None | Some(Object::Null) => Ok(None),
        Some(Object::Integer(0)) => Ok(Some(false)),
        Some(Object::Integer(1)) => Ok(Some(true)),
        Some(_) => Err(bad("ColorTransform shall be 0 or 1 (Table 13)")),
    }
}

/// Decodes a JPEG image. `color_transform` is the entry `ColorTransform` of
/// the filter parameters (Table 13), which counts if the image has no marker of
/// Adobe. Without both, three components become RGB, and others stay.
///
/// `max_output` limits the size of the samples in bytes.
pub fn decode_jpeg(data: &[u8], color_transform: Option<bool>, max_output: usize) -> Result<JpegSamples> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return Err(bad("the data do not begin with an image"));
    }
    let mut tables = Tables::default();
    let mut frame: Option<Frame> = None;
    let mut header: Option<(&[u8], bool)> = None;
    let mut adobe = None;
    let mut scans = 0;
    let mut at = 2;
    let ended = loop {
        let Some(marker) = next_marker(data, at) else { break false };
        // Between segments, there can only be fill bytes.
        if scans == 0 && data[at..marker].iter().any(|b| *b != 0xFF) {
            return Err(bad("a marker is missing"));
        }
        let code = data[marker + 1];
        at = marker + 2;
        match code {
            0xD9 => break true,
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let length = data.get(at..at + 2).map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])));
        let Some(length) = length else { break false };
        let segment = data.get(at + 2..at + length).ok_or_else(|| bad("a segment has an invalid length"))?;
        at += length;
        match code {
            0xC0..=0xC2 => {
                if header.is_some() {
                    return Err(bad("there is more than one frame"));
                }
                header = Some((segment, code == 0xC2));
            }
            0xC4 => tables.read_huffman(segment)?,
            0xDB => tables.read_quantization(segment)?,
            0xDD => {
                let &[high, low] = segment else { return Err(bad("the restart interval is invalid")) };
                tables.restart = usize::from(u16::from_be_bytes([high, low]));
            }
            0xC3 | 0xC5..=0xCF | 0xDE | 0xDF => {
                return Err(unsupported(
                    "DCTDecode only permits baseline and progressive JPEG images with Huffman codes",
                ));
            }
            0xEE if segment.starts_with(b"Adobe") => adobe = segment.get(11).copied().or(adobe),
            0xDA => {
                let frame = match &mut frame {
                    Some(frame) => frame,
                    none => {
                        let (header, progressive) = header.ok_or_else(|| bad("there is no frame header"))?;
                        none.insert(Frame::new(header, progressive, lines(data, at), max_output)?)
                    }
                };
                scans += 1;
                if scans > MOST_SCANS {
                    return Err(Error::new(ErrorKind::LimitExceeded, "the JPEG image has too many scans"));
                }
                let scan = tables.scan(segment, frame)?;
                at = scan.decode(frame, data, at, tables.restart)?;
            }
            _ => {}
        }
    };
    let frame = frame.ok_or_else(|| bad("there is no image"))?;
    // Scans that improve the image can be absent, but not cut off.
    let complete = |c: &Component| c.missing.iter().all(|m| *m == Some(0));
    if frame.components.iter().any(|c| c.missing[0].is_none() || (!ended && !complete(c))) {
        return Err(early());
    }
    let transform = adobe.map_or(color_transform.unwrap_or(frame.components.len() == 3), |code| code != 0);
    Ok(frame.pixels(transform))
}

/// The number of lines from a `DNL` segment after the first scan (B.2.5),
/// which begins at `at`.
fn lines(data: &[u8], mut at: usize) -> Option<u16> {
    loop {
        at = next_marker(data, at)?;
        match data.get(at + 1..)? {
            [0xD0..=0xD7, ..] => at += 2,
            [0xDC, 0, 4, high, low, ..] => return Some(u16::from_be_bytes([*high, *low])),
            _ => return None,
        }
    }
}
