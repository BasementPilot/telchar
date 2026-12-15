//! Generates `examples/output/vector-graphics.pdf`: three pages of vector
//! graphics exercising paths, colours, line styles, clipping and transforms.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{DocumentBuilder, FillRule, LineCap, LineJoin, Matrix, PageBuilder, Rect};
use std::f64::consts::PI;

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();

    // Page 1: colour grid in the three device colour spaces.
    let mut page = PageBuilder::new(Rect::a4());
    let c = page.content();
    for row in 0..8 {
        for col in 0..6 {
            let (x, y) = (60.0 + col as f64 * 80.0, 700.0 - row as f64 * 80.0);
            let t = (row * 6 + col) as f64 / 47.0;
            match col % 3 {
                0 => c.fill_rgb(t, 0.4, 1.0 - t),
                1 => c.fill_cmyk(t, 1.0 - t, 0.2, 0.0),
                _ => c.fill_gray(t),
            };
            c.rect(x, y, 70.0, 70.0).fill(FillRule::NonZero);
        }
    }
    doc.add_page(page)?;

    // Page 2: line styles, curves and an even-odd star.
    let mut page = PageBuilder::new(Rect::a4().landscape());
    let c = page.content();
    for (i, (cap, join)) in [
        (LineCap::Butt, LineJoin::Miter),
        (LineCap::Round, LineJoin::Round),
        (LineCap::ProjectingSquare, LineJoin::Bevel),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 500.0 - i as f64 * 60.0;
        c.line_width(16.0).line_cap(cap).line_join(join).stroke_rgb(0.1, 0.2 + 0.3 * i as f64, 0.6);
        c.move_to(60.0, y).line_to(200.0, y + 40.0).line_to(340.0, y).stroke();
    }
    c.line_width(3.0).dash(&[12.0, 6.0, 2.0, 6.0], 0.0).stroke_gray(0.2);
    c.move_to(60.0, 250.0).curve_to(160.0, 380.0, 260.0, 120.0, 360.0, 250.0).stroke();
    c.dash(&[], 0.0);
    // Five-pointed star filled with the even-odd rule leaves the centre empty.
    let (cx, cy, r) = (600.0, 300.0, 160.0);
    let point = |k: i32| {
        let a = PI / 2.0 + f64::from(k) * 4.0 * PI / 5.0;
        (cx + r * a.cos(), cy + r * a.sin())
    };
    let (x0, y0) = point(0);
    c.fill_rgb(0.95, 0.75, 0.1).stroke_rgb(0.5, 0.3, 0.0).line_width(2.0).move_to(x0, y0);
    for k in 1..5 {
        let (x, y) = point(k);
        c.line_to(x, y);
    }
    c.close_fill_stroke(FillRule::EvenOdd);
    doc.add_page(page)?;

    // Page 3: transforms and clipping.
    let mut page = PageBuilder::new(Rect::from_size(400.0, 400.0));
    let c = page.content();
    c.save().rect(20.0, 20.0, 360.0, 360.0).clip(FillRule::NonZero).end_path();
    for i in 0..24 {
        let t = f64::from(i) / 24.0;
        c.save()
            .transform(Matrix::rotate(t * 2.0 * PI).then(&Matrix::translate(200.0, 200.0)))
            .fill_rgb(t, 0.2, 1.0 - t)
            .ellipse(120.0, 0.0, 90.0, 18.0)
            .fill(FillRule::NonZero)
            .restore();
    }
    c.restore();
    doc.add_page(page)?;

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output");
    let compact = std::env::args().any(|a| a == "--object-streams");
    if compact {
        doc.set_xref_mode(telchar::document::XrefMode::ObjectStreams)?;
    }
    let bytes = doc.finish()?;
    let out = dir.join(if compact { "vector-graphics-objstm.pdf" } else { "vector-graphics.pdf" });
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
