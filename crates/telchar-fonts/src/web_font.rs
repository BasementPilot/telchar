//! Web fonts: WOFF 1.0 and WOFF 2.0 (W3C), which are compressed TrueType and
//! OpenType fonts. They are unpacked before anything else reads them.

use crate::reader::{Reader, font_error, u16_at};
use crate::subset::assemble;
use std::collections::BTreeMap;
use telchar_filters::{decode_brotli, decode_zlib};
use telchar_syntax::{Error, ErrorKind, Result};

/// The largest size of a font that is unpacked.
const MAX_SIZE: usize = 256 * 1024 * 1024;

/// The tables that WOFF 2.0 gives a number (section 4.1).
const KNOWN: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf", b"loca",
    b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT", b"VDMX", b"vhea",
    b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC", b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL",
    b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar",
    b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];

type Tables = BTreeMap<[u8; 4], Vec<u8>>;

/// What a web font contains.
pub(crate) enum Unpacked {
    /// One font as an sfnt file.
    Font(Vec<u8>),
    /// A collection; its fonts need a number.
    Collection,
}

/// Unpacks a web font; `None` if the data are none. Of a collection, it is the
/// font with the number `index`.
pub(crate) fn unpack(data: &[u8], index: Option<usize>) -> Result<Option<Unpacked>> {
    match data.first_chunk() {
        Some(b"wOFF") => Ok(Some(Unpacked::Font(unpack_woff(data)?))),
        Some(b"wOF2") => unpack_woff2(data, index).map(Some),
        _ => Ok(None),
    }
}

fn too_large() -> Error {
    Error::new(ErrorKind::LimitExceeded, "font: the unpacked web font is too large")
}

fn tag(r: &mut Reader<'_>) -> Result<[u8; 4]> {
    r.bytes(4)?.try_into().map_err(|_| font_error("tag"))
}

fn finish(tables: Tables) -> Vec<u8> {
    assemble(&tables.into_iter().collect::<Vec<_>>())
}

/// WOFF 1.0: each table is compressed on its own (section 5).
fn unpack_woff(data: &[u8]) -> Result<Vec<u8>> {
    let mut r = Reader::at(data, 12);
    let count = r.u16()?;
    r.skip(30)?;
    let mut tables = Tables::new();
    let mut size = 0usize;
    for _ in 0..count {
        let tag = tag(&mut r)?;
        let (offset, packed, length) = (r.u32()? as usize, r.u32()? as usize, r.u32()? as usize);
        r.skip(4)?;
        size = size.saturating_add(length);
        if size > MAX_SIZE {
            return Err(too_large());
        }
        let part = offset.checked_add(packed).and_then(|end| data.get(offset..end));
        let part = part.ok_or_else(|| font_error("a table of the WOFF file extends beyond it"))?;
        let table = match packed.cmp(&length) {
            std::cmp::Ordering::Less => decode_zlib(part, length)?,
            std::cmp::Ordering::Equal => part.to_vec(),
            std::cmp::Ordering::Greater => return Err(font_error("a table of the WOFF file is larger than unpacked")),
        };
        if table.len() != length {
            return Err(font_error("a table of the WOFF file has another length"));
        }
        if tables.insert(tag, table).is_some() {
            return Err(font_error("the WOFF file has a table twice"));
        }
    }
    check_head(&tables)?;
    Ok(finish(tables))
}

/// `assemble` writes into this table.
fn check_head(tables: &Tables) -> Result<()> {
    match tables.get(b"head") {
        Some(head) if head.len() >= 54 => Ok(()),
        _ => Err(font_error("the web font has no table 'head'")),
    }
}

/// A number of one to five bytes (WOFF 2.0, 3.1).
fn read_base128(r: &mut Reader<'_>) -> Result<usize> {
    let mut value = 0u32;
    for i in 0..5 {
        let byte = r.bytes(1)?[0];
        if i == 0 && byte == 0x80 || value >> 25 != 0 {
            break;
        }
        value = value << 7 | u32::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            return Ok(value as usize);
        }
    }
    Err(font_error("wrong number in the WOFF2 file"))
}

