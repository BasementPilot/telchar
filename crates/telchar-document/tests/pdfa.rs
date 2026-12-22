//! PDF/A (ISO 19005): writing with `DocumentBuilder::pdf_a` and the rules of
//! `Document::check_pdfa`.
//!
//! With the environment variable `PDFA_CASES`, the files with faults are
//! written into that folder, so that `tools/verify_pdfa.py` can compare the
//! messages with those of another program.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::sync::atomic::{AtomicUsize, Ordering};
use telchar_document::{
    Annotation, AnnotationKind, AttachedFile, Document, DocumentBuilder, Field, FillRule, ImageSource, Layer, Metadata,
    NoteIcon, OutputIntent, OutputIntentSubtype, PageBuilder, PdfaLevel, Rect, Relationship, SignatureOptions, Target,
    TextField, TextStyle, Trapped, Widget, Xmp, XmpCategory, XmpProperty, XmpSchema,
};
use telchar_file::pki::Time;
use telchar_file::pki::cms::KeySigner;
use telchar_file::{Encryption, FileWriter, IncrementalUpdate, Random, TrailerInfo, Version, XrefMode};
use telchar_syntax::{Dictionary, Object, ObjectId, PdfDate, Stream, parse_object};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const CMYK: &[u8] = include_bytes!("../../../tests/fixtures/icc/TelcharTestCMYK.icc");
const LEVELS: [PdfaLevel; 7] =
    [PdfaLevel::A2b, PdfaLevel::A2u, PdfaLevel::A3b, PdfaLevel::A3u, PdfaLevel::A4, PdfaLevel::A4e, PdfaLevel::A4f];

fn date() -> PdfDate {
    PdfDate::utc(2026, 12, 17, 12, 0, 0).unwrap()
}

fn metadata() -> Metadata {
    Metadata {
        title: Some("Für das Archiv".into()),
        authors: vec!["A. Writer".into()],
        created: Some(date()),
        modified: Some(date()),
        trapped: Some(Trapped::False),
        ..Metadata::default()
    }
}

fn file() -> AttachedFile {
    AttachedFile::embedded("data.csv", b"a;b\n1;2\n".to_vec())
        .with_media_type("text/csv")
        .with_relationship(Relationship::Data)
        .with_modified(date())
}

/// Writes a document with one page that `draw` changes.
fn write(
    level: PdfaLevel,
    draw: impl FnOnce(&mut DocumentBuilder, &mut PageBuilder) -> telchar_syntax::Result<()>,
) -> Result<Vec<u8>, String> {
    let intent = OutputIntent::srgb().unwrap();
    let mut doc = DocumentBuilder::pdf_a(level, &metadata(), Some(&intent)).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(200.0, 200.0));
    if level == PdfaLevel::A4f {
        let file = doc.add_file(&file()).unwrap();
        doc.attach_file("data.csv", file).unwrap();
    }
    draw(&mut doc, &mut page).map_err(|e| e.message)?;
    doc.add_page(page).unwrap();
    doc.finish().map_err(|e| e.message)
}

#[test]
fn files_of_every_level() {
    for level in LEVELS {
        let bytes = write(level, |doc, page| {
            let font = doc.add_font(INTER.to_vec())?;
            page.content().fill_rgb(0.8, 0.1, 0.1).rect(10.0, 10.0, 180.0, 60.0).fill(FillRule::NonZero);
            page.content().fill_gray(0.0);
            page.draw_text(doc, font, 20.0, 20.0, 12.0, "Größe, für immer").map(|_| ())
        })
        .unwrap();
        let doc = Document::open(&bytes).unwrap();
        assert_eq!(doc.check(), [], "{level}");
        assert_eq!(doc.check_pdfa(level), [], "{level}");
        assert_eq!(doc.pdfa_level(), Some(level));
        let is_old = level.part() < 4;
        assert_eq!(doc.version(), if is_old { Version { major: 1, minor: 7 } } else { Version::PDF_2_0 });
        // PDF/A-4 has no information dictionary.
        assert_eq!(doc.file().trailer().contains_key("Info"), is_old);
        let xmp = doc.xmp().unwrap().unwrap();
        // Older parts need a description of pdf:Trapped.
        let described = xmp.properties.iter().any(|p| p.name() == "schemas");
        assert_eq!(described, is_old);
        // No level is another one, except that 2u includes 2b, and 3u includes 3b.
        for other in LEVELS {
            let is_included = level == other
                || [(PdfaLevel::A2u, PdfaLevel::A2b), (PdfaLevel::A3u, PdfaLevel::A3b)].contains(&(level, other));
            assert_eq!(doc.check_pdfa(other).is_empty(), is_included, "{level} as {other}");
        }
    }
}

#[test]
fn unfit_files_are_refused() {
    type Draw = fn(&mut DocumentBuilder, &mut PageBuilder) -> telchar_syntax::Result<()>;
    let cases: [(&str, Draw); 5] = [
        ("uses DeviceCMYK, which does not fit", |_, page| {
            page.content().fill_cmyk(0.0, 1.0, 0.0, 0.0).rect(0.0, 0.0, 9.0, 9.0).fill(FillRule::NonZero);
            Ok(())
        }),
        ("shall be in the AF of the document", |doc, _| {
            let file = doc.add_file(&AttachedFile::embedded("a.txt", *b"1").with_media_type("text/plain"))?;
            doc.attach_file("a.txt", file)
        }),
        ("action JavaScript", |doc, _| {
            doc.add_script("start", "app.beep();")?;
            Ok(())
        }),
        ("pdfaid:part", |doc, _| {
            let stream = Stream::new(
                parse_object(b"<</Type/Metadata/Subtype/XML>>").unwrap().as_dictionary().unwrap().clone(),
                Metadata::default().to_xmp().into_bytes(),
            );
            let id = doc.add_object(stream);
            doc.set_catalog_entry("Metadata", id)
        }),
        ("property", |doc, _| {
            let own = XmpProperty::new("http://ns.example.org/x/", "Own", "1").unwrap();
            doc.set_metadata(&Metadata { properties: vec![own], ..metadata() })
        }),
    ];
    for (expected, draw) in cases {
        let message = write(PdfaLevel::A3u, draw).expect_err(expected);
        assert!(message.contains(expected), "{expected}: {message}");
    }
    let mut doc = DocumentBuilder::pdf_a(PdfaLevel::A4, &metadata(), None).unwrap();
    doc.add_page(PageBuilder::new(Rect::from_size(9.0, 9.0))).unwrap();
    doc.set_encryption(Encryption::new("", "owner")).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("shall not be encrypted"));
}

#[test]
fn output_intents() {
    // Without an output intent, there is only device-independent colour.
    let mut doc = DocumentBuilder::pdf_a(PdfaLevel::A3b, &metadata(), None).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(99.0, 99.0));
    page.content().rect(0.0, 0.0, 9.0, 9.0).fill(FillRule::NonZero);
    doc.add_page(page).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("a path uses DeviceGray"));
    let other = OutputIntent::new(OutputIntentSubtype::PdfX, "Custom");
    assert!(DocumentBuilder::pdf_a(PdfaLevel::A3b, &metadata(), Some(&other)).is_err());
}

#[test]
fn own_properties_with_a_description() {
    let uri = "http://ns.example.org/archive/";
    let schema = XmpSchema::new("Archive", uri, "archive").with("Shelf", "Integer", XmpCategory::External, "Where");
    for shelf in ["12", "left"] {
        let properties =
            vec![XmpSchema::container(std::slice::from_ref(&schema)), XmpProperty::new(uri, "Shelf", shelf).unwrap()];
        let result = write(PdfaLevel::A3b, |doc, _| doc.set_metadata(&Metadata { properties, ..metadata() }));
        assert_eq!(result.is_ok(), shelf == "12", "{result:?}");
        if let Ok(bytes) = result {
            // The own description and that of pdf:Trapped.
            let xmp = Document::open(&bytes).unwrap().xmp().unwrap().unwrap();
            let schemas = xmp.properties.iter().find(|p| p.name() == "schemas").unwrap();
            assert_eq!(schemas.value.items().len(), 2);
        }
    }
}

