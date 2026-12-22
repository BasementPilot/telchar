#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]
//! Black-and-white images as facsimile (ISO 32000-2 7.4.6) and JBIG2 data
//! (7.4.7).

use telchar_document::{
    Annotation, CcittParams, Document, DocumentBuilder, ImageOptions, ImageSource, InlineImage, Jbig2Image,
    PageBuilder, Rect, RedactionOptions, color,
};
use telchar_filters::encode_ccitt;
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Stream};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn jbig2_page(page: u32) -> ImageSource {
    ImageSource::jbig2(Jbig2Image::from_file(&fixture("jbig2/pages.jb2"), page).unwrap()).unwrap()
}

/// The pixels of a page of that file.
fn jbig2_pixels(page: usize) -> Vec<u8> {
    fixture("jbig2/pages.bin").chunks(45 * 80).nth(page).unwrap().to_vec()
}

/// 40 x 16 pixels.
fn picture() -> Image {
    let data = (0..80u32).map(|i| (i * 37 % 251) as u8 ^ 0xF0).collect();
    Image::new(40, 16, ColorSpace::Gray, 1, data).unwrap()
}

fn with_images(doc: DocumentBuilder, images: &[ObjectId]) -> Vec<u8> {
    let mut doc = doc;
    let mut page = PageBuilder::new(Rect::from_size(300.0, 300.0));
    for image in images {
        page.draw_image(*image, 0.0, 0.0, 300.0, 300.0);
    }
    doc.add_page(page).unwrap();
    doc.finish().unwrap()
}

fn stream(doc: &Document<'_>, id: ObjectId) -> Stream {
    match doc.file().get(id).unwrap() {
        Some(IndirectBody::Stream(s)) => s,
        other => panic!("not a stream: {other:?}"),
    }
}

fn messages(pdf: &[u8]) -> Vec<String> {
    Document::open(pdf).unwrap().check().into_iter().map(|d| d.message).collect()
}

#[test]
fn fax_data_are_embedded() {
    let image = picture();
    let group4 = ImageSource::to_fax(&image).unwrap();
    let params = CcittParams { k: 4, end_of_line: true, byte_align: true, black_is_1: true, ..CcittParams::default() };
    let params = CcittParams { columns: 40, ..params };
    let plain = CcittParams { black_is_1: false, ..params.clone() };
    // The height is found, and the polarity of decoders does not matter.
    let group3 = ImageSource::fax(encode_ccitt(&image.data, &plain).unwrap(), params).unwrap();
    assert_eq!((group4.size(), group3.size()), ((40, 16), (40, 16)));

    let mut doc = DocumentBuilder::new();
    let ids = [doc.add_image(&group4).unwrap(), doc.add_image(&group3).unwrap()];
    let stencil = doc.add_stencil_image(&group4, true).unwrap();
    let pdf = with_images(doc, &[ids[0], ids[1], stencil]);
    assert_eq!(messages(&pdf), [""; 0]);
    let doc = Document::open(&pdf).unwrap();
    for id in ids {
        let stream = stream(&doc, id);
        assert_eq!(stream.dict.get_name("ColorSpace").unwrap(), "DeviceGray");
        assert_eq!(stream.dict.get_integer("BitsPerComponent"), Some(1));
        assert_eq!(stream.dict.get_name("Filter").unwrap(), "CCITTFaxDecode");
        assert_eq!(doc.stream_data(&stream).unwrap(), image.data);
    }
    let params = stream(&doc, ids[1]).dict.get("DecodeParms").unwrap().as_dictionary().unwrap().clone();
    assert_eq!((params.get_integer("K"), params.get_integer("Rows")), (Some(4), Some(16)));
    assert!(!params.contains_key("BlackIs1"));
    let stencil = stream(&doc, stencil);
    assert_eq!(stencil.dict.get("ImageMask"), Some(&Object::Boolean(true)));
    assert!(!stencil.dict.contains_key("ColorSpace") && !stencil.dict.contains_key("Decode"));
}

#[test]
fn unusable_fax_data() {
    let image = picture();
    let data = encode_ccitt(&image.data, &CcittParams::group4(40, 16)).unwrap();
    assert!(ImageSource::fax(Vec::new(), CcittParams::group4(40, 0)).is_err());
    assert!(ImageSource::fax(data.clone(), CcittParams::group4(40, 17)).is_err());
    assert!(ImageSource::fax(data, CcittParams::group4(13, 16)).is_err());
    let gray = Image::new(2, 1, ColorSpace::Gray, 8, vec![0, 255]).unwrap();
    assert!(ImageSource::to_fax(&gray).is_err());
    assert!(ImageSource::to_fax(&Image { icc_profile: Some(vec![0]), ..picture() }).is_err());
    let mut doc = DocumentBuilder::new();
    assert!(doc.add_stencil_image(&ImageSource::Raw(gray), false).is_err());
}

