//! Filters of SVG images (Filter Effects Module Level 1), which are
//! calculated as pixels. What a filter only puts below a drawing becomes a
//! picture, and the drawing stays as it is.

use super::canvas::{Canvas, intersection};
use super::draw::{Instance, Painter, View, diagonal, unit_matrix};
use super::noise::{Turbulence, displaced};
use super::raster::{Raster, blended};
use super::style::Style;
use super::values::{color, length, numbers, opacity, split_words};
use super::{err, unsupported};
use crate::builder::ResourceKind;
use crate::color::ColorSpace;
use crate::color_glyph::{Area, transformed};
use crate::coverage::blend::Mode;
use crate::coverage::path::scale_of;
use crate::geometry::{Matrix, Rect};
use crate::grid::{Frame, Grid, Pixel, over};
use crate::lighting::{Light, Lighting, Reflection};
use std::collections::BTreeMap;
use std::rc::Rc;
use telchar_fonts::color::GlyphColor;
use telchar_syntax::{Error, ErrorKind, ObjectId, Result};

/// The most pixels of a filter; with more, they are larger.
const MAX_PIXELS: f64 = 1_500_000.0;
/// The most effects of one filter.
const MAX_EFFECTS: usize = 200;
/// Pixels for each pixel of SVG.
const DENSITY: f64 = 2.0;
/// At least this many for the longer side of the image, which can be drawn
/// much larger than it wants to be.
const LONGER_SIDE: f64 = 1200.0;
/// How many standard deviations away a blur ends.
const REACH: f64 = 3.2;

/// What an effect gives.
#[derive(Debug, Clone)]
struct Value {
    below: Option<Rc<Grid>>,
    /// Whether the unchanged drawing is above it.
    has_source: bool,
    region: Rect,
}

/// One of the functions of the property `filter`.
enum Function<'f> {
    /// The element with this number.
    Element(usize),
    Blur(f64),
    Shadow(Shadow),
    Colors([f32; 20]),
    Unknown(&'f str),
}

struct Shadow {
    dx: f64,
    dy: f64,
    deviation: [f64; 2],
    color: GlyphColor,
}

/// Where an element and its filter are.
struct Extent {
    /// What the filter can be relative to.
    object: Option<Rect>,
    /// Where the element paints, and where something is visible afterwards.
    /// `None` is everywhere.
    painted: Option<Rect>,
    area: Option<Rect>,
    /// Those of the filter elements.
    regions: Vec<Rect>,
    /// From how far away something is moved to a place.
    reach: f64,
}

/// A filter at work.
struct Run<'r> {
    frame: Frame,
    /// The part of user space that the frame shows.
    area: Rect,
    /// Where the drawing can be.
    painted: Rect,
    source: &'r Rc<Grid>,
}

impl Run<'_> {
    fn flat(&self, value: &Value) -> Rc<Grid> {
        match (&value.below, value.has_source) {
            (None, false) => Rc::new(self.frame.empty()),
            (None, true) => Rc::clone(self.source),
            (Some(below), false) => Rc::clone(below),
            (Some(below), true) => Rc::new(combined(below, self.source, over)),
        }
    }

    fn value(&self, grid: Grid, region: Rect) -> Value {
        Value { below: Some(Rc::new(grid)), has_source: false, region }
    }

    /// `above` on `below`.
    fn over(&self, below: &Value, above: &Value, is_linear: bool) -> Value {
        let region = union(below.region, above.region);
        if !above.has_source {
            let Some(above) = &above.below else { return Value { region, ..below.clone() } };
            if below.below.is_none() && !below.has_source {
                return Value { below: Some(Rc::clone(above)), has_source: false, region };
            }
            let grid = in_light(&[&self.flat(below), above], is_linear, |[a, b]| combined(a, b, over));
            return self.value(grid, region);
        }
        let below = match (&above.below, below.below.is_none() && !below.has_source) {
            (None, true) => None,
            (Some(above), true) => Some(Rc::clone(above)),
            (None, false) => Some(self.flat(below)),
            (Some(above), false) => {
                Some(Rc::new(in_light(&[&self.flat(below), above], is_linear, |[a, b]| combined(a, b, over))))
            }
        };
        Value { below, has_source: true, region }
    }

    /// Nothing is left outside of a region.
    fn cut(&self, value: Value, region: Rect) -> Value {
        let region = intersection(region, value.region);
        let contains = |a: Rect, b: Rect| {
            let less = 0.5 / self.frame.scale;
            a.llx <= b.llx + less && a.lly <= b.lly + less && a.urx >= b.urx - less && a.ury >= b.ury - less
        };
        if contains(region, self.area) {
            return Value { region, ..value };
        }
        let below = match &value.below {
            _ if value.has_source && !contains(region, intersection(self.painted, self.area)) => {
                Some(self.flat(&value))
            }
            Some(below) => Some(Rc::clone(below)),
            None => return Value { region, ..value },
        };
        let is_flat = value.has_source && !contains(region, intersection(self.painted, self.area));
        let to_pixels = self.frame.matrix();
        let pixels = transformed(region, to_pixels);
        let mut out = (*below.unwrap_or_else(|| Rc::new(self.frame.empty()))).clone();
        for (i, pixel) in out.pixels.iter_mut().enumerate() {
            let (x, y) = ((i % self.frame.width) as f64 + 0.5, (i / self.frame.width) as f64 + 0.5);
            if x < pixels.llx || x > pixels.urx || y < pixels.lly || y > pixels.ury {
                *pixel = [0.0; 4];
            }
        }
        out.softness = 0.0;
        Value { below: Some(Rc::new(out)), has_source: value.has_source && !is_flat, region }
    }

    fn shadow(&self, input: &Value, shadow: &Shadow) -> Value {
        let mut grid = (*self.flat(input)).clone();
        let scale = self.frame.scale;
        grid.blur(shadow.deviation[0] * scale, shadow.deviation[1] * scale);
        let mut grid = grid.offset(shadow.dx * scale, shadow.dy * scale);
        let color = premultiplied(shadow.color);
        grid.pixels.iter_mut().for_each(|pixel| *pixel = color.map(|value| value * pixel[3]));
        let below = match &input.below {
            Some(input) => combined(&grid, input, over),
            None => grid,
        };
        Value { below: Some(Rc::new(below)), has_source: input.has_source, region: self.area }
    }
}

