#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Image XObjects (ISO 32000-2 8.9.5, 8.9.6, 8.6.6.3, 11.6.5.2, 7.4.8).

use telchar_document::{
    AlternateImage, AttachedFile, Document, DocumentBuilder, FormBuilder, IccProfile, ImageOptions, ImageSource,
    InlineImage, Layer, Operation, PageBuilder, Rect, RenderingIntent, StencilMask, TiffFile, TilingPattern, ToneCurve,
};
use telchar_file::IncrementalUpdate;
use telchar_filters::{DecodeLimits, decode_stream};
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Stream};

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
    assert!(ImageSource::from_bytes(b"GIF89a").is_err() && ImageSource::from_bytes(b"GIF88a").is_err());
}

#[test]
fn progressive_and_plain_rgb_jpeg() {
    for (name, transform) in [("progressive.jpg", None), ("plain_rgb.jpg", Some(0))] {
        let data = fixture(name);
        let (bytes, id) = embed(&ImageSource::from_bytes(&data).unwrap(), true);
        let d = Document::open(&bytes).unwrap();
        assert_eq!(d.check(), vec![]);
        let s = stream(&d, id);
        assert_eq!(s.data, data);
        // Table 13: the default for three components is YCbCr.
        let parameters = s.dict.get_dictionary("DecodeParms");
        assert_eq!(parameters.and_then(|p| p.get_integer("ColorTransform")), transform, "{name}");
    }
}

#[test]
fn embedded_profiles() {
    let mut doc = DocumentBuilder::new();
    let ids = ["rgb_icc.png", "icc.jpg", "palette_icc.png"]
        .map(|name| doc.add_image(&ImageSource::from_bytes(&fixture(name)).unwrap()).unwrap());
    let plain = ImageSource::from_bytes(&fixture("icc.jpg")).unwrap().without_icc_profile();
    assert!(plain.icc_profile().is_none());
    let plain = doc.add_image(&plain).unwrap();
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let space = |id| stream(&d, id).dict.get("ColorSpace").unwrap().clone();
    // All share one colour space and one profile.
    assert_eq!(space(ids[0]), space(ids[1]));
    let icc = d.file().resolve(&space(ids[0])).unwrap();
    let icc = icc.as_array().unwrap();
    assert_eq!(icc[0], Object::name("ICCBased"));
    let profile = stream(&d, icc[1].as_reference().unwrap());
    assert_eq!(profile.dict.get_integer("N"), Some(3));
    let data = decode_stream(&profile, &DecodeLimits::default()).unwrap();
    assert_eq!(Some(&data[..]), ImageSource::from_bytes(&fixture("icc.jpg")).unwrap().icc_profile());
    let indexed = d.file().resolve(&space(ids[2])).unwrap();
    assert_eq!(indexed.as_array().unwrap()[..2], [Object::name("Indexed"), space(ids[0])]);
    assert_eq!(space(plain), Object::name("DeviceRGB"));
}

#[test]
fn unusable_profiles() {
    let image = |color: ColorSpace, profile: &[u8]| {
        let data = vec![0; color.components()];
        let image = Image::new(1, 1, color, 8, data).unwrap();
        ImageSource::Raw(Image { icc_profile: Some(profile.to_vec()), ..image })
    };
    let gray = IccProfile::gray("Gray", ToneCurve::Gamma(2.2)).unwrap();
    let mut doc = DocumentBuilder::new();
    assert!(doc.add_image(&image(ColorSpace::Gray, gray.data())).is_ok());
    for wrong in [
        image(ColorSpace::Rgb, gray.data()),
        image(ColorSpace::Cmyk, gray.data()),
        image(ColorSpace::Gray, &gray.data()[..200]),
        image(ColorSpace::Gray, b""),
    ] {
        let error = doc.add_image(&wrong).unwrap_err().to_string();
        assert!(error.contains("without_icc_profile"), "{error}");
        // The caller's choice replaces the profile, so it does not matter.
        doc.add_image(&wrong.without_icc_profile()).unwrap();
    }
}

fn mask() -> StencilMask {
    StencilMask::from_alpha(3, 2, &[255, 0, 255, 0, 255, 0], 128).unwrap()
}

