//! Writes each line of a text on a page of its own, for comparing the places
//! of glyphs with other shaping engines: `font.ttf text.txt out.pdf`. Lines
//! that cannot be shaped are empty pages.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_document::{Document, DocumentBuilder, PageBuilder, Rect};
use telchar_fonts::Shaping;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(std::fs::read(&args[1]).unwrap()).unwrap();
    for line in std::fs::read_to_string(&args[2]).unwrap().lines() {
        let mut page = PageBuilder::new(Rect::new(0.0, 0.0, 9000.0, 900.0));
        if let Ok(text) = doc.shape_with(font, line, &Shaping::default()) {
            page.draw_shaped_text(&mut doc, font, 100.0, 1000.0, 400.0, &text).unwrap();
        }
        doc.add_page(page).unwrap();
    }
    let bytes = doc.finish().unwrap();
    std::fs::write(&args[3], &bytes).unwrap();
    // What Telchar reads itself.
    let doc = Document::open(&bytes).unwrap();
    for page in doc.pages().unwrap() {
        println!("{}", doc.page_text(&page).unwrap().text().trim_end().replace('\n', "|"));
    }
}
