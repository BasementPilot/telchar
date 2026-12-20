//! Generates `examples/output/shadows.pdf`: soft shadows and glows of text,
//! shapes and pictures, shadows inside of shapes, and pictures with soft
//! edges and out of focus.
//!
//! `tools/verify_shadows.py` checks the rendered pixels.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    CurvedPath, DeviceColor, DocumentBuilder, FillRule, ImageSource, PageBuilder, Rect, Shadow, Silhouette,
};
use telchar::images::{ColorSpace, Image};

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

/// A ring on a transparent background.
fn ring() -> telchar::Result<ImageSource> {
    let (mut colors, mut alpha) = (Vec::new(), Vec::new());
    for (x, y) in (0..100).flat_map(|y| (0..100).map(move |x| (x, y))) {
        let distance = (f64::from(x) - 49.5).hypot(f64::from(y) - 49.5);
        colors.extend([230, 60 + x as u8, 40]);
        alpha.push((((14.0 - (distance - 34.0).abs()).clamp(0.0, 1.0)) * 255.0) as u8);
    }
    Ok(ImageSource::Raw(Image::new(100, 100, ColorSpace::Rgb, 8, colors)?.with_alpha8(alpha)?))
}

/// Coloured squares.
fn squares() -> telchar::Result<ImageSource> {
    let color = |(x, y): (u8, u8)| [x / 20 * 51, y / 20 * 51, if (x / 20 + y / 20) % 2 == 0 { 40 } else { 220 }];
    let data = (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).flat_map(color).collect();
    Ok(ImageSource::Raw(Image::new(100, 100, ColorSpace::Rgb, 8, data)?))
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(FONT)?;
    let mut page = PageBuilder::new(Rect::from_size(400.0, 500.0));
    page.content().fill_rgb(0.93, 0.95, 0.98).rect(0.0, 0.0, 400.0, 500.0).fill(FillRule::NonZero);

    // Text with a shadow to the lower right. It stays text.
    let title = doc.shape(font, "Soft shadows")?;
    let mut what = Silhouette::new();
    what.text(&doc, font, 48.0, 30.0, 440.0, &title)?;
    let shadow = doc.add_shadow(&what, &Shadow::new((3.0, -3.0), 5.0))?;
    page.draw_soft_image(shadow.as_ref());
    page.content().fill_rgb(0.1, 0.25, 0.5);
    page.draw_shaped_text(&mut doc, font, 48.0, 30.0, 440.0, &title)?;

    // A card, as in many user interfaces.
    let card = Rect::new(30.0, 320.0, 180.0, 400.0);
    let shadow = Shadow::new((0.0, -4.0), 12.0).with_opacity(0.4);
    let shadow = doc.add_shadow(Silhouette::new().rectangle(card), &shadow)?;
    page.draw_soft_image(shadow.as_ref());
    page.content().fill_gray(1.0).rectangle(card).fill(FillRule::NonZero);

    // A glow around a line and a disc.
    page.content().fill_gray(0.1).rect(210.0, 310.0, 170.0, 100.0).fill(FillRule::NonZero);
    let wave = CurvedPath::new((225.0, 340.0)).curve_to((255.0, 420.0), (275.0, 300.0), (305.0, 380.0));
    let mut what = Silhouette::new();
    what.stroke(&wave, 3.0).ellipse(345.0, 360.0, 18.0, 18.0);
    let glow = doc.add_shadow(&what, &Shadow::glow(DeviceColor::Rgb(0.2, 1.0, 0.5), 14.0))?;
    page.draw_soft_image(glow.as_ref());
    page.content()
        .fill_gray(1.0)
        .ellipse(345.0, 360.0, 18.0, 18.0)
        .fill(FillRule::NonZero)
        .stroke_gray(1.0)
        .line_width(3.0)
        .move_to(225.0, 340.0)
        .curve_to(255.0, 420.0, 275.0, 300.0, 305.0, 380.0)
        .stroke();

    // A shadow inside of a shape, and light.
    let hole = Rect::new(30.0, 200.0, 180.0, 290.0);
    page.content().fill_rgb(1.0, 0.8, 0.3).rectangle(hole).fill(FillRule::NonZero);
    let mut what = Silhouette::new();
    what.rectangle(hole);
    let inside = doc.add_inner_shadow(&what, &Shadow::new((4.0, -4.0), 10.0))?;
    page.draw_soft_image(inside.as_ref());
    page.content().fill_rgb(0.6, 0.1, 0.2).ellipse(295.0, 245.0, 70.0, 45.0).fill(FillRule::NonZero);
    let mut what = Silhouette::new();
    what.ellipse(295.0, 245.0, 70.0, 45.0);
    let light = doc.add_inner_shadow(&what, &Shadow::glow(DeviceColor::WHITE, 16.0))?;
    page.draw_soft_image(light.as_ref());

    // Pictures: one that is transparent, one with soft edges, one out of focus.
    let shape = ring()?;
    let place = Rect::new(30.0, 60.0, 130.0, 160.0);
    let mut what = Silhouette::new();
    what.image(&shape, place)?;
    let shadow = doc.add_shadow(&what, &Shadow::new((5.0, -5.0), 8.0))?;
    page.draw_soft_image(shadow.as_ref());
    let shape = doc.add_image(&shape)?;
    page.draw_image(shape, place.llx, place.lly, 100.0, 100.0);
    let photo = squares()?;
    for (x, picture) in [(150.0, photo.with_soft_edges(12.0)?), (270.0, photo.blurred(8.0)?)] {
        let picture = doc.add_image(&picture)?;
        page.draw_image(picture, x, 60.0, 100.0, 100.0);
    }

    doc.add_page(page)?;
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/shadows.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
