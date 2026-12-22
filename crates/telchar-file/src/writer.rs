//! Writing complete PDF files and incremental updates (ISO 32000-2 7.5).

use crate::extension::IsoExtension;
use crate::header::{Version, write_header};
use crate::hybrid::hidden_objects;
use crate::identity::Identity;
use crate::integrity::{Gap, MacKeys, UnsignedFile, attached_to, write_open};
use crate::linearized;
use crate::reader::{PdfFile, SectionKind};
use crate::security::{self, Access, CryptMethod, Encryption, Nonces, Security};
use crate::xref::{XrefEntry, XrefSection, write_xref_section, write_xref_stream_data};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use telchar_crypto::{Random, md5::Md5};
use telchar_filters::flate_stream;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, IndirectObject, MAX_GENERATION, Object, ObjectId, PdfString, Result,
    Stream, write_indirect_object, write_object,
};

/// Entries the caller supplies for the trailer of a new file (Table 15).
#[derive(Debug, Clone)]
pub struct TrailerInfo {
    /// The catalog dictionary (required).
    pub root: ObjectId,
    /// The deprecated document information dictionary (optional).
    pub info: Option<ObjectId>,
}

/// How cross-reference information and objects are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum XrefMode {
    /// A classic cross-reference table and trailer (7.5.4, 7.5.5).
    #[default]
    Table,
    /// A Flate-compressed cross-reference stream (7.5.8).
    Stream,
    /// A cross-reference stream, with every eligible object stored in
    /// Flate-compressed object streams (7.5.7).
    ObjectStreams,
    /// Cross-reference tables for programs that know nothing newer than PDF
    /// 1.4, and a cross-reference stream for the others (7.5.8.4).
    ///
    /// The objects of the logical structure, the properties of layers,
    /// collections, requirements and document parts are stored in object
    /// streams. An old program does not find them and shows the document
    /// without these features. A document that has none of them gets an
    /// ordinary table. Encrypted and linearized files cannot be written in
    /// this way.
    Hybrid,
}

/// Maximum number of objects per object stream written by [`FileWriter`]
/// (7.5.7 NOTE 4 recommends limiting it).
pub const OBJECTS_PER_STREAM: usize = 200;

/// Builds a new PDF file: header, body, a single cross-reference section and trailer.
///
/// All objects get generation 0, as 7.3.10 requires for newly created files.
#[derive(Debug, Clone)]
pub struct FileWriter {
    version: Version,
    objects: BTreeMap<u32, Option<IndirectBody>>,
    next_number: u32,
    id_entropy: Vec<u8>,
    mode: XrefMode,
    encryption: Option<Encryption>,
    linearized: bool,
    hint_overflow: bool,
    /// Renewed whenever an object changes to which others can already
    /// refer.
    pub(crate) identity: Identity,
    /// The first number that does not belong to another writer.
    first: u32,
}

impl FileWriter {
    /// A writer producing a file with the given header version.
    #[must_use]
    pub fn new(version: Version) -> Self {
        Self {
            version,
            objects: BTreeMap::new(),
            next_number: 1,
            id_entropy: Vec::new(),
            mode: XrefMode::Table,
            encryption: None,
            linearized: false,
            hint_overflow: false,
            identity: Identity::default(),
            first: 1,
        }
    }

    /// An empty writer for further objects, which can refer to those of this
    /// one, for [`crate::PdfFile::from_writers`]. It can also define objects
    /// that are only reserved here. It cannot write a file.
    #[must_use]
    pub fn addition(&self) -> Self {
        let mut out = Self::new(self.version);
        out.next_number = self.next_number;
        out.first = self.next_number;
        out
    }

    /// The header version.
    #[must_use]
    pub fn version(&self) -> Version {
        self.version
    }

    /// Selects how cross-reference information is written. Stream modes
    /// require PDF 1.5 or later.
    pub fn set_xref_mode(&mut self, mode: XrefMode) -> Result<()> {
        if mode != XrefMode::Table && self.version < (Version { major: 1, minor: 5 }) {
            return Err(Error::new(ErrorKind::InvalidXref, "cross-reference streams require PDF 1.5 or later"));
        }
        self.mode = mode;
        Ok(())
    }

    /// Encrypts the file (7.6). Requires PDF 2.0.
    ///
    /// Every call of [`FileWriter::write`] uses a new key, so the output is
    /// no longer reproducible.
    pub fn set_encryption(&mut self, encryption: Encryption) -> Result<()> {
        if self.version < security::REQUIRED_VERSION {
            return Err(Error::new(ErrorKind::InvalidEncryption, "AES-256 encryption requires PDF 2.0"));
        }
        self.encryption = Some(encryption);
        Ok(())
    }

    /// Whether the file will be encrypted.
    #[must_use]
    pub fn is_encrypted(&self) -> bool {
        self.encryption.is_some()
    }

