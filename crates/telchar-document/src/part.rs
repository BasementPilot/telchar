//! Document parts (ISO 32000-2 14.12): the hierarchy of the documents and
//! sections in a file, with metadata for production, for example the letters
//! to many recipients in one print job.
//!
//! ```
//! use telchar_document::{Document, DocumentBuilder, DocumentPart, PageBuilder, Rect};
//!
//! let mut doc = DocumentBuilder::new();
//! for _ in 0..3 {
//!     doc.add_page(PageBuilder::new(Rect::a5()))?;
//! }
//! let job = doc.add_part(None, DocumentPart::group())?;
//! doc.add_part(Some(job), DocumentPart::pages(0..2).with_entry("Recipient", "Jane"))?;
//! doc.add_part(Some(job), DocumentPart::pages(2..3).with_entry("Recipient", "Joe"))?;
//! let bytes = doc.finish()?;
//!
//! let read = Document::open(&bytes)?;
//! let parts = read.document_parts()?.unwrap().parts;
//! assert_eq!(parts[2].pages, 2..3);
//! # assert!(read.check().is_empty());
//! # Ok::<(), telchar_syntax::Error>(())
//! ```

use crate::attachment::FileId;
use crate::builder::DocumentBuilder;
use crate::metadata::Metadata;
use crate::navigation::Targets;
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use crate::tags::Push;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use telchar_file::Version;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, PdfDate, Result, Stream, encode_text_string};

/// Upper bound on the nesting of metadata and parts, against malicious files.
const MAX_DEPTH: usize = 64;
/// Upper bound on the values in the metadata of one part.
const MAX_VALUES: usize = 100_000;

/// Identifies a document part that was added to a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PartId(pub(crate) ObjectId);

/// A value in the metadata of a document part (14.12.4.2).
#[derive(Debug, Clone, PartialEq)]
pub enum PartValue {
    /// Text.
    Text(String),
    /// A date.
    Date(PdfDate),
    /// An integer.
    Integer(i64),
    /// A real number.
    Real(f64),
    /// A boolean.
    Boolean(bool),
    /// Several values.
    Array(Vec<PartValue>),
    /// Named values. The names follow the same rules as those of
    /// [`DocumentPart::with_entry`].
    Dictionary(Vec<(String, PartValue)>),
}

impl From<&str> for PartValue {
    fn from(v: &str) -> Self {
        Self::Text(v.into())
    }
}

impl From<String> for PartValue {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}

impl From<i64> for PartValue {
    fn from(v: i64) -> Self {
        Self::Integer(v)
    }
}

impl From<f64> for PartValue {
    fn from(v: f64) -> Self {
        Self::Real(v)
    }
}

impl From<bool> for PartValue {
    fn from(v: bool) -> Self {
        Self::Boolean(v)
    }
}

impl From<PdfDate> for PartValue {
    fn from(v: PdfDate) -> Self {
        Self::Date(v)
    }
}

impl PartValue {
    fn write(&self, depth: usize) -> Result<Object> {
        if depth > MAX_DEPTH {
            return Err(err("the metadata of a document part is nested too deeply"));
        }
        Ok(match self {
            Self::Text(text) => encode_text_string(text).into(),
            Self::Date(date) => date.to_pdf_string().into(),
            Self::Integer(v) => (*v).into(),
            Self::Real(v) if !v.is_finite() => return Err(err("numbers in metadata shall be finite")),
            Self::Real(v) => Object::Real(*v),
            Self::Boolean(v) => (*v).into(),
            Self::Array(items) => Object::Array(items.iter().map(|v| v.write(depth + 1)).collect::<Result<_>>()?),
            Self::Dictionary(entries) => dictionary(entries, depth + 1)?.into(),
        })
    }
}

fn dictionary(entries: &[(String, PartValue)], depth: usize) -> Result<Dictionary> {
    let mut d = Dictionary::new();
    for (key, value) in entries {
        if !is_xml_name(key) {
            return Err(err(format!("{key:?} is not an XML name (14.12.4.2)")));
        }
        let key = Name::new(key.clone().into_bytes())?;
        if d.get_bytes(key.as_bytes()).is_some() {
            return Err(err(format!("the metadata has two values for {:?}", String::from_utf8_lossy(key.as_bytes()))));
        }
        d.insert(key, value.write(depth)?);
    }
    Ok(d)
}

