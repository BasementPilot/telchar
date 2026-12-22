//! Linearized files (Annex F): writing, recognizing and checking them.

use crate::header::{Version, write_header};
use crate::hints::{FileHint, Group, Hints, PageHint};
use crate::linearize::{Category, Objects, PageTree, Plan, Planner, push_down_attributes, renumber};
use crate::reader::{PdfFile, SectionKind};
use crate::security::{Nonces, Security};
use crate::writer::{Ending, OBJECTS_PER_STREAM, TrailerInfo, XrefMode, is_compressible, new_trailer, object_stream};
use crate::xref::{XrefEntry, XrefSection, write_xref_section, write_xref_stream_data};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use telchar_crypto::md5::Md5;
use telchar_filters::{DecodeLimits, decode_stream, flate_stream};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, IndirectObject, MAX_GENERATION, Object, ObjectId, Parser, Result,
    Stream, chars::is_whitespace, write_indirect_object,
};

/// The parameter dictionary lies within the first bytes (F.3.3).
const START: usize = 1024;

/// What to write.
pub(crate) struct Source<'a> {
    pub(crate) version: Version,
    pub(crate) mode: XrefMode,
    pub(crate) objects: Objects,
    pub(crate) trailer: TrailerInfo,
    pub(crate) encryption: Option<(Security, Nonces, Dictionary)>,
    pub(crate) id_entropy: &'a [u8],
    /// Whether to write an overflow hint stream.
    pub(crate) hint_overflow: bool,
}

fn id(number: u32) -> ObjectId {
    ObjectId { number, generation: 0 }
}

/// Serialized objects that are adjacent in the file.
#[derive(Default)]
struct Part {
    objects: Vec<(u32, Vec<u8>)>,
}

impl Part {
    fn len(&self) -> u64 {
        self.objects.iter().map(|(_, bytes)| bytes.len() as u64).sum()
    }
}

/// Turns objects into bytes: new numbers, encryption, serialization.
struct Encoder {
    numbers: BTreeMap<u32, u32>,
    objects: Objects,
    encryption: Option<(Security, Nonces)>,
}

impl Encoder {
    fn encode(&mut self, number: u32, body: IndirectBody) -> Result<(u32, Vec<u8>)> {
        let body = match &mut self.encryption {
            Some((security, nonces)) => security.encrypt_body(id(number), body, nonces)?,
            None => body,
        };
        encode(number, body)
    }

    /// The bytes of an object given by its old number.
    fn object(&mut self, old: u32) -> Result<(u32, Vec<u8>)> {
        let body = self.objects.remove(&old).unwrap_or(IndirectBody::Object(Object::Null));
        self.encode(self.numbers[&old], body)
    }

    fn part(&mut self, old: &[u32]) -> Result<Part> {
        Ok(Part { objects: old.iter().map(|&n| self.object(n)).collect::<Result<_>>()? })
    }
}

fn encode(number: u32, body: IndirectBody) -> Result<(u32, Vec<u8>)> {
    let mut out = Vec::new();
    write_indirect_object(&mut out, &IndirectObject { id: id(number), body })?;
    Ok((number, out))
}

/// A category of part 9 with the numbers of its object streams.
struct CategoryPart {
    category: Category,
    direct: Vec<u32>,
    packs: Vec<(u32, Vec<u32>)>,
}

/// The linearization parameter dictionary (Table F.1), always of the same
/// length.
#[derive(Default)]
struct Parameters {
    number: u32,
    length: u64,
    hints: (u64, u64),
    overflow: Option<(u64, u64)>,
    first_object: u32,
    first_end: u64,
    pages: usize,
    main_table: u64,
    first_page: usize,
}

impl Parameters {
    fn write(&self) -> Vec<u8> {
        let overflow = self.overflow.map(|(at, length)| format!(" {at:<10} {length:<10}")).unwrap_or_default();
        let first_page = if self.first_page == 0 { String::new() } else { format!("/P {}", self.first_page) };
        format!(
            "{} 0 obj\n<</Linearized 1/L {:<10}/H [{:<10} {:<10}{overflow}]/O {}/E {:<10}/N {}/T {:<10}{first_page}>>\nendobj\n",
            self.number,
            self.length,
            self.hints.0,
            self.hints.1,
            self.first_object,
            self.first_end,
            self.pages,
            self.main_table,
        )
        .into_bytes()
    }
}

/// The first-page cross-reference section (F.3.4). Its length does not
/// depend on the offsets.
struct FirstSection {
    mode: XrefMode,
    /// The number of the cross-reference stream.
    stream: u32,
    trailer: Dictionary,
}

