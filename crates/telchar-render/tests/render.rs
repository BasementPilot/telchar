#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Pictures of pages (ISO 32000-2 8 to 11), with drawings whose pixels can be
//! calculated.

use telchar_document::{
    ColorSpace, Document, DocumentBuilder, FillRule, ImageSource, Layer, Matrix, PageBox, PageBuilder, Rect,
    TextRenderingMode, TransparencyGroup,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_fonts::{Font, Segment};
use telchar_images::{PngColor, encode_png};
use telchar_render::{RenderFont, RenderOptions, Rendering, Rounding, Size, render_page, render_unwritten};
use telchar_syntax::{ErrorKind, IndirectBody, Object, ObjectId, Stream, parse_object};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const CFF: &[u8] = include_bytes!("../../../tests/fixtures/fonts/TelcharTestCFF.otf");
const WHITE: [u8; 4] = [255; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn id(number: u32) -> ObjectId {
    ObjectId { number, generation: 0 }
}

/// One pixel for each unit.
fn plain() -> RenderOptions {
    RenderOptions { size: Size::Scale(1.0), ..RenderOptions::default() }
}

/// A file with a page of 20 x 10 units: 1 is the catalog, 2 the page tree, 3
/// the page, 4 its content. `others` are objects from number 5 on, with the
/// data of streams.
fn file(page: &str, content: &[u8], others: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
    let mut out = FileWriter::new(Version { major: 2, minor: 0 });
    let page = format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 20 10]/Contents 4 0 R {page}>>");
    let first = [
        ("<</Type/Catalog/Pages 2 0 R>>", None),
        ("<</Type/Pages/Kids[3 0 R]/Count 1/Resources<<>>>>", None),
        (page.as_str(), None),
        ("<<>>", Some(content)),
    ];
    for (source, data) in first.iter().chain(others) {
        let object = parse_object(source.as_bytes()).unwrap();
        let body: IndirectBody = match (object, data) {
            (Object::Dictionary(dict), Some(data)) => Stream::new(dict, data.to_vec()).into(),
            (object, _) => object.into(),
        };
        out.add(body);
    }
    out.write(&TrailerInfo { root: id(1), info: None }).unwrap()
}

fn drawn(bytes: &[u8], options: &RenderOptions) -> Rendering {
    let doc = Document::open(bytes).unwrap();
    render_page(&doc, &doc.pages().unwrap()[0], options).unwrap()
}

fn content(resources: &str, content: &str) -> Rendering {
    drawn(&file(&format!("/Resources<<{resources}>>"), content.as_bytes(), &[]), &plain())
}

fn clauses(picture: &Rendering) -> Vec<&str> {
    picture.warnings.iter().map(|w| w.clause).collect()
}

#[test]
fn sizes() {
    let bytes = file("", b"", &[]);
    for (size, expected, dpi) in [
        (Size::Dpi(72.0), (20, 10), 72.0),
        (Size::Dpi(300.0), (84, 42), 300.0),
        (Size::Scale(2.0), (40, 20), 144.0),
        (Size::Fit { width: 30, height: 30 }, (30, 15), 108.0),
        (Size::Fit { width: 300, height: 5 }, (10, 5), 36.0),
        (Size::Dpi(0.001), (1, 1), 0.001),
    ] {
        let picture = drawn(&bytes, &RenderOptions { size, ..RenderOptions::default() });
        assert_eq!((picture.width, picture.height), expected, "{size:?}");
        assert!((picture.dpi - dpi).abs() < 1e-9, "{size:?}");
        assert_eq!(picture.pixels.len(), (expected.0 * expected.1 * 4) as usize);
        assert!(picture.pixels.iter().all(|v| *v == 255));
    }
    // 1 unit is 1/36 inch (Table 31).
    let large = drawn(&file("/UserUnit 2", b"", &[]), &RenderOptions { size: Size::Dpi(72.0), ..plain() });
    assert_eq!((large.width, large.height, large.dpi), (40, 20, 72.0));
}

#[test]
fn rounding_to_the_nearest_pixel() {
    // A page of 20.25 x 10.25 units that does not begin at 0, with a black
    // rectangle of 10 x 10 in its lower left corner.
    let picture = |corner: (f64, f64), more: (f64, f64), rotate: i32, rounding| {
        let mut page = PageBuilder::new(Rect::new(corner.0, corner.1, corner.0 + more.0, corner.1 + more.1));
        page.content().rect(corner.0, corner.1, 10.0, 10.0).fill(FillRule::NonZero);
        let options = RenderOptions { rotate, rounding, ..plain() };
        render_unwritten(&DocumentBuilder::new(), &page, &options).unwrap()
    };
    let black = |picture: &Rendering| {
        let pixels = picture.pixels.as_chunks::<4>().0;
        let other = pixels.iter().filter(|p| **p != BLACK && **p != WHITE).count();
        (picture.width, picture.height, pixels.iter().filter(|p| **p == BLACK).count(), other)
    };
    for corner in [(0.0, 0.0), (3.0, -7.0)] {
        let nearest = picture(corner, (20.25, 10.25), 0, Rounding::Nearest);
        assert_eq!(black(&nearest), (20, 10, 100, 0), "{corner:?}");
        assert_eq!([nearest.pixel(0, 9), nearest.pixel(9, 0), nearest.pixel(10, 5)], [BLACK, BLACK, WHITE]);
        // Upwards, the rectangle has parts of two rows.
        assert_eq!(black(&picture(corner, (20.25, 10.25), 0, Rounding::Up)), (21, 11, 90, 20));
    }
    // From a half on, there is another pixel.
    let more = picture((0.0, 0.0), (20.5, 10.75), 0, Rounding::Nearest);
    assert_eq!(black(&more), (21, 11, 100, 0));
    assert_eq!([more.pixel(0, 10), more.pixel(0, 0)], [BLACK, WHITE]);
    // The corner of the picture counts, however the page is turned: turned by
    // 270 degrees, the rectangle is in the lower right one.
    let at = |rotate| picture((0.0, 0.0), (20.25, 10.0), rotate, Rounding::Nearest);
    assert_eq!(black(&at(270)), (10, 20, 100, 0));
    assert_eq!([at(270).pixel(9, 19), at(270).pixel(9, 9)], [BLACK, WHITE]);
    assert_eq!((at(90).width, at(90).height), (10, 20));
    assert_eq!([at(90).pixel(5, 5), at(90).pixel(5, 11)], [BLACK, WHITE]);
    assert_eq!((at(180).width, at(180).height), (20, 10));
    assert_eq!([at(180).pixel(15, 5), at(180).pixel(8, 5)], [BLACK, WHITE]);
    // Sizes that are whole are the same in both ways, and there is always a
    // pixel.
    let both = [Rounding::Up, Rounding::Nearest].map(|rounding| picture((0.0, 0.0), (20.0, 10.0), 0, rounding));
    assert_eq!(both[0], both[1]);
    let tiny = picture((0.0, 0.0), (0.25, 0.25), 0, Rounding::Nearest);
    assert_eq!((tiny.width, tiny.height), (1, 1));
}

#[test]
fn sizes_that_are_refused() {
    let bytes = file("", b"", &[]);
    let doc = Document::open(&bytes).unwrap();
    let page = &doc.pages().unwrap()[0];
    let kind = |options: RenderOptions| render_page(&doc, page, &options).unwrap_err().kind;
    for size in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(kind(RenderOptions { size: Size::Scale(size), ..plain() }), ErrorKind::OutOfRange);
    }
    assert_eq!(kind(RenderOptions { size: Size::Fit { width: 0, height: 9 }, ..plain() }), ErrorKind::OutOfRange);
    assert_eq!(kind(RenderOptions { rotate: 45, ..plain() }), ErrorKind::OutOfRange);
    assert_eq!(kind(RenderOptions { max_pixels: 199, ..plain() }), ErrorKind::LimitExceeded);
    assert_eq!(kind(RenderOptions { size: Size::Scale(1e200), ..plain() }), ErrorKind::LimitExceeded);
    assert!(render_page(&doc, page, &RenderOptions { max_pixels: 200, ..plain() }).is_ok());
}

