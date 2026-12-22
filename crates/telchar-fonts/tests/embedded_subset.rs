#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Smaller programs from those that PDF files embed.

use std::collections::BTreeSet;
use telchar_fonts::{EmbeddedOutlines, EmbeddedProgram, Font, GlyphLookup, subset, subset_embedded};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn glyphs(font: &Font, text: &str) -> BTreeSet<u16> {
    text.chars().map(|c| font.glyph_index(c).unwrap()).collect()
}

#[test]
fn outlines_and_widths_stay() {
    for name in ["Inter-Regular.ttf", "TelcharTestMarks.ttf", "TelcharTestVF.ttf"] {
        let whole = data(name);
        let font = Font::parse(whole.clone()).unwrap();
        let wanted = glyphs(&font, if name == "TelcharTestVF.ttf" { "x" } else { "aéo" });
        let (old, outlines) = (EmbeddedProgram::parse(&whole).unwrap(), EmbeddedOutlines::parse(&whole).unwrap());
        for lookup in [GlyphLookup::Number, GlyphLookup::Codes, GlyphLookup::CodesAndNames] {
            let (small, kept) = subset_embedded(&[(&whole, &wanted)], lookup).unwrap().unwrap();
            assert!(small.len() < whole.len() && kept.contains(&0) && kept.is_superset(&wanted));
            let new = EmbeddedProgram::parse(&small).unwrap();
            let kept: Vec<u16> = kept.into_iter().collect();
            assert!(kept.iter().all(|&glyph| new.width(glyph) == old.width(glyph)));
            assert_eq!(EmbeddedOutlines::parse(&small).unwrap().get(&kept), outlines.get(&kept), "{name}");
            let codes = new.subtable(3, 1).map(|map| map.values().copied().collect::<BTreeSet<_>>());
            assert_eq!(codes.is_some(), lookup != GlyphLookup::Number);
            assert!(codes.is_none_or(|codes| codes.is_superset(&wanted) && codes.len() <= kept.len()));
            let named = wanted.iter().filter(|&&glyph| new.glyph_names().any(|n| new.glyph_named(n) == Some(glyph)));
            let has_names = lookup == GlyphLookup::CodesAndNames && old.glyph_names().next().is_some();
            assert_eq!(named.count() > 0, has_names, "{name}");
        }
    }
}

#[test]
fn several_subsets() {
    let font = Font::parse(data("TelcharTestMarks.ttf")).unwrap();
    let (first, second) = (glyphs(&font, "ab"), glyphs(&font, "béx"));
    let (a, b) = (subset(&font, &first).unwrap(), subset(&font, &second).unwrap());
    let (both, kept) = subset_embedded(&[(&a, &first), (&b, &second)], GlyphLookup::Number).unwrap().unwrap();
    assert!(kept.is_superset(&first) && kept.is_superset(&second));
    let all: Vec<u16> = kept.into_iter().collect();
    let whole = EmbeddedOutlines::parse(&data("TelcharTestMarks.ttf")).unwrap();
    assert_eq!(EmbeddedOutlines::parse(&both).unwrap().get(&all), whole.get(&all));
    // Codes of two programs could contradict each other.
    let codes = subset_embedded(&[(&a, &first), (&b, &second)], GlyphLookup::Codes).unwrap();
    assert!(codes.is_none());
    // Another font has other glyphs with these numbers.
    let other = data("TelcharTestLayout.ttf");
    let wanted = glyphs(&Font::parse(other.clone()).unwrap(), "ab");
    assert!(subset_embedded(&[(&a, &first), (&other, &wanted)], GlyphLookup::Number).unwrap().is_none());
    assert!(subset_embedded(&[], GlyphLookup::Number).unwrap().is_none());
}

#[test]
fn licences_and_damage() {
    let whole = data("TelcharTestMarks.ttf");
    let wanted = BTreeSet::from([1]);
    let table = |tag: &[u8]| {
        let at = whole.windows(4).position(|w| w == tag).unwrap();
        u32::from_be_bytes(whole[at + 8..at + 12].try_into().unwrap()) as usize
    };
    let mut forbidden = whole.clone();
    forbidden[table(b"OS/2") + 8] = 1; // fsType: no subsetting
    assert!(subset_embedded(&[(&forbidden, &wanted)], GlyphLookup::Number).unwrap().is_none());
    let missing = BTreeSet::from([u16::MAX]);
    assert!(subset_embedded(&[(&whole, &missing)], GlyphLookup::Number).is_err());
    for length in (0..whole.len()).step_by(97) {
        // Truncated programs are errors or still good, but nothing else.
        let _ = subset_embedded(&[(&whole[..length], &wanted)], GlyphLookup::CodesAndNames);
    }
    for at in 0..table(b"loca") + 40 {
        let mut damaged = whole.clone();
        damaged[at] ^= 0xFF;
        let _ = subset_embedded(&[(&damaged, &wanted)], GlyphLookup::CodesAndNames);
    }
}

/// Damaged programs can name the same subtable of `cmap` thousands of times.
#[test]
fn repeated_character_tables_do_not_take_long() {
    let mut program = data("TelcharTestMarks.ttf");
    let record = (0..).map(|i| 12 + 16 * i).find(|&at| &program[at..at + 4] == b"cmap").unwrap();
    let count = u16::MAX;
    let start = 4 + 8 * u32::from(count);
    let mut cmap = [&[0, 0][..], &count.to_be_bytes()].concat();
    for _ in 0..count {
        cmap.extend([0, 3, 0, 1]);
        cmap.extend(start.to_be_bytes());
    }
    // One group of format 12 for all characters.
    cmap.extend([0, 12, 0, 0]);
    cmap.extend([28, 0, 1, 0, 0x10_FFFF, 1].iter().flat_map(|v: &u32| v.to_be_bytes()));
    let at = program.len() as u32;
    program[record + 8..record + 12].copy_from_slice(&at.to_be_bytes());
    program[record + 12..record + 16].copy_from_slice(&(cmap.len() as u32).to_be_bytes());
    program.extend(cmap);
    let started = std::time::Instant::now();
    subset_embedded(&[(&program, &BTreeSet::from([1]))], GlyphLookup::Codes).unwrap().unwrap();
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}
