//! Embedding fonts that a document only names, from files that the caller
//! gives (ISO 32000-2 9.9), for [`Document::convert_to_pdfa`] (ADR 0051).
//! The codes in the content, and the widths, stay as they are.

use crate::cmap::to_unicode;
use crate::field_font::FontReader;
use crate::font_check::{Use, Uses, is_embedded};
use crate::font_program::{FontProgram, by_code, win_ansi_names};
use crate::font_subset::without_tag;
use crate::geometry::number;
use crate::glyph_font::GlyphFont;
use crate::pdfa_convert::Changes;
use crate::reader::Document;
use crate::rewrite::Rewrite;
use crate::structure::err;
use crate::text::{base_font_name, descriptor, is_standard_latin, round3, subset_tag, unicode_cmap};
use std::collections::{BTreeMap, BTreeSet};
use telchar_filters::{Level, encode_zlib};
use telchar_fonts::glyph_name::{character, is_listed};
use telchar_fonts::{Cff, EmbeddedProgram, Font, Outlines, subset, subset_with_cmap, subset_with_codes};
use telchar_syntax::{Dictionary, Name, Object, ObjectId, Result, Stream};

/// A font file for fonts of the document that are not embedded.
#[derive(Debug, Clone)]
pub(crate) struct GivenFont {
    /// The name in the document. Without one, it is that of the file.
    pub(crate) name: Option<String>,
    pub(crate) font: Font,
}

/// What became of the fonts.
#[derive(Debug, Default)]
pub(crate) struct Embedded {
    /// Direct font dictionaries, and what takes their place.
    pub(crate) direct: Vec<(Dictionary, Dictionary)>,
    /// Why given fonts could not be embedded.
    pub(crate) reasons: Vec<String>,
}

/// Two widths are the same if they differ by a thousandth of the font size,
/// and what rounding adds.
fn differs(a: f64, b: f64) -> bool {
    (a - b).abs() > 1.001
}

