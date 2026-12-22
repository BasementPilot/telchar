//! New pages in existing documents, made from named pages and templates
//! (ISO 32000-2 12.7.7), also those that form data ask for (12.7.8.3.3).
//!
//! The fields of a template are not part of the form (ADR 0030): only its
//! widgets lead to them. A page made from it gets copies of both, which are.

use crate::appearance::{DefaultAppearance, Shown};
use crate::button::page_form;
use crate::fdf::{Fdf, FdfField, define_copy};
use crate::fields::{FormField, form};
use crate::form::flags;
use crate::form_reader::{choice_options, inherited, rich_text};
use crate::form_writer::names_conflict;
use crate::reader::{Document, PageInfo};
use crate::signature::AllowedChanges;
use crate::structure::err;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use telchar_file::{Access, IncrementalUpdate, PdfFile};
use telchar_filters::flate_stream;
use telchar_syntax::{
    Dictionary, Error, IndirectBody, Name, Object, ObjectId, PdfString, Result, Stream, encode_text_string,
    read_text_string,
};

/// Upper bound on the depth of the field tree, against malicious files.
const MAX_DEPTH: usize = 64;

/// Attributes that fields inherit (12.7.4.1, Tables 226, 228, 232 and 234).
const INHERITED: [&str; 10] = ["FT", "Ff", "V", "DV", "DA", "Q", "DS", "RV", "MaxLen", "Opt"];

/// Entries of a field, not of its widget (Tables 226, 228, 232, 234, 235).
const FIELD_KEYS: [&str; 17] =
    ["FT", "Parent", "T", "TU", "TM", "Ff", "V", "DV", "DS", "RV", "MaxLen", "Opt", "TI", "I", "Lock", "SV", "Kids"];

/// The events of a field; a widget has others (Tables 197 and 199).
const FIELD_EVENTS: [&str; 4] = ["K", "F", "V", "C"];

/// Flags that fields of the same name may have independently (Table 227).
const COMMON_FLAGS: i64 = flags::READ_ONLY | flags::REQUIRED | flags::NO_EXPORT;

/// A named page or template for [`Document::insert_pages`].
#[derive(Clone, Copy)]
pub struct PageTemplate<'t> {
    name: &'t str,
    source: Option<&'t Document<'t>>,
    rename: bool,
    fields: Option<&'t [String]>,
}

impl std::fmt::Debug for PageTemplate<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageTemplate").field("name", &self.name).field("rename", &self.rename).finish_non_exhaustive()
    }
}

impl<'t> PageTemplate<'t> {
    /// A template or a named page of the document itself.
    #[must_use]
    pub fn new(name: &'t str) -> Self {
        Self { name, source: None, rename: true, fields: None }
    }

    /// Takes the template from another document.
    #[must_use]
    pub fn in_document(mut self, source: &'t Document<'t>) -> Self {
        self.source = Some(source);
        self
    }

    /// Whether fields get other names if the form has fields of their names
    /// already (`Rename`, Table 252), which is the default. Otherwise they
    /// become further widgets of those fields and show their values.
    #[must_use]
    pub fn rename(mut self, rename: bool) -> Self {
        self.rename = rename;
        self
    }

    /// Takes over only these root fields, the first parts of the fully
    /// qualified names (`Fields`, Table 252), instead of all.
    #[must_use]
    pub fn only_fields(mut self, roots: &'t [String]) -> Self {
        self.fields = Some(roots);
        self
    }
}

/// The result of [`Document::insert_pages`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertedPages {
    /// The new file.
    pub bytes: Vec<u8>,
    /// For each page and each of its templates the names of the fields in
    /// the template, and the names that they have in the form.
    pub fields: Vec<Vec<Vec<(String, String)>>>,
}

/// The result of [`Document::import_pages`].
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedPages {
    /// The new file.
    pub bytes: Vec<u8>,
    /// The values for the new fields, under the names that they have in the
    /// form. [`FormFiller::import`](crate::FormFiller::import) sets them in
    /// the new file.
    pub data: Fdf,
    /// The files with templates that were not given. Pages that need them
    /// are missing.
    pub missing: Vec<String>,
}

