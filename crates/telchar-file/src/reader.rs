//! Reading a PDF file through its trailer and cross-reference information
//! (ISO 32000-2 7.5.4 to 7.5.8).

use crate::header::{Header, Version, parse_header, rfind};
use crate::identity::{Identity, ObjectKey};
use crate::security::{Credential, EncryptionInfo, Security};
use crate::writer::FileWriter;
use crate::xref::{
    MAX_STREAM_ENTRIES, XrefEntry, XrefSection, XrefStreamLayout, parse_xref_stream_data, read_xref_section,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use telchar_filters::{DecodeLimits, decode_stream};
use telchar_pki::envelope::Recipient;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Object, ObjectId, Parser, Result,
    chars::{is_eol, is_whitespace},
};

/// Maximum number of `Prev` links followed (guards against cycles and abuse).
const MAX_SECTIONS: usize = 10_000;
/// Maximum length of a chain of objects consisting only of a reference.
const MAX_REFERENCE_CHAIN: usize = 64;
/// How deep the search for the `Length` of a stream can go: it can be in an
/// object stream, and the `Length` of that in an object of its own (7.5.7).
const MAX_LENGTH_LOOKUPS: usize = 2;
/// Maximum number of objects in one object stream.
const MAX_OBJECTS_PER_STREAM: usize = 1_000_000;

/// How a cross-reference section is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    /// A cross-reference table with `trailer` (7.5.4, 7.5.5).
    Table,
    /// A cross-reference stream (7.5.8); the identifier is the stream's.
    Stream(ObjectId),
}

/// A cross-reference section together with its trailer, as found in the file.
#[derive(Debug, Clone)]
pub struct Section {
    /// Offset of the `xref` keyword or the cross-reference stream object,
    /// relative to the header.
    pub offset: u64,
    /// Table or stream.
    pub kind: SectionKind,
    /// The section's entries.
    pub entries: XrefSection,
    /// The trailer dictionary (for streams: the stream dictionary).
    pub trailer: Dictionary,
    /// Entries of the cross-reference stream named by `XRefStm` in a
    /// hybrid-reference file (7.5.8.4); searched after `entries` and before
    /// the previous section.
    pub hybrid: Option<XrefSection>,
    /// Where the first space is that should not be in a line with the numbers
    /// of a subsection (7.5.4).
    pub(crate) spaces: Option<usize>,
}

/// A decoded object stream (7.5.7).
#[derive(Debug)]
struct ObjectStream {
    data: Vec<u8>,
    /// (object number, absolute offset in `data`).
    objects: Vec<(u32, usize)>,
    /// The objects that were read before. Most are needed several times.
    parsed: RefCell<Vec<Option<Object>>>,
}

impl ObjectStream {
    /// An object ends before the next object's offset or at the end of the
    /// stream (7.5.7 NOTE 7).
    fn text(&self, index: usize) -> Option<&[u8]> {
        let start = self.objects.get(index)?.1;
        let end = self.objects.get(index + 1).map_or(self.data.len(), |next| next.1);
        self.data.get(start..end)
    }
}

/// Longer names stay objects of their own (the limit of PDF 1.7). Otherwise,
/// many references to one of them would need much memory.
const MAX_SMALL_NAME: usize = 127;
/// How many objects that consist only of a reference may be before a small
/// value.
const MAX_SMALL_CHAIN: usize = 8;
/// The numbers and the keyword at the begin of an object are within this many
/// bytes. Many wrong entries can point at the same white space before one.
const MAX_OBJECT_HEADER: usize = 4096;

/// Objects from at most this many bytes of object streams are kept after they
/// were parsed, because they need more memory than their text.
const MAX_KEPT: usize = 1 << 25;

/// A parsed PDF file. Objects are parsed lazily on access; decoded object
/// streams are cached.
#[derive(Debug, Clone)]
pub struct PdfFile<'a> {
    input: &'a [u8],
    header: Header,
    startxref: u64,
    sections: Vec<Section>,
    xref: BTreeMap<u32, XrefEntry>,
    limits: DecodeLimits,
    /// Also those that cannot be read, so that not every object in them
    /// decodes them again.
    object_streams: RefCell<BTreeMap<u32, Result<Rc<ObjectStream>>>>,
    /// The indirect lengths of streams; many streams can have the same.
    lengths: RefCell<BTreeMap<ObjectId, Result<Option<i64>>>>,
    /// The names, numbers and other small values that are objects of their
    /// own; `None` for all other objects.
    small: RefCell<BTreeMap<ObjectId, Option<Object>>>,
    /// The nodes of trees without `Kids`, see [`PdfFile::get_node`].
    nodes: RefCell<BTreeMap<ObjectId, Rc<Dictionary>>>,
    /// How many bytes the parsed objects had that are kept.
    kept: Cell<usize>,
    security: Option<Security>,
    /// The objects of a file that was never written.
    memory: Option<Memory<'a>>,
    identity: Identity,
}

/// The objects of a file that was never written: those of `added` hide those
/// of `base`.
#[derive(Debug, Clone)]
struct Memory<'a> {
    base: &'a FileWriter,
    added: FileWriter,
}

