//! Metadata, page pieces, extensions, names, templates, languages and the
//! entries of the catalog, pages and file specifications (ISO 32000-2
//! 7.7, 7.9.6, 7.11.3, 7.12, 12.7.7, 14.3, 14.5, 14.9.2).
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_document::{
    Annotation, AnnotationKind, AttachedFile, DeveloperExtension, Document, DocumentBuilder, Element, Field,
    FileAttachment, FillRule, FormBuilder, ImageSource, Layer, LayerUsage, Link, Metadata, NameTree, PageBuilder,
    PagePiece, Rect, SpanProperties, StandardType, Target, TextField, TextStyle, Trapped, Widget, Xmp, XmpProperty,
    XmpValue, xmp::namespace,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, PdfDate, Stream, parse_object};

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn id(number: u32) -> ObjectId {
    ObjectId::new(number, 0).unwrap()
}

fn object(source: &str) -> Object {
    parse_object(source.as_bytes()).unwrap()
}

fn date(day: u8) -> PdfDate {
    PdfDate::utc(2026, 12, day, 10, 0, 0).unwrap()
}

fn page() -> PageBuilder {
    PageBuilder::new(Rect::a4())
}

/// A file with one page, and more entries and objects from number 10 on.
/// Objects with data are streams.
fn file_of(version: Version, catalog: &str, page: &str, info: Option<&str>, objects: &[(&str, &str)]) -> Vec<u8> {
    let mut file = FileWriter::new(version);
    (0..9 + objects.len()).for_each(|_| {
        file.reserve();
    });
    file.set(id(1), object(&format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"))).unwrap();
    file.set(id(2), object("<</Type/Pages/Kids[3 0 R]/Count 1>>")).unwrap();
    file.set(id(3), object(&format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<<>>{page}>>"))).unwrap();
    (4..10).for_each(|n| file.set(id(n), Object::Null).unwrap());
    if let Some(info) = info {
        file.set(id(4), object(info)).unwrap();
    }
    for (number, (source, data)) in (10..).zip(objects) {
        let body: IndirectBody = match object(source) {
            Object::Dictionary(d) if !data.is_empty() => Stream::new(d, data.as_bytes().to_vec()).into(),
            other => other.into(),
        };
        file.set(id(number), body).unwrap();
    }
    file.write(&TrailerInfo { root: id(1), info: info.map(|_| id(4)) }).unwrap()
}

fn file(catalog: &str, page: &str, info: Option<&str>, objects: &[(&str, &str)]) -> Vec<u8> {
    file_of(Version::PDF_2_0, catalog, page, info, objects)
}

fn messages(pdf: &[u8]) -> Vec<String> {
    Document::open(pdf).unwrap().check().into_iter().map(|d| format!("{} {}", d.clause, d.message)).collect()
}

/// Exactly one diagnostic, with the clause and the text.
#[track_caller]
fn one(pdf: &[u8], clause: &str, text: &str) {
    let found = messages(pdf);
    assert!(found.len() == 1 && found[0].starts_with(clause) && found[0].contains(text), "{clause} {text}: {found:?}");
}

fn source(text: &str) -> Xmp {
    Xmp::new().with(XmpProperty::new(namespace::DC, "source", text).unwrap())
}

fn packet(description: &str) -> String {
    format!(
        "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='{}'><rdf:Description rdf:about='' xmlns:xmp='{}' \
         xmlns:dc='{}' {description}/></rdf:RDF></x:xmpmeta>",
        namespace::RDF,
        namespace::XMP,
        namespace::DC
    )
}

const STREAM: &str = "<</Type/Metadata/Subtype/XML>>";

#[test]
fn metadata_of_objects() {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata { title: Some("T".into()), modified: Some(date(1)), ..Metadata::default() }).unwrap();
    let image = ImageSource::from_bytes(include_bytes!("../../../tests/fixtures/images/rgb8.png")).unwrap();
    let image = doc.add_image(&image).unwrap();
    doc.set_object_metadata(image, &source("photo")).unwrap();
    assert!(doc.set_object_metadata(image, &source("again")).is_err());
    assert!(doc.set_object_metadata(id(900), &source("nothing")).is_err());
    let font = doc.add_font(FONT).unwrap();
    doc.set_font_metadata(font, &source("font")).unwrap();
    let mut page = page();
    page.draw_image(image, 0.0, 0.0, 9.0, 9.0);
    page.draw_text(&mut doc, font, 12.0, 50.0, 50.0, "Text").unwrap();
    page.set_metadata(source("page"));
    doc.add_page(page).unwrap();
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![]);

    let page = &read.pages().unwrap()[0];
    assert_eq!(read.xmp_of(&page.dict).unwrap(), Some(source("page")));
    let found: Vec<(String, String)> = read
        .object_metadata()
        .iter()
        .map(|m| {
            let body = read.file().get(m.object).unwrap().unwrap();
            let dict = body.dictionary().unwrap();
            let kind = if dict.contains_key("Length1") { "FontFile2" } else { "other" };
            let kind = dict.get_name("Subtype").or(dict.get_name("Type")).and_then(|n| n.as_str()).unwrap_or(kind);
            let xmp = read.metadata_stream(m.stream).unwrap();
            (kind.to_owned(), xmp.text(namespace::DC, "source").unwrap().to_owned())
        })
        .collect();
    for (kind, text) in [("Image", "photo"), ("FontFile2", "font"), ("Page", "page")] {
        assert!(found.contains(&(kind.to_owned(), text.to_owned())), "{kind}: {found:?}");
    }
    assert_eq!(found.len(), 3, "the metadata of the document is not among them");

    let mut old = DocumentBuilder::with_version(Version { major: 1, minor: 3 });
    assert!(old.add_metadata_stream(&Xmp::new()).is_err());
}

#[test]
fn metadata_of_the_document() {
    let own = XmpProperty::new("http://ns.example.org/", "Department", "Press").unwrap();
    let metadata = Metadata {
        title: Some("Bericht".into()),
        authors: vec!["A".into(), "B".into()],
        created: Some(date(1)),
        modified: Some(date(2)),
        language: Some("de-CH".into()),
        trapped: Some(Trapped::False),
        properties: vec![own.clone()],
        ..Metadata::default()
    };
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&metadata).unwrap();
    doc.add_page(page()).unwrap();
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![]);
    let producer = Some(telchar_document::metadata::PRODUCER.to_owned());
    assert_eq!(read.metadata().unwrap(), Metadata { producer, ..metadata });
    assert_eq!(read.xmp().unwrap().unwrap().get("http://ns.example.org/", "Department"), Some(&own));

    let wrong = Metadata { language: Some("german!".into()), ..Metadata::default() };
    assert!(DocumentBuilder::new().set_metadata(&wrong).is_err());

    // Only the information dictionary, as in old files.
    let info = "<</Title(T)/Author(A)/Subject(S)/Keywords(K)/Creator(C)/Producer(P)/CreationDate(D:2026)/ModDate(x)\
        /Trapped/True>>";
    let pdf = file("/Lang(en)", "", Some(info), &[]);
    let read = Document::open(&pdf).unwrap().metadata().unwrap();
    assert_eq!((read.title.as_deref(), read.subject.as_deref()), (Some("T"), Some("S")));
    assert_eq!((read.keywords.as_deref(), read.creator_tool.as_deref()), (Some("K"), Some("C")));
    assert_eq!((read.authors, read.producer.as_deref()), (vec!["A".to_owned()], Some("P")));
    assert_eq!((read.created.unwrap().year, read.modified), (2026, None));
    assert_eq!((read.trapped, read.language.as_deref()), (Some(Trapped::True), Some("en")));
    assert_eq!(Document::open(&file("", "", None, &[])).unwrap().metadata().unwrap(), Metadata::default());
    // The metadata stream counts.
    let pdf = file("/Metadata 10 0 R", "", Some("<</Title(Info)/Subject(S)>>"), &[(STREAM, &packet("dc:title='XMP'"))]);
    let read = Document::open(&pdf).unwrap().metadata().unwrap();
    assert_eq!((read.title.as_deref(), read.subject.as_deref()), (Some("XMP"), Some("S")));
}

