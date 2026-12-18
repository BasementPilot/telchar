//! The file format: boxes around the codestream (T.800, Annex I).

use super::codestream::Size;
use super::{JpxColorSpace, Reader, bad};
use telchar_syntax::Result;

/// The signature box, with which each file begins (I.5.1).
pub(super) const SIGNATURE: [u8; 12] = *b"\0\0\0\x0CjP  \r\n\x87\n";

/// A palette (I.5.3.4).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Palette {
    /// Bits and sign of each column.
    pub(super) columns: Vec<(u8, bool)>,
    /// The values of each column; there is at least one.
    pub(super) entries: Vec<Vec<i32>>,
}

/// What a channel is (I.5.3.6).
#[derive(Debug, Clone, Copy)]
pub(super) struct Definition {
    pub(super) channel: u16,
    pub(super) kind: u16,
    pub(super) association: u16,
}

/// What the boxes say about the image.
#[derive(Debug, Default)]
pub(super) struct Headers {
    pub(super) is_file: bool,
    pub(super) color_spaces: Vec<JpxColorSpace>,
    pub(super) palette: Option<Palette>,
    /// The component of each channel, and the column of the palette.
    pub(super) mapping: Vec<(u16, Option<u8>)>,
    pub(super) definitions: Vec<Definition>,
}

/// Reads a box (I.4): its type and its contents.
fn next_box<'a>(r: &mut Reader<'a>) -> Result<([u8; 4], &'a [u8])> {
    let length = r.u32()?;
    let kind = r.take(4)?;
    let kind = [kind[0], kind[1], kind[2], kind[3]];
    let contents = match length {
        0 => r.take(r.rest().len())?,
        1 => {
            let length = u64::from(r.u32()?) << 32 | u64::from(r.u32()?);
            let length = length.checked_sub(16).ok_or_else(|| bad("a box has an invalid length"))?;
            r.take(usize::try_from(length).unwrap_or(usize::MAX))?
        }
        2..8 => return Err(bad("a box has an invalid length")),
        _ => r.take(length as usize - 8)?,
    };
    Ok((kind, contents))
}

/// Finds the codestream of a file and reads what the boxes before it say.
pub(super) fn split(data: &[u8]) -> Result<(Headers, &[u8])> {
    if data.starts_with(&super::codestream::START) {
        return Ok((Headers::default(), data));
    }
    if !data.starts_with(&SIGNATURE) {
        return Err(bad("this is not JPEG 2000 data"));
    }
    let mut headers = Headers { is_file: true, ..Headers::default() };
    let mut r = Reader(data);
    let (mut header, mut stray) = (None, None);
    while !r.rest().is_empty() {
        match next_box(&mut r)? {
            (kind, contents) if kind == *b"jp2h" => header = Some(contents),
            // Some writers put the Component Mapping box after the header,
            // where it can mean nothing else (I.5.3.5).
            (kind, contents) if kind == *b"cmap" => stray = Some(contents),
            (kind, contents) if kind == *b"jp2c" => {
                headers.read(header.unwrap_or_default(), stray)?;
                return Ok((headers, contents));
            }
            _ => {}
        }
    }
    Err(bad("the JPEG 2000 file has no codestream"))
}

impl Headers {
    /// The Component Mapping box (I.5.3.5).
    fn read_mapping(&mut self, contents: &[u8]) -> Result<()> {
        let mut c = Reader(contents);
        while !c.rest().is_empty() {
            let (component, kind, column) = (c.u16()?, c.u8()?, c.u8()?);
            self.mapping.push((component, (kind == 1).then_some(column)));
        }
        Ok(())
    }