#[test]
fn stencil_and_explicit_masks() {
    for compress in [true, false] {
        let mut doc = DocumentBuilder::new();
        doc.set_compress(compress);
        let ones = doc.add_stencil_mask(&mask()).unwrap();
        let zeros = doc.add_stencil_mask(&StencilMask { painted: false, ..mask() }).unwrap();
        let photo = ImageSource::from_bytes(&fixture("icc.jpg")).unwrap();
        let masked = doc.add_masked_image(&photo, None, ones).unwrap();
        let in_space = doc.add_masked_image(&photo, Some(&telchar_document::ColorSpace::DeviceRgb), zeros).unwrap();

        // 8.9.6.3: only stencil masks, and no second kind of mask.
        assert!(doc.add_masked_image(&photo, None, masked).is_err());
        for name in ["rgba8.png", "rgb_trns.png"] {
            let transparent = ImageSource::from_bytes(&fixture(name)).unwrap();
            assert!(doc.add_masked_image(&transparent, None, ones).is_err());
        }
        assert!(doc.add_stencil_mask(&StencilMask { width: 9, ..mask() }).is_err());

        // 8.7.3.3: an uncoloured pattern may only paint stencil masks.
        for (image, allowed) in [(ones, true), (masked, false)] {
            let mut pattern = TilingPattern::uncolored(Rect::from_size(9.0, 9.0), 9.0, 9.0);
            let name = pattern.resources().add(telchar_document::ResourceKind::XObject, image);
            pattern.content().draw_image(&name, 0.0, 0.0, 9.0, 9.0);
            assert_eq!(doc.add_tiling_pattern(pattern).is_ok(), allowed);
        }

        let mut page = PageBuilder::new(Rect::a5());
        page.content().fill_rgb(1.0, 0.0, 0.0);
        page.draw_image(ones, 0.0, 0.0, 30.0, 20.0).draw_image(masked, 50.0, 0.0, 30.0, 20.0);
        doc.add_page(page).unwrap();
        let bytes = doc.finish().unwrap();
        let d = Document::open(&bytes).unwrap();
        assert_eq!(d.check(), vec![]);
        let s = stream(&d, ones);
        assert_eq!(s.dict.get("ImageMask"), Some(&Object::Boolean(true)));
        assert!(!s.dict.contains_key("ColorSpace"));
        assert_eq!(s.dict.get_array("Decode").unwrap(), [1.into(), 0.into()]);
        assert_eq!(decode_stream(&s, &DecodeLimits::default()).unwrap(), [0b1010_0000, 0b0100_0000]);
        assert!(!stream(&d, zeros).dict.contains_key("Decode"), "the default paints zeros");
        assert_eq!(stream(&d, masked).dict.get_reference("Mask"), Some(ones));
        assert_eq!(stream(&d, in_space).dict.get_name("ColorSpace").unwrap(), "DeviceRGB");
    }
}

