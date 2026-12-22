//! What PDF/A permits in the content of pages (see [`crate::content_use`]).

use crate::color::ColorSpace;
use crate::content::Operation;
use crate::content_use::{CMYK, Devices, GRAY, NONE, Visitor, profile_devices};
use crate::field_font::FontReader;
use crate::font_check::{FontRule, FontRules, UnicodeRule, Use, Uses};
use crate::font_program::FontProgram;
use crate::pdfa::{Findings, PRIVATE_USE, PdfaLevel, TEXT, has_private_use};
use crate::reader::{Document, PageInfo};
use std::collections::BTreeSet;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, Result, decode_text_string};

const COLOR: &str = "PDF/A colour";
const FONTS: &str = "PDF/A fonts";
const GRAPHICS: &str = "PDF/A graphics";
const IMAGES: &str = "PDF/A images";
const LIMITS: &str = "PDF/A limits";
const TRANSPARENCY: &str = "PDF/A transparency";

/// Filters that inline images may use.
const INLINE_FILTERS: [&str; 12] = [
    "ASCIIHexDecode",
    "AHx",
    "ASCII85Decode",
    "A85",
    "FlateDecode",
    "Fl",
    "RunLengthDecode",
    "RL",
    "CCITTFaxDecode",
    "CCF",
    "DCTDecode",
    "DCT",
];

pub(crate) const BLEND_MODES: [&str; 17] = [
    "Normal",
    "Compatible",
    "Multiply",
    "Screen",
    "Overlay",
    "Darken",
    "Lighten",
    "ColorDodge",
    "ColorBurn",
    "HardLight",
    "SoftLight",
    "Difference",
    "Exclusion",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
];

pub(crate) const INTENTS: [&str; 4] = ["RelativeColorimetric", "AbsoluteColorimetric", "Perceptual", "Saturation"];

/// The profile of an output intent: the device colours that it covers, and
/// its data.
pub(crate) type Target = (Devices, Vec<u8>);

