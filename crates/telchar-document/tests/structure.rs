#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Logical structure and tagged PDF (14.6 to 14.9, Annex L, ISO/TS 32005) and
//! the WTPDF checks.

use telchar_document::{
    Artifact, AttachedFile, Attributes, Document, DocumentBuilder, Element, ElementId, Field, FileAttachment, FillRule,
    Layout, Link, ListNumbering, Metadata, NoteType, OutlineItem, PageBuilder, Placement, PrintRole, PrintState, Rect,
    Scope, StandardType as T, StructureKid, StructureTree, TableAttributes, Target, TextField, TextStyle, View, Widget,
    WtpdfLevel, XrefMode, standard::NAMESPACE_MATHML, standard::NAMESPACE_PDF_2_0,
};
use telchar_file::Version;
use telchar_syntax::{Dictionary, Object};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn builder() -> DocumentBuilder {
    let mut doc = DocumentBuilder::new();
    // Plain text output, so that tests can tamper with it.
    doc.set_compress(false);
    doc.set_xref_mode(XrefMode::Table).unwrap();
    doc
}

fn page() -> PageBuilder {
    PageBuilder::new(Rect::a5())
}

/// Paints a square as a content item of `e`.
fn mark(doc: &mut DocumentBuilder, p: &mut PageBuilder, e: ElementId) {
    p.begin_tag(doc, e).unwrap();
    p.content().rect(10.0, 10.0, 5.0, 5.0).fill(FillRule::NonZero);
    p.end_tag();
}

fn metadata(doc: &mut DocumentBuilder) {
    let m = Metadata { title: Some("T".into()), language: Some("en".into()), ..Metadata::default() };
    doc.set_metadata(&m).unwrap();
    doc.set_display_doc_title();
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn tree(bytes: &[u8]) -> StructureTree {
    Document::open(bytes).unwrap().structure().unwrap().unwrap()
}

fn check(bytes: &[u8]) -> Vec<String> {
    Document::open(bytes).unwrap().check().iter().map(ToString::to_string).collect()
}

fn wtpdf(bytes: &[u8], level: WtpdfLevel) -> Vec<String> {
    Document::open(bytes).unwrap().check_wtpdf(level).iter().map(ToString::to_string).collect()
}

/// Two pages; a paragraph continues on the second one and has a link.
fn sample() -> Vec<u8> {
    let mut doc = builder();
    metadata(&mut doc);
    let root = doc.add_element(None, T::Document).unwrap();
    let h = doc.add_element(Some(root), T::Heading(1)).unwrap();
    let para = doc.add_element(Some(root), Element::new(T::P).with_language("de")).unwrap();
    let mut p1 = page();
    mark(&mut doc, &mut p1, h);
    mark(&mut doc, &mut p1, para);
    let link = doc.add_element(Some(para), T::Link).unwrap();
    let mut p2 = page();
    mark(&mut doc, &mut p2, link);
    let target = Link {
        areas: vec![Rect::new(1.0, 1.0, 5.0, 5.0), Rect::new(1.0, 6.0, 9.0, 9.0)],
        ..Link::new(Rect::new(0.0, 0.0, 10.0, 10.0), Target::element(h)).with_contents("Back")
    };
    p2.add_tagged_link(&mut doc, link, target).unwrap();
    mark(&mut doc, &mut p2, para);
    doc.add_page(p1).unwrap();
    doc.add_page(p2).unwrap();
    doc.add_named_element("start", h, View::Fit);
    doc.set_outline(vec![OutlineItem::new("H", Target::element(h))]);
    doc.finish().unwrap()
}

#[test]
fn round_trip() {
    let bytes = sample();
    assert_eq!(check(&bytes), Vec::<String>::new());
    assert_eq!(wtpdf(&bytes, WtpdfLevel::Accessibility), Vec::<String>::new());
    let d = Document::open(&bytes).unwrap();
    assert!(d.is_tagged().unwrap());
    let pages = d.pages().unwrap();
    let t = tree(&bytes);
    let names: Vec<(&str, usize)> = t.elements.iter().enumerate().map(|(i, e)| (e.name.as_str(), t.depth(i))).collect();
    assert_eq!(names, vec![("Document", 0), ("H1", 1), ("P", 1), ("Link", 2)]);
    assert_eq!(t.elements[1].standard, Some(T::Heading(1)));
    assert_eq!(t.elements[1].namespace.as_deref(), Some(NAMESPACE_PDF_2_0));
    assert_eq!(t.elements[2].language.as_deref(), Some("de"));
    // Logical order: content on page 1, the link, content on page 2.
    let content = |page: usize, mcid| StructureKid::Content { page: pages[page].id, stream: None, owner: None, mcid };
    assert_eq!(t.elements[2].kids, vec![content(0, 1), StructureKid::Element(3), content(1, 1)]);
    let StructureKid::Object { object, .. } = t.elements[3].kids[1] else { panic!("{:?}", t.elements[3]) };
    let annotation = d.file().get_dictionary(object).unwrap();
    assert_eq!(annotation.get_array("QuadPoints").unwrap().len(), 16);
    assert!(annotation.contains_key("Contents"));
    // 12.3.2.3: structure destination next to the page destination.
    let action = annotation.get_dictionary("A").unwrap();
    assert_eq!(action.get_array("SD").unwrap()[0].as_reference(), t.elements[1].id);
    assert_eq!(action.get_array("D").unwrap()[0].as_reference(), Some(pages[0].id));
    let named = d.named_destinations().unwrap();
    assert!(named[0].1.as_dictionary().unwrap().contains_key("SD"));
    assert_eq!(pages[1].dict.get_name("Tabs").map(|n| n.as_bytes().to_vec()), Some(b"S".to_vec()));
    assert!(!pages[0].dict.contains_key("Tabs"));
}

/// Untagged output is unchanged by the feature.
#[test]
fn untagged_documents() {
    let mut doc = builder();
    let mut p = page();
    p.add_link(Rect::new(0.0, 0.0, 1.0, 1.0), Target::Uri("https://example.org".into()));
    doc.add_page(p).unwrap();
    let bytes = doc.finish().unwrap();
    let s = text(&bytes);
    for key in ["StructTreeRoot", "MarkInfo", "Tabs", "StructParent"] {
        assert!(!s.contains(key), "{key}");
    }
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.structure().unwrap(), None);
    assert!(!d.is_tagged().unwrap());
    assert!(wtpdf(&bytes, WtpdfLevel::Reuse).iter().any(|m| m.contains("WTPDF 6.2")));
}

