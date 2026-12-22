//! Actions (12.6), viewer preferences (12.2), articles (12.4.3),
//! presentations (12.4.4), page boundaries (14.11.2) and thumbnails (12.3.4).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_document::{
    Action, ActionPlace, Annotation, Article, AttachedFile, ColorSpace, Destination, Document, DocumentBuilder,
    DocumentEvent, Duplex, EmbeddedStep, Field, FieldEvent, FieldFont, FieldSelection, Guideline, HideTarget,
    ImageSource, Layer, LayerChange, Motion, NamedAction, NoteIcon, OutlineItem, PageBox, PageBuilder, PageEvent,
    PageLayout, PageMode, PresentationStep, PrintScaling, ReadingDirection, Rect, RemoteArticle, RemoteDestination,
    Target, TextField, TextStyle, Transition, TransitionStyle, View, ViewerPreferences, Widget, WidgetEvent,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{Dictionary, Object, ObjectId, PdfString};

fn page() -> PageBuilder {
    PageBuilder::new(Rect::new(0.0, 0.0, 300.0, 400.0))
}

fn field_font(doc: &mut DocumentBuilder) -> FieldFont {
    let font = doc.add_font(include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf").to_vec()).unwrap();
    doc.add_field_font(font).unwrap()
}

fn text(object: impl Into<Object>) -> String {
    let text = String::from_utf8(telchar_syntax::to_vec(&object.into()).unwrap()).unwrap();
    [" /", " (", " <", " ["].iter().fold(text, |text, pair| text.replace(pair, &pair[1..]))
}

/// A document whose only page has a link with this action.
fn with_action(doc: DocumentBuilder, action: Action) -> telchar_syntax::Result<String> {
    let mut doc = doc;
    let mut first = page();
    first.add_link(Rect::new(10.0, 10.0, 50.0, 30.0), action.into());
    doc.add_page(first)?;
    let bytes = doc.finish()?;
    let read = Document::open(&bytes)?;
    assert_eq!(read.check(), []);
    let link = read.links(&read.pages()?[0])?.remove(0);
    Ok(text(link.target.unwrap()))
}

fn written(action: Action) -> String {
    with_action(DocumentBuilder::new(), action).unwrap()
}

fn fails(action: Action) -> String {
    with_action(DocumentBuilder::new(), action).unwrap_err().to_string()
}

#[test]
fn simple_actions() {
    assert_eq!(written(Action::Named(NamedAction::PreviousPage)), "<</Type/Action/S/Named/N/PrevPage>>");
    assert_eq!(written(Action::Script("a(1);".into())), "<</Type/Action/S/JavaScript/JS(a\\(1\\);)>>");
    let uri = written(Action::UriWithPosition("map ä".into()));
    assert_eq!(uri, "<</Type/Action/S/URI/URI(map%20%C3%A4)/IsMap true>>");
    // A link with a plain target stays a plain link.
    let target = Target::from(Action::Go(Target::Named("x".into())));
    assert_eq!(target, Target::Named("x".into()));
    assert_eq!(Action::from(target), Action::Go(Target::Named("x".into())));
}

#[test]
fn sequences() {
    let named = |n| Action::Named(n);
    let two = named(NamedAction::FirstPage).then(named(NamedAction::NextPage));
    assert_eq!(written(two.clone()), "<</Type/Action/S/Named/N/FirstPage/Next<</Type/Action/S/Named/N/NextPage>>>>");
    // Nested sequences run in the same order as a single one.
    let nested = Action::Sequence(vec![two, Action::Sequence(vec![named(NamedAction::LastPage)])]);
    let nested = written(nested);
    assert!(
        nested.contains("/Next[<</Type/Action/S/Named/N/NextPage>><</Type/Action/S/Named/N/LastPage>>]"),
        "{nested}"
    );
    assert!(fails(Action::Sequence(Vec::new())).contains("empty"));
}

#[test]
fn other_files() {
    let mut doc = DocumentBuilder::new();
    let file = doc.add_file(&AttachedFile::external("other.pdf")).unwrap();
    let destination = Destination { page: 3, view: View::FitH(Some(100.0)) };
    let remote = Action::GoRemote {
        file,
        destination: RemoteDestination::Element { id: "chap-2".into(), otherwise: destination },
        new_window: Some(true),
    };
    let remote = with_action(doc, remote).unwrap();
    assert!(remote.contains("/D[3/FitH 100]/SD[(chap-2)/FitH 100]/NewWindow true"), "{remote}");

    let mut doc = DocumentBuilder::new();
    let file = doc.add_file(&AttachedFile::external("other.pdf")).unwrap();
    let article = Action::RemoteArticle { file, article: RemoteArticle::Title("News".into()), part: Some(1) };
    assert!(with_action(doc, article).unwrap().contains("/D(News)/B 1"));

    let mut doc = DocumentBuilder::new();
    let program = doc.add_file(&AttachedFile::external("setup.exe")).unwrap();
    let launch = with_action(doc, Action::Launch { file: program, new_window: None }).unwrap();
    assert!(launch.starts_with("<</Type/Action/S/Launch/F "), "{launch}");

    // Embedded files need another action (12.6.4.3 NOTE).
    let mut doc = DocumentBuilder::new();
    let file = doc.add_file(&AttachedFile::embedded("a.pdf", "%PDF")).unwrap();
    let destination = RemoteDestination::Named("x".into());
    let error = with_action(doc, Action::GoRemote { file, destination, new_window: None }).unwrap_err();
    assert!(error.to_string().contains("GoEmbedded"), "{error}");
}

/// The examples in 12.6.4.4: a grandchild and a sibling.
#[test]
fn embedded_files() {
    let go = |path, destination| Action::GoEmbedded { file: None, path, destination, new_window: None };
    let chapter = || RemoteDestination::Named("Chapter 1".into());
    let grandchild =
        vec![EmbeddedStep::Attachment("Embedded document".into()), EmbeddedStep::Annotation { page: 3, index: 0 }];
    assert_eq!(
        written(go(grandchild, chapter())),
        "<</Type/Action/S/GoToE/D(Chapter 1)/T<</R/C/N(Embedded document)/T<</R/C/P 3/A 0>>>>>>"
    );
    let sibling = vec![EmbeddedStep::Parent, EmbeddedStep::Attachment("Another".into())];
    assert!(written(go(sibling, chapter())).ends_with("/T<</R/P/T<</R/C/N(Another)>>>>>>"));
    assert!(fails(go(Vec::new(), chapter())).contains("Table 204"));
    let otherwise = Destination { page: 0, view: View::Fit };
    let element = RemoteDestination::Element { id: "x".into(), otherwise };
    assert!(fails(go(vec![EmbeddedStep::Parent], element)).contains("Table 204"));
}

/// The example in 12.6.4.13.
#[test]
fn layers() {
    let mut doc = DocumentBuilder::new();
    let layers: Vec<_> = (0..5).map(|i| doc.add_layer(Layer::new(format!("L{i}"))).unwrap()).collect();
    let changes = vec![
        LayerChange::Off(layers[0]),
        LayerChange::Off(layers[1]),
        LayerChange::Toggle(layers[2]),
        LayerChange::Toggle(layers[3]),
        LayerChange::On(layers[4]),
    ];
    let r = |i: usize| format!("{} 0 R", layers[i].object().number);
    let expected = format!(
        "<</Type/Action/S/SetOCGState/State[/OFF {} {}/Toggle {} {}/ON {}]/PreserveRB false>>",
        r(0),
        r(1),
        r(2),
        r(3),
        r(4)
    );
    let action = Action::SetLayers { changes: changes.clone(), keep_alternatives: false };
    assert_eq!(with_action(doc, action.clone()).unwrap(), expected);
    // Layers of another document.
    assert!(fails(action).contains("layer"));
    assert!(fails(Action::SetLayers { changes: Vec::new(), keep_alternatives: true }).contains("layer"));
}

#[test]
fn hiding() {
    let mut doc = DocumentBuilder::new();
    let font = field_font(&mut doc);
    let field = doc.add_field(Field::text("a.b", TextField::new(TextStyle::new(font, 10.0)))).unwrap();
    let mut first = page();
    let note = first.add_annotation(&mut doc, Annotation::note(10.0, 300.0, NoteIcon::Help)).unwrap();
    first.add_widget(&mut doc, field, Widget::new(Rect::new(10.0, 100.0, 90.0, 120.0))).unwrap();
    let hide = |targets| Action::Hide { targets, hide: true };
    let both = hide(vec![HideTarget::Annotation(note), HideTarget::Field("a".into())]);
    first.add_link(Rect::new(10.0, 10.0, 50.0, 30.0), both.into());
    doc.add_page(first).unwrap();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let actions = read.actions().unwrap();
    let targets = actions[0].dict.get_array("T").unwrap();
    assert_eq!(targets, [note.object().into(), Object::from(PdfString::literal(b"a".to_vec()))]);

    assert!(fails(hide(vec![HideTarget::Field("missing".into())])).contains("missing"));
    assert!(fails(hide(vec![HideTarget::Annotation(note)])).contains("no page"));
    assert!(fails(hide(Vec::new())).contains("needs"));
    let reset = Action::Reset(FieldSelection::Only(vec!["missing".into()]));
    assert!(fails(reset).contains("missing"));
}

#[test]
fn events_and_scripts() {
    let mut doc = DocumentBuilder::new();
    doc.set_open_action(Action::Script("open();".into()));
    doc.add_script("b", "function b() {}").unwrap();
    doc.add_script("a", "function a() {} // ü Ω").unwrap();
    assert!(doc.add_script("a", "").is_err());
    doc.set_event_script(DocumentEvent::WillPrint, "old();");
    doc.set_event_script(DocumentEvent::WillPrint, "print();");
    doc.set_base_uri("https://example.org/docs/");
    let font = field_font(&mut doc);
    let style = TextStyle::new(font, 10.0);
    let calculated =
        |name: &str| Field::text(name, TextField::new(style)).with_script(FieldEvent::Calculate, format!("{name}();"));
    let sum = doc.add_field(calculated("sum")).unwrap();
    let tax = doc.add_field(calculated("tax")).unwrap();
    let total = doc.add_field(calculated("total")).unwrap();
    let plain = doc.add_field(Field::text("plain", TextField::new(style))).unwrap();
    assert!(doc.set_calculation_order(&[plain]).is_err());
    assert!(doc.set_calculation_order(&[tax, tax]).is_err());
    doc.set_calculation_order(&[tax]).unwrap();
    let check_box = Field::check_box("box", false).with_script(FieldEvent::Format, "");
    assert!(doc.add_field(check_box).unwrap_err().to_string().contains("12.6.3"));

    let mut first = page();
    first.on(PageEvent::Open, Action::Named(NamedAction::NextPage));
    let rect = |y: f64| Rect::new(10.0, y, 90.0, y + 20.0);
    // One widget: events of the field and of the widget are in one dictionary.
    let widget = Widget::new(rect(10.0)).on(WidgetEvent::Focus, Action::Script("focus();".into()));
    first.add_widget(&mut doc, sum, widget).unwrap();
    first.add_widget(&mut doc, tax, Widget::new(rect(40.0))).unwrap();
    first.add_widget(&mut doc, tax, Widget::new(rect(70.0))).unwrap();
    first.add_widget(&mut doc, total, Widget::new(rect(100.0))).unwrap();
    doc.add_page(first).unwrap();
    let item = OutlineItem::new("Beep", Action::Script("app.beep();".into()).into());
    doc.set_outline(vec![item]);
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    assert_eq!(
        read.catalog().get_dictionary("URI").map(|d| text(d.clone())).unwrap(),
        "<</Base(https://example.org/docs/)>>"
    );

    let actions = read.actions().unwrap();
    let found: Vec<(String, String)> = actions
        .iter()
        .map(|a| (a.place.to_string(), a.script(&read).unwrap().unwrap_or_else(|| a.kind.clone())))
        .collect();
    let found: Vec<(&str, &str)> = found.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let outline = actions.last().unwrap().place.to_string();
    assert_eq!(
        found,
        [
            ("OpenAction", "open();"),
            ("script \"a\"", "function a() {} // ü Ω"),
            ("script \"b\"", "function b() {}"),
            ("document event WP", "print();"),
            ("event O of page index 0", "Named"),
            ("event Fo of annotation 0 of page index 0", "focus();"),
            ("event C of annotation 0 of page index 0", "sum();"),
            ("event C of annotation 3 of page index 0", "total();"),
            ("event C of field \"tax\"", "tax();"),
            (outline.as_str(), "app.beep();"),
        ]
    );
    assert!(matches!(actions.last().unwrap().place, ActionPlace::OutlineItem(_)));
    // The order of calculation: as given, then as added.
    let form = read.file().resolve(read.catalog().get("AcroForm").unwrap()).unwrap();
    let order = form.as_dictionary().unwrap().get_array("CO").unwrap().to_vec();
    let names: Vec<String> = order
        .iter()
        .map(|id| text(read.file().get_dictionary(id.as_reference().unwrap()).unwrap().get("T").unwrap().clone()))
        .collect();
    assert_eq!(names, ["(tax)", "(sum)", "(total)"]);

    // Two actions for one event.
    let mut doc = DocumentBuilder::new();
    let mut twice = page();
    twice.on(PageEvent::Open, Action::Script("".into())).on(PageEvent::Open, Action::Script("".into()));
    doc.add_page(twice).unwrap();
    assert!(doc.finish().is_err());
}

#[test]
fn opening() {
    let open = |target: Target| {
        let mut doc = DocumentBuilder::new();
        doc.add_page(page()).unwrap();
        doc.add_named_destination("start", Destination { page: 0, view: View::Fit });
        doc.set_open_action(target);
        let bytes = doc.finish().unwrap();
        let read = Document::open(&bytes).unwrap();
        assert_eq!(read.check(), []);
        text(read.catalog().get("OpenAction").unwrap().clone())
    };
    let destination = open(Target::Destination(Destination { page: 0, view: View::Fit }));
    assert!(destination.starts_with('[') && destination.ends_with("/Fit]"), "{destination}");
    // Table 29 only permits arrays and actions, not names.
    assert_eq!(open(Target::Named("start".into())), "<</Type/Action/S/GoTo/D(start)>>");
    assert!(open(Target::Uri("x".into())).contains("/S/URI"));
}

#[test]
fn viewer_preferences() {
    let mut doc = DocumentBuilder::new();
    doc.add_page(page()).unwrap();
    doc.add_page(page()).unwrap();
    doc.set_page_mode(PageMode::FullScreen);
    doc.set_page_layout(PageLayout::TwoPageRight);
    doc.set_viewer_preferences(ViewerPreferences {
        hide_toolbar: true,
        after_full_screen: Some(PageMode::Layers),
        direction: Some(ReadingDirection::RightToLeft),
        print_scaling: PrintScaling::ActualSizeEnforced,
        duplex: Some(Duplex::FlipLongEdge),
        pick_tray_by_size: Some(false),
        print_ranges: vec![(0, 0), (1, 1)],
        copies: Some(2),
        ..ViewerPreferences::default()
    });
    doc.set_display_doc_title();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    assert_eq!(text(read.catalog().get("PageLayout").unwrap().clone()), "/TwoPageRight");
    assert_eq!(
        text(read.catalog().get("ViewerPreferences").unwrap().clone()),
        "<</HideToolbar true/DisplayDocTitle true/NonFullScreenPageMode/UseOC/Direction/R2L/PrintScaling/None\
         /Enforce[/PrintScaling]/Duplex/DuplexFlipLongEdge/PickTrayByPDFSize false/PrintPageRange[1 1 2 2]\
         /NumCopies 2>>"
    );

    let error = |version, mode, preferences: ViewerPreferences| {
        let mut doc = DocumentBuilder::with_version(version);
        doc.add_page(page()).unwrap();
        doc.set_page_mode(mode);
        doc.set_viewer_preferences(preferences);
        doc.finish().unwrap_err().to_string()
    };
    let default = ViewerPreferences::default;
    let outline = ViewerPreferences { after_full_screen: Some(PageMode::Outline), ..default() };
    assert!(error(Version::PDF_2_0, PageMode::Pages, outline).contains("FullScreen"));
    let files = ViewerPreferences { after_full_screen: Some(PageMode::Attachments), ..default() };
    assert!(error(Version::PDF_2_0, PageMode::FullScreen, files).contains("attachments"));
    for range in [(0, 1), (1, 0)] {
        let ranges = ViewerPreferences { print_ranges: vec![range], ..default() };
        assert!(error(Version::PDF_2_0, PageMode::Pages, ranges).contains("does not exist"));
    }
    let copies = ViewerPreferences { copies: Some(0), ..default() };
    assert!(error(Version::PDF_2_0, PageMode::Pages, copies).contains("copies"));
    let enforced = ViewerPreferences { print_scaling: PrintScaling::ActualSizeEnforced, ..default() };
    assert!(error(Version { major: 1, minor: 7 }, PageMode::Pages, enforced).contains("PDF 2.0"));

    // Set by both ways.
    let mut doc = DocumentBuilder::new();
    doc.add_page(page()).unwrap();
    doc.set_page_mode(PageMode::Outline);
    doc.set_catalog_entry("PageMode", Object::name("UseNone")).unwrap();
    assert!(doc.finish().unwrap_err().to_string().contains("twice"));
}

#[test]
fn page_entries() {
    let build = |change: &dyn Fn(&mut PageBuilder)| {
        let mut doc = DocumentBuilder::new();
        let mut p = page();
        change(&mut p);
        doc.add_page(p)?;
        doc.finish()
    };
    let trim = Rect::new(20.0, 20.0, 280.0, 380.0);
    let guide = Guideline { color: [1.0, 0.0, 0.0], width: 0.5, dashes: vec![3.0, 2.0] };
    let bytes = build(&|p| {
        p.set_box(PageBox::Trim, trim).set_box(PageBox::Bleed, Rect::new(10.0, 10.0, 290.0, 390.0));
        p.set_guideline(PageBox::Trim, guide.clone()).set_user_unit(2.0).set_duration(5.0);
        p.set_transition(Transition::new(TransitionStyle::Split { vertical: true, outward: true }).with_duration(3.5));
    })
    .unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let dict = &read.pages().unwrap()[0].dict;
    let entry = |key: &str| text(dict.get(key).unwrap().clone());
    assert_eq!(entry("TrimBox"), "[20 20 280 380]");
    assert_eq!(entry("BoxColorInfo"), "<</TrimBox<</C[1 0 0]/W 0.5/S/D/D[3 2]>>>>");
    assert_eq!((entry("UserUnit"), entry("Dur")), ("2".into(), "5".into()));
    // The example in 12.4.4.1.
    assert_eq!(entry("Trans"), "<</Type/Trans/S/Split/Dm/V/M/O/D 3.5>>");

    let fails = |change: &dyn Fn(&mut PageBuilder)| build(change).unwrap_err().to_string();
    let outside = Rect::new(400.0, 0.0, 500.0, 100.0);
    assert!(
        fails(&|p| {
            p.set_box(PageBox::Art, outside);
        })
        .contains("ArtBox")
    );
    assert!(
        fails(&|p| {
            p.set_crop_box(Rect::new(5.0, 5.0, 5.0, 50.0));
        })
        .contains("CropBox")
    );
    assert!(
        fails(&|p| {
            p.set_guideline(PageBox::Art, guide.clone());
        })
        .contains("guidelines")
    );
    let wrong = Guideline { dashes: vec![0.0], ..guide.clone() };
    assert!(
        fails(&|p| {
            p.set_box(PageBox::Art, trim).set_guideline(PageBox::Art, wrong.clone());
        })
        .contains("Table 397")
    );
    for unit in [0.0, -1.0, f64::NAN] {
        assert!(
            fails(&|p| {
                p.set_user_unit(unit);
            })
            .contains("UserUnit")
        );
    }
    assert!(
        fails(&|p| {
            p.set_duration(-1.0);
        })
        .contains("duration")
    );
    let twice = fails(&|p| p.set_user_unit(1.0).set_entry("UserUnit", 2).unwrap());
    assert!(twice.contains("twice"), "{twice}");
}

#[test]
fn transitions() {
    let written = |style| {
        let action = Action::Transition(Transition::new(style));
        with_action(DocumentBuilder::new(), action).map_err(|e| e.to_string())
    };
    use TransitionStyle as S;
    for (style, expected) in [
        (S::Replace, "/S/R"),
        (S::Dissolve, "/S/Dissolve/D 1"),
        (S::Fade, "/S/Fade/D 1"),
        (S::Blinds { vertical: false }, "/S/Blinds/Dm/H/D 1"),
        (S::Box { outward: false }, "/S/Box/M/I/D 1"),
        (S::Wipe(Motion::Up), "/S/Wipe/Di 90/D 1"),
        (S::Glitter(Motion::DownRight), "/S/Glitter/Di 315/D 1"),
        (S::Push(Motion::Right), "/S/Push/Di 0/D 1"),
        (S::Cover(Motion::Down), "/S/Cover/Di 270/D 1"),
        (S::Uncover(Motion::Right), "/S/Uncover/Di 0/D 1"),
        (S::Fly { motion: None, outward: true, scale: 0.5, opaque: false }, "/S/Fly/M/O/Di/None/SS 0.5/B false/D 1"),
    ] {
        assert_eq!(written(style).unwrap(), format!("<</Type/Action/S/Trans/Trans<</Type/Trans{expected}>>>>"));
    }
    // Directions that Table 164 does not permit.
    for style in [
        S::Push(Motion::Left),
        S::Cover(Motion::Up),
        S::Wipe(Motion::DownRight),
        S::Glitter(Motion::Left),
        S::Fly { motion: None, outward: false, scale: 1.0, opaque: false },
        S::Fly { motion: Some(Motion::Right), outward: false, scale: f64::NAN, opaque: false },
    ] {
        assert!(written(style).is_err(), "{style:?}");
    }
    assert!(fails(Action::Transition(Transition::new(S::Fade).with_duration(-1.0))).contains("negative"));
}

#[test]
fn presentation_steps() {
    let mut doc = DocumentBuilder::new();
    let layer = doc.add_layer(Layer::new("Item").hidden()).unwrap();
    let switch = |change| Action::SetLayers { changes: vec![change], keep_alternatives: true };
    let mut first = page();
    first.add_step(PresentationStep { forward: Some(switch(LayerChange::Off(layer))), ..Default::default() });
    first.add_step(PresentationStep {
        forward: Some(switch(LayerChange::On(layer)).then(Action::Transition(Transition::new(TransitionStyle::Fade)))),
        backward: None,
        duration: Some(2.0),
    });
    first.add_step(PresentationStep { backward: Some(switch(LayerChange::Off(layer))), ..Default::default() });
    doc.add_page(first).unwrap();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let steps: Vec<(ActionPlace, String)> = read.actions().unwrap().into_iter().map(|a| (a.place, a.kind)).collect();
    let step = |forward, kind: &str| (ActionPlace::Step { page: 0, forward }, kind.to_owned());
    assert_eq!(
        steps,
        [step(true, "SetOCGState"), step(true, "SetOCGState"), step(true, "Trans"), step(false, "SetOCGState")]
    );
    let first = read.pages().unwrap()[0].dict.get_reference("PresSteps").unwrap();
    let node = read.file().get_dictionary(first).unwrap();
    assert!(!node.contains_key("Prev"));
    let second = read.file().get_dictionary(node.get_reference("Next").unwrap()).unwrap();
    assert_eq!(second.get_reference("Prev"), Some(first));
    assert_eq!(second.get_integer("Dur"), Some(2));
}

#[test]
fn articles() {
    let mut doc = DocumentBuilder::new();
    let article = doc.add_article(Article { author: Some("Jane".into()), ..Article::new("Man Bites Dog") });
    let (mut first, mut second) = (page(), page());
    let rects = [
        Rect::new(10.0, 10.0, 100.0, 300.0),
        Rect::new(110.0, 10.0, 200.0, 300.0),
        Rect::new(10.0, 200.0, 200.0, 300.0),
    ];
    first.add_article_part(&mut doc, article, rects[0]).unwrap();
    first.add_article_part(&mut doc, article, rects[1]).unwrap();
    second.add_article_part(&mut doc, article, rects[2]).unwrap();
    assert!(second.add_article_part(&mut doc, article, Rect::new(0.0, 0.0, 0.0, 9.0)).is_err());
    second.add_link(Rect::new(0.0, 0.0, 9.0, 9.0), Action::Article { article, part: Some(1) }.into());
    doc.add_page(first).unwrap();
    doc.add_page(second).unwrap();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let articles = read.articles().unwrap();
    assert_eq!(articles.len(), 1);
    assert_eq!(articles[0].title.as_deref(), Some("Man Bites Dog"));
    assert_eq!(articles[0].parts, [(0, rects[0]), (0, rects[1]), (1, rects[2])]);
    let beads = read.pages().unwrap()[0].dict.get_array("B").unwrap().to_vec();
    assert_eq!(beads.len(), 2);
    let action = &read.actions().unwrap()[0].dict;
    assert_eq!(action.get_reference("D"), Some(articles[0].id));
    assert_eq!(action.get("B"), Some(&beads[1]));

    // An article without parts, a part on a page that is missing, and a part
    // that does not exist.
    let mut doc = DocumentBuilder::new();
    doc.add_article(Article::new("Empty"));
    doc.add_page(page()).unwrap();
    assert!(doc.finish().unwrap_err().to_string().contains("at least one part"));
    let mut doc = DocumentBuilder::new();
    let article = doc.add_article(Article::new("Lost"));
    page().add_article_part(&mut doc, article, rects[0]).unwrap();
    doc.add_page(page()).unwrap();
    assert!(doc.finish().unwrap_err().to_string().contains("was not added"));
    let mut doc = DocumentBuilder::new();
    let article = doc.add_article(Article::new("Short"));
    assert!(with_action(doc, Action::Article { article, part: Some(0) }).is_err());
    // A page that is added twice.
    let mut doc = DocumentBuilder::new();
    let article = doc.add_article(Article::new("Twice"));
    let mut p = page();
    p.add_article_part(&mut doc, article, rects[0]).unwrap();
    doc.add_page(p.clone()).unwrap();
    doc.add_page(p).unwrap();
    assert!(doc.finish().unwrap_err().to_string().contains("twice"));
}

#[test]
fn thumbnails() {
    let mut doc = DocumentBuilder::new();
    let source = ImageSource::from_bytes(include_bytes!("../../../tests/fixtures/images/rgb8.png")).unwrap();
    let rgb = doc.add_image(&source).unwrap();
    let source_gray = ImageSource::from_bytes(include_bytes!("../../../tests/fixtures/images/gray8.png")).unwrap();
    let gray = doc.add_image(&source_gray).unwrap();
    let other = doc.add_image_in(&source, &ColorSpace::lab(telchar_document::WHITE_D50)).unwrap();
    let with = |image: ObjectId| {
        let mut p = page();
        p.set_thumbnail(image);
        p
    };
    doc.add_page(with(rgb)).unwrap();
    doc.add_page(with(gray)).unwrap();
    assert!(doc.add_page(with(other)).unwrap_err().to_string().contains("12.3.4"));
    let number = doc.add_object(Object::from(1));
    assert!(doc.add_page(with(number)).is_err());
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    assert_eq!(read.pages().unwrap()[0].dict.get_reference("Thumb"), Some(rgb));
}

/// A file with one page and these entries in the catalog and in the page.
fn raw(build: impl Fn(&mut FileWriter, ObjectId, &mut Dictionary, &mut Dictionary)) -> Vec<u8> {
    let mut file = FileWriter::new(Version::PDF_2_0);
    let (pages, page) = (file.reserve(), file.reserve());
    let mut catalog = Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages);
    let mut dict = Dictionary::new()
        .with("Type", Object::name("Page"))
        .with("Parent", pages)
        .with("Resources", Dictionary::new())
        .with("MediaBox", Object::Array([0, 0, 100, 100].map(Object::from).to_vec()));
    build(&mut file, page, &mut catalog, &mut dict);
    file.set(page, dict).unwrap();
    let kids = Object::Array(vec![page.into()]);
    file.set(pages, Dictionary::new().with("Type", Object::name("Pages")).with("Kids", kids).with("Count", 1)).unwrap();
    let root = file.add(catalog);
    file.write(&TrailerInfo { root, info: None }).unwrap()
}