struct Rules<'w, 'd> {
    doc: &'w Document<'d>,
    level: PdfaLevel,
    found: &'w mut Findings,
    document: Option<Target>,
    /// The output intent of the page, or of the document.
    target: Option<Target>,
    fonts: Uses,
    seen: BTreeSet<ObjectId>,
    /// Places and device colours that do not fit: painted ones, and those
    /// that are only chosen.
    painted: BTreeSet<(String, &'static str)>,
    chosen: BTreeSet<(String, &'static str)>,
    /// Whether transparent pages can blend in a known colour space.
    can_blend: bool,
}

impl Document<'_> {
    /// Checks the content of pages and appearances. `document` is the output
    /// intent of the document.
    pub(crate) fn pdfa_content(
        &self,
        pages: &[PageInfo],
        level: PdfaLevel,
        document: Option<Target>,
        found: &mut Findings,
    ) -> Result<()> {
        let mut rules = Rules {
            doc: self,
            level,
            found,
            target: document.clone(),
            document,
            fonts: Uses::default(),
            seen: BTreeSet::new(),
            painted: BTreeSet::new(),
            chosen: BTreeSet::new(),
            can_blend: true,
        };
        self.visit_content(pages, true, &mut rules);
        let fonts = std::mem::take(&mut rules.fonts);
        // Such colours change nothing, but veraPDF does not accept them.
        for (place, name) in rules.chosen.difference(&rules.painted) {
            let message =
                format!("{name} is chosen, though nothing is painted with it, and does not fit the output intent");
            rules.found.at(COLOR, place, message);
        }
        let font_rules = FontRules {
            is_smaller_supplement: true,
            permits_other_subtables: level.is_old(),
            unicode: match level {
                PdfaLevel::A2b | PdfaLevel::A3b => UnicodeRule::Nothing,
                PdfaLevel::A2u | PdfaLevel::A3u => UnicodeRule::Complete,
                _ => UnicodeRule::Valid,
            },
        };
        self.check_fonts(&fonts, font_rules, &mut |_: FontRule, message| found.add(FONTS, message))?;
        for used in &fonts.list {
            let reader = FontReader::new(self.file(), &used.dict);
            self.pdfa_font(&reader, &used.label(self), found)?;
            if level.is_old() {
                self.incomplete_glyph_lists(used)?.into_iter().for_each(|message| found.add(FONTS, message));
            }
        }
        Ok(())
    }

    /// What font dictionaries shall have (9.6, 9.7), and lists of glyphs.
    fn pdfa_font(&self, reader: &FontReader<'_, '_>, label: &str, found: &mut Findings) -> Result<()> {
        let dict = reader.dict;
        let kind = dict.get_name("Subtype").map(Name::as_bytes);
        let is_composite = kind == Some(b"Type0");
        let font = if is_composite { reader.cid_font()? } else { dict.clone() };
        for part in [dict, &font] {
            if !part.has_type("Font") {
                found.add(FONTS, format!("{label} shall have the Type Font"));
            }
            match reader.get(part, "BaseFont")?.as_name() {
                Some(name) if std::str::from_utf8(name.as_bytes()).is_err() => {
                    found.add(FONTS, format!("the name of {label} shall be valid UTF-8"));
                }
                None if kind != Some(b"Type3") => found.add(FONTS, format!("{label} shall have a BaseFont")),
                _ => {}
            }
        }
        let descriptor = reader.dictionary(&font, "FontDescriptor")?;
        match kind {
            Some(b"Type0") => {}
            Some(b"Type1" | b"MMType1" | b"TrueType" | b"Type3") => {
                let bound = |key: &str| -> Result<Option<i64>> { Ok(reader.get(dict, key)?.as_integer()) };
                let widths = reader.get(dict, "Widths")?.as_array().map(<[Object]>::len);
                let is_complete = match (bound("FirstChar")?, bound("LastChar")?, widths) {
                    (Some(first), Some(last), Some(count)) => {
                        last.checked_sub(first).and_then(|n| n.checked_add(1)) == i64::try_from(count).ok()
                    }
                    _ => false,
                };
                if !is_complete {
                    let what = "shall have FirstChar, LastChar and as many Widths";
                    found.add(FONTS, format!("{label} {what}"));
                }
            }
            _ => found.add(FONTS, format!("{label} has no valid Subtype")),
        }
        for key in ["FontFile", "FontFile2", "FontFile3"] {
            if let Some(id) = descriptor.get_reference(key)
                && let Some(IndirectBody::Stream(stream)) = self.file().get(id)?
                && let Err(e) = self.stream_data(&stream)
            {
                found.add(FONTS, format!("the program of {label} cannot be read: {}", e.message));
            }
        }
        if let Some(id) = descriptor.get_reference("FontFile3")
            && let Some(stream) = self.file().stream_dictionary(id)?
        {
            let is_known = |n: &Name| ["Type1C", "CIDFontType0C", "OpenType"].iter().any(|k| *n == **k);
            if !stream.get_name("Subtype").is_some_and(is_known) {
                found.add(FONTS, format!("the program of {label} has no valid Subtype"));
            }
        }
        Ok(())
    }

    /// `CharSet` and `CIDSet` of subsets are optional, but shall be complete.
    pub(crate) fn incomplete_glyph_lists(&self, used: &Use) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let (reader, label) = (&FontReader::new(self.file(), &used.dict), used.label(self));
        let is_composite = used.dict.get_name("Subtype").is_some_and(|n| *n == "Type0");
        let font = if is_composite { reader.cid_font()? } else { used.dict.clone() };
        let descriptor = &reader.dictionary(&font, "FontDescriptor")?;
        if !is_subset(&reader.get(&font, "BaseFont")?) {
            return Ok(out);
        }
        let Some(program) = reader.program() else { return Ok(out) };
        if let (false, Object::String(list)) = (is_composite, reader.get(descriptor, "CharSet")?) {
            let names: BTreeSet<&[u8]> =
                list.as_bytes().split(|b| *b == b'/').skip(1).map(<[u8]>::trim_ascii).collect();
            if program.glyph_names().any(|name| name != ".notdef" && !names.contains(name.as_bytes())) {
                out.push(format!("CharSet of {label} shall list all glyphs of the program"));
            }
        }
        let Some(id) = descriptor.get_reference("CIDSet").filter(|_| is_composite) else { return Ok(out) };
        let Some(IndirectBody::Stream(stream)) = self.file().get(id)? else { return Ok(out) };
        let (bits, font) = (self.stream_data(&stream)?, FontProgram::read(self, reader)?);
        let is_listed = |cid: u16| bits.get(usize::from(cid / 8)).is_some_and(|b| b & (0x80 >> (cid % 8)) != 0);
        let exists =
            |cid: u16| matches!(font.select(&[], Some(cid.into())), crate::font_program::Selected::Glyph(g) if g != 0);
        if (1..=u16::MAX).any(|cid| exists(cid) && !is_listed(cid)) {
            out.push(format!("CIDSet of {label} shall contain all CIDs of the program"));
        }
        Ok(out)
    }
}

