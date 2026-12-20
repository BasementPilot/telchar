//! Soft shadows, and pictures with effects (ADR 0056).
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use telchar_document::{
    Bevel, CurvedPath, DeviceColor, Document, DocumentBuilder, FillRule, ImageSource, PageBuilder, Rect, Shadow,
    Silhouette, SoftImage,
};
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{Error, ErrorKind, IndirectBody};

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const COLORS: &[u8] = include_bytes!("../../../tests/fixtures/fonts/TelcharTestColor.ttf");

fn square() -> Silhouette {
    let mut what = Silhouette::new();
    what.rectangle(Rect::new(100.0, 100.0, 140.0, 140.0));
    what
}

/// The opacity of a shadow at places of the page, in percent.
fn opacities(doc: DocumentBuilder, shadow: SoftImage, places: &[(f64, f64)]) -> Vec<i32> {
    let mut doc = doc;
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_soft_image(Some(&shadow));
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let Some(IndirectBody::Stream(stream)) = doc.file().get(shadow.image).unwrap() else { panic!("no image") };
    let image = doc.decoded_image(&stream).unwrap();
    let mask = &image.mask.as_ref().unwrap().image;
    let pixel = |v: f64, count: u32| ((v * f64::from(count)) as u32).min(count - 1) as usize;
    let at = |&(x, y): &(f64, f64)| {
        let area = shadow.area;
        let column = pixel((x - area.llx) / area.width(), mask.width);
        let row = pixel((area.ury - y) / area.height(), mask.height);
        (f64::from(mask.data[row * mask.width as usize + column]) / 2.55).round() as i32
    };
    places.iter().map(at).collect()
}

#[test]
fn shadows_fade_at_the_edges() {
    let mut doc = DocumentBuilder::new();
    let shadow = Shadow::new((10.0, -5.0), 8.0).with_opacity(0.8);
    let shadow = doc.add_shadow(&square(), &shadow).unwrap().unwrap();
    // It is moved, and ends where nothing can be seen.
    assert!((shadow.area.llx - 98.5).abs() < 2.0 && (shadow.area.ury - 146.5).abs() < 2.0, "{:?}", shadow.area);
    let places = [(130.0, 115.0), (110.2, 115.0), (102.0, 115.0), (130.0, 134.8), (150.0, 95.0)];
    let [middle, edge, outside, top, corner] = opacities(doc, shadow, &places)[..] else { panic!() };
    assert_eq!(middle, 80);
    assert!((edge - 40).abs() <= 4 && (top - 40).abs() <= 4, "{edge} {top}");
    assert!(outside <= 3 && (corner - 20).abs() <= 4, "{outside} {corner}");
}

#[test]
fn inner_shadows_stay_inside() {
    let mut doc = DocumentBuilder::new();
    let shadow = doc.add_inner_shadow(&square(), &Shadow::new((6.0, 0.0), 4.0)).unwrap().unwrap();
    assert!(shadow.area.llx >= 99.5 && shadow.area.urx <= 140.5, "{:?}", shadow.area);
    let places = [(101.0, 120.0), (106.1, 120.0), (120.0, 120.0), (139.0, 120.0)];
    let [left, edge, middle, right] = opacities(doc, shadow, &places)[..] else { panic!() };
    assert!(left >= 48 && (edge - 25).abs() <= 4 && middle == 0 && right == 0, "{left} {edge} {middle} {right}");
}

