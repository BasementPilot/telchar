//! SVG images: what is drawn for them, and what is an error.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use telchar_document::{Document, DocumentBuilder, PageBuilder, Rect, SvgImage};
use telchar_syntax::{Error, ErrorKind, Result};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

/// A document with an image, and what its content streams contain.
fn draw(xml: &str) -> Result<(Vec<u8>, String)> {
    let mut image = SvgImage::parse(xml.as_bytes())?;
    let mut doc = DocumentBuilder::new();
    doc.set_compress(false);
    let font = doc.add_font(INTER)?;
    image.default_font(font);
    let id = doc.add_svg(&image)?;
    let mut page = PageBuilder::new(Rect::from_size(200.0, 200.0));
    page.draw_image(id, 0.0, 0.0, 200.0, 200.0);
    doc.add_page(page)?;
    let bytes = doc.finish()?;
    Document::open(&bytes)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok((bytes, text))
}

fn svg(inner: &str) -> String {
    format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 100 100'>{inner}</svg>")
}

fn content(inner: &str) -> String {
    draw(&svg(inner)).unwrap().1
}

fn error(inner: &str) -> Error {
    draw(&svg(inner)).unwrap_err()
}

#[test]
fn shapes_become_paths() {
    let text = content("<rect x='10' y='20' width='30' height='40' fill='red' stroke='blue' stroke-width='2'/>");
    assert!(text.contains("1 0 0 rg\n0 0 1 RG\n2 w\n4 M\n10 20 m\n40 20 l\n40 60 l\n10 60 l\nh\nB\n"), "{text}");
    // The size of a form that is drawn like a picture.
    assert!(text.contains("/Matrix [0.01 0.0 0.0 0.01 0.0 0.0]") || text.contains("/Matrix [0.01 0 0 0.01 0 0]"));
    // Nothing that cannot be seen.
    for hidden in [
        "<rect width='0' height='5'/>",
        "<rect width='5' height='5' display='none'/>",
        "<rect width='5' height='5' fill='none'/>",
        "<rect width='5' height='5' visibility='hidden'/>",
        "<rect width='5' height='5' opacity='0'/>",
        "<rect width='5' height='5' transform='scale(0)'/>",
        "<defs><rect width='5' height='5'/></defs>",
        "<symbol id='s'><rect width='5' height='5'/></symbol>",
        "<circle r='-1'/>",
        "<path d=''/><polygon/>",
        "<path d='M5 5H9'/><path d='M5 5L9 9L3 3z'/>",
        "<unknown><rect width='5' height='5'/></unknown>",
    ] {
        let text = content(hidden);
        assert!(!text.contains("\nf\n") && !text.contains("\nS\n"), "{hidden}: {text}");
    }
}

#[test]
fn opacity_without_and_with_groups() {
    let one = content("<rect width='5' height='5' opacity='.5' fill-opacity='.5'/>");
    assert!(one.contains("/ca 0.25") && !one.contains("/S /Transparency") && !one.contains("/Transparency"), "{one}");
    let both = content("<rect width='5' height='5' opacity='.5' stroke='red'/>");
    assert!(both.contains("/Transparency") && both.contains("/ca 0.5"));
}

#[test]
fn simple_clipping_paths_stay_paths() {
    let path = content("<clipPath id='a'><circle r='5'/></clipPath><rect width='9' height='9' clip-path='url(#a)'/>");
    assert!(path.contains("W\nn\n") && !path.contains("/SMask"));
    let two = "<clipPath id='a'><circle r='5'/><circle r='5' cx='5'/></clipPath><rect width='9' height='9' clip-path='url(#a)'/>";
    assert!(content(two).contains("/SMask"));
    // One without content shows nothing, and one that does not exist everything.
    assert!(!content("<clipPath id='a'/><rect width='9' height='9' clip-path='url(#a)'/>").contains("\nf\n"));
    assert!(content("<rect width='9' height='9' clip-path='url(#a)'/>").contains("\nf\n"));
}

#[test]
fn text_can_be_read() {
    let (bytes, _) = draw(&svg("<text x='5' y='50' font-size='9'>Two <tspan fill='red'>words</tspan></text>")).unwrap();
    let doc = Document::open(&bytes).unwrap();
    let text = doc.page_text(&doc.pages().unwrap()[0]).unwrap().text();
    assert!(text.contains("Two words"), "{text}");
}

