//! Generates `examples/output/color.pdf` with three pages on a 100 unit grid:
//!
//! 1. colour spaces: ICCBased, CalRGB, CalGray, Lab, Indexed, Separation,
//!    DeviceN, default colour spaces, and images in such spaces;
//! 2. tiling patterns and shadings of types 1 and 4 to 7, with sampled and
//!    calculator functions;
//! 3. transparency groups and soft masks.
//!
//! `tools/verify_color.py` checks the rendered pixels.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    BlendMode, ColorSpace, DeviceN, DeviceNAttributes, DocumentBuilder, ExtGState, FillRule, FormBuilder, Function,
    IccProfile, ImageSource, Matrix, MeshEdge, MeshVertex, NamedColorSpace, OutputIntent, PageBuilder, Patch, Rect,
    ResourceKind, Sampled, Shading, SoftMask, TilingPattern, ToneCurve, TransparencyGroup, WHITE_D50, WHITE_D65,
};
use telchar::images::{ColorSpace as Samples, Image};
use telchar::syntax::{Name, ObjectId};

const UNIT: [f64; 2] = [0.0, 1.0];

/// An 80 x 80 square in the grid cell (column, row), counted from the lower left.
fn cell(column: u32, row: u32) -> Rect {
    let (x, y) = (f64::from(column) * 100.0 + 10.0, f64::from(row) * 100.0 + 10.0);
    Rect::new(x, y, x + 80.0, y + 80.0)
}

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(400.0, 400.0))
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    doc.add_output_intent(&OutputIntent::srgb()?)?;
    let spaces = color_spaces(&mut doc)?;
    doc.add_page(spaces)?;
    let patterns = patterns_and_shadings(&mut doc)?;
    doc.add_page(patterns)?;
    let transparency = transparency(&mut doc)?;
    doc.add_page(transparency)?;
    let bytes = doc.finish()?;
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/output/color.pdf");
    std::fs::write(&out, &bytes)?;
    println!("wrote {} ({} bytes)", out.display(), bytes.len());
    Ok(())
}