impl Document<'_> {
    /// Makes a page from a template (12.7.7) and returns the new file. The
    /// page becomes the one with the index `position`, counted from 0.
    ///
    /// Form fields get other names if the form has fields of their names
    /// already. For signatures this is the same as filling in a form
    /// (12.8.2.2), but Acrobat Reader then shows all earlier signatures as
    /// invalid, also certifications that permit it. [`Document::insert_pages`]
    /// has more options.
    pub fn instantiate_template(&self, name: &str, position: usize) -> Result<Vec<u8>> {
        Ok(self.insert_pages(position, &[vec![PageTemplate::new(name)]])?.bytes)
    }

    /// Makes pages from templates or named pages (12.7.7) and returns the
    /// new file. The first page becomes the one with the index `position`,
    /// counted from 0; the others follow.
    ///
    /// If a page has several templates, the contents of each are on top of
    /// those before it, and the first one determines the size. The page
    /// belongs to the same document part as the page before it.
    ///
    /// Text in fields that get the value of an existing field is written
    /// with the font of the template; fails if that does not have the
    /// characters. Fails also if a signature or the permissions of the file
    /// do not allow new pages.
    pub fn insert_pages(&self, position: usize, pages: &[Vec<PageTemplate<'_>>]) -> Result<InsertedPages> {
        if self.allowed_changes()? < AllowedChanges::FillForms {
            return Err(err("a signature does not permit making pages from templates (12.8.2.2)"));
        }
        if let Some(e) = self.file().encryption()
            && e.access != Access::Owner
            && !e.permissions.modify
            && !e.permissions.assemble
        {
            return Err(err("the file does not permit inserting pages (Table 22)"));
        }
        let mut inserter = Inserter::new(self)?;
        if position > inserter.pages.len() {
            return Err(err(format!("the document has only {} pages", inserter.pages.len())));
        }
        let mut names = Vec::with_capacity(pages.len());
        for (i, templates) in pages.iter().enumerate() {
            names.push(inserter.insert(position + i, templates)?);
        }
        Ok(InsertedPages { bytes: inserter.finish()?, fields: names })
    }

    /// Makes the pages that form data describe ([`Fdf::pages`], 12.7.8.3.3)
    /// and adds them at the end. `files` are the documents with templates to
    /// which the data refer by these names; Telchar opens no files itself.
    ///
    /// The values for the fields are not set yet, see
    /// [`ImportedPages::data`].
    pub fn import_pages(&self, fdf: &Fdf, files: &[(&str, &Document<'_>)]) -> Result<ImportedPages> {
        let mut missing = Vec::new();
        let mut complete = Vec::new();
        for page in &fdf.pages {
            let find = |name: &str| files.iter().find(|(known, _)| *known == name).map(|(_, document)| *document);
            let sources: Vec<_> =
                page.templates.iter().map(|t| t.source.as_deref().map(|name| (name, find(name)))).collect();
            let unknown: Vec<&str> =
                sources.iter().flatten().filter(|(_, document)| document.is_none()).map(|(name, _)| *name).collect();
            if unknown.is_empty() {
                let sources: Vec<_> = sources.into_iter().map(|s| s.and_then(|(_, document)| document)).collect();
                complete.push((page, sources));
            }
            for name in unknown {
                if !missing.iter().any(|known| known == name) {
                    missing.push(name.to_owned());
                }
            }
        }
        let roots: Vec<Vec<Vec<String>>> =
            complete.iter().map(|(page, _)| page.templates.iter().map(|t| root_names(&t.fields)).collect()).collect();
        let pages: Vec<Vec<PageTemplate<'_>>> = complete
            .iter()
            .zip(&roots)
            .map(|((page, sources), roots)| {
                let parts = page.templates.iter().zip(sources).zip(roots);
                parts
                    .map(|((template, source), roots)| PageTemplate {
                        name: &template.name,
                        source: *source,
                        rename: template.rename,
                        fields: (!roots.is_empty()).then_some(roots),
                    })
                    .collect()
            })
            .collect();
        let inserted = self.insert_pages(self.pages()?.len(), &pages)?;

        let mut data = Fdf { version: fdf.version, objects: fdf.objects.clone(), ..Fdf::new() };
        for ((page, _), names) in complete.iter().zip(&inserted.fields) {
            for (template, names) in page.templates.iter().zip(names) {
                let names: BTreeMap<&String, &String> = names.iter().rev().map(|(old, new)| (old, new)).collect();
                for field in &template.fields {
                    // A field that the template does not have is in the
                    // report of the import.
                    let name = names.get(&field.name).copied().unwrap_or(&field.name);
                    data.fields.push(FdfField { name: name.clone(), ..field.clone() });
                }
            }
        }
        // Later data for the same field count.
        let mut known = BTreeSet::new();
        let mut is_last: Vec<bool> = data.fields.iter().rev().map(|field| known.insert(&field.name)).collect();
        data.fields.retain(|_| is_last.pop() == Some(true));
        Ok(ImportedPages { bytes: inserted.bytes, data, missing })
    }
}

fn root_names(fields: &[FdfField]) -> Vec<String> {
    let roots: BTreeSet<&str> = fields.iter().filter_map(|f| f.name.split('.').next()).collect();
    roots.into_iter().map(str::to_owned).collect()
}

/// The field to which a widget belongs, without its other widgets.
pub(crate) struct WidgetField {
    pub(crate) id: ObjectId,
    /// The fully qualified name.
    pub(crate) name: String,
    /// The dictionary with everything that it inherits from other fields.
    pub(crate) dict: Dictionary,
}

/// Finds the field of a widget. `None` if it has none.
pub(crate) fn widget_field(
    file: &PdfFile<'_>,
    id: Option<ObjectId>,
    widget: &Dictionary,
) -> Result<Option<WidgetField>> {
    let (mut id, mut dict) = (id, Rc::new(widget.clone()));
    let mut field: Option<(ObjectId, Dictionary)> = None;
    let mut parts = Vec::new();
    for depth in 0..MAX_DEPTH {
        if let Some(Object::String(partial)) = dict.get("T").map(|o| file.resolve(o)).transpose()? {
            parts.push(read_text_string(partial.as_bytes()));
            if field.is_none() {
                let id = id.ok_or_else(|| err("a form field shall be an indirect object (12.7.4)"))?;
                // Nodes above the widget are without `Kids` here.
                field = Some((id, if depth == 0 { widget.clone() } else { file.get_dictionary(id)? }));
            }
        }
        match dict.get_reference("Parent") {
            Some(parent) => {
                dict = file.get_node(parent)?;
                id = Some(parent);
            }
            None => {
                let Some((id, mut dict)) = field else { return Ok(None) };
                let own = dict.clone();
                for key in INHERITED.into_iter().filter(|key| !own.contains_key(key)) {
                    if let Some(value) = inherited(file, &own, key)? {
                        dict.set(key, value);
                    }
                }
                parts.reverse();
                return Ok(Some(WidgetField { id, name: parts.join("."), dict }));
            }
        }
    }
    Err(err("the field tree is too deep"))
}

pub(crate) fn is_widget(dict: &Dictionary) -> bool {
    dict.get_name("Subtype").is_some_and(|s| *s == "Widget")
}

/// The annotations of a page that is not in the page tree.
pub(crate) fn annotations_of(file: &PdfFile<'_>, page: &PageInfo) -> Result<Vec<(Option<ObjectId>, Dictionary)>> {
    let list = file.resolve(page.dict.get("Annots").unwrap_or(&Object::Null))?;
    let item = |object: &Object| {
        let dict = file.resolve(object)?.as_dictionary().cloned().unwrap_or_default();
        Ok((object.as_reference(), dict))
    };
    list.as_array().unwrap_or_default().iter().map(item).collect()
}

/// A field of the form.
#[derive(Debug, Clone, Copy)]
struct Node {
    id: ObjectId,
    terminal: bool,
}

/// The document from which a template comes.
#[derive(Clone, Copy)]
struct Source<'t> {
    document: &'t Document<'t>,
    /// The index in `Inserter::copied`, if it is another document.
    other: Option<usize>,
}

impl Source<'_> {
    /// An object for a copy. Pages and fields are not part of a template,
    /// and layers belong to the other document.
    fn object(&self, id: ObjectId) -> Result<Option<IndirectBody>> {
        let body = self.document.file().get(id)?;
        let outside = |d: &Dictionary| {
            ["Page", "Pages", "Template", "Catalog", "OCG", "StructTreeRoot", "StructElem"]
                .iter()
                .any(|t| d.has_type(t))
        };
        Ok(body.filter(|body| !body.dictionary().is_some_and(outside)))
    }
}

/// What was copied from another document.
struct Copied {
    /// Address of the document, which identifies it.
    source: *const u8,
    numbers: BTreeMap<ObjectId, ObjectId>,
    /// The names of its fonts in the default resources of the form.
    fonts: BTreeMap<Name, Name>,
}

