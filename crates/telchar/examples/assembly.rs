//! Generates `examples/output/assembled.pdf` from the pages of two other
//! documents, which the example makes itself: a tagged price list with links,
//! an outline, page labels and a layer, and an order form.
//!
//! The last page of the price list comes first, the second one is left out,
//! and the order form follows below an outline item of its own. Then the
//! example looks for a word in the text of the new file and highlights it.
//! `tools/verify_assembly.py` compares the pages with other implementations.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Annotation, Artifact, Destination, DeviceColor, Document, DocumentAssembly, DocumentBuilder, Field, LabelStyle,
    Layer, Metadata, OutlineItem, PageBuilder, PageLabel, PageSelection, Rect, StandardType as T, Target, TextField,
    TextMarkup, TextStyle, Widget,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");

fn price_list(font: &[u8]) -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(font.to_vec())?;
    doc.set_metadata(&Metadata {
        title: Some("Prices".into()),
        language: Some("en-GB".into()),
        ..Metadata::default()
    })?;
    let root = doc.add_element(None, T::Document)?;
    let guides = doc.add_layer(Layer::new("Guides"))?;
    let size = Rect::a5();
    let top = |page: usize| Target::Destination(Destination::page_top(page, size.height()));
    let contents = [
        ("Paper", [("Copy paper, 500 sheets", "4.20"), ("Photo paper, 50 sheets", "12.90")]),
        ("Ink", [("Black ink", "18.00"), ("Coloured inks", "39.50")]),
        ("Services", [("Binding", "6.00"), ("Delivery", "4.90")]),
    ];
    for (number, (title, items)) in contents.iter().enumerate() {
        let mut page = PageBuilder::new(size);
        page.content().begin_artifact(&Artifact::layout());
        page.begin_layer(guides).content().stroke_gray(0.85).move_to(50.0, 505.0).line_to(370.0, 505.0).stroke();
        page.end_layer().content().end_marked_content();
        let heading = doc.add_element(Some(root), T::Heading(1))?;
        page.begin_tag(&mut doc, heading)?;
        page.draw_text(&mut doc, font, 22.0, 50.0, 515.0, title)?;
        page.end_tag();
        let table = doc.add_element(Some(root), T::Table)?;
        for (line, (name, price)) in items.iter().enumerate() {
            let y = 470.0 - 24.0 * line as f64;
            let row = doc.add_element(Some(table), T::Tr)?;
            for (x, text) in [(50.0, name), (330.0, price)] {
                let cell = doc.add_element(Some(row), T::Td)?;
                page.begin_tag(&mut doc, cell)?;
                page.draw_text(&mut doc, font, 12.0, x, y, text)?;
                page.end_tag();
            }
        }
        // To the next page, and from the last one to the first.
        let next = (number + 1) % contents.len();
        let paragraph = doc.add_element(Some(root), T::P)?;
        let link = doc.add_element(Some(paragraph), T::Link)?;
        page.begin_tag(&mut doc, link)?;
        let text = format!("See also: {}", contents[next].0);
        let width = page.draw_text(&mut doc, font, 10.0, 50.0, 60.0, &text)?;
        page.end_tag();
        let area = Rect::new(48.0, 56.0, 52.0 + width, 72.0);
        page.add_tagged_link(&mut doc, link, telchar::document::Link::new(area, top(next)).with_contents(text))?;
        doc.add_page(page)?;
    }
    doc.set_outline(contents.iter().enumerate().map(|(i, (title, _))| OutlineItem::new(*title, top(i))).collect());
    doc.add_page_labels(0, PageLabel { style: Some(LabelStyle::Decimal), prefix: Some("P-".into()), start: 1 });
    doc.finish()
}

fn order_form(font: &[u8]) -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(font.to_vec())?;
    doc.set_metadata(&Metadata { title: Some("Order".into()), language: Some("en-GB".into()), ..Metadata::default() })?;
    let root = doc.add_element(None, T::Document)?;
    let mut page = PageBuilder::new(Rect::a5());
    let heading = doc.add_element(Some(root), T::Heading(1))?;
    page.begin_tag(&mut doc, heading)?;
    page.draw_text(&mut doc, font, 22.0, 50.0, 515.0, "Order")?;
    page.end_tag();
    let entry = doc.add_field_font(font)?;
    for (i, label) in ["Name", "Delivery address"].into_iter().enumerate() {
        let y = 450.0 - 50.0 * i as f64;
        let element = doc.add_element(Some(root), T::Form)?;
        let name = doc.add_element(Some(element), T::Lbl)?;
        page.begin_tag(&mut doc, name)?;
        page.draw_text(&mut doc, font, 10.0, 50.0, y + 24.0, label)?;
        page.end_tag();
        let field =
            doc.add_field(Field::text(label, TextField::new(TextStyle::new(entry, 11.0))).with_description(label))?;
        page.add_tagged_widget(&mut doc, element, field, Widget::new(Rect::new(50.0, y, 370.0, y + 20.0)))?;
    }
    doc.add_page(page)?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    let font = std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?;
    let (prices, order) = (price_list(&font)?, order_form(&font)?);

    let mut assembly = DocumentAssembly::new();
    assembly.append(&Document::open(&prices)?, &PageSelection::pages([2, 0]))?;
    assembly.append(&Document::open(&order)?, &PageSelection::all().with_title("Order form"))?;
    assembly.set_metadata(Metadata {
        title: Some("Order with prices".into()),
        language: Some("en-GB".into()),
        ..Metadata::default()
    });
    let assembled = assembly.finish()?;
    assembled.notes.iter().for_each(|note| println!("note: {note}"));

    // The word is on the first and on the last page.
    let doc = Document::open(&assembled.pdf)?;
    let pages = doc.pages()?;
    let mut annotator = doc.annotate()?;
    let mut count = 0;
    for (index, page) in pages.iter().enumerate() {
        for lines in doc.page_text(page)?.find("delivery", true) {
            let mark = Annotation::markup(TextMarkup::Highlight, lines)
                .with_contents("Delivery")
                .with_color(DeviceColor::Rgb(1.0, 0.9, 0.2));
            annotator.add(index, mark)?;
            count += 1;
        }
    }
    assert_eq!(count, 2);
    let pdf = annotator.finish()?;

    let read = Document::open(&pdf)?;
    assert_eq!(read.check(), []);
    let labels = read.page_labels()?.unwrap_or_default();
    assert_eq!(labels, ["P-3", "P-1", "1"]);
    let out = format!("{ROOT}examples/output/assembled.pdf");
    std::fs::write(&out, &pdf)?;
    println!("wrote {out} ({} bytes)", pdf.len());
    Ok(())
}
