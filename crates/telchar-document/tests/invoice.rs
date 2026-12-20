//! Electronic invoices (ZUGFeRD, Factur-X): `DocumentBuilder::set_invoice`,
//! `Document::invoice` and `Document::check_invoice`.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use telchar_document::{
    AttachedFile, Document, DocumentBuilder, Invoice, InvoiceProfile, Metadata, OutputIntent, PageBuilder, PdfaLevel,
    Rect, Relationship, XmpProperty,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{ObjectId, PdfDate, Stream, parse_object};

const PROFILES: [(&str, InvoiceProfile, &str); 8] = [
    ("urn:factur-x.eu:1p0:minimum", InvoiceProfile::Minimum, "1.0"),
    ("urn:factur-x.eu:1p0:basicwl", InvoiceProfile::BasicWl, "1.0"),
    ("urn:cen.eu:en16931:2017#compliant#urn:factur-x.eu:1p0:basic", InvoiceProfile::Basic, "1.0"),
    ("urn:cen.eu:en16931:2017", InvoiceProfile::En16931, "1.0"),
    ("urn:cen.eu:en16931:2017#conformant#urn:factur-x.eu:1p0:extended", InvoiceProfile::Extended, "1.0"),
    ("urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0", InvoiceProfile::XRechnung, "3.0"),
    ("urn:cen.eu:en16931:2017#compliant#urn:xoev-de:kosit:standard:xrechnung_2.3", InvoiceProfile::XRechnung, "2.3"),
    (
        "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0#conformant#\
         urn:xeinkauf.de:kosit:extension:xrechnung_3.0",
        InvoiceProfile::XRechnung,
        "3.0",
    ),
];
const EN: &str = "urn:cen.eu:en16931:2017";
const FX: &str = "urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#";

fn date() -> PdfDate {
    PdfDate::utc(2026, 12, 17, 12, 0, 0).unwrap()
}

/// An invoice with the countries of the seller and the buyer.
fn between(guideline: &str, seller: &str, buyer: &str) -> String {
    let party = |role: &str, country: &str| {
        format!(
            "<ram:{role}TradeParty><ram:PostalTradeAddress><ram:CountryID>{country}</ram:CountryID>\
             </ram:PostalTradeAddress></ram:{role}TradeParty>"
        )
    };
    let parties = format!(
        "<rsm:SupplyChainTradeTransaction><ram:ApplicableHeaderTradeAgreement>{}{}</ram:ApplicableHeaderTradeAgreement>\
         </rsm:SupplyChainTradeTransaction></rsm:CrossIndustryInvoice>",
        party("Seller", seller),
        party("Buyer", buyer)
    );
    xml(guideline).replace("</rsm:CrossIndustryInvoice>", &parties)
}

/// As much of an invoice as is read, without countries.
fn xml(guideline: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- made by a test -->\n\
         <rsm:CrossIndustryInvoice xmlns:rsm=\"urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100\" \
         xmlns:ram=\"urn:x\"><rsm:ExchangedDocumentContext><ram:GuidelineSpecifiedDocumentContextParameter>\
         <ram:ID>\n  {guideline}\n</ram:ID></ram:GuidelineSpecifiedDocumentContextParameter>\
         </rsm:ExchangedDocumentContext><rsm:ExchangedDocument><ram:ID>R 1 &amp; Söhne</ram:ID>\
         </rsm:ExchangedDocument></rsm:CrossIndustryInvoice>"
    )
}

fn builder(level: PdfaLevel) -> DocumentBuilder {
    let metadata = Metadata { title: Some("Rechnung".into()), modified: Some(date()), ..Metadata::default() };
    DocumentBuilder::pdf_a(level, &metadata, Some(&OutputIntent::srgb().unwrap())).unwrap()
}