#[test]
fn associated_files_annotations_and_fields() {
    for level in [PdfaLevel::A3b, PdfaLevel::A4f] {
        let bytes = write(level, |doc, page| {
            let font = doc.add_font(INTER.to_vec())?;
            let font = doc.add_field_font(font)?;
            let added = doc.add_file(&file())?;
            doc.attach_file("more.csv", added)?;
            doc.associate_file(added)?;
            page.add_link(Rect::new(1.0, 1.0, 9.0, 9.0), Target::Uri("https://example.org/".into()));
            let rect = Rect::new(20.0, 20.0, 40.0, 40.0);
            page.add_annotation(doc, Annotation::new(AnnotationKind::Rectangle { rect, interior: None, cloud: None }))?;
            let style = TextStyle::new(font, 10.0);
            let text = TextField { value: "Wert".into(), ..TextField::new(style) };
            let fields =
                [Field::text("text", text), Field::check_box("box", true), Field::button("button", style, "OK", None)];
            for (field, y) in fields.into_iter().zip([50.0, 80.0, 110.0]) {
                let field = doc.add_field(field)?;
                page.add_widget(doc, field, Widget::new(Rect::new(20.0, y, 80.0, y + 20.0)))?;
            }
            Ok(())
        });
        bytes.unwrap_or_else(|e| panic!("{level}: {e}"));
    }
}

#[test]
fn layers_and_comments() {
    for level in LEVELS {
        let bytes = write(level, |doc, page| {
            let shown = doc.add_layer(Layer::new("Shown"))?;
            let hidden = doc.add_layer(Layer { visible: false, ..Layer::new("Hidden") })?;
            for layer in [shown, hidden] {
                page.begin_layer(layer).content().rect(0.0, 0.0, 9.0, 9.0).fill(FillRule::NonZero);
                page.end_layer();
            }
            let note =
                Annotation::new(AnnotationKind::Note { position: (90.0, 90.0), icon: NoteIcon::Note, open: false });
            page.add_annotation(doc, Annotation { contents: Some("A note".into()), ..note })?;
            let font = doc.add_font(INTER.to_vec())?;
            let style = TextStyle::new(doc.add_field_font(font)?, 10.0);
            let field = doc.add_field(Field::radio("choice", Some("a")))?;
            for (option, x) in [("a", 20.0), ("b", 50.0)] {
                page.add_widget(doc, field, Widget::new(Rect::new(x, 150.0, x + 9.0, 159.0)).with_option(option))?;
            }
            let list = doc.add_field(Field::text("notes", TextField::new(style)))?;
            page.add_widget(doc, list, Widget::new(Rect::new(80.0, 150.0, 120.0, 170.0))).map(|_| ())
        })
        .unwrap_or_else(|e| panic!("{level}: {e}"));
        assert_eq!(Document::open(&bytes).unwrap().check(), [], "{level}");
    }
}

#[test]
fn embedded_files_that_are_pdfa() {
    let embed_in = |level: PdfaLevel, data: Vec<u8>| {
        write(level, |doc, _| {
            let file = doc.add_file(
                &AttachedFile::embedded("a.pdf", data)
                    .with_media_type("application/pdf")
                    .with_relationship(Relationship::Source)
                    .with_modified(date()),
            )?;
            doc.attach_file("a.pdf", file)
        })
    };
    let embed = |data| embed_in(PdfaLevel::A4, data);
    let inner = write(PdfaLevel::A4, |_, _| Ok(())).unwrap();
    for level in [PdfaLevel::A2b, PdfaLevel::A2u] {
        let older = write(level, |_, _| Ok(())).unwrap();
        embed(older.clone()).unwrap();
        let nested = embed_in(PdfaLevel::A2b, older).unwrap();
        embed_in(PdfaLevel::A2b, nested).unwrap();
        let newer = write(PdfaLevel::A3b, |_, _| Ok(())).unwrap();
        for other in [b"text".to_vec(), inner.clone(), newer] {
            assert!(embed_in(level, other).unwrap_err().contains("PDF/A-2 only permits"));
        }
    }
    let nested = embed(inner.clone()).unwrap();
    embed(nested).unwrap();
    assert!(embed(b"text".to_vec()).unwrap_err().contains("only PDF/A-4f permits"));
    let old = write(PdfaLevel::A3b, |_, _| Ok(())).unwrap();
    assert!(embed(old).unwrap_err().contains("only PDF/A-4f permits"));
    // The claim alone is not enough.
    let at = inner.windows(5).position(|w| w == b"%%EOF").unwrap();
    let damaged = [&inner[..at], b"%%EOF\n\n\n"].concat();
    assert!(embed(damaged).unwrap_err().contains("no data after the last %%EOF"));
}

// ---- Files with faults, written object by object ----

const XMP: &str = "<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?><x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' \
xmlns:dc='http://purl.org/dc/elements/1.1/' xmlns:pdfaid='http://www.aiim.org/pdfa/ns/id/'>\
<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Title</rdf:li></rdf:Alt></dc:title>ID\
</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end='w'?>";

/// The objects from number 1 on; a line `stream` precedes the data of a stream.
const OBJECTS: [&str; 13] = [
    "<</Type/Catalog/Pages 2 0 R/Metadata 4 0 R/OutputIntents[5 0 R]/Names<</EmbeddedFiles<</Names[(a.xml) 11 0 R]>>>>\
     /AF[11 0 R]>>",
    "<</Type/Pages/Kids[3 0 R]/Count 1>>",
    "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 6 0 R\
     /Resources<</XObject<</X 8 0 R>>/ColorSpace<</C/DeviceRGB>>/ExtGState<</E<<>>>>>>>>",
    "<</Type/Metadata/Subtype/XML>>\nstream\nXMP",
    "<</Type/OutputIntent/S/GTS_PDFA1/OutputConditionIdentifier(sRGB)/Info(sRGB)/DestOutputProfile 7 0 R>>",
    "<<>>\nstream\n0 0 9 9 re f",
    "<</N 3>>\nstream\nICC",
    "<</Type/XObject/Subtype/Form/BBox[0 0 9 9]/Resources<<>>>>\nstream\n0 0 9 9 re f",
    "<</Type/XObject/Subtype/Image/Width 1/Height 1/BitsPerComponent 8/ColorSpace/DeviceGray>>\nstream\n0",
    "<</N 4>>\nstream\nCMYK",
    "<</Type/Filespec/F(a.xml)/UF(a.xml)/AFRelationship/Data/EF<</F 12 0 R>>>>",
    "<</Type/EmbeddedFile/Subtype/text#2Fxml/Params<</ModDate(D:20261217120000Z)>>>>\nstream\n<a/>",
    "<</Type/XObject/Subtype/Form/BBox[0 0 9 9]>>\nstream\n",
];

static CASES: AtomicUsize = AtomicUsize::new(0);

/// The messages after replacements in the objects.
fn check(level: PdfaLevel, changes: &[(&str, &str)]) -> Vec<String> {
    let messages = check_bytes(level, build(level, changes));
    // PDF/A-2 has the same rules as PDF/A-3, except for embedded files.
    let is_different =
        |text: &str| ["EF", "AF", "Filespec", "xml", "pdfaid"].iter().any(|word| text.contains(word)) || text == ">3<";
    if level == PdfaLevel::A3b && !changes.iter().any(|(from, to)| is_different(from) || is_different(to)) {
        let level = PdfaLevel::A2b;
        let other = check_bytes(level, build(level, &[changes, &[NO_EMBEDDED]].concat()));
        assert_eq!(messages, other.iter().map(|m| m.replace("PDF/A-2", "PDF/A-3")).collect::<Vec<_>>());
    }
    messages
}

