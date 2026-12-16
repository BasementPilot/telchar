#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Attributes, classes, pronunciation, content items of form XObjects,
//! property lists, associated files of content, annotations added to existing
//! structures, and rules of WTPDF that need more than the structure tree.

use telchar_document::{
    Annotation, AnnotationId, AttachedFile, Attributes, BlockAlign, Document, DocumentBuilder, EdgeStyle, Edges,
    Element, ElementId, Extent, FillRule, FormBuilder, GlyphOrientation, InlineAlign, Layer, LayerConfiguration,
    Layout, LineHeight, Link, ListNumbering, Metadata, NoteIcon, PageBuilder, PhoneticAlphabet, Placement, Rect,
    Relationship, RubyAlign, RubyPosition, Scope, StandardType as T, StructureKid, StructureTree, TableAttributes,
    Target, TextAlign, TextDecoration, TextMarkup, TextPosition, UserProperty, WritingMode, WtpdfLevel, XrefMode,
    standard::NAMESPACE_MATHML,
};
use telchar_syntax::{Dictionary, Name, Object, ObjectId, PdfDate};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn builder() -> DocumentBuilder {
    let mut doc = DocumentBuilder::new();
    doc.set_compress(false);
    doc.set_xref_mode(XrefMode::Table).unwrap();
    let m = Metadata { title: Some("T".into()), language: Some("en".into()), ..Metadata::default() };
    doc.set_metadata(&m).unwrap();
    doc.set_display_doc_title();
    doc
}

fn file(name: &str, data: &str) -> AttachedFile {
    let date = PdfDate::utc(2026, 1, 2, 3, 4, 5).unwrap();
    AttachedFile::embedded(name, data).with_modified(date)
}

fn page() -> PageBuilder {
    PageBuilder::new(Rect::a5())
}

fn mark(doc: &mut DocumentBuilder, p: &mut PageBuilder, e: ElementId) {
    p.begin_tag(doc, e).unwrap();
    p.content().rect(10.0, 10.0, 5.0, 5.0).fill(FillRule::NonZero);
    p.end_tag();
}

