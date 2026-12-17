#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Pictures that follow a page: after every change they have to be the same
//! as if the whole page was painted.

use telchar_document::{
    BlendMode, ColorSpace, Document, DocumentBuilder, ExtGState, FillRule, FontId, FormBuilder, Function, ImageSource,
    Layer, LayerId, LineCap, LineJoin, Matrix, PageBuilder, Rect, ResourceKind, Shading, SoftMask, TilingPattern,
    TransparencyGroup, Type3Font, Type3Glyph,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_fonts::Font;
use telchar_images::{PngColor, encode_png};
use telchar_render::{PixelArea, Preview, RenderFont, RenderOptions, Size, render_page, render_unwritten};
use telchar_syntax::{IndirectBody, Object, ObjectId, Stream, parse_object};

const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
const CFF: &[u8] = include_bytes!("../../../tests/fixtures/fonts/TelcharTestCFF.otf");

/// Random numbers that are the same in every run.
struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % below
    }

    fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.next(10_001) as f64 / 10_000.0
    }
}

struct Parts {
    doc: DocumentBuilder,
    fonts: [FontId; 2],
    images: Vec<ObjectId>,
    layers: [LayerId; 2],
    special: Option<Special>,
}

/// What needs more than opaque colours.
struct Special {
    states: Vec<ObjectId>,
    shadings: Vec<ObjectId>,
    patterns: Vec<ObjectId>,
    forms: Vec<ObjectId>,
    font: FontId,
}

fn special(doc: &mut DocumentBuilder) -> Special {
    let mut state = |state: ExtGState| doc.add_ext_gstate(&state).unwrap();
    let half = state(ExtGState { fill_alpha: Some(0.5), stroke_alpha: Some(0.3), ..ExtGState::default() });
    let multiply = state(ExtGState { blend_mode: Some(BlendMode::Multiply), ..ExtGState::default() });
    let hue = state(ExtGState { blend_mode: Some(BlendMode::Hue), fill_alpha: Some(0.7), ..ExtGState::default() });
    let gradient = || Function::linear(&[1.0, 0.0, 0.0], &[0.0, 0.5, 1.0]);
    let axial = Shading::axial(ColorSpace::DeviceRgb, (50.0, 20.0), (200.0, 90.0), gradient());
    let radial = Shading::radial(ColorSpace::DeviceRgb, (90.0, 90.0, 5.0), (150.0, 80.0, 70.0), gradient());
    let shadings = vec![
        doc.add_shading(&axial).unwrap(),
        doc.add_shading(&radial.clone().with_extend(false, true)).unwrap(),
        doc.add_shading(&radial.with_extend(false, false)).unwrap(),
    ];
    let mut tiles = TilingPattern::colored(Rect::from_size(9.0, 7.0), 11.3, 7.0);
    tiles.set_matrix(Matrix::rotate(0.3));
    let name = tiles.resources().add(ResourceKind::ExtGState, half);
    tiles.content().fill_rgb(0.0, 0.6, 0.0).ellipse(4.0, 3.0, 4.0, 3.0).fill(FillRule::NonZero);
    tiles.content().graphics_state(&name).rect(3.0, 1.0, 6.0, 5.0).fill(FillRule::NonZero);
    let patterns = vec![doc.add_tiling_pattern(tiles).unwrap(), doc.add_shading_pattern(&axial, None).unwrap()];
    let groups = [
        TransparencyGroup::default(),
        TransparencyGroup { knockout: true, ..TransparencyGroup::default() },
        TransparencyGroup::isolated(ColorSpace::DeviceRgb),
        TransparencyGroup::isolated(ColorSpace::DeviceCmyk),
    ];
    let forms: Vec<ObjectId> = groups
        .into_iter()
        .map(|group| {
            let mut form = FormBuilder::new(Rect::from_size(120.0, 90.0));
            form.set_group(group);
            let [multiply, half] = [multiply, half].map(|id| form.resources().add(ResourceKind::ExtGState, id));
            let content = form.content();
            content.fill_rgb(0.9, 0.7, 0.2).rect(5.0, 5.0, 70.0, 60.0).fill(FillRule::NonZero);
            content.graphics_state(&multiply).fill_rgb(0.2, 0.7, 0.9).ellipse(60.0, 50.0, 40.0, 30.0);
            content.fill(FillRule::NonZero).graphics_state(&half).line_width(9.0);
            content.rect(40.0, 10.0, 60.0, 50.0).fill_stroke(FillRule::NonZero);
            doc.add_form(form).unwrap()
        })
        .collect();
    let mut states = vec![half, multiply, hue];
    let masks = [
        SoftMask::Alpha { group: forms[2], transfer: None },
        SoftMask::Luminosity { group: forms[2], backdrop: Some(vec![0.5, 0.5, 0.5]), transfer: None },
    ];
    for mask in masks {
        states.push(doc.add_ext_gstate(&ExtGState { soft_mask: Some(mask), ..ExtGState::default() }).unwrap());
    }
    let mut font = Type3Font::new("Squares", 1000.0);
    let mut glyph = Type3Glyph::uncolored(800.0, Rect::from_size(700.0, 700.0));
    glyph.content().rect(0.0, 0.0, 700.0, 700.0).fill(FillRule::NonZero);
    font.add_glyph('A', glyph).unwrap();
    let mut glyph = Type3Glyph::colored(800.0, Rect::from_size(700.0, 700.0));
    glyph.content().fill_rgb(0.5, 0.0, 0.5).ellipse(350.0, 350.0, 350.0, 300.0).fill(FillRule::NonZero);
    font.add_glyph('B', glyph).unwrap();
    Special { states, shadings, patterns, forms, font: doc.add_type3_font(font).unwrap() }
}

