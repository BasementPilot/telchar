//! Files whose cross-reference information (7.5.4 to 7.5.8) is damaged: the
//! objects are found by reading the whole file, and get a new one.
//!
//! Nothing here is part of opening a file, as a program should know that it
//! works with something that was put together again (ADR 0002).

use crate::header::{Version, parse_header, write_header};
use crate::reader::{PdfFile, Section, SectionKind};
use crate::security::Credential;
use crate::xref::{XrefEntry, XrefSection, write_xref_section, write_xref_stream_data};
use std::collections::{BTreeMap, BTreeSet};
use telchar_filters::{DecodeLimits, flate_stream};
use telchar_pki::envelope::Recipient;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, IndirectObject, MAX_GENERATION, Name, Object, ObjectId, Parser, Result,
    Stream, chars::is_whitespace, write_indirect_object, write_object,
};

/// The result of [`repair`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repaired {
    /// The file. The bytes of the damaged one are still there, with new
    /// cross-reference information behind them.
    pub pdf: Vec<u8>,
    /// What was wrong and what is lost, for a person to read. Empty if the
    /// file was not damaged; then `pdf` is the same as before.
    pub notes: Vec<String>,
}

/// Puts a file together again whose cross-reference information does not lead
/// to its objects: after a transfer that changed line ends, if the end is
/// missing, or if a program wrote wrong numbers.
///
/// The objects are searched in the bytes. If one is there several times, the
/// last one counts, as after an incremental update (7.5.6); objects that an
/// update deleted can appear again. Streams with a wrong `Length` get the
/// right one. A missing catalog is replaced by one that has only the pages.
///
/// The file stays encrypted as it was. A signature of it cannot be verified as
/// unchanged afterwards. The content of objects is not repaired. Fails if
/// there is no page tree.
///
/// ```
/// # use telchar_file::{PdfFile, repair};
/// let damaged = b"%PDF-1.4\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n\
///     2 0 obj\n<</Type /Pages /Kids [] /Count 0>>\nendobj\ntrailer\n<</Ro";
/// assert!(PdfFile::parse(damaged).is_err());
/// let repaired = repair(damaged, "")?;
/// assert!(PdfFile::parse(&repaired.pdf)?.root().is_ok());
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
pub fn repair(input: &[u8], password: &str) -> Result<Repaired> {
    Repair::new(input).run(&mut Key::Password(password))
}

/// Like [`repair`], for a file that is encrypted for the holders of
/// certificates (7.6.5).
pub fn repair_with_recipient(input: &[u8], recipient: &mut dyn Recipient) -> Result<Repaired> {
    Repair::new(input).run(&mut Key::Recipient(recipient))
}

enum Key<'k> {
    Password(&'k str),
    Recipient(&'k mut dyn Recipient),
}

impl Key<'_> {
    fn credential(&mut self) -> Credential<'_> {
        match self {
            Self::Password(password) => Credential::Password(password),
            Self::Recipient(recipient) => Credential::Recipient(&mut **recipient),
        }
    }
}

/// The begin of something that looks like an object: `n g obj`.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    at: usize,
    id: ObjectId,
    /// Behind the keyword.
    end: usize,
}

/// An object that was found.
#[derive(Debug)]
struct Found {
    at: usize,
    id: ObjectId,
    body: FoundBody,
}

#[derive(Debug)]
enum FoundBody {
    Object(Object),
    /// The dictionary and where the data are.
    Stream(Dictionary, std::ops::Range<usize>),
}

impl Found {
    fn dictionary(&self) -> Option<&Dictionary> {
        match &self.body {
            FoundBody::Object(object) => object.as_dictionary(),
            FoundBody::Stream(dict, _) => Some(dict),
        }
    }
}

struct Repair {
    /// The file, if necessary with a header.
    bytes: Vec<u8>,
    /// Where the header begins, from which offsets count.
    base: usize,
    notes: Vec<String>,
}

/// Names some of the numbers.
fn list(numbers: &[u32]) -> String {
    let first: Vec<String> = numbers.iter().take(10).map(u32::to_string).collect();
    let more = if numbers.len() > 10 { format!(" and {} more", numbers.len() - 10) } else { String::new() };
    format!("{}{more}", first.join(", "))
}

impl Repair {
    fn new(input: &[u8]) -> Self {
        Self { bytes: input.to_vec(), base: 0, notes: Vec::new() }
    }