#[test]
fn jbig2_pages_share_their_globals() {
    let mut doc = DocumentBuilder::new();
    let ids = [1, 2].map(|page| doc.add_image(&jbig2_page(page)).unwrap());
    let colors = color::ColorSpace::Indexed {
        base: Box::new(color::ColorSpace::DeviceRgb),
        lookup: vec![0, 0, 120, 255, 255, 220],
    };
    let blue = doc.add_image_in(&jbig2_page(1), &colors).unwrap();
    let stencil = doc.add_stencil_image(&jbig2_page(2), false).unwrap();
    let detected = ImageSource::from_bytes(&fixture("jbig2/pages.jb2")).unwrap();
    assert_eq!(detected, jbig2_page(1));
    let negative = ImageOptions { decode: Some(vec![1.0, 0.0]), ..ImageOptions::default() };
    let negative = doc.add_image_with(&detected, &negative).unwrap();
    let pdf = with_images(doc, &[ids[0], ids[1], blue, stencil, negative]);
    assert_eq!(messages(&pdf), [""; 0]);

    let doc = Document::open(&pdf).unwrap();
    let mut globals = Vec::new();
    for (id, page) in [(ids[0], 0), (ids[1], 1), (blue, 0), (stencil, 1), (negative, 0)] {
        let stream = stream(&doc, id);
        assert_eq!(stream.dict.get_name("Filter").unwrap(), "JBIG2Decode");
        assert_eq!(doc.stream_data(&stream).unwrap(), jbig2_pixels(page));
        let params = stream.dict.get("DecodeParms").unwrap().as_dictionary().unwrap();
        globals.push(params.get_reference("JBIG2Globals").unwrap());
        // Alone, the stream lacks them.
        assert!(telchar_document::decode::decode_stream(&stream).is_err());
    }
    globals.dedup();
    assert_eq!(globals.len(), 1);
}

#[test]
fn inline_images() {
    let group4 = ImageSource::to_fax(&picture()).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
    page.content().draw_inline_image(&InlineImage::new(&group4).unwrap(), 0.0, 0.0, 40.0, 16.0);
    let mut doc = DocumentBuilder::new();
    doc.set_compress(false);
    doc.add_page(page).unwrap();
    let pdf = doc.finish().unwrap();
    assert_eq!(messages(&pdf), [""; 0]);
    let doc = Document::open(&pdf).unwrap();
    let page = doc.pages().unwrap().remove(0);
    let content = doc.page_content(&page).unwrap();
    assert!(content.windows(6).any(|w| w == b"/F /CC"));
    let image = telchar_document::parse_content(&content).unwrap().iter().find_map(|op| op.inline_image()).unwrap();
    assert_eq!(doc.stream_data(&image).unwrap(), picture().data);
    assert!(InlineImage::new(&jbig2_page(1)).is_err());
}

/// A file with one image that is written by hand.
fn file_with(dict: Dictionary, data: Vec<u8>, globals: Option<Vec<u8>>) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    let globals = globals.map(|data| doc.add_object(Stream::new(Dictionary::new(), data)));
    let mut dict = dict.with("Type", Object::name("XObject")).with("Subtype", Object::name("Image"));
    if let Some(id) = globals {
        dict.set("DecodeParms", Dictionary::new().with("JBIG2Globals", id));
    }
    let image = doc.add_object(Stream::new(dict, data));
    with_images(doc, &[image])
}

