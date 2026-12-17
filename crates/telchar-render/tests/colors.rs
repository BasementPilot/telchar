#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! What colours mean on a page (ISO 32000-2 8.6.5, 10.3, 14.11.5). How exact
//! the conversion itself is: `tools/verify_profiles.py`.

use telchar_document::{
    Document, DocumentBuilder, FillRule, IccProfile, OutputIntent, OutputIntentSubtype, PageBuilder, Rect,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_render::{Preview, RenderOptions, Rendering, Size, render_page, render_unwritten};
use telchar_syntax::{ErrorKind, IndirectBody, Object, ObjectId, Stream, parse_object};

const CMYK: &[u8] = include_bytes!("../../../tests/fixtures/icc/TelcharTestCMYK.icc");
/// Objects that all files have: the content is number 4.
const PROFILE: &str = "[/ICCBased 5 0 R]";

fn plain() -> RenderOptions {
    RenderOptions { size: Size::Scale(1.0), ..RenderOptions::default() }
}

/// A page of 20 x 10 units. Number 5 is the CMYK profile, 6 an output intent
/// with it, 7 and 8 the same for sRGB; `others` begin at number 9.
fn file(catalog: &str, page: &str, content: &[u8], others: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = FileWriter::new(Version { major: 2, minor: 0 });
    let srgb = IccProfile::srgb().unwrap();
    let page = format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 20 10]/Contents 4 0 R{page}>>");
    let catalog = format!("<</Type/Catalog/Pages 2 0 R{catalog}>>");
    let intent = |profile: u32| {
        format!("<</S/GTS_PDFX/OutputConditionIdentifier(Custom)/Info(Test)/DestOutputProfile {profile} 0 R>>")
    };
    let (press, screen) = (intent(5), intent(7));
    let first: [(&str, Option<&[u8]>); 8] = [
        (&catalog, None),
        ("<</Type/Pages/Kids[3 0 R]/Count 1/Resources<<>>>>", None),
        (&page, None),
        ("<<>>", Some(content)),
        ("<</N 4>>", Some(CMYK)),
        (&press, None),
        ("<</N 3>>", Some(srgb.data())),
        (&screen, None),
    ];
    for (source, data) in first.into_iter().chain(others.iter().map(|(source, data)| (*source, Some(*data)))) {
        let body: IndirectBody = match (parse_object(source.as_bytes()).unwrap(), data) {
            (Object::Dictionary(dict), Some(data)) => Stream::new(dict, data.to_vec()).into(),
            (object, _) => object.into(),
        };
        out.add(body);
    }
    out.write(&TrailerInfo { root: ObjectId { number: 1, generation: 0 }, info: None }).unwrap()
}

fn drawn(bytes: &[u8], options: &RenderOptions) -> Rendering {
    let doc = Document::open(bytes).unwrap();
    render_page(&doc, &doc.pages().unwrap()[0], options).unwrap()
}

/// The colour of a page that is filled after these operators, and which the
/// conversion has no doubts about.
fn color(catalog: &str, resources: &str, operators: &str) -> [u8; 4] {
    let content = format!("{operators} 0 0 20 10 re f");
    let bytes = file(catalog, &format!("/Resources<<{resources}>>"), content.as_bytes(), &[]);
    let picture = drawn(&bytes, &plain());
    assert!(picture.warnings.is_empty(), "{operators}: {:?}", picture.warnings);
    picture.pixel(5, 5)
}

fn spaces(entries: &str) -> String {
    format!("/ColorSpace<<{entries}>>")
}

#[test]
fn profiles_change_colors() {
    let cs = spaces(&format!("/P {PROFILE}/S[/ICCBased 7 0 R]"));
    let ink = color("", &cs, "/P cs 1 0 0 0 scn");
    assert_ne!(ink, color("", "", "1 0 0 0 k"));
    // No cyan ink is as bright as light of green and blue.
    assert!(ink[0] < 60 && (110..200).contains(&ink[1]) && ink[2] > 170, "{ink:?}");
    assert_eq!(color("", &cs, "/S cs 0.2 0.4 0.6 sc"), [51, 102, 153, 255]);
}

