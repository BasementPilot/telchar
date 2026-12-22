//! Places of glyphs with the generated font for marks (confirmed with
//! HarfBuzz by `tools/verify_shaping.py`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_fonts::{Font, Shaping};
use telchar_syntax::ErrorKind;

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn marks() -> Font {
    Font::parse(data("TelcharTestMarks.ttf")).unwrap()
}

/// The places of the glyphs from the left end of the line, in the order of the
/// text, and the width of the line.
fn places(font: &Font, text: &str, shaping: &Shaping) -> (Vec<(i32, i32)>, i32) {
    let run = font.shape(text, shaping).unwrap();
    let mut glyphs: Vec<_> = run.clusters.iter().flat_map(|c| c.placements.clone()).collect();
    assert_eq!(glyphs.len(), run.clusters.iter().map(|c| c.glyphs.len()).sum::<usize>());
    if run.right_to_left {
        glyphs.reverse();
    }
    let mut pen = 0;
    let mut places = Vec::new();
    for glyph in glyphs {
        places.push((pen + glyph.x, glyph.y));
        pen += glyph.advance;
    }
    if run.right_to_left {
        places.reverse();
    }
    (places, pen)
}

fn placed(text: &str) -> (Vec<(i32, i32)>, i32) {
    places(&marks(), text, &Shaping::default())
}

/// The parts of the text and the number of glyphs for each.
fn clusters(text: &str) -> Vec<(String, usize)> {
    let run = marks().shape(text, &Shaping::default()).unwrap();
    run.clusters.iter().map(|c| (text[c.text.clone()].to_owned(), c.glyphs.len())).collect()
}

#[test]
fn marks_on_letters() {
    // Each letter is 500 wide, and marks take no room. The anchors are at
    // (200, 700) on x and (100, 500) on the mark.
    assert_eq!(placed("x\u{301}x"), (vec![(0, 0), (100, 200), (500, 0)], 1000));
    assert_eq!(placed("xx\u{323}").0[2], (500 + 300 - 100, -50 - 600));
    let run = marks().shape("x\u{301}x", &Shaping::default()).unwrap();
    let attached: Vec<bool> = run.clusters.iter().map(|c| c.placements[0].is_attached).collect();
    assert_eq!(attached, [false, true, false]);
    // A mark without a letter, or after one without anchors, has no place.
    assert_eq!(placed("\u{301}x"), (vec![(0, 0), (0, 0)], 500));
    assert_eq!(placed("x \u{301}").0[2], (1000, 0));
}

#[test]
fn glyphs_from_left_to_right() {
    let font = marks();
    // From left to right, the order is that of the text.
    let run = font.shape("x\u{301}x", &Shaping::default()).unwrap();
    let glyphs = run.left_to_right();
    assert_eq!(glyphs.iter().map(|g| (g.x, g.y)).collect::<Vec<_>>(), [(0, 0), (100, 200), (500, 0)]);
    assert_eq!(glyphs.iter().map(|g| g.text.clone()).collect::<Vec<_>>(), [0..1, 1..3, 3..4]);
    assert_eq!(glyphs.iter().map(|g| g.is_attached).collect::<Vec<_>>(), [false, true, false]);
    // From right to left, the glyphs within a cluster are turned around, too.
    for text in ["\u{5E9}\u{5B8}\u{5C1}\u{5E9}", "\u{628}\u{651}\u{64E}\u{628}\u{650}", "\u{644}\u{64E}\u{627}\u{628}"]
    {
        let run = font.shape(text, &Shaping::default()).unwrap();
        let mut glyphs = run.left_to_right();
        assert_eq!(glyphs.iter().map(|g| g.advance).sum::<i32>(), placed(text).1, "{text}");
        glyphs.reverse();
        assert_eq!(glyphs.iter().map(|g| (g.x, g.y)).collect::<Vec<_>>(), placed(text).0, "{text}");
        let in_text: Vec<u16> = run.clusters.iter().flat_map(|c| c.glyphs.clone()).collect();
        assert_eq!(glyphs.iter().map(|g| g.glyph).collect::<Vec<_>>(), in_text, "{text}");
        // Each byte of the text belongs to a glyph, and the ranges are in order.
        let mut end = 0;
        for glyph in &glyphs {
            assert!(glyph.text.start <= end && glyph.text.end >= end, "{text}: {:?}", glyph.text);
            end = glyph.text.end;
        }
        assert_eq!(end, text.len());
    }
    assert!(font.shape("", &Shaping::default()).unwrap().left_to_right().is_empty());
}