    /// Writes a linearized file (Annex F), in which a reader finds the
    /// first page and everything it needs at the beginning.
    ///
    /// The objects get new numbers. [`FileWriter::write`] fails if the
    /// document has no page.
    pub fn set_linearized(&mut self, linearized: bool) {
        self.linearized = linearized;
    }

    /// Puts the hint tables that the first pages do not need into an
    /// overflow hint stream at the end of a linearized file (F.3.6), so that
    /// the first page arrives a little earlier. Some programs do not read
    /// this stream.
    pub fn set_hint_overflow(&mut self, overflow: bool) {
        self.hint_overflow = overflow;
    }

    /// Extra bytes hashed into the file identifier (for example the current
    /// time and the file's location, as 14.4 suggests). Without it the
    /// identifier depends only on the file contents, which keeps output
    /// reproducible.
    pub fn set_id_entropy(&mut self, entropy: impl Into<Vec<u8>>) {
        self.id_entropy = entropy.into();
    }

    /// Reserves an object number, for forward references. The object must be
    /// defined with [`FileWriter::set`] before writing.
    pub fn reserve(&mut self) -> ObjectId {
        let number = self.next_number;
        self.next_number += 1;
        self.objects.insert(number, None);
        ObjectId { number, generation: 0 }
    }

    /// Defines a previously reserved object.
    pub fn set(&mut self, id: ObjectId, body: impl Into<IndirectBody>) -> Result<()> {
        if id.generation != 0 {
            return Err(Error::new(ErrorKind::InvalidObjectNumber, "new files use generation 0 only (7.3.10)"));
        }
        match self.objects.get_mut(&id.number) {
            Some(slot) => {
                *slot = Some(body.into());
                self.identity = Identity::default();
                Ok(())
            }
            None if (1..self.first).contains(&id.number) => {
                self.objects.insert(id.number, Some(body.into()));
                Ok(())
            }
            None => Err(Error::new(ErrorKind::InvalidObjectNumber, format!("object {id} was not reserved"))),
        }
    }

    /// Adds an object and returns its identifier.
    pub fn add(&mut self, body: impl Into<IndirectBody>) -> ObjectId {
        let id = self.reserve();
        self.objects.insert(id.number, Some(body.into()));
        id
    }

    /// A defined object.
    #[must_use]
    pub fn get(&self, id: ObjectId) -> Option<&IndirectBody> {
        self.objects.get(&id.number).filter(|_| id.generation == 0)?.as_ref()
    }

    /// A defined object, to be changed.
    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut IndirectBody> {
        self.identity = Identity::default();
        self.objects.get_mut(&id.number).filter(|_| id.generation == 0)?.as_mut()
    }

    /// Number of objects reserved or added.
    #[must_use]
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    /// Whether no objects were added.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// The objects, for example to copy them to another file. All of them
    /// must be defined.
    pub fn into_objects(self) -> Result<BTreeMap<u32, IndirectBody>> {
        let defined = |(number, body): (u32, Option<IndirectBody>)| {
            let missing =
                || Error::new(ErrorKind::InvalidObjectNumber, format!("object {number} reserved but not set"));
            Ok((number, body.ok_or_else(missing)?))
        };
        self.objects.into_iter().map(defined).collect()
    }

    /// The numbers of the objects that are defined.
    pub(crate) fn defined(&self) -> impl Iterator<Item = u32> {
        self.objects.iter().filter_map(|(&number, body)| body.as_ref().map(|_| number))
    }

