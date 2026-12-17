//! PDF/X-4 (ISO 15930-7): writing with `DocumentBuilder::pdf_x4` and the
//! rules of `Document::check_pdfx`.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_document::{
    ColorSpace, Document, DocumentBuilder, ExtGState, FillRule, IccProfile, Metadata, OutputIntent,
    OutputIntentSubtype, PageBox, PageBuilder, Rect, ResourceKind, Target, Trapped, XmpProperty,
};
use telchar_file::{Encryption, FileWriter, TrailerInfo, Version};
use telchar_syntax::{Object, ObjectId, PdfDate, Stream, parse_object};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const CMYK: &[u8] = include_bytes!("../../../tests/fixtures/icc/TelcharTestCMYK.icc");
const XMP_MM: &str = "http://ns.adobe.com/xap/1.0/mm/";

fn intent(profile: IccProfile) -> OutputIntent {
    OutputIntent {
        info: Some("A model of a printing process".into()),
        profile: Some(profile),
        ..OutputIntent::new(OutputIntentSubtype::PdfX, "Custom")
    }
}

fn cmyk() -> OutputIntent {
    intent(IccProfile::parse(CMYK.to_vec()).unwrap())
}

fn metadata() -> Metadata {
    let date = Some(PdfDate::utc(2026, 12, 16, 12, 0, 0).unwrap());
    Metadata {
        title: Some("Für den Druck".into()),
        authors: vec!["A. Writer".into(), "B. Writer".into()],
        created: date,
        modified: date,
        ..Metadata::default()
    }
}

/// A page with a bleed of 10 units.
fn page() -> PageBuilder {
    let mut page = PageBuilder::new(Rect::from_size(200.0, 200.0));
    page.set_box(PageBox::Bleed, Rect::new(10.0, 10.0, 190.0, 190.0));
    page.set_box(PageBox::Trim, Rect::new(20.0, 20.0, 180.0, 180.0));
    page
}

/// Writes a document with one page that `draw` changes.
fn write(draw: impl FnOnce(&mut DocumentBuilder, &mut PageBuilder)) -> Result<Vec<u8>, String> {
    let mut doc = DocumentBuilder::pdf_x4(&metadata(), &cmyk()).unwrap();
    let mut page = page();
    draw(&mut doc, &mut page);
    doc.add_page(page).unwrap();
    doc.finish().map_err(|e| e.message)
}

#[test]
fn files_are_complete() {
    let draw = |doc: &mut DocumentBuilder, page: &mut PageBuilder| {
        let font = doc.add_font(INTER.to_vec()).unwrap();
        page.content().fill_cmyk(0.0, 0.5, 1.0, 0.0).rect(10.0, 10.0, 180.0, 60.0).fill(FillRule::NonZero);
        page.content().fill_gray(0.0);
        page.draw_text(doc, font, 20.0, 40.0, 100.0, "Druck").unwrap();
    };
    let bytes = write(draw).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.6"));
    let doc = Document::open(&bytes).unwrap();
    assert!(doc.check_pdfx().is_empty());
    assert_eq!(doc.check(), []);
    let xmp = doc.xmp().unwrap().unwrap();
    assert_eq!(xmp.text("http://www.npes.org/pdfx/ns/id/", "GTS_PDFXVersion"), Some("PDF/X-4"));
    assert_eq!(xmp.text(XMP_MM, "VersionID"), Some("1"));
    assert_eq!(xmp.text(XMP_MM, "RenditionClass"), Some("default"));
    assert_eq!(doc.metadata().unwrap().trapped, Some(Trapped::False));

    // The identifier depends on the content alone.
    let id = xmp.text(XMP_MM, "DocumentID").unwrap().to_owned();
    assert!(id.starts_with("uuid:") && id.len() == 41 && !id.contains("0000-0000"), "{id}");
    assert_eq!(id.as_bytes()[19], b'8', "the version of the UUID: {id}");
    assert_eq!(write(draw).unwrap(), bytes);
    let other = write(|_, page| _ = page.content().fill_gray(0.5)).unwrap();
    let other = Document::open(&other).unwrap().xmp().unwrap().unwrap();
    assert_ne!(other.text(XMP_MM, "DocumentID"), Some(id.as_str()));
}