/// Like [`draw`], with shadings, patterns, groups and Type 3 glyphs.
fn draw_special(parts: &mut Parts, page: &mut PageBuilder, r: &mut Random, [x, y, width, height]: [f64; 4]) {
    let special = parts.special.as_ref().unwrap();
    match r.next(5) {
        0 => {
            let name = page.resources().add(ResourceKind::Shading, special.shadings[r.next(special.shadings.len())]);
            page.content().rect(x, y, width, height).clip(FillRule::NonZero).end_path().shade(&name);
        }
        1 | 2 => {
            let name = page.resources().add(ResourceKind::Pattern, special.patterns[r.next(special.patterns.len())]);
            page.content().fill_pattern(&name).stroke_pattern(&name).rect(x, y, width, height);
            page.content().fill_stroke(FillRule::NonZero);
        }
        3 => {
            let name = page.add_xobject(special.forms[r.next(special.forms.len())]);
            page.content().transform(Matrix::translate(x, y)).draw_xobject(&name);
        }
        _ => {
            let font = special.font;
            page.draw_text(&mut parts.doc, font, r.between(5.0, 40.0), x, y, "ABBA").unwrap();
        }
    }
}

fn image(doc: &mut DocumentBuilder, random: &mut Random) -> ObjectId {
    let (width, height) = (1 + random.next(30) as u32, 1 + random.next(30) as u32);
    let pixels: Vec<u8> = (0..width * height * 4).map(|_| random.next(256) as u8).collect();
    let png = encode_png(width, height, PngColor::Rgba, &pixels, None).unwrap();
    doc.add_image(&ImageSource::from_bytes(&png).unwrap()).unwrap()
}

fn parts(random: &mut Random) -> Parts {
    let mut doc = DocumentBuilder::new();
    let fonts = [doc.add_font(INTER).unwrap(), doc.add_font(CFF).unwrap()];
    let layers = [doc.add_layer(Layer::new("Shown")).unwrap(), doc.add_layer(Layer::new("Hidden").hidden()).unwrap()];
    let images = (0..3).map(|_| image(&mut doc, random)).collect();
    Parts { doc, fonts, images, layers, special: None }
}