    /// Serializes the file.
    pub fn write(&self, trailer: &TrailerInfo) -> Result<Vec<u8>> {
        if self.first != 1 {
            return Err(Error::new(ErrorKind::InvalidDocument, "an addition to another writer cannot be a file"));
        }
        for id in [Some(trailer.root), trailer.info].into_iter().flatten() {
            if !matches!(self.objects.get(&id.number), Some(Some(_))) || id.generation != 0 {
                return Err(Error::new(ErrorKind::InvalidTrailer, format!("trailer refers to undefined object {id}")));
            }
        }
        let mut bodies: Vec<(u32, &IndirectBody)> = Vec::with_capacity(self.objects.len());
        for (&number, body) in &self.objects {
            let body = body.as_ref().ok_or_else(|| {
                Error::new(ErrorKind::InvalidObjectNumber, format!("object {number} reserved but not set"))
            })?;
            bodies.push((number, body));
        }
        if self.mode == XrefMode::Hybrid {
            if self.linearized {
                return Err(Error::unsupported("7.5.8.4", "linearized hybrid-reference files"));
            }
            if self.encryption.is_some() {
                let what = "programs that need a cross-reference table cannot decrypt AES-256 (7.5.8.4)";
                return Err(Error::new(ErrorKind::InvalidEncryption, what));
            }
            let objects = bodies.iter().map(|(n, b)| (*n, (*b).clone())).collect();
            let hidden = hidden_objects(&objects, trailer.root, trailer.info)?;
            if !hidden.is_empty() {
                return self.write_hybrid(&bodies, &hidden, trailer);
            }
        }
        let start = self.begin_encryption(trailer.root)?;
        if self.linearized {
            let mut objects: BTreeMap<u32, IndirectBody> = bodies.into_iter().map(|(n, b)| (n, b.clone())).collect();
            let encryption = start.map(|start| {
                objects.extend(start.catalog.map(|c| (trailer.root.number, c)));
                (start.security, start.nonces, start.dictionary)
            });
            let source = linearized::Source {
                version: self.version,
                mode: self.mode,
                objects,
                trailer: trailer.clone(),
                encryption,
                id_entropy: &self.id_entropy,
                hint_overflow: self.hint_overflow,
            };
            return linearized::write(source);
        }
        let mut out = Vec::new();
        write_header(&mut out, self.version, true);
        let mut section = XrefSection::new();
        let mut next_number = self.objects.keys().next_back().copied().unwrap_or(0) + 1;

        let mut encrypt = None;
        let mut encrypt_entry = None;
        let mut catalog = None;
        if let Some(start) = start {
            // The encryption dictionary is not encrypted and not stored in
            // an object stream (7.6.2, 7.5.7).
            let id = ObjectId { number: next_number, generation: 0 };
            next_number += 1;
            section.insert(id.number, XrefEntry::InUse { offset: out.len() as u64, generation: 0 });
            write_indirect_object(&mut out, &IndirectObject { id, body: start.dictionary.into() })?;
            encrypt = Some((start.security, start.nonces));
            encrypt_entry = Some(id);
            catalog = start.catalog;
        }
        if let Some(catalog) = &catalog {
            for (number, body) in &mut bodies {
                if *number == trailer.root.number {
                    *body = catalog;
                }
            }
        }
        let mut seal = |id: ObjectId, body: IndirectBody| match &mut encrypt {
            Some((security, nonces)) => security.encrypt_body(id, body, nonces),
            None => Ok(body),
        };

        // Objects that go into object streams: non-stream objects that are
        // not a bare reference (7.5.7). All are generation 0 here.
        let (compressed, direct): (Vec<_>, Vec<_>) =
            bodies.into_iter().partition(|(_, body)| self.mode == XrefMode::ObjectStreams && is_compressible(body));
        for (number, body) in direct {
            section.insert(number, XrefEntry::InUse { offset: out.len() as u64, generation: 0 });
            let id = ObjectId { number, generation: 0 };
            write_indirect_object(&mut out, &IndirectObject { id, body: seal(id, body.clone())? })?;
        }
        for chunk in compressed.chunks(OBJECTS_PER_STREAM) {
            let stream_number = next_number;
            next_number += 1;
            for (index, (number, _)) in chunk.iter().enumerate() {
                section.insert(*number, XrefEntry::Compressed { stream: stream_number, index: index as u32 });
            }
            section.insert(stream_number, XrefEntry::InUse { offset: out.len() as u64, generation: 0 });
            // Strings in object streams are encrypted with the stream only.
            let id = ObjectId { number: stream_number, generation: 0 };
            let body = seal(id, object_stream(chunk)?.into())?;
            write_indirect_object(&mut out, &IndirectObject { id, body })?;
        }

        let mut hasher = Md5::new();
        hasher.update(&out);
        hasher.update(&self.id_entropy);
        let mut dict = new_trailer(trailer, hasher);
        if let Some(id) = encrypt_entry {
            dict.set("Encrypt", id);
        }
        let mut ending = Ending::standalone(encrypt);
        if matches!(self.mode, XrefMode::Table | XrefMode::Hybrid) {
            let max = next_number - 1;
            complete_free_list(&mut section, max);
            dict.set("Size", i64::from(max) + 1);
            finish(&mut out, 0, &section, &dict, &mut ending)?;
        } else {
            let xref_number = next_number;
            complete_free_list(&mut section, xref_number);
            let id = ObjectId { number: xref_number, generation: 0 };
            finish_stream(&mut out, 0, &mut section, dict, id, &mut ending)?;
        }
        ending.seal(&mut out)?;
        Ok(out)
    }
}

impl FileWriter {
    /// Writes two sections as in the example of 7.5.8.4. The main table has
    /// the hidden objects as free entries; the update has no entries of its
    /// own, but names the cross-reference stream.
    fn write_hybrid(
        &self,
        bodies: &[(u32, &IndirectBody)],
        hidden: &BTreeSet<u32>,
        trailer: &TrailerInfo,
    ) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        write_header(&mut out, self.version, true);
        let (compressed, direct): (Vec<_>, Vec<_>) = bodies.iter().copied().partition(|(n, _)| hidden.contains(n));
        let mut section = XrefSection::new();
        for (number, body) in direct {
            section.insert(number, XrefEntry::InUse { offset: out.len() as u64, generation: 0 });
            let id = ObjectId { number, generation: 0 };
            write_indirect_object(&mut out, &IndirectObject { id, body: body.clone() })?;
        }
        let first_stream = self.objects.keys().next_back().copied().unwrap_or(0) + 1;
        let streams: Vec<&[(u32, &IndirectBody)]> = compressed.chunks(OBJECTS_PER_STREAM).collect();
        let xref_number = first_stream + streams.len() as u32;
        complete_free_list(&mut section, xref_number);

