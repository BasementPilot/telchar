//! Fonts for the text of form fields (ISO 32000-2 12.7.4.3): how characters
//! are encoded and how wide they are, for new fonts and for those of
//! existing forms.
//!
//! Programs that fill in a form type with the font that the field names, so
//! such a font contains all characters somebody may need, not only those in
//! use. Latin text uses a simple TrueType font with `WinAnsiEncoding`, which
//! every program can type with; other scripts need a Type 0 font.

use crate::builder::DocumentBuilder;
use crate::decode::decode_stream;
use crate::geometry::number;
use crate::glyph_font::{CidMap, GlyphFont};
use crate::standard_fonts as tables;
use crate::structure::err;
use crate::text::{EmbeddedFont, FontId, base_font_name, descriptor, round3, subset_tag};
use telchar_file::PdfFile;
use telchar_fonts::{Font, Outlines, subset_with_cmap};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Item, Name, Object, ObjectId, Parser, ParserOptions, PdfString, Result,
};
use std::collections::{BTreeMap, BTreeSet};

/// A font for the text of form fields, see
/// [`DocumentBuilder::add_field_font`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FieldFont(pub(crate) usize);

/// How to show text with a font.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextFont {
    /// The character code and the width (thousandths of the font size) of
    /// every character.
    codes: BTreeMap<char, (Vec<u8>, f64)>,
    /// Height above the baseline for font size 1.
    pub(crate) ascent: f64,
    /// Depth below the baseline for font size 1, not negative.
    pub(crate) descent: f64,
}

impl TextFont {
    /// The code and width of a character. No-break spaces and soft hyphens
    /// look like spaces and hyphens (Annex D.2, notes 5 and 6).
    fn glyph(&self, c: char) -> Option<&(Vec<u8>, f64)> {
        let like = match c {
            '\u{A0}' => ' ',
            '\u{AD}' => '-',
            // Units have characters of their own besides the Greek letters.
            '\u{B5}' => 'μ',
            '\u{2126}' => 'Ω',
            '\u{2206}' => 'Δ',
            _ => c,
        };
        self.codes.get(&c).or_else(|| self.codes.get(&like))
    }

    /// The first character that the font does not have.
    pub(crate) fn missing(&self, text: &str) -> Option<char> {
        text.chars().find(|&c| self.glyph(c).is_none())
    }

    pub(crate) fn encode(&self, text: &str) -> Result<PdfString> {
        let mut out = Vec::with_capacity(text.len());
        for c in text.chars() {
            let (code, _) = self.glyph(c).ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidContent,
                    format!("the font of the form field has no character U+{:04X}", u32::from(c)),
                )
            })?;
            out.extend_from_slice(code);
        }
        Ok(if out.is_ascii() { PdfString::literal(out) } else { PdfString::hex(out) })
    }

    /// The width for font size 1.
    pub(crate) fn width(&self, text: &str) -> f64 {
        text.chars().filter_map(|c| self.glyph(c)).map(|(_, w)| w / 1000.0).sum()
    }

    /// The distance of lines for font size 1.
    pub(crate) fn line_height(&self) -> f64 {
        self.ascent + self.descent
    }

    fn of(font: &Font, codes: BTreeMap<char, (Vec<u8>, f64)>) -> Self {
        let m = font.metrics();
        let em = f64::from(m.units_per_em);
        Self { codes, ascent: f64::from(m.ascent) / em, descent: f64::from(m.descent.min(0)).abs() / em }
    }
}

/// A field font of a document being built.
#[derive(Debug, Clone)]
pub(crate) struct FieldFontEntry {
    /// Its name in the default resources (`DR`).
    pub(crate) name: Name,
    pub(crate) id: ObjectId,
    /// The name of the font without a subset tag.
    pub(crate) base: String,
    pub(crate) text: TextFont,
    /// The font and characters of a simple font. Type 0 fonts are written
    /// with the other fonts of the document.
    pub(crate) simple: Option<(Font, BTreeSet<char>)>,
}

fn glyph_width(font: &Font, c: char) -> Option<f64> {
    let glyph = font.glyph_index(c)?;
    Some(round3(f64::from(font.advance(glyph)) * 1000.0 / f64::from(font.metrics().units_per_em)))
}

