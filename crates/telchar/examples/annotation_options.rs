//! Generates `examples/output/annotation-options.pdf`: borders, curves, own
//! icons and appearances, blend modes, visible links and a projection
//! annotation (12.5.2 to 12.5.6) in a tagged document.
//!
//! `tools/verify_annotation_options.py` checks the file with other
//! implementations. With an output path as argument, the example writes a
//! variant with WTPDF declarations there, as input for a validator such as
//! veraPDF.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::metadata::{WTPDF_ACCESSIBILITY, WTPDF_REUSE};
use telchar::document::{
    Annotation, AnnotationBlend, AnnotationBorder, AnnotationKind, Appearances, Artifact, AttachedFile, BlendMode,
    BorderStyle, CurveKind, CurvedPath, CurvedShape, DeviceColor, Document, DocumentBuilder, ElementId, FileAttachment,
    FillRule, FontId, FormBuilder, Highlight, Layer, LineEnding, Link, ListMode, Metadata, NoteIcon, PageBuilder, Rect,
    RectilinearMeasure, StandardType as T, Target, TextStyle, View, WtpdfLevel,
};
use telchar::syntax::{ObjectId, PdfDate};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
const BLUE: DeviceColor = DeviceColor::Rgb(0.1, 0.3, 0.7);
const PALE: DeviceColor = DeviceColor::Rgb(1.0, 0.97, 0.8);
const GREEN: DeviceColor = DeviceColor::Rgb(0.1, 0.5, 0.2);

struct Sheet {
    doc: DocumentBuilder,
    page: PageBuilder,
    font: FontId,
    root: ElementId,
}

impl Sheet {
    fn text(&mut self, kind: T, size: f64, x: f64, y: f64, text: &str) -> telchar::Result<Rect> {
        let element = self.doc.add_element(Some(self.root), kind)?;
        self.tagged(element, size, x, y, text)
    }

    fn tagged(&mut self, element: ElementId, size: f64, x: f64, y: f64, text: &str) -> telchar::Result<Rect> {
        self.page.begin_tag(&mut self.doc, element)?;
        let width = self.page.draw_text(&mut self.doc, self.font, size, x, y, text)?;
        self.page.end_tag();
        Ok(Rect::new(x, y - 0.25 * size, x + width, y + 0.95 * size))
    }

    fn annotate(&mut self, annotation: Annotation) -> telchar::Result<()> {
        let element = self.doc.add_element(Some(self.root), T::Annot)?;
        let date = PdfDate::utc(2026, 12, 16, 10, 0, 0)?;
        self.page.add_tagged_annotation(&mut self.doc, element, annotation.with_author("Ada").with_date(date))?;
        Ok(())
    }

    /// A form XObject with one filled rectangle and a word.
    fn button(&mut self, gray: f64, word: &str) -> telchar::Result<ObjectId> {
        let mut form = FormBuilder::new(Rect::from_size(90.0, 30.0));
        let shaped = self.doc.shape(self.font, word)?;
        let name = form.resources().add(telchar::document::ResourceKind::Font, self.doc.font_object(self.font)?);
        form.content().fill_gray(gray).rect(0.0, 0.0, 90.0, 30.0).fill(FillRule::NonZero).fill_gray(1.0);
        form.content().begin_text().font(&name, 12.0).move_text(10.0, 10.0).show(&shaped).end_text();
        self.doc.add_form(form)
    }
}

fn borders(sheet: &mut Sheet, style: TextStyle) -> telchar::Result<()> {
    sheet.text(T::Heading(2), 14.0, 60.0, 740.0, "Borders")?;
    let styles = [
        ("solid", BorderStyle::Solid),
        ("dashed", BorderStyle::Dashed(vec![8.0, 2.0, 2.0, 2.0])),
        ("beveled", BorderStyle::Beveled),
        ("inset", BorderStyle::Inset),
        ("underlined", BorderStyle::Underline),
    ];
    for (i, (name, border)) in styles.into_iter().enumerate() {
        let x = 60.0 + 80.0 * i as f64;
        let rect =
            AnnotationKind::Rectangle { rect: Rect::new(x, 690.0, x + 70.0, 725.0), interior: Some(PALE), cloud: None };
        let a = Annotation::new(rect).with_color(BLUE).with_line_width(3.0).with_border_style(border.clone());
        sheet.annotate(a.with_contents(format!("A {name} border")))?;
        let text = Annotation::free_text(Rect::new(x, 645.0, x + 70.0, 675.0), style, name);
        sheet.annotate(text.with_line_width(2.0).with_color(PALE).with_border_style(border))?;
    }
    let round = Annotation::rectangle(Rect::new(460.0, 690.0, 530.0, 725.0)).with_corners(15.0, 10.0);
    sheet.annotate(round.with_line_width(3.0).with_color(BLUE).with_contents("Round corners"))?;
    let round = Annotation::free_text(Rect::new(460.0, 645.0, 530.0, 675.0), style, "round");
    sheet.annotate(round.with_corners(15.0, 15.0).with_dash(4.0, 2.0).with_color(PALE))
}

