#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]
//! JPEG 2000 images (ISO 32000-2 7.4.9).

use telchar_document::{
    Annotation, ColorSpace, Document, DocumentBuilder, ImageOptions, ImageSource, InlineImage, JpxColorSpace,
    PageBuilder, Rect, RedactionOptions,
};
use telchar_filters::JpxImage;
use telchar_images::{ColorSpace as Samples, Image};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Stream};

const WIDTH: usize = 61;
const HEIGHT: usize = 47;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/jpx/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn source(name: &str) -> ImageSource {
    ImageSource::from_bytes(&fixture(&format!("{name}.jp2"))).unwrap()
}

/// The channels of a fixture.
fn channels(name: &str) -> Vec<Vec<i32>> {
    let data = fixture(&format!("{name}.bin"));
    let values: Vec<i32> = data.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]).into()).collect();
    values.chunks(WIDTH * HEIGHT).map(<[i32]>::to_vec).collect()
}

/// A document with the image on the square from 0 to 61 and 47.
fn page_with(doc: DocumentBuilder, image: ObjectId, marks: &[Rect]) -> Vec<u8> {
    let mut doc = doc;
    let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
    page.draw_image(image, 0.0, 0.0, WIDTH as f64, HEIGHT as f64);
    for mark in marks {
        page.add_annotation(&mut doc, Annotation::redaction([*mark])).unwrap();
    }
    doc.add_page(page).unwrap();
    doc.finish().unwrap()
}

fn images(pdf: &[u8]) -> Vec<(ObjectId, Stream)> {
    let doc = Document::open(pdf).unwrap();
    let ids: Vec<_> = doc.file().object_ids().collect();
    ids.into_iter()
        .filter_map(|id| match doc.file().get(id).unwrap() {
            Some(IndirectBody::Stream(s)) if s.dict.get_name("Subtype").is_some_and(|n| *n == "Image") => Some((id, s)),
            _ => None,
        })
        .collect()
}

fn messages(pdf: &[u8]) -> Vec<String> {
    Document::open(pdf).unwrap().check().into_iter().map(|d| d.message).collect()
}

fn with_image(name: &str, options: &ImageOptions) -> telchar_syntax::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let image = doc.add_image_with(&source(name), options)?;
    Ok(page_with(doc, image, &[]))
}

#[test]
fn files_are_embedded_as_they_are() {
    for (name, mask) in [
        ("changes", None),
        ("cmyk", None),
        ("sycc", None),
        ("palette", Some(1)),
        ("depths", Some(1)),
        ("opacity", Some(1)),
        ("premultiplied", Some(2)),
    ] {
        let pdf = with_image(name, &ImageOptions::default()).unwrap();
        assert_eq!(messages(&pdf), [""; 0], "{name}");
        let (_, stream) = images(&pdf).remove(0);
        assert_eq!(stream.data, fixture(&format!("{name}.jp2")));
        assert_eq!(stream.dict.get_name("Filter").unwrap(), "JPXDecode");
        assert_eq!((stream.dict.get_integer("Width"), stream.dict.get_integer("Height")), (Some(61), Some(47)));
        assert!(!stream.dict.contains_key("ColorSpace") && !stream.dict.contains_key("SMask"));
        assert_eq!(stream.dict.get_integer("SMaskInData"), mask, "{name}");
    }
}

#[test]
fn colour_spaces_of_the_document() {
    let space = |s: ColorSpace| ImageOptions { space: Some(s), ..ImageOptions::default() };
    let pdf = with_image("changes", &space(ColorSpace::DeviceRgb)).unwrap();
    assert_eq!(messages(&pdf), [""; 0]);
    assert_eq!(images(&pdf)[0].1.dict.get_name("ColorSpace").unwrap(), "DeviceRGB");
    // The wrong number of components, and samples that no other space has.
    assert!(with_image("changes", &space(ColorSpace::DeviceGray)).is_err());
    assert!(with_image("sycc", &space(ColorSpace::DeviceRgb)).is_err());
    // Decode needs a colour space in the document.
    let decode = ImageOptions { decode: Some(vec![1.0, 0.0, 1.0, 0.0, 1.0, 0.0]), ..ImageOptions::default() };
    assert!(with_image("changes", &decode).is_err());
    let pdf = with_image("changes", &ImageOptions { space: Some(ColorSpace::DeviceRgb), ..decode }).unwrap();
    assert_eq!(messages(&pdf), [""; 0]);
    // The opacity in the file is a mask already.
    let soft = Image::new(1, 1, Samples::Gray, 8, vec![9]).unwrap();
    let options = ImageOptions { soft_mask: Some(soft), ..ImageOptions::default() };
    assert!(with_image("palette", &options).is_err());
    assert!(with_image("changes", &options).is_ok());

    let mut doc = DocumentBuilder::new();
    let image = doc.add_image(&source("cmyk").without_icc_profile()).unwrap();
    let pdf = page_with(doc, image, &[]);
    assert_eq!(images(&pdf)[0].1.dict.get_name("ColorSpace").unwrap(), "DeviceCMYK");
    assert!(InlineImage::new(&source("changes").without_icc_profile()).is_err());

    // CIEJab, and a profile that is none.
    for (space, bytes) in [(16u8, 19u8), (16, 14)] {
        let mut data = fixture("changes.jp2");
        let at = data.windows(4).position(|w| w == b"colr").unwrap() + 10;
        assert_eq!(data[at], space);
        data[at] = bytes;
        let image = ImageSource::from_bytes(&data).unwrap();
        let mut doc = DocumentBuilder::new();
        assert!(doc.add_image(&image).is_err());
        assert!(doc.add_image_in(&image, &ColorSpace::DeviceRgb).is_ok());
    }
}

