#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Metadata streams, Info dictionary, text strings and dates (7.9.2, 7.9.4, 14.3).

use telchar_document::{Document, DocumentBuilder, Metadata, PageBuilder, Rect};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{Dictionary, Object, PdfDate, PdfString};

#[test]
fn metadata_round_trip() {
    let meta = Metadata {
        properties: Vec::new(),
        title: Some("Prüfbericht — Ω".into()),
        authors: vec!["Ada".into(), "Grace".into()],
        subject: Some("Metadata test".into()),
        keywords: Some("pdf, xmp".into()),
        creator_tool: Some("telchar tests".into()),
        producer: None,
        created: Some(PdfDate::utc(2026, 12, 15, 9, 30, 0).unwrap()),
        modified: Some(PdfDate::utc(2026, 12, 15, 10, 0, 0).unwrap()),
        language: Some("de-DE".into()),
        declarations: vec![telchar_document::metadata::WTPDF_REUSE.into()],
        trapped: None,
    };
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&meta).unwrap();
    doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let xmp = d.metadata_xml().unwrap().unwrap();
    assert!(xmp.contains("Prüfbericht — Ω"));
    assert!(xmp.contains("<rdf:li>Ada</rdf:li><rdf:li>Grace</rdf:li>"));
    assert!(xmp.contains("<pdfd:conformsTo>http://pdfa.org/declarations/wtpdf#reuse1.0</pdfd:conformsTo>"));
    // 14.3.3: only the two non-deprecated Info entries are written.
    let info = d.info().unwrap();
    assert_eq!(
        info,
        vec![
            ("CreationDate".to_string(), "D:20261215093000Z".to_string()),
            ("ModDate".to_string(), "D:20261215100000Z".to_string())
        ]
    );
    assert_eq!(d.catalog().get("Lang"), Some(&Object::String(PdfString::literal(b"de-DE".to_vec()))));
    let id = d.catalog().get_reference("Metadata").unwrap();
    let s = d.file().get(id).unwrap().unwrap();
    assert!(!s.as_stream().unwrap().has_filter(), "metadata stays readable");
}

#[test]
fn info_diagnostics() {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let pages = w.add(
        Dictionary::new().with("Type", Object::name("Pages")).with("Kids", Object::Array(vec![])).with("Count", 0),
    );
    let root = w.add(Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages));
    let info = w.add(
        Dictionary::new()
            .with("Title", PdfString::literal(vec![0x9F]))
            .with("CreationDate", PdfString::literal(b"D:20261332".to_vec()))
            .with("Author", 5),
    );
    let bytes = w.write(&TrailerInfo { root, info: Some(info) }).unwrap();
    let d = Document::open(&bytes).unwrap();
    let diags = d.check();
    let clauses: Vec<&str> = diags.iter().map(|x| x.clause).collect();
    assert!(clauses.contains(&"7.9.2"), "{diags:?}");
    assert!(clauses.contains(&"7.9.4"), "{diags:?}");
    assert!(clauses.contains(&"14.3.3"), "{diags:?}");
}

#[test]
fn producer_by_default() {
    let file = |version: Version, change: &dyn Fn(&mut DocumentBuilder)| {
        let mut doc = DocumentBuilder::with_version(version);
        change(&mut doc);
        doc.add_page(PageBuilder::new(Rect::from_size(10.0, 10.0))).unwrap();
        doc.finish().unwrap()
    };
    let producer = |bytes: &[u8]| {
        let doc = Document::open(bytes).unwrap();
        assert_eq!(doc.check(), vec![]);
        doc.metadata().unwrap().producer
    };
    let ours = Some(telchar_document::metadata::PRODUCER.to_owned());
    assert!(ours.as_deref().unwrap().starts_with("Telchar "));
    let old = Version { major: 1, minor: 3 };
    for version in [old, Version::PDF_1_7, Version::PDF_2_0] {
        let bytes = file(version, &|_| ());
        assert_eq!(producer(&bytes), ours, "{version:?}");
        // Metadata streams are newer than PDF 1.3, and PDF 2.0 deprecates the
        // entry of the information dictionary.
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text.contains("/Metadata"), version != old);
        assert_eq!(text.contains("/Producer"), version == old);
        assert_eq!(producer(&file(version, &|doc| doc.omit_producer())), None);
    }
    // What the caller sets is not replaced.
    let own = |doc: &mut DocumentBuilder| {
        doc.set_metadata(&Metadata { producer: Some("Own".into()), ..Metadata::default() }).unwrap();
    };
    assert_eq!(producer(&file(Version::PDF_2_0, &own)).as_deref(), Some("Own"));
    let info = |doc: &mut DocumentBuilder| doc.set_info(Dictionary::new().with("Producer", PdfString::literal("Info")));
    assert_eq!(producer(&file(Version::PDF_1_7, &info)).as_deref(), Some("Info"));
}
