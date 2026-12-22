//! Variable fonts, CFF2, bare CFF and Type 1 programs (outlines confirmed
//! with fontTools by `tools/verify_font_formats.py`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_fonts::{Cff, EmbeddedOutlines, EmbeddedProgram, Font, Outlines, Segment, open_type_with_names};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn font(name: &str) -> Font {
    Font::parse(data(name)).unwrap()
}

#[test]
fn axes_and_names() {
    for name in ["TelcharTestVF.ttf", "TelcharTestVF.otf"] {
        let font = font(name);
        let axes: Vec<_> = font.axes().iter().map(|a| (&a.tag, a.min, a.default, a.max, a.name.as_deref())).collect();
        assert_eq!(
            axes,
            [(b"wght", 100.0, 400.0, 900.0, Some("Weight")), (b"wdth", 50.0, 100.0, 100.0, Some("Width"))]
        );
        let bold = &font.named_instances()[1];
        assert_eq!(bold.name.as_deref(), Some("Bold"));
        assert_eq!(bold.coordinates, [(*b"wght", 700.0), (*b"wdth", 100.0)]);
        let instance = font.instance(&bold.coordinates).unwrap();
        assert_eq!(instance.postscript_name(), Some("TelcharTestVFRegular_700wght"));
        assert_eq!((instance.metrics().weight, instance.metrics().x_height), (700, 499));
        assert!(instance.axes().is_empty() && instance.instance(&[]).is_err());
        assert!(instance.table(b"gvar").is_none() && instance.table(b"CFF2").is_none());
    }
}

#[test]
fn instances_change_outlines_and_metrics() {
    for (name, outlines) in [("TelcharTestVF.ttf", Outlines::TrueType), ("TelcharTestVF.otf", Outlines::Cff)] {
        let font = font(name);
        assert_eq!(font.outlines(), outlines);
        let stem = |font: &Font| {
            let glyph = font.glyph_index('I').unwrap();
            let spans = font.outline(glyph).unwrap().spans(350.0);
            assert_eq!(spans.len(), 1);
            (spans[0].1 - spans[0].0, font.advance(glyph))
        };
        assert_eq!(stem(&font), (80.0, 240));
        for (weight, width, expected) in
            [(100.0, 100.0, (20.0, 180)), (700.0, 100.0, (150.0, 310)), (900.0, 50.0, (220.0, 300))]
        {
            let instance = font.instance(&[(*b"wght", weight), (*b"wdth", width)]).unwrap();
            let (found, advance) = stem(&instance);
            assert!((found - expected.0).abs() < 0.01, "{name} {weight} {found}");
            assert_eq!(advance, expected.1);
            // A CFF program states the stem; that of the other is measured.
            assert!((instance.stem_width().unwrap() - expected.0).abs() < 0.01);
            assert_eq!(instance.outlines(), outlines);
        }
        let pair = |font: &Font| font.kerning(font.glyph_index('V').unwrap(), font.glyph_index('O').unwrap());
        assert_eq!(pair(&font), -60);
        assert_eq!(pair(&font.instance(&[(*b"wght", 900.0)]).unwrap()), -100);
        assert_eq!(pair(&font.instance(&[(*b"wght", 100.0), (*b"wdth", 100.0)]).unwrap()), -40);
        // Values that do not exist are no silent defaults.
        assert!(font.instance(&[(*b"wght", 901.0)]).is_err());
        assert!(font.instance(&[(*b"wght", f64::NAN)]).is_err());
        assert!(font.instance(&[(*b"opsz", 12.0)]).is_err());
    }
}

#[test]
fn composite_glyphs_vary() {
    let font = font("TelcharTestVF.ttf");
    let glyph = font.glyph_index('Ṽ').unwrap();
    let condensed = font.instance(&[(*b"wdth", 50.0)]).unwrap();
    assert_eq!(condensed.glyph_components(glyph).unwrap().len(), 2);
    let ring = |font: &Font| font.outline(glyph).unwrap().spans(820.0);
    assert_eq!((ring(&font), ring(&condensed)), (vec![(220.0, 380.0)], vec![(110.0, 190.0)]));
    let bbox = condensed.glyph_bbox(glyph).unwrap().unwrap();
    assert_eq!(bbox, [5, 0, 295, 900]);
}