/// A number of one to three bytes (WOFF 2.0, 3.1).
fn read_short(r: &mut Reader<'_>) -> Result<usize> {
    Ok(match r.bytes(1)?[0] {
        253 => usize::from(r.u16()?),
        254 => 506 + usize::from(r.bytes(1)?[0]),
        255 => 253 + usize::from(r.bytes(1)?[0]),
        byte => usize::from(byte),
    })
}

/// A table in the directory of a WOFF2 file.
struct Entry {
    tag: [u8; 4],
    /// Whether it has another form than in a font file.
    is_transformed: bool,
    /// Its length in a font file.
    length: usize,
    /// Where it is in the unpacked data.
    place: std::ops::Range<usize>,
}

/// WOFF 2.0: all tables are compressed together, and some are transformed.
fn unpack_woff2(data: &[u8], index: Option<usize>) -> Result<Unpacked> {
    let mut r = Reader::at(data, 4);
    let is_collection = r.u32()? == 0x7474_6366;
    if is_collection && index.is_none() {
        return Ok(Unpacked::Collection);
    }
    r.skip(4)?;
    let count = r.u16()?;
    r.skip(6)?;
    let packed = r.u32()? as usize;
    r.skip(24)?;
    let mut entries = Vec::new();
    let mut at = 0usize;
    for _ in 0..count {
        let flags = r.bytes(1)?[0];
        let tag = match KNOWN.get(usize::from(flags & 63)) {
            Some(tag) => **tag,
            None => tag(&mut r)?,
        };
        let length = read_base128(&mut r)?;
        // For the outlines, 3 means that nothing was changed, for others 0.
        let is_transformed = match (&tag, flags >> 6) {
            (b"glyf" | b"loca", 0) | (b"hmtx", 1) => true,
            (b"glyf" | b"loca", 3) | (_, 0) => false,
            _ => return Err(font_error("unknown transformation of a table in the WOFF2 file")),
        };
        let stored = if is_transformed { read_base128(&mut r)? } else { length };
        if &tag == b"loca" && is_transformed && stored != 0 {
            return Err(font_error("the table 'loca' of the WOFF2 file shall be empty"));
        }
        let end = at.saturating_add(stored);
        if end > MAX_SIZE || length > MAX_SIZE {
            return Err(too_large());
        }
        entries.push(Entry { tag, is_transformed, length, place: at..end });
        at = end;
    }
    let chosen: Vec<usize> =
        if is_collection { collection_font(&mut r, index.unwrap_or_default())? } else { (0..entries.len()).collect() };
    let all = decode_brotli(r.bytes(packed)?, at)?;
    if all.len() != at {
        return Err(font_error("the tables of the WOFF2 file have another length"));
    }
    let mut tables = Tables::new();
    let mut transformed = BTreeMap::new();
    for i in chosen {
        let entry = entries.get(i).ok_or_else(|| font_error("the WOFF2 file names a table that it does not have"))?;
        let bytes = &all[entry.place.clone()];
        let is_new = if entry.is_transformed {
            transformed.insert(entry.tag, (bytes, entry.length)).is_none()
        } else {
            tables.insert(entry.tag, bytes.to_vec()).is_none()
        };
        if !is_new || transformed.contains_key(&entry.tag) && tables.contains_key(&entry.tag) {
            return Err(font_error("the WOFF2 file has a table twice"));
        }
    }
    check_head(&tables)?;
    let mut left_ends = None;
    match (transformed.get(b"glyf"), transformed.get(b"loca")) {
        (Some((glyf, _)), Some((_, loca_length))) => {
            let outlines = Outlines::read(glyf)?;
            if outlines.places.len() * outlines.declared_size != *loca_length {
                return Err(font_error("the table 'loca' of the WOFF2 file has another length"));
            }
            // head tells how the places are written.
            let (loca, is_long) = outlines.loca();
            if let Some(format) = tables.get_mut(b"head").and_then(|head| head.get_mut(50..52)) {
                format.copy_from_slice(&u16::from(is_long).to_be_bytes());
            }
            tables.insert(*b"glyf", outlines.glyf);
            tables.insert(*b"loca", loca);
            left_ends = Some(outlines.left_ends);
        }
        (None, None) => {}
        _ => return Err(font_error("only one of the tables 'glyf' and 'loca' of the WOFF2 file is transformed")),
    }
    if let Some((hmtx, _)) = transformed.get(b"hmtx") {
        let left_ends = match left_ends {
            Some(ends) => ends,
            None => left_ends_of(&tables)?,
        };
        let hhea = tables.get(b"hhea").ok_or_else(|| font_error("the web font has no table 'hhea'"))?;
        let hmtx = restore_metrics(hmtx, usize::from(u16_at(hhea, 34)?), &left_ends)?;
        tables.insert(*b"hmtx", hmtx);
    }
    Ok(Unpacked::Font(finish(tables)))
}

