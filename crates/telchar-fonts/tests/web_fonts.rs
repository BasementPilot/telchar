#![allow(clippy::unwrap_used, missing_docs)]
//! Web fonts. The files come from `tools/make_web_font_fixtures.py`.

use telchar_filters::decode_brotli;
use telchar_fonts::Font;
use telchar_syntax::ErrorKind;

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Everything that is read from a font shall be equal.
fn assert_same(font: &Font, original: &Font) {
    assert_eq!(font.num_glyphs(), original.num_glyphs());
    assert_eq!(font.postscript_name(), original.postscript_name());
    assert_eq!(font.cmap(), original.cmap());
    assert_eq!(font.metrics(), original.metrics());
    for glyph in 0..original.num_glyphs() {
        assert_eq!(font.advance(glyph), original.advance(glyph));
        assert_eq!(font.glyph_bbox(glyph).unwrap(), original.glyph_bbox(glyph).unwrap(), "{glyph}");
        assert_eq!(font.glyph_components(glyph).unwrap(), original.glyph_components(glyph).unwrap());
        assert_eq!(font.outline(glyph).unwrap().segments, original.outline(glyph).unwrap().segments, "{glyph}");
    }
    for table in original.tables() {
        // The places of glyphs and the sum of the file can be others.
        if !matches!(&table.tag, b"glyf" | b"loca" | b"head") {
            assert_eq!(font.table(&table.tag), original.table(&table.tag), "{:?}", table.tag);
        }
    }
}

/// The data with other bytes at a place.
fn with(data: &[u8], at: usize, bytes: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    data[at..at + bytes.len()].copy_from_slice(bytes);
    data
}

#[test]
fn packed_fonts_are_the_same() {
    let original = Font::parse(data("TelcharTestWeb.ttf")).unwrap();
    assert_same(&Font::parse(data("TelcharTestWeb.woff")).unwrap(), &original);
    // Outlines and metrics are stored in another form.
    let font = Font::parse(data("TelcharTestWeb.woff2")).unwrap();
    assert_same(&font, &original);
    // Instructions and marks for overlapping outlines are the same too. Zeros can
    // follow. fontTools writes two equal flags of "d" in another way.
    for glyph in (0..font.num_glyphs()).filter(|glyph| Some(*glyph) != font.glyph_index('d')) {
        let (glyph, original) = (font.glyph_data(glyph).unwrap(), original.glyph_data(glyph).unwrap());
        let (same, rest) = glyph.split_at(original.len());
        assert_eq!(same, original);
        assert!(rest.len() < 4 && rest.iter().all(|byte| *byte == 0));
    }
    let font = Font::parse(data("TelcharTestCFF.woff2")).unwrap();
    assert_same(&font, &Font::parse(data("TelcharTestCFF.otf")).unwrap());
}

#[test]
fn collections() {
    let packed = data("TelcharTestCollection.woff2");
    assert!(Font::is_collection(&packed) && !Font::is_collection(&data("TelcharTestWeb.woff2")));
    for (index, name) in ["TelcharTestWeb.ttf", "TelcharTestLayout.ttf"].into_iter().enumerate() {
        let font = Font::from_collection(packed.clone(), index).unwrap();
        assert_same(&font, &Font::parse(data(name)).unwrap());
    }
    assert!(Font::from_collection(packed.clone(), 2).is_err());
    let error = Font::parse(packed).unwrap_err();
    assert!(error.to_string().contains("from_collection"), "{error}");
    // One font is no collection.
    assert!(Font::from_collection(data("TelcharTestWeb.woff2"), 0).is_err());
}

#[test]
fn faulty_woff() {
    let font = data("TelcharTestWeb.woff");
    assert!(Font::parse(font.clone()).is_ok());
    // The first entry: tag, offset, packed length, length.
    for (at, value) in [(48, 1 << 30), (52, 1 << 30), (52, 5), (56, 10), (56, 1000)] {
        assert!(Font::parse(with(&font, at, &u32::to_be_bytes(value))).is_err(), "{at} {value}");
    }
    let error = Font::parse(with(&font, 56, &[0x7F; 4])).unwrap_err();
    assert_eq!(error.kind, ErrorKind::LimitExceeded);
    // A table twice, and none at all.
    let second = font[64..84].to_vec();
    assert!(Font::parse(with(&font, 44, &second)).is_err());
    assert!(Font::parse(with(&font, 12, &[0, 0])).is_err());
}

#[test]
fn faulty_woff2() {
    let font = data("TelcharTestWeb.woff2");
    // Values that a reader does not need may be wrong: the reserved number, and
    // the size of the original file.
    assert!(Font::parse(with(&font, 14, &[1, 1, 0, 0, 0, 7])).is_ok());
    // The packed size, the number of tables.
    assert!(Font::parse(with(&font, 20, &[0x7F; 4])).is_err());
    assert!(Font::parse(with(&font, 20, &[0, 0, 0, 9])).is_err());
    assert!(Font::parse(with(&font, 12, &[0, 1])).is_err());
    // A transformation of the first table that is not known.
    assert!(Font::parse(with(&font, 48, &[font[48] | 0x80])).is_err());
    // Another length of the first table.
    assert!(Font::parse(with(&font, 49, &[font[49] - 1])).is_err());
}

/// Reads all outlines, if there is a font.
fn read_all(data: Vec<u8>) {
    let is_collection = Font::is_collection(&data);
    if let Ok(font) = if is_collection { Font::from_collection(data, 0) } else { Font::parse(data) } {
        (0..font.num_glyphs()).for_each(|glyph| drop(font.outline(glyph)));
    }
}

#[test]
fn damaged_files_do_not_panic() {
    for name in ["TelcharTestWeb.woff", "TelcharTestWeb.woff2", "TelcharTestCFF.woff2", "TelcharTestCollection.woff2"] {
        let data = data(name);
        for at in 0..data.len() {
            read_all(data[..at].to_vec());
            read_all(with(&data, at, &[data[at] ^ (1 << (at % 8))]));
        }
    }
}

#[test]
fn damaged_outlines_do_not_panic() {
    // The same file with tables that are not compressed, so that each byte of the
    // transformed outlines can be damaged on its own.
    let font = data("TelcharTestWeb.woff2");
    let size = u32::from_be_bytes(font[20..24].try_into().unwrap()) as usize;
    let unpacked = (48..font.len() - size).find_map(|at| {
        let tables = decode_brotli(&font[at..at + size], 1 << 20).ok()?;
        (tables.len() > 1000).then_some((at, tables))
    });
    let (at, tables) = unpacked.unwrap();
    let mut stored = with(&font[..at], 20, &((tables.len() + 4) as u32).to_be_bytes());
    let start = (tables.len() as u32 - 1) << 4 | 1 << 20;
    stored.extend(&start.to_le_bytes()[..3]);
    stored.extend(&tables);
    stored.push(3);
    let original = Font::parse(data("TelcharTestWeb.ttf")).unwrap();
    assert_same(&Font::parse(stored.clone()).unwrap(), &original);
    for at in at + 3..stored.len() {
        for value in [0, 0xFF, stored[at] ^ 1, stored[at] ^ 0x80] {
            read_all(with(&stored, at, &[value]));
        }
    }
}
