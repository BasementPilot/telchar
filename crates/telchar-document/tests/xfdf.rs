#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Form data and annotations in XFDF files (ISO 19444-1).

use telchar_document::{
    Annotation, AnnotationInfo, AnnotationKind, AttachedFile, BorderStyle, Callout, Caption, ChoiceField, ChoiceKind,
    ChoiceOption, DeviceColor, Document, DocumentBuilder, Fdf, FdfField, FdfValue, Field, FieldSelection, FieldValue,
    FileAttachment, FlagChange, FreeText, Leaders, LineEnding, LineShape, NoteIcon, PageBuilder, Paragraph, Quad, Rect,
    RichText, StampName, TextField, TextFormat, TextMarkup, TextStyle, Widget,
};
use telchar_syntax::{ErrorKind, Object};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn xfdf(body: &str) -> Vec<u8> {
    format!("<?xml version=\"1.0\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xml:space=\"preserve\">{body}</xfdf>")
        .into_bytes()
}

fn parse(body: &str) -> Fdf {
    Fdf::parse_xfdf(&xfdf(body)).unwrap()
}

fn error(body: &str) -> String {
    Fdf::parse_xfdf(&xfdf(body)).unwrap_err().to_string()
}

fn text_of(data: &Fdf) -> String {
    String::from_utf8(data.write_xfdf().unwrap().bytes).unwrap()
}

fn form(filled: bool) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    let style = TextStyle::new(doc.add_field_font(font).unwrap(), 11.0);
    let mut page = PageBuilder::new(Rect::from_size(400.0, 400.0));
    let value = |text: &str| if filled { text.to_owned() } else { String::new() };
    let notes = TextField { value: value("a < b & \"c\"\nsecond  line "), multiline: true, ..TextField::new(style) };
    let mut country = ChoiceField::combo_box(style, vec![ChoiceOption::exporting("Österreich", "AT")]);
    let mut list = ChoiceField::list_box(style, ["one", "two", "three"].map(ChoiceOption::new).to_vec());
    list.kind = ChoiceKind::ListBox { multi_select: true, top: 0 };
    if filled {
        country.selected = vec!["Österreich".into()];
        list.selected = vec!["one".into(), "three".into()];
    }
    let fields = [
        Field::text("person.name", TextField { value: value("Jörg Müller"), ..TextField::new(style) }),
        Field::text("person.address.city", TextField { value: value("Köln – Süd"), ..TextField::new(style) }),
        Field::text("notes", notes),
        Field::check_box("news", filled),
        Field::choice("country", country),
        Field::choice("list", list),
    ];
    for (row, field) in fields.into_iter().enumerate() {
        let field = doc.add_field(field).unwrap();
        let y = 340.0 - 50.0 * row as f64;
        page.add_widget(&mut doc, field, Widget::new(Rect::new(20.0, y, 220.0, y + 40.0))).unwrap();
    }
    let card = doc.add_field(Field::radio("card", filled.then_some("Visa"))).unwrap();
    for (x, option) in [(60.0, "Visa"), (90.0, "Eurocard")] {
        page.add_widget(&mut doc, card, Widget::new(Rect::new(x, 20.0, x + 15.0, 35.0)).with_option(option)).unwrap();
    }
    doc.add_page(page).unwrap();
    doc.finish().unwrap()
}

fn values(bytes: &[u8]) -> Vec<(String, FieldValue)> {
    let form = Document::open(bytes).unwrap().form().unwrap().unwrap();
    form.fields.into_iter().map(|f| (f.name, f.value)).collect()
}

fn fill(bytes: &[u8], data: &Fdf) -> Vec<u8> {
    let doc = Document::open(bytes).unwrap();
    let mut filler = doc.fill_form().unwrap();
    let report = filler.import(data).unwrap();
    assert!(report.unknown.is_empty() && report.ignored.is_empty());
    filler.finish().unwrap()
}