impl FieldFontEntry {
    /// Writes a simple font (Table 109) and its subset.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder, tags: &mut Vec<String>) -> Result<()> {
        let Some((font, characters)) = &self.simple else { return Ok(()) };
        let program = subset_with_cmap(font, characters)?;
        let mut base = base_font_name(font);
        if !font.permissions().no_subsetting() {
            let glyphs = characters.iter().filter_map(|&c| font.glyph_index(c)).collect();
            let tag = (0..).map(|salt| subset_tag(font, &glyphs, salt)).find(|t| !tags.contains(t)).unwrap_or_default();
            base = format!("{tag}+{base}");
            tags.push(tag);
        }
        let name = Name::new(base.into_bytes())?;
        let file = doc.add_stream(Dictionary::new().with("Length1", program.len()), &program);
        let descriptor = doc.add_object(descriptor(font, &name, true).with("FontFile2", file));
        let encoding: BTreeMap<u8, char> = tables::WIN_ANSI.iter().copied().collect();
        // 0 marks characters that the font does not have.
        let width = |code| encoding.get(&code).and_then(|&c| glyph_width(font, c)).unwrap_or(0.0);
        let dict = Dictionary::new()
            .with("Type", Object::name("Font"))
            .with("Subtype", Object::name("TrueType"))
            .with("BaseFont", name)
            .with("FirstChar", 32)
            .with("LastChar", 255)
            .with("Widths", Object::Array((32..=255).map(|code| number(width(code))).collect()))
            .with("Encoding", Object::name("WinAnsiEncoding"))
            .with("FontDescriptor", descriptor);
        doc.set_object(self.id, dict)
    }
}

impl DocumentBuilder {
    /// Makes a font available for form fields, with the characters of
    /// Western European languages (those of `WinAnsiEncoding`) that it has.
    ///
    /// The licence of the font shall permit editing, not only previewing and
    /// printing, because others will type with it (`fsType`).
    pub fn add_field_font(&mut self, font: FontId) -> Result<FieldFont> {
        self.add_field_font_with(font, "")
    }

    /// Like [`DocumentBuilder::add_field_font`], with further characters that
    /// may be typed, for example those of the Greek alphabet. Fails if the
    /// font does not have one of them.
    pub fn add_field_font_with(&mut self, font: FontId, characters: &str) -> Result<FieldFont> {
        let font = self.font(font)?.clone();
        if !font.permissions().allows_editing() {
            return Err(err("the font's licence (OS/2 fsType) does not permit editing, which form fields need"));
        }
        let latin: BTreeMap<char, u8> = tables::WIN_ANSI.iter().rev().map(|&(code, c)| (c, code)).collect();
        let simple = font.outlines() == Outlines::TrueType && characters.chars().all(|c| latin.contains_key(&c));
        if let Some(c) = characters.chars().find(|&c| font.glyph_index(c).is_none()) {
            return Err(Error::new(
                ErrorKind::InvalidContent,
                format!("character U+{:04X} is not in font {}", u32::from(c), base_font_name(&font)),
            ));
        }
        let available: BTreeSet<char> =
            latin.keys().copied().chain(characters.chars()).filter(|&c| font.glyph_index(c).is_some()).collect();
        let index = self.form.fonts.len();
        let name = Name::new(format!("FF{}", self.form.first_font + index + 1).into_bytes())?;
        let id = self.reserve();
        let mut codes = BTreeMap::new();
        if simple {
            for &c in &available {
                codes.insert(c, (vec![latin[&c]], glyph_width(&font, c).unwrap_or(0.0)));
            }
        } else {
            let mut embedded = EmbeddedFont::new(font.clone(), id)?;
            let shaped = embedded.shape(&available.iter().collect::<String>(), false)?;
            for ((&c, code), &width) in available.iter().zip(&shaped.codes).zip(&shaped.advances) {
                codes.insert(c, (code.to_be_bytes().to_vec(), width));
            }
            self.embed_font(embedded);
        }
        let text = TextFont::of(&font, codes);
        let base = base_font_name(&font);
        self.form.fonts.push(FieldFontEntry { name, id, base, text, simple: simple.then_some((font, available)) });
        Ok(FieldFont(index))
    }
}

/// Character widths for font size 1000.
type Widths = &'static [(char, u16)];

