//! The payment part of Swiss QR-bills.
#![allow(missing_docs, clippy::unwrap_used)]

use telchar_barcodes::{SwissParty, SwissPayment};
use telchar_document::{
    Document, DocumentBuilder, PageBuilder, Rect, StandardType, SwissLanguage, SwissPaymentPart, SwissSeparation,
};
use telchar_syntax::{ErrorKind, Result};

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn payment() -> SwissPayment {
    SwissPayment {
        iban: "CH5204835012345671000".into(),
        creditor: SwissParty {
            name: "Muster Stiftung".into(),
            postal_code: "3001".into(),
            town: "Bern".into(),
            country: "CH".into(),
            ..SwissParty::default()
        },
        ..SwissPayment::default()
    }
}

fn draw(
    payment: &SwissPayment,
    change: impl FnOnce(&mut SwissPaymentPart),
    is_tagged: bool,
) -> Result<(String, String)> {
    let mut doc = DocumentBuilder::new();
    doc.set_compress(false);
    let font = doc.add_font(FONT)?;
    let mut part = SwissPaymentPart::new(font, font);
    change(&mut part);
    if is_tagged {
        part.parent = Some(doc.add_element(None, StandardType::Document)?);
    }
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_swiss_payment(&mut doc, payment, &part)?;
    doc.add_page(page)?;
    let bytes = doc.finish()?;
    let doc = Document::open(&bytes)?;
    let text = doc.page_text(&doc.pages()?[0])?.text();
    Ok((String::from_utf8_lossy(&bytes).into_owned(), text))
}

#[test]
fn texts_and_fields() {
    let mut payment = payment();
    let (content, text) = draw(&payment, |_| {}, false).unwrap();
    // On the receipt and on the payment part.
    for word in ["Konto / Zahlbar an", "CH52 0483 5012 3456 7100 0", "Zahlbar durch (Name/Adresse)", "CHF", "3001 Bern"]
    {
        assert_eq!(text.matches(word).count(), 2, "{word}: {text}");
    }
    assert!(text.contains("Empfangsschein") && text.contains("Zahlteil") && text.contains("Annahmestelle"));
    assert!(!text.contains("Referenz") && !text.contains("Informationen") && !text.contains("Vor der Einzahlung"));
    // Two fields for each part, with four corners.
    assert_eq!(content.matches("0.75 w").count(), 4);
    payment.rappen = Some(1);
    payment.debtor = Some(payment.creditor.clone());
    payment.message = "Danke".into();
    let part = |part: &mut SwissPaymentPart| {
        (part.language, part.separation) = (SwissLanguage::Italian, SwissSeparation::Text);
    };
    let (content, text) = draw(&payment, part, false).unwrap();
    assert_eq!((content.matches("0.75 w").count(), text.matches("0.01").count()), (0, 2));
    assert_eq!((text.matches("Pagabile da").count(), text.matches("Danke").count()), (2, 1));
    assert!(text.contains("Da staccare prima del versamento"));
}

#[test]
fn tagged_parts() {
    let (content, _) = draw(&payment(), |_| {}, true).unwrap();
    assert!(content.contains("/Alt (Swiss QR Code)") && content.contains("/Artifact BMC"));
    let perforated = |part: &mut SwissPaymentPart| part.separation = SwissSeparation::Perforated;
    let (content, _) = draw(&payment(), perforated, true).unwrap();
    assert_eq!(content.matches("/Artifact BMC").count(), 4);
}

#[test]
fn what_does_not_fit() {
    let mut payment = payment();
    payment.iban = "CH5204835012345671001".into();
    assert_eq!(draw(&payment, |_| {}, false).unwrap_err().kind, ErrorKind::OutOfRange);
    let mut payment = self::payment();
    payment.creditor.name = "W".repeat(70);
    payment.creditor.street = "W".repeat(70);
    payment.creditor.town = "W".repeat(35);
    draw(&payment, |_| {}, false).unwrap();
    payment.debtor = Some(payment.creditor.clone());
    payment.reference = Some("RF18539007547034".into());
    assert_eq!(draw(&payment, |_| {}, false).unwrap_err().kind, ErrorKind::LimitExceeded);
    // Other procedures are cut.
    let mut payment = self::payment();
    payment.alternatives = vec!["Name/".to_owned() + &"W".repeat(95)];
    assert!(draw(&payment, |_| {}, false).unwrap().1.contains("WW..."));
}

#[test]
fn long_names_of_alternative_procedures_end() {
    let mut payment = payment();
    payment.alternatives = vec![format!("{}: more", "W".repeat(80))];
    let (_, text) = draw(&payment, |_| {}, false).unwrap();
    assert!(text.contains("WWW...") && !text.contains("more"), "{text}");
}
