#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Creating, reading, filling in and checking interactive forms
//! (ISO 32000-2 12.7).

use telchar_document::{
    Access, Action, Alignment, Article, BorderStyle, CheckBox, ChoiceField, ChoiceKind, ChoiceOption, Destination,
    DeviceColor, Document, DocumentBuilder, Encryption, EncryptionAlgorithm, Field, FieldFont, FieldKind,
    FieldSelection, FieldType, FieldValue, FontId, Mark, PageBuilder, Permissions, RadioButtons, Rect, SubmitFormat,
    SubmitOptions, Target, TextField, TextStyle, Type3Font, Type3Glyph, Widget,
};
use telchar_file::{IncrementalUpdate, PdfFile};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, PdfString};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const CFF: &[u8] = include_bytes!("../../../tests/fixtures/fonts/TelcharTestCFF.otf");

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(400.0, 400.0))
}

fn builder() -> (DocumentBuilder, FieldFont) {
    let mut doc = DocumentBuilder::new();
    let font: FontId = doc.add_font(INTER).unwrap();
    let font = doc.add_field_font(font).unwrap();
    (doc, font)
}

fn rect(row: usize) -> Rect {
    let y = 370.0 - 30.0 * row as f64;
    Rect::new(20.0, y, 220.0, y + 20.0)
}

/// A form with a field of every type.
fn sample() -> Vec<u8> {
    let (mut doc, font) = builder();
    let mut page = page();
    let style = TextStyle::new(font, 11.0);

    let name = TextField { value: "Jörg".into(), default: "Name".into(), ..TextField::new(style) };
    let name = doc.add_field(Field::text("person.name", name).with_description("Name")).unwrap();
    page.add_widget(&mut doc, name, Widget::new(rect(0))).unwrap();

    let city = doc.add_field(Field::text("person.address.city", TextField::new(TextStyle::new(font, 0.0)))).unwrap();
    page.add_widget(&mut doc, city, Widget::new(rect(1)).with_background(DeviceColor::Gray(0.9))).unwrap();

    let notes = TextField { multiline: true, ..TextField::new(style) };
    let notes = doc.add_field(Field::text("notes", notes)).unwrap();
    page.add_widget(&mut doc, notes, Widget::new(Rect::new(20.0, 20.0, 220.0, 80.0))).unwrap();

    let code = TextField { comb: true, max_length: Some(5), ..TextField::new(style) };
    let code = doc.add_field(Field::text("code", code)).unwrap();
    page.add_widget(&mut doc, code, Widget::new(rect(2))).unwrap();

    let news = doc.add_field(Field::check_box("news", true)).unwrap();
    page.add_widget(&mut doc, news, Widget::new(Rect::new(20.0, 280.0, 35.0, 295.0))).unwrap();

    let card = doc.add_field(Field::radio("card", Some("Visa"))).unwrap();
    for (i, option) in ["Visa", "Eurocard"].into_iter().enumerate() {
        let x = 60.0 + 30.0 * i as f64;
        let widget = Widget::new(Rect::new(x, 280.0, x + 15.0, 295.0)).with_option(option);
        page.add_widget(&mut doc, card, widget).unwrap();
    }

    let countries = vec![ChoiceOption::exporting("Österreich", "AT"), ChoiceOption::exporting("Deutschland", "DE")];
    let mut country = ChoiceField::combo_box(style, countries);
    (country.sort, country.selected) = (true, vec!["Deutschland".into()]);
    let country = doc.add_field(Field::choice("country", country)).unwrap();
    page.add_widget(&mut doc, country, Widget::new(rect(4))).unwrap();

    let options = ["one", "two", "three", "four"].map(ChoiceOption::new).to_vec();
    let mut list = ChoiceField::list_box(style, options);
    list.kind = ChoiceKind::ListBox { multi_select: true, top: 1 };
    list.selected = vec!["four".into(), "two".into()];
    let list = doc.add_field(Field::choice("list", list)).unwrap();
    page.add_widget(&mut doc, list, Widget::new(Rect::new(240.0, 200.0, 380.0, 260.0))).unwrap();

    let reset = Action::Reset(FieldSelection::AllExcept(vec!["person".into()]));
    let reset = doc.add_field(Field::button("reset", style, "Löschen", Some(reset))).unwrap();
    page.add_widget(&mut doc, reset, Widget::new(Rect::new(240.0, 20.0, 320.0, 40.0))).unwrap();
    doc.add_page(page).unwrap();
    doc.finish().unwrap()
}

/// The dictionary and content of the appearance `N` of a field's widget.
fn appearance(doc: &Document<'_>, name: &str, widget: usize) -> (Dictionary, String) {
    let widget = doc.form().unwrap().unwrap().field(name).unwrap().widgets[widget];
    let widget = doc.file().get_dictionary(widget).unwrap();
    let Object::Dictionary(ap) = widget.get("AP").unwrap() else { panic!() };
    let Some(IndirectBody::Stream(stream)) = doc.file().get(ap.get_reference("N").unwrap()).unwrap() else { panic!() };
    let data = telchar_filters::decode_stream(&stream, &Default::default()).unwrap();
    // Literal strings are easier to compare than hexadecimal ones.
    let mut text = String::new();
    for (i, part) in data.iter().map(|&b| char::from(b)).collect::<String>().split(['<', '>']).enumerate() {
        if i % 2 == 0 {
            text.push_str(part);
        } else {
            let byte = |i: usize| char::from(u8::from_str_radix(&part[i..i + 2], 16).unwrap());
            text.push('(');
            text.extend((0..part.len()).step_by(2).map(byte));
            text.push(')');
        }
    }
    (stream.dict, text)
}