impl FirstSection {
    fn write(&self, out: &mut Vec<u8>, entries: &XrefSection, main: u64, ending: &mut Ending) -> Result<()> {
        // The greatest offset decides how much space `Prev` needs.
        let padding = 10 - main.to_string().len().min(10);
        let mut trailer = self.trailer.clone().with("Prev", main as i64);
        if self.mode == XrefMode::Table {
            write_xref_section(out, entries)?;
            out.extend_from_slice(b"trailer\n");
            ending.write_trailer(out, &trailer)?;
        } else {
            let first = entries.keys().next().copied().unwrap_or(0);
            let mut data = Vec::with_capacity(5 * entries.len());
            for entry in entries.values() {
                let XrefEntry::InUse { offset, .. } = entry else { continue };
                data.push(1);
                data.extend_from_slice(&(*offset as u32).to_be_bytes());
            }
            trailer.set("Type", Object::name("XRef"));
            trailer.set("W", Object::Array(vec![1.into(), 4.into(), 0.into()]));
            trailer.set("Index", Object::Array(vec![first.into(), entries.len().into()]));
            trailer.set("Length", data.len());
            let _ = writeln!(out, "{} 0 obj", self.stream);
            ending.write_trailer(out, &trailer)?;
            out.extend_from_slice(b"\nstream\n");
            out.extend_from_slice(&data);
            out.extend_from_slice(b"\nendstream\nendobj");
        }
        out.resize(out.len() + padding, b'\n');
        out.extend_from_slice(b"\nstartxref\n0\n%%EOF\n");
        Ok(())
    }
}

