#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Form data and annotations in FDF files (ISO 32000-2 12.7.8).

use telchar_document::{
    Annotation, AnnotationKind, AttachedFile, ChoiceField, ChoiceKind, ChoiceOption, DeviceColor, Document,
    DocumentBuilder, Encryption, EncryptionAlgorithm, Fdf, FdfValue, Field, FieldSelection, FieldValue, FileAttachment,
    Layer, NoteIcon, PageBuilder, Permissions, Rect, TextField, TextStyle, Widget,
};
use telchar_file::{IncrementalUpdate, PdfFile, Version};
use telchar_syntax::{ErrorKind, Object, PdfString};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

/// A form; `filled` gives its fields values.
fn form_with(filled: bool, encryption: Option<Encryption>) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    let style = TextStyle::new(doc.add_field_font(font).unwrap(), 11.0);
    let mut page = PageBuilder::new(Rect::from_size(400.0, 400.0));
    let mut row = 0;
    let mut add = |doc: &mut DocumentBuilder, field: Field| {
        let field = doc.add_field(field).unwrap();
        let y = 370.0 - 30.0 * f64::from(row);
        row += 1;
        page.add_widget(doc, field, Widget::new(Rect::new(20.0, y, 220.0, y + 20.0))).unwrap();
    };
    let value = |text: &str| if filled { text.to_owned() } else { String::new() };
    add(&mut doc, Field::text("person.name", TextField { value: value("Jörg Müller"), ..TextField::new(style) }));
    add(
        &mut doc,
        Field::text("person.address.city", TextField { value: value("Köln – Süd"), ..TextField::new(style) }),
    );
    add(&mut doc, Field::text("pin", TextField { password: true, ..TextField::new(style) }));
    add(&mut doc, Field::check_box("news", filled));
    let countries = vec![ChoiceOption::exporting("Österreich", "AT"), ChoiceOption::exporting("Deutschland", "DE")];
    let mut country = ChoiceField::combo_box(style, countries);
    country.selected = filled.then(|| "Österreich".to_owned()).into_iter().collect();
    add(&mut doc, Field::choice("country", country));
    let mut list = ChoiceField::list_box(style, ["one", "two", "three"].map(ChoiceOption::new).to_vec());
    list.kind = ChoiceKind::ListBox { multi_select: true, top: 0 };
    list.selected = if filled { vec!["one".into(), "three".into()] } else { Vec::new() };
    add(&mut doc, Field::choice("list", list));
    add(&mut doc, Field::button("send", style, "Send", None));
    let card = doc.add_field(Field::radio("card", filled.then_some("Visa"))).unwrap();
    for (x, option) in [(60.0, "Visa"), (90.0, "Eurocard")] {
        page.add_widget(&mut doc, card, Widget::new(Rect::new(x, 20.0, x + 15.0, 35.0)).with_option(option)).unwrap();
    }
    doc.add_page(page).unwrap();
    if let Some(encryption) = encryption {
        doc.set_encryption(encryption).unwrap();
    }
    doc.finish().unwrap()
}

fn form(filled: bool) -> Vec<u8> {
    form_with(filled, None)
}

fn values(bytes: &[u8]) -> Vec<(String, FieldValue)> {
    let form = Document::open(bytes).unwrap().form().unwrap().unwrap();
    form.fields.into_iter().map(|f| (f.name, f.value)).collect()
}

fn fdf(body: &str) -> Fdf {
    try_fdf(body).unwrap()
}

fn try_fdf(body: &str) -> telchar_syntax::Result<Fdf> {
    Fdf::parse(format!("%FDF-1.2\n1 0 obj\n<</FDF<<{body}>>>>\nendobj\ntrailer\n<</Root 1 0 R>>\n%%EOF").as_bytes())
}

/// Sets an entry of a field.
fn patch(bytes: &[u8], name: &str, key: &'static str, value: impl Into<Object>) -> Vec<u8> {
    let file = PdfFile::parse(bytes).unwrap();
    let id = Document::open(bytes).unwrap().form().unwrap().unwrap().field(name).unwrap().id;
    let mut update = IncrementalUpdate::new(&file);
    update.set(id, file.get_dictionary(id).unwrap().with(key, value)).unwrap();
    update.write().unwrap()
}

