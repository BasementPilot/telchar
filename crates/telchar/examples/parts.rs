//! Generates `examples/output/parts.pdf`: a print job with letters to several
//! recipients as document parts, with metadata for production, the data of
//! each letter as an associated file, an index with links to the parts, and
//! requirements.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Action, AttachedFile, DocumentBuilder, DocumentPart, FontId, Metadata, PageBuilder, PartValue, Rect, Relationship,
    Requirement, RequirementKind,
};
use telchar::syntax::PdfDate;

const LETTERS: [(&str, usize, &str); 3] = [("Jane Example", 2, "A5"), ("Jörg Muster", 1, "A5"), ("名前 One", 3, "A5")];

fn text_page(doc: &mut DocumentBuilder, font: FontId, title: &str, text: &str) -> telchar::Result<PageBuilder> {
    let mut page = PageBuilder::new(Rect::a5());
    page.draw_text(doc, font, 20.0, 50.0, 520.0, title)?;
    page.draw_text(doc, font, 11.0, 50.0, 490.0, text)?;
    Ok(page)
}

fn main() -> telchar::Result<()> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let date = PdfDate::parse("D:20260701090000Z")?;
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(font_path)?)?;
    doc.set_metadata(&Metadata { title: Some("Letters".into()), ..Metadata::default() })?;

    // The hierarchy: job, letters, and within them the cover and the rest.
    doc.set_part_level_names(["Job", "Letter", "Section"]).set_record_level(1);
    let job = doc.add_part(None, DocumentPart::group().with_entry("JobName", "Letters").with_entry("Copies", 1))?;
    let index = doc.add_part(Some(job), DocumentPart::group().with_entry("Kind", "Index"))?;
    doc.add_part(Some(index), DocumentPart::pages(0..1))?;

    let mut first = 1;
    let mut covers = Vec::new();
    for (number, (recipient, pages, format)) in LETTERS.into_iter().enumerate() {
        let data = format!("<letter number=\"{}\" pages=\"{pages}\"/>", number + 1);
        let source = AttachedFile::embedded(format!("letter-{}.xml", number + 1), data)
            .with_media_type("text/xml")
            .with_modified(date)
            .with_relationship(Relationship::Source);
        let source = doc.add_file(&source)?;
        let media = PartValue::Dictionary(vec![("Format".into(), format.into()), ("Weight".into(), 90.5.into())]);
        let letter = DocumentPart::group()
            .with_entry("Kind", "Letter")
            .with_entry("Recipient", recipient)
            .with_entry("Posted", date)
            .with_entry("Duplex", pages > 1)
            .with_entry("Media", media)
            .with_file(source);
        let letter = doc.add_part(Some(job), letter)?;
        covers.push(doc.add_part(Some(letter), DocumentPart::pages(first..first + 1))?);
        if pages > 1 {
            doc.add_part(Some(letter), DocumentPart::pages(first + 1..first + pages))?;
        }
        first += pages;
    }

    let mut page = text_page(&mut doc, inter, "Letters in this job", "Select a letter to go to its first page.")?;
    for (number, &cover) in covers.iter().enumerate() {
        let y = 440.0 - 30.0 * number as f64;
        let width = page.draw_text(&mut doc, inter, 14.0, 50.0, y, &format!("Letter {}", number + 1))?;
        page.add_link(Rect::new(47.0, y - 5.0, 53.0 + width, y + 15.0), Action::GoPart(cover).into());
    }
    doc.add_page(page)?;
    for (number, (_, pages, _)) in LETTERS.into_iter().enumerate() {
        for page in 0..pages {
            let text = format!("Page {} of {pages}", page + 1);
            let page = text_page(&mut doc, inter, &format!("Letter {}", number + 1), &text)?;
            doc.add_page(page)?;
        }
    }

    doc.add_requirement(Requirement::new(RequirementKind::DocumentParts).with_version("2.0").with_penalty(10))?;
    doc.add_requirement(Requirement::new(RequirementKind::Attachments).with_penalty(0))?;

    let bytes = doc.finish()?;
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output");
    std::fs::create_dir_all(dir)?;
    std::fs::write(format!("{dir}/parts.pdf"), &bytes)?;
    println!("wrote parts.pdf ({} bytes)", bytes.len());
    Ok(())
}
