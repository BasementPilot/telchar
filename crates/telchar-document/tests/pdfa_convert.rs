//! Converting existing files with `Document::convert_to_pdfa`.
//!
//! With the variable `PDFA_CASES`, the new files are written to that folder;
//! `tools/verify_pdfa.py` compares them with veraPDF. Whole documents are
//! converted by `tools/verify_to_pdfa.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::fmt::Write as _;
use telchar_document::{
    Document, DocumentBuilder, Field, FillRule, IccProfile, Metadata, OutputIntent, OutputIntentSubtype, PageBuilder,
    PdfaConversion, PdfaLevel, PdfaOptions, Rect, SignatureOptions, StandardType, TextField, TextStyle, Widget, Xmp,
    xmp::namespace,
};
use telchar_file::pki::Time;
use telchar_file::pki::cms::KeySigner;
use telchar_file::{Encryption, Random, Version};
use telchar_syntax::{Dictionary, ErrorKind, Object, PdfDate};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const CMYK: &[u8] = include_bytes!("../../../tests/fixtures/icc/TelcharTestCMYK.icc");

/// A small file: the catalog, the page tree, the page and its content are the
/// objects 1 to 4, and `objects` follow from 5 on. Streams are written as
/// `<<…>> stream:data`.
#[derive(Clone)]
struct Sample {
    catalog: &'static str,
    page: &'static str,
    content: &'static str,
    objects: Vec<&'static str>,
    trailer: &'static str,
}

fn sample() -> Sample {
    Sample { catalog: "", page: "", content: "0 0 50 50 re f", objects: Vec::new(), trailer: "" }
}

impl Sample {
    fn bytes(&self) -> Vec<u8> {
        let mut bodies = vec![
            format!("<</Type /Catalog /Pages 2 0 R {}>>", self.catalog),
            "<</Type /Pages /Kids [3 0 R] /Count 1>>".to_owned(),
            format!("<</Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents 4 0 R {}>>", self.page),
            format!("<<>> stream:{}", self.content),
        ];
        bodies.extend(self.objects.iter().map(|o| (*o).to_owned()));
        let (mut out, mut offsets) = ("%PDF-1.6\n%\u{e4}\u{e4}\n".to_owned(), Vec::new());
        for (index, body) in bodies.iter().enumerate() {
            offsets.push(out.len());
            let body = match body.split_once(">> stream:") {
                Some((dict, data)) => format!("{dict} /Length {}>>\nstream\n{data}\nendstream", data.len()),
                None => body.clone(),
            };
            write!(out, "{} 0 obj\n{body}\nendobj\n", index + 1).unwrap();
        }
        let start = out.len();
        write!(out, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).unwrap();
        offsets.iter().for_each(|offset| writeln!(out, "{offset:010} 00000 n ").unwrap());
        let count = offsets.len() + 1;
        write!(out, "trailer\n<</Size {count} /Root 1 0 R {}>>\nstartxref\n{start}\n%%EOF", self.trailer).unwrap();
        out.into_bytes()
    }
}

fn convert(bytes: &[u8], level: PdfaLevel) -> PdfaConversion {
    Document::open(bytes).unwrap().convert_to_pdfa(level, &PdfaOptions::new()).unwrap()
}

/// Keeps a file for `tools/verify_pdfa.py`.
fn keep(name: &str, level: PdfaLevel, bytes: &[u8]) {
    if let Some(folder) = std::env::var_os("PDFA_CASES") {
        let level = level.to_string();
        let path = std::path::Path::new(&folder).join(format!("{name}-{}.pdf", &level["PDF/A-".len()..]));
        std::fs::write(path, bytes).unwrap();
    }
}

fn changes(result: &PdfaConversion) -> Vec<String> {
    let name = |is_loss| if is_loss { "lost" } else { "changed" };
    result.changes.iter().map(|c| format!("{}: {c}", name(c.is_loss))).collect()
}

