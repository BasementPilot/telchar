#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Text with glyphs that have colours of their own (9.6.4, ADR 0053). What they
//! look like is compared in `tools/verify_color_glyphs.py`.

use telchar_document::{
    ContentBuilder, Document, DocumentBuilder, FontId, FormBuilder, Metadata, OutputIntent, PageBuilder, PdfaLevel,
    Rect,
};
use telchar_fonts::Shaping;
use telchar_syntax::{Dictionary, ErrorKind, Object, PdfDate, Result};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn with(name: &str) -> (DocumentBuilder, FontId, PageBuilder) {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(data(name)).unwrap();
    (doc, font, PageBuilder::new(Rect::a4()))
}

fn finish(mut doc: DocumentBuilder, page: PageBuilder) -> Vec<u8> {
    doc.add_page(page).unwrap();
    doc.finish().unwrap()
}

/// The content, the text and the Type 3 fonts of the first page.
fn read(bytes: &[u8]) -> (String, String, Vec<Dictionary>) {
    let doc = Document::open(bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let page = &doc.pages().unwrap()[0];
    let content = String::from_utf8_lossy(&doc.page_content(page).unwrap()).into_owned();
    let dict = |o: &Object| doc.file().resolve(o).unwrap().as_dictionary().unwrap().clone();
    let fonts = page.resources.get_dictionary("Font").map(|fonts| fonts.iter().map(|(_, font)| dict(font)).collect());
    let fonts: Vec<Dictionary> = fonts.unwrap_or_default();
    let type3 = fonts.into_iter().filter(|font| font.get_name("Subtype").unwrap() == "Type3").collect();
    (content, doc.page_text(page).unwrap().text(), type3)
}

#[test]
fn glyphs_with_and_without_colors() {
    let (mut doc, font, mut page) = with("TelcharTestColor.ttf");
    page.draw_text(&mut doc, font, 20.0, 50.0, 700.0, "aB \u{1F600}B").unwrap();
    let bytes = finish(doc, page);
    let (content, text, fonts) = read(&bytes);
    assert_eq!(text.trim(), "aB \u{1F600}B");
    // a and the space with the first font, B and the face with the other one.
    assert_eq!(content.matches(" Tf").count(), 7, "{content}");
    assert!(content.contains("[<21>] TJ") && content.contains("[<22>] TJ"), "{content}");
    let [type3] = &fonts[..] else { panic!("{fonts:?}") };
    assert_eq!(type3.get("LastChar"), Some(&Object::from(34)));
    let names: Vec<_> =
        type3.get_dictionary("CharProcs").unwrap().iter().map(|(name, _)| format!("{name:?}")).collect();
    assert!(names.iter().any(|name| name.contains("u1F600")), "{names:?}");
    assert!(type3.contains_key("ToUnicode") && type3.contains_key("FontDescriptor"));
}

#[test]
fn one_color_only() {
    let (mut doc, font, mut page) = with("TelcharTestColor.ttf");
    doc.set_color_glyphs(font, false).unwrap();
    page.draw_text(&mut doc, font, 20.0, 50.0, 700.0, "B").unwrap();
    doc.set_color_glyphs(font, true).unwrap();
    doc.set_color_glyphs(font, true).unwrap();
    page.draw_text(&mut doc, font, 20.0, 50.0, 600.0, "B").unwrap();
    let (content, text, fonts) = read(&finish(doc, page));
    assert_eq!((text.split_whitespace().count(), fonts.len()), (2, 1));
    assert!(content.find("Tj").unwrap() < content.find("[<21>] TJ").unwrap(), "{content}");
    // Content without the fonts for colours shows the outlines.
    let (mut doc, font, mut page) = with("TelcharTestColor.ttf");
    let shaped = doc.shape(font, "B").unwrap();
    let object = doc.font_object(font).unwrap();
    let name = page.add_font(object);
    page.content().begin_text().font(&name, 20.0).move_text(50.0, 700.0).show(&shaped).end_text();
    let (_, text, fonts) = read(&finish(doc, page));
    assert_eq!((text.trim(), fonts.len()), ("B", 0));
}

#[test]
fn what_cannot_be_drawn() {
    let (mut doc, font, _) = with("TelcharTestColor.ttf");
    // A gradient of the colour of the text, and a sum of colours.
    for text in ["Y", "\u{E00C}"] {
        let error = doc.shape(font, text).unwrap_err();
        assert!(matches!(error.kind, ErrorKind::Unsupported("9.6.4")), "{error:?}");
        assert!(error.message.contains("set_color_glyphs"), "{error}");
    }
    doc.set_color_glyphs(font, false).unwrap();
    assert!(doc.shape(font, "Y").unwrap().encoded().as_bytes().len() == 2);
}

#[test]
fn fonts_of_pictures() {
    for name in ["TelcharTestSbix.ttf", "TelcharTestStrikes.ttf"] {
        let (mut doc, font, mut page) = with(name);
        page.draw_text(&mut doc, font, 20.0, 50.0, 700.0, "A B").unwrap();
        let (content, text, fonts) = read(&finish(doc, page));
        assert_eq!((text.trim(), fonts.len()), ("A B", 1), "{content}");
        assert!(fonts[0].get_dictionary("Resources").unwrap().contains_key("XObject"));
    }
    // Without outlines, a letter without a picture cannot be shown, and those
    // with one only as a picture.
    let (mut doc, font, _) = with("TelcharTestStrikes.ttf");
    let error = doc.shape(font, "C").unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidContent, "{error}");
    let shaped = doc.shape(font, "A").unwrap();
    let name = telchar_syntax::Name::new(*b"F1").unwrap();
    let mut content = ContentBuilder::new();
    content.begin_text().font(&name, 20.0).show(&shaped).end_text();
    assert!(content.finish().unwrap_err().message.contains("draw_text"));
    doc.set_color_glyphs(font, false).unwrap();
    assert!(doc.shape(font, "A").is_err());
}

