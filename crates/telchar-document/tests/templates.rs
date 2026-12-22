#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Form fields on templates (ISO 32000-2 12.7.7), pages made from them, and
//! pages that form data describe (12.7.8.3.3).

use telchar_document::{
    Action, Alignment, CheckBox, ChoiceField, ChoiceKind, ChoiceOption, Document, DocumentBuilder, DocumentPart,
    Encryption, Fdf, FdfPage, FdfTemplate, Field, FieldEvent, FieldFont, FieldId, FieldKind, FieldSelection,
    FieldValue, FillRule, FontId, PageBuilder, PageTemplate, Rect, RichText, SubmitFormat, SubmitOptions, TextField,
    TextStyle, Widget,
};
use telchar_file::{Access, IncrementalUpdate, Permissions};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, ObjectId};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const CFF: &[u8] = include_bytes!("../../../tests/fixtures/fonts/TelcharTestCFF.otf");
const NONE: [String; 0] = [];

fn page(gray: f64) -> PageBuilder {
    let mut page = PageBuilder::new(Rect::from_size(300.0, 200.0));
    page.content().fill_gray(gray).rect(0.0, 0.0, 50.0, 50.0).fill(FillRule::NonZero);
    page
}

fn builder(program: &[u8]) -> (DocumentBuilder, FieldFont) {
    let mut doc = DocumentBuilder::new();
    let font: FontId = doc.add_font(program).unwrap();
    let font = doc.add_field_font(font).unwrap();
    (doc, font)
}

fn row(i: usize) -> Rect {
    let y = 170.0 - 25.0 * i as f64;
    Rect::new(60.0, y, 200.0, y + 20.0)
}

/// Fields of all types, for the form or a template. `texts` are those that
/// the font has.
fn fields(style: TextStyle, values: bool) -> Vec<(Field, Vec<Widget>)> {
    let value = |text: &str| if values { text.to_owned() } else { String::new() };
    let pick = |texts: &[&str]| if values { texts.iter().map(|&t| t.to_owned()).collect() } else { Vec::new() };
    let options = || vec![ChoiceOption::exporting("A", "1"), ChoiceOption::exporting("B", "2")];
    let mut list = ChoiceField::list_box(style, options());
    (list.kind, list.selected) = (ChoiceKind::ListBox { multi_select: true, top: 0 }, pick(&["A", "B"]));
    let combo = ChoiceField { selected: pick(&["B"]), ..ChoiceField::combo_box(style, options()) };
    let comb = TextField { comb: true, max_length: Some(4), value: value("ABA"), ..TextField::new(style) };
    let square = |x: f64| Rect::new(x, 20.0, x + 15.0, 35.0);
    let name = TextField { value: value("BA"), ..TextField::new(style) };
    let check_box = FieldKind::CheckBox(CheckBox { checked: values, ..CheckBox::default() });
    let radio = [("a", 80.0), ("b", 100.0)].map(|(option, x)| Widget::new(square(x)).with_option(option));
    vec![
        (Field::text("person.name", name), vec![Widget::new(row(0))]),
        (Field::text("person.code", comb), vec![Widget::new(row(1))]),
        (Field::choice("list", list), vec![Widget::new(row(2))]),
        (Field::choice("combo", combo), vec![Widget::new(row(3))]),
        (Field::new("box", check_box), vec![Widget::new(square(60.0))]),
        (Field::radio("radio", values.then_some("b")), radio.to_vec()),
    ]
}

