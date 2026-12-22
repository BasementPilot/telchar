#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Graphics state parameters for devices, halftones, functions, reference
//! XObjects and the operators that have shorter forms (ISO 32000-2 7.10, 8.4.5,
//! 8.5.2, 8.6.8, 8.7, 8.10.4, 9.4, 10.4 to 10.7).

use telchar_document::{
    AttachedFile, ColorSpace, ContentBuilder, CurrentHalftone, Document, DocumentBuilder, ExtGState, FillRule,
    FormBuilder, Function, Halftone, ImportedPage, InkFunction, LabelStyle, PageBuilder, PageLabel, PageReference,
    PredefinedSpot, Rect, RenderingIntent, ResourceKind, Sampled, Screen, Shading, SpotFunction, TargetMatch,
    TilingPattern, TransferFunction, TransferFunctions,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{Dictionary, ErrorKind, IndirectBody, Name, Object, ObjectId, Stream, parse_object};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(100.0, 100.0))
}

fn id(number: u32) -> ObjectId {
    ObjectId { number, generation: 0 }
}

fn unit(source: &str) -> Function {
    Function::calculator(&[[0.0, 1.0]], &[[-9.0, 9.0]], source).unwrap()
}

/// A document with the state in its resources as `GS1`.
fn with_state(doc: &mut DocumentBuilder, state: &ExtGState) -> telchar_syntax::Result<Dictionary> {
    let gs = doc.add_ext_gstate(state)?;
    let mut p = page();
    let name = p.resources().add(ResourceKind::ExtGState, gs);
    p.content().graphics_state(&name).rect(0.0, 0.0, 5.0, 5.0).fill(FillRule::NonZero);
    doc.add_page(p).unwrap();
    let bytes = std::mem::replace(doc, DocumentBuilder::new()).finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), vec![]);
    let states = read.pages().unwrap()[0].resources.get_dictionary("ExtGState").unwrap().clone();
    let entry = states.iter().next().unwrap().1.clone();
    Ok(read.file().resolve(&entry).unwrap().as_dictionary().unwrap().clone())
}

/// A file with one page, whose resources are `resources`, and more objects
/// from number 10 on.
fn file(resources: &str, objects: &[(&str, &[u8])]) -> Vec<u8> {
    let mut file = FileWriter::new(Version::PDF_2_0);
    let object = |source: &str| parse_object(source.as_bytes()).unwrap();
    (0..9 + objects.len()).for_each(|_| {
        file.reserve();
    });
    file.set(id(1), object("<</Type/Catalog/Pages 2 0 R>>")).unwrap();
    file.set(id(2), object("<</Type/Pages/Kids[3 0 R]/Count 1>>")).unwrap();
    let page = format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<<{resources}>>>>");
    file.set(id(3), object(&page)).unwrap();
    (4..10).for_each(|n| file.set(id(n), Object::Null).unwrap());
    for (number, (source, data)) in (10..).zip(objects) {
        let body: IndirectBody = match object(source) {
            Object::Dictionary(d) if !data.is_empty() => Stream::new(d, data.to_vec()).into(),
            other => other.into(),
        };
        file.set(id(number), body).unwrap();
    }
    file.write(&TrailerInfo { root: id(1), info: None }).unwrap()
}

fn messages(pdf: &[u8]) -> Vec<String> {
    Document::open(pdf).unwrap().check().into_iter().map(|d| format!("{} {}", d.clause, d.message)).collect()
}

