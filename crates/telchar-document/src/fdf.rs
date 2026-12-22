//! Forms data format (ISO 32000-2 12.7.8): values of form fields and
//! annotations in a file of their own.
//!
//! ```
//! use telchar_document::{Fdf, FdfValue};
//!
//! // Data for a form, for example from a database.
//! let fdf = Fdf::new().with_field("person.name", "Erika Mustermann").with_field("newsletter", FdfValue::state("Yes")?);
//! let bytes = fdf.write()?;
//!
//! let read = Fdf::parse(&bytes)?;
//! assert_eq!(read.field("person.name").unwrap().value, Some("Erika Mustermann".into()));
//! # Ok::<(), telchar_syntax::Error>(())
//! ```
//!
//! [`Document::export_fields`], [`Document::export_annotations`],
//! [`FormFiller::import`] and [`Annotator::import`] exchange the data with
//! documents. [`Fdf::parse_xfdf`] and [`Fdf::write_xfdf`] read and write the
//! XML form of the data.
//!
//! [`Document::export_fields`]: crate::Document::export_fields
//! [`Document::export_annotations`]: crate::Document::export_annotations
//! [`FormFiller::import`]: crate::FormFiller::import
//! [`Annotator::import`]: crate::Annotator::import

use crate::builder::{DocumentBuilder, references, renumber};
use crate::button::IconFit;
use crate::decode::decode_stream;
use crate::east_asian::EastAsian;
use crate::rich_text::RichText;
use crate::structure::err;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use telchar_file::{FdfFile, IncrementalUpdate, PdfFile, Version};
use telchar_filters::flate_stream;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result, decode_text_string,
    encode_text_string, read_text_string,
};

/// Upper bound on the depth of the field tree.
const MAX_DEPTH: usize = 64;
/// Upper bound on fields, guarding against malicious files.
const MAX_FIELDS: usize = 1_000_000;

/// The value of a field in an FDF file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FdfValue {
    /// The text of a text field, or the selected option of a choice field.
    /// Empty if there is no value.
    Text(String),
    /// The state of a check box or of radio buttons, `Off` for none. It is
    /// the name of an appearance and not always the exported value (12.7.5.2).
    State(Name),
    /// The selected options of a list box.
    Selected(Vec<String>),
    /// The file that a field with the flag `FileSelect` names (12.7.5.3).
    File {
        /// Its name. Never use it as a path without checks.
        name: String,
        /// Its contents, if they are in the FDF file.
        data: Option<Vec<u8>>,
    },
}

impl FdfValue {
    /// The state of a check box or of radio buttons.
    pub fn state(name: impl Into<Vec<u8>>) -> Result<Self> {
        Ok(Self::State(Name::new(name.into())?))
    }

    fn to_object(&self, file: &mut FdfFile) -> Result<Object> {
        Ok(match self {
            Self::Text(text) => encode_text_string(text).into(),
            Self::State(name) => Object::Name(name.clone()),
            Self::Selected(texts) => Object::Array(texts.iter().map(|t| encode_text_string(t).into()).collect()),
            Self::File { name, data } => file_object(file, name, data.as_deref())?,
        })
    }
}

impl From<&str> for FdfValue {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for FdfValue {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

/// How an FDF file changes flags of a field or of its widgets (Table 249).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlagChange {
    /// `Ff` or `F`: replaces all flags. Then the others do not matter.
    pub replace: Option<i64>,
    /// `SetFf` or `SetF`: the bits to turn on.
    pub set: i64,
    /// `ClrFf` or `ClrF`: the bits to turn off, after those to turn on.
    pub clear: i64,
}

impl FlagChange {
    /// The flags after the change.
    #[must_use]
    pub fn apply(self, flags: i64) -> i64 {
        self.replace.unwrap_or((flags | self.set) & !self.clear)
    }

    fn read(file: &FdfFile, dict: &Dictionary, keys: [&str; 3]) -> Result<Self> {
        let get = |key: &str| match dict.get(key).map(|o| file.resolve(o)).transpose()? {
            None | Some(Object::Null) => Ok(None),
            Some(Object::Integer(flags)) => Ok(Some(flags)),
            Some(_) => Err(err(format!("{key} shall be an integer (Table 249)"))),
        };
        Ok(Self { replace: get(keys[0])?, set: get(keys[1])?.unwrap_or(0), clear: get(keys[2])?.unwrap_or(0) })
    }

    fn write(self, dict: &mut Dictionary, keys: [&'static str; 3]) {
        if let Some(flags) = self.replace {
            dict.set(keys[0], flags);
            return;
        }
        for (key, flags) in [(keys[1], self.set), (keys[2], self.clear)] {
            if flags != 0 {
                dict.set(key, flags);
            }
        }
    }
}

const FIELD_FLAGS: [&str; 3] = ["Ff", "SetFf", "ClrFf"];
const WIDGET_FLAGS: [&str; 3] = ["F", "SetF", "ClrF"];

/// What a push-button shows according to an FDF file (`AP`, `APRef` and `IF`,
/// Table 249).
///
/// With [`FdfAppearance::fit`], the forms are the icons of the button, which
/// keeps its border and caption. Without it, they are its whole appearance.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FdfAppearance {
    /// For the normal, rollover and down appearance.
    pub(crate) faces: [Option<FdfFace>; 3],
    /// `IF`: how the icons fill their space.
    pub fit: Option<IconFit>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FdfFace {
    /// A form XObject of the FDF file.
    Form(ObjectId),
    /// A named page, in another file if that has a name.
    Page(String, Option<String>),
}

const FACES: [&str; 3] = ["N", "R", "D"];

impl FdfAppearance {
    /// The contents of a named page or template of the document that has the
    /// form ([`DocumentBuilder::name_page`]).
    #[must_use]
    pub fn of_page(name: impl Into<String>) -> Self {
        Self { faces: [Some(FdfFace::Page(name.into(), None)), None, None], fit: None }
    }

