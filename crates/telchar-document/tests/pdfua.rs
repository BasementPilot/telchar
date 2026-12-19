//! PDF/UA (ISO 14289): writing with `DocumentBuilder::pdf_ua1` and `pdf_ua2`,
//! and the identification. The other rules of PDF/UA-1 are in `pdfua1.rs`,
//! those of PDF/UA-2 in `wtpdf.rs`.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_document::{
    Attributes, Document, DocumentBuilder, Element, ElementId, Encryption, Field, FillRule, Link, Metadata,
    OutlineItem, OutputIntent, PageBuilder, PdfaLevel, Permissions, PhoneticAlphabet, Rect, Scope, StandardType,
    StructureKid, Target, TextField, TextStyle, View, Widget, XmpProperty,
};
use telchar_file::{IncrementalUpdate, Random, Version};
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
        let found = Document::open(&bytes).unwrap().check_pdfua2();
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

/// Keeps a file for `tools/verify_pdfa.py`, which lets veraPDF check it.
fn keep(name: &str, bytes: &[u8]) {
    if let Some(folder) = std::env::var_os("PDFUA_CASES") {
        std::fs::write(std::path::Path::new(&folder).join(format!("{name}-ua1.pdf")), bytes).unwrap();
    }
}

/// Fills a page with one of everything that has rules of its own.
fn fill_with_everything(doc: &mut DocumentBuilder) {
    use StandardType as T;
    let font = doc.add_font(INTER).unwrap();
    let root = doc.add_element(None, T::Document).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(300.0, 500.0));
    let mut y = 480.0;
    let mut write = |doc: &mut DocumentBuilder, page: &mut PageBuilder, element: ElementId, text: &str| {
        y -= 15.0;
        page.begin_tag(doc, element).unwrap();
        page.draw_text(doc, font, 10.0, 20.0, y, text).unwrap();
        page.end_tag();
        y
    };
    let own = doc.add_namespace("https://example.org/own");
    doc.map_role(own, "Salutation", T::Aside).unwrap();
    for element in [T::Title.into(), T::Heading(1).into(), T::Heading(2).into(), Element::custom(own, "Salutation")] {
        let parent = doc.add_element(Some(root), T::Sect).unwrap();
        let element = doc.add_element(Some(parent), element).unwrap();
        write(doc, &mut page, element, "Überschrift");
    }
    let paragraph = doc.add_element(Some(root), T::P).unwrap();
    write(doc, &mut page, paragraph, "Ein Absatz mit ");
    let strong = doc.add_element(Some(paragraph), T::Strong).unwrap();
    write(doc, &mut page, strong, "wichtigen Worten");
    let link = doc.add_element(Some(paragraph), T::Link).unwrap();
    let y = write(doc, &mut page, link, "Verweis");
    let target = Target::Element { element: root, view: View::Fit };
    let area = Rect::new(20.0, y, 60.0, y + 10.0);
    page.add_tagged_link(doc, link, Link::new(area, target.clone()).with_contents("Zum Anfang")).unwrap();
    for _ in 0..2 {
        let note = doc.add_element(Some(root), T::FENote).unwrap();
        write(doc, &mut page, note, "Eine Fußnote");
    }
    let list = doc.add_element(Some(root), T::L).unwrap();
    let item = doc.add_element(Some(list), T::Li).unwrap();
    let body = doc.add_element(Some(item), T::LBody).unwrap();
    write(doc, &mut page, body, "Punkt");
    let table = doc.add_element(Some(root), T::Table).unwrap();
    for (kind, text) in [(T::Th, "Kopf"), (T::Td, "Wert")] {
        let row = doc.add_element(Some(table), T::Tr).unwrap();
        for _ in 0..2 {
            let mut cell = Element::new(kind);
            if kind == T::Th {
                cell = cell.with_attributes(Attributes::scope(Scope::Column));
            }
            let cell = doc.add_element(Some(row), cell).unwrap();
            write(doc, &mut page, cell, text);
        }
    }
    let figure = doc.add_element(Some(root), Element::new(T::Figure).with_alt("Ein Quadrat")).unwrap();
    page.begin_tag(doc, figure).unwrap();
    page.content().rect(20.0, 20.0, 50.0, 50.0).fill(FillRule::NonZero);
    page.end_tag();
    let style = TextStyle::new(doc.add_field_font(font).unwrap(), 10.0);
    let field = doc.add_field(Field::text("name", TextField::new(style)).with_description("Ihr Name")).unwrap();
    let form = doc.add_element(Some(root), T::Form).unwrap();
    page.add_tagged_widget(doc, form, field, Widget::new(Rect::new(100.0, 20.0, 200.0, 40.0))).unwrap();
    doc.add_page(page).unwrap();
    doc.set_outline(vec![OutlineItem::new("Anfang", target)]);
}

