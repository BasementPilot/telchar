//! Type 3 fonts (ISO 32000-2 9.6.4): glyphs that are drawn with graphics
//! operators, for bitmap fonts, pictograms and coloured letters.
//!
//! ```
//! use telchar_document::{DocumentBuilder, FillRule, PageBuilder, Rect, Type3Font, Type3Glyph};
//!
//! let mut doc = DocumentBuilder::new();
//! let mut font = Type3Font::new("Shapes", 1000.0);
//! let mut square = Type3Glyph::uncolored(1000.0, Rect::new(0.0, 0.0, 750.0, 750.0));
//! square.content().rect(0.0, 0.0, 750.0, 750.0).fill(FillRule::NonZero);
//! font.add_glyph('■', square)?;
//! let font = doc.add_type3_font(font)?;
//!
//! let mut page = PageBuilder::new(Rect::a5());
//! page.content().fill_rgb(0.8, 0.0, 0.0);
//! page.draw_text(&mut doc, font, 24.0, 50.0, 500.0, "■■■")?;
//! doc.add_page(page)?;
//! let bytes = doc.finish()?;
//! # assert!(telchar_document::Document::open(&bytes)?.check().is_empty());
//! # Ok::<(), telchar_syntax::Error>(())
//! ```

use crate::builder::{DocumentBuilder, Resources};
use crate::content::{ContentBuilder, Operation, parse_content};
use crate::geometry::{Matrix, Rect, number, numbers};
use crate::text::{FontId, ShapedText, is_standard_latin, round3, unicode_cmap};
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::Version;
use telchar_fonts::Need;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result};

fn err(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, message)
}

/// The description of one glyph: a small content stream in the glyph
/// coordinate system, with the origin of the glyph at (0, 0).
#[derive(Debug, Clone)]
pub struct Type3Glyph {
    width: f64,
    bbox: Rect,
    colored: bool,
    content: ContentBuilder,
}

impl Type3Glyph {
    /// A glyph that is only a shape (`d1`). It is painted in the current
    /// fill and stroke colours of the text. Its content shall not specify
    /// colours or paint images other than stencil masks.
    ///
    /// `width` is the distance to the next glyph. `bbox` shall enclose all
    /// marks, including the width of lines; what lies outside may be cut off.
    ///
    /// Prefer filled shapes: programs disagree about the colour of lines in
    /// such glyphs. Some take the fill colour, others black, instead of the
    /// stroke colour.
    #[must_use]
    pub fn uncolored(width: f64, bbox: Rect) -> Self {
        Self { width, bbox, colored: false, content: ContentBuilder::uncolored() }
    }

    /// A glyph that specifies its own colours (`d0`). Parts for which it does
    /// not set a colour have the colour of the text.
    #[must_use]
    pub fn colored(width: f64, bbox: Rect) -> Self {
        Self { colored: true, content: ContentBuilder::new(), ..Self::uncolored(width, bbox) }
    }

    /// A glyph without marks, such as a space.
    #[must_use]
    pub fn space(width: f64) -> Self {
        Self::uncolored(width, Rect::from_size(0.0, 0.0))
    }

    /// The content stream. Line width, cap, join, miter limit and dash
    /// pattern start with their initial values (Table 51), not with those of
    /// the page, and text parameters, too.
    pub fn content(&mut self) -> &mut ContentBuilder {
        &mut self.content
    }
}

/// A Type 3 font under construction, for [`DocumentBuilder::add_type3_font`].
/// It has up to 256 glyphs, one for each character.
#[derive(Debug, Clone)]
pub struct Type3Font {
    name: String,
    matrix: Matrix,
    italic_angle: f64,
    glyphs: BTreeMap<char, Type3Glyph>,
    resources: Resources,
}