#[test]
fn fields_round_trip() {
    let (empty, filled) = (form(false), form(true));
    let doc = Document::open(&filled).unwrap();
    let data = doc.export_fields(&FieldSelection::All).unwrap().with_source("Bestellung ä&b.pdf");
    let file = data.write_xfdf().unwrap();
    assert!(file.left_out.is_empty());
    assert!(Fdf::is_xfdf(&file.bytes) && !Fdf::is_xfdf(&data.write().unwrap()));
    let read = Fdf::parse_xfdf(&file.bytes).unwrap();
    assert_eq!((&read.source, &read.source_id), (&data.source, &data.source_id));
    assert_eq!(read.is_from(&doc), Some(true));
    assert_eq!(read.field("person.address.city").unwrap().value, Some("Köln – Süd".into()));
    assert_eq!(read.field("list").unwrap().value, Some(FdfValue::Selected(vec!["one".into(), "three".into()])));
    assert_eq!(read.field("country").unwrap().value, Some("AT".into()));
    assert_eq!(read.field("card").unwrap().value, Some("Visa".into()));

    let imported = fill(&empty, &read);
    assert_eq!(values(&imported), values(&filled));
    assert_eq!(Document::open(&imported).unwrap().check(), vec![]);
    // The data of an empty form clear the values.
    let none = Document::open(&empty).unwrap().export_fields(&FieldSelection::All).unwrap();
    let none = Fdf::parse_xfdf(&none.write_xfdf().unwrap().bytes).unwrap();
    assert_eq!(values(&fill(&filled, &none)), values(&empty));
}

/// Fields of the same parent are together, whatever the order was.
#[test]
fn names_become_a_tree() {
    let data = Fdf::new().with_field("a.b", "1").with_field("c", "2").with_field("a.d.e", "3").with_field("a", "4");
    let text = text_of(&data);
    let fields = "<fields><field name=\"a\"><value>4</value><field name=\"b\"><value>1</value></field>\
        <field name=\"d\"><field name=\"e\"><value>3</value></field></field></field>\
        <field name=\"c\"><value>2</value></field></fields>";
    assert!(text.contains(fields), "{text}");
    let read = Fdf::parse_xfdf(text.as_bytes()).unwrap();
    let names: Vec<&str> = read.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["a", "a.b", "a.d.e", "c"]);

    assert!(Fdf::new().with_field("a..b", "").write_xfdf().is_err());
    assert!(Fdf::new().with_field("a", "").with_field("a", "").write_xfdf().is_err());
    assert!(Fdf::new().with_field(vec!["a"; 61].join("."), "").write_xfdf().is_err());
    let deep = Fdf::new().with_field(vec!["a"; 60].join("."), "x");
    assert_eq!(Fdf::parse_xfdf(text_of(&deep).as_bytes()).unwrap().fields, deep.fields);
}