/// Paints a form XObject.
fn draw(p: &mut PageBuilder, form: ObjectId) {
    let name = p.add_xobject(form);
    p.content().draw_xobject(&name);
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

/// Replaces text in an uncompressed file by text of the same length.
fn changed(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let at = bytes.windows(from.len()).position(|w| w == from.as_bytes()).unwrap_or_else(|| panic!("{from}"));
    let mut out = bytes.to_vec();
    out[at..at + from.len()].copy_from_slice(to.as_bytes());
    out
}

fn assert_found(found: &[String], text: &str) {
    assert!(found.iter().any(|m| m.contains(text)), "{text}: {found:#?}");
}

/// Builds a document and returns the WTPDF findings.
fn findings(level: WtpdfLevel, build: impl FnOnce(&mut DocumentBuilder, ElementId, &mut PageBuilder)) -> Vec<String> {
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let mut p = page();
    build(&mut doc, root, &mut p);
    doc.add_page(p).unwrap();
    wtpdf(&doc.finish().unwrap(), level)
}

#[test]
fn every_layout_attribute() {
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let block = Layout {
        placement: Some(Placement::Block),
        writing_mode: Some(WritingMode::TbRl),
        background_color: Some([1.0, 0.5, 0.0]),
        border_color: Some(Edges::Each([Some([0.0; 3]), None, None, Some([1.0; 3])])),
        border_style: Some(Edges::All(EdgeStyle::Dashed)),
        border_thickness: Some(Edges::each(1.0, 2.0, 3.0, 4.0)),
        padding: Some(Edges::All(2.5)),
        space_before: Some(1.0),
        space_after: Some(2.0),
        start_indent: Some(-3.0),
        end_indent: Some(4.0),
        text_indent: Some(5.0),
        text_align: Some(TextAlign::Justify),
        color: Some([0.0, 0.0, 1.0]),
        line_height: Some(LineHeight::Normal),
        baseline_shift: Some(-1.0),
        text_position: Some(TextPosition::Sup),
        decoration: Some(TextDecoration::Underline),
        decoration_color: Some([0.1, 0.2, 0.3]),
        decoration_thickness: Some(0.5),
        glyph_orientation: Some(GlyphOrientation::Degrees(-90)),
        ..Layout::default()
    };
    doc.add_element(Some(root), Element::new(T::P).with_attributes(block.into())).unwrap();
    let figure = Layout {
        bbox: Some(Rect::from_size(10.0, 20.0)),
        width: Some(10.0.into()),
        height: Some(Extent::Size(20.0)),
        placement: Some(Placement::Block),
        ..Layout::default()
    };
    doc.add_element(Some(root), Element::new(T::Figure).with_attributes(figure.into())).unwrap();
    let columns = Layout {
        column_count: Some(3),
        column_gap: vec![5.0, 6.0],
        column_widths: vec![90.0, 80.0, 70.0],
        ..Layout::default()
    };
    doc.add_element(Some(root), Element::new(T::Sect).with_attributes(columns.into())).unwrap();
    let table = doc.add_element(Some(root), T::Table).unwrap();
    let row = doc.add_element(Some(table), T::Tr).unwrap();
    let cell = Layout {
        width: Some(Extent::Auto),
        block_align: Some(BlockAlign::Middle),
        inline_align: Some(InlineAlign::End),
        cell_border_style: Some(Edges::All(EdgeStyle::Solid)),
        cell_padding: Some(Edges::each(1, 2, 3, 4)),
        ..Layout::default()
    };
    doc.add_element(Some(row), Element::new(T::Td).with_attributes(cell.into())).unwrap();
    let p = doc.add_element(Some(root), T::P).unwrap();
    let ruby = Layout {
        ruby_align: Some(RubyAlign::Distribute),
        ruby_position: Some(RubyPosition::Before),
        ..Layout::default()
    };
    let ruby = doc.add_element(Some(p), Element::new(T::Ruby).with_attributes(ruby.into())).unwrap();
    doc.add_element(Some(ruby), T::Rb).unwrap();
    doc.add_element(Some(ruby), T::Rt).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(check(&bytes), Vec::<String>::new());

    let t = tree(&bytes);
    let index = |name: &str| t.elements.iter().position(|e| e.name == name).unwrap();
    let value = |name: &str, key: &str| t.attribute_value(index(name), "Layout", key);
    assert_eq!(value("P", "WritingMode"), Some(Object::name("TbRl")));
    let border = value("P", "BorderColor").unwrap();
    assert_eq!(border.as_array().unwrap().iter().filter(|o| **o == Object::Null).count(), 2);
    assert_eq!(value("P", "BorderThickness").unwrap().as_array().unwrap().len(), 4);
    assert_eq!(value("P", "GlyphOrientationVertical"), Some(Object::Integer(-90)));
    assert_eq!(value("Figure", "Height").and_then(|o| o.as_number()), Some(20.0));
    assert_eq!(value("Sect", "ColumnGap").unwrap().as_array().unwrap().len(), 2);
    assert_eq!(value("TD", "TPadding").unwrap().as_array().unwrap()[3], Object::Integer(4));
    assert_eq!(value("Ruby", "RubyAlign"), Some(Object::name("Distribute")));
    assert_eq!(value("P", "Unknown"), None);
}

/// 14.8.5.3: own values, then classes, then inherited ones, then defaults.
#[test]
fn attribute_values() {
    let mut doc = builder();
    let color = |r: f64| Attributes::from(Layout { color: Some([r, 0.0, 0.0]), ..Layout::default() });
    let spaced = Layout { space_after: Some(7.0), color: Some([0.5, 0.0, 0.0]), ..Layout::default() };
    doc.add_attribute_class("body", vec![spaced.into()]).unwrap();
    assert!(doc.add_attribute_class("body", vec![]).is_err());
    let root = doc.add_element(None, Element::new(T::Document).with_attributes(color(0.25))).unwrap();
    doc.add_element(Some(root), T::P).unwrap();
    doc.add_element(Some(root), Element::new(T::P).with_class("body")).unwrap();
    doc.add_element(Some(root), Element::new(T::P).with_class("body").with_attributes(color(0.75))).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(check(&bytes), Vec::<String>::new());
    let t = tree(&bytes);
    let red = |i: usize| t.attribute_value(i, "Layout", "Color").unwrap().as_array().unwrap()[0].as_number().unwrap();
    assert_eq!([red(0), red(1), red(2), red(3)], [0.25, 0.25, 0.5, 0.75]);
    let after = |i: usize| t.attribute_value(i, "Layout", "SpaceAfter").and_then(|o| o.as_number());
    assert_eq!([after(0), after(1), after(2)], [Some(0.0), Some(0.0), Some(7.0)]);
    assert_eq!(t.attribute_value(1, "Layout", "WritingMode"), Some(Object::name("LrTb")));
    assert_eq!(t.elements[2].classes, ["body"]);
    assert_eq!(t.elements[2].attributes[0].class.as_deref(), Some("body"));
    assert_eq!(t.elements[3].attributes.iter().filter(|a| a.class.is_none()).count(), 1);

    // A class that does not exist.
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    doc.add_element(Some(root), Element::new(T::P).with_class("none")).unwrap();
    doc.add_page(page()).unwrap();
    assert!(doc.finish().unwrap_err().to_string().contains("none"));
}

/// Values outside the tables are errors when writing and reported when reading.
#[test]
fn invalid_attributes() {
    let cases: [Attributes; 4] = [
        Layout { color: Some([2.0, 0.0, 0.0]), ..Layout::default() }.into(),
        Layout { glyph_orientation: Some(GlyphOrientation::Degrees(45)), ..Layout::default() }.into(),
        Layout { space_after: Some(f64::NAN), ..Layout::default() }.into(),
        Attributes::UserProperties(Vec::new()),
    ];
    for attributes in cases {
        let mut doc = builder();
        let root = doc.add_element(None, T::Document).unwrap();
        let label = format!("{attributes:?}");
        doc.add_element(Some(root), Element::new(T::P).with_attributes(attributes)).unwrap();
        doc.add_page(page()).unwrap();
        assert!(doc.finish().is_err(), "{label}");
    }
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let layout = Layout { writing_mode: Some(WritingMode::LrTb), ..Layout::default() };
    doc.add_element(Some(root), Element::new(T::P).with_attributes(layout.into())).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    assert_found(&check(&changed(&bytes, "/LrTb", "/LrXx")), "WritingMode");
    // Attributes of unknown owners can have any key.
    assert_eq!(check(&changed(&bytes, "/O /Layout", "/O /LayouT")), Vec::<String>::new());
}

#[test]
fn user_properties_and_namespaces() {
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let properties = vec![
        UserProperty::new("Weight", 2.5).with_text("2.5 kg"),
        UserProperty { hidden: true, ..UserProperty::new("Größe", 7) },
    ];
    let ns = doc.add_namespace("https://example.org/ns");
    let own = Attributes::Namespace { namespace: ns, entries: Dictionary::new().with("level", 3) };
    let element = Element::new(T::P).with_attributes(Attributes::UserProperties(properties.clone()));
    doc.add_element(Some(root), element.with_attributes(own)).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(check(&bytes), Vec::<String>::new());
    let d = Document::open(&bytes).unwrap();
    let info = d.catalog().get_dictionary("MarkInfo").unwrap();
    assert_eq!(info.get("UserProperties"), Some(&Object::Boolean(true)));
    let t = tree(&bytes);
    assert_eq!(t.elements[1].user_properties(), properties);
    let entries = &t.elements[1].attributes[1].entries;
    assert!(entries.get_name("O").is_some_and(|o| *o == "NSO") && entries.get_reference("NS").is_some());
}

#[test]
fn pronunciation_and_files() {
    let mut doc = builder();
    let lexicon = doc.add_file(&file("words.pls", "<lexicon/>")).unwrap();
    doc.add_pronunciation_lexicon(lexicon);
    let notes = doc.add_file(&file("notes.txt", "x")).unwrap();
    doc.associate_file_with_structure(notes);
    let root = doc.add_element(None, T::Document).unwrap();
    let p = doc.add_element(Some(root), T::P).unwrap();
    let word = Element::new(T::Span).with_phoneme("ˈdyːɐ̯vɛɐ̯k", PhoneticAlphabet::Ipa);
    let word = doc.add_element(Some(p), word).unwrap();
    doc.add_element(Some(word), T::Em).unwrap();
    let other = Element::new(T::Span).with_phoneme("dy:6", PhoneticAlphabet::XSampa);
    doc.add_element(Some(p), other).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(check(&bytes), Vec::<String>::new());
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.pronunciation_lexicons().unwrap()[0].name, "words.pls");
    assert_eq!(d.structure_files().unwrap()[0].name, "notes.txt");
    let t = tree(&bytes);
    assert_eq!(t.elements[2].phoneme.as_deref(), Some("ˈdyːɐ̯vɛɐ̯k"));
    let alphabets: Vec<_> = (2..5).map(|i| t.phonetic_alphabet(i)).collect();
    assert_eq!(alphabets, [PhoneticAlphabet::Ipa, PhoneticAlphabet::Ipa, PhoneticAlphabet::XSampa]);
}

