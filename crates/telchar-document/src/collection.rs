//! Collections, also called portfolios (ISO 32000-2 12.3.5, 7.11.6),
//! navigators (12.3.6) and unencrypted wrapper documents (7.6.7). Reading
//! them is in [`crate::collection_reader`].
//!
//! ```
//! use telchar_document::{
//!     AttachedFile, Collection, CollectionField, CollectionFieldKind, Document, DocumentBuilder, PageBuilder, Rect,
//! };
//!
//! let mut doc = DocumentBuilder::new();
//! doc.add_page(PageBuilder::new(Rect::a5()))?; // for viewers without support for collections
//! let mail = AttachedFile::embedded("mail.txt", "Hello").with_item("from", "Jane");
//! let mail = doc.add_file(&mail)?;
//! doc.attach_file("mail.txt", mail)?;
//! let collection = Collection::new()
//!     .with_field("from", CollectionField::new(CollectionFieldKind::Text, "From"))
//!     .with_field("size", CollectionField::new(CollectionFieldKind::Size, "Size"))
//!     .sorted_by("from", true);
//! doc.set_collection(collection)?;
//! let bytes = doc.finish()?;
//!
//! let read = Document::open(&bytes)?;
//! let collection = read.collection()?.unwrap();
//! assert_eq!(collection.files[0].items["from"], "Jane".into());
//! # assert!(read.check().is_empty());
//! # Ok::<(), telchar_syntax::Error>(())
//! ```

use crate::attachment::{AttachedFile, FileId};
use crate::builder::DocumentBuilder;
use crate::structure::err;
use std::collections::BTreeSet;
use telchar_file::{PdfFile, Version};
use telchar_syntax::{
    Dictionary, IndirectBody, Name, Object, ObjectId, PdfDate, PdfString, Result, decode_text_string,
    encode_text_string,
};

/// The highest number of a folder that Telchar offers to other programs.
const MAX_FOLDER_NUMBER: i64 = i32::MAX as i64;

/// What a field of a collection shows (`Subtype`, Table 155).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionFieldKind {
    /// Text of the item.
    Text,
    /// A date of the item.
    Date,
    /// A number of the item.
    Number,
    /// The name of the file.
    FileName,
    /// The description of the file.
    Description,
    /// When the file was last modified.
    Modified,
    /// When the file was created.
    Created,
    /// The size of the file.
    Size,
    /// The size of the file within the document (PDF 2.0).
    CompressedSize,
}

impl CollectionFieldKind {
    pub(crate) const ALL: [(&'static str, Self); 9] = [
        ("S", Self::Text),
        ("D", Self::Date),
        ("N", Self::Number),
        ("F", Self::FileName),
        ("Desc", Self::Description),
        ("ModDate", Self::Modified),
        ("CreationDate", Self::Created),
        ("Size", Self::Size),
        ("CompressedSize", Self::CompressedSize),
    ];

    fn name(self) -> &'static str {
        Self::ALL[self as usize].0
    }
}

/// A field of a collection, shown as a column for example (Table 155).
#[derive(Debug, Clone, PartialEq)]
pub struct CollectionField {
    /// What the field shows.
    pub kind: CollectionFieldKind,
    /// The name that users see.
    pub name: String,
    /// Whether viewers show the field at first.
    pub visible: bool,
    /// Whether viewers should let users change the value.
    pub editable: bool,
}

impl CollectionField {
    /// A visible field that cannot be edited.
    #[must_use]
    pub fn new(kind: CollectionFieldKind, name: impl Into<String>) -> Self {
        Self { kind, name: name.into(), visible: true, editable: false }
    }

    /// Hides the field at first.
    #[must_use]
    pub fn hidden(mut self) -> Self {
        self.visible = false;
        self
    }

    /// Lets users change the value.
    #[must_use]
    pub fn editable(mut self) -> Self {
        self.editable = true;
        self
    }
}

/// The value of a field for one file or folder.
#[derive(Debug, Clone, PartialEq)]
pub enum CollectionValue {
    /// For [`CollectionFieldKind::Text`].
    Text(String),
    /// For [`CollectionFieldKind::Date`].
    Date(PdfDate),
    /// For [`CollectionFieldKind::Number`].
    Integer(i64),
    /// For [`CollectionFieldKind::Number`].
    Real(f64),
}