        let mut hasher = Md5::new();
        hasher.update(&out);
        for (_, body) in &compressed {
            if let IndirectBody::Object(object) = body {
                let mut bytes = Vec::new();
                write_object(&mut bytes, object)?;
                hasher.update(&bytes);
            }
        }
        hasher.update(&self.id_entropy);
        let dict = new_trailer(trailer, hasher).with("Size", i64::from(xref_number) + 1);
        let main = out.len();
        let mut ending = Ending::standalone(None);
        finish(&mut out, 0, &section, &dict, &mut ending)?;

        let mut section = XrefSection::new();
        for (number, chunk) in (first_stream..).zip(streams) {
            for (index, (member, _)) in chunk.iter().enumerate() {
                section.insert(*member, XrefEntry::Compressed { stream: number, index: index as u32 });
            }
            section.insert(number, XrefEntry::InUse { offset: out.len() as u64, generation: 0 });
            let id = ObjectId { number, generation: 0 };
            write_indirect_object(&mut out, &IndirectObject { id, body: object_stream(chunk)?.into() })?;
        }
        let stream = out.len();
        section.insert(xref_number, XrefEntry::InUse { offset: stream as u64, generation: 0 });
        let id = ObjectId { number: xref_number, generation: 0 };
        let body = xref_stream(dict.clone(), &section).into();
        write_indirect_object(&mut out, &IndirectObject { id, body })?;

        // A section without entries still has a subsection (7.5.4).
        let update = out.len();
        out.extend_from_slice(b"xref\n0 0\ntrailer\n");
        ending.write_trailer(&mut out, &dict.with("Prev", main).with("XRefStm", stream))?;
        let _ = write!(out, "\nstartxref\n{update}\n%%EOF\n");
        Ok(out)
    }
}

/// The encryption of a new file.
struct EncryptionStart {
    security: Security,
    nonces: Nonces,
    dictionary: Dictionary,
    /// The catalog, if it has to declare extensions.
    catalog: Option<IndirectBody>,
}

impl FileWriter {
    fn begin_encryption(&self, root: ObjectId) -> Result<Option<EncryptionStart>> {
        let Some(encryption) = &self.encryption else { return Ok(None) };
        let (mut security, dictionary, nonces) = encryption.begin()?;
        let root = self.get(root).and_then(IndirectBody::dictionary);
        // Without encrypted streams the metadata needs no exception.
        if !security.info.encrypt_metadata && security.info.streams != CryptMethod::Identity {
            security.metadata = root.and_then(|d| d.get_reference("Metadata"));
        }
        let mut root = root.cloned().unwrap_or_default();
        let mut changed = false;
        for (needed, extension) in [
            (security.info.version == 6, IsoExtension::AesGcm),
            (security.info.requires_mac, IsoExtension::IntegrityProtection),
        ] {
            changed |= needed && extension.declare(&mut root)?;
        }
        let catalog = changed.then(|| IndirectBody::from(root));
        Ok(Some(EncryptionStart { security, nonces, dictionary, catalog }))
    }
}

/// Whether an object can be in an object stream: a non-stream object that is
/// not a bare reference (7.5.7). All are generation 0 in new files.
pub(crate) fn is_compressible(body: &IndirectBody) -> bool {
    matches!(body, IndirectBody::Object(o) if !matches!(o, Object::Reference(_)))
}

/// Packs objects into an object stream (7.5.7).
pub(crate) fn object_stream(objects: &[(u32, &IndirectBody)]) -> Result<Stream> {
    let mut header = Vec::new();
    let mut bodies = Vec::new();
    for (number, body) in objects {
        let _ = write!(header, "{number} {} ", bodies.len());
        if let IndirectBody::Object(o) = body {
            write_object(&mut bodies, o)?;
        }
        bodies.push(b'\n');
    }
    let first = header.len();
    header.extend_from_slice(&bodies);
    let dict = Dictionary::new().with("Type", Object::name("ObjStm")).with("N", objects.len()).with("First", first);
    Ok(flate_stream(dict, &header))
}

/// The trailer entries of a new file. The identifier is the hash of its
/// contents (14.4).
pub(crate) fn new_trailer(info: &TrailerInfo, contents: Md5) -> Dictionary {
    let id = PdfString::hex(contents.finish().to_vec());
    let mut dict =
        Dictionary::new().with("Root", info.root).with("ID", Object::Array(vec![id.clone().into(), id.into()]));
    if let Some(info) = info.info {
        dict.set("Info", info);
    }
    dict
}

/// Gives every number in 0..=max an entry; 0 heads an empty free list and
/// unused numbers are free entries that can never be reused.
fn complete_free_list(section: &mut XrefSection, max: u32) {
    section.insert(0, XrefEntry::Free { next: 0, generation: MAX_GENERATION });
    for n in 1..=max {
        section.entry(n).or_insert(XrefEntry::Free { next: 0, generation: MAX_GENERATION });
    }
}