/// A red square in the lower left corner, and a blue one in the upper right
/// corner.
const CORNERS: &[u8] = b"1 0 0 rg 0 0 5 5 re f 0 0 1 rg 15 5 5 5 re f";

#[test]
fn turning() {
    let corners = |p: &Rendering| {
        let (x, y) = (p.width - 1, p.height - 1);
        [p.pixel(0, 0), p.pixel(x, 0), p.pixel(x, y), p.pixel(0, y)]
    };
    for (own, more, expected, width) in [
        (0, 0, [WHITE, BLUE, WHITE, RED], 20),
        (90, 0, [RED, WHITE, BLUE, WHITE], 10),
        (0, 90, [RED, WHITE, BLUE, WHITE], 10),
        (90, 90, [WHITE, RED, WHITE, BLUE], 20),
        (0, -90, [BLUE, WHITE, RED, WHITE], 10),
        (270, 450, [WHITE, BLUE, WHITE, RED], 20),
    ] {
        let bytes = file(&format!("/Rotate {own}"), CORNERS, &[]);
        let picture = drawn(&bytes, &RenderOptions { rotate: more, ..plain() });
        assert_eq!((corners(&picture), picture.width), (expected, width), "{own} + {more}");
    }
}

#[test]
fn page_boxes() {
    let bytes = file("/CropBox[0 0 10 10]/TrimBox[-50 0 5 5]/ArtBox[30 30 40 40]", CORNERS, &[]);
    for (page_box, size, corner) in [
        (None, (20, 10), WHITE),
        (Some(PageBox::Crop), (10, 10), WHITE),
        // The default is the crop box (14.11.2).
        (Some(PageBox::Bleed), (10, 10), WHITE),
        (Some(PageBox::Trim), (5, 5), RED),
        // It is not on the page at all.
        (Some(PageBox::Art), (20, 10), WHITE),
    ] {
        let picture = drawn(&bytes, &RenderOptions { page_box, ..plain() });
        assert_eq!((picture.width, picture.height), size, "{page_box:?}");
        assert_eq!(picture.pixel(0, 0), corner);
    }
}