/// A parsed file that can be moved to other threads and shared between them,
/// from [`PdfFile::for_thread`]. Each thread makes its own [`PdfFile`] of
/// it, which needs no password again and reads with the same limits.
#[derive(Debug, Clone)]
pub struct FileForThread<'a> {
    input: &'a [u8],
    header: Header,
    startxref: u64,
    sections: Vec<Section>,
    xref: BTreeMap<u32, XrefEntry>,
    limits: DecodeLimits,
    security: Option<Security>,
    memory: Option<Memory<'a>>,
}

impl<'a> FileForThread<'a> {
    /// The file for this thread. Objects that were already read are read
    /// again when they are needed.
    #[must_use]
    pub fn file(&self) -> PdfFile<'a> {
        let copy = self.clone();
        PdfFile {
            input: copy.input,
            header: copy.header,
            startxref: copy.startxref,
            sections: copy.sections,
            xref: copy.xref,
            limits: copy.limits,
            object_streams: RefCell::new(BTreeMap::new()),
            lengths: RefCell::new(BTreeMap::new()),
            small: RefCell::new(BTreeMap::new()),
            nodes: RefCell::new(BTreeMap::new()),
            kept: Cell::new(0),
            security: copy.security,
            memory: copy.memory,
            identity: Identity::default(),
        }
    }
}