#[test]
fn files_of_other_programs() {
    // Names with periods, CDATA, entities, comments, unknown parts.
    let data = parse(
        "<!-- x --><f href='a.pdf'/><ids original='' modified=''/><fields>\n <field name='a.b' mapping='m'>
          <value><![CDATA[1 < 2]]> &amp; &#xFC;</value></field><field name='none'/><other/>
          <field name='p'><value-richtext><p>Two</p><p>lines</p></value-richtext></field>
          <field name='q'><value>t</value><value-richtext>t</value-richtext></field></fields><info/>",
    );
    assert_eq!(data.source.as_deref(), Some("a.pdf"));
    assert_eq!(data.field("a.b").unwrap().value, Some("1 < 2 & ü".into()));
    assert_eq!(data.field("a.b").unwrap().ignored, ["mapping"]);
    assert_eq!(data.field("none").unwrap().value, None);
    assert_eq!(data.field("p").unwrap().value, Some("Two\nlines".into()));
    assert_eq!(data.field("q").unwrap().rich.as_ref().unwrap().plain_text(), "t");
    assert_eq!(data.ignored, ["ids", "fields/other", "info"]);

    // Prefixes, and other encodings.
    let body = "<x:xfdf xmlns:x='http://ns.adobe.com/xfdf/'><x:fields><x:field name='ä'><x:value>ö</x:value>\
        </x:field></x:fields></x:xfdf>";
    let expected = Some(FdfValue::from("ö"));
    let value = |bytes: &[u8]| Fdf::parse_xfdf(bytes).unwrap().field("ä").unwrap().value.clone();
    assert_eq!(value(body.as_bytes()), expected);
    assert_eq!(value(format!("\u{FEFF}{body}").as_bytes()), expected);
    let latin: Vec<u8> =
        format!("<?xml version='1.0' encoding='iso-8859-1'?>{body}").chars().map(|c| c as u8).collect();
    assert_eq!(value(&latin), expected);
    let units = || format!("\u{FEFF}<?xml version='1.0' encoding='UTF-16'?>{body}").encode_utf16().collect::<Vec<_>>();
    let little: Vec<u8> = units().iter().flat_map(|u| u.to_le_bytes()).collect();
    let big: Vec<u8> = units().iter().flat_map(|u| u.to_be_bytes()).collect();
    assert_eq!((value(&little), value(&big), value(&big[2..])), (expected.clone(), expected.clone(), expected));
    assert!(Fdf::is_xfdf(&little) && Fdf::is_xfdf(&big) && Fdf::is_xfdf(&latin) && !Fdf::is_xfdf(b"%FDF-1.2"));

    // A state by its name, or by the text that it stands for.
    let filled = fill(&form(false), &parse("<fields><field name='card'><value>Eurocard</value></field></fields>"));
    let card = values(&filled).into_iter().find(|v| v.0 == "card").unwrap().1;
    assert_eq!(card, FieldValue::Selected(vec!["Eurocard".into()]));
}

#[test]
fn invalid_files() {
    assert!(error("<fields><field><value/></field></fields>").contains("name"));
    assert!(error("<fields><field name='a'><value><b/></value></field></fields>").contains("element b"));
    assert!(error("<fields><field name='a'></fields>").contains("end tag"));
    assert!(Fdf::parse_xfdf(b"<html/>").unwrap_err().to_string().contains("xfdf"));
    assert!(Fdf::parse_xfdf(b"").is_err() && Fdf::parse_xfdf(b"\xFF\xFE<").is_err());
    assert!(Fdf::parse_xfdf(b"<!DOCTYPE xfdf><xfdf/>").is_err());
    assert!(Fdf::parse_xfdf(b"<xfdf>\xFF</xfdf>").is_err());
    let other = Fdf::parse_xfdf(b"<?xml version='1.0' encoding='Shift_JIS'?><xfdf/>").unwrap_err();
    assert!(matches!(other.kind, ErrorKind::Unsupported(_)));
    // Short files with very long names.
    let name = "n".repeat(1 << 20);
    let many = format!("<fields><field name='{name}'>{}</field></fields>", "<field name='a'/>".repeat(100));
    assert_eq!(Fdf::parse_xfdf(&xfdf(&many)).unwrap_err().kind, ErrorKind::LimitExceeded);

    let rect = "page='0' rect='0,0,9,9'";
    for (annotation, what) in [
        ("<text rect='0,0,9,9'/>".to_owned(), "page"),
        ("<text page='-1' rect='0,0,9,9'/>".to_owned(), "page"),
        ("<text page='0'/>".to_owned(), "rect"),
        ("<text page='0' rect='0,0,9'/>".to_owned(), "rect"),
        ("<text page='0' rect='0,0,9,nan'/>".to_owned(), "rect"),
        (format!("<text {rect} color='red'/>"), "color"),
        (format!("<text {rect} opacity='2'/>"), "opacity"),
        (format!("<highlight {rect} coords='1,2,3'/>"), "coords"),
        (format!("<line {rect} start='1,2'/>"), "end"),
        (format!("<square {rect} width='-1'/>"), "width"),
        (format!("<square {rect} style='odd'/>"), "style"),
        (format!("<square {rect} fringe='1'/>"), "fringe"),
        (format!("<freetext {rect} justification='odd'/>"), "justification"),
        (format!("<polygon {rect}><vertices>1,2,3</vertices></polygon>"), "vertices"),
        (format!("<ink {rect}><inklist><gesture>1</gesture></inklist></ink>"), "gesture"),
        (format!("<fileattachment {rect}/>"), "file"),
        (format!("<fileattachment {rect} file='a'><data encoding='hex'>1</data></fileattachment>"), "data"),
        (format!("<fileattachment {rect} file='a'><data MODE='odd'/></fileattachment>"), "MODE"),
    ] {
        let message = error(&format!("<annots>{annotation}</annots>"));
        assert!(message.contains(&format!("the {what} of a")), "{annotation}: {message}");
    }
}