#[test]
fn background_and_png() {
    let bytes = file("/Resources<</ExtGState<</H<</ca .5>>>>>>", b"/H gs 1 0 0 rg 0 0 10 10 re f", &[]);
    let clear = drawn(&bytes, &RenderOptions { background: [0; 4], ..plain() });
    assert_eq!((clear.pixel(0, 0), clear.pixel(15, 5)), ([255, 0, 0, 128], [0; 4]));
    let yellow = drawn(&bytes, &RenderOptions { background: [255, 255, 0, 255], ..plain() });
    assert_eq!((yellow.pixel(0, 0), yellow.pixel(15, 5)), ([255, 127, 0, 255], [255, 255, 0, 255]));
    assert_eq!(yellow.pixel(20, 0), [0; 4]);
    for (picture, color) in [(&clear, 6), (&yellow, 2)] {
        let png = picture.to_png().unwrap();
        assert_eq!(png[..8], *b"\x89PNG\r\n\x1a\n");
        assert_eq!(png[25], color);
    }
}

#[test]
fn painting_operators() {
    // A square with a hole in the same direction.
    let path = "2 1 8 8 re 4 3 4 4 re";
    let at = |operators: &str| {
        let picture = content("", &format!("0 1 0 rg 1 0 0 RG 2 w {path} {operators}"));
        assert!(picture.warnings.is_empty(), "{operators}");
        [picture.pixel(2, 5), picture.pixel(6, 5)]
    };
    assert_eq!(at("f"), [GREEN, GREEN]);
    assert_eq!(at("F"), [GREEN, GREEN]);
    assert_eq!(at("f*"), [GREEN, WHITE]);
    assert_eq!(at("B"), [RED, GREEN]);
    assert_eq!(at("B*"), [RED, WHITE]);
    assert_eq!(at("S"), [RED, WHITE]);
    assert_eq!(at("n"), [WHITE, WHITE]);
    assert_eq!(at("W n 0 0 20 10 re f"), [GREEN, GREEN]);
    assert_eq!(at("W* n 0 0 20 10 re f"), [GREEN, WHITE]);
}

#[test]
fn states_and_matrices() {
    let picture = content("", "q 1 0 0 rg 2 0 0 2 10 0 cm 0 0 2 2 re f Q 0 0 2 2 re f");
    assert_eq!((picture.pixel(13, 6), picture.pixel(14, 6)), (RED, WHITE));
    assert_eq!((picture.pixel(1, 8), picture.pixel(2, 8)), (BLACK, WHITE));
    // Dashes of 5 units with a phase of 5 (8.4.3.6).
    let dashes = content("", "2 w [5] 5 d 0 5 m 20 5 l S");
    assert_eq!([2, 7, 12, 17].map(|x| dashes.pixel(x, 5)), [WHITE, BLACK, WHITE, BLACK]);
    let same = content("/ExtGState<</G<</LW 2/D[[5]5]/LC 0/LJ 1/ML 3/SA true>>>>", "/G gs 0 5 m 20 5 l S");
    assert_eq!(dashes, same);
    // A line of width 0 is as thin as possible, and not invisible.
    let thin = content("", "0 w 0 5.5 m 20 5.5 l S");
    assert_eq!((thin.pixel(9, 4), thin.pixel(9, 5)), (BLACK, WHITE));
}