/// Serializes a linearized file.
pub(crate) fn write(source: Source<'_>) -> Result<Vec<u8>> {
    let Source { version, mode, mut objects, trailer, encryption, id_entropy, hint_overflow } = source;
    let tree = push_down_attributes(&mut objects, trailer.root)?;
    let plan = Plan::new(&objects, trailer.root, trailer.info, &tree)?;

    // Object numbers (F.3.1): parts 7 to 9, and then the beginning of the
    // file. Compressed objects have no place of their own and come last.
    let mut numbers = BTreeMap::new();
    let mut next = 1u32;
    let mut number = |old: u32, next: &mut u32| {
        numbers.insert(old, *next);
        *next += 1;
    };
    for old in plan.pages.iter().skip(1).flat_map(|p| &p.objects).chain(&plan.shared) {
        number(*old, &mut next);
    }
    let mut categories = Vec::new();
    for (category, members) in &plan.other {
        // The table of the thumbnail images gives exact places.
        let exact = matches!(category, Category::Thumbnails | Category::SharedThumbnails);
        let (compressed, direct): (Vec<u32>, Vec<u32>) =
            members.iter().partition(|n| mode == XrefMode::ObjectStreams && !exact && is_compressible(&objects[n]));
        direct.iter().for_each(|&n| number(n, &mut next));
        let mut packs = Vec::new();
        for chunk in compressed.chunks(OBJECTS_PER_STREAM) {
            packs.push((next, chunk.to_vec()));
            next += 1;
        }
        categories.push(CategoryPart { category: *category, direct, packs });
    }
    let main_stream = next;
    if mode != XrefMode::Table {
        next += 1;
    }
    for old in categories.iter().flat_map(|c| &c.packs).flat_map(|(_, members)| members) {
        number(*old, &mut next);
    }
    let main_size = next;
    let first_stream = main_size + 1;
    next += if mode == XrefMode::Table { 1 } else { 2 };
    plan.document.iter().for_each(|&n| number(n, &mut next));
    let encrypt_number = next;
    if encryption.is_some() {
        next += 1;
    }
    plan.pages[0].objects.iter().for_each(|&n| number(n, &mut next));
    let hint_number = next;
    let overflow = hint_overflow && plan.has_document_tables();
    let size = next + 1 + u32::from(overflow);

    for body in objects.values_mut() {
        match body {
            IndirectBody::Object(o) => renumber(o, &numbers),
            IndirectBody::Stream(s) => s.dict.iter_mut().for_each(|(_, o)| renumber(o, &numbers)),
        }
    }

    // The contents of all parts.
    let mut encoder = Encoder { numbers, objects, encryption: None };
    let mut encrypt_object = None;
    if let Some((mut security, nonces, dictionary)) = encryption {
        security.metadata = security.metadata.and_then(|m| encoder.numbers.get(&m.number)).map(|&n| id(n));
        encrypt_object = Some(encode(encrypt_number, dictionary.into())?);
        encoder.encryption = Some((security, nonces));
    }
    let mut document = encoder.part(&plan.document)?;
    let encrypted = encrypt_object.is_some();
    document.objects.extend(encrypt_object);
    let pages = plan.pages.iter().map(|p| encoder.part(&p.objects)).collect::<Result<Vec<_>>>()?;
    let shared = encoder.part(&plan.shared)?;
    let mut other = Vec::with_capacity(categories.len());
    let mut compressed: XrefSection = BTreeMap::new();
    for part in &categories {
        let mut encoded = encoder.part(&part.direct)?;
        for (stream, members) in &part.packs {
            let members: Vec<(u32, IndirectBody)> =
                members.iter().filter_map(|old| Some((encoder.numbers[old], encoder.objects.remove(old)?))).collect();
            for (index, (number, _)) in members.iter().enumerate() {
                compressed.insert(*number, XrefEntry::Compressed { stream: *stream, index: index as u32 });
            }
            let members: Vec<(u32, &IndirectBody)> = members.iter().map(|(n, b)| (*n, b)).collect();
            let body = object_stream(&members)?;
            encoded.objects.push(encoder.encode(*stream, body.into())?);
        }
        other.push(encoded);
    }

    // The beginning of the file, with space for the offsets.
    let mut out = Vec::new();
    write_header(&mut out, version, true);
    let mut hasher = Md5::new();
    hasher.update(&out);
    for (_, bytes) in std::iter::once(&document).chain(&pages).chain([&shared]).chain(&other).flat_map(|p| &p.objects) {
        hasher.update(bytes);
    }
    hasher.update(id_entropy);
    let renumbered = |old: ObjectId| id(encoder.numbers[&old.number]);
    let info = TrailerInfo { root: renumbered(trailer.root), info: trailer.info.map(renumbered) };
    let mut dict = new_trailer(&info, hasher).with("Size", size);
    if encrypted {
        dict.set("Encrypt", id(encrypt_number));
    }
    let first = FirstSection { mode, stream: first_stream, trailer: dict };
    let mut parameters = Parameters {
        number: main_size,
        first_object: encoder.numbers[&plan.pages[0].objects[0]],
        pages: plan.page_count,
        first_page: plan.first_page,
        overflow: overflow.then_some((0, 0)),
        ..Parameters::default()
    };
    let parameters_at = out.len();
    out.extend(parameters.write());
    let first_at = out.len() as u64;
    let hint_encryption = encoder.encryption.take();
    let hint_identifiers = std::mem::take(&mut encoder.numbers);
    let (mut hint_encoder, ending_encryption) = match hint_encryption {
        Some((security, mut nonces)) => {
            let copy = (security.clone(), Nonces::new(nonces.fork()));
            (Encoder { encryption: Some((security, nonces)), ..Encoder::empty() }, Some(copy))
        }
        None => (Encoder::empty(), None),
    };
    let mut ending = Ending::standalone(ending_encryption);
    let placeholder: XrefSection =
        (main_size..size).map(|n| (n, XrefEntry::InUse { offset: 0, generation: 0 })).collect();
    let mut measure = out.clone();
    first.write(&mut measure, &placeholder, 0, &mut ending)?;
    let first_length = measure.len() as u64 - first_at;

    // Locations, as if there were no hint stream (F.4.1).
    let parts: Vec<&Part> = std::iter::once(&document).chain(&pages).chain([&shared]).chain(&other).collect();
    let mut at = first_at + first_length;
    let mut starts = Vec::with_capacity(parts.len());
    for part in &parts {
        starts.push(at);
        at += part.len();
    }
    // With ample space for the hint stream and the cross-reference table.
    let total: u64 = at * 2 + 64 * u64::from(size);
    if total > u64::from(u32::MAX) {
        return Err(Error::new(ErrorKind::LimitExceeded, "the file is too large to be linearized"));
    }
    let after_pages = 1 + pages.len();
    let hints = measure_hints(&Measured {
        plan: &plan,
        numbers: &hint_identifiers,
        pages: &pages,
        shared: (&shared, starts[after_pages]),
        first_location: starts[1],
        other: categories.iter().zip(&other).zip(&starts[after_pages + 1..]).map(|((c, p), &s)| (c, p, s)).collect(),
    });
    let (Stream { dict, mut data }, split) = hints.stream();
    let rest = if overflow { data.split_off(split) } else { Vec::new() };
    let (_, hint_object) = hint_encoder.encode(hint_number, flate_stream(dict, &data).into())?;
    let overflow_object = match overflow {
        true => hint_encoder.encode(hint_number + 1, flate_stream(Dictionary::new(), &rest).into())?.1,
        false => Vec::new(),
    };
    let hint_length = hint_object.len() as u64;
    let hint_at = starts[1];

    // The actual offsets.
    let mut first_entries = placeholder;
    let mut main_entries = compressed;
    main_entries.insert(0, XrefEntry::Free { next: 0, generation: MAX_GENERATION });
    let entry = |offset| XrefEntry::InUse { offset, generation: 0 };
    first_entries.insert(main_size, entry(parameters_at as u64));
    if mode != XrefMode::Table {
        first_entries.insert(first_stream, entry(first_at));
    }
    first_entries.insert(hint_number, entry(hint_at));
    for (index, (part, start)) in parts.iter().zip(&starts).enumerate() {
        let mut at = start + if index == 0 { 0 } else { hint_length };
        for (number, bytes) in &part.objects {
            let entries = if *number < main_size { &mut main_entries } else { &mut first_entries };
            entries.insert(*number, entry(at));
            at += bytes.len() as u64;
        }
    }
    let overflow_at = at + hint_length;
    if overflow {
        first_entries.insert(hint_number + 1, entry(overflow_at));
    }
    let main_at = overflow_at + overflow_object.len() as u64;
    first.write(&mut out, &first_entries, main_at, &mut ending)?;
    for (index, part) in parts.iter().enumerate() {
        if index == 1 {
            out.extend_from_slice(&hint_object);
        }
        part.objects.iter().for_each(|(_, bytes)| out.extend_from_slice(bytes));
    }
    out.extend_from_slice(&overflow_object);
    debug_assert_eq!(out.len() as u64, main_at);

    // Part 11.
    let trailer = Dictionary::new().with("Size", main_size);
    if mode == XrefMode::Table {
        parameters.main_table = main_at + format!("xref\n0 {main_size}").len() as u64;
        write_xref_section(&mut out, &main_entries)?;
        out.extend_from_slice(b"trailer\n");
        telchar_syntax::write_object(&mut out, &Object::Dictionary(trailer))?;
        out.push(b'\n');
    } else {
        parameters.main_table = main_at;
        main_entries.insert(main_stream, entry(main_at));
        let (data, widths, _) = write_xref_stream_data(&main_entries);
        let widths = widths.iter().map(|&w| Object::from(w)).collect();
        let dict = trailer.with("Type", Object::name("XRef")).with("W", Object::Array(widths));
        out.extend(encode(main_stream, flate_stream(dict, &data).into())?.1);
    }
    let _ = write!(out, "startxref\n{first_at}\n%%EOF\n");

    parameters.length = out.len() as u64;
    parameters.hints = (hint_at, hint_length);
    parameters.overflow = overflow.then_some((overflow_at, overflow_object.len() as u64));
    parameters.first_end = starts[2] + hint_length;
    let bytes = parameters.write();
    out[parameters_at..parameters_at + bytes.len()].copy_from_slice(&bytes);
    ending.seal(&mut out)?;
    Ok(out)
}