#[test]
fn diagnostics_of_images() {
    let mut doc = DocumentBuilder::new();
    let stencil = doc.add_stencil_mask(&mask()).unwrap();
    let gray = doc.add_image(&ImageSource::from_bytes(&fixture("gray8.png")).unwrap()).unwrap();
    let alpha = doc.add_image(&ImageSource::from_bytes(&fixture("rgba8.png")).unwrap()).unwrap();
    let jpeg = doc.add_image(&ImageSource::from_bytes(&fixture("rgb.jpg")).unwrap()).unwrap();
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);

    let array = |values: &[i64]| Object::Array(values.iter().map(|&v| v.into()).collect());
    let soft = stream(&d, alpha).dict.get_reference("SMask").unwrap();
    let page = d.pages().unwrap()[0].id;
    let alternates = |items: &[(ObjectId, bool)]| {
        let item = |(id, print): &(ObjectId, bool)| {
            Object::from(Dictionary::new().with("Image", *id).with("DefaultForPrinting", *print))
        };
        Object::Array(items.iter().map(item).collect())
    };
    for (id, key, value, clauses) in [
        (stencil, "ColorSpace", Object::name("DeviceGray"), &["8.9.6.2"][..]),
        (stencil, "Mask", array(&[0, 0]), &["8.9.6.2"]),
        (stencil, "BitsPerComponent", 8.into(), &["8.9.6.2"]),
        (stencil, "Decode", array(&[0, 2]), &["8.9.6.2"]),
        (stencil, "Decode", Object::name("X"), &["8.9.6.2"]),
        (gray, "Width", 0.into(), &["8.9.5.1"]),
        (gray, "Height", Object::Null, &["8.9.5.1"]),
        (gray, "ColorSpace", Object::Null, &["8.9.5.1"]),
        (gray, "BitsPerComponent", 3.into(), &["8.9.5.1"]),
        (gray, "Decode", array(&[0, 1, 0]), &["8.9.5.2"]),
        (gray, "Decode", array(&[1, 0]), &[]),
        (gray, "Mask", array(&[0, 256]), &["8.9.6.4"]),
        (gray, "Mask", array(&[0, 1, 2, 3]), &["8.9.6.4"]),
        (gray, "Mask", array(&[3, 9]), &[]),
        (gray, "Mask", gray.into(), &["8.9.6.3"]),
        (gray, "Mask", stencil.into(), &[]),
        (gray, "SMask", d.catalog().get("Pages").unwrap().clone(), &["11.6.5.2"]),
        (soft, "ColorSpace", Object::name("DeviceRGB"), &["11.6.5.2"]),
        (soft, "Mask", stencil.into(), &["11.6.5.2"]),
        (soft, "ImageMask", true.into(), &["8.9.6.2", "8.9.6.2", "11.6.5.2"]),
        (soft, "Matte", array(&[0, 0, 0]), &[]),
        (soft, "Matte", array(&[0]), &["11.6.5.2"]),
        (soft, "Matte", Object::name("X"), &["11.6.5.2"]),
        (gray, "Interpolate", true.into(), &[]),
        (gray, "Interpolate", 1.into(), &["8.9.5.1"]),
        (gray, "Intent", 1.into(), &["8.9.5.1"]),
        (gray, "DL", array(&[]), &["7.3.8.2"]),
        (gray, "DL", (-1).into(), &["7.3.8.2"]),
        (gray, "Alternates", 1.into(), &["8.9.5.4"]),
        (gray, "Alternates", array(&[1]), &["8.9.5.4"]),
        (gray, "Alternates", alternates(&[(jpeg, true), (stencil, false)]), &[]),
        (gray, "Alternates", alternates(&[(jpeg, true), (stencil, true)]), &["8.9.5.4"]),
        (gray, "Alternates", alternates(&[(page, false)]), &["8.9.5.4"]),
        (gray, "Alternates", alternates(&[(gray, false)]), &["8.9.5.4"]),
        (jpeg, "Width", 41.into(), &["8.9.5.1"]),
        (jpeg, "ColorSpace", Object::name("DeviceGray"), &["8.9.5.1"]),
        (jpeg, "BitsPerComponent", 4.into(), &["8.9.5.1"]),
    ] {
        let mut update = IncrementalUpdate::new(d.file());
        let mut changed = stream(&d, id);
        changed.dict.set(key, value.clone());
        update.set(id, changed).unwrap();
        let bytes = update.write().unwrap();
        let found: Vec<_> = Document::open(&bytes).unwrap().check().into_iter().map(|d| d.clause).collect();
        assert_eq!(found, clauses, "{key} {value:?}");
    }
}

fn png(name: &str) -> ImageSource {
    ImageSource::from_bytes(&fixture(name)).unwrap()
}

#[test]
fn inline_images_round_trip() {
    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::a5());
    let srgb = doc.add_color_space(&telchar_document::ColorSpace::srgb().unwrap()).unwrap();
    let srgb = page.resources().add_color_space(&srgb);
    let plain = ["gray1.png", "gray16.png", "rgb8.png", "palette2.png", "rgb.jpg", "cmyk.jpg", "plain_rgb.jpg"];
    let mut sources: Vec<ImageSource> = plain.map(png).to_vec();
    let mut images: Vec<InlineImage> = sources.iter().map(|s| InlineImage::new(s).unwrap()).collect();
    images.push(InlineImage::in_space(&sources[2], &srgb).unwrap());
    sources.push(sources[2].clone());
    // Large enough for Flate to pay off.
    let even = ImageSource::Raw(Image::new(60, 60, ColorSpace::Gray, 8, vec![7; 3600]).unwrap());
    images.push(InlineImage::new(&even).unwrap());
    sources.push(even);
    for image in &images {
        page.content().draw_inline_image(image, 10.0, 10.0, 50.0, 50.0);
    }
    page.content().fill_rgb(1.0, 0.0, 0.0).draw_inline_image(
        &InlineImage::stencil(&mask()).unwrap(),
        0.0,
        0.0,
        9.0,
        9.0,
    );
    // Forms and patterns have content streams as well.
    let mut form = FormBuilder::new(Rect::from_size(9.0, 9.0));
    form.content().draw_inline_image(&images[0], 0.0, 0.0, 9.0, 9.0);
    let form = doc.add_form(form).unwrap();
    let form = page.add_xobject(form);
    page.content().draw_xobject(&form);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();

    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let content = d.page_content(&d.pages().unwrap()[0]).unwrap();
    let operations = telchar_document::parse_content(&content).unwrap();
    let found: Vec<Stream> = operations.iter().filter_map(Operation::inline_image).collect();
    assert_eq!(found.len(), images.len() + 1);
    for (image, source) in found.iter().zip(&sources) {
        assert_eq!(image.dict.get_integer("Length"), Some(image.data.len() as i64));
        match source {
            ImageSource::Raw(raw) => {
                assert_eq!(decode_stream(image, &DecodeLimits::default()).unwrap(), raw.data);
                assert_eq!(image.dict.get_integer("Width"), Some(i64::from(raw.width)));
            }
            ImageSource::Jpeg { data, .. } => assert_eq!(&image.data, data),
            ImageSource::Fax { data, .. } => assert_eq!(&image.data, data),
            ImageSource::Jbig2(jbig2) => assert_eq!(image.data, jbig2.data),
            _ => panic!("no inline image"),
        }
    }
    assert!(found[8].dict.contains_key("DecodeParms") && found[8].data.len() < 200);
    assert_eq!(found[7].dict.get_name("ColorSpace"), Some(srgb.name()));
    let stencil = found.last().unwrap();
    assert_eq!(stencil.dict.get("ImageMask"), Some(&Object::Boolean(true)));
    assert_eq!(stencil.data, mask().data);
}