impl Document<'_> {
    /// Embeds the given fonts where text is shown with a font of the same
    /// name that is not embedded.
    pub(crate) fn embed_fonts(
        &self,
        given: &[GivenFont],
        objects: &mut Rewrite<'_, '_>,
        changes: &mut Changes,
    ) -> Result<Embedded> {
        let mut out = Embedded::default();
        if given.is_empty() {
            return Ok(out);
        }
        let mut uses = Uses::default();
        self.visit_content(&self.pages()?, true, &mut uses);
        let typed = self.fonts_for_typing()?;
        for used in uses.list.iter().filter(|used| used.rendered) {
            let reader = FontReader::new(self.file(), &used.dict);
            let is_composite = match used.dict.get_name("Subtype").map(Name::as_bytes) {
                Some(b"Type0") => true,
                Some(b"Type1" | b"MMType1" | b"TrueType") => false,
                _ => continue,
            };
            // What is damaged has messages of its own.
            let font = if is_composite { reader.cid_font() } else { Ok(used.dict.clone()) };
            let Ok(cid_font) = font else { continue };
            if is_embedded(&reader.dictionary(&cid_font, "FontDescriptor")?) {
                continue;
            }
            let Some(name) = used.dict.get("BaseFont").and_then(|o| self.file().resolve(o).ok()) else { continue };
            let Some(name) = name.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()) else {
                continue;
            };
            let Some(font) = find(given, &name) else { continue };
            if used.is_incomplete {
                out.reasons.push(format!("the font {name} cannot be embedded: it shows too many different strings"));
                continue;
            }
            let new = if is_composite {
                self.composite_with(&reader, used, cid_font, font, objects)
            } else {
                let is_typed = used.id.is_some_and(|id| typed.contains(&id));
                self.simple_with(&reader, used, is_typed, font, objects)
            };
            let file = base_font_name(font);
            match new {
                Ok(new) => {
                    changes.fixed(&format!("the font {name} was embedded from the font file {file}"));
                    match used.id {
                        Some(id) => objects.set(id, new),
                        None => out.direct.push((used.dict.clone(), new)),
                    }
                }
                Err(e) => {
                    out.reasons
                        .push(format!("the font {name} cannot be embedded from the font file {file}: {}", e.message));
                }
            }
        }
        Ok(out)
    }

    /// The fonts with which the fields of a form are filled in.
    fn fonts_for_typing(&self) -> Result<BTreeSet<ObjectId>> {
        let get = |dict: &Dictionary, key| self.resolved_dictionary(dict, key).ok().flatten().unwrap_or_default();
        let fonts = get(&get(&get(self.catalog(), "AcroForm"), "DR"), "Font");
        Ok(fonts.iter().filter_map(|(_, font)| font.as_reference()).collect())
    }

    /// A simple font (9.6) with a program for the codes that are shown, or
    /// for all codes if somebody types with it.
    fn simple_with(
        &self,
        reader: &FontReader<'_, '_>,
        used: &Use,
        is_typed: bool,
        font: &Font,
        objects: &mut Rewrite<'_, '_>,
    ) -> Result<Dictionary> {
        check_licence(font)?;
        let old = GlyphFont::with_reader(reader)?;
        let shown: BTreeSet<u8> = self.codes(reader, used, &old)?.0.keys().filter_map(|c| c.first().copied()).collect();
        let wanted = || (0..=255u8).filter(|code| is_typed || shown.contains(code));
        let names = FontProgram::read(self, reader)?.names;
        let texts = reader.texts()?;
        let stated = reader.code_widths()?.0;
        let flags = reader.get(&reader.dictionary(reader.dict, "FontDescriptor")?, "Flags")?.as_integer().unwrap_or(0);
        let has_encoding = used.dict.contains_key("Encoding");
        let is_true_type = used.dict.get_name("Subtype").is_some_and(|s| *s == "TrueType");
        // The codes of such fonts belong to the program (9.6.5.4).
        let names = names.filter(|_| !is_true_type || flags & 4 == 0 || has_encoding);

        let is_cff = font.outlines() == Outlines::Cff;
        let scale = 1000.0 / f64::from(font.metrics().units_per_em);
        let name_of = |code: u8| names.as_ref().and_then(|names| names.get(&code));
        let lacking = |glyphs: &BTreeMap<u8, u16>| shown.iter().filter(|code| !glyphs.contains_key(code)).count();

        // A TrueType font finds the characters of the names (9.6.5.4).
        let mut glyphs: BTreeMap<u8, u16> = BTreeMap::new();
        let mut is_latin = !is_cff && !has_only_codes(font);
        if is_latin {
            for code in wanted() {
                let c = name_of(code).filter(|name| is_listed(name)).and_then(|name| character(name));
                glyphs.extend(c.and_then(|c| font.glyph_index(c)).filter(|&g| g != 0).map(|glyph| (code, glyph)));
            }
            is_latin = lacking(&glyphs) == 0;
        }
        let mut own_names: BTreeMap<u8, String> = BTreeMap::new();
        if !is_latin {
            glyphs.clear();
            let cff_names = match font.table(b"CFF ").filter(|_| is_cff) {
                Some(table) => Cff::parse(table)?.glyph_names()?.unwrap_or_default(),
                None => Vec::new(),
            };
            let by_name: BTreeMap<&str, u16> = (0u16..).zip(&cff_names).map(|(g, name)| (name.as_str(), g)).collect();
            let program = if is_cff { None } else { EmbeddedProgram::parse(font.data()).ok() };
            // Font files for Symbol and ZapfDingbats have the same codes.
            let built_in = reader.built_in_names()?.unwrap_or_default();
            let code_of = |name: &String| built_in.iter().find(|(_, other)| *other == name).map(|(&code, _)| code);
            let has_characters = names.is_some() && !has_only_codes(font);
            for code in wanted() {
                let named = name_of(code).and_then(|name| by_name.get(name.as_str()).copied());
                let of_text = || glyph_of_text(font, texts.get(&code).filter(|_| has_characters)?);
                let of_code = || {
                    let code = if names.is_none() { code } else { name_of(code).and_then(code_of)? };
                    match &program {
                        Some(program) => by_code(program, code).glyph(),
                        None => font.encoded_glyph(code),
                    }
                };
                let Some(glyph) = named.or_else(of_text).or_else(of_code).filter(|&g| g != 0) else { continue };
                glyphs.insert(code, glyph);
                let own = || cff_names.get(usize::from(glyph)).filter(|name| !name.is_empty());
                let name = name_of(code).or_else(own).cloned();
                own_names.insert(code, name.unwrap_or_else(|| format!("g{glyph}")));
            }
        }
        let missing = lacking(&glyphs);
        if missing > 0 {
            return Err(err(format!("it has no glyph for {missing} of the characters")));
        }
        let width = |glyph: u16| round3(f64::from(font.advance(glyph)) * scale);
        let other = |(&code, &glyph): (&u8, &u16)| {
            let stated = stated.get(usize::from(code)).copied().flatten()?;
            differs(stated, width(glyph)).then_some((code, stated, width(glyph)))
        };
        // Codes that nobody shows can be left out.
        glyphs.retain(|code, glyph| shown.contains(code) || other((code, glyph)).is_none());
        if let Some((code, stated, actual)) = glyphs.iter().find_map(other) {
            return Err(other_widths(&format!("{code:02X}"), stated, actual));
        }

        let all: BTreeSet<u16> = glyphs.values().copied().collect();
        let base = base_name(font, &all);
        let (program, key) = if is_cff {
            let mut named = BTreeMap::new();
            for (code, &glyph) in &glyphs {
                if let Some(name) = own_names.get(code)
                    && *named.entry(name.clone()).or_insert(glyph) != glyph
                {
                    return Err(err(format!("two glyphs have the name {name}")));
                }
            }
            let named: Vec<(String, u16)> = named.into_iter().collect();
            let table = font.table(b"CFF ").unwrap_or_default();
            (Cff::parse(table)?.subset_with_names(&base, font.metrics().units_per_em, &named)?, Some("Type1C"))
        } else if is_latin {
            let characters = glyphs.keys().filter_map(|&code| character(name_of(code)?)).collect();
            (subset_with_cmap(font, &characters)?, None)
        } else {
            (subset_with_codes(font, &glyphs)?, None)
        };

        let is_symbolic = !is_latin
            && !(is_cff && glyphs.keys().all(|code| texts.get(code).is_some_and(|t| t.chars().all(is_standard_latin))));
        let mut dict = used.dict.clone();
        dict.set("Type", Object::name("Font"));
        dict.set("Subtype", Object::name(if is_cff { "Type1" } else { "TrueType" }));
        dict.set("BaseFont", Name::new(base.clone())?);
        dict.set("FontDescriptor", add_program(objects, font, &base, !is_symbolic, &program, key)?);
        if is_latin {
            let names = names.unwrap_or_default().into_iter().filter(|(code, _)| glyphs.contains_key(code));
            dict.set("Encoding", encoding(names));
        } else if is_cff {
            dict.set("Encoding", encoding(own_names.into_iter().filter(|(code, _)| glyphs.contains_key(code))));
        } else {
            // Symbolic fonts have none (9.6.5.4).
            dict.remove(b"Encoding");
        }
        if !used.dict.contains_key("Widths") {
            let first = glyphs.keys().next().copied().unwrap_or(0);
            let last = glyphs.keys().next_back().copied().unwrap_or(0);
            let of_code = |code: u8| {
                let known = stated.get(usize::from(code)).copied().flatten();
                let width = glyphs.get(&code).map(|&glyph| known.unwrap_or_else(|| width(glyph)));
                number(width.unwrap_or(0.0))
            };
            dict.set("FirstChar", i64::from(first));
            dict.set("LastChar", i64::from(last));
            dict.set("Widths", Object::Array((first..=last).map(of_code).collect()));
        }
        if to_unicode(self.file(), &used.dict)?.is_empty() {
            let texts = glyphs.keys().filter_map(|code| Some((u16::from(*code), texts.get(code)?.as_str())));
            dict.set("ToUnicode", objects.add(flate(Dictionary::new(), unicode_cmap(texts, 1).as_bytes())));
        }
        Ok(dict)
    }

    /// A Type 0 font (9.7) with a program for the characters that are shown.
    /// CIDs without a known character could mean anything.
    fn composite_with(
        &self,
        reader: &FontReader<'_, '_>,
        used: &Use,
        mut cid_font: Dictionary,
        font: &Font,
        objects: &mut Rewrite<'_, '_>,
    ) -> Result<Dictionary> {
        check_licence(font)?;
        let old = GlyphFont::with_reader(reader)?;
        if old.is_vertical() {
            return Err(err("this is not possible for vertical writing"));
        }
        if has_only_codes(font) {
            return Err(err("it does not say which characters its glyphs are"));
        }
        let scale = 1000.0 / f64::from(font.metrics().units_per_em);
        let mut cids: BTreeMap<u16, u16> = BTreeMap::new();
        let (mut missing, mut unknown) = (0, 0);
        for (code, shown) in self.codes(reader, used, &old)?.0 {
            let Some(cid) = shown.cid.and_then(|cid| u16::try_from(cid).ok()).filter(|&cid| cid != 0) else {
                unknown += 1;
                continue;
            };
            let Some(text) = old.next(code)?.text else {
                unknown += 1;
                continue;
            };
            let Some(glyph) = glyph_of_text(font, &text) else {
                missing += 1;
                continue;
            };
            let actual = round3(f64::from(font.advance(glyph)) * scale);
            let stated = old.cid_metrics(cid.into()).map_or(actual, |(width, _)| width);
            if differs(stated, actual) {
                let code: String = code.iter().map(|b| format!("{b:02X}")).collect();
                return Err(other_widths(&code, stated, actual));
            }
            if *cids.entry(cid).or_insert(glyph) != glyph {
                return Err(err(format!("the CID {cid} stands for several characters")));
            }
        }
        if unknown > 0 {
            return Err(err(format!("the document does not say what {unknown} of the codes mean")));
        }
        if missing > 0 {
            return Err(err(format!("it has no glyph for {missing} of the characters")));
        }
        let is_cff = font.outlines() == Outlines::Cff;
        let all: BTreeSet<u16> = cids.values().copied().collect();
        let base = base_name(font, &all);
        let (program, key) = if is_cff {
            let table = font.table(b"CFF ").unwrap_or_default();
            (Cff::parse(table)?.subset(&base, font.metrics().units_per_em, &cids)?, Some("CIDFontType0C"))
        } else {
            (subset(font, &all)?, None)
        };
        let name = Name::new(base.clone())?;
        cid_font.set("Subtype", Object::name(if is_cff { "CIDFontType0" } else { "CIDFontType2" }));
        cid_font.set("BaseFont", name.clone());
        cid_font.set("FontDescriptor", add_program(objects, font, &base, false, &program, key)?);
        cid_font.remove(b"CIDToGIDMap");
        if !is_cff {
            let last = cids.keys().next_back().copied().unwrap_or(0);
            let map: Vec<u8> = (0..=last).flat_map(|cid| cids.get(&cid).copied().unwrap_or(0).to_be_bytes()).collect();
            cid_font.set("CIDToGIDMap", objects.add(flate(Dictionary::new(), &map)));
        }
        let mut dict = used.dict.clone();
        dict.set("BaseFont", name);
        dict.set("DescendantFonts", Object::Array(vec![objects.add(cid_font).into()]));
        Ok(dict)
    }
}