#[test]
fn codestreams_become_files() {
    let file = fixture("bypass.jp2");
    let start = file.windows(4).position(|w| w == b"jp2c").unwrap() + 4;
    let ImageSource::Jpeg2000 { info, data } = ImageSource::from_bytes(&file[start..]).unwrap() else { panic!() };
    assert!(info.is_file && data.ends_with(&file[start..]));
    assert_eq!(info.color_spaces, [JpxColorSpace::Enumerated(17)]);
    let start = fixture("cmyk.jp2").windows(4).position(|w| w == b"jp2c").unwrap() + 4;
    assert!(ImageSource::jpeg2000(fixture("cmyk.jp2")[start..].to_vec()).is_err());
    assert!(ImageSource::jpeg2000(file[..1000].to_vec()).is_err());
}

#[test]
fn stencil_masks() {
    let mut doc = DocumentBuilder::new();
    assert!(doc.add_stencil_image(&source("bypass"), false).is_err());
    let image = doc.add_stencil_image(&source("bilevel"), false).unwrap();
    let pdf = page_with(doc, image, &[Rect::new(0.0, 0.0, 16.0, 47.0)]);
    assert_eq!(messages(&pdf), [""; 0]);
    let result = Document::open(&pdf).unwrap().apply_redactions(&RedactionOptions::new()).unwrap();
    let stream = images(&result.pdf).remove(0).1;
    assert_eq!(messages(&result.pdf), [""; 0]);
    let data = Document::open(&result.pdf).unwrap().stream_data(&stream).unwrap();
    let before = &channels("bilevel")[0];
    for (y, row) in data.chunks(8).enumerate() {
        assert_eq!(row[..2], [0xFF, 0xFF]);
        for x in 16..WIDTH {
            assert_eq!(i32::from(row[x / 8] >> (7 - x % 8) & 1), before[y * WIDTH + x]);
        }
    }
}

/// A file with an image of these entries.
fn file_with(name: &str, dict: Dictionary) -> Vec<u8> {
    file_with_data(fixture(&format!("{name}.jp2")), dict)
}

fn file_with_data(data: Vec<u8>, entries: Dictionary) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let mut dict = Dictionary::new()
        .with("Type", Object::name("XObject"))
        .with("Subtype", Object::name("Image"))
        .with("Width", 61)
        .with("Height", 47)
        .with("Filter", Object::name("JPXDecode"));
    for (key, value) in entries.iter() {
        dict.insert(key.clone(), value.clone());
    }
    let image = doc.add_object(Stream::new(dict, data));
    page_with(doc, image, &[Rect::new(0.0, 0.0, 16.0, 47.0)])
}

#[test]
fn diagnostics() {
    let none = Dictionary::new;
    let gray = || Dictionary::new().with("ColorSpace", Object::name("DeviceGray"));
    for (name, entries, expected) in [
        ("changes", none(), ""),
        ("palette", none().with("SMaskInData", 1), ""),
        // Opacity can be ignored.
        ("palette", none().with("SMaskInData", 0), ""),
        ("palette", none().with("SMaskInData", 2), "SMaskInData shall be 1"),
        ("palette", none().with("SMaskInData", 3), "0, 1 or 2"),
        ("changes", none().with("SMaskInData", 1), "no opacity"),
        ("changes", none().with("Width", 60), "61 x 47"),
        ("changes", gray(), "3 colour channels"),
        ("bypass", none().with("ImageMask", true), "one channel with 1 bit"),
        ("bilevel", none().with("ImageMask", true), ""),
    ] {
        let found = messages(&file_with(name, entries.clone()));
        match expected {
            "" => assert_eq!(found, [""; 0], "{name} {entries:?}"),
            _ => assert!(found.len() == 1 && found[0].contains(expected), "{name} {entries:?}: {found:?}"),
        }
    }
    let file = fixture("bypass.jp2");
    let start = file.windows(4).position(|w| w == b"jp2c").unwrap() + 4;
    let found = messages(&file_with_data(file[start..].to_vec(), gray()));
    assert!(found.len() == 1 && found[0].contains("not only a codestream"), "{found:?}");
    assert_eq!(messages(&file_with_data(file[..900].to_vec(), none())).len(), 1);
}

