//! Generates a tagged document with annotations (12.5.6), and adds more to it:
//!
//! - `examples/output/annotations.pdf`: two pages with every type of
//!   annotation that Telchar creates;
//! - `examples/output/annotations-reviewed.pdf`: the same with replies and new
//!   annotations, appended as an incremental update.
//!
//! `tools/verify_annotations.py` checks them with other implementations. With
//! an output path as argument, the example writes a variant of the first file
//! with WTPDF declarations there, as input for a validator such as veraPDF.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::metadata::{WTPDF_ACCESSIBILITY, WTPDF_REUSE};
use telchar::document::{
    Annotation, AnnotationId, AnnotationKind, AnnotationState, AttachedFile, AttachmentIcon, Callout, Caption,
    DeviceColor, Document, DocumentBuilder, ElementId, FileAttachment, FillRule, FixedPrint, FontId, FormBuilder,
    ImageSource, Leaders, LineEnding, LineShape, Matrix, Metadata, NoteIcon, Overlay, PageBuilder, Quad, Rect, Stamp,
    StampName, StandardType as T, TextMarkup, TextStyle, WtpdfLevel,
};
use telchar::syntax::PdfDate;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
const LEFT: f64 = 60.0;
const BLUE: DeviceColor = DeviceColor::Rgb(0.1, 0.3, 0.7);
const GREEN: DeviceColor = DeviceColor::Rgb(0.1, 0.5, 0.2);
const PALE: DeviceColor = DeviceColor::Rgb(1.0, 0.97, 0.8);

struct Sheet {
    doc: DocumentBuilder,
    page: PageBuilder,
    font: FontId,
    root: ElementId,
    date: PdfDate,
}

impl Sheet {
    /// Tagged text; returns its area.
    fn text(&mut self, kind: T, size: f64, x: f64, y: f64, text: &str) -> telchar::Result<Rect> {
        let element = self.doc.add_element(Some(self.root), kind)?;
        self.page.begin_tag(&mut self.doc, element)?;
        let width = self.page.draw_text(&mut self.doc, self.font, size, x, y, text)?;
        self.page.end_tag();
        Ok(Rect::new(x, y - 0.25 * size, x + width, y + 0.95 * size))
    }

    /// An annotation in a structure element of its own.
    fn annotate(&mut self, annotation: Annotation) -> telchar::Result<AnnotationId> {
        let element = self.doc.add_element(Some(self.root), T::Annot)?;
        let annotation = annotation.with_author("Ada").with_date(self.date);
        self.page.add_tagged_annotation(&mut self.doc, element, annotation)
    }
}

fn line(y: f64, endings: (LineEnding, LineEnding)) -> LineShape {
    LineShape {
        start: (LEFT, y),
        end: (LEFT + 110.0, y),
        endings,
        interior: Some(PALE),
        leaders: None,
        caption: None,
        dimension: false,
    }
}

fn marked_text(sheet: &mut Sheet) -> telchar::Result<()> {
    sheet.text(T::Heading(1), 20.0, LEFT, 780.0, "Annotations")?;
    for (i, (markup, text)) in [
        (TextMarkup::Highlight, "These words are highlighted like with a pen."),
        (TextMarkup::Underline, "These words are underlined."),
        (TextMarkup::Squiggly, "These words might be mispeled."),
        (TextMarkup::StrikeOut, "These words should be deleted."),
    ]
    .into_iter()
    .enumerate()
    {
        let area = sheet.text(T::P, 12.0, LEFT, 745.0 - 24.0 * i as f64, text)?;
        let mut marked = Annotation::markup(markup, [area]).with_contents(format!("{markup:?}"));
        if markup == TextMarkup::Squiggly {
            marked = marked.with_color(GREEN).with_popup(Rect::new(380.0, 640.0, 540.0, 700.0), false);
        }
        sheet.annotate(marked)?;
    }
    let area = sheet.text(T::P, 12.0, LEFT, 649.0, "Something is missing here.")?;
    sheet.annotate(
        Annotation::caret(Rect::new(area.urx - 2.0, area.lly - 4.0, area.urx + 8.0, area.lly + 8.0))
            .with_color(BLUE)
            .with_contents("Say what."),
    )?;
    sheet.annotate(Annotation::new(AnnotationKind::Caret {
        rect: Rect::new(area.urx + 30.0, area.lly, area.urx + 52.0, area.lly + 14.0),
        paragraph: true,
    }))?;
    Ok(())
}