#[test]
fn marks_on_marks() {
    // The second one is (10, 120) away from the first.
    assert_eq!(placed("x\u{301}\u{302}").0, [(0, 0), (100, 200), (110, 320)]);
    assert_eq!(placed("x\u{301}\u{301}\u{302}").0[3], (120, 440));
    // Those below come first, and neither group sees the other.
    assert_eq!(placed("x\u{301}\u{323}\u{302}").0, [(0, 0), (200, -650), (100, 200), (110, 320)]);
    assert_eq!(clusters("x\u{301}\u{323}"), [("x".to_owned(), 1), ("\u{301}\u{323}".to_owned(), 2)]);
    assert_eq!(clusters("x\u{323}\u{301}").len(), 3);
    let alone = Shaping::default().with_feature(b"mkmk", 0);
    assert_eq!(places(&marks(), "x\u{301}\u{302}", &alone).0[2], (100, 200));
}

#[test]
fn marks_on_ligatures() {
    // Each mark is on the part that it follows.
    assert_eq!(placed("ab\u{301}"), (vec![(0, 0), (650, -40)], 1000));
    assert_eq!(placed("a\u{301}b"), (vec![(0, 0), (150, -50)], 1000));
    assert_eq!(placed("a\u{301}b\u{301}\u{302}").0, [(0, 0), (150, -50), (650, -40), (660, 80)]);
    // From right to left: the first part is on the right.
    assert_eq!(placed("ل\u{64E}ا"), (vec![(0, 0), (300, -50)], 500));
    assert_eq!(placed("لا\u{64E}"), (vec![(0, 0), (0, -30)], 500));
    // There is no anchor for this mark.
    assert_eq!(placed("لا\u{650}").0[1].1, 0);
}

#[test]
fn letters_and_marks_that_the_font_changes() {
    // The font divides the d, and the mark has a place now.
    assert_eq!(placed("d"), (vec![(0, 0), (150, -50)], 500));
    assert_eq!(placed("d\u{302}").0, [(0, 0), (150, -50), (160, 70)]);
    assert_eq!(clusters("dx"), [("d".to_owned(), 2), ("x".to_owned(), 1)]);
    // A composed letter is better; a character that the font does not have is
    // divided.
    assert_eq!(clusters("e\u{301}"), [("e\u{301}".to_owned(), 1)]);
    assert_eq!(placed("ḅ").0, placed("b\u{323}").0);
    assert_eq!(placed("ế").0, placed("e\u{302}\u{301}").0);
    let error = marks().shape("ç", &Shaping::default()).unwrap_err();
    assert!(error.kind == ErrorKind::InvalidContent && error.message.contains("U+00E7"));
}

#[test]
fn order_of_marks() {
    // The shadda comes before the vowel, as the rule of the font expects, also
    // in the canonical order of Unicode.
    for text in ["ب\u{651}\u{64E}", "ب\u{64E}\u{651}"] {
        assert_eq!(clusters(text).last().unwrap().1, 1, "{text}");
        assert_eq!(placed(text).0, [(0, 0), (160, -20)]);
    }
    // The dot of the shin is nearer to the letter than the vowel.
    let run = marks().shape("ש\u{5B8}\u{5C1}", &Shaping::default()).unwrap();
    let glyphs: Vec<u16> = run.clusters.iter().flat_map(|c| c.glyphs.clone()).collect();
    let font = marks();
    assert_eq!(glyphs, ['ש', '\u{5C1}', '\u{5B8}'].map(|c| font.glyph_index(c).unwrap()));
    // The Thai vowel has a ring above the letter, below the tone mark.
    let run = font.shape("น\u{E49}\u{E33}", &Shaping::default()).unwrap();
    let glyphs: Vec<u16> = run.clusters.iter().flat_map(|c| c.glyphs.clone()).collect();
    assert_eq!(glyphs, ['น', '\u{E4D}', '\u{E49}', '\u{E32}'].map(|c| font.glyph_index(c).unwrap()));
    assert_eq!(placed("น\u{E49}\u{E33}"), (vec![(0, 0), (160, -20), (170, 100), (500, 0)], 1000));
    assert_eq!(clusters("น\u{E33}"), [("น".to_owned(), 1), ("\u{E33}".to_owned(), 2)]);
}