/// What the trailer says about the MAC of the revision (ISO/TS 32004).
pub(crate) struct Ending {
    mac: Option<(MacKeys, Random)>,
    /// The MAC is part of this signature.
    signature: Option<ObjectId>,
    gap: Option<Gap>,
}

impl Ending {
    pub(crate) fn standalone(encryption: Option<(Security, Nonces)>) -> Self {
        let mac = encryption
            .filter(|(security, _)| security.info.requires_mac)
            .and_then(|(security, mut nonces)| Some((security.mac_keys()?, nonces.fork())));
        Self { mac, signature: None, gap: None }
    }

    pub(crate) fn write_trailer(&mut self, out: &mut Vec<u8>, trailer: &Dictionary) -> Result<()> {
        match (&mut self.mac, self.signature) {
            (None, _) => write_open(out, trailer)?,
            (Some(_), Some(id)) => write_open(out, &trailer.clone().with("AuthCode", attached_to(id)))?,
            (Some((keys, random)), None) => self.gap = Some(keys.write_trailer(out, trailer, random)?),
        }
        out.extend_from_slice(b">>");
        Ok(())
    }

    /// Enters the MAC into the complete file.
    pub(crate) fn seal(&mut self, out: &mut [u8]) -> Result<()> {
        match (&mut self.mac, self.gap) {
            (Some((keys, random)), Some(gap)) => keys.seal(out, gap, random),
            _ => Ok(()),
        }
    }
}

/// A cross-reference stream (7.5.8) from the entries of a trailer.
fn xref_stream(mut trailer: Dictionary, section: &XrefSection) -> Stream {
    let (data, w, index) = write_xref_stream_data(section);
    trailer.set("Type", Object::name("XRef"));
    trailer.set("W", Object::Array(w.iter().map(|&x| Object::from(x)).collect()));
    if !(index.len() == 1 && index[0].0 == 0 && Some(i64::from(index[0].1)) == trailer.get_integer("Size")) {
        trailer
            .set("Index", Object::Array(index.iter().flat_map(|&(a, b)| [Object::from(a), Object::from(b)]).collect()));
    }
    flate_stream(trailer, &data)
}

/// Appends a cross-reference stream object `id` covering `section` plus its
/// own entry, then `startxref` and `%%EOF` (7.5.8). `trailer` holds the
/// Table 15 entries; `Size` is computed unless already present.
fn finish_stream(
    out: &mut Vec<u8>,
    base: usize,
    section: &mut XrefSection,
    mut trailer: Dictionary,
    id: ObjectId,
    ending: &mut Ending,
) -> Result<()> {
    let offset = out.len() - base;
    section.insert(id.number, XrefEntry::InUse { offset: offset as u64, generation: id.generation });
    let max = section.keys().next_back().copied().unwrap_or(0);
    let size = match trailer.get_integer("Size") {
        Some(s) => s.max(i64::from(max) + 1),
        None => i64::from(max) + 1,
    };
    trailer.set("Size", size);
    // Stream entries come from the encoded stream itself.
    let Stream { mut dict, data } = xref_stream(trailer, section);
    dict.set("Length", data.len());
    let _ = writeln!(out, "{} {} obj", id.number, id.generation);
    ending.write_trailer(out, &dict)?;
    out.extend_from_slice(b"\nstream\n");
    out.extend_from_slice(&data);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    let _ = write!(out, "startxref\n{offset}\n%%EOF\n");
    Ok(())
}

/// Appends `xref`, `trailer`, `startxref` and `%%EOF`. `base` is the header offset.
fn finish(
    out: &mut Vec<u8>,
    base: usize,
    section: &XrefSection,
    trailer: &Dictionary,
    ending: &mut Ending,
) -> Result<()> {
    let xref_offset = out.len() - base;
    write_xref_section(out, section)?;
    out.extend_from_slice(b"trailer\n");
    ending.write_trailer(out, trailer)?;
    let _ = write!(out, "\nstartxref\n{xref_offset}\n%%EOF\n");
    Ok(())
}

/// A change made by an incremental update.
#[derive(Debug, Clone)]
enum Change {
    /// Allocated but not yet defined.
    Allocated,
    Set(IndirectBody),
    Delete,
}

/// Appends an incremental update to an existing file (7.5.6).
///
/// The original bytes stay intact. The new cross-reference section lists the
/// changed objects, entry 0 and every free entry whose link changed, as in
/// Annex H.7. Freed object numbers are reused with their incremented
/// generation numbers.
#[derive(Debug)]
pub struct IncrementalUpdate<'f, 'a> {
    file: &'f PdfFile<'a>,
    changes: BTreeMap<u32, (u16, Change)>,
    /// The next number that was never used. It can be too large.
    next_new: u64,
    /// Numbers above this one are in use, if `next_new` is too large.
    last_unused: u32,
    /// Below this number there is no free entry that can be reused.
    next_free: u32,
    trailer_entries: Dictionary,
    id_entropy: Vec<u8>,
    random: Option<Random>,
}

