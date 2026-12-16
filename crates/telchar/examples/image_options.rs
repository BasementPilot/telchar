//! Generates `examples/output/image-options.pdf`: images with `Decode`,
//! `Interpolate`, `Intent`, matte colours, soft masks for JPEG files and other versions for
//! printing; PNG files that state their colours without an ICC profile; and
//! inline images in a pattern and in a glyph.
//! `tools/verify_image_options.py` checks the rendered pixels.
//!
//! Tile `i` is at column `i % 4` and row `i / 4`; a sample is 8 x 8 points.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    AlternateImage, DocumentBuilder, FillRule, ImageOptions, ImageSource, InlineImage, PageBuilder, Rect,
    RenderingIntent, ResourceKind, TilingPattern, TransparencyGroup, Type3Font, Type3Glyph,
};
use telchar::images::{ColorSpace, Image};

const HEIGHT: f64 = 420.0;

fn tile(i: usize) -> (f64, f64) {
    (20.0 + (i % 4) as f64 * 130.0, HEIGHT - 100.0 - (i / 4) as f64 * 100.0)
}

fn fixture(name: &str) -> telchar::Result<ImageSource> {
    let path = format!("{}/../../tests/fixtures/images/{name}", env!("CARGO_MANIFEST_DIR"));
    ImageSource::from_bytes(&std::fs::read(path)?)
}

/// The samples of an image mixed with gray according to their opacity, as
/// some programs store them.
fn mixed(image: &ImageSource, matte: f64) -> ImageSource {
    let ImageSource::Raw(image) = image else { unreachable!("PNG files are decoded") };
    let mut image = image.clone();
    let alpha = image.alpha.as_ref().unwrap();
    for (color, alpha) in image.data.as_chunks_mut::<3>().0.iter_mut().zip(alpha) {
        for c in color {
            *c = (matte * 255.0 + f64::from(*alpha) / 255.0 * (f64::from(*c) - matte * 255.0)).round() as u8;
        }
    }
    ImageSource::Raw(image)
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let inter = doc.add_font(std::fs::read(font)?)?;
    let mut page = PageBuilder::new(Rect::from_size(540.0, HEIGHT));
    // The images are blended in the colour space of the screen.
    page.set_group(TransparencyGroup::isolated(telchar::document::ColorSpace::DeviceRgb));
    page.content().fill_gray(0.7).rect(0.0, 0.0, 540.0, HEIGHT).fill(FillRule::NonZero).fill_gray(0.0);

    let default = ImageOptions::default;
    // Two samples, enlarged with and without smooth transitions.
    let small = ImageSource::Raw(Image::new(2, 1, ColorSpace::Gray, 8, vec![0, 255])?);
    // The opacity of the JPEG file grows from left to right.
    let opacity = Image::new(40, 1, ColorSpace::Gray, 8, (0..40).map(|x| (x * 255 / 39) as u8).collect())?;
    let fine = doc.add_image(&fixture("rgb16.png")?)?;
    let images = [
        ("Decode: negative", fixture("gray8.png")?, ImageOptions { decode: Some(vec![1.0, 0.0]), ..default() }),
        ("Decode: indices", fixture("palette2.png")?, ImageOptions { decode: Some(vec![3.0, 0.0]), ..default() }),
        ("large samples", small.clone(), default()),
        ("Interpolate", small, ImageOptions { interpolate: true, ..default() }),
        ("Matte: black", mixed(&fixture("rgba8.png")?, 0.0), ImageOptions { matte: Some(vec![0.0; 3]), ..default() }),
        ("Matte: gray", mixed(&fixture("rgba8.png")?, 0.6), ImageOptions { matte: Some(vec![0.6; 3]), ..default() }),
        ("JPEG with soft mask", fixture("rgb.jpg")?, ImageOptions { soft_mask: Some(opacity), ..default() }),
        (
            "version for printing",
            fixture("gray4.png")?,
            ImageOptions {
                alternates: vec![AlternateImage::for_printing(fine)],
                intent: Some(RenderingIntent::Perceptual),
                ..default()
            },
        ),
        ("PNG: sRGB", fixture("color_srgb.png")?, default()),
        ("PNG: linear, BGR", fixture("color_linear.png")?, default()),
        ("PNG: Display P3", fixture("color_p3.png")?, default()),
        ("PNG: linear gray", fixture("gray_linear.png")?, default()),
    ];
    for (i, (name, image, options)) in images.iter().enumerate() {
        let (x, y) = tile(i);
        let id = doc.add_image_with(image, options)?;
        page.draw_image(id, x, y, 104.0, 72.0);
        page.draw_text(&mut doc, inter, 8.0, x, y - 10.0, name)?;
    }

    // An inline image as the cell of a pattern, and in a glyph.
    let cell = InlineImage::new(&ImageSource::Raw(Image::new(
        2,
        2,
        ColorSpace::Rgb,
        8,
        vec![255, 0, 0, 0, 0, 255, 0, 128, 0, 255, 255, 0],
    )?))?;
    let mut pattern = TilingPattern::colored(Rect::from_size(16.0, 16.0), 16.0, 16.0);
    pattern.content().draw_inline_image(&cell, 0.0, 0.0, 16.0, 16.0);
    let pattern = doc.add_tiling_pattern(pattern)?;
    let pattern = page.resources().add(ResourceKind::Pattern, pattern);
    let (x, y) = tile(12);
    page.content().save().fill_pattern(&pattern).rect(x, y, 104.0, 72.0).fill(FillRule::NonZero).restore();
    page.draw_text(&mut doc, inter, 8.0, x, y - 10.0, "inline image in a pattern")?;

    let mut signs = Type3Font::new("Signs", 2.0);
    let mut glyph = Type3Glyph::colored(2.0, Rect::from_size(2.0, 2.0));
    glyph.content().draw_inline_image(&cell.with_decode(&[1.0, 0.0, 1.0, 0.0, 1.0, 0.0])?, 0.0, 0.0, 2.0, 2.0);
    signs.add_glyph('#', glyph)?;
    let signs = doc.add_type3_font(signs)?;
    let (x, y) = tile(13);
    page.draw_text(&mut doc, signs, 48.0, x, y, "##")?;
    page.draw_text(&mut doc, inter, 8.0, x, y - 10.0, "negative inline image in a glyph")?;

    doc.add_page(page)?;
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/image-options.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
