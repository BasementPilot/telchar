//! What applications need to set lines of text: characters that only matter
//! for breaking lines, justified lines, and texts in forms and elements.
#![allow(missing_docs, clippy::unwrap_used, clippy::panic)]

use telchar_document::{
    Artifact, ArtifactSubtype, Document, DocumentBuilder, FontId, FormBuilder, PageBuilder, Rect, StandardType,
};
use telchar_fonts::{Font, Shaping};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const LAYOUT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/TelcharTestLayout.ttf");

fn start(font: &[u8]) -> (DocumentBuilder, FontId, PageBuilder) {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(font).unwrap();
    (doc, font, PageBuilder::new(Rect::a4()))
}

fn text_of(doc: DocumentBuilder) -> String {
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert!(doc.check().is_empty(), "{:?}", doc.check());
    doc.page_text(&doc.pages().unwrap()[0]).unwrap().text()
}

#[test]
fn hyphens_without_a_glyph_of_their_own_keep_their_meaning() {
    let font = Font::parse(INTER).unwrap();
    assert_eq!(font.glyph_index('\u{AD}'), None);
    assert!(font.text_glyph('\u{AD}').is_some());
    assert_eq!(font.text_glyph('\u{AD}'), font.text_glyph('\u{2010}'));
    assert_eq!(font.text_glyph('x'), font.glyph_index('x'));
    assert_eq!(font.text_glyph('\u{FFFE}'), None);

    for simple in [false, true] {
        let mut doc = DocumentBuilder::new();
        let parsed = Font::parse(INTER).unwrap();
        let id = if simple { doc.add_simple_font(parsed) } else { doc.add_parsed_font(parsed) }.unwrap();
        let text = "Teil\u{AD} E\u{2010}Mail a-b";
        let mut page = PageBuilder::new(Rect::a4());
        let width = page.draw_text(&mut doc, id, 10.0, 50.0, 700.0, text).unwrap();
        assert!((width - doc.measure(id, text, 10.0).unwrap()).abs() < 1e-9);
        let shaped = doc.shape_with(id, text, &Shaping::default()).unwrap();
        page.draw_shaped_text(&mut doc, id, 10.0, 50.0, 680.0, &shaped).unwrap();
        doc.add_page(page).unwrap();
        assert_eq!(text_of(doc).trim_end(), format!("{text}\n{text}"), "simple: {simple}");
    }
}

#[test]
fn a_justified_line_has_the_width_and_the_text() {
    let (mut doc, font, mut page) = start(INTER);
    let text = "Die Teilnehmer\u{A0}unterlagen AV nach Tagen";
    let natural = doc.measure(font, text, 11.0).unwrap();
    for (line, width) in [(0.0, natural + 40.0), (1.0, natural - 5.0), (2.0, natural)] {
        let shaped = doc.shape(font, text).unwrap();
        assert_eq!(shaped.spaces, [3, 14, 25, 28, 33]);
        let shaped = shaped.justified(11.0, width);
        let drawn = page.draw_shaped_text(&mut doc, font, 11.0, 50.0, 700.0 - 20.0 * line, &shaped).unwrap();
        assert!((drawn - width).abs() < 0.001, "{drawn} {width}");
    }
    doc.add_page(page).unwrap();
    let found = text_of(doc);
    assert_eq!(found.lines().count(), 3);
    assert!(found.lines().all(|line| line.replace('\u{A0}', " ") == text.replace('\u{A0}', " ")), "{found}");
}

#[test]
fn justifying_knows_the_glyphs_of_substituted_text() {
    let (mut doc, font, _) = start(LAYOUT);
    // The ligature makes three glyphs of the five letters.
    let shaped = doc.shape_with(font, "affix", &Shaping::default()).unwrap();
    assert!(shaped.spaces.is_empty());
    assert_eq!(shaped.clone().justified(10.0, 500.0), shaped);
    let (mut doc, font, _) = start(INTER);
    let shaped = doc.shape_with(font, "a b", &Shaping::default()).unwrap();
    assert_eq!(shaped.spaces, [1]);
    for (size, width) in [(0.0, 100.0), (f64::NAN, 100.0), (10.0, f64::INFINITY)] {
        assert_eq!(shaped.clone().justified(size, width), shaped);
    }
}

#[test]
fn an_empty_text_has_no_width() {
    let (mut doc, font, mut page) = start(INTER);
    let drawn = page.draw_text(&mut doc, font, 10.0, 0.0, 0.0, "").unwrap();
    for width in [drawn, doc.measure(font, "", 10.0).unwrap()] {
        assert!(width == 0.0 && width.is_sign_positive());
    }
}

#[test]
fn control_characters_are_explained() {
    let (mut doc, font, mut page) = start(INTER);
    for error in [
        page.draw_text(&mut doc, font, 10.0, 0.0, 0.0, "a\nb").unwrap_err(),
        doc.measure(font, "a\tb", 10.0).unwrap_err(),
    ] {
        assert!(error.message.contains("one line"), "{error}");
    }
    let error = doc.measure(font, "\u{1F600}", 10.0).unwrap_err();
    assert!(error.message.contains("U+1F600 is not in font Inter") && !error.message.contains("one line"), "{error}");
}

#[test]
fn forms_draw_text_and_images() {
    let (mut doc, font, mut page) = start(INTER);
    let png = include_bytes!("../../../tests/fixtures/images/rgb8.png");
    let image = doc.add_image(&telchar_document::ImageSource::from_bytes(png).unwrap()).unwrap();
    let mut form = FormBuilder::new(Rect::a4());
    let width = form.draw_text(&mut doc, font, 12.0, 50.0, 700.0, "Briefkopf").unwrap();
    assert!((width - doc.measure(font, "Briefkopf", 12.0).unwrap()).abs() < 1e-9);
    form.draw_image(image, 50.0, 720.0, 20.0, 20.0);
    let form = doc.add_form(form).unwrap();
    let name = page.add_xobject(form);
    page.content().draw_xobject(&name);
    doc.add_page(page).unwrap();
    assert_eq!(text_of(doc).trim_end(), "Briefkopf");
}

#[test]
fn closures_close_what_they_open() {
    let (mut doc, font, mut page) = start(INTER);
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let paragraph = doc.add_element(Some(root), StandardType::P).unwrap();
    let width =
        page.with_tag(&mut doc, paragraph, |page, doc| page.draw_text(doc, font, 10.0, 50.0, 700.0, "Text")).unwrap();
    assert!(width > 0.0);
    page.with_artifact(&Artifact::pagination(ArtifactSubtype::PageNum), |page| {
        page.draw_text(&mut doc, font, 8.0, 50.0, 40.0, "1")
    })
    .unwrap();
    // An error inside leaves nothing open.
    assert!(page.with_tag(&mut doc, paragraph, |page, doc| page.draw_text(doc, font, 10.0, 0.0, 0.0, "\n")).is_err());
    doc.add_page(page).unwrap();
    assert_eq!(text_of(doc).trim_end(), "Text\n1");
}