    fn run(mut self, key: &mut Key<'_>) -> Result<Repaired> {
        let known = match PdfFile::parse_sections(&self.bytes, DecodeLimits::default()) {
            Ok(mut file) => {
                file.unlock(key.credential())?;
                let root = file.root().and_then(|id| file.get_dictionary(id));
                match root.and_then(|root| file.resolve(root.get("Pages").unwrap_or(&Object::Null))) {
                    Ok(Object::Dictionary(_)) => {
                        let (entries, lost) = readable(&file);
                        if lost.is_empty() {
                            return Ok(Repaired { pdf: self.bytes, notes: self.notes });
                        }
                        self.notes.push(format!("objects that cannot be read: {}", list(&lost)));
                        // The offsets that can be read count from there.
                        self.base = file.header().base;
                        Some((entries, lost, file.xref().clone(), file.trailer().clone()))
                    }
                    Ok(_) => {
                        self.notes.push("the cross-reference information does not lead to the pages".into());
                        None
                    }
                    Err(error) => {
                        self.notes.push(format!("the catalog or the page tree cannot be read: {error}"));
                        None
                    }
                }
            }
            Err(error) => {
                self.notes.push(format!("the cross-reference information cannot be read: {error}"));
                None
            }
        };
        if known.is_none() {
            self.find_header();
        }
        let mut candidates = candidates(&self.bytes);
        candidates.retain(|c| c.at >= self.base);
        let (found, mut trailers, broken) = self.scan(&candidates);
        let mut objects: BTreeMap<u32, Found> = BTreeMap::new();
        for object in found {
            objects.insert(object.id.number, object);
        }

        if let Some((mut entries, lost, before, trailer)) = known {
            // What can be read stays as it is.
            let lost: BTreeSet<u32> = lost.into_iter().collect();
            objects.retain(|number, _| lost.contains(number));
            self.place(objects, &mut entries)?;
            // An object stream can be there again.
            for &number in lost.iter().filter(|n| !entries.contains_key(n)).collect::<Vec<_>>() {
                if let Some(XrefEntry::Compressed { stream, index }) = before.get(&number)
                    && lost.contains(stream)
                    && entries.contains_key(stream)
                {
                    entries.insert(number, XrefEntry::Compressed { stream: *stream, index: *index });
                }
            }
            let draft = self.draft(&entries, &trailer)?;
            for number in readable(&open(&draft, key)?).1 {
                entries.remove(&number);
            }
            let missing: Vec<u32> = lost.iter().filter(|n| !entries.contains_key(n)).copied().collect();
            if !missing.is_empty() {
                self.notes.push(format!("objects that are lost: {}", list(&missing)));
            }
            keep_free(&mut entries, &missing);
            return self.finish(entries, &trailer);
        }

        let positions: BTreeMap<u32, usize> = objects.iter().map(|(&n, o)| (n, o.at)).collect();
        // Cross-reference streams contain what a trailer does.
        for object in objects.values() {
            if let FoundBody::Stream(dict, _) = &object.body
                && dict.has_type("XRef")
            {
                trailers.push((object.at, dict.clone()));
            }
        }
        trailers.sort_by_key(|t| t.0);
        objects.retain(|_, o| !o.dictionary().is_some_and(|d| d.has_type("XRef")));
        let of_type = |objects: &BTreeMap<u32, Found>, name: &str| -> Vec<ObjectId> {
            let mut all: Vec<&Found> =
                objects.values().filter(|o| o.dictionary().is_some_and(|d| d.has_type(name))).collect();
            all.sort_by_key(|o| o.at);
            all.iter().map(|o| o.id).collect()
        };
        let containers = of_type(&objects, "ObjStm");
        let mut catalogs = of_type(&objects, "Catalog");
        // A damaged node can look like a stream; it does not lead to pages.
        let mut trees: Vec<ObjectId> = objects
            .values()
            .filter(|o| !matches!(o.body, FoundBody::Stream(..)) && o.dictionary().is_some_and(is_tree))
            .map(|o| o.id)
            .collect();

        let mut trailer = Dictionary::new();
        for name in ["Info", "ID", "Encrypt", "Root"] {
            if let Some(value) = trailers.iter().rev().find_map(|(_, t)| t.get(name)) {
                trailer.insert(Name::from_static(name), value.clone());
            }
        }
        let mut entries = XrefSection::new();
        self.place(objects, &mut entries)?;

        // Only now the objects in object streams can be read.
        if !containers.is_empty() {
            let rough = self.draft(&entries, &trailer)?;
            let file = open(&rough, key)?;
            for container in containers {
                let at = positions.get(&container.number).copied().unwrap_or_default();
                let numbers = match file.objects_in_stream(container.number) {
                    Ok(numbers) => numbers,
                    Err(error) => {
                        self.notes.push(format!("the objects in the object stream {container} are lost: {error}"));
                        continue;
                    }
                };
                for (index, number) in (0u32..).zip(numbers) {
                    let is_newer = positions.get(&number).is_none_or(|&other| other < at);
                    if is_newer && number != 0 {
                        entries.insert(number, XrefEntry::Compressed { stream: container.number, index });
                    }
                }
            }
        }

        let rough = self.draft(&entries, &trailer)?;
        let file = open(&rough, key)?;
        let lost = readable(&file).1;
        if !lost.is_empty() {
            self.notes.push(format!("objects that are lost: {}", list(&lost)));
            lost.iter().for_each(|number| {
                entries.remove(number);
            });
        }
        keep_free(&mut entries, &[lost, broken].concat());
        let has_pages = |id: &ObjectId| {
            let root = file.get_dictionary(*id);
            let pages = root.and_then(|root| file.resolve(root.get("Pages").unwrap_or(&Object::Null)));
            matches!(pages, Ok(Object::Dictionary(_)))
        };
        let named = trailers.iter().rev().filter_map(|(_, t)| t.get_reference("Root")).find(has_pages);
        let root = if let Some(root) = named {
            root
        } else {
            for (&number, entry) in &entries {
                let id = ObjectId { number, generation: 0 };
                if matches!(entry, XrefEntry::Compressed { .. })
                    && let Ok(dict) = file.get_dictionary(id)
                {
                    if dict.has_type("Catalog") {
                        catalogs.push(id);
                    } else if is_tree(&dict) {
                        trees.push(id);
                    }
                }
            }
            if let Some(root) = catalogs.into_iter().rev().find(has_pages) {
                self.notes.push(format!("the trailer is damaged; the catalog is object {root}"));
                root
            } else {
                let none = || Error::new(ErrorKind::InvalidDocument, "the file has no page tree");
                let pages = trees.pop().ok_or_else(none)?;
                self.notes.push("the catalog is lost; the new one has only the pages".into());
                let number = entries.keys().next_back().map_or(1, |n| n.saturating_add(1));
                let catalog = Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages);
                let id = ObjectId { number, generation: 0 };
                let offset = self.append(&IndirectObject { id, body: catalog.into() })?;
                entries.insert(number, XrefEntry::InUse { offset, generation: 0 });
                id
            }
        };
        trailer.insert(Name::from_static("Root"), root);
        if trailer.get_reference("Info").is_some_and(|id| file.get_dictionary(id).is_err()) {
            self.notes.push("the document information is lost".into());
            trailer.remove(b"Info");
        }
        self.finish(entries, &trailer)
    }

    /// Offsets count from the header, which has to be before all objects.
    fn find_header(&mut self) {
        let first = candidates(&self.bytes).first().map_or(usize::MAX, |c| c.at);
        match parse_header(&self.bytes) {
            Ok(header) if header.base < first => self.base = header.base,
            _ => {
                self.notes.push("the header is missing or damaged".into());
                let mut bytes = Vec::with_capacity(self.bytes.len() + 16);
                write_header(&mut bytes, Version::PDF_1_7, true);
                bytes.append(&mut self.bytes);
                self.bytes = bytes;
                self.base = 0;
            }
        }
    }

    /// The objects and trailers in the order of the file. Each byte is read
    /// only a few times, whatever the file contains.
    /// Also the numbers of objects that cannot be read.
    fn scan(&mut self, candidates: &[Candidate]) -> (Vec<Found>, Vec<(usize, Dictionary)>, Vec<u32>) {
        let input = &self.bytes[..];
        let ends = (positions(input, b"endstream"), positions(input, b"endobj"));
        let integers: BTreeMap<ObjectId, i64> = candidates.iter().filter_map(|c| integer_at(input, c)).collect();
        let (mut found, mut broken) = (Vec::new(), Vec::new());
        // Where objects are. What looks like a trailer there is none.
        let mut areas: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while let Some(&candidate) = candidates.get(i) {
            let parsed = [1, 8].iter().find_map(|more| {
                let limit = candidates.get(i + more).map_or(input.len(), |next| next.at);
                read_object(input, limit, candidate, candidates.get(i + 1), &ends, &integers)
            });
            i += 1;
            match parsed {
                Some((body, end)) => {
                    found.push(Found { at: candidate.at, id: candidate.id, body });
                    areas.push((candidate.at, end));
                    while candidates.get(i).is_some_and(|next| next.at < end) {
                        i += 1;
                    }
                }
                None => broken.push(candidate.id.number),
            }
        }
        if !broken.is_empty() {
            self.notes.push(format!("damaged objects: {}", list(&broken)));
        }

        let keywords = positions(input, b"trailer");
        let mut trailers = Vec::new();
        for (n, &at) in keywords.iter().enumerate() {
            let area = areas.partition_point(|a| a.0 <= at).checked_sub(1).map(|i| areas[i]);
            if area.is_some_and(|(_, end)| at < end) {
                continue;
            }
            let next = candidates.get(candidates.partition_point(|c| c.at <= at)).map_or(input.len(), |c| c.at);
            let limit = keywords.get(n + 1).map_or(next, |&k| k.min(next));
            if let Ok(Object::Dictionary(dict)) = Parser::at(&input[..limit], at + 7).parse_object() {
                trailers.push((at, dict));
            }
        }
        (found, trailers, broken)
    }

    /// The entries of objects: where they are, or of a better copy at the end.
    fn place(&mut self, objects: BTreeMap<u32, Found>, entries: &mut XrefSection) -> Result<()> {
        let integers: BTreeMap<ObjectId, i64> = objects
            .values()
            .filter_map(|o| match o.body {
                FoundBody::Object(Object::Integer(value)) => Some((o.id, value)),
                _ => None,
            })
            .collect();
        let mut written = Vec::new();
        for (number, object) in objects {
            let read = Parser::at(&self.bytes, object.at)
                .parse_indirect_object(&mut |length| Ok(integers.get(&length).copied()))
                .is_ok_and(|read| read.id == object.id);
            let offset = if read {
                (object.at - self.base) as u64
            } else {
                written.push(number);
                let body = match object.body {
                    FoundBody::Object(object) => IndirectBody::Object(object),
                    FoundBody::Stream(mut dict, data) => {
                        let data = self.bytes.get(data).unwrap_or_default().to_vec();
                        dict.insert(Name::from_static("Length"), i64::try_from(data.len()).unwrap_or(i64::MAX));
                        IndirectBody::Stream(Stream::new(dict, data))
                    }
                };
                // The strings and data are still encrypted if the file is.
                self.append(&IndirectObject { id: object.id, body })?
            };
            entries.insert(number, XrefEntry::InUse { offset, generation: object.id.generation });
        }
        if !written.is_empty() {
            self.notes.push(format!("objects that were written anew, with the right length: {}", list(&written)));
        }
        Ok(())
    }

    /// Writes an object at the end and returns its offset.
    fn append(&mut self, object: &IndirectObject) -> Result<u64> {
        if !matches!(self.bytes.last(), Some(b'\r' | b'\n')) {
            self.bytes.push(b'\n');
        }
        let offset = (self.bytes.len() - self.base) as u64;
        write_indirect_object(&mut self.bytes, object)?;
        Ok(offset)
    }

    /// The file with the entries that are known so far.
    fn draft(&self, entries: &XrefSection, trailer: &Dictionary) -> Result<Vec<u8>> {
        let draft = Self { bytes: self.bytes.clone(), base: self.base, notes: Vec::new() };
        Ok(draft.finish(entries.clone(), trailer)?.pdf)
    }

    /// Writes the cross-reference information.
    fn finish(mut self, mut entries: XrefSection, from: &Dictionary) -> Result<Repaired> {
        let last = entries.keys().next_back().copied().unwrap_or(0);
        let in_stream = entries.values().any(|e| matches!(e, XrefEntry::Compressed { .. } | XrefEntry::Null { .. }));
        // That of the new cross-reference stream.
        let number = last.checked_add(1).or_else(|| (1..last).rev().find(|n| !entries.contains_key(n)));
        let number = number.ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "too many objects"))?;
        // Numbers without an object are free (7.5.4), unless a wrong number
        // makes them too many.
        entries.remove(&0);
        let mut free = Vec::new();
        if u64::from(last) <= entries.len() as u64 * 16 + 10_000 {
            entries.retain(|_, e| !matches!(e, XrefEntry::Free { .. }));
            free = (1..=last).filter(|n| !entries.contains_key(n)).collect();
        }
        for (i, &n) in std::iter::once(&0).chain(&free).enumerate() {
            let next = free.get(i).copied().map_or(0, u64::from);
            let generation = if n == 0 { MAX_GENERATION } else { 1 };
            entries.insert(n, XrefEntry::Free { next, generation });
        }

        let mut trailer = Dictionary::new().with("Size", i64::from(last.max(if in_stream { number } else { 0 })) + 1);
        for name in ["Root", "Info", "ID", "Encrypt"] {
            if let Some(value) = from.get(name) {
                trailer.insert(Name::from_static(name), value.clone());
            }
        }
        if !matches!(self.bytes.last(), Some(b'\r' | b'\n')) {
            self.bytes.push(b'\n');
        }
        let start = self.bytes.len() - self.base;
        if in_stream {
            entries.insert(number, XrefEntry::InUse { offset: start as u64, generation: 0 });
            let (data, widths, index) = write_xref_stream_data(&entries);
            let mut dict = Dictionary::new().with("Type", Object::name("XRef"));
            for (name, value) in trailer.iter() {
                dict.insert(name.clone(), value.clone());
            }
            let number_of = |value: usize| Object::Integer(i64::try_from(value).unwrap_or(i64::MAX));
            dict.insert(Name::from_static("W"), Object::Array(widths.map(number_of).to_vec()));
            let index = index.iter().flat_map(|&(first, count)| [i64::from(first), i64::from(count)]);
            dict.insert(Name::from_static("Index"), Object::Array(index.map(Object::Integer).collect()));
            let id = ObjectId { number, generation: 0 };
            let body = IndirectBody::Stream(flate_stream(dict, &data));
            write_indirect_object(&mut self.bytes, &IndirectObject { id, body })?;
        } else {
            write_xref_section(&mut self.bytes, &entries)?;
            self.bytes.extend_from_slice(b"trailer\n");
            write_object(&mut self.bytes, &Object::Dictionary(trailer))?;
            self.bytes.push(b'\n');
        }
        self.bytes.extend_from_slice(format!("startxref\n{start}\n%%EOF\n").as_bytes());
        Ok(Repaired { pdf: self.bytes, notes: self.notes })
    }
}