struct Inserter<'d, 'a> {
    document: &'d Document<'a>,
    update: IncrementalUpdate<'d, 'a>,
    /// New versions of dictionaries, and new ones.
    changed: BTreeMap<ObjectId, Dictionary>,
    /// All pages and their parents.
    pages: Vec<(ObjectId, ObjectId)>,
    form: Dictionary,
    form_changed: bool,
    nodes: BTreeMap<String, Node>,
    signed: bool,
    copied: Vec<Copied>,
}

impl<'d, 'a> Inserter<'d, 'a> {
    fn new(document: &'d Document<'a>) -> Result<Self> {
        let file = document.file();
        let signed = !document.signatures()?.is_empty();
        if signed && document.catalog().contains_key("DPartRoot") {
            return Err(err("the document is signed, its document parts cannot change (12.8.2.2)"));
        }
        let parent = |page: &PageInfo| {
            let parent = page.dict.get_reference("Parent");
            Ok((page.id, parent.ok_or_else(|| err("a page shall have a Parent (Table 31)"))?))
        };
        let pages = document.pages()?.iter().map(parent).collect::<Result<_>>()?;
        let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
        for field in document.form_fields()? {
            let node = Node { id: field.id, terminal: field.terminal };
            nodes.entry(field.name).or_insert(node);
        }
        Ok(Self {
            document,
            update: IncrementalUpdate::new(file),
            changed: BTreeMap::new(),
            pages,
            form: form(file, document.catalog())?.unwrap_or_default(),
            form_changed: false,
            nodes,
            signed,
            copied: Vec::new(),
        })
    }

    fn current(&self, id: ObjectId) -> Result<Dictionary> {
        self.changed.get(&id).map_or_else(|| self.document.file().get_dictionary(id), |dict| Ok(dict.clone()))
    }

    fn change(&mut self, id: ObjectId, change: impl FnOnce(&mut Dictionary)) -> Result<()> {
        let mut dict = self.current(id)?;
        change(&mut dict);
        self.changed.insert(id, dict);
        Ok(())
    }

    /// The array `key` of a dictionary, with one more item.
    fn extended(&self, dict: &Dictionary, key: &str, item: ObjectId) -> Result<Object> {
        let list = self.document.file().resolve(dict.get(key).unwrap_or(&Object::Null))?;
        let mut list = list.as_array().unwrap_or_default().to_vec();
        list.push(item.into());
        Ok(Object::Array(list))
    }

    /// Adds a page. Returns the names of the fields of each template before
    /// and after.
    fn insert(&mut self, position: usize, templates: &[PageTemplate<'_>]) -> Result<Vec<Vec<(String, String)>>> {
        let own = self.document;
        let mut parts = Vec::with_capacity(templates.len());
        for template in templates {
            let document = template.source.unwrap_or(own);
            let source = Source { document, other: template.source.map(|other| self.other(other)) };
            parts.push((*template, source, named_page(document, template.name)?));
        }
        let Some((first, source, base)) = parts.first().cloned() else {
            return Err(err("a new page shall have at least one template (Table 251)"));
        };
        if parts.iter().any(|(_, _, page)| page.rotate.rem_euclid(360) != base.rotate.rem_euclid(360)) {
            return Err(err("the templates of a page shall have the same rotation"));
        }
        let id = self.update.allocate();
        let inherited = self.insert_into_tree(id, position)?;

        let mut page = base.dict.clone();
        for key in ["Parent", "B", "StructParents", "DPart", "Annots", "TemplateInstantiated", "SeparationInfo"] {
            page.remove(key.as_bytes());
        }
        // The template may be a page that inherits its attributes.
        page.set("MediaBox", base.media_box.to_object());
        page.set("Resources", base.resources.clone());
        if base.crop_box != base.media_box || inherited.contains("CropBox") || page.contains_key("CropBox") {
            page.set("CropBox", base.crop_box.to_object());
        }
        if base.rotate != 0 || inherited.contains("Rotate") || page.contains_key("Rotate") {
            page.set("Rotate", base.rotate);
        }
        self.adopt(source, &mut page)?;
        page.set("Type", Object::name("Page"));
        page.set("Parent", self.pages[position].1);
        if let Some(part) = self.extend_part(id, position)? {
            page.set("DPart", part);
        }
        // The name is that of one page.
        if parts.len() == 1 {
            page.set("TemplateInstantiated", Name::new(first.name.as_bytes().to_vec())?);
        } else {
            self.draw_over(&mut page, &parts[1..])?;
        }

        let mut annotations = Vec::new();
        let mut names = Vec::with_capacity(parts.len());
        for (template, source, from) in &parts {
            names.push(self.annotations(id, position, template, *source, from, &mut annotations)?);
        }
        if !annotations.is_empty() {
            page.set("Annots", Object::Array(annotations));
        }
        self.changed.insert(id, page);
        Ok(names)
    }

    /// Finds the place in the page tree, which was found to be free of
    /// cycles. Returns the inheritable entries that have a default value but
    /// are set there.
    fn insert_into_tree(&mut self, id: ObjectId, position: usize) -> Result<BTreeSet<&'static str>> {
        let neighbour = self.pages.get(position).or(self.pages.last()).copied();
        let root = self.document.catalog().get_reference("Pages");
        let parent = neighbour.map(|(_, parent)| parent).or(root);
        let parent = parent.ok_or_else(|| err("the page tree has no root (7.7.3.2)"))?;
        let mut node = Some(parent);
        let mut inherited = BTreeSet::new();
        while let Some(current) = node {
            let mut dict = self.current(current)?;
            node = dict.get_reference("Parent");
            inherited.extend(["CropBox", "Rotate"].into_iter().filter(|key| dict.contains_key(key)));
            dict.set("Count", dict.get_integer("Count").unwrap_or(0).saturating_add(1));
            if current == parent {
                let kids = self.document.file().resolve(dict.get("Kids").unwrap_or(&Object::Null))?;
                let mut kids = kids.as_array().unwrap_or_default().to_vec();
                let at = kids.iter().position(|o| o.as_reference() == neighbour.map(|(page, _)| page));
                let at = at.map_or(0, |at| if position < self.pages.len() { at } else { at + 1 });
                kids.insert(at, id.into());
                dict.set("Kids", Object::Array(kids));
            }
            self.changed.insert(current, dict);
        }
        self.pages.insert(position, (id, parent));
        Ok(inherited)
    }