/// The tables of one font of a collection (4.2).
fn collection_font(r: &mut Reader<'_>, index: usize) -> Result<Vec<usize>> {
    r.skip(4)?;
    let count = read_short(r)?;
    if index >= count {
        return Err(font_error("collection index out of range"));
    }
    let mut chosen = Vec::new();
    // The compressed data begin after all of them.
    for i in 0..count {
        let tables = read_short(r)?;
        r.skip(4)?;
        for _ in 0..tables {
            let table = read_short(r)?;
            if i == index {
                chosen.push(table);
            }
        }
    }
    Ok(chosen)
}

/// `glyf` and `loca` as in a font file.
struct Outlines {
    glyf: Vec<u8>,
    /// Where the glyphs begin, and the end of the last one.
    places: Vec<u32>,
    /// How many bytes each place had in the original font.
    declared_size: usize,
    /// xMin of all glyphs.
    left_ends: Vec<i16>,
}

/// The parts of a transformed `glyf` (5.1).
struct Streams<'a> {
    points: Reader<'a>,
    flags: Reader<'a>,
    glyphs: Reader<'a>,
    composites: &'a [u8],
    boxes: Reader<'a>,
    instructions: Reader<'a>,
}

impl Outlines {
    fn read(data: &[u8]) -> Result<Self> {
        let mut r = Reader::at(data, 2);
        let options = r.u16()?;
        let count = usize::from(r.u16()?);
        let declared_size = if r.u16()? == 0 { 2 } else { 4 };
        let mut sizes = [0usize; 7];
        for size in &mut sizes {
            *size = r.u32()? as usize;
        }
        let mut parts = [&data[..0]; 7];
        for (part, size) in parts.iter_mut().zip(sizes) {
            *part = r.bytes(size)?;
        }
        let [contours, points, flags, glyphs, composites, boxes, instructions] = parts;
        let overlaps = if options & 1 != 0 { r.bytes(count.div_ceil(8))? } else { &[] };
        let mut contours = Reader::new(contours);
        let mut boxes = Reader::new(boxes);
        let has_box = boxes.bytes(count.div_ceil(32) * 4)?;
        let is_set = |bits: &[u8], i: usize| bits.get(i / 8).is_some_and(|byte| byte & (0x80 >> (i % 8)) != 0);
        let mut streams = Streams {
            points: Reader::new(points),
            flags: Reader::new(flags),
            glyphs: Reader::new(glyphs),
            composites,
            boxes,
            instructions: Reader::new(instructions),
        };
        let mut out = Self { glyf: Vec::new(), places: vec![0], declared_size, left_ends: Vec::with_capacity(count) };
        for i in 0..count {
            let start = out.glyf.len();
            let has_box = is_set(has_box, i);
            match contours.i16()? {
                0 if has_box => return Err(font_error("an empty glyph of the WOFF2 file has a bounding box")),
                0 => {}
                -1 if has_box => streams.composite(&mut out.glyf)?,
                -1 => return Err(font_error("a composite glyph of the WOFF2 file has no bounding box")),
                count @ 1.. => streams.simple(count as usize, has_box, is_set(overlaps, i), &mut out.glyf)?,
                _ => return Err(font_error("wrong number of contours in the WOFF2 file")),
            }
            let left = if out.glyf.len() > start { u16_at(&out.glyf, start + 2)? as i16 } else { 0 };
            out.left_ends.push(left);
            while !out.glyf.len().is_multiple_of(4) {
                out.glyf.push(0);
            }
            if out.glyf.len() > MAX_SIZE {
                return Err(too_large());
            }
            out.places.push(out.glyf.len() as u32);
        }
        Ok(out)
    }

