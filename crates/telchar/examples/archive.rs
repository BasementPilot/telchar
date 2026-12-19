//! Files for the archive that are accessible, too: PDF/A-3u with PDF/UA-1, and
//! PDF/A-4f with PDF/UA-2. Both have text, a transparent drawing, an image, a
//! link and an attached table with the data of the drawing.
//!
//! `finish` examines both files and returns an error if a rule is broken.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::cast_precision_loss)]

use telchar::document::{
    Artifact, AttachedFile, Attributes, BlendMode, Document, DocumentBuilder, Element, ElementId, ExtGState, FillRule,
    FontId, ImageSource, Layout, Link, Metadata, OutputIntent, PageBuilder, PdfaLevel, Placement, Rect, Relationship,
    ResourceKind, StandardType as T, Target,
};
use telchar::syntax::PdfDate;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const ROWS: [(&str, f64); 4] = [("2023", 48.0), ("2024", 75.0), ("2025", 96.0), ("2026", 130.0)];

/// Puts content into an element.
fn tagged(
    doc: &mut DocumentBuilder,
    page: &mut PageBuilder,
    element: ElementId,
    draw: impl FnOnce(&mut DocumentBuilder, &mut PageBuilder) -> telchar::Result<()>,
) -> telchar::Result<()> {
    page.begin_tag(doc, element)?;
    draw(doc, page)?;
    page.end_tag();
    Ok(())
}

fn text(
    doc: &mut DocumentBuilder,
    page: &mut PageBuilder,
    element: ElementId,
    (font, size): (FontId, f64),
    (x, y): (f64, f64),
    text: &str,
) -> telchar::Result<()> {
    tagged(doc, page, element, |doc, page| page.draw_text(doc, font, size, x, y, text).map(|_| ()))
}

fn build(level: PdfaLevel) -> telchar::Result<Vec<u8>> {
    let date = PdfDate::utc(2026, 12, 17, 12, 0, 0)?;
    let metadata = Metadata {
        title: Some(format!("Pages per year, {level}")),
        authors: vec!["Telchar".into()],
        language: Some("en-GB".into()),
        created: Some(date),
        modified: Some(date),
        ..Metadata::default()
    };
    let mut doc = DocumentBuilder::pdf_a(level, &metadata, Some(&OutputIntent::srgb()?))?;
    // PDF/UA-1 is for PDF 1.7 like PDF/A-3, PDF/UA-2 for PDF 2.0.
    let part = if level.part() == 3 { 1 } else { 2 };
    if part == 1 {
        doc.follow_pdf_ua1()?
    } else {
        doc.follow_pdf_ua2()?
    };
    let font = doc.add_font(std::fs::read(format!("{ROOT}/tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let image =
        doc.add_image(&ImageSource::from_bytes(&std::fs::read(format!("{ROOT}/tests/fixtures/images/rgba8.png"))?)?)?;

    // The data, as a file that belongs to the document.
    let table: String = ROWS.iter().map(|(year, pages)| format!("{year};{pages}\n")).collect();
    let file = AttachedFile::embedded("pages.csv", format!("year;pages\n{table}"))
        .with_media_type("text/csv")
        .with_description("The numbers of the drawing")
        .with_relationship(Relationship::Data)
        .with_modified(date);
    let file = doc.add_file(&file)?;
    doc.attach_file("pages.csv", file)?;
    doc.associate_file(file)?;

    let root = doc.add_element(None, T::Document)?;
    let mut page = PageBuilder::new(Rect::a4());
    let title = doc.add_element(Some(root), T::Title)?;
    text(&mut doc, &mut page, title, (font, 24.0), (60.0, 760.0), "Pages per year")?;
    let paragraph = doc.add_element(Some(root), T::P)?;
    let words = format!("This file follows {level} and PDF/UA-{part}.");
    text(&mut doc, &mut page, paragraph, (font, 11.0), (60.0, 725.0), &words)?;

    // Bars that multiply with a stripe behind them, which needs a space for
    // blending: the output intent has one.
    let area = Rect::new(60.0, 480.0, 420.0, 700.0);
    let layout = Layout {
        placement: Some(Placement::Block),
        bbox: Some(area),
        width: Some(360.0.into()),
        height: Some(220.0.into()),
        ..Layout::default()
    };
    let figure = Element::new(T::Figure)
        .with_alt("Bar chart: 48 pages in 2023, 75 in 2024, 96 in 2025 and 130 in 2026.")
        .with_attributes(Attributes::from(layout));
    let figure = doc.add_element(Some(root), figure)?;
    let state = doc.add_ext_gstate(&ExtGState {
        blend_mode: Some(BlendMode::Multiply),
        fill_alpha: Some(0.8),
        ..ExtGState::default()
    })?;
    tagged(&mut doc, &mut page, figure, |doc, page| {
        page.content().fill_rgb(0.95, 0.85, 0.6).rect(60.0, 500.0, 360.0, 60.0).fill(FillRule::NonZero);
        let state = page.resources().add(ResourceKind::ExtGState, state);
        page.content().save().graphics_state(&state).fill_rgb(0.2, 0.45, 0.7);
        for (i, (_, pages)) in ROWS.iter().enumerate() {
            page.content().rect(80.0 + i as f64 * 85.0, 500.0, 55.0, pages * 1.4).fill(FillRule::NonZero);
        }
        page.content().restore().fill_gray(0.0);
        for (i, (year, _)) in ROWS.iter().enumerate() {
            page.draw_text(doc, font, 10.0, 94.0 + i as f64 * 85.0, 485.0, year)?;
        }
        page.draw_image(image, 440.0, 620.0, 80.0, 80.0);
        Ok(())
    })?;

    let paragraph = doc.add_element(Some(root), T::P)?;
    let start = "The data are attached as pages.csv. Source code: ";
    text(&mut doc, &mut page, paragraph, (font, 11.0), (60.0, 440.0), start)?;
    let x = 60.0 + doc.measure(font, start, 11.0)?;
    let width = doc.measure(font, "the project page", 11.0)?;
    page.content().fill_rgb(0.0, 0.2, 0.6);
    let url = Target::Uri("https://github.com/BasementPilot/telchar".into());
    let link = Link::new(Rect::new(x, 436.0, x + width, 452.0), url).with_contents("Telchar project page");
    let reference = doc.add_element(Some(paragraph), T::Link)?;
    text(&mut doc, &mut page, reference, (font, 11.0), (x, 440.0), "the project page")?;
    page.add_tagged_link(&mut doc, reference, link)?;
    page.content().begin_artifact(&Artifact::layout());
    page.content().fill_gray(0.5).rect(60.0, 60.0, 475.0, 0.5).fill(FillRule::NonZero);
    page.content().end_marked_content();
    doc.add_page(page)?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    for (level, name) in [(PdfaLevel::A3u, "pdfa3.pdf"), (PdfaLevel::A4f, "pdfa4.pdf")] {
        let bytes = build(level)?;
        let doc = Document::open(&bytes)?;
        assert!(doc.check().is_empty() && doc.pdfa_level() == Some(level));
        let path = std::path::Path::new(ROOT).join("examples/output").join(name);
        std::fs::write(&path, &bytes)?;
        println!("wrote {} ({} bytes)", path.display(), bytes.len());
    }
    Ok(())
}