#[test]
fn diagnostics_of_metadata() {
    let with = |stream: &str, data: &str, info| file("/Metadata 10 0 R", "", info, &[(stream, data)]);
    one(&file("/Metadata 10 0 R", "", None, &[("<<>>", "")]), "14.3.2", "the catalog shall be a stream");
    one(&file("", "/Metadata 10 0 R", None, &[("[1]", "")]), "14.3.2", "object 3 0 R shall be a stream");
    one(&with("<<>>", &packet(""), None), "14.3.2", "Type Metadata and Subtype XML");
    one(&with(STREAM, "<a>", None), "14.3.2", "not closed");
    one(&with(STREAM, "<a/>", None), "14.3.2", "no rdf:RDF");
    one(&with(STREAM, &packet("xmp:CreateDate='2026-13'"), None), "14.3.2", "xmp:CreateDate");
    let twice = packet("").replace("/></rdf:RDF>", "><dc:a>1</dc:a><dc:a>2</dc:a></rdf:Description></rdf:RDF>");
    one(&with(STREAM, &twice, None), "14.3.2", "property a more than once");

    // 14.3.4: the dates in both places are equivalent.
    let dates = packet("xmp:CreateDate='2026-12-15T10:00:00+01:00' xmp:ModifyDate='2026-12-16T10:00:00'");
    for (info, differs) in [
        ("<</CreationDate(D:20261215090000Z)/ModDate(D:20261216100000+05'00)>>", None),
        ("<</CreationDate(D:20261215100000+01'00)>>", None),
        ("<</CreationDate(D:20261215100000Z)>>", Some("xmp:CreateDate")),
        ("<</ModDate(D:20261217100000)>>", Some("xmp:ModifyDate")),
    ] {
        let pdf = with(STREAM, &dates, Some(info));
        match differs {
            None => assert_eq!(messages(&pdf), [""; 0], "{info}"),
            Some(name) => one(&pdf, "14.3.4", name),
        }
    }
    // Resources and private data may have the name Metadata.
    let pdf = file("", "/Group<</S/Transparency/Other<</Metadata 10 0 R>>>>", None, &[("<</Type/Own>>", "")]);
    assert_eq!(messages(&pdf), [""; 0]);
    assert_eq!(Document::open(&pdf).unwrap().object_metadata(), vec![]);
    // Not UTF-8.
    let mut file = FileWriter::new(Version::PDF_2_0);
    (0..4).for_each(|_| {
        file.reserve();
    });
    file.set(id(1), object("<</Type/Catalog/Pages 2 0 R/Metadata 4 0 R>>")).unwrap();
    file.set(id(2), object("<</Type/Pages/Kids[3 0 R]/Count 1>>")).unwrap();
    file.set(id(3), object("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<<>>>>")).unwrap();
    let Object::Dictionary(d) = object(STREAM) else { unreachable!() };
    file.set(id(4), Stream::new(d, vec![0xFE, 0xFF, 0, b'<'])).unwrap();
    one(&file.write(&TrailerInfo { root: id(1), info: None }).unwrap(), "14.3.2", "UTF-8");
}

