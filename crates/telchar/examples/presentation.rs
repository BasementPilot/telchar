//! Generates `examples/output/presentation.pdf`: a short presentation with
//! transitions and items that appear one after the other, an article that
//! continues on the next page, navigation links, thumbnails, page boundaries
//! and a form whose total is calculated by a script.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Action, Article, Destination, DocumentBuilder, DocumentEvent, Field, FieldEvent, FontId, Guideline, Highlight,
    ImageSource, Layer, LayerChange, Metadata, Motion, NamedAction, OutlineItem, PageBox, PageBuilder, PageLayout,
    PageMode, PresentationStep, PrintScaling, Rect, Target, TextField, TextStyle, Transition, TransitionStyle, View,
    ViewerPreferences, Widget,
};
use telchar::images::{ColorSpace, Image};

const WIDTH: f64 = 480.0;
const HEIGHT: f64 = 270.0;
/// The bleed around the finished page.
const BLEED: f64 = 9.0;
const COLORS: [[f64; 3]; 4] = [[0.86, 0.91, 1.0], [0.88, 0.97, 0.88], [1.0, 0.94, 0.82], [0.95, 0.88, 0.97]];
const STORY: [&str; 2] = [
    "A long story often does not fit on one page. This one begins in the column on the left, \
     continues in the column on the right",
    "and ends on the next page. Viewers that support articles let readers follow the text from \
     one part to the next with a click.",
];

/// Breaks text into lines of a given width. Real layout is the business of
/// the program that uses Telchar.
fn lines(doc: &DocumentBuilder, font: FontId, size: f64, text: &str, width: f64) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let line = lines.last_mut().unwrap();
        let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
        if doc.measure(font, &longer, size).unwrap() <= width { *line = longer } else { lines.push(word.to_owned()) }
    }
    lines
}

fn slide(doc: &mut DocumentBuilder, font: FontId, index: usize, title: &str) -> telchar::Result<PageBuilder> {
    let finished = Rect::new(0.0, 0.0, WIDTH, HEIGHT);
    let media = Rect::new(-BLEED, -BLEED, WIDTH + BLEED, HEIGHT + BLEED);
    let mut page = PageBuilder::new(media);
    page.set_crop_box(finished).set_box(PageBox::Trim, finished).set_box(PageBox::Bleed, media);
    page.set_guideline(PageBox::Trim, Guideline { color: [1.0, 0.0, 0.0], width: 0.5, dashes: vec![4.0, 2.0] });
    // The background extends into the bleed.
    let color = COLORS[index];
    page.content().save();
    page.content().fill_rgb(color[0], color[1], color[2]);
    page.content().rectangle(media);
    page.content().fill(telchar::document::FillRule::NonZero);
    page.content().restore();
    page.draw_text(doc, font, 26.0, 40.0, 215.0, title)?;
    for (text, x, action) in [("Back", 40.0, NamedAction::PreviousPage), ("Next", 410.0, NamedAction::NextPage)] {
        let width = page.draw_text(doc, font, 11.0, x, 18.0, text)?;
        page.add_link(Rect::new(x - 3.0, 14.0, x + width + 3.0, 30.0), Action::Named(action).into());
    }
    let pixel = color.map(|c| (c * 255.0) as u8);
    let data: Vec<u8> = (0..48 * 27).flat_map(|_| pixel).collect();
    let image = Image::new(48, 27, ColorSpace::Rgb, 8, data)?;
    page.set_thumbnail(doc.add_image(&ImageSource::Raw(image))?);
    Ok(page)
}

