//! Where the glyphs of text in existing files are (ISO 32000-2 9.4.4), and
//! which characters they stand for.

use crate::content::parse_content;
use crate::decode::decode_stream;
use crate::field_font::{FontReader, glyph_character};
use crate::geometry::{Matrix, Rect};
use crate::structure::err;
use telchar_file::PdfFile;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Item, Name, Object, Parser, ParserOptions, Result};
use std::collections::{BTreeMap, BTreeSet};

fn value(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |v, &b| v << 8 | u32::from(b))
}

/// How strings are split into codes, and the CIDs of the codes (9.7.5).
#[derive(Debug, Clone, Default)]
pub(crate) struct CidMap {
    /// The length of codes, and the first and last one.
    spaces: Vec<(usize, u32, u32)>,
    /// First and last code of a length, and the CID of the first.
    ranges: Vec<(usize, u32, u32, i64)>,
}

impl CidMap {
    fn identity() -> Self {
        Self { spaces: vec![(2, 0, 0xFFFF)], ranges: vec![(2, 0, 0xFFFF, 0)] }
    }

    /// The length of the next code and its CID.
    pub(crate) fn next(&self, string: &[u8]) -> (usize, i64) {
        // Every byte has to be within the range of its position.
        let fits = |bytes: &[u8], low: u32, high: u32| {
            let byte = |v: u32, i: usize| (v >> (8 * (bytes.len() - 1 - i))) as u8;
            bytes.iter().enumerate().all(|(i, &b)| (byte(low, i)..=byte(high, i)).contains(&b))
        };
        for length in 1..=string.len().min(4) {
            let code = &string[..length];
            if self.spaces.iter().any(|&(n, low, high)| n == length && fits(code, low, high)) {
                let code = value(code);
                let range = self.ranges.iter().rev().find(|r| r.0 == length && (r.1..=r.2).contains(&code));
                return (length, range.map_or(0, |r| r.3 + i64::from(code - r.1)));
            }
        }
        // Invalid codes are as long as the shortest valid ones (9.7.6.3).
        let length = self.spaces.iter().map(|s| s.0).min().unwrap_or(1);
        (length.min(string.len()).max(1), 0)
    }

    /// All codes that have a CID, with it.
    pub(crate) fn codes(&self) -> Vec<(Vec<u8>, i64)> {
        const LIMIT: usize = 0x2_0000;
        let all = self.ranges.iter().flat_map(|&(length, first, last, cid)| {
            (first..=last).map(move |code| (code.to_be_bytes()[4 - length..].to_vec(), cid + i64::from(code - first)))
        });
        // Later ranges and the code spaces can overrule a range.
        all.take(LIMIT).filter(|(code, cid)| self.next(code) == (code.len(), *cid)).collect()
    }

    /// The `Encoding` of a Type 0 font, and whether it is for vertical
    /// writing.
    pub(crate) fn read(reader: &FontReader<'_, '_>) -> Result<(Self, bool)> {
        let named = |name: &Name| match name.as_bytes() {
            b"Identity-H" => Ok((Self::identity(), false)),
            b"Identity-V" => Ok((Self::identity(), true)),
            other => Err(Error::unsupported(
                "9.7.5.2",
                format!("text with the predefined CMap {}", String::from_utf8_lossy(other)),
            )),
        };
        let stream = match reader.get(reader.dict, "Encoding")? {
            Object::Name(name) => return named(&name),
            Object::Reference(id) => reader.file.get(id)?,
            _ => None,
        };
        let Some(IndirectBody::Stream(stream)) = stream else {
            return Err(err("a Type 0 font shall have an Encoding (Table 119)"));
        };
        let base = match reader.get(&stream.dict, "UseCMap")? {
            Object::Null => None,
            Object::Name(name) => Some(named(&name)?.0),
            _ => return Err(Error::unsupported("9.7.5.3", "CMaps based on other embedded CMaps")),
        };
        let map = Self::parse(&decode_stream(&stream)?, base)?;
        Ok((map, reader.get(&stream.dict, "WMode")? == Object::Integer(1)))
    }

