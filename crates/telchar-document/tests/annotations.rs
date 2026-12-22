#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Creating, reading, adding, removing and checking annotations
//! (ISO 32000-2 12.5).

use telchar_document::{
    Annotation, AnnotationInfo, AnnotationKind, AnnotationState, AttachedFile, BlendMode, Callout, Caption,
    DeviceColor, Document, DocumentBuilder, Encryption, EncryptionAlgorithm, Field, FieldFont, FileAttachment,
    FixedPrint, FontId, FormBuilder, Leaders, LineEnding, LineShape, Matrix, NoteIcon, Overlay, PageBuilder,
    Permissions, Quad, Rect, Stamp, StampName, StandardType, TextField, TextMarkup, TextStyle, Widget, WtpdfLevel,
};
use telchar_file::{IncrementalUpdate, PdfFile, Version};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, PdfDate, PdfString};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(400.0, 400.0))
}

fn fonts(doc: &mut DocumentBuilder) -> (FontId, FieldFont) {
    let font = doc.add_font(INTER).unwrap();
    (font, doc.add_field_font(font).unwrap())
}

fn rect() -> Rect {
    Rect::new(100.0, 100.0, 200.0, 150.0)
}

/// Writes one annotation and reads it back.
fn written(make: impl FnOnce(&mut DocumentBuilder) -> Annotation) -> (Vec<u8>, AnnotationInfo) {
    let mut doc = DocumentBuilder::new();
    let annotation = make(&mut doc);
    let mut page = page();
    page.add_annotation(&mut doc, annotation).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let info = read(&bytes).remove(0);
    (bytes, info)
}

fn read(bytes: &[u8]) -> Vec<AnnotationInfo> {
    let doc = Document::open(bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    doc.annotations(&doc.pages().unwrap()[0]).unwrap()
}

fn fails(make: impl FnOnce(&mut DocumentBuilder) -> Annotation) -> String {
    let mut doc = DocumentBuilder::new();
    let annotation = make(&mut doc);
    page().add_annotation(&mut doc, annotation).unwrap_err().to_string()
}

/// The content of the normal appearance and the dictionary of the stream.
fn appearance(bytes: &[u8], info: &AnnotationInfo) -> (String, Dictionary) {
    let file = PdfFile::parse(bytes).unwrap();
    let id = info.dict.get_dictionary("AP").unwrap().get_reference("N").unwrap();
    stream(&file, id)
}

fn stream(file: &PdfFile<'_>, id: ObjectId) -> (String, Dictionary) {
    let Some(IndirectBody::Stream(s)) = file.get(id).unwrap() else { panic!("no stream") };
    (
        String::from_utf8_lossy(
            &telchar_filters::decode_stream(&s, &telchar_filters::DecodeLimits::default()).unwrap(),
        )
        .into_owned(),
        s.dict,
    )
}

fn name(info: &AnnotationInfo, key: &str) -> Option<String> {
    info.dict.get_name(key).map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned())
}

#[test]
fn common_entries() {
    let date = PdfDate::utc(2026, 12, 15, 10, 0, 0).unwrap();
    let (_, info) = written(|_| {
        let mut a = Annotation::note(50.0, 300.0, NoteIcon::Help)
            .with_contents("One\nTwo\r\nThree")
            .with_author("Zoë")
            .with_subject("Subject")
            .with_name("note-1")
            .with_date(date)
            .with_color(DeviceColor::Rgb(0.5, 0.25, 1.0));
        a.locked = true;
        a.language = Some("en".into());
        a
    });
    assert_eq!(info.subtype, "Text");
    // Table 175: an icon of constant size, placed by its upper left corner.
    assert_eq!(info.rect, Rect::new(50.0, 280.0, 70.0, 300.0));
    // 12.5.6.2: paragraphs are separated by carriage returns.
    assert_eq!(info.contents.as_deref(), Some("One\rTwo\rThree"));
    assert_eq!((info.author.as_deref(), info.subject.as_deref()), (Some("Zoë"), Some("Subject")));
    assert_eq!(info.name.as_deref(), Some("note-1"));
    assert_eq!(info.created, Some(date));
    assert_eq!(PdfDate::parse(info.modified.as_deref().unwrap()).unwrap(), date);
    assert_eq!(info.color, Some(DeviceColor::Rgb(0.5, 0.25, 1.0)));
    // Print, NoZoom, NoRotate, Locked.
    assert_eq!(info.flags, 4 | 8 | 16 | 128);
    assert!(info.has_appearance && info.popup.is_none());
    assert_eq!(name(&info, "Name").as_deref(), Some("Help"));
    assert!(info.dict.get_reference("P").is_some());
}

#[test]
fn every_icon_and_ending_can_be_drawn() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    for (i, icon) in [
        NoteIcon::Comment,
        NoteIcon::Key,
        NoteIcon::Note,
        NoteIcon::Help,
        NoteIcon::NewParagraph,
        NoteIcon::Paragraph,
        NoteIcon::Insert,
    ]
    .into_iter()
    .enumerate()
    {
        let color = (i % 2 == 0).then_some(DeviceColor::WHITE);
        page.add_annotation(&mut doc, Annotation::note(10.0, 300.0, icon).with_color(color)).unwrap();
    }
    for ending in [
        LineEnding::None,
        LineEnding::Square,
        LineEnding::Circle,
        LineEnding::Diamond,
        LineEnding::OpenArrow,
        LineEnding::ClosedArrow,
        LineEnding::Butt,
        LineEnding::ReverseOpenArrow,
        LineEnding::ReverseClosedArrow,
        LineEnding::Slash,
    ] {
        let line = AnnotationKind::PolyLine {
            vertices: vec![(20.0, 20.0), (80.0, 90.0)],
            endings: (ending, ending),
            interior: None,
        };
        page.add_annotation(&mut doc, Annotation::new(line)).unwrap();
    }
    doc.add_page(page).unwrap();
    assert_eq!(read(&doc.finish().unwrap()).len(), 17);
}