/// A form with values on the only page, and a template with the same
/// fields without values.
fn sample(program: &[u8]) -> Vec<u8> {
    let (mut doc, font) = builder(program);
    let style = TextStyle::new(font, 10.0);
    let mut first = page(0.5);
    for (field, widgets) in fields(style, true) {
        let field = doc.add_field(field).unwrap();
        for widget in widgets {
            first.add_widget(&mut doc, field, widget).unwrap();
        }
    }
    let send = Action::Submit {
        url: "https://example.org/".into(),
        fields: FieldSelection::All,
        format: SubmitFormat::Fdf,
        options: SubmitOptions::default(),
    };
    let send = doc.add_field(Field::button("send", style, "A", Some(send))).unwrap();
    first.add_widget(&mut doc, send, Widget::new(Rect::new(220.0, 10.0, 260.0, 30.0))).unwrap();
    doc.add_page(first).unwrap();

    let mut template = page(0.8);
    for (field, widgets) in fields(style, false) {
        let field = doc.add_template_field(field).unwrap();
        for widget in widgets {
            template.add_widget(&mut doc, field, widget).unwrap();
        }
    }
    let total = Field::text("total", TextField::new(style)).with_script(FieldEvent::Calculate, "event.value = 1;");
    let total = doc.add_template_field(total).unwrap();
    template.add_widget(&mut doc, total, Widget::new(row(4))).unwrap();
    doc.add_template("Row 1.a", template).unwrap();
    doc.finish().unwrap()
}

fn messages(bytes: &[u8]) -> Vec<String> {
    Document::open(bytes).unwrap().check().into_iter().map(|d| d.to_string()).collect()
}

fn names(doc: &Document<'_>) -> Vec<String> {
    doc.form().unwrap().unwrap().fields.into_iter().map(|f| f.name).collect()
}

fn value(doc: &Document<'_>, name: &str) -> FieldValue {
    doc.form().unwrap().unwrap().field(name).unwrap().value.clone()
}

/// The interactive form dictionary.
fn form(doc: &Document<'_>) -> Dictionary {
    doc.file().resolve(doc.catalog().get("AcroForm").unwrap()).unwrap().as_dictionary().unwrap().clone()
}

/// The content of the appearance of a widget, or the state of a button.
fn look(doc: &Document<'_>, widget: ObjectId) -> String {
    let widget = doc.file().get_dictionary(widget).unwrap();
    if let Some(state) = widget.get_name("AS") {
        return format!("{state:?}");
    }
    let normal = widget.get_dictionary("AP").unwrap().get_reference("N").unwrap();
    let Some(IndirectBody::Stream(stream)) = doc.file().get(normal).unwrap() else { panic!() };
    let content = String::from_utf8(telchar_document::decode::decode_stream(&stream).unwrap()).unwrap();
    // Numbers and colours can be written in several ways.
    let short = |word: &str| match word.parse::<f64>() {
        Ok(number) => format!("{number:.3}"),
        Err(_) => word.to_owned(),
    };
    content.replace("0 0 0 rg", "0 g").split_whitespace().map(short).collect::<Vec<_>>().join(" ")
}

#[test]
fn fields_of_templates_are_not_in_the_form() {
    let bytes = sample(INTER);
    assert_eq!(messages(&bytes), NONE);
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(names(&doc), ["person.name", "person.code", "list", "combo", "box", "radio", "send"]);
    let templates = doc.templates().unwrap();
    let annotations = doc.annotations(&templates[0].1).unwrap();
    assert!(annotations.len() == 8 && annotations.iter().all(|a| a.subtype == "Widget"));
    for annotation in &annotations {
        assert_eq!(annotation.dict.get_reference("P"), Some(templates[0].1.id));
    }
    // Scripts calculate fields of the form only.
    assert!(!form(&doc).contains_key("CO"));

    // Only templates have fields.
    let (mut builder, font) = builder(INTER);
    let field = builder.add_template_field(Field::text("a", TextField::new(TextStyle::new(font, 9.0)))).unwrap();
    let mut template = page(0.1);
    template.add_widget(&mut builder, field, Widget::new(row(0))).unwrap();
    builder.add_template("t", template).unwrap();
    builder.add_page(page(0.2)).unwrap();
    let bytes = builder.finish().unwrap();
    assert_eq!(messages(&bytes), NONE);
    let new = Document::open(&bytes).unwrap().instantiate_template("t", 1).unwrap();
    assert_eq!(names(&Document::open(&new).unwrap()), ["a"]);
}