#[test]
fn page_pieces() {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata { modified: Some(date(3)), ..Metadata::default() }).unwrap();
    doc.add_piece(&PagePiece::new("ACME_Editor", date(3), 1)).unwrap();
    doc.add_piece(&PagePiece { private: None, ..PagePiece::new("ACME_Old", date(2), 1) }).unwrap();
    assert!(doc.add_piece(&PagePiece::new("ACME_Old", date(2), 1)).is_err());
    assert!(doc.add_piece(&PagePiece::new("", date(2), 1)).is_err());
    let mut form = FormBuilder::new(Rect::from_size(9.0, 9.0));
    form.content().rect(0.0, 0.0, 5.0, 5.0).fill(FillRule::NonZero);
    let form = doc.add_form(form).unwrap();
    doc.add_form_piece(form, &PagePiece::new("ACME_Editor", date(5), 1)).unwrap();
    doc.add_form_piece(form, &PagePiece::new("ACME_Layers", date(4), 2)).unwrap();
    let other = doc.add_object(Dictionary::new());
    assert!(doc.add_form_piece(other, &PagePiece::new("ACME_Editor", date(5), 1)).is_err());
    let mut first = page();
    first.add_piece(PagePiece::new("ACME_Editor", date(6), Dictionary::new().with("Objects", vec![form.into()])));
    let name = first.add_xobject(form);
    first.content().draw_xobject(&name);
    doc.add_page(first).unwrap();
    let mut second = page();
    second.add_piece(PagePiece::new("ACME_Editor", date(6), 0)).set_last_modified(date(7));
    doc.add_page(second).unwrap();
    let mut twice = page();
    twice.add_piece(PagePiece::new("A", date(6), 0)).add_piece(PagePiece::new("A", date(6), 0));
    assert!(doc.add_page(twice).is_err());
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![]);
    let current = |pieces: Vec<telchar_document::PieceInfo>| -> Vec<(String, bool)> {
        pieces.into_iter().map(|p| (p.name, p.is_current)).collect()
    };
    let pieces = read.document_pieces().unwrap();
    assert_eq!((pieces[0].private.clone(), pieces[1].private.clone()), (1.into(), Object::Null));
    assert_eq!(current(pieces), [("ACME_Editor".to_owned(), true), ("ACME_Old".to_owned(), false)]);
    let pages = read.pages().unwrap();
    let form = read.page_pieces(&pages[0]).unwrap()[0].private.as_dictionary().unwrap().get_array("Objects").unwrap()
        [0]
    .as_reference()
    .unwrap();
    let pieces = read.form_pieces(form).unwrap();
    assert_eq!(current(pieces), [("ACME_Editor".to_owned(), true), ("ACME_Layers".to_owned(), false)]);
    assert!(read.page_pieces(&pages[0]).unwrap()[0].is_current);
    assert!(!read.page_pieces(&pages[1]).unwrap()[0].is_current);

    for (page, text) in [
        ("/PieceInfo<<>>", "shall have LastModified (Tables 31 and 93)"),
        ("/LastModified(D:2026)/PieceInfo<</A 1>>", "shall be a dictionary (Table 350)"),
        ("/LastModified(D:2026)/PieceInfo<</A<<>>>>", "shall have LastModified (Table 351)"),
        ("/LastModified(D:2026)/PieceInfo<</A<</LastModified(x)>>>>", "wrong LastModified"),
        ("/LastModified(2026)", "LastModified of page"),
    ] {
        one(&file("", page, None, &[]), "14.5", text);
    }
    assert!(Document::open(&file("/PieceInfo<</A 1>>", "", None, &[])).unwrap().document_pieces().is_err());
}