/// With a page that shows text.
fn finish(mut doc: DocumentBuilder) -> Result<Vec<u8>, String> {
    let font = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
    let font = doc.add_font(font.to_vec()).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(99.0, 99.0));
    page.draw_text(&mut doc, font, 9.0, 9.0, 9.0, "Rechnung").unwrap();
    doc.add_page(page).unwrap();
    doc.finish().map_err(|e| e.message)
}

#[test]
fn every_profile_at_every_level() {
    for (guideline, profile, version) in PROFILES {
        for level in [PdfaLevel::A3b, PdfaLevel::A3u, PdfaLevel::A4f] {
            let text = xml(guideline);
            let invoice = Invoice::new(text.clone(), date()).unwrap();
            assert_eq!(invoice.profile(), profile);
            let mut doc = builder(level);
            doc.set_invoice(&invoice).unwrap();
            let bytes = finish(doc).unwrap();

            let doc = Document::open(&bytes).unwrap();
            assert_eq!(doc.check(), []);
            assert_eq!(doc.check_pdfa(level), []);
            assert!(doc.check_invoice().is_empty());
            let found = doc.invoice().unwrap().unwrap();
            assert_eq!(found.xml, text.as_bytes());
            assert_eq!((found.profile, found.version.as_deref()), (Some(profile), Some(version)));
            let is_small = matches!(profile, InvoiceProfile::Minimum | InvoiceProfile::BasicWl);
            let relationship = if is_small { Relationship::Data } else { Relationship::Alternative };
            assert_eq!(found.file.relationship, relationship);
            let name = if profile == InvoiceProfile::XRechnung { "xrechnung.xml" } else { "factur-x.xml" };
            assert_eq!((found.file.name.as_str(), profile.file_name()), (name, name));
            assert_eq!(found.file.media_type.as_deref(), Some("text/xml"));
            assert!(doc.metadata_xml().unwrap().unwrap().contains(&format!("xmlns:fx=\"{FX}\"")));
        }
    }
}

#[test]
fn encodings_of_the_xml() {
    let text = xml(EN);
    let units = |order: fn(u16) -> [u8; 2]| text.encode_utf16().flat_map(order).collect::<Vec<u8>>();
    let cases = [
        [b"\xEF\xBB\xBF".to_vec(), text.clone().into_bytes()].concat(),
        [vec![0xFE, 0xFF], units(u16::to_be_bytes)].concat(),
        [vec![0xFF, 0xFE], units(u16::to_le_bytes)].concat(),
    ];
    for data in cases {
        let invoice = Invoice::new(data.clone(), date()).unwrap();
        assert_eq!(invoice.profile(), InvoiceProfile::En16931);
        let mut doc = builder(PdfaLevel::A3b);
        doc.set_invoice(&invoice).unwrap();
        let bytes = finish(doc).unwrap();
        // The bytes are kept as they are.
        assert_eq!(Document::open(&bytes).unwrap().invoice().unwrap().unwrap().xml, data);
    }
}

#[test]
fn unfit_xml_is_refused() {
    let without = xml(EN).replace("ram:GuidelineSpecifiedDocumentContextParameter", "ram:Other");
    for (data, expected) in [
        (xml("urn:example").into_bytes(), "unknown profile \"urn:example\""),
        (xml("urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_").into_bytes(), "unknown profile"),
        (xml("urn:cen.eu:en16931:2017#compliant#urn:example:xrechnung_3.0").into_bytes(), "unknown profile"),
        (xml("").into_bytes(), "does not state its profile"),
        (without.into_bytes(), "does not state its profile"),
        (b"<Invoice/>".to_vec(), "no Cross Industry Invoice, but \"Invoice\""),
        (xml(EN).replace("</rsm:ExchangedDocument>", "").into_bytes(), ""),
        (b"<a>\xFF</a>".to_vec(), "neither UTF-8 nor UTF-16"),
        (b"\xFE\xFF\0".to_vec(), "ends within a character"),
        (b"\xFE\xFF\xD8\0".to_vec(), "not valid UTF-16"),
        (Vec::new(), ""),
    ] {
        let message = Invoice::new(data, date()).unwrap_err().message;
        assert!(message.contains(expected), "{expected}: {message}");
    }
}