fn is_subset(name: &Object) -> bool {
    let name = name.as_name().map(Name::as_bytes).unwrap_or_default();
    name.get(6) == Some(&b'+') && name[..6].iter().all(u8::is_ascii_uppercase)
}

pub(crate) fn is_one_of(name: &Name, list: &[&str]) -> bool {
    list.iter().any(|known| *name == **known)
}

impl Rules<'_, '_> {
    fn get(&self, dict: &Dictionary, key: &str) -> Option<Object> {
        dict.get(key).and_then(|o| self.doc.file().resolve(o).ok()).filter(|o| *o != Object::Null)
    }

    fn intent(&mut self, place: &str, value: Option<&Object>) {
        // PDF/A-4 leaves unknown ones to ISO 32000-2, 8.6.5.8.
        if self.level.is_old() && value.and_then(Object::as_name).is_some_and(|n| !is_one_of(n, &INTENTS)) {
            self.found.at(GRAPHICS, place, "the rendering intent is not one of the four standard ones");
        }
    }

    fn halftone(&mut self, place: &str, halftone: &Object, colorant: Option<&Name>) {
        let dict = match halftone {
            Object::Dictionary(d) => d.clone(),
            Object::Reference(id) => self.doc.file().get_dictionary(*id).unwrap_or_default(),
            _ => return,
        };
        let kind = self.get(&dict, "HalftoneType").and_then(|o| o.as_integer());
        if !matches!(kind, Some(1 | 5)) {
            self.found.at(GRAPHICS, place, "halftones shall have the type 1 or 5");
        }
        if dict.contains_key("HalftoneName") {
            self.found.at(GRAPHICS, place, "halftones shall not have a HalftoneName");
        }
        // Process colours shall not have a transfer function, others shall.
        let is_process = colorant.is_none_or(|n| is_one_of(n, &["Cyan", "Magenta", "Yellow", "Black"]));
        if colorant.is_none_or(|n| *n != "Default") && is_process == dict.contains_key("TransferFunction") {
            self.found.at(GRAPHICS, place, "a halftone has a TransferFunction where it is not required, or lacks it");
        }
        if kind == Some(5) && colorant.is_none() {
            for (key, part) in dict.iter() {
                if !is_one_of(key, &["Type", "HalftoneType", "HalftoneName"]) {
                    self.halftone(place, part, Some(key));
                }
            }
        }
    }

    /// A colour space and those that it is based on.
    fn parts(&mut self, place: &str, space: &ColorSpace, blending: Option<&ColorSpace>) {
        match space {
            ColorSpace::IccBased(profile) if !self.level.is_old() && profile_devices(space) == CMYK => {
                let is_target = self.target.as_ref().is_some_and(|(_, data)| *data == profile.data());
                let is_blending = matches!(blending, Some(ColorSpace::IccBased(p)) if p.data() == profile.data());
                if is_target || is_blending {
                    let what = "an ICCBased space has the CMYK profile of the output intent or of the group";
                    self.found.at(COLOR, place, what);
                }
            }
            ColorSpace::Indexed { base, .. } => self.parts(place, base, blending),
            ColorSpace::Pattern(Some(base)) => self.parts(place, base, blending),
            ColorSpace::Separation { name, alternate, .. } => {
                self.colorant(place, name);
                self.parts(place, alternate, blending);
            }
            ColorSpace::DeviceN(inks) => {
                let attributes = inks.attributes.as_ref();
                for name in &inks.names {
                    self.colorant(place, name);
                    let is_listed = attributes.is_some_and(|a| {
                        let of = |c: &ColorSpace| matches!(c, ColorSpace::Separation { name: n, .. } if n == name);
                        a.colorants.iter().any(of) || a.process.as_ref().is_some_and(|(_, names)| names.contains(name))
                    });
                    if !is_listed && !is_one_of(name, &["Cyan", "Magenta", "Yellow", "Black", "None"]) {
                        let what = format!("the spot colour {name:?} of a DeviceN space is not in its Colorants");
                        self.found.at(COLOR, place, what);
                    }
                }
                if self.level.is_old() && inks.names.len() > 32 {
                    self.found.at(LIMITS, place, "a DeviceN space has more than 32 colourants");
                }
                self.parts(place, &inks.alternate, blending);
            }
            _ => {}
        }
    }

