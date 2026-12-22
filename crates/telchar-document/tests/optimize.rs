//! Smaller files (ADR 0043).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use telchar_document::{Document, Encryption, OptimizeOptions, Optimized};
use telchar_file::Random;
use telchar_filters::{JpegOptions, JpegSamples, decode_jpeg, encode_jpeg};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Stream};

type Part = (String, Vec<u8>);

/// A file with these objects, whose numbers start at 1. The first one is the
/// catalog. Those with data are streams.
fn pdf_with(version: &str, objects: &[Part]) -> Vec<u8> {
    let mut out = [format!("%PDF-{version}\n%").as_bytes(), &[200; 4], b"\n"].concat();
    let mut offsets = Vec::new();
    for (i, (entries, data)) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        if data.is_empty() {
            out.extend(entries.bytes());
        } else {
            out.extend(format!("<<{entries}/Length {}>>stream\n", data.len()).bytes());
            out.extend(data);
            out.extend(b"\nendstream");
        }
        out.extend(b"\nendobj\n");
    }
    let start = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    let size = objects.len() + 1;
    out.extend(format!("trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n").bytes());
    out
}

fn object(text: &str) -> Part {
    (text.to_owned(), Vec::new())
}

fn stream(entries: &str, data: impl Into<Vec<u8>>) -> Part {
    (entries.to_owned(), data.into())
}

/// A page of 72 by 72 points (object 3) with this content (object 4), these
/// entries and XObjects, and more objects from 5 on.
fn page(entries: &str, xobjects: &str, content: &str, more: Vec<Part>) -> Vec<u8> {
    let mut objects = vec![
        object("<</Type/Catalog/Pages 2 0 R>>"),
        object("<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 72 72]>>"),
        object(&format!("<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</XObject<<{xobjects}>>>>{entries}>>")),
        stream("", content),
    ];
    objects.extend(more);
    pdf_with("1.7", &objects)
}

/// A gradient with some texture.
fn samples(size: u32, components: usize) -> Vec<u8> {
    let pixels = (0..size).flat_map(|y| (0..size).map(move |x| (x, y)));
    let value = |(x, y): (u32, u32), c: usize| (x * 150 / size + y * 60 / size + c as u32 * 10 + (x ^ y) % 8) as u8;
    pixels.flat_map(|p| (0..components).map(move |c| value(p, c))).collect()
}

fn jpeg(size: u32, components: usize) -> Vec<u8> {
    let image = JpegSamples { width: size, height: size, components, samples: samples(size, components) };
    encode_jpeg(&image, &JpegOptions { quality: 95, ..JpegOptions::default() }).unwrap()
}

fn image(size: u32, space: &str, more: &str) -> String {
    format!("/Type/XObject/Subtype/Image/Width {size}/Height {size}/ColorSpace{space}/BitsPerComponent 8{more}")
}

fn optimize(bytes: &[u8], options: &OptimizeOptions) -> Optimized {
    let result = Document::open(bytes).unwrap().optimize(options).unwrap();
    let problems = Document::open(&result.pdf).unwrap().check();
    assert!(problems.is_empty(), "{problems:?}");
    result
}

fn at(dots: f64) -> OptimizeOptions {
    OptimizeOptions::new().max_resolution(dots)
}

fn streams(doc: &Document<'_>) -> Vec<(ObjectId, Stream)> {
    let body = |id| match doc.file().get(id).unwrap() {
        Some(IndirectBody::Stream(s)) if !s.dict.has_type("ObjStm") && !s.dict.has_type("XRef") => Some((id, s)),
        _ => None,
    };
    doc.file().object_ids().filter_map(body).collect()
}

fn images(bytes: &[u8]) -> Vec<Stream> {
    let doc = Document::open(bytes).unwrap();
    let is_image = |dict: &Dictionary| dict.get_name("Subtype").is_some_and(|s| *s == "Image");
    streams(&doc).into_iter().map(|(_, s)| s).filter(|s| is_image(&s.dict)).collect()
}

fn widths(bytes: &[u8]) -> Vec<i64> {
    let mut out: Vec<i64> = images(bytes).iter().map(|i| i.dict.get_integer("Width").unwrap()).collect();
    out.sort_unstable();
    out
}