#[test]
fn relationships() {
    let invoice = |guideline: &str| Invoice::new(xml(guideline), date()).unwrap();
    for (guideline, profile, _) in PROFILES {
        for relationship in
            [Relationship::Data, Relationship::Source, Relationship::Alternative, Relationship::Supplement]
        {
            let result = invoice(guideline).with_relationship(relationship.clone());
            assert_eq!(result.is_ok(), profile.permits(&relationship), "{profile} {relationship:?}");
        }
    }
    let mut doc = builder(PdfaLevel::A3b);
    doc.set_invoice(&invoice(EN).with_relationship(Relationship::Source).unwrap()).unwrap();
    let bytes = finish(doc).unwrap();
    let found = Document::open(&bytes).unwrap().invoice().unwrap().unwrap();
    assert_eq!(found.file.relationship, Relationship::Source);
}

#[test]
fn one_invoice_in_the_right_kind_of_document() {
    let invoice = Invoice::new(xml(EN), date()).unwrap();
    for mut doc in [DocumentBuilder::new(), builder(PdfaLevel::A4), builder(PdfaLevel::A4e)] {
        assert!(doc.set_invoice(&invoice).unwrap_err().message.contains("shall be a PDF/A-3 or PDF/A-4f file"));
    }
    let mut doc = builder(PdfaLevel::A3b);
    doc.set_invoice(&invoice).unwrap();
    assert!(doc.set_invoice(&invoice).unwrap_err().message.contains("only contain one"));
}

#[test]
fn metadata_set_later_keep_the_invoice() {
    let mut doc = builder(PdfaLevel::A3b);
    doc.set_invoice(&Invoice::new(xml(EN), date()).unwrap()).unwrap();
    // A wrong value and a title; the right value wins.
    let wrong = XmpProperty::new(FX, "Version", "9").unwrap();
    doc.set_metadata(&Metadata { title: Some("Neu".into()), properties: vec![wrong], ..Metadata::default() }).unwrap();
    let bytes = finish(doc).unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.invoice().unwrap().unwrap().version.as_deref(), Some("1.0"));
    assert_eq!(doc.xmp().unwrap().unwrap().to_metadata().title.as_deref(), Some("Neu"));
}

