#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Files with damaged cross-reference information (ISO 32000-2 7.5.4 to 7.5.8).

use telchar_file::{
    Encryption, FileWriter, IncrementalUpdate, PdfFile, Random, TrailerInfo, Version, XrefMode, check_file, repair,
};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, ObjectId, PdfString, Stream};

const MODES: [XrefMode; 4] = [XrefMode::Table, XrefMode::Stream, XrefMode::ObjectStreams, XrefMode::Hybrid];
/// Contains what looks like parts of a file.
const DATA: &[u8] = b"q 1 0 obj (x) endobj 99 0 obj 7 trailer <</Root 1 0 R>> Q";

fn id(number: u32) -> ObjectId {
    ObjectId { number, generation: 0 }
}

fn sample(mode: XrefMode, password: Option<&str>) -> Vec<u8> {
    let mut w = FileWriter::new(if mode == XrefMode::Hybrid { Version::PDF_1_7 } else { Version::PDF_2_0 });
    w.set_xref_mode(mode).unwrap();
    if let Some(password) = password {
        w.set_encryption(Encryption::new(password, "owner").with_random(Random::from_seed(b"repair"))).unwrap();
    }
    let pages = w.reserve();
    let content = w.add(Stream::new(Dictionary::new(), DATA.to_vec()));
    let page = Dictionary::new().with("Type", Object::name("Page")).with("Parent", pages).with("Contents", content);
    let page = w.add(page);
    let tree = Dictionary::new().with("Type", Object::name("Pages")).with("Kids", vec![page.into()]).with("Count", 1);
    w.set(pages, tree).unwrap();
    let info = w.add(Dictionary::new().with("Title", PdfString::literal(b"A (title)".to_vec())));
    let root = w.add(Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages));
    w.write(&TrailerInfo { root, info: Some(info) }).unwrap()
}

/// The same objects as before, apart from the structure of the file.
fn assert_same(pdf: &[u8], password: &str, what: &str) {
    let file = PdfFile::parse_with_password(pdf, password).unwrap_or_else(|e| panic!("{what}: {e}"));
    let root = file.get_dictionary(file.root().unwrap()).unwrap();
    assert!(root.has_type("Catalog"), "{what}");
    let pages = file.get_dictionary(root.get_reference("Pages").unwrap()).unwrap();
    let page = file.get_dictionary(pages.get_array("Kids").unwrap()[0].as_reference().unwrap()).unwrap();
    let content = file.get(page.get_reference("Contents").unwrap()).unwrap();
    let Some(IndirectBody::Stream(content)) = content else { panic!("{what}: no content") };
    assert_eq!(content.data, DATA, "{what}");
    // Every entry leads to its object.
    file.object_ids().for_each(|id| assert!(file.get(id).unwrap().is_some(), "{what}: {id}"));
}

fn title(pdf: &[u8], password: &str) -> Option<Vec<u8>> {
    let file = PdfFile::parse_with_password(pdf, password).unwrap();
    let info = file.get_dictionary(file.trailer().get_reference("Info")?).unwrap();
    match info.get("Title") {
        Some(Object::String(title)) => Some(title.as_bytes().to_vec()),
        _ => None,
    }
}

fn replaced(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = bytes.windows(from.len()).position(|w| w == from).expect("there is nothing to replace");
    [&bytes[..at], to, &bytes[at + from.len()..]].concat()
}

#[test]
fn good_files_stay_as_they_are() {
    for mode in MODES {
        let pdf = sample(mode, None);
        let repaired = repair(&pdf, "").unwrap();
        assert!(repaired.notes.is_empty(), "{:?}", repaired.notes);
        assert_eq!(repaired.pdf, pdf);
    }
}