    /// The table `loca`, and whether its places are long. The glyphs can need
    /// more space than in the original font, and so long places.
    fn loca(&self) -> (Vec<u8>, bool) {
        let is_long = self.declared_size == 4 || self.glyf.len() > 2 * usize::from(u16::MAX);
        let bytes = if is_long {
            self.places.iter().flat_map(|place| place.to_be_bytes()).collect()
        } else {
            self.places.iter().flat_map(|place| ((place / 2) as u16).to_be_bytes()).collect()
        };
        (bytes, is_long)
    }
}

impl Streams<'_> {
    fn add_instructions(&mut self, out: &mut Vec<u8>) -> Result<()> {
        let length = read_short(&mut self.glyphs)?;
        out.extend(u16::try_from(length).map_err(|_| font_error("too many instructions"))?.to_be_bytes());
        out.extend(self.instructions.bytes(length)?);
        Ok(())
    }

    fn composite(&mut self, out: &mut Vec<u8>) -> Result<()> {
        out.extend((-1i16).to_be_bytes());
        out.extend(self.boxes.bytes(8)?);
        let mut r = Reader::new(self.composites);
        let (mut length, mut has_instructions) = (0, false);
        loop {
            let flags = r.u16()?;
            let mut size = if flags & 0x0001 != 0 { 6 } else { 4 };
            size += match flags {
                _ if flags & 0x0008 != 0 => 2,
                _ if flags & 0x0040 != 0 => 4,
                _ if flags & 0x0080 != 0 => 8,
                _ => 0,
            };
            r.skip(size)?;
            length += 2 + size;
            has_instructions |= flags & 0x0100 != 0;
            if flags & 0x0020 == 0 {
                break;
            }
        }
        let mut r = Reader::new(self.composites);
        out.extend(r.bytes(length)?);
        self.composites = &self.composites[length..];
        if has_instructions {
            self.add_instructions(out)?;
        }
        Ok(())
    }

    fn simple(&mut self, contours: usize, has_box: bool, overlaps: bool, out: &mut Vec<u8>) -> Result<()> {
        let start = out.len();
        out.extend((contours as u16).to_be_bytes());
        out.extend([0; 8]);
        let mut count = 0usize;
        for _ in 0..contours {
            count += read_short(&mut self.points)?;
            let end = count.checked_sub(1).and_then(|end| u16::try_from(end).ok());
            out.extend(end.ok_or_else(|| font_error("wrong number of points in the WOFF2 file"))?.to_be_bytes());
        }
        let mut points = Vec::with_capacity(count.min(1 << 16));
        let (mut x, mut y) = (0i32, 0i32);
        let mut area = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        for &flag in self.flags.bytes(count)? {
            let (dx, dy) = read_step(flag & 0x7F, &mut self.glyphs)?;
            (x, y) = (x.saturating_add(dx), y.saturating_add(dy));
            area = [area[0].min(x), area[1].min(y), area[2].max(x), area[3].max(y)];
            points.push((flag & 0x80 == 0, dx, dy));
        }
        let mut place = start + 2;
        if has_box {
            out[place..place + 8].copy_from_slice(self.boxes.bytes(8)?);
        } else {
            for value in area {
                let value =
                    i16::try_from(value).map_err(|_| font_error("a point of the WOFF2 file is too far away"))?;
                out[place..place + 2].copy_from_slice(&value.to_be_bytes());
                place += 2;
            }
        }
        self.add_instructions(out)?;
        add_points(&points, overlaps, out)
    }
}

/// The distance from one point to the next (5.2).
fn read_step(flag: u8, r: &mut Reader<'_>) -> Result<(i32, i32)> {
    let flag = i32::from(flag);
    let signed = |bit: i32, value: i32| if flag >> bit & 1 != 0 { value } else { -value };
    let mut next = || Ok::<_, Error>(i32::from(r.bytes(1)?[0]));
    Ok(match flag {
        0..=9 => (0, signed(0, ((flag & 14) << 7) + next()?)),
        10..=19 => (signed(0, (((flag - 10) & 14) << 7) + next()?), 0),
        20..=83 => {
            let (kind, byte) = (flag - 20, next()?);
            (signed(0, 1 + (kind & 0x30) + (byte >> 4)), signed(1, 1 + ((kind & 0x0C) << 2) + (byte & 15)))
        }
        84..=119 => {
            let kind = flag - 84;
            let (x, y) = (next()?, next()?);
            (signed(0, 1 + ((kind / 12) << 8) + x), signed(1, 1 + (((kind % 12) >> 2) << 8) + y))
        }
        120..=123 => {
            let (a, b, c) = (next()?, next()?, next()?);
            (signed(0, (a << 4) + (b >> 4)), signed(1, ((b & 15) << 8) + c))
        }
        _ => {
            let (a, b, c, d) = (next()?, next()?, next()?, next()?);
            (signed(0, (a << 8) + b), signed(1, (c << 8) + d))
        }
    })
}

