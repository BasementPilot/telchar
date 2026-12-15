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
    assert!(f.get_dictionary(id(2, 0)).unwrap().has_type("Catalog"));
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
        assert!(f.get(id(2, 0)).is_err(), "case {i}");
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
