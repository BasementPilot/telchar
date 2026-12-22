//! Shaping with the generated layout font (expected glyphs confirmed with
//! HarfBuzz by `tools/verify_shaping.py`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_fonts::{Font, Shaping};
use telchar_syntax::ErrorKind;

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Names of the glyphs after those that have characters.
const VARIANTS: [&str; 21] = [
    "f_i",
    "f_f_i",
    "a.sc",
    "a.alt1",
    "a.alt2",
    "b.after",
    "c.end",
    "s.tr",
    "t.x",
    "x.t",
    "x.rev",
    "alef.fina",
    "beh.init",
    "beh.medi",
    "beh.fina",
    "lam.init",
    "lam.medi",
    "lam.fina",
    "lam_alef",
    "lam_alef.fina",
    "stop.vert",
];

fn layout() -> Font {
    Font::parse(data("TelcharTestLayout.ttf")).unwrap()
}

/// Each cluster as its text and the names of its glyphs.
fn shaped(text: &str, shaping: &Shaping) -> Vec<(String, String)> {
    let font = layout();
    let first = font.num_glyphs() - VARIANTS.len() as u16;
    let name = |g: &u16| match g.checked_sub(first) {
        Some(i) => VARIANTS[usize::from(i)].to_owned(),
        None => {
            font.cmap().iter().find(|(_, other)| *other == g).map(|(c, _)| char::from_u32(*c).unwrap()).unwrap().into()
        }
    };
    let run = font.shape(text, shaping).unwrap();
    let mut end = 0;
    run.clusters
        .iter()
        .map(|c| {
            assert_eq!(c.text.start, end, "the clusters cover the text");
            end = c.text.end;
            (text[c.text.clone()].to_owned(), c.glyphs.iter().map(name).collect::<Vec<_>>().join(" "))
        })
        .collect()
}

fn glyphs(text: &str, shaping: &Shaping) -> String {
    shaped(text, shaping).into_iter().map(|c| c.1).collect::<Vec<_>>().join(" ")
}

