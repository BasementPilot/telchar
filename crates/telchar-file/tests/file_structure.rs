#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Integration tests for ISO 32000-2 7.5 (file structure).

use telchar_file::{
    FileWriter, IncrementalUpdate, PdfFile, TrailerInfo, Version, XrefEntry, check_file, parse_startxref,
};
use telchar_syntax::{Dictionary, ErrorKind, Name, Object, ObjectId, PdfString, Stream};

fn id(n: u32, g: u16) -> ObjectId {
    ObjectId { number: n, generation: g }
}

fn annot(text: &str) -> Dictionary {
    Dictionary::new()
        .with("Type", Object::name("Annot"))
        .with("Subtype", Object::name("Text"))
        .with("Rect", Object::Array(vec![44.into(), 616.into(), 162.into(), 735.into()]))
        .with("Contents", PdfString::literal(text.as_bytes().to_vec()))
}

/// The object layout of Annex H.2 "Minimal PDF file".
fn minimal_file() -> Vec<u8> {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let catalog = w.reserve(); // 1
    let outlines = w.reserve(); // 2
    let pages = w.reserve(); // 3
    let page = w.reserve(); // 4
    let contents = w.reserve(); // 5
    w.set(
        catalog,
        Dictionary::new().with("Type", Object::name("Catalog")).with("Outlines", outlines).with("Pages", pages),
    )
    .unwrap();
    w.set(outlines, Dictionary::new().with("Type", Object::name("Outlines")).with("Count", 0)).unwrap();
    w.set(
        pages,
        Dictionary::new()
            .with("Type", Object::name("Pages"))
            .with("Kids", Object::Array(vec![page.into()]))
            .with("Count", 1),
    )
    .unwrap();
    w.set(
        page,
        Dictionary::new()
            .with("Type", Object::name("Page"))
            .with("Parent", pages)
            .with("MediaBox", Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]))
            .with("Contents", contents)
            .with("Resources", Dictionary::new()),
    )
    .unwrap();
    w.set(contents, Stream::new(Dictionary::new(), Vec::new())).unwrap();
    w.add(Object::Array(vec![Object::name("PDF")])); // 6
    w.write(&TrailerInfo { root: catalog, info: None }).unwrap()
}

#[test]
fn new_file_round_trip_and_conformance() {
    let bytes = minimal_file();
    assert!(bytes.starts_with(b"%PDF-2.0\n%\xE2\xE3\xCF\xD3\n"));
    assert!(bytes.ends_with(b"%%EOF\n"));
    let file = PdfFile::parse(&bytes).unwrap();
    assert_eq!(file.header_version(), Version::PDF_2_0);
    assert_eq!(file.root().unwrap(), id(1, 0));
    assert_eq!(file.size(), Some(7));
    assert_eq!(file.object_ids().count(), 6);
    assert_eq!(check_file(&file), vec![]);
    let page = file.get_dictionary(id(4, 0)).unwrap();
    assert!(page.has_type("Page"));
    let contents = file.get(id(5, 0)).unwrap().unwrap();
    assert_eq!(contents.as_stream().unwrap().data, b"");
    // ID: two equal 16-byte strings (14.4).
    let ids = file.trailer().get_array("ID").unwrap();
    assert_eq!(ids[0], ids[1]);
    // Undefined objects are null (7.3.10).
    assert_eq!(file.get(id(99, 0)).unwrap(), None);
    assert_eq!(file.get(id(4, 1)).unwrap(), None);
    assert_eq!(file.resolve(&Object::Reference(id(99, 0))).unwrap(), Object::Null);
}

#[test]
fn output_is_deterministic() {
    assert_eq!(minimal_file(), minimal_file());
}

#[test]
fn id_entropy_changes_identifier() {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let root = w.add(Dictionary::new().with("Type", Object::name("Catalog")));
    let a = w.write(&TrailerInfo { root, info: None }).unwrap();
    w.set_id_entropy(b"2026-12-15T10:00:00Z /tmp/x.pdf".to_vec());
    let b = w.write(&TrailerInfo { root, info: None }).unwrap();
    assert_ne!(a, b);
}