/// Something on the page; the number decides what it is and where.
fn draw(parts: &mut Parts, page: &mut PageBuilder, seed: u64) {
    let r = &mut Random(seed);
    let (x, y) = (r.between(-20.0, 310.0), r.between(-20.0, 210.0));
    let (width, height) = (r.between(0.0, 90.0), r.between(0.0, 60.0));
    let color = [r.between(0.0, 1.0), r.between(0.0, 1.0), r.between(0.0, 1.0)];
    let content = page.content().save();
    content.fill_rgb(color[0], color[1], color[2]).stroke_rgb(color[2], color[0], color[1]);
    let clips = r.next(4);
    if clips == 1 {
        content.rect(x, y, width, height * 0.5).clip(FillRule::NonZero).end_path();
    }
    if clips >= 2 {
        for _ in 1..clips {
            content.ellipse(x + r.between(0.0, 30.0), y, width, height).clip(FillRule::EvenOdd).end_path();
        }
    }
    match r.next(3) {
        0 => {
            let turned = Matrix::translate(-x, -y).then(&Matrix::rotate(r.between(0.0, 6.0)));
            content.transform(turned.then(&Matrix::translate(x, y)));
        }
        1 => {
            content.transform(Matrix {
                a: 1.0,
                b: 0.0,
                c: r.between(-1.0, 1.0),
                d: r.between(0.2, 2.0),
                e: 0.0,
                f: 0.0,
            });
        }
        _ => {}
    }
    let joins = [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel];
    let caps = [LineCap::Butt, LineCap::Round, LineCap::ProjectingSquare];
    content.line_width([0.0, 0.1, 1.0, 7.0][r.next(4)]).line_join(joins[r.next(3)]).line_cap(caps[r.next(3)]);
    if r.next(3) == 0 {
        content.dash(&[r.between(0.5, 9.0), r.between(0.5, 4.0)], 1.0);
    }
    if let Some(special) = &parts.special
        && r.next(2) == 0
    {
        let name = page.resources().add(ResourceKind::ExtGState, special.states[r.next(special.states.len())]);
        page.content().graphics_state(&name);
    }
    if parts.special.is_some() && r.next(2) == 0 {
        draw_special(parts, page, r, [x, y, width, height]);
        page.content().restore();
        return;
    }
    let content = page.content();
    match r.next(8) {
        0 => {
            content.rect(x, y, width, height).fill(FillRule::NonZero);
        }
        1 => {
            content.ellipse(x, y, width, height).fill_stroke(FillRule::EvenOdd);
        }
        2 => {
            // With corners that are so sharp that they go far outside.
            content.move_to(x, y).line_to(x + width, y + 3.0).line_to(x, y + 6.0).curve_to(x, y, x, 99.0, width, y);
            content.stroke();
        }
        3 | 4 => {
            let font = r.next(2);
            let characters: Vec<char> = if font == 0 { "Größe fi Ωx".chars().collect() } else { vec!['A', 'B'] };
            let text: String = (0..1 + r.next(12)).map(|_| characters[r.next(characters.len())]).collect();
            page.draw_text(&mut parts.doc, parts.fonts[font], r.between(3.0, 40.0), x, y, &text).unwrap();
        }
        5 | 6 => {
            let image = parts.images[r.next(parts.images.len())];
            page.draw_image(image, x, y, width, height);
        }
        _ => {
            page.begin_layer(parts.layers[r.next(2)]).content().rect(x, y, width, height).fill(FillRule::NonZero);
            page.end_layer();
        }
    }
    page.content().restore();
}

fn page(parts: &mut Parts, seeds: &[u64]) -> PageBuilder {
    let mut page = PageBuilder::new(Rect::from_size(300.0, 200.0));
    seeds.iter().for_each(|&seed| draw(parts, &mut page, seed));
    page
}

fn change(seeds: &mut Vec<u64>, random: &mut Random) {
    let new = 1 + random.next(1 << 30) as u64;
    let at = random.next(seeds.len() + 1);
    match random.next(5) {
        0 => seeds.insert(at, new),
        1 if at < seeds.len() && seeds.len() > 1 => drop(seeds.remove(at)),
        2 if at + 1 < seeds.len() => seeds.swap(at, at + 1),
        3 => {}
        _ if at < seeds.len() => seeds[at] = new,
        _ => seeds.push(new),
    }
}

/// Whether all pixels outside of the areas are the same.
fn is_same_outside(before: &[u8], after: &[u8], width: u32, areas: &[PixelArea]) -> bool {
    let is_inside =
        |x, y| areas.iter().any(|a| (a.x..a.x + a.width).contains(&x) && (a.y..a.y + a.height).contains(&y));
    let pairs = before.as_chunks::<4>().0.iter().zip(after.as_chunks::<4>().0);
    (0..).zip(pairs).all(|(i, (old, new)): (u32, _)| old == new || is_inside(i % width, i / width))
}

#[test]
fn changes_give_the_same_pixels_as_painting_everything() {
    follow(&mut Random(0x5EED_CAFE), 12, false);
}

#[test]
fn changes_with_transparency() {
    follow(&mut Random(0x00C0_FFEE), 6, true);
}

