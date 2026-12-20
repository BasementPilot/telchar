//! QR codes for payments: SEPA credit transfers (EPC069-12, version 3.0), and
//! the Swiss QR Code (Swiss Implementation Guidelines for the QR-bill,
//! version 2.3).

use crate::qr::{QrOptions, bytes_with_text};
use crate::{Barcode, invalid};
use std::fmt::Write;
use telchar_syntax::Result;

/// 999 999 999.99, the largest amount of both codes.
const MAX_AMOUNT: u64 = 99_999_999_999;

/// Whether a text is an international bank account number (ISO 13616) with a
/// right check number. Capital letters, digits and no spaces.
#[must_use]
pub fn is_iban(text: &str) -> bool {
    let bytes = text.as_bytes();
    (15..=34).contains(&bytes.len())
        && bytes.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && bytes[..2].iter().all(u8::is_ascii_uppercase)
        && bytes[2..4].iter().all(u8::is_ascii_digit)
        && remainder(text) == Some(1)
}

/// Whether a text is a creditor reference (ISO 11649), such as
/// `RF18539007547034`, with a right check number.
#[must_use]
pub fn is_creditor_reference(text: &str) -> bool {
    (5..=25).contains(&text.len())
        && text.bytes().all(|b| b.is_ascii_alphanumeric())
        && text.as_bytes()[..2].eq_ignore_ascii_case(b"RF")
        && text.as_bytes()[2..4].iter().all(u8::is_ascii_digit)
        && remainder(text) == Some(1)
}

/// A creditor reference (ISO 11649) for a number of one's own, which has up
/// to 21 letters and digits: `RF` and a check number come before it.
pub fn creditor_reference(number: &str) -> Result<String> {
    let number = number.to_ascii_uppercase();
    if !(1..=21).contains(&number.len()) || !number.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(invalid("a creditor reference needs 1 to 21 letters and digits"));
    }
    let check = 98 - remainder(&format!("RF00{number}")).unwrap_or_default();
    Ok(format!("RF{check:02}{number}"))
}

/// The remainder modulo 97 of ISO 7064, after the first four characters were
/// moved to the end.
fn remainder(text: &str) -> Option<u32> {
    let (start, rest) = text.split_at_checked(4)?;
    rest.chars().chain(start.chars()).try_fold(0, |sum, c| {
        let value = c.to_digit(36)?;
        Some(if value < 10 { sum * 10 + value } else { sum * 100 + value } % 97)
    })
}

/// A QR reference of the Swiss QR-bill for a number of one's own with up to
/// 26 digits: zeros come before it, and the check digit comes last.
pub fn qr_reference(number: &str) -> Result<String> {
    if !(1..=26).contains(&number.len()) || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("a QR reference needs 1 to 26 digits"));
    }
    let check = check_digit(number);
    Ok(format!("{number:0>26}{check}"))
}

/// Modulo 10, recursive (Annex B of the Swiss guidelines).
fn check_digit(digits: &str) -> usize {
    const NEXT: [usize; 10] = [0, 9, 4, 6, 8, 2, 7, 1, 3, 5];
    let carry = digits.bytes().fold(0, |carry, digit| NEXT[(carry + usize::from(digit.wrapping_sub(b'0'))) % 10]);
    (10 - carry) % 10
}

