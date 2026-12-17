#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Embedded fonts and text (ISO 32000-2 9.3, 9.4, 9.7, 9.8, 9.9, 9.10.3).

use telchar_document::{Document, DocumentBuilder, PageBuilder, Rect, parse_content};
use telchar_filters::{DecodeLimits, decode_stream};
use telchar_fonts::{Cff, Font};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object};

fn inter_bytes() -> Vec<u8> {
    std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf")).unwrap()
}

fn one_page(text: &str, compress: bool) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    doc.set_compress(compress);
    let f = doc.add_font(inter_bytes()).unwrap();
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_text(&mut doc, f, 12.0, 72.0, 700.0, text).unwrap();
    doc.add_page(page).unwrap();
    doc.finish().unwrap()
}

fn dict<'a>(d: &Document<'a>, o: &Object) -> Dictionary {
    match d.file().resolve(o).unwrap() {
        Object::Dictionary(x) => x,
        Object::Reference(id) => d.file().get_dictionary(id).unwrap(),
        other => panic!("not a dictionary: {other:?}"),
    }
}

fn stream_data(d: &Document<'_>, o: &Object) -> (Dictionary, Vec<u8>) {
    let id = o.as_reference().unwrap();
    let Some(IndirectBody::Stream(s)) = d.file().get(id).unwrap() else { panic!("not a stream") };
    let data = decode_stream(&s, &DecodeLimits::default()).unwrap();
    (s.dict, data)
}

#[test]
fn font_dictionaries_follow_clause_9() {
    let text = "Grüße, Ω! Ж";
    for compress in [true, false] {
        let bytes = one_page(text, compress);
        let d = Document::open(&bytes).unwrap();
        assert_eq!(d.check(), vec![]);
        let page = &d.pages().unwrap()[0];
        let fonts = page.resources.get_dictionary("Font").unwrap();
        let (_, f1) = fonts.iter().next().unwrap();
        let type0 = dict(&d, f1);
        // Table 119.
        assert!(type0.has_type("Font"));
        assert_eq!(type0.get_name("Subtype").unwrap(), "Type0");
        assert_eq!(type0.get_name("Encoding").unwrap(), "Identity-H");
        let base = type0.get_name("BaseFont").unwrap().as_str().unwrap().to_string();
        let (tag, ps) = base.split_once('+').unwrap();
        assert!(tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()), "9.9.2 tag {tag}");
        assert!(ps.starts_with("Inter"));
        // Table 115.
        let kids = type0.get_array("DescendantFonts").unwrap();
        assert_eq!(kids.len(), 1);
        let cid = dict(&d, &kids[0]);
        assert_eq!(cid.get_name("Subtype").unwrap(), "CIDFontType2");
        assert_eq!(cid.get_name("BaseFont").unwrap().as_str().unwrap(), base);
        assert_eq!(cid.get_name("CIDToGIDMap").unwrap(), "Identity");
        let info = cid.get_dictionary("CIDSystemInfo").unwrap();
        assert_eq!(info.get_integer("Supplement"), Some(0));
        // Table 120 / 121.
        let fd = dict(&d, cid.get("FontDescriptor").unwrap());
        assert!(fd.has_type("FontDescriptor"));
        assert_eq!(fd.get_name("FontName").unwrap().as_str().unwrap(), base);
        let flags = fd.get_integer("Flags").unwrap();
        assert_eq!(flags & 4, 4, "Greek and Cyrillic: Symbolic");
        assert_eq!(flags & 32, 0, "Symbolic and Nonsymbolic are exclusive");
        for key in ["FontBBox", "ItalicAngle", "Ascent", "Descent", "CapHeight", "StemV"] {
            assert!(fd.contains_key(key), "{key}");
        }
        assert!(fd.get("Descent").unwrap().as_number().unwrap() < 0.0);
        // Table 125: Length1 is the decoded length of the TrueType program.
        let (file_dict, program) = stream_data(&d, fd.get("FontFile2").unwrap());
        assert_eq!(file_dict.get_integer("Length1"), Some(program.len() as i64));
        let embedded = Font::parse(program).unwrap();
        // An integer, as before PDF 2.0.
        assert_eq!(cid.get_integer("DW"), Some((f64::from(embedded.advance(0)) * 1000.0 / 2048.0).round() as i64));
        // W widths (9.7.4.3) agree with the embedded program's hmtx.
        let w = cid.get_array("W").unwrap();
        let mut checked = 0;
        let mut i = 0;
        while i < w.len() {
            let first = w[i].as_integer().unwrap() as u16;
            for (k, width) in w[i + 1].as_array().unwrap().iter().enumerate() {
                let g = first + k as u16;
                let expected = f64::from(embedded.advance(g)) * 1000.0 / 2048.0;
                assert!((width.as_number().unwrap() - expected).abs() < 0.001, "glyph {g}");
                checked += 1;
            }
            i += 2;
        }
        assert_eq!(checked, text.chars().collect::<std::collections::BTreeSet<_>>().len());
        // ToUnicode (9.10.3) maps every code back to its character.
        let (_, cmap) = stream_data(&d, type0.get("ToUnicode").unwrap());
        let cmap = String::from_utf8(cmap).unwrap();
        assert!(cmap.contains("begincodespacerange\n<0000> <FFFF>"));
        let original = Font::parse(inter_bytes()).unwrap();
        for c in text.chars() {
            let g = original.glyph_index(c).unwrap();
            let utf16: String = c.to_string().encode_utf16().map(|u| format!("{u:04X}")).collect();
            assert!(cmap.contains(&format!("<{g:04X}> <{utf16}>")), "{c}");
        }
        // The content stream shows 2-byte codes with Tf/Td/Tj inside BT/ET.
        let ops = parse_content(&d.page_content(page).unwrap()).unwrap();
        let names: Vec<&str> = ops.iter().map(|o| o.operator_str()).collect();
        assert_eq!(names, vec!["BT", "Tf", "Td", "Tj", "ET"]);
        let Object::String(s) = &ops[3].operands[0] else { panic!() };
        assert_eq!(s.as_bytes().len(), 2 * text.chars().count());
    }
}

