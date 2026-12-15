#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Borders, curves, own appearances and icons, blend modes, links and
//! projection annotations (ISO 32000-2 12.5.2 to 12.5.6).

use telchar_document::{
    Annotation, AnnotationBlend, AnnotationBorder, AnnotationInfo, AnnotationKind, AnnotationState, Appearances,
    AttachedFile, BlendMode, BorderStyle, CurvedPath, Destination, DeviceColor, Document, DocumentBuilder,
    FileAttachment, FormBuilder, Highlight, Layer, LayerConfiguration, LineEnding, Link, ListMode, NoteIcon,
    PageBuilder, Quad, Rect, RectilinearMeasure, Stamp, Target, TextMarkup, TextStyle, View,
};
use telchar_file::{IncrementalUpdate, PdfFile, Version};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const RED: DeviceColor = DeviceColor::Rgb(1.0, 0.0, 0.0);

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(400.0, 400.0))
}

fn rect() -> Rect {
    Rect::new(100.0, 100.0, 200.0, 150.0)
}

fn read(bytes: &[u8]) -> Vec<AnnotationInfo> {
    let doc = Document::open(bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    doc.annotations(&doc.pages().unwrap()[0]).unwrap()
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

fn fails_in(version: Version, make: impl FnOnce(&mut DocumentBuilder) -> Annotation) -> String {
    let mut doc = DocumentBuilder::with_version(version);
    let annotation = make(&mut doc);
    page().add_annotation(&mut doc, annotation).unwrap_err().to_string()
}

fn fails(make: impl FnOnce(&mut DocumentBuilder) -> Annotation) -> String {
    fails_in(Version::PDF_2_0, make)
}

fn written_link(link: Link) -> (Vec<u8>, AnnotationInfo) {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    page.add_link_annotation(link);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let info = read(&bytes).remove(0);
    (bytes, info)
}

fn link_fails(link: Link) -> String {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    page.add_link_annotation(link);
    doc.add_page(page).unwrap();
    doc.finish().unwrap_err().to_string()
}

fn link() -> Link {
    Link::new(rect(), Target::Destination(Destination { page: 0, view: View::Fit }))
}

/// A form with one filled square of this size.
fn form(doc: &mut DocumentBuilder, width: f64, height: f64) -> ObjectId {
    let mut form = FormBuilder::new(Rect::from_size(width, height));
    form.content().fill_gray(0.5).rect(0.0, 0.0, width, height).fill(telchar_document::FillRule::NonZero);
    doc.add_form(form).unwrap()
}

/// The content of an appearance, and its dictionary.
fn appearance(bytes: &[u8], info: &AnnotationInfo, key: &str) -> (String, Dictionary) {
    let file = PdfFile::parse(bytes).unwrap();
    let id = info.dict.get_dictionary("AP").unwrap().get_reference(key).unwrap();
    let Some(IndirectBody::Stream(s)) = file.get(id).unwrap() else { panic!("no stream") };
    let data = telchar_filters::decode_stream(&s, &telchar_filters::DecodeLimits::default()).unwrap();
    (String::from_utf8_lossy(&data).into_owned(), s.dict)
}

fn array(values: &[f64]) -> Object {
    Object::Array(
        values.iter().map(|&v| if v.fract() == 0.0 { Object::from(v as i64) } else { Object::Real(v) }).collect(),
    )
}

#[test]
fn styles_of_borders_table_168() {
    for (style, name, dashes) in [
        (BorderStyle::Solid, "S", None),
        (BorderStyle::Dashed(vec![3.0, 2.0, 1.0]), "D", Some(array(&[3.0, 2.0, 1.0]))),
        (BorderStyle::Beveled, "B", None),
        (BorderStyle::Inset, "I", None),
        (BorderStyle::Underline, "U", None),
    ] {
        let (bytes, info) =
            written(|_| Annotation::rectangle(rect()).with_line_width(2.0).with_border_style(style.clone()));
        let bs = info.dict.get_dictionary("BS").unwrap();
        assert!(bs.get_name("S").is_some_and(|s| *s == name));
        assert_eq!(bs.get("D"), dashes.as_ref());
        assert_eq!(info.border, AnnotationBorder::new(2.0, style.clone()));
        let (content, _) = appearance(&bytes, &info, "N");
        match style {
            BorderStyle::Dashed(_) => assert!(content.contains("[3 2 1] 0 d"), "{content}"),
            BorderStyle::Beveled => assert!(content.contains("1 g") && content.contains("0.5 g"), "{content}"),
            BorderStyle::Inset => assert!(content.contains("0.5 g") && content.contains("0.75 g"), "{content}"),
            // The line is completely inside of the rectangle.
            BorderStyle::Underline => assert!(content.contains("100 101 m\n200 101 l"), "{content}"),
            BorderStyle::Solid => assert!(content.contains("101 101 98 48 re"), "{content}"),
        }
    }
    // Text keeps its distance from broader borders.
    let text = |style: BorderStyle| {
        let (bytes, info) = written(|doc| {
            let font = doc.add_font(INTER).unwrap();
            let style_of_text = TextStyle::new(doc.add_field_font(font).unwrap(), 10.0);
            Annotation::free_text(rect(), style_of_text, "Text").with_line_width(3.0).with_border_style(style)
        });
        let (content, _) = appearance(&bytes, &info, "N");
        content.lines().find(|l| l.ends_with("Tm") || l.ends_with("Td")).unwrap().to_owned()
    };
    assert_ne!(text(BorderStyle::Solid), text(BorderStyle::Beveled));
    let place = |corners: f64| {
        let (bytes, info) = written(|doc| {
            let font = doc.add_font(INTER).unwrap();
            let style = TextStyle::new(doc.add_field_font(font).unwrap(), 10.0);
            Annotation::free_text(rect(), style, "Text").with_corners(corners, corners)
        });
        let (content, _) = appearance(&bytes, &info, "N");
        content.lines().find(|l| l.ends_with("Tm") || l.ends_with("Td")).unwrap().to_owned()
    };
    assert_ne!(place(1.0), place(30.0), "text stays inside of round corners");

    // Lines and ellipses have no such borders, and dashes shall be valid.
    let beveled = |a: Annotation| fails(|_| a.with_border_style(BorderStyle::Beveled));
    assert!(beveled(Annotation::ellipse(rect())).contains("12.5.4"));
    assert!(beveled(Annotation::line((0.0, 0.0), (9.0, 9.0))).contains("12.5.4"));
    assert!(beveled(Annotation::caret(rect())).contains("12.5.4"));
    let cloud = AnnotationKind::Rectangle { rect: rect(), interior: None, cloud: Some(1.0) };
    assert!(beveled(Annotation::new(cloud)).contains("12.5.4"));
    for dashes in [vec![], vec![0.0], vec![-1.0, 2.0], vec![f64::INFINITY]] {
        let message = fails(|_| Annotation::ellipse(rect()).with_border_style(BorderStyle::Dashed(dashes)));
        assert!(message.contains("8.4.3.6"), "{message}");
    }
}

#[test]
fn round_corners() {
    let (bytes, info) = written(|_| Annotation::rectangle(rect()).with_corners(10.0, 5.0).with_dash(3.0, 2.0));
    // BS would take precedence.
    assert!(!info.dict.contains_key("BS"));
    let expected = [10.0, 5.0, 1.0].map(|v: f64| Object::from(v as i64));
    assert_eq!(info.dict.get_array("Border").unwrap()[..3], expected);
    assert_eq!(info.dict.get_array("Border").unwrap()[3], array(&[3.0, 2.0]));
    assert_eq!(info.border.corners, Some((10.0, 5.0)));
    assert_eq!(info.border.style, BorderStyle::Dashed(vec![3.0, 2.0]));
    let (content, _) = appearance(&bytes, &info, "N");
    assert_eq!(content.matches(" c\n").count(), 4, "{content}");
    // Radii that are too large make a pill.
    let (_, info) = written(|_| Annotation::rectangle(rect()).with_corners(1000.0, 1000.0));
    assert_eq!(info.border.corners, Some((1000.0, 1000.0)));

    let bad = |a: Annotation| fails(|_| a);
    assert!(bad(Annotation::rectangle(rect()).with_corners(-1.0, 1.0)).contains("Table 166"));
    assert!(bad(Annotation::ellipse(rect()).with_corners(1.0, 1.0)).contains("12.5.4"));
    let both = Annotation::rectangle(rect()).with_corners(1.0, 1.0).with_border_style(BorderStyle::Inset);
    assert!(bad(both).contains("round corners"));
    // Without an entry, the default is a border of width 1.
    let (_, info) = written(|_| Annotation::caret(rect()));
    assert_eq!(info.border, AnnotationBorder::new(0.0, BorderStyle::Solid));
    let (_, info) = written(|_| Annotation::redaction([rect()]).with_line_width(2.0).with_dash(1.0, 4.0));
    assert_eq!(info.border, AnnotationBorder::new(2.0, BorderStyle::Dashed(vec![1.0, 4.0])));
}

fn wave() -> CurvedPath {
    CurvedPath::new((50.0, 50.0))
        .line_to((80.0, 50.0))
        .curve_to((90.0, 90.0), (120.0, 90.0), (130.0, 50.0))
        .line_to((150.0, 60.0))
}

#[test]
fn paths_with_curves() {
    let expected = [vec![50.0, 50.0], vec![80.0, 50.0], vec![90.0, 90.0, 120.0, 90.0, 130.0, 50.0], vec![150.0, 60.0]];
    for (annotation, subtype, points) in [
        (Annotation::curved_polygon(wave()), "Polygon", "Vertices"),
        (Annotation::curved_line(wave()), "PolyLine", "Vertices"),
        (Annotation::curved_ink(wave()), "Ink", "InkList"),
    ] {
        let (bytes, info) = written(|_| annotation);
        assert_eq!(info.subtype, subtype);
        let path: Vec<Object> = expected.iter().map(|s| array(s)).collect();
        assert_eq!(info.dict.get_array("Path"), Some(path.as_slice()));
        assert_eq!(info.curve, Some(wave()));
        // Other programs get straight lines: 16 for the curve.
        assert!(info.dict.contains_key(points));
        assert_eq!((info.paths.len(), info.paths[0].len()), (1, 19));
        // The highest point of the curve is at 80.
        assert!((info.rect.ury - 80.5).abs() < 1e-6 && info.rect.llx == 49.5, "{:?}", info.rect);
        let (content, _) = appearance(&bytes, &info, "N");
        assert!(content.contains("90 90 120 90 130 50 c"), "{content}");
    }
    let mut arrow = Annotation::curved_line(wave()).with_line_width(2.0);
    let AnnotationKind::Curve(shape) = &mut arrow.kind else { panic!() };
    shape.endings = (LineEnding::ClosedArrow, LineEnding::OpenArrow);
    let (bytes, info) = written(|_| arrow.clone());
    // The line begins behind the arrow, which is 13 long.
    let (content, _) = appearance(&bytes, &info, "N");
    assert!(content.contains("63 50 m") && info.curve == Some(wave()), "{content}");

    // Only polylines have endings.
    let mut ink = arrow.clone();
    let AnnotationKind::Curve(shape) = &mut ink.kind else { panic!() };
    shape.kind = telchar_document::CurveKind::Ink;
    assert!(fails(|_| ink).contains("Table 181"));
    assert!(fails(|_| Annotation::curved_ink(CurvedPath::new((1.0, 1.0)))).contains("at least one"));
    assert!(fails_in(Version::PDF_1_7, |_| Annotation::curved_ink(wave())).contains("PDF 2.0"));
}

#[test]
fn measured_curves() {
    let measure = || RectilinearMeasure::uniform("1:1", "pt", 1.0);
    // A quarter of a circle with radius 100.
    let k = 100.0 * 0.552_284_75;
    let arc = CurvedPath::new((100.0, 0.0)).curve_to((100.0, k), (k, 100.0), (0.0, 100.0));
    let length = Annotation::curved_line(arc.clone()).with_measure(measure());
    let shown: f64 = length.contents.as_deref().unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!((shown - 157.08).abs() < 0.2, "{shown}");
    let (_, info) = written(|_| length);
    assert!(info.dict.get_name("IT").is_some_and(|n| *n == "PolyLineDimension"));
    let area = Annotation::curved_polygon(arc.line_to((0.0, 0.0)));
    let (_, info) = written(|_| area.with_measure(measure()));
    assert!(info.dict.get_name("IT").is_some_and(|n| *n == "PolygonDimension"));
    assert!(fails(|_| Annotation::curved_ink(wave()).with_measure(measure())).contains("12.5.6.7"));
}

#[test]
fn own_appearances() {
    let (bytes, info) = written(|doc| {
        let (normal, rollover, down) = (form(doc, 10.0, 5.0), form(doc, 20.0, 5.0), form(doc, 30.0, 5.0));
        Annotation::rectangle(rect()).with_appearance(normal).with_rollover(rollover).with_down(down)
    });
    assert_eq!(info.interaction, (true, true));
    for (key, width) in [("N", 10.0), ("R", 20.0), ("D", 30.0)] {
        assert_eq!(appearance(&bytes, &info, key).1.get("BBox"), Some(&array(&[0.0, 0.0, width, 5.0])));
    }
    // All of them become transparent.
    let (bytes, info) = written(|doc| {
        let down = form(doc, 30.0, 5.0);
        Annotation::rectangle(rect()).with_down(down).with_opacity(0.5)
    });
    assert_eq!(info.interaction, (false, true));
    for key in ["N", "D"] {
        assert!(appearance(&bytes, &info, key).0.contains(" gs"), "{key}");
    }
    let own = |a: Annotation| fails(|doc| a.with_appearance(form(doc, 1.0, 1.0)));
    assert!(own(Annotation::projection(rect())).contains("already has a form"));
    let state = Annotation::new(AnnotationKind::State(AnnotationState::Marked)).with_author("Ada");
    assert!(own(state).contains("invisible"));
    assert!(
        fails(|doc| {
            let form = form(doc, 5.0, 5.0);
            let kind = AnnotationKind::PrinterMark { rect: rect(), form, name: None, alternatives: Vec::new() };
            Annotation::new(kind).with_down(form)
        })
        .contains("printer's marks")
    );
    assert!(
        fails(|doc| {
            let form = form(doc, 5.0, 5.0);
            Annotation::new(AnnotationKind::Stamp { rect: rect(), stamp: Stamp::Snapshot(form) }).with_appearance(form)
        })
        .contains("already has a form")
    );
    // A page is no form XObject.
    assert!(fails(|doc| Annotation::caret(rect()).with_down(doc.reserve())).contains("12.5.5"));
}

#[test]
fn own_icons() {
    let (bytes, info) = written(|doc| {
        let form = form(doc, 30.0, 12.0);
        Annotation::note(50.0, 300.0, NoteIcon::Note).with_own_icon("Lamp", form)
    });
    assert_eq!(info.icon.as_deref(), Some("Lamp"));
    // The size of the form, at the upper left corner.
    assert_eq!(info.rect, Rect::new(50.0, 288.0, 80.0, 300.0));
    assert!(appearance(&bytes, &info, "N").0.contains("0 0 30 12 re"));
    let (bytes, info) = written(|doc| {
        let form = form(doc, 30.0, 30.0);
        let file = doc.add_file(&AttachedFile::embedded("data.csv", b"1,2".to_vec())).unwrap();
        Annotation::new(AnnotationKind::File(FileAttachment::new(rect(), file))).with_own_icon("Data sheet", form)
    });
    assert_eq!((info.icon.as_deref(), info.rect), (Some("Data sheet"), rect()));
    assert!(appearance(&bytes, &info, "N").0.contains("0 0 30 30 re"));

    let icon = |a: Annotation, name: &str| {
        fails(|doc| {
            let form = form(doc, 30.0, 30.0);
            a.with_own_icon(name, form)
        })
    };
    assert!(icon(Annotation::caret(rect()), "X").contains("Tables 175 and 187"));
    assert!(icon(Annotation::note(1.0, 50.0, NoteIcon::Key), "").contains("empty"));
    let mut without = Annotation::note(1.0, 50.0, NoteIcon::Key);
    without.icon_name = Some("X".into());
    assert!(fails(|_| without).contains("need an appearance"));
}

#[test]
fn blend_modes() {
    let blended = |blend| {
        let (bytes, info) = written(|_| {
            let mut a = Annotation::markup(TextMarkup::Highlight, [Quad::from(rect())]);
            a.blend = blend;
            a
        });
        let used = String::from_utf8_lossy(&bytes).contains("/BM /Multiply") && info.blend_mode.is_none();
        (info.blend_mode.clone(), appearance(&bytes, &info, "N").0.contains(" gs"), used)
    };
    // Highlights darken, unless another mode is selected.
    assert_eq!(blended(None), (None, true, true));
    assert_eq!(blended(Some(AnnotationBlend::Appearance(BlendMode::Normal))), (None, false, false));
    assert_eq!(blended(Some(AnnotationBlend::Appearance(BlendMode::Darken))), (None, true, false));
    // Not both, because it would be applied twice.
    let entry = Some(AnnotationBlend::Entry(BlendMode::Multiply));
    assert_eq!(blended(entry), (Some("Multiply".into()), false, false));
    let old = |_: &mut DocumentBuilder| {
        let mut a = Annotation::caret(rect());
        a.blend = entry;
        a
    };
    assert!(fails_in(Version::PDF_1_7, old).contains("BM, Table 166"));
}

#[test]
fn projections() {
    // An empty rectangle needs no appearance.
    let (_, info) = written(|_| Annotation::projection(Rect::new(5.0, 5.0, 5.0, 5.0)).with_contents("2 m"));
    assert_eq!((info.subtype.as_str(), info.has_appearance), ("Projection", false));
    assert_eq!(info.border.width, 0.0);
    let (_, info) = written(|doc| {
        let form = Some(form(doc, 10.0, 10.0));
        Annotation::new(AnnotationKind::Projection { rect: rect(), form }).with_author("Ada")
    });
    assert!(info.has_appearance && info.author.as_deref() == Some("Ada"));
    assert!(fails_in(Version::PDF_1_7, |_| Annotation::projection(rect())).contains("PDF 2.0"));
    assert!(fails(|_| Annotation::projection(Rect { llx: f64::NAN, ..rect() })).contains("12.5.2"));
    let down = |doc: &mut DocumentBuilder| {
        let form = form(doc, 5.0, 5.0);
        Annotation::projection(rect()).with_down(form)
    };
    assert!(fails(down).contains("Table 170"));
}

#[test]
fn visible_links() {
    // Invisible by default.
    let (_, info) = written_link(link());
    assert!(!info.has_appearance && info.border.width == 0.0 && info.highlight.is_none());
    let underline = AnnotationBorder::new(1.5, BorderStyle::Underline);
    let mut wrapped = link().with_border(RED, underline.clone()).with_highlight(Highlight::Push);
    wrapped.areas = vec![Rect::new(150.0, 130.0, 200.0, 145.0), Rect::new(100.0, 110.0, 140.0, 125.0)];
    let (bytes, info) = written_link(wrapped);
    assert_eq!((info.border.clone(), info.color), (underline, Some(RED)));
    assert_eq!((info.highlight.as_deref(), info.flags), (Some("P"), 4));
    // One line for each area.
    let (content, _) = appearance(&bytes, &info, "N");
    assert!(content.contains("150 130.75 m") && content.contains("100 110.75 m"), "{content}");
    let round = AnnotationBorder { corners: Some((8.0, 8.0)), ..AnnotationBorder::default() };
    let (_, info) = written_link(link().with_border(RED, round.clone()));
    assert_eq!(info.border, round);
    assert!(info.dict.contains_key("Border") && !info.dict.contains_key("BS"));

    // An appearance only while the button is pressed.
    let mut doc = DocumentBuilder::new();
    let down = Some(form(&mut doc, 10.0, 10.0));
    let mut page = page();
    page.add_link_annotation(Link { appearances: Appearances { down, ..Appearances::default() }, ..link() });
    doc.add_page(page).unwrap();
    let info = read(&doc.finish().unwrap()).remove(0);
    assert!(info.has_appearance && info.interaction == (false, true));

    let negative = link().with_border(RED, AnnotationBorder::new(-1.0, BorderStyle::Solid));
    assert!(link_fails(negative).contains("Table 168"));
    assert!(link_fails(link().with_border(DeviceColor::Gray(2.0), AnnotationBorder::default())).contains("olour"));
    let empty = Link { rect: Rect::new(1.0, 1.0, 1.0, 1.0), ..link() };
    assert!(link_fails(empty.with_border(RED, AnnotationBorder::default())).contains("12.5.2"));
}

#[test]
fn list_modes_of_layers() {
    let written = |default, other| {
        let mut doc = DocumentBuilder::new();
        doc.add_layer(Layer::new("One")).unwrap();
        doc.set_layer_list_mode(default);
        let configuration = LayerConfiguration { name: "Other".into(), list_mode: other, ..Default::default() };
        doc.add_layer_configuration(configuration);
        doc.add_page(page()).unwrap();
        doc.finish().unwrap()
    };
    for (default, other) in [(ListMode::AllPages, ListMode::VisiblePages), (ListMode::VisiblePages, ListMode::AllPages)]
    {
        let bytes = written(default, other);
        let doc = Document::open(&bytes).unwrap();
        assert_eq!(doc.check(), vec![]);
        let mut layers = doc.layers().unwrap().unwrap();
        assert_eq!(layers.list_mode(), default);
        layers.select_configuration(&doc, 0).unwrap();
        assert_eq!(layers.list_mode(), other);
    }
    let mut bytes = written(ListMode::VisiblePages, ListMode::AllPages);
    let position = bytes.windows(12).position(|w| w == b"VisiblePages").unwrap();
    bytes[position] = b'X';
    let problems = Document::open(&bytes).unwrap().check();
    assert!(problems.iter().any(|p| p.message.contains("ListMode")), "{problems:?}");
}

/// The clauses of the problems after a change to the only annotation.
fn clauses(bytes: &[u8], change: impl FnOnce(&mut Dictionary)) -> Vec<&'static str> {
    let info = read(bytes).remove(0);
    let file = PdfFile::parse(bytes).unwrap();
    let mut update = IncrementalUpdate::new(&file);
    let mut dict = info.dict.clone();
    change(&mut dict);
    update.set(info.id.unwrap().object(), dict).unwrap();
    let bytes = update.write().unwrap();
    let doc = Document::open(&bytes).unwrap();
    // Reading does not fail.
    assert_eq!(doc.annotations(&doc.pages().unwrap()[0]).unwrap().len(), 1);
    let mut clauses: Vec<_> = doc.check().into_iter().map(|d| d.clause).collect();
    clauses.dedup();
    clauses
}

#[test]
fn diagnostics() {
    let (shape, _) = written(|_| Annotation::rectangle(rect()));
    let bs = |key: &'static str, value: Object| Object::from(Dictionary::new().with(key, value));
    let script: Object = Dictionary::new()
        .with("S", Object::name("JavaScript"))
        .with("JS", telchar_syntax::encode_text_string("1"))
        .into();
    for (key, value, clause) in [
        ("BS", Object::from(1), "12.5.4"),
        ("BS", bs("Type", Object::name("Annot")), "12.5.4"),
        ("BS", bs("W", Object::from(-1)), "12.5.4"),
        ("BS", bs("S", Object::from(3)), "12.5.4"),
        ("BS", bs("D", array(&[-3.0])), "12.5.4"),
        ("Border", array(&[0.0, 0.0]), "12.5.2"),
        ("Border", array(&[0.0, 0.0, -1.0]), "12.5.2"),
        ("Border", array(&[0.0, 0.0, 1.0, 3.0]), "12.5.2"),
        ("BM", Object::name("Darker"), "12.5.2"),
        ("Path", Object::from(1), ""),
        // Viewers use a solid line for styles that they do not know.
        ("BS", bs("S", Object::name("Wavy")), ""),
        ("Border", Object::Array(vec![0.into(), 0.into(), 1.into(), array(&[3.0, 2.0])]), ""),
        ("BM", Object::name("Hue"), ""),
        // Only widgets get the focus (Table 197).
        ("AA", bs("Fo", script.clone()), "12.6.3"),
        ("AA", bs("E", script), ""),
    ] {
        let found = clauses(&shape, |d| d.set(key, value.clone()));
        let expected: &[&str] = if clause.is_empty() { &[] } else { &[clause] };
        assert_eq!(found, expected, "{key} {value:?}");
    }
    let wrong_down = |d: &mut Dictionary| {
        let ap = d.get_dictionary("AP").unwrap().clone();
        d.set("AP", ap.with("D", 5));
    };
    assert_eq!(clauses(&shape, wrong_down), ["12.5.5"]);
    let (link, _) = written_link(link());
    assert_eq!(clauses(&link, |d| d.set("H", Object::name("T"))), ["12.5.6.5"]);
    assert_eq!(clauses(&link, |d| d.set("H", Object::name("O"))), Vec::<&str>::new());
}

#[test]
fn added_to_existing_documents() {
    let (bytes, _) = written(|_| Annotation::caret(rect()));
    let doc = Document::open(&bytes).unwrap();
    let mut annotator = doc.annotate().unwrap();
    let down = form(annotator.builder(), 10.0, 10.0);
    annotator.add(0, Annotation::curved_ink(wave()).with_down(down)).unwrap();
    annotator.add(0, Annotation::rectangle(rect()).with_corners(4.0, 4.0)).unwrap();
    let all = read(&annotator.finish().unwrap());
    assert_eq!((all.len(), all[1].interaction, all[2].border.corners), (3, (false, true), Some((4.0, 4.0))));
    assert_eq!(all[1].curve, Some(wave()));
}