fn redacted(pdf: &[u8]) -> Vec<(Stream, Vec<u8>)> {
    let result = Document::open(pdf).unwrap().apply_redactions(&RedactionOptions::new()).unwrap();
    assert_eq!(result.report.pages[0].images_changed, 1);
    assert_eq!(messages(&result.pdf), [""; 0]);
    let doc = Document::open(&result.pdf).unwrap();
    let decoded = |(_, stream): (ObjectId, Stream)| {
        assert!(stream.dict.get_name("Filter").is_none_or(|n| *n != "JPXDecode"));
        let data = doc.stream_data(&stream).unwrap();
        (stream, data)
    };
    images(&result.pdf).into_iter().map(decoded).collect()
}

/// The part of an image under a mark is destroyed, the rest stays.
#[test]
fn redaction() {
    for name in ["changes", "palette", "opacity", "premultiplied", "cmyk", "sycc", "depths"] {
        let mut doc = DocumentBuilder::new();
        let image = doc.add_image(&source(name)).unwrap();
        let found = redacted(&page_with(doc, image, &[Rect::new(0.0, 0.0, 16.0, 47.0)]));
        // The image and one mask; the opacity of the file exists nowhere else.
        assert_eq!(found.len(), 2, "{name}");
        let is_mask = |s: &Stream| {
            s.dict.contains_key("ImageMask") || s.dict.get_name("ColorSpace").is_some_and(|n| *n == "DeviceGray")
        };
        let (image, data) = found.iter().find(|(s, _)| !is_mask(s)).unwrap();
        let (mask, alpha) = found.iter().find(|(s, _)| is_mask(s)).unwrap();
        let space = image.dict.get("ColorSpace").unwrap();
        assert_eq!(*space == Object::name("DeviceCMYK"), name == "cmyk");
        if matches!(name, "sycc" | "depths") {
            continue;
        }
        let channels = channels(name);
        let colors = if name == "cmyk" { 4 } else { 3 };
        assert_eq!(data.len(), WIDTH * HEIGHT * colors);
        let opaque = channels.len() == colors;
        assert_eq!(opaque, mask.dict.contains_key("ImageMask"));
        for (i, pixel) in data.chunks(colors).enumerate() {
            let removed = i % WIDTH < 16;
            let empty = if name == "cmyk" { 0 } else { 255 };
            for (value, channel) in pixel.iter().zip(&channels) {
                assert_eq!(i32::from(*value), if removed { empty } else { channel[i] }, "{name} {i}");
            }
            if !opaque {
                assert_eq!(i32::from(alpha[i]), if removed { 0 } else { channels[3][i] });
            }
        }
        assert_eq!(mask.dict.contains_key("Matte"), name == "premultiplied");
    }
}

/// Indices of the document's palette, and a colour key, have fewer bits in
/// the file.
#[test]
fn redaction_with_entries_for_the_bits_in_the_file() {
    let palette: Vec<u8> = (0..24).collect();
    let indexed = Object::Array(vec![
        Object::name("Indexed"),
        Object::name("DeviceRGB"),
        7.into(),
        telchar_syntax::PdfString::hex(palette).into(),
    ]);
    let decode = Object::Array(vec![7.into(), 0.into()]);
    let pdf = file_with("palette", Dictionary::new().with("ColorSpace", indexed).with("Decode", decode));
    assert_eq!(messages(&pdf), [""; 0]);
    let found = redacted(&pdf);
    let (image, data) = found.iter().find(|(s, _)| !s.dict.contains_key("ImageMask")).unwrap();
    assert_eq!(image.dict.get_integer("BitsPerComponent"), Some(4));
    let decode: Vec<_> = image.dict.get_array("Decode").unwrap().iter().map(|v| v.as_number().unwrap()).collect();
    assert_eq!(decode, [7.0, -8.0]);
    let file = fixture("palette.jp2");
    let indices = JpxImage::read(&file).unwrap().without_palette().decode(&file, 1 << 20).unwrap();
    assert_eq!(i32::from(data[10] & 15), indices.samples[0][21]);

    let key = Object::Array(vec![1.into(), 1.into()]);
    let entries = Dictionary::new().with("ColorSpace", Object::name("DeviceGray")).with("Mask", key);
    let found = redacted(&file_with("bilevel", entries));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0.dict.get_array("Mask").unwrap(), [1.into(), 1.into()]);
    // What was removed has the transparent colour.
    assert_eq!(found[0].1[..2], [0xFF, 0xFF]);
}