fn combined(a: &Grid, b: &Grid, mix: impl Fn(Pixel, Pixel) -> Pixel) -> Grid {
    Grid {
        width: a.width,
        height: a.height,
        pixels: a.pixels.iter().zip(&b.pixels).map(|(a, b)| mix(*a, *b)).collect(),
        softness: a.softness.min(b.softness),
    }
}

/// Calculates with values that are proportional to light, if that is wanted.
fn in_light<const N: usize>(grids: &[&Grid; N], is_linear: bool, work: impl Fn([&Grid; N]) -> Grid) -> Grid {
    if !is_linear {
        return work(*grids);
    }
    let light = grids.map(|grid| converted(grid, to_light));
    converted(&work(std::array::from_fn(|i| &light[i])), from_light)
}

fn converted(grid: &Grid, convert: fn(f32) -> f32) -> Grid {
    let mut out = grid.clone();
    for pixel in &mut out.pixels {
        let [r, g, b, a] = *pixel;
        // Black is the same in both.
        if a > 0.0 && (r > 0.0 || g > 0.0 || b > 0.0) {
            let [r, g, b] = [r, g, b].map(|value| convert((value / a).clamp(0.0, 1.0)) * a);
            *pixel = [r, g, b, a];
        }
    }
    out
}

fn to_light(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn from_light(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn premultiplied(color: GlyphColor) -> Pixel {
    let alpha = color.alpha as f32;
    let [r, g, b] = color.rgb.unwrap_or_default().map(|value| f32::from(value) / 255.0 * alpha);
    [r, g, b, alpha]
}

fn union(a: Rect, b: Rect) -> Rect {
    Rect { llx: a.llx.min(b.llx), lly: a.lly.min(b.lly), urx: a.urx.max(b.urx), ury: a.ury.max(b.ury) }
}

impl Painter<'_> {
    /// Draws an element with its filter as a form. `None` if nothing is
    /// visible.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn filtered(
        &mut self,
        node: usize,
        style: &Rc<Style>,
        view: View,
        instance: Instance,
        filter: &str,
        canvas: &Canvas,
    ) -> Result<Option<(ObjectId, Rect)>> {
        if self.inherits {
            return Err(unsupported("filters in glyphs"));
        }
        let functions = self.functions(filter, style, view)?;
        let Some(Extent { object, painted, regions, reach, area }) =
            self.extent(node, style, view, instance, &functions)?
        else {
            return Ok(None);
        };
        let visible = super::draw::wider(canvas.area(), reach);
        let (painted, area) = (painted.unwrap_or(visible), area.unwrap_or(visible));
        let area = intersection(area, visible);
        if area.width() <= 0.0 || area.height() <= 0.0 || !area.is_finite() {
            return Ok(None);
        }
        let total = canvas.total();
        let size = self.image.pixels();
        let density = DENSITY.max(LONGER_SIDE / size.0.max(size.1));
        // The larger one of both directions.
        let scale = total.a.hypot(total.b).max(total.c.hypot(total.d)).max(scale_of(&total)) * density;
        let frame = Frame::limited(area, scale, MAX_PIXELS);
        let level = canvas.raster.as_ref().map_or(0, |raster| raster.level + 1);
        let mut inner = Canvas::new(area, total);
        inner.raster = Some(Raster::new(frame, &Matrix::IDENTITY, Rc::clone(&self.work), level));
        self.contents(node, style, view, instance, 1.0, &mut inner)?;
        let Some(raster) = inner.raster.take() else { return Ok(None) };
        let source = Rc::new(raster.grid);
        let run = Run { frame, area, painted, source: &source };
        let mut value = Value { below: None, has_source: true, region: area };
        for (i, function) in functions.iter().enumerate() {
            self.spend(&frame, 4.0)?;
            value = match function {
                Function::Element(filter) => {
                    let region =
                        regions.get(functions[..i].iter().filter(|f| matches!(f, Function::Element(_))).count());
                    self.apply(*filter, &run, value, *region.unwrap_or(&area), object)?
                }
                Function::Blur(0.0) => value,
                Function::Blur(deviation) => {
                    let mut grid = (*run.flat(&value)).clone();
                    grid.blur(deviation * frame.scale, deviation * frame.scale);
                    run.value(grid, area)
                }
                Function::Shadow(shadow) => run.shadow(&value, shadow),
                Function::Colors(matrix) => run.value(with_colors(&run.flat(&value), matrix), area),
                Function::Unknown(_) => value,
            };
        }
        let mut outer = canvas.inner(area);
        if let Some(below) = &value.below
            && let Some((image, place)) = below.write(frame, None, true, self.doc)?
        {
            outer.save();
            // The first row has the lowest coordinates, which are at the top
            // in SVG.
            let matrix = Matrix { a: place.width(), b: 0.0, c: 0.0, d: -place.height(), e: place.llx, f: place.ury };
            if outer.transform(matrix) {
                let name = outer.resources.add(ResourceKind::XObject, image);
                outer.content.draw_xobject(&name);
            }
            outer.restore();
            draw_grid(&mut outer, &frame, below);
        }
        if value.has_source {
            let form = self.finish(inner, area, ColorSpace::DeviceRgb, true)?;
            let name = outer.resources.add(ResourceKind::XObject, form);
            outer.content.draw_xobject(&name);
            draw_grid(&mut outer, &frame, &source);
        }
        Ok(Some((self.finish(outer, area, ColorSpace::DeviceRgb, true)?, area)))
    }

    /// Where an element with a filter can be visible, without its own
    /// transformation.
    pub(super) fn filtered_area(
        &mut self,
        node: usize,
        style: &Rc<Style>,
        view: View,
        instance: Instance,
        filter: &str,
    ) -> Result<Area> {
        let functions = self.functions(filter, style, view)?;
        Ok(match self.extent(node, style, view, instance, &functions)? {
            None => Area::Nothing,
            Some(Extent { area: Some(area), .. }) => Area::Rect(area),
            Some(_) => Area::Everything,
        })
    }

    /// `None` if nothing is visible.
    fn extent(
        &mut self,
        node: usize,
        style: &Rc<Style>,
        view: View,
        instance: Instance,
        functions: &[Function<'_>],
    ) -> Result<Option<Extent>> {
        let painted = self.area_of(node, style, view, instance, true)?;
        let object = match self.area_of(node, style, view, instance, false)? {
            Area::Rect(area) => Some(area),
            Area::Nothing => None,
            Area::Everything => return Err(unsupported("filters of an image without a size")),
        };
        let mut reach = 0.0;
        let mut regions = Vec::new();
        for function in functions {
            match function {
                Function::Element(filter) => {
                    let Some(region) = self.filter_region(*filter, object)? else { return Ok(None) };
                    regions.push(region);
                    reach += self.filter_reach(*filter, object)?;
                }
                Function::Blur(deviation) => reach += deviation * REACH,
                Function::Shadow(shadow) => {
                    reach += shadow.deviation[0] * REACH + shadow.dx.abs().max(shadow.dy.abs());
                }
                Function::Colors(_) => {}
                Function::Unknown(name) => return Err(unsupported(&format!("the filter {name}"))),
            }
        }
        let painted = match painted {
            Area::Rect(area) => Some(area),
            // Nothing can still be flooded.
            Area::Nothing => match regions.first() {
                Some(region) => Some(Rect { urx: region.llx, ury: region.lly, ..*region }),
                None => return Ok(None),
            },
            Area::Everything => None,
        };
        let area = match (regions.as_slice(), functions.len()) {
            ([region], 1) => Some(*region),
            _ => painted.map(|area| regions.iter().fold(super::draw::wider(area, reach), |a, b| union(a, *b))),
        };
        Ok(Some(Extent { object, painted, regions, reach, area }))
    }

    /// An error if pixels are calculated too often.
    fn spend(&self, frame: &Frame, times: f64) -> Result<()> {
        let more = (frame.width * frame.height) as f64 * times;
        self.work.set(self.work.get().saturating_add(more as u64));
        self.check_work()
    }

    /// Reads the property `filter`.
    fn functions<'f>(&self, text: &'f str, style: &Style, view: View) -> Result<Vec<Function<'f>>> {
        let mut out = Vec::new();
        for function in split_words(text) {
            let Some((name, rest)) = function.split_once('(') else {
                out.push(Function::Unknown(function));
                continue;
            };
            let inside = rest.trim_end();
            let inside = inside.strip_suffix(')').unwrap_or(inside).trim();
            let size = |text: &str| -> Result<f64> {
                let value = length(text)?.ok_or_else(|| err("a filter has a damaged length"))?;
                Ok(value.resolve(style.font_size, diagonal(view)))
            };
            let amount = || if inside.is_empty() { Some(1.0) } else { plain_number(inside) };
            let amount = |most: f64| amount().map(|v| v.clamp(0.0, most) as f32);
            let unknown = Function::Unknown(function);
            out.push(match name.trim().to_ascii_lowercase().as_str() {
                "url" => match super::style::reference(function).and_then(|id| self.find(&id, &["filter"])) {
                    Some(filter) => Function::Element(filter),
                    // One that does not exist changes nothing.
                    None if inside.trim_matches(['"', '\'']).starts_with('#') => continue,
                    None => return Err(unsupported("filters in other files")),
                },
                "blur" => Function::Blur(if inside.is_empty() { 0.0 } else { size(inside)?.max(0.0) }),
                "drop-shadow" => {
                    let (mut sizes, mut shade) = (Vec::new(), style.color);
                    for word in split_words(inside) {
                        if word.eq_ignore_ascii_case("currentcolor") {
                        } else if let Ok(Some(found)) = length(word) {
                            sizes.push(found.resolve(style.font_size, diagonal(view)));
                        } else {
                            shade = color(word)?.ok_or_else(|| err("a shadow has an unknown colour"))?;
                        }
                    }
                    let (Some(&dx), Some(&dy)) = (sizes.first(), sizes.get(1)) else {
                        return Err(err("a shadow has no offset"));
                    };
                    let deviation = [sizes.get(2).copied().unwrap_or(0.0).max(0.0); 2];
                    Function::Shadow(Shadow { dx, dy, deviation, color: shade })
                }
                "brightness" => amount(1e6).map_or(unknown, |v| Function::Colors(scaled(v, 0.0))),
                "contrast" => amount(1e6).map_or(unknown, |v| Function::Colors(scaled(v, 0.5 - 0.5 * v))),
                "invert" => amount(1.0).map_or(unknown, |v| Function::Colors(scaled(1.0 - 2.0 * v, v))),
                "opacity" => amount(1.0).map_or(unknown, |v| {
                    let mut matrix = scaled(1.0, 0.0);
                    matrix[18] = v;
                    Function::Colors(matrix)
                }),
                "saturate" => amount(1e6).map_or(unknown, |v| Function::Colors(saturated(v))),
                "grayscale" => amount(1.0).map_or(unknown, |v| Function::Colors(saturated_to_gray(v))),
                "sepia" => amount(1.0).map_or(unknown, |v| Function::Colors(sepia(v))),
                "hue-rotate" => {
                    let angle = if inside.is_empty() { Some(0.0) } else { super::values::angle(inside) };
                    angle.map_or(unknown, |angle| Function::Colors(turned(angle)))
                }
                _ => unknown,
            });
        }
        Ok(out)
    }

    /// Where a filter has an effect; `None` if it is relative to something
    /// without a size.
    fn filter_region(&self, filter: usize, object: Option<Rect>) -> Result<Option<Rect>> {
        let by_object = self.tree.nodes[filter].attribute("filterUnits") != Some("userSpaceOnUse");
        if !by_object {
            let view = self.view_at(filter)?;
            let whole = Rect { llx: -0.1 * view.0, lly: -0.1 * view.1, urx: 1.1 * view.0, ury: 1.1 * view.1 };
            return Ok(Some(self.region(filter, Matrix::IDENTITY, view, whole)?));
        }
        let Some(object) = object.filter(|area| area.width() > 0.0 && area.height() > 0.0) else { return Ok(None) };
        let unit = unit_matrix(object);
        let default = transformed(Rect { llx: -0.1, lly: -0.1, urx: 1.1, ury: 1.1 }, unit);
        Ok(Some(self.region(filter, unit, (1.0, 1.0), default)?))
    }

    /// The attributes x, y, width and height, instead of those of `default`,
    /// which is in user space.
    fn region(&self, node: usize, unit: Matrix, whole: View, default: Rect) -> Result<Rect> {
        let style = self.style_of(node)?;
        let of = |name: &str, whole: f64| self.length(node, name, &style, whole);
        let x = of("x", whole.0)?.map_or(default.llx, |x| unit.apply(x, 0.0).0);
        let y = of("y", whole.1)?.map_or(default.lly, |y| unit.apply(0.0, y).1);
        let width = of("width", whole.0)?.map_or(default.width(), |width| width * unit.a);
        let height = of("height", whole.1)?.map_or(default.height(), |height| height * unit.d);
        Ok(Rect { llx: x, lly: y, urx: x + width.max(0.0), ury: y + height.max(0.0) })
    }

    fn effects(&self, filter: usize) -> impl Iterator<Item = usize> {
        self.tree.elements(filter).filter(|node| self.tree.nodes[*node].tag.starts_with("fe"))
    }

    /// The two numbers of an attribute in user units; one is for both.
    fn pair(&self, node: usize, name: &str, default: f64, unit: (f64, f64)) -> [f64; 2] {
        let given = self.tree.nodes[node].attribute(name).and_then(numbers).unwrap_or_default();
        let (x, y) = match given.as_slice() {
            [] => (default, default),
            [one] => (*one, *one),
            [x, y, ..] => (*x, *y),
        };
        [x * unit.0, y * unit.1]
    }

    fn number(&self, node: usize, name: &str, default: f64) -> f64 {
        self.tree.nodes[node].attribute(name).and_then(plain_number).unwrap_or(default)
    }

    /// What one unit of the effects is.
    fn unit(&self, filter: usize, object: Option<Rect>) -> (f64, f64) {
        match object {
            Some(object) if self.tree.nodes[filter].attribute("primitiveUnits") == Some("objectBoundingBox") => {
                (object.width(), object.height())
            }
            _ => (1.0, 1.0),
        }
    }

    /// From how far away a filter moves something to a place.
    fn filter_reach(&self, filter: usize, object: Option<Rect>) -> Result<f64> {
        let unit = self.unit(filter, object);
        let mut reach = 0.0;
        for (i, node) in self.effects(filter).enumerate() {
            if i >= MAX_EFFECTS {
                return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: a filter has too many effects"));
            }
            let blur = |default| self.pair(node, "stdDeviation", default, unit).into_iter().fold(0.0, f64::max) * REACH;
            let offset = |default| {
                let of = |name, unit: f64| (self.number(node, name, default) * unit).abs();
                of("dx", unit.0).max(of("dy", unit.1))
            };
            reach += match self.tree.nodes[node].tag.as_str() {
                "feGaussianBlur" => blur(0.0),
                "feOffset" => offset(0.0),
                "feDropShadow" => blur(2.0) + offset(2.0),
                "feMorphology" => self.pair(node, "radius", 0.0, unit).into_iter().fold(0.0, f64::max),
                "feDisplacementMap" => self.number(node, "scale", 0.0).abs() / 2.0 * unit.0.max(unit.1),
                _ => 0.0,
            };
        }
        Ok(reach)
    }

    /// Applies the effects of the element `filter`.
    fn apply(&self, filter: usize, run: &Run<'_>, source: Value, region: Rect, object: Option<Rect>) -> Result<Value> {
        let view = self.view_at(filter)?;
        let source = run.cut(source, region);
        let empty = Value { below: None, has_source: false, region };
        let mut named: BTreeMap<&str, Value> = BTreeMap::new();
        let mut last: Option<Value> = None;
        for node in self.effects(filter) {
            let element = &self.tree.nodes[node];
            self.spend(&run.frame, 3.0)?;
            let input = |name: &str, of: usize| -> Result<Value> {
                let previous = || last.clone().unwrap_or_else(|| source.clone());
                Ok(match self.tree.nodes[of].attribute(name).map(str::trim) {
                    Some("SourceGraphic") => source.clone(),
                    Some("SourceAlpha") => {
                        let mut grid = (*run.flat(&source)).clone();
                        grid.pixels.iter_mut().for_each(|pixel| *pixel = [0.0, 0.0, 0.0, pixel[3]]);
                        run.value(grid, region)
                    }
                    Some(name @ ("BackgroundImage" | "BackgroundAlpha" | "FillPaint" | "StrokePaint")) => {
                        return Err(unsupported(&format!("{name} in filters")));
                    }
                    Some(name) => named.get(name).cloned().unwrap_or_else(previous),
                    None => previous(),
                })
            };
            let value = self.effect(filter, node, run, &input, &empty, object, view)?;
            // Where it has an effect, if it is not the same as its inputs.
            let by_object = self.tree.nodes[filter].attribute("primitiveUnits") == Some("objectBoundingBox");
            let (unit, whole) = match object {
                Some(object) if by_object => (unit_matrix(object), (1.0, 1.0)),
                _ => (Matrix::IDENTITY, view),
            };
            let own = self.region(node, unit, whole, self.inputs_region(node, &named, last.as_ref(), region))?;
            let value = run.cut(Value { region: own, ..value }, intersection(own, region));
            if let Some(name) = element.attribute("result") {
                named.insert(name.trim(), value.clone());
            }
            last = Some(value);
        }
        // Without effects, nothing is visible.
        Ok(last.unwrap_or(empty))
    }

    /// Where an effect is without attributes that say it: where its inputs are.
    fn inputs_region(&self, node: usize, named: &BTreeMap<&str, Value>, last: Option<&Value>, region: Rect) -> Rect {
        let nodes = &self.tree.nodes;
        let of = |name: Option<&str>| match name.map(str::trim) {
            Some("SourceGraphic" | "SourceAlpha") => region,
            name => name.and_then(|name| named.get(name)).or(last).map_or(region, |value| value.region),
        };
        let one = |name: &str| of(nodes[node].attribute(name));
        match nodes[node].tag.as_str() {
            "feFlood" | "feImage" | "feTile" | "feTurbulence" => region,
            "feMerge" => {
                let merged = self.tree.elements(node).filter(|child| nodes[*child].tag == "feMergeNode");
                merged.map(|child| of(nodes[child].attribute("in"))).reduce(union).unwrap_or(region)
            }
            "feBlend" | "feComposite" | "feDisplacementMap" => union(one("in"), one("in2")),
            _ => one("in"),
        }
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn effect(
        &self,
        filter: usize,
        node: usize,
        run: &Run<'_>,
        input: &dyn Fn(&str, usize) -> Result<Value>,
        empty: &Value,
        object: Option<Rect>,
        view: View,
    ) -> Result<Value> {
        let element = &self.tree.nodes[node];
        let by_object =
            object.is_some() && self.tree.nodes[filter].attribute("primitiveUnits") == Some("objectBoundingBox");
        let unit = self.unit(filter, object);
        let scale = run.frame.scale;
        let is_linear = self.is_linear(node)?;
        let style = self.style_of(node)?;
        let flood = || -> Result<GlyphColor> {
            let black = GlyphColor { rgb: Some([0; 3]), alpha: 1.0 };
            let mut found = match style.property(element, "flood-color")?.as_deref() {
                Some(value) if value.eq_ignore_ascii_case("currentcolor") => style.color,
                Some(value) => color(value)?.unwrap_or(black),
                None => black,
            };
            if let Some(value) = style.property(element, "flood-opacity")? {
                found.alpha *= opacity(&value).unwrap_or(1.0);
            }
            Ok(found)
        };
        Ok(match element.tag.as_str() {
            "feGaussianBlur" => {
                let value = input("in", node)?;
                let [x, y] = self.pair(node, "stdDeviation", 0.0, unit);
                if x < 0.0 || y < 0.0 || (x == 0.0 && y == 0.0) {
                    return Ok(value);
                }
                if element.attribute("edgeMode").is_some_and(|mode| mode != "none") {
                    return Err(unsupported("blurs with the attribute edgeMode"));
                }
                let grid = in_light(&[&run.flat(&value)], is_linear, |[grid]| {
                    let mut grid = grid.clone();
                    grid.blur(x * scale, y * scale);
                    grid
                });
                run.value(grid, run.area)
            }
            "feOffset" => {
                let (dx, dy) = (self.number(node, "dx", 0.0) * unit.0, self.number(node, "dy", 0.0) * unit.1);
                let value = input("in", node)?;
                if dx == 0.0 && dy == 0.0 {
                    return Ok(value);
                }
                run.value(run.flat(&value).offset(dx * scale, dy * scale), run.area)
            }
            "feFlood" => {
                let pixel = premultiplied(flood()?);
                let mut grid = run.frame.empty();
                grid.pixels.fill(pixel);
                // Everywhere the same.
                grid.softness = 1e6;
                Value { region: empty.region, ..run.value(grid, empty.region) }
            }
            "feDropShadow" => {
                let deviation = self.pair(node, "stdDeviation", 2.0, unit).map(|v| v.max(0.0));
                let (dx, dy) = (self.number(node, "dx", 2.0) * unit.0, self.number(node, "dy", 2.0) * unit.1);
                run.shadow(&input("in", node)?, &Shadow { dx, dy, deviation, color: flood()? })
            }
            "feMerge" => {
                let mut value = empty.clone();
                for child in self.tree.elements(node).filter(|child| self.tree.nodes[*child].tag == "feMergeNode") {
                    self.spend(&run.frame, 1.0)?;
                    value = run.over(&value, &input("in", child)?, is_linear);
                }
                value
            }
            "feBlend" => {
                let (above, below) = (input("in", node)?, input("in2", node)?);
                let name = style.property(element, "mode")?;
                let mode = match name.as_deref().or(element.attribute("mode")).unwrap_or("normal").trim() {
                    "normal" => return Ok(run.over(&below, &above, is_linear)),
                    name => mode_named(name).ok_or_else(|| unsupported(&format!("the blend mode {name}")))?,
                };
                let region = union(above.region, below.region);
                let grids = [&*run.flat(&below), &*run.flat(&above)];
                run.value(
                    in_light(&grids, is_linear, |[below, above]| {
                        combined(below, above, |below, above| blended(below, above, mode))
                    }),
                    region,
                )
            }
            "feComposite" => {
                let (a, b) = (input("in", node)?, input("in2", node)?);
                let operator = element.attribute("operator").unwrap_or("over").trim();
                if operator == "over" {
                    return Ok(run.over(&b, &a, is_linear));
                }
                let [k1, k2, k3, k4] = ["k1", "k2", "k3", "k4"].map(|name| self.number(node, name, 0.0) as f32);
                let parts = |fa: fn(f32) -> f32, fb: fn(f32) -> f32| {
                    move |a: Pixel, b: Pixel| -> Pixel {
                        let (x, y) = (fa(b[3]), fb(a[3]));
                        std::array::from_fn(|i| a[i] * x + b[i] * y)
                    }
                };
                let mix: Box<dyn Fn(Pixel, Pixel) -> Pixel> = match operator {
                    "in" => Box::new(parts(|b| b, |_| 0.0)),
                    "out" => Box::new(parts(|b| 1.0 - b, |_| 0.0)),
                    "atop" => Box::new(parts(|b| b, |a| 1.0 - a)),
                    "xor" => Box::new(parts(|b| 1.0 - b, |a| 1.0 - a)),
                    "lighter" => Box::new(|a, b| std::array::from_fn(|i| (a[i] + b[i]).min(1.0))),
                    "arithmetic" => Box::new(move |a, b| {
                        let of = |i: usize| (k1 * a[i] * b[i] + k2 * a[i] + k3 * b[i] + k4).clamp(0.0, 1.0);
                        let alpha = of(3);
                        // No colour is stronger than its opacity.
                        [of(0).min(alpha), of(1).min(alpha), of(2).min(alpha), alpha]
                    }),
                    other => return Err(unsupported(&format!("the operator {other} of feComposite"))),
                };
                let region = union(a.region, b.region);
                let grids = [&*run.flat(&a), &*run.flat(&b)];
                run.value(in_light(&grids, is_linear, |[a, b]| combined(a, b, &mix)), region)
            }
            "feColorMatrix" => {
                let value = input("in", node)?;
                let values = element.attribute("values").and_then(numbers).unwrap_or_default();
                let one = values.first().map(|v| *v as f32);
                let matrix = match element.attribute("type").unwrap_or("matrix").trim() {
                    "matrix" if values.is_empty() => return Ok(value),
                    "matrix" => {
                        let Some(values) = values.first_chunk::<20>().filter(|_| values.len() == 20) else {
                            return Ok(value);
                        };
                        values.map(|v| v as f32)
                    }
                    "saturate" => saturated(one.unwrap_or(1.0)),
                    "hueRotate" => turned(f64::from(one.unwrap_or(0.0))),
                    "luminanceToAlpha" => {
                        let mut matrix = [0.0; 20];
                        matrix[15..18].copy_from_slice(&[0.2125, 0.7154, 0.0721]);
                        matrix
                    }
                    other => return Err(unsupported(&format!("the type {other} of feColorMatrix"))),
                };
                let grid = in_light(&[&run.flat(&value)], is_linear, |[grid]| with_colors(grid, &matrix));
                run.value(grid, if matrix[19] == 0.0 { value.region } else { empty.region })
            }
            "feComponentTransfer" => {
                let value = input("in", node)?;
                let transfers = self.transfers(node)?;
                let grid = in_light(&[&run.flat(&value)], is_linear, |[grid]| {
                    let mut out = grid.clone();
                    for pixel in &mut out.pixels {
                        let [r, g, b, a] = *pixel;
                        let plain = if a > 0.0 { [r / a, g / a, b / a, a] } else { [0.0; 4] };
                        let [r, g, b, a] = std::array::from_fn(|i| transfers[i].apply(plain[i]));
                        *pixel = [r * a, g * a, b * a, a];
                    }
                    out
                });
                run.value(grid, value.region)
            }
            "feMorphology" => {
                let value = input("in", node)?;
                let [x, y] = self.pair(node, "radius", 0.0, unit);
                if x < 0.0 || y < 0.0 || (x == 0.0 && y == 0.0) {
                    return Ok(value);
                }
                let is_dilate = element.attribute("operator").map(str::trim) == Some("dilate");
                let most = run.frame.width.max(run.frame.height) as f64;
                let [x, y] = [x, y].map(|v| (v * scale).round().min(most));
                self.spend(&run.frame, 2.0 * (x + y) + 2.0)?;
                run.value(run.flat(&value).spread(x as usize, y as usize, is_dilate), run.area)
            }
            "feTurbulence" => {
                if by_object {
                    return Err(unsupported("feTurbulence with primitiveUnits objectBoundingBox"));
                }
                let frequency = self.pair(node, "baseFrequency", 0.0, (1.0, 1.0));
                if frequency.iter().any(|v| *v < 0.0 || !v.is_finite()) {
                    return Ok(empty.clone());
                }
                // More octaves add less than the steps of colours.
                let octaves = self.number(node, "numOctaves", 1.0).clamp(0.0, 24.0) as u32;
                self.spend(&run.frame, 4.0 * f64::from(octaves))?;
                let stitch = (element.attribute("stitchTiles").map(str::trim) == Some("stitch"))
                    .then(|| self.region(node, Matrix::IDENTITY, view, empty.region))
                    .transpose()?;
                let turbulence = Turbulence {
                    frequency,
                    octaves,
                    seed: self.number(node, "seed", 0.0),
                    is_fractal: element.attribute("type").map(str::trim) == Some("fractalNoise"),
                    stitch,
                };
                let grid = turbulence.grid(&run.frame);
                run.value(if is_linear { converted(&grid, from_light) } else { grid }, empty.region)
            }
            tag @ ("feDiffuseLighting" | "feSpecularLighting") => {
                let value = input("in", node)?;
                if element.attribute("kernelUnitLength").is_some() {
                    return Err(unsupported("lighting with the attribute kernelUnitLength"));
                }
                let Some(light) = self.light(node, by_object)? else { return Ok(empty.clone()) };
                let reflection = if tag == "feDiffuseLighting" {
                    let constant = self.number(node, "diffuseConstant", 1.0);
                    if constant < 0.0 {
                        return Ok(empty.clone());
                    }
                    Reflection::Diffuse { constant }
                } else {
                    let constant = self.number(node, "specularConstant", 1.0);
                    if constant < 0.0 {
                        return Ok(empty.clone());
                    }
                    Reflection::Specular {
                        constant,
                        exponent: self.number(node, "specularExponent", 1.0).clamp(1.0, 128.0),
                    }
                };
                let white = GlyphColor { rgb: Some([255; 3]), alpha: 1.0 };
                let found = match style.property(element, "lighting-color")?.as_deref() {
                    Some(value) if value.eq_ignore_ascii_case("currentcolor") => style.color,
                    Some(value) => color(value)?.unwrap_or(white),
                    None => white,
                };
                let rgb = found.rgb.unwrap_or_default().map(|v| f32::from(v) / 255.0);
                self.spend(&run.frame, 6.0)?;
                let lighting = Lighting {
                    light,
                    reflection,
                    surface_scale: self.number(node, "surfaceScale", 1.0),
                    color: if is_linear { rgb.map(to_light) } else { rgb },
                    unit: 1.0,
                };
                let grid = lighting.lit(&run.flat(&value), &run.frame);
                run.value(if is_linear { converted(&grid, from_light) } else { grid }, value.region)
            }
            "feDisplacementMap" => {
                let (value, map) = (input("in", node)?, input("in2", node)?);
                let [x, y] =
                    ["xChannelSelector", "yChannelSelector"].map(|name| match element.attribute(name).map(str::trim) {
                        Some("R") => 0,
                        Some("G") => 1,
                        Some("B") => 2,
                        _ => 3,
                    });
                let scale = self.number(node, "scale", 0.0);
                if scale == 0.0 {
                    return Ok(value);
                }
                // Only the map is in the space of colours of the effect.
                let map = run.flat(&map);
                let map = if is_linear { converted(&map, to_light) } else { (*map).clone() };
                let pixels = [scale * unit.0 * run.frame.scale, scale * unit.1 * run.frame.scale];
                run.value(displaced(&run.flat(&value), &map, pixels, [x, y]), value.region)
            }
            tag => return Err(unsupported(&format!("the filter effect {tag}"))),
        })
    }

    /// The first source of light of a lighting effect.
    fn light(&self, node: usize, by_object: bool) -> Result<Option<Light>> {
        let Some(source) = self.tree.elements(node).find(|child| {
            matches!(self.tree.nodes[*child].tag.as_str(), "feDistantLight" | "fePointLight" | "feSpotLight")
        }) else {
            return Ok(None);
        };
        let of = |name: &str, default: f64| self.number(source, name, default);
        let tag = self.tree.nodes[source].tag.as_str();
        if by_object && tag != "feDistantLight" {
            return Err(unsupported("lights at points with primitiveUnits objectBoundingBox"));
        }
        Ok(Some(match tag {
            "feDistantLight" => Light::Distant { azimuth: of("azimuth", 0.0), elevation: of("elevation", 0.0) },
            "fePointLight" => Light::Point([of("x", 0.0), of("y", 0.0), of("z", 0.0)]),
            _ => Light::Spot {
                at: [of("x", 0.0), of("y", 0.0), of("z", 0.0)],
                to: [of("pointsAtX", 0.0), of("pointsAtY", 0.0), of("pointsAtZ", 0.0)],
                exponent: of("specularExponent", 1.0),
                cone: self.tree.nodes[source].attribute("limitingConeAngle").and_then(plain_number).map(f64::abs),
            },
        }))
    }

    /// Whether an effect calculates with light, which is the default.
    fn is_linear(&self, node: usize) -> Result<bool> {
        let chain = std::iter::successors(Some(node), |node| self.tree.nodes[*node].parent);
        for node in chain {
            let style = self.style_of(node)?;
            match style.property(&self.tree.nodes[node], "color-interpolation-filters")?.as_deref() {
                None | Some("inherit") => {}
                Some(value) => return Ok(!value.eq_ignore_ascii_case("srgb")),
            }
        }
        Ok(true)
    }

    fn transfers(&self, node: usize) -> Result<[Transfer; 4]> {
        let mut out = [const { Transfer::Same }; 4];
        for child in self.tree.elements(node) {
            let element = &self.tree.nodes[child];
            let Some(at) = ["feFuncR", "feFuncG", "feFuncB", "feFuncA"].iter().position(|tag| *tag == element.tag)
            else {
                continue;
            };
            let table = || {
                let values = element.attribute("tableValues").and_then(numbers).unwrap_or_default();
                values.into_iter().map(|v| v as f32).collect::<Vec<f32>>()
            };
            let number = |name, default| self.number(child, name, default) as f32;
            out[at] = match element.attribute("type").unwrap_or("identity").trim() {
                "identity" => Transfer::Same,
                "table" => Some(table()).filter(|table| !table.is_empty()).map_or(Transfer::Same, Transfer::Table),
                "discrete" => Some(table()).filter(|table| !table.is_empty()).map_or(Transfer::Same, Transfer::Steps),
                "linear" => Transfer::Linear(number("slope", 1.0), number("intercept", 0.0)),
                "gamma" => Transfer::Gamma(number("amplitude", 1.0), number("exponent", 1.0), number("offset", 0.0)),
                other => return Err(unsupported(&format!("the type {other} of {}", element.tag))),
            };
        }
        Ok(out)
    }
}