#[test]
fn fonts_of_texts() {
    let xml = svg("<text font-family='\"A B\", serif'>x</text><g style='font: bold 12px/2 C, serif'/>");
    let mut image = SvgImage::parse(xml.as_bytes()).unwrap();
    assert_eq!(image.font_families(), ["A B", "serif", "C"]);
    assert!(image.has_text());
    let mut doc = DocumentBuilder::new();
    let missing = doc.add_svg(&image).unwrap_err();
    assert!(missing.message.contains("A B, serif"), "{missing}");
    let font = doc.add_font(INTER).unwrap();
    image.font("Serif", 400, false, font);
    doc.add_svg(&image).unwrap();
}

#[test]
fn sizes() {
    let of = |attributes: &str| SvgImage::parse(format!("<svg {attributes}/>").as_bytes()).map(|image| image.size());
    assert_eq!(of("width='40' height='20'").unwrap(), (30.0, 15.0));
    assert_eq!(of("width='1in' height='36pt' viewBox='0 0 1 1'").unwrap(), (72.0, 36.0));
    assert_eq!(of("viewBox='0 0 8 4'").unwrap(), (6.0, 3.0));
    assert_eq!(of("width='80' viewBox='0 0 8 4'").unwrap(), (60.0, 30.0));
    assert_eq!(of("width='100%' height='100%' viewBox='0 0 8 4'").unwrap(), (6.0, 3.0));
    assert_eq!(of("").unwrap(), (225.0, 112.5));
    assert!(of("width='0' height='5'").is_err());
}

#[test]
fn what_is_not_drawn_is_an_error() {
    let shape = "<rect width='5' height='5' ";
    for wrong in [
        "<rect><animate attributeName='x'/></rect>".to_owned(),
        "<foreignObject width='5' height='5'/>".to_owned(),
        format!("{shape} clip-path='circle(5px)'/>"),
        format!("{shape} mask='linear-gradient(red, blue)'/>"),
        format!("{shape} style='mix-blend-mode:plus-lighter'/>"),
        format!("{shape} fill='color(display-p3 1 0 0)'/>"),
        format!("{shape} stroke='red' stroke-width='calc(1px + 2px)'/>"),
        "<use href='other.svg#a'/>".to_owned(),
        "<image href='a.png' width='5' height='5'/>".to_owned(),
        "<text writing-mode='tb'>a</text>".to_owned(),
        "<text><tspan textLength='5'>a</tspan></text>".to_owned(),
        "<style>@import 'a.css';</style>".to_owned(),
        format!("{shape} filter='url(other.svg#a)'/>"),
        format!("{shape} filter='wobble(3px)'/>"),
        format!("<filter id='a'><feTile/></filter>{shape} filter='url(#a)'/>"),
        format!("<filter id='a'><feDiffuseLighting kernelUnitLength='2'/></filter>{shape} filter='url(#a)'/>"),
        format!(
            "<filter id='a' primitiveUnits='objectBoundingBox'><feTurbulence baseFrequency='.1'/></filter>\
             {shape} filter='url(#a)'/>"
        ),
        format!("<filter id='a'><feOffset in='BackgroundImage'/></filter>{shape} filter='url(#a)'/>"),
    ] {
        let found = error(&wrong);
        assert_eq!(found.kind, ErrorKind::Unsupported("SVG"), "{wrong}: {found}");
    }
    assert_eq!(error("<image href='data:image/png;base64,AAAA'/>").kind, ErrorKind::InvalidContent);
}

/// How many images and how much text a drawing has.
fn pictures(inner: &str) -> (usize, usize) {
    let text = content(inner);
    (text.matches("/SMask").count(), text.matches(" Tf").count())
}