/// Writes points as in a font file: flags, then the steps to the side, then
/// those up and down.
fn add_points(points: &[(bool, i32, i32)], overlaps: bool, out: &mut Vec<u8>) -> Result<()> {
    let (mut across, mut up) = (Vec::new(), Vec::new());
    let mut last: Option<(u8, usize)> = None;
    for (i, &(is_on_curve, dx, dy)) in points.iter().enumerate() {
        let mut flag = u8::from(is_on_curve);
        if overlaps && i == 0 {
            flag |= 0x40;
        }
        // A step is nothing, a byte with its sign in the flag, or two bytes.
        for (step, short, same, to) in [(dx, 0x02, 0x10, &mut across), (dy, 0x04, 0x20, &mut up)] {
            match step {
                0 => flag |= same,
                1..=255 => {
                    flag |= short | same;
                    to.push(step as u8);
                }
                -255..=-1 => {
                    flag |= short;
                    to.push(-step as u8);
                }
                _ => {
                    let step = i16::try_from(step).map_err(|_| font_error("a point is too far away"))?;
                    to.extend(step.to_be_bytes());
                }
            }
        }
        // The same flags again are a number.
        match last {
            Some((before, count)) if before == flag && count < 255 => {
                if count == 0 {
                    if let Some(written) = out.last_mut() {
                        *written |= 0x08;
                    }
                    out.push(1);
                } else if let Some(written) = out.last_mut() {
                    *written += 1;
                }
                last = Some((flag, count + 1));
            }
            _ => {
                out.push(flag);
                last = Some((flag, 0));
            }
        }
    }
    out.extend(across);
    out.extend(up);
    Ok(())
}

/// xMin of all glyphs of a font with usual outlines.
fn left_ends_of(tables: &Tables) -> Result<Vec<i16>> {
    let missing = || font_error("the web font has no outlines for its metrics");
    let (glyf, loca) = tables.get(b"glyf").zip(tables.get(b"loca")).ok_or_else(missing)?;
    let is_long = tables.get(b"head").map(|head| u16_at(head, 50)).transpose()? != Some(0);
    let places: Vec<usize> = if is_long {
        loca.as_chunks().0.iter().map(|place| u32::from_be_bytes(*place) as usize).collect()
    } else {
        loca.as_chunks().0.iter().map(|place| usize::from(u16::from_be_bytes(*place)) * 2).collect()
    };
    let left = |pair: &[usize]| if pair[1] > pair[0] { Ok(u16_at(glyf, pair[0] + 2)? as i16) } else { Ok(0) };
    places.windows(2).map(left).collect()
}