#[test]
fn equal_objects_are_there_once() {
    // Two fonts that are equal as soon as their descriptors are.
    let program = samples(60, 1);
    let descriptor = |file: u32| {
        object(&format!(
            "<</Type/FontDescriptor/FontName/A/Flags 32/FontBBox[0 0 1 1]/ItalicAngle 0/Ascent 1/Descent 0\
             /CapHeight 1/StemV 1/FontFile3 {file} 0 R>>"
        ))
    };
    let more = vec![
        stream(&image(60, "/DeviceGray", ""), program.clone()),
        stream(&image(60, "/DeviceGray", ""), program.clone()),
        // The same entries, but other data.
        stream(&image(60, "/DeviceGray", ""), samples(60, 2)[..3600].to_vec()),
        stream("/Subtype/Type1C", program.clone()),
        stream("/Subtype/Type1C", program),
        descriptor(8),
        descriptor(9),
        object("[10 0 R 11 0 R]"),
    ];
    let content = "q 72 0 0 72 0 0 cm /A Do /B Do /C Do Q";
    let bytes = page(
        "/PieceInfo<</X<</LastModified(D:2026)/Private 12 0 R>>>>/LastModified(D:2026)",
        "/A 5 0 R/B 6 0 R/C 7 0 R",
        content,
        more,
    );
    let doc = Document::open(&bytes).unwrap();
    let result = doc.optimize(&OptimizeOptions::new()).unwrap();
    assert_eq!(result.merged, 3);
    assert!(!result.is_unchanged && result.compressed > 0);
    assert_eq!(images(&result.pdf).len(), 2);
    let new = Document::open(&result.pdf).unwrap();
    let pages = new.pages().unwrap();
    let names = pages[0].resources.get_dictionary("XObject").unwrap();
    assert!(names.get("A") == names.get("B") && names.get("A") != names.get("C"));
    assert_eq!(new.page_content(&pages[0]).unwrap(), content.as_bytes());

    // What only other programs use can go.
    let result = doc.optimize(&OptimizeOptions::new().discard_private_data()).unwrap();
    let new = Document::open(&result.pdf).unwrap();
    assert!(!new.pages().unwrap()[0].dict.contains_key("PieceInfo"));
    assert_eq!(streams(&new).len(), 3);
}

#[test]
fn things_of_their_own_are_not_merged() {
    // Equal annotations, and forms to which the structure refers.
    let note = "<</Type/Annot/Subtype/Link/Rect[0 0 9 9]/Border[0 0 0]>>";
    let form = || stream("/Type/XObject/Subtype/Form/BBox[0 0 9 9]/StructParent 1", "0 0 9 9 re f".repeat(20));
    let bytes = page(
        "/Annots[5 0 R 6 0 R]",
        "/A 7 0 R/B 8 0 R",
        "/A Do /B Do",
        vec![object(note), object(note), form(), form()],
    );
    let result = Document::open(&bytes).unwrap().optimize(&OptimizeOptions::new()).unwrap();
    assert_eq!(result.merged, 0);
    let new = Document::open(&result.pdf).unwrap();
    assert_eq!(new.annotations(&new.pages().unwrap()[0]).unwrap().len(), 2);
    assert_eq!(streams(&new).len(), 3);
}