#[test]
fn other_attached_files() {
    for (name, media_type, data, expected) in [
        ("plan.pdf", "application/pdf", "%PDF-1.7", None),
        ("a.csv", "text/csv", "1;2", None),
        (
            "a.png",
            "image/png",
            "\u{89}PNG",
            Some("files of the type \"image/png\" such as \"a.png\" are not permitted"),
        ),
        ("b.pdf", "Application/PDF", "\n%PDF-1.7", None),
        ("a.gif", "image/gif", "GIF89a", None),
        ("b.gif", "image/gif", "GIF80a", Some("the content of \"b.gif\"")),
        ("a.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "PK\u{3}\u{4}", None),
        ("a.json", "application/json", "{}", None),
        ("a.txt", "text/plain", "a\0b", Some("the content of \"a.txt\" is not of the type text/plain")),
        ("a.xml", "text/xml", "\u{FEFF}\n<a/>", None),
        ("b.xml", "application/xml", "a", Some("the content of \"b.xml\" is not of the type application/xml")),
        ("factur-xedifact.edi", "application/EDIFACT", EDIFACT, None),
        ("a.edi", "application/EDIFACT", EDIFACT, Some("files of the type \"application/EDIFACT\"")),
        ("Factur-X.xml", "text/xml", "<a/>", Some("another file has the name of an invoice, \"Factur-X.xml\"")),
        ("a.pdf", "application/pdf", "text", Some("the content of \"a.pdf\" is not of the type application/pdf")),
        ("factur-xubl.xml", "text/xml", "<Invoice/>", None),
        ("xrechnung.xml", "text/xml", "<Invoice/>", Some("there shall be one invoice, but there are 2")),
    ] {
        let mut doc = builder(PdfaLevel::A3b);
        doc.set_invoice(&Invoice::new(xml(EN), date()).unwrap()).unwrap();
        let file = AttachedFile::embedded(name, data.as_bytes().to_vec())
            .with_media_type(media_type)
            .with_relationship(Relationship::Supplement)
            .with_modified(date());
        let file = doc.add_file(&file).unwrap();
        doc.attach_file(name, file).unwrap();
        doc.associate_file(file).unwrap();
        match (finish(doc), expected) {
            (Ok(_), None) => {}
            (Err(message), Some(expected)) => assert!(message.contains(expected), "{message}"),
            (result, expected) => panic!("{name}: {expected:?}: {result:?}"),
        }
    }
}

const EDIFACT: &str = "UNA:+.? 'UNB+UNOC:3+1+2'UNH+1+INVOIC:D:96A:UN'";
const UBL: &str = "<Invoice xmlns=\"urn:oasis:names:specification:ubl:schema:xsd:Invoice-2\"/>";

/// The objects of a file with an invoice, from 1.
const OBJECTS: [&str; 8] = [
    "<</Type/Catalog/Pages 2 0 R/Metadata 4 0 R/AF[5 0 R]/Names<</EmbeddedFiles<</Names[(factur-x.xml)5 0 R]>>>>>>",
    "<</Type/Pages/Kids[3 0 R]/Count 1>>",
    "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 8 0 R\
     /Resources<</Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>>>",
    "<</Type/Metadata/Subtype/XML>>\nstream\nMETADATA",
    "<</Type/Filespec/F(factur-x.xml)/UF(factur-x.xml)/AFRelationship/Alternative/EF<</F 6 0 R/UF 6 0 R>>>>",
    "<</Type/EmbeddedFile/Subtype/text#2Fxml/Params<</ModDate(D:20261217120000Z)>>>>\nstream\nXML",
    "<</Type/Filespec/F(factur-x.xml)/UF(factur-x.xml)/AFRelationship/Alternative/EF<</F 6 0 R/UF 6 0 R>>>>",
    "<<>>\nstream\nBT /F 9 Tf (a) Tj ET",
];

/// The metadata that Telchar writes.
fn packet() -> String {
    let mut doc = builder(PdfaLevel::A3b);
    doc.set_invoice(&Invoice::new(xml(EN), date()).unwrap()).unwrap();
    let bytes = finish(doc).unwrap();
    Document::open(&bytes).unwrap().metadata_xml().unwrap().unwrap()
}

/// The file with replaced texts, also in the metadata and the XML.
fn altered(changes: &[(&str, &str)]) -> Vec<u8> {
    altered_with(&xml(EN), &[], changes)
}

/// `more`: objects from number 9 on.
fn altered_with(invoice: &str, more: &[&str], changes: &[(&str, &str)]) -> Vec<u8> {
    let mut used = vec![false; changes.len()];
    let mut replace = |text: String| {
        changes.iter().zip(&mut used).fold(text, |text, ((from, to), used)| {
            *used |= text.contains(from);
            text.replace(from, to)
        })
    };
    let mut writer = FileWriter::new(Version { major: 1, minor: 7 });
    for object in OBJECTS.iter().chain(more) {
        let object = replace((*object).to_owned());
        let (dict, data) = object.split_once("\nstream\n").unwrap_or((&object, ""));
        let parsed = parse_object(dict.as_bytes()).unwrap();
        if object.contains("\nstream\n") {
            let data = match data {
                "METADATA" => replace(packet()),
                "XML" => replace(invoice.to_owned()),
                other => other.to_owned(),
            };
            writer.add(Stream::new(parsed.as_dictionary().unwrap().clone(), data.into_bytes()));
        } else {
            writer.add(parsed);
        }
    }
    assert!(used.iter().all(|&u| u), "{changes:?} {used:?}");
    writer.write(&TrailerInfo { root: ObjectId::new(1, 0).unwrap(), info: None }).unwrap()
}

fn messages(changes: &[(&str, &str)]) -> Vec<String> {
    report(&altered(changes))
}

fn report(bytes: &[u8]) -> Vec<String> {
    let doc = Document::open(bytes).unwrap();
    let report = doc.check_invoice();
    let label = |kind: &str, list: &[telchar_file::Diagnostic]| {
        list.iter().map(|d| format!("{kind}: {}", d.message)).collect::<Vec<_>>()
    };
    [label("problem", &report.problems), label("warning", &report.warnings)].concat()
}

#[test]
fn messages_name_their_document() {
    let bytes = altered(&[("<fx:Version>1.0<", "<fx:Version>9<")]);
    let report = Document::open(&bytes).unwrap().check_invoice();
    assert_eq!(report.problems[0].to_string(), "ZUGFeRD metadata: fx:Version is \"9\", not 1.0");
}

#[test]
fn rules() {
    assert_eq!(messages(&[]), Vec::<String>::new());
    let fx = |name: &str, value: &str| format!("<fx:{name}>{value}</fx:{name}>");
    let change = |name: &str, from: &str, to: &str| (fx(name, from), fx(name, to));
    let cases = [
        (("pdfaid:part>3<".into(), "pdfaid:part>1<".into()), "problem: the metadata shall state PDF/A-3 or PDF/A-4f"),
        (
            ("pdfaid:part>3<".into(), "pdfaid:part>2<".into()),
            "problem: the file shall be PDF/A-3 or PDF/A-4f, not PDF/A-2b",
        ),
        (change("DocumentType", "INVOICE", "ORDER"), "problem: fx:DocumentType is \"ORDER\", not INVOICE"),
        ((fx("DocumentType", "INVOICE"), String::new()), "problem: fx:DocumentType is missing"),
        (change("Version", "1.0", "1.10"), "problem: fx:Version is \"1.10\", not 1.0"),
        (change("Version", "1.0", "2p1"), "warning: fx:Version is \"2p1\", not 1.0"),
        ((fx("Version", "1.0"), String::new()), "problem: fx:Version is missing"),
        (change("ConformanceLevel", "EN 16931", "COMFORT"), "problem: fx:ConformanceLevel is \"COMFORT\", which is no"),
        ((fx("ConformanceLevel", "EN 16931"), String::new()), "problem: fx:ConformanceLevel is missing"),
        (change("ConformanceLevel", "EN 16931", "BASIC"), "warning: factur-x.xml has the profile EN 16931, but the"),
        ((fx("DocumentFileName", "factur-x.xml"), String::new()), "problem: fx:DocumentFileName is missing"),
        (
            ("<pdfaSchema:namespaceURI>urn:f".into(), "<pdfaSchema:namespaceURI>u".into()),
            "problem: the extension schema",
        ),
        (("/AF[5 0 R]".into(), String::new()), "problem: factur-x.xml shall be associated with the document"),
        (("/Names<<".into(), "/Other<<".into()), "problem: factur-x.xml shall be in the list of attached files"),
        (
            ("AFRelationship/Alternative".into(), "AFRelationship/Supplement".into()),
            "problem: the relationship Supplement",
        ),
        (("text#2Fxml".into(), "text#2Fplain".into()), "problem: the media type of factur-x.xml shall be text/xml"),
        (("/Params<</ModDate(D:20261217120000Z)>>".into(), String::new()), "warning: factur-x.xml should state when"),
        (("/F(factur-x.xml)".into(), "/F(Factur-X.xml)".into()), "problem: F of the attached file is \"Factur-X.xml\""),
        (("ExchangedDocumentContext".into(), "Other".into()), "problem: factur-x.xml does not state its profile"),
        (("CrossIndustryInvoice".into(), "Invoice".into()), "problem: factur-x.xml: the XML is no Cross Industry"),
        (("\n  urn:cen.eu:en16931:2017\n".into(), "urn:example".into()), "warning: factur-x.xml states the unknown"),
    ];
    for ((from, to), expected) in cases {
        let found = messages(&[(&from, &to)]);
        assert!(found.len() == 1 && found[0].starts_with(expected), "{expected}: {found:#?}");
    }
    // The prefix is prescribed.
    let found = messages(&[("<fx:", "<x:"), ("</fx:", "</x:"), ("xmlns:fx=", "xmlns:x=")]);
    assert!(
        found.len() == 1 && found[0].contains("the prefix of the metadata about the invoice shall be fx"),
        "{found:?}"
    );
}

#[track_caller]
fn only(found: &[String], expected: &str) {
    assert!(found.len() == 1 && found[0].starts_with(expected), "{expected}: {found:#?}");
}

const XRECHNUNG: &str = PROFILES[5].0;

#[test]
fn rules_of_countries() {
    let german = between(EN, "DE", "DE");
    let relationship = |to| [("/AFRelationship/Alternative", to)];
    assert_eq!(report(&altered_with(&german, &[], &[])), Vec::<String>::new());
    // Germany only permits Alternative; others permit Data and Source, too.
    for to in ["/AFRelationship/Data", "/AFRelationship/Source"] {
        let found = report(&altered_with(&german, &[], &relationship(to)));
        only(&found, "problem: the relationship shall be Alternative for the profile EN 16931 between German parties");
        for (seller, buyer) in [("FR", "FR"), ("DE", "FR"), ("FR", "DE")] {
            let bytes = altered_with(&between(EN, seller, buyer), &[], &relationship(to));
            assert_eq!(report(&bytes), Vec::<String>::new());
        }
    }
    let invoice = |text: String| Invoice::new(text, date()).unwrap();
    let error = invoice(german.clone()).with_relationship(Relationship::Data).unwrap_err().message;
    assert!(error.contains("between German parties, not Data"), "{error}");
    assert!(invoice(between(EN, "DE", "AT")).with_relationship(Relationship::Data).is_ok());

    // Faults of the metadata, and pages without text, are warnings there.
    let version = [("<fx:Version>1.0<", "<fx:Version>9<")];
    let name = [("/F(factur-x.xml)", "/F(Factur-X.xml)")];
    let no_text = [("(a) Tj", "")];
    for (changes, expected) in [
        (&version, "fx:Version is \"9\", not 1.0"),
        (&name, "F of the attached file is"),
        (&no_text, "the pages show no text"),
    ] {
        only(&report(&altered_with(&german, &[], changes)), &format!("warning: {expected}"));
        only(&report(&altered_with(&between(EN, "DE", "AT"), &[], changes)), &format!("problem: {expected}"));
    }
    let type_of_file = [("text#2Fxml", "text#2Fplain")];
    only(&report(&altered_with(&german, &[], &type_of_file)), "problem: the media type");

    // New files follow the rules without exception.
    let mut doc = builder(PdfaLevel::A3b);
    doc.set_invoice(&invoice(german)).unwrap();
    doc.add_page(PageBuilder::new(Rect::from_size(9.0, 9.0))).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("the pages show no text"));
}

