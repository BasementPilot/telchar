#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Object streams (7.5.7) and cross-reference streams (7.5.8).

use telchar_file::{
    FileWriter, IncrementalUpdate, PdfFile, SectionKind, TrailerInfo, Version, XrefEntry, XrefMode, check_file,
};
use telchar_filters::encode_zlib;
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, ObjectId, PdfString, Stream};

fn id(n: u32, g: u16) -> ObjectId {
    ObjectId { number: n, generation: g }
}

/// Builds a file with dictionaries, arrays, a stream, a bare-reference object and strings.
fn build(mode: XrefMode, extra_objects: usize) -> (Vec<u8>, Vec<(ObjectId, IndirectBody)>) {
    let mut w = FileWriter::new(Version::PDF_2_0);
    w.set_xref_mode(mode).unwrap();
    let mut expected = Vec::new();
    let pages = w.reserve();
    let root = w.add(Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages));
    let pages_dict =
        Dictionary::new().with("Type", Object::name("Pages")).with("Kids", Object::Array(vec![])).with("Count", 0);
    w.set(pages, pages_dict.clone()).unwrap();
    expected.push((pages, IndirectBody::from(pages_dict)));
    let s = Stream::new(Dictionary::new().with("Subtype", Object::name("XML")), b"<x/>".to_vec());
    let sid = w.add(s.clone());
    expected.push((sid, IndirectBody::Stream(Stream::new(s.dict.clone().with("Length", 4), s.data.clone()))));
    let r = w.add(Object::Reference(root));
    expected.push((r, IndirectBody::Object(Object::Reference(root))));
    for i in 0..extra_objects {
        let o = Object::Array(vec![
            Object::Integer(i as i64),
            PdfString::literal(format!("item ({i})").into_bytes()).into(),
            Object::Real(0.5),
            Object::name("N"),
        ]);
        let oid = w.add(o.clone());
        expected.push((oid, IndirectBody::Object(o)));
    }
    (w.write(&TrailerInfo { root, info: None }).unwrap(), expected)
}

#[test]
fn cross_reference_stream_round_trip() {
    for mode in [XrefMode::Stream, XrefMode::ObjectStreams] {
        let (bytes, expected) = build(mode, 450);
        assert!(!bytes.windows(6).any(|w| w == b"\nxref\n"), "no xref keyword");
        assert!(!bytes.windows(7).any(|w| w == b"trailer"), "no trailer keyword");
        let file = PdfFile::parse(&bytes).unwrap();
        assert!(matches!(file.sections()[0].kind, SectionKind::Stream(_)));
        for (oid, body) in &expected {
            assert_eq!(file.get(*oid).unwrap().as_ref(), Some(body), "{mode:?} {oid}");
        }
        assert_eq!(check_file(&file), vec![], "{mode:?}");
        let compressed = file.xref().values().filter(|e| matches!(e, XrefEntry::Compressed { .. })).count();
        if mode == XrefMode::ObjectStreams {
            // Everything except the stream and the bare reference is compressed.
            assert_eq!(compressed, 452);
            // 452 objects at 200 per stream -> three object streams.
            let objstms = file
                .object_ids()
                .filter(|&i| {
                    file.get(i).unwrap().and_then(|b| b.as_stream().map(|s| s.dict.has_type("ObjStm"))) == Some(true)
                })
                .count();
            assert_eq!(objstms, 3);
        } else {
            assert_eq!(compressed, 0);
        }
    }
}

#[test]
fn object_streams_shrink_files() {
    let (table, _) = build(XrefMode::Table, 2000);
    let (objstm, _) = build(XrefMode::ObjectStreams, 2000);
    assert!(objstm.len() * 4 < table.len(), "{} vs {}", objstm.len(), table.len());
}

#[test]
fn stream_modes_need_pdf_1_5() {
    let mut w = FileWriter::new(Version { major: 1, minor: 4 });
    assert!(w.set_xref_mode(XrefMode::Stream).is_err());
    assert!(w.set_xref_mode(XrefMode::Table).is_ok());
}