#[test]
fn type1_programs() {
    let font = font("TelcharTestType1.pfb");
    assert_eq!(font.outlines(), Outlines::Cff);
    assert_eq!((font.postscript_name(), font.family_name()), (Some("TelcharTestType1"), Some("Telchar Test Type1")));
    let m = font.metrics();
    assert_eq!((m.units_per_em, m.weight, m.bbox), (1000, 500, [-70, -10, 800, 870]));
    assert_eq!(font.stem_width(), Some(80.0));
    let glyph = |c: char| font.glyph_index(c).unwrap();
    assert_eq!([' ', 'E', 'I', 'O', '´', 'É'].map(|c| font.advance(glyph(c))), [250, 520, 240, 620, 300, 520]);
    // The encoding of the font and that of its glyphs by name.
    assert_eq!(font.encoded_glyph(0o111), Some(glyph('I')));
    let sign = font.glyph_named("sign.one").unwrap().unwrap();
    assert_eq!((font.encoded_glyph(33), font.encoded_glyph(34)), (Some(sign), None));
    assert_eq!(font.advance(sign), 800);
    // sbw sets both coordinates of the start.
    assert_eq!(font.outline(sign).unwrap().segments[0], Segment::Move([30.0, 40.0]));
    // The accent of a composite character is where seac says.
    let accent = font.outline(glyph('É')).unwrap().segments.split_off(16);
    assert_eq!(accent[0], Segment::Move([60.0 - 100.0 + 170.0 + 100.0, 750.0]));
}

#[test]
fn pfa_files_and_bare_cff() {
    let pfb = data("TelcharTestType1.pfb");
    // The same font with hexadecimal digits and without segments.
    let length = |at: usize| u32::from_le_bytes(pfb[at + 2..at + 6].try_into().unwrap()) as usize;
    let (clear, secret) = (length(0), length(6 + length(0)));
    let mut pfa = pfb[6..6 + clear].to_vec();
    for (i, b) in pfb[12 + clear..12 + clear + secret].iter().enumerate() {
        pfa.extend(format!("{b:02x}").bytes());
        if i % 32 == 31 {
            pfa.push(b'\n');
        }
    }
    let (a, b) = (Font::parse(pfb).unwrap(), Font::parse(pfa).unwrap());
    assert_eq!(a.data(), b.data());

    // The converted program is a CFF font that can be read again.
    let again = Font::parse(a.data().to_vec()).unwrap();
    assert_eq!(again.cmap(), a.cmap());
    assert_eq!(again.metrics(), a.metrics());
    let program = font("TelcharTestCFF.otf").table(b"CFF ").unwrap().to_vec();
    let bare = Font::parse(program).unwrap();
    assert_eq!(bare.postscript_name(), Some("TelcharTestCFF-Regular"));
    assert_eq!(bare.advance(bare.glyph_index('A').unwrap()), 640);
    assert_eq!(bare.encoded_glyph(b'B'), bare.glyph_index('B'));
    assert_eq!((bare.metrics().cap_height, bare.metrics().bbox[3]), (700, 870));
}

#[test]
fn afm_kerning() {
    let mut font = font("TelcharTestType1.pfb");
    let afm = "StartKernData\nStartKernPairs 4\nKPX E O -35\nKP O I 12 0\nKPX E missing 4\nKPX I\nEndKernPairs\n";
    assert_eq!(font.add_afm_kerning(afm).unwrap(), 2);
    let glyph = |c: char| font.glyph_index(c).unwrap();
    assert_eq!(font.kerning(glyph('E'), glyph('O')), -35);
    assert_eq!(font.kerning(glyph('O'), glyph('I')), 12);
    assert!(self::font("TelcharTestVF.ttf").add_afm_kerning(afm).is_err());
}

#[test]
fn name_keyed_subsets() {
    for (name, character) in [
        ("TelcharTestCFF.otf", 'B'),
        ("TelcharTestCID.otf", '口'),
        ("TelcharTestType1.pfb", 'E'),
        ("TelcharTestVF.otf", 'O'),
    ] {
        let font = font(name);
        let cff = Cff::parse(font.table(b"CFF ").unwrap()).unwrap();
        let glyph = font.glyph_index(character).unwrap();
        let other = font.num_glyphs() - 1;
        let names = [("B".to_owned(), glyph), ("own.name".to_owned(), other), ("again".to_owned(), glyph)];
        let units = font.metrics().units_per_em;
        let program = cff.subset_with_names("ABCDEF+Test", units, &names).unwrap();
        let small = Cff::parse(&program).unwrap();
        assert!(!small.is_cid_keyed());
        assert_eq!(small.glyph_names().unwrap().unwrap(), [".notdef", "B", "own.name", "again"]);
        for (new, old) in [(0, 0), (1, glyph), (2, other), (3, glyph)] {
            assert_eq!(small.outline(new).unwrap(), cff.outline(old).unwrap(), "{name} {new}");
            assert_eq!(small.width(new).unwrap(), cff.width(old).unwrap(), "{name} {new}");
        }
        assert_eq!(Font::parse(program).unwrap().metrics().units_per_em, units);
        for wrong in [vec![names[0].clone(), names[0].clone()], vec![(String::new(), 1)], vec![("x".into(), 999)]] {
            assert!(cff.subset_with_names("Test", units, &wrong).is_err());
        }
    }
}

