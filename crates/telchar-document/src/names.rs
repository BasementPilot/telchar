//! The name dictionary (ISO 32000-2 7.7.4) with its name trees, and named
//! pages and templates (12.7.7).

use crate::builder::{DocumentBuilder, PageBuilder};
use crate::content::{check_nesting, parse_content};
use crate::navigation::{build_tree, walk_tree};
use crate::reader::{Document, PageInfo};
use crate::signature::AllowedChanges;
use crate::structure::err;
use crate::tags::Push;
use telchar_file::{Access, IncrementalUpdate, Version};
use telchar_syntax::{
    Dictionary, Error, Name, Object, ObjectId, PdfString, Result, decode_text_string, encode_text_string,
};
use std::collections::{BTreeMap, BTreeSet};

/// A name tree of the name dictionary (Table 32).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameTree {
    /// `Dests`: named destinations.
    Destinations,
    /// `AP`: appearances of annotations.
    Appearances,
    /// `JavaScript`: scripts that run when the document is opened.
    Scripts,
    /// `Pages`: visible pages.
    Pages,
    /// `Templates`: invisible pages.
    Templates,
    /// `IDS`: digital identifiers of Web Capture content sets (deprecated).
    ContentSets,
    /// `URLS`: addresses of Web Capture content sets (deprecated).
    Urls,
    /// `EmbeddedFiles`: attached files.
    EmbeddedFiles,
    /// `AlternatePresentations` (deprecated).
    AlternatePresentations,
    /// `Renditions`: media.
    Renditions,
}

impl NameTree {
    /// All trees.
    pub const ALL: [Self; 10] = [
        Self::Destinations,
        Self::Appearances,
        Self::Scripts,
        Self::Pages,
        Self::Templates,
        Self::ContentSets,
        Self::Urls,
        Self::EmbeddedFiles,
        Self::AlternatePresentations,
        Self::Renditions,
    ];

    /// The entry in the name dictionary.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Destinations => "Dests",
            Self::Appearances => "AP",
            Self::Scripts => "JavaScript",
            Self::Pages => "Pages",
            Self::Templates => "Templates",
            Self::ContentSets => "IDS",
            Self::Urls => "URLS",
            Self::EmbeddedFiles => "EmbeddedFiles",
            Self::AlternatePresentations => "AlternatePresentations",
            Self::Renditions => "Renditions",
        }
    }
}

/// What the builder knows about names.
#[derive(Debug, Default)]
pub(crate) struct Names {
    /// Pages by index.
    pages: BTreeMap<Vec<u8>, usize>,
    /// Templates by index, and the name of each.
    pub(crate) templates: BTreeMap<Vec<u8>, usize>,
    appearances: BTreeMap<Vec<u8>, ObjectId>,
}

fn insert<T>(tree: &mut BTreeMap<Vec<u8>, T>, name: &str, value: T) -> Result<()> {
    let key = encode_text_string(name).as_bytes().to_vec();
    if name.is_empty() || tree.contains_key(&key) {
        return Err(err(format!("the name '{name}' is empty or used twice (7.9.6)")));
    }
    tree.insert(key, value);
    Ok(())
}

impl DocumentBuilder {
    /// Gives a page a name (`Pages`, 12.7.7), by which an action of a form
    /// can add it to another document.
    pub fn name_page(&mut self, name: &str, page: usize) -> Result<()> {
        insert(&mut self.names.pages, name, page)
    }

    /// Adds a template (`Templates`, 12.7.7): a page that is not shown, but
    /// which scripts and actions of a form can add to a document.
    ///
    /// A template has no tagged content, no parts of articles and no form
    /// fields, which would belong to a page that does not exist.
    pub fn add_template(&mut self, name: &str, page: PageBuilder) -> Result<()> {
        if self.version() < (Version { major: 1, minor: 3 }) {
            return Err(err("templates require PDF 1.3 (12.7.7)"));
        }
        page.check_template()?;
        let index = self.template_count();
        insert(&mut self.names.templates, name, index)?;
        self.finish_template(page)
    }

