//! Generates `examples/output/effects.pdf`: text with outlines, filled with
//! a gradient or a picture, invisible text, text along a curve, bevels, and
//! pictures in grey, in two colours and with other contrast.
//!
//! `tools/verify_effects.py` checks the rendered pixels.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Bevel, ColorAdjustment, ColorSpace as Space, CurvedPath, DeviceColor, DocumentBuilder, FillRule, Function,
    ImageSource, PageBuilder, Rect, Shading, Silhouette, TextLook, TextOutline, TextPaint,
};
use telchar::images::{ColorSpace, Image};

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
/// The page is as high as this; places are given from the top, as in the
/// browser that checks it.
const HEIGHT: f64 = 500.0;

/// Coloured squares.
fn squares() -> telchar::Result<ImageSource> {
    let color = |(x, y): (u8, u8)| [x / 20 * 51, y / 20 * 51, if (x / 20 + y / 20) % 2 == 0 { 40 } else { 220 }];
    let data = (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).flat_map(color).collect();
    Ok(ImageSource::Raw(Image::new(100, 100, ColorSpace::Rgb, 8, data)?))
}

/// Colours that change smoothly, as in a photograph.
fn photo() -> telchar::Result<ImageSource> {
    let color = |(x, y): (u32, u32)| [(x * 255 / 89) as u8, (y * 255 / 89) as u8, (255 - (x + y) * 255 / 178) as u8];
    let data = (0..90).flat_map(|y| (0..90).map(move |x| (x, y))).flat_map(color).collect();
    Ok(ImageSource::Raw(Image::new(90, 90, ColorSpace::Rgb, 8, data)?))
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(FONT)?;
    let mut page = PageBuilder::new(Rect::from_size(400.0, HEIGHT));
    page.content().fill_rgb(0.97, 0.96, 0.92).rect(0.0, 0.0, 400.0, HEIGHT).fill(FillRule::NonZero);
    let red = DeviceColor::Rgb(0.67, 0.07, 0.07);

    // Only the outlines of the glyphs, and both inside and outline.
    let text = doc.shape(font, "Outline")?;
    let look = TextLook::outlined(TextOutline::new(1.5, red));
    page.draw_text_with_look(&mut doc, font, 44.0, 20.0, HEIGHT - 70.0, &text, &look)?;
    let text = doc.shape(font, "Both")?;
    let look = TextLook::filled(TextPaint::Color(DeviceColor::Rgb(1.0, 0.85, 0.3)))
        .with_outline(TextOutline::new(2.0, DeviceColor::Rgb(0.1, 0.1, 0.3)));
    page.draw_text_with_look(&mut doc, font, 52.0, 230.0, HEIGHT - 140.0, &text, &look)?;

    // A gradient from blue to red, from the left to the right.
    let blend = Function::linear(&[0.1, 0.3, 0.9], &[0.9, 0.1, 0.2]);
    let gradient = Shading::axial(Space::DeviceRgb, (210.0, 0.0), (390.0, 0.0), blend);
    let gradient = doc.add_shading_pattern(&gradient, None)?;
    let text = doc.shape(font, "Gradient")?;
    page.draw_text_with_look(
        &mut doc,
        font,
        44.0,
        210.0,
        HEIGHT - 70.0,
        &text,
        &TextLook::filled(TextPaint::Pattern(gradient)),
    )?;

    // A picture that fills the glyphs.
    let picture = doc.add_image(&squares()?)?;
    let pattern = doc.add_picture_pattern(picture, Rect::new(20.0, HEIGHT - 150.0, 120.0, HEIGHT - 50.0))?;
    let text = doc.shape(font, "Picture")?;
    page.draw_text_with_look(
        &mut doc,
        font,
        52.0,
        20.0,
        HEIGHT - 140.0,
        &text,
        &TextLook::filled(TextPaint::Pattern(pattern)),
    )?;

    // Along a curve.
    let curve = CurvedPath::new((30.0, HEIGHT - 250.0)).curve_to(
        (120.0, HEIGHT - 160.0),
        (280.0, HEIGHT - 160.0),
        (370.0, HEIGHT - 250.0),
    );
    page.content().stroke_gray(0.7).line_width(0.5).move_to(30.0, HEIGHT - 250.0);
    page.content().curve_to(120.0, HEIGHT - 160.0, 280.0, HEIGHT - 160.0, 370.0, HEIGHT - 250.0).stroke();
    let text = doc.shape(font, "Text that follows a curve")?;
    page.content().fill_rgb(0.1, 0.3, 0.2);
    page.draw_text_on_path(&mut doc, font, 22.0, &curve, 20.0, &text)?;

    // Bevels: a raised rectangle and raised text.
    let plate = Rect::new(20.0, HEIGHT - 370.0, 180.0, HEIGHT - 290.0);
    page.content().fill_rgb(0.2, 0.4, 0.7).rectangle(plate).fill(FillRule::NonZero);
    let mut what = Silhouette::new();
    what.rectangle(plate);
    for image in doc.add_bevel(&what, &Bevel::new(8.0))? {
        page.draw_soft_image(Some(&image));
    }
    let text = doc.shape(font, "Bevel")?;
    page.content().fill_rgb(0.85, 0.65, 0.15);
    page.draw_shaped_text(&mut doc, font, 56.0, 210.0, HEIGHT - 350.0, &text)?;
    let mut what = Silhouette::new();
    what.text(&doc, font, 56.0, 210.0, HEIGHT - 350.0, &text)?;
    for image in doc.add_bevel(&what, &Bevel { opacity: 0.9, ..Bevel::new(2.5) })? {
        page.draw_soft_image(Some(&image));
    }

    // A picture as it is, in grey, in two colours, and stronger.
    let photo = photo()?;
    let strong = ColorAdjustment { brightness: 1.1, contrast: 1.4, saturation: 1.6 };
    let pictures = [
        photo.clone(),
        photo.grayscale()?,
        photo.duotone([0.1, 0.05, 0.3], [1.0, 0.85, 0.5])?,
        photo.adjusted(&strong)?,
    ];
    for (i, picture) in pictures.iter().enumerate() {
        let picture = doc.add_image(picture)?;
        page.draw_image(picture, 10.0 + 95.0 * i as f64, HEIGHT - 485.0, 90.0, 90.0);
    }
    // Text that is not seen, as recognition of characters puts on scans.
    let text = doc.shape(font, "Invisible text")?;
    page.draw_text_with_look(&mut doc, font, 12.0, 12.0, HEIGHT - 440.0, &text, &TextLook::invisible())?;

    doc.add_page(page)?;
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/effects.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