/// Draws pixels of a filter into those that the filter is in itself.
fn draw_grid(canvas: &mut Canvas, frame: &Frame, grid: &Grid) {
    let (width, height) = (frame.width as f64 / frame.scale, frame.height as f64 / frame.scale);
    let matrix = Matrix { a: width, b: 0.0, c: 0.0, d: -height, e: frame.left, f: frame.top + height };
    let matrix = matrix.then(&canvas.matrix());
    if let Some(raster) = &mut canvas.raster {
        raster.draw_picture(grid, &matrix);
    }
}

enum Transfer {
    Same,
    Table(Vec<f32>),
    Steps(Vec<f32>),
    Linear(f32, f32),
    Gamma(f32, f32, f32),
}

impl Transfer {
    fn apply(&self, v: f32) -> f32 {
        let v = v.clamp(0.0, 1.0);
        let out = match self {
            Self::Same => v,
            Self::Table(table) => {
                let place = v * (table.len() - 1) as f32;
                let at = (place as usize).min(table.len() - 1);
                let next = table[(at + 1).min(table.len() - 1)];
                table[at] + (next - table[at]) * (place - at as f32)
            }
            Self::Steps(table) => table[((v * table.len() as f32) as usize).min(table.len() - 1)],
            Self::Linear(slope, intercept) => slope * v + intercept,
            Self::Gamma(amplitude, exponent, offset) => amplitude * v.powf(*exponent) + offset,
        };
        if out.is_finite() { out.clamp(0.0, 1.0) } else { 0.0 }
    }
}

