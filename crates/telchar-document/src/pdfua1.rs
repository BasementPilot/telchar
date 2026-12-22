//! The rules of PDF/UA-1 that a program can check (ADR 0046). They come from
//! the validation profile of veraPDF; see [`crate::pdfua`].

use crate::annotation_writer::flags;
use crate::content_use::Visitor;
use crate::font_check::{FontRules, UnicodeRule, Uses};
use crate::form_reader::text_of;
use crate::geometry::Rect;
use crate::language::{MultiLanguageText, is_language_identifier};
use crate::navigation::read_tree;
use crate::pdfa::{Findings, MAX_NESTING, each_dictionary};
use crate::reader::{Document, PageInfo};
use crate::standard::{NAMESPACE_PDF_1_7, StandardType as T};
use crate::tags::{StructureTree, describe};
use crate::xml::{Token, XmlReader};
use crate::xmp::{XmpValue, namespace};
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::Diagnostic;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, Result};

const IDENTIFICATION: &str = "PDF/UA-1 identification";
const DOCUMENT: &str = "PDF/UA-1 document";
pub(crate) const CONTENT: &str = "PDF/UA-1 content";
pub(crate) const STRUCTURE: &str = "PDF/UA-1 structure";
pub(crate) const TABLES: &str = "PDF/UA-1 tables";
pub(crate) const HEADINGS: &str = "PDF/UA-1 headings";
pub(crate) const DESCRIPTIONS: &str = "PDF/UA-1 descriptions";
pub(crate) const LANGUAGE: &str = "PDF/UA-1 language";
const ANNOTATIONS: &str = "PDF/UA-1 annotations";
const FONTS: &str = "PDF/UA-1 fonts";
const LAYERS: &str = "PDF/UA-1 layers";
const FILES: &str = "PDF/UA-1 embedded files";
const FORMS: &str = "PDF/UA-1 forms";
const ENCRYPTION: &str = "PDF/UA-1 encryption";
const MEDIA: &str = "PDF/UA-1 media";

/// The bit of `P` for programs that help people to read (bit 10). In PDF 2.0
/// it is always set.
const ACCESSIBILITY: i64 = 1 << 9;

/// Fonts and form XObjects that the content uses.
#[derive(Default)]
struct Used {
    fonts: Uses,
    has_reference: BTreeSet<ObjectId>,
}

impl Visitor for Used {
    fn text(&mut self, _: &str, id: Option<ObjectId>, font: &Dictionary, mode: i64, strings: &[Object]) {
        self.fonts.add(id, font, mode != 3, strings);
    }

    fn form(&mut self, _: &str, id: ObjectId, dict: &Dictionary) {
        if dict.contains_key("Ref") {
            self.has_reference.insert(id);
        }
    }
}