fn follow(random: &mut Random, rounds: usize, is_special: bool) {
    let (mut partly, mut changed) = (0, 0);
    for round in 0..rounds {
        let mut parts = parts(random);
        parts.special = is_special.then(|| special(&mut parts.doc));
        let options = RenderOptions {
            size: Size::Dpi([50.0, 96.0, 144.0][round % 3]),
            rotate: [0, 90, 180][random.next(3)],
            background: [[255; 4], [0; 4], [200, 100, 0, 128]][random.next(3)],
            ..RenderOptions::default()
        };
        let mut preview = Preview::new(options.clone());
        let mut seeds: Vec<u64> = (0..random.next(40)).map(|_| 1 + random.next(1 << 30) as u64).collect();
        for step in 0..25 {
            let page = page(&mut parts, &seeds);
            let before = preview.picture().pixels.clone();
            let areas = preview.draw_unwritten(&parts.doc, &page).unwrap();
            let expected = render_unwritten(&parts.doc, &page, &options).unwrap();
            assert!(expected.warnings.is_empty(), "{:?}", expected.warnings);
            assert!(*preview.picture() == expected, "round {round}, step {step}: {seeds:?}, {areas:?}");
            if step > 0 {
                assert!(is_same_outside(&before, &expected.pixels, expected.width, &areas), "{round}, {step}");
                let painted: u64 = areas.iter().map(|a| u64::from(a.width) * u64::from(a.height)).sum();
                changed += u32::from(painted > 0);
                partly += u32::from(painted > 0 && painted < u64::from(expected.width * expected.height) / 2);
            }
            // Further objects, and other things at the same time.
            if random.next(8) == 0 {
                let new = image(&mut parts.doc, random);
                parts.images.push(new);
            }
            (0..1 + random.next(2)).for_each(|_| change(&mut seeds, random));
        }
    }
    assert!(changed > rounds as u32 * 9 && partly * 2 > changed, "{partly} of {changed}");
}

#[test]
fn nothing_is_painted_without_a_change() {
    let random = &mut Random(77);
    let mut parts = parts(random);
    let seeds: Vec<u64> = (1..40).collect();
    let mut preview = Preview::new(RenderOptions::default());
    assert_eq!((preview.picture().width, preview.picture().pixels.len()), (0, 0));
    let first = page(&mut parts, &seeds);
    let all = preview.draw_unwritten(&parts.doc, &first).unwrap();
    assert_eq!(all, [PixelArea { x: 0, y: 0, width: 400, height: 267 }]);
    assert_eq!(preview.picture().part(all[0]), preview.picture().pixels);
    assert_eq!(preview.draw_unwritten(&parts.doc, &first).unwrap(), []);
    // Nor when the page is made again.
    let again = page(&mut parts, &seeds);
    assert_eq!(preview.draw_unwritten(&parts.doc, &again).unwrap(), []);
    assert!(format!("{preview:?}").contains("400"));
}

#[test]
fn other_options_and_sizes() {
    let random = &mut Random(5);
    let mut parts = parts(random);
    let page = page(&mut parts, &(1..30).collect::<Vec<u64>>());
    let mut preview = Preview::new(RenderOptions::default());
    for options in [
        RenderOptions { size: Size::Dpi(30.0), ..RenderOptions::default() },
        RenderOptions { size: Size::Dpi(30.0), background: [0; 4], ..RenderOptions::default() },
        RenderOptions { size: Size::Dpi(200.0), ..RenderOptions::default() },
        RenderOptions { size: Size::Dpi(200.0), rotate: 90, ..RenderOptions::default() },
    ] {
        preview.set_options(options.clone());
        assert_eq!(preview.draw_unwritten(&parts.doc, &page).unwrap().len(), 1);
        assert!(*preview.picture() == render_unwritten(&parts.doc, &page, &options).unwrap());
    }
    let small = PageBuilder::new(Rect::from_size(30.0, 20.0));
    let areas = preview.draw_unwritten(&parts.doc, &small).unwrap();
    assert_eq!(areas, [PixelArea { x: 0, y: 0, width: preview.picture().width, height: preview.picture().height }]);
}

#[test]
fn an_error_changes_nothing() {
    let mut parts = parts(&mut Random(5));
    let first = page(&mut parts, &[3, 4, 5]);
    let mut preview = Preview::new(RenderOptions::default());
    preview.draw_unwritten(&parts.doc, &first).unwrap();
    let before = preview.picture().clone();
    let mut broken = page(&mut parts, &[3]);
    broken.content().save();
    assert!(preview.draw_unwritten(&parts.doc, &broken).is_err());
    preview.set_options(RenderOptions { max_pixels: 10, ..RenderOptions::default() });
    assert!(preview.draw_unwritten(&parts.doc, &first).is_err());
    assert!(*preview.picture() == before);
    preview.set_options(RenderOptions::default());
    preview.draw_unwritten(&parts.doc, &first).unwrap();
    assert!(*preview.picture() == before);
}