#[test]
fn profiles_of_countries() {
    let file = |text: String| {
        let mut doc = builder(PdfaLevel::A3b);
        doc.set_invoice(&Invoice::new(text, date()).unwrap()).unwrap();
        finish(doc)
    };
    for (guideline, profile, _) in &PROFILES[..2] {
        let expected = format!("warning: with the profile {profile}, this is no electronic invoice");
        only(&report(&file(between(guideline, "DE", "DE")).unwrap()), &expected);
        // MINIMUM does not state the country of the buyer.
        only(&report(&file(between(guideline, "DE", "")).unwrap()), &expected);
        for (seller, buyer) in [("DE", "FR"), ("FR", "FR"), ("", "DE")] {
            assert_eq!(report(&file(between(guideline, seller, buyer)).unwrap()), Vec::<String>::new());
        }
    }
    assert!(file(between(XRECHNUNG, "DE", "DE")).is_ok());
    assert!(file(between(XRECHNUNG, "DE", "FR")).is_ok());
    let error = file(between(XRECHNUNG, "FR", "FR")).unwrap_err();
    assert!(error.contains("XRECHNUNG shall not be used between French parties"), "{error}");
}

#[test]
fn pages_without_text() {
    let expected = "problem: the pages show no text";
    for (from, to) in [
        ("(a) Tj", ""),
        ("(a) Tj", "() Tj"),
        ("(a) Tj", "3 Tr (a) Tj"),
        ("(a) Tj", "7 Tr (a) Tj"),
        ("/Contents 8 0 R", ""),
    ] {
        only(&messages(&[(from, to)]), expected);
    }
    for (from, to) in [("(a) Tj", "[5 (a)] TJ"), ("(a) Tj", "3 Tr (a) Tj 0 Tr (b) Tj")] {
        assert_eq!(messages(&[(from, to)]), Vec::<String>::new());
    }
    // What cannot be read is not reported as missing.
    let bytes = altered(&[("<<>>\nstream", "<</Filter/FlateDecode>>\nstream")]);
    assert_eq!(report(&bytes), Vec::<String>::new());
}

