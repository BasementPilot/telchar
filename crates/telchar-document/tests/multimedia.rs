//! Renditions, 3D artwork and rich media (ISO 32000-2 clause 13) and the
//! actions that control them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_document::*;
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, parse_object};

const RECT: Rect = Rect { llx: 50.0, lly: 50.0, urx: 250.0, ury: 170.0 };

fn poster(doc: &mut DocumentBuilder) -> ObjectId {
    let mut form = FormBuilder::new(RECT);
    form.content().rectangle(RECT).stroke();
    doc.add_form(form).unwrap()
}

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(300.0, 220.0))
}

/// A little file that has only the signature of U3D.
fn u3d() -> Vec<u8> {
    b"U3D\0\x18\0\0\0\0\0\0\0".to_vec()
}

fn sound(doc: &mut DocumentBuilder) -> FileId {
    doc.add_file(&AttachedFile::embedded("tone.wav", b"RIFF".to_vec()).with_media_type("audio/wav")).unwrap()
}

/// The message of a result that shall be an error.
fn message<T: std::fmt::Debug>(result: telchar_syntax::Result<T>) -> String {
    result.unwrap_err().to_string()
}

fn entry(doc: &Document<'_>, dict: &Dictionary, path: &[&str]) -> Object {
    let mut value = Object::Dictionary(dict.clone());
    for key in path {
        let Object::Dictionary(dict) = &value else { panic!("{key} of {value:?}") };
        value = match dict.get(key) {
            Some(Object::Reference(id)) => match doc.file().get(*id).unwrap() {
                Some(IndirectBody::Stream(stream)) => stream.dict.into(),
                _ => doc.file().resolve(&(*id).into()).unwrap(),
            },
            Some(other) => other.clone(),
            None => return Object::Null,
        };
    }
    value
}

fn text(object: &Object) -> String {
    String::from_utf8(telchar_syntax::to_vec(object).unwrap()).unwrap()
}