impl<'f, 'a> IncrementalUpdate<'f, 'a> {
    /// Starts an update of `file`.
    #[must_use]
    pub fn new(file: &'f PdfFile<'a>) -> Self {
        let max_existing = file.xref().keys().next_back().copied().unwrap_or(0);
        let size = file.size().filter(|&s| s <= u64::from(u32::MAX)).unwrap_or(0);
        let next_new = size.max(u64::from(max_existing) + 1);
        Self {
            file,
            changes: BTreeMap::new(),
            next_new,
            last_unused: u32::MAX,
            next_free: 1,
            trailer_entries: Dictionary::new(),
            id_entropy: Vec::new(),
            random: None,
        }
    }

    /// Source of initialization vectors when updating an encrypted file,
    /// instead of the operating system. See [`Encryption::with_random`].
    pub fn set_random(&mut self, random: Random) {
        self.random = Some(random);
    }

    /// The encryption for this update: that of the existing file.
    fn encryption(&self) -> Result<Option<(Security, Nonces)>> {
        let Some(security) = self.file.security() else { return Ok(None) };
        let allowed = security.info.permissions;
        if security.info.access != Access::Owner
            && !(allowed.modify || allowed.annotate || allowed.fill_forms || allowed.assemble)
        {
            return Err(Error::new(
                ErrorKind::InvalidPassword,
                "the file does not permit changes; open it with the owner password or another key",
            ));
        }
        if security.info.access == Access::Locked && security.info.requires_mac {
            return Err(Security::locked());
        }
        let mut security = security.clone();
        if !security.info.encrypt_metadata {
            // The update may replace the catalog or name another one.
            let root = self.trailer_entries.get_reference("Root").map_or_else(|| self.file.root(), Ok)?;
            let catalog = match self.changes.get(&root.number) {
                Some((_, Change::Set(body))) => body.dictionary().cloned().unwrap_or_default(),
                _ => self.file.get_dictionary(root)?,
            };
            security.metadata = catalog.get_reference("Metadata");
        }
        let random = match &self.random {
            Some(random) => random.clone(),
            None => security::system_random()?,
        };
        Ok(Some((security, Nonces::new(random))))
    }

    fn refuse_encryption_dictionary(&self, id: ObjectId) -> Result<()> {
        if self.file.security().is_some_and(|s| s.dictionary == Some(id)) {
            return Err(Error::new(ErrorKind::InvalidEncryption, "an update cannot change the encryption"));
        }
        Ok(())
    }

    /// Extra bytes hashed into the new second file identifier (14.4).
    pub fn set_id_entropy(&mut self, entropy: impl Into<Vec<u8>>) {
        self.id_entropy = entropy.into();
    }

    /// Allocates an identifier for a new object, reusing the lowest free
    /// object number whose generation is below 65535 (7.5.4, Annex H.7.5).
    /// Numbers freed by this same update are not reused. In files that use the
    /// greatest number, new objects get the greatest ones without an entry.
    pub fn allocate(&mut self) -> ObjectId {
        // Entries before the last one that was reused do not become free again.
        let reusable = self.file.xref().range(self.next_free..).find_map(|(&n, e)| match e {
            XrefEntry::Free { generation, .. } if *generation < MAX_GENERATION && !self.changes.contains_key(&n) => {
                Some(ObjectId { number: n, generation: *generation })
            }
            _ => None,
        });
        self.next_free = reusable.map_or(u32::MAX, |id| id.number);
        let id = reusable.unwrap_or_else(|| {
            let number = u32::try_from(self.next_new).unwrap_or_else(|_| self.unused());
            self.next_new += 1;
            ObjectId { number, generation: 0 }
        });
        self.changes.insert(id.number, (id.generation, Change::Allocated));
        id
    }

    /// The greatest number without an entry and without a change.
    fn unused(&mut self) -> u32 {
        while self.last_unused > 0
            && (self.file.xref().contains_key(&self.last_unused) || self.changes.contains_key(&self.last_unused))
        {
            self.last_unused -= 1;
        }
        self.last_unused
    }

    /// Adds a new object.
    pub fn add(&mut self, body: impl Into<IndirectBody>) -> ObjectId {
        let id = self.allocate();
        self.changes.insert(id.number, (id.generation, Change::Set(body.into())));
        id
    }

    /// Replaces an existing in-use object, or defines an allocated one.
    pub fn set(&mut self, id: ObjectId, body: impl Into<IndirectBody>) -> Result<()> {
        self.refuse_encryption_dictionary(id)?;
        let allocated = matches!(self.changes.get(&id.number), Some((g, Change::Allocated | Change::Set(_))) if *g == id.generation);
        if !allocated && !self.is_in_use(id) {
            return Err(Error::new(ErrorKind::InvalidObjectNumber, format!("object {id} is not in use")));
        }
        self.changes.insert(id.number, (id.generation, Change::Set(body.into())));
        Ok(())
    }

