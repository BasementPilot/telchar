//! Segments (ITU-T T.88, clause 7) and how a page is made from them
//! (clause 8).

use super::symbol::{
    BitmapContexts, DictionaryParams, DictionaryTables, SymbolCodes, TextParams, TextTables, decode_dictionary,
    decode_text_region,
};
use super::{
    Bitmap, Budget, GenericParams, HalftoneParams, Huffman, Operator, Reader, RefinementParams, bad, decode_generic,
    decode_generic_mmr, decode_halftone, decode_patterns, decode_refinement,
};
use crate::bits::BitReader;
use crate::mq::MqDecoder;
use std::collections::BTreeMap;
use std::rc::Rc;
use telchar_syntax::{Error, Result};

/// The header of a segment (7.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Header {
    pub(super) number: u32,
    pub(super) kind: u8,
    pub(super) refers_to: Vec<u32>,
    pub(super) page: u32,
    /// `None`: unknown (7.2.7).
    pub(super) length: Option<usize>,
    /// Where the page number is in the header, and whether it has 4 bytes.
    pub(super) page_at: (usize, bool),
    pub(super) bytes: Vec<u8>,
}

pub(super) const PAGE_INFORMATION: u8 = 48;
pub(super) const END_OF_PAGE: u8 = 49;
pub(super) const END_OF_STRIPE: u8 = 50;
pub(super) const END_OF_FILE: u8 = 51;
/// An unknown length or height.
pub(super) const UNKNOWN: u32 = u32::MAX;

impl Header {
    pub(super) fn read(reader: &mut Reader<'_>) -> Result<Self> {
        let start = reader.at;
        let number = reader.u32()?;
        let flags = reader.u8()?;
        let first = reader.u8()?;
        let count = match first >> 5 {
            count @ 0..=4 => usize::from(count),
            7 => {
                reader.at -= 1;
                let count = (reader.u32()? & 0x1FFF_FFFF) as usize;
                reader.take((count + 1).div_ceil(8))?;
                count
            }
            _ => return Err(bad("a JBIG2 segment has an invalid number of references (T.88, 7.2.4)")),
        };
        let mut refers_to = Vec::new();
        for _ in 0..count {
            let other = match number {
                0..=256 => u32::from(reader.u8()?),
                257..=65536 => u32::from(reader.u16()?),
                _ => reader.u32()?,
            };
            if other >= number {
                return Err(bad("a JBIG2 segment refers to a later one (T.88, 7.2.5)"));
            }
            refers_to.push(other);
        }
        let long = flags & 0x40 != 0;
        let page_at = (reader.at - start, long);
        let page = if long { reader.u32()? } else { u32::from(reader.u8()?) };
        let kind = flags & 0x3F;
        let length = match reader.u32()? {
            UNKNOWN if kind == 38 => None,
            length => Some(length as usize),
        };
        Ok(Self { number, kind, refers_to, page, length, page_at, bytes: reader.data[start..reader.at].to_vec() })
    }

    /// The data of the segment, which follow.
    pub(super) fn data<'a>(&self, reader: &mut Reader<'a>) -> Result<&'a [u8]> {
        if let Some(length) = self.length {
            return reader.take(length);
        }
        // Only generic regions can have an unknown length. Their end has a
        // mark behind the first 18 bytes, and then the number of rows.
        let rest = reader.rest();
        let mark = if rest.get(17).is_some_and(|flags| flags & 1 == 1) { [0, 0] } else { [0xFF, 0xAC] };
        let end = rest.get(18..).and_then(|data| data.windows(2).position(|pair| pair == mark));
        reader.take(end.ok_or_else(|| bad("a JBIG2 region has no end (T.88, 7.2.7)"))? + 18 + 2 + 4)
    }
}

/// Region segment information (7.4.1).
struct Region {
    size: (usize, usize),
    x: u32,
    y: u32,
    operator: Operator,
}

impl Region {
    fn read(reader: &mut Reader<'_>) -> Result<Self> {
        let (width, height, x, y) = (reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?);
        let flags = u32::from(reader.u8()?);
        if flags & 8 != 0 {
            return Err(colours());
        }
        Ok(Self { size: (width as usize, height as usize), x, y, operator: Operator::from_bits(flags & 7)? })
    }
}