#[test]
fn extensions() {
    let acme = DeveloperExtension::new("ACME", Version::PDF_2_0, 1, "https://example.org/1");
    let mut doc = DocumentBuilder::new();
    doc.add_extension(&acme).unwrap();
    doc.add_extension(&DeveloperExtension { level: 2, ..acme.clone() }).unwrap();
    doc.add_page(page()).unwrap();
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![]);
    assert_eq!(read.extensions().unwrap(), [acme.clone(), DeveloperExtension { level: 2, ..acme.clone() }]);
    let mut old = DocumentBuilder::with_version(Version::PDF_1_7);
    assert!(old.add_extension(&acme).is_err(), "a later version of PDF");

    let entry = "/BaseVersion/2.0/ExtensionLevel 1/URL(u)";
    for (catalog, clause, text) in [
        ("/Extensions<</ACME 10 0 R>>", "7.12.1", "direct"),
        ("/Extensions<</ACME<</BaseVersion/2.5/ExtensionLevel 1/URL(u)>>>>", "7.12.4", "PDF 2.5"),
        ("/Extensions<</ACME<</BaseVersion/1.7/ExtensionLevel 1>>>>", "7.12.3", "URL"),
        ("/Extensions<</ACME<</BaseVersion 2.0/ExtensionLevel 1>>>>", "7.12", "BaseVersion"),
    ] {
        one(&file(catalog, "", None, &[(&format!("<<{entry}>>"), "")]), clause, text);
    }
    // Before PDF 2.0 there is no URL.
    let pdf = file_of(Version::PDF_1_7, "/Extensions<</ADBE<</BaseVersion/1.7/ExtensionLevel 3>>>>", "", None, &[]);
    assert_eq!(messages(&pdf), [""; 0]);
}