fn color_spaces(doc: &mut DocumentBuilder) -> telchar::Result<PageBuilder> {
    let mut page = page();
    let paint = |page: &mut PageBuilder, space: &NamedColorSpace, color: &[f64], area: Rect| {
        page.content().fill_color_space(space).fill_color(color).rectangle(area).fill(FillRule::NonZero);
    };
    let srgb = ColorSpace::srgb()?;
    // The sRGB primaries and D65 white with a plain gamma of 2.2.
    let cal_rgb = ColorSpace::CalRgb {
        white_point: WHITE_D65,
        black_point: [0.0; 3],
        gamma: [2.2; 3],
        matrix: [0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505],
    };
    let palette = ColorSpace::Indexed { base: Box::new(srgb.clone()), lookup: vec![0, 0, 0, 0xB5, 0x73, 0x42] };
    let spot = ColorSpace::spot("Telchar Orange", ColorSpace::lab(WHITE_D50), &[55.0, 35.0, 35.0])?;
    let name = |s: &str| Name::new(s);
    let duotone = ColorSpace::DeviceN(Box::new(DeviceN {
        names: vec![name("Black")?, name("Telchar Orange")?],
        alternate: ColorSpace::DeviceRgb,
        // Both inks remove light: orange leaves (1, 0.5, 0).
        tint: Function::calculator(
            &[UNIT; 2],
            &[UNIT; 3],
            "{ % black orange -> red green blue
               exch 1 exch sub exch                  % paper orange
               1 index                               % red
               2 index 2 index 0.5 mul 1 exch sub mul % green
               4 2 roll 1 exch sub mul               % blue
             }",
        )?,
        // PDF/A requires a description of every spot colour used.
        attributes: Some(DeviceNAttributes { colorants: vec![spot.clone()], ..DeviceNAttributes::default() }),
    }));

    // Bottom row: the CIE-based spaces.
    for (i, (space, color)) in [
        (&srgb, vec![0.2, 0.6, 0.9]),
        (&cal_rgb, vec![0.2, 0.6, 0.9]),
        (&ColorSpace::lab(WHITE_D50), vec![60.0, 40.0, -30.0]),
        (&ColorSpace::cal_gray(WHITE_D65, 2.2), vec![0.5]),
    ]
    .into_iter()
    .enumerate()
    {
        let space = doc.add_color_space(space)?;
        let space = page.resources().add_color_space(&space);
        paint(&mut page, &space, &color, cell(i as u32, 0));
    }

    // Second row: the special colour spaces.
    for (i, (space, color)) in
        [(&palette, vec![1.0]), (&spot, vec![1.0]), (&spot, vec![0.5]), (&duotone, vec![0.25, 1.0])]
            .into_iter()
            .enumerate()
    {
        let space = doc.add_color_space(space)?;
        let space = page.resources().add_color_space(&space);
        paint(&mut page, &space, &color, cell(i as u32, 1));
    }

    // Third row: in this profile the red and blue primaries are exchanged,
    // which shows whether it is used: for an image, a palette image and, as
    // DefaultRGB, for the operator rg.
    let swapped = ColorSpace::IccBased(IccProfile::rgb(
        "sRGB with red and blue exchanged",
        (0.3127, 0.3290),
        [(0.15, 0.06), (0.30, 0.60), (0.64, 0.33)],
        ToneCurve::Srgb,
    )?);
    let image = |color: Samples, data: Vec<u8>| {
        ImageSource::Raw(Image {
            width: 2,
            height: 1,
            bits: 8,
            color,
            data,
            alpha: None,
            alpha_bits: 8,
            color_key: None,
            icc_profile: None,
            color_chunks: Default::default(),
        })
    };
    let at = |r: Rect| (r.llx, r.lly, r.width(), r.height());
    let rgb = doc.add_image_in(&image(Samples::Rgb, vec![255, 0, 0, 0, 255, 0]), &swapped)?;
    let (x, y, w, h) = at(cell(0, 2));
    page.draw_image(rgb, x, y, w, h);
    let indexed = image(Samples::Indexed { palette: vec![0, 0, 255, 0, 255, 0] }, vec![0, 1]);
    let indexed = doc.add_image_in(&indexed, &swapped)?;
    let (x, y, w, h) = at(cell(1, 2));
    page.draw_image(indexed, x, y, w, h);
    let tints = doc.add_image_in(&image(Samples::Gray, vec![255, 0]), &spot)?;
    let (x, y, w, h) = at(cell(2, 2));
    page.draw_image(tints, x, y, w, h);
    let mut form = FormBuilder::new(cell(3, 2));
    let default = doc.add_color_space(&swapped)?;
    form.resources().set_default_color_space(&default)?;
    form.content().fill_rgb(1.0, 0.0, 0.0).rectangle(cell(3, 2)).fill(FillRule::NonZero);
    let form = doc.add_form(form)?;
    let form = page.add_xobject(form);
    page.content().draw_xobject(&form);
    Ok(page)
}

/// A straight-edged Coons patch; `corners` run around the boundary.
fn quad(corners: [(f64, f64); 4], colors: [&[f64]; 4]) -> Patch {
    let mut points = Vec::new();
    for i in 0..4 {
        points.extend(side(corners[i], corners[(i + 1) % 4]));
    }
    Patch::new(&points, colors)
}

