#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Form fields with glyphs that have colours of their own (12.7.4.3, ADR 0053).

use telchar_document::{
    Alignment, Annotation, Document, DocumentBuilder, Field, PageBuilder, Rect, RichText, TextField, TextStyle, Widget,
};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object};

const FACE: &str = "\u{1F600}";

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// A form with a field and its value; the font is for `characters`.
fn form(name: &str, characters: &str, value: &str, colors: bool) -> telchar_syntax::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(data(name))?;
    if !colors {
        doc.set_color_glyphs(font, false)?;
    }
    let font = doc.add_field_font_with(font, characters)?;
    let mut page = PageBuilder::new(Rect::a4());
    let mut text = TextField::new(TextStyle { alignment: Alignment::Center, ..TextStyle::new(font, 12.0) });
    value.clone_into(&mut text.value);
    let field = doc.add_field(Field::text("a", text))?;
    page.add_widget(&mut doc, field, Widget::new(Rect::new(50.0, 700.0, 250.0, 720.0)))?;
    doc.add_page(page)?;
    doc.finish()
}

/// The content of the appearance of the only annotation, and its Type 3 fonts.
fn appearance(bytes: &[u8]) -> (String, Vec<Dictionary>) {
    let doc = Document::open(bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let file = doc.file();
    let page = file.get_dictionary(doc.pages().unwrap()[0].id).unwrap();
    let Object::Array(annotations) = file.resolve(page.get("Annots").unwrap()).unwrap() else { panic!() };
    let widget = file.resolve(&annotations[0]).unwrap().as_dictionary().unwrap().clone();
    let id = widget.get_dictionary("AP").unwrap().get_reference("N").unwrap();
    let Some(IndirectBody::Stream(stream)) = file.get(id).unwrap() else { panic!() };
    let content = telchar_filters::decode_stream(&stream, &Default::default()).unwrap();
    let resources = file.resolve(stream.dict.get("Resources").unwrap()).unwrap();
    let fonts = file.resolve(resources.as_dictionary().unwrap().get("Font").unwrap()).unwrap();
    let fonts = fonts.as_dictionary().unwrap().iter();
    let fonts = fonts.map(|(_, font)| file.resolve(font).unwrap().as_dictionary().unwrap().clone());
    let type3 = fonts.filter(|font| font.get_name("Subtype").unwrap() == "Type3").collect();
    (String::from_utf8_lossy(&content).into_owned(), type3)
}

fn filled(bytes: &[u8], value: &str, fallback: Option<&str>) -> telchar_syntax::Result<Vec<u8>> {
    let doc = Document::open(bytes)?;
    let mut form = doc.fill_form()?;
    if let Some(name) = fallback {
        form.set_fallback_font(data(name))?;
    }
    form.set_text("a", value)?;
    form.finish()
}

#[test]
fn values_in_color() {
    for name in ["TelcharTestColor.ttf", "TelcharTestSbix.ttf", "TelcharTestStrikes.ttf", "TelcharTestSvg.ttf"] {
        let bytes = form(name, FACE, &format!("A {FACE}"), true).unwrap();
        let (content, fonts) = appearance(&bytes);
        assert_eq!(fonts.len(), 1, "{name}");
        // Two glyphs with colours, and the space between them.
        assert_eq!((content.matches(" Tj").count(), content.matches("/FF1C1 12 Tf").count()), (3, 2), "{content}");
        assert!(content.find("/FF1C1").unwrap() > content.find("/FF1 12 Tf").unwrap());
        // Other programs fill in the field later, too.
        let bytes = filled(&bytes, &format!("{FACE}B"), None).unwrap();
        let (content, fonts) = appearance(&bytes);
        assert_eq!((fonts.len(), content.matches("/FF1C1 12 Tf").count()), (1, 2), "{content}");
        // The document tells the text that is seen.
        let doc = Document::open(&bytes).unwrap();
        let page = &doc.pages().unwrap()[0];
        assert_eq!(page.resources.iter().count(), 0);
        let value = doc.form_fields().unwrap()[0].value.clone();
        let Some(Object::String(value)) = value else { panic!("{value:?}") };
        assert_eq!(telchar_syntax::decode_text_string(value.as_bytes()).unwrap().text, format!("{FACE}B"));
    }
}

#[test]
fn values_without_color() {
    let bytes = form("TelcharTestColor.ttf", FACE, &format!("A{FACE}"), false).unwrap();
    assert_eq!(appearance(&bytes).1.len(), 0);
    // Without colours there, filling in does not add any.
    assert_eq!(appearance(&filled(&bytes, FACE, None).unwrap()).1.len(), 0);
    // Letters of Latin text alone are as before.
    let bytes = form("TelcharTestColor.ttf", "", "AB", true).unwrap();
    assert_eq!(appearance(&bytes).1.len(), 0);
}

#[test]
fn what_cannot_be_shown() {
    // Nobody asked for Y, whose gradient has the colour of the text.
    assert!(form("TelcharTestColor.ttf", FACE, "", true).is_ok());
    assert!(form("TelcharTestColor.ttf", FACE, "Y", true).is_ok());
    let error = form("TelcharTestColor.ttf", "\u{E00C}", "", true).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported("9.6.4"), "{error}");
    // Glyphs that are neither outlines nor pictures.
    let error = form("TelcharTestStrikes.ttf", FACE, "C", true).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidContent, "{error}");
    let error = form("TelcharTestStrikes.ttf", FACE, "", false).unwrap_err();
    assert!(error.message.contains("only pictures"), "{error}");
}

#[test]
fn fallback_fonts() {
    let bytes = form("Inter-Regular.ttf", "", "A", true).unwrap();
    assert!(filled(&bytes, FACE, None).is_err());
    let bytes = filled(&bytes, &format!("B{FACE}"), Some("TelcharTestColor.ttf")).unwrap();
    let (content, fonts) = appearance(&bytes);
    assert_eq!((fonts.len(), content.matches("/TelcharFBC1 12 Tf").count()), (1, 2), "{content}");
}

#[test]
fn rich_text_and_annotations() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(data("TelcharTestColor.ttf")).unwrap();
    let font = doc.add_field_font_with(font, FACE).unwrap();
    let mut page = PageBuilder::new(Rect::a4());
    let text = format!("a{FACE}");
    let mut note = Annotation::free_text(Rect::new(50.0, 600.0, 250.0, 650.0), TextStyle::new(font, 12.0), &text);
    note.rich = Some(RichText::parse(&format!("<body><p>{text}</p></body>")).unwrap());
    page.add_annotation(&mut doc, note).unwrap();
    doc.add_page(page).unwrap();
    let (content, fonts) = appearance(&doc.finish().unwrap());
    assert_eq!((fonts.len(), content.matches("/FF1C1 12 Tf").count()), (1, 1), "{content}");
}
