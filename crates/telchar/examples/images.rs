//! Generates `examples/output/images.pdf`: every PNG fixture (all colour
//! types and bit depths, palettes, transparency, interlacing) and baseline
//! JPEGs (grey, RGB, CMYK), drawn over a checkerboard so that soft masks and
//! colour keys are visible. `tools/verify_images.py` checks the rendered
//! pixels. Layout: tile i at column i % 4, row i / 4; each image pixel is 8x8 pt.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{DocumentBuilder, FillRule, ImageSource, PageBuilder, Rect};

pub const PNGS: [&str; 17] = [
    "gray1",
    "gray2",
    "gray4",
    "gray8",
    "gray16",
    "rgb8",
    "rgb16",
    "rgba8",
    "rgba16",
    "graya8",
    "graya16",
    "palette2",
    "palette8",
    "palette_trns",
    "rgb_trns",
    "rgba8_interlaced",
    "gray1_interlaced",
];

fn main() -> telchar::Result<()> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures");
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(format!("{root}/fonts/Inter-Regular.ttf"))?)?;
    let mut page = PageBuilder::new(Rect::from_size(4.0 * 130.0 + 20.0, 6.0 * 100.0 + 20.0));
    // Checkerboard background in 4 pt squares: grey 0.8 / 0.6.
    let c = page.content();
    c.fill_gray(0.8).rect(0.0, 0.0, 540.0, 620.0).fill(FillRule::NonZero).fill_gray(0.6);
    for y in 0..155 {
        for x in 0..135 {
            if (x + y) % 2 == 0 {
                c.rect(f64::from(x) * 4.0, f64::from(y) * 4.0, 4.0, 4.0);
            }
        }
    }
    c.fill(FillRule::NonZero).fill_gray(0.0);
    for (i, name) in PNGS.iter().enumerate() {
        let (col, row) = ((i % 4) as f64, (i / 4) as f64);
        let (x, y) = (20.0 + col * 130.0, 620.0 - 100.0 - row * 100.0);
        let image = ImageSource::from_bytes(&std::fs::read(format!("{root}/images/{name}.png"))?)?;
        let id = doc.add_image(&image)?;
        page.draw_image(id, x, y, 13.0 * 8.0, 9.0 * 8.0);
        page.draw_text(&mut doc, inter, 8.0, x, y - 10.0, name)?;
    }
    for (k, name) in ["gray.jpg", "rgb.jpg", "cmyk.jpg"].iter().enumerate() {
        let i = PNGS.len() + k;
        let (col, row) = ((i % 4) as f64, (i / 4) as f64);
        let (x, y) = (20.0 + col * 130.0, 620.0 - 100.0 - row * 100.0);
        let image = ImageSource::from_bytes(&std::fs::read(format!("{root}/images/{name}"))?)?;
        let id = doc.add_image(&image)?;
        page.draw_image(id, x, y, 40.0 * 2.5, 24.0 * 2.5);
        page.draw_text(&mut doc, inter, 8.0, x, y - 10.0, name)?;
    }
    doc.add_page(page)?;
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/images.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
