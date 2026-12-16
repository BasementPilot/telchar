#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Push-buttons with icons, other appearances of widgets, the options of
//! actions (ISO 32000-2 12.5.6.19, 12.6.4, 12.7.6), and the fonts that filling
//! in forms can use (12.7.4.3).

use telchar_document::{
    Action, BorderStyle, CaptionPosition, DeviceColor, Document, DocumentBuilder, EcmaScript, Field, FieldEvent,
    FieldFont, FieldKind, FieldSelection, FieldValue, FillRule, FormBuilder, Highlight, IconFit, IconScaling, Link,
    PageBuilder, PushButton, Rect, SubmitCharset, SubmitFormat, SubmitOptions, Target, TextField, TextStyle, Type3Font,
    Type3Glyph, Widget, WidgetLook,
};
use telchar_file::{IncrementalUpdate, PdfFile, Version};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Object, ObjectId, PdfString, Stream};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(400.0, 400.0))
}

fn builder() -> (DocumentBuilder, FieldFont) {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    let font = doc.add_field_font(font).unwrap();
    (doc, font)
}

fn icon(doc: &mut DocumentBuilder, red: f64) -> ObjectId {
    let mut form = FormBuilder::new(Rect::from_size(20.0, 10.0));
    form.content().fill_rgb(red, 0.0, 0.0).rect(0.0, 0.0, 20.0, 10.0).fill(FillRule::NonZero);
    doc.add_form(form).unwrap()
}

type Made = telchar_syntax::Result<(PushButton, Widget)>;

/// A document with one push-button of 100 x 40 points.
fn button(make: impl FnOnce(&mut DocumentBuilder, PushButton, Widget) -> Made) -> telchar_syntax::Result<Vec<u8>> {
    let (mut doc, font) = builder();
    let start = PushButton::new(TextStyle::new(font, 10.0), "Go", None);
    let widget = Widget::new(Rect::new(20.0, 20.0, 120.0, 60.0));
    let (button, widget) = make(&mut doc, start, widget)?;
    let field = doc.add_field(Field::new("go", FieldKind::Button(button)))?;
    let mut page = page();
    page.add_widget(&mut doc, field, widget)?;
    doc.add_page(page)?;
    doc.finish()
}

fn widget(doc: &Document<'_>, name: &str) -> (ObjectId, Dictionary) {
    let id = doc.form().unwrap().unwrap().field(name).unwrap().widgets[0];
    (id, doc.file().get_dictionary(id).unwrap())
}

fn content(doc: &Document<'_>, id: ObjectId) -> (Dictionary, String) {
    let Some(IndirectBody::Stream(stream)) = doc.file().get(id).unwrap() else { panic!("{id} is not a stream") };
    let data = telchar_filters::decode_stream(&stream, &Default::default()).unwrap();
    (stream.dict, data.iter().map(|&b| char::from(b)).collect())
}

/// The content of an appearance of a field's widget.
fn appearance(doc: &Document<'_>, name: &str, key: &str) -> Option<String> {
    let ap = widget(doc, name).1.get_dictionary("AP").unwrap().clone();
    Some(content(doc, ap.get_reference(key)?).1)
}

fn no_problems(bytes: &[u8]) {
    assert_eq!(Document::open(bytes).unwrap().check(), vec![]);
}

/// The matrix that places the icon.
fn placed(content: &str) -> Vec<f64> {
    let line = content.lines().find(|l| l.ends_with(" cm")).unwrap();
    line.trim_end_matches(" cm").split(' ').map(|n| n.parse().unwrap()).collect()
}

