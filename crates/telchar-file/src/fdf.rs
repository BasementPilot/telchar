//! The file structure of the forms data format (ISO 32000-2 12.7.8.2): a
//! header, indirect objects and a trailer, without cross-reference table.

use crate::header::{Version, find};
use std::collections::BTreeMap;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, IndirectObject, Object, ObjectId, Parser, Result,
    write_indirect_object, write_object,
};

/// Upper bound on chains of references.
const MAX_REFERENCE_CHAIN: usize = 32;

/// The objects of an FDF file.
#[derive(Debug, Clone, PartialEq)]
pub struct FdfFile {
    objects: BTreeMap<u32, IndirectBody>,
    trailer: Dictionary,
    version: Option<Version>,
    next: u32,
}

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, message)
}

impl Default for FdfFile {
    fn default() -> Self {
        // The object number 0 is not permitted (7.3.10).
        Self { objects: BTreeMap::new(), trailer: Dictionary::new(), version: None, next: 1 }
    }
}

impl FdfFile {
    /// A file without objects.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads all objects. Cross-reference tables are optional in FDF files
    /// and ignored. A missing trailer is replaced, if the catalog can be
    /// recognized by its entry `FDF`.
    pub fn parse(input: &[u8]) -> Result<Self> {
        let header = |message: &str| Error::new(ErrorKind::InvalidHeader, message);
        let base = find(input, b"%FDF-").ok_or_else(|| header("no '%FDF-' header found"))?;
        let version = input.get(base + 5..base + 8).ok_or_else(|| header("truncated header"))?;
        let mut file = Self { version: Some(Version::parse(version)?), ..Self::new() };
        let mut parser = Parser::at(input, base);
        loop {
            let start = parser.position();
            let Some(token) = parser.next_token()? else { break };
            if token.is_keyword(b"trailer") {
                let Object::Dictionary(trailer) = parser.parse_object()? else {
                    return Err(Error::at(ErrorKind::InvalidTrailer, start, "the trailer shall be a dictionary"));
                };
                file.trailer = trailer;
                // Nothing but startxref and %%EOF can follow (12.7.8.2.4).
                break;
            }
            if token.is_keyword(b"startxref") {
                break;
            }
            if token.is_keyword(b"xref") {
                while let Some(token) = parser.next_token()? {
                    if token.is_keyword(b"trailer") {
                        parser.set_position(token.start);
                        break;
                    }
                }
                continue;
            }
            parser.set_position(token.start);
            let object = parser.parse_indirect_object(&mut |_| {
                Err(Error::new(
                    ErrorKind::InvalidStream,
                    "the length of a stream shall not be an indirect object in FDF files (12.7.8.1)",
                ))
            })?;
            let id = object.id;
            if id.generation != 0 {
                return Err(bad(format!("object {id} shall have the generation 0 in FDF files (12.7.8.1)")));
            }
            if file.objects.insert(id.number, object.body).is_some() {
                return Err(bad(format!("the FDF file has two objects {id} (12.7.8.1)")));
            }
            file.next = file.next.max(id.number.saturating_add(1));
        }
        if file.trailer.contains_key("Encrypt") {
            return Err(Error::unsupported("7.6", "encrypted FDF files"));
        }
        let is_packed = |body: &IndirectBody| matches!(body, IndirectBody::Stream(s) if s.dict.has_type("ObjStm"));
        if file.objects.values().any(is_packed) {
            return Err(Error::unsupported("7.5.7", "object streams in FDF files"));
        }
        if !file.trailer.contains_key("Root") {
            let is_catalog = |body: &IndirectBody| matches!(body, IndirectBody::Object(Object::Dictionary(d)) if d.contains_key("FDF"));
            let mut catalogs = file.objects.iter().filter(|(_, body)| is_catalog(body)).map(|(&number, _)| number);
            let (Some(number), None) = (catalogs.next(), catalogs.next()) else {
                return Err(Error::new(ErrorKind::InvalidTrailer, "the FDF file has no Root (Table 244)"));
            };
            file.trailer.set("Root", ObjectId { number, generation: 0 });
        }
        Ok(file)
    }

    /// The version in the header; `None` for a new file.
    #[must_use]
    pub fn header_version(&self) -> Option<Version> {
        self.version
    }

    /// The trailer dictionary (Table 244).
    #[must_use]
    pub fn trailer(&self) -> &Dictionary {
        &self.trailer
    }