#[test]
fn attributes_and_identifiers() {
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let table = doc.add_element(
        Some(root),
        Element::new(T::Table).with_attributes(Attributes::Table(TableAttributes {
            summary: Some("S".into()),
            ..TableAttributes::default()
        })),
    );
    let tr = doc.add_element(Some(table.unwrap()), T::Tr).unwrap();
    let th = doc.add_element(Some(tr), Element::new(T::Th).with_attributes(Attributes::scope(Scope::Column))).unwrap();
    let headers = TableAttributes { headers: vec![th], row_span: Some(1), ..TableAttributes::default() };
    doc.add_element(Some(tr), Element::new(T::Td).with_attributes(Attributes::Table(headers))).unwrap();
    let first = doc.add_element(Some(root), Element::new(T::L).with_attributes(Attributes::list(ListNumbering::Disc)));
    let continued = Attributes::List { numbering: None, continued_from: Some(first.unwrap()) };
    let mut second = Element::new(T::L).with_attributes(continued);
    second.id = Some("e3".into()); // collides with the generated identifier of the TH
    doc.add_element(Some(root), second).unwrap();
    let custom =
        Attributes::Custom { owner: "ARIA-1.1".into(), entries: Dictionary::new().with("role", Object::name("note")) };
    doc.add_element(
        Some(root),
        Element::new(T::P).with_attributes(custom).with_attributes(Attributes::from(Layout::default())),
    )
    .unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(check(&bytes), Vec::<String>::new());
    let t = tree(&bytes);
    let by = |n: &str| t.elements.iter().filter(|e| e.name == n).collect::<Vec<_>>();
    let id = by("TH")[0].element_id.clone().unwrap();
    assert_ne!(id, b"e3");
    let headers = by("TD")[0].attribute("Table", "Headers").unwrap().as_array().unwrap();
    assert!(matches!(&headers[0], Object::String(s) if s.as_bytes() == id));
    assert!(matches!(by("L")[1].attribute("List", "ContinuedFrom"), Some(Object::String(_))));
    assert_eq!(by("L")[1].attribute("List", "ContinuedList"), Some(&Object::Boolean(true)));
    assert!(by("P")[0].attribute("ARIA-1.1", "role").is_some());
    assert_eq!(by("P")[0].attribute("Table", "role"), None);
}

