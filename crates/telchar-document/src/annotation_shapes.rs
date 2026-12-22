//! Shapes for the appearances of annotations (ISO 32000-2 12.5.6): line
//! endings, clouds, marked text and icons.

use crate::annotation::{LineEnding, NoteIcon, Point, Quad, TextMarkup};
use crate::appearance::DeviceColor;
use crate::content::{ContentBuilder, FillRule, LineCap, LineJoin};
use crate::geometry::Rect;

/// The smallest rectangle around some points.
pub(crate) fn bounds(points: impl IntoIterator<Item = Point>) -> Option<Rect> {
    points.into_iter().fold(None, |area: Option<Rect>, (x, y)| {
        Some(area.map_or(Rect { llx: x, lly: y, urx: x, ury: y }, |r| Rect {
            llx: r.llx.min(x),
            lly: r.lly.min(y),
            urx: r.urx.max(x),
            ury: r.ury.max(y),
        }))
    })
}

/// A rectangle made larger by `by` at each side.
pub(crate) fn grown(r: Rect, by: f64) -> Rect {
    Rect { llx: r.llx - by, lly: r.lly - by, urx: r.urx + by, ury: r.ury + by }
}

pub(crate) fn union(a: Rect, b: Rect) -> Rect {
    Rect { llx: a.llx.min(b.llx), lly: a.lly.min(b.lly), urx: a.urx.max(b.urx), ury: a.ury.max(b.ury) }
}

/// The direction from `a` to `b`, or to the right if they are equal.
pub(crate) fn direction(a: Point, b: Point) -> Point {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx.hypot(dy);
    if length > 0.0 { (dx / length, dy / length) } else { (1.0, 0.0) }
}

/// The point `along` from `p` in a direction and `across` to its left.
pub(crate) fn offset(p: Point, (dx, dy): Point, along: f64, across: f64) -> Point {
    (p.0 + dx * along - dy * across, p.1 + dy * along + dx * across)
}

pub(crate) fn polyline(content: &mut ContentBuilder, points: &[Point]) {
    for (i, &(x, y)) in points.iter().enumerate() {
        if i == 0 {
            content.move_to(x, y);
        } else {
            content.line_to(x, y);
        }
    }
}

/// A line ending in its place.
pub(crate) enum EndingShape {
    Nothing,
    Open(Vec<Point>),
    Closed(Vec<Point>),
    Circle(Point, f64),
}

/// The shape of an ending at `at`, where a line of this width arrives in the
/// direction `towards`, and how much shorter the line becomes.
pub(crate) fn ending(ending: LineEnding, at: Point, towards: Point, width: f64) -> (EndingShape, f64) {
    let radius = 2.5 * width + 1.5;
    // Arrowheads with an angle of 60 degrees.
    let (length, half) = (radius * 2.0, radius * 2.0 / 3f64.sqrt());
    let p = |along, across| offset(at, towards, along, across);
    match ending {
        LineEnding::None => (EndingShape::Nothing, 0.0),
        LineEnding::Square => (
            EndingShape::Closed(vec![p(-radius, -radius), p(radius, -radius), p(radius, radius), p(-radius, radius)]),
            radius,
        ),
        LineEnding::Circle => (EndingShape::Circle(at, radius), radius),
        LineEnding::Diamond => {
            (EndingShape::Closed(vec![p(-radius, 0.0), p(0.0, -radius), p(radius, 0.0), p(0.0, radius)]), radius)
        }
        LineEnding::OpenArrow => (EndingShape::Open(vec![p(-length, half), at, p(-length, -half)]), 0.0),
        LineEnding::ClosedArrow => (EndingShape::Closed(vec![p(-length, half), at, p(-length, -half)]), length),
        LineEnding::Butt => (EndingShape::Open(vec![p(0.0, radius), p(0.0, -radius)]), 0.0),
        LineEnding::ReverseOpenArrow => (EndingShape::Open(vec![p(length, half), at, p(length, -half)]), 0.0),
        LineEnding::ReverseClosedArrow => (EndingShape::Closed(vec![p(length, half), at, p(length, -half)]), 0.0),
        // 30 degrees clockwise from perpendicular.
        LineEnding::Slash => {
            let (along, across) = (radius * 0.5, radius * 0.75f64.sqrt());
            (EndingShape::Open(vec![p(along, across), p(-along, -across)]), 0.0)
        }
    }
}

