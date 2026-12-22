//! File specifications (7.11), embedded files (7.11.4), associated files
//! (14.13) and file attachment annotations (12.5.6.15).
//!
//! ```
//! use telchar_document::{AttachedFile, Document, DocumentBuilder, PageBuilder, Rect, Relationship};
//! use telchar_syntax::PdfDate;
//!
//! let mut doc = DocumentBuilder::new();
//! let file = AttachedFile::embedded("invoice.xml", "<invoice/>")
//!     .with_media_type("text/xml")
//!     .with_modified(PdfDate::utc(2026, 12, 15, 9, 0, 0).unwrap())
//!     .with_relationship(Relationship::Alternative);
//! let file = doc.add_file(&file).unwrap();
//! doc.attach_file("invoice.xml", file).unwrap(); // listed by viewers
//! doc.associate_file(file).unwrap(); // belongs to the whole document
//! doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
//! let bytes = doc.finish().unwrap();
//!
//! let read = Document::open(&bytes).unwrap();
//! let files = read.attachments().unwrap();
//! assert_eq!(files[0].1.name, "invoice.xml");
//! assert_eq!(read.file_data(&files[0].1).unwrap().unwrap(), b"<invoice/>");
//! ```

use crate::builder::DocumentBuilder;
use crate::collection::CollectionItem;
use crate::content::{ContentBuilder, FillRule, LineCap, LineJoin};
use crate::geometry::Rect;
use crate::graphics::FormBuilder;
use crate::navigation::{uri_ascii, walk_unsorted};
use crate::optional::OptionalContent;
use crate::presentation_check::is_thumbnail;
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use telchar_file::{Version, md5};
use telchar_filters::flate_stream;
use telchar_syntax::{
    Dictionary, IndirectBody, Name, Object, ObjectId, PdfDate, PdfString, Result, Stream, decode_text_string,
    encode_text_string, read_text_string,
};

/// How a file relates to the part of the document that refers to it
/// (`AFRelationship`, Table 43).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Relationship {
    /// The original source of the content.
    Source,
    /// Data from which the visual presentation was derived, such as the
    /// numbers of a chart.
    Data,
    /// An alternative representation, for example audio or an invoice as XML.
    Alternative,
    /// A supplemental representation, for example MathML of an equation.
    Supplement,
    /// An encrypted document that the reader should show instead (7.6.7), see
    /// [`DocumentBuilder::set_encrypted_payload`].
    EncryptedPayload,
    /// Data of the interactive form.
    FormData,
    /// A schema definition.
    Schema,
    /// Not known, or none of the others.
    #[default]
    Unspecified,
    /// Another relationship, which should be a second-class name (Annex E).
    Other(String),
}

