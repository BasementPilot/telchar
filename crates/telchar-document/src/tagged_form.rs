//! Content items (ISO 32000-2 14.7.5.2) and property lists (14.6.2) in pages
//! and form XObjects, and where a form XObject with content items is painted.

use crate::attachment::FileId;
use crate::builder::{DocumentBuilder, ResourceKind, Resources};
use crate::content::{ContentBuilder, MarkKind, parse_content};
use crate::decode::decode_stream;
use crate::graphics::FormBuilder;
use crate::standard::StandardType;
use crate::structure::{ElementId, PageTags, err};
use crate::tags::{ContentScan, Surroundings};
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, Result};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn begin_tag(
    doc: &mut DocumentBuilder,
    content: &mut ContentBuilder,
    tags: &mut PageTags,
    element: ElementId,
) -> Result<()> {
    if content.inside(MarkKind::Structure) {
        return Err(err("structure content items shall not be nested (14.7.5.1.1)"));
    }
    if content.inside(MarkKind::Artifact) {
        return Err(err("real content shall not be part of an artifact (14.8.2.2)"));
    }
    if content.in_path() {
        return Err(err("marked content is not allowed inside a path object (14.6.1)"));
    }
    if content.in_text()
        && let Some(t @ (StandardType::Figure | StandardType::Formula)) = doc.structure.standard(element)?
    {
        return Err(err(format!("{} shall not appear between BT and ET (14.8.4.8)", t.name())));
    }
    // The tag should be the structure type (14.7.5.2).
    let tag = doc.structure.type_name(element)?;
    let mcid = doc.structure.attach_content(element, tags)?;
    content.open_mark(MarkKind::Structure, &tag, Some(&Dictionary::new().with("MCID", mcid)));
    Ok(())
}

pub(crate) fn end_tag(content: &mut ContentBuilder) {
    if content.marks.last().is_some_and(|m| m.kind == MarkKind::Structure) {
        content.close_mark();
    } else {
        content.fail("end_tag without matching begin_tag (14.6.1)");
    }
}

pub(crate) fn begin_properties(
    content: &mut ContentBuilder,
    resources: &mut Resources,
    tag: &Name,
    properties: Dictionary,
) -> Result<()> {
    if properties.contains_key("MCID") {
        return Err(err("MCID is assigned by begin_tag"));
    }
    if *tag == "OC" || *tag == "AF" {
        return Err(err("layers and associated files have functions of their own (8.11.3.2, 14.13.5)"));
    }
    let name = resources.add(ResourceKind::Properties, properties);
    content.begin_property_list(tag, &name);
    Ok(())
}

impl FormBuilder {
    /// Begins a content item of `element` inside of the form, like
    /// [`PageBuilder::begin_tag`](crate::PageBuilder::begin_tag).
    ///
    /// Such a form shall be painted once, by the content of a page or of
    /// another form, and not within a content item or an artifact (14.7.5.2).
    /// A form that is painted several times has no content items of its own;
    /// call `begin_tag` where it is painted instead.
    pub fn begin_tag(&mut self, doc: &mut DocumentBuilder, element: ElementId) -> Result<&mut Self> {
        begin_tag(doc, &mut self.content, &mut self.tags, element)?;
        Ok(self)
    }

    /// Ends the content item begun by [`FormBuilder::begin_tag`].
    pub fn end_tag(&mut self) -> &mut Self {
        end_tag(&mut self.content);
        self
    }

    /// Begins a marked-content sequence whose property list is a resource
    /// (14.6.2), so that it can refer to objects. Close it with
    /// [`ContentBuilder::end_marked_content`].
    pub fn begin_properties(&mut self, tag: &Name, properties: Dictionary) -> Result<&mut Self> {
        begin_properties(&mut self.content, &mut self.resources, tag, properties)?;
        Ok(self)
    }

    /// Begins content that files are associated with, like
    /// [`PageBuilder::begin_associated_files`](crate::PageBuilder::begin_associated_files).
    pub fn begin_associated_files(&mut self, doc: &DocumentBuilder, files: &[FileId]) -> Result<&mut Self> {
        let list = self.resources.add(ResourceKind::Properties, doc.file_associations(files)?);
        self.content.begin_property_list(&Name::from_static("AF"), &list);
        Ok(self)
    }