#[test]
fn other_files_of_existing_documents() {
    // In the list of the document, of a page, and in an annotation.
    let file = "<</Type/Filespec/F(NAME)/UF(NAME)/AFRelationship/Supplement/EF<</F 10 0 R>>>>";
    let document = ("/AF[5 0 R]", "/AF[5 0 R 9 0 R]");
    let page = ("/MediaBox", "/AF[9 0 R]/MediaBox");
    let annotation = ("/MediaBox", "/Annots[<</Type/Annot/Subtype/FileAttachment/Rect[0 0 9 9]/FS 9 0 R>>]/MediaBox");
    for place in [document, page, annotation] {
        for (name, media_type, data, expected) in [
            ("a.png", "image#2Fpng", "\u{89}PNG", Some("problem: files of the type \"image/png\"")),
            ("a.pdf", "application#2Fpdf", "text", Some("problem: the content of \"a.pdf\"")),
            ("a.csv", "text#2Fcsv", "1;2", None),
            (
                "a.xml",
                "text#2Fxml",
                UBL,
                Some("warning: \"a.xml\" is an invoice, too. If it is the same one, its name"),
            ),
            ("factur-xubl.xml", "text#2Fxml", UBL, None),
            ("a.txt", "text#2Fplain", EDIFACT, Some("warning: \"a.txt\" is an invoice, too.")),
        ] {
            let stream = format!("<</Type/EmbeddedFile/Subtype/{media_type}>>\nstream\n{data}");
            let found = report(&altered_with(&xml(EN), &[&file.replace("NAME", name), &stream], &[place]));
            match expected {
                Some(expected) => only(&found, expected),
                None => assert_eq!(found, Vec::<String>::new(), "{name}"),
            }
        }
    }
}