    /// Adds the page to the document part of the page before it, or else of
    /// the one after it (14.12).
    fn extend_part(&mut self, id: ObjectId, position: usize) -> Result<Option<ObjectId>> {
        if !self.document.catalog().contains_key("DPartRoot") {
            return Ok(None);
        }
        let other = if position > 0 { self.pages.get(position - 1) } else { self.pages.get(1) };
        let Some((other, _)) = other.copied() else { return Ok(None) };
        let part = self.current(other)?.get_reference("DPart");
        let part = part.ok_or_else(|| err(format!("page {other} belongs to no document part (14.12.2)")))?;
        let dict = self.current(part)?;
        let start = dict.get_reference("Start");
        let end = dict.get_reference("End").or(start);
        if position == 0 && start == Some(other) {
            self.change(part, |d| {
                d.set("Start", id);
                d.set("End", end.unwrap_or(other));
            })?;
        } else if position > 0 && end == Some(other) {
            self.change(part, |d| d.set("End", id))?;
        }
        Ok(Some(part))
    }

    /// Registers another document.
    fn other(&mut self, document: &Document<'_>) -> usize {
        let source = document.file().input().as_ptr();
        self.copied.iter().position(|c| c.source == source).unwrap_or_else(|| {
            self.copied.push(Copied { source, numbers: BTreeMap::new(), fonts: BTreeMap::new() });
            self.copied.len() - 1
        })
    }

    /// Copies what the entries of `dict` refer to if it is from another
    /// document.
    fn adopt(&mut self, source: Source<'_>, dict: &mut Dictionary) -> Result<()> {
        let Some(other) = source.other else { return Ok(()) };
        let mut numbers = std::mem::take(&mut self.copied[other].numbers);
        let result = adopt_into(&mut self.update, &mut numbers, source, dict);
        self.copied[other].numbers = numbers;
        result
    }

    /// Draws the contents of further templates on top of a page.
    fn draw_over(&mut self, page: &mut Dictionary, parts: &[(PageTemplate<'_>, Source<'_>, PageInfo)]) -> Result<()> {
        // The resources were adopted, so they may be in the update only.
        let resolve = |update: &IncrementalUpdate<'_, '_>, object: Option<&Object>| -> Result<Object> {
            match object.and_then(Object::as_reference) {
                Some(id) => match update.get(id)? {
                    Some(IndirectBody::Object(object)) => Ok(object),
                    _ => Ok(Object::Null),
                },
                None => Ok(object.cloned().unwrap_or(Object::Null)),
            }
        };
        let mut resources = resolve(&self.update, page.get("Resources"))?.as_dictionary().cloned().unwrap_or_default();
        let objects = resolve(&self.update, resources.get("XObject"))?;
        let mut objects = objects.as_dictionary().cloned().unwrap_or_default();
        let contents = match page.get("Contents") {
            Some(contents @ Object::Reference(id)) => match self.update.get(*id)? {
                Some(IndirectBody::Object(Object::Array(items))) => items,
                Some(IndirectBody::Stream(_)) => vec![contents.clone()],
                _ => Vec::new(),
            },
            Some(Object::Array(items)) => items.clone(),
            _ => Vec::new(),
        };
        let mut drawing = b"\nQ".to_vec();
        for (_, source, from) in parts {
            let mut dict = page_form(from);
            // The page turns as a whole.
            dict.remove(b"Matrix");
            self.adopt(*source, &mut dict)?;
            let form = self.update.add(flate_stream(dict, &source.document.page_content(from)?));
            let number = (1..).find(|n| objects.get_bytes(format!("DwT{n}").as_bytes()).is_none()).unwrap_or(0);
            let name = format!("DwT{number}");
            drawing.extend_from_slice(format!("\nq /{name} Do Q").as_bytes());
            objects.insert(Name::new(name.into_bytes())?, form);
        }
        resources.set("XObject", objects);
        page.set("Resources", resources);
        let mut list: Vec<Object> = vec![self.update.add(Stream::new(Dictionary::new(), b"q\n".to_vec())).into()];
        list.extend(contents);
        list.push(self.update.add(Stream::new(Dictionary::new(), drawing)).into());
        page.set("Contents", Object::Array(list));
        Ok(())
    }

    /// Copies the annotations of a template, which belong to one page only
    /// (12.5.2).
    fn annotations(
        &mut self,
        page: ObjectId,
        position: usize,
        template: &PageTemplate<'_>,
        source: Source<'_>,
        from: &PageInfo,
        out: &mut Vec<Object>,
    ) -> Result<Vec<(String, String)>> {
        let file = source.document.file();
        let mut copies: BTreeMap<ObjectId, ObjectId> = BTreeMap::from([(from.id, page)]);
        let mut annotations = Vec::new();
        // Widgets by field.
        let mut fields: Vec<(WidgetField, Vec<(ObjectId, Dictionary)>)> = Vec::new();
        for (original, dict) in annotations_of(file, from)? {
            let field = if is_widget(&dict) { widget_field(file, original, &dict)? } else { None };
            let root = field.as_ref().and_then(|f| f.name.split('.').next());
            if let (Some(root), Some(roots)) = (root, template.fields)
                && !roots.iter().any(|known| known == root)
            {
                continue;
            }
            let copy = self.update.allocate();
            copies.extend(original.map(|original| (original, copy)));
            out.push(copy.into());
            match field {
                None => annotations.push((copy, dict)),
                Some(field) => match fields.iter_mut().find(|(known, _)| known.id == field.id) {
                    Some((_, widgets)) => widgets.push((copy, dict)),
                    None => fields.push((field, vec![(copy, dict)])),
                },
            }
        }
        let mut numbers = source.other.map(|other| self.copied[other].numbers.clone()).unwrap_or_default();
        numbers.extend(&copies);
        for (copy, mut dict) in annotations {
            self.copy_annotation(source, &mut numbers, &mut dict)?;
            self.changed.insert(copy, dict);
        }
        if fields.is_empty() {
            return Ok(Vec::new());
        }
        self.check_new_fields()?;
        let plain = template.name.replace('.', "_");
        let taken = |prefix: &str| self.nodes.keys().any(|known| names_conflict(known, prefix));
        let prefix = (1..).map(|n| match n {
            1 => format!("P{}_{plain}", position + 1),
            n => format!("P{}_{plain}_{n}", position + 1),
        });
        let prefix = prefix.into_iter().find(|prefix| !taken(prefix)).unwrap_or_default();
        let mut names = Vec::with_capacity(fields.len());
        let mut new = Vec::new();
        for (field, widgets) in fields {
            // A field that cannot be read would spoil the whole form.
            let of_template = |copy: &ObjectId| copies.iter().find(|(_, c)| *c == copy).map(|(id, _)| *id);
            let widgets_before = widgets.iter().filter_map(|(copy, _)| of_template(copy)).collect();
            let info = FormField { widgets: widgets_before, ..form_field(&field, &field.dict) };
            source.document.field_info(&info)?;
            if field.dict.get_name("FT").is_some_and(|t| *t == "Sig") && field.dict.contains_key("V") {
                let message = format!("the signature field {} is signed and cannot be copied", field.name);
                return Err(err(message));
            }
            let mut name = field.name.clone();
            let conflict = self.conflict(&name);
            if conflict && (template.rename || self.signed) {
                if !template.rename {
                    let message =
                        format!("the document is signed, the field {name} cannot get more widgets (12.8.2.2)");
                    return Err(err(message));
                }
                name = format!("{prefix}.{name}");
            }
            names.push((field.name.clone(), name.clone()));
            new.push((field, name, widgets, conflict && !template.rename));
        }
        for (field, name, widgets, existing) in new {
            if existing {
                self.add_widgets(source, &mut numbers, &field, widgets)?;
            } else {
                self.add_field(source, &mut numbers, field, &name, widgets)?;
            }
        }
        Ok(names)
    }

