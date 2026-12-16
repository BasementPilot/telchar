//! Fonts in WTPDF (8.4.5): which codes the content shows with which font, and
//! what the font dictionaries and programs need for that.
//!
//! Font programs that cannot be read are no reason for a message.

use crate::cmap::to_unicode;
use crate::content::{Operation, parse_content};
use crate::field_font::{FontReader, differences, is_symbol};
use crate::font_program::{FontProgram, Selected};
use crate::glyph_font::GlyphFont;
use crate::reader::{Document, PageInfo};
use crate::tags::Push;
use telchar_fonts::glyph_name::is_listed;
use telchar_syntax::{Dictionary, IndirectBody, Item, Name, Object, ObjectId, Parser, ParserOptions, Result};
use std::collections::{BTreeMap, BTreeSet};

/// What the content does with a font.
#[derive(Default)]
struct Use {
    /// `None` for a direct object in the resources.
    id: Option<ObjectId>,
    dict: Dictionary,
    /// Whether a glyph is visible or clips, that is, not only text rendering
    /// mode 3 is used (9.3.6).
    rendered: bool,
    /// The strings, up to a limit, and whether they are visible or clip.
    strings: BTreeMap<Vec<u8>, bool>,
}

/// Upper bound on the different strings kept for each font.
const MAX_STRINGS: usize = 100_000;

/// The part of the graphics state that matters here.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
struct State {
    /// The index in the list of fonts.
    font: Option<usize>,
    invisible: bool,
}