/// A page that paints a form with two content items.
fn with_form() -> Vec<u8> {
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let before = doc.add_element(Some(root), T::P).unwrap();
    let inside = doc.add_element(Some(root), T::P).unwrap();
    let mut form = FormBuilder::new(Rect::from_size(50.0, 50.0));
    for x in [0.0, 20.0] {
        form.begin_tag(&mut doc, inside).unwrap();
        form.content().rect(x, 0.0, 5.0, 5.0).fill(FillRule::NonZero);
        form.end_tag();
    }
    let form = doc.add_form(form).unwrap();
    let mut p = page();
    mark(&mut doc, &mut p, before);
    draw(&mut p, form);
    doc.add_page(p).unwrap();
    doc.finish().unwrap()
}

#[test]
fn content_items_in_forms() {
    let bytes = with_form();
    assert_eq!(check(&bytes), Vec::<String>::new());
    assert_eq!(wtpdf(&bytes, WtpdfLevel::Accessibility), Vec::<String>::new());
    let t = tree(&bytes);
    let StructureKid::Content { stream: Some(stream), mcid: 0, .. } = t.elements[2].kids[0] else {
        panic!("{:?}", t.elements[2].kids)
    };
    assert!(matches!(t.elements[2].kids[1], StructureKid::Content { stream: Some(s), mcid: 1, .. } if s == stream));
    let d = Document::open(&bytes).unwrap();
    assert!(d.file().get_dictionary(stream).unwrap().get_integer("StructParents").is_some());
}