#[test]
fn what_inline_images_cannot_do() {
    for name in ["rgba8.png", "rgb_trns.png", "rgb_icc.png", "icc.jpg"] {
        assert!(InlineImage::new(&png(name)).is_err(), "{name}");
    }
    assert!(InlineImage::new(&png("rgb_icc.png").without_icc_profile()).is_ok());
    let mut state = 1u32;
    let mut noise = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state >> 8) as u8
    };
    let noise: Vec<u8> = (0..5000).map(|_| noise()).collect();
    let large = ImageSource::Raw(Image::new(100, 50, ColorSpace::Gray, 8, noise).unwrap());
    assert!(InlineImage::new(&large).unwrap_err().to_string().contains("4096"));

    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::a5());
    let srgb = doc.add_color_space(&telchar_document::ColorSpace::srgb().unwrap()).unwrap();
    let srgb = page.resources().add_color_space(&srgb);
    assert!(InlineImage::in_space(&png("rgb_icc.png"), &srgb).is_ok(), "the space replaces the profile");
    assert!(InlineImage::in_space(&png("gray8.png"), &srgb).is_err());
    assert!(InlineImage::in_space(&png("palette2.png"), &srgb).is_err());

    let gray = InlineImage::new(&png("gray1.png")).unwrap();
    let stencil = InlineImage::stencil(&mask()).unwrap();
    for (image, allowed) in [(&stencil, true), (&gray, false)] {
        let mut pattern = TilingPattern::uncolored(Rect::from_size(9.0, 9.0), 9.0, 9.0);
        pattern.content().draw_inline_image(image, 0.0, 0.0, 9.0, 9.0);
        assert_eq!(doc.add_tiling_pattern(pattern).is_ok(), allowed);
    }
    let mut content = telchar_document::ContentBuilder::new();
    content.begin_text().inline_image(&gray).end_text();
    assert!(content.finish().is_err(), "not in text objects");
    let mut content = telchar_document::ContentBuilder::new();
    content.move_to(0.0, 0.0).inline_image(&gray);
    assert!(content.finish().is_err(), "not in paths");
}