    /// Sets the named page that the button shows while the cursor is over it.
    #[must_use]
    pub fn with_rollover_page(mut self, name: impl Into<String>) -> Self {
        self.faces[1] = Some(FdfFace::Page(name.into(), None));
        self
    }

    /// Sets the named page that the button shows while it is pressed.
    #[must_use]
    pub fn with_down_page(mut self, name: impl Into<String>) -> Self {
        self.faces[2] = Some(FdfFace::Page(name.into(), None));
        self
    }

    /// Uses the appearances as icons.
    #[must_use]
    pub fn as_icons(mut self, fit: IconFit) -> Self {
        self.fit = Some(fit);
        self
    }

    /// The names of the pages that it refers to, for the normal, rollover
    /// and down appearance.
    #[must_use]
    pub fn pages(&self) -> [Option<&str>; 3] {
        self.faces.each_ref().map(|face| match face {
            Some(FdfFace::Page(name, _)) => Some(name.as_str()),
            _ => None,
        })
    }

    fn read(file: &FdfFile, field: &Dictionary) -> Result<Option<Self>> {
        let dictionary = |key: &str| match field.get(key).map(|o| file.resolve(o)).transpose()? {
            None | Some(Object::Null) => Ok(None),
            Some(Object::Dictionary(dict)) => Ok(Some(dict)),
            Some(_) => Err(err(format!("{key} of a field shall be a dictionary (Table 249)"))),
        };
        let mut out = Self::default();
        // With AP, APRef does not count.
        if let Some(ap) = dictionary("AP")? {
            for (face, key) in out.faces.iter_mut().zip(FACES) {
                *face = match ap.get(key).map(|o| file.resolve(o)).transpose()? {
                    None | Some(Object::Null) => None,
                    Some(Object::Reference(id)) => Some(FdfFace::Form(id)),
                    Some(_) => return Err(err("appearances in FDF files shall be streams (Table 249)")),
                };
            }
        } else if let Some(pages) = dictionary("APRef")? {
            for (face, key) in out.faces.iter_mut().zip(FACES) {
                if let Some(Object::Dictionary(page)) = pages.get(key).map(|o| file.resolve(o)).transpose()? {
                    let (name, source) = read_page_reference(file, &page)?;
                    *face = Some(FdfFace::Page(name, source));
                }
            }
        }
        if let Some(fit) = dictionary("IF")? {
            out.fit = Some(IconFit::read(&fit, &|o| file.resolve(o))?);
        }
        Ok(Some(out).filter(|out| *out != Self::default()))
    }

    fn write(
        &self,
        file: &mut FdfFile,
        dict: &mut Dictionary,
        numbers: &mut BTreeMap<ObjectId, ObjectId>,
        source: &FdfFile,
    ) -> Result<()> {
        let (mut forms, mut pages) = (Dictionary::new(), Dictionary::new());
        for (face, key) in self.faces.iter().zip(FACES) {
            match face {
                None => {}
                Some(FdfFace::Form(id)) => forms.set(key, copy_object(file, *id, numbers, source)?),
                Some(FdfFace::Page(name, other)) => pages.set(key, page_reference(file, name, other.as_deref())?),
            }
        }
        if !forms.is_empty() && !pages.is_empty() {
            return Err(err("a button shall not have appearances and named pages (APRef, Table 249)"));
        }
        for (key, entries) in [("AP", forms), ("APRef", pages)] {
            if !entries.is_empty() {
                dict.set(key, entries);
            }
        }
        if let Some(fit) = &self.fit {
            fit.check()?;
            dict.set("IF", fit.to_dictionary());
        }
        Ok(())
    }
}

/// Copies an object of `source` with everything that it refers to.
fn copy_object(
    file: &mut FdfFile,
    id: ObjectId,
    numbers: &mut BTreeMap<ObjectId, ObjectId>,
    source: &FdfFile,
) -> Result<ObjectId> {
    if let Some(&new) = numbers.get(&id) {
        return Ok(new);
    }
    let body = source.get(id).cloned().ok_or_else(|| err("the form data do not have the object of an appearance"))?;
    let new = file.reserve()?;
    numbers.insert(id, new);
    define_copy(file, new, body, numbers, &|id| Ok(source.get(id).cloned()))?;
    Ok(new)
}

/// A named page reference dictionary (Table 253).
fn page_reference(file: &mut FdfFile, name: &str, source: Option<&str>) -> Result<Dictionary> {
    let mut dict = Dictionary::new().with("Name", encode_text_string(name));
    if let Some(source) = source {
        dict.set("F", file_object(file, source, None)?);
    }
    Ok(dict)
}

fn read_page_reference(file: &FdfFile, dict: &Dictionary) -> Result<(String, Option<String>)> {
    let name = text(file, dict, "Name")?;
    let name = name.ok_or_else(|| err("a named page reference shall have a Name (Table 253)"))?;
    let source = dict.get("F").map(|o| read_file(file, o)).transpose()?.flatten();
    Ok((name, source.map(|(name, _)| name)))
}

/// A new page that FDF data describe (Table 251), made from templates.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FdfPage {
    /// The templates, whose contents are on top of each other.
    pub templates: Vec<FdfTemplate>,
}

/// A template for a page (Table 252).
#[derive(Debug, Clone, PartialEq)]
pub struct FdfTemplate {
    /// The name of the template.
    pub name: String,
    /// The file that has it; `None` is the document of the form.
    pub source: Option<String>,
    /// The data for the fields of the template.
    pub fields: Vec<FdfField>,
    /// Whether fields get other names if the document has their names
    /// already. Otherwise they have the same value as those.
    pub rename: bool,
}

impl FdfTemplate {
    /// A template of the document.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), source: None, fields: Vec::new(), rename: true }
    }
}

