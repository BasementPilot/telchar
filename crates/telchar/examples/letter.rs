//! A letter with an invoice over several pages, as an application would make
//! it: `examples/output/letter.pdf`. The file is in German and follows
//! PDF/A-4 and PDF/UA-2. All parties are invented.
//!
//! Breaking lines and pages is the work of the application (or of a layout
//! library on top of Telchar). This program shows what it takes: justified
//! paragraphs with hyphenation, and a table that continues on further pages
//! with its header, a subtotal carried over and "page x of y".
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::cast_precision_loss)]

use telchar::document::{
    Artifact, ArtifactSubtype, Attributes, Document, DocumentBuilder, Element, ElementId, FillRule, FontId,
    FormBuilder, Link, Metadata, OutlineItem, OutputIntent, PageBuilder, PdfaLevel, Rect, Scope, StandardType as T,
    TableAttributes, Target, mm,
};
use telchar::syntax::{ObjectId, PdfDate};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const SENDER: &str = "Musterdruck GmbH · Beispielweg 3 · 04109 Leipzig";
const NUMBER: &str = "2026-0107";
/// Places where a word may be broken are marked with `|`.
const LETTER: [&str; 4] = [
    "vielen Dank für Ihren Auf|trag und das Ver|trauen, das Sie un|se|rer Dru|cke|rei seit vie|len Jah|ren \
     ent|ge|gen|brin|gen. Alle Druck|sa|chen für Ihre Jah|res|ta|gung sind fer|tig|ge|stellt und wur|den am \
     15.\u{A0}De|zem|ber 2026 voll|stän|dig an Ihre Ge|schäfts|stel|le in Mün|chen aus|ge|lie|fert.",
    "Wie be|spro|chen haben wir die Ein|la|dungs|kar|ten auf Re|cyc|ling|pa|pier ge|druckt und die \
     Teil|neh|mer|un|ter|la|gen nach Ar|beits|grup|pen sor|tiert. Die Rech|nung mit al|len Ein|zel|po|si|tio|nen \
     fin|den Sie auf den fol|gen|den Sei|ten. Soll|te et|was nicht Ih|ren Er|war|tun|gen ent|spre|chen, \
     ge|nügt eine kur|ze Nach|richt in|ner|halb von vier|zehn Ta|gen.",
    "Die Druck|da|ten be|wah|ren wir zwei Jah|re lang auf, so|dass Nach|be|stel|lun|gen je|der|zeit mög|lich sind: \
     ohne Ein|rich|tungs|kos|ten und zum glei|chen Preis. Für die Ta|gung im nächs|ten Jahr ma|chen wir Ihnen \
     gern recht|zei|tig ein An|ge|bot.",
    "Wir wün|schen Ihnen er|hol|sa|me Fei|er|ta|ge und freu|en uns auf die wei|te|re Zu|sam|men|ar|beit.",
];
const THINGS: [(&str, i64, i64); 12] = [
    ("Einladungskarte DIN lang, Recyclingpapier", 250, 34),
    ("Teilnehmerunterlagen, 48 Seiten, geheftet", 120, 415),
    ("Namensschild mit Öse", 260, 62),
    ("Plakat DIN A2, einseitig", 40, 380),
    ("Wegweiser DIN A3, wetterfest", 24, 725),
    ("Programmheft, 16 Seiten", 300, 118),
    ("Tischkarte, gefalzt", 180, 29),
    ("Schreibblock DIN A5 mit Aufdruck", 250, 149),
    ("Aufkleber, rund, 60 mm", 500, 11),
    ("Urkunde auf Büttenpapier", 35, 290),
    ("Rückantwortkarte", 250, 21),
    ("Lieferung und Verpackung", 1, 4900),
];

const LEFT: f64 = 70.9; // 25 mm
const RIGHT: f64 = 538.6; // 20 mm from the edge
const BLUE: [f64; 3] = [0.1, 0.27, 0.5];