#[test]
fn builder_errors() {
    let text = |font: FieldFont, name: &str| Field::text(name, TextField::new(TextStyle::new(font, 9.0)));
    let on_page = |doc: &mut DocumentBuilder, fields: &[FieldId]| {
        let mut page = page(0.1);
        for (i, field) in fields.iter().enumerate() {
            page.add_widget(doc, *field, Widget::new(row(i))).unwrap();
        }
        page
    };
    let (mut doc, font) = builder(INTER);
    let of_template = doc.add_template_field(text(font, "a")).unwrap();
    let first = on_page(&mut doc, &[of_template]);
    assert!(doc.add_page(first).unwrap_err().message.contains("for a template"));
    let of_form = doc.add_field(text(font, "a")).unwrap();
    let wrong = on_page(&mut doc, &[of_form]);
    assert!(doc.add_template("x", wrong).unwrap_err().message.contains("add_template_field"));
    assert!(doc.set_calculation_order(&[of_template]).is_err());

    let (mut doc, font) = builder(INTER);
    let shared = doc.add_template_field(text(font, "a")).unwrap();
    let one = on_page(&mut doc, &[shared]);
    doc.add_template("x", one).unwrap();
    let two = on_page(&mut doc, &[shared]);
    assert!(doc.add_template("y", two).unwrap_err().message.contains("two templates"));
    let conflicting = ["b.c", "b"].map(|name| doc.add_template_field(text(font, name)).unwrap());
    let three = on_page(&mut doc, &conflicting);
    assert!(doc.add_template("z", three).unwrap_err().message.contains("12.7.4.2"));

    let (mut doc, font) = builder(INTER);
    doc.add_template_field(text(font, "a")).unwrap();
    doc.add_page(page(0.1)).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("is not on any"));
}

#[test]
fn renamed_fields() {
    let bytes = sample(INTER);
    let doc = Document::open(&bytes).unwrap();
    let template = PageTemplate::new("Row 1.a");
    let inserted = doc.insert_pages(0, &[vec![template], vec![template]]).unwrap();
    assert_eq!(messages(&inserted.bytes), NONE);
    let first = &inserted.fields[0][0];
    assert_eq!(first[0], ("person.name".into(), "P1_Row 1_a.person.name".into()));
    assert_eq!(first.last().unwrap(), &("total".to_owned(), "total".to_owned()));
    assert_eq!(inserted.fields[1][0].last().unwrap().1, "P2_Row 1_a.total");

    let new = Document::open(&inserted.bytes).unwrap();
    assert_eq!(new.pages().unwrap().len(), 3);
    assert_eq!(value(&new, "person.name"), FieldValue::Text("BA".into()));
    assert_eq!(value(&new, "P1_Row 1_a.person.name"), FieldValue::None);
    assert_eq!(form(&new).get_array("CO").unwrap().len(), 2);
    for page in new.pages().unwrap() {
        for annotation in new.annotations(&page).unwrap() {
            assert_eq!(annotation.dict.get_reference("P"), Some(page.id));
        }
    }
    let mut filler = new.fill_form().unwrap();
    filler.select("P2_Row 1_a.radio", &["a"]).unwrap().select("P2_Row 1_a.combo", &["A"]).unwrap();
    filler.set_text("P1_Row 1_a.person.code", "AA").unwrap();
    let filled = filler.finish().unwrap();
    assert_eq!(messages(&filled), NONE);
    let filled = Document::open(&filled).unwrap();
    assert_eq!(value(&filled, "P2_Row 1_a.radio"), FieldValue::Selected(vec!["a".into()]));
    assert_eq!(value(&filled, "radio"), FieldValue::Selected(vec!["b".into()]));

    // Inserted before it later, the name with the page number is in use.
    let again = new.instantiate_template("Row 1.a", 0).unwrap();
    assert!(names(&Document::open(&again).unwrap()).contains(&"P1_Row 1_a_2.person.name".to_owned()));
}

