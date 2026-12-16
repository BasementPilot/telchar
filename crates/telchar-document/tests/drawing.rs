#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! What programs need to draw pages: fonts (ISO 32000-2 9) and images (8.9).

use telchar_document::{DocumentBuilder, DrawnFont, ImageSource, PageBuilder, Rect};
use telchar_syntax::{ErrorKind, IndirectBody, Object, Stream, parse_object};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn stream(dict: &str, data: &[u8]) -> Stream {
    let Object::Dictionary(dict) = parse_object(dict.as_bytes()).unwrap() else { panic!() };
    Stream::new(dict, data.to_vec())
}

#[test]
fn fonts_of_unwritten_pages() {
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(INTER).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(100.0, 100.0));
    page.draw_text(&mut doc, inter, 10.0, 10.0, 10.0, "A ").unwrap();
    let codes = doc.shape(inter, "A ").unwrap();
    let width = doc.measure(inter, "A", 1.0).unwrap();
    let unwritten = doc.unwritten_page(&page).unwrap();
    let pages = unwritten.pages().unwrap();
    assert_eq!(pages.len(), 1);
    let fonts = pages[0].resources.get("Font").unwrap().as_dictionary().unwrap();
    let (_, font) = fonts.iter().next().unwrap();
    let Object::Dictionary(font) = unwritten.file().resolve(font).unwrap() else { panic!() };
    let font = DrawnFont::read(&unwritten, &font).unwrap();
    assert_eq!(font.name(), "InterVariable");
    assert!(font.is_embedded() && !font.is_type3() && !font.is_vertical());
    // Two bytes for each glyph, as they are in the content.
    let string: Vec<u8> = codes.glyphs.iter().flat_map(|g| g.to_be_bytes()).collect();
    let glyph = font.next(&string).unwrap().unwrap();
    assert_eq!((glyph.length, glyph.text.as_deref(), glyph.origin), (2, Some("A"), (0.0, 0.0)));
    assert!((glyph.advance - width).abs() < 1e-3);
    let outlines = font.outlines(&[glyph.glyph.unwrap(), 60_000]);
    assert!(!outlines[0].as_ref().unwrap().segments.is_empty());
    assert!(outlines[1].is_none());
    assert_eq!(font.next(b"").unwrap(), None);
}

#[test]
fn images_are_decoded() {
    let mut doc = DocumentBuilder::new();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/images/rgba8.png");
    let id = doc.add_image(&ImageSource::from_bytes(&std::fs::read(path).unwrap()).unwrap()).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(10.0, 10.0));
    page.draw_image(id, 0.0, 0.0, 10.0, 10.0);
    let doc = doc.unwritten_page(&page).unwrap();
    let Some(IndirectBody::Stream(image)) = doc.file().get(id).unwrap() else { panic!() };
    let image = doc.decoded_image(&image).unwrap();
    let samples = (image.width * image.height) as usize;
    assert_eq!((image.components, image.bits, image.data.len()), (3, 8, samples * 3));
    let mask = image.mask.unwrap();
    assert!(mask.is_soft && mask.image.data.len() == samples && mask.matte.is_none());

    let key = "<</Width 2/Height 1/BitsPerComponent 8/ColorSpace/DeviceGray/Mask[0 300000]/Decode[1 0]>>";
    let image = doc.decoded_image(&stream(key, &[1, 2])).unwrap();
    assert_eq!((image.color_key, image.decode), (Some(vec![[0, 0xFFFF]]), Some(vec![[1.0, 0.0]])));
    let stencil = doc.decoded_image(&stream("<</Width 9/Height 1/ImageMask true>>", &[1, 2])).unwrap();
    assert_eq!((stencil.color_space, stencil.bits, stencil.components), (None, 1, 1));
}

#[test]
fn damaged_images() {
    let page = PageBuilder::new(Rect::from_size(10.0, 10.0));
    let doc = DocumentBuilder::new().unwritten_page(&page).unwrap();
    let huge = "<</Width 2000000000/Height 2000000000/BitsPerComponent 8/ColorSpace/DeviceRGB>>";
    assert_eq!(doc.decoded_image(&stream(huge, b"")).unwrap_err().kind, ErrorKind::LimitExceeded);
    for bad in ["<<>>", "<</Width -1/Height 1/ImageMask true>>", "<</Width 1/Height 1/BitsPerComponent 8>>"] {
        assert!(doc.decoded_image(&stream(bad, b"x")).is_err(), "{bad}");
    }
}