/// 14.7.5.2: content items of a form occur once.
#[test]
fn forms_with_items_are_painted_once() {
    type Paint = fn(&mut DocumentBuilder, &mut PageBuilder, ObjectId, ElementId);
    let cases: [(&str, Paint); 4] = [
        ("once", |_, p, form, _| {
            draw(p, form);
            draw(p, form);
        }),
        ("", |_, _, _, _| {}),
        ("", |d, p, form, e| {
            p.begin_tag(d, e).unwrap();
            draw(p, form);
            p.end_tag();
        }),
        ("", |_, p, form, _| {
            p.content().begin_artifact(&telchar_document::Artifact::layout());
            draw(p, form);
            p.content().end_marked_content();
        }),
    ];
    for (i, (text, paint)) in cases.into_iter().enumerate() {
        let mut doc = builder();
        let root = doc.add_element(None, T::Document).unwrap();
        let element = doc.add_element(Some(root), T::P).unwrap();
        let mut form = FormBuilder::new(Rect::from_size(50.0, 50.0));
        form.begin_tag(&mut doc, element).unwrap();
        form.content().rect(0.0, 0.0, 5.0, 5.0).fill(FillRule::NonZero);
        form.end_tag();
        let form = doc.add_form(form).unwrap();
        let mut p = page();
        paint(&mut doc, &mut p, form, element);
        let result = doc.add_page(p).and_then(|_| doc.finish());
        let message = result.map(|_| ()).unwrap_err().to_string();
        assert!(message.contains(text), "{i}: {message}");
    }
}

/// 14.6.2 and 14.13.5: property lists with references are resources.
#[test]
fn property_lists_and_files_of_content() {
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let e = doc.add_element(Some(root), T::P).unwrap();
    let data = file("data.csv", "1,2").with_relationship(Relationship::Data);
    let file = doc.add_file(&data).unwrap();
    let target = doc.add_object(Dictionary::new().with("Answer", 42));
    let mut p = page();
    let tag = Name::new("Note").unwrap();
    p.begin_tag(&mut doc, e).unwrap();
    p.begin_properties(&tag, Dictionary::new().with("Detail", target)).unwrap();
    p.begin_associated_files(&doc, &[file]).unwrap();
    p.content().rect(0.0, 0.0, 5.0, 5.0).fill(FillRule::NonZero);
    p.end_associated_files();
    p.content().end_marked_content();
    p.end_tag();
    // Without a resource, the reference cannot be written.
    let mut bad = page();
    bad.content().begin_marked_content(&tag, Some(&Dictionary::new().with("Detail", target)));
    bad.content().end_marked_content();
    assert!(doc.add_page(bad).is_err());
    doc.add_page(p).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(check(&bytes), Vec::<String>::new());
    let d = Document::open(&bytes).unwrap();
    let page = d.pages().unwrap().remove(0);
    let content = String::from_utf8(d.page_content(&page).unwrap()).unwrap();
    assert!(content.contains("/Note /") && content.contains("/AF /"), "{content}");
    assert_eq!(page.resources.get_dictionary("Properties").unwrap().iter().count(), 2);
}

/// 14.6.1: marked content and saved graphics states are nested properly.
#[test]
fn nesting_with_graphics_states() {
    let mut doc = builder();
    let mut p = page();
    p.content().begin_marked_content(&Name::new("X").unwrap(), None).save();
    p.content().end_marked_content().restore();
    assert!(doc.add_page(p).is_err());
}