#[test]
fn icons_and_captions() {
    let mut forms = Vec::new();
    let bytes = button(|doc, button, widget| {
        forms = [0.2, 0.5, 0.8].map(|red| icon(doc, red)).to_vec();
        let button = button
            .with_icon(forms[0], CaptionPosition::Right)
            .with_rollover_icon(forms[1])
            .with_down_icon(forms[2])
            .with_rollover_caption("Go?")
            .with_down_caption("Gone")
            .with_fit(IconFit { scaling: IconScaling::Never, position: (0.0, 1.0), ..IconFit::default() });
        Ok((button, widget.with_border(Some(DeviceColor::BLACK), 1.0, BorderStyle::Solid)))
    })
    .unwrap();
    no_problems(&bytes);
    let doc = Document::open(&bytes).unwrap();
    let (id, dict) = widget(&doc, "go");
    let look = doc.button_look(id).unwrap();
    assert_eq!((look.caption.as_deref(), look.icon), (Some("Go"), Some(forms[0])));
    assert_eq!((look.rollover.caption.as_deref(), look.rollover.icon), (Some("Go?"), Some(forms[1])));
    assert_eq!((look.down.caption.as_deref(), look.down.icon), (Some("Gone"), Some(forms[2])));
    assert_eq!((look.position, look.fit.scaling), (CaptionPosition::Right, IconScaling::Never));
    assert_eq!(look.fit.position, (0.0, 1.0));
    assert!(dict.get_name("H").is_some_and(|h| *h == "P"));
    let mk = dict.get_dictionary("MK").unwrap();
    assert_eq!(mk.get_integer("TP"), Some(4));

    let shown = ["N", "R", "D"].map(|key| appearance(&doc, "go", key).unwrap());
    for (content, caption) in shown.iter().zip(["(Go)", "(Go?)", "(Gone)"]) {
        assert!(content.contains(caption) && content.contains(" Do"), "{content}");
        // Not scaled, at the top left within the border.
        let [a, _, _, d, e, f] = placed(content)[..] else { panic!() };
        assert_eq!((a, d, e, f), (1.0, 1.0, 1.0, 29.0), "{content}");
    }
}

#[test]
fn places_of_captions() {
    let with = |position: CaptionPosition, size: f64| {
        let bytes = button(|doc, mut button, widget| {
            button.style.size = size;
            let icon = icon(doc, 1.0);
            Ok((button.with_icon(icon, position), widget.with_border(None, 0.0, BorderStyle::Solid)))
        })
        .unwrap();
        no_problems(&bytes);
        appearance(&Document::open(&bytes).unwrap(), "go", "N").unwrap()
    };
    let text_at = |content: &str| -> (f64, f64) {
        let line = content.lines().find(|l| l.ends_with(" Td") || l.ends_with(" Tm")).unwrap();
        let n: Vec<f64> = line[..line.len() - 3].split(' ').map(|n| n.parse().unwrap()).collect();
        (n[n.len() - 2], n[n.len() - 1])
    };
    let only = with(CaptionPosition::NoCaption, 10.0);
    assert!(!only.contains("Tj"));
    // 100 x 40 points for 20 x 10: four times as large, in the middle.
    assert_eq!(placed(&only), [4.0, 0.0, 0.0, 4.0, 10.0, 0.0]);
    assert_eq!(placed(&with(CaptionPosition::Overlaid, 10.0)), [4.0, 0.0, 0.0, 4.0, 10.0, 0.0]);
    for size in [10.0, 0.0] {
        let [below, above, left, right] =
            [CaptionPosition::Below, CaptionPosition::Above, CaptionPosition::Left, CaptionPosition::Right]
                .map(|position| with(position, size));
        assert!(placed(&below)[5] > 10.0 && text_at(&below).1 < 10.0, "{below}");
        assert!(placed(&above)[5].abs() < 0.01 && text_at(&above).1 > 25.0, "{above}");
        assert!(placed(&left)[4] > 15.0 && text_at(&left).0 < 10.0, "{left}");
        assert!(placed(&right)[4].abs() < 15.0 && text_at(&right).0 > 75.0, "{right}");
    }
}