impl EndingShape {
    pub(crate) fn bounds(&self) -> Option<Rect> {
        match self {
            Self::Nothing => None,
            Self::Open(points) | Self::Closed(points) => bounds(points.iter().copied()),
            Self::Circle((x, y), r) => Some(Rect { llx: x - r, lly: y - r, urx: x + r, ury: y + r }),
        }
    }

    /// Draws it with the current stroking colour, and the current fill
    /// colour if it is filled.
    pub(crate) fn draw(&self, content: &mut ContentBuilder, stroked: bool, filled: bool) {
        match self {
            Self::Nothing => return,
            Self::Open(points) => {
                polyline(content, points);
                if stroked {
                    content.stroke();
                } else {
                    content.end_path();
                }
                return;
            }
            Self::Closed(points) => {
                polyline(content, points);
                content.close_path();
            }
            Self::Circle((x, y), r) => {
                content.ellipse(*x, *y, *r, *r);
            }
        }
        paint(content, stroked, filled);
    }
}

/// Paints the current closed path.
pub(crate) fn paint(content: &mut ContentBuilder, stroked: bool, filled: bool) {
    match (stroked, filled) {
        (true, true) => content.fill_stroke(FillRule::NonZero),
        (true, false) => content.stroke(),
        (false, true) => content.fill(FillRule::NonZero),
        (false, false) => content.end_path(),
    };
}

/// The radius of the arcs of a cloud with this intensity (Table 169).
pub(crate) fn cloud_radius(intensity: f64) -> f64 {
    2.0 + 3.0 * intensity
}

/// Adds a closed path of semicircles that stand on the edges of a polygon,
/// with at most this radius, curving outwards. Very long outlines get larger
/// semicircles, which nobody can tell apart at that size.
pub(crate) fn cloud(content: &mut ContentBuilder, corners: &[Point], radius: f64) {
    const MAX_ARCS: f64 = 10_000.0;
    let next = |i: usize| corners[(i + 1) % corners.len()];
    let outline: f64 = corners.iter().enumerate().map(|(i, p)| (next(i).0 - p.0).hypot(next(i).1 - p.1)).sum();
    let radius = radius.max(outline / (2.0 * MAX_ARCS));
    let area: f64 = corners.iter().enumerate().map(|(i, p)| p.0 * next(i).1 - next(i).0 * p.1).sum();
    // To the right of the edges of a counterclockwise polygon.
    let outwards = if area < 0.0 { 1.0 } else { -1.0 };
    let mut started = false;
    for (i, &from) in corners.iter().enumerate() {
        let to = next(i);
        let length = (to.0 - from.0).hypot(to.1 - from.1);
        if length <= 0.0 {
            continue;
        }
        if !started {
            content.move_to(from.0, from.1);
            started = true;
        }
        let towards = direction(from, to);
        // A tolerance for rounding, so that equal edges get equal arcs.
        let count = (length / (2.0 * radius) - 1e-9).ceil().clamp(1.0, MAX_ARCS);
        let r = length / count / 2.0;
        let k = r * KAPPA;
        for n in 0..count as usize {
            let middle = offset(from, towards, (2 * n + 1) as f64 * r, 0.0);
            let p = |along: f64, up: f64| offset(middle, towards, along, up * outwards);
            for [a, b, c] in [[p(-r, k), p(-k, r), p(0.0, r)], [p(k, r), p(r, k), p(r, 0.0)]] {
                content.curve_to(a.0, a.1, b.0, b.1, c.0, c.1);
            }
        }
    }
    if started {
        content.close_path();
    }
}