#[test]
fn data_stay_the_same() {
    let hex = |data: &[u8]| data.iter().map(|b| format!("{b:02x}")).collect::<String>() + ">";
    let photo = jpeg(64, 3);
    // Black and white stripes, for which fax codes are the smallest.
    let lines: Vec<u8> =
        (0..200u32).flat_map(|y| (0..25).map(move |x| if (x + y / 40) % 2 == 0 { 0 } else { 255 })).collect();
    let stripes = "/Type/XObject/Subtype/Image/Width 200/Height 200/ColorSpace/DeviceGray/BitsPerComponent 1";
    let more = vec![
        stream(
            &image(64, "/DeviceRGB", "/Filter[/ASCIIHexDecode/DCTDecode]/DecodeParms[null<</ColorTransform 1>>]"),
            hex(&photo),
        ),
        stream(&image(64, "/DeviceGray", "/Filter/ASCIIHexDecode"), hex(&samples(64, 1))),
        stream(stripes, lines.clone()),
        // Not an image that can be read.
        stream(&image(64, "/DeviceGray", "/Filter/FlateDecode"), "damaged"),
    ];
    let bytes = page("", "/A 5 0 R/B 6 0 R/C 7 0 R/D 8 0 R", "/A Do /B Do /C Do", more);
    let result = Document::open(&bytes).unwrap().optimize(&OptimizeOptions::new()).unwrap();
    assert!(result.compressed >= 3);
    let doc = Document::open(&result.pdf).unwrap();
    let images = images(&result.pdf);
    let with = |filter: &str| images.iter().find(|i| i.dict.get_name("Filter").is_some_and(|f| *f == filter));
    let found = with("DCTDecode").unwrap();
    assert_eq!(found.data, photo);
    assert_eq!(found.dict.get_dictionary("DecodeParms").unwrap().get_integer("ColorTransform"), Some(1));
    let decoded: Vec<Vec<u8>> = images.iter().filter_map(|i| doc.stream_data(i).ok()).collect();
    assert!(decoded.contains(&samples(64, 1)) && decoded.contains(&lines));
    assert!(images.iter().any(|i| i.data == b"damaged"));
}

#[test]
fn photos_get_the_resolution_they_need() {
    // One inch wide: 400 pixels are 400 dpi.
    let photo = || stream(&image(400, "/DeviceRGB", "/Filter/DCTDecode"), jpeg(400, 3));
    let bytes = page("", "/A 5 0 R", "q 72 0 0 72 0 0 cm /A Do Q", vec![photo()]);
    let result = optimize(&bytes, &at(100.0));
    assert_eq!((result.reduced, result.not_reduced, widths(&result.pdf)), (1, 0, vec![100]));
    assert!(result.pdf.len() * 4 < bytes.len());
    let small = decode_jpeg(&images(&result.pdf)[0].data, None, 1 << 24).unwrap();
    let old = samples(400, 3);
    for (x, y) in [(10, 10), (50, 50), (90, 20)] {
        let (new, old) = (small.samples[(y * 100 + x) * 3], old[(y * 4 * 400 + x * 4) * 3]);
        assert!(new.abs_diff(old) < 12, "{new} {old}");
    }
    // Better quality needs more data.
    let better = optimize(&bytes, &at(100.0).jpeg_quality(98));
    assert!(better.pdf.len() > result.pdf.len());

    // Nearly enough, and no wish.
    assert_eq!(widths(&optimize(&bytes, &at(350.0)).pdf), [400]);
    assert_eq!(widths(&optimize(&bytes, &OptimizeOptions::new()).pdf), [400]);

    // The largest place counts, also within forms and with UserUnit.
    let form = stream(
        "/Type/XObject/Subtype/Form/BBox[0 0 1 1]/Matrix[2 0 0 2 0 0]/Resources<</XObject<</A 5 0 R>>>>",
        "/A Do",
    );
    let content = "q 9 0 0 9 0 0 cm /A Do Q q 0 36 -36 0 72 0 cm /F Do Q";
    let bytes = page("/UserUnit 2", "/A 5 0 R/F 6 0 R", content, vec![photo(), form]);
    assert_eq!(widths(&optimize(&bytes, &at(100.0)).pdf), [200]);
}

#[test]
fn images_of_unknown_size_stay() {
    let photo = || stream(&image(400, "/DeviceRGB", "/Filter/DCTDecode"), jpeg(400, 3));
    let draw = "q 72 0 0 72 0 0 cm /A Do Q";
    let resources = "/Resources<</XObject<</A 5 0 R>>>>";
    let pattern = stream(
        &format!(
            "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 720 720]/XStep 720/YStep 720{resources}"
        ),
        "720 0 0 720 0 0 cm /A Do",
    );
    let appearance =
        stream(&format!("/Type/XObject/Subtype/Form/BBox[0 0 72 72]{resources}"), "72 0 0 72 0 0 cm /A Do");
    let pages = [
        page("", "/A 5 0 R/P 6 0 R", draw, vec![photo(), pattern]),
        page(
            "/Annots[<</Type/Annot/Subtype/Stamp/Rect[0 0 72 72]/F 4/AP<</N 6 0 R>>>>]",
            "/A 5 0 R",
            draw,
            vec![photo(), appearance],
        ),
        // Content that cannot be understood, so that nothing is known.
        page("", "/A 5 0 R", &format!("{draw} 1 2 unknown"), vec![photo()]),
    ];
    for (bytes, not_reduced) in pages.into_iter().zip([1, 1, 0]) {
        let result = Document::open(&bytes).unwrap().optimize(&at(50.0)).unwrap();
        assert_eq!((result.reduced, result.not_reduced, widths(&result.pdf)), (0, not_reduced, vec![400]));
    }
}