#[test]
fn filters_leave_drawings_as_they_are_if_they_can() {
    let word = "<text y='20' filter='url(#a)'>Word</text>";
    let shadow = "<filter id='a'><feDropShadow/></filter>";
    assert_eq!(pictures(&format!("{shadow}{word}")), (1, 1));
    let merged = "<filter id='a'><feGaussianBlur in='SourceAlpha' stdDeviation='2'/><feOffset dy='2' result='b'/>
        <feMerge><feMergeNode in='b'/><feMergeNode in='SourceGraphic'/></feMerge></filter>";
    assert_eq!(pictures(&format!("{merged}{word}")), (1, 1));
    // These change the drawing itself.
    let blur = "<filter id='a'><feGaussianBlur stdDeviation='2'/></filter>";
    assert_eq!(pictures(&format!("{blur}{word}")), (1, 0));
    let on_top = "<filter id='a'><feFlood flood-color='red' flood-opacity='.5'/>
        <feMerge><feMergeNode in='SourceGraphic'/><feMergeNode/></feMerge></filter>";
    assert_eq!(pictures(&format!("{on_top}{word}")).1, 0);
    // Nothing happens.
    for nothing in ["none", "url(#missing)", "blur(0)"] {
        assert_eq!(pictures(&format!("<text y='20' style='filter:{nothing}'>Word</text>")).1, 1, "{nothing}");
    }
    // A filter without effects hides everything, also one for something without a size.
    assert_eq!(pictures(&format!("<filter id='a'/>{word}")), (0, 0));
    assert_eq!(pictures(&format!("{shadow}<path d='M0 5H50' stroke='red' filter='url(#a)'/>")), (0, 0));
}

#[test]
fn light_noise_and_displacement() {
    let shape = "<rect x='10' y='10' width='50' height='50' fill='teal' filter='url(#a)'/>";
    for effect in [
        "<feDiffuseLighting in='SourceAlpha'><feDistantLight azimuth='45' elevation='30'/></feDiffuseLighting>",
        "<feSpecularLighting surfaceScale='3'><fePointLight x='20' y='20' z='30'/></feSpecularLighting>",
        "<feSpecularLighting><feSpotLight x='20' y='20' z='30' limitingConeAngle='20'/></feSpecularLighting>",
        "<feTurbulence baseFrequency='.05' numOctaves='3'/>",
        "<feTurbulence type='fractalNoise' baseFrequency='.1' stitchTiles='stitch'/>",
        "<feTurbulence baseFrequency='.05' result='t'/><feDisplacementMap in='SourceGraphic' in2='t' scale='5'/>",
    ] {
        // The drawing becomes a picture.
        assert_eq!(pictures(&format!("<filter id='a'>{effect}</filter>{shape}")), (1, 0), "{effect}");
    }
    // Without a light, or with a negative frequency, nothing is seen.
    for nothing in ["<feDiffuseLighting/>", "<feTurbulence baseFrequency='-1'/>"] {
        assert_eq!(pictures(&format!("<filter id='a'>{nothing}</filter>{shape}")), (0, 0), "{nothing}");
    }
    // A displacement by nothing leaves the drawing as it is.
    let still = "<filter id='a'><feTurbulence result='t'/><feDisplacementMap in='SourceGraphic' in2='t'/></filter>";
    assert_eq!(pictures(&format!("{still}{shape}")), (0, 0));
    assert!(content(&format!("{still}{shape}")).contains("10 10 m\n60 10 l"));
}

#[test]
fn filters_have_limits() {
    let shape = "<rect width='5' height='5' filter='url(#a)'/>";
    let many = "<feOffset dx='1'/>".repeat(201);
    assert_eq!(error(&format!("<filter id='a'>{many}</filter>{shape}")).kind, ErrorKind::LimitExceeded);
    let deep = format!("{}{shape}{}", "<g filter='url(#a)'>".repeat(30), "</g>".repeat(30));
    let error = error(&format!("<filter id='a'><feOffset dx='1'/></filter>{deep}"));
    assert_eq!(error.kind, ErrorKind::LimitExceeded);
    // Damaged and extreme values.
    for effect in [
        "<feGaussianBlur stdDeviation='1e300'/>",
        "<feGaussianBlur stdDeviation='-1'/>",
        "<feOffset dx='1e300'/>",
        "<feMorphology operator='dilate' radius='1e9'/>",
        "<feColorMatrix values='1 2 3'/>",
        "<feComponentTransfer><feFuncR type='gamma' exponent='-5'/><feFuncG type='table'/></feComponentTransfer>",
        "<feComposite in2='missing' operator='arithmetic' k1='1e30' k4='-1e30'/>",
        "<feFlood x='1e9' width='-5'/>",
    ] {
        content(&format!("<filter id='a'>{effect}</filter>{shape}"));
    }
}