/// A page with an annotation that shows a model with two views.
fn model(doc: &mut DocumentBuilder, page: &mut PageBuilder) -> (ArtworkId, AnnotationId) {
    let camera = Matrix3D::look_at([0.0, -5.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
    let front = View3D::new("Front").with_camera(camera).with_projection(Projection3D::perspective(30.0));
    let artwork = Artwork3D::u3d(u3d()).with_view(front).with_view(View3D::new("Back"));
    let artwork = doc.add_artwork(&artwork).unwrap();
    let form = poster(doc);
    let annotation = Annotation::artwork(ArtworkAnnotation::new(RECT, form, artwork)).with_contents("A model");
    (artwork, page.add_annotation(doc, annotation).unwrap())
}

#[test]
fn renditions() {
    let mut doc = DocumentBuilder::new();
    let file = sound(&mut doc);
    let clip = MediaClip::file(file, "audio/wav").with_name("Tone").with_temporary_files(TemporaryFiles::Always);
    let play = PlayOptions { volume: Some(80), repeat: Some(2.0), ..PlayOptions::default() };
    let range = MediaRange { begin: Some(MediaOffset::Time(1.5)), end: Some(MediaOffset::Frame(90)) };
    let hidden = ScreenOptions { window: Some(MediaWindow::Hidden), ..ScreenOptions::default() };
    let loud = Rendition::media(clip.clone().section(MediaOptions::required(range)))
        .with_name("Größe")
        .with_play(MediaOptions::required(play))
        .with_screen(MediaOptions::preferred(hidden))
        .with_criteria(MediaCriteria { languages: vec!["de".into()], ..MediaCriteria::default() });
    let loud = doc.add_rendition(&loud).unwrap();
    let plain = doc.add_rendition(&Rendition::media(clip).with_name("Plain")).unwrap();
    let either = doc.add_rendition(&Rendition::first_of([loud, plain])).unwrap();
    // The document can still be finished after an error.
    assert!(doc.add_rendition(&Rendition::first_of([loud]).with_name("Plain")).is_err());

    let form = poster(&mut doc);
    let mut page = page();
    let screen = Annotation::screen(ScreenAnnotation::new(RECT, form).with_title("Player")).with_contents("A tone");
    let screen = page.add_annotation(&mut doc, screen).unwrap();
    doc.set_annotation_action(screen, Action::rendition(RenditionOperation::Play(either), screen)).unwrap();
    doc.on_annotation(screen, WidgetEvent::PageClose, Action::rendition(RenditionOperation::Stop, screen)).unwrap();
    // Also from elsewhere.
    page.add_link(Rect::new(0.0, 0.0, 20.0, 20.0), Action::rendition(RenditionOperation::Pause, screen).into());
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();

    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let found = read.multimedia(&read.pages().unwrap()[0]).unwrap();
    let [info] = &found[..] else { panic!("{found:?}") };
    assert_eq!((info.title.as_deref(), info.contents.as_deref()), (Some("Player"), Some("A tone")));
    let MultimediaKind::Screen(media) = &info.kind else { panic!("{info:?}") };
    let media: Vec<_> = media
        .iter()
        .map(|m| {
            (m.rendition.as_deref(), m.media_type.as_deref(), m.file.as_ref().unwrap().name.as_str(), m.is_section)
        })
        .collect();
    let expected =
        [(Some("Größe"), Some("audio/wav"), "tone.wav", true), (Some("Plain"), Some("audio/wav"), "tone.wav", false)];
    assert_eq!(media, expected);
    let names: Vec<_> = read.renditions().unwrap().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["Größe", "Plain"]);
    // The names are in UTF-16BE, also those of ASCII characters (Table 32).
    let tree = read.name_tree(NameTree::Renditions).unwrap();
    assert!(tree[1].0.starts_with(b"\xfe\xff\0P\0l"), "{tree:?}");

    let page = &read.pages().unwrap()[0];
    let annotation = read.annotations(page).unwrap()[0].dict.clone();
    let get = |path: &[&str]| text(&entry(&read, &annotation, path));
    assert_eq!(get(&["P"]), text(&entry(&read, &annotation, &["P"])));
    assert_eq!((get(&["A", "S"]), get(&["A", "OP"])), ("/Rendition".into(), "0".into()));
    assert_eq!(get(&["AA", "PC", "OP"]), "1");
    assert_eq!(get(&["A", "R", "S"]), "/SR");
    let actions = read.actions().unwrap();
    assert_eq!(actions.iter().filter(|a| a.kind == "Rendition").count(), 3);
}

#[test]
fn errors_of_renditions() {
    let mut doc = DocumentBuilder::new();
    let file = sound(&mut doc);
    let clip = || MediaClip::file(file, "audio/wav");
    let mut fails = |rendition: Rendition| message(doc.add_rendition(&rendition));

    assert!(fails(Rendition::media(MediaClip::file(file, "wav"))).contains("Table 285"));
    let range = |begin, end| clip().section(MediaRange { begin: Some(begin), end });
    assert!(fails(Rendition::media(range(MediaOffset::Time(-1.0), None))).contains("Table 300"));
    let nothing = Rendition { kind: RenditionKind::Media(Box::default()), ..Rendition::media(clip()) };
    assert!(fails(nothing).contains("needs players"));
    let play = PlayOptions { repeat: Some(-1.0), ..PlayOptions::default() };
    assert!(fails(Rendition::media(clip()).with_play(play)).contains("Table 291"));
    let screen = ScreenOptions { opacity: Some(1.5), ..ScreenOptions::default() };
    assert!(fails(Rendition::media(clip()).with_screen(screen)).contains("Table 294"));
    let criteria = MediaCriteria { languages: vec!["no language".into()], ..MediaCriteria::default() };
    assert!(!fails(Rendition::media(clip()).with_criteria(criteria)).is_empty());
    assert!(fails(Rendition::media(clip()).with_name("")).contains("empty or used twice"));
    // Sections of sections of sections.
    let deep = (0..100).fold(clip(), |clip, _| clip.section(MediaRange::default()));
    assert!(!fails(Rendition::media(deep)).is_empty());

    doc.add_rendition(&Rendition::media(clip()).with_name("A")).unwrap();
    assert!(message(doc.add_rendition(&Rendition::media(clip()).with_name("A"))).contains("used twice"));
    let mut other = DocumentBuilder::new();
    let foreign = sound(&mut other);
    let foreign = other.add_rendition(&Rendition::media(MediaClip::file(foreign, "audio/wav"))).unwrap();
    assert!(message(doc.add_rendition(&Rendition::first_of([foreign]))).contains("was not added"));

    let mut old = DocumentBuilder::with_version(Version { major: 1, minor: 4 });
    assert!(message(old.add_rendition(&Rendition::first_of([]))).contains("requires PDF 1.5"));
}

#[test]
fn errors_of_screen_annotations() {
    let mut doc = DocumentBuilder::new();
    let form = poster(&mut doc);
    let mut page = page();
    let screen = page.add_annotation(&mut doc, Annotation::screen(ScreenAnnotation::new(RECT, form))).unwrap();
    let note = page.add_annotation(&mut doc, Annotation::note(10.0, 200.0, NoteIcon::Note)).unwrap();
    let stop = |annotation| Action::rendition(RenditionOperation::Stop, annotation);
    assert!(message(doc.set_annotation_action(note, stop(screen))).contains("Table 190"));
    assert!(message(doc.on_annotation(screen, WidgetEvent::Focus, stop(screen))).contains("Fo and Bl"));
    doc.on_annotation(screen, WidgetEvent::Enter, stop(screen)).unwrap();
    assert!(message(doc.on_annotation(screen, WidgetEvent::Enter, stop(screen))).contains("two actions"));
    // The player is a note.
    doc.set_annotation_action(screen, stop(note)).unwrap();
    doc.add_page(page).unwrap();
    assert!(message(doc.finish()).contains("Table 218"));

    // A screen annotation without a form XObject.
    let mut doc = DocumentBuilder::new();
    let not_a_form = doc.add_object(Dictionary::new());
    let mut page = self::page();
    assert!(page.add_annotation(&mut doc, Annotation::screen(ScreenAnnotation::new(RECT, not_a_form))).is_err());
}

#[test]
fn artwork() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let size = Measurement3D::new(
        MeasurementKind::Linear { plane: [0.0, 0.0, 1.0], points: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]] },
        1.0,
        "m",
        [0.5, 0.2, 0.0],
        [0.0, 1.0, 0.0],
    );
    let size = doc.add_measurement(&size).unwrap();
    let rest = View3D {
        internal_name: Some("cut".into()),
        render_mode: Some(RenderMode {
            style: RenderStyle::Illustration,
            auxiliary: Some([1.0, 0.0, 0.0]),
            face: None,
            opacity: Some(0.5),
            crease: Some(45.0),
        }),
        measurements: vec![size],
        reset_nodes: true,
        ..View3D::new("Cut")
    };
    let rest = rest
        .with_lighting(Lighting::Cad)
        .with_background([0.9, 0.9, 1.0])
        .with_cross_section(CrossSection::new(Axis3D::Z, [0.0; 3]))
        .with_node(Node3D::new("Lid").with_visibility(false))
        .with_node(Node3D::new("Box").with_opacity(0.3));
    let script = doc.add_script_stream("// nothing");
    let artwork = Artwork3D {
        default_view: Some(1),
        script: Some(script),
        ..Artwork3D::u3d(u3d()).with_view(View3D::new("Whole")).with_view(rest)
    };
    let artwork = artwork.with_animation(Animation::new(AnimationStyle::Oscillating));
    let artwork = doc.add_artwork(&artwork).unwrap();
    let shared = doc.share_artwork(artwork).unwrap();
    let form = poster(&mut doc);
    let window = ActivePresentation { window: Some(PresentationWindow::default()), ..ActivePresentation::default() };
    let first = ArtworkAnnotation {
        view_box: Some(Rect::new(60.0, 60.0, 240.0, 160.0)),
        units: Some(Units3D::new(UnitScale::scaled("mm", 1000.0, 1.0))),
        ..ArtworkAnnotation::new(RECT, form, shared)
    };
    let first =
        first.with_view(0).with_activation(ArtworkActivation { presentation: window, ..ArtworkActivation::default() });
    let first = page.add_annotation(&mut doc, Annotation::artwork(first)).unwrap();
    let second = page.add_annotation(&mut doc, Annotation::artwork(ArtworkAnnotation::new(RECT, form, shared)));
    second.unwrap();
    let comment = Annotation::note(60.0, 60.0, NoteIcon::Comment).with_contents("Too thin");
    page.add_annotation(&mut doc, comment.with_commented_view(first, 1)).unwrap();
    let projection = Annotation::projection(Rect::new(60.0, 60.0, 60.0, 60.0)).with_contents("1 m");
    page.add_annotation(&mut doc, projection.with_measurement(size)).unwrap();
    for view in [ViewTarget::Index(1), ViewTarget::Name("cut".into()), ViewTarget::Next] {
        page.add_link(RECT, Action::GoToView { annotation: first, view }.into());
    }
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();

    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let page = &read.pages().unwrap()[0];
    let found = read.multimedia(page).unwrap();
    let kinds: Vec<_> = found
        .iter()
        .map(|m| match &m.kind {
            MultimediaKind::Artwork(a) => (a.format.as_str(), a.views.len(), a.first_view, a.stream),
            other => panic!("{other:?}"),
        })
        .collect();
    let stream = kinds[0].3;
    assert_eq!(kinds, [("U3D", 2, Some(0), stream), ("U3D", 2, Some(1), stream)]);
    let MultimediaKind::Artwork(info) = &found[0].kind else { panic!() };
    assert_eq!(read.artwork_data(info).unwrap(), u3d());
    assert_eq!(info.views[1].internal_name.as_deref(), Some("cut"));

    let comments = read.annotations(page).unwrap();
    // Relative to the centre of the annotation.
    assert_eq!(text(&entry(&read, &comments[0].dict, &["3DB"])), "[-90 -50 90 50]");
    // Comments on views are last, also if others are added later.
    assert_eq!(comments.len(), 7);
    let data = entry(&read, &comments[6].dict, &["ExData"]);
    let data = data.as_dictionary().unwrap();
    assert!(data.get_name("Subtype").is_some_and(|s| *s == "Markup3D"));
    assert_eq!(data.get_reference("3DV"), info.views[1].id);
    assert_eq!(data.get_bytes(b"MD5").unwrap(), &telchar_syntax::PdfString::hex(MD5_OF_U3D.to_vec()).into());
    // The measurement and its comment refer to each other.
    let measurement = entry(&read, &comments[2].dict, &["ExData", "M3DREF"]);
    assert_eq!(measurement.as_dictionary().unwrap().get_reference("S"), comments[2].id.map(|id| id.object()));
}