fn amount(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn check_length(what: &str, text: &str, longest: usize) -> Result<()> {
    if text.chars().count() > longest {
        return Err(invalid(format!("{what} has more than {longest} characters")));
    }
    if text.chars().any(char::is_control) {
        return Err(invalid(format!("{what} has line breaks or other control characters")));
    }
    Ok(())
}

/// What a QR code for a SEPA credit transfer asks for, also known as
/// GiroCode. Programs for banking fill in a transfer with it. The same data
/// shall also be on the page as text.
///
/// ```
/// use telchar_barcodes::{Barcode, CreditTransfer};
///
/// let transfer = CreditTransfer {
///     name: "Musterdruck GmbH".into(),
///     iban: "DE02 1203 0000 0000 2020 51".into(),
///     cents: Some(158627),
///     message: "Rechnung 2026-0107".into(),
///     ..CreditTransfer::default()
/// };
/// let code = Barcode::credit_transfer(&transfer)?;
/// assert!(code.text().starts_with("BCD\n002\n1\nSCT\n"));
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CreditTransfer {
    /// The beneficiary, up to 70 characters.
    pub name: String,
    /// The account, which may have spaces.
    pub iban: String,
    /// The bank, which is only necessary outside of the European Economic
    /// Area.
    pub bic: Option<String>,
    /// The amount in cents, from 1. Without it, the payer fills it in.
    pub cents: Option<u64>,
    /// A code for the purpose (ISO 20022), up to 4 letters.
    pub purpose: Option<String>,
    /// A structured reference, up to 35 characters, such as that of
    /// [`creditor_reference`]. Not together with a message.
    pub reference: Option<String>,
    /// The message, up to 140 characters.
    pub message: String,
    /// Information for the payer that is not part of the transfer, up to 70
    /// characters.
    pub information: String,
}

impl CreditTransfer {
    /// The text in the code.
    pub fn payload(&self) -> Result<String> {
        let iban = compact(&self.iban);
        if !is_iban(&iban) {
            return Err(invalid(format!("{} is no IBAN, or it has a typing error", self.iban)));
        }
        if self.name.trim().is_empty() {
            return Err(invalid("a transfer needs the name of the beneficiary"));
        }
        let bic = self.bic.as_deref().unwrap_or_default();
        if !matches!(bic.len(), 0 | 8 | 11) || !bic.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            return Err(invalid(format!("{bic} is no BIC")));
        }
        let purpose = self.purpose.as_deref().unwrap_or_default();
        if purpose.len() > 4 || !purpose.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(invalid("the purpose of a transfer has up to 4 letters"));
        }
        let reference = self.reference.as_deref().unwrap_or_default();
        if !reference.is_empty() && !self.message.is_empty() {
            return Err(invalid("a transfer has either a reference or a message"));
        }
        if reference.starts_with("RF") && !is_creditor_reference(reference) {
            return Err(invalid(format!("{reference} is no creditor reference, or it has a typing error")));
        }
        check_length("the name of the beneficiary", &self.name, 70)?;
        check_length("the reference", reference, 35)?;
        check_length("the message", &self.message, 140)?;
        check_length("the information", &self.information, 70)?;
        let amount = match self.cents {
            None => String::new(),
            Some(cents @ 1..=MAX_AMOUNT) => format!("EUR{}", amount(cents)),
            Some(_) => return Err(invalid("the amount of a transfer shall be 0.01 to 999999999.99")),
        };
        let parts = [
            "BCD",
            "002",
            "1",
            "SCT",
            bic,
            &self.name,
            &iban,
            &amount,
            purpose,
            reference,
            &self.message,
            &self.information,
        ];
        let text = parts.join("\n");
        // Nothing follows the last element that is filled in.
        let text = text.trim_end_matches('\n').to_owned();
        if text.len() > 331 {
            return Err(invalid("a code for a transfer cannot have more than 331 bytes"));
        }
        Ok(text)
    }
}

fn compact(text: &str) -> String {
    text.chars().filter(|c| *c != ' ').collect()
}

/// Someone who is paid or pays, with the structured address that the Swiss
/// QR-bill needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwissParty {
    /// The name, up to 70 characters; for those who are paid that of the
    /// account.
    pub name: String,
    /// The street, up to 70 characters, or empty.
    pub street: String,
    /// The number of the building, up to 16 characters, or empty.
    pub building: String,
    /// The postal code, up to 16 characters, without the country.
    pub postal_code: String,
    /// The town, up to 35 characters.
    pub town: String,
    /// The country, such as `CH` (ISO 3166-1).
    pub country: String,
}

/// The currency of a Swiss QR-bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SwissCurrency {
    /// Swiss francs.
    #[default]
    Chf,
    /// Euros.
    Eur,
}

impl SwissCurrency {
    /// The code of ISO 4217.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Chf => "CHF",
            Self::Eur => "EUR",
        }
    }
}