/// The distance of control points that approximate a quarter of a circle.
const KAPPA: f64 = 0.552_284_75;

/// Points on an ellipse in equal distances of about `step`.
pub(crate) fn ellipse_points(area: Rect, step: f64) -> Vec<Point> {
    const FINE: usize = 3600;
    let (cx, cy) = ((area.llx + area.urx) / 2.0, (area.lly + area.ury) / 2.0);
    let at = |i: usize, n: usize| {
        let angle = std::f64::consts::TAU * i as f64 / n as f64;
        (cx + area.width() / 2.0 * angle.cos(), cy + area.height() / 2.0 * angle.sin())
    };
    let fine: Vec<Point> = (0..=FINE).map(|i| at(i, FINE)).collect();
    let mut travelled = vec![0.0];
    for pair in fine.windows(2) {
        let last = travelled.last().copied().unwrap_or(0.0);
        travelled.push(last + (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1));
    }
    let total = travelled.last().copied().unwrap_or(0.0);
    let count = (total / step).ceil().clamp(6.0, 360.0) as usize;
    (0..count)
        .map(|i| {
            let wanted = total * i as f64 / count as f64;
            fine[travelled.partition_point(|&t| t < wanted).min(FINE)]
        })
        .collect()
}

/// The number of points in the waves of one annotation.
const MAX_WAVES: usize = 500_000;

/// Marks text in quadrilaterals. The current colours are set.
pub(crate) fn mark_texts(content: &mut ContentBuilder, markup: TextMarkup, quads: &[Quad]) {
    let waves = (MAX_WAVES / quads.len().max(1)).clamp(2, 20_000);
    quads.iter().for_each(|quad| mark_text(content, markup, quad, waves));
}

fn mark_text(content: &mut ContentBuilder, markup: TextMarkup, quad: &Quad, waves: usize) {
    let [a, b, c, d] = quad.0;
    let height = (((d.0 - a.0).hypot(d.1 - a.1)) + ((c.0 - b.0).hypot(c.1 - b.1))) / 2.0;
    // A point above the lower edge, as fractions of its length and the height.
    let at = |along: f64, up: f64| {
        let mix = |p: Point, q: Point, t: f64| (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t);
        mix(mix(a, b, along), mix(d, c, along), up)
    };
    match markup {
        TextMarkup::Highlight => {
            polyline(content, &quad.0);
            content.close_path().fill(FillRule::NonZero);
        }
        TextMarkup::Underline | TextMarkup::StrikeOut => {
            let up = if markup == TextMarkup::Underline { 0.08 } else { 0.42 };
            content.line_width(height * 0.06);
            polyline(content, &[at(0.0, up), at(1.0, up)]);
            content.stroke();
        }
        TextMarkup::Squiggly => {
            let length = (b.0 - a.0).hypot(b.1 - a.1);
            let count = (length / (height * 0.12).max(0.5)).ceil().clamp(2.0, waves as f64) as usize;
            content.line_width(height * 0.05).line_join(LineJoin::Round);
            let points: Vec<Point> =
                (0..=count).map(|i| at(i as f64 / count as f64, if i % 2 == 0 { 0.04 } else { 0.14 })).collect();
            polyline(content, &points);
            content.stroke();
        }
    }
}

/// A caret in a rectangle. The current fill colour is set.
pub(crate) fn caret(content: &mut ContentBuilder, r: Rect) {
    let x = (r.llx + r.urx) / 2.0;
    let y = r.lly + r.height() * 0.25;
    content.move_to(r.llx, r.lly).curve_to(x, r.lly, x, y, x, r.ury);
    content.curve_to(x, y, x, r.lly, r.urx, r.lly).close_path().fill(FillRule::NonZero);
}