#[test]
fn output_intents_14_11_5() {
    let ink = color("", &spaces(&format!("/P {PROFILE}")), "/P cs 0 1 0 0.2 scn");
    let simple = color("", "", "0 1 0 0.2 k");
    assert_eq!(color("/OutputIntents[6 0 R]", "", "0 1 0 0.2 k"), ink);
    // Each profile is for the colours with as many components.
    assert_eq!(color("/OutputIntents[8 0 R]", "", "0 1 0 0.2 k"), simple);
    assert_eq!(color("/OutputIntents[8 0 R 6 0 R]", "", "0 1 0 0.2 k"), ink);
    assert_eq!(color("/OutputIntents[6 0 R]", "", "0.2 0.4 0.6 rg"), [51, 102, 153, 255]);

    let content = b"0 1 0 0.2 k 0 0 20 10 re f";
    let of_page = |entry: &str| drawn(&file("/OutputIntents[6 0 R]", entry, content, &[]), &plain()).pixel(5, 5);
    assert_eq!(of_page("/OutputIntents[6 0 R]"), ink);
    // Those of a page replace those of the document.
    assert_eq!(of_page("/OutputIntents[8 0 R]"), simple);
}

#[test]
fn default_color_spaces_8_6_5_6() {
    let default = spaces(&format!("/DefaultCMYK {PROFILE}/I[/Indexed/DeviceCMYK 1<0000000000FF0033>]"));
    let ink = color("", &spaces(&format!("/P {PROFILE}")), "/P cs 0 1 0 0.2 scn");
    for operators in ["0 1 0 0.2 k", "/DeviceCMYK cs 0 1 0 0.2 sc", "/I cs 1 sc"] {
        assert_eq!(color("", &default, operators), ink, "{operators}");
        // They come before the output intents.
        assert_eq!(color("/OutputIntents[8 0 R]", &default, operators), ink, "{operators}");
    }
    // Forms with their own resources have their own defaults.
    let form = b"0 1 0 0.2 k 0 0 10 10 re f".as_slice();
    let image = "<</Subtype/Image/Width 1/Height 1/ColorSpace/DeviceCMYK/BitsPerComponent 8>>";
    let own = format!("<</Subtype/Form/BBox[0 0 20 10]/Resources<<{default}>>>>");
    let others = [(own.as_str(), form), (image, [0, 255, 0, 51].as_slice())];
    let page = |spaces: &str| format!("/Resources<<{spaces}/XObject<</F 9 0 R/I 10 0 R>>>>");
    let content = b"/F Do q 5 0 0 10 10 0 cm /I Do Q 0 1 0 0.2 k 15 0 5 10 re f";
    let colors = |spaces: &str| {
        let picture = drawn(&file("", &page(spaces), content, &others), &plain());
        assert!(picture.warnings.is_empty(), "{:?}", picture.warnings);
        [5, 12, 17].map(|x| picture.pixel(x, 5))
    };
    let simple = color("", "", "0 1 0 0.2 k");
    assert_eq!(colors(""), [ink, simple, simple]);
    assert_eq!(colors(&default), [ink; 3]);
    let inline = b"q 20 0 0 10 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /CMYK ID \x00\xFF\x00\x33 EI Q";
    let picture = drawn(&file("", &format!("/Resources<<{default}>>"), inline, &[]), &plain());
    assert_eq!(picture.pixel(5, 5), ink);

    for wrong in ["/Lab<</WhitePoint[1 1 1]>>", "/ICCBased 7 0 R"] {
        let resources = format!("/Resources<</ColorSpace<</DefaultCMYK[{wrong}]>>>>");
        let picture = drawn(&file("", &resources, b"0 1 0 0.2 k 0 0 20 10 re f", &[]), &plain());
        assert_eq!(picture.pixel(5, 5), simple);
        assert_eq!(picture.warnings[0].clause, "8.6.5.6");
    }
}