impl Relationship {
    const STANDARD: [(&'static str, Self); 8] = [
        ("Source", Self::Source),
        ("Data", Self::Data),
        ("Alternative", Self::Alternative),
        ("Supplement", Self::Supplement),
        ("EncryptedPayload", Self::EncryptedPayload),
        ("FormData", Self::FormData),
        ("Schema", Self::Schema),
        ("Unspecified", Self::Unspecified),
    ];

    /// The name in the file.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Other(name) => name,
            other => Self::STANDARD.iter().find(|(_, r)| r == other).map_or("Unspecified", |(n, _)| n),
        }
    }

    fn from_name(name: &Name) -> Self {
        let name = String::from_utf8_lossy(name.as_bytes());
        match Self::STANDARD.into_iter().find(|(n, _)| *n == name) {
            Some((_, r)) => r,
            None => Self::Other(name.into_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Location {
    Embedded(Vec<u8>),
    Path(String),
    Url(String),
}

/// A file to embed in the document, or to refer to.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachedFile {
    name: String,
    location: Location,
    description: Option<String>,
    media_type: Option<String>,
    relationship: Relationship,
    created: Option<PdfDate>,
    modified: Option<PdfDate>,
    items: Vec<(String, CollectionItem)>,
    thumbnail: Option<ObjectId>,
    related: Vec<(String, Vec<u8>)>,
    identifier: Option<[Vec<u8>; 2]>,
    volatile: bool,
}

impl AttachedFile {
    fn new(name: String, location: Location) -> Self {
        Self {
            name,
            location,
            description: None,
            media_type: None,
            relationship: Relationship::default(),
            created: None,
            modified: None,
            items: Vec::new(),
            thumbnail: None,
            related: Vec::new(),
            identifier: None,
            volatile: false,
        }
    }

    /// A file stored in the document. `name` is the bare file name.
    #[must_use]
    pub fn embedded(name: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self::new(name.into(), Location::Embedded(data.into()))
    }

    /// A reference to a file outside of the document. `path` uses `/`
    /// between its components on all platforms; it is relative to the
    /// document unless it starts with `/` (7.11.2).
    #[must_use]
    pub fn external(path: impl Into<String>) -> Self {
        let path = path.into();
        Self::new(path.clone(), Location::Path(path))
    }

    /// A reference to a file on the web (7.11.5).
    #[must_use]
    pub fn url(url: impl Into<String>) -> Self {
        let url = url.into();
        Self::new(url.clone(), Location::Url(url))
    }

    /// Sets the description (`Desc`), which viewers show next to the name.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets the media type (MIME type) of an embedded file. The default is
    /// `application/octet-stream`, as 14.13.2 requires for unknown types.
    /// Parameters such as `charset` are not possible.
    #[must_use]
    pub fn with_media_type(mut self, media_type: impl Into<String>) -> Self {
        self.media_type = Some(media_type.into());
        self
    }

    /// Sets the relationship to the content that the file is associated with.
    #[must_use]
    pub fn with_relationship(mut self, relationship: Relationship) -> Self {
        self.relationship = relationship;
        self
    }

    /// Sets when an embedded file was created.
    #[must_use]
    pub fn with_created(mut self, date: PdfDate) -> Self {
        self.created = Some(date);
        self
    }

    /// Sets when an embedded file was last modified. Required for files that
    /// are associated with content (Table 45).
    #[must_use]
    pub fn with_modified(mut self, date: PdfDate) -> Self {
        self.modified = Some(date);
        self
    }

    /// Sets the value of a field of the collection (7.11.6), see
    /// [`Collection::with_field`](crate::Collection::with_field). Fields
    /// about the file itself, such as its size, need no value.
    #[must_use]
    pub fn with_item(mut self, key: impl Into<String>, value: impl Into<CollectionItem>) -> Self {
        self.items.push((key.into(), value.into()));
        self
    }

    /// Sets a thumbnail (12.3.4, PDF 2.0), an image of the document in
    /// `DeviceGray`, `DeviceRGB` or an indexed colour space based on them.
    #[must_use]
    pub fn with_thumbnail(mut self, image: ObjectId) -> Self {
        self.thumbnail = Some(image);
        self
    }

    /// Adds a file that belongs to an embedded file (`RF`, 7.11.4.2), such
    /// as a plate of a separated image whose name only differs in the
    /// extension. The list in the document begins with the file itself.
    #[must_use]
    pub fn with_related(mut self, name: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        self.related.push((name.into(), data.into()));
        self
    }

    /// Sets the file identifier (14.4) of a PDF file outside of the
    /// document, by which readers notice that it is another file or was
    /// changed: the two strings of [`Document::identifier`] of that file.
    #[must_use]
    pub fn with_identifier(mut self, identifier: [Vec<u8>; 2]) -> Self {
        self.identifier = Some(identifier);
        self
    }

    /// States that the file changes frequently, so that readers shall not
    /// keep a copy of it (`V`).
    #[must_use]
    pub fn volatile(mut self) -> Self {
        self.volatile = true;
        self
    }

    /// The file specification dictionary without `EF` (Table 43).
    fn specification(&self, has_relationship: bool) -> Result<Dictionary> {
        if self.name.is_empty() {
            return Err(err("a file needs a name"));
        }
        if self.relationship == Relationship::EncryptedPayload {
            return Err(err("an encrypted payload is added with set_encrypted_payload (7.6.7)"));
        }
        let mut d = Dictionary::new().with("Type", Object::name("Filespec"));
        match &self.location {
            Location::Url(url) => {
                d.set("FS", Object::name("URL"));
                d.set("F", PdfString::literal(uri_ascii(url)));
            }
            Location::Path(_) | Location::Embedded(_) => {
                // A SOLIDUS that is part of a name is escaped (7.11.2.1).
                let name = match self.location {
                    Location::Embedded(_) => self.name.replace('/', "\\/"),
                    _ => self.name.clone(),
                };
                // F is for old readers, which pass its bytes to the system.
                d.set("F", PdfString::literal(name.as_bytes().to_vec()));
                d.set("UF", encode_text_string(&name));
            }
        }
        if let Some(text) = &self.description {
            d.set("Desc", encode_text_string(text));
        }
        if let Some(identifier) = &self.identifier {
            if identifier.iter().any(Vec::is_empty) {
                return Err(err("the parts of a file identifier shall not be empty (14.4)"));
            }
            d.set("ID", Object::Array(identifier.iter().map(|id| PdfString::hex(id.clone()).into()).collect()));
        }
        if self.volatile {
            d.set("V", true);
        }
        if has_relationship {
            d.set("AFRelationship", Name::new(self.relationship.name().as_bytes().to_vec())?);
        }
        Ok(d)
    }

    /// The embedded file stream (Tables 44 and 45).
    fn stream(&self, data: &[u8], compress: bool) -> Result<Stream> {
        let media_type = self.media_type.as_deref().unwrap_or("application/octet-stream");
        if !is_media_type(media_type) {
            return Err(err(format!("'{media_type}' is not a media type such as text/xml (RFC 2046)")));
        }
        let mut params =
            Dictionary::new().with("Size", data.len()).with("CheckSum", PdfString::hex(md5::md5(data).to_vec()));
        for (key, date) in [("CreationDate", &self.created), ("ModDate", &self.modified)] {
            if let Some(date) = date {
                params.set(key, date.to_pdf_string());
            }
        }
        let dict = Dictionary::new()
            .with("Type", Object::name("EmbeddedFile"))
            .with("Subtype", Name::new(media_type.as_bytes().to_vec())?)
            .with("Params", params);
        Ok(if compress { flate_stream(dict, data) } else { Stream::new(dict, data.to_vec()) })
    }
}

/// `type/subtype`, both tokens of RFC 2045. Table 44 asks for names of media
/// types, which have no parameters.
fn is_media_type(text: &str) -> bool {
    let token =
        |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?=".contains(&b));
    text.split_once('/').is_some_and(|(a, b)| token(a) && token(b))
}

/// A file that was added with [`DocumentBuilder::add_file`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub(crate) ObjectId);

impl FileId {
    /// The file specification dictionary.
    #[must_use]
    pub fn object(self) -> ObjectId {
        self.0
    }
}

/// What the builder knows about the files.
#[derive(Debug, Clone, Default)]
pub(crate) struct Files {
    /// Every file, and whether it may be associated with content.
    pub(crate) added: Vec<(FileId, bool)>,
    pub(crate) attached: std::collections::BTreeMap<Vec<u8>, FileId>,
    pub(crate) document: Vec<FileId>,
    icons: Vec<(AttachmentIcon, ObjectId)>,
}

impl DocumentBuilder {
    /// Adds a file. By itself it is not visible anywhere: list it with
    /// [`DocumentBuilder::attach_file`], place it on a page with
    /// [`PageBuilder::add_file_attachment`](crate::PageBuilder::add_file_attachment),
    /// or associate it with content.
    pub fn add_file(&mut self, file: &AttachedFile) -> Result<FileId> {
        let mut spec = file.specification(self.version() >= Version::PDF_2_0 || self.pdfa.is_some())?;
        let mut complete = true;
        if let Location::Embedded(data) = &file.location {
            let stream = file.stream(data, self.compress())?;
            let stream = self.add_object(stream);
            spec.set("EF", Dictionary::new().with("F", stream).with("UF", stream));
            if !file.related.is_empty() {
                let mut names = std::collections::BTreeSet::from([file.name.as_str()]);
                let mut list = vec![encode_text_string(&file.name).into(), stream.into()];
                for (name, data) in &file.related {
                    if name.is_empty() || !names.insert(name) {
                        return Err(err(format!("the related file '{name}' has no name of its own (7.11.4.2)")));
                    }
                    let related = AttachedFile { modified: file.modified, ..AttachedFile::embedded(name.as_str(), "") };
                    let stream = related.stream(data, self.compress())?;
                    list.extend([encode_text_string(name).into(), self.add_object(stream).into()]);
                }
                let list = self.add_object(Object::Array(list));
                spec.set("RF", Dictionary::new().with("F", list).with("UF", list));
            }
            complete = file.modified.is_some();
        } else if !file.related.is_empty() {
            return Err(err("only embedded files have related files (Table 43)"));
        } else if file.media_type.is_some() || file.created.is_some() || file.modified.is_some() {
            return Err(err("media type and dates are only stored for embedded files (Table 44)"));
        }
        if let Some(image) = file.thumbnail {
            if self.version() < Version::PDF_2_0 {
                return Err(err("thumbnails of files require PDF 2.0 (Table 43)"));
            }
            self.check_thumbnail(image)?;
            spec.set("Thumb", image);
        }
        if let Some(items) = self.add_collection_items(&file.items)? {
            spec.set("CI", items);
        }
        let id = FileId(self.add_object(spec));
        self.files.added.push((id, complete));
        Ok(id)
    }

    /// Every file, and whether it is embedded.
    pub(crate) fn known_files(&self) -> Vec<(FileId, bool)> {
        let embedded =
            |id: FileId| self.object(id.0).and_then(IndirectBody::dictionary).is_some_and(|d| d.contains_key("EF"));
        self.files.added.iter().map(|(id, _)| (*id, embedded(*id))).collect()
    }

    /// Lists a file among the attachments of the document (`EmbeddedFiles`,
    /// 7.11.4). `name` identifies it there and shall be unique.
    pub fn attach_file(&mut self, name: &str, file: FileId) -> Result<()> {
        self.file(file)?;
        let embedded = self.object(file.0).and_then(IndirectBody::dictionary).is_some_and(|d| d.contains_key("EF"));
        if !embedded {
            return Err(err("only embedded files can be attached to the document (7.11.4)"));
        }
        let key = encode_text_string(name).as_bytes().to_vec();
        if self.files.attached.contains_key(&key) {
            return Err(err(format!("there are two attachments with the name '{name}' (7.9.6)")));
        }
        self.files.attached.insert(key, file);
        Ok(())
    }

    /// Associates a file with the document as a whole (14.13.3). Requires
    /// PDF 2.0 and, for embedded files, a modification date.
    pub fn associate_file(&mut self, file: FileId) -> Result<()> {
        self.check_association(file)?;
        self.files.document.push(file);
        Ok(())
    }

    /// Associates a file with an image or form XObject, an annotation, a
    /// metadata stream or another object of this document (14.13.7 to
    /// 14.13.9). For pages, structure elements and parts of the content see
    /// [`PageBuilder::associate_file`](crate::PageBuilder::associate_file),
    /// [`Element::with_file`](crate::Element::with_file) and
    /// [`PageBuilder::begin_associated_files`](crate::PageBuilder::begin_associated_files).
    pub fn associate_file_with(&mut self, object: ObjectId, file: FileId) -> Result<()> {
        self.check_association(file)?;
        let dict = self.object_dictionary(object)?;
        let mut files = dict.get_array("AF").map(<[Object]>::to_vec).unwrap_or_default();
        files.push(file.0.into());
        dict.set("AF", Object::Array(files));
        Ok(())
    }

    pub(crate) fn file(&self, file: FileId) -> Result<bool> {
        let found = self.files.added.iter().find(|(id, _)| *id == file);
        found.map(|(_, complete)| *complete).ok_or_else(|| err("the file was not added to this document"))
    }

    pub(crate) fn check_association(&self, file: FileId) -> Result<()> {
        // PDF/A-3 has associated files as an extension of PDF 1.7.
        if self.version() < Version::PDF_2_0 && self.pdfa.is_none() {
            return Err(err("associated files require PDF 2.0 (14.13)"));
        }
        if !self.file(file)? {
            return Err(err("an embedded file needs a modification date to be associated with content (Table 45)"));
        }
        Ok(())
    }

    /// The array for an `AF` entry.
    pub(crate) fn associations(&self, files: &[FileId]) -> Result<Object> {
        files.iter().try_for_each(|f| self.check_association(*f))?;
        Ok(Object::Array(files.iter().map(|f| f.0.into()).collect()))
    }

    /// The annotation dictionary (Tables 166 and 187) without `P`, with the
    /// form `own` as icon instead of the standard one.
    pub(crate) fn file_annotation(&mut self, annotation: &FileAttachment, own: Option<ObjectId>) -> Result<Dictionary> {
        let icon = own.map_or_else(|| self.icon_form(annotation.icon), Ok)?;
        self.file_look(annotation, icon)
    }

    /// The form XObject of an icon, which is drawn once.
    pub(crate) fn icon_form(&mut self, icon: AttachmentIcon) -> Result<ObjectId> {
        if let Some(form) = self.known_icon(icon) {
            return Ok(form);
        }
        let form = icon.form().write(self)?;
        self.files.icons.push((icon, form));
        Ok(form)
    }

    /// The form XObject of an icon that was used before.
    pub(crate) fn known_icon(&self, icon: AttachmentIcon) -> Option<ObjectId> {
        self.files.icons.iter().find(|(known, _)| *known == icon).map(|(_, form)| *form)
    }

    /// The annotation with the form XObject that it shows.
    pub(crate) fn file_look(&self, annotation: &FileAttachment, icon: ObjectId) -> Result<Dictionary> {
        self.file(annotation.file)?;
        if !annotation.rect.is_finite() || annotation.rect.width() <= 0.0 || annotation.rect.height() <= 0.0 {
            return Err(err("the rectangle of a file attachment shall be finite and not empty"));
        }
        let mut d = Dictionary::new()
            .with("Type", Object::name("Annot"))
            .with("Subtype", Object::name("FileAttachment"))
            .with("Rect", annotation.rect.to_object())
            // Print (Table 167).
            .with("F", 4)
            .with("FS", annotation.file.0)
            .with("Name", Object::name(annotation.icon.name()))
            .with("AP", Dictionary::new().with("N", icon));
        if let Some(text) = &annotation.contents {
            d.set("Contents", encode_text_string(text));
        }
        if let Some(visibility) = annotation.visibility {
            d.set("OC", visibility.0);
        }
        Ok(d)
    }
}

/// The icon of a file attachment annotation (Table 187).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AttachmentIcon {
    /// A bar chart.
    Graph,
    /// A push pin (the default).
    #[default]
    PushPin,
    /// A paper clip.
    Paperclip,
    /// A tag.
    Tag,
}

impl AttachmentIcon {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Graph => "Graph",
            Self::PushPin => "PushPin",
            Self::Paperclip => "Paperclip",
            Self::Tag => "Tag",
        }
    }

    /// The appearance, which readers scale to the rectangle (12.5.5).
    pub(crate) fn form(self) -> FormBuilder {
        let mut form = FormBuilder::new(Rect::from_size(20.0, 20.0));
        self.draw(form.content());
        form
    }

    fn draw(self, c: &mut ContentBuilder) {
        c.line_width(1.2).line_join(LineJoin::Round).line_cap(LineCap::Round).stroke_gray(0.2);
        match self {
            Self::Graph => {
                c.fill_rgb(0.25, 0.5, 0.8);
                for (x, height) in [(4.0, 6.0), (8.5, 10.0), (13.0, 14.0)] {
                    c.rect(x, 3.0, 3.0, height);
                }
                c.fill(FillRule::NonZero).move_to(2.0, 18.0).line_to(2.0, 3.0).line_to(18.0, 3.0).stroke();
            }
            Self::PushPin => {
                c.move_to(10.0, 8.0).line_to(10.0, 1.5).stroke();
                c.fill_rgb(0.85, 0.25, 0.2).move_to(5.0, 8.0).line_to(15.0, 8.0).line_to(12.5, 11.0);
                c.line_to(12.5, 15.0).line_to(14.0, 18.0).line_to(6.0, 18.0).line_to(7.5, 15.0).line_to(7.5, 11.0);
                c.close_fill_stroke(FillRule::NonZero);
            }
            Self::Paperclip => {
                c.line_width(1.6).move_to(13.0, 13.5).line_to(13.0, 6.0);
                c.curve_to(13.0, 2.0, 7.0, 2.0, 7.0, 6.0).line_to(7.0, 14.5);
                c.curve_to(7.0, 19.5, 15.5, 19.5, 15.5, 14.5).line_to(15.5, 5.5).stroke();
            }
            Self::Tag => {
                c.fill_rgb(0.95, 0.8, 0.35).move_to(2.0, 6.0).line_to(13.0, 6.0).line_to(18.0, 10.0);
                c.line_to(13.0, 14.0).line_to(2.0, 14.0).close_fill_stroke(FillRule::NonZero);
                c.ellipse(13.0, 10.0, 1.2, 1.2).stroke();
            }
        }
    }
}