#[test]
fn device_parameters_of_the_graphics_state() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    doc.shape(font, "A").unwrap();
    let halftone = doc.add_halftone(&Halftone::spot(60.0, 45.0, PredefinedSpot::Round)).unwrap();
    let gamma = TransferFunction::Function(unit("{dup mul}"));
    let state = ExtGState {
        font: Some((doc.font_object(font).unwrap(), 12.0)),
        black_generation: Some(InkFunction::Function(unit("{dup mul}"))),
        undercolor_removal: Some(InkFunction::Function(unit("{neg}"))),
        transfer: Some(TransferFunctions::Components(Box::new([
            gamma.clone(),
            TransferFunction::Identity,
            gamma.clone(),
            gamma.clone(),
        ]))),
        halftone: Some(CurrentHalftone::Halftone(halftone)),
        halftone_origin: Some((3.0, 4.5)),
        ..ExtGState::default()
    };
    let d = with_state(&mut doc, &state).unwrap();
    assert_eq!(d.get_array("Font").unwrap()[1], Object::Integer(12));
    assert_eq!(d.get_array("TR").unwrap()[1], Object::name("Identity"));
    assert_eq!(d.get_array("HTO").unwrap()[0], Object::Integer(3));
    assert!(["BG", "UCR", "HT"].iter().all(|key| d.get_reference(key).is_some()));

    let defaults = ExtGState {
        black_generation: Some(InkFunction::Default),
        undercolor_removal: Some(InkFunction::Default),
        transfer: Some(TransferFunctions::Default),
        halftone: Some(CurrentHalftone::Default),
        ..ExtGState::default()
    };
    let d = with_state(&mut DocumentBuilder::new(), &defaults).unwrap();
    for key in ["BG2", "UCR2", "TR2", "HT"] {
        assert_eq!(d.get(key), Some(&Object::name("Default")), "{key}");
    }
    let one = ExtGState { transfer: Some(TransferFunctions::All(gamma)), ..ExtGState::default() };
    assert!(with_state(&mut DocumentBuilder::new(), &one).unwrap().get_reference("TR").is_some());
}

#[test]
fn wrong_device_parameters() {
    let default = ExtGState::default;
    let ink = |source: &str| Some(InkFunction::Function(unit(source)));
    let two = Function::calculator(&[[0.0, 1.0]; 2], &[[0.0, 1.0]], "{add}").unwrap();
    let half = Function::Exponential { domain: [0.0, 0.5], c0: vec![0.0], c1: vec![1.0], n: 1.0, range: None };
    let transfer = |f: Function| Some(TransferFunctions::All(TransferFunction::Function(f)));
    let mut doc = DocumentBuilder::new();
    let other = doc.add_object(Dictionary::new());
    for wrong in [
        ExtGState { black_generation: ink("{neg}"), ..default() },
        ExtGState { undercolor_removal: ink("{2 mul}"), ..default() },
        ExtGState { transfer: transfer(unit("{1 add}")), ..default() },
        ExtGState { transfer: transfer(two), ..default() },
        ExtGState { transfer: transfer(half), ..default() },
        ExtGState { halftone: Some(CurrentHalftone::Halftone(other)), ..default() },
        ExtGState { halftone: Some(CurrentHalftone::Halftone(id(99))), ..default() },
        ExtGState { font: Some((other, 1.0)), ..default() },
        ExtGState { font: Some((id(99), f64::NAN)), ..default() },
        ExtGState { halftone_origin: Some((f64::INFINITY, 0.0)), ..default() },
    ] {
        assert!(doc.add_ext_gstate(&wrong).is_err(), "{wrong:?}");
    }
    let mut old = DocumentBuilder::with_version(Version { major: 1, minor: 7 });
    assert!(old.add_ext_gstate(&ExtGState { halftone_origin: Some((0.0, 0.0)), ..default() }).is_err());
}

#[test]
fn halftones_are_read_back() {
    let spot = |angle| Halftone {
        name: None,
        screen: Some(Screen::Spot { frequency: 89.827, angle, function: PredefinedSpot::Round.into(), accurate: true }),
        transfer: None,
    };
    let names = |names: &[&str]| names.iter().map(|n| Name::new(*n).unwrap()).collect::<Vec<_>>();
    let name = |n: &str| Name::new(n).unwrap();
    let custom = Function::calculator(&[[-1.0, 1.0]; 2], &[[-1.0, 1.0]], PredefinedSpot::Ellipse.program()).unwrap();
    let screen = |function| Screen::Spot { frequency: 100.0, angle: -30.5, function, accurate: false };
    let mut halftones = vec![
        Halftone { name: Some(b"Fine (1)".to_vec()), ..Halftone::default() },
        Halftone { name: Some(b"Fine".to_vec()), ..spot(1.0) }.with_transfer(TransferFunction::Identity),
        screen(SpotFunction::Function(custom)).into(),
        screen(SpotFunction::Names(names(&["Vendor", "Round"]))).into(),
        Halftone::from(Screen::Threshold { width: 3, height: 2, values: vec![0, 50, 100, 150, 200, 255] })
            .with_transfer(TransferFunction::Function(unit("{0.5 mul}"))),
        Screen::AngledThreshold { x_square: 2, y_square: 1, values: vec![9, 8, 7, 6, 5] }.into(),
        Screen::Threshold16 { size: (2, 1), second: None, values: vec![1, 0xFFFE] }.into(),
        Screen::Threshold16 { size: (2, 1), second: Some((1, 3)), values: vec![1, 2, 3, 0x1234, 5] }.into(),
        // The example of 10.6.5.6.
        Screen::Colorants {
            colorants: vec![
                (name("Cyan"), spot(15.0)),
                (name("Magenta"), spot(75.0)),
                (name("Yellow"), spot(0.0)),
                (name("Black"), spot(45.0)),
            ],
            default: Box::new(spot(45.0)),
        }
        .into(),
        Screen::Colorants {
            colorants: vec![(name("Spot Orange"), spot(15.0).with_transfer(TransferFunction::Identity))],
            default: Box::new(spot(45.0).with_transfer(TransferFunction::Identity)),
        }
        .into(),
    ];
    halftones.extend(PredefinedSpot::ALL.iter().map(|s| Halftone::spot(50.0, 0.0, *s)));
    for halftone in halftones {
        let mut doc = DocumentBuilder::new();
        let added = doc.add_halftone(&halftone).unwrap();
        let state = ExtGState { halftone: Some(CurrentHalftone::Halftone(added)), ..ExtGState::default() };
        let gs = doc.add_ext_gstate(&state).unwrap();
        let mut p = page();
        p.resources().add(ResourceKind::ExtGState, gs);
        doc.add_page(p).unwrap();
        let bytes = doc.finish().unwrap();
        let read = Document::open(&bytes).unwrap();
        assert_eq!(read.check(), vec![]);
        assert_eq!(read.halftone(&added.into()).unwrap(), halftone);
    }
}

