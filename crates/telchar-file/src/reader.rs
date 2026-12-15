//! Reading a PDF file through its trailer and cross-reference table
//! (ISO 32000-2 7.5.4 to 7.5.6).

use crate::header::{Header, Version, parse_header, rfind};
use crate::xref::{XrefEntry, XrefSection, parse_xref_section};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Object, ObjectId, Parser, Result,
    chars::{is_eol, is_whitespace},
};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum number of `Prev` links followed (guards against cycles and abuse).
const MAX_SECTIONS: usize = 10_000;
/// Maximum length of a chain of objects consisting only of a reference.
const MAX_REFERENCE_CHAIN: usize = 64;

/// A cross-reference section together with its trailer, as found in the file.
#[derive(Debug, Clone)]
pub struct Section {
    /// Offset of the `xref` keyword, relative to the header.
    pub offset: u64,
    /// The section's entries.
    pub entries: XrefSection,
    /// The section's trailer dictionary.
    pub trailer: Dictionary,
}

/// A parsed PDF file. Objects are parsed lazily on access.
#[derive(Debug, Clone)]
pub struct PdfFile<'a> {
    input: &'a [u8],
    header: Header,
    startxref: u64,
    sections: Vec<Section>,
    xref: BTreeMap<u32, XrefEntry>,
}

impl<'a> PdfFile<'a> {
    /// Parses the header, `startxref`, and every cross-reference section and
    /// trailer reachable through `Prev`.
    pub fn parse(input: &'a [u8]) -> Result<Self> {
        let header = parse_header(input)?;
        let startxref = parse_startxref(input)?;
        let mut sections = Vec::new();
        let mut visited = BTreeSet::new();
        let mut next = Some(startxref);
        while let Some(offset) = next {
            if !visited.insert(offset) {
                return Err(Error::new(ErrorKind::InvalidTrailer, format!("Prev chain loops at offset {offset}")));
            }
            if sections.len() >= MAX_SECTIONS {
                return Err(Error::new(ErrorKind::LimitExceeded, "too many cross-reference sections"));
            }
            let section = read_section(input, header.base, offset)?;
            next = match section.trailer.get("Prev") {
                None => None,
                Some(Object::Integer(p)) => {
                    Some(u64::try_from(*p).map_err(|_| Error::new(ErrorKind::InvalidTrailer, "negative Prev offset"))?)
                }
                Some(_) => return Err(Error::new(ErrorKind::InvalidTrailer, "Prev shall be a direct integer")),
            };
            sections.push(section);
        }
        // The most recent copy of each object wins (7.5.6).
        let mut xref = BTreeMap::new();
        for section in &sections {
            for (&n, &e) in &section.entries {
                xref.entry(n).or_insert(e);
            }
        }
        let file = Self { input, header, startxref, sections, xref };
        file.reject_unsupported()?;
        Ok(file)
    }

    fn reject_unsupported(&self) -> Result<()> {
        let trailer = self.trailer();
        if trailer.contains_key("Encrypt") {
            return Err(Error::unsupported("7.6", "encrypted documents are not supported yet"));
        }
        if self.sections.iter().any(|s| s.trailer.contains_key("XRefStm")) {
            return Err(Error::unsupported(
                "7.5.8.4",
                "hybrid-reference files (XRefStm) are not supported yet; objects in compressed streams would be missing",
            ));
        }
        Ok(())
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
            _ => None,
        })
    }

    /// Reads the indirect object `id`. Returns `Ok(None)` if the object is
    /// free or undefined, which the specification treats as null (7.3.10).
    pub fn get(&self, id: ObjectId) -> Result<Option<IndirectBody>> {
        self.get_inner(id, true)
    }

    fn offset_of(&self, id: ObjectId) -> Option<usize> {
        // Objects numbered at or above Size are missing (Table 15).
        if self.size().is_some_and(|s| u64::from(id.number) >= s) {
            return None;
        }
        match self.xref.get(&id.number)? {
            XrefEntry::InUse { offset, generation } if *generation == id.generation => {
                usize::try_from(*offset).ok()?.checked_add(self.header.base)
            }
            _ => None,
        }
    }

    fn get_inner(&self, id: ObjectId, allow_stream_length_lookup: bool) -> Result<Option<IndirectBody>> {
        let Some(pos) = self.offset_of(id) else { return Ok(None) };
        if pos >= self.input.len() {
            return Err(Error::at(ErrorKind::InvalidXref, pos, format!("offset of object {id} is beyond the file")));
        }
        let mut parser = Parser::at(self.input, pos);
        let mut resolve = |length_id: ObjectId| -> Result<Option<i64>> {
            if !allow_stream_length_lookup {
                return Ok(None);
            }
            match self.get_inner(length_id, false)? {
                Some(IndirectBody::Object(Object::Integer(n))) => Ok(Some(n)),
                _ => Ok(None),
            }
        };
        let obj = parser.parse_indirect_object(&mut resolve)?;
        if obj.id != id {
            return Err(Error::at(
                ErrorKind::InvalidXref,
                pos,
                format!("cross-reference entry for {id} points at object {}", obj.id),
            ));
        }
        Ok(Some(obj.body))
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
fn read_section(input: &[u8], base: usize, offset: u64) -> Result<Section> {
    let pos = usize::try_from(offset)
        .ok()
        .and_then(|o| o.checked_add(base))
        .filter(|&p| p < input.len())
        .ok_or_else(|| Error::new(ErrorKind::InvalidTrailer, format!("xref offset {offset} is beyond the file")))?;
    if !input[pos..].starts_with(b"xref") {
        // A cross-reference stream starts with `n g obj` (7.5.8).
        if Parser::at(input, pos).parse_object_header().is_ok() {
            return Err(Error::unsupported("7.5.8", "cross-reference streams are not supported yet"));
        }
        return Err(Error::at(ErrorKind::InvalidXref, pos, "startxref/Prev does not point at 'xref'"));
    }
    let (entries, trailer_pos) = parse_xref_section(input, pos)?;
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
    Ok(Section { offset, entries, trailer })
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