fn value(doc: &Document<'_>, name: &str) -> FieldValue {
    doc.form().unwrap().unwrap().field(name).unwrap().value.clone()
}

fn selected(texts: &[&str]) -> FieldValue {
    FieldValue::Selected(texts.iter().map(|&t| t.to_owned()).collect())
}

/// Changes one object of a file.
fn change(bytes: &[u8], id: ObjectId, change: impl FnOnce(&mut Dictionary)) -> Vec<u8> {
    let file = PdfFile::parse(bytes).unwrap();
    let mut dict = file.get_dictionary(id).unwrap();
    change(&mut dict);
    let mut update = IncrementalUpdate::new(&file);
    update.set(id, dict).unwrap();
    update.write().unwrap()
}

fn change_field(bytes: &[u8], name: &str, f: impl FnOnce(&mut Dictionary)) -> Vec<u8> {
    let id = Document::open(bytes).unwrap().form().unwrap().unwrap().field(name).unwrap().id;
    change(bytes, id, f)
}

fn change_form(bytes: &[u8], f: impl FnOnce(&mut Dictionary)) -> Vec<u8> {
    let id = Document::open(bytes).unwrap().catalog().get_reference("AcroForm").unwrap();
    change(bytes, id, f)
}

#[test]
fn all_types_are_read_back() {
    let bytes = sample();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let form = doc.form().unwrap().unwrap();
    assert!(!form.has_xfa);
    let names: Vec<&str> = form.fields.iter().map(|f| f.name.as_str()).collect();
    let expected = ["person.name", "person.address.city", "notes", "code", "news", "card", "country", "list", "reset"];
    assert_eq!(names, expected);
    let name = form.field("person.name").unwrap();
    assert_eq!((&name.value, &name.default), (&"Jörg".into(), &"Name".into()));
    assert_eq!(name.description.as_deref(), Some("Name"));
    let code = FieldType::Text { multiline: false, password: false, max_length: Some(5) };
    assert_eq!(form.field("code").unwrap().field_type, code);
    assert_eq!(form.field("news").unwrap().value, selected(&["Yes"]));
    let card = form.field("card").unwrap();
    let options = vec!["Visa".into(), "Eurocard".into()];
    assert_eq!(card.field_type, FieldType::Radio { options, always_one: false });
    assert_eq!((&card.value, card.widgets.len()), (&selected(&["Visa"]), 2));
    let FieldType::Choice { options, .. } = &form.field("country").unwrap().field_type else { panic!() };
    assert_eq!(options[0], ChoiceOption::exporting("Deutschland", "DE"));
    assert_eq!(value(&doc, "list"), selected(&["two", "four"]));
    assert_eq!(form.field("reset").unwrap().field_type, FieldType::Button);

    let (dict, text) = appearance(&doc, "person.name", 0);
    assert!(text.contains("/Tx BMC") && text.contains("(J\u{f6}rg) Tj"), "{text}");
    assert_eq!(Rect::from_object(dict.get("BBox").unwrap()).unwrap(), Rect::from_size(200.0, 20.0));
    // The first option is scrolled away.
    let (_, text) = appearance(&doc, "list", 0);
    assert!(!text.contains("(one)") && text.contains("(two)") && text.contains("(four)"), "{text}");
    // The action of the button names a non-terminal field.
    let reset = doc.file().get_dictionary(form.field("reset").unwrap().id).unwrap();
    assert!(reset.get_dictionary("A").unwrap().contains_key("Fields"));
}

#[test]
fn filling_in() {
    let bytes = sample();
    let doc = Document::open(&bytes).unwrap();
    let mut form = doc.fill_form().unwrap();
    form.set_text("person.name", "Zoë (neu)").unwrap().set_text("person.address.city", "Wien").unwrap();
    form.set_text("notes", "Erste Zeile\nund ein langer Text, der auf mehrere Zeilen verteilt wird").unwrap();
    form.set_text("code", "A1").unwrap().set_checked("news", false).unwrap();
    form.select("card", &["Eurocard"]).unwrap().select("country", &["Österreich"]).unwrap();
    form.select("list", &["three"]).unwrap();
    let filled = form.finish().unwrap();
    assert!(filled.starts_with(&bytes), "an incremental update");

    let doc = Document::open(&filled).unwrap();
    assert_eq!(doc.check(), vec![]);
    assert_eq!(value(&doc, "person.name"), "Zoë (neu)".into());
    assert_eq!(value(&doc, "news"), FieldValue::None);
    assert_eq!(value(&doc, "card"), selected(&["Eurocard"]));
    assert_eq!(value(&doc, "country"), selected(&["Österreich"]));
    assert_eq!(value(&doc, "list"), selected(&["three"]));
    let (_, text) = appearance(&doc, "person.name", 0);
    assert!(text.contains("(Zo\u{eb} (neu)) Tj") && !text.contains("J\u{f6}rg"), "{text}");
    assert_eq!(text.matches("/Tx BMC").count(), 1);
    // The background is kept.
    let (_, text) = appearance(&doc, "person.address.city", 0);
    assert!(text.contains("0.9 g") && text.contains("(Wien) Tj"), "{text}");
    let (_, text) = appearance(&doc, "notes", 0);
    assert!(text.contains("(Erste Zeile) Tj") && text.matches(" Tj").count() >= 3, "{text}");
    let (_, text) = appearance(&doc, "code", 0);
    assert!(text.contains("(A) Tj") && text.contains("(1) Tj"), "{text}");

    // No-break spaces look like spaces, but stay in the value.
    let mut form = doc.fill_form().unwrap();
    form.set_text("person.name", "5\u{A0}km").unwrap();
    let spaced = form.finish().unwrap();
    let spaced = Document::open(&spaced).unwrap();
    assert_eq!(value(&spaced, "person.name"), "5\u{A0}km".into());
    assert!(appearance(&spaced, "person.name", 0).1.contains("(5 km) Tj"));

    // Back to the default values; the other fields are kept.
    let mut form = doc.fill_form().unwrap();
    form.reset(&FieldSelection::AllExcept(vec!["person.address".into()])).unwrap();
    let reset = form.finish().unwrap();
    let doc = Document::open(&reset).unwrap();
    assert_eq!(doc.check(), vec![]);
    assert_eq!(value(&doc, "person.name"), "Name".into());
    assert_eq!(value(&doc, "person.address.city"), "Wien".into());
    assert_eq!((value(&doc, "notes"), value(&doc, "list")), (FieldValue::None, FieldValue::None));
    assert_eq!((value(&doc, "news"), value(&doc, "card")), (selected(&["Yes"]), selected(&["Visa"])));
    // Without changes, the file stays the same.
    assert_eq!(doc.fill_form().unwrap().finish().unwrap(), reset);
}