#[test]
fn rendering_intents_8_6_5_8() {
    let resources = format!(
        "{}/ExtGState<</A<</RI/AbsoluteColorimetric>>/R<</RI/RelativeColorimetric>>/U<</RI/Unknown>>>>",
        spaces(&format!("/P {PROFILE}"))
    );
    let paper = |operators: &str| color("", &resources, operators);
    let white = [255; 4];
    let absolute = paper("/AbsoluteColorimetric ri /P cs 0 0 0 0 scn");
    assert!(absolute[0] < 250, "{absolute:?}");
    assert_eq!(paper("/P cs 0 0 0 0 scn"), white);
    // It also changes the colour that is current already.
    assert_eq!(paper("/P cs 0 0 0 0 scn /AbsoluteColorimetric ri"), absolute);
    assert_eq!(paper("/P cs 0 0 0 0 scn /A gs"), absolute);
    assert_eq!(paper("/A gs /P cs 0 0 0 0 scn /R gs"), white);
    assert_eq!(paper("/A gs /P cs 0 0 0 0 scn /U gs"), white);
    assert_eq!(paper("q /A gs Q /P cs 0 0 0 0 scn"), white);

    let image = |intent: &str, operators: &str| {
        let dict = format!("<</Subtype/Image/Width 1/Height 1/ColorSpace {PROFILE}/BitsPerComponent 8{intent}>>");
        let content = format!("{operators} 20 0 0 10 0 0 cm /I Do");
        let page = "/Resources<</XObject<</I 9 0 R>>>>";
        drawn(&file("", page, content.as_bytes(), &[(&dict, &[0; 4])]), &plain()).pixel(5, 5)
    };
    assert_eq!(image("", ""), white);
    assert_eq!(image("", "/AbsoluteColorimetric ri"), absolute);
    assert_eq!(image("/Intent/AbsoluteColorimetric", ""), absolute);
    assert_eq!(image("/Intent/RelativeColorimetric", "/AbsoluteColorimetric ri"), white);
}

#[test]
fn black_point_compensation_8_6_5_9() {
    let resources = format!(
        "{}/ExtGState<</N<</UseBlackPtComp/ON>>/F<</UseBlackPtComp/OFF>>/D<</UseBlackPtComp/Default>>>>",
        spaces(&format!("/P {PROFILE}"))
    );
    let black = |operators: &str| color("", &resources, &format!("/P cs 0.8 0.7 0.6 0.95 scn {operators}"))[1];
    let (on, off) = (black("/N gs"), black("/F gs"));
    assert!(on < off, "{on} {off}");
    assert_eq!((black(""), black("/D gs"), black("/F gs /N gs")), (on, on, on));
    // There is none with this intent.
    assert_eq!(black("/AbsoluteColorimetric ri /N gs"), black("/AbsoluteColorimetric ri /F gs"));
}

