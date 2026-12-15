#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Image XObjects (ISO 32000-2 8.9.5, 8.9.6.4, 8.6.6.3, 11.6.5.2, 7.4.8).

use telchar_document::{Document, DocumentBuilder, ImageSource, PageBuilder, Rect};
use telchar_filters::{DecodeLimits, decode_stream};
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, ObjectId, Stream};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/images/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Embeds `source` on a page and returns (document bytes, image object id).
fn embed(source: &ImageSource, compress: bool) -> (Vec<u8>, ObjectId) {
    let mut doc = DocumentBuilder::new();
    doc.set_compress(compress);
    let id = doc.add_image(source).unwrap();
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_image(id, 10.0, 10.0, 100.0, 80.0);
    doc.add_page(page).unwrap();
    (doc.finish().unwrap(), id)
}

fn stream(d: &Document<'_>, id: ObjectId) -> Stream {
    match d.file().get(id).unwrap() {
        Some(IndirectBody::Stream(s)) => s,
        other => panic!("not a stream: {other:?}"),
    }
}

#[test]
fn raw_images_round_trip_through_filters() {
    for name in
        ["gray1.png", "gray16.png", "rgb8.png", "rgba16.png", "palette2.png", "rgb_trns.png", "palette_trns.png"]
    {
        let source = ImageSource::from_bytes(&fixture(name)).unwrap();
        let ImageSource::Raw(img) = &source else { panic!() };
        for compress in [true, false] {
            let (bytes, id) = embed(&source, compress);
            let d = Document::open(&bytes).unwrap();
            assert_eq!(d.check(), vec![], "{name}");
            let s = stream(&d, id);
            let dict = &s.dict;
            // Table 87.
            assert!(dict.has_type("XObject"));
            assert_eq!(dict.get_name("Subtype").unwrap(), "Image");
            assert_eq!(dict.get_integer("Width"), Some(13));
            assert_eq!(dict.get_integer("Height"), Some(9));
            assert_eq!(dict.get_integer("BitsPerComponent"), Some(i64::from(img.bits)));
            let samples = decode_stream(&s, &DecodeLimits::default()).unwrap();
            assert_eq!(samples, img.data, "{name} compress={compress}");
            match &img.color {
                ColorSpace::Indexed { palette } => {
                    let cs = dict.get_array("ColorSpace").unwrap();
                    assert_eq!(cs[0], Object::name("Indexed"));
                    assert_eq!(cs[2], Object::Integer((palette.len() / 3 - 1) as i64), "hival");
                    let Object::String(lookup) = &cs[3] else { panic!() };
                    assert_eq!(lookup.as_bytes(), palette.as_slice());
                }
                ColorSpace::Gray => assert_eq!(dict.get_name("ColorSpace").unwrap(), "DeviceGray"),
                ColorSpace::Rgb => assert_eq!(dict.get_name("ColorSpace").unwrap(), "DeviceRGB"),
                ColorSpace::Cmyk => unreachable!(),
            }
            match (&img.alpha, dict.get_reference("SMask")) {
                (Some(alpha), Some(smask)) => {
                    let sm = stream(&d, smask);
                    assert_eq!(sm.dict.get_name("ColorSpace").unwrap(), "DeviceGray", "Table 143");
                    assert_eq!(sm.dict.get_integer("BitsPerComponent"), Some(i64::from(img.alpha_bits)));
                    assert_eq!(&decode_stream(&sm, &DecodeLimits::default()).unwrap(), alpha);
                }
                (None, None) => {}
                other => panic!("{name}: alpha/SMask mismatch {other:?}"),
            }
            if let Some(key) = &img.color_key {
                let mask = dict.get_array("Mask").unwrap();
                assert_eq!(mask.len(), 2 * key.len(), "[min max] per component");
            } else {
                assert!(!dict.contains_key("Mask"));
            }
        }
    }
}

#[test]
fn jpeg_pass_through() {
    for (name, cs, comps) in [("gray.jpg", "DeviceGray", 1), ("rgb.jpg", "DeviceRGB", 3), ("cmyk.jpg", "DeviceCMYK", 4)]
    {
        let data = fixture(name);
        let (bytes, id) = embed(&ImageSource::from_bytes(&data).unwrap(), true);
        let d = Document::open(&bytes).unwrap();
        assert_eq!(d.check(), vec![]);
        let s = stream(&d, id);
        assert_eq!(s.dict.get_name("Filter").unwrap(), "DCTDecode");
        assert_eq!(s.dict.get_name("ColorSpace").unwrap(), cs);
        assert_eq!(s.dict.get_integer("BitsPerComponent"), Some(8));
        assert_eq!(s.data, data, "embedded unchanged");
        assert_eq!(s.dict.contains_key("Decode"), comps == 4, "Adobe CMYK is inverted");
        // The page content paints it with q cm Do Q.
        let page = &d.pages().unwrap()[0];
        let ops = telchar_document::parse_content(&d.page_content(page).unwrap()).unwrap();
        let names: Vec<&str> = ops.iter().map(|o| o.operator_str()).collect();
        assert_eq!(names, vec!["q", "cm", "Do", "Q"]);
    }
}

#[test]
fn in_memory_images_and_errors() {
    // A 2x2 CMYK image built in memory.
    let img =
        Image::new(2, 2, ColorSpace::Cmyk, 8, vec![0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 255]).unwrap();
    let (bytes, id) = embed(&ImageSource::Raw(img), true);
    let d = Document::open(&bytes).unwrap();
    assert_eq!(stream(&d, id).dict.get_name("ColorSpace").unwrap(), "DeviceCMYK");
    assert_eq!(d.check(), vec![]);
    assert!(ImageSource::from_bytes(b"GIF89a").is_err());
    assert_eq!(ImageSource::from_bytes(&fixture("progressive.jpg")).unwrap_err().kind, ErrorKind::Unsupported("7.4.8"));
    let _ = Dictionary::new();
}