#[test]
fn what_does_not_get_into_the_file() {
    let mut data = Fdf::new().with_field("a", "x\u{1}y").with_field("b", FdfValue::state(vec![0xFF]).unwrap());
    assert!(data.write_xfdf().is_err());
    data.fields[1] = FdfField {
        name: "b".into(),
        value: Some(FdfValue::File { name: "c.txt".into(), data: Some(vec![1]) }),
        flags: FlagChange { set: 1, ..FlagChange::default() },
        options: Some(vec!["x".into()]),
        ..FdfField::default()
    };
    data.status = Some("ok".into());
    let file = data.write_xfdf().unwrap();
    let expected =
        ["the status", "a: control characters", "b: the contents of the file", "b: the flags", "b: the options"];
    assert_eq!(file.left_out, expected);
    let read = Fdf::parse_xfdf(&file.bytes).unwrap();
    assert_eq!(read.field("a").unwrap().value, Some("xy".into()));
    assert_eq!(read.field("b").unwrap().value, Some("c.txt".into()));
}

/// A page with annotations of all types that XFDF files can have.
fn commented() -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    let style =
        TextStyle { color: DeviceColor::Rgb(0.0, 0.0, 1.0), ..TextStyle::new(doc.add_field_font(font).unwrap(), 10.0) };
    let mut page = PageBuilder::new(Rect::from_size(600.0, 600.0));
    let file = AttachedFile::embedded("größe.txt", "data of the file").with_media_type("text/plain");
    let file = doc.add_file(&file).unwrap();
    let red = DeviceColor::Rgb(1.0, 0.0, 0.0);
    let note = Annotation::note(20.0, 580.0, NoteIcon::Key)
        .with_contents("Größe\nprüfen")
        .with_author("Zoë")
        .with_subject("Frage <1>")
        .with_name("note")
        .with_popup(Rect::new(200.0, 500.0, 380.0, 580.0), true);
    let note = page.add_annotation(&mut doc, note).unwrap();
    let callout =
        Callout { target: (300.0, 300.0), knee: Some((250.0, 320.0)), end: (220.0, 320.0), ending: LineEnding::Circle };
    let line = LineShape {
        start: (300.0, 100.0),
        end: (500.0, 150.0),
        endings: (LineEnding::OpenArrow, LineEnding::Butt),
        interior: Some(red),
        leaders: Some(Leaders { length: 12.0, extension: 4.0, offset: 2.0 }),
        caption: Some(Caption::new(font, 9.0)),
        dimension: true,
    };
    let cloud = AnnotationKind::Polygon {
        vertices: vec![(400.0, 400.0), (500.0, 400.0), (450.0, 480.0)],
        interior: Some(DeviceColor::Rgb(0.8, 1.0, 0.8)),
        cloud: Some(1.0),
    };
    let rich = RichText::new().with(Paragraph::new().text("plain ").styled("bold", TextFormat::new().bold()));
    let box_kind = FreeText {
        rect: Rect::new(100.0, 300.0, 220.0, 340.0),
        style,
        callout: Some(callout),
        cloud: None,
        typewriter: false,
    };
    let annotations = [
        Annotation::note(20.0, 580.0, NoteIcon::Comment).with_contents("Ja").with_name("answer").in_reply_to(note),
        Annotation::free_text(Rect::new(20.0, 400.0, 180.0, 440.0), style, "Text in a box").with_name("text"),
        Annotation::new(AnnotationKind::FreeText(box_kind)).with_contents("Look here").with_name("callout"),
        Annotation::new(AnnotationKind::Line(line)).with_contents("12 cm").with_name("line"),
        Annotation::rectangle(Rect::new(20.0, 200.0, 80.0, 240.0))
            .with_border_style(BorderStyle::Beveled)
            .with_line_width(3.0)
            .with_name("square"),
        Annotation::ellipse(Rect::new(100.0, 200.0, 160.0, 240.0)).with_dash(4.0, 2.0).with_name("circle"),
        Annotation::new(cloud).with_opacity(0.5).with_name("polygon"),
        Annotation::poly_line(vec![(20.0, 20.0), (60.0, 60.0), (100.5, 20.25)]).with_name("polyline"),
        Annotation::ink(vec![vec![(200.0, 20.0), (210.0, 40.0)], vec![(220.0, 20.0), (230.0, 40.0), (240.0, 20.0)]])
            .with_name("ink"),
        Annotation::markup(TextMarkup::Highlight, [Rect::new(20.0, 500.0, 90.0, 512.0)])
            .with_rich_contents(rich)
            .with_name("highlight"),
        Annotation::markup(
            TextMarkup::Underline,
            [Quad([(120.0, 500.0), (167.5, 514.75), (164.5, 524.25), (117.0, 509.5)])],
        )
        .with_name("underline"),
        Annotation::markup(TextMarkup::Squiggly, [Rect::new(20.0, 480.0, 90.0, 492.0)]).with_name("squiggly"),
        Annotation::markup(TextMarkup::StrikeOut, [Rect::new(20.0, 460.0, 90.0, 472.0)]).with_name("strikeout"),
        Annotation::new(AnnotationKind::Caret { rect: Rect::new(250.0, 500.0, 270.0, 512.0), paragraph: true })
            .with_name("caret"),
        Annotation::stamp(Rect::new(300.0, 520.0, 420.0, 560.0), StampName::Approved, font).with_name("stamp"),
        Annotation::redaction([Rect::new(20.0, 440.0, 90.0, 452.0)]).with_line_width(0.0).with_name("redact"),
    ];
    for annotation in annotations {
        page.add_annotation(&mut doc, annotation).unwrap();
    }
    let attachment = FileAttachment::new(Rect::new(500.0, 500.0, 520.0, 520.0), file);
    page.add_annotation(&mut doc, Annotation::new(AnnotationKind::File(attachment)).with_name("file")).unwrap();
    doc.add_page(page).unwrap();
    doc.finish().unwrap()
}