#[test]
fn custom_types_are_role_mapped() {
    let mut doc = builder();
    let ns = doc.add_namespace("https://example.org/ns");
    assert_eq!(ns, doc.add_namespace("https://example.org/ns"));
    doc.map_role(ns, "Recipe", T::Sect).unwrap();
    doc.map_role(ns, "Contents", T::Toc).unwrap(); // PDF 1.7 namespace
    let math = doc.add_namespace(NAMESPACE_MATHML);
    let root = doc.add_element(None, T::Document).unwrap();
    let recipe = doc.add_element(Some(root), Element::custom(ns, "Recipe")).unwrap();
    let formula = doc.add_element(Some(recipe), T::Formula).unwrap();
    doc.add_element(Some(formula), Element::custom(math, "math")).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(check(&bytes), Vec::<String>::new());
    let t = tree(&bytes);
    assert_eq!((t.elements[1].name.as_str(), t.elements[1].standard), ("Recipe", Some(T::Sect)));
    assert_eq!(t.elements[3].standard, None);
    assert_eq!(t.elements[3].namespace.as_deref(), Some(NAMESPACE_MATHML));

    let mut doc = builder();
    let pdf = doc.add_namespace(NAMESPACE_PDF_2_0);
    assert!(doc.map_role(pdf, "X", T::P).is_err());
    // A custom type without role mapping.
    let ns = doc.add_namespace("urn:x");
    let root = doc.add_element(None, T::Document).unwrap();
    doc.add_element(Some(root), Element::custom(ns, "Y")).unwrap();
    doc.add_page(page()).unwrap();
    assert!(doc.finish().unwrap_err().to_string().contains("not role mapped"));
}