/// ECMAScript programs in an FDF file (Table 248). Telchar neither runs them
/// nor takes them over.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FdfScripts {
    /// `Before`: runs before the data are imported.
    pub before: Option<String>,
    /// `After`: runs when they are imported.
    pub after: Option<String>,
    /// `AfterPermsReady`: runs after that, when the usage rights are known.
    pub after_permissions: Option<String>,
    /// `Doc`: names and programs to add to those of the document.
    pub document: Vec<(String, String)>,
}

/// A field in an FDF file (Table 249).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FdfField {
    /// The fully qualified name (12.7.4.2).
    pub name: String,
    /// `V`. Nothing leaves the value in the document as it is.
    pub value: Option<FdfValue>,
    /// `RV`: the text of a rich text field with its formats.
    pub rich: Option<RichText>,
    /// Changes of the field flags (Tables 227, 229, 231 and 233).
    pub flags: FlagChange,
    /// Changes of the annotation flags of its widgets (Table 167).
    pub widget_flags: FlagChange,
    /// `AP`, `APRef` and `IF`: what a push-button shows.
    pub appearance: Option<FdfAppearance>,
    /// `Opt`: new options of a choice field.
    pub options: Option<Vec<String>>,
    /// The keys of entries that Telchar does not read, such as actions.
    /// They are not written.
    pub ignored: Vec<String>,
}

/// An annotation in an FDF file (12.7.8.3.4).
#[derive(Debug, Clone, PartialEq)]
pub struct FdfAnnotation {
    /// The page on which it belongs, counted from 0.
    pub page: usize,
    /// The type, such as `Highlight` (Table 171).
    pub subtype: String,
    /// `NM`: the name that identifies it on its page.
    pub name: Option<String>,
    /// `T`: who added it.
    pub author: Option<String>,
    /// `Contents`
    pub contents: Option<String>,
    /// `IRT`: the name of the annotation that it answers.
    pub reply_to: Option<String>,
    /// All entries. References are to objects of the FDF file.
    pub dict: Dictionary,
    /// Its object in the FDF file.
    pub(crate) id: ObjectId,
}

/// The contents of an FDF file (Table 246).
#[derive(Debug, Clone, PartialEq)]
pub struct Fdf {
    /// The version of PDF to which the file conforms.
    pub version: Version,
    /// `F`: the document from which the data come, or for which they are.
    /// Never use it as a path without checks.
    pub source: Option<String>,
    /// `ID`: the identifier of that document (14.4).
    pub source_id: Option<(Vec<u8>, Vec<u8>)>,
    /// The fields that have a value or a change, with fully qualified names.
    pub fields: Vec<FdfField>,
    /// `Status`: a message for the user, for example of the server that
    /// received a form.
    pub status: Option<String>,
    /// `Target`: the name of the browser frame for the document.
    pub target: Option<String>,
    /// The document itself, if the file has it (`EmbedForm`, Table 240).
    pub source_data: Option<Vec<u8>>,
    /// `Differences`: all incremental updates of the document since it was
    /// opened, see [`Document::updates_since`] and [`Fdf::apply_updates`].
    ///
    /// [`Document::updates_since`]: crate::Document::updates_since
    pub differences: Option<Vec<u8>>,
    /// `EmbeddedFDFs`: names and contents of other FDF files.
    pub embedded: Vec<(String, Vec<u8>)>,
    /// `Pages`: new pages from templates. Such data have neither fields nor
    /// a status.
    pub pages: Vec<FdfPage>,
    /// `JavaScript`: programs.
    pub scripts: FdfScripts,
    /// The keys of entries that Telchar does not read, such as encrypted
    /// FDF files within this one; in XFDF files, elements and attributes such
    /// as `annots/link`. They are not written.
    pub ignored: Vec<String>,
    pub(crate) annotations: Vec<FdfAnnotation>,
    /// The objects to which the annotations refer.
    pub(crate) objects: FdfFile,
}

impl Default for Fdf {
    fn default() -> Self {
        Self::new()
    }
}

/// The encoding of texts without byte order mark (`Encoding`, Table 246).
enum Encoding {
    /// `utf_8`, `utf_16`, or `PDFDocEncoding`.
    Named(Option<String>),
    Table(EastAsian),
}

impl Encoding {
    fn decode(&self, bytes: &[u8]) -> Result<String> {
        let has_mark = [&[0xFE, 0xFF][..], &[0xEF, 0xBB, 0xBF]].iter().any(|mark| bytes.starts_with(mark));
        let bad = || err("a string in the FDF file does not have the encoding of the file (Table 246)");
        let name = match self {
            Self::Table(table) if !has_mark => return table.decode(bytes),
            Self::Table(_) => None,
            Self::Named(name) => name.as_deref(),
        };
        match name {
            Some("utf_8") if !has_mark => String::from_utf8(bytes.to_vec()).map_err(|_| bad()),
            Some("utf_16") if !has_mark => {
                let (pairs, rest) = bytes.as_chunks::<2>();
                let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_be_bytes(pair)).collect();
                if rest.is_empty() { String::from_utf16(&units).map_err(|_| bad()) } else { Err(bad()) }
            }
            None | Some("PDFDocEncoding") => Ok(decode_text_string(bytes)?.text),
            Some(_) if !has_mark && !bytes.is_ascii() => {
                Err(Error::unsupported("12.7.8.3", "encodings of FDF files that are not in Table 246"))
            }
            Some(_) => Ok(decode_text_string(bytes)?.text),
        }
    }
}

fn text(file: &FdfFile, dict: &Dictionary, key: &str) -> Result<Option<String>> {
    match dict.get(key).map(|o| file.resolve(o)).transpose()? {
        Some(Object::String(s)) => Ok(Some(read_text_string(s.as_bytes()))),
        _ => Ok(None),
    }
}