fn notes(sheet: &mut Sheet) -> telchar::Result<()> {
    let icons = [
        NoteIcon::Comment,
        NoteIcon::Key,
        NoteIcon::Note,
        NoteIcon::Help,
        NoteIcon::NewParagraph,
        NoteIcon::Paragraph,
        NoteIcon::Insert,
    ];
    for (i, icon) in icons.into_iter().enumerate() {
        let x = 340.0 + 28.0 * i as f64;
        sheet.annotate(Annotation::note(x, 780.0, icon).with_contents(format!("A note with the icon {icon:?}.")))?;
    }
    let file = AttachedFile::embedded("data.csv", "a,b\n1,2\n")
        .with_media_type("text/csv")
        .with_description("The data")
        .with_modified(sheet.date);
    let file = sheet.doc.add_file(&file)?;
    let rect = Rect::new(340.0, 725.0, 360.0, 745.0);
    let icon = FileAttachment::new(rect, file).with_icon(AttachmentIcon::Paperclip);
    sheet.annotate(Annotation::new(AnnotationKind::File(icon)).with_contents("The data behind this page"))?;
    Ok(())
}

fn shapes(sheet: &mut Sheet) -> telchar::Result<()> {
    sheet.text(T::Heading(2), 14.0, LEFT, 610.0, "Lines")?;
    let endings = [
        (LineEnding::Square, LineEnding::Circle),
        (LineEnding::Diamond, LineEnding::OpenArrow),
        (LineEnding::Butt, LineEnding::ClosedArrow),
        (LineEnding::Slash, LineEnding::ReverseOpenArrow),
        (LineEnding::None, LineEnding::ReverseClosedArrow),
    ];
    for (i, pair) in endings.into_iter().enumerate() {
        let shape = line(590.0 - 20.0 * i as f64, pair);
        sheet.annotate(Annotation::new(AnnotationKind::Line(shape)).with_line_width(1.5))?;
    }
    let caption = Caption::new(sheet.font, 9.0);
    let dimension = LineShape {
        start: (220.0, 500.0),
        end: (340.0, 530.0),
        leaders: Some(Leaders { length: 30.0, extension: 5.0, offset: 4.0 }),
        caption: Some(caption),
        dimension: true,
        ..line(0.0, (LineEnding::ClosedArrow, LineEnding::ClosedArrow))
    };
    let dimension = Annotation::new(AnnotationKind::Line(dimension)).with_contents("124 mm").with_color(BLUE);
    sheet.annotate(dimension)?;
    let above = LineShape {
        start: (400.0, 560.0),
        end: (540.0, 560.0),
        caption: Some(Caption { above: true, ..caption }),
        ..line(0.0, (LineEnding::None, LineEnding::None))
    };
    sheet.annotate(Annotation::new(AnnotationKind::Line(above)).with_contents("Cut here").with_dash(4.0, 3.0))?;

    sheet.text(T::Heading(2), 14.0, LEFT, 470.0, "Shapes")?;
    let rect = |column: usize| {
        let x = LEFT + 122.0 * column as f64;
        Rect::new(x, 390.0, x + 105.0, 455.0)
    };
    sheet.annotate(Annotation::new(AnnotationKind::Rectangle { rect: rect(0), interior: Some(PALE), cloud: None }))?;
    let ellipse = AnnotationKind::Ellipse { rect: rect(1), interior: Some(BLUE), cloud: None };
    sheet.annotate(Annotation::new(ellipse).with_line_width(4.0).with_opacity(0.4))?;
    let cloud = AnnotationKind::Rectangle { rect: rect(2), interior: None, cloud: Some(1.0) };
    sheet.annotate(Annotation::new(cloud))?;
    let cloud = AnnotationKind::Ellipse { rect: rect(3), interior: Some(PALE), cloud: Some(0.5) };
    sheet.annotate(Annotation::new(cloud).with_color(GREEN))?;

    let polygon = vec![(60.0, 310.0), (100.0, 370.0), (160.0, 350.0), (150.0, 305.0)];
    sheet.annotate(Annotation::polygon(polygon).with_dash(5.0, 2.0).with_line_width(2.0))?;
    let polygon = vec![(190.0, 310.0), (215.0, 370.0), (285.0, 355.0), (270.0, 305.0)];
    let cloud = AnnotationKind::Polygon { vertices: polygon, interior: Some(PALE), cloud: Some(0.7) };
    sheet.annotate(Annotation::new(cloud).with_color(BLUE))?;
    let points = vec![(310.0, 310.0), (340.0, 365.0), (370.0, 315.0), (410.0, 365.0)];
    let endings = (LineEnding::Circle, LineEnding::ClosedArrow);
    let poly_line = AnnotationKind::PolyLine { vertices: points, endings, interior: Some(GREEN) };
    sheet.annotate(Annotation::new(poly_line).with_color(GREEN).with_line_width(2.0))?;
    let curve = |from: f64, phase: f64| -> Vec<(f64, f64)> {
        (0..=40).map(|i| (from + f64::from(i) * 2.0, 338.0 + 22.0 * (f64::from(i) / 5.0 + phase).sin())).collect()
    };
    let ink = Annotation::ink(vec![curve(440.0, 0.0), curve(455.0, 2.0)]).with_line_width(2.5).with_color(BLUE);
    sheet.annotate(ink.with_contents("Two waves drawn by hand"))?;
    Ok(())
}

