#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Tests against Inter Regular (SIL OFL 1.1, tests/fixtures/fonts).

use std::collections::BTreeSet;
use telchar_fonts::{Font, checksum, subset, subset_with_cmap};

fn inter() -> Font {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    Font::parse(std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn basic_tables() {
    let f = inter();
    let m = f.metrics();
    assert_eq!(m.units_per_em, 2048);
    assert_eq!(f.num_glyphs(), 2937);
    assert!(m.ascent > 0 && m.descent < 0);
    assert!(m.cap_height > 1000 && m.cap_height < m.ascent);
    assert!(m.x_height > 500 && m.x_height < m.cap_height);
    assert_eq!(m.weight, 400);
    assert!(!m.fixed_pitch);
    assert!(!m.italic);
    assert_eq!(m.italic_angle, 0.0);
    assert!(f.postscript_name().unwrap().starts_with("Inter"));
    assert!(f.family_name().unwrap().starts_with("Inter"));
    assert!(f.permissions().allows_embedding());
}

#[test]
fn cmap_and_advances() {
    let f = inter();
    for c in ['A', 'z', 'ä', 'ß', 'Ω', 'Ж', '€', '→'] {
        let g = f.glyph_index(c).unwrap_or_else(|| panic!("{c} unmapped"));
        assert!(f.advance(g) > 0, "{c}");
    }
    // Supplementary-plane mapping via format 12 if present; unmapped returns None.
    assert_eq!(f.glyph_index('\u{10FFFD}'), None);
    // Space has an advance but no outline.
    let space = f.glyph_index(' ').unwrap();
    assert!(f.glyph_bbox(space).unwrap().is_none());
    // 'i' is narrower than 'W' in a proportional font.
    assert!(f.advance(f.glyph_index('i').unwrap()) < f.advance(f.glyph_index('W').unwrap()));
    assert_eq!(f.text_advance("AA"), 2 * u64::from(f.advance(f.glyph_index('A').unwrap())));
}

#[test]
fn composite_glyphs_are_closed_over() {
    let f = inter();
    // Find any composite glyph in the font.
    let composite = (0..f.num_glyphs()).find(|&g| !f.glyph_components(g).unwrap().is_empty()).expect("a composite");
    let closure = telchar_fonts::glyph_closure(&f, &BTreeSet::from([composite])).unwrap();
    assert!(closure.contains(&0));
    for c in f.glyph_components(composite).unwrap() {
        assert!(closure.contains(&c));
    }
}

#[test]
fn subset_is_a_valid_font_with_same_glyph_ids() {
    let f = inter();
    let text = "Hello, Telchar! ÄÖÜ äöü ß € Ω Ж";
    let glyphs: BTreeSet<u16> = text.chars().filter_map(|c| f.glyph_index(c)).collect();
    let bytes = subset(&f, &glyphs).unwrap();
    assert!(bytes.len() < f.data().len() / 5, "{} bytes", bytes.len());
    // The whole-file checksum after adjustment is 0xB1B0AFBA.
    assert_eq!(checksum(&bytes), 0xB1B0_AFBA);
    // The subset has no cmap (not needed for CIDFontType2) but parses.
    let s = Font::parse(bytes.clone()).unwrap();
    assert!(s.cmap().is_empty());
    assert_eq!(s.metrics().units_per_em, 2048);
    for &g in &glyphs {
        assert_eq!(s.advance(g), f.advance(g), "advance of glyph {g}");
    }
    for &g in &glyphs {
        let original = f.glyph_data(g).unwrap();
        let copied = subset_glyph(&bytes, g);
        assert!(copied.starts_with(original), "glyph {g}");
        assert!(copied.len() - original.len() < 4 && copied[original.len()..].iter().all(|&b| b == 0));
    }
    // An unused glyph below the highest kept one is empty.
    let unused =
        (1..*glyphs.iter().max().unwrap()).find(|g| !glyphs.contains(g) && !f.glyph_data(*g).unwrap().is_empty());
    if let Some(u) = unused
        && !telchar_fonts::glyph_closure(&f, &glyphs).unwrap().contains(&u)
    {
        assert!(subset_glyph(&bytes, u).is_empty());
    }
}

/// Reads glyph `g` from a subset (long loca, glyph records padded to 4 bytes).
fn subset_glyph(font: &[u8], g: u16) -> Vec<u8> {
    let n = u16::from_be_bytes([font[4], font[5]]) as usize;
    let mut tables = std::collections::BTreeMap::new();
    for i in 0..n {
        let rec = &font[12 + i * 16..28 + i * 16];
        let off = u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]) as usize;
        let len = u32::from_be_bytes([rec[12], rec[13], rec[14], rec[15]]) as usize;
        tables.insert(rec[..4].to_vec(), &font[off..off + len]);
    }
    let loca = tables[&b"loca".to_vec()];
    let at = |i: usize| u32::from_be_bytes([loca[i * 4], loca[i * 4 + 1], loca[i * 4 + 2], loca[i * 4 + 3]]) as usize;
    let glyf = tables[&b"glyf".to_vec()];
    glyf[at(g as usize)..at(g as usize + 1)].to_vec()
}