#[test]
fn diagnostics_of_inline_images() {
    let clauses = |content: &[u8], version| {
        let mut doc = DocumentBuilder::with_version(version);
        let content = doc.add_stream(Dictionary::new(), content);
        doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
        let bytes = doc.finish().unwrap();
        let d = Document::open(&bytes).unwrap();
        let page = d.pages().unwrap().remove(0);
        let mut update = IncrementalUpdate::new(d.file());
        update.set(page.id, page.dict.clone().with("Contents", content)).unwrap();
        let bytes = update.write().unwrap();
        Document::open(&bytes).unwrap().check().into_iter().map(|d| d.clause).collect::<Vec<_>>()
    };
    let (new, old) = (telchar_file::Version::PDF_2_0, telchar_file::Version { major: 1, minor: 7 });
    for (content, expected) in [
        (&b"BI /W 2 /H 1 /BPC 8 /CS /G /L 2 ID ab\nEI"[..], &[][..]),
        (b"BI /W 2 /H 1 /BPC 8 /CS /G ID ab\nEI", &["8.9.7"]),
        (b"BI /W 2 /H 1 /BPC 8 /CS /G /L 5 ID ab\nEI", &["8.9.7"]),
        (b"BI /W 3 /H 1 /BPC 8 /CS /G /L 2 ID ab\nEI", &["8.9.7"]),
        (b"BI /W 2 /H 1 /BPC 8 /CS /None /L 2 ID ab\nEI", &["8.9.7"]),
        (b"BI /W 2 /H 1 /BPC 8 /CS [/Indexed /Lab 1 <00>] /L 2 ID ab\nEI", &["8.9.7"]),
        (b"BI /W 2 /H 1 /BPC 8 /CS /G /F /JPX /L 2 ID ab\nEI", &["8.9.7"]),
        (b"BI /W 2 /H 1 /BPC 8 /CS /G /F /JPXDecode /L 2 ID ab\nEI", &["8.9.7", "7.4.9"]),
        (b"BI /H 1 /BPC 8 /CS /G /L 2 ID ab\nEI", &["8.9.5.1"]),
        (b"BI /W 2 /H 1 /IM true /D [2 0] /L 1 ID a\nEI", &["8.9.6.2"]),
        (b"BI /W 2 /H 1 /BPC 8 /CS /G /L 2 ID ab", &["7.8.2"]),
    ] {
        assert_eq!(clauses(content, new), expected, "{}", String::from_utf8_lossy(content));
    }
    assert!(clauses(b"BI /W 2 /H 1 /BPC 8 /CS /G ID ab\nEI", old).is_empty(), "Length came with PDF 2.0");
    let long = [&b"BI /W 4097 /H 1 /BPC 8 /CS /G /L 4097 ID "[..], &[7; 4097], b"\nEI"].concat();
    assert_eq!(clauses(&long, new), ["8.9.7"]);
}

/// Patterns and Type 3 glyphs are content streams as well.
#[test]
fn inline_images_outside_of_pages() {
    let wrong = b"BI /W 2 /H 1 /BPC 8 /CS /None /L 5 ID ab\nEI";
    let mut doc = DocumentBuilder::new();
    let resources = Dictionary::new();
    let pattern = Dictionary::new()
        .with("Type", Object::name("Pattern"))
        .with("PatternType", 1)
        .with("PaintType", 1)
        .with("TilingType", 1)
        .with("BBox", Object::Array(vec![0.into(), 0.into(), 1.into(), 1.into()]))
        .with("XStep", 1)
        .with("YStep", 1)
        .with("Resources", resources.clone());
    doc.add_stream(pattern, wrong);
    let glyph = doc.add_stream(Dictionary::new(), &[&b"1 0 d0 "[..], wrong].concat());
    let numbers = |v: &[i64]| Object::Array(v.iter().map(|&v| v.into()).collect());
    let font = Dictionary::new()
        .with("Type", Object::name("Font"))
        .with("Subtype", Object::name("Type3"))
        .with("FontMatrix", numbers(&[1, 0, 0, 1, 0, 0]))
        .with("FontBBox", numbers(&[0, 0, 1, 1]))
        .with("FirstChar", 65)
        .with("LastChar", 65)
        .with("Widths", numbers(&[1]))
        .with("Encoding", Dictionary::new().with("Differences", Object::Array(vec![65.into(), Object::name("A")])))
        .with("CharProcs", Dictionary::new().with("A", glyph));
    doc.add_object(font.clone().with("Resources", resources));
    doc.add_object(font);
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    let bytes = doc.finish().unwrap();
    let found = Document::open(&bytes).unwrap().check();
    let count = |start: &str, message: &str| {
        found.iter().filter(|d| d.message.starts_with(start) && d.message.contains(message)).count()
    };
    assert_eq!((count("pattern", "Length is 5"), count("pattern", "None")), (1, 1), "{found:?}");
    // Without resources of its own, the font uses those of the page.
    assert_eq!((count("Type 3", "Length is 5"), count("Type 3", "None")), (2, 1), "{found:?}");
    assert_eq!(found.len(), 5);
}

fn gray(width: u32, height: u32, data: &[u8]) -> Image {
    Image::new(width, height, ColorSpace::Gray, 8, data.to_vec()).unwrap()
}

/// Embeds an image with options and returns the document and the image.
fn with_options(image: &ImageSource, options: &ImageOptions) -> telchar_syntax::Result<(Vec<u8>, ObjectId)> {
    let mut doc = DocumentBuilder::new();
    let id = doc.add_image_with(image, options)?;
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    Ok((doc.finish().unwrap(), id))
}