fn check_bytes(level: PdfaLevel, bytes: Vec<u8>) -> Vec<String> {
    let found = Document::open(&bytes).unwrap().check_pdfa(level);
    let messages: Vec<String> = found.iter().map(|d| d.to_string().replace("PDF/A ", "")).collect();
    if let Ok(folder) = std::env::var("PDFA_CASES") {
        let number = CASES.fetch_add(1, Ordering::Relaxed);
        let name = level.to_string().replace("PDF/A-", "");
        let path = std::path::Path::new(&folder).join(format!("{number:03}-{name}"));
        std::fs::write(path.with_extension("pdf"), &bytes).unwrap();
        std::fs::write(path.with_extension("txt"), messages.join("\n")).unwrap();
    }
    messages
}

fn build(level: PdfaLevel, changes: &[(&str, &str)]) -> Vec<u8> {
    let id = |number: usize| ObjectId::new(u32::try_from(number).unwrap(), 0).unwrap();
    let mut sources = OBJECTS.map(str::to_owned).to_vec();
    let conformance = level.conformance().map(|c| format!("<pdfaid:conformance>{c}</pdfaid:conformance>"));
    let revision = if level.part() == 4 { "<pdfaid:rev>2020</pdfaid:rev>" } else { "" };
    let claim =
        format!("<pdfaid:part>{}</pdfaid:part>{}{revision}", level.part(), conformance.as_deref().unwrap_or_default());
    sources[3] = sources[3].replace("XMP", &XMP.replace("ID</rdf", &format!("{claim}</rdf")));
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
    let version = if level.part() == 4 { Version::PDF_2_0 } else { Version { major: 1, minor: 7 } };
    let mut file = FileWriter::new(version);
    file.set_xref_mode(XrefMode::Table).unwrap();
    sources.iter().for_each(|_| _ = file.reserve());
    for (number, source) in (1..).zip(&sources) {
        let (object, data) = source.split_once("\nstream\n").map_or((source.as_str(), None), |(o, d)| (o, Some(d)));
        let object = parse_object(object.as_bytes()).unwrap();
        match (object, data) {
            (Object::Dictionary(dict), Some(data)) => {
                let data = match data {
                    "ICC" => telchar_document::IccProfile::srgb().unwrap().data().to_vec(),
                    "CMYK" => CMYK.to_vec(),
                    "FONT" => INTER.to_vec(),
                    other => other.as_bytes().to_vec(),
                };
                file.set(id(number), Stream::new(dict, data)).unwrap();
            }
            (other, _) => file.set(id(number), other).unwrap(),
        }
    }
    file.write(&TrailerInfo { root: id(1), info: None }).unwrap()
}

/// The level that permits most of what is not under test.
fn other(part: u8) -> PdfaLevel {
    if part == 3 { PdfaLevel::A3b } else { PdfaLevel::A4f }
}

/// Exactly one message in both parts, which contains the text.
#[track_caller]
fn both(changes: &[(&str, &str)], expected: &str) {
    part(3, changes, expected);
    part(4, changes, expected);
}

#[track_caller]
fn part(number: u8, changes: &[(&str, &str)], expected: &str) {
    let messages = check(other(number), changes);
    let fits = messages.len() == 1 && messages[0].contains(expected);
    assert!(fits, "part {number}, {expected:?}: {messages:#?}");
}

#[track_caller]
fn clean(number: u8, changes: &[(&str, &str)]) {
    let messages = check(other(number), changes);
    assert!(messages.is_empty(), "part {number}: {messages:#?}");
}

#[test]
fn the_unchanged_files_are_clean() {
    clean(3, &[]);
    clean(4, &[]);
}

#[test]
fn identification_rules() {
    both(&[("<pdfaid:conformance>", "<pdfaid:conformance>X")], "does not stand for");
    part(3, &[(">3<", ">2<")], "pdfaid:part is \"2\", not 3");
    part(3, &[("<pdfaid:part>3</pdfaid:part>", "")], "shall contain pdfaid:part");
    part(4, &[(">2020<", ">2021<")], "pdfaid:rev shall be 2020");
    part(4, &[("<pdfaid:rev>2020</pdfaid:rev>", "")], "pdfaid:rev shall be 2020");
    let stated = "<pdfaid:rev>2020</pdfaid:rev><pdfaid:conformance>B</pdfaid:conformance>";
    let messages = check(PdfaLevel::A4, &[("<pdfaid:rev>2020</pdfaid:rev>", stated), NO_FILE, NO_NAMES, NO_EMBEDDED]);
    assert!(messages.len() == 1 && messages[0].contains("does not stand for PDF/A-4"), "{messages:?}");
}

const NO_EMBEDDED: (&str, &str) = ("/EF<</F 12 0 R>>", "");
const NO_FILE: (&str, &str) = ("/AF[11 0 R]", "");
const NO_NAMES: (&str, &str) = ("/Names<</EmbeddedFiles<</Names[(a.xml) 11 0 R]>>>>", "");

#[test]
fn metadata_rules() {
    both(&[("id='W5M", "bytes='9' id='W5M")], "shall not have the attribute bytes");
    both(&[("id='W5M", "encoding='UTF-8' id='W5M")], "shall not have the attribute encoding");
    let own = |text: &str| format!("<n:Own xmlns:n='http://ns.example.org/'>{text}</n:Own><dc:title>");
    part(3, &[("<dc:title>", &own("1"))], "Own");
    clean(4, &[("<dc:title>", &own("1"))]);
    // Metadata of other objects follow the same rules.
    let stream = format!(
        "<</Type/Metadata/Subtype/XML>>\nstream\n{}",
        XMP.replace("ID</rdf", "<n:Own xmlns:n='http://ns.example.org/'>1</n:Own></rdf")
    );
    let form =
        ("/Type/XObject/Subtype/Form/BBox[0 0 9 9]/Resources", "/Metadata 14 0 R/Subtype/Form/BBox[0 0 9 9]/Resources");
    part(3, &[form, ("", &stream)], "the metadata of object 8 0 R");
    clean(4, &[form, ("", &stream)]);
    let messages = check(PdfaLevel::A3b, &[("/Metadata 4 0 R", "")]);
    assert!(messages.len() == 1 && messages[0].contains("shall have a metadata stream"), "{messages:?}");
}

#[test]
fn output_intent_rules() {
    let missing = ("/DestOutputProfile 7 0 R", "");
    both(&[missing], "a path uses DeviceGray");
    let second = "<</Type/OutputIntent/S/GTS_PDFX/OutputConditionIdentifier(x)/DestOutputProfile 10 0 R>>";
    both(&[("[5 0 R]", "[5 0 R 14 0 R]"), ("", second)], "shall have the same profile object");
    let reference = "/Info(sRGB)/DestOutputProfileRef<<>>";
    part(4, &[("/Info(sRGB)", reference)], "not referred to");
    clean(3, &[("/Info(sRGB)", reference)]);
    part(3, &[("/Info(sRGB)", reference), ("GTS_PDFA1", "GTS_PDFX"), BLACK], "not referred to");
    // Pages of PDF/A-4 can have their own.
    let page = ("/MediaBox", "/OutputIntents[14 0 R]/MediaBox");
    let own = "<</Type/OutputIntent/S/GTS_PDFA1/OutputConditionIdentifier(x)/DestOutputProfile 10 0 R>>";
    clean(4, &[page, ("", own)]);
    clean(4, &[page, ("", own), CONTENT, ("", "<<>>\nstream\n1 0 0 0 k 0 0 9 9 re f")]);
    let rgb = ("", "<<>>\nstream\n1 0 0 rg 0 0 9 9 re f");
    part(4, &[page, ("", own), CONTENT, rgb], "uses DeviceRGB");
}