    fn colorant(&mut self, place: &str, name: &Name) {
        if std::str::from_utf8(name.as_bytes()).is_err() {
            self.found.at(COLOR, place, "the names of colourants shall be valid UTF-8");
        }
    }

    fn jpeg2000(&mut self, place: &str, id: ObjectId, dict: &Dictionary) {
        let Ok(Some(IndirectBody::Stream(stream))) = self.doc.file().get(id) else { return };
        let Ok(Some(data)) = self.doc.jpeg2000_data(&stream) else { return };
        for what in jpeg2000_faults(&data, dict.contains_key("ColorSpace")) {
            self.found.at(IMAGES, place, what);
        }
    }
}

/// The boxes in a part of a JPEG 2000 file (T.800 I.4).
fn boxes(mut data: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    while let Some((head, rest)) = data.split_at_checked(8) {
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let (skip, length) = match length {
            0 => (0, rest.len()),
            1 => {
                let Some(long) = rest.first_chunk::<8>() else { break };
                (8, usize::try_from(u64::from_be_bytes(*long)).unwrap_or(usize::MAX).saturating_sub(8))
            }
            length => (0, length.saturating_sub(8)),
        };
        let Some(content) = rest.get(skip..length) else { break };
        out.push((&head[4..], content));
        data = &rest[length..];
    }
    out
}

fn jpeg2000_faults(data: &[u8], has_space: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    let Ok(image) = telchar_filters::JpxImage::read(data) else { return out };
    let colors = image.colors();
    if !matches!(colors.len(), 1 | 3 | 4) {
        out.push("JPEG 2000 data shall have 1, 3 or 4 colour channels");
    }
    let header = boxes(data).into_iter().find(|(kind, _)| *kind == b"jp2h").map(|(_, content)| boxes(content));
    let header = header.unwrap_or_default();
    let is_mixed = colors.windows(2).any(|w| image.channels[w[0]].bits != image.channels[w[1]].bits);
    if is_mixed || header.iter().any(|(kind, _)| *kind == b"bpcc") {
        out.push("all channels of JPEG 2000 data shall have the same bit depth");
    }
    if has_space {
        return out;
    }
    let specifications: Vec<&[u8]> = header.iter().filter(|(kind, _)| *kind == b"colr").map(|(_, c)| *c).collect();
    let is_best = |c: &&&[u8]| c.get(2) == Some(&1);
    let best = match specifications.as_slice() {
        [only] => Some(*only),
        several if several.iter().filter(is_best).count() == 1 => several.iter().find(is_best).copied(),
        _ => None,
    };
    match best {
        None => out.push("one colour specification of JPEG 2000 data shall have the value 1 for APPROX"),
        Some(c) if !matches!(c.first(), Some(1..=3)) => {
            out.push("the method of the colour specification of JPEG 2000 data shall be 1, 2 or 3");
        }
        Some([1, _, _, 0, 0, 0, 19, ..]) => out.push("JPEG 2000 data shall not use the colour space CIEJab"),
        Some(_) => {}
    }
    out
}