/// A file attachment annotation: an icon on a page that opens a file.
#[derive(Debug, Clone, PartialEq)]
pub struct FileAttachment {
    /// The file.
    pub file: FileId,
    /// Where the icon is. Its proportions are those of a square.
    pub rect: Rect,
    /// The icon.
    pub icon: AttachmentIcon,
    /// Descriptive text (`Contents`), shown instead of the description of
    /// the file.
    pub contents: Option<String>,
    /// When the annotation is visible (8.11.3.3).
    pub visibility: Option<OptionalContent>,
}

impl FileAttachment {
    /// An annotation with the default icon.
    #[must_use]
    pub fn new(rect: Rect, file: FileId) -> Self {
        Self { file, rect, icon: AttachmentIcon::default(), contents: None, visibility: None }
    }

    /// Selects the icon.
    #[must_use]
    pub fn with_icon(mut self, icon: AttachmentIcon) -> Self {
        self.icon = icon;
        self
    }

    /// Sets the descriptive text.
    #[must_use]
    pub fn with_contents(mut self, contents: impl Into<String>) -> Self {
        self.contents = Some(contents.into());
        self
    }
}

/// A file specification as read from a document.
#[derive(Debug, Clone, PartialEq)]
pub struct FileEntry {
    /// The file specification dictionary; `None` if it is a direct object
    /// or a string.
    pub id: Option<ObjectId>,
    /// The name, path or URL: `UF` or else `F`. Never use it as a path
    /// without checks, it may come from an untrusted source.
    pub name: String,
    /// Whether `name` is a URL.
    pub is_url: bool,
    /// `Desc`.
    pub description: Option<String>,
    /// `AFRelationship`.
    pub relationship: Relationship,
    /// The embedded file stream, if the file is embedded.
    pub stream: Option<ObjectId>,
    /// The media type of the embedded file.
    pub media_type: Option<String>,
    /// The size of the embedded file as stated by the document.
    pub size: Option<i64>,
    /// When the embedded file was created.
    pub created: Option<PdfDate>,
    /// When the embedded file was last modified.
    pub modified: Option<PdfDate>,
    /// The MD5 checksum stated by the document.
    pub checksum: Option<Vec<u8>>,
    /// The files that belong to the embedded file, usually with that file
    /// itself (`RF`): names and streams, for [`Document::embedded_data`].
    pub related: Vec<(String, ObjectId)>,
    /// The identifier of the PDF file (`ID`).
    pub identifier: Option<[Vec<u8>; 2]>,
    /// Whether the file changes frequently (`V`).
    pub volatile: bool,
}

