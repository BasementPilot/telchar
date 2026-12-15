//! Generates `examples/output/layers.pdf`: a drawing with layers (optional
//! content) that can be shown and hidden, labels in two languages of which
//! one is visible, a mark that is only printed, and details that only a
//! large magnification shows.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    BaseState, DocumentBuilder, FillRule, Layer, LayerConfiguration, LayerList, LayerUsage, PageBuilder, Rect,
    Visibility,
};

fn main() -> telchar::Result<()> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(font_path)?)?;

    let rooms = doc.add_layer(Layer::new("Rooms"))?;
    let grid = doc.add_layer(Layer::new("Grid").hidden())?;
    let language =
        |tag: &str, preferred| LayerUsage { language: Some((tag.into(), preferred)), ..LayerUsage::default() };
    let english = doc.add_layer(Layer::new("English").with_usage(language("en", true)))?;
    let german = doc.add_layer(Layer::new("Deutsch").hidden().with_usage(language("de", false)))?;
    let print = LayerUsage { print: Some(true), view: Some(false), ..LayerUsage::default() };
    let draft = doc.add_layer(Layer::new("Draft mark").hidden().with_usage(print))?;
    let zoom = LayerUsage { zoom: Some((Some(2.0), None)), ..LayerUsage::default() };
    let details = doc.add_layer(Layer::new("Details").hidden().with_usage(zoom))?;
    doc.add_layer_alternatives(vec![english, german]);
    doc.set_layer_list(vec![
        LayerList::Layer(rooms),
        LayerList::Nested(vec![LayerList::Layer(details)]),
        LayerList::Layer(grid),
        LayerList::Labelled("Language".into(), vec![LayerList::Layer(english), LayerList::Layer(german)]),
        LayerList::Layer(draft),
    ]);
    doc.add_layer_configuration(LayerConfiguration {
        name: "Construction".into(),
        base: BaseState::On,
        off: vec![english, draft],
        ..LayerConfiguration::default()
    });

    let mut page = PageBuilder::new(Rect::from_size(300.0, 300.0));
    page.begin_layer(grid).content().stroke_gray(0.7);
    for i in 1..15 {
        let at = f64::from(i) * 20.0;
        page.content().move_to(at, 0.0).line_to(at, 300.0).move_to(0.0, at).line_to(300.0, at);
    }
    page.content().stroke();
    page.end_layer();
    page.begin_layer(rooms);
    page.content().fill_rgb(0.85, 0.9, 1.0).rect(50.0, 50.0, 100.0, 200.0).fill(FillRule::NonZero);
    page.content().fill_rgb(1.0, 0.9, 0.8).rect(150.0, 50.0, 100.0, 200.0).fill(FillRule::NonZero);
    page.begin_layer(details);
    page.content().fill_rgb(0.0, 0.5, 0.0).rect(60.0, 60.0, 10.0, 10.0).fill(FillRule::NonZero);
    page.end_layer().end_layer();
    // A note in place of the rooms, if they are hidden.
    let no_rooms = doc.add_visibility(&Visibility::unless(rooms))?;
    page.begin_layer(no_rooms).content().fill_rgb(1.0, 0.0, 0.0).rect(140.0, 140.0, 20.0, 20.0).fill(FillRule::NonZero);
    page.end_layer().content().fill_gray(0.0);
    for (layer, texts) in [(english, ["Kitchen", "Living room"]), (german, ["Küche", "Wohnzimmer"])] {
        page.begin_layer(layer);
        page.draw_text(&mut doc, inter, 12.0, 60.0, 225.0, texts[0])?;
        page.draw_text(&mut doc, inter, 12.0, 160.0, 225.0, texts[1])?;
        page.end_layer();
    }
    page.begin_layer(draft);
    page.draw_text(&mut doc, inter, 40.0, 90.0, 10.0, "DRAFT")?;
    page.end_layer();
    doc.add_page(page)?;

    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/layers.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