impl CollectionValue {
    pub(crate) fn kind(&self) -> CollectionFieldKind {
        match self {
            Self::Text(_) => CollectionFieldKind::Text,
            Self::Date(_) => CollectionFieldKind::Date,
            Self::Integer(_) | Self::Real(_) => CollectionFieldKind::Number,
        }
    }

    fn to_object(&self) -> Result<Object> {
        Ok(match self {
            Self::Text(text) => encode_text_string(text).into(),
            Self::Date(date) => date.to_pdf_string().into(),
            Self::Integer(v) => (*v).into(),
            Self::Real(v) if !v.is_finite() => return Err(err("the numbers of a collection shall be finite")),
            Self::Real(v) => Object::Real(*v),
        })
    }
}

/// A value with an optional prefix (Tables 46 and 47).
#[derive(Debug, Clone, PartialEq)]
pub struct CollectionItem {
    /// The value. Telchar always writes one.
    pub value: Option<CollectionValue>,
    /// Text in front of the value that does not count for sorting, such as
    /// `Re: `.
    pub prefix: Option<String>,
}

impl CollectionItem {
    /// Sets the prefix.
    #[must_use]
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }
}

impl From<CollectionValue> for CollectionItem {
    fn from(value: CollectionValue) -> Self {
        Self { value: Some(value), prefix: None }
    }
}

impl From<&str> for CollectionItem {
    fn from(v: &str) -> Self {
        CollectionValue::Text(v.into()).into()
    }
}

impl From<String> for CollectionItem {
    fn from(v: String) -> Self {
        CollectionValue::Text(v).into()
    }
}

impl From<PdfDate> for CollectionItem {
    fn from(v: PdfDate) -> Self {
        CollectionValue::Date(v).into()
    }
}

impl From<i64> for CollectionItem {
    fn from(v: i64) -> Self {
        CollectionValue::Integer(v).into()
    }
}

impl From<f64> for CollectionItem {
    fn from(v: f64) -> Self {
        CollectionValue::Real(v).into()
    }
}

/// How viewers show a collection at first (`View`, Table 153).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CollectionView {
    /// All fields in columns.
    #[default]
    Details,
    /// Small icons with some fields.
    Tiles,
    /// Only the initial document; the files on demand.
    Hidden,
    /// The first of these layouts that the viewer supports (12.3.6,
    /// PDF 2.0). The last one shall not be [`CollectionLayout::Custom`].
    Navigator(Vec<CollectionLayout>),
}

/// The layout of a navigator (`Layout`, Table 160).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionLayout {
    /// Like [`CollectionView::Details`].
    Details,
    /// Like [`CollectionView::Tiles`].
    Tiles,
    /// Like [`CollectionView::Hidden`].
    Hidden,
    /// A strip of thumbnails and a preview of the selected file.
    FilmStrip,
    /// Thumbnails in random places.
    FreeForm,
    /// A large preview of one file with its fields.
    Linear,
    /// The folders and files as a tree.
    Tree,
    /// A layout that only some viewers know.
    Custom(String),
}

impl CollectionLayout {
    const STANDARD: [(&'static str, Self); 7] = [
        ("D", Self::Details),
        ("T", Self::Tiles),
        ("H", Self::Hidden),
        ("FilmStrip", Self::FilmStrip),
        ("FreeForm", Self::FreeForm),
        ("Linear", Self::Linear),
        ("Tree", Self::Tree),
    ];

    fn name(&self) -> &str {
        match self {
            Self::Custom(name) => name,
            other => Self::STANDARD.iter().find(|(_, l)| l == other).map_or("D", |(n, _)| n),
        }
    }

    pub(crate) fn from_name(name: &str) -> Self {
        let standard = Self::STANDARD.into_iter().find(|(n, _)| *n == name);
        standard.map_or_else(|| Self::Custom(name.into()), |(_, layout)| layout)
    }
}

/// Suggested colours of a collection, each as red, green and blue from 0 to 1
/// (Table 157, PDF 2.0).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CollectionColors {
    /// Behind everything.
    pub background: Option<[f64; 3]>,
    /// Behind the card of a file.
    pub card_background: Option<[f64; 3]>,
    /// The border of a card.
    pub card_border: Option<[f64; 3]>,
    /// The most important text.
    pub primary_text: Option<[f64; 3]>,
    /// Other text.
    pub secondary_text: Option<[f64; 3]>,
}