fn open<'a>(bytes: &'a [u8], key: &mut Key<'_>) -> Result<PdfFile<'a>> {
    let mut file = PdfFile::parse_sections(bytes, DecodeLimits::default())?;
    file.unlock(key.credential())?;
    Ok(file)
}

/// Marks the numbers of lost objects as free. Otherwise a new object could get
/// one of them, and what refers to the lost object would lead to it.
fn keep_free(entries: &mut XrefSection, lost: &[u32]) {
    // A number can be damaged, too; a very large one would make the file odd.
    let greatest = entries.keys().next_back().copied().unwrap_or(0).saturating_add(10_000).min(u32::MAX - 1);
    for &number in lost.iter().filter(|&&n| n <= greatest) {
        entries.entry(number).or_insert(XrefEntry::Free { next: 0, generation: MAX_GENERATION });
    }
}

/// Whether this is the root of a page tree.
fn is_tree(dict: &Dictionary) -> bool {
    dict.has_type("Pages") && !dict.contains_key("Parent")
}

/// The entries that lead to an object, and the numbers of the others.
fn readable(file: &PdfFile<'_>) -> (XrefSection, Vec<u32>) {
    let mut entries = file.xref().clone();
    let mut lost = Vec::new();
    for id in file.object_ids() {
        if let Err(error) = file.get(id)
            && !matches!(error.kind, ErrorKind::InvalidPassword | ErrorKind::InvalidEncryption)
        {
            entries.remove(&id.number);
            lost.push(id.number);
        }
    }
    // The old cross-reference streams are of no use any more. Their numbers
    // are not reliable: if the offsets are too large by one byte, that of
    // `31 0 obj` leads to `1 0 obj`.
    let is_stream = |s: &&Section| matches!(s.kind, SectionKind::Stream(_));
    let streams: BTreeSet<u64> = file.sections().iter().filter(is_stream).map(|s| s.offset).collect();
    entries.retain(|_, e| !matches!(e, XrefEntry::InUse { offset, .. } if streams.contains(offset)));
    (entries, lost)
}