#[test]
fn named_pages_and_templates() {
    for linearized in [false, true] {
        let mut doc = DocumentBuilder::new();
        doc.set_linearized(linearized);
        let file = doc.add_file(&AttachedFile::embedded("a.txt", "a").with_modified(date(1))).unwrap();
        let first = doc.add_page(page()).unwrap();
        let mut made = page();
        made.set_template_name("Address ä").unwrap();
        doc.add_page(made).unwrap();
        doc.name_page("Cover", first).unwrap();
        doc.name_page("Übersicht", 1).unwrap();
        assert!(doc.name_page("Cover", 1).is_err() && doc.name_page("", 1).is_err());

        let mut template = page();
        template.content().rect(10.0, 10.0, 50.0, 50.0).fill(FillRule::NonZero);
        template
            .add_link_annotation(Link::new(Rect::new(1.0, 1.0, 9.0, 9.0), Target::Uri("https://example.org".into())));
        template.add_file_attachment(FileAttachment::new(Rect::new(20.0, 1.0, 29.0, 9.0), file));
        let square = AnnotationKind::Rectangle { rect: Rect::new(40.0, 1.0, 59.0, 9.0), interior: None, cloud: None };
        template.add_annotation(&mut doc, Annotation::new(square)).unwrap();
        doc.add_template("Address ä", template).unwrap();
        for n in 0..40 {
            doc.add_template(&format!("{n:02}"), page()).unwrap();
        }
        assert!(doc.add_template("00", page()).is_err());
        let form = doc.add_form(FormBuilder::new(Rect::from_size(9.0, 9.0))).unwrap();
        doc.name_appearance("Stamp", form).unwrap();
        assert!(doc.name_appearance("File", file.object()).is_err());
        doc.add_named_destination("there", telchar_document::Destination::page_top(0, 800.0));
        let pdf = doc.finish().unwrap();
        let read = Document::open(&pdf).unwrap();
        assert_eq!(read.check(), vec![]);
        assert_eq!(read.pages().unwrap().len(), 2);
        assert_eq!(read.named_pages().unwrap(), [("Cover".to_owned(), 0), ("Übersicht".to_owned(), 1)]);
        let templates = read.templates().unwrap();
        assert_eq!(templates.len(), 41);
        let (_, address) = templates.iter().find(|(name, _)| name == "Address ä").unwrap();
        assert!(address.dict.has_type("Template") && !address.dict.contains_key("Parent"));
        assert_eq!(address.media_box, Rect::a4());
        assert!(!read.page_content(address).unwrap().is_empty());
        let annotations = address.dict.get_array("Annots").unwrap();
        assert_eq!(annotations.len(), 3);
        for annotation in annotations {
            let dict = read.file().get_dictionary(annotation.as_reference().unwrap()).unwrap();
            assert_eq!(dict.get_reference("P"), Some(address.id));
        }
        assert_eq!(read.name_tree(NameTree::Appearances).unwrap()[0].0, b"Stamp");
        assert_eq!(read.name_tree(NameTree::Renditions).unwrap(), vec![]);
        assert_eq!(read.named_destinations().unwrap().len(), 1);
    }
}

#[test]
fn templates_that_are_refused() {
    let mut doc = DocumentBuilder::new();
    let root = doc.add_element(None, Element::new(StandardType::Document)).unwrap();
    let paragraph = doc.add_element(Some(root), Element::new(StandardType::P)).unwrap();
    let mut tagged = page();
    tagged.begin_tag(&mut doc, paragraph).unwrap().end_tag();
    assert!(doc.add_template("a", tagged).unwrap_err().message.contains("tagged"));
    // After an error, the name is free, and not that of the next template.
    let mut unbalanced = page();
    unbalanced.content().save();
    assert!(doc.add_template("b", unbalanced).is_err());
    doc.add_template("c", page()).unwrap();
    doc.add_template("b", page()).unwrap();
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(FONT).unwrap();
    let font = doc.add_field_font(font).unwrap();
    let text = TextField::new(TextStyle::new(font, 11.0));
    let field = doc.add_field(Field::text("name", text)).unwrap();
    let mut with_field = page();
    with_field.add_widget(&mut doc, field, Widget::new(Rect::new(0.0, 0.0, 99.0, 20.0))).unwrap();
    assert!(doc.add_template("a", with_field).unwrap_err().message.contains("add_template_field"));
    let mut with_beads = page();
    with_beads.set_entry("B", Object::Array(vec![])).unwrap();
    assert!(doc.add_template("a", with_beads).is_err());
    let mut old = DocumentBuilder::with_version(Version { major: 1, minor: 2 });
    assert!(old.add_template("a", page()).is_err());
    // A page that does not exist.
    let mut doc = DocumentBuilder::new();
    doc.name_page("a", 1).unwrap();
    doc.add_page(page()).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("does not exist"));
}