#[test]
fn writer_errors() {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let r = w.reserve();
    let err = w.write(&TrailerInfo { root: r, info: None }).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidTrailer);
    let root = w.add(Dictionary::new());
    assert_eq!(w.write(&TrailerInfo { root, info: None }).unwrap_err().kind, ErrorKind::InvalidObjectNumber);
    assert!(w.set(id(1, 1), Dictionary::new()).is_err());
    assert!(w.set(id(50, 0), Dictionary::new()).is_err());
}

fn section_entries(bytes: &[u8]) -> Vec<(u32, XrefEntry)> {
    let file = PdfFile::parse(bytes).unwrap();
    file.sections()[0].entries.iter().map(|(&n, &e)| (n, e)).collect()
}

/// Reproduces the four stages of Annex H.7.
#[test]
fn annex_h7_updating_example() {
    let original = minimal_file();

    // Stage 1: add four text annotations; page 4 0 gains Annots 7 0 R.
    let file = PdfFile::parse(&original).unwrap();
    let mut u = IncrementalUpdate::new(&file);
    let array = u.allocate();
    assert_eq!(array, id(7, 0));
    let a: Vec<ObjectId> = (1..=4).map(|i| u.add(annot(&format!("Text #{i}")))).collect();
    assert_eq!(a, vec![id(8, 0), id(9, 0), id(10, 0), id(11, 0)]);
    u.set(array, Object::Array(a.iter().map(|&i| i.into()).collect())).unwrap();
    let mut page = file.get_dictionary(id(4, 0)).unwrap();
    page.set("Annots", array);
    u.set(id(4, 0), page).unwrap();
    let stage1 = u.write().unwrap();
    assert!(stage1.starts_with(&original), "original bytes stay intact");
    let f1 = PdfFile::parse(&stage1).unwrap();
    assert_eq!(f1.sections().len(), 2);
    assert_eq!(f1.size(), Some(12));
    assert_eq!(f1.trailer().get_integer("Prev"), Some(file.startxref() as i64));
    assert_eq!(check_file(&f1), vec![]);
    let keys: Vec<u32> = section_entries(&stage1).iter().map(|e| e.0).collect();
    assert_eq!(keys, vec![0, 4, 7, 8, 9, 10, 11]);
    // ID: first element permanent, second changes (14.4).
    let id0 = file.trailer().get_array("ID").unwrap().to_vec();
    let id1 = f1.trailer().get_array("ID").unwrap().to_vec();
    assert_eq!(id0[0], id1[0]);
    assert_ne!(id0[1], id1[1]);

    // Stage 2: modify annotation 10 0; only entries 0 and 10 are written.
    let mut u = IncrementalUpdate::new(&f1);
    u.set(id(10, 0), annot(" Modified Text #3 ")).unwrap();
    let stage2 = u.write().unwrap();
    let f2 = PdfFile::parse(&stage2).unwrap();
    assert_eq!(section_entries(&stage2).iter().map(|e| e.0).collect::<Vec<_>>(), vec![0, 10]);
    let modified = f2.get_dictionary(id(10, 0)).unwrap();
    assert_eq!(modified.get("Contents"), Some(&Object::String(PdfString::literal(b" Modified Text #3 ".to_vec()))));
    assert_eq!(check_file(&f2), vec![]);

    // Stage 3: delete annotations 8 0 and 9 0 and rewrite the Annots array.
    let mut u = IncrementalUpdate::new(&f2);
    u.delete(id(8, 0)).unwrap();
    u.delete(id(9, 0)).unwrap();
    u.set(id(7, 0), Object::Array(vec![id(10, 0).into(), id(11, 0).into()])).unwrap();
    let stage3 = u.write().unwrap();
    let f3 = PdfFile::parse(&stage3).unwrap();
    let entries = section_entries(&stage3);
    assert_eq!(entries[0], (0, XrefEntry::Free { next: 8, generation: 65535 }));
    assert_eq!(entries[1].0, 7);
    assert_eq!(entries[2], (8, XrefEntry::Free { next: 9, generation: 1 }));
    assert_eq!(entries[3], (9, XrefEntry::Free { next: 0, generation: 1 }));
    assert_eq!(f3.get(id(8, 0)).unwrap(), None, "deleted objects read as null");
    assert_eq!(check_file(&f3), vec![]);

    // Stage 4: three new annotations reuse 8 1 and 9 1, then 12 0.
    let mut u = IncrementalUpdate::new(&f3);
    let n: Vec<ObjectId> = (1..=3).map(|i| u.add(annot(&format!("New Text #{i}")))).collect();
    assert_eq!(n, vec![id(8, 1), id(9, 1), id(12, 0)]);
    let mut kids = vec![Object::from(id(10, 0)), id(11, 0).into()];
    kids.extend(n.iter().map(|&i| Object::from(i)));
    u.set(id(7, 0), Object::Array(kids)).unwrap();
    let stage4 = u.write().unwrap();
    let f4 = PdfFile::parse(&stage4).unwrap();
    let entries = section_entries(&stage4);
    assert_eq!(entries[0], (0, XrefEntry::Free { next: 0, generation: 65535 }), "no free entries remain");
    assert_eq!(entries.iter().map(|e| e.0).collect::<Vec<_>>(), vec![0, 7, 8, 9, 12]);
    assert_eq!(f4.size(), Some(13));
    assert_eq!(f4.sections().len(), 5);
    assert!(f4.get_dictionary(id(8, 1)).unwrap().has_type("Annot"));
    assert_eq!(f4.get(id(8, 0)).unwrap(), None);
    assert_eq!(check_file(&f4), vec![]);
}

