//! Metadata of the document and of any object in it (ISO 32000-2 14.3):
//! attaching, reading and checking.

use crate::builder::{DocumentBuilder, PageBuilder};
use crate::metadata::Metadata;
use crate::production::Trapped;
use crate::reader::Document;
use crate::structure::err;
use crate::tags::Push;
use crate::text::FontId;
use crate::xmp::{Xmp, namespace};
use telchar_file::Version;
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, PdfDate, Result, Stream, UtOffset};

/// Upper bound on the nesting of direct objects that are searched.
const MAX_NESTING: usize = 64;

/// The dictionary of a metadata stream (Table 347).
pub(crate) fn stream_entries() -> Dictionary {
    Dictionary::new().with("Type", Object::name("Metadata")).with("Subtype", Object::name("XML"))
}

/// An object that has metadata of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectMetadata {
    /// The object, or the indirect object that contains it.
    pub object: ObjectId,
    /// The metadata stream, for [`Document::metadata_stream`].
    pub stream: ObjectId,
}

impl DocumentBuilder {
    /// Adds a metadata stream (14.3.2), to refer to it from a dictionary
    /// that is written by hand, for example from a property list.
    pub fn add_metadata_stream(&mut self, xmp: &Xmp) -> Result<ObjectId> {
        if self.version() < (Version { major: 1, minor: 4 }) {
            return Err(err("metadata streams require PDF 1.4 (14.3.2)"));
        }
        Ok(self.add_object(Stream::new(stream_entries(), xmp.to_xml().into_bytes())))
    }

    /// Attaches metadata to a stream or dictionary of this document
    /// (14.3.2): an image, a form XObject, a pattern, an embedded file and
    /// so on. It belongs to the object that stores the data, such as the
    /// shading, not the pattern that refers to it.
    ///
    /// See also [`DocumentBuilder::set_metadata`] for the document,
    /// [`PageBuilder::set_metadata`] for a page and
    /// [`DocumentBuilder::set_font_metadata`] for a font.
    pub fn set_object_metadata(&mut self, object: ObjectId, xmp: &Xmp) -> Result<()> {
        if self.object_dictionary(object)?.contains_key("Metadata") {
            return Err(err(format!("the object {object} already has metadata")));
        }
        let stream = self.add_metadata_stream(xmp)?;
        self.object_dictionary(object)?.set("Metadata", stream);
        Ok(())
    }

    /// Attaches metadata to the embedded font program of a font. Type 3
    /// fonts have none, which is an error.
    pub fn set_font_metadata(&mut self, font: FontId, xmp: &Xmp) -> Result<()> {
        self.font(font)?;
        let stream = self.add_metadata_stream(xmp)?;
        self.set_font_file_metadata(font, stream)
    }
}

impl PageBuilder {
    /// Attaches metadata to the page (Table 31).
    pub fn set_metadata(&mut self, xmp: Xmp) -> &mut Self {
        self.metadata = Some(xmp);
        self
    }
}

