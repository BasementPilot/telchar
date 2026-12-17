//! Writing simple fonts with an embedded program (ISO 32000-2 9.6): fonts
//! with codes of one byte, as `TrueType` or, for CFF outlines, as `Type1`.

use crate::builder::DocumentBuilder;
use crate::geometry::number;
use crate::standard_fonts as tables;
use crate::text::{base_font_name, descriptor, is_standard_latin, round3, subset_tag, unicode_cmap};
use telchar_fonts::{Cff, Font, Outlines, glyph_name, open_type_with_names, subset_with_cmap, subset_with_codes};
use telchar_syntax::{Dictionary, Name, Object, ObjectId, Result};
use std::collections::{BTreeMap, BTreeSet};

/// Codes that `WinAnsiEncoding` does not use or that others have, too, in
/// the order in which further characters take them.
const FREE_CODES: [u8; 8] = [127, 129, 141, 143, 144, 157, 160, 173];

/// The character of a code in `WinAnsiEncoding`.
fn win_ansi(code: u8) -> Option<char> {
    tables::WIN_ANSI.iter().find(|w| w.0 == code).map(|w| w.1)
}

/// What a reader takes the codes of `WinAnsiEncoding` for: unused ones are
/// bullets (Annex D.2, note 3).
pub(crate) fn win_ansi_read() -> impl Iterator<Item = (u8, char)> {
    (33..=255).map(|code| (code, '\u{2022}')).chain(tables::WIN_ANSI.iter().copied())
}

/// A code that is not in use, if possible the one of `WinAnsiEncoding`. The
/// code 32 is only for spaces, because word spacing applies to it (9.3.3).
pub(crate) fn free_code(text: &str, is_used: impl Fn(u8) -> bool) -> Option<u8> {
    let mut characters = text.chars();
    let single = characters.next().filter(|_| characters.next().is_none());
    let usual = single.and_then(|c| match c {
        '\u{A0}' => Some(160),
        '\u{AD}' => Some(173),
        _ => tables::WIN_ANSI.iter().find(|w| w.1 == c).map(|w| w.0),
    });
    let others = FREE_CODES.into_iter().chain(1..=31).chain((33..=255).rev());
    usual.into_iter().chain(others).find(|&code| !is_used(code))
}

/// A simple font and what its codes stand for: the glyph and the text.
pub(crate) struct SimpleFont<'a> {
    pub(crate) font: &'a Font,
    pub(crate) codes: BTreeMap<u8, (u16, String)>,
    /// The metadata stream of the font program.
    pub(crate) metadata: Option<ObjectId>,
    /// Whether others type with the font. CFF outlines are then in an
    /// OpenType program: Acrobat Reader reports form fonts that are bare CFF
    /// programs as damaged.
    pub(crate) editable: bool,
}