/// Computed with Python: `hashlib.md5(b"U3D\0\x18" + bytes(7))`.
const MD5_OF_U3D: [u8; 16] =
    [0x09, 0x10, 0xea, 0x60, 0xcb, 0x1e, 0xbd, 0xc0, 0xda, 0xa2, 0x31, 0x15, 0x54, 0x27, 0x15, 0x8d];

#[test]
fn errors_of_artwork() {
    let mut doc = DocumentBuilder::new();
    let mut fails = |artwork: Artwork3D| message(doc.add_artwork(&artwork));
    assert!(!fails(Artwork3D::u3d(b"PRC".to_vec())).is_empty());
    assert!(!fails(Artwork3D::prc(u3d())).is_empty());
    let u3d = || Artwork3D::u3d(u3d());
    assert!(!fails(Artwork3D { default_view: Some(0), ..u3d() }).is_empty());
    assert!(!fails(u3d().with_view(View3D::new("A")).with_view(View3D::new("A"))).is_empty());
    let view = |view: View3D| u3d().with_view(view);
    assert!(!fails(view(View3D::new("A").with_projection(Projection3D::perspective(180.5)))).is_empty());
    assert!(!fails(view(View3D::new("A").with_projection(Projection3D::orthographic(0.0)))).is_empty());
    assert!(!fails(view(View3D::new("A").with_background([0.0, 0.0, 2.0]))).is_empty());
    let nodes = View3D::new("A").with_node(Node3D::new("N")).with_node(Node3D::new("N"));
    assert!(!fails(view(nodes)).is_empty());
    assert!(!fails(view(View3D::new("A").with_camera(Matrix3D([f64::NAN; 12])))).is_empty());
    let data = InstanceData { instance: InstanceIndex { configuration: 0, instance: 0 }, data: String::new() };
    assert!(!fails(view(View3D { parameters: vec![data], ..View3D::new("A") })).is_empty());

    let mut old = DocumentBuilder::with_version(Version::PDF_1_7);
    assert!(message(old.add_artwork(&Artwork3D::prc(b"PRC".to_vec()))).contains("2.0"));
    old.add_artwork(&u3d()).unwrap();

    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let (artwork, annotation) = model(&mut doc, &mut page);
    let form = poster(&mut doc);
    let new = || ArtworkAnnotation::new(RECT, form, artwork);
    let mut fails = |annotation: Annotation| message(page.add_annotation(&mut doc, annotation));
    assert!(!fails(Annotation::artwork(new().with_view(2))).is_empty());
    let outside = Some(Rect::new(49.0, 60.0, 100.0, 100.0));
    assert!(!fails(Annotation::artwork(ArtworkAnnotation { view_box: outside, ..new() })).is_empty());
    let note = || Annotation::note(60.0, 60.0, NoteIcon::Comment);
    assert!(!fails(note().with_commented_view(annotation, 2)).is_empty());
    assert!(fails(Annotation::artwork(new()).with_commented_view(annotation, 0)).contains("only markup"));
    let both = Annotation { geographic: true, ..note().with_commented_view(annotation, 0) };
    assert!(fails(both).contains("Table 173"));
    let measurement = Measurement3D::note("N", [0.0; 3], [1.0; 3]);
    let measurement = doc.add_measurement(&measurement).unwrap();
    assert!(message(page.add_annotation(&mut doc, note().with_measurement(measurement))).contains("projection"));

    // A view that does not exist.
    page.add_link(RECT, Action::GoToView { annotation, view: ViewTarget::Name("Side".into()) }.into());
    doc.add_page(page).unwrap();
    assert!(message(doc.finish()).contains("Table 220"));
}

fn rich(doc: &mut DocumentBuilder) -> (RichMedia, FileId) {
    let video = AttachedFile::embedded("flight.mp4", b"video".to_vec()).with_media_type("video/mp4");
    let video = doc.add_file(&video).unwrap();
    let model = doc.add_file(&AttachedFile::embedded("plane.u3d", u3d()).with_media_type("model/u3d")).unwrap();
    let script = AttachedFile::embedded("start.js", b"// x".to_vec()).with_media_type("text/javascript");
    let script = doc.add_file(&script).unwrap();
    let data = InstanceData { instance: InstanceIndex { configuration: 1, instance: 0 }, data: "gear=up".into() };
    let view = View3D { parameters: vec![data], ..View3D::new("Nose") };
    let media =
        RichMedia::new(RichMediaConfiguration::new(RichMediaKind::Video).with_name("Film").with_instance(video))
            .with_configuration(
                RichMediaConfiguration::new(RichMediaKind::Artwork).with_name("Model").with_instance(model),
            )
            .with_asset(script)
            .with_view(view);
    (media, script)
}

