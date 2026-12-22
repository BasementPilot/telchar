//! The rules for fonts that PDF/X-4, PDF/A and WTPDF share: which codes the
//! content shows with which font, and what the font dictionaries and programs
//! need for that.
//!
//! Font programs that cannot be read are no reason for a message.

use crate::cmap::{collection_of, to_unicode};
use crate::content_use::Visitor;
use crate::field_font::{FontReader, differences, is_symbol};
use crate::font_program::{FontProgram, Selected};
use crate::glyph_font::GlyphFont;
use crate::reader::Document;
use std::collections::{BTreeMap, BTreeSet};
use telchar_fonts::glyph_name::is_listed;
use telchar_syntax::{
    Dictionary, IndirectBody, Item, Name, Object, ObjectId, Parser, ParserOptions, PdfString, Result,
};

/// What a message is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FontRule {
    /// The entry CIDSystemInfo of a CIDFont and its CMap.
    Characters,
    CidToGidMap,
    CMap,
    Embedding,
    /// A glyph that is painted is missing in the program.
    Missing,
    /// The glyph `.notdef` is shown.
    NotDef,
    Widths,
    TrueType,
    Unicode,
}

/// Where the standards have different rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FontRules {
    /// The `Supplement` of a CIDFont may be smaller than that of the CMap,
    /// not greater.
    pub(crate) is_smaller_supplement: bool,
    /// Programs of TrueType fonts may have other `cmap` subtables than those
    /// that ISO 32000 names: (3, 0) or a single one in symbolic fonts, any
    /// but (3, 0) in others.
    pub(crate) permits_other_subtables: bool,
    pub(crate) unicode: UnicodeRule,
}

/// What is demanded about the characters that codes stand for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnicodeRule {
    Nothing,
    /// The ToUnicode CMap, if there is one, only maps to characters.
    Valid,
    /// Every code stands for characters, too.
    Complete,
}

pub(crate) type Report<'p> = dyn FnMut(FontRule, String) + 'p;

/// The codes that are shown with a font.
pub(crate) type Codes<'u> = BTreeMap<&'u [u8], Shown>;

/// What the content does with a font.
#[derive(Default)]
pub(crate) struct Use {
    /// `None` for a direct object in the resources.
    pub(crate) id: Option<ObjectId>,
    pub(crate) dict: Dictionary,
    /// Whether a glyph is visible or clips, that is, not only text rendering
    /// mode 3 is used (9.3.6).
    pub(crate) rendered: bool,
    /// The number of bytes of all codes; `None` if they can have different
    /// lengths.
    code_length: Option<usize>,
    /// The codes, or the strings if the codes can have different lengths, up
    /// to a limit, and whether they are visible or clip.
    strings: BTreeMap<Vec<u8>, bool>,
    /// Whether there were more strings than the limit.
    pub(crate) is_incomplete: bool,
}

/// Upper bound on the different strings kept for each font.
const MAX_STRINGS: usize = 1_000_000;

/// The fonts that content shows text with.
#[derive(Default)]
pub(crate) struct Uses {
    pub(crate) list: Vec<Use>,
    known: BTreeMap<ObjectId, usize>,
}

impl Uses {
    pub(crate) fn add(&mut self, id: Option<ObjectId>, dict: &Dictionary, rendered: bool, strings: &[Object]) {
        // The same font can be in the resources of many pages and forms.
        let known = match id {
            Some(id) => self.known.get(&id).copied(),
            None => self.list.iter().position(|u| u.id.is_none() && u.dict == *dict),
        };
        let index = known.unwrap_or_else(|| {
            let code_length = match dict.get_name("Subtype").map(Name::as_bytes) {
                Some(b"Type0") => dict
                    .get_name("Encoding")
                    .is_some_and(|name| *name == "Identity-H" || *name == "Identity-V")
                    .then_some(2),
                _ => Some(1),
            };
            self.list.push(Use { id, dict: dict.clone(), code_length, ..Use::default() });
            self.list.len() - 1
        });
        if let Some(id) = id {
            self.known.insert(id, index);
        }
        let entry = &mut self.list[index];
        for string in strings {
            let Object::String(s) = string else { continue };
            if s.as_bytes().is_empty() {
                continue;
            }
            entry.rendered |= rendered;
            // Where all codes have the same length, there are few of them, so
            // that none is missing in long documents.
            for part in s.as_bytes().chunks(entry.code_length.unwrap_or(usize::MAX)) {
                if let Some(visible) = entry.strings.get_mut(part) {
                    *visible |= rendered;
                } else if entry.strings.len() < MAX_STRINGS {
                    entry.strings.insert(part.to_vec(), rendered);
                } else {
                    entry.is_incomplete = true;
                }
            }
        }
    }
}