fn with_colors(grid: &Grid, matrix: &[f32; 20]) -> Grid {
    let mut out = grid.clone();
    for pixel in &mut out.pixels {
        let [r, g, b, a] = *pixel;
        let plain = if a > 0.0 { [r / a, g / a, b / a, a] } else { [0.0; 4] };
        let of = |row: usize| {
            let row = &matrix[row * 5..row * 5 + 5];
            let sum: f32 = row.iter().zip(plain).map(|(factor, value)| factor * value).sum();
            (sum + row[4]).clamp(0.0, 1.0)
        };
        let alpha = of(3);
        *pixel = [of(0) * alpha, of(1) * alpha, of(2) * alpha, alpha];
    }
    out
}

/// The same factor and summand for all colours.
fn scaled(factor: f32, add: f32) -> [f32; 20] {
    let mut out = [0.0; 20];
    for i in 0..3 {
        out[i * 6] = factor;
        out[i * 5 + 4] = add;
    }
    out[18] = 1.0;
    out
}

fn of_rows(rows: [[f32; 3]; 3]) -> [f32; 20] {
    let mut out = scaled(0.0, 0.0);
    for (i, row) in rows.into_iter().enumerate() {
        out[i * 5..i * 5 + 3].copy_from_slice(&row);
    }
    out
}