#[test]
fn replies_groups_states_and_windows() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let marked =
        Annotation::markup(TextMarkup::StrikeOut, [rect()]).with_popup(Rect::new(10.0, 10.0, 90.0, 60.0), true);
    let first = page.add_annotation(&mut doc, marked).unwrap();
    let reply = page.add_annotation(&mut doc, Annotation::note(5.0, 50.0, NoteIcon::Note).in_reply_to(first)).unwrap();
    page.add_annotation(&mut doc, Annotation::state(AnnotationState::Rejected, "Ada", first)).unwrap();
    let caret = page.add_annotation(&mut doc, Annotation::caret(rect()).grouped_with(first)).unwrap();

    // The primary annotation of a group has no IRT (12.5.6.2).
    assert!(page.add_annotation(&mut doc, Annotation::caret(rect()).grouped_with(reply)).is_err());
    // Replies stay on the page.
    let mut other = PageBuilder::new(Rect::a5());
    assert!(other.add_annotation(&mut doc, Annotation::caret(rect()).in_reply_to(first)).is_err());
    doc.add_page(page).unwrap();

    let all = read(&doc.finish().unwrap());
    let kinds: Vec<&str> = all.iter().map(|a| a.subtype.as_str()).collect();
    assert_eq!(kinds, ["StrikeOut", "Popup", "Text", "Text", "Caret"]);
    assert_eq!(all[0].popup, all[1].id);
    assert_eq!(all[1].dict.get_reference("Parent"), all[0].id.map(|id| id.object()));
    assert!(!all[1].has_appearance);
    assert_eq!((all[2].reply_to, all[2].grouped), (all[0].id, false));
    assert_eq!(all[3].state.as_deref(), Some("Rejected"));
    assert_eq!(all[3].flags & 2, 2, "states are not shown");
    assert_eq!((all[4].reply_to, all[4].grouped), (all[0].id, true));
    assert_eq!(all[4].id.unwrap().object(), caret.object());
}

#[test]
fn marked_text() {
    let quads = [Quad::from(rect()), Quad::rotated(300.0, 100.0, 50.0, 10.0, std::f64::consts::FRAC_PI_2)];
    let (bytes, info) = written(|_| Annotation::markup(TextMarkup::Highlight, quads));
    assert_eq!(info.subtype, "Highlight");
    // Figure 84: counterclockwise from the start of the text.
    let points = info.dict.get("QuadPoints").unwrap().as_array().unwrap();
    let points: Vec<f64> = points.iter().take(8).map(|o| o.as_number().unwrap()).collect();
    assert_eq!(points, [100.0, 100.0, 200.0, 100.0, 200.0, 150.0, 100.0, 150.0]);
    assert_eq!(info.quads[0], quads[0]);
    assert_eq!(info.rect, Rect::new(100.0, 100.0, 300.0, 150.0));

    // The colour is multiplied with the text below.
    let (content, dict) = appearance(&bytes, &info);
    assert!(content.contains("gs"), "{content}");
    let file = PdfFile::parse(&bytes).unwrap();
    let states = dict.get_dictionary("Resources").unwrap().get_dictionary("ExtGState").unwrap();
    let state = file.resolve(states.iter().next().unwrap().1).unwrap();
    let mode = state.as_dictionary().unwrap().get_name("BM").unwrap().clone();
    assert_eq!(mode.as_bytes(), BlendMode::Multiply.name().as_bytes());

    assert!(fails(|_| Annotation::markup(TextMarkup::Underline, Vec::<Quad>::new())).contains("points"));
    let broken = Quad([(f64::NAN, 0.0); 4]);
    assert!(fails(|_| Annotation::markup(TextMarkup::Underline, [broken])).contains("finite"));
}

#[test]
fn lines_with_leaders_and_captions() {
    let shape = LineShape {
        start: (100.0, 100.0),
        end: (300.0, 100.0),
        endings: (LineEnding::None, LineEnding::None),
        interior: None,
        leaders: Some(Leaders { length: 50.0, extension: 10.0, offset: 5.0 }),
        caption: None,
        dimension: true,
    };
    // Figure 80: positive leader lines put the line to the left of its
    // direction, here above the measured points.
    let (bytes, info) = written(|_| Annotation::new(AnnotationKind::Line(shape)));
    assert_eq!(info.paths, [vec![(100.0, 100.0), (300.0, 100.0)]]);
    assert_eq!(name(&info, "IT").as_deref(), Some("LineDimension"));
    assert!(info.rect.ury > 164.0 && info.rect.ury < 167.0 && info.rect.lly > 99.0, "{:?}", info.rect);
    let (content, _) = appearance(&bytes, &info);
    assert!(content.contains("100 155 m\n300 155 l"), "{content}");
    assert!(content.contains("100 105 m\n100 165 l"), "{content}");

    let below = Leaders { length: -50.0, extension: 10.0, offset: 5.0 };
    let (_, info) = written(|_| Annotation::new(AnnotationKind::Line(LineShape { leaders: Some(below), ..shape })));
    assert!(info.rect.lly < 36.0 && info.rect.ury < 101.0);

    // The caption interrupts the line, or stands above it if it is too long.
    let plain = LineShape { leaders: None, dimension: false, ..shape };
    for (text, pieces) in [("5 m", 2), ("A caption that is much longer than the line that it belongs to", 1)] {
        let (bytes, info) = written(|doc| {
            let font = doc.add_font(INTER).unwrap();
            let caption = Some(Caption::new(font, 10.0));
            Annotation::new(AnnotationKind::Line(LineShape { caption, ..plain })).with_contents(text)
        });
        let (content, _) = appearance(&bytes, &info);
        assert_eq!(content.lines().filter(|l| l.ends_with(" m")).count(), pieces, "{content}");
        assert!(content.contains("TJ") || content.contains("Tj"));
        assert_eq!(info.dict.get("Cap"), Some(&Object::Boolean(true)));
    }
    let captioned = |doc: &mut DocumentBuilder| {
        let caption = Some(Caption::new(doc.add_font(INTER).unwrap(), 10.0));
        Annotation::new(AnnotationKind::Line(LineShape { caption, ..plain }))
    };
    assert!(fails(captioned).contains("contents"));
    let wrong = Leaders { length: 1.0, extension: -1.0, offset: 0.0 };
    assert!(
        fails(|_| Annotation::new(AnnotationKind::Line(LineShape { leaders: Some(wrong), ..plain })))
            .contains("Table 178")
    );
    // An arrow says that it is one.
    let (_, info) = written(|_| Annotation::arrow((10.0, 10.0), (50.0, 50.0)));
    assert_eq!(name(&info, "IT").as_deref(), Some("LineArrow"));
}