impl<'a> PdfFile<'a> {
    /// A copy for other threads: see [`FileForThread`].
    #[must_use]
    pub fn for_thread(&self) -> FileForThread<'a> {
        FileForThread {
            input: self.input,
            header: self.header,
            startxref: self.startxref,
            sections: self.sections.clone(),
            xref: self.xref.clone(),
            limits: self.limits,
            security: self.security.clone(),
            memory: self.memory.clone(),
        }
    }

    /// The objects of a writer and of its [`FileWriter::addition`] as a file
    /// that exists only in memory: they can be read, but there are no bytes.
    /// Objects that are reserved but not set are missing.
    pub fn from_writers(base: &'a FileWriter, added: FileWriter, root: ObjectId) -> Result<Self> {
        let entry = XrefEntry::InUse { offset: 0, generation: 0 };
        let entries: XrefSection = base.defined().chain(added.defined()).map(|number| (number, entry)).collect();
        let missing = || Error::new(ErrorKind::InvalidTrailer, format!("the catalog {root} is not defined"));
        let last = *entries.keys().next_back().filter(|_| entries.contains_key(&root.number)).ok_or_else(missing)?;
        let trailer = Dictionary::new().with("Size", i64::from(last) + 1).with("Root", root);
        Ok(Self {
            input: &[],
            header: Header { base: 0, version: base.version(), end: 0, has_binary_comment: true },
            startxref: 0,
            xref: entries.clone(),
            sections: vec![Section {
                offset: 0,
                kind: SectionKind::Table,
                entries,
                trailer,
                hybrid: None,
                spaces: None,
            }],
            limits: DecodeLimits::default(),
            object_streams: RefCell::new(BTreeMap::new()),
            lengths: RefCell::new(BTreeMap::new()),
            small: RefCell::new(BTreeMap::new()),
            nodes: RefCell::new(BTreeMap::new()),
            kept: Cell::new(0),
            security: None,
            memory: Some(Memory { base, added }),
            identity: Identity::default(),
        })
    }

    /// A key for results that a program has calculated from an object: see
    /// [`ObjectKey`]. `None` for objects that belong only to this file in
    /// memory, and not to the writer behind it, and for those that do not
    /// exist.
    #[must_use]
    pub fn object_key(&self, id: ObjectId) -> Option<ObjectKey> {
        match &self.memory {
            None => match self.entry_of(id)? {
                XrefEntry::InUse { generation, .. } if generation == id.generation => {
                    Some(self.identity.key(id.number))
                }
                XrefEntry::Compressed { .. } if id.generation == 0 => Some(self.identity.key(id.number)),
                // References to other generations are references to null.
                _ => None,
            },
            Some(memory) => {
                memory.base.get(id).filter(|_| memory.added.get(id).is_none())?;
                Some(memory.base.identity.key(id.number))
            }
        }
    }

    /// Parses the header, `startxref`, and every cross-reference section and
    /// trailer reachable through `Prev` (tables, streams and hybrid files).
    ///
    /// Encrypted files open if their user password is empty; otherwise the
    /// error kind is [`ErrorKind::InvalidPassword`].
    pub fn parse(input: &'a [u8]) -> Result<Self> {
        Self::parse_with_limits(input, DecodeLimits::default())
    }

    /// Like [`PdfFile::parse`] with explicit decoding limits.
    pub fn parse_with_limits(input: &'a [u8], limits: DecodeLimits) -> Result<Self> {
        Self::parse_with(input, "", limits)
    }

    /// Opens an encrypted file with its owner or user password (7.6.4). The
    /// password is ignored if the file is not encrypted.
    pub fn parse_with_password(input: &'a [u8], password: &str) -> Result<Self> {
        Self::parse_with(input, password, DecodeLimits::default())
    }

    /// Like [`PdfFile::parse_with_password`] with explicit decoding limits.
    pub fn parse_with(input: &'a [u8], password: &str, limits: DecodeLimits) -> Result<Self> {
        let mut file = Self::parse_sections(input, limits)?;
        file.unlock(Credential::Password(password))?;
        Ok(file)
    }

    /// Opens a file that is encrypted for the holders of certificates (7.6.5)
    /// with a private key. Other files open as with [`PdfFile::parse`].
    pub fn parse_with_recipient(input: &'a [u8], recipient: &mut dyn Recipient) -> Result<Self> {
        let mut file = Self::parse_sections(input, DecodeLimits::default())?;
        file.unlock(Credential::Recipient(recipient))?;
        Ok(file)
    }

    /// The file as it was when it ended at `end`, before later incremental
    /// updates (7.5.6). An encrypted file does not need its password again.
    pub fn revision(&self, end: usize) -> Result<Self> {
        let input = self
            .input
            .get(..end)
            .ok_or_else(|| Error::new(ErrorKind::OutOfRange, "the revision ends after the end of the file"))?;
        let mut file = Self::parse_sections(input, self.limits)?;
        if file.trailer().get("Encrypt") != self.trailer().get("Encrypt") {
            return Err(Error::new(ErrorKind::InvalidEncryption, "an update changed the encryption"));
        }
        if let Some(security) = &self.security {
            file.adopt(security.clone())?;
        }
        Ok(file)
    }

    pub(crate) fn parse_sections(input: &'a [u8], limits: DecodeLimits) -> Result<Self> {
        let header = parse_header(input)?;
        let startxref = parse_startxref(input)?;
        let mut sections = Vec::new();
        let mut visited = BTreeSet::new();
        let mut hybrids = BTreeSet::new();
        let mut in_streams = 0;
        let mut next = Some(startxref);
        while let Some(offset) = next {
            if !visited.insert(offset) {
                return Err(Error::new(ErrorKind::InvalidTrailer, format!("Prev chain loops at offset {offset}")));
            }
            if sections.len() >= MAX_SECTIONS {
                return Err(Error::new(ErrorKind::LimitExceeded, "too many cross-reference sections"));
            }
            let mut section = read_section(input, header.base, offset, &limits)?;
            if section.kind == SectionKind::Table
                && let Some(x) = section.trailer.get("XRefStm")
            {
                let at = x
                    .as_integer()
                    .and_then(|v| u64::try_from(v).ok())
                    .ok_or_else(|| Error::new(ErrorKind::InvalidTrailer, "XRefStm shall be a non-negative integer"))?;
                // An older section with the same stream adds nothing to it.
                if hybrids.insert(at) {
                    let stream = read_section(input, header.base, at, &limits)?;
                    if stream.kind == SectionKind::Table {
                        return Err(Error::new(
                            ErrorKind::InvalidTrailer,
                            "XRefStm shall point at a cross-reference stream",
                        ));
                    }
                    section.hybrid = Some(stream.entries);
                }
            }
            // Those of tables cannot be more than the file has space for.
            in_streams += match section.kind {
                SectionKind::Stream(_) => section.entries.len(),
                SectionKind::Table => section.hybrid.as_ref().map_or(0, BTreeMap::len),
            };
            if in_streams > MAX_STREAM_ENTRIES {
                return Err(Error::new(ErrorKind::LimitExceeded, "too many cross-reference entries"));
            }
            next = match section.trailer.get("Prev") {
                None => None,
                Some(Object::Integer(p)) => {
                    Some(u64::try_from(*p).map_err(|_| Error::new(ErrorKind::InvalidTrailer, "negative Prev offset"))?)
                }
                Some(_) => return Err(Error::new(ErrorKind::InvalidTrailer, "Prev shall be a direct integer")),
            };
            sections.push(section);
        }
        // The most recent entry for each object wins (7.5.6); in hybrid files
        // the XRefStm stream is searched before the previous section (7.5.8.4).
        let mut xref = BTreeMap::new();
        for section in &sections {
            for part in std::iter::once(&section.entries).chain(section.hybrid.as_ref()) {
                for (&n, &e) in part {
                    xref.entry(n).or_insert(e);
                }
            }
        }
        Ok(Self {
            input,
            header,
            startxref,
            sections,
            xref,
            limits,
            object_streams: RefCell::new(BTreeMap::new()),
            lengths: RefCell::new(BTreeMap::new()),
            small: RefCell::new(BTreeMap::new()),
            nodes: RefCell::new(BTreeMap::new()),
            kept: Cell::new(0),
            security: None,
            memory: None,
            identity: Identity::default(),
        })
    }

    /// The name of the security handler that is needed to open a file: the
    /// `Filter` of its encryption dictionary (Table 20). `None` if the file
    /// is not encrypted.
    pub fn security_handler_name(input: &[u8]) -> Result<Option<String>> {
        let file = PdfFile::parse_sections(input, DecodeLimits::default())?;
        let Some((dict, _)) = file.encryption_dictionary()? else { return Ok(None) };
        let name = dict
            .get_name("Filter")
            .ok_or_else(|| Error::new(ErrorKind::InvalidEncryption, "encryption dictionary: Filter is required"))?;
        Ok(Some(String::from_utf8_lossy(name.as_bytes()).into_owned()))
    }

    /// The encryption dictionary (7.6.2) without references, and its
    /// identifier unless it is in the trailer itself.
    fn encryption_dictionary(&self) -> Result<Option<(Dictionary, Option<ObjectId>)>> {
        let bad = |message: &str| Error::new(ErrorKind::InvalidEncryption, message);
        let (dict, id) = match self.trailer().get("Encrypt") {
            None => return Ok(None),
            Some(Object::Dictionary(d)) => (d.clone(), None),
            Some(Object::Reference(id)) => {
                // It would have to be decrypted with itself (7.5.7).
                if matches!(self.entry_of(*id), Some(XrefEntry::Compressed { .. })) {
                    return Err(bad("the encryption dictionary shall not be in an object stream"));
                }
                (self.get_dictionary(*id)?, Some(*id))
            }
            Some(_) => return Err(bad("trailer Encrypt shall be a dictionary")),
        };
        match self.inline(Object::Dictionary(dict), 5)? {
            Object::Dictionary(dict) => Ok(Some((dict, id))),
            _ => Err(bad("trailer Encrypt shall be a dictionary")),
        }
    }

    /// Sets up decryption if the trailer has an `Encrypt` entry (7.6.2).
    pub(crate) fn unlock(&mut self, credential: Credential<'_>) -> Result<()> {
        let Some((dict, id)) = self.encryption_dictionary()? else { return Ok(()) };
        let file_id = match self.trailer().get_array("ID").and_then(<[Object]>::first) {
            Some(Object::String(s)) => s.as_bytes(),
            _ => &[],
        };
        let mut security = Security::open(&dict, file_id, credential)?;
        security.dictionary = id;
        self.adopt(security)
    }

    /// Replaces references in the encryption dictionary. Its parts are not
    /// encrypted, as the key comes from them.
    fn inline(&self, object: Object, depth: usize) -> Result<Object> {
        let Some(depth) = depth.checked_sub(1) else { return Ok(object) };
        Ok(match object {
            Object::Reference(_) => self.inline(self.resolve(&object)?, depth)?,
            Object::Array(items) => {
                Object::Array(items.into_iter().map(|item| self.inline(item, depth)).collect::<Result<_>>()?)
            }
            Object::Dictionary(mut dict) => {
                for (_, value) in dict.iter_mut() {
                    *value = self.inline(std::mem::replace(value, Object::Null), depth)?;
                }
                Object::Dictionary(dict)
            }
            other => other,
        })
    }

    fn adopt(&mut self, security: Security) -> Result<()> {
        let encrypt_metadata = security.info.encrypt_metadata;
        self.object_streams.borrow_mut().clear();
        self.lengths.borrow_mut().clear();
        self.kept.set(0);
        self.security = Some(security);
        if !encrypt_metadata {
            // Without a catalog, the file can still be repaired.
            let catalog = self.root().and_then(|root| self.get_dictionary(root));
            let metadata = catalog.ok().and_then(|catalog| catalog.get_reference("Metadata"));
            if let Some(s) = &mut self.security {
                s.metadata = metadata;
            }
        }
        Ok(())
    }

    /// How the file is encrypted, or `None` if it is not.
    #[must_use]
    pub fn encryption(&self) -> Option<&EncryptionInfo> {
        self.security.as_ref().map(|s| &s.info)
    }

    pub(crate) fn security(&self) -> Option<&Security> {
        self.security.as_ref()
    }

    /// The raw input.
    #[must_use]
    pub fn input(&self) -> &'a [u8] {
        self.input
    }

    /// The header.
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The version from the header (the catalog `Version` entry may override it, 7.7.2).
    #[must_use]
    pub fn header_version(&self) -> Version {
        self.header.version
    }

    /// The `startxref` value.
    #[must_use]
    pub fn startxref(&self) -> u64 {
        self.startxref
    }

    /// The sections, newest first.
    #[must_use]
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// The most recent trailer dictionary.
    #[must_use]
    pub fn trailer(&self) -> &Dictionary {
        // `parse` always reads at least one section.
        static EMPTY: std::sync::OnceLock<Dictionary> = std::sync::OnceLock::new();
        self.sections.first().map_or_else(|| EMPTY.get_or_init(Dictionary::new), |s| &s.trailer)
    }

    /// The merged cross-reference information (newest entry per object number).
    #[must_use]
    pub fn xref(&self) -> &BTreeMap<u32, XrefEntry> {
        &self.xref
    }

    /// The trailer `Size` entry.
    #[must_use]
    pub fn size(&self) -> Option<u64> {
        self.trailer().get_integer("Size").and_then(|s| u64::try_from(s).ok())
    }

    /// The catalog reference from the trailer `Root` entry.
    pub fn root(&self) -> Result<ObjectId> {
        self.trailer()
            .get_reference("Root")
            .ok_or_else(|| Error::new(ErrorKind::InvalidTrailer, "trailer Root shall be an indirect reference"))
    }

    /// Identifiers of all in-use objects, by object number.
    pub fn object_ids(&self) -> impl Iterator<Item = ObjectId> + '_ {
        let size = self.size().unwrap_or(u64::MAX);
        self.xref.iter().filter_map(move |(&number, entry)| match entry {
            XrefEntry::InUse { generation, .. } if number != 0 && u64::from(number) < size => {
                Some(ObjectId { number, generation: *generation })
            }
            XrefEntry::Compressed { .. } if number != 0 && u64::from(number) < size => {
                Some(ObjectId { number, generation: 0 })
            }
            _ => None,
        })
    }

    /// Reads the indirect object `id`. Returns `Ok(None)` if the object is
    /// free or undefined, which the specification treats as null (7.3.10).
    ///
    /// Any value in it can be an object of its own. Names, numbers, booleans
    /// and null take the place of the references to them, so that they are the
    /// same as direct ones; an entry whose value is null is missing (7.3.7).
    /// [`PdfFile::get_stored`] returns the object as it is in the file.
    pub fn get(&self, id: ObjectId) -> Result<Option<IndirectBody>> {
        let mut body = self.get_stored(id)?;
        // Objects in memory that are missing can still be added.
        if self.memory.is_none() {
            match &mut body {
                Some(IndirectBody::Object(object @ (Object::Array(_) | Object::Dictionary(_)))) => {
                    self.replace_small(object);
                }
                Some(IndirectBody::Stream(stream)) => self.replace_small_entries(&mut stream.dict),
                _ => {}
            }
        }
        Ok(body)
    }

    /// Reads the indirect object `id` with all its references. Most callers
    /// want [`PdfFile::get`].
    pub fn get_stored(&self, id: ObjectId) -> Result<Option<IndirectBody>> {
        self.get_inner(id, MAX_LENGTH_LOOKUPS)
    }

    fn replace_small(&self, object: &mut Object) {
        match object {
            Object::Reference(id) => {
                if let Some(small) = self.small_value(*id) {
                    *object = small;
                }
            }
            Object::Array(items) => items.iter_mut().for_each(|item| self.replace_small(item)),
            Object::Dictionary(dict) => self.replace_small_entries(dict),
            _ => {}
        }
    }

    fn replace_small_entries(&self, dict: &mut Dictionary) {
        dict.iter_mut().for_each(|(_, value)| self.replace_small(value));
        dict.remove_null();
    }

    /// The value of an object if it is small.
    fn small_value(&self, id: ObjectId) -> Option<Object> {
        if let Some(known) = self.small.borrow().get(&id) {
            return known.clone();
        }
        let mut current = id;
        let mut value = None;
        for _ in 0..MAX_SMALL_CHAIN {
            // An object that cannot be read is an error where it is needed.
            let Ok(object) = self.small_object(current) else { break };
            match object {
                Some(Object::Reference(next)) => current = next,
                object => {
                    value = object;
                    break;
                }
            }
        }
        self.small.borrow_mut().insert(id, value.clone());
        value
    }

    /// Reads an object, but not one that begins like a string, an array or a
    /// dictionary.
    fn small_object(&self, id: ObjectId) -> Result<Option<Object>> {
        let next = match self.entry_of(id) {
            Some(XrefEntry::InUse { offset, generation }) if generation == id.generation => {
                let start = usize::try_from(offset).ok().and_then(|o| o.checked_add(self.header.base));
                let (found, end) = self.object_header(start.unwrap_or(self.input.len()))?;
                if found != id {
                    return Ok(None);
                }
                self.input.get(end..).unwrap_or_default().iter().copied().find(|b| !is_whitespace(*b))
            }
            Some(XrefEntry::Compressed { stream, index }) if id.generation == 0 => {
                let stream = self.object_stream(stream, MAX_LENGTH_LOOKUPS)?;
                let data = usize::try_from(index).ok().and_then(|i| stream.text(i)).unwrap_or_default();
                data.iter().copied().find(|b| !is_whitespace(*b))
            }
            // Viewers that ignore generation numbers or `Size` find an object
            // here. The reference stays, so that this can be examined.
            _ => {
                let is_missing = matches!(self.xref.get(&id.number), None | Some(XrefEntry::Free { .. }));
                return Ok(is_missing.then_some(Object::Null));
            }
        };
        if matches!(next, Some(b'<' | b'[' | b'(')) {
            return Ok(None);
        }
        Ok(match self.get_stored(id)? {
            Some(IndirectBody::Object(Object::String(_) | Object::Array(_) | Object::Dictionary(_)))
            | Some(IndirectBody::Stream(_)) => None,
            Some(IndirectBody::Object(Object::Name(name))) if name.as_bytes().len() > MAX_SMALL_NAME => None,
            Some(IndirectBody::Object(object)) => Some(object),
            None => Some(Object::Null),
        })
    }

    /// The identifier at the begin of an object, and where that ends.
    fn object_header(&self, pos: usize) -> Result<(ObjectId, usize)> {
        let end = pos.saturating_add(MAX_OBJECT_HEADER).min(self.input.len());
        let mut parser = Parser::at(&self.input[..end], pos.min(end));
        let id = parser.parse_object_header()?;
        Ok((id, parser.position()))
    }

    fn entry_of(&self, id: ObjectId) -> Option<XrefEntry> {
        // Objects numbered at or above Size are missing (Table 15).
        if self.size().is_some_and(|s| u64::from(id.number) >= s) {
            return None;
        }
        self.xref.get(&id.number).copied()
    }

    fn get_inner(&self, id: ObjectId, lookups: usize) -> Result<Option<IndirectBody>> {
        if let Some(memory) = &self.memory {
            return Ok(memory.added.get(id).or_else(|| memory.base.get(id)).cloned());
        }
        match self.entry_of(id) {
            Some(XrefEntry::InUse { offset, generation }) if generation == id.generation => {
                let pos = usize::try_from(offset)
                    .ok()
                    .and_then(|o| o.checked_add(self.header.base))
                    .filter(|&p| p < self.input.len())
                    .ok_or_else(|| {
                        Error::new(ErrorKind::InvalidXref, format!("offset of object {id} is beyond the file"))
                    })?;
                self.parse_at(id, pos, lookups).map(Some)
            }
            // Compressed objects have generation 0 (7.5.7).
            Some(XrefEntry::Compressed { stream, index }) if id.generation == 0 => {
                self.compressed_object(id, stream, index, lookups).map(|o| Some(IndirectBody::Object(o)))
            }
            _ => Ok(None),
        }
    }

    /// The value of an indirect `Length`, if it is an integer.
    fn stream_length(&self, id: ObjectId, lookups: usize) -> Result<Option<i64>> {
        let Some(left) = lookups.checked_sub(1) else { return Ok(None) };
        if let Some(known) = self.lengths.borrow().get(&id) {
            return known.clone();
        }
        let length = self.get_inner(id, left).map(|body| match body {
            Some(IndirectBody::Object(Object::Integer(n))) => Some(n),
            _ => None,
        });
        // With fewer lookups, more fails.
        if lookups == MAX_LENGTH_LOOKUPS {
            self.lengths.borrow_mut().insert(id, length.clone());
        }
        length
    }

    fn parse_at(&self, id: ObjectId, pos: usize, lookups: usize) -> Result<IndirectBody> {
        // Many wrong entries can point at one long object, so that only its
        // begin is read.
        let (found, _) = self.object_header(pos)?;
        if found != id {
            return Err(Error::at(
                ErrorKind::InvalidXref,
                pos,
                format!("cross-reference entry for {id} points at object {found}"),
            ));
        }
        let obj =
            Parser::at(self.input, pos).parse_indirect_object(&mut |length| self.stream_length(length, lookups))?;
        match &self.security {
            Some(security) => security.decrypt_body(id, obj.body),
            None => Ok(obj.body),
        }
    }

    fn compressed_object(&self, id: ObjectId, stream: u32, index: u32, lookups: usize) -> Result<Object> {
        let objstm = self.object_stream(stream, lookups)?;
        let i = usize::try_from(index).unwrap_or(usize::MAX);
        let &(number, _) = objstm.objects.get(i).ok_or_else(|| {
            Error::new(ErrorKind::InvalidXref, format!("object stream {stream} has no object at index {index}"))
        })?;
        if number != id.number {
            return Err(Error::new(
                ErrorKind::InvalidXref,
                format!("object stream {stream} index {index} holds object {number}, not {}", id.number),
            ));
        }
        if let Some(Some(known)) = objstm.parsed.borrow().get(i) {
            return Ok(known.clone());
        }
        let slice = objstm.text(i).ok_or_else(|| Error::new(ErrorKind::InvalidXref, "object stream offset"))?;
        let mut parser = Parser::new(slice);
        let obj = parser.parse_object()?;
        if !parser.at_end()? {
            return Err(Error::new(
                ErrorKind::InvalidXref,
                format!("trailing data after object {id} in object stream"),
            ));
        }
        let kept = self.kept.get().saturating_add(slice.len());
        if kept <= MAX_KEPT
            && let Some(slot) = objstm.parsed.borrow_mut().get_mut(i)
        {
            *slot = Some(obj.clone());
            self.kept.set(kept);
        }
        Ok(obj)
    }

    /// The numbers of the objects in an object stream.
    pub(crate) fn objects_in_stream(&self, number: u32) -> Result<Vec<u32>> {
        Ok(self.object_stream(number, MAX_LENGTH_LOOKUPS)?.objects.iter().map(|o| o.0).collect())
    }

    fn object_stream(&self, number: u32, lookups: usize) -> Result<Rc<ObjectStream>> {
        if let Some(known) = self.object_streams.borrow().get(&number) {
            return known.clone();
        }
        let stream = self.read_object_stream(number, lookups).map(Rc::new);
        // With fewer lookups, more fails.
        if stream.is_ok() || lookups == MAX_LENGTH_LOOKUPS {
            self.object_streams.borrow_mut().insert(number, stream.clone());
        }
        stream
    }

    fn read_object_stream(&self, number: u32, lookups: usize) -> Result<ObjectStream> {
        let id = ObjectId { number, generation: 0 };
        // An object stream is an uncompressed indirect stream.
        let stream = match self.entry_of(id) {
            Some(XrefEntry::InUse { .. }) => match self.get_inner(id, lookups)? {
                Some(IndirectBody::Stream(s)) => s,
                _ => return Err(Error::new(ErrorKind::InvalidXref, format!("object {id} is not an object stream"))),
            },
            _ => return Err(Error::new(ErrorKind::InvalidXref, format!("object stream {id} is not an in-use object"))),
        };
        if !stream.dict.has_type("ObjStm") {
            return Err(Error::new(ErrorKind::InvalidXref, format!("object {id} does not have Type ObjStm")));
        }
        let int = |key: &str| -> Result<usize> {
            stream.dict.get_integer(key).and_then(|v| usize::try_from(v).ok()).ok_or_else(|| {
                Error::new(ErrorKind::InvalidXref, format!("object stream {key} shall be a non-negative integer"))
            })
        };
        let (n, first) = (int("N")?, int("First")?);
        if n > MAX_OBJECTS_PER_STREAM {
            return Err(Error::new(ErrorKind::LimitExceeded, "too many objects in object stream"));
        }
        let data = decode_stream(&stream, &self.limits)?;
        let header =
            data.get(..first).ok_or_else(|| Error::new(ErrorKind::InvalidXref, "object stream First beyond data"))?;
        let mut parser = Parser::new(header);
        let mut objects = Vec::with_capacity(n);
        for _ in 0..n {
            let (Object::Integer(num), Object::Integer(off)) = (parser.parse_object()?, parser.parse_object()?) else {
                return Err(Error::new(ErrorKind::InvalidXref, "object stream header shall contain integer pairs"));
            };
            let num = u32::try_from(num).map_err(|_| Error::new(ErrorKind::InvalidXref, "object number"))?;
            let off = usize::try_from(off).map_err(|_| Error::new(ErrorKind::InvalidXref, "object offset"))?;
            let abs = first.checked_add(off).filter(|&a| a <= data.len());
            let abs = abs.ok_or_else(|| Error::new(ErrorKind::InvalidXref, "object offset beyond data"))?;
            if objects.last().is_some_and(|&(_, prev)| prev > abs) {
                return Err(Error::new(ErrorKind::InvalidXref, "object stream offsets shall increase"));
            }
            objects.push((num, abs));
        }
        let parsed = RefCell::new(vec![None; objects.len()]);
        Ok(ObjectStream { data, objects, parsed })
    }

    /// The dictionary of the stream object `id`, without decrypting its
    /// data; `None` if the object is not a stream.
    pub fn stream_dictionary(&self, id: ObjectId) -> Result<Option<Dictionary>> {
        match self.get(id) {
            Ok(Some(IndirectBody::Stream(s))) => Ok(Some(s.dict)),
            // Only the embedded files need a password that was not given.
            Err(e) if e.kind == ErrorKind::InvalidPassword => match self.entry_of(id) {
                Some(XrefEntry::InUse { offset, .. }) => {
                    let pos = usize::try_from(offset).unwrap_or(usize::MAX).saturating_add(self.header.base);
                    let mut length = |id| self.stream_length(id, MAX_LENGTH_LOOKUPS);
                    let object =
                        Parser::at(self.input, pos.min(self.input.len())).parse_indirect_object(&mut length)?;
                    Ok(object.body.as_stream().map(|s| s.dict.clone()))
                }
                _ => Err(e),
            },
            Ok(_) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Follows references until a direct object is reached. Missing objects
    /// resolve to null; references to streams are returned unchanged.
    pub fn resolve(&self, obj: &Object) -> Result<Object> {
        let mut current = obj.clone();
        for _ in 0..MAX_REFERENCE_CHAIN {
            let Object::Reference(id) = current else { return Ok(current) };
            current = match self.get(id)? {
                None => Object::Null,
                Some(IndirectBody::Object(o)) => o,
                Some(IndirectBody::Stream(_)) => return Ok(Object::Reference(id)),
            };
        }
        Err(Error::new(ErrorKind::LimitExceeded, "reference chain too long or cyclic"))
    }

    /// Like [`PdfFile::get_dictionary`], but without `Kids`: a node of a tree
    /// from which others inherit. It is kept, because everything below it asks
    /// for it, and to read a long list each time would take very long.
    pub fn get_node(&self, id: ObjectId) -> Result<Rc<Dictionary>> {
        if let Some(node) = self.nodes.borrow().get(&id) {
            return Ok(Rc::clone(node));
        }
        let mut node = self.get_dictionary(id)?;
        node.remove(b"Kids");
        let node = Rc::new(node);
        // Objects in memory can still change.
        if self.memory.is_none() {
            self.nodes.borrow_mut().insert(id, Rc::clone(&node));
        }
        Ok(node)
    }

    /// Reads `id` and requires it to be a dictionary (or stream dictionary).
    pub fn get_dictionary(&self, id: ObjectId) -> Result<Dictionary> {
        match self.get(id)? {
            Some(IndirectBody::Object(Object::Dictionary(d))) => Ok(d),
            Some(IndirectBody::Stream(s)) => Ok(s.dict),
            Some(IndirectBody::Object(Object::Reference(r))) => match self.resolve(&Object::Reference(r))? {
                Object::Dictionary(d) => Ok(d),
                other => Err(Error::new(
                    ErrorKind::InvalidDocument,
                    format!("object {id} is a {}, expected dictionary", other.type_name()),
                )),
            },
            Some(IndirectBody::Object(other)) => Err(Error::new(
                ErrorKind::InvalidDocument,
                format!("object {id} is a {}, expected dictionary", other.type_name()),
            )),
            None => Err(Error::new(ErrorKind::InvalidDocument, format!("object {id} does not exist"))),
        }
    }
}

/// Reads one cross-reference section and its trailer at `offset` (relative to `base`).
fn read_section(input: &[u8], base: usize, offset: u64, limits: &DecodeLimits) -> Result<Section> {
    let pos = usize::try_from(offset)
        .ok()
        .and_then(|o| o.checked_add(base))
        .filter(|&p| p < input.len())
        .ok_or_else(|| Error::new(ErrorKind::InvalidTrailer, format!("xref offset {offset} is beyond the file")))?;
    if input[pos..].starts_with(b"xref") {
        let mut spaces = None;
        let (entries, trailer_pos) = read_xref_section(input, pos, &mut spaces)?;
        let mut parser = Parser::at(input, trailer_pos + 7);
        let trailer = match parser.parse_object()? {
            Object::Dictionary(d) => d,
            other => {
                return Err(Error::at(
                    ErrorKind::InvalidTrailer,
                    trailer_pos,
                    format!("trailer shall be a dictionary, found {}", other.type_name()),
                ));
            }
        };
        return Ok(Section { offset, kind: SectionKind::Table, entries, trailer, hybrid: None, spaces });
    }
    // Otherwise a cross-reference stream object (7.5.8).
    let mut parser = Parser::at(input, pos);
    let Ok(obj) = parser.parse_indirect_object(&mut |_| {
        Err(Error::new(ErrorKind::InvalidXref, "the Length of a cross-reference stream shall be direct"))
    }) else {
        return Err(Error::at(
            ErrorKind::InvalidXref,
            pos,
            "startxref/Prev points at neither 'xref' nor a cross-reference stream",
        ));
    };
    let IndirectBody::Stream(stream) = obj.body else {
        return Err(Error::at(ErrorKind::InvalidXref, pos, "startxref/Prev points at an object that is not a stream"));
    };
    if !stream.dict.has_type("XRef") {
        return Err(Error::at(ErrorKind::InvalidXref, pos, "cross-reference stream shall have Type XRef"));
    }
    for key in ["Filter", "DecodeParms"] {
        if matches!(stream.dict.get(key), Some(Object::Reference(_))) {
            return Err(Error::at(
                ErrorKind::InvalidXref,
                pos,
                format!("{key} of a cross-reference stream shall be direct"),
            ));
        }
    }
    let layout = XrefStreamLayout::from_dict(&stream.dict).map_err(|e| e.with_offset(pos))?;
    let data = decode_stream(&stream, limits)?;
    let entries = parse_xref_stream_data(&data, &layout)?;
    Ok(Section { offset, kind: SectionKind::Stream(obj.id), entries, trailer: stream.dict, hybrid: None, spaces: None })
}

/// Parses the final `startxref` / offset / `%%EOF` lines (7.5.5).
pub fn parse_startxref(input: &[u8]) -> Result<u64> {
    let mut end = input.len();
    while end > 0 && is_whitespace(input[end - 1]) {
        end -= 1;
    }
    if !input[..end].ends_with(b"%%EOF") {
        return Err(Error::new(ErrorKind::InvalidTrailer, "the last line shall contain only %%EOF"));
    }
    let eof_pos = end - 5;
    if eof_pos > 0 && !is_eol(input[eof_pos - 1]) {
        return Err(Error::at(ErrorKind::InvalidTrailer, eof_pos, "%%EOF shall be on its own line"));
    }
    let kw = rfind(&input[..eof_pos], b"startxref")
        .ok_or_else(|| Error::new(ErrorKind::InvalidTrailer, "no startxref keyword"))?;
    let between = &input[kw + 9..eof_pos];
    let text = std::str::from_utf8(between).map_err(|_| Error::at(ErrorKind::InvalidTrailer, kw, "bad startxref"))?;
    let mut lines = text.split(['\r', '\n']).filter(|l| !l.is_empty());
    let offset = lines
        .next()
        .and_then(|l| l.parse::<u64>().ok())
        .ok_or_else(|| Error::at(ErrorKind::InvalidTrailer, kw, "startxref shall be followed by a byte offset"))?;
    if lines.next().is_some() || !between.first().copied().is_some_and(is_eol) {
        return Err(Error::at(ErrorKind::InvalidTrailer, kw, "startxref, offset and %%EOF shall be on separate lines"));
    }
    Ok(offset)
}
