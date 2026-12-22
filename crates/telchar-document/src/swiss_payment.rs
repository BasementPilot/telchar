//! The payment part and the receipt of a Swiss QR-bill (Swiss Implementation
//! Guidelines for the QR-bill, version 2.3, chapter 3, and its Style Guide,
//! version 1.1).

use crate::attributes::{Attributes, Layout};
use crate::builder::{DocumentBuilder, PageBuilder};
use crate::content::{ContentBuilder, FillRule, LineCap};
use crate::geometry::{Matrix, Rect, mm};
use crate::marked::Artifact;
use crate::standard::StandardType;
use crate::structure::{Element, ElementId};
use crate::text::FontId;
use telchar_barcodes::{Barcode, SwissParty, SwissPayment};
use telchar_syntax::{Error, ErrorKind, Result};

/// The language of the headings (Annex C).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SwissLanguage {
    /// German.
    #[default]
    German,
    /// French.
    French,
    /// Italian.
    Italian,
    /// English.
    English,
}

/// How the payment part is separated from the bill, and the receipt from the
/// payment part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SwissSeparation {
    /// Lines with scissors, for files that people print themselves (3.7).
    #[default]
    Scissors,
    /// Lines, and a text above them, for the same purpose.
    Text,
    /// Nothing, for paper with perforations, which bills on paper need (3.2).
    Perforated,
}

/// How [`PageBuilder::draw_swiss_payment`] draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwissPaymentPart {
    /// The font of the texts. Only Arial, Frutiger, Helvetica and Liberation
    /// Sans are permitted (3.4).
    pub font: FontId,
    /// The bold font of the same family.
    pub bold: FontId,
    /// The language of the headings.
    pub language: SwissLanguage,
    /// The lines for cutting.
    pub separation: SwissSeparation,
    /// Where the lower left corner is, in points. The part is 210 mm wide and
    /// 105 mm high, and belongs at the lower edge of an A4 page.
    pub origin: (f64, f64),
    /// In tagged documents the structure element for the content.
    pub parent: Option<ElementId>,
}

impl SwissPaymentPart {
    /// At the lower left corner of the page, in German, with scissors.
    #[must_use]
    pub fn new(font: FontId, bold: FontId) -> Self {
        Self {
            font,
            bold,
            language: SwissLanguage::default(),
            separation: SwissSeparation::default(),
            origin: (0.0, 0.0),
            parent: None,
        }
    }
}

/// Texts in the order of [`SwissLanguage`].
struct Words {
    title: &'static str,
    receipt: &'static str,
    account: &'static str,
    reference: &'static str,
    additional: &'static str,
    payable: &'static str,
    payable_empty: &'static str,
    currency: &'static str,
    amount: &'static str,
    acceptance: &'static str,
    separate: &'static str,
}

const WORDS: [Words; 4] = [
    Words {
        title: "Zahlteil",
        receipt: "Empfangsschein",
        account: "Konto / Zahlbar an",
        reference: "Referenz",
        additional: "Zusätzliche Informationen",
        payable: "Zahlbar durch",
        payable_empty: "Zahlbar durch (Name/Adresse)",
        currency: "Währung",
        amount: "Betrag",
        acceptance: "Annahmestelle",
        separate: "Vor der Einzahlung abzutrennen",
    },
    Words {
        title: "Section paiement",
        receipt: "Récépissé",
        account: "Compte / Payable à",
        reference: "Référence",
        additional: "Informations supplémentaires",
        payable: "Payable par",
        payable_empty: "Payable par (nom/adresse)",
        currency: "Monnaie",
        amount: "Montant",
        acceptance: "Point de dépôt",
        separate: "A détacher avant le versement",
    },
    Words {
        title: "Sezione pagamento",
        receipt: "Ricevuta",
        account: "Conto / Pagabile a",
        reference: "Riferimento",
        additional: "Informazioni supplementari",
        payable: "Pagabile da",
        payable_empty: "Pagabile da (nome/indirizzo)",
        currency: "Valuta",
        amount: "Importo",
        acceptance: "Punto di accettazione",
        separate: "Da staccare prima del versamento",
    },
    Words {
        title: "Payment part",
        receipt: "Receipt",
        account: "Account / Payable to",
        reference: "Reference",
        additional: "Additional information",
        payable: "Payable by",
        payable_empty: "Payable by (name/address)",
        currency: "Currency",
        amount: "Amount",
        acceptance: "Acceptance point",
        separate: "Separate before paying in",
    },
];