/// Converts a file that has to become PDF/A with a change.
fn converted(name: &str, sample: &Sample, level: PdfaLevel, expected: &str) -> Vec<u8> {
    let result = convert(&sample.bytes(), level);
    let (found, problems) = (changes(&result), result.problems);
    let pdf = result.pdf.unwrap_or_else(|| panic!("{name} as {level}: {problems:?}"));
    assert!(found.iter().any(|c| c.contains(expected)), "{name} as {level}: {found:?}");
    keep(&format!("converted-{name}"), level, &pdf);
    let doc = Document::open(&pdf).unwrap();
    assert_eq!(doc.check_pdfa(level), [], "{name}");
    assert_eq!(doc.pdfa_level(), Some(level));
    // What is fine already is not changed again.
    let again = convert(&pdf, level);
    assert_eq!(changes(&again), Vec::<String>::new(), "{name} as {level}");
    pdf
}

fn annotation(dict: &'static str) -> Sample {
    Sample {
        page: "/Annots [5 0 R]",
        objects: vec![dict, "<</Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources <<>>>> stream:0 0 9 9 re f"],
        ..sample()
    }
}

/// The first annotation of the first page.
fn first_annotation(pdf: &[u8]) -> Dictionary {
    let doc = Document::open(pdf).unwrap();
    let page = doc.pages().unwrap().remove(0);
    let list = doc.file().resolve(page.dict.get("Annots").unwrap()).unwrap();
    doc.file().resolve(&list.as_array().unwrap()[0]).unwrap().as_dictionary().unwrap().clone()
}

