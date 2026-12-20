//! Codes for payments. The texts with the numbers of examples are those of the
//! guidelines (EPC069-12, and Annex A of the Swiss guidelines).
#![allow(missing_docs, clippy::unwrap_used)]

use telchar_barcodes::{
    Barcode, CreditTransfer, SwissParty, SwissPayment, creditor_reference, is_creditor_reference, is_iban, qr_reference,
};

fn transfer() -> CreditTransfer {
    CreditTransfer {
        name: "Franz Mustermänn".into(),
        iban: "DE71 1102 2033 0123 4567 89".into(),
        bic: Some("BHBLDEHHXXX".into()),
        cents: Some(1230),
        purpose: Some("GDDS".into()),
        reference: Some("RF18539007547034".into()),
        ..CreditTransfer::default()
    }
}

type Change<T> = fn(&mut T);

#[test]
fn transfers() {
    let code = Barcode::credit_transfer(&transfer()).unwrap();
    let lines =
        ["BCD", "002", "1", "SCT", "BHBLDEHHXXX", "Franz Mustermänn", "DE71110220330123456789", "EUR12.30", "GDDS"];
    assert_eq!(code.text(), lines.join("\n") + "\nRF18539007547034");
    // Version 6, like the one in the example.
    assert_eq!(code.width(), 41);
    let other = CreditTransfer {
        bic: None,
        purpose: None,
        cents: None,
        reference: None,
        message: "Spende".into(),
        ..transfer()
    };
    assert!(other.payload().unwrap().ends_with("\nSCT\n\nFranz Mustermänn\nDE71110220330123456789\n\n\n\nSpende"));
    let short = CreditTransfer { message: String::new(), ..other.clone() };
    assert!(short.payload().unwrap().ends_with("6789"));
    // The largest ones of both limits.
    let long = CreditTransfer { message: "x".repeat(140), name: "ä".repeat(70), information: "z".repeat(8), ..other };
    assert_eq!(long.payload().unwrap().len(), 331);
    assert_eq!(Barcode::credit_transfer(&long).unwrap().width(), 69);
    let longer = CreditTransfer { information: "z".repeat(9), ..long };
    assert!(longer.payload().unwrap_err().message.contains("331"));
}

#[test]
fn wrong_transfers() {
    let wrong: [(&str, Change<CreditTransfer>); 12] = [
        ("IBAN", |t| t.iban = "DE71110220330123456788".into()),
        ("IBAN", |t| t.iban = String::new()),
        ("BIC", |t| t.bic = Some("BHBL".into())),
        ("name", |t| t.name = " ".into()),
        ("70", |t| t.name = "x".repeat(71)),
        ("control", |t| t.name = "a\nb".into()),
        ("amount", |t| t.cents = Some(0)),
        ("amount", |t| t.cents = Some(100_000_000_000)),
        ("purpose", |t| t.purpose = Some("GOODS".into())),
        ("either", |t| t.message = "both".into()),
        ("creditor reference", |t| t.reference = Some("RF19539007547034".into())),
        ("35", |t| t.reference = Some("1".repeat(36))),
    ];
    for (message, change) in wrong {
        let mut transfer = transfer();
        change(&mut transfer);
        let error = Barcode::credit_transfer(&transfer).unwrap_err();
        assert!(error.message.contains(message), "{error}");
    }
}

#[test]
fn references() {
    assert_eq!(qr_reference("21000000000313947143000901").unwrap(), "210000000003139471430009017");
    assert_eq!(qr_reference("820779122585742128669").unwrap(), "000008207791225857421286694");
    assert!(qr_reference("").is_err() && qr_reference("12a").is_err() && qr_reference(&"1".repeat(27)).is_err());
    assert_eq!(creditor_reference("539007547034").unwrap(), "RF18539007547034");
    // Example 4 of the Swiss guidelines has the wrong check number 72.
    assert_eq!(creditor_reference("0191230100405jsh0438").unwrap(), "RF240191230100405JSH0438");
    assert!(!is_creditor_reference("RF720191230100405JSH0438"));
    assert!(creditor_reference("a-b").is_err() && creditor_reference(&"1".repeat(22)).is_err());
    assert!(is_creditor_reference("RF240191230100405JSH0438") && !is_creditor_reference("RF1é39007547034"));
    for good in ["CH6431961000004421557", "DE02120300000000202051", "BE72000000001616"] {
        assert!(is_iban(good), "{good}");
    }
    for wrong in
        ["CH6431961000004421558", "ch6431961000004421557", "CH64 31961000004421557", "", "É", "1234567890123456"]
    {
        assert!(!is_iban(wrong), "{wrong}");
    }
}

fn party(name: &str, building: &str) -> SwissParty {
    let [street, postal_code, town, country] = ["Musterstrasse", "8000", "Seldwyla", "CH"].map(String::from);
    SwissParty { name: name.into(), street, building: building.into(), postal_code, town, country }
}

