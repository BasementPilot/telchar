//! Text with formats in form fields and annotations (12.7.4.3):
//!
//! - `examples/output/rich-text.pdf`: rich text fields, a text box and a
//!   comment;
//! - `examples/output/rich-text-filled.pdf`: the same document after one of
//!   the fields was filled in, as an incremental update.
//!
//! `tools/verify_rich_text.py` checks them with other implementations.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Alignment, Annotation, DeviceColor, Document, DocumentBuilder, Field, FontStretch, Metadata, NoteIcon, PageBuilder,
    Paragraph, ParagraphAlign, Rect, RichText, TabAlign, TextField, TextFormat, TextStyle, Underline, VerticalAlign,
    Widget,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");

fn letter() -> RichText {
    let new = TextFormat::new;
    let text = "Lines of a paragraph are broken between words, and this one is aligned on both sides of the field. \
                Its last line is an exception.";
    let mut table = Paragraph::new().text("Item\tPieces\tPrice\nPaper\t500\t4.50\nInk\t2\t31.00");
    table = table.tab_stop(TabAlign::Right, 140.0).tab_stop(TabAlign::Decimal, 200.0);
    (table.line_height, table.above) = (Some(16.0), 6.0);
    let mut note = Paragraph::new().styled("This paragraph has margins and a smaller font.", new().size(8.0));
    (note.left, note.right, note.above) = (40.0, 40.0, 8.0);
    RichText::new()
        .with(Paragraph::new().aligned(ParagraphAlign::Center).styled("Dear reader", new().size(16.0).bold()))
        .with(
            Paragraph::new()
                .text("Text can be ")
                .styled("bold", new().bold())
                .text(", ")
                .styled("italic", new().italic())
                .text(", ")
                .styled("red", new().color(200, 0, 0))
                .text(", ")
                .styled("underlined", new().underlined(Underline::Single))
                .text(" or ")
                .styled("struck out", new().struck_out())
                .text(". Water is H")
                .styled("2", new().subscript())
                .text("O, and an area has m")
                .styled("2", new().superscript())
                .text("."),
        )
        .with(Paragraph { above: 6.0, ..Paragraph::new().aligned(ParagraphAlign::Justify).text(text) })
        .with(table)
        .with(note)
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata { title: Some("Rich text".into()), ..Metadata::default() })?;
    let font = doc.add_font(std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let style = TextStyle::new(doc.add_field_font(font)?, 11.0);
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_text(&mut doc, font, 20.0, 60.0, 770.0, "Rich text")?;

    let text = TextField { multiline: true, rich: Some(letter()), ..TextField::new(style) };
    let field = doc.add_field(Field::text("letter", text).with_description("Letter"))?;
    page.add_widget(&mut doc, field, Widget::new(Rect::new(60.0, 480.0, 420.0, 740.0)))?;

    let status = RichText::new().with(Paragraph::new().text("Status: ").styled("open", TextFormat::new().bold()));
    let text = TextField { rich: Some(status), ..TextField::new(style) };
    let field = doc.add_field(Field::text("status", text).with_description("Status"))?;
    page.add_widget(&mut doc, field, Widget::new(Rect::new(60.0, 430.0, 420.0, 455.0)))?;

    let middle = Paragraph::new().vertically(VerticalAlign::Middle).text("In the middle, ");
    let middle = middle.styled("condensed", TextFormat::new().stretched(FontStretch::Condensed)).text(" and ");
    let middle = middle.styled("expanded", TextFormat::new().stretched(FontStretch::Expanded));
    let text = TextField { multiline: true, rich: Some(RichText::new().with(middle)), ..TextField::new(style) };
    let field = doc.add_field(Field::text("middle", text).with_description("Text in the middle"))?;
    page.add_widget(&mut doc, field, Widget::new(Rect::new(60.0, 260.0, 420.0, 340.0)))?;

    let blue = TextStyle { color: DeviceColor::Rgb(0.0, 0.2, 0.6), alignment: Alignment::Right, ..style };
    let text = RichText::new()
        .with(Paragraph::new().styled("Text box", TextFormat::new().bold()))
        .with(Paragraph::new().text("Formats count ").styled("here, too", TextFormat::new().italic()).text("."));
    let text_box = Annotation::free_text(Rect::new(60.0, 360.0, 420.0, 410.0), blue, "").with_rich_contents(text);
    page.add_annotation(&mut doc, text_box)?;
    let comment = RichText::new().with(Paragraph::new().text("Is this ").styled("really", TextFormat::new().bold()));
    let comment = comment.with(Paragraph::new().text("right?"));
    page.add_annotation(&mut doc, Annotation::note(440.0, 720.0, NoteIcon::Comment).with_rich_contents(comment))?;
    doc.add_page(page)?;
    let bytes = doc.finish()?;
    std::fs::write(format!("{ROOT}examples/output/rich-text.pdf"), &bytes)?;

    let doc = Document::open(&bytes)?;
    let mut form = doc.fill_form()?;
    let done = TextFormat::new().bold().color(0, 128, 0);
    form.set_rich_text("status", &RichText::new().with(Paragraph::new().text("Status: ").styled("done", done)))?;
    std::fs::write(format!("{ROOT}examples/output/rich-text-filled.pdf"), form.finish()?)?;
    println!("wrote examples/output/rich-text.pdf and rich-text-filled.pdf");
    Ok(())
}