#[test]
fn wrong_halftones() {
    let spot = || Halftone::spot(50.0, 0.0, PredefinedSpot::Round);
    let name = |n: &str| Name::new(n).unwrap();
    let identity = || Some(TransferFunction::Identity);
    let colorants = |colorants: Vec<(Name, Halftone)>, default| {
        Halftone::from(Screen::Colorants { colorants, default: Box::new(default) })
    };
    let with = |function| Halftone::from(Screen::Spot { frequency: 1.0, angle: 0.0, function, accurate: false });
    let function = |f| with(SpotFunction::Function(f));
    let mut doc = DocumentBuilder::new();
    for wrong in [
        Halftone::default(),
        Halftone::spot(0.0, 0.0, PredefinedSpot::Line),
        Halftone::spot(9.0, f64::NAN, PredefinedSpot::Line),
        with(SpotFunction::Names(vec![])),
        function(unit("{}")),
        function(Function::calculator(&[[-1.0, 1.0]; 2], &[[-9.0, 9.0]], "{add}").unwrap()),
        function(Function::calculator(&[[0.0, 1.0]; 2], &[[0.0, 1.0]], "{mul}").unwrap()),
        Screen::Threshold { width: 2, height: 2, values: vec![0; 5] }.into(),
        Screen::Threshold { width: 0, height: 2, values: vec![] }.into(),
        Screen::Threshold { width: u32::MAX, height: u32::MAX, values: vec![1] }.into(),
        Screen::AngledThreshold { x_square: 2, y_square: 2, values: vec![0; 4] }.into(),
        Screen::Threshold16 { size: (1, 1), second: Some((1, 1)), values: vec![0] }.into(),
        colorants(vec![(name("Cyan"), spot())], colorants(vec![], spot())),
        colorants(vec![(name("Cyan"), spot()), (name("Cyan"), spot())], spot()),
        colorants(vec![(name("Default"), spot())], spot()),
        colorants(vec![(name("Gold"), spot())], Halftone { transfer: identity(), ..spot() }),
        colorants(vec![(name("Gold"), Halftone { transfer: identity(), ..spot() })], spot()),
        Halftone { transfer: identity(), ..colorants(vec![], spot()) },
    ] {
        assert!(doc.add_halftone(&wrong).is_err(), "{wrong:?}");
    }
}

