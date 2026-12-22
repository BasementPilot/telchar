#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Outlines, destinations, name/number trees, page labels and links
//! (7.9.6, 7.9.7, 12.3, 12.4.2, 12.5.6.5, 12.6.4).

use telchar_document::{
    Destination, Document, DocumentBuilder, LabelStyle, OutlineItem, PageBuilder, PageLabel, Rect, Target, View,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{Dictionary, Object, PdfString};

fn dest(page: usize) -> Target {
    Target::Destination(Destination { page, view: View::Fit })
}

fn document() -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    for i in 0..9 {
        let mut p = PageBuilder::new(Rect::a5());
        if i == 0 {
            p.add_link(Rect::new(10.0, 10.0, 100.0, 30.0), dest(8))
                .add_link(Rect::new(10.0, 40.0, 100.0, 60.0), Target::Named("chapter-2".into()))
                .add_link(Rect::new(10.0, 70.0, 100.0, 90.0), Target::Uri("https://example.org/Grüße".into()));
        }
        doc.add_page(p).unwrap();
    }
    let mut closed = OutlineItem::new("Chapter 2", Target::Named("chapter-2".into()))
        .with_child(OutlineItem::new("2.1", dest(6)))
        .with_child(OutlineItem::new("2.2", dest(7)));
    closed.open = false;
    let mut first = OutlineItem::new("Kapitel 1 — Einführung", dest(4)).with_child(OutlineItem::new("1.1", dest(5)));
    first.bold = true;
    first.color = Some([0.8, 0.1, 0.1]);
    doc.set_outline(vec![OutlineItem::new("Front matter", dest(0)), first, closed]);
    doc.add_named_destination(
        "chapter-2",
        Destination { page: 6, view: View::Xyz { left: Some(0.0), top: Some(595.0), zoom: None } },
    );
    // 12.4.2 example: i, ii, iii, iv, 1, 2, A-8, A-9, A-10.
    doc.add_page_labels(0, PageLabel { style: Some(LabelStyle::LowerRoman), prefix: None, start: 1 });
    doc.add_page_labels(4, PageLabel { style: Some(LabelStyle::Decimal), prefix: None, start: 1 });
    doc.add_page_labels(6, PageLabel { style: Some(LabelStyle::Decimal), prefix: Some("A-".into()), start: 8 });
    doc.finish().unwrap()
}

#[test]
fn navigation_round_trip() {
    let bytes = document();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let pages = d.pages().unwrap();
    // Outline: three top-level items; Count = 3 + 1 (open child) + 0 (closed).
    let outline = d.outline().unwrap();
    assert_eq!(
        outline.iter().map(|o| o.title.as_str()).collect::<Vec<_>>(),
        vec!["Front matter", "Kapitel 1 — Einführung", "Chapter 2"]
    );
    assert_eq!(outline[1].count, Some(1));
    assert_eq!(outline[2].count, Some(-2), "closed items have negative Count");
    let root = d.file().get_dictionary(d.catalog().get_reference("Outlines").unwrap()).unwrap();
    assert_eq!(root.get_integer("Count"), Some(4));
    let first = d.file().get_dictionary(outline[1].id).unwrap();
    assert_eq!(first.get_integer("F"), Some(2), "bold");
    let Some(Object::Array(target)) = &outline[0].target else { panic!() };
    assert_eq!(target[0], Object::Reference(pages[0].id));
    // Named destinations.
    let named = d.named_destinations().unwrap();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].0, b"chapter-2");
    // Page labels.
    let labels = d.page_labels().unwrap().unwrap();
    assert_eq!(labels, vec!["i", "ii", "iii", "iv", "1", "2", "A-8", "A-9", "A-10"]);
    // Links.
    let links = d.links(&pages[0]).unwrap();
    assert_eq!(links.len(), 3);
    let Some(Object::Array(goto)) = &links[0].target else { panic!() };
    assert_eq!(goto[0], Object::Reference(pages[8].id));
    assert_eq!(links[1].target, Some(Object::String(PdfString::literal(b"chapter-2".to_vec()))));
    let Some(Object::Dictionary(uri)) = &links[2].target else { panic!() };
    assert_eq!(uri.get_name("S").unwrap(), "URI");
    assert_eq!(
        uri.get("URI"),
        Some(&Object::String(PdfString::literal(b"https://example.org/Gr%C3%BC%C3%9Fe".to_vec())))
    );
}

#[test]
fn names_of_destinations_are_text() {
    for name in ["plain", "Übersicht", "目次", ""] {
        let mut doc = DocumentBuilder::new();
        let mut page = PageBuilder::new(Rect::a5());
        page.add_link(Rect::new(10.0, 10.0, 100.0, 30.0), Target::Named(name.into()));
        doc.add_page(page).unwrap();
        doc.add_named_destination(name, Destination { page: 0, view: View::Fit });
        let bytes = doc.finish().unwrap();
        let d = Document::open(&bytes).unwrap();
        let Some(Object::String(target)) = &d.links(&d.pages().unwrap()[0]).unwrap()[0].target else { panic!() };
        assert_eq!(d.named_destinations().unwrap()[0].0, target.as_bytes(), "{name}");
    }
}

