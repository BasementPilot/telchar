#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Shadings, patterns, Type 3 glyphs and transparency (ISO 32000-2 8.7, 9.6.4,
//! 11) with colours that can be calculated.

use telchar_document::Document;
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_render::{RenderOptions, Rendering, Size, render_page};
use telchar_syntax::{IndirectBody, Object, ObjectId, Stream, parse_object};

const WHITE: [u8; 3] = [255; 3];
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const HALF_RED: [u8; 3] = [255, 128, 128];
const HALF_BLUE: [u8; 3] = [128, 128, 255];
const PURPLE: [u8; 3] = [128, 0, 128];

/// An object, and its data if it is a stream.
type Source<'s> = (String, Option<&'s [u8]>);

fn stream<'s>(dict: &str, data: &'s [u8]) -> Source<'s> {
    (format!("<<{dict}>>"), Some(data))
}

fn object<'s>(source: &str) -> Source<'s> {
    (source.to_owned(), None)
}

/// A page of 20 x 10 units with one pixel each. The content is object 4, and
/// `others` begin with number 5.
fn draw_page(page: &str, content: &str, others: &[Source<'_>]) -> Rendering {
    let mut out = FileWriter::new(Version { major: 2, minor: 0 });
    let first = [
        object("<</Type/Catalog/Pages 2 0 R>>"),
        object("<</Type/Pages/Kids[3 0 R]/Count 1>>"),
        object(&format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 20 10]/Contents 4 0 R {page}>>")),
        stream("", content.as_bytes()),
    ];
    for (source, data) in first.iter().chain(others) {
        let body: IndirectBody = match (parse_object(source.as_bytes()).unwrap(), data) {
            (Object::Dictionary(dict), Some(data)) => Stream::new(dict, data.to_vec()).into(),
            (object, _) => object.into(),
        };
        out.add(body);
    }
    let bytes = out.write(&TrailerInfo { root: ObjectId { number: 1, generation: 0 }, info: None }).unwrap();
    let doc = Document::open(&bytes).unwrap();
    let options = RenderOptions { size: Size::Scale(1.0), ..RenderOptions::default() };
    render_page(&doc, &doc.pages().unwrap()[0], &options).unwrap()
}

fn draw(resources: &str, content: &str, others: &[Source<'_>]) -> Rendering {
    draw_page(&format!("/Resources<<{resources}>>"), content, others)
}

fn assert_near(found: [u8; 4], expected: [u8; 3], tolerance: u8, what: &str) {
    let is_near = found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= tolerance);
    assert!(is_near && found[3] == 255, "{what}: {found:?} instead of {expected:?}");
}

/// Compares pixels of the row in the middle, and expects no warnings.
fn expect(picture: &Rendering, pixels: &[(u32, [u8; 3])], what: &str) {
    assert!(picture.warnings.is_empty(), "{what}: {:?}", picture.warnings);
    for (x, color) in pixels {
        assert_near(picture.pixel(*x, 5), *color, 1, &format!("{what} at {x}"));
    }
}

// Blend modes and groups

#[test]
fn blend_modes_11_3_5() {
    let backdrop = [0.8, 0.4, 0.2];
    let cases: [(&str, [f64; 3]); 10] = [
        ("/Multiply", [0.4, 0.2, 0.2]),
        ("/Screen", [0.9, 0.7, 1.0]),
        ("/Darken", [0.5, 0.4, 0.2]),
        ("/Lighten", [0.8, 0.5, 1.0]),
        ("/Difference", [0.3, 0.1, 0.8]),
        ("/Exclusion", [0.5, 0.5, 0.8]),
        ("/ColorDodge", [1.0, 0.8, 1.0]),
        ("/HardLight", [0.8, 0.4, 1.0]),
        // The first one that is known counts (11.6.3).
        ("[/Unknown/Multiply/Screen]", [0.4, 0.2, 0.2]),
        ("/Normal", [0.5, 0.5, 1.0]),
    ];
    for (mode, expected) in cases {
        for (opacity, part) in [("", 1.0), ("/ca 0.5", 0.5)] {
            let resources = format!("/ExtGState<</G<</BM{mode}{opacity}>>>>");
            let picture = draw(&resources, "0.8 0.4 0.2 rg 0 0 20 10 re f /G gs 0.5 0.5 1 rg 0 0 10 10 re f", &[]);
            let color = [0, 1, 2].map(|i| ((backdrop[i] * (1.0 - part) + expected[i] * part) * 255.0f64).round() as u8);
            expect(&picture, &[(5, color), (15, [204, 102, 51])], mode);
        }
    }
    let picture = draw("/ExtGState<</G<</BM/Bogus>>>>", "/G gs 1 0 0 rg 0 0 20 10 re f", &[]);
    assert_eq!(picture.warnings[0].clause, "11.3.5");
    assert_near(picture.pixel(5, 5), RED, 0, "Normal");
}

/// Draws a group over a page whose left half has a colour.
fn grouped(attributes: &str, content: &str) -> Rendering {
    let states = "/ExtGState<</M<</BM/Multiply>>/H<</ca 0.5/CA 0.5>>/S<</ca 0.5/AIS true>>>>";
    let form = format!("/Subtype/Form/BBox[0 0 20 10]/Group<</S/Transparency{attributes}>>/Resources<<{states}>>");
    let resources = format!("/XObject<</F 5 0 R>>{states}");
    draw(&resources, "0.5 1 0.5 rg 0 0 10 10 re f /F Do", &[stream(&form, content.as_bytes())])
}

#[test]
fn isolated_groups_11_4_5() {
    let content = "/M gs 1 0.5 0.5 rg 0 0 20 10 re f";
    expect(&grouped("", content), &[(5, [128, 128, 64]), (15, HALF_RED)], "not isolated");
    expect(&grouped("/I true", content), &[(5, HALF_RED), (15, HALF_RED)], "isolated");
}

#[test]
fn knockout_groups_11_4_6() {
    let content = "1 0 0 rg 0 0 20 10 re f /H gs 0 0 1 rg 0 0 20 10 re f";
    expect(&grouped("", content), &[(5, PURPLE), (15, PURPLE)], "no knockout");
    // The blue is mixed with the backdrop of the group, and not with the red.
    expect(&grouped("/K true", content), &[(5, [64, 128, 191]), (15, HALF_BLUE)], "knockout");
    // With opacity as shape, the red is only removed in part (11.6.4.3).
    let content = content.replace("/H", "/S");
    expect(&grouped("/K true", &content), &[(15, PURPLE)], "AIS");
}

#[test]
fn a_group_has_one_opacity_11_6_6() {
    let form = stream(
        "/Subtype/Form/BBox[0 0 20 10]/Group<</S/Transparency>>",
        b"1 0 0 rg 0 0 15 10 re f 0 0 1 rg 5 0 15 10 re f",
    );
    let resources = "/XObject<</F 5 0 R>>/ExtGState<</H<</ca 0.5>>>>";
    let picture = draw(resources, "/H gs /F Do", std::slice::from_ref(&form));
    expect(&picture, &[(2, HALF_RED), (10, HALF_BLUE)], "group");
    // Without `Group`, each object has it.
    let plain = (form.0.replace("/Group<</S/Transparency>>", ""), form.1);
    let picture = draw(resources, "/H gs /F Do", &[plain]);
    expect(&picture, &[(2, HALF_RED), (10, [128, 64, 191])], "no group");
}

#[test]
fn colour_spaces_of_groups_11_7_2() {
    let content = "/H gs 1 0 0 1 k 0 0 20 10 re f";
    expect(&grouped("/I true", content), &[(15, [128; 3])], "inherited");
    expect(&grouped("/I true/CS/DeviceRGB", content), &[(15, [128; 3])], "RGB");
    // Half of the inks: cyan and black.
    expect(&grouped("/I true/CS/DeviceCMYK", "1 0 0 1 k 0 0 20 10 re f"), &[(15, [0; 3])], "opaque");
    let halves = "0 0 0 0 k 0 0 20 10 re f /H gs 1 0 0 1 k 0 0 20 10 re f";
    expect(&grouped("/I true/CS/DeviceCMYK", halves), &[(15, [0, 128, 128])], "CMYK");
    // It does not count for a group that is not isolated.
    expect(&grouped("/CS/DeviceCMYK", halves), &[(15, [128; 3])], "not isolated");
    // The page itself is an isolated group (11.4.7).
    let resources = "/Resources<</ExtGState<</H<</ca 0.5>>>>>>/Group<</S/Transparency/CS/DeviceCMYK>>";
    expect(&draw_page(resources, halves, &[]), &[(15, [0, 128, 128])], "page");
    // Without transparency, nothing is mixed.
    let opaque =
        draw_page("/Resources<<>>/Group<</S/Transparency/CS/DeviceCMYK>>", "0.2 0.4 0.6 rg 0 0 20 10 re f", &[]);
    expect(&opaque, &[(5, [51, 102, 153])], "opaque page");
    // A space that cannot be the goal of a conversion.
    let picture = grouped("/I true/CS[/Separation/Spot/DeviceGray 9 0 R]", content);
    assert!(!picture.warnings.is_empty());
}

#[test]
fn knockout_on_the_page_11_4_7() {
    let page = "/Resources<</ExtGState<</H<</ca 0.5>>>>>>/Group<</S/Transparency/K true>>";
    let picture = draw_page(page, "1 0 0 rg 0 0 20 10 re f /H gs 0 0 1 rg 0 0 10 10 re f", &[]);
    expect(&picture, &[(5, HALF_BLUE), (15, RED)], "page");
}

#[test]
fn fill_and_stroke_are_one_object_11_7_4_4() {
    let states = "/ExtGState<</H<</ca 0.5/CA 0.5>>>>";
    let picture = draw(states, "/H gs 1 0 0 rg 0 0 1 RG 10 w 10 -5 20 20 re B", &[]);
    expect(&picture, &[(7, HALF_BLUE), (12, HALF_BLUE), (17, HALF_RED)], "B");
}

// Soft masks

fn masked(mask: &str, group: &str, content: &[u8], others: &[Source<'_>]) -> Rendering {
    let resources = format!("/ExtGState<</M<</SMask<</G 5 0 R{mask}>>>>/N<</SMask/None>>/Q<</ca 0.25>>>>");
    let form = format!("/Subtype/Form/BBox[0 0 15 10]/Group<</S/Transparency{group}>>/Resources<<{resources}>>");
    let mut all = vec![stream(&form, content)];
    all.extend_from_slice(others);
    draw(&resources, "q /M gs 1 0 0 rg 0 0 18 10 re f Q 0 0 1 rg 18 0 2 10 re f", &all)
}

#[test]
fn soft_masks_11_6_5_1() {
    let gray = b"0.5 g 0 0 10 10 re f";
    let (luminosity, space) = ("/S/Luminosity", "/CS/DeviceGray");
    let picture = masked(luminosity, space, gray, &[]);
    expect(&picture, &[(5, HALF_RED), (12, WHITE), (17, WHITE), (19, BLUE)], "Luminosity");
    let picture = masked("/S/Luminosity/BC[1]", space, gray, &[]);
    expect(&picture, &[(5, HALF_RED), (12, RED), (17, RED)], "BC");
    let inverted = object("<</FunctionType 2/Domain[0 1]/C0[1]/C1[0]/N 1>>");
    let picture = masked("/S/Luminosity/TR 6 0 R", space, b"0.75 g 0 0 10 10 re f", std::slice::from_ref(&inverted));
    expect(&picture, &[(5, [255, 191, 191]), (12, RED), (17, RED)], "TR");
    let picture = masked("/S/Luminosity/TR/Identity", space, gray, &[]);
    expect(&picture, &[(5, HALF_RED)], "Identity");
    let picture = masked("/S/Alpha", "", b"/Q gs 0 0 10 10 re f", &[]);
    expect(&picture, &[(5, [255, 191, 191]), (12, WHITE), (17, WHITE)], "Alpha");
    let picture = masked("/S/Alpha/TR 6 0 R", "", b"/Q gs 0 0 10 10 re f", &[inverted]);
    expect(&picture, &[(5, [255, 64, 64]), (12, RED), (17, RED)], "Alpha with TR");
}

#[test]
fn luminosity_depends_on_the_space_11_5_3() {
    let rgb = masked("/S/Luminosity", "/CS/DeviceRGB", b"1 0 0 rg 0 0 10 10 re f", &[]);
    expect(&rgb, &[(5, [255, 179, 179])], "RGB");
    let cmyk = masked("/S/Luminosity", "/CS/DeviceCMYK", b"0 0 0 0.25 k 0 0 10 10 re f", &[]);
    expect(&cmyk, &[(5, [255, 64, 64]), (12, WHITE)], "CMYK");
    // Y of XYZ.
    let gray = "/CS[/CalGray<</WhitePoint[0.9642 1 0.8249]/Gamma 2>>]";
    expect(&masked("/S/Luminosity", gray, b"0.5 g 0 0 10 10 re f", &[]), &[(5, [255, 191, 191])], "CalGray");
}

#[test]
fn soft_masks_stay_where_they_were_set() {
    let resources = "/ExtGState<</M<</SMask<</S/Alpha/G 5 0 R>>>>/N<</SMask/None>>>>";
    let form = stream("/Subtype/Form/BBox[0 0 20 10]/Group<</S/Transparency>>", b"0 0 5 10 re f");
    let content = "q 1 0 0 1 5 0 cm /M gs 1 0 0 1 -5 0 cm 1 0 0 rg 0 0 20 10 re f /N gs 0 0 1 rg 15 0 5 10 re f Q";
    let picture = draw(resources, content, &[form]);
    expect(&picture, &[(2, WHITE), (7, RED), (12, WHITE), (17, BLUE)], "mask");
}

#[test]
fn damaged_soft_masks() {
    for (mask, others) in [
        ("/S/Bogus/G 5 0 R", vec![stream("/BBox[0 0 1 1]", b"")]),
        ("/S/Alpha", vec![]),
        ("/S/Alpha/G 5 0 R", vec![object("[]")]),
        ("/S/Alpha/G 5 0 R/TR 6 0 R", vec![stream("/BBox[0 0 1 1]", b""), object("<</FunctionType 9>>")]),
    ] {
        let resources = format!("/ExtGState<</M<</SMask<<{mask}>>>>>>");
        let picture = draw(&resources, "/M gs 1 0 0 rg 0 0 20 10 re f", &others);
        assert_eq!(picture.warnings.len(), 1, "{mask}: {:?}", picture.warnings);
        assert_near(picture.pixel(5, 5), RED, 0, mask);
    }
    // A mask whose group uses the same mask.
    let resources = "/ExtGState<</M<</SMask<</S/Alpha/G 5 0 R>>>>>>";
    let form = format!("/Subtype/Form/BBox[0 0 20 10]/Group<</S/Transparency>>/Resources<<{resources}>>");
    let picture = draw(resources, "/M gs 0 0 20 10 re f", &[stream(&form, b"/M gs 0 0 10 10 re f")]);
    assert_eq!(picture.warnings.len(), 1, "{:?}", picture.warnings);
}

// Shadings

const RED_TO_BLUE: &str = "/Function<</FunctionType 2/Domain[0 1]/C0[1 0 0]/C1[0 0 1]/N 1>>/ColorSpace/DeviceRGB";

fn between(part: f64) -> [u8; 3] {
    [((1.0 - part) * 255.0).round() as u8, 0, (part * 255.0).round() as u8]
}

#[test]
fn axial_shadings_8_7_4_5_3() {
    let shade = |more: &str, content: &str| {
        let resources = format!("/Shading<</S<</ShadingType 2/Coords[5 0 15 0]{RED_TO_BLUE}{more}>>>>");
        draw(&resources, content, &[])
    };
    let picture = shade("/Background[0 1 0]", "/S sh");
    expect(&picture, &[(3, WHITE), (5, between(0.05)), (10, between(0.55)), (16, WHITE)], "sh");
    expect(&shade("/Extend[true false]", "/S sh"), &[(3, RED), (16, WHITE)], "Extend");
    expect(&shade("/Extend[true true]", "8 0 4 10 re W n /S sh"), &[(3, WHITE), (9, between(0.45))], "clip");
    expect(&shade("/BBox[0 0 10 10]", "/S sh"), &[(9, between(0.45)), (11, WHITE)], "BBox");
    expect(&shade("", "2 0 0 2 -10 -5 cm /S sh"), &[(1, between(0.075)), (10, between(0.525))], "scaled");
}

#[test]
fn radial_and_function_based_shadings() {
    let resources = format!("/Shading<</S<</ShadingType 3/Coords[10 4.5 0 10 4.5 5]{RED_TO_BLUE}>>>>");
    let picture = draw(&resources, "/S sh", &[]);
    expect(&picture, &[(2, WHITE), (7, between(0.5)), (12, between(0.5)), (18, WHITE)], "radial");
    let program = stream("/FunctionType 4/Domain[0 1 0 1]/Range[0 1 0 1 0 1]", b"{ pop 0 exch dup }");
    let resources = "/Shading<</S<</ShadingType 1/Matrix[10 0 0 10 5 0]/Function 5 0 R/ColorSpace/DeviceRGB>>>>";
    let picture = draw(resources, "/S sh", &[program]);
    expect(&picture, &[(2, WHITE), (9, [0, 115, 115]), (16, WHITE)], "function");
}

#[test]
fn shadings_beside_each_other_have_no_seam() {
    // Two halves of a parallelogram, whose common edge crosses pixels.
    let half = |m: &str| format!("<</ShadingType 1/Matrix[{m}]/Function 5 0 R/ColorSpace/DeviceRGB>>");
    let resources = format!("/Shading<</A {}/B {}>>", half("10 3 0 10 0 -8.3"), half("10 3 0 10 0 1.7"));
    let red = stream("/FunctionType 4/Domain[0 1 0 1]/Range[0 1 0 1 0 1]", b"{ pop pop 1 0 0 }");
    let picture = draw(&resources, "/A sh /B sh", &[red]);
    for y in 0..10 {
        for x in 0..10 {
            let found = picture.pixel(x, y);
            assert!([RED, WHITE].iter().any(|c| found[..3] == *c), "{x} {y}: {found:?}");
        }
        assert_near(picture.pixel(9, y), RED, 0, "seam");
    }
}

/// Coordinates from 0 to 255 stand for 0 to 25.5 units.
const MESH: &str = "/BitsPerCoordinate 8/BitsPerComponent 8/BitsPerFlag 8/ColorSpace/DeviceRGB\
                    /Decode[0 25.5 0 25.5 0 1 0 1 0 1]";

#[test]
fn meshes_8_7_4_5_5() {
    let shading = "/Shading<</S 5 0 R>>";
    let corner = |flag: &[u8], x: u8, y: u8, [r, g, b]: [u8; 3]| [flag, &[x, y, r, g, b][..]].concat();
    // Two triangles that make a square.
    let data =
        [corner(&[0], 0, 0, RED), corner(&[0], 100, 0, RED), corner(&[0], 0, 100, RED), corner(&[1], 100, 100, BLUE)];
    let picture = draw(shading, "/S sh", &[stream(&format!("/ShadingType 4{MESH}"), &data.concat())]);
    expect(&picture, &[(2, RED), (9, between(0.4)), (12, WHITE)], "triangles");
    let data = [(0, 100, RED), (100, 100, BLUE), (0, 0, RED), (100, 0, BLUE)];
    let data: Vec<u8> = data.into_iter().flat_map(|(x, y, color)| corner(&[], x, y, color)).collect();
    let dict = format!("/ShadingType 5/VerticesPerRow 2{MESH}");
    let picture = draw(shading, "/S sh", &[stream(&dict, &data)]);
    expect(&picture, &[(2, between(0.25)), (7, between(0.75)), (12, WHITE)], "lattice");
    // A value for the function, in place of colours.
    let data = [[0, 0, 0, 0], [0, 200, 0, 255], [0, 0, 200, 0]].concat();
    let dict = format!("/ShadingType 4{MESH}{RED_TO_BLUE}").replace("0 25.5 0 1 0 1 0 1]", "0 25.5 0 1]");
    let dict = dict.replacen("/ColorSpace/DeviceRGB", "", 1);
    let picture = draw(shading, "/S sh", &[stream(&dict, &data)]);
    expect(&picture, &[(5, between(0.275))], "function");
    // Indices are colours before anything is calculated (8.7.4.4).
    let data = [[0, 0, 0, 0], [0, 200, 0, 1], [0, 0, 200, 0]].concat();
    let dict = format!("/ShadingType 4{MESH}").replace("0 25.5 0 1 0 1 0 1]", "0 25.5 0 255]");
    let dict = dict.replace("/ColorSpace/DeviceRGB", "/ColorSpace[/Indexed/DeviceRGB 1<FF00000000FF>]");
    let picture = draw(shading, "/S sh", &[stream(&dict, &data)]);
    expect(&picture, &[(5, between(0.275))], "Indexed");
}

#[test]
fn patches_8_7_4_5_7() {
    let points: [(u8, u8); 12] = [
        (0, 0),
        (0, 33),
        (0, 67),
        (0, 100),
        (33, 100),
        (67, 100),
        (100, 100),
        (100, 67),
        (100, 33),
        (100, 0),
        (67, 0),
        (33, 0),
    ];
    let mut data = vec![0];
    data.extend(points.iter().flat_map(|&(x, y)| [x, y]));
    let inner: [(u8, u8); 4] = [(33, 33), (33, 67), (67, 67), (67, 33)];
    let mut tensor = data.clone();
    tensor.extend(inner.iter().flat_map(|&(x, y)| [x, y]));
    for data in [&mut data, &mut tensor] {
        data.extend([RED, RED, BLUE, BLUE].concat());
    }
    for (kind, data) in [(6, &data), (7, &tensor)] {
        let dict = format!("/ShadingType {kind}{MESH}");
        let picture = draw("/Shading<</S 5 0 R>>", "/S sh", &[stream(&dict, data)]);
        assert!(picture.warnings.is_empty());
        for (x, part) in [(2, 0.25), (7, 0.75)] {
            assert_near(picture.pixel(x, 5), between(part), 2, &format!("patch {kind}"));
        }
        assert_near(picture.pixel(12, 5), WHITE, 0, "beside the patch");
    }
}

#[test]
fn shadings_that_cannot_be_drawn() {
    for (shading, content) in [
        ("<<>>", "/S sh"),
        ("<</ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 1 0]>>", "/S sh"),
        ("<</ShadingType 4/ColorSpace/DeviceRGB>>", "/S sh"),
        ("<<>>", "/Bogus sh"),
    ] {
        let picture = draw(&format!("/Shading<</S {shading}>>"), &format!("{content} {content}"), &[]);
        assert_eq!(picture.warnings.len(), 1, "{shading}");
        assert_near(picture.pixel(5, 5), WHITE, 0, shading);
    }
}

// Patterns

#[test]
fn shading_patterns_8_7_4_1() {
    let shading = format!("<</ShadingType 2/Coords[0 0 10 0]/Background[0 1 0]{RED_TO_BLUE}>>");
    let resources = format!("/Pattern<</P<</PatternType 2/Matrix[1 0 0 1 5 0]/Shading {shading}>>>>");
    // The matrix of the page does not change it, and the background counts.
    let content = "0.5 0 0 0.5 0 0 cm /Pattern cs /P scn 0 0 36 20 re f";
    expect(&draw(&resources, content, &[]), &[(2, [0, 255, 0]), (10, between(0.55)), (19, WHITE)], "pattern");
    // In a form, it belongs to the form.
    let form = format!("/Subtype/Form/BBox[0 0 20 10]/Matrix[1 0 0 1 3 0]/Resources<<{resources}>>");
    let form = stream(&form, b"/Pattern cs /P scn 0 0 20 10 re f");
    expect(&draw("/XObject<</F 5 0 R>>", "/F Do", &[form]), &[(2, WHITE), (13, between(0.55))], "in a form");
}

fn tiled(dict: &str, cell: &[u8], content: &str) -> Rendering {
    let states = "/ExtGState<</M<</BM/Multiply>>/H<</ca 0.5>>>>";
    let pattern = format!("/PatternType 1/TilingType 1/Resources<<{states}>>{dict}");
    let resources = format!("/Pattern<</P 5 0 R>>/ColorSpace<</U[/Pattern/DeviceRGB]>>{states}");
    draw(&resources, content, &[stream(&pattern, cell)])
}

#[test]
fn tiling_patterns_8_7_3() {
    let cell = b"1 0 0 rg 0 0 9 9 re f";
    let page = "/Pattern cs /P scn 0 0 20 10 re f";
    let plain = "/PaintType 1/BBox[0 0 2 10]/XStep 5/YStep 10";
    let picture = tiled(plain, cell, page);
    expect(&picture, &[(0, RED), (1, RED), (2, WHITE), (4, WHITE), (5, RED), (16, RED), (18, WHITE)], "tiles");
    let moved = format!("{}/Matrix[1 0 0 1 2 0]", plain.replace("XStep 5", "XStep -5"));
    expect(&tiled(&moved, cell, page), &[(1, WHITE), (2, RED), (3, RED), (4, WHITE), (7, RED)], "Matrix");
    let content = format!("/H gs {page}");
    expect(&tiled(plain, cell, &content), &[(0, HALF_RED), (2, WHITE)], "opacity");
    // Tiles beside each other have no gaps.
    let close = "/PaintType 1/BBox[0 0 1.3 1.3]/XStep 1.3/YStep 1.3";
    let picture = tiled(close, cell, page);
    (0..20).for_each(|x| assert_near(picture.pixel(x, 5), RED, 1, "close"));
    // Too many tiles to paint each of them: a quarter is red.
    let tiny = "/PaintType 1/BBox[0 0 0.01 0.01]/XStep 0.02/YStep 0.02";
    let picture = tiled(tiny, cell, page);
    assert_near(picture.pixel(5, 5), [255, 191, 191], 3, "tiny");
    assert_eq!(picture.pixel(5, 5), picture.pixel(6, 5));
    // The tiles see the page.
    let content = format!("0.5 1 0.5 rg 0 0 20 10 re f {page}");
    let picture = tiled(plain, b"/M gs 1 0.5 0.5 rg 0 0 9 10 re f", &content);
    expect(&picture, &[(0, [128, 128, 64]), (3, [128, 255, 128])], "Multiply");
}

#[test]
fn uncoloured_patterns_8_7_3_3() {
    let dict = "/PaintType 2/BBox[0 0 2 10]/XStep 5/YStep 10";
    // Operators for colours are ignored (8.6.8).
    let cell = b"0 1 0 rg 0 1 0 RG 0 0 9 9 re f";
    let content = "/U cs 1 0 0 /P scn 0 0 10 10 re f 0 0 1 /P scn 10 0 10 10 re f";
    expect(&tiled(dict, cell, content), &[(0, RED), (3, WHITE), (10, BLUE), (13, WHITE)], "uncoloured");
    let picture = tiled(dict, cell, "/Pattern cs /P scn 0 0 10 10 re f");
    assert_eq!(picture.warnings.len(), 1);
}

#[test]
fn damaged_patterns() {
    let page = "/Pattern cs /P scn 0 0 10 10 re f 0 0 10 10 re f 1 0 0 rg 10 0 10 10 re f";
    for dict in [
        "/PatternType 1/PaintType 1/BBox[0 0 2 10]/XStep 0/YStep 10",
        "/PatternType 1/PaintType 1/XStep 1/YStep 10",
        "/PatternType 3",
        // A pattern that consists of itself.
        "/PatternType 1/PaintType 1/BBox[0 0 2 10]/XStep 5/YStep 10/Resources<</Pattern<</P 5 0 R>>>>",
    ] {
        let picture = draw("/Pattern<</P 5 0 R>>", page, &[stream(dict, page.as_bytes())]);
        assert!(!picture.warnings.is_empty(), "{dict}");
        assert_near(picture.pixel(15, 5), RED, 0, dict);
    }
}

// Type 3 fonts

/// The glyph `a` is a square of half the font size.
fn text(glyph: &[u8], font: &str, content: &str) -> Rendering {
    let font = format!(
        "<</Type/Font/Subtype/Type3/FontBBox[0 0 1 1]/FontMatrix[0.5 0 0 0.5 0 0]/CharProcs<</a 6 0 R>>\
         /Encoding<</Differences[97/a]>>/FirstChar 97/LastChar 97/Widths[1]{font}>>"
    );
    let resources = "/Font<</F 5 0 R>>/ExtGState<</H<</ca 0.5>>/T<</TK false>>>>";
    draw(resources, content, &[object(&font), stream("", glyph)])
}

#[test]
fn type_3_glyphs_9_6_4() {
    let show = "1 0 0 rg BT /F 20 Tf (a) Tj ET";
    let square = b"1 0 0 0 1 1 d1 0 0 1 rg /H gs 0 0 1 1 re f";
    // Colours and transparency of shapes are ignored (Table 111).
    expect(&text(square, "", show), &[(5, RED), (12, WHITE)], "d1");
    let colored = b"1 0 d0 0 0 1 rg 0 0 0.5 1 re f 0 1 0 rg 0.5 0 0.5 1 re f";
    expect(&text(colored, "", show), &[(2, BLUE), (7, [0, 255, 0]), (12, WHITE)], "d0");
    expect(&text(colored, "", &format!("/H gs {show}")), &[(2, HALF_BLUE)], "d0 with opacity");
    // Resources of the page, or of the font.
    let state = b"1 0 d0 /H gs 1 0 0 rg 0 0 1 1 re f";
    expect(&text(state, "", show), &[(5, HALF_RED)], "of the page");
    let own = "/Resources<</ExtGState<</H<</ca 0.25>>>>>>";
    expect(&text(state, own, show), &[(5, [255, 191, 191])], "of the font");
    // Mode 3 shows nothing.
    expect(&text(square, "", &show.replace("(a)", "3 Tr (a)")), &[(5, WHITE)], "invisible");
    // Glyphs that show themselves.
    let picture = text(b"1 0 d0 0 0 1 1 re f BT /F 1 Tf (a) Tj ET", "", show);
    assert_eq!(picture.warnings[0].clause, "9.6.4");
}

#[test]
fn text_knockout_9_3_8() {
    let square = b"1 0 0 0 1 1 d1 0 0 1 1 re f";
    let show = "/H gs 1 0 0 rg BT /F 20 Tf -5 Tc (aa) Tj ET";
    expect(&text(square, "", show), &[(2, HALF_RED), (7, HALF_RED), (12, HALF_RED)], "knockout");
    let picture = text(square, "", &format!("/T gs {show}"));
    expect(&picture, &[(2, HALF_RED), (7, [255, 64, 64]), (12, HALF_RED)], "without");
}

#[test]
fn background_under_groups() {
    // A page that is partly transparent keeps the opacity.
    let bytes = {
        let mut out = FileWriter::new(Version { major: 2, minor: 0 });
        for source in [
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Kids[3 0 R]/Count 1>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 20 10]/Contents 4 0 R/Resources<</ExtGState<</H<</ca 0.5/BM/Multiply>>>>>>>>",
        ] {
            out.add(parse_object(source.as_bytes()).unwrap());
        }
        let Object::Dictionary(dict) = parse_object(b"<<>>").unwrap() else { panic!() };
        out.add(Stream::new(dict, b"/H gs 1 0 0 rg 0 0 10 10 re f".to_vec()));
        out.write(&TrailerInfo { root: ObjectId { number: 1, generation: 0 }, info: None }).unwrap()
    };
    let doc = Document::open(&bytes).unwrap();
    let options = RenderOptions { size: Size::Scale(1.0), background: [0; 4], ..RenderOptions::default() };
    let picture = render_page(&doc, &doc.pages().unwrap()[0], &options).unwrap();
    assert_eq!((picture.pixel(5, 5), picture.pixel(15, 5)), ([255, 0, 0, 128], [0; 4]));
}
