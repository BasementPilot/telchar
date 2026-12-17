//! PDF/UA-2 (ISO 14289-2): writing with `DocumentBuilder::pdf_ua2` and the
//! rules of `Document::check_pdfua`.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_document::{
    Document, DocumentBuilder, Element, FillRule, Metadata, OutputIntent, PageBuilder, PdfaLevel, Rect, StandardType,
    XmpProperty,
};
use telchar_file::{IncrementalUpdate, Version};
use telchar_syntax::{IndirectBody, Stream};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn metadata() -> Metadata {
    Metadata { title: Some("Für alle".into()), language: Some("de".into()), ..Metadata::default() }
}

/// Adds a page with a paragraph in a document element.
fn fill(doc: &mut DocumentBuilder, is_tagged: bool) {
    let font = doc.add_font(INTER).unwrap();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let paragraph = doc.add_element(Some(root), Element::new(StandardType::P)).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(200.0, 200.0));
    page.begin_tag(doc, paragraph).unwrap();
    page.draw_text(doc, font, 12.0, 20.0, 100.0, "Lesbar für alle").unwrap();
    page.end_tag();
    if !is_tagged {
        page.content().rect(0.0, 0.0, 9.0, 9.0).fill(FillRule::NonZero);
    }
    doc.add_page(page).unwrap();
}

fn sample() -> Vec<u8> {
    let mut doc = DocumentBuilder::pdf_ua2(&metadata()).unwrap();
    fill(&mut doc, true);
    doc.finish().unwrap()
}

#[test]
fn accessible_files() {
    let bytes = sample();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check_pdfua(), []);
    assert_eq!((doc.pdfua_part(), doc.pdfa_level()), (Some(2), None));
    let xmp = doc.xmp().unwrap().unwrap();
    assert_eq!(xmp.text("http://www.aiim.org/pdfua/ns/id/", "rev"), Some("2024"));
}

#[test]
fn together_with_pdfa4() {
    let intent = OutputIntent::srgb().unwrap();
    let mut doc = DocumentBuilder::pdf_a(PdfaLevel::A4, &metadata(), Some(&intent)).unwrap();
    doc.follow_pdf_ua2().unwrap();
    fill(&mut doc, true);
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check_pdfua(), []);
    assert_eq!(doc.check_pdfa(PdfaLevel::A4), []);
    assert_eq!((doc.pdfua_part(), doc.pdfa_level()), (Some(2), Some(PdfaLevel::A4)));
}

#[test]
fn metadata_can_be_replaced() {
    let mut doc = DocumentBuilder::pdf_ua2(&metadata()).unwrap();
    doc.set_metadata(&Metadata { title: Some("Anders".into()), ..metadata() }).unwrap();
    fill(&mut doc, true);
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.metadata().unwrap().title.as_deref(), Some("Anders"));
    let streams = String::from_utf8_lossy(&bytes).matches("<?xpacket begin").count();
    assert_eq!((doc.pdfua_part(), streams), (Some(2), 1));
}

#[test]
fn what_is_refused() {
    for incomplete in [
        Metadata { title: None, ..metadata() },
        Metadata { title: Some(" ".into()), ..metadata() },
        Metadata { language: None, ..metadata() },
    ] {
        assert!(DocumentBuilder::pdf_ua2(&incomplete).is_err());
    }
    let mut without = DocumentBuilder::new();
    assert!(without.follow_pdf_ua2().unwrap_err().message.contains("needs metadata"));
    let mut old = DocumentBuilder::with_version(Version { major: 1, minor: 7 });
    old.set_metadata(&metadata()).unwrap();
    assert!(old.follow_pdf_ua2().unwrap_err().message.contains("based on PDF 2.0"));
    // Content that is neither tagged nor an artifact, and a file without tags.
    let mut doc = DocumentBuilder::pdf_ua2(&metadata()).unwrap();
    fill(&mut doc, false);
    assert!(doc.finish().unwrap_err().message.contains("neither tagged nor artifacts"));
    let mut doc = DocumentBuilder::pdf_ua2(&metadata()).unwrap();
    doc.add_page(PageBuilder::new(Rect::from_size(9.0, 9.0))).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("no readable structure tree"));
}

#[test]
fn identification_rules() {
    let bytes = sample();
    let altered = |from: &str, to: &str| {
        let doc = Document::open(&bytes).unwrap();
        let id = doc.catalog().get_reference("Metadata").unwrap();
        let Some(IndirectBody::Stream(stream)) = doc.file().get(id).unwrap() else { panic!("no stream") };
        let text = String::from_utf8(stream.data.to_vec()).unwrap();
        assert!(text.contains(from), "{from}: {text}");
        let mut update = IncrementalUpdate::new(doc.file());
        update.set(id, Stream::new(stream.dict.clone(), text.replace(from, to).into_bytes())).unwrap();
        let bytes = update.write().unwrap();
        let found = Document::open(&bytes).unwrap().check_pdfua();
        found.iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    for (from, to, expected) in [
        ("part>2<", "part>1<", "pdfuaid:part is \"1\", not 2"),
        ("rev>2024<", "rev>2014<", "pdfuaid:rev is \"2014\", not 2024"),
        ("pdfuaid:rev", "pdfuaid:version", "shall contain pdfuaid:rev"),
        ("pdfuaid", "ua", "the prefix of the identification shall be pdfuaid"),
        ("<?xpacket", "<<", "the metadata cannot be read"),
    ] {
        let messages = altered(from, to);
        let ours: Vec<_> = messages.iter().filter(|m| m.starts_with("PDF/UA-2 identification")).collect();
        assert!(ours.len() == 1 && ours[0].contains(expected), "{expected}: {messages:?}");
    }
    let own = XmpProperty::new("http://www.aiim.org/pdfua/ns/id/", "part", "1").unwrap();
    let mut doc = DocumentBuilder::pdf_ua2(&Metadata { properties: vec![own], ..metadata() }).unwrap();
    fill(&mut doc, true);
    assert_eq!(Document::open(&doc.finish().unwrap()).unwrap().pdfua_part(), Some(2));
}