/// A paragraph sign in a rectangle. The current colours are set.
pub(crate) fn pilcrow(content: &mut ContentBuilder, r: Rect) {
    let (w, h) = (r.width(), r.height());
    let x = |t: f64| r.llx + t * w;
    let y = |t: f64| r.lly + t * h;
    content.line_width(w * 0.12);
    content.move_to(x(0.55), y(1.0)).line_to(x(0.35), y(1.0));
    content.curve_to(x(-0.1), y(1.0), x(-0.1), y(0.5), x(0.35), y(0.5));
    content.line_to(x(0.55), y(0.5)).close_path().fill(FillRule::NonZero);
    content.move_to(x(0.55), y(0.0)).line_to(x(0.55), y(0.97)).stroke();
    content.move_to(x(0.82), y(0.0)).line_to(x(0.82), y(0.97)).stroke();
    content.move_to(x(0.5), y(0.97)).line_to(x(1.0), y(0.97)).stroke();
}

/// The size of the icon of a note, as in other viewers.
pub(crate) const NOTE_SIZE: f64 = 20.0;

/// Draws the icon of a note into the square of [`NOTE_SIZE`] at the origin.
pub(crate) fn note_icon(c: &mut ContentBuilder, icon: NoteIcon, color: Option<DeviceColor>) {
    const INK: f64 = 0.15;
    let fill = |c: &mut ContentBuilder| {
        color.unwrap_or(DeviceColor::WHITE).fill(c);
    };
    let sheet = |c: &mut ContentBuilder| {
        c.move_to(3.0, 1.0).line_to(17.0, 1.0).line_to(17.0, 14.5).line_to(12.5, 19.0).line_to(3.0, 19.0);
        paint_closed(c, color.is_some());
    };
    c.line_width(1.2).line_cap(LineCap::Round).line_join(LineJoin::Round).stroke_gray(INK);
    fill(c);
    match icon {
        NoteIcon::Note => {
            sheet(c);
            c.move_to(12.5, 19.0).line_to(12.5, 14.5).line_to(17.0, 14.5).stroke();
            for y in [11.0, 8.0, 5.0] {
                c.move_to(6.0, y).line_to(14.0, y).stroke();
            }
        }
        NoteIcon::Comment => {
            c.move_to(3.0, 18.5).line_to(17.0, 18.5).curve_to(18.4, 18.5, 19.0, 17.9, 19.0, 16.5).line_to(19.0, 8.0);
            c.curve_to(19.0, 6.6, 18.4, 6.0, 17.0, 6.0).line_to(10.0, 6.0).line_to(5.0, 1.5).line_to(5.5, 6.0);
            c.line_to(3.0, 6.0).curve_to(1.6, 6.0, 1.0, 6.6, 1.0, 8.0).line_to(1.0, 16.5);
            c.curve_to(1.0, 17.9, 1.6, 18.5, 3.0, 18.5);
            paint_closed(c, color.is_some());
            for y in [14.0, 10.5] {
                c.move_to(5.0, y).line_to(15.0, y).stroke();
            }
        }
        NoteIcon::Key => {
            c.move_to(9.0, 11.2).line_to(18.5, 11.2).line_to(18.5, 6.0).line_to(16.0, 6.0).line_to(16.0, 8.8);
            c.line_to(14.0, 8.8).line_to(14.0, 6.5).line_to(11.5, 6.5).line_to(11.5, 8.8).line_to(9.0, 8.8);
            paint_closed(c, color.is_some());
            c.ellipse(5.5, 10.0, 4.3, 4.3);
            paint(c, true, color.is_some());
            c.fill_gray(INK).ellipse(4.3, 10.0, 1.2, 1.2).fill(FillRule::NonZero);
        }
        NoteIcon::Help => {
            c.ellipse(10.0, 10.0, 9.0, 9.0);
            paint(c, true, color.is_some());
            c.line_width(2.0).move_to(6.8, 12.6).curve_to(6.8, 17.0, 13.2, 17.0, 13.2, 12.8);
            c.curve_to(13.2, 10.4, 10.0, 10.6, 10.0, 7.6).stroke();
            c.fill_gray(INK).ellipse(10.0, 4.4, 1.2, 1.2).fill(FillRule::NonZero);
        }
        NoteIcon::Paragraph => {
            c.ellipse(10.0, 10.0, 9.0, 9.0);
            paint(c, true, color.is_some());
            c.fill_gray(INK);
            pilcrow(c, Rect::new(6.0, 4.5, 14.0, 15.5));
        }
        NoteIcon::NewParagraph => {
            c.move_to(10.0, 19.0).line_to(2.0, 11.0).line_to(18.0, 11.0);
            paint_closed(c, color.is_some());
            c.fill_gray(INK);
            c.line_width(1.5).move_to(3.5, 1.2).line_to(3.5, 8.2).line_to(8.5, 1.2).line_to(8.5, 8.2).stroke();
            c.move_to(12.0, 1.2).line_to(12.0, 8.2).line_to(14.5, 8.2);
            c.curve_to(17.5, 8.2, 17.5, 4.4, 14.5, 4.4).line_to(12.0, 4.4).stroke();
        }
        NoteIcon::Insert => {
            c.move_to(10.0, 18.5).line_to(1.5, 1.5).line_to(18.5, 1.5);
            paint_closed(c, color.is_some());
        }
    }
}

