#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Overprinting, plates and proofs (ISO 32000-2 8.6.6, 8.6.7, 10.8, 11.7.4).

use telchar_document::{Annotation, ColorSpace, Document, DocumentBuilder, ExtGState, FillRule, PageBuilder, Rect};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_render::{
    Preview, RenderOptions, Rendering, Separations, Size, render_page, render_unwritten, separate_page,
    separate_unwritten,
};
use telchar_syntax::{IndirectBody, Object, ObjectId, Stream, parse_object};

type Source<'s> = (String, Option<&'s [u8]>);

fn stream<'s>(dict: &str, data: &'s [u8]) -> Source<'s> {
    (format!("<<{dict}>>"), Some(data))
}

/// Graphics states and colour spaces that all the pages have.
const RESOURCES: &str = "/ExtGState<</Off<</OP false/op false/OPM 0>>/On<</OP true/OPM 0>>/Non<</OP true/OPM 1>>\
    /Stroke<</OP true/op false/OPM 1>>/Multiply<</BM/Multiply>>/Half<</ca 0.5/CA 0.5>>\
    /Normal<</ca 0.8>>/Difference<</BM/Difference/ca 0.8>>/Exclusion<</BM/Exclusion/ca 0.8>>>>\
    /ColorSpace<</Orange[/Separation/Orange/DeviceCMYK 5 0 R]/Cyan[/Separation/Cyan/DeviceCMYK 6 0 R]\
    /All[/Separation/All/DeviceCMYK 5 0 R]/None[/Separation/None/DeviceCMYK 5 0 R]\
    /Both[/DeviceN[/Cyan/Orange]/DeviceCMYK 7 0 R]/Lab[/Lab<</WhitePoint[0.9505 1 1.089]>>]>>";

