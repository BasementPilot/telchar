//! The name dictionary (ISO 32000-2 7.7.4) with its name trees, and named
//! pages and templates (12.7.7).

use crate::builder::{DocumentBuilder, PageBuilder};
use crate::content::{check_nesting, parse_content};
use crate::media::utf16;
use crate::navigation::{build_tree, walk_tree, walk_unsorted};
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use crate::tags::Push;
use telchar_file::Version;
use telchar_syntax::{Dictionary, Name, Object, ObjectId, PdfString, Result, decode_text_string, encode_text_string};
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
    renditions: BTreeMap<Vec<u8>, ObjectId>,
}

impl Names {
    /// Names a rendition. Table 32 requires the encoding UTF-16BE.
    pub(crate) fn add_rendition(&mut self, name: &str, rendition: ObjectId) -> Result<()> {
        let key = utf16(name).as_bytes().to_vec();
        if name.is_empty() || self.renditions.contains_key(&key) {
            return Err(err(format!("the name '{name}' of a rendition is empty or used twice (7.9.6)")));
        }
        self.renditions.insert(key, rendition);
        Ok(())
    }

    /// Whether a rendition has a name.
    pub(crate) fn has_renditions(&self) -> bool {
        !self.renditions.is_empty()
    }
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
    /// A template has no tagged content and no parts of articles, which would
    /// belong to a page that does not exist. Its form fields are from
    /// [`DocumentBuilder::add_template_field`].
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
            (NameTree::Renditions, names.renditions.into_iter().collect()),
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

fn string_keys(entries: Vec<(Object, Object)>) -> Vec<(Vec<u8>, Object)> {
    let key = |(key, value)| match key {
        Object::String(s) => Some((s.as_bytes().to_vec(), value)),
        _ => None,
    };
    entries.into_iter().filter_map(key).collect()
}

impl Document<'_> {
    /// The names and values in a tree of the name dictionary; empty if there
    /// is none. The encoding of names is not specified, but usually that of
    /// text strings ([`telchar_syntax::decode_text_string`]).
    pub fn name_tree(&self, tree: NameTree) -> Result<Vec<(Vec<u8>, Object)>> {
        self.walk_names(tree, &mut |_| {})
    }

    /// [`Document::name_tree`] in the order of the file, which can be wrong.
    pub(crate) fn name_tree_unsorted(&self, tree: NameTree) -> Result<Vec<(Vec<u8>, Object)>> {
        let names = self.resolved_dictionary(self.catalog(), "Names")?.unwrap_or_default();
        let Some(root) = names.get(tree.key()).filter(|o| **o != Object::Null) else { return Ok(Vec::new()) };
        Ok(string_keys(walk_unsorted(self.file(), root, false, &mut |_| {})?))
    }

    fn walk_names(&self, tree: NameTree, report: &mut dyn FnMut(String)) -> Result<Vec<(Vec<u8>, Object)>> {
        let names = self.resolved_dictionary(self.catalog(), "Names")?.unwrap_or_default();
        let Some(root) = names.get(tree.key()).filter(|o| **o != Object::Null) else { return Ok(Vec::new()) };
        let entries = walk_tree(self.file(), root, false, report)?;
        Ok(string_keys(entries))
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
                // Other errors are reported with the attachments.
                Err(_) if checked || (tree == NameTree::EmbeddedFiles && self.attachments().is_err()) => continue,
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