/// Where the word is.
fn positions(input: &[u8], word: &[u8]) -> Vec<usize> {
    let Some(&first) = word.first() else { return Vec::new() };
    let at = input.iter().enumerate().filter(|&(_, &b)| b == first).map(|(i, _)| i);
    at.filter(|&i| input[i..].starts_with(word)).collect()
}

/// Everything that looks like the begin of an object.
fn candidates(input: &[u8]) -> Vec<Candidate> {
    positions(input, b"obj").into_iter().filter_map(|at| candidate(input, at)).collect()
}

/// Reads the numbers before the keyword `obj` backwards.
fn candidate(input: &[u8], keyword: usize) -> Option<Candidate> {
    let before = |end: usize, most: usize, is: fn(u8) -> bool| {
        let length = input[..end].iter().rev().take(most).take_while(|&&b| is(b)).count();
        (length > 0).then(|| end - length)
    };
    let digit = |b: u8| b.is_ascii_digit();
    let space = before(keyword, 16, is_whitespace)?;
    let generation = before(space, 5, digit)?;
    let space = before(generation, 16, is_whitespace)?;
    let at = before(space, 10, digit)?;
    if at.checked_sub(1).is_some_and(|i| matches!(input[i], b'0'..=b'9' | b'.' | b'-' | b'+')) {
        return None;
    }
    let id = Parser::at(&input[..keyword + 3], at).parse_object_header().ok()?;
    Some(Candidate { at, id, end: keyword + 3 })
}