    /// Gives an appearance stream a name (`AP`, 7.7.4), for example for a
    /// button of another document. It is a form XObject from
    /// [`DocumentBuilder::add_form`].
    pub fn name_appearance(&mut self, name: &str, form: ObjectId) -> Result<()> {
        if self.object_dictionary(form)?.get_name("Subtype").is_none_or(|s| *s != "Form") {
            return Err(err(format!("{form} is not a form XObject (7.7.4)")));
        }
        insert(&mut self.names.appearances, name, form)
    }

    /// Writes the trees of this module.
    pub(crate) fn write_names(
        &mut self,
        pages: &[ObjectId],
        templates: &[ObjectId],
    ) -> Result<Vec<(&'static str, ObjectId)>> {
        let names = std::mem::take(&mut self.names);
        let of = |ids: &[ObjectId], index: usize| {
            ids.get(index).copied().ok_or_else(|| err(format!("the named page {index} does not exist (12.7.7)")))
        };
        let resolve = |tree: BTreeMap<Vec<u8>, usize>, ids: &[ObjectId]| {
            tree.into_iter().map(|(name, index)| Ok((name, of(ids, index)?))).collect::<Result<Vec<_>>>()
        };
        let trees = [
            (NameTree::Appearances, names.appearances.into_iter().collect()),
            (NameTree::Pages, resolve(names.pages, pages)?),
            (NameTree::Templates, resolve(names.templates, templates)?),
        ];
        let mut out = Vec::new();
        for (tree, entries) in trees {
            if !entries.is_empty() {
                let entries = entries.into_iter().map(|(k, v)| (Object::String(PdfString::literal(k)), v.into()));
                let root = build_tree(entries.collect(), false, &mut |d| self.add_object(d));
                out.push((tree.key(), self.add_object(root)));
            }
        }
        Ok(out)
    }
}

impl PageBuilder {
    /// States that the page was made from a named page or template
    /// (`TemplateInstantiated`, Table 31).
    pub fn set_template_name(&mut self, name: &str) -> Result<&mut Self> {
        self.set_entry("TemplateInstantiated", Name::new(name.as_bytes().to_vec())?)?;
        Ok(self)
    }
}