/// The field has what all its widgets share (Table 228); a widget only
/// repeats what differs.
#[test]
fn further_widgets_inherit_the_look_of_the_text() {
    let build = |sizes: [f64; 2], alignments: [Alignment; 2]| {
        let (mut doc, font) = builder(INTER);
        let [style, other] = [0, 1].map(|i| TextStyle { alignment: alignments[i], ..TextStyle::new(font, sizes[i]) });
        let text = |style| Field::text("a", TextField { value: "Text".into(), ..TextField::new(style) });
        let field = doc.add_field(text(style)).unwrap();
        let mut first = page(0.5);
        first.add_widget(&mut doc, field, Widget::new(row(0))).unwrap();
        doc.add_page(first).unwrap();
        let field = doc.add_template_field(text(other)).unwrap();
        let mut template = page(0.7);
        template.add_widget(&mut doc, field, Widget::new(row(1))).unwrap();
        doc.add_template("T", template).unwrap();
        let bytes = doc.finish().unwrap();
        let doc = Document::open(&bytes).unwrap();
        let inserted = doc.insert_pages(1, &[vec![PageTemplate::new("T").rename(false)]]).unwrap().bytes;
        assert_eq!(messages(&inserted), NONE);
        let doc = Document::open(&inserted).unwrap();
        let form = doc.form().unwrap().unwrap();
        let field = form.field("a").unwrap();
        let widgets = field.widgets.iter().map(|w| doc.file().get_dictionary(*w).unwrap()).collect::<Vec<_>>();
        let look = |d: &Dictionary| (d.contains_key("DA"), d.get_integer("Q"));
        let parent = doc.file().get_dictionary(widgets[0].get_reference("Parent").unwrap()).unwrap();
        (look(&parent), look(&widgets[0]), look(&widgets[1]))
    };
    let (left, right) = (Alignment::Left, Alignment::Right);
    let none = (false, None);
    assert_eq!(build([9.0, 9.0], [left, left]), ((true, None), none, none));
    assert_eq!(build([9.0, 9.0], [right, right]), ((true, Some(2)), none, none));
    assert_eq!(build([9.0, 8.0], [left, right]), ((true, None), none, (true, Some(2))));
    // Without Q, the widget would be aligned like the field.
    assert_eq!(build([9.0, 9.0], [right, left]), ((true, Some(2)), none, (false, Some(0))));
}

#[test]
fn further_widgets_of_existing_fields() {
    let bytes = sample(INTER);
    let template = PageTemplate::new("Row 1.a").rename(false);
    let doc = Document::open(&bytes).unwrap();
    let inserted = doc.insert_pages(1, &[vec![template], vec![template]]).unwrap();
    assert_eq!(messages(&inserted.bytes), NONE);
    let new = Document::open(&inserted.bytes).unwrap();
    let fields = new.form().unwrap().unwrap();
    assert_eq!(fields.fields.len(), 8);
    for name in ["person.name", "person.code", "list", "combo", "box"] {
        let field = fields.field(name).unwrap();
        assert_eq!(field.widgets.len(), 3, "{name}");
        assert_eq!(field.value, value(&doc, name));
        let looks: Vec<String> = field.widgets.iter().map(|w| look(&new, *w)).collect();
        assert!(looks[0] == looks[1] && looks[1] == looks[2], "{name}: {looks:?}");
    }
    let radio = fields.field("radio").unwrap();
    let states: Vec<String> = radio.widgets.iter().map(|w| look(&new, *w)).collect();
    assert!(radio.widgets.len() == 6 && states[1] == states[3] && states[0] == states[4], "{states:?}");

    // All of them change together.
    let mut filler = new.fill_form().unwrap();
    filler.set_text("person.name", "AAA").unwrap().set_checked("box", false).unwrap();
    let filled = filler.finish().unwrap();
    assert_eq!(messages(&filled), NONE);
    let filled = Document::open(&filled).unwrap();
    let after = filled.form().unwrap().unwrap();
    for name in ["person.name", "box"] {
        let looks: Vec<String> = after.field(name).unwrap().widgets.iter().map(|w| look(&filled, *w)).collect();
        assert!(looks[0] == looks[2] && looks[0] != look(&new, fields.field(name).unwrap().widgets[0]), "{name}");
    }
}