#[test]
fn colors() {
    let spaces = "/ColorSpace<</I[/Indexed/DeviceRGB 1<0000FF00FF00>]/N[/Separation/None/DeviceCMYK 5 0 R]\
                  /S[/Separation/Spot/DeviceCMYK 5 0 R]>>";
    let others = [("<</FunctionType 2/Domain[0 1]/C0[0 0 0 0]/C1[0 1 1 0]/N 1>>", None)];
    let cases: [(&str, [u8; 4]); 10] = [
        ("0.2 g", [51, 51, 51, 255]),
        ("1 0 0 rg", RED),
        ("1 0 1 0 k", GREEN),
        ("/DeviceCMYK cs", BLACK),
        ("/DeviceRGB cs 0 0 1 sc", BLUE),
        ("/I cs", BLUE),
        ("/I cs 1 scn", GREEN),
        ("/S cs", RED),
        ("/S cs 0 scn", WHITE),
        // Nothing is painted with the colourant None (8.6.6.4).
        ("/N cs 1 scn", WHITE),
    ];
    for (operators, expected) in cases {
        let data = format!("{operators} 0 0 20 10 re f");
        let picture = drawn(&file(&format!("/Resources<<{spaces}>>"), data.as_bytes(), &others), &plain());
        assert_eq!(picture.pixel(3, 3), expected, "{operators}");
        assert!(picture.warnings.is_empty(), "{operators}: {:?}", picture.warnings);
    }
}

#[test]
fn forms_and_images() {
    let resources = "/Resources<</XObject<</F 5 0 R/I 6 0 R/M 7 0 R>>>>";
    let others: [(&str, Option<&[u8]>); 3] = [
        ("<</Subtype/Form/BBox[0 0 4 4]/Matrix[1 0 0 1 2 0]>>", Some(b"0 0 9 9 re f /I Do")),
        ("<</Subtype/Image/Width 2/Height 1/ColorSpace/DeviceRGB/BitsPerComponent 8>>", Some(&[255, 0, 0, 0, 0, 255])),
        ("<</Subtype/Image/Width 2/Height 1/ImageMask true>>", Some(&[0b0100_0000])),
    ];
    // The form has no resources, and gets those of the page.
    let data = b"q 0 1 0 rg 1 0 0 1 0 4 cm /F Do Q q 6 0 0 4 10 0 cm /I Do Q q 0 1 0 rg 6 0 0 4 10 5 cm /M Do Q";
    let picture = drawn(&file(resources, data, &others), &plain());
    assert!(picture.warnings.is_empty(), "{:?}", picture.warnings);
    assert_eq!([1, 2, 5, 6].map(|x| picture.pixel(x, 3)), [WHITE, GREEN, GREEN, WHITE]);
    // Both samples of the small image are in one pixel.
    assert_eq!((picture.pixel(3, 1), picture.pixel(2, 5)), (WHITE, [128, 0, 128, 255]));
    assert_eq!([9, 10, 12, 13, 15, 16].map(|x| picture.pixel(x, 7)), [WHITE, RED, RED, BLUE, BLUE, WHITE]);
    assert_eq!([10, 12, 13, 15].map(|x| picture.pixel(x, 2)), [GREEN, GREEN, WHITE, WHITE]);
}

#[test]
fn inline_images_with_named_color_spaces() {
    let spaces = "/Resources<</ColorSpace<</P[/Indexed/DeviceRGB 1<FF00000000FF>]>>>>";
    let data = b"q 20 0 0 10 0 0 cm BI /W 2 /H 1 /BPC 1 /CS /P ID \x40 EI Q";
    let picture = drawn(&file(spaces, data, &[]), &plain());
    assert_eq!((picture.pixel(9, 5), picture.pixel(10, 5)), (RED, BLUE));
    assert!(picture.warnings.is_empty());
}