/// Widths, ascent and descent of a standard 14 font (9.6.2.2).
fn standard_font(name: &str) -> Option<(Option<Widths>, f64, f64)> {
    let name = name.replace([' ', ','], "-");
    let bold = name.contains("Bold");
    let italic = name.contains("Italic") || name.contains("Oblique");
    if name.starts_with("Helvetica") || name.starts_with("Arial") {
        Some((Some(if bold { tables::HELVETICA_BOLD } else { tables::HELVETICA }), 0.718, 0.207))
    } else if name.starts_with("Times") {
        let widths = match (bold, italic) {
            (false, false) => tables::TIMES_ROMAN,
            (true, false) => tables::TIMES_BOLD,
            (false, true) => tables::TIMES_ITALIC,
            (true, true) => tables::TIMES_BOLDITALIC,
        };
        Some((Some(widths), 0.683, 0.217))
    } else if name.starts_with("Courier") {
        Some((None, 0.629, 0.157))
    } else {
        None
    }
}

/// Codes, names, characters and widths of the glyphs of a symbol font.
type Symbols = &'static [(u8, &'static str, char, u16)];

/// The standard 14 fonts with an encoding of their own (Annex D.5, D.6).
fn symbol_font(name: &str) -> Option<Symbols> {
    let is = |other: &str| name.strip_prefix(other).is_some_and(|rest| rest.is_empty() || rest.starts_with([',', '-']));
    if is("Symbol") || is("SymbolMT") {
        Some(tables::SYMBOL)
    } else if is("ZapfDingbats") {
        Some(tables::ZAPF_DINGBATS)
    } else {
        None
    }
}

/// The character for a glyph name, as far as Latin text and the font Symbol
/// need it.
pub(crate) fn glyph_character(name: &[u8]) -> Option<char> {
    let name = std::str::from_utf8(name).ok()?;
    if let Some(&(_, c)) = tables::GLYPH_NAMES.iter().find(|(n, _)| *n == name) {
        return Some(c);
    }
    if let Some(&(.., c, _)) = tables::SYMBOL.iter().find(|(_, n, ..)| *n == name) {
        return Some(c);
    }
    // The Adobe Glyph List also defines names made of code points.
    let digits = match name.strip_prefix("uni") {
        Some(digits) if digits.len() == 4 => digits,
        _ => name.strip_prefix('u').filter(|digits| (4..=6).contains(&digits.len()))?,
    };
    char::from_u32(u32::from_str_radix(digits, 16).ok()?)
}

/// The widths of all single-byte codes, and the ascent and descent.
pub(crate) type CodeWidths = (Vec<Option<f64>>, (f64, f64));

/// A font dictionary of an existing file.
pub(crate) struct FontReader<'r, 'a> {
    pub(crate) file: &'r PdfFile<'a>,
    pub(crate) dict: &'r Dictionary,
}

impl FontReader<'_, '_> {
    pub(crate) fn get(&self, dict: &Dictionary, key: &str) -> Result<Object> {
        dict.get(key).map_or(Ok(Object::Null), |o| self.file.resolve(o))
    }

    pub(crate) fn dictionary(&self, dict: &Dictionary, key: &str) -> Result<Dictionary> {
        Ok(self.get(dict, key)?.as_dictionary().cloned().unwrap_or_default())
    }

    /// Ascent and descent from the descriptor, if they make sense.
    pub(crate) fn heights(&self, descriptor: &Dictionary, default: (f64, f64)) -> Result<(f64, f64)> {
        let get = |key| Ok::<_, Error>(self.get(descriptor, key)?.as_number().unwrap_or(0.0).abs() / 1000.0);
        let heights = (get("Ascent")?, get("Descent")?);
        Ok(if (0.3..2.0).contains(&heights.0) && heights.1 < 1.0 { heights } else { default })
    }