/// A document that is tagged, with an element that has an annotation.
fn annotated() -> (Vec<u8>, AnnotationId) {
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let text = doc.add_element(Some(root), T::P).unwrap();
    let link = doc.add_element(Some(text), T::Link).unwrap();
    let annot = doc.add_element(Some(root), T::Annot).unwrap();
    let mut p = page();
    mark(&mut doc, &mut p, text);
    mark(&mut doc, &mut p, link);
    let uri = Link::new(Rect::from_size(9.0, 9.0), Target::Uri("https://example.org".into())).with_contents("Link");
    p.add_tagged_link(&mut doc, link, uri).unwrap();
    let note = Annotation::note(50.0, 50.0, NoteIcon::Note).with_contents("first");
    let note = p.add_tagged_annotation(&mut doc, annot, note).unwrap();
    doc.add_page(p).unwrap();
    let bytes = doc.finish().unwrap();
    let _ = note;
    let d = Document::open(&bytes).unwrap();
    let notes = d.annotations(&d.pages().unwrap()[0]).unwrap();
    let id = notes.iter().find(|a| a.dict.get_name("Subtype").is_some_and(|s| *s == "Text")).unwrap().id.unwrap();
    (bytes, id)
}

fn names(t: &StructureTree) -> Vec<&str> {
    t.elements.iter().map(|e| e.name.as_str()).collect()
}

#[test]
fn annotations_of_existing_structures() {
    let (bytes, first) = annotated();
    let d = Document::open(&bytes).unwrap();
    let t = tree(&bytes);
    let id = |name: &str| t.elements.iter().find(|e| e.name == name).unwrap().id.unwrap();
    let mark = || Annotation::markup(TextMarkup::Highlight, [Rect::new(10.0, 10.0, 15.0, 15.0)]).with_contents("new");
    let mut annotator = d.annotate().unwrap();
    annotator.add_tagged(0, mark(), id("P")).unwrap();
    annotator.add_tagged(0, mark(), id("Annot")).unwrap();
    annotator.add_tagged(0, mark(), id("Document")).unwrap();
    assert!(
        annotator.add_tagged(0, mark(), first.object()).unwrap_err().to_string().contains("not a structure element")
    );
    let added = annotator.finish().unwrap();
    assert!(added.starts_with(&bytes));
    assert_eq!(check(&added), Vec::<String>::new());
    assert_eq!(wtpdf(&added, WtpdfLevel::Accessibility), Vec::<String>::new());
    let t2 = tree(&added);
    assert_eq!(names(&t2), ["Document", "P", "Link", "Annot", "Annot", "Annot"]);
    assert_eq!(
        t2.elements.iter().filter(|e| e.kids.iter().any(|k| matches!(k, StructureKid::Object { .. }))).count(),
        4
    );

    // Again: the second change sees the first one.
    let d = Document::open(&added).unwrap();
    let mut annotator = d.annotate().unwrap();
    annotator.add_tagged(0, mark(), id("P")).unwrap();
    annotator.remove(first).unwrap();
    let twice = annotator.finish().unwrap();
    assert_eq!(check(&twice), Vec::<String>::new());
    assert_eq!(wtpdf(&twice, WtpdfLevel::Accessibility), Vec::<String>::new());
    assert_eq!(names(&tree(&twice)), ["Document", "P", "Link", "Annot", "Annot", "Annot", "Annot"]);

    // Removing the only annotation of an element removes the element.
    let d = Document::open(&bytes).unwrap();
    let mut annotator = d.annotate().unwrap();
    annotator.remove(first).unwrap();
    let removed = annotator.finish().unwrap();
    assert_eq!(check(&removed), Vec::<String>::new());
    assert_eq!(names(&tree(&removed)), ["Document", "P", "Link"]);
    assert!(!Document::open(&removed).unwrap().file().object_ids().any(|id| id == first.object()));
}

#[test]
fn annotations_need_a_structure() {
    let mut doc = builder();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    let mut annotator = d.annotate().unwrap();
    let note = Annotation::note(1.0, 1.0, NoteIcon::Note);
    let id = d.pages().unwrap()[0].id;
    assert!(annotator.add_tagged(0, note, id).unwrap_err().to_string().contains("no logical structure"));
}

/// Makes a table; cells are `h` or `d` with an optional scope.
fn table(doc: &mut DocumentBuilder, root: ElementId, rows: &[&[(T, Option<Scope>)]]) -> Vec<ElementId> {
    let table = doc.add_element(Some(root), T::Table).unwrap();
    let mut out = Vec::new();
    for row in rows {
        let tr = doc.add_element(Some(table), T::Tr).unwrap();
        for (kind, scope) in *row {
            let mut e = Element::new(*kind);
            if let Some(scope) = scope {
                e = e.with_attributes(Attributes::scope(*scope));
            }
            out.push(doc.add_element(Some(tr), e).unwrap());
        }
    }
    out
}