#[test]
fn own_properties_stay() {
    let mut metadata = metadata();
    metadata.trapped = Some(Trapped::True);
    for (name, value) in [("DocumentID", "uuid:mine"), ("VersionID", "7"), ("RenditionClass", "proof:pdf")] {
        metadata.properties.push(XmpProperty::new(XMP_MM, name, value).unwrap());
    }
    let mut doc = DocumentBuilder::pdf_x4(&metadata, &cmyk()).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let xmp = doc.xmp().unwrap().unwrap();
    assert_eq!(xmp.text(XMP_MM, "DocumentID"), Some("uuid:mine"));
    assert_eq!(xmp.text(XMP_MM, "VersionID"), Some("7"));
    assert_eq!(xmp.text(XMP_MM, "RenditionClass"), Some("proof:pdf"));
    assert_eq!(doc.metadata().unwrap().trapped, Some(Trapped::True));
}

#[test]
fn required_data() {
    let refused = |change: &dyn Fn(&mut Metadata)| {
        let mut metadata = metadata();
        change(&mut metadata);
        DocumentBuilder::pdf_x4(&metadata, &cmyk()).is_err()
    };
    assert!(!refused(&|_| {}));
    assert!(refused(&|m| m.title = None));
    assert!(refused(&|m| m.title = Some(" ".into())));
    assert!(refused(&|m| m.created = None));
    assert!(refused(&|m| m.modified = None));
    let other = OutputIntent { subtype: OutputIntentSubtype::PdfA, ..cmyk() };
    assert!(DocumentBuilder::pdf_x4(&metadata(), &other).is_err());

    // These are found when the file is complete.
    let finish = |metadata: &Metadata, intent: &OutputIntent| {
        let mut doc = DocumentBuilder::pdf_x4(metadata, intent).unwrap();
        doc.add_page(page()).unwrap();
        doc.finish().unwrap_err().message
    };
    let named = OutputIntent { identifier: "FOGRA39".into(), profile: None, ..cmyk() };
    let unknown = Metadata { trapped: Some(Trapped::Unknown), ..metadata() };
    assert!(finish(&unknown, &cmyk()).contains("pdf:Trapped shall be True or False"));
    assert!(finish(&metadata(), &named).contains("shall be embedded"));
    assert!(finish(&metadata(), &intent(IccProfile::srgb().unwrap())).contains("one for printers"));
}

#[test]
fn unfit_content_is_refused() {
    let square = |page: &mut PageBuilder| _ = page.content().rect(50.0, 50.0, 50.0, 50.0).fill(FillRule::NonZero);
    let rgb = write(|_, page| {
        page.content().fill_rgb(1.0, 0.0, 0.0);
        square(page);
    });
    assert_eq!(rgb.unwrap_err(), "PDF/X-4 colour: page 1: a path uses DeviceRGB, which does not fit the output intent");
    // Colours that are not used do no harm, nor do colours with a profile.
    write(|_, page| {
        page.content().save().fill_rgb(1.0, 0.0, 0.0).restore();
        square(page);
    })
    .unwrap();
    write(|doc, page| {
        let space = doc.add_color_space(&ColorSpace::IccBased(IccProfile::srgb().unwrap())).unwrap();
        let space = page.resources().add_color_space(&space);
        page.content().fill_color_space(&space).fill_color(&[1.0, 0.0, 0.0]);
        square(page);
    })
    .unwrap();
    // One spot colour with two alternates.
    let spots = write(|doc, page| {
        for tint in [0.5, 0.6] {
            let space = ColorSpace::spot("Orange", ColorSpace::DeviceCmyk, &[0.0, tint, 1.0, 0.0]).unwrap();
            let space = doc.add_color_space(&space).unwrap();
            let space = page.resources().add_color_space(&space);
            page.content().fill_color_space(&space).fill_color(&[1.0]);
            square(page);
        }
    });
    assert!(spots.unwrap_err().contains("different alternate colours"));
    let link = write(|_, page| {
        let target = Target::Uri("https://example.com/".into());
        page.add_link(Rect::new(30.0, 30.0, 60.0, 60.0), target);
    });
    let link = link.unwrap_err();
    assert!(link.contains("(Link) of page 1 shall be outside of the TrimBox"), "{link}");
    assert!(link.contains("there shall be no actions (URI)"), "{link}");
    let mut doc = DocumentBuilder::pdf_x4(&metadata(), &cmyk()).unwrap();
    doc.add_page(PageBuilder::new(Rect::from_size(100.0, 100.0))).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("page 1 shall have a TrimBox or an ArtBox"));
}