fn paint_closed(c: &mut ContentBuilder, filled: bool) {
    c.close_path();
    paint(c, true, filled);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn endings_table_179() {
        let right = (1.0, 0.0);
        let points = |e| match ending(e, (10.0, 0.0), right, 1.0).0 {
            EndingShape::Open(p) | EndingShape::Closed(p) => p,
            _ => vec![],
        };
        // Arrows point at the end of the line, reverse ones open there.
        assert!(points(LineEnding::OpenArrow).iter().all(|p| p.0 <= 10.0));
        assert!(points(LineEnding::ReverseOpenArrow).iter().all(|p| p.0 >= 10.0));
        assert!(points(LineEnding::OpenArrow).iter().any(|&p| close(p, (10.0, 0.0))));
        // Clockwise from perpendicular: the upper end leans to the right.
        let slash = points(LineEnding::Slash);
        assert!(slash[0].0 > 10.0 && slash[0].1 > 0.0);
        let slope = (slash[0].0 - 10.0) / slash[0].1;
        assert!((slope.atan().to_degrees() - 30.0).abs() < 1e-9);
        assert!(ending(LineEnding::None, (0.0, 0.0), right, 1.0).0.bounds().is_none());
    }

    #[test]
    fn clouds_curve_outwards() {
        let square = [(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)];
        let mut reversed = square;
        reversed.reverse();
        for corners in [square, reversed] {
            let mut c = ContentBuilder::new();
            cloud(&mut c, &corners, 5.0);
            c.stroke();
            let data = c.finish().unwrap();
            let ops = crate::content::parse_content(&data).unwrap();
            assert_eq!(ops.iter().filter(|o| o.operator == b"c").count(), 4 * 4 * 2);
            let points = ops.iter().filter(|o| o.operator == b"c").flat_map(|o| {
                let v: Vec<f64> = o.operands.iter().filter_map(|n| n.as_number()).collect();
                vec![(v[0], v[1]), (v[2], v[3]), (v[4], v[5])]
            });
            let area = bounds(points).unwrap();
            assert!(close((area.llx, area.lly), (-5.0, -5.0)) && close((area.urx, area.ury), (45.0, 45.0)), "{area:?}");
        }
    }

    #[test]
    fn ellipses_have_even_points() {
        let points = ellipse_points(Rect::new(0.0, 0.0, 200.0, 50.0), 10.0);
        for pair in points.windows(2) {
            let d = (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1);
            assert!(d > 8.0 && d < 11.0, "{d}");
        }
    }
}