#[test]
fn options_of_images() {
    let cmyk = ImageSource::from_bytes(&fixture("cmyk.jpg")).unwrap();
    let options = ImageOptions {
        decode: Some([0.0, 1.0].repeat(4)),
        interpolate: true,
        intent: Some(RenderingIntent::Saturation),
        soft_mask: Some(gray(2, 1, &[0, 255])),
        ..ImageOptions::default()
    };
    let (bytes, id) = with_options(&cmyk, &options).unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let dict = stream(&d, id).dict;
    assert_eq!(dict.get_array("Decode").unwrap()[..2], [0.into(), 1.into()], "replaces the one of Adobe");
    assert_eq!(dict.get("Interpolate"), Some(&Object::Boolean(true)));
    assert_eq!(dict.get_name("Intent").unwrap(), "Saturation");
    let mask = stream(&d, dict.get_reference("SMask").unwrap());
    assert_eq!((mask.dict.get_integer("Width"), mask.dict.get("Interpolate")), (Some(2), Some(&Object::Boolean(true))));

    // The length of the decoded data is stated (Table 5).
    let (bytes, id) = embed(&png("rgb8.png"), true);
    let found = stream(&Document::open(&bytes).unwrap(), id);
    let data = decode_stream(&found, &DecodeLimits::default()).unwrap();
    assert_eq!(found.dict.get_integer("DL"), Some(data.len() as i64));

    let image = png("rgb8.png");
    let transparent = png("rgba8.png");
    let palette = png("palette2.png");
    let default = ImageOptions::default;
    assert!(with_options(&palette, &ImageOptions { decode: Some(vec![3.0, 0.0]), ..default() }).is_ok());
    for (image, options, message) in [
        (&image, ImageOptions { decode: Some(vec![0.0, 1.0]), ..default() }, "Decode needs 6"),
        (&image, ImageOptions { decode: Some(vec![f64::NAN; 6]), ..default() }, "Decode needs 6"),
        (&palette, ImageOptions { decode: Some(vec![0.0; 6]), ..default() }, "Decode needs 2"),
        (&transparent, ImageOptions { soft_mask: Some(gray(1, 1, &[0])), ..default() }, "another mask"),
        (
            &image,
            ImageOptions { soft_mask: Some(gray(1, 1, &[0]).with_alpha8(vec![0]).unwrap()), ..default() },
            "gray image without transparency",
        ),
        (&image, ImageOptions { matte: Some(vec![0.0; 3]), ..default() }, "needs a soft mask"),
        (&transparent, ImageOptions { matte: Some(vec![0.0; 1]), ..default() }, "Table 144"),
        (&transparent, ImageOptions { matte: Some(vec![0.0, 0.0, 1.5]), ..default() }, "Table 144"),
        (&transparent, ImageOptions { matte: Some(vec![0.0; 3]), ..default() }, "not mixed"),
        (
            &image,
            ImageOptions { matte: Some(vec![0.0; 3]), soft_mask: Some(gray(1, 1, &[0])), ..default() },
            "the size of the image",
        ),
    ] {
        let error = with_options(image, &options).unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
    }
}

#[test]
fn matte_colors() {
    // Half transparent white and transparent black, mixed with gray 0.5.
    let data = [vec![191; 3], vec![128; 3]].concat();
    let image = Image::new(2, 1, ColorSpace::Rgb, 8, data).unwrap().with_alpha8(vec![128, 0]).unwrap();
    let options = |matte: f64| ImageOptions { matte: Some(vec![matte; 3]), ..ImageOptions::default() };
    let (bytes, id) = with_options(&ImageSource::Raw(image.clone()), &options(0.5)).unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let mask = stream(&d, stream(&d, id).dict.get_reference("SMask").unwrap());
    assert_eq!(mask.dict.get_array("Matte").unwrap(), [0.5.into(), 0.5.into(), 0.5.into()]);
    assert!(with_options(&ImageSource::Raw(image), &options(0.0)).is_err(), "0.5 is not black where alpha is 0");
    // For a palette, the colours of the palette count.
    assert!(with_options(&png("palette_trns.png"), &options(0.0)).is_ok());
}

