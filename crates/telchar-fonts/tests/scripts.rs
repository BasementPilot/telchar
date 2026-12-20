//! Variation selectors, single Korean letters, Syriac, Mongolian, and marks in
//! vertical text, with generated fonts. `tools/verify_syllables.py` compares
//! real fonts with HarfBuzz.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_fonts::{Font, Placement, Shaping};
use telchar_syntax::ErrorKind;

/// Names of the glyphs after those that have characters.
const FORMS: [&str; 19] = [
    "smile.emoji",
    "kudzu.old",
    "kL.l",
    "pL.l",
    "aV.v",
    "kT.t",
    "alaph.fina",
    "alaph.med2",
    "alaph.fin2",
    "alaph.fin3",
    "beth.init",
    "beth.medi",
    "beth.fina",
    "dalath.fina",
    "mA.init",
    "mA.fina",
    "mA.fina.alt",
    "mBa.init",
    "mBa.medi",
];

fn font(name: &str) -> Font {
    let path = format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
    Font::parse(std::fs::read(path).unwrap()).unwrap()
}

/// The glyphs of a text: their names, or the characters as numbers.
fn glyphs(text: &str) -> String {
    let font = font("TelcharTestScripts.ttf");
    let first = font.num_glyphs() - FORMS.len() as u16;
    let name = |g: u16| match g.checked_sub(first) {
        Some(i) => FORMS[usize::from(i)].to_owned(),
        None => format!("{:X}", font.cmap().iter().find(|(_, other)| **other == g).unwrap().0),
    };
    let run = font.shape(text, &Shaping::default()).unwrap();
    let covered: String = run.clusters.iter().map(|c| &text[c.text.clone()]).collect();
    assert_eq!(covered, text, "the clusters cover the text");
    run.clusters.into_iter().flat_map(|c| c.glyphs).map(name).collect::<Vec<_>>().join(" ")
}

#[test]
fn variation_selectors() {
    let font = font("TelcharTestScripts.ttf");
    let usual = font.glyph_index('\u{845B}');
    assert_eq!(font.variant_glyph('\u{845B}', '\u{E0101}'), usual);
    assert_eq!(font.variant_glyph('\u{845B}', '\u{E0102}'), None);
    assert_eq!(font.variant_glyph('x', '\u{E0100}'), None);
    assert!(font.variant_glyph('\u{845B}', '\u{E0100}').is_some_and(|g| Some(g) != usual));
    for (text, expected) in [
        ("\u{845B}\u{E0100}", "kudzu.old"),
        ("\u{845B}\u{E0101}", "845B"),
        // A form that the font does not know looks as usual (23.4 of the
        // Unicode Standard).
        ("\u{845B}\u{E0102}", "845B"),
        ("\u{263A}\u{FE0F}\u{263A}", "smile.emoji 263A"),
        ("\u{263A}\u{FE0E}", "263A"),
        ("\u{FE0F}\u{263A}", "263A"),
    ] {
        let found = glyphs(text);
        // What is not shown has an empty glyph or none.
        let found: Vec<&str> = found.split(' ').filter(|g| *g != "20").collect();
        assert_eq!(found.join(" "), expected, "{text:?}");
    }
}

#[test]
fn korean_letters() {
    // A syllable that the font has.
    assert_eq!(glyphs("\u{1100}\u{1161}"), "AC00");
    assert_eq!(glyphs("\u{AC00}"), "AC00");
    // With a letter below, it has only the single forms.
    assert_eq!(glyphs("\u{1100}\u{1161}\u{11A8}"), "kL.l aV.v kT.t");
    assert_eq!(glyphs("\u{AC00}\u{11A8}"), "kL.l aV.v kT.t");
    assert_eq!(glyphs("\u{AC01}"), "kL.l aV.v kT.t");
    // A letter of old texts.
    assert_eq!(glyphs("\u{1140}\u{1161}"), "pL.l aV.v");
    // The mark for the tone stands on the left.
    assert_eq!(glyphs("\u{1140}\u{1161}\u{302E}"), "302E pL.l aV.v");
    // Other fonts have no forms that fit together.
    let error = font("TelcharTestScripts.ttf").shape("\u{AC02}", &Shaping::default()).unwrap_err();
    assert!(error.to_string().contains("U+AC02"), "{error}");
}