impl Document<'_> {
    /// The fonts that pages, their form XObjects and the appearances of
    /// their annotations show text with.
    fn used_fonts(&self, pages: &[PageInfo]) -> Vec<Use> {
        let mut uses = Vec::new();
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
        uses: &mut Vec<Use>,
        pending: &mut Vec<(ObjectId, State)>,
    ) {
        let Ok(operations) = parse_content(data) else { return };
        let resource = |category: &str, operation: &Operation| {
            let name = operation.operands.first()?.as_name()?;
            let list = self.resolved_dictionary(resources, category).ok()??;
            list.get_bytes(name.as_bytes()).cloned()
        };
        // The same font can be in the resources of many pages and forms.
        let mut font = |object: &Object| {
            let id = object.as_reference();
            let direct = object.as_dictionary();
            let known = |u: &Use| if id.is_some() { u.id == id } else { u.id.is_none() && Some(&u.dict) == direct };
            uses.iter().position(known).unwrap_or_else(|| {
                let dict = id.map(|id| self.file().get_dictionary(id).unwrap_or_default()).or(direct.cloned());
                uses.push(Use { id, dict: dict.unwrap_or_default(), ..Use::default() });
                uses.len() - 1
            })
        };
        let mut shown: BTreeMap<(usize, bool), Vec<&Object>> = BTreeMap::new();
        let mut stack = Vec::new();
        for operation in &operations {
            let first = operation.operands.first();
            match operation.operator.as_slice() {
                b"q" => stack.push(state.clone()),
                b"Q" => state = stack.pop().unwrap_or_default(),
                b"Tr" => state.invisible = first.and_then(Object::as_integer) == Some(3),
                b"Tf" => state.font = resource("Font", operation).as_ref().map(&mut font),
                b"gs" => {
                    let parameters = resource("ExtGState", operation).and_then(|o| self.file().resolve(&o).ok());
                    let entry = parameters.as_ref().and_then(Object::as_dictionary).and_then(|d| d.get_array("Font"));
                    if let Some(entry) = entry {
                        state.font = entry.first().filter(|o| o.as_reference().is_some()).map(&mut font);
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
                    let strings = operation.operands.last().map(std::slice::from_ref).unwrap_or_default();
                    let strings = strings.first().and_then(Object::as_array).unwrap_or(strings);
                    shown.entry((font, !state.invisible)).or_default().extend(strings);
                }
                _ => {}
            }
        }
        for ((font, rendered), strings) in shown {
            let entry = &mut uses[font];
            entry.rendered |= rendered;
            for string in strings {
                if let Object::String(s) = string
                    && entry.strings.len() < MAX_STRINGS
                {
                    *entry.strings.entry(s.as_bytes().to_vec()).or_default() |= rendered;
                }
            }
        }
    }

    pub(crate) fn wtpdf_fonts(&self, pages: &[PageInfo], push: &mut Push<'_>) -> Result<()> {
        for used in self.used_fonts(pages) {
            if used.strings.is_empty() {
                continue;
            }
            let reader = FontReader { file: self.file(), dict: &used.dict };
            let name = reader.get(&used.dict, "BaseFont")?;
            let name =
                name.as_name().map(|n| format!(" {}", String::from_utf8_lossy(n.as_bytes()))).unwrap_or_default();
            let id = used.id.map_or_else(|| "a direct object".to_owned(), |id| id.to_string());
            let label = format!("the font{name} ({id})");
            match used.dict.get_name("Subtype").map(Name::as_bytes) {
                Some(b"Type0") => self.composite_font(&reader, &used, &label, push)?,
                Some(b"TrueType" | b"Type1" | b"MMType1") => simple_font(self, &reader, &used, &label, push)?,
                _ => {}
            }
            self.shown_codes(&reader, &used, &label, push)?;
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

    /// 8.4.5.6, 8.4.5.8, 8.4.5.9: every code that is shown has a glyph, the
    /// width of this glyph, and stands for characters.
    fn shown_codes(&self, reader: &FontReader<'_, '_>, used: &Use, label: &str, push: &mut Push<'_>) -> Result<()> {
        let map =
            match reader.get(reader.dict, "ToUnicode")?.as_reference().map(|id| self.file().get(id)).transpose()? {
                Some(Some(IndirectBody::Stream(_))) => Some(to_unicode(self.file(), reader.dict)?),
                _ => None,
            };
        if let Some(map) = &map
            && map.values().any(|text| text.is_empty() || text.contains(['\0', '\u{FEFF}', '\u{FFFE}']))
        {
            push("WTPDF 8.4.5.8", format!("the ToUnicode CMap of {label} shall not map to U+0000, U+FEFF or U+FFFE"));
        }
        // Damaged CMaps and lists of widths have messages of their own.
        let Ok(font) = GlyphFont::read(self.file(), reader.dict) else { return Ok(()) };
        let kind = reader.dict.get_name("Subtype").map(Name::as_bytes);
        let composite = kind == Some(b"Type0");
        let has_program = matches!(kind, Some(b"Type0" | b"Type1" | b"MMType1" | b"TrueType"));
        let program = has_program.then(|| FontProgram::read(self, reader)).transpose()?;
        let notdef = if composite { BTreeSet::new() } else { codes_of_notdef(reader)? };
        // The codes with their CIDs, and whether they are visible.
        let mut codes: BTreeMap<&[u8], (Option<i64>, bool)> = BTreeMap::new();
        for (string, &rendered) in &used.strings {
            let mut rest = string.as_slice();
            while !rest.is_empty() {
                let (length, cid) =
                    if composite { font.next(rest).map_or((1, None), |g| (g.length, g.cid)) } else { (1, None) };
                let (code, after) = rest.split_at(length.clamp(1, rest.len()));
                rest = after;
                codes.entry(code).or_insert((cid, false)).1 |= rendered;
            }
        }
        let (mut missing, mut different, mut vertical) = (0, Vec::new(), 0);
        for (&code, &(cid, rendered)) in &codes {
            let selected = program.as_ref().map_or(Selected::Unknown, |p| p.select(code, cid));
            if selected == Selected::Missing || code.first().is_some_and(|c| notdef.contains(c)) {
                missing += 1;
            }
            let (Selected::Glyph(glyph), Some(program), true) =
                (selected, program.as_ref().and_then(|p| p.program.as_ref()), rendered)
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
            if let (Some((_, Some([down, origin]))), Some((advance, top))) = (metrics, program.vertical(glyph))
                && (differs(-down, advance) || top.is_some_and(|top| differs(origin, top)))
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
            push("WTPDF 8.4.5.6", what);
        }
        if vertical > 0 {
            push("WTPDF 8.4.5.6", format!("W2 or DW2 of {label} differ from its program for {vertical} glyphs"));
        }
        if missing > 0 {
            push("WTPDF 8.4.5.9", format!("{missing} codes shown with {label} have no glyph (.notdef)"));
        }
        let names = program.as_ref().and_then(|p| p.names.as_ref());
        if needs_unicode(reader, &codes, names)? {
            match &map {
                None => push("WTPDF 8.4.5.8", format!("{label} shall have a ToUnicode CMap")),
                Some(map) => {
                    let unmapped = codes.keys().filter(|&&code| !map.contains_key(code)).count();
                    if unmapped > 0 {
                        let what = format!("the ToUnicode CMap of {label} lacks {unmapped} codes that are shown");
                        push("WTPDF 8.4.5.8", what);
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
        }
        let differences = reader.get(&reader.dictionary(reader.dict, "Encoding")?, "Differences")?;
        if !is_symbolic(reader)? && differences != Object::Null {
            if !has_subtable(doc, &descriptor, &[(3, 1)]) {
                let what = "has Differences, so its program shall have a cmap subtable (3, 1)";
                push("WTPDF 8.4.5.7", format!("{label} {what}"));
            }
            for item in differences.as_array().unwrap_or_default() {
                if let Object::Name(name) = reader.file.resolve(item)?
                    && !std::str::from_utf8(name.as_bytes()).is_ok_and(is_listed)
                    && name != ".notdef"
                {
                    let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
                    let what =
                        format!("{label} has the name {name} in Differences, which is not in the Adobe Glyph List");
                    push("WTPDF 8.4.5.7", what);
                    break;
                }
            }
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

/// Whether the characters of the codes cannot be found without a ToUnicode
/// CMap.
fn needs_unicode(
    reader: &FontReader<'_, '_>,
    codes: &BTreeMap<&[u8], (Option<i64>, bool)>,
    names: Option<&BTreeMap<u8, String>>,
) -> Result<bool> {
    let kind = reader.dict.get_name("Subtype").map(Name::as_bytes);
    if kind == Some(b"Type0") {
        let info = reader.dictionary(&reader.cid_font()?, "CIDSystemInfo")?;
        let Object::String(ordering) = reader.get(&info, "Ordering")? else { return Ok(true) };
        return Ok(![&b"GB1"[..], b"CNS1", b"Japan1", b"KR"].contains(&ordering.as_bytes()));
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
