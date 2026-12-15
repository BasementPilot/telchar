//! Generates `examples/output/navigation.pdf`: a small book with a linked
//! table of contents, bookmarks (outline), named destinations, page labels
//! (roman front matter, arabic body, appendix "A-") and a URI link.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Destination, DocumentBuilder, LabelStyle, OutlineItem, PageBuilder, PageLabel, Rect, Target, View,
};

fn main() -> telchar::Result<()> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(font_path)?)?;
    let size = Rect::a5();
    let top = |p: usize| Target::Destination(Destination::page_top(p, size.height()));
    let chapters = [("Introduction", 2), ("Syntax", 3), ("File structure", 4), ("Appendix: Tables", 5)];

    // Page 0: title (label "i").
    let mut p = PageBuilder::new(size);
    p.draw_text(&mut doc, inter, 24.0, 50.0, 450.0, "The Telchar Book")?;
    doc.add_page(p)?;
    // Page 1: contents with links (label "ii").
    let mut p = PageBuilder::new(size);
    p.draw_text(&mut doc, inter, 18.0, 50.0, 520.0, "Contents")?;
    for (i, (title, page)) in chapters.iter().enumerate() {
        let y = 480.0 - i as f64 * 28.0;
        let w = p.draw_text(&mut doc, inter, 12.0, 50.0, y, title)?;
        p.add_link(Rect::new(48.0, y - 4.0, 52.0 + w, y + 12.0), top(*page));
    }
    let url = "https://github.com/BasementPilot/telchar";
    let w = p.draw_text(&mut doc, inter, 10.0, 50.0, 300.0, url)?;
    p.add_link(Rect::new(48.0, 296.0, 52.0 + w, 312.0), Target::Uri(url.into()));
    doc.add_page(p)?;
    // Chapters (labels 1, 2, 3, then A-1).
    for (title, _) in &chapters {
        let mut p = PageBuilder::new(size);
        p.draw_text(&mut doc, inter, 18.0, 50.0, 520.0, title)?;
        let w = p.draw_text(&mut doc, inter, 10.0, 50.0, 60.0, "Back to contents")?;
        p.add_link(Rect::new(48.0, 56.0, 52.0 + w, 72.0), Target::Named("contents".into()));
        doc.add_page(p)?;
    }
    doc.add_named_destination("contents", Destination { page: 1, view: View::Fit });
    let mut body = OutlineItem::new("Chapters", top(2));
    for (title, page) in &chapters[..3] {
        body = body.with_child(OutlineItem::new(*title, top(*page)));
    }
    let mut appendix = OutlineItem::new("Appendix", top(5)).with_child(OutlineItem::new("Tables", top(5)));
    appendix.open = false;
    doc.set_outline(vec![
        OutlineItem::new("Title page", top(0)),
        OutlineItem::new("Contents", Target::Named("contents".into())),
        body,
        appendix,
    ]);
    doc.add_page_labels(0, PageLabel { style: Some(LabelStyle::LowerRoman), prefix: None, start: 1 });
    doc.add_page_labels(2, PageLabel { style: Some(LabelStyle::Decimal), prefix: None, start: 1 });
    doc.add_page_labels(5, PageLabel { style: Some(LabelStyle::Decimal), prefix: Some("A-".into()), start: 1 });
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/navigation.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