#[test]
fn every_repair() {
    let resources = |resources: &'static str, objects: Vec<&'static str>| Sample {
        page: resources,
        objects,
        content: "/G gs 0 0 9 9 re f /X Do",
        ..sample()
    };
    let cases: Vec<(&str, Sample, &str)> = vec![
        ("plain", sample(), "changed: an output intent for sRGB was added"),
        ("metadata", sample(), "changed: metadata were added"),
        (
            "requirements",
            Sample { catalog: "/Requirements [<</Type /Requirement /S /EnableJavaScripts>>]", ..sample() },
            "lost: the requirements for viewers",
        ),
        (
            "document-script",
            Sample { catalog: "/Names <</JavaScript <</Names [(a) <</S /JavaScript /JS (b)>>]>>>>", ..sample() },
            "lost: the scripts of the document",
        ),
        (
            "open-script",
            Sample { catalog: "/OpenAction <</S /JavaScript /JS (b) /Next <</S /Named /N /NextPage>>>>", ..sample() },
            "lost: a script was removed",
        ),
        (
            "document-events",
            Sample { catalog: "/AA <</WC <</S /JavaScript /JS (b)>>>>", ..sample() },
            "lost: actions for an event",
        ),
        (
            "page-events",
            Sample { page: "/AA <</O <</S /URI /URI (https://example.org)>>>>", ..sample() },
            "lost: actions for an event",
        ),
        ("steps", Sample { page: "/PresSteps <</Type /NavNode>>", ..sample() }, "lost: the steps of a presentation"),
        (
            "layers",
            Sample {
                catalog: "/OCProperties <</OCGs [5 0 R 6 0 R] /D <</Order [5 0 R] /AS [<</Event /View /Category [/View] /OCGs [5 0 R]>>]>> /Configs [<</Name (Layers)>>]>>",
                objects: vec!["<</Type /OCG /Name (a)>>", "<</Type /OCG /Name (b)>>"],
                ..sample()
            },
            "changed: layers that viewers did not list",
        ),
        (
            "link",
            annotation("<</Type /Annot /Subtype /Link /Rect [0 0 9 9] /A <</S /URI /URI (https://example.org)>>>>"),
            "changed: a link got the flag",
        ),
        (
            "launch",
            annotation("<</Type /Annot /Subtype /Link /Rect [0 0 9 9] /F 4 /A <</S /Launch /F (a)>>>>"),
            "lost: an action of the type Launch",
        ),
        (
            "screen-only",
            annotation("<</Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 0 /AP <</N 6 0 R>>>>"),
            "changed: an annotation is also printed",
        ),
        (
            "print-only",
            annotation("<</Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 36 /AP <</N 6 0 R>>>>"),
            "changed: an annotation for printing",
        ),
        (
            "hidden",
            annotation("<</Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 6 /AP <</N 6 0 R>>>>"),
            "lost: a hidden annotation is empty",
        ),
        (
            "undrawn",
            annotation("<</Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /C [1 0 0]>>"),
            "changed: an annotation without appearance got one",
        ),
        (
            "film",
            annotation("<</Type /Annot /Subtype /Movie /Rect [0 0 9 9] /F 4 /Movie <</F (a.avi)>> /AP <</N 6 0 R>>>>"),
            "lost: an annotation of the type Movie was replaced",
        ),
        (
            "sound",
            annotation("<</Type /Annot /Subtype /Sound /Rect [0 0 9 9] /F 4>>"),
            "lost: an annotation of the type Sound was replaced",
        ),
        (
            "mouse",
            annotation("<</Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /AP <</N 6 0 R /R 6 0 R /D 6 0 R>>>>"),
            "lost: the looks of an annotation under the mouse",
        ),
        (
            "states",
            annotation("<</Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /F 4 /AS /A /AP <</N <</A 6 0 R>>>>>>"),
            "changed: the states of an annotation",
        ),
        (
            "button",
            Sample {
                catalog: "/AcroForm <</Fields [5 0 R] /NeedAppearances false>>",
                ..annotation(
                    "<</Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (b) /Rect [0 0 9 9] /F 4 /AP <</N 6 0 R>> /A <</S /ResetForm>>>>",
                )
            },
            "changed: the appearance of a button got a state",
        ),
        (
            "signature-field",
            Sample {
                catalog: "/AcroForm <</Fields [5 0 R]>>",
                ..annotation("<</Type /Annot /Subtype /Widget /FT /Sig /T (s) /Rect [0 0 9 9] /F 4>>")
            },
            "changed: an empty signature field",
        ),
        ("xfa", Sample { catalog: "/AcroForm <</Fields [] /XFA (a)>>", ..sample() }, "lost: the XFA version"),
        (
            "attached",
            Sample {
                catalog: "/Names <</EmbeddedFiles <</Names [(a) <</F (a.txt) /EF <</F 5 0 R>>>>]>>>>",
                objects: vec!["<<>> stream:text"],
                ..sample()
            },
            "changed: an attached file is associated with the document",
        ),
        (
            "state",
            resources(
                "/Resources <</ExtGState <</G <</TR /Identity /BM [/New /Multiply] /RI /Best /HT <</HalftoneType 6>>>>>> /XObject <</X 5 0 R>>>>",
                vec!["<</Type /XObject /Subtype /Form /BBox [0 0 9 9]>> stream:0 0 9 9 re f"],
            ),
            "changed: an unknown blend mode",
        ),
        (
            "image",
            resources(
                "/Resources <</ExtGState <</G <<>>>> /XObject <</X 5 0 R>>>>",
                vec![
                    "<</Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Interpolate true /OPI <<>> /Alternates []>> stream:A",
                ],
            ),
            "changed: an image no longer asks",
        ),
        (
            "lzw",
            resources(
                "/Resources <</ExtGState <</G <<>>>> /XObject <</X 5 0 R>>>>",
                vec![
                    "<</Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources <<>> /Filter [/ASCIIHexDecode /LZWDecode]>> stream:800C04030100E44039101C8CA2033404>",
                ],
            ),
            "changed: data with a filter",
        ),
        (
            "reference",
            resources(
                "/Resources <</ExtGState <</G <<>>>> /XObject <</X 5 0 R>>>>",
                vec![
                    "<</Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources <<>> /Ref <</F (a.pdf) /Page 0>>>> stream:0 0 9 9 re f",
                ],
            ),
            "lost: a reference to a page of another file",
        ),
        (
            "inherited",
            resources(
                "/Resources <</ExtGState <</G <<>>>> /XObject <</X 5 0 R>>>>",
                vec!["<</Type /XObject /Subtype /Form /BBox [0 0 9 9]>> stream:/G gs 0 0 9 9 re f"],
            ),
            "changed: a part of a page got resources",
        ),
    ];
    for (name, sample, expected) in &cases {
        converted(name, sample, PdfaLevel::A3b, expected);
    }
    // PDF/A-4 permits scripts, but not for opening a document; level 4
    // without other attached files.
    let is_for_old = ["document-script", "open-script", "attached", "steps-old"];
    for (name, sample, _) in cases.iter().filter(|(name, ..)| !is_for_old.contains(name)) {
        converted(name, sample, PdfaLevel::A4, "");
    }
    let attached = cases.iter().find(|(name, ..)| *name == "attached").unwrap();
    converted("attached", &attached.1, PdfaLevel::A4f, "its relationship is not known");
    let result = convert(&attached.1.bytes(), PdfaLevel::A4);
    assert!(result.pdf.is_none() && result.problems[0].message.contains("only PDF/A-4f permits"));
}

