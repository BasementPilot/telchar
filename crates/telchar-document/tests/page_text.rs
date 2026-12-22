//! The text of pages with its positions (9.10, 14.8.2.5, ADR 0039).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use telchar_document::{Document, DocumentBuilder, Layer, PageBuilder, PageText, Quad, Rect, TextLine, TextOptions};

/// A page with content, and entries of its resources besides the fonts F
/// (Helvetica) and V (vertical), and more objects from 9 on.
fn pdf(content: &str, resources: &str, more: &[&str]) -> Vec<u8> {
    let stream = |entries: &str, data: &str| format!("<<{entries}/Length {}>>stream\n{data}\nendstream", data.len());
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
        format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 300]/Contents 4 0 R/Annots 8 0 R\
             /Resources<</Font<</F 5 0 R/V 6 0 R>>{resources}>>>>"
        ),
        stream("", content),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding<</Differences[1/fi/alef/bet/g999]>>>>".into(),
        "<</Type/Font/Subtype/Type0/BaseFont/X/Encoding/UniJIS-UTF16-V/DescendantFonts[7 0 R]>>".into(),
        "<</Type/Font/Subtype/CIDFontType0/BaseFont/X/CIDSystemInfo<</Registry(Adobe)/Ordering(Japan1)/Supplement 6>>\
         /FontDescriptor<</Type/FontDescriptor/FontName/X/Flags 4/FontBBox[0 -120 1000 880]/Ascent 880/Descent -120\
         /ItalicAngle 0/StemV 80/CapHeight 700>>>>"
            .into(),
    ];
    objects.push(more.first().map_or_else(|| "[]".into(), |s| (*s).to_owned()));
    objects.extend(more.iter().skip(1).map(|s| (*s).to_owned()));
    let mut out = b"%PDF-2.0\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
    }
    let (start, size) = (out.len(), objects.len() + 1);
    out.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").bytes());
    offsets.iter().for_each(|offset| out.extend(format!("{offset:010} 00000 n \n").bytes()));
    out.extend(format!("trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n").bytes());
    out
}

fn form(entries: &str, data: &str) -> String {
    format!("<</Type/XObject/Subtype/Form/BBox[0 0 100 100]{entries}/Length {}>>stream\n{data}\nendstream", data.len())
}

fn read(bytes: &[u8], options: &TextOptions<'_>) -> PageText {
    let doc = Document::open(bytes).unwrap();
    let page = &doc.pages().unwrap()[0];
    doc.text_reader(options).unwrap().page(page).unwrap()
}

fn text_of(content: &str) -> PageText {
    read(&pdf(content, "", &[]), &TextOptions::default())
}

fn lines(text: &PageText) -> Vec<String> {
    text.lines().into_iter().map(|line| line.text).collect()
}