fn blank() -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    doc.add_page(PageBuilder::new(Rect::from_size(600.0, 600.0))).unwrap();
    doc.finish().unwrap()
}

fn annotations(bytes: &[u8]) -> Vec<AnnotationInfo> {
    let doc = Document::open(bytes).unwrap();
    doc.annotations(&doc.pages().unwrap()[0]).unwrap()
}

/// Imports into an empty page; returns the file and how many were not drawn.
fn import(data: &Fdf, with_font: bool) -> (Vec<u8>, usize) {
    let target = blank();
    let doc = Document::open(&target).unwrap();
    let mut annotator = doc.annotate().unwrap();
    if with_font {
        let font = annotator.builder().add_font(INTER).unwrap();
        annotator.set_text_font(font);
    }
    let report = annotator.import(data).unwrap();
    (annotator.finish().unwrap(), report.undrawn.len())
}

#[test]
fn annotations_round_trip() {
    let source = commented();
    let mut data = Fdf::new();
    Document::open(&source).unwrap().export_annotations(&mut data, |_, _| true).unwrap();
    let file = data.write_xfdf().unwrap();
    assert!(file.left_out.is_empty(), "{:?}", file.left_out);
    let read = Fdf::parse_xfdf(&file.bytes).unwrap();
    assert!(read.ignored.is_empty(), "{:?}", read.ignored);
    assert_eq!(read.annotations().len(), data.annotations().len());
    // Writing what was read gives the same file, apart from the identifier.
    let again = read.write_xfdf().unwrap();
    assert_eq!(again, Fdf::parse_xfdf(&again.bytes).unwrap().write_xfdf().unwrap());

    let (result, undrawn) = import(&read, true);
    assert_eq!(undrawn, 0);
    let doc = Document::open(&result).unwrap();
    assert_eq!(doc.check(), vec![]);
    let (before, after) = (annotations(&source), annotations(&result));
    for old in &before {
        let new = |a: &&AnnotationInfo| match &old.name {
            Some(name) => a.name.as_ref() == Some(name),
            None => a.subtype == old.subtype,
        };
        let new = after.iter().find(new).unwrap_or_else(|| panic!("{:?}", old.name));
        let what = old.name.as_deref().unwrap_or("popup");
        assert_eq!((&new.subtype, &new.contents), (&old.subtype, &old.contents), "{what}");
        assert_eq!((&new.author, &new.subject, new.flags), (&old.author, &old.subject, old.flags), "{what}");
        assert_eq!((&new.quads, &new.paths, &new.rich), (&old.quads, &old.paths, &old.rich), "{what}");
        assert_eq!((&new.icon, &new.border, new.opacity), (&old.icon, &old.border, old.opacity), "{what}");
        assert_eq!(
            (new.has_appearance, new.reply_to.is_some()),
            (old.has_appearance, old.reply_to.is_some()),
            "{what}"
        );
        let near = |a: f64, b: f64| (a - b).abs() < 1e-3;
        assert!(near(new.rect.llx, old.rect.llx) && near(new.rect.ury, old.rect.ury), "{what}");
        assert!(near(new.rect.urx, old.rect.urx) && near(new.rect.lly, old.rect.lly), "{what}");
        for key in ["IT", "LE", "LL", "LLE", "LLO", "Cap", "CP", "CL", "Q", "Sy", "BE", "Open"] {
            let value = |a: &AnnotationInfo| a.dict.get(key).filter(|o| **o != Object::Boolean(false)).cloned();
            assert_eq!(value(new), value(old), "{what}: {key}");
        }
    }
    let files = doc.file_annotations(&doc.pages().unwrap()[0]).unwrap();
    let (_, entry) = &files[0];
    assert_eq!((entry.name.as_str(), entry.media_type.as_deref()), ("größe.txt", Some("text/plain")));
    assert_eq!(doc.file_data(entry).unwrap().unwrap(), b"data of the file");
}