#[test]
fn alternate_images() {
    let mut doc = DocumentBuilder::new();
    let layer = doc.add_layer(Layer::new("Screen")).unwrap();
    let fine = doc.add_image(&png("rgb16.png")).unwrap();
    let on_layer = AlternateImage { image: fine, for_printing: false, visibility: Some(layer.into()) };
    let versions = |alternates: Vec<AlternateImage>| ImageOptions { alternates, ..ImageOptions::default() };
    let options = versions(vec![AlternateImage::for_printing(fine), on_layer.clone()]);
    let id = doc.add_image_with(&png("rgb8.png"), &options).unwrap();
    let stencil = doc.add_stencil_mask_with(&mask(), true, std::slice::from_ref(&on_layer)).unwrap();

    let font = doc.add_stream(Dictionary::new(), b"");
    for (wrong, message) in [
        (vec![AlternateImage::for_printing(fine); 2], "at most one"),
        (vec![AlternateImage::for_printing(id)], "versions itself"),
        (vec![AlternateImage::for_printing(font)], "shall be an image"),
    ] {
        let error = doc.add_image_with(&png("rgb8.png"), &versions(wrong)).unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
    }
    let mut page = PageBuilder::new(Rect::a5());
    page.draw_image(id, 10.0, 10.0, 130.0, 90.0);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let dict = stream(&d, id).dict;
    let [Object::Dictionary(print), Object::Dictionary(other)] = dict.get_array("Alternates").unwrap() else {
        panic!()
    };
    assert_eq!(print.get("DefaultForPrinting"), Some(&Object::Boolean(true)));
    assert_eq!(other.get_reference("Image"), Some(fine));
    assert_eq!(other.get_reference("OC"), Some(layer.object()));
    let dict = stream(&d, stencil).dict;
    assert!(dict.contains_key("Alternates") && dict.contains_key("Interpolate"));
}

#[test]
fn colors_stated_by_png_files() {
    let space = |image: &ImageSource| {
        let (bytes, id) = embed(image, true);
        let d = Document::open(&bytes).unwrap();
        assert_eq!(d.check(), vec![]);
        let dict = stream(&d, id).dict;
        let space = d.file().resolve(dict.get("ColorSpace").unwrap()).unwrap();
        let profile = space.as_array().map(|items| {
            let profile = stream(&d, items[1].as_reference().unwrap());
            IccProfile::parse(decode_stream(&profile, &DecodeLimits::default()).unwrap()).unwrap()
        });
        (profile, dict.get_name("Intent").cloned())
    };
    let (srgb, intent) = space(&png("color_srgb.png"));
    assert!(srgb.is_some() && intent.is_some_and(|i| i == "Perceptual"));
    let (p3, intent) = space(&png("color_p3.png"));
    assert!(p3.is_some() && p3 != srgb && intent.is_none(), "cICP precedes sRGB");
    assert_eq!(space(&png("gray_linear.png")).0.unwrap().components(), 1);
    assert_eq!(space(&png("color_linear.png").without_icc_profile()), (None, None));
    // Code points without a profile are no reason to guess.
    let ImageSource::Raw(mut image) = png("rgb8.png") else { panic!() };
    image.color_chunks.code_points = Some([9, 16, 0, 1]);
    let hdr = ImageSource::Raw(image);
    let error = DocumentBuilder::new().add_image(&hdr).unwrap_err();
    assert!(matches!(error.kind, telchar_syntax::ErrorKind::Unsupported(_)) && error.message.contains("without_icc"));
    // Inline images need a resource for that.
    assert!(InlineImage::new(&png("color_srgb.png")).is_err());
    assert!(InlineImage::new(&png("color_srgb.png").without_icc_profile()).is_ok());
}

#[test]
fn options_of_inline_images() {
    let image = InlineImage::new(&png("gray2.png")).unwrap();
    let image = image.with_decode(&[1.0, 0.0]).unwrap().interpolated().with_intent(RenderingIntent::Perceptual);
    let mut page = PageBuilder::new(Rect::a5());
    page.content().draw_inline_image(&image, 0.0, 0.0, 13.0, 9.0);
    let mut doc = DocumentBuilder::new();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    let content = d.page_content(&d.pages().unwrap()[0]).unwrap();
    let operations = telchar_document::parse_content(&content).unwrap();
    let dict = operations.iter().find_map(Operation::inline_image).unwrap().dict;
    assert_eq!(dict.get_array("Decode").unwrap(), [1.into(), 0.into()]);
    assert_eq!(dict.get("Interpolate"), Some(&Object::Boolean(true)));
    assert_eq!(dict.get_name("Intent").unwrap(), "Perceptual");
    assert!(InlineImage::new(&png("gray2.png")).unwrap().with_decode(&[0.0; 6]).is_err());
    assert!(InlineImage::stencil(&mask()).unwrap().with_decode(&[1.0, 0.0]).is_err());
}

