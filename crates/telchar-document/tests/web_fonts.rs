#![allow(clippy::unwrap_used, missing_docs)]
//! Web fonts are unpacked before they are embedded (ADR 0054).

use telchar_document::{Document, DocumentBuilder, PageBuilder, Rect};

fn pdf_with(font: &str) -> Vec<u8> {
    let path = format!("{}/../../tests/fixtures/fonts/{font}", env!("CARGO_MANIFEST_DIR"));
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(std::fs::read(path).unwrap()).unwrap();
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_text(&mut doc, font, 20.0, 50.0, 700.0, "fab cage").unwrap();
    doc.add_page(page).unwrap();
    doc.finish().unwrap()
}

#[test]
fn files_are_the_same_as_with_the_original_font() {
    let original = pdf_with("TelcharTestWeb.ttf");
    for name in ["TelcharTestWeb.woff", "TelcharTestWeb.woff2"] {
        let bytes = pdf_with(name);
        let doc = Document::open(&bytes).unwrap();
        assert_eq!(doc.check(), vec![]);
        assert_eq!(doc.page_text(&doc.pages().unwrap()[0]).unwrap().text().trim(), "fab cage");
        assert_eq!(bytes.len(), original.len(), "{name}");
    }
}

#[test]
fn a_damaged_web_font_is_an_error() {
    assert!(DocumentBuilder::new().add_font(b"wOF2 and nothing else".to_vec()).is_err());
    assert!(DocumentBuilder::new().add_font(b"wOFF".to_vec()).is_err());
}