    fn check_new_fields(&self) -> Result<()> {
        if self.form.contains_key("XFA") {
            return Err(Error::unsupported("Annex K", "new fields in forms that are also defined with XFA"));
        }
        if let Some(e) = self.document.file().encryption()
            && e.access != Access::Owner
            && !(e.permissions.modify && e.permissions.annotate)
        {
            return Err(err("the file does not permit creating form fields (Table 22)"));
        }
        Ok(())
    }

    /// Whether the form cannot get another field of this name. Signatures
    /// do not permit changes of any existing field.
    fn conflict(&self, name: &str) -> bool {
        let root = |name: &str| name.split('.').next().map(str::to_owned);
        self.nodes.iter().any(|(known, node)| {
            known == name
                || node.terminal && names_conflict(known, name)
                || known.strip_prefix(name).is_some_and(|rest| rest.starts_with('.'))
                || self.signed && root(known) == root(name)
        })
    }

    /// Makes an annotation independent of the template, except for its
    /// field.
    fn copy_annotation(
        &mut self,
        source: Source<'_>,
        numbers: &mut BTreeMap<ObjectId, ObjectId>,
        dict: &mut Dictionary,
    ) -> Result<()> {
        dict.remove(b"StructParent");
        if is_widget(dict) {
            dict.remove(b"Parent");
        }
        if source.other.is_some() {
            // Without its layer, the annotation is always visible.
            dict.remove(b"OC");
            return adopt_into(&mut self.update, numbers, source, dict);
        }
        for (_, value) in dict.iter_mut() {
            if let Some(other) = value.as_reference().and_then(|o| numbers.get(&o)) {
                *value = (*other).into();
            }
        }
        Ok(())
    }

    /// Adds a field with its widgets to the form.
    fn add_field(
        &mut self,
        source: Source<'_>,
        numbers: &mut BTreeMap<ObjectId, ObjectId>,
        field: WidgetField,
        name: &str,
        widgets: Vec<(ObjectId, Dictionary)>,
    ) -> Result<()> {
        let file = source.document.file();
        let source_form = form(file, source.document.catalog())?.unwrap_or_default();
        let mut dict = field.dict;
        // A field that is also the widget.
        let merged = is_widget(&dict);
        if merged {
            // Entries of the widget follow below.
            let keys: Vec<Name> = dict.iter().map(|(key, _)| key.clone()).collect();
            let is_own = |key: &Name| FIELD_KEYS.iter().chain(&["DA", "Q"]).any(|k| *key == *k);
            keys.iter().filter(|key| !is_own(key)).for_each(|key| drop(dict.remove(key.as_bytes())));
        }
        dict.remove(b"Parent");
        dict.remove(b"Kids");
        let has_text = dict.get_name("FT").is_some_and(|t| *t != "Sig");
        if source.other.is_some() {
            // The defaults of the other form.
            for key in ["DA", "Q"].into_iter().filter(|_| has_text) {
                if let Some(value) = source_form.get(key)
                    && !dict.contains_key(key)
                {
                    dict.set(key, file.resolve(value)?);
                }
            }
            adopt_into(&mut self.update, numbers, source, &mut dict)?;
        }
        let mut widgets = widgets;
        for (_, widget) in &mut widgets {
            self.copy_annotation(source, numbers, widget)?;
        }
        let events = if merged { widgets.first().and_then(|(_, w)| w.get("AA")) } else { dict.get("AA") };
        let events = events.map(|o| self.resolve(o)).transpose()?;
        let calculated = events.as_ref().and_then(Object::as_dictionary).is_some_and(|aa| aa.contains_key("C"));
        let signature = dict.get_name("FT").is_some_and(|t| *t == "Sig");

        let (above, partial) = name.rsplit_once('.').unwrap_or(("", name));
        dict.set("T", encode_text_string(partial));
        let id = match widgets.first() {
            Some((id, _)) if merged => *id,
            _ => self.update.allocate(),
        };
        let parent = self.ancestor(above)?;
        if let Some(parent) = parent {
            dict.set("Parent", parent);
        }
        self.attach(id, parent)?;
        self.nodes.insert(name.to_owned(), Node { id, terminal: true });
        if merged {
            // The annotation's entries refer to the new page.
            if let Some((_, widget)) = widgets.first() {
                for (key, value) in widget.iter().filter(|(key, _)| !FIELD_KEYS.iter().any(|k| **key == *k)) {
                    dict.insert(key.clone(), value.clone());
                }
            }
            dict.remove(b"StructParent");
            self.adopt_font(source, &source_form, &mut dict)?;
            widgets.clear();
        } else {
            self.adopt_font(source, &source_form, &mut dict)?;
            dict.set("Kids", Object::Array(widgets.iter().map(|(id, _)| (*id).into()).collect()));
        }
        for (widget, mut dict) in widgets {
            dict.set("Parent", id);
            self.adopt_font(source, &source_form, &mut dict)?;
            self.changed.insert(widget, dict);
        }
        self.changed.insert(id, dict);
        if calculated {
            let order = self.extended(&self.form, "CO", id)?;
            self.form.set("CO", order);
        }
        if signature {
            // SignaturesExist (Table 225).
            self.form.set("SigFlags", self.form.get_integer("SigFlags").unwrap_or(0) | 1);
        }
        Ok(())
    }

