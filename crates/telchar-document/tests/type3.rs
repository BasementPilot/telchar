//! Type 3 fonts (9.6.4): writing, text, diagnostics.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_document::{
    ContentBuilder, Document, DocumentBuilder, Element, FillRule, FormBuilder, ImageSource, InlineImage, Matrix,
    Operation, PageBuilder, Rect, ResourceKind, StandardType, StencilMask, TextRenderingMode, TilingPattern, Type3Font,
    Type3Glyph, decode::decode_stream, parse_content,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, ObjectId, Stream};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

/// The example in 9.6.4: a square without and a triangle with colours.
fn example() -> Type3Font {
    let mut font = Type3Font::new("Example", 1000.0);
    let mut square = Type3Glyph::uncolored(1000.0, Rect::new(-36.0, -36.0, 786.0, 786.0));
    square.content().line_width(72.0).rect(0.0, 0.0, 750.0, 750.0).fill_stroke(FillRule::NonZero);
    let mut triangle = Type3Glyph::colored(1000.0, Rect::new(-70.0, -36.0, 820.0, 840.0));
    triangle.content().line_width(72.0).fill_rgb(0.2, 0.6, 0.8).stroke_rgb(0.1, 0.3, 0.4);
    triangle.content().move_to(0.0, 0.0).line_to(375.0, 750.0).line_to(750.0, 0.0);
    triangle.content().close_path().fill_stroke(FillRule::NonZero);
    font.add_glyph('a', square).unwrap().add_glyph('b', triangle).unwrap();
    font
}

fn page() -> PageBuilder {
    PageBuilder::new(Rect::a5())
}

fn finish(doc: DocumentBuilder) -> Vec<u8> {
    let bytes = doc.finish().unwrap();
    assert_eq!(Document::open(&bytes).unwrap().check(), []);
    bytes
}

/// The dictionary of the only Type 3 font.
fn font_of(doc: &Document<'_>) -> Dictionary {
    let fonts = doc.file().object_ids().filter_map(|id| match doc.file().get(id) {
        Ok(Some(IndirectBody::Object(Object::Dictionary(d))))
            if d.get_name("Subtype").is_some_and(|s| *s == "Type3") =>
        {
            Some(d)
        }
        _ => None,
    });
    let mut fonts: Vec<Dictionary> = fonts.collect();
    assert_eq!(fonts.len(), 1);
    fonts.remove(0)
}

fn stream(doc: &Document<'_>, id: ObjectId) -> String {
    let Some(IndirectBody::Stream(s)) = doc.file().get(id).unwrap() else { panic!("{id} is not a stream") };
    String::from_utf8(decode_stream(&s).unwrap()).unwrap()
}

fn text(object: &Object) -> String {
    String::from_utf8(telchar_syntax::to_vec(object).unwrap()).unwrap()
}