impl Rules<'_, '_> {
    /// The device colours for which neither the output intent nor the group
    /// around stands.
    fn unfit(&self, devices: Devices, blending: Option<&ColorSpace>) -> Devices {
        let blending = blending.filter(|_| !self.level.is_old()).map_or(NONE, profile_devices);
        let allowed = self.target.as_ref().map_or(NONE, |(devices, _)| devices.and(GRAY));
        // The space of a group does not stand for gray.
        devices.without(allowed.and(blending.without(GRAY)))
    }
}

impl Visitor for Rules<'_, '_> {
    fn page(&mut self, number: usize, page: &PageInfo) {
        self.target.clone_from(&self.document);
        if !self.level.is_old()
            && let Some(own) = self.doc.pdfa_target(&page.dict, &format!("page {number}"), self.found)
        {
            self.target = Some(own);
        }
        let group = self.doc.resolved_dictionary(&page.dict, "Group").ok().flatten();
        self.can_blend = self.target.is_some() || group.is_some_and(|g| g.contains_key("CS"));
    }

    fn devices(&mut self, place: &str, devices: Devices, blending: Option<&ColorSpace>, what: &str) {
        for name in self.unfit(devices, blending).names() {
            self.painted.insert((place.to_owned(), name));
            let message = format!("{what} uses {name}, which does not fit the output intent");
            self.found.at(COLOR, place, message);
        }
    }

    fn group(&mut self, place: &str, devices: Devices, blending: Option<&ColorSpace>) {
        for name in self.unfit(devices, blending).names() {
            let message = format!("a transparency group blends in {name}, which does not fit the output intent");
            self.found.at(COLOR, place, message);
        }
    }

    fn chosen(&mut self, place: &str, devices: Devices, blending: Option<&ColorSpace>) {
        for name in self.unfit(devices, blending).names() {
            self.chosen.insert((place.to_owned(), name));
        }
    }

    fn space(&mut self, place: &str, space: &ColorSpace, blending: Option<&ColorSpace>) {
        self.parts(place, space, blending);
    }

    fn unreadable_space(&mut self, place: &str, message: &str) {
        self.found.at(COLOR, place, format!("a colour space cannot be read: {message}"));
    }

    fn different_spot(&mut self, name: &Name) {
        self.found.add(COLOR, format!("the spot colour {name:?} has different alternate colours"));
    }

    fn overprints_profile(&mut self, place: &str, what: &str) {
        let message = format!("{what} overprints in mode 1 with colours that have a CMYK profile");
        self.found.at(COLOR, place, message);
    }

    fn state(&mut self, place: &str, dict: &Dictionary) {
        let is_default = |o: &Object| o.as_name().is_some_and(|n| *n == "Default");
        if dict.contains_key("TR") || self.get(dict, "TR2").is_some_and(|o| !is_default(&o)) {
            self.found.at(GRAPHICS, place, "there shall be no transfer functions");
        }
        let key = if !self.level.is_old() { "HTO" } else { "HTP" };
        if dict.contains_key(key) {
            self.found.at(GRAPHICS, place, format!("a graphics state shall not have the entry {key}"));
        }
        if let Some(halftone) = dict.get("HT") {
            self.halftone(place, halftone, None);
        }
        self.intent(place, self.get(dict, "RI").as_ref());
        if let Some(mode) = self.get(dict, "BM") {
            let list = mode.as_array().unwrap_or(std::slice::from_ref(&mode));
            if !list.iter().all(|o| o.as_name().is_some_and(|n| is_one_of(n, &BLEND_MODES))) {
                self.found.at(GRAPHICS, place, "a blend mode is not one of ISO 32000");
            }
        }
    }

    fn text(&mut self, _: &str, id: Option<ObjectId>, font: &Dictionary, mode: i64, strings: &[Object]) {
        self.fonts.add(id, font, mode != 3, strings);
    }