#[test]
fn kinds_of_images() {
    let reduced = |more: Vec<Part>| {
        let bytes = page("", "/A 5 0 R", "q 72 0 0 72 0 0 cm /A Do Q", more);
        let result = optimize(&bytes, &at(50.0));
        (result.reduced, result.not_reduced, images(&result.pdf))
    };
    // Plain samples stay without loss, and the soft mask shrinks as well.
    let (count, _, found) = reduced(vec![
        stream(&image(200, "/DeviceRGB", "/SMask 6 0 R"), samples(200, 3)),
        stream(&image(300, "/DeviceGray", ""), samples(300, 1)),
    ]);
    assert_eq!(count, 2);
    assert!(found.iter().all(|i| i.dict.get_integer("Width") == Some(50)));
    assert!(found.iter().all(|i| *i.dict.get_name("Filter").unwrap() == "FlateDecode"));
    let (count, _, found) = reduced(vec![stream(&image(200, "/DeviceCMYK", "/Filter/DCTDecode"), jpeg(200, 4))]);
    assert_eq!((count, decode_jpeg(&found[0].data, None, 1 << 20).unwrap().components), (1, 4));

    // Indices, colours that are transparent, and colours mixed with others.
    let indexed = stream(&image(200, "[/Indexed/DeviceRGB 1<000000FFFFFF>]", ""), vec![1; 40_000]);
    assert_eq!(reduced(vec![indexed]).1, 1);
    assert_eq!(reduced(vec![stream(&image(200, "/DeviceGray", "/Mask[0 9]"), samples(200, 1))]).1, 1);
}

#[test]
fn colours_mixed_with_the_mask() {
    let mask = |size| stream(&image(size, "/DeviceGray", "/Matte[0]"), samples(size, 1));
    let colours = || stream(&image(200, "/DeviceGray", "/SMask 6 0 R"), samples(200, 1));
    let draw = "q 72 0 0 72 0 0 cm /A Do Q";
    // Both get the same size.
    let result = optimize(&page("", "/A 5 0 R", draw, vec![colours(), mask(200)]), &at(50.0));
    assert_eq!((result.reduced, result.not_reduced, widths(&result.pdf)), (2, 0, vec![50, 50]));
    let [a, b] = images(&result.pdf).try_into().unwrap();
    let doc = Document::open(&result.pdf).unwrap();
    assert_eq!(doc.stream_data(&a).unwrap(), doc.stream_data(&b).unwrap());

    // Other sizes are wrong, and a mask for two images would have to fit both.
    let wrong = Document::open(&page("", "/A 5 0 R", draw, vec![colours(), mask(100)])).unwrap().optimize(&at(50.0));
    assert_eq!(widths(&wrong.unwrap().pdf), [100, 200]);
    let other = stream(&image(200, "/DeviceGray", "/SMask 6 0 R/Interpolate true"), samples(200, 1));
    let content = format!("{draw} q 9 0 0 9 0 0 cm /B Do Q");
    let result = optimize(&page("", "/A 5 0 R/B 7 0 R", &content, vec![colours(), mask(200), other]), &at(50.0));
    assert_eq!((result.reduced, widths(&result.pdf)), (0, vec![200, 200, 200]));
}