impl Document<'_> {
    /// Checks what a program can find out about PDF/UA-1 (see the
    /// [module](crate::pdfua)). The rules of [`Document::check`] are not
    /// among them, as they are those of PDF 2.0.
    #[must_use]
    pub fn check_pdfua1(&self) -> Vec<Diagnostic> {
        let mut found = Findings::default();
        for message in self.pdfua_identification(&[("part", "1")]) {
            found.add(IDENTIFICATION, message);
        }
        let has_language = self.pdfua1_document(&mut found);
        self.pdfua1_layers(&mut found);
        self.pdfua1_objects(&mut found);
        self.pdfua1_xfa(&mut found);
        let pages = match self.pages() {
            Ok(pages) => pages,
            Err(e) => {
                found.add(DOCUMENT, format!("the pages cannot be read: {}", e.message));
                return found.list;
            }
        };
        let tree = match self.structure() {
            Ok(Some(tree)) => Some(self.with_types_of_pdf_1_7(tree, &mut found)),
            Ok(None) => {
                found.add(STRUCTURE, "the document has no structure tree".into());
                None
            }
            Err(e) => {
                found.add(STRUCTURE, format!("the structure tree cannot be read: {}", e.message));
                None
            }
        };
        if let Some(tree) = &tree {
            crate::pdfua1_structure::check(tree, &mut found);
            if !has_language {
                unknown_languages(tree, &mut found);
            }
        }
        self.pdfua1_content(tree.as_ref(), &pages, has_language, &mut found);
        if let Err(e) = self.pdfua1_annotations(tree.as_ref(), &pages, has_language, &mut found) {
            found.add(ANNOTATIONS, format!("the annotations cannot be examined: {}", e.message));
        }
        self.pdfua1_resources(&pages, &mut found);
        found.list
    }

    /// Header, catalog and metadata. Returns whether the catalog states a
    /// language.
    fn pdfua1_document(&self, found: &mut Findings) -> bool {
        let version = self.file().header_version();
        if version.major != 1 || version.minor > 7 {
            found.add(DOCUMENT, format!("PDF/UA-1 is for PDF 1.0 to 1.7, this file has {version}"));
        }
        let entry = |dict: &str, key: &str| {
            let dict = self.resolved_dictionary(self.catalog(), dict).ok().flatten()?;
            self.pdfa_entry(&dict, key)
        };
        if entry("MarkInfo", "Marked") != Some(Object::Boolean(true)) {
            found.add(DOCUMENT, "MarkInfo of the catalog shall have Marked true".into());
        }
        if entry("MarkInfo", "Suspects") == Some(Object::Boolean(true)) {
            found.add(DOCUMENT, "Suspects shall not be true: the tags would not be reliable".into());
        }
        if entry("ViewerPreferences", "DisplayDocTitle") != Some(Object::Boolean(true)) {
            found.add(DOCUMENT, "ViewerPreferences shall have DisplayDocTitle true".into());
        }
        if let Some(encryption) = self.file().trailer().get("Encrypt")
            && let Ok(Object::Dictionary(encryption)) = self.file().resolve(encryption)
            && encryption.get_integer("P").is_none_or(|p| p & ACCESSIBILITY == 0)
        {
            found.add(ENCRYPTION, "the permissions shall allow access for accessibility (bit 10 of P)".into());
        }
        let language = match self.pdfa_entry(self.catalog(), "Lang") {
            Some(Object::String(text)) => Some(telchar_syntax::read_text_string(text.as_bytes())),
            _ => None,
        };
        if let Some(language) = language.as_ref().filter(|l| !is_language(l)) {
            found.add(LANGUAGE, format!("Lang of the catalog is {language:?}, which is no language identifier"));
        }
        if let Ok(Some(xmp)) = self.xmp() {
            if xmp.get(namespace::DC, "title").is_none() {
                found.add(DOCUMENT, "the metadata shall have a title (dc:title)".into());
            }
            if language.is_none() && xmp.properties.iter().any(|p| has_default_language(&p.value)) {
                found.add(LANGUAGE, "the language of the metadata is unknown: the catalog has no Lang".into());
            }
        }
        if language.is_none() && self.outline().is_ok_and(|entries| !entries.is_empty()) {
            found.add(LANGUAGE, "the language of the outline is unknown: the catalog has no Lang".into());
        }
        language.is_some()
    }

    /// Whether an entry is a text that is not empty.
    fn has_text(&self, dict: &Dictionary, key: &str) -> bool {
        match self.pdfa_entry(dict, key) {
            Some(Object::String(s)) => !telchar_syntax::read_text_string(s.as_bytes()).is_empty(),
            _ => false,
        }
    }

    fn pdfua1_layers(&self, found: &mut Findings) {
        let Ok(Some(properties)) = self.resolved_dictionary(self.catalog(), "OCProperties") else { return };
        let others = self.pdfa_entry(&properties, "Configs");
        let others = others.as_ref().and_then(Object::as_array).unwrap_or_default();
        for configuration in properties.get("D").into_iter().chain(others) {
            let Ok(Object::Dictionary(configuration)) = self.file().resolve(configuration) else { continue };
            if !self.has_text(&configuration, "Name") {
                found.add(LAYERS, "every configuration of layers shall have a Name".into());
            }
            if configuration.contains_key("AS") {
                found.add(LAYERS, "configurations of layers shall not change states automatically (AS)".into());
            }
        }
    }

    /// Embedded files and media clips, wherever they are.
    fn pdfua1_objects(&self, found: &mut Findings) {
        for id in self.file().object_ids() {
            let Ok(Some(body)) = self.file().get(id) else { continue };
            let mut visit = |dict: &Dictionary, _: bool| {
                if dict.contains_key("EF") && !(self.has_text(dict, "F") && self.has_text(dict, "UF")) {
                    let what = "the specification of an embedded file shall have the entries F and UF";
                    found.add(FILES, format!("object {id}: {what}"));
                }
                if dict.get_name("S").is_some_and(|s| *s == "MCD") {
                    if !dict.contains_key("CT") {
                        found.add(MEDIA, format!("object {id}: a media clip shall have the type of its data (CT)"));
                    }
                    if !self.has_alternatives(dict) {
                        let what = "a media clip shall have descriptions, each with its language (Alt)";
                        found.add(MEDIA, format!("object {id}: {what}"));
                    }
                }
            };
            match &body {
                IndirectBody::Object(object) => each_dictionary(object, true, MAX_NESTING, &mut visit),
                IndirectBody::Stream(stream) => {
                    for (_, value) in stream.dict.iter() {
                        each_dictionary(value, false, MAX_NESTING, &mut visit);
                    }
                }
            }
        }
    }

    fn has_alternatives(&self, clip: &Dictionary) -> bool {
        let Some(Object::Array(items)) = self.pdfa_entry(clip, "Alt") else { return false };
        let Ok(items) = items.iter().map(|o| self.file().resolve(o)).collect::<Result<Vec<_>>>() else { return false };
        let texts = MultiLanguageText::from_object(&Object::Array(items));
        texts.is_ok_and(|t| !t.entries.is_empty() && t.entries.iter().all(|(_, text)| !text.is_empty()))
    }

    /// XFA forms whose pages only an XFA program can make.
    fn pdfua1_xfa(&self, found: &mut Findings) {
        let Ok(Some(form)) = crate::fields::form(self.file(), self.catalog()) else { return };
        let Some(xfa) = form.get("XFA") else { return };
        let parts = match self.file().resolve(xfa) {
            Ok(Object::Array(parts)) => parts,
            _ => vec![xfa.clone()],
        };
        // The packets are one XML document in several streams.
        let mut data = Vec::new();
        for id in parts.iter().filter_map(Object::as_reference) {
            if let Ok(Some(IndirectBody::Stream(stream))) = self.file().get(id)
                && let Ok(part) = self.stream_data(&stream)
            {
                data.extend(part);
            }
        }
        let text = String::from_utf8_lossy(&data);
        let mut reader = XmlReader::new(&text, "XFA form", "12.7.8");
        let mut is_inside = false;
        while let Ok(Some(token)) = reader.next() {
            match token {
                Token::Start(name, _) => is_inside = name == "dynamicRender",
                Token::End => is_inside = false,
                Token::Text(text) if is_inside && text.trim() == "required" => {
                    found.add(FORMS, "dynamic XFA forms shall not be used".into());
                    return;
                }
                Token::Text(_) => {}
            }
        }
    }

    /// Gives the elements the standard types of PDF 1.7, which knows neither
    /// namespaces nor the types that are new in PDF 2.0.
    fn with_types_of_pdf_1_7(&self, mut tree: StructureTree, found: &mut Findings) -> StructureTree {
        let map = self.resolved_dictionary(&tree.dict, "RoleMap").ok().flatten().unwrap_or_default();
        let standard = |name: &str| T::from_name(name, NAMESPACE_PDF_1_7);
        for problem in &tree.problems {
            found.add(STRUCTURE, problem.clone());
        }
        let ids: Vec<Option<ObjectId>> = tree.elements.iter().map(|e| e.id).collect();
        // Where the role map leads from a name, and whether in a circle.
        let mut known: BTreeMap<String, (String, bool)> = BTreeMap::new();
        for element in &mut tree.elements {
            let parent = element.parent.map_or(Some(tree.root), |p| ids[p]);
            if element.stored_parent != parent {
                found.add(STRUCTURE, format!("P of {} shall refer to its parent", describe(element)));
            }
            let mut name = element.name.clone();
            let mut seen = BTreeSet::new();
            let mut is_circular = false;
            while let Some(Object::Name(next)) = self.pdfa_entry(&map, &name) {
                if let Some((end, circular)) = known.get(&name) {
                    (name, is_circular) = (end.clone(), *circular);
                    break;
                }
                if !seen.insert(name.clone()) {
                    is_circular = true;
                    break;
                }
                name = String::from_utf8_lossy(next.as_bytes()).into_owned();
            }
            known.extend(seen.into_iter().map(|passed| (passed, (name.clone(), is_circular))));
            if is_circular {
                found.add(STRUCTURE, format!("the role map leads from {} in a circle", element.name));
            } else if standard(&element.name).is_some() && name != element.name {
                found.add(STRUCTURE, format!("{} is a standard type and shall not be in the role map", element.name));
            }
            element.standard = standard(&element.name).or_else(|| standard(&name));
            if element.standard.is_none() {
                let message = format!("the type of {} is neither standard nor in the role map", describe(element));
                found.add(STRUCTURE, message);
            }
            if let Some(language) = element.language.as_ref().filter(|l| !is_language(l)) {
                let what = format!("Lang of {} is {language:?}", describe(element));
                found.add(LANGUAGE, format!("{what}, which is no language identifier"));
            }
        }
        tree
    }

    fn pdfua1_annotations(
        &self,
        tree: Option<&StructureTree>,
        pages: &[PageInfo],
        has_language: bool,
        found: &mut Findings,
    ) -> Result<()> {
        // The elements that annotations belong to, by the key StructParent.
        let mut owners = BTreeMap::new();
        if let Some(tree) = tree {
            let by_id: BTreeMap<ObjectId, usize> =
                tree.elements.iter().enumerate().filter_map(|(i, e)| Some((e.id?, i))).collect();
            let parents = tree.dict.get("ParentTree").map(|t| read_tree(self.file(), t, true)).transpose()?;
            for (key, value) in parents.unwrap_or_default() {
                if let (Object::Integer(key), Some(index)) = (key, value.as_reference().and_then(|r| by_id.get(&r))) {
                    owners.insert(key, *index);
                }
            }
        }
        let fields = self.form_fields().unwrap_or_default();
        let mut descriptions: BTreeMap<ObjectId, String> = BTreeMap::new();
        for field in &fields {
            if let Some(text) = field.dict.get("TU").and_then(|o| text_of(self.file(), o).ok().flatten()) {
                descriptions.extend(field.widgets.iter().map(|widget| (*widget, text.clone())));
            }
        }
        for (index, page) in pages.iter().enumerate() {
            let annotations = self.pdfa_entry(&page.dict, "Annots");
            let annotations = annotations.as_ref().and_then(Object::as_array).unwrap_or_default();
            if !annotations.is_empty() && !page.dict.get_name("Tabs").is_some_and(|t| *t == "S") {
                found.at(ANNOTATIONS, &format!("page {}", index + 1), "a page with annotations shall have Tabs S");
            }
            for annotation in annotations {
                let Ok(Object::Dictionary(dict)) = self.file().resolve(annotation) else { continue };
                let place = match annotation.as_reference() {
                    Some(id) => format!("annotation {id}"),
                    None => format!("an annotation of page {}", index + 1),
                };
                let field = annotation.as_reference().and_then(|id| descriptions.get(&id));
                if !has_language && !dict.contains_key("Lang") {
                    if dict.contains_key("Contents") {
                        found.at(LANGUAGE, &place, "the language of Contents is unknown");
                    }
                    if field.is_some() {
                        found.at(LANGUAGE, &place, "the language of the name of the field (TU) is unknown");
                    }
                }
                if dict.get_integer("F").unwrap_or(0) & flags::HIDDEN != 0 || self.is_outside(&dict, page) {
                    continue;
                }
                let owner = dict.get_integer("StructParent").and_then(|key| owners.get(&key).copied());
                let owner = owner.zip(tree).map(|(i, tree)| &tree.elements[i]);
                let within = |t: T| owner.is_some_and(|e| e.standard == Some(t));
                let has_contents = self.has_text(&dict, "Contents");
                let is_described = owner.and_then(|e| e.alt.as_ref()).is_some_and(|a| !a.is_empty());
                match dict.get_name("Subtype").map(Name::as_bytes).unwrap_or_default() {
                    b"Widget" => {
                        if !within(T::Form) {
                            found.at(ANNOTATIONS, &place, "a widget annotation shall be in a Form element");
                        }
                        if !is_described && field.is_none_or(String::is_empty) {
                            let what = "the field shall have a name for users (TU), or its element an Alt";
                            found.at(DESCRIPTIONS, &place, what);
                        }
                        continue;
                    }
                    b"Link" => {
                        if !within(T::Link) {
                            found.at(ANNOTATIONS, &place, "a link shall be in a Link element");
                        }
                        if !has_contents {
                            found.at(DESCRIPTIONS, &place, "a link shall have a description in Contents");
                        }
                        continue;
                    }
                    b"PrinterMark" if owner.is_some() => {
                        found.at(ANNOTATIONS, &place, "a printer's mark shall not be in the structure");
                    }
                    b"PrinterMark" => {}
                    b"TrapNet" => found.at(ANNOTATIONS, &place, "there shall be no trap networks"),
                    _ if !within(T::Annot) => {
                        found.at(ANNOTATIONS, &place, "an annotation shall be in an Annot element");
                    }
                    _ => {}
                }
                if !has_contents && !is_described {
                    found.at(DESCRIPTIONS, &place, "an annotation shall have Contents, or its element an Alt");
                }
            }
        }
        Ok(())
    }

    /// Whether nothing of an annotation is in the crop box.
    fn is_outside(&self, annotation: &Dictionary, page: &PageInfo) -> bool {
        let Some(rect) = self.pdfa_entry(annotation, "Rect").and_then(|o| Rect::from_object(&o).ok()) else {
            return false;
        };
        let area = page.crop_box;
        rect.urx <= area.llx || rect.llx >= area.urx || rect.ury <= area.lly || rect.lly >= area.ury
    }

    fn pdfua1_resources(&self, pages: &[PageInfo], found: &mut Findings) {
        let mut used = Used::default();
        self.visit_content(pages, true, &mut used);
        for id in used.has_reference {
            found.add(CONTENT, format!("the form {id} shall not be a reference XObject"));
        }
        let rules =
            FontRules { is_smaller_supplement: true, permits_other_subtables: true, unicode: UnicodeRule::Complete };
        let mut result = self.check_fonts(&used.fonts, rules, &mut |_, message| found.add(FONTS, message));
        for font in &used.fonts.list {
            match self.incomplete_glyph_lists(font) {
                Ok(messages) => messages.into_iter().for_each(|message| found.add(FONTS, message)),
                Err(e) => result = Err(e),
            }
        }
        if let Err(e) = result {
            found.add(FONTS, format!("the fonts cannot be examined: {}", e.message));
        }
    }
}

