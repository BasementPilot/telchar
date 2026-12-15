//! Page-piece dictionaries (ISO 32000-2 14.5): private data of programs in a
//! document, a page or a form XObject.

use crate::builder::{DocumentBuilder, PageBuilder};
use crate::metadata_reader::same;
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use crate::tags::Push;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, PdfDate, Result, decode_text_string};

/// Private data of a program.
#[derive(Debug, Clone, PartialEq)]
pub struct PagePiece {
    /// The name of the program or of the kind of data. It should be a
    /// second-class name, with a prefix of the developer (Annex E).
    pub name: String,
    /// When the program last changed the content that the data belongs to
    /// (`LastModified`).
    pub modified: PdfDate,
    /// The data, which may refer to other objects.
    pub private: Option<Object>,
}

impl PagePiece {
    /// Data of a program.
    #[must_use]
    pub fn new(name: impl Into<String>, modified: PdfDate, private: impl Into<Object>) -> Self {
        Self { name: name.into(), modified, private: Some(private.into()) }
    }

    /// Adds the data dictionary (Table 351) to a page-piece dictionary.
    fn write(&self, pieces: &mut Dictionary) -> Result<()> {
        if self.name.is_empty() {
            return Err(err("private data needs the name of a program (14.5)"));
        }
        if pieces.contains_key(&self.name) {
            return Err(err(format!("there is private data of '{}' already (14.5)", self.name)));
        }
        let mut data = Dictionary::new().with("LastModified", self.modified.to_pdf_string());
        if let Some(private) = &self.private {
            data.set("Private", private.clone());
        }
        pieces.insert(Name::new(self.name.as_bytes().to_vec())?, data);
        Ok(())
    }
}

/// The time that the owner of the pieces was last changed, unless it is
/// stated: that of the latest piece.
fn latest(pieces: &[PagePiece]) -> Option<PdfDate> {
    pieces.iter().map(|p| p.modified).max_by_key(PdfDate::unix_seconds)
}

/// Writes `PieceInfo` and `LastModified` of a page (Table 31).
pub(crate) fn write_page(pieces: &[PagePiece], modified: Option<PdfDate>, dict: &mut Dictionary) -> Result<()> {
    if let Some(date) = modified.or_else(|| latest(pieces)) {
        dict.set("LastModified", date.to_pdf_string());
    }
    if !pieces.is_empty() {
        let mut info = Dictionary::new();
        pieces.iter().try_for_each(|p| p.write(&mut info))?;
        dict.set("PieceInfo", info);
    }
    Ok(())
}

impl PageBuilder {
    /// Adds private data of a program to the page (14.5).
    pub fn add_piece(&mut self, piece: PagePiece) -> &mut Self {
        self.pieces.push(piece);
        self
    }

    /// Sets when the content of the page was last changed (`LastModified`).
    /// The default for pages with private data is the date of the latest.
    /// Data with another date does not belong to the current content.
    pub fn set_last_modified(&mut self, date: PdfDate) -> &mut Self {
        self.last_modified = Some(date);
        self
    }
}

impl DocumentBuilder {
    /// Adds private data of a program to the document (14.5). Its date
    /// should be that of [`Metadata::modified`](crate::Metadata::modified).
    pub fn add_piece(&mut self, piece: &PagePiece) -> Result<()> {
        let mut info = match self.catalog_entry("PieceInfo") {
            None => Dictionary::new(),
            Some(Object::Dictionary(d)) => d.clone(),
            Some(_) => return Err(err("PieceInfo shall be a direct dictionary to be completed by the builder")),
        };
        piece.write(&mut info)?;
        self.set_catalog_entry("PieceInfo", info)
    }

    /// Adds private data of a program to a form XObject (14.5). The form
    /// counts as changed at the date of the latest data.
    pub fn add_form_piece(&mut self, form: ObjectId, piece: &PagePiece) -> Result<()> {
        let dict = self.object_dictionary(form)?;
        if dict.get_name("Subtype").is_none_or(|s| *s != "Form") {
            return Err(err(format!("{form} is not a form XObject (14.5)")));
        }
        let mut info = dict.get_dictionary("PieceInfo").cloned().unwrap_or_default();
        piece.write(&mut info)?;
        dict.set("PieceInfo", info);
        let before = match dict.get("LastModified") {
            Some(Object::String(s)) => PdfDate::parse(&decode_text_string(s.as_bytes())?.text).ok(),
            _ => None,
        };
        if before.is_none_or(|date| date.unix_seconds() < piece.modified.unix_seconds()) {
            dict.set("LastModified", piece.modified.to_pdf_string());
        }
        Ok(())
    }
}