#[test]
fn shapes() {
    let (bytes, info) = written(|_| Annotation::rectangle(rect()).with_line_width(4.0).with_dash(3.0, 2.0));
    assert_eq!((info.subtype.as_str(), info.rect), ("Square", rect()));
    // The border is completely inside of the rectangle (12.5.4).
    let (content, _) = appearance(&bytes, &info);
    assert!(content.contains("102 102 96 46 re") && content.contains("[3 2] 0 d"), "{content}");
    let border = info.dict.get_dictionary("BS").unwrap();
    assert_eq!((border.get_integer("W"), border.get_name("S").unwrap().as_bytes()), (Some(4), &b"D"[..]));

    let cloud = |cloud| AnnotationKind::Ellipse { rect: rect(), interior: Some(DeviceColor::WHITE), cloud };
    let (_, info) = written(|_| Annotation::new(cloud(Some(1.5))));
    assert_eq!(info.subtype, "Circle");
    assert!(info.dict.contains_key("BE") && info.dict.contains_key("RD"));
    assert!(fails(|_| Annotation::new(cloud(Some(2.5)))).contains("Table 169"));
    assert!(fails(|_| Annotation::new(cloud(Some(f64::NAN)))).contains("Table 169"));

    let (_, info) = written(|_| Annotation::polygon([(0.0, 0.0), (10.0, 0.0), (5.0, 8.0)]).with_color(None));
    assert_eq!(info.paths[0].len(), 3);
    assert_eq!(info.color, None);
    assert!(fails(|_| Annotation::polygon([(0.0, 0.0), (10.0, 0.0)])).contains("at least 3"));
    assert!(fails(|_| Annotation::rectangle(Rect::new(1.0, 1.0, 1.0, 5.0))).contains("12.5.2"));
    assert!(fails(|_| Annotation::rectangle(rect()).with_line_width(-1.0)).contains("Table 168"));
    assert!(fails(|_| Annotation::rectangle(rect()).with_line_width(60.0)).contains("not empty"));
    assert!(fails(|_| Annotation::rectangle(rect()).with_dash(0.0, 0.0)).contains("8.4.3.6"));
    assert!(fails(|_| Annotation::rectangle(rect()).with_color(DeviceColor::Gray(2.0))).contains("0.0 and 1.0"));
    assert!(fails(|_| Annotation::rectangle(rect()).with_opacity(1.5)).contains("opacity"));

    let (bytes, info) = written(|_| Annotation::ink([vec![(5.0, 5.0), (9.0, 9.0), (12.0, 5.0)], vec![(20.0, 20.0)]]));
    assert_eq!(info.paths.len(), 2);
    assert!(appearance(&bytes, &info).0.contains("20 20 m\n20 20 l"), "a dot");
    assert!(fails(|_| Annotation::ink(Vec::new())).contains("Table 185"));
}

#[test]
fn opacity_applies_to_the_whole_drawing() {
    let (bytes, info) = written(|_| Annotation::rectangle(rect()).with_opacity(0.5));
    assert_eq!(info.opacity, 0.5);
    let (content, dict) = appearance(&bytes, &info);
    assert!(!content.contains("re"));
    let file = PdfFile::parse(&bytes).unwrap();
    let objects = dict.get_dictionary("Resources").unwrap().get_dictionary("XObject").unwrap();
    let (_, group) = stream(&file, objects.iter().next().unwrap().1.as_reference().unwrap());
    assert!(group.contains_key("Group"));
}