#[test]
fn checks_of_existing_files() {
    let ImageSource::Fax { data, params } = ImageSource::to_fax(&picture()).unwrap() else { panic!() };
    let dict = |width: i64, bits: i64, space: &'static str| {
        Dictionary::new()
            .with("Width", width)
            .with("Height", 16)
            .with("BitsPerComponent", bits)
            .with("ColorSpace", Object::name(space))
    };
    let fax =
        |dict: Dictionary| dict.with("Filter", Object::name("CCITTFaxDecode")).with("DecodeParms", params.to_dict());
    assert_eq!(messages(&file_with(fax(dict(40, 1, "DeviceGray")), data.clone(), None)), [""; 0]);
    let found = messages(&file_with(fax(dict(41, 8, "DeviceRGB")), data.clone(), None));
    for part in ["BitsPerComponent shall be 1", "one component", "40 x 16"] {
        assert!(found.iter().any(|m| m.contains(part)), "{part}: {found:?}");
    }
    let found = messages(&file_with(fax(dict(40, 1, "DeviceGray")), data[..10].to_vec(), None));
    assert_eq!(found.len(), 1, "{found:?}");

    let file = fixture("jbig2/pages.jb2");
    let image = Jbig2Image::from_file(&file, 2).unwrap();
    let dict = || {
        Dictionary::new()
            .with("Width", 360)
            .with("Height", 80)
            .with("BitsPerComponent", 1)
            .with("ColorSpace", Object::name("DeviceGray"))
            .with("Filter", Object::name("JBIG2Decode"))
    };
    assert_eq!(messages(&file_with(dict(), image.data.clone(), image.globals.clone())), [""; 0]);
    for (data, globals, expected) in [
        // A whole file, missing symbols, and the end of the page.
        (file.clone(), None, ""),
        (image.data.clone(), None, "symbol"),
        ([&image.data[..], &[0, 0, 0, 9, 49, 0, 1, 0, 0, 0, 0]].concat(), image.globals.clone(), "end of a page"),
    ] {
        let found = messages(&file_with(dict(), data, globals));
        assert!(found.len() == 1 && found[0].contains(expected), "{expected}: {found:?}");
    }
}

/// The part of a scan under a mark is destroyed, the rest stays.
#[test]
fn redaction() {
    let mut doc = DocumentBuilder::new();
    let fax = doc.add_image(&ImageSource::to_fax(&picture()).unwrap()).unwrap();
    let scan = doc.add_image(&jbig2_page(1)).unwrap();
    let stencil = doc.add_stencil_image(&jbig2_page(2), false).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(360.0, 360.0));
    page.draw_image(fax, 0.0, 0.0, 40.0, 16.0);
    page.draw_image(scan, 0.0, 100.0, 360.0, 80.0);
    page.draw_image(stencil, 0.0, 200.0, 360.0, 80.0);
    // The left 16 columns of all images.
    page.add_annotation(&mut doc, Annotation::redaction([Rect::new(0.0, 0.0, 16.0, 360.0)])).unwrap();
    doc.add_page(page).unwrap();
    let pdf = doc.finish().unwrap();
    let result = Document::open(&pdf).unwrap().apply_redactions(&RedactionOptions::new()).unwrap();
    assert_eq!(result.report.pages[0].images_changed, 3);

    let doc = Document::open(&result.pdf).unwrap();
    assert_eq!(doc.check(), vec![]);
    let mut seen = 0;
    for id in doc.file().object_ids().collect::<Vec<_>>() {
        let Some(IndirectBody::Stream(stream)) = doc.file().get(id).unwrap() else { continue };
        assert!(!stream.dict.get_name("Filter").is_some_and(|n| *n == "JBIG2Decode" || *n == "CCITTFaxDecode"));
        let (width, before) = match (stream.dict.get_integer("Width"), stream.dict.contains_key("ImageMask")) {
            (Some(40), false) => (40, picture().data),
            (Some(360), false) => (360, jbig2_pixels(0)),
            (Some(360), true) if stream.dict.get_integer("Height") == Some(80) => (360, jbig2_pixels(1)),
            _ => continue,
        };
        let data = doc.stream_data(&stream).unwrap();
        let is_mask_of_image = data != before && data.iter().all(|b| *b == 0 || *b == 0xFF);
        if is_mask_of_image {
            continue;
        }
        seen += 1;
        for (old, new) in before.chunks(width / 8).zip(data.chunks(width / 8)) {
            assert_eq!(new[..2], [0xFF, 0xFF]);
            assert_eq!(new[2..], old[2..]);
        }
    }
    assert_eq!(seen, 3);
}

#[test]
fn small_images_need_little_memory() {
    // A page of 360 x 0x496D61 pixels in an image of 360 x 80.
    let mut page = vec![0, 0, 0, 0, 0x30, 0, 1, 0, 0, 0, 19];
    page.extend([0, 0, 1, 0x68, 0, 0x49, 0x6D, 0x61]);
    page.extend([0; 11]);
    let dict = Dictionary::new().with("Width", 360).with("Height", 80).with("BitsPerComponent", 1);
    let dict = dict.with("ColorSpace", Object::name("DeviceGray")).with("Filter", Object::name("JBIG2Decode"));
    let found = messages(&file_with(dict, page, None));
    assert!(found.iter().any(|m| m.contains("more memory than the limit")), "{found:?}");
}