#[test]
fn update_errors() {
    let bytes = minimal_file();
    let file = PdfFile::parse(&bytes).unwrap();
    let mut u = IncrementalUpdate::new(&file);
    assert!(u.set(id(42, 0), Dictionary::new()).is_err());
    assert!(u.delete(id(42, 0)).is_err());
    assert!(u.set_trailer_entry("Prev", 1).is_err());
    let _ = u.allocate();
    assert_eq!(u.write().unwrap_err().kind, ErrorKind::InvalidObjectNumber);
}

#[test]
fn leading_bytes_before_header() {
    // 7.5.2 NOTE 1: offsets are computed from the PERCENT SIGN.
    let mut bytes = b"\xEF\xBB\xBFgarbage\n".to_vec();
    bytes.extend_from_slice(&minimal_file());
    let file = PdfFile::parse(&bytes).unwrap();
    assert_eq!(file.header().base, 11);
    assert!(file.get_dictionary(id(3, 0)).unwrap().has_type("Pages"));
    // And updates keep using header-relative offsets.
    let mut u = IncrementalUpdate::new(&file);
    u.set(id(2, 0), Dictionary::new().with("Type", Object::name("Outlines")).with("Count", 0)).unwrap();
    let updated = u.write().unwrap();
    let f = PdfFile::parse(&updated).unwrap();
    assert!(f.get_dictionary(id(2, 0)).unwrap().has_type("Outlines"));
}

