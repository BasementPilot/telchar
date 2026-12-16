//! Generates `examples/output/hybrid.pdf`: a hybrid-reference file (7.5.8.4).
//! Programs for PDF 1.4 and older show the pages; newer ones also find the
//! logical structure and the layers.
//!
//! `tools/verify_hybrid.py` checks it.
#![allow(missing_docs)]

use telchar::document::{
    Artifact, DocumentBuilder, Element, FillRule, Layer, Metadata, PageBuilder, Rect, Requirement, RequirementKind,
    StandardType, XrefMode,
};

fn main() -> telchar::Result<()> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let mut doc = DocumentBuilder::new();
    doc.set_xref_mode(XrefMode::Hybrid)?;
    doc.set_metadata(&Metadata {
        title: Some("Old and new".into()),
        language: Some("en".into()),
        ..Metadata::default()
    })?;
    let inter = doc.add_font(std::fs::read(format!("{root}/tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let document = doc.add_element(None, StandardType::Document)?;
    let layer = doc.add_layer(Layer::new("Background"))?;
    doc.add_requirement(Requirement::new(RequirementKind::Layers).with_penalty(0))?;
    for (title, text) in [
        ("Old and new", "A program of 2001 shows this page without its structure."),
        ("Second page", "Its cross-reference table has all that is needed to paint."),
    ] {
        let mut page = PageBuilder::new(Rect::a5());
        page.content().begin_artifact(&Artifact::default());
        page.begin_layer(layer);
        page.content().fill_rgb(0.9, 0.95, 1.0).rect(30.0, 400.0, 360.0, 150.0).fill(FillRule::NonZero).fill_gray(0.0);
        page.end_layer();
        page.content().end_marked_content();
        for (role, size, y, text) in
            [(StandardType::Heading(1), 24.0, 500.0, title), (StandardType::P, 11.0, 440.0, text)]
        {
            let element = doc.add_element(Some(document), Element::new(role))?;
            page.begin_tag(&mut doc, element)?;
            page.draw_text(&mut doc, inter, size, 45.0, y, text)?;
            page.end_tag();
        }
        doc.add_page(page)?;
    }
    let bytes = doc.finish()?;
    let path = format!("{root}/examples/output/hybrid.pdf");
    std::fs::write(&path, &bytes)?;
    println!("wrote {path} ({} bytes)", bytes.len());
    Ok(())
}