/// Files of other programs have annotations without appearances.
#[test]
fn annotations_are_drawn() {
    let body = "<annots><freetext page='0' rect='10,10,200,60' flags='print' color='#FFFF00' justification='centered'>
        <contents>Hello</contents><defaultappearance>1 0 0 rg /Helv 12 Tf</defaultappearance></freetext>
        <stamp page='0' rect='10,100,200,150' icon='Draft'/>
        <square page='0' rect='10,200,100,250' interior-color='#00FF00' width='0' fringe='5,5,5,5'/>
        <freetext page='0' rect='10,300,20,305'><contents>This text is too long for its box</contents>
        <defaultappearance>/Helv 12 Tf</defaultappearance></freetext>
        <highlight page='0' rect='0,0,9,9' coords='0,9,9,9,0,0,9,0'/><text page='0' rect='300,300,310,310' state='Accepted'
        statemodel='Review' title='A' inreplyto='n'/><text page='0' rect='300,300,318,318' name='n' icon='Odd'/></annots>";
    let data = parse(body);
    let (with_font, undrawn) = import(&data, true);
    assert_eq!(undrawn, 1);
    let found = annotations(&with_font);
    let drawn: Vec<bool> = found.iter().map(|a| a.has_appearance).collect();
    assert_eq!(drawn, [true, true, true, false, true, false, true]);
    // The area without the differences is what viewers would draw.
    assert_eq!(found[2].rect, Rect::new(15.0, 205.0, 95.0, 245.0));
    assert!(!found[2].dict.contains_key("RD"));
    let doc = Document::open(&with_font).unwrap();
    let page = &doc.pages().unwrap()[0];
    assert!(doc.annotations(page).unwrap()[0].dict.contains_key("DA"));

    let (without, undrawn) = import(&data, false);
    assert_eq!(undrawn, 3);
    assert!(!annotations(&without)[0].has_appearance && annotations(&without)[2].has_appearance);
}

