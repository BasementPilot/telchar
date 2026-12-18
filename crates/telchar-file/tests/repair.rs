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
