//! An electronic invoice (ZUGFeRD, Factur-X) with the profile EN 16931: a
//! PDF/A-3 file that shows the invoice, and the same invoice as XML in it.
//! Both are made from the same data, so that they cannot contradict each
//! other. All parties are invented.
//!
//! Telchar attaches the XML and writes the metadata; making the XML and
//! calculating the amounts is the work of the application.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt::Write;
use telchar::document::{
    Document, DocumentBuilder, FillRule, FontId, Invoice, InvoiceProfile, Metadata, OutputIntent, PageBuilder,
    PdfaLevel, Rect,
};
use telchar::syntax::PdfDate;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const NUMBER: &str = "2026-0042";

/// Name, quantity, unit as text and as code (UN/ECE Recommendation 20),
/// price in cents, and VAT in percent.
type Item = (&'static str, i64, &'static str, &'static str, i64, i64);

const ITEMS: [Item; 3] = [
    ("Brochure, 16 pages, printed", 250, "pieces", "H87", 140, 7),
    ("Design of the brochure", 6, "hours", "HUR", 8500, 19),
    ("Colour proof on paper", 2, "pieces", "H87", 2450, 19),
];

struct Party {
    name: &'static str,
    street: &'static str,
    postcode: &'static str,
    city: &'static str,
}

const SELLER: Party = Party { name: "Musterdruck GmbH", street: "Beispielweg 3", postcode: "04109", city: "Leipzig" };
const BUYER: Party =
    Party { name: "Verein für Beispiele e. V.", street: "Musterplatz 12", postcode: "80331", city: "München" };
const VAT_ID: &str = "DE123456789";
const IBAN: &str = "DE02120300000000202051";

/// Cents as an amount with two digits after `separator`.
fn money(cents: i64, separator: char) -> String {
    format!("{}{separator}{:02}", cents / 100, cents % 100)
}

struct Totals {
    net: i64,
    /// Percent, net amount and tax.
    taxes: Vec<(i64, i64, i64)>,
}

impl Totals {
    fn new() -> Self {
        let mut taxes: Vec<(i64, i64, i64)> = Vec::new();
        for (_, quantity, _, _, price, percent) in ITEMS {
            match taxes.iter_mut().find(|t| t.0 == percent) {
                Some(tax) => tax.1 += quantity * price,
                None => taxes.push((percent, quantity * price, 0)),
            }
        }
        for tax in &mut taxes {
            // Half a cent is rounded up.
            tax.2 = (tax.1 * tax.0 + 50) / 100;
        }
        Self { net: taxes.iter().map(|t| t.1).sum(), taxes }
    }

    fn tax(&self) -> i64 {
        self.taxes.iter().map(|t| t.2).sum()
    }
}

fn party(p: &Party, registration: &str) -> String {
    let Party { name, street, postcode, city } = p;
    format!(
        "<ram:Name>{name}</ram:Name><ram:PostalTradeAddress><ram:PostcodeCode>{postcode}</ram:PostcodeCode>\
         <ram:LineOne>{street}</ram:LineOne><ram:CityName>{city}</ram:CityName><ram:CountryID>DE</ram:CountryID>\
         </ram:PostalTradeAddress>{registration}"
    )
}

/// The invoice in the syntax UN/CEFACT Cross Industry Invoice.
fn xml(totals: &Totals) -> String {
    let date = |date: &str| format!("<udt:DateTimeString format=\"102\">{date}</udt:DateTimeString>");
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rsm:CrossIndustryInvoice \
         xmlns:rsm=\"urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100\" \
         xmlns:ram=\"urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100\" \
         xmlns:udt=\"urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100\">\n\
         <rsm:ExchangedDocumentContext><ram:GuidelineSpecifiedDocumentContextParameter>\
         <ram:ID>urn:cen.eu:en16931:2017</ram:ID>\
         </ram:GuidelineSpecifiedDocumentContextParameter></rsm:ExchangedDocumentContext>\n",
    );
    let issued = date("20261217");
    write!(
        x,
        "<rsm:ExchangedDocument><ram:ID>{NUMBER}</ram:ID><ram:TypeCode>380</ram:TypeCode>\
         <ram:IssueDateTime>{issued}</ram:IssueDateTime></rsm:ExchangedDocument>\n<rsm:SupplyChainTradeTransaction>\n"
    )
    .unwrap();
    for (index, (name, quantity, _, unit, price, percent)) in ITEMS.into_iter().enumerate() {
        writeln!(
            x,
            "<ram:IncludedSupplyChainTradeLineItem><ram:AssociatedDocumentLineDocument><ram:LineID>{}</ram:LineID>\
             </ram:AssociatedDocumentLineDocument><ram:SpecifiedTradeProduct><ram:Name>{name}</ram:Name>\
             </ram:SpecifiedTradeProduct><ram:SpecifiedLineTradeAgreement><ram:NetPriceProductTradePrice>\
             <ram:ChargeAmount>{}</ram:ChargeAmount></ram:NetPriceProductTradePrice></ram:SpecifiedLineTradeAgreement>\
             <ram:SpecifiedLineTradeDelivery><ram:BilledQuantity unitCode=\"{unit}\">{quantity}</ram:BilledQuantity>\
             </ram:SpecifiedLineTradeDelivery><ram:SpecifiedLineTradeSettlement><ram:ApplicableTradeTax>\
             <ram:TypeCode>VAT</ram:TypeCode><ram:CategoryCode>S</ram:CategoryCode>\
             <ram:RateApplicablePercent>{percent}</ram:RateApplicablePercent></ram:ApplicableTradeTax>\
             <ram:SpecifiedTradeSettlementLineMonetarySummation><ram:LineTotalAmount>{}</ram:LineTotalAmount>\
             </ram:SpecifiedTradeSettlementLineMonetarySummation></ram:SpecifiedLineTradeSettlement>\
             </ram:IncludedSupplyChainTradeLineItem>",
            index + 1,
            money(price, '.'),
            money(quantity * price, '.'),
        )
        .unwrap();
    }
    let registration = format!(
        "<ram:SpecifiedTaxRegistration><ram:ID schemeID=\"VA\">{VAT_ID}</ram:ID></ram:SpecifiedTaxRegistration>"
    );
    write!(
        x,
        "<ram:ApplicableHeaderTradeAgreement><ram:SellerTradeParty>{}</ram:SellerTradeParty>\
         <ram:BuyerTradeParty>{}</ram:BuyerTradeParty></ram:ApplicableHeaderTradeAgreement>\n\
         <ram:ApplicableHeaderTradeDelivery><ram:ActualDeliverySupplyChainEvent><ram:OccurrenceDateTime>{}\
         </ram:OccurrenceDateTime></ram:ActualDeliverySupplyChainEvent></ram:ApplicableHeaderTradeDelivery>\n\
         <ram:ApplicableHeaderTradeSettlement><ram:InvoiceCurrencyCode>EUR</ram:InvoiceCurrencyCode>\
         <ram:SpecifiedTradeSettlementPaymentMeans><ram:TypeCode>58</ram:TypeCode>\
         <ram:PayeePartyCreditorFinancialAccount><ram:IBANID>{IBAN}</ram:IBANID>\
         </ram:PayeePartyCreditorFinancialAccount></ram:SpecifiedTradeSettlementPaymentMeans>\n",
        party(&SELLER, &registration),
        party(&BUYER, ""),
        date("20261215"),
    )
    .unwrap();
    for (percent, net, tax) in &totals.taxes {
        writeln!(
            x,
            "<ram:ApplicableTradeTax><ram:CalculatedAmount>{}</ram:CalculatedAmount><ram:TypeCode>VAT</ram:TypeCode>\
             <ram:BasisAmount>{}</ram:BasisAmount><ram:CategoryCode>S</ram:CategoryCode>\
             <ram:RateApplicablePercent>{percent}</ram:RateApplicablePercent></ram:ApplicableTradeTax>",
            money(*tax, '.'),
            money(*net, '.'),
        )
        .unwrap();
    }
    let (net, tax) = (totals.net, totals.tax());
    write!(
        x,
        "<ram:SpecifiedTradePaymentTerms><ram:DueDateDateTime>{}</ram:DueDateDateTime></ram:SpecifiedTradePaymentTerms>\n\
         <ram:SpecifiedTradeSettlementHeaderMonetarySummation><ram:LineTotalAmount>{net}</ram:LineTotalAmount>\
         <ram:TaxBasisTotalAmount>{net}</ram:TaxBasisTotalAmount>\
         <ram:TaxTotalAmount currencyID=\"EUR\">{}</ram:TaxTotalAmount><ram:GrandTotalAmount>{total}</ram:GrandTotalAmount>\
         <ram:DuePayableAmount>{total}</ram:DuePayableAmount></ram:SpecifiedTradeSettlementHeaderMonetarySummation>\n\
         </ram:ApplicableHeaderTradeSettlement>\n</rsm:SupplyChainTradeTransaction>\n</rsm:CrossIndustryInvoice>\n",
        date("20270116"),
        money(tax, '.'),
        net = money(net, '.'),
        total = money(net + tax, '.'),
    )
    .unwrap();
    x
}