#[test]
fn what_stays() {
    // What follows a forbidden action is still performed.
    let open = Sample {
        catalog: "/OpenAction <</S /JavaScript /JS (b) /Next [<</S /Named /N /NextPage>> <</S /Launch>> <</S /Named /N /LastPage>>]>>",
        ..sample()
    };
    let pdf = converted("chain", &open, PdfaLevel::A3b, "Launch");
    let doc = Document::open(&pdf).unwrap();
    let action = doc.catalog().get("OpenAction").unwrap().as_dictionary().unwrap();
    assert_eq!(action.get("N"), Some(&Object::name("NextPage")));
    assert_eq!(action.get("Next").unwrap().as_dictionary().unwrap().get("N"), Some(&Object::name("LastPage")));

    // The picture of a film is there, the film is not.
    let film = annotation(
        "<</Type /Annot /Subtype /Movie /Rect [0 0 9 9] /Contents (A film) /Movie <</F (a.avi)>> /AP <</N 6 0 R>>>>",
    );
    let stamp = first_annotation(&converted("picture", &film, PdfaLevel::A3b, "Movie"));
    assert_eq!(stamp.get_name("Subtype").unwrap(), "Stamp");
    assert!(stamp.contains_key("AP") && stamp.contains_key("Contents") && !stamp.contains_key("Movie"));

    // Hidden annotations show nothing, but keep their text.
    let hidden = annotation("<</Type /Annot /Subtype /Text /Rect [0 0 9 9] /F 2 /Contents (Draft) /AP <</N 6 0 R>>>>");
    let pdf = converted("hidden-note", &hidden, PdfaLevel::A4, "hidden");
    let note = first_annotation(&pdf);
    let look = note.get_dictionary("AP").unwrap().get_reference("N").unwrap();
    let doc = Document::open(&pdf).unwrap();
    assert!(doc.file().get(look).unwrap().unwrap().as_stream().unwrap().data.is_empty());
    assert_eq!((note.get_integer("F"), note.contains_key("Contents")), (Some(4), true));
}

#[test]
fn what_is_in_the_way() {
    let problem = |sample: &Sample| {
        let result = convert(&sample.bytes(), PdfaLevel::A3b);
        assert!(result.pdf.is_none());
        result.problems.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
    };
    let font = Sample {
        page: "/Resources <</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>",
        content: "BT /F 9 Tf (a) Tj ET",
        ..sample()
    };
    assert!(problem(&font).contains("shall be embedded"));
    let cmyk = Sample { content: "0 1 0 0 k 0 0 9 9 re f", ..sample() };
    assert!(problem(&cmyk).contains("a path uses DeviceCMYK"));
    let dynamic = Sample { catalog: "/NeedsRendering true /AcroForm <</Fields [] /XFA (a)>>", ..sample() };
    let found = problem(&dynamic);
    assert!(found.contains("NeedsRendering") && found.contains("XFA"), "{found}");
    let transfer = Sample {
        page: "/Resources <</ExtGState <</G <</TR <</FunctionType 2 /Domain [0 1] /N 2>>>>>>>>",
        content: "/G gs 0 0 9 9 re f",
        ..sample()
    };
    assert!(problem(&transfer).contains("no transfer functions"));
    let unknown = Sample { content: "1 2 unknown", ..sample() };
    assert!(problem(&unknown).contains("unknown operator"));
}

fn cmyk() -> OutputIntent {
    let mut intent = OutputIntent::new(OutputIntentSubtype::PdfA, "Custom");
    intent.info = Some("A press".into());
    intent.profile = Some(IccProfile::parse(CMYK).unwrap());
    intent
}