impl Fdf {
    /// A file without data.
    #[must_use]
    pub fn new() -> Self {
        Self {
            version: Version { major: 1, minor: 2 },
            source: None,
            source_id: None,
            fields: Vec::new(),
            status: None,
            target: None,
            ignored: Vec::new(),
            source_data: None,
            differences: None,
            embedded: Vec::new(),
            pages: Vec::new(),
            scripts: FdfScripts::default(),
            annotations: Vec::new(),
            objects: FdfFile::new(),
        }
    }

    /// The document with the incremental updates of `differences`, which
    /// have for example its signatures. `original` is the file that was
    /// opened when the form was filled in.
    ///
    /// The fields of the form data are only a copy of the values in the
    /// updates. If these are signed, the latter count (Table 246).
    pub fn apply_updates(&self, original: &[u8]) -> Result<Vec<u8>> {
        let updates =
            self.differences.as_deref().ok_or_else(|| err("the form data have no Differences (Table 246)"))?;
        let mut out = original.to_vec();
        out.extend_from_slice(updates);
        // An update refers to the cross-reference section before it.
        let file = PdfFile::parse(&out)?;
        let before = PdfFile::parse(original)?;
        let is_update = file.sections().len() > before.sections().len();
        if !updates.is_empty() && !is_update {
            return Err(err("Differences does not belong to this file (Table 246)"));
        }
        Ok(out)
    }

    /// Adds a field with a value.
    #[must_use]
    pub fn with_field(mut self, name: impl Into<String>, value: impl Into<FdfValue>) -> Self {
        self.fields.push(FdfField { name: name.into(), value: Some(value.into()), ..FdfField::default() });
        self
    }

    /// Sets the name of the document to which the data belong.
    #[must_use]
    pub fn with_source(mut self, name: impl Into<String>) -> Self {
        self.source = Some(name.into());
        self
    }

    /// The field with this fully qualified name.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&FdfField> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// The annotations.
    #[must_use]
    pub fn annotations(&self) -> &[FdfAnnotation] {
        &self.annotations
    }