impl Type3Font {
    /// A font whose glyph coordinate system has this number of units for the
    /// font size, usually 1000. The name is for information only; it shall
    /// consist of printable ASCII characters.
    #[must_use]
    pub fn new(name: impl Into<String>, units_per_em: f64) -> Self {
        Self {
            name: name.into(),
            matrix: Matrix::scale(1.0 / units_per_em, 1.0 / units_per_em),
            italic_angle: 0.0,
            glyphs: BTreeMap::new(),
            resources: Resources::default(),
        }
    }

    /// Sets the font matrix, which maps glyph space to text space. Text
    /// always advances horizontally, even if the matrix rotates the glyphs.
    pub fn set_matrix(&mut self, matrix: Matrix) -> &mut Self {
        self.matrix = matrix;
        self
    }

    /// Sets the slant in degrees counterclockwise from the vertical, which
    /// is negative for usual italics.
    pub fn set_italic_angle(&mut self, degrees: f64) -> &mut Self {
        self.italic_angle = degrees;
        self
    }

    /// The resources of all glyph descriptions (7.8.3).
    pub fn resources(&mut self) -> &mut Resources {
        &mut self.resources
    }

    /// Adds the glyph for a character. Text extraction yields that character.
    pub fn add_glyph(&mut self, character: char, glyph: Type3Glyph) -> Result<&mut Self> {
        if self.glyphs.contains_key(&character) {
            return Err(err(format!("the font has two glyphs for U+{:04X}", u32::from(character))));
        }
        self.glyphs.insert(character, glyph);
        Ok(self)
    }
}

/// A Type 3 font of the document that is being built.
#[derive(Debug, Clone)]
pub(crate) struct Type3Entry {
    /// The font dictionary, which is written at the end.
    pub(crate) id: ObjectId,
    dict: Dictionary,
    /// The code and the advance in thousandths of text space units.
    glyphs: BTreeMap<char, (u8, f64)>,
}

impl Type3Entry {
    fn glyph(&self, c: char) -> Result<(u8, f64)> {
        self.glyphs
            .get(&c)
            .copied()
            .ok_or_else(|| err(format!("character U+{:04X} is not in the Type 3 font", u32::from(c))))
    }

    pub(crate) fn shape(&self, text: &str) -> Result<ShapedText> {
        if Need::of(text) >= Need::Order {
            return Err(Error::unsupported(
                "9.6.4",
                "text from right to left, or with letters that join or change places, in a Type 3 font",
            ));
        }
        let glyphs = text.chars().map(|c| self.glyph(c)).collect::<Result<Vec<_>>>()?;
        let codes: Vec<u16> = glyphs.iter().map(|g| g.0.into()).collect();
        Ok(ShapedText {
            colored: BTreeMap::new(),
            glyphs: codes.clone(),
            codes,
            advances: glyphs.iter().map(|g| g.1).collect(),
            kerning: vec![0.0; glyphs.len()],
            vertical: false,
            single_byte: true,
            replacements: Vec::new(),
            reversed_words: Vec::new(),
            offsets: Vec::new(),
            spaces: crate::text::spaces(text.chars()),
        })
    }

    pub(crate) fn write(self, doc: &mut DocumentBuilder) -> Result<()> {
        doc.set_object(self.id, self.dict)
    }
}

/// The codes of the characters: those of Latin 1 have their own number, so
/// that word spacing applies to the space (9.3.3).
fn assign_codes(characters: impl Iterator<Item = char> + Clone) -> Result<BTreeMap<u8, char>> {
    let mut codes: BTreeMap<u8, char> =
        characters.clone().filter_map(|c| Some((u8::try_from(u32::from(c)).ok()?, c))).collect();
    let preferred = (128..=255).chain(33..128).chain(0..=32).collect::<Vec<u8>>();
    let mut free = preferred.into_iter().filter(|code| !codes.contains_key(code)).collect::<Vec<u8>>().into_iter();
    for c in characters.filter(|&c| u32::from(c) > 255) {
        let code =
            free.next().ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "a Type 3 font has at most 256 glyphs"))?;
        codes.insert(code, c);
    }
    Ok(codes)
}