/// Example 2.
fn payment() -> SwissPayment {
    SwissPayment {
        iban: "CH44 3199 9123 0008 8901 2".into(),
        creditor: party("Max Muster & Söhne", "123"),
        rappen: Some(194_975),
        debtor: Some(party("Simon Muster", "1")),
        reference: Some("210000000003139471430009017".into()),
        message: "Order from 15.10.2020".into(),
        billing_information: "//S1/10/1234/11/201021/30/102673386/32/7.7/40/0:30".into(),
        alternatives: vec!["eBill/B/simon.muster@example.com".into()],
        ..SwissPayment::default()
    }
}

#[test]
fn swiss_payments() {
    let payment = payment();
    let expected = "SPC\n0200\n1\nCH4431999123000889012\nS\nMax Muster & Söhne\nMusterstrasse\n123\n8000\nSeldwyla\nCH\n\
         \n\n\n\n\n\n\n1949.75\nCHF\nS\nSimon Muster\nMusterstrasse\n1\n8000\nSeldwyla\nCH\nQRR\n\
         210000000003139471430009017\nOrder from 15.10.2020\nEPD\n\
         //S1/10/1234/11/201021/30/102673386/32/7.7/40/0:30\neBill/B/simon.muster@example.com";
    assert_eq!(Barcode::swiss_payment(&payment).unwrap().text(), expected);
    assert_eq!(payment.printed_iban(), "CH44 3199 9123 0008 8901 2");
    assert_eq!(payment.printed_reference().unwrap(), "21 00000 00003 13947 14300 09017");
    assert_eq!(payment.printed_amount().unwrap(), "1 949.75");
    assert_eq!(payment.creditor.printed_address(), ["Musterstrasse 123", "8000 Seldwyla"]);

    // Example 3: without amount, debtor and reference.
    let mut gift = SwissPayment {
        iban: "CH5204835012345671000".into(),
        creditor: party("Muster Stiftung", ""),
        ..SwissPayment::default()
    };
    let text = gift.payload().unwrap();
    assert!(text.ends_with(&format!("\nCH{}CHF{}NON\n\n\nEPD", "\n".repeat(9), "\n".repeat(8))), "{text:?}");
    assert_eq!(text.lines().count(), 31);
    gift.reference = Some("RF18 5390 0754 7034".into());
    assert!(gift.payload().unwrap().contains("\nSCOR\nRF18539007547034\n"));
    assert_eq!(gift.printed_reference().unwrap(), "RF18 5390 0754 7034");
    (gift.rappen, gift.message) = (Some(0), SwissPayment::NOT_FOR_PAYMENT[0].into());
    assert!(gift.payload().unwrap().contains("\n0.00\nCHF\n"));
    (gift.rappen, gift.creditor.country) = (Some(12_345_678_900), "LI".into());
    assert_eq!(gift.printed_amount().unwrap(), "123 456 789.00");
    assert_eq!(gift.creditor.printed_address(), ["Musterstrasse", "LI-8000 Seldwyla"]);
}

#[test]
fn wrong_swiss_payments() {
    let wrong: [(&str, Change<SwissPayment>); 18] = [
        ("no IBAN", |p| p.iban = "DE02120300000000202051".into()),
        ("no IBAN", |p| p.iban = "CH4431999123000889013".into()),
        ("QR reference", |p| p.reference = None),
        ("QR reference", |p| p.reference = Some("210000000003139471430009018".into())),
        ("QR reference", |p| p.reference = Some("RF18539007547034".into())),
        ("creditor reference", |p| p.iban = "CH5204835012345671000".into()),
        ("amount", |p| p.rappen = Some(0)),
        ("amount", |p| p.rappen = Some(u64::MAX)),
        ("name", |p| p.creditor.name = String::new()),
        ("postal code", |p| p.debtor.as_mut().unwrap().postal_code = String::new()),
        ("country", |p| p.creditor.country = "Switzerland".into()),
        ("16", |p| p.creditor.building = "1".repeat(17)),
        ("140", |p| p.message = "x".repeat(91)),
        ("//", |p| p.billing_information = "S1".into()),
        ("two", |p| p.alternatives = vec!["a/b".into(); 3]),
        ("100", |p| p.alternatives = vec!["a".repeat(101)]),
        ("not allowed", |p| p.message = "Danke 😀".into()),
        ("control", |p| p.message = "a\tb".into()),
    ];
    for (message, change) in wrong {
        let mut payment = payment();
        change(&mut payment);
        let error = Barcode::swiss_payment(&payment).unwrap_err();
        assert!(error.message.contains(message), "{message}: {error}");
    }
    // All characters have two bytes.
    let mut long = payment();
    let wide = |count| "ä".repeat(count);
    (long.message, long.billing_information) = (wide(140), String::new());
    long.alternatives = vec![wide(100), wide(100)];
    (long.creditor.name, long.creditor.street, long.creditor.town) = (wide(70), wide(70), wide(35));
    assert!(Barcode::swiss_payment(&long).unwrap_err().message.contains("997"));
}
