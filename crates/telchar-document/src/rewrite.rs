//! Copying an existing document to a new file without anything that is no
//! longer in use: earlier revisions, unused objects and deleted ones.

use crate::decode::decode_stream;
use telchar_file::{Encryption, FileWriter, PdfFile, TrailerInfo, Version, XrefMode};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Object, ObjectId, Result, Stream};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The objects of a file with changes.
pub(crate) struct Rewrite<'f, 'a> {
    pub(crate) file: &'f PdfFile<'a>,
    changed: BTreeMap<ObjectId, IndirectBody>,
    pub(crate) deleted: BTreeSet<ObjectId>,
    next: u32,
}

impl<'f, 'a> Rewrite<'f, 'a> {
    pub(crate) fn new(file: &'f PdfFile<'a>) -> Self {
        let last = file.xref().keys().next_back().copied().unwrap_or(0);
        Self { file, changed: BTreeMap::new(), deleted: BTreeSet::new(), next: last + 1 }
    }

    pub(crate) fn add(&mut self, body: impl Into<IndirectBody>) -> ObjectId {
        let id = ObjectId { number: self.next, generation: 0 };
        self.next += 1;
        self.changed.insert(id, body.into());
        id
    }

    pub(crate) fn set(&mut self, id: ObjectId, body: impl Into<IndirectBody>) {
        self.changed.insert(id, body.into());
    }

    pub(crate) fn get(&self, id: ObjectId) -> Result<Option<IndirectBody>> {
        match self.changed.get(&id) {
            _ if self.deleted.contains(&id) => Ok(None),
            Some(body) => Ok(Some(body.clone())),
            None => self.file.get(id),
        }
    }

    /// Follows references. Those to streams stay as they are.
    pub(crate) fn resolve(&self, object: &Object) -> Result<Object> {
        let mut current = object.clone();
        for _ in 0..64 {
            let Object::Reference(id) = current else { return Ok(current) };
            current = match self.get(id)? {
                None => Object::Null,
                Some(IndirectBody::Object(object)) => object,
                Some(IndirectBody::Stream(_)) => return Ok(current),
            };
        }
        Err(Error::new(ErrorKind::LimitExceeded, "reference chain too long or cyclic"))
    }

    pub(crate) fn entry(&self, dict: &Dictionary, key: &str) -> Result<Object> {
        dict.get(key).map_or(Ok(Object::Null), |o| self.resolve(o))
    }

    /// A dictionary, empty if there is none.
    pub(crate) fn dictionary(&self, dict: &Dictionary, key: &str) -> Result<Dictionary> {
        Ok(self.entry(dict, key)?.as_dictionary().cloned().unwrap_or_default())
    }

    /// The numbers of an array.
    pub(crate) fn numbers(&self, dict: &Dictionary, key: &str) -> Result<Option<Vec<f64>>> {
        let Object::Array(items) = self.entry(dict, key)? else { return Ok(None) };
        items.iter().map(|o| Ok(self.resolve(o)?.as_number())).collect()
    }

    /// A stream and its identifier.
    pub(crate) fn stream(&self, object: &Object) -> Result<Option<(ObjectId, Stream)>> {
        let Object::Reference(id) = self.resolve(object)? else { return Ok(None) };
        Ok(match self.get(id)? {
            Some(IndirectBody::Stream(stream)) => Some((id, stream)),
            _ => None,
        })
    }

    /// The decoded data of a stream, whose filters can be indirect objects.
    pub(crate) fn decode(&self, stream: &Stream) -> Result<Vec<u8>> {
        let mut direct = stream.clone();
        for key in ["Filter", "DecodeParms"] {
            match self.entry(&stream.dict, key)? {
                Object::Null => {
                    direct.dict.remove(key.as_bytes());
                }
                Object::Array(items) => {
                    let items = items.iter().map(|o| self.resolve(o)).collect::<Result<_>>()?;
                    direct.dict.set(key, Object::Array(items));
                }
                other => direct.dict.set(key, other),
            }
        }
        decode_stream(&direct)
    }

