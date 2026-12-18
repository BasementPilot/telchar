#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! CFF outlines, subsets and vertical writing with the generated fixtures
//! (`tools/make_cff_fixture.py`).

use std::collections::BTreeMap;
use telchar_fonts::{Cff, Font, Outlines, cff};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn named() -> Font {
    Font::parse(data("TelcharTestCFF.otf")).unwrap()
}

fn cid() -> Font {
    Font::parse(data("TelcharTestCID.otf")).unwrap()
}

fn table(font: &Font) -> Cff<'_> {
    Cff::parse(font.table(b"CFF ").unwrap()).unwrap()
}

#[test]
fn cid_keyed_fonts() {
    let font = cid();
    assert_eq!(font.outlines(), Outlines::Cff);
    assert!(table(&font).is_cid_keyed() && !table(&named()).is_cid_keyed());
    assert_eq!(table(&font).num_glyphs(), font.num_glyphs());
    // Characters have glyph indices, not CIDs.
    let glyph = |c| font.glyph_index(c).unwrap();
    assert_eq!((glyph('一'), glyph('口')), (2, 3));
    // Outlines with subroutines, hint masks and curves.
    assert_eq!(font.glyph_bbox(0).unwrap(), Some([224, -32, 1824, 1568]), "global subroutine");
    assert_eq!(font.glyph_bbox(glyph('I')).unwrap(), Some([400, 0, 624, 1400]), "hint mask");
    assert_eq!(font.glyph_bbox(glyph('一')).unwrap(), Some([324, 700, 1724, 900]), "local subroutine");
    assert_eq!(font.glyph_bbox(glyph('口')).unwrap(), Some([224, -32, 1824, 1568]));
}

#[test]
fn accented_characters_of_two_glyphs() {
    let font = named();
    let bbox = |c| font.glyph_bbox(font.glyph_index(c).unwrap()).unwrap();
    assert_eq!(bbox('A'), Some([20, 0, 620, 700]));
    // The accent is moved by (170, 10).
    assert_eq!(bbox('´'), Some([100, 740, 260, 860]));
    assert_eq!(bbox('Á'), Some([20, 0, 620, 870]));
    assert_eq!(bbox(' '), None);
    let glyph = font.glyph_index('Á').unwrap();
    let small = table(&font).subset("X", 1000, &BTreeMap::from([(1, glyph)])).unwrap();
    assert_eq!(Cff::parse(&small).unwrap().glyph_bbox(1).unwrap(), Some([20.0, 0.0, 620.0, 870.0]));
}

#[test]
fn subsets() {
    for (font, texts) in [(named(), ["A", "AB.ÁO"]), (cid(), ["I", "口I一〳"])] {
        let source = table(&font);
        for text in texts {
            // Any CIDs, also two for one glyph.
            let glyphs: Vec<u16> =
                text.chars().chain(text.chars().take(1)).map(|c| font.glyph_index(c).unwrap()).collect();
            let cids: BTreeMap<u16, u16> = (0u16..).map(|i| 5 + 1000 * i + i % 2).zip(glyphs).collect();
            let small = source.subset("ABCDEF+Test", 1000, &cids).unwrap();
            let info = cff::inspect(&small).unwrap();
            assert!(info.cid_keyed);
            assert_eq!(info.glyph_count, Some(cids.len() as u16 + 1), "with .notdef");
            assert!(small.windows(11).any(|w| w == b"ABCDEF+Test"));
            let subset = Cff::parse(&small).unwrap();
            assert_eq!(subset.glyph_bbox(0).unwrap(), source.glyph_bbox(0).unwrap());
            // The glyphs are in the order of their CIDs.
            for (new, old) in (1u16..).zip(cids.values()) {
                assert_eq!(subset.glyph_bbox(new).unwrap(), source.glyph_bbox(*old).unwrap());
            }
            assert_eq!(source.subset("ABCDEF+Test", 1000, &cids).unwrap(), small, "reproducible");
            // A subset of a subset.
            let again = subset.subset("Again", 1000, &BTreeMap::from([(9, 1)])).unwrap();
            let again = Cff::parse(&again).unwrap();
            assert_eq!(again.glyph_bbox(1).unwrap(), subset.glyph_bbox(1).unwrap());
        }
    }
    let font = cid();
    let source = table(&font);
    let empty = source.subset("Empty", 1000, &BTreeMap::new()).unwrap();
    assert_eq!(Cff::parse(&empty).unwrap().num_glyphs(), 1);
    assert!(source.subset("", 1000, &BTreeMap::new()).is_err());
    assert!(source.subset("X", 1000, &BTreeMap::from([(0, 1)])).is_err(), "CID 0 is .notdef");
    assert!(source.subset("X", 1000, &BTreeMap::from([(1, 999)])).is_err(), "no such glyph");
    let last = source.subset("X", 1000, &BTreeMap::from([(u16::MAX, 1)])).unwrap();
    assert_eq!(Cff::parse(&last).unwrap().num_glyphs(), 2);
}