/// A page with everything that a builder can add to a document.
fn built() -> (DocumentBuilder, PageBuilder) {
    let mut doc = DocumentBuilder::new();
    let (inter, cff) = (doc.add_font(INTER).unwrap(), doc.add_font(CFF).unwrap());
    let shown = doc.add_layer(Layer::new("Shown")).unwrap();
    let hidden = doc.add_layer(Layer::new("Hidden").hidden()).unwrap();
    let pixels: Vec<u8> = (0..5 * 4 * 4).map(|i| (i * 13) as u8).collect();
    let image = doc
        .add_image(&ImageSource::from_bytes(&encode_png(5, 4, PngColor::Rgba, &pixels, None).unwrap()).unwrap())
        .unwrap();
    let mut page = PageBuilder::new(Rect::from_size(200.0, 100.0));
    page.set_user_unit(1.5).set_rotate(90);
    page.set_box(PageBox::Crop, Rect::from_size(180.0, 100.0));
    page.set_group(TransparencyGroup::isolated(ColorSpace::DeviceRgb));
    page.draw_text(&mut doc, inter, 20.0, 10.0, 60.0, "Grüße: fi Ω").unwrap();
    page.draw_text(&mut doc, cff, 20.0, 10.0, 30.0, "ABBA").unwrap();
    page.begin_layer(shown).content().fill_rgb(1.0, 0.0, 0.0).rect(100.0, 10.0, 20.0, 20.0).fill(FillRule::NonZero);
    page.end_layer().begin_layer(hidden);
    page.content().fill_rgb(0.0, 0.0, 1.0).rect(105.0, 15.0, 10.0, 10.0).fill(FillRule::NonZero);
    page.end_layer().draw_image(image, 130.0, 10.0, 40.0, 30.0);
    (doc, page)
}

#[test]
fn unwritten_pages_look_like_those_of_the_file() {
    let (mut doc, page) = built();
    let options = RenderOptions { size: Size::Dpi(130.0), ..RenderOptions::default() };
    let before = render_unwritten(&doc, &page, &options).unwrap();
    assert_eq!(before, render_unwritten(&doc, &page, &options).unwrap());
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let after = drawn(&bytes, &options);
    assert!(before == after, "{:?} {:?}", before.warnings, after.warnings);
    assert!(before.warnings.is_empty(), "{:?}", before.warnings);
    assert_eq!((before.width, before.height), (271, 488));
    // The document was not changed by drawing it.
    let (mut doc, page) = built();
    doc.add_page(page).unwrap();
    assert!(doc.finish().unwrap() == bytes);
}

#[test]
fn layers() {
    let (doc, page) = built();
    let picture = render_unwritten(&doc, &page, &RenderOptions { rotate: -90, ..plain() }).unwrap();
    assert_eq!((picture.width, picture.height), (180, 100));
    // The square of the hidden layer is missing.
    assert_eq!(picture.pixel(110, 80), RED);
}

#[test]
fn text_is_where_the_outlines_are() {
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(INTER).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
    page.draw_text(&mut doc, inter, 100.0, 10.0, 10.0, "I").unwrap();
    let picture = render_unwritten(&doc, &page, &plain()).unwrap();
    let font = Font::parse(INTER).unwrap();
    let glyph = font.glyph_index('I').unwrap();
    let outline = font.outline(glyph).unwrap();
    // The letter has only straight lines.
    let points = outline.segments.iter().filter_map(|s| match s {
        Segment::Move(p) | Segment::Line(p) => Some(p[0]),
        _ => None,
    });
    let em = f64::from(font.metrics().units_per_em);
    let x = points.map(|x| x / em * 100.0 + 10.0);
    let (left, right) = (x.clone().fold(f64::MAX, f64::min), x.fold(0.0, f64::max));
    let row = |y: u32| (0..100).map(|x| 1.0 - f64::from(picture.pixel(x, y)[0]) / 255.0).sum::<f64>();
    assert!((row(60) - (right - left)).abs() < 0.01, "{} {left} {right}", row(60));
    assert_eq!(picture.pixel(((left + right) / 2.0) as u32, 60), BLACK);
    // The cap height of Inter is 0.727 em; the base line is at 90.
    assert!(row(91) == 0.0 && row(88) > 1.0 && row(19) > 1.0 && row(16) == 0.0);
}

#[test]
fn text_modes() {
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(INTER).unwrap();
    let shaped = doc.shape(inter, "I").unwrap();
    for (mode, expected) in [
        (TextRenderingMode::Fill, [BLACK, WHITE]),
        (TextRenderingMode::Stroke, [WHITE, WHITE]),
        (TextRenderingMode::FillStroke, [BLACK, WHITE]),
        (TextRenderingMode::Invisible, [WHITE, WHITE]),
        (TextRenderingMode::FillClip, [GREEN, WHITE]),
        (TextRenderingMode::Clip, [GREEN, WHITE]),
    ] {
        let mut page = PageBuilder::new(Rect::from_size(40.0, 100.0));
        let font = page.add_font(doc.font_object(inter).unwrap());
        page.content().begin_text().font(&font, 100.0).text_matrix(Matrix::translate(5.0, 10.0));
        page.content().rendering_mode(mode).show(&shaped).end_text();
        // Only what is inside of the text becomes green.
        if matches!(mode, TextRenderingMode::FillClip | TextRenderingMode::Clip) {
            page.content().fill_rgb(0.0, 1.0, 0.0).rect(0.0, 0.0, 40.0, 100.0).fill(FillRule::NonZero);
        }
        let picture = render_unwritten(&doc, &page, &plain()).unwrap();
        let middle = (0..40).filter(|&x| picture.pixel(x, 60) != WHITE).collect::<Vec<_>>();
        if mode == TextRenderingMode::Invisible {
            assert!(middle.is_empty());
            continue;
        }
        let center = (middle[0] + middle[middle.len() - 1]) / 2;
        assert_eq!([picture.pixel(center, 60), picture.pixel(1, 60)], expected, "{mode:?}");
    }
}