/// Each piece of text can have a replacement.
#[test]
fn many_replacements_in_one_item() {
    let content = format!("BT /F 1 Tf {} ET", "/Span<</ActualText(b)/MCID 0>>BDC (x)Tj EMC ".repeat(40_000));
    let text = text_of(&content);
    let start = std::time::Instant::now();
    assert_eq!(text.text_of_item(0, None).matches('b').count(), 40_000);
    assert!(start.elapsed().as_millis() < 1000, "{:?}", start.elapsed());
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

fn assert_area(quad: &Quad, expected: [f64; 4]) {
    let area = quad.bounds();
    let found = [area.llx, area.lly, area.urx, area.ury];
    assert!(found.iter().zip(expected).all(|(a, b)| near(*a, b)), "{found:?} instead of {expected:?}");
}

#[test]
fn glyphs_have_positions() {
    // H is 722 units wide, i 222.
    let text = text_of("BT /F 10 Tf 20 50 Td (Hi) Tj ET");
    assert_eq!(lines(&text), ["Hi"]);
    assert_eq!(text.text(), "Hi\n");
    assert_eq!(text.fonts, ["Helvetica"]);
    let [h, i] = text.glyphs.as_slice() else { panic!("{text:?}") };
    assert_eq!((h.text.as_deref(), h.from, h.size), (Some("H"), (20.0, 50.0), 10.0));
    assert!(near(h.to.0, 27.22) && near(i.from.0, 27.22) && near(i.to.0, 29.44));
    let area = h.quad.bounds();
    assert!(near(area.llx, 20.0) && near(area.urx, 27.22) && area.lly < 50.0 && area.ury > 57.0);
    assert!(h.is_painted && !h.is_artifact && h.item.is_none());
}

#[test]
fn the_text_state_moves_glyphs() {
    // Character spacing 1, word spacing 2, half as wide, 3 higher.
    let text = text_of("BT /F 10 Tf 1 Tc 2 Tw 50 Tz 3 Ts 100 100 Td (H i) Tj [-1000 (i)] TJ ET");
    let from: Vec<f64> = text.glyphs.iter().map(|g| g.from.0).collect();
    let expected = [100.0, 104.11, 107.0, 113.61];
    assert!(from.iter().zip(expected).all(|(a, b)| near(*a, b)), "{from:?}");
    assert!(text.glyphs.iter().all(|g| near(g.from.1, 103.0)));
    // TL, T*, ', ", TD and Tm.
    let text = text_of(
        "BT /F 10 Tf 12 TL 10 200 Td (a) Tj T* (b) Tj (c) ' 1 2 (d) \" 5 -20 TD (e) Tj T* (f) Tj 1 0 0 1 7 8 Tm (g) Tj ET",
    );
    let places: Vec<(f64, f64)> = text.glyphs.iter().map(|g| g.from).collect();
    let expected =
        [(10.0, 200.0), (10.0, 188.0), (10.0, 176.0), (10.0, 164.0), (15.0, 144.0), (15.0, 124.0), (7.0, 8.0)];
    assert_eq!(places, expected);
}

#[test]
fn words_and_lines_are_found() {
    // Words are separated by spaces, by gaps and by lines.
    let text = text_of(
        "BT /F 10 Tf 10 200 Td (Two words) Tj 0 -12 Td [(g) -500 (ap k) -30 (ern)] TJ 100 0 Td (far) Tj \
         16 4 Td /F 6 Tf (up) Tj ET",
    );
    assert_eq!(lines(&text), ["Two words", "g ap kern far up"]);
    let found: Vec<TextLine> = text.lines();
    assert_eq!(found[0].words.len(), 2);
    assert_eq!(found[0].words[1].glyphs, 4..9);
    assert_eq!(text_of("BT /F 10 Tf (   ) Tj ET").lines(), []);
    assert_eq!(text_of("").text(), "");
}

#[test]
fn text_shown_twice_to_look_bold_counts_once() {
    // A word again, a quarter of a point further, and in a third place.
    let text = text_of("BT /F 10 Tf 10 200 Td (Bold) Tj 0.25 0 Td (Bold) Tj 0 -0.2 Td (Bold) Tj 30 0 Td (x) Tj ET");
    assert_eq!(text.glyphs.len(), 13);
    assert_eq!(lines(&text), ["Bold x"]);
    // Not when the glyphs are further apart, or other ones.
    let text = text_of("BT /F 10 Tf 10 200 Td (ll) Tj 1.1 0 Td (l) Tj 0.5 0 Td (I) Tj ET");
    assert_eq!(text.text().trim(), "lllI");
    assert_eq!(text_of("BT /F 10 Tf (a) Tj /F 20 Tf (a) Tj ET").text().trim(), "aa");
}

#[test]
fn turned_text_has_turned_areas() {
    let text = text_of("BT /F 10 Tf 0 1 -1 0 100 50 Tm (Hi there) Tj ET");
    assert_eq!(lines(&text), ["Hi there"]);
    let word = &text.lines()[0].words[0];
    let area = word.quad.bounds();
    assert!(near(area.lly, 50.0) && near(area.ury, 59.44) && area.llx < 100.0 && area.urx > 100.0);
    // The corners start where the text starts.
    assert!(near(word.quad.0[0].1, 50.0) && near(word.quad.0[1].1, 59.44), "{:?}", word.quad);
    let slanted = text_of("q 0.8 0.6 -0.6 0.8 50 50 cm BT /F 10 Tf (Hi) Tj ET Q");
    let quad = &slanted.lines()[0].words[0].quad;
    let edge = (quad.0[1].0 - quad.0[0].0, quad.0[1].1 - quad.0[0].1);
    assert!(near(edge.0, 9.44 * 0.8) && near(edge.1, 9.44 * 0.6), "{edge:?}");
}

#[test]
fn vertical_writing_goes_down() {
    let text = text_of("BT /V 10 Tf 100 200 Td <65E5672C> Tj ET");
    assert_eq!(lines(&text), ["\u{65E5}\u{672C}"]);
    assert_eq!((text.glyphs[0].from, text.glyphs[0].to), ((100.0, 200.0), (100.0, 190.0)));
    assert_area(&text.lines()[0].words[0].quad, [95.0, 180.0, 105.0, 200.0]);
}

#[test]
fn ligatures_and_unknown_glyphs() {
    let text = text_of("BT /F 10 Tf 10 10 Td (\\001x \\004) Tj ET");
    let texts: Vec<Option<&str>> = text.glyphs.iter().map(|g| g.text.as_deref()).collect();
    assert!(matches!(texts[0], Some("fi" | "\u{FB01}")), "{texts:?}");
    assert_eq!(texts[3], None);
    assert!(lines(&text)[0].ends_with("x \u{FFFD}"));
    // Nobody knows the width of the glyph g999.
    assert!(text.faults[0].contains("the width of character code 4"), "{:?}", text.faults);
}

#[test]
fn encodings_of_embedded_fonts_count() {
    // The built-in encoding of a Type 1 font, in which 33 is not "!".
    let program = include_bytes!("../../../tests/fixtures/fonts/TelcharTestType1.pfb");
    let hex: String = program.iter().map(|b| format!("{b:02x}")).collect();
    let program = format!("<</Filter/ASCIIHexDecode/Length {}>>stream\n{hex}>\nendstream", hex.len() + 1);
    let font = |entries: &str| {
        format!(
            "<</Type/Font{entries}/FirstChar 0/LastChar 255/Widths[{}]/FontDescriptor<</Type/FontDescriptor\
             /FontName/X/Flags 32/FontBBox[0 -200 1000 800]/ItalicAngle 0/Ascent 800/Descent -200/CapHeight 700\
             /StemV 80/FontFile 9 0 R>>>>",
            "500 ".repeat(256)
        )
    };
    let text = |entries: &str, string: &str| {
        // The graphics state chooses the font (Table 57).
        let content = format!("/G gs BT ({string}) Tj ET");
        let bytes = pdf(&content, "/ExtGState<</G<</Font[10 0 R 10]>>>>", &["[]", &program, &font(entries)]);
        lines(&read(&bytes, &TextOptions::default()))
    };
    assert_eq!(text("/Subtype/Type1/BaseFont/X", "I!"), ["I\u{FFFD}"]);
    assert_eq!(text("/Subtype/Type1/BaseFont/X/Encoding<</Differences[1/f_f_i/f_i.alt]>>", "\\001\\002"), ["ffifi"]);
    // Code 165 is the infinity sign in the encoding of the font Symbol.
    let symbol = "/Subtype/TrueType/BaseFont/AAAAAA+Symbol/Encoding/MacRomanEncoding";
    assert_eq!(text(symbol, "\\245"), ["\u{2022}"]);
}

#[test]
fn marked_content_tells_more_about_text() {
    let text = text_of(
        "/Artifact BMC BT /F 10 Tf 10 280 Td (7) Tj ET EMC /P<</MCID 3>>BDC BT /F 10 Tf 10 200 Td \
         /Span<</ActualText(Zucker)>>BDC (Zuk-) Tj 0 -12 Td (ker) Tj EMC ( ist) Tj ET EMC",
    );
    assert!(text.glyphs[0].is_artifact && !text.glyphs[1].is_artifact);
    assert_eq!((text.glyphs[0].item, text.glyphs[1].item), (None, Some((3, None))));
    assert_eq!(text.replacements, [(1..8, "Zucker".to_owned())]);
    assert_eq!(lines(&text), ["7", "Zucker ist"]);
    assert_eq!((text.text_of_item(3, None), text.text_of_item(4, None)), ("Zucker ist".into(), String::new()));
    // A replacement for graphics has no place, and the outermost one counts.
    let text = text_of(
        "/Span<</ActualText(no)>>BDC 0 0 1 1 re f EMC /Span<</ActualText(outer)>>BDC /Span<</ActualText(x)>>BDC \
         BT /F 10 Tf (i) Tj ET EMC EMC",
    );
    assert_eq!(lines(&text), ["outer"]);
    // Named property lists.
    let bytes = pdf("/P/M BDC BT /F 9 Tf (a) Tj ET EMC", "/Properties<</M<</MCID 5>>>>", &[]);
    assert_eq!(read(&bytes, &TextOptions::default()).glyphs[0].item, Some((5, None)));
}

#[test]
fn right_to_left_text_is_in_reading_order() {
    // Alef, bet: from left to right in the file, so that bet is read first.
    let text = text_of("BT /F 10 Tf 10 10 Td (\\003\\002 \\003) Tj ET");
    assert_eq!(lines(&text), ["\u{5D1} \u{5D0}\u{5D1}"]);
    let reversed = text_of("BT /F 10 Tf 10 10 Td /ReversedChars BMC (\\002\\003) Tj EMC ET");
    assert_eq!(reversed.glyphs.len(), 2);
    assert_eq!(reversed.glyphs[0].text.as_deref(), Some("\u{5D1}"));
}

#[test]
fn invisible_text_is_marked() {
    let text = text_of("BT /F 10 Tf 3 Tr (scan) Tj 0 Tr ( seen) Tj ET");
    let painted: Vec<bool> = text.glyphs.iter().map(|g| g.is_painted).collect();
    assert_eq!(painted, [false, false, false, false, true, true, true, true, true]);
}

#[test]
fn forms_and_annotations_have_text() {
    let widget = "[<</Type/Annot/Subtype/Widget/Rect[100 100 200 150]/AP<</N 10 0 R>>>>\
                  <</Type/Annot/Subtype/Widget/F 2/Rect[0 0 9 9]/AP<</N 10 0 R>>>>]";
    let inner = form(
        "/Matrix[1 0 0 1 5 0]/Resources<</Font<</F 5 0 R>>/XObject<</X 9 0 R>>>>",
        "/P<</MCID 0>>BDC BT /F 10 Tf (in) Tj ET EMC /X Do",
    );
    let value = form("/Resources<</Font<</F 5 0 R>>>>", "BT /F 10 Tf 10 10 Td (value) Tj ET");
    let bytes = pdf("q 2 0 0 2 10 10 cm /X Do Q", "/XObject<</X 9 0 R>>", &[widget, &inner, &value]);
    let text = read(&bytes, &TextOptions::default());
    assert_eq!(lines(&text), ["in"]);
    assert_eq!((text.glyphs[0].from, text.glyphs[0].size), ((20.0, 10.0), 20.0));
    let id = text.glyphs[0].item.unwrap().1.unwrap();
    assert_eq!((id.number, text.text_of_item(0, Some(id))), (9, "in".into()));
    assert!(text.faults[0].contains("contains itself"), "{:?}", text.faults);
    // The box of 100 x 100 fills the annotation of 100 x 50.
    let text = read(&bytes, &TextOptions { annotations: true, layers: None });
    assert_eq!(lines(&text), ["in", "value"]);
    assert_eq!(text.glyphs[2].from, (110.0, 105.0));
}

#[test]
fn hidden_layers_have_no_text() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf").to_vec()).unwrap();
    let (shown, hidden) =
        (doc.add_layer(Layer::new("shown")).unwrap(), doc.add_layer(Layer::new("no").hidden()).unwrap());
    let mut page = PageBuilder::new(Rect::a5());
    for (layer, text, y) in [(shown, "seen", 100.0), (hidden, "secret", 200.0)] {
        page.begin_layer(layer);
        page.draw_text(&mut doc, font, 12.0, 50.0, y, text).unwrap();
        page.end_layer();
    }
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    assert_eq!(lines(&read(&bytes, &TextOptions::default())), ["seen"]);
    let doc = Document::open(&bytes).unwrap();
    let mut layers = doc.layers().unwrap().unwrap();
    layers.set(hidden.object(), true);
    let text = read(&bytes, &TextOptions { annotations: false, layers: Some(&layers) });
    assert_eq!(lines(&text), ["seen", "secret"]);
}