    fn parse(data: &[u8], base: Option<Self>) -> Result<Self> {
        let mut map = base.unwrap_or_default();
        let mut parser = Parser::with_options(data, ParserOptions { max_depth: 16, allow_references: false });
        let mut operands: Vec<Object> = Vec::new();
        let code = |o: &Object| match o {
            Object::String(s) if (1..=4).contains(&s.as_bytes().len()) => {
                Some((s.as_bytes().len(), value(s.as_bytes())))
            }
            _ => None,
        };
        while let Some(item) = parser.parse_item()? {
            let keyword = match item {
                Item::Object(object) => {
                    operands.push(object);
                    continue;
                }
                Item::Keyword(keyword, _) => keyword,
            };
            match keyword {
                b"endcodespacerange" => {
                    for [low, high] in operands.as_chunks::<2>().0 {
                        if let (Some((n, low)), Some((_, high))) = (code(low), code(high)) {
                            map.spaces.push((n, low, high));
                        }
                    }
                }
                b"endcidrange" => {
                    for [low, high, cid] in operands.as_chunks::<3>().0 {
                        if let (Some((n, low)), Some((_, high)), Some(cid)) = (code(low), code(high), cid.as_integer())
                        {
                            map.ranges.push((n, low, high, cid));
                        }
                    }
                }
                b"endcidchar" => {
                    for [c, cid] in operands.as_chunks::<2>().0 {
                        if let (Some((n, c)), Some(cid)) = (code(c), cid.as_integer()) {
                            map.ranges.push((n, c, c, cid));
                        }
                    }
                }
                b"usecmap" => match operands.last().and_then(Object::as_name) {
                    Some(name) if *name == "Identity-H" || *name == "Identity-V" => {
                        let identity = Self::identity();
                        map.spaces.extend(identity.spaces);
                        map.ranges.splice(0..0, identity.ranges);
                    }
                    _ => return Err(Error::unsupported("9.7.5.2", "CMaps based on other predefined CMaps")),
                },
                _ => {}
            }
            operands.clear();
        }
        if map.spaces.is_empty() {
            return Err(err("a CMap has no code space (9.7.5.4)"));
        }
        Ok(map)
    }
}

/// Displacement and position vector of CIDs in vertical writing (`W2`), and
/// the defaults (`DW2`).
type Vertical = (BTreeMap<i64, [f64; 3]>, [f64; 2]);

#[derive(Debug, Clone)]
enum Kind {
    /// The width of every code; `None` if it is not known.
    Simple(Vec<Option<f64>>),
    Composite {
        map: CidMap,
        widths: BTreeMap<i64, f64>,
        default: f64,
        vertical: Option<Vertical>,
    },
}

/// A character, its code and its advance width.
pub(crate) type Coded = (char, Vec<u8>, f64);

/// A font of an existing file.
#[derive(Debug, Clone)]
pub(crate) struct GlyphFont {
    kind: Kind,
    /// From glyph space to text space.
    matrix: Matrix,
    /// The extent above and below the baseline in text space.
    heights: (f64, f64),
    /// The boxes of the glyphs of Type 3 fonts.
    boxes: BTreeMap<u8, Rect>,
    unicode: BTreeMap<Vec<u8>, String>,
}

/// A glyph of a string, for font size 1.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Glyph {
    /// The number of bytes of its code.
    pub(crate) length: usize,
    /// The displacement: to the right, or upwards in vertical writing.
    pub(crate) advance: f64,
    /// What the glyph covers, relative to the current point.
    pub(crate) area: Rect,
    /// Whether `area` is the box that a Type 3 font states. Other boxes have
    /// room around the glyph.
    pub(crate) is_exact: bool,
    /// Whether word spacing applies (9.3.3).
    pub(crate) is_space: bool,
    pub(crate) text: Option<String>,
    /// The CID (9.7.4), for composite fonts.
    pub(crate) cid: Option<i64>,
}