/// Between gray and the colours themselves.
fn toward(gray: [f32; 3], s: f32) -> [f32; 20] {
    of_rows(std::array::from_fn(|row| {
        std::array::from_fn(|column| gray[column] * (1.0 - s) + if row == column { s } else { 0.0 })
    }))
}

fn saturated(s: f32) -> [f32; 20] {
    toward([0.213, 0.715, 0.072], s)
}

fn saturated_to_gray(amount: f32) -> [f32; 20] {
    toward([0.2126, 0.7152, 0.0722], 1.0 - amount)
}

fn sepia(amount: f32) -> [f32; 20] {
    const FULL: [[f32; 3]; 3] = [[0.393, 0.769, 0.189], [0.349, 0.686, 0.168], [0.272, 0.534, 0.131]];
    of_rows(std::array::from_fn(|row| {
        std::array::from_fn(|column| FULL[row][column] * amount + if row == column { 1.0 - amount } else { 0.0 })
    }))
}

fn turned(degrees: f64) -> [f32; 20] {
    const GRAY: [f32; 3] = [0.213, 0.715, 0.072];
    const COS: [[f32; 3]; 3] = [[0.787, -0.715, -0.072], [-0.213, 0.285, -0.072], [-0.213, -0.715, 0.928]];
    const SIN: [[f32; 3]; 3] = [[-0.213, -0.715, 0.928], [0.143, 0.140, -0.283], [-0.787, 0.715, 0.072]];
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (sin, cos) = (sin as f32, cos as f32);
    of_rows(std::array::from_fn(|row| {
        std::array::from_fn(|column| GRAY[column] + cos * COS[row][column] + sin * SIN[row][column])
    }))
}

