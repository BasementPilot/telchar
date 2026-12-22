//! Where the glyphs of text in existing files are (ISO 32000-2 9.4.4), and
//! which characters they stand for.

use crate::cmap::{CMap, to_unicode};
use crate::content::parse_content;
use crate::decode::decode_with;
use crate::field_font::{FontReader, MAX_RANGES, glyph_character};
use crate::geometry::{Matrix, Rect};
use crate::structure::err;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use telchar_file::PdfFile;
use telchar_syntax::{Dictionary, Error, IndirectBody, Name, Object, ObjectId, Result};

/// Displacement and position vector of CIDs in vertical writing (`W2`), and
/// the defaults (`DW2`).
type Vertical = (BTreeMap<i64, [f64; 3]>, [f64; 2]);

#[derive(Debug, Clone)]
enum Kind {
    /// The width of every code; `None` if it is not known.
    Simple(Vec<Option<f64>>),
    Composite {
        map: CMap,
        /// The characters of the CIDs.
        texts: BTreeMap<u16, String>,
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
    /// What the glyphs of Type 3 fonts consist of.
    descriptions: Option<Arc<GlyphDescriptions>>,
    /// The streams with these, for each code.
    procedures: BTreeMap<u8, ObjectId>,
    unicode: BTreeMap<Vec<u8>, String>,
}

/// The content streams that paint the glyphs of a Type 3 font (9.6.4).
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphDescriptions {
    matrix: Matrix,
    resources: Option<Dictionary>,
    contents: BTreeMap<u8, Vec<u8>>,
}

impl GlyphDescriptions {
    /// The content stream for a character code. `None` if it has none.
    #[must_use]
    pub fn content(&self, code: u8) -> Option<&[u8]> {
        self.contents.get(&code).map(Vec::as_slice)
    }

    /// From glyph space to text space (`FontMatrix`).
    #[must_use]
    pub fn matrix(&self) -> Matrix {
        self.matrix
    }

