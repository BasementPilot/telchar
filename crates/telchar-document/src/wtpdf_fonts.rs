//! Fonts in WTPDF (8.4.5): which codes the content shows with which font, and
//! what the font dictionaries need for that.
//!
//! Not checked here: whether widths agree with the font program, and glyph
//! names that are not in the list of `field_font`.

use crate::content::{Operation, parse_content};
use crate::field_font::FontReader;
use crate::glyph_font::{GlyphFont, read_unicode};
use crate::reader::{Document, PageInfo};
use crate::tags::Push;
use telchar_syntax::{Dictionary, IndirectBody, Item, Name, Object, ObjectId, Parser, ParserOptions, Result};
use std::collections::{BTreeMap, BTreeSet};

/// What the content does with a font.
#[derive(Default)]
struct Use {
    dict: Dictionary,
    /// Whether a glyph is visible or clips, that is, not only text rendering
    /// mode 3 is used (9.3.6).
    rendered: bool,
    /// The strings, up to a limit.
    strings: BTreeSet<Vec<u8>>,
}

/// Upper bound on the different strings kept for each font.
const MAX_STRINGS: usize = 100_000;

/// The part of the graphics state that matters here.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
struct State {
    font: Option<ObjectId>,
    invisible: bool,
}

impl Document<'_> {
    /// The fonts that pages, their form XObjects and the appearances of
    /// their annotations show text with.
    fn used_fonts(&self, pages: &[PageInfo]) -> BTreeMap<ObjectId, Use> {
        let mut uses = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for page in pages {
            let mut pending: Vec<(ObjectId, State)> = Vec::new();
            if let Ok(data) = self.page_content(page) {
                self.font_uses(&data, &page.resources, State::default(), &mut uses, &mut pending);
            }
            let appearances = self.annotations(page).unwrap_or_default();
            for annotation in appearances {
                pending.extend(self.appearance_streams(&annotation.dict).into_iter().map(|id| (id, State::default())));
            }
            while let Some((form, state)) = pending.pop() {
                if !seen.insert((form, state.clone())) {
                    continue;
                }
                let Ok(Some(IndirectBody::Stream(stream))) = self.file().get(form) else { continue };
                let resources = self.resolved_dictionary(&stream.dict, "Resources").ok().flatten();
                let resources = resources.unwrap_or_else(|| page.resources.clone());
                if let Ok(data) = self.stream_data(&stream) {
                    self.font_uses(&data, &resources, state, &mut uses, &mut pending);
                }
            }
        }
        uses
    }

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

    fn font_uses(
        &self,
        data: &[u8],
        resources: &Dictionary,
        mut state: State,
        uses: &mut BTreeMap<ObjectId, Use>,
        pending: &mut Vec<(ObjectId, State)>,
    ) {
        let Ok(operations) = parse_content(data) else { return };
        let resource = |category: &str, operation: &Operation| {
            let name = operation.operands.first()?.as_name()?;
            let list = self.resolved_dictionary(resources, category).ok()??;
            list.get_bytes(name.as_bytes()).cloned()
        };
        let mut stack = Vec::new();
        for operation in &operations {
            let first = operation.operands.first();
            match operation.operator.as_slice() {
                b"q" => stack.push(state.clone()),
                b"Q" => state = stack.pop().unwrap_or_default(),
                b"Tr" => state.invisible = first.and_then(Object::as_integer) == Some(3),
                b"Tf" => state.font = resource("Font", operation).and_then(|o| o.as_reference()),
                b"gs" => {
                    let parameters = resource("ExtGState", operation).and_then(|o| self.file().resolve(&o).ok());
                    let font = parameters.as_ref().and_then(Object::as_dictionary).and_then(|d| d.get_array("Font"));
                    if let Some(font) = font {
                        state.font = font.first().and_then(Object::as_reference);
                    }
                }
                b"Do" => {
                    let form = resource("XObject", operation).and_then(|o| o.as_reference());
                    let is_form = |id: &ObjectId| {
                        let dict = self.file().get_dictionary(*id);
                        dict.is_ok_and(|d| d.get_name("Subtype").is_some_and(|s| *s == "Form"))
                    };
                    pending.extend(form.filter(is_form).map(|id| (id, state.clone())));
                }
                b"Tj" | b"'" | b"\"" | b"TJ" => {
                    let Some(font) = state.font else { continue };
                    let entry = uses.entry(font).or_insert_with(|| Use {
                        dict: self.file().get_dictionary(font).unwrap_or_default(),
                        ..Use::default()
                    });
                    entry.rendered |= !state.invisible;
                    let shown = operation.operands.last().map(std::slice::from_ref).unwrap_or_default();
                    let shown = shown.first().and_then(Object::as_array).unwrap_or(shown);
                    for string in shown {
                        if let Object::String(s) = string
                            && entry.strings.len() < MAX_STRINGS
                        {
                            entry.strings.insert(s.as_bytes().to_vec());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn wtpdf_fonts(&self, pages: &[PageInfo], push: &mut Push<'_>) -> Result<()> {
        for (id, used) in self.used_fonts(pages) {
            let reader = FontReader { file: self.file(), dict: &used.dict };
            let name = reader.get(&used.dict, "BaseFont")?;
            let name =
                name.as_name().map(|n| format!(" {}", String::from_utf8_lossy(n.as_bytes()))).unwrap_or_default();
            let label = format!("the font{name} ({id})");
            match used.dict.get_name("Subtype").map(Name::as_bytes) {
                Some(b"Type0") => self.composite_font(&reader, &used, &label, push)?,
                Some(b"TrueType" | b"Type1" | b"MMType1") => simple_font(self, &reader, &used, &label, push)?,
                _ => {}
            }
            self.unicode_maps(&reader, &used, &label, push)?;
        }
        Ok(())
    }

    /// 8.4.5.3, 8.4.5.5.1.
    fn composite_font(&self, reader: &FontReader<'_, '_>, used: &Use, label: &str, push: &mut Push<'_>) -> Result<()> {
        let cid_font = reader.cid_font()?;
        let descriptor = reader.dictionary(&cid_font, "FontDescriptor")?;
        let embedded = is_embedded(&descriptor);
        if used.rendered && !embedded {
            push("WTPDF 8.4.5.5.1", format!("{label} is used for rendering and shall be embedded"));
        }
        if embedded
            && cid_font.get_name("Subtype").is_some_and(|s| *s == "CIDFontType2")
            && reader.get(&cid_font, "CIDToGIDMap")? == Object::Null
        {
            push("WTPDF 8.4.5.3.2", format!("the CIDFont of {label} shall have a CIDToGIDMap"));
        }
        let encoding = reader.get(reader.dict, "Encoding")?;
        if encoding.as_name().is_some_and(|n| !is_predefined(n)) {
            push("WTPDF 8.4.5.4", format!("the CMap of {label} is not predefined and shall be embedded"));
        }
        if let Some(Some(IndirectBody::Stream(cmap))) =
            encoding.as_reference().map(|id| self.file().get(id)).transpose()?
        {
            let base = reader.get(&cmap.dict, "UseCMap")?;
            let (mode, used) = cmap_content(&self.stream_data(&cmap)?);
            if base != Object::Null && base.as_name().is_none_or(|n| !is_predefined(n))
                || used.is_some_and(|n| !is_predefined(&n))
            {
                push("WTPDF 8.4.5.4", format!("the CMap of {label} refers to a CMap that is not predefined"));
            }
            if mode.unwrap_or(0) != reader.get(&cmap.dict, "WMode")?.as_integer().unwrap_or(0) {
                push("WTPDF 8.4.5.4", format!("WMode of the CMap of {label} differs from the value in the stream"));
            }
        }
        if let Some(cmap) = encoding.as_reference().map(|id| self.file().get_dictionary(id)).transpose()? {
            let (map, font) =
                (reader.dictionary(&cmap, "CIDSystemInfo")?, reader.dictionary(&cid_font, "CIDSystemInfo")?);
            let bytes = |d: &Dictionary, key: &str| match reader.get(d, key) {
                Ok(Object::String(s)) => s.as_bytes().to_vec(),
                _ => Vec::new(),
            };
            let same = ["Registry", "Ordering"].iter().all(|key| bytes(&map, key) == bytes(&font, key));
            if !same || font.get_integer("Supplement").unwrap_or(0) < map.get_integer("Supplement").unwrap_or(0) {
                push("WTPDF 8.4.5.3.1", format!("the CIDSystemInfo of {label} and of its CMap do not agree"));
            }
        }
        Ok(())
    }

    /// 8.4.5.8, 8.4.5.9: every code that is shown has a glyph and stands for
    /// characters.
    fn unicode_maps(&self, reader: &FontReader<'_, '_>, used: &Use, label: &str, push: &mut Push<'_>) -> Result<()> {
        let map =
            match reader.get(reader.dict, "ToUnicode")?.as_reference().map(|id| self.file().get(id)).transpose()? {
                Some(Some(IndirectBody::Stream(stream))) => Some(read_unicode(&self.stream_data(&stream)?)?),
                _ => None,
            };
        if let Some(map) = &map
            && map.values().any(|text| text.is_empty() || text.contains(['\0', '\u{FEFF}', '\u{FFFE}']))
        {
            push("WTPDF 8.4.5.8", format!("the ToUnicode CMap of {label} shall not map to U+0000, U+FEFF or U+FFFE"));
        }
        let composite = reader.dict.get_name("Subtype").is_some_and(|s| *s == "Type0");
        // Other CMaps cannot be read yet, and the widths of standard fonts
        // are not all known; neither says anything about the document.
        let Ok(font) = GlyphFont::read(self.file(), reader.dict) else { return Ok(()) };
        let notdef = if composite { BTreeSet::new() } else { codes_of_notdef(reader)? };
        let glyphs = if composite { glyph_map(self, reader)? } else { None };
        let mut unmapped = BTreeSet::new();
        let mut missing = BTreeSet::new();
        for string in &used.strings {
            let mut rest = string.as_slice();
            while !rest.is_empty() {
                let Ok(glyph) = font.next(rest) else {
                    rest = &rest[1..];
                    continue;
                };
                let (code, after) = rest.split_at(glyph.length.min(rest.len()));
                rest = after;
                let gid = match (&glyphs, glyph.cid) {
                    (Some(map), Some(cid)) => {
                        let at = usize::try_from(cid).unwrap_or(usize::MAX).saturating_mul(2);
                        map.get(at..at.saturating_add(2)).map_or(0, |b| i64::from(u16::from_be_bytes([b[0], b[1]])))
                    }
                    (_, cid) => cid.unwrap_or(1),
                };
                if gid == 0 || glyph.cid == Some(0) || code.first().is_some_and(|c| notdef.contains(c)) {
                    missing.insert(code.to_vec());
                }
                if map.as_ref().is_some_and(|m| !m.contains_key(code)) {
                    unmapped.insert(code.to_vec());
                }
            }
        }
        if !missing.is_empty() {
            push("WTPDF 8.4.5.9", format!("{} codes shown with {label} have no glyph (.notdef)", missing.len()));
        }
        if map.is_none() && !used.strings.is_empty() && needs_unicode(reader, composite)? {
            push("WTPDF 8.4.5.8", format!("{label} shall have a ToUnicode CMap"));
        }
        if !unmapped.is_empty() && needs_unicode(reader, composite)? {
            let what = format!("the ToUnicode CMap of {label} lacks {} codes that are shown", unmapped.len());
            push("WTPDF 8.4.5.8", what);
        }
        Ok(())
    }
}

fn is_embedded(descriptor: &Dictionary) -> bool {
    ["FontFile", "FontFile2", "FontFile3"].iter().any(|key| descriptor.contains_key(key))
}

/// 8.4.5.5.1 and 8.4.5.7.
fn simple_font(
    doc: &Document<'_>,
    reader: &FontReader<'_, '_>,
    used: &Use,
    label: &str,
    push: &mut Push<'_>,
) -> Result<()> {
    let descriptor = reader.dictionary(reader.dict, "FontDescriptor")?;
    if used.rendered && !is_embedded(&descriptor) {
        push("WTPDF 8.4.5.5.1", format!("{label} is used for rendering and shall be embedded"));
    }
    if used.dict.get_name("Subtype").is_some_and(|s| *s == "TrueType") {
        let encoding = reader.get(reader.dict, "Encoding")?;
        if is_symbolic(reader)? {
            if encoding != Object::Null {
                push("WTPDF 8.4.5.7", format!("{label} is symbolic, so it shall not have an Encoding"));
            }
            if used.rendered && !has_subtable(doc, &descriptor, &[(3, 0), (1, 0)]) {
                push("WTPDF 8.4.5.7", format!("the program of {label} shall have a cmap subtable (3, 0) or (1, 0)"));
            }
        } else if !is_latin(reader, &encoding)? {
            let what = "is not symbolic, so its encoding shall be MacRomanEncoding or WinAnsiEncoding";
            push("WTPDF 8.4.5.7", format!("{label} {what}"));
        } else if used.rendered && !has_subtable(doc, &descriptor, &[(3, 1), (1, 0)]) {
            push("WTPDF 8.4.5.7", format!("the program of {label} shall have a cmap subtable (3, 1) or (1, 0)"));
        } else if reader.get(&reader.dictionary(reader.dict, "Encoding")?, "Differences")? != Object::Null
            && !has_subtable(doc, &descriptor, &[(3, 1)])
        {
            let what = "has Differences, so its program shall have a cmap subtable (3, 1)";
            push("WTPDF 8.4.5.7", format!("{label} {what}"));
        }
    }
    Ok(())
}

/// Whether an embedded TrueType font has one of the `cmap` subtables, given
/// as platform and encoding; `true` if it cannot be told.
fn has_subtable(doc: &Document<'_>, descriptor: &Dictionary, wanted: &[(u16, u16)]) -> bool {
    let Some(id) = descriptor.get_reference("FontFile2") else { return true };
    let Ok(Some(IndirectBody::Stream(stream))) = doc.file().get(id) else { return true };
    let Ok(data) = doc.stream_data(&stream) else { return true };
    let number = |at: usize, n: usize| -> Option<usize> {
        Some(data.get(at..at.checked_add(n)?)?.iter().fold(0, |v, &b| v << 8 | usize::from(b)))
    };
    let tables = number(4, 2).unwrap_or(0);
    let record = (0..tables).map(|i| 12 + 16 * i).find(|&at| data.get(at..at + 4) == Some(b"cmap"));
    let Some(cmap) = record.and_then(|at| number(at + 8, 4)) else { return false };
    let count = number(cmap.saturating_add(2), 2).unwrap_or(0);
    (0..count).any(|i| {
        let at = cmap.saturating_add(4 + 8 * i);
        let found = (number(at, 2), number(at.saturating_add(2), 2));
        wanted.iter().any(|&(p, e)| found == (Some(p.into()), Some(e.into())))
    })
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

/// Whether the characters cannot be found without a ToUnicode CMap. Type 1
/// and Type 3 fonts depend on the names of their glyphs, which are not
/// examined.
fn needs_unicode(reader: &FontReader<'_, '_>, composite: bool) -> Result<bool> {
    if composite {
        let info = reader.dictionary(&reader.cid_font()?, "CIDSystemInfo")?;
        let Object::String(ordering) = reader.get(&info, "Ordering")? else { return Ok(true) };
        return Ok(![&b"GB1"[..], b"CNS1", b"Japan1", b"KR"].contains(&ordering.as_bytes()));
    }
    let encoding = reader.get(reader.dict, "Encoding")?;
    let predefined = encoding
        .as_name()
        .is_some_and(|n| *n == "MacRomanEncoding" || *n == "MacExpertEncoding" || *n == "WinAnsiEncoding");
    let true_type = reader.dict.get_name("Subtype").is_some_and(|s| *s == "TrueType");
    Ok(true_type && !predefined && is_symbolic(reader)?)
}

/// The codes for which `Differences` names the glyph `.notdef`.
fn codes_of_notdef(reader: &FontReader<'_, '_>) -> Result<BTreeSet<u8>> {
    let mut out = BTreeSet::new();
    let encoding = reader.dictionary(reader.dict, "Encoding")?;
    let mut code = 0i64;
    for item in reader.get(&encoding, "Differences")?.as_array().unwrap_or_default() {
        match reader.file.resolve(item)? {
            Object::Integer(i) => code = i,
            Object::Name(name) => {
                if name == ".notdef" {
                    out.extend(u8::try_from(code));
                }
                code = code.saturating_add(1);
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The glyph of each CID, if a stream says so (Table 115).
fn glyph_map(doc: &Document<'_>, reader: &FontReader<'_, '_>) -> Result<Option<Vec<u8>>> {
    let map = reader.get(&reader.cid_font()?, "CIDToGIDMap")?;
    match map.as_reference().map(|id| reader.file.get(id)).transpose()?.flatten() {
        Some(IndirectBody::Stream(stream)) => Ok(Some(doc.stream_data(&stream)?)),
        _ => Ok(None),
    }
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
}
