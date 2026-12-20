#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Simple fonts with embedded programs (ISO 32000-2 9.6) and text with
//! ligatures, other forms and from right to left.

use telchar_document::{ContentBuilder, Document, DocumentBuilder, PageBuilder, Rect, ShapedText};
use telchar_filters::{DecodeLimits, decode_stream};
use telchar_fonts::{Cff, Font, Shaping};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, Result};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn font(name: &str) -> Font {
    Font::parse(data(name)).unwrap()
}

/// A file with lines of text in one font, the font dictionary, its font
/// program and the ToUnicode CMap.
fn file(doc: &mut DocumentBuilder, texts: &[ShapedText], object: telchar_syntax::ObjectId) -> Vec<u8> {
    let mut page = PageBuilder::new(Rect::a4());
    let name = page.add_font(object);
    let content = page.content();
    content.begin_text().font(&name, 12.0).leading(16.0).move_text(72.0, 700.0);
    for text in texts {
        content.show(text).next_line();
    }
    content.end_text();
    doc.add_page(page).unwrap();
    std::mem::take(doc).finish().unwrap()
}

struct Parts {
    font: Dictionary,
    descriptor: Dictionary,
    file: Dictionary,
    program: Vec<u8>,
    unicode: String,
    content: String,
}

fn parts(bytes: &[u8]) -> Parts {
    let doc = Document::open(bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let page = &doc.pages().unwrap()[0];
    let stream = |o: &Object| {
        let Some(IndirectBody::Stream(s)) = doc.file().get(o.as_reference().unwrap()).unwrap() else { panic!() };
        let data = decode_stream(&s, &DecodeLimits::default()).unwrap();
        (s.dict, data)
    };
    let dict = |o: &Object| doc.file().resolve(o).unwrap().as_dictionary().unwrap().clone();
    let font = dict(page.resources.get_dictionary("Font").unwrap().iter().next().unwrap().1);
    let descriptor = font.get("FontDescriptor").map(dict).unwrap_or_default();
    let key = if descriptor.contains_key("FontFile2") { "FontFile2" } else { "FontFile3" };
    let (file, program) = descriptor.get(key).map(stream).unwrap_or_default();
    let unicode = String::from_utf8(stream(font.get("ToUnicode").unwrap()).1).unwrap();
    let content = String::from_utf8_lossy(&doc.page_content(page).unwrap()).into_owned();
    Parts { font, descriptor, file, program, unicode, content }
}

fn simple(name: &str, texts: &[&str]) -> (Parts, Vec<Vec<u8>>) {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_simple_font(font(name)).unwrap();
    let shaped: Vec<ShapedText> = texts.iter().map(|t| doc.shape(f, t).unwrap()).collect();
    let codes = shaped.iter().map(|t| t.encoded().as_bytes().to_vec()).collect();
    let object = doc.font_object(f).unwrap();
    (parts(&file(&mut doc, &shaped, object)), codes)
}

#[test]
fn latin_truetype() {
    let (p, codes) = simple("Inter-Regular.ttf", &["Ab c", "Käse – 5 €"]);
    assert_eq!(codes, [b"Ab c".to_vec(), b"K\xE4se \x96 5 \x80".to_vec()]);
    assert_eq!(p.font.get_name("Subtype").unwrap(), "TrueType");
    assert_eq!(p.font.get_name("Encoding").unwrap(), "WinAnsiEncoding");
    assert_eq!((p.font.get_integer("FirstChar"), p.font.get_integer("LastChar")), (Some(32), Some(0xE4)));
    let widths = p.font.get_array("Widths").unwrap();
    assert_eq!(widths.len(), 0xE4 - 32 + 1);
    let original = font("Inter-Regular.ttf");
    let width = f64::from(original.advance(original.glyph_index('K').unwrap())) * 1000.0 / 2048.0;
    assert!((widths[usize::from(b'K') - 32].as_number().unwrap() - width).abs() < 0.001);
    assert_eq!(widths[usize::from(b'Z') - 32].as_number(), Some(0.0), "Z is not used");
    assert_eq!(p.descriptor.get_integer("Flags").unwrap() & 0b10_0100, 32);
    assert!(p.descriptor.get_integer("StemV").unwrap() > 50);
    assert_eq!(p.file.get_integer("Length1"), Some(p.program.len() as i64));
    // The names of the encoding lead to the glyphs through Unicode.
    let embedded = Font::parse(p.program).unwrap();
    assert_eq!(embedded.glyph_index('€'), original.glyph_index('€'));
    assert_eq!(embedded.glyph_index('Z'), None);
    assert!(p.unicode.contains("<96> <2013>"));
}

#[test]
fn symbolic_truetype() {
    let (p, codes) = simple("Inter-Regular.ttf", &["Ωa\u{A0}Ж"]);
    // Further characters have codes that the encoding does not use.
    assert_eq!(codes, [[127, b'a', 160, 129]]);
    assert!(!p.font.contains_key("Encoding"), "9.6.5.4");
    assert_eq!(p.descriptor.get_integer("Flags").unwrap() & 0b10_0100, 4);
    assert!(p.unicode.contains("<7F> <03A9>") && p.unicode.contains("<A0> <00A0>"));
    let (embedded, original) = (Font::parse(p.program).unwrap(), font("Inter-Regular.ttf"));
    for (code, c) in [(127, 'Ω'), (129, 'Ж'), (97, 'a')] {
        assert_eq!(embedded.cmap().get(&(0xF000 + code)).copied(), original.glyph_index(c));
    }
}

#[test]
fn type1_with_cff() {
    // A Type 1 program, a CFF font and a CID-keyed one.
    let (p, codes) = simple("TelcharTestType1.pfb", &["ÉIO"]);
    assert_eq!(codes, [b"\xC9IO"]);
    assert_eq!(p.font.get_name("Subtype").unwrap(), "Type1");
    assert_eq!(p.font.get_name("Encoding").unwrap(), "WinAnsiEncoding");
    assert_eq!(p.file.get_name("Subtype").unwrap(), "Type1C");
    assert_eq!(p.descriptor.get_integer("StemV"), Some(80));
    let cff = Cff::parse(&p.program).unwrap();
    assert_eq!(cff.glyph_names().unwrap().unwrap(), [".notdef", "I", "O", "Eacute"]);

    let (p, codes) = simple("TelcharTestCID.otf", &["口"]);
    assert_eq!(codes, [[127]]);
    let encoding = p.font.get_dictionary("Encoding").unwrap();
    assert_eq!(encoding.get_name("BaseEncoding").unwrap(), "WinAnsiEncoding");
    let differences = encoding.get_array("Differences").unwrap();
    assert_eq!(differences[0].as_integer(), Some(127));
    assert_eq!(differences[1].as_name().unwrap(), "uni53E3");
    assert_eq!(Cff::parse(&p.program).unwrap().glyph_names().unwrap().unwrap(), [".notdef", "uni53E3"]);
    assert_eq!(p.descriptor.get_integer("Flags").unwrap() & 4, 4);
}

#[test]
fn variable_fonts() {
    for name in ["TelcharTestVF.ttf", "TelcharTestVF.otf"] {
        for is_simple in [true, false] {
            let bold = font(name).instance(&[(*b"wght", 700.0)]).unwrap();
            let mut doc = DocumentBuilder::new();
            let f = if is_simple { doc.add_simple_font(bold) } else { doc.add_parsed_font(bold) }.unwrap();
            let text = doc.shape(f, "IOV").unwrap();
            assert_eq!(text.advances[0], 310.0);
            let object = doc.font_object(f).unwrap();
            let bytes = file(&mut doc, &[text], object);
            let opened = Document::open(&bytes).unwrap();
            assert_eq!(opened.check(), vec![]);
            assert!(String::from_utf8_lossy(&bytes).contains("700wght"));
        }
    }
}

#[test]
fn limits_of_simple_fonts() {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_simple_font(font("Inter-Regular.ttf")).unwrap();
    let inter = font("Inter-Regular.ttf");
    let many: Vec<char> =
        inter.cmap().keys().filter_map(|&c| char::from_u32(c)).filter(|&c| c != ' ').take(256).collect();
    let all: String = many[..254].iter().collect();
    let text = doc.shape(f, &all).unwrap();
    let distinct: std::collections::BTreeSet<u16> = text.codes.iter().copied().collect();
    assert_eq!(distinct.len(), 254);
    assert!(!distinct.contains(&32), "32 is for the space (9.3.3)");
    assert_eq!(doc.shape(f, " ").unwrap().codes, [32]);
    let last: String = many[254..].iter().collect();
    assert!(matches!(doc.shape(f, &last).unwrap_err().kind, ErrorKind::LimitExceeded));
    // Used characters remain available.
    assert_eq!(doc.shape(f, &all).unwrap().codes, text.codes);

    for error in [
        doc.shape_vertical(f, "a").unwrap_err(),
        doc.measure_vertical(f, "a", 1.0).unwrap_err(),
        doc.vertical_font_object(f).unwrap_err(),
        doc.shape_with(f, "a", &Shaping { vertical: true, ..Shaping::default() }).unwrap_err(),
    ] {
        assert!(error.to_string().contains("9.7.1"));
    }
}

fn layout(text: &str, shaping: &Shaping) -> (ShapedText, Parts) {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(data("TelcharTestLayout.ttf")).unwrap();
    let shaped = doc.shape_with(f, text, shaping).unwrap();
    let object = if shaping.vertical { doc.vertical_font_object(f) } else { doc.font_object(f) }.unwrap();
    let bytes = file(&mut doc, std::slice::from_ref(&shaped), object);
    (shaped, parts(&bytes))
}

#[test]
fn ligatures_stand_for_several_characters() {
    let (text, p) = layout("affix", &Shaping::default());
    assert_eq!((text.glyphs.len(), text.codes.len(), text.replacements.len()), (3, 3, 0));
    // One code for three characters (9.10.3).
    assert!(p.unicode.contains(&format!("<{:04X}> <006600660069>", text.codes[1])));
    assert!(p.font.get_name("Subtype").unwrap() == "Type0");
    // Kerning applies to the glyphs: that of the ligature with a.
    let (text, _) = layout("fia", &Shaping::default());
    assert_eq!(text.kerning, [-30.0, 0.0]);
    let (text, _) = layout("fia", &Shaping::default().with_feature(b"kern", 0));
    assert!(!text.is_kerned());

    // The same glyph for another text has another code.
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(data("TelcharTestLayout.ttf")).unwrap();
    let small = doc.shape_with(f, "a", &Shaping::default().with_feature(b"smcp", 1)).unwrap();
    let plain = doc.shape(f, "a").unwrap();
    assert_ne!(small.codes, plain.codes);
    assert!(doc.shape_with(f, "Ω", &Shaping::default()).is_err());
}

#[test]
fn simple_fonts_with_other_forms() {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_simple_font(font("TelcharTestLayout.ttf")).unwrap();
    let text = doc.shape_with(f, "affi", &Shaping::default()).unwrap();
    assert_eq!(text.encoded().as_bytes(), [b'a', 127]);
    let small = doc.shape_with(f, "a", &Shaping::default().with_feature(b"smcp", 1)).unwrap();
    assert_eq!(small.encoded().as_bytes(), [129]);
    let object = doc.font_object(f).unwrap();
    let p = parts(&file(&mut doc, &[text, small.clone()], object));
    assert!(p.unicode.contains("<7F> <006600660069>") && p.unicode.contains("<81> <0061>"));
    assert_eq!(Font::parse(p.program).unwrap().cmap().get(&0xF081), Some(&small.glyphs[0]));
}

#[test]
fn text_from_right_to_left() {
    let (text, p) = layout("بلا با", &Shaping::default());
    let logical = font("TelcharTestLayout.ttf").shape("بلا با", &Shaping::default()).unwrap();
    let expected: Vec<u16> = logical.clusters.iter().rev().map(|c| c.glyphs[0]).collect();
    assert_eq!(text.glyphs, expected);
    assert_eq!(text.kerning, [0.0, 0.0, 0.0, -20.0, 0.0]);
    // The first word is the right one, and the space belongs to the left.
    assert_eq!((&text.replacements[..], &text.reversed_words[..]), (&[][..], &[3..5, 0..3][..]));
    assert!(p.unicode.contains("<06440627>"));

    // Strings in the order of reading, also within the word, where kerning
    // divides it, and then a step to the right end, so that the widths agree.
    let code = |i: usize| format!("{:04X}", text.codes[i]);
    let left: f64 = text.advances[..3].iter().sum();
    let right = text.width_units();
    let (last, first) = (text.advances[3], text.advances[4]);
    assert_eq!(right, left + last + first - 20.0);
    let expected = format!(
        "/ReversedChars BMC\n[{} <{}>] TJ\n[{} <{}>] TJ\n[{} <{}>] TJ\n[{}] TJ\nEMC",
        first - right,
        code(4),
        right - left,
        code(3),
        left + last,
        [code(0), code(1), code(2)].concat(),
        left - right
    );
    assert!(p.content.contains(&expected), "{}\n{expected}", p.content);
}

#[test]
fn spacing_of_text_from_right_to_left() {
    let (text, _) = layout("با با", &Shaping::default());
    let fails = |content: &mut ContentBuilder| std::mem::take(content).finish().is_err();
    let mut c = ContentBuilder::new();
    c.begin_text().character_spacing(1.0).show(&text).end_text();
    assert!(fails(&mut c));
    // The spacing ends with the graphics state, and word spacing has no
    // effect on codes of two bytes.
    let mut c = ContentBuilder::new();
    c.save().begin_text().character_spacing(1.0).end_text().restore();
    c.begin_text().word_spacing(1.0).show(&text).end_text();
    assert!(!fails(&mut c));
    let mut c = ContentBuilder::new();
    c.begin_text()
        .show_next_line_spaced(0.0, 1.0, &ShapedText { reversed_words: Vec::new(), ..text.clone() })
        .show(&text);
    c.end_text();
    assert!(fails(&mut c));
    let mut c = ContentBuilder::new();
    c.begin_text().show_next_line(&text).end_text();
    assert!(fails(&mut c));
    for words in [[0..2, 2..4], [0..3, 2..5], [0..4, 4..9]] {
        let mut c = ContentBuilder::new();
        c.begin_text().show(&ShapedText { reversed_words: words.to_vec(), ..text.clone() }).end_text();
        assert!(fails(&mut c));
    }
    // Justified: the space is wider.
    let mut c = ContentBuilder::new();
    c.begin_text().show_adjusted(&text, &[0.0, 0.0, -500.0, 0.0, 0.0]).end_text();
    let content = String::from_utf8(c.finish().unwrap()).unwrap();
    let left: f64 = text.advances[..3].iter().sum::<f64>() + 500.0;
    assert!(content.contains(&format!("[{} <", -left)), "{content}");
}

#[test]
fn groups_of_glyphs() {
    // The mark remains after the ligature of the letters around it.
    let (text, p) = layout("لَا", &Shaping::default());
    assert_eq!((text.glyphs.len(), text.reversed_words.len()), (2, 1));
    assert!(p.unicode.contains("<2060>") && p.unicode.contains("<0644064E0627>"));
    // Parts before and after a group are outside of its marked content.
    let mixed = ShapedText { replacements: vec![(1..2, "x".to_owned())], reversed_words: Vec::new(), ..text };
    let mut content = ContentBuilder::new();
    content.begin_text().show(&mixed).end_text();
    let content = String::from_utf8(content.finish().unwrap()).unwrap();
    let order: Vec<usize> = ["Tj", "BDC", "EMC"].iter().map(|op| content.find(op).unwrap()).collect();
    assert!(order.is_sorted() && content.contains("/Span <</ActualText (x)>> BDC"), "{content}");

    let mut content = ContentBuilder::new();
    content.begin_text().show_next_line(&mixed).end_text();
    assert!(content.finish().unwrap_err().to_string().contains("14.6"));
    let mut content = ContentBuilder::new();
    content.begin_text().show(&ShapedText { replacements: vec![(1..5, String::new())], ..mixed }).end_text();
    assert!(content.finish().is_err());
}

#[test]
fn vertical_text_with_kerning() -> Result<()> {
    let vertical = Shaping { vertical: true, ..Shaping::default() };
    let (text, p) = layout("一。", &vertical);
    assert_eq!(
        (text.vertical, &text.advances[..], &text.kerning[..]),
        (true, &[1000.0, 1000.0][..], &[-80.0, 0.0][..])
    );
    assert_eq!(text.width(10.0), 19.2);
    // The number is subtracted from the position, which is negative.
    assert!(p.content.contains(" -80 <"), "{}", p.content);

    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(data("TelcharTestLayout.ttf"))?;
    assert_eq!(doc.shape_vertical(f, "一。")?, text);
    assert_eq!(doc.measure_vertical(f, "一。", 10.0)?, 19.2);
    doc.set_kerning(false);
    assert_eq!(doc.measure_vertical(f, "一。", 10.0)?, 20.0);
    assert!(!doc.shape_vertical(f, "一。")?.is_kerned());
    Ok(())
}

/// Text of the font with rules for marks, its content and what is read from
/// it.
fn with_marks(text: &str) -> (ShapedText, String, String) {
    with_font("TelcharTestMarks.ttf", text)
}

fn with_font(name: &str, text: &str) -> (ShapedText, String, String) {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(data(name)).unwrap();
    let shaped = doc.shape_with(f, text, &Shaping::default()).unwrap();
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_shaped_text(&mut doc, f, 10.0, 50.0, 600.0, &shaped).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let page = &doc.pages().unwrap()[0];
    let content = String::from_utf8_lossy(&doc.page_content(page).unwrap()).into_owned();
    (shaped, content, doc.page_text(page).unwrap().text())
}

#[test]
fn marks_have_places() {
    let (text, content, read) = with_marks("x\u{301}x");
    assert_eq!(text.offsets, [(0.0, 0.0), (-400.0, 200.0), (0.0, 0.0)]);
    // The mark takes back its own width.
    assert_eq!((&text.advances[..], &text.kerning[..]), (&[500.0, 200.0, 500.0][..], &[0.0, -200.0, 0.0][..]));
    assert_eq!(text.width(10.0), 10.0);
    let code = |i: usize| format!("{:04X}", text.codes[i]);
    let expected = format!("[<{}> 400] TJ\n2 Ts\n[<{}> -200] TJ\n0 Ts\n[<{}>] TJ\nET", code(0), code(1), code(2));
    assert!(content.contains(&expected), "{content}\n{expected}");
    assert_eq!(read, "x\u{301}x\n");

    // Text without marks is as before.
    let (text, content, _) = with_marks("xx");
    assert!(text.offsets.is_empty() && !content.contains("Ts"));
    // Several marks, and a letter that the font divides.
    assert_eq!(with_marks("x\u{323}\u{302}\u{301} ab\u{301} dx").2, "x\u{323}\u{302}\u{301} ab\u{301} dx\n");
}

#[test]
fn letters_change_places() {
    let read = |text: &str| with_font("TelcharTestSyllables.ttf", text);
    // Text is read in the order of writing, though the glyphs are in another.
    for text in [
        "\u{915}\u{93F}\u{924}\u{93F}",
        "\u{930}\u{94D}\u{915}\u{94D}\u{937}\u{93F}\u{902} \u{915}\u{94D}\u{930}",
        "\u{1780}\u{17D2}\u{179A}\u{17C4}\u{1780}",
        "\u{1004}\u{103A}\u{1039}\u{1000}\u{1031} \u{1000}\u{103C}\u{102F}",
        "\u{DBB}\u{DCA}\u{200D}\u{D9A}\u{DD9}",
        "\u{A98F}\u{A9C0}\u{A9A0}\u{A9BA}\u{A9B4}",
    ] {
        let (shaped, content, found) = read(text);
        assert_eq!(found, format!("{text}\n"), "{}", text.escape_unicode());
        // The first glyph of a syllable has its text, and the others none.
        assert!(shaped.replacements.is_empty() && !content.contains("ActualText"));
    }
    // The circle is seen, but not read.
    let (shaped, _, found) = read("\u{93F}");
    assert_eq!((shaped.glyphs.len(), found.as_str()), (2, "\u{93F}\n"));
}

#[test]
fn marks_from_right_to_left() {
    let (text, content, read) = with_marks("ب\u{64E}ب ل\u{650}ن");
    assert_eq!(read, "ب\u{64E}ب ل\u{650}ن\n");
    assert_eq!(text.reversed_words.len(), 2);
    // The letter is shown before its mark, and the height is restored.
    let first = format!("<{:04X}>", text.codes[text.codes.len() - 1]);
    let mark = format!("<{:04X}>", text.codes[text.codes.len() - 2]);
    assert!(content.find(&first).unwrap() < content.find(&mark).unwrap());
    assert!(content.contains("-0.2 Ts") && content.trim_end().contains("0 Ts"), "{content}");
    // Letters that meet are at different heights, and can be read, too.
    assert_eq!(with_marks("ينى بنن").2, "ينى بنن\n");
}

#[test]
fn marks_and_the_text_state() {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(data("TelcharTestMarks.ttf")).unwrap();
    let text = doc.shape_with(f, "x\u{301}", &Shaping::default()).unwrap();
    let word = doc.shape_with(f, "ب\u{64E}", &Shaping::default()).unwrap();
    let name = telchar_syntax::Name::from_static("F0");
    let content = |change: &dyn Fn(&mut ContentBuilder)| {
        let mut content = ContentBuilder::new();
        content.begin_text();
        change(&mut content);
        content.finish().map(|c| String::from_utf8(c).unwrap())
    };
    // The rise of the text itself remains.
    let raised = content(&|c| {
        c.font(&name, 20.0).text_rise(3.0).show(&text).end_text();
    });
    let expected = format!("7 Ts\n[<{:04X}> -200] TJ\n3 Ts\nET\n", text.codes[1]);
    assert!(raised.as_ref().unwrap().ends_with(&expected), "{raised:?}");
    // The font size is part of the graphics state.
    let after = content(&|c| {
        c.end_text().save().begin_text().font(&name, 20.0).end_text().restore().begin_text().show(&text).end_text();
    });
    assert!(after.unwrap_err().to_string().contains("font size"));
    for text in [&text, &word] {
        let spaced = content(&|c| {
            c.font(&name, 20.0).character_spacing(1.0).show(text).end_text();
        });
        assert!(spaced.unwrap_err().to_string().contains("spacing"));
        let line = content(&|c| {
            c.font(&name, 20.0).show_next_line(text).end_text();
        });
        assert!(line.unwrap_err().to_string().contains("9.4.3"));
        let wrong = ShapedText { offsets: vec![(0.0, 0.0)], ..text.clone() };
        let wrong = content(&|c| {
            c.font(&name, 20.0).show(&wrong).end_text();
        });
        assert!(wrong.unwrap_err().to_string().contains("offsets"));
    }
    // Without kerning, marks keep their own metrics, and ' can show them.
    let plain = ShapedText { replacements: Vec::new(), ..text.without_kerning() };
    assert!(
        content(&|c| {
            c.show_next_line(&plain).end_text();
        })
        .is_ok()
    );
}

#[test]
fn marks_without_kerning_and_in_justified_lines() {
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(data("TelcharTestMarks.ttf")).unwrap();
    let wide = doc.shape_with(f, "V\u{301}o x\u{301}", &Shaping::default()).unwrap().justified(10.0, 30.0);
    assert!((wide.width(10.0) - 30.0).abs() < 1e-6);
    assert_eq!(wide.offsets.len(), 6);
    // Switching kerning off does not change the places of marks.
    doc.set_kerning(false);
    let plain = doc.shape_with(f, "V\u{301}o", &Shaping::default()).unwrap();
    assert_eq!((plain.width(10.0), plain.offsets[1]), (10.0, (-350.0, -50.0)));
    // A simple font has no second font for other codes, but marks as well.
    let simple = doc.add_simple_font(font("TelcharTestMarks.ttf")).unwrap();
    let text = doc.shape_with(simple, "x\u{301}", &Shaping::default()).unwrap();
    assert_eq!((text.single_byte, text.offsets[1]), (true, (-400.0, 200.0)));
}

#[test]
fn marks_in_vertical_text() {
    let mut doc = DocumentBuilder::new();
    doc.set_compress(false);
    let font = doc.add_font(data("TelcharTestMarks.ttf")).unwrap();
    let mut page = PageBuilder::new(Rect::a4());
    let plain = page.draw_vertical_text(&mut doc, font, 10.0, 100.0, 800.0, "xa").unwrap();
    let height = page.draw_vertical_text(&mut doc, font, 10.0, 200.0, 800.0, "x\u{301}\u{323}a").unwrap();
    assert_eq!(height, plain);
    // The same mark at another letter has another place, so another code.
    page.draw_vertical_text(&mut doc, font, 10.0, 300.0, 800.0, "b\u{301}").unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let text = doc.page_text(&doc.pages().unwrap()[0]).unwrap().text();
    assert!(text.contains('x') && text.matches('\u{301}').count() == 2, "{text:?}");
    // On the letters as in horizontal text. There, the acute is 100 to the
    // right of x and 200 above its usual place. Here, the position vector of x
    // is (250, 880), and the marks follow 1000 further down.
    let metrics = w2(&doc);
    for place in [[150.0, -320.0], [50.0, 530.0], [100.0, -70.0]] {
        assert_eq!(metrics.iter().filter(|m| m[1..] == place).count(), 1, "{place:?} {metrics:?}");
    }
}

/// The vertical metrics of single codes: advance and position vector.
fn w2(doc: &Document<'_>) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    for id in doc.file().object_ids() {
        let Ok(Some(IndirectBody::Object(Object::Dictionary(dict)))) = doc.file().get(id) else { continue };
        for list in dict.get_array("W2").unwrap_or_default().iter().filter_map(Object::as_array) {
            let numbers: Vec<f64> = list.iter().map(|n| n.as_number().unwrap()).collect();
            out.extend(numbers.as_chunks::<3>().0);
        }
    }
    out
}