/// The example of 8.4.5, whose functions have a number as Size, and what
/// else existing files can contain.
#[test]
fn functions_are_read() {
    // (2x - 1)^2 at 21 positions.
    let samples: Vec<u8> = (0..21).map(|i| (f64::from(i) / 10.0 - 1.0).powi(2) * 255.0).map(|v| v as u8).collect();
    let common = "/FunctionType 0/Domain[0.0 1.0]/Range[0.0 1.0]/BitsPerSample 8";
    let pdf = file(
        "/ExtGState<</GS1<</Type/ExtGState/SA true/TR 10 0 R>>/GS2<</Type/ExtGState/OP false/TR 11 0 R>>>>",
        &[
            (&format!("<<{common}/Size 2/Filter/ASCIIHexDecode>>"), b"01 00>"),
            (&format!("<<{common}/Size 21>>"), &samples),
            ("<</FunctionType 2/Domain[0 1]/N 2>>", b""),
            ("<</FunctionType 3/Domain[0 1]/Functions[12 0 R 14 0 R]/Bounds[0.5]/Encode[0 1 1 0]/Range[0 0.9]>>", b""),
            ("<</FunctionType 4/Domain[0 1]/Range[0 1]>>", b"{ 1 exch sub }"),
            ("[0 8]", b""),
            (
                "<</FunctionType 0/Domain[0 1]/Range[0 1]/Size[4]/Order 3/BitsPerSample 16/Encode[3 0]/Decode 15 0 R>>",
                &[0, 0, 0, 1, 0, 2, 0, 3],
            ),
        ],
    );
    assert_eq!(messages(&pdf), Vec::<String>::new());
    let doc = Document::open(&pdf).unwrap();
    let eval = |number: u32, x: f64| doc.function(&id(number).into()).unwrap().eval(&[x]).unwrap()[0];
    assert_eq!((eval(10, 0.0), eval(10, 1.0)), (1.0 / 255.0, 0.0));
    assert!((eval(11, 0.1) - 0.64).abs() < 0.005 && eval(11, 0.5) == 0.0);
    assert_eq!(eval(12, 0.5), 0.25, "C0 and C1 have defaults");
    assert_eq!((eval(13, 0.25), eval(13, 0.5), eval(13, 0.75), eval(13, 1.0)), (0.25, 0.0, 0.5, 0.9));
    assert_eq!(eval(14, 0.25), 0.75);
    assert!(matches!(doc.function(&id(16).into()).unwrap(), Function::Sampled(_)));
    assert_eq!(eval(16, 0.0), 1.0f64.min(3.0 * 8.0 / 65535.0));
}

#[test]
fn functions_that_are_written_are_read_the_same() {
    let table = Sampled::from_fn(vec![[0.0, 1.0]; 2], vec![[0.0, 1.0]; 3], vec![5, 4], 12, |x| vec![x[0], x[1], 0.5]);
    let table = table.unwrap().with_encode(vec![[4.0, 0.0], [0.0, 3.0]]).unwrap().with_cubic_interpolation();
    let gradient = Function::gradient(&[(0.0, vec![0.0]), (0.5, vec![2.0]), (1.0, vec![0.0])]).unwrap();
    for f in [
        Function::Sampled(table),
        Function::linear(&[0.0, 1.0], &[1.0, 0.5]).with_range(&[[0.0, 0.5], [0.75, 1.0]]).unwrap(),
        gradient.with_range(&[[0.0, 1.5]]).unwrap(),
        unit("{dup 0.5 lt {2 mul} {pop 1} ifelse}"),
    ] {
        let mut doc = DocumentBuilder::new();
        let object = doc.add_function(&f).unwrap();
        doc.add_page(page()).unwrap();
        let bytes = doc.finish().unwrap();
        assert_eq!(Document::open(&bytes).unwrap().function(&object).unwrap(), f);
    }
}

#[test]
fn diagnostics_of_functions() {
    let sampled = "/FunctionType 0/Domain[0 1]/Range[0 1]/Size[2]/BitsPerSample";
    let cases: [(&str, &[u8]); 14] = [
        ("<</FunctionType 1/Domain[0 1]>>", b""),
        ("<</FunctionType 2/N 1>>", b""),
        ("<</FunctionType 2/Domain[0 1 2]/N 1>>", b""),
        ("<</FunctionType 2/Domain[0 1]>>", b""),
        ("<</FunctionType 2/Domain[0 1]/N 1/Range[0 1 0 1]>>", b""),
        ("<</FunctionType 2/Domain[0 1 0 1]/N 1>>", b""),
        (&format!("<<{sampled} 3>>"), b"abc"),
        (&format!("<<{sampled} 32>>"), b"1234567"),
        (&format!("<<{sampled} 8/Order 2>>"), b"ab"),
        ("<</FunctionType 0/Domain[0 1]/Range[0 1]/Size[2]/BitsPerSample 8>>", b""),
        ("<</FunctionType 0/Domain[0 1]/Range[0 1]/Size[1000000000 ]/BitsPerSample 8>>", b"a"),
        ("<</FunctionType 4/Domain[0 1]/Range[0 1]>>", b"{ add }"),
        ("<</FunctionType 4/Domain[0 1]>>", b"{ }"),
        ("<</FunctionType 3/Domain[0 1]/Functions[10 0 R]/Bounds[]/Encode[0 1]>>", b""),
    ];
    for (source, data) in cases {
        let found = messages(&file("", &[(source, data)]));
        assert!(found.len() == 1 && found[0].starts_with("7.10 function 10 0 R"), "{source}: {found:?}");
    }
}