#[test]
fn startxref_parsing() {
    assert_eq!(parse_startxref(b"startxref\n123\n%%EOF").unwrap(), 123);
    assert_eq!(parse_startxref(b"startxref\r\n123\r\n%%EOF\r\n").unwrap(), 123);
    for bad in [
        &b"startxref\n123\n%%EOF garbage"[..],
        b"startxref 123\n%%EOF",
        b"startxref\nabc\n%%EOF",
        b"123\n%%EOF",
        b"startxref\n1\n2\n%%EOF",
    ] {
        assert_eq!(
            parse_startxref(bad).unwrap_err().kind,
            ErrorKind::InvalidTrailer,
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
}

fn replace(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let pos = bytes.windows(from.len()).position(|w| w == from).expect("pattern");
    let mut out = bytes[..pos].to_vec();
    out.extend_from_slice(to);
    out.extend_from_slice(&bytes[pos + from.len()..]);
    out
}

#[test]
fn undefined_encryption_dictionary() {
    let bytes = minimal_file();
    let encrypted = replace(
        &bytes,
        b"trailer
<<",
        b"trailer
<</Encrypt 9 0 R ",
    );
    // The startxref offset is unchanged because the edit is after the xref keyword.
    assert_eq!(PdfFile::parse(&encrypted).unwrap_err().kind, ErrorKind::InvalidDocument);
}

#[test]
fn startxref_must_point_at_xref_or_xref_stream() {
    let bytes = minimal_file();
    let file = PdfFile::parse(&bytes).unwrap();
    let XrefEntry::InUse { offset, .. } = file.xref()[&1] else { panic!("in use") };
    let tail = format!(
        "startxref
{}
%%EOF
",
        file.startxref()
    );
    // Object 1 is a dictionary, not a cross-reference stream.
    let wrong = replace(
        &bytes,
        tail.as_bytes(),
        format!(
            "startxref
{offset}
%%EOF
"
        )
        .as_bytes(),
    );
    assert_eq!(PdfFile::parse(&wrong).unwrap_err().kind, ErrorKind::InvalidXref);
    // XRefStm pointing at an ordinary object.
    let hybrid = replace(
        &bytes,
        b"trailer
<<",
        format!(
            "trailer
<</XRefStm {offset} "
        )
        .as_bytes(),
    );
    assert_eq!(PdfFile::parse(&hybrid).unwrap_err().kind, ErrorKind::InvalidXref);
}

#[test]
fn corrupt_files() {
    let bytes = minimal_file();
    let file = PdfFile::parse(&bytes).unwrap();
    let tail = format!("startxref\n{}\n%%EOF\n", file.startxref());
    // startxref beyond the file.
    let beyond = replace(&bytes, tail.as_bytes(), b"startxref\n999999\n%%EOF\n");
    assert_eq!(PdfFile::parse(&beyond).unwrap_err().kind, ErrorKind::InvalidTrailer);
    // startxref pointing at garbage.
    let garbage = replace(&bytes, tail.as_bytes(), b"startxref\n2\n%%EOF\n");
    assert_eq!(PdfFile::parse(&garbage).unwrap_err().kind, ErrorKind::InvalidXref);
    // Prev pointing at itself.
    let looped = replace(&bytes, b"trailer\n<<", format!("trailer\n<</Prev {} ", file.startxref()).as_bytes());
    assert_eq!(PdfFile::parse(&looped).unwrap_err().kind, ErrorKind::InvalidTrailer);
    // An xref entry pointing at the wrong object.
    let wrong = replace(&bytes, b"2 0 obj", b"9 0 obj");
    let f = PdfFile::parse(&wrong).unwrap();
    assert_eq!(f.get(id(2, 0)).unwrap_err().kind, ErrorKind::InvalidXref);
    // Missing %%EOF.
    assert_eq!(PdfFile::parse(&bytes[..bytes.len() - 6]).unwrap_err().kind, ErrorKind::InvalidTrailer);
    // No header.
    assert_eq!(PdfFile::parse(b"hello").unwrap_err().kind, ErrorKind::InvalidHeader);
}

#[test]
fn conformance_diagnostics() {
    let bytes = minimal_file();
    // Remove the ID: required in PDF 2.0.
    let file = PdfFile::parse(&bytes).unwrap();
    let ids = telchar_syntax::to_vec(&Object::Array(file.trailer().get_array("ID").unwrap().to_vec())).unwrap();
    let mut needle = b"/ID ".to_vec();
    needle.extend_from_slice(&ids);
    let no_id = replace(&bytes, &needle, b"");
    let f = PdfFile::parse(&no_id).unwrap();
    let d = check_file(&f);
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].clause, "7.5.5");
    // Wrong Size.
    let bad_size = replace(&bytes, b"/Size 7", b"/Size 8");
    let f = PdfFile::parse(&bad_size).unwrap();
    assert!(check_file(&f).iter().any(|d| d.message.contains("Size is 8")));
    // Entry 0 with wrong generation.
    let bad0 = replace(&bytes, b"0000000000 65535 f", b"0000000000 00000 f");
    let f = PdfFile::parse(&bad0).unwrap();
    assert!(check_file(&f).iter().any(|d| d.clause == "7.5.4"));
}

/// Builds a file from raw object definitions, computing offsets.
fn raw_file(header: &[u8], objects: &[&str], trailer_extra: &str) -> Vec<u8> {
    let mut out = header.to_vec();
    let mut offsets = Vec::new();
    for o in objects {
        offsets.push(out.len());
        out.extend_from_slice(o.as_bytes());
        out.push(b'\n');
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {} /Root 1 0 R {trailer_extra}>>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1)
            .as_bytes(),
    );
    out
}