/// Content in device-independent black.
const BLACK: (&str, &str) = ("/Contents 6 0 R", "");
const CONTENT: (&str, &str) = ("/Contents 6 0 R", "/Contents 15 0 R");

#[test]
fn colours_that_are_only_chosen() {
    for number in [3, 4] {
        for operators in ["1 0 0 0 k", "0 0 0 1 K", "/DeviceCMYK cs", "q 1 0 0 0 K Q 0 0 9 9 re n"] {
            uses(number, operators, &[], "is chosen, though nothing is painted with it");
        }
        uses(number, "1 0 0 0 k 0 0 9 9 re f", &[], "a path uses DeviceCMYK");
    }
}

/// Content of the page in place of a black rectangle.
fn content(number: u8, operators: &str, changes: &[(&str, &str)]) -> Vec<String> {
    let data = format!("<<>>\nstream\n{operators}");
    let page = ("/Contents 6 0 R", "/Contents 14 0 R");
    check(other(number), &[&[page, ("", data.as_str())], changes].concat())
}

#[track_caller]
fn uses(number: u8, operators: &str, changes: &[(&str, &str)], expected: &str) {
    let messages = content(number, operators, changes);
    let fits = messages.len() == 1 && messages[0].contains(expected);
    assert!(fits, "part {number}: {operators}: {expected}: {messages:#?}");
}

#[track_caller]
fn fine(number: u8, operators: &str, changes: &[(&str, &str)]) {
    let messages = content(number, operators, changes);
    assert!(messages.is_empty(), "part {number}: {operators}: {messages:#?}");
}

const C: &str = "/C/DeviceRGB";

#[test]
fn colour_rules() {
    const PAINT: &str = "/C cs 1 scn 0 0 9 9 re f";
    for number in [3, 4] {
        uses(number, "1 0 0 0 k 0 0 9 9 re f", &[], "a path uses DeviceCMYK");
        fine(number, "1 0 0 rg 0 0 9 9 re f 0 g 0 0 9 9 re f", &[]);
        let spot = "/C[/Separation/Gold/DeviceCMYK<</FunctionType 2/Domain[0 1]/C0[0 0 0 0]/C1[0 0 1 0]/N 1>>]";
        uses(number, PAINT, &[(C, spot)], "DeviceCMYK");
        let spot =
            spot.replace("DeviceCMYK", "DeviceRGB").replace("[0 0 0 0]", "[1 1 1]").replace("[0 0 1 0]", "[1 1 0]");
        fine(number, PAINT, &[(C, &spot)]);
        let different = format!("{spot}/D{}", spot[2..].replace("[1 1 0]", "[1 0 0]"));
        uses(number, "/C cs 1 scn 0 0 9 9 re f /D cs 1 scn 0 0 9 9 re f", &[(C, &different)], "different alternate");
        let device_n = |attributes: &str| {
            format!("/C[/DeviceN[/Gold]/DeviceRGB<</FunctionType 2/Domain[0 1]/C0[1 1 1]/C1[1 1 0]/N 1>>{attributes}]")
        };
        uses(number, PAINT, &[(C, &device_n(""))], "is not in its Colorants");
        let colorants = format!("<</Colorants<</Gold{}>>>>", &spot[2..]);
        fine(number, PAINT, &[(C, &device_n(&colorants))]);
        uses(number, PAINT, &[(C, "/C[/Wrong]")], "a colour space cannot be read");
    }
}

#[test]
fn profiles_and_overprinting() {
    const PAINT: &str = "/C cs 1 0 0 0 scn 0 0 9 9 re f";
    let profile = (C, "/C[/ICCBased 10 0 R]");
    fine(3, PAINT, &[profile]);
    // PDF/A-4 demands DeviceCMYK for the profile of the output intent.
    let same = ("DestOutputProfile 7 0 R", "DestOutputProfile 10 0 R");
    fine(4, PAINT, &[profile]);
    uses(4, PAINT, &[profile, same], "has the CMYK profile of the output intent");
    fine(3, PAINT, &[profile, same]);
    for number in [3, 4] {
        let mode = |entries: &str| format!("/E<<{entries}>>");
        let paint = format!("/E gs {PAINT}");
        uses(number, &paint, &[profile, ("/E<<>>", &mode("/op true/OPM 1"))], "overprints in mode 1");
        fine(number, &paint, &[profile, ("/E<<>>", &mode("/op true/OPM 0"))]);
        fine(number, &paint, &[profile, ("/E<<>>", &mode("/op false/OPM 1"))]);
    }
}

#[test]
fn graphics_rules() {
    const PAINT: &str = "/E gs 0 0 9 9 re f";
    for number in [3, 4] {
        for (entry, expected) in [
            ("/TR/Identity", "no transfer functions"),
            ("/TR2/Identity", "no transfer functions"),
            ("/BM/Shiny", "a blend mode is not one"),
            ("/HT<</HalftoneType 6>>", "shall have the type 1 or 5"),
            ("/HT<</HalftoneType 1/HalftoneName(a)/Frequency 60/Angle 0/SpotFunction/Round>>", "HalftoneName"),
            (
                "/HT<</HalftoneType 1/TransferFunction/Identity/Frequency 60/Angle 0/SpotFunction/Round>>",
                "TransferFunction where it is not required",
            ),
        ] {
            uses(number, PAINT, &[("/E<<>>", &format!("/E<<{entry}>>"))], expected);
        }
        fine(number, PAINT, &[("/E<<>>", "/E<</TR2/Default/BM/Multiply/RI/Perceptual>>")]);
        uses(number, "BX 1 2 strange EX", &[], "the operator strange does not exist");
        uses(number, "/Y Do", &[], "/Y (XObject) is not in the resources");
        uses(
            number,
            "/X Do",
            &[("/X 8 0 R", "/X 13 0 R"), ("[0 0 9 9]>>\nstream\n", "[0 0 9 9]>>\nstream\n/E gs")],
            "only in the resources around",
        );
    }
    // The page itself needs the resources, not only the node above it.
    let above = [("/Type/Pages", "/Type/Pages/Resources<</ExtGState<</E<<>>>>>>"), ("/Resources<</XO", "/Other<</XO")];
    for number in [3, 4] {
        uses(number, PAINT, &above, "/E (ExtGState) is only in the resources around");
        fine(number, "0 0 9 9 re f", &above);
    }
    uses(3, PAINT, &[("/E<<>>", "/E<</HTP[0 0]>>")], "shall not have the entry HTP");
    uses(4, PAINT, &[("/E<<>>", "/E<</HTO[0 0]>>")], "shall not have the entry HTO");
    uses(3, "/Strange ri 0 0 9 9 re f", &[], "the rendering intent is not one");
    uses(3, PAINT, &[("/E<<>>", "/E<</RI/Strange>>")], "the rendering intent is not one");
    fine(4, "/Strange ri 0 0 9 9 re f", &[]);
    let deep = |n: usize| format!("{}{}", "q ".repeat(n), "Q ".repeat(n));
    fine(3, &deep(28), &[]);
    uses(3, &deep(29), &[], "q is nested more than 28 times");
    fine(4, &deep(29), &[]);
}