#[test]
fn diagnostics_of_names() {
    let tree = |key: &str, value: &str| format!("/Names<</{key}<</Names[(a) {value}]>>>>");
    let template = "/MediaBox[0 0 9 9]/Resources<<>>";
    for (catalog, objects, clause, text) in [
        (tree("AP", "10 0 R"), vec![("<</Subtype/Form>>".to_owned(), "")], "7.7.4", "appearance stream"),
        (tree("Pages", "10 0 R"), vec![(format!("<</Type/Page{template}>>"), "")], "12.7.7", "the page tree"),
        (tree("Templates", "3 0 R"), vec![], "12.7.7", "Type Template"),
        (tree("Templates", "1"), vec![], "12.7.7", "shall be a page"),
        (
            tree("Templates", "10 0 R"),
            vec![(format!("<</Type/Template/Parent 2 0 R{template}>>"), "")],
            "12.7.7",
            "no Parent",
        ),
        (tree("Templates", "10 0 R"), vec![("<</Type/Template>>".to_owned(), "")], "12.7.7", "no MediaBox"),
        (
            tree("Templates", "10 0 R"),
            vec![(format!("<</Type/Template/Contents 11 0 R{template}>>"), ""), ("<<>>".to_owned(), "q")],
            "12.7.7",
            "invalid content",
        ),
        (
            tree("Templates", "10 0 R"),
            vec![(format!("<</Type/Template/AA 1{template}>>"), "")],
            "7.7.3.3",
            "AA of page 10 0 R",
        ),
        (tree("IDS", "<<>>"), vec![], "7.7.4", "content set"),
        (tree("URLS", "1"), vec![], "7.7.4", "content sets"),
        (tree("AlternatePresentations", "<<>>"), vec![], "7.7.4", "slideshow"),
        (
            tree("EmbeddedFiles", "10 0 R"),
            vec![("<</Type/Filespec/F(a)/UF(a)>>".to_owned(), "")],
            "7.7.4",
            "an embedded file with EF",
        ),
        ("/Names<</Renditions<</Names[<FEFF0061> 1]>>>>".to_owned(), vec![], "7.7.4", "shall be a rendition"),
        (tree("Renditions", "<</S/SR/R[]>>"), vec![], "7.7.4", "UTF-16BE"),
        ("/Names<</Templates 1>>".to_owned(), vec![], "7.9.6", "Templates: tree nodes"),
        ("/Names<</Template<<>>>>".to_owned(), vec![], "7.7.4", "Template"),
    ] {
        let objects: Vec<(&str, &str)> = objects.iter().map(|(a, b)| (a.as_str(), *b)).collect();
        one(&file(&catalog, "", None, &objects), clause, text);
    }
    let pdf = file("/Names<</ACME_Own 1/XXown 2/IDS null>>", "", None, &[]);
    assert_eq!(messages(&pdf), [""; 0]);
    let pdf = file(&tree("Pages", "10 0 R"), "", None, &[("<<>>", "")]);
    assert!(Document::open(&pdf).unwrap().named_pages().is_err());
    let pdf = file(&tree("Templates", "1"), "", None, &[]);
    assert!(Document::open(&pdf).unwrap().templates().is_err());
}

/// 7.9.6: `Limits` of leaves and intermediate nodes.
#[test]
fn limits_of_trees() {
    let build = |limits: [&str; 4], root: &str| {
        let names = "/Names<</Templates 10 0 R>>";
        let [upper, left, right, other] = limits;
        let objects = [
            format!("<</Kids[11 0 R 14 0 R]{root}>>"),
            format!("<</Kids[12 0 R 13 0 R]{upper}>>"),
            format!("<</Names[(a) 20 0 R (b) 20 0 R]{left}>>"),
            format!("<</Names[(c) 20 0 R]{right}>>"),
            format!("<</Names[(d) 20 0 R]{other}>>"),
            "null".into(),
            "null".into(),
            "null".into(),
            "null".into(),
            "null".into(),
            "<</Type/Template/MediaBox[0 0 9 9]/Resources<<>>>>".into(),
        ];
        let objects: Vec<(&str, &str)> = objects.iter().map(|s| (s.as_str(), "")).collect();
        file(names, "", None, &objects)
    };
    let good = ["/Limits[(a)(c)]", "/Limits[(a)<62>]", "/Limits[(c)(c)]", "/Limits[(d)(d)]"];
    assert_eq!(messages(&build(good, "")), [""; 0]);
    let bad = |index: usize, limits: &'static str| {
        let mut all = good;
        all[index] = limits;
        build(all, "")
    };
    one(&bad(0, "/Limits[(a)(b)]"), "7.9.6", "node 11 0 R are not its least and greatest");
    one(&bad(0, ""), "7.9.6", "node 11 0 R shall have Limits");
    one(&bad(1, "/Limits[(a)(c)]"), "7.9.6", "node 12 0 R are not");
    one(&bad(2, "/Limits[(c)]"), "7.9.6", "array of two keys");
    one(&build(good, "/Limits[(a)(d)]"), "7.9.6", "the root");
    // They do not prevent reading.
    let pdf = bad(0, "/Limits 1");
    assert_eq!(Document::open(&pdf).unwrap().templates().unwrap().len(), 4);
    one(&pdf, "7.9.6", "array of two keys");
    // Direct nodes, nodes without entries, and number trees.
    let labels = "/PageLabels<</Kids[<</Nums[0<<>>]/Limits[0 0]>>]>>";
    one(&file(labels, "", None, &[]), "7.9.7", "indirect references");
    let labels = "/PageLabels<</Kids[10 0 R 11 0 R]>>";
    let nodes = [("<</Nums[0<<>>]/Limits[0 1]>>", ""), ("<</Nums[]>>", "")];
    let found = messages(&file(labels, "", None, &nodes));
    assert!(found.len() == 2 && found[1].contains("11 0 R has no entries"), "{found:?}");
}

