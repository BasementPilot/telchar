#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Integration tests for colour spaces, patterns, shadings, transparency
//! groups and output intents in complete documents (ISO 32000-2 8.6, 8.7,
//! 11.6, 14.11.5).

use telchar_document::{
    ColorSpace, ContentBuilder, Document, DocumentBuilder, ExtGState, FillRule, FormBuilder, Function, ImageSource,
    OutputIntent, PageBuilder, Rect, ResourceKind, Sampled, Shading, SoftMask, TilingPattern, TransparencyGroup,
    WHITE_D50,
};
use telchar_file::Version;
use telchar_images::{ColorSpace as Samples, Image};
use telchar_syntax::{Dictionary, Name, Object, ObjectId};

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(100.0, 100.0))
}

/// All dictionaries (including stream dictionaries) of the file.
fn dictionaries(bytes: &[u8]) -> Vec<(ObjectId, Dictionary)> {
    let d = Document::open(bytes).unwrap();
    assert_eq!(d.check(), vec![]);
    d.file().object_ids().filter_map(|id| Some((id, d.file().get(id).unwrap()?.dictionary()?.clone()))).collect()
}

fn gray_image(width: u32) -> ImageSource {
    ImageSource::Raw(Image::new(width, 1, Samples::Gray, 8, vec![7; width as usize]).unwrap())
}

#[test]
fn shared_profile_for_images_shadings_groups_and_intents() {
    let mut doc = DocumentBuilder::new();
    let srgb = ColorSpace::srgb().unwrap();
    doc.add_output_intent(&OutputIntent::srgb().unwrap()).unwrap();
    let rgb = ImageSource::Raw(Image::new(1, 1, Samples::Rgb, 8, vec![1, 2, 3]).unwrap());
    let image = doc.add_image_in(&rgb, &srgb).unwrap();
    let mut page = page();
    page.set_group(TransparencyGroup::isolated(srgb.clone()));
    page.draw_image(image, 0.0, 0.0, 50.0, 50.0);
    let f = Function::linear(&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]);
    let sh = doc.add_shading(&Shading::axial(srgb, (0.0, 0.0), (100.0, 0.0), f)).unwrap();
    let sh = page.resources().add(ResourceKind::Shading, sh);
    page.content().shade(&sh);
    doc.add_page(page).unwrap();

    let all = dictionaries(&doc.finish().unwrap());
    let profiles: Vec<ObjectId> = all.iter().filter(|(_, d)| d.contains_key("N")).map(|(id, _)| *id).collect();
    assert_eq!(profiles.len(), 1, "one profile stream for four uses");
    let find = |key: &str| all.iter().find(|(_, d)| d.contains_key(key)).unwrap().1.clone();
    assert_eq!(find("DestOutputProfile").get_reference("DestOutputProfile"), Some(profiles[0]));
    let space = find("Coords").get_reference("ColorSpace").unwrap();
    assert_eq!(find("BitsPerComponent").get_reference("ColorSpace"), Some(space));
    assert_eq!(find("Group").get_dictionary("Group").unwrap().get_reference("CS"), Some(space));
    let catalog = all.iter().find(|(_, d)| d.has_type("Catalog")).unwrap().1.clone();
    assert_eq!(catalog.get_array("OutputIntents").unwrap().len(), 1);
}

#[test]
fn images_in_color_spaces() {
    let mut doc = DocumentBuilder::new();
    let spot = ColorSpace::spot("Gold", ColorSpace::lab(WHITE_D50), &[60.0, 5.0, 50.0]).unwrap();
    doc.add_image_in(&gray_image(2), &spot).unwrap();
    assert!(doc.add_image_in(&gray_image(2), &ColorSpace::DeviceRgb).is_err(), "component count");
    let palette = ImageSource::Raw(
        Image::new(2, 1, Samples::Indexed { palette: vec![0, 0, 0, 9, 9, 9] }, 8, vec![0, 1]).unwrap(),
    );
    doc.add_image_in(&palette, &ColorSpace::lab(WHITE_D50)).unwrap();
    assert!(doc.add_image_in(&palette, &ColorSpace::DeviceGray).is_err(), "palettes have three components");
    let under = ColorSpace::Pattern(Some(Box::new(ColorSpace::DeviceGray)));
    assert!(doc.add_image_in(&gray_image(1), &under).is_err(), "images do not use Pattern spaces");
}

#[test]
fn functions_are_compressed_streams() {
    let mut doc = DocumentBuilder::new();
    let f = Sampled::from_fn(vec![[0.0, 1.0]], vec![[0.0, 1.0]], vec![256], 8, |x| vec![x[0] * x[0]]).unwrap();
    let f = doc.add_function(&Function::Sampled(f)).unwrap().as_reference().unwrap();
    doc.add_page(page()).unwrap();
    let bytes = doc.finish().unwrap();
    let d = Document::open(&bytes).unwrap();
    let body = d.file().get(f).unwrap().unwrap();
    let data = telchar_document::decode::decode_stream(body.as_stream().unwrap()).unwrap();
    assert_eq!(data.len(), 256);
    assert_eq!((data[0], data[128], data[255]), (0, 64, 255));
}

