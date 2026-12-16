//! Generates `examples/output/templates.pdf`, an order form with a template
//! for further items (12.7.7), and `examples/output/templates-filled.pdf`,
//! to which form data (FDF, 12.7.8.3.3) added two pages: one from that
//! template, and one from templates of this and another document, on top of
//! each other.
//!
//! `tools/verify_templates.py` checks them.
#![allow(missing_docs)]

use telchar::document::{
    CheckBox, ChoiceField, ChoiceOption, Document, DocumentBuilder, Fdf, FdfPage, FdfTemplate, FdfValue, Field,
    FieldFont, FieldKind, FillRule, FontId, PageBuilder, Rect, TextField, TextStyle, Widget,
};

struct Draft {
    doc: DocumentBuilder,
    font: FontId,
    field_font: FieldFont,
}

impl Draft {
    fn new(program: &[u8]) -> telchar::Result<Self> {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_font(program)?;
        let field_font = doc.add_field_font(font)?;
        Ok(Self { doc, font, field_font })
    }

    fn page(&mut self, title: &str) -> telchar::Result<PageBuilder> {
        let mut page = PageBuilder::new(Rect::a5());
        page.content().fill_rgb(0.1, 0.3, 0.5).rect(0.0, 545.0, 420.0, 50.0).fill(FillRule::NonZero);
        page.content().fill_gray(1.0);
        page.draw_text(&mut self.doc, self.font, 18.0, 30.0, 563.0, title)?;
        page.content().fill_gray(0.0);
        Ok(page)
    }

    /// The fields for one item, for the form or for a template.
    fn item(&mut self, page: &mut PageBuilder, template: bool, article: &str) -> telchar::Result<()> {
        let style = TextStyle::new(self.field_font, 11.0);
        let colors = ["Red", "Green", "Blue"].map(ChoiceOption::new).to_vec();
        let color = ChoiceField { selected: vec!["Red".into()], ..ChoiceField::combo_box(style, colors) };
        let fields = [
            ("Article", Field::text("item.article", TextField { value: article.into(), ..TextField::new(style) })),
            ("Colour", Field::choice("item.color", color)),
            ("Gift", Field::new("item.gift", FieldKind::CheckBox(CheckBox::default()))),
        ];
        for (i, (label, field)) in fields.into_iter().enumerate() {
            let y = 480.0 - 35.0 * i as f64;
            page.draw_text(&mut self.doc, self.font, 11.0, 30.0, y + 6.0, label)?;
            let width = if label == "Gift" { 18.0 } else { 220.0 };
            let field = if template { self.doc.add_template_field(field)? } else { self.doc.add_field(field)? };
            page.add_widget(&mut self.doc, field, Widget::new(Rect::new(110.0, y, 110.0 + width, y + 18.0)))?;
        }
        Ok(())
    }

    /// A field for the customer, which all pages show.
    fn customer(&mut self, page: &mut PageBuilder, template: bool, y: f64) -> telchar::Result<()> {
        let field = Field::text("customer", TextField::new(TextStyle::new(self.field_font, 11.0)));
        let field = if template { self.doc.add_template_field(field)? } else { self.doc.add_field(field)? };
        page.draw_text(&mut self.doc, self.font, 11.0, 30.0, y + 6.0, "Customer")?;
        page.add_widget(&mut self.doc, field, Widget::new(Rect::new(110.0, y, 330.0, y + 18.0)))?;
        Ok(())
    }
}

fn main() -> telchar::Result<()> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let program = std::fs::read(format!("{root}/tests/fixtures/fonts/Inter-Regular.ttf"))?;
    let mut order = Draft::new(&program)?;
    let mut page = order.page("Order")?;
    order.item(&mut page, false, "Pencil")?;
    order.customer(&mut page, false, 350.0)?;
    order.doc.add_page(page)?;
    let mut template = order.page("Another item")?;
    order.item(&mut template, true, "")?;
    order.doc.add_template("Item", template)?;
    let order = order.doc.finish()?;

    // The other document has a strip for the foot of pages.
    let mut other = Draft::new(&program)?;
    let mut page = PageBuilder::new(Rect::a5());
    page.content().fill_rgb(0.95, 0.9, 0.7).rect(0.0, 0.0, 420.0, 60.0).fill(FillRule::NonZero).fill_gray(0.0);
    other.customer(&mut page, true, 20.0)?;
    other.doc.add_template("Foot", page)?;
    other.doc.add_page(PageBuilder::new(Rect::a5()))?;
    let other = other.doc.finish()?;

    let item = |article: &str, color: &str| {
        let mut template = FdfTemplate::new("Item");
        let data = Fdf::new().with_field("item.article", article).with_field("item.color", color);
        template.fields =
            data.with_field("item.gift", FdfValue::state("Yes").unwrap_or(FdfValue::Text("Yes".into()))).fields;
        template
    };
    let foot = FdfTemplate { source: Some("foot.pdf".into()), rename: false, ..FdfTemplate::new("Foot") };
    let mut data = Fdf::new();
    data.pages.push(FdfPage { templates: vec![item("Notebook", "Green")] });
    data.pages.push(FdfPage { templates: vec![item("Ruler", "Blue"), foot] });
    let data = Fdf::parse(&data.write()?)?;

    let imported = Document::open(&order)?.import_pages(&data, &[("foot.pdf", &Document::open(&other)?)])?;
    let with_pages = Document::open(&imported.bytes)?;
    let mut form = with_pages.fill_form()?;
    form.import(&imported.data)?;
    form.set_text("customer", "Erika Mustermann")?;
    let filled = form.finish()?;

    for (name, bytes) in [("templates", &order), ("templates-filled", &filled)] {
        let path = format!("{root}/examples/output/{name}.pdf");
        std::fs::write(&path, bytes)?;
        println!("wrote {path} ({} bytes)", bytes.len());
    }
    Ok(())
}
