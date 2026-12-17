//! Files for the archive: PDF/A-3u, and PDF/A-4f that is accessible, too
//! (PDF/UA-2). Both have text, a transparent drawing, an image, a link and an
//! attached table with the data of the drawing.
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

/// Puts content into an element if the file is tagged.
fn tagged(
    doc: &mut DocumentBuilder,
    page: &mut PageBuilder,
    element: Option<ElementId>,
    draw: impl FnOnce(&mut DocumentBuilder, &mut PageBuilder) -> telchar::Result<()>,
) -> telchar::Result<()> {
    let Some(element) = element else { return draw(doc, page) };
    page.begin_tag(doc, element)?;
    draw(doc, page)?;
    page.end_tag();
    Ok(())
}

fn text(
    doc: &mut DocumentBuilder,
    page: &mut PageBuilder,
    element: Option<ElementId>,
    (font, size): (FontId, f64),
    (x, y): (f64, f64),
    text: &str,
) -> telchar::Result<()> {
    tagged(doc, page, element, |doc, page| page.draw_text(doc, font, size, x, y, text).map(|_| ()))
}

fn build(level: PdfaLevel, is_accessible: bool) -> telchar::Result<Vec<u8>> {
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
    if is_accessible {
        doc.follow_pdf_ua2()?;
    }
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

    let root = if is_accessible { Some(doc.add_element(None, T::Document)?) } else { None };
    let element =
        |doc: &mut DocumentBuilder, element: Element| root.map(|root| doc.add_element(Some(root), element)).transpose();
    let mut page = PageBuilder::new(Rect::a4());
    let title = element(&mut doc, Element::new(T::Title))?;
    text(&mut doc, &mut page, title, (font, 24.0), (60.0, 760.0), "Pages per year")?;
    let paragraph = element(&mut doc, Element::new(T::P))?;
    let words = format!("This file follows {level}{}.", if is_accessible { " and PDF/UA-2" } else { "" });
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
    let figure = element(&mut doc, figure)?;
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

    let paragraph = element(&mut doc, Element::new(T::P))?;
    let start = "The data are attached as pages.csv. Source code: ";
    text(&mut doc, &mut page, paragraph, (font, 11.0), (60.0, 440.0), start)?;
    let x = 60.0 + doc.measure(font, start, 11.0)?;
    let width = doc.measure(font, "the project page", 11.0)?;
    page.content().fill_rgb(0.0, 0.2, 0.6);
    let url = Target::Uri("https://github.com/BasementPilot/telchar".into());
    let link = Link::new(Rect::new(x, 436.0, x + width, 452.0), url).with_contents("Telchar project page");
    match paragraph {
        Some(paragraph) => {
            let reference = doc.add_element(Some(paragraph), T::Link)?;
            text(&mut doc, &mut page, Some(reference), (font, 11.0), (x, 440.0), "the project page")?;
            page.add_tagged_link(&mut doc, reference, link)?;
            page.content().begin_artifact(&Artifact::layout());
        }
        None => {
            text(&mut doc, &mut page, None, (font, 11.0), (x, 440.0), "the project page")?;
            page.add_link_annotation(link);
        }
    }
    page.content().fill_gray(0.5).rect(60.0, 60.0, 475.0, 0.5).fill(FillRule::NonZero);
    if is_accessible {
        page.content().end_marked_content();
    }
    doc.add_page(page)?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    for (level, is_accessible, name) in [(PdfaLevel::A3u, false, "pdfa3.pdf"), (PdfaLevel::A4f, true, "pdfa4.pdf")] {
        let bytes = build(level, is_accessible)?;
        let doc = Document::open(&bytes)?;
        assert!(doc.check().is_empty() && doc.pdfa_level() == Some(level));
        let path = std::path::Path::new(ROOT).join("examples/output").join(name);
        std::fs::write(&path, &bytes)?;
        println!("wrote {} ({} bytes)", path.display(), bytes.len());
    }
    Ok(())
}