#[test]
fn references_to_fields_that_get_more_widgets() {
    // An action names the field by reference (Table 239).
    let bytes = sample(INTER);
    let doc = Document::open(&bytes).unwrap();
    let fields = doc.form().unwrap().unwrap();
    let (send, name) = (fields.field("send").unwrap().id, fields.field("person.name").unwrap().id);
    let action = Dictionary::new().with("S", Object::name("ResetForm"));
    let action = action.with("Fields", Object::Array(vec![name.into()]));
    let dict = doc.file().get_dictionary(send).unwrap().with("A", action);
    let mut update = IncrementalUpdate::new(doc.file());
    update.set(send, dict).unwrap();
    let bytes = update.write().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let new = doc.insert_pages(1, &[vec![PageTemplate::new("Row 1.a").rename(false)]]).unwrap().bytes;
    let new = Document::open(&new).unwrap();
    let field = new.form().unwrap().unwrap().field("person.name").unwrap().id;
    assert_ne!(field, name);
    let action = new.file().get_dictionary(send).unwrap().get_dictionary("A").unwrap().clone();
    assert_eq!(action.get_array("Fields").unwrap(), [Object::from(field)]);
}

#[test]
fn fields_that_do_not_fit() {
    let build = |template: Field| {
        let (mut doc, font) = builder(INTER);
        let field = doc.add_field(Field::text("a", TextField::new(TextStyle::new(font, 9.0)))).unwrap();
        let mut first = page(0.1);
        first.add_widget(&mut doc, field, Widget::new(row(0))).unwrap();
        doc.add_page(first).unwrap();
        let field = doc.add_template_field(template).unwrap();
        let mut second = page(0.1);
        second.add_widget(&mut doc, field, Widget::new(row(0))).unwrap();
        doc.add_template("t", second).unwrap();
        let bytes = doc.finish().unwrap();
        let doc = Document::open(&bytes).unwrap();
        // With another name, everything is possible.
        assert_eq!(messages(&doc.instantiate_template("t", 0).unwrap()), NONE);
        doc.insert_pages(0, &[vec![PageTemplate::new("t").rename(false)]]).unwrap_err().to_string()
    };
    assert!(build(Field::check_box("a", true)).contains("another type"));
    // A field and a group of fields.
    assert!(build(Field::check_box("a.b", true)).contains("12.7.4.2"));

    let bytes = sample(INTER);
    let doc = Document::open(&bytes).unwrap();
    assert!(doc.insert_pages(0, &[vec![]]).is_err());
    assert!(doc.insert_pages(2, &[vec![PageTemplate::new("Row 1.a")]]).is_err());
    assert!(doc.insert_pages(0, &[vec![PageTemplate::new("?")]]).is_err());
    assert_eq!(doc.insert_pages(1, &[]).unwrap().fields.len(), 0);
}

/// Whether pages of another document came along.
fn has_second_page_tree(doc: &Document<'_>) -> bool {
    let file = doc.file();
    let is_tree =
        |(number, generation)| file.get_dictionary(ObjectId { number, generation }).is_ok_and(|d| d.has_type("Pages"));
    let all = file.xref().iter().filter(|(_, e)| e.is_in_use()).map(|(n, e)| (*n, e.generation()));
    all.filter(|id| is_tree(*id)).count() > 1
}