#[test]
fn diagnostics_of_graphics_states() {
    let check = |state: &str| messages(&file(&format!("/ExtGState<</G<<{state}>>>>"), &[]));
    for right in [
        "/LW 0/LC 2/LJ 0/ML 1/D[[1 2] 0]/RI/Perceptual/OP true/OPM 1/FL 100/SM 0/CA 1/HTO[0 0]/UseBlackPtComp/Default",
        "/BM[/New/Normal]/SMask/None/BG2/Default/UCR2/Default/TR2/Default/HT/Default/TR/Identity/LW null/Other 1",
    ] {
        assert_eq!(check(right), Vec::<String>::new());
    }
    for (wrong, clause) in [
        ("/LW -1", "8.4.5"),
        ("/LC 3", "8.4.5"),
        ("/D[1 2]", "8.4.5"),
        ("/D[[/A] 0]", "8.4.5"),
        ("/RI 1", "8.4.5"),
        ("/OPM 2", "8.4.5"),
        ("/FL 101", "8.4.5"),
        ("/ca 1.5", "8.4.5"),
        ("/Font[1 2]", "8.4.5"),
        ("/HTO[1]", "8.4.5"),
        ("/SMask/All", "8.4.5"),
        ("/UseBlackPtComp true", "8.4.5"),
        ("/BG/Default", "10.4.2.4"),
        ("/TR/Default", "10.5"),
        ("/TR[/Identity/Identity]", "10.5"),
        ("/TR<</FunctionType 2/Domain[0 1]/N 1/C1[2]>>", "10.5"),
        ("/HT<</HalftoneType 1>>", "10.6.5"),
        ("/HT<</HalftoneType 6/Width 1/Height 1>>", "10.6.5"),
        ("/HT<</HalftoneType 2>>", "10.6.5"),
    ] {
        let found = check(wrong);
        assert!(found.len() == 1 && found[0].starts_with(&format!("{clause} ")), "{wrong}: {found:?}");
        assert!(found[0].contains("graphics state G of 3 0 R"), "{found:?}");
    }
}

#[test]
fn short_path_and_color_operators() {
    let mut c = ContentBuilder::new();
    c.move_to(1.0, 2.0).curve_from_current(3.0, 4.0, 5.0, 6.0).curve_into_end(7.0, 8.0, 9.0, 10.0).stroke();
    assert_eq!(c.finish().unwrap(), b"1 2 m\n3 4 5 6 v\n7 8 9 10 y\nS\n");
    let mut c = ContentBuilder::new();
    c.rendering_intent(RenderingIntent::Saturation).flatness(0.5);
    assert_eq!(c.finish().unwrap(), b"/Saturation ri\n0.5 i\n");
    let mut cell = TilingPattern::uncolored(Rect::from_size(5.0, 5.0), 5.0, 5.0);
    cell.content().rendering_intent(RenderingIntent::Saturation);
    assert!(DocumentBuilder::new().add_tiling_pattern(cell).is_err());
    for operator in [
        |c: &mut ContentBuilder| c.flatness(101.0).in_text(),
        |c: &mut ContentBuilder| c.flatness(f64::NAN).in_text(),
        |c: &mut ContentBuilder| c.curve_from_current(1.0, 1.0, 1.0, 1.0).stroke().in_text(),
        |c: &mut ContentBuilder| c.curve_into_end(1.0, 1.0, 1.0, 1.0).stroke().in_text(),
        |c: &mut ContentBuilder| c.fill_basic_color(&[1.0]).in_text(),
    ] {
        let mut c = ContentBuilder::new();
        operator(&mut c);
        assert!(c.finish().is_err());
    }

    let mut doc = DocumentBuilder::new();
    let lab =
        ColorSpace::Lab { white_point: [0.9642, 1.0, 0.8249], black_point: [0.0; 3], range: [[-100.0, 100.0]; 2] };
    let spaces = [
        (ColorSpace::DeviceCmyk, vec![0.0, 0.5, 1.0, 0.0], true),
        (lab, vec![50.0, -20.0, 20.0], true),
        (ColorSpace::Indexed { base: Box::new(ColorSpace::DeviceGray), lookup: vec![0, 99] }, vec![1.0], true),
        (ColorSpace::srgb().unwrap(), vec![1.0, 0.0, 0.0], false),
    ];
    for (space, color, is_possible) in spaces {
        let space = doc.add_color_space(&space).unwrap();
        let mut p = page();
        let name = p.resources().add_color_space(&space);
        p.content().fill_color_space(&name).stroke_color_space(&name);
        let mut content = p.content().clone();
        content.fill_basic_color(&color).stroke_basic_color(&color);
        let data = content.finish();
        assert_eq!(data.is_ok(), is_possible);
        if let Ok(data) = data {
            let text = String::from_utf8(data).unwrap();
            assert!(text.contains(" sc\n") && text.contains(" SC\n"), "{text}");
        }
        p.content().fill_basic_color(&[-1.0; 5]);
        assert!(p.content().clone().finish().is_err());
    }
    let mut c = ContentBuilder::new();
    c.fill_gray(0.5).save().fill_basic_color(&[0.25]).restore();
    assert_eq!(c.finish().unwrap(), b"0.5 g\nq\n0.25 sc\nQ\n");
}