#[test]
fn rich_media() {
    let mut doc = DocumentBuilder::new();
    let (media, script) = rich(&mut doc);
    let media = doc.add_rich_media(&media).unwrap();
    let form = poster(&mut doc);
    let settings = RichMediaSettings {
        activate: ActivateWhen::PageVisible,
        deactivate: Some(DeactivateWhen::PageClose),
        animation: Some(Animation::new(AnimationStyle::Linear)),
        view: Some(0),
        configuration: Some(1),
        scripts: vec![script],
        presentation: Some(ActivePresentation { toolbar: Some(false), ..ActivePresentation::default() }),
        pass_context_click: true,
    };
    let mut page = page();
    let annotation = RichMediaAnnotation::new(RECT, form, media).with_settings(settings);
    let annotation = page.add_annotation(&mut doc, Annotation::rich_media(annotation)).unwrap();
    let again = Annotation::rich_media(RichMediaAnnotation::new(RECT, form, media));
    page.add_annotation(&mut doc, again).unwrap();
    let command = RichMediaCommand {
        instance: Some(InstanceIndex { configuration: 1, instance: 0 }),
        ..RichMediaCommand::new(annotation, "turn")
    };
    let command = command.with_argument(CommandArgument::Number(0.5)).with_argument(CommandArgument::Text("x".into()));
    page.add_link(RECT, Action::RichMediaCommand(command).into());
    page.add_link(RECT, Action::GoToView { annotation, view: ViewTarget::Name("Nose".into()) }.into());
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();

    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let page = &read.pages().unwrap()[0];
    let found = read.multimedia(page).unwrap();
    assert_eq!(found.len(), 2);
    let MultimediaKind::RichMedia { assets, configurations, views } = &found[0].kind else { panic!() };
    let names: Vec<_> = assets.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["flight.mp4", "plane.u3d", "start.js"]);
    assert_eq!(read.file_data(&assets[0].1).unwrap().unwrap(), b"video");
    let scenes: Vec<_> =
        configurations.iter().map(|c| (c.name.as_deref(), c.kind.as_str(), c.instances.clone())).collect();
    let instance = |kind: &str, name: &str| vec![(kind.to_owned(), name.to_owned())];
    let expected =
        [(Some("Film"), "Video", instance("Video", "flight.mp4")), (Some("Model"), "3D", instance("3D", "plane.u3d"))];
    assert_eq!(scenes, expected);
    assert_eq!(views[0].name, "Nose");

    let annotation = &read.annotations(page).unwrap()[0].dict;
    let get = |path: &[&str]| text(&entry(&read, annotation, path));
    let activation = ["RichMediaSettings", "Activation"];
    assert_eq!(get(&[&activation[..], &["Condition"]].concat()), "/PV");
    assert_eq!(get(&[&activation[..], &["Configuration", "Subtype"]].concat()), "/3D");
    assert_eq!(get(&[&activation[..], &["Presentation", "PassContextClick"]].concat()), "true");
    assert_eq!(get(&["RichMediaSettings", "Deactivation", "Condition"]), "/PC");
    let action = read.actions().unwrap().into_iter().find(|a| a.kind == "RichMediaExecute").unwrap();
    let arguments = entry(&read, &action.dict, &["CMD", "A"]);
    assert_eq!(arguments, vec![Object::Real(0.5), telchar_syntax::encode_text_string("x").into()].into());
}

#[test]
fn errors_of_rich_media() {
    let mut doc = DocumentBuilder::new();
    let (media, script) = rich(&mut doc);
    let fails = |doc: &mut DocumentBuilder, media: &RichMedia| message(doc.add_rich_media(media));
    let empty = RichMedia::new(RichMediaConfiguration::new(RichMediaKind::Sound));
    assert!(fails(&mut doc, &empty).contains("Table 342"));
    let mut twice = media.clone();
    twice.configurations[1].name = Some("Film".into());
    assert!(fails(&mut doc, &twice).contains("unique"));
    let bad = doc.add_file(&AttachedFile::embedded("a film.mp4", vec![1])).unwrap();
    assert!(fails(&mut doc, &media.clone().with_asset(bad)).contains("13.7.2.3.2"));
    let same = doc.add_file(&AttachedFile::embedded("flight.mp4", vec![1])).unwrap();
    assert!(fails(&mut doc, &media.clone().with_asset(same)).contains("two assets"));
    let data = InstanceData { instance: InstanceIndex { configuration: 5, instance: 0 }, data: String::new() };
    let view = View3D { parameters: vec![data], ..View3D::new("X") };
    assert!(!fails(&mut doc, &media.clone().with_view(view)).is_empty());
    assert!(fails(&mut doc, &media.clone().with_view(View3D::new("Nose"))).contains("two 3D views"));

    let good = doc.add_rich_media(&media).unwrap();
    let form = poster(&mut doc);
    let mut page = page();
    let mut with = |settings: RichMediaSettings| {
        let annotation = RichMediaAnnotation::new(RECT, form, good).with_settings(settings);
        page.add_annotation(&mut doc, Annotation::rich_media(annotation))
    };
    let default = RichMediaSettings::default;
    assert!(message(with(RichMediaSettings { view: Some(1), ..default() })).contains("Table 335"));
    assert!(message(with(RichMediaSettings { configuration: Some(2), ..default() })).contains("Table 335"));
    let annotation = with(RichMediaSettings { scripts: vec![script], ..default() }).unwrap();
    let command = RichMediaCommand::new(annotation, "").with_argument(CommandArgument::Boolean(true));
    page.add_link(RECT, Action::RichMediaCommand(command).into());
    doc.add_page(page).unwrap();
    assert!(message(doc.finish()).contains("Table 223"));

    let mut old = DocumentBuilder::with_version(Version::PDF_1_7);
    assert!(message(old.add_rich_media(&RichMedia::default())).contains("2.0"));
}