#[test]
fn indirect_stream_length_is_resolved() {
    // 7.3.10 Example 3: the Length is an indirect object following the stream.
    let bytes = raw_file(
        b"%PDF-1.7\n",
        &[
            "1 0 obj <</Type /Catalog>> endobj",
            "2 0 obj <</Length 3 0 R>>\nstream\nBT ET\nendstream\nendobj",
            "3 0 obj 5 endobj",
        ],
        "",
    );
    let file = PdfFile::parse(&bytes).unwrap();
    let s = file.get(id(2, 0)).unwrap().unwrap();
    assert_eq!(s.as_stream().unwrap().data, b"BT ET");
    assert_eq!(check_file(&file), vec![], "PDF 1.7 does not require ID");
}

#[test]
fn binary_comment_diagnostic() {
    let objects = ["1 0 obj <</Type /Catalog /X (\u{e9})>> endobj"];
    let without = raw_file(
        b"%PDF-2.0\n",
        &objects,
        "/ID [<00112233445566778899AABBCCDDEEFF> <00112233445566778899AABBCCDDEEFF>]",
    );
    let d = check_file(&PdfFile::parse(&without).unwrap());
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].clause, "7.5.2");
    let with = raw_file(
        b"%PDF-2.0\n%\x80\x81\x82\x83\n",
        &objects,
        "/ID [<00112233445566778899AABBCCDDEEFF> <00112233445566778899AABBCCDDEEFF>]",
    );
    assert_eq!(check_file(&PdfFile::parse(&with).unwrap()), vec![]);
}

#[test]
fn short_id_diagnostic() {
    let bytes = raw_file(b"%PDF-2.0\n", &["1 0 obj <</Type /Catalog>> endobj"], "/ID [<00> <00>]");
    let d = check_file(&PdfFile::parse(&bytes).unwrap());
    assert!(d.iter().any(|d| d.clause == "14.4"), "{d:?}");
}

#[test]
fn objects_at_or_above_size_are_missing() {
    let mut bytes = raw_file(b"%PDF-1.7\n", &["1 0 obj <</Type /Catalog>> endobj", "2 0 obj 42 endobj"], "");
    let pos = bytes.windows(7).position(|w| w == b"/Size 3").unwrap();
    bytes[pos + 6] = b'2';
    let file = PdfFile::parse(&bytes).unwrap();
    assert_eq!(file.get(id(2, 0)).unwrap(), None);
    assert_eq!(file.object_ids().count(), 1);
}

#[test]
fn files_in_memory() {
    let mut writer = FileWriter::new(Version { major: 2, minor: 0 });
    let stream = writer.add(Stream::new(Dictionary::new(), b"data".to_vec()));
    let (first, second) = (writer.reserve(), writer.reserve());
    let mut added = writer.addition();
    let root = added.add(Dictionary::new().with("Type", Object::name("Catalog")));
    let seven = || Object::from(7);
    added.set(first, seven()).unwrap();
    assert!(added.set(id(99, 0), seven()).is_err() && added.set(id(0, 0), seven()).is_err());
    assert!(added.write(&TrailerInfo { root, info: None }).is_err());
    let file = PdfFile::from_writers(&writer, added.clone(), root).unwrap();
    assert_eq!(file.header_version(), Version { major: 2, minor: 0 });
    assert_eq!(file.trailer().get("Root").and_then(Object::as_reference), Some(root));
    let Some(telchar_syntax::IndirectBody::Stream(found)) = file.get(stream).unwrap() else { panic!() };
    assert_eq!(found.data, b"data");
    assert_eq!(file.get(first).unwrap(), Some(seven().into()));
    assert!(file.get(second).unwrap().is_none() && file.get(id(99, 0)).unwrap().is_none());
    assert_eq!(PdfFile::from_writers(&writer, added, second).unwrap_err().kind, ErrorKind::InvalidTrailer);
}