#[test]
fn references_in_circles_end() {
    content("<g id='a'><use href='#a'/></g><use id='b' href='#c'/><use id='c' href='#b'/>");
    content(
        "<linearGradient id='a' href='#b'/><linearGradient id='b' href='#a'/><rect width='5' height='5' fill='url(#a)'/>",
    );
    content(
        "<pattern id='a' width='1' height='1'><rect width='5' height='5' fill='url(#a)'/></pattern><rect width='5' height='5' fill='url(#a)'/>",
    );
    content(
        "<mask id='a' mask='url(#a)'><rect width='5' height='5' mask='url(#a)'/></mask><rect width='5' height='5' mask='url(#a)'/>",
    );
    content(
        "<clipPath id='a' clip-path='url(#a)'><rect width='5' height='5' clip-path='url(#a)'/></clipPath><rect width='5' height='5' clip-path='url(#a)'/>",
    );
    content(
        "<marker id='a'><path d='M0 0H5' marker-start='url(#a)'/></marker><path d='M0 0H5' marker-start='url(#a)'/>",
    );
    // Ten times ten times ten and so on.
    let mut many = "<g id='a0'><rect width='1' height='1'/></g>".to_owned();
    for i in 1..10 {
        let uses = format!("<use href='#a{}'/>", i - 1).repeat(10);
        many += &format!("<g id='a{i}'>{uses}</g>");
    }
    assert_eq!(error(&format!("<defs>{many}</defs><use href='#a9'/>")).kind, ErrorKind::LimitExceeded);
}

/// The stack of the main thread of Windows has 1 MB.
#[test]
fn deep_images_do_not_need_much_stack() {
    let test = || {
        let deep = format!("{}<rect width='5' height='5'/>{}", "<g opacity='.5'>".repeat(70), "</g>".repeat(70));
        let _ = draw(&svg(&deep));
        let shadows = format!(
            "<filter id='a'><feDropShadow/></filter>{}<rect width='5' height='5'/>{}",
            "<g filter='url(#a)'><g opacity='.5'>".repeat(5),
            "</g></g>".repeat(5)
        );
        draw(&svg(&shadows)).unwrap();
        let mut links = "<g id='a0'><rect width='1' height='1'/></g>".to_owned();
        for i in 1..200 {
            links += &format!("<g id='a{i}'><use href='#a{}'/></g>", i - 1);
        }
        assert_eq!(error(&format!("<defs>{links}</defs><use href='#a199'/>")).kind, ErrorKind::LimitExceeded);
    };
    std::thread::Builder::new().stack_size(1 << 20).spawn(test).unwrap().join().unwrap();
}

#[test]
fn compressed_files() {
    let xml = svg("<rect width='5' height='5'/>");
    // One block without compression.
    let mut data = vec![0x1F, 0x8B, 8, 8, 0, 0, 0, 0, 0, 0, b'a', 0, 1];
    data.extend((xml.len() as u16).to_le_bytes());
    data.extend((!(xml.len() as u16)).to_le_bytes());
    data.extend(xml.bytes());
    data.extend(telchar_images::crc32(xml.as_bytes()).to_le_bytes());
    data.extend((xml.len() as u32).to_le_bytes());
    assert_eq!(SvgImage::parse(&data).unwrap().size(), (75.0, 75.0));
    let end = data.len() - 6;
    data[end] ^= 1;
    assert!(SvgImage::parse(&data).is_err() && SvgImage::parse(&data[..20]).is_err());
    assert!(SvgImage::parse(&data[..5]).is_err() && SvgImage::parse(b"\xFF\xFEa").is_err());
}

/// The error of an image that would need too much time or memory.
fn is_limited(inner: &str) {
    assert_eq!(error(inner).kind, ErrorKind::LimitExceeded);
}