#[test]
fn updating_a_stream_based_file() {
    let (bytes, expected) = build(XrefMode::ObjectStreams, 10);
    let file = PdfFile::parse(&bytes).unwrap();
    let (replaced, _) = expected[3]; // a compressed array
    let (deleted, _) = expected[4];
    let mut u = IncrementalUpdate::new(&file);
    u.set(replaced, Object::name("Replaced")).unwrap();
    u.delete(deleted).unwrap();
    let added = u.add(Object::Integer(42));
    let updated = u.write().unwrap();
    let f = PdfFile::parse(&updated).unwrap();
    assert_eq!(f.sections().len(), 2);
    assert!(matches!(f.sections()[0].kind, SectionKind::Stream(_)), "updates keep using streams");
    assert_eq!(f.sections()[0].trailer.get_integer("Prev"), Some(file.startxref() as i64));
    assert_eq!(f.get(replaced).unwrap(), Some(IndirectBody::Object(Object::name("Replaced"))));
    assert_eq!(f.get(deleted).unwrap(), None);
    assert_eq!(f.get(added).unwrap(), Some(IndirectBody::Object(Object::Integer(42))));
    // Untouched compressed objects are still read from the original object stream.
    assert_eq!(f.get(expected[5].0).unwrap().as_ref(), Some(&expected[5].1));
    assert_eq!(check_file(&f), vec![]);
    // The trailer entries carried over do not include stream keys.
    let t = f.trailer();
    assert!(t.get_reference("Root").is_some());
    assert!(t.has_type("XRef"));
}