#[test]
fn the_example_of_the_standard() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_type3_font(example()).unwrap();
    let mut first = page();
    let width = first.draw_text(&mut doc, font, 15.0, 300.0, 400.0, "ab").unwrap();
    assert!((width - 30.0).abs() < 1e-9);
    doc.add_page(first).unwrap();
    let bytes = finish(doc);
    let read = Document::open(&bytes).unwrap();
    let content = read.page_content(&read.pages().unwrap()[0]).unwrap();
    assert!(String::from_utf8(content).unwrap().contains("(ab) Tj"));
    let dict = font_of(&read);
    let entry = |key: &str| text(&read.file().resolve(dict.get(key).unwrap()).unwrap());
    assert_eq!(entry("FontBBox"), "[-70 -36 820 840]");
    assert_eq!(entry("FontMatrix"), "[0.001 0 0 0.001 0 0]");
    assert_eq!((entry("FirstChar"), entry("LastChar")), ("97".into(), "98".into()));
    assert_eq!(entry("Widths"), "[1000 1000]");
    assert!(dict.get_reference("Widths").is_some(), "should be indirect");
    assert_eq!(entry("Encoding"), "<</Type /Encoding /Differences [97 /uni0061 /uni0062]>>");
    let procedures = dict.get_dictionary("CharProcs").unwrap();
    let state = "1 w 0 J 0 j 10 M [] 0 d\n";
    let square = stream(&read, procedures.get_reference("uni0061").unwrap());
    assert_eq!(square, format!("1000 0 -36 -36 786 786 d1\n{state}72 w\n0 0 750 750 re\nB\n"));
    let triangle = stream(&read, procedures.get_reference("uni0062").unwrap());
    assert!(triangle.starts_with(&format!("1000 0 d0\n{state}72 w\n0.2 0.6 0.8 rg\n")), "{triangle}");
    let unicode = stream(&read, dict.get_reference("ToUnicode").unwrap());
    assert!(unicode.contains("<00> <FF>") && unicode.contains("<61> <0061>\n<62> <0062>\n"), "{unicode}");
    let descriptor = read.file().get_dictionary(dict.get_reference("FontDescriptor").unwrap()).unwrap();
    // Fixed pitch and nonsymbolic.
    assert_eq!(descriptor.get_integer("Flags"), Some(33));
    assert_eq!(descriptor.get_name("FontName").unwrap().as_bytes(), b"Example");
}

#[test]
fn metrics_and_codes() {
    let mut doc = DocumentBuilder::new();
    // Glyph space in pixels of a bitmap font, slanted.
    let mut font = Type3Font::new("Pixels", 8.0);
    font.set_matrix(Matrix { a: 0.125, b: 0.0, c: 0.03, d: 0.125, e: 0.0, f: 0.0 }).set_italic_angle(-13.0);
    font.add_glyph(' ', Type3Glyph::space(4.0)).unwrap();
    for (c, width) in [('é', 6.0), ('Ω', 8.0), ('😀', 8.0)] {
        let mut glyph = Type3Glyph::uncolored(width, Rect::from_size(width, 8.0));
        glyph.content().rect(0.0, 0.0, width - 1.0, 7.0).fill(FillRule::NonZero);
        font.add_glyph(c, glyph).unwrap();
    }
    assert!(font.add_glyph('é', Type3Glyph::space(1.0)).is_err());
    let font = doc.add_type3_font(font).unwrap();
    assert!((doc.measure(font, "é Ω", 16.0).unwrap() - (12.0 + 8.0 + 16.0)).abs() < 1e-9);
    let shaped = doc.shape(font, "Ω é😀").unwrap();
    assert_eq!(shaped.codes, [128, 32, 233, 129]);
    assert_eq!(shaped.advances, [1000.0, 500.0, 750.0, 1000.0]);
    assert_eq!(shaped.encoded().as_bytes(), [128, 32, 233, 129]);
    let mut first = page();
    let name = first.add_font(doc.font_object(font).unwrap());
    first.content().begin_text().font(&name, 16.0).word_spacing(5.0).show_adjusted(&shaped, &[0.0, 100.0]).end_text();
    doc.add_page(first).unwrap();
    let bytes = finish(doc);
    let read = Document::open(&bytes).unwrap();
    let dict = font_of(&read);
    assert_eq!(
        text(dict.get_dictionary("Encoding").unwrap().get("Differences").unwrap()),
        "[32 /uni0020 128 /uni03A9 /u1F600 233 /uni00E9]"
    );
    let widths = read.file().resolve(dict.get("Widths").unwrap()).unwrap();
    let widths = widths.as_array().unwrap();
    assert_eq!(widths.len(), 233 - 32 + 1);
    assert_eq!((&widths[0], &widths[1], &widths[201]), (&Object::from(4), &Object::from(0), &Object::from(6)));
    let unicode = stream(&read, dict.get_reference("ToUnicode").unwrap());
    assert!(unicode.contains("<81> <D83DDE00>"), "{unicode}");
    let descriptor = read.file().get_dictionary(dict.get_reference("FontDescriptor").unwrap()).unwrap();
    assert_eq!(descriptor.get_integer("Flags"), Some(4 | 64));
    let content = read.page_content(&read.pages().unwrap()[0]).unwrap();
    let shown = parse_content(&content).unwrap().into_iter().find(|op| op.operator == b"TJ").unwrap();
    assert_eq!(shown.operands[0].as_array().unwrap().len(), 3);
}

