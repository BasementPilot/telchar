#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Glyphs with colours: `COLR` of both versions, `sbix` and `CBDT`. The fonts
//! come from `tools/make_font_fixtures.py`.

use telchar_fonts::Font;
use telchar_fonts::color::{ColorGlyph, ColorLine, Composite, Extend, GlyphColor, Paint, PictureEdge};
use telchar_syntax::ErrorKind;

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn font() -> Font {
    Font::parse(data("TelcharTestColor.ttf")).unwrap()
}

fn paint(font: &Font, c: char) -> Paint {
    match font.color_glyph(font.glyph_index(c).unwrap()).unwrap() {
        Some(ColorGlyph::Painted { paint, .. }) => paint,
        other => panic!("{other:?}"),
    }
}

/// What a glyph is filled with.
fn filling(font: &Font, c: char) -> Paint {
    let Paint::Glyph { glyph, paint } = paint(font, c) else { panic!() };
    assert_eq!(Some(glyph), font.glyph_index('a'));
    *paint
}

const RED: GlyphColor = GlyphColor { rgb: Some([255, 0, 0]), alpha: 1.0 };
const GREEN: GlyphColor = GlyphColor { rgb: Some([0, 153, 0]), alpha: 1.0 };
const YELLOW: GlyphColor = GlyphColor { rgb: Some([255, 204, 0]), alpha: 1.0 };
const BLUE: GlyphColor = GlyphColor { rgb: Some([0, 0, 255]), alpha: 1.0 };

#[test]
fn layers_of_version_0() {
    let font = font();
    assert!(font.has_color() && !font.has_only_pictures());
    let Paint::Layers(layers) = paint(&font, 'A') else { panic!() };
    let colors: Vec<Paint> = layers
        .into_iter()
        .map(|layer| if let Paint::Glyph { paint, .. } = layer { *paint } else { panic!() })
        .collect();
    // The second one has the colour of the text.
    assert_eq!(colors, [Paint::Solid(RED), Paint::Solid(GlyphColor { rgb: None, alpha: 1.0 })]);
}

#[test]
fn colors_and_gradients() {
    let font = font();
    assert_eq!(filling(&font, 'B'), Paint::Solid(GREEN));
    let stops = vec![(0.0, RED), (0.5, YELLOW), (1.0, BLUE)];
    let line = |extend| ColorLine { extend, stops: stops.clone() };
    let expected = Paint::Linear { line: line(Extend::Pad), from: [100.0, 0.0], to: [800.0, 0.0] };
    assert_eq!(filling(&font, 'C'), expected);
    let Paint::Linear { line: repeated, .. } = filling(&font, 'D') else { panic!() };
    assert_eq!(repeated, line(Extend::Repeat));
    // The third point turns the gradient: at right angles to the line to it.
    let Paint::Linear { from: [100.0, 0.0], to: [x, y], .. } = filling(&font, 'F') else { panic!() };
    assert!(((x - 100.0) * 400.0 + y * 700.0).abs() < 1e-6, "{x} {y}");
    assert!((x - 800.0).abs() > 1.0);
    let Paint::Radial { from, to, .. } = filling(&font, 'J') else { panic!() };
    assert_eq!((from, to), ([250.0, 350.0, 150.0], [650.0, 350.0, 50.0]));
    let Paint::Sweep { center, angles, .. } = filling(&font, 'L') else { panic!() };
    assert_eq!(center, [450.0, 350.0]);
    assert!((angles[0] - 45.0).abs() < 0.02 && (angles[1] - 135.0).abs() < 0.02, "{angles:?}");
}

