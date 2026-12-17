#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Annotations, form fields and layers in pictures of pages (ISO 32000-2
//! 8.11, 12.5), and the lines of page boundaries (14.11.2).

use telchar_document::{
    Annotation, AnnotationBorder, AttachedFile, AttachmentIcon, BorderStyle, DeviceColor, Document, DocumentBuilder,
    Field, FieldId, FileAttachment, FileId, FillRule, Guideline, Link, Mark, PageBox, PageBuilder, Rect, Target,
    TextField, TextStyle, Widget,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_render::{Preview, Purpose, RenderOptions, Rendering, Size, render_page, render_unwritten};
use telchar_syntax::{IndirectBody, Object, ObjectId, Stream, parse_object};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const WHITE: [u8; 4] = [255; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

type Source<'s> = (String, Option<&'s str>);

fn form<'s>(dict: &str, data: &'s str) -> Source<'s> {
    (format!("<</Subtype/Form/BBox[0 0 10 10]{dict}>>"), Some(data))
}

fn object<'s>(source: &str) -> Source<'s> {
    (source.to_owned(), None)
}

fn plain() -> RenderOptions {
    RenderOptions { size: Size::Scale(1.0), ..RenderOptions::default() }
}

fn print() -> RenderOptions {
    RenderOptions { purpose: Purpose::Print, ..plain() }
}