/// 8.2.5.26 with the algorithm of ISO 32000-2 14.8.4.8.3.
#[test]
fn table_headers() {
    let (h, d) = ((T::Th, None), (T::Td, None));
    let row = (T::Th, Some(Scope::Row));
    let column = (T::Th, Some(Scope::Column));
    let problems = |rows: &[&[(T, Option<Scope>)]]| {
        findings(WtpdfLevel::Reuse, |doc, root, _| {
            table(doc, root, rows);
        })
    };
    let none = Vec::<String>::new();
    assert_eq!(problems(&[&[h, h], &[h, d]]), none);
    assert_eq!(problems(&[&[d, d], &[d, d]]), none, "no header cells");
    assert_eq!(problems(&[&[column, column], &[d, d]]), none);
    assert_found(&problems(&[&[row, row], &[d, d]]), "apply to no data cell");
    // The search passes data cells until it meets a header cell.
    assert_eq!(problems(&[&[h, h], &[d, d], &[d, d]]), none);
    assert_eq!(problems(&[&[d, d], &[h, d]]), none, "data without headers");

    // Headers in one cell require it in all of them.
    let mixed = findings(WtpdfLevel::Reuse, |doc, root, _| {
        let cells = table(doc, root, &[&[h, h], &[d, d]]);
        let headers = TableAttributes { headers: vec![cells[0]], ..TableAttributes::default() };
        doc.element_mut(cells[2]).unwrap().attributes.push(Attributes::Table(headers));
    });
    assert_found(&mixed, "uses Headers, but 1 data cells");
}

#[test]
fn lists_formulas_and_content() {
    let continued = |refs: bool, level| {
        findings(level, |doc, root, _| {
            let first = doc.add_element(Some(root), T::L).unwrap();
            let go_on = Attributes::List { numbering: Some(ListNumbering::Decimal), continued_from: Some(first) };
            let second = doc.add_element(Some(root), Element::new(T::L).with_attributes(go_on)).unwrap();
            if refs {
                doc.element_mut(first).unwrap().refs.push(second);
                doc.element_mut(second).unwrap().refs.push(first);
            }
        })
    };
    assert_eq!(continued(true, WtpdfLevel::Reuse), Vec::<String>::new());
    assert_eq!(continued(false, WtpdfLevel::Reuse).iter().filter(|m| m.contains("Ref")).count(), 2);
    assert_eq!(continued(false, WtpdfLevel::Accessibility), Vec::<String>::new());

    let formula = |level, alt: bool, math: bool, relationship: Option<Relationship>| {
        findings(level, |doc, root, _| {
            let mut e = Element::new(T::Formula);
            if alt {
                e = e.with_alt("water");
            }
            if let Some(relationship) = relationship {
                let file =
                    file("f.mml", "<math/>").with_relationship(relationship).with_media_type("application/mathml+xml");
                e = e.with_file(doc.add_file(&file).unwrap());
            }
            let e = doc.add_element(Some(root), e).unwrap();
            if math {
                let ns = doc.add_namespace(NAMESPACE_MATHML);
                doc.add_element(Some(e), Element::custom(ns, "math")).unwrap();
            }
        })
    };
    let a = WtpdfLevel::Accessibility;
    assert_found(&formula(a, false, false, None), "8.2.5.29.2");
    assert_eq!(formula(WtpdfLevel::Reuse, false, false, None), Vec::<String>::new());
    assert_eq!(formula(a, true, false, None), Vec::<String>::new());
    assert_eq!(formula(a, false, true, None), Vec::<String>::new());
    assert_eq!(formula(a, false, false, Some(Relationship::Supplement)), Vec::<String>::new());
    assert_found(&formula(a, false, false, Some(Relationship::Data)), "8.2.5.29.1");

    // Content whose element was lost.
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let e = doc.add_element(Some(root), T::P).unwrap();
    let mut p = page();
    mark(&mut doc, &mut p, e);
    mark(&mut doc, &mut p, e);
    doc.add_page(p).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(wtpdf(&bytes, a), Vec::<String>::new());
    assert_found(&wtpdf(&changed(&bytes, "<</MCID 1", "<</MCID 7"), a), "1 content items belong to no structure");
}