#[test]
fn short_text_operators() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    let text = doc.shape(font, "ill").unwrap();
    let kerned = doc.shape(font, "AVAT").unwrap();
    assert!(!text.is_kerned() && kerned.is_kerned());
    let mut c = ContentBuilder::new();
    c.begin_text().move_text_with_leading(10.0, -14.0).show_next_line(&text);
    c.show_next_line_spaced(1.0, 0.5, &text).end_text();
    let data = String::from_utf8(c.finish().unwrap()).unwrap();
    let lines: Vec<&str> = data.lines().collect();
    assert_eq!(lines[1], "10 -14 TD");
    assert!(lines[2].ends_with("> '") && lines[3].starts_with("1 0.5 <") && lines[3].ends_with("> \""), "{data}");
    let mut c = ContentBuilder::new();
    c.begin_text().show_next_line(&kerned).end_text();
    assert!(c.finish().is_err(), "the kerning would be lost");
    let mut c = ContentBuilder::new();
    c.begin_text().show_next_line(&kerned.clone().without_kerning()).end_text();
    assert!(c.finish().is_ok());
    let mut c = ContentBuilder::new();
    c.show_next_line(&text);
    assert!(c.finish().is_err(), "not in a text object");
}

#[test]
fn shading_patterns_with_parameters() {
    let mut doc = DocumentBuilder::new();
    let f = Function::linear(&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]);
    let shading = Shading::axial(ColorSpace::DeviceRgb, (0.0, 0.0), (100.0, 0.0), f);
    let state = ExtGState {
        rendering_intent: Some(RenderingIntent::Perceptual),
        smoothness: Some(0.5),
        black_point_compensation: Some(true),
        ..ExtGState::default()
    };
    let pattern = doc.add_shading_pattern_with_state(&shading, None, &state).unwrap();
    for wrong in [
        ExtGState { fill_alpha: Some(0.5), ..ExtGState::default() },
        ExtGState { smoothness: Some(2.0), ..ExtGState::default() },
    ] {
        assert!(doc.add_shading_pattern_with_state(&shading, None, &wrong).is_err());
    }
    let mut p = page();
    let name = p.resources().add(ResourceKind::Pattern, pattern);
    p.content().fill_pattern(&name).rect(0.0, 0.0, 50.0, 50.0).fill(FillRule::NonZero);
    doc.add_page(p).unwrap();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), vec![]);
    let d = read.file().get(pattern).unwrap().unwrap().dictionary().unwrap().clone();
    assert_eq!(d.get_dictionary("ExtGState").unwrap().get("RI"), Some(&Object::name("Perceptual")));
}

#[test]
fn uncolored_cells_do_not_use_color_parameters() {
    let write = |state: ExtGState| {
        let mut doc = DocumentBuilder::new();
        let gs = doc.add_ext_gstate(&state).unwrap();
        let mut cell = TilingPattern::uncolored(Rect::from_size(5.0, 5.0), 5.0, 5.0);
        let name = cell.resources().add(ResourceKind::ExtGState, gs);
        cell.content().graphics_state(&name).rect(0.0, 0.0, 2.0, 2.0).fill(FillRule::NonZero);
        doc.add_tiling_pattern(cell)
    };
    assert!(write(ExtGState { line_width: Some(2.0), ..ExtGState::default() }).is_ok());
    assert!(write(ExtGState { black_point_compensation: Some(true), ..ExtGState::default() }).is_err());
    assert!(write(ExtGState { halftone: Some(CurrentHalftone::Default), ..ExtGState::default() }).is_err());
}

