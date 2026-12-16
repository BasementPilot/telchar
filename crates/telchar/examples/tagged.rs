//! Generates `examples/output/tagged.pdf`: a tagged PDF (14.8) with headings,
//! a table of contents, paragraphs, a web link, a list, a table with header
//! cells, a figure, a footnote and artifacts for running heads and feet.
//!
//! The file passes `Document::check_wtpdf`, which covers the
//! machine-checkable subset of Well-Tagged PDF. It carries no conformance
//! declaration, because that also needs human judgement. With an output path
//! as argument, the example writes a variant with both declarations there, as
//! input for a validator such as veraPDF.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::metadata::{WTPDF_ACCESSIBILITY, WTPDF_REUSE};
use telchar::document::{
    Artifact, ArtifactSubtype, Attributes, Document, DocumentBuilder, Element, ElementId, FillRule, FontId, Layout,
    Link, ListNumbering, Metadata, NoteType, OutlineItem, PageBuilder, Placement, Rect, Scope, StandardType as T,
    TableAttributes, Target, WtpdfLevel,
};

const LEFT: f64 = 60.0;

/// Draws `text` as a content item of `element` and returns its width.
#[allow(clippy::too_many_arguments)]
fn tagged(
    doc: &mut DocumentBuilder,
    page: &mut PageBuilder,
    element: ElementId,
    font: FontId,
    size: f64,
    x: f64,
    y: f64,
    text: &str,
) -> telchar::Result<f64> {
    page.begin_tag(doc, element)?;
    let width = page.draw_text(doc, font, size, x, y, text)?;
    page.end_tag();
    Ok(width)
}

/// Running head and page number: artifacts, not real content (14.8.2.2).
fn furniture(doc: &mut DocumentBuilder, page: &mut PageBuilder, font: FontId, number: usize) -> telchar::Result<()> {
    page.content().begin_artifact(&Artifact::pagination(ArtifactSubtype::Header));
    page.draw_text(doc, font, 8.0, LEFT, 800.0, "Tagged PDF with Telchar")?;
    page.content().stroke_gray(0.6).move_to(LEFT, 794.0).line_to(535.0, 794.0).stroke();
    page.content().end_marked_content();
    page.content().begin_artifact(&Artifact::pagination(ArtifactSubtype::PageNum));
    page.draw_text(doc, font, 8.0, 295.0, 40.0, &number.to_string())?;
    page.content().end_marked_content();
    Ok(())
}