fn second_page(sheet: &mut Sheet, style: TextStyle) -> telchar::Result<()> {
    sheet.text(T::Heading(1), 20.0, LEFT, 780.0, "Text boxes and stamps")?;
    let text = "A text box shows its contents on the page. Long lines are broken between words.\nLike this.";
    let text = Annotation::free_text(Rect::new(LEFT, 690.0, 250.0, 760.0), style, text).with_color(PALE);
    sheet.annotate(text)?;

    let mut callout = Annotation::free_text(Rect::new(330.0, 700.0, 530.0, 740.0), style, "This belongs to the arrow.");
    if let AnnotationKind::FreeText(text) = &mut callout.kind {
        text.style.color = BLUE;
        text.callout = Some(Callout {
            target: (270.0, 660.0),
            knee: Some((300.0, 720.0)),
            end: (330.0, 720.0),
            ending: LineEnding::OpenArrow,
        });
    }
    sheet.annotate(callout)?;
    let mut cloud = Annotation::free_text(Rect::new(LEFT, 610.0, 250.0, 675.0), style, "A cloud").with_color(PALE);
    if let AnnotationKind::FreeText(text) = &mut cloud.kind {
        text.cloud = Some(1.0);
        text.style.alignment = telchar::document::Alignment::Center;
    }
    sheet.annotate(cloud)?;

    let font = sheet.font;
    let stamp = Annotation::stamp(Rect::new(LEFT, 530.0, 210.0, 575.0), StampName::Approved, font);
    sheet.annotate(stamp.with_color(GREEN))?;
    let stamp = Annotation::stamp(Rect::new(240.0, 530.0, 390.0, 575.0), StampName::NotForPublicRelease, font);
    sheet.annotate(stamp.with_opacity(0.6))?;
    let image = std::fs::read(format!("{ROOT}tests/fixtures/images/rgb8.png"))?;
    let image = sheet.doc.add_image(&ImageSource::from_bytes(&image)?)?;
    let stamp = AnnotationKind::Stamp { rect: Rect::new(420.0, 530.0, 465.0, 575.0), stamp: Stamp::Image(image) };
    sheet.annotate(Annotation::new(stamp).with_contents("Colours"))?;

    let secret = sheet.text(T::P, 12.0, LEFT, 480.0, "The code is 12345, and nobody must know.")?;
    let overlay = Overlay { text: "removed".into(), style, repeat: false };
    let areas = vec![Quad::from(Rect::new(secret.llx + 68.0, secret.lly, secret.llx + 108.0, secret.ury))];
    let redaction = AnnotationKind::Redaction { areas, interior: Some([0.0; 3]), overlay: Some(overlay), form: None };
    sheet.annotate(Annotation::new(redaction).with_contents("To be removed"))?;

    // Not tagged: an artifact.
    let mut form = FormBuilder::new(Rect::from_size(200.0, 40.0));
    let shaped = sheet.doc.shape(font, "DO NOT BUILD")?;
    let name = form.resources().add(telchar::document::ResourceKind::Font, sheet.doc.font_object(font)?);
    form.content().fill_gray(0.8).begin_text().font(&name, 28.0).move_text(0.0, 10.0).show(&shaped).end_text();
    let form = sheet.doc.add_form(form)?;
    let watermark = AnnotationKind::Watermark {
        // Where the matrix puts it, for viewers that ignore FixedPrint.
        rect: Rect::new(60.0, 60.0, 260.0, 100.0),
        form,
        fixed_print: Some(FixedPrint { matrix: Matrix::translate(60.0, 60.0), horizontal: 0.0, vertical: 0.0 }),
    };
    sheet.page.add_annotation(&mut sheet.doc, Annotation::new(watermark))?;

    let mut bar = FormBuilder::new(Rect::from_size(60.0, 12.0));
    for (i, gray) in [0.0, 0.2, 0.4, 0.6, 0.8].into_iter().enumerate() {
        bar.content().fill_gray(gray).rect(12.0 * i as f64, 0.0, 12.0, 12.0).fill(FillRule::NonZero);
    }
    let form = sheet.doc.add_form(bar)?;
    let mark = AnnotationKind::PrinterMark {
        rect: Rect::new(500.0, 8.0, 560.0, 20.0),
        form,
        name: Some("ColorBar".into()),
        alternatives: Vec::new(),
    };
    sheet.page.add_annotation(&mut sheet.doc, Annotation::new(mark))?;
    Ok(())
}