#[test]
fn open_type_subsets() {
    for (name, character) in [("TelcharTestCFF.otf", 'B'), ("TelcharTestCID.otf", '口'), ("TelcharTestType1.pfb", 'E')]
    {
        let font = font(name);
        let glyph = font.glyph_index(character).unwrap();
        let other = font.num_glyphs() - 1;
        let names = [("other".to_owned(), other), ("B".to_owned(), glyph)];
        let program = open_type_with_names(&font, "ABCDEF+Test", &names).unwrap();
        assert!(program.starts_with(b"OTTO"));
        assert_eq!(telchar_fonts::checksum(&program), 0xB1B0_AFBA);
        let small = Font::parse(program.clone()).unwrap();
        assert_eq!((small.num_glyphs(), small.postscript_name()), (3, Some("ABCDEF+Test")));
        assert_eq!(small.glyph_index(character), Some(2));
        assert!(small.cmap().values().all(|g| [1, 2].contains(g)));
        // All tables that OpenType fonts need, also if the original has not.
        let mut tags: Vec<_> = small.tables().map(|t| t.tag).collect();
        tags.sort_unstable();
        assert_eq!(tags, [b"CFF ", b"OS/2", b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"post"].map(|t| *t));
        for (new, old) in [(0, 0), (1, other), (2, glyph)] {
            assert_eq!(small.outline(new).unwrap(), font.outline(old).unwrap(), "{name} {new}");
            assert_eq!(small.advance(new), font.advance(old), "{name} {new}");
        }
        let (a, b) = (small.metrics(), font.metrics());
        assert_eq!((a.units_per_em, a.ascent, a.descent, a.weight), (b.units_per_em, b.ascent, b.descent, b.weight));
        assert_eq!((a.cap_height, a.x_height), (b.cap_height, b.x_height));
        assert_eq!(EmbeddedProgram::parse(&program).unwrap().glyph_named("B"), Some(2));
        assert!(open_type_with_names(&font, "Test", &[("x".into(), 999)]).is_err());
    }
    // This font has no CFF outlines, and the licence of the other forbids it.
    assert!(open_type_with_names(&font("TelcharTestVF.ttf"), "Test", &[]).is_err());
    let mut restricted = data("TelcharTestCFF.otf");
    let os2 = font("TelcharTestCFF.otf").tables().find(|t| &t.tag == b"OS/2").unwrap().offset;
    restricted[os2 + 8..os2 + 10].copy_from_slice(&[0, 2]);
    assert!(open_type_with_names(&Font::parse(restricted).unwrap(), "Test", &[]).is_err());
}

#[test]
fn damaged_fonts_do_not_crash() {
    for name in ["TelcharTestVF.ttf", "TelcharTestVF.otf", "TelcharTestType1.pfb"] {
        let original = data(name);
        for at in 0..original.len() {
            for value in [0, 0xFF, original[at] ^ 0x41] {
                let mut bytes = original.clone();
                bytes[at] = value;
                let Ok(font) = Font::parse(bytes) else { continue };
                let values: Vec<_> = font.axes().iter().map(|a| (a.tag, a.max)).collect();
                if let Ok(instance) = font.instance(&values) {
                    (0..instance.num_glyphs().min(20)).for_each(|g| drop(instance.outline(g)));
                }
            }
        }
        for length in (0..original.len()).step_by(7) {
            let _ = Font::parse(original[..length].to_vec());
        }
    }
}