#[test]
fn layers() {
    let with = |level, name: Option<&str>, print: bool| {
        findings(level, |doc, _, _| {
            let mut layer = Layer::new("L");
            if print {
                layer.usage.print = Some(false);
            }
            doc.add_layer(layer).unwrap();
            doc.add_layer_configuration(LayerConfiguration { name: "Other".into(), ..LayerConfiguration::default() });
            if let Some(name) = name {
                doc.set_layer_configuration_name(name);
            }
        })
    };
    let a = WtpdfLevel::Accessibility;
    assert_found(&with(a, None, false), "shall have a Name");
    assert_eq!(with(a, Some("Default"), false), Vec::<String>::new());
    assert_found(&with(a, Some("Default"), true), "AS shall not appear");
    assert_eq!(with(WtpdfLevel::Reuse, None, true), Vec::<String>::new());
}

/// A page with text in Inter; changed afterwards.
fn with_text() -> Vec<u8> {
    let mut doc = builder();
    let root = doc.add_element(None, T::Document).unwrap();
    let e = doc.add_element(Some(root), T::P).unwrap();
    let font = doc.add_font(INTER).unwrap();
    let mut p = page();
    p.begin_tag(&mut doc, e).unwrap();
    p.draw_text(&mut doc, font, 10.0, 20.0, 20.0, "AB").unwrap();
    p.end_tag();
    doc.add_page(p).unwrap();
    doc.finish().unwrap()
}

#[test]
fn fonts() {
    let bytes = with_text();
    let level = WtpdfLevel::Reuse;
    assert_eq!(wtpdf(&bytes, level), Vec::<String>::new());
    for (from, to, expected) in [
        ("/FontFile2", "/FontFileX", "shall be embedded"),
        ("/CIDToGIDMap", "/CIDToGIDMaX", "CIDToGIDMap"),
        ("/ToUnicode", "/ToUnicodX", "shall have a ToUnicode CMap"),
        ("/Identity-H", "/Identitx-H", "not predefined"),
        ("<0041>", "<FEFF>", "U+FEFF"),
        ("/W [", "/X [", "has other widths than its program: 656 instead of 690"),
    ] {
        assert_found(&wtpdf(&changed(&bytes, from, to), level), expected);
    }
}

/// Simple fonts, which Telchar does not write itself for text.
#[test]
fn simple_fonts() {
    let units = telchar_fonts::Font::parse(INTER).unwrap();
    let width = |c| {
        let advance = units.advance(units.glyph_index(c).unwrap());
        Object::Real(f64::from(advance) * 1000.0 / f64::from(units.metrics().units_per_em))
    };
    let widths = || vec![width('A'), width('B')];
    let with_widths = |subtype: &'static str,
                       flags: i64,
                       encoding: Option<Object>,
                       program: Option<&[u8]>,
                       mode: i64,
                       widths: Vec<Object>,
                       direct: bool| {
        findings(WtpdfLevel::Reuse, |doc, root, p| {
            let e = doc.add_element(Some(root), T::P).unwrap();
            let mut descriptor = Dictionary::new()
                .with("Type", Object::name("FontDescriptor"))
                .with("FontName", Object::name("Inter"))
                .with("Flags", flags);
            if let Some(program) = program {
                let key = if subtype == "Type1" { "FontFile" } else { "FontFile2" };
                descriptor.set(key, doc.add_stream(Dictionary::new(), program));
            }
            let descriptor = doc.add_object(descriptor);
            let mut font = Dictionary::new()
                .with("Type", Object::name("Font"))
                .with("Subtype", Object::name(subtype))
                .with("BaseFont", Object::name("Inter"))
                .with("FirstChar", 65)
                .with("LastChar", 66)
                .with("Widths", widths)
                .with("FontDescriptor", descriptor);
            if let Some(encoding) = encoding {
                font.set("Encoding", encoding);
            }
            let font = if direct { Object::from(font) } else { doc.add_object(font).into() };
            // In a form XObject, painted by the content item.
            let resources = Dictionary::new().with("Font", Dictionary::new().with("F", font));
            let form = Dictionary::new()
                .with("Type", Object::name("XObject"))
                .with("Subtype", Object::name("Form"))
                .with("BBox", Rect::a5().to_object())
                .with("Resources", resources);
            let form = doc.add_stream(form, format!("BT /F 10 Tf {mode} Tr (AB) Tj ET").as_bytes());
            p.begin_tag(doc, e).unwrap();
            draw(p, form);
            p.end_tag();
        })
    };
    let make =
        |subtype, flags, encoding, program, mode| with_widths(subtype, flags, encoding, program, mode, widths(), false);
    let latin = || Some(Object::name("WinAnsiEncoding"));
    assert_eq!(make("TrueType", 32, latin(), Some(INTER), 0), Vec::<String>::new());
    assert_found(&make("TrueType", 32, latin(), None, 0), "shall be embedded");
    assert_eq!(make("TrueType", 32, latin(), None, 3), Vec::<String>::new(), "invisible text");
    assert_found(&make("TrueType", 32, None, Some(INTER), 0), "MacRomanEncoding or WinAnsiEncoding");
    assert_found(&make("TrueType", 4, latin(), Some(INTER), 0), "shall not have an Encoding");
    assert_found(&make("TrueType", 4, None, Some(INTER), 0), "shall have a ToUnicode CMap");
    assert_found(&make("TrueType", 32, latin(), Some(b"\0\x01\0\0\0\0"), 0), "cmap subtable");
    let differences = Dictionary::new()
        .with("BaseEncoding", Object::name("WinAnsiEncoding"))
        .with("Differences", vec![Object::Integer(66), Object::name(".notdef")]);
    let found = make("TrueType", 32, Some(differences.into()), Some(INTER), 0);
    assert_found(&found, "1 codes shown with");

    let differences = |name: &'static str| {
        let list = vec![Object::Integer(66), Object::name(name)];
        let dict = Dictionary::new().with("BaseEncoding", Object::name("WinAnsiEncoding")).with("Differences", list);
        Some(Object::from(dict))
    };
    let found = make("TrueType", 32, differences("Bee"), Some(INTER), 0);
    assert_found(&found, "has the name Bee in Differences, which is not in the Adobe Glyph List");
    assert_found(&found, "1 codes shown with");
    let found = make("TrueType", 32, differences("W"), Some(INTER), 0);
    assert!(found.len() == 1 && found[0].starts_with("WTPDF 8.4.5.6") && found[0].ends_with("for 42"), "{found:?}");
    // Only what is visible needs the right widths, up to a thousandth.
    let wrong = || vec![width('A'), Object::Integer(1)];
    assert_found(&with_widths("TrueType", 32, latin(), Some(INTER), 0, wrong(), false), "has other widths");
    assert_eq!(with_widths("TrueType", 32, latin(), Some(INTER), 3, wrong(), false), Vec::<String>::new());
    let near = widths().iter().map(|w| Object::Real(w.as_number().unwrap() + 0.9)).collect();
    assert_eq!(with_widths("TrueType", 32, latin(), Some(INTER), 0, near, false), Vec::<String>::new());
    let found = with_widths("TrueType", 32, latin(), Some(INTER), 0, wrong(), true);
    assert_found(&found, "the font Inter (a direct object) has other widths");
}