/// Builds a hybrid-reference file by hand, shaped like the 7.5.8.4 example:
/// the main table section marks object 3 free; an update section has an
/// `XRefStm` entry pointing at a cross-reference stream that defines object 3
/// as a compressed object in object stream 2.
fn hybrid_file(with_xrefstm: bool) -> Vec<u8> {
    let mut out = b"%PDF-1.7
"
    .to_vec();
    let o1 = out.len();
    out.extend_from_slice(
        b"1 0 obj <</Type /Catalog /StructTreeRoot 3 0 R>> endobj
",
    );
    let objstm_data = b"3 0 <</Type /StructTreeRoot>>";
    let o2 = out.len();
    out.extend_from_slice(
        format!(
            "2 0 obj <</Type /ObjStm /N 1 /First 4 /Length {}>>
stream
",
            objstm_data.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(objstm_data);
    out.extend_from_slice(
        b"
endstream
endobj
",
    );
    let main = out.len();
    out.extend_from_slice(
        b"xref
0 4
0000000000 65535 f 
",
    );
    out.extend_from_slice(
        format!(
            "{o1:010} 00000 n 
{o2:010} 00000 n 
"
        )
        .as_bytes(),
    );
    out.extend_from_slice(
        b"0000000000 00001 f 
",
    );
    out.extend_from_slice(
        format!(
            "trailer
<</Size 4 /Root 1 0 R>>
startxref
{main}
%%EOF
"
        )
        .as_bytes(),
    );
    // Cross-reference stream (object 4) covering object 3, W [1 1 1], unfiltered.
    let o4 = out.len();
    out.extend_from_slice(
        b"4 0 obj <</Type /XRef /Size 5 /Index [3 1] /W [1 1 1] /Length 3>>
stream
",
    );
    out.extend_from_slice(&[2u8, 2, 0]);
    out.extend_from_slice(
        b"
endstream
endobj
",
    );
    let update = out.len();
    out.extend_from_slice(
        b"xref
0 1
0000000000 65535 f 
4 1
",
    );
    out.extend_from_slice(
        format!(
            "{o4:010} 00000 n 
"
        )
        .as_bytes(),
    );
    let xrefstm = if with_xrefstm { format!("/XRefStm {o4} ") } else { String::new() };
    out.extend_from_slice(
        format!(
            "trailer
<</Size 5 /Root 1 0 R /Prev {main} {xrefstm}>>
startxref
{update}
%%EOF
"
        )
        .as_bytes(),
    );
    out
}

#[test]
fn hybrid_reference_file() {
    let bytes = hybrid_file(true);
    let file = PdfFile::parse(&bytes).unwrap();
    let st = file.get_dictionary(id(3, 0)).unwrap();
    assert!(st.has_type("StructTreeRoot"), "found through XRefStm");
    // A reader that ignores XRefStm sees object 3 as free (null).
    let plain = hybrid_file(false);
    let file = PdfFile::parse(&plain).unwrap();
    assert_eq!(file.get(id(3, 0)).unwrap(), None);
}

#[test]
fn unknown_entry_types_read_as_null() {
    // Index [0 2 3 1]: the entries are for objects 0, 1 and 3; the third
    // has type 9, which is read as a reference to null (7.5.8.3).
    let mut out = b"%PDF-2.0\n".to_vec();
    let o1 = out.len();
    out.extend_from_slice(b"1 0 obj <</Type /Catalog>> endobj\n");
    let o2 = out.len();
    let raw = [0u8, 0, 0, 1, 0, o1 as u8, 9, 0, 0, 1, 0, o2 as u8];
    let z = encode_zlib(&raw, telchar_filters::Level::Default);
    out.extend_from_slice(
        format!("2 0 obj <</Type /XRef /Size 4 /W [1 2 0] /Index [0 2 3 1] /Root 1 0 R /Filter /FlateDecode /Length {}>>\nstream\n", z.len())
            .as_bytes(),
    );
    out.extend_from_slice(&z);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    out.extend_from_slice(format!("startxref\n{o2}\n%%EOF\n").as_bytes());
    let file = PdfFile::parse(&out).unwrap();
    assert!(file.get_dictionary(id(1, 0)).unwrap().has_type("Catalog"));
    assert_eq!(file.xref()[&3], XrefEntry::Null { kind: 9 });
    assert_eq!(file.get(id(3, 0)).unwrap(), None);

    let raw = [0u8, 0, 0, 9, 0, 0];
    let z = encode_zlib(&raw, telchar_filters::Level::Default);
    let mut out = b"%PDF-2.0\n1 0 obj <</Type /Catalog>> endobj\n".to_vec();
    let o2 = out.len();
    out.extend_from_slice(
        format!(
            "2 0 obj <</Type /XRef /Size 2 /W [1 2 0] /Root 1 0 R /Filter /FlateDecode /Length {}>>\nstream\n",
            z.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&z);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    out.extend_from_slice(format!("startxref\n{o2}\n%%EOF\n").as_bytes());
    let file = PdfFile::parse(&out).unwrap();
    assert_eq!(file.xref()[&1], XrefEntry::Null { kind: 9 });
    assert_eq!(file.get(id(1, 0)).unwrap(), None);
}

fn file_with_objstm(objstm_dict: &str, data: &[u8], index: u8) -> Vec<u8> {
    let mut out = b"%PDF-2.0
"
    .to_vec();
    let o1 = out.len();
    out.extend_from_slice(
        format!(
            "1 0 obj {objstm_dict} /Length {}>>
stream
",
            data.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(data);
    out.extend_from_slice(
        b"
endstream
endobj
",
    );
    let o3 = out.len();
    // W [1 1 1]: object 0 free, 1 at o1, 2 compressed in stream 1, 3 (this stream) at o3.
    let entries = [0u8, 0, 0, 1, o1 as u8, 0, 2, 1, index, 1, o3 as u8, 0];
    out.extend_from_slice(
        format!(
            "3 0 obj <</Type /XRef /Size 4 /W [1 1 1] /Root 2 0 R /Length {}>>
stream
",
            entries.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&entries);
    out.extend_from_slice(
        b"
endstream
endobj
",
    );
    out.extend_from_slice(
        format!(
            "startxref
{o3}
%%EOF
"
        )
        .as_bytes(),
    );
    out
}

#[test]
fn object_stream_errors() {
    let good = file_with_objstm("<</Type /ObjStm /N 1 /First 4", b"2 0 <</Type /Catalog>>", 0);
    let f = PdfFile::parse(&good).unwrap();
    // Objects are kept after the first time; changing one does not change it.
    for _ in 0..3 {
        let mut catalog = f.get_dictionary(id(2, 0)).unwrap();
        assert!(catalog.has_type("Catalog") && catalog.len() == 1);
        catalog.set("Lang", 1);
    }
    let cases: Vec<Vec<u8>> = vec![
        file_with_objstm("<</Type /XObjStm /N 1 /First 4", b"2 0 <</Type /Catalog>>", 0),
        file_with_objstm("<</Type /ObjStm /N 1 /First 4", b"5 0 <</Type /Catalog>>", 0),
        file_with_objstm("<</Type /ObjStm /N 1 /First 4", b"2 0 <</Type /Catalog>>", 3),
        file_with_objstm("<</Type /ObjStm /N 1 /First 99", b"2 0 <</Type /Catalog>>", 0),
        file_with_objstm("<</Type /ObjStm /N 2 /First 8", b"2 9 3 0 <<>> <<>>", 0),
        file_with_objstm("<</Type /ObjStm /N 1 /First 4", b"2 0 <<>> trailing", 0),
    ];
    for (i, bytes) in cases.iter().enumerate() {
        let f = PdfFile::parse(bytes).unwrap();
        for _ in 0..2 {
            assert!(f.get(id(2, 0)).is_err(), "case {i}");
        }
    }
    // Compressed objects have generation 0: 2 1 R is missing, not an error.
    assert_eq!(f.get(id(2, 1)).unwrap(), None);
}

#[test]
fn xref_stream_errors() {
    let (bytes, _) = build(XrefMode::Stream, 1);
    let needle = b"/Type /XRef";
    let pos = bytes.windows(needle.len()).rposition(|w| w == needle).unwrap();
    let mut broken = bytes.clone();
    broken[pos + needle.len() - 1] = b'g';
    assert_eq!(PdfFile::parse(&broken).unwrap_err().kind, ErrorKind::InvalidXref);
}

/// Two pages with a structure tree; an action of the first page goes to a
/// structure element, and an object is shared.
fn structured(link: bool) -> FileWriter {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let typed = |name: &'static str| Dictionary::new().with("Type", Object::name(name));
    let (root, tree, structure) = (w.reserve(), w.reserve(), w.reserve());
    let pages = [w.reserve(), w.reserve()];
    let elements: Vec<ObjectId> = (0..250).map(|_| w.reserve()).collect();
    let refs = |ids: &[ObjectId]| Object::Array(ids.iter().map(|&i| i.into()).collect());
    let shared = w.add(Dictionary::new().with("O", Object::name("Layout")));
    for element in &elements {
        let d = Dictionary::new().with("S", Object::name("P")).with("P", structure).with("Pg", pages[0]);
        w.set(*element, d.with("ActualText", PdfString::literal(b"hidden")).with("A", shared)).unwrap();
    }
    w.set(structure, typed("StructTreeRoot").with("K", refs(&elements))).unwrap();
    for (index, page) in pages.iter().enumerate() {
        let contents = w.add(Stream::new(Dictionary::new(), b"q Q".to_vec()));
        let mut d = typed("Page").with("Parent", tree).with("Contents", contents);
        if link && index == 0 {
            let action = Dictionary::new().with("S", Object::name("GoTo"));
            let action = action.with("SD", Object::Array(vec![elements[7].into(), Object::name("Fit")]));
            d.set("Shared", shared);
            d.set("AA", Dictionary::new().with("O", action.with("D", PdfString::literal(b"x"))));
        }
        w.set(*page, d).unwrap();
    }
    w.set(tree, typed("Pages").with("Kids", refs(&pages)).with("Count", 2)).unwrap();
    w.set(root, typed("Catalog").with("Pages", tree).with("StructTreeRoot", structure)).unwrap();
    w
}

#[test]
fn hybrid_files() {
    let root = id(1, 0);
    let mut w = structured(false);
    let plain = w.write(&TrailerInfo { root, info: None }).unwrap();
    w.set_xref_mode(XrefMode::Hybrid).unwrap();
    let bytes = w.write(&TrailerInfo { root, info: None }).unwrap();
    let file = PdfFile::parse(&bytes).unwrap();
    assert_eq!(check_file(&file), vec![]);
    let plain = PdfFile::parse(&plain).unwrap();
    for (&number, entry) in plain.xref().iter().filter(|(_, e)| e.is_in_use()) {
        let id = id(number, entry.generation());
        assert_eq!(file.get(id).unwrap(), plain.get(id).unwrap(), "{id}");
    }
    let hidden = file.xref().values().filter(|e| matches!(e, XrefEntry::Compressed { .. })).count();
    assert_eq!(hidden, 252);
    // The text of the structure is not outside of the object streams.
    assert!(!bytes.windows(6).any(|w| w == b"hidden"));

    // A reader that knows no XRefStm gets null for the structure (7.3.10),
    // and all the rest.
    let at = bytes.windows(8).rposition(|w| w == b"/XRefStm").unwrap();
    let mut old = bytes.clone();
    old[at..at + 8].copy_from_slice(b"/XRefOld");
    let old = PdfFile::parse(&old).unwrap();
    assert_eq!(old.get(id(3, 0)).unwrap(), None);
    assert!(old.get_dictionary(id(4, 0)).unwrap().has_type("Page"));
    assert!(matches!(old.xref()[&3], XrefEntry::Free { .. }));

    // An update leaves both parts as they are.
    let mut update = IncrementalUpdate::new(&file);
    update.add(Dictionary::new().with("Type", Object::name("New")));
    let updated = update.write().unwrap();
    let updated = PdfFile::parse(&updated).unwrap();
    assert!(updated.get_dictionary(id(3, 0)).unwrap().has_type("StructTreeRoot"));
    assert_eq!(check_file(&updated), vec![]);
}

#[test]
fn hybrid_files_keep_what_pages_need() {
    // Old programs use the other destination of the action, but the shared
    // object stays visible.
    let root = id(1, 0);
    let mut w = structured(true);
    w.set_xref_mode(XrefMode::Hybrid).unwrap();
    let bytes = w.write(&TrailerInfo { root, info: None }).unwrap();
    let file = PdfFile::parse(&bytes).unwrap();
    assert_eq!(check_file(&file), vec![]);
    let visible: Vec<u32> = (6..257).filter(|n| matches!(file.xref()[n], XrefEntry::InUse { .. })).collect();
    assert_eq!(visible, [256]);

    // Nothing to hide: an ordinary table.
    let (bytes, _) = build(XrefMode::Hybrid, 3);
    let file = PdfFile::parse(&bytes).unwrap();
    assert!(file.sections().len() == 1 && !bytes.windows(7).any(|w| w == b"XRefStm"));

    // Not together with linearization.
    let mut w = structured(false);
    w.set_xref_mode(XrefMode::Hybrid).unwrap();
    w.set_linearized(true);
    let error = w.write(&TrailerInfo { root, info: None }).unwrap_err();
    assert!(matches!(error.kind, ErrorKind::Unsupported("7.5.8.4")), "{error}");
    // A section needs at least one subsection, as `0 0` is.
    let empty = b"%PDF-1.4\nxref\ntrailer\n<<>>\nstartxref\n9\n%%EOF\n";
    assert!(matches!(PdfFile::parse(empty).unwrap_err().kind, ErrorKind::InvalidXref));
}

/// A file whose only section is a cross-reference stream with this entry for
/// object 0 (fields of 1, 2 and 2 bytes).
fn with_entry_0(entry: [u8; 5]) -> Vec<u8> {
    let mut out = b"%PDF-2.0\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for body in ["<</Type /Catalog /Pages 2 0 R>>", "<</Type /Pages /Kids [] /Count 0>>"] {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj {body} endobj\n", offsets.len()).as_bytes());
    }
    let start = out.len();
    offsets.push(start);
    let mut data = entry.to_vec();
    for offset in offsets {
        data.push(1);
        data.extend_from_slice(&u16::try_from(offset).unwrap().to_be_bytes());
        data.extend_from_slice(&[0, 0]);
    }
    out.extend_from_slice(
        format!(
            "3 0 obj <</Type /XRef /Size 4 /W [1 2 2] /Root 1 0 R /ID [<00000000000000000000000000000000> <00000000000000000000000000000000>] /Length {}>>\nstream\n",
            data.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&data);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").as_bytes());
    out
}

#[test]
fn entry_0_of_a_stream_needs_no_generation() {
    // Table 18: the default of the generation is 0. Acrobat writes it so.
    for entry in [[0, 0, 0, 0, 0], [0, 0, 0, 255, 255]] {
        let bytes = with_entry_0(entry);
        let problems = check_file(&PdfFile::parse(&bytes).unwrap());
        assert!(problems.is_empty(), "{problems:?}");
    }
    let bytes = with_entry_0([1, 0, 15, 0, 0]);
    let problems = check_file(&PdfFile::parse(&bytes).unwrap());
    assert!(problems.iter().any(|p| p.clause == "7.5.8.3" && p.message.contains("entry 0")), "{problems:?}");
}
