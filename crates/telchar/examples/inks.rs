//! Generates `examples/output/inks.pdf`: RGB colours and images converted to
//! the inks of a press, in a file that follows the known rules of PDF/X-4.
//!
//! From left to right: the relative colorimetric intent, the perceptual one,
//! and black and grays with black ink only, except in photographs. The output profile is a model
//! made by `tools/make_cmyk_profile.py`, not a real printing condition.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    ConversionOptions, DocumentBuilder, FillRule, IccProfile, ImageSource, InkConverter, Metadata, OutputIntent,
    OutputIntentSubtype, PageBox, PageBuilder, Rect, RenderingIntent,
};
use telchar::syntax::PdfDate;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/");

fn main() -> telchar::Result<()> {
    let date = Some(PdfDate::utc(2026, 12, 17, 12, 0, 0)?);
    let title = Some("RGB colours as inks".into());
    let metadata = Metadata { title, created: date, modified: date, ..Metadata::default() };
    let press = IccProfile::parse(std::fs::read(format!("{FIXTURES}icc/TelcharTestCMYK.icc"))?)?;
    let intent = OutputIntent {
        condition: Some("Model of offset printing on coated paper".into()),
        info: Some("Test profile of Telchar, not a real printing condition".into()),
        profile: Some(press.clone()),
        ..OutputIntent::new(OutputIntentSubtype::PdfX, "Custom")
    };
    let mut doc = DocumentBuilder::pdf_x4(&metadata, &intent)?;
    let inter = doc.add_font(std::fs::read(format!("{FIXTURES}fonts/Inter-Regular.ttf"))?)?;
    let mut page = PageBuilder::new(Rect::from_size(420.0, 260.0));
    page.set_box(PageBox::Trim, Rect::from_size(420.0, 260.0));

    let plain = ConversionOptions::default();
    let columns = [
        ("Relative", plain),
        ("Perceptual", plain.with_intent(RenderingIntent::Perceptual)),
        ("Pure grays", plain.with_pure_grays()),
    ];
    for (column, (name, options)) in columns.into_iter().enumerate() {
        let converter = InkConverter::new(&press, options)?;
        let x = 20.0 + 130.0 * column as f64;
        // The same grays and colours in each column.
        for step in 0..8u8 {
            let gray = (f64::from(step) * 255.0 / 7.0).round() / 255.0;
            let colors = [[gray; 3], [1.0 - gray, 0.2, gray], [0.1, gray, 0.4]];
            for (row, color) in colors.into_iter().enumerate() {
                let [c, m, y, k] = converter.color(color);
                let at = Rect::from_size(15.0, 15.0);
                let (left, bottom) = (x + 15.0 * f64::from(step), 20.0 + 18.0 * row as f64);
                page.content().fill_cmyk(c, m, y, k).rect(left, bottom, at.width(), at.height());
                page.content().fill(FillRule::NonZero);
            }
        }
        for (file, y) in [("rgb8.png", 85.0), ("rgba8.png", 150.0)] {
            let image = ImageSource::from_bytes(&std::fs::read(format!("{FIXTURES}images/{file}"))?)?;
            let image = doc.add_image(&converter.image(&image)?)?;
            page.draw_image(image, x, y, 80.0, 60.0);
        }
        let [c, m, y, k] = converter.color([0.0; 3]);
        page.content().fill_cmyk(c, m, y, k);
        page.draw_text(&mut doc, inter, 14.0, x, 225.0, name)?;
    }
    doc.add_page(page)?;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/inks.pdf");
    std::fs::write(path, doc.finish()?)?;
    println!("wrote {path}");
    Ok(())
}