impl Document<'_> {
    /// The names and values in a tree of the name dictionary; empty if there
    /// is none. The encoding of names is not specified, but usually that of
    /// text strings ([`telchar_syntax::decode_text_string`]).
    pub fn name_tree(&self, tree: NameTree) -> Result<Vec<(Vec<u8>, Object)>> {
        self.walk_names(tree, &mut |_| {})
    }

    fn walk_names(&self, tree: NameTree, report: &mut dyn FnMut(String)) -> Result<Vec<(Vec<u8>, Object)>> {
        let names = self.resolved_dictionary(self.catalog(), "Names")?.unwrap_or_default();
        let Some(root) = names.get(tree.key()).filter(|o| **o != Object::Null) else { return Ok(Vec::new()) };
        let entries = walk_tree(self.file(), root, false, report)?;
        let key = |(key, value)| match key {
            Object::String(s) => Some((s.as_bytes().to_vec(), value)),
            _ => None,
        };
        Ok(entries.into_iter().filter_map(key).collect())
    }

    /// The named pages (12.7.7) with their indexes.
    pub fn named_pages(&self) -> Result<Vec<(String, usize)>> {
        let pages = self.pages()?;
        let mut out = Vec::new();
        for (name, value) in self.name_tree(NameTree::Pages)? {
            let name = decode_text_string(&name)?.text;
            let index = pages.iter().position(|p| Some(p.id) == value.as_reference());
            let index =
                index.ok_or_else(|| err(format!("the named page '{name}' is not in the page tree (12.7.7)")))?;
            out.push((name, index));
        }
        Ok(out)
    }

    /// The templates (12.7.7) with their names.
    pub fn templates(&self) -> Result<Vec<(String, PageInfo)>> {
        let mut out = Vec::new();
        for (name, value) in self.name_tree(NameTree::Templates)? {
            let name = decode_text_string(&name)?.text;
            let id =
                value.as_reference().ok_or_else(|| err(format!("the template '{name}' shall be a page (12.7.7)")))?;
            out.push((name, self.standalone_page(id)?));
        }
        Ok(out)
    }

    /// Makes a page from a template (12.7.7) and returns the new file. The
    /// page becomes the one with the index `position`, counted from 0.
    ///
    /// For signatures this is the same as filling in a form (12.8.2.2).
    /// Templates with form fields are not supported.
    pub fn instantiate_template(&self, name: &str, position: usize) -> Result<Vec<u8>> {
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
        if self.catalog().contains_key("DPartRoot") {
            return Err(Error::unsupported("14.12", "pages from templates in documents with document parts"));
        }
        let template = self.templates()?.into_iter().find(|(known, _)| known == name);
        let (_, template) = template.ok_or_else(|| err(format!("there is no template {name:?} (12.7.7)")))?;
        let pages = self.pages()?;
        if position > pages.len() {
            return Err(err(format!("the document has only {} pages", pages.len())));
        }
        let file = self.file();
        let mut update = IncrementalUpdate::new(file);
        let id = update.allocate();

        // The place in the page tree, which was found to be free of cycles.
        let neighbour = pages.get(position).or(pages.last());
        let root = self.catalog().get_reference("Pages");
        let parent = neighbour.map_or(root, |page| page.dict.get_reference("Parent"));
        let parent = parent.ok_or_else(|| err("the page tree has no root (7.7.3.2)"))?;
        let mut node = Some(parent);
        let mut inherited = BTreeSet::new();
        while let Some(current) = node {
            let mut dict = file.get_dictionary(current)?;
            node = dict.get_reference("Parent");
            inherited.extend(["CropBox", "Rotate"].into_iter().filter(|key| dict.contains_key(key)));
            dict.set("Count", dict.get_integer("Count").unwrap_or(0).saturating_add(1));
            if current == parent {
                let kids = file.resolve(dict.get("Kids").unwrap_or(&Object::Null))?;
                let mut kids = kids.as_array().unwrap_or_default().to_vec();
                let at = kids.iter().position(|o| o.as_reference() == neighbour.map(|n| n.id));
                let at = at.map_or(0, |at| if position < pages.len() { at } else { at + 1 });
                kids.insert(at, id.into());
                dict.set("Kids", Object::Array(kids));
            }
            update.set(current, dict)?;
        }

        let mut page = template.dict.clone();
        page.set("Type", Object::name("Page"));
        page.set("Parent", parent);
        page.set("TemplateInstantiated", Name::new(name.as_bytes().to_vec())?);
        if inherited.contains("CropBox") && !page.contains_key("CropBox") {
            page.set("CropBox", template.crop_box.to_object());
        }
        if inherited.contains("Rotate") && !page.contains_key("Rotate") {
            page.set("Rotate", template.rotate);
        }
        // An annotation belongs to one page only (12.5.2).
        let list = file.resolve(page.get("Annots").unwrap_or(&Object::Null))?;
        let mut copies: BTreeMap<ObjectId, ObjectId> = BTreeMap::from([(template.id, id)]);
        let mut annotations = Vec::new();
        for object in list.as_array().unwrap_or_default() {
            let dict = file.resolve(object)?.as_dictionary().cloned().unwrap_or_default();
            if dict.get_name("Subtype").is_some_and(|s| *s == "Widget") {
                return Err(Error::unsupported("12.7.7", "templates with form fields"));
            }
            let copy = update.allocate();
            if let Some(original) = object.as_reference() {
                copies.insert(original, copy);
            }
            annotations.push((copy, dict));
        }
        if !annotations.is_empty() {
            page.set("Annots", Object::Array(annotations.iter().map(|(id, _)| (*id).into()).collect()));
        }
        for (copy, mut dict) in annotations {
            for (_, value) in dict.iter_mut() {
                if let Some(other) = value.as_reference().and_then(|o| copies.get(&o)) {
                    *value = (*other).into();
                }
            }
            update.set(copy, dict)?;
        }
        update.set(id, page)?;
        update.write()
    }

    /// Checks the name dictionary except for the trees whose values are
    /// checked elsewhere: destinations, scripts and attached files.
    pub(crate) fn check_names(&self, pages: &[PageInfo], push: &mut Push<'_>) {
        let names = match self.resolved_dictionary(self.catalog(), "Names") {
            Ok(names) => names.unwrap_or_default(),
            Err(e) => return push("7.7.4", e.message),
        };
        let pages: BTreeSet<ObjectId> = pages.iter().map(|p| p.id).collect();
        for tree in NameTree::ALL {
            let key = tree.key();
            let mut notes = Vec::new();
            let entries = self.walk_names(tree, &mut |note| notes.push(note));
            notes.into_iter().for_each(|note| push("7.9.6", format!("{key}: {note}")));
            let checked = matches!(tree, NameTree::Destinations | NameTree::Scripts);
            let entries = match entries {
                Ok(entries) if !checked => entries,
                // Reported with the attachments.
                Err(_) if checked || tree == NameTree::EmbeddedFiles => continue,
                Err(e) => {
                    push("7.9.6", format!("{key}: {}", e.message));
                    continue;
                }
                _ => continue,
            };
            for (name, value) in entries {
                let is_utf16 = name.starts_with(&[0xFE, 0xFF]);
                let place = decode_text_string(&name).map_or_else(|e| e.message, |t| t.text);
                if tree == NameTree::Renditions && !is_utf16 {
                    push("7.7.4", format!("the name '{place}' in Renditions shall have the encoding UTF-16BE"));
                }
                if let Err(message) = self.check_named(tree, &value, &pages) {
                    push(
                        if matches!(tree, NameTree::Pages | NameTree::Templates) { "12.7.7" } else { "7.7.4" },
                        format!("'{place}' in {key} {message}"),
                    );
                }
            }
        }
        // Extensions add names of their own, which are second-class names.
        for (key, _) in names.iter() {
            let known = NameTree::ALL.iter().any(|t| *key == t.key());
            let name = key.as_bytes();
            if !known && !name.iter().any(|b| matches!(b, b'_' | b':')) && !name.starts_with(b"XX") {
                push("7.7.4", format!("{key:?} is not an entry of the name dictionary (Table 32)"));
            }
        }
    }

    /// Checks the value of a name.
    fn check_named(
        &self,
        tree: NameTree,
        value: &Object,
        pages: &BTreeSet<ObjectId>,
    ) -> std::result::Result<(), String> {
        let body = match value.as_reference().map(|id| self.file().get(id)) {
            Some(Ok(Some(body))) => body,
            Some(Ok(None)) => Object::Null.into(),
            Some(Err(e)) => return Err(e.message),
            None => value.clone().into(),
        };
        let dict = body.dictionary().cloned().unwrap_or_default();
        let is_stream = body.as_stream().is_some();
        let has_name =
            |key: &str, names: &[&str]| dict.get_name(key).is_some_and(|n| names.iter().any(|name| *n == **name));
        let message = match tree {
            NameTree::Appearances if !is_stream || !has_name("Subtype", &["Form"]) => "shall be an appearance stream",
            NameTree::Pages if value.as_reference().is_none_or(|id| !pages.contains(&id)) => {
                "shall be a page of the page tree"
            }
            NameTree::Templates => return self.check_template(value, &dict),
            NameTree::ContentSets if !dict.has_type("SpiderContentSet") => "shall be a content set",
            NameTree::Urls if dict.is_empty() && body.as_object().and_then(Object::as_array).is_none() => {
                "shall be content sets"
            }
            NameTree::EmbeddedFiles
                if !self
                    .resolved_dictionary(&dict, "EF")
                    .is_ok_and(|ef| ef.is_some_and(|ef| ef.contains_key("F") || ef.contains_key("UF"))) =>
            {
                "shall be the specification of an embedded file with EF"
            }
            NameTree::AlternatePresentations if !dict.has_type("SlideShow") => "shall be a slideshow",
            NameTree::Renditions if !has_name("S", &["MR", "SR"]) => "shall be a rendition",
            _ => return Ok(()),
        };
        Err(message.to_owned())
    }

    fn check_template(&self, value: &Object, dict: &Dictionary) -> std::result::Result<(), String> {
        let id = value.as_reference().ok_or("shall be a page")?;
        if !dict.has_type("Template") {
            return Err("shall have Type Template".to_owned());
        }
        for key in ["Parent", "B"] {
            if dict.contains_key(key) {
                return Err(format!("shall have no {key} entry"));
            }
        }
        // Templates are not among the pages, whose content is checked.
        let page = self.standalone_page(id).map_err(|e| format!("is not valid: {}", e.message))?;
        self.page_content(&page)
            .and_then(|data| parse_content(&data))
            .and_then(|operations| check_nesting(&operations))
            .map_err(|e| format!("has invalid content: {e}"))
    }
}