    /// The objects that can be reached, each with the keys that lead to it.
    /// The shortest way from the first root counts.
    pub(crate) fn reachable(&self, roots: &[(&str, ObjectId)]) -> Result<Vec<(ObjectId, String)>> {
        let mut seen: BTreeSet<ObjectId> = BTreeSet::new();
        let mut queue: VecDeque<(ObjectId, String)> = VecDeque::new();
        for (name, id) in roots {
            if seen.insert(*id) {
                queue.push_back((*id, (*name).to_owned()));
            }
        }
        let mut out = Vec::new();
        while let Some((id, path)) = queue.pop_front() {
            let Some(body) = self.get(id)? else { continue };
            let mut found = Vec::new();
            match &body {
                IndirectBody::Object(object) => named_references(object, &path, &mut found),
                IndirectBody::Stream(stream) => {
                    for (key, object) in stream.dict.iter() {
                        named_references(object, &longer(&path, key.as_bytes()), &mut found);
                    }
                }
            }
            for (other, path) in found {
                if !self.deleted.contains(&other) && seen.insert(other) {
                    queue.push_back((other, path));
                }
            }
            out.push((id, path));
        }
        Ok(out)
    }

    /// Writes everything that can be reached from the roots as a new file.
    pub(crate) fn write(
        &self,
        version: Version,
        mode: XrefMode,
        encryption: Option<Encryption>,
        root: ObjectId,
        info: Option<ObjectId>,
    ) -> Result<Vec<u8>> {
        let mut writer = FileWriter::new(version);
        writer.set_xref_mode(mode)?;
        if let Some(encryption) = encryption {
            writer.set_encryption(encryption)?;
        }
        let roots: Vec<(&str, ObjectId)> = std::iter::once(("", root)).chain(info.map(|id| ("", id))).collect();
        let objects = self.reachable(&roots)?;
        let numbers: BTreeMap<ObjectId, ObjectId> = objects.iter().map(|(id, _)| (*id, writer.reserve())).collect();
        for (id, _) in &objects {
            let body = match self.get(*id)? {
                None => continue,
                Some(IndirectBody::Object(object)) => renumbered(&object, &numbers).unwrap_or(Object::Null).into(),
                Some(IndirectBody::Stream(stream)) => {
                    IndirectBody::from(Stream { dict: renumbered_entries(&stream.dict, &numbers), ..stream })
                }
            };
            writer.set(numbers[id], body)?;
        }
        let lost = || Error::new(ErrorKind::InvalidTrailer, "the catalog is missing");
        let root = numbers.get(&root).copied().ok_or_else(lost)?;
        writer.write(&TrailerInfo { root, info: info.and_then(|id| numbers.get(&id).copied()) })
    }
}

pub(crate) fn longer(path: &str, key: &[u8]) -> String {
    let key = String::from_utf8_lossy(key);
    if path.is_empty() { key.into_owned() } else { format!("{path}.{key}") }
}

fn named_references(object: &Object, path: &str, out: &mut Vec<(ObjectId, String)>) {
    match object {
        Object::Reference(id) => out.push((*id, path.to_owned())),
        Object::Array(items) => items.iter().for_each(|o| named_references(o, path, out)),
        Object::Dictionary(dict) => {
            dict.iter().for_each(|(key, o)| named_references(o, &longer(path, key.as_bytes()), out));
        }
        _ => {}
    }
}

/// `None` for references to objects that are not there.
fn renumbered(object: &Object, numbers: &BTreeMap<ObjectId, ObjectId>) -> Option<Object> {
    Some(match object {
        Object::Reference(id) => Object::Reference(*numbers.get(id)?),
        Object::Array(items) => {
            Object::Array(items.iter().map(|o| renumbered(o, numbers).unwrap_or(Object::Null)).collect())
        }
        Object::Dictionary(dict) => renumbered_entries(dict, numbers).into(),
        other => other.clone(),
    })
}

fn renumbered_entries(dict: &Dictionary, numbers: &BTreeMap<ObjectId, ObjectId>) -> Dictionary {
    let mut out = Dictionary::new();
    for (key, value) in dict.iter() {
        if let Some(value) = renumbered(value, numbers) {
            out.insert(key.clone(), value);
        }
    }
    out
}
