//! Generates `examples/output/pdfx4.pdf`: a card for print production that
//! follows the known rules of PDF/X-4, with bleed, a CMYK output intent,
//! spot colours, live transparency, black text that overprints, a photograph with a profile, layers and
//! printer's marks.
//!
//! The text of ISO 15930-7 was not available, so that this is no proof of
//! conformance (ADR 0033). The output profile is a model made by
//! `tools/make_cmyk_profile.py` and not a real printing condition.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Annotation, AnnotationKind, BlendMode, ColorSpace, DocumentBuilder, ExtGState, FillRule, FormBuilder, Function,
    IccProfile, ImageSource, Layer, Metadata, OutputIntent, OutputIntentSubtype, PageBox, PageBuilder, Rect,
    ResourceKind, Shading, TransparencyGroup,
};
use telchar::syntax::PdfDate;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/");
const MEDIA: Rect = Rect { llx: 0.0, lly: 0.0, urx: 320.0, ury: 240.0 };
const BLEED: Rect = Rect { llx: 26.0, lly: 26.0, urx: 294.0, ury: 214.0 };
const TRIM: Rect = Rect { llx: 34.0, lly: 34.0, urx: 286.0, ury: 206.0 };

fn background(doc: &mut DocumentBuilder, page: &mut PageBuilder) -> telchar::Result<()> {
    // The colours extend into the bleed, so that no paper shows at the edges.
    let fade = Function::linear(&[0.15, 0.0, 0.05, 0.0], &[0.6, 0.1, 0.0, 0.0]);
    let shading = Shading::axial(ColorSpace::DeviceCmyk, (0.0, BLEED.lly), (0.0, BLEED.ury), fade);
    let shading = doc.add_shading(&shading)?;
    let shading = page.resources().add(ResourceKind::Shading, shading);
    let c = page.content().save();
    c.rect(BLEED.llx, BLEED.lly, BLEED.width(), BLEED.height()).clip(FillRule::NonZero).end_path();
    c.shade(&shading).restore();
    Ok(())
}

/// Three squares: process magenta, the spot colour, and where they overlap
/// one multiplies the other.
fn squares(doc: &mut DocumentBuilder, page: &mut PageBuilder) -> telchar::Result<()> {
    let orange = ColorSpace::spot("Telchar Orange", ColorSpace::DeviceCmyk, &[0.0, 0.5, 1.0, 0.0])?;
    let orange = doc.add_color_space(&orange)?;
    let orange = page.resources().add_color_space(&orange);
    let multiply = ExtGState { blend_mode: Some(BlendMode::Multiply), fill_alpha: Some(0.8), ..ExtGState::default() };
    let multiply = doc.add_ext_gstate(&multiply)?;
    let multiply = page.resources().add(ResourceKind::ExtGState, multiply);
    let c = page.content();
    c.save().fill_cmyk(0.0, 1.0, 0.0, 0.0).rect(50.0, 120.0, 50.0, 50.0).fill(FillRule::NonZero);
    c.fill_color_space(&orange).fill_color(&[1.0]).rect(110.0, 120.0, 30.0, 50.0).fill(FillRule::NonZero);
    c.graphics_state(&multiply).rect(75.0, 95.0, 50.0, 50.0).fill(FillRule::NonZero).restore();
    Ok(())
}

