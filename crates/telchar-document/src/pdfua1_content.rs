//! The rules of PDF/UA-1 for page content: what is tagged, what is an
//! artifact, and in which language it is (see [`crate::pdfua`]).

use crate::content::parse_content;
use crate::form_reader::text_of;
use crate::pdfa::Findings;
use crate::pdfua1::{CONTENT, LANGUAGE, is_language, known_languages};
use crate::reader::{Document, PageInfo};
use crate::tags::{StructureKid, StructureTree};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, Result};

/// What a part of the content is within.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Around {
    /// In a content item that belongs to a structure element.
    is_tagged: bool,
    is_artifact: bool,
    /// Whether its language is known without that of the document.
    has_language: bool,
}

/// What was found in the content of a page.
#[derive(Default)]
struct Faults {
    unmarked: usize,
    artifact_in_tagged: usize,
    tagged_in_artifact: usize,
    has_text_without_language: bool,
    has_replacement_without_language: bool,
    languages: BTreeSet<String>,
}

/// The element of each content item: page, form XObject and identifier.
type Items = BTreeMap<(ObjectId, Option<ObjectId>, i64), usize>;

impl Document<'_> {
    /// Checks the content of the pages. `has_language` tells whether the
    /// catalog states one.
    pub(crate) fn pdfua1_content(
        &self,
        tree: Option<&StructureTree>,
        pages: &[PageInfo],
        has_language: bool,
        found: &mut Findings,
    ) {
        let mut items = Items::new();
        for (i, element) in tree.iter().flat_map(|tree| tree.elements.iter().enumerate()) {
            for kid in &element.kids {
                if let StructureKid::Content { page, stream, mcid, .. } = kid {
                    items.insert((*page, *stream, *mcid), i);
                }
            }
        }
        if let Some(tree) = tree {
            self.check_forms_with_items(tree, pages, &mut |_, message| found.add(CONTENT, message));
        }
        let known = tree.map(known_languages).unwrap_or_default();
        for (index, page) in pages.iter().enumerate() {
            let mut walk = Walk {
                doc: self,
                page: page.id,
                items: &items,
                known: &known,
                faults: Faults::default(),
                seen: BTreeSet::new(),
                pending: Vec::new(),
            };
            let result = walk.page(page);
            let place = format!("page {}", index + 1);
            let faults = walk.faults;
            if let Err(e) = result {
                found.at(CONTENT, &place, format!("the content cannot be read: {}", e.message));
            }
            for (count, what) in [
                (faults.unmarked, "painting operators are neither tagged nor artifacts"),
                (faults.artifact_in_tagged, "artifacts are within tagged content"),
                (faults.tagged_in_artifact, "tagged content items are within artifacts"),
            ] {
                if count > 0 {
                    found.at(CONTENT, &place, format!("{count} {what}"));
                }
            }
            for language in &faults.languages {
                let what = format!("Lang of marked content is {language:?}, which is no language identifier");
                found.at(LANGUAGE, &place, what);
            }
            if !has_language && faults.has_text_without_language {
                found.at(LANGUAGE, &place, "the language of text is unknown");
            }
            if !has_language && faults.has_replacement_without_language {
                found.at(LANGUAGE, &place, "the language of a replacement text of marked content is unknown");
            }
        }
    }
}

/// A form XObject that is painted.
struct Pending {
    form: ObjectId,
    around: Around,
    resources: Rc<Dictionary>,
}

/// Goes through the content of a page.
struct Walk<'w, 'd> {
    doc: &'w Document<'d>,
    page: ObjectId,
    items: &'w Items,
    /// Whether the language of each element is known.
    known: &'w [bool],
    faults: Faults,
    seen: BTreeSet<(ObjectId, Around)>,
    pending: Vec<Pending>,
}

