//! What PDF/X-4 permits in the content of pages: colours, fonts and graphics
//! states (see [`crate::content_use`]).

use crate::color::ColorSpace;
use crate::content::Operation;
use crate::content_use::{CMYK, Devices, GRAY, RGB, Visitor};
use crate::field_font::FontReader;
use crate::font_check::{Uses, is_embedded};
use crate::icc::IccColorSpace;
use crate::reader::{Document, PageInfo};
use crate::tags::Push;
use telchar_syntax::{Dictionary, Name, Object, ObjectId};
use std::collections::BTreeSet;

const COLOR: &str = "PDF/X-4 colour";
const FONTS: &str = "PDF/X-4 fonts";
const STATES: &str = "PDF/X-4 graphics states";
const CONTENT: &str = "PDF/X-4 content";
const FORBIDDEN: &str = "PDF/X-4 forbidden features";

struct Rules<'w, 'd> {
    doc: &'w Document<'d>,
    /// `None` if the output intent is not known.
    allowed: Option<Devices>,
    fonts: Uses,
    /// Every message once; `true` if only the standard can decide.
    messages: BTreeSet<(bool, &'static str, String)>,
    found: Vec<(bool, &'static str, String)>,
}

impl Document<'_> {
    pub(crate) fn pdfx_content(
        &self,
        pages: &[PageInfo],
        device: Option<IccColorSpace>,
        push: &mut Push<'_>,
        ask: &mut Push<'_>,
    ) {
        let allowed = device.map(|d| match d {
            IccColorSpace::Gray => GRAY,
            IccColorSpace::Rgb => RGB,
            // Gray is printed with black ink.
            _ => CMYK.and(GRAY),
        });
        let (messages, found) = (BTreeSet::new(), Vec::new());
        let mut rules = Rules { doc: self, allowed, fonts: Uses::default(), messages, found };
        self.visit_content(pages, false, &mut rules);
        for (label, missing) in self.missing_glyphs(&rules.fonts) {
            rules.report(FONTS, format!("{missing} codes shown with {label} have no glyph (.notdef)"));
        }
        for (unsettled, clause, message) in rules.found {
            if unsettled { ask(clause, message) } else { push(clause, message) }
        }
    }
}

impl Rules<'_, '_> {
    fn add(&mut self, unsettled: bool, clause: &'static str, message: String) {
        let entry = (unsettled, clause, message);
        if self.messages.insert(entry.clone()) {
            self.found.push(entry);
        }
    }

    fn report(&mut self, clause: &'static str, message: String) {
        self.add(false, clause, message);
    }

    fn question(&mut self, clause: &'static str, message: String) {
        self.add(true, clause, message);
    }
}

impl Visitor for Rules<'_, '_> {
    fn devices(&mut self, place: &str, devices: Devices, _: Option<&ColorSpace>, what: &str) {
        let Some(allowed) = self.allowed else { return };
        for name in devices.without(allowed).names() {
            let message = format!("{place}: {what} uses {name}, which does not fit the output intent");
            self.report(COLOR, message);
        }
    }

    fn group(&mut self, place: &str, devices: Devices, _: Option<&ColorSpace>) {
        let Some(allowed) = self.allowed else { return };
        for name in devices.without(allowed).names() {
            let message = format!("{place}: a transparency group blends in {name}, unlike the output intent");
            self.question(COLOR, message);
        }
    }

    fn different_spot(&mut self, name: &Name) {
        self.report(COLOR, format!("the spot colour {name:?} has different alternate colours"));
    }

    fn overprints_profile(&mut self, place: &str, what: &str) {
        let message = format!("{place}: {what} overprints in mode 1 with colours that have a CMYK profile");
        self.question(COLOR, message);
    }

    fn state(&mut self, place: &str, dict: &Dictionary) {
        let get =
            |key: &str| dict.get(key).and_then(|o| self.doc.file().resolve(o).ok()).filter(|o| *o != Object::Null);
        let is_default = |o: &Object| o.as_name().is_some_and(|n| *n == "Default");
        let transfer = get("TR").is_some() || get("TR2").is_some_and(|o| !is_default(&o));
        let halftone = get("HT").is_some_and(|o| !is_default(&o));
        if transfer {
            self.report(STATES, format!("{place}: there shall be no transfer functions"));
        }
        if halftone {
            self.question(STATES, format!("{place}: a graphics state sets a halftone"));
        }
        // Newer than PDF 1.6, and different in print.
        for key in ["HTO", "UseBlackPtComp"] {
            if get(key).is_some_and(|o| !is_default(&o)) {
                self.question(STATES, format!("{place}: a graphics state has the entry {key} of PDF 2.0"));
            }
        }
    }

    fn text(&mut self, _: &str, id: Option<ObjectId>, dict: &Dictionary, mode: i64, strings: &[Object]) {
        self.fonts.add(id, dict, mode != 3, strings);
        if dict.get_name("Subtype").is_some_and(|s| *s == "Type3") {
            return;
        }
        let reader = FontReader { file: self.doc.file(), dict };
        let is_composite = dict.get_name("Subtype").is_some_and(|s| *s == "Type0");
        let owner = if is_composite { reader.cid_font().unwrap_or_default() } else { dict.clone() };
        if reader.dictionary(&owner, "FontDescriptor").is_ok_and(|d| is_embedded(&d)) {
            return;
        }
        let name = dict.get_name("BaseFont").map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
        let name = name.unwrap_or_else(|| "without a name".into());
        if mode == 3 {
            self.question(FONTS, format!("the font {name}, used for invisible text, is not embedded"));
        } else {
            self.report(FONTS, format!("the font {name} shall be embedded"));
        }
    }

    fn operation(&mut self, place: &str, operation: &Operation, _: usize) {
        let Some(image) = operation.inline_image() else { return };
        let filter = image.dict.get("Filter").or_else(|| image.dict.get("F"));
        let filters = filter.map(|f| f.as_array().unwrap_or(std::slice::from_ref(f))).unwrap_or_default();
        if filters.iter().filter_map(Object::as_name).any(|n| *n == "LZW" || *n == "LZWDecode") {
            self.report(FORBIDDEN, format!("{place}: an inline image uses the filter LZWDecode"));
        }
    }

    fn unreadable(&mut self, place: &str, what: &str, message: &str) {
        self.report(CONTENT, format!("{place}: {what} cannot be read: {message}"));
    }
}
