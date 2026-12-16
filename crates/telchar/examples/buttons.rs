//! Push-buttons with icons, and what widgets show while the cursor is over
//! them or while they are pressed (12.5.6.19, 12.7.5.2.2):
//!
//! - `examples/output/buttons.pdf`: buttons with their icon and caption in
//!   all arrangements, a check box with three looks, and fields;
//! - `examples/output/buttons-data.fdf`: form data with the icon of one
//!   button, a named page as the icon of another, options of a choice field,
//!   and the incremental updates of a copy that was filled in;
//! - `examples/output/buttons-imported.pdf`: the document with these data.
//!
//! `tools/verify_buttons.py` checks them with other implementations.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Action, BorderStyle, CaptionPosition, ChoiceField, ChoiceOption, DeviceColor, Document, DocumentBuilder, Fdf,
    FdfAppearance, FdfField, Field, FieldKind, FieldSelection, FillRule, FormBuilder, IconFit, IconScaling, Metadata,
    PageBuilder, PushButton, Rect, SubmitCharset, SubmitFormat, SubmitOptions, TextField, TextStyle, Widget,
    WidgetLook,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
const ORANGE: [f64; 3] = [0.9, 0.5, 0.0];
const GREEN: [f64; 3] = [0.0, 0.6, 0.2];
const BLUE: [f64; 3] = [0.0, 0.2, 0.8];

/// An arrow of 20 x 10 points that fills its box.
fn arrow(content: &mut telchar::document::ContentBuilder, [r, g, b]: [f64; 3]) {
    content.fill_rgb(r, g, b).move_to(0.0, 2.5).line_to(10.0, 2.5).line_to(10.0, 0.0).line_to(20.0, 5.0);
    content.line_to(10.0, 10.0).line_to(10.0, 7.5).line_to(0.0, 7.5).close_path().fill(FillRule::NonZero);
}

fn icon(doc: &mut DocumentBuilder, color: [f64; 3]) -> telchar::Result<telchar::syntax::ObjectId> {
    let mut form = FormBuilder::new(Rect::from_size(20.0, 10.0));
    arrow(form.content(), color);
    doc.add_form(form)
}

fn look(rect: Rect) -> Widget {
    Widget::new(rect).with_background(DeviceColor::Gray(0.9)).with_border(
        Some(DeviceColor::Gray(0.4)),
        1.0,
        BorderStyle::Solid,
    )
}