#[test]
fn damaged_structure() {
    for mode in MODES {
        let pdf = sample(mode, None);
        let start = pdf.windows(9).rposition(|w| w == b"startxref").unwrap();
        // A wrong offset.
        let wrong = [&pdf[..start], b"startxref\n5\n%%EOF\n"].concat();
        // No end at all.
        let cut = pdf[..start].to_vec();
        // All offsets are wrong.
        let longer = replaced(&pdf, b"\nendobj", b"\nendobj\n\n% something else");
        // Not the begin of a PDF file.
        let headless = replaced(&pdf, b"%PDF-", b"%FDP-");
        let garbage = [&b"HTTP/1.1 200 OK\r\n\r\n"[..], &pdf, b"\n0\r\n\r\nsomething"].concat();
        for (what, damaged) in
            [("wrong", wrong), ("cut", cut), ("longer", longer), ("headless", headless), ("garbage", garbage)]
        {
            let what = format!("{what} {mode:?}");
            assert!(PdfFile::parse(&damaged).is_err() || what.starts_with("longer"), "{what}");
            let repaired = repair(&damaged, "").unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(!repaired.notes.is_empty(), "{what}");
            assert_same(&repaired.pdf, "", &what);
            assert_eq!(title(&repaired.pdf, "").as_deref(), Some(&b"A (title)"[..]), "{what}");
            let file = PdfFile::parse(&repaired.pdf).unwrap();
            let problems: Vec<String> = check_file(&file).iter().map(ToString::to_string).collect();
            assert!(problems.iter().all(|p| p.contains("binary data") || p.contains("ID is")), "{what}: {problems:?}");
            // Once is enough.
            assert!(repair(&repaired.pdf, "").unwrap().notes.is_empty(), "{what}");
        }
    }
}

#[test]
fn encrypted_files() {
    for mode in [XrefMode::Table, XrefMode::Stream, XrefMode::ObjectStreams] {
        let pdf = sample(mode, Some("user"));
        let start = pdf.windows(9).rposition(|w| w == b"startxref").unwrap();
        let damaged = [&pdf[..start], b"startxref\n5\n%%EOF\n"].concat();
        assert_eq!(repair(&damaged, "wrong").unwrap_err().kind, ErrorKind::InvalidPassword, "{mode:?}");
        let repaired = repair(&damaged, "user").unwrap();
        assert_eq!(PdfFile::parse(&repaired.pdf).unwrap_err().kind, ErrorKind::InvalidPassword);
        assert_same(&repaired.pdf, "user", &format!("{mode:?}"));
        assert_eq!(title(&repaired.pdf, "user").as_deref(), Some(&b"A (title)"[..]), "{mode:?}");
    }
}

#[test]
fn streams_with_wrong_lengths() {
    let pdf = sample(XrefMode::Table, None);
    let length = format!("/Length {}", DATA.len());
    for wrong in ["/Length 1 ", "/Length 99999", "/Length -5", "/Length 77 0 R", "/Longer 5"] {
        let damaged = replaced(&pdf, length.as_bytes(), wrong.as_bytes());
        let repaired = repair(&damaged, "").unwrap();
        assert_same(&repaired.pdf, "", wrong);
        assert!(repaired.notes.iter().any(|n| n.contains("written anew")), "{wrong}: {:?}", repaired.notes);
    }
    // The keyword has a wrong line end, or the end is missing.
    for (from, to) in [(&b">>\nstream\n"[..], &b">>\nstream\r"[..]), (b"\nendstream", b"")] {
        let repaired = repair(&replaced(&pdf, from, to), "").unwrap();
        let file = PdfFile::parse(&repaired.pdf).unwrap();
        let Some(IndirectBody::Stream(content)) = file.get(id(2)).unwrap() else { panic!() };
        assert!(content.data.starts_with(b"q 1 0 obj"), "{:?}", String::from_utf8_lossy(&content.data));
    }
}

#[test]
fn one_wrong_entry() {
    // Only the lost object is searched; the rest stays as the file says.
    let pdf = sample(XrefMode::Table, None);
    let file = PdfFile::parse(&pdf).unwrap();
    let offset = |n: u32| match file.xref()[&n] {
        telchar_file::XrefEntry::InUse { offset, .. } => format!("{offset:010} 00000 n"),
        other => panic!("{other:?}"),
    };
    let damaged = replaced(&pdf, offset(2).as_bytes(), offset(3).as_bytes());
    assert!(PdfFile::parse(&damaged).unwrap().get(id(2)).is_err());
    let repaired = repair(&damaged, "").unwrap();
    assert_eq!(repaired.notes, ["objects that cannot be read: 2"]);
    assert_same(&repaired.pdf, "", "one entry");
}

