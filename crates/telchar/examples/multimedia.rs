//! Generates `examples/output/multimedia.pdf`: a sound with buttons, a 3D
//! scene with views, a comment and a measurement, and rich media.
//!
//! The sound is calculated here. The U3D file contains only its header, which
//! is an empty scene: Telchar embeds media, it does not create them. The
//! posters show where the views put the corners of a box.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    Action, ActivePresentation, Animation, AnimationStyle, Annotation, AnnotationId, AnnotationKind, Artwork3D,
    ArtworkActivation, ArtworkAnnotation, AttachedFile, CommandArgument, CoordinateSystem, CrossSection,
    DocumentBuilder, FileId, FontId, FormBuilder, GeoMeasure3D, InstanceData, InstanceIndex, Lighting, Matrix3D,
    Measurement3D, MeasurementKind, MediaClip, MediaCriteria, MediaOptions, MediaRange, MediaWindow, Metadata,
    MultiLanguageText, Node3D, NoteIcon, PageBuilder, PlayOptions, Point3D, Projection3D, Rect, Rendition,
    RenditionOperation, RichMedia, RichMediaAnnotation, RichMediaCommand, RichMediaConfiguration, RichMediaKind,
    RichMediaSettings, ScreenAnnotation, ScreenOptions, UnitScale, Units3D, View3D, ViewTarget, WidgetEvent,
};
use telchar::document::{Axis3D, MediaOffset, TemporaryFiles};

const FONT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
/// The size of the box in metres.
const BOX: Point3D = [4.0, 2.0, 1.5];

/// Half a second of 440 Hz and half a second of 660 Hz, 8 bits per sample.
fn tone() -> Vec<u8> {
    const RATE: u32 = 8000;
    let sample = |i: u32| {
        let frequency = if i < RATE / 2 { 440.0 } else { 660.0 };
        let wave = (f64::from(i) / f64::from(RATE) * frequency * std::f64::consts::TAU).sin();
        (128.0 + 90.0 * wave).round() as u8
    };
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + RATE).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    // PCM, one channel, the rate, bytes per second and sample, bits.
    out.extend([1, 0, 1, 0]);
    out.extend(RATE.to_le_bytes());
    out.extend(RATE.to_le_bytes());
    out.extend([1, 0, 8, 0]);
    out.extend(b"data");
    out.extend(RATE.to_le_bytes());
    out.extend((0..RATE).map(sample));
    out
}

/// A U3D file with nothing but its header (ECMA-363, 9.4.1).
fn empty_scene() -> Vec<u8> {
    let mut out = b"U3D\0".to_vec();
    out.extend(24u32.to_le_bytes()); // of data
    out.extend(0u32.to_le_bytes()); // of metadata
    out.extend([0, 0, 0, 0]); // version
    out.extend(0u32.to_le_bytes()); // profile
    out.extend(36u32.to_le_bytes()); // size of the declarations
    out.extend(36u64.to_le_bytes()); // size of the file
    out.extend(106u32.to_le_bytes()); // UTF-8
    out
}

/// Draws the edges of the box as a view shows them.
fn poster(doc: &mut DocumentBuilder, rect: Rect, view: &View3D) -> telchar::syntax::ObjectId {
    let mut form = FormBuilder::new(rect);
    let content = form.content();
    content.fill_rgb(0.93, 0.95, 0.98).rectangle(rect).fill(telchar::document::FillRule::NonZero);
    content.stroke_rgb(0.1, 0.3, 0.7).line_width(1.0);
    let corner = |i: usize| [0, 1, 2].map(|axis| if i >> axis & 1 == 1 { BOX[axis] } else { 0.0 });
    for from in 0..8 {
        for axis in 0..3 {
            if from >> axis & 1 == 0 {
                let ends = [corner(from), corner(from | 1 << axis)].map(|p| view.project(p, rect).unwrap());
                content.move_to(ends[0].0, ends[0].1).line_to(ends[1].0, ends[1].1).stroke();
            }
        }
    }
    doc.add_form(form).unwrap()
}

/// A button of a form XObject with a symbol.
fn button(doc: &mut DocumentBuilder, rect: Rect) -> telchar::syntax::ObjectId {
    let mut form = FormBuilder::new(rect);
    let (x, y) = (f64::midpoint(rect.llx, rect.urx), f64::midpoint(rect.lly, rect.ury));
    let content = form.content();
    content.fill_rgb(0.1, 0.3, 0.7).rectangle(rect).fill(telchar::document::FillRule::NonZero);
    content.fill_gray(1.0).move_to(x - 8.0, y - 12.0).line_to(x + 12.0, y).line_to(x - 8.0, y + 12.0);
    content.close_path().fill(telchar::document::FillRule::NonZero);
    doc.add_form(form).unwrap()
}

fn link(page: &mut PageBuilder, doc: &mut DocumentBuilder, font: FontId, (x, y): (f64, f64), text: &str, to: Action) {
    page.draw_text(doc, font, 11.0, x, y, text).unwrap();
    page.add_link(Rect::new(x - 4.0, y - 5.0, x + 120.0, y + 12.0), to.into());
}