#[test]
fn text_boxes() {
    let (bytes, info) = written(|doc| {
        let (_, font) = fonts(doc);
        let style = TextStyle { color: DeviceColor::Rgb(0.0, 0.0, 1.0), ..TextStyle::new(font, 10.0) };
        let mut a = Annotation::free_text(rect(), style, "Some words\nand more").with_color(DeviceColor::WHITE);
        if let AnnotationKind::FreeText(text) = &mut a.kind {
            let ending = LineEnding::ClosedArrow;
            text.callout = Some(Callout { target: (20.0, 20.0), knee: None, end: (100.0, 120.0), ending });
        }
        a
    });
    assert_eq!(name(&info, "IT").as_deref(), Some("FreeTextCallout"));
    // The rectangle encloses the callout line, RD leads to the text box.
    assert!(info.rect.llx < 20.0 && info.rect.lly < 20.0);
    let rd = info.dict.get("RD").unwrap().as_array().unwrap();
    let rd: Vec<f64> = rd.iter().map(|o| o.as_number().unwrap()).collect();
    assert!((info.rect.llx + rd[0] - 100.0).abs() < 1e-6 && (info.rect.lly + rd[3] - 100.0).abs() < 1e-6);
    assert_eq!(rd[1..3], [0.0, 0.0]);
    let (content, _) = appearance(&bytes, &info);
    assert_eq!(content.matches(" Tj").count(), 2, "{content}");
    // The font of DA is in the default resources (12.7.4.3).
    let doc = Document::open(&bytes).unwrap();
    let form = doc.catalog().get("AcroForm").unwrap();
    let form = doc.file().resolve(form).unwrap().as_dictionary().unwrap().clone();
    assert!(form.get_dictionary("DR").unwrap().get_dictionary("Font").unwrap().contains_key("FF1"));
    assert_eq!(doc.form().unwrap().unwrap().fields.len(), 0);

    let text = |size: f64, text: &'static str| {
        move |doc: &mut DocumentBuilder| {
            let (_, font) = fonts(doc);
            Annotation::free_text(rect(), TextStyle::new(font, size), text)
        }
    };
    assert!(fails(text(40.0, "These words are too large")).contains("does not fit"));
    assert!(fails(text(10.0, "\u{4E2D}")).contains("U+4E2D"));
    assert!(fails(|doc| text(10.0, "x")(doc).with_popup(rect(), false)).contains("no popup"));
}

#[test]
fn stamps() {
    let stamp = |name: StampName| {
        move |doc: &mut DocumentBuilder| {
            let font = doc.add_font(INTER).unwrap();
            Annotation::stamp(rect(), name, font)
        }
    };
    let kind = stamp(StampName::NotForPublicRelease)(&mut DocumentBuilder::new()).kind;
    let AnnotationKind::Stamp { stamp: Stamp::Text { text, .. }, .. } = kind else { panic!() };
    assert_eq!(text, "NOT FOR PUBLIC RELEASE");
    let (_, info) = written(stamp(StampName::Custom("Paid".into())));
    assert_eq!(name(&info, "Name").as_deref(), Some("Paid"));

    // Other content: an intent instead of a name (Table 184).
    let (bytes, info) = written(|doc| {
        let mut form = FormBuilder::new(Rect::from_size(10.0, 10.0));
        form.content().rect(0.0, 0.0, 10.0, 10.0).stroke();
        let form = doc.add_form(form).unwrap();
        Annotation::new(AnnotationKind::Stamp { rect: rect(), stamp: Stamp::Snapshot(form) }).with_opacity(0.5)
    });
    assert_eq!((name(&info, "IT").as_deref(), name(&info, "Name")), (Some("StampSnapshot"), None));
    // The form is scaled to the rectangle inside of the group.
    let file = PdfFile::parse(&bytes).unwrap();
    let (_, dict) = appearance(&bytes, &info);
    let objects = dict.get_dictionary("Resources").unwrap().get_dictionary("XObject").unwrap();
    let (content, _) = stream(&file, objects.iter().next().unwrap().1.as_reference().unwrap());
    assert!(content.starts_with("10 0 0 5 100 100 cm"), "{content}");

    let wrong = |stamp: fn(ObjectId) -> Stamp| {
        move |doc: &mut DocumentBuilder| {
            let object = doc.add_object(Dictionary::new());
            Annotation::new(AnnotationKind::Stamp { rect: rect(), stamp: stamp(object) })
        }
    };
    assert!(fails(wrong(Stamp::Image)).contains("image XObject"));
    assert!(fails(wrong(Stamp::Snapshot)).contains("form XObject"));
}

#[test]
fn watermarks_printer_marks_files_and_redactions() {
    let form = |doc: &mut DocumentBuilder| doc.add_form(FormBuilder::new(Rect::from_size(10.0, 10.0))).unwrap();
    let fixed = FixedPrint { matrix: Matrix::translate(72.0, -72.0), horizontal: 0.0, vertical: 1.0 };
    let watermark = |doc: &mut DocumentBuilder| {
        let form = form(doc);
        Annotation::new(AnnotationKind::Watermark { rect: rect(), form, fixed_print: Some(fixed) })
    };
    let (_, info) = written(watermark);
    let entry = info.dict.get_dictionary("FixedPrint").unwrap();
    assert!(entry.has_type("FixedPrint") && entry.get("V").unwrap().as_number() == Some(1.0));
    assert!(fails(|doc| watermark(doc).with_author("Ada")).contains("Table 172"));

    let mark = |doc: &mut DocumentBuilder| {
        let form = form(doc);
        Annotation::new(AnnotationKind::PrinterMark {
            rect: rect(),
            form,
            name: Some("ColorBar".into()),
            alternatives: Vec::new(),
        })
    };
    let (_, info) = written(mark);
    // 14.11.3: Print and ReadOnly.
    assert_eq!((info.flags, name(&info, "MN").as_deref()), (68, Some("ColorBar")));
    assert!(
        fails(|doc| {
            let mut a = mark(doc);
            a.print = false;
            a
        })
        .contains("14.11.3")
    );

    let (_, info) = written(|doc| {
        let file = doc.add_file(&AttachedFile::embedded("a.txt", "text")).unwrap();
        Annotation::new(AnnotationKind::File(FileAttachment::new(rect(), file))).with_author("Ada")
    });
    assert_eq!((info.subtype.as_str(), info.author.as_deref()), ("FileAttachment", Some("Ada")));
    assert!(info.dict.contains_key("FS"));

    let (_, info) = written(|doc| {
        let (_, font) = fonts(doc);
        let overlay = Overlay { text: "removed".into(), style: TextStyle::new(font, 10.0), repeat: true };
        let areas = vec![Quad::from(rect())];
        Annotation::new(AnnotationKind::Redaction {
            areas,
            interior: Some([0.0; 3]),
            overlay: Some(overlay),
            form: None,
        })
    });
    assert_eq!(info.subtype, "Redact");
    assert!(["DA", "OverlayText", "Repeat", "IC", "QuadPoints"].iter().all(|k| info.dict.contains_key(k)));
}