#[test]
fn fonts_that_are_not_embedded() {
    let resources = "/Resources<</Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>";
    let bytes = file(resources, b"BT /F 10 Tf 1 1 Td (I I) Tj ET", &[]);
    let boxes = drawn(&bytes, &plain());
    assert_eq!(clauses(&boxes), ["9.9"]);
    assert!(boxes.warnings[0].to_string().contains("Helvetica"), "{}", boxes.warnings[0]);
    let [light, _, _, _] = boxes.pixel(2, 6);
    assert!((150..200).contains(&light), "{light}");
    let font = Font::parse(INTER).unwrap();
    let other = RenderFont { name: Some("Courier".into()), font: font.clone() };
    let same = drawn(&bytes, &RenderOptions { fonts: vec![other.clone()], ..plain() });
    assert_eq!(same.pixels, boxes.pixels);
    for name in [None, Some("helvetica".to_owned())] {
        let fonts = vec![other.clone(), RenderFont { name, font: font.clone() }];
        let picture = drawn(&bytes, &RenderOptions { fonts, ..plain() });
        assert_eq!(clauses(&picture), ["9.9"]);
        let is_dark = |x: std::ops::Range<u32>| x.map(|x| picture.pixel(x, 5)[0]).min().unwrap() < 150;
        // I is 0.278 em wide, and so is the space.
        assert!(is_dark(1..4) && !is_dark(4..7) && is_dark(6..10));
    }
}

#[test]
fn damaged_content() {
    // Operators that do not exist, or have too many operands, are skipped.
    let picture = content("", "1 0 0 rg 0 0 5 5 re f bogus 1 2 3 w /X gs 7 J Q l 5 0 5 5 re f ( 0 0 20 10 re f");
    assert_eq!([2, 7, 12].map(|x| picture.pixel(x, 7)), [RED, RED, WHITE]);
    assert!(picture.warnings.iter().any(|w| w.message.contains("bogus")), "{:?}", picture.warnings);
    assert!(picture.warnings.iter().any(|w| w.message.contains("Q without q")));
    assert!(picture.warnings.iter().any(|w| w.message.contains("X does not exist")));
    // Values that nobody can draw.
    for source in [
        "1e38 0 0 1e38 1e38 1e38 cm 0 0 1e38 1e38 re B",
        "0 0 0 0 0 0 cm 0 0 5 5 re B 5 5 l S",
        "1e9 w 0 0 m 1 1 l S [0.000001] 0 d 0 0 m 1000000 0 l S",
        "q q q q W n 0 0 5 5 re W n f",
        "BT (no font) Tj ET",
        "[0 0] 0 d 1 1 m 5 5 l S",
    ] {
        assert_eq!(content("", source).width, 20, "{source}");
    }
}

#[test]
fn forms_that_contain_themselves() {
    let others: [(&str, Option<&[u8]>); 1] =
        [("<</Subtype/Form/BBox[0 0 20 10]/Resources<</XObject<</F 5 0 R>>>>>>", Some(b"0 0 5 5 re f /F Do"))];
    let picture = drawn(&file("/Resources<</XObject<</F 5 0 R>>>>", b"/F Do", &others), &plain());
    assert_eq!(picture.pixel(2, 7), BLACK);
    assert_eq!(picture.warnings.len(), 1);
    assert!(picture.warnings[0].message.contains("contains itself"));
}

#[test]
fn what_is_missing_is_in_the_warnings() {
    let resources = "/Resources<</ExtGState<</G<</BM/Multiply/SMask<</S/Alpha/G 5 0 R>>/OP true>>>>\
                     /Pattern<</P 5 0 R>>/Shading<</S 5 0 R>>>>/Annots[<</Subtype/Square/Rect[0 0 1 1]>>]";
    let data = b"/G gs /S sh /Pattern cs /P scn 0 0 5 5 re f";
    let picture = drawn(&file(resources, data, &[("<<>>", Some(b""))]), &plain());
    assert_eq!(clauses(&picture), ["8.6.7", "7.8.2", "7.8.2", "12.5.5"]);
    // The pattern does not become a wrong colour.
    assert_eq!(picture.pixel(2, 7), WHITE);
}