/// The operators that paint lines (Table 59).
const STROKING: [&[u8]; 6] = [b"S", b"s", b"B", b"B*", b"b", b"b*"];

/// The operators that set what a glyph description depends on but would
/// otherwise inherit from the page.
fn initial_state(doc: &DocumentBuilder, operations: &[Operation], resources: &Dictionary) -> String {
    let uses = |names: &[&[u8]]| operations.iter().any(|op| names.contains(&op.operator.as_slice()));
    // A form may paint lines or text, too.
    let form = operations.iter().filter(|op| op.operator == b"Do").any(|op| {
        let name = op.operands.first().and_then(Object::as_name);
        let id = name.and_then(|n| resources.get_dictionary("XObject")?.get_bytes(n.as_bytes())?.as_reference());
        !id.is_some_and(|id| crate::image::is_image(doc.object(id)))
    });
    let mut out = String::new();
    if form || uses(&STROKING) || uses(&[b"BT"]) {
        out.push_str("1 w 0 J 0 j 10 M [] 0 d\n");
    }
    if form || uses(&[b"BT"]) {
        // In a text object, because the Windows PDF engine does not show
        // glyphs with these operators elsewhere.
        out.push_str("BT\n0 Tc 0 Tw 100 Tz 0 TL 0 Tr 0 Ts\nET\n");
    }
    if operations.iter().any(paints_inline_picture) {
        // Without effect, but Acrobat paints inline images black in glyphs
        // that have no colour operator.
        out.push_str("q 0 g Q\n");
    }
    out
}

/// Whether an operation paints an inline image that is not a stencil mask.
pub(crate) fn paints_inline_picture(operation: &Operation) -> bool {
    operation.inline_image().is_some_and(|image| image.dict.get("ImageMask") != Some(&Object::Boolean(true)))
}

/// The operators that are ignored in uncoloured content (8.6.8).
pub(crate) const COLOR_OPERATORS: [&[u8]; 14] =
    [b"CS", b"cs", b"SC", b"SCN", b"sc", b"scn", b"G", b"g", b"RG", b"rg", b"K", b"k", b"ri", b"sh"];

/// The graphics state parameters that are ignored there.
pub(crate) const COLOR_STATE: [&str; 8] = ["TR", "TR2", "HT", "BG", "BG2", "UCR", "UCR2", "UseBlackPtComp"];

/// Checks that content that shall not specify colours does not do it: an
/// uncoloured pattern or glyph, and the forms that it paints (8.6.8). A
/// reader would ignore the colours and images.
pub(crate) fn check_uncolored(doc: &DocumentBuilder, operations: &[Operation], resources: &Dictionary) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![(operations.to_vec(), resources.clone())];
    while let Some((operations, resources)) = stack.pop() {
        let resources = |key: &str| match resources.get(key) {
            Some(Object::Dictionary(d)) => Some(d),
            Some(Object::Reference(id)) => match doc.object(*id) {
                Some(IndirectBody::Object(Object::Dictionary(d))) => Some(d),
                _ => None,
            },
            _ => None,
        };
        for op in &operations {
            if COLOR_OPERATORS.contains(&op.operator.as_slice()) {
                let message = format!("uncoloured content shall not use the operator {} (8.6.8)", op.operator_str());
                return Err(err(message));
            }
            if paints_inline_picture(op) {
                return Err(err("uncoloured content shall only paint images that are stencil masks (8.6.8)"));
            }
            if let (b"gs", Some(Object::Name(name))) = (op.operator.as_slice(), op.operands.first()) {
                let state = match resources("ExtGState").and_then(|d| d.get_bytes(name.as_bytes())) {
                    Some(Object::Reference(id)) => doc.object(*id).and_then(IndirectBody::dictionary),
                    other => other.and_then(Object::as_dictionary),
                };
                if let Some(key) = COLOR_STATE.iter().find(|key| state.is_some_and(|d| d.contains_key(key))) {
                    let message =
                        format!("uncoloured content shall not use the graphics state parameter {key} (8.6.8)");
                    return Err(err(message));
                }
            }
            let (b"Do", Some(Object::Name(name))) = (op.operator.as_slice(), op.operands.first()) else { continue };
            let Some(id) = resources("XObject").and_then(|d| d.get_bytes(name.as_bytes())?.as_reference()) else {
                continue;
            };
            let object = doc.object(id);
            if crate::image::is_image(object) && !crate::image::is_stencil(object) {
                return Err(err("uncoloured content shall only paint images that are stencil masks (8.6.8)"));
            }
            if let Some(IndirectBody::Stream(form)) = object
                && !crate::image::is_image(object)
                && seen.insert(id)
            {
                let operations = parse_content(&crate::decode::decode_stream(form)?)?;
                stack.push((operations, form.dict.get_dictionary("Resources").cloned().unwrap_or_default()));
            }
        }
    }
    Ok(())
}