#[test]
fn incomplete_pictures_are_painted_again() {
    let doc = DocumentBuilder::new();
    let page = |count: usize| {
        let mut page = PageBuilder::new(Rect::from_size(300.0, 200.0));
        for _ in 0..count {
            page.content().rect(0.0, 0.0, 300.0, 200.0).fill(FillRule::NonZero);
        }
        page
    };
    let options = RenderOptions { max_work: 1_000_000, ..RenderOptions::default() };
    let mut preview = Preview::new(options);
    preview.draw_unwritten(&doc, &page(50)).unwrap();
    assert_eq!(preview.picture().warnings.len(), 1);
    assert_eq!(preview.draw_unwritten(&doc, &page(50)).unwrap().len(), 1);
    preview.draw_unwritten(&doc, &page(1)).unwrap();
    assert!(preview.picture().warnings.is_empty());
    assert_eq!(preview.draw_unwritten(&doc, &page(1)).unwrap(), []);
}

/// One preview for the pages of several files, whose objects have the same
/// numbers.
#[test]
fn pages_of_files() {
    let random = &mut Random(99);
    let files: Vec<Vec<u8>> = (0..3u64)
        .map(|i| {
            let mut parts = parts(random);
            for seeds in [[1 + i, 20, 31, 4], [1 + i, 20, 32, 4]] {
                let page = page(&mut parts, &seeds);
                parts.doc.add_page(page).unwrap();
            }
            parts.doc.finish().unwrap()
        })
        .collect();
    let options = RenderOptions::default();
    let mut preview = Preview::new(options.clone());
    for bytes in files.iter().chain(files.iter().rev()) {
        let doc = Document::open(bytes).unwrap();
        for page in doc.pages().unwrap().iter().chain(doc.pages().unwrap().iter()) {
            preview.draw_page(&doc, page).unwrap();
            assert!(*preview.picture() == render_page(&doc, page, &options).unwrap());
        }
    }
}