fn main() -> telchar::Result<()> {
    let font_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
    let mut doc = DocumentBuilder::new();
    let inter = doc.add_font(std::fs::read(font_path)?)?;

    let mut page = slide(&mut doc, inter, 0, "A presentation in PDF")?;
    page.draw_text(&mut doc, inter, 14.0, 40.0, 170.0, "Open it in full-screen mode and go forward.")?;
    page.set_transition(Transition::new(TransitionStyle::Fade));
    doc.add_page(page)?;

    // Three items, each on a layer. The first step hides all of them.
    let mut page = slide(&mut doc, inter, 1, "One after the other")?;
    page.set_transition(Transition::new(TransitionStyle::Push(Motion::Right)).with_duration(0.5));
    let mut layers = Vec::new();
    for (i, item) in
        ["Layers show and hide content", "Actions switch layers", "Steps run the actions"].into_iter().enumerate()
    {
        let layer = doc.add_layer(Layer::new(format!("Item {}", i + 1)))?;
        page.begin_layer(layer);
        page.draw_text(&mut doc, inter, 16.0, 60.0, 165.0 - 35.0 * i as f64, &format!("{}. {item}", i + 1))?;
        page.end_layer();
        layers.push(layer);
    }
    let switch = |changes| Action::SetLayers { changes, keep_alternatives: true };
    let dissolve = Action::Transition(Transition::new(TransitionStyle::Dissolve).with_duration(0.5));
    let hide_all = switch(layers.iter().map(|&l| LayerChange::Off(l)).collect());
    page.add_step(PresentationStep { forward: Some(hide_all), ..Default::default() });
    for i in 0..=layers.len() {
        page.add_step(PresentationStep {
            forward: layers.get(i).map(|&l| switch(vec![LayerChange::On(l)]).then(dissolve.clone())),
            backward: i.checked_sub(1).map(|i| switch(vec![LayerChange::Off(layers[i])])),
            duration: None,
        });
    }
    doc.add_page(page)?;

    // An article with three parts on two pages.
    let article = doc.add_article(Article { author: Some("Telchar".into()), ..Article::new("A long story") });
    let first = lines(&doc, inter, 13.0, STORY[0], 180.0);
    let mut columns = first.chunks(first.len().div_ceil(2));
    let mut page = slide(&mut doc, inter, 2, "An article")?;
    for x in [40.0, 260.0] {
        for (i, line) in columns.next().unwrap_or_default().iter().enumerate() {
            page.draw_text(&mut doc, inter, 13.0, x, 170.0 - 20.0 * i as f64, line)?;
        }
        page.add_article_part(&mut doc, article, Rect::new(x - 5.0, 85.0, x + 190.0, 190.0))?;
    }
    doc.add_page(page)?;
    let mut page = slide(&mut doc, inter, 3, "Its end, and a form")?;
    for (i, line) in lines(&doc, inter, 13.0, STORY[1], 180.0).iter().enumerate() {
        page.draw_text(&mut doc, inter, 13.0, 40.0, 170.0 - 20.0 * i as f64, line)?;
    }
    page.add_article_part(&mut doc, article, Rect::new(35.0, 60.0, 230.0, 190.0))?;
    let font = doc.add_field_font(inter)?;
    let style = TextStyle::new(font, 12.0);
    let number = |name: &str, value: &str| {
        Field::text(name, TextField { value: value.into(), ..TextField::new(style) })
            .with_description(format!("{name} (number)"))
    };
    let mut total = number("Total", "42").with_script(
        FieldEvent::Calculate,
        "event.value = this.getField('Count').value * this.getField('Price').value;",
    );
    total.read_only = true;
    for (i, field) in [number("Count", "6"), number("Price", "7"), total].into_iter().enumerate() {
        let y = 160.0 - 32.0 * i as f64;
        page.draw_text(&mut doc, inter, 12.0, 270.0, y + 6.0, &field.name)?;
        let field = doc.add_field(field)?;
        let mut widget = Widget::new(Rect::new(320.0, y, 420.0, y + 20.0));
        widget.highlight = Some(Highlight::None);
        page.add_widget(&mut doc, field, widget)?;
    }
    doc.add_page(page)?;

    let top = |page| Target::Destination(Destination { page, view: View::Fit });
    doc.set_outline(vec![
        OutlineItem::new("Title", top(0)),
        OutlineItem::new("Steps", top(1)),
        OutlineItem::new("Read the article", Action::Article { article, part: None }.into()),
    ]);
    doc.set_open_action(top(0));
    doc.set_page_mode(PageMode::Outline);
    doc.set_page_layout(PageLayout::SinglePage);
    doc.set_viewer_preferences(ViewerPreferences {
        fit_window: true,
        display_doc_title: true,
        print_scaling: PrintScaling::ActualSize,
        ..ViewerPreferences::default()
    });
    doc.set_event_script(DocumentEvent::WillPrint, "console.println('Printing');");
    doc.set_metadata(&Metadata { title: Some("A presentation in PDF".into()), ..Metadata::default() })?;
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/presentation.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}