#[test]
fn style_sheets_have_limits() {
    let shape = "<rect width='5' height='5'/>";
    // Each part can be one of 70 elements.
    let deep = format!("{}{shape}{}", "<g>".repeat(70), "</g>".repeat(70));
    is_limited(&format!("<style>y {} rect{{fill:red}}</style>{deep}", "g ".repeat(24)));
    is_limited(&format!("<style>{}{}</style>", "@media all{".repeat(20_000), "}".repeat(20_000)));
    is_limited(&format!("<style>*{{--a:{}}}</style>{}", "x".repeat(200_000), "<g/>".repeat(5000)));
    let shapes = "<rect width='5' height='5' fill='var(--a)'/>".repeat(1500);
    is_limited(&format!("<g style='--a:{}'>{shapes}</g>", "x".repeat(200_000)));
    // Three times as many variables in each one.
    let mut style = String::from("--v0: ;");
    for i in 1..=9 {
        style += &format!("--v{i}:{};", format!("var(--v{})", i - 1).repeat(3));
    }
    let shapes = "<rect width='5' height='5' fill='var(--v9)red'/>".repeat(3000);
    is_limited(&format!("<g style='{style}'>{shapes}</g>"));
    // Long paths, texts and images that are repeated.
    let uses = "<use href='#a'/>".repeat(2000);
    let path = format!("<defs><path id='a' fill='none' d='M0 0{}'/></defs>", "L1 1 2 5".repeat(4000));
    is_limited(&(path + &uses));
    // These are wrong, and end.
    assert!(
        content(&format!("<rect width='5' height='5' fill='{}'/>", "url(#a) ".repeat(50_000))).contains("0 0 0 rg")
    );
    let nested = format!("{}red{}", "light-dark(".repeat(5000), ")".repeat(5000));
    assert!(draw(&svg(&format!("<rect width='5' height='5' fill='{nested}'/>"))).is_err());
}

#[test]
fn selectors_with_siblings() {
    let text = content(
        "<style>rect:first-child{fill:red} rect:last-child{fill:lime} circle ~ rect{stroke:blue} circle + rect{stroke-width:7}</style>\
        <g><rect width='1' height='1'/><circle r='1'/><rect width='2' height='2'/><rect width='3' height='3'/></g>",
    );
    assert_eq!((text.matches("1 0 0 rg").count(), text.matches("0 1 0 rg").count()), (1, 1), "{text}");
    assert_eq!((text.matches("\nB\n").count(), text.matches("7 w").count()), (2, 1), "{text}");
}

#[test]
fn the_property_font_sets_all() {
    let width = |style: &str| content(&format!("<rect style='{style}' width='1em' height='5'/>"));
    assert!(width("font-size:20px;font:10px Arial").contains("10 0 l"));
    assert!(width("font:10px Arial;font-size:20px").contains("20 0 l"));
}

#[test]
fn opacity_of_images_within_images() {
    // The picture is one group, whose parts do not show each other.
    let inner =
        "%3Csvg xmlns='http://www.w3.org/2000/svg' width='9' height='9'%3E%3Crect width='8' height='8'/%3E%3C/svg%3E";
    let image = |opacity: &str| {
        content(&format!("<image {opacity} width='9' height='9' href=\"data:image/svg+xml,{inner}\"/>"))
    };
    assert!(image("opacity='.3'").contains("/Transparency"));
    assert!(!image("").contains("/Transparency"));
}

#[test]
fn filters_on_several_lines() {
    let shape = "<rect width='50' height='50' filter='drop-shadow(2px 2px red)opacity(.5)'/>";
    assert_eq!(pictures(shape).0, 1);
    let text = "<style>rect{filter:blur(1px)\nopacity(.5)}</style><rect width='50' height='50'/>";
    assert_eq!(pictures(text).0, 1);
}

#[test]
fn noise_and_dashes_of_extreme_sizes() {
    let noise = |stitch: &str| {
        format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1e9 1e9'><filter id='a'><feTurbulence baseFrequency='1e9' \
            numOctaves='24' {stitch}/></filter><rect width='1e9' height='1e9' filter='url(#a)'/></svg>"
        )
    };
    draw(&noise("")).unwrap();
    draw(&noise("stitchTiles='stitch'")).unwrap();
    // Dashes that a content stream cannot express are a solid line.
    let line = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1e-5 1e-5'><path d='M0 0L1e-5 1e-5' stroke='red' \
        stroke-dasharray='1e-7'/></svg>";
    assert!(!draw(line).unwrap().1.contains("[0 0]"));
}