#[test]
fn outlines_of_embedded_programs() {
    for name in ["Inter-Regular.ttf", "TelcharTestCFF.otf", "TelcharTestCID.otf", "TelcharTestType1.pfb"] {
        let font = font(name);
        let program = if name.ends_with("otf") { font.table(b"CFF ").unwrap().to_vec() } else { data(name) };
        let em = f64::from(font.metrics().units_per_em);
        let embedded = EmbeddedOutlines::parse(&program).unwrap();
        let outlines = embedded.get(&[1, 2, 60_000]);
        assert!(outlines[2].is_none(), "{name}");
        for (glyph, outline) in [1, 2].into_iter().zip(&outlines) {
            let (expected, found) = (font.outline(glyph).unwrap().segments, &outline.as_ref().unwrap().segments);
            assert_eq!(expected.len(), found.len(), "{name}");
            for (a, b) in expected.iter().zip(found) {
                let is_same = match (a, b) {
                    (Segment::Move(a), Segment::Move(b)) | (Segment::Line(a), Segment::Line(b)) => {
                        a.iter().zip(b).all(|(a, b)| (a / em - b).abs() < 1e-9)
                    }
                    (Segment::Curve(a), Segment::Curve(b)) => a.iter().zip(b).all(|(a, b)| (a / em - b).abs() < 1e-9),
                    _ => false,
                };
                assert!(is_same, "{name}: {a:?} {b:?}");
            }
        }
        assert!(embedded.get(&[]).is_empty());
    }
    let inter = data("Inter-Regular.ttf");
    for bad in [&b""[..], b"OTTO", &inter[..40]] {
        assert!(EmbeddedOutlines::parse(bad).is_err(), "{} bytes", bad.len());
    }
    // The end of the file is missing, and the glyphs with it.
    let short = EmbeddedOutlines::parse(&inter[..3000]).unwrap();
    assert_eq!(short.get(&[40]), [None]);
}

/// Damaged fonts can have thousands of character tables, or ranges that
/// overlap, each of which would be read in full.
#[test]
fn damaged_character_tables_do_not_take_long() {
    let font = data("Inter-Regular.ttf");
    let record = (0..).map(|i| 12 + 16 * i).find(|&at| &font[at..at + 4] == b"cmap").unwrap();
    let with_cmap = |cmap: &[u8]| {
        let mut font = font.clone();
        let at = u32::try_from(font.len()).unwrap();
        font[record + 8..record + 12].copy_from_slice(&at.to_be_bytes());
        font[record + 12..record + 16].copy_from_slice(&u32::try_from(cmap.len()).unwrap().to_be_bytes());
        font.extend_from_slice(cmap);
        font
    };
    // One group of format 12 for all characters, again and again.
    let groups = 20_000_u32;
    let mut sub = vec![0, 12, 0, 0];
    for value in [16 + 12 * groups, 0, groups] {
        sub.extend_from_slice(&value.to_be_bytes());
    }
    for _ in 0..groups {
        sub.extend([0_u32, 0x10_FFFF, 1].iter().flat_map(|v| v.to_be_bytes()));
    }
    let tables = u16::MAX;
    let start = 4 + 8 * u32::from(tables);
    let mut cmap = vec![0, 0];
    cmap.extend_from_slice(&tables.to_be_bytes());
    for i in 0..tables {
        cmap.extend([3, i].iter().flat_map(|v| v.to_be_bytes()));
        cmap.extend_from_slice(&start.to_be_bytes());
    }
    cmap.extend_from_slice(&sub);
    let damaged = with_cmap(&cmap);
    let started = std::time::Instant::now();
    assert!(Font::parse(damaged.clone()).unwrap_err().message.contains("overlap"));
    assert!(EmbeddedProgram::parse(&damaged).unwrap().subtable(3, 1).is_none());
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

#[test]
fn programs_with_outlines() {
    for name in ["Inter-Regular.ttf", "TelcharTestCFF.otf", "TelcharTestCID.otf", "TelcharTestType1.pfb"] {
        let program = data(name);
        let read = EmbeddedProgram::parse(&program).unwrap();
        let (outlines, again) = (read.outlines(&program).unwrap(), EmbeddedOutlines::parse(&program).unwrap());
        assert_eq!(outlines.get(&[0, 1, 2, u16::MAX]), again.get(&[0, 1, 2, u16::MAX]), "{name}");
        assert!(outlines.size() > 0 && outlines.size() == again.size());
        // The widths are those of the font.
        let font = Font::parse(program).unwrap();
        let scale = 1000.0 / f64::from(font.metrics().units_per_em);
        for glyph in 0..read.num_glyphs().min(50) {
            assert!(
                (read.width(glyph).unwrap() - f64::from(font.advance(glyph)) * scale).abs() < 1.0,
                "{name} {glyph}"
            );
        }
        assert_eq!(read.width(read.num_glyphs()), None);
    }
}

/// Changes the record of a table: a new length, or new data at the end.
fn with_table(font: &[u8], tag: &[u8; 4], change: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut font = font.to_vec();
    let number = |font: &[u8], at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) as usize;
    let record = (0..).map(|i| 12 + 16 * i).find(|&at| &font[at..at + 4] == tag).unwrap();
    let (at, length) = (number(&font, record + 8), number(&font, record + 12));
    let mut table = font[at..at + length].to_vec();
    change(&mut table);
    let end = font.len() as u32;
    font[record + 8..record + 12].copy_from_slice(&end.to_be_bytes());
    font[record + 12..record + 16].copy_from_slice(&(table.len() as u32).to_be_bytes());
    font.extend(table);
    font
}

