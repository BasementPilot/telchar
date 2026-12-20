//! Generates `examples/output/fonts.pdf`: subsets of OpenType fonts with CFF
//! outlines, name-keyed and CID-keyed, and vertical writing. The fonts are
//! generated for Telchar and have simple shapes only.
//!
//! `cargo run -p telchar --example fonts -- <font> <text> <out.pdf>` shows
//! the text in another font, horizontally and vertically.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{DocumentBuilder, FontId, PageBuilder, Rect};
use telchar::fonts::Font;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Text with lines that show where characters start and end.
fn sample(page: &mut PageBuilder, doc: &mut DocumentBuilder, font: FontId, text: &str) -> telchar::Result<()> {
    let size = 40.0;
    let (x, y) = (100.0, 330.0);
    page.content().stroke_rgb(0.9, 0.4, 0.4).line_width(0.5);
    let mut width = 0.0;
    for c in text.chars() {
        page.content().move_to(x + width, y - 10.0).line_to(x + width, y + size).stroke();
        width += doc.measure(font, &c.to_string(), size)?;
    }
    page.content().move_to(x, y).line_to(x + width, y).stroke();
    page.draw_text(doc, font, size, x, y, text)?;

    // The column starts at its top, and its middle is at x.
    let (x, y) = (50.0, 380.0);
    let mut height = 0.0;
    for c in text.chars() {
        page.content().move_to(x - size / 2.0, y - height).line_to(x + size / 2.0, y - height).stroke();
        height += doc.measure_vertical(font, &c.to_string(), size)?;
    }
    page.content().move_to(x, y).line_to(x, y - height).stroke();
    page.draw_vertical_text(doc, font, size, x, y, text)?;
    Ok(())
}

fn main() -> telchar::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut doc = DocumentBuilder::new();
    // Every character is where its width alone puts it.
    doc.set_kerning(false);
    if let [font, text, out] = args.as_slice() {
        let data = std::fs::read(font)?;
        let font = if Font::is_collection(&data) { Font::from_collection(data, 0)? } else { Font::parse(data)? };
        let font = doc.add_parsed_font(font)?;
        let mut page = PageBuilder::new(Rect::from_size(420.0, 400.0));
        sample(&mut page, &mut doc, font, text)?;
        doc.add_page(page)?;
        std::fs::write(out, doc.finish()?)?;
        return Ok(());
    }

    let mut add = |name: &str| doc.add_font(std::fs::read(format!("{ROOT}/tests/fixtures/fonts/{name}"))?);
    let inter = add("Inter-Regular.ttf")?;
    let named = add("TelcharTestCFF.otf")?;
    let cid = add("TelcharTestCID.otf")?;
    let mut page = PageBuilder::new(Rect::from_size(420.0, 400.0));
    // U+3002 and U+30FC have other forms in vertical text.
    sample(&mut page, &mut doc, cid, "口一。ー丨I")?;
    page.draw_text(&mut doc, named, 40.0, 100.0, 240.0, "ABO. Á´Α")?;
    for (y, text) in [
        (285.0, "CID-keyed CFF, horizontally and, on the left, vertically"),
        (220.0, "Name-keyed CFF, with an accented character made of two glyphs"),
        (190.0, "TrueType, on the right vertically without vertical metrics:"),
    ] {
        page.draw_text(&mut doc, inter, 9.0, 100.0, y, text)?;
    }
    page.draw_vertical_text(&mut doc, inter, 20.0, 380.0, 195.0, "Inter")?;
    doc.add_page(page)?;
    let out = format!("{ROOT}/examples/output/fonts.pdf");
    std::fs::write(&out, doc.finish()?)?;
    println!("wrote {out}");
    Ok(())
}