/// `hmtx` from its transformed form (5.4): the distances to the left are those
/// of the outlines.
fn restore_metrics(data: &[u8], widths: usize, left_ends: &[i16]) -> Result<Vec<u8>> {
    let mut r = Reader::new(data);
    let flags = r.bytes(1)?[0];
    if flags & !3 != 0 || flags == 0 {
        return Err(font_error("wrong metrics in the WOFF2 file"));
    }
    let count = left_ends.len();
    if widths == 0 || widths > count {
        return Err(font_error("wrong number of metrics in the WOFF2 file"));
    }
    let advances = r.bytes(2 * widths)?;
    let mut given = |is_missing: bool, range: std::ops::Range<usize>| -> Result<Vec<i16>> {
        if is_missing {
            return Ok(left_ends[range].to_vec());
        }
        range.map(|_| r.i16()).collect()
    };
    let first = given(flags & 1 != 0, 0..widths)?;
    let others = given(flags & 2 != 0, widths..count)?;
    let mut out = Vec::with_capacity(4 * widths + 2 * others.len());
    for (advance, left) in advances.as_chunks::<2>().0.iter().zip(first) {
        out.extend(advance);
        out.extend(left.to_be_bytes());
    }
    out.extend(others.iter().flat_map(|left| left.to_be_bytes()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let long = |bytes: &[u8]| read_base128(&mut Reader::new(bytes));
        assert_eq!(long(&[0x3F]).unwrap(), 63);
        assert_eq!(long(&[0x81, 0x00]).unwrap(), 128);
        assert_eq!(long(&[0x8F, 0xFF, 0xFF, 0xFF, 0x7F]).unwrap(), 0xFFFF_FFFF);
        // Zeros at the beginning, too many bytes, too large, too short.
        for bytes in [&[0x80, 1][..], &[0x81; 6], &[0x9F, 0xFF, 0xFF, 0xFF, 0x7F], &[0x81]] {
            assert!(long(bytes).is_err(), "{bytes:?}");
        }
        let short = |bytes: &[u8]| read_short(&mut Reader::new(bytes)).unwrap();
        // Three ways to write 506 (3.1).
        assert_eq!([short(&[255, 253]), short(&[254, 0]), short(&[253, 1, 250])], [506; 3]);
        assert_eq!(short(&[252]), 252);
    }

    #[test]
    fn steps() {
        let step = |flag: u8, bytes: &[u8]| read_step(flag, &mut Reader::new(bytes)).unwrap();
        assert_eq!(step(0, &[5]), (0, -5));
        assert_eq!(step(9, &[5]), (0, 1024 + 5));
        assert_eq!(step(11, &[5]), (5, 0));
        assert_eq!(step(20, &[0x12]), (-2, -3));
        assert_eq!(step(83, &[0x12]), (1 + 48 + 1, 1 + 48 + 2));
        assert_eq!(step(119, &[1, 2]), (1 + 512 + 1, 1 + 512 + 2));
        assert_eq!(step(123, &[0x12, 0x34, 0x56]), (0x123, 0x456));
        assert_eq!(step(125, &[0x12, 0x34, 0x56, 0x78]), (0x1234, -0x5678));
    }

    #[test]
    fn points_as_in_font_files() {
        let mut out = Vec::new();
        add_points(&[(true, 0, 0), (true, 10, 0), (true, 20, 0), (false, -300, -2)], true, &mut out).unwrap();
        // Overlapping; two equal flags; a long and a short step.
        assert_eq!(out, [0x71, 0x33 | 0x08, 1, 0x04, 10, 20, 0xFE, 0xD4, 2]);
        assert!(add_points(&[(true, 40_000, 0)], false, &mut out).is_err());
        // 300 equal points: a flag counts up to 256.
        let mut out = Vec::new();
        add_points(&[(true, 0, 0); 300], false, &mut out).unwrap();
        assert_eq!(out, [0x39, 255, 0x39, 43]);
    }

    #[test]
    fn metrics() {
        // Both lists are missing, or only the second one.
        let out = restore_metrics(&[3, 1, 0, 2, 0], 2, &[5, -1, 7]).unwrap();
        assert_eq!(out, [1, 0, 0, 5, 2, 0, 0xFF, 0xFF, 0, 7]);
        let out = restore_metrics(&[2, 1, 0, 0, 9], 1, &[5, -1]).unwrap();
        assert_eq!(out, [1, 0, 0, 9, 0xFF, 0xFF]);
        for (data, widths) in [(&[0u8, 1, 0][..], 1), (&[4, 1, 0], 1), (&[3, 1, 0], 0), (&[3, 1, 0], 3), (&[3, 1], 1)] {
            assert!(restore_metrics(data, widths, &[5, 5]).is_err());
        }
    }

    #[test]
    fn points_far_away() {
        // 40000 steps of 65535 to the right.
        let count = 40_000_usize;
        let points = [253, (count >> 8) as u8, count as u8];
        let (flags, glyphs) = (vec![127; count], [255, 255, 0, 0].repeat(count));
        for has_box in [false, true] {
            let mut streams = Streams {
                points: Reader::new(&points),
                flags: Reader::new(&flags),
                glyphs: Reader::new(&glyphs),
                composites: &[],
                boxes: Reader::new(&[0; 8]),
                instructions: Reader::new(&[]),
            };
            assert!(streams.simple(1, has_box, false, &mut Vec::new()).is_err());
        }
    }
}