#[test]
fn templates_of_other_documents() {
    // Both forms have a font with the same name in their resources.
    let (bytes, other) = (sample(INTER), sample(CFF));
    let (doc, other) = (Document::open(&bytes).unwrap(), Document::open(&other).unwrap());
    for rename in [true, false] {
        let template = PageTemplate::new("Row 1.a").in_document(&other).rename(rename);
        let only = ["person".to_owned()];
        let pages = [vec![template], vec![template.only_fields(&only)]];
        let inserted = doc.insert_pages(1, &pages).unwrap();
        assert_eq!(messages(&inserted.bytes), NONE, "{rename}");
        assert_eq!(inserted.fields[1][0].len(), 2);
        let new = Document::open(&inserted.bytes).unwrap();
        assert!(!has_second_page_tree(&new));
        let resources = form(&new).get_dictionary("DR").unwrap().clone();
        assert_eq!(resources.get_dictionary("Font").unwrap().len(), 2);
        let mut filler = new.fill_form().unwrap();
        filler.set_text(&inserted.fields[0][0][0].1, "AB").unwrap();
        let filled = filler.finish().unwrap();
        assert_eq!(messages(&filled), NONE);
    }
    // A page that is in the page tree.
    let mut named = DocumentBuilder::new();
    named.add_page(page(0.4)).unwrap();
    named.name_page("cover", 0).unwrap();
    let named = named.finish().unwrap();
    let named = Document::open(&named).unwrap();
    let template = PageTemplate::new("cover").in_document(&named);
    let new = doc.insert_pages(0, &[vec![template]]).unwrap().bytes;
    assert_eq!(messages(&new), NONE);
    let new = Document::open(&new).unwrap();
    let pages = new.pages().unwrap();
    let content = String::from_utf8(new.page_content(&pages[0]).unwrap()).unwrap();
    assert!(content.contains("0.4 g"), "{content}");
    assert!(!has_second_page_tree(&new));
}

#[test]
fn several_templates_on_a_page() {
    let mut doc = DocumentBuilder::new();
    doc.add_page(page(0.9)).unwrap();
    for (name, gray) in [("a", 0.1), ("b", 0.2), ("c", 0.3)] {
        doc.add_template(name, page(gray)).unwrap();
    }
    let mut turned = page(0.4);
    turned.set_rotate(90);
    doc.add_template("turned", turned).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let templates = ["a", "b", "c"].map(PageTemplate::new).to_vec();
    let new = doc.insert_pages(1, &[templates]).unwrap().bytes;
    assert_eq!(messages(&new), NONE);
    let new = Document::open(&new).unwrap();
    let page = &new.pages().unwrap()[1];
    assert!(!page.dict.contains_key("TemplateInstantiated"));
    let content = String::from_utf8(new.page_content(page).unwrap()).unwrap();
    assert!(content.starts_with("q\n") && content.contains("0.1 g"), "{content}");
    assert!(content.ends_with("Q\nq /DwT1 Do Q\nq /DwT2 Do Q"), "{content}");
    let different = vec![PageTemplate::new("a"), PageTemplate::new("turned")];
    assert!(doc.insert_pages(1, &[different]).unwrap_err().message.contains("rotation"));
}

#[test]
fn document_parts_grow() {
    let mut doc = DocumentBuilder::new();
    for _ in 0..3 {
        doc.add_page(page(0.5)).unwrap();
    }
    let root = doc.add_part(None, DocumentPart::group()).unwrap();
    doc.add_part(Some(root), DocumentPart::pages(0..1)).unwrap();
    doc.add_part(Some(root), DocumentPart::pages(1..3)).unwrap();
    doc.add_template("t", page(0.1)).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    for (position, expected) in [(0, [0..2, 2..4]), (1, [0..2, 2..4]), (2, [0..1, 1..4]), (3, [0..1, 1..4])] {
        let new = doc.instantiate_template("t", position).unwrap();
        assert_eq!(messages(&new), NONE, "{position}");
        let parts = Document::open(&new).unwrap().document_parts().unwrap().unwrap().parts;
        assert_eq!([parts[1].pages.clone(), parts[2].pages.clone()], expected, "{position}");
    }
    let template = PageTemplate::new("t");
    let many = doc.insert_pages(0, &[vec![template], vec![template]]).unwrap().bytes;
    assert_eq!(messages(&many), NONE);
    assert_eq!(Document::open(&many).unwrap().document_parts().unwrap().unwrap().parts[1].pages, 0..3);
}