    /// Ends the content begun by [`FormBuilder::begin_associated_files`].
    pub fn end_associated_files(&mut self) -> &mut Self {
        self.content.end_marked_content();
        self
    }
}

/// A place where a form XObject is painted: the page or form, and what the
/// operator is within.
type Painted = (std::result::Result<usize, ObjectId>, Surroundings);

impl DocumentBuilder {
    /// The property list that associates files with parts of a content stream
    /// (14.13.5). Pages and forms have `begin_associated_files` for this; for
    /// tiling patterns and glyphs of Type 3 fonts, add it to the resources as
    /// [`ResourceKind::Properties`] and use
    /// [`ContentBuilder::begin_property_list`] with the tag `AF`.
    pub fn file_associations(&self, files: &[FileId]) -> Result<Object> {
        if files.is_empty() {
            return Err(err("no files to associate with the content (14.13.5)"));
        }
        self.associations(files)
    }

    /// The page on which each form XObject with content items is painted. An
    /// error if it is not painted exactly once, or within other marked
    /// content.
    pub(crate) fn tagged_form_pages(&self) -> Result<BTreeMap<ObjectId, usize>> {
        let mut pages = BTreeMap::new();
        if self.structure.forms().next().is_none() {
            return Ok(pages);
        }
        let mut painted: BTreeMap<ObjectId, Vec<Painted>> = BTreeMap::new();
        let mut pending: Vec<ObjectId> = Vec::new();
        for (index, dict) in self.page_dictionaries().enumerate() {
            if let Some(contents) = dict.get_reference("Contents") {
                for (form, within) in self.painted_forms(contents, dict.get("Resources"))? {
                    painted.entry(form).or_default().push((Ok(index), within));
                    pending.push(form);
                }
            }
        }
        let mut seen = BTreeSet::new();
        while let Some(form) = pending.pop() {
            if !seen.insert(form) {
                continue;
            }
            let Some(IndirectBody::Stream(stream)) = self.object(form) else { continue };
            for (inner, within) in self.painted_forms(form, stream.dict.get("Resources"))? {
                painted.entry(inner).or_default().push((Err(form), within));
                pending.push(inner);
            }
        }
        for form in self.structure.forms() {
            // All of the forms around it are painted once as well.
            let mut current = form;
            for _ in 0..=painted.len() {
                let page = match painted.get(&current).map(Vec::as_slice) {
                    Some([(Ok(page), Surroundings::None)]) => Some(*page),
                    Some([(Err(outer), Surroundings::None)]) => {
                        current = *outer;
                        continue;
                    }
                    Some([_]) => {
                        return Err(err("a form with content items of its own shall not be painted within a content \
                                        item or artifact (14.7.5.2)"));
                    }
                    Some(_) => {
                        return Err(err("a form with content items of its own can only be painted once (14.7.5.2)"));
                    }
                    None => None,
                };
                if let Some(page) = page {
                    pages.insert(form, page);
                }
                break;
            }
            if !pages.contains_key(&form) {
                return Err(err("a form with content items of its own shall be painted by the content of a page"));
            }
        }
        Ok(pages)
    }

    /// The form XObjects that a content stream paints.
    fn painted_forms(&self, stream: ObjectId, resources: Option<&Object>) -> Result<Vec<(ObjectId, Surroundings)>> {
        let Some(IndirectBody::Stream(stream)) = self.object(stream) else { return Ok(Vec::new()) };
        let dictionary = |o: &Object| -> Option<Dictionary> {
            match o {
                Object::Reference(id) => match self.object(*id)? {
                    IndirectBody::Object(o) => o.as_dictionary().cloned(),
                    IndirectBody::Stream(s) => Some(s.dict.clone()),
                },
                other => other.as_dictionary().cloned(),
            }
        };
        let resources = resources.and_then(dictionary).unwrap_or_default();
        let lookup = |category: &str, name: &Name| {
            let sub = resources.get(category).and_then(dictionary)?;
            let value = sub.get_bytes(name.as_bytes())?;
            Some((value.as_reference(), dictionary(value)?))
        };
        Ok(ContentScan::new(&parse_content(&decode_stream(stream)?)?, &lookup).forms)
    }
}