/// The value of an object that is only an integer, such as a `Length`.
fn integer_at(input: &[u8], candidate: &Candidate) -> Option<(ObjectId, i64)> {
    let limit = input.len().min(candidate.end + 64);
    match Parser::at(&input[..limit], candidate.end).parse_object() {
        Ok(Object::Integer(value)) => Some((candidate.id, value)),
        _ => None,
    }
}

/// Reads an object that ends before `limit` unless it is a stream. Returns
/// also where it ends.
fn read_object(
    input: &[u8],
    limit: usize,
    candidate: Candidate,
    next: Option<&Candidate>,
    (stream_ends, object_ends): &(Vec<usize>, Vec<usize>),
    integers: &BTreeMap<ObjectId, i64>,
) -> Option<(FoundBody, usize)> {
    let mut parser = Parser::at(&input[..limit], candidate.end);
    let object = parser.parse_object().ok()?;
    let end = parser.position();
    let keyword = match parser.next_token() {
        Ok(Some(token)) if token.is_keyword(b"endobj") => return Some((FoundBody::Object(object), token.end)),
        Ok(Some(token)) if token.is_keyword(b"stream") => token.end,
        _ => return Some((FoundBody::Object(object), end)),
    };
    let Object::Dictionary(dict) = object else { return Some((FoundBody::Object(object), end)) };
    let start = match input.get(keyword..).unwrap_or_default() {
        [b'\r', b'\n', ..] => keyword + 2,
        [b'\r' | b'\n', ..] => keyword + 1,
        _ => keyword,
    };
    let length = match dict.get("Length") {
        Some(Object::Integer(length)) => Some(*length),
        Some(Object::Reference(id)) => integers.get(id).copied(),
        _ => None,
    };
    let stated = length.and_then(|n| start.checked_add(usize::try_from(n).ok()?)).filter(|&end| {
        let rest = input.get(end..).unwrap_or_default();
        let rest = rest.strip_prefix(b"\r").unwrap_or(rest);
        rest.strip_prefix(b"\n").unwrap_or(rest).starts_with(b"endstream")
    });
    if let Some(end) = stated {
        return Some((FoundBody::Stream(dict, start..end), end));
    }
    let after = |all: &[usize]| all.get(all.partition_point(|&at| at < start)).copied();
    let (mut end, object_end) = (after(stream_ends), after(object_ends));
    // Without an end, the data would reach into the next object.
    if let (Some(at), Some(next)) = (object_end, next)
        && at < next.at
        && end.is_none_or(|end| end > next.at)
    {
        end = Some(at);
    }
    let mut end = end.or(object_end)?;
    let after = end;
    if end > start && input[end - 1] == b'\n' {
        end -= 1;
    }
    if end > start && input[end - 1] == b'\r' {
        end -= 1;
    }
    Some((FoundBody::Stream(dict, start..end), after))
}
