//! What SVG images look like.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use telchar_document::{Document, DocumentBuilder, PageBuilder, Rect, SvgImage};
use telchar_render::{RenderOptions, Rendering, Size, render_page};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

/// An image of 100 by 100 units with as many pixels.
fn draw(inner: &str) -> Rendering {
    let xml = format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 100 100'>{inner}</svg>");
    let mut image = SvgImage::parse(xml.as_bytes()).unwrap();
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    image.default_font(font);
    let id = doc.add_svg(&image).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
    page.draw_image(id, 0.0, 0.0, 100.0, 100.0);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let options = RenderOptions { size: Size::Scale(1.0), ..RenderOptions::default() };
    render_page(&doc, &doc.pages().unwrap()[0], &options).unwrap()
}

/// The colours of some pixels: `.` for white, and others by their first letter.
fn at(inner: &str, places: &[(u32, u32)]) -> String {
    let picture = draw(inner);
    let name = |&(x, y): &(u32, u32)| match picture.pixel(x, y) {
        [255, 255, 255, _] => '.',
        [r, g, b, _] if r < 60 && g < 60 && b < 60 => 'k',
        [r, g, b, _] if r > 180 && g < 90 && b < 90 => 'r',
        [r, g, b, _] if r < 90 && g > 100 && b < 90 => 'g',
        [r, g, b, _] if r < 90 && g < 90 && b > 180 => 'b',
        _ => '?',
    };
    places.iter().map(name).collect()
}

/// The columns from the first to the last one that is not white in some rows.
fn extent(picture: &Rendering, rows: std::ops::Range<u32>) -> (u32, u32) {
    let used = |x: &u32| rows.clone().any(|y| picture.pixel(*x, y)[..3].iter().any(|v| *v < 160));
    let mut columns = (0..100).filter(used);
    let first = columns.next().unwrap();
    (first, columns.next_back().unwrap_or(first))
}

#[test]
fn a_flood_can_be_the_only_effect() {
    let flood = "<filter id='f' x='0' y='0' width='1' height='1'><feFlood flood-color='red'/></filter>\
        <rect x='20' y='20' width='40' height='40' filter='url(#f)'/>";
    assert_eq!(at(flood, &[(10, 10), (30, 30), (55, 55), (70, 70)]), ".rr.");
}

#[test]
fn clipping_paths_of_clipping_paths_use_the_same_object() {
    let nested = "<clipPath id='a' clipPathUnits='objectBoundingBox'><rect width='.5' height='1'/></clipPath>\
        <clipPath id='b' clip-path='url(#a)'><rect y='20' width='100' height='20'/></clipPath>\
        <rect x='20' width='60' height='60' fill='red' clip-path='url(#b)'/>";
    assert_eq!(at(nested, &[(30, 10), (30, 30), (45, 30), (60, 30), (30, 50)]), ".rr..");
}

#[test]
fn the_place_of_use_moves_clips_masks_and_filters() {
    let defs = "<rect id='r' width='40' height='40' fill='red'/><clipPath id='c'><rect width='20' height='20'/></clipPath>\
        <mask id='m' maskUnits='userSpaceOnUse' x='0' y='0' width='20' height='20'><rect width='99' height='99' fill='#fff'/></mask>\
        <filter id='f' filterUnits='userSpaceOnUse' x='0' y='0' width='20' height='20'><feOffset dx='0'/></filter>";
    for property in ["clip-path='url(#c)'", "mask='url(#m)'", "filter='url(#f)'"] {
        let inner = format!("<defs>{defs}</defs><use href='#r' x='50' y='50' {property}/>");
        assert_eq!(at(&inner, &[(10, 10), (55, 55), (65, 65), (75, 75)]), ".rr.", "{property}");
    }
}

#[test]
fn percentages_are_of_where_an_element_stands() {
    // Not of the inner image that refers to it.
    let mask = "<mask id='m' maskUnits='userSpaceOnUse' x='0' y='0' width='100%' height='100%'>\
        <rect width='50%' height='100%' fill='#fff'/></mask>\
        <svg width='40' height='40' overflow='visible'><rect width='90' height='90' fill='red' mask='url(#m)'/></svg>";
    assert_eq!(at(mask, &[(10, 10), (45, 80), (60, 10)]), "rr.");
}

#[test]
fn masks_end_at_their_region_within_filters() {
    let inner = "<filter id='f' x='0' y='0' width='1' height='1'><feOffset dx='0'/></filter>\
        <mask id='m' width='.5' height='1' x='0' y='0'><rect width='100' height='100' fill='#fff'/></mask>\
        <g filter='url(#f)'><rect width='80' height='80' fill='red' mask='url(#m)'/></g>";
    assert_eq!(at(inner, &[(20, 20), (60, 20)]), "r.");
}

#[test]
fn effects_are_where_their_inputs_are() {
    let inner = "<filter id='f' x='0' y='0' width='1' height='1'><feFlood flood-color='red' x='20' y='20' width='20' \
        height='20'/><feOffset dx='10'/></filter><rect width='100' height='100' filter='url(#f)'/>";
    assert_eq!(at(inner, &[(25, 30), (35, 30), (45, 30)]), ".r.");
}