impl CollectionColors {
    pub(crate) const KEYS: [&'static str; 5] =
        ["Background", "CardBackground", "CardBorder", "PrimaryText", "SecondaryText"];

    fn values(&self) -> [Option<[f64; 3]>; 5] {
        [self.background, self.card_background, self.card_border, self.primary_text, self.secondary_text]
    }

    pub(crate) fn from_values(values: [Option<[f64; 3]>; 5]) -> Self {
        let [background, card_background, card_border, primary_text, secondary_text] = values;
        Self { background, card_background, card_border, primary_text, secondary_text }
    }
}

/// How the window is split between the files and the preview (Table 158,
/// PDF 2.0). Positions are percentages of the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CollectionSplit {
    /// Split horizontally.
    Horizontal(Option<f64>),
    /// Split vertically.
    Vertical(Option<f64>),
    /// Not split: only the files.
    Unsplit,
}

/// How viewers present the attached files of a document (Table 153). All
/// files that are attached with [`DocumentBuilder::attach_file`] or
/// [`DocumentBuilder::attach_file_in`] belong to the collection.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Collection {
    fields: Vec<(String, CollectionField)>,
    view: CollectionView,
    initial: Option<FileId>,
    sort: Vec<(String, bool)>,
    colors: Option<CollectionColors>,
    split: Option<CollectionSplit>,
    /// Entries of an existing collection that Telchar does not know.
    pub(crate) other: Dictionary,
    /// The navigator of an existing collection, and its layouts.
    pub(crate) navigator: Option<(Vec<CollectionLayout>, Object)>,
}

impl Collection {
    /// A collection without fields: viewers choose which ones they show.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a field after the others. `key` connects it with the values of
    /// the files, see [`AttachedFile::with_item`].
    #[must_use]
    pub fn with_field(mut self, key: impl Into<String>, field: CollectionField) -> Self {
        self.fields.push((key.into(), field));
        self
    }

    /// Removes the field with this key, also from the order of the files.
    #[must_use]
    pub fn without_field(mut self, key: &str) -> Self {
        self.fields.retain(|(k, _)| k != key);
        self.sort.retain(|(k, _)| k != key);
        self
    }

    /// Sets how the files are shown at first.
    #[must_use]
    pub fn with_view(mut self, view: CollectionView) -> Self {
        self.view = view;
        self
    }

    /// Shows this attached file at first, instead of the pages of the
    /// document itself.
    #[must_use]
    pub fn with_initial_file(mut self, file: FileId) -> Self {
        self.initial = Some(file);
        self
    }

    /// Shows the pages of the document at first again.
    #[must_use]
    pub fn without_initial_file(mut self) -> Self {
        self.initial = None;
        self
    }

    /// Removes the order of the files; see [`Collection::sorted_by`].
    #[must_use]
    pub fn unsorted(mut self) -> Self {
        self.sort.clear();
        self
    }

    pub(crate) fn initial(&self) -> Option<FileId> {
        self.initial
    }

    /// Sorts the files by a field. Further calls add fields that decide
    /// between files with the same value.
    #[must_use]
    pub fn sorted_by(mut self, key: impl Into<String>, ascending: bool) -> Self {
        self.sort.push((key.into(), ascending));
        self
    }

    /// Suggests colours.
    #[must_use]
    pub fn with_colors(mut self, colors: CollectionColors) -> Self {
        self.colors = Some(colors);
        self
    }

    /// Sets how the window is split.
    #[must_use]
    pub fn with_split(mut self, split: CollectionSplit) -> Self {
        self.split = Some(split);
        self
    }
}

/// Identifies a folder that was added to a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderId(pub(crate) usize);

/// A folder of a collection (Table 159, PDF 2.0).
#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub(crate) name: String,
    description: Option<String>,
    created: Option<PdfDate>,
    modified: Option<PdfDate>,
    items: Vec<(String, CollectionItem)>,
    thumbnail: Option<ObjectId>,
}

impl Folder {
    /// A folder. The name follows the rules for file names: 1 to 255
    /// characters, none of `/ \ : * " < > |`, and no period at the end.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), description: None, created: None, modified: None, items: Vec::new(), thumbnail: None }
    }

    /// Sets a description.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets when the folder was created.
    #[must_use]
    pub fn with_created(mut self, date: PdfDate) -> Self {
        self.created = Some(date);
        self
    }

    /// Sets when the files and folders in this folder last changed.
    #[must_use]
    pub fn with_modified(mut self, date: PdfDate) -> Self {
        self.modified = Some(date);
        self
    }

    /// Sets the value of a field of the collection.
    #[must_use]
    pub fn with_item(mut self, key: impl Into<String>, value: impl Into<CollectionItem>) -> Self {
        self.items.push((key.into(), value.into()));
        self
    }

    /// Sets a thumbnail (12.3.4), an image of the document in `DeviceGray`,
    /// `DeviceRGB` or an indexed colour space based on them.
    #[must_use]
    pub fn with_thumbnail(mut self, image: ObjectId) -> Self {
        self.thumbnail = Some(image);
        self
    }
}