#[test]
fn transparency_is_permitted() {
    write(|doc, page| {
        let half = doc.add_ext_gstate(&ExtGState { fill_alpha: Some(0.5), ..ExtGState::default() }).unwrap();
        let half = page.resources().add(ResourceKind::ExtGState, half);
        page.content().graphics_state(&half).fill_cmyk(1.0, 0.0, 0.0, 0.0);
        page.content().rect(50.0, 50.0, 50.0, 50.0).fill(FillRule::NonZero);
    })
    .unwrap();
}

#[test]
fn encryption_is_refused() {
    for password in ["", "secret"] {
        let mut doc = DocumentBuilder::pdf_x4(&metadata(), &cmyk()).unwrap();
        doc.add_page(page()).unwrap();
        // AES-256 belongs to PDF 2.0.
        assert!(doc.set_encryption(Encryption::new(password, "owner")).is_err());
    }
}

// ---- Files with faults, written object by object ----

const XMP: &str = "<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?><x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' \
xmlns:dc='http://purl.org/dc/elements/1.1/' xmlns:xmp='http://ns.adobe.com/xap/1.0/' \
xmlns:xmpMM='http://ns.adobe.com/xap/1.0/mm/' xmlns:pdf='http://ns.adobe.com/pdf/1.3/' \
xmlns:pdfxid='http://www.npes.org/pdfx/ns/id/'><dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Title</rdf:li>\
</rdf:Alt></dc:title><dc:creator><rdf:Seq><rdf:li>A</rdf:li><rdf:li>B</rdf:li></rdf:Seq></dc:creator>\
<xmp:CreateDate>2026-12-16T12:00:00Z</xmp:CreateDate><xmp:ModifyDate>2026-12-16T13:00:00+01:00</xmp:ModifyDate>\
<xmp:MetadataDate>2026-12-16T12:00:00Z</xmp:MetadataDate><xmpMM:DocumentID>uuid:1</xmpMM:DocumentID>\
<xmpMM:VersionID>1</xmpMM:VersionID><xmpMM:RenditionClass>default</xmpMM:RenditionClass>\
<pdf:Trapped>True</pdf:Trapped><pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>\
</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end='w'?>";

/// The objects from number 1 on; a line `stream` precedes the data of a stream.
const OBJECTS: [&str; 10] = [
    "<</Type/Catalog/Pages 2 0 R/Metadata 4 0 R/OutputIntents[5 0 R]>>",
    "<</Type/Pages/Kids[3 0 R]/Count 1>>",
    "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/BleedBox[10 10 190 190]/TrimBox[20 20 180 180]/Contents 6 0 R\
     /Resources<</XObject<</X 9 0 R>>/ColorSpace<</C/DeviceCMYK>>/Pattern<</P 10 0 R>>/ExtGState<</E<<>>>>\
     /Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>>>",
    "<</Type/Metadata/Subtype/XML>>\nstream\nXMP",
    "<</Type/OutputIntent/S/GTS_PDFX/OutputConditionIdentifier(Custom)/Info(Model)/DestOutputProfile 7 0 R>>",
    "<<>>\nstream\n0 0 9 9 re f",
    "<</N 4>>\nstream\nICC",
    "<</Title(Title)/Author(A; B)/CreationDate(D:20261216120000Z)/ModDate(D:20261216120000Z)/Trapped/True>>",
    "<</Type/XObject/Subtype/Form/BBox[0 0 9 9]>>\nstream\n0 0 9 9 re f",
    "<</Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/XStep 9/YStep 9/Resources<<>>>>\
     \nstream\n0 0 9 9 re f",
];

/// The messages after replacements in the objects: the problems and, with a
/// question mark in front, what is not settled.
fn check(changes: &[(&str, &str)]) -> Vec<String> {
    check_version(Version { major: 1, minor: 6 }, changes)
}