#[test]
fn work_is_limited() {
    let data = "0 0 20 10 re f ".repeat(50);
    let options = RenderOptions { max_work: 1000, ..plain() };
    let picture = drawn(&file("", data.as_bytes(), &[]), &options);
    assert_eq!(clauses(&picture), ["10.7"]);
}

/// What takes long although it paints few pixels counts as well.
#[test]
fn work_that_paints_little_is_limited() {
    let limited = |bytes: &[u8]| {
        let options = RenderOptions { max_work: 100_000, ..plain() };
        assert_eq!(clauses(&drawn(bytes, &RenderOptions::default())), [""; 0]);
        assert_eq!(clauses(&drawn(bytes, &options)), ["10.7"]);
    };
    // Lines back and forth, which are edges of one area or clipping path.
    let zigzag = "0 0 m ".to_owned() + &"20 10 l 1 0 l ".repeat(2000);
    limited(&file("", format!("{zigzag} f").as_bytes(), &[]));
    limited(&file("", format!("{zigzag} S").as_bytes(), &[]));
    limited(&file("", format!("{zigzag} W n 0 0 20 10 re f").as_bytes(), &[]));
    // Triangles in one mesh, and patches.
    let resources = "/Resources<</Shading<</S 5 0 R>>>>";
    let mesh = |kind: u8| {
        format!(
            "<</ShadingType {kind}/BitsPerCoordinate 8/BitsPerComponent 8/BitsPerFlag 8/ColorSpace/DeviceGray\
             /Decode[0 25.5 0 25.5 0 1]>>"
        )
    };
    let triangles = [0, 0, 0, 0, 0, 200, 0, 9, 0, 0, 100, 99].repeat(2000);
    limited(&file(resources, b"/S sh", &[(&mesh(4), Some(&triangles))]));
    let boundary = [0, 0, 0, 30, 0, 60, 0, 100, 60, 100, 130, 100, 200, 100, 200, 60, 200, 30, 200, 0, 130, 0, 60, 0];
    let patches = [&[0][..], &boundary, &[0, 50, 100, 150]].concat().repeat(500);
    limited(&file(resources, b"/S sh", &[(&mesh(6), Some(&patches))]));
}

/// The last thing on a page can be the one that is not complete.
#[test]
fn work_that_ends_in_a_group_is_reported() {
    let group = "<</Subtype/Form/BBox[0 0 20 10]/Group<</S/Transparency/K true>>>>";
    let data = "0 0 20 10 re f ".repeat(50);
    let page = "/Resources<</XObject<</F 5 0 R>>/ExtGState<</G<</ca .5>>>>>>";
    let bytes = file(page, b"/G gs /F Do", &[(group, Some(data.as_bytes()))]);
    let picture = drawn(&bytes, &RenderOptions { max_work: 1000, ..plain() });
    assert_eq!(clauses(&picture), ["10.7"]);
}

/// Small files can say very much: here, each part would take gigabytes or
/// hours.
#[test]
fn content_that_is_used_very_often_is_limited() {
    let font = "/Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>";
    let has = |picture: &Rendering, what: &str| picture.warnings.iter().any(|w| w.message.contains(what));
    // A long string.
    let picture = content(font, &format!("BT /F 1 Tf ({}) Tj ET", "a".repeat(3_000_000)));
    assert!(has(&picture, "too many glyphs"), "{:?}", picture.warnings);
    // Transparent glyphs below each other, which are compared.
    let column = "(a) Tj 0 -2 Td ".repeat(300_000);
    let state = "/ExtGState<</G<</ca .5>>>>";
    let picture = content(&format!("{font}{state}"), &format!("/G gs BT /F 1 Tf {column} ET"));
    assert_eq!(clauses(&picture), ["9.9"]);
    // A long form.
    let spaces = " ".repeat(50_000_000);
    let form = [("<</Subtype/Form/BBox[0 0 9 9]>>", Some(spaces.as_bytes()))];
    let picture = drawn(&file("/Resources<</XObject<</F 5 0 R>>>>", "/F Do ".repeat(30).as_bytes(), &form), &plain());
    assert!(has(&picture, "too much content"), "{:?}", picture.warnings);
    // Soft masks at other places.
    let group = [("<</Subtype/Form/BBox[0 0 9 9]/Group<</S/Transparency>>>>", Some(&b"0 0 5 5 re f"[..]))];
    let masks = "1 0 0 1 .001 0 cm /G gs ".repeat(60_000);
    let page = "/Resources<</ExtGState<</G<</SMask<</S/Alpha/G 5 0 R>>>>>>>>";
    let picture = drawn(&file(page, masks.as_bytes(), &group), &plain());
    assert!(has(&picture, "too many operations"), "{:?}", picture.warnings);
}