fn sound(doc: &mut DocumentBuilder, font: FontId, tone: FileId) -> telchar::Result<()> {
    let mut page = PageBuilder::new(Rect::a5());
    page.draw_text(doc, font, 18.0, 40.0, 530.0, "Renditions")?;
    let description = MultiLanguageText::new("Two tones").with("de", "Zwei Töne");
    // Acrobat Reader plays a medium only if it may write a temporary file.
    let clip = MediaClip::file(tone, "audio/wav")
        .with_name("Tones")
        .with_description(description)
        .with_temporary_files(TemporaryFiles::IfAccessible);
    let hidden = ScreenOptions { window: Some(MediaWindow::Hidden), ..ScreenOptions::default() };
    let loud = PlayOptions { volume: Some(100), ..PlayOptions::default() };
    let whole = Rendition::media(clip.clone())
        .with_name("Tones")
        .with_play(MediaOptions::preferred(loud))
        .with_screen(MediaOptions::preferred(hidden.clone()));
    let end = MediaRange { begin: Some(MediaOffset::Time(0.5)), end: None };
    let second = Rendition::media(clip.section(end))
        .with_name("Second tone")
        .with_screen(MediaOptions::preferred(hidden))
        .with_criteria(MediaCriteria { overdubs: Some(false), ..MediaCriteria::default() });
    let whole = doc.add_rendition(&whole)?;
    let second = doc.add_rendition(&second)?;
    let either = doc.add_rendition(&Rendition::first_of([second, whole]))?;

    let rect = Rect::new(40.0, 440.0, 120.0, 500.0);
    let form = button(doc, rect);
    let player = Annotation::screen(ScreenAnnotation::new(rect, form).with_title("Player"));
    let player = page.add_annotation(doc, player.with_contents("Plays two tones"))?;
    doc.set_annotation_action(player, Action::rendition(RenditionOperation::Play(whole), player))?;
    doc.on_annotation(player, WidgetEvent::PageClose, Action::rendition(RenditionOperation::Stop, player))?;
    for (i, (text, operation)) in [
        ("Second tone only", RenditionOperation::Play(either)),
        ("Pause", RenditionOperation::Pause),
        ("Continue", RenditionOperation::Resume),
        ("Stop", RenditionOperation::Stop),
    ]
    .into_iter()
    .enumerate()
    {
        let at = (150.0, 490.0 - 22.0 * i as f64);
        link(&mut page, doc, font, at, text, Action::rendition(operation, player));
    }
    doc.add_page(page)?;
    Ok(())
}

fn views() -> [View3D; 3] {
    let center = [BOX[0] / 2.0, BOX[1] / 2.0, BOX[2] / 2.0];
    let camera = |eye: Point3D, up: Point3D| Matrix3D::look_at(eye, center, up).unwrap();
    let z = [0.0, 0.0, 1.0];
    let corner = View3D::new("Corner").with_camera(camera([9.0, -7.0, 6.0], z));
    let corner = View3D { orbit: Some(10.5), internal_name: Some("corner".into()), ..corner };
    let front = View3D::new("Front").with_camera(camera([2.0, -10.0, 0.75], z));
    let cut = View3D::new("Cut").with_camera(camera([2.0, 1.0, 12.0], [0.0, 1.0, 0.0]));
    [
        corner.with_projection(Projection3D::perspective(35.0)).with_lighting(Lighting::Day),
        front.with_projection(Projection3D::orthographic(40.0)).with_background([0.93, 0.95, 0.98]),
        cut.with_projection(Projection3D::perspective(30.0))
            .with_cross_section(CrossSection::new(Axis3D::Z, center))
            .with_node(Node3D::new("Lid").with_visibility(false)),
    ]
}