/// The licence shall permit embedding (9.9.1).
fn check_licence(font: &Font) -> Result<()> {
    let permissions = font.permissions();
    if !permissions.allows_embedding() {
        return Err(err("its licence (OS/2 fsType) does not permit embedding"));
    }
    if permissions.no_subsetting() && font.outlines() == Outlines::Cff {
        return Err(err("its licence (OS/2 fsType) does not permit subsets"));
    }
    Ok(())
}

fn other_widths(code: &str, stated: f64, actual: f64) -> telchar_syntax::Error {
    err(format!("it has other widths, such as {actual:.0} instead of {stated:.0} for the code {code}"))
}

/// Whether a TrueType font has codes of its own instead of characters.
fn has_only_codes(font: &Font) -> bool {
    let program = if font.outlines() == Outlines::Cff { None } else { EmbeddedProgram::parse(font.data()).ok() };
    program.is_some_and(|program| program.subtable(3, 0).is_some() && program.subtable(3, 1).is_none())
}

/// The glyph of a text with one character.
fn glyph_of_text(font: &Font, text: &str) -> Option<u16> {
    let mut characters = text.chars();
    let c = characters.next().filter(|_| characters.next().is_none())?;
    // Characters that look the same.
    let same = match c {
        '\u{A0}' => ' ',
        '\u{AD}' => '-',
        '\u{2126}' => '\u{3A9}',
        '\u{3A9}' => '\u{2126}',
        '\u{2206}' => '\u{394}',
        '\u{394}' => '\u{2206}',
        '\u{B5}' => '\u{3BC}',
        '\u{3BC}' => '\u{B5}',
        c => c,
    };
    [c, same].into_iter().find_map(|c| font.glyph_index(c).filter(|&glyph| glyph != 0))
}

