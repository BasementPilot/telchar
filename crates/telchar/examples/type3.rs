//! Generates `examples/output/type3.pdf`: the Type 3 font of the standard's
//! example, a bitmap font, pictograms with their own colours, an image and
//! text of another font, and a slanted font.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    DocumentBuilder, FillRule, ImageSource, InlineImage, Matrix, PageBuilder, Rect, ResourceKind, StencilMask,
    Type3Font, Type3Glyph,
};

/// Letters of 5 x 7 pixels, one byte for each row.
const LETTERS: [(char, [u8; 7]); 8] = [
    ('T', [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04]),
    ('E', [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F]),
    ('L', [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F]),
    ('C', [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E]),
    ('H', [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11]),
    ('A', [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11]),
    ('R', [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11]),
    ('Ü', [0x0A, 0x00, 0x11, 0x11, 0x11, 0x11, 0x0E]),
];

/// The example in 9.6.4: the square has the colours of the text, the
/// triangle its own.
fn shapes() -> telchar::Result<Type3Font> {
    let mut font = Type3Font::new("Shapes", 1000.0);
    let mut square = Type3Glyph::uncolored(1000.0, Rect::new(-36.0, -36.0, 786.0, 786.0));
    square.content().line_width(72.0).rect(0.0, 0.0, 750.0, 750.0).fill_stroke(FillRule::NonZero);
    font.add_glyph('a', square)?;
    // The sharp corners of the line reach beyond the path.
    let mut triangle = Type3Glyph::colored(1000.0, Rect::new(-60.0, -36.0, 810.0, 832.0));
    triangle.content().line_width(72.0).fill_rgb(0.2, 0.6, 0.8).stroke_rgb(0.1, 0.3, 0.4);
    triangle.content().move_to(0.0, 0.0).line_to(375.0, 750.0).line_to(750.0, 0.0);
    triangle.content().close_fill_stroke(FillRule::NonZero);
    font.add_glyph('b', triangle)?;
    Ok(font)
}

/// A font from bitmaps: one unit of glyph space is a pixel.
fn pixels(slanted: bool) -> telchar::Result<Type3Font> {
    let mut font = Type3Font::new(if slanted { "Pixels-Oblique" } else { "Pixels" }, 8.0);
    if slanted {
        font.set_matrix(Matrix { a: 0.125, b: 0.0, c: 0.04, d: 0.125, e: 0.0, f: 0.0 });
        font.set_italic_angle(-17.7);
    }
    for (letter, rows) in LETTERS {
        let mut glyph = Type3Glyph::uncolored(6.0, Rect::from_size(5.0, 7.0));
        let mask = StencilMask::new(5, 7, rows.iter().map(|row| row << 3).collect(), true)?;
        glyph.content().draw_inline_image(&InlineImage::stencil(&mask)?, 0.0, 0.0, 5.0, 7.0);
        font.add_glyph(letter, glyph)?;
    }
    font.add_glyph(' ', Type3Glyph::space(4.0))?;
    Ok(font)
}

fn main() -> telchar::Result<()> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(format!("{root}tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let shapes = doc.add_type3_font(shapes()?)?;
    let bitmap = doc.add_type3_font(pixels(false)?)?;
    let oblique = doc.add_type3_font(pixels(true)?)?;

    // Pictograms: a key with a label in another font, and a photo.
    let mut signs = Type3Font::new("Signs", 1000.0);
    let label = signs.resources().add(ResourceKind::Font, doc.font_object(inter)?);
    let mut key = Type3Glyph::colored(1100.0, Rect::new(0.0, 0.0, 1000.0, 1000.0));
    key.content().fill_rgb(0.15, 0.2, 0.3).rect(0.0, 0.0, 1000.0, 1000.0).fill(FillRule::NonZero);
    let text = doc.shape(inter, "Esc")?;
    let x = 500.0 - text.width(440.0) / 2.0;
    key.content().fill_gray(1.0).begin_text().font(&label, 440.0).move_text(x, 340.0).show(&text).end_text();
    signs.add_glyph('⎋', key)?;
    let photo = ImageSource::from_bytes(&std::fs::read(format!("{root}tests/fixtures/images/rgb8.png"))?)?;
    let photo = signs.resources().add(ResourceKind::XObject, doc.add_image(&photo)?);
    let mut picture = Type3Glyph::colored(1100.0, Rect::new(0.0, 0.0, 1000.0, 1000.0));
    picture.content().draw_image(&photo, 0.0, 0.0, 1000.0, 1000.0);
    signs.add_glyph('🖼', picture)?;
    let signs = doc.add_type3_font(signs)?;

    let mut page = PageBuilder::new(Rect::a5().landscape());
    page.draw_text(&mut doc, inter, 20.0, 40.0, 370.0, "Type 3 fonts")?;
    let name = page.add_font(doc.font_object(shapes)?);
    let pair = doc.shape(shapes, "ab")?;
    page.content().save().begin_text().font(&name, 40.0).move_text(40.0, 300.0);
    for (fill, stroke) in
        [([0.2, 0.8, 0.0], [0.1, 0.4, 0.0]), ([0.8, 0.2, 0.0], [0.4, 0.1, 0.0]), ([0.8, 0.8, 0.2], [0.4, 0.4, 0.1])]
    {
        page.content().fill_rgb(fill[0], fill[1], fill[2]).stroke_rgb(stroke[0], stroke[1], stroke[2]).show(&pair);
    }
    page.content().end_text().restore();

    page.draw_text(&mut doc, bitmap, 48.0, 40.0, 225.0, "TELCHAR")?;
    page.content().save().fill_rgb(0.75, 0.1, 0.1);
    page.draw_text(&mut doc, bitmap, 16.0, 40.0, 190.0, "HÜTTE ACHT")?;
    // Word spacing works, because the space has the code 32.
    page.content().word_spacing(40.0);
    page.draw_text(&mut doc, oblique, 16.0, 240.0, 190.0, "HÜTTE ACHT")?;
    page.content().restore();

    page.draw_text(&mut doc, signs, 60.0, 40.0, 95.0, "⎋🖼⎋")?;
    page.draw_text(
        &mut doc,
        inter,
        12.0,
        40.0,
        50.0,
        "Glyphs with the colours of the text, with their own, with images and text.",
    )?;
    doc.add_page(page)?;

    let bytes = doc.finish()?;
    let out = std::path::Path::new(root).join("examples/output/type3.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