/// Cents as German money: 1.234,56 €.
fn money(cents: i64) -> String {
    let euros = (cents / 100).to_string();
    let mut out = String::new();
    for (i, digit) in euros.chars().enumerate() {
        if i > 0 && (euros.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(digit);
    }
    format!("{out},{:02} €", cents % 100)
}

/// The items of the invoice: name, quantity and price.
fn items() -> Vec<(String, i64, i64)> {
    let day = |day: usize| format!("Tag {}", day + 1);
    (0..6)
        .flat_map(|d| THINGS.iter().map(move |(name, n, price)| (format!("{name} ({})", day(d)), *n, *price)))
        .collect()
}

/// Breaks a paragraph into lines. A line that ends within a word ends with
/// the soft hyphen, which tells readers that the word continues.
fn break_lines(
    doc: &DocumentBuilder,
    font: FontId,
    size: f64,
    width: f64,
    text: &str,
) -> telchar::Result<Vec<String>> {
    let (mut lines, mut line) = (Vec::new(), String::new());
    for word in text.split(' ') {
        let parts: Vec<&str> = word.split('|').collect();
        let mut begin = 0;
        while begin < parts.len() {
            let space = if line.is_empty() || begin > 0 { "" } else { " " };
            // The longest part of the word that fits.
            let mut found = None;
            for end in (begin + 1..=parts.len()).rev() {
                let hyphen = if end < parts.len() { "\u{ad}" } else { "" };
                let candidate = format!("{line}{space}{}{hyphen}", parts[begin..end].concat());
                if doc.measure(font, &candidate, size)? <= width || (line.is_empty() && end == begin + 1) {
                    found = Some((end, candidate));
                    break;
                }
            }
            match found {
                Some((end, candidate)) => {
                    line = candidate;
                    begin = end;
                    if begin < parts.len() {
                        lines.push(std::mem::take(&mut line));
                    }
                }
                None => lines.push(std::mem::take(&mut line)),
            }
        }
    }
    lines.push(line);
    Ok(lines)
}

/// The document, the page in work and the pages that are complete except for
/// the number of pages.
struct Writer {
    doc: DocumentBuilder,
    font: FontId,
    head: ObjectId,
    page: PageBuilder,
    pages: Vec<PageBuilder>,
    y: f64,
}

impl Writer {
    fn text(&mut self, element: ElementId, size: f64, x: f64, text: &str) -> telchar::Result<f64> {
        let (font, y) = (self.font, self.y);
        self.page.with_tag(&mut self.doc, element, |page, doc| page.draw_text(doc, font, size, x, y, text))
    }

    fn right(&mut self, element: ElementId, size: f64, x: f64, text: &str) -> telchar::Result<f64> {
        let width = self.doc.measure(self.font, text, size)?;
        self.text(element, size, x - width, text)
    }

    /// A justified line: the space that is left goes to the spaces.
    fn justified(&mut self, element: ElementId, size: f64, width: f64, text: &str) -> telchar::Result<f64> {
        let (font, y) = (self.font, self.y);
        let line = self.doc.shape(font, text)?.justified(size, width);
        self.page.with_tag(&mut self.doc, element, |page, doc| page.draw_shaped_text(doc, font, size, LEFT, y, &line))
    }

    fn paragraph(&mut self, parent: ElementId, text: &str) -> telchar::Result<()> {
        let element = self.doc.add_element(Some(parent), T::P)?;
        let (size, width) = (10.5, RIGHT - LEFT);
        let lines = break_lines(&self.doc, self.font, size, width, text)?;
        for (i, line) in lines.iter().enumerate() {
            if i + 1 < lines.len() {
                self.justified(element, size, width, line)?;
            } else {
                self.text(element, size, LEFT, line)?;
            }
            self.y -= 15.0;
        }
        self.y -= 7.5;
        Ok(())
    }

    fn line(&mut self, y: f64) {
        self.page.with_artifact(&Artifact::layout(), |page| {
            let content = page.content().fill_gray(0.6).rect(LEFT, y, RIGHT - LEFT, 0.6);
            content.fill(FillRule::NonZero).fill_gray(0.0);
        });
    }

    fn next_page(&mut self) {
        let mut page = PageBuilder::new(Rect::a4());
        page.with_artifact(&Artifact::pagination(ArtifactSubtype::Header), |page| {
            let name = page.add_xobject(self.head);
            page.content().draw_xobject(&name);
        });
        self.pages.push(std::mem::replace(&mut self.page, page));
        self.y = 740.0;
    }

    /// The titles of the columns. Only those of the first page are content.
    fn table_head(&mut self, table: Option<ElementId>) -> telchar::Result<()> {
        let titles = [
            ("Pos.", None),
            ("Bezeichnung", None),
            ("Menge", Some(380.0)),
            ("Einzelpreis", Some(456.0)),
            ("Betrag", Some(RIGHT)),
        ];
        let row = match table {
            Some(table) => {
                let head = self.doc.add_element(Some(table), T::THead)?;
                Some(self.doc.add_element(Some(head), T::Tr)?)
            }
            None => None,
        };
        for (i, (title, right)) in titles.into_iter().enumerate() {
            let x = match right {
                Some(right) => right - self.doc.measure(self.font, title, 9.0)?,
                None => [LEFT, LEFT + 32.0][i],
            };
            match row {
                Some(row) => {
                    let cell = Element::new(T::Th).with_attributes(Attributes::scope(Scope::Column));
                    let cell = self.doc.add_element(Some(row), cell)?;
                    self.text(cell, 9.0, x, title)?;
                }
                None => {
                    self.page.with_artifact(&Artifact::pagination(ArtifactSubtype::Header), |page| {
                        page.draw_text(&mut self.doc, self.font, 9.0, x, self.y, title)
                    })?;
                }
            }
        }
        self.line(self.y - 6.0);
        self.y -= 22.0;
        Ok(())
    }

    /// A subtotal at the end or the beginning of a page, which is not part
    /// of the table.
    fn carried(&mut self, label: &str, cents: i64) -> telchar::Result<()> {
        let amount = money(cents);
        for (text, right) in [(label, 456.0), (&*amount, RIGHT)] {
            let x = right - self.doc.measure(self.font, text, 9.0)?;
            self.page.with_artifact(&Artifact::pagination(ArtifactSubtype::Footer), |page| {
                page.draw_text(&mut self.doc, self.font, 9.0, x, self.y, text)
            })?;
        }
        self.y -= 20.0;
        Ok(())
    }
}

/// The head of the letter, drawn once and shown on every page.
fn letterhead(doc: &mut DocumentBuilder, font: FontId) -> telchar::Result<ObjectId> {
    let mut form = FormBuilder::new(Rect::a4());
    let [r, g, b] = BLUE;
    form.content().fill_rgb(r, g, b).rect(LEFT, 785.0, 22.0, 22.0).fill(FillRule::NonZero);
    form.content().fill_rgb(1.0, 1.0, 1.0).ellipse(LEFT + 11.0, 796.0, 6.0, 6.0).fill(FillRule::NonZero);
    form.content().fill_rgb(r, g, b);
    form.draw_text(doc, font, 18.0, LEFT + 30.0, 790.0, "Musterdruck")?;
    doc.add_form(form)
}

fn main() -> telchar::Result<()> {
    let date = PdfDate::utc(2026, 12, 18, 9, 0, 0)?;
    let metadata = Metadata {
        title: Some(format!("Rechnung {NUMBER} mit Anschreiben")),
        authors: vec!["Musterdruck GmbH".into()],
        language: Some("de-DE".into()),
        created: Some(date),
        modified: Some(date),
        ..Metadata::default()
    };
    let mut doc = DocumentBuilder::pdf_a(PdfaLevel::A4, &metadata, Some(&OutputIntent::srgb()?))?;
    doc.follow_pdf_ua2()?;
    let font = doc.add_font(std::fs::read(format!("{ROOT}/tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let head = letterhead(&mut doc, font)?;
    let root = doc.add_element(None, T::Document)?;
    let page = PageBuilder::new(Rect::a4());
    let mut w = Writer { doc, font, head, page, pages: Vec::new(), y: 0.0 };
    w.next_page();
    w.pages.clear();

    // The letter, with the address where the window of the envelope is.
    let letter = w.doc.add_element(Some(root), Element::new(T::Sect).with_title("Anschreiben"))?;
    let element = w.doc.add_element(Some(letter), T::P)?;
    w.y = 842.0 - mm(50.0);
    w.text(element, 7.0, LEFT, SENDER)?;
    let address = w.doc.add_element(Some(letter), T::P)?;
    for (i, line) in
        ["Verein für Beispiele e. V.", "Frau Dr. Erika Beispiel", "Musterplatz 12", "80331 München"].iter().enumerate()
    {
        w.y = 842.0 - mm(58.0) - 14.0 * i as f64;
        w.text(address, 10.5, LEFT, line)?;
    }
    w.y = 842.0 - mm(95.0);
    let element = w.doc.add_element(Some(letter), T::P)?;
    w.right(element, 10.5, RIGHT, "Leipzig, 18. Dezember 2026")?;
    w.y -= 32.0;
    let letter_title = w.doc.add_element(Some(letter), T::Heading(1))?;
    w.text(letter_title, 14.0, LEFT, "Ihre Drucksachen für die Jahrestagung")?;
    w.y -= 30.0;
    w.paragraph(letter, "Sehr geehrte Frau Dr. Beispiel,")?;
    for paragraph in LETTER {
        w.paragraph(letter, paragraph)?;
    }
    let contact = w.doc.add_element(Some(letter), T::P)?;
    let start = w.text(contact, 10.5, LEFT, "Fragen beantworten wir gern unter ")?;
    let link = w.doc.add_element(Some(contact), T::Link)?;
    let [r, g, b] = BLUE;
    w.page.content().fill_rgb(r, g, b);
    let width = w.text(link, 10.5, LEFT + start, "rechnung@musterdruck.example")?;
    w.page.content().fill_gray(0.0);
    let x = LEFT + start;
    let area = Rect::new(x, w.y - 3.0, x + width, w.y + 10.0);
    let mail = Link::new(area, Target::Uri("mailto:rechnung@musterdruck.example".into()));
    w.page.add_tagged_link(&mut w.doc, link, mail.with_contents("E-Mail an die Buchhaltung"))?;
    w.text(contact, 10.5, x + width, ".")?;
    w.y -= 30.0;
    w.paragraph(letter, "Mit freundlichen Grüßen")?;
    w.y -= 25.0;
    w.paragraph(letter, "Max Mustermann")?;

    // The invoice. The table is one element over all its pages.
    w.next_page();
    let invoice = w.doc.add_element(Some(root), Element::new(T::Sect).with_title("Rechnung"))?;
    let invoice_title = w.doc.add_element(Some(invoice), T::Heading(1))?;
    w.text(invoice_title, 18.0, LEFT, &format!("Rechnung {NUMBER}"))?;
    w.y -= 35.0;
    let table = w.doc.add_element(Some(invoice), T::Table)?;
    w.table_head(Some(table))?;
    let body = w.doc.add_element(Some(table), T::TBody)?;
    let mut sum = 0;
    for (i, (name, quantity, price)) in items().into_iter().enumerate() {
        if w.y < 110.0 {
            w.carried("Zwischensumme", sum)?;
            w.next_page();
            w.table_head(None)?;
            w.carried("Übertrag", sum)?;
        }
        let row = w.doc.add_element(Some(body), T::Tr)?;
        let cell = Element::new(T::Th).with_attributes(Attributes::scope(Scope::Row));
        let cell = w.doc.add_element(Some(row), cell)?;
        w.text(cell, 9.5, LEFT, &(i + 1).to_string())?;
        let cell = w.doc.add_element(Some(row), T::Td)?;
        w.text(cell, 9.5, LEFT + 32.0, &name)?;
        for (text, right) in [(quantity.to_string(), 380.0), (money(price), 456.0), (money(quantity * price), RIGHT)] {
            let cell = w.doc.add_element(Some(row), T::Td)?;
            w.right(cell, 9.5, right, &text)?;
        }
        sum += quantity * price;
        w.y -= 17.0;
    }
    if w.y < 190.0 {
        w.carried("Zwischensumme", sum)?;
        w.next_page();
    }
    let foot = w.doc.add_element(Some(table), T::TFoot)?;
    let tax = (sum * 19 + 50) / 100;
    w.line(w.y + 10.0);
    w.y -= 6.0;
    for (label, cents) in [("Summe netto", sum), ("Umsatzsteuer 19 %", tax), ("Rechnungsbetrag", sum + tax)] {
        let row = w.doc.add_element(Some(foot), T::Tr)?;
        let span = TableAttributes { col_span: Some(4), scope: Some(Scope::Row), ..TableAttributes::default() };
        let cell = w.doc.add_element(Some(row), Element::new(T::Th).with_attributes(Attributes::Table(span)))?;
        w.right(cell, 10.5, 456.0, label)?;
        let cell = w.doc.add_element(Some(row), T::Td)?;
        w.right(cell, 10.5, RIGHT, &money(cents))?;
        w.y -= 17.0;
    }
    w.y -= 20.0;
    w.paragraph(invoice, "Bitte über|wei|sen Sie den Rech|nungs|be|trag bis zum 17.\u{A0}Ja|nu|ar 2027 auf das Kon|to \
        DE02\u{A0}1203\u{A0}0000\u{A0}0000\u{A0}2020\u{A0}51 und ge|ben Sie da|bei die Rech|nungs|num|mer an. Der Lie|fer|tag war der 15.\u{A0}De|zem|ber 2026.")?;

    // Only now is the number of pages known.
    let Writer { mut doc, page, mut pages, .. } = w;
    pages.push(page);
    let count = pages.len();
    for (i, mut page) in pages.into_iter().enumerate() {
        let text = format!("Seite {} von {count}", i + 1);
        let width = doc.measure(font, &text, 8.0)?;
        page.with_artifact(&Artifact::pagination(ArtifactSubtype::PageNum), |page| {
            page.draw_text(&mut doc, font, 8.0, RIGHT - width, 45.0, &text)
        })?;
        doc.add_page(page)?;
    }
    doc.set_outline(vec![
        OutlineItem::new("Anschreiben", Target::element(letter_title)),
        OutlineItem::new(format!("Rechnung {NUMBER}"), Target::element(invoice_title)),
    ]);
    let bytes = doc.finish()?;
    let problems = Document::open(&bytes)?.check();
    assert!(problems.is_empty(), "{problems:?}");
    let path = std::path::Path::new(ROOT).join("examples/output/letter.pdf");
    std::fs::write(&path, &bytes)?;
    println!("wrote {} ({count} pages, {} bytes)", path.display(), bytes.len());
    Ok(())
}