impl Encoder {
    fn empty() -> Self {
        Self { numbers: BTreeMap::new(), objects: BTreeMap::new(), encryption: None }
    }
}

/// The serialized parts and their locations, without the hint stream.
struct Measured<'a> {
    plan: &'a Plan,
    numbers: &'a BTreeMap<u32, u32>,
    pages: &'a [Part],
    shared: (&'a Part, u64),
    first_location: u64,
    other: Vec<(&'a CategoryPart, &'a Part, u64)>,
}

/// All lengths were checked to fit 32 bits.
fn measure_hints(m: &Measured<'_>) -> Hints {
    let lengths: Vec<u32> = m.pages[0].objects.iter().map(|(_, b)| b.len() as u32).collect();
    let mut identifiers: BTreeMap<u32, u32> = BTreeMap::new();
    let mut first_groups = Vec::new();
    let mut at = 0;
    for &count in &m.plan.first_groups {
        identifiers.insert(m.plan.pages[0].objects[at], first_groups.len() as u32);
        first_groups.push((count as u32, lengths[at..at + count].iter().sum()));
        at += count;
    }
    for (index, &object) in m.plan.shared.iter().enumerate() {
        identifiers.insert(object, (first_groups.len() + index) as u32);
    }
    let shared_groups: Vec<(u32, u32)> = m.shared.0.objects.iter().map(|(_, b)| (1, b.len() as u32)).collect();
    let pages = m.plan.pages.iter().zip(m.pages).map(|(plan, part)| {
        let length_of = |contents: bool| -> u32 {
            let start = plan.contents.first();
            let of_interest = plan.objects.iter().zip(&part.objects);
            if contents {
                of_interest.filter(|(n, _)| plan.contents.contains(n)).map(|(_, (_, b))| b.len() as u32).sum()
            } else {
                of_interest.take_while(|(n, _)| start.is_some_and(|s| s != *n)).map(|(_, (_, b))| b.len() as u32).sum()
            }
        };
        PageHint {
            objects: plan.objects.len() as u32,
            length: part.len() as u32,
            content_offset: length_of(false),
            content_length: length_of(true),
            shared: plan.shared.iter().map(|(n, position)| (identifiers[n], *position)).collect(),
        }
    });
    let mut hints = Hints {
        first_location: m.first_location as u32,
        pages: pages.collect(),
        first_groups,
        shared_groups,
        shared: match m.shared.0.objects.first() {
            Some((number, _)) => (*number, m.shared.1 as u32),
            None => (0, 0),
        },
        ..Hints::default()
    };
    if m.plan.first_outline > 0 {
        // After the page object.
        let objects = &m.plan.pages[0].objects;
        let group = Group {
            number: m.numbers[&objects[1]],
            location: hints.first_location + lengths[0],
            count: m.plan.first_outline as u32,
            length: lengths[1..=m.plan.first_outline].iter().sum(),
        };
        hints.categories.insert(Category::Outline, (group, Vec::new()));
    }
    for (category, part, location) in &m.other {
        let group = Group {
            number: part.objects[0].0,
            location: *location as u32,
            count: part.objects.len() as u32,
            length: part.len() as u32,
        };
        match category.category {
            Category::EmbeddedFiles => {
                hints.file_start = (group.number, group.location);
                let file = |(n, b): &(u32, Vec<u8>)| FileHint {
                    stream: *n,
                    objects: 1,
                    length: b.len() as u32,
                    shared: Vec::new(),
                };
                hints.files = part.objects.iter().map(file).collect();
            }
            Category::Thumbnails => {
                let mut objects = part.objects.iter().map(|(_, b)| b.len() as u32);
                let mut next = 0;
                let images = m.plan.thumbnails.iter().map(|&(page, count)| {
                    let gap = page - next;
                    next = page + 1;
                    (gap as u32, count as u32, objects.by_ref().take(count).sum())
                });
                let thumbnails = hints.thumbnails.get_or_insert_default();
                thumbnails.images = images.collect();
                thumbnails.start = (group.number, group.location);
            }
            Category::SharedThumbnails => hints.thumbnails.get_or_insert_default().shared = group,
            category => {
                hints.categories.insert(category, (group, Vec::new()));
            }
        }
    }
    for category in &m.plan.required {
        hints.categories.entry(*category).or_default();
    }
    for (category, (_, references)) in &mut hints.categories {
        let shared = m.plan.category_references.get(category).into_iter().flatten();
        *references = shared.map(|n| identifiers[n]).collect();
    }
    hints
}