#[test]
fn characters_of_glyphs() {
    let characters = |text: &str| {
        let run = marks().shape(text, &Shaping::default()).unwrap();
        run.clusters.into_iter().flat_map(|c| c.characters).collect::<Vec<String>>()
    };
    // Each mark has its own, in an order that is equivalent.
    assert_eq!(characters("x\u{301}\u{323}"), ["x", "\u{323}", "\u{301}"]);
    assert_eq!(characters("d\u{301}"), ["d", "", "\u{301}"]);
    // The mark is in the middle of the ligature, and not after it.
    assert_eq!(characters("ل\u{64E}ا"), ["ل\u{64E}ا", ""]);
    assert_eq!(characters("a\u{301}b\u{323}"), ["a\u{301}b", "", "\u{323}"]);
}

#[test]
fn cursive_letters() {
    // The entry of noon is at (480, 100), its exit at (20, 0). The last letter
    // is on the baseline, and the others are higher.
    let (places, width) = placed("ننن");
    assert_eq!(places, [(920, 200), (460, 100), (0, 0)]);
    assert_eq!(width, 1420);
    // Marks go up with their letters.
    let (places, _) = placed("ن\u{64E}ن");
    assert_eq!(places, [(460, 100), (460 + 160, 100 - 20), (0, 0)]);
    // Without the feature, letters are side by side.
    let plain = Shaping::default().with_feature(b"curs", 0);
    assert_eq!(self::places(&marks(), "نن", &plain), (vec![(500, 0), (0, 0)], 1000));
}

#[test]
fn kerning() {
    // Pairs of glyphs come before pairs of classes, and marks are between.
    assert_eq!(placed("Vo"), (vec![(0, 0), (420, 0)], 920));
    assert_eq!(placed("V\u{301}o"), (vec![(0, 0), (150, -50), (420, 0)], 920));
    assert_eq!(placed("Vx"), (vec![(0, 0), (460, 0)], 960));
    // A context that lowers the second letter.
    assert_eq!(placed("bo").0, [(0, 0), (500, -30)]);
    assert_eq!(placed("bo\u{301}").0[2], (650, -80));
    // From right to left, reh moves to the left, toward the next letter.
    assert_eq!(placed("رب"), (vec![(440, 0), (0, 0)], 940));
    let plain = Shaping::default().with_feature(b"kern", 0);
    assert_eq!(places(&marks(), "V\u{301}o", &plain), (vec![(0, 0), (150, -50), (500, 0)], 1000));
}

#[test]
fn fonts_with_other_rules() {
    // Anchors vary like the outlines.
    for name in ["TelcharTestVF.ttf", "TelcharTestVF.otf"] {
        let font = Font::parse(data(name)).unwrap();
        let ring = |font: &Font| places(font, "O\u{2DA}", &Shaping::default()).0[1];
        assert_eq!(ring(&font), (170, 280), "{name}");
        assert_eq!(ring(&font.instance(&[(*b"wght", 900.0)]).unwrap()), (170, 420), "{name}");
        assert_eq!(ring(&font.instance(&[(*b"wdth", 50.0)]).unwrap()), (-5, 280), "{name}");
    }
    // Without rules for marks, they keep their own metrics.
    let font = Font::parse(data("TelcharTestCFF.otf")).unwrap();
    let run = font.shape("AB", &Shaping::default()).unwrap();
    let advance = |c| i32::from(font.advance(font.glyph_index(c).unwrap()));
    assert_eq!(run.clusters[1].placements[0].advance, advance('B'));
    // In vertical text, too.
    let vertical = Shaping { vertical: true, ..Shaping::default() };
    let run = font.shape("AB", &vertical).unwrap();
    assert!(run.clusters.iter().all(|c| (c.placements[0].x, c.placements[0].y) == (0, 0)));
}

/// Sets each byte of the rules to other values. No text may then lead to a
/// panic or go on for ever.
#[test]
fn damaged_rules_do_not_crash() {
    let original = data("TelcharTestMarks.ttf");
    let font = marks();
    for tag in [b"GPOS", b"GDEF"] {
        let table = font.tables().find(|t| &t.tag == tag).unwrap();
        for at in table.offset..table.offset + table.length {
            for value in [0, 1, 0x7F, 0xFF] {
                let mut bytes = original.clone();
                bytes[at] = value;
                if let Ok(font) = Font::parse(bytes) {
                    for text in ["a\u{301}b\u{301}\u{302}x\u{323} Vobo", "ننيى رب لا\u{64E}\u{651}"] {
                        let _ = font.shape(text, &Shaping::default());
                    }
                }
            }
        }
    }
}