#[test]
fn files_without_or_with_wrong_metadata() {
    // Any other namespace.
    let bytes = altered(&[("xmlns:fx=\"urn:factur-x", "xmlns:fx=\"urn:other")]);
    let doc = Document::open(&bytes).unwrap();
    let found = doc.invoice().unwrap().unwrap();
    assert_eq!(
        (found.profile, found.version, found.file.name.as_str()),
        (Some(InvoiceProfile::En16931), None, "factur-x.xml")
    );
    let report = doc.check_invoice();
    assert!(report.problems.iter().any(|d| d.message.contains("(fx) are missing")), "{report:?}");
    // Damaged metadata do not prevent reading.
    let bytes = altered(&[("<rdf:RDF", "<rdf:RDF &")]);
    assert!(Document::open(&bytes).unwrap().invoice().unwrap().is_some());
    // The metadata name a file that is not there.
    let names = [("(factur-x.xml)", "(other.xml)")];
    let bytes = altered(&names);
    assert!(
        Document::open(&bytes).unwrap().invoice().unwrap_err().message.contains("\"factur-x.xml\" is not attached")
    );
    assert!(messages(&names).iter().any(|m| m.contains("the invoice factur-x.xml is not attached")));
    // No invoice at all.
    let bytes = finish(builder(PdfaLevel::A3b)).unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.invoice().unwrap(), None);
    assert!(!doc.check_invoice().is_empty());
}