#[test]
fn colours() {
    // RGB next to CMYK stands for sRGB, and the page still blends in it.
    let mixed = Sample {
        page: "/Resources <</ExtGState <</G <</ca .5>>>>>>",
        content: "0 1 0 0 k 0 0 9 9 re f /G gs 1 0 0 rg 0 0 9 9 re f",
        ..sample()
    };
    let bytes = mixed.bytes();
    let doc = Document::open(&bytes).unwrap();
    for level in [PdfaLevel::A3b, PdfaLevel::A4] {
        let result = doc.convert_to_pdfa(level, &PdfaOptions::new().output_intent(cmyk())).unwrap();
        let pdf = result.pdf.unwrap();
        keep("converted-mixed", level, &pdf);
        let new = Document::open(&pdf).unwrap();
        let page = new.pages().unwrap().remove(0);
        let spaces = page.resources.get_dictionary("ColorSpace").unwrap();
        assert!(spaces.contains_key("DefaultRGB") && !spaces.contains_key("DefaultCMYK"));
        assert!(page.dict.get_dictionary("Group").unwrap().contains_key("CS"));
        assert_eq!(new.output_intents().unwrap()[0].profile.as_ref().unwrap().data(), CMYK);
    }

    // The output intent of PDF/X also stands for PDF/A.
    let mut intent = cmyk();
    intent.subtype = OutputIntentSubtype::PdfX;
    let mut doc = DocumentBuilder::with_version(Version::PDF_1_7);
    doc.add_output_intent(&intent).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(99.0, 99.0));
    page.content().fill_cmyk(0.0, 1.0, 0.0, 0.0).rect(0.0, 0.0, 9.0, 9.0).fill(FillRule::NonZero);
    doc.add_page(page).unwrap();
    let pdf = convert(&doc.finish().unwrap(), PdfaLevel::A3b).pdf.unwrap();
    let intents = Document::open(&pdf).unwrap().output_intents().unwrap();
    assert_eq!(
        intents.iter().map(|i| &i.subtype).collect::<Vec<_>>(),
        [&OutputIntentSubtype::PdfA, &OutputIntentSubtype::PdfX]
    );

    // Unfit choices are errors.
    let refused = |intent| doc_error(&bytes, &PdfaOptions::new().output_intent(intent));
    assert!(refused(OutputIntent::new(OutputIntentSubtype::PdfA, "FOGRA39")).contains("needs an ICC profile"));
    assert!(refused(intent).contains("GTS_PDFA1"));
}

fn doc_error(bytes: &[u8], options: &PdfaOptions) -> String {
    Document::open(bytes).unwrap().convert_to_pdfa(PdfaLevel::A3b, options).unwrap_err().message
}

#[test]
fn metadata() {
    let xmp = |properties: &str| {
        format!(
            "<?xpacket begin=\"\" bytes=\"9\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:o=\"https://example.org/\" xmlns:u=\"http://www.aiim.org/pdfua/ns/id/\" xmlns:x1=\"http://ns.adobe.com/pdfx/1.3/\">{properties}</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
        )
    };
    let file = |xml: String| Sample {
        catalog: "/Metadata 5 0 R",
        objects: vec![
            Box::leak(format!("<</Type /Metadata /Subtype /XML>> stream:{xml}").into_boxed_str()),
            "<</Title (From Info) /Author (A. Writer) /Company (C) /CreationDate (D:20200102030405Z)>>",
        ],
        trailer: "/Info 6 0 R",
        ..sample()
    };
    let title = "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">From XMP</rdf:li></rdf:Alt></dc:title>";
    let own = file(xmp(&format!("{title}<o:own>1</o:own><x1:GTS_PDFXVersion>PDF/X-4</x1:GTS_PDFXVersion>")));
    let pdf = converted("own-property", &own, PdfaLevel::A3b, "does not know were removed: own");
    let read = Document::open(&pdf).unwrap().metadata().unwrap();
    assert_eq!((read.title.as_deref(), &*read.authors), (Some("From XMP"), &["A. Writer".to_owned()][..]));
    assert_eq!(read.created, Some(PdfDate::utc(2020, 1, 2, 3, 4, 5).unwrap()));
    // PDF/A-4 permits own properties, but no information dictionary.
    let pdf = converted(
        "own-property",
        &own,
        PdfaLevel::A4,
        "own entries of the information dictionary were removed: /Company",
    );
    let doc = Document::open(&pdf).unwrap();
    assert_eq!(doc.xmp().unwrap().unwrap().text("https://example.org/", "own"), Some("1"));
    assert!(!doc.file().trailer().contains_key("Info"));
    assert!(changes(&convert(&own.bytes(), PdfaLevel::A4)).iter().any(|c| c.contains("no longer claim PDF/X")));

    let damaged = file("<a>&</a>".into());
    let pdf = converted("damaged-metadata", &damaged, PdfaLevel::A3b, "lost: the metadata could not be read");
    assert_eq!(Document::open(&pdf).unwrap().metadata().unwrap().title.as_deref(), Some("From Info"));

    // Claims about accessibility that are not true do not stay.
    let claim = file(xmp(&format!("{title}<u:part>1</u:part>")));
    let pdf = converted("false-claim", &claim, PdfaLevel::A3b, "whose rules the file does not follow");
    assert_eq!(Document::open(&pdf).unwrap().pdfua_part(), None);
    converted("other-claim", &claim, PdfaLevel::A4, "whose part is for another version");
}