fn main() -> telchar::Result<()> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let declared = std::env::args().nth(1);
    let mut doc = DocumentBuilder::new();
    let f = doc.add_font(std::fs::read(font_path)?)?;
    doc.set_metadata(&Metadata {
        title: Some("Tagged PDF with Telchar".into()),
        language: Some("en-GB".into()),
        declarations: if declared.is_some() {
            vec![WTPDF_REUSE.into(), WTPDF_ACCESSIBILITY.into()]
        } else {
            Vec::new()
        },
        ..Metadata::default()
    })?;
    doc.set_display_doc_title();

    // Children appear in the order of the add_element and begin_tag calls.
    let root = doc.add_element(None, T::Document)?;
    let title = doc.add_element(Some(root), T::Title)?;
    let toc = doc.add_element(Some(root), T::Toc)?;
    let text = doc.add_element(Some(root), Element::new(T::Sect).with_title("Text"))?;
    let data = doc.add_element(Some(root), Element::new(T::Sect).with_title("Data"))?;
    let text_heading = doc.add_element(Some(text), T::Heading(1))?;
    let data_heading = doc.add_element(Some(data), T::Heading(1))?;

    // Page 1: title and table of contents.
    let mut p = PageBuilder::new(Rect::a4());
    furniture(&mut doc, &mut p, f, 1)?;
    tagged(&mut doc, &mut p, title, f, 26.0, LEFT, 720.0, "Tagged PDF with Telchar")?;
    for (i, (label, target, page)) in [("Text", text_heading, "2"), ("Data", data_heading, "3")].into_iter().enumerate()
    {
        let y = 670.0 - i as f64 * 24.0;
        let item = doc.add_element(Some(toc), Element::new(T::Toci).with_ref(target))?;
        let reference = doc.add_element(Some(item), T::Reference)?;
        let w = tagged(&mut doc, &mut p, reference, f, 12.0, LEFT, y, label)?;
        // Dot leaders are artifacts (WTPDF 8.2.5.8).
        p.content().begin_artifact(&Artifact::layout());
        let start = LEFT + w + 6.0;
        let count = ((494.0 - start) / doc.measure(f, " .", 12.0)?) as usize;
        p.draw_text(&mut doc, f, 12.0, start, y, &" .".repeat(count))?;
        p.content().end_marked_content();
        tagged(&mut doc, &mut p, reference, f, 12.0, 500.0, y, page)?;
        let link = Link::new(Rect::new(LEFT - 2.0, y - 4.0, 510.0, y + 13.0), Target::element(target))
            .with_contents(format!("{label}, page {page}"));
        p.add_tagged_link(&mut doc, reference, link)?;
    }
    doc.add_page(p)?;

    // Page 2: paragraph with link and footnote, and a list.
    let mut p = PageBuilder::new(Rect::a4());
    furniture(&mut doc, &mut p, f, 2)?;
    tagged(&mut doc, &mut p, text_heading, f, 18.0, LEFT, 740.0, "Text")?;
    let para = doc.add_element(Some(text), T::P)?;
    let w = tagged(&mut doc, &mut p, para, f, 11.0, LEFT, 710.0, "The source code is available on ")?;
    let link = doc.add_element(Some(para), T::Link)?;
    let x = LEFT + w;
    p.content().fill_rgb(0.0, 0.2, 0.6);
    let w = tagged(&mut doc, &mut p, link, f, 11.0, x, 710.0, "the project page")?;
    p.content().fill_gray(0.0);
    let url = "https://github.com/BasementPilot/telchar";
    p.add_tagged_link(
        &mut doc,
        link,
        Link::new(Rect::new(x, 706.0, x + w, 722.0), Target::Uri(url.into())).with_contents("Telchar project page"),
    )?;
    let x = x + w;
    let w = tagged(&mut doc, &mut p, para, f, 11.0, x, 710.0, ".")?;
    let citation = doc.add_element(Some(para), T::Reference)?;
    let x = x + w;
    let w = tagged(&mut doc, &mut p, citation, f, 7.0, x, 715.0, "1")?;

    let list =
        doc.add_element(Some(text), Element::new(T::L).with_attributes(Attributes::list(ListNumbering::Decimal)))?;
    for (i, item) in ["Content is marked.", "Marks belong to elements.", "Elements form a tree."].iter().enumerate() {
        let y = 670.0 - i as f64 * 18.0;
        let li = doc.add_element(Some(list), T::Li)?;
        let label = doc.add_element(Some(li), T::Lbl)?;
        let body = doc.add_element(Some(li), T::LBody)?;
        tagged(&mut doc, &mut p, label, f, 11.0, LEFT + 10.0, y, &format!("{}.", i + 1))?;
        tagged(&mut doc, &mut p, body, f, 11.0, LEFT + 30.0, y, item)?;
    }

    let note = doc.add_element(
        Some(text),
        Element::new(T::FENote).with_ref(citation).with_attributes(Attributes::Note(NoteType::Footnote)),
    )?;
    doc.element_mut(citation)?.refs.push(note);
    let target = Link::new(Rect::new(x, 712.0, x + w + 2.0, 724.0), Target::element(note)).with_contents("Footnote 1");
    p.add_tagged_link(&mut doc, citation, target)?;
    let label = doc.add_element(Some(note), T::Lbl)?;
    let body = doc.add_element(Some(note), T::P)?;
    p.content().begin_artifact(&Artifact::layout());
    p.content().move_to(LEFT, 100.0).line_to(180.0, 100.0).stroke();
    p.content().end_marked_content();
    tagged(&mut doc, &mut p, label, f, 6.0, LEFT, 88.0, "1")?;
    tagged(&mut doc, &mut p, body, f, 8.0, LEFT + 8.0, 84.0, "Available under the terms given there.")?;
    doc.add_page(p)?;

    // Page 3: a table and a figure with caption.
    let mut p = PageBuilder::new(Rect::a4());
    furniture(&mut doc, &mut p, f, 3)?;
    tagged(&mut doc, &mut p, data_heading, f, 18.0, LEFT, 740.0, "Data")?;
    let table = doc.add_element(Some(data), T::Table)?;
    let head = doc.add_element(Some(table), T::THead)?;
    let body = doc.add_element(Some(table), T::TBody)?;
    let rows = [["Quarter", "Pages", "Images"], ["First", "120", "14"], ["Second", "180", "32"], ["Total", "346", ""]];
    for (r, row) in rows.iter().enumerate() {
        let y = 700.0 - r as f64 * 20.0;
        let tr = doc.add_element(Some(if r == 0 { head } else { body }), T::Tr)?;
        for (c, cell) in row.iter().enumerate().filter(|(_, cell)| !cell.is_empty()) {
            let element = match (r, c) {
                (0, _) => Element::new(T::Th).with_attributes(Attributes::scope(Scope::Column)),
                (_, 0) => Element::new(T::Th).with_attributes(Attributes::scope(Scope::Row)),
                (3, _) => Element::new(T::Td).with_attributes(Attributes::Table(TableAttributes {
                    col_span: Some(2),
                    ..TableAttributes::default()
                })),
                _ => Element::new(T::Td),
            };
            let cell_element = doc.add_element(Some(tr), element)?;
            tagged(&mut doc, &mut p, cell_element, f, 11.0, LEFT + 6.0 + c as f64 * 110.0, y, cell)?;
        }
        p.content().begin_artifact(&Artifact::layout());
        p.content().move_to(LEFT, y - 6.0).line_to(LEFT + 330.0, y - 6.0).stroke();
        p.content().end_marked_content();
    }
    let bbox = Rect::new(LEFT, 440.0, LEFT + 200.0, 600.0);
    let figure = doc.add_element(
        Some(data),
        Element::new(T::Figure)
            .with_alt("Bar chart: 120 pages in the first quarter, 180 in the second.")
            .with_attributes(Attributes::from(Layout {
                placement: Some(Placement::Block),
                bbox: Some(bbox),
                width: Some(200.0.into()),
                height: Some(160.0.into()),
                ..Layout::default()
            })),
    )?;
    p.begin_tag(&mut doc, figure)?;
    p.content().fill_rgb(0.2, 0.45, 0.7).rect(LEFT + 20.0, 440.0, 60.0, 106.0).fill(FillRule::NonZero);
    p.content().fill_rgb(0.85, 0.5, 0.2).rect(LEFT + 120.0, 440.0, 60.0, 160.0).fill(FillRule::NonZero);
    p.content().fill_gray(0.0);
    p.end_tag();
    let caption = doc.add_element(Some(figure), T::Caption)?;
    tagged(&mut doc, &mut p, caption, f, 10.0, LEFT, 420.0, "Figure 1: Pages per quarter")?;
    doc.add_page(p)?;

    doc.set_outline(vec![
        OutlineItem::new("Text", Target::element(text_heading)),
        OutlineItem::new("Data", Target::element(data_heading)),
    ]);
    let bytes = doc.finish()?;
    let problems = Document::open(&bytes)?.check_wtpdf(WtpdfLevel::Accessibility);
    for d in &problems {
        println!("{d}");
    }
    assert!(problems.is_empty(), "the example shall pass its own checks");
    let out = match declared {
        Some(path) => path.into(),
        None => std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/tagged.pdf"),
    };
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