/// Every way to build an invalid structure is an error, not a bad file.
#[test]
fn writer_errors() {
    type Case = (&'static str, fn(&mut DocumentBuilder, ElementId));
    let cases: [Case; 13] = [
        ("shall not occur", |d, r| {
            d.add_element(Some(r), T::Li).unwrap();
        }),
        ("shall not occur", |d, r| {
            let mut p = page();
            mark(d, &mut p, r); // content directly in Document
            d.add_page(p).unwrap();
        }),
        ("not added", |d, r| {
            let e = d.add_element(Some(r), T::P).unwrap();
            mark(d, &mut page(), e);
        }),
        ("not unique", |d, r| {
            for _ in 0..2 {
                let e = d.add_element(Some(r), T::P).unwrap();
                d.element_mut(e).unwrap().id = Some("x".into());
            }
        }),
        ("managed by the builder", |d, _| d.set_catalog_entry("MarkInfo", Dictionary::new()).unwrap()),
        ("ListNumbering|List attribute", |d, r| {
            d.add_element(Some(r), Element::new(T::P).with_attributes(Attributes::list(ListNumbering::Disc))).unwrap();
        }),
        ("Scope", |d, r| {
            d.add_element(Some(r), Element::new(T::P).with_attributes(Attributes::scope(Scope::Row))).unwrap();
        }),
        ("NoteType", |d, r| {
            d.add_element(Some(r), Element::new(T::P).with_attributes(Attributes::Note(NoteType::None))).unwrap();
        }),
        ("BBox", |d, r| {
            let b = Attributes::bbox(Rect::a5());
            d.add_element(Some(r), Element::new(T::P).with_attributes(b)).unwrap();
        }),
        ("Height", |d, r| {
            let l = Layout { placement: Some(Placement::Block), ..Layout::default() };
            d.add_element(Some(r), Element::new(T::Figure).with_attributes(Attributes::from(l))).unwrap();
        }),
        ("at least 1", |d, r| {
            let t = d.add_element(Some(r), T::Table).unwrap();
            let tr = d.add_element(Some(t), T::Tr).unwrap();
            let a = TableAttributes { col_span: Some(0), ..TableAttributes::default() };
            d.add_element(Some(tr), Element::new(T::Td).with_attributes(Attributes::Table(a))).unwrap();
        }),
        ("reserved", |d, r| {
            let a = Attributes::Custom { owner: "X".into(), entries: Dictionary::new().with("O", 1) };
            d.add_element(Some(r), Element::new(T::P).with_attributes(a)).unwrap();
        }),
        ("inside its rectangle", |d, r| {
            let para = d.add_element(Some(r), T::P).unwrap();
            let l = d.add_element(Some(para), T::Link).unwrap();
            let mut p = page();
            let mut link = Link::new(Rect::new(0.0, 0.0, 9.0, 9.0), Target::element(r));
            link.areas.push(Rect::new(0.0, 0.0, 10.0, 9.0));
            p.add_tagged_link(d, l, link).unwrap();
            d.add_page(p).unwrap();
        }),
    ];
    for (i, (expected, build)) in cases.iter().enumerate() {
        let mut doc = builder();
        let root = doc.add_element(None, T::Document).unwrap();
        build(&mut doc, root);
        doc.add_page(page()).unwrap();
        let e = doc.finish().expect_err(expected).to_string();
        assert!(expected.split('|').any(|x| e.contains(x)), "case {i}: {e}");
    }
}

#[test]
fn immediate_errors() {
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let para = doc.add_element(Some(root), T::P).unwrap();
    let figure = doc.add_element(Some(root), T::Figure).unwrap();
    assert!(doc.add_element(Some(root), T::Heading(0)).is_err());
    // Handles of another document.
    let mut other = builder();
    assert!(other.add_element(Some(para), T::P).is_err());
    assert!(page().begin_tag(&mut other, para).is_err());
    let mut p = page();
    p.begin_tag(&mut doc, para).unwrap();
    assert!(p.begin_tag(&mut doc, para).is_err(), "nested content items");
    p.end_tag();
    p.content().begin_artifact(&Artifact::layout());
    assert!(p.begin_tag(&mut doc, para).is_err(), "real content in an artifact");
    p.content().end_marked_content().begin_text();
    assert!(p.begin_tag(&mut doc, figure).is_err(), "figure in a text object");
    p.content().end_text().move_to(0.0, 0.0);
    assert!(p.begin_tag(&mut doc, para).is_err(), "inside a path");
    let link = Link::new(Rect::a5(), Target::element(root));
    assert!(page().add_tagged_link(&mut doc, para, link).is_err(), "link in P");
    // A failed call leaves no content item behind.
    let mut p = page();
    p.end_tag();
    assert!(doc.add_page(p).is_err(), "end_tag without begin_tag");

    let mut doc = DocumentBuilder::with_version(Version::parse(b"1.3").unwrap());
    doc.add_element(None, T::Document).unwrap();
    doc.add_page(page()).unwrap();
    assert!(doc.finish().unwrap_err().to_string().contains("PDF 1.4"));
}

/// Replaces the first occurrence of `from` by `to` of the same length, so
/// that offsets stay valid, and returns the diagnostics.
fn tampered(from: &str, to: &str) -> Vec<String> {
    assert_eq!(from.len(), to.len());
    let mut bytes = sample();
    let at = bytes.windows(from.len()).position(|w| w == from.as_bytes()).unwrap_or_else(|| panic!("no {from}"));
    bytes[at..at + to.len()].copy_from_slice(to.as_bytes());
    check(&bytes)
}

#[test]
fn reader_diagnostics() {
    let bytes = sample();
    let t = tree(&bytes);
    let document = t.elements[0].id.unwrap().number;
    assert!((2..10).contains(&document));
    let cases: Vec<(String, String, &str)> = vec![
        (format!("/P {document} 0 R"), "/P 1 0 R".into(), "shall refer to its parent"),
        ("/Type /StructTreeRoot".into(), "/Type /StructTreeRoof".into(), "shall have Type StructTreeRoot"),
        // Content stream: MCID 0 becomes 7, so the structure refers to nothing.
        ("/H1 <</MCID 0>>".into(), "/H1 <</MCID 7>>".into(), "no marked content with MCID 0"),
        ("/P <</MCID 1>>".into(), "/P <</MCID 0>>".into(), "is not unique in the content"),
        ("/StructParents 0".into(), "/StructParents 9".into(), "parent tree does not lead from MCID"),
        ("/StructParent 2".into(), "/StructParent 9".into(), "parent tree does not lead from object"),
        ("/S /H1".into(), "/S /Hx".into(), "neither standard nor role mapped"),
        ("/S /H1".into(), "/S /LI".into(), "LI shall not occur in Document"),
        ("/ParentTreeNextKey 3".into(), "/ParentTreeNextKey 1".into(), "ParentTreeNextKey"),
        ("/Type /Namespace /NS".into(), "/Type /Namespace /NX".into(), "shall have a text string NS"),
    ];
    for (from, to, expected) in cases {
        let found = tampered(&from, &to);
        assert!(found.iter().any(|m| m.contains(expected)), "{from} -> {to}: {found:?}");
    }
}

/// An element reachable twice (here: a cycle) is reported, not followed.
#[test]
fn cyclic_structure() {
    let t = tree(&sample());
    let (doc, link) = (t.elements[0].id.unwrap().number, t.elements[3].id.unwrap().number);
    let from = format!("{link} 0 R <</Type /MCR");
    let found = tampered(&from, &from.replacen(&link.to_string(), &doc.to_string(), 1));
    assert!(found.iter().any(|m| m.contains("more than once")), "{found:?}");
}

/// Builds a small document around `build` and returns the WTPDF findings.
fn findings(level: WtpdfLevel, build: impl FnOnce(&mut DocumentBuilder, ElementId, &mut PageBuilder)) -> Vec<String> {
    let mut doc = builder();
    metadata(&mut doc);
    let root = doc.add_element(None, T::Document).unwrap();
    let mut p = page();
    build(&mut doc, root, &mut p);
    doc.add_page(p).unwrap();
    wtpdf(&doc.finish().unwrap(), level)
}

/// Attachments of pages, in the right and in a wrong element, and without
/// a relationship.
#[test]
fn wtpdf_file_annotations() {
    let mut doc = builder();
    metadata(&mut doc);
    let root = doc.add_element(None, T::Document).unwrap();
    let element = doc.add_element(Some(root), T::Annot).unwrap();
    let file = doc.add_file(&AttachedFile::embedded("a", "")).unwrap();
    let mut p = page();
    p.add_tagged_file_attachment(&mut doc, element, FileAttachment::new(Rect::from_size(9.0, 9.0), file)).unwrap();
    doc.add_page(p).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(wtpdf(&bytes, WtpdfLevel::Accessibility), Vec::<String>::new());
    for (from, to, clause) in
        [("/AFRelationship", "/AfRelationship", "8.9.2.4.10"), ("/S /Annot", "/S /Aside", "8.9.2.3")]
    {
        let at = bytes.windows(from.len()).position(|w| w == from.as_bytes()).unwrap();
        let mut changed = bytes.clone();
        changed[at..at + from.len()].copy_from_slice(to.as_bytes());
        let found = wtpdf(&changed, WtpdfLevel::Accessibility);
        assert!(found.iter().any(|m| m.contains(&format!("WTPDF {clause}:"))), "{found:?}");
    }
}

/// A tagged form with a labelled and an otherwise described widget, a
/// signature field, and a form field that is only printed.
#[test]
fn tagged_forms() {
    let mut doc = builder();
    metadata(&mut doc);
    let font = doc.add_font(INTER).unwrap();
    let field_font = doc.add_field_font(font).unwrap();
    let root = doc.add_element(None, T::Document).unwrap();
    let mut p = page();
    let name = Field::text("name", TextField::new(TextStyle::new(field_font, 10.0))).with_description("Your name");
    let name = doc.add_field(name).unwrap();
    let news = doc.add_field(Field::check_box("news", false)).unwrap();
    let form = doc.add_element(Some(root), T::Form).unwrap();
    let label = doc.add_element(Some(form), T::Lbl).unwrap();
    p.begin_tag(&mut doc, label).unwrap();
    p.draw_text(&mut doc, font, 10.0, 10.0, 40.0, "Name").unwrap();
    p.end_tag();
    let rect = Rect::new(50.0, 35.0, 90.0, 50.0);
    p.add_tagged_widget(&mut doc, form, name, Widget::new(rect)).unwrap();
    let second = doc.add_element(Some(root), T::Form).unwrap();
    let described = Widget::new(Rect::new(10.0, 10.0, 20.0, 20.0)).with_contents("Send me news");
    p.add_tagged_widget(&mut doc, second, news, described.clone()).unwrap();
    let signature = doc.add_element(Some(root), T::Form).unwrap();
    p.add_tagged_signature_field(
        &mut doc,
        signature,
        "sign",
        Rect::new(50.0, 10.0, 90.0, 30.0),
        Some("Signature"),
        None,
    )
    .unwrap();
    // Invisible widgets are artifacts.
    p.add_signature_field(&mut doc, "later", Rect::new(0.0, 0.0, 0.0, 0.0), None).unwrap();
    let printed = Attributes::PrintField {
        role: PrintRole::CheckBox,
        checked: Some(PrintState::Neutral),
        description: Some("Paper only".into()),
    };
    let printed = doc.add_element(Some(root), Element::new(T::Form).with_attributes(printed)).unwrap();
    mark(&mut doc, &mut p, printed);

    // Failed calls have no effect.
    assert!(p.add_tagged_widget(&mut doc, second, name, described.clone()).is_err(), "two widgets in a Form");
    assert!(p.add_tagged_widget(&mut doc, label, name, described).is_err(), "not a Form");
    assert!(p.add_tagged_widget(&mut doc, printed, name, Widget::new(Rect::from_size(0.0, 0.0))).is_err());
    doc.add_page(p).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(check(&bytes), Vec::<String>::new());
    assert_eq!(wtpdf(&bytes, WtpdfLevel::Accessibility), Vec::<String>::new());
    let t = tree(&bytes);
    let forms: Vec<_> = t.elements.iter().filter(|e| e.name == "Form").collect();
    assert_eq!(forms.len(), 4);
    assert_eq!(forms[3].attribute("PrintField", "Role"), Some(&Object::name("cb")));
    assert_eq!(forms[3].attribute("PrintField", "Checked"), Some(&Object::name("neutral")));

    for (from, to, clause) in [
        ("/Contents (Send", "/Kontents (Send", "8.10.2.3"),
        ("/S /Form", "/S /Part", "8.10.1"),
        ("/SigFlags 1", "/XFA (abcd)", "8.10.1"),
        ("/TU (Your name)", "/RV (Your name)", "8.10.3.3"),
        ("/Rect [10 10 20 20]", "/Rect [10 10 10 10]", "8.9.2.4.13"),
    ] {
        let at = bytes.windows(from.len()).position(|w| w == from.as_bytes()).expect(from);
        let mut changed = bytes.clone();
        changed[at..at + from.len()].copy_from_slice(to.as_bytes());
        let found = wtpdf(&changed, WtpdfLevel::Accessibility);
        assert!(found.iter().any(|m| m.contains(&format!("WTPDF {clause}:"))), "{from}: {found:?}");
    }

    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let wrong = Attributes::PrintField { role: PrintRole::Text, checked: Some(PrintState::On), description: None };
    doc.add_element(Some(root), Element::new(T::Form).with_attributes(wrong)).unwrap();
    doc.add_page(page()).unwrap();
    assert!(doc.finish().is_err(), "Checked is for buttons");
}

#[test]
fn wtpdf_rules() {
    use WtpdfLevel::{Accessibility as A, Reuse as R};
    assert_eq!(findings(A, |_, _, _| {}), Vec::<String>::new());
    let one = |level, clause: &str, build: fn(&mut DocumentBuilder, ElementId, &mut PageBuilder)| {
        let found = findings(level, build);
        assert!(found.len() == 1 && found[0].contains(clause), "{clause}: {found:?}");
    };
    one(A, "8.3.1", |_, _, p| {
        p.content().rect(0.0, 0.0, 1.0, 1.0).fill(FillRule::NonZero);
    });
    one(A, "8.2.5.28.2", |d, r, _| {
        d.add_element(Some(r), T::Figure).unwrap();
    });
    one(A, "8.14.1", |d, _, _| {
        for (name, description) in [("a", "The data"), ("b", "")] {
            let file = AttachedFile::embedded(name, "").with_description(description);
            let file = d.add_file(&file).unwrap();
            d.attach_file(name, file).unwrap();
        }
    });
    assert_eq!(
        findings(R, |d, r, _| {
            d.add_element(Some(r), T::Figure).unwrap();
        }),
        Vec::<String>::new()
    );
    one(A, "8.2.5.12", |d, r, _| {
        d.add_element(Some(r), T::H).unwrap();
    });
    one(A, "8.6", |d, r, _| {
        d.add_element(Some(r), Element::new(T::P).with_title("\u{E000}")).unwrap();
    });
    one(A, "8.2.5.14.1", |d, r, _| {
        d.add_element(Some(r), T::FENote).unwrap();
    });
    one(A, "8.2.5.8", |d, r, _| {
        let toc = d.add_element(Some(r), T::Toc).unwrap();
        d.add_element(Some(toc), T::Toci).unwrap();
    });
    one(A, "8.2.5.25", |d, r, _| {
        let l = d.add_element(Some(r), T::L).unwrap();
        let li = d.add_element(Some(l), T::Li).unwrap();
        d.add_element(Some(li), T::Lbl).unwrap();
    });
    one(A, "8.8", |d, _, _| {
        let page = telchar_document::Destination { page: 0, view: View::Fit };
        d.set_outline(vec![OutlineItem::new("x", Target::Destination(page))]);
    });
    // An untagged link is an artifact (8.9.2.2), but its destination counts.
    one(A, "8.8", |_, _, p| {
        let page = telchar_document::Destination { page: 0, view: View::Fit };
        p.add_link(Rect::new(0.0, 0.0, 1.0, 1.0), Target::Destination(page));
    });
    // A link inside an element other than Link, Reference or Artifact.
    let mut bytes = sample();
    let at = bytes.windows(7).position(|w| w == b"/S /Lin").unwrap();
    bytes[at..at + 8].copy_from_slice(b"/S /Code");
    let found = wtpdf(&bytes, A);
    assert!(found.iter().any(|m| m.contains("8.2.5.20")), "{found:?}");
}

/// Regularity of tables with spans (WTPDF 8.2.5.26).
#[test]
fn table_regularity() {
    // Each row is a list of (RowSpan, ColSpan).
    let table = |rows: &'static [&'static [(u32, u32)]]| {
        findings(WtpdfLevel::Reuse, move |d, r, _| {
            let t = d.add_element(Some(r), T::Table).unwrap();
            for row in rows {
                let tr = d.add_element(Some(t), T::Tr).unwrap();
                for &(row_span, col_span) in *row {
                    let a = TableAttributes {
                        row_span: Some(row_span),
                        col_span: Some(col_span),
                        ..TableAttributes::default()
                    };
                    d.add_element(Some(tr), Element::new(T::Td).with_attributes(Attributes::Table(a))).unwrap();
                }
            }
        })
    };
    assert!(table(&[&[(1, 1), (1, 1)], &[(1, 2)]]).is_empty());
    assert!(table(&[&[(2, 1), (1, 1)], &[(1, 1)]]).is_empty());
    assert!(table(&[&[(1, 1), (2, 1), (1, 1)], &[(1, 1), (1, 1)]]).is_empty());
    assert!(table(&[&[(3, 1), (1, 1)], &[(2, 1)], &[]]).is_empty());
    for bad in [table(&[&[(1, 1), (1, 1)], &[(1, 1)]]), table(&[&[(2, 1)]]), table(&[&[(1, 1), (2, 1)], &[(1, 2)]])] {
        assert!(bad.len() == 1 && bad[0].contains("8.2.5.26"), "{bad:?}");
    }
}