/// The linearization parameter dictionary of a file (Table F.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linearization {
    /// The object number of the dictionary.
    pub number: u32,
    /// The length that the file had when it was linearized (`L`).
    pub length: u64,
    /// Offset and length of the primary hint stream (`H`).
    pub hints: (u64, u64),
    /// Offset and length of the overflow hint stream, if there is one.
    pub overflow_hints: Option<(u64, u64)>,
    /// The object number of the first page (`O`).
    pub first_page_object: u32,
    /// Where the first page ends (`E`).
    pub first_page_end: u64,
    /// The number of pages (`N`).
    pub pages: u64,
    /// The main cross-reference table or stream (`T`).
    pub main_table: u64,
    /// The index of the page at the beginning of the file (`P`).
    pub first_page: u64,
    /// Where the object of the dictionary ends.
    end: usize,
}

impl PdfFile<'_> {
    /// The linearization parameters, if the file starts with them. They are
    /// valid only if [`PdfFile::is_linearized`].
    #[must_use]
    pub fn linearization(&self) -> Option<Linearization> {
        let input = &self.input()[self.header().base..];
        let start = self.header().end - self.header().base;
        let mut parser = Parser::at(input, start);
        // Streams do not occur here.
        let object = parser.parse_indirect_object(&mut |_| Err(Error::new(ErrorKind::InvalidStream, ""))).ok()?;
        let dict = object.body.dictionary()?;
        dict.get("Linearized")?.as_number()?;
        let number = |o: Option<&Object>| o?.as_integer().and_then(|n| u64::try_from(n).ok());
        let hints = dict.get_array("H")?;
        Some(Linearization {
            number: object.id.number,
            length: number(dict.get("L"))?,
            hints: (number(hints.first())?, number(hints.get(1))?),
            overflow_hints: if hints.len() > 2 { Some((number(hints.get(2))?, number(hints.get(3))?)) } else { None },
            first_page_object: u32::try_from(number(dict.get("O"))?).ok()?,
            first_page_end: number(dict.get("E"))?,
            pages: number(dict.get("N"))?,
            main_table: number(dict.get("T"))?,
            first_page: if dict.contains_key("P") { number(dict.get("P"))? } else { 0 },
            end: parser.position(),
        })
    }

    /// Whether the file is linearized and was not updated since (F.3.3).
    #[must_use]
    pub fn is_linearized(&self) -> bool {
        self.linearization().is_some_and(|l| l.length == (self.input().len() - self.header().base) as u64)
    }
}