    /// The resources of the content streams. Without them, those of the page
    /// are used.
    #[must_use]
    pub fn resources(&self) -> Option<&Dictionary> {
        self.resources.as_ref()
    }
}

/// A glyph of a string, for font size 1.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Glyph {
    /// The number of bytes of its code.
    pub(crate) length: usize,
    /// The displacement: to the right, or upwards in vertical writing.
    pub(crate) advance: f64,
    /// The position vector of vertical writing (9.7.4.3): the current point
    /// as seen from the origin of the glyph.
    pub(crate) origin: (f64, f64),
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
        Self::with_reader(&FontReader::new(file, dict))
    }

    pub(crate) fn with_reader(reader: &FontReader<'_, '_>) -> Result<Self> {
        let FontReader { file, dict, .. } = reader;
        let mut unicode = to_unicode(file, dict).unwrap_or_default();
        match dict.get_name("Subtype").map(Name::as_bytes) {
            Some(b"Type1" | b"MMType1" | b"TrueType") => {
                let (widths, heights) = reader.code_widths()?;
                for (code, text) in reader.texts().unwrap_or_default() {
                    unicode.entry(vec![code]).or_insert(text);
                }
                let kind = Kind::Simple(widths);
                Ok(Self::plain(kind, heights, unicode))
            }
            Some(b"Type3") => Self::type3(reader, unicode),
            Some(b"Type0") => {
                let cid_font = reader.cid_font()?;
                let heights = reader.heights(&reader.dictionary(&cid_font, "FontDescriptor")?, (0.9, 0.25))?;
                let map = CMap::read(reader)?;
                let is_vertical = map.is_vertical;
                let default = reader.get(&cid_font, "DW")?.as_number().unwrap_or(1000.0);
                let vertical = is_vertical.then(|| vertical_metrics(reader, &cid_font)).transpose()?;
                let texts = map.texts(reader, &cid_font)?;
                let kind = Kind::Composite { map, texts, widths: reader.cid_widths(&cid_font)?, default, vertical };
                Ok(Self::plain(kind, heights, unicode))
            }
            _ => Err(err("a font has no valid Subtype (Table 108)")),
        }
    }

    fn plain(kind: Kind, heights: (f64, f64), unicode: BTreeMap<Vec<u8>, String>) -> Self {
        let (boxes, procedures) = (BTreeMap::new(), BTreeMap::new());
        Self { kind, matrix: Matrix::scale(0.001, 0.001), heights, boxes, descriptions: None, procedures, unicode }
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
        let resources = match reader.get(reader.dict, "Resources")? {
            Object::Dictionary(resources) => Some(resources),
            _ => None,
        };
        let procedures = reader.dictionary(reader.dict, "CharProcs")?;
        let mut boxes = BTreeMap::new();
        let mut contents = BTreeMap::new();
        let mut streams = BTreeMap::new();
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
                    let text = || telchar_fonts::glyph_name::text(std::str::from_utf8(name.as_bytes()).ok()?);
                    if let Some(text) = glyph_character(name.as_bytes()).map(String::from).or_else(text) {
                        unicode.entry(vec![index]).or_insert(text);
                    }
                    let procedure = procedures.get_bytes(name.as_bytes()).and_then(Object::as_reference);
                    streams.extend(procedure.map(|id| (index, id)));
                    let procedure = procedure.map(|id| reader.file.get(id)).transpose()?.flatten();
                    if let Some(stream) = procedure.as_ref() {
                        shown.insert(index);
                        // Damaged glyphs show nothing.
                        let content = stream.as_stream().and_then(|stream| decode_with(reader.file, stream).ok());
                        contents.insert(index, content.unwrap_or_default());
                    }
                    let stated = procedure.as_ref().and_then(|p| stated_box(reader.file, p)).or(default);
                    let painted = || painted_box(reader, &resources, contents.get(&index)?);
                    if let Some(area) = stated.or_else(painted) {
                        boxes.insert(index, area);
                    }
                }
                _ => {}
            }
        }
        unicode.retain(|code, _| matches!(code[..], [code] if shown.contains(&code)));
        let descriptions = Some(Arc::new(GlyphDescriptions { matrix, resources, contents }));
        let (kind, heights) = (Kind::Simple(widths), (1.0, 0.3));
        Ok(Self { kind, matrix, heights, boxes, descriptions, procedures: streams, unicode })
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

    /// The width of a CID, and in vertical writing its displacement and the
    /// vertical part of its position vector, in thousandths of the font size.
    pub(crate) fn cid_metrics(&self, cid: i64) -> Option<(f64, Option<[f64; 2]>)> {
        let Kind::Composite { widths, default, vertical, .. } = &self.kind else { return None };
        let vertical = vertical
            .as_ref()
            .map(|(metrics, [origin, down])| metrics.get(&cid).map_or([*down, *origin], |&[down, _, y]| [down, y]));
        Some((widths.get(&cid).copied().unwrap_or(*default), vertical))
    }

    pub(crate) fn descriptions(&self) -> Option<&GlyphDescriptions> {
        self.descriptions.as_deref()
    }

    /// What the glyphs of a Type 3 font consist of that has no resources of its
    /// own, without some of the streams.
    pub(crate) fn borrowing(&self, gone: &BTreeSet<ObjectId>) -> impl Iterator<Item = &[u8]> {
        let glyphs = self.descriptions().filter(|glyphs| glyphs.resources().is_none());
        let is_there = |code: &u8| self.procedures.get(code).is_none_or(|id| !gone.contains(id));
        let contents = glyphs.into_iter().flat_map(|glyphs| &glyphs.contents);
        contents.filter(move |(code, _)| is_there(code)).map(|(_, content)| content.as_slice())
    }

    /// The stream that paints a glyph of a Type 3 font.
    pub(crate) fn procedure(&self, code: &[u8]) -> Option<ObjectId> {
        self.procedures.get(code.first()?).copied()
    }

    pub(crate) fn is_vertical(&self) -> bool {
        matches!(self.kind, Kind::Composite { vertical: Some(_), .. })
    }

    /// The first glyph of a string that is not empty.
    pub(crate) fn next(&self, string: &[u8]) -> Result<Glyph> {
        match self.next_or_guess(string) {
            (glyph, None) => Ok(glyph),
            (_, Some(error)) => Err(error),
        }
    }

    /// The first glyph of a string. If its width is not known, it is guessed,
    /// and there is an error, too.
    pub(crate) fn next_or_guess(&self, string: &[u8]) -> (Glyph, Option<Error>) {
        let (ascent, descent) = self.heights;
        // Glyphs without width, such as accents, stand before or after the
        // current point.
        let across = |w: f64| if w.abs() < 1e-6 { (-0.5, 0.5) } else { (w.min(0.0), w.max(0.0)) };
        match &self.kind {
            Kind::Simple(widths) => {
                let code = string[0];
                let known = widths[usize::from(code)];
                let error = known.is_none().then(|| {
                    Error::unsupported("9.6.2.2", format!("the width of character code {code} in a standard font"))
                });
                let width = known.unwrap_or(500.0);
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
                let glyph = Glyph {
                    length: 1,
                    advance,
                    origin: (0.0, 0.0),
                    area,
                    is_exact: stated.is_some(),
                    is_space: code == 32,
                    text,
                    cid: None,
                };
                (glyph, error)
            }
            Kind::Composite { map, texts, widths, default, vertical } => {
                let (length, cid) = map.next(string);
                let code = &string[..length];
                let width = widths.get(&cid).copied().unwrap_or(*default) / 1000.0;
                let (left, right) = across(width);
                let (advance, origin, area) = match vertical {
                    None => (width, (0.0, 0.0), Rect { llx: left, lly: -descent, urx: right, ury: ascent }),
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
                        (down, (x, y), area)
                    }
                };
                let of_cid = || texts.get(&u16::try_from(cid).ok()?);
                let text = self.unicode.get(code).or_else(of_cid).cloned();
                let glyph = Glyph {
                    length,
                    advance,
                    origin,
                    area,
                    is_exact: false,
                    is_space: code == b" ",
                    text,
                    cid: Some(cid),
                };
                (glyph, None)
            }
        }
    }
}