/// Private data of a program as read from a file.
#[derive(Debug, Clone, PartialEq)]
pub struct PieceInfo {
    /// The name of the program or of the kind of data.
    pub name: String,
    /// When the program last changed the content.
    pub modified: Option<PdfDate>,
    /// The data; null if there is none. It may be a reference.
    pub private: Object,
    /// Whether the data belongs to the current content: the content was
    /// last changed at the same time (14.5).
    pub is_current: bool,
}

impl Document<'_> {
    /// Private data of the document. It is current if the document was not
    /// changed later, according to its metadata.
    pub fn document_pieces(&self) -> Result<Vec<PieceInfo>> {
        let modified = self.metadata().ok().and_then(|m| m.modified);
        self.pieces(self.catalog(), modified)
    }

    /// Private data of a page.
    pub fn page_pieces(&self, page: &PageInfo) -> Result<Vec<PieceInfo>> {
        self.pieces(&page.dict, self.date(&page.dict, "LastModified").ok().flatten())
    }

    /// Private data of a form XObject.
    pub fn form_pieces(&self, form: ObjectId) -> Result<Vec<PieceInfo>> {
        let dict = self.file().stream_dictionary(form)?.ok_or_else(|| err(format!("{form} is not a form XObject")))?;
        self.pieces(&dict, self.date(&dict, "LastModified").ok().flatten())
    }

    pub(crate) fn date(&self, dict: &Dictionary, key: &str) -> Result<Option<PdfDate>> {
        match dict.get(key).map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => Ok(None),
            Some(Object::String(s)) => PdfDate::parse(&decode_text_string(s.as_bytes())?.text).map(Some),
            Some(_) => Err(err(format!("{key} shall be a date"))),
        }
    }

    fn pieces(&self, owner: &Dictionary, modified: Option<PdfDate>) -> Result<Vec<PieceInfo>> {
        let Some(info) = self.resolved_dictionary(owner, "PieceInfo")? else { return Ok(Vec::new()) };
        let mut out = Vec::with_capacity(info.len());
        for (name, value) in info.iter() {
            let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
            let Object::Dictionary(data) = self.file().resolve(value)? else {
                return Err(err(format!("the private data of '{name}' shall be a dictionary (Table 350)")));
            };
            let date = self.date(&data, "LastModified").ok().flatten();
            out.push(PieceInfo {
                name,
                modified: date,
                private: data.get("Private").cloned().unwrap_or(Object::Null),
                is_current: matches!((modified, date), (Some(a), Some(b)) if same(&a, &b)),
            });
        }
        Ok(out)
    }

    /// Checks the private data of the document, pages and forms.
    pub(crate) fn check_pieces(&self, push: &mut Push<'_>) {
        self.check_piece("the catalog", self.catalog(), false, push);
        for id in self.file().object_ids() {
            let Ok(Some(body)) = self.file().get(id) else { continue };
            match &body {
                IndirectBody::Object(Object::Dictionary(d)) if d.has_type("Page") || d.has_type("Template") => {
                    self.check_piece(&format!("page {id}"), d, true, push);
                }
                IndirectBody::Stream(s) if s.dict.get_name("Subtype").is_some_and(|n| *n == "Form") => {
                    self.check_piece(&format!("form {id}"), &s.dict, true, push);
                }
                _ => {}
            }
        }
    }

    fn check_piece(&self, place: &str, owner: &Dictionary, dated: bool, push: &mut Push<'_>) {
        if dated {
            match self.date(owner, "LastModified") {
                Err(e) => push("14.5", format!("LastModified of {place}: {}", e.message)),
                Ok(None) if owner.contains_key("PieceInfo") => {
                    push("14.5", format!("{place} with PieceInfo shall have LastModified (Tables 31 and 93)"));
                }
                Ok(_) => {}
            }
        }
        let info = match self.resolved_dictionary(owner, "PieceInfo") {
            Ok(info) => info.unwrap_or_default(),
            Err(e) => return push("14.5", format!("{place}: {}", e.message)),
        };
        for (name, value) in info.iter() {
            let name = String::from_utf8_lossy(name.as_bytes());
            let message = match self.file().resolve(value) {
                Ok(Object::Dictionary(data)) => match self.date(&data, "LastModified") {
                    Ok(Some(_)) => continue,
                    Ok(None) => "shall have LastModified (Table 351)".to_owned(),
                    Err(e) => format!("has a wrong LastModified: {}", e.message),
                },
                _ => "shall be a dictionary (Table 350)".to_owned(),
            };
            push("14.5", format!("the private data of '{name}' in {place} {message}"));
        }
    }
}