#[test]
fn measurement_matches_hmtx() {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(inter_bytes()).unwrap();
    let font = doc.font(f).unwrap();
    let units = font.text_advance("Hello");
    let expected = units as f64 * 10.0 / 2048.0;
    assert!((doc.measure(f, "Hello", 10.0).unwrap() - expected).abs() < 0.01);
    let shaped = doc.shape(f, "Hello").unwrap();
    assert!((shaped.width(10.0) - expected).abs() < 0.01);
    assert_eq!(shaped.glyphs.len(), 5);
}

#[test]
fn unmapped_characters_are_errors() {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(inter_bytes()).unwrap();
    // A CJK ideograph that Inter does not contain.
    assert_eq!(doc.shape(f, "日").unwrap_err().kind, ErrorKind::InvalidContent);
    assert_eq!(doc.measure(f, "日", 10.0).unwrap_err().kind, ErrorKind::InvalidContent);
}

#[test]
fn same_font_twice_gets_distinct_subset_tags() {
    let mut doc = DocumentBuilder::new();
    let a = doc.add_font(inter_bytes()).unwrap();
    let b = doc.add_font(inter_bytes()).unwrap();
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_text(&mut doc, a, 12.0, 72.0, 700.0, "same").unwrap();
    page.draw_text(&mut doc, b, 12.0, 72.0, 680.0, "same").unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    let fonts = d.pages().unwrap()[0].resources.get_dictionary("Font").unwrap().clone();
    let names: Vec<String> =
        fonts.iter().map(|(_, v)| dict(&d, v).get_name("BaseFont").unwrap().as_str().unwrap().to_string()).collect();
    assert_eq!(names.len(), 2);
    assert_ne!(names[0], names[1]);
    assert_eq!(d.check(), vec![]);
}

#[test]
fn unused_fonts_are_still_valid() {
    let mut doc = DocumentBuilder::new();
    let _ = doc.add_font(inter_bytes()).unwrap();
    doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
}