#[test]
fn bevels_light_and_shade_edges() {
    let mut doc = DocumentBuilder::new();
    let images = doc.add_bevel(&square(), &Bevel::new(6.0)).unwrap();
    let [light, shade] = images[..] else { panic!("{images:?}") };
    // Light from the upper left: on the left and top edges, inside.
    let places = [(101.5, 120.0), (120.0, 138.5), (138.5, 120.0), (120.0, 101.5), (120.0, 120.0), (98.0, 120.0)];
    let mut copy = DocumentBuilder::new();
    let bright = opacities(std::mem::replace(&mut doc, DocumentBuilder::new()), light, &places);
    let images = copy.add_bevel(&square(), &Bevel::new(6.0)).unwrap();
    let dark = opacities(copy, images[1], &places);
    let [left, top, right, bottom, middle, outside] = bright[..] else { panic!() };
    assert!(left > 30 && top > 30 && right == 0 && bottom == 0 && middle == 0 && outside == 0, "{bright:?}");
    let [left, top, right, bottom, middle, outside] = dark[..] else { panic!() };
    assert!(left == 0 && top == 0 && right > 30 && bottom > 30 && middle == 0 && outside == 0, "{dark:?}");
    assert!(left <= 75 && right <= 75);
    assert!(shade.area.llx >= 99.0 && shade.area.urx <= 141.0, "{:?}", shade.area);
    // Nothing gives nothing, and wrong values are errors.
    assert!(doc.add_bevel(&Silhouette::new(), &Bevel::new(3.0)).unwrap().is_empty());
    for bevel in [
        Bevel::new(0.0),
        Bevel::new(f64::NAN),
        Bevel { elevation: 0.0, ..Bevel::new(3.0) },
        Bevel { opacity: 2.0, ..Bevel::new(3.0) },
        Bevel { angle: f64::INFINITY, ..Bevel::new(3.0) },
        Bevel { shade: DeviceColor::Gray(-1.0), ..Bevel::new(3.0) },
    ] {
        assert!(doc.add_bevel(&square(), &bevel).is_err(), "{bevel:?}");
    }
    // Light from straight above shows no edges.
    let flat = doc.add_bevel(&square(), &Bevel { elevation: 90.0, ..Bevel::new(3.0) }).unwrap();
    assert!(flat.is_empty() || flat.len() == 1, "{flat:?}");
}

#[test]
fn shapes_text_and_pictures_throw_shadows() {
    let mut doc = DocumentBuilder::new();
    let sharp = Shadow::new((0.0, 0.0), 0.0).with_opacity(1.0);
    // A frame with a hole.
    let frame = |min: f64, max: f64| {
        CurvedPath::new((min, min)).line_to((max, min)).line_to((max, max)).line_to((min, max)).line_to((min, min))
    };
    let mut what = Silhouette::new();
    what.fill(&[frame(0.0, 60.0), frame(20.0, 40.0)], FillRule::EvenOdd).ellipse(100.0, 30.0, 20.0, 10.0);
    what.stroke(&CurvedPath::new((140.0, 0.0)).line_to((140.0, 60.0)), 6.0);
    let picture = Image::new(2, 1, ColorSpace::Gray, 8, vec![0, 0]).unwrap().with_alpha8(vec![0, 255]).unwrap();
    what.image(&ImageSource::Raw(picture), Rect::new(160.0, 0.0, 200.0, 20.0)).unwrap();
    let shadow = doc.add_shadow(&what, &sharp).unwrap().unwrap();
    let places = [
        (10.0, 30.0),
        (30.0, 30.0),
        (100.0, 30.0),
        (118.0, 22.0),
        (141.0, 30.0),
        (150.0, 30.0),
        (165.0, 10.0),
        (198.0, 10.0),
    ];
    assert_eq!(opacities(doc, shadow, &places), [100, 0, 100, 0, 100, 0, 0, 100]);

    // Text: the stem of an l, and what is right of it.
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(FONT).unwrap();
    let text = doc.shape(font, "l").unwrap();
    let mut what = Silhouette::new();
    what.text(&doc, font, 100.0, 50.0, 50.0, &text).unwrap();
    let shadow = doc.add_shadow(&what, &sharp).unwrap().unwrap();
    assert!(shadow.area.width() < 12.0 && shadow.area.height() > 70.0, "{:?}", shadow.area);

    // Glyphs with colours have the outlines of their layers.
    let font = doc.add_font(COLORS).unwrap();
    let text = doc.shape(font, "aB \u{1F600}B").unwrap();
    assert!(!text.colored.is_empty());
    let mut what = Silhouette::new();
    what.text(&doc, font, 20.0, 0.0, 0.0, &text).unwrap();
    assert!(doc.add_shadow(&what, &sharp).unwrap().is_some());
}

#[test]
fn colors_of_shadows() {
    for (color, space) in [
        (DeviceColor::Gray(0.5), "DeviceGray"),
        (DeviceColor::Cmyk(1.0, 0.0, 0.0, 0.5), "DeviceCMYK"),
        (DeviceColor::Rgb(1.0, 0.0, 0.0), "Indexed"),
    ] {
        let mut doc = DocumentBuilder::new();
        let shadow = doc.add_shadow(&square(), &Shadow::glow(color, 5.0)).unwrap().unwrap();
        let mut page = PageBuilder::new(Rect::a4());
        page.draw_soft_image(Some(&shadow));
        doc.add_page(page).unwrap();
        let bytes = doc.finish().unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(space), "{space}");
    }
}