impl GlyphFont {
    pub(crate) fn read(file: &PdfFile<'_>, dict: &Dictionary) -> Result<Self> {
        let reader = FontReader { file, dict };
        let mut unicode = BTreeMap::new();
        if let Some(Some(IndirectBody::Stream(map))) =
            dict.get_reference("ToUnicode").map(|id| file.get(id)).transpose()?
        {
            unicode = decode_stream(&map).and_then(|data| read_unicode(&data)).unwrap_or_default();
        }
        let per_thousand = Matrix::scale(0.001, 0.001);
        match dict.get_name("Subtype").map(Name::as_bytes) {
            Some(b"Type1" | b"MMType1" | b"TrueType") => {
                let (widths, heights) = reader.code_widths()?;
                for (code, c) in reader.encoding().unwrap_or_default() {
                    unicode.entry(vec![code]).or_insert_with(|| c.into());
                }
                let kind = Kind::Simple(widths);
                Ok(Self { kind, matrix: per_thousand, heights, boxes: BTreeMap::new(), unicode })
            }
            Some(b"Type3") => Self::type3(&reader, unicode),
            Some(b"Type0") => {
                let cid_font = reader.cid_font()?;
                let heights = reader.heights(&reader.dictionary(&cid_font, "FontDescriptor")?, (0.9, 0.25))?;
                let (map, is_vertical) = CidMap::read(&reader)?;
                let default = reader.get(&cid_font, "DW")?.as_number().unwrap_or(1000.0);
                let vertical = is_vertical.then(|| vertical_metrics(&reader, &cid_font)).transpose()?;
                let kind = Kind::Composite { map, widths: reader.cid_widths(&cid_font)?, default, vertical };
                Ok(Self { kind, matrix: per_thousand, heights, boxes: BTreeMap::new(), unicode })
            }
            _ => Err(err("a font has no valid Subtype (Table 108)")),
        }
    }

    fn type3(reader: &FontReader<'_, '_>, mut unicode: BTreeMap<Vec<u8>, String>) -> Result<Self> {
        let numbers = |key: &str| -> Result<Option<Vec<f64>>> {
            let Object::Array(items) = reader.get(reader.dict, key)? else { return Ok(None) };
            items.iter().map(|o| Ok(reader.file.resolve(o)?.as_number())).collect()
        };
        let matrix = match numbers("FontMatrix")?.as_deref() {
            Some(&[a, b, c, d, e, f]) => Matrix { a, b, c, d, e, f },
            _ => return Err(err("a Type 3 font shall have a FontMatrix (Table 110)")),
        };
        let (widths, _) = reader.code_widths()?;
        let default = match numbers("FontBBox")?.as_deref() {
            Some(&[a, b, c, d]) if a != c && b != d => Some(Rect::new(a, b, c, d)),
            _ => None,
        };
        let procedures = reader.dictionary(reader.dict, "CharProcs")?;
        let mut boxes = BTreeMap::new();
        // Codes without a description show nothing.
        let mut shown = BTreeSet::new();
        let mut code = 0i64;
        let encoding = reader.dictionary(reader.dict, "Encoding")?;
        for item in reader.get(&encoding, "Differences")?.as_array().unwrap_or_default() {
            match reader.file.resolve(item)? {
                Object::Integer(i) => code = i,
                Object::Name(name) => {
                    let Ok(index) = u8::try_from(code) else { break };
                    code += 1;
                    if let Some(c) = glyph_character(name.as_bytes()) {
                        unicode.entry(vec![index]).or_insert_with(|| c.into());
                    }
                    let procedure = procedures.get_bytes(name.as_bytes()).and_then(Object::as_reference);
                    let procedure = procedure.map(|id| reader.file.get(id)).transpose()?.flatten();
                    if procedure.is_some() {
                        shown.insert(index);
                    }
                    if let Some(area) = procedure.as_ref().and_then(stated_box).or(default) {
                        boxes.insert(index, area);
                    }
                }
                _ => {}
            }
        }
        unicode.retain(|code, _| matches!(code[..], [code] if shown.contains(&code)));
        Ok(Self { kind: Kind::Simple(widths), matrix, heights: (1.0, 0.3), boxes, unicode })
    }

    /// The characters of a simple font with code and width in thousandths of
    /// the font size, and the ascent and descent for font size 1.
    pub(crate) fn characters(&self) -> Result<(Vec<Coded>, (f64, f64))> {
        let mut out = Vec::new();
        let (mut top, mut bottom) = (0.0f64, 0.0f64);
        for (code, text) in &self.unicode {
            let mut characters = text.chars();
            if let (Some(c), None) = (characters.next(), characters.next()) {
                let glyph = self.next(code)?;
                top = top.max(glyph.area.ury);
                bottom = bottom.min(glyph.area.lly);
                out.push((c, code.clone(), glyph.advance * 1000.0));
            }
        }
        Ok((out, (top, -bottom)))
    }

