//! Generates `examples/output/attachments.pdf`: a report with the data of
//! its chart attached (associated files), and
//! `examples/output/attachments-encrypted.pdf`, in which only the attached
//! files are encrypted (password "geheim").
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    AttachedFile, AttachmentIcon, DocumentBuilder, Element, Encryption, FileAttachment, FillRule, Metadata,
    PageBuilder, Rect, Relationship, StandardType,
};
use telchar::syntax::PdfDate;

const VALUES: [(&str, f64); 4] = [("Q1", 120.0), ("Q2", 180.0), ("Q3", 90.0), ("Q4", 240.0)];

fn report() -> telchar::Result<DocumentBuilder> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let mut doc = DocumentBuilder::new();
    let title = "Quarterly report";
    doc.set_metadata(&Metadata { title: Some(title.into()), language: Some("en".into()), ..Metadata::default() })?;
    doc.set_display_doc_title();
    let inter = doc.add_font(std::fs::read(font_path)?)?;
    let date = PdfDate::utc(2026, 7, 1, 12, 0, 0).unwrap();

    let csv: String = VALUES.iter().map(|(quarter, value)| format!("{quarter},{value}\n")).collect();
    let csv = AttachedFile::embedded("chart.csv", csv)
        .with_media_type("text/csv")
        .with_description("The values of the chart")
        .with_modified(date)
        .with_relationship(Relationship::Data);
    let csv = doc.add_file(&csv)?;
    let notes = AttachedFile::embedded("Erläuterungen.txt", "Alle Werte in tausend Euro.\n")
        .with_media_type("text/plain")
        .with_description("Notes on the units of the values")
        .with_modified(date)
        .with_relationship(Relationship::Supplement);
    let notes = doc.add_file(&notes)?;
    doc.attach_file("chart.csv", csv)?;
    doc.attach_file("notes", notes)?;
    doc.associate_file(notes)?;

    let root = doc.add_element(None, StandardType::Document)?;
    let heading = doc.add_element(Some(root), StandardType::Heading(1))?;
    let chart = Element::new(StandardType::Figure).with_alt("Bar chart of four quarters").with_file(csv);
    let chart = doc.add_element(Some(root), chart)?;
    let mut page = PageBuilder::new(Rect::a5());
    page.begin_tag(&mut doc, heading)?;
    page.draw_text(&mut doc, inter, 20.0, 40.0, 530.0, title)?;
    page.end_tag();
    page.begin_tag(&mut doc, chart)?;
    for (i, (quarter, value)) in VALUES.iter().enumerate() {
        let x = 50.0 + i as f64 * 80.0;
        page.content().fill_rgb(0.16, 0.35, 0.65).rect(x, 200.0, 50.0, *value).fill(FillRule::NonZero).fill_gray(0.0);
        page.draw_text(&mut doc, inter, 12.0, x + 16.0, 180.0, quarter)?;
    }
    page.end_tag();
    for (i, (file, icon)) in [(csv, AttachmentIcon::Graph), (notes, AttachmentIcon::Paperclip)].into_iter().enumerate()
    {
        let element = doc.add_element(Some(root), Element::new(StandardType::Annot).with_alt("Attached file"))?;
        let rect = Rect::new(330.0 + i as f64 * 30.0, 525.0, 350.0 + i as f64 * 30.0, 549.0);
        let attachment = FileAttachment::new(rect, file).with_icon(icon).with_contents("Attached file");
        page.add_tagged_file_attachment(&mut doc, element, attachment)?;
    }
    doc.add_page(page)?;
    Ok(doc)
}

fn main() -> telchar::Result<()> {
    let mut encrypted = report()?;
    encrypted.set_encryption(Encryption::new("geheim", "owner").with_only_embedded_files())?;
    for (name, doc) in [("attachments", report()?), ("attachments-encrypted", encrypted)] {
        let bytes = doc.finish()?;
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../examples/output/{name}.pdf"));
        std::fs::write(&out, &bytes)?;
        println!("wrote {} ({} bytes)", out.display(), bytes.len());
    }
    Ok(())
}
