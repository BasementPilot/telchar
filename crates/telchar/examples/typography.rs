//! Writes a page with instances of a variable font, ligatures and other
//! features, simple fonts, a Type 1 font, marks, and text from right to left:
//! `cargo run -p telchar --example typography`.

use telchar::document::{DocumentBuilder, PageBuilder, Rect, ShapedText};
use telchar::fonts::{Font, Shaping};
use telchar::syntax::ObjectId;

/// Shows a line and returns where the next one starts.
fn line(page: &mut PageBuilder, font: ObjectId, size: f64, y: f64, text: &ShapedText) -> f64 {
    let name = page.add_font(font);
    page.content().begin_text().font(&name, size).move_text(60.0, y).show(text).end_text();
    y - size * 1.5
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/");
    let read = |name: &str| std::fs::read(format!("{fixtures}{name}"));
    let inter = Font::parse(read("Inter-Regular.ttf")?)?;

    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::a4());
    let mut y = 780.0;

    // Instances of a variable font. A weight between the named ones is
    // possible, and the file contains only static fonts.
    for weight in [100.0, 250.0, 400.0, 650.0, 900.0] {
        let font = doc.add_simple_font(inter.instance(&[(*b"wght", weight), (*b"opsz", 32.0)])?)?;
        let text = doc.shape(font, &format!("Weight {weight}: Hamburgefonstiv"))?;
        y = line(&mut page, doc.font_object(font)?, 20.0, y, &text);
    }

    // Features of the font: digits of one width, fractions, contextual and
    // stylistic alternates.
    y -= 14.0;
    let regular = doc.add_font(read("Inter-Regular.ttf")?)?;
    let on = |tags: &[&[u8; 4]]| tags.iter().fold(Shaping::default(), |s, tag| s.with_feature(tag, 1));
    for (text, shaping) in [
        ("11:07 -> 14:30 (a) 3x4", Shaping::default()),
        ("11:07 -> 14:30 (a) 3x4", Shaping::default().with_feature(b"calt", 0)),
        ("Illegal 0O1l 1/2 17/25", on(&[b"ss02", b"frac"])),
        ("1111 1234 tabular", on(&[b"tnum"])),
        ("H2O with e\u{301} and a\u{308}", Shaping::default()),
    ] {
        let shaped = doc.shape_with(regular, text, &shaping)?;
        y = line(&mut page, doc.font_object(regular)?, 18.0, y, &shaped);
    }

    // A simple font has a code of one byte for the space, so that word
    // spacing applies to it.
    y -= 14.0;
    let simple = doc.add_simple_font(inter.clone())?;
    let name = page.add_font(doc.font_object(simple)?);
    let text = doc.shape(simple, "Words that are far apart, with Ω and Ж")?;
    page.content()
        .save()
        .begin_text()
        .font(&name, 14.0)
        .word_spacing(9.0)
        .move_text(60.0, y)
        .show(&text)
        .end_text()
        .restore();
    y -= 36.0;

    // The boxes of the test font make visible how the shapes of letters
    // depend on their neighbours.
    let type1 = doc.add_simple_font(Font::parse(read("TelcharTestType1.pfb")?)?)?;
    let layout = doc.add_font(read("TelcharTestLayout.ttf")?)?;
    for (font, text) in [(type1, "ÉIEIO"), (layout, "affi baba"), (layout, "بببلا با")] {
        let shaped = doc.shape_with(font, text, &Shaping::default())?;
        y = line(&mut page, doc.font_object(font)?, 24.0, y, &shaped);
    }

    // Marks have the places that the font defines for them: also two above each
    // other, and on letters for which there is no glyph with the mark.
    let text = doc.shape_with(regular, "x\u{301} q\u{323} M\u{302}\u{301} T\u{308}o", &Shaping::default())?;
    y = line(&mut page, doc.font_object(regular)?, 24.0, y, &text);
    let marks = doc.add_font(read("TelcharTestMarks.ttf")?)?;
    for text in ["x\u{301}\u{323}\u{302} ab\u{301}", "بَب لَا"] {
        let shaped = doc.shape_with(marks, text, &Shaping::default())?;
        y = line(&mut page, doc.font_object(marks)?, 24.0, y, &shaped);
    }

    doc.add_page(page)?;
    let out = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/typography.pdf");
    std::fs::write(out, doc.finish()?)?;
    println!("wrote {out}");
    Ok(())
}