#[test]
fn what_type3_fonts_cannot_do() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_type3_font(example()).unwrap();
    assert!(doc.shape(font, "abc").unwrap_err().message.contains("U+0063"));
    assert!(doc.measure(font, "c", 1.0).is_err());
    assert!(doc.font(font).is_err());
    assert!(doc.shape_vertical(font, "a").is_err());
    assert!(doc.measure_vertical(font, "a", 1.0).is_err());
    assert!(doc.vertical_font_object(font).is_err());
    assert!(doc.add_field_font(font).is_err());

    let fails = |font: Type3Font| DocumentBuilder::new().add_type3_font(font).unwrap_err();
    assert!(fails(Type3Font::new("Empty", 1000.0)).message.contains("at least one"));
    let one = |name: &str, units: f64, glyph: Type3Glyph| {
        let mut font = Type3Font::new(name, units);
        font.add_glyph('x', glyph).unwrap();
        font
    };
    for name in ["", "a b", "a/b", "ä"] {
        assert!(fails(one(name, 1000.0, Type3Glyph::space(1.0))).message.contains("name"), "{name}");
    }
    for units in [0.0, f64::NAN, f64::INFINITY] {
        assert!(fails(one("X", units, Type3Glyph::space(1.0))).message.contains("FontMatrix"), "{units}");
    }
    let mut slanted = example();
    slanted.set_italic_angle(f64::NAN);
    assert!(fails(slanted).message.contains("angle"));
    assert!(fails(one("X", 1.0, Type3Glyph::space(f64::NAN))).message.contains("finite"));
    let mut open = Type3Glyph::space(1.0);
    open.content().save();
    let error = fails(one("X", 1.0, open));
    assert!(error.message.starts_with("glyph U+0078: q and Q"), "{error}");
    let mut many = Type3Font::new("Many", 1.0);
    for c in (0x4E00..).filter_map(char::from_u32).take(257) {
        many.add_glyph(c, Type3Glyph::space(1.0)).unwrap();
    }
    assert_eq!(fails(many).kind, ErrorKind::LimitExceeded);
}

/// Everything that a glyph or pattern without colours must not paint, also
/// if a form does it.
#[test]
fn uncolored_content() {
    let mut doc = DocumentBuilder::new();
    let picture = ImageSource::from_bytes(include_bytes!("../../../tests/fixtures/images/rgb8.png")).unwrap();
    let image = doc.add_image(&picture).unwrap();
    let mask = StencilMask::new(8, 1, vec![0x55], true).unwrap();
    let stencil = doc.add_stencil_mask(&mask).unwrap();
    let mut form = |paint: &dyn Fn(&mut FormBuilder)| {
        let mut form = FormBuilder::new(Rect::from_size(9.0, 9.0));
        paint(&mut form);
        doc.add_form(form).unwrap()
    };
    let plain = form(&|f| {
        f.content().rect(0.0, 0.0, 5.0, 5.0).fill(FillRule::NonZero);
    });
    let gray = form(&|f| {
        f.content().fill_gray(0.5);
    });
    let with = |id: ObjectId| {
        move |f: &mut FormBuilder| {
            let name = f.resources().add(ResourceKind::XObject, id);
            f.content().draw_xobject(&name);
        }
    };
    let with_gray = form(&with(gray));
    let with_image = form(&with(image));
    let with_stencil = form(&with(stencil));
    for (id, allowed) in [
        (image, false),
        (stencil, true),
        (plain, true),
        (gray, false),
        (with_gray, false),
        (with_image, false),
        (with_stencil, true),
    ] {
        for colored in [false, true] {
            let bbox = Rect::from_size(9.0, 9.0);
            let mut font = Type3Font::new("X", 9.0);
            let mut glyph = if colored { Type3Glyph::colored(9.0, bbox) } else { Type3Glyph::uncolored(9.0, bbox) };
            let name = font.resources().add(ResourceKind::XObject, id);
            glyph.content().draw_xobject(&name);
            font.add_glyph('x', glyph).unwrap();
            assert_eq!(doc.add_type3_font(font).is_ok(), allowed || colored, "font {id}");

            let mut pattern =
                if colored { TilingPattern::colored(bbox, 9.0, 9.0) } else { TilingPattern::uncolored(bbox, 9.0, 9.0) };
            let name = pattern.resources().add(ResourceKind::XObject, id);
            pattern.content().draw_xobject(&name);
            assert_eq!(doc.add_tiling_pattern(pattern).is_ok(), allowed || colored, "pattern {id}");
        }
    }
    let gray = ImageSource::from_bytes(include_bytes!("../../../tests/fixtures/images/gray1.png")).unwrap();
    for (inline, allowed) in [(InlineImage::new(&gray).unwrap(), false), (InlineImage::stencil(&mask).unwrap(), true)] {
        let mut font = Type3Font::new("X", 9.0);
        let mut glyph = Type3Glyph::uncolored(9.0, Rect::from_size(9.0, 9.0));
        glyph.content().draw_inline_image(&inline, 0.0, 0.0, 9.0, 9.0);
        font.add_glyph('x', glyph).unwrap();
        assert_eq!(doc.add_type3_font(font).is_ok(), allowed);
    }
}