#[test]
fn diagnostics_of_patterns() {
    let tiling = |paint: u32, resources: &str| {
        format!(
            "<</Type/Pattern/PatternType 1/PaintType {paint}/TilingType 1/BBox[0 0 9 9]/XStep 9/YStep 9/Resources<<{resources}>>>>"
        )
    };
    let form = "<</Subtype/Form/BBox[0 0 9 9]/Resources<<>>>>";
    let gray = "<</Type/XObject/Subtype/Image/Width 1/Height 1/BitsPerComponent 8/ColorSpace/DeviceGray>>";
    let content = b"1 g 2 w /G gs /F Do /I Do BI/W 1/H 1/BPC 8/CS/G/L 1 ID a EI 0 0 1 1 re f";
    let resources = "/ExtGState<</G<</LW 1/TR2/Default>>>>/XObject<</F 11 0 R/I 12 0 R>>";
    let found =
        |paint| messages(&file("", &[(&tiling(paint, resources), content), (form, b"/S sh 1 0 0 RG"), (gray, b"a")]));
    assert_eq!(found(1), Vec::<String>::new());
    let all = found(2);
    for what in ["the operator g", "the operator sh", "the operator RG", "images other", "parameter TR2"] {
        assert_eq!(all.iter().filter(|m| m.starts_with("8.7.3.3 ") && m.contains(what)).count(), 1, "{what}: {all:?}");
    }
    assert_eq!(all.len(), 5);

    for (source, data, clause) in [
        ("<</PatternType 3>>", &b""[..], "8.7.2"),
        ("<</PatternType 2/Shading 3 0 R>>", b"", "8.7.4.1"),
        ("<</PatternType 2/Matrix[1 0]/Shading<</ShadingType 1>>>>", b"", "8.7.2"),
        ("<</PatternType 2/Shading<</ShadingType 1>>/ExtGState<</OPM 7>>>>", b"", "8.4.5"),
        ("<</PatternType 1>>", b"", "8.7"),
        ("<</PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/XStep 0/YStep 9/Resources<<>>>>", b"n", "8.7.3.1"),
        ("<</PatternType 1/PaintType 1/TilingType 4/BBox[0 0 9 9]/XStep 1/YStep 9/Resources<<>>>>", b"n", "8.7.3.1"),
        ("<</PatternType 1/PaintType 1/TilingType 1/BBox[0 9 9]/XStep 1/YStep 9/Resources<<>>>>", b"n", "8.7.3.1"),
        ("<</PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/XStep 1/YStep 9>>", b"n", "8.7.3.1"),
    ] {
        let all = messages(&file("", &[(source, data)]));
        assert!(all.len() == 1 && all[0].starts_with(&format!("{clause} ")), "{source}: {all:?}");
    }
}

fn target(pages: usize) -> Vec<u8> {
    let mut doc = DocumentBuilder::new();
    (0..pages).for_each(|_| {
        doc.add_page(page()).unwrap();
    });
    doc.add_page_labels(0, PageLabel { style: Some(LabelStyle::LowerRoman), prefix: None, start: 1 });
    doc.finish().unwrap()
}