#[test]
fn image_rules() {
    let image = ("/X 8 0 R", "/X 9 0 R");
    let gray = "/BitsPerComponent 8/ColorSpace/DeviceGray";
    for number in [3, 4] {
        fine(number, "/X Do", &[image]);
        for (entries, expected) in [
            ("/Interpolate true", "shall not be interpolated"),
            ("/Alternates[]", "shall not have the entry Alternates"),
            ("/OPI<<>>", "shall not have the entry OPI"),
        ] {
            uses(number, "/X Do", &[image, (gray, &format!("{gray}{entries}"))], expected);
        }
        uses(number, "/X Do", &[image, (gray, "/ImageMask true/BitsPerComponent 2")], "BitsPerComponent");
        let masked = format!("{gray}/Mask 15 0 R");
        let mask = |bits: u8| {
            format!(
                "<</Type/XObject/Subtype/Image/Width 1/Height 1/ImageMask true/BitsPerComponent {bits}>>\nstream\n0"
            )
        };
        fine(number, "/X Do", &[image, (gray, &masked), ("", &mask(1))]);
        uses(number, "/X Do", &[image, (gray, &masked), ("", &mask(8))], "BitsPerComponent");
        fine(number, "BI /W 1 /H 1 /BPC 8 /CS /G /F /AHx ID 00> EI", &[]);
        uses(number, "BI /W 1 /H 1 /BPC 8 /CS /G /I true ID 0 EI", &[], "shall not be interpolated");
        uses(number, "BI /W 1 /H 1 /BPC 8 /CS /G /F /LZW ID \u{1}\u{2} EI", &[], "a filter that is not permitted");
    }
    uses(3, "/X Do", &[image, (gray, &format!("{gray}/Intent/Strange"))], "the rendering intent is not one");
}

#[test]
fn transparency_rules() {
    // Black of a calibrated space, so that no output intent is necessary.
    let gray = (C, "/C[/CalGray<</WhitePoint[0.95 1 1.09]>>]");
    let intent = ("/OutputIntents[5 0 R]", "");
    let paint = "/E gs /C cs 0 sc 0 0 9 9 re f";
    for number in [3, 4] {
        fine(number, paint, &[gray, intent]);
        let state = ("/E<<>>", "/E<</ca 0.5>>");
        uses(number, paint, &[gray, intent, state], "needs an output intent or a colour space for blending");
        fine(number, paint, &[gray, state]);
        let group = ("/MediaBox", "/Group<</S/Transparency/CS[/ICCBased 7 0 R]>>/MediaBox");
        fine(number, paint, &[gray, intent, state, group]);
        // The space of a group is a colour like others.
        let group = |space: &str| format!("[0 0 9 9]/Group<</S/Transparency/CS{space}>>/Resources");
        let form = "[0 0 9 9]/Resources";
        fine(number, "/X Do", &[(form, &group("/DeviceRGB"))]);
        uses(number, "/X Do", &[(form, &group("/DeviceCMYK"))], "a transparency group blends in DeviceCMYK");
        let page = "/MediaBox[0 0 200 200]/Group<</S/Transparency/CS/DeviceCMYK>>";
        let messages = content(number, "0 0 9 9 re f", &[("/MediaBox[0 0 200 200]", page)]);
        assert!(messages.iter().any(|m| m.contains("blends in DeviceCMYK")), "{messages:?}");
    }
    // In PDF/A-4, the space of the group around stands for device colours.
    let outer = ("/MediaBox", "/Group<</S/Transparency/CS[/ICCBased 10 0 R]>>/MediaBox");
    let inner = ("", "<</Type/XObject/Subtype/Form/BBox[0 0 9 9]/Resources<<>>>>\nstream\n1 0 0 0 k 0 0 9 9 re f");
    uses(3, "/X Do", &[outer, ("/X 8 0 R", "/X 15 0 R"), inner], "DeviceCMYK");
    fine(4, "/X Do", &[outer, ("/X 8 0 R", "/X 15 0 R"), inner]);
}

const FONT: &str = "/Type/Font/Subtype/TrueType/BaseFont/Inter/FirstChar 65/LastChar 65/Widths[WIDTH]/Encoding\
/WinAnsiEncoding/FontDescriptor<</Type/FontDescriptor/FontName/Inter/Flags 32/FontBBox[0 0 1000 1000]/ItalicAngle 0\
/Ascent 900/Descent -200/CapHeight 700/StemV 80/FontFile2 15 0 R>>";

/// Text with a simple font after a change in its dictionary.
fn text(level: PdfaLevel, operators: &str, from: &str, to: &str) -> Vec<String> {
    text_with(level, operators, from, to, "<<>>")
}

fn text_with(level: PdfaLevel, operators: &str, from: &str, to: &str, more: &str) -> Vec<String> {
    let inter = telchar_fonts::Font::parse(INTER).unwrap();
    let advance = f64::from(inter.advance(inter.glyph_index('A').unwrap()));
    let width = advance * 1000.0 / f64::from(inter.metrics().units_per_em);
    let font = FONT.replace("WIDTH", &format!("{width:.3}"));
    assert!(from.is_empty() || font.contains(from), "{from}");
    let font = if from.is_empty() { font } else { font.replace(from, to) };
    let data = format!("<<>>\nstream\nBT /F 12 Tf {operators} ET");
    let resources = format!("/Font<</F<<{font}>>>>/XObject<<");
    let program = "<<>>\nstream\nFONT";
    check(
        level,
        &[("/Contents 6 0 R", "/Contents 14 0 R"), ("/XObject<<", &resources), ("", &data), ("", program), ("", more)],
    )
}

#[test]
fn font_rules() {
    // A-3u demands characters for all codes, A-4 does not, but no wrong ones.
    let latin = "/Encoding/WinAnsiEncoding/FontDescriptor<</Type/FontDescriptor/FontName/Inter/Flags 32";
    let symbolic = "/FontDescriptor<</Type/FontDescriptor/FontName/Inter/Flags 4";
    let wrong = format!("/ToUnicode 16 0 R{symbolic}");
    let map = "<<>>\nstream\n1 beginbfchar <41><FEFF> endbfchar";
    for (level, is_complete, is_valid) in
        [(PdfaLevel::A3b, false, false), (PdfaLevel::A3u, true, true), (PdfaLevel::A4, false, true)]
    {
        let with = |to: &str| {
            let messages = text_with(level, "(A) Tj", latin, to, map);
            messages.iter().any(|m| m.contains("ToUnicode"))
        };
        assert_eq!((with(symbolic), with(&wrong)), (is_complete, is_valid), "{level}");
    }
    for level in [PdfaLevel::A3u, PdfaLevel::A4f] {
        assert_eq!(text(level, "(A) Tj", "", ""), Vec::<String>::new());
        for (from, to, expected) in [
            ("/FontFile2 15 0 R", "", "shall be embedded"),
            ("Widths[", "Widths[1", "has other widths than its program"),
            ("/Widths[", "/Widths[0 ", "shall have FirstChar, LastChar and as many Widths"),
            ("/Type/Font/Subtype", "/Subtype", "shall have the Type Font"),
            ("/Encoding/WinAnsiEncoding", "", "Encoding"),
        ] {
            let messages = text(level, "(A) Tj", from, to);
            assert!(messages.iter().any(|m| m.contains(expected)), "{level}: {expected}: {messages:#?}");
        }
        let damaged = "<</Filter/FlateDecode>>\nstream\nx";
        let messages = text_with(level, "(A) Tj", "/FontFile2 15 0 R", "/FontFile2 16 0 R", damaged);
        assert!(messages.iter().any(|m| m.contains("cannot be read: ")), "{messages:?}");
        // Invisible text needs no font program, but it needs glyphs.
        assert_eq!(text(level, "3 Tr (A) Tj", "/FontFile2 15 0 R", ""), Vec::<String>::new());
        let without = text(level, "<01> Tj", "", "");
        assert!(without.iter().any(|m| m.contains(".notdef")), "{without:?}");
    }
}

