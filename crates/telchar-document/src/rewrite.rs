//! Copying an existing document to a new file without anything that is no
//! longer in use: earlier revisions, unused objects and deleted ones.

use crate::decode::{Objects, decode_with};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use telchar_file::{Encryption, FileWriter, PdfFile, TrailerInfo, Version, XrefMode};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Object, ObjectId, Result, Stream};

/// The objects of a file with changes.
pub(crate) struct Rewrite<'f, 'a> {
    pub(crate) file: &'f PdfFile<'a>,
    changed: BTreeMap<ObjectId, IndirectBody>,
    pub(crate) deleted: BTreeSet<ObjectId>,
    next: u32,
}

impl Objects for Rewrite<'_, '_> {
    fn follow(&self, object: &Object) -> Result<Object> {
        self.resolve(object)
    }

    fn body(&self, id: ObjectId) -> Result<Option<IndirectBody>> {
        self.get(id)
    }
}

impl<'f, 'a> Rewrite<'f, 'a> {
    pub(crate) fn new(file: &'f PdfFile<'a>) -> Self {
        let last = file.xref().keys().next_back().copied().unwrap_or(0);
        Self { file, changed: BTreeMap::new(), deleted: BTreeSet::new(), next: last.wrapping_add(1) }
    }

    pub(crate) fn add(&mut self, body: impl Into<IndirectBody>) -> ObjectId {
        // Damaged files can use the greatest number already.
        while self.file.xref().contains_key(&self.next) {
            self.next = self.next.wrapping_add(1);
        }
        let id = ObjectId { number: self.next, generation: 0 };
        self.next = self.next.wrapping_add(1);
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
        decode_with(self, stream)
    }

    /// The objects that can be reached, each with the keys that lead to it.
    /// The shortest way from the first root counts.
    pub(crate) fn reachable(&self, roots: &[(&str, ObjectId)]) -> Result<Vec<(ObjectId, String)>> {
        self.reachable_by(roots, &longer)
    }

    /// The same, where `longer` adds a key to those before it. In a long chain
    /// of objects, all keys need much memory.
    pub(crate) fn reachable_by(
        &self,
        roots: &[(&str, ObjectId)],
        longer: &dyn Fn(&str, &[u8]) -> String,
    ) -> Result<Vec<(ObjectId, String)>> {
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
                IndirectBody::Object(object) => named_references(object, &path, longer, &mut found),
                IndirectBody::Stream(stream) => {
                    for (key, object) in stream.dict.iter() {
                        named_references(object, &longer(&path, key.as_bytes()), longer, &mut found);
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

    /// The same objects in the same order, without the keys.
    pub(crate) fn reachable_ids(&self, roots: &[(&str, ObjectId)]) -> Result<Vec<ObjectId>> {
        let mut seen: BTreeSet<ObjectId> = BTreeSet::new();
        let mut queue: VecDeque<ObjectId> = roots.iter().map(|root| root.1).filter(|id| seen.insert(*id)).collect();
        let mut out = Vec::new();
        while let Some(id) = queue.pop_front() {
            let Some(body) = self.get(id)? else { continue };
            let mut visit = |other: ObjectId| {
                if !self.deleted.contains(&other) && seen.insert(other) {
                    queue.push_back(other);
                }
            };
            match &body {
                IndirectBody::Object(object) => each_reference(object, &mut visit),
                IndirectBody::Stream(stream) => stream.dict.iter().for_each(|(_, o)| each_reference(o, &mut visit)),
            }
            out.push(id);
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
        let objects = self.reachable_ids(&roots)?;
        let numbers: BTreeMap<ObjectId, ObjectId> = objects.iter().map(|id| (*id, writer.reserve())).collect();
        for id in &objects {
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

/// Longer paths lose their middle. Lists such as the outline can have tens of
/// thousands of items, each with a path that contains the one before.
const MAX_PATH: usize = 500;

pub(crate) fn longer(path: &str, key: &[u8]) -> String {
    let key = String::from_utf8_lossy(key);
    if path.is_empty() {
        return key.into_owned();
    }
    if path.len() <= MAX_PATH {
        return format!("{path}.{key}");
    }
    let start: String = path.chars().take(MAX_PATH / 8).collect();
    format!("{start}…{key}")
}

fn each_reference(object: &Object, visit: &mut dyn FnMut(ObjectId)) {
    match object {
        Object::Reference(id) => visit(*id),
        Object::Array(items) => items.iter().for_each(|o| each_reference(o, visit)),
        Object::Dictionary(dict) => dict.iter().for_each(|(_, o)| each_reference(o, visit)),
        _ => {}
    }
}

fn named_references(
    object: &Object,
    path: &str,
    longer: &dyn Fn(&str, &[u8]) -> String,
    out: &mut Vec<(ObjectId, String)>,
) {
    match object {
        Object::Reference(id) => out.push((*id, path.to_owned())),
        Object::Array(items) => items.iter().for_each(|o| named_references(o, path, longer, out)),
        Object::Dictionary(dict) => {
            dict.iter().for_each(|(key, o)| named_references(o, &longer(path, key.as_bytes()), longer, out));
        }
        _ => {}
    }
}

/// `None` for references to objects that are not there.
pub(crate) fn renumbered(object: &Object, numbers: &BTreeMap<ObjectId, ObjectId>) -> Option<Object> {
    Some(match object {
        Object::Reference(id) => Object::Reference(*numbers.get(id)?),
        Object::Array(items) => {
            Object::Array(items.iter().map(|o| renumbered(o, numbers).unwrap_or(Object::Null)).collect())
        }
        Object::Dictionary(dict) => renumbered_entries(dict, numbers).into(),
        other => other.clone(),
    })
}

pub(crate) fn renumbered_entries(dict: &Dictionary, numbers: &BTreeMap<ObjectId, ObjectId>) -> Dictionary {
    let mut out = Dictionary::new();
    for (key, value) in dict.iter() {
        if let Some(value) = renumbered(value, numbers) {
            out.insert(key.clone(), value);
        }
    }
    out
}