/// A glyph description can use other fonts; what it depends on does not come
/// from the page.
#[test]
fn text_in_glyphs() {
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(INTER).unwrap();
    let mut font = Type3Font::new("Keys", 1000.0);
    let name = font.resources().add(ResourceKind::Font, doc.font_object(inter).unwrap());
    let mut key = Type3Glyph::uncolored(1000.0, Rect::from_size(900.0, 900.0));
    let label = doc.shape(inter, "Esc").unwrap();
    key.content().begin_text().font(&name, 400.0).move_text(50.0, 300.0).show(&label).end_text();
    font.add_glyph('⎋', key).unwrap();
    let font = doc.add_type3_font(font).unwrap();
    let mut first = page();
    first.content().rendering_mode(TextRenderingMode::Stroke);
    first.draw_text(&mut doc, font, 20.0, 50.0, 50.0, "⎋").unwrap();
    doc.add_page(first).unwrap();
    let bytes = finish(doc);
    let read = Document::open(&bytes).unwrap();
    let procedures = font_of(&read).get_dictionary("CharProcs").unwrap().clone();
    let glyph = stream(&read, procedures.get_reference("uni238B").unwrap());
    let operators: Vec<Operation> = parse_content(glyph.as_bytes()).unwrap();
    let mode = operators.iter().position(|op| op.operator == b"Tr").unwrap();
    assert!(mode < operators.iter().position(|op| op.operator == b"Tf").unwrap());
    assert_eq!(operators[mode].operands, [Object::from(0)]);
}

#[test]
fn versions_and_tags() {
    // Font descriptors of Type 3 fonts exist since PDF 1.5.
    for (minor, expected) in [(4, false), (5, true)] {
        let mut doc = DocumentBuilder::with_version(Version { major: 1, minor });
        let font = doc.add_type3_font(example()).unwrap();
        let mut first = page();
        first.draw_text(&mut doc, font, 9.0, 9.0, 9.0, "a").unwrap();
        doc.add_page(first).unwrap();
        let bytes = finish(doc);
        assert_eq!(font_of(&Document::open(&bytes).unwrap()).contains_key("FontDescriptor"), expected);
    }
    let mut doc = DocumentBuilder::new();
    let font = doc.add_type3_font(example()).unwrap();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let paragraph = doc.add_element(Some(root), Element::new(StandardType::P)).unwrap();
    let mut first = page();
    first.begin_tag(&mut doc, paragraph).unwrap();
    first.draw_text(&mut doc, font, 9.0, 9.0, 9.0, "ab").unwrap();
    first.end_tag();
    doc.add_page(first).unwrap();
    finish(doc);
}