#[test]
fn entries_that_xfdf_files_cannot_have() {
    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
    let mut square = Annotation::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0))
        .with_color(DeviceColor::Cmyk(0.0, 1.0, 1.0, 0.5))
        .with_corners(3.0, 3.0);
    square.language = Some("de".into());
    page.add_annotation(&mut doc, square.with_name("s")).unwrap();
    let form = doc.add_stream(
        telchar_syntax::Dictionary::new()
            .with("Type", Object::name("XObject"))
            .with("Subtype", Object::name("Form"))
            .with("BBox", Object::Array([0, 0, 9, 9].map(Object::from).to_vec())),
        b"",
    );
    page.add_annotation(&mut doc, Annotation::watermark(Rect::new(0.0, 0.0, 9.0, 9.0), form)).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let mut data = Fdf::new();
    Document::open(&bytes).unwrap().export_annotations(&mut data, |_, _| true).unwrap();
    let file = data.write_xfdf().unwrap();
    let expected = [
        "Square s on page 1: C in CMYK, which became RGB",
        "Square s on page 1: the round corners of the border",
        "Square s on page 1: Lang",
        "Watermark on page 1",
    ];
    assert_eq!(file.left_out, expected);
    assert!(String::from_utf8(file.bytes).unwrap().contains("color=\"#800000\""));
}

#[test]
fn parts_that_are_not_read() {
    let data = parse(
        "<annots><link page='0' rect='0,0,9,9'/><sound page='0' rect='0,0,9,9'/>
        <text page='0' rect='0,0,9,9' flags='print,odd' new='1'><popup open='yes'/><thing/></text>
        <stamp page='0' rect='0,0,9,9'><appearance>!</appearance></stamp></annots>",
    );
    assert_eq!(data.annotations().len(), 2);
    let ignored = &data.ignored;
    assert_eq!(ignored[..3], ["annots/link", "annots/sound", "the flag odd"]);
    assert!(["text/new", "text/thing"].iter().all(|what| ignored.iter().any(|i| i == what)), "{ignored:?}");
    assert!(ignored.iter().any(|i| i.starts_with("stamp/appearance (")), "{ignored:?}");
}

#[test]
fn colors_and_pages_that_are_no_numbers() {
    let rect = "rect='0,0,9,9'";
    assert!(error(&format!("<annots><square page='0' {rect} color='#12  34'/></annots>")).contains("the color of a"));
    for page in ["18446744073709551615", "9223372036854775808"] {
        assert!(error(&format!("<annots><square page='{page}' {rect}/></annots>")).contains("the page of a"), "{page}");
    }
}

/// Short files that describe very large drawings.
#[test]
fn appearances_have_limits() {
    let empty = form(false);
    let doc = Document::open(&empty).unwrap();
    let corners: Vec<String> = (0..2000).map(|i| format!("{},{i}", (i % 2) * 900_000_000)).collect();
    let quads = vec!["0,1,900000000,1,0,0,900000000,0"; 500].join(",");
    let common = "page='0' rect='0,0,900000000,900000000' color='#FF0000'";
    for annotation in [
        format!("<circle {common} style='cloudy' intensity='1'/>"),
        format!("<polygon {common} style='cloudy' intensity='1'><vertices>{}</vertices></polygon>", corners.join(";")),
        format!("<squiggly {common} coords='{quads}'/>"),
    ] {
        let mut annotator = doc.annotate().unwrap();
        assert!(annotator.import(&parse(&format!("<annots>{annotation}</annots>"))).unwrap().undrawn.is_empty());
        let length = annotator.finish().unwrap().len() - empty.len();
        assert!((1000..5_000_000).contains(&length), "{length}: {}", &annotation[..20]);
    }
}