/// Whether a text names a language. An empty one, for an unknown language, is
/// not enough here.
pub(crate) fn is_language(text: &str) -> bool {
    !text.is_empty() && is_language_identifier(text)
}

/// Whether a text of the metadata is in the language of the document.
fn has_default_language(value: &XmpValue) -> bool {
    value.items().iter().any(|item| item.language() == Some("x-default"))
}

/// Whether each element or one that it is in has a language.
pub(crate) fn known_languages(tree: &StructureTree) -> Vec<bool> {
    let mut known: Vec<bool> = Vec::with_capacity(tree.elements.len());
    for element in &tree.elements {
        // Parents are before their children.
        let inherited = element.parent.is_some_and(|p| known.get(p) == Some(&true));
        known.push(inherited || element.language.is_some());
    }
    known
}

/// Texts of elements whose language nothing states.
fn unknown_languages(tree: &StructureTree, found: &mut Findings) {
    for (element, is_known) in tree.elements.iter().zip(known_languages(tree)) {
        let texts = [("ActualText", &element.actual_text), ("Alt", &element.alt), ("E", &element.expansion)];
        for (key, _) in texts.iter().filter(|(_, text)| text.is_some() && !is_known) {
            found.add(LANGUAGE, format!("the language of {key} of {} is unknown", describe(element)));
        }
    }
}