    /// Reserves an object number.
    pub fn reserve(&mut self) -> Result<ObjectId> {
        let id = ObjectId { number: self.next, generation: 0 };
        // `next` cannot grow beyond the greatest number.
        if self.objects.contains_key(&id.number) {
            return Err(Error::new(ErrorKind::InvalidObjectNumber, "no object number is left"));
        }
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorKind::InvalidObjectNumber, "no object number is left"))?;
        Ok(id)
    }

    /// Defines an object with a reserved number, or replaces it.
    pub fn set(&mut self, id: ObjectId, body: impl Into<IndirectBody>) {
        self.objects.insert(id.number, body.into());
    }

    /// Adds an object.
    pub fn add(&mut self, body: impl Into<IndirectBody>) -> Result<ObjectId> {
        let id = self.reserve()?;
        self.set(id, body);
        Ok(id)
    }

    /// An object, or `None` if it does not exist.
    #[must_use]
    pub fn get(&self, id: ObjectId) -> Option<&IndirectBody> {
        self.objects.get(&id.number).filter(|_| id.generation == 0)
    }

    /// All objects.
    pub fn iter(&self) -> impl Iterator<Item = (ObjectId, &IndirectBody)> {
        self.objects.iter().map(|(&number, body)| (ObjectId { number, generation: 0 }, body))
    }

    /// Follows references like [`PdfFile::resolve`](crate::PdfFile::resolve):
    /// missing objects are null, references to streams are returned.
    pub fn resolve(&self, object: &Object) -> Result<Object> {
        let mut current = object;
        for _ in 0..MAX_REFERENCE_CHAIN {
            let Object::Reference(id) = current else { return Ok(current.clone()) };
            current = match self.get(*id) {
                None => return Ok(Object::Null),
                Some(IndirectBody::Object(object)) => object,
                Some(IndirectBody::Stream(_)) => return Ok(current.clone()),
            };
        }
        Err(Error::new(ErrorKind::LimitExceeded, "reference chain too long or cyclic"))
    }

    /// Writes the file. It has no cross-reference table, so the trailer
    /// precedes the end-of-file marker, as 12.7.8.2.4 describes it.
    pub fn write(&self, root: ObjectId) -> Result<Vec<u8>> {
        if self.get(root).is_none() {
            return Err(Error::new(ErrorKind::InvalidTrailer, "the catalog of the FDF file is not defined"));
        }
        // The catalog has the version that counts (12.7.8.2.2).
        let mut out = b"%FDF-1.2\n%\xE2\xE3\xCF\xD3\n".to_vec();
        for (&number, body) in &self.objects {
            let id = ObjectId { number, generation: 0 };
            write_indirect_object(&mut out, &IndirectObject { id, body: body.clone() })?;
        }
        out.extend_from_slice(b"trailer\n");
        write_object(&mut out, &Dictionary::new().with("Root", root).into())?;
        out.extend_from_slice(b"\n%%EOF\n");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fails(objects: &str) -> Error {
        FdfFile::parse(format!("%FDF-1.2\n{objects}").as_bytes()).unwrap_err()
    }

    #[test]
    fn round_trip() {
        let mut file = FdfFile::new();
        let root = file.reserve().unwrap();
        let stream = telchar_syntax::Stream::new(Dictionary::new(), b"endobj trailer".to_vec());
        let data = file.add(stream).unwrap();
        file.set(root, Dictionary::new().with("FDF", Dictionary::new().with("V", data)));
        let bytes = file.write(root).unwrap();
        assert!(bytes.starts_with(b"%FDF-1.2\n") && bytes.ends_with(b">>\n%%EOF\n"));
        let read = FdfFile::parse(&bytes).unwrap();
        assert_eq!(read.objects.len(), 2);
        assert_eq!(read.trailer().get_reference("Root"), Some(root));
        assert_eq!(read.resolve(&data.into()).unwrap(), Object::Reference(data));
        assert_eq!(read.header_version(), Some(Version { major: 1, minor: 2 }));
        assert!(FdfFile::new().write(root).is_err());
    }

    #[test]
    fn files_of_other_writers() {
        // With a cross-reference table, and without a trailer.
        let table = b"%FDF-1.2\r1 0 obj<</FDF<<>>>>endobj\rxref\r0 2\r0000000000 65535 f \r0000000009 00000 n \rtrailer<</Root 1 0 R>>\rstartxref\r42\r%%EOF";
        assert!(FdfFile::parse(table).is_ok());
        let plain = FdfFile::parse(b"garbage%FDF-1.4\n3 0 obj<</FDF<<>>>>endobj").unwrap();
        assert_eq!(plain.trailer().get_reference("Root").unwrap().number, 3);
    }

    #[test]
    fn damaged_files() {
        assert_eq!(FdfFile::parse(b"%PDF-1.7\n").unwrap_err().kind, ErrorKind::InvalidHeader);
        assert_eq!(FdfFile::parse(b"%FDF-").unwrap_err().kind, ErrorKind::InvalidHeader);
        assert_eq!(fails("").kind, ErrorKind::InvalidTrailer);
        assert_eq!(fails("trailer 1").kind, ErrorKind::InvalidTrailer);
        assert_eq!(fails("1 0 obj<</FDF 1>>endobj 2 0 obj<</FDF 1>>endobj").kind, ErrorKind::InvalidTrailer);
        assert!(fails("1 1 obj 1 endobj").message.contains("generation 0"));
        assert!(fails("1 0 obj 1 endobj 1 0 obj 2 endobj").message.contains("two objects"));
        assert!(fails("1 0 obj<</Length 2 0 R>>stream\n\nendstream endobj").message.contains("indirect object"));
        assert!(fails("1 0 obj<</Length 0/Type/ObjStm>>stream\n\nendstream endobj").message.contains("object streams"));
        assert_eq!(fails("trailer<</Root 1 0 R/Encrypt 2 0 R>>").kind, ErrorKind::Unsupported("7.6"));
        assert_eq!(fails("xref 0 1").kind, ErrorKind::InvalidTrailer);
        let cyclic =
            FdfFile::parse(b"%FDF-1.2\n1 0 obj 2 0 R endobj 2 0 obj 1 0 R endobj trailer<</Root 1 0 R>>").unwrap();
        assert!(cyclic.resolve(&ObjectId { number: 1, generation: 0 }.into()).is_err());
    }

    #[test]
    fn default_is_an_empty_file() {
        let mut file = FdfFile::default();
        assert_eq!(file, FdfFile::new());
        let root = file.add(Dictionary::new().with("FDF", Dictionary::new())).unwrap();
        assert_eq!(root.number, 1);
        assert!(FdfFile::parse(&file.write(root).unwrap()).is_ok());
    }
}