#[test]
fn fields_round_trip() {
    let filled = form(true);
    let source = Document::open(&filled).unwrap();
    let exported = source.export_fields(&FieldSelection::All).unwrap().with_source("Formular Ä.pdf");
    let names: Vec<&str> = exported.fields.iter().map(|f| f.name.as_str()).collect();
    // Neither the password nor the button.
    assert_eq!(names.len(), 6);
    assert!(!names.contains(&"pin") && !names.contains(&"send"));
    assert_eq!(exported.field("country").unwrap().value, Some("AT".into()));
    assert_eq!(exported.field("card").unwrap().value, Some(FdfValue::state("Visa").unwrap()));

    let read = Fdf::parse(&exported.write().unwrap()).unwrap();
    assert_eq!(read.version, Version::PDF_2_0);
    assert_eq!(read.source.as_deref(), Some("Formular Ä.pdf"));
    assert_eq!(read.source_id, exported.source_id);
    assert_eq!(read.is_from(&source), Some(true));
    for field in &exported.fields {
        assert_eq!(read.field(&field.name), Some(field));
    }

    let empty = form(false);
    let target = Document::open(&empty).unwrap();
    let mut filler = target.fill_form().unwrap();
    assert_eq!(filler.import(&read).unwrap(), Default::default());
    let result = filler.finish().unwrap();
    assert_eq!(values(&result), values(&filled));
    assert_eq!(Document::open(&result).unwrap().check(), vec![]);

    // Empty data clear the form again.
    let cleared = target.export_fields(&FieldSelection::All).unwrap();
    assert_eq!(cleared.field("news").unwrap().value, Some(FdfValue::state("Off").unwrap()));
    let again = Document::open(&result).unwrap();
    let mut filler = again.fill_form().unwrap();
    filler.import(&Fdf::parse(&cleared.write().unwrap()).unwrap()).unwrap();
    assert_eq!(values(&filler.finish().unwrap()), values(&empty));
}

#[test]
fn what_is_exported() {
    let bytes = form(true);
    let doc = Document::open(&bytes).unwrap();
    let count = |selection: FieldSelection| doc.export_fields(&selection).unwrap().fields.len();
    assert_eq!(count(FieldSelection::Only(vec!["person".into()])), 2);
    assert_eq!(count(FieldSelection::AllExcept(vec!["person".into()])), 4);

    // NoExport, and a field that names a file.
    let hidden = patch(&bytes, "news", "Ff", 4);
    let fields = Document::open(&hidden).unwrap().export_fields(&FieldSelection::All).unwrap();
    assert!(fields.field("news").is_none());
    let select = patch(&bytes, "person.name", "Ff", 1 << 20);
    let error = Document::open(&select).unwrap().export_fields(&FieldSelection::All).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported("12.7.6.2"));
}