    /// Reads an FDF file.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut file = FdfFile::parse(bytes)?;
        let dictionary = |object: Option<&Object>, what: &str| match object.map(|o| file.resolve(o)).transpose()? {
            Some(Object::Dictionary(dict)) => Ok(dict),
            _ => Err(err(format!("{what} shall be a dictionary (12.7.8.3)"))),
        };
        let catalog = dictionary(file.trailer().get("Root"), "the catalog of an FDF file")?;
        let fdf = dictionary(catalog.get("FDF"), "FDF")?;
        let mut out = Self::new();
        out.version = file.header_version().unwrap_or(out.version);
        if let Some(version) = catalog.get_name("Version") {
            out.version = out.version.max(Version::parse(version.as_bytes())?);
        }
        let encoding = match fdf.get("Encoding").map(|o| file.resolve(o)).transpose()? {
            Some(Object::Name(name)) => Some(String::from_utf8_lossy(name.as_bytes()).into_owned()),
            _ => None,
        };
        let encoding = match encoding.as_deref().map(EastAsian::new).transpose()?.flatten() {
            Some(table) => Encoding::Table(table),
            None => Encoding::Named(encoding),
        };
        if let Some((name, data)) = fdf.get("F").map(|o| read_file(&file, o)).transpose()?.flatten() {
            (out.source, out.source_data) = (Some(name), data);
        }
        if let Some(Object::Array(id)) = fdf.get("ID").map(|o| file.resolve(o)).transpose()? {
            let parts = id.iter().map(|o| file.resolve(o)).collect::<Result<Vec<Object>>>()?;
            let [Object::String(first), Object::String(second)] = &parts[..] else {
                return Err(err("ID shall be an array of two byte strings (Table 246)"));
            };
            out.source_id = Some((first.as_bytes().to_vec(), second.as_bytes().to_vec()));
        }
        out.status = text(&file, &fdf, "Status")?;
        out.target = text(&file, &fdf, "Target")?;
        if fdf.contains_key("Pages") && (fdf.contains_key("Fields") || fdf.contains_key("Status")) {
            return Err(err("Pages shall not be present together with Fields or Status (Table 246)"));
        }
        out.differences = match fdf.get("Differences").map(|o| file.resolve(o)).transpose()? {
            None | Some(Object::Null) => None,
            Some(object) => {
                let data = stream_data(&file, &object)?;
                Some(data.ok_or_else(|| err("Differences shall be a stream (Table 246)"))?)
            }
        };
        for object in array(&file, &fdf, "EmbeddedFDFs")? {
            match read_file(&file, &object)? {
                Some((name, Some(data))) => out.embedded.push((name, data)),
                _ if out.ignored.is_empty() => out.ignored.push("EmbeddedFDFs".to_owned()),
                _ => {}
            }
        }
        out.pages = read_pages(&file, &fdf, &encoding)?;
        out.scripts = read_scripts(&file, &fdf)?;
        out.fields = read_fields(&file, &fdf, &encoding)?;
        out.annotations = read_annotations(&mut file, &fdf)?;
        out.objects = file;
        Ok(out)
    }

    /// Writes the file. Its media type is `application/fdf`, for older
    /// programs `application/vnd.fdf`, and its extension `.fdf`.
    pub fn write(&self) -> Result<Vec<u8>> {
        let mut version = self.version;
        let mut file = FdfFile::new();
        let root = file.reserve()?;
        let mut fdf = Dictionary::new();
        // The objects of appearances and annotations that are copied.
        let mut numbers = BTreeMap::new();
        if let Some(name) = &self.source {
            if !name.is_ascii() {
                version = version.max(Version::PDF_1_7);
            }
            fdf.set("F", file_object(&mut file, name, self.source_data.as_deref())?);
        } else if self.source_data.is_some() {
            return Err(err("the document in the form data shall have a name (Table 240)"));
        }
        if let Some(updates) = &self.differences {
            fdf.set("Differences", file.add(flate_stream(Dictionary::new(), updates))?);
        }
        if !self.embedded.is_empty() {
            let files = self.embedded.iter().map(|(name, data)| file_object(&mut file, name, Some(data)));
            fdf.set("EmbeddedFDFs", Object::Array(files.collect::<Result<_>>()?));
        }
        if !self.pages.is_empty() {
            if !self.fields.is_empty() || self.status.is_some() {
                return Err(err("form data with pages shall have neither fields nor a status (Table 246)"));
            }
            let mut pages = Vec::with_capacity(self.pages.len());
            for page in &self.pages {
                let mut templates = Vec::with_capacity(page.templates.len());
                for template in &page.templates {
                    let reference = page_reference(&mut file, &template.name, template.source.as_deref())?;
                    let mut dict = Dictionary::new().with("TRef", reference);
                    if !template.fields.is_empty() {
                        let fields = field_tree(&template.fields, &mut file, &mut numbers, &self.objects)?;
                        dict.set("Fields", fields);
                    }
                    if !template.rename {
                        dict.set("Rename", false);
                    }
                    templates.push(Object::Dictionary(dict));
                }
                if templates.is_empty() {
                    return Err(err("a page of form data shall have a template (Table 251)"));
                }
                pages.push(Object::Dictionary(Dictionary::new().with("Templates", Object::Array(templates))));
            }
            fdf.set("Pages", Object::Array(pages));
        }
        if self.scripts != FdfScripts::default() {
            let scripts = &self.scripts;
            let mut dict = Dictionary::new();
            for (key, script) in [
                ("Before", &scripts.before),
                ("After", &scripts.after),
                ("AfterPermsReady", &scripts.after_permissions),
            ] {
                if let Some(script) = script {
                    dict.set(key, encode_text_string(script));
                }
            }
            if !scripts.document.is_empty() {
                let pairs = scripts.document.iter();
                let pairs = pairs.flat_map(|(name, script)| [name, script].map(|text| encode_text_string(text).into()));
                dict.set("Doc", Object::Array(pairs.collect()));
            }
            fdf.set("JavaScript", dict);
        }
        if let Some((first, second)) = &self.source_id {
            let id = [first, second].map(|part| PdfString::hex(part.clone()).into());
            fdf.set("ID", Object::Array(id.to_vec()));
        }
        if !self.fields.is_empty() {
            fdf.set("Fields", field_tree(&self.fields, &mut file, &mut numbers, &self.objects)?);
        }
        if let Some(status) = &self.status {
            let status = encode_text_string(status);
            if status.as_bytes().starts_with(&[0xFE, 0xFF]) {
                return Err(err("the status can only have characters of PDFDocEncoding (Table 246)"));
            }
            fdf.set("Status", status);
        }
        if let Some(target) = &self.target {
            fdf.set("Target", encode_text_string(target));
        }
        if !self.annotations.is_empty() {
            for annotation in &self.annotations {
                numbers.insert(annotation.id, file.reserve()?);
            }
            let list = self.annotations.iter().map(|a| numbers[&a.id].into()).collect();
            fdf.set("Annots", Object::Array(list));
            for annotation in &self.annotations {
                let source = |id| Ok(self.objects.get(id).cloned());
                let body = annotation.dict.clone().into();
                define_copy(&mut file, numbers[&annotation.id], body, &mut numbers, &source)?;
            }
        }
        let mut catalog = Dictionary::new().with("FDF", fdf);
        if version > (Version { major: 1, minor: 2 }) {
            catalog.set("Version", Name::new(version.to_string().into_bytes())?);
        }
        file.set(root, catalog);
        file.write(root)
    }
}

/// `Fields`: the tree of partial names. `source` has the objects of
/// appearances.
fn field_tree(
    fields: &[FdfField],
    file: &mut FdfFile,
    numbers: &mut BTreeMap<ObjectId, ObjectId>,
    source: &FdfFile,
) -> Result<Object> {
    #[derive(Default)]
    struct Node<'f> {
        name: String,
        field: Option<&'f FdfField>,
        kids: Vec<usize>,
    }
    let mut nodes = vec![Node::default()];
    // Finds a child by its parent and partial name.
    let mut index: BTreeMap<(usize, &str), usize> = BTreeMap::new();
    for field in fields {
        let mut at = 0;
        for (depth, partial) in field.name.split('.').enumerate() {
            if partial.is_empty() || depth >= MAX_DEPTH {
                return Err(err(format!("{:?} is no name of a field (12.7.4.2)", field.name)));
            }
            at = *index.entry((at, partial)).or_insert_with(|| {
                nodes.push(Node { name: partial.to_owned(), ..Node::default() });
                let new = nodes.len() - 1;
                nodes[at].kids.push(new);
                new
            });
        }
        if nodes[at].field.replace(field).is_some() {
            return Err(err(format!("the field {} occurs twice", field.name)));
        }
    }
    fn objects(
        nodes: &[Node<'_>],
        kids: &[usize],
        file: &mut FdfFile,
        numbers: &mut BTreeMap<ObjectId, ObjectId>,
        source: &FdfFile,
    ) -> Result<Object> {
        let mut out = Vec::with_capacity(kids.len());
        for &kid in kids {
            let node = &nodes[kid];
            let mut dict = Dictionary::new().with("T", encode_text_string(&node.name));
            if let Some(field) = node.field {
                if !node.kids.is_empty() {
                    return Err(err(format!("the field {} has both data and children", field.name)));
                }
                if let Some(value) = &field.value {
                    dict.set("V", value.to_object(file)?);
                }
                if let Some(rich) = &field.rich {
                    dict.set("RV", encode_text_string(&rich.to_xml()?));
                }
                field.flags.write(&mut dict, FIELD_FLAGS);
                field.widget_flags.write(&mut dict, WIDGET_FLAGS);
                if let Some(appearance) = &field.appearance {
                    appearance.write(file, &mut dict, numbers, source)?;
                }
                if let Some(options) = &field.options {
                    dict.set("Opt", Object::Array(options.iter().map(|o| encode_text_string(o).into()).collect()));
                }
            } else {
                dict.set("Kids", objects(nodes, &node.kids, file, numbers, source)?);
            }
            out.push(Object::Dictionary(dict));
        }
        Ok(Object::Array(out))
    }
    objects(&nodes, &nodes[0].kids, file, numbers, source)
}