#[test]
fn entries_of_the_catalog_and_pages() {
    for (catalog, page, clause, text) in [
        ("/MarkInfo 1", "", "7.7.2", "MarkInfo shall be a dictionary"),
        ("/MarkInfo<</Suspects 1>>", "", "7.7.2", "Suspects in MarkInfo"),
        ("/URI<</Base/x>>", "", "7.7.2", "Base in URI"),
        ("/NeedsRendering 1", "", "7.7.2", "NeedsRendering shall be a boolean"),
        ("", "/Tabs/X", "7.7.3.3", "R, C, S, A or W"),
        ("", "/PZ/x", "7.7.3.3", "PZ of page"),
        ("", "/B 1", "7.7.3.3", "B of page"),
        ("", "/TemplateInstantiated(x)", "7.7.3.3", "shall be a name"),
    ] {
        one(&file(catalog, page, None, &[]), clause, text);
    }
    let pdf = file("/Legal null/URI<</Base(x)>>/MarkInfo<</Marked false>>", "/Tabs/W/PZ 1.5/ID(x)/B[]", None, &[]);
    assert_eq!(messages(&pdf), [""; 0]);
}

#[test]
fn languages() {
    one(&file("/Lang(en_US)", "", None, &[]), "14.9.2.2", "'en_US'");
    one(&file("/Lang/en", "", None, &[]), "14.9.2.2", "text string");
    assert_eq!(messages(&file("/Lang()", "", None, &[])), [""; 0], "unknown");
    one(&file("", "", None, &[("<</Type/FontDescriptor/Lang/e>>", "")]), "14.9.2.2", "object 10 0 R");
    let usage = "<</Type/OCG/Name(a)/Usage<</Language<</Lang(1)>>>>>>";
    let layers = "/OCProperties<</OCGs[10 0 R]/D<</Order[]>>>>";
    one(&file(layers, "", None, &[(usage, "")]), "14.9.2.2", "object 10 0 R");
    let content = [("<<>>", "/Span<</Lang(a b)>>BDC EMC /Other<</Lang(a b)>>BDC EMC")];
    one(&file("", "/Contents 10 0 R", None, &content), "14.9.2.2", "marked-content");

    // The builder refuses them.
    let mut doc = DocumentBuilder::new();
    let usage = LayerUsage { language: Some(("no tag".into(), true)), ..LayerUsage::default() };
    let layer = doc.add_layer(Layer::new("a").with_usage(usage));
    let mut p = page();
    p.content().begin_span(&SpanProperties { language: Some("no tag".into()), ..SpanProperties::default() });
    p.content().end_marked_content();
    assert!(doc.add_page(p).is_err());
    doc.add_page(page()).unwrap();
    assert!(layer.is_err());
    let mut doc = DocumentBuilder::new();
    let root = doc.add_element(None, Element::new(StandardType::Document).with_language("no tag")).unwrap();
    doc.add_element(Some(root), Element::new(StandardType::P)).unwrap();
    doc.add_page(page()).unwrap();
    assert!(doc.finish().is_err());
}