    /// Reads the contents of the JP2 Header box (I.5.3).
    fn read(&mut self, data: &[u8], stray_mapping: Option<&[u8]>) -> Result<()> {
        let mut r = Reader(data);
        // Precedence and approximation of each colour space.
        let mut spaces: Vec<(i8, u8, JpxColorSpace)> = Vec::new();
        while !r.rest().is_empty() {
            let (kind, contents) = next_box(&mut r)?;
            let mut c = Reader(contents);
            match &kind {
                b"colr" => {
                    let (method, precedence, approximation) = (c.u8()?, c.u8()? as i8, c.u8()?);
                    let space = match method {
                        1 => JpxColorSpace::Enumerated(c.u32()?),
                        // 3 is for any kind of input profile, in JPX files.
                        2 | 3 => JpxColorSpace::Icc(c.rest().to_vec()),
                        _ => JpxColorSpace::Other(method),
                    };
                    spaces.push((precedence, approximation, space));
                }
                b"pclr" => {
                    let (count, width) = (usize::from(c.u16()?), usize::from(c.u8()?));
                    if count == 0 || count > 1024 || width == 0 {
                        return Err(bad("the palette has an invalid size"));
                    }
                    let mut columns = Vec::with_capacity(width);
                    for _ in 0..width {
                        let depth = c.u8()?;
                        let bits = (depth & 0x7F) + 1;
                        if bits > 31 {
                            return Err(bad("the palette has an invalid depth"));
                        }
                        columns.push((bits, depth & 0x80 != 0));
                    }
                    let mut entries = vec![Vec::with_capacity(count); width];
                    for _ in 0..count {
                        for ((bits, signed), column) in columns.iter().zip(&mut entries) {
                            let value = c.take(usize::from(bits.div_ceil(8)))?;
                            let value = value.iter().fold(0u32, |v, b| v << 8 | u32::from(*b));
                            // Only the low-order bits count.
                            let unused = 32 - u32::from(*bits);
                            let value = value << unused;
                            column.push(if *signed { value as i32 >> unused } else { (value >> unused) as i32 });
                        }
                    }
                    self.palette = Some(Palette { columns, entries });
                }
                b"cmap" => self.read_mapping(contents)?,
                b"cdef" => {
                    for _ in 0..c.u16()? {
                        let (channel, kind, association) = (c.u16()?, c.u16()?, c.u16()?);
                        self.definitions.push(Definition { channel, kind, association });
                    }
                }
                _ => {}
            }
        }
        if let Some(mapping) = stray_mapping.filter(|_| self.mapping.is_empty() && self.palette.is_some()) {
            self.read_mapping(mapping)?;
        }
        if self.palette.is_some() == self.mapping.is_empty() {
            return Err(bad("a palette and a component mapping need each other"));
        }
        // An approximation of 0 is not specified, 1 is exact, and more is worse.
        spaces.sort_by_key(|(precedence, approximation, _)| {
            (std::cmp::Reverse(*precedence), if *approximation == 0 { 1 } else { *approximation })
        });
        self.color_spaces = spaces.into_iter().map(|(_, _, space)| space).collect();
        Ok(())
    }
}

/// Makes a file from a codestream and the number of its colour space.
pub(super) fn wrap(codestream: &[u8], size: &Size, color_space: u32) -> Vec<u8> {
    let make = |kind: &[u8; 4], contents: &[u8]| {
        let mut data = (contents.len() as u32 + 8).to_be_bytes().to_vec();
        data.extend_from_slice(kind);
        data.extend_from_slice(contents);
        data
    };
    let depth = |c: &super::codestream::Component| (c.bits - 1) | if c.signed { 0x80 } else { 0 };
    let depths: Vec<u8> = size.components.iter().map(depth).collect();
    let is_equal = depths.iter().all(|d| *d == depths[0]);
    let mut header = size.image.height().to_be_bytes().to_vec();
    header.extend_from_slice(&size.image.width().to_be_bytes());
    header.extend_from_slice(&(depths.len() as u16).to_be_bytes());
    header.extend_from_slice(&[if is_equal { depths[0] } else { 0xFF }, 7, 0, 0]);
    let mut headers = make(b"ihdr", &header);
    if !is_equal {
        headers.extend(make(b"bpcc", &depths));
    }
    let mut color = vec![1, 0, 0];
    color.extend_from_slice(&color_space.to_be_bytes());
    headers.extend(make(b"colr", &color));
    let mut file = SIGNATURE.to_vec();
    file.extend(make(b"ftyp", b"jp2 \0\0\0\0jp2 "));
    file.extend(make(b"jp2h", &headers));
    // Zero: the codestream goes on up to the end, whatever its length.
    file.extend_from_slice(b"\0\0\0\0jp2c");
    file.extend_from_slice(codestream);
    file
}
