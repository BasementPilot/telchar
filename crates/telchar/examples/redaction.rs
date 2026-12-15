//! Removing content for good (12.5.6.23):
//!
//! - `examples/output/redaction-marked.pdf`: a letter with marks on a name,
//!   a part of a photo, an account number, a drawing and a form field;
//! - `examples/output/redaction.pdf`: the new file, in which the marked
//!   content no longer exists.
//!
//! `tools/verify_redaction.py` looks for traces with other implementations.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Alignment, Annotation, AnnotationKind, Destination, DeviceColor, Document, DocumentBuilder, Element, Field,
    FillRule, FormBuilder, ImageSource, Matrix, Metadata, OutlineItem, Overlay, PageBuilder, Quad, Rect,
    RedactionOptions, ResourceKind, SpanProperties, StandardType, Target, TextField, TextStyle, View, Widget,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");

fn main() {
    let font = std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf")).unwrap();
    let mut doc = DocumentBuilder::new();
    let title = Some("Letter with redactions".into());
    doc.set_metadata(&Metadata { title, language: Some("en".into()), ..Metadata::default() }).unwrap();
    let font = doc.add_font(font).unwrap();
    let field_font = doc.add_field_font(font).unwrap();
    let mut page = PageBuilder::new(Rect::a5());

    // A letterhead as form XObject.
    let mut head = FormBuilder::new(Rect::from_size(380.0, 40.0));
    head.content().fill_rgb(0.1, 0.3, 0.5).rect(0.0, 0.0, 380.0, 2.0).fill(FillRule::NonZero);
    let text = doc.shape(font, "Witness protection office").unwrap();
    let name = head.resources().add(ResourceKind::Font, doc.font_object(font).unwrap());
    head.content().fill_gray(0.0).begin_text().font(&name, 16.0).move_text(0.0, 14.0).show(&text).end_text();
    let head = doc.add_form(head).unwrap();
    let name = page.add_xobject(head);
    page.content().save().transform(Matrix::translate(20.0, 540.0)).draw_xobject(&name).restore();

    // Text with a structure that repeats it.
    let root = doc.add_element(None, Element::new(StandardType::Document)).unwrap();
    let mut y = 500.0;
    let mut marks = Vec::new();
    for (line, secret) in [
        ("Dear Ms Adelheid Quandt,", "Adelheid Quandt"),
        ("your new address is Lindenweg 7 in Husum.", "Lindenweg 7 in Husum"),
        ("Please do not tell anyone about it.", ""),
    ] {
        let paragraph = Element::new(StandardType::P).with_actual_text(line);
        let paragraph = doc.add_element(Some(root), paragraph).unwrap();
        page.begin_tag(&mut doc, paragraph).unwrap();
        page.content().begin_span(&SpanProperties { actual_text: Some(line.into()), ..SpanProperties::default() });
        page.draw_text(&mut doc, font, 12.0, 20.0, y, line).unwrap();
        page.content().end_marked_content();
        page.end_tag();
        if let Some((before, _)) = line.split_once(secret).filter(|_| !secret.is_empty()) {
            let x = 20.0 + doc.measure(font, before, 12.0).unwrap();
            marks.push(Rect::new(x, y - 3.0, x + doc.measure(font, secret, 12.0).unwrap(), y + 11.0));
        }
        y -= 20.0;
    }

    // A photo of which a part is marked, and a drawing.
    let photo = std::fs::read(format!("{ROOT}tests/fixtures/images/rgb8.png")).unwrap();
    let photo = doc.add_image(&ImageSource::from_bytes(&photo).unwrap()).unwrap();
    page.draw_image(photo, 20.0, 280.0, 160.0, 120.0);
    page.content().stroke_rgb(0.7, 0.1, 0.1).line_width(3.0).ellipse(300.0, 340.0, 60.0, 50.0).stroke();
    page.content().fill_rgb(0.9, 0.8, 0.3).rect(280.0, 320.0, 60.0, 60.0).fill(FillRule::NonZero);

    // A form field.
    let account = TextField { value: "DE00 1234 5678".into(), ..TextField::new(TextStyle::new(field_font, 12.0)) };
    let account = doc.add_field(Field::text("account", account)).unwrap();
    let account_area = Rect::new(20.0, 230.0, 180.0, 250.0);
    page.add_widget(&mut doc, account, Widget::new(account_area)).unwrap();

    // The marks: black, with a reason, and filled with repeated text.
    page.add_annotation(&mut doc, Annotation::redaction(marks)).unwrap();
    let mut mark = |area: Rect, interior, text: &str, repeat, size| {
        let style = TextStyle { color: DeviceColor::Rgb(0.6, 0.0, 0.0), ..TextStyle::new(field_font, size) };
        let style = TextStyle { alignment: Alignment::Center, ..style };
        let overlay = Some(Overlay { text: text.into(), style, repeat });
        let kind = AnnotationKind::Redaction { areas: vec![Quad::from(area)], interior, overlay, form: None };
        page.add_annotation(&mut doc, Annotation::new(kind)).unwrap();
    };
    mark(Rect::new(60.0, 310.0, 120.0, 370.0), Some([0.9; 3]), "private", false, 0.0);
    mark(Rect::new(300.0, 350.0, 390.0, 400.0), None, "removed", true, 7.0);
    mark(account_area, Some([0.0; 3]), "", false, 10.0);

    let top = Target::Destination(Destination { page: 0, view: View::Fit });
    // This title is not marked. The report lists it.
    doc.set_outline(vec![OutlineItem::new("Letter to Adelheid Quandt", top)]);
    doc.add_page(page).unwrap();
    let marked = doc.finish().unwrap();
    std::fs::write(format!("{ROOT}examples/output/redaction-marked.pdf"), &marked).unwrap();

    let read = Document::open(&marked).unwrap();
    assert!(read.check().is_empty(), "{:?}", read.check());
    let redacted = read.apply_redactions(&RedactionOptions::new()).unwrap();
    println!("{:#?}", redacted.report);
    let read = Document::open(&redacted.pdf).unwrap();
    assert!(read.check().is_empty(), "{:?}", read.check());
    std::fs::write(format!("{ROOT}examples/output/redaction.pdf"), &redacted.pdf).unwrap();
}