/// `NameStartChar` of XML 1.0 (2.3).
fn starts_xml_name(c: char) -> bool {
    matches!(c, ':' | 'A'..='Z' | '_' | 'a'..='z' | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}' | '\u{200D}' | '\u{2070}'..='\u{218F}'
        | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}'
        | '\u{10000}'..='\u{EFFFF}')
}

/// `Nmtoken` of XML 1.0: like a name, but with any name character first.
fn is_xml_name_token(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| {
            starts_xml_name(c)
                || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}' | '\u{2040}')
        })
}

/// `Name` of XML 1.0, which is also a name token.
pub(crate) fn is_xml_name(name: &str) -> bool {
    is_xml_name_token(name) && name.chars().next().is_some_and(starts_xml_name)
}

/// A document part (Table 409): either pages that follow each other, or a
/// group of other parts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DocumentPart {
    pages: Option<Range<usize>>,
    entries: Vec<(String, PartValue)>,
    metadata: Option<Metadata>,
    files: Vec<FileId>,
    /// The object of an existing part, and its other entries.
    pub(crate) existing: Option<(ObjectId, Dictionary)>,
}

impl DocumentPart {
    /// A part that consists of other parts.
    #[must_use]
    pub fn group() -> Self {
        Self::default()
    }

    /// A part that consists of these pages, given by their indices.
    #[must_use]
    pub fn pages(pages: Range<usize>) -> Self {
        Self { pages: Some(pages), ..Self::default() }
    }

    /// Replaces the pages of a part of an existing document; see
    /// [`DocumentEditor::part`](crate::DocumentEditor::part).
    #[must_use]
    pub fn with_pages(mut self, pages: Range<usize>) -> Self {
        self.pages = Some(pages);
        self
    }

    /// Adds an entry to the document part metadata (`DPM`), which tells the
    /// production system about this part alone. The name shall be an XML
    /// name: letters, digits, `-`, `.`, `_` and `:`, not beginning with a
    /// digit, `-` or `.`.
    #[must_use]
    pub fn with_entry(mut self, name: impl Into<String>, value: impl Into<PartValue>) -> Self {
        self.entries.push((name.into(), value.into()));
        self
    }

    /// Sets a metadata stream (XMP) for this part.
    #[must_use]
    pub fn with_metadata(mut self, metadata: Metadata) -> Self {
        self.metadata = Some(metadata);
        self
    }

    /// Associates a file with the part (14.13.8), such as its source.
    #[must_use]
    pub fn with_file(mut self, file: FileId) -> Self {
        self.files.push(file);
        self
    }
}

#[derive(Debug)]
struct PartNode {
    id: ObjectId,
    level: usize,
    children: Vec<usize>,
    part: DocumentPart,
}

/// The document parts of a document that is being built.
#[derive(Debug, Default)]
pub(crate) struct Parts {
    /// The root first.
    nodes: Vec<PartNode>,
    level_names: Vec<String>,
    record_level: Option<usize>,
    /// Objects of the existing document that is being changed.
    pub(crate) existing: BTreeSet<ObjectId>,
}

impl Parts {
    pub(crate) fn is_used(&self) -> bool {
        !self.nodes.is_empty() || self.record_level.is_some() || !self.level_names.is_empty()
    }

    /// The parts, and whether they have pages, for actions.
    pub(crate) fn known(&self) -> BTreeMap<PartId, bool> {
        self.nodes.iter().map(|n| (PartId(n.id), n.part.pages.is_some())).collect()
    }
}