#[test]
fn ligatures() {
    let default = Shaping::default();
    assert_eq!(
        shaped("affix", &default),
        [("a", "a"), ("ffi", "f_f_i"), ("x", "x")].map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    assert_eq!(glyphs("fif", &default), "f_i f");
    assert_eq!(glyphs("fi", &default.clone().with_feature(b"liga", 0)), "f i");
    // Turkish distinguishes i and ı, which the ligature would hide.
    let turkish = Shaping { language: Some(*b"TRK "), ..Shaping::default() };
    assert_eq!(glyphs("fis", &turkish), "f i s.tr");
    // A language that the font does not mention has the default rules.
    let other = Shaping { language: Some(*b"DEU "), ..Shaping::default() };
    assert_eq!(glyphs("fi", &other), "f_i");
}

#[test]
fn contexts() {
    let default = Shaping::default();
    assert_eq!(glyphs("abb", &default), "a b.after b");
    assert_eq!(glyphs("tx xt", &default), "t.x x.t   x t");
    assert_eq!(glyphs("ca c", &default), "c a   c.end");
    assert_eq!(glyphs("ab", &default.clone().with_feature(b"calt", 0)), "a b");
}

#[test]
fn chosen_features() {
    let with = |tag, value| Shaping::default().with_feature(tag, value);
    assert_eq!(glyphs("a", &with(b"smcp", 1)), "a.sc");
    assert_eq!(glyphs("a", &with(b"salt", 1)), "a.alt1");
    assert_eq!(glyphs("a", &with(b"salt", 2)), "a.alt2");
    assert_eq!(glyphs("a", &with(b"salt", 3)), "a");
    // From the end to the start, so each x sees what is before it.
    assert_eq!(glyphs("lxx", &with(b"ss01", 1)), "l x.rev x");
    assert_eq!(with(b"salt", 1).with_feature(b"salt", 2).features, [(*b"salt", 2)]);
    let vertical = Shaping { vertical: true, ..Shaping::default() };
    assert_eq!((glyphs("。", &vertical), glyphs("。", &Shaping::default())), ("stop.vert".into(), "。".into()));
}

#[test]
fn letters_with_marks() {
    // The font has the composed letter, and its rule that divides it does
    // not apply, because nothing would place the mark.
    assert_eq!(shaped("a\u{301}", &Shaping::default()), [("a\u{301}".to_owned(), "á".to_owned())]);
    assert_eq!(glyphs("á", &Shaping::default()), "á");
    assert_eq!(glyphs("b\u{301}", &Shaping::default()), "b \u{301}");
}

#[test]
fn arabic() {
    let default = Shaping::default();
    assert_eq!(glyphs("ببب", &default), "beh.init beh.medi beh.fina");
    assert_eq!(glyphs("ب بب", &default), "ب   beh.init beh.fina");
    // Alef joins only the letter before.
    assert_eq!(glyphs("باب", &default), "beh.init alef.fina ب");
    assert_eq!(glyphs("لا", &default), "lam_alef");
    assert_eq!(glyphs("بلا", &default), "beh.init lam_alef.fina");
    assert_eq!(glyphs("بـ", &default), "beh.init ـ");
    // The mark remains after the ligature, and belongs to the same text.
    assert_eq!(shaped("لَا", &default), [("لَا".to_owned(), "lam_alef \u{64E}".to_owned())]);
    let run = layout().shape("(ب)", &default).unwrap();
    assert!(run.right_to_left);
    // The bracket at the start opens to the left.
    assert_eq!(glyphs("(ب)", &default), ") ب (");
    assert!(!layout().shape("ab", &default).unwrap().right_to_left);
}

#[test]
fn what_cannot_be_shaped() {
    let font = layout();
    let error = |text: &str| font.shape(text, &Shaping::default()).unwrap_err();
    // This font has no letters of Syria; the sign takes the words after it.
    assert!(matches!(error("\u{70F}").kind, ErrorKind::InvalidContent | ErrorKind::Unsupported(_)));
    assert!(error("ب a").to_string().contains("both directions"));
    assert!(error("ب 12").to_string().contains("both directions"));
    assert!(error("Ω").to_string().contains("U+03A9"));
    assert!(font.shape("", &Shaping::default()).unwrap().clusters.is_empty());
}

#[test]
fn fonts_without_rules() {
    let font = Font::parse(data("TelcharTestCFF.otf")).unwrap();
    assert_eq!(font.shape("AB", &Shaping::default()).unwrap().clusters.len(), 2);
}

#[test]
fn vertical_kerning() {
    let font = layout();
    let one = font.glyph_index('一').unwrap();
    let stop = font.vertical_form(font.glyph_index('。').unwrap());
    assert_eq!((font.vertical_kerning(one, stop), font.vertical_kerning(stop, one)), (-80, 0));
    assert_eq!(font.kerning(one, stop), 0);
}

#[test]
fn variations_choose_glyphs() {
    for name in ["TelcharTestVF.ttf", "TelcharTestVF.otf"] {
        let font = Font::parse(data(name)).unwrap();
        let x = |font: &Font| font.shape("x", &Shaping::default()).unwrap().clusters[0].glyphs[0];
        let regular = x(&font);
        assert_eq!(regular, font.glyph_index('x').unwrap());
        assert_ne!(x(&font.instance(&[(*b"wght", 800.0)]).unwrap()), regular, "{name}");
        assert_eq!(x(&font.instance(&[(*b"wght", 500.0)]).unwrap()), regular, "{name}");
    }
}

#[test]
fn damaged_rules_do_not_crash() {
    let original = data("TelcharTestLayout.ttf");
    let font = layout();
    let table = font.tables().find(|t| &t.tag == b"GSUB").unwrap();
    for at in table.offset..table.offset + table.length {
        for value in [0, 1, 0x7F, 0xFF] {
            let mut bytes = original.clone();
            bytes[at] = value;
            if let Ok(font) = Font::parse(bytes) {
                for text in ["affix abc tx lx", "بلَا ببب"] {
                    let _ = font.shape(text, &Shaping::default().with_feature(b"salt", 2).with_feature(b"ss01", 1));
                }
            }
        }
    }
}

/// A GSUB table for all scripts, whose features have the tag `liga`. Each of
/// them is `times` times the lookup 0, and this has `times` times the same
/// subtable.
fn repeated(features: u16, times: u16, kind: u16, subtable: &[u16]) -> Vec<u8> {
    let mut words = vec![1, 0, 10, 0, 0];
    words.extend([1, 0x4446, 0x4C54, 8, 4, 0, 0, 0xFFFF, features]);
    words.extend(std::iter::repeat_n(0, usize::from(features)));
    words[3] = words.len() as u16 * 2;
    words.extend([1, 0x6C69, 0x6761, 8, 0, times]);
    words.extend(std::iter::repeat_n(0, usize::from(times)));
    words[4] = words.len() as u16 * 2;
    words.extend([1, 4, kind, 0, times]);
    words.extend(std::iter::repeat_n(6 + 2 * times, usize::from(times)));
    words.extend(subtable);
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

#[test]
fn rules_that_share_their_data_do_not_take_long() {
    let started = std::time::Instant::now();
    let a = layout().glyph_index('a').unwrap();
    // Contexts with thousands of times the same rule, which does not fit.
    let mut context = vec![1, 8, 1, 14, 1, 1, a, 10_000];
    context.extend(std::iter::repeat_n(2 + 2 * 10_000, 10_000));
    context.extend([2, 0, 0xFFFE]);
    // The same as ligatures.
    let mut ligatures = context.clone();
    let end = ligatures.len();
    ligatures[end - 3..].copy_from_slice(&[1, 2, 0xFFFE]);
    for (features, times, kind, subtable) in
        [(1, 1, 5, &context), (1, 15_000, 5, &context), (1, 15_000, 4, &ligatures), (15_000, 12_000, 5, &context)]
    {
        let font = Font::parse(with_gsub(repeated(features, times, kind, subtable))).unwrap();
        assert_eq!(font.shape("aaaaaaaa", &Shaping::default()).is_ok(), times == 1);
        if kind == 4 || times == 1 {
            assert_eq!(font.reachable_glyphs(&['a'].into()).is_ok(), times == 1);
        }
    }
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}

/// Each ligature consists of two of the ligatures before: their texts would
/// double 16 times.
#[test]
fn ligatures_of_ligatures() {
    let font = layout();
    let table = |levels: u16| {
        let mut words = vec![1, 0, 10, 30, 44, 1, 0x4446, 0x4C54, 8, 4, 0, 0, 0xFFFF, 1, 0];
        words.extend([1, 0x6C69, 0x6761, 8, 0, 1, 0]);
        words.extend([1, 4, 4, 0, levels]);
        words.extend((0..levels).map(|i| 6 + 2 * levels + 24 * i));
        let first = font.glyph_index('a').unwrap();
        words.extend((0..levels).flat_map(|i| [1, 18, 1, 8, 1, 4, first + i + 1, 2, first + i, 1, 1, first + i]));
        words.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>()
    };
    let with = |levels| {
        let bytes = with_gsub(table(levels));
        Font::parse(bytes).unwrap().reachable_glyphs(&['a'].into())
    };
    assert_eq!(with(3).unwrap().values().map(String::len).collect::<Vec<_>>(), [1, 2, 4, 8]);
    assert!(with(16).is_err());
}

/// The test font with another GSUB table.
fn with_gsub(gsub: Vec<u8>) -> Vec<u8> {
    let mut bytes = data("TelcharTestLayout.ttf");
    let record = (0..).map(|i| 12 + 16 * i).find(|&at| &bytes[at..at + 4] == b"GSUB").unwrap();
    let numbers = [bytes.len() as u32, gsub.len() as u32].map(u32::to_be_bytes).concat();
    bytes[record + 8..record + 16].copy_from_slice(&numbers);
    bytes.extend(gsub);
    bytes
}