#[test]
fn versions_and_names() {
    let mut doc = DocumentBuilder::with_version(Version { major: 1, minor: 7 });
    let mut page = page();
    let mut a = Annotation::caret(rect()).with_name("a");
    page.add_annotation(&mut doc, a.clone()).unwrap();
    assert!(page.add_annotation(&mut doc, a.clone()).unwrap_err().to_string().contains("unique"));
    a.name = None;
    a.language = Some("de".into());
    assert!(page.add_annotation(&mut doc, a).unwrap_err().to_string().contains("PDF 2.0"));
    let state = Annotation::new(AnnotationKind::State(AnnotationState::Marked));
    assert!(page.add_annotation(&mut doc, state).unwrap_err().to_string().contains("12.5.6.3"));
}

#[test]
fn tagged_annotations() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let annot = doc.add_element(Some(root), StandardType::Annot).unwrap();
    let ink = Annotation::ink([vec![(5.0, 5.0), (50.0, 50.0)]]).with_popup(rect(), false);
    page.add_tagged_annotation(&mut doc, annot, ink).unwrap();
    assert!(page.add_tagged_annotation(&mut doc, root, Annotation::caret(rect())).is_err());
    let form = doc.add_form(FormBuilder::new(Rect::from_size(10.0, 10.0))).unwrap();
    let mark =
        Annotation::new(AnnotationKind::PrinterMark { rect: rect(), form, name: None, alternatives: Vec::new() });
    assert!(page.add_tagged_annotation(&mut doc, annot, mark).is_err());
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let all = read(&bytes);
    assert!(all[0].dict.contains_key("StructParent") && !all[1].dict.contains_key("StructParent"));

    // A drawing without a description is not accessible (WTPDF 8.9.2.4.8).
    let doc = Document::open(&bytes).unwrap();
    let clauses = |level| doc.check_wtpdf(level).into_iter().map(|d| d.clause).collect::<Vec<_>>();
    assert!(clauses(WtpdfLevel::Accessibility).contains(&"WTPDF 8.9.2.4.8"));
    assert!(!clauses(WtpdfLevel::Reuse).contains(&"WTPDF 8.9.2.4.8"));

    // Removing it removes its element.
    let mut annotator = doc.annotate().unwrap();
    annotator.remove(all[0].id.unwrap()).unwrap();
    let bytes = annotator.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    assert_eq!(doc.structure().unwrap().unwrap().elements.len(), 1);
}

/// A document with a form, a highlight and a reply.
fn existing(encryption: Option<Encryption>) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    if let Some(encryption) = encryption {
        doc.set_encryption(encryption).unwrap();
    }
    let (_, font) = fonts(&mut doc);
    let mut page = page();
    let field = doc.add_field(Field::text("name", TextField::new(TextStyle::new(font, 10.0)))).unwrap();
    page.add_widget(&mut doc, field, Widget::new(Rect::new(10.0, 10.0, 90.0, 30.0))).unwrap();
    let marked = Annotation::markup(TextMarkup::Highlight, [rect()]).with_popup(rect(), false).with_name("first");
    let marked = page.add_annotation(&mut doc, marked).unwrap();
    page.add_annotation(&mut doc, Annotation::note(50.0, 50.0, NoteIcon::Note).in_reply_to(marked)).unwrap();
    doc.add_page(page).unwrap();
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    doc.finish().unwrap()
}

#[test]
fn adding_to_existing_documents() {
    let bytes = existing(None);
    let doc = Document::open(&bytes).unwrap();
    let before = read(&bytes);
    let mut annotator = doc.annotate().unwrap();
    let reply = Annotation::note(80.0, 80.0, NoteIcon::Comment).with_contents("New").in_reply_to(before[1].id.unwrap());
    let reply = annotator.add(0, reply).unwrap();
    annotator.add(0, Annotation::state(AnnotationState::Completed, "Ada", reply)).unwrap();
    let font = annotator.builder().add_font(INTER).unwrap();
    let font = annotator.builder().add_field_font(font).unwrap();
    let text = Annotation::free_text(rect(), TextStyle::new(font, 10.0), "Text").with_name("text");
    annotator.add(1, text.clone()).unwrap();

    assert!(annotator.add(2, text.clone()).unwrap_err().to_string().contains("no page 2"));
    assert!(annotator.add(1, text.clone()).unwrap_err().to_string().contains("unique"));
    assert!(annotator.add(0, text.with_name("first")).unwrap_err().to_string().contains("unique"));
    // On another page.
    let wrong = Annotation::caret(rect()).in_reply_to(before[1].id.unwrap());
    assert!(annotator.add(1, wrong).is_err());
    assert!(annotator.remove(before[1].id.unwrap()).unwrap_err().to_string().contains("new reply"));

    let changed = annotator.finish().unwrap();
    assert_eq!(changed[..bytes.len()], bytes[..]);
    let after = read(&changed);
    assert_eq!(after.len(), before.len() + 2);
    assert_eq!(after[4].reply_to, before[1].id);
    assert_eq!(after[5].reply_to, after[4].id);
    let doc = Document::open(&changed).unwrap();
    let pages = doc.pages().unwrap();
    let text = &doc.annotations(&pages[1]).unwrap()[0];
    assert_eq!(text.dict.get_reference("P"), Some(pages[1].id));
    // The new font has another name than the one of the form.
    let Some(Object::String(da)) = text.dict.get("DA") else { panic!() };
    assert!(String::from_utf8_lossy(da.as_bytes()).contains("/FF2 "));
    let form = doc.file().resolve(doc.catalog().get("AcroForm").unwrap()).unwrap();
    let fonts = form.as_dictionary().unwrap().get_dictionary("DR").unwrap().get_dictionary("Font").unwrap();
    assert!(fonts.contains_key("FF1") && fonts.contains_key("FF2"));
    assert_eq!(doc.form().unwrap().unwrap().fields.len(), 1);
}