    pub(crate) fn is_vertical(&self) -> bool {
        matches!(self.kind, Kind::Composite { vertical: Some(_), .. })
    }

    /// The first glyph of a string that is not empty.
    pub(crate) fn next(&self, string: &[u8]) -> Result<Glyph> {
        let (ascent, descent) = self.heights;
        // Glyphs without width, such as accents, stand before or after the
        // current point.
        let across = |w: f64| if w.abs() < 1e-6 { (-0.5, 0.5) } else { (w.min(0.0), w.max(0.0)) };
        match &self.kind {
            Kind::Simple(widths) => {
                let code = string[0];
                let width = widths[usize::from(code)].ok_or_else(|| {
                    Error::unsupported("9.6.2.2", format!("the width of character code {code} in a standard font"))
                })?;
                // The displacement is (w, 0) in glyph space (9.4.4).
                let advance = self.matrix.a * width;
                let (left, right) = across(advance);
                let mut area = Rect { llx: left, lly: -descent, urx: right, ury: ascent };
                let stated = self.boxes.get(&code);
                if let Some(b) = stated {
                    let corners = [(b.llx, b.lly), (b.urx, b.lly), (b.urx, b.ury), (b.llx, b.ury)];
                    area = crate::redact_path::bounds(corners.map(|(x, y)| self.matrix.apply(x, y))).unwrap_or(area);
                }
                let text = self.unicode.get(&string[..1]).cloned();
                Ok(Glyph {
                    length: 1,
                    advance,
                    area,
                    is_exact: stated.is_some(),
                    is_space: code == 32,
                    text,
                    cid: None,
                })
            }
            Kind::Composite { map, widths, default, vertical } => {
                let (length, cid) = map.next(string);
                let code = &string[..length];
                let width = widths.get(&cid).copied().unwrap_or(*default) / 1000.0;
                let (left, right) = across(width);
                let (advance, area) = match vertical {
                    None => (width, Rect { llx: left, lly: -descent, urx: right, ury: ascent }),
                    Some((metrics, [origin, down])) => {
                        // By default, the glyph is centred (Table 115).
                        let metrics = metrics.get(&cid).copied().unwrap_or([*down, width * 500.0, *origin]);
                        let [down, x, y] = metrics.map(|v| v / 1000.0);
                        let area = Rect {
                            llx: left - x,
                            lly: (-y - descent).min(down),
                            urx: right - x,
                            ury: (-y + ascent).max(0.0),
                        };
                        (down, area)
                    }
                };
                let text = self.unicode.get(code).cloned();
                Ok(Glyph { length, advance, area, is_exact: false, is_space: code == b" ", text, cid: Some(cid) })
            }
        }
    }
}

/// The box that a glyph description of a Type 3 font states (Table 111).
fn stated_box(procedure: &IndirectBody) -> Option<Rect> {
    let data = decode_stream(procedure.as_stream()?).ok()?;
    let op = parse_content(&data).ok()?.into_iter().find(|op| op.operator == b"d1")?;
    let v: Vec<f64> = op.operands.iter().map(Object::as_number).collect::<Option<_>>()?;
    let area = Rect::new(v[2], v[3], v[4], v[5]);
    (area.width() > 0.0 && area.height() > 0.0).then_some(area)
}

/// `W2` and `DW2` (9.7.4.3).
fn vertical_metrics(reader: &FontReader<'_, '_>, cid_font: &Dictionary) -> Result<Vertical> {
    let bad = || err("W2 and DW2 shall contain CIDs and metrics (9.7.4.3)");
    let number = |o: &Object| reader.file.resolve(o)?.as_number().ok_or_else(bad);
    let default = match reader.get(cid_font, "DW2")? {
        Object::Array(v) if v.len() == 2 => [number(&v[0])?, number(&v[1])?],
        _ => [880.0, -1000.0],
    };
    let mut out = BTreeMap::new();
    let items = reader.get(cid_font, "W2")?;
    let mut items = items.as_array().unwrap_or_default().iter();
    while let Some(first) = items.next() {
        let first = reader.file.resolve(first)?.as_integer().ok_or_else(bad)?;
        match reader.file.resolve(items.next().ok_or_else(bad)?)? {
            Object::Array(list) => {
                for (cid, [w, x, y]) in (first..).zip(list.as_chunks::<3>().0) {
                    out.insert(cid, [number(w)?, number(x)?, number(y)?]);
                }
            }
            Object::Integer(last) if (0..=0xFFFF).contains(&first) && last <= 0xFFFF => {
                let mut metrics = [0.0; 3];
                for value in &mut metrics {
                    *value = number(items.next().ok_or_else(bad)?)?;
                }
                out.extend((first..=last).map(|cid| (cid, metrics)));
            }
            _ => return Err(bad()),
        }
    }
    Ok((out, default))
}