/// A PDF 1.7 style structure written by hand: circular role map, class map,
/// content inside a form XObject (`Stm`), no namespaces.
fn foreign_structure(page_id: Option<telchar_syntax::ObjectId>) -> (Vec<u8>, telchar_syntax::ObjectId) {
    let mut doc = builder();
    let (root, sect, para) = (doc.reserve(), doc.reserve(), doc.reserve());
    let form = Dictionary::new()
        .with("Type", Object::name("XObject"))
        .with("Subtype", Object::name("Form"))
        .with("BBox", Rect::a5().to_object())
        .with("StructParents", 0);
    let form = doc.add_stream(form, b"/P <</MCID 0>> BDC 0 0 1 1 re f EMC 2 2 1 1 re f");
    let mut p = page();
    let name = p.add_xobject(form);
    p.content().draw_xobject(&name);
    doc.add_page(p).unwrap();
    let classes =
        Dictionary::new().with("c", Dictionary::new().with("O", Object::name("Layout")).with("SpaceAfter", 3));
    let roles = Dictionary::new()
        .with("Chapter", Object::name("Sect"))
        .with("A", Object::name("B"))
        .with("B", Object::name("A"));
    let tree_root = Dictionary::new()
        .with("Type", Object::name("StructTreeRoot"))
        .with("K", sect)
        .with("RoleMap", roles)
        .with("ClassMap", classes)
        .with("ParentTree", Dictionary::new().with("Nums", vec![0.into(), Object::Array(vec![para.into()])]));
    doc.set_object(root, tree_root).unwrap();
    let chapter = Dictionary::new().with("S", Object::name("Chapter")).with("P", root).with("K", para);
    doc.set_object(sect, chapter).unwrap();
    let mcr = Dictionary::new()
        .with("Type", Object::name("MCR"))
        .with("Pg", page_id.unwrap_or(root))
        .with("Stm", form)
        .with("MCID", 0);
    let element = Dictionary::new()
        .with("S", Object::name("P"))
        .with("P", sect)
        .with("C", Object::name("c"))
        .with("K", Object::Array(vec![mcr.into()]));
    doc.set_object(para, element).unwrap();
    doc.set_catalog_entry("StructTreeRoot", root).unwrap();
    doc.set_catalog_entry("MarkInfo", Dictionary::new().with("Marked", true)).unwrap();
    (doc.finish().unwrap(), form)
}

