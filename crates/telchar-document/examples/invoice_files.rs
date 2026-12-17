//! Puts each XML file of a folder into new electronic invoices, as input for
//! `tools/verify_invoice.py`: `<name>-a3.pdf` (PDF/A-3u) and `<name>-a4.pdf`
//! (PDF/A-4f). The page only names the profile.
//!
//! `cargo run -p telchar-document --example invoice_files -- <folder>`
#![allow(missing_docs)]

use telchar_document::{DocumentBuilder, Invoice, Metadata, OutputIntent, PageBuilder, PdfaLevel, Rect};
use telchar_syntax::PdfDate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args().nth(1).ok_or("the folder with the XML files is missing")?;
    let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let font = std::fs::read(font)?;
    let date = PdfDate::utc(2026, 12, 17, 12, 0, 0)?;
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "xml") {
            continue;
        }
        let invoice = Invoice::new(std::fs::read(&path)?, date)?;
        for (level, suffix) in [(PdfaLevel::A3u, "a3"), (PdfaLevel::A4f, "a4")] {
            let metadata = Metadata { title: Some("Invoice".into()), ..Metadata::default() };
            let mut doc = DocumentBuilder::pdf_a(level, &metadata, Some(&OutputIntent::srgb()?))?;
            doc.set_invoice(&invoice)?;
            let font = doc.add_font(font.clone())?;
            let mut page = PageBuilder::new(Rect::a4());
            page.draw_text(&mut doc, font, 12.0, 60.0, 700.0, invoice.profile().name())?;
            doc.add_page(page)?;
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            std::fs::write(path.with_file_name(format!("{name}-{suffix}.pdf")), doc.finish()?)?;
        }
    }
    Ok(())
}
