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
