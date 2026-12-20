//! Writes a page with the glyphs of some characters, for
//! `tools/verify_color_glyphs.py`.
//!
//! `color_glyphs <font> <output.pdf> <weight> <text>...`: each text is in a cell
//! of 60 points, ten in a row, with a size of 50 points; a weight of 0 is that of
//! the font.

use std::error::Error;
use telchar_document::{DocumentBuilder, PageBuilder, Rect};
use telchar_fonts::Font;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().collect();
    let [_, file, output, weight, texts @ ..] = args.as_slice() else {
        return Err("usage: color_glyphs <font> <output.pdf> <weight> <text>...".into());
    };
    let data = std::fs::read(file)?;
    let weight: f64 = weight.parse()?;
    let font = Font::parse(data)?;
    let font = if weight > 0.0 { font.instance(&[(*b"wght", weight)])? } else { font };
    let mut doc = DocumentBuilder::new();
    let font = doc.add_parsed_font(font)?;
    let rows = texts.len().div_ceil(10);
    let height = 60.0 * rows as f64;
    let mut page = PageBuilder::new(Rect::from_size(620.0, height));
    page.content().fill_rgb(0.0, 0.2, 0.8);
    for (i, text) in texts.iter().enumerate() {
        let (x, y) = ((i % 10) as f64 * 60.0 + 5.0, height - (i / 10) as f64 * 60.0 - 50.0);
        page.draw_text(&mut doc, font, 50.0, x, y, text)?;
    }
    doc.add_page(page)?;
    std::fs::write(output, doc.finish()?)?;
    Ok(())
}