impl Visitor for Uses {
    fn text(&mut self, _: &str, id: Option<ObjectId>, font: &Dictionary, mode: i64, strings: &[Object]) {
        self.add(id, font, mode != 3, strings);
    }
}

impl Use {
    /// How messages name the font.
    pub(crate) fn label(&self, doc: &Document<'_>) -> String {
        let name = self.dict.get("BaseFont").and_then(|o| doc.file().resolve(o).ok());
        let name = name.as_ref().and_then(Object::as_name);
        let name = name.map(|n| format!(" {}", String::from_utf8_lossy(n.as_bytes()))).unwrap_or_default();
        let id = self.id.map_or_else(|| "a direct object".to_owned(), |id| id.to_string());
        format!("the font{name} ({id})")
    }
}

/// A code that is shown.
pub(crate) struct Shown {
    pub(crate) cid: Option<i64>,
    rendered: bool,
    pub(crate) glyph: Selected,
    /// `Differences` names the glyph `.notdef`.
    is_not_defined: bool,
}

impl Document<'_> {
    /// The appearance streams of an annotation (Table 170).
    pub(crate) fn appearance_streams(&self, annotation: &Dictionary) -> Vec<ObjectId> {
        let Ok(Some(appearances)) = self.resolved_dictionary(annotation, "AP") else { return Vec::new() };
        let mut out = Vec::new();
        for (_, entry) in appearances.iter() {
            let stream =
                entry.as_reference().filter(|id| matches!(self.file().get(*id), Ok(Some(IndirectBody::Stream(_)))));
            match (stream, self.file().resolve(entry)) {
                (Some(id), _) => out.push(id),
                (None, Ok(Object::Dictionary(states))) => {
                    out.extend(states.iter().filter_map(|(_, o)| o.as_reference()));
                }
                _ => {}
            }
        }
        out
    }

    /// The fonts for which text with a missing glyph is shown, and how many
    /// codes have none.
    pub(crate) fn missing_glyphs(&self, uses: &Uses) -> Vec<(String, usize)> {
        let count = |used: &Use| {
            let reader = FontReader::new(self.file(), &used.dict);
            let font = GlyphFont::with_reader(&reader).ok()?;
            let codes = self.codes(&reader, used, &font).ok()?.0;
            let missing = codes.values().filter(|c| c.glyph == Selected::Missing || c.is_not_defined).count();
            (missing > 0).then(|| (used.label(self), missing))
        };
        uses.list.iter().filter_map(count).collect()
    }

    /// Checks the fonts with which text is shown.
    pub(crate) fn check_fonts(&self, uses: &Uses, rules: FontRules, push: &mut Report<'_>) -> Result<()> {
        for used in &uses.list {
            if used.strings.is_empty() {
                continue;
            }
            let reader = FontReader::new(self.file(), &used.dict);
            let label = used.label(self);
            match used.dict.get_name("Subtype").map(Name::as_bytes) {
                Some(b"Type0") => self.composite_font(&reader, used, &label, rules, push)?,
                Some(b"TrueType" | b"Type1" | b"MMType1") => simple_font(self, &reader, used, &label, rules, push)?,
                _ => {}
            }
            self.shown_codes(&reader, used, &label, rules, push)?;
        }
        Ok(())
    }

    fn composite_font(
        &self,
        reader: &FontReader<'_, '_>,
        used: &Use,
        label: &str,
        rules: FontRules,
        push: &mut Report<'_>,
    ) -> Result<()> {
        let cid_font = reader.cid_font()?;
        let descriptor = reader.dictionary(&cid_font, "FontDescriptor")?;
        let embedded = is_embedded(&descriptor);
        if used.rendered && !embedded {
            push(FontRule::Embedding, format!("{label} is used for rendering and shall be embedded"));
        }
        let glyph_map = reader.get(&cid_font, "CIDToGIDMap")?;
        if embedded
            && cid_font.get_name("Subtype").is_some_and(|s| *s == "CIDFontType2")
            && glyph_map.as_reference().is_none()
            && glyph_map.as_name().is_none_or(|n| *n != "Identity")
        {
            let what = "shall have a CIDToGIDMap that is a stream or Identity";
            push(FontRule::CidToGidMap, format!("the CIDFont of {label} {what}"));
        }
        let encoding = reader.get(reader.dict, "Encoding")?;
        if encoding.as_name().is_some_and(|n| !is_predefined(n)) {
            push(FontRule::CMap, format!("the CMap of {label} is not predefined and shall be embedded"));
        }
        if let Some(Some(IndirectBody::Stream(cmap))) =
            encoding.as_reference().map(|id| self.file().get(id)).transpose()?
        {
            let base = reader.get(&cmap.dict, "UseCMap")?;
            let (mode, used) = cmap_content(&self.stream_data(&cmap)?);
            if base != Object::Null && base.as_name().is_none_or(|n| !is_predefined(n))
                || used.is_some_and(|n| !is_predefined(&n))
            {
                push(FontRule::CMap, format!("the CMap of {label} refers to a CMap that is not predefined"));
            }
            if mode.unwrap_or(0) != reader.get(&cmap.dict, "WMode")?.as_integer().unwrap_or(0) {
                push(FontRule::CMap, format!("WMode of the CMap of {label} differs from the value in the stream"));
            }
        }
        // That of Identity-H and Identity-V fits to all fonts.
        let map = match (&encoding, encoding.as_reference()) {
            (Object::Name(name), _) => {
                collection_of(name.as_bytes()).filter(|_| is_predefined(name)).map(|(ordering, supplement)| {
                    Dictionary::new()
                        .with("Registry", PdfString::literal("Adobe"))
                        .with("Ordering", PdfString::literal(ordering))
                        .with("Supplement", supplement)
                })
            }
            (_, Some(id)) => Some(reader.dictionary(&self.file().get_dictionary(id)?, "CIDSystemInfo")?),
            _ => None,
        };
        if let Some(map) = map {
            let font = reader.dictionary(&cid_font, "CIDSystemInfo")?;
            let bytes = |d: &Dictionary, key: &str| match reader.get(d, key) {
                Ok(Object::String(s)) => s.as_bytes().to_vec(),
                _ => Vec::new(),
            };
            let same = ["Registry", "Ordering"].iter().all(|key| bytes(&map, key) == bytes(&font, key));
            let supplements = [&font, &map].map(|d| d.get_integer("Supplement").unwrap_or(0));
            let [font, map] = supplements;
            if !same || if rules.is_smaller_supplement { font > map } else { font < map } {
                push(FontRule::Characters, format!("the CIDSystemInfo of {label} and of its CMap do not agree"));
            }
        }
        Ok(())
    }

    /// The codes that are shown with a font, and its program.
    pub(crate) fn codes<'u>(
        &self,
        reader: &FontReader<'_, '_>,
        used: &'u Use,
        font: &GlyphFont,
    ) -> Result<(Codes<'u>, Option<FontProgram>)> {
        let kind = reader.dict.get_name("Subtype").map(Name::as_bytes);
        let composite = kind == Some(b"Type0");
        let has_program = matches!(kind, Some(b"Type0" | b"Type1" | b"MMType1" | b"TrueType"));
        let program = has_program.then(|| FontProgram::read(self, reader)).transpose()?;
        let notdef = if composite { BTreeSet::new() } else { codes_of_notdef(reader)? };
        let without_procedure = if kind == Some(b"Type3") { codes_without_procedure(reader)? } else { BTreeSet::new() };
        let mut codes: BTreeMap<&[u8], Shown> = BTreeMap::new();
        for (string, &rendered) in &used.strings {
            let mut rest = string.as_slice();
            while !rest.is_empty() {
                let (length, cid) =
                    if composite { font.next(rest).map_or((1, None), |g| (g.length, g.cid)) } else { (1, None) };
                let (code, after) = rest.split_at(length.clamp(1, rest.len()));
                rest = after;
                let new = || Shown {
                    cid,
                    rendered: false,
                    glyph: match &program {
                        Some(program) => program.select(code, cid),
                        None if code.first().is_some_and(|c| without_procedure.contains(c)) => Selected::Missing,
                        None => Selected::Unknown,
                    },
                    is_not_defined: code.first().is_some_and(|c| notdef.contains(c)),
                };
                codes.entry(code).or_insert_with(new).rendered |= rendered;
            }
        }
        Ok((codes, program))
    }

    /// Every code that is shown has a glyph, the width of this glyph, and
    /// stands for characters.
    fn shown_codes(
        &self,
        reader: &FontReader<'_, '_>,
        used: &Use,
        label: &str,
        rules: FontRules,
        push: &mut Report<'_>,
    ) -> Result<()> {
        let map =
            match reader.get(reader.dict, "ToUnicode")?.as_reference().map(|id| self.file().get(id)).transpose()? {
                Some(Some(IndirectBody::Stream(_))) => Some(to_unicode(self.file(), reader.dict)?),
                _ => None,
            };
        if let Some(map) = &map
            && rules.unicode != UnicodeRule::Nothing
            && map.values().any(|text| text.is_empty() || text.contains(['\0', '\u{FEFF}', '\u{FFFE}']))
        {
            push(FontRule::Unicode, format!("the ToUnicode CMap of {label} shall not map to U+0000, U+FEFF or U+FFFE"));
        }
        // Damaged CMaps and lists of widths have messages of their own.
        let Ok(font) = GlyphFont::with_reader(reader) else { return Ok(()) };
        let (codes, program) = self.codes(reader, used, &font)?;
        let (mut missing, mut undefined, mut different, mut vertical) = (0, 0, Vec::new(), 0);
        for (&code, shown) in &codes {
            let (cid, rendered) = (shown.cid, shown.rendered);
            let is_not_defined = shown.is_not_defined || cid == Some(0);
            undefined += usize::from(is_not_defined);
            missing += usize::from(!is_not_defined && shown.glyph == Selected::Missing);
            let (Selected::Glyph(glyph), Some(program), true) =
                (shown.glyph, program.as_ref().and_then(|p| p.program.as_ref()), rendered)
            else {
                continue;
            };
            let metrics = cid.and_then(|cid| font.cid_metrics(cid));
            let width = metrics.map(|(width, _)| width).or_else(|| Some(font.next(code).ok()?.advance * 1000.0));
            // A thousandth of the font size, and what rounding adds.
            let differs = |a: f64, b: f64| (a - b).abs() > 1.001;
            if let (Some(stated), Some(actual)) = (width, program.width(glyph))
                && differs(stated, actual)
            {
                different.push((code, stated, actual));
            }
            // The position vector can differ: it also puts marks on letters.
            if let (Some((_, Some([down, _]))), Some((advance, _))) = (metrics, program.vertical(glyph))
                && differs(-down, advance)
            {
                vertical += 1;
            }
        }
        if let Some((code, stated, actual)) = different.first() {
            let code: String = code.iter().map(|b| format!("{b:02X}")).collect();
            let more = if different.len() > 1 { format!(", and {} more", different.len() - 1) } else { String::new() };
            let what = format!(
                "{label} has other widths than its program: {stated:.0} instead of {actual:.0} for {code}{more}"
            );
            push(FontRule::Widths, what);
        }
        if vertical > 0 {
            push(FontRule::Widths, format!("W2 or DW2 of {label} differ from its program for {vertical} glyphs"));
        }
        for (rule, count) in [(FontRule::NotDef, undefined), (FontRule::Missing, missing)] {
            if count > 0 {
                push(rule, format!("{count} codes shown with {label} have no glyph (.notdef)"));
            }
        }
        let names = program.as_ref().and_then(|p| p.names.as_ref());
        if rules.unicode == UnicodeRule::Complete && needs_unicode(reader, &codes, names)? {
            match &map {
                None => push(FontRule::Unicode, format!("{label} shall have a ToUnicode CMap")),
                Some(map) => {
                    let unmapped = codes.keys().filter(|&&code| !map.contains_key(code)).count();
                    if unmapped > 0 {
                        let what = format!("the ToUnicode CMap of {label} lacks {unmapped} codes that are shown");
                        push(FontRule::Unicode, what);
                    }
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn is_embedded(descriptor: &Dictionary) -> bool {
    ["FontFile", "FontFile2", "FontFile3"].iter().any(|key| descriptor.contains_key(key))
}

fn simple_font(
    doc: &Document<'_>,
    reader: &FontReader<'_, '_>,
    used: &Use,
    label: &str,
    rules: FontRules,
    push: &mut Report<'_>,
) -> Result<()> {
    let descriptor = reader.dictionary(reader.dict, "FontDescriptor")?;
    if used.rendered && !is_embedded(&descriptor) {
        push(FontRule::Embedding, format!("{label} is used for rendering and shall be embedded"));
    }
    if used.dict.get_name("Subtype").is_some_and(|s| *s == "TrueType") {
        let encoding = reader.get(reader.dict, "Encoding")?;
        let found = subtables(doc, &descriptor);
        let has = |wanted: &[(usize, usize)]| {
            found.as_ref().is_none_or(|found| wanted.iter().any(|entry| found.contains(entry)))
        };
        let others = found.as_ref().map_or(1, |found| found.iter().filter(|&&entry| entry != (3, 0)).count());
        if is_symbolic(reader)? {
            if encoding != Object::Null {
                push(FontRule::TrueType, format!("{label} is symbolic, so it shall not have an Encoding"));
            }
            if rules.permits_other_subtables {
                if used.rendered && !has(&[(3, 0)]) && others != 1 {
                    let what = format!("the program of {label} shall have a cmap subtable (3, 0) or only one");
                    push(FontRule::TrueType, what);
                }
            } else if used.rendered && !has(&[(3, 0), (1, 0)]) {
                push(FontRule::TrueType, format!("the program of {label} shall have a cmap subtable (3, 0) or (1, 0)"));
            }
        } else if !is_latin(reader, &encoding)? {
            let what = "is not symbolic, so its encoding shall be MacRomanEncoding or WinAnsiEncoding";
            push(FontRule::TrueType, format!("{label} {what}"));
        } else if rules.permits_other_subtables {
            if used.rendered && others == 0 {
                push(
                    FontRule::TrueType,
                    format!("the program of {label} shall have a cmap subtable other than (3, 0)"),
                );
            }
        } else if used.rendered && !has(&[(3, 1), (1, 0)]) {
            push(FontRule::TrueType, format!("the program of {label} shall have a cmap subtable (3, 1) or (1, 0)"));
        }
        let differences = reader.get(&reader.dictionary(reader.dict, "Encoding")?, "Differences")?;
        if !is_symbolic(reader)? && differences != Object::Null {
            if !has(&[(3, 1)]) {
                let what = "has Differences, so its program shall have a cmap subtable (3, 1)";
                push(FontRule::TrueType, format!("{label} {what}"));
            }
            for item in differences.as_array().unwrap_or_default() {
                if let Object::Name(name) = reader.file.resolve(item)?
                    && !std::str::from_utf8(name.as_bytes()).is_ok_and(is_listed)
                    && name != ".notdef"
                {
                    let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
                    let what =
                        format!("{label} has the name {name} in Differences, which is not in the Adobe Glyph List");
                    push(FontRule::TrueType, what);
                    break;
                }
            }
        }
    }
    Ok(())
}

/// The `cmap` subtables of an embedded TrueType font, as platform and
/// encoding; `None` if they cannot be told.
fn subtables(doc: &Document<'_>, descriptor: &Dictionary) -> Option<Vec<(usize, usize)>> {
    let id = descriptor.get_reference("FontFile2")?;
    let Ok(Some(IndirectBody::Stream(stream))) = doc.file().get(id) else { return None };
    let data = doc.stream_data(&stream).ok()?;
    let number = |at: usize, n: usize| -> Option<usize> {
        Some(data.get(at..at.checked_add(n)?)?.iter().fold(0, |v, &b| v << 8 | usize::from(b)))
    };
    let tables = number(4, 2).unwrap_or(0);
    let record = (0..tables).map(|i| 12 + 16 * i).find(|&at| data.get(at..at + 4) == Some(b"cmap"));
    let Some(cmap) = record.and_then(|at| number(at + 8, 4)) else { return Some(Vec::new()) };
    let count = number(cmap.saturating_add(2), 2).unwrap_or(0);
    let entry = |i: usize| {
        let at = cmap.saturating_add(4 + 8 * i);
        Some((number(at, 2)?, number(at.saturating_add(2), 2)?))
    };
    Some((0..count).map_while(entry).collect())
}

/// The predefined CMaps (Table 116).
const PREDEFINED: [&str; 21] = [
    "83pv-RKSJ",
    "90ms-RKSJ",
    "90msp-RKSJ",
    "90pv-RKSJ",
    "Add-RKSJ",
    "B5pc",
    "CNS-EUC",
    "ETen-B5",
    "ETenms-B5",
    "EUC",
    "Ext-RKSJ",
    "GB-EUC",
    "GBK-EUC",
    "GBK2K",
    "GBKp-EUC",
    "GBpc-EUC",
    "HKscs-B5",
    "Identity",
    "KSC-EUC",
    "KSCms-UHC",
    "KSCpc-EUC",
];

fn is_predefined(name: &Name) -> bool {
    let Ok(name) = std::str::from_utf8(name.as_bytes()) else { return false };
    if name == "H" || name == "V" {
        return true;
    }
    // Three of them exist for horizontal writing only.
    let horizontal_only = ["83pv-RKSJ", "90pv-RKSJ", "KSCpc-EUC"];
    let (base, vertical) = match (name.strip_suffix("-H"), name.strip_suffix("-V")) {
        (Some(base), _) => (base, false),
        (_, Some(base)) => (base, true),
        _ => return false,
    };
    let unicode = ["UniGB", "UniCNS", "UniJIS", "UniKS"]
        .iter()
        .any(|p| base.strip_prefix(p).is_some_and(|rest| rest == "-UCS2" || rest == "-UTF16"));
    let half_width = base == "KSCms-UHC-HW" || base == "UniJIS-UCS2-HW";
    (PREDEFINED.contains(&base) && !(vertical && horizontal_only.contains(&base))) || unicode || half_width
}

/// The writing mode that a CMap file defines, and the CMap it is based on.
fn cmap_content(data: &[u8]) -> (Option<i64>, Option<Name>) {
    let mut parser = Parser::with_options(data, ParserOptions { max_depth: 16, allow_references: false });
    let (mut mode, mut base) = (None, None);
    let mut last: [Object; 2] = [Object::Null, Object::Null];
    while let Ok(Some(item)) = parser.parse_item() {
        match item {
            Item::Object(object) => {
                let [_, previous] = last;
                last = [previous, object];
            }
            Item::Keyword(b"def", _) if last[0].as_name().is_some_and(|n| *n == "WMode") => mode = last[1].as_integer(),
            Item::Keyword(b"usecmap", _) => base = last[1].as_name().cloned(),
            Item::Keyword(..) => {}
        }
    }
    (mode, base)
}

/// The flag Symbolic of the font descriptor (Table 121).
fn is_symbolic(reader: &FontReader<'_, '_>) -> Result<bool> {
    let descriptor = reader.dictionary(reader.dict, "FontDescriptor")?;
    Ok(reader.get(&descriptor, "Flags")?.as_integer().unwrap_or(0) & 4 != 0)
}

fn is_latin(reader: &FontReader<'_, '_>, encoding: &Object) -> Result<bool> {
    let base = match encoding {
        Object::Dictionary(d) => reader.get(d, "BaseEncoding")?,
        other => other.clone(),
    };
    Ok(base.as_name().is_some_and(|n| *n == "MacRomanEncoding" || *n == "WinAnsiEncoding"))
}

/// Whether the characters of the codes cannot be found without a ToUnicode
/// CMap.
fn needs_unicode(
    reader: &FontReader<'_, '_>,
    codes: &BTreeMap<&[u8], Shown>,
    names: Option<&BTreeMap<u8, String>>,
) -> Result<bool> {
    let kind = reader.dict.get_name("Subtype").map(Name::as_bytes);
    if kind == Some(b"Type0") {
        let info = reader.dictionary(&reader.cid_font()?, "CIDSystemInfo")?;
        let Object::String(ordering) = reader.get(&info, "Ordering")? else { return Ok(true) };
        // Korea1 is deprecated in PDF 2.0, but still named there (9.10.2).
        return Ok(![&b"GB1"[..], b"CNS1", b"Japan1", b"Korea1", b"KR"].contains(&ordering.as_bytes()));
    }
    let encoding = reader.get(reader.dict, "Encoding")?;
    if matches!(
        encoding.as_name().map(Name::as_bytes),
        Some(b"MacRomanEncoding" | b"MacExpertEncoding" | b"WinAnsiEncoding")
    ) {
        return Ok(false);
    }
    if kind == Some(b"TrueType") {
        return is_symbolic(reader);
    }
    let of_type3;
    let names = if kind == Some(b"Type3") {
        of_type3 = differences(reader)?;
        Some(&of_type3)
    } else {
        names
    };
    // Codes without a glyph have a message already.
    let known = |name: &String| is_listed(name) || is_symbol(name) || name == ".notdef";
    Ok(names.is_some_and(|names| codes.keys().any(|code| names.get(&code[0]).is_some_and(|name| !known(name)))))
}

/// The codes for which `Differences` names the glyph `.notdef`.
fn codes_of_notdef(reader: &FontReader<'_, '_>) -> Result<BTreeSet<u8>> {
    Ok(differences(reader)?.into_iter().filter(|(_, name)| name == ".notdef").map(|(code, _)| code).collect())
}

/// The codes of a Type 3 font without a glyph, or with one that has no
/// procedure (9.6.4).
fn codes_without_procedure(reader: &FontReader<'_, '_>) -> Result<BTreeSet<u8>> {
    let procedures = reader.dictionary(reader.dict, "CharProcs")?;
    let encoding = reader.get(reader.dict, "Encoding")?;
    // An encoding that the font is based on has names for other codes.
    let is_complete = encoding.as_dictionary().is_some_and(|d| !d.contains_key("BaseEncoding"));
    let names = differences(reader)?;
    let is_missing = |code: &u8| names.get(code).map_or(is_complete, |name| !procedures.contains_key(name));
    Ok((0..=255).filter(is_missing).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predefined_cmaps() {
        for name in ["H", "V", "Identity-V", "UniJIS-UTF16-H", "UniJIS-UCS2-HW-V", "KSCms-UHC-HW-H", "90pv-RKSJ-H"] {
            assert!(is_predefined(&Name::new(name).unwrap()), "{name}");
        }
        for name in ["", "Identity", "90pv-RKSJ-V", "UniJIS-UTF8-H", "Other-H", "UniJIS2004-UTF16-H"] {
            assert!(!is_predefined(&Name::new(name).unwrap()), "{name}");
        }
    }

    #[test]
    fn content_of_cmaps() {
        let (mode, base) = cmap_content(b"/Base-H usecmap begincmap /WMode 1 def /CMapName /X def");
        assert_eq!((mode, base), (Some(1), Some(Name::new("Base-H").unwrap())));
        assert_eq!(cmap_content(b"<< 1"), (None, None));
    }

    /// Long documents in Chinese or Japanese have more lines than this.
    #[test]
    fn fonts_that_show_many_strings() {
        let font =
            Dictionary::new().with("Subtype", Object::name("Type0")).with("Encoding", Object::name("UniGB-UTF16-H"));
        let id = Some(ObjectId { number: 1, generation: 0 });
        let mut uses = Uses::default();
        for i in 0..150_000 {
            let line = telchar_syntax::PdfString::literal(format!("{i:06}").into_bytes());
            uses.add(id, &font, true, &[line.into()]);
        }
        assert!(!uses.list[0].is_incomplete);
    }
}