#[test]
fn wrong_buttons() {
    type Make = fn(&mut DocumentBuilder, PushButton, Widget) -> Made;
    let cases: [(Make, &str); 7] = [
        (|_, b, w| Ok((PushButton { position: CaptionPosition::Below, ..b }, w)), "requires an icon"),
        (
            |doc, b, w| {
                let icon = icon(doc, 1.0);
                Ok((b.with_down_icon(icon), w))
            },
            "no icon",
        ),
        (
            |doc, b, w| {
                let icon = icon(doc, 1.0);
                let fit = IconFit { position: (0.0, 1.5), ..IconFit::default() };
                Ok((b.with_icon(icon, CaptionPosition::Left).with_fit(fit), w))
            },
            "between 0.0 and 1.0",
        ),
        (
            |doc, b, w| {
                let other = doc.add_object(Dictionary::new());
                Ok((b.with_icon(other, CaptionPosition::Left), w))
            },
            "form XObject",
        ),
        (
            |_, b, w| Ok((b.with_down_caption("x"), Widget { highlight: Some(Highlight::Invert), ..w })),
            "Highlight::Push",
        ),
        (
            |doc, b, w| {
                let icon = icon(doc, 1.0);
                Ok((PushButton { caption: "W".repeat(40), ..b }.with_icon(icon, CaptionPosition::Left), w))
            },
            "no space for its icon",
        ),
        (
            |_, b, w| {
                let look = WidgetLook { text: Some(DeviceColor::Gray(2.0)), ..WidgetLook::default() };
                Ok((b, w.with_down(look)))
            },
            "colour",
        ),
    ];
    for (make, message) in cases {
        let error = button(make).unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
    }
}

#[test]
fn other_appearances_of_widgets() {
    let (mut doc, font) = builder();
    let mut page = page();
    let hover = WidgetLook { background: Some(DeviceColor::Gray(0.75)), ..WidgetLook::default() };
    let down =
        WidgetLook { text: Some(DeviceColor::Rgb(1.0, 0.0, 0.0)), border: Some(DeviceColor::Gray(0.25)), ..hover };
    let check = doc.add_field(Field::check_box("news", true)).unwrap();
    let place = |x: f64| {
        let widget = Widget::new(Rect::new(x, 20.0, x + 20.0, 40.0));
        widget.with_border(Some(DeviceColor::BLACK), 1.0, BorderStyle::Solid)
    };
    page.add_widget(&mut doc, check, place(20.0).with_rollover(hover).with_down(down)).unwrap();
    let plain = doc.add_field(Field::button("plain", TextStyle::new(font, 8.0), "Go", None)).unwrap();
    page.add_widget(&mut doc, plain, place(60.0).with_down(down)).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    no_problems(&bytes);
    let doc = Document::open(&bytes).unwrap();
    let (_, news) = widget(&doc, "news");
    assert!(news.get_name("H").is_some_and(|h| *h == "P"));
    let ap = news.get_dictionary("AP").unwrap();
    let state = |key: &str, state: &str| content(&doc, ap.get_dictionary(key).unwrap().get_reference(state).unwrap()).1;
    assert!(!state("N", "Yes").contains("0.75 g") && state("R", "Yes").contains("0.75 g"));
    assert!(state("D", "Yes").contains("1 0 0 RG") && state("D", "Yes").contains("0.25 G"));
    assert!(!state("D", "Off").contains("1 0 0 RG") && state("D", "Off").contains("0.75 g"));
    assert!(appearance(&doc, "plain", "R").is_none());
    assert!(appearance(&doc, "plain", "D").unwrap().contains("1 0 0 rg"));

    // Switching it off keeps all appearances.
    let mut form = doc.fill_form().unwrap();
    form.set_checked("news", false).unwrap();
    let filled = form.finish().unwrap();
    let doc = Document::open(&filled).unwrap();
    assert_eq!(doc.check(), vec![]);
    assert_eq!(widget(&doc, "news").1.get_dictionary("AP").unwrap().len(), 3);

    // Text fields would show an old value.
    let (mut doc, font) = builder();
    let field = doc.add_field(Field::text("a", TextField::new(TextStyle::new(font, 8.0)))).unwrap();
    let error = PageBuilder::new(Rect::a5()).add_widget(&mut doc, field, place(20.0).with_rollover(hover)).map(drop);
    assert!(error.unwrap_err().to_string().contains("variable text"));
}

/// Changes an object of a file.
fn change(bytes: &[u8], id: ObjectId, change: impl FnOnce(&mut Dictionary)) -> Vec<u8> {
    let file = PdfFile::parse(bytes).unwrap();
    let mut dict = file.get_dictionary(id).unwrap();
    change(&mut dict);
    let mut update = IncrementalUpdate::new(&file);
    update.set(id, dict).unwrap();
    update.write().unwrap()
}