#[test]
fn filling_in_refuses_wrong_values() {
    let bytes = sample();
    let doc = Document::open(&bytes).unwrap();
    let mut form = doc.fill_form().unwrap();
    assert!(form.set_text("missing", "x").is_err());
    assert!(form.set_text("person", "x").is_err(), "not a terminal field");
    assert!(form.set_text("code", "123456").is_err(), "MaxLen");
    assert!(form.set_text("person.name", "two\nlines").is_err());
    assert!(form.set_text("person.name", "漢").unwrap_err().to_string().contains("U+6F22"));
    assert!(form.set_text("news", "x").is_err());
    assert!(form.set_checked("card", true).is_err());
    assert!(form.select("card", &["Amex"]).is_err());
    assert!(form.select("card", &["Visa", "Eurocard"]).is_err());
    assert!(form.select("country", &["Schweiz"]).is_err(), "not editable");
    assert!(form.select("country", &["Österreich", "Deutschland"]).is_err());
    assert!(form.select("list", &["two", "two"]).is_err());
    assert!(form.set_text("reset", "x").is_err());
    assert_eq!(form.finish().unwrap(), bytes, "failed changes have no effect");
    let mut empty = DocumentBuilder::new();
    empty.add_page(page()).unwrap();
    let empty = empty.finish().unwrap();
    assert!(Document::open(&empty).unwrap().form().unwrap().is_none());
    assert!(Document::open(&empty).unwrap().fill_form().is_err());
}

#[test]
fn several_widgets_and_export_values() {
    let (mut doc, font) = builder();
    let (mut first, mut second) = (page(), page());
    let text = doc.add_field(Field::text("text", TextField::new(TextStyle::new(font, 0.0)))).unwrap();
    first.add_widget(&mut doc, text, Widget::new(rect(0))).unwrap();
    let upright = Widget { rotation: 90, ..Widget::new(Rect::new(20.0, 20.0, 40.0, 220.0)) };
    second.add_widget(&mut doc, text, upright).unwrap();
    // Names cannot represent this value.
    let check_box = CheckBox { checked: true, default: false, export: "да".into() };
    let check = doc.add_field(Field::new("check", FieldKind::CheckBox(check_box))).unwrap();
    first.add_widget(&mut doc, check, Widget::new(rect(1))).unwrap();
    second.add_widget(&mut doc, check, Widget::new(rect(1)).with_mark(Mark::Cross, DeviceColor::BLACK)).unwrap();
    let radio = RadioButtons { value: Some("ü".into()), in_unison: true, always_one: true, default: None };
    let radio = doc.add_field(Field::new("radio", FieldKind::Radio(radio))).unwrap();
    for (i, option) in ["a", "ü", "ü"].into_iter().enumerate() {
        first.add_widget(&mut doc, radio, Widget::new(rect(3 + i)).with_option(option)).unwrap();
    }
    doc.add_page(first).unwrap();
    doc.add_page(second).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    assert_eq!((value(&doc, "check"), value(&doc, "radio")), (selected(&["да"]), selected(&["ü"])));

    let mut form = doc.fill_form().unwrap();
    form.set_text("text", "twice").unwrap().set_checked("check", false).unwrap().select("radio", &["a"]).unwrap();
    assert!(form.select("radio", &[]).is_err(), "NoToggleToOff");
    let filled = form.finish().unwrap();
    let doc = Document::open(&filled).unwrap();
    assert_eq!(doc.check(), vec![]);
    let form = doc.form().unwrap().unwrap();
    assert_eq!((value(&doc, "check"), value(&doc, "radio")), (FieldValue::None, selected(&["a"])));
    let states = |name: &str| -> Vec<String> {
        let widgets = &form.field(name).unwrap().widgets;
        let state = |id: &ObjectId| {
            let widget = doc.file().get_dictionary(*id).unwrap();
            String::from_utf8(widget.get_name("AS").unwrap().as_bytes().to_vec()).unwrap()
        };
        widgets.iter().map(state).collect()
    };
    assert_eq!(states("check"), ["Off", "Off"]);
    assert_eq!(states("radio"), ["0", "Off", "Off"]);
    for widget in 0..2 {
        let (dict, text) = appearance(&doc, "text", widget);
        assert!(text.contains("(twice) Tj"));
        assert_eq!(dict.contains_key("Matrix"), widget == 1);
        assert_eq!(Rect::from_object(dict.get("BBox").unwrap()).unwrap(), Rect::from_size(200.0, 20.0));
    }
}