#[test]
fn files_of_other_programs() {
    let read = fdf("/F(form.pdf)/Status(Thank you)/Target(main)/JavaScript<<>>/ID[<01><02>]/Encoding/utf_8
        /Fields[<</T(person)/Kids[<</T(name)/V(J\\303\\266rg)>><</T(address)/Kids[<</T(city)/V()>>]>>]>>
        <</T(list)/V[(one)(two)]>><</T(send)/A<<>>/V<</F(x)>>>><</T(news)/SetFf 1/ClrF 2/F 4>><</T(empty)>>]");
    assert_eq!(read.source.as_deref(), Some("form.pdf"));
    assert_eq!((read.status.as_deref(), read.target.as_deref()), (Some("Thank you"), Some("main")));
    assert_eq!(read.ignored, ["JavaScript"]);
    assert_eq!(read.source_id, Some((vec![1], vec![2])));
    assert_eq!(read.field("person.name").unwrap().value, Some("Jörg".into()));
    assert_eq!(read.field("person.address.city").unwrap().value, Some("".into()));
    assert_eq!(read.field("list").unwrap().value, Some(FdfValue::Selected(vec!["one".into(), "two".into()])));
    assert_eq!(read.field("send").unwrap().ignored, ["V", "A"]);
    let news = read.field("news").unwrap();
    assert_eq!((news.flags.apply(2), news.widget_flags.apply(2)), (3, 4));
    // Fields without data are not kept.
    assert!(read.field("empty").is_none() && read.field("person").is_none());
}

#[test]
fn fields_that_are_indirect_objects() {
    let bytes = b"%FDF-1.2\n1 0 obj<</Version/1.7/FDF<</Fields 2 0 R>>>>endobj\n2 0 obj[3 0 R]endobj
3 0 obj<</T(a)/Kids[4 0 R]>>endobj\n4 0 obj<</T(b)/V 5 0 R>>endobj
5 0 obj<</Length 4>>stream\nlong\nendstream endobj\ntrailer<</Root 1 0 R>>\n%%EOF";
    let read = Fdf::parse(bytes).unwrap();
    assert_eq!(read.version, Version::PDF_1_7);
    assert_eq!(read.field("a.b").unwrap().value, Some("long".into()));
}

#[test]
fn encodings() {
    let value = |encoding: &str, text: &str| {
        let read = try_fdf(&format!("/Encoding/{encoding}/Fields[<</T(a)/V{text}>>]"));
        read.map(|f| f.fields[0].value.clone().unwrap())
    };
    assert_eq!(value("PDFDocEncoding", "(\\344)").unwrap(), "ä".into());
    assert_eq!(value("utf_8", "<FEFF00E4>").unwrap(), "ä".into());
    assert!(value("utf_8", "<E4>").is_err());
    assert_eq!(value("Shift_JIS", "(abc)").unwrap(), "abc".into());
    assert_eq!(value("Shift_JIS", "<83E5>").unwrap_err().kind, ErrorKind::Unsupported("12.7.8.3"));
    assert_eq!(value("Shift_JIS", "<5C>").unwrap_err().kind, ErrorKind::Unsupported("12.7.8.3"));
    let utf_16 = try_fdf("/Encoding/utf_16/Fields[<</T<0061>/V<D83DDE00>>>]").unwrap();
    assert_eq!(utf_16.field("a").unwrap().value, Some("😀".into()));
    assert!(try_fdf("/Encoding/utf_16/Fields[<</T<61>>>]").is_err());
}

#[test]
fn invalid_form_data() {
    let error = |body: &str| try_fdf(body).unwrap_err().to_string();
    assert!(error("/Fields 1").contains("array"));
    assert!(error("/Fields[1]").contains("dictionary"));
    assert!(error("/Fields[<</V(a)>>]").contains("partial name"));
    assert!(error("/Fields[<</T(a)/Ff(x)>>]").contains("integer"));
    assert!(error("/Fields[]/Pages[]").contains("Pages"));
    assert!(error("/ID[(a)]").contains("two byte strings"));
    assert!(error("/Annots[<</Subtype/Text>>]").contains("Page"));
    assert!(error("/Annots[<</Page 0>>]").contains("Subtype"));
    assert!(error("/Annots[<</Page -1/Subtype/Text>>]").contains("Page"));
    // A field that is its own child.
    let cyclic = b"%FDF-1.2\n1 0 obj<</FDF<</Fields[2 0 R]>>>>endobj 2 0 obj<</T(a)/Kids[2 0 R 2 0 R]>>endobj trailer<</Root 1 0 R>>";
    assert_eq!(Fdf::parse(cyclic).unwrap_err().kind, ErrorKind::LimitExceeded);

    let fails = |fdf: Fdf| fdf.write().unwrap_err().to_string();
    assert!(fails(Fdf::new().with_field("a", "1").with_field("a", "2")).contains("twice"));
    assert!(fails(Fdf::new().with_field("a", "1").with_field("a.b", "2")).contains("children"));
    assert!(fails(Fdf::new().with_field("a..b", "1")).contains("no name"));
    let mut status = Fdf::new();
    status.status = Some("日本".into());
    assert!(fails(status).contains("PDFDocEncoding"));
    assert_eq!(Fdf::parse(&Fdf::new().write().unwrap()).unwrap().fields, vec![]);
}

#[test]
fn import_is_all_or_nothing() {
    let bytes = form(false);
    let doc = Document::open(&bytes).unwrap();
    let mut filler = doc.fill_form().unwrap();
    for (name, value) in [
        ("country", "XX".into()),
        ("card", FdfValue::state("Amex").unwrap()),
        ("pin", "1234".into()),
        ("person.name", FdfValue::state("On").unwrap()),
    ] {
        let data = Fdf::new().with_field("person.address.city", "Wien").with_field(name, value);
        assert!(filler.import(&data).is_err(), "{name}");
    }
    let twice = Fdf::new().with_field("news", "Yes").with_field("news", "Off");
    assert!(filler.import(&twice).is_err());

    // Unknown fields and the value of a button are reported.
    let mut data = Fdf::new().with_field("other", "1").with_field("send", "x").with_field("country", "DE");
    data.fields[2].ignored.push("AA".into());
    let report = filler.import(&data).unwrap();
    assert_eq!(report.unknown, ["other"]);
    assert_eq!(report.ignored, [("send".into(), "V".into()), ("country".into(), "AA".to_owned())]);
    let result = values(&filler.finish().unwrap());
    assert!(result.contains(&("person.address.city".into(), FieldValue::None)));
    assert!(result.contains(&("country".into(), FieldValue::Selected(vec!["Deutschland".into()]))));
}

#[test]
fn flags() {
    let bytes = form(true);
    let doc = Document::open(&bytes).unwrap();
    let mut filler = doc.fill_form().unwrap();
    // Read-only and hidden; a second one becomes a multi-line field.
    filler.import(&fdf("/Fields[<</T(news)/SetFf 1/SetF 2>><</T(person)/Kids[<</T(name)/SetFf 4096>>]>>]")).unwrap();
    let result = filler.finish().unwrap();
    let result = Document::open(&result).unwrap();
    assert_eq!(result.check(), vec![]);
    let form = result.form().unwrap().unwrap();
    let news = form.field("news").unwrap();
    assert!(news.read_only);
    assert_eq!(result.file().get_dictionary(news.widgets[0]).unwrap().get_integer("F").unwrap() & 2, 2);
    let name = result.file().get_dictionary(form.field("person.name").unwrap().id).unwrap();
    assert_eq!(name.get_integer("Ff"), Some(4096));
    assert_eq!(form.field("person.name").unwrap().value, FieldValue::Text("Jörg Müller".into()));

    // A check box cannot become a push-button.
    let mut filler = doc.fill_form().unwrap();
    let error = filler.import(&fdf("/Fields[<</T(news)/SetFf 65536>>]")).unwrap_err();
    assert!(error.to_string().contains("type of the field"));
}

#[test]
fn permissions() {
    let only_forms = Permissions { fill_forms: true, ..Permissions::NONE };
    let encryption =
        Encryption::new("", "owner").with_algorithm(EncryptionAlgorithm::Aes256Gcm).with_permissions(only_forms);
    let bytes = form_with(false, Some(encryption));
    let doc = Document::open(&bytes).unwrap();
    let mut filler = doc.fill_form().unwrap();
    filler.import(&Fdf::new().with_field("person.name", "x")).unwrap();
    let error = filler.import(&fdf("/Fields[<</T(news)/SetFf 1>>]")).unwrap_err();
    assert!(error.to_string().contains("does not permit"));
}

/// Two pages with comments, an answer, a window and an attached file.
fn commented() -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let mut first = PageBuilder::new(Rect::from_size(400.0, 400.0));
    let note = Annotation::note(50.0, 300.0, NoteIcon::Comment)
        .with_contents("Größe prüfen")
        .with_author("Zoë")
        .with_popup(Rect::new(200.0, 200.0, 380.0, 300.0), true);
    let note = first.add_annotation(&mut doc, note).unwrap();
    let answer = Annotation::note(50.0, 300.0, NoteIcon::Comment).with_contents("Erledigt").in_reply_to(note);
    first.add_annotation(&mut doc, answer).unwrap();
    first.add_annotation(&mut doc, Annotation::caret(Rect::new(10.0, 10.0, 60.0, 40.0)).with_name("box")).unwrap();
    doc.add_page(first).unwrap();
    let mut second = PageBuilder::new(Rect::from_size(400.0, 400.0));
    let file = doc.add_file(&AttachedFile::embedded("data.txt", "data")).unwrap();
    second
        .add_annotation(
            &mut doc,
            Annotation::new(AnnotationKind::File(FileAttachment::new(Rect::new(20.0, 80.0, 40.0, 100.0), file))),
        )
        .unwrap();
    doc.add_page(second).unwrap();
    doc.finish().unwrap()
}