fn problems(bytes: &[u8]) -> Vec<String> {
    let found = Document::open(bytes).unwrap().check();
    found.into_iter().map(|d| format!("{} {}", d.clause, d.message)).collect()
}

fn object(source: &str) -> Object {
    telchar_syntax::parse_object(source.as_bytes()).unwrap()
}

#[test]
fn diagnostics_of_actions() {
    for (action, expected) in [
        ("<</Type/Action>>", "12.6.2 OpenAction: an action shall have a type S"),
        ("<</Type/Link/S/Named/N/NextPage>>", "the Type of an action"),
        ("<</S/Fly>>", "unknown action type Fly"),
        ("<</S/GoTo>>", "12.6.4.2 OpenAction: a GoTo action shall have the entry D"),
        ("<</S/GoTo/D[0/Fit]>>", "shall be a reference"),
        ("<</S/GoToR/F(a.pdf)/D[-1/Fit]>>", "shall be a number"),
        ("<</S/GoToE/D(a)>>", "shall have F or T"),
        ("<</S/GoToE/D(a)/T<</R/X>>>>", "shall be P or C"),
        ("<</S/GoToE/D(a)/T<</R/C>>>>", "named by N or by P and A"),
        ("<</S/GoToE/D(a)/T<</R/P/N(x)>>>>", "named by N or by P and A"),
        ("<</S/Launch>>", "shall have the entry F"),
        ("<</S/URI/URI(\\344)>>", "ASCII"),
        ("<</S/Named/N(NextPage)>>", "N shall be a name"),
        ("<</S/SetOCGState/State[]>>", "State shall consist"),
        ("<</S/SetOCGState/State[/ON]>>", "State shall consist"),
        ("<</S/SetOCGState/State[1 0 R]>>", "State shall consist"),
        ("<</S/SetOCGState/State[/On 1 0 R]>>", "State shall consist"),
        ("<</S/Trans/Trans 1>>", "Table 219"),
        ("<</S/Trans/Trans<</S/Zoom>>>>", "unknown transition style"),
        ("<</S/Trans/Trans<</S/Push/Di 90>>>>", "direction Di"),
        ("<</S/JavaScript/JS 1>>", "text string or stream"),
        ("<</S/Sound/Sound 1 0 R>>", "deprecated"),
        ("<</S/Named/N/NextPage/Next[<</S/Named>>]>>", "shall have the entry N"),
        ("<</S/Named/N/NextPage/Next 7>>", "an action shall be a dictionary"),
        ("(start)", "7.7.2 OpenAction shall be an array or an action dictionary"),
    ] {
        let found = problems(&raw(|_, _, catalog, _| catalog.set("OpenAction", object(action))));
        assert!(found.len() == 1 && found[0].contains(expected), "{action}: {found:?}");
    }
    // Events.
    let found = problems(&raw(|_, _, catalog, page| {
        catalog.set("AA", object("<</WC<</S/Named/N/NextPage>>/XX<</S/JavaScript/JS()>>>>"));
        page.set("AA", object("<</O<</S/Named/N/NextPage>>>>"));
    }));
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].contains("document event WC: the action shall be an ECMAScript action"), "{found:?}");
    assert!(found[1].contains("document event XX: this event does not exist"), "{found:?}");
    // An action that follows itself.
    let cyclic = raw(|file, _, catalog, _| {
        let id = file.reserve();
        file.set(
            id,
            Dictionary::new().with("S", Object::name("Named")).with("N", Object::name("LastPage")).with("Next", id),
        )
        .unwrap();
        catalog.set("OpenAction", id);
    });
    assert!(problems(&cyclic)[0].contains("occurs twice"));
    assert_eq!(Document::open(&cyclic).unwrap().actions().unwrap().len(), 1);
    // A path to an embedded file that refers to itself.
    let endless = raw(|file, _, catalog, _| {
        let id = file.reserve();
        file.set(id, Dictionary::new().with("R", Object::name("P")).with("T", id)).unwrap();
        let action =
            Dictionary::new().with("S", Object::name("GoToE")).with("D", PdfString::literal("x")).with("T", id);
        catalog.set("OpenAction", action);
    });
    assert!(problems(&endless)[0].contains("does not end"));
}