    /// Makes widgets show a field that the form has already.
    fn add_widgets(
        &mut self,
        source: Source<'_>,
        numbers: &mut BTreeMap<ObjectId, ObjectId>,
        field: &WidgetField,
        widgets: Vec<(ObjectId, Dictionary)>,
    ) -> Result<()> {
        let name = &field.name;
        let node = self.nodes.get(name).copied().filter(|node| node.terminal);
        let node = node.ok_or_else(|| err(format!("the field name {name} conflicts with other fields (12.7.4.2)")))?;
        let file = source.document.file();
        let source_form = form(file, source.document.catalog())?.unwrap_or_default();
        let old = self.completed(node.id)?;
        let differs =
            || err(format!("the field {name} of the template has another type than that of the form (12.7.4.2)"));
        let bits = |d: &Dictionary| d.get_integer("Ff").unwrap_or(0) & !COMMON_FLAGS;
        let get = |dict: &Dictionary, key: &str, own: bool| -> Result<Object> {
            let value = dict.get(key).unwrap_or(&Object::Null);
            if own { self.deep(value, 0) } else { deep(file, value, 0) }
        };
        for key in ["FT", "Opt", "MaxLen"] {
            if get(&old, key, true)? != get(&field.dict, key, false)? {
                return Err(differs());
            }
        }
        let kind = old.get_name("FT").map(|t| t.as_bytes().to_vec()).unwrap_or_default();
        if bits(&old) != bits(&field.dict) || kind == b"Sig" {
            return Err(differs());
        }
        let mut value = get(&old, "V", true)?;
        if let Some(Object::Reference(id)) = old.get("V") {
            // A stream with text.
            let body = self.update.get(*id)?;
            if let Some(IndirectBody::Stream(stream)) = body {
                let text = crate::decode::decode_stream(&stream)?;
                value = PdfString::literal(text).into();
            }
        }
        let shown = shown(source, field, &old, &value, &|o| self.deep(o, 0))?;
        let parent = self.separate(node.id, name)?;
        for (widget, copy) in widgets {
            let mut dict = copy.clone();
            self.copy_annotation(source, numbers, &mut dict)?;
            let states = self.states(&dict)?;
            for key in FIELD_KEYS {
                dict.remove(key.as_bytes());
            }
            if let Some(events) = dict.get("AA").map(|o| self.resolve(o)).transpose()?
                && let Object::Dictionary(mut events) = events
            {
                FIELD_EVENTS.iter().for_each(|key| drop(events.remove(key.as_bytes())));
                dict.set("AA", events);
            }
            for key in ["DA", "Q"] {
                // How the text looks can differ.
                let value = field.dict.get(key).or(source_form.get(key)).filter(|_| !dict.contains_key(key));
                if let Some(value) = value
                    && kind != b"Btn"
                {
                    dict.set(key, file.resolve(value)?);
                }
            }
            match &shown {
                None => {
                    let state = value.as_name().filter(|state| states.contains(state)).cloned();
                    if !states.is_empty() {
                        dict.set("AS", state.unwrap_or(Name::from_static("Off")));
                    }
                }
                Some(shown) => {
                    // The appearance is drawn with the objects of the template.
                    let mut flat = field.dict.clone();
                    for (key, value) in copy.iter() {
                        flat.insert(key.clone(), value.clone());
                    }
                    flat.remove(b"Parent");
                    let filler = source.document.form_drawing(source_form.clone())?;
                    let form_field = form_field(field, &flat);
                    if let Some(mut stream) = filler.appearance(&form_field, &flat, shown, None)? {
                        if source.other.is_some() {
                            adopt_into(&mut self.update, numbers, source, &mut stream.dict)?;
                        }
                        dict.set("AP", Dictionary::new().with("N", self.update.add(stream)));
                    }
                }
            }
            self.adopt_font(source, &source_form, &mut dict)?;
            if kind != b"Btn" {
                // Only what differs from the field.
                let above = self.completed(parent)?;
                if dict.get("DA") == above.get("DA") {
                    dict.remove(b"DA");
                }
                let inherited = above.get("Q").or(self.form.get("Q")).and_then(Object::as_integer).unwrap_or(0);
                if dict.get_integer("Q").unwrap_or(0) == inherited {
                    dict.remove(b"Q");
                } else if !dict.contains_key("Q") {
                    dict.set("Q", 0);
                }
            }
            dict.set("Parent", parent);
            let kids = self.extended(&self.current(parent)?, "Kids", widget)?;
            self.change(parent, |d| d.set("Kids", kids))?;
            self.changed.insert(widget, dict);
        }
        Ok(())
    }

    /// Objects of the file or of the update.
    fn resolve(&self, object: &Object) -> Result<Object> {
        match object {
            Object::Reference(id) => match self.changed.get(id) {
                Some(dict) => Ok(dict.clone().into()),
                None => match self.update.get(*id)? {
                    Some(IndirectBody::Object(object)) => Ok(object),
                    _ => Ok(Object::Null),
                },
            },
            _ => Ok(object.clone()),
        }
    }

    /// A value without references.
    fn deep(&self, object: &Object, depth: usize) -> Result<Object> {
        let object = self.resolve(object)?;
        match object {
            Object::Array(items) if depth < 4 => {
                Ok(Object::Array(items.iter().map(|o| self.deep(o, depth + 1)).collect::<Result<_>>()?))
            }
            other => Ok(other),
        }
    }

    /// The states of a widget that was copied already.
    fn states(&self, widget: &Dictionary) -> Result<Vec<Name>> {
        let Some(Object::Dictionary(ap)) = widget.get("AP").map(|o| self.resolve(o)).transpose()? else {
            return Ok(Vec::new());
        };
        let Some(Object::Dictionary(normal)) = ap.get("N").map(|o| self.resolve(o)).transpose()? else {
            return Ok(Vec::new());
        };
        Ok(normal.iter().map(|(state, _)| state.clone()).filter(|state| *state != "Off").collect())
    }

    /// A field with what it inherits.
    fn completed(&self, id: ObjectId) -> Result<Dictionary> {
        let mut dict = self.current(id)?;
        let mut parent = dict.get_reference("Parent");
        for _ in 0..MAX_DEPTH {
            let Some(id) = parent else { return Ok(dict) };
            let above = self.current(id)?;
            for key in INHERITED {
                if let Some(value) = above.get(key)
                    && !dict.contains_key(key)
                {
                    dict.set(key, value.clone());
                }
            }
            parent = above.get_reference("Parent");
        }
        Err(err("the field tree is too deep"))
    }