#[test]
fn existing_documents() {
    let mut doc = DocumentBuilder::new();
    let mut first = page();
    model(&mut doc, &mut first);
    doc.add_page(first).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();

    let read = Document::open(&bytes).unwrap();
    let mut annotator = read.annotate().unwrap();
    let existing = read.multimedia(&read.pages().unwrap()[0]).unwrap()[0].annotation.unwrap();
    let comment = |view| {
        let note = Annotation::note(60.0, 60.0, NoteIcon::Comment).with_contents("Too thick");
        note.with_commented_view(existing, view)
    };
    assert!(message(annotator.add(0, comment(2))).contains("no view 2"));
    assert!(message(annotator.add(1, comment(1))).contains("same page"));
    annotator.add(0, comment(1)).unwrap();
    annotator.add(0, Annotation::note(90.0, 60.0, NoteIcon::Note).with_contents("Other")).unwrap();
    // A screen annotation with an action.
    let file = sound(annotator.builder());
    let rendition = Rendition::media(MediaClip::file(file, "audio/wav"));
    let rendition = annotator.builder().add_rendition(&rendition).unwrap();
    let form = poster(annotator.builder());
    let screen = annotator.add(1, Annotation::screen(ScreenAnnotation::new(RECT, form))).unwrap();
    let play = Action::rendition(RenditionOperation::Play(rendition), screen);
    annotator.builder().set_annotation_action(screen, play).unwrap();
    let bytes = annotator.finish().unwrap();

    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let pages = read.pages().unwrap();
    let MultimediaKind::Screen(media) = &read.multimedia(&pages[1]).unwrap()[0].kind else { panic!() };
    assert_eq!(media[0].file.as_ref().unwrap().name, "tone.wav");
    // Comments on views come after all others, which Acrobat Reader needs.
    let mut annotator = read.annotate().unwrap();
    annotator.add(0, Annotation::note(120.0, 60.0, NoteIcon::Note).with_contents("Later")).unwrap();
    let later = annotator.finish().unwrap();
    let later = Document::open(&later).unwrap();
    let list = later.annotations(&later.pages().unwrap()[0]).unwrap();
    let texts: Vec<_> = list.iter().filter_map(|a| a.contents.as_deref()).collect();
    assert_eq!(texts, ["A model", "Other", "Later", "Too thick"]);
    let note = &read.annotations(&pages[0]).unwrap()[2].dict;
    let data = entry(&read, note, &["ExData"]);
    let MultimediaKind::Artwork(artwork) = &read.multimedia(&pages[0]).unwrap()[0].kind else { panic!() };
    assert_eq!(data.as_dictionary().unwrap().get_reference("3DV"), artwork.views[1].id);
}

/// Checks a file with one page that has these annotations. The first object
/// after the annotations has the number 10.
fn problems(annotations: &str, objects: &[(u32, &str)]) -> Vec<String> {
    let parse = |source: &str| parse_object(source.as_bytes()).unwrap();
    let mut writer = FileWriter::new(Version::PDF_2_0);
    let all = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << >> /Annots [{annotations}] >>"),
        ),
    ];
    let all = all.into_iter().chain(objects.iter().map(|(n, s)| (*n, (*s).to_owned())));
    let all: std::collections::BTreeMap<u32, String> = all.collect();
    let last = *all.keys().max().unwrap();
    for number in 1..=last.max(60) {
        let id = writer.reserve();
        assert_eq!(id.number, number);
        let body: IndirectBody = match all.get(&number) {
            // A stream with these data.
            Some(source) if source.contains(" stream ") => {
                let (dict, data) = source.split_once(" stream ").unwrap();
                let Object::Dictionary(dict) = parse(dict) else { panic!("{source}") };
                telchar_syntax::Stream::new(dict, data.as_bytes().to_vec()).into()
            }
            Some(source) => parse(source).into(),
            None => Object::Null.into(),
        };
        writer.set(id, body).unwrap();
    }
    let root = ObjectId::new(1, 0).unwrap();
    let bytes = writer.write(&TrailerInfo { root, info: None }).unwrap();
    let document = Document::open(&bytes).unwrap();
    // Reading never fails for these, however wrong they are.
    let _ = document.multimedia(&document.pages().unwrap()[0]);
    document.check().into_iter().map(|d| format!("{} {}", d.clause, d.message)).collect()
}

const FORM: &str = "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] >> stream  ";
const MODEL: &str = "<< /Type /Annot /Subtype /3D /Rect [0 0 100 100] /P 3 0 R /AP << /N 11 0 R >> /3DD 12 0 R";

/// The problems of a model with these entries of the annotation, the stream
/// and the only view.
fn model_problems(annotation: &str, stream: &str, view: &str) -> Vec<String> {
    let annotation = format!("{MODEL} {annotation} >>");
    let stream = format!("<< /Type /3D /Subtype /U3D /VA [13 0 R] {stream} >> stream U3D\0");
    let view = format!("<< /Type /3DView /XN (V) {view} >>");
    problems("10 0 R", &[(10, &annotation), (11, FORM), (12, &stream), (13, &view)])
}

#[track_caller]
fn expect(problems: &[String], clause: &str, part: &str) {
    let found = problems.iter().any(|p| p.starts_with(&format!("{clause} ")) && p.contains(part));
    assert!(found && problems.len() <= 2, "{clause} {part}: {problems:#?}");
}