#[test]
fn removing() {
    let bytes = existing(None);
    let doc = Document::open(&bytes).unwrap();
    let before = read(&bytes);
    let mut annotator = doc.annotate().unwrap();
    assert!(annotator.remove(before[0].id.unwrap()).unwrap_err().to_string().contains("12.5.6.19"));
    annotator.remove(before[1].id.unwrap()).unwrap();
    assert!(annotator.add(0, Annotation::caret(rect()).in_reply_to(before[1].id.unwrap())).is_err());
    // Its name is free again.
    annotator.add(0, Annotation::caret(rect()).with_name("first")).unwrap();
    let after = read(&annotator.finish().unwrap());
    let kinds: Vec<&str> = after.iter().map(|a| a.subtype.as_str()).collect();
    assert_eq!(kinds, ["Widget", "Caret"]);

    assert_eq!(doc.annotate().unwrap().finish().unwrap(), bytes, "nothing changed");
}

#[test]
fn encrypted_documents() {
    let encryption = |permissions| {
        Encryption::new("user", "owner").with_algorithm(EncryptionAlgorithm::Aes256Cbc).with_permissions(permissions)
    };
    let none = Permissions { annotate: false, ..Permissions::NONE };
    let bytes = existing(Some(encryption(none)));
    let doc = Document::open_with_password(&bytes, "user").unwrap();
    assert!(doc.annotate().unwrap_err().to_string().contains("owner password"));
    let bytes = existing(Some(encryption(Permissions { annotate: true, ..none })));
    let doc = Document::open_with_password(&bytes, "user").unwrap();
    let mut annotator = doc.annotate().unwrap();
    annotator.add(0, Annotation::caret(rect()).with_contents("secret")).unwrap();
    let changed = annotator.finish().unwrap();
    let doc = Document::open_with_password(&changed, "user").unwrap();
    assert_eq!(doc.check(), vec![]);
    let all = doc.annotations(&doc.pages().unwrap()[0]).unwrap();
    assert_eq!(all.last().unwrap().contents.as_deref(), Some("secret"));
}

/// Changes the dictionary of the first annotation and returns the clauses
/// of the diagnostics.
fn clauses(
    make: impl FnOnce(&mut DocumentBuilder) -> Annotation,
    change: impl FnOnce(&mut Dictionary),
) -> Vec<&'static str> {
    let (bytes, info) = written(make);
    let file = PdfFile::parse(&bytes).unwrap();
    let mut update = IncrementalUpdate::new(&file);
    let mut dict = info.dict.clone();
    change(&mut dict);
    update.set(info.id.unwrap().object(), dict).unwrap();
    let bytes = update.write().unwrap();
    let mut clauses: Vec<_> = Document::open(&bytes).unwrap().check().into_iter().map(|d| d.clause).collect();
    clauses.dedup();
    clauses
}