/// The name of the program, with a tag if it is a subset (9.9.2).
fn base_name(font: &Font, glyphs: &BTreeSet<u16>) -> String {
    let name = base_font_name(font);
    if font.permissions().no_subsetting() { name } else { format!("{}+{name}", subset_tag(font, glyphs, 0)) }
}

/// Adds a font program and its descriptor. `subtype` is that of `FontFile3`.
fn add_program(
    objects: &mut Rewrite<'_, '_>,
    font: &Font,
    base: &str,
    is_latin: bool,
    program: &[u8],
    subtype: Option<&'static str>,
) -> Result<ObjectId> {
    let (key, dict) = match subtype {
        Some(subtype) => ("FontFile3", Dictionary::new().with("Subtype", Object::name(subtype))),
        None => ("FontFile2", Dictionary::new().with("Length1", program.len())),
    };
    let file = objects.add(flate(dict, program));
    Ok(objects.add(descriptor(font, &Name::new(base)?, is_latin).with(key, file)))
}

fn flate(dict: Dictionary, data: &[u8]) -> Stream {
    Stream::new(dict.with("Filter", Object::name("FlateDecode")), encode_zlib(data, Level::Best))
}

/// `WinAnsiEncoding` with the names that differ from it (Table 112).
fn encoding(names: impl Iterator<Item = (u8, String)>) -> Object {
    let usual = win_ansi_names();
    let mut differences = Vec::new();
    let mut next = None;
    for (code, name) in names.filter(|(code, name)| usual.get(code) != Some(name)) {
        let Ok(name) = Name::new(name) else { continue };
        if next != Some(code) {
            differences.push(Object::from(i64::from(code)));
        }
        differences.push(Object::Name(name));
        next = code.checked_add(1);
    }
    if differences.is_empty() {
        return Object::name("WinAnsiEncoding");
    }
    Dictionary::new()
        .with("Type", Object::name("Encoding"))
        .with("BaseEncoding", Object::name("WinAnsiEncoding"))
        .with("Differences", Object::Array(differences))
        .into()
}

