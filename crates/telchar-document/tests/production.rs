//! Colour spaces as they are read back, output intents, separations and
//! printer's marks (ISO 32000-2 8.6, 14.11.3 to 14.11.6).
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_document::{
    Annotation, AnnotationKind, ColorSpace, DeviceN, DeviceNAttributes, Document, DocumentBuilder, FormBuilder,
    Function, IccProfile, MarkDetails, Metadata, MixingHints, OutputIntent, OutputIntentSubtype, PageBuilder,
    ProfileReference, Rect, Separation, SpectralData, ToneCurve, Trapped, WHITE_D50,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{ErrorKind, IndirectBody, Name, Object, ObjectId, Stream, parse_object};

const XMP: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
    xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"/></x:xmpmeta>";

fn id(number: u32) -> ObjectId {
    ObjectId::new(number, 0).unwrap()
}

fn object(source: &str) -> Object {
    parse_object(source.as_bytes()).unwrap()
}

/// A file with one page, and more entries and objects from number 10 on.
fn file(catalog: &str, page: &str, info: Option<&str>, objects: &[(&str, &[u8])]) -> Vec<u8> {
    let mut file = FileWriter::new(Version::PDF_2_0);
    (0..9 + objects.len()).for_each(|_| {
        file.reserve();
    });
    file.set(id(1), object(&format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"))).unwrap();
    file.set(id(2), object("<</Type/Pages/Kids[3 0 R]/Count 1>>")).unwrap();
    file.set(id(3), object(&format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<<>>{page}>>"))).unwrap();
    (4..10).for_each(|n| file.set(id(n), Object::Null).unwrap());
    if let Some(info) = info {
        file.set(id(4), object(info)).unwrap();
    }
    for (number, (source, data)) in (10..).zip(objects) {
        let body: IndirectBody = match object(source) {
            Object::Dictionary(d) if !data.is_empty() => Stream::new(d, data.to_vec()).into(),
            other => other.into(),
        };
        file.set(id(number), body).unwrap();
    }
    file.write(&TrailerInfo { root: id(1), info: info.map(|_| id(4)) }).unwrap()
}

fn messages(pdf: &[u8]) -> Vec<String> {
    Document::open(pdf).unwrap().check().into_iter().map(|d| format!("{} {}", d.clause, d.message)).collect()
}

/// Writes a space and reads it back.
fn round_trip(space: &ColorSpace) -> (Vec<u8>, ColorSpace) {
    let mut doc = DocumentBuilder::new();
    let written = doc.add_color_space(space).unwrap();
    let mut page = PageBuilder::new(Rect::a4());
    page.resources().add_color_space(&written);
    doc.add_page(page).unwrap();
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![], "{space:?}");
    let resources = read.pages().unwrap()[0].resources.clone();
    let (_, entry) = resources.get_dictionary("ColorSpace").unwrap().iter().next().unwrap();
    let space = read.color_space(entry).unwrap();
    (pdf, space)
}

fn cmyk_spot(name: &str, full: [f64; 4]) -> ColorSpace {
    ColorSpace::spot(name, ColorSpace::DeviceCmyk, &full).unwrap()
}

fn nchannel() -> ColorSpace {
    let name = |n: &str| Name::new(n).unwrap();
    ColorSpace::DeviceN(Box::new(DeviceN {
        names: vec![name("Cyan"), name("Orange")],
        alternate: ColorSpace::DeviceCmyk,
        // c, o -> c, 0.5 o, o, 0
        tint: Function::calculator(&[[0.0, 1.0]; 2], &[[0.0, 1.0]; 4], "{dup 0.5 mul exch 0}").unwrap(),
        attributes: Some(DeviceNAttributes {
            nchannel: true,
            colorants: vec![cmyk_spot("Orange", [0.0, 0.5, 1.0, 0.0])],
            process: Some((ColorSpace::DeviceCmyk, ["Cyan", "Magenta", "Yellow", "Black"].map(name).to_vec())),
            mixing_hints: Some(MixingHints {
                solidities: vec![(name("Orange"), 0.75), (name("Default"), 0.0)],
                printing_order: vec![name("Cyan"), name("Orange")],
                dot_gain: vec![(
                    name("Default"),
                    Function::Exponential { domain: [0.0, 1.0], c0: vec![0.0], c1: vec![1.0], n: 0.8, range: None },
                )],
            }),
        }),
    }))
}

#[test]
fn all_colour_spaces_are_read_back() {
    let profile = IccProfile::srgb().unwrap();
    let indexed = |length: usize| ColorSpace::Indexed {
        base: Box::new(ColorSpace::DeviceRgb),
        lookup: (0..3 * length).map(|i| (i * 7 % 251) as u8).collect(),
    };
    let spaces = [
        ColorSpace::cal_gray(WHITE_D50, 1.0),
        ColorSpace::cal_gray(WHITE_D50, 2.2),
        ColorSpace::CalRgb {
            white_point: WHITE_D50,
            black_point: [0.01, 0.0, 0.02],
            gamma: [1.8, 2.0, 2.2],
            matrix: [0.5, 0.25, 0.0, 0.25, 0.5, 0.125, 0.125, 0.0, 0.75],
        },
        ColorSpace::lab(WHITE_D50),
        ColorSpace::IccBased(profile),
        ColorSpace::IccBased(IccProfile::gray("Gray", ToneCurve::Gamma(2.0)).unwrap()),
        indexed(2),
        indexed(256),
        cmyk_spot("Gold", [0.0, 0.25, 0.75, 0.125]),
        nchannel(),
        ColorSpace::Pattern(Some(Box::new(ColorSpace::DeviceRgb))),
    ];
    for space in &spaces {
        assert_eq!(&round_trip(space).1, space);
    }
    // Device spaces are names.
    let pdf = round_trip(&ColorSpace::srgb().unwrap()).0;
    let doc = Document::open(&pdf).unwrap();
    for (name, space) in [
        ("DeviceGray", ColorSpace::DeviceGray),
        ("DeviceRGB", ColorSpace::DeviceRgb),
        ("DeviceCMYK", ColorSpace::DeviceCmyk),
        ("Pattern", ColorSpace::Pattern(None)),
    ] {
        assert_eq!(doc.color_space(&Object::name(name)).unwrap(), space);
    }
}

#[test]
fn profiles_have_an_alternate_space_and_metadata() {
    let cal = ColorSpace::CalRgb {
        white_point: WHITE_D50,
        black_point: [0.0; 3],
        gamma: [2.2; 3],
        matrix: [0.5, 0.25, 0.0, 0.25, 0.5, 0.125, 0.125, 0.0, 0.75],
    };
    let plain = IccProfile::srgb().unwrap();
    let profile = plain.clone().with_alternate(cal.clone()).unwrap().with_metadata(XMP).unwrap();
    assert_eq!((profile.alternate(), profile.metadata()), (Some(&cal), Some(XMP)));
    assert_ne!(plain, profile);
    let (pdf, space) = round_trip(&ColorSpace::IccBased(profile.clone()));
    assert_eq!(space, ColorSpace::IccBased(profile));
    // The metadata stays readable without a PDF reader.
    assert!(pdf.windows(XMP.len()).any(|w| w == XMP.as_bytes()));

    for wrong in [ColorSpace::DeviceCmyk, ColorSpace::DeviceGray, ColorSpace::Pattern(None)] {
        assert!(plain.clone().with_alternate(wrong).unwrap_err().message.contains("Table 65"));
    }
    assert!(plain.with_metadata("text").unwrap_err().message.contains("14.3.2"));
}

#[test]
fn long_tables_are_streams() {
    let table = |entries: usize, compress: bool| {
        let mut doc = DocumentBuilder::new();
        doc.set_compress(compress);
        let lookup = vec![7; entries];
        let space = ColorSpace::Indexed { base: Box::new(ColorSpace::DeviceGray), lookup };
        let space = doc.add_color_space(&space).unwrap();
        let mut page = PageBuilder::new(Rect::a4());
        page.resources().add_color_space(&space);
        doc.add_page(page).unwrap();
        let pdf = doc.finish().unwrap();
        let doc = Document::open(&pdf).unwrap();
        assert_eq!(doc.check(), vec![]);
        let resources = doc.pages().unwrap()[0].resources.clone();
        let entry = resources.get_dictionary("ColorSpace").unwrap().iter().next().unwrap().1.clone();
        let array = doc.file().resolve(&entry).unwrap();
        array.as_array().unwrap()[3].as_reference().is_some()
    };
    assert_eq!([table(255, true), table(256, true), table(256, false)], [false, true, false]);
}

#[test]
fn wrong_colour_spaces_are_reported() {
    let gray = IccProfile::gray("Gray", ToneCurve::Gamma(2.0)).unwrap();
    let tint = "<</FunctionType 2/Domain[0 1]/C0[0 0 0 0]/C1[0 1 1 0]/N 1>>";
    let cases: [(String, &str, &str); 22] = [
        ("[/Indexed/DeviceRGB 1<000000>]".into(), "<<>>", "has 3 bytes, not 6"),
        ("[/Indexed/DeviceRGB 1<00000000000000>]".into(), "<<>>", "8.6.6.3 colour space"),
        ("[/Indexed/DeviceRGB 256<00>]".into(), "<<>>", "hival"),
        ("[/Indexed/DeviceRGB 0 12]".into(), "<<>>", "a stream or a string"),
        ("[/Indexed[/Indexed/DeviceGray 0<00>]0<00>]".into(), "<<>>", "shall not be Indexed or Pattern"),
        ("[/CalGray<</WhitePoint[1 2 1]>>]".into(), "<<>>", "Table 62"),
        ("[/CalGray 1]".into(), "<<>>", "needs a dictionary"),
        ("[/CalRGB<</WhitePoint[1 1 1]/Gamma[1 1]>>]".into(), "<<>>", "Gamma shall be an array of 3 numbers"),
        ("[/Lab<<>>]".into(), "<<>>", "needs a WhitePoint"),
        ("[/Rainbow 1]".into(), "<<>>", "Table 61"),
        ("[12]".into(), "<<>>", "name of its family"),
        ("[/ICCBased 11 0 R]".into(), "<</N 3>>", "N shall be 1"),
        ("[/ICCBased 11 0 R]".into(), "<</N 1/Range[0]>>", "two numbers for each component"),
        ("[/ICCBased 11 0 R]".into(), "<</N 1/Alternate/DeviceRGB>>", "Table 65"),
        ("[/ICCBased 11 0 R]".into(), "<</N 1/Alternate[/ICCBased 11 0 R]>>", "based on the same profile"),
        ("[/ICCBased 11 0 R]".into(), "<</N 1/Metadata 2 0 R>>", "Metadata of a profile"),
        ("[/ICCBased/sRGB]".into(), "<<>>", "needs a profile stream"),
        (format!("[/Separation/A/DeviceRGB{tint}]"), "<<>>", "8.6.6.4"),
        (format!("[/Separation(A)/DeviceCMYK{tint}]"), "<<>>", "needs a colourant name"),
        (format!("[/DeviceN[/A/A]/DeviceCMYK{tint}]"), "<<>>", "shall differ"),
        (format!("[/DeviceN[/A]/DeviceCMYK{tint}<</Subtype/NChannel>>]"), "<<>>", "needs an entry in Colorants"),
        (
            format!("[/DeviceN[/A]/DeviceCMYK{tint}<</Colorants<</B[/Separation/A/DeviceCMYK{tint}]>>>>]"),
            "<<>>",
            "shall be the name of the colourant",
        ),
    ];
    for (space, profile, expected) in &cases {
        // In resources, and as an object that an image uses.
        let data = gray.data();
        let resources = format!("/Group<</S/Transparency/CS 10 0 R>>/X<</ColorSpace<</C {space}>>>>");
        let pdf = file("", &resources, None, &[(space, b""), (profile, data)]);
        let found: Vec<String> = messages(&pdf).into_iter().filter(|m| m.contains("colour space ")).collect();
        assert_eq!(found.len(), 2, "{space}: {found:?}");
        assert!(found.iter().all(|m| m.contains(expected)), "{space}: {found:?}");
    }

    // Spaces of versions that are not known, names of resources and indirect
    // dictionaries of resources.
    let mut new = gray.data().to_vec();
    new[8] = 5;
    let entry = "/X<</ColorSpace 12 0 R>>/Y<</ColorSpace/C1>>";
    let pdf = file("", entry, None, &[("[/ICCBased 11 0 R]", b""), ("<</N 1>>", &new), ("<</A 10 0 R>>", b"")]);
    assert_eq!(messages(&pdf), Vec::<String>::new());
    let kind = Document::open(&pdf).unwrap().color_space(&object("10 0 R")).unwrap_err().kind;
    assert!(matches!(kind, ErrorKind::Unsupported("8.6.5.5")));
}

#[test]
fn circular_colour_spaces_end() {
    let tint = "<</FunctionType 2/Domain[0 1]/C0[0]/C1[1]/N 1>>";
    let names: String = (0..40).map(|i| format!("/C{i} 10 0 R")).collect();
    let space = format!("[/DeviceN[/A]11 0 R{tint}<</Colorants<<{names}>>>>]");
    let pdf = file("", "/X<</ColorSpace 10 0 R>>", None, &[(&space, b""), ("[/Pattern 10 0 R]", b"")]);
    assert!(messages(&pdf).iter().any(|m| m.contains("refers to itself")));
    // Direct nesting.
    let deep = format!("{}/DeviceGray{}", "[/Pattern".repeat(30), "]".repeat(30));
    let pdf = file("", &format!("/X<</ColorSpace {deep}>>"), None, &[]);
    assert!(messages(&pdf).iter().any(|m| m.contains("nested too deeply")));
}

/// A profile of six colourants, which cannot be used for painting in PDF.
fn six_colours(description: &[u8]) -> Vec<u8> {
    let mut table = b"clrt\0\0\0\0\0\0\0\x06".to_vec();
    for name in ["Cyan", "Magenta", "Yellow", "Black", "Orange", "Green"] {
        let mut entry = [0; 38];
        entry[..name.len()].copy_from_slice(name.as_bytes());
        table.extend(entry);
    }
    let mut data = vec![0; 132 + 24];
    for (tag, at) in [(b"desc", 132), (b"clrt", 144)] {
        let body: &[u8] = if tag == b"desc" { description } else { &table };
        let offset = data.len() as u32;
        data[at..at + 4].copy_from_slice(tag);
        data[at + 4..at + 8].copy_from_slice(&offset.to_be_bytes());
        data[at + 8..at + 12].copy_from_slice(&(body.len() as u32).to_be_bytes());
        data.extend(body);
    }
    let size = data.len() as u32;
    data[..4].copy_from_slice(&size.to_be_bytes());
    data[8..12].copy_from_slice(&[4, 0x20, 0, 0]);
    data[12..20].copy_from_slice(b"prtr6CLR");
    data[36..40].copy_from_slice(b"acsp");
    data[131] = 2;
    data
}

fn cxf(inks: &[&str]) -> Vec<u8> {
    let inks: String = inks
        .iter()
        .map(|ink| format!("<cc:SpotInkCharacterisation SpotInkName=\"{ink}\"><cc:M/></cc:SpotInkCharacterisation>"))
        .collect();
    format!("<?xml version=\"1.0\"?>\n<cc:CxF xmlns:cc=\"urn:example\">{inks}</cc:CxF>").into_bytes()
}

#[test]
fn profile_references_describe_profiles() {
    let v2 = six_colours(b"desc\0\0\0\0\0\0\0\x05Test\0");
    let mut v4 = b"mluc\0\0\0\0\0\0\0\x01\0\0\0\x0CenUS\0\0\0\x04\0\0\0\x1C".to_vec();
    v4.extend([0x03, 0xA9, 0, b'x']);
    let reference = ProfileReference::new(&v2, &["https://example.com/six colours.icc"]).unwrap();
    assert_eq!((reference.name.as_deref(), reference.color_space), (Some("Test"), Some(*b"6CLR")));
    assert_eq!((reference.version, reference.colorants.len()), (Some([4, 0x20, 0, 0]), 6));
    assert_eq!(reference.colorants[4], Name::new("Orange").unwrap());
    let other = six_colours(&v4);
    assert_eq!(ProfileReference::new(&other, &[]).unwrap().name.as_deref(), Some("Ωx"));
    // A generated profile.
    let srgb = IccProfile::srgb().unwrap();
    let described = ProfileReference::new(srgb.data(), &[]).unwrap();
    assert_eq!((described.name.as_deref(), described.color_space), (Some("sRGB IEC61966-2.1"), Some(*b"RGB ")));

    assert!(reference.matches(&v2) && !reference.matches(&other));
    let loose = ProfileReference { checksum: None, ..reference };
    assert!(loose.matches(&v2) && !loose.matches(&other) && !loose.matches(b"no profile"));
    assert!(!ProfileReference::default().matches(&v2));
    assert!(ProfileReference::new(&v2[..100], &[]).is_ok_and(|r| r.colorants.is_empty()));
    assert!(ProfileReference::new(b"no profile", &[]).is_err());
    // Sizes and positions outside of the file.
    for at in [128, 136, 140, 148, 152, 164, 200] {
        for value in [0xFF, 0x7F] {
            let mut damaged = v2.clone();
            damaged[at..at + 4].fill(value);
            let _ = ProfileReference::new(&damaged, &[]);
        }
    }
}

#[test]
fn output_intents_are_read_back() {
    let name = |n: &str| Name::new(n).unwrap();
    let both: std::sync::Arc<[u8]> = cxf(&["Orange", "Green", "Violet"]).into();
    let intent = OutputIntent {
        condition: Some("Six colours".into()),
        registry: Some("https://example.com/registry".into()),
        info: Some("Test „Druck“".into()),
        profile: Some(IccProfile::srgb().unwrap()),
        profile_reference: Some(
            ProfileReference::new(&six_colours(b"desc\0\0\0\0\0\0\0\x05Test\0"), &["https://example.com/six.icc"])
                .unwrap(),
        ),
        mixing_hints: Some(MixingHints {
            solidities: vec![(name("Gold"), 1.0)],
            printing_order: vec![name("Gold"), name("Orange")],
            dot_gain: Vec::new(),
        }),
        spectral_data: vec![
            SpectralData::new("Green", both.clone()).unwrap(),
            SpectralData::new("Orange", both.clone()).unwrap(),
        ],
        ..OutputIntent::new(OutputIntentSubtype::PdfX, "Custom")
    };
    let mut doc = DocumentBuilder::new();
    doc.add_output_intent(&intent).unwrap();
    let other = OutputIntent::new(OutputIntentSubtype::Other(name("XX_Own")), "FOGRA39");
    let mut page = PageBuilder::new(Rect::a4());
    page.add_output_intent(doc.create_output_intent(&other).unwrap());
    doc.add_page(page).unwrap();
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![]);
    assert_eq!(read.output_intents().unwrap(), vec![intent.clone()]);
    assert_eq!(read.page_output_intents(&read.pages().unwrap()[0]).unwrap(), vec![other]);
    // The shared data are written once.
    let intents = read.file().resolve(read.catalog().get("OutputIntents").unwrap()).unwrap();
    let dict = read.file().resolve(&intents.as_array().unwrap()[0]).unwrap();
    let data = dict.as_dictionary().unwrap().get_dictionary("SpectralData").unwrap().clone();
    assert_eq!(data.get("Green"), data.get("Orange"));

    let fails = |version, change: &dyn Fn(&mut OutputIntent)| {
        let mut wrong = intent.clone();
        change(&mut wrong);
        DocumentBuilder::with_version(version).add_output_intent(&wrong).unwrap_err().message
    };
    let v2 = Version::PDF_2_0;
    assert!(fails(Version::PDF_1_7, &|_| {}).contains("require PDF 2.0"));
    assert!(fails(v2, &|i| i.subtype = OutputIntentSubtype::PdfA).contains("19005"));
    let gain = Function::Exponential { domain: [0.0, 1.0], c0: vec![0.0], c1: vec![1.0], n: 1.0, range: None };
    assert!(
        fails(v2, &|i| i.mixing_hints.as_mut().unwrap().dot_gain.push((name("Gold"), gain.clone())))
            .contains("DotGain")
    );
    assert!(
        fails(v2, &|i| i.mixing_hints.as_mut().unwrap().solidities.push((name("Green"), 0.5)))
            .contains("both Solidities")
    );
    assert!(fails(v2, &|i| i.mixing_hints.as_mut().unwrap().printing_order.clear()).contains("PrintingOrder"));
    assert!(fails(v2, &|i| i.spectral_data.push(i.spectral_data[0].clone())).contains("twice"));
    assert!(fails(v2, &|i| i.spectral_data[0].cxf = cxf(&["Blue"]).into()).contains("0 times"));
    assert!(fails(v2, &|i| i.profile_reference = Some(ProfileReference::default())).contains("says nothing"));
    assert!(fails(v2, &|i| i.profile_reference.as_mut().unwrap().urls.push("six.icc".into())).contains("is not a URL"));
}

#[test]
fn spectral_data_name_their_colourant() {
    assert!(SpectralData::new("Orange", cxf(&["Orange", "Green"])).is_ok());
    // As an element, with a reference to a character.
    let element = b"<C><SpotInkCharacterisation><SpotInkName> P&#xE4;.1 </SpotInkName></SpotInkCharacterisation></C>";
    assert!(SpectralData::new("Pä.1", element.to_vec()).is_ok());
    let message = |data: Vec<u8>| SpectralData::new("Orange", data).unwrap_err().message;
    assert!(message(cxf(&["Orange", "Orange"])).contains("2 times"));
    assert!(message(cxf(&[])).contains("0 times"));
    assert!(message(Vec::new()).contains("XML document"));
    assert!(message(b"<a><b></a>".to_vec()).contains("invalid spectral data"));
    assert!(message(b"<!DOCTYPE a [<!ENTITY b 'c'>]><a/>".to_vec()).contains("declaration"));
    let utf16 = SpectralData::new("Orange", vec![0xFF, 0xFE, b'<', 0]).unwrap_err();
    assert!(matches!(utf16.kind, ErrorKind::Unsupported("14.11.5")));
}

#[test]
fn wrong_output_intents_are_reported() {
    let cases = [
        ("/OutputIntents 1", "shall be an array"),
        ("/OutputIntents[1]", "shall be a dictionary"),
        ("/OutputIntents[<<>>]", "S of an output intent"),
        ("/OutputIntents[<</S/GTS_PDFX>>]", "OutputConditionIdentifier"),
        ("/OutputIntents[<</S/GTS_PDFX/OutputConditionIdentifier/A>>]", "text string"),
        ("/OutputIntents[<</S/GTS_PDFX/OutputConditionIdentifier(Custom)>>]", "a custom output condition"),
        ("/OutputIntents[<</S/X/OutputConditionIdentifier(A)/DestOutputProfileRef<</CheckSum(a)>>>>]", "16 bytes"),
        ("/OutputIntents[<</S/X/OutputConditionIdentifier(A)/DestOutputProfileRef<</URLs[]>>>>]", "at least one"),
        (
            "/OutputIntents[<</S/X/OutputConditionIdentifier(A)/DestOutputProfileRef<</URLs[<</F(a.icc)>>]>>>>]",
            "for URLs",
        ),
        ("/OutputIntents[<</S/X/OutputConditionIdentifier(A)/MixingHints<</Solidities<</A 1>>>>>>]", "PrintingOrder"),
        ("/OutputIntents[<</S/X/OutputConditionIdentifier(A)/SpectralData<</A 1>>>>]", "shall contain streams"),
        ("/OutputIntents[<</S/X/OutputConditionIdentifier(A)/SpectralData<</A 10 0 R>>>>]", "0 times"),
    ];
    for (entry, expected) in cases {
        for pdf in [file(entry, "", None, &[("<<>>", b"<a/>")]), file("", entry, None, &[("<<>>", b"<a/>")])] {
            let found = messages(&pdf);
            assert!(matches!(&*found, [m] if m.starts_with("14.11.5") && m.contains(expected)), "{entry}: {found:?}");
        }
    }
}

#[test]
fn preseparated_pages_belong_together() {
    let separation = |page, colorant: &str, color_space| Separation { page, colorant: colorant.into(), color_space };
    let start = |version, pages| {
        let mut doc = DocumentBuilder::with_version(version);
        (0..pages).for_each(|_| {
            doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
        });
        doc
    };
    let first = [separation(0, "Cyan", None), separation(2, "Gold", Some(cmyk_spot("Gold", [0.0, 0.2, 0.8, 0.0])))];
    let second = [separation(3, "Orange", Some(nchannel()))];
    let mut doc = start(Version::PDF_1_7, 4);
    doc.add_separations(&first).unwrap();
    doc.add_separations(&second).unwrap();
    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![]);
    assert_eq!(read.separations().unwrap(), vec![first.to_vec(), second.to_vec()]);
    assert!(Document::open(&start(Version::PDF_2_0, 1).finish().unwrap()).unwrap().separations().unwrap().is_empty());

    assert!(start(Version::PDF_2_0, 1).add_separations(&[separation(0, "Cyan", None)]).is_err());
    let cases = [
        (vec![], "at least one"),
        (vec![separation(4, "Cyan", None)], "no page 4"),
        (vec![separation(0, "Cyan", None), separation(0, "Gold", None)], "two separations"),
        (vec![separation(0, "Cyan", None), separation(1, "Cyan", None)], "have the colourant"),
        (vec![separation(0, "Cyan", Some(cmyk_spot("Gold", [0.0; 4])))], "shall have the colourant"),
        (vec![separation(0, "Cyan", Some(ColorSpace::DeviceCmyk))], "Separation or DeviceN"),
    ];
    for (separations, expected) in cases {
        let message = start(Version::PDF_1_7, 2).add_separations(&separations).unwrap_err().message;
        assert!(message.contains(expected), "{message}");
    }

    for (info, expected) in [
        ("<<>>", "Pages of a separation shall be an array"),
        ("<</Pages[3 0 R]>>", "DeviceColorant"),
        ("<</Pages[2 0 R]/DeviceColorant/Cyan>>", "pages of the document"),
        ("<</Pages[]/DeviceColorant/Cyan>>", "contain the page itself"),
        ("<</Pages[3 0 R]/DeviceColorant(Cyan)/ColorSpace/DeviceGray>>", "Separation or DeviceN"),
    ] {
        let pdf = file("", &format!("/SeparationInfo {info}"), None, &[]);
        let found = messages(&pdf);
        assert!(matches!(&*found, [m] if m.starts_with("14.11.4") && m.contains(expected)), "{info}: {found:?}");
        assert!(Document::open(&pdf).unwrap().separations().is_err());
    }
}

#[test]
fn documents_say_whether_they_are_trapped() {
    for trapped in [Trapped::True, Trapped::False, Trapped::Unknown] {
        for version in [Version::PDF_1_7, Version::PDF_2_0] {
            let mut doc = DocumentBuilder::with_version(version);
            doc.set_metadata(&Metadata { trapped: Some(trapped), ..Metadata::default() }).unwrap();
            doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
            let pdf = doc.finish().unwrap();
            let read = Document::open(&pdf).unwrap();
            assert_eq!(read.check(), vec![]);
            assert!(read.metadata_xml().unwrap().unwrap().contains(&format!("<pdf:Trapped>{trapped:?}</pdf:Trapped>")));
            // The entry in the information dictionary is deprecated.
            let in_info = if version == Version::PDF_2_0 { Trapped::Unknown } else { trapped };
            assert_eq!(read.trapped().unwrap(), in_info);
        }
    }
    for info in ["<</Trapped true>>", "<</Trapped/Maybe>>"] {
        let found = messages(&file("", "", Some(info), &[]));
        assert!(matches!(&*found, [m] if m.starts_with("14.3.3 Trapped shall be")), "{found:?}");
    }
    assert!(messages(&file("", "", Some("<</Trapped/False>>"), &[])).is_empty());
}

#[test]
fn printer_marks_describe_themselves() {
    let details = MarkDetails {
        style: Some("Farbbalken".into()),
        colorants: vec![cmyk_spot("Gold", [0.0, 0.25, 0.75, 0.0]), cmyk_spot("Orange", [0.0, 0.5, 1.0, 0.0])],
    };
    let mut doc = DocumentBuilder::new();
    let form = |doc: &mut DocumentBuilder, details: Option<MarkDetails>| {
        let mut form = FormBuilder::new(Rect::from_size(20.0, 5.0));
        if let Some(details) = details {
            form.set_mark_details(details);
        }
        doc.add_form(form)
    };
    let bar = form(&mut doc, Some(details.clone())).unwrap();
    let plain = form(&mut doc, None).unwrap();
    let kind = |form, alternatives| AnnotationKind::PrinterMark {
        rect: Rect::new(10.0, 10.0, 30.0, 15.0),
        form,
        name: Some("ColorBar".into()),
        alternatives,
    };
    let mut page = PageBuilder::new(Rect::a4());
    page.add_annotation(&mut doc, Annotation::new(kind(bar, vec![]))).unwrap();
    page.add_annotation(&mut doc, Annotation::new(kind(plain, vec![("Japan".into(), bar)]))).unwrap();
    for alternatives in [
        vec![("Default".to_owned(), bar)],
        vec![(String::new(), bar)],
        vec![("A".into(), bar), ("A".into(), bar)],
        vec![("A".into(), ObjectId::new(999, 0).unwrap())],
    ] {
        assert!(page.add_annotation(&mut doc, Annotation::new(kind(bar, alternatives))).is_err());
    }
    let mut transparent = Annotation::new(kind(bar, vec![]));
    transparent.opacity = 0.5;
    assert!(page.add_annotation(&mut doc, transparent).is_err());
    let process = MarkDetails { style: None, colorants: vec![ColorSpace::DeviceCmyk] };
    assert!(form(&mut doc, Some(process)).unwrap_err().message.contains("Table"));
    let twice =
        MarkDetails { style: None, colorants: vec![details.colorants[0].clone(), details.colorants[0].clone()] };
    assert!(form(&mut doc, Some(twice)).unwrap_err().message.contains("twice"));
    doc.add_page(page).unwrap();

    let pdf = doc.finish().unwrap();
    let read = Document::open(&pdf).unwrap();
    assert_eq!(read.check(), vec![]);
    let page = &read.pages().unwrap()[0];
    let marks: Vec<_> =
        read.annotations(page).unwrap().iter().map(|a| read.printer_mark(a).unwrap().unwrap()).collect();
    assert_eq!((marks[0].name.as_deref(), marks[0].state.as_deref()), (Some("ColorBar"), None));
    assert_eq!((marks[0].appearances[0].0.as_str(), &marks[0].appearances[0].2), ("", &details));
    assert_eq!(marks[1].state.as_deref(), Some("Default"));
    let named: Vec<_> = marks[1].appearances.iter().map(|(name, _, d)| (name.as_str(), d.style.is_some())).collect();
    assert_eq!(named, [("Default", false), ("Japan", true)]);
}

#[test]
fn wrong_marks_and_trap_networks_are_reported() {
    let annotation = |subtype: &str, normal: &str| {
        format!("<</Type/Annot/Subtype/{subtype}/Rect[0 0 5 5]/F 68/AS/A/AP<</N {normal}>>/Contents(a)>>")
    };
    let mark = annotation("PrinterMark", "10 0 R");
    let found = |annots: &str, form: &str| {
        let form = format!("<</Type/XObject/Subtype/Form/BBox[0 0 5 5]/Resources<<>>{form}>>");
        messages(&file("", &format!("/Annots[{annots}]"), None, &[(&form, b"n"), ("[10 0 R]", b"")]))
    };
    assert_eq!(found(&mark, "/MarkStyle(Cut)"), Vec::<String>::new());
    for (annots, form, expected) in [
        (mark.as_str(), "/MarkStyle/Cut", "14.11.3 printer's mark on page 0: MarkStyle"),
        (&mark, "/Colorants<</A/DeviceGray>>", "14.11.3 printer's mark on page 0: Colorants"),
        (&annotation("PrinterMark", "11 0 R"), "", "shall be a form XObject (14.11.3)"),
    ] {
        let found = found(annots, form);
        assert!(found.iter().any(|m| m.contains(expected)), "{found:?}");
    }
    let trap = annotation("TrapNet", "10 0 R");
    assert!(!found(&format!("{mark}{trap}"), "").iter().any(|m| m.contains("14.11.6")));
    for annots in [format!("{trap}{mark}"), format!("{trap}{trap}")] {
        assert!(found(&annots, "").iter().any(|m| m.starts_with("14.11.6")));
    }
}