/// Millimetres from the left and upper edge of the whole part.
const RECEIPT_WIDTH: f64 = 62.0;
const HEIGHT: f64 = 105.0;
const CODE: (f64, f64, f64) = (67.0, 17.0, 46.0);
const AMOUNT_TOP: f64 = 68.0;

/// A heading with what is below it.
struct Block {
    heading: &'static str,
    lines: Vec<String>,
    /// The size of a field for writing, in millimetres.
    field: Option<(f64, f64)>,
}

/// A column of blocks.
struct Column {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl PageBuilder {
    /// Draws the payment part and the receipt of a Swiss QR-bill: 210 mm wide
    /// and 105 mm high. Long texts get smaller; it is an error if they do not
    /// fit even then.
    ///
    /// ```
    /// use telchar_barcodes::{SwissParty, SwissPayment};
    /// use telchar_document::{DocumentBuilder, PageBuilder, Rect, SwissPaymentPart};
    ///
    /// # fn main() -> telchar_syntax::Result<()> {
    /// # let regular = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
    /// # let bold = regular;
    /// let mut doc = DocumentBuilder::new();
    /// // Use Liberation Sans or Arial: others are not permitted.
    /// let (font, bold) = (doc.add_font(regular)?, doc.add_font(bold)?);
    /// let creditor = SwissParty {
    ///     name: "Muster Stiftung".into(),
    ///     postal_code: "3001".into(),
    ///     town: "Bern".into(),
    ///     country: "CH".into(),
    ///     ..SwissParty::default()
    /// };
    /// let payment = SwissPayment { iban: "CH52 0483 5012 3456 7100 0".into(), creditor, ..SwissPayment::default() };
    /// let mut page = PageBuilder::new(Rect::a4());
    /// page.draw_swiss_payment(&mut doc, &payment, &SwissPaymentPart::new(font, bold))?;
    /// doc.add_page(page)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn draw_swiss_payment(
        &mut self,
        doc: &mut DocumentBuilder,
        payment: &SwissPayment,
        part: &SwissPaymentPart,
    ) -> Result<()> {
        let code = Barcode::swiss_payment(payment)?;
        let words = &WORDS[part.language as usize];
        let mut drawing = Drawing { page: self, doc, part };
        let payment_left = RECEIPT_WIDTH + 5.0;
        for (title, left) in [(words.receipt, 5.0), (words.title, payment_left)] {
            drawing.block(&[(title, part.bold, 11.0, left, 5.0 + 3.2)])?;
        }
        let column = Column { left: 5.0, top: 12.0, width: 52.0, height: 56.0 };
        drawing.column(&column, &blocks(payment, words, true), &[8.0, 7.0, 6.0], |size| (6.0, size + 1.0))?;
        let column = Column { left: 118.0, top: 5.0, width: 87.0, height: 85.0 };
        let blocks = blocks(payment, words, false);
        drawing.column(&column, &blocks, &[10.0, 9.0, 8.0], |size| (size - 2.0, size + 1.0))?;

        let amount = payment.printed_amount();
        for (left, gap, sizes, field) in [
            (5.0, 12.0, (6.0, 8.0, 9.0), (27.0, AMOUNT_TOP, 30.0, 10.0)),
            (payment_left, 15.0, (8.0, 10.0, 13.0), (78.0, AMOUNT_TOP + 4.5, 40.0, 15.0)),
        ] {
            let (small, large, spacing) = sizes;
            let first = AMOUNT_TOP + small * 0.8 / mm(1.0);
            let second = first + spacing / mm(1.0);
            drawing.block(&[
                (words.currency, part.bold, small, left, first),
                (payment.currency.code(), part.font, large, left, second),
            ])?;
            let mut lines = vec![(words.amount, part.bold, small, left + gap, first)];
            match &amount {
                Some(amount) => lines.push((amount, part.font, large, left + gap, second)),
                None => drawing.field(field),
            }
            drawing.block(&lines)?;
        }
        let width = drawing.doc.shape(part.bold, words.acceptance)?.width(6.0) / mm(1.0);
        drawing.block(&[(words.acceptance, part.bold, 6.0, 57.0 - width, 82.0 + 1.7)])?;
        for (i, text) in payment.alternatives.iter().enumerate() {
            drawing.alternative(text, 90.0 + 2.5 + i as f64 * 8.0 / mm(1.0))?;
        }
        drawing.code(&code)?;
        drawing.separation(words.separate)
    }
}