#[test]
fn part_1() {
    let mut doc = DocumentBuilder::pdf_ua1(&metadata()).unwrap();
    fill_with_everything(&mut doc);
    let bytes = doc.finish().unwrap();
    keep("written", &bytes);
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.file().header_version(), Version::PDF_1_7);
    assert_eq!((doc.check(), doc.check_pdfua(), doc.pdfua_part()), (vec![], vec![], Some(1)));
    assert!(doc.check_pdfua2().iter().any(|d| d.message.contains("pdfuaid:part is \"1\", not 2")));
    assert_eq!(doc.xmp().unwrap().unwrap().text("http://www.aiim.org/pdfua/ns/id/", "rev"), None);

    // The structure has no namespaces, and nothing else that is new in PDF 2.0.
    let tree = doc.structure().unwrap().unwrap();
    assert!(tree.elements.iter().all(|e| e.namespace.is_none() && e.standard.is_some()));
    let standard = |name: &str| tree.elements.iter().find(|e| e.name == name).unwrap().standard;
    assert_eq!(standard("Title"), Some(StandardType::P));
    assert_eq!(standard("Strong"), Some(StandardType::Span));
    assert_eq!(standard("Salutation"), Some(StandardType::Div));
    assert_eq!(standard("FENote"), Some(StandardType::Note));
    let ids: Vec<_> = tree.elements.iter().filter(|e| e.name == "FENote").map(|e| e.element_id.clone()).collect();
    assert!(ids.iter().all(Option::is_some) && ids[0] != ids[1]);
    let root = doc.file().get_dictionary(tree.root).unwrap();
    assert!(!root.contains_key("Namespaces"));
    assert_eq!(root.get("RoleMap").unwrap().as_dictionary().unwrap().len(), 4);
    let links = tree.elements.iter().flat_map(|e| &e.kids);
    let links: Vec<_> =
        links.filter_map(|k| if let StructureKid::Object { object, .. } = k { Some(*object) } else { None }).collect();
    let action = doc.file().get_dictionary(links[0]).unwrap();
    let action = action.get("A").unwrap().as_dictionary().unwrap();
    assert!(action.contains_key("D") && !action.contains_key("SD"));
}

#[test]
fn part_1_together_with_pdfa3() {
    let intent = OutputIntent::srgb().unwrap();
    let mut doc = DocumentBuilder::pdf_a(PdfaLevel::A3u, &metadata(), Some(&intent)).unwrap();
    doc.follow_pdf_ua1().unwrap();
    fill_with_everything(&mut doc);
    let bytes = doc.finish().unwrap();
    keep("written-pdfa3", &bytes);
    let doc = Document::open(&bytes).unwrap();
    assert_eq!((doc.check_pdfua1(), doc.check_pdfa(PdfaLevel::A3u)), (vec![], vec![]));
    assert_eq!((doc.pdfua_part(), doc.pdfa_level()), (Some(1), Some(PdfaLevel::A3u)));
}