#[test]
fn other_scripts_need_type_0_fonts() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    let font = doc.add_field_font_with(font, "Жук").unwrap();
    let text = TextField { value: "Жук 1".into(), ..TextField::new(TextStyle::new(font, 12.0)) };
    let text = doc.add_field(Field::text("text", text)).unwrap();
    let mut page = page();
    page.add_widget(&mut doc, text, Widget::new(rect(0))).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let mut form = doc.fill_form().unwrap();
    assert!(form.set_text("text", "Жж").is_err(), "the subset does not have this letter");
    form.set_text("text", "кук").unwrap();
    let filled = form.finish().unwrap();
    assert_eq!(value(&Document::open(&filled).unwrap(), "text"), "кук".into());

    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(CFF).unwrap();
    let font = doc.add_field_font(font).unwrap();
    let text = TextField { value: "A".into(), ..TextField::new(TextStyle::new(font, 12.0)) };
    doc.add_field(Field::text("text", text)).unwrap();
    doc.add_page(PageBuilder::new(Rect::from_size(10.0, 10.0))).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(Document::open(&bytes).unwrap().check(), vec![]);
    // Others type with the font, so it is an OpenType program (Table 124).
    let file = PdfFile::parse(&bytes).unwrap();
    let is_program = |id: &ObjectId| {
        let body = file.get(*id).unwrap();
        let dict = body.as_ref().and_then(|b| b.as_stream()).map(|s| &s.dict);
        dict.and_then(|d| d.get_name("Subtype")).is_some_and(|name| name == "OpenType")
    };
    assert_eq!(file.object_ids().filter(is_program).count(), 1);
    let foreign = DocumentBuilder::new().add_font(INTER).unwrap();
    assert!(DocumentBuilder::new().add_field_font(foreign).is_err());
}

#[test]
fn fallback_font() {
    let bytes = sample();
    let doc = Document::open(&bytes).unwrap();
    let mut form = doc.fill_form().unwrap();
    assert!(form.set_fallback_font(&b"no font"[..]).is_err());
    assert!(form.set_text("person.name", "Жук").is_err());
    form.set_fallback_font(INTER).unwrap();
    assert!(form.set_text("person.name", "漢").is_err(), "neither font has it");
    form.set_text("person.name", "Жук").unwrap().set_text("person.address.city", "Wien").unwrap();
    let filled = form.finish().unwrap();
    let doc = Document::open(&filled).unwrap();
    assert_eq!(doc.check(), vec![]);
    let (dict, text) = appearance(&doc, "person.name", 0);
    assert!(text.contains("/TelcharFB 11 Tf"), "{text}");
    let fonts = dict.get_dictionary("Resources").unwrap().get_dictionary("Font").unwrap();
    assert!(fonts.contains_key("FF1") && fonts.contains_key("TelcharFB"));
    let (_, text) = appearance(&doc, "person.address.city", 0);
    assert!(text.contains("/FF1 "), "{text}");
    // The next change uses the font of the field again.
    let mut form = doc.fill_form().unwrap();
    form.set_text("person.name", "Max").unwrap();
    let filled = form.finish().unwrap();
    assert!(appearance(&Document::open(&filled).unwrap(), "person.name", 0).1.contains("/FF1 11 Tf"));
}

#[test]
fn forms_of_other_programs() {
    // Helvetica without widths, no appearance, DA in the form only, and the
    // export value in V.
    let bytes = sample();
    let file = PdfFile::parse(&bytes).unwrap();
    let mut update = IncrementalUpdate::new(&file);
    let font = update.add(
        Dictionary::new()
            .with("Type", Object::name("Font"))
            .with("Subtype", Object::name("Type1"))
            .with("BaseFont", Object::name("Helvetica"))
            .with("Encoding", Object::name("WinAnsiEncoding")),
    );
    let bytes = update.write().unwrap();
    let bytes = change_form(&bytes, |form| {
        form.set("DR", Dictionary::new().with("Font", Dictionary::new().with("Helv", font)));
        form.set("DA", PdfString::literal(b"/Helv 0 Tf 0 0 1 rg".to_vec()));
        form.set("Q", 2);
    });
    let bytes = change_field(&bytes, "person.name", |field| {
        field.remove(b"DA");
        field.remove(b"AP");
    });
    let bytes = change_field(&bytes, "country", |field| field.set("V", PdfString::literal(b"AT".to_vec())));
    let doc = Document::open(&bytes).unwrap();
    assert!(doc.check().iter().any(|d| d.clause == "12.5.2" && d.message.contains("AP")));
    assert_eq!(value(&doc, "country"), selected(&["Österreich"]));
    let mut form = doc.fill_form().unwrap();
    form.set_text("person.name", "Müller").unwrap();
    // DR lacks the font of this field, but the old appearance has it.
    form.set_text("person.address.city", "Graz").unwrap();
    let filled = form.finish().unwrap();
    let doc = Document::open(&filled).unwrap();
    let (_, text) = appearance(&doc, "person.name", 0);
    assert!(text.contains("0 0 1 rg") && text.contains("/Helv "), "{text}");
    assert!(text.contains("(M\u{fc}ller) Tj"), "{text}");
    assert!(appearance(&doc, "person.address.city", 0).1.contains("(Graz) Tj"));
}