/// A file with a Type 3 font that has been changed, and its problems.
fn problems(change: impl Fn(&mut FileWriter, &mut Dictionary, &mut Dictionary)) -> Vec<String> {
    let mut file = FileWriter::new(Version::PDF_2_0);
    let (pages, page, font) = (file.reserve(), file.reserve(), file.reserve());
    let mut catalog = Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages);
    let glyph = file.add(Stream::new(Dictionary::new(), b"500 0 0 0 400 400 d1 0 0 400 400 re f".to_vec()));
    let parse = |source: &str| telchar_syntax::parse_object(source.as_bytes()).unwrap();
    let mut dict = Dictionary::new()
        .with("Type", Object::name("Font"))
        .with("Subtype", Object::name("Type3"))
        .with("FontBBox", parse("[0 0 400 400]"))
        .with("FontMatrix", parse("[0.001 0 0 0.001 0 0]"))
        .with("CharProcs", Dictionary::new().with("box", glyph))
        .with("Encoding", parse("<</Differences[65/box]>>"))
        .with("FirstChar", 65)
        .with("LastChar", 65)
        .with("Widths", parse("[500]"));
    change(&mut file, &mut dict, &mut catalog);
    file.set(font, dict).unwrap();
    let resources = Dictionary::new().with("Font", Dictionary::new().with("F", font));
    let content = file.add(Stream::new(Dictionary::new(), b"BT /F 9 Tf (A) Tj ET".to_vec()));
    file.set(
        page,
        Dictionary::new()
            .with("Type", Object::name("Page"))
            .with("Parent", pages)
            .with("Resources", resources)
            .with("Contents", content)
            .with("MediaBox", parse("[0 0 100 100]")),
    )
    .unwrap();
    let kids = Object::Array(vec![page.into()]);
    file.set(pages, Dictionary::new().with("Type", Object::name("Pages")).with("Kids", kids).with("Count", 1)).unwrap();
    let root = file.add(catalog);
    let bytes = file.write(&TrailerInfo { root, info: None }).unwrap();
    let found = Document::open(&bytes).unwrap().check();
    found.into_iter().map(|d| format!("{} {}", d.clause, d.message)).collect()
}