fn check_version(version: Version, changes: &[(&str, &str)]) -> Vec<String> {
    let id = |number: usize| ObjectId::new(u32::try_from(number).unwrap(), 0).unwrap();
    let mut sources = OBJECTS.map(str::to_owned).to_vec();
    sources[3] = sources[3].replace("XMP", XMP);
    for (from, to) in changes {
        // A new object, or a change of the only place with the text.
        if from.is_empty() {
            sources.push((*to).to_owned());
            continue;
        }
        let found: usize = sources.iter().map(|s| s.matches(from).count()).sum();
        assert_eq!(found, 1, "{from}");
        sources.iter_mut().for_each(|s| *s = s.replace(from, to));
    }
    let mut file = FileWriter::new(version);
    sources.iter().for_each(|_| _ = file.reserve());
    for (number, source) in (1..).zip(&sources) {
        let (object, data) = source.split_once("\nstream\n").map_or((source.as_str(), None), |(o, d)| (o, Some(d)));
        let object = parse_object(object.as_bytes()).unwrap();
        match (object, data) {
            (Object::Dictionary(dict), Some(data)) => {
                let data = match data {
                    "ICC" => CMYK.to_vec(),
                    "ICC 4.3" => [&CMYK[..8], &[4, 0x30], &CMYK[10..]].concat(),
                    "FONT" => INTER.to_vec(),
                    other => other.as_bytes().to_vec(),
                };
                file.set(id(number), Stream::new(dict, data)).unwrap();
            }
            (other, _) => file.set(id(number), other).unwrap(),
        }
    }
    let bytes = file.write(&TrailerInfo { root: id(1), info: Some(id(8)) }).unwrap();
    let report = Document::open(&bytes).unwrap().check_pdfx();
    let problems = report.problems.iter().map(|d| d.to_string());
    let unsettled = report.unsettled.iter().map(|d| format!("? {d}"));
    problems.chain(unsettled).map(|m| m.replace("PDF/X-4 ", "")).collect()
}

/// Exactly one message, which contains the text.
#[track_caller]
fn one(changes: &[(&str, &str)], expected: &str) {
    let messages = check(changes);
    assert!(messages.len() == 1 && messages[0].contains(expected), "{expected}: {messages:#?}");
}

#[test]
fn the_unchanged_file_is_clean() {
    assert_eq!(check(&[]), Vec::<String>::new());
    let seven = Version { major: 1, minor: 7 };
    assert_eq!(check_version(seven, &[]), Vec::<String>::new());
    let two = check_version(Version::PDF_2_0, &[]);
    assert!(two.len() == 1 && two[0].contains("based on PDF 1.6"), "{two:?}");
}

#[test]
fn metadata_rules() {
    one(&[("/Metadata 4 0 R", "")], "shall have a metadata stream");
    one(&[("<?xpacket begin", "<<")], "the metadata cannot be read");
    one(&[(">PDF/X-4<", ">PDF/X-4p<")], "is \"PDF/X-4p\", not \"PDF/X-4\"");
    one(&[("<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>", "")], "shall contain pdfxid:GTS_PDFXVersion");
    one(&[(">Title<", "> <"), ("/Title(Title)", "")], "dc:title is missing");
    one(&[("<xmp:MetadataDate>2026-12-16T12:00:00Z</xmp:MetadataDate>", "")], "xmp:MetadataDate is missing");
    one(&[(">uuid:1<", "><")], "xmpMM:DocumentID is missing");
    one(&[("<xmpMM:VersionID>1</xmpMM:VersionID>", "")], "xmpMM:VersionID is missing");
    one(&[(">default<", "><")], "xmpMM:RenditionClass is missing");
    one(&[(">True<", ">Unknown<"), ("/Trapped/True", "/Trapped/Unknown")], "not \"Unknown\"");
    one(&[("<pdf:Trapped>True</pdf:Trapped>", "")], "pdf:Trapped is missing");
}

#[test]
fn info_and_metadata_agree() {
    one(&[("/Title(Title)", "/Title(Other)")], "Title is \"Other\" in Info");
    one(&[("(A; B)", "(A)")], "Author is \"A\" in Info");
    one(&[("/Trapped/True", "/Trapped/False")], "Trapped is");
    one(&[("/CreationDate(D:20261216120000Z)", "/CreationDate(D:20261216120001Z)")], "CreationDate is");
    one(&[("/Title(Title)", "/Title(Title)/Subject(S)")], "Subject is \"S\"");
    one(&[("/Title(Title)", "/Title(Title)/GTS_PDFXVersion(PDF/X-3)")], "GTS_PDFXVersion is");
    let fine = "/Title(Title)/Subject()/GTS_PDFXVersion(PDF/X-4)/Own(entry)";
    assert_eq!(check(&[("/Title(Title)", fine), ("(A; B)", "(A, B)")]), Vec::<String>::new());
}