fn artwork(doc: &mut DocumentBuilder, font: FontId) -> telchar::Result<()> {
    let mut page = PageBuilder::new(Rect::a5());
    page.draw_text(doc, font, 18.0, 40.0, 530.0, "3D artwork")?;
    let length = MeasurementKind::Linear { plane: [0.0, -1.0, 0.0], points: [[0.0; 3], [BOX[0], 0.0, 0.0]] };
    let length = Measurement3D::new(length, BOX[0], "m", [2.0, 0.0, -0.3], [0.0, 0.0, 1.0]).with_name("Length");
    let length = doc.add_measurement(&length)?;
    let [corner, mut front, cut] = views();
    let rect = Rect::new(40.0, 260.0, 380.0, 500.0);
    let shown = poster(doc, rect, &corner);
    let measured = [[0.0; 3], [BOX[0], 0.0, 0.0]].map(|p| corner.project(p, rect).unwrap());
    front.measurements = vec![length];
    let scene = Artwork3D::u3d(empty_scene()).with_view(corner).with_view(front).with_view(cut);
    let scene = doc.add_artwork(&scene.with_animation(Animation::new(AnimationStyle::Linear)))?;
    // Metres in UTM zone 32N, with the elevation.
    let mut position = GeoMeasure3D::new(CoordinateSystem::projected(25832));
    for local in [[0.0, 0.0, 0.0], [BOX[0], 0.0, 0.0], [0.0, BOX[1], 0.0], [0.0, 0.0, BOX[2]]] {
        let place = [691_600.0 + local[0], 5_334_760.0 + local[1], 515.0 + local[2]];
        position = position.with_point(local, place);
    }
    let annotation = ArtworkAnnotation {
        units: Some(Units3D { user: Some(UnitScale::scaled("cm", 100.0, 1.0)), ..Units3D::new(UnitScale::new("m")) }),
        position: Some(position),
        ..ArtworkAnnotation::new(rect, shown, scene)
    };
    let presentation = ActivePresentation { toolbar: Some(true), ..ActivePresentation::default() };
    let annotation = annotation.with_activation(ArtworkActivation { presentation, ..ArtworkActivation::default() });
    let annotation = page.add_annotation(doc, Annotation::artwork(annotation).with_contents("A box, 4 m wide"))?;
    let comment = Annotation::note(350.0, 490.0, NoteIcon::Comment).with_contents("Is this wall thick enough?");
    page.add_annotation(doc, comment.with_author("Reviewer").with_commented_view(annotation, 1))?;
    // A line under the measured edge.
    let area = Rect::new(rect.llx, rect.lly, rect.urx, rect.lly + 120.0);
    let mut line = FormBuilder::new(area);
    let content = line.content();
    content.stroke_rgb(0.8, 0.1, 0.1).line_width(2.0);
    content.move_to(measured[0].0, measured[0].1 - 4.0).line_to(measured[1].0, measured[1].1 - 4.0).stroke();
    let form = Some(doc.add_form(line)?);
    let value = Annotation::new(AnnotationKind::Projection { rect: area, form }).with_contents("4 m");
    page.add_annotation(doc, value.with_measurement(length))?;
    for (i, (text, view)) in [
        ("Corner", ViewTarget::Name("corner".into())),
        ("Front", ViewTarget::Index(1)),
        ("Next view", ViewTarget::Next),
    ]
    .into_iter()
    .enumerate()
    {
        let at = (44.0 + 110.0 * i as f64, 235.0);
        page.draw_text(doc, font, 11.0, at.0, at.1, text)?;
        page.add_link(Rect::new(at.0 - 4.0, 230.0, at.0 + 90.0, 247.0), Action::GoToView { annotation, view }.into());
    }
    doc.add_page(page)?;
    Ok(())
}

fn rich_media(doc: &mut DocumentBuilder, font: FontId, tone: FileId) -> telchar::Result<AnnotationId> {
    let mut page = PageBuilder::new(Rect::a5());
    page.draw_text(doc, font, 18.0, 40.0, 530.0, "Rich media")?;
    let model = AttachedFile::embedded("box.u3d", empty_scene()).with_media_type("model/u3d");
    let model = doc.add_file(&model)?;
    let script = AttachedFile::embedded("start.js", b"function turn(by) { return by; }\n".to_vec());
    let script = doc.add_file(&script.with_media_type("text/javascript"))?;
    let [corner, front, _] = views();
    let rect = Rect::new(40.0, 260.0, 380.0, 500.0);
    let shown = poster(doc, rect, &front);
    let instance = InstanceIndex { configuration: 0, instance: 0 };
    let front = View3D { parameters: vec![InstanceData { instance, data: "lid=open".into() }], ..front };
    let content =
        RichMedia::new(RichMediaConfiguration::new(RichMediaKind::Artwork).with_name("Box").with_instance(model))
            .with_configuration(
                RichMediaConfiguration::new(RichMediaKind::Sound).with_name("Tones").with_instance(tone),
            )
            .with_asset(script)
            .with_view(front)
            .with_view(corner);
    let content = doc.add_rich_media(&content)?;
    let settings = RichMediaSettings {
        view: Some(0),
        configuration: Some(0),
        scripts: vec![script],
        animation: Some(Animation::new(AnimationStyle::Oscillating)),
        ..RichMediaSettings::default()
    };
    let media = RichMediaAnnotation::new(rect, shown, content).with_settings(settings);
    let media = page.add_annotation(doc, Annotation::rich_media(media).with_contents("A box with sound"))?;
    let turn = RichMediaCommand { instance: Some(instance), ..RichMediaCommand::new(media, "turn") };
    let turn = turn.with_argument(CommandArgument::Number(0.25));
    link(&mut page, doc, font, (44.0, 235.0), "Turn the box", Action::RichMediaCommand(turn));
    doc.add_page(page)?;
    Ok(media)
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata {
        title: Some("Sound, 3D artwork and rich media".into()),
        language: Some("en".into()),
        ..Metadata::default()
    })?;
    let font = doc.add_font(std::fs::read(FONT)?)?;
    let tone = doc.add_file(&AttachedFile::embedded("tones.wav", tone()).with_media_type("audio/wav"))?;
    sound(&mut doc, font, tone)?;
    artwork(&mut doc, font)?;
    rich_media(&mut doc, font, tone)?;

    let bytes = doc.finish()?;
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output");
    std::fs::create_dir_all(dir)?;
    std::fs::write(format!("{dir}/multimedia.pdf"), &bytes)?;
    println!("wrote multimedia.pdf ({} bytes)", bytes.len());
    Ok(())
}
