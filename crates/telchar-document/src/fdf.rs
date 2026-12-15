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
//! documents.
//!
//! [`Document::export_fields`]: crate::Document::export_fields
//! [`Document::export_annotations`]: crate::Document::export_annotations
//! [`FormFiller::import`]: crate::FormFiller::import
//! [`Annotator::import`]: crate::Annotator::import

use crate::builder::{DocumentBuilder, references, renumber};
use crate::decode::decode_stream;
use crate::rich_text::RichText;
use crate::structure::err;
use telchar_file::{FdfFile, Version};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result, decode_text_string,
    encode_text_string,
};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

/// Upper bound on the depth of the field tree.
const MAX_DEPTH: usize = 64;
/// Upper bound on fields, guarding against malicious files.
const MAX_FIELDS: usize = 1_000_000;

/// The value of a field in an FDF file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FdfValue {
    /// The text of a text field, or the selected option of a choice field.
    /// Empty if there is no value.
    Text(String),
    /// The state of a check box or of radio buttons, `Off` for none. It is
    /// the name of an appearance and not always the exported value (12.7.5.2).
    State(Name),
    /// The selected options of a list box.
    Selected(Vec<String>),
}

impl FdfValue {
    /// The state of a check box or of radio buttons.
    pub fn state(name: impl Into<Vec<u8>>) -> Result<Self> {
        Ok(Self::State(Name::new(name.into())?))
    }

    fn to_object(&self) -> Object {
        match self {
            Self::Text(text) => encode_text_string(text).into(),
            Self::State(name) => Object::Name(name.clone()),
            Self::Selected(texts) => Object::Array(texts.iter().map(|t| encode_text_string(t).into()).collect()),
        }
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
    /// The keys of entries that Telchar does not read, such as actions
    /// and icons. They are not written.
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
    /// The keys of entries that Telchar does not read: pages from
    /// templates, scripts, embedded FDF files and incremental updates. They
    /// are not written.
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
struct Encoding(Option<String>);

impl Encoding {
    fn decode(&self, bytes: &[u8]) -> Result<String> {
        let has_mark = [&[0xFE, 0xFF][..], &[0xEF, 0xBB, 0xBF]].iter().any(|mark| bytes.starts_with(mark));
        let bad = || err("a string in the FDF file does not have the encoding of the file (Table 246)");
        match self.0.as_deref() {
            Some("utf_8") if !has_mark => String::from_utf8(bytes.to_vec()).map_err(|_| bad()),
            Some("utf_16") if !has_mark => {
                let (pairs, rest) = bytes.as_chunks::<2>();
                let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_be_bytes(pair)).collect();
                if rest.is_empty() { String::from_utf16(&units).map_err(|_| bad()) } else { Err(bad()) }
            }
            None | Some("PDFDocEncoding") => Ok(decode_text_string(bytes)?.text),
            // These encodings extend ASCII, except for two characters in
            // Shift_JIS: 5C and 7E.
            Some(name) if !has_mark => {
                let is_plain = |b: &u8| b.is_ascii() && !(name == "Shift_JIS" && matches!(b, b'\\' | b'~'));
                if bytes.iter().all(is_plain) {
                    Ok(String::from_utf8_lossy(bytes).into_owned())
                } else {
                    Err(Error::unsupported("12.7.8.3", "this encoding of FDF files"))
                }
            }
            Some(_) => Ok(decode_text_string(bytes)?.text),
        }
    }
}

fn text(file: &FdfFile, dict: &Dictionary, key: &str) -> Result<Option<String>> {
    match dict.get(key).map(|o| file.resolve(o)).transpose()? {
        Some(Object::String(s)) => Ok(Some(decode_text_string(s.as_bytes())?.text)),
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
            annotations: Vec::new(),
            objects: FdfFile::new(),
        }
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
        out.source = match fdf.get("F").map(|o| file.resolve(o)).transpose()? {
            Some(Object::String(name)) => Some(file_name(name.as_bytes())?),
            Some(Object::Dictionary(spec)) => match (text(&file, &spec, "UF")?, spec.get("F")) {
                (Some(name), _) => Some(name),
                (None, Some(Object::String(name))) => Some(file_name(name.as_bytes())?),
                _ => None,
            },
            _ => None,
        };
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
        for key in ["Pages", "Differences", "EmbeddedFDFs", "JavaScript"] {
            if fdf.contains_key(key) {
                out.ignored.push(key.to_owned());
            }
        }
        out.fields = read_fields(&file, &fdf, &Encoding(encoding))?;
        out.annotations = read_annotations(&mut file, &fdf)?;
        out.objects = file;
        Ok(out)
    }