/// A file specification (7.11.3), or only a name if that is enough.
fn file_object(file: &mut FdfFile, name: &str, data: Option<&[u8]>) -> Result<Object> {
    let simple = PdfString::literal(name.as_bytes().to_vec());
    if data.is_none() && name.is_ascii() {
        return Ok(simple.into());
    }
    let mut spec =
        Dictionary::new().with("Type", Object::name("Filespec")).with("F", simple).with("UF", encode_text_string(name));
    if let Some(data) = data {
        let params = Dictionary::new().with("Size", data.len());
        let dict = Dictionary::new().with("Type", Object::name("EmbeddedFile")).with("Params", params);
        let id = file.add(flate_stream(dict, data))?;
        spec.set("EF", Dictionary::new().with("F", id).with("UF", id));
    }
    Ok(spec.into())
}

fn stream_data(file: &FdfFile, object: &Object) -> Result<Option<Vec<u8>>> {
    match object.as_reference().and_then(|id| file.get(id)) {
        Some(IndirectBody::Stream(stream)) => decode_stream(stream).map(Some),
        _ => Ok(None),
    }
}

/// The name and the contents of a file specification.
pub(crate) fn read_file(file: &FdfFile, object: &Object) -> Result<Option<(String, Option<Vec<u8>>)>> {
    let spec = match file.resolve(object)? {
        Object::String(name) => return Ok(Some((file_name(name.as_bytes())?, None))),
        Object::Dictionary(spec) => spec,
        _ => return Ok(None),
    };
    let name = match (text(file, &spec, "UF")?, spec.get("F").map(|o| file.resolve(o)).transpose()?) {
        (Some(name), _) => name,
        (None, Some(Object::String(name))) => file_name(name.as_bytes())?,
        _ => return Ok(None),
    };
    let mut data = None;
    if let Some(Object::Dictionary(embedded)) = spec.get("EF").map(|o| file.resolve(o)).transpose()?
        && let Some(object) = embedded.get("UF").or_else(|| embedded.get("F"))
    {
        let object = file.resolve(object)?;
        let body = object.as_reference().and_then(|id| file.get(id));
        // Such files are encrypted (Table 247).
        let encrypted = body.and_then(IndirectBody::dictionary).is_some_and(|d| d.contains_key("EncryptionRevision"));
        if !encrypted {
            data = stream_data(file, &object)?;
        }
    }
    Ok(Some((name, data)))
}

fn array(file: &FdfFile, dict: &Dictionary, key: &str) -> Result<Vec<Object>> {
    match dict.get(key).map(|o| file.resolve(o)).transpose()? {
        None | Some(Object::Null) => Ok(Vec::new()),
        Some(Object::Array(items)) => Ok(items),
        Some(_) => Err(err(format!("{key} shall be an array (12.7.8.3)"))),
    }
}

fn read_pages(file: &FdfFile, fdf: &Dictionary, encoding: &Encoding) -> Result<Vec<FdfPage>> {
    let dictionary = |object: &Object, what: &str| match file.resolve(object)? {
        Object::Dictionary(dict) => Ok(dict),
        _ => Err(err(format!("{what} of form data shall be a dictionary (12.7.8.3.3)"))),
    };
    let mut pages = Vec::new();
    for page in array(file, fdf, "Pages")? {
        let mut templates = Vec::new();
        for template in array(file, &dictionary(&page, "a page")?, "Templates")? {
            let template = dictionary(&template, "a template")?;
            let reference = dictionary(template.get("TRef").unwrap_or(&Object::Null), "the reference of a template")?;
            let (name, source) = read_page_reference(file, &reference)?;
            let rename = match template.get("Rename").map(|o| file.resolve(o)).transpose()? {
                None | Some(Object::Null) => true,
                Some(Object::Boolean(rename)) => rename,
                Some(_) => return Err(err("Rename of a template shall be a boolean (Table 252)")),
            };
            templates.push(FdfTemplate { name, source, fields: read_fields(file, &template, encoding)?, rename });
        }
        pages.push(FdfPage { templates });
    }
    Ok(pages)
}

fn read_scripts(file: &FdfFile, fdf: &Dictionary) -> Result<FdfScripts> {
    let Some(Object::Dictionary(dict)) = fdf.get("JavaScript").map(|o| file.resolve(o)).transpose()? else {
        return Ok(FdfScripts::default());
    };
    let script = |object: &Object| -> Result<Option<String>> {
        match file.resolve(object)? {
            Object::String(text) => Ok(Some(decode_text_string(text.as_bytes())?.text)),
            other => stream_data(file, &other)?.map(|data| Ok(decode_text_string(&data)?.text)).transpose(),
        }
    };
    let get = |key: &str| dict.get(key).map(script).transpose().map(Option::flatten);
    let mut document = Vec::new();
    for [name, program] in array(file, &dict, "Doc")?.as_chunks::<2>().0 {
        if let (Some(name), Some(program)) = (script(name)?, script(program)?) {
            document.push((name, program));
        }
    }
    Ok(FdfScripts {
        before: get("Before")?,
        after: get("After")?,
        after_permissions: get("AfterPermsReady")?,
        document,
    })
}