#[test]
fn matrices_and_other_glyphs() {
    let font = font();
    let Paint::Layers(layers) = paint(&font, 'R') else { panic!() };
    let matrices: Vec<[f64; 6]> = layers
        .iter()
        .map(|layer| if let Paint::Transformed { matrix, .. } = layer { *matrix } else { panic!() })
        .collect();
    assert_eq!(matrices[0], [1.0, 0.0, 0.0, 1.0, -200.0, 200.0]);
    // Around the centre (450, 350), which stays where it is.
    for [a, b, c, d, e, f] in &matrices[1..] {
        assert!((a * 450.0 + c * 350.0 + e - 450.0).abs() < 1e-6);
        assert!((b * 450.0 + d * 350.0 + f - 350.0).abs() < 1e-6);
    }
    assert!((matrices[2][0] - 30f64.to_radians().cos()).abs() < 1e-3 && matrices[2][1] > 0.0);
    // V is C with half of the size.
    let Paint::Transformed { matrix, paint: inner } = paint(&font, 'V') else { panic!() };
    assert_eq!(matrix, [0.5, 0.0, 0.0, 0.5, 0.0, 0.0]);
    assert_eq!(*inner, paint(&font, 'C'));
    // A glyph can have limits.
    let Some(ColorGlyph::Painted { bounds, .. }) = font.color_glyph(font.glyph_index('Z').unwrap()).unwrap() else {
        panic!()
    };
    assert_eq!(bounds, Some([200.0, 100.0, 700.0, 600.0]));
}

#[test]
fn all_ways_to_combine() {
    let font = font();
    let mode = |i: u32| {
        let Paint::Composite { mode, .. } = paint(&font, char::from_u32(0xE000 + i).unwrap()) else { panic!() };
        mode
    };
    assert_eq!((mode(0), mode(3), mode(12)), (Composite::Clear, Composite::SourceOver, Composite::Plus));
    assert_eq!((mode(23), mode(27)), (Composite::Multiply, Composite::Luminosity));
    let all: std::collections::HashSet<String> = (0..28).map(|i| format!("{:?}", mode(i))).collect();
    assert_eq!(all.len(), 28);
}