#[test]
fn large_name_trees_have_limits() {
    let mut doc = DocumentBuilder::new();
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    for i in 0..200 {
        doc.add_named_destination(&format!("dest-{i:04}"), Destination { page: 0, view: View::Fit });
    }
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let named = d.named_destinations().unwrap();
    assert_eq!(named.len(), 200);
    assert!(named.windows(2).all(|w| w[0].0 < w[1].0), "sorted");
    let names = d.file().resolve(d.catalog().get("Names").unwrap()).unwrap();
    let tree = d.file().get_dictionary(names.as_dictionary().unwrap().get_reference("Dests").unwrap()).unwrap();
    assert!(tree.contains_key("Kids") && !tree.contains_key("Limits"), "root has Kids, no Limits");
}

#[test]
fn builder_validation() {
    let mut doc = DocumentBuilder::new();
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    doc.add_page_labels(1, PageLabel { style: Some(LabelStyle::Decimal), prefix: None, start: 1 });
    assert!(doc.finish().is_err(), "labels must start at page 0");
    let mut doc = DocumentBuilder::new();
    let mut p = PageBuilder::new(Rect::a5());
    p.add_link(Rect::new(0.0, 0.0, 1.0, 1.0), dest(5));
    doc.add_page(p).unwrap();
    assert!(doc.finish().is_err(), "link to a missing page");
    let mut doc = DocumentBuilder::new();
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    let mut item = OutlineItem::new("x", dest(0));
    item.color = Some([2.0, 0.0, 0.0]);
    doc.set_outline(vec![item]);
    assert!(doc.finish().is_err(), "colour out of range");
}

#[test]
fn outlines_that_are_nested_too_deeply_are_an_error() {
    let of_depth = |depth: usize| {
        let nested = (1..depth)
            .fold(OutlineItem::new("last", dest(0)), |item, _| OutlineItem::new("above", dest(0)).with_child(item));
        let mut doc = DocumentBuilder::new();
        doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
        doc.set_outline(vec![nested]);
        doc.finish()
    };
    // What can be written can also be read.
    assert_eq!(Document::open(&of_depth(256).unwrap()).unwrap().check(), vec![]);
    assert!(of_depth(257).unwrap_err().message.contains("too deep"));
}

/// Hand-built broken outline: wrong Prev and wrong Count.
#[test]
fn outline_diagnostics() {
    let mut w = FileWriter::new(Version::PDF_2_0);
    let pages = w.add(
        Dictionary::new().with("Type", Object::name("Pages")).with("Kids", Object::Array(vec![])).with("Count", 0),
    );
    let outlines = w.reserve();
    let a = w.reserve();
    let b = w.reserve();
    w.set(outlines, Dictionary::new().with("First", a).with("Last", b).with("Count", 5)).unwrap();
    w.set(
        a,
        Dictionary::new().with("Title", PdfString::literal(b"A".to_vec())).with("Parent", outlines).with("Next", b),
    )
    .unwrap();
    w.set(
        b,
        Dictionary::new().with("Title", PdfString::literal(b"B".to_vec())).with("Parent", outlines).with("Prev", a),
    )
    .unwrap();
    let root =
        w.add(Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages).with("Outlines", outlines));
    let bytes = w.write(&TrailerInfo { root, info: None }).unwrap();
    let d = Document::open(&bytes).unwrap();
    assert!(d.outline().unwrap_err().message.contains("Count"));
    assert!(d.check().iter().any(|x| x.clause == "12.3.3"));

    // Unsorted name tree keys.
    let mut w = FileWriter::new(Version::PDF_2_0);
    let pages = w.add(
        Dictionary::new().with("Type", Object::name("Pages")).with("Kids", Object::Array(vec![])).with("Count", 0),
    );
    let tree = Dictionary::new().with(
        "Names",
        Object::Array(vec![
            PdfString::literal(b"b".to_vec()).into(),
            Object::Null,
            PdfString::literal(b"a".to_vec()).into(),
            Object::Null,
        ]),
    );
    let root = w.add(
        Dictionary::new()
            .with("Type", Object::name("Catalog"))
            .with("Pages", pages)
            .with("Names", Dictionary::new().with("Dests", tree)),
    );
    let bytes = w.write(&TrailerInfo { root, info: None }).unwrap();
    assert!(Document::open(&bytes).unwrap().check().iter().any(|x| x.clause == "7.9.6"));
}

#[test]
fn catalog_entries_do_not_replace_navigation() {
    for key in ["Outlines", "PageLabels"] {
        let mut doc = DocumentBuilder::new();
        doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
        doc.set_outline(vec![OutlineItem::new("One", dest(0))]);
        doc.add_page_labels(0, PageLabel { style: None, prefix: Some("A".into()), start: 1 });
        doc.set_catalog_entry(key, Dictionary::new()).unwrap();
        assert!(doc.finish().unwrap_err().message.contains(key));
    }
}

/// Page labels with the largest numbers.
#[test]
fn labels_with_large_numbers() {
    let document = |style, start| {
        let mut doc = DocumentBuilder::new();
        for _ in 0..3 {
            doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
        }
        doc.add_page_labels(0, PageLabel { style: Some(style), prefix: None, start });
        doc.finish().unwrap()
    };
    let bytes = document(LabelStyle::Decimal, u32::MAX - 1);
    let labels = Document::open(&bytes).unwrap().page_labels().unwrap().unwrap();
    assert_eq!(labels[..2], ["4294967294", "4294967295"]);
    // 165 million letters for each page.
    let bytes = document(LabelStyle::LowerLetters, u32::MAX - 9);
    let error = Document::open(&bytes).unwrap().page_labels().unwrap_err();
    assert_eq!(error.kind, telchar_syntax::ErrorKind::LimitExceeded);
    assert_eq!(LabelStyle::UpperLetters.format(0), "");
}
