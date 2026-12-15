//! Generates `examples/output/text.pdf`: Unicode text set in an embedded,
//! subsetted TrueType font (Inter, SIL OFL 1.1) as a Type 0 / CIDFontType2
//! font with a ToUnicode CMap.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{DocumentBuilder, FillRule, Matrix, PageBuilder, Rect, TextRenderingMode};

const PARAGRAPH: &str = "Telchar is a standards-driven PDF 2.0 library written in pure Rust. \
It parses TrueType fonts natively, embeds subsets as CIDFontType2 fonts, and writes \
ToUnicode CMaps so that text can be searched, copied and read aloud.";

fn main() -> telchar::Result<()> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(font_path)?)?;
    // A generated OpenType font with CFF outlines, embedded whole as FontFile3 /OpenType.
    let cff_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/TelcharTestCFF.otf");
    let cff = doc.add_font(std::fs::read(cff_path)?)?;
    let mut page = PageBuilder::new(Rect::a4());
    let (left, right) = (72.0, Rect::a4().width() - 72.0);

    page.draw_text(&mut doc, inter, 28.0, left, 760.0, "Telchar — Text in PDF 2.0")?;
    page.content().stroke_rgb(0.85, 0.2, 0.1).line_width(1.5).move_to(left, 750.0).line_to(right, 750.0).stroke();

    // Simple greedy line breaking with measured widths (layout engines such
    // as a layout library do this properly; Telchar provides the measurement).
    let size = 11.0;
    let mut y = 720.0;
    let mut line = String::new();
    for word in PARAGRAPH.split(' ') {
        let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if doc.measure(inter, &candidate, size)? > right - left && !line.is_empty() {
            page.draw_text(&mut doc, inter, size, left, y, &line)?;
            y -= size * 1.45;
            line = word.to_string();
        } else {
            line = candidate;
        }
    }
    page.draw_text(&mut doc, inter, size, left, y, &line)?;

    y -= 40.0;
    for (label, text) in [
        ("Deutsch", "Grüße aus Köln: Äpfel, Öl, Übermaß — 25 € (ß)."),
        ("Ελληνικά", "Καλημέρα κόσμε! Ω ≈ 2π"),
        ("Русский", "Съешь же ещё этих мягких французских булок."),
        ("Symbols", "→ ← ↑ ↓ ✓ ± × ÷ ≠ ≤ ≥ ∞ “quotes” ‘single’ …"),
    ] {
        page.draw_text(&mut doc, inter, 9.0, left, y + 1.0, label)?;
        page.draw_text(&mut doc, inter, 13.0, left + 80.0, y, text)?;
        y -= 26.0;
    }

    // Font sizes.
    y -= 10.0;
    let mut x = left;
    for s in [8.0, 10.0, 12.0, 16.0, 20.0, 28.0] {
        x += page.draw_text(&mut doc, inter, s, x, y, "Aa")? + 12.0;
    }

    // Rendering modes, colour, character spacing, TJ adjustments, rotation.
    y -= 60.0;
    let outline = doc.shape(inter, "Outline")?;
    let spaced = doc.shape(inter, "Spaced out")?;
    let kerned = doc.shape(inter, "AVATAR")?;
    let rotated = doc.shape(inter, "Rotated 30°")?;
    let f = page.add_font(doc.font_object(inter)?);
    let c = page.content();
    c.begin_text()
        .font(&f, 30.0)
        .rendering_mode(TextRenderingMode::Stroke)
        .stroke_rgb(0.1, 0.3, 0.8)
        .line_width(0.8)
        .move_text(left, y)
        .show(&outline)
        .rendering_mode(TextRenderingMode::Fill)
        .fill_rgb(0.8, 0.1, 0.3)
        .font(&f, 18.0)
        .character_spacing(4.0)
        .move_text(170.0, 0.0)
        .show(&spaced)
        .character_spacing(0.0)
        .fill_gray(0.0)
        .move_text(170.0, 0.0)
        // Negative TJ adjustments tighten A/V and V/A pairs by hand.
        .show_adjusted(&kerned, &[80.0, 80.0, 80.0, 0.0, 0.0])
        .end_text();
    c.save().fill_rgb(0.2, 0.6, 0.3).begin_text().font(&f, 16.0);
    c.text_matrix(Matrix::rotate(30f64.to_radians()).then(&Matrix::translate(left + 20.0, y - 130.0)));
    c.show(&rotated).end_text().restore();
    c.save().fill_gray(0.92).rect(left, 60.0, right - left, 30.0).fill(FillRule::NonZero).restore();
    page.draw_text(
        &mut doc,
        inter,
        9.0,
        left + 8.0,
        72.0,
        "Set in Inter (SIL Open Font License 1.1), embedded as a subset.",
    )?;
    let w = page.draw_text(&mut doc, inter, 9.0, left, 120.0, "OpenType/CFF test font: ")?;
    page.draw_text(&mut doc, cff, 18.0, left + w, 116.0, "ABBA BOO.")?;

    doc.add_page(page)?;
    doc.set_metadata(&telchar::document::Metadata {
        title: Some("Telchar — Text in PDF 2.0".into()),
        authors: vec!["Telchar examples".into()],
        subject: Some("Embedded TrueType and OpenType/CFF fonts with ToUnicode".into()),
        keywords: Some("PDF 2.0, fonts, Unicode".into()),
        language: Some("en".into()),
        created: Some(telchar::syntax::PdfDate::utc(2026, 12, 15, 12, 0, 0)?),
        modified: Some(telchar::syntax::PdfDate::utc(2026, 12, 15, 12, 0, 0)?),
        ..Default::default()
    })?;
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/text.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