impl DocumentBuilder {
    /// Adds a Type 3 font (9.6.4). It is used like other fonts, with
    /// [`crate::PageBuilder::draw_text`] or [`DocumentBuilder::shape`], but not for
    /// vertical text or form fields.
    ///
    /// Such fonts have no hints and are not suited for normal text.
    pub fn add_type3_font(&mut self, font: Type3Font) -> Result<FontId> {
        if font.name.is_empty() || !font.name.bytes().all(|b| b.is_ascii_graphic() && !b"[](){}<>/%".contains(&b)) {
            return Err(err("the name of a Type 3 font shall be printable ASCII without spaces and delimiters"));
        }
        let m = font.matrix;
        let determinant = m.a * m.d - m.b * m.c;
        if !m.to_array().iter().all(|v| v.is_finite()) || !determinant.is_normal() {
            return Err(err("the FontMatrix shall be finite and invertible (Table 110)"));
        }
        if !(-90.0..=90.0).contains(&font.italic_angle) {
            return Err(err("the italic angle shall be between -90 and 90 degrees"));
        }
        if font.glyphs.is_empty() {
            return Err(err("a Type 3 font needs at least one glyph"));
        }
        let resources = font.resources.to_dictionary();
        let mut procedures = Dictionary::new();
        let mut entry = Type3Entry { id: self.reserve(), dict: Dictionary::new(), glyphs: BTreeMap::new() };
        let mut bounds: Option<Rect> = None;
        let mut widths: BTreeMap<u8, f64> = BTreeMap::new();
        let mut differences = Vec::new();
        let codes = assign_codes(font.glyphs.keys().copied())?;
        for (&code, &c) in &codes {
            let Some(glyph) = font.glyphs.get(&c) else { continue };
            let context = |e: Error| Error { message: format!("glyph U+{:04X}: {}", u32::from(c), e.message), ..e };
            let b = glyph.bbox;
            if !glyph.width.is_finite() || !b.is_finite() {
                return Err(context(err("the width and the bounding box shall be finite")));
            }
            let content = glyph.content.clone().finish().map_err(context)?;
            let operations = parse_content(&content).map_err(context)?;
            if !glyph.colored {
                check_uncolored(self, &operations, &resources).map_err(context)?;
            }
            // The first operator gives the metrics (Table 111).
            let mut data = ContentBuilder::new();
            if glyph.colored {
                data.op(&[glyph.width, 0.0], "d0");
            } else {
                data.op(&[glyph.width, 0.0, b.llx, b.lly, b.urx, b.ury], "d1");
            }
            data.raw(initial_state(self, &operations, &resources).as_bytes());
            data.raw(&content);
            let stream = self.add_stream(Dictionary::new(), &data.finish()?);
            // Names that programs understand even without ToUnicode.
            let name = match u32::from(c) {
                n @ ..=0xFFFF => format!("uni{n:04X}"),
                n => format!("u{n:X}"),
            };
            let name = Name::new(name.into_bytes())?;
            if code.checked_sub(1).is_none_or(|previous| !codes.contains_key(&previous)) {
                differences.push(Object::from(i64::from(code)));
            }
            differences.push(Object::Name(name.clone()));
            procedures.insert(name, stream);
            if b.width() > 0.0 || b.height() > 0.0 {
                bounds =
                    Some(bounds.map_or(b, |a| {
                        Rect::new(a.llx.min(b.llx), a.lly.min(b.lly), a.urx.max(b.urx), a.ury.max(b.ury))
                    }));
            }
            widths.insert(code, glyph.width);
            entry.glyphs.insert(c, (code, round3(glyph.width * m.a * 1000.0)));
        }
        let first = widths.keys().next().copied().unwrap_or(0);
        let last = widths.keys().next_back().copied().unwrap_or(0);
        let list = (first..=last).map(|code| number(widths.get(&code).copied().unwrap_or(0.0))).collect();
        let list = self.add_object(Object::Array(list));
        let encoding =
            Dictionary::new().with("Type", Object::name("Encoding")).with("Differences", Object::Array(differences));
        let texts: Vec<(u16, String)> = codes.iter().map(|(&code, &c)| (code.into(), c.into())).collect();
        let unicode = unicode_cmap(texts.iter().map(|(code, text)| (*code, text.as_str())), 1);
        let unicode = self.add_stream(Dictionary::new(), unicode.as_bytes());
        let bounds = bounds.unwrap_or(Rect::from_size(0.0, 0.0)).to_object();
        let mut dict = Dictionary::new()
            .with("Type", Object::name("Font"))
            .with("Subtype", Object::name("Type3"))
            .with("FontBBox", bounds.clone())
            .with("FontMatrix", numbers(&m.to_array()))
            .with("CharProcs", procedures)
            .with("Encoding", encoding)
            .with("FirstChar", i64::from(first))
            .with("LastChar", i64::from(last))
            .with("Widths", list)
            .with("Resources", resources)
            .with("ToUnicode", unicode);
        // Required in tagged documents, possible since PDF 1.5 (9.8.1).
        if self.version() >= (Version { major: 1, minor: 5 }) {
            let mut lengths = widths.values();
            let fixed = lengths.next().is_some_and(|first| widths.len() > 1 && lengths.all(|w| w == first));
            let latin = codes.values().all(|&c| is_standard_latin(c));
            let descriptor = Dictionary::new()
                .with("Type", Object::name("FontDescriptor"))
                .with("FontName", Object::Name(Name::new(font.name.into_bytes())?))
                .with(
                    "Flags",
                    i64::from(fixed) | if latin { 32 } else { 4 } | if font.italic_angle == 0.0 { 0 } else { 64 },
                )
                .with("FontBBox", bounds)
                .with("ItalicAngle", number(font.italic_angle));
            dict.set("FontDescriptor", self.add_object(descriptor));
        }
        entry.dict = dict;
        Ok(self.add_type3_entry(entry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        let codes = assign_codes("aé Ωア".chars()).unwrap();
        assert_eq!(codes.into_iter().collect::<Vec<_>>(), [(32, ' '), (97, 'a'), (128, 'Ω'), (129, 'ア'), (233, 'é')]);
        // Every code can be used, the one for the space last.
        let many = || (0x4E00..).filter_map(char::from_u32);
        let codes = assign_codes(many().take(256)).unwrap();
        assert_eq!(codes.len(), 256);
        assert_eq!(codes[&32], char::from_u32(0x4EFF).unwrap());
        assert_eq!(assign_codes(many().take(257)).unwrap_err().kind, ErrorKind::LimitExceeded);
        assert!(assign_codes(" ".chars().chain(many().take(256)).collect::<Vec<_>>().into_iter()).is_err());
    }
}