/// The data of a Swiss QR-bill.
///
/// ```
/// use telchar_barcodes::{Barcode, SwissParty, SwissPayment, qr_reference};
///
/// let creditor = SwissParty {
///     name: "Max Muster & Söhne".into(),
///     street: "Musterstrasse".into(),
///     building: "123".into(),
///     postal_code: "8000".into(),
///     town: "Seldwyla".into(),
///     country: "CH".into(),
/// };
/// let payment = SwissPayment {
///     iban: "CH64 3196 1000 0044 2155 7".into(),
///     creditor,
///     rappen: Some(5000),
///     reference: Some(qr_reference("820779122585742128669")?),
///     ..SwissPayment::default()
/// };
/// let code = Barcode::swiss_payment(&payment)?;
/// assert!(code.text().starts_with("SPC\n0200\n1\nCH6431961000004421557\nS\n"));
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwissPayment {
    /// The account, which may have spaces: an IBAN of Switzerland or
    /// Liechtenstein. A QR-IBAN needs a QR reference.
    pub iban: String,
    /// The holder of the account.
    pub creditor: SwissParty,
    /// The amount in hundredths of the currency. Without it, the payer fills
    /// it in. 0 is for bills that are not to be paid, with one of the messages
    /// of [`SwissPayment::NOT_FOR_PAYMENT`].
    pub rappen: Option<u64>,
    /// The currency.
    pub currency: SwissCurrency,
    /// Who pays. Without them, there is space for writing.
    pub debtor: Option<SwissParty>,
    /// The reference of [`qr_reference`] for a QR-IBAN, or that of
    /// [`creditor_reference`] for another IBAN.
    pub reference: Option<String>,
    /// The message, up to 140 characters together with the next field.
    pub message: String,
    /// Structured data for the accounting of who pays, which begin with `//`.
    pub billing_information: String,
    /// Up to two other ways to pay, each with up to 100 characters, such as
    /// `eBill/B/name@example.com`.
    pub alternatives: Vec<String>,
}

impl SwissPayment {
    /// What the message has to be with the amount 0, in German, French,
    /// Italian and English (4.4).
    pub const NOT_FOR_PAYMENT: [&str; 4] = [
        "NICHT ZUR ZAHLUNG VERWENDEN",
        "NE PAS UTILISER POUR LE PAIEMENT",
        "NON UTILIZZARE PER IL PAGAMENTO",
        "DO NOT USE FOR PAYMENT",
    ];

    /// Whether the account is a QR-IBAN, whose bank number is from 30000 to
    /// 31999 (2.8).
    #[must_use]
    pub fn has_qr_iban(&self) -> bool {
        matches!(compact(&self.iban).get(4..6), Some("30" | "31"))
    }

    /// The account in groups of four, as it is printed.
    #[must_use]
    pub fn printed_iban(&self) -> String {
        groups(&compact(&self.iban), 4, 0)
    }

    /// The reference as it is printed: a QR reference in groups of five from
    /// the right, others in groups of four.
    #[must_use]
    pub fn printed_reference(&self) -> Option<String> {
        let reference = compact(self.reference.as_deref()?);
        let is_qr = self.has_qr_iban();
        Some(groups(&reference, if is_qr { 5 } else { 4 }, if is_qr { reference.len() % 5 } else { 0 }))
    }

    /// The amount as it is printed, such as `1 590.00`.
    #[must_use]
    pub fn printed_amount(&self) -> Option<String> {
        let rappen = self.rappen?;
        let whole = (rappen / 100).to_string();
        Some(format!("{}.{:02}", groups(&whole, 3, whole.len() % 3), rappen % 100))
    }