#[test]
fn wrong_declarations_leave_those_before_them() {
    let inner = "<style>rect{fill:red;fill:bogus} circle{fill:rgb(1,2)} .f{font:40px serif !important} :first-child{color:lime}\
        </style><g><rect width='20' height='20'/><circle cx='50' cy='10' r='10' fill='red'/></g>\
        <path d='M80 0h20v20H80z' fill='currentColor'/>";
    assert_eq!(at(inner, &[(10, 10), (50, 10)]), "rr");
    // An important `font` also replaces a size that is not important.
    let text = |more: &str| {
        extent(&draw(&format!("<style>.f{{font:40px serif !important}}</style><text y='50' {more}>HH</text>")), 0..99)
    };
    assert_eq!(text("class='f' style='font-size:10px'"), text("font-size='40'"));
}

#[test]
fn relative_lengths_are_inherited_as_they_are() {
    // The line of the path is as wide as the size of the font of the group.
    let inner = "<g font-size='10' stroke-width='1em' stroke='red'><path d='M0 50H100' font-size='60'/></g>";
    assert_eq!(at(inner, &[(50, 40), (50, 47), (50, 52), (50, 60)]), ".rr.");
    let width = |text: &str| extent(&draw(text), 0..99);
    let spaced = "<g font-size='10' letter-spacing='.5em'><text y='50' font-size='20'>HHH</text></g>";
    assert_eq!(width(spaced), width("<text y='50' font-size='20' letter-spacing='5'>HHH</text>"));
}

#[test]
fn markers_are_at_every_corner() {
    let inner = "<marker id='m' markerWidth='10' markerHeight='10' refX='5' refY='5' markerUnits='userSpaceOnUse'>\
        <rect width='10' height='10' fill='red'/></marker>\
        <path d='M10 10M50 50H90' marker-start='url(#m)'/>";
    assert_eq!(at(inner, &[(10, 10), (50, 50)]), "r.");
}

#[test]
fn words_of_the_origin_in_any_order() {
    for origin in ["center top", "top center", "top"] {
        let inner = format!(
            "<rect width='20' height='20' fill='red' style='transform-origin:{origin};transform:scale(-1,1)'/>"
        );
        assert_eq!(at(&inner, &[(10, 10), (90, 10), (90, 90)]), ".r.", "{origin}");
    }
}

#[test]
fn parts_of_text_have_opacity_and_lines_of_groups() {
    let dark = |inner: &str| {
        let picture = draw(inner);
        let pixels = (0..100).flat_map(|y| (0..100).map(move |x| (x, y)));
        pixels.map(|(x, y)| picture.pixel(x, y)[0]).min().unwrap()
    };
    let part = "<text y='60' font-size='60'><tspan opacity='.5'>HH</tspan></text>";
    assert!((120..=135).contains(&dark(part)), "{}", dark(part));
    let line = |inner: &str| extent(&draw(inner), 63..72);
    let whole = line("<text y='60' font-size='30' text-decoration='underline'>HHH</text>");
    assert_eq!(line("<g text-decoration='underline'><text y='60' font-size='30'>HHH</text></g>"), whole);
    // Space between letters that are drawn one by one has a line as well.
    let picture =
        draw("<text y='60' font-size='30' letter-spacing='9' rotate='0.01' text-decoration='underline'>HHH</text>");
    let (from, to) = extent(&picture, 63..72);
    let row = (63..72).find(|y| picture.pixel(from + 2, *y)[0] < 160).unwrap();
    assert!((from..to).all(|x| picture.pixel(x, row)[0] < 160));
}

#[test]
fn text_goes_on_where_a_path_ends() {
    let path = "<path id='p' d='M0 20H50' fill='none'/>";
    let alone = extent(&draw("<text x='50' y='80' font-size='20'>H</text>"), 60..85).0;
    let after = draw(&format!("{path}<text font-size='20'><textPath href='#p'>H</textPath>H</text>"));
    assert_eq!((40..100).find(|x| after.pixel(*x, 10)[0] < 160), Some(alone));
    // Within a part of a text there is no text on a path.
    let inside = draw(&format!("{path}<text font-size='20'><tspan><textPath href='#p'>H</textPath></tspan></text>"));
    assert!((0..100).all(|x| inside.pixel(x, 10)[0] == 255));
}

#[test]
fn chunks_from_right_to_left() {
    // Each letter ends where the one before it begins.
    let inner = "<text x='90' y='30 60 90' font-size='20' direction='rtl'>HHH</text>";
    let picture = draw(inner);
    let places = [10..31, 40..61, 70..91].map(|rows| extent(&picture, rows));
    assert!(places[0].1 < 91 && places[1].1 < places[0].0 && places[2].1 < places[1].0, "{places:?}");
}

#[test]
fn lengths_of_text() {
    let width = |text: &str| extent(&draw(text), 0..99);
    // The length is from the first to the last letter, with what moves them.
    let (plain, moved) = ("<text y='50' font-size='20' textLength='80'>HHH</text>", "dx='0 7' textLength");
    let (plain, moved) = (width(plain), width(&plain.replace("textLength", moved)));
    assert!(plain.0 == moved.0 && plain.1.abs_diff(moved.1) <= 1, "{plain:?} {moved:?}");
    // Relative to the size of the element that has the offset.
    let path = |offset: &str| {
        width(&format!(
            "<path id='p' d='M0 50H100' fill='none'/><text font-size='30'><textPath href='#p' font-size='10' \
             startOffset='{offset}'><tspan font-size='20'>H</tspan></textPath></text>"
        ))
    };
    assert_eq!(path("2em"), path("20"));
}

#[test]
fn spaces_after_spaces_that_are_kept() {
    let width = |text: &str| extent(&draw(&format!("<text y='50' font-size='20' {text}</text>")), 0..99);
    let kept = width("xml:space='preserve'>H  H");
    assert_eq!(width(">H<tspan xml:space='preserve'> </tspan> H"), kept);
}