#[test]
fn xfa_is_not_ignored() {
    let bytes = change_form(&sample(), |form| form.set("XFA", Object::Array(vec![])));
    let doc = Document::open(&bytes).unwrap();
    assert!(doc.form().unwrap().unwrap().has_xfa);
    let mut form = doc.fill_form().unwrap();
    let error = form.set_text("person.name", "x").unwrap_err();
    assert!(error.to_string().contains("Annex K"), "{error}");
    form.remove_xfa().set_text("person.name", "x").unwrap();
    let filled = form.finish().unwrap();
    assert!(!Document::open(&filled).unwrap().form().unwrap().unwrap().has_xfa);
}

#[test]
fn encrypted_forms() {
    let build = |permissions: Permissions| {
        let (mut doc, font) = builder();
        let text = doc.add_field(Field::text("text", TextField::new(TextStyle::new(font, 12.0)))).unwrap();
        let mut page = page();
        page.add_widget(&mut doc, text, Widget::new(rect(0))).unwrap();
        doc.add_page(page).unwrap();
        doc.set_encryption(
            Encryption::new("", "owner").with_algorithm(EncryptionAlgorithm::Aes256Gcm).with_permissions(permissions),
        )
        .unwrap();
        doc.finish().unwrap()
    };
    let bytes = build(Permissions { fill_forms: true, ..Permissions::NONE });
    let doc = Document::open(&bytes).unwrap();
    let mut form = doc.fill_form().unwrap();
    form.set_text("text", "geheim").unwrap();
    let filled = form.finish().unwrap();
    assert!(!filled.windows(6).any(|w| w == b"geheim"));
    assert_eq!(value(&Document::open(&filled).unwrap(), "text"), "geheim".into());
    let bytes = build(Permissions::NONE);
    assert!(Document::open(&bytes).unwrap().fill_form().is_err());
    let owner = Document::open_with_password(&bytes, "owner").unwrap();
    assert_eq!(owner.file().encryption().unwrap().access, Access::Owner);
    assert!(owner.fill_form().is_ok());
}

#[test]
fn builder_rejects_wrong_fields() {
    let (mut doc, font) = builder();
    let style = TextStyle::new(font, 10.0);
    let text = TextField::new(style);
    let mut rejected = |field: Field, why: &str| {
        let error = doc.add_field(field).expect_err(why).to_string();
        assert!(error.contains(why), "{error}");
    };
    rejected(Field::text("a", TextField { password: true, value: "x".into(), ..text.clone() }), "passwords");
    rejected(Field::text("a", TextField { comb: true, ..text.clone() }), "comb");
    rejected(Field::text("a", TextField { max_length: Some(2), value: "abc".into(), ..text.clone() }), "MaxLen");
    rejected(Field::text("a", TextField { default: "a\nb".into(), ..text.clone() }), "single line");
    rejected(Field::text("a..b", text.clone()), "empty part");
    rejected(Field::text("", text.clone()), "empty part");
    rejected(Field::text("a", TextField::new(TextStyle::new(font, -1.0))), "font size");
    let color = DeviceColor::Rgb(2.0, 0.0, 0.0);
    rejected(Field::text("a", TextField::new(TextStyle { color, ..style })), "colour");
    let radio = RadioButtons { always_one: true, ..RadioButtons::default() };
    rejected(Field::new("a", FieldKind::Radio(radio)), "NoToggleToOff");
    let options = vec![ChoiceOption::new("x"), ChoiceOption::new("x")];
    rejected(Field::choice("a", ChoiceField::combo_box(style, options)), "two options");
    let mut choice = ChoiceField::list_box(style, vec![ChoiceOption::new("x")]);
    choice.selected = vec!["y".into()];
    rejected(Field::choice("a", choice.clone()), "no option");
    (choice.selected, choice.kind) = (vec![], ChoiceKind::ListBox { multi_select: false, top: 1 });
    rejected(Field::choice("a", choice), "TI");

    let a = doc.add_field(Field::text("a.b", text.clone())).unwrap();
    for name in ["a", "a.b", "a.b.c"] {
        assert!(doc.add_field(Field::text(name, text.clone())).is_err(), "{name}");
    }
    let mut page = page();
    assert!(page.add_widget(&mut doc, a, Widget::new(Rect::from_size(0.0, 10.0))).is_err());
    assert!(page.add_widget(&mut doc, a, Widget { rotation: 45, ..Widget::new(rect(0)) }).is_err());
    let negative = Widget::new(rect(0)).with_border(None, -1.0, BorderStyle::Solid);
    assert!(page.add_widget(&mut doc, a, negative).is_err());
    let radio = doc.add_field(Field::radio("r", None)).unwrap();
    assert!(page.add_widget(&mut doc, radio, Widget::new(rect(0))).is_err(), "no option");
    page.add_widget(&mut doc, radio, Widget::new(rect(0)).with_option("x")).unwrap();
    assert!(page.add_widget(&mut doc, radio, Widget::new(rect(1)).with_option("x")).is_err(), "not in unison");
    let full = TextField { no_scroll: true, value: "far too much text ".repeat(9), ..text.clone() };
    let full = doc.add_field(Field::text("full", full)).unwrap();
    assert!(page.add_widget(&mut doc, full, Widget::new(rect(0))).is_err(), "DoNotScroll");
    let missing = TextField { value: "漢".into(), ..text };
    let missing = doc.add_field(Field::text("missing", missing)).unwrap();
    assert!(page.add_widget(&mut doc, missing, Widget::new(rect(0))).is_err(), "no glyph");
}

