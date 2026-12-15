//! Generates `examples/output/graphics.pdf`: shadings (axial via `sh`,
//! radial as a pattern fill), transparency and blend modes (ExtGState),
//! and a form XObject reused with different transformations.
//! `tools/verify_graphics.py` checks the rendered pixels.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    BlendMode, DeviceColorSpace, DocumentBuilder, ExtGState, FillRule, FormBuilder, Function, Matrix, PageBuilder,
    Rect, ResourceKind, Shading,
};

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::from_size(400.0, 400.0));

    // 1. Axial shading red -> blue from x=50 to x=250, clipped to a rectangle (y 300-350).
    let axial = doc.add_shading(&Shading::axial(
        DeviceColorSpace::Rgb,
        (50.0, 0.0),
        (250.0, 0.0),
        Function::linear(&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]),
    ))?;
    let sh = page.resources().add(ResourceKind::Shading, axial);
    page.content().save().rect(50.0, 300.0, 200.0, 50.0).clip(FillRule::NonZero).end_path().shade(&sh).restore();

    // 2. Radial pattern: white centre to dark green edge, filling a circle at (325, 325) r 50.
    let radial = Shading::radial(
        DeviceColorSpace::Rgb,
        (325.0, 325.0, 0.0),
        (325.0, 325.0, 50.0),
        Function::gradient(&[(0.0, vec![1.0, 1.0, 1.0]), (0.5, vec![0.2, 0.8, 0.2]), (1.0, vec![0.0, 0.3, 0.0])])?,
    );
    let pattern = doc.add_shading_pattern(&radial, None)?;
    let p = page.resources().add(ResourceKind::Pattern, pattern);
    page.content().save().fill_pattern(&p).ellipse(325.0, 325.0, 50.0, 50.0).fill(FillRule::NonZero).restore();

    // 3. Transparency: a blue square at 50% alpha over white (x 50-150, y 150-250).
    let half = doc.add_ext_gstate(&ExtGState { fill_alpha: Some(0.5), ..ExtGState::default() })?;
    let gs_half = page.resources().add(ResourceKind::ExtGState, half);
    page.content()
        .save()
        .graphics_state(&gs_half)
        .fill_rgb(0.0, 0.0, 1.0)
        .rect(50.0, 150.0, 100.0, 100.0)
        .fill(FillRule::NonZero)
        .restore();

    // 4. Multiply: cyan over yellow gives green (x 200-300, y 150-250, overlap x 250-300).
    let multiply = doc.add_ext_gstate(&ExtGState { blend_mode: Some(BlendMode::Multiply), ..ExtGState::default() })?;
    let gs_mul = page.resources().add(ResourceKind::ExtGState, multiply);
    let c = page.content();
    c.fill_rgb(1.0, 1.0, 0.0).rect(200.0, 150.0, 100.0, 100.0).fill(FillRule::NonZero);
    c.save()
        .graphics_state(&gs_mul)
        .fill_rgb(0.0, 1.0, 1.0)
        .rect(250.0, 150.0, 100.0, 100.0)
        .fill(FillRule::NonZero)
        .restore();

    // 5. A form XObject (orange disc with a black ring, bbox 0..40) drawn three times.
    let mut form = FormBuilder::new(Rect::from_size(40.0, 40.0));
    form.content()
        .fill_rgb(1.0, 0.5, 0.0)
        .stroke_gray(0.0)
        .line_width(3.0)
        .ellipse(20.0, 20.0, 17.0, 17.0)
        .fill_stroke(FillRule::NonZero);
    let badge = doc.add_form(form)?;
    let x = page.add_xobject(badge);
    for (i, scale) in [1.0, 1.5, 2.0].iter().enumerate() {
        let m = Matrix::scale(*scale, *scale).then(&Matrix::translate(50.0 + i as f64 * 100.0, 40.0));
        page.content().save().transform(m).draw_xobject(&x).restore();
    }

    // 6. Dashed line through ExtGState (LW and D).
    let dashed = doc.add_ext_gstate(&ExtGState {
        line_width: Some(4.0),
        dash: Some((vec![10.0, 5.0], 0.0)),
        ..ExtGState::default()
    })?;
    let gs_dash = page.resources().add(ResourceKind::ExtGState, dashed);
    page.content()
        .save()
        .graphics_state(&gs_dash)
        .stroke_rgb(0.5, 0.0, 0.5)
        .move_to(50.0, 20.0)
        .line_to(350.0, 20.0)
        .stroke()
        .restore();

    doc.add_page(page)?;
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/graphics.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