/// Checks the structure and the hint tables of a linearized file. Files
/// that were updated later are ordinary files (F.3.3).
pub(crate) fn check_linearization(file: &PdfFile<'_>, push: &mut impl FnMut(&'static str, String)) {
    if !file.is_linearized() {
        return;
    }
    let Some(parameters) = file.linearization() else { return };
    let input = &file.input()[file.header().base..];
    if parameters.end > START {
        push("F.3.3", "the linearization parameter dictionary shall be within the first 1024 bytes".into());
    }
    let [first, main] = file.sections() else {
        push("F.3.1", "a linearized file shall have two cross-reference sections".into());
        return;
    };

    // F.3.4 and F.3.12.
    let numbers: Vec<u32> = first.entries.keys().copied().collect();
    if numbers.windows(2).any(|w| w[1] != w[0] + 1) || first.entries.values().any(|e| !e.is_in_use()) {
        push("F.3.4", "the first-page section shall be one subsection without free entries".into());
    }
    if !numbers.contains(&parameters.number) {
        push("F.3.4", "the first-page section has no entry for the linearization parameter dictionary".into());
    }
    if main.trailer.contains_key("Prev") {
        push("F.3.1", "the main trailer shall not have a Prev entry".into());
    }
    let expected = match main.kind {
        SectionKind::Stream(_) => Some(main.offset),
        SectionKind::Table => first_entry(input, main.offset as usize).map(|p| p as u64),
    };
    // Any of adjacent white-space characters precedes the entry.
    let between =
        |a: u64, b: u64| input.get(a as usize..b as usize).is_some_and(|s| s.iter().all(|&c| is_whitespace(c)));
    if !expected.is_some_and(|e| e == parameters.main_table || between(parameters.main_table, e)) {
        push("F.3.3", "T is not the location of the main cross-reference table".into());
    }

    let mut checker = Checker { file, input, push };
    if let Err(e) = checker.pages(&parameters) {
        (checker.push)("F.4", format!("the hint tables cannot be checked: {}", e.message));
    }
}

/// The white space before the first entry of a cross-reference table.
fn first_entry(input: &[u8], table: usize) -> Option<usize> {
    let mut at = table + 4;
    let skip = |at: &mut usize, space: bool| {
        while input.get(*at).is_some_and(|&b| is_whitespace(b) == space) {
            *at += 1;
        }
    };
    for space in [true, false, true, false, true] {
        skip(&mut at, space);
    }
    at.checked_sub(1)
}

struct Checker<'c, 'f, 'a, P: FnMut(&'static str, String)> {
    file: &'c PdfFile<'f>,
    input: &'a [u8],
    push: &'c mut P,
}

