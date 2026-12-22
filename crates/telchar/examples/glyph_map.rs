//! Prints which part of a text each glyph of a line belongs to, from left to
//! right, and the text that is read again from a PDF file with it:
//! `glyph_map [<font.ttf> <text>...]`. `docs/glyph-map.md` explains the
//! output.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{Document, DocumentBuilder, PageBuilder, Rect};
use telchar::fonts::{Font, Shaping};

fn main() -> telchar::Result<()> {
    let mut args = std::env::args().skip(1);
    let font = args.next().unwrap_or_else(|| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/TelcharTestMarks.ttf").to_owned()
    });
    let mut texts: Vec<String> = args.collect();
    if texts.is_empty() {
        texts.push("\u{5E9}\u{5B8}\u{5C1}\u{5E9}".to_owned());
    }
    let data = std::fs::read(font)?;
    let font = Font::parse(data.clone())?;
    let code_points =
        |text: &str| text.chars().map(|c| format!("U+{:04X}", u32::from(c))).collect::<Vec<_>>().join(" ");

    let mut doc = DocumentBuilder::new();
    let id = doc.add_font(data)?;
    for text in &texts {
        println!("{text}: {}", code_points(text));
        println!("{:>6} {:>6} {:>6} {:>8}  characters", "glyph", "x", "y", "bytes");
        for g in font.shape(text, &Shaping::default())?.left_to_right() {
            let bytes = format!("{}..{}", g.text.start, g.text.end);
            println!("{:>6} {:>6} {:>6} {bytes:>8}  {}", g.glyph, g.x, g.y, code_points(g.characters));
        }
        let shaped = doc.shape_with(id, text, &Shaping::default())?;
        let mut page = PageBuilder::new(Rect::a4());
        page.draw_shaped_text(&mut doc, id, 24.0, 72.0, 700.0, &shaped)?;
        doc.add_page(page)?;
    }
    let bytes = doc.finish()?;
    let doc = Document::open(&bytes)?;
    for (number, page) in (1..).zip(&doc.pages()?) {
        let read = doc.page_text(page)?.text();
        println!("read from page {number}: {}", code_points(read.trim_end()));
    }
    Ok(())
}