fn blocks(payment: &SwissPayment, words: &Words, is_receipt: bool) -> Vec<Block> {
    let party = |party: &SwissParty| [vec![party.name.clone()], party.printed_address()].concat();
    let block = |heading, lines| Block { heading, lines, field: None };
    let account = [vec![payment.printed_iban()], party(&payment.creditor)].concat();
    let mut blocks = vec![block(words.account, account)];
    if let Some(reference) = payment.printed_reference() {
        blocks.push(block(words.reference, vec![reference]));
    }
    let additional = [&payment.message, &payment.billing_information];
    let additional: Vec<String> = additional.into_iter().filter(|text| !text.is_empty()).cloned().collect();
    if !is_receipt && !additional.is_empty() {
        blocks.push(block(words.additional, additional));
    }
    blocks.push(match &payment.debtor {
        Some(debtor) => block(words.payable, party(debtor)),
        None => {
            let field = Some(if is_receipt { (52.0, 20.0) } else { (65.0, 25.0) });
            Block { heading: words.payable_empty, lines: Vec::new(), field }
        }
    });
    blocks
}

/// The width of a text with the size 1.
fn unit_width(doc: &mut DocumentBuilder, font: FontId, text: &str) -> Result<f64> {
    Ok(if text.is_empty() { 0.0 } else { doc.shape(font, text)?.width(1.0) })
}

struct Drawing<'a> {
    page: &'a mut PageBuilder,
    doc: &'a mut DocumentBuilder,
    part: &'a SwissPaymentPart,
}

/// A line of text: font, size, and where it starts, in millimetres.
type Line<'t> = (&'t str, FontId, f64, f64, f64);