impl Walk<'_, '_> {
    fn page(&mut self, page: &PageInfo) -> Result<()> {
        let data = self.doc.page_content(page)?;
        self.content(None, &data, &Rc::new(page.resources.clone()), Around::default())?;
        while let Some(next) = self.pending.pop() {
            if !self.seen.insert((next.form, next.around)) {
                continue;
            }
            let Some(IndirectBody::Stream(stream)) = self.doc.file().get(next.form)? else { continue };
            let own = self.doc.resolved_dictionary(&stream.dict, "Resources")?.map(Rc::new);
            let data = self.doc.stream_data(&stream)?;
            self.content(Some(next.form), &data, &own.unwrap_or(next.resources), next.around)?;
        }
        Ok(())
    }

    fn content(
        &mut self,
        stream: Option<ObjectId>,
        data: &[u8],
        resources: &Rc<Dictionary>,
        outside: Around,
    ) -> Result<()> {
        let doc = self.doc;
        let resource = |category: &str, name: &Name| {
            doc.resolved_dictionary(resources, category).ok()??.get_bytes(name.as_bytes()).cloned()
        };
        // The innermost marked content is last.
        let mut open: Vec<Around> = Vec::new();
        for op in parse_content(data)? {
            let around = open.last().copied().unwrap_or(outside);
            let name = op.operands.first().and_then(Object::as_name);
            match op.operator.as_slice() {
                b"BMC" | b"BDC" => {
                    let properties = match op.operands.get(1) {
                        Some(Object::Dictionary(d)) => Some(d.clone()),
                        Some(Object::Name(n)) => resource("Properties", n)
                            .and_then(|o| doc.file().resolve(&o).ok())
                            .and_then(|o| o.as_dictionary().cloned()),
                        _ => None,
                    };
                    open.push(self.mark(name, &properties.unwrap_or_default(), stream, around));
                }
                b"EMC" => {
                    open.pop();
                }
                b"Do" => {
                    let object = name.and_then(|n| resource("XObject", n));
                    let is_form = |id: &ObjectId| {
                        let dict = doc.file().stream_dictionary(*id).ok().flatten();
                        dict.is_some_and(|d| d.get_name("Subtype").is_some_and(|s| *s == "Form"))
                    };
                    match object.as_ref().and_then(Object::as_reference).filter(is_form) {
                        Some(form) => self.pending.push(Pending { form, around, resources: resources.clone() }),
                        None => self.painted(around),
                    }
                }
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"sh" | b"BI" => self.painted(around),
                b"Tj" | b"TJ" | b"'" | b"\"" => {
                    self.painted(around);
                    self.faults.has_text_without_language |= !around.has_language;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn painted(&mut self, around: Around) {
        self.faults.unmarked += usize::from(!around.is_tagged && !around.is_artifact);
    }

    /// Begins marked content and returns what is within it.
    fn mark(
        &mut self,
        tag: Option<&Name>,
        properties: &Dictionary,
        stream: Option<ObjectId>,
        around: Around,
    ) -> Around {
        let is = |name: &str| tag.is_some_and(|t| *t == *name);
        let mcid = properties.get_integer("MCID");
        let element = mcid.and_then(|mcid| self.items.get(&(self.page, stream, mcid))).copied();
        let mut within = around;
        if let Some(language) = properties.get("Lang") {
            within.has_language = true;
            let language = text_of(self.doc.file(), language).ok().flatten().unwrap_or_default();
            if !is_language(&language) {
                self.faults.languages.insert(language);
            }
        }
        if let Some(element) = element {
            within.is_tagged = true;
            within.has_language |= self.known.get(element) == Some(&true);
            self.faults.tagged_in_artifact += usize::from(around.is_artifact);
        }
        if is("Artifact") {
            within.is_artifact = true;
            self.faults.artifact_in_tagged += usize::from(within.is_tagged);
        }
        let has_replacement = ["ActualText", "Alt", "E"].iter().any(|key| properties.contains_key(key));
        self.faults.has_replacement_without_language |= is("Span") && has_replacement && !within.has_language;
        within
    }
}