    /// Separates a field from its widget so that it can have more of them
    /// (12.5.6.19). Returns the field.
    fn separate(&mut self, id: ObjectId, name: &str) -> Result<ObjectId> {
        let mut widget = self.current(id)?;
        if !is_widget(&widget) {
            return Ok(id);
        }
        let field = self.update.allocate();
        let mut dict = Dictionary::new();
        for key in FIELD_KEYS {
            if let Some(value) = widget.remove(key.as_bytes()) {
                dict.set(key, value);
            }
        }
        // Attributes of the field, which its widgets inherit (Table 228).
        for key in ["DA", "Q"] {
            if let Some(value) = widget.remove(key.as_bytes()) {
                dict.set(key, value);
            }
        }
        if let Some(Object::Dictionary(events)) = widget.get("AA").map(|o| self.resolve(o)).transpose()? {
            let is_field = |key: &Name| FIELD_EVENTS.iter().any(|k| *key == *k);
            let (mut own, mut others) = (Dictionary::new(), Dictionary::new());
            for (key, value) in events.iter() {
                if is_field(key) { &mut own } else { &mut others }.insert(key.clone(), value.clone());
            }
            widget.remove(b"AA");
            for (dict, events) in [(&mut dict, own), (&mut widget, others)] {
                if !events.is_empty() {
                    dict.set("AA", events);
                }
            }
        }
        dict.set("Kids", Object::Array(vec![id.into()]));
        widget.set("Parent", field);
        let file = self.document.file();
        let replaced = |list: Option<&Object>| -> Result<Object> {
            let list = file.resolve(list.unwrap_or(&Object::Null))?;
            let items = list.as_array().unwrap_or_default().iter();
            Ok(Object::Array(
                items.map(|o| if o.as_reference() == Some(id) { field.into() } else { o.clone() }).collect(),
            ))
        };
        match dict.get_reference("Parent") {
            Some(parent) => {
                let kids = replaced(self.current(parent)?.get("Kids"))?;
                self.change(parent, |d| d.set("Kids", kids))?;
            }
            None => {
                let fields = replaced(self.form.get("Fields"))?;
                self.form.set("Fields", fields);
                self.form_changed = true;
            }
        }
        if self.form.contains_key("CO") {
            let order = replaced(self.form.get("CO"))?;
            self.form.set("CO", order);
            self.form_changed = true;
        }
        self.changed.insert(id, widget);
        self.changed.insert(field, dict);
        self.nodes.insert(name.to_owned(), Node { id: field, terminal: true });
        self.redirect_actions(id, field)?;
        Ok(field)
    }

    /// Actions that name a field by reference (Tables 239 and 241) keep
    /// meaning the field.
    fn redirect_actions(&mut self, from: ObjectId, to: ObjectId) -> Result<()> {
        let file = self.document.file();
        let numbers: Vec<(u32, u16)> =
            file.xref().iter().filter(|(_, e)| e.is_in_use()).map(|(n, e)| (*n, e.generation())).collect();
        for (number, generation) in numbers {
            let id = ObjectId { number, generation };
            let body = match self.changed.get(&id) {
                Some(dict) => Some(IndirectBody::Object(dict.clone().into())),
                // Damaged objects are not relevant here.
                None => self.update.get(id).unwrap_or_default(),
            };
            match body {
                Some(IndirectBody::Object(mut object)) => {
                    if redirect(&mut object, from, to, 0) {
                        match object {
                            Object::Dictionary(dict) => drop(self.changed.insert(id, dict)),
                            other => self.update.set(id, other)?,
                        }
                    }
                }
                Some(IndirectBody::Stream(mut stream)) => {
                    let mut found = false;
                    stream.dict.iter_mut().for_each(|(_, o)| found |= redirect(o, from, to, 0));
                    if found {
                        stream.dict.remove(b"Length");
                        self.update.set(id, stream)?;
                    }
                }
                _ => {}
            }
        }
        let mut form = Object::from(self.form.clone());
        if redirect(&mut form, from, to, 0)
            && let Object::Dictionary(form) = form
        {
            self.form = form;
        }
        Ok(())
    }

    /// The field with this name that only has other fields; creates it if
    /// necessary.
    fn ancestor(&mut self, name: &str) -> Result<Option<ObjectId>> {
        let mut parent = None;
        let mut path = String::new();
        for partial in name.split('.').filter(|p| !p.is_empty()) {
            if !path.is_empty() {
                path.push('.');
            }
            path.push_str(partial);
            let id = match self.nodes.get(&path) {
                Some(node) => node.id,
                None => {
                    let id = self.update.allocate();
                    let mut dict = Dictionary::new().with("T", encode_text_string(partial));
                    if let Some(parent) = parent {
                        dict.set("Parent", parent);
                    }
                    self.changed.insert(id, dict);
                    self.attach(id, parent)?;
                    self.nodes.insert(path.clone(), Node { id, terminal: false });
                    id
                }
            };
            parent = Some(id);
        }
        Ok(parent)
    }

    fn attach(&mut self, child: ObjectId, parent: Option<ObjectId>) -> Result<()> {
        self.form_changed = true;
        match parent {
            Some(parent) => {
                let kids = self.extended(&self.current(parent)?, "Kids", child)?;
                self.change(parent, |d| d.set("Kids", kids))
            }
            None => {
                let fields = self.extended(&self.form, "Fields", child)?;
                self.form.set("Fields", fields);
                Ok(())
            }
        }
    }