#[test]
fn metadata_of_zugferd_2_0() {
    let old = [
        ("urn:factur-x:pdfa", "urn:zugferd:pdfa"),
        ("<fx:", "<zf:"),
        ("</fx:", "</zf:"),
        ("xmlns:fx=", "xmlns:zf="),
        ("factur-x.xml", "zugferd-invoice.xml"),
        (">1.0</zf:Version", ">2p0</zf:Version"),
    ];
    let found = messages(&old);
    assert!(found.len() == 1 && found[0].contains("ZUGFeRD 2.0, which are deprecated"), "{found:?}");
    let bytes = altered(&old);
    let found = Document::open(&bytes).unwrap().invoice().unwrap().unwrap();
    assert_eq!((found.version.as_deref(), found.file.name.as_str()), (Some("2p0"), "zugferd-invoice.xml"));
}

#[test]
fn the_same_file_twice_is_one_invoice() {
    // Twice in AF, and twice in the list of attached files, which is a fault.
    let twice =
        [("/AF[5 0 R]", "/AF[5 0 R 5 0 R]"), ("[(factur-x.xml)5 0 R]", "[(factur-x.xml)5 0 R(factur-x.xml)5 0 R]")];
    assert_eq!(messages(&twice), Vec::<String>::new());
    let bytes = altered(&twice);
    let doc = Document::open(&bytes).unwrap();
    assert!(doc.invoice().unwrap().is_some());
    assert!(doc.check().iter().any(|d| d.message.contains("sorted and unique")), "{:?}", doc.check());
    // Two specifications of one stream are the same file as well.
    assert_eq!(messages(&[("/AF[5 0 R]", "/AF[7 0 R]")]), Vec::<String>::new());
}

#[test]
fn two_invoices_are_an_error() {
    let second = "/AF[5 0 R<</Type/Filespec/F(xrechnung.xml)/UF(xrechnung.xml)/EF<</F 6 0 R>>>>]";
    let changes = [("/AF[5 0 R]", second)];
    let bytes = altered(&changes);
    let message = Document::open(&bytes).unwrap().invoice().unwrap_err().message;
    assert!(message.contains("2: factur-x.xml (5 0 R), xrechnung.xml (6 0 R)"), "{message}");
    assert!(messages(&changes).iter().any(|m| m.contains("there shall be one invoice")));
}

#[test]
fn unsorted_attachments_are_listed() {
    let names = "[(z.xml)5 0 R(factur-x.xml)7 0 R]";
    let bytes = altered(&[("[(factur-x.xml)5 0 R]", names)]);
    let doc = Document::open(&bytes).unwrap();
    let listed: Vec<String> = doc.attachments().unwrap().into_iter().map(|(name, _)| name).collect();
    assert_eq!(listed, ["z.xml", "factur-x.xml"]);
    assert!(doc.check().iter().any(|d| d.message.contains("sorted and unique")), "{:?}", doc.check());
}
