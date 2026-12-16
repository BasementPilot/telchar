//! Generates a tagged registration form with every type of field (12.7), and
//! fills it in:
//!
//! - `examples/output/form.pdf`: the empty form;
//! - `examples/output/form-filled.pdf`: the same with values, appended as an
//!   incremental update.
//!
//! `tools/verify_forms.py` checks them with other implementations. With an
//! output path as argument, the example writes a variant of the empty form
//! with WTPDF declarations there, as input for a validator such as veraPDF.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::metadata::{WTPDF_ACCESSIBILITY, WTPDF_REUSE};
use telchar::document::{
    Action, Alignment, BorderStyle, ChoiceField, ChoiceKind, ChoiceOption, DeviceColor, Document, DocumentBuilder,
    ElementId, Field, FieldId, FieldSelection, FontId, Mark, Metadata, PageBuilder, Rect, StandardType as T,
    SubmitFormat, SubmitOptions, TextField, TextStyle, Widget, WtpdfLevel,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
const LEFT: f64 = 60.0;
const FIELDS: f64 = 190.0;
const BLUE: DeviceColor = DeviceColor::Rgb(0.1, 0.3, 0.6);
const PALE: DeviceColor = DeviceColor::Rgb(0.94, 0.96, 1.0);

struct Form {
    doc: DocumentBuilder,
    page: PageBuilder,
    font: FontId,
    root: ElementId,
}

impl Form {
    fn text(&mut self, parent: ElementId, kind: T, size: f64, x: f64, y: f64, text: &str) -> telchar::Result<()> {
        let element = self.doc.add_element(Some(parent), kind)?;
        self.page.begin_tag(&mut self.doc, element)?;
        self.page.draw_text(&mut self.doc, self.font, size, x, y, text)?;
        self.page.end_tag();
        Ok(())
    }

    /// A widget and its label, which belong to one `Form` element.
    fn labelled(
        &mut self,
        parent: ElementId,
        label: &str,
        x: f64,
        y: f64,
        field: FieldId,
        widget: Widget,
    ) -> telchar::Result<()> {
        let element = self.doc.add_element(Some(parent), T::Form)?;
        self.text(element, T::Lbl, 10.0, x, y, label)?;
        self.page.add_tagged_widget(&mut self.doc, element, field, widget)?;
        Ok(())
    }

    /// A line with a label on the left and a field on the right.
    fn row(&mut self, label: &str, y: f64, height: f64, field: Field) -> telchar::Result<()> {
        let field = self.doc.add_field(field.with_description(label))?;
        let widget = input(Rect::new(FIELDS, y, 535.0, y + height));
        self.labelled(self.root, label, LEFT, y + height - 13.0, field, widget)
    }
}

/// The look of all fields for text.
fn input(rect: Rect) -> Widget {
    Widget::new(rect).with_background(PALE).with_border(Some(BLUE), 0.75, BorderStyle::Solid)
}

fn build(declare: bool) -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    // The characters of Western European languages, for typing.
    let field_font = doc.add_field_font(font)?;
    doc.set_metadata(&Metadata {
        title: Some("Registration".into()),
        language: Some("en-GB".into()),
        declarations: if declare { vec![WTPDF_REUSE.into(), WTPDF_ACCESSIBILITY.into()] } else { Vec::new() },
        ..Metadata::default()
    })?;
    doc.set_display_doc_title();
    let root = doc.add_element(None, T::Document)?;
    let mut form = Form { doc, page: PageBuilder::new(Rect::a4()), font, root };
    form.text(root, T::Heading(1), 22.0, LEFT, 760.0, "Registration")?;
    form.text(root, T::P, 10.0, LEFT, 735.0, "This form has a field of every type that PDF knows.")?;

    let style = TextStyle::new(field_font, 11.0);
    form.row("Name", 690.0, 20.0, Field::text("person.name", TextField::new(style)))?;
    // Size 0: the text becomes smaller if it is too long.
    let city = TextField::new(TextStyle { size: 0.0, color: BLUE, ..style });
    form.row("City", 660.0, 20.0, Field::text("person.address.city", city))?;
    let postcode = TextField { comb: true, max_length: Some(5), ..TextField::new(style) };
    form.row("Postcode", 630.0, 20.0, Field::text("person.address.postcode", postcode))?;

    let countries = vec![
        ChoiceOption::exporting("Switzerland", "CH"),
        ChoiceOption::exporting("Austria", "AT"),
        ChoiceOption::exporting("Germany", "DE"),
    ];
    let country = ChoiceField { sort: true, ..ChoiceField::combo_box(style, countries) };
    form.row("Country", 600.0, 20.0, Field::choice("person.address.country", country))?;

    let days = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday"].map(ChoiceOption::new).to_vec();
    let mut days = ChoiceField::list_box(style, days);
    days.kind = ChoiceKind::ListBox { multi_select: true, top: 0 };
    form.row("Days", 515.0, 72.0, Field::choice("days", days))?;

    let notes = TextField { multiline: true, value: "None.".into(), default: "None.".into(), ..TextField::new(style) };
    form.row("Notes", 435.0, 65.0, Field::text("notes", notes))?;
    let amount = TextField::new(TextStyle { alignment: Alignment::Right, ..style });
    let amount = Field { required: true, ..Field::text("amount", amount) };
    form.row("Amount in euros", 405.0, 20.0, amount)?;

    // Radio buttons: one field, a group of widgets with a label each.
    let ticket = form.doc.add_field(Field::radio("ticket", Some("day")).with_description("Ticket"))?;
    let group = form.doc.add_element(Some(root), T::Sect)?;
    form.text(group, T::Lbl, 10.0, LEFT, 377.0, "Ticket")?;
    for (i, (option, label)) in [("day", "Day"), ("week", "Week"), ("month", "Month")].into_iter().enumerate() {
        let x = FIELDS + 90.0 * i as f64;
        let widget = input(Rect::new(x, 374.0, x + 14.0, 388.0)).with_option(option).with_mark(Mark::Circle, BLUE);
        form.labelled(group, label, x + 20.0, 377.0, ticket, widget)?;
    }
    let news = form.doc.add_field(Field::check_box("news", false).with_description("Newsletter"))?;
    let widget = input(Rect::new(FIELDS, 344.0, FIELDS + 14.0, 358.0)).with_mark(Mark::Check, BLUE);
    form.labelled(root, "Send me the newsletter", FIELDS + 20.0, 347.0, news, widget)?;

    let submit = Action::Submit {
        url: "https://example.com/register".into(),
        fields: FieldSelection::All,
        format: SubmitFormat::Fdf,
        options: SubmitOptions::default(),
    };
    let buttons = [("submit", "Send", submit, FIELDS), ("reset", "Clear", Action::Reset(FieldSelection::All), 290.0)];
    for (name, caption, action, x) in buttons {
        let button = form.doc.add_field(Field::button(name, style, caption, Some(action)))?;
        let element = form.doc.add_element(Some(root), T::Form)?;
        let widget = Widget::new(Rect::new(x, 295.0, x + 80.0, 317.0))
            .with_background(DeviceColor::Gray(0.85))
            .with_border(Some(DeviceColor::Gray(0.4)), 1.0, BorderStyle::Beveled)
            .with_contents(format!("{caption} the form"));
        form.page.add_tagged_widget(&mut form.doc, element, button, widget)?;
    }

    let element = form.doc.add_element(Some(root), T::Form)?;
    form.text(element, T::Lbl, 10.0, LEFT, 250.0, "Signature")?;
    let rect = Rect::new(FIELDS, 220.0, 400.0, 270.0);
    form.page.add_tagged_signature_field(&mut form.doc, element, "signature", rect, None, None)?;

    let Form { mut doc, page, .. } = form;
    doc.add_page(page)?;
    doc.finish()
}

