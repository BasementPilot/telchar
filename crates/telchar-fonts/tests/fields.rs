#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Fonts that are embedded before the text is known, and text that needs the
//! rules of a font.

use std::collections::BTreeSet;
use telchar_fonts::{Font, Need, Shaping, bidi, subset, subset_with_layout};
use telchar_syntax::ErrorKind;

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn font(name: &str) -> Font {
    Font::parse(data(name)).unwrap()
}

/// The glyphs of a text.
fn glyphs(font: &Font, text: &str) -> Vec<u16> {
    let run = font.shape(text, &Shaping::default()).unwrap();
    run.clusters.into_iter().flat_map(|cluster| cluster.glyphs).collect()
}

#[test]
fn needs_of_texts() {
    for (text, need) in [
        ("", Need::Nothing),
        ("Größe – 漢字 ไทย Ω", Need::Nothing),
        ("ที่", Need::Marks),
        ("x\u{301}", Need::Marks),
        // Selectors, joiners, colours of skin and flags.
        ("\u{845B}\u{E0100}", Need::Marks),
        ("\u{1F469}\u{200D}\u{1F680}", Need::Marks),
        ("\u{1F44B}\u{1F3FD}", Need::Marks),
        ("\u{1F1E9}\u{1F1EA}", Need::Marks),
        ("\u{1100}\u{1161}", Need::Rules),
        ("ܐ", Need::Rules),
        ("עברית", Need::Order),
        // Forms of letters that are characters of their own.
        ("\u{FE8D}", Need::Order),
        ("a\u{200F}b", Need::Order),
        ("سلام", Need::Rules),
        ("ខ្មែរ", Need::Rules),
        ("abc हिन्दी", Need::Rules),
    ] {
        assert_eq!(Need::of(text), need, "{text}");
    }
}

#[test]
fn texts_have_only_reachable_glyphs() {
    let texts = |characters: &str, length: u32| {
        let characters: Vec<char> = characters.chars().collect();
        let count = characters.len();
        (0..count.pow(length)).map(move |mut number| {
            let mut text = String::new();
            for _ in 0..length {
                text.push(characters[number % count]);
                number /= count;
            }
            text
        })
    };
    for (name, characters, length) in [
        ("TelcharTestLayout.ttf", "\u{627}\u{628}\u{640}\u{644}\u{64E}", 5),
        ("TelcharTestLayout.ttf", "abfilstx", 4),
        ("TelcharTestMarks.ttf", "\u{627}\u{628}\u{644}\u{64E}\u{651}", 4),
        ("TelcharTestMarks.ttf", "\u{E19}\u{E33}\u{E49}", 4),
        ("TelcharTestSyllables.ttf", "\u{915}\u{924}\u{930}\u{937}\u{93F}\u{94D}", 5),
        ("TelcharTestSyllables.ttf", "\u{1000}\u{1004}\u{103A}\u{1039}\u{1031}", 5),
        ("TelcharTestScripts.ttf", "\u{263A}\u{845B}\u{FE0F}\u{E0100}\u{E0101}", 4),
        ("TelcharTestScripts.ttf", "\u{1100}\u{1140}\u{1161}\u{11A8}\u{AC00}", 4),
        ("TelcharTestScripts.ttf", "\u{710}\u{712}\u{715}", 5),
        ("TelcharTestScripts.ttf", "\u{1820}\u{182A}\u{180B}", 5),
    ] {
        let font = font(name);
        let set: BTreeSet<char> = characters.chars().collect();
        let reachable = font.reachable_glyphs(&set).unwrap();
        let kept: BTreeSet<u16> = reachable.keys().copied().collect();
        let part = Font::parse(subset_with_layout(&font, &kept, &set).unwrap()).unwrap();
        for text in texts(characters, length) {
            let glyphs = glyphs(&font, &text);
            assert!(glyphs.iter().all(|glyph| kept.contains(glyph)), "{name} {text:?} {glyphs:?}");
            // The smaller font has the same rules and places.
            let shaping = Shaping::default();
            assert_eq!(part.shape(&text, &shaping).unwrap(), font.shape(&text, &shaping).unwrap(), "{name} {text:?}");
        }
    }
    // Nothing for characters that the font does not have.
    let none = font("TelcharTestLayout.ttf").reachable_glyphs(&['漢'].into()).unwrap();
    assert!(none.is_empty());
}

#[test]
fn characters_of_all_planes() {
    let font = font("Inter-Regular.ttf");
    let set: BTreeSet<char> = "aé".chars().collect();
    let kept = font.reachable_glyphs(&set).unwrap().into_keys().collect();
    let part = Font::parse(subset_with_layout(&font, &kept, &set).unwrap()).unwrap();
    assert_eq!(part.glyph_index('a'), font.glyph_index('a'));
    assert_eq!(part.glyph_index('é'), font.glyph_index('é'));
    assert_eq!(part.glyph_index('b'), None);
    // Other subsets have no rules, and neither have instances.
    let has_rules = |program: Vec<u8>| program.windows(4).take(400).any(|tag| tag == b"GSUB");
    assert!(has_rules(subset_with_layout(&font, &kept, &set).unwrap()));
    assert!(!has_rules(subset(&font, &kept).unwrap()));
    let bold = font.instance(&[(*b"wght", 700.0)]).unwrap();
    assert!(!has_rules(subset_with_layout(&bold, &kept, &set).unwrap()));
}

#[test]
fn joining_letters_without_rules() {
    // Inter has no Arabic letters, and the CFF font no rules.
    let error = font("Inter-Regular.ttf").shape("ب", &Shaping::default()).unwrap_err();
    assert!(error.message.contains("U+0628"), "{error}");
    let font = font("TelcharTestLayout.ttf");
    let set: BTreeSet<char> = ['ب'].into();
    let mut kept = BTreeSet::new();
    kept.extend(font.glyph_index('ب'));
    // Without its rules, a font would show letters that are not joined.
    let mut program = subset_with_layout(&font, &kept, &set).unwrap();
    for tag in [b"GSUB", b"GPOS"] {
        let at = program.windows(4).position(|w| w == tag);
        if let Some(at) = at {
            program[at..at + 4].copy_from_slice(b"Gnon");
        }
    }
    let without = Font::parse(program).unwrap();
    let error = without.shape("بب", &Shaping::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported("9.4"), "{error}");
}

#[test]
fn runs_have_a_direction() {
    let font = font("TelcharTestLayout.ttf");
    let error = font.shape("ab ب", &Shaping::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported("9.4"));
    let line = "ab (ب) c";
    let runs = bidi::runs(line, &bidi::Directions::new(line).levels());
    let parts: Vec<&str> = runs.iter().map(|run| &line[run.text.clone()]).collect();
    assert_eq!(parts, ["ab (", "ب", ") c"]);
    // The direction can be given, for brackets in text from right to left.
    let turned = Shaping { right_to_left: Some(true), ..Shaping::default() };
    let run = font.shape("(", &turned).unwrap();
    assert!(run.right_to_left);
    assert_eq!(run.clusters[0].glyphs, glyphs(&font, ")"));
    assert_eq!(bidi::mirrored('('), ')');
    assert_eq!(bidi::mirrored('a'), 'a');
}