/// The start of a straight Bézier curve and its two inner control points.
fn side(a: (f64, f64), b: (f64, f64)) -> [(f64, f64); 3] {
    let at = |t: f64| (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
    [a, at(1.0 / 3.0), at(2.0 / 3.0)]
}

fn patterns_and_shadings(doc: &mut DocumentBuilder) -> telchar::Result<PageBuilder> {
    let mut page = page();
    let rgb = ColorSpace::DeviceRgb;

    // A coloured pattern: 20 x 20 cells with a red and a green square.
    let mut tiles = TilingPattern::colored(Rect::from_size(20.0, 20.0), 20.0, 20.0);
    tiles.set_matrix(Matrix::translate(10.0, 10.0));
    tiles.content().fill_rgb(1.0, 0.0, 0.0).rect(0.0, 0.0, 10.0, 10.0).fill(FillRule::NonZero);
    tiles.content().fill_rgb(0.0, 0.6, 0.0).rect(10.0, 10.0, 10.0, 10.0).fill(FillRule::NonZero);
    let tiles = doc.add_tiling_pattern(tiles)?;
    let tiles = page.resources().add(ResourceKind::Pattern, tiles);
    page.content().fill_pattern(&tiles).rectangle(cell(0, 0)).fill(FillRule::NonZero);

    // An uncoloured pattern used in two colours.
    let mut dots = TilingPattern::uncolored(Rect::from_size(20.0, 20.0), 20.0, 20.0);
    dots.set_matrix(Matrix::translate(10.0, 10.0));
    dots.content().ellipse(10.0, 10.0, 8.0, 8.0).fill(FillRule::NonZero);
    let dots = doc.add_tiling_pattern(dots)?;
    let dots = page.resources().add(ResourceKind::Pattern, dots);
    let colored_by = doc.add_color_space(&ColorSpace::Pattern(Some(Box::new(rgb.clone()))))?;
    let colored_by = page.resources().add_color_space(&colored_by);
    let Rect { llx: x, lly: y, .. } = cell(1, 0);
    let c = page.content();
    c.fill_uncolored_pattern(&colored_by, &[0.8, 0.0, 0.4], &dots).rect(x, y, 40.0, 80.0).fill(FillRule::NonZero);
    c.fill_uncolored_pattern(&colored_by, &[0.0, 0.4, 0.8], &dots)
        .rect(x + 40.0, y, 40.0, 80.0)
        .fill(FillRule::NonZero);

    // Shadings painted with sh, clipped to their cell.
    let shade = |page: &mut PageBuilder, id: ObjectId, area: Rect| {
        let sh = page.resources().add(ResourceKind::Shading, id);
        page.content().save().rectangle(area).clip(FillRule::NonZero).end_path().shade(&sh).restore();
    };
    let place = |r: Rect| Matrix::scale(r.width(), r.height()).then(&Matrix::translate(r.llx, r.lly));

    // Type 1 with a calculator function: red = x, green = y, blue = 1 - x.
    let f = Function::calculator(&[UNIT; 2], &[UNIT; 3], "{ exch dup 3 1 roll 1 exch sub }")?;
    let id = doc.add_shading(&Shading::function_based(rgb.clone(), Some(place(cell(2, 0))), f))?;
    shade(&mut page, id, cell(2, 0));
    // Type 1 with a sampled function of two inputs: gray = x * y.
    let f = Function::Sampled(Sampled::from_fn(vec![UNIT; 2], vec![UNIT], vec![9, 9], 16, |x| vec![x[0] * x[1]])?);
    let id = doc.add_shading(&Shading::function_based(ColorSpace::DeviceGray, Some(place(cell(3, 0))), f))?;
    shade(&mut page, id, cell(3, 0));

    // Type 4: a square of two triangles sharing the diagonal.
    let Rect { llx: x, lly: y, urx, ury } = cell(0, 1);
    let (red, green, blue, white): (&[f64], &[f64], &[f64], &[f64]) =
        (&[1.0, 0.0, 0.0], &[0.0, 1.0, 0.0], &[0.0, 0.0, 1.0], &[1.0, 1.0, 1.0]);
    let id = doc.add_shading(&Shading::triangles(
        rgb.clone(),
        vec![
            MeshVertex::new(x, y, red),
            MeshVertex::new(urx, y, green),
            MeshVertex::new(x, ury, blue),
            MeshVertex::connected(MeshEdge::First, urx, ury, white),
        ],
    ))?;
    shade(&mut page, id, cell(0, 1));

    // Type 5: 3 x 2 vertices whose parameter runs through a gradient.
    let Rect { llx: x, lly: y, .. } = cell(1, 1);
    let vertices = (0..6)
        .map(|i| MeshVertex::new(x + 40.0 * f64::from(i % 3), y + 80.0 * f64::from(i / 3), &[f64::from(i % 3) / 2.0]))
        .collect();
    let gradient = Function::gradient(&[
        (0.0, red.to_vec()),
        (0.25, white.to_vec()),
        (0.75, blue.to_vec()),
        (1.0, green.to_vec()),
    ])?;
    let id = doc.add_shading(&Shading::lattice(rgb.clone(), 3, vertices).with_mesh_function(gradient))?;
    shade(&mut page, id, cell(1, 1));

    // Type 6: a square patch and three connected ones, one for each flag:
    // above (1), and from there to the right (2) and down again (2).
    let Rect { llx: x, lly: y, .. } = cell(2, 1);
    let p = |i: f64, j: f64| (x + 40.0 * i, y + 40.0 * j);
    let connected = |edge, [b, c, d, a]: [(f64, f64); 4], colors| {
        let mut points = side(b, c)[1..].to_vec();
        points.extend(side(c, d));
        points.extend(side(d, a));
        Patch::connected(edge, &points, colors)
    };
    let id = doc.add_shading(&Shading::coons(
        rgb.clone(),
        vec![
            quad([p(0.0, 0.0), p(0.0, 1.0), p(1.0, 1.0), p(1.0, 0.0)], [red, green, blue, white]),
            // Its first edge is the top (0,1)-(1,1) of the square.
            connected(MeshEdge::First, [p(1.0, 1.0), p(1.0, 2.0), p(0.0, 2.0), p(0.0, 1.0)], [red, white]),
            // The edge (1,1)-(1,2) is the previous patch's side from corner 2 to 3.
            connected(MeshEdge::First, [p(1.0, 2.0), p(2.0, 2.0), p(2.0, 1.0), p(1.0, 1.0)], [green, red]),
            // The edge (2,1)-(1,1) is the side from corner 4 to 1.
            connected(MeshEdge::Third, [p(1.0, 1.0), p(1.0, 0.0), p(2.0, 0.0), p(2.0, 1.0)], [white, green]),
        ],
    ))?;
    shade(&mut page, id, cell(2, 1));

    // Type 7 with its four internal points, as a pattern with a background.
    let r = cell(3, 1);
    let q = |i: f64, j: f64| (r.llx + 10.0 + 20.0 * i, r.lly + 10.0 + 20.0 * j);
    let mut tensor = quad([q(0.0, 0.0), q(0.0, 3.0), q(3.0, 3.0), q(3.0, 0.0)], [red, red, blue, blue]);
    tensor.points.extend([q(1.0, 1.0), q(1.0, 2.0), q(2.0, 2.0), q(2.0, 1.0)]);
    let tensor = Shading::tensor(rgb, vec![tensor]).with_background(&[0.9, 0.9, 0.5]);
    let pattern = doc.add_shading_pattern(&tensor, None)?;
    let pattern = page.resources().add(ResourceKind::Pattern, pattern);
    page.content().fill_pattern(&pattern).rectangle(r).fill(FillRule::NonZero);

    // An axial pattern that does not extend: the background fills the rest.
    let r = cell(0, 3);
    let axial = Shading::axial(
        ColorSpace::DeviceRgb,
        (r.llx + 20.0, 0.0),
        (r.llx + 60.0, 0.0),
        Function::linear(&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]),
    );
    let pattern = doc.add_shading_pattern(&axial.with_extend(false, false).with_background(&[0.0, 0.5, 0.0]), None)?;
    let pattern = page.resources().add(ResourceKind::Pattern, pattern);
    page.content().fill_pattern(&pattern).rectangle(r).fill(FillRule::NonZero);

    // An axial shading in a Lab space from blue to yellow.
    let lab = ColorSpace::lab(WHITE_D50);
    let f = Function::linear(&[50.0, 0.0, -40.0], &[90.0, 0.0, 60.0]);
    let id = doc.add_shading(&Shading::axial(lab, (10.0, 0.0), (390.0, 0.0), f))?;
    shade(&mut page, id, Rect::new(10.0, 210.0, 390.0, 290.0));
    Ok(page)
}

