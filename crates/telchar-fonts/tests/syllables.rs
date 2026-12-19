//! Scripts in which letters change places, with a generated font (expected
//! glyphs confirmed with HarfBuzz by `tools/verify_shaping.py`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_fonts::{Font, Shaping};
use telchar_syntax::ErrorKind;

/// The last glyphs, of which those with a `?` have characters.
const LAST: &str = "dKa_dSsa dKa.half dTa.half dI.wide dKa_dRa bKa.half bE.first kRo.sub mMedialRa.wide dTa_dTa \
    jTa.init jTa.medi jTa.fina \
    ? ? ? ? ? ? ? ? ? ? ? ? ? ? ? dReph bReph bRa.sub kKa.sub mKinzi mKa.sub sReph sRa.sub jTa.sub";

fn data() -> Vec<u8> {
    let folder = env!("CARGO_MANIFEST_DIR");
    std::fs::read(format!("{folder}/../../tests/fixtures/fonts/TelcharTestSyllables.ttf")).unwrap()
}

fn font() -> Font {
    Font::parse(data()).unwrap()
}

/// Code points and names of glyphs in the order in which they are shown.
fn glyphs(text: &str) -> String {
    let font = font();
    let names: Vec<&str> = LAST.split(' ').filter(|n| !n.is_empty()).collect();
    let first = usize::from(font.num_glyphs()) - names.len();
    let name = |g: u16| {
        let code = font.cmap().iter().find(|(_, other)| **other == g).map(|(c, _)| format!("{c:04X}"));
        code.unwrap_or_else(|| names[usize::from(g) - first].to_owned())
    };
    let run = font.shape(text, &Shaping::default()).unwrap();
    let mut end = 0;
    for cluster in &run.clusters {
        assert_eq!(cluster.text.start, end, "the clusters of {text} cover the text");
        end = cluster.text.end;
    }
    assert_eq!(end, text.len());
    run.clusters.iter().flat_map(|c| &c.glyphs).map(|g| name(*g)).collect::<Vec<_>>().join(" ")
}

#[track_caller]
fn check(texts: &[(&str, &str)]) {
    for (text, expected) in texts {
        assert_eq!(glyphs(text), *expected, "{}", text.escape_unicode());
    }
}

#[test]
fn vowels_move_before_the_letter() {
    check(&[
        ("\u{915}\u{93F}", "093F 0915"),
        ("\u{915}\u{93C}\u{93F}", "093F 0915 093C"),
        ("\u{915}\u{915}\u{93F}\u{915}", "0915 093F 0915 0915"),
        ("\u{1000}\u{1031}", "1031 1000"),
        ("\u{A98F}\u{A9BA}", "A9BA A98F"),
        // Before all letters that are joined, except after a virama that shows.
        ("\u{A98F}\u{A9C0}\u{A9A0}\u{A9BA}", "A9BA A98F jTa.sub"),
        ("\u{A98F}\u{A9C0}\u{A98F}\u{A9BA}", "A98F A9C0 A9BA A98F"),
        ("\u{924}\u{94D}\u{915}\u{93F}", "dI.wide dTa.half 0915"),
        // Vowels after the letter, and letters for vowels, stay.
        ("\u{915}\u{940}", "0915 0940"),
        ("\u{905}\u{93F}", "093F 0905"),
    ]);
}

#[test]
fn vowels_around_the_letter_are_divided() {
    check(&[
        ("\u{995}\u{9CB}", "bE.first 0995 09BE"),
        ("\u{995}\u{995}\u{9CB}", "0995 09C7 0995 09BE"),
        ("\u{1780}\u{17C4}", "17C1 1780 17C4"),
        ("\u{D9A}\u{DDC}", "0DD9 0D9A 0DCF"),
        ("\u{A98F}\u{A9BA}\u{A9B4}", "A9BA A98F A9B4"),
    ]);
}

#[test]
fn letters_are_joined() {
    check(&[
        ("\u{915}\u{94D}\u{937}\u{93F}", "093F dKa_dSsa"),
        ("\u{915}\u{94D}\u{930}\u{93F}", "093F dKa_dRa"),
        ("\u{924}\u{94D}\u{924}", "dTa_dTa"),
        ("\u{995}\u{9CD}\u{995}", "bKa.half 0995"),
        ("\u{995}\u{9CD}\u{9B0}\u{9C7}", "bE.first 0995 bRa.sub"),
        ("\u{1780}\u{17D2}\u{1780}", "1780 kKa.sub"),
        // This letter is written before, though it is spoken after.
        ("\u{1780}\u{17D2}\u{179A}\u{17C4}", "17C1 kRo.sub 1780 17C4"),
        ("\u{1000}\u{1039}\u{1000}\u{1031}", "1031 1000 mKa.sub"),
        ("\u{1000}\u{103C}\u{102F}", "mMedialRa.wide 1000 102F"),
        ("\u{1000}\u{103C}\u{1031}", "1031 103C 1000"),
        ("\u{D9A}\u{DCA}\u{200D}\u{DBB}\u{DD9}", "0DD9 0D9A sRa.sub"),
        ("\u{D9A}\u{DCA}\u{D9A}", "0D9A 0DCA 0D9A"),
    ]);
}

