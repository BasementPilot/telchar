//! Generates `examples/output/print-control.pdf`: overprinting, halftones and
//! the other parameters for devices, functions with a range and with cubic
//! interpolation, the short forms of operators, and a page of an embedded
//! file that a form stands for.
//!
//! `cargo run -p telchar --example print_control -- <profile.icc> <out.pdf>`
//! writes another file instead: CMYK colours with this profile in all
//! rendering intents.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    AttachedFile, ColorSpace, CurrentHalftone, Document, DocumentBuilder, ExtGState, FillRule, FormBuilder, Function,
    Halftone, IccProfile, ImportedPage, InkFunction, Layer, PageBuilder, PageReference, PredefinedSpot, Rect,
    RenderingIntent, ResourceKind, Sampled, Screen, Shading, SpotFunction, TransferFunction, TransferFunctions,
};
use telchar::syntax::Name;

const INTER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(300.0, 300.0))
}

/// Which inks remain below an object depends on the overprint parameters
/// (8.6.7).
fn overprinting(doc: &mut DocumentBuilder) -> telchar::Result<PageBuilder> {
    let mut page = page();
    let spot = doc.add_color_space(&ColorSpace::Separation {
        name: Name::from_static("Varnish"),
        alternate: Box::new(ColorSpace::DeviceCmyk),
        tint: Function::linear(&[0.0; 4], &[0.0, 0.0, 1.0, 0.0]),
    })?;
    let spot = page.resources().add_color_space(&spot);
    for (column, (on, mode)) in [(0.0, (false, 0)), (90.0, (true, 0)), (180.0, (true, 1))] {
        let state = ExtGState {
            overprint_fill: Some(on),
            overprint_stroke: Some(on),
            overprint_mode: Some(mode),
            ..ExtGState::default()
        };
        let state = doc.add_ext_gstate(&state)?;
        let state = page.resources().add(ResourceKind::ExtGState, state);
        let c = page.content();
        c.save().graphics_state(&state);
        // Magenta on cyan, the spot colour on cyan, magenta on the spot colour.
        c.fill_cmyk(1.0, 0.0, 0.0, 0.0).rect(column + 20.0, 220.0, 40.0, 40.0).fill(FillRule::NonZero);
        c.fill_cmyk(0.0, 1.0, 0.0, 0.0).rect(column + 40.0, 220.0, 40.0, 40.0).fill(FillRule::NonZero);
        c.fill_cmyk(1.0, 0.0, 0.0, 0.0).rect(column + 20.0, 140.0, 40.0, 40.0).fill(FillRule::NonZero);
        c.fill_color_space(&spot).fill_color(&[1.0]);
        c.rect(column + 40.0, 140.0, 40.0, 40.0).fill(FillRule::NonZero);
        c.rect(column + 20.0, 60.0, 40.0, 40.0).fill(FillRule::NonZero);
        c.fill_cmyk(0.0, 1.0, 0.0, 0.0).rect(column + 40.0, 60.0, 40.0, 40.0).fill(FillRule::NonZero);
        c.restore();
    }
    Ok(page)
}

/// Parameters that only printing devices use, and functions.
fn device(doc: &mut DocumentBuilder) -> telchar::Result<PageBuilder> {
    let mut page = page();
    // The example of 10.6.5.6, and a spot colour with its own halftone.
    let screen = |frequency, angle| {
        let function = PredefinedSpot::Round.into();
        Halftone::from(Screen::Spot { frequency, angle, function, accurate: true })
    };
    let ellipse = Function::calculator(&[[-1.0, 1.0]; 2], &[[-1.0, 1.0]], PredefinedSpot::Ellipse.program())?;
    let varnish =
        Screen::Spot { frequency: 60.0, angle: 0.0, function: SpotFunction::Function(ellipse), accurate: false };
    let halftone = doc.add_halftone(&Halftone::from(Screen::Colorants {
        colorants: vec![
            (Name::from_static("Cyan"), screen(89.827, 15.0)),
            (Name::from_static("Magenta"), screen(89.827, 75.0)),
            (Name::from_static("Yellow"), screen(90.714, 0.0)),
            (Name::from_static("Black"), screen(89.803, 45.0)),
            (Name::from_static("Varnish"), Halftone::from(varnish).with_transfer(TransferFunction::Identity)),
        ],
        default: Box::new(screen(90.0, 45.0).with_transfer(TransferFunction::Identity)),
    }))?;
    let inter = doc.add_font(std::fs::read(INTER)?)?;
    let shaped = ["Operators", "have", "short forms"].map(|text| doc.shape(inter, text));
    let ink = |source: &str| -> telchar::Result<_> {
        Ok(Some(InkFunction::Function(Function::calculator(&[[0.0, 1.0]], &[[-1.0, 1.0]], source)?)))
    };
    let state = doc.add_ext_gstate(&ExtGState {
        font: Some((doc.font_object(inter)?, 14.0)),
        black_generation: ink("{ dup mul }")?,
        undercolor_removal: ink("{ 2 div }")?,
        transfer: Some(TransferFunctions::All(TransferFunction::Identity)),
        halftone: Some(CurrentHalftone::Halftone(halftone)),
        halftone_origin: Some((0.0, 0.0)),
        flatness: Some(1.0),
        ..ExtGState::default()
    })?;
    let state = page.resources().add(ResourceKind::ExtGState, state);
    let lab = doc.add_color_space(&ColorSpace::Lab {
        white_point: [0.9642, 1.0, 0.8249],
        black_point: [0.0; 3],
        range: [[-100.0, 100.0]; 2],
    })?;
    let lab = page.resources().add_color_space(&lab);

    // From -1 to 1, but clipped: the first half is black.
    let ramp = Function::linear(&[-1.0], &[1.0]).with_range(&[[0.0, 1.0]])?;
    let smooth = Sampled::from_fn(vec![[0.0, 1.0]], vec![[0.0, 1.0]], vec![5], 16, |x| vec![x[0] * x[0]])?;
    let smooth = Function::Sampled(smooth.with_cubic_interpolation());
    let mut patterns = Vec::new();
    for function in [ramp, smooth] {
        let shading = Shading::axial(ColorSpace::DeviceGray, (100.0, 0.0), (280.0, 0.0), function);
        let state = ExtGState {
            rendering_intent: Some(RenderingIntent::Perceptual),
            smoothness: Some(0.01),
            ..ExtGState::default()
        };
        let pattern = doc.add_shading_pattern_with_state(&shading, None, &state)?;
        patterns.push(page.resources().add(ResourceKind::Pattern, pattern));
    }

    // Not all programs use the font of the graphics state correctly, so that
    // it is set again after that.
    let font = page.add_font(doc.font_object(inter)?);
    let c = page.content();
    c.graphics_state(&state).font(&font, 14.0);
    c.fill_color_space(&lab).fill_basic_color(&[50.0, 50.0, 0.0]).rect(20.0, 220.0, 60.0, 60.0).fill(FillRule::NonZero);
    c.fill_pattern(&patterns[0]).rect(100.0, 260.0, 180.0, 20.0).fill(FillRule::NonZero);
    c.fill_pattern(&patterns[1]).rect(100.0, 220.0, 180.0, 20.0).fill(FillRule::NonZero);
    // The same shape, with short operators and without.
    c.fill_gray(0.0).move_to(20.0, 120.0).curve_from_current(20.0, 200.0, 80.0, 200.0);
    c.curve_into_end(140.0, 120.0, 80.0, 120.0).fill(FillRule::NonZero);
    c.move_to(170.0, 120.0).curve_to(170.0, 120.0, 170.0, 200.0, 230.0, 200.0);
    c.curve_to(290.0, 120.0, 230.0, 120.0, 230.0, 120.0).fill(FillRule::NonZero);
    let [first, second, third] = shaped;
    c.begin_text().move_text(20.0, 100.0).move_text_with_leading(0.0, -20.0).show(&first?);
    c.show_next_line(&second?.without_kerning());
    c.show_next_line_spaced(0.0, 1.0, &third?.without_kerning()).end_text();
    Ok(page)
}