#[test]
fn syriac() {
    let (alaph, beth, dalath) = ("\u{710}", "\u{712}", "\u{715}");
    for (letters, expected) in [
        ([beth, beth, beth].as_slice(), "beth.init beth.medi beth.fina"),
        (&[beth, dalath], "beth.init dalath.fina"),
        // Alaph after a letter that joins it, at the end and before others.
        (&[beth, alaph], "beth.init alaph.fina"),
        (&[beth, alaph, beth], "beth.init alaph.med2 712"),
        // After letters that do not join it.
        (&[dalath, alaph], "715 alaph.fin3"),
        (&[alaph, alaph], "710 alaph.fin2"),
        (&[alaph], "710"),
        (&[alaph, beth], "710 712"),
    ] {
        assert_eq!(glyphs(&letters.concat()), expected);
    }
}

#[test]
fn mongolian() {
    assert_eq!(glyphs("\u{182A}\u{1820}"), "mBa.init mA.fina");
    assert_eq!(glyphs("\u{182A}\u{182A}\u{1820}"), "mBa.init mBa.medi mA.fina");
    // The selector chooses another form of the last letter.
    assert_eq!(glyphs("\u{182A}\u{1820}\u{180B}"), "mBa.init mA.fina.alt");
}

#[test]
fn letters_that_look_like_others() {
    // The letter for a long a is one character; with the sign it would look
    // the same.
    assert_eq!(glyphs("\u{11013}\u{11038}"), "11013 11038");
    assert_eq!(glyphs("\u{11005}\u{11038}"), "11005 25CC 11038");
    assert_eq!(glyphs("\u{11038}"), "25CC 11038");
}

#[test]
fn korean_needs_forms() {
    // This font has no letters of Korea at all.
    let error = font("TelcharTestMarks.ttf").shape("\u{1100}\u{1161}", &Shaping::default()).unwrap_err();
    assert!(matches!(error.kind, ErrorKind::InvalidContent | ErrorKind::Unsupported(_)));
}

/// Where the glyphs are drawn: in horizontal text from the pen, in vertical
/// text from the pen less the position vector.
fn places(font: &Font, text: &str, vertical: bool) -> Vec<(i32, i32)> {
    let run = font.shape(text, &Shaping { vertical, ..Shaping::default() }).unwrap();
    let mut pen = 0;
    let mut out = Vec::new();
    for (glyph, at) in run.clusters.iter().flat_map(|c| c.glyphs.iter().zip(&c.placements)) {
        let Placement { advance, x, y, .. } = *at;
        if vertical {
            let origin = i32::from(font.vertical_origin(*glyph).unwrap());
            out.push((x - i32::from(font.advance(*glyph)) / 2, y - pen - origin));
        } else {
            out.push((pen + x, y));
        }
        pen += advance;
    }
    out
}

#[test]
fn marks_in_vertical_text() {
    let font = font("TelcharTestMarks.ttf");
    // Below, above, two marks above each other, and a mark after it.
    for text in ["x\u{323}", "x\u{301}", "b\u{302}\u{301}", "x\u{323}\u{302}\u{301}"] {
        let (across, down) = (places(&font, text, false), places(&font, text, true));
        assert_eq!(across.len(), text.chars().count());
        for (a, d) in across.iter().zip(&down) {
            let from_letter = |list: &[(i32, i32)], at: &(i32, i32)| (at.0 - list[0].0, at.1 - list[0].1);
            assert_eq!(from_letter(&across, a), from_letter(&down, d), "{text:?}");
        }
    }
    // The next letter is as far down as without the mark.
    let height = |text: &str| places(&font, text, true).last().unwrap().1;
    assert_eq!(height("xa"), height("x\u{301}\u{302}a"));
    // Kerning of horizontal text moves nothing.
    assert_eq!(places(&font, "Vx\u{301}", true)[0].0, places(&font, "x\u{301}", true)[0].0);
}