fn curves(sheet: &mut Sheet) -> telchar::Result<()> {
    sheet.text(T::Heading(2), 14.0, 60.0, 610.0, "Curves")?;
    let drop = CurvedPath::new((100.0, 590.0))
        .curve_to((110.0, 560.0), (135.0, 555.0), (135.0, 530.0))
        .curve_to((135.0, 485.0), (65.0, 485.0), (65.0, 530.0))
        .curve_to((65.0, 555.0), (90.0, 560.0), (100.0, 590.0));
    let none = (LineEnding::None, LineEnding::None);
    let shape = CurvedShape { kind: CurveKind::Polygon, path: drop, endings: none, interior: Some(PALE) };
    let measure = RectilinearMeasure::uniform("1 pt = 1 cm", "cm", 1.0);
    sheet.annotate(
        Annotation::new(AnnotationKind::Curve(shape)).with_color(BLUE).with_line_width(2.0).with_measure(measure),
    )?;
    let road = CurvedPath::new((170.0, 510.0)).curve_to((250.0, 510.0), (190.0, 580.0), (320.0, 580.0));
    let endings = (LineEnding::Circle, LineEnding::ClosedArrow);
    let shape = CurvedShape { kind: CurveKind::PolyLine, path: road, endings, interior: Some(GREEN) };
    let road = Annotation::new(AnnotationKind::Curve(shape)).with_line_width(3.0).with_color(GREEN);
    sheet.annotate(road.with_contents("The way to the lake"))?;
    let points: Vec<_> =
        (0..12).map(|i| (350.0 + 15.0 * f64::from(i), 545.0 + f64::from(i * 7 % 5 * 12) - 24.0)).collect();
    let ink = Annotation::curved_ink(CurvedPath::through(&points).unwrap());
    sheet.annotate(ink.with_line_width(2.0).with_contents("A signature"))
}

fn appearances(sheet: &mut Sheet) -> telchar::Result<()> {
    sheet.text(T::Heading(2), 14.0, 60.0, 460.0, "Own icons and appearances")?;
    let mut lamp = FormBuilder::new(Rect::from_size(24.0, 24.0));
    lamp.content().fill_rgb(1.0, 0.8, 0.0).ellipse(12.0, 15.0, 9.0, 9.0).fill(FillRule::NonZero);
    lamp.content().fill_gray(0.3).rect(8.0, 0.0, 8.0, 6.0).fill(FillRule::NonZero);
    let lamp = sheet.doc.add_form(lamp)?;
    sheet
        .annotate(Annotation::note(60.0, 445.0, NoteIcon::Note).with_own_icon("Lamp", lamp).with_contents("An idea"))?;
    let data = AttachedFile::embedded("data.csv", "a,b\n1,2\n").with_modified(PdfDate::utc(2026, 12, 16, 10, 0, 0)?);
    let data = sheet.doc.add_file(&data.with_description("Two numbers"))?;
    let icon = sheet.button(0.5, "data.csv")?;
    let file = FileAttachment::new(Rect::new(110.0, 415.0, 200.0, 445.0), data);
    sheet
        .annotate(Annotation::new(AnnotationKind::File(file)).with_own_icon("Data", icon).with_contents("The data"))?;

    let [normal, rollover, down] =
        [(0.2, "Normal"), (0.4, "Rollover"), (0.6, "Down")].map(|(gray, word)| sheet.button(gray, word));
    let button = Annotation::rectangle(Rect::new(220.0, 415.0, 310.0, 445.0)).with_contents("Press it");
    sheet.annotate(button.with_appearance(normal?).with_rollover(rollover?).with_down(down?))?;

    // Blending: in the appearance, and with the entry BM.
    for (x, blend) in [
        (340.0, AnnotationBlend::Appearance(BlendMode::Multiply)),
        (440.0, AnnotationBlend::Entry(BlendMode::Multiply)),
    ] {
        sheet.page.content().begin_artifact(&Artifact::default());
        sheet
            .page
            .content()
            .save()
            .fill_rgb(0.0, 1.0, 1.0)
            .rect(x, 415.0, 40.0, 30.0)
            .fill(FillRule::NonZero)
            .restore();
        sheet.page.content().end_marked_content();
        let rect = Rect::new(x + 10.0, 420.0, x + 80.0, 440.0);
        let kind = AnnotationKind::Rectangle { rect, interior: Some(DeviceColor::Rgb(1.0, 1.0, 0.0)), cloud: None };
        let a = Annotation { blend: Some(blend), ..Annotation::new(kind).with_color(None) };
        sheet.annotate(a.with_contents("Yellow on cyan"))?;
    }
    Ok(())
}

