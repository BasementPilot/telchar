//! Reference XObjects (ISO 32000-2 8.10.4): form XObjects that stand for a
//! page of another PDF file.
//!
//! The form itself is the proxy, which programs show that do not support
//! such references or do not have the other file. Most programs do not.

use crate::attachment::{FileEntry, FileId};
use crate::builder::DocumentBuilder;
use crate::reader::Document;
use crate::tags::Push;
use std::collections::BTreeMap;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, Object, ObjectId, PdfString, Result, decode_text_string, encode_text_string,
};

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// The page of the other file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportedPage {
    /// The position in the document; the first page is 0.
    Index(u32),
    /// The page label (12.4.2).
    Label(String),
}

/// The target of a reference XObject, for
/// [`FormBuilder::set_reference`](crate::FormBuilder::set_reference).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageReference {
    file: FileId,
    page: ImportedPage,
    id: Option<[Vec<u8>; 2]>,
}

impl PageReference {
    /// A page of a file from [`DocumentBuilder::add_file`], which can be
    /// embedded or external.
    #[must_use]
    pub fn new(file: FileId, page: ImportedPage) -> Self {
        Self { file, page, id: None }
    }

    /// Adds the identifier of the target (14.4), so that readers can find
    /// out whether a file is the right one, and has changed since.
    #[must_use]
    pub fn with_identifier_of(mut self, target: &Document<'_>) -> Self {
        self.id = identifier(target);
        self
    }

    pub(crate) fn write(&self, doc: &DocumentBuilder) -> Result<Dictionary> {
        if doc.object(self.file.object()).is_none() {
            return Err(bad("the file of a reference XObject is not in this document (Table 95)"));
        }
        let page = match &self.page {
            ImportedPage::Index(index) => Object::Integer(i64::from(*index)),
            ImportedPage::Label(label) => encode_text_string(label).into(),
        };
        let mut d = Dictionary::new().with("F", self.file.object()).with("Page", page);
        if let Some(id) = &self.id {
            d.set("ID", Object::Array(id.iter().map(|part| PdfString::hex(part.clone()).into()).collect()));
        }
        Ok(d)
    }
}

/// The file identifier of a document.
fn identifier(doc: &Document<'_>) -> Option<[Vec<u8>; 2]> {
    let id = doc.file().resolve(doc.file().trailer().get("ID")?).ok()?;
    strings(doc, &id)
}

fn strings(doc: &Document<'_>, object: &Object) -> Option<[Vec<u8>; 2]> {
    let part = |o: &Object| match doc.file().resolve(o) {
        Ok(Object::String(s)) => Some(s.as_bytes().to_vec()),
        _ => None,
    };
    match object.as_array()? {
        [first, second] => Some([part(first)?, part(second)?]),
        _ => None,
    }
}

/// Whether a file is the target of a reference (14.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TargetMatch {
    /// It is, in the version that the reference was made for.
    Same,
    /// It is another version of the file. The page may have changed or be at
    /// another place.
    Changed,
    /// It is another file.
    Different,
    /// The reference or the file has no identifier.
    Unknown,
}

/// The target of a reference XObject in a file.
#[derive(Debug, Clone)]
pub struct PageReferenceInfo {
    /// The file; [`Document::file_data`] returns it if it is embedded.
    pub file: FileEntry,
    /// The page.
    pub page: ImportedPage,
    /// The identifier of the file.
    pub id: Option<[Vec<u8>; 2]>,
}

impl PageReferenceInfo {
    /// Compares the identifier with that of a document.
    #[must_use]
    pub fn matches(&self, target: &Document<'_>) -> TargetMatch {
        match (&self.id, identifier(target)) {
            (Some(expected), Some(found)) if expected[0] != found[0] => TargetMatch::Different,
            (Some(expected), Some(found)) if expected[1] != found[1] => TargetMatch::Changed,
            (Some(_), Some(_)) => TargetMatch::Same,
            _ => TargetMatch::Unknown,
        }
    }

    /// The index of the page in the target; `None` if there is no such page.
    pub fn page_index(&self, target: &Document<'_>) -> Result<Option<usize>> {
        Ok(match &self.page {
            ImportedPage::Index(index) => {
                let count = target.pages()?.len();
                usize::try_from(*index).ok().filter(|index| *index < count)
            }
            ImportedPage::Label(label) => {
                target.page_labels()?.and_then(|labels| labels.iter().position(|found| found == label))
            }
        })
    }
}

impl Document<'_> {
    /// The target of a form XObject with this dictionary; `None` if it is
    /// not a reference XObject (8.10.4).
    pub fn page_reference(&self, form: &Dictionary) -> Result<Option<PageReferenceInfo>> {
        let Some(reference) = self.resolved_dictionary(form, "Ref")? else { return Ok(None) };
        let get = |key: &str| reference.get(key).map_or(Ok(Object::Null), |o| self.file().resolve(o));
        let file = reference.get("F").ok_or_else(|| bad("a reference dictionary needs F (Table 95)"))?;
        let page = match get("Page")? {
            Object::Integer(index) => {
                let index = u32::try_from(index);
                ImportedPage::Index(index.map_err(|_| bad("Page shall be a page index or a label (Table 95)"))?)
            }
            Object::String(label) => ImportedPage::Label(decode_text_string(label.as_bytes())?.text),
            _ => return Err(bad("Page shall be a page index or a label (Table 95)")),
        };
        let id = match get("ID")? {
            Object::Null => None,
            id => Some(strings(self, &id).ok_or_else(|| bad("ID shall be an array of two byte strings (Table 95)"))?),
        };
        Ok(Some(PageReferenceInfo { file: self.file_entry(file)?, page, id }))
    }

    /// Checks all reference XObjects. Pages of embedded files are looked up.
    pub(crate) fn check_page_references(&self, push: &mut Push<'_>) {
        // Many forms can stand for pages of the same file, which is read once.
        let mut files: BTreeMap<ObjectId, Vec<(ObjectId, PageReferenceInfo)>> = BTreeMap::new();
        let mut messages = Vec::new();
        for id in self.file().object_ids() {
            let Ok(Some(dict)) = self.file().stream_dictionary(id) else { continue };
            if dict.get_name("Subtype").is_none_or(|n| *n != "Form") {
                continue;
            }
            match self.page_reference(&dict) {
                Err(e) => messages.push((id, e.message)),
                Ok(Some(reference)) => {
                    if let Some(stream) = reference.file.stream {
                        files.entry(stream).or_default().push((id, reference));
                    }
                }
                Ok(None) => {}
            }
        }
        for references in files.values() {
            let Some(Ok(Some(data))) = references.first().map(|(_, first)| self.file_data(&first.file)) else {
                continue;
            };
            let target = Document::open(&data);
            for (id, reference) in references {
                match &target {
                    Err(e) => messages
                        .push((*id, format!("the embedded file is not a PDF file that can be read: {}", e.message))),
                    Ok(target) => {
                        if reference.matches(target) == TargetMatch::Different {
                            messages.push((*id, "ID is not the identifier of the embedded file".into()));
                        }
                        if matches!(reference.page_index(target), Ok(None)) {
                            messages.push((*id, "the embedded file does not have the page".into()));
                        }
                    }
                }
            }
        }
        messages.sort_by_key(|(id, _)| *id);
        for (id, message) in messages {
            push("8.10.4", format!("reference XObject {id}: {message}"));
        }
    }
}