#[test]
fn embedding_permissions_are_honoured() {
    let mut bytes = inter_bytes();
    // Patch OS/2 fsType (offset 8 in the OS/2 table) to Restricted License.
    let n = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let os2 = (0..n)
        .map(|i| &bytes[12 + i * 16..28 + i * 16])
        .find(|r| &r[..4] == b"OS/2")
        .map(|r| u32::from_be_bytes([r[8], r[9], r[10], r[11]]) as usize)
        .unwrap();
    bytes[os2 + 8..os2 + 10].copy_from_slice(&0x0002u16.to_be_bytes());
    let mut doc = DocumentBuilder::new();
    assert_eq!(doc.add_font(bytes.clone()).unwrap_err().kind, ErrorKind::InvalidDocument);
    // Bit 8 (no subsetting): the whole font is embedded.
    bytes[os2 + 8..os2 + 10].copy_from_slice(&0x0100u16.to_be_bytes());
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(bytes).unwrap();
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_text(&mut doc, f, 12.0, 72.0, 700.0, "x").unwrap();
    doc.add_page(page).unwrap();
    let out = doc.finish().unwrap();
    let d = Document::open(&out).unwrap();
    let fonts = d.pages().unwrap()[0].resources.get_dictionary("Font").unwrap().clone();
    let (_, f1) = fonts.iter().next().unwrap();
    let cid = dict(&d, &dict(&d, f1).get_array("DescendantFonts").unwrap()[0]);
    let fd = dict(&d, cid.get("FontDescriptor").unwrap());
    let (_, program) = stream_data(&d, fd.get("FontFile2").unwrap());
    let embedded = Font::parse(program).unwrap();
    let original = Font::parse(inter_bytes()).unwrap();
    assert_eq!(embedded.num_glyphs(), original.num_glyphs(), "no subsetting: every glyph is kept");
    let last = original.num_glyphs() - 1;
    assert_eq!(embedded.glyph_data(last).unwrap().len(), original.glyph_data(last).unwrap().len().div_ceil(4) * 4);
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// The Type 0 fonts of the first page, their descendants and descriptors.
fn fonts_of(d: &Document<'_>) -> Vec<(Dictionary, Dictionary, Dictionary)> {
    let fonts = d.pages().unwrap()[0].resources.get_dictionary("Font").unwrap().clone();
    let read = |(_, font): (_, &Object)| {
        let type0 = dict(d, font);
        let cid = dict(d, &type0.get_array("DescendantFonts").unwrap()[0]);
        let descriptor = dict(d, cid.get("FontDescriptor").unwrap());
        (type0, cid, descriptor)
    };
    fonts.iter().map(read).collect()
}

#[test]
fn cff_fonts_embed_as_cidfonttype0() {
    let otf = fixture("TelcharTestCFF.otf");
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(otf.clone()).unwrap();
    assert!((doc.measure(f, "AB", 10.0).unwrap() - 12.4).abs() < 1e-9);
    let mut page = PageBuilder::new(Rect::from_size(200.0, 100.0));
    page.draw_text(&mut doc, f, 20.0, 10.0, 40.0, "BOA.").unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let (type0, cid, fd) = fonts_of(&d).remove(0);
    let base = cid.get_name("BaseFont").unwrap().as_str().unwrap().to_string();
    assert!(base.ends_with("+TelcharTestCFF-Regular") && base.len() == 30, "{base}");
    assert_eq!(type0.get_name("BaseFont").unwrap().as_str().unwrap(), format!("{base}-Identity-H"), "Table 119");
    assert_eq!(type0.get_name("Encoding").unwrap(), "Identity-H");
    assert_eq!(cid.get_name("Subtype").unwrap(), "CIDFontType0");
    assert!(!cid.contains_key("CIDToGIDMap") && !cid.contains_key("DW2"));
    assert!(!fd.contains_key("FontFile2"));
    let (file_dict, program) = stream_data(&d, fd.get("FontFile3").unwrap());
    assert_eq!(file_dict.get_name("Subtype").unwrap(), "CIDFontType0C");
    let program = Cff::parse(&program).unwrap();
    assert!(program.is_cid_keyed());
    assert_eq!(program.num_glyphs(), 5, ".notdef and four characters");
    assert_eq!(fd.get_integer("Flags").unwrap() & 32, 32, "Nonsymbolic: only Standard Latin used");
}

#[test]
fn cff_fonts_that_forbid_subsetting() {
    let mut otf = fixture("TelcharTestCFF.otf");
    let entry = otf.windows(4).position(|w| w == b"OS/2").unwrap() + 8;
    let os2 = u32::from_be_bytes(otf[entry..entry + 4].try_into().unwrap()) as usize;
    otf[os2 + 8..os2 + 10].copy_from_slice(&0x0100u16.to_be_bytes());
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(otf).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(200.0, 100.0));
    page.draw_text(&mut doc, f, 20.0, 10.0, 40.0, "A\u{391}").unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    let (_, cid, fd) = fonts_of(&d).remove(0);
    assert_eq!(cid.get_name("BaseFont").unwrap(), "TelcharTestCFF-Regular", "no subset tag");
    let (_, program) = stream_data(&d, fd.get("FontFile3").unwrap());
    assert_eq!(Cff::parse(&program).unwrap().num_glyphs(), 8 + 1, "all, and one for the second character");
}