#[test]
fn documents_must_be_complete() {
    let build = |f: &dyn Fn(&mut DocumentBuilder, &mut PageBuilder, TextStyle)| {
        let (mut doc, font) = builder();
        let mut first = page();
        f(&mut doc, &mut first, TextStyle::new(font, 10.0));
        doc.add_page(first).unwrap();
        doc.finish()
    };
    // A widget on a page that is not part of the document.
    let lost = build(&|doc, _, style| {
        let text = doc.add_field(Field::text("a", TextField::new(style))).unwrap();
        page().add_widget(doc, text, Widget::new(rect(0))).unwrap();
    });
    assert!(lost.unwrap_err().to_string().contains("was not added"));
    let option = build(&|doc, first, _| {
        let radio = doc.add_field(Field::radio("a", Some("x"))).unwrap();
        first.add_widget(doc, radio, Widget::new(rect(0)).with_option("y")).unwrap();
    });
    assert!(option.unwrap_err().to_string().contains("option"));
    let action = build(&|doc, first, style| {
        let action = Action::Reset(FieldSelection::Only(vec!["missing".into()]));
        let button = doc.add_field(Field::button("b", style, "Reset", Some(action))).unwrap();
        first.add_widget(doc, button, Widget::new(rect(0))).unwrap();
    });
    assert!(action.unwrap_err().to_string().contains("missing"));
    // Fields can exist without widgets.
    let hidden = build(&|doc, _, style| {
        doc.add_field(Field::text("a", TextField { value: "x".into(), ..TextField::new(style) })).unwrap();
        doc.add_field(Field::check_box("b", true)).unwrap();
    });
    assert_eq!(Document::open(&hidden.unwrap()).unwrap().check(), vec![]);
}

#[test]
fn button_actions() {
    let (mut doc, font) = builder();
    let style = TextStyle { alignment: Alignment::Right, ..TextStyle::new(font, 10.0) };
    doc.add_field(Field::text("a.b", TextField::new(style))).unwrap();
    let mut first = page();
    let submit = |format| Action::Submit {
        url: "https://example.com/ä".into(),
        fields: FieldSelection::Only(vec!["a".into()]),
        format,
        options: SubmitOptions { include_empty: true, ..SubmitOptions::default() },
    };
    let actions = [
        submit(SubmitFormat::Fdf),
        submit(SubmitFormat::HtmlGet),
        submit(SubmitFormat::Pdf),
        Action::Go(Target::Destination(Destination::page_top(0, 400.0))),
        Action::Go(Target::Uri("https://example.com/".into())),
        Action::Reset(FieldSelection::All),
    ];
    for (i, action) in actions.into_iter().enumerate() {
        let button = doc.add_field(Field::button(format!("button{i}"), style, "Go", Some(action))).unwrap();
        first.add_widget(&mut doc, button, Widget::new(rect(i))).unwrap();
    }
    doc.add_page(first).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let action = |i: usize| {
        let id = doc.form().unwrap().unwrap().field(&format!("button{i}")).unwrap().id;
        doc.file().get_dictionary(id).unwrap().get_dictionary("A").unwrap().clone()
    };
    let flags = [0, 1, 2, 5].map(|i| action(i).get_integer("Flags").unwrap());
    assert_eq!(flags, [2, 2 | 4 | 8, 2 | 256, 0]);
    let kinds = [0, 3, 4, 5].map(|i| action(i).get_name("S").unwrap().as_bytes().to_vec());
    assert_eq!(kinds, [&b"SubmitForm"[..], b"GoTo", b"URI", b"ResetForm"]);
    assert!(!action(5).contains_key("Fields"));
}

#[test]
fn violations_are_reported() {
    let bytes = sample();
    let reported = |name: &str, clause: &str, f: &dyn Fn(&mut Dictionary)| {
        let changed = change_field(&bytes, name, f);
        let found = Document::open(&changed).unwrap().check();
        assert!(found.iter().any(|d| d.clause == clause), "{name} {clause}: {found:?}");
    };
    let literal = |text: &str| PdfString::literal(text.as_bytes().to_vec());
    reported("person.name", "12.7.4.2", &|d| d.set("T", literal("a.b")));
    reported("person.name", "12.7.5.1", &|d| d.set("V", 1));
    reported("person.name", "12.7.5.1", &|d| d.set("FT", Object::name("Xx")));
    reported("person.name", "12.7.4.3", &|d| d.set("DA", literal("/Missing 1 Tf")));
    reported("person.name", "12.7.4.3", &|d| d.set("DA", literal("0 g")));
    reported("person.name", "12.5.2", &|d| drop(d.remove(b"AP")));
    reported("code", "12.7.5.3", &|d| drop(d.remove(b"MaxLen")));
    reported("code", "12.7.5.3", &|d| d.set("V", literal("123456")));
    reported("person.name", "12.7.5.3", &|d| d.set("Ff", 1 << 25));
    reported("news", "12.7.5.2.3", &|d| d.set("AS", Object::name("Off")));
    reported("news", "12.5.5", &|d| d.set("AS", Object::name("On")));
    reported("news", "12.7.5.2.3", &|d| d.set("Opt", Object::Array(vec![])));
    reported("news", "12.7.5.2.1", &|d| d.set("Ff", 1 << 14));
    reported("card", "12.7.5.2.3", &|d| d.set("V", Object::name("Amex")));
    reported("reset", "12.7.5.2.2", &|d| d.set("V", literal("x")));
    reported("reset", "12.7.5.2.1", &|d| d.set("Ff", 3 << 15));
    reported("country", "12.7.5.4", &|d| d.set("V", literal("Mars")));
    reported("country", "12.7.5.4", &|d| d.set("Ff", 1 << 18));
    reported("list", "12.7.5.4", &|d| d.set("I", Object::Array(vec![3.into(), 1.into()])));
    reported("list", "12.7.5.4", &|d| drop(d.remove(b"I")));
    reported("list", "12.7.5.4", &|d| d.set("Ff", 0));
    let same_name = change_field(&bytes, "list", |d| d.set("T", literal("code")));
    assert!(Document::open(&same_name).unwrap().check().iter().any(|d| d.clause == "12.7.4.2"));
    let no_fields = change_form(&bytes, |d| drop(d.remove(b"Fields")));
    assert!(Document::open(&no_fields).unwrap().check().iter().any(|d| d.clause == "12.7.3"));
}

