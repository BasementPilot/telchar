//! Generates `examples/output/barcodes.pdf`: all kinds of barcodes as vector
//! graphics, with the text for people below, in a tagged file. The first one
//! is a code for a bank transfer, as it is on invoices; the parties are
//! invented. The second page has QR codes in colours, with a logo, the codes
//! of boarding passes, a Micro QR code, GS1 codes for retail and a link with
//! GS1 data that phones open (the domain is invented).
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::barcodes::{
    AztecOptions, Barcode, CreditTransfer, DataMatrixShape, Pdf417Options, QrLevel, QrOptions, gs1_digital_link,
};
use telchar::document::{
    Attributes, ColorSpace, DocumentBuilder, Element, ElementId, FillRule, FontId, Function, Layout, Metadata,
    PageBuilder, Rect, ResourceKind, Shading, StandardType as T, mm,
};

const FONT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");

struct Sheet {
    doc: DocumentBuilder,
    page: PageBuilder,
    root: ElementId,
    font: FontId,
}

impl Sheet {
    /// A code in a rectangle (millimetres), its title above, and its text
    /// below.
    fn code(&mut self, title: &str, code: &Barcode, [x, y, width, height]: [f64; 4], alt: &str) -> telchar::Result<()> {
        let (x, y, width, height) = (mm(x), mm(y), mm(width), mm(height));
        let font = self.font;
        let heading = self.doc.add_element(Some(self.root), T::Heading(2))?;
        self.page.with_tag(&mut self.doc, heading, |page, doc| {
            page.draw_text(doc, font, 9.0, x, y + height + mm(4.0), title)
        })?;
        let layout = Layout { bbox: Some(Rect::new(x, y, x + width, y + height)), ..Layout::default() };
        let figure = Element::new(T::Figure).with_alt(alt).with_attributes(Attributes::Layout(Box::new(layout)));
        let figure = self.doc.add_element(Some(self.root), figure)?;
        self.page.with_tag(&mut self.doc, figure, |page, _| {
            page.content().draw_barcode(code, x, y, width, height);
            Ok(())
        })?;
        if code.is_linear() {
            let text = self.doc.add_element(Some(self.root), T::P)?;
            let shaped = self.doc.shape(font, code.text())?;
            let left = x + (width - shaped.width(9.0)) / 2.0;
            self.page.with_tag(&mut self.doc, text, |page, doc| {
                page.draw_shaped_text(doc, font, 9.0, left, y - mm(4.0), &shaped)
            })?;
        }
        Ok(())
    }
}