/// Draws texts, at the left or at the right end of a line.
struct Writer<'b> {
    doc: &'b mut DocumentBuilder,
    page: &'b mut PageBuilder,
    font: FontId,
}

impl Writer<'_> {
    fn left(&mut self, size: f64, x: f64, y: f64, text: &str) -> telchar::Result<()> {
        self.page.draw_text(self.doc, self.font, size, x, y, text).map(|_| ())
    }

    fn right(&mut self, size: f64, x: f64, y: f64, text: &str) -> telchar::Result<()> {
        let width = self.doc.measure(self.font, text, size)?;
        self.left(size, x - width, y, text)
    }

    fn line(&mut self, y: f64) {
        self.page.content().fill_gray(0.6).rect(60.0, y, 475.0, 0.6).fill(FillRule::NonZero).fill_gray(0.0);
    }
}

fn main() -> telchar::Result<()> {
    let date = PdfDate::utc(2026, 12, 17, 12, 0, 0)?;
    let metadata = Metadata {
        title: Some(format!("Invoice {NUMBER}")),
        authors: vec![SELLER.name.into()],
        language: Some("en-GB".into()),
        created: Some(date),
        modified: Some(date),
        ..Metadata::default()
    };
    let totals = Totals::new();
    let mut doc = DocumentBuilder::pdf_a(PdfaLevel::A3u, &metadata, Some(&OutputIntent::srgb()?))?;
    doc.set_invoice(&Invoice::new(xml(&totals), date)?)?;

    let font = doc.add_font(std::fs::read(format!("{ROOT}/tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let mut page = PageBuilder::new(Rect::a4());
    let mut out = Writer { doc: &mut doc, page: &mut page, font };
    let Party { name, street, postcode, city } = SELLER;
    out.left(8.0, 60.0, 735.0, &format!("{name}, {street}, {postcode} {city}"))?;
    for (text, y) in
        [BUYER.name, BUYER.street, &format!("{} {}", BUYER.postcode, BUYER.city)].iter().zip([715, 700, 685])
    {
        out.left(11.0, 60.0, f64::from(y), text)?;
    }
    out.left(22.0, 60.0, 620.0, &format!("Invoice {NUMBER}"))?;
    out.left(10.0, 60.0, 598.0, "Date: 17 December 2026. Delivered on 15 December 2026.")?;

    let columns = ["Price", "VAT", "Amount"].into_iter().zip([400.0, 450.0, 535.0]);
    out.left(9.0, 60.0, 560.0, "Item")?;
    out.right(9.0, 330.0, 560.0, "Quantity")?;
    for (title, x) in columns {
        out.right(9.0, x, 560.0, title)?;
    }
    out.line(553.0);
    let mut y = 535.0;
    for (name, quantity, unit, _, price, percent) in ITEMS {
        out.left(10.0, 60.0, y, name)?;
        out.right(10.0, 330.0, y, &format!("{quantity} {unit}"))?;
        out.right(10.0, 400.0, y, &money(price, '.'))?;
        out.right(10.0, 450.0, y, &format!("{percent} %"))?;
        out.right(10.0, 535.0, y, &money(quantity * price, '.'))?;
        y -= 18.0;
    }
    out.line(y + 8.0);
    y -= 10.0;
    let mut sums = vec![("Net amount".to_owned(), totals.net)];
    sums.extend(totals.taxes.iter().map(|(p, net, tax)| (format!("{p} % VAT on {}", money(*net, '.')), *tax)));
    for (label, cents) in sums {
        out.right(10.0, 450.0, y, &label)?;
        out.right(10.0, 535.0, y, &money(cents, '.'))?;
        y -= 16.0;
    }
    y -= 4.0;
    out.right(12.0, 450.0, y, "To be paid in EUR")?;
    out.right(12.0, 535.0, y, &money(totals.net + totals.tax(), '.'))?;
    out.left(10.0, 60.0, y - 50.0, &format!("Please pay until 16 January 2027 to {IBAN}."))?;
    out.line(80.0);
    out.left(8.0, 60.0, 66.0, &format!("{name}, {street}, {postcode} {city}, Germany. VAT identifier {VAT_ID}"))?;
    doc.add_page(page)?;

    let bytes = doc.finish()?;
    let read = Document::open(&bytes)?;
    let found = read.invoice()?.expect("the invoice was just written");
    assert_eq!((found.profile, found.xml), (Some(InvoiceProfile::En16931), xml(&totals).into_bytes()));
    assert!(read.check().is_empty());
    let path = std::path::Path::new(ROOT).join("examples/output/invoice.pdf");
    std::fs::write(&path, &bytes)?;
    println!("wrote {} ({} bytes)", path.display(), bytes.len());
    Ok(())
}