    /// The name of the font without a subset tag, and whether it had one.
    fn base_name(&self) -> Result<(String, bool)> {
        let base = self.get(self.dict, "BaseFont")?;
        let base = base.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()).unwrap_or_default();
        let is_tag = |t: &str| t.len() == 6 && t.bytes().all(|b| b.is_ascii_uppercase());
        Ok(match base.split_once('+') {
            Some((tag, name)) if is_tag(tag) => (name.to_owned(), true),
            _ => (base, false),
        })
    }

    /// The characters of the codes of a simple font (9.6.5).
    pub(crate) fn encoding(&self) -> Result<BTreeMap<u8, char>> {
        let symbols = symbol_font(&self.base_name()?.0);
        // Encodings for Latin text do not make sense for symbol fonts.
        let built_in = || symbols.map(|s| s.iter().map(|&(code, _, c, _)| (code, c)).collect::<BTreeMap<_, _>>());
        let character = |name: &Name| {
            let symbol = symbols.and_then(|s| s.iter().find(|(_, n, ..)| n.as_bytes() == name.as_bytes()));
            symbol.map(|&(.., c, _)| c).or_else(|| glyph_character(name.as_bytes()))
        };
        let table = |name: Option<&Name>| match name.map(Name::as_bytes) {
            Some(b"WinAnsiEncoding") => tables::WIN_ANSI,
            Some(b"MacRomanEncoding") => tables::MAC_ROMAN,
            _ => tables::STANDARD,
        };
        match self.get(self.dict, "Encoding")? {
            Object::Dictionary(d) => {
                let mut map = match built_in() {
                    Some(map) => map,
                    None => table(self.get(&d, "BaseEncoding")?.as_name()).iter().copied().collect(),
                };
                let mut code = 0u8;
                for item in self.get(&d, "Differences")?.as_array().unwrap_or_default() {
                    match self.file.resolve(item)? {
                        Object::Integer(i) => {
                            code =
                                u8::try_from(i).map_err(|_| err("codes in Differences shall be 0 to 255 (9.6.5.1)"))?;
                        }
                        Object::Name(name) => {
                            match character(&name) {
                                Some(c) => map.insert(code, c),
                                None => map.remove(&code),
                            };
                            code = code.wrapping_add(1);
                        }
                        _ => return Err(err("Differences shall contain integers and names (Table 112)")),
                    }
                }
                Ok(map)
            }
            other => Ok(built_in().unwrap_or_else(|| table(other.as_name()).iter().copied().collect())),
        }
    }

    /// The widths of all codes of a simple font in glyph space, `None` for
    /// characters of standard fonts that are not known, with ascent and
    /// descent for font size 1.
    pub(crate) fn code_widths(&self) -> Result<CodeWidths> {
        let descriptor = self.dictionary(self.dict, "FontDescriptor")?;
        let base = self.base_name()?.0;
        let standard = standard_font(&base);
        let heights = self.heights(&descriptor, standard.map_or((0.9, 0.25), |(_, up, down)| (up, down)))?;
        if let Object::Array(list) = self.get(self.dict, "Widths")? {
            let first = self.get(self.dict, "FirstChar")?.as_integer().unwrap_or(0);
            let missing = self.get(&descriptor, "MissingWidth")?.as_number().unwrap_or(0.0);
            let width = |code: i64| -> Result<Option<f64>> {
                let width = usize::try_from(code - first).ok().and_then(|i| list.get(i));
                let width = width.map(|o| self.file.resolve(o)).transpose()?;
                Ok(Some(width.and_then(|o| o.as_number()).unwrap_or(missing)))
            };
            return Ok(((0..256).map(width).collect::<Result<_>>()?, heights));
        }
        let widths = match standard {
            Some((None, ..)) => vec![Some(600.0); 256],
            Some((Some(table), ..)) => {
                let encoding = self.encoding()?;
                let width = |code: u8| {
                    let c = encoding.get(&code)?;
                    table.iter().find(|(other, _)| other == c).map(|&(_, w)| f64::from(w))
                };
                (0..=255).map(width).collect()
            }
            None => match symbol_font(&base) {
                Some(symbols) => {
                    let encoding = self.encoding()?;
                    (0..=255).map(|code| symbol_width(symbols, *encoding.get(&code)?)).collect()
                }
                None => return Err(err(format!("the font {base} has no Widths (Table 109)"))),
            },
        };
        Ok((widths, heights))
    }

    fn simple(&self) -> Result<TextFont> {
        let (base, subset) = self.base_name()?;
        let symbols = symbol_font(&base);
        let descriptor = self.dictionary(self.dict, "FontDescriptor")?;
        let standard = standard_font(&base);
        let first = self.get(self.dict, "FirstChar")?.as_integer().unwrap_or(0);
        let widths = self.get(self.dict, "Widths")?;
        let missing = self.get(&descriptor, "MissingWidth")?.as_number().unwrap_or(0.0);
        let mut codes: BTreeMap<char, (Vec<u8>, f64)> = BTreeMap::new();
        for (code, c) in self.encoding()? {
            let width = match &widths {
                Object::Array(widths) => {
                    let index = usize::try_from(i64::from(code) - first).ok();
                    match index.and_then(|i| widths.get(i)) {
                        Some(width) => self.file.resolve(width)?.as_number().unwrap_or(missing),
                        None => missing,
                    }
                }
                _ => match standard {
                    Some((Some(table), ..)) => {
                        table.iter().find(|(other, _)| *other == c).map_or(0.0, |&(_, w)| f64::from(w))
                    }
                    Some((None, ..)) => 600.0,
                    None => match symbols {
                        Some(symbols) => symbol_width(symbols, c).unwrap_or(0.0),
                        None => return Err(err(format!("the font {base} has no Widths (Table 109)"))),
                    },
                },
            };
            // Subsets lack characters; those have no width.
            if width > 0.0 || !subset && widths.as_array().is_some() {
                codes.entry(c).or_insert((vec![code], width));
            }
        }
        let default = match (standard, symbols) {
            (Some((_, ascent, descent)), _) => (ascent, descent),
            // The boxes of the fonts, for letters with accents and signs.
            (None, Some(_)) => (0.82, 0.2),
            (None, None) => (0.75, 0.25),
        };
        let (ascent, descent) = self.heights(&descriptor, default)?;
        Ok(TextFont { codes, ascent, descent })
    }

    /// The widths of the CIDs (9.7.4.3).
    pub(crate) fn cid_widths(&self, cid_font: &Dictionary) -> Result<BTreeMap<i64, f64>> {
        let mut widths = BTreeMap::new();
        let bad = || err("W shall contain CIDs and widths (9.7.4.3)");
        let items = self.get(cid_font, "W")?;
        let mut items = items.as_array().unwrap_or_default().iter();
        while let Some(first) = items.next() {
            let first = self.file.resolve(first)?.as_integer().ok_or_else(bad)?;
            match self.file.resolve(items.next().ok_or_else(bad)?)? {
                Object::Array(list) => {
                    for (cid, width) in (first..).zip(&list) {
                        widths.insert(cid, self.file.resolve(width)?.as_number().ok_or_else(bad)?);
                    }
                }
                Object::Integer(last) if (0..=0xFFFF).contains(&first) && last <= 0xFFFF => {
                    let width = self.file.resolve(items.next().ok_or_else(bad)?)?.as_number().ok_or_else(bad)?;
                    widths.extend((first..=last).map(|cid| (cid, width)));
                }
                _ => return Err(bad()),
            }
        }
        Ok(widths)
    }

    pub(crate) fn cid_font(&self) -> Result<Dictionary> {
        let descendants = self.get(self.dict, "DescendantFonts")?;
        match descendants.as_array().and_then(<[Object]>::first) {
            Some(font) => Ok(self.file.resolve(font)?.as_dictionary().cloned().unwrap_or_default()),
            None => Err(err("DescendantFonts shall be an array with one font (Table 119)")),
        }
    }

    fn composite(&self) -> Result<TextFont> {
        let (map, is_vertical) = CidMap::read(self)?;
        if is_vertical {
            return Err(Error::unsupported("9.7.4.3", "form fields with vertical writing"));
        }
        let cid_font = self.cid_font()?;
        let to_unicode = self.dict.get_reference("ToUnicode").map(|id| self.file.get(id)).transpose()?.flatten();
        let characters = match to_unicode {
            Some(IndirectBody::Stream(to_unicode)) => read_to_unicode(&decode_stream(&to_unicode)?)?,
            _ => self.characters_of_program(&cid_font, &map)?,
        };
        let widths = self.cid_widths(&cid_font)?;
        let default = self.get(&cid_font, "DW")?.as_number().unwrap_or(1000.0);
        let mut codes = BTreeMap::new();
        for (code, c) in characters {
            let (length, cid) = map.next(&code);
            if length == code.len() && !code.is_empty() {
                codes.entry(c).or_insert((code, widths.get(&cid).copied().unwrap_or(default)));
            }
        }
        let descriptor = self.dictionary(&cid_font, "FontDescriptor")?;
        let (ascent, descent) = self.heights(&descriptor, (0.75, 0.25))?;
        Ok(TextFont { codes, ascent, descent })
    }
}