fn blank(pages: usize) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    for _ in 0..pages {
        doc.add_page(PageBuilder::new(Rect::from_size(400.0, 400.0))).unwrap();
    }
    doc.finish().unwrap()
}

fn export(bytes: &[u8]) -> Fdf {
    let mut fdf = Fdf::new();
    Document::open(bytes).unwrap().export_annotations(&mut fdf, |_, _| true).unwrap();
    Fdf::parse(&fdf.write().unwrap()).unwrap()
}

#[test]
fn annotations_round_trip() {
    let source = commented();
    let data = export(&source);
    let types: Vec<(usize, &str)> = data.annotations().iter().map(|a| (a.page, a.subtype.as_str())).collect();
    assert_eq!(types, [(0, "Text"), (0, "Text"), (0, "Caret"), (0, "Popup"), (1, "FileAttachment")]);
    let [note, answer, ..] = data.annotations() else { panic!() };
    assert_eq!((note.contents.as_deref(), note.author.as_deref()), (Some("Größe prüfen"), Some("Zoë")));
    // The annotation got a name so that the answer can refer to it.
    assert!(note.name.is_some() && answer.reply_to == note.name);
    assert!(data.annotations().iter().all(|a| !a.dict.contains_key("P")));

    let empty = blank(2);
    let target = Document::open(&empty).unwrap();
    let mut annotator = target.annotate().unwrap();
    let report = annotator.import(&data).unwrap();
    assert_eq!((report.added.len(), report.skipped.len()), (5, 0));
    let result = annotator.finish().unwrap();
    let result_doc = Document::open(&result).unwrap();
    assert_eq!(result_doc.check(), vec![]);
    let pages = result_doc.pages().unwrap();
    let on_first = result_doc.annotations(&pages[0]).unwrap();
    assert_eq!(on_first.len(), 4);
    assert_eq!(on_first[1].dict.get_reference("IRT"), on_first[0].id.map(|id| id.object()));
    assert_eq!(on_first[0].dict.get_reference("Popup"), on_first[3].id.map(|id| id.object()));
    assert_eq!(on_first[0].dict.get_reference("P"), Some(pages[0].id));
    assert!(on_first.iter().all(|a| !a.dict.contains_key("Page")));
    assert!(on_first[0].has_appearance);
    assert_eq!(result_doc.annotations(&pages[1]).unwrap()[0].subtype, "FileAttachment");

    // Again: what has a name is there already, and so is its window.
    let mut annotator = result_doc.annotate().unwrap();
    let report = annotator.import(&data).unwrap();
    assert_eq!(report.skipped.len(), 2);
    assert_eq!(report.added.len(), 2);
    let again = annotator.finish().unwrap();
    let again = Document::open(&again).unwrap();
    assert_eq!(again.check(), vec![]);
    let on_first = again.annotations(&again.pages().unwrap()[0]).unwrap();
    assert_eq!(on_first[4].dict.get_reference("IRT"), on_first[0].id.map(|id| id.object()));
}