/// The first version of OS/2 was shorter on Apple's systems.
#[test]
fn short_table_of_metrics() {
    let whole = font("Inter-Regular.ttf");
    let short = with_table(&data("Inter-Regular.ttf"), b"OS/2", |os2| {
        os2[..2].fill(0);
        os2.truncate(68);
    });
    let short = Font::parse(short).unwrap();
    let (a, b) = (short.metrics(), whole.metrics());
    assert_eq!((a.weight, a.ascent, a.descent), (b.weight, b.ascent, b.descent));
    assert!((a.cap_height - b.cap_height).abs() < 20 && (a.x_height - b.x_height).abs() < 60);
}

/// Records of the table `name` for the platform 3 with the encoding 0, which
/// symbolic fonts have, and for the platform 1.
#[test]
fn names_for_other_systems() {
    let named = |platform: u16, encoding: u16, text: &[u8]| {
        let table = with_table(&data("Inter-Regular.ttf"), b"name", |name| {
            let words = [0, 1, 18, platform, encoding, 0, 1, text.len() as u16, 0];
            *name = words.iter().flat_map(|v| v.to_be_bytes()).collect();
            name.extend(text);
        });
        Font::parse(table).unwrap().family_name().map(str::to_owned)
    };
    assert_eq!(named(3, 0, b"\0S\0y\0m").as_deref(), Some("Sym"));
    assert_eq!(named(1, 0, b"M\x9Fller \xDB").as_deref(), Some("Müller €"));
}

/// The codes and widths of embedded programs come from the PDF file, so one
/// damaged glyph or table does not make the others unusable.
#[test]
fn embedded_programs_with_damaged_parts() {
    let whole = data("Inter-Regular.ttf");
    let expected = EmbeddedProgram::parse(&whole).unwrap();
    for length in [0, 3, 7] {
        let program = with_table(&whole, b"cmap", |cmap| cmap.truncate(length));
        let program = EmbeddedProgram::parse(&program).unwrap();
        assert_eq!(program.width(40), expected.width(40));
        assert!(program.subtable(3, 1).is_none());
    }
    // A bare CFF program whose second glyph has an unknown operator.
    let mut cff = font("TelcharTestCFF.otf").table(b"CFF ").unwrap().to_vec();
    let expected = EmbeddedProgram::parse(&cff).unwrap();
    let outlines = EmbeddedOutlines::parse(&cff).unwrap().get(&[1, 2, 3]);
    let glyph = Cff::parse(&cff).unwrap();
    assert!(glyph.num_glyphs() > 3);
    let code = char_string(&cff, 2);
    cff[code] = 2;
    let program = EmbeddedProgram::parse(&cff).unwrap();
    assert_eq!((program.width(1), program.width(2), program.width(3)), (expected.width(1), None, expected.width(3)));
    assert_eq!(program.encoding(), expected.encoding());
    let found = EmbeddedOutlines::parse(&cff).unwrap().get(&[1, 2, 3]);
    assert_eq!((&found[0], &found[1], &found[2]), (&outlines[0], &None, &outlines[2]));
}

/// Where the charstring of a glyph begins in a CFF program, whose INDEX of
/// charstrings is found by the number of its entries.
fn char_string(cff: &[u8], glyph: usize) -> usize {
    let count = Cff::parse(cff).unwrap().num_glyphs().to_be_bytes();
    let number = |at: usize, size: usize| cff[at..at + size].iter().fold(0, |v, &b| v << 8 | usize::from(b));
    let is_index = |&at: &usize| {
        let size = usize::from(cff[at + 2]);
        let last = at + 3 + number(at, 2) * size;
        cff[at..at + 2] == count
            && (1..=2).contains(&size)
            && last + size < cff.len()
            && number(at + 3, size) == 1
            && last + size - 1 + number(last, size) <= cff.len()
    };
    let at = (4..cff.len() - 4).find(is_index).unwrap();
    let size = usize::from(cff[at + 2]);
    at + 2 + (number(at, 2) + 1) * size + number(at + 3 + glyph * size, size)
}