#[test]
fn what_cannot_become_smaller_stays() {
    let bytes = page(
        "",
        "/A 5 0 R",
        "q 72 0 0 72 0 0 cm /A Do Q",
        vec![stream(&image(100, "/DeviceRGB", ""), samples(100, 3))],
    );
    let small = optimize(&bytes, &OptimizeOptions::new());
    assert!(!small.is_unchanged && small.pdf.len() < bytes.len());
    let again = optimize(&small.pdf, &OptimizeOptions::new());
    assert!(again.pdf.len() <= small.pdf.len());

    // Object streams need PDF 1.5.
    let objects = [
        object("<</Type/Catalog/Pages 2 0 R>>"),
        object("<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 9 9]>>"),
        object("<</Type/Page/Parent 2 0 R/Resources<<>>/Contents 4 0 R>>"),
        stream("", "0 0 9 9 re f ".repeat(99)),
    ];
    let old = Document::open(&pdf_with("1.4", &objects)).unwrap().optimize(&OptimizeOptions::new()).unwrap();
    assert!(old.pdf.starts_with(b"%PDF-1.4") && old.pdf.windows(7).any(|w| w == b"trailer"));
}

#[test]
fn encryption_needs_a_decision() {
    let bytes = page("", "/A 5 0 R", "/A Do", vec![stream(&image(100, "/DeviceRGB", ""), samples(100, 3))]);
    let encryption = || Encryption::new("user", "owner").with_random(Random::from_seed(b"optimize"));
    let locked = OptimizeOptions::new().encrypt(encryption());
    // Encryption requires PDF 2.0.
    assert!(Document::open(&bytes).unwrap().optimize(&locked).is_err());
    let newer = [b"%PDF-2.0".as_slice(), &bytes[8..]].concat();
    let encrypted = Document::open(&newer).unwrap().optimize(&locked).unwrap().pdf;
    let doc = Document::open_with_password(&encrypted, "owner").unwrap();
    assert!(doc.optimize(&OptimizeOptions::new()).is_err());
    let plain = doc.optimize(&OptimizeOptions::new().decrypt()).unwrap();
    let plain = Document::open(&plain.pdf).unwrap();
    assert!(plain.file().encryption().is_none());
    assert_eq!(plain.page_content(&plain.pages().unwrap()[0]).unwrap(), b"/A Do");
}

#[test]
fn wrong_options_are_errors() {
    let bytes = page("", "", "0 0 9 9 re f", Vec::new());
    let doc = Document::open(&bytes).unwrap();
    for options in [at(0.0), at(f64::NAN), at(f64::INFINITY), at(150.0).jpeg_quality(0), at(150.0).jpeg_quality(101)] {
        assert!(doc.optimize(&options).is_err());
    }
    // Entries of the catalog that stand for signatures.
    let signed = pdf_with(
        "1.7",
        &[
            object("<</Type/Catalog/Pages 2 0 R/DSS<<>>/Legal<</Annotations 2>>>>"),
            object("<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 72 72]>>"),
            object("<</Type/Page/Parent 2 0 R/Resources<<>>>>"),
        ],
    );
    let doc = Document::open(&signed).unwrap();
    assert!(doc.optimize(&OptimizeOptions::new()).is_err());
    let result = doc.optimize(&OptimizeOptions::new().remove_signatures()).unwrap();
    let new = Document::open(&result.pdf).unwrap();
    assert!(!new.catalog().contains_key("DSS") && !new.catalog().contains_key("Legal"));
    assert!(new.catalog().get("Pages") != Some(&Object::Null));
}

/// A part of the content that does not exist is a null in the new file, and
/// the other parts are still there.
#[test]
fn missing_parts_of_the_content() {
    let content = "0 0 9 9 re f ".repeat(200);
    let bytes = pdf_with(
        "1.7",
        &[
            object("<</Type/Catalog/Pages 2 0 R>>"),
            object("<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2/MediaBox[0 0 72 72]>>"),
            object("<</Type/Page/Parent 2 0 R/Resources<<>>/Contents[90 0 R 4 0 R]>>"),
            stream("", content.clone()),
            object("<</Type/Page/Parent 2 0 R/Resources<<>>/Contents 91 0 R>>"),
        ],
    );
    let new = Document::open(&bytes).unwrap().optimize(&OptimizeOptions::new()).unwrap();
    assert!(new.pdf.len() < bytes.len());
    for bytes in [&bytes, &new.pdf] {
        let doc = Document::open(bytes).unwrap();
        let pages = doc.pages().unwrap();
        assert_eq!(doc.page_content(&pages[0]).unwrap(), content.as_bytes());
        assert_eq!(doc.page_content(&pages[1]).unwrap(), b"");
    }
}
