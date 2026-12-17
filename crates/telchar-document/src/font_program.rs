//! Which glyphs of embedded font programs the codes of fonts select
//! (ISO 32000-2 9.6.5, 9.7.4.2).

use crate::field_font::{FontReader, differences, glyph_character};
use crate::reader::Document;
use crate::simple_font::win_ansi_read;
use crate::standard_fonts as tables;
use telchar_fonts::{EmbeddedProgram, glyph_name};
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, Result};
use std::collections::BTreeMap;

/// What Mac OS has besides `MacRomanEncoding` (Table 113).
const MAC_OS: [(&str, u8); 15] = [
    ("notequal", 173),
    ("infinity", 176),
    ("lessequal", 178),
    ("greaterequal", 179),
    ("partialdiff", 182),
    ("summation", 183),
    ("product", 184),
    ("pi", 185),
    ("integral", 186),
    ("Omega", 189),
    ("radical", 195),
    ("approxequal", 197),
    ("Delta", 198),
    ("lozenge", 215),
    ("Euro", 219),
];

/// What a code selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Selected {
    Glyph(u16),
    /// The font program has no such glyph, so `.notdef` appears.
    Missing,
    /// It cannot be told, for example without a font program.
    Unknown,
}

impl From<Option<u16>> for Selected {
    fn from(glyph: Option<u16>) -> Self {
        glyph.filter(|&g| g != 0).map_or(Self::Missing, Self::Glyph)
    }
}

#[derive(Debug)]
enum Kind {
    Simple(Vec<Selected>),
    /// The stream `CIDToGIDMap`, and whether CIDs are glyph indices without
    /// one.
    Composite(Option<Vec<u8>>, bool),
}

/// A font of an existing file with its program.
#[derive(Debug)]
pub(crate) struct FontProgram {
    pub(crate) program: Option<EmbeddedProgram>,
    /// The names of the glyphs of the codes of a simple font. `None` if they
    /// are not known.
    pub(crate) names: Option<BTreeMap<u8, String>>,
    kind: Kind,
}

impl FontProgram {
    pub(crate) fn read(doc: &Document<'_>, reader: &FontReader<'_, '_>) -> Result<Self> {
        let composite = reader.dict.get_name("Subtype").is_some_and(|s| *s == "Type0");
        let font = if composite { reader.cid_font()? } else { reader.dict.clone() };
        let descriptor = reader.dictionary(&font, "FontDescriptor")?;
        // Damaged programs say nothing.
        let program = embedded(doc, &descriptor).and_then(|data| EmbeddedProgram::parse(&data).ok());
        if composite {
            let map = reader.get(&font, "CIDToGIDMap")?;
            let map = match map.as_reference().map(|id| reader.file.get(id)).transpose()?.flatten() {
                Some(IndirectBody::Stream(stream)) => Some(doc.stream_data(&stream)?),
                _ => None,
            };
            let is_index = font.get_name("Subtype").is_some_and(|s| *s == "CIDFontType2");
            return Ok(Self { program, names: None, kind: Kind::Composite(map, is_index) });
        }
        let true_type = font.get_name("Subtype").is_some_and(|s| *s == "TrueType");
        let names = code_names(reader, program.as_ref(), true_type)?;
        let symbolic = reader.get(&descriptor, "Flags")?.as_integer().unwrap_or(0) & 4 != 0;
        let by_name = !symbolic || reader.get(reader.dict, "Encoding")?.as_name().is_some();
        let glyphs = (0..=255u8).map(|code| {
            let Some(program) = &program else { return Selected::Unknown };
            let name = names.as_ref().map(|names| names.get(&code));
            match (true_type, name) {
                (false, Some(name)) if program.is_cff() => name.and_then(|n| program.glyph_named(n)).into(),
                (true, Some(name)) if by_name => name.map_or(Selected::Missing, |name| by_character(program, name)),
                (true, _) if !by_name => by_code(program, code),
                _ => Selected::Unknown,
            }
        });
        let kind = Kind::Simple(glyphs.collect());
        Ok(Self { program, names, kind })
    }

    /// The glyph of the code at the beginning of a string, which has the CID
    /// if the font is composite.
    pub(crate) fn select(&self, code: &[u8], cid: Option<i64>) -> Selected {
        match (&self.kind, cid) {
            (Kind::Simple(glyphs), _) => {
                code.first().and_then(|&c| glyphs.get(usize::from(c))).copied().unwrap_or(Selected::Unknown)
            }
            (Kind::Composite(..), Some(0)) => Selected::Missing,
            (Kind::Composite(Some(map), _), Some(cid)) => {
                let at = usize::try_from(cid).unwrap_or(usize::MAX).saturating_mul(2);
                let glyph = map.get(at..at.saturating_add(2)).map(|b| u16::from_be_bytes([b[0], b[1]]));
                let exists = |g: &u16| self.program.as_ref().is_none_or(|p| *g < p.num_glyphs());
                glyph.filter(exists).into()
            }
            (Kind::Composite(None, is_index), Some(cid)) => {
                let (Some(program), Ok(cid)) = (&self.program, u16::try_from(cid)) else { return Selected::Unknown };
                if *is_index { Some(cid).filter(|&g| g < program.num_glyphs()) } else { program.glyph_of_cid(cid) }
                    .into()
            }
            (Kind::Composite(..), None) => Selected::Unknown,
        }
    }
}