#[test]
fn output_intent_rules() {
    one(&[("/OutputIntents[5 0 R]", "")], "one output intent GTS_PDFX, but has 0");
    one(&[("/OutputIntents[5 0 R]", "/OutputIntents[5 0 R 5 0 R]")], "but has 2");
    one(&[("/DestOutputProfile 7 0 R", "")], "shall be embedded");
    one(&[("/BleedBox", "/OutputIntents[5 0 R]/BleedBox")], "output intents of its own");
    one(&[("/Info(Model)", "/Info(Model)/DestOutputProfileRef<<>>")], "not referred to");
    let other = "<</Type/OutputIntent/S/GTS_PDFA1/OutputConditionIdentifier(Custom)/DestOutputProfile 7 0 R>>";
    assert_eq!(check(&[("[5 0 R]", "[5 0 R 11 0 R]"), ("", other)]), Vec::<String>::new());
}

#[test]
fn page_box_rules() {
    one(&[("/TrimBox[20 20 180 180]", "")], "shall have a TrimBox or an ArtBox");
    one(&[("/TrimBox[20 20 180 180]", "/TrimBox[20 20 180 180]/ArtBox[20 20 180 180]")], "both TrimBox and ArtBox");
    one(&[("/TrimBox[20 20 180 180]", "/TrimBox[5 20 180 180]")], "the TrimBox of page 1 extends beyond its BleedBox");
    one(
        &[("/BleedBox[10 10 190 190]", "/BleedBox[10 10 201 190]")],
        "the BleedBox of page 1 extends beyond its MediaBox",
    );
    one(&[("/BleedBox[10", "/CropBox[30 30 100 100]/BleedBox[10")], "? page boxes: the TrimBox of page 1 extends");
    assert_eq!(check(&[("/TrimBox", "/ArtBox")]), Vec::<String>::new());
    assert_eq!(check(&[("/TrimBox[20 20", "/TrimBox[9.995 10")]), Vec::<String>::new());
    assert_eq!(check(&[("/BleedBox[10 10 190 190]", "")]), Vec::<String>::new());
}

#[test]
fn annotation_rules() {
    let annotation = |subtype: &str, rect: &str| {
        let source = format!("/Annots[<</Type/Annot/Subtype/{subtype}/Rect[{rect}]>>]/BleedBox[10 10");
        check(&[("/BleedBox[10 10", &source)])
    };
    let inside = annotation("Square", "50 50 60 60");
    assert!(inside.len() == 1 && inside[0].contains("outside of the TrimBox"), "{inside:?}");
    let bleed = annotation("Square", "12 12 18 18");
    assert!(bleed.len() == 1 && bleed[0].contains("outside of the BleedBox"), "{bleed:?}");
    assert!(annotation("Square", "0 0 10 10").is_empty());
    assert!(annotation("PrinterMark", "0 0 20 20").is_empty());
    assert_eq!(annotation("PrinterMark", "0 0 21 21").len(), 1);
    assert!(annotation("Popup", "50 50 60 60").is_empty());
    let default = "/Annots[<</Type/Annot/Subtype/Square/Rect[12 12 18 18]>>]";
    one(
        &[("/BleedBox[10 10 190 190]", default)],
        "? interaction: the annotation 1 (Square) of page 1 is in the CropBox",
    );
}

#[test]
fn interaction_rules() {
    let catalog = |entry: &str| format!("/Type/Catalog{entry}");
    one(&[("/Type/Catalog", &catalog("/OpenAction<</S/JavaScript/JS(1)>>"))], "there shall be no actions (JavaScript)");
    let field = |kind: &str| format!("/Type/Catalog/AcroForm<</Fields[11 0 R]>>{kind}");
    one(&[("/Type/Catalog", &field("")), ("", "<</FT/Tx/T(a)>>")], "no form fields such as \"a\"");
    one(&[("/Type/Catalog", &field("")), ("", "<</FT/Sig/T(a)>>")], "? interaction: the form field \"a\"");
    one(&[("/Type/Catalog", &catalog("/AcroForm<</Fields[]/XFA(x)>>"))], "no XFA form");
    let layers = |extra: &str| catalog(&format!("/OCProperties<</OCGs[11 0 R]/D<<{extra}>>>>"));
    let layer = ("", "<</Type/OCG/Name(a)>>");
    assert_eq!(check(&[("/Type/Catalog", &layers("/Name(a)")), layer]), Vec::<String>::new());
    let automatic = layers("/AS[<</Event/Print/Category[/Print]/OCGs[11 0 R]>>]");
    one(&[("/Type/Catalog", &automatic), layer], "? interaction: a configuration of layers");
}