#[test]
fn nothing_throws_no_shadow() {
    let mut doc = DocumentBuilder::new();
    assert_eq!(doc.add_shadow(&Silhouette::new(), &Shadow::new((1.0, 1.0), 2.0)).unwrap(), None);
    assert_eq!(doc.add_inner_shadow(&Silhouette::new(), &Shadow::new((1.0, 1.0), 2.0)).unwrap(), None);
    let invisible = Shadow::new((1.0, 1.0), 2.0).with_opacity(0.0);
    assert_eq!(doc.add_shadow(&square(), &invisible).unwrap(), None);
}

#[test]
fn wrong_values() {
    let mut doc = DocumentBuilder::new();
    for shadow in [
        Shadow::new((0.0, 0.0), -1.0),
        Shadow::new((0.0, 0.0), f64::NAN),
        Shadow::new((f64::INFINITY, 0.0), 1.0),
        Shadow::new((0.0, 0.0), 1.0).with_opacity(1.5),
    ] {
        assert!(doc.add_shadow(&square(), &shadow).is_err(), "{shadow:?}");
        assert!(doc.add_inner_shadow(&square(), &shadow).is_err(), "{shadow:?}");
    }
    let mut far = Silhouette::new();
    far.rectangle(Rect::new(0.0, 0.0, f64::INFINITY, 1.0));
    assert!(doc.add_shadow(&far, &Shadow::new((0.0, 0.0), 1.0)).is_err());
    // A huge area has larger pixels.
    let mut huge = Silhouette::new();
    huge.rectangle(Rect::new(0.0, 0.0, 1e6, 1e6));
    assert!(doc.add_shadow(&huge, &Shadow::new((0.0, 0.0), 0.0)).unwrap().is_some());
}

fn samples(image: ImageSource) -> Image {
    let ImageSource::Raw(image) = image else { panic!("no samples") };
    image
}

#[test]
fn soft_edges_and_blur() {
    let halves: Vec<u8> = (0..40 * 40).map(|i| if i % 40 < 20 { 0 } else { 200 }).collect();
    let image = ImageSource::Raw(Image::new(40, 40, ColorSpace::Gray, 8, halves).unwrap());
    let soft = samples(image.with_soft_edges(6.0).unwrap());
    let alpha = soft.alpha.unwrap();
    let row = &alpha[20 * 40..21 * 40];
    assert!(row[0] < 40 && row[3] > 100 && row[12] == 255 && row.windows(2).take(18).all(|w| w[0] <= w[1]), "{row:?}");
    assert!(alpha[0] < row[0]);
    let blurred = samples(image.blurred(6.0).unwrap());
    assert!(blurred.alpha.is_none());
    let at = |x: usize| blurred.data[(20 * 40 + x) * 3];
    assert_eq!((at(0), at(39)), (0, 200));
    assert!((at(19) as i32 + at(20) as i32 - 200).abs() <= 3 && at(15) > 0 && at(24) < 200);
    // Without softness, nothing changes.
    assert_eq!(samples(image.blurred(0.0).unwrap()).data[60], 200);

    // JPEG files are decoded.
    for (name, data) in [
        ("gray", &include_bytes!("../../../tests/fixtures/images/gray.jpg")[..]),
        ("rgb", include_bytes!("../../../tests/fixtures/images/icc.jpg")),
    ] {
        let blurred = samples(ImageSource::from_bytes(data).unwrap().blurred(2.0).unwrap());
        assert_eq!((blurred.width, blurred.height, blurred.icc_profile.is_some()), (40, 24, name == "rgb"));
    }
    let cmyk = ImageSource::from_bytes(include_bytes!("../../../tests/fixtures/images/cmyk.jpg")).unwrap();
    let is_unsupported = |e: Error| matches!(e.kind, ErrorKind::Unsupported(_));
    assert!(is_unsupported(cmyk.blurred(1.0).unwrap_err()) && is_unsupported(cmyk.with_soft_edges(1.0).unwrap_err()));
    assert!(image.blurred(-1.0).is_err() && image.with_soft_edges(f64::NAN).is_err());
}