fn document() -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata { title: Some("Buttons".into()), ..Metadata::default() })?;
    let font = doc.add_font(std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let style = TextStyle::new(doc.add_field_font(font)?, 10.0);
    let mut page = PageBuilder::new(Rect::a5());
    page.draw_text(&mut doc, font, 16.0, 30.0, 560.0, "Buttons")?;
    let icons = [ORANGE, GREEN, BLUE].map(|color| icon(&mut doc, color));
    let [normal, rollover, down] = icons;
    let (normal, rollover, down) = (normal?, rollover?, down?);

    use CaptionPosition as P;
    let arrangements = [P::NoIcon, P::NoCaption, P::Below, P::Above, P::Right, P::Left, P::Overlaid];
    for (i, position) in arrangements.into_iter().enumerate() {
        let (x, y) = (30.0 + 130.0 * (i % 3) as f64, 480.0 - 70.0 * (i / 3) as f64);
        let mut button = PushButton::new(style, "Next", Some(Action::Reset(FieldSelection::All)));
        if position != P::NoIcon {
            button = button.with_icon(normal, position).with_rollover_icon(rollover).with_down_icon(down);
            button = button.with_down_caption("Wait");
        }
        let field = doc.add_field(Field::new(format!("arrangement.{i}"), FieldKind::Button(button)))?;
        page.add_widget(&mut doc, field, look(Rect::new(x, y, x + 110.0, y + 50.0)))?;
    }

    // Not larger than the original, in the upper right corner.
    let fit = IconFit { scaling: IconScaling::IfBigger, position: (1.0, 1.0), ..IconFit::default() };
    let corner = PushButton::new(style, "", None).with_icon(normal, P::NoCaption).with_fit(fit);
    let corner = doc.add_field(Field::new("corner", FieldKind::Button(corner)))?;
    page.add_widget(&mut doc, corner, look(Rect::new(160.0, 340.0, 270.0, 390.0)))?;

    let hover = WidgetLook { background: Some(DeviceColor::Rgb(1.0, 0.9, 0.5)), ..WidgetLook::default() };
    let press = WidgetLook { background: Some(DeviceColor::Rgb(0.2, 0.5, 1.0)), ..hover };
    let check = doc.add_field(Field::check_box("check", true))?;
    let widget = look(Rect::new(290.0, 350.0, 320.0, 380.0)).with_rollover(hover).with_down(press);
    page.add_widget(&mut doc, check, widget)?;

    let options = SubmitOptions {
        updates: true,
        include_empty: true,
        charset: Some(SubmitCharset::Utf16),
        ..SubmitOptions::default()
    };
    let submit = Action::Submit {
        url: "https://example.com/data".into(),
        fields: FieldSelection::All,
        format: SubmitFormat::Fdf,
        options,
    };
    let submit = doc.add_field(Field::button("submit", style, "Submit", Some(submit)))?;
    page.add_widget(&mut doc, submit, look(Rect::new(30.0, 270.0, 140.0, 300.0)))?;
    // This one gets its icon from the form data.
    let empty = doc.add_field(Field::button("empty", style, "Page", None))?;
    page.add_widget(&mut doc, empty, look(Rect::new(160.0, 250.0, 270.0, 300.0)))?;

    let name = doc.add_field(Field::text("name", TextField::new(style)))?;
    page.add_widget(&mut doc, name, look(Rect::new(30.0, 200.0, 270.0, 222.0)))?;
    let city = ChoiceField::combo_box(style, ["Wien", "Graz"].map(ChoiceOption::new).to_vec());
    let city = doc.add_field(Field::choice("city", city))?;
    page.add_widget(&mut doc, city, look(Rect::new(30.0, 160.0, 270.0, 182.0)))?;
    doc.add_page(page)?;

    let mut named = PageBuilder::new(Rect::from_size(20.0, 10.0));
    arrow(named.content(), BLUE);
    doc.add_page(named)?;
    doc.name_page("Arrow", 1)?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    let original = document()?;
    let doc = Document::open(&original)?;
    assert_eq!(doc.check(), []);
    std::fs::write(format!("{ROOT}examples/output/buttons.pdf"), &original)?;

    let mut form = doc.fill_form()?;
    form.set_text("name", "Zoë")?;
    let copy = form.finish()?;
    let copy = Document::open(&copy)?;
    let selection = FieldSelection::Only(vec!["name".into(), "arrangement.1".into()]);
    let mut data = copy.export_fields(&selection)?.with_source("buttons.pdf");
    data.differences = Some(copy.updates_since(&original)?);
    let page = FdfAppearance::of_page("Arrow").as_icons(IconFit::default());
    data.fields.push(FdfField { name: "empty".into(), appearance: Some(page), ..FdfField::default() });
    let cities = vec!["Linz".into(), "Graz".into()];
    data.fields.push(FdfField { options: Some(cities), ..Fdf::new().with_field("city", "Linz").fields.remove(0) });
    // The icon of one button becomes that of another.
    for field in &mut data.fields {
        if field.name == "arrangement.1" {
            field.name = "submit".into();
            field.appearance.as_mut().unwrap().fit = Some(IconFit::default());
        }
    }
    let data = data.write()?;
    std::fs::write(format!("{ROOT}examples/output/buttons-data.fdf"), &data)?;

    let data = Fdf::parse(&data)?;
    assert_eq!(data.apply_updates(&original)?, copy.file().input());
    let mut form = doc.fill_form()?;
    let report = form.import(&data)?;
    assert!(report.unknown.is_empty() && report.ignored.is_empty());
    let result = form.finish()?;
    assert_eq!(Document::open(&result)?.check(), []);
    std::fs::write(format!("{ROOT}examples/output/buttons-imported.pdf"), result)?;
    println!("wrote examples/output/buttons.pdf, buttons-data.fdf and buttons-imported.pdf");
    Ok(())
}