#[test]
fn diagnostics() {
    assert_eq!(problems(|_, _, _| {}), Vec::<String>::new());
    let parse = |source: &str| telchar_syntax::parse_object(source.as_bytes()).unwrap();
    for (key, value, expected) in [
        ("FontMatrix", "[1 0 0 1]", "FontMatrix"),
        ("FontMatrix", "[1 1 1 1 0 0]", "FontMatrix"),
        ("FontBBox", "null", "FontBBox"),
        ("FontBBox", "[0 0 100 400]", "not within FontBBox"),
        ("Widths", "null", "Widths"),
        ("Widths", "[500 /x]", "Widths"),
        ("Widths", "[500 500]", "length of Widths"),
        ("Widths", "[600]", "width 500 is not the one"),
        ("FirstChar", "-1", "FirstChar"),
        ("LastChar", "256", "LastChar"),
        ("Encoding", "/WinAnsiEncoding", "Differences"),
        ("Encoding", "<</Differences[/box]>>", "9.6.5.1"),
        ("Encoding", "<</Differences[65/box 256/box]>>", "9.6.5.1"),
        ("CharProcs", "null", "CharProcs"),
        ("CharProcs", "<</box 1>>", "glyph box: the description shall be a content stream"),
        ("Resources", "1", "Resources"),
        ("FontDescriptor", "<<>>", "indirect"),
    ] {
        let found = problems(|_, font, _| font.set(key, parse(value)));
        assert!(found.len() == 1 && found[0].contains(expected), "{key} {value}: {found:?}");
    }
    // All four zeros make no statement, and small differences are rounding.
    assert!(problems(|_, font, _| font.set("FontBBox", parse("[0 0 0 0]"))).is_empty());
    assert!(problems(|_, font, _| font.set("Widths", parse("[500.4]"))).is_empty());
    let tagged = problems(|_, _, catalog| catalog.set("MarkInfo", parse("<</Marked true>>")));
    assert!(tagged.iter().any(|m| m.contains("FontDescriptor is required")), "{tagged:?}");

    for (description, expected) in [
        ("", "shall begin with d0 or d1"),
        ("0 0 1 1 re f", "shall begin with d0 or d1"),
        ("500 0 d0 500 0 d0", "only be the first"),
        ("500 1 d0", "vertical displacement"),
        ("/a 0 d0", "shall be numbers"),
        ("500 0 d0 q", "balanced"),
        ("500 0 d0 foo", "unknown operator"),
        ("500 0 d0 /X Do", "7.8.3"),
        ("500 0 d0 /X gs", "7.8.3"),
        ("500 0 0 0 9 9 d1 /I Do", "shall not include an image"),
        ("500 0 0 0 9 9 d1 BI /W 1 /H 1 /CS /G /BPC 8 /L 1 ID x EI", "shall not include an image"),
    ] {
        let found = problems(|file, font, _| {
            let image = Dictionary::new()
                .with("Subtype", Object::name("Image"))
                .with("Width", 1)
                .with("Height", 1)
                .with("ColorSpace", Object::name("DeviceGray"))
                .with("BitsPerComponent", 8);
            let image = file.add(Stream::new(image, vec![0]));
            let glyph = file.add(Stream::new(Dictionary::new(), description.as_bytes().to_vec()));
            font.set("CharProcs", Dictionary::new().with("box", glyph));
            font.set("Resources", Dictionary::new().with("XObject", Dictionary::new().with("I", image)));
        });
        assert!(found.len() == 1 && found[0].contains(expected), "{description}: {found:?}");
    }
    // Marks outside of the box, as far as they are certain.
    for (description, expected) in [
        ("500 0 0 0 100 100 d1 0 0 120 90 re f", Some("bounding box (Table 111): they cover [0 0 120 90]")),
        ("500 0 d0 0 0 450 400 re f", Some("FontBBox (Table 110): they cover [0 0 450 400]")),
        ("500 0 0 0 100 100 d1 q 2 0 0 2 0 0 cm 0 0 60 50 re f Q", Some("cover [0 0 120 100]")),
        ("500 0 0 0 100 100 d1 40 w 50 0 m 50 100 l S", None),
        ("500 0 0 0 100 100 d1 44 w 10 0 m 10 100 l S", Some("cover [-12 0 32 100]")),
        ("500 0 0 0 100 100 d1 0 0 m 0 200 100 200 100 0 c f", Some("cover [0 0 100 150]")),
        ("500 0 0 0 100 100 d1 0 0 108 100 re f", None),
        ("500 0 0 0 100 100 d1 0 0 900 900 re n", None),
        ("500 0 0 0 100 100 d1 0 0 99 99 re W n 0 0 900 900 re f", None),
        ("500 0 0 0 100 100 d1 [9 99] 0 d 40 w 10 0 m 10 100 l S", None),
        ("500 0 0 0 0 0 d1 0 0 300 300 re f", None),
    ] {
        let found = problems(|file, font, _| {
            let glyph = file.add(Stream::new(Dictionary::new(), description.as_bytes().to_vec()));
            font.set("CharProcs", Dictionary::new().with("box", glyph));
        });
        match expected {
            Some(text) => assert!(found.len() == 1 && found[0].contains(text), "{description}: {found:?}"),
            None => assert!(found.is_empty(), "{description}: {found:?}"),
        }
    }
    // A font that is a direct object somewhere in another one.
    let found = problems(|file, font, _| {
        let mut font = font.clone();
        font.set("Widths", parse("[1]"));
        file.add(Dictionary::new().with("Font", Dictionary::new().with("F", font)));
    });
    assert!(found.len() == 1 && found[0].contains("Type 3 font in the object"), "{found:?}");

    // Images are fine with d0.
    let mut content = ContentBuilder::new();
    let gray = ImageSource::from_bytes(include_bytes!("../../../tests/fixtures/images/gray1.png")).unwrap();
    content.draw_inline_image(&InlineImage::new(&gray).unwrap(), 0.0, 0.0, 9.0, 9.0);
    let mut description = b"500 0 d0\n".to_vec();
    description.extend(content.finish().unwrap());
    let found = problems(|file, font, _| {
        let glyph = file.add(Stream::new(Dictionary::new(), description.clone()));
        font.set("CharProcs", Dictionary::new().with("box", glyph));
    });
    assert!(found.is_empty(), "{found:?}");
}