#[test]
fn instances_of_variable_fonts() {
    let alpha = |font: &Font| {
        let text = format!("{:?}", paint(font, 'W'));
        let at = text.rfind("alpha: ").unwrap() + 7;
        text[at..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>().parse::<f64>().unwrap()
    };
    let end = |font: &Font| {
        let Paint::Linear { to, .. } = filling(font, 'X') else { panic!() };
        to[0]
    };
    let regular = font();
    let bold = regular.instance(&[(*b"wght", 900.0)]).unwrap();
    let between = regular.instance(&[(*b"wght", 650.0)]).unwrap();
    assert_eq!([alpha(&regular), alpha(&between), alpha(&bold)], [1.0, 0.625, 0.25]);
    // The other points are moved a little, too.
    for (font, expected) in [(&regular, 400.0), (&between, 550.0), (&bold, 700.0)] {
        assert!((end(font) - expected).abs() < 5.0, "{}", end(font));
    }
}

#[test]
fn pictures() {
    for (name, only) in [("TelcharTestSbix.ttf", false), ("TelcharTestStrikes.ttf", true)] {
        let font = Font::parse(data(name)).unwrap();
        assert!(font.has_color());
        assert_eq!(font.has_only_pictures(), only, "{name}");
        let picture = |c: char| match font.color_glyph(font.glyph_index(c).unwrap()).unwrap() {
            Some(ColorGlyph::Picture(picture)) => Some(picture),
            None => None,
            other => panic!("{other:?}"),
        };
        let a = picture('A').unwrap();
        assert!(a.data.starts_with(b"\x89PNG"));
        // The largest one: 20 pixels for 1000 units.
        // In sbix, from the lower left corner of the outline: (100, 50).
        let (left, edge) = if only { (50.0, PictureEdge::Top(900.0)) } else { (50.0, PictureEdge::Bottom(-50.0)) };
        assert_eq!((a.pixel, a.left, a.edge), ([50.0; 2], left, edge), "{name}");
        // In the other format, or the name of the first glyph, without an outline.
        let b = picture('B').unwrap();
        assert_eq!((b.data, b.left), (a.data, if only { 50.0 } else { -50.0 }));
        assert!(picture('C').is_none());
    }
}

#[test]
fn svg_images() {
    let font = Font::parse(data("TelcharTestSvg.ttf")).unwrap();
    assert!(font.has_color() && !font.has_only_pictures());
    let image = |c: char| match font.color_glyph(font.glyph_index(c).unwrap()).unwrap() {
        Some(ColorGlyph::Svg(image)) => Some(image),
        None => None,
        other => panic!("{other:?}"),
    };
    let (a, d, e) = (image('A').unwrap(), image('D').unwrap(), image('E').unwrap());
    assert!(a == d && a.number == 0 && a.document.starts_with(&[0x1F, 0x8B]));
    assert!(e.number == 1 && e.document.starts_with(b"<svg"));
    assert_eq!(a.palette.len(), 2);
    assert_eq!(a.palette[0].rgb, Some([26, 128, 230]));
    assert!(image('a').is_none());
    // A document outside the table.
    let mut bytes = data("TelcharTestSvg.ttf").to_vec();
    let at = place(&bytes, b"SVG ").start + 10 + 2 + 4;
    bytes[at] = 0x7F;
    let font = Font::parse(bytes).unwrap();
    assert!(font.color_glyph(font.glyph_index('A').unwrap()).is_err());
}

#[test]
fn fonts_without_colors() {
    let font = Font::parse(data("Inter-Regular.ttf")).unwrap();
    assert!(!font.has_color() && !font.has_only_pictures());
    assert_eq!(font.color_glyph(font.glyph_index('A').unwrap()).unwrap(), None);
    // A letter of a font with colours that has none itself.
    let font = self::font();
    assert_eq!(font.color_glyph(font.glyph_index('a').unwrap()).unwrap(), None);
}

/// Where a table is in a font file.
fn place(data: &[u8], tag: &[u8; 4]) -> std::ops::Range<usize> {
    let record = data[12..].chunks(16).find(|record| record.starts_with(tag)).unwrap();
    let number = |at: usize| u32::from_be_bytes(record[at..at + 4].try_into().unwrap()) as usize;
    number(8)..number(8) + number(12)
}

#[test]
fn damaged_tables_give_errors() {
    let tables: [(&str, &[[u8; 4]]); 3] = [
        ("TelcharTestColor.ttf", &[*b"COLR", *b"CPAL"]),
        ("TelcharTestSbix.ttf", &[*b"sbix"]),
        ("TelcharTestStrikes.ttf", &[*b"CBLC", *b"CBDT"]),
    ];
    let mut errors = 0;
    for (name, tags) in tables {
        let original = data(name);
        for tag in tags {
            for at in place(&original, tag) {
                for value in [0x00, 0xFF, original[at] ^ 1] {
                    let mut damaged = original.clone();
                    damaged[at] = value;
                    // No crash, no endless loop.
                    let Ok(font) = Font::parse(damaged) else { continue };
                    errors += (0..font.num_glyphs()).filter(|glyph| font.color_glyph(*glyph).is_err()).count();
                }
            }
        }
    }
    assert!(errors > 100, "{errors}");
}

#[test]
fn glyphs_that_contain_themselves() {
    let mut bytes = data("TelcharTestColor.ttf");
    let font = Font::parse(bytes.clone()).unwrap();
    let (v, c) = (font.glyph_index('V').unwrap(), font.glyph_index('C').unwrap());
    // PaintColrGlyph of C, the format 11, becomes one of V itself.
    let colr = place(&bytes, b"COLR");
    let mut wanted = vec![11];
    wanted.extend(c.to_be_bytes());
    let at = colr.start + bytes[colr].windows(3).position(|w| w == wanted).unwrap() + 1;
    bytes[at..at + 2].copy_from_slice(&v.to_be_bytes());
    let error = Font::parse(bytes).unwrap().color_glyph(v).unwrap_err();
    assert!(!matches!(error.kind, ErrorKind::Unsupported(_)), "{error:?}");
}