#[test]
fn vertical_text() {
    let (mut doc, font, mut page) = with("TelcharTestColor.ttf");
    page.draw_vertical_text(&mut doc, font, 20.0, 300.0, 700.0, "aBBa").unwrap();
    let bytes = finish(doc, page);
    let (content, text, _) = read(&bytes);
    assert_eq!(text.split_whitespace().collect::<String>(), "aBBa");
    // Half of the width to the left, the glyph, and back; then down.
    assert_eq!(content.matches("[450 <21> 450] TJ").count(), 2, "{content}");
    assert_eq!(content.matches("[<> 1000] TJ").count(), 2, "{content}");
    let doc = Document::open(&bytes).unwrap();
    let text = doc.page_text(&doc.pages().unwrap()[0]).unwrap();
    let places: Vec<f64> = text.glyphs.iter().map(|glyph| glyph.from.1).collect();
    assert_eq!(places.len(), 4);
    assert!((places[1] - places[2] - 20.0).abs() < 1e-6, "{places:?}");
}

#[test]
fn more_glyphs_than_codes() {
    // The same glyph with other texts has other codes: 223 in one font.
    let (mut doc, font, mut page) = with("TelcharTestColor.ttf");
    let modes: Vec<char> = (0..28).filter(|i| *i != 12).map(|i| char::from_u32(0xE000 + i).unwrap()).collect();
    let letters: Vec<char> = ('A'..='X').chain(modes).collect();
    for (i, base) in letters.iter().enumerate() {
        for (j, selector) in ['\u{FE00}', '\u{FE01}', '\u{FE02}', '\u{FE03}', '\u{FE04}'].iter().enumerate() {
            let (x, y) = (50.0 + 20.0 * (i % 20) as f64, 700.0 - 20.0 * (i / 20 * 5 + j) as f64);
            page.draw_text(&mut doc, font, 10.0, x, y, &format!("{base}{selector}")).unwrap();
        }
    }
    let (_, text, fonts) = read(&finish(doc, page));
    assert_eq!(fonts.len(), 2);
    assert_eq!(text.chars().filter(|c| letters.contains(c)).count(), letters.len() * 5);
}