/// 9.7.4.3: one font program for both writing modes.
#[test]
fn vertical_text() {
    let mut doc = DocumentBuilder::new();
    doc.set_compress(false);
    let f = doc.add_font(fixture("TelcharTestCID.otf")).unwrap();
    let text = "口I。〳";
    let shaped = doc.shape_vertical(f, text).unwrap();
    assert!(shaped.vertical && !shaped.is_kerned());
    assert_eq!(shaped.advances, [1000.0, 1000.0, 1000.0, 2000.0]);
    assert_eq!(shaped.width(10.0), 50.0);
    assert_eq!(doc.measure_vertical(f, text, 10.0).unwrap(), 50.0);
    let horizontal = doc.shape(f, "。").unwrap();
    assert_ne!(horizontal.glyphs[0], shaped.glyphs[2], "another form");
    assert!(doc.shape_vertical(f, "x").is_err() && doc.measure_vertical(f, "x", 1.0).is_err());
    let mut page = PageBuilder::new(Rect::from_size(200.0, 100.0));
    page.draw_text(&mut doc, f, 10.0, 10.0, 40.0, text).unwrap();
    let height = page.draw_vertical_text(&mut doc, f, 10.0, 100.0, 90.0, text).unwrap();
    assert_eq!(height, 50.0);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let fonts = fonts_of(&d);
    assert_eq!(fonts.len(), 2);
    for ((type0, ..), cmap) in fonts.iter().zip(["Identity-H", "Identity-V"]) {
        assert_eq!(type0.get_name("Encoding").unwrap(), cmap);
        assert!(type0.get_name("BaseFont").unwrap().as_str().unwrap().ends_with(cmap));
    }
    assert_eq!(fonts[0].0.get("DescendantFonts"), fonts[1].0.get("DescendantFonts"));
    let cid = &fonts[0].1;
    let numbers = |o: &Object| o.as_array().unwrap().iter().map(|n| n.as_number().unwrap()).collect::<Vec<_>>();
    assert_eq!(numbers(cid.get("DW2").unwrap()), [879.883, -1000.0]);
    // Displacement and position vector of the narrow letter and of the
    // iteration mark, which is two characters high.
    let w2 = cid.get_array("W2").unwrap();
    assert_eq!(w2.len(), 4);
    assert_eq!(w2[0].as_integer(), Some(i64::from(shaped.codes[1])));
    assert_eq!(numbers(&w2[1]), [-1000.0, 250.0, 879.883]);
    assert_eq!(w2[2].as_integer(), Some(i64::from(shaped.codes[3])));
    assert_eq!(numbers(&w2[3]), [-2000.0, 500.0, 1314.453]);
    // Both forms of the full stop are the same character.
    let source = String::from_utf8_lossy(&bytes).into_owned();
    for code in [horizontal.codes[0], shaped.codes[2]] {
        assert!(source.contains(&format!("<{code:04X}> <3002>")));
    }
}

#[test]
fn vertical_text_in_truetype_fonts() {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(inter_bytes()).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(200.0, 100.0));
    assert_eq!(page.draw_vertical_text(&mut doc, f, 10.0, 100.0, 90.0, "Ab").unwrap(), 20.0);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let (type0, cid, _) = fonts_of(&d).remove(0);
    assert_eq!(type0.get_name("Encoding").unwrap(), "Identity-V");
    assert_eq!(type0.get_name("BaseFont"), cid.get_name("BaseFont"), "Table 119: the same for Type 2 CIDFonts");
    assert!(cid.contains_key("DW2") && cid.contains_key("W2"));
}