#[test]
fn reference_x_objects() {
    let target = target(3);
    let other = self::target(2);
    let write = |page_reference: ImportedPage, of: &[u8]| {
        let mut doc = DocumentBuilder::new();
        let file = doc.add_file(&AttachedFile::embedded("target.pdf", target.clone())).unwrap();
        let mut form = FormBuilder::new(Rect::from_size(50.0, 50.0));
        form.content().rect(0.0, 0.0, 50.0, 50.0).stroke();
        let reference = PageReference::new(file, page_reference).with_identifier_of(&Document::open(of).unwrap());
        form.set_reference(reference);
        let form = doc.add_form(form).unwrap();
        let mut p = page();
        let name = p.resources().add(ResourceKind::XObject, form);
        p.content().draw_xobject(&name);
        doc.add_page(p).unwrap();
        (doc.finish().unwrap(), form)
    };
    for (page, index) in [(ImportedPage::Index(2), 2), (ImportedPage::Label("ii".into()), 1)] {
        let (bytes, form) = write(page.clone(), &target);
        assert_eq!(messages(&bytes), Vec::<String>::new());
        let read = Document::open(&bytes).unwrap();
        let body = read.file().get(form).unwrap().unwrap();
        let found = read.page_reference(body.dictionary().unwrap()).unwrap().unwrap();
        assert_eq!((found.page.clone(), found.file.name.as_str()), (page, "target.pdf"));
        let data = read.file_data(&found.file).unwrap().unwrap();
        let imported = Document::open(&data).unwrap();
        assert_eq!(found.page_index(&imported).unwrap(), Some(index));
        assert_eq!(found.matches(&imported), TargetMatch::Same);
        assert_eq!(found.matches(&Document::open(&other).unwrap()), TargetMatch::Different);
        assert!(read.page_reference(&Dictionary::new()).unwrap().is_none());
    }
    for (page, of, message) in [
        (ImportedPage::Index(3), &target, "does not have the page"),
        (ImportedPage::Label("iv".into()), &target, "does not have the page"),
        (ImportedPage::Index(0), &other, "not the identifier"),
    ] {
        let found = messages(&write(page, of).0);
        assert!(found.len() == 1 && found[0].starts_with("8.10.4 ") && found[0].contains(message), "{found:?}");
    }
    for wrong in ["/Page 0", "/F(a.pdf)", "/F(a.pdf)/Page -1", "/F(a.pdf)/Page/A", "/F(a.pdf)/Page 0/ID[(a)]"] {
        let form = format!("<</Subtype/Form/BBox[0 0 1 1]/Ref<<{wrong}>>>>");
        let found = messages(&file("", &[(&form, b"n")]));
        assert!(found.len() == 1 && found[0].starts_with("8.10.4 "), "{wrong}: {found:?}");
    }
}

#[test]
fn a_changed_target_is_noticed() {
    let first = target(1);
    let doc = Document::open(&first).unwrap();
    let mut builder = DocumentBuilder::new();
    let file = builder.add_file(&AttachedFile::external("other.pdf")).unwrap();
    let mut form = FormBuilder::new(Rect::from_size(5.0, 5.0));
    form.set_reference(PageReference::new(file, ImportedPage::Index(0)).with_identifier_of(&doc));
    let form = builder.add_form(form).unwrap();
    builder.add_page(page()).unwrap();
    let bytes = builder.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), vec![]);
    let body = read.file().get(form).unwrap().unwrap();
    let mut found = read.page_reference(body.dictionary().unwrap()).unwrap().unwrap();
    found.id.as_mut().unwrap()[1].push(0);
    assert_eq!(found.matches(&doc), TargetMatch::Changed);
    found.id = None;
    assert_eq!(found.matches(&doc), TargetMatch::Unknown);
}

/// Tables that many functions share are read once, and all together have a
/// limit.
#[test]
fn large_tables_of_functions() {
    let table = "/FunctionType 0/Domain[0 1]/Range[0 1]/BitsPerSample 1";
    let halves = "<</FunctionType 3/Domain[0 1]/Functions[11 0 R 12 0 R]/Bounds[0.5]/Encode[0 1 0 1]>>";
    let pdf = file(
        "",
        &[
            (halves, b""),
            (&format!("<<{table}/Size[8]>>"), b"\x01"),
            (&format!("<<{table}/Size[{}]>>", 1 << 26), b"\x01"),
        ],
    );
    let doc = Document::open(&pdf).unwrap();
    assert_eq!(doc.function(&id(10).into()).unwrap_err().kind, ErrorKind::LimitExceeded);
    // 40,000 times 2,000 samples.
    let count = 40_000;
    let bounds: String = (1..count).map(|i| format!("{} ", f64::from(i) / f64::from(count))).collect();
    let (functions, encode) = ("11 0 R ".repeat(40_000), "0 1 ".repeat(40_000));
    let many = format!("<</FunctionType 3/Domain[0 1]/Functions[{functions}]/Bounds[{bounds}]/Encode[{encode}]>>");
    let pdf = file("", &[(&many, b""), (&format!("<<{table}/Size[2000]>>"), &[0xFF; 250])]);
    let doc = Document::open(&pdf).unwrap();
    assert_eq!(doc.function(&id(10).into()).unwrap().eval(&[0.3]).unwrap(), [1.0]);
}