#[test]
fn letters_move_above_the_next_one() {
    check(&[
        ("\u{930}\u{94D}\u{915}", "0915 dReph"),
        ("\u{930}\u{94D}\u{915}\u{93F}", "093F 0915 dReph"),
        ("\u{930}\u{94D}\u{915}\u{940}\u{902}", "0915 0940 dReph 0902"),
        ("\u{9B0}\u{9CD}\u{995}\u{9CB}", "bE.first 0995 bReph 09BE"),
        ("\u{1004}\u{103A}\u{1039}\u{1000}\u{1031}", "1031 1000 mKinzi"),
        ("\u{DBB}\u{DCA}\u{200D}\u{D9A}\u{DD9}", "0DD9 0D9A sReph"),
        // There is no next one.
        ("\u{930}\u{94D}", "0930 094D"),
    ]);
}

#[test]
fn forms_depend_on_the_place_in_the_word() {
    check(&[
        ("\u{A9A0} \u{A9A0}", "A9A0 0020 A9A0"),
        ("\u{A9A0}\u{A9A0}\u{A9A0}", "jTa.init jTa.medi jTa.fina"),
        ("\u{A98F}\u{A9A0}\u{A9BA} \u{A9A0}\u{A98F}", "A98F A9BA jTa.fina 0020 jTa.init A98F"),
    ]);
}

#[test]
fn joiners_choose_the_form() {
    check(&[
        ("\u{915}\u{94D}\u{200D}\u{937}", "dKa.half 0937"),
        ("\u{915}\u{94D}\u{200C}\u{937}", "0915 094D 0937"),
        ("\u{930}\u{94D}\u{200D}\u{915}", "0930 094D 0915"),
    ]);
}

#[test]
fn marks_without_a_letter_get_a_circle() {
    check(&[
        ("\u{93F}", "093F 25CC"),
        ("\u{947}\u{915}", "25CC 0947 0915"),
        ("\u{9CB}", "bE.first 25CC 09BE"),
        ("\u{17D2}\u{179A}", "kRo.sub 25CC"),
        ("\u{103A}", "25CC 103A"),
        ("\u{DD9}", "0DD9 25CC"),
        ("\u{A9C0}\u{A9A0}", "25CC jTa.sub"),
        // Looks like another letter, which has a character of its own.
        ("\u{905}\u{93E}", "0905 25CC 093E"),
        ("\u{25CC}\u{93F}", "093F 25CC"),
    ]);
}

#[test]
fn places_follow_the_order() {
    let run = font().shape("\u{930}\u{94D}\u{915}\u{93F}", &Shaping::default()).unwrap();
    assert_eq!(run.clusters.len(), 1);
    let places = &run.clusters[0].placements;
    assert_eq!(places.iter().map(|p| p.advance).sum::<i32>(), 960);
    // The sign is where the anchors meet, though another glyph is before.
    assert_eq!((places[2].x, places[2].y), (-15, -50));
    let run = font().shape("\u{A98F}\u{A9BA}\u{A98F}", &Shaping::default()).unwrap();
    assert_eq!(run.clusters.len(), 2);
    assert_eq!(run.clusters[0].text, 0..6);
}

#[test]
fn what_cannot_be_shown() {
    let font = font();
    let error = |text: &str| font.shape(text, &Shaping::default()).unwrap_err();
    // The font has letters for Tamil and Balinese, but no rules.
    for text in ["\u{B95}\u{BC6}", "\u{1B13}\u{1B3E}"] {
        assert!(matches!(error(text).kind, ErrorKind::Unsupported(_)), "{}", error(text));
        assert!(error(text).to_string().contains("no rules"));
    }
    let two = error("\u{915}\u{93F} \u{1000}\u{1031}").to_string();
    assert!(two.contains("Devanagari and Myanmar"), "{two}");
    assert!(error("\u{916}").to_string().contains("U+0916"));
    // Scripts with other rules, which are not implemented.
    for text in ["\u{710}", "\u{1100}\u{1161}", "\u{A840}", "\u{11013}"] {
        assert!(matches!(error(text).kind, ErrorKind::Unsupported(_)), "{text}");
    }
    // Rules of other scripts do not matter: these letters need none.
    assert_eq!(glyphs(" \u{25CC} "), "0020 25CC 0020");
}

#[test]
fn long_syllables_end() {
    // Without a limit, the time would grow with the square of the length.
    for part in ["\u{915}\u{94D}", "\u{93F}", "\u{1780}\u{17D2}", "\u{1031}", "\u{A98F}\u{A9C0}", "\u{A9BA}"] {
        let text = part.repeat(20_000);
        let run = font().shape(&text, &Shaping::default()).unwrap();
        assert!(run.clusters.iter().map(|c| c.glyphs.len()).sum::<usize>() >= 20_000);
    }
}

#[test]
fn damaged_rules_do_not_crash() {
    let original = data();
    let texts = [
        "\u{930}\u{94D}\u{915}\u{94D}\u{937}\u{93F}\u{902}",
        "\u{9B0}\u{9CD}\u{995}\u{9CB}",
        "\u{1780}\u{17D2}\u{179A}\u{17C4}",
        "\u{1004}\u{103A}\u{1039}\u{1000}\u{103C}\u{102F}",
        "\u{DBB}\u{DCA}\u{200D}\u{D9A}\u{DDC}",
    ];
    let tables = Font::parse(original.clone()).unwrap();
    for text in texts {
        tables.shape(text, &Shaping::default()).unwrap();
    }
    for at in (0..original.len()).step_by(3) {
        for value in [0, 0x7F, 0xFF] {
            let mut damaged = original.clone();
            damaged[at] = value;
            if let Ok(font) = Font::parse(damaged) {
                for text in texts {
                    let _ = font.shape(text, &Shaping::default());
                }
            }
        }
    }
}