#[test]
fn diagnostics_of_presentation() {
    for (key, value, expected) in [
        ("PageMode", "/UseNothing", "7.7.2 PageMode"),
        ("PageLayout", "(SinglePage)", "7.7.2 PageLayout"),
        ("ViewerPreferences", "1", "12.2"),
        ("ViewerPreferences", "<</HideToolbar/Yes>>", "HideToolbar"),
        ("ViewerPreferences", "<</NonFullScreenPageMode/FullScreen>>", "NonFullScreenPageMode"),
        ("ViewerPreferences", "<</PrintPageRange[1]>>", "PrintPageRange"),
        ("ViewerPreferences", "<</PrintPageRange[1 2]>>", "PrintPageRange"),
        ("ViewerPreferences", "<</Enforce[/PrintScaling]>>", "Enforce"),
        ("ViewerPreferences", "<</NumCopies 0>>", "NumCopies"),
        ("Threads", "1", "12.4.3"),
        ("Threads", "[<<>>]", "12.4.3"),
    ] {
        let found = problems(&raw(|_, _, catalog, _| catalog.set(key, object(value))));
        assert!(found.len() == 1 && found[0].contains(expected), "{key} {value}: {found:?}");
    }
    for (key, value, expected) in [
        ("TrimBox", "[200 0 300 100]", "14.11.2.1 TrimBox"),
        ("ArtBox", "[0 0 1]", "7.7.3.3"),
        ("UserUnit", "0", "UserUnit"),
        ("Dur", "-1", "Dur"),
        ("Trans", "[]", "Trans"),
        ("Trans", "<</D(1)>>", "D and SS"),
        ("Trans", "<</Dm/X>>", "Dm shall be"),
        ("Thumb", "1", "Thumb shall be a stream"),
        ("B", "[1 0 R]", "shall list the beads"),
        ("PresSteps", "<</NA<</S/Fly>>>>", "unknown action type"),
        ("PresSteps", "1", "12.4.4.2"),
    ] {
        let found = problems(&raw(|_, _, _, page| page.set(key, object(value))));
        assert!(found.len() == 1 && found[0].contains(expected), "{key} {value}: {found:?}");
    }
    // Steps that go round in a circle.
    let found = problems(&raw(|file, _, _, page| {
        let (a, b) = (file.reserve(), file.reserve());
        file.set(a, Dictionary::new().with("Next", b)).unwrap();
        file.set(b, Dictionary::new().with("Prev", a).with("Next", a)).unwrap();
        page.set("PresSteps", a);
    }));
    assert!(found.len() == 1 && found[0].contains("are no list"), "{found:?}");
    // Beads that are linked wrongly.
    for wrong in ["T", "N", "V", "P"] {
        let found = problems(&raw(|file, page_id, catalog, page| {
            let (thread, a, b) = (file.reserve(), file.reserve(), file.reserve());
            let rect = object("[0 0 9 9]");
            for (id, other) in [(a, b), (b, a)] {
                let mut d = Dictionary::new().with("R", rect.clone());
                for (key, value) in [("T", thread), ("N", other), ("V", other), ("P", page_id)] {
                    d.set(key, if key == wrong && id == b { id } else { value });
                }
                file.set(id, d).unwrap();
            }
            file.set(thread, Dictionary::new().with("F", a)).unwrap();
            catalog.set("Threads", Object::Array(vec![thread.into()]));
            page.set("B", Object::Array(vec![a.into(), b.into()]));
        }));
        assert!(found.len() == 1 && found[0].starts_with("12.4.3"), "{wrong}: {found:?}");
    }
}