#[test]
fn data_in_other_files() {
    for (image, filter) in [(png("rgb8.png"), "FlateDecode"), (png("rgb.jpg"), "DCTDecode")] {
        let mut doc = DocumentBuilder::new();
        let id = doc.add_image(&image).unwrap();
        let file = doc.add_file(&AttachedFile::external("images/data.bin")).unwrap();
        let embedded = doc.add_file(&AttachedFile::embedded("a.bin", b"a".to_vec())).unwrap();
        assert!(doc.move_data_to_file(id, embedded).is_err(), "not an external file");
        let data = doc.move_data_to_file(id, file).unwrap();
        assert!(doc.move_data_to_file(id, file).is_err(), "only once");
        assert!(doc.move_data_to_file(file.object(), file).is_err(), "not a stream");
        let mut page = PageBuilder::new(Rect::a5());
        page.draw_image(id, 10.0, 10.0, 130.0, 90.0);
        doc.add_page(page).unwrap();
        let bytes = doc.finish().unwrap();
        let d = Document::open(&bytes).unwrap();
        assert_eq!(d.check(), vec![]);
        let image = stream(&d, id);
        assert!(image.data.is_empty() && !image.dict.contains_key("Filter"));
        assert_eq!(image.dict.get_name("FFilter").unwrap(), filter);
        // Never by itself.
        assert!(decode_stream(&image, &DecodeLimits::default()).is_err());
        let named = d.external_data(&image).unwrap().unwrap();
        assert_eq!((named.name.as_str(), named.is_url), ("images/data.bin", false));
        match filter {
            "DCTDecode" => assert_eq!(data, fixture("rgb.jpg")),
            _ => assert_eq!(d.decode_external(&image, &data).unwrap().len(), 13 * 9 * 3),
        }
        assert!(d.external_data(&Stream::new(Dictionary::new(), vec![])).unwrap().is_none());
        assert!(d.decode_external(&Stream::new(Dictionary::new(), vec![]), &data).is_err());
        // A wrong file specification is reported.
        let mut update = IncrementalUpdate::new(d.file());
        let mut changed = image.clone();
        changed.dict.set("F", 7);
        update.set(id, changed).unwrap();
        let bytes = update.write().unwrap();
        let found = Document::open(&bytes).unwrap().check();
        assert!(found.iter().any(|f| f.clause == "7.3.8.2"), "{found:?}");
    }
}

/// Damaged content never causes a panic, and takes no long time.
#[test]
fn damaged_inline_images() {
    let good = b"q BI /W 4 /H 2 /BPC 8 /CS [/I /RGB 1 <000000FFFFFF>] /F [/A85 /Fl] /L 12 ID 0123456789~>\nEI Q 0 g BI /IM true ID a EI b\nEI";
    let mut state = 1u64;
    let mut random = |n: usize| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((state >> 33) % n as u64) as usize
    };
    for _ in 0..20_000 {
        let mut data = good.to_vec();
        for _ in 0..1 + random(5) {
            let at = random(data.len());
            match random(3) {
                0 => data[at] = random(256) as u8,
                1 if data.len() > 1 => drop(data.remove(at)),
                _ => data.truncate(at.max(1)),
            }
        }
        let _ = telchar_document::parse_content(&data);
    }
    let many = [&b"BI /F /Fl ID "[..], &b" EI (".repeat(50_000)].concat();
    assert!(telchar_document::parse_content(&many).is_err());
}

#[test]
fn files_of_other_formats() {
    let source = |name: &str| ImageSource::from_bytes(&fixture(&format!("files/{name}"))).unwrap();
    // Nothing is lost, and what is compressed well stays so.
    for (name, filter) in [
        ("fax-huffman.tif", "CCITTFaxDecode"),
        ("fax-group4-strips.tif", "CCITTFaxDecode"),
        ("rgb-jpeg.tif", "DCTDecode"),
        ("rgb8-lzw.tif", "FlateDecode"),
        ("palette4.bmp", "FlateDecode"),
        ("animation.gif", "FlateDecode"),
    ] {
        let (bytes, id) = embed(&source(name), true);
        let d = Document::open(&bytes).unwrap();
        assert_eq!(d.check(), vec![], "{name}");
        assert_eq!(stream(&d, id).dict.get_name("Filter").unwrap(), filter, "{name}");
    }
    let (bytes, id) = embed(&source("interlaced-transparent.gif"), true);
    let d = Document::open(&bytes).unwrap();
    assert!(stream(&d, id).dict.contains_key("SMask"));
    assert!(ImageSource::from_bytes(b"II*\0\x08\0\0\0").is_err() && ImageSource::from_bytes(b"BM").is_err());

    let data = fixture("files/rgb-jpeg.tif");
    let file = TiffFile::parse(&data).unwrap();
    assert!(matches!(ImageSource::tiff_page(&file, 0).unwrap(), ImageSource::Jpeg { .. }));
    assert!(ImageSource::tiff_page(&file, 1).is_err());
}