#[test]
fn diagnostics() {
    let caret = |_: &mut DocumentBuilder| Annotation::caret(rect());
    let array = |v: &[i64]| Object::Array(v.iter().map(|&i| i.into()).collect());
    assert_eq!(clauses(caret, |d| d.set("X", 1)), Vec::<&str>::new());
    for (key, value, clause) in [
        ("AP", Object::Null, "12.5.2"),
        ("Subtype", Object::Null, "12.5.2"),
        ("Rect", array(&[1, 2]), "12.5.2"),
        ("C", array(&[1, 2]), "12.5.2"),
        ("C", array(&[5]), "12.5.2"),
        ("CA", 3.into(), "12.5.2"),
        ("F", 4096.into(), "12.5.3"),
        ("AP", Dictionary::new().into(), "12.5.5"),
        ("IRT", ObjectId::new(1, 0).unwrap().into(), "12.5.6.2"),
        ("RT", Object::name("R"), "12.5.6.2"),
        ("Popup", ObjectId::new(1, 0).unwrap().into(), "12.5.6.2"),
        ("RD", array(&[60, 0, 60, 0]), "12.5.6.8"),
        ("RD", array(&[-1, 0, 0, 0]), "12.5.6.8"),
        ("P", ObjectId::new(1, 0).unwrap().into(), "12.5.2"),
        ("BE", Dictionary::new().with("I", 5).into(), "12.5.4"),
        ("LE", array(&[1, 2]), "12.5.6.7"),
    ] {
        let found = clauses(caret, |d| {
            if value == Object::Null {
                d.remove(key.as_bytes());
            } else {
                d.set(key, value.clone());
            }
        });
        assert_eq!(found, [clause], "{key} {value:?}");
    }
    let remove = |key: &'static str| move |d: &mut Dictionary| drop(d.remove(key.as_bytes()));
    let highlight = |_: &mut DocumentBuilder| Annotation::markup(TextMarkup::Highlight, [rect()]);
    assert_eq!(clauses(highlight, remove("QuadPoints")), ["12.5.6.10"]);
    let line = |_: &mut DocumentBuilder| Annotation::line((1.0, 1.0), (50.0, 50.0));
    assert_eq!(clauses(line, remove("L")), ["12.5.6.7"]);
    assert_eq!(clauses(line, |d| d.set("LLE", 2)), ["12.5.6.7"]);
    assert_eq!(clauses(line, |d| d.set("IT", Object::name("PolygonCloud"))), ["12.5.6.2"]);
    let polygon = |_: &mut DocumentBuilder| Annotation::polygon([(1.0, 1.0), (50.0, 50.0), (1.0, 60.0)]);
    assert_eq!(clauses(polygon, remove("Vertices")), ["12.5.6.9"]);
    let path = Object::Array(vec![array(&[1, 1]), array(&[5, 5]), array(&[1, 2, 3, 4, 5, 6])]);
    // Vertices is ignored if there is a path (errata of Table 181).
    assert_eq!(clauses(polygon, |d| d.set("Path", path.clone())), Vec::<&str>::new());
    let only_path = |d: &mut Dictionary| {
        d.remove(b"Vertices");
        d.set("Path", path.clone());
    };
    assert_eq!(clauses(polygon, only_path), Vec::<&str>::new());
    let ink = |_: &mut DocumentBuilder| Annotation::ink([vec![(1.0, 1.0), (50.0, 50.0)]]);
    assert_eq!(clauses(ink, remove("InkList")), ["12.5.6.13"]);
    let text = |doc: &mut DocumentBuilder| {
        let (_, font) = fonts(doc);
        Annotation::free_text(rect(), TextStyle::new(font, 10.0), "Text")
    };
    assert_eq!(clauses(text, remove("DA")), ["12.5.6.6"]);
    assert_eq!(clauses(text, |d| d.set("DA", PdfString::literal(*b"0 g"))), ["12.7.4.3"]);
    assert_eq!(clauses(text, |d| d.set("CL", array(&[1, 2, 3]))), ["12.5.6.6"]);
    let note = |_: &mut DocumentBuilder| Annotation::note(50.0, 50.0, NoteIcon::Note);
    assert_eq!(clauses(note, |d| d.set("State", PdfString::literal(*b"Marked"))), ["12.5.6.4", "12.5.6.3"]);
    let stamp = |doc: &mut DocumentBuilder| Annotation::stamp(rect(), StampName::Final, doc.add_font(INTER).unwrap());
    assert_eq!(clauses(stamp, |d| d.set("IT", Object::name("StampImage"))), ["12.5.6.12"]);
}

#[test]
fn annotations_belong_to_one_page() {
    let bytes = existing(None);
    let doc = Document::open(&bytes).unwrap();
    let pages = doc.pages().unwrap();
    let mut update = IncrementalUpdate::new(doc.file());
    let mut second = pages[1].dict.clone();
    second.set("Annots", pages[0].dict.get("Annots").unwrap().clone());
    update.set(pages[1].id, second).unwrap();
    let bytes = update.write().unwrap();
    let problems = Document::open(&bytes).unwrap().check();
    assert!(!problems.is_empty() && problems.iter().all(|d| d.clause == "12.5.2"), "{problems:?}");
}

#[test]
fn linearized_annotations() {
    let mut doc = DocumentBuilder::new();
    doc.set_linearized(true);
    for _ in 0..2 {
        let mut page = page();
        let marked = Annotation::markup(TextMarkup::Squiggly, [rect()]).with_popup(rect(), false);
        let marked = page.add_annotation(&mut doc, marked).unwrap();
        page.add_annotation(&mut doc, Annotation::note(9.0, 90.0, NoteIcon::Key).in_reply_to(marked)).unwrap();
        doc.add_page(page).unwrap();
    }
    let bytes = doc.finish().unwrap();
    assert_eq!(read(&bytes).len(), 3);
    assert!(Document::open(&bytes).unwrap().file().is_linearized());
}

/// Files with random errors never cause a panic.
#[test]
fn damaged_annotations() {
    let bytes = {
        let mut doc = DocumentBuilder::new();
        doc.set_compress(false);
        let (font, field_font) = fonts(&mut doc);
        let mut page = page();
        let style = TextStyle::new(field_font, 10.0);
        let first = page.add_annotation(&mut doc, Annotation::free_text(rect(), style, "Text")).unwrap();
        for a in [
            Annotation::markup(TextMarkup::Highlight, [rect()]).in_reply_to(first),
            Annotation::polygon([(1.0, 1.0), (50.0, 50.0), (1.0, 60.0)]),
            Annotation::ink([vec![(1.0, 1.0), (50.0, 50.0)]]),
            Annotation::stamp(rect(), StampName::Sold, font),
            Annotation::state(AnnotationState::Marked, "Ada", first),
        ] {
            page.add_annotation(&mut doc, a).unwrap();
        }
        doc.add_page(page).unwrap();
        doc.finish().unwrap()
    };
    // Only the part with dictionaries, not the font program.
    let places: Vec<usize> =
        bytes.windows(8).enumerate().filter(|(_, w)| w.starts_with(b"/Subtype")).map(|(i, _)| i).collect();
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let mut opened = 0;
    for _ in 0..400 {
        let mut damaged = bytes.clone();
        for _ in 0..1 + random(4) {
            let at = (places[random(places.len())] + random(300)).saturating_sub(100).min(bytes.len() - 1);
            damaged[at] = b"0123456789/[]()<> Rabc-."[random(24)];
        }
        let Ok(doc) = Document::open(&damaged) else { continue };
        let _ = doc.check();
        let Ok(pages) = doc.pages() else { continue };
        let Ok(all) = doc.annotations(&pages[0]) else { continue };
        opened += 1;
        let Ok(mut annotator) = doc.annotate() else { continue };
        for a in all.iter().filter_map(|a| a.id) {
            let _ = annotator.add(0, Annotation::caret(rect()).in_reply_to(a));
            let _ = annotator.remove(a);
        }
        let _ = annotator.finish();
    }
    assert!(opened > 100, "{opened}");
}