#[test]
fn reads_foreign_structures() {
    // The page object's number is only known after finishing once.
    let (first, _) = foreign_structure(None);
    assert!(check(&first).iter().any(|m| m.contains("which is not a page")));
    let page_id = Document::open(&first).unwrap().pages().unwrap()[0].id;
    let (bytes, form) = foreign_structure(Some(page_id));
    assert_eq!(check(&bytes), Vec::<String>::new());
    let t = tree(&bytes);
    assert_eq!((t.elements[0].standard, t.elements[0].namespace.as_deref()), (Some(T::Sect), None));
    assert_eq!(t.elements[1].attribute("Layout", "SpaceAfter"), Some(&Object::Integer(3)));
    assert!(matches!(t.elements[1].kids[..], [StructureKid::Content { stream: Some(s), mcid: 0, .. }] if s == form));
    // The second square in the form is neither tagged nor an artifact.
    let found = wtpdf(&bytes, WtpdfLevel::Reuse);
    assert!(found.iter().any(|m| m.contains("8.3.1") && m.contains("1 painting operators")), "{found:?}");
}

#[test]
fn titles_with_another_prefix() {
    let title = |bytes: &[u8]| wtpdf(bytes, WtpdfLevel::Reuse).iter().any(|m| m.contains("shall include dc:title"));
    let bytes = sample();
    assert!(!title(&bytes));
    let doc = Document::open(&bytes).unwrap();
    let xml = doc.metadata_xml().unwrap().unwrap();
    let id = doc.catalog().get_reference("Metadata").unwrap();
    let with = |xml: String| {
        let dict = telchar_syntax::parse_object(b"<</Type/Metadata/Subtype/XML>>").unwrap();
        let mut update = telchar_file::IncrementalUpdate::new(doc.file());
        let stream = telchar_syntax::Stream::new(dict.as_dictionary().unwrap().clone(), xml.into_bytes());
        update.set(id, stream).unwrap();
        update.write().unwrap()
    };
    assert!(!title(&with(xml.replace("dc:", "d:").replace("xmlns:dc=", "xmlns:d="))));
    assert!(title(&with(xml.replace("dc:title", "dc:source"))));
}