#[test]
fn the_last_version_of_an_object_counts() {
    for mode in [XrefMode::Table, XrefMode::ObjectStreams] {
        let pdf = sample(mode, None);
        let file = PdfFile::parse(&pdf).unwrap();
        let info = file.trailer().get_reference("Info").unwrap();
        let mut update = IncrementalUpdate::new(&file);
        update.set(info, Dictionary::new().with("Title", PdfString::literal(b"New".to_vec()))).unwrap();
        let updated = update.write().unwrap();
        let start = updated.windows(9).rposition(|w| w == b"startxref").unwrap();
        let repaired = repair(&updated[..start], "").unwrap();
        assert_eq!(title(&repaired.pdf, "").as_deref(), Some(&b"New"[..]), "{mode:?}");
        assert_same(&repaired.pdf, "", "updated");
    }
}

#[test]
fn lost_catalogs_and_trees() {
    let pdf = sample(XrefMode::Table, None);
    let start = pdf.windows(5).rposition(|w| w == b"\nxref").unwrap();
    // Without a trailer, the types of the objects say what they are.
    let repaired = repair(&pdf[..start], "").unwrap();
    assert!(repaired.notes.iter().any(|n| n.contains("the trailer is damaged")), "{:?}", repaired.notes);
    assert_same(&repaired.pdf, "", "no trailer");
    // The catalog is the last object.
    let catalog = pdf.windows(8).position(|w| w == b"/Catalog").unwrap();
    let repaired = repair(&pdf[..catalog], "").unwrap();
    assert!(repaired.notes.iter().any(|n| n.contains("the catalog is lost")), "{:?}", repaired.notes);
    assert_same(&repaired.pdf, "", "no catalog");
    // Not even pages.
    let nothing: [&[u8]; 4] = [b"", b"%PDF-1.4\n", b"hello", b"1 0 obj 5 endobj trailer <</Root 1 0 R>>"];
    for input in nothing {
        assert!(repair(input, "").is_err(), "{:?}", String::from_utf8_lossy(input));
    }
}

/// Reading must not take longer and longer, whatever there is.
#[test]
fn hostile_files_take_no_longer() {
    let page = "1 0 obj<</Type/Pages/Kids[]>>endobj\n";
    for part in
        ["2 0 obj (", "2 0 obj [", "2 0 obj <<", "2 0 obj<<>>stream\n", "trailer <<", "trailer (", "obj ", "9 0 "]
    {
        let input = format!("%PDF-1.4\n{page}{}", part.repeat(200_000));
        let start = std::time::Instant::now();
        assert!(repair(input.as_bytes(), "").is_ok(), "{part}");
        assert!(start.elapsed().as_secs() < 20, "{part}: {:?}", start.elapsed());
    }
    // A number that would need a table with four thousand million entries.
    let input = format!("%PDF-1.4\n{page}4294967290 0 obj 5 endobj\n");
    let repaired = repair(input.as_bytes(), "").unwrap();
    assert!(repaired.pdf.len() < 1000);
    assert!(PdfFile::parse(&repaired.pdf).unwrap().get(id(4_294_967_290)).unwrap().is_some());
}

/// A damaged number can be the greatest one, with a table and with a stream.
#[test]
fn greatest_object_number() {
    for mode in [XrefMode::Table, XrefMode::ObjectStreams] {
        let pdf = numbered(mode, &[7.into()]);
        let end = pdf.windows(9).rposition(|w| w == b"startxref").unwrap();
        let damaged = [&pdf[..end], b"4294967295 0 obj 5 endobj\n"].concat();
        let repaired = repair(&damaged, "").unwrap();
        let file = PdfFile::parse(&repaired.pdf).unwrap();
        for (number, value) in [(3, 7), (u32::MAX, 5)] {
            assert_eq!(file.get(id(number)).unwrap(), Some(Object::Integer(value).into()), "{mode:?}");
        }
        assert!(file.get_dictionary(id(1)).unwrap().has_type("Catalog"));
        // It can still be changed.
        let mut update = IncrementalUpdate::new(&file);
        let new = update.add(Object::Integer(6));
        let updated = update.write().unwrap();
        assert_eq!(PdfFile::parse(&updated).unwrap().get(new).unwrap(), Some(Object::Integer(6).into()));
    }
}