#[test]
fn diagnostics_of_artwork() {
    assert_eq!(model_problems("", "", ""), Vec::<String>::new());
    let cases = [
        ("/3DA << /A /XX >>", "", "", "13.6.2", "Table 310"),
        ("/3DA << /Window << >> >>", "", "", "13.6.2", "Style Windowed"),
        (
            "/3DA << /Style /Windowed /Window << /Width << /Min 600 >> >> >>",
            "",
            "",
            "13.7.2.2.6",
            "greater than Max (Width)",
        ),
        ("/3DI 1", "", "", "13.6.2", "a boolean"),
        ("/3DB [-60 0 10 10]", "", "", "13.6.2", "3DB inside"),
        ("/3DV 1", "", "", "13.6.2", "3DV"),
        ("/3DV (W)", "", "", "13.6.2", "3DV"),
        ("/3DU << /TSm 2 >>", "", "", "13.6.7.2", "label TU"),
        (
            "/GEO << /Subtype /GEO /GCS << /Type /GEOGCS /EPSG 4326 >> /GPTS [0 0] >>",
            "",
            "",
            "12.10.2",
            "three numbers",
        ),
        ("", "/DV 7", "", "13.6.3", "default view"),
        ("", "/OnInstantiate (x)", "", "13.6.3", "OnInstantiate"),
        ("", "/ColorSpace /DeviceCMYK", "", "13.6.3", "ColorSpace"),
        ("", "/AN << /Subtype /Fast >>", "", "13.6.3.2", "Oscillating"),
        ("", "/AN << /TM 0 >>", "", "13.6.3.2", "positive"),
        ("", "", "/MS /M", "13.6.4", "C2W"),
        ("", "", "/MS /U3D", "13.6.4", "U3DPath"),
        ("", "", "/CO -1", "13.6.4", "at least 0"),
        ("", "", "/O 11 0 R", "13.6.4", "MS and P"),
        ("", "", "/P << /Subtype /P >>", "13.6.4.2", "FOV"),
        ("", "", "/P << /Subtype /P /FOV 200 >>", "13.6.4.2", "from 0 to 180"),
        ("", "", "/P << /Subtype /P /FOV 20 /CS /XNF /N 0 >>", "13.6.4.2", "positive N"),
        ("", "", "/P << /Subtype /P /FOV 20 >>", "13.6.4.2", "positive N"),
        ("", "", "/P << /Subtype /P /FOV 20 /N 1 /PS /X >>", "13.6.4.2", "PS"),
        ("", "", "/BG << /C [1 1] >>", "13.6.4.3", "three numbers"),
        ("", "", "/RM << /Subtype /Fancy >>", "13.6.4.4", "Solid"),
        ("", "", "/RM << /Subtype /Solid /FC /Red >>", "13.6.4.4", "BG"),
        ("", "", "/RM << /Subtype /Solid /AC [/DeviceGray 1] >>", "13.6.4.4", "DeviceRGB"),
        ("", "", "/LS << /Subtype /Moon >>", "13.6.4.5", "Headlamp"),
        ("", "", "/SA [<< /O [0 0 0] >>]", "13.6.4.6", "one null"),
        ("", "", "/SA [<< /O [null 0 0] /PO 2 >>]", "13.6.4.6", "from 0 to 1"),
        ("", "", "/NA [<< /N (A) >> << /N (A) >>]", "13.6.4.7", "unique"),
        ("", "", "/NA [<< /O 1 >>]", "13.6.4.7", "entry N"),
        ("", "", "/NA [<< /N (A) /M [1] >>]", "13.6.4.7", "12 numbers"),
        ("", "", "/NA 5", "13.6.4", "an array"),
        ("", "", "/MA [<< /Subtype /3DC /A1 [0 0 0] >>]", "13.6.7.3", "entry TP"),
        ("", "", "/MA [<< /Subtype /3DC /A1 [0 0 0] /TP [0 0 0] /TB [1] >>]", "13.6.7.3.6", "two integers"),
        ("", "", "/MA [<< /Subtype /3DC /A1 [0 0 0] /TP [0 0 0] /S 11 0 R >>]", "13.6.7.3", "projection"),
    ];
    for (annotation, stream, view, clause, part) in cases {
        expect(&model_problems(annotation, stream, view), clause, part);
    }
    let annotation = format!("{MODEL} >>");
    let with = |stream: &str| problems("10 0 R", &[(10, &annotation), (11, FORM), (12, stream)]);
    expect(&with("<< /Type /3D /Subtype /PRC >> stream U3D\0"), "13.6.3", "not in the format PRC");
    expect(&with("<< /Type /3D /Subtype /STL >> stream solid"), "13.6.3", "U3D or PRC");
    expect(&with("<< /Type /3DRef /3DD 13 0 R >>"), "13.6.2", "3D stream");
    expect(&with("<< /Type /Ref /3DD 14 0 R >>"), "13.6.3.3", "3DRef");
    // A model without an appearance.
    let bare = annotation.replace("/AP << /N 11 0 R >>", "");
    let found = problems("10 0 R", &[(10, &bare), (12, "<< /Type /3D /Subtype /U3D >> stream U3D\0")]);
    assert_eq!(found.len(), 1, "{found:?}");
}

/// The problems of a link that plays this rendition.
fn rendition_problems(rendition: &str, more: &[(u32, &str)]) -> Vec<String> {
    let screen = "<< /Type /Annot /Subtype /Screen /Rect [0 0 9 9] /P 3 0 R /AP << /N 11 0 R >> \
                  /A << /S /Rendition /OP 0 /AN 10 0 R /R 12 0 R >> >>";
    let mut objects = vec![(10, screen), (11, FORM), (12, rendition)];
    objects.extend(more);
    problems("10 0 R", &objects)
}

#[test]
fn diagnostics_of_renditions() {
    let clip = |entries: &str| format!("<< /S /MR /C << /S /MCD {entries} >> >>");
    let form = |entries: &str| clip(&format!("/D 11 0 R {entries}"));
    assert_eq!(rendition_problems(&form(""), &[]), Vec::<String>::new());
    let file = "/D << /Type /Filespec /F (x.wav) /UF (x.wav) >>";
    assert_eq!(rendition_problems(&clip(&format!("{file} /CT (audio/wav)")), &[]), Vec::<String>::new());

    let cases = [
        ("[1]".into(), "13.2.3", "dictionary"),
        ("null".into(), "12.6.4.14", "rendition R"),
        ("<< /S /XX >>".into(), "13.2.3", "MR, SR"),
        ("<< /S /SR >>".into(), "13.2.3.3", "array R"),
        ("<< /S /MR >>".into(), "13.2.3.2", "clip C or players"),
        (clip(""), "13.2.4", "entry D"),
        (clip(file), "13.2.4.2", "CT or players"),
        (clip("/D (x.wav) /CT (audio/wav)"), "13.2.4.2", "full file specification"),
        (clip(&format!("{file} /CT (audio)")), "13.2.4.2", "RFC 2045"),
        (form("/CT (audio/wav)"), "13.2.4.2", "shall not have a media type"),
        (form("/P << /TF (MAYBE) >>"), "13.2.4.2", "TEMPNEVER"),
        (form("/MH << /BU (folder/) >>"), "13.2.4.2", "absolute URL"),
        (form("/Alt [(en)]"), "13.2.4", "multi-language"),
        (form("/PL << /MU [<< /PID << /U (x) >> >>] >>"), "13.2.7.4", "vnd.adobe.swname"),
        (form("/PL << /MU [<< >>] >>"), "13.2.7.3", "entry PID"),
        (
            form("/PL << /MU [<< /PID << /U (vnd.adobe.swname:A) /L [2 0] /H [1 9] >> >>] >>"),
            "13.2.7.4",
            "higher than H",
        ),
        (form("").replace("/C ", "/MH << /C << /P [/1.7 /1.5] >> >> /C "), "13.2.3.1", "lower one first"),
        (form("").replace("/C ", "/MH << /C << /L [(x y)] >> >> /C "), "13.2.3.1", "language"),
        (form("").replace("/C ", "/BE << /C << /R -1 >> >> /C "), "13.2.3.1", "at least 0"),
        (form("").replace("/C ", "/MH << /C << /Z << /V [1] >> >> >> /C "), "13.2.3.1", "width and a height"),
        (form("").replace("/C ", "/P << /BE << /F 6 >> >> /C "), "13.2.5", "from 0 to 5"),
        (form("").replace("/C ", "/P << /MH << /D << /S /T >> >> >> /C "), "13.2.5", "entry T"),
        (form("").replace("/C ", "/SP << /MH << /W 0 >> >> /C "), "13.2.6.1", "entry F"),
        (form("").replace("/C ", "/SP << /MH << /O 2 >> >> /C "), "13.2.6.1", "from 0 to 1"),
        ("<< /S /MR /C << /S /MCS /D 13 0 R /MH << /B << /S /F >> >> >> >>".into(), "13.2.6.2", "that entry"),
    ];
    let end = "<< /S /MCD /D 11 0 R >>";
    for (rendition, clause, part) in cases {
        expect(&rendition_problems(&rendition, &[(13, end)]), clause, part);
    }
    // Clips and selectors that contain themselves.
    let endless = "<< /S /MCS /D 13 0 R >>";
    expect(&rendition_problems("<< /S /MR /C 13 0 R >>", &[(13, endless)]), "13.2.4.3", "shall end");
    assert_eq!(rendition_problems("<< /S /SR /R [12 0 R 12 0 R] >>", &[]), Vec::<String>::new());
}