/// An encrypted document inside of an unencrypted one, which tells readers
/// without the necessary security handler what to do (7.6.7).
#[derive(Debug, Clone, PartialEq)]
pub struct EncryptedPayload {
    data: Vec<u8>,
    filter: String,
    version: Option<String>,
    description: Option<String>,
    modified: PdfDate,
}

impl EncryptedPayload {
    /// `data` is the complete encrypted PDF file, and `filter` the name of
    /// the security handler that is needed to open it, which is the `Filter`
    /// of its encryption dictionary. The real name of
    /// the file is not stored, as 7.6.7 requires.
    #[must_use]
    pub fn new(data: impl Into<Vec<u8>>, filter: impl Into<String>, modified: PdfDate) -> Self {
        Self { data: data.into(), filter: filter.into(), version: None, description: None, modified }
    }

    /// Sets the version of the cryptographic filter: integers with periods
    /// between them, such as `1.0`.
    #[must_use]
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }

    /// Replaces the description, which names the cryptographic filter.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// Integers with periods between them (Table 28).
pub(crate) fn is_filter_version(text: &str) -> bool {
    text.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether the text is a file name in the sense of 12.3.5.2.
pub(crate) fn is_file_name(name: &str) -> bool {
    (1..=255).contains(&name.chars().count())
        && !name.contains(['\0', '/', '\\', ':', '*', '"', '<', '>', '|'])
        && !name.ends_with('.')
}

/// Names that only differ in case have the same value. Both steps are
/// necessary: `ß` is only equal to `SS` in upper case, and `ſ` to `s`.
pub(crate) fn normalize_case(name: &str) -> String {
    name.chars().flat_map(char::to_uppercase).flat_map(char::to_lowercase).collect()
}

/// Splits a name of the form `<3>name.pdf` into the number of the folder and
/// the name of the file (12.3.5.2). Other names belong to the root folder.
pub(crate) fn split_folder(key: &str) -> Option<(i64, &str)> {
    let (number, name) = key.strip_prefix('<')?.split_once('>')?;
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    // Numbers that are too large cannot be those of a folder.
    (digits && is_file_name(name)).then(|| (number.parse().unwrap_or(i64::MAX), name))
}

#[derive(Debug)]
pub(crate) struct FolderNode {
    pub(crate) parent: Option<usize>,
    pub(crate) folder: Folder,
    /// `ID`.
    pub(crate) number: i64,
    /// The object of an existing folder.
    pub(crate) id: Option<ObjectId>,
    /// Its other entries.
    pub(crate) entries: Dictionary,
    pub(crate) removed: bool,
}

/// The collection of a document that is being built.
#[derive(Debug, Default)]
pub(crate) struct CollectionParts {
    pub(crate) collection: Option<Collection>,
    /// The root first, and each folder after its parent unless an existing
    /// one was moved.
    pub(crate) folders: Vec<FolderNode>,
    payload: Option<FileId>,
    /// The types of the values that were given.
    pub(crate) values: Vec<(String, Option<CollectionFieldKind>)>,
}

impl CollectionParts {
    pub(crate) fn is_used(&self) -> bool {
        self.collection.is_some() || !self.folders.is_empty() || self.payload.is_some()
    }

    pub(crate) fn folder_mut(&mut self, folder: FolderId) -> Result<&mut FolderNode> {
        let node = self.folders.get_mut(folder.0).filter(|f| !f.removed);
        node.ok_or_else(|| err("the folder was not added to this document"))
    }

    /// The folder, unless it was removed.
    pub(crate) fn folder(&self, folder: FolderId) -> Result<&FolderNode> {
        let node = self.folders.get(folder.0).filter(|f| !f.removed);
        node.ok_or_else(|| err("the folder was not added to this document"))
    }
}

impl DocumentBuilder {
    /// Presents the attached files as a collection (12.3.5). Viewers without
    /// support for collections show the pages, which should say what the
    /// document contains.
    pub fn set_collection(&mut self, collection: Collection) -> Result<&mut Self> {
        if self.version() < Version::PDF_1_7 {
            return Err(err("collections require PDF 1.7 (12.3.5)"));
        }
        if self.collections.payload.is_some() {
            return Err(err("the collection of an unencrypted wrapper document is fixed (7.6.7)"));
        }
        self.collections.collection = Some(collection);
        Ok(self)
    }

    /// Adds a folder to the collection. The first one contains everything
    /// and has no parent.
    pub fn add_folder(&mut self, parent: Option<FolderId>, folder: Folder) -> Result<FolderId> {
        if self.version() < Version::PDF_2_0 {
            return Err(err("folders require PDF 2.0 (12.3.5.2)"));
        }
        match parent {
            None if !self.collections.folders.is_empty() => {
                return Err(err("only the first folder has no parent (12.3.5.2)"));
            }
            Some(parent) => drop(self.collections.folder(parent)?),
            None => {}
        }
        self.check_folder(&folder)?;
        let used: BTreeSet<i64> = self.collections.folders.iter().map(|f| f.number).collect();
        let number = match used.last() {
            None => 0,
            Some(last) if *last < MAX_FOLDER_NUMBER => last + 1,
            Some(_) => (0..MAX_FOLDER_NUMBER).find(|n| !used.contains(n)).unwrap_or(0),
        };
        let parent = parent.map(|p| p.0);
        let node = FolderNode { parent, folder, number, id: None, entries: Dictionary::new(), removed: false };
        self.collections.folders.push(node);
        Ok(FolderId(self.collections.folders.len() - 1))
    }

    pub(crate) fn check_folder(&self, folder: &Folder) -> Result<()> {
        if !is_file_name(&folder.name) {
            return Err(err(format!("{:?} is not a valid name for a folder (12.3.5.2)", folder.name)));
        }
        folder.thumbnail.map_or(Ok(()), |image| self.check_thumbnail(image))
    }

    /// Lists a file among the attachments of the document, in a folder of the
    /// collection. Its own name identifies it and shall be valid for a file
    /// in a folder, see [`Folder::new`].
    pub fn attach_file_in(&mut self, folder: FolderId, file: FileId) -> Result<()> {
        let number = self.collections.folder(folder)?.number;
        let name = self.object(file.object()).and_then(IndirectBody::dictionary).and_then(|d| d.get("UF"));
        let Some(Object::String(name)) = name else {
            return Err(err("the file was not added to this document or is not embedded"));
        };
        let name = decode_text_string(name.as_bytes())?.text;
        if !is_file_name(&name) {
            return Err(err(format!("{name:?} is not a valid name for a file in a folder (12.3.5.2)")));
        }
        self.attach_file(&format!("<{number}>{name}"), file)
    }

    /// Makes this document the unencrypted wrapper of an encrypted one
    /// (7.6.7). Programs that can open the encrypted document show it
    /// instead; the pages of this document tell everybody else what is
    /// needed. It cannot have other attachments or a collection.
    pub fn set_encrypted_payload(&mut self, payload: &EncryptedPayload) -> Result<&mut Self> {
        if self.version() < Version::PDF_2_0 {
            return Err(err("unencrypted wrapper documents require PDF 2.0 (7.6.7)"));
        }
        if self.collections.collection.is_some() {
            return Err(err("an unencrypted wrapper document cannot have another collection or payload (7.6.7)"));
        }
        if payload.filter.is_empty() || payload.filter.chars().any(char::is_control) {
            return Err(err("an encrypted payload needs the name of its cryptographic filter (Table 28)"));
        }
        if payload.version.as_deref().is_some_and(|v| !is_filter_version(v)) {
            return Err(err("the version of a cryptographic filter consists of integers and periods (Table 28)"));
        }
        match PdfFile::security_handler_name(&payload.data) {
            Ok(None) => return Err(err("the payload of an unencrypted wrapper document shall be encrypted (7.6.7)")),
            Ok(Some(handler)) if handler != payload.filter => {
                let filter = &payload.filter;
                return Err(err(format!("the payload needs the security handler {handler}, not {filter} (Table 28)")));
            }
            Ok(Some(_)) => {}
            Err(e) => return Err(err(format!("the encrypted payload is not a valid PDF file: {}", e.message))),
        }
        let default = || format!("This embedded file is encrypted using {}", payload.filter);
        let shown: String =
            payload.filter.chars().map(|c| if is_file_name(&format!("{c}_")) { c } else { '_' }).collect();
        let name = format!("{shown} Protected PDF.pdf");
        let file = AttachedFile::embedded(&name, payload.data.clone())
            .with_media_type("application/pdf")
            .with_modified(payload.modified)
            .with_description(payload.description.clone().unwrap_or_else(default));
        let file = self.add_file(&file)?;
        let mut dict = Dictionary::new()
            .with("Type", Object::name("EncryptedPayload"))
            .with("Subtype", Name::new(payload.filter.clone().into_bytes())?);
        if let Some(version) = &payload.version {
            dict.set("Version", Name::new(version.clone().into_bytes())?);
        }
        let specification = self.object_dictionary(file.object())?;
        specification.set("AFRelationship", Object::name("EncryptedPayload"));
        specification.set("EP", dict);
        self.attach_file(&name, file)?;
        self.associate_file(file)?;
        let collection = Collection::new().with_view(CollectionView::Hidden).with_initial_file(file);
        self.collections.collection = Some(collection);
        self.collections.payload = Some(file);
        Ok(self)
    }

    /// The collection item dictionary of a file or folder (Table 46).
    pub(crate) fn add_collection_items(&mut self, items: &[(String, CollectionItem)]) -> Result<Option<ObjectId>> {
        if items.is_empty() {
            return Ok(None);
        }
        let mut dict = Dictionary::new().with("Type", Object::name("CollectionItem"));
        for (key, item) in items {
            let Some(value) = &item.value else { return Err(err(format!("the collection item {key:?} has no value"))) };
            let object = match &item.prefix {
                None => value.to_object()?,
                Some(prefix) => Dictionary::new()
                    .with("Type", Object::name("CollectionSubitem"))
                    .with("D", value.to_object()?)
                    .with("P", encode_text_string(prefix))
                    .into(),
            };
            let name = Name::new(key.clone().into_bytes())?;
            if dict.get_bytes(name.as_bytes()).is_some() {
                return Err(err(format!("the collection item {key:?} is given twice, or its key is reserved")));
            }
            dict.insert(name, object);
            self.collections.values.push((key.clone(), Some(value.kind())));
        }
        Ok(Some(self.add_object(dict)))
    }

    /// Writes the collection. The files are still in `files.attached`.
    pub(crate) fn write_collection(&mut self, catalog: &mut Dictionary) -> Result<()> {
        let parts = std::mem::take(&mut self.collections);
        if parts.payload.is_some() {
            if self.files.attached.len() != 1 {
                return Err(err("an unencrypted wrapper document shall have no other attachments (7.6.7)"));
            }
            if self.is_encrypted() {
                return Err(err("an unencrypted wrapper document shall not be encrypted (7.6.7)"));
            }
            if let Some(unfit) = self.requirements.iter().find(|r| r.is_unfit_for_wrapper()) {
                let name = unfit.name();
                return Err(err(format!("an unencrypted wrapper document should not require {name} (Table 275)")));
            }
        }
        let Some(collection) = parts.collection else {
            return match (parts.folders.is_empty(), parts.values.is_empty()) {
                (true, true) => Ok(()),
                _ => Err(err("folders and collection items need a collection (12.3.5)")),
            };
        };
        let mut d = collection.other.clone().with("Type", Object::name("Collection"));
        let modern = self.version() >= Version::PDF_2_0;

        let mut schema = Dictionary::new().with("Type", Object::name("CollectionSchema"));
        for (order, (key, field)) in collection.fields.iter().enumerate() {
            if field.kind == CollectionFieldKind::CompressedSize && !modern {
                return Err(err("the compressed size as a field requires PDF 2.0 (Table 155)"));
            }
            let mut f = Dictionary::new()
                .with("Type", Object::name("CollectionField"))
                .with("Subtype", Object::name(field.kind.name()))
                .with("N", encode_text_string(&field.name))
                .with("O", order);
            if !field.visible {
                f.set("V", false);
            }
            if field.editable {
                f.set("E", true);
            }
            let name = Name::new(key.clone().into_bytes())?;
            if schema.get_bytes(name.as_bytes()).is_some() {
                return Err(err(format!("the field {key:?} of the collection exists twice, or its key is reserved")));
            }
            schema.insert(name, f);
        }
        if !collection.fields.is_empty() {
            d.set("Schema", schema);
        }

        if let Some(file) = collection.initial {
            let key = self.files.attached.iter().find(|(_, f)| **f == file).map(|(key, _)| key.clone());
            let key = key.ok_or_else(|| err("the initial file of a collection shall be attached (Table 153)"))?;
            d.set("D", PdfString::literal(key));
        }
        let view = match &collection.view {
            CollectionView::Details => "D",
            CollectionView::Tiles => "T",
            CollectionView::Hidden => "H",
            CollectionView::Navigator(layouts) => {
                if !modern {
                    return Err(err("navigators require PDF 2.0 (12.3.6)"));
                }
                if matches!(layouts.last(), None | Some(CollectionLayout::Custom(_))) {
                    return Err(err("the last layout of a navigator shall be one of the standard (Table 160)"));
                }
                let names = layouts.iter().map(|l| Ok(Name::new(l.name().as_bytes().to_vec())?.into()));
                let mut names = names.collect::<Result<Vec<Object>>>()?;
                let layout = if names.len() == 1 { names.remove(0) } else { Object::Array(names) };
                let navigator = Dictionary::new().with("Type", Object::name("Navigator")).with("Layout", layout);
                let navigator = match collection.navigator.as_ref().filter(|(known, _)| known == layouts) {
                    Some((_, object)) => object.clone(),
                    None => self.add_object(navigator).into(),
                };
                d.set("Navigator", navigator);
                "C"
            }
        };
        d.set("View", Object::name(view));

        let field = |key: &str| collection.fields.iter().find(|(k, _)| k == key).map(|(_, field)| field);
        if !collection.sort.is_empty() {
            let mut keys = Vec::new();
            for (key, _) in &collection.sort {
                if field(key).is_none() {
                    return Err(err(format!("the collection is sorted by {key:?}, which is not a field (Table 156)")));
                }
                keys.push(Object::from(Name::new(key.clone().into_bytes())?));
            }
            let mut orders: Vec<Object> = collection.sort.iter().map(|(_, ascending)| (*ascending).into()).collect();
            let (keys, orders) = match keys.len() {
                1 => (keys.remove(0), orders.remove(0)),
                _ => (Object::Array(keys), Object::Array(orders)),
            };
            let sort = Dictionary::new().with("Type", Object::name("CollectionSort"));
            d.set("Sort", sort.with("S", keys).with("A", orders));
        }

        if (collection.colors.is_some() || collection.split.is_some()) && !modern {
            return Err(err("the colours and the split of a collection require PDF 2.0 (Table 153)"));
        }
        if let Some(colors) = &collection.colors {
            let mut c = Dictionary::new().with("Type", Object::name("CollectionColors"));
            for (key, color) in CollectionColors::KEYS.into_iter().zip(colors.values()) {
                let Some(color) = color else { continue };
                if !color.iter().all(|v| (0.0..=1.0).contains(v)) {
                    return Err(err("the colours of a collection shall be 0 to 1 (Table 157)"));
                }
                c.set(key, Object::Array(color.map(Object::from).to_vec()));
            }
            d.set("Colors", c);
        }
        if let Some(split) = collection.split {
            let (direction, position) = match split {
                CollectionSplit::Horizontal(position) => ("H", position),
                CollectionSplit::Vertical(position) => ("V", position),
                CollectionSplit::Unsplit => ("N", None),
            };
            let mut s = Dictionary::new()
                .with("Type", Object::name("CollectionSplit"))
                .with("Direction", Object::name(direction));
            if let Some(position) = position {
                if !(0.0..=100.0).contains(&position) {
                    return Err(err("the position of the split shall be 0 to 100 (Table 158)"));
                }
                s.set("Position", position);
            }
            d.set("Split", s);
        }

        if !parts.folders.is_empty() {
            d.set("Folders", self.write_folders(&parts.folders, collection.sort.is_empty())?);
        }
        // The values of the folders were added just now.
        let values = std::mem::take(&mut self.collections.values);
        for (key, kind) in parts.values.iter().chain(&values) {
            match field(key) {
                None => return Err(err(format!("the collection has no field {key:?} (7.11.6)"))),
                Some(field) if Some(field.kind) != *kind => {
                    return Err(err(format!("a value has another type than the field {key:?} (Table 46)")));
                }
                Some(_) => {}
            }
        }
        catalog.set("Collection", d);
        Ok(())
    }

    /// Writes the folders and checks the names of the files in them.
    pub(crate) fn write_folders(&mut self, folders: &[FolderNode], by_name: bool) -> Result<ObjectId> {
        let mut names: BTreeSet<(usize, String)> = BTreeSet::new();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); folders.len()];
        for (index, node) in folders.iter().enumerate().filter(|(_, f)| !f.removed) {
            let Some(parent) = node.parent else { continue };
            children[parent].push(index);
            if !names.insert((parent, normalize_case(&node.folder.name))) {
                return Err(err(format!("a folder contains {:?} twice (12.3.5.2)", node.folder.name)));
            }
        }
        for key in self.files.attached.keys() {
            let key = decode_text_string(key)?.text;
            let Some((number, name)) = split_folder(&key) else { continue };
            let folder = folders.iter().position(|f| f.number == number && !f.removed);
            let folder = folder.ok_or_else(|| err(format!("the attachment {key:?} names a missing folder")))?;
            if !names.insert((folder, normalize_case(name))) {
                return Err(err(format!("a folder contains {name:?} twice (12.3.5.2)")));
            }
        }
        if by_name {
            children.iter_mut().for_each(|c| c.sort_by_key(|&i| normalize_case(&folders[i].folder.name)));
        }
        let mut ids: Vec<ObjectId> = Vec::with_capacity(folders.len());
        for node in folders {
            ids.push(match node.id {
                Some(id) => id,
                // Nothing refers to it.
                None if node.removed => ObjectId { number: 0, generation: 0 },
                None => self.reserve(),
            });
        }
        for (index, node) in folders.iter().enumerate().filter(|(_, f)| !f.removed) {
            let folder = &node.folder;
            let mut d = node
                .entries
                .clone()
                .with("Type", Object::name("Folder"))
                .with("ID", node.number)
                .with("Name", encode_text_string(&folder.name));
            match node.parent {
                Some(parent) => {
                    d.set("Parent", ids[parent]);
                    let siblings = &children[parent];
                    let next = siblings.iter().position(|&s| s == index).and_then(|at| siblings.get(at + 1));
                    if let Some(&next) = next {
                        d.set("Next", ids[next]);
                    }
                }
                // So that other programs can add folders.
                None => d.set("Free", free_numbers(folders)),
            }
            if let Some(&child) = children[index].first() {
                d.set("Child", ids[child]);
            }
            if let Some(items) = self.add_collection_items(&folder.items)? {
                d.set("CI", items);
            }
            if let Some(description) = &folder.description {
                d.set("Desc", encode_text_string(description));
            }
            for (key, date) in [("CreationDate", &folder.created), ("ModDate", &folder.modified)] {
                if let Some(date) = date {
                    d.set(key, date.to_pdf_string());
                }
            }
            if let Some(image) = folder.thumbnail {
                d.set("Thumb", image);
            }
            self.set_object(ids[index], d)?;
        }
        Ok(ids[0])
    }
}