#[test]
fn keys_of_objects() {
    let mut writer = FileWriter::new(Version { major: 2, minor: 0 });
    let (one, two) = (writer.add(Object::from(1)), writer.reserve());
    let keys = |writer: &FileWriter| {
        let mut added = writer.addition();
        let root = added.add(Dictionary::new());
        let file = PdfFile::from_writers(writer, added, root).unwrap();
        assert!(file.object_key(root).is_none());
        (file.object_key(one), file.object_key(two))
    };
    let first = keys(&writer);
    assert!(first.0.is_some() && first.1.is_none());
    // Further objects change nothing, but values for those that others can
    // refer to do.
    writer.add(Object::from(5));
    assert_eq!(keys(&writer), first);
    writer.set(two, Object::from(2)).unwrap();
    let second = keys(&writer);
    assert!(second.0.is_some() && second.0 != first.0);
    assert!(second.1.is_some() && second.1 != second.0);
    assert_ne!(keys(&writer.clone()), second);
    writer.set(two, Object::from(3)).unwrap();
    assert_ne!(keys(&writer), second);
    let third = keys(&writer);
    writer.get_mut(one).unwrap();
    assert_ne!(keys(&writer).1, third.1);
    let bytes = minimal_file();
    let (a, b) = (PdfFile::parse(&bytes).unwrap(), PdfFile::parse(&bytes).unwrap());
    assert_eq!(a.object_key(one), a.object_key(one));
    assert_ne!(a.object_key(one), b.object_key(one));
    // Another generation of the number is another object, which does not exist.
    assert!(a.object_key(one).is_some());
    assert!(a.object_key(id(one.number, 17)).is_none() && a.object_key(id(99, 0)).is_none());
}

#[test]
fn updates_find_new_numbers_quickly() {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let root = w.add(Dictionary::new().with("Type", Object::name("Catalog")));
    for n in 0..200_000 {
        w.add(Object::Integer(n));
    }
    let bytes = w.write(&TrailerInfo { root, info: None }).unwrap();
    let file = PdfFile::parse(&bytes).unwrap();
    let start = std::time::Instant::now();
    let mut update = IncrementalUpdate::new(&file);
    let numbers: Vec<u32> = (0..50_000).map(|n| update.add(Object::Integer(n)).number).collect();
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    assert!(numbers.iter().copied().eq(200_002..250_002));
}

/// A file with one object and this `Size`.
fn with_size(size: u64) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog>>\nendobj\n".to_vec();
    let start = out.len();
    out.extend_from_slice(
        format!(
            "xref\n0 2\n0000000000 65535 f \n0000000009 00000 n \ntrailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n"
        )
        .as_bytes(),
    );
    out
}

#[test]
fn updates_after_the_greatest_number() {
    let bytes = with_size(u64::from(u32::MAX));
    let file = PdfFile::parse(&bytes).unwrap();
    let mut update = IncrementalUpdate::new(&file);
    let last = update.add(Object::Integer(1));
    assert_eq!(last.number, u32::MAX);
    let updated = update.write().unwrap();
    assert_eq!(PdfFile::parse(&updated).unwrap().get(last).unwrap(), Some(Object::Integer(1).into()));
    // Another object must not replace the last one.
    let other = update.add(Object::Integer(2));
    let updated = update.write().unwrap();
    let file = PdfFile::parse(&updated).unwrap();
    for (id, value) in [(last, 1), (other, 2)] {
        assert_eq!(file.get(id).unwrap(), Some(Object::Integer(value).into()));
    }
    assert!(file.root().is_ok_and(|root| root != other));
}

#[test]
fn files_in_memory_cannot_be_updated() {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let root = w.add(Dictionary::new().with("Type", Object::name("Catalog")));
    let file = PdfFile::from_writers(&w, w.addition(), root).unwrap();
    let mut update = IncrementalUpdate::new(&file);
    update.add(Object::Integer(1));
    assert_eq!(update.write().unwrap_err().kind, ErrorKind::InvalidDocument);
}

/// Values that are objects of their own are the same as direct ones, and an
/// entry with a reference to a missing object is like none (7.3.7, 7.3.10).
#[test]
fn small_values_of_their_own() {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let catalog = w.add(Dictionary::new().with("Type", Object::name("Catalog")));
    let number = w.add(Object::Integer(7));
    let name = w.add(Object::name("Text"));
    let list = w.add(Object::Array(vec![number.into()]));
    let missing = Object::Reference(id(99, 0));
    let dict = Dictionary::new()
        .with("A", number)
        .with("B", Object::Array(vec![name.into(), missing.clone(), list.into()]))
        .with("C", missing)
        .with("D", Dictionary::new().with("E", number));
    let object = w.add(dict.clone());
    let stream = w.add(Stream::new(dict.clone(), Vec::new()));
    let bytes = w.write(&TrailerInfo { root: catalog, info: None }).unwrap();
    let file = PdfFile::parse(&bytes).unwrap();
    let expected = Dictionary::new()
        .with("A", 7)
        .with("B", Object::Array(vec![Object::name("Text"), Object::Null, list.into()]))
        .with("D", Dictionary::new().with("E", 7));
    assert_eq!(file.get_dictionary(object).unwrap(), expected);
    let mut found = file.get(stream).unwrap().unwrap().dictionary().unwrap().clone();
    found.remove(b"Length");
    assert_eq!(found, expected);
    let stored = file.get_stored(object).unwrap().unwrap();
    assert_eq!(stored.dictionary(), Some(&dict));
}