/// A name in a simple file specification: bytes of the system, often UTF-8.
fn file_name(bytes: &[u8]) -> Result<String> {
    match std::str::from_utf8(bytes) {
        Ok(name) => Ok(name.to_owned()),
        Err(_) => Ok(decode_text_string(bytes)?.text),
    }
}

fn read_fields(file: &FdfFile, fdf: &Dictionary, encoding: &Encoding) -> Result<Vec<FdfField>> {
    let mut out = Vec::new();
    let mut visited = 0usize;
    let mut pending: Vec<(Object, String, usize)> =
        array(file, fdf, "Fields")?.into_iter().rev().map(|o| (o, String::new(), 1)).collect();
    while let Some((object, prefix, depth)) = pending.pop() {
        visited += 1;
        if depth > MAX_DEPTH || visited > MAX_FIELDS {
            return Err(Error::new(ErrorKind::LimitExceeded, "too many form fields"));
        }
        let Object::Dictionary(dict) = file.resolve(&object)? else {
            return Err(err("a field of an FDF file shall be a dictionary (Table 249)"));
        };
        let Some(Object::String(partial)) = dict.get("T").map(|o| file.resolve(o)).transpose()? else {
            return Err(err("a field of an FDF file shall have a partial name T (Table 249)"));
        };
        let partial = encoding.decode(partial.as_bytes())?;
        let name = if prefix.is_empty() { partial } else { format!("{prefix}.{partial}") };
        let mut field = FdfField {
            flags: FlagChange::read(file, &dict, FIELD_FLAGS)?,
            widget_flags: FlagChange::read(file, &dict, WIDGET_FLAGS)?,
            ..FdfField::default()
        };
        if let Some(value) = dict.get("V") {
            field.value = read_value(file, value, encoding)?;
            if field.value.is_none() && file.resolve(value)? != Object::Null {
                // For example a signature.
                field.ignored.push("V".to_owned());
            }
        }
        if let Some(rich) = dict.get("RV") {
            let text = match read_value(file, rich, encoding)? {
                Some(FdfValue::Text(xml)) => RichText::parse(&xml).ok(),
                _ => None,
            };
            if text.is_none() {
                field.ignored.push("RV".to_owned());
            }
            field.rich = text;
        }
        field.appearance = FdfAppearance::read(file, &dict)?;
        let options = array(file, &dict, "Opt")?;
        if dict.contains_key("Opt") {
            let mut texts = Vec::with_capacity(options.len());
            for option in &options {
                // The second part of a pair is a default appearance, which
                // options of fields do not have.
                let text = match file.resolve(option)? {
                    Object::Array(pair) => {
                        if !field.ignored.iter().any(|key| key == "Opt") {
                            field.ignored.push("Opt".to_owned());
                        }
                        pair.first().map(|o| file.resolve(o)).transpose()?
                    }
                    other => Some(other),
                };
                let Some(Object::String(text)) = text else {
                    return Err(err("Opt shall contain text strings or pairs of them (Table 249)"));
                };
                texts.push(encoding.decode(text.as_bytes())?);
            }
            field.options = Some(texts);
        }
        for key in ["A", "AA"] {
            if dict.contains_key(key) {
                field.ignored.push(key.to_owned());
            }
        }
        let kids = array(file, &dict, "Kids")?;
        pending.extend(kids.into_iter().rev().map(|kid| (kid, name.clone(), depth + 1)));
        if field != FdfField::default() {
            out.push(FdfField { name, ..field });
        }
    }
    Ok(out)
}

fn read_value(file: &FdfFile, value: &Object, encoding: &Encoding) -> Result<Option<FdfValue>> {
    let one = |object: &Object| -> Result<Option<String>> {
        match file.resolve(object)? {
            Object::String(text) => encoding.decode(text.as_bytes()).map(Some),
            Object::Reference(id) => match file.get(id) {
                Some(IndirectBody::Stream(stream)) => encoding.decode(&decode_stream(stream)?).map(Some),
                _ => Ok(None),
            },
            _ => Ok(None),
        }
    };
    Ok(match file.resolve(value)? {
        Object::Name(name) => Some(FdfValue::State(name)),
        Object::Array(items) => items.iter().map(one).collect::<Result<Option<_>>>()?.map(FdfValue::Selected),
        Object::Dictionary(dict) if !dict.contains_key("ByteRange") => {
            read_file(file, &dict.into())?.map(|(name, data)| FdfValue::File { name, data })
        }
        other => one(&other)?.map(FdfValue::Text),
    })
}

/// No document has as many pages; so that numbers of pages can be counted from 1.
pub(crate) const MAX_PAGE: usize = i32::MAX as usize;