#[test]
fn pages_of_form_data() {
    let (bytes, other) = (sample(INTER), sample(CFF));
    let (doc, other) = (Document::open(&bytes).unwrap(), Document::open(&other).unwrap());
    let mut data = Fdf::new();
    let mut own = FdfTemplate::new("Row 1.a");
    own.fields = Fdf::new().with_field("person.name", "Max").with_field("total", "5").fields;
    let mut foreign = FdfTemplate { source: Some("other.pdf".into()), ..FdfTemplate::new("Row 1.a") };
    foreign.fields = Fdf::new().with_field("person.code", "BB").with_field("nothing", "1").fields;
    let unknown = FdfTemplate { source: Some("gone.pdf".into()), ..FdfTemplate::new("Row 1.a") };
    data.pages = vec![
        FdfPage { templates: vec![own, foreign.clone()] },
        FdfPage { templates: vec![FdfTemplate::new("Row 1.a"), unknown] },
        FdfPage { templates: vec![FdfTemplate { rename: false, ..foreign }] },
    ];
    let data = Fdf::parse(&data.write().unwrap()).unwrap();
    let imported = doc.import_pages(&data, &[("other.pdf", &other)]).unwrap();
    assert_eq!(imported.missing, ["gone.pdf"]);
    assert_eq!(messages(&imported.bytes), NONE);
    let new = Document::open(&imported.bytes).unwrap();
    assert_eq!(new.pages().unwrap().len(), 3);
    let mut filler = new.fill_form().unwrap();
    let report = filler.import(&imported.data).unwrap();
    assert_eq!(report.unknown, ["nothing"]);
    let filled = filler.finish().unwrap();
    assert_eq!(messages(&filled), NONE);
    let filled = Document::open(&filled).unwrap();
    let names = names(&filled);
    // Only the fields that the data name, and not the others.
    assert!(names.contains(&"total".to_owned()) && !names.contains(&"P2_Row 1_a.list".to_owned()), "{names:?}");
    assert_eq!(value(&filled, "P2_Row 1_a.person.name"), FieldValue::Text("Max".into()));
    assert_eq!(value(&filled, "total"), FieldValue::Text("5".into()));
    // The last page shares the field of the form.
    assert_eq!(value(&filled, "person.code"), FieldValue::Text("BB".into()));
    assert_eq!(filled.form().unwrap().unwrap().field("person.code").unwrap().widgets.len(), 2);
}

/// The time for many fields grows with their number, not with its square.
#[test]
fn form_data_with_many_fields() {
    let bytes = sample(INTER);
    let mut own = FdfTemplate::new("Row 1.a");
    let mut fields = Fdf::new().with_field("total", "1").with_field("total", "2");
    fields
        .fields
        .extend((0..60_000).map(|i| Fdf::new().with_field(format!("a.long.name.of.a.field.{i}"), "").fields.remove(0)));
    own.fields = fields.with_field("total", "3").fields;
    let mut data = Fdf::new();
    data.pages = vec![FdfPage { templates: vec![own] }];
    let imported = Document::open(&bytes).unwrap().import_pages(&data, &[]).unwrap().data;
    assert_eq!(imported.fields.len(), 60_001);
    assert_eq!(imported.fields.last(), Fdf::new().with_field("total", "3").fields.first());
}

