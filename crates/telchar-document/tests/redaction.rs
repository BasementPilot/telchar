#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Applying redactions (ISO 32000-2 12.5.6.23).

use telchar_document::{
    Annotation, AnnotationKind, Document, DocumentBuilder, Encryption, FormBuilder, Overlay, PageBuilder, Permissions,
    Quad, Rect, Redacted, RedactionOptions, TextStyle, parse_content,
};
use telchar_file::{FileWriter, IncrementalUpdate, PdfFile, TrailerInfo, Version, XrefMode};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, ObjectId, Stream, parse_object};

const LAYOUT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/TelcharTestLayout.ttf");
const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn id(number: u32) -> ObjectId {
    ObjectId { number, generation: 0 }
}

/// A document from the source of its objects: 1 is the catalog, 2 the page
/// tree, 3 the page, 4 its content, 5 the mark, 6 Helvetica.
struct Source {
    bodies: Vec<(u32, IndirectBody)>,
    mode: XrefMode,
    encryption: Option<Encryption>,
}

impl Source {
    fn new(content: &str, resources: &str, area: &str) -> Self {
        let mut out = Self { bodies: Vec::new(), mode: XrefMode::Table, encryption: None };
        out.object(1, "<</Type/Catalog/Pages 2 0 R>>");
        out.object(2, "<</Type/Pages/Kids[3 0 R]/Count 1>>");
        let page = "/Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Contents 4 0 R/Annots[5 0 R]";
        out.object(3, &format!("<<{page}/Resources<</Font<</F 6 0 R>>{resources}>>>>"));
        out.stream(4, "<<>>", content.as_bytes());
        out.object(5, &format!("<</Type/Annot/Subtype/Redact/Rect[{area}]>>"));
        out.object(6, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>");
        out
    }

    fn object(&mut self, number: u32, source: &str) -> &mut Self {
        self.body(number, parse_object(source.as_bytes()).unwrap().into())
    }

    fn stream(&mut self, number: u32, dict: &str, data: &[u8]) -> &mut Self {
        let Object::Dictionary(dict) = parse_object(dict.as_bytes()).unwrap() else { panic!() };
        self.body(number, Stream::new(dict, data.to_vec()).into())
    }

    fn body(&mut self, number: u32, body: IndirectBody) -> &mut Self {
        self.bodies.retain(|(n, _)| *n != number);
        self.bodies.push((number, body));
        self
    }

    fn write(&self) -> Vec<u8> {
        let mut file = FileWriter::new(Version { major: 2, minor: 0 });
        file.set_xref_mode(self.mode).unwrap();
        if let Some(encryption) = &self.encryption {
            file.set_encryption(encryption.clone()).unwrap();
        }
        let last = self.bodies.iter().map(|(n, _)| *n).max().unwrap();
        (0..last).for_each(|_| {
            file.reserve();
        });
        for (number, body) in &self.bodies {
            file.set(id(*number), body.clone()).unwrap();
        }
        for number in 1..=last {
            if !self.bodies.iter().any(|(n, _)| *n == number) {
                file.set(id(number), Object::Null).unwrap();
            }
        }
        file.write(&TrailerInfo { root: id(1), info: None }).unwrap()
    }

    fn apply(&self) -> Redacted {
        self.apply_with(&RedactionOptions::new()).unwrap()
    }

    fn apply_with(&self, options: &RedactionOptions) -> telchar_syntax::Result<Redacted> {
        let pdf = self.write();
        let redacted = Document::open(&pdf)?.apply_redactions(options)?;
        let read = Document::open(&redacted.pdf)?;
        assert!(read.pages()?.iter().all(|p| parse_content(&read.page_content(p).unwrap()).is_ok()));
        assert_eq!(all_streams(&redacted.pdf).matches("/Redact ").count(), 0);
        Ok(redacted)
    }
}

fn content(pdf: &[u8], page: usize) -> String {
    let doc = Document::open(pdf).unwrap();
    let page = doc.pages().unwrap().remove(page);
    String::from_utf8_lossy(&doc.page_content(&page).unwrap()).into_owned()
}

/// Every object and every decoded stream, to look for what should be gone.
fn all_streams(pdf: &[u8]) -> String {
    let file = PdfFile::parse(pdf).unwrap();
    let mut out = String::new();
    for id in file.object_ids().collect::<Vec<_>>() {
        match file.get(id).unwrap() {
            Some(IndirectBody::Object(o)) => {
                out.push_str(&String::from_utf8_lossy(&telchar_syntax::to_vec(&o).unwrap()))
            }
            Some(IndirectBody::Stream(s)) => {
                out.push_str(&String::from_utf8_lossy(&telchar_syntax::to_vec(&s.dict.clone().into()).unwrap()));
                // Also what cannot be decoded.
                let data = telchar_document::decode::decode_stream(&s).unwrap_or(s.data);
                out.push_str(&String::from_utf8_lossy(&data));
            }
            None => {}
        }
        out.push('\n');
    }
    out
}

/// The characters of all strings that the content of a page shows, each
/// operator on its own.
fn shown(pdf: &[u8], page: usize) -> Vec<String> {
    let text = |items: &[Object]| -> String {
        let strings = items.iter().filter_map(|o| if let Object::String(s) = o { Some(s.as_bytes()) } else { None });
        strings.map(|s| String::from_utf8_lossy(s).into_owned()).collect()
    };
    let ops = parse_content(content(pdf, page).as_bytes()).unwrap();
    let shows = ops.iter().filter(|op| matches!(op.operator.as_slice(), b"Tj" | b"TJ" | b"'" | b"\""));
    shows
        .map(|op| match op.operands.last() {
            Some(Object::Array(items)) => text(items),
            _ => text(&op.operands),
        })
        .collect()
}

fn page_text(result: &Redacted) -> Vec<&str> {
    result.report.pages[0].text.iter().map(String::as_str).collect()
}

#[test]
fn text_is_removed_and_the_rest_stays() {
    let content = "BT /F 10 Tf 50 100 Td [(Name: Sm) 20 (ith, born) -30 (here)] TJ 0 -20 Td (next) Tj ET";
    let source = Source::new(content, "", "82.5 98 107 110");
    let result = source.apply();
    assert_eq!(page_text(&result), ["Smith"]);
    assert_eq!(result.report.marks, 1);
    assert_eq!(shown(&result.pdf, 0), ["Name: ", ", bornhere", "next"]);
    assert!(result.report.traces.is_empty() && result.report.unsearched.is_empty(), "{:?}", result.report);
    let new = content_of(&result);
    // Where the comma was, from the widths of Helvetica: 32.23 + 25.56 - 0.2.
    assert!(new.contains("1 0 0 1 107.59 100 Tm"), "{new}");
    assert!(new.contains("1 0 0 1 50 80 Tm"), "{new}");
    assert!(!all_streams(&result.pdf).contains("Sm"));
}

fn content_of(result: &Redacted) -> String {
    content(&result.pdf, 0)
}

#[test]
fn all_ways_to_place_text() {
    // The same word with every operator, below each other.
    let text = "BT /F 10 Tf 14 TL 50 300 Td (one secret) Tj T* (two secret) Tj 1 2 (three secret) \" (four secret) ' \
        0 -16 TD (five secret) Tj 1 0 0 1 50 200 Tm 2 Ts 50 Tz (six secret end) Tj ET BT 50 100 Td T* (last) Tj ET";
    let result = Source::new(text, "", "40 190 400 312").apply();
    let removed = ["one secret", "two secret", "three secret", "four secret", "five secret", "six secret end"];
    assert_eq!(page_text(&result), removed);
    let new = content_of(&result);
    assert_eq!(shown(&result.pdf, 0), ["last"]);
    // The leading and the spacing apply later as well.
    assert!(new.contains("1 Tw\n2 Tc\n") && new.contains("16 TL"), "{new}");
    assert!(!all_streams(&result.pdf).contains("secret"));

    // Parts of the lines, with the positions that follow from the operators.
    let result = Source::new(text, "", "40 284 64 288").apply();
    assert_eq!(page_text(&result), ["two"]);
    let new = content_of(&result);
    assert!(new.contains("1 0 0 1 50 272 Tm"), "{new}");
    assert!(shown(&result.pdf, 0).iter().any(|s| s == "three secret"), "{new}");
    assert!(!new.contains('\''), "{new}");
}

#[test]
fn hidden_and_scaled_text() {
    // Invisible text (for searching scans), and text in a rotated, scaled
    // coordinate system.
    let text = "BT 3 Tr /F 10 Tf 50 100 Td (scanned) Tj ET q 0 2 -2 0 300 100 cm BT /F 5 Tf 0 0 Td (turned) Tj ET Q";
    let result = Source::new(text, "", "40 90 350 200").apply();
    assert_eq!(page_text(&result), ["scanned", "turned"]);
    assert!(shown(&result.pdf, 0).is_empty());
    // Only the rotated one.
    let result = Source::new(text, "", "280 90 310 200").apply();
    assert_eq!(page_text(&result), ["turned"]);
}

#[test]
fn text_that_clips() {
    let text = "BT 7 Tr /F 10 Tf 50 100 Td (secret) Tj ET 0 0 300 300 re f";
    let result = Source::new(text, "", "40 90 100 120").apply();
    // Without the empty path, the area would appear everywhere.
    assert!(content_of(&result).contains("0 0 0 0 re\nW\nn"), "{}", content_of(&result));
}

#[test]
fn rotated_marks_and_several_areas() {
    let text = "BT /F 10 Tf 50 100 Td (alpha beta gamma) Tj ET";
    let mut source = Source::new(text, "", "0 0 400 400");
    // Two areas in the order of other programs; the space around is not marked.
    let quads = "50 110 72 110 50 98 72 98 99 110 130 110 99 98 130 98";
    source.object(5, &format!("<</Type/Annot/Subtype/Redact/Rect[0 0 400 400]/QuadPoints[{quads}]>>"));
    let result = source.apply();
    assert_eq!(page_text(&result), ["alpha", "gamma"]);
    assert_eq!(shown(&result.pdf, 0).concat().trim(), "beta");
}

#[test]
fn graphics_are_cut() {
    let page = "1 0 0 rg 0 0 400 400 re f 0 0 1 rg 10 10 20 20 re f 90 90 60 60 re f 2 w 0 120 m 400 120 l S \
        110 110 m 120 110 l 120 120 l h B";
    let result = Source::new(page, "", "100 100 200 200").apply();
    let new = content_of(&result);
    assert_eq!(result.report.pages[0].graphics, 4);
    // The background has a hole now, the square far away is untouched.
    assert!(new.contains("0 0 m\n400 0 l") && new.contains("10 10 20 20 re\nf"), "{new}");
    // The line ends where its width reaches the area.
    assert!(new.contains("99.0") || new.contains("99 120 l") || new.contains("98.99"), "{new}");
    assert!(!new.contains("110 110 m") && !new.contains("90 90 60 60 re"), "{new}");
    assert!(!new.contains("B\n"), "{new}");
}

#[test]
fn dashes_continue_behind_the_gap() {
    let page = "[4 2] 1 d 0 50 m 300 50 l S 0 10 m 50 10 l S";
    let new = content_of(&Source::new(page, "", "100 40 200 60").apply());
    let (_, after) = new.split_once("[4 2] 201.4").unwrap_or_else(|| panic!("{new}"));
    assert!(after.contains("300 50 l\nS\n[4 2] 1 d\n0 10 m"), "{new}");
}

#[test]
fn clipping_paths_are_cut_only_at_their_edges() {
    let page = "q 0 0 400 400 re W n 5 5 m 10 10 l S Q q 110 110 5 5 re W n 0 0 400 400 re f Q \
        q 150 150 100 10 re W* n 0 0 400 400 re f Q";
    let new = content_of(&Source::new(page, "", "100 100 200 200").apply());
    assert!(new.contains("0 0 400 400 re\nW\nn"), "{new}");
    assert!(!new.contains("110 110"), "{new}");
    assert!(new.contains("0 0 0 0 re\nW\nn") && new.contains("W*\nn"), "{new}");
    assert!(!new.contains("150 150 100 10 re"), "{new}");
}

#[test]
fn shadings() {
    let function = "<</FunctionType 2/Domain[0 1]/N 1/C0[0]/C1[1]>>";
    let mut resources = format!(
        "/Shading<</A <</ShadingType 2/ColorSpace/DeviceGray/Coords[0 0 400 0]/Function {function}>>/M 10 0 R>>"
    );
    resources.push_str("/Pattern<</P <</PatternType 2/Shading 10 0 R>>>>");
    let page = "q 0 0 50 50 re W n /A sh Q q 0 0 300 300 re W n /A sh Q /M sh /Pattern cs /P scn 0 0 300 300 re f";
    let mut source = Source::new(page, &resources, "100 100 200 200");
    let mesh = "<</ShadingType 4/ColorSpace/DeviceGray/BitsPerCoordinate 8/BitsPerComponent 8/BitsPerFlag 8\
        /Decode[0 300 0 300 0 1]>>";
    source.stream(10, mesh, &[0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0]);
    let result = source.apply();
    assert_eq!(result.report.pages[0].graphics, 3);
    let new = content_of(&result);
    assert_eq!(new.matches("/A sh").count(), 2);
    // Meshes can contain anything; they go as a whole.
    assert!(!new.contains("/M sh") && !new.contains("scn"), "{new}");
    assert!(!all_streams(&result.pdf).contains("ShadingType 4"));
}

/// The samples of the only image with the given width.
fn image(pdf: &[u8], width: i64, has_mask: bool) -> (Dictionary, Vec<u8>) {
    let file = PdfFile::parse(pdf).unwrap();
    let streams = file.object_ids().filter_map(|id| file.get(id).unwrap()).filter_map(|body| match body {
        IndirectBody::Stream(s) => Some(s),
        IndirectBody::Object(_) => None,
    });
    let found = streams
        .filter(|s| s.dict.get_integer("Width") == Some(width))
        .find(|s| has_mask == (s.dict.get_reference("Mask").is_some() || s.dict.contains_key("SMask")));
    let found = found.expect("an image");
    let data = telchar_document::decode::decode_stream(&found).unwrap();
    (found.dict, data)
}

#[test]
fn samples_of_images_are_destroyed() {
    // 4 x 4 samples on 40 x 40 points; the mark covers column 1 and 2 in the
    // two lower rows, the second one only partly.
    let page = "q 40 0 0 40 100 100 cm /I Do Q";
    let mut source = Source::new(page, "/XObject<</I 10 0 R>>", "110 100 125 120");
    let gray =
        "<</Type/XObject/Subtype/Image/Width 4/Height 4/BitsPerComponent 8/ColorSpace/DeviceGray/Metadata 11 0 R>>";
    let samples: Vec<u8> = (1..=16).collect();
    source.stream(10, gray, &samples).stream(11, "<</Type/Metadata/Subtype/XML>>", b"<x>about the image</x>");
    let result = source.apply();
    assert_eq!((result.report.pages[0].images_changed, result.report.pages[0].images_removed), (1, 0));
    let (dict, data) = image(&result.pdf, 4, true);
    assert_eq!(data, [1, 2, 3, 4, 5, 6, 7, 8, 9, 255, 255, 12, 13, 255, 255, 16]);
    assert!(!dict.contains_key("Metadata") && !all_streams(&result.pdf).contains("about the image"));
    // The gap is transparent.
    let (_, mask) = image(&result.pdf, 4, false);
    assert_eq!(mask, [0, 0, 0x60, 0x60]);

    // Reversed values: white is 0 now.
    source.stream(10, &gray.replace(">>", "/Decode[1 0]>>"), &samples);
    assert_eq!(image(&source.apply().pdf, 4, true).1[9], 0);

    // Colours with fewer bits, and a key colour that becomes the value.
    let indexed = "<</Type/XObject/Subtype/Image/Width 4/Height 4/BitsPerComponent 4/Mask[3 3]\
        /ColorSpace[/Indexed/DeviceRGB 3 <000000FF000000FF000000FF>]>>";
    source.stream(10, indexed, &[0x01, 0x21, 0x01, 0x21, 0x01, 0x21, 0x01, 0x21]);
    let (_, data) = image(&source.apply().pdf, 4, false);
    assert_eq!(data, [0x01, 0x21, 0x01, 0x21, 0x03, 0x31, 0x03, 0x31]);

    // A soft mask is cut as well. Its samples are divided: only a part of them is marked.
    let masked = gray.replace("/Metadata 11 0 R", "/SMask 12 0 R");
    source.stream(10, &masked, &samples).stream(
        12,
        "<</Type/XObject/Subtype/Image/Width 2/Height 2/BitsPerComponent 8/ColorSpace/DeviceGray>>",
        &[255; 4],
    );
    let result = source.apply();
    let row = [255, 0, 0, 255];
    assert_eq!(image(&result.pdf, 4, false).1, [[255; 4], [255; 4], row, row].concat());
    assert_eq!(image(&result.pdf, 4, true).1[9..11], [255, 255]);

    // A stencil mask.
    source.stream(10, "<</Type/XObject/Subtype/Image/Width 4/Height 4/ImageMask true/BitsPerComponent 1>>", &[0; 4]);
    assert_eq!(image(&source.apply().pdf, 4, false).1, [0, 0, 0x60, 0x60]);
}

#[test]
fn images_under_a_mark_disappear() {
    let image = "<</Type/XObject/Subtype/Image/Width 2/Height 2/BitsPerComponent 8/ColorSpace/DeviceGray\
        /Filter/DCTDecode>>";
    let page = "q 40 0 0 40 100 100 cm /I Do Q";
    let mut source = Source::new(page, "/XObject<</I 10 0 R>>", "100 100 140 140");
    source.stream(10, image, b"not a real JPEG");
    let result = source.apply();
    assert_eq!(result.report.pages[0].images_removed, 1);
    assert!(!all_streams(&result.pdf).contains("not a real"));

    // Only a part is marked, and the image cannot be decoded.
    source.object(5, "<</Type/Annot/Subtype/Redact/Rect[100 100 120 120]>>");
    let error = source.apply_with(&RedactionOptions::new()).unwrap_err();
    assert!(matches!(error.kind, ErrorKind::Unsupported(_)) && error.message.contains("page 1"), "{error}");
    let result = source.apply_with(&RedactionOptions::new().remove_undecodable_images()).unwrap();
    assert_eq!(result.report.pages[0].images_removed, 1);
    assert!(!all_streams(&result.pdf).contains("not a real"));
    // Next to the mark, it does not matter.
    source.object(5, "<</Type/Annot/Subtype/Redact/Rect[10 10 20 20]>>");
    let result = source.apply();
    assert!(result.report.pages[0].images_removed == 0 && all_streams(&result.pdf).contains("not a real"));
}

/// An image that claims two billion rows is treated like one that cannot be
/// decoded, instead of being examined row by row.
#[test]
fn images_with_too_many_rows() {
    let image = "<</Type/XObject/Subtype/Image/Width 13/Height 2147483647/BitsPerComponent 8/ColorSpace/DeviceGray>>";
    let page = "q 40 0 0 40 100 100 cm /I Do Q";
    let mut source = Source::new(page, "/XObject<</I 10 0 R>>", "100 100 120 120");
    source.stream(10, image, &[7; 117]);
    let start = std::time::Instant::now();
    assert!(matches!(source.apply_with(&RedactionOptions::new()).unwrap_err().kind, ErrorKind::Unsupported(_)));
    let result = source.apply_with(&RedactionOptions::new().remove_undecodable_images()).unwrap();
    assert_eq!(result.report.pages[0].images_removed, 1);
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

/// The box of a Type 3 glyph has no room around the glyph, unlike the height
/// of a font. An image in it must not stay visible at the edge of a mark.
#[test]
fn type3_glyphs_at_the_edge() {
    let apply = |area: &str| {
        let mut source = Source::new("BT /T 48 Tf 100 100 Td (a) Tj ET", "", area);
        source.object(
            10,
            "<</Type/Font/Subtype/Type3/FontBBox[0 0 2 2]/FontMatrix[.5 0 0 .5 0 0]/FirstChar 97/LastChar 97\
             /Widths[2]/CharProcs<</a 11 0 R>>/Encoding<</Type/Encoding/Differences[97/a]>>/Resources<<>>>>",
        );
        source.object(
            3,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Contents 4 0 R/Annots[5 0 R]\
             /Resources<</Font<</T 10 0 R>>>>>>",
        );
        source.stream(11, "<<>>", b"2 0 d0 0 0 2 2 re f");
        source.apply().report.pages[0].clone()
    };
    // One point of 48 is covered, then nothing: the areas have the same edge.
    for inside in ["100 60 148 101", "100 147 148 190", "147.5 100 190 148"] {
        assert_ne!(apply(inside), apply("300 300 310 310"), "{inside}");
    }
    for outside in ["100 60 148 100", "100 148 148 190", "148 100 190 148"] {
        assert_eq!(apply(outside), apply("300 300 310 310"), "{outside}");
    }
}

/// Only what is under the mark disappears if an image and its mask have
/// different numbers of samples.
#[test]
fn images_with_coarse_or_fine_masks() {
    let apply = |image_size: (i64, i64), mask_size: (i64, i64), key: &str| {
        let mut source = Source::new("q 40 0 0 40 0 0 cm /I Do Q", "/XObject<</I 10 0 R>>", "0 0 40 20");
        let dict = |(w, h): (i64, i64), rest: &str| {
            format!(
                "<</Type/XObject/Subtype/Image/Width {w}/Height {h}/BitsPerComponent 8/ColorSpace/DeviceGray{rest}>>"
            )
        };
        let count = |(w, h): (i64, i64)| (w * h) as usize;
        source.stream(10, &dict(image_size, &format!("/{key} 11 0 R")), &vec![77; count(image_size)]);
        if key == "SMask" {
            source.stream(11, &dict(mask_size, ""), &vec![200; count(mask_size)]);
        } else {
            let (w, h) = mask_size;
            let dict = format!("<</Type/XObject/Subtype/Image/Width {w}/Height {h}/ImageMask true>>");
            source.stream(11, &dict, &vec![0; (w as usize).div_ceil(8) * h as usize]);
        }
        let result = source.apply();
        assert_eq!((result.report.pages[0].images_removed, result.report.pages[0].images_changed), (0, 1));
        (image(&result.pdf, 4, true), image(&result.pdf, 4, false))
    };
    let half = |upper: u8, lower: u8| [[upper; 8], [lower; 8]].concat();
    for (image_size, mask_size) in [((4, 4), (4, 1)), ((4, 1), (4, 4)), ((1, 4), (4, 1)), ((1, 1), (4, 4))] {
        let ((dict, colors), (mask_dict, alpha)) = apply(image_size, mask_size, "SMask");
        assert_eq!((dict.get_integer("Height"), mask_dict.get_integer("Height")), (Some(4), Some(4)));
        assert_eq!((colors, alpha), (half(77, 255), half(200, 0)), "{image_size:?} {mask_size:?}");
        let ((_, colors), (_, stencil)) = apply(image_size, mask_size, "Mask");
        assert_eq!(colors, half(77, 255));
        assert_eq!(stencil.iter().map(|b| b >> 4).collect::<Vec<_>>(), [0, 0, 15, 15]);
    }
}

/// The rest of a JPEG image stays as it was shown, in another coding.
#[test]
fn parts_of_jpeg_images() {
    let fixture =
        |name: &str| std::fs::read(format!("{}/../../tests/fixtures/jpeg/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let pixels = |name: &str, entries: &str, page: &str| {
        let mut source = Source::new(page, "/XObject<</I 10 0 R>>", "0 0 16 38");
        let dict = format!("<</Type/XObject/Subtype/Image/BitsPerComponent 8/Filter/DCTDecode{entries}>>");
        source.stream(10, &dict, &fixture(name));
        image(&source.apply().pdf, 53, true)
    };
    let check = |found: &[u8], file: &str, components: usize, empty: u8| {
        let expected = fixture(file);
        assert_eq!(found.len(), expected.len());
        for (i, (a, b)) in found.iter().zip(&expected).enumerate() {
            let removed = i / components % 53 < 16;
            assert!(if removed { *a == empty } else { a.abs_diff(*b) <= 1 }, "{file} {i}: {a} {b}");
        }
    };
    let page = "q 53 0 0 38 0 0 cm /I Do Q";
    let (dict, data) = pixels("plain.jpg", "/Width 53/Height 38/ColorSpace/DeviceRGB", page);
    assert_eq!(dict.get_name("ColorSpace").unwrap(), "DeviceRGB");
    check(&data, "plain.bin", 3, 255);
    // The entry is needed here, and has done its work afterwards.
    let entries = "/Width 53/Height 38/ColorSpace/DeviceRGB/DecodeParms<</ColorTransform 0>>";
    let (dict, data) = pixels("plain.jpg", entries, page);
    assert!(!dict.contains_key("DecodeParms") || dict.get_name("Filter").is_some_and(|n| *n == "FlateDecode"));
    check(&data, "rgb.bin", 3, 255);
    // The inverted samples of Adobe keep their Decode array.
    let entries = "/Width 53/Height 38/ColorSpace/DeviceCMYK/Decode[1 0 1 0 1 0 1 0]";
    let (dict, data) = pixels("ycck.jpg", entries, page);
    assert!(dict.contains_key("Decode"));
    check(&data, "ycck.bin", 4, 0);
    // Width and Height that differ from the data.
    let (_, data) = pixels("plain.jpg", "/Width 50/Height 38/ColorSpace/DeviceRGB", page);
    check(&data, "plain.bin", 3, 255);

    // A colour space that does not fit is an error.
    let mut source = Source::new(page, "/XObject<</I 10 0 R>>", "0 0 16 38");
    let gray = "<</Type/XObject/Subtype/Image/Width 53/Height 38/BitsPerComponent 8/ColorSpace/DeviceGray\
        /Filter/DCTDecode>>";
    source.stream(10, gray, &fixture("plain.jpg"));
    let error = source.apply_with(&RedactionOptions::new()).unwrap_err();
    assert!(error.message.contains("components"), "{error}");
}

#[test]
fn inline_images() {
    let page = "q 40 0 0 40 100 100 cm BI /W 2 /H 2 /BPC 8 /CS /Own /F /AHx ID 11223344> EI Q \
        q 10 0 0 10 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /G /F /AHx ID 55> EI Q";
    let result = Source::new(page, "/ColorSpace<</Own/DeviceGray>>", "100 100 120 120").apply();
    let new = content_of(&result);
    assert_eq!(new.matches("BI").count(), 1);
    assert!(new.contains("/Rd1 Do"), "{new}");
    assert_eq!(image(&result.pdf, 2, true).1, [0x11, 0x22, 255, 0x44]);
}

#[test]
fn forms_are_changed_only_where_they_are_marked() {
    let page = "q 1 0 0 1 100 100 cm /X Do Q q 1 0 0 1 100 200 cm /X Do Q";
    let mut source = Source::new(page, "/XObject<</X 10 0 R/Unused 11 0 R>>", "90 90 400 150");
    let form = "<</Type/XObject/Subtype/Form/BBox[0 0 200 20]/PieceInfo<</A<</Private(form copy)>>>>\
        /Resources<</Font<</F 6 0 R>>>>>>";
    source.stream(10, form, b"BT /F 10 Tf 0 5 Td (Letterhead) Tj ET");
    source.stream(11, "<</Type/XObject/Subtype/Form/BBox[0 0 9 9]>>", b"% never used");
    let result = source.apply();
    assert_eq!(page_text(&result), ["Letterhead"]);
    // The other use was not marked. That is reported.
    assert_eq!(result.report.still_used, ["page 1.Resources.XObject.X"]);
    assert_eq!(result.report.traces.len(), 1);
    assert_eq!(result.report.traces[0].place, "page 1");
    assert!(!all_streams(&result.pdf).contains("never used"));

    // Both uses.
    source.object(5, "<</Type/Annot/Subtype/Redact/Rect[90 90 400 250]>>");
    let result = source.apply();
    assert!(result.report.still_used.is_empty() && result.report.traces.is_empty());
    let rest = all_streams(&result.pdf);
    assert!(!rest.contains("Letterhead") && !rest.contains("form copy"));

    // A form that contains itself.
    let form = "<</Type/XObject/Subtype/Form/BBox[0 0 200 20]/Resources<</XObject<</X 10 0 R>>>>>>";
    source.stream(10, form, b"/X Do");
    assert!(source.apply_with(&RedactionOptions::new()).unwrap_err().message.contains("contains itself"));
}

#[test]
fn other_pages_that_only_list_an_image() {
    // Both pages have the same resources, as many programs write it.
    let mut source = Source::new("q 40 0 0 40 100 100 cm /I Do Q", "", "100 100 140 140");
    source.object(2, "<</Type/Pages/Kids[3 0 R 13 0 R]/Count 2/Resources<</XObject<</I 10 0 R>>>>>>");
    let page = "/Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]";
    source.object(3, &format!("<<{page}/Contents 4 0 R/Annots[5 0 R]>>"));
    source.object(13, &format!("<<{page}/Contents 14 0 R>>"));
    source.stream(14, "<<>>", b"0 0 10 10 re f");
    let image = "<</Type/XObject/Subtype/Image/Width 1/Height 1/BitsPerComponent 8/ColorSpace/DeviceGray>>";
    source.stream(10, image, b"S");
    let result = source.apply();
    assert!(result.report.still_used.is_empty());
    assert!(!all_streams(&result.pdf).contains("/Image"));
    // It is used there.
    source.stream(14, "<<>>", b"/I Do");
    let result = source.apply();
    assert_eq!(result.report.still_used, ["page 2.Resources.XObject.I"]);
}

#[test]
fn soft_masks_and_patterns() {
    let resources = "/ExtGState<</M <</SMask<</S/Luminosity/G 10 0 R>>>>>>/Pattern<</P 11 0 R/Q 12 0 R>>";
    let page = "q /M gs 0 0 50 50 re f Q /Pattern cs /P scn 100 100 100 20 re f /Q scn 0 100 400 20 re f";
    let mut source = Source::new(page, resources, "90 90 150 150");
    let resources = "/Resources<</Font<</F 6 0 R>>>>";
    let group =
        format!("<</Type/XObject/Subtype/Form/BBox[0 0 400 400]/Group<</S/Transparency/CS/DeviceGray>>{resources}>>");
    source.stream(10, &group, b"1 g BT /F 10 Tf 100 100 Td (mask) Tj ET");
    // One cell covers the whole area, like an image; the other one repeats.
    let tile = |step: i32| {
        let kind = "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1";
        format!("<<{kind}/BBox[0 0 {step} {step}]/XStep {step}/YStep {step}/Matrix[1 0 0 1 100 100]{resources}>>")
    };
    source.stream(11, &tile(200), b"BT /F 10 Tf 0 5 Td (picture) Tj ET BT /F 10 Tf 70 5 Td (rest) Tj ET");
    source.stream(12, &tile(20), b"BT /F 10 Tf 0 5 Td (logo) Tj ET");
    let result = source.apply();
    let mut text = page_text(&result);
    text.sort_unstable();
    assert_eq!(text, ["mask", "picture"]);
    let rest = all_streams(&result.pdf);
    assert!(!rest.contains("(mask)") && !rest.contains("(picture)"), "{rest}");
    assert!(rest.contains("(rest)") && rest.contains("(logo)"));
}

#[test]
fn marked_content_and_structure() {
    let page = "/P <</MCID 0>> BDC BT /F 10 Tf 50 100 Td (Dear ) Tj \
        /Span <</ActualText(John Smith)/Lang(en)>> BDC (J. Smith) Tj EMC ET EMC \
        /P /Props BDC BT /F 10 Tf 50 50 Td (kept) Tj ET EMC";
    let mut source = Source::new(page, "/Properties<</Props 10 0 R>>", "70 95 200 115");
    source.object(10, "<</MCID 1/ActualText(kept too)>>");
    source.object(1, "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 11 0 R/MarkInfo<</Marked true>>>>");
    source.object(11, "<</Type/StructTreeRoot/K 12 0 R>>");
    source.object(12, "<</Type/StructElem/S/Document/P 11 0 R/T(Letter to John Smith)/K[13 0 R 14 0 R]>>");
    source.object(13, "<</Type/StructElem/S/P/P 12 0 R/Pg 3 0 R/ActualText(Dear John Smith)/K 0/Lang(en)>>");
    source.object(14, "<</Type/StructElem/S/P/P 12 0 R/Pg 3 0 R/Alt(a paragraph)/K[1]>>");
    let result = source.apply();
    let rest = all_streams(&result.pdf);
    assert!(!rest.contains("Smith"), "{rest}");
    assert!(rest.contains("kept too") && rest.contains("a paragraph") && rest.contains("/Lang (en)"), "{rest}");
    let read = Document::open(&result.pdf).unwrap();
    assert_eq!(read.structure().unwrap().unwrap().elements.len(), 3);
}

#[test]
fn elements_listed_twice_and_cycles() {
    let page = "/P <</MCID 0>> BDC BT /F 10 Tf 50 100 Td (Smith) Tj ET EMC";
    let mut source = Source::new(page, "", "40 95 200 115");
    source.object(1, "<</Type/Catalog/Pages 2 0 R/StructTreeRoot 11 0 R>>");
    source.object(11, "<</Type/StructTreeRoot/K[12 0 R 13 0 R]>>");
    source.object(12, "<</Type/StructElem/S/Sect/P 11 0 R/T(About Smith)/K 14 0 R>>");
    source.object(13, "<</Type/StructElem/S/Sect/P 11 0 R/T(Again Smith)/K 14 0 R>>");
    source.object(14, "<</Type/StructElem/S/P/P 12 0 R/Pg 3 0 R/Alt(Smith)/K 0>>");
    let rest = all_streams(&source.apply().pdf);
    assert!(!rest.contains("Smith"), "{rest}");
    source.object(14, "<</Type/StructElem/S/P/P 12 0 R/Pg 3 0 R/K[0 12 0 R]>>");
    let pdf = source.write();
    let error = Document::open(&pdf).unwrap().apply_redactions(&RedactionOptions::new()).unwrap_err();
    assert!(error.to_string().contains("contains itself"), "{error}");
}

#[test]
fn annotations_and_fields() {
    let mut source = Source::new("", "", "90 90 200 200");
    source.object(
        3,
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Resources<<>>/Contents 4 0 R\
         /Annots[5 0 R 20 0 R 21 0 R 22 0 R 23 0 R 24 0 R 25 0 R 26 0 R]>>",
    );
    source.object(1, "<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[30 0 R 24 0 R 31 0 R]/CO[24 0 R]/XFA(copy)>>>>");
    let note = |rect: &str, more: &str| format!("<</Type/Annot/Subtype/Text/Rect[{rect}]{more}>>");
    source.object(20, &note("100 100 120 120", "/Contents(secret note)/Popup 21 0 R"));
    source.object(21, "<</Type/Annot/Subtype/Popup/Rect[300 300 400 400]/Parent 20 0 R>>");
    source.object(22, &note("300 10 320 30", "/Contents(reply)/IRT 20 0 R"));
    source.object(23, &note("10 10 30 30", "/Contents(other)"));
    let widget = "/Type/Annot/Subtype/Widget";
    source.object(24, &format!("<<{widget}/Rect[100 150 150 170]/FT/Tx/T(name)/V(John)>>"));
    source.object(25, &format!("<<{widget}/Rect[150 150 160 160]/Parent 31 0 R/AS/A>>"));
    source.object(26, &format!("<<{widget}/Rect[10 150 20 160]/Parent 31 0 R/AS/Off>>"));
    source.object(30, "<</T(group)/Kids[]>>");
    source.object(31, "<</T(choice)/FT/Btn/Ff 49152/V/A/Kids[25 0 R 26 0 R]>>");
    let result = source.apply();
    assert_eq!(result.report.pages[0].annotations, 4);
    let rest = all_streams(&result.pdf);
    for gone in ["secret note", "reply", "Popup", "John", "copy", "/A/"] {
        assert!(!rest.contains(gone), "{gone}: {rest}");
    }
    assert!(rest.contains("other") && rest.contains("choice"));
    let read = Document::open(&result.pdf).unwrap();
    assert_eq!(read.annotations(&read.pages().unwrap()[0]).unwrap().len(), 2);
    let names: Vec<String> = read.form_fields().unwrap().into_iter().map(|f| f.name).collect();
    assert_eq!(names, ["group", "choice"]);
}

#[test]
fn traces_elsewhere_are_reported() {
    let mut source = Source::new("BT /F 10 Tf 50 100 Td (John Smith) Tj ET", "", "40 90 200 120");
    source.object(1, "<</Type/Catalog/Pages 2 0 R/Outlines 10 0 R/Metadata 12 0 R/Names<</EmbeddedFiles 13 0 R>>>>");
    source.object(10, "<</Type/Outlines/First 11 0 R/Last 11 0 R/Count 1>>");
    source.object(11, "<</Title(Contract with JOHN  SMITH)/Parent 10 0 R/Dest[3 0 R/Fit]>>");
    source.stream(12, "<</Type/Metadata/Subtype/XML>>", b"<dc:title>John Smith</dc:title>");
    source.object(13, "<</Names[(a)<</Type/Filespec/F(a)/UF(a)/EF<</F 14 0 R>>>>]>>");
    source.stream(14, "<</Type/EmbeddedFile>>", b"data");
    source.object(15, "<<>>");
    let result = source.apply();
    let places: Vec<&str> = result.report.traces.iter().map(|t| t.place.as_str()).collect();
    assert_eq!(places, ["Metadata", "Outlines.First.Title"]);
    assert_eq!(result.report.traces[0].text, "John Smith");
    assert_eq!(result.report.unsearched, ["Names.EmbeddedFiles.Names.EF.F"]);
}

/// Templates and named appearances are not shown, but they are in the file.
#[test]
fn traces_in_templates_and_appearances() {
    let shown = "BT /F 10 Tf 50 100 Td (John Smith) Tj ET";
    let resources = "/Resources<</Font<</F 6 0 R>>>>";
    let mut source = Source::new(shown, "", "40 90 200 120");
    source.object(1, "<</Type/Catalog/Pages 2 0 R/Names 10 0 R>>");
    source.object(10, "<</Templates<</Names[(Letter) 11 0 R]>>/AP<</Names[(Stamp) 13 0 R]>>>>");
    let template =
        |annotations: &str| format!("<</Type/Template/MediaBox[0 0 400 400]/Contents 12 0 R{resources}{annotations}>>");
    source.object(11, &template("/PieceInfo<</A<</LastModified(D:2026)/Private 14 0 R>>>>"));
    source.stream(12, "<<>>", shown.as_bytes());
    source.stream(13, &format!("<</Type/XObject/Subtype/Form/BBox[0 0 400 400]{resources}>>"), shown.as_bytes());
    source.stream(14, "<<>>", b"private");
    // Associated files whose streams have no Type.
    source.object(15, "<</Type/Filespec/F(a)/UF(a)/EF<</F 16 0 R>>/RF<</F[(a) 16 0 R(b) 17 0 R]>>>>");
    source.stream(16, "<<>>", b"John Smith").stream(17, "<<>>", b"John Smith");
    source.object(2, "<</Type/Pages/Kids[3 0 R]/Count 1/AF[15 0 R]>>");
    let result = source.apply();
    let places: Vec<&str> = result.report.traces.iter().map(|t| t.place.as_str()).collect();
    assert_eq!(places, ["appearance Stamp", "template Letter"]);
    let private = "Names.Templates.Names.PieceInfo.A.Private";
    assert_eq!(result.report.unsearched, [private, "Pages.AF.EF.F", "Pages.AF.RF.F"]);

    source.object(11, &template("/Annots[18 0 R]"));
    source.object(18, "<</Type/Annot/Subtype/Redact/Rect[40 90 200 120]>>");
    let error = source.apply_with(&RedactionOptions::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported("12.7.7"));
}

#[test]
fn earlier_revisions_and_unused_objects_are_gone() {
    let mut source = Source::new("BT /F 10 Tf 50 100 Td (secret) Tj ET", "", "40 90 200 120");
    source.object(20, "(unused secret)").object(19, "<<>>");
    source.mode = XrefMode::ObjectStreams;
    let pdf = source.write();
    let file = PdfFile::parse(&pdf).unwrap();
    let mut update = IncrementalUpdate::new(&file);
    update.set(id(4), Stream::new(Dictionary::new(), b"BT /F 10 Tf 50 100 Td (new text) Tj ET".to_vec())).unwrap();
    let updated = update.write().unwrap();
    let result = Document::open(&updated).unwrap().apply_redactions(&RedactionOptions::new()).unwrap();
    assert_eq!(page_text(&result), ["new text"]);
    let file = PdfFile::parse(&result.pdf).unwrap();
    assert_eq!(file.sections().len(), 1);
    let rest = all_streams(&result.pdf);
    assert!(!rest.contains("secret") && !rest.contains("new text"));
}

#[test]
fn applying_twice_finds_nothing_more() {
    let text = "0.5 g 0 0 400 400 re f 1 w 20 20 m 300 310 l S BT /F 12 Tf 50 100 Td (The quick brown fox) Tj \
        0 -14 Td [(jumps) -250 (over)] TJ ET 0 100 m 100 300 300 300 400 100 c B";
    let mut source = Source::new(text, "", "0 0 1 1");
    let quads = "60 80 140 95 130 118 55 105";
    let mark = format!("<</Type/Annot/Subtype/Redact/Rect[0 0 400 400]/QuadPoints[{quads}]>>");
    source.object(5, &mark);
    let first = source.apply();
    assert!(!page_text(&first).is_empty() && first.report.pages[0].graphics > 0);

    let file = PdfFile::parse(&first.pdf).unwrap();
    let page = Document::open(&first.pdf).unwrap().pages().unwrap().remove(0);
    let mut update = IncrementalUpdate::new(&file);
    let new = update.add(parse_object(mark.as_bytes()).unwrap());
    let mut dict = page.dict.clone();
    dict.set("Annots", Object::Array(vec![new.into()]));
    update.set(page.id, dict).unwrap();
    let again = update.write().unwrap();
    let second = Document::open(&again).unwrap().apply_redactions(&RedactionOptions::new()).unwrap();
    assert!(page_text(&second).is_empty(), "{:?}", second.report);
    assert_eq!(second.report.pages[0].graphics, 0, "{}", content_of(&second));
}

#[test]
fn overlays() {
    let (mut doc, mut page) = (DocumentBuilder::new(), PageBuilder::new(Rect::from_size(300.0, 300.0)));
    let font = doc.add_font(INTER).unwrap();
    let style = TextStyle::new(doc.add_field_font(font).unwrap(), 0.0);
    page.content().begin_text().end_text();
    let mut form = FormBuilder::new(Rect::from_size(50.0, 20.0));
    form.content().fill_gray(0.5).rect(0.0, 0.0, 50.0, 20.0).fill(telchar_document::FillRule::NonZero);
    let form = doc.add_form(form).unwrap();
    let mut mark = |rect: Rect, interior, text: Option<(&str, bool)>, form| {
        let overlay = text.map(|(text, repeat)| Overlay { text: text.into(), style, repeat });
        let areas = vec![Quad::from(rect)];
        page.add_annotation(&mut doc, Annotation::new(AnnotationKind::Redaction { areas, interior, overlay, form }))
            .unwrap();
    };
    mark(Rect::new(10.0, 10.0, 60.0, 30.0), Some([1.0, 0.0, 0.0]), None, None);
    mark(Rect::new(10.0, 50.0, 160.0, 80.0), None, Some(("(b) (6)", false)), None);
    mark(Rect::new(10.0, 100.0, 160.0, 190.0), None, Some(("Removed", true)), None);
    mark(Rect::new(200.0, 200.0, 250.0, 220.0), Some([0.0, 1.0, 0.0]), Some(("not shown", false)), Some(form));
    mark(Rect::new(200.0, 10.0, 250.0, 20.0), None, None, None);
    doc.add_page(page).unwrap();
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert!(read.check().is_empty(), "{:?}", read.check());
    let result = read.apply_redactions(&RedactionOptions::new()).unwrap();
    assert_eq!(result.report.marks, 5);
    let new = content_of(&result);
    assert_eq!(new.matches("/Artifact").count(), 4, "{new}");
    assert!(new.contains("/Subtype /Redaction") || new.contains("/Subtype/Redaction"), "{new}");
    assert!(new.contains("1 0 0 rg") && !new.contains("0 1 0 rg"), "{new}");
    assert!(new.contains("/RdO1 Do") && new.contains("1 0 0 1 199.5 199.5 cm"), "{new}");
    assert!(shown(&result.pdf, 0).len() > 5, "{new}");
    let read = Document::open(&result.pdf).unwrap();
    assert!(read.check().is_empty(), "{:?}", read.check());
}

#[test]
fn an_overlay_without_resources_uses_a_standard_font() {
    let mut source = Source::new("", "", "10 10 100 30");
    let mark = "<</Type/Annot/Subtype/Redact/Rect[10 10 100 30]/OverlayText(gone)/DA(0 g /Helv 8 Tf)/Q 1>>";
    let result = source.object(5, mark).apply();
    assert_eq!(shown(&result.pdf, 0), ["gone"]);
    assert!(all_streams(&result.pdf).contains("/Helvetica"));
    source.object(5, "<</Type/Annot/Subtype/Redact/Rect[10 10 100 30]/OverlayText(gone)>>");
    assert!(source.apply_with(&RedactionOptions::new()).unwrap_err().message.contains("DA"));
}

#[test]
fn encrypted_documents() {
    let mut source = Source::new("BT /F 10 Tf 50 100 Td (secret) Tj ET", "", "40 90 200 120");
    let limited = Encryption::new("", "owner").with_permissions(Permissions::NONE);
    source.encryption = Some(limited.clone());
    let pdf = source.write();
    let options = RedactionOptions::new();
    let as_user = Document::open(&pdf).unwrap();
    let error = as_user.apply_redactions(&options.clone().decrypt()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidPassword);
    let as_owner = Document::open_with_password(&pdf, "owner").unwrap();
    assert_eq!(as_owner.apply_redactions(&options).unwrap_err().kind, ErrorKind::InvalidEncryption);
    let open = as_owner.apply_redactions(&options.clone().decrypt()).unwrap();
    assert!(PdfFile::parse(&open.pdf).unwrap().encryption().is_none());
    let closed = as_owner.apply_redactions(&options.encrypt(limited)).unwrap();
    let read = PdfFile::parse(&closed.pdf).unwrap();
    assert!(!read.encryption().unwrap().permissions.modify);
    assert!(!all_streams(&closed.pdf).contains("secret"));
}

#[test]
fn signed_documents() {
    let mut source = Source::new("BT /F 10 Tf 50 100 Td (secret) Tj ET", "", "40 90 200 120");
    source.object(1, "<</Type/Catalog/Pages 2 0 R/AcroForm 10 0 R/Perms<</DocMDP 12 0 R>>>>");
    source.object(10, "<</Fields[11 0 R]/SigFlags 3>>");
    let page = "/Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Contents 4 0 R/Resources<</Font<</F 6 0 R>>>>";
    source.object(3, &format!("<<{page}/Annots[5 0 R 11 0 R]>>"));
    source.object(11, "<</Type/Annot/Subtype/Widget/FT/Sig/T(sig)/V 12 0 R/Rect[300 300 350 320]/AP<</N 13 0 R>>>>");
    let signature = "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/adbe.pkcs7.detached/Contents<00>/ByteRange[0 0 0 0]>>";
    source.object(12, signature);
    source.stream(13, "<</Type/XObject/Subtype/Form/BBox[0 0 50 20]>>", b"% signed by someone");
    let error = source.apply_with(&RedactionOptions::new()).unwrap_err();
    assert!(error.message.contains("signed"), "{error}");
    let result = source.apply_with(&RedactionOptions::new().remove_signatures()).unwrap();
    let rest = all_streams(&result.pdf);
    for gone in ["ByteRange", "SigFlags", "Perms", "someone", "secret"] {
        assert!(!rest.contains(gone), "{gone}: {rest}");
    }
    assert!(rest.contains("(sig)"));
}

#[test]
fn what_cannot_be_interpreted_is_an_error() {
    let apply = |source: &Source| source.apply_with(&RedactionOptions::new()).unwrap_err();
    let mut source = Source::new("BT /F 10 Tf 50 100 Td <0041> Tj ET", "", "300 300 310 310");
    source.object(6, "<</Type/Font/Subtype/Type0/BaseFont/X/Encoding 9 0 R/DescendantFonts[7 0 R]>>");
    source.object(7, "<</Type/Font/Subtype/CIDFontType0/BaseFont/X>>");
    source.stream(9, "<</Type/CMap/UseCMap 9 0 R>>", b"");
    assert!(matches!(apply(&source).kind, ErrorKind::LimitExceeded));
    source.object(6, "<</Type/Font/Subtype/Type0/BaseFont/X/Encoding/UniJIS-UTF32-H/DescendantFonts[7 0 R]>>");
    assert!(apply(&source).message.contains("Table 116"));
    let source = Source::new("BT /Missing 10 Tf (x) Tj ET", "", "300 300 310 310");
    assert!(apply(&source).message.contains("not a resource"));
    // No area, no mark, and pages that XFA generates.
    assert!(apply(&Source::new("", "", "10 10 10 10")).message.contains("no area"));
    let mut source = Source::new("", "", "10 10 20 20");
    source.object(1, "<</Type/Catalog/Pages 2 0 R/NeedsRendering true>>");
    assert!(matches!(apply(&source).kind, ErrorKind::Unsupported("Annex K")));
    source.object(1, "<</Type/Catalog/Pages 2 0 R>>").object(5, "<</Type/Annot/Subtype/Text/Rect[1 1 2 2]>>");
    assert!(apply(&source).message.contains("no redaction annotations"));
}

#[test]
fn predefined_cmaps() {
    let descendant = "/Type/Font/Subtype/CIDFontType0/BaseFont/X/DW 1000";
    let shift_jis = |encoding: &str, rect: &str| {
        // Full-width letters of 10 points, and half-width ones of 5.
        let mut source = Source::new("BT /F 10 Tf 50 100 Td <93FA967B413132> Tj ET", "", rect);
        source
            .object(6, &format!("<</Type/Font/Subtype/Type0/BaseFont/X/Encoding {encoding}/DescendantFonts[7 0 R]>>"));
        source.object(
            7,
            &format!("<<{descendant}/CIDSystemInfo<</Registry(Adobe)/Ordering(Japan1)/Supplement 2>>/W[231 600 500]>>"),
        );
        source.stream(
            9,
            "<</Type/CMap/CMapName/My/UseCMap 10 0 R>>",
            b"begincmap 1 begincidchar <41> 265 endcidchar endcmap",
        );
        source.stream(
            10,
            "<</Type/CMap/CMapName/Other/UseCMap/90ms-RKSJ-H>>",
            b"/90ms-RKSJ-H usecmap begincmap endcmap",
        );
        source.apply()
    };
    let result = shift_jis("/90ms-RKSJ-H", "61 95 73 110");
    assert_eq!(page_text(&result), ["本A"], "the characters of the CIDs (9.10.2)");
    assert!(all_streams(&result.pdf).contains("(12) Tj") || all_streams(&result.pdf).contains("[(12)] TJ"));
    // A CMap that is based on another one, which is based on a predefined
    // one, has another letter for the code 41.
    assert_eq!(page_text(&shift_jis("9 0 R", "61 95 73 110")), ["本B"]);
    // Below each other.
    assert_eq!(page_text(&shift_jis("/90ms-RKSJ-V", "45 82 55 89")), ["本"]);
}

#[test]
fn reversed_characters() {
    let (mut doc, mut page) = (DocumentBuilder::new(), PageBuilder::new(Rect::from_size(300.0, 300.0)));
    let font = doc.add_font(LAYOUT).unwrap();
    let text = doc.shape_with(font, "بلا لب", &telchar_fonts::Shaping::default()).unwrap();
    let name = page.add_font(doc.font_object(font).unwrap());
    page.content().begin_text().font(&name, 10.0).move_text(50.0, 100.0).show(&text).end_text();
    let end = 50.0 + text.width(10.0);
    page.add_annotation(&mut doc, Annotation::redaction([Rect::new(48.0, 95.0, end, 110.0)])).unwrap();
    doc.add_page(page).unwrap();
    let pdf = doc.finish().unwrap();
    let result = Document::open(&pdf).unwrap().apply_redactions(&RedactionOptions::new()).unwrap();
    assert_eq!(page_text(&result), ["بلا لب"], "the order of reading (14.8.2.5.3)");
}

#[test]
fn unbalanced_content_is_closed() {
    let text = "Q q BT /F 10 Tf 50 100 Td (a) Tj ET EMC q /P BMC BT /F 10 Tf 50 100 Td (b) Tj";
    let new = content_of(&Source::new(text, "", "300 300 310 310").apply());
    let ops = parse_content(new.as_bytes()).unwrap();
    telchar_document::check_nesting(&ops).unwrap();
}

#[test]
fn embedded_fonts_and_vertical_writing() {
    let (mut doc, mut page) = (DocumentBuilder::new(), PageBuilder::new(Rect::from_size(300.0, 300.0)));
    let font = doc.add_font(INTER).unwrap();
    page.draw_text(&mut doc, font, 12.0, 20.0, 200.0, "Größe geheim Ende").unwrap();
    let width = |doc: &DocumentBuilder, text: &str| doc.measure(font, text, 12.0).unwrap();
    let (from, to) = (20.0 + width(&doc, "Größe "), 20.0 + width(&doc, "Größe geheim"));
    page.add_annotation(&mut doc, Annotation::redaction([Rect::new(from, 196.0, to, 212.0)])).unwrap();
    doc.add_page(page).unwrap();
    let pdf = doc.finish().unwrap();
    let result = Document::open(&pdf).unwrap().apply_redactions(&RedactionOptions::new()).unwrap();
    assert_eq!(page_text(&result), ["geheim"]);

    // Identity-V: glyphs of 10 points below each other, from (100, 200).
    let mut source = Source::new("BT /F 10 Tf 100 200 Td <004100420043> Tj ET", "", "94 181 106 189");
    source.object(
        6,
        "<</Type/Font/Subtype/Type0/BaseFont/X/Encoding/Identity-V/DescendantFonts[7 0 R]/ToUnicode 9 0 R>>",
    );
    source.object(
        7,
        "<</Type/Font/Subtype/CIDFontType0/BaseFont/X/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>\
         /FontDescriptor 8 0 R>>",
    );
    source.object(8, "<</Type/FontDescriptor/FontName/X/Flags 4/Ascent 880/Descent -120/FontBBox[0 -120 1000 880]>>");
    source.stream(
        9,
        "<<>>",
        b"1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <0041> <0043> <0041> endbfrange",
    );
    let result = source.apply();
    assert_eq!(page_text(&result), ["B"]);
    assert!(content_of(&result).contains("1 0 0 1 100 180 Tm"), "{}", content_of(&result));
}

#[test]
fn type_3_fonts() {
    let mut source = Source::new("BT /F 10 Tf 50 100 Td (aba) Tj ET", "", "63 101 67 105");
    source.object(
        6,
        "<</Type/Font/Subtype/Type3/FontBBox[0 0 0 0]/FontMatrix[0.1 0 0 0.1 0 0]/FirstChar 97/LastChar 98\
         /Widths[10 10]/Encoding<</Differences[97/a/b]>>/CharProcs<</a 7 0 R/b 8 0 R>>>>",
    );
    source.stream(7, "<<>>", b"10 0 0 0 8 8 d1 0 0 8 8 re f");
    source.stream(8, "<<>>", b"10 0 0 0 8 8 d1 0 0 8 8 re f");
    let result = source.apply();
    assert_eq!(page_text(&result), ["b"]);
    assert_eq!(shown(&result.pdf, 0), ["a", "a"]);
    // Above the boxes of the glyphs is nothing.
    source.object(5, "<</Type/Annot/Subtype/Redact/Rect[50 108.5 80 112]>>");
    assert!(page_text(&source.apply()).is_empty());
}

/// By an erratum to 9.4.1, `q` and `Q` can be in text objects and also save
/// the text matrices. Programs differ there.
#[test]
fn graphics_states_inside_of_text_objects() {
    let same = "BT /F 20 Tf 1 0 0 1 10 100 Tm q 0.5 g (SECRET) Tj Q 1 0 0 1 10 50 Tm (kept) Tj ET";
    let error = Source::new(same, "", "0 90 200 130").apply_with(&RedactionOptions::new()).unwrap_err();
    assert!(matches!(error.kind, ErrorKind::Unsupported("9.4.1")), "{error}");
    let same = "BT /F 20 Tf 10 100 Td (SECRET) Tj 1 0 0 1 10 50 Tm q 0.5 g Q (kept) Tj ET";
    let result = Source::new(same, "", "0 90 200 130").apply();
    assert_eq!(page_text(&result), ["SECRET"]);
    assert!(content_of(&result).contains("(kept)"), "{}", content_of(&result));
}

/// A font can also come from a graphics state parameter dictionary.
#[test]
fn fonts_from_graphics_states() {
    let content = "BT /G gs 10 100 Td (SECRET) Tj 0 -50 Td (kept) Tj ET";
    let result = Source::new(content, "/ExtGState<</G<</Font[6 0 R 20]>>>>", "0 90 200 130").apply();
    assert_eq!(page_text(&result), ["SECRET"]);
    assert!(content_of(&result).contains("(kept)"));
}

/// A program could show the page of the other file under the mark, even if
/// the proxy has nothing there.
#[test]
fn proxies_of_other_pages() {
    let content = "q /X Do Q q 1 0 0 1 200 0 cm /X Do Q 0 0 5 5 re f";
    let form = "<</Type/XObject/Subtype/Form/BBox[0 0 100 100]/Resources<<>>/Ref<</F(a.pdf)/Page 0>>>>";
    let apply = |area: &str| {
        let mut source = Source::new(content, "/XObject<</X 7 0 R>>", area);
        source.stream(7, form, b"0 0 9 9 re f");
        all_streams(&source.apply().pdf)
    };
    assert_eq!(apply("50 50 60 60").matches("/Ref ").count(), 1, "only the second use keeps the reference");
    assert_eq!(apply("150 50 160 60").matches("/Ref ").count(), 1, "the form is elsewhere");
    let twice = apply("50 50 260 60");
    assert_eq!(twice.matches("/Ref ").count(), 0);
    assert_eq!(twice.matches("0 0 9 9 re").count(), 2, "the content stays, once for each use");
}

/// A form without resources uses those of the page (7.8.3), which therefore
/// have to stay.
#[test]
fn resources_that_only_a_form_uses() {
    let mut source = Source::new("50 90 20 20 re f /X Do", "/XObject<</X 7 0 R>>", "45 85 100 110");
    source.stream(7, "<</Type/XObject/Subtype/Form/BBox[0 0 400 400]>>", b"BT /F 10 Tf 200 200 Td (other) Tj ET");
    let result = source.apply();
    let pdf = Document::open(&result.pdf).unwrap();
    let page = pdf.pages().unwrap().remove(0);
    let resources = pdf.file().resolve(page.dict.get("Resources").unwrap()).unwrap();
    let resources = resources.as_dictionary().unwrap();
    assert!(resources.get_dictionary("Font").is_some_and(|fonts| fonts.contains_key("F")), "{resources:?}");
}

/// Patterns contain the same data at all places, so they go if they were
/// visible under a mark, whatever painted them.
#[test]
fn patterns_under_a_mark() {
    let cell = "<</Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 400 400]/XStep 400/YStep 400\
        /Resources<</Font<</F 6 0 R>>>>>>";
    let mask = "<</Type/XObject/Subtype/Image/ImageMask true/Width 2/Height 1/BitsPerComponent 1>>";
    for (what, painting) in [
        ("a clipped area", "q 50 100 40 20 re W n /Pattern cs /P scn 0 0 400 400 re f Q"),
        ("a glyph", "/Pattern cs /P scn BT /F 100 Tf 50 100 Td (M) Tj ET"),
        ("one of two glyphs", "/Pattern cs /P scn BT /F 100 Tf 50 100 Td (M) Tj 200 200 Td (M) Tj ET"),
        ("one of two areas", "/Pattern cs /P scn 50 100 40 20 re f 210 200 90 90 re f"),
        ("a later area", "/Pattern cs /P scn 210 200 90 90 re f 50 100 40 20 re f"),
        ("a colour that is not used", "/Pattern cs /P scn 50 100 40 20 re f /Pattern CS /P SCN BT /F 9 Tf (x) Tj ET"),
        ("a stencil mask", "/Pattern cs /P scn q 100 0 0 100 50 100 cm /I Do Q"),
    ] {
        let resources = "/Pattern<</P 7 0 R>>/XObject<</I 8 0 R>>";
        let mut source = Source::new(painting, resources, "45 95 200 230");
        source.stream(7, cell, b"BT /F 10 Tf 52 105 Td (secret) Tj ET").stream(8, mask, &[0]);
        assert!(!all_streams(&source.apply().pdf).contains("secret"), "{what}");
    }
}

/// What another cell shows outside of the marks stays, and nothing else, even
/// if a cell is within the limits of the path.
#[test]
fn cells_that_are_partly_visible() {
    let cell =
        "<</Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 50 50]/XStep 50/YStep 50/Resources<<>>>>";
    for (painting, stays) in [
        ("20 0 60 50 re f", true),
        ("20 0 m 50 20 l 80 0 l 80 50 l 20 50 l f", true),
        ("20 0 m 80 0 l 80 50 l 20 50 l 50 25 l f", false),
        ("10 0 80 50 re W n 20 0 60 50 re f", true),
        ("20 0 60 50 re 0 60 9 40 re f", true),
        ("78 0 20 50 re 0 60 9 40 re f", false),
        ("0 0 9 50 re 0 0 200 200 re W n 78 0 20 50 re f", false),
        ("20 0 9 50 re 78 0 20 50 re W n 0 0 100 100 re f", false),
    ] {
        let mut source = Source::new(&format!("/Pattern cs /P scn {painting}"), "/Pattern<</P 7 0 R>>", "75 0 130 50");
        source.stream(7, cell, b"32 27 10 11 re f");
        assert_eq!(all_streams(&source.apply().pdf).contains("32 27 10 11 re"), stays, "{painting}");
    }
}

/// Viewers show an appearance in the rectangle, also if `QuadPoints` are
/// somewhere else.
#[test]
fn annotations_with_areas_elsewhere() {
    for (quads, left) in [("300 310 310 310 300 300 310 300", false), ("10 60 60 60 10 40 60 40", true)] {
        let mut source = Source::new("", "", "10 10 30 30");
        let page = "/Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Contents 4 0 R/Annots[5 0 R 7 0 R]";
        source.object(3, &format!("<<{page}/Resources<<>>>>"));
        let kind = "/Type/Annot/Subtype/Highlight/Contents(secret)";
        source.object(7, &format!("<<{kind}/Rect[10 10 60 60]/QuadPoints[{quads}]>>"));
        assert_eq!(all_streams(&source.apply().pdf).contains("secret"), left, "{quads}");
    }
}

/// Wide outlines of glyphs can reach into a mark.
#[test]
fn text_with_wide_outlines() {
    for (width, left) in [("0.3", 1), ("16", 0)] {
        let content = format!("{width} w 1 Tr BT /F 20 Tf 50 100 Td (a) Tj ET");
        let source = Source::new(&content, "", "45 120 100 130");
        assert_eq!(shown(&source.apply().pdf, 0).len(), left, "{width}");
    }
}

/// Soft masks and fonts of graphics states depend on what is around them.
#[test]
fn graphics_states_that_inherit() {
    let resources = "/ExtGState<</S <</SMask<</S/Luminosity/G 8 0 R>>>>/T <</Font[9 0 R 10]>>>>/Pattern<</P 7 0 R>>\
        /XObject<</X 11 0 R>>";
    let mut source = Source::new("/Pattern cs /P scn /S gs /T gs BT 200 200 Td (a) Tj ET", resources, "0 0 10 10");
    source.stream(7, "<</PatternType 1/PaintType 1/TilingType 1/BBox[0 0 5 5]/XStep 5/YStep 5>>", b"1 1 2 2 re f");
    source.stream(8, "<</Subtype/Form/BBox[0 0 400 400]>>", b"100 100 200 200 re f");
    let font = "/Type/Font/Subtype/Type3/FontBBox[0 0 1 1]/FontMatrix[1 0 0 1 0 0]/FirstChar 97/LastChar 97/Widths[1]";
    source.object(9, &format!("<<{font}/Encoding<</Differences[97/a]>>/CharProcs<</a 10 0 R>>>>"));
    source.stream(10, "<<>>", b"1 0 d0 /X Do");
    source.stream(11, "<</Subtype/Form/BBox[0 0 1 1]>>", b"0 0 0.123 1 re f");
    let result = source.apply().pdf;
    let content = content(&result, 0);
    assert!(content.find("scn").unwrap() < content.find("/S gs").unwrap(), "{content}");
    assert!(all_streams(&result).contains("0.123"), "{content}");
}

/// The value of a field that is also on another page stays, which the report
/// has to say.
#[test]
fn values_of_fields_on_two_pages() {
    let mut source = Source::new("", "", "0 0 100 100");
    source.object(1, "<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[10 0 R]/DA(/F 10 Tf)>>>>");
    source.object(2, "<</Type/Pages/Kids[3 0 R 8 0 R]/Count 2>>");
    source.object(3, "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Annots[5 0 R 11 0 R]>>");
    source.object(8, "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Annots[12 0 R]>>");
    source.object(10, "<</FT/Tx/T(name)/V(topsecret)/Kids[11 0 R 12 0 R]>>");
    source.object(11, "<</Type/Annot/Subtype/Widget/Parent 10 0 R/Rect[10 10 50 20]/P 3 0 R>>");
    source.object(12, "<</Type/Annot/Subtype/Widget/Parent 10 0 R/Rect[10 10 50 20]/P 8 0 R>>");
    let result = source.apply();
    assert!(all_streams(&result.pdf).contains("topsecret"));
    let traces = &result.report.traces;
    assert!(traces.iter().any(|t| format!("{t:?}").contains("AcroForm.Fields.V")), "{traces:?}");
}

/// Attributes that repeat the text of a cell (Table 384).
#[test]
fn attributes_with_text() {
    let mut source = Source::new("/TH <</MCID 0>> BDC BT /F 10 Tf 50 100 Td (secret) Tj ET EMC", "", "45 95 100 110");
    source.object(1, "<</Type/Catalog/Pages 2 0 R/MarkInfo<</Marked true>>/StructTreeRoot 7 0 R>>");
    let page = "/Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Contents 4 0 R/Annots[5 0 R]/StructParents 0";
    source.object(3, &format!("<<{page}/Resources<</Font<</F 6 0 R>>>>>>"));
    source.object(7, "<</Type/StructTreeRoot/K 8 0 R/ParentTree<</Nums[0[8 0 R]]>>>>");
    source.object(8, "<</Type/StructElem/S/TH/P 7 0 R/Pg 3 0 R/K 0/A[9 0 R<</O/Table/Summary(secr)>>]>>");
    source.object(9, "<</O/Table/Short(secr)/Scope/Row>>");
    let all = all_streams(&source.apply().pdf);
    assert!(!all.contains("(secr") && all.contains("/Scope /Row"), "{all}");
}

/// Numbers at the end of their range, and small files that take much work.
#[test]
fn hostile_files() {
    let font = |simple: &str, descendant: &str| {
        let mut source = Source::new("BT /F 10 Tf 50 100 Td <0001> Tj ET", "", "45 95 100 110");
        source.object(6, simple);
        source.object(7, descendant);
        source.object(8, "<</Type/FontDescriptor/FontName/X/Flags 4/FontBBox[0 0 1 1]/Ascent 900/Descent -200>>");
        source
    };
    let cid = |encoding: &str, widths: &str| {
        let info = "/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>/FontDescriptor 8 0 R";
        font(
            &format!("<</Type/Font/Subtype/Type0/BaseFont/X/Encoding/{encoding}/DescendantFonts[7 0 R]>>"),
            &format!("<</Type/Font/Subtype/CIDFontType2/BaseFont/X{info}{widths}>>"),
        )
    };
    let options = RedactionOptions::new();
    let last = "9223372036854775807[1 2 3 1 2 3]";
    for source in [
        cid("Identity-V", &format!("/W2[{last}]")),
        cid("Identity-H", &format!("/W[{last}]")),
        cid("Identity-V", "/W2[0 -9223372036854775808 1 2 3]"),
        cid("Identity-H", "/W[5 -9223372036854775808 500]"),
        font("<</Type/Font/Subtype/TrueType/BaseFont/X/FirstChar -9223372036854775808/Widths[500]>>", "null"),
    ] {
        let _ = source.apply_with(&options);
    }
    assert!(cid("Identity-H", &format!("/W[{}]", "0 65535 5 ".repeat(20_000))).apply_with(&options).is_err());

    // Each form shows the next one twice.
    let mut source = Source::new("/X Do", "/XObject<</X 10 0 R>>", "45 95 100 110");
    for i in 10..34 {
        let next = i + 1;
        let dict = format!("<</Subtype/Form/BBox[0 0 400 400]/Resources<</XObject<</X {next} 0 R>>>>>>");
        source.stream(i, &dict, format!("{} /X Do /X Do", " ".repeat(3000)).as_bytes());
    }
    source.stream(34, "<</Subtype/Form/BBox[0 0 400 400]>>", b" ");
    assert_eq!(source.apply_with(&options).unwrap_err().kind, ErrorKind::LimitExceeded);
}

/// Without any stated box, what a Type 3 glyph paints can be far away from
/// its current point (Table 110: a FontBBox of zeros says nothing).
#[test]
fn type_3_glyphs_without_boxes() {
    for glyph in [
        "500 0 d0 1000 1000 500 500 re f",
        "500 0 d0 q 500 0 0 500 1000 1000 cm BI /W 1 /H 1 /IM true ID 0 EI Q",
        "500 0 d0 BT /F 500 Tf 1000 1000 Td (secret) Tj ET",
    ] {
        let mut source = Source::new("BT /F 10 Tf 50 50 Td (a) Tj 0 100 Td (a) Tj ET", "", "58 58 64 64");
        let font =
            "/Type/Font/Subtype/Type3/FontMatrix[0.001 0 0 0.001 0 0]/FontBBox[0 0 0 0]/FirstChar 97/LastChar 97";
        let rest = "/Widths[500]/Encoding<</Differences[97/a]>>/CharProcs<</a 7 0 R>>/Resources<</Font<</F 8 0 R>>>>";
        source.object(6, &format!("<<{font}{rest}>>")).stream(7, "<<>>", glyph.as_bytes());
        source.object(8, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>");
        assert_eq!(shown(&source.apply().pdf, 0), ["a"], "{glyph}");
    }
}

/// A form begins with the colours of the content that shows it (8.10.1).
#[test]
fn forms_that_inherit_patterns() {
    let cell = "<</Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 400 400]/XStep 400/YStep 400\
        /Resources<</Font<</F 6 0 R>>>>>>";
    for form in ["50 100 40 20 re f", "BT /F 100 Tf 50 100 Td (M) Tj ET", "/Y Do"] {
        let resources = "/Pattern<</P 7 0 R>>/XObject<</X 8 0 R>>";
        let mut source = Source::new("/Pattern cs /P scn /X Do", resources, "45 95 200 230");
        source.stream(7, cell, b"BT /F 10 Tf 52 105 Td (secret) Tj ET");
        let own = "/Resources<</Font<</F 6 0 R>>/XObject<</Y 9 0 R>>>>";
        source.stream(8, &format!("<</Subtype/Form/BBox[0 0 400 400]{own}>>"), form.as_bytes());
        source.stream(9, "<</Subtype/Form/BBox[0 0 400 400]>>", b"50 100 40 20 re f");
        assert!(!all_streams(&source.apply().pdf).contains("secret"), "{form}");
    }
}

/// It counts what a form paints with a pattern, not how large the form is.
#[test]
fn forms_that_paint_a_small_part() {
    let resources = "/Pattern<</P 7 0 R>>/XObject<</X 8 0 R>>";
    let form = "<</Subtype/Form/BBox[0 0 900 900]/Resources<<>>>>";
    let cell = "<</Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 400 400]/XStep 400/YStep 400\
        /Resources<</Font<</F 6 0 R>>>>>>";
    let text = b"BT /F 10 Tf 52 105 Td (secret) Tj 200 200 Td (public) Tj ET";
    for content in ["50 100 40 20 re f", "50 100 40 20 re f 240 300 90 40 re f"] {
        let mut source = Source::new("/Pattern cs /P scn /X Do", resources, "45 95 200 230");
        source.stream(7, cell, text).stream(8, form, content.as_bytes());
        let found = all_streams(&source.apply().pdf);
        assert!(!found.contains("secret") && found.contains("public"), "{content}");
        // The form is not marked at all.
        source.object(5, "<</Type/Annot/Subtype/Redact/Rect[0 0 9 9]>>");
        assert!(all_streams(&source.apply().pdf).contains("secret"));
    }

    // A mesh can contain anything, and goes as a whole.
    let mut source = Source::new("/Pattern cs /P scn /X Do", resources, "45 95 200 230");
    source.object(7, "<</PatternType 2/Shading 9 0 R>>");
    let mesh = "<</ShadingType 4/ColorSpace/DeviceGray/BitsPerCoordinate 8/BitsPerComponent 8/BitsPerFlag 8\
        /Decode[0 400 0 400 0 1]>>";
    source.stream(8, form, b"50 100 40 20 re f 240 300 90 40 re f").stream(9, mesh, b"a secret mesh");
    let result = source.apply();
    assert!(!all_streams(&result.pdf).contains("secret") && content(&result.pdf, 0).contains(" Do"));
}

/// The glyphs of Type 3 fonts can be whole words or pictures.
#[test]
fn removed_glyphs_of_type_3_fonts() {
    let font = |resources: &str| {
        format!(
            "<</Type/Font/Subtype/Type3/FontBBox[0 0 10 10]/FontMatrix[0.1 0 0 0.1 0 0]/FirstChar 97/LastChar 98\
             /Widths[10 10]/Encoding<</Differences[97/a/b]>>/CharProcs<</a 7 0 R/b 8 0 R>>{resources}>>"
        )
    };
    let lists = "/Font<</F 10 0 R>>/XObject<</I 9 0 R>>";
    for (own, page) in [(format!("/Resources<<{lists}>>"), "/XObject<<>>"), (String::new(), "/XObject<</I 9 0 R>>")] {
        let mut source = Source::new("BT /F 10 Tf 50 100 Td (ab) Tj ET", page, "61 101 69 105");
        source.object(6, &font(&own));
        source.object(10, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>");
        source.stream(7, "<<>>", b"10 0 d0 0 0 8 8 re f % public");
        source.stream(8, "<<>>", b"10 0 d0 /I Do BT /F 1 Tf (secret) Tj ET");
        let image = "<</Subtype/Image/Width 4/Height 2/BitsPerComponent 8/ColorSpace/DeviceGray>>";
        source.stream(9, image, b"a secret");
        let found = all_streams(&source.apply().pdf);
        assert!(!found.contains("secret") && found.contains("public"), "{own}");

        // Another page still shows it.
        source.object(2, "<</Type/Pages/Kids[3 0 R 11 0 R]/Count 2>>");
        let other = format!("/MediaBox[0 0 400 400]/Contents 12 0 R/Resources<</Font<</F 6 0 R>>{page}>>");
        source.object(11, &format!("<</Type/Page/Parent 2 0 R{other}>>"));
        source.stream(12, "<<>>", b"BT /F 10 Tf 50 100 Td (b) Tj ET");
        let found = all_streams(&source.apply().pdf);
        assert!(found.contains("(secret)") && found.contains("a secret"), "{own}");
    }
}

/// Removed text can also be in a pattern of another page.
#[test]
fn traces_in_patterns() {
    let mut source = Source::new("BT /F 10 Tf 50 100 Td (secret) Tj ET", "", "45 95 200 130");
    source.object(2, "<</Type/Pages/Kids[3 0 R 7 0 R]/Count 2>>");
    let resources = "/Resources<</Pattern<</P 9 0 R>>/XObject<</X 10 0 R>>>>";
    source.object(7, &format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 400]/Contents 8 0 R{resources}>>"));
    source.stream(
        9,
        "<</PatternType 1/PaintType 1/TilingType 1/BBox[0 0 50 50]/XStep 50/YStep 50/Resources<</Font<</F 6 0 R>>>>>>",
        b"BT /F 10 Tf (secret) Tj ET",
    );
    source.stream(10, "<</Subtype/Form/BBox[0 0 99 99]/Resources<<>>>>", b"0 0 9 9 re f");
    for content in ["/Pattern cs /P scn 0 0 90 90 re f", "/Pattern cs /P scn /X Do"] {
        source.stream(8, "<<>>", content.as_bytes());
        let traces = source.apply().report.traces;
        assert_eq!(traces.iter().map(|t| t.place.as_str()).collect::<Vec<_>>(), ["page 2"], "{content}");
    }
}

/// A pattern in a cell is only visible where the cell is.
#[test]
fn patterns_in_cells_that_are_partly_visible() {
    let resources = "/Pattern<</P 7 0 R>>";
    let mut source = Source::new("/Pattern cs /P scn 50 110 200 100 re f", resources, "0 80 145 160");
    let pattern = "/PatternType 1/PaintType 1/TilingType 1";
    let outer = format!("<<{pattern}/BBox[0 0 300 300]/XStep 300/YStep 300/Resources<</Pattern<</Q 8 0 R>>>>>>");
    let inner = format!("<<{pattern}/BBox[0 0 30 30]/XStep 30/YStep 30/Resources<</Font<</F 6 0 R>>>>>>");
    source.stream(8, &inner, b"BT /F 6 Tf 4 10 Td (secret) Tj ET");
    // Below 110 the outer pattern is not painted, but above 160 it is.
    for (area, stays) in [("60 30 60 120", false), ("60 30 60 170", true)] {
        source.stream(7, &outer, format!("/Pattern cs /Q scn {area} re f").as_bytes());
        assert_eq!(all_streams(&source.apply().pdf).contains("secret"), stays, "{area}");
    }
}