#[test]
fn forbidden_objects() {
    let added = |source: &str| check(&[("", source)]);
    for (source, expected) in [
        ("<</Filter/LZWDecode>>\nstream\n\u{0}", "LZWDecode"),
        ("<</Filter[/ASCII85Decode/LZWDecode]>>\nstream\n~>", "LZWDecode"),
        ("<</F(other.bin)>>\nstream\n", "in another file"),
        ("<</Type/XObject/Subtype/PS>>\nstream\n", "PostScript"),
        ("<</Subtype/Form/BBox[0 0 1 1]/Subtype2/PS>>\nstream\n", "PostScript"),
        ("<</Subtype/Form/BBox[0 0 1 1]/Ref<<>>>>\nstream\n", "reference XObjects"),
        ("<</Subtype/Form/BBox[0 0 1 1]/OPI<<>>>>\nstream\n", "OPI"),
        ("<</Subtype/Image/Width 1/Height 1/Alternates[]>>\nstream\n", "? forbidden features: 11 0 R: the image has"),
        ("<</Type/EmbeddedFile>>\nstream\n", "? forbidden features: 11 0 R is an embedded file"),
    ] {
        let messages = added(source);
        assert!(messages.len() == 1 && messages[0].contains(expected), "{source}: {messages:?}");
    }
    assert!(added("<</Filter/FlateDecode/F null>>\nstream\n").len() <= 1);
}

/// Content of the page in place of a black rectangle.
fn content(operators: &str, changes: &[(&str, &str)]) -> Vec<String> {
    let data = format!("<<>>\nstream\n{operators}");
    let page = ("Contents 6 0 R", "Contents 11 0 R");
    check(&[&[page, ("", data.as_str())], changes].concat())
}

#[track_caller]
fn uses(operators: &str, changes: &[(&str, &str)], expected: &str) {
    let messages = content(operators, changes);
    assert!(messages.len() == 1 && messages[0].contains(expected), "{operators}: {expected}: {messages:#?}");
}

#[test]
fn colours_where_they_are_used() {
    uses("1 0 0 rg 0 0 9 9 re f", &[], "a path uses DeviceRGB");
    uses("1 0 0 RG 0 0 9 9 re s", &[], "a path uses DeviceRGB");
    uses("1 0 0 RG 0 0 9 9 re B", &[], "a path uses DeviceRGB");
    uses("/DeviceRGB cs 1 0 0 sc 0 0 9 9 re f", &[], "a path uses DeviceRGB");
    uses("/C cs 1 0 0 sc 0 0 9 9 re f", &[("/C/DeviceCMYK", "/C[/Indexed/DeviceRGB 0<000000>]")], "DeviceRGB");
    // Not used, or restored before the painting.
    for fine in [
        "1 0 0 rg 0 0 9 9 re n",
        "1 0 0 RG 0 0 9 9 re f",
        "1 0 0 rg 0 0 9 9 re S",
        "q 1 0 0 rg Q 0 0 9 9 re f",
        "1 0 0 rg 0 0 0 1 k 0 0 9 9 re f",
        "/C cs 0 0 0 1 sc 0 0 9 9 re f",
    ] {
        assert_eq!(content(fine, &[]), Vec::<String>::new(), "{fine}");
    }
    // The default colour space replaces the device colour space.
    let default = "/ColorSpace<</DefaultRGB[/CalRGB<</WhitePoint[0.95 1 1.09]>>]/C/DeviceCMYK";
    assert!(content("1 0 0 rg 0 0 9 9 re f", &[("/ColorSpace<</C/DeviceCMYK", default)]).is_empty());
    let inline = "q 9 0 0 9 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /RGB ID abc\nEI Q";
    uses(inline, &[], "an image uses DeviceRGB");
    uses("1 0 0 rg BI /W 1 /H 1 /IM true ID a\nEI", &[], "a stencil mask uses DeviceRGB");
    let image = "<</Subtype/Image/Width 1/Height 1/BitsPerComponent 8/ColorSpace/DeviceRGB>>\nstream\nabc";
    uses("/X Do", &[("/X 9 0 R", "/X 12 0 R"), ("", image)], "an image uses DeviceRGB");
    let shading = "/Shading<</S<</ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 1 1]/Function<<>>>>>>/XObject";
    uses("/S sh", &[("/XObject<<", &format!("{shading}<<"))], "a shading uses DeviceRGB");
}