fn check(bytes: &[u8]) -> telchar::Result<()> {
    let problems = Document::open(bytes)?.check_wtpdf(WtpdfLevel::Accessibility);
    assert!(problems.is_empty(), "{problems:?}");
    Ok(())
}

fn main() -> telchar::Result<()> {
    if let Some(path) = std::env::args().nth(1) {
        std::fs::write(&path, build(true)?)?;
        println!("wrote {path}");
        return Ok(());
    }
    let bytes = build(false)?;
    check(&bytes)?;

    let document = Document::open(&bytes)?;
    let mut form = document.fill_form()?;
    form.set_text("person.name", "Zoë Müller")?
        .set_text("person.address.city", "Llanfairpwllgwyngyllgogerychwyrndrobwllllantysiliogogogoch, Anglesey")?
        .set_text("person.address.postcode", "80331")?
        .select("person.address.country", &["Germany"])?
        .select("days", &["Tuesday", "Friday"])?
        .set_text("notes", "Vegetarian.\nArrives on the evening before, by train, and needs a place for a bicycle.")?
        .set_text("amount", "1,234.50")?
        .select("ticket", &["week"])?
        .set_checked("news", true)?;
    let filled = form.finish()?;
    check(&filled)?;

    let folder = format!("{ROOT}examples/output");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(format!("{folder}/form.pdf"), &bytes)?;
    std::fs::write(format!("{folder}/form-filled.pdf"), &filled)?;
    println!("wrote examples/output/form.pdf and form-filled.pdf");
    Ok(())
}
