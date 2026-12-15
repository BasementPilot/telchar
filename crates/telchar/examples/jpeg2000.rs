//! Generates `examples/output/jpeg2000.pdf`: JPEG 2000 files as they are, with
//! the colour spaces and the opacity in the files, with a colour space of the
//! document, and after a redaction. A stencil mask is not among them, as few
//! readers can paint one with JPEG 2000 data.
//! `tools/verify_jpeg2000.py` checks the rendered pixels.
//!
//! Image `i` is in column `i % 4` and row `i / 4`; a pixel is 2 points.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Annotation, Document, DocumentBuilder, FillRule, ImageSource, PageBuilder, Rect, RedactionOptions, color,
};

const HEIGHT: f64 = 400.0;
const SIZE: (f64, f64) = (122.0, 94.0);

fn place(i: usize) -> (f64, f64) {
    (20.0 + (i % 4) as f64 * 140.0, HEIGHT - 40.0 - (i / 4) as f64 * 120.0 - SIZE.1)
}

fn file(name: &str) -> telchar::Result<ImageSource> {
    let path = format!("{}/../../tests/fixtures/jpx/{name}.jp2", env!("CARGO_MANIFEST_DIR"));
    ImageSource::from_bytes(&std::fs::read(path)?)
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let inter = doc.add_font(std::fs::read(font)?)?;
    let mut page = PageBuilder::new(Rect::from_size(580.0, HEIGHT));
    page.draw_text(&mut doc, inter, 8.0, 20.0, HEIGHT - 16.0, "JPEG 2000 images")?;

    // Gray values from dark blue to yellow.
    let ramp = color::ColorSpace::Indexed {
        base: Box::new(color::ColorSpace::DeviceRgb),
        lookup: (0..=255u8).flat_map(|v| [v, v, 128 - v / 2]).collect(),
    };
    let images = [
        ("Lossless", doc.add_image(&file("openjpeg-lossless")?)?),
        ("Lossy", doc.add_image(&file("openjpeg-lossy")?)?),
        ("Gray", doc.add_image(&file("region")?)?),
        ("sYCC, fewer chroma samples", doc.add_image(&file("sycc")?)?),
        ("CMYK", doc.add_image(&file("cmyk")?)?),
        ("Opacity", doc.add_image(&file("opacity")?)?),
        ("Premultiplied opacity", doc.add_image(&file("premultiplied")?)?),
        ("Palette of the document", doc.add_image_in(&file("region")?, &ramp)?),
        ("Redacted", doc.add_image(&file("changes")?)?),
        ("Redacted, premultiplied", doc.add_image(&file("premultiplied")?)?),
    ];
    for (i, (label, id)) in images.into_iter().enumerate() {
        let (x, y) = place(i);
        page.draw_text(&mut doc, inter, 7.0, x, y + SIZE.1 + 4.0, label)?;
        page.content().fill_rgb(0.8, 0.9, 1.0).rect(x, y, SIZE.0, SIZE.1).fill(FillRule::NonZero);
        page.draw_image(id, x, y, SIZE.0, SIZE.1);
        page.content().fill_gray(0.0);
        if i > 7 {
            // Columns 10 to 29, rows 10 to 29.
            let mark = Rect::new(x + 20.0, y + SIZE.1 - 60.0, x + 60.0, y + SIZE.1 - 20.0);
            page.add_annotation(&mut doc, Annotation::redaction([mark]))?;
        }
    }
    doc.add_page(page)?;
    let marked = doc.finish()?;
    let result = Document::open(&marked)?.apply_redactions(&RedactionOptions::new())?;
    let out = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/jpeg2000.pdf");
    std::fs::write(out, result.pdf)?;
    println!("wrote {out}");
    Ok(())
}