#[test]
fn colours_in_nested_content() {
    // A form inherits the colour, and its own colours count.
    uses("1 0 0 rg /X Do", &[], "a path uses DeviceRGB");
    assert!(content("/X Do", &[]).is_empty());
    let own = (
        "<</Type/XObject/Subtype/Form/BBox[0 0 9 9]>>\nstream\n",
        "<</Subtype/Form/BBox[0 0 9 9]>>\nstream\n1 0 0 rg ",
    );
    uses("/X Do", &[own], "a path uses DeviceRGB");
    assert!(content("", &[own]).is_empty(), "the form is not painted");
    // First painted black, then red.
    uses("/X Do 1 0 0 rg /X Do", &[], "a path uses DeviceRGB");
    // A form that paints itself.
    let itself = ("/BBox[0 0 9 9]>>\nstream\n", "/BBox[0 0 9 9]/Resources<</XObject<</X 9 0 R>>>>>>\nstream\n/X Do ");
    assert!(content("/X Do", &[itself]).is_empty());
    // Patterns: coloured ones begin with black, uncoloured ones inherit.
    let pattern = "/Pattern cs /P scn 0 0 9 9 re f";
    assert!(content(pattern, &[]).is_empty());
    let colored = ("/Resources<<>>>>\nstream\n", "/Resources<<>>>>\nstream\n1 0 0 rg ");
    uses(pattern, &[colored], "a path uses DeviceRGB");
    let space = ("/C/DeviceCMYK", "/C[/Pattern/DeviceRGB]");
    uses("/C cs 1 0 0 /P scn 0 0 9 9 re f", &[space, ("/PaintType 1", "/PaintType 2")], "a path uses DeviceRGB");
    // A soft mask.
    let mask = ("/E<<>>", "/E<</SMask<</S/Luminosity/G 9 0 R>>>>");
    uses("/E gs", &[mask, own], "a path uses DeviceRGB");
    // A group that blends in another space.
    let group = ("/BBox[0 0 9 9]>>", "/BBox[0 0 9 9]/Group<</S/Transparency/CS/DeviceRGB>>>>");
    uses("/X Do", &[group], "? colour: page 1: a transparency group blends in DeviceRGB");
}

#[test]
fn spot_colours_are_consistent() {
    let spot = |name: &str, magenta: &str| {
        format!("[/Separation/{name}/DeviceCMYK<</FunctionType 2/Domain[0 1]/C0[0 0 0 0]/C1[0 {magenta} 1 0]/N 1>>]")
    };
    let paint = "/C cs 1 sc 0 0 9 9 re f /D cs 1 sc 0 0 9 9 re f";
    let two = |a: String, b: String| content(paint, &[("/C/DeviceCMYK", &format!("/C{a}/D{b}"))]);
    assert!(two(spot("Orange", "0.5"), spot("Orange", "0.5")).is_empty());
    assert!(two(spot("Orange", "0.5"), spot("Red", "0.9")).is_empty());
    assert!(two(spot("All", "0.5"), spot("All", "0.9")).is_empty());
    let messages = two(spot("Orange", "0.5"), spot("Orange", "0.6"));
    assert!(messages.len() == 1 && messages[0].contains("different alternate colours"), "{messages:?}");
}

#[test]
fn fonts_shall_be_embedded() {
    uses("BT /F 9 Tf (a) Tj ET", &[], "the font Helvetica shall be embedded");
    uses("BT /F 9 Tf 3 Tr (a) Tj ET", &[], "? fonts: the font Helvetica, used for invisible text");
    assert!(content("BT /F 9 Tf ET", &[]).is_empty(), "a font without text");
    let type3 = "/F<</Type/Font/Subtype/Type3/FontMatrix[1 0 0 1 0 0]/FontBBox[0 0 1 1]/CharProcs<</a 12 0 R>>/Encoding\
                 <</Differences[97/a]>>/FirstChar 97/LastChar 97/Widths[1]>>";
    let font = ("/F<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>", type3);
    let glyph = ("", "<<>>\nstream\n1 0 0 0 1 1 d1 0 0 1 1 re f");
    assert!(content("BT /F 9 Tf (a) Tj ET", &[font, glyph]).is_empty());
    uses("BT 1 0 0 rg /F 9 Tf (a) Tj ET", &[font, glyph], "a path uses DeviceRGB");
}