/// Type 1 fonts, whose glyphs have names.
#[test]
fn type1_fonts() {
    let program = include_bytes!("../../../tests/fixtures/fonts/TelcharTestType1.pfb");
    let parsed = telchar_fonts::EmbeddedProgram::parse(program).unwrap();
    let make = |differences: &str, change: f64| {
        findings(WtpdfLevel::Reuse, |doc, root, p| {
            let e = doc.add_element(Some(root), T::P).unwrap();
            let program = doc.add_stream(Dictionary::new(), program);
            let descriptor = doc.add_object(
                Dictionary::new()
                    .with("Type", Object::name("FontDescriptor"))
                    .with("FontName", Object::name("Test"))
                    .with("Flags", 4)
                    .with("FontFile", program),
            );
            let width = parsed.width(parsed.glyph_named("E").unwrap()).unwrap() + change;
            let encoding = format!("<</Type/Encoding/Differences[{differences}]>>");
            let font = Dictionary::new()
                .with("Type", Object::name("Font"))
                .with("Subtype", Object::name("Type1"))
                .with("BaseFont", Object::name("Test"))
                .with("FirstChar", 69)
                .with("LastChar", 69)
                .with("Widths", vec![Object::Real(width)])
                .with("Encoding", telchar_syntax::parse_object(encoding.as_bytes()).unwrap())
                .with("FontDescriptor", descriptor);
            let font = doc.add_object(font);
            let resources = Dictionary::new().with("Font", Dictionary::new().with("F", font));
            let form = Dictionary::new()
                .with("Type", Object::name("XObject"))
                .with("Subtype", Object::name("Form"))
                .with("BBox", Rect::a5().to_object())
                .with("Resources", resources);
            let form = doc.add_stream(form, b"BT /F 10 Tf (E) Tj ET");
            p.begin_tag(doc, e).unwrap();
            draw(p, form);
            p.end_tag();
        })
    };
    // With the encoding in the program, and with names.
    assert_eq!(make("", 0.0), Vec::<String>::new());
    assert_eq!(make("69/E", 0.0), Vec::<String>::new());
    assert_found(&make("", 5.0), "has other widths");
    let found = make("69/sign.one", 0.0);
    assert_found(&found, "800 for 45");
    assert_found(&found, "shall have a ToUnicode CMap");
    assert_found(&make("69/Alpha", 0.0), "1 codes shown with");
}