/// A page of 20 x 10 units. The content is object 4, `others` begin with 8.
fn file(more: &str, content: &str, others: &[Source<'_>]) -> Vec<u8> {
    let mut out = FileWriter::new(Version { major: 2, minor: 0 });
    let tint = |c1: &str| format!("/FunctionType 2/Domain[0 1]/N 1/C0[0 0 0 0]/C1[{c1}]");
    let first = [
        ("<</Type/Catalog/Pages 2 0 R>>".to_owned(), None),
        ("<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(), None),
        (
            format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 20 10]/Contents 4 0 R/Resources<<{RESOURCES}{more}>>>>"),
            None,
        ),
        stream("", content.as_bytes()),
        (format!("<<{}>>", tint("0 0.5 1 0")), None),
        (format!("<<{}>>", tint("1 0 0 0")), None),
        stream("/FunctionType 4/Domain[0 1 0 1]/Range[0 1 0 1 0 1 0 1]", b"{ dup 0.5 mul exch 0 }"),
    ];
    for (source, data) in first.iter().chain(others) {
        let body: IndirectBody = match (parse_object(source.as_bytes()).unwrap(), data) {
            (Object::Dictionary(dict), Some(data)) => Stream::new(dict, data.to_vec()).into(),
            (object, _) => object.into(),
        };
        out.add(body);
    }
    out.write(&TrailerInfo { root: ObjectId { number: 1, generation: 0 }, info: None }).unwrap()
}

fn options() -> RenderOptions {
    RenderOptions { size: Size::Scale(1.0), ..RenderOptions::default() }
}

fn separate(more: &str, content: &str, others: &[Source<'_>]) -> Separations {
    let bytes = file(more, content, others);
    let doc = Document::open(&bytes).unwrap();
    let inks = separate_page(&doc, &doc.pages().unwrap()[0], &options()).unwrap();
    assert!(inks.warnings.is_empty(), "{content}: {:?}", inks.warnings);
    inks
}

fn proof(more: &str, content: &str, others: &[Source<'_>], is_proof: bool) -> Rendering {
    let bytes = file(more, content, others);
    let doc = Document::open(&bytes).unwrap();
    let options = RenderOptions { proof: is_proof, ..options() };
    render_page(&doc, &doc.pages().unwrap()[0], &options).unwrap()
}

/// Cyan, magenta, yellow, black and orange of a pixel in the middle, in per
/// cent.
fn tints(inks: &Separations, x: u32) -> [u32; 5] {
    ["Cyan", "Magenta", "Yellow", "Black", "Orange"].map(|name| {
        let tint = inks.plate(name).map_or(0, |plate| plate.pixels[(5 * inks.width + x) as usize]);
        (f64::from(tint) / 2.55).round() as u32
    })
}

const PAINT: &str = " 0 0 20 10 re f ";

/// Cyan and orange everywhere, and then what is painted on it.
fn over(content: &str) -> [u32; 5] {
    let first = "q 0.8 0 0.2 0 k 0 0 20 10 re f /On gs /Orange cs 0.6 scn 0 0 20 10 re f Q ";
    tints(&separate("", &format!("{first}{content}"), &[]), 10)
}

#[test]
fn what_is_kept_table_146() {
    assert_eq!(over(""), [80, 0, 20, 0, 60]);
    for (color, off, on, nonzero) in [
        // DeviceCMYK, where only nonzero overprinting looks at the tints.
        ("0 1 0 0 k", [0, 100, 0, 0, 0], [0, 100, 0, 0, 60], [80, 100, 20, 0, 60]),
        ("0.3 0 0 0 k", [30, 0, 0, 0, 0], [30, 0, 0, 0, 60], [30, 0, 20, 0, 60]),
        ("0 0 0 0 k", [0; 5], [0, 0, 0, 0, 60], [80, 0, 20, 0, 60]),
        // Other process spaces always have all the process colours.
        ("0.5 g", [0, 0, 0, 50, 0], [0, 0, 0, 50, 60], [0, 0, 0, 50, 60]),
        ("/Orange cs 0.1 scn", [0, 0, 0, 0, 10], [80, 0, 20, 0, 10], [80, 0, 20, 0, 10]),
        // A tint of zero is one that is named.
        ("/Orange cs 0 scn", [0; 5], [80, 0, 20, 0, 0], [80, 0, 20, 0, 0]),
        ("/Cyan cs 0.4 scn", [40, 0, 0, 0, 0], [40, 0, 20, 0, 60], [40, 0, 20, 0, 60]),
        ("/Both cs 0 0.3 scn", [0, 0, 0, 0, 30], [0, 0, 20, 0, 30], [0, 0, 20, 0, 30]),
        ("/All cs 0.5 scn", [50; 5], [50; 5], [50; 5]),
        ("/None cs 1 scn", [80, 0, 20, 0, 60], [80, 0, 20, 0, 60], [80, 0, 20, 0, 60]),
    ] {
        for (state, expected) in [("Off", off), ("On", on), ("Non", nonzero)] {
            assert_eq!(over(&format!("/{state} gs {color}{PAINT}")), expected, "{state} {color}");
            // The order of the operators does not matter.
            assert_eq!(over(&format!("{color} /{state} gs{PAINT}")), expected, "{color} {state}");
        }
    }
}

#[test]
fn filling_and_stroking_are_separate() {
    // Only lines overprint.
    assert_eq!(over("/Stroke gs 0 1 0 0 k 0 0 20 10 re f"), [0, 100, 0, 0, 0]);
    assert_eq!(over("/Stroke gs 0 1 0 0 K 9 w 0 5 m 20 5 l S"), [80, 100, 20, 0, 60]);
    // Both in one operator: the line knocks the area out, unless both
    // overprint (11.7.4.4).
    let both = " 0 1 0 0 k 0 0 0 1 K 30 w 0 0 20 10 re B";
    assert_eq!(over(&format!("/Stroke gs {both}")), [80, 0, 20, 100, 60]);
    assert_eq!(over(&format!("/Non gs {both}")), [80, 100, 20, 100, 60]);
}

#[test]
fn images_and_shadings_have_all_components() {
    // Nonzero overprinting is not for them (8.6.7).
    let image = "/Subtype/Image/Width 1/Height 1/BitsPerComponent 8/ColorSpace/DeviceCMYK";
    let first = "0.8 0 0 0 k 0 0 20 10 re f /On gs /Orange cs 0.6 scn 0 0 20 10 re f /Non gs ";
    let draw = |content: &str| {
        let more = "/XObject<</I 8 0 R>>/Shading<</S<</ShadingType 2/ColorSpace/DeviceCMYK/Coords[0 0 20 0]\
                    /Extend[true true]/Function<</FunctionType 2/Domain[0 1]/N 1/C0[0 1 0 0]/C1[0 1 0 0]>>>>>>";
        tints(&separate(more, &format!("{first}{content}"), &[stream(image, &[0, 255, 0, 0])]), 10)
    };
    assert_eq!(draw("20 0 0 10 0 0 cm /I Do"), [0, 100, 0, 0, 60]);
    assert_eq!(draw("/S sh"), [0, 100, 0, 0, 60]);
    assert_eq!(draw("/Off gs /S sh"), [0, 100, 0, 0, 0]);
    // A stencil mask is painted with the colour.
    let mask = "/Subtype/Image/Width 1/Height 1/BitsPerComponent 1/ImageMask true";
    let content = format!("{first} 0 1 0 0 k 20 0 0 10 0 0 cm /I Do");
    let inks = separate("/XObject<</I 8 0 R>>", &content, &[stream(mask, &[0])]);
    assert_eq!(tints(&inks, 10), [80, 100, 0, 0, 60]);
}

#[test]
fn transparency_and_overprinting() {
    // Half of the ink over what is there.
    assert_eq!(over("/Half gs /On gs 0 1 0 0 k 0 0 20 10 re f"), [40, 50, 10, 0, 60]);
    assert_eq!(over("/Half gs /Non gs 0 1 0 0 k 0 0 20 10 re f"), [80, 50, 20, 0, 60]);
    assert_eq!(over("/Half gs 0 1 0 0 k 0 0 20 10 re f"), [40, 50, 10, 0, 30]);
    // A blend mode is the one of an implicit group that is not isolated. What
    // it keeps is in its result, and is multiplied with itself (11.7.4.3).
    assert_eq!(over("/Multiply gs /Non gs 0.5 0 0 0 k 0 0 20 10 re f"), [90, 0, 36, 0, 84]);
    assert_eq!(over("/Multiply gs 0.5 0 0 0 k 0 0 20 10 re f"), [90, 0, 20, 0, 60]);
}

#[test]
fn spot_colours_in_modes_that_do_not_preserve_white() {
    // Difference and Exclusion apply to process colours only, and spot colours
    // have Normal instead (11.7.4.2). Otherwise 80 % of a spot colour that
    // nothing uses would appear where process colours are painted.
    let spot = " /Orange cs 1 scn 15 0 5 10 re f";
    for mode in ["Normal", "Difference", "Exclusion"] {
        let field = |content: &str| format!("q /{mode} gs {content} 0 0 10 10 re f Q{spot}");
        let inks = separate("", &field("0 1 0 0 k"), &[]);
        assert_eq!([5, 12, 17].map(|x| tints(&inks, x)[4]), [0, 0, 100], "{mode}");
        assert_eq!(tints(&inks, 5)[1], 80, "{mode}");
        // On paper that is painted white, the mode has a colour to work with:
        // Difference of white and white would be all of the ink.
        let inks = separate("", &format!("0 0 0 0 k 0 0 20 10 re f {}", field("0 1 0 0 k")), &[]);
        assert_eq!([5, 12, 17].map(|x| tints(&inks, x)[4]), [0, 0, 100], "{mode} on white");
        // The process colours do have the mode.
        let expected = if mode == "Normal" { [0, 80, 0, 0, 0] } else { [80, 0, 80, 80, 0] };
        assert_eq!(tints(&inks, 5), expected, "{mode} on white");
        // The same in a group.
        let group = "/Subtype/Form/BBox[0 0 20 10]/Group<</S/Transparency/I true/CS/DeviceCMYK>>";
        let form = [stream(&format!("{group}/Resources<<{RESOURCES}>>"), b"0 1 0 0 k 0 0 10 10 re f")];
        let inks = separate("/XObject<</G 8 0 R>>", &format!("q /{mode} gs /G Do Q{spot}"), &form);
        assert_eq!([5, 12, 17].map(|x| tints(&inks, x)[4]), [0, 0, 100], "{mode} in a group");
        // The spot colour itself replaces 80 % of what is there.
        let below = "/Orange cs 0.5 scn 0 0 10 10 re f ";
        let inks = separate("", &format!("{below}{}", field("/Orange cs 1 scn")), &[]);
        assert_eq!(tints(&inks, 5)[4], 90, "{mode}");
    }
}

#[test]
fn groups_have_the_inks_of_the_page() {
    let group = "/Subtype/Form/BBox[0 0 20 10]/Group<</S/Transparency/I true/CS/DeviceCMYK>>";
    let resources = format!("/Resources<<{RESOURCES}>>").replace('\n', "");
    let first = "0.8 0 0 0 k 0 0 20 10 re f /G Do";
    let form = |data| [stream(&format!("{group}{resources}"), data)];
    // A spot colour stays one. The group paints all the components.
    let inks = separate("/XObject<</G 8 0 R>>", first, &form(b"/Orange cs 0.6 scn 0 0 10 10 re f"));
    assert_eq!([tints(&inks, 5), tints(&inks, 15)], [[0, 0, 0, 0, 60], [80, 0, 0, 0, 0]]);
    let inks =
        separate("/XObject<</G 8 0 R>>", first, &form(b"0 1 0 0 k 0 0 10 10 re f /Non gs 0 0 1 0 k 0 0 9 10 re f"));
    assert_eq!(tints(&inks, 5), [0, 100, 100, 0, 0]);
    // It is named before it is used, also if only a form uses it.
    assert_eq!(inks.plates.len(), 4);
}

#[test]
fn patterns_overprint() {
    let tile = "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 5 5]/XStep 5/YStep 5";
    let resources = format!("{tile}/Resources<<{RESOURCES}>>");
    let draw = |content: &str, data| {
        let first = "0.8 0 0 0 k 0 0 20 10 re f /On gs /Orange cs 0.6 scn 0 0 20 10 re f /Off gs ";
        let content = format!("{first}{content} /Pattern cs /P scn 0 0 20 10 re f");
        tints(&separate("/Pattern<</P 8 0 R>>", &content, &[stream(&resources, data)]), 10)
    };
    assert_eq!(draw("", b"/Non gs 0 1 0 0 k 0 0 5 5 re f"), [80, 100, 0, 0, 60]);
    assert_eq!(draw("", b"0 1 0 0 k 0 0 5 5 re f"), [0, 100, 0, 0, 0]);
    assert_eq!(draw("", b"/On gs /Cyan cs 0.3 scn 0 0 5 5 re f"), [30, 0, 0, 0, 60]);
}

#[test]
fn patterns_with_many_tiles_overprint() {
    // 20 000 tiles with 5 x 5 pixels, whose halves overprint differently.
    let tile = "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 0.1 0.1]/XStep 0.1/YStep 0.1";
    let tile = format!("{tile}/Resources<<{RESOURCES}>>");
    let data = b"/Non gs 0 1 0 0 k 0 0 0.04 0.1 re f /Off gs 0 0 0 1 k 0.04 0 0.06 0.1 re f";
    let content = "0.8 0 0 0 k 0 0 20 10 re f /Pattern cs /P scn 0 0 20 10 re f";
    let bytes = file("/Pattern<</P 8 0 R>>", content, &[stream(&tile, data)]);
    let doc = Document::open(&bytes).unwrap();
    let options = RenderOptions { size: Size::Scale(50.0), ..RenderOptions::default() };
    let inks = separate_page(&doc, &doc.pages().unwrap()[0], &options).unwrap();
    let at = |x: usize| ["Cyan", "Magenta", "Black"].map(|name| inks.plate(name).unwrap().pixels[252 * 1000 + x]);
    for tile in [0, 77, 199] {
        assert_eq!([at(5 * tile), at(5 * tile + 3)], [[204, 255, 0], [0, 0, 255]], "tile {tile}");
    }
}

#[test]
fn plates_of_a_page() {
    let inks = separate("", "/Orange cs 1 scn 0 0 10 10 re f 0 0 0 1 k 10 0 10 10 re f", &[]);
    let names: Vec<&str> = inks.plates.iter().map(|plate| plate.name.as_str()).collect();
    assert_eq!(names, ["Cyan", "Magenta", "Yellow", "Black", "Orange"]);
    assert!(inks.plates.iter().all(|plate| plate.pixels.len() == 200));
    assert_eq!((inks.width, inks.height, inks.dpi), (20, 10, 72.0));
    assert!(inks.plate("Green").is_none());
    let png = inks.to_png(&inks.plates[4]).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    // An empty page has no ink, whatever its background is.
    let blank = separate("", "", &[]);
    assert!(blank.plates.len() == 4 && blank.plates.iter().all(|plate| plate.pixels.iter().all(|ink| *ink == 0)));
    // DeviceRGB and Lab are converted, Registration is on all the plates.
    let inks = separate("", "1 0 0 rg 0 0 10 10 re f /Lab cs 50 0 0 scn 10 0 10 10 re f", &[]);
    assert!(tints(&inks, 5)[1] > 80 && tints(&inks, 5)[0] < 20, "{:?}", tints(&inks, 5));
    assert!(tints(&inks, 15)[..4].iter().sum::<u32>() > 40);
}

#[test]
fn colours_of_proofs() {
    // Overprinted inks look like the sum.
    let over = proof("", "1 0 0 0 k 0 0 20 10 re f /Non gs 0 0 1 0 k 0 0 10 10 re f", &[], true);
    let sum = proof("", "1 0 1 0 k 0 0 10 10 re f 1 0 0 0 k 10 0 10 10 re f", &[], false);
    let is_near = |a: [u8; 4], b: [u8; 4], tolerance| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= tolerance);
    for x in [5, 15] {
        assert!(is_near(over.pixel(x, 5), sum.pixel(x, 5), 1), "{:?} {:?}", over.pixel(x, 5), sum.pixel(x, 5));
    }
    // A spot colour looks like its alternate.
    let content = "/Orange cs 1 scn 0 0 10 10 re f 0.4 scn 10 0 10 10 re f";
    let (ink, alternate) = (proof("", content, &[], true), proof("", content, &[], false));
    for x in [5, 15] {
        let (a, b) = (ink.pixel(x, 5), alternate.pixel(x, 5));
        assert!(is_near(a, b, 3), "{a:?} {b:?}");
    }
    assert_eq!(ink.pixel(5, 5)[3], 255);
    // On another ink, the light of both is multiplied as XYZ (10.8.3): of the
    // white, cyan has (0.566, 0.787, 0.982) and orange (0.514, 0.364, 0.041).
    let both = proof("", "1 0 0 0 k 0 0 20 10 re f /On gs /Orange cs 1 scn 0 0 20 10 re f", &[], true);
    assert!(is_near(both.pixel(5, 5), [171, 145, 5, 255], 2), "{:?}", both.pixel(5, 5));
    // Without a proof, nothing overprints, and the picture says so.
    let picture = proof("", "/Non gs 0 0 1 0 k 0 0 10 10 re f", &[], false);
    assert_eq!(picture.warnings.iter().map(|w| w.clause).collect::<Vec<_>>(), ["8.6.7"]);
    let picture = proof("", "/Non gs 0 0 1 0 k 0 0 10 10 re f", &[], true);
    assert!(picture.warnings.is_empty());
}

#[test]
fn transparent_proofs() {
    let bytes = file("", "/Orange cs 1 scn 0 0 10 10 re f", &[]);
    let doc = Document::open(&bytes).unwrap();
    let options = RenderOptions { proof: true, background: [0; 4], ..options() };
    let picture = render_page(&doc, &doc.pages().unwrap()[0], &options).unwrap();
    assert_eq!((picture.pixel(5, 5)[3], picture.pixel(15, 5)), (255, [0; 4]));
}

#[test]
fn many_and_odd_inks() {
    // More spot colours than there are channels for: the last ones are shown
    // with their alternate, and the result says so.
    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::from_size(20.0, 10.0));
    for i in 0..40 {
        let space = ColorSpace::spot(&format!("Ink {i}"), ColorSpace::DeviceCmyk, &[0.0, 0.5, 1.0, 0.0]).unwrap();
        let space = doc.add_color_space(&space).unwrap();
        let space = page.resources().add_color_space(&space);
        let c = page.content().fill_color_space(&space).fill_color(&[1.0]);
        c.rect(f64::from(i) / 2.0, 0.0, 0.5, 10.0).fill(FillRule::NonZero);
    }
    let inks = separate_unwritten(&doc, &page, &options()).unwrap();
    assert!(inks.plates.len() < 44 && inks.plates.len() > 4);
    assert!(!inks.warnings.is_empty());
    let yellow = inks.plate("Yellow").unwrap();
    assert!(yellow.pixels[19] == 192 && yellow.pixels[0] == 0);
}

#[test]
fn previews_of_proofs() {
    let orange = ColorSpace::spot("Orange", ColorSpace::DeviceCmyk, &[0.0, 0.5, 1.0, 0.0]).unwrap();
    let mut doc = DocumentBuilder::new();
    let orange = doc.add_color_space(&orange).unwrap();
    let state = ExtGState {
        overprint_stroke: Some(true),
        overprint_fill: Some(true),
        overprint_mode: Some(1),
        ..ExtGState::default()
    };
    let state = doc.add_ext_gstate(&state).unwrap();
    let build = |doc: &mut DocumentBuilder, step: usize| {
        let mut page = PageBuilder::new(Rect::from_size(60.0, 40.0));
        let space = page.resources().add_color_space(&orange);
        let name = page.resources().add(telchar_document::ResourceKind::ExtGState, state);
        let c = page.content();
        c.fill_cmyk(0.7, 0.0, 0.0, 0.0).rect(5.0, 5.0, 30.0, 30.0).fill(FillRule::NonZero);
        if step != 1 {
            c.graphics_state(&name);
        }
        if step != 2 {
            let x = if step == 3 { 22.0 } else { 20.0 };
            c.fill_color_space(&space).fill_color(&[0.8]).rect(x, 10.0, 30.0, 10.0).fill(FillRule::NonZero);
        }
        c.fill_cmyk(0.0, 1.0, 0.0, 0.0).rect(10.0, 2.0, 10.0, 30.0).fill(FillRule::NonZero);
        if step > 3 {
            let square = Annotation::rectangle(Rect::new(30.0, 20.0, 55.0, 35.0));
            page.add_annotation(doc, square).unwrap();
        }
        page
    };
    let options = RenderOptions { proof: true, ..options() };
    let mut preview = Preview::new(options.clone());
    for step in [0, 1, 2, 0, 3, 4, 5, 0, 4] {
        let page = build(&mut doc, step);
        let areas = preview.draw_unwritten(&doc, &page).unwrap();
        let whole = render_unwritten(&doc, &page, &options).unwrap();
        assert!(preview.picture().pixels == whole.pixels, "step {step}");
        assert_eq!(areas.is_empty(), step == 5, "step {step}");
    }
}