#[test]
fn page_groups_and_intents() {
    // A page group may give a colour space without being isolated.
    let mut doc = DocumentBuilder::new();
    let intent = doc.create_output_intent(&OutputIntent::srgb().unwrap()).unwrap();
    let mut p = page();
    p.set_group(TransparencyGroup { color_space: Some(ColorSpace::DeviceCmyk), ..TransparencyGroup::default() });
    p.add_output_intent(intent);
    assert!(p.set_entry("Group", Dictionary::new()).is_err() && p.set_entry("OutputIntents", vec![]).is_err());
    doc.add_page(p).unwrap();
    let all = dictionaries(&doc.finish().unwrap());
    let written = &all.iter().find(|(_, d)| d.has_type("Page")).unwrap().1;
    assert_eq!(written.get_dictionary("Group").unwrap().get_name("CS").unwrap(), "DeviceCMYK");
    assert_eq!(written.get_array("OutputIntents").unwrap(), [Object::from(intent)]);

    let mut p = page();
    p.set_group(TransparencyGroup::isolated(ColorSpace::lab(WHITE_D50)));
    assert!(DocumentBuilder::new().add_page(p).is_err(), "Lab is no blending space");
    let mut old = DocumentBuilder::with_version(Version::PDF_1_7);
    let intent = old.create_output_intent(&OutputIntent::srgb().unwrap()).unwrap();
    let mut p = page();
    p.add_output_intent(intent);
    assert!(old.add_page(p).is_err(), "page output intents are new in PDF 2.0");
    let mut doc = DocumentBuilder::new();
    doc.add_output_intent(&OutputIntent::srgb().unwrap()).unwrap();
    doc.set_catalog_entry("OutputIntents", vec![]).unwrap();
    doc.add_page(page()).unwrap();
    assert!(doc.finish().is_err(), "two sources of OutputIntents");
}

#[test]
fn nested_resources() {
    // A soft mask inside a form inside a pattern: every level has its own
    // resources and the file stays consistent.
    let mut doc = DocumentBuilder::new();
    let mut mask = FormBuilder::new(Rect::from_size(10.0, 10.0));
    mask.set_group(TransparencyGroup::isolated(ColorSpace::DeviceGray));
    mask.content().fill_gray(0.5).rect(0.0, 0.0, 10.0, 10.0).fill(FillRule::NonZero);
    let mask = doc.add_form(mask).unwrap();
    let soft_mask = Some(SoftMask::Luminosity { group: mask, backdrop: None, transfer: None });
    let state =
        doc.add_ext_gstate(&ExtGState { soft_mask, black_point_compensation: Some(true), ..ExtGState::default() });
    let state = state.unwrap();
    let mut tile = TilingPattern::colored(Rect::from_size(10.0, 10.0), 10.0, 10.0);
    let gs = tile.resources().add(ResourceKind::ExtGState, state);
    tile.content().graphics_state(&gs).fill_gray(0.0).rect(1.0, 1.0, 5.0, 5.0).fill(FillRule::NonZero);
    let tile = doc.add_tiling_pattern(tile).unwrap();
    let mut p = page();
    let tile = p.resources().add(ResourceKind::Pattern, tile);
    p.content().fill_pattern(&tile).rect(0.0, 0.0, 100.0, 100.0).fill(FillRule::NonZero);
    doc.add_page(p).unwrap();
    let all = dictionaries(&doc.finish().unwrap());
    let gs = &all.iter().find(|(_, d)| d.has_type("ExtGState")).unwrap().1;
    assert_eq!(gs.get_name("UseBlackPtComp").unwrap(), "ON");
    assert_eq!(gs.get_dictionary("SMask").unwrap().get_reference("G"), Some(mask));
}

#[test]
fn state_operators_are_not_allowed_in_paths() {
    let name = Name::from_static("X");
    let operators: [&dyn Fn(&mut ContentBuilder); 3] = [
        &|c| {
            c.fill_gray(0.0);
        },
        &|c| {
            c.graphics_state(&name);
        },
        &|c| {
            c.shade(&name);
        },
    ];
    for op in operators {
        let mut c = ContentBuilder::new();
        op(&mut c);
        assert!(c.finish().is_ok());
        let mut c = ContentBuilder::new();
        c.move_to(0.0, 0.0);
        op(&mut c);
        c.line_to(1.0, 1.0).stroke();
        assert!(c.finish().is_err(), "8.2, Figure 9");
    }
}