    fn image(&mut self, place: &str, id: Option<ObjectId>, dict: &Dictionary) {
        if id.is_some_and(|id| !self.seen.insert(id)) {
            return;
        }
        for key in ["Alternates", "OPI"] {
            if dict.contains_key(key) {
                self.found.at(IMAGES, place, format!("images shall not have the entry {key}"));
            }
        }
        let either = |long: &str, short: &str| self.get(dict, long).or_else(|| self.get(dict, short));
        let is_true = |o: Option<Object>| o == Some(Object::Boolean(true));
        let (interpolate, is_mask) = (is_true(either("Interpolate", "I")), is_true(either("ImageMask", "IM")));
        let bits = either("BitsPerComponent", "BPC").and_then(|o| o.as_integer());
        if interpolate {
            self.found.at(IMAGES, place, "images shall not be interpolated");
        }
        if bits.is_some_and(|b| if is_mask { b != 1 } else { !matches!(b, 1 | 2 | 4 | 8 | 16) }) {
            self.found.at(IMAGES, place, "BitsPerComponent of an image is not valid");
        }
        self.intent(place, self.get(dict, "Intent").as_ref());
        if let Some(id) = id {
            self.jpeg2000(place, id, dict);
            for mask in ["SMask", "Mask"].iter().filter_map(|key| dict.get_reference(key)) {
                if let Ok(Some(dict)) = self.doc.file().stream_dictionary(mask) {
                    self.image(place, Some(mask), &dict);
                }
            }
        }
    }

    fn transparency(&mut self, place: &str) {
        if !self.can_blend {
            let what = "a page with transparency needs an output intent or a colour space for blending";
            self.found.at(TRANSPARENCY, place, what);
        }
    }

    fn operation(&mut self, place: &str, operation: &Operation, depth: usize) {
        match operation.operator.as_slice() {
            b"q" if self.level.is_old() && depth >= 28 => {
                self.found.at(LIMITS, place, "q is nested more than 28 times");
            }
            b"BDC" | b"DP" if !self.level.is_old() => {
                // Property lists in the resources are objects of the file.
                if let Some(Object::Dictionary(list)) = operation.operands.get(1)
                    && let Some(Object::String(text)) = list.get("ActualText")
                    && decode_text_string(text.as_bytes()).is_ok_and(|t| has_private_use(&t.text))
                {
                    self.found.at(TEXT, place, PRIVATE_USE);
                }
            }
            b"ri" => self.intent(place, operation.operands.first()),
            b"BI" => {
                let Some(image) = operation.inline_image() else { return };
                let filter = image.dict.get("Filter").or_else(|| image.dict.get("F"));
                let filters = filter.map(|f| f.as_array().unwrap_or(std::slice::from_ref(f))).unwrap_or_default();
                if filters.iter().any(|f| f.as_name().is_none_or(|n| !is_one_of(n, &INLINE_FILTERS))) {
                    self.found.at(IMAGES, place, "an inline image has a filter that is not permitted");
                }
            }
            _ => {}
        }
    }

    fn missing_resource(&mut self, place: &str, category: &str, name: &Name, is_inherited: bool) {
        let what = if is_inherited { "only in the resources around the content" } else { "not in the resources" };
        self.found.at(GRAPHICS, place, format!("{name:?} ({category}) is {what}"));
    }

    fn data(&mut self, place: &str, data: &[u8]) {
        crate::pdfa_syntax::check_content(data, place, self.level.is_old(), self.found);
    }

    fn unreadable(&mut self, place: &str, what: &str, message: &str) {
        self.found.at(GRAPHICS, place, format!("{what} cannot be read: {message}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_of_files() {
        let mut data = Vec::new();
        data.extend([0, 0, 0, 10]);
        data.extend(b"aaaa12");
        data.extend([0, 0, 0, 1]);
        data.extend(b"bbbb");
        data.extend([0, 0, 0, 0, 0, 0, 0, 17, b'3']);
        data.extend([0, 0, 0, 0]);
        data.extend(b"cccc45");
        let found = boxes(&data);
        assert_eq!(found, [(&b"aaaa"[..], &b"12"[..]), (b"bbbb", b"3"), (b"cccc", b"45")]);
        // Lengths beyond the data end the list.
        assert!(boxes(&[0, 0, 0, 99, b'a', b'a', b'a', b'a', 1]).is_empty());
    }

    #[test]
    fn names_of_subsets() {
        assert!(is_subset(&Object::name("ABCDEF+Font")));
        for name in ["Font", "ABCDEf+Font", "ABCDE+Font", "ABCDEFG+Font"] {
            assert!(!is_subset(&Object::name(name)), "{name}");
        }
    }
}