/// A form that stands for a page of an embedded file, and is on a layer.
fn imported(doc: &mut DocumentBuilder) -> telchar::Result<PageBuilder> {
    let mut target = DocumentBuilder::new();
    for green in [0.0, 1.0] {
        let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
        page.content().fill_rgb(1.0 - green, green, 0.0).rect(0.0, 0.0, 100.0, 100.0).fill(FillRule::NonZero);
        target.add_page(page)?;
    }
    let target = target.finish()?;
    let file = doc.add_file(&AttachedFile::embedded("target.pdf", target.clone()))?;

    let layer = doc.add_layer(Layer::new("Frame"))?;
    let mut form = FormBuilder::new(Rect::from_size(100.0, 100.0));
    form.content().fill_gray(0.8).rect(0.0, 0.0, 100.0, 100.0).fill(FillRule::NonZero);
    form.begin_layer(layer).content().line_width(4.0).rect(10.0, 10.0, 80.0, 80.0).stroke();
    form.end_layer();
    let reference = PageReference::new(file, ImportedPage::Index(1)).with_identifier_of(&Document::open(&target)?);
    form.set_reference(reference);
    let form = doc.add_form(form)?;
    let mut page = page();
    let name = page.resources().add(ResourceKind::XObject, form);
    page.content().save().transform(telchar::document::Matrix::translate(100.0, 100.0));
    page.content().draw_xobject(&name).restore();
    Ok(page)
}

/// Rows of CMYK colours in a space with `profile`: one per intent, then
/// relative colorimetric with black point compensation.
fn intents(profile: &str, out: &str) -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    let space = doc.add_color_space(&ColorSpace::IccBased(IccProfile::parse(std::fs::read(profile)?)?))?;
    let mut page = page();
    let space = page.resources().add_color_space(&space);
    let intents = [
        (RenderingIntent::Perceptual, false),
        (RenderingIntent::RelativeColorimetric, false),
        (RenderingIntent::Saturation, false),
        (RenderingIntent::AbsoluteColorimetric, false),
        (RenderingIntent::RelativeColorimetric, true),
    ];
    for (row, (intent, compensation)) in (0..).zip(intents) {
        let state = ExtGState { black_point_compensation: Some(compensation), ..ExtGState::default() };
        let state = doc.add_ext_gstate(&state)?;
        let state = page.resources().add(ResourceKind::ExtGState, state);
        page.content().graphics_state(&state).rendering_intent(intent).fill_color_space(&space);
        let colors = [[0.0; 4], [1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 1.0, 0.0], [0.3, 0.2, 0.2, 0.1], [0.0, 0.0, 0.0, 1.0]];
        for (column, color) in (0..).zip(colors) {
            let (x, y) = (f64::from(column) * 60.0, f64::from(4 - row) * 60.0);
            page.content().fill_color(&color).rect(x, y, 60.0, 60.0).fill(FillRule::NonZero);
        }
    }
    doc.add_page(page)?;
    std::fs::write(out, doc.finish()?)?;
    Ok(())
}

fn main() -> telchar::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let [profile, out] = arguments.as_slice() {
        return intents(profile, out);
    }
    let mut doc = DocumentBuilder::new();
    for make in [overprinting, device, imported] {
        let page = make(&mut doc)?;
        doc.add_page(page)?;
    }
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/print-control.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