#[test]
fn graphics_states() {
    uses("/E gs", &[("/E<<>>", "/E<</TR/Identity>>")], "no transfer functions");
    uses("/E gs", &[("/E<<>>", "/E<</TR2/Identity>>")], "no transfer functions");
    uses("/E gs", &[("/E<<>>", "/E<</HT<</HalftoneType 1>>>>")], "? graphics states: page 1: a graphics state sets");
    assert!(content("/E gs", &[("/E<<>>", "/E<</TR2/Default/HT/Default/OPM 1/OP true>>")]).is_empty());
    assert!(content("", &[("/E<<>>", "/E<</TR/Identity>>")]).is_empty(), "a state that is not used");
}

#[test]
fn damaged_content() {
    uses("(", &[], "the content cannot be read");
    // Missing resources are no concern of this check.
    assert!(content("/No Do /No gs /No sh /No cs 0 0 9 9 re f", &[]).is_empty());
    assert!(content("Q Q Q 0 0 9 9 re f", &[]).is_empty());
}

#[test]
fn versions_of_profiles() {
    one(&[("\nICC", "\nICC 4.3")], "? colour: 7 0 R: the ICC profile has version 4.3");
    // Those that Telchar makes are fine.
    assert_eq!(IccProfile::srgb().unwrap().version(), (4, 1));
}

#[test]
fn print_areas() {
    let preferences = |entry: &str| format!("/Type/Catalog/ViewerPreferences<<{entry}>>");
    for key in ["ViewArea", "ViewClip", "PrintArea", "PrintClip"] {
        let trim = preferences(&format!("/{key}/TrimBox"));
        one(&[("/Type/Catalog", &trim)], &format!("? page boxes: {key} in the viewer preferences"));
        let crop = preferences(&format!("/{key}/CropBox"));
        assert_eq!(check(&[("/Type/Catalog", &crop)]), Vec::<String>::new());
    }
}

#[test]
fn newer_entries_that_change_the_print() {
    let state = |entry: &str| format!("/E<<{entry}>>");
    uses("/E gs", &[("/E<<>>", &state("/UseBlackPtComp/ON"))], "? graphics states: page 1: a graphics state has the");
    uses("/E gs", &[("/E<<>>", &state("/HTO[0 0]"))], "the entry HTO of PDF 2.0");
    assert!(content("/E gs", &[("/E<<>>", &state("/UseBlackPtComp/Default"))]).is_empty());
}

#[test]
fn overprinting_with_profiles() {
    let profile = ("/C/DeviceCMYK", "/C[/ICCBased 7 0 R]");
    let paint = "/E gs /C cs 1 0 0 0 scn 0 0 9 9 re f";
    uses(paint, &[profile, ("/E<<>>", "/E<</op true/OPM 1>>")], "? colour: page 1: a path overprints in mode 1");
    for entries in ["/op true/OPM 0", "/OPM 1", "/OP true/op false/OPM 1"] {
        assert!(content(paint, &[profile, ("/E<<>>", &format!("/E<<{entries}>>"))]).is_empty(), "{entries}");
    }
    // Colours without a profile are the usual case.
    assert!(content("/E gs 1 0 0 0 k 0 0 9 9 re f", &[("/E<<>>", "/E<</op true/OPM 1>>")]).is_empty());
}

#[test]
fn codes_without_glyphs() {
    let font = "/Type/Font/Subtype/Type1/BaseFont/Helvetica";
    let embedded = "/Type/Font/Subtype/TrueType/BaseFont/Inter/FirstChar 65/LastChar 65/Widths[700]/Encoding/WinAnsiEncoding\
                    /FontDescriptor<</Type/FontDescriptor/FontName/Inter/Flags 32/FontFile2 12 0 R>>";
    let with = |text: &str| content(text, &[(font, embedded), ("", "<<>>\nstream\nFONT")]);
    assert_eq!(with("BT /F 9 Tf (A) Tj ET"), Vec::<String>::new());
    let messages = with("BT /F 9 Tf (A\u{1}) Tj ET");
    assert!(messages.len() == 1 && messages[0].contains("1 codes shown with"), "{messages:?}");
}