/// The contexts that a symbol dictionary leaves for the next one, and the
/// parameters that both shall have.
type Retained = (BitmapContexts, GenericParams, Option<RefinementParams>);

struct Dictionary {
    symbols: Vec<Rc<Bitmap>>,
    retained: Option<Box<Retained>>,
}

/// What later segments can refer to.
enum Decoded {
    Symbols(Dictionary),
    Patterns(Vec<Bitmap>),
    Table(Huffman),
    Region(Bitmap),
}

pub(super) struct Page {
    pub(super) bitmap: Bitmap,
    background: u8,
    /// Whether the height is not known yet.
    grows: bool,
    /// The number of rows up to the last end of a stripe.
    rows: usize,
}

impl Page {
    /// Makes the page higher if its height is not known.
    fn reach(&mut self, height: usize, budget: &mut Budget) -> Result<()> {
        if self.grows && height > self.bitmap.height {
            let size = height.saturating_mul(self.bitmap.width);
            budget.take(size - self.bitmap.data.len())?;
            self.bitmap.data.resize(size, self.background);
            self.bitmap.height = height;
        }
        Ok(())
    }
}

/// The Huffman tables that a segment refers to, which it uses in their order.
struct Tables<'a> {
    own: Vec<&'a Huffman>,
    next: usize,
}

impl Tables<'_> {
    /// The table for a selection: a standard one, or the next own one.
    fn select(&mut self, selection: u32, standard: &[usize], own: u32) -> Result<Huffman> {
        if selection == own {
            self.next += 1;
            let table = self.own.get(self.next - 1).copied().cloned();
            return table.ok_or_else(|| bad("a JBIG2 segment refers to too few Huffman tables"));
        }
        let number = standard.get(selection as usize).copied();
        Huffman::standard(number.ok_or_else(|| bad("a JBIG2 segment selects an unknown Huffman table"))?)
    }
}

pub(super) struct Decoder {
    segments: BTreeMap<u32, Decoded>,
    page: Option<Page>,
    budget: Budget,
}

impl Decoder {
    pub(super) fn new(max_output: usize) -> Self {
        Self { segments: BTreeMap::new(), page: None, budget: Budget::new(max_output) }
    }