fn links(sheet: &mut Sheet) -> telchar::Result<()> {
    sheet.text(T::Heading(2), 14.0, 60.0, 380.0, "Links")?;
    let round = AnnotationBorder { corners: Some((6.0, 6.0)), ..AnnotationBorder::default() };
    let borders = [
        ("Underlined", AnnotationBorder::new(1.0, BorderStyle::Underline), Highlight::Invert),
        ("Dashed", AnnotationBorder::new(1.0, BorderStyle::Dashed(vec![3.0])), Highlight::Outline),
        ("Round", round, Highlight::None),
        ("Beveled", AnnotationBorder::new(2.0, BorderStyle::Beveled), Highlight::Push),
    ];
    let paragraph = sheet.doc.add_element(Some(sheet.root), T::P)?;
    for (i, (text, border, highlight)) in borders.into_iter().enumerate() {
        let element = sheet.doc.add_element(Some(paragraph), T::Link)?;
        let area = sheet.tagged(element, 12.0, 65.0 + 110.0 * i as f64, 350.0, text)?;
        let rect = Rect::new(area.llx - 5.0, area.lly - 4.0, area.urx + 5.0, area.ury + 4.0);
        let target = Target::Element { element: sheet.root, view: View::Fit };
        let link = Link::new(rect, target).with_contents(text).with_border(BLUE, border).with_highlight(highlight);
        sheet.page.add_tagged_link(&mut sheet.doc, element, link)?;
    }
    let element = sheet.doc.add_element(Some(paragraph), T::Link)?;
    let rect = sheet.tagged(element, 12.0, 500.0, 350.0, "Pressed")?;
    let down = Some(sheet.button(0.6, "Down")?);
    let appearances = Appearances { down, ..Appearances::default() };
    let link = Link { appearances, ..Link::new(rect, Target::Uri("https://example.com/".into())) };
    sheet.page.add_tagged_link(&mut sheet.doc, element, link.with_contents("Pressed"))?;

    // A layer, which user interfaces list only while this page is visible.
    let layer = sheet.doc.add_layer(Layer::new("Frame"))?;
    sheet.doc.set_layer_configuration_name("Default");
    sheet.doc.set_layer_list_mode(ListMode::VisiblePages);
    sheet.page.content().begin_artifact(&Artifact::default());
    sheet.page.begin_layer(layer).content().stroke_gray(0.5).rect(40.0, 320.0, 515.0, 480.0).stroke();
    sheet.page.end_layer();
    sheet.page.content().end_marked_content();
    Ok(())
}

fn build(declare: bool) -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let style = TextStyle::new(doc.add_field_font(font)?, 10.0);
    doc.set_metadata(&Metadata {
        title: Some("Options of annotations".into()),
        language: Some("en-GB".into()),
        declarations: if declare { vec![WTPDF_REUSE.into(), WTPDF_ACCESSIBILITY.into()] } else { Vec::new() },
        ..Metadata::default()
    })?;
    doc.set_display_doc_title();
    let root = doc.add_element(None, T::Document)?;
    let mut sheet = Sheet { doc, page: PageBuilder::new(Rect::a4()), font, root };
    sheet.text(T::Heading(1), 20.0, 60.0, 770.0, "Options of annotations")?;
    borders(&mut sheet, style)?;
    curves(&mut sheet)?;
    appearances(&mut sheet)?;
    links(&mut sheet)?;
    let Sheet { mut doc, mut page, .. } = sheet;
    if !declare {
        // It belongs to a running environment and has no meaning outside.
        let projection = Annotation::projection(Rect::new(60.0, 300.0, 60.0, 300.0));
        page.add_annotation(&mut doc, projection.with_contents("2 m").with_author("Ada"))?;
    }
    doc.add_page(page)?;
    doc.finish()
}

fn main() -> telchar::Result<()> {
    let argument = std::env::args().nth(1);
    let bytes = build(argument.is_some())?;
    let problems = Document::open(&bytes)?.check_wtpdf(WtpdfLevel::Accessibility);
    assert!(problems.is_empty(), "{problems:#?}");
    let path = argument.unwrap_or_else(|| format!("{ROOT}examples/output/annotation-options.pdf"));
    std::fs::write(&path, &bytes)?;
    println!("wrote {path}");
    Ok(())
}
