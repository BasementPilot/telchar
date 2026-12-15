//! Generates `examples/output/images.pdf`: every PNG fixture (all colour
//! types and bit depths, palettes, transparency, interlacing, ICC profiles),
//! JPEGs (grey, RGB, CMYK, progressive, with an ICC profile) and images with
//! stencil masks, drawn over a checkerboard so that soft masks and
//! colour keys are visible. `tools/verify_images.py` checks the rendered
//! pixels. Layout: tile i at column i % 4, row i / 4; each image pixel is 8x8 pt.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{DocumentBuilder, FillRule, ImageSource, PageBuilder, Rect, StencilMask};

pub const PNGS: [&str; 19] = [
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
    "rgb_icc",
    "palette_icc",
];

pub const JPEGS: [&str; 6] = ["gray.jpg", "rgb.jpg", "cmyk.jpg", "progressive.jpg", "icc.jpg", "plain_rgb.jpg"];

/// The lower left corner of tile `i`.
fn tile(i: usize) -> (f64, f64) {
    (20.0 + (i % 4) as f64 * 130.0, HEIGHT - 100.0 - (i / 4) as f64 * 100.0)
}

const HEIGHT: f64 = 720.0;

/// A disc, in another resolution than the image that it cuts.
fn disc() -> telchar::Result<StencilMask> {
    let inside = |x: i32, y: i32| (2 * x - 51).pow(2) + (2 * y - 35).pow(2) < 35 * 35;
    let alpha: Vec<u8> = (0..36).flat_map(|y| (0..52).map(move |x| if inside(x, y) { 255 } else { 0 })).collect();
    StencilMask::from_alpha(52, 36, &alpha, 128)
}

fn main() -> telchar::Result<()> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures");
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(format!("{root}/fonts/Inter-Regular.ttf"))?)?;
    let mut page = PageBuilder::new(Rect::from_size(4.0 * 130.0 + 20.0, HEIGHT));
    // Checkerboard background in 4 pt squares: grey 0.8 / 0.6.
    let c = page.content();
    c.fill_gray(0.8).rect(0.0, 0.0, 540.0, HEIGHT).fill(FillRule::NonZero).fill_gray(0.6);
    for y in 0..180 {
        for x in 0..135 {
            if (x + y) % 2 == 0 {
                c.rect(f64::from(x) * 4.0, f64::from(y) * 4.0, 4.0, 4.0);
            }
        }
    }
    c.fill(FillRule::NonZero).fill_gray(0.0);
    for (i, name) in PNGS.iter().enumerate() {
        let (x, y) = tile(i);
        let image = ImageSource::from_bytes(&std::fs::read(format!("{root}/images/{name}.png"))?)?;
        let id = doc.add_image(&image)?;
        page.draw_image(id, x, y, 13.0 * 8.0, 9.0 * 8.0);
        page.draw_text(&mut doc, inter, 8.0, x, y - 10.0, name)?;
    }
    for (k, name) in JPEGS.iter().enumerate() {
        let (x, y) = tile(PNGS.len() + k);
        let image = ImageSource::from_bytes(&std::fs::read(format!("{root}/images/{name}"))?)?;
        let id = doc.add_image(&image)?;
        page.draw_image(id, x, y, 40.0 * 2.5, 24.0 * 2.5);
        page.draw_text(&mut doc, inter, 8.0, x, y - 10.0, name)?;
    }
    // Stencil masks in the current colour: black samples of an image, and
    // everything around a disc. Then an image cut out by the disc.
    let ImageSource::Raw(black) = ImageSource::from_bytes(&std::fs::read(format!("{root}/images/gray1.png"))?)? else {
        unreachable!("PNG files are decoded")
    };
    let black = doc.add_stencil_mask(&StencilMask::from_image(&black)?)?;
    let around = doc.add_stencil_mask(&StencilMask { painted: false, ..disc()? })?;
    let disc = doc.add_stencil_mask(&disc()?)?;
    let image = ImageSource::from_bytes(&std::fs::read(format!("{root}/images/rgb8.png"))?)?;
    let cut = doc.add_masked_image(&image, None, disc)?;
    for (k, (id, name)) in
        [(black, "stencil mask"), (around, "inverse stencil mask"), (cut, "explicit mask")].into_iter().enumerate()
    {
        let (x, y) = tile(PNGS.len() + JPEGS.len() + k);
        page.content().fill_rgb(0.0, 0.0, 1.0);
        page.draw_image(id, x, y, 13.0 * 8.0, 9.0 * 8.0);
        page.content().fill_gray(0.0);
        page.draw_text(&mut doc, inter, 8.0, x, y - 10.0, name)?;
    }
    doc.add_page(page)?;
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/images.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