/// Entries of `Annots` whose object does not exist do not prevent that others
/// are removed, and replies to replies go as well.
#[test]
fn removing_with_damaged_entries() {
    let bytes = existing(None);
    let doc = Document::open(&bytes).unwrap();
    let pages = doc.pages().unwrap();
    let mut annotator = doc.annotate().unwrap();
    let reply = read(&bytes)[2].id.unwrap();
    annotator.add(0, Annotation::note(9.0, 9.0, NoteIcon::Note).in_reply_to(reply)).unwrap();
    let bytes = annotator.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let mut page = doc.pages().unwrap()[0].dict.clone();
    let Object::Array(mut entries) = doc.file().resolve(page.get("Annots").unwrap()).unwrap() else { panic!() };
    entries.reverse();
    entries.push(Object::Reference(ObjectId { number: 9999, generation: 0 }));
    page.set("Annots", Object::Array(entries));
    let mut update = IncrementalUpdate::new(doc.file());
    update.set(pages[0].id, page).unwrap();
    let bytes = update.write().unwrap();

    let doc = Document::open(&bytes).unwrap();
    let marked = before_named(&doc, "first");
    let mut annotator = doc.annotate().unwrap();
    annotator.remove(marked).unwrap();
    let bytes = annotator.finish().unwrap();
    let left = Document::open(&bytes).unwrap();
    let page = &left.pages().unwrap()[0];
    let Object::Array(entries) = left.file().resolve(page.dict.get("Annots").unwrap()).unwrap() else { panic!() };
    let kinds: Vec<_> =
        entries.iter().filter_map(|o| left.file().resolve(o).unwrap().as_dictionary().cloned()).collect();
    assert_eq!(kinds.iter().map(|d| d.get_name("Subtype").unwrap().as_bytes()).collect::<Vec<_>>(), [b"Widget"]);
}

fn before_named(doc: &Document<'_>, name: &str) -> telchar_document::AnnotationId {
    let page = doc.pages().unwrap().remove(0);
    let entries = doc.file().resolve(page.dict.get("Annots").unwrap()).unwrap();
    let all = doc.annotations(&page).unwrap();
    assert!(all.len() < entries.as_array().unwrap().len());
    all.iter().find(|a| a.name.as_deref() == Some(name)).unwrap().id.unwrap()
}

/// The last key that the parent tree can have (14.7.5.4).
#[test]
fn last_key_of_the_parent_tree() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let annot = doc.add_element(Some(root), StandardType::Annot).unwrap();
    page.add_tagged_annotation(&mut doc, annot, Annotation::caret(rect())).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let id = doc.catalog().get_reference("StructTreeRoot").unwrap();
    let mut tree = doc.file().get_dictionary(id).unwrap();
    tree.set("ParentTreeNextKey", i64::MAX - 1);
    let mut update = IncrementalUpdate::new(doc.file());
    update.set(id, tree).unwrap();
    let bytes = update.write().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let parent = doc.structure().unwrap().unwrap().elements[0].id.unwrap();
    let mut annotator = doc.annotate().unwrap();
    annotator.add_tagged(0, Annotation::caret(rect()), parent).unwrap();
    let changed = annotator.finish().unwrap();
    assert_eq!(read(&changed)[1].dict.get_integer("StructParent"), Some(i64::MAX - 1));
}

/// Keys of the parent tree are left over in documents that have lost their
/// structure.
#[test]
fn removing_without_structure() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let annot = doc.add_element(Some(root), StandardType::Annot).unwrap();
    page.add_tagged_annotation(&mut doc, annot, Annotation::caret(rect())).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let mut catalog = doc.catalog().clone();
    catalog.remove(b"StructTreeRoot");
    let mut update = IncrementalUpdate::new(doc.file());
    update.set(doc.file().trailer().get_reference("Root").unwrap(), catalog).unwrap();
    let bytes = update.write().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let all = |doc: &Document<'_>| doc.annotations(&doc.pages().unwrap()[0]).unwrap();
    let found = all(&doc).remove(0);
    assert!(found.dict.contains_key("StructParent"));
    let mut annotator = doc.annotate().unwrap();
    annotator.remove(found.id.unwrap()).unwrap();
    let bytes = annotator.finish().unwrap();
    assert!(all(&Document::open(&bytes).unwrap()).is_empty());
}

#[test]
fn a_copy_of_a_page_cannot_have_the_same_annotations() {
    let mut doc = DocumentBuilder::new();
    let mut first = page();
    first.add_annotation(&mut doc, Annotation::note(10.0, 10.0, NoteIcon::default())).unwrap();
    doc.add_page(first.clone()).unwrap();
    doc.add_page(first).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("12.5.2"));
}

#[test]
fn a_page_with_annotations_that_was_not_added_is_a_clear_error() {
    let mut doc = DocumentBuilder::new();
    let mut lost = page();
    lost.add_annotation(&mut doc, Annotation::note(10.0, 10.0, NoteIcon::default())).unwrap();
    doc.add_page(page()).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("a page with an annotation was not added"));
}
