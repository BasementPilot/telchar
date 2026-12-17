//! Colours and images for a press (ISO 32000-2 8.6.5.5, 8.6.5.9).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_document::{
    ConversionOptions, DeviceColor, Document, DocumentBuilder, IccProfile, ImageSource, InkConverter, Metadata,
    OutputIntent, OutputIntentSubtype, PageBox, PageBuilder, Rect, RenderingIntent, ToneCurve,
};
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{ErrorKind, PdfDate};

const PRESS: &[u8] = include_bytes!("../../../tests/fixtures/icc/TelcharTestCMYK.icc");

fn press() -> IccProfile {
    IccProfile::parse(PRESS).unwrap()
}

fn converter(options: ConversionOptions) -> InkConverter {
    InkConverter::new(&press(), options).unwrap()
}

fn raw(image: ImageSource) -> Image {
    match image {
        ImageSource::Raw(image) => image,
        other => panic!("{other:?}"),
    }
}

fn fixture(name: &str) -> ImageSource {
    let path = format!("{}/../../tests/fixtures/images/{name}", env!("CARGO_MANIFEST_DIR"));
    ImageSource::from_bytes(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn colors_become_inks() {
    let converter = converter(ConversionOptions::default());
    assert!(converter.color([1.0; 3]).iter().all(|v| *v < 0.02), "white is paper");
    let [c, m, y, k] = converter.color([0.0; 3]);
    assert!(k > 0.8 && c + m + y > 1.0, "black has all inks: {c} {m} {y} {k}");
    let [c, m, y, k] = converter.color([1.0, 0.0, 0.0]);
    assert!(m > 0.8 && y > 0.8 && c < 0.2 && k < 0.2);
    // Values outside of the range count as its ends.
    assert_eq!(converter.color([2.0, -1.0, f64::NAN]), converter.color([1.0, 0.0, 0.0]));
}

#[test]
fn other_device_colors_stay() {
    let converter = converter(ConversionOptions::default());
    for color in [DeviceColor::Gray(0.3), DeviceColor::Cmyk(0.1, 0.2, 0.3, 0.4)] {
        assert_eq!(converter.device_color(color), color);
    }
    let [c, m, y, k] = converter.color([0.2, 0.4, 0.6]);
    assert_eq!(converter.device_color(DeviceColor::Rgb(0.2, 0.4, 0.6)), DeviceColor::Cmyk(c, m, y, k));
}

#[test]
fn pure_grays_have_only_black_ink() {
    let options = ConversionOptions::default().with_pure_grays();
    let converter = converter(options);
    assert_eq!(converter.color([0.0; 3]), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(converter.color([1.0; 3]), [0.0; 4]);
    let mut last = 1.0;
    for i in 1..20 {
        let [c, m, y, k] = converter.color([f64::from(i) / 20.0; 3]);
        assert_eq!([c, m, y], [0.0; 3]);
        assert!(k < last && k > 0.0, "{k} {last}");
        last = k;
    }
    // Nearly gray is a colour.
    assert!(converter.color([0.5, 0.5, 0.51])[0] > 0.1);
    // Images only if they have no other pixels.
    let image = |data: &[u8]| {
        let image = Image::new(2, 1, ColorSpace::Rgb, 8, data.to_vec()).unwrap();
        raw(converter.image(&ImageSource::Raw(image)).unwrap()).data
    };
    let gray = image(&[0, 0, 0, 90, 90, 90]);
    assert_eq!((&gray[..7], gray[7] > 100), (&[0, 0, 0, 255, 0, 0, 0][..], true));
    assert!(image(&[0, 0, 0, 90, 91, 90])[0] > 200);
}

/// The values are those of LittleCMS 2.16.
#[test]
fn intents_and_black_point() {
    use RenderingIntent::{AbsoluteColorimetric, Perceptual, RelativeColorimetric, Saturation};
    for (intent, compensates, expected) in [
        (Perceptual, true, [[228, 216, 204, 241], [33, 236, 255, 14], [228, 156, 0, 3]]),
        (RelativeColorimetric, true, [[228, 215, 203, 241], [33, 236, 255, 14], [228, 156, 0, 3]]),
        (RelativeColorimetric, false, [[233, 224, 210, 245], [31, 235, 255, 14], [228, 157, 0, 3]]),
        (Saturation, true, [[228, 216, 204, 241], [33, 236, 255, 14], [228, 156, 0, 3]]),
        (AbsoluteColorimetric, true, [[230, 220, 208, 244], [21, 233, 254, 10], [223, 150, 0, 1]]),
    ] {
        let mut options = ConversionOptions::default().with_intent(intent);
        if !compensates {
            options = options.without_black_point_compensation();
        }
        let converter = converter(options);
        for (rgb, expected) in [[8u8, 8, 8], [200, 60, 30], [90, 140, 250]].iter().zip(expected) {
            let inks = converter.color(rgb.map(|v| f64::from(v) / 255.0)).map(|v| (v * 255.0).round() as i32);
            let is_near = inks.iter().zip(expected).all(|(a, b): (&i32, i32)| (a - b).abs() <= 1);
            assert!(is_near, "{intent:?} {rgb:?}: {inks:?}, not {expected:?}");
        }
    }
}

#[test]
fn jpeg_2000_images() {
    let converter = converter(ConversionOptions::default());
    let file = |name: &str| {
        let path = format!("{}/../../tests/fixtures/jpx/{name}", env!("CARGO_MANIFEST_DIR"));
        ImageSource::from_bytes(&std::fs::read(path).unwrap()).unwrap()
    };
    for name in ["lrcp.jp2", "sycc.jp2", "palette.jp2"] {
        let out = raw(converter.image(&file(name)).unwrap());
        assert_eq!((out.color, out.alpha.is_some()), (ColorSpace::Cmyk, name == "palette.jp2"), "{name}");
    }
    let cmyk = file("cmyk.jp2");
    assert_eq!(converter.image(&cmyk).unwrap(), cmyk);
    // The same picture with its own colours, and mixed with black.
    let (plain, mixed) = (raw(converter.image(&file("opacity.jp2")).unwrap()), file("premultiplied.jp2"));
    let mixed = raw(converter.image(&mixed).unwrap());
    assert!(plain.alpha.is_some() && mixed.alpha.is_some());
}

#[test]
fn profiles_of_other_kinds_are_refused() {
    let error = InkConverter::new(&IccProfile::srgb().unwrap(), ConversionOptions::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidContent);
    let gray = IccProfile::gray("gray", ToneCurve::Gamma(2.2)).unwrap();
    for other in [gray, press()] {
        assert!(converter(ConversionOptions::default()).with_rgb(&other).is_err());
    }
}

#[test]
fn another_meaning_of_rgb() {
    let points = [(0.64, 0.33), (0.21, 0.71), (0.15, 0.06)];
    let wide = IccProfile::rgb("wide", (0.3127, 0.3290), points, ToneCurve::Gamma(2.2)).unwrap();
    let plain = converter(ConversionOptions::default());
    let other = converter(ConversionOptions::default()).with_rgb(&wide).unwrap();
    assert_ne!(plain.color([0.2, 0.7, 0.3]), other.color([0.2, 0.7, 0.3]));
    // The profile of an image counts more than that of the converter.
    let mut image = Image::new(1, 1, ColorSpace::Rgb, 8, vec![51, 178, 77]).unwrap();
    image.icc_profile = Some(wide.data().to_vec());
    let image = ImageSource::Raw(image);
    assert_eq!(plain.image(&image).unwrap(), other.image(&image).unwrap());
    let bare = image.without_icc_profile();
    assert_ne!(plain.image(&bare).unwrap(), other.image(&bare).unwrap());
}

#[test]
fn images_keep_size_and_opacity() {
    let converter = converter(ConversionOptions::default());
    let rgb = [[255u8, 0, 0], [0, 0, 0], [255, 255, 255], [10, 200, 30], [10, 200, 30], [1, 2, 3]];
    let image = Image::new(3, 2, ColorSpace::Rgb, 8, rgb.concat()).unwrap();
    let image = image.with_alpha8(vec![0, 1, 2, 3, 4, 5]).unwrap();
    let out = raw(converter.image(&ImageSource::Raw(image.clone())).unwrap());
    assert_eq!((out.width, out.height, out.bits), (3, 2, 8));
    assert_eq!((out.color.clone(), out.alpha.clone()), (ColorSpace::Cmyk, image.alpha));
    for (pixel, inks) in rgb.iter().zip(out.data.chunks(4)) {
        let expected = converter.color(pixel.map(|v| f64::from(v) / 255.0)).map(|v| (v * 255.0 + 0.5) as u8);
        assert_eq!(inks, expected);
    }
}

#[test]
fn palettes_deep_samples_and_color_keys() {
    let converter = converter(ConversionOptions::default());
    let inks = |rgb: [u8; 3]| converter.color(rgb.map(|v| f64::from(v) / 255.0)).map(|v| (v * 255.0 + 0.5) as u8);
    // Two bits for each index; 3 is behind the end.
    let palette = vec![255, 0, 0, 0, 0, 255];
    let image = Image::new(3, 1, ColorSpace::Indexed { palette }, 2, vec![0b0001_1100]).unwrap();
    let out = raw(converter.image(&ImageSource::Raw(image)).unwrap());
    assert_eq!(out.data, [inks([255, 0, 0]), inks([0, 0, 255]), inks([0, 0, 255])].concat());

    let mut image = Image::new(2, 1, ColorSpace::Rgb, 16, vec![0, 0, 0, 0, 0, 0, 255, 255, 128, 0, 0, 1]).unwrap();
    image.color_key = Some(vec![0, 0, 0]);
    let out = raw(converter.image(&ImageSource::Raw(image)).unwrap());
    assert_eq!((out.bits, out.data.len()), (16, 16));
    assert_eq!((out.alpha, out.color_key), (Some(vec![0, 255]), None));
}

#[test]
fn files_of_several_formats() {
    let converter = converter(ConversionOptions::default());
    for name in [
        "rgb8.png",
        "rgb16.png",
        "rgb_icc.png",
        "rgb_trns.png",
        "palette8.png",
        "palette_trns.png",
        "rgb.jpg",
        "plain_rgb.jpg",
    ] {
        let image = fixture(name);
        let out = converter.image(&image).unwrap();
        assert_eq!(out.size(), image.size(), "{name}");
        assert_eq!(raw(out).color, ColorSpace::Cmyk, "{name}");
    }
    for name in ["gray8.png", "cmyk.jpg"] {
        let image = fixture(name);
        assert_eq!(converter.image(&image).unwrap(), image, "{name}");
    }
}

#[test]
fn converted_colors_fit_pdf_x4() {
    let write = |converts: bool| {
        let date = Some(PdfDate::utc(2026, 12, 17, 12, 0, 0).unwrap());
        let title = Some("x".into());
        let metadata = Metadata { title, created: date, modified: date, ..Metadata::default() };
        let intent = OutputIntent {
            profile: Some(press()),
            info: Some("Test".into()),
            ..OutputIntent::new(OutputIntentSubtype::PdfX, "Custom")
        };
        let mut doc = DocumentBuilder::pdf_x4(&metadata, &intent).unwrap();
        let converter = converter(ConversionOptions::default());
        let mut image = fixture("rgba8.png").without_icc_profile();
        if converts {
            image = converter.image(&image).unwrap();
        }
        let image = doc.add_image(&image).unwrap();
        let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
        page.set_box(PageBox::Trim, Rect::from_size(100.0, 100.0));
        page.draw_image(image, 0.0, 0.0, 50.0, 50.0);
        doc.add_page(page).unwrap();
        doc.finish()
    };
    let file = write(true).unwrap();
    assert!(Document::open(&file).unwrap().check_pdfx().is_empty());
    let error = write(false).unwrap_err();
    assert!(error.message.contains("DeviceRGB"), "{error}");
}