/// The given font for a name in the document. Names that the caller chose
/// come first.
fn find<'g>(given: &'g [GivenFont], name: &str) -> Option<&'g Font> {
    let name = simplified(without_tag(name));
    let chosen = given.iter().find(|g| g.name.as_deref().is_some_and(|other| simplified(other) == name));
    let own = |g: &&GivenFont| g.name.is_none() && g.font.postscript_name().is_some_and(|n| simplified(n) == name);
    chosen.or_else(|| given.iter().find(own)).map(|g| &g.font)
}

/// Programs write the same name in different ways, such as `Arial,Bold` and
/// `Arial-BoldMT`.
fn simplified(name: &str) -> String {
    let name = name.replace("PSMT", "").replace("PS-", "-");
    let name = name.strip_suffix("MT").unwrap_or(&name);
    let name = name.strip_suffix("Regular").unwrap_or(name);
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for (a, b) in [
            ("Arial,Bold", "Arial-BoldMT"),
            ("Times New Roman", "TimesNewRomanPSMT"),
            ("TimesNewRoman,BoldItalic", "TimesNewRomanPS-BoldItalicMT"),
            ("Inter", "Inter-Regular"),
            ("Symbol", "SymbolMT"),
        ] {
            assert_eq!(simplified(a), simplified(b));
        }
        assert_ne!(simplified("Arial"), simplified("Arial,Bold"));
        assert_ne!(simplified("Helvetica"), simplified("Arial"));
    }
}