/// The box that a glyph description of a Type 3 font states (Table 111).
fn stated_box(file: &PdfFile<'_>, procedure: &IndirectBody) -> Option<Rect> {
    let data = decode_with(file, procedure.as_stream()?).ok()?;
    let op = parse_content(&data).ok()?.into_iter().find(|op| op.operator == b"d1")?;
    let v: Vec<f64> = op.operands.iter().map(Object::as_number).collect::<Option<_>>()?;
    let area = Rect::new(v[2], v[3], v[4], v[5]);
    (area.width() > 0.0 && area.height() > 0.0).then_some(area)
}

/// About what a glyph description paints, for fonts that do not state any box:
/// the current point of glyphs can be far away from what they show.
fn painted_box(reader: &FontReader<'_, '_>, resources: &Option<Dictionary>, content: &[u8]) -> Option<Rect> {
    let corners = |r: &Rect| [(r.llx, r.lly), (r.urx, r.lly), (r.urx, r.ury), (r.llx, r.ury)];
    let unit = Rect { llx: 0.0, lly: 0.0, urx: 1.0, ury: 1.0 };
    let mut points: Vec<(f64, f64)> = Vec::new();
    let mut paint = |matrix: &Matrix, area: &Rect| points.extend(corners(area).map(|(x, y)| matrix.apply(x, y)));
    let mut ctm = Matrix::IDENTITY;
    let mut saved = Vec::new();
    let (mut line, mut size, mut width) = (1.0f64, 1.0f64, 1.0f64);
    let mut leading = 0.0;
    let mut text = Matrix::IDENTITY;
    for op in parse_content(content).ok()? {
        let v: Vec<f64> = op.operands.iter().filter_map(Object::as_number).collect();
        match (op.operator.as_slice(), &v[..]) {
            (b"q", _) => saved.push((ctm, line, size, width, leading)),
            (b"Q", _) => (ctm, line, size, width, leading) = saved.pop().unwrap_or((ctm, line, size, width, leading)),
            (b"cm", &[a, b, c, d, e, f]) => ctm = Matrix { a, b, c, d, e, f }.then(&ctm),
            (b"w", &[w]) => line = w.abs(),
            (b"m" | b"l" | b"c" | b"v" | b"y", v) => {
                for &[x, y] in v.as_chunks::<2>().0 {
                    let half = line / 2.0;
                    paint(&ctm, &Rect { llx: x - half, lly: y - half, urx: x + half, ury: y + half });
                }
            }
            (b"re", &[x, y, w, h]) => paint(&ctm, &Rect::new(x, y, x + w, y + h)),
            (b"BI", _) => paint(&ctm, &unit),
            (b"Do", _) => {
                let Some(Object::Name(name)) = op.operands.last() else { continue };
                let objects = resources.as_ref().and_then(|r| reader.dictionary(r, "XObject").ok());
                let id = objects.as_ref().and_then(|o| o.get_bytes(name.as_bytes())).and_then(Object::as_reference);
                let Some(Ok(Some(IndirectBody::Stream(object)))) = id.map(|id| reader.file.get(id)) else { continue };
                let numbers = |key: &str| -> Option<Vec<f64>> {
                    let Object::Array(items) = reader.get(&object.dict, key).ok()? else { return None };
                    items.iter().map(|o| reader.file.resolve(o).ok()?.as_number()).collect()
                };
                match (numbers("BBox").as_deref(), numbers("Matrix").as_deref()) {
                    (Some(&[x, y, z, w]), Some(&[a, b, c, d, e, f])) => {
                        paint(&Matrix { a, b, c, d, e, f }.then(&ctm), &Rect::new(x, y, z, w));
                    }
                    (Some(&[x, y, z, w]), _) => paint(&ctm, &Rect::new(x, y, z, w)),
                    _ => paint(&ctm, &unit),
                }
            }
            (b"BT", _) => text = Matrix::IDENTITY,
            (b"Tf", &[s]) => size = s,
            (b"Tz", &[w]) => width = w / 100.0,
            (b"TL", &[l]) => leading = l,
            (b"Tm", &[a, b, c, d, e, f]) => text = Matrix { a, b, c, d, e, f },
            (b"Td" | b"TD", &[x, y]) => {
                text = Matrix::translate(x, y).then(&text);
                if op.operator == b"TD" {
                    leading = -y;
                }
            }
            (b"T*", _) => text = Matrix::translate(0.0, -leading).then(&text),
            (b"Tj" | b"TJ" | b"'" | b"\"", _) => {
                if matches!(op.operator.as_slice(), b"'" | b"\"") {
                    text = Matrix::translate(0.0, -leading).then(&text);
                }
                // Each character as wide as the font size.
                let mut at = 0.0f64;
                let (mut left, mut right) = (0.0f64, 0.0f64);
                let items = match op.operands.last() {
                    Some(Object::Array(items)) => items.as_slice(),
                    _ => op.operands.as_slice(),
                };
                for item in items {
                    match item {
                        Object::String(s) => at += s.as_bytes().len() as f64,
                        other => at -= other.as_number().unwrap_or(0.0) / 1000.0,
                    }
                    (left, right) = (left.min(at), right.max(at));
                }
                let area = Rect { llx: left, lly: -0.3, urx: right, ury: 1.0 };
                paint(&Matrix::scale(size * width, size).then(&text).then(&ctm), &area);
            }
            _ => {}
        }
    }
    let area = crate::redact_path::bounds(points)?;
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
    let mut room = MAX_RANGES;
    let items = reader.get(cid_font, "W2")?;
    let mut items = items.as_array().unwrap_or_default().iter();
    while let Some(first) = items.next() {
        let first = reader.file.resolve(first)?.as_integer().ok_or_else(bad)?;
        match reader.file.resolve(items.next().ok_or_else(bad)?)? {
            Object::Array(list) => {
                for (i, [w, x, y]) in (0..).zip(list.as_chunks::<3>().0) {
                    out.insert(first.checked_add(i).ok_or_else(bad)?, [number(w)?, number(x)?, number(y)?]);
                }
            }
            Object::Integer(last) if (0..=0xFFFF).contains(&first) && last <= 0xFFFF => {
                let mut metrics = [0.0; 3];
                for value in &mut metrics {
                    *value = number(items.next().ok_or_else(bad)?)?;
                }
                room -= last.saturating_sub(first).max(0);
                if room < 0 {
                    return Err(bad());
                }
                out.extend((first..=last).map(|cid| (cid, metrics)));
            }
            _ => return Err(bad()),
        }
    }
    Ok((out, default))
}