/// Within OpenType fonts, `head` can be the only place with the units.
#[test]
fn units_per_em() {
    let matrix = [30, 0xA0, 0x00, 0x48, 0x82, 0x81, 0x25];
    let has_matrix = |font: &Font, units| {
        let small = table(font).subset("X", units, &BTreeMap::new()).unwrap();
        small.windows(7).filter(|w| *w == matrix).count()
    };
    assert_eq!((has_matrix(&named(), 1000), has_matrix(&named(), 2048)), (0, 2));
    let font = cid();
    let small = table(&font).subset("X", 1234, &BTreeMap::new()).unwrap();
    assert!(!small.windows(2).any(|w| w == [0x08, 0x10]), "the font has a matrix");
}

/// Subroutines that no glyph of the subset calls are not embedded.
#[test]
fn unused_subroutines_are_dropped() {
    let font = cid();
    let source = table(&font);
    let has_bar = |c| {
        let small = source.subset("X", 1000, &BTreeMap::from([(1, font.glyph_index(c).unwrap())])).unwrap();
        // The bar is the local subroutine `1400 hlineto ...`.
        small.windows(4).any(|w| w == [28, 5, 120, 6])
    };
    assert!(has_bar('一') && !has_bar('。'));
    let all: BTreeMap<u16, u16> = (0..font.num_glyphs()).map(|g| (g, g)).collect();
    assert!(source.subset("X", 1000, &all).unwrap().len() < font.table(b"CFF ").unwrap().len() + 40);
}

#[test]
fn vertical_metrics_and_forms() {
    let font = cid();
    let glyph = |c| font.glyph_index(c).unwrap();
    assert!(font.has_vertical_metrics());
    assert_eq!(font.vertical_advance(glyph('一')), 2048);
    assert_eq!(font.vertical_origin(glyph('一')).unwrap(), 1802, "default of VORG");
    assert_eq!((font.vertical_advance(glyph('〳')), font.vertical_origin(glyph('〳')).unwrap()), (4096, 2692));
    assert_eq!(font.vertical_form(glyph('一')), glyph('一'));
    assert_eq!(font.vertical_form(glyph('。')), glyph('。') + 1);
    assert_eq!(font.vertical_form(glyph('ー')), glyph('ー') + 1);

    // Without VORG, the top side bearing counts from the top of the glyph.
    let mut bytes = data("TelcharTestCID.otf");
    let vorg = bytes.windows(4).position(|w| w == b"VORG").unwrap();
    bytes[vorg..vorg + 4].copy_from_slice(b"VORX");
    let other = Font::parse(bytes).unwrap();
    assert_eq!(other.vertical_origin(glyph('一')).unwrap(), 900);

    // Without any vertical metrics: one em, around the middle of the line.
    let font = named();
    assert!(!font.has_vertical_metrics());
    assert_eq!((font.vertical_advance(2), font.vertical_origin(2).unwrap()), (1000, 800));
    assert_eq!(font.vertical_form(2), 2);
}

/// Damaged fonts never cause a panic.
#[test]
fn damaged_fonts() {
    let mut state = 7u64;
    let mut random = |n: usize| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((state >> 33) % n as u64) as usize
    };
    for name in ["TelcharTestCFF.otf", "TelcharTestCID.otf"] {
        let font = Font::parse(data(name)).unwrap();
        let cff = font.table(b"CFF ").unwrap();
        let all: BTreeMap<u16, u16> = (0..font.num_glyphs()).map(|g| (g, g)).collect();
        for _ in 0..20_000 {
            let mut bytes = cff.to_vec();
            for _ in 0..1 + random(3) {
                let at = random(bytes.len());
                bytes[at] = random(256) as u8;
            }
            if random(4) == 0 {
                bytes.truncate(random(bytes.len()));
            }
            if let Ok(cff) = Cff::parse(&bytes) {
                let _ = cff.subset("X", 1000, &all);
            }
        }
        let whole = data(name);
        for _ in 0..3_000 {
            let mut bytes = whole.clone();
            let at = random(bytes.len());
            bytes[at] = random(256) as u8;
            if let Ok(font) = Font::parse(bytes) {
                for g in 0..font.num_glyphs().min(12) {
                    let _ = (font.vertical_origin(g), font.vertical_advance(g), font.vertical_form(g));
                }
            }
        }
    }
}