#[test]
fn text_is_found() {
    let text = text_of("BT /F 10 Tf 10 200 Td (Invoice of the) Tj 0 -12 Td (INVOICE office) Tj ET");
    let found = text.find("the  invoice", true);
    assert_eq!((found.len(), found[0].len()), (1, 2));
    assert!(near(found[0][1].bounds().llx, 10.0) && found[0][1].bounds().ury < found[0][0].bounds().ury);
    assert_eq!((text.find("invoice", true).len(), text.find("Invoice", false).len()), (2, 1));
    // A part of a word: only its characters are marked.
    let part = text.find("ffi", false);
    assert!(part.len() == 1 && part[0][0].bounds().width() < 10.0);
    assert!(text.find("absent", true).is_empty() && text.find(" ", true).is_empty());
}

#[test]
fn damaged_content_gives_what_is_left() {
    let text = text_of("BT /F 10 Tf (good) Tj /None 10 Tf (lost) Tj /F 10 Tf ( again) Tj ET");
    assert_eq!(lines(&text), ["good again"]);
    assert_eq!(text.faults.len(), 2, "{:?}", text.faults);
    let text = text_of("BT /F 10 Tf (start) Tj [ (a) ] ] >> (end");
    assert_eq!(text.lines()[0].text, "start");
    assert!(!text.faults.is_empty());
    let text = text_of("BT (no font) Tj ET");
    assert!(text.glyphs.is_empty() && text.faults[0].contains("without a font"));
}