/// Coordinates are rounded, but not so that it can be seen.
#[test]
fn small_view_boxes_keep_their_details() {
    let draw = |size: &str, path: &str, line: &str| {
        let head = "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'";
        let line = format!("stroke='red' stroke-width='{line}' stroke-dasharray='{line}'");
        draw(&format!("{head} viewBox='0 0 {size} {size}'><path d='{path}' fill='none' {line}/></svg>")).unwrap().1
    };
    let text = draw("0.00001", "M.000001234 0L.000005 .00000789", ".0000001");
    assert!(text.contains("\n0.000001234 0 m\n0.000005 0.00000789 l\n"), "{text}");
    assert!(text.contains("\n0.0000001 w\n") && text.contains("[0.0000001 0.0000001] 0 d"), "{text}");
    let text = draw("100", "M1.23456789 0L5 7", "1");
    assert!(text.contains("\n1.234568 0 m\n"), "{text}");
}

#[test]
fn gradients_repeat_from_0_to_1() {
    let bounds = |spread: &str| {
        let text = draw(&svg(&format!(
            "<linearGradient id='a' {spread} x2='.5'><stop offset='.2' stop-color='red'/><stop offset='.8' stop-color='blue'/>\
            </linearGradient><rect width='100' height='100' fill='url(#a)'/>"
        )));
        let text = text.unwrap().1;
        text.split("/Coords [").nth(1).unwrap().split(']').next().unwrap().to_owned()
    };
    // Not only the part between the colours.
    assert_eq!([bounds("spreadMethod='repeat'"), bounds("")], ["0 0 1 0", "0.1 0 0.4 0"]);
}

/// Where the last glyph ends on a page with twice the size of the image.
fn end_of(inner: &str) -> f64 {
    let bytes = draw(&svg(inner)).unwrap().0;
    let doc = Document::open(&bytes).unwrap();
    let text = doc.page_text(&doc.pages().unwrap()[0]).unwrap();
    text.glyphs.last().unwrap().to.0
}

#[test]
fn a_first_offset_moves_the_anchor() {
    for anchor in ["start", "middle", "end"] {
        let end = |more: &str| end_of(&format!("<text x='50' text-anchor='{anchor}' {more}>AV</text>"));
        let width_of = |text: &str| end_of(&format!("<text>{text}</text>")) / 2.0;
        let moved = end("dx='-8'") - end("");
        assert!((moved + 16.0).abs() < 0.01, "{anchor}: {moved}");
        // What only has another height begins where the first letter would end without an anchor.
        let part = match anchor {
            "start" => 1.0,
            "middle" => 0.5,
            _ => 0.0,
        };
        let begin = 50.0 + width_of("A");
        let expected = 2.0 * (begin + part * width_of("V"));
        assert!((end("y='50 40'") - expected).abs() < 0.1, "{anchor}");
    }
}

#[test]
fn letters_with_own_places_are_kerned() {
    let width = |inner: &str| end_of(&format!("<path id='p' d='M0 50H100' fill='none'/>{inner}"));
    let plain = width("<text y='50' font-size='20'>AVAVA</text>");
    let path = width("<text font-size='20'><textPath href='#p'>AVAVA</textPath></text>");
    assert!((plain - path).abs() < 0.1, "{plain} {path}");
    // A height alone does not send letters back to the start of the path.
    let heights = width("<text font-size='20' y='1 2 3 4 5'><textPath href='#p'>AVAVA</textPath></text>");
    assert!((path - heights).abs() < 0.1, "{path} {heights}");
}

#[test]
fn groups_do_not_take_lines_from_outside() {
    let text = draw(&svg("<path d='M0 0H9' stroke='red' stroke-width='3' stroke-dasharray='2'/>\
        <g opacity='.5'><path d='M0 5H9' stroke='red'/><path d='M0 6H9' stroke='red'/></g>"));
    let text = text.unwrap().1;
    let group = text.split("stream").find(|part| part.contains("0 5 m")).unwrap();
    assert!(group.contains("1 w") && group.contains("[] 0 d"), "{group}");
}