/// Many annotations that share one long sequence of actions.
#[test]
fn shared_sequences_have_a_limit() {
    let bytes = raw(|file, _, _, page| {
        let mut next = None;
        for _ in 0..3000 {
            let mut action = Dictionary::new().with("S", Object::name("URI")).with("URI", PdfString::literal(*b"a"));
            if let Some(next) = next {
                action.set("Next", Object::Reference(next));
            }
            next = Some(file.add(action));
        }
        let link = Dictionary::new()
            .with("Subtype", Object::name("Link"))
            .with("Rect", object("[0 0 1 1]"))
            .with("A", Object::Reference(next.unwrap()));
        page.set("Annots", Object::Array(vec![link.into(); 200]));
    });
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.actions().unwrap_err().kind, telchar_syntax::ErrorKind::LimitExceeded);
    assert_eq!(problems(&bytes).iter().filter(|p| p.contains("too many actions")).count(), 1);
}

/// Catalogues can have more actions than any fixed limit.
#[test]
fn documents_with_many_actions() {
    let bytes = raw(|file, _, _, page| {
        let action = "<</S/Named/N/Print/Next[<</S/Named/N/Print>><</S/Named/N/Print>><</S/Named/N/Print>>]>>";
        let link = format!("<</Subtype/Link/Rect[0 0 1 1]/A{action}>>");
        let link = object(&link);
        page.set("Annots", Object::Array((0..51_000).map(|_| file.add(link.clone()).into()).collect()));
    });
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.actions().unwrap().len(), 204_000);
}