impl<P: FnMut(&'static str, String)> Checker<'_, '_, '_, P> {
    fn report(&mut self, clause: &'static str, message: String) {
        (self.push)(clause, message);
    }

    /// Where an object that is not compressed starts.
    fn offset(&self, number: u32) -> Option<u64> {
        match self.file.xref().get(&number)? {
            XrefEntry::InUse { offset, .. } => Some(*offset),
            _ => None,
        }
    }

    /// Compares the objects from `first` on with the stated location and
    /// length. Returns whether they match.
    fn range(&self, first: u32, count: u32, location: u64, length: u64) -> bool {
        // The end is that of the last object: its `endobj`, and possibly
        // white space or the length of a stream after it.
        let next = u64::from(first) + u64::from(count);
        let after = location.saturating_add(length);
        let inside = |n: u64| {
            let offset = u32::try_from(n).ok().and_then(|n| self.offset(n));
            offset.is_some_and(|o| o >= location && o < after)
        };
        let Some(end) = self.input.get(..usize::try_from(after).unwrap_or(usize::MAX)) else { return false };
        let trimmed = end.len() - end.iter().rev().take_while(|b| is_whitespace(**b)).count();
        count > 0
            && self.offset(first) == Some(location)
            && (u64::from(first)..next).all(inside)
            && end[..trimmed].ends_with(b"endobj")
    }

    fn pages(&mut self, parameters: &Linearization) -> Result<()> {
        let file = self.file;
        let (hint_at, hint_length) = parameters.hints;
        let (dict, mut data) = self.hint_stream(parameters.hints)?;
        let hint_end = hint_at + hint_length;
        if let Some(place) = parameters.overflow_hints {
            // Both are treated as a single stream (F.3.6).
            data.extend(self.hint_stream(place)?.1);
        }
        // Locations in hint tables ignore the hint stream.
        let actual = |location: u64| if location >= hint_at { location + (hint_end - hint_at) } else { location };

        let root = file.root()?;
        let get = |id: ObjectId| file.resolve(&id.into()).ok();
        let tree = PageTree::read(file.get_dictionary(root)?.get_reference("Pages"), &get)?;
        if parameters.pages != tree.pages.len() as u64 {
            self.report("F.3.3", format!("N is {}, but there are {} pages", parameters.pages, tree.pages.len()));
            return Ok(());
        }
        let first_page = parameters.first_page as usize;
        if tree.pages.get(first_page).is_none_or(|p| p.number != parameters.first_page_object) {
            self.report("F.3.3", format!("O is not the object number of page {first_page}"));
            return Ok(());
        }
        let mut hints = Hints::read(&dict, &data, tree.pages.len())?;

        // Table F.4: where the objects of each page are.
        let mut order: Vec<usize> = (0..tree.pages.len()).filter(|&i| i != first_page).collect();
        order.insert(0, first_page);
        let mut own: Vec<BTreeSet<u32>> = Vec::with_capacity(order.len());
        let mut location = actual(u64::from(hints.first_location));
        let mut number = parameters.first_page_object;
        for (index, (&page, hint)) in order.iter().zip(&hints.pages).enumerate() {
            let correct =
                tree.pages[page].number == number && self.range(number, hint.objects, location, u64::from(hint.length));
            if !correct {
                self.report("F.4.2", format!("the hint table has a wrong location for page {page}"));
                return Ok(());
            }
            let end = location.saturating_add(u64::from(hint.length));
            if index == 0 && parameters.first_page_end != end && !self.blank(parameters.first_page_end, end) {
                self.report("F.3.3", "E is not the end of the first page".into());
            }
            // The last object can have the greatest number.
            own.push((number..=number + (hint.objects - 1)).collect());
            location = if index == 0 { self.offset(1).unwrap_or(0) } else { end };
            number = if index == 0 { 1 } else { number.saturating_add(hint.objects) };
        }

        // Tables F.5 and F.6: the shared objects, by identifier.
        let mut groups: Vec<BTreeSet<u32>> = Vec::new();
        let starts = [
            (parameters.first_page_object, actual(u64::from(hints.first_location)), &hints.first_groups),
            (hints.shared.0, actual(u64::from(hints.shared.1)), &hints.shared_groups),
        ];
        for (first, start, list) in starts {
            let (mut number, mut location) = (first, start);
            for &(count, length) in list {
                if !self.range(number, count, location, u64::from(length)) {
                    let message =
                        format!("the hint table has a wrong location for shared object group {}", groups.len());
                    self.report("F.4.3", message);
                    return Ok(());
                }
                groups.push((number..=number + (count - 1)).collect());
                number = number.saturating_add(count);
                location = location.saturating_add(u64::from(length));
            }
        }

        match hints.read_others(&dict, &data) {
            Ok(()) => self.document_tables(&hints, &tree, &actual, groups.len() as u32),
            Err(e) => self.report("F.4", format!("the hint tables cannot be checked: {}", e.message)),
        }

        // Every object that a page needs is listed (F.4.2).
        let mut objects = Objects::new();
        for id in file.object_ids() {
            let body = match file.stream_dictionary(id)? {
                Some(dict) => IndirectBody::Stream(Stream::new(dict, Vec::new())),
                None => match file.get_stored(id)? {
                    Some(body) => body,
                    None => continue,
                },
            };
            objects.insert(id.number, body);
        }
        let states_contents = hints.pages.iter().any(|p| p.content_offset != 0);
        // An object stream brings all its objects.
        let place = |n: &u32| match file.xref().get(n) {
            Some(XrefEntry::Compressed { stream, .. }) => *stream,
            _ => *n,
        };
        let planner = Planner::new(&objects, root, file.trailer().get_reference("Info"), &tree);
        for ((&page, hint), own) in order.iter().zip(&hints.pages).zip(&own) {
            let number = tree.pages[page].number;
            let first = planner.contents(number).into_iter().find(|n| own.contains(n));
            // Adobe's programs do not fill in the offsets; 0 is the place of
            // the page object itself.
            if let Some(first) = first.filter(|_| states_contents) {
                let location = self.offset(number).unwrap_or(0).saturating_add(u64::from(hint.content_offset));
                if !self.range(first, 1, location, u64::from(hint.content_length)) {
                    self.report(
                        "F.4.2",
                        format!("the hint table has a wrong location for the contents of page {page}"),
                    );
                }
            }
            let mut listed = own.clone();
            for (identifier, _) in &hint.shared {
                match groups.get(*identifier as usize) {
                    Some(group) => listed.extend(group),
                    None => {
                        self.report("F.4.2", format!("page {page} refers to missing shared object {identifier}"));
                    }
                }
            }
            // Adobe's programs do not list the streams with annotations, nor
            // the appearances that these refer to, and Annex F does not say
            // how to treat them.
            let needed = planner.page(number);
            let missing = needed.iter().find(|n| !listed.contains(&place(n)));
            if let Some(missing) =
                missing.filter(|_| needed.iter().all(|n| place(n) == *n || listed.contains(&place(n))))
            {
                self.report("F.4.2", format!("the hint table does not list object {missing}, which page {page} needs"));
            }
        }
        Ok(())
    }

    /// Dictionary and data of a hint stream.
    fn hint_stream(&mut self, (at, length): (u64, u64)) -> Result<(Dictionary, Vec<u8>)> {
        let end = at.checked_add(length).filter(|&e| e <= self.input.len() as u64);
        end.ok_or_else(|| Error::new(ErrorKind::OutOfRange, "H is outside of the file"))?;
        // The object number comes from the object itself.
        let header = parse_number(&self.input[at as usize..]);
        let hint_id = header.filter(|&n| self.offset(n) == Some(at)).map(id);
        let hint_id =
            hint_id.ok_or_else(|| Error::new(ErrorKind::InvalidXref, "H is not the location of an object"))?;
        let Some(IndirectBody::Stream(stream)) = self.file.get(hint_id)? else {
            return Err(Error::new(ErrorKind::InvalidStream, "H is not the location of a stream"));
        };
        if !self.file.sections()[0].entries.contains_key(&hint_id.number) {
            self.report("F.3.4", "the first-page section has no entry for the hint stream".into());
        }
        let data = decode_stream(&stream, &DecodeLimits::default())?;
        Ok((stream.dict, data))
    }

    /// Whether a group is where a table says. The place of compressed
    /// objects is only a range that contains them (F.4.1), which the
    /// cross-reference stream makes superfluous.
    fn is_group_at(&self, group: &Group, actual: &dyn Fn(u64) -> u64) -> bool {
        let numbers = group.number..group.number.saturating_add(group.count);
        let compressed = |(_, e): (&u32, &XrefEntry)| matches!(e, XrefEntry::Compressed { .. });
        group.count == 0
            || self.file.xref().range(numbers).any(compressed)
            || self.range(group.number, group.count, actual(u64::from(group.location)), u64::from(group.length))
    }

    /// The tables of F.4.4 to F.4.7.
    fn document_tables(&mut self, hints: &Hints, tree: &PageTree, actual: &dyn Fn(u64) -> u64, shared: u32) {
        for (category, (group, references)) in &hints.categories {
            let what = match category {
                Category::Outline => "outline",
                Category::Threads => "thread information",
                Category::Destinations => "named destinations",
                Category::Form => "interactive form",
                Category::Information => "information dictionary",
                Category::Structure => "logical structure",
                Category::PageLabels => "page labels",
                _ => "renditions",
            };
            let clause = if references.is_empty() { "F.4.5" } else { "F.4.6" };
            if !self.is_group_at(group, actual) {
                self.report(clause, format!("the hint table has a wrong location for the {what}"));
            }
            if let Some(missing) = references.iter().find(|&&r| r >= shared) {
                self.report(clause, format!("the hint table of the {what} refers to missing shared object {missing}"));
            }
        }
        if let Some(thumbnails) = &hints.thumbnails {
            let (mut number, mut location) = thumbnails.start;
            let mut page = 0usize;
            for &(gap, count, length) in &thumbnails.images {
                page = page.saturating_add(gap as usize);
                let image =
                    tree.pages.get(page).and_then(|p| self.file.get_dictionary(*p).ok()?.get_reference("Thumb"));
                let group = Group { number, location, count, length };
                if image.is_none_or(|i| i.number != number) || count == 0 || !self.is_group_at(&group, actual) {
                    self.report("F.4.4", format!("the hint table has a wrong thumbnail image for page {page}"));
                    break;
                }
                page += 1;
                number = number.saturating_add(count);
                location = location.saturating_add(length);
            }
            if !self.is_group_at(&thumbnails.shared, actual) {
                self.report("F.4.4", "the hint table has a wrong location for the shared thumbnail objects".into());
            }
        }
        let (mut number, mut location) = hints.file_start;
        for file in &hints.files {
            let group = Group { number, location, count: file.objects, length: file.length };
            let is_file = match self.file.stream_dictionary(id(file.stream)) {
                Ok(Some(dict)) => dict.get("Type").is_none() || dict.has_type("EmbeddedFile"),
                _ => false,
            };
            // Without objects of its own it shares them (Table F.12).
            let empty = file.objects == 0 && (file.length != 0 || file.shared.is_empty());
            let wrong = file.shared.iter().any(|&r| r >= shared);
            if !is_file || empty || wrong || !self.is_group_at(&group, actual) {
                self.report("F.4.7", format!("the hint table is wrong for the embedded file stream {}", file.stream));
                break;
            }
            number = number.saturating_add(file.objects);
            location = location.saturating_add(file.length);
        }
    }

    fn blank(&self, a: u64, b: u64) -> bool {
        let range = a.min(b) as usize..a.max(b) as usize;
        self.input.get(range).is_some_and(|s| s.iter().all(|&c| is_whitespace(c)))
    }
}

/// The object number at the start of an object.
fn parse_number(input: &[u8]) -> Option<u32> {
    let digits = input.iter().take_while(|b| b.is_ascii_digit()).count();
    std::str::from_utf8(&input[..digits]).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cross-reference streams can have offsets up to 2^64.
    #[test]
    fn locations_outside_of_the_file() {
        let bytes = b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\nxref\n0 2\n0000000000 65535 f \n0000000009 00000 n \n\
            trailer\n<</Size 2 /Root 1 0 R>>\nstartxref\n29\n%%EOF\n";
        let file = PdfFile::parse(bytes).unwrap();
        let checker = Checker { file: &file, input: bytes, push: &mut |_, _| {} };
        assert!(checker.range(1, 1, 9, 19));
        assert!(!checker.range(1, 1, u64::MAX, 19));
    }
}