/// The texts of the codes of a ToUnicode CMap (9.10.3).
pub(crate) fn read_unicode(data: &[u8]) -> Result<BTreeMap<Vec<u8>, String>> {
    const LIMIT: usize = 0x2_0000;
    let string = |o: &Object| if let Object::String(s) = o { Some(s.as_bytes().to_vec()) } else { None };
    let units = |bytes: &[u8]| bytes.as_chunks().0.iter().map(|&b| u16::from_be_bytes(b)).collect::<Vec<u16>>();
    let mut parser = Parser::with_options(data, ParserOptions { max_depth: 16, allow_references: false });
    let mut operands: Vec<Object> = Vec::new();
    let mut out = BTreeMap::new();
    while let Some(item) = parser.parse_item()? {
        let keyword = match item {
            Item::Object(object) => {
                operands.push(object);
                continue;
            }
            Item::Keyword(keyword, _) => keyword,
        };
        if keyword == b"endbfchar" {
            for [code, text] in operands.as_chunks::<2>().0 {
                if let (Some(code), Some(text)) = (string(code), string(text)) {
                    out.insert(code, String::from_utf16_lossy(&units(&text)));
                }
            }
        } else if keyword == b"endbfrange" {
            for [first, last, target] in operands.as_chunks::<3>().0 {
                let (Some(first), Some(last)) = (string(first), string(last)) else { continue };
                if first.is_empty() || first.len() != last.len() || first.len() > 4 || value(&last) < value(&first) {
                    continue;
                }
                for offset in 0..=(value(&last) - value(&first)).min(0xFFFF) {
                    let code = (value(&first) + offset).to_be_bytes()[4 - first.len()..].to_vec();
                    let text = match target {
                        Object::Array(list) => list.get(offset as usize).and_then(string).map(|t| units(&t)),
                        // The last unit counts up.
                        other => string(other).map(|t| {
                            let mut units = units(&t);
                            if let Some(unit) = units.last_mut() {
                                *unit = unit.wrapping_add(offset as u16);
                            }
                            units
                        }),
                    };
                    if let Some(text) = text {
                        out.insert(code, String::from_utf16_lossy(&text));
                    }
                    if out.len() > LIMIT {
                        return Err(Error::new(ErrorKind::LimitExceeded, "a ToUnicode CMap has too many entries"));
                    }
                }
            }
        }
        operands.clear();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_of_embedded_cmaps() {
        let data = b"begincmap 2 begincodespacerange <00> <80> <8140> <9FFC> endcodespacerange\n\
            1 begincidrange <20> <7E> 1 endcidrange 1 begincidchar <8145> 700 endcidchar endcmap";
        let map = CidMap::parse(data, None).unwrap();
        assert_eq!(map.next(b"A!"), (1, 34));
        assert_eq!(map.next(&[0x81, 0x45, 0x20]), (2, 700));
        assert_eq!(map.next(&[0x81, 0x46]), (2, 0));
        // The second byte is outside of its range.
        assert_eq!(map.next(&[0x81, 0x20]), (1, 0));
        assert_eq!(map.next(&[0xFF]), (1, 0));
        assert!(CidMap::parse(b"begincmap endcmap", None).is_err());
        assert!(CidMap::parse(b"/UniGB-UCS2-H usecmap", None).is_err());
        assert_eq!(CidMap::parse(b"/Identity-H usecmap", None).unwrap().next(&[1, 2]), (2, 258));
    }

    #[test]
    fn texts_of_codes() {
        let map = read_unicode(
            b"1 beginbfchar <01> <00660069> endbfchar 2 beginbfrange <10> <12> <0061> <20> <21> [<0041> <D83DDE00>] endbfrange",
        )
        .unwrap();
        assert_eq!(map[&vec![1]], "fi");
        assert_eq!((map[&vec![0x12]].as_str(), map[&vec![0x21]].as_str()), ("c", "😀"));
    }
}