#[test]
fn what_part_1_refuses() {
    assert!(DocumentBuilder::pdf_ua1(&Metadata { title: None, ..metadata() }).is_err());
    for version in [Version::PDF_2_0, Version { major: 1, minor: 3 }] {
        let mut doc = DocumentBuilder::with_version(version);
        assert!(doc.follow_pdf_ua1().unwrap_err().message.contains("based on PDF 1.7"));
    }
    let mut doc = DocumentBuilder::pdf_ua1(&metadata()).unwrap();
    fill(&mut doc, false);
    assert!(doc.finish().unwrap_err().message.contains("neither tagged nor artifacts"));

    // What the structure of PDF 1.7 cannot say.
    let refused = |change: &dyn Fn(&mut DocumentBuilder, ElementId)| {
        let mut doc = DocumentBuilder::pdf_ua1(&metadata()).unwrap();
        let root = doc.add_element(None, StandardType::Document).unwrap();
        change(&mut doc, root);
        doc.add_page(PageBuilder::new(Rect::from_size(9.0, 9.0))).unwrap();
        doc.finish().unwrap_err().message
    };
    let add = |doc: &mut DocumentBuilder, root, element| doc.add_element(Some(root), element).unwrap();
    let message = refused(&|doc, root| {
        add(doc, root, StandardType::Artifact.into());
    });
    assert!(message.contains("Artifact requires PDF 2.0"), "{message}");
    let message = refused(&|doc, root| {
        add(doc, root, Element::new(StandardType::P).with_phoneme("a", PhoneticAlphabet::Ipa));
    });
    assert!(message.contains("pronunciation of P requires PDF 2.0"), "{message}");
    let message = refused(&|doc, root| {
        add(doc, root, Element::new(StandardType::P).with_ref(root));
    });
    assert!(message.contains("Ref of P requires PDF 2.0"), "{message}");
    let message = refused(&|doc, root| {
        let math = doc.add_namespace(telchar_document::standard::NAMESPACE_MATHML);
        add(doc, root, Element::custom(math, "math"));
    });
    assert!(message.contains("MathML requires PDF 2.0"), "{message}");
    let message = refused(&|doc, root| {
        for (uri, role) in [("https://example.org/a", StandardType::P), ("https://example.org/b", StandardType::Span)] {
            let own = doc.add_namespace(uri);
            doc.map_role(own, "Thing", role).unwrap();
            add(doc, root, Element::custom(own, "Thing"));
        }
    });
    assert!(message.contains("Thing has several roles"), "{message}");
    let message = refused(&|doc, root| {
        let own = doc.add_namespace("https://example.org/a");
        doc.map_role(own, "P", StandardType::Span).unwrap();
        add(doc, root, Element::custom(own, "P"));
    });
    assert!(message.contains("P is a standard type"), "{message}");
    let mut old = DocumentBuilder::with_version(Version { major: 1, minor: 3 });
    fill(&mut old, true);
    assert!(old.finish().unwrap_err().message.contains("requires PDF 1.4"));
}

#[test]
fn without_claim_the_version_decides() {
    let file = |version| {
        let mut doc = DocumentBuilder::with_version(version);
        fill(&mut doc, true);
        doc.finish().unwrap()
    };
    for (version, part) in [(Version::PDF_1_7, "PDF/UA-1"), (Version::PDF_2_0, "PDF/UA-2")] {
        let bytes = file(version);
        let found = Document::open(&bytes).unwrap().check_pdfua();
        assert!(found.iter().any(|d| d.clause.starts_with(part)), "{found:?}");
    }
}

/// Assistive technology shall be able to read encrypted files: bit 10 of `P`.
#[test]
fn encrypted_files() {
    let found = |bytes: &[u8]| Document::open(bytes).unwrap().check_pdfua1();
    // The key does not depend on `P` in files for PDF 2.0.
    let mut doc = DocumentBuilder::pdf_ua2(&metadata()).unwrap();
    fill(&mut doc, true);
    doc.set_encryption(
        Encryption::new("", "owner").with_permissions(Permissions::NONE).with_random(Random::from_seed(b"pdfua")),
    )
    .unwrap();
    let mut bytes = doc.finish().unwrap();
    let is_about_encryption = |bytes: &[u8]| found(bytes).iter().any(|d| d.message.contains("bit 10 of P"));
    assert!(!is_about_encryption(&bytes));
    let at = bytes.windows(4).position(|w| w == b"/P -").unwrap() + 4;
    let end = at + bytes[at..].iter().position(|b| !b.is_ascii_digit()).unwrap();
    let permissions: i64 = std::str::from_utf8(&bytes[at..end]).unwrap().parse().unwrap();
    let altered = (permissions + 512).to_string().into_bytes();
    assert_eq!(altered.len(), end - at, "the positions of other objects shall not change");
    bytes.splice(at..end, altered);
    assert!(is_about_encryption(&bytes));
}