impl Document<'_> {
    /// The files in the `EmbeddedFiles` name tree (7.11.4) with their names
    /// there, which can differ from the file names. Wrongly sorted trees are
    /// read as well, in the order of the file.
    pub fn attachments(&self) -> Result<Vec<(String, FileEntry)>> {
        let names = self.catalog().get("Names").map(|n| self.file().resolve(n)).transpose()?;
        let Some(Object::Dictionary(names)) = names else { return Ok(Vec::new()) };
        let Some(tree) = names.get("EmbeddedFiles") else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for (key, value) in walk_unsorted(self.file(), tree, false, &mut |_| {})? {
            let Object::String(key) = key else { continue };
            out.push((read_text_string(key.as_bytes()), self.file_entry(&value)?));
        }
        Ok(out)
    }

    /// The files associated with an object (14.13), given its dictionary:
    /// the catalog, a page, structure element, XObject or annotation.
    pub fn associated_files(&self, dict: &Dictionary) -> Result<Vec<FileEntry>> {
        match dict.get("AF").map(|af| self.file().resolve(af)).transpose()? {
            None | Some(Object::Null) => Ok(Vec::new()),
            // Some programs delete a file, but not the references to it.
            Some(Object::Array(files)) => {
                files.iter().filter(|f| **f != Object::Null).map(|f| self.file_entry(f)).collect()
            }
            // Earlier drafts of 14.13 allowed a single dictionary.
            Some(file @ Object::Dictionary(_)) => Ok(vec![self.file_entry(&file)?]),
            Some(_) => Err(err("AF shall be an array of file specification dictionaries (14.13)")),
        }
    }

    /// The file attachment annotations of a page (12.5.6.15) with their
    /// rectangles.
    pub fn file_annotations(&self, page: &PageInfo) -> Result<Vec<(Rect, FileEntry)>> {
        let mut out = Vec::new();
        let Some(annots) = page.dict.get("Annots").map(|a| self.file().resolve(a)).transpose()? else {
            return Ok(out);
        };
        for annot in annots.as_array().unwrap_or_default() {
            let Object::Dictionary(d) = self.file().resolve(annot)? else { continue };
            if d.get_name("Subtype").is_some_and(|s| *s == "FileAttachment") {
                let rect = Rect::from_object(&self.file().resolve(d.get("Rect").unwrap_or(&Object::Null))?)?;
                out.push((rect, self.file_entry(d.get("FS").unwrap_or(&Object::Null))?));
            }
        }
        Ok(out)
    }

    /// Reads a file specification: a string or dictionary (7.11.1), or a
    /// reference to one.
    pub fn file_entry(&self, object: &Object) -> Result<FileEntry> {
        let mut entry = FileEntry {
            id: object.as_reference(),
            name: String::new(),
            is_url: false,
            description: None,
            relationship: Relationship::default(),
            stream: None,
            media_type: None,
            size: None,
            created: None,
            modified: None,
            checksum: None,
            related: Vec::new(),
            identifier: None,
            volatile: false,
        };
        let d = match self.file().resolve(object)? {
            Object::String(s) => {
                entry.name = byte_name(s.as_bytes());
                return Ok(entry);
            }
            Object::Dictionary(d) => d,
            _ => return Err(err("a file specification shall be a string or a dictionary (7.11.1)")),
        };
        let text = |d: &Dictionary, key: &str| -> Result<Option<String>> {
            match d.get(key).map(|o| self.file().resolve(o)).transpose()? {
                Some(Object::String(s)) => Ok(Some(read_text_string(s.as_bytes()))),
                None | Some(Object::Null) => Ok(None),
                Some(_) => Err(err(format!("{key} of a file specification shall be a string (Table 43)"))),
            }
        };
        // F, and the deprecated entries for single platforms.
        let bytes = ["F", "Unix", "Mac", "DOS"].iter().find_map(|key| match self.file().resolve(d.get(key)?) {
            Ok(Object::String(s)) => Some(byte_name(s.as_bytes())),
            _ => None,
        });
        entry.name =
            text(&d, "UF")?.or(bytes).ok_or_else(|| err("a file specification has neither UF nor F (Table 43)"))?;
        entry.is_url = d.get_name("FS").is_some_and(|fs| *fs == "URL");
        entry.description = text(&d, "Desc")?;
        if let Some(name) = d.get_name("AFRelationship") {
            entry.relationship = Relationship::from_name(name);
        }
        match d.get("V").map(|v| self.file().resolve(v)).transpose()? {
            None | Some(Object::Null) => {}
            Some(Object::Boolean(volatile)) => entry.volatile = volatile,
            Some(_) => return Err(err("V of a file specification shall be a boolean (Table 43)")),
        }
        entry.identifier =
            match d.get("ID").map(|id| self.file().resolve(id)).transpose()? {
                None | Some(Object::Null) => None,
                Some(id) => Some(self.read_identifier(&id).ok_or_else(|| {
                    err("ID of a file specification shall be an array of two byte strings (Table 43)")
                })?),
            };
        let Some(Object::Dictionary(ef)) = d.get("EF").map(|ef| self.file().resolve(ef)).transpose()? else {
            return Ok(entry);
        };
        entry.stream = ["UF", "F", "Unix", "Mac", "DOS"].iter().find_map(|key| ef.get_reference(key));
        let Some(id) = entry.stream else {
            return Err(err("EF of a file specification refers to no stream (Table 43)"));
        };
        let Some(dict) = self.file().stream_dictionary(id)? else {
            return Err(err(format!("the embedded file {id} is not a stream (7.11.4)")));
        };
        entry.media_type = dict.get_name("Subtype").map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
        if let Some(Object::Dictionary(params)) = dict.get("Params").map(|p| self.file().resolve(p)).transpose()? {
            let date = |key: &str| text(&params, key).map(|t| t.and_then(|t| PdfDate::parse(&t).ok()));
            entry.size = params.get_integer("Size");
            entry.created = date("CreationDate")?;
            entry.modified = date("ModDate")?;
            if let Some(Object::String(sum)) = params.get("CheckSum") {
                entry.checksum = Some(sum.as_bytes().to_vec());
            }
        }
        entry.related = self.related_files(&d, &ef)?;
        Ok(entry)
    }

    fn read_identifier(&self, id: &Object) -> Option<[Vec<u8>; 2]> {
        let part = |o: &Object| match self.file().resolve(o) {
            Ok(Object::String(s)) => Some(s.as_bytes().to_vec()),
            _ => None,
        };
        match id.as_array()? {
            [a, b] => Some([part(a)?, part(b)?]),
            _ => None,
        }
    }

    /// The file identifier of this document (14.4): a permanent one, and one
    /// that changes with each update.
    #[must_use]
    pub fn identifier(&self) -> Option<[Vec<u8>; 2]> {
        self.read_identifier(&self.file().resolve(self.file().trailer().get("ID")?).ok()?)
    }

    /// Reads `RF` (7.11.4.2).
    fn related_files(&self, spec: &Dictionary, ef: &Dictionary) -> Result<Vec<(String, ObjectId)>> {
        let Some(rf) = self.resolved_dictionary(spec, "RF")? else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for (index, (key, list)) in rf.iter().enumerate() {
            if ef.get_bytes(key.as_bytes()).is_none() {
                return Err(err(format!("{key:?} is in RF, but not in EF (Table 43)")));
            }
            let Object::Array(list) = self.file().resolve(list)? else {
                return Err(err("RF shall contain related files arrays (7.11.4.2)"));
            };
            let (pairs, []) = list.as_chunks::<2>() else {
                return Err(err("a related files array shall have pairs of names and files (7.11.4.2)"));
            };
            for [name, stream] in pairs {
                let (Object::String(name), Some(id)) = (self.file().resolve(name)?, stream.as_reference()) else {
                    return Err(err("a related files array shall have names and embedded files (7.11.4.2)"));
                };
                if self.file().stream_dictionary(id)?.is_none() {
                    return Err(err(format!("the related file {id} is not a stream (7.11.4.2)")));
                }
                // The same files for another platform.
                if index == 0 {
                    out.push((byte_name(name.as_bytes()), id));
                }
            }
        }
        Ok(out)
    }

    /// The content of an embedded file; `None` if the file is not embedded.
    ///
    /// The checksum in the document is not compared here, because it
    /// protects against nothing but errors of the writer;
    /// [`Document::check`] reports differences.
    pub fn file_data(&self, file: &FileEntry) -> Result<Option<Vec<u8>>> {
        file.stream.map(|id| self.embedded_data(id)).transpose()
    }

    /// The content of an embedded file stream, such as that of a
    /// [related file](FileEntry::related).
    pub fn embedded_data(&self, id: ObjectId) -> Result<Vec<u8>> {
        match self.file().get(id)? {
            Some(IndirectBody::Stream(s)) => self.stream_data(&s),
            _ => Err(err(format!("the embedded file {id} is not a stream (7.11.4)"))),
        }
    }

    /// Checks all file specifications and associations.
    pub(crate) fn check_files(&self, pages: &[PageInfo], push: &mut impl FnMut(&'static str, String)) {
        if let Err(e) = self.attachments() {
            push("7.11.4", e.message);
        }
        for page in pages {
            if let Err(e) = self.file_annotations(page) {
                push("12.5.6.15", format!("page {}: {}", page.id, e.message));
            }
        }
        for id in self.file().object_ids() {
            // Unreadable objects are reported by other checks. Files whose
            // password is not known cannot be examined.
            let Ok(Some(body)) = self.file().get(id) else { continue };
            let Some(d) = body.dictionary() else { continue };
            if d.has_type("Filespec") || d.get_dictionary("EF").is_some() || d.get_dictionary("RF").is_some() {
                self.check_specification(id, d, push);
            }
            // A resource dictionary can contain a resource with the name AF.
            let has_associations = ["Type", "Subtype", "S"].iter().any(|k| d.contains_key(k));
            if d.contains_key("AF") && has_associations {
                self.check_associations(&format!("AF of object {id}"), d.get("AF"), push);
            }
        }
    }

    fn check_specification(&self, id: ObjectId, d: &Dictionary, push: &mut impl FnMut(&'static str, String)) {
        if !d.has_type("Filespec") {
            push("7.11.3", format!("file specification {id} with EF shall have Type Filespec"));
        }
        let entry = match self.file_entry(&id.into()) {
            Ok(entry) => entry,
            Err(e) => return push("7.11.3", format!("file specification {id}: {}", e.message)),
        };
        if d.contains_key("RF") && !d.contains_key("EF") {
            push("7.11.3", format!("file specification {id} with RF shall have EF (Table 43)"));
        }
        if entry.relationship == Relationship::EncryptedPayload && !d.contains_key("EP") {
            push("7.11.3", format!("file specification {id} of an encrypted payload shall have an EP entry"));
        }
        if d.contains_key("Thumb") && !is_thumbnail(self.file(), d).unwrap_or(false) {
            push("12.3.4", format!("Thumb of file specification {id} shall be an image in a permitted colour space"));
        }
        let Ok(Some(data)) = self.file_data(&entry) else { return };
        if entry.size.is_some_and(|size| usize::try_from(size) != Ok(data.len())) {
            push("7.11.4", format!("embedded file '{}' has {} bytes, not the stated Size", entry.name, data.len()));
        }
        if entry.checksum.as_ref().is_some_and(|sum| **sum != md5::md5(&data)) {
            push("7.11.4", format!("the CheckSum of embedded file '{}' is wrong", entry.name));
        }
    }

    /// Checks the value of an `AF` entry or property list.
    pub(crate) fn check_associations(
        &self,
        place: &str,
        files: Option<&Object>,
        push: &mut (impl FnMut(&'static str, String) + ?Sized),
    ) {
        let files = match files.map(|f| self.file().resolve(f)) {
            Some(Ok(Object::Array(files))) => files,
            _ => return push("14.13", format!("{place} shall be an array of file specification dictionaries")),
        };
        for file in &files {
            if !matches!(self.file().resolve(file), Ok(Object::Dictionary(_))) {
                push("14.13", format!("{place} shall contain file specification dictionaries only"));
                continue;
            }
            match self.file_entry(file) {
                Ok(entry) if entry.stream.is_some() => {
                    if entry.media_type.is_none() {
                        push("14.13.2", format!("{place}: embedded file '{}' shall have a Subtype", entry.name));
                    }
                    if entry.modified.is_none() {
                        push("7.11.4", format!("{place}: embedded file '{}' shall have a ModDate", entry.name));
                    }
                }
                Ok(_) => {}
                Err(e) => push("14.13", format!("{place}: {}", e.message)),
            }
        }
    }
}

/// The text of a byte string file name, whose encoding is not specified.
fn byte_name(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => decode_text_string(bytes).map_or_else(|_| String::from_utf8_lossy(bytes).into_owned(), |t| t.text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_types() {
        for good in ["text/xml", "application/vnd.ms-excel", "image/svg+xml"] {
            assert!(is_media_type(good), "{good}");
        }
        for bad in ["", "text", "/xml", "text/", "text /xml", "a/b/c", "täxt/xml"] {
            assert!(!is_media_type(bad), "{bad}");
        }
    }

    #[test]
    fn relationship_names() {
        for (name, relationship) in Relationship::STANDARD {
            assert_eq!(relationship.name(), name);
            assert_eq!(Relationship::from_name(&Name::from_static(name)), relationship);
        }
        let other = Relationship::Other("ACME_Log".into());
        assert_eq!(Relationship::from_name(&Name::from_static("ACME_Log")), other);
    }

    #[test]
    fn names_in_specifications() {
        let d = AttachedFile::embedded("in/out ä.txt", "").specification(true).unwrap();
        assert_eq!(d.get("F"), Some(&PdfString::literal("in\\/out ä.txt".as_bytes()).into()));
        let d = AttachedFile::external("../data/a.csv").specification(false).unwrap();
        assert_eq!(d.get("F"), Some(&PdfString::literal("../data/a.csv").into()));
        assert!(!d.contains_key("AFRelationship"));
        let d = AttachedFile::url("https://example.com/ä").specification(true).unwrap();
        assert_eq!(d.get("F"), Some(&PdfString::literal("https://example.com/%C3%A4").into()));
        assert!(AttachedFile::embedded("", "").specification(true).is_err());
    }
}