#[test]
fn damaged_objects_do_not_hide_the_text_around_them() {
    let around = |operators: &str| {
        format!("BT /F 10 Tf 0 50 Td (before) Tj ET {operators} BT /F 10 Tf (after) Tj ET", operators = operators)
    };
    let damaged = "<</Type/Oops";
    let odd = form("/Matrix 9 0 R/Resources 9 0 R", "BT /F 10 Tf 0 30 Td (inside) Tj ET");
    for (operators, resources, more, expected) in [
        ("/X Do", "/XObject<</X 9 0 R>>", ["[]", damaged, "0"], &["before", "after"][..]),
        ("/X gs", "/ExtGState<</X 9 0 R>>", ["[]", damaged, "0"], &["before", "after"]),
        ("/X gs", "/ExtGState 9 0 R", ["[]", damaged, "0"], &["before", "after"]),
        ("/Span /X BDC EMC", "/Properties<</X 9 0 R>>", ["[]", damaged, "0"], &["before", "after"]),
        // An unpaired surrogate.
        ("/Span <</ActualText<FEFFD800>>> BDC EMC", "", ["[]", damaged, "0"], &["before", "after"]),
        ("/X Do", "/XObject<</X 10 0 R>>", ["[]", damaged, &odd], &["before", "inside", "after"]),
        ("", "", [damaged, "0", "0"], &["before", "after"]),
    ] {
        let options = TextOptions { annotations: true, layers: None };
        let text = read(&pdf(&around(operators), resources, &more), &options);
        assert_eq!(lines(&text), expected, "{operators} {resources}");
        assert_eq!(text.faults.len(), 1, "{operators} {resources}: {:?}", text.faults);
    }
}