impl Drawing<'_> {
    fn x(&self, x: f64) -> f64 {
        self.part.origin.0 + mm(x)
    }

    /// From the upper edge.
    fn y(&self, y: f64) -> f64 {
        self.part.origin.1 + mm(HEIGHT - y)
    }

    /// Content that belongs together.
    fn block(&mut self, lines: &[Line<'_>]) -> Result<()> {
        if let Some(parent) = self.part.parent {
            let element = self.doc.add_element(Some(parent), StandardType::P)?;
            self.page.begin_tag(self.doc, element)?;
        }
        self.page.content().save().fill_gray(0.0);
        for &(text, font, size, x, y) in lines {
            let (x, y) = (self.x(x), self.y(y));
            self.page.draw_text(self.doc, font, size, x, y, text)?;
        }
        self.page.content().restore();
        if self.part.parent.is_some() {
            self.page.end_tag();
        }
        Ok(())
    }

    /// Lines that are no content.
    fn artifact(&mut self, draw: impl FnOnce(&mut ContentBuilder)) {
        if self.part.parent.is_some() {
            self.page.with_artifact(&Artifact::default(), |page| draw(page.content()));
        } else {
            draw(self.page.content());
        }
    }

    /// Corner marks around an area for writing: left, top, width and height.
    fn field(&mut self, (left, top, width, height): (f64, f64, f64, f64)) {
        let (left, right) = (self.x(left), self.x(left + width));
        let (top, bottom) = (self.y(top), self.y(top + height));
        let long = mm(3.0);
        self.artifact(|content| {
            content.save().stroke_gray(0.0).line_width(0.75);
            for (x, y, dx, dy) in [
                (left, top, long, -long),
                (right, top, -long, -long),
                (right, bottom, -long, long),
                (left, bottom, long, long),
            ] {
                content.move_to(x + dx, y).line_to(x, y).line_to(x, y + dy).stroke();
            }
            content.restore();
        });
    }

    /// Parts of a text that are not wider than `width`.
    fn wrap(&mut self, text: &str, size: f64, width: f64) -> Result<Vec<String>> {
        let font = self.part.font;
        let mut fits = |text: &str| Ok::<_, Error>(unit_width(self.doc, font, text)? * size <= width);
        let mut lines = vec![String::new()];
        for word in text.split(' ').filter(|word| !word.is_empty()) {
            let line = lines.last_mut().map(std::mem::take).unwrap_or_default();
            let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if fits(&longer)? {
                lines.pop();
                lines.push(longer);
                continue;
            }
            lines.pop();
            if !line.is_empty() {
                lines.push(line);
            }
            // Words that are too long are divided anywhere.
            let mut rest = String::new();
            for c in word.chars() {
                rest.push(c);
                if !fits(&rest)? {
                    rest.pop();
                    lines.push(std::mem::replace(&mut rest, c.to_string()));
                }
            }
            lines.push(rest);
        }
        Ok(lines)
    }

    /// Draws blocks with the first size with which they fit. `others` has the
    /// size of headings and the distance of lines.
    fn column(
        &mut self,
        column: &Column,
        blocks: &[Block],
        sizes: &[f64],
        others: impl Fn(f64) -> (f64, f64),
    ) -> Result<()> {
        for &size in sizes {
            let (heading, spacing) = others(size);
            let spacing = spacing / mm(1.0);
            let mut y = column.top;
            let mut places = Vec::new();
            for block in blocks {
                let mut lines = Vec::new();
                for line in &block.lines {
                    lines.extend(self.wrap(line, size, mm(column.width))?);
                }
                let top = y;
                y += spacing * (lines.len() + 1) as f64 + block.field.map_or(0.0, |field| field.1 + 1.6);
                places.push((block, top, lines));
                y += spacing;
            }
            if y - spacing > column.top + column.height {
                continue;
            }
            for (block, top, lines) in places {
                let first = top + heading * 0.8 / mm(1.0);
                let mut shown = vec![(block.heading, self.part.bold, heading, column.left, first)];
                for (i, line) in lines.iter().enumerate() {
                    shown.push((line, self.part.font, size, column.left, first + spacing * (i + 1) as f64));
                }
                self.block(&shown)?;
                if let Some((width, height)) = block.field {
                    self.field((column.left, first + 1.6, width, height));
                }
            }
            return Ok(());
        }
        Err(Error::new(ErrorKind::LimitExceeded, "the texts are too long for the payment part of a Swiss QR-bill"))
    }

    /// A line for another way to pay, whose name is bold (3.5.5).
    fn alternative(&mut self, text: &str, y: f64) -> Result<()> {
        const SIZE: f64 = 7.0;
        let end = text.find(|c: char| !c.is_alphanumeric() && c != ' ').unwrap_or(text.len());
        let (name, rest) = text.split_at(end);
        let whole = mm(138.0);
        let (bold, regular) = (self.part.bold, self.part.font);
        let shortened = |doc: &mut DocumentBuilder, font: FontId, text: &str, space: f64| -> Result<String> {
            let (mut shown, mut kept) = (text.to_owned(), text);
            while !shown.is_empty() && unit_width(doc, font, &shown)? * SIZE > space {
                let Some((last, _)) = kept.char_indices().last() else { return Ok(String::new()) };
                kept = &kept[..last];
                shown = format!("{kept}...");
            }
            Ok(shown)
        };
        let shown_name = shortened(self.doc, bold, name, whole)?;
        let name_width = unit_width(self.doc, bold, &shown_name)? * SIZE;
        // Nothing follows a name that is too long itself.
        let shown =
            if shown_name == name { shortened(self.doc, regular, rest, whole - name_width)? } else { String::new() };
        let left = RECEIPT_WIDTH + 5.0;
        let mut lines =
            vec![(&*shown_name, bold, SIZE, left, y), (&*shown, regular, SIZE, left + name_width / mm(1.0), y)];
        lines.retain(|line| !line.0.is_empty());
        self.block(&lines)
    }

    /// The code with the Swiss cross in the middle (6.4).
    fn code(&mut self, code: &Barcode) -> Result<()> {
        let (left, top, side) = CODE;
        let (x, y, side) = (self.x(left), self.y(top + side), mm(side));
        if let Some(parent) = self.part.parent {
            let layout = Layout { bbox: Some(Rect::new(x, y, x + side, y + side)), ..Layout::default() };
            let figure = Element::new(StandardType::Figure)
                .with_alt("Swiss QR Code")
                .with_attributes(Attributes::Layout(Box::new(layout)));
            let figure = self.doc.add_element(Some(parent), figure)?;
            self.page.begin_tag(self.doc, figure)?;
        }
        let content = self.page.content();
        content.save().fill_gray(0.0).draw_barcode(code, x, y, side, side);
        let (cx, cy) = (x + side / 2.0, y + side / 2.0);
        // Widths and heights in millimetres.
        for (gray, width, height) in [(1.0, 7.0, 7.0), (0.0, 6.0, 6.0), (1.0, 1.1667, 3.8889), (1.0, 3.8889, 1.1667)] {
            let (width, height) = (mm(width), mm(height));
            content.fill_gray(gray).rect(cx - width / 2.0, cy - height / 2.0, width, height).fill(FillRule::NonZero);
        }
        content.restore();
        if self.part.parent.is_some() {
            self.page.end_tag();
        }
        Ok(())
    }

    fn separation(&mut self, text: &str) -> Result<()> {
        let separation = self.part.separation;
        if separation == SwissSeparation::Perforated {
            return Ok(());
        }
        let (left, right, between) = (self.x(0.0), self.x(210.0), self.x(RECEIPT_WIDTH));
        let (top, bottom) = (self.y(0.0), self.y(HEIGHT));
        self.artifact(|content| {
            content.save().stroke_gray(0.0).line_width(0.5);
            content.move_to(left, top).line_to(right, top).move_to(between, top).line_to(between, bottom).stroke();
            if separation == SwissSeparation::Scissors {
                scissors(content, Matrix::translate(left + mm(8.0), top));
                // Cutting downwards.
                let down = Matrix { a: 0.0, b: -1.0, c: 1.0, d: 0.0, e: between, f: top - mm(8.0) };
                scissors(content, down);
            }
            content.restore();
        });
        if separation == SwissSeparation::Text {
            let width = unit_width(self.doc, self.part.font, text)? * 7.0 / mm(1.0);
            self.block(&[(text, self.part.font, 7.0, 105.0 - width / 2.0, -1.2)])?;
        }
        Ok(())
    }
}

/// Scissors that open to the right, with the line in the middle.
fn scissors(content: &mut ContentBuilder, place: Matrix) {
    content.save().transform(place).line_width(0.8).line_cap(LineCap::Round);
    for side in [1.0, -1.0] {
        content.ellipse(-4.0, side * 2.2, 2.0, 1.4).stroke();
        content.move_to(-2.4, side * 1.4).line_to(6.0, side * -2.0).stroke();
    }
    content.restore();
}