/// The data of the embedded font program.
pub(crate) fn embedded(doc: &Document<'_>, descriptor: &Dictionary) -> Option<Vec<u8>> {
    let id = ["FontFile", "FontFile2", "FontFile3"].iter().find_map(|key| descriptor.get_reference(key))?;
    match doc.file().get(id) {
        Ok(Some(IndirectBody::Stream(stream))) => doc.stream_data(&stream).ok(),
        _ => None,
    }
}

/// The name of the glyph for a character of the standard Latin set. No-break
/// spaces and soft hyphens have the names of the characters that they look
/// like (Annex D.2, notes 5 and 6).
fn name_of(c: char) -> String {
    let c = match c {
        '\u{A0}' => ' ',
        '\u{AD}' => '-',
        _ => c,
    };
    let standard = tables::GLYPH_NAMES.iter().find(|&&(_, other)| other == c);
    standard.map_or_else(|| glyph_name::name_of(c.encode_utf8(&mut [0; 4])), |(name, _)| (*name).to_owned())
}

/// The names of the glyphs of all codes of a simple font (9.6.5.2, 9.6.5.4).
fn code_names(
    reader: &FontReader<'_, '_>,
    program: Option<&EmbeddedProgram>,
    true_type: bool,
) -> Result<Option<BTreeMap<u8, String>>> {
    let of_table = |table: &[(u8, char)]| table.iter().map(|&(code, c)| (code, name_of(c))).collect::<BTreeMap<_, _>>();
    let encoding = reader.get(reader.dict, "Encoding")?;
    let dict = encoding.as_dictionary().cloned().unwrap_or_default();
    let base = match &encoding {
        Object::Name(_) => encoding.clone(),
        _ => reader.get(&dict, "BaseEncoding")?,
    };
    let mut names = match (base.as_name().map(Name::as_bytes), program) {
        (Some(b"WinAnsiEncoding"), _) => Some(win_ansi_read().map(|(code, c)| (code, name_of(c))).collect()),
        (Some(b"MacRomanEncoding"), _) => Some(of_table(tables::MAC_ROMAN)),
        (Some(b"StandardEncoding"), _) => Some(of_table(tables::STANDARD)),
        (Some(_), _) => None,
        (None, _) if true_type => Some(of_table(tables::STANDARD)),
        (None, Some(program)) if program.is_cff() => {
            Some(program.encoding().into_iter().map(|(code, name)| (code, name.to_owned())).collect())
        }
        (None, Some(_)) => None,
        (None, None) => match reader.built_in_names()? {
            Some(names) => Some(names),
            None => {
                let descriptor = reader.dictionary(reader.dict, "FontDescriptor")?;
                let symbolic = reader.get(&descriptor, "Flags")?.as_integer().unwrap_or(0) & 4 != 0;
                (!symbolic).then(|| of_table(tables::STANDARD))
            }
        },
    };
    if true_type && let Some(names) = &mut names {
        for (code, name) in of_table(tables::STANDARD) {
            names.entry(code).or_insert(name);
        }
    }
    if let Some(names) = &mut names {
        names.extend(differences(reader)?);
    }
    Ok(names)
}

/// The glyph of a TrueType font for a name.
fn by_character(program: &EmbeddedProgram, name: &str) -> Selected {
    let unicode = glyph_name::character(name);
    let found = if let Some(subtable) = program.subtable(3, 1) {
        unicode.and_then(|c| subtable.get(&u32::from(c)).copied())
    } else if let Some(subtable) = program.subtable(1, 0) {
        let c = glyph_character(name.as_bytes());
        let of_table = tables::MAC_ROMAN.iter().find(|&&(_, other)| Some(other) == c).map(|&(code, _)| code);
        let code = of_table.or_else(|| MAC_OS.iter().find(|(n, _)| *n == name).map(|&(_, code)| code));
        code.and_then(|code| subtable.get(&code.into()).copied())
    } else {
        return Selected::Unknown;
    };
    found.filter(|&g| g != 0).or_else(|| program.glyph_named(name)).into()
}

/// The glyph of a symbolic TrueType font for a code.
fn by_code(program: &EmbeddedProgram, code: u8) -> Selected {
    if let Some(subtable) = program.subtable(3, 0) {
        // The high byte is the same for all codes.
        let high = subtable.keys().next().map_or(0, |first| first & 0xFF00);
        let high = if [0, 0xF000, 0xF100, 0xF200].contains(&high) { high } else { 0xF000 };
        if let Some(&glyph) = subtable.get(&(high | u32::from(code))) {
            return Some(glyph).into();
        }
    }
    match program.subtable(1, 0) {
        Some(subtable) => subtable.get(&code.into()).copied().into(),
        None if program.subtable(3, 0).is_some() => Selected::Missing,
        None => Selected::Unknown,
    }
}