impl FontReader<'_, '_> {
    /// The codes of the characters in the `cmap` table of an embedded
    /// TrueType font, for fonts without `ToUnicode`.
    fn characters_of_program(&self, cid_font: &Dictionary, map: &CidMap) -> Result<Vec<(Vec<u8>, char)>> {
        let missing = || Error::unsupported("9.10.2", "form fields with fonts that do not tell their characters");
        let descriptor = self.dictionary(cid_font, "FontDescriptor")?;
        let stream = |dict: &Dictionary, key: &str| -> Result<Option<Vec<u8>>> {
            match dict.get_reference(key).map(|id| self.file.get(id)).transpose()?.flatten() {
                Some(IndirectBody::Stream(stream)) => decode_stream(&stream).map(Some),
                _ => Ok(None),
            }
        };
        let program = stream(&descriptor, "FontFile2")?.ok_or_else(missing)?;
        let font = Font::parse(program).map_err(|_| missing())?;
        let glyphs = stream(cid_font, "CIDToGIDMap")?;
        let mut by_glyph: BTreeMap<u16, Vec<char>> = BTreeMap::new();
        for c in (' '..=char::MAX).filter(|c| !c.is_control()) {
            if let Some(glyph) = font.glyph_index(c).filter(|&glyph| glyph != 0) {
                by_glyph.entry(glyph).or_default().push(c);
            }
        }
        let mut out = Vec::new();
        for (code, cid) in map.codes() {
            let Ok(cid) = u16::try_from(cid) else { continue };
            let glyph = match &glyphs {
                None => Some(cid),
                Some(table) => table.as_chunks::<2>().0.get(usize::from(cid)).map(|&b| u16::from_be_bytes(b)),
            };
            let characters = glyph.and_then(|glyph| by_glyph.get(&glyph));
            out.extend(characters.into_iter().flatten().map(|&c| (code.clone(), c)));
        }
        if out.is_empty() { Err(missing()) } else { Ok(out) }
    }