/// A tagged document of PDF 2.0 with everything that stays.
fn tagged(doc: &mut DocumentBuilder) {
    let font = doc.add_font(INTER).unwrap();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let title = doc.add_element(Some(root), StandardType::Title).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(200.0, 200.0));
    page.begin_tag(doc, title).unwrap();
    page.draw_text(doc, font, 10.0, 10.0, 150.0, "Überschrift").unwrap();
    page.end_tag();
    doc.add_page(page).unwrap();
}

#[test]
fn accessible_files() {
    let metadata = Metadata { title: Some("T".into()), language: Some("de".into()), ..Metadata::default() };
    let mut doc = DocumentBuilder::pdf_ua2(&metadata).unwrap();
    tagged(&mut doc);
    let bytes = doc.finish().unwrap();
    let pdf = convert(&bytes, PdfaLevel::A4).pdf.unwrap();
    let new = Document::open(&pdf).unwrap();
    assert_eq!((new.pdfua_part(), new.check_pdfua()), (Some(2), vec![]));
    // PDF 1.7 needs roles for the types of PDF 2.0.
    let result = convert(&bytes, PdfaLevel::A3u);
    assert!(changes(&result).iter().any(|c| c.contains("structure types of PDF 2.0")));
    let pdf = result.pdf.unwrap();
    let new = Document::open(&pdf).unwrap();
    assert_eq!(new.version(), Version::PDF_1_7);
    let root = new.file().get_dictionary(new.structure().unwrap().unwrap().root).unwrap();
    assert_eq!(root.get_dictionary("RoleMap").unwrap().get("Title"), Some(&Object::name("P")));

    let mut doc = DocumentBuilder::pdf_ua1(&metadata).unwrap();
    tagged(&mut doc);
    let pdf = convert(&doc.finish().unwrap(), PdfaLevel::A3u).pdf.unwrap();
    let new = Document::open(&pdf).unwrap();
    assert_eq!((new.pdfua_part(), new.check_pdfua()), (Some(1), vec![]));
}

#[test]
fn form_fields_get_appearances() {
    let mut doc = DocumentBuilder::with_version(Version::PDF_1_7);
    let font = doc.add_font(INTER).unwrap();
    let style = TextStyle::new(doc.add_field_font(font).unwrap(), 10.0);
    let field =
        doc.add_field(Field::text("name", TextField { value: "Erika".into(), ..TextField::new(style) })).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(200.0, 200.0));
    page.add_widget(&mut doc, field, Widget::new(Rect::new(10.0, 10.0, 100.0, 30.0))).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let at = bytes.windows(4).position(|w| w == b"/AP ").unwrap();
    let mut without = bytes.clone();
    without[at..at + 3].copy_from_slice(b"/XX");
    let result = convert(&without, PdfaLevel::A3b);
    assert!(changes(&result).contains(&"changed: a form field without appearance got one".into()), "{result:?}");
    let pdf = result.pdf.unwrap();
    let look = first_annotation(&pdf).get_dictionary("AP").unwrap().get_reference("N").unwrap();
    let doc = Document::open(&pdf).unwrap();
    let stream = doc.file().get(look).unwrap().unwrap().as_stream().unwrap().clone();
    assert!(doc.stream_data(&stream).unwrap().windows(2).any(|w| w == b"Tj"));
}