impl SimpleFont<'_> {
    /// Writes the font dictionary (Table 109) as object `id`, and what
    /// belongs to it.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder, id: ObjectId, tags: &mut Vec<String>) -> Result<()> {
        let font = self.font;
        let whole = font.permissions().no_subsetting();
        let mut base = base_font_name(font);
        if !whole {
            let glyphs = self.codes.values().map(|c| c.0).collect();
            let tag = (0..).map(|salt| subset_tag(font, &glyphs, salt)).find(|t| !tags.contains(t)).unwrap_or_default();
            base = format!("{tag}+{base}");
            tags.push(tag);
        }
        // Whether a code has the glyph that the encoding gives it.
        let is_usual = |code: u8, glyph| win_ansi(code).is_some_and(|c| font.glyph_index(c) == Some(glyph));
        let all_usual = self.codes.iter().all(|(&code, &(glyph, _))| is_usual(code, glyph));
        let cff = font.outlines() == Outlines::Cff;
        let mut encoding = all_usual.then(|| Object::name("WinAnsiEncoding"));
        let (key, mut file, program) = if cff {
            let mut names: Vec<(String, u16)> = Vec::new();
            let mut taken: BTreeSet<String> = BTreeSet::from([".notdef".to_owned()]);
            for (&code, (glyph, _)) in self.codes.iter().filter(|(code, c)| is_usual(**code, c.0)) {
                let name = win_ansi(code).map(|c| glyph_name::name_of(&c.to_string())).unwrap_or_default();
                if taken.insert(name.clone()) {
                    names.push((name, *glyph));
                }
            }
            let mut differences = Vec::new();
            let mut last = None;
            for (&code, (glyph, text)) in self.codes.iter().filter(|(code, c)| !is_usual(**code, c.0)) {
                let plain = glyph_name::name_of(text);
                let variants = (1..).map(|n| format!("{plain}.alt{n}"));
                let name = [plain.clone()].into_iter().chain(variants).find(|n| !taken.contains(n)).unwrap_or_default();
                if last != Some(code.wrapping_sub(1)) {
                    differences.push(i64::from(code).into());
                }
                last = Some(code);
                differences.push(Object::Name(Name::new(name.clone().into_bytes())?));
                taken.insert(name.clone());
                names.push((name, *glyph));
            }
            if !all_usual {
                let dict = Dictionary::new()
                    .with("Type", Object::name("Encoding"))
                    .with("BaseEncoding", Object::name("WinAnsiEncoding"))
                    .with("Differences", Object::Array(differences));
                encoding = Some(dict.into());
            }
            if whole {
                let used: BTreeSet<u16> = names.iter().map(|n| n.1).collect();
                let others = (1..font.num_glyphs()).filter(|g| !used.contains(g));
                names.extend(others.map(|g| (format!("glyph.{g}"), g)));
            }
            let (subtype, program) = if self.editable {
                ("OpenType", open_type_with_names(font, &base, &names)?)
            } else {
                let cff = Cff::parse(font.table(b"CFF ").unwrap_or_default())?;
                ("Type1C", cff.subset_with_names(&base, font.metrics().units_per_em, &names)?)
            };
            ("FontFile3", Dictionary::new().with("Subtype", Object::name(subtype)), program)
        } else {
            let program = if all_usual {
                subset_with_cmap(font, &self.codes.keys().filter_map(|&code| win_ansi(code)).collect())?
            } else {
                subset_with_codes(font, &self.codes.iter().map(|(&code, &(glyph, _))| (code, glyph)).collect())?
            };
            ("FontFile2", Dictionary::new().with("Length1", program.len()), program)
        };
        if let Some(metadata) = self.metadata {
            file.set("Metadata", metadata);
        }
        let name = Name::new(base.into_bytes())?;
        let file = doc.add_stream(file, &program);
        // A symbolic TrueType font has no encoding (9.6.5.4).
        let latin = all_usual || cff && self.codes.values().all(|c| c.1.chars().all(is_standard_latin));
        let descriptor = doc.add_object(descriptor(font, &name, latin).with(key, file));
        let characters = self.codes.iter().map(|(&code, (_, text))| (u16::from(code), text.as_str()));
        let unicode = unicode_cmap(characters, 1);
        let unicode = doc.add_stream(Dictionary::new(), unicode.as_bytes());

        let first = self.codes.keys().next().copied().unwrap_or(32);
        let last = self.codes.keys().next_back().copied().unwrap_or(32);
        let scale = 1000.0 / f64::from(font.metrics().units_per_em);
        // 0 marks codes that the font does not have.
        let width = |code| self.codes.get(&code).map_or(0.0, |c| f64::from(font.advance(c.0)) * scale);
        let mut dict = Dictionary::new()
            .with("Type", Object::name("Font"))
            .with("Subtype", Object::name(if cff { "Type1" } else { "TrueType" }))
            .with("BaseFont", name)
            .with("FirstChar", i64::from(first))
            .with("LastChar", i64::from(last))
            .with("Widths", Object::Array((first..=last).map(|code| number(round3(width(code)))).collect()))
            .with("FontDescriptor", descriptor)
            .with("ToUnicode", unicode);
        if let Some(encoding) = encoding {
            dict.set("Encoding", encoding);
        }
        doc.set_object(id, dict)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unused_codes_are_bullets() {
        let read: BTreeMap<u8, char> = win_ansi_read().collect();
        assert_eq!((read.len(), read[&127], read[&157], read[&149]), (224, '\u{2022}', '\u{2022}', '\u{2022}'));
        assert_eq!((read[&65], read[&160], read.get(&31)), ('A', ' ', None));
    }
}