/// Cut marks outside of the trim box and of the bleed.
fn marks(doc: &mut DocumentBuilder, page: &mut PageBuilder) -> telchar::Result<()> {
    let length = 14.0;
    for (right, top) in [(false, false), (true, false), (false, true), (true, true)] {
        let (x, y) = (if right { TRIM.urx } else { TRIM.llx }, if top { TRIM.ury } else { TRIM.lly });
        let across = if right { BLEED.urx + 4.0 } else { BLEED.llx - 4.0 - length };
        let along = if top { BLEED.ury + 4.0 } else { BLEED.lly - 4.0 - length };
        for rect in
            [Rect::new(across, y - 0.5, across + length, y + 0.5), Rect::new(x - 0.5, along, x + 0.5, along + length)]
        {
            let mut form = FormBuilder::new(Rect::from_size(rect.width(), rect.height()));
            // All inks, so that the mark is on every plate.
            form.content().stroke_cmyk(1.0, 1.0, 1.0, 1.0).line_width(0.25);
            if rect.width() > rect.height() {
                form.content().move_to(0.0, 0.5).line_to(length, 0.5).stroke();
            } else {
                form.content().move_to(0.5, 0.0).line_to(0.5, length).stroke();
            }
            let form = doc.add_form(form)?;
            let mark =
                AnnotationKind::PrinterMark { rect, form, name: Some("CutMark".into()), alternatives: Vec::new() };
            page.add_annotation(doc, Annotation::new(mark))?;
        }
    }
    Ok(())
}

fn main() -> telchar::Result<()> {
    let date = Some(PdfDate::utc(2026, 12, 16, 12, 0, 0)?);
    let metadata = Metadata {
        title: Some("A card for print production".into()),
        authors: vec!["Telchar".into()],
        created: date,
        modified: date,
        ..Metadata::default()
    };
    let profile = IccProfile::parse(std::fs::read(format!("{FIXTURES}icc/TelcharTestCMYK.icc"))?)?;
    let intent = OutputIntent {
        condition: Some("Model of offset printing on coated paper".into()),
        info: Some("Test profile of Telchar, not a real printing condition".into()),
        profile: Some(profile),
        ..OutputIntent::new(OutputIntentSubtype::PdfX, "Custom")
    };
    let mut doc = DocumentBuilder::pdf_x4(&metadata, &intent)?;
    let inter = doc.add_font(std::fs::read(format!("{FIXTURES}fonts/Inter-Regular.ttf"))?)?;
    let english = doc.add_layer(Layer::new("English"))?;
    let german = doc.add_layer(Layer::new("Deutsch").hidden())?;

    let mut page = PageBuilder::new(MEDIA);
    page.set_box(PageBox::Bleed, BLEED);
    page.set_box(PageBox::Trim, TRIM);
    // Transparency is blended in the colours of the press.
    page.set_group(TransparencyGroup { color_space: Some(ColorSpace::DeviceCmyk), ..TransparencyGroup::default() });
    background(&mut doc, &mut page)?;
    squares(&mut doc, &mut page)?;

    // RGB images need a profile, since the intended device has CMYK inks.
    let image = ImageSource::from_bytes(&std::fs::read(format!("{FIXTURES}images/rgb8.png"))?)?;
    let image = doc.add_image_in(&image, &ColorSpace::IccBased(IccProfile::srgb()?))?;
    page.draw_image(image, 170.0, 95.0, 100.0, 75.0);

    // Black text overprints: the background goes on below it, so that no
    // paper shows if the plates are not exactly aligned. Mode 1 is needed, or
    // else the zeros of the other inks would remove the background.
    let overprint = ExtGState { overprint_fill: Some(true), overprint_mode: Some(1), ..ExtGState::default() };
    let overprint = doc.add_ext_gstate(&overprint)?;
    let overprint = page.resources().add(ResourceKind::ExtGState, overprint);
    page.content().save().graphics_state(&overprint).fill_cmyk(0.0, 0.0, 0.0, 1.0);
    for (layer, text) in [(english, "Ready for the press"), (german, "Bereit für den Druck")] {
        page.begin_layer(layer);
        page.draw_text(&mut doc, inter, 20.0, 50.0, 55.0, text)?;
        page.end_layer();
    }
    page.content().restore();
    marks(&mut doc, &mut page)?;
    doc.add_page(page)?;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/pdfx4.pdf");
    std::fs::write(path, doc.finish()?)?;
    println!("wrote {path}");
    Ok(())
}