/// Many references to a long name would need a gigabyte.
#[test]
fn long_names_stay_objects() {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let catalog = w.add(Dictionary::new().with("Type", Object::name("Catalog")));
    let short = w.add(Object::Name(Name::new(vec![b'a'; 127]).unwrap()));
    let long = w.add(Object::Name(Name::new(vec![b'a'; 200_000]).unwrap()));
    let list = w.add(Object::Array([vec![short.into()], vec![long.into(); 5000]].concat()));
    let bytes = w.write(&TrailerInfo { root: catalog, info: None }).unwrap();
    let file = PdfFile::parse(&bytes).unwrap();
    let list = file.get(list).unwrap().unwrap();
    let Some(Object::Array(items)) = list.as_object() else { panic!() };
    assert!(items[0].as_name().is_some() && items[1..].iter().all(|o| *o == Object::Reference(long)));
}

/// A file with a cross-reference stream and these entries. The objects have
/// the numbers from 1, the entries those from 10; 3 refers to all of them.
fn with_entries(second: &[u8], entries: &[[u32; 3]]) -> Vec<u8> {
    let references: String = (0..entries.len()).map(|i| format!("{} 0 R ", i + 10)).collect();
    let bodies = [b"<</Type/Catalog>>".to_vec(), second.to_vec(), format!("[{references}]").into_bytes()];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut data = vec![0; 9];
    let entry = |[kind, a, b]: [u32; 3]| [&[kind as u8][..], &a.to_be_bytes(), &b.to_be_bytes()].concat();
    for (i, body) in bodies.iter().enumerate() {
        data.extend(entry([1, out.len() as u32, 0]));
        out.extend([format!("{} 0 obj\n", i + 1).as_bytes(), body, b"\nendobj\n"].concat());
    }
    entries.iter().for_each(|e| data.extend(entry(*e)));
    let (at, count) = (out.len(), entries.len());
    let dict =
        format!("/Type/XRef/W[1 4 4]/Index[0 4 10 {count}]/Size {}/Root 1 0 R/Length {}", count + 11, data.len());
    out.extend(format!("{} 0 obj\n<<{dict}>>stream\n", count + 10).into_bytes());
    out.extend(data);
    out.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").into_bytes());
    out
}

/// Wrong entries can all point at the same white space.
#[test]
fn many_entries_for_the_same_white_space() {
    let count = 20_000;
    let space = vec![b' '; 1_000_000];
    // The second object begins at 42.
    let object = [&space[..], b"7"].concat();
    let before = with_entries(&object, &vec![[1, 42, 0]; count]);
    assert!(before[42..].starts_with(b"2 0 obj"));
    let within = with_entries(&object, &vec![[1, 60, 0]; count]);
    // An object stream in which all objects but the last one are empty.
    let numbers: String = (0..count).map(|i| format!("{} 0 ", i + 10)).collect();
    let length = numbers.len() + space.len();
    let dict = format!("<</Type/ObjStm/N {count}/First {}/Length {length}>>stream\n", numbers.len());
    let stream = [dict.as_bytes(), numbers.as_bytes(), &space, b"\nendstream"].concat();
    let entries: Vec<[u32; 3]> = (0..count as u32).map(|i| [2, 2, i]).collect();
    let start = std::time::Instant::now();
    for bytes in [before, within, with_entries(&stream, &entries)] {
        let file = PdfFile::parse(&bytes).unwrap();
        let list = file.get(id(3, 0)).unwrap().unwrap();
        assert_eq!(list.as_object().unwrap().as_array().unwrap().len(), count);
    }
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}