/// A file with a page of 80 x 80 units.
fn file(content: &[u8]) -> Vec<u8> {
    let mut out = FileWriter::new(Version { major: 2, minor: 0 });
    let dictionary = |source: &str| parse_object(source.as_bytes()).unwrap();
    let root = out.add(dictionary("<</Type/Catalog/Pages 2 0 R>>"));
    out.add(dictionary("<</Type/Pages/Kids[3 0 R]/Count 1>>"));
    let resources = "/Resources<</Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>\
                     /ExtGState<</A<</ca 0.5>>/B<</ca 0.6>>/S<</SA true>>/T<</SA false>>>>>>";
    out.add(dictionary(&format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 80 80]/Contents 4 0 R{resources}>>")));
    let Object::Dictionary(empty) = dictionary("<<>>") else { panic!() };
    out.add(IndirectBody::from(Stream::new(empty, content.to_vec())));
    out.write(&TrailerInfo { root, info: None }).unwrap()
}

fn draw_file(preview: &mut Preview, options: &RenderOptions, content: &[u8]) -> Vec<PixelArea> {
    let bytes = file(content);
    let doc = Document::open(&bytes).unwrap();
    let page = &doc.pages().unwrap()[0];
    let areas = preview.draw_page(&doc, page).unwrap();
    let expected = render_page(&doc, page, options).unwrap();
    assert!(*preview.picture() == expected, "{}", String::from_utf8_lossy(content));
    areas
}

/// Two pages that differ in only one thing.
#[test]
fn every_property_counts() {
    let options = RenderOptions::default();
    let stencil = |data: &str| format!("30 0 0 30 10 10 cm BI /W 8 /H 1 /IM true ID {data} EI");
    let stencils = [stencil("3"), stencil("U")];
    for [one, other] in [
        ["0 0 40 40 re W n 0 0 80 80 re f", "0 0 40 42 re W n 0 0 80 80 re f"],
        ["9 9 50 50 re 20 20 9 9 re W n 0 0 80 80 re f", "9 9 50 50 re 20 20 9 9 re W* n 0 0 80 80 re f"],
        ["0 0 40 40 re W n 0 0 80 80 re W n 0 0 80 80 re f", "0 0 80 80 re W n 0 0 80 80 re f"],
        ["9 9 50 50 re 20 20 9 9 re f", "9 9 50 50 re 20 20 9 9 re f*"],
        ["9 9 m 60 20 l 9 60 l f", "9 9 m 60 20 9 60 9 60 c f"],
        ["1 0 0 rg 9 9 50 50 re f", "1 0.1 0 rg 9 9 50 50 re f"],
        ["/A gs 9 9 50 50 re f", "/B gs 9 9 50 50 re f"],
        ["1 0 0 1 0 0 cm 9 9 50 50 re f", "1 0 0 1 0 1 cm 9 9 50 50 re f"],
        ["1 0 0 rg 9 9 50 50 re f 0 g 20 20 50 50 re f", "0 g 20 20 50 50 re f 1 0 0 rg 9 9 50 50 re f"],
        ["9 9 50 50 re f 9 9 50 50 re f", "9 9 50 50 re f"],
        ["4 w 9 40 m 60 40 l S", "5 w 9 40 m 60 40 l S"],
        ["9 w 9 40 m 60 40 l S", "9 w 1 J 9 40 m 60 40 l S"],
        ["9 w 20 20 m 60 40 l 20 60 l S", "9 w 1 j 20 20 m 60 40 l 20 60 l S"],
        ["9 w 10 M 20 20 m 60 40 l 20 60 l S", "9 w 1 M 20 20 m 60 40 l 20 60 l S"],
        ["9 w [9 3] 0 d 9 40 m 60 40 l S", "9 w [9 4] 0 d 9 40 m 60 40 l S"],
        ["9 w [9 3] 0 d 9 40 m 60 40 l S", "9 w [9 3] 2 d 9 40 m 60 40 l S"],
        ["/S gs 0.1 w 9 40.2 m 60 40.2 l S", "/T gs 0.1 w 9 40.2 m 60 40.2 l S"],
        ["9 9 m 60 20 l 60 60 l S", "9 9 m 60 20 l 60 60 l s"],
        // The tip is far outside of the points.
        ["12 w 40 M 10 10 m 30 13 l 10 16 l S", "1 0 0 RG 12 w 40 M 10 10 m 30 13 l 10 16 l S"],
        [
            "12 w 2 J 0.7 0.7 -0.7 0.7 40 0 cm 20 20 m 40 20 l S",
            "1 0 0 RG 12 w 2 J 0.7 0.7 -0.7 0.7 40 0 cm 20 20 m 40 20 l S",
        ],
        [&stencils[0], &stencils[1]],
    ] {
        let mut preview = Preview::new(options.clone());
        for content in [one, other, one] {
            let areas = draw_file(&mut preview, &options, content.as_bytes());
            assert!(!areas.is_empty(), "{one} / {other}");
        }
    }
}

/// Inline images have no number, and fonts that are not embedded depend on the
/// options.
#[test]
fn content_without_objects() {
    let image = |sample: u8, x: u8| {
        let mut out = format!("BT /F 9 Tf 5 60 Td (Hi) Tj ET q 30 0 0 30 {x} 5 cm BI /W 1 /H 1 /BPC 8 /CS /G ID ");
        out.push(char::from(sample));
        (out + " EI Q").into_bytes()
    };
    let mut preview = Preview::new(RenderOptions::default());
    let options = RenderOptions::default();
    draw_file(&mut preview, &options, &image(b'A', 5));
    assert_eq!(draw_file(&mut preview, &options, &image(b'A', 5)), []);
    assert!(!draw_file(&mut preview, &options, &image(b'z', 5)).is_empty());
    assert!(!draw_file(&mut preview, &options, &image(b'z', 6)).is_empty());
    let fonts = vec![RenderFont { name: None, font: Font::parse(INTER).unwrap() }];
    let options = RenderOptions { fonts, ..options };
    preview.set_options(options.clone());
    assert!(!draw_file(&mut preview, &options, &image(b'z', 6)).is_empty());
}

/// An editor begins with a font that has no text yet.
#[test]
fn fonts_without_text() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(INTER).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(30.0, 20.0));
    page.draw_text(&mut doc, font, 10.0, 5.0, 5.0, "").unwrap();
    let options = RenderOptions::default();
    let picture = render_unwritten(&doc, &page, &options).unwrap();
    assert!(picture.warnings.is_empty(), "{:?}", picture.warnings);
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert!(render_page(&doc, &doc.pages().unwrap()[0], &options).unwrap() == picture);
}
