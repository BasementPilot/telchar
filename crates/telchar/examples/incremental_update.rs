//! Generates `examples/output/incremental-update.pdf`: a one-page document
//! written with object streams and a cross-reference stream, then updated
//! incrementally twice (a page is added, then a page is recoloured).
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{Document, DocumentBuilder, FillRule, PageBuilder, Rect, XrefMode};
use telchar::file::{IncrementalUpdate, PdfFile};
use telchar::syntax::{Dictionary, Object, Stream};

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    doc.set_xref_mode(XrefMode::ObjectStreams)?;
    let mut page = PageBuilder::new(Rect::from_size(300.0, 300.0));
    page.content().fill_rgb(0.2, 0.4, 0.9).rect(50.0, 50.0, 200.0, 200.0).fill(FillRule::NonZero);
    doc.add_page(page)?;
    let original = doc.finish()?;

    // Update 1: append a second page.
    let file = PdfFile::parse(&original)?;
    let document = Document::from_file(file.clone())?;
    let pages_id = document.catalog().get_reference("Pages").unwrap();
    let mut pages = file.get_dictionary(pages_id)?;
    let mut u = IncrementalUpdate::new(&file);
    let content = u.add(Stream::new(Dictionary::new(), b"1 0.5 0 rg 100 100 m 200 100 l 150 200 l h f".to_vec()));
    let new_page = u.add(
        Dictionary::new()
            .with("Type", Object::name("Page"))
            .with("Parent", pages_id)
            .with("MediaBox", Rect::from_size(300.0, 300.0).to_object())
            .with("Resources", Dictionary::new())
            .with("Contents", content),
    );
    let mut kids = pages.get_array("Kids").unwrap().to_vec();
    kids.push(new_page.into());
    pages.set("Kids", Object::Array(kids));
    pages.set("Count", 2);
    u.set(pages_id, pages)?;
    let first = u.write()?;

    // Update 2: replace the first page's content stream.
    let file = PdfFile::parse(&first)?;
    let document = Document::from_file(file.clone())?;
    let page1 = &document.pages()?[0];
    let content_id = page1.dict.get_reference("Contents").unwrap();
    let mut u = IncrementalUpdate::new(&file);
    u.set(content_id, Stream::new(Dictionary::new(), b"0.1 0.7 0.3 rg 50 50 200 200 re f".to_vec()))?;
    let second = u.write()?;

    let check = Document::open(&second)?;
    assert_eq!(check.pages()?.len(), 2);
    assert!(check.check().is_empty(), "{:?}", check.check());
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/incremental-update.pdf");
    std::fs::write(&out, &second)?;
    println!("wrote {} ({} bytes, {} sections)", out.display(), second.len(), check.file().sections().len());
    Ok(())
}