#[test]
fn forms_words_from_right_to_left_and_unwritten_pages() -> Result<()> {
    let (mut doc, font, mut page) = with("TelcharTestColor.ttf");
    let mut form = FormBuilder::new(Rect::from_size(100.0, 20.0));
    form.draw_text(&mut doc, font, 12.0, 0.0, 4.0, "BC")?;
    let form = doc.add_form(form)?;
    let name = page.add_xobject(form);
    page.content().draw_xobject(&name);
    let shaping = Shaping { right_to_left: Some(true), ..Shaping::default() };
    let shaped = doc.shape_with(font, "aB C", &shaping)?;
    page.draw_shaped_text(&mut doc, font, 12.0, 50.0, 700.0, &shaped)?;
    let unwritten = doc.unwritten_page(&page)?;
    let text = unwritten.page_text(&unwritten.pages()?[0])?.text();
    let (_, written, fonts) = read(&finish(doc, page));
    assert_eq!(text, written);
    assert_eq!(text.chars().filter(char::is_ascii_alphabetic).count(), 5, "{text}");
    assert_eq!(fonts.len(), 1);
    Ok(())
}

#[test]
fn files_for_archives() {
    let date = PdfDate::utc(2026, 12, 20, 12, 0, 0).unwrap();
    let metadata =
        Metadata { title: Some("Faces".into()), created: Some(date), modified: Some(date), ..Metadata::default() };
    for level in [PdfaLevel::A3u, PdfaLevel::A4] {
        let mut doc = DocumentBuilder::pdf_a(level, &metadata, Some(&OutputIntent::srgb().unwrap())).unwrap();
        let font = doc.add_font(data("TelcharTestColor.ttf")).unwrap();
        let mut page = PageBuilder::new(Rect::a4());
        page.draw_text(&mut doc, font, 20.0, 50.0, 700.0, "ABCKPQ\u{E009}\u{E017}").unwrap();
        let bytes = finish(doc, page);
        assert_eq!(Document::open(&bytes).unwrap().check_pdfa(level), vec![], "{level:?}");
        if let Ok(folder) = std::env::var("PDFA_CASES") {
            std::fs::write(format!("{folder}/color-{level:?}.pdf"), &bytes).unwrap();
        }
    }
}

#[test]
fn the_same_input_gives_the_same_file() {
    let write = || {
        let (mut doc, font, mut page) = with("TelcharTestColor.ttf");
        page.draw_text(&mut doc, font, 20.0, 50.0, 700.0, "ABCDEFGHIJKLMN").unwrap();
        finish(doc, page)
    };
    assert_eq!(write(), write());
}

#[test]
fn glyphs_from_svg_images() {
    let (mut doc, font, mut page) = with("TelcharTestSvg.ttf");
    page.draw_text(&mut doc, font, 20.0, 50.0, 700.0, "aABCDEF\u{1F600}").unwrap();
    // An animation.
    let error = page.draw_text(&mut doc, font, 20.0, 50.0, 700.0, "G").unwrap_err();
    assert_eq!(error.kind, telchar_syntax::ErrorKind::Unsupported("SVG"));
    doc.set_compress(false);
    let bytes = finish(doc, page);
    let (_, text, fonts) = read(&bytes);
    assert_eq!(text.trim(), "aABCDEF\u{1F600}");
    let [type3] = &fonts[..] else { panic!("{fonts:?}") };
    assert_eq!(type3.get_dictionary("CharProcs").unwrap().len(), 7);
    let bytes = String::from_utf8_lossy(&bytes);
    // The colours of the palette: 0.1, 0.5 and 0.9, and a transparent one.
    let colors: Vec<_> = bytes.lines().filter(|line| line.ends_with(" rg")).collect();
    assert!(colors.iter().any(|c| c.starts_with("0.101961 0.501961")), "{colors:?}");
    assert!(bytes.contains("/ca 0.5"));
}

#[test]
fn shadows_of_glyphs_from_svg_images() {
    let (mut doc, font, _) = with("TelcharTestSvg.ttf");
    let text = doc.shape(font, "AF").unwrap();
    let mut what = telchar_document::Silhouette::new();
    what.text(&doc, font, 20.0, 0.0, 0.0, &text).unwrap();
    assert!(doc.add_shadow(&what, &telchar_document::Shadow::new((1.0, -1.0), 2.0)).unwrap().is_some());
}