fn read_annotations(file: &mut FdfFile, fdf: &Dictionary) -> Result<Vec<FdfAnnotation>> {
    let items = match fdf.get("Annots").map(|o| file.resolve(o)).transpose()? {
        None | Some(Object::Null) => return Ok(Vec::new()),
        Some(Object::Array(items)) => items,
        Some(_) => return Err(err("Annots shall be an array (Table 246)")),
    };
    let mut out: Vec<FdfAnnotation> = Vec::with_capacity(items.len());
    for item in &items {
        let Object::Dictionary(mut dict) = file.resolve(item)? else {
            return Err(err("an annotation shall be a dictionary (12.7.8.3.4)"));
        };
        // Some programs write empty texts for what they do not know.
        for key in ["NM", "IRT"] {
            if text(file, &dict, key)?.is_some_and(|text| text.is_empty()) {
                dict.remove(key.as_bytes());
            }
        }
        let id = match item.as_reference() {
            Some(id) => id,
            None => file.add(dict.clone())?,
        };
        let page = dict.get("Page").map(|o| file.resolve(o)).transpose()?;
        let page = page.and_then(|o| usize::try_from(o.as_integer()?).ok()).filter(|page| *page < MAX_PAGE);
        let Some(Object::Name(subtype)) = dict.get("Subtype").map(|o| file.resolve(o)).transpose()? else {
            return Err(err("an annotation shall have a Subtype (Table 166)"));
        };
        out.push(FdfAnnotation {
            page: page.ok_or_else(|| err("an annotation in an FDF file shall have a Page (Table 254)"))?,
            subtype: String::from_utf8_lossy(subtype.as_bytes()).into_owned(),
            name: text(file, &dict, "NM")?,
            author: text(file, &dict, "T")?,
            contents: text(file, &dict, "Contents")?,
            reply_to: text(file, &dict, "IRT")?,
            dict,
            id,
        });
    }
    // Some writers refer to the other annotation (Table 172 forbids it).
    let mut names: BTreeMap<ObjectId, Option<String>> = BTreeMap::new();
    for annotation in &out {
        names.entry(annotation.id).or_insert_with(|| annotation.name.clone());
    }
    for annotation in out.iter_mut().filter(|a| a.reply_to.is_none()) {
        let target = annotation.dict.get_reference("IRT");
        annotation.reply_to = target.and_then(|target| names.get(&target)?.clone());
    }
    Ok(out)
}

/// The entries of a dictionary in an FDF file that nobody used yet.
pub(crate) struct Entries<'f> {
    pub(crate) file: &'f FdfFile,
    pub(crate) dict: Dictionary,
}

impl<'f> Entries<'f> {
    pub(crate) fn new(file: &'f FdfFile, dict: Dictionary) -> Self {
        Self { file, dict }
    }

    /// The value without removing it.
    pub(crate) fn get(&self, key: &str) -> Option<Object> {
        self.file.resolve(self.dict.get(key)?).ok()
    }

    /// Removes an entry if it has the right form.
    pub(crate) fn take<T>(&mut self, key: &str, read: impl FnOnce(&Object) -> Option<T>) -> Option<T> {
        let value = read(&self.get(key)?)?;
        self.dict.remove(key.as_bytes());
        Some(value)
    }

    pub(crate) fn numbers_of(&self, object: &Object) -> Option<Vec<f64>> {
        let object = self.file.resolve(object).ok()?;
        object.as_array()?.iter().map(|o| self.file.resolve(o).ok()?.as_number()).collect()
    }

    /// Like [`Entries::take`], for an array of numbers.
    pub(crate) fn take_if<T>(&mut self, key: &str, read: impl FnOnce(Vec<f64>) -> Option<T>) -> Option<T> {
        let value = read(self.numbers_of(self.dict.get(key)?)?)?;
        self.dict.remove(key.as_bytes());
        Some(value)
    }

    pub(crate) fn take_numbers(&mut self, key: &str) -> Option<Vec<f64>> {
        self.take_if(key, Some)
    }

    pub(crate) fn take_text(&mut self, key: &str) -> Option<String> {
        self.take(key, |o| if let Object::String(s) = o { Some(read_text_string(s.as_bytes())) } else { None })
    }

    pub(crate) fn take_name(&mut self, key: &str) -> Option<String> {
        self.take(key, |o| Some(o.as_name()?.as_str()?.to_owned()))
    }
}

/// Where copied objects go.
pub(crate) trait Objects {
    fn new_id(&mut self) -> Result<ObjectId>;
    fn define(&mut self, id: ObjectId, body: IndirectBody) -> Result<()>;
}

impl Objects for FdfFile {
    fn new_id(&mut self) -> Result<ObjectId> {
        self.reserve()
    }

    fn define(&mut self, id: ObjectId, body: IndirectBody) -> Result<()> {
        self.set(id, body);
        Ok(())
    }
}

impl Objects for IncrementalUpdate<'_, '_> {
    fn new_id(&mut self) -> Result<ObjectId> {
        Ok(self.allocate())
    }

    fn define(&mut self, id: ObjectId, body: IndirectBody) -> Result<()> {
        self.set(id, body)
    }
}

impl Objects for DocumentBuilder {
    fn new_id(&mut self) -> Result<ObjectId> {
        Ok(self.reserve())
    }

    fn define(&mut self, id: ObjectId, body: IndirectBody) -> Result<()> {
        self.set_object(id, body)
    }
}

/// Defines `id` in the target as `body` from another file, with copies of
/// everything that it refers to. `numbers` has the objects that are copied
/// already, or have a counterpart.
pub(crate) fn define_copy<T: Objects>(
    target: &mut T,
    id: ObjectId,
    body: IndirectBody,
    numbers: &mut BTreeMap<ObjectId, ObjectId>,
    source: &dyn Fn(ObjectId) -> Result<Option<IndirectBody>>,
) -> Result<()> {
    let mut ready = vec![(id, body)];
    while let Some((id, mut body)) = ready.pop() {
        let mut found = Vec::new();
        match &mut body {
            IndirectBody::Object(object) => references(object, &mut found),
            IndirectBody::Stream(stream) => {
                // The writer sets the length.
                stream.dict.remove(b"Length");
                stream.dict.iter().for_each(|(_, o)| references(o, &mut found));
            }
        }
        for other in found {
            if let Entry::Vacant(entry) = numbers.entry(other) {
                let new = *entry.insert(target.new_id()?);
                ready.push((new, source(other)?.unwrap_or(IndirectBody::Object(Object::Null))));
            }
        }
        match &mut body {
            IndirectBody::Object(object) => renumber(object, numbers),
            IndirectBody::Stream(stream) => stream.dict.iter_mut().for_each(|(_, o)| renumber(o, numbers)),
        }
        target.define(id, body)?;
    }
    Ok(())
}