/// A page of 20 x 10 units; the content is object 4, `others` begin with 5.
fn file(catalog: &str, page: &str, content: &str, others: &[Source<'_>]) -> Vec<u8> {
    let resources = if page.contains("/Resources") { "" } else { "/Resources<<>>" };
    let mut out = FileWriter::new(Version { major: 2, minor: 0 });
    let first = [
        object(&format!("<</Type/Catalog/Pages 2 0 R{catalog}>>")),
        object("<</Type/Pages/Kids[3 0 R]/Count 1>>"),
        object(&format!("<</Type/Page/Parent 2 0 R{resources}/MediaBox[0 0 20 10]/Contents 4 0 R {page}>>")),
        ("<<>>".to_owned(), Some(content)),
    ];
    for (source, data) in first.iter().chain(others) {
        let body: IndirectBody = match (parse_object(source.as_bytes()).unwrap(), data) {
            (Object::Dictionary(dict), Some(data)) => Stream::new(dict, data.as_bytes().to_vec()).into(),
            (object, _) => object.into(),
        };
        out.add(body);
    }
    out.write(&TrailerInfo { root: ObjectId { number: 1, generation: 0 }, info: None }).unwrap()
}

fn render(bytes: &[u8], options: &RenderOptions) -> Rendering {
    let doc = Document::open(bytes).unwrap();
    let page = &doc.pages().unwrap()[0];
    let picture = render_page(&doc, page, options).unwrap();
    // The same in a picture that showed something else before.
    let mut preview = Preview::new(options.clone());
    let empty = file("", "", "0 1 1 rg 3 3 9 4 re f", &[]);
    let other = Document::open(&empty).unwrap();
    preview.draw_page(&other, &other.pages().unwrap()[0]).unwrap();
    preview.draw_page(&doc, page).unwrap();
    assert!(preview.picture().pixels == picture.pixels, "the preview is different");
    picture
}

/// A page with annotations, whose appearances are in `others`.
fn annotated(annotations: &str, others: &[Source<'_>], options: &RenderOptions) -> Rendering {
    render(&file("", &format!("/Annots[{annotations}]"), "", others), options)
}

fn row(picture: &Rendering, y: u32, xs: &[u32]) -> Vec<[u8; 4]> {
    xs.iter().map(|x| picture.pixel(*x, y)).collect()
}

const RED_FORM: &str = "1 0 0 rg 0 0 10 10 re f";
const GREEN_FORM: &str = "0 1 0 rg 0 0 10 10 re f";

#[test]
fn appearances_fit_into_the_rectangle() {
    // Stretched in one direction, and with corners in another order.
    let p = annotated(
        "<</Subtype/Stamp/F 4/Rect[14 10 4 0]/AP<</N 5 0 R>>>>",
        &[form("", "1 0 0 rg 0 0 5 10 re f")],
        &plain(),
    );
    assert_eq!(row(&p, 5, &[3, 4, 8, 9, 14]), [WHITE, RED, RED, WHITE, WHITE]);
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    // The bounds of the transformed BBox count (Algorithm 8.1 in 12.5.5):
    // a quarter turn puts the left half at the bottom.
    let turned = form("/Matrix[0 1 -1 0 0 0]", "1 0 0 rg 0 0 5 10 re f");
    let p = annotated("<</Subtype/Stamp/Rect[0 0 20 10]/AP<</N 5 0 R>>>>", &[turned], &plain());
    assert_eq!([2, 4, 5, 8].map(|y| p.pixel(10, y)), [WHITE, WHITE, RED, RED]);
    // What is outside of the BBox is cut off.
    let p = annotated(
        "<</Subtype/Stamp/Rect[0 0 5 5]/AP<</N 5 0 R>>>>",
        &[form("", "1 0 0 rg -50 -50 99 99 re f")],
        &plain(),
    );
    assert_eq!(row(&p, 7, &[0, 4, 5]), [RED, RED, WHITE]);
    assert_eq!(p.pixel(2, 4), WHITE);
    // A BBox without an area shows nothing, and is no error.
    let empty = ("<</Subtype/Form/BBox[0 0 0 0]>>".to_owned(), Some(RED_FORM));
    let p = annotated("<</Subtype/Stamp/Rect[0 0 5 5]/AP<</N 5 0 R>>>>", &[empty], &plain());
    assert!(p.warnings.is_empty() && p.pixel(2, 7) == WHITE);
}

#[test]
fn the_state_chooses_the_appearance() {
    let annotation =
        |state: &str| format!("<</Subtype/Widget/Rect[0 0 10 10]{state}/AP<</N<</On 5 0 R/Off 6 0 R>>>>>>");
    let forms = [form("", RED_FORM), form("", GREEN_FORM)];
    for (state, color) in [("/AS/On", RED), ("/AS/Off", GREEN), ("/AS/Other", WHITE)] {
        let p = annotated(&annotation(state), &forms, &plain());
        assert_eq!((p.pixel(5, 5), p.warnings.len()), (color, 0), "{state}");
    }
    let p = annotated(&annotation(""), &forms, &plain());
    assert_eq!((p.pixel(5, 5), p.warnings[0].clause), (WHITE, "12.5.5"));
}

#[test]
fn flags_on_the_screen_and_in_print() {
    // Flags, and whether the annotation is on the screen and in print.
    let cases = [
        ("Stamp", 0, true, false),
        ("Stamp", 4, true, true),
        ("Stamp", 4 | 2, false, false),
        ("Stamp", 4 | 32, false, true),
        ("Stamp", 32, false, false),
        ("Stamp", 4 | 1, true, true),
        ("Unknown", 4 | 1, false, false),
        ("Unknown", 4, true, true),
        ("Popup", 4, false, false),
        ("Widget", 4, true, true),
    ];
    for (subtype, flags, screen, printed) in cases {
        let annotation = format!("<</Subtype/{subtype}/F {flags}/Rect[0 0 10 10]/AP<</N 5 0 R>>>>");
        for (options, is_shown) in [(plain(), screen), (print(), printed)] {
            let p = annotated(&annotation, &[form("", RED_FORM)], &options);
            assert_eq!(p.pixel(5, 5) == RED, is_shown, "{subtype} {flags} {:?}", options.purpose);
            assert!(p.warnings.is_empty());
        }
    }
    let without = RenderOptions { annotations: false, ..plain() };
    let p = annotated("<</Subtype/Stamp/Rect[0 0 10 10]/AP<</N 5 0 R>>>>", &[form("", RED_FORM)], &without);
    assert_eq!(p.pixel(5, 5), WHITE);
}

#[test]
fn annotations_are_on_top_in_their_order() {
    let annotations =
        "<</Subtype/Stamp/Rect[0 0 10 10]/AP<</N 5 0 R>>>><</Subtype/Stamp/Rect[5 0 15 10]/AP<</N 6 0 R>>>>";
    let bytes = file(
        "",
        &format!("/Annots[{annotations}]"),
        "0 0 1 rg 0 0 20 10 re f 5 w 0 0 2 2 re W n",
        &[form("", RED_FORM), form("", GREEN_FORM)],
    );
    // The state that the content leaves does not matter to them.
    assert_eq!(row(&render(&bytes, &plain()), 5, &[2, 7, 12, 17]), [RED, GREEN, GREEN, BLUE]);
}

#[test]
fn blend_mode_of_the_annotation() {
    // The entry BM counts, and CA does not if there is an appearance (12.5.2).
    let annotation = "<</Subtype/Stamp/Rect[0 0 10 10]/BM/Multiply/CA 0.1/ca 0.1/AP<</N 5 0 R>>>>";
    let bytes =
        file("", &format!("/Annots[{annotation}]"), "0 1 1 rg 0 0 5 10 re f", &[form("", "1 1 0 rg 0 0 10 10 re f")]);
    let p = render(&bytes, &plain());
    assert_eq!(row(&p, 5, &[2, 7]), [GREEN, [255, 255, 0, 255]]);
    let p = annotated("<</Subtype/Stamp/Rect[0 0 10 10]/BM/Wrong/AP<</N 5 0 R>>>>", &[form("", RED_FORM)], &plain());
    assert_eq!((p.pixel(5, 5), p.warnings[0].clause), (RED, "11.3.5"));
}

#[test]
fn no_zoom_and_no_rotate() {
    let annotation =
        |flags: i32, subtype: &str| format!("<</Subtype/{subtype}/F {flags}/Rect[4 2 8 6]/AP<</N 5 0 R>>>>");
    let red = [form("", RED_FORM)];
    let zoomed = RenderOptions { zoom: 2.0, ..plain() };
    // Half as large, at the upper left corner.
    for (flags, subtype) in [(8, "Stamp"), (0, "Text")] {
        let p = annotated(&annotation(flags, subtype), &red, &zoomed);
        assert_eq!(row(&p, 5, &[3, 4, 5, 6]), [WHITE, RED, RED, WHITE]);
        assert_eq!([3, 4, 5, 6].map(|y| p.pixel(4, y)), [WHITE, RED, RED, WHITE]);
    }
    let p = annotated(&annotation(0, "Stamp"), &red, &zoomed);
    assert_eq!(p.pixel(7, 7), RED);
    // The upper left corner is at (4, 6). In the turned picture, the
    // rectangle is below and right of it.
    let corners = [(90, (6, 4)), (180, (16, 6)), (270, (4, 16))];
    for (turn, (x, y)) in corners {
        let page = |flags| format!("/Rotate {turn}/Annots[{}]", annotation(flags, "Stamp"));
        let bottom_red = [form("", "1 0 0 rg 0 0 10 5 re f 0 1 0 rg 0 5 10 5 re f")];
        let p = render(&file("", &page(16), "", &bottom_red), &plain());
        let found = [(0, 0), (3, 1), (0, 2), (3, 3)].map(|(dx, dy)| p.pixel(x + dx, y + dy));
        assert_eq!(found, [GREEN, GREEN, RED, RED], "{turn}");
        assert_eq!(p.pixel(x - 1, y), WHITE);
        assert_eq!(p.pixel(x, y - 1), WHITE);
        // Without the flag, it turns with the page.
        let p = render(&file("", &page(0), "", &bottom_red), &plain());
        assert!(p.pixel(x + 1, y + 1) != GREEN || p.pixel(x + 1, y + 2) != RED, "{turn}");
    }
}

#[test]
fn watermarks_at_fixed_places() {
    // Two units from the lower left corner, and a quarter of the width more.
    let fixed = "/FixedPrint<</Type/FixedPrint/Matrix[1 0 0 1 2 2]/H 0.25/V 0>>";
    let annotation = format!("/Annots[<</Subtype/Watermark/F 4/Rect[90 90 94 94]{fixed}/AP<</N 5 0 R>>>>]");
    let red = [form("", RED_FORM)];
    for options in [plain(), print()] {
        let p = render(&file("", &annotation, "", &red), &options);
        assert_eq!(row(&p, 6, &[6, 7, 10, 11]), [WHITE, RED, RED, WHITE]);
        assert_eq!([3, 4, 7, 8].map(|y| p.pixel(8, y)), [WHITE, RED, RED, WHITE]);
    }
    // On a turned page, it is upright as well: 10 units wide and 20 high.
    for (turn, x, y) in [(90, 4, 14), (270, 4, 14), (180, 7, 4)] {
        let p = render(&file("", &format!("/Rotate {turn}{annotation}"), "", &red), &plain());
        // A quarter of 10 is 2.5, so that only the inner pixels are whole.
        assert_eq!([p.pixel(x + 1, y + 1), p.pixel(x + 2, y + 2)], [RED; 2], "{turn}");
        assert_eq!([p.pixel(x - 1, y + 1), p.pixel(x + 1, y - 1), p.pixel(x + 1, y + 4)], [WHITE; 3], "{turn}");
    }
}

#[test]
fn links_have_a_border_on_the_screen() {
    let link = |more: &str| format!("<</Subtype/Link/Rect[2 2 12 8]{more}>>");
    let corner = |p: &Rendering| [p.pixel(2, 2), p.pixel(11, 7), p.pixel(5, 5), p.pixel(1, 1), p.pixel(12, 8)];
    let framed = |color| [color, color, WHITE, WHITE, WHITE];
    for (more, expected) in [
        ("", framed(BLACK)),
        ("/C[1 0 0]", framed(RED)),
        ("/C[]", framed(WHITE)),
        ("/Border[0 0 0]", framed(WHITE)),
        ("/Border[0 0 1]/C[0 0 1]", framed(BLUE)),
        ("/BS<</W 0>>", framed(WHITE)),
        ("/BS<</S/S>>/Border[0 0 0]", framed(BLACK)),
        ("/BS<</S/U>>", [WHITE, BLACK, WHITE, WHITE, WHITE]),
        ("/Border[0 0 1[]]", framed(WHITE)),
    ] {
        let p = annotated(&link(more), &[], &plain());
        assert_eq!(corner(&p), expected, "{more}");
        assert!(p.warnings.is_empty());
        assert_eq!(corner(&annotated(&link(more), &[], &print())), framed(WHITE));
    }
    // Dashes of three units, and round corners.
    let p = annotated(&link("/BS<</S/D/W 1/D[3]>>"), &[], &plain());
    let dark = (2..12).filter(|x| p.pixel(*x, 7)[0] < 128).count();
    assert!((3..9).contains(&dark), "{dark}");
    let p = annotated(&link("/Border[3 3 1]"), &[], &plain());
    assert!(p.pixel(2, 2)[0] > 200 && p.pixel(7, 2) == BLACK);
    // A line that is wider than the rectangle.
    assert_eq!(annotated(&link("/BS<</W 50>>"), &[], &plain()).warnings.len(), 0);
}

#[test]
fn annotations_without_appearance_are_reported() {
    let p = annotated("<</Subtype/Square/Rect[0 0 5 5]>>", &[], &plain());
    assert!(p.warnings[0].clause == "12.5.5" && p.warnings[0].message.contains("Square"));
    for harmless in [
        "<</Subtype/Square/Rect[0 0 0 0]>>",
        "<</Subtype/Popup/Rect[0 0 5 5]>>",
        "<</Subtype/Projection/Rect[0 0 5 5]>>",
        "<</Subtype/Square/F 2/Rect[0 0 5 5]>>",
        "null",
        "99 0 R",
    ] {
        assert!(annotated(harmless, &[], &plain()).warnings.is_empty(), "{harmless}");
    }
    // Not printed anyway.
    assert!(annotated("<</Subtype/Square/Rect[0 0 5 5]>>", &[], &print()).warnings.is_empty());
}

#[test]
fn one_damaged_annotation_does_not_hide_the_others() {
    let good = "<</Subtype/Stamp/Rect[0 0 10 10]/AP<</N 5 0 R>>>>";
    for bad in [
        "17",
        "<</Subtype/Stamp/AP<</N 5 0 R>>>>",
        "<</Subtype/Stamp/Rect[0 0 5]/AP<</N 5 0 R>>>>",
        "<</Subtype/Stamp/Rect[0 0 5 5]/AP<</N 4>>>>",
        "<</Subtype/Stamp/Rect[0 0 5 5]/AP<</N 3 0 R>>>>",
        "<</Subtype/Stamp/Rect[0 0 5 5]/AP<</N 4 0 R>>>>",
    ] {
        let p = annotated(&format!("{bad} {good}"), &[form("", RED_FORM)], &plain());
        assert_eq!(p.pixel(5, 5), RED, "{bad}");
        assert!(!p.warnings.is_empty(), "{bad}");
    }
    // Not an array at all.
    let p = render(&file("", "/Annots 7", "", &[]), &plain());
    assert_eq!(p.pixel(5, 5), WHITE);
}

// Layers

const LAYERS: &str = "/OCProperties<</OCGs[6 0 R 7 0 R]/D<</Order[]/OFF[7 0 R]/AS[\
    <</Event/View/Category[/View]/OCGs[6 0 R 7 0 R]>><</Event/Print/Category[/Print]/OCGs[6 0 R 7 0 R]>>]>>>>";

#[test]
fn layers_for_the_screen_and_for_printing() {
    let others = [
        form("/OC 7 0 R", GREEN_FORM),
        object("<</Type/OCG/Name(Screen)/Usage<</View<</ViewState/ON>>/Print<</PrintState/OFF>>>>>>"),
        object("<</Type/OCG/Name(Print)/Usage<</Print<</PrintState/ON>>>>>>"),
    ];
    let content = "/OC/S BDC 1 0 0 rg 0 0 5 10 re f EMC /OC/P BDC 0 0 1 rg 5 0 5 10 re f EMC";
    let page = "/Resources<</Properties<</S 6 0 R/P 7 0 R>>>>/Annots[\
                <</Subtype/Stamp/F 4/OC 7 0 R/Rect[10 0 14 10]/AP<</N 5 0 R>>>>\
                <</Subtype/Stamp/F 4/Rect[15 0 20 10]/AP<</N 5 0 R>>>>]";
    let bytes = file(LAYERS, page, content, &others);
    let xs = [2, 7, 12, 17];
    assert_eq!(row(&render(&bytes, &plain()), 5, &xs), [RED, WHITE, WHITE, WHITE]);
    assert_eq!(row(&render(&bytes, &print()), 5, &xs), [WHITE, BLUE, GREEN, GREEN]);
    // The application decides.
    let id = |number| ObjectId { number, generation: 0 };
    let chosen = RenderOptions { layers: vec![(id(6), false), (id(7), true)], ..plain() };
    assert_eq!(row(&render(&bytes, &chosen), 5, &xs), [WHITE, BLUE, GREEN, GREEN]);
    let unknown = RenderOptions { layers: vec![(id(99), false)], ..plain() };
    assert_eq!(row(&render(&bytes, &unknown), 5, &xs), [RED, WHITE, WHITE, WHITE]);
}

#[test]
fn layers_for_some_magnifications() {
    let catalog = "/OCProperties<</OCGs[5 0 R]/D<</Order[]/AS[<</Event/View/Category[/Zoom]/OCGs[5 0 R]>>]>>>>";
    let layer = object("<</Type/OCG/Name(Details)/Usage<</Zoom<</min 2/max 4>>>>>>");
    let page = "/Resources<</Properties<</D 5 0 R>>>>";
    let bytes = file(catalog, page, "/OC/D BDC 1 0 0 rg 0 0 9 9 re f EMC", &[layer]);
    for (zoom, color) in [(1.0, WHITE), (2.0, RED), (3.9, RED), (4.0, WHITE)] {
        assert_eq!(render(&bytes, &RenderOptions { zoom, ..plain() }).pixel(5, 5), color, "{zoom}");
    }
    let doc = Document::open(&bytes).unwrap();
    for zoom in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let options = RenderOptions { zoom, ..plain() };
        assert!(render_page(&doc, &doc.pages().unwrap()[0], &options).is_err(), "{zoom}");
    }
}

#[test]
fn lines_at_the_page_boundaries() {
    let page = "/TrimBox[4 2 16 8]/BleedBox[2 1 18 9]/BoxColorInfo<</TrimBox<</C[1 0 0]/W 2>>/ArtBox<</C[0 0 1]>>>>";
    let bytes = file("", page, "", &[]);
    let p = render(&bytes, &plain());
    assert!(p.pixels.iter().all(|v| *v == 255));
    let p = render(&bytes, &RenderOptions { guidelines: true, page_box: None, ..plain() });
    // The trim box is red and two units wide, the bleed box is black, and the
    // page does not state an art box.
    assert_eq!(row(&p, 5, &[3, 4, 10]), [RED, RED, WHITE]);
    let gray = p.pixel(1, 5);
    assert!(gray[0] < 200 && gray[0] == gray[1], "{gray:?}");
    assert!(!p.pixels.as_chunks::<4>().0.iter().any(|c| c[2] > c[0]));
    // Broken styles have the default.
    let page = "/TrimBox[4 2 16 8]/BoxColorInfo<</TrimBox<</C[9]/W -1/S/X/D 3>>>>";
    let p = render(&file("", page, "", &[]), &RenderOptions { guidelines: true, ..plain() });
    assert!(p.pixel(3, 5)[0] < 200 || p.pixel(4, 5)[0] < 200);
}

/// A page with a link, a file, a comment and form fields; `step` is what has
/// changed.
fn edited(doc: &mut DocumentBuilder, fields: &[FieldId], file: FileId, step: usize) -> PageBuilder {
    let blue = DeviceColor::Rgb(0.1, 0.2, 0.8);
    let mut page = PageBuilder::new(Rect::from_size(200.0, 120.0));
    page.set_box(PageBox::Trim, Rect::new(10.0, 10.0, 190.0, 110.0));
    page.set_guideline(PageBox::Trim, Guideline { color: [1.0, 0.0, 0.0], width: 1.0, dashes: vec![4.0] });
    page.content().fill_gray(0.9).rect(20.0, 20.0, 80.0, 80.0).fill(FillRule::NonZero);
    let link = Link::new(Rect::new(30.0, 90.0, 80.0, 104.0), Target::Uri("https://example.com/".into()));
    page.add_link_annotation(link.with_border(blue, AnnotationBorder::new(2.0, BorderStyle::Dashed(vec![3.0]))));
    let icon = if step == 1 { AttachmentIcon::Graph } else { AttachmentIcon::PushPin };
    let attachment = FileAttachment::new(Rect::new(110.0, 80.0, 124.0, 100.0), file).with_icon(icon);
    page.add_file_attachment(attachment);
    if step != 2 {
        let left = if step == 3 { 133.0 } else { 130.0 };
        let comment = Annotation::ellipse(Rect::new(left, 70.0, 180.0, 100.0));
        page.add_annotation(doc, comment.with_color(blue)).unwrap();
    }
    for (field, y) in fields.iter().zip([50.0, 25.0]) {
        let widget = Widget::new(Rect::new(110.0, y, 180.0, y + 16.0)).with_mark(Mark::Cross, blue);
        page.add_widget(doc, *field, widget.with_border(Some(blue), 1.0, BorderStyle::Beveled)).unwrap();
    }
    page
}

#[test]
fn pages_that_are_not_written_yet() {
    let options = RenderOptions { size: Size::Scale(1.5), guidelines: true, ..RenderOptions::default() };
    let mut preview = Preview::new(options.clone());
    let mut pictures = Vec::new();
    for (round, step) in [0, 1, 2, 3, 0].into_iter().enumerate() {
        let mut doc = DocumentBuilder::new();
        let file = doc.add_file(&AttachedFile::embedded("data.txt", "data")).unwrap();
        let font = doc.add_font(INTER).unwrap();
        let style = TextStyle::new(doc.add_field_font(font).unwrap(), 10.0);
        let text = Field::text("name", TextField { value: "Ada".into(), ..TextField::new(style) });
        let fields = [doc.add_field(text).unwrap(), doc.add_field(Field::check_box("yes", true)).unwrap()];
        let page = edited(&mut doc, &fields, file, step);
        let areas = preview.draw_unwritten(&doc, &page).unwrap();
        let whole = render_unwritten(&doc, &page, &options).unwrap();
        assert!(preview.picture().pixels == whole.pixels, "step {step}");
        let painted: u64 = areas.iter().map(|a| u64::from(a.width) * u64::from(a.height)).sum();
        assert!(round == 0 || (painted > 0 && painted < 300 * 180 / 3), "{painted} pixels in round {round}");
        let printed = RenderOptions { purpose: Purpose::Print, proof: true, ..options.clone() };
        let proof = render_unwritten(&doc, &page, &printed).unwrap();

        doc.add_page(page).unwrap();
        let bytes = doc.finish().unwrap();
        let doc = Document::open(&bytes).unwrap();
        let page = &doc.pages().unwrap()[0];
        let written = render_page(&doc, page, &options).unwrap();
        assert!(written.pixels == whole.pixels, "step {step} is different in the file");
        assert_eq!(written.warnings, whole.warnings);
        assert!(render_page(&doc, page, &printed).unwrap().pixels == proof.pixels, "proof of step {step}");
        let bare = render_page(&doc, page, &RenderOptions { annotations: false, ..options.clone() }).unwrap();
        assert!(bare.pixels != written.pixels);
        pictures.push(whole.pixels);
    }
    assert!(pictures[0] == pictures[4] && pictures[0] != pictures[1]);
}