    /// The text in the code.
    pub fn payload(&self) -> Result<String> {
        let iban = compact(&self.iban);
        if !is_iban(&iban) || iban.len() != 21 || !matches!(&iban[..2], "CH" | "LI") {
            return Err(invalid(format!("{} is no IBAN of Switzerland or Liechtenstein", self.iban)));
        }
        let reference = compact(self.reference.as_deref().unwrap_or_default());
        let is_reference = reference.len() == 27
            && reference.bytes().all(|b| b.is_ascii_digit())
            && check_digit(&reference[..26]).to_string() == reference[26..];
        let kind = match (self.has_qr_iban(), reference.is_empty()) {
            (true, _) if is_reference => "QRR",
            (true, _) => return Err(invalid("a QR-IBAN needs a QR reference with 27 digits (4.3.2)")),
            (false, true) => "NON",
            (false, false) if is_creditor_reference(&reference) => "SCOR",
            _ => return Err(invalid("only a creditor reference (ISO 11649) is possible for this IBAN (4.3.2)")),
        };
        let amount = match self.rappen {
            None => String::new(),
            Some(0) if Self::NOT_FOR_PAYMENT.contains(&self.message.as_str()) => amount(0),
            Some(rappen @ 1..=MAX_AMOUNT) => amount(rappen),
            Some(_) => return Err(invalid("the amount shall be 0.01 to 999999999.99")),
        };
        let mut text = format!("SPC\n0200\n1\n{iban}\n{}\n", self.creditor.lines("the creditor")?);
        // The ultimate creditor is for the future.
        text.push_str(&"\n".repeat(7));
        let debtor = match &self.debtor {
            Some(debtor) => debtor.lines("the debtor")?,
            None => "\n".repeat(6),
        };
        let _ =
            write!(text, "{amount}\n{}\n{debtor}\n{kind}\n{reference}\n{}\nEPD", self.currency.code(), self.message);
        check_length("the message", &self.message, 140)?;
        check_length("the billing information", &self.billing_information, 140)?;
        if self.message.chars().count() + self.billing_information.chars().count() > 140 {
            return Err(invalid("the message and the billing information have more than 140 characters (4.3.3)"));
        }
        if !self.billing_information.is_empty() && !self.billing_information.starts_with("//") {
            return Err(invalid("the billing information begins with // (4.3.3)"));
        }
        if self.alternatives.len() > 2 {
            return Err(invalid("there can be two alternative procedures (3.5.5)"));
        }
        if !self.billing_information.is_empty() || !self.alternatives.is_empty() {
            let _ = write!(text, "\n{}", self.billing_information);
        }
        for alternative in &self.alternatives {
            check_length("an alternative procedure", alternative, 100)?;
            if alternative.is_empty() {
                return Err(invalid("an alternative procedure is empty"));
            }
            let _ = write!(text, "\n{alternative}");
        }
        // 4.1.1
        let is_allowed = |c: char| matches!(c, '\n' | ' '..='~' | '\u{A0}'..='\u{17F}' | '\u{218}'..='\u{21B}' | '€');
        if let Some(c) = text.chars().find(|c| !is_allowed(*c)) {
            return Err(invalid(format!("the character {c:?} is not allowed in a Swiss QR Code (4.1.1)")));
        }
        Ok(text)
    }
}

impl SwissParty {
    /// The address as it is printed, with the country if it is another one.
    #[must_use]
    pub fn printed_address(&self) -> Vec<String> {
        let street = format!("{} {}", self.street, self.building).trim().to_owned();
        let country = if self.country == "CH" { String::new() } else { format!("{}-", self.country) };
        let town = format!("{country}{} {}", self.postal_code, self.town);
        if street.is_empty() { vec![town] } else { vec![street, town] }
    }

    fn lines(&self, who: &str) -> Result<String> {
        let fields = [
            ("the name", &self.name, 70, true),
            ("the street", &self.street, 70, false),
            ("the building", &self.building, 16, false),
            ("the postal code", &self.postal_code, 16, true),
            ("the town", &self.town, 35, true),
        ];
        for (what, value, longest, is_needed) in fields {
            let what = format!("{what} of {who}");
            check_length(&what, value, longest)?;
            if is_needed && value.trim().is_empty() {
                return Err(invalid(format!("{what} is missing (4.3.1)")));
            }
        }
        if self.country.len() != 2 || !self.country.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(invalid(format!("the country of {who} needs two capital letters")));
        }
        Ok(["S", &self.name, &self.street, &self.building, &self.postal_code, &self.town, &self.country].join("\n"))
    }
}

/// Groups of characters with spaces, after a first one of another size.
fn groups(text: &str, size: usize, first: usize) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (i + size - first).is_multiple_of(size) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

impl Barcode {
    /// The QR code for a SEPA credit transfer (GiroCode).
    pub fn credit_transfer(transfer: &CreditTransfer) -> Result<Self> {
        // 331 bytes need version 13, the largest one (2.1).
        bytes_with_text(transfer.payload()?, &QrOptions::default())
    }

    /// The QR code of a Swiss QR-bill. It is printed with 46 mm, and with a
    /// Swiss cross of 7 mm in the middle; `PageBuilder::draw_swiss_payment`
    /// in `telchar-document` draws the whole payment part.
    pub fn swiss_payment(payment: &SwissPayment) -> Result<Self> {
        let code = bytes_with_text(payment.payload()?, &QrOptions::default())?;
        if code.width() > 117 {
            return Err(invalid("a Swiss QR Code cannot have more than 997 bytes (6.2)"));
        }
        Ok(code)
    }
}