#[test]
fn file_structure_rules() {
    for number in [3, 4] {
        let level = other(number);
        let bytes = build(level, &[]);
        let replaced = |from: &str, to: &str| {
            let at = bytes.windows(from.len()).position(|w| w == from.as_bytes()).unwrap();
            [&bytes[..at], to.as_bytes(), &bytes[at + from.len()..]].concat()
        };
        let check = |bytes: Vec<u8>, expected: &str| {
            let messages = check_bytes(level, bytes);
            let fits = messages.len() == 1 && messages[0].contains(expected);
            assert!(fits, "part {number}, {expected:?}: {messages:#?}");
        };
        check([bytes.as_slice(), b"\n\n"].concat(), "no data after the last %%EOF");
        check([b"\n", bytes.as_slice()].concat(), "at the start of the file");
        // Replacements of the same length keep all offsets.
        check(replaced("6 0 obj\n", "6 0 obj "), "an EOL marker shall follow obj");
        let joined = check_bytes(level, replaced("\n6 0 obj\n", " 6 0 obj\n"));
        assert!(joined.iter().any(|m| m.contains("before the object number")), "{joined:?}");
        check(replaced("(a.xml)", "<61313>"), "odd number of digits");
        let binary = bytes.iter().position(|b| *b > 127).unwrap();
        let mut text = bytes.clone();
        text[binary] = b'a';
        check(text, "four bytes above 127");
        let messages = check_bytes(level, replaced("/ID", "/IE"));
        assert!(messages.iter().any(|m| m.contains("shall have an ID")), "{messages:?}");
        let version = if number == 3 { ("%PDF-1.7", "%PDF-2.0") } else { ("%PDF-2.0", "%PDF-1.7") };
        let messages = check_bytes(level, replaced(version.0, version.1));
        assert!(messages.iter().any(|m| m.contains("the version in the header")), "{messages:?}");
    }
}

#[test]
fn stream_rules() {
    for number in [3, 4] {
        for (source, expected) in [
            ("<</Filter/LZWDecode>>\nstream\n\u{1}", "the filter /LZWDecode shall not be used"),
            ("<</Subtype/Form/BBox[0 0 9 9]/Ref<<>>>>\nstream\n", "reference XObjects"),
            ("<</Subtype/Form/BBox[0 0 9 9]/OPI<<>>>>\nstream\n", "OPI"),
            ("<</Subtype/Form/BBox[0 0 9 9]/Subtype2/PS>>\nstream\n", "PostScript"),
        ] {
            part(number, &[("", source)], expected);
        }
        let external = check(other(number), &[("", "<</F(a)/Length 0>>\nstream\n")]);
        assert!(external.iter().any(|m| m.contains("in another file")), "{external:?}");
        clean(number, &[("", "<</Filter[/ASCIIHexDecode/RunLengthDecode]>>\nstream\n80>")]);
    }
}

#[test]
fn limits_of_part_3() {
    let long = |n: usize| format!("<</Text({})>>", "a".repeat(n));
    clean(3, &[("", &long(32767))]);
    part(3, &[("", &long(32768))], "a string is longer than 32767 bytes");
    clean(4, &[("", &long(32768))]);
    part(3, &[("", &format!("/{}", "n".repeat(128)))], "a name is longer than 127 bytes");
    part(3, &[("", "2147483648")], "an integer does not fit into 32 bits");
    clean(3, &[("", "-2147483648")]);
    part(3, &[("[0 0 200 200]", "[0 0 200 14401]")], "the sides of MediaBox shall be between 3 and 14400 units");
    part(3, &[("/MediaBox", "/CropBox[0 0 2 9]/MediaBox")], "the sides of CropBox");
    clean(4, &[("[0 0 200 200]", "[0 0 200 14401]")]);
}

#[test]
fn annotation_rules() {
    let annotation = |source: &str| format!("/Annots[<</Type/Annot/Rect[1 1 9 9]{source}>>]/MediaBox");
    for number in [3, 4] {
        let one = |source: &str, expected: &str| part(number, &[("/MediaBox", &annotation(source))], expected);
        clean(number, &[("/MediaBox", &annotation("/Subtype/Square/F 4/AP<</N 8 0 R>>"))]);
        clean(number, &[("/MediaBox", &annotation("/Subtype/Link/F 4"))]);
        clean(number, &[("/MediaBox", &annotation("/Subtype/Popup"))]);
        one("/Subtype/Square/AP<</N 8 0 R>>", "the flags (F) are missing");
        for flags in [0, 5, 6, 36, 260] {
            one(&format!("/Subtype/Square/F {flags}/AP<</N 8 0 R>>"), "shall be printed, and not be hidden");
        }
        one("/Subtype/Square/F 4", "there shall be an appearance");
        one("/Subtype/Square/F 4/AP<</N 8 0 R/D 8 0 R>>", "AP shall only contain N");
        one("/Subtype/Square/F 4/AP<</N<</A 8 0 R>>>>", "N in AP shall be a stream");
        one("/Subtype/Movie/F 4/AP<</N 8 0 R>>", "does not permit this type");
        one("/Subtype/Widget/FT/Btn/T(a)/F 4/AP<</N 8 0 R>>", "shall be a dictionary with a stream for each state");
        one("/Subtype/Widget/FT/Tx/T(a)/F 4/AP<</N 8 0 R>>/A<</S/URI/URI(a)>>", "shall not have an action (A)");
    }
    let own = "/Subtype/Square/F 4/AP<</N 8 0 R>>/AA<</EVENT<</S/URI/URI(a)>>>>";
    for (number, event, is_fine) in [(3, "E", true), (4, "E", true), (4, "PO", false)] {
        let change = annotation(&own.replace("EVENT", event));
        match is_fine {
            true => clean(number, &[("/MediaBox", &change)]),
            false => part(number, &[("/MediaBox", &change)], "additional actions"),
        }
    }
    let attachment = annotation("/Subtype/FileAttachment/F 4/FS 11 0 R/AP<</N 8 0 R>>");
    let change = [("/MediaBox", attachment.as_str())];
    clean(3, &change);
    clean(4, &change);
    let messages = check(PdfaLevel::A4e, &change);
    assert!(messages.iter().any(|m| m.contains("PDF/A-4e does not permit this type")), "{messages:?}");
}

#[test]
fn action_rules() {
    let open = |action: &str| format!("/Type/Catalog/OpenAction<<{action}>>");
    for number in [3, 4] {
        clean(number, &[("/Type/Catalog", &open("/S/URI/URI(https://example.org)"))]);
        clean(number, &[("/Type/Catalog", &open("/S/Named/N/LastPage"))]);
        part(number, &[("/Type/Catalog", &open("/S/Named/N/Print"))], "a named action shall go");
        part(number, &[("/Type/Catalog", &open("/S/ResetForm"))], "does not permit the action ResetForm");
        let sequence = open("/S/Named/N/LastPage/Next<</S/Hide/T(a)>>");
        part(number, &[("/Type/Catalog", &sequence)], "does not permit the action Hide");
        part(number, &[("/Type/Catalog", "/Type/Catalog/Requirements[]")], "Requirements");
        part(number, &[("/MediaBox", "/PresSteps<<>>/MediaBox")], "PresSteps");
        part(number, &[("/Names<<", "/Names<</AlternatePresentations<<>>")], "AlternatePresentations");
    }
    let script = open("/S/JavaScript/JS(1)");
    part(3, &[("/Type/Catalog", &script)], "does not permit the action JavaScript");
    clean(4, &[("/Type/Catalog", &script)]);
    let event = ("/MediaBox", "/AA<</O<</S/Named/N/LastPage>>>>/MediaBox");
    part(3, &[event], "there shall be no additional actions");
    part(4, &[event], "only be for the events");
    let states = open("/S/SetOCGState/State[]");
    let messages = check(PdfaLevel::A4e, &[("/Type/Catalog", &states), NO_FILE, NO_NAMES]);
    assert_eq!(messages, Vec::<String>::new());
    part(4, &[("/Type/Catalog", &states)], "does not permit the action SetOCGState");
}