fn build(declare: bool) -> telchar::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?)?;
    let style = TextStyle::new(doc.add_field_font(font)?, 11.0);
    doc.set_metadata(&Metadata {
        title: Some("Annotations".into()),
        language: Some("en-GB".into()),
        declarations: if declare { vec![WTPDF_REUSE.into(), WTPDF_ACCESSIBILITY.into()] } else { Vec::new() },
        ..Metadata::default()
    })?;
    doc.set_display_doc_title();
    let root = doc.add_element(None, T::Document)?;
    let date = PdfDate::utc(2026, 12, 15, 10, 0, 0)?;
    let mut sheet = Sheet { doc, page: PageBuilder::new(Rect::a4()), font, root, date };
    marked_text(&mut sheet)?;
    notes(&mut sheet)?;
    shapes(&mut sheet)?;
    let first = std::mem::replace(&mut sheet.page, PageBuilder::new(Rect::a4()));
    sheet.doc.add_page(first)?;
    second_page(&mut sheet, style)?;
    let Sheet { mut doc, page, .. } = sheet;
    doc.add_page(page)?;
    doc.finish()
}

/// What another person does with the document.
fn review(bytes: &[u8]) -> telchar::Result<Vec<u8>> {
    let document = Document::open(bytes)?;
    let pages = document.pages()?;
    let annotations = document.annotations(&pages[0])?;
    let find = |subtype: &str| annotations.iter().find(|a| a.subtype == subtype).and_then(|a| a.id).unwrap();
    let (highlight, squiggly) = (find("Highlight"), find("Squiggly"));

    let mut annotator = document.annotate()?;
    let date = PdfDate::utc(2026, 12, 15, 11, 0, 0)?;
    let reply = Annotation::note(LEFT - 25.0, 757.0, NoteIcon::Comment).with_contents("I agree.").with_author("Grace");
    annotator.add(0, reply.with_date(date).in_reply_to(highlight))?;
    annotator.add(0, Annotation::state(AnnotationState::Accepted, "Grace", squiggly).with_date(date))?;

    let font = std::fs::read(format!("{ROOT}tests/fixtures/fonts/Inter-Regular.ttf"))?;
    let font = annotator.builder().add_font(font)?;
    let style = TextStyle::new(annotator.builder().add_field_font(font)?, 12.0);
    let text = Annotation::free_text(Rect::new(LEFT, 400.0, 260.0, 440.0), style, "Added by Grace later");
    annotator.add(1, text.with_author("Grace").with_date(date).with_color(DeviceColor::Rgb(0.85, 1.0, 0.85)))?;
    let stamp = Annotation::stamp(Rect::new(300.0, 400.0, 420.0, 440.0), StampName::Final, font);
    annotator.add(1, stamp.with_author("Grace").with_date(date).with_color(BLUE))?;
    annotator.finish()
}

fn check(bytes: &[u8]) -> telchar::Result<()> {
    let problems = Document::open(bytes)?.check_wtpdf(WtpdfLevel::Accessibility);
    assert!(problems.is_empty(), "{problems:#?}");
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
    let reviewed = review(&bytes)?;
    check(&reviewed)?;

    let folder = format!("{ROOT}examples/output");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(format!("{folder}/annotations.pdf"), &bytes)?;
    std::fs::write(format!("{folder}/annotations-reviewed.pdf"), &reviewed)?;
    println!("wrote examples/output/annotations.pdf and annotations-reviewed.pdf");
    Ok(())
}