#[test]
fn signatures_and_encryption_need_permission() {
    let mut doc = DocumentBuilder::new();
    doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
    doc.set_encryption(Encryption::new("", "owner").with_random(Random::from_seed(b"pdfa"))).unwrap();
    let bytes = doc.finish().unwrap();
    let owner = Document::open_with_password(&bytes, "owner").unwrap();
    let error = owner.convert_to_pdfa(PdfaLevel::A4, &PdfaOptions::new()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidEncryption);
    let result = owner.convert_to_pdfa(PdfaLevel::A4, &PdfaOptions::new().decrypt()).unwrap();
    assert!(Document::open(&result.pdf.unwrap()).unwrap().file().encryption().is_none());
    assert!(result.changes[0].is_loss);

    let mut doc = DocumentBuilder::with_version(Version::PDF_1_7);
    doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
    let bytes = doc.finish().unwrap();
    let signed = signed(&bytes);
    assert!(doc_error(&signed, &PdfaOptions::new()).contains("the document is signed"));
    let doc = Document::open(&signed).unwrap();
    let result = doc.convert_to_pdfa(PdfaLevel::A3b, &PdfaOptions::new().remove_signatures()).unwrap();
    assert!(changes(&result).contains(&"lost: the signatures were removed".into()));
    assert!(Document::open(&result.pdf.unwrap()).unwrap().signatures().unwrap().is_empty());
}

