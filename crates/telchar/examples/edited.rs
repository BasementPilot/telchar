//! Generates `examples/output/edited.pdf`: a finished document whose attached
//! files, collection (12.3.5), viewports (12.9), document parts (14.12) and
//! requirements (12.11) are changed afterwards.
//!
//! `tools/verify_edited.py` checks it.
#![allow(missing_docs)]

use telchar::document::{
    AttachedFile, Collection, CollectionField, CollectionFieldKind, Document, DocumentBuilder, DocumentPart,
    Encryption, FillRule, Folder, PageBuilder, Rect, RectilinearMeasure, Requirement, RequirementKind, Viewport,
};
use telchar::syntax::PdfDate;

/// A collection with two files, and one document part for both pages.
fn original(program: Vec<u8>, date: PdfDate) -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(program)?;
    for title in ["Plan of the house", "Plan of the garden"] {
        let mut page = PageBuilder::new(Rect::a5());
        page.draw_text(&mut doc, font, 18.0, 40.0, 530.0, title)?;
        page.content().stroke_gray(0.0).fill_gray(0.9).rect(40.0, 200.0, 340.0, 300.0);
        page.content().fill_stroke(FillRule::NonZero);
        doc.add_page(page)?;
    }
    let root = doc.add_folder(None, Folder::new("Files"))?;
    let drafts = doc.add_folder(Some(root), Folder::new("Drafts"))?;
    let field = |kind, name: &str| CollectionField::new(kind, name);
    for (name, state) in [("house.txt", "draft"), ("garden.txt", "draft")] {
        let file = AttachedFile::embedded(name, format!("Notes: {name}\n")).with_modified(date);
        let file = doc.add_file(&file.with_item("state", state))?;
        doc.attach_file_in(drafts, file)?;
    }
    doc.set_collection(Collection::new().with_field("state", field(CollectionFieldKind::Text, "State")))?;
    doc.add_part(None, DocumentPart::pages(0..2).with_entry("Customer", "Ada"))?;
    doc.add_requirement(Requirement::new(RequirementKind::Collection).with_penalty(20))?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let program = std::fs::read(format!("{root}/tests/fixtures/fonts/Inter-Regular.ttf"))?;
    let date = PdfDate::parse("D:20261216120000Z")?;
    let original = original(program, date)?;
    let document = Document::open(&original)?;
    let mut editor = document.edit()?;

    // One file is final, the other one is replaced, and a field is new.
    let files = editor.root_folder()?;
    let final_files = editor.add_folder(files, Folder::new("Final").with_item("state", "final"))?;
    let drafts = editor.folder(1)?;
    editor.rename_folder(drafts, "Old drafts")?;
    let house = editor.move_file("<1>house.txt", Some(final_files))?;
    let house = editor.attachment(&house)?;
    if let Some(collection) = editor.collection()? {
        let pages = CollectionField::new(CollectionFieldKind::Number, "Pages");
        editor.set_collection(collection.with_field("pages", pages).with_initial_file(house))?;
    }
    editor.set_items(house, [("state", "final")])?;
    editor.remove_attachment("<1>garden.txt")?;
    let garden = AttachedFile::embedded("garden.txt", "Notes: new\n").with_modified(date).with_item("pages", 1);
    let garden = editor.add_file(&garden)?;
    editor.attach_file_in(drafts, garden)?;

    // The drawings get a scale.
    let measure = RectilinearMeasure::uniform("1 cm = 1 m", "m", 0.035_278);
    for page in 0..2 {
        let drawing = Viewport::new(Rect::new(40.0, 200.0, 380.0, 500.0)).with_name("Drawing");
        editor.set_viewports(page, &[drawing.with_measure(measure.clone())])?;
    }

    // The part with both pages is divided.
    if let Some(tree) = document.document_parts()? {
        let first = editor.part(&tree.parts[0])?.with_pages(0..1);
        editor.clear_parts().set_record_level(1);
        let all = editor.add_part(None, DocumentPart::group())?;
        editor.add_part(Some(all), first)?;
        editor.add_part(Some(all), DocumentPart::pages(1..2).with_entry("Customer", "Grace"))?;
    }

    let mut requirements = editor.requirements()?;
    requirements.push(Requirement::encryption(&Encryption::new("", "")).with_penalty(0));
    editor.set_requirements(requirements)?;

    let path = format!("{root}/examples/output/edited.pdf");
    let bytes = editor.finish()?;
    std::fs::write(&path, &bytes)?;
    println!("wrote {path} ({} bytes, {} of them new)", bytes.len(), bytes.len() - original.len());
    Ok(())
}