#[test]
fn form_rules() {
    let form = |entries: &str| format!("/Type/Catalog/AcroForm<</Fields[]{entries}>>");
    for number in [3, 4] {
        clean(number, &[("/Type/Catalog", &form("/NeedAppearances false"))]);
        part(number, &[("/Type/Catalog", &form("/NeedAppearances true"))], "NeedAppearances");
        part(number, &[("/Type/Catalog", &form("/XFA(a)"))], "no XFA form");
        part(number, &[("/Type/Catalog", "/Type/Catalog/NeedsRendering true")], "NeedsRendering");
        part(number, &[("/Type/Catalog", "/Type/Catalog/Perms<</UR<<>>>>")], "Perms");
    }
    let field = "/AcroForm<</Fields[14 0 R]>>";
    let catalog = format!("/Type/Catalog{field}");
    let events = "<</FT/Tx/T(a)/AA<</F<</S/Named/N/LastPage>>>>>>";
    part(3, &[("/Type/Catalog", &catalog), ("", events)], "shall not have additional actions");
    clean(4, &[("/Type/Catalog", &catalog), ("", events)]);
}

#[test]
fn file_rules() {
    for number in [3, 4] {
        part(number, &[("/UF(a.xml)", "")], "the entries F and UF");
        part(number, &[("/AFRelationship/Data", "")], "shall have an AFRelationship");
        part(number, &[("/Subtype/text#2Fxml", "")], "shall have a media type");
        part(number, &[("/Subtype/text#2Fxml", "/Subtype/xml")], "shall have a media type");
    }
    part(3, &[NO_FILE], "shall be in the AF of the document");
    clean(4, &[NO_FILE]);
    part(4, &[NO_NAMES], "needs embedded files in the name tree");
    clean(3, &[NO_NAMES]);
    let messages = check(PdfaLevel::A4, &[]);
    assert!(messages.len() == 1 && messages[0].contains("only PDF/A-4f permits"), "{messages:?}");
}

#[test]
fn layer_rules() {
    let layers = |configurations: &str| format!("/Type/Catalog/OCProperties<</OCGs[14 0 R]{configurations}>>");
    let layer = ("", "<</Type/OCG/Name(a)>>");
    for number in [3, 4] {
        clean(number, &[("/Type/Catalog", &layers("/D<</Name(a)/Order[[14 0 R]]>>")), layer]);
        part(number, &[("/Type/Catalog", &layers("/D<<>>")), layer], "shall have a Name");
        part(number, &[("/Type/Catalog", &layers("/D<</Name(a)/Order[]>>")), layer], "shall contain all layers");
        let twice = layers("/D<</Name(a)>>/Configs[<</Name(a)>>]");
        part(number, &[("/Type/Catalog", &twice), layer], "several configurations");
    }
    let automatic = layers("/D<</Name(a)/AS[]>>");
    part(3, &[("/Type/Catalog", &automatic), layer], "automatically (AS)");
    clean(4, &[("/Type/Catalog", &automatic), layer]);
}

#[test]
fn rules_of_part_4() {
    part(4, &[("/Type/Catalog", "/Type/Catalog/Version/1.7")], "Version in the catalog shall be 2.n");
    clean(4, &[("/Type/Catalog", "/Type/Catalog/Version/2.0")]);
    part(4, &[("", "<</ActualText<FEFFE000>>>")], "private use characters");
    clean(3, &[("", "<</ActualText<FEFFE000>>>")]);
    // Also in the property lists of content.
    for operators in ["/Span<</ActualText<FEFFE000>>>BDC EMC", "/Span<</ActualText<FEFFE000>>>DP"] {
        uses(4, operators, &[], "private use characters");
        fine(3, operators, &[]);
    }
    fine(4, "/Span<</ActualText(a)>>BDC EMC", &[]);
}

#[test]
fn claims_are_read() {
    let claim = |part: &str, conformance: &str| {
        let metadata = Xmp::new()
            .with(XmpProperty::new("http://www.aiim.org/pdfa/ns/id/", "part", part).unwrap())
            .with(XmpProperty::new("http://www.aiim.org/pdfa/ns/id/", "conformance", conformance).unwrap());
        let mut doc = DocumentBuilder::new();
        doc.set_metadata(&Metadata { properties: metadata.properties, ..Metadata::default() }).unwrap();
        doc.add_page(PageBuilder::new(Rect::from_size(9.0, 9.0))).unwrap();
        Document::open(&doc.finish().unwrap()).unwrap().pdfa_level()
    };
    assert_eq!(claim("3", "A"), Some(PdfaLevel::A3u));
    assert_eq!(claim("4", "F"), Some(PdfaLevel::A4f));
    assert_eq!(claim("4", "B"), None);
    assert_eq!(claim("2", "B"), Some(PdfaLevel::A2b));
    assert_eq!(claim("2", "A"), Some(PdfaLevel::A2u));
    assert_eq!(claim("1", "B"), None);
}

// ---- Changes of files that the builder has written ----