/// A page shows what comes before an error in its data, like in other
/// programs.
#[test]
fn damaged_data_are_shown_as_far_as_possible() {
    let hex = |data: &[u8]| data.iter().map(|b| format!("{b:02x}")).collect::<String>() + "ZZ00";
    let filter = "/Filter/ASCIIHexDecode>>";
    let content = hex(b"1 0 0 rg 0 0 10 10 re f");
    let mut bytes = file(
        "",
        b"",
        &[
            (&format!("<<{filter}"), Some(content.as_bytes())),
            ("<<>>", Some(b"0 0 1 rg 10 0 5 10 re f")),
            ("[5 0 R 6 0 R]", None),
        ],
    );
    let at = bytes.windows(10).position(|w| w == b"/Contents ").unwrap() + 10;
    bytes[at] = b'7';
    let picture = drawn(&bytes, &plain());
    assert_eq!([picture.pixel(5, 5), picture.pixel(12, 5), picture.pixel(17, 5)], [RED, BLUE, WHITE]);
    assert!(picture.warnings[0].message.contains("invalid byte"), "{:?}", picture.warnings);

    // The lower half of the image is missing, which is 0 then.
    let samples = hex(&[255; 100]);
    let image = format!("<</Subtype/Image/Width 20/Height 10/ColorSpace/DeviceGray/BitsPerComponent 8{filter}");
    let page = "/Resources<</XObject<</I 5 0 R>>>>";
    let bytes = file(page, b"20 0 0 10 0 0 cm /I Do", &[(&image, Some(samples.as_bytes()))]);
    let picture = drawn(&bytes, &plain());
    assert_eq!([picture.pixel(0, 0), picture.pixel(19, 9)], [WHITE, BLACK]);
    assert!(picture.warnings[0].message.contains("the data of an image are damaged"), "{:?}", picture.warnings);
}

#[test]
fn text_that_clips_without_its_font() {
    let resources = "/Resources<</Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>";
    for mode in [4, 7] {
        let content = format!("BT {mode} Tr /F 10 Tf 5 1 Td (n) Tj ET 1 0 0 rg 0 0 20 10 re f");
        let picture = drawn(&file(resources, content.as_bytes(), &[]), &plain());
        assert_eq!([picture.pixel(7, 6), picture.pixel(2, 6), picture.pixel(15, 6)], [RED, WHITE, WHITE], "{mode}");
    }
}

#[test]
fn enormous_images_without_data() {
    for size in ["/Width 2147483647/Height 2", "/Width 1/Height 2147483647", "/Width 60000/Height 60000"] {
        let image = format!("<</Subtype/Image {size}/BitsPerComponent 1/ColorSpace/DeviceGray>>");
        let page = "/Resources<</XObject<</X 5 0 R>>>>";
        let bytes = file(page, b"20 0 0 10 0 0 cm /X Do", &[(&image, Some(b"ab"))]);
        assert_eq!(drawn(&bytes, &plain()).warnings.len(), 1, "{size}");
    }
}

#[test]
fn programs_that_are_undefined_at_some_places() {
    // The quotient is 1, except at 0. No ink is white.
    let shading =
        "/Resources<</Shading<</S<</ShadingType 1/ColorSpace/DeviceGray/Matrix[20 0 0 20 0 0]/Function 5 0 R>>>>>>";
    let quotient = ("<</FunctionType 4/Domain[0 1 0 1]/Range[0 1]>>", Some(&b"{pop dup div}"[..]));
    let picture = drawn(&file(shading, b"0 g 0 0 20 10 re f /S sh", &[quotient]), &plain());
    assert_eq!((picture.pixel(5, 5), picture.warnings.len()), (WHITE, 0));
    let ink = "/Resources<</ColorSpace<</C[/Separation/Ink/DeviceGray 5 0 R]>>>>";
    let tint = ("<</FunctionType 4/Domain[0 1]/Range[0 1]>>", Some(&b"{dup dup div exch sub}"[..]));
    let picture = drawn(&file(ink, b"0 g 0 0 20 10 re f /C cs 0 scn 0 0 20 10 re f", &[tint]), &plain());
    assert_eq!((picture.pixel(5, 5), picture.warnings.len()), (WHITE, 0));
}