#[test]
fn wrong_characteristics_are_reported() {
    let bytes = button(|doc, button, widget| {
        let icon = icon(doc, 1.0);
        Ok((button.with_icon(icon, CaptionPosition::Left), widget))
    })
    .unwrap();
    let (id, dict) = widget(&Document::open(&bytes).unwrap(), "go");
    for (key, value, message) in [
        ("TP", 7.into(), "0 to 6"),
        ("I", Object::Dictionary(Dictionary::new()), "form XObject"),
        ("RI", id.into(), "form XObject"),
        ("IF", Dictionary::new().with("SW", 1).into(), "SW"),
    ] {
        let mk = dict.get_dictionary("MK").unwrap().clone().with(key, value);
        let broken = change(&bytes, id, |d| d.set("MK", mk));
        let found = Document::open(&broken).unwrap().check();
        assert!(found.iter().any(|d| d.clause == "12.5.6.19" && d.message.contains(message)), "{key}: {found:?}");
    }
    // Only push-buttons have icons.
    let (mut doc, _) = builder();
    let mut page = page();
    let check = doc.add_field(Field::check_box("news", true)).unwrap();
    page.add_widget(&mut doc, check, Widget::new(Rect::new(20.0, 20.0, 40.0, 40.0))).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let (id, _) = widget(&Document::open(&bytes).unwrap(), "news");
    let broken = change(&bytes, id, |d| d.set("MK", Dictionary::new().with("RC", PdfString::literal(b"x".to_vec()))));
    let found = Document::open(&broken).unwrap().check();
    assert!(found.iter().any(|d| d.message.contains("only for push-buttons")), "{found:?}");
}

/// A document with a button for an action.
fn acting(version: Version, action: Action) -> telchar_syntax::Result<Vec<u8>> {
    let mut doc = DocumentBuilder::with_version(version);
    let font = doc.add_font(INTER)?;
    let font = doc.add_field_font(font)?;
    let field = doc.add_field(Field::button("go", TextStyle::new(font, 10.0), "Go", Some(action)))?;
    let mut page = page();
    page.add_widget(&mut doc, field, Widget::new(Rect::new(20.0, 20.0, 120.0, 60.0)))?;
    doc.add_page(page)?;
    doc.finish()
}

#[test]
fn options_of_submissions() {
    let submit = |version: Version, format: SubmitFormat, options: SubmitOptions| {
        let action =
            Action::Submit { url: "https://example.com/".into(), fields: FieldSelection::All, format, options };
        let bytes = acting(version, action)?;
        let doc = Document::open(&bytes)?;
        assert_eq!(doc.check(), vec![]);
        Ok::<_, telchar_syntax::Error>(widget(&doc, "go").1.get_dictionary("A").unwrap().clone())
    };
    let v2 = Version::PDF_2_0;
    let none = SubmitOptions::default();
    let all = SubmitOptions {
        include_empty: true,
        canonical_dates: true,
        annotations: true,
        own_annotations_only: true,
        updates: true,
        without_source: true,
        charset: Some(SubmitCharset::ShiftJis),
        ..none
    };
    let action = submit(v2, SubmitFormat::Fdf, all).unwrap();
    // The bits 2, 7, 8, 10, 11 and 12 of Table 240.
    assert_eq!(action.get_integer("Flags"), Some(2 | 64 | 128 | 512 | 1024 | 2048));
    assert_eq!(action.get("CharSet"), Some(&Object::String(PdfString::literal(b"Shift-JIS".to_vec()))));
    let embedded = submit(v2, SubmitFormat::Fdf, SubmitOptions { embed_document: true, ..none }).unwrap();
    assert_eq!(embedded.get_integer("Flags"), Some(1 << 13));
    let coordinates = SubmitOptions { coordinates: true, ..none };
    let html = submit(v2, SubmitFormat::HtmlGet, coordinates).unwrap();
    assert_eq!(html.get_integer("Flags"), Some(4 | 8 | 16));

    let fails = |version, format, options| submit(version, format, options).unwrap_err().to_string();
    assert!(fails(v2, SubmitFormat::Fdf, coordinates).contains("HTML"));
    assert!(fails(v2, SubmitFormat::Html, SubmitOptions { updates: true, ..none }).contains("FDF"));
    assert!(fails(v2, SubmitFormat::Fdf, SubmitOptions { own_annotations_only: true, ..none }).contains("include"));
    let both = SubmitOptions { without_source: true, embed_document: true, ..none };
    assert!(fails(v2, SubmitFormat::Fdf, both).contains("embed"));
    let charset = SubmitOptions { charset: Some(SubmitCharset::Utf8), ..none };
    assert!(fails(Version::PDF_1_7, SubmitFormat::Fdf, charset).contains("PDF 2.0"));
}

