//! Moves the contents of a form and comments from one copy of a document to
//! another one with an XFDF file, the XML form of form data:
//!
//! - `examples/output/xfdf.pdf`: a form without data;
//! - `examples/output/xfdf-data.xfdf`: what somebody filled in and commented;
//! - `examples/output/xfdf-imported.pdf`: the form with these data. The file
//!   has no appearances except for the stamp, so Telchar draws the others.
//!
//! `tools/verify_xfdf.py` checks them with other implementations.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Annotation, AnnotationKind, AttachedFile, ChoiceField, ChoiceOption, DeviceColor, Document, DocumentBuilder, Fdf,
    Field, FieldSelection, FileAttachment, LineEnding, LineShape, Metadata, NoteIcon, PageBuilder, Rect, StampName,
    TextField, TextMarkup, TextStyle, Widget,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");

fn inter() -> telchar::Result<Vec<u8>> {
    Ok(std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?)
}

fn form() -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata { title: Some("Review".into()), ..Metadata::default() })?;
    let font = doc.add_font(inter()?)?;
    let style = TextStyle::new(doc.add_field_font(font)?, 11.0);
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_text(&mut doc, font, 20.0, 60.0, 770.0, "Review of the plan")?;
    page.draw_text(&mut doc, font, 10.0, 60.0, 620.0, "The bridge has a length of twelve metres.")?;
    page.draw_text(&mut doc, font, 10.0, 60.0, 600.0, "It carries two lanes and a footpath.")?;
    let results = [("Accepted", "ok"), ("Rejected", "no")].map(|(text, code)| ChoiceOption::exporting(text, code));
    let fields = [
        ("Name", 20.0, Field::text("reviewer.name", TextField::new(style))),
        ("Result", 20.0, Field::choice("result", ChoiceField::combo_box(style, results.to_vec()))),
        ("Send a copy", 16.0, Field::check_box("copy", false)),
    ];
    let mut top = 740.0;
    for (label, height, field) in fields {
        let field = doc.add_field(field.with_description(label))?;
        page.draw_text(&mut doc, font, 10.0, 60.0, top - 13.0, label)?;
        let width = if height == 16.0 { 16.0 } else { 260.0 };
        let widget = Widget::new(Rect::new(170.0, top - height, 170.0 + width, top));
        page.add_widget(&mut doc, field, widget.with_background(DeviceColor::Rgb(0.94, 0.96, 1.0)))?;
        top -= height + 12.0;
    }
    doc.add_page(page)?;
    doc.finish()
}

/// One annotation of each kind that reviewers use.
fn comment(bytes: &[u8]) -> telchar::Result<Vec<u8>> {
    let doc = Document::open(bytes)?;
    let mut comments = doc.annotate()?;
    let font = comments.builder().add_font(inter()?)?;
    let field_font = comments.builder().add_field_font(font)?;
    let plan = AttachedFile::embedded("plan.txt", "length 12 m\nlanes 2\n".repeat(20)).with_media_type("text/plain");
    let plan = comments.builder().add_file(&plan)?;
    let blue = DeviceColor::Rgb(0.1, 0.3, 0.8);
    let question = Annotation::markup(TextMarkup::Highlight, [Rect::new(60.0, 617.0, 256.0, 629.0)])
        .with_author("Zoë")
        .with_name("question")
        .with_contents("Is that <12 m> & enough?")
        .with_popup(Rect::new(380.0, 560.0, 560.0, 640.0), false);
    let question = comments.add(0, question)?;
    let arrow = LineShape {
        start: (300.0, 500.0),
        end: (420.0, 560.0),
        endings: (LineEnding::Circle, LineEnding::ClosedArrow),
        interior: Some(blue),
        leaders: None,
        caption: None,
        dimension: false,
    };
    let style = TextStyle { color: blue, ..TextStyle::new(field_font, 11.0) };
    let annotations = [
        Annotation::note(265.0, 632.0, NoteIcon::Comment)
            .with_contents("Yes.")
            .with_author("Ada")
            .in_reply_to(question),
        Annotation::markup(TextMarkup::Underline, [Rect::new(60.0, 597.0, 170.0, 609.0)]),
        Annotation::markup(TextMarkup::StrikeOut, [Rect::new(175.0, 597.0, 225.0, 609.0)]),
        Annotation::free_text(Rect::new(60.0, 520.0, 200.0, 560.0), style, "Please add the drawing."),
        Annotation::new(AnnotationKind::Line(arrow)).with_color(blue),
        Annotation::rectangle(Rect::new(60.0, 440.0, 160.0, 490.0)).with_line_width(2.0).with_dash(6.0, 3.0),
        Annotation::ellipse(Rect::new(180.0, 440.0, 280.0, 490.0)).with_opacity(0.5),
        Annotation::polygon(vec![(300.0, 440.0), (400.0, 440.0), (350.0, 490.0)]),
        Annotation::poly_line(vec![(420.0, 440.0), (450.0, 490.0), (480.0, 440.0), (510.0, 490.0)]),
        Annotation::ink(vec![vec![(60.0, 400.0), (90.0, 420.0), (120.0, 400.0)], vec![(130.0, 400.0), (150.0, 420.0)]]),
        Annotation::caret(Rect::new(180.0, 400.0, 200.0, 415.0)),
        Annotation::stamp(Rect::new(400.0, 740.0, 540.0, 785.0), StampName::Approved, font),
        Annotation::new(AnnotationKind::File(FileAttachment::new(Rect::new(300.0, 400.0, 320.0, 420.0), plan))),
    ];
    for annotation in annotations {
        comments.add(0, annotation)?;
    }
    comments.finish()
}

fn main() -> telchar::Result<()> {
    let empty = form()?;
    std::fs::write(format!("{ROOT}examples/output/xfdf.pdf"), &empty)?;

    // Somebody fills in their copy and comments it.
    let copy = Document::open(&empty)?;
    let mut form = copy.fill_form()?;
    form.set_text("reviewer.name", "Zoë Müller")?.select("result", &["Accepted"])?.set_checked("copy", true)?;
    let copy = comment(&form.finish()?)?;

    // The data without the document.
    let copy = Document::open(&copy)?;
    let mut data = copy.export_fields(&FieldSelection::All)?.with_source("xfdf.pdf");
    copy.export_annotations(&mut data, |_, _| true)?;
    let file = data.write_xfdf()?;
    assert!(file.left_out.is_empty());
    std::fs::write(format!("{ROOT}examples/output/xfdf-data.xfdf"), &file.bytes)?;

    // Somebody else has the document and gets the data.
    let data = Fdf::parse_xfdf(&file.bytes)?;
    let target = Document::open(&empty)?;
    assert_eq!(data.is_from(&target), Some(true));
    let mut form = target.fill_form()?;
    form.import(&data)?;
    let filled = form.finish()?;
    let filled = Document::open(&filled)?;
    let mut comments = filled.annotate()?;
    let font = comments.builder().add_font(inter()?)?;
    comments.set_text_font(font);
    let report = comments.import(&data)?;
    assert!(report.undrawn.is_empty());
    let result = comments.finish()?;
    assert!(Document::open(&result)?.check().is_empty());
    std::fs::write(format!("{ROOT}examples/output/xfdf-imported.pdf"), &result)?;
    println!("wrote examples/output/xfdf.pdf, xfdf-data.xfdf and xfdf-imported.pdf");
    Ok(())
}
