//! Generates `examples/output/swiss-bill.pdf`: Swiss QR-bills with the payment
//! part and the receipt, in a tagged file. The data are those of examples in
//! the Swiss Implementation Guidelines; nobody can pay them.
//!
//! `swiss_bill [<regular font> <bold font>]`: real bills may only use Arial,
//! Frutiger, Helvetica or Liberation Sans. Without fonts, the one for tests is
//! used.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::barcodes::{SwissParty, SwissPayment};
use telchar::document::{
    DocumentBuilder, Metadata, PageBuilder, Rect, StandardType as T, SwissLanguage, SwissPaymentPart, SwissSeparation,
    mm,
};

const FONT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");

fn party(name: &str, building: &str) -> SwissParty {
    let [street, postal_code, town, country] = ["Musterstrasse", "8000", "Seldwyla", "CH"].map(String::from);
    SwissParty { name: name.into(), street, building: building.into(), postal_code, town, country }
}

fn main() -> telchar::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (regular, bold) = match args.as_slice() {
        [_, regular, bold] => (regular.as_str(), bold.as_str()),
        _ => (FONT, FONT),
    };
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata {
        title: Some("Swiss QR-bills".into()),
        language: Some("en".into()),
        ..Metadata::default()
    })?;
    doc.set_display_doc_title();
    let (font, bold) = (doc.add_font(std::fs::read(regular)?)?, doc.add_font(std::fs::read(bold)?)?);
    let root = doc.add_element(None, T::Document)?;

    let full = SwissPayment {
        iban: "CH44 3199 9123 0008 8901 2".into(),
        creditor: party("Max Muster & Söhne", "123"),
        rappen: Some(194_975),
        debtor: Some(party("Simon Muster", "1")),
        reference: Some("21 00000 00003 13947 14300 09017".into()),
        message: "Auftrag vom 15.10.2020".into(),
        billing_information: "//S1/10/1234/11/201021/30/102673386/32/7.7/40/0:30".into(),
        alternatives: vec!["eBill/B/simon.muster@example.com".into()],
        ..SwissPayment::default()
    };
    // Who pays writes the amount and the name.
    let gift = SwissPayment {
        iban: "CH52 0483 5012 3456 7100 0".into(),
        creditor: SwissParty {
            name: "Muster Stiftung".into(),
            street: "P.O. Box".into(),
            postal_code: "3001".into(),
            town: "Bern".into(),
            country: "CH".into(),
            ..SwissParty::default()
        },
        ..SwissPayment::default()
    };
    // As long as possible.
    let mut long = SwissPayment { message: "Lieferung von Ersatzteilen ".repeat(3).trim().into(), ..full.clone() };
    long.creditor.name = "Schweizerische Gesellschaft für Feinmechanik und Uhrenbau, Werk Nord".into();
    long.creditor.street = "Strasse der Vereinigten Uhrmacherinnen und Uhrmacher von Seldwyla".into();
    long.debtor = Some(long.creditor.clone());
    long.alternatives.push(format!("Other/{}", "long ".repeat(18)));

    let pages = [
        (&full, SwissLanguage::German, SwissSeparation::Scissors),
        (&gift, SwissLanguage::French, SwissSeparation::Text),
        (&full, SwissLanguage::Italian, SwissSeparation::Perforated),
        (&long, SwissLanguage::English, SwissSeparation::Scissors),
    ];
    for (payment, language, separation) in pages {
        let mut page = PageBuilder::new(Rect::from_size(mm(210.0), mm(297.0)));
        let heading = doc.add_element(Some(root), T::Heading(1))?;
        page.with_tag(&mut doc, heading, |page, doc| page.draw_text(doc, font, 18.0, mm(20.0), mm(270.0), "QR-bill"))?;
        let part = doc.add_element(Some(root), T::Sect)?;
        let options =
            SwissPaymentPart { language, separation, parent: Some(part), ..SwissPaymentPart::new(font, bold) };
        page.draw_swiss_payment(&mut doc, payment, &options)?;
        doc.add_page(page)?;
    }
    std::fs::write("examples/output/swiss-bill.pdf", doc.finish()?)?;
    Ok(())
}