/// The messages about a file of the builder after an incremental update.
fn altered(
    level: PdfaLevel,
    draw: impl FnOnce(&mut DocumentBuilder, &mut PageBuilder) -> telchar_syntax::Result<()>,
    change: impl FnOnce(&Document<'_>, &mut IncrementalUpdate<'_, '_>),
) -> Vec<String> {
    let bytes = write(level, draw).unwrap();
    let doc = Document::open(&bytes).unwrap();
    let mut update = IncrementalUpdate::new(doc.file());
    change(&doc, &mut update);
    check_bytes(level, update.write().unwrap())
}

/// The composite font of a page after a change of its two dictionaries.
fn composite(
    level: PdfaLevel,
    change: impl FnOnce(&Document<'_>, &mut IncrementalUpdate<'_, '_>, &mut Dictionary, &mut Dictionary),
) -> Vec<String> {
    let draw = |doc: &mut DocumentBuilder, page: &mut PageBuilder| {
        let font = doc.add_font(INTER.to_vec())?;
        page.draw_text(doc, font, 20.0, 20.0, 12.0, "Text").map(|_| ())
    };
    altered(level, draw, |doc, update| {
        let objects = || doc.file().xref().keys().copied().filter(|&n| n > 0).collect::<Vec<_>>();
        let id = |number: u32| ObjectId::new(number, 0).unwrap();
        let dictionary = |number: u32| doc.file().get_dictionary(id(number)).ok();
        let find = |name: &str| {
            let is = |d: &Dictionary| d.get_name("Subtype").is_some_and(|s| *s == *name);
            objects().into_iter().find(|&n| dictionary(n).is_some_and(|d| is(&d))).unwrap()
        };
        let (outer, inner) = (find("Type0"), find("CIDFontType2"));
        let (mut font, mut cid_font) = (dictionary(outer).unwrap(), dictionary(inner).unwrap());
        change(doc, update, &mut font, &mut cid_font);
        update.set(id(outer), font).unwrap();
        update.set(id(inner), cid_font).unwrap();
    })
}

#[test]
fn composite_fonts() {
    for level in [PdfaLevel::A3b, PdfaLevel::A3u, PdfaLevel::A4] {
        assert_eq!(composite(level, |_, _, _, _| ()), Vec::<String>::new());
        let messages = composite(level, |_, _, _, font| _ = font.remove(b"CIDToGIDMap"));
        assert!(messages.iter().any(|m| m.contains("CIDToGIDMap")), "{messages:?}");
        let messages = composite(level, |_, _, font, _| font.set("Encoding", Object::name("UniJIS-UTF16-H")));
        assert!(messages.iter().any(|m| m.contains("CIDSystemInfo")), "{messages:?}");
        let messages = composite(level, |_, _, font, _| font.set("Encoding", Object::name("Own-H")));
        assert!(messages.iter().any(|m| m.contains("not predefined")), "{messages:?}");
        let cmap = |mode: i64, last: &str| {
            let info = "<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>";
            let dict = format!("<</Type/CMap/CMapName/Own-H/WMode {mode}/CIDSystemInfo{info}>>");
            let data = format!(
                "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Own-H def /WMode 0 def \
                 1 begincodespacerange <0000> <FFFF> endcodespacerange \
                 1 begincidrange <0000> <FFFF> 0 endcidrange {last} endcmap end end"
            );
            Stream::new(parse_object(dict.as_bytes()).unwrap().as_dictionary().unwrap().clone(), data.into_bytes())
        };
        let with = |stream: Stream| {
            composite(level, |_, update, font, _| {
                let id = update.add(stream);
                font.set("Encoding", id);
            })
        };
        assert_eq!(with(cmap(0, "")), Vec::<String>::new());
        let messages = with(cmap(1, ""));
        assert!(messages.iter().any(|m| m.contains("WMode")), "{messages:?}");
        // PDF/A-4 has no rule for this deprecated entry.
        let messages = composite(level, |doc, update, _, font| {
            let descriptor = font.get_reference("FontDescriptor").unwrap();
            let mut dict = doc.file().get_dictionary(descriptor).unwrap();
            let set = update.add(Stream::new(Dictionary::new(), vec![0x80]));
            dict.set("CIDSet", set);
            update.set(descriptor, dict).unwrap();
        });
        assert_eq!(messages.iter().any(|m| m.contains("CIDSet")), level.part() == 3, "{messages:?}");
    }
}

#[test]
fn symbolic_fonts() {
    for level in [PdfaLevel::A3b, PdfaLevel::A4f] {
        let messages = text(level, "(A) Tj", "/Flags 32", "/Flags 4");
        assert!(messages.iter().any(|m| m.contains("symbolic")), "{messages:?}");
    }
}

#[test]
fn jpeg2000_images() {
    let file =
        |name: &str| std::fs::read(format!("{}/../../tests/fixtures/jpx/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    for level in [PdfaLevel::A3b, PdfaLevel::A4] {
        for (name, expected) in [("openjpeg-lossless.jp2", ""), ("depths.jp2", "bit depth")] {
            let result = write(level, |doc, page| {
                let image = doc.add_image(&ImageSource::jpeg2000(file(name))?)?;
                page.draw_image(image, 10.0, 10.0, 80.0, 80.0);
                Ok(())
            });
            match result {
                Ok(_) => assert!(expected.is_empty(), "{name}"),
                Err(message) => assert!(!expected.is_empty() && message.contains(expected), "{name}: {message}"),
            }
        }
    }
}

#[test]
fn signatures() {
    let fixture = |name: &str| {
        std::fs::read_to_string(format!("{}/../../tests/fixtures/pki/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    };
    for level in LEVELS {
        let bytes = write(level, |_, _| Ok(())).unwrap();
        let random = || Random::from_seed(b"pdfa");
        let mut signer = KeySigner::from_pem(&fixture("p256.key"), &fixture("p256.pem"), random()).unwrap();
        let options =
            || SignatureOptions::new().time(Time::from_utc([2026, 12, 17, 12, 0, 0]).unwrap()).random(random());
        let signed = Document::open(&bytes).unwrap().sign(&mut signer, options()).unwrap();
        assert_eq!(check_bytes(level, signed.clone()), Vec::<String>::new());
        let twice = Document::open(&signed).unwrap().sign(&mut signer, options()).unwrap();
        assert_eq!(check_bytes(level, twice), Vec::<String>::new());
        // The contents are not a signature any more, for which PDF/A-4 has no rule.
        let at = signed.windows(4).rposition(|w| w == b"<308").unwrap() + 1;
        let mut damaged = signed;
        damaged[at..at + 4].copy_from_slice(b"0000");
        let messages = check_bytes(level, damaged);
        assert_eq!(messages.iter().any(|m| m.contains("signatures: the signature")), level.part() < 4, "{messages:?}");
    }
}

#[test]
fn numbers_and_colourants() {
    clean(3, &[("", "<</A 0.0000000000000000000000000000000000000118>>")]);
    part(3, &[("", "<</A 0.0000000000000000000000000000000000000117>>")], "a real number is out of range");
    clean(4, &[("", "<</A 0.0000000000000000000000000000000000000117>>")]);
    let inks = |count: usize| {
        let space = format!("/C[/DeviceN[{}]/DeviceGray 15 0 R]", "/None".repeat(count));
        let function = format!(
            "<</FunctionType 4/Domain[{}]/Range[0 1]>>\nstream\n{{ {}0 }}",
            "0 1 ".repeat(count),
            "pop ".repeat(count)
        );
        content(3, &format!("/C cs {}scn 0 0 9 9 re f", "1 ".repeat(count)), &[(C, &space), ("", &function)])
    };
    assert_eq!(inks(32), Vec::<String>::new());
    let many = inks(33);
    assert!(many.iter().any(|m| m.contains("more than 32 colourants")), "{many:?}");
}

#[test]
fn inline_images_use_the_resources_around_them() {
    // C is an RGB space on the page, and a CMYK space in the form.
    let form = "/BBox[0 0 9 9]/Resources<<>>>>\nstream\n0 0 9 9 re f";
    let image = "/BBox[0 0 9 9]/Resources<</ColorSpace<</C/DeviceCMYK>>>>>>\nstream\nBI /W 1 /H 1 /BPC 8 /CS /C /F /AHx ID 00000000> EI";
    for number in [3, 4] {
        uses(number, "/X Do", &[(form, image)], "DeviceCMYK");
    }
}

#[test]
fn collections_with_known_characters() {
    for (ordering, is_known) in [("Japan1", true), ("Korea1", true), ("KR", true), ("Identity", false)] {
        let messages = composite(PdfaLevel::A3u, |_, _, font, cid_font| {
            font.remove(b"ToUnicode");
            let info = format!("<</Registry(Adobe)/Ordering({ordering})/Supplement 0>>");
            cid_font.set("CIDSystemInfo", parse_object(info.as_bytes()).unwrap());
        });
        assert_eq!(messages.iter().any(|m| m.contains("ToUnicode")), !is_known, "{ordering}: {messages:?}");
    }
}

/// A name other than `Identity` does not say which glyphs the CIDs stand for.
#[test]
fn unknown_glyph_maps() {
    for level in [PdfaLevel::A3b, PdfaLevel::A4] {
        let messages = composite(level, |_, _, _, font| font.set("CIDToGIDMap", Object::name("Other")));
        assert!(messages.iter().any(|m| m.contains("CIDToGIDMap")), "{messages:?}");
    }
}

/// Type 3 fonts need a procedure for every code that is shown.
#[test]
fn type3_fonts_without_a_procedure() {
    let resources = "/Font<</F<</Type/Font/Subtype/Type3/FontBBox[0 0 9 9]/FontMatrix[.1 0 0 .1 0 0]/Resources<<>>\
                     /Encoding<</Differences[65/A/B]>>/CharProcs<</A 15 0 R>>/FirstChar 65/LastChar 66/Widths[9 9]>>>>\
                     /XObject<<";
    for level in [PdfaLevel::A3b, PdfaLevel::A4f] {
        let shown = |text: &str| {
            let data = format!("<<>>\nstream\nBT /F 12 Tf ({text}) Tj ET");
            let procedure = "<<>>\nstream\n9 0 d0 0 0 5 5 re f";
            let contents = ("/Contents 6 0 R", "/Contents 14 0 R");
            check(level, &[contents, ("/XObject<<", resources), ("", &data), ("", procedure)])
        };
        assert_eq!(shown("A"), Vec::<String>::new());
        for text in ["AB", "AC"] {
            let messages = shown(text);
            assert!(messages.len() == 1 && messages[0].contains("1 codes shown"), "{messages:?}");
        }
    }
}

#[test]
fn first_and_last_codes_at_the_limits() {
    let limits = format!("/FirstChar -1/LastChar {}", i64::MAX);
    let messages = text(PdfaLevel::A3b, "(A) Tj", "/FirstChar 65/LastChar 65", &limits);
    assert!(messages.iter().any(|m| m.contains("FirstChar, LastChar")), "{messages:?}");
}