#[test]
fn permissions_and_encryption() {
    let build = |permissions: Permissions| {
        let (mut doc, font) = builder(INTER);
        let field = doc.add_template_field(Field::text("a", TextField::new(TextStyle::new(font, 9.0)))).unwrap();
        let mut template = page(0.1);
        template.add_widget(&mut doc, field, Widget::new(row(0))).unwrap();
        doc.add_template("t", template).unwrap();
        doc.add_template("empty", page(0.1)).unwrap();
        doc.add_page(page(0.1)).unwrap();
        doc.set_encryption(Encryption::new("user", "owner").with_permissions(permissions)).unwrap();
        doc.finish().unwrap()
    };
    let bytes = build(Permissions { assemble: true, ..Permissions::from_bits(0, 6) });
    let user = Document::open_with_password(&bytes, "user").unwrap();
    assert_eq!(user.file().encryption().unwrap().access, Access::User);
    assert!(user.instantiate_template("empty", 0).is_ok());
    assert!(user.instantiate_template("t", 0).unwrap_err().message.contains("form fields"));
    let owner = Document::open_with_password(&bytes, "owner").unwrap();
    let new = owner.instantiate_template("t", 0).unwrap();
    let new = Document::open_with_password(&new, "user").unwrap();
    assert_eq!(names(&new), ["a"]);
    let bytes = build(Permissions::from_bits(0, 6));
    let user = Document::open_with_password(&bytes, "user").unwrap();
    assert!(user.instantiate_template("empty", 0).is_err());
}

#[test]
fn forms_with_a_second_definition() {
    let bytes = sample(INTER);
    let doc = Document::open(&bytes).unwrap();
    let form = form(&doc).with("XFA", Object::Array(Vec::new()));
    let mut update = IncrementalUpdate::new(doc.file());
    update.set(doc.catalog_id(), doc.catalog().clone().with("AcroForm", form)).unwrap();
    let bytes = update.write().unwrap();
    let error = Document::open(&bytes).unwrap().instantiate_template("Row 1.a", 0).unwrap_err();
    assert!(matches!(error.kind, ErrorKind::Unsupported("Annex K")), "{error}");
}

#[test]
fn damaged_fields_of_templates() {
    let bytes = sample(INTER);
    let doc = Document::open(&bytes).unwrap();
    let page = doc.templates().unwrap().remove(0).1;
    let widget = doc.annotations(&page).unwrap().remove(0).dict;
    let id = doc.file().object_ids().find(|id| doc.file().get_dictionary(*id).is_ok_and(|d| d == widget)).unwrap();
    for (key, value) in [("FT", Object::name("Zz")), ("V", Object::from(7))] {
        let mut update = IncrementalUpdate::new(doc.file());
        update.set(id, widget.clone().with(key, value)).unwrap();
        let bytes = update.write().unwrap();
        // Otherwise nobody could read the form any more.
        assert!(Document::open(&bytes).unwrap().instantiate_template("Row 1.a", 0).is_err(), "{key}");
    }
}

#[test]
fn rich_text_of_existing_fields() {
    let (mut doc, font) = builder(INTER);
    let style = TextStyle::new(font, 10.0);
    let text = |rich: &str| TextField { rich: Some(RichText::from(rich)), ..TextField::new(style) };
    let field = doc.add_field(Field::text("a", text("Rich"))).unwrap();
    let mut first = page(0.1);
    first.add_widget(&mut doc, field, Widget::new(row(0))).unwrap();
    doc.add_page(first).unwrap();
    let field = doc.add_template_field(Field::text("a", text("other"))).unwrap();
    let mut template = page(0.1);
    template.add_widget(&mut doc, field, Widget::new(row(1))).unwrap();
    doc.add_template("t", template).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let new = doc.insert_pages(1, &[vec![PageTemplate::new("t").rename(false)]]).unwrap().bytes;
    assert_eq!(messages(&new), NONE);
    let new = Document::open(&new).unwrap();
    let field = new.form().unwrap().unwrap().field("a").unwrap().clone();
    assert_eq!(look(&new, field.widgets[0]), look(&new, field.widgets[1]));
}