    /// Writes the file. Its media type is `application/vnd.fdf`, its
    /// extension `.fdf`.
    pub fn write(&self) -> Result<Vec<u8>> {
        let mut version = self.version;
        let mut file = FdfFile::new();
        let root = file.reserve()?;
        let mut fdf = Dictionary::new();
        match &self.source {
            None => {}
            Some(name) if name.is_ascii() => fdf.set("F", PdfString::literal(name.clone().into_bytes())),
            Some(name) => {
                version = version.max(Version::PDF_1_7);
                let spec = Dictionary::new()
                    .with("Type", Object::name("Filespec"))
                    .with("F", PdfString::literal(name.clone().into_bytes()))
                    .with("UF", encode_text_string(name));
                fdf.set("F", spec);
            }
        }
        if let Some((first, second)) = &self.source_id {
            let id = [first, second].map(|part| PdfString::hex(part.clone()).into());
            fdf.set("ID", Object::Array(id.to_vec()));
        }
        if !self.fields.is_empty() {
            fdf.set("Fields", self.field_tree()?);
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
            let mut numbers = BTreeMap::new();
            for annotation in &self.annotations {
                numbers.insert(annotation.id, file.reserve()?);
            }
            let list = self.annotations.iter().map(|a| numbers[&a.id].into()).collect();
            fdf.set("Annots", Object::Array(list));
            for annotation in &self.annotations {
                let source = |id| Ok(self.objects.get(id).cloned());
                let body = Object::Dictionary(annotation.dict.clone());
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

    /// `Fields`: the tree of partial names.
    fn field_tree(&self) -> Result<Object> {
        #[derive(Default)]
        struct Node<'f> {
            name: String,
            field: Option<&'f FdfField>,
            kids: Vec<usize>,
        }
        let mut nodes = vec![Node::default()];
        // Finds a child by its parent and partial name.
        let mut index: BTreeMap<(usize, &str), usize> = BTreeMap::new();
        for field in &self.fields {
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
        fn objects(nodes: &[Node<'_>], kids: &[usize]) -> Result<Object> {
            let mut out = Vec::with_capacity(kids.len());
            for &kid in kids {
                let node = &nodes[kid];
                let mut dict = Dictionary::new().with("T", encode_text_string(&node.name));
                if let Some(field) = node.field {
                    if !node.kids.is_empty() {
                        return Err(err(format!("the field {} has both data and children", field.name)));
                    }
                    if let Some(value) = &field.value {
                        dict.set("V", value.to_object());
                    }
                    if let Some(rich) = &field.rich {
                        dict.set("RV", encode_text_string(&rich.to_xml()?));
                    }
                    field.flags.write(&mut dict, FIELD_FLAGS);
                    field.widget_flags.write(&mut dict, WIDGET_FLAGS);
                } else {
                    dict.set("Kids", objects(nodes, &node.kids)?);
                }
                out.push(Object::Dictionary(dict));
            }
            Ok(Object::Array(out))
        }
        objects(&nodes, &nodes[0].kids)
    }
}

/// A name in a simple file specification: bytes of the system, often UTF-8.
fn file_name(bytes: &[u8]) -> Result<String> {
    match std::str::from_utf8(bytes) {
        Ok(name) => Ok(name.to_owned()),
        Err(_) => Ok(decode_text_string(bytes)?.text),
    }
}

fn read_fields(file: &FdfFile, fdf: &Dictionary, encoding: &Encoding) -> Result<Vec<FdfField>> {
    let list = |dict: &Dictionary, key: &str| match dict.get(key).map(|o| file.resolve(o)).transpose()? {
        None | Some(Object::Null) => Ok(Vec::new()),
        Some(Object::Array(items)) => Ok(items),
        Some(_) => Err(err(format!("{key} shall be an array (12.7.8.3)"))),
    };
    let mut out = Vec::new();
    let mut visited = 0usize;
    let mut pending: Vec<(Object, String, usize)> =
        list(fdf, "Fields")?.into_iter().rev().map(|o| (o, String::new(), 1)).collect();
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
                // A file, or a signature.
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
        for key in ["AP", "APRef", "IF", "Opt", "A", "AA"] {
            if dict.contains_key(key) {
                field.ignored.push(key.to_owned());
            }
        }
        let kids = list(&dict, "Kids")?;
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
        other => one(&other)?.map(FdfValue::Text),
    })
}

fn read_annotations(file: &mut FdfFile, fdf: &Dictionary) -> Result<Vec<FdfAnnotation>> {
    let items = match fdf.get("Annots").map(|o| file.resolve(o)).transpose()? {
        None | Some(Object::Null) => return Ok(Vec::new()),
        Some(Object::Array(items)) => items,
        Some(_) => return Err(err("Annots shall be an array (Table 246)")),
    };
    let mut out: Vec<FdfAnnotation> = Vec::with_capacity(items.len());
    for item in &items {
        let Object::Dictionary(dict) = file.resolve(item)? else {
            return Err(err("an annotation shall be a dictionary (12.7.8.3.4)"));
        };
        let id = match item.as_reference() {
            Some(id) => id,
            None => file.add(dict.clone())?,
        };
        let page = dict.get("Page").map(|o| file.resolve(o)).transpose()?;
        let page = page.and_then(|o| usize::try_from(o.as_integer()?).ok());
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
    for index in 0..out.len() {
        if let Some(target) = out[index].dict.get_reference("IRT")
            && out[index].reply_to.is_none()
            && let Some(other) = out.iter().find(|a| a.id == target)
        {
            out[index].reply_to = other.name.clone();
        }
    }
    Ok(out)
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

impl Objects for DocumentBuilder {
    fn new_id(&mut self) -> Result<ObjectId> {
        Ok(self.reserve())
    }

    fn define(&mut self, id: ObjectId, body: IndirectBody) -> Result<()> {
        self.set_object(id, body)
    }
}

/// Defines `id` in the target as `object` from another file, with copies of
/// everything that it refers to. `numbers` has the objects that are copied
/// already, or have a counterpart.
pub(crate) fn define_copy<T: Objects>(
    target: &mut T,
    id: ObjectId,
    object: Object,
    numbers: &mut BTreeMap<ObjectId, ObjectId>,
    source: &dyn Fn(ObjectId) -> Result<Option<IndirectBody>>,
) -> Result<()> {
    let mut ready = vec![(id, IndirectBody::Object(object))];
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