impl DocumentBuilder {
    /// Adds a document part to a group, after the parts that the group has
    /// already. The first part is the whole document and has no parent.
    ///
    /// If a document has parts, then each page shall belong to exactly one,
    /// and the parts shall have the order of the pages (14.12.3).
    pub fn add_part(&mut self, parent: Option<PartId>, part: DocumentPart) -> Result<PartId> {
        if self.version() < Version::PDF_2_0 {
            return Err(err("document parts require PDF 2.0 (14.12)"));
        }
        let parent = match parent {
            None if self.parts.nodes.is_empty() => None,
            None => return Err(err("only the first document part has no parent (Table 408)")),
            Some(PartId(id)) => {
                let index = self.parts.nodes.iter().position(|n| n.id == id);
                let index = index.ok_or_else(|| err("the parent part was not added to this document"))?;
                if self.parts.nodes[index].part.pages.is_some() {
                    return Err(err("a document part has pages or other parts, not both (Table 409)"));
                }
                Some(index)
            }
        };
        if part.pages.as_ref().is_some_and(Range::is_empty) {
            return Err(err("a document part needs at least one page (14.12.2)"));
        }
        let level = parent.map_or(0, |p| self.parts.nodes[p].level + 1);
        if level >= MAX_DEPTH {
            return Err(err("document parts are nested too deeply"));
        }
        let id = match &part.existing {
            None => self.reserve(),
            Some((id, _)) if self.parts.existing.contains(id) && self.parts.nodes.iter().all(|n| n.id != *id) => *id,
            Some(_) => return Err(err("the document part is used already, or belongs to another document")),
        };
        if let Some(parent) = parent {
            let index = self.parts.nodes.len();
            self.parts.nodes[parent].children.push(index);
        }
        self.parts.nodes.push(PartNode { id, level, children: Vec::new(), part });
        Ok(PartId(id))
    }

    /// Names the levels of the document parts, beginning with the one for
    /// the whole document (`NodeNameList`). The names shall be XML names.
    pub fn set_part_level_names<S: Into<String>>(&mut self, names: impl IntoIterator<Item = S>) -> &mut Self {
        self.parts.level_names = names.into_iter().map(Into::into).collect();
        self
    }

    /// States on which level the parts are separate documents, for example
    /// the letters to different recipients (`RecordLevel`). The level of the
    /// whole document is 0.
    pub fn set_record_level(&mut self, level: usize) -> &mut Self {
        self.parts.record_level = Some(level);
        self
    }

    /// Writes the parts and returns the part of each page.
    pub(crate) fn write_parts(&mut self, targets: Targets<'_>, catalog: &mut Dictionary) -> Result<Vec<ObjectId>> {
        let parts = std::mem::take(&mut self.parts);
        let Some(root) = parts.nodes.first() else {
            if parts.record_level.is_some() || !parts.level_names.is_empty() {
                return Err(err("levels of document parts were given, but there are no parts"));
            }
            return Ok(Vec::new());
        };
        let levels = parts.nodes.iter().map(|n| n.level + 1).max().unwrap_or(0);
        let part_root = self.reserve();
        let mut d = Dictionary::new().with("Type", Object::name("DPartRoot")).with("DPartRootNode", root.id);
        if let Some(level) = parts.record_level {
            if level >= levels {
                return Err(err(format!("the record level {level} does not exist: the parts have {levels} levels")));
            }
            d.set("RecordLevel", level);
        }
        if !parts.level_names.is_empty() {
            if parts.level_names.len() != levels {
                return Err(err(format!("the {levels} levels of document parts need as many names (Table 408)")));
            }
            if let Some(wrong) = parts.level_names.iter().find(|n| !is_xml_name(n)) {
                return Err(err(format!("{wrong:?} is not an XML name (Table 408)")));
            }
            let names = parts.level_names.iter().map(|n| Ok(Name::new(n.clone().into_bytes())?.into()));
            d.set("NodeNameList", Object::Array(names.collect::<Result<_>>()?));
        }
        self.set_object(part_root, d)?;
        catalog.set("DPartRoot", part_root);

        // Depth first, as the pages shall be in that order.
        let mut owners: Vec<ObjectId> = Vec::with_capacity(targets.pages.len());
        let mut stack = vec![(0usize, part_root)];
        while let Some((index, parent)) = stack.pop() {
            let node = &parts.nodes[index];
            let mut d = node.part.existing.as_ref().map(|(_, entries)| entries.clone()).unwrap_or_default();
            d.set("Type", Object::name("DPart"));
            d.set("Parent", parent);
            if let Some(pages) = &node.part.pages {
                if pages.start != owners.len() {
                    return Err(err(format!(
                        "the document part with the pages {pages:?} shall begin with page index {} (14.12.3)",
                        owners.len()
                    )));
                }
                let last = pages.end - 1;
                d.set("Start", targets.page(pages.start)?);
                if last > pages.start {
                    d.set("End", targets.page(last)?);
                }
                targets.page(last)?;
                owners.resize(pages.end, node.id);
            } else {
                if node.children.is_empty() {
                    return Err(err("a group of document parts shall not be empty (Table 409)"));
                }
                let children = node.children.iter().map(|&c| parts.nodes[c].id.into()).collect();
                d.set("DParts", Object::Array(vec![Object::Array(children)]));
                stack.extend(node.children.iter().rev().map(|&c| (c, node.id)));
            }
            if !node.part.entries.is_empty() {
                let mut metadata = d.get_dictionary("DPM").cloned().unwrap_or_default();
                for (key, value) in dictionary(&node.part.entries, 0)?.iter() {
                    metadata.insert(key.clone(), value.clone());
                }
                d.set("DPM", metadata);
            }
            if !node.part.files.is_empty() {
                let mut files = d.get_array("AF").map(<[Object]>::to_vec).unwrap_or_default();
                if let Object::Array(added) = self.associations(&node.part.files)? {
                    files.extend(added);
                }
                d.set("AF", Object::Array(files));
            }
            if let Some(metadata) = &node.part.metadata {
                let dict = crate::metadata_reader::stream_entries();
                d.set("Metadata", self.add_object(Stream::new(dict, metadata.to_xmp().into_bytes())));
            }
            self.set_object(node.id, d)?;
        }
        if owners.len() != targets.pages.len() {
            return Err(err(format!("page index {} belongs to no document part (14.12.2)", owners.len())));
        }
        Ok(owners)
    }
}