/// 14.8.2.3, 14.8.2.6: characters that share a glyph keep distinct codes, so
/// that each one maps to its own Unicode value.
#[test]
fn characters_sharing_a_glyph_get_distinct_codes() {
    let font = Font::parse(inter_bytes()).unwrap();
    let shared = [(' ', '\u{A0}'), ('-', '\u{AD}'), ('\u{3A9}', '\u{2126}'), ('\u{B5}', '\u{3BC}')]
        .into_iter()
        .find(|&(a, b)| font.glyph_index(a).is_some() && font.glyph_index(a) == font.glyph_index(b));
    let (a, b) = shared.expect("the fixture has characters that share a glyph");
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(inter_bytes()).unwrap();
    let shaped = doc.shape(f, &format!("{a}{b}{a}{b}")).unwrap();
    assert_eq!(shaped.glyphs[0], shaped.glyphs[1]);
    assert_ne!(shaped.codes[0], shaped.codes[1]);
    assert_eq!(shaped.codes[..2], shaped.codes[2..]);
    let bytes = one_page(&format!("x{a}{b}"), false);
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let s = String::from_utf8_lossy(&bytes).into_owned();
    let (gid, alias) = (shaped.codes[0], shaped.codes[1]);
    assert!(s.contains(&format!("<{gid:04X}> <{:04X}>", u32::from(a))), "ToUnicode of the first character");
    assert!(s.contains(&format!("<{alias:04X}> <{:04X}>", u32::from(b))), "ToUnicode of the second character");
    assert!(s.contains("/Encoding /Identity-H"));
    let font = dict(&d, &Object::Dictionary(d.pages().unwrap()[0].resources.clone()));
    let fonts = dict(&d, font.get("Font").unwrap());
    let type0 = dict(&d, fonts.iter().next().unwrap().1);
    let descendants = match d.file().resolve(type0.get("DescendantFonts").unwrap()).unwrap() {
        Object::Array(a) => a,
        other => panic!("{other:?}"),
    };
    let cid_font = dict(&d, &descendants[0]);
    let (_, map) = stream_data(&d, cid_font.get("CIDToGIDMap").unwrap());
    let at = usize::from(alias) * 2;
    assert_eq!(map.len(), at + 2);
    assert_eq!(map[at..], gid.to_be_bytes(), "the alias shows the same glyph");
}

/// CFF fonts have no CIDToGIDMap: the program has the glyph twice.
#[test]
fn cff_characters_sharing_a_glyph() {
    for (name, text) in [("TelcharTestCFF.otf", "A\u{391}"), ("TelcharTestCID.otf", "一\u{2F00}")] {
        let mut doc = DocumentBuilder::new();
        doc.set_compress(false);
        let f = doc.add_font(fixture(name)).unwrap();
        let shaped = doc.shape(f, text).unwrap();
        let (gid, alias) = (shaped.codes[0], shaped.codes[1]);
        assert_eq!(shaped.glyphs, vec![gid, gid]);
        assert_ne!(gid, alias);
        let mut page = PageBuilder::new(Rect::from_size(200.0, 100.0));
        page.draw_text(&mut doc, f, 20.0, 10.0, 40.0, text).unwrap();
        doc.add_page(page).unwrap();
        let bytes = doc.finish().unwrap();
        let d = Document::open(&bytes).unwrap();
        assert_eq!(d.check(), vec![]);
        let (type0, cid, fd) = fonts_of(&d).remove(0);
        assert_eq!(type0.get_name("Encoding").unwrap(), "Identity-H");
        let w = cid.get_array("W").unwrap();
        assert_eq!((w[0].as_integer(), w[2].as_integer()), (Some(i64::from(gid)), Some(i64::from(alias))));
        assert_eq!(w[1], w[3], "the same width");
        let (_, program) = stream_data(&d, fd.get("FontFile3").unwrap());
        let program = Cff::parse(&program).unwrap();
        assert_eq!(program.num_glyphs(), 3);
        assert_eq!(program.glyph_bbox(1).unwrap(), program.glyph_bbox(2).unwrap());
        let s = String::from_utf8_lossy(&bytes).into_owned();
        let second = u32::from(text.chars().nth(1).unwrap());
        assert!(s.contains(&format!("<{alias:04X}> <{second:04X}>")), "ToUnicode");
    }
}