#[test]
fn wrong_actions_are_reported() {
    let bytes = acting(Version::PDF_2_0, Action::Reset(FieldSelection::All)).unwrap();
    let (id, _) = widget(&Document::open(&bytes).unwrap(), "go");
    let problems = |action: Dictionary| {
        let broken = change(&bytes, id, |d| d.set("A", action));
        let found = Document::open(&broken).unwrap().check();
        found.into_iter().map(|d| d.message).collect::<Vec<_>>().join("\n")
    };
    let submit = |flags: i64| {
        problems(
            Dictionary::new()
                .with("S", Object::name("SubmitForm"))
                .with(
                    "F",
                    Dictionary::new()
                        .with("FS", Object::name("URL"))
                        .with("F", PdfString::literal(b"https://a.example/".to_vec())),
                )
                .with("Flags", flags),
        )
    };
    assert_eq!(submit(0), "");
    // Submitting the PDF ignores the other flags.
    assert_eq!(submit(256 | 8 | 64), "");
    for (flags, message) in [
        (8, "ExportFormat"),
        (16, "ExportFormat"),
        (4 | 64, "FDF only"),
        (1024, "IncludeAnnotations"),
        (1 << 12, "undefined"),
    ] {
        assert!(submit(flags).contains(message), "{flags}: {}", submit(flags));
    }
    let windows = |win: Dictionary| problems(Dictionary::new().with("S", Object::name("Launch")).with("Win", win));
    let deprecated = windows(Dictionary::new().with("F", PdfString::literal(b"notepad".to_vec())));
    assert!(deprecated.contains("deprecated") && !deprecated.contains("Table 208"), "{deprecated}");
    assert!(windows(Dictionary::new()).contains("Table 208"));
}

#[test]
fn scripts_in_streams() {
    let (mut doc, font) = builder();
    let shared = doc.add_script_stream("calculate(); // Ω");
    doc.add_script("start", shared).unwrap();
    doc.set_open_action(Action::Script(shared.into()));
    let text = Field::text("a", TextField::new(TextStyle::new(font, 8.0))).with_script(FieldEvent::Calculate, shared);
    let field = doc.add_field(text).unwrap();
    let mut page = page();
    page.add_widget(&mut doc, field, Widget::new(Rect::new(20.0, 20.0, 120.0, 40.0))).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    no_problems(&bytes);
    let doc = Document::open(&bytes).unwrap();
    let actions = doc.actions().unwrap();
    assert_eq!(actions.len(), 3);
    for action in &actions {
        assert_eq!(action.script(&doc).unwrap().as_deref(), Some("calculate(); // Ω"));
    }
    // A stream of another document.
    let (mut other, _) = builder();
    other.add_script("start", EcmaScript::Stream(shared)).unwrap();
    other.add_page(PageBuilder::new(Rect::a5())).unwrap();
    assert!(other.finish().unwrap_err().to_string().contains("not added"));
}

#[test]
fn former_targets_of_links() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let mut link = Link::new(Rect::new(0.0, 0.0, 50.0, 20.0), Target::Uri("https://example.org/new".into()));
    link.former_uri = Some("https://example.org/ä".into());
    page.add_link_annotation(link);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let found = doc.check();
    assert!(found.iter().all(|d| !d.message.contains("PA")), "{found:?}");
    let annotations = doc.annotations(&doc.pages().unwrap()[0]).unwrap();
    let former = annotations[0].dict.get_dictionary("PA").unwrap();
    assert_eq!(former.get("URI"), Some(&Object::String(PdfString::literal(b"https://example.org/%C3%A4".to_vec()))));
}