#[test]
fn rejects_non_fonts() {
    assert!(Font::parse(b"not a font".to_vec()).is_err());
    assert!(Font::parse(vec![0, 1, 0, 0, 0, 0]).is_err());
    // An OTTO header with no tables lacks the required tables.
    let mut otto = b"OTTO".to_vec();
    otto.extend_from_slice(&[0; 8]);
    assert!(Font::parse(otto).is_err());
}

#[test]
fn gpos_pair_kerning() {
    let f = inter();
    assert!(f.has_kerning());
    let g = |c| f.glyph_index(c).unwrap();
    // Classic kerning pairs are tightened.
    for (a, b) in [('A', 'V'), ('V', 'A'), ('T', 'o'), ('A', 'T')] {
        assert!(f.kerning(g(a), g(b)) < 0, "{a}{b} = {}", f.kerning(g(a), g(b)));
    }
    // Pairs without kerning return 0.
    assert_eq!(f.kerning(g('H'), g('H')), 0);
}

fn cff_font() -> Font {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/TelcharTestCFF.otf");
    Font::parse(std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn opentype_cff_fonts() {
    let f = cff_font();
    assert_eq!(f.outlines(), telchar_fonts::Outlines::Cff);
    assert_eq!(f.num_glyphs(), 8);
    assert_eq!(f.metrics().units_per_em, 1000);
    assert_eq!(f.metrics().cap_height, 700);
    assert_eq!(f.metrics().x_height, 500);
    assert_eq!(f.postscript_name(), Some("TelcharTestCFF-Regular"));
    let a = f.glyph_index('A').unwrap();
    assert_eq!(f.advance(a), 640);
    assert_eq!(f.text_advance("AB."), 640 + 600 + 260);
    assert_eq!(f.glyph_bbox(a).unwrap(), Some([20, 0, 620, 700]));
    assert!(f.glyph_data(a).is_err());
    // Subsets of CFF outlines: see tests/cff.rs.
    assert!(subset(&f, &BTreeSet::from([a])).is_err());
}

#[test]
fn subsets_with_a_cmap() {
    let font = inter();
    let characters: BTreeSet<char> = "AÄBCxz€ß".chars().collect();
    let program = subset_with_cmap(&font, &characters).unwrap();
    let small = Font::parse(program.clone()).unwrap();
    for &c in &characters {
        assert!(small.glyph_index(c).is_some());
        assert_eq!(small.glyph_index(c), font.glyph_index(c), "{c}");
    }
    for other in ['D', 'y', '\u{FFFF}'] {
        assert_eq!(small.glyph_index(other), None, "{other}");
    }
    assert_eq!(subset_with_cmap(&font, &characters).unwrap(), program, "reproducible");
    // Acrobat needs this table in the fonts of form fields; others do not.
    assert_eq!(small.table(b"OS/2"), font.table(b"OS/2"));
    let glyphs = BTreeSet::from([font.glyph_index('A').unwrap()]);
    assert!(Font::parse(subset(&font, &glyphs).unwrap()).unwrap().table(b"OS/2").is_none());
    // Only characters of the font and of the basic multilingual plane.
    assert!(subset_with_cmap(&font, &BTreeSet::from(['漢'])).is_err());
    assert!(subset_with_cmap(&font, &BTreeSet::from(['😀'])).is_err());
    assert!(subset_with_cmap(&cff_font(), &BTreeSet::from(['A'])).is_err());
}

#[test]
fn licences_for_editing() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let data = std::fs::read(path).unwrap();
    // The entry of OS/2 in the table directory, then fsType at offset 8.
    let entry = data.windows(4).position(|w| w == b"OS/2").unwrap() + 8;
    let table = u32::from_be_bytes(data[entry..entry + 4].try_into().unwrap()) as usize;
    let permissions = |fs_type: u16| {
        let mut data = data.clone();
        data[table + 8..table + 10].copy_from_slice(&fs_type.to_be_bytes());
        let permissions = Font::parse(data).unwrap().permissions();
        (permissions.allows_embedding(), permissions.allows_editing())
    };
    assert_eq!(permissions(0), (true, true), "installable");
    assert_eq!(permissions(2), (false, false), "restricted");
    assert_eq!(permissions(4), (true, false), "preview and print");
    assert_eq!(permissions(8), (true, true), "editable");
}