/// A document part of an existing document.
#[derive(Debug, Clone, PartialEq)]
pub struct PartInfo {
    /// The DPart dictionary.
    pub id: ObjectId,
    /// The level in the hierarchy; 0 for the whole document.
    pub level: usize,
    /// The index of the parent in [`PartTree::parts`].
    pub parent: Option<usize>,
    /// Whether the part consists of other parts.
    pub is_group: bool,
    /// The indices of the pages, of a group those of all its parts.
    pub pages: Range<usize>,
    /// The document part metadata (`DPM`), which may contain references.
    pub metadata: Dictionary,
    /// The dictionary, for example for [`Document::associated_files`].
    pub dict: Dictionary,
}

/// The document parts of an existing document.
#[derive(Debug, Clone, PartialEq)]
pub struct PartTree {
    /// The level on which the parts are separate documents.
    pub record_level: Option<usize>,
    /// The names of the levels, if they have names.
    pub level_names: Vec<String>,
    /// The parts, each group before its parts, in the order of the pages.
    pub parts: Vec<PartInfo>,
}

impl Document<'_> {
    /// The document parts (14.12), or `None` if the document has none. Fails
    /// if they do not form a tree or their pages are unclear.
    pub fn document_parts(&self) -> Result<Option<PartTree>> {
        let pages = self.pages()?;
        self.read_parts(&pages, &mut |_, _| {})
    }

    /// Reads the parts and reports problems that do not prevent it.
    fn read_parts(&self, pages: &[PageInfo], push: &mut Push<'_>) -> Result<Option<PartTree>> {
        let file = self.file();
        let mut report = |message: String| push("14.12", message);
        let Some(root) = self.catalog().get("DPartRoot") else { return Ok(None) };
        let Some(root_id) = root.as_reference() else {
            return Err(err("DPartRoot shall be an indirect reference (14.12.2)"));
        };
        let root = file.get_dictionary(root_id)?;
        let first = root.get_reference("DPartRootNode");
        let first = first.ok_or_else(|| err("DPartRootNode shall be an indirect reference (Table 408)"))?;
        if root.contains_key("Type") && !root.has_type("DPartRoot") {
            report("the Type of the DPartRoot dictionary shall be DPartRoot (Table 408)".into());
        }
        let indices: BTreeMap<ObjectId, usize> = pages.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        let mut parts: Vec<PartInfo> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![(first, None::<usize>)];
        while let Some((id, parent)) = stack.pop() {
            if !seen.insert(id) {
                return Err(err(format!("document part {id} has more than one parent (14.12.2)")));
            }
            let level = parent.map_or(0, |p| parts[p].level + 1);
            if level >= MAX_DEPTH {
                return Err(err("document parts are nested too deeply"));
            }
            let dict = file.get_dictionary(id)?;
            if dict.contains_key("Type") && !dict.has_type("DPart") {
                report(format!("the Type of document part {id} shall be DPart (Table 409)"));
            }
            if dict.get_reference("Parent") != Some(parent.map_or(root_id, |p| parts[p].id)) {
                report(format!("Parent of document part {id} is wrong (Table 409)"));
            }
            let page = |key: &str| -> Result<usize> {
                let index = dict.get_reference(key).and_then(|page| indices.get(&page));
                index.copied().ok_or_else(|| err(format!("{key} of document part {id} shall be a page (Table 409)")))
            };
            let groups = self.entry_of(&dict, "DParts")?;
            let range = match (&groups, dict.contains_key("Start")) {
                (Some(_), true) => {
                    return Err(err(format!("document part {id} has both DParts and Start (Table 409)")));
                }
                (None, false) => {
                    return Err(err(format!("document part {id} has neither DParts nor Start (Table 409)")));
                }
                (None, true) => {
                    let start = page("Start")?;
                    let end = if dict.contains_key("End") { page("End")? } else { start };
                    if end < start {
                        return Err(err(format!("the pages of document part {id} are in the wrong order (14.12.3)")));
                    }
                    if end == start && dict.contains_key("End") {
                        report(format!("document part {id} with one page shall not have End (Table 409)"));
                    }
                    start..end + 1
                }
                // The pages of groups are known at the end.
                (Some(_), false) => 0..0,
            };
            if groups.is_some() && dict.contains_key("End") {
                report(format!("document part {id} has End without Start (Table 409)"));
            }
            let index = parts.len();
            if let Some(groups) = &groups {
                let bad = || err(format!("DParts of document part {id} shall be an array of arrays (Table 409)"));
                let mut children = Vec::new();
                for group in groups.as_array().ok_or_else(bad)? {
                    for child in file.resolve(group)?.as_array().ok_or_else(bad)? {
                        children.push((child.as_reference().ok_or_else(bad)?, Some(index)));
                    }
                }
                if children.is_empty() {
                    report(format!("DParts of document part {id} shall not be empty (Table 409)"));
                }
                stack.extend(children.into_iter().rev());
            }
            let metadata = self.resolved_dictionary(&dict, "DPM")?.unwrap_or_default();
            parts.push(PartInfo { id, level, parent, is_group: groups.is_some(), pages: range, metadata, dict });
        }
        // Children follow their parents.
        for index in (0..parts.len()).rev() {
            let range = parts[index].pages.clone();
            if let Some(parent) = parts[index].parent
                && !range.is_empty()
            {
                let pages = &mut parts[parent].pages;
                *pages = if pages.start == pages.end {
                    range
                } else {
                    range.start.min(pages.start)..range.end.max(pages.end)
                };
            }
        }
        let record_level = match self.entry_of(&root, "RecordLevel")? {
            None => None,
            Some(level) => match level.as_integer().and_then(|l| usize::try_from(l).ok()) {
                Some(level) if parts.iter().any(|p| p.level == level) => Some(level),
                _ => {
                    report("RecordLevel shall be a level of the document parts (Table 408)".into());
                    None
                }
            },
        };
        let mut level_names = Vec::new();
        if let Some(names) = self.entry_of(&root, "NodeNameList")? {
            let levels = parts.iter().map(|p| p.level + 1).max().unwrap_or(0);
            let names = names.as_array().unwrap_or_default();
            for name in names {
                let name = file.resolve(name)?;
                let name = name.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
                level_names.push(name.unwrap_or_default());
            }
            if names.len() != levels || !level_names.iter().all(|n| is_xml_name_token(n)) {
                report(format!("NodeNameList shall have an XML name for each of the {levels} levels (Table 408)"));
            }
        }
        Ok(Some(PartTree { record_level, level_names, parts }))
    }

    fn entry_of(&self, dict: &Dictionary, key: &str) -> Result<Option<Object>> {
        let value = dict.get(key).map(|o| self.file().resolve(o)).transpose()?;
        Ok(value.filter(|v| *v != Object::Null))
    }

    pub(crate) fn check_parts(&self, pages: &[PageInfo], push: &mut Push<'_>) {
        let tree = match self.read_parts(pages, push) {
            Ok(tree) => tree,
            Err(e) => return push("14.12", e.message),
        };
        let parts = tree.map(|t| t.parts).unwrap_or_default();
        // The part of each page, and the order of the pages.
        let mut owners: Vec<Option<ObjectId>> = vec![None; pages.len()];
        let mut next = 0;
        for part in parts.iter().filter(|p| !p.is_group) {
            if part.pages.start < next {
                push(
                    "14.12.3",
                    format!("the pages of document part {} are in an earlier part or not in order", part.id),
                );
            }
            next = next.max(part.pages.end);
            owners[part.pages.clone()].fill(Some(part.id));
        }
        for (page, owner) in pages.iter().zip(&owners) {
            if owner.is_none() && !parts.is_empty() {
                push("14.12.2", format!("page {} belongs to no document part", page.id));
            }
            if page.dict.get("DPart").and_then(Object::as_reference) != *owner
                || page.dict.contains_key("DPart") && owner.is_none()
            {
                push("14.12.3", format!("DPart of page {} shall be the document part of the page", page.id));
            }
        }
        for part in &parts {
            if let Err(e) = self.check_part_metadata(&part.metadata) {
                push("14.12.4.2", format!("DPM of document part {}: {}", part.id, e.message));
            }
            if let Some(metadata) = part.dict.get("Metadata") {
                let stream = metadata.as_reference().and_then(|id| self.file().get(id).ok().flatten());
                if !matches!(stream, Some(IndirectBody::Stream(s)) if s.dict.has_type("Metadata")) {
                    push("14.12.4.1", format!("Metadata of document part {} shall be a metadata stream", part.id));
                }
            }
            // With one of these entries, all objects are checked anyway.
            if part.dict.contains_key("AF") && !["Type", "Subtype", "S"].iter().any(|k| part.dict.contains_key(k)) {
                self.check_associations(&format!("AF of object {}", part.id), part.dict.get("AF"), push);
            }
        }
    }

    /// The names and types of 14.12.4.2.
    fn check_part_metadata(&self, metadata: &Dictionary) -> Result<()> {
        let mut stack = vec![(Object::Dictionary(metadata.clone()), 0)];
        let mut count = 0;
        while let Some((value, depth)) = stack.pop() {
            count += 1;
            if depth > MAX_DEPTH || count > MAX_VALUES {
                return Err(err("the metadata is nested too deeply or too large"));
            }
            match self.file().resolve(&value)? {
                Object::String(_) | Object::Boolean(_) | Object::Integer(_) | Object::Real(_) => {}
                Object::Array(items) => stack.extend(items.into_iter().map(|v| (v, depth + 1))),
                Object::Dictionary(d) => {
                    for (key, value) in d.iter() {
                        if !std::str::from_utf8(key.as_bytes()).is_ok_and(is_xml_name_token) {
                            let key = String::from_utf8_lossy(key.as_bytes()).into_owned();
                            return Err(err(format!("the key {key:?} is not an XML name")));
                        }
                        stack.push((value.clone(), depth + 1));
                    }
                }
                _ => return Err(err("values shall be strings, numbers, booleans, arrays or dictionaries")),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_names() {
        for name in ["a", "_a-1.b", "dc:title", "Größe", "名前"] {
            assert!(is_xml_name(name), "{name}");
        }
        for name in ["", "1a", "-a", ".a", "a b", "a/b", "a\u{D7}", "a\u{2019}"] {
            assert!(!is_xml_name(name), "{name}");
        }
        assert!(is_xml_name_token("1a") && is_xml_name_token("-a"));
        assert!(!is_xml_name_token("") && !is_xml_name_token("a b"));
    }
}