/// A form with a text field whose font is `font`, a dictionary made from new
/// objects.
fn with_font(make: impl FnOnce(&mut IncrementalUpdate<'_, '_>) -> Dictionary) -> Vec<u8> {
    let (mut doc, font) = builder();
    let field = doc.add_field(Field::text("a", TextField::new(TextStyle::new(font, 10.0)))).unwrap();
    let mut page = page();
    page.add_widget(&mut doc, field, Widget::new(Rect::new(20.0, 20.0, 120.0, 40.0))).unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let (id, mut dict) = widget(&Document::open(&bytes).unwrap(), "a");
    let file = PdfFile::parse(&bytes).unwrap();
    let mut update = IncrementalUpdate::new(&file);
    let font = make(&mut update);
    let font = update.add(font);
    let form = Document::open(&bytes).unwrap().catalog().get_reference("AcroForm").unwrap();
    let resources = Dictionary::new().with("Font", Dictionary::new().with("X", font));
    update.set(form, file.get_dictionary(form).unwrap().with("DR", resources)).unwrap();
    dict.set("DA", PdfString::literal(b"0 g /X 10 Tf".to_vec()));
    dict.remove(b"AP");
    update.set(id, dict).unwrap();
    update.write().unwrap()
}

fn fill(bytes: &[u8], text: &str) -> telchar_syntax::Result<String> {
    let doc = Document::open(bytes)?;
    let mut form = doc.fill_form()?;
    form.set_text("a", text)?;
    let filled = form.finish()?;
    let doc = Document::open(&filled)?;
    assert_eq!(doc.form()?.unwrap().field("a").unwrap().value, FieldValue::Text(text.into()));
    Ok(appearance(&doc, "a", "N").unwrap())
}

fn named(subtype: &str, base: &str) -> Dictionary {
    let name = |text: &str| Object::Name(telchar_syntax::Name::new(text.as_bytes().to_vec()).unwrap());
    Dictionary::new().with("Type", Object::name("Font")).with("Subtype", name(subtype)).with("BaseFont", name(base))
}

#[test]
fn symbol_fonts_in_fields() {
    let symbol = with_font(|_| named("Type1", "Symbol"));
    assert!(fill(&symbol, "αΩ≤").unwrap().contains("<6157A3> Tj"));
    // The micro sign looks like the Greek letter.
    assert!(fill(&symbol, "µ").unwrap().contains("(m) Tj"));
    assert_eq!(fill(&symbol, "a").unwrap_err().kind, ErrorKind::InvalidContent);
    let dingbats = with_font(|_| {
        let encoding = Dictionary::new().with("Differences", Object::Array(vec![65.into(), Object::name("a20")]));
        named("Type1", "ZapfDingbats").with("Encoding", encoding)
    });
    assert!(fill(&dingbats, "✖✔").unwrap().contains("(64) Tj") || fill(&dingbats, "✖✔").unwrap().contains("(6A) Tj"));
    // Names of the standard encodings do not change such fonts.
    let latin = with_font(|_| named("Type1", "ZapfDingbats").with("Encoding", Object::name("WinAnsiEncoding")));
    assert!(fill(&latin, "✔").unwrap().contains("(4) Tj"));
}