fn signed(bytes: &[u8]) -> Vec<u8> {
    let fixture = |name: &str| {
        std::fs::read_to_string(format!("{}/../../tests/fixtures/pki/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    };
    let random = || Random::from_seed(b"pdfa");
    let mut signer = KeySigner::from_pem(&fixture("p256.key"), &fixture("p256.pem"), random()).unwrap();
    let options = SignatureOptions::new().time(Time::from_utc([2026, 12, 17, 12, 0, 0]).unwrap()).random(random());
    Document::open(bytes).unwrap().sign(&mut signer, options).unwrap()
}

#[test]
fn to_part_2() {
    let mut doc = DocumentBuilder::with_version(telchar_file::Version { major: 1, minor: 7 });
    doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
    let bytes = doc.finish().unwrap();
    for level in [PdfaLevel::A2b, PdfaLevel::A2u] {
        let pdf = convert(&bytes, level).pdf.unwrap();
        assert_eq!(Document::open(&pdf).unwrap().pdfa_level(), Some(level));
    }
    // Other attached files are in the way.
    let mut doc = DocumentBuilder::with_version(telchar_file::Version { major: 1, minor: 7 });
    doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
    let file = doc.add_file(&telchar_document::AttachedFile::embedded("a.txt", b"text".to_vec())).unwrap();
    doc.attach_file("a.txt", file).unwrap();
    let bytes = doc.finish().unwrap();
    let result = convert(&bytes, PdfaLevel::A2b);
    assert!(result.pdf.is_none() && result.problems[0].message.contains("PDF/A-2 only permits"));
    assert!(convert(&bytes, PdfaLevel::A3b).pdf.is_some());
}

/// The names of configurations of layers have to be different.
#[test]
fn many_configurations_with_the_same_name() {
    let catalog = format!("/OCProperties <</OCGs [] /D <</Name (A)>> /Configs [{}]>>", "<</Name (A)>>".repeat(6000));
    let file = Sample { catalog: catalog.leak(), ..sample() };
    let start = std::time::Instant::now();
    converted("configurations", &file, PdfaLevel::A3b, "a configuration of layers got a name");
    assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
}

/// A glyph of a Type 3 font without a procedure shows nothing.
#[test]
fn type3_glyphs_without_a_procedure() {
    let file = Sample {
        page: "/Resources <</Font <</F 5 0 R>>>>",
        content: "BT /F 9 Tf (AB) Tj ET",
        objects: vec![
            "<</Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] /FontMatrix [.1 0 0 .1 0 0] /Resources <<>> /FirstChar 65 \
             /LastChar 66 /Widths [9 7.5] /Encoding <</Differences [65 /A /B]>> /CharProcs <</A 6 0 R>>>>",
            "<<>> stream:9 0 d0 0 0 5 5 re f",
        ],
        ..sample()
    };
    let pdf = converted("type3", &file, PdfaLevel::A3b, "glyphs of a font that show nothing");
    let doc = Document::open(&pdf).unwrap();
    assert_eq!(doc.check(), vec![]);
}

#[test]
fn names_of_resources_with_a_full_stop() {
    let file = Sample {
        page: "/Resources <</ExtGState <</GS.1 <</TR /Identity /RI /Best>>>>>>",
        content: "/GS.1 gs 0 0 9 9 re f",
        ..sample()
    };
    converted("full-stop", &file, PdfaLevel::A3b, "rendering intent");
}

#[test]
fn texts_in_several_languages_stay() {
    let xml = "<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?><x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
        xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' \
        xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Bridge</rdf:li>\
        <rdf:li xml:lang='de'>Bruecke</rdf:li></rdf:Alt></dc:title><dc:language><rdf:Bag><rdf:li>en</rdf:li>\
        <rdf:li>de</rdf:li></rdf:Bag></dc:language></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end='w'?>";
    let file = Sample {
        catalog: "/Metadata 5 0 R",
        objects: vec![Box::leak(format!("<</Type /Metadata /Subtype /XML>> stream:{xml}").into_boxed_str())],
        ..sample()
    };
    for level in [PdfaLevel::A3b, PdfaLevel::A4] {
        let pdf = converted("languages", &file, level, "output intent");
        let doc = Document::open(&pdf).unwrap();
        let (old, new) = (Xmp::parse(xml).unwrap(), doc.xmp().unwrap().unwrap());
        for name in ["title", "language"] {
            assert_eq!(new.get(namespace::DC, name), old.get(namespace::DC, name), "{name}");
        }
    }
}

#[test]
fn forms_share_the_resources_of_their_page() {
    let forms: Vec<String> = (0..200).map(|n| format!("/X{n} {} 0 R ", n + 6)).collect();
    let mut objects = vec![format!("<</XObject <<{}>>>>", forms.concat())];
    objects
        .extend((0..200).map(|n| format!("<</Type /XObject /Subtype /Form /BBox [0 0 9 9]>> stream:{n} 0 9 9 re f")));
    let objects = objects.into_iter().map(|o| &*Box::leak(o.into_boxed_str())).collect();
    let file = Sample { page: "/Resources 5 0 R", content: "/X7 Do", objects, ..sample() };
    let pdf = converted("shared-resources", &file, PdfaLevel::A3b, "resources of its own");
    // Not 200 copies of a list with 200 names.
    assert!(pdf.len() < 60_000, "{}", pdf.len());
}

/// All annotations together can have more values than any fixed limit.
#[test]
fn annotations_with_many_values() {
    let list = format!("<</Type /Annot /Subtype /Ink /Rect [0 0 9 9] /F 4 /InkList [[{}]]>>", "1 2 ".repeat(510_000));
    let file = annotation(Box::leak(list.into_boxed_str()));
    let result = convert(&file.bytes(), PdfaLevel::A3b);
    assert!(result.pdf.is_some(), "{:?}", result.problems);
}

/// The pages of files that were put together have fonts of their own, but
/// share a logo.
#[test]
fn a_form_among_many_fonts() {
    let fonts: String = (0..1100).map(|n| format!("/F{n} {} 0 R", n + 6)).collect();
    let resources = format!("/Resources <</XObject <</X 5 0 R>>/Font <<{fonts}>>>>");
    let content: String = (0..1100).map(|n| format!("/F{n} 9 Tf /X Do ")).collect();
    let mut objects = vec!["<</Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources <<>>>> stream:0 0 9 9 re f"];
    objects.resize(1101, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>");
    let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    let bytes = Sample { page: leak(resources), content: leak(content), objects, ..sample() }.bytes();
    let found = Document::open(&bytes).unwrap().check_pdfa(PdfaLevel::A3b);
    assert!(!found.iter().any(|d| d.message.contains("graphics states")), "{found:?}");
}

/// Files of PDF 1.7 cannot have extensions of PDF 2.0 (7.12.4).
#[test]
fn extensions_of_pdf_2() {
    let file = Sample {
        catalog: "/Extensions <</ACME [<</BaseVersion /1.7 /ExtensionLevel 3>> <</BaseVersion /2.0 /ExtensionLevel 4>>] \
                  /ISO_ <</BaseVersion /2.0 /ExtensionLevel 32002>>>>",
        ..sample()
    };
    let pdf = converted("extensions", &file, PdfaLevel::A3b, "extensions of PDF 2.0");
    let doc = Document::open(&pdf).unwrap();
    let extensions = doc.catalog().get_dictionary("Extensions").unwrap();
    assert_eq!((extensions.len(), extensions.get_array("ACME").unwrap().len()), (1, 1));
}