/// Acrobat paints inline images black in glyphs without a colour operator.
#[test]
fn inline_images_in_colored_glyphs() {
    let gray = ImageSource::from_bytes(include_bytes!("../../../tests/fixtures/images/gray1.png")).unwrap();
    let ImageSource::Raw(black) = &gray else { panic!() };
    let mask = StencilMask::from_image(black).unwrap();
    for (inline, expected) in [(InlineImage::new(&gray).unwrap(), true), (InlineImage::stencil(&mask).unwrap(), false)]
    {
        let mut doc = DocumentBuilder::new();
        let mut font = Type3Font::new("X", 9.0);
        let mut glyph = Type3Glyph::colored(9.0, Rect::from_size(9.0, 9.0));
        glyph.content().draw_inline_image(&inline, 0.0, 0.0, 9.0, 9.0);
        font.add_glyph('x', glyph).unwrap();
        let font = doc.add_type3_font(font).unwrap();
        let mut first = page();
        first.draw_text(&mut doc, font, 9.0, 9.0, 9.0, "x").unwrap();
        doc.add_page(first).unwrap();
        let bytes = finish(doc);
        let read = Document::open(&bytes).unwrap();
        let id = font_of(&read).get_dictionary("CharProcs").unwrap().get_reference("uni0078").unwrap();
        assert!(read.file().get(id).unwrap().is_some());
        let data = decode_stream(&match read.file().get(id).unwrap() {
            Some(IndirectBody::Stream(s)) => s,
            other => panic!("{other:?}"),
        })
        .unwrap();
        assert_eq!(data.starts_with(b"9 0 d0\nq 0 g Q\n"), expected);
    }
}

/// `d0` and `d1` mean nothing on a page, and a font must not use itself.
#[test]
fn misplaced_operators() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_type3_font(example()).unwrap();
    let id = doc.font_object(font).unwrap();
    let glyph = doc.add_stream(Dictionary::new(), b"500 0 d0 /F 1 Tf");
    let content = doc.add_stream(Dictionary::new(), b"500 0 d0");
    let mut first = page();
    first.draw_text(&mut doc, font, 9.0, 9.0, 9.0, "a").unwrap();
    doc.add_page(first).unwrap();
    let bytes = doc.finish().unwrap();
    let page = Document::open(&bytes).unwrap().pages().unwrap().remove(0);
    let file = telchar_file::PdfFile::parse(&bytes).unwrap();
    let mut update = telchar_file::IncrementalUpdate::new(&file);
    let mut dict = file.get_dictionary(id).unwrap();
    dict.set("CharProcs", Dictionary::new().with("uni0061", glyph));
    dict.set("Resources", Dictionary::new().with("Font", Dictionary::new().with("F", id)));
    update.set(id, dict).unwrap();
    let mut changed = page.dict;
    changed.set("Contents", content);
    update.set(page.id, changed).unwrap();
    let bytes = update.write().unwrap();
    let found = Document::open(&bytes).unwrap().check();
    assert!(found.iter().any(|d| d.message.contains("uses its own font")), "{found:?}");
    assert!(found.iter().any(|d| d.clause == "9.6.4" && d.message.contains("belong to glyph")), "{found:?}");
}