    /// The characters of a Type 3 font (9.6.4).
    fn type3(&self) -> Result<TextFont> {
        let font = GlyphFont::read(self.file, self.dict)?;
        let (codes, (ascent, descent)) = font.characters()?;
        let mut map = BTreeMap::new();
        for (c, code, width) in codes {
            map.entry(c).or_insert((code, width));
        }
        Ok(TextFont { codes: map, ascent, descent })
    }
}

fn symbol_width(symbols: Symbols, c: char) -> Option<f64> {
    symbols.iter().find(|(.., other, _)| *other == c).map(|&(.., width)| f64::from(width))
}

/// Reads how to show text with a font of an existing file.
pub(crate) fn read_font(file: &PdfFile<'_>, dict: &Dictionary) -> Result<TextFont> {
    let reader = FontReader { file, dict };
    match dict.get_name("Subtype").map(Name::as_bytes) {
        Some(b"Type1" | b"MMType1" | b"TrueType") => reader.simple(),
        Some(b"Type0") => reader.composite(),
        Some(b"Type3") => reader.type3(),
        _ => Err(err("a font has no valid Subtype (Table 108)")),
    }
}

/// The codes that a ToUnicode CMap (9.10.3) maps to single characters.
fn read_to_unicode(data: &[u8]) -> Result<Vec<(Vec<u8>, char)>> {
    /// Upper bound on the mappings, because ranges can be long.
    const LIMIT: usize = 0x1_0000;
    let single = |bytes: &[u8]| {
        let units: Vec<u16> = bytes.as_chunks().0.iter().map(|&b| u16::from_be_bytes(b)).collect();
        let mut chars = char::decode_utf16(units);
        match (chars.next(), chars.next()) {
            (Some(Ok(c)), None) => Some(c),
            _ => None,
        }
    };
    let value = |bytes: &[u8]| bytes.iter().fold(0u32, |v, &b| v << 8 | u32::from(b));
    let mut parser = Parser::with_options(data, ParserOptions { max_depth: 16, allow_references: false });
    let mut operands: Vec<Object> = Vec::new();
    let mut out = Vec::new();
    while let Some(item) = parser.parse_item()? {
        let keyword = match item {
            Item::Object(object) => {
                operands.push(object);
                continue;
            }
            Item::Keyword(keyword, _) => keyword,
        };
        let strings = |o: &Object| if let Object::String(s) = o { Some(s.as_bytes().to_vec()) } else { None };
        if keyword == b"endbfchar" {
            for pair in operands.as_chunks::<2>().0 {
                if let (Some(code), Some(text)) = (strings(&pair[0]), strings(&pair[1])) {
                    out.extend(single(&text).map(|c| (code, c)));
                }
            }
        } else if keyword == b"endbfrange" {
            for triple in operands.as_chunks::<3>().0 {
                let (Some(first), Some(last)) = (strings(&triple[0]), strings(&triple[1])) else { continue };
                if first.len() != last.len() || first.len() > 4 || value(&last) < value(&first) {
                    continue;
                }
                let count = value(&last) - value(&first);
                for offset in 0..=count.min(0xFFFF) {
                    let code = (value(&first) + offset).to_be_bytes()[4 - first.len()..].to_vec();
                    let c = match &triple[2] {
                        Object::Array(list) => {
                            list.get(offset as usize).and_then(strings).and_then(|text| single(&text))
                        }
                        other => strings(other)
                            .and_then(|text| single(&text))
                            .and_then(|c| char::from_u32(u32::from(c).checked_add(offset)?)),
                    };
                    out.extend(c.map(|c| (code, c)));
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
    fn glyph_names() {
        assert_eq!(glyph_character(b"germandbls"), Some('ß'));
        assert_eq!(glyph_character(b"Euro"), Some('€'));
        assert_eq!(glyph_character(b"uni0416"), Some('Ж'));
        assert_eq!(glyph_character(b"u1F600"), Some('😀'));
        assert_eq!(glyph_character(b"uni12"), None);
        assert_eq!(glyph_character(b"a20"), None);
        assert_eq!((glyph_character(b"alpha"), glyph_character(b"Omega")), (Some('α'), Some('Ω')));
    }

    #[test]
    fn standard_widths() {
        let width = |font: &str, c: char| {
            let (table, ..) = standard_font(font).unwrap();
            table.unwrap().iter().find(|(other, _)| *other == c).unwrap().1
        };
        // Values of Adobe's font metric files.
        assert_eq!((width("Helvetica", 'A'), width("Helvetica", 'i')), (667, 222));
        assert_eq!((width("Helvetica-Bold", 'i'), width("Arial,Bold", 'i')), (278, 278));
        assert_eq!((width("Times-Roman", 'm'), width("Times-BoldItalic", 'W')), (778, 889));
        assert!(standard_font("Courier-Bold").unwrap().0.is_none());
        assert!(standard_font("Inter").is_none());
    }

    #[test]
    fn symbol_fonts() {
        let find = |font: &str, c: char| {
            let &(code, _, _, width) = symbol_font(font).unwrap().iter().find(|(.., other, _)| *other == c).unwrap();
            (code, width)
        };
        // Annex D.5 and D.6, and Adobe's font metric files.
        assert_eq!(find("Symbol", 'α'), (0o141, 631));
        assert_eq!(find("Symbol,Bold", '∑'), (0o345, 713));
        assert_eq!(find("SymbolMT", '€'), (0o240, 750));
        assert_eq!(find("ZapfDingbats", '✔'), (0o64, 846));
        assert_eq!(find("ZapfDingbats", '①'), (0o254, 788));
        assert!(symbol_font("SymbolNeu").is_none() && symbol_font("Helvetica").is_none());
    }

    #[test]
    fn to_unicode_cmaps() {
        let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
            /CMapName /X def 1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
            2 beginbfchar <0003> <0041> <0004> <00660069> endbfchar\n\
            3 beginbfrange <0010> <0012> <0061> <0020> <0021> [<0391> <D83DDE00>] <0030> <002F> <0041> endbfrange\n\
            endcmap CMapName currentdict /CMap defineresource pop end end";
        let map = read_to_unicode(cmap).unwrap();
        let expected = [(3, 'A'), (16, 'a'), (17, 'b'), (18, 'c'), (32, 'Α'), (33, '😀')];
        assert_eq!(map, expected.map(|(code, c): (u16, char)| (code.to_be_bytes().to_vec(), c)));
        let endless = b"1 beginbfrange <0000> <FFFF> <0041> endbfrange ".repeat(3);
        assert!(read_to_unicode(&endless).is_err());
    }
}
