//! Generates `examples/output/scans.pdf`: black-and-white images as JBIG2
//! (two pages with common symbols, a halftone) and facsimile data (Group 4,
//! Group 3), as they are, with other colours, as stencil masks and inline.
//! `tools/verify_scans.py` checks the rendered pixels.
//!
//! Image `i` is in column `i % 2` and row `i / 2`; a pixel is 0.75 points.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    CcittParams, DocumentBuilder, FillRule, ImageSource, InlineImage, Jbig2Image, PageBuilder, Rect, color,
};
use telchar::filters::{DecodeLimits, decode_jbig2, encode_ccitt};
use telchar::images::{ColorSpace, Image};

const HEIGHT: f64 = 440.0;

fn place(i: usize, (width, height): (u32, u32)) -> (f64, f64, f64, f64) {
    let (width, height) = (f64::from(width) * 0.75, f64::from(height) * 0.75);
    (20.0 + (i % 2) as f64 * 290.0, HEIGHT - 40.0 - (i / 2) as f64 * 100.0 - height, width, height)
}

fn jbig2(name: &str, page: u32) -> telchar::Result<Jbig2Image> {
    let path = format!("{}/../../tests/fixtures/jbig2/{name}", env!("CARGO_MANIFEST_DIR"));
    Jbig2Image::from_file(&std::fs::read(path)?, page)
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let inter = doc.add_font(std::fs::read(font)?)?;
    let mut page = PageBuilder::new(Rect::from_size(600.0, HEIGHT));

    let first = jbig2("pages.jb2", 1)?;
    let second = jbig2("pages.jb2", 2)?;
    // The decoded pixels, to code them in other ways.
    let pixels = decode_jbig2(&first.data, first.globals.as_deref(), DecodeLimits::default().max_output)?;
    let gray = Image::new(first.width, first.height, ColorSpace::Gray, 1, pixels)?;
    let group4 = ImageSource::to_fax(&gray)?;
    let params = CcittParams { k: 4, end_of_line: true, columns: gray.width, ..CcittParams::default() };
    let group3 = ImageSource::fax(encode_ccitt(&gray.data, &params)?, params)?;
    let (first, second) = (ImageSource::jbig2(first)?, ImageSource::jbig2(second)?);
    let halftone = ImageSource::jbig2(jbig2("waves.jb2", 1)?)?;

    let colors = color::ColorSpace::Indexed {
        base: Box::new(color::ColorSpace::DeviceRgb),
        lookup: vec![0, 0, 160, 255, 240, 190],
    };
    let images = [
        ("JBIG2, page 1", &first, doc.add_image(&first)?),
        ("JBIG2, page 2", &second, doc.add_image(&second)?),
        ("Group 4", &group4, doc.add_image(&group4)?),
        ("Group 3, two-dimensional", &group3, doc.add_image(&group3)?),
        ("JBIG2 in two colours", &second, doc.add_image_in(&second, &colors)?),
        ("JBIG2 as a stencil mask", &first, doc.add_stencil_image(&first, false)?),
        ("JBIG2 halftone", &halftone, doc.add_image(&halftone)?),
    ];
    page.draw_text(&mut doc, inter, 8.0, 20.0, HEIGHT - 16.0, "Black-and-white images")?;
    for (i, (label, source, id)) in images.into_iter().enumerate() {
        let (x, y, width, height) = place(i, source.size());
        page.draw_text(&mut doc, inter, 7.0, x, y + height + 4.0, label)?;
        if i == 5 {
            page.content().fill_rgb(0.85, 0.95, 0.85).rect(x, y, width, height).fill(FillRule::NonZero);
            page.content().fill_rgb(0.7, 0.0, 0.0);
        }
        page.draw_image(id, x, y, width, height);
        page.content().fill_gray(0.0);
    }
    // Facsimile data can also be in the content stream.
    let (x, y, width, height) = place(7, group4.size());
    page.draw_text(&mut doc, inter, 7.0, x, y + height + 4.0, "Group 4 as an inline image")?;
    page.content().draw_inline_image(&InlineImage::new(&group4)?, x, y, width, height);

    doc.add_page(page)?;
    let out = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/scans.pdf");
    std::fs::write(out, doc.finish()?)?;
    println!("wrote {out}");
    Ok(())
}