#[test]
fn profiles_that_cannot_be_used() {
    let simple = color("", "", "0 1 0 0.2 k");
    let mut version_5 = CMYK.to_vec();
    version_5[8] = 5;
    // The signature of A2B0, and of the other tables.
    let mut without_tables = CMYK.to_vec();
    let count = u32::from_be_bytes(CMYK[128..132].try_into().unwrap()) as usize;
    for entry in
        without_tables[132..132 + 12 * count].as_chunks_mut::<12>().0.iter_mut().filter(|e| e.starts_with(b"A2B"))
    {
        entry[0] = b'x';
    }
    for data in [&version_5, &without_tables, &CMYK[..300].to_vec()] {
        for (entries, expected) in [
            ("<</N 4>>", simple),
            // Table 65: the alternate space is for programs like this one.
            ("<</N 4/Alternate[/Separation/Spot/DeviceRGB<</FunctionType 4>>]>>", simple),
            ("<</N 4/Alternate[/DeviceN[/A/B/C/D]/DeviceRGB 10 0 R]>>", [0, 255, 0, 255]),
        ] {
            let others = [
                (entries, data.as_slice()),
                (
                    "<</FunctionType 4/Domain[0 1 0 1 0 1 0 1]/Range[0 1 0 1 0 1]>>",
                    b"{pop pop pop pop 0 1 0}".as_slice(),
                ),
                (
                    "<</Subtype/Image/Width 1/Height 1/ColorSpace[/ICCBased 9 0 R]/BitsPerComponent 8>>",
                    [0, 255, 0, 51].as_slice(),
                ),
            ];
            let page = "/Resources<</ColorSpace<</P[/ICCBased 9 0 R]>>/XObject<</I 11 0 R>>>>";
            let content = b"/P cs 0 1 0 0.2 scn 0 0 10 10 re f 10 0 0 10 10 0 cm /I Do";
            let picture = drawn(&file("", page, content, &others), &plain());
            assert_eq!(picture.pixel(5, 5), expected, "{entries}");
            assert!(picture.warnings.iter().any(|w| w.clause == "8.6.5.5"), "{:?}", picture.warnings);
        }
    }
}

#[test]
fn the_profile_of_the_caller() {
    let ink = color("", &spaces(&format!("/P {PROFILE}")), "/P cs 0 1 0 0.2 scn");
    let simple = color("", "", "0 1 0 0.2 k");
    let profile = IccProfile::parse(CMYK).unwrap();
    let with = RenderOptions { cmyk_profile: Some(profile), ..plain() };
    let content = b"0 1 0 0.2 k 0 0 20 10 re f 0 1 0 0.2 k";
    let bytes = file("", "", content, &[]);
    assert_eq!(drawn(&bytes, &with).pixel(5, 5), ink);
    // Pictures that follow a page change with it.
    let doc = Document::open(&bytes).unwrap();
    let page = &doc.pages().unwrap()[0];
    let mut preview = Preview::new(plain());
    for (options, expected, areas) in [(plain(), simple, 1), (with.clone(), ink, 1), (with, ink, 0)] {
        if areas > 0 {
            preview.set_options(options);
        }
        assert_eq!(preview.draw_page(&doc, page).unwrap().len(), areas);
        assert_eq!(preview.picture().pixel(5, 5), expected);
    }
    let wrong = RenderOptions { cmyk_profile: Some(IccProfile::srgb().unwrap()), ..plain() };
    assert_eq!(render_page(&doc, page, &wrong).unwrap_err().kind, ErrorKind::OutOfRange);
}

#[test]
fn unwritten_pages_have_output_intents() {
    let profile = IccProfile::parse(CMYK).unwrap();
    let intent = |profile: IccProfile| OutputIntent {
        info: Some("Test".into()),
        profile: Some(profile),
        ..OutputIntent::new(OutputIntentSubtype::PdfX, "Custom")
    };
    let ink = color("", &spaces(&format!("/P {PROFILE}")), "/P cs 0 1 0 0.2 scn");
    let mut doc = DocumentBuilder::new();
    let area = Rect::new(0.0, 0.0, 20.0, 10.0);
    let mut page = PageBuilder::new(area);
    page.content().fill_cmyk(0.0, 1.0, 0.0, 0.2).rectangle(area).fill(FillRule::NonZero);
    let simple = render_unwritten(&doc, &page, &plain()).unwrap().pixel(5, 5);
    assert_ne!(simple, ink);
    let id = doc.create_output_intent(&intent(profile.clone())).unwrap();
    let mut own = page.clone();
    own.add_output_intent(id);
    assert_eq!(render_unwritten(&doc, &own, &plain()).unwrap().pixel(5, 5), ink);
    assert_eq!(render_unwritten(&doc, &page, &plain()).unwrap().pixel(5, 5), simple);
    doc.add_output_intent(&intent(profile)).unwrap();
    assert_eq!(render_unwritten(&doc, &page, &plain()).unwrap().pixel(5, 5), ink);
}