/// Appearances in which references lead to references.
#[test]
fn long_chains_of_references() {
    let mut file =
        "%FDF-1.2\n1 0 obj<</FDF<</Annots[<</Subtype/Stamp/Rect[0 0 9 9]/Page 0/AP<</N 2 0 R>>>>]>>>>endobj\n"
            .to_owned();
    for i in 2..50_000 {
        file += &format!("{i} 0 obj {} 0 R endobj\n", i + 1);
    }
    file += "50000 0 obj 1 endobj trailer<</Root 1 0 R>>";
    let written = Fdf::parse(file.as_bytes()).unwrap().write_xfdf().unwrap();
    assert!(written.left_out[0].contains("AP"), "{:?}", written.left_out);
}

/// Files with very many different attributes or unknown elements.
#[test]
fn many_names() {
    let names = |form: fn(usize) -> String| (0..40_000).map(form).collect::<String>();
    assert_eq!(parse(&names(|i| format!("<q{i}/>"))).ignored.len(), 1000);
    let started = std::time::Instant::now();
    let attributes = names(|i| format!(" a{i}=''"));
    assert!(RichText::parse(&format!("<body{attributes}/>")).is_ok());
    assert!(started.elapsed().as_secs() < 30);
    assert!(RichText::parse("<body a='1' b='2' a='3'/>").is_err());
}

/// Annotations of damaged files, as they are in documents. What the format
/// cannot have is reported, and the rest can be read again.
#[test]
fn damaged_annotations_are_left_out() {
    let fdf = |annotations: &str| {
        format!("%FDF-1.2\n1 0 obj<</FDF<</Annots[{annotations}]>>>>endobj\ntrailer<</Root 1 0 R>>").into_bytes()
    };
    for (entries, left_out) in [
        ("/Subtype/Line", "L"),
        ("/Subtype/Line/L[1 2 3]", "L"),
        ("/Subtype/FileAttachment", "FS"),
        ("/Subtype/Highlight/QuadPoints[1 2 3]", "QuadPoints"),
        ("/Subtype/Square/CA 7", "CA"),
        ("/Subtype/Square/RD[1 2 3]", "RD"),
        ("/Subtype/PolyLine/Vertices[1 2 3]", "Vertices"),
        ("/Subtype/Ink/InkList[[1 2 3]]", "InkList"),
        ("/Subtype/Square/BS<</W -1>>", ""),
        ("/Subtype/Square/BS<</W 1/S/D/D[-1 2]>>", ""),
        ("/Subtype/Square/Border[0 0 1[-1 2]]", ""),
    ] {
        let data = Fdf::parse(&fdf(&format!("<<{entries}/Rect[0 0 9 9]/Page 0>>"))).unwrap();
        let written = data.write_xfdf().unwrap();
        assert!(Fdf::parse_xfdf(&written.bytes).is_ok(), "{entries}: {}", String::from_utf8_lossy(&written.bytes));
        assert!(written.left_out.iter().any(|w| w.contains(left_out)) || left_out.is_empty(), "{:?}", written.left_out);
    }
    // One half of a surrogate pair, and a page that no document has.
    let text = Fdf::parse(&fdf("<</Subtype/Text/Rect[0 0 9 9]/Page 0/T<FEFF0041D800>>>")).unwrap();
    assert!(text.annotations()[0].author.as_deref().unwrap().starts_with('A'));
    let page = Fdf::parse(&fdf("<</Subtype/Text/Rect[0 0 9 9]/Page 9223372036854775807>>"));
    assert!(page.is_err_and(|e| e.to_string().contains("Page")));
}
