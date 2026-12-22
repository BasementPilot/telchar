//! Gradients of coloured glyphs as shadings (ISO 32000-2 8.7.4.5).

use super::{corners, unsupported};
use crate::color::ColorSpace;
use crate::content::format_number;
use crate::function::Function;
use crate::geometry::{Matrix, Rect};
use crate::shading::Shading;
use std::fmt::Write as _;
use telchar_fonts::color::{ColorLine, Extend, GlyphColor, Paint};
use telchar_syntax::Result;

/// How often a gradient can be repeated within a glyph.
const MAX_PERIODS: i32 = 64;

/// Places in ascending order and their colours.
type Stops = Vec<(f64, GlyphColor)>;

/// The colour of a gradient that has only one.
pub(crate) fn single(stops: &[(f64, GlyphColor)]) -> Option<GlyphColor> {
    let (_, first) = *stops.first()?;
    stops.iter().all(|stop| stop.1 == first).then_some(first)
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// The colour at a place between two others. The OpenType specification wants
/// linear light and opacity within the colours; like browsers, and like PDF, this
/// mixes the values as they are, which is what fonts are made for (ADR 0053).
fn between(a: GlyphColor, b: GlyphColor, t: f64) -> GlyphColor {
    let rgb = a.rgb.zip(b.rgb).map(|(a, b)| {
        let mut out = a;
        for (value, to) in out.iter_mut().zip(b) {
            *value = mix(f64::from(*value), f64::from(to), t).round() as u8;
        }
        out
    });
    GlyphColor { rgb, alpha: mix(a.alpha, b.alpha, t) }
}

/// The colours of a gradient, repeated as far as the area needs it.
pub(crate) fn stops(line: &ColorLine, paint: &Paint, area: Rect) -> Result<Stops> {
    let mut out = Stops::new();
    for &stop in &line.stops {
        // Only the first and the last colour at the same place matter.
        if let [.., before, last] = out.as_slice()
            && before.0 == stop.0
            && last.0 == stop.0
        {
            out.pop();
        }
        out.push(stop);
    }
    let (Some(&(start, _)), Some(&(end, _))) = (out.first(), out.last()) else { return Ok(out) };
    // The program for a gradient around a point repeats it itself.
    if line.extend == Extend::Pad || end <= start || matches!(paint, Paint::Sweep { .. }) {
        return Ok(out);
    }
    let too_often = || unsupported("gradients that are repeated too often");
    let [low, high] = range(paint, area).ok_or_else(too_often)?;
    let period = end - start;
    let (first, last) = (((low - start) / period).floor(), ((high - start) / period).ceil());
    if last - first > f64::from(MAX_PERIODS) {
        return Err(too_often());
    }
    let first = first as i64;
    let mut all = Stops::new();
    for number in first..(last as i64).max(first.saturating_add(1)) {
        let shift = number as f64 * period;
        if line.extend == Extend::Reflect && number % 2 != 0 {
            all.extend(out.iter().rev().map(|&(at, color)| (start + end - at + shift, color)));
        } else {
            all.extend(out.iter().map(|&(at, color)| (at + shift, color)));
        }
    }
    Ok(all)
}

/// From where to where a gradient goes in an area.
fn range(paint: &Paint, area: Rect) -> Option<[f64; 2]> {
    match *paint {
        Paint::Linear { from, to, .. } => {
            let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
            let length = dx * dx + dy * dy;
            let at = corners(area).map(|(x, y)| ((x - from[0]) * dx + (y - from[1]) * dy) / length);
            let low = at.into_iter().fold(f64::INFINITY, f64::min);
            let high = at.into_iter().fold(f64::NEG_INFINITY, f64::max);
            (low.is_finite() && high.is_finite()).then_some([low, high])
        }
        Paint::Radial { from, to, .. } => {
            // Until a circle encloses everything, or has no size.
            let is_last = |t: &f64| {
                let [x, y, r] = [0, 1, 2].map(|i| mix(from[i], to[i], *t));
                r <= 0.0 || corners(area).iter().all(|(a, b)| (a - x).hypot(b - y) <= r)
            };
            let limit = MAX_PERIODS / 2;
            let low = (0..=limit).map(|i| f64::from(-i)).find(is_last)?;
            let high = (1..=limit).map(f64::from).find(is_last)?;
            Some([low, high])
        }
        _ => None,
    }
}

/// How opaque a gradient is.
pub(crate) enum Opacity {
    Same(f64),
    Gradient(Box<Shading>),
}

/// The gradient as shadings for its colours and its opacity; `None` if nothing
/// can be seen.
pub(crate) fn shadings(paint: &Paint, mut stops: Stops, area: Rect) -> Result<Option<(Shading, Opacity)>> {
    if let Paint::Radial { from, to, .. } = paint {
        cut_at_no_radius(&mut stops, from[2], to[2]);
    }
    // Places are ascending numbers, also where a colour ends suddenly.
    let length = stops.last().map_or(0.0, |s| s.0) - stops.first().map_or(0.0, |s| s.0);
    let step = length.max(1e-3) * 1e-5;
    for i in 1..stops.len() {
        stops[i].0 = stops[i].0.max(stops[i - 1].0 + step);
    }
    let (Some(&(start, first)), Some(&(end, _)), true) = (stops.first(), stops.last(), stops.len() > 1) else {
        return Ok(None);
    };
    let parts = |value: &dyn Fn(&GlyphColor) -> Vec<f64>| -> Vec<(f64, Vec<f64>)> {
        let last = stops.len() - 1;
        let place = |i: usize, at: f64| if i == last { 1.0 } else { (at - start) / (end - start) };
        stops.iter().enumerate().map(|(i, (at, color))| (place(i, *at), value(color))).collect()
    };
    let make = |space: ColorSpace, parts: &[(f64, Vec<f64>)]| shading(paint, space, parts, [start, end], area);
    let rgb = |color: &GlyphColor| color.rgb.unwrap_or_default().map(|v| f64::from(v) / 255.0).to_vec();
    let colors = make(ColorSpace::DeviceRgb, &parts(&rgb))?;
    let opacity = if stops.iter().all(|stop| stop.1.alpha == first.alpha) {
        Opacity::Same(first.alpha)
    } else {
        Opacity::Gradient(Box::new(make(ColorSpace::DeviceGray, &parts(&|color| vec![color.alpha]))?))
    };
    Ok(Some((colors, opacity)))
}

/// A gradient of which the places from `start` to `end` are 0 to 1 in `parts`.
fn shading(
    paint: &Paint,
    space: ColorSpace,
    parts: &[(f64, Vec<f64>)],
    [start, end]: [f64; 2],
    area: Rect,
) -> Result<Shading> {
    Ok(match paint {
        Paint::Linear { from, to, .. } => {
            let at = |t: f64| (mix(from[0], to[0], t), mix(from[1], to[1], t));
            Shading::axial(space, at(start), at(end), Function::gradient(parts)?)
        }
        Paint::Radial { from, to, .. } => {
            let at = |t: f64| {
                let [x, y, r] = [0, 1, 2].map(|i| mix(from[i], to[i], t));
                (x, y, r.max(0.0))
            };
            Shading::radial(space, at(start), at(end), Function::gradient(parts)?)
        }
        Paint::Sweep { line, center: [x, y], angles } => {
            // PDF has no such shading; a program gives the colour of each
            // point.
            let domain = [[area.llx - x, area.urx - x], [area.lly - y, area.ury - y]];
            let range = vec![[0.0, 1.0]; space.components()];
            let source = sweep(line.extend, *angles, [start, end], parts);
            let function = Function::calculator(&domain, &range, &source)?;
            Shading::function_based(space, Some(Matrix::translate(*x, *y)), function)
        }
        _ => return Err(unsupported("an unknown gradient")),
    })
}

/// Removes the places of a gradient between circles at which the radius would
/// be negative.
fn cut_at_no_radius(stops: &mut Stops, from: f64, to: f64) {
    if from == to {
        return;
    }
    let end = from / (from - to);
    let is_inside = |at: f64| if to > from { at >= end } else { at <= end };
    let found = stops.windows(2).position(|w| is_inside(w[0].0) != is_inside(w[1].0));
    if let Some(i) = found {
        let ((a, first), (b, second)) = (stops[i], stops[i + 1]);
        stops.insert(i + 1, (end, between(first, second, (end - a) / (b - a))));
    }
    stops.retain(|stop| is_inside(stop.0));
}

/// The program of a gradient around a point: from a point to a colour.
fn sweep(extend: Extend, angles: [f64; 2], [start, end]: [f64; 2], parts: &[(f64, Vec<f64>)]) -> String {
    let n = format_number;
    // The direction, without an error at the point itself.
    let mut out = String::from("{ exch 0.000001 add atan ");
    let factor = 1.0 / (angles[1] - angles[0]) / (end - start);
    let offset = (angles[0] / (angles[0] - angles[1]) - start) / (end - start);
    if factor.is_finite() && offset.is_finite() {
        let _ = write!(out, "{factor:.9} mul {} add ", n(offset));
    } else {
        // All colours are in one direction.
        let _ = write!(out, "{} lt {{ 0 }} {{ 1 }} ifelse ", n(angles[0]));
    }
    match extend {
        Extend::Pad => out.push_str("dup 0 lt { pop 0 } if dup 1 gt { pop 1 } if "),
        Extend::Repeat => out.push_str("dup floor sub "),
        Extend::Reflect => out.push_str("2 div dup floor sub 2 mul 1 sub abs 1 exch sub "),
    }
    let count = parts.len() - 1;
    for (i, pair) in parts.windows(2).enumerate() {
        let ((a, from), (b, to)) = (&pair[0], &pair[1]);
        if i + 1 < count {
            let _ = write!(out, "dup {} lt {{ ", n(*b));
        }
        let last = from.len() - 1;
        for (channel, (c0, c1)) in from.iter().zip(to).enumerate() {
            let slope = (c1 - c0) / (b - a);
            let line = format!("{} mul {} add ", n(slope), n(c0 - slope * a));
            // The place stays above the components until the last one.
            out.push_str(&if channel < last { format!("dup {line}exch ") } else { line });
        }
        if i + 1 < count {
            out.push_str("} { ");
        }
    }
    out.push_str(&"} ifelse ".repeat(count - 1));
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(rgb: [u8; 3], alpha: f64) -> GlyphColor {
        GlyphColor { rgb: Some(rgb), alpha }
    }

    fn line(extend: Extend) -> ColorLine {
        ColorLine { extend, stops: vec![(0.0, color([255, 0, 0], 1.0)), (1.0, color([0, 0, 255], 1.0))] }
    }

    fn places(stops: &[(f64, GlyphColor)]) -> Vec<(f64, u8)> {
        stops.iter().map(|(at, color)| (*at, color.rgb.unwrap()[0])).collect()
    }

    #[test]
    fn repeated_gradients() {
        let area = Rect::new(0.0, 0.0, 250.0, 10.0);
        let linear = |extend| Paint::Linear { line: line(extend), from: [0.0, 0.0], to: [100.0, 0.0] };
        let of = |extend| places(&stops(&line(extend), &linear(extend), area).unwrap());
        assert_eq!(of(Extend::Pad), [(0.0, 255), (1.0, 0)]);
        assert_eq!(of(Extend::Repeat), [(0.0, 255), (1.0, 0), (1.0, 255), (2.0, 0), (2.0, 255), (3.0, 0)]);
        assert_eq!(of(Extend::Reflect), [(0.0, 255), (1.0, 0), (1.0, 0), (2.0, 255), (2.0, 255), (3.0, 0)]);
        // Too fine for a glyph.
        let fine = Paint::Linear { line: line(Extend::Repeat), from: [0.0, 0.0], to: [1.0, 0.0] };
        assert!(stops(&line(Extend::Repeat), &fine, area).is_err());
        // Circles grow until they enclose the area, and begin with a point.
        let circles = Paint::Radial { line: line(Extend::Repeat), from: [0.0, 0.0, 50.0], to: [0.0, 0.0, 150.0] };
        let found = stops(&line(Extend::Repeat), &circles, area).unwrap();
        assert_eq!((found[0].0, found.last().unwrap().0), (-1.0, 3.0));
        let (shading, _) = shadings(&circles, found, area).unwrap().unwrap();
        let crate::shading::Geometry::Radial { coords, .. } = shading.geometry else { panic!() };
        assert_eq!((coords[2], coords[5]), (0.0, 350.0));
    }

    #[test]
    fn colors_and_opacity_are_mixed_separately() {
        let found = between(color([200, 0, 0], 1.0), color([0, 0, 100], 0.0), 0.5);
        assert_eq!(found, color([100, 0, 50], 0.5));
    }

    #[test]
    fn gradients_around_a_point() {
        let parts = [(0.0, vec![1.0, 0.0, 0.0]), (0.5, vec![0.0, 1.0, 0.0]), (1.0, vec![0.0, 0.0, 1.0])];
        let at = |extend, angles, x: f64, y: f64| {
            let source = sweep(extend, angles, [0.0, 1.0], &parts);
            let function = Function::calculator(&[[-1.0, 1.0]; 2], &[[0.0, 1.0]; 3], &source).unwrap();
            function.eval(&[x, y]).unwrap().iter().map(|v| (v * 100.0).round()).collect::<Vec<f64>>()
        };
        let whole = [0.0, 360.0];
        assert_eq!(at(Extend::Pad, whole, 1.0, 0.0), [100.0, 0.0, 0.0]);
        assert_eq!(at(Extend::Pad, whole, 0.0, 1.0), [50.0, 50.0, 0.0]);
        assert_eq!(at(Extend::Pad, whole, -1.0, 0.0), [0.0, 100.0, 0.0]);
        assert_eq!(at(Extend::Pad, whole, 0.0, -1.0), [0.0, 50.0, 50.0]);
        // The point itself has some colour, not an error.
        assert_eq!(at(Extend::Pad, whole, 0.0, 0.0), [100.0, 0.0, 0.0]);
        // A quarter: then the last colour, the first one again, or back.
        let quarter = [0.0, 90.0];
        assert_eq!(at(Extend::Pad, quarter, -1.0, 0.0), [0.0, 0.0, 100.0]);
        assert_eq!(at(Extend::Repeat, quarter, -1.0, 1.0), [0.0, 100.0, 0.0]);
        assert_eq!(at(Extend::Reflect, quarter, 0.0, 1.0), [0.0, 0.0, 100.0]);
        assert_eq!(at(Extend::Reflect, quarter, -1.0, 0.0), [100.0, 0.0, 0.0]);
        // Both angles the same: a sudden change.
        assert_eq!(at(Extend::Pad, [90.0, 90.0], 1.0, 0.1), [100.0, 0.0, 0.0]);
        assert_eq!(at(Extend::Pad, [90.0, 90.0], -1.0, 0.0), [0.0, 0.0, 100.0]);
    }

    #[test]
    fn gradients_far_away() {
        let far = Paint::Linear { line: line(Extend::Repeat), from: [0.0, 0.0], to: [1.0, 0.0] };
        assert_eq!(stops(&line(Extend::Repeat), &far, Rect::new(1e30, 0.0, 1e30, 1.0)).unwrap().len(), 0);
    }
}