/// The blend modes of CSS.
pub(super) fn mode_named(name: &str) -> Option<Mode> {
    Some(match name.to_ascii_lowercase().as_str() {
        "multiply" => Mode::Multiply,
        "screen" => Mode::Screen,
        "overlay" => Mode::Overlay,
        "darken" => Mode::Darken,
        "lighten" => Mode::Lighten,
        "color-dodge" => Mode::ColorDodge,
        "color-burn" => Mode::ColorBurn,
        "hard-light" => Mode::HardLight,
        "soft-light" => Mode::SoftLight,
        "difference" => Mode::Difference,
        "exclusion" => Mode::Exclusion,
        "hue" => Mode::Hue,
        "saturation" => Mode::Saturation,
        "color" => Mode::Color,
        "luminosity" => Mode::Luminosity,
        _ => return None,
    })
}

/// A number or a percentage.
fn plain_number(text: &str) -> Option<f64> {
    let text = text.trim();
    let value = match text.strip_suffix('%') {
        Some(part) => part.trim().parse::<f64>().ok()? / 100.0,
        None => text.parse().ok()?,
    };
    value.is_finite().then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_and_back() {
        for v in [0.0, 0.01, 0.2, 0.5, 1.0] {
            assert!((from_light(to_light(v)) - v).abs() < 1e-5);
        }
        assert!((to_light(0.5) - 0.214).abs() < 1e-3);
    }

    #[test]
    fn matrices_of_colors() {
        let pixel = |rgb: [f32; 3], matrix: [f32; 20]| {
            let grid = Grid { width: 1, height: 1, pixels: vec![[rgb[0], rgb[1], rgb[2], 1.0]], softness: 0.0 };
            with_colors(&grid, &matrix).pixels[0].map(|v| (v * 100.0).round() as i32)
        };
        assert_eq!(pixel([1.0, 0.0, 0.0], scaled(-1.0, 1.0)), [0, 100, 100, 100]);
        assert_eq!(pixel([1.0, 0.0, 0.0], saturated_to_gray(1.0)), [21, 21, 21, 100]);
        assert_eq!(pixel([0.2, 0.4, 0.6], saturated(1.0)), [20, 40, 60, 100]);
        assert_eq!(pixel([0.2, 0.4, 0.6], turned(0.0)), [20, 40, 60, 100]);
        assert_eq!(pixel([1.0, 1.0, 1.0], sepia(1.0)), [100, 100, 94, 100]);
    }

    #[test]
    fn transfer_functions() {
        let table = Transfer::Table(vec![0.0, 1.0, 0.0]);
        assert_eq!([0.0, 0.25, 0.5, 1.0].map(|v| table.apply(v)), [0.0, 0.5, 1.0, 0.0]);
        let steps = Transfer::Steps(vec![0.1, 0.9]);
        assert_eq!([0.0, 0.49, 0.5, 1.0].map(|v| steps.apply(v)), [0.1, 0.1, 0.9, 0.9]);
        assert_eq!(Transfer::Linear(2.0, 0.5).apply(0.5), 1.0);
        assert_eq!(Transfer::Gamma(1.0, 2.0, 0.0).apply(0.5), 0.25);
        assert_eq!(Transfer::Gamma(1.0, -1.0, 0.0).apply(0.0), 0.0);
    }
}