impl Document<'_> {
    /// The text of the document's metadata stream (catalog `Metadata`,
    /// 14.3.2), if any.
    pub fn metadata_xml(&self) -> Result<Option<String>> {
        match self.catalog().get("Metadata") {
            None | Some(Object::Null) => Ok(None),
            Some(Object::Reference(id)) => self.metadata_text(*id).map(Some),
            Some(_) => Err(err("catalog Metadata shall be a stream")),
        }
    }

    /// The document's metadata stream as data.
    pub fn xmp(&self) -> Result<Option<Xmp>> {
        self.metadata_xml()?.map(|xml| Xmp::parse(&xml)).transpose()
    }

    /// What is known about the document: the metadata stream, completed
    /// from the information dictionary (14.3.3) and the language of the
    /// catalog. If they differ, the metadata stream counts, because the
    /// other entries are deprecated, except for the language.
    pub fn metadata(&self) -> Result<Metadata> {
        self.completed_metadata(self.xmp()?)
    }

    /// Completes metadata from the information dictionary and the catalog.
    pub(crate) fn completed_metadata(&self, xmp: Option<Xmp>) -> Result<Metadata> {
        let mut metadata = xmp.map(|xmp| xmp.to_metadata()).unwrap_or_default();
        for (key, value) in self.info()? {
            let date = || PdfDate::parse(&value).ok();
            match key.as_str() {
                "Title" => _ = metadata.title.get_or_insert(value),
                "Subject" => _ = metadata.subject.get_or_insert(value),
                "Keywords" => _ = metadata.keywords.get_or_insert(value),
                "Creator" => _ = metadata.creator_tool.get_or_insert(value),
                "Producer" => _ = metadata.producer.get_or_insert(value),
                "Author" if metadata.authors.is_empty() => metadata.authors.push(value),
                "CreationDate" => metadata.created = metadata.created.or_else(date),
                "ModDate" => metadata.modified = metadata.modified.or_else(date),
                _ => {}
            }
        }
        if metadata.trapped.is_none() {
            let info = self.resolved_dictionary(self.file().trailer(), "Info")?.unwrap_or_default();
            metadata.trapped = info.get_name("Trapped").and_then(|n| n.as_str()).and_then(Trapped::from_name);
        }
        if let Some(Object::String(s)) = self.catalog().get("Lang").map(|l| self.file().resolve(l)).transpose()? {
            metadata.language = Some(telchar_syntax::read_text_string(s.as_bytes()));
        }
        Ok(metadata)
    }

    /// The metadata of an object, given its dictionary: that of a page, an
    /// image, a font program and so on.
    pub fn xmp_of(&self, dict: &Dictionary) -> Result<Option<Xmp>> {
        match dict.get("Metadata") {
            None | Some(Object::Null) => Ok(None),
            Some(Object::Reference(id)) => self.metadata_stream(*id).map(Some),
            Some(_) => Err(err("Metadata shall be a stream (Table 348)")),
        }
    }

    /// Reads a metadata stream.
    pub fn metadata_stream(&self, stream: ObjectId) -> Result<Xmp> {
        Xmp::parse(&self.metadata_text(stream)?)
    }

    /// All objects except for the catalog that have a metadata stream.
    #[must_use]
    pub fn object_metadata(&self) -> Vec<ObjectMetadata> {
        let mut out = Vec::new();
        self.owners(&mut |object, value, _| {
            if object != self.catalog_id()
                && let Some(stream) = value.as_reference()
                && self.is_metadata(stream)
            {
                out.push(ObjectMetadata { object, stream });
            }
        });
        out
    }

    fn is_metadata(&self, stream: ObjectId) -> bool {
        matches!(self.file().stream_dictionary(stream), Ok(Some(d)) if d.has_type("Metadata"))
    }

    pub(crate) fn metadata_text(&self, id: ObjectId) -> Result<String> {
        let Some(IndirectBody::Stream(stream)) = self.file().get(id)? else {
            return Err(err(format!("the metadata {id} shall be a stream (14.3.2)")));
        };
        String::from_utf8(self.stream_data(&stream)?)
            .map_err(|_| err(format!("the metadata stream {id} is not valid UTF-8 (14.3.2)")))
    }

    /// Calls `found` with each `Metadata` entry and the indirect object that
    /// contains it, and whether the entry can only be metadata: the name may
    /// also be that of a resource, or be used in private data.
    fn owners(&self, found: &mut dyn FnMut(ObjectId, &Object, bool)) {
        fn search(id: ObjectId, object: &Object, depth: usize, found: &mut dyn FnMut(ObjectId, &Object, bool)) {
            let Some(depth) = depth.checked_sub(1) else { return };
            match object {
                Object::Array(items) => items.iter().for_each(|o| search(id, o, depth, found)),
                Object::Dictionary(d) => dictionary(id, d, d.contains_key("Type"), depth, found),
                _ => {}
            }
        }
        fn dictionary(
            id: ObjectId,
            d: &Dictionary,
            certain: bool,
            depth: usize,
            found: &mut dyn FnMut(ObjectId, &Object, bool),
        ) {
            for (key, value) in d.iter() {
                match key.as_bytes() {
                    b"Metadata" => found(id, value, certain),
                    b"PieceInfo" => {}
                    _ => search(id, value, depth, found),
                }
            }
        }
        for id in self.file().object_ids() {
            match self.file().get(id) {
                Ok(Some(IndirectBody::Object(o))) => search(id, &o, MAX_NESTING, found),
                Ok(Some(IndirectBody::Stream(s))) => dictionary(id, &s.dict, true, MAX_NESTING, found),
                _ => {}
            }
        }
    }

    /// Checks the information dictionary and all metadata streams.
    pub(crate) fn check_metadata(&self, push: &mut Push<'_>) {
        let info = self.file().trailer().get("Info").and_then(|i| self.file().resolve(i).ok());
        let mut dates = Vec::new();
        if let Some(Object::Dictionary(d)) = info {
            for (k, v) in d.iter() {
                // The only entry that is a name; it is checked elsewhere.
                if *k == "Trapped" {
                    continue;
                }
                let Ok(Object::String(s)) = self.file().resolve(v) else {
                    push("14.3.3", format!("Info entry {k:?} shall be a text string"));
                    continue;
                };
                match telchar_syntax::decode_text_string(s.as_bytes()) {
                    Ok(t) if matches!(k.as_bytes(), b"CreationDate" | b"ModDate") => match PdfDate::parse(&t.text) {
                        Ok(date) => dates.push((k.as_bytes() == b"ModDate", date)),
                        Err(e) => push("7.9.4", format!("Info {k:?}: {e}")),
                    },
                    Ok(_) => {}
                    Err(e) => push("7.9.2", format!("Info {k:?}: {e}")),
                }
            }
        }
        let catalog = self.catalog_id();
        let mut seen = std::collections::BTreeSet::new();
        self.owners(&mut |object, value, certain| {
            let owner = if object == catalog { "the catalog".to_owned() } else { format!("object {object}") };
            let dict = value.as_reference().and_then(|id| self.file().stream_dictionary(id).ok().flatten());
            let (Some(stream), Some(dict)) = (value.as_reference(), dict) else {
                if certain && !matches!(self.file().resolve(value), Ok(Object::Null)) {
                    push("14.3.2", format!("Metadata of {owner} shall be a stream"));
                }
                return;
            };
            let is_metadata = dict.has_type("Metadata") && dict.get_name("Subtype").is_some_and(|n| *n == "XML");
            if (!certain && !is_metadata) || !seen.insert(stream) {
                return;
            }
            if !is_metadata {
                push("14.3.2", format!("{owner}: a metadata stream shall have Type Metadata and Subtype XML"));
            }
            match self.metadata_stream(stream) {
                Err(e) => push("14.3.2", format!("{owner}: {}", e.message)),
                Ok(xmp) => {
                    for name in xmp.repeated() {
                        push("14.3.2", format!("{owner}: the metadata contains the property {name} more than once"));
                    }
                    for (name, is_modified) in [("CreateDate", false), ("ModifyDate", true), ("MetadataDate", true)] {
                        match xmp.date(namespace::XMP, name) {
                            Err(e) => push("14.3.2", format!("{owner}: xmp:{name}: {}", e.message)),
                            Ok(Some(date)) if object == catalog && name != "MetadataDate" => {
                                for (_, other) in dates.iter().filter(|(m, o)| *m == is_modified && !same(o, &date)) {
                                    let message =
                                        format!("xmp:{name} {} is not the date {other} in Info", date.to_iso8601());
                                    push("14.3.4", message);
                                }
                            }
                            Ok(_) => {}
                        }
                    }
                }
            }
        });
    }
}

/// Whether the dates are equivalent. A date without a time zone counts as
/// GMT in PDF, but is often meant to be local time.
pub(crate) fn same(a: &PdfDate, b: &PdfDate) -> bool {
    let local = |d: &PdfDate| PdfDate { offset: UtOffset::Utc, ..*d };
    let unknown = a.offset == UtOffset::Unspecified || b.offset == UtOffset::Unspecified;
    a.unix_seconds() == b.unix_seconds() || (unknown && local(a) == local(b))
}