#[test]
fn diagnostics_of_actions_and_comments() {
    let with = |subtype: &str, entries: &str| {
        let annotation =
            format!("<< /Type /Annot /Subtype /{subtype} /Rect [0 0 9 9] /P 3 0 R /AP << /N 11 0 R >> {entries} >>");
        let model = format!("{MODEL} /NM (model) >>");
        let objects = [
            (10, annotation.as_str()),
            (11, FORM),
            (12, "<< /Type /3D /Subtype /U3D /VA [13 0 R] >> stream U3D\0"),
            (13, "<< /XN (V) >>"),
            (14, &model),
        ];
        problems("10 0 R 14 0 R", &objects)
    };
    let action = |action: &str| with("Screen", &format!("/A << {action} >>"));
    assert_eq!(action("/S /GoTo3DView /TA 14 0 R /V /N"), Vec::<String>::new());
    assert_eq!(action("/S /Rendition /JS (x)"), Vec::<String>::new());
    expect(&action("/S /GoTo3DView /TA 10 0 R /V 0"), "12.6.4.16", "TA");
    expect(&action("/S /GoTo3DView /TA 14 0 R /V 1"), "12.6.4.16", "V of");
    expect(&action("/S /Rendition"), "12.6.4.14", "OP or a script");
    expect(&action("/S /Rendition /OP 1"), "12.6.4.14", "screen annotation");
    expect(&action("/S /Rendition /OP 1 /AN 14 0 R"), "12.6.4.14", "screen annotation");
    expect(&action("/S /Rendition /OP 0 /AN 10 0 R"), "12.6.4.14", "rendition R");
    expect(&action("/S /Rendition /OP 5 /AN 10 0 R"), "12.6.4.14", "from 0 to 4");
    expect(&action("/S /RichMediaExecute /TA 14 0 R /CMD << /C (x) >>"), "12.6.4.18", "rich media annotation");

    let comment = |data: &str| with("Text", &format!("/ExData << /Type /ExData {data} >>"));
    assert_eq!(comment("/Subtype /Markup3D /3DA (model) /3DV 13 0 R"), Vec::<String>::new());
    expect(&comment("/Subtype /Markup3D /3DA (other) /3DV 13 0 R"), "13.6.6", "3DA");
    expect(&comment("/Subtype /Markup3D /3DA 14 0 R"), "13.6.6", "entry 3DV");
    expect(&comment("/Subtype /Markup3D /3DA 14 0 R /3DV 13 0 R /MD5 (x)"), "13.6.6", "16 bytes");
    expect(&comment("/Subtype /3DM"), "13.6.7.4", "M3DREF");
}

#[test]
fn diagnostics_of_rich_media() {
    let with = |settings: &str, content: &str, configuration: &str| {
        let annotation = format!(
            "<< /Type /Annot /Subtype /RichMedia /Rect [0 0 9 9] /P 3 0 R /AP << /N 11 0 R >> \
             /RichMediaContent 12 0 R {settings} >>"
        );
        let content = format!(
            "<< /Type /RichMediaContent /Assets << /Names [(a.mp4) 15 0 R] >> /Configurations [13 0 R] {content} >>"
        );
        let configuration = format!("<< /Type /RichMediaConfiguration /Subtype /Video {configuration} >>");
        let objects = [
            (10, annotation.as_str()),
            (11, FORM),
            (12, &content),
            (13, &configuration),
            (14, "<< /Type /RichMediaInstance /Subtype /Video /Asset 15 0 R >>"),
            (15, "<< /Type /Filespec /F (a.mp4) /UF (a.mp4) /EF << /F 16 0 R >> >>"),
            (16, "<< /Type /EmbeddedFile >> stream x"),
            (17, "<< /XN (V) /Params [<< /Instance 16 0 R /Data (x) >>] >>"),
            (18, "<< /Type /Filespec /F (b.mp4) /UF (b.mp4) >>"),
        ];
        problems("10 0 R", &objects)
    };
    let good = "/Instances [14 0 R]";
    assert_eq!(with("", "", good), Vec::<String>::new());
    let settings = |entries: &str| with(&format!("/RichMediaSettings << {entries} >>"), "", good);
    assert_eq!(settings("/Activation << /Configuration 13 0 R /Scripts [15 0 R] >>"), Vec::<String>::new());
    expect(&settings("/Activation << /Condition /XD >>"), "13.7.2.2.2", "XA, PO, PV");
    expect(&settings("/Activation << /View 13 0 R >>"), "13.7.2.2.2", "from Views");
    expect(&settings("/Activation << /Scripts [18 0 R] >>"), "13.7.2.2.2", "assets as Scripts");
    expect(&settings("/Activation << /Animation << /Speed 0 >> >>"), "13.7.2.2.4", "positive");
    expect(&settings("/Deactivation << /Condition /XA >>"), "13.7.2.2.3", "XD, PC, PI");
    let place = "/Presentation << /Style /Windowed /Window << /Position << /HAlign /Left >> >> >>";
    expect(&settings(&format!("/Activation << {place} >>")), "13.7.2.2.7", "Near, Center, Far");
    // Instances are optional (Table 342).
    assert_eq!(with("", "", ""), Vec::<String>::new());
    assert_eq!(with("", "", "/Instances []"), Vec::<String>::new());
    expect(&with("", "", "/Instances [<< /Asset 15 0 R >>]"), "13.7.2.3.3", "references in Instances");
    expect(&with("", "/Views [17 0 R]", good), "13.7.2.3.6", "from Instances");
    let assets = |names: &str| {
        let found = with("", "", good);
        assert!(found.is_empty());
        let content = format!("<< /Type /RichMediaContent /Assets << /Names [{names}] >> >>");
        let annotation = "<< /Type /Annot /Subtype /RichMedia /Rect [0 0 9 9] /P 3 0 R /AP << /N 11 0 R >> \
                          /RichMediaContent 12 0 R >>";
        let file = |name: &str| format!("<< /Type /Filespec /F ({name}) /UF ({name}) /EF << /F 16 0 R >> >>");
        let (colon, outside) = (file("a:b"), "<< /Type /Filespec /F (b.mp4) /UF (b.mp4) >>");
        let objects = [
            (10, annotation),
            (11, FORM),
            (12, &content),
            (15, &colon),
            (16, "<< /Type /EmbeddedFile >> stream x"),
            (18, outside),
        ];
        problems("10 0 R", &objects)
    };
    expect(&assets("(a:b) 15 0 R"), "13.7.2.3.2", "characters");
    expect(&assets("(b.mp4) 18 0 R"), "13.7.2.3.1", "embedded file");
    expect(&assets("(ab) 15 0 R"), "13.7.2.3.2", "that name in F and UF");
}