/// The ranges of numbers that folders do not use (Table 159).
fn free_numbers(folders: &[FolderNode]) -> Object {
    let mut used: Vec<i64> = folders.iter().filter(|f| !f.removed).map(|f| f.number).collect();
    used.sort_unstable();
    let mut ranges = Vec::new();
    let mut next = 0;
    for number in used {
        if number > next {
            ranges.extend([Object::from(next), (number - 1).into()]);
        }
        next = number.saturating_add(1);
    }
    if next <= MAX_FOLDER_NUMBER {
        ranges.extend([Object::from(next), MAX_FOLDER_NUMBER.into()]);
    }
    Object::Array(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        let longest = "a".repeat(255);
        for name in ["a", ".a", "a b.txt", "名前", longest.as_str()] {
            assert!(is_file_name(name), "{name}");
        }
        let long = "ä".repeat(256);
        for name in ["", "a.", "a/b", "a\\b", "a:", "*", "\"", "<", ">", "|", "a\0", long.as_str()] {
            assert!(!is_file_name(name), "{name}");
        }
        assert_eq!(normalize_case("Straße"), normalize_case("STRASSE"));
        assert_eq!(normalize_case("ΣΑΣ"), normalize_case("σας"));
        assert_ne!(normalize_case("a"), normalize_case("ä"));
    }

    #[test]
    fn names_with_folders() {
        assert_eq!(split_folder("<3>a.txt"), Some((3, "a.txt")));
        assert_eq!(split_folder("<99999999999999999999>a"), Some((i64::MAX, "a")));
        for key in ["a.txt", "<>a", "<3>", "<3a>a", "<-3>a", "<3", "3>a", "<3>a<4>"] {
            assert_eq!(split_folder(key), None, "{key}");
        }
    }

    #[test]
    fn kinds_are_in_order() {
        for (index, (_, kind)) in CollectionFieldKind::ALL.into_iter().enumerate() {
            assert_eq!(kind as usize, index);
        }
    }
}