fn transparency(doc: &mut DocumentBuilder) -> telchar::Result<PageBuilder> {
    let mut page = page();
    page.set_group(TransparencyGroup { color_space: Some(ColorSpace::DeviceRgb), ..TransparencyGroup::default() });
    let half = doc.add_ext_gstate(&ExtGState { fill_alpha: Some(0.5), ..ExtGState::default() })?;
    let multiply = doc.add_ext_gstate(&ExtGState { blend_mode: Some(BlendMode::Multiply), ..ExtGState::default() })?;
    let group = |knockout| TransparencyGroup { knockout, ..TransparencyGroup::isolated(ColorSpace::DeviceRgb) };

    // Red and blue overlapping squares in an 80 x 80 form.
    let squares = |doc: &mut DocumentBuilder, g: Option<TransparencyGroup>, state: Option<ObjectId>| {
        let mut f = FormBuilder::new(Rect::from_size(80.0, 80.0));
        if let Some(g) = g {
            f.set_group(g);
        }
        if let Some(s) = state {
            let s = f.resources().add(ResourceKind::ExtGState, s);
            f.content().graphics_state(&s);
        }
        f.content().fill_rgb(1.0, 0.0, 0.0).rect(0.0, 0.0, 50.0, 50.0).fill(FillRule::NonZero);
        f.content().fill_rgb(0.0, 0.0, 1.0).rect(30.0, 30.0, 50.0, 50.0).fill(FillRule::NonZero);
        doc.add_form(f)
    };
    let draw = |page: &mut PageBuilder, form: ObjectId, state: Option<ObjectId>, at: Rect| {
        let form = page.add_xobject(form);
        page.content().save();
        if let Some(s) = state {
            let s = page.resources().add(ResourceKind::ExtGState, s);
            page.content().graphics_state(&s);
        }
        page.content().transform(Matrix::translate(at.llx, at.lly)).draw_xobject(&form).restore();
    };
    // Bottom row: without a group the red shows through; as a group the
    // squares become translucent as a whole; a knockout group does the same
    // for translucent squares, a normal group does not.
    let plain = squares(doc, None, None)?;
    draw(&mut page, plain, Some(half), cell(0, 0));
    let grouped = squares(doc, Some(group(false)), None)?;
    draw(&mut page, grouped, Some(half), cell(1, 0));
    let knockout = squares(doc, Some(group(true)), Some(half))?;
    draw(&mut page, knockout, None, cell(2, 0));
    let normal = squares(doc, Some(group(false)), Some(half))?;
    draw(&mut page, normal, None, cell(3, 0));

    // Second row: cyan multiplied inside a group over yellow. Only the
    // non-isolated group sees the yellow backdrop.
    page.content().fill_rgb(1.0, 1.0, 0.0).rect(10.0, 110.0, 180.0, 80.0).fill(FillRule::NonZero);
    for (i, isolated) in [false, true].into_iter().enumerate() {
        let mut f = FormBuilder::new(Rect::from_size(80.0, 80.0));
        f.set_group(TransparencyGroup { isolated, ..TransparencyGroup::default() });
        let gs = f.resources().add(ResourceKind::ExtGState, multiply);
        f.content().graphics_state(&gs).fill_rgb(0.0, 1.0, 1.0).rect(20.0, 20.0, 40.0, 40.0).fill(FillRule::NonZero);
        let f = doc.add_form(f)?;
        draw(&mut page, f, None, cell(i as u32, 1));
    }

    // A luminosity mask from a gray gradient, and its inverse.
    let mut mask = FormBuilder::new(Rect::new(210.0, 110.0, 390.0, 190.0));
    mask.set_group(TransparencyGroup::isolated(ColorSpace::DeviceGray));
    let ramp = Shading::axial(ColorSpace::DeviceGray, (210.0, 0.0), (390.0, 0.0), Function::linear(&[0.0], &[1.0]));
    let ramp = doc.add_shading(&ramp)?;
    let ramp = mask.resources().add(ResourceKind::Shading, ramp);
    mask.content().shade(&ramp);
    let mask = doc.add_form(mask)?;
    let mut masked = |page: &mut PageBuilder, soft_mask: SoftMask, area: Rect| -> telchar::Result<()> {
        let state = doc.add_ext_gstate(&ExtGState { soft_mask: Some(soft_mask), ..ExtGState::default() })?;
        let state = page.resources().add(ResourceKind::ExtGState, state);
        let c = page.content();
        c.save().graphics_state(&state).fill_gray(0.0).rectangle(area).fill(FillRule::NonZero).restore();
        Ok(())
    };
    let luminosity = |transfer| SoftMask::Luminosity { group: mask, backdrop: Some(vec![0.0]), transfer };
    masked(&mut page, luminosity(None), Rect::new(210.0, 155.0, 390.0, 190.0))?;
    let inverse = Function::calculator(&[UNIT], &[UNIT], "{1 exch sub}")?;
    masked(&mut page, luminosity(Some(inverse)), Rect::new(210.0, 110.0, 390.0, 145.0))?;

    // Third row: an alpha mask made of the translucent squares above; their
    // colours do not matter.
    let mut shape = FormBuilder::new(cell(0, 2));
    shape.set_group(group(false));
    let gs = shape.resources().add(ResourceKind::ExtGState, half);
    let Rect { llx: x, lly: y, .. } = cell(0, 2);
    shape.content().fill_rgb(1.0, 0.0, 0.0).rect(x, y, 40.0, 80.0).fill(FillRule::NonZero);
    shape.content().graphics_state(&gs).rect(x + 40.0, y, 20.0, 80.0).fill(FillRule::NonZero);
    let shape = doc.add_form(shape)?;
    let state = doc.add_ext_gstate(&ExtGState {
        soft_mask: Some(SoftMask::Alpha { group: shape, transfer: None }),
        ..ExtGState::default()
    })?;
    let state = page.resources().add(ResourceKind::ExtGState, state);
    let c = page.content();
    c.save().graphics_state(&state).fill_rgb(0.0, 0.5, 0.0).rectangle(cell(0, 2)).fill(FillRule::NonZero).restore();
    Ok(page)
}