/// Damaged files lead to errors or diagnostics, never to a panic.
#[test]
fn damaged_forms() {
    let (mut doc, font) = builder();
    doc.set_compress(false);
    let mut first = page();
    let comb =
        TextField { comb: true, max_length: Some(4), value: "ab".into(), ..TextField::new(TextStyle::new(font, 0.0)) };
    let comb = doc.add_field(Field::text("a.comb", comb)).unwrap();
    first.add_widget(&mut doc, comb, Widget { rotation: 90, ..Widget::new(rect(0)) }).unwrap();
    let list = ChoiceField::list_box(TextStyle::new(font, 9.0), ["x", "y"].map(ChoiceOption::new).to_vec());
    let list = doc.add_field(Field::choice("list", ChoiceField { selected: vec!["x".into()], ..list })).unwrap();
    first.add_widget(&mut doc, list, Widget::new(rect(1))).unwrap();
    let radio = doc.add_field(Field::radio("radio", Some("ä"))).unwrap();
    for (i, option) in ["ä", "b"].into_iter().enumerate() {
        first.add_widget(&mut doc, radio, Widget::new(rect(2 + i)).with_option(option)).unwrap();
    }
    doc.add_page(first).unwrap();
    let bytes = doc.finish().unwrap();
    // Changes digits, names and delimiters, but not the binary font data.
    let places: Vec<usize> = (0..bytes.len())
        .filter(|&i| bytes[i].is_ascii_graphic())
        .filter(|&i| bytes[i.saturating_sub(40)..(i + 40).min(bytes.len())].iter().all(u8::is_ascii))
        .collect();
    let mut state = 12_345u64;
    let mut random = |limit: usize| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize % limit
    };
    let mut opened = 0;
    for _ in 0..500 {
        let mut changed = bytes.clone();
        for _ in 0..=random(3) {
            changed[places[random(places.len())]] = b"0123456789-./()<>[]%NTVafx "[random(27)];
        }
        let Ok(doc) = Document::open(&changed) else { continue };
        opened += 1;
        let _ = (doc.check(), doc.form());
        let Ok(mut form) = doc.fill_form() else { continue };
        let _ = form.set_text("a.comb", "xyz").map(drop);
        let _ = form.select("list", &["y"]).map(drop);
        let _ = form.select("radio", &["b"]).map(drop);
        let _ = form.reset(&FieldSelection::All).map(drop);
        if let Ok(filled) = form.finish() {
            let _ = Document::open(&filled).map(|doc| doc.form().map(drop));
        }
    }
    assert!(opened > 150, "{opened}");
}

#[test]
fn linearized_forms() {
    let (mut doc, font) = builder();
    doc.set_linearized(true);
    let (mut first, mut second) = (page(), page());
    for (i, page) in [&mut first, &mut second].into_iter().enumerate() {
        let text = TextField::new(TextStyle::new(font, 10.0));
        let text = doc.add_field(Field::text(format!("group.text{i}"), text)).unwrap();
        page.add_widget(&mut doc, text, Widget::new(rect(0))).unwrap();
    }
    let check = doc.add_field(Field::check_box("check", false)).unwrap();
    first.add_widget(&mut doc, check, Widget::new(rect(1))).unwrap();
    second.add_widget(&mut doc, check, Widget::new(rect(1))).unwrap();
    doc.add_page(first).unwrap();
    doc.add_page(second).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert!(doc.file().is_linearized());
    assert_eq!(doc.check(), vec![]);
    let mut form = doc.fill_form().unwrap();
    form.set_text("group.text1", "x").unwrap().set_checked("check", true).unwrap();
    let filled = form.finish().unwrap();
    let doc = Document::open(&filled).unwrap();
    assert_eq!(doc.check(), vec![]);
    assert_eq!((value(&doc, "group.text1"), value(&doc, "check")), ("x".into(), selected(&["Yes"])));
}

/// Entries that viewers tolerate do not prevent that a field is filled in.
#[test]
fn filling_in_fields_with_odd_looks() {
    let bytes = sample();
    let widget = |source: &str| {
        let Object::Dictionary(entries) = telchar_syntax::parse_object(source.as_bytes()).unwrap() else { panic!() };
        let id = Document::open(&bytes).unwrap().form().unwrap().unwrap().field("person.name").unwrap().widgets[0];
        let changed = change(&bytes, id, |field| {
            field.remove(b"AP");
            entries.iter().for_each(|(key, value)| field.insert(key.clone(), value.clone()));
        });
        let doc = Document::open(&changed).unwrap();
        let mut form = doc.fill_form().unwrap();
        form.set_text("person.name", "Ada").unwrap();
        let filled = form.finish().unwrap();
        appearance(&Document::open(&filled).unwrap(), "person.name", 0).1
    };
    for dashes in ["[0]", "[0 0]", "[-1 2]"] {
        let text = widget(&format!("<</MK<</BC[1 0 0]>>/BS<</W 2/S/D/D{dashes}>>>>"));
        assert!(text.contains("[3] 0 d") && text.contains("(Ada) Tj"), "{text}");
    }
    let text = widget("<</MK<</BG[2 -1 0.5]>>>>");
    assert!(text.contains("1 0 0.5 rg") && text.contains("(Ada) Tj"), "{text}");
    // The clipping path is not larger than the field.
    let text = widget("<</MK<</BC[1 0 0]>>/BS<</W -3/S/S>>>>");
    assert!(text.contains("0 0 200 20 re\nW") && text.contains("(Ada) Tj"), "{text}");
}