    /// An object as it will be after the update.
    pub fn get(&self, id: ObjectId) -> Result<Option<IndirectBody>> {
        match self.changes.get(&id.number) {
            Some((generation, Change::Set(body))) if *generation == id.generation => Ok(Some(body.clone())),
            Some(_) => Ok(None),
            None => self.file.get(id),
        }
    }

    /// Deletes an in-use object: its entry becomes free with the generation
    /// number incremented (7.5.4).
    pub fn delete(&mut self, id: ObjectId) -> Result<()> {
        self.refuse_encryption_dictionary(id)?;
        if !self.is_in_use(id) {
            return Err(Error::new(ErrorKind::InvalidObjectNumber, format!("object {id} is not in use")));
        }
        self.changes.insert(id.number, (id.generation, Change::Delete));
        Ok(())
    }

    /// Sets an additional trailer entry (for example a new `Root` or `Info`).
    /// `Size`, `Prev` and `ID` are maintained automatically.
    pub fn set_trailer_entry(&mut self, key: &'static str, value: impl Into<Object>) -> Result<()> {
        if matches!(key, "Size" | "Prev" | "ID" | "XRefStm" | "AuthCode") {
            return Err(Error::new(ErrorKind::InvalidTrailer, format!("{key} is maintained by the writer")));
        }
        if key == "Encrypt" {
            return Err(Error::new(ErrorKind::InvalidEncryption, "an update cannot change the encryption"));
        }
        self.trailer_entries.set(key, value);
        Ok(())
    }

    fn is_in_use(&self, id: ObjectId) -> bool {
        match self.file.xref().get(&id.number) {
            Some(XrefEntry::InUse { generation, .. }) => *generation == id.generation,
            Some(XrefEntry::Compressed { .. }) => id.generation == 0,
            _ => false,
        }
    }

    /// Returns the original file with the update appended.
    pub fn write(&self) -> Result<Vec<u8>> {
        let (mut out, mut ending, _) = self.append(None)?;
        ending.seal(&mut out)?;
        Ok(out)
    }

    /// Returns the file with the update appended, in which the object
    /// `signature` still has to receive its signature.
    ///
    /// The object shall be a signature dictionary (12.8.1, Table 255) set by
    /// this update without `ByteRange` and `Contents`; these are added with
    /// space for a signature of `reserve` bytes.
    pub fn write_for_signature(&self, signature: ObjectId, reserve: usize) -> Result<UnsignedFile> {
        if self.file.header().base != 0 {
            return Err(Error::new(ErrorKind::InvalidSignature, "a file with data before its header cannot be signed"));
        }
        let (mut bytes, ending, gap) = self.append(Some((signature, reserve)))?;
        let gap = gap.ok_or_else(|| {
            Error::new(ErrorKind::InvalidSignature, format!("{signature} is no signature dictionary of this update"))
        })?;
        let range = gap.complete(&mut bytes)?;
        Ok(UnsignedFile { bytes, range, mac: ending.mac })
    }

