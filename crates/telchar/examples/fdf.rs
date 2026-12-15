//! Moves the contents of a form and comments from one copy of a document to
//! another one with an FDF file (12.7.8):
//!
//! - `examples/output/fdf.pdf`: an empty order form;
//! - `examples/output/fdf-data.fdf`: what somebody filled in and commented in
//!   their copy, without the document;
//! - `examples/output/fdf-imported.pdf`: the empty form with these data,
//!   appended as incremental updates.
//!
//! `tools/verify_fdf.py` checks them with other implementations.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Annotation, ChoiceField, ChoiceKind, ChoiceOption, DeviceColor, Document, DocumentBuilder, Fdf, Field,
    FieldSelection, Metadata, NoteIcon, PageBuilder, Quad, Rect, TextField, TextMarkup, TextStyle, Widget,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");

fn form() -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata { title: Some("Order form".into()), ..Metadata::default() })?;
    let font = doc.add_font(std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let style = TextStyle::new(doc.add_field_font(font)?, 11.0);
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_text(&mut doc, font, 20.0, 60.0, 770.0, "Order form")?;
    page.draw_text(&mut doc, font, 10.0, 60.0, 745.0, "Delivery takes three days.")?;

    let sizes =
        [("Small", "S"), ("Medium", "M"), ("Large", "L")].map(|(text, code)| ChoiceOption::exporting(text, code));
    let mut extras = ChoiceField::list_box(style, ["Gift wrap", "Card", "Express"].map(ChoiceOption::new).to_vec());
    extras.kind = ChoiceKind::ListBox { multi_select: true, top: 0 };
    let fields = [
        ("Name", 20.0, Field::text("customer.name", TextField::new(style))),
        ("City", 20.0, Field::text("customer.city", TextField::new(style))),
        ("Size", 20.0, Field::choice("size", ChoiceField::combo_box(style, sizes.to_vec()))),
        ("Extras", 50.0, Field::choice("extras", extras)),
        ("Invoice by mail", 16.0, Field::check_box("invoice", false)),
        ("Notes", 60.0, Field::text("notes", TextField { multiline: true, ..TextField::new(style) })),
    ];
    let mut top = 700.0;
    for (label, height, field) in fields {
        let field = doc.add_field(field.with_description(label))?;
        page.draw_text(&mut doc, font, 10.0, 60.0, top - 13.0, label)?;
        let width = if height == 16.0 { 16.0 } else { 260.0 };
        let widget = Widget::new(Rect::new(170.0, top - height, 170.0 + width, top));
        page.add_widget(&mut doc, field, widget.with_background(DeviceColor::Rgb(0.94, 0.96, 1.0)))?;
        top -= height + 16.0;
    }
    doc.add_page(page)?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    let empty = form()?;
    std::fs::write(format!("{ROOT}examples/output/fdf.pdf"), &empty)?;

    // Somebody fills in their copy and comments it.
    let copy = Document::open(&empty)?;
    let mut form = copy.fill_form()?;
    form.set_text("customer.name", "Zoë Müller")?.set_text("customer.city", "Köln")?;
    form.select("size", &["Medium"])?.select("extras", &["Gift wrap", "Express"])?;
    form.set_checked("invoice", true)?.set_text("notes", "Please ring twice.\nThe bell is quiet.")?;
    let copy = form.finish()?;
    let copy = Document::open(&copy)?;
    let mut comments = copy.annotate()?;
    let quad = Quad::from(Rect::new(59.0, 742.0, 190.0, 756.0));
    let question = Annotation::markup(TextMarkup::Highlight, vec![quad])
        .with_color(DeviceColor::Rgb(1.0, 0.9, 0.3))
        .with_contents("Also abroad?")
        .with_author("Zoë");
    let question = comments.add(0, question)?;
    comments.add(0, Annotation::note(200.0, 758.0, NoteIcon::Comment).with_contents("Yes.").in_reply_to(question))?;
    let copy = comments.finish()?;

    // The data without the document.
    let copy = Document::open(&copy)?;
    let mut data = copy.export_fields(&FieldSelection::All)?.with_source("fdf.pdf");
    copy.export_annotations(&mut data, |_, _| true)?;
    let data = data.write()?;
    std::fs::write(format!("{ROOT}examples/output/fdf-data.fdf"), &data)?;

    // The other side has the empty form, and puts the data into it.
    let data = Fdf::parse(&data)?;
    let original = Document::open(&empty)?;
    assert_eq!(data.is_from(&original), Some(true));
    let mut form = original.fill_form()?;
    let report = form.import(&data)?;
    assert!(report.unknown.is_empty() && report.ignored.is_empty());
    let filled = form.finish()?;
    let filled = Document::open(&filled)?;
    let mut annotator = filled.annotate()?;
    assert_eq!(annotator.import(&data)?.added.len(), 2);
    let result = annotator.finish()?;
    assert_eq!(Document::open(&result)?.check(), []);
    std::fs::write(format!("{ROOT}examples/output/fdf-imported.pdf"), result)?;
    Ok(())
}