    /// Adds the font of `DA` to the default resources (`DR`, 12.7.4.3) if it
    /// is that of another document.
    fn adopt_font(&mut self, source: Source<'_>, source_form: &Dictionary, dict: &mut Dictionary) -> Result<()> {
        let (Some(other), Some(Object::String(da))) = (source.other, dict.get("DA").cloned()) else { return Ok(()) };
        let da = DefaultAppearance::parse(da.as_bytes())?;
        let name = match self.copied[other].fonts.get(&da.font) {
            Some(name) => name.clone(),
            None => {
                let file = source.document.file();
                let get = |dict: &Dictionary, key: &str| -> Result<Dictionary> {
                    let value = file.resolve(dict.get(key).unwrap_or(&Object::Null))?;
                    Ok(value.as_dictionary().cloned().unwrap_or_default())
                };
                let fonts = get(&get(source_form, "DR")?, "Font")?;
                let Some(font) = fonts.get_bytes(da.font.as_bytes()) else { return Ok(()) };
                let mut font = Dictionary::new().with("Font", font.clone());
                self.adopt(source, &mut font)?;
                let font = font.remove(b"Font").unwrap_or(Object::Null);

                let resources = self.resolve(self.form.get("DR").unwrap_or(&Object::Null))?;
                let resources = resources.as_dictionary().cloned().unwrap_or_default();
                let known = self.resolve(resources.get("Font").unwrap_or(&Object::Null))?;
                let mut known = known.as_dictionary().cloned().unwrap_or_default();
                let mut name = da.font.clone();
                for n in 2.. {
                    if known.get_bytes(name.as_bytes()).is_none() {
                        break;
                    }
                    let mut other = da.font.as_bytes().to_vec();
                    other.extend_from_slice(format!("_{n}").as_bytes());
                    name = Name::new(other)?;
                }
                known.insert(name.clone(), font);
                self.form.set("DR", resources.with("Font", known));
                self.form_changed = true;
                self.copied[other].fonts.insert(da.font.clone(), name.clone());
                name
            }
        };
        if name != da.font {
            dict.set("DA", PdfString::literal(DefaultAppearance::to_bytes(&name, da.size, da.color())?));
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<u8>> {
        if self.form_changed {
            match self.document.catalog().get("AcroForm") {
                Some(Object::Reference(id)) => drop(self.changed.insert(*id, self.form)),
                _ => {
                    let catalog = self.document.catalog().clone().with("AcroForm", self.form);
                    self.changed.insert(self.document.catalog_id(), catalog);
                }
            }
        }
        for (id, dict) in self.changed {
            self.update.set(id, dict)?;
        }
        self.update.write()
    }
}

/// The template or the named page with this name.
fn named_page(document: &Document<'_>, name: &str) -> Result<PageInfo> {
    if let Some((_, page)) = document.templates()?.into_iter().find(|(known, _)| known == name) {
        return Ok(page);
    }
    let index = document.named_pages()?.into_iter().find(|(known, _)| known == name).map(|(_, index)| index);
    let page = match index {
        Some(index) => document.pages()?.into_iter().nth(index),
        None => None,
    };
    page.ok_or_else(|| err(format!("there is no template {name:?} (12.7.7)")))
}

/// Copies what the values of `dict` refer to from another document.
fn adopt_into(
    update: &mut IncrementalUpdate<'_, '_>,
    numbers: &mut BTreeMap<ObjectId, ObjectId>,
    source: Source<'_>,
    dict: &mut Dictionary,
) -> Result<()> {
    let get = |id: ObjectId| source.object(id);
    let mut found = Vec::new();
    dict.iter().for_each(|(_, value)| crate::builder::references(value, &mut found));
    for id in found {
        if let Entry::Vacant(entry) = numbers.entry(id) {
            let new = *entry.insert(update.allocate());
            let body = get(id)?.unwrap_or(IndirectBody::Object(Object::Null));
            define_copy(update, new, body, numbers, &get)?;
        }
    }
    dict.iter_mut().for_each(|(_, value)| crate::builder::renumber(value, numbers));
    Ok(())
}

/// A value of a file without references.
fn deep(file: &PdfFile<'_>, object: &Object, depth: usize) -> Result<Object> {
    match file.resolve(object)? {
        Object::Array(items) if depth < 4 => {
            Ok(Object::Array(items.iter().map(|o| deep(file, o, depth + 1)).collect::<Result<_>>()?))
        }
        other => Ok(other),
    }
}

/// Replaces a field in the `Fields` of submit-form and reset-form actions.
fn redirect(object: &mut Object, from: ObjectId, to: ObjectId, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match object {
        Object::Array(items) => {
            let mut found = false;
            items.iter_mut().for_each(|item| found |= redirect(item, from, to, depth + 1));
            found
        }
        Object::Dictionary(dict) => {
            let mut found = false;
            let is_action = dict.get_name("S").is_some_and(|s| *s == "SubmitForm" || *s == "ResetForm");
            for (key, value) in dict.iter_mut() {
                match value {
                    Object::Array(items) if is_action && *key == "Fields" => {
                        for item in items.iter_mut().filter(|item| item.as_reference() == Some(from)) {
                            *item = to.into();
                            found = true;
                        }
                    }
                    _ => found |= redirect(value, from, to, depth + 1),
                }
            }
            found
        }
        _ => false,
    }
}

/// What a field shows with the value that the form has. `None` for buttons.
fn shown(
    source: Source<'_>,
    field: &WidgetField,
    old: &Dictionary,
    value: &Object,
    resolve: &dyn Fn(&Object) -> Result<Object>,
) -> Result<Option<Shown>> {
    let file = source.document.file();
    let info = form_field(field, &field.dict);
    let bits = info.flags;
    let text = |object: &Object| match object {
        Object::String(s) => Ok(read_text_string(s.as_bytes())),
        _ => Ok(String::new()),
    };
    Ok(match info.field_type.as_ref().map(Name::as_bytes) {
        Some(b"Tx") => {
            let multiline = bits & flags::MULTILINE != 0;
            if bits & flags::RICH_TEXT != 0 {
                let rich = old.get("RV").map(resolve).transpose()?;
                if let Some(rich) = rich_text(file, rich.as_ref())? {
                    return Ok(Some(Shown::Rich(rich, multiline)));
                }
            }
            let value = text(value)?;
            let cells = field.dict.get_integer("MaxLen").and_then(|max| usize::try_from(max).ok());
            Some(match cells {
                Some(cells) if bits & flags::COMB != 0 => Shown::Comb(value, cells),
                _ if multiline => Shown::Paragraphs(value),
                _ => Shown::Line(value),
            })
        }
        Some(b"Ch") => {
            let options = choice_options(file, &info)?;
            let selected: Vec<String> = match value {
                Object::Array(items) => items.iter().map(text).collect::<Result<_>>()?,
                Object::Null => Vec::new(),
                one => vec![text(one)?],
            };
            // The value has the export values.
            let visible = |value: &String| {
                let option = options.iter().find(|o| o.export.as_ref() == Some(value));
                option.map_or_else(|| value.clone(), |o| o.text.clone())
            };
            let selected: Vec<String> = selected.iter().map(visible).collect();
            if bits & flags::COMBO != 0 {
                Some(Shown::Line(selected.into_iter().next().unwrap_or_default()))
            } else {
                let top = old.get_integer("TI").and_then(|top| usize::try_from(top).ok()).unwrap_or(0);
                let visible = options.into_iter().skip(top);
                Some(Shown::List(visible.map(|o| (o.text.clone(), selected.contains(&o.text))).collect()))
            }
        }
        _ => None,
    })
}

fn form_field(field: &WidgetField, dict: &Dictionary) -> FormField {
    FormField {
        name: field.name.clone(),
        id: field.id,
        dict: dict.clone(),
        field_type: dict.get_name("FT").cloned(),
        value: dict.get("V").cloned(),
        flags: dict.get_integer("Ff").unwrap_or(0),
        terminal: true,
        widgets: Vec::new(),
    }
}