/// A catalog (1), a page tree (2) and more objects.
fn numbered(mode: XrefMode, objects: &[Object]) -> Vec<u8> {
    let mut w = FileWriter::new(Version::PDF_2_0);
    w.set_xref_mode(mode).unwrap();
    let (root, pages) = (w.reserve(), w.reserve());
    let last = 2 + u32::try_from(objects.len()).unwrap();
    let catalog = Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages);
    w.set(root, catalog.with("Metadata", id(last))).unwrap();
    w.set(pages, Dictionary::new().with("Type", Object::name("Pages")).with("Kids", vec![]).with("Count", 0)).unwrap();
    for object in objects {
        w.add(object.clone());
    }
    w.write(&TrailerInfo { root, info: None }).unwrap()
}

#[test]
fn objects_before_the_header() {
    // An entry is wrong, and the text before the file looks like an object.
    let pdf = replaced(&numbered(XrefMode::Table, &[7.into(), 8.into()]), b"\n3 0 obj", b"\n9 0 obj");
    let repaired = repair(&[&b"1 0 obj 5 endobj\n"[..], &pdf].concat(), "").unwrap();
    let file = PdfFile::parse(&repaired.pdf).unwrap();
    assert!(file.get_dictionary(id(1)).unwrap().has_type("Catalog"));
    assert_eq!(file.get(id(4)).unwrap(), Some(Object::Integer(8).into()));
}

#[test]
fn offsets_that_are_too_large_by_one() {
    // `11 0 obj`, the cross-reference stream, is read as `1 0 obj`.
    let pdf = numbered(XrefMode::Stream, &(1231..1239).map(Object::Integer).collect::<Vec<_>>());
    let damaged = replaced(&pdf, b"1231", b"123");
    let repaired = repair(&damaged, "").unwrap();
    assert!(!repaired.notes.is_empty());
    let file = PdfFile::parse(&repaired.pdf).unwrap();
    assert!(file.get_dictionary(id(1)).unwrap().has_type("Catalog"));
    assert_eq!(file.get(id(10)).unwrap(), Some(Object::Integer(1238).into()));
}

#[test]
fn lost_objects_stay_lost() {
    // The last object is damaged; no new one gets its number.
    let damage = |mode| {
        let pdf = numbered(mode, &[5.into(), Dictionary::new().with("A", 77).into()]);
        let start = pdf.windows(9).rposition(|w| w == b"startxref").unwrap();
        replaced(&pdf[..start], b"/A 77", b"/A 7(")
    };
    // In an object stream, too.
    let packed = b"1 0 obj\n<</Type /Catalog /Pages 2 0 R /Metadata 4 0 R>>\nendobj\n\
        2 0 obj\n<</Type /Pages /Kids [] /Count 0>>\nendobj\n\
        3 0 obj\n<</Type /ObjStm /N 2 /First 8 /Length 17>>\nstream\n4 0 5 5 <</A 5 77\nendstream\nendobj\n";
    for damaged in [damage(XrefMode::Table), [&b"%PDF-1.7\n"[..], packed].concat()] {
        let repaired = repair(&damaged, "").unwrap();
        let file = PdfFile::parse(&repaired.pdf).unwrap();
        assert_eq!(file.get(id(4)).unwrap(), None, "{:?}", repaired.notes);
        assert!(matches!(file.xref()[&4], telchar_file::XrefEntry::Free { .. }));
        file.object_ids().for_each(|id| assert!(file.get(id).is_ok(), "{id}"));
        let again = repair(&repaired.pdf, "").unwrap();
        assert!(again.notes.is_empty(), "{:?}", again.notes);
    }
    let notes = repair(&[&b"%PDF-1.7\n"[..], packed].concat(), "").unwrap().notes;
    assert!(notes.iter().any(|n| n.contains("objects that are lost: 4")), "{notes:?}");
}

#[test]
fn a_stream_is_no_page_tree() {
    // The page tree has lost its end and the next object its beginning.
    let damaged = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n\
        2 0 obj\n<</Type /Pages /Count 1 /Length 1>>\nstream\nx\nendstream\nendobj\n";
    let error = repair(damaged, "").unwrap_err();
    assert!(error.message.contains("no page tree"), "{error}");
}

#[test]
fn numbers_of_damaged_objects_do_not_grow_the_file() {
    let damaged = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n\
        2 0 obj\n<</Type /Pages /Kids [] /Count 0>>\nendobj\n4000000000 0 obj\n<<(\nendobj\n";
    let repaired = repair(damaged, "").unwrap();
    assert_eq!(PdfFile::parse(&repaired.pdf).unwrap().size(), Some(3));
}