#[test]
fn states_in_text_objects_have_the_text_matrices_9_4_1() {
    let text = text_of("BT /F 10 Tf 10 100 Td q 1 0 0 1 100 50 Tm (A) Tj Q (B) Tj ET");
    let from: Vec<(f64, f64)> = text.glyphs.iter().map(|g| g.from).collect();
    assert_eq!(from, [(100.0, 50.0), (10.0, 100.0)]);
}

#[test]
fn texts_that_are_used_very_often_are_limited() {
    // A small file, whose replacement text has 200 kB and is used by 6000
    // sequences.
    let more = format!("<</ActualText({})>>", "x".repeat(200_000));
    let content = format!("BT /F 10 Tf {} ET", "/Span /X BDC (a) Tj EMC ".repeat(6000));
    let bytes = pdf(&content, "/Properties<</X 9 0 R>>", &["[]", &more]);
    let doc = Document::open(&bytes).unwrap();
    let error = doc.page_text(&doc.pages().unwrap()[0]).unwrap_err();
    assert_eq!(error.kind, telchar_syntax::ErrorKind::LimitExceeded);

    // Each of these states would be kept.
    let bytes = pdf(&"q ".repeat(1_000_000), "", &[]);
    let doc = Document::open(&bytes).unwrap();
    let error = doc.page_text(&doc.pages().unwrap()[0]).unwrap_err();
    assert_eq!(error.kind, telchar_syntax::ErrorKind::LimitExceeded);
}