#[test]
fn type_3_fonts_in_fields() {
    let (mut doc, font) = builder();
    let mut pixels = Type3Font::new("Pixels", 8.0);
    for (c, width) in [('a', 8.0), ('b', 4.0)] {
        let mut glyph = Type3Glyph::uncolored(width, Rect::new(0.0, -2.0, width, 6.0));
        glyph.content().rect(0.0, 0.0, width - 1.0, 6.0).fill(FillRule::NonZero);
        pixels.add_glyph(c, glyph).unwrap();
    }
    let pixels = doc.add_type3_font(pixels).unwrap();
    let field = doc.add_field(Field::text("a", TextField::new(TextStyle::new(font, 10.0)))).unwrap();
    let mut page = page();
    page.add_widget(&mut doc, field, Widget::new(Rect::new(20.0, 20.0, 120.0, 40.0))).unwrap();
    page.draw_text(&mut doc, pixels, 8.0, 20.0, 100.0, "ab").unwrap();
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let is_type3 = |id: &ObjectId| {
        doc.file().get_dictionary(*id).is_ok_and(|d| d.get_name("Subtype").is_some_and(|s| *s == "Type3"))
    };
    let font = doc.file().object_ids().find(is_type3).unwrap();
    let form = doc.catalog().get_reference("AcroForm").unwrap();
    let resources = Dictionary::new().with("Font", Dictionary::new().with("X", font));
    let bytes = change(&bytes, form, |d| d.set("DR", resources));
    let (id, _) = widget(&doc, "a");
    let bytes = change(&bytes, id, |d| {
        d.set("DA", PdfString::literal(b"0 g /X 0 Tf".to_vec()));
        d.set("Q", 2);
        d.remove(b"AP");
    });
    let shown = fill(&bytes, "abba").unwrap();
    // The size follows from the height, the place from the widths: the text
    // is three times as wide as the size, and ends 3 points before the edge.
    let size: f64 = shown.split("/X ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!((size - 16.0).abs() < 2.1, "{shown}");
    let line = shown.lines().find(|l| l.ends_with(" Td") || l.ends_with(" Tm")).unwrap();
    let x: f64 = line.split(' ').rev().nth(2).unwrap().parse().unwrap();
    assert!((100.0 - x - 3.0 * size - 2.0).abs() < 1.1, "{size} {line}");
    assert_eq!(fill(&bytes, "c").unwrap_err().kind, ErrorKind::InvalidContent);
}

/// A Type 0 font around Inter. `cmap` is the program of an embedded CMap.
fn composite(update: &mut IncrementalUpdate<'_, '_>, cmap: Option<&str>, to_unicode: Option<&str>) -> Dictionary {
    let program = update.add(Stream { dict: Dictionary::new(), data: INTER.to_vec() });
    let descriptor =
        update.add(named("x", "Inter").with("Type", Object::name("FontDescriptor")).with("FontFile2", program));
    let descendant = update.add(
        named("CIDFontType2", "Inter")
            .with("FontDescriptor", descriptor)
            .with("DW", 500)
            .with("CIDToGIDMap", Object::name("Identity")),
    );
    let mut font = named("Type0", "Inter").with("DescendantFonts", Object::Array(vec![descendant.into()]));
    font.set("Encoding", Object::name("Identity-H"));
    if let Some(cmap) = cmap {
        let cmap = Stream { dict: Dictionary::new().with("Type", Object::name("CMap")), data: cmap.into() };
        font.set("Encoding", update.add(cmap));
    }
    if let Some(map) = to_unicode {
        font.set("ToUnicode", update.add(Stream { dict: Dictionary::new(), data: map.into() }));
    }
    font
}

#[test]
fn other_type_0_fonts_in_fields() {
    // One byte per character; the codes are not the CIDs.
    let cmap =
        "begincmap 1 begincodespacerange <00> <FF> endcodespacerange 1 begincidrange <41> <5A> 700 endcidrange endcmap";
    let unicode = "begincmap 1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfrange <41> <5A> <0061> endbfrange endcmap";
    let bytes = with_font(|update| composite(update, Some(cmap), Some(unicode)));
    assert!(fill(&bytes, "abz").unwrap().contains("(ABZ) Tj"));

    // Without ToUnicode, the font program tells the characters.
    let bytes = with_font(|update| composite(update, None, None));
    let font = telchar_fonts::Font::parse(INTER.to_vec()).unwrap();
    let shown = fill(&bytes, "Äß").unwrap();
    let [a, b] = ['Ä', 'ß'].map(|c| font.glyph_index(c).unwrap().to_be_bytes());
    let codes = Object::String(PdfString::literal([a, b].concat()));
    let codes = String::from_utf8(telchar_syntax::to_vec(&codes).unwrap()).unwrap();
    assert!(shown.contains(&format!("{codes} Tj")), "{shown} {codes}");

    let vertical =
        with_font(|update| composite(update, None, Some(unicode)).with("Encoding", Object::name("Identity-V")));
    assert_eq!(fill(&vertical, "a").unwrap_err().kind, ErrorKind::Unsupported("9.7.4.3"));
    // The collection of the CMap tells the characters (9.10.2).
    let japanese = with_font(|update| composite(update, None, None).with("Encoding", Object::name("90ms-RKSJ-H")));
    let shown = fill(&japanese, "A日").unwrap();
    assert!(shown.contains("(A\\223\\372) Tj") || shown.contains("<4193FA> Tj"), "{shown}");
    let unknown = with_font(|update| composite(update, None, None).with("Encoding", Object::name("My-H")));
    assert!(fill(&unknown, "A").unwrap_err().to_string().contains("Table 116"));
}