#[test]
fn selecting_annotations() {
    let source = commented();
    let doc = Document::open(&source).unwrap();
    let mut data = Fdf::new();
    doc.export_annotations(&mut data, |page, info| page == 0 && info.subtype == "Caret").unwrap();
    // Both can be in one file, also in several steps.
    doc.export_annotations(&mut data, |page, _| page == 1).unwrap();
    let data = Fdf::parse(&data.write().unwrap()).unwrap();
    assert_eq!(data.annotations().len(), 2);
    // An answer without the annotation, which has no name.
    let error = doc.export_annotations(&mut Fdf::new(), |_, a| a.contents.as_deref() == Some("Erledigt")).unwrap_err();
    assert!(error.to_string().contains("no name NM"));
}

#[test]
fn annotations_of_other_programs() {
    let target = blank(1);
    let doc = Document::open(&target).unwrap();
    let import = |body: &str| {
        let mut annotator = doc.annotate().unwrap();
        annotator.import(&fdf(&format!("/Annots[{body}]")))?;
        annotator.finish()
    };
    // Actions do not get into the document.
    let body = "<</Type/Annot/Subtype/Highlight/Page 0/Rect[10 10 90 20]/QuadPoints[10 20 90 20 10 10 90 10]/C[1 1 0]
        /NM(h)/Contents(x)/A<</S/JavaScript/JS(app.alert)>>/AA<<>>/OC 9 0 R>>
        <</Subtype/Text/Page 0/Rect[0 0 9 9]/IRT(h)/Contents(answer)>>";
    let bytes = import(body).unwrap();
    let result = Document::open(&bytes).unwrap();
    let annotations = result.annotations(&result.pages().unwrap()[0]).unwrap();
    assert_eq!(annotations.len(), 2);
    assert_eq!(annotations[0].color, Some(DeviceColor::Rgb(1.0, 1.0, 0.0)));
    assert!(["A", "AA", "OC"].iter().all(|key| !annotations[0].dict.contains_key(key)));
    assert_eq!(annotations[1].dict.get_reference("IRT"), annotations[0].id.map(|id| id.object()));

    let error = |body: &str| import(body).unwrap_err().to_string();
    assert!(error("<</Subtype/Link/Page 0/Rect[0 0 9 9]>>").contains("Table 246"));
    assert!(error("<</Subtype/Text/Page 0>>").contains("Rect"));
    assert!(error("<</Subtype/Text/Page 0/Rect[0 0 9(x)]>>").contains("Rect"));
    assert!(error("<</Subtype/Text/Page 0/Rect[0 0 9 9]/IRT(q)>>").contains("does not exist"));
    let twice = "<</Subtype/Text/Page 0/Rect[0 0 9 9]/NM(n)>>";
    assert!(error(&format!("{twice}{twice}")).contains("two annotations"));
    assert_eq!(import("<</Subtype/Text/Page 1/Rect[0 0 9 9]>>").unwrap_err().kind, ErrorKind::InvalidDocument);
}

#[test]
fn annotations_in_layers_are_not_exported() {
    let mut doc = DocumentBuilder::new();
    let layer = doc.add_layer(Layer::new("Layer")).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
    let mut note = Annotation::note(50.0, 50.0, NoteIcon::Comment);
    note.visibility = Some(layer.into());
    page.add_annotation(&mut doc, note).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let error = Document::open(&bytes).unwrap().export_annotations(&mut Fdf::new(), |_, _| true).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported("8.11"));
}

#[test]
fn buttons_that_export_the_same() {
    let opt = Object::Array(vec![PdfString::literal("same").into(), PdfString::literal("same").into()]);
    let mut bytes = patch(&form(false), "card", "Opt", opt);
    for state in ["Eurocard", "Visa"] {
        let doc = Document::open(&bytes).unwrap();
        let mut filler = doc.fill_form().unwrap();
        filler.import(&Fdf::new().with_field("card", FdfValue::state(state).unwrap())).unwrap();
        let filled = filler.finish().unwrap();
        let data = Document::open(&filled).unwrap().export_fields(&FieldSelection::All).unwrap();
        assert_eq!(data.field("card").unwrap().value, Some(FdfValue::state(state).unwrap()));
        bytes = filled;
    }
}