/// QR codes of 50 mm in colours, with a logo in the middle.
fn colours(doc: &mut DocumentBuilder, root: ElementId, font: FontId) -> telchar::Result<PageBuilder> {
    const BLUE: [f64; 3] = [0.05, 0.2, 0.5];
    const RED: [f64; 3] = [0.7, 0.1, 0.15];
    let mut page = PageBuilder::new(Rect::a4());
    let options = QrOptions { level: QrLevel::High, logo_percent: 22, ..QrOptions::default() };
    let code = Barcode::qr_code("https://example.org/telchar", &options)?;
    let (side, y) = (mm(50.0), mm(200.0));
    // From dark blue to dark red, over the second code.
    let (left, right) = (mm(80.0), mm(130.0));
    let blend = Function::linear(&BLUE, &RED);
    let shading = Shading::axial(ColorSpace::DeviceRgb, (left, y + side), (right, y), blend);
    let pattern = doc.add_shading_pattern(&shading, None)?;
    let pattern = page.resources().add(ResourceKind::Pattern, pattern);
    let [(r, g, b), (r2, g2, b2)] = [BLUE, RED].map(|[r, g, b]| (r, g, b));

    for (i, title) in ["One colour", "Gradient", "Corners in another colour"].into_iter().enumerate() {
        let x = mm(20.0 + 60.0 * i as f64);
        let heading = doc.add_element(Some(root), T::Heading(2))?;
        page.with_tag(doc, heading, |page, doc| page.draw_text(doc, font, 9.0, x, y + side + mm(6.0), title))?;
        let layout = Layout { bbox: Some(Rect::new(x, y, x + side, y + side)), ..Layout::default() };
        let figure = Element::new(T::Figure)
            .with_alt("QR code with a logo: https://example.org/telchar")
            .with_attributes(Attributes::Layout(Box::new(layout)));
        let figure = doc.add_element(Some(root), figure)?;
        page.with_tag(doc, figure, |page, doc| {
            let content = page.content().save().fill_rgb(r, g, b);
            if i == 2 {
                let (corners, rest) = code.split_finders();
                content.draw_barcode(&rest, x, y, side, side);
                content.fill_rgb(r2, g2, b2).draw_barcode(&corners, x, y, side, side);
            } else {
                if i == 1 {
                    content.fill_pattern(&pattern);
                }
                content.draw_barcode(&code, x, y, side, side);
            }
            // The logo, with a light module around it.
            let module = side / code.width() as f64;
            let radius = (code.logo_space() as f64 / 2.0 - 1.0) * module;
            let (cx, cy) = (x + side / 2.0, y + side / 2.0);
            content.fill_rgb(r2, g2, b2).ellipse(cx, cy, radius, radius).fill(FillRule::NonZero).fill_gray(1.0);
            let size = radius * 1.5;
            let shaped = doc.shape(font, "T")?;
            page.draw_shaped_text(doc, font, size, cx - shaped.width(size) / 2.0, cy - size * 0.36, &shaped)?;
            page.content().restore();
            Ok(())
        })?;
    }
    Ok(page)
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata { title: Some("Barcodes".into()), language: Some("en".into()), ..Metadata::default() })?;
    doc.set_display_doc_title();
    let font = doc.add_font(std::fs::read(FONT)?)?;
    let root = doc.add_element(None, T::Document)?;
    let mut sheet = Sheet { doc, page: PageBuilder::new(Rect::a4()), root, font };
    let heading = sheet.doc.add_element(Some(root), T::Heading(1))?;
    sheet.page.with_tag(&mut sheet.doc, heading, |page, doc| {
        page.draw_text(doc, font, 20.0, mm(20.0), mm(270.0), "Barcodes")
    })?;

    let square = DataMatrixShape::Square;
    let transfer = CreditTransfer {
        name: "Musterdruck GmbH".into(),
        iban: "DE02120300000000202051".into(),
        cents: Some(158_627),
        message: "Rechnung 2026-0107".into(),
        ..CreditTransfer::default()
    };
    let code = Barcode::credit_transfer(&transfer)?;
    sheet.code(
        "QR Code: bank transfer",
        &code,
        [25.0, 215.0, 35.0, 35.0],
        "QR code for a transfer of 1586.27 euros",
    )?;
    let code = Barcode::qr_code("https://example.org/größe", &QrOptions::default())?;
    sheet.code("QR Code", &code, [85.0, 215.0, 35.0, 35.0], "QR code: https://example.org/größe")?;
    let code = Barcode::data_matrix("Telchar 2026", square)?;
    sheet.code("Data Matrix", &code, [145.0, 225.0, 15.0, 15.0], "Data Matrix: Telchar 2026")?;
    let code = Barcode::data_matrix("Telchar 2026", DataMatrixShape::Rectangle)?;
    sheet.code("Data Matrix, wide", &code, [25.0, 190.0, 26.0, 12.0], "Data Matrix: Telchar 2026")?;
    let article = [("01", "09501101530003"), ("17", "271231"), ("10", "AB-123")];
    let code = Barcode::gs1_data_matrix(&article, square)?;
    sheet.code(
        "GS1 DataMatrix",
        &code,
        [85.0, 187.0, 15.0, 15.0],
        "GS1 DataMatrix with article, expiry date and lot",
    )?;

    let bars = [
        ("EAN-13", Barcode::ean_13("400638133393")?, [25.0, 150.0, 31.35, 22.85]),
        ("EAN-8", Barcode::ean_8("9638507")?, [85.0, 150.0, 22.11, 18.23]),
        ("UPC-A", Barcode::upc_a("03600029145")?, [135.0, 150.0, 31.35, 22.85]),
        ("Code 128", Barcode::code_128("Telchar-0107")?, [25.0, 115.0, 55.0, 15.0]),
        ("Code 39", Barcode::code_39("TELCHAR 39")?, [100.0, 115.0, 75.0, 15.0]),
        ("GS1-128", Barcode::gs1_128(&article)?, [25.0, 75.0, 100.0, 25.0]),
        ("ITF-14", Barcode::itf_14("1540014128876")?, [25.0, 30.0, 137.0, 32.0]),
    ];
    for (title, code, place) in &bars {
        sheet.code(title, code, *place, &format!("Barcode: {}", code.text()))?;
    }
    let Sheet { mut doc, page, .. } = sheet;
    doc.add_page(page)?;
    let page = colours(&mut doc, root, font)?;
    let mut sheet = Sheet { doc, page, root, font };
    let pass = "M1MUSTER/ERIKA        E0107AB NUEBERXY 0107 110Y012A0001 100";
    let code = Barcode::pdf417(pass, &Pdf417Options::default())?;
    sheet.code("PDF417", &code, [20.0, 160.0, 70.0, 22.0], "PDF417: an invented boarding pass")?;
    let code = Barcode::aztec(pass, &AztecOptions::default())?;
    sheet.code("Aztec", &code, [120.0, 157.0, 25.0, 25.0], "Aztec code: an invented boarding pass")?;
    let code = Barcode::micro_qr_code("TELCHAR-0107", QrLevel::Low)?;
    sheet.code("Micro QR", &code, [20.0, 110.0, 15.0, 15.0], "Micro QR code: TELCHAR-0107")?;
    let link = gs1_digital_link("https://example.com", &article)?;
    let code = Barcode::qr_code(&link, &QrOptions::default())?;
    sheet.code("GS1 Digital Link", &code, [60.0, 100.0, 30.0, 30.0], &format!("QR code: {link}"))?;
    let code = Barcode::gs1_qr_code(&article, &QrOptions::default())?;
    sheet.code("GS1 QR Code", &code, [120.0, 100.0, 30.0, 30.0], "GS1 QR code with article, expiry date and lot")?;
    let code = Barcode::gs1_databar("0950110153000")?;
    sheet.code("GS1 DataBar", &code, [20.0, 45.0, 40.0, 14.0], &format!("Barcode: {}", code.text()))?;
    let code = Barcode::gs1_databar_expanded(&article)?;
    let width = code.width() as f64 * 0.33;
    sheet.code("GS1 DataBar Expanded", &code, [80.0, 45.0, width, 11.5], &format!("Barcode: {}", code.text()))?;
    let Sheet { mut doc, page, .. } = sheet;
    doc.add_page(page)?;
    let out = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/barcodes.pdf");
    std::fs::write(out, doc.finish()?)?;
    println!("wrote {out}");
    Ok(())
}