    fn append(&self, signature: Option<(ObjectId, usize)>) -> Result<(Vec<u8>, Ending, Option<Gap>)> {
        let no_number = || Error::new(ErrorKind::InvalidObjectNumber, "no object number is left");
        if self.changes.contains_key(&0) {
            return Err(no_number());
        }
        let input = self.file.input();
        if input.is_empty() {
            return Err(Error::new(ErrorKind::InvalidDocument, "a file that exists only in memory cannot be updated"));
        }
        let base = self.file.header().base;
        let mut out = input.to_vec();
        if !out.last().is_some_and(|&b| b == b'\n' || b == b'\r') {
            out.push(b'\n');
        }
        let appended_start = out.len();
        let mut encryption = self.encryption()?;
        let mut gap = None;
        let mut section = XrefSection::new();
        // State after the update: number -> entry (offsets filled below).
        let mut state: BTreeMap<u32, XrefEntry> = self.file.xref().clone();
        for (&number, (generation, change)) in &self.changes {
            let id = ObjectId { number, generation: *generation };
            match change {
                Change::Allocated => {
                    return Err(Error::new(
                        ErrorKind::InvalidObjectNumber,
                        format!("object {id} allocated but not set"),
                    ));
                }
                Change::Set(body) => {
                    let entry = XrefEntry::InUse { offset: (out.len() - base) as u64, generation: *generation };
                    let body = match &mut encryption {
                        Some((security, nonces)) => security.encrypt_body(id, body.clone(), nonces)?,
                        None => body.clone(),
                    };
                    match (signature, body) {
                        (Some((signature, reserve)), IndirectBody::Object(Object::Dictionary(mut dict)))
                            if signature == id =>
                        {
                            dict.remove(b"ByteRange");
                            dict.remove(b"Contents");
                            let _ = writeln!(out, "{} {} obj", id.number, id.generation);
                            gap = Some(Gap::write(&mut out, &dict, "Contents", reserve)?);
                            out.extend_from_slice(b"\nendobj\n");
                        }
                        (_, body) => write_indirect_object(&mut out, &IndirectObject { id, body })?,
                    }
                    state.insert(number, entry);
                    section.insert(number, entry);
                }
                Change::Delete => {
                    let next_generation = generation.saturating_add(1);
                    let entry = XrefEntry::Free { next: 0, generation: next_generation };
                    state.insert(number, entry);
                    section.insert(number, entry);
                }
            }
        }
        // Objects in an object stream are lost without it.
        if let Some((n, stream)) = state.iter().find_map(|(n, e)| match e {
            XrefEntry::Compressed { stream, .. } if self.changes.contains_key(stream) => Some((n, stream)),
            _ => None,
        }) {
            let message = format!("object stream {stream} cannot be changed, because it contains object {n}");
            return Err(Error::new(ErrorKind::InvalidObjectNumber, message));
        }
        // Rebuild the linked list of free entries: 0 -> a -> b -> ... -> 0.
        // Entries with generation 65535 can never be reused; they link to 0
        // outside the list (7.5.4 "second mechanism").
        let members: Vec<u32> = state
            .iter()
            .filter_map(|(&n, e)| match e {
                XrefEntry::Free { generation, .. } if n != 0 && *generation < MAX_GENERATION => Some(n),
                _ => None,
            })
            .collect();
        let mut links: Vec<(u32, u64)> = Vec::with_capacity(members.len() + 1);
        links.push((0, members.first().map_or(0, |&n| u64::from(n))));
        for (i, &n) in members.iter().enumerate() {
            links.push((n, members.get(i + 1).map_or(0, |&m| u64::from(m))));
        }
        for (n, next) in links {
            let generation = if n == 0 { MAX_GENERATION } else { state.get(&n).map_or(0, XrefEntry::generation) };
            let entry = XrefEntry::Free { next, generation };
            // Annex H.7 always rewrites entry 0; others only when they change.
            if n == 0 || state.get(&n) != Some(&entry) || section.contains_key(&n) {
                section.insert(n, entry);
            }
            state.insert(n, entry);
        }
        for (&n, e) in &state {
            if let XrefEntry::Free { generation: MAX_GENERATION, next } = e
                && n != 0
                && *next != 0
            {
                let entry = XrefEntry::Free { next: 0, generation: MAX_GENERATION };
                section.insert(n, entry);
            }
        }

        // Trailer: all previous entries except Prev, plus Prev, new Size and ID.
        let previous = self.file.trailer();
        let mut trailer = Dictionary::new();
        for (k, v) in previous.iter() {
            // Keep the Table 15 entries; drop stream, cross-reference stream
            // (Table 5, Table 17) and hybrid (Table 19) entries.
            if !matches!(
                k.as_bytes(),
                b"Prev"
                    | b"XRefStm"
                    | b"Type"
                    | b"W"
                    | b"Index"
                    | b"Length"
                    | b"Filter"
                    | b"DecodeParms"
                    | b"F"
                    | b"FFilter"
                    | b"FDecodeParms"
                    | b"DL"
                    | b"AuthCode"
            ) {
                trailer.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in self.trailer_entries.iter() {
            trailer.insert(k.clone(), v.clone());
        }
        let max = state.keys().next_back().copied().unwrap_or(0);
        let previous_size = self.file.size().unwrap_or(0);
        let size = previous_size.max(u64::from(max) + 1);
        trailer.set("Size", i64::try_from(size).unwrap_or(i64::MAX));
        trailer.set("Prev", i64::try_from(self.file.startxref()).unwrap_or(i64::MAX));
        let mut hasher = Md5::new();
        hasher.update(&out[appended_start..]);
        hasher.update(&self.id_entropy);
        let changing = PdfString::hex(hasher.finish().to_vec());
        let permanent = match previous.get_array("ID").and_then(<[Object]>::first) {
            Some(Object::String(s)) => s.clone(),
            // The key of older encrypted files depends on the identifier
            // (Algorithm 2 e), where a missing one counts as empty.
            _ if encryption.is_some() => PdfString::hex(Vec::new()),
            _ => changing.clone(),
        };
        trailer.set("ID", Object::Array(vec![permanent.into(), changing.into()]));
        let mut ending = Ending::standalone(encryption);
        ending.signature = signature.map(|(id, _)| id);
        match self.file.sections().first().map(|s| s.kind) {
            Some(SectionKind::Stream(_)) => {
                // A file that uses cross-reference streams is updated with
                // another cross-reference stream (Table 17 Prev).
                let number = u32::try_from(size).ok().or_else(|| max.checked_add(1));
                let number =
                    number.or_else(|| (1..max).rev().find(|n| !state.contains_key(n))).ok_or_else(no_number)?;
                let id = ObjectId { number, generation: 0 };
                finish_stream(&mut out, base, &mut section, trailer, id, &mut ending)?;
            }
            _ => finish(&mut out, base, &section, &trailer, &mut ending)?,
        }
        Ok((out, ending, gap))
    }
}