#[test]
fn options_of_renditions() {
    let mut doc = DocumentBuilder::new();
    let file = sound(&mut doc);
    let program = SoftwareIdentifier::new("Player 1").since([2, 1]).up_to([3]);
    let players =
        MediaPlayers { required: vec![program.clone()], forbidden: vec![program.clone()], ..Default::default() };
    let window = FloatingWindow::new(320, 200).with_title(MultiLanguageText::new("Film").with("de", "Film"));
    let screen = ScreenOptions {
        window: Some(MediaWindow::Floating(window)),
        background: Some([0.0, 0.5, 1.0]),
        opacity: Some(0.5),
        monitor: Some(Monitor::Largest),
    };
    let criteria = MediaCriteria {
        captions: Some(true),
        bandwidth: Some(56_000),
        color_depth: Some((16, Monitor::Deepest)),
        screen_size: Some((800, 600, Monitor::Primary)),
        viewers: vec![program],
        versions: Some((Version { major: 1, minor: 5 }, Some(Version::PDF_2_0))),
        languages: vec!["en-US".into()],
        ..MediaCriteria::default()
    };
    let play = PlayOptions {
        controls: Some(true),
        fit: Some(MediaFit::Slice),
        duration: Some(MediaDuration::Seconds(2.5)),
        ..PlayOptions::default()
    };
    let media = MediaRendition {
        clip: Some(MediaClip::file(file, "audio/wav")),
        players: Some(players),
        play: MediaOptions::required(play),
        screen: MediaOptions::required(screen),
    };
    let rendition = Rendition {
        name: Some("All".into()),
        criteria: MediaOptions { required: criteria.clone(), preferred: criteria },
        kind: RenditionKind::Media(Box::new(media)),
    };
    doc.add_rendition(&rendition).unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let value = read.name_tree(NameTree::Renditions).unwrap().remove(0).1;
    let dict = read.file().resolve(&value).unwrap();
    let get = |path: &[&str]| text(&entry(&read, dict.as_dictionary().unwrap(), path));
    assert_eq!(get(&["SP", "MH", "F", "D"]), "[320 200]");
    assert_eq!(get(&["P", "MH", "D", "T", "V"]), "2.5");
    assert_eq!((get(&["MH", "C", "Z", "V"]), get(&["BE", "C", "R"])), ("[800 600]".into(), "56000".into()));
}

#[test]
fn geographic_position_of_artwork() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let (artwork, _) = model(&mut doc, &mut page);
    let form = poster(&mut doc);
    let at = |points: &[[f64; 3]]| {
        points.iter().fold(GeoMeasure3D::new(CoordinateSystem::geographic(4326)), |position, p| {
            position.with_point(*p, [48.1 + p[1] * 1e-5, 11.5 + p[0] * 1e-5, 500.0 + p[2]])
        })
    };
    let annotation = |position| {
        let annotation = ArtworkAnnotation::new(RECT, form, artwork);
        Annotation::artwork(ArtworkAnnotation { position: Some(position), ..annotation })
    };
    let corners = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let flat = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]];
    for points in [&corners[..3], &flat, &[]] {
        assert!(!message(page.add_annotation(&mut doc, annotation(at(points)))).is_empty());
    }
    let away = at(&corners).with_point([0.0; 3], [91.0, 0.0, 0.0]);
    assert!(!message(page.add_annotation(&mut doc, annotation(away))).is_empty());
    page.add_annotation(&mut doc, annotation(at(&corners))).unwrap();
    doc.add_page(page).unwrap();
    assert_eq!(Document::open(&doc.finish().unwrap()).unwrap().check(), []);
}

#[test]
fn linearized() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let (_, annotation) = model(&mut doc, &mut page);
    let note = Annotation::note(60.0, 60.0, NoteIcon::Comment).with_contents("Here");
    page.add_annotation(&mut doc, note.with_commented_view(annotation, 0)).unwrap();
    doc.add_page(page).unwrap();
    let file = sound(&mut doc);
    doc.add_rendition(&Rendition::media(MediaClip::file(file, "audio/wav")).with_name("N")).unwrap();
    doc.set_linearized(true);
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    assert_eq!(read.renditions().unwrap()[0].0, "N");
    assert_eq!(read.multimedia(&read.pages().unwrap()[0]).unwrap().len(), 1);
}

/// Many annotations can share artwork with many views.
#[test]
fn shared_artwork_is_read_once() {
    let mut doc = DocumentBuilder::new();
    let mut page = page();
    let (form, mut model) = (poster(&mut doc), Artwork3D::u3d(u3d()));
    for index in 0..1000 {
        model = model.with_view(View3D::new(format!("View {index}")));
    }
    let artwork = doc.add_artwork(&model).unwrap();
    for _ in 0..1000 {
        page.add_annotation(&mut doc, Annotation::artwork(ArtworkAnnotation::new(RECT, form, artwork))).unwrap();
    }
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    let start = std::time::Instant::now();
    assert_eq!(read.check(), []);
    // The list would have a million views.
    let listed = read.multimedia(&read.pages().unwrap()[0]);
    assert!(listed.is_err_and(|e| e.message.contains("too many views")));
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}