    /// Decodes segments, each followed by its data.
    pub(super) fn read(&mut self, data: &[u8]) -> Result<()> {
        let mut reader = Reader::new(data);
        while !reader.rest().is_empty() {
            let header = Header::read(&mut reader)?;
            let data = header.data(&mut reader)?;
            self.segment(&header, data)?;
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Page> {
        let mut page = self.page.ok_or_else(no_page)?;
        if page.grows {
            // Strips without regions have the colour of the page.
            let (rows, mut budget) = (page.rows, self.budget);
            page.reach(rows, &mut budget)?;
            page.bitmap.height = rows;
            page.bitmap.data.truncate(rows * page.bitmap.width);
        }
        Ok(page)
    }

    fn referred<'a, T>(&'a self, header: &Header, get: impl Fn(&'a Decoded) -> Option<T>) -> Vec<T> {
        header.refers_to.iter().filter_map(|number| self.segments.get(number)).filter_map(get).collect()
    }

    fn tables(&self, header: &Header) -> Tables<'_> {
        let own = self.referred(header, |d| if let Decoded::Table(table) = d { Some(table) } else { None });
        Tables { own, next: 0 }
    }

    fn dictionaries(&self, header: &Header) -> Vec<&Dictionary> {
        self.referred(header, |d| if let Decoded::Symbols(d) = d { Some(d) } else { None })
    }

    fn symbols(&mut self, header: &Header) -> Result<Vec<Rc<Bitmap>>> {
        // A segment can refer to the same dictionary very often.
        let count: usize = self.dictionaries(header).iter().map(|d| d.symbols.len()).sum();
        self.budget.take(count.saturating_mul(size_of::<Rc<Bitmap>>()))?;
        Ok(self.dictionaries(header).into_iter().flat_map(|d| &d.symbols).cloned().collect())
    }

    fn segment(&mut self, header: &Header, data: &[u8]) -> Result<()> {
        let mut reader = Reader::new(data);
        let decoded = match header.kind {
            0 => Decoded::Symbols(self.symbol_dictionary(header, &mut reader)?),
            16 => {
                let flags = reader.u8()?;
                let (size, greatest) = ((reader.u8()?, reader.u8()?), reader.u32()?);
                let template = (flags & 1 == 0).then_some(usize::from(flags >> 1 & 3));
                let patterns = decode_patterns(reader.rest(), template, size, greatest, &mut self.budget)?;
                Decoded::Patterns(patterns)
            }
            53 => Decoded::Table(Huffman::read(data)?),
            4 | 6 | 7 | 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 => {
                let region = Region::read(&mut reader)?;
                let bitmap = match header.kind {
                    4..=7 => self.text_region(header, &region, &mut reader)?,
                    20..=23 => self.halftone_region(header, &region, &mut reader)?,
                    36..=39 => self.generic_region(header, &region, &mut reader)?,
                    _ => self.refinement_region(header, &region, &mut reader)?,
                };
                // Immediate regions are drawn at once, others are refined.
                if header.kind & 2 != 0 {
                    return self.draw(&region, &bitmap);
                }
                Decoded::Region(bitmap)
            }
            PAGE_INFORMATION => return self.page_information(&mut reader),
            END_OF_STRIPE => {
                let row = reader.u32()?;
                if let Some(page) = &mut self.page {
                    page.rows = row as usize + 1;
                }
                return Ok(());
            }
            END_OF_PAGE | END_OF_FILE | 52 => return Ok(()),
            62 => {
                // An extension can be necessary (7.4.14).
                return match reader.u32()? >> 31 {
                    0 => Ok(()),
                    _ => Err(Error::unsupported("7.4.7", "JBIG2 data have an unknown necessary extension")),
                };
            }
            54 => return Err(colours()),
            kind => return Err(bad(format!("a JBIG2 segment has the unknown type {kind} (T.88, 7.3)"))),
        };
        self.segments.insert(header.number, decoded);
        Ok(())
    }

    fn symbol_dictionary(&mut self, header: &Header, reader: &mut Reader<'_>) -> Result<Dictionary> {
        let flags = u32::from(reader.u16()?);
        let (huffman, refined) = (flags & 1 == 1, flags & 2 == 2);
        let template = (flags >> 10 & 3) as usize;
        let adaptive = if huffman { 0 } else { GenericParams::adaptive_pixels(template, false) };
        let generic = GenericParams { template, extended: false, typical: false, adaptive: reader.places(adaptive)? };
        let refinement = refined.then(|| refinement_params(reader, flags >> 12 & 1 == 1, false)).transpose()?;
        let (exported_symbols, new_symbols) = (reader.u32()?, reader.u32()?);
        let tables = if huffman {
            let mut tables = self.tables(header);
            Some(DictionaryTables {
                delta_height: tables.select(flags >> 2 & 3, &[4, 5], 3)?,
                delta_width: tables.select(flags >> 4 & 3, &[2, 3], 3)?,
                bitmap_size: tables.select(flags >> 6 & 1, &[1], 1)?,
                instances: tables.select(flags >> 7 & 1, &[1], 1)?,
            })
        } else {
            None
        };
        let mut contexts = BitmapContexts::new();
        if flags >> 8 & 1 == 1 {
            let retained = self.dictionaries(header).last().and_then(|d| d.retained.as_ref());
            let retained = retained.filter(|retained| retained.1 == generic && retained.2 == refinement);
            let retained = retained.ok_or_else(|| {
                bad("a symbol dictionary uses coding contexts that were not retained (T.88, 7.4.2.2)")
            })?;
            contexts = retained.0.clone();
        }
        let params = DictionaryParams { new_symbols, exported_symbols, generic, refinement };
        let input = self.symbols(header)?;
        let budget = &mut self.budget;
        let symbols = decode_dictionary(reader.rest(), tables.as_ref(), &params, input, &mut contexts, budget)?;
        let mut retained = None;
        if flags >> 9 & 1 == 1 {
            budget.take(contexts.generic.len() + contexts.refinement.len())?;
            retained = Some(Box::new((contexts, params.generic, params.refinement)));
        }
        Ok(Dictionary { symbols, retained })
    }

    fn text_region(&mut self, header: &Header, region: &Region, reader: &mut Reader<'_>) -> Result<Bitmap> {
        let flags = u32::from(reader.u16()?);
        let huffman = (flags & 1 == 1).then(|| reader.u16()).transpose()?.map(u32::from);
        let refined = flags & 2 == 2;
        let refinement = refined.then(|| refinement_params(reader, flags >> 15 == 1, false)).transpose()?;
        let instances = reader.u32()?;
        let symbols = self.symbols(header)?;
        let mut tables = None;
        if let Some(selected) = huffman {
            let mut own = self.tables(header);
            let mut select = |shift: u32, standard: &[usize]| own.select(selected >> shift & 3, standard, 3);
            tables = Some(TextTables {
                first_s: select(0, &[6, 7])?,
                delta_s: select(2, &[8, 9, 10])?,
                delta_t: select(4, &[11, 12, 13])?,
                refine_width: select(6, &[14, 15])?,
                refine_height: select(8, &[14, 15])?,
                refine_x: select(10, &[14, 15])?,
                refine_y: select(12, &[14, 15])?,
                refine_size: own.select(selected >> 14 & 1, &[1], 1)?,
                symbols: SymbolCodes::Table(read_symbol_codes(reader, symbols.len())?),
            });
        }
        let corner = flags >> 4 & 3;
        // A signed number of 5 bits.
        let offset = i64::from(flags >> 10 & 31) - if flags >> 14 & 1 == 1 { 32 } else { 0 };
        let params = TextParams {
            size: region.size,
            instances,
            strip: flags >> 2 & 3,
            background: flags >> 9 & 1 == 1,
            operator: Operator::from_bits(flags >> 7 & 3)?,
            transposed: flags >> 6 & 1 == 1,
            right: corner >= 2,
            bottom: corner % 2 == 0,
            offset,
            refinement,
        };
        decode_text_region(reader.rest(), tables.as_ref(), &params, &symbols, &mut self.budget)
    }

    fn halftone_region(&mut self, header: &Header, region: &Region, reader: &mut Reader<'_>) -> Result<Bitmap> {
        let flags = u32::from(reader.u8()?);
        let params = HalftoneParams {
            size: region.size,
            template: (flags & 1 == 0).then_some((flags >> 1 & 3) as usize),
            skip: flags >> 3 & 1 == 1,
            background: flags >> 7 == 1,
            operator: Operator::from_bits(flags >> 4 & 7)?,
            grid: (reader.u32()?, reader.u32()?),
            origin: (reader.i32()?, reader.i32()?),
            vector: (reader.u16()?, reader.u16()?),
        };
        let patterns = header.refers_to.iter().find_map(|number| match self.segments.get(number) {
            Some(Decoded::Patterns(patterns)) => Some(patterns),
            _ => None,
        });
        let patterns = patterns.ok_or_else(|| bad("a halftone region refers to no patterns (T.88, 7.3.1)"))?;
        decode_halftone(reader.rest(), &params, patterns, &mut self.budget)
    }

    fn generic_region(&mut self, header: &Header, region: &Region, reader: &mut Reader<'_>) -> Result<Bitmap> {
        let flags = reader.u8()?;
        let template = usize::from(flags >> 1 & 3);
        let extended = flags >> 4 & 1 == 1 && template == 0;
        let arithmetic = flags & 1 == 0;
        let adaptive = if arithmetic { GenericParams::adaptive_pixels(template, extended) } else { 0 };
        let adaptive = reader.places(adaptive)?;
        let (mut data, mut size) = (reader.rest(), region.size);
        if header.length.is_none() {
            let (coded, rows) = data.split_last_chunk::<4>().ok_or_else(|| bad("JBIG2 data end too early"))?;
            let rows = u32::from_be_bytes(*rows) as usize;
            if rows > size.1 {
                return Err(bad("a JBIG2 region has more rows than its height (T.88, 7.4.6.4)"));
            }
            (data, size.1) = (coded, rows);
        }
        if !arithmetic {
            return Ok(decode_generic_mmr(data, size, &mut self.budget)?.0);
        }
        let params = GenericParams { template, extended, typical: flags >> 3 & 1 == 1, adaptive };
        let contexts = &mut GenericParams::contexts();
        decode_generic(&mut MqDecoder::new(data), contexts, size, &params, None, &mut self.budget)
    }

    fn refinement_region(&mut self, header: &Header, region: &Region, reader: &mut Reader<'_>) -> Result<Bitmap> {
        let flags = reader.u8()?;
        let params = refinement_params(reader, flags & 1 == 1, flags & 2 == 2)?;
        let reference = match header.refers_to.first() {
            // The intermediate region is not needed any more (8.2).
            Some(number) => match self.segments.remove(number) {
                Some(Decoded::Region(bitmap)) if (bitmap.width, bitmap.height) == region.size => bitmap,
                _ => return Err(bad("a JBIG2 refinement refers to no region of its size (T.88, 7.4.7.5)")),
            },
            None => {
                let page = self.page.as_ref().ok_or_else(no_page)?;
                let (width, height) = region.size;
                page.bitmap.part(i64::from(region.x), i64::from(region.y), width, height, &mut self.budget)?
            }
        };
        let (mut mq, contexts) = (MqDecoder::new(reader.rest()), &mut RefinementParams::contexts());
        decode_refinement(&mut mq, contexts, region.size, &reference, (0, 0), &params, &mut self.budget)
    }

    fn page_information(&mut self, reader: &mut Reader<'_>) -> Result<()> {
        if self.page.is_some() {
            return Err(bad("JBIG2 data in PDF shall have one page (7.4.7)"));
        }
        let (width, height) = (reader.u32()?, reader.u32()?);
        reader.take(8)?;
        let background = reader.u8()? >> 2 & 1;
        let grows = height == UNKNOWN;
        let mut bitmap = self.budget.bitmap(width as usize, if grows { 0 } else { height as usize })?;
        bitmap.data.fill(background);
        self.page = Some(Page { bitmap, background, grows, rows: 0 });
        Ok(())
    }

    fn draw(&mut self, region: &Region, bitmap: &Bitmap) -> Result<()> {
        let page = self.page.as_mut().ok_or_else(no_page)?;
        page.reach(region.y as usize + bitmap.height, &mut self.budget)?;
        page.bitmap.draw(bitmap, i64::from(region.x), i64::from(region.y), region.operator);
        Ok(())
    }
}

pub(super) fn no_page() -> Error {
    bad("JBIG2 data have no page information (T.88, 7.4.8)")
}

pub(super) fn colours() -> Error {
    bad("JBIG2 data with colours are not permitted in PDF (7.4.7)")
}

fn refinement_params(reader: &mut Reader<'_>, small: bool, typical: bool) -> Result<RefinementParams> {
    let places = if small { Vec::new() } else { reader.places(2)? };
    let place = |i: usize| places.get(i).copied().unwrap_or((-1, -1));
    Ok(RefinementParams { small, typical, adaptive: [place(0), place(1)] })
}

/// The codes of symbols in a text region (7.4.3.1.7).
fn read_symbol_codes(reader: &mut Reader<'_>, count: usize) -> Result<Huffman> {
    let mut bits = BitReader::new(reader.rest());
    let read = |bits: &mut BitReader<'_>, length: u32| {
        let value = bits.peek(length);
        bits.at += length as usize;
        value as usize
    };
    let runs: Vec<u8> = (0..35).map(|_| read(&mut bits, 4) as u8).collect();
    let runs = Huffman::from_lengths(&runs)?;
    let mut lengths: Vec<u8> = Vec::new();
    while lengths.len() < count {
        let (length, times) = match runs.number(&mut bits)? {
            32 => {
                let last = lengths.last().copied();
                (last.ok_or_else(|| bad("no code precedes a repeated one"))?, read(&mut bits, 2) + 3)
            }
            33 => (0, read(&mut bits, 3) + 3),
            34 => (0, read(&mut bits, 7) + 11),
            length => (length as u8, 1),
        };
        lengths.extend(std::iter::repeat_n(length, times));
    }
    if lengths.len() > count || bits.is_over() {
        return Err(bad("the codes of symbols do not match their number (T.88, 7.4.3.1.7)"));
    }
    bits.align();
    reader.take(bits.at / 8)?;
    Huffman::from_lengths(&lengths)
}