#[test]
fn related_files_and_identifiers() {
    let mut doc = DocumentBuilder::new();
    let plates = AttachedFile::embedded("Sunset.eps", "main").with_related("Sunset.C", "cyan").with_related("Ä.M", "m");
    let plates = doc.add_file(&plates).unwrap();
    doc.attach_file("plates", plates).unwrap();
    let other = AttachedFile::external("other.pdf").with_identifier([vec![1, 2], vec![3]]).volatile();
    let other = doc.add_file(&other).unwrap().object();
    let same = AttachedFile::embedded("a", "a").with_related("a", "b");
    assert!(doc.add_file(&same).is_err());
    assert!(doc.add_file(&AttachedFile::external("a").with_related("b", "b")).is_err());
    assert!(doc.add_file(&AttachedFile::external("a").with_identifier([vec![], vec![1]])).is_err());
    doc.add_page(page()).unwrap();
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![]);
    let (_, file) = &read.attachments().unwrap()[0];
    let related: Vec<(&str, Vec<u8>)> =
        file.related.iter().map(|(name, id)| (name.as_str(), read.embedded_data(*id).unwrap())).collect();
    assert_eq!(related, [("Sunset.eps", b"main".to_vec()), ("Sunset.C", b"cyan".to_vec()), ("Ä.M", b"m".to_vec())]);
    assert_eq!(Some(file.related[0].1), file.stream);
    let file = read.file_entry(&other.into()).unwrap();
    assert!(file.volatile && file.related.is_empty());
    assert_eq!(file.identifier, Some([vec![1, 2], vec![3]]));
    assert_eq!(read.identifier().unwrap()[0].len(), 16);

    let spec = |entries: &str| {
        let spec = format!("<</Type/Filespec/F(a)/UF(a){entries}>>");
        file_of(Version::PDF_2_0, "", "", None, &[(&spec, ""), ("<</Type/EmbeddedFile>>", "data")])
    };
    for (entries, text) in [
        ("/V 1", "V of a file specification"),
        ("/ID(a)", "two byte strings"),
        ("/ID[(a) 1]", "two byte strings"),
        ("/RF<</F[]>>", "with RF shall have EF"),
        ("/EF<</F 11 0 R>>/RF<</UF[]>>", "in RF, but not in EF"),
        ("/EF<</F 11 0 R>>/RF<</F 1>>", "related files arrays"),
        ("/EF<</F 11 0 R>>/RF<</F[(a)]>>", "pairs"),
        ("/EF<</F 11 0 R>>/RF<</F[(a)(b)]>>", "names and embedded files"),
        ("/EF<</F 11 0 R>>/RF<</F[(a) 3 0 R]>>", "not a stream"),
    ] {
        one(&spec(entries), "7.11.3", text);
    }
    assert_eq!(messages(&spec("/EF<</F 11 0 R>>/RF<</F[(a) 11 0 R]>>/V false/ID[(a)(b)]")), [""; 0]);
}

#[test]
fn xmp_values_survive_encryption_and_unusual_text() {
    let text = "\u{1F600} <&> \"quoted\"";
    let mut doc = DocumentBuilder::new();
    doc.set_encryption(telchar_document::Encryption::new("", "owner")).unwrap();
    let names = XmpValue::localized([("x-default", text), ("de", "zwei\nZeilen")]);
    let mut p = page();
    p.set_metadata(Xmp::new().with(XmpProperty::new(namespace::DC, "title", names).unwrap()));
    doc.add_page(p).unwrap();
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![]);
    let xmp = read.xmp_of(&read.pages().unwrap()[0].dict).unwrap().unwrap();
    assert_eq!(xmp.text(namespace::DC, "title"), Some(text));
    assert_eq!(xmp.localized(namespace::DC, "title", "de"), Some("zwei\nZeilen"));
}

#[test]
fn names_of_properties_are_those_of_xml() {
    for name in ["m\u{B2}", "\u{AA}", "a\u{BD}", "a:b", "1a", ""] {
        assert!(XmpProperty::new("http://ns.example.org/", name, "x").is_err(), "{name}");
    }
    for name in ["Gr\u{F6}\u{DF}e", "_a-1.b", "\u{540D}\u{524D}"] {
        let xmp = Xmp::new().with(XmpProperty::new("http://ns.example.org/", name, "x").unwrap());
        assert_eq!(Xmp::parse(&xmp.to_xml()).unwrap().text("http://ns.example.org/", name), Some("x"));
    }
}