/// Numbers may be indirect objects (7.3.10).
#[test]
fn indirect_indices_of_options() {
    let bytes = sample();
    let doc = Document::open(&bytes).unwrap();
    let id = doc.form().unwrap().unwrap().field("list").unwrap().id;
    let mut dict = doc.file().get_dictionary(id).unwrap();
    let Some(Object::Array(indices)) = dict.get("I").cloned() else { panic!() };
    let mut update = IncrementalUpdate::new(doc.file());
    let indices = indices.into_iter().map(|index| {
        let id = update.allocate();
        update.set(id, index).unwrap();
        Object::Reference(id)
    });
    let indices = indices.collect();
    dict.set("I", Object::Array(indices));
    update.set(id, dict).unwrap();
    assert_eq!(Document::open(&update.write().unwrap()).unwrap().check(), vec![]);
}

/// Bytes without a character in names, and references to objects that do not
/// exist, are reported but do not prevent that a form is used.
#[test]
fn forms_with_harmless_damage() {
    let bytes = change_field(&sample(), "news", |field| field.set("T", PdfString::literal(b"che\x9fck".to_vec())));
    let gone = Object::Reference(ObjectId { number: 9999, generation: 0 });
    let bytes = change_form(&bytes, |form| {
        let Some(Object::Array(mut fields)) = form.get("Fields").cloned() else { panic!() };
        fields.insert(0, gone.clone());
        fields.push(Object::Null);
        form.set("Fields", Object::Array(fields));
    });
    let bytes = change_field(&bytes, "card", |field| {
        let Some(Object::Array(mut kids)) = field.get("Kids").cloned() else { panic!() };
        kids.push(gone.clone());
        field.set("Kids", Object::Array(kids));
    });
    let doc = Document::open(&bytes).unwrap();
    let mut found: Vec<String> = doc.check().iter().map(|d| d.clause.to_string()).collect();
    found.sort();
    assert_eq!(found, ["12.7.4.1", "12.7.4.1", "7.9.2.2"]);
    let mut form = doc.fill_form().unwrap();
    form.set_text("notes", "x").unwrap().set_checked("che\u{FFFD}ck", true).unwrap();
    let filled = form.finish().unwrap();
    assert_eq!(value(&Document::open(&filled).unwrap(), "notes"), "x".into());
}

/// Children repeat the names and values of their parents.
#[test]
fn long_names_with_many_children() {
    let long = "x".repeat(1 << 20);
    for entry in ["T", "V"] {
        let bytes = change_form(&sample(), |form| form.set("Fields", Object::Array(Vec::new())));
        let doc = Document::open(&bytes).unwrap();
        let mut update = IncrementalUpdate::new(doc.file());
        let parent = update.allocate();
        let kid = |update: &mut IncrementalUpdate<'_, '_>| {
            let name = PdfString::literal(b"a".to_vec());
            update.add(Dictionary::new().with("Parent", parent).with("FT", Object::name("Tx")).with("T", name)).into()
        };
        let kids = (0..100).map(|_| kid(&mut update)).collect();
        let dict = Dictionary::new().with(entry, PdfString::literal(long.clone().into_bytes()));
        update.set(parent, dict.with("Kids", Object::Array(kids))).unwrap();
        let bytes =
            change_form(&update.write().unwrap(), |form| form.set("Fields", Object::Array(vec![parent.into()])));
        let error = Document::open(&bytes).unwrap().form().unwrap_err();
        assert_eq!(error.kind, telchar_syntax::ErrorKind::LimitExceeded, "{entry}");
    }
}

#[test]
fn many_fields_with_the_same_parent() {
    let (mut doc, font) = builder();
    let mut page = page();
    for i in 0..3000 {
        let field = Field::text(format!("group.f{i}"), TextField::new(TextStyle::new(font, 9.0)));
        let field = doc.add_field(field).unwrap();
        page.add_widget(&mut doc, field, Widget::new(rect(i % 12))).unwrap();
    }
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    // Each field asks its parent for attributes; its list of kids is long.
    let start = std::time::Instant::now();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.form_fields().unwrap().len(), 3001);
    assert_eq!(doc.check(), vec![]);
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

#[test]
fn documents_can_be_finished_after_errors() {
    let (mut doc, font) = builder();
    let field = doc.add_field(Field::text("a", TextField::new(TextStyle::new(font, 0.0)))).unwrap();
    let mut page = page();
    let dashed = Widget::new(rect(0)).with_border(Some(DeviceColor::BLACK), 1.0, BorderStyle::Dashed(vec![-1.0]));
    assert!(page.add_widget(&mut doc, field, dashed).is_err());
    let foreign = DocumentBuilder::new().add_article(Article::new("elsewhere"));
    assert!(page.add_article_part(&mut doc, foreign, rect(0)).is_err());
    let mut wrong = Type3Font::new("Marks", 1.0);
    wrong.add_glyph('a', Type3Glyph::uncolored(f64::NAN, Rect::from_size(1.0, 1.0))).unwrap();
    assert!(doc.add_type3_font(wrong).is_err());
    page.add_widget(&mut doc, field, Widget::new(rect(0))).unwrap();
    doc.add_page(page).unwrap();
    assert_eq!(Document::open(&doc.finish().unwrap()).unwrap().check(), vec![]);
}
