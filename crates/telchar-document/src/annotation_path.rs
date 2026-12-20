//! Paths with curves for polygon, polyline and ink annotations (`Path`,
//! ISO 32000-2 Tables 181 and 185).

use crate::annotation::{LineEnding, Point};
use crate::annotation_shapes::{EndingShape, bounds, direction, ending};
use crate::content::ContentBuilder;
use crate::geometry::{Rect, number};
use crate::structure::err;
use telchar_syntax::{Object, Result};

/// The number of straight lines that stand for a curve in entries that have
/// no curves.
const LINES_PER_CURVE: u32 = 16;

/// A part of a [`CurvedPath`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathStep {
    /// A straight line to a point.
    Line(Point),
    /// A cubic Bézier curve: its two control points and its end.
    Curve(Point, Point, Point),
}

impl PathStep {
    fn end(self) -> Point {
        match self {
            Self::Line(end) | Self::Curve(_, _, end) => end,
        }
    }
}

/// A connected path of lines and curves in default user space.
///
/// ```
/// use telchar_document::CurvedPath;
///
/// let path = CurvedPath::new((10.0, 10.0)).line_to((50.0, 10.0)).curve_to((70.0, 10.0), (90.0, 30.0), (90.0, 50.0));
/// assert_eq!(path.steps.len(), 2);
/// let wave = CurvedPath::through(&[(0.0, 0.0), (10.0, 8.0), (20.0, 0.0), (30.0, 8.0)]);
/// assert_eq!(wave.map(|path| path.steps.len()), Some(3));
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct CurvedPath {
    /// Where the path starts.
    pub start: Point,
    /// Its parts.
    pub steps: Vec<PathStep>,
}

fn between(a: Point, b: Point, t: f64) -> Point {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// Both halves of a curve that is divided at `t` (de Casteljau).
fn split([a, b, c, d]: [Point; 4], t: f64) -> ([Point; 4], [Point; 4]) {
    let (ab, bc, cd) = (between(a, b, t), between(b, c, t), between(c, d, t));
    let (abc, bcd) = (between(ab, bc, t), between(bc, cd, t));
    let middle = between(abc, bcd, t);
    ([a, ab, abc, middle], [middle, bcd, cd, d])
}

/// The positions between 0 and 1 where a coordinate of a curve turns round.
fn turns(a: f64, b: f64, c: f64, d: f64) -> Vec<f64> {
    let (square, linear, constant) = (3.0 * (b - c) + d - a, 2.0 * (a - 2.0 * b + c), b - a);
    let roots = if square.abs() < 1e-9 * (1.0 + linear.abs()) {
        vec![-constant / linear]
    } else {
        let root = (linear * linear - 4.0 * square * constant).sqrt();
        vec![(-linear + root) / (2.0 * square), (-linear - root) / (2.0 * square)]
    };
    // Comparisons with NaN are false.
    roots.into_iter().filter(|t| *t > 0.0 && *t < 1.0).collect()
}

impl CurvedPath {
    /// A path that only has a start.
    #[must_use]
    pub fn new(start: Point) -> Self {
        Self { start, steps: Vec::new() }
    }

    /// Adds a straight line.
    #[must_use]
    pub fn line_to(mut self, end: Point) -> Self {
        self.steps.push(PathStep::Line(end));
        self
    }

    /// Adds a cubic Bézier curve with two control points.
    #[must_use]
    pub fn curve_to(mut self, first: Point, second: Point, end: Point) -> Self {
        self.steps.push(PathStep::Curve(first, second, end));
        self
    }

    /// A smooth curve through all points, for example those of a pen
    /// (a Catmull-Rom spline). `None` without points.
    #[must_use]
    pub fn through(points: &[Point]) -> Option<Self> {
        let (&start, rest) = points.split_first()?;
        let at = |i: usize| points[i.min(points.len() - 1)];
        let tangent = |before: Point, after: Point| ((after.0 - before.0) / 6.0, (after.1 - before.1) / 6.0);
        let steps = rest.iter().enumerate().map(|(i, &to)| {
            let from = at(i);
            let (out, into) = (tangent(at(i.saturating_sub(1)), to), tangent(from, at(i + 2)));
            PathStep::Curve((from.0 + out.0, from.1 + out.1), (to.0 - into.0, to.1 - into.1), to)
        });
        Some(Self { start, steps: steps.collect() })
    }

    /// The path as straight lines, where each curve becomes several lines.
    #[must_use]
    pub fn points(&self) -> Vec<Point> {
        self.points_with(LINES_PER_CURVE)
    }

    /// The path as straight lines, with `lines` for each curve.
    pub(crate) fn points_with(&self, lines: u32) -> Vec<Point> {
        let mut out = vec![self.start];
        for (from, step) in self.parts() {
            if let PathStep::Curve(b, c, d) = step {
                let inner = (1..lines).map(|i| f64::from(i) / f64::from(lines));
                out.extend(inner.map(|t| split([from, b, c, d], t).0[3]));
            }
            out.push(step.end());
        }
        out
    }

    /// The steps with the points where they begin.
    fn parts(&self) -> impl Iterator<Item = (Point, PathStep)> {
        let starts = std::iter::once(self.start).chain(self.steps.iter().map(|s| s.end()));
        starts.zip(self.steps.iter().copied())
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.steps.is_empty() {
            return Err(err("a path needs at least one line or curve (Path, Table 181)"));
        }
        let is_finite = |p: Point| p.0.is_finite() && p.1.is_finite();
        let valid = self.steps.iter().all(|step| match *step {
            PathStep::Line(end) => is_finite(end),
            PathStep::Curve(b, c, d) => is_finite(b) && is_finite(c) && is_finite(d),
        });
        if valid && is_finite(self.start) { Ok(()) } else { Err(err("the points of an annotation shall be finite")) }
    }

    /// The smallest rectangle around the path.
    pub(crate) fn bounds(&self) -> Rect {
        let mut points = vec![self.start];
        for (a, step) in self.parts() {
            points.push(step.end());
            if let PathStep::Curve(b, c, d) = step {
                let all = [turns(a.0, b.0, c.0, d.0), turns(a.1, b.1, c.1, d.1)].concat();
                points.extend(all.into_iter().map(|t| split([a, b, c, d], t).0[3]));
            }
        }
        bounds(points).unwrap_or(Rect { llx: self.start.0, lly: self.start.1, urx: self.start.0, ury: self.start.1 })
    }

    /// Adds the path to the current one of a content stream.
    pub(crate) fn draw(&self, content: &mut ContentBuilder) {
        content.move_to(self.start.0, self.start.1);
        for step in &self.steps {
            match *step {
                PathStep::Line((x, y)) => content.line_to(x, y),
                PathStep::Curve(b, c, d) => content.curve_to(b.0, b.1, c.0, c.1, d.0, d.1),
            };
        }
    }

    /// The value of `Path`: the operands of `m`, `l` and `c`.
    pub(crate) fn to_object(&self) -> Object {
        let operands =
            |points: &[Point]| Object::Array(points.iter().flat_map(|p| [number(p.0), number(p.1)]).collect());
        let steps = self.steps.iter().map(|step| match *step {
            PathStep::Line(end) => operands(&[end]),
            PathStep::Curve(b, c, d) => operands(&[b, c, d]),
        });
        Object::Array(std::iter::once(operands(&[self.start])).chain(steps).collect())
    }

    /// Reads the operands of `m`, `l` and `c`.
    pub(crate) fn from_operands(segments: &[Vec<f64>]) -> Option<Self> {
        let (start, rest) = segments.split_first()?;
        let &[x, y] = start.as_slice() else { return None };
        let mut path = Self::new((x, y));
        for segment in rest {
            path = match segment[..] {
                [x, y] => path.line_to((x, y)),
                [a, b, c, d, e, f] => path.curve_to((a, b), (c, d), (e, f)),
                _ => return None,
            };
        }
        Some(path)
    }

    fn reversed(&self) -> Self {
        let parts: Vec<_> = self.parts().collect();
        let start = self.steps.last().map_or(self.start, |s| s.end());
        let steps = parts.into_iter().rev().map(|(from, step)| match step {
            PathStep::Line(_) => PathStep::Line(from),
            PathStep::Curve(b, c, _) => PathStep::Curve(c, b, from),
        });
        Self { start, steps: steps.collect() }
    }

    /// Adds an ending of this style and makes the path shorter, so that it
    /// does not reach into the ending.
    fn end_with(&mut self, style: LineEnding, width: f64) -> EndingShape {
        let Some((from, step)) = self.parts().last() else { return EndingShape::Nothing };
        let at = step.end();
        let curve = match step {
            PathStep::Line(end) => [from, between(from, end, 1.0 / 3.0), between(from, end, 2.0 / 3.0), end],
            PathStep::Curve(b, c, d) => [from, b, c, d],
        };
        let shorter = ending(style, at, (1.0, 0.0), width).1;
        let distance = |p: Point| (at.0 - p.0).hypot(at.1 - p.1);
        let mut towards = at;
        if shorter > 0.0 {
            // The point in this distance from the end.
            let (mut low, mut high) = (0.0, 1.0);
            for _ in 0..40 {
                let middle = (low + high) / 2.0;
                if distance(split(curve, middle).0[3]) > shorter {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            let kept = split(curve, low).0;
            towards = kept[3];
            if let Some(last) = self.steps.last_mut() {
                *last = match step {
                    PathStep::Line(_) => PathStep::Line(kept[3]),
                    PathStep::Curve(..) => PathStep::Curve(kept[1], kept[2], kept[3]),
                };
            }
        }
        // The tangent, if the direction is not known yet.
        let before = [towards, curve[2], curve[1], curve[0]].into_iter().find(|p| distance(*p) > 1e-6).unwrap_or(at);
        ending(style, at, direction(before, at), width).0
    }

    /// The endings of the path, and the path between them.
    pub(crate) fn with_endings(&self, (start, end): (LineEnding, LineEnding), width: f64) -> ([EndingShape; 2], Self) {
        let mut path = self.clone();
        let end = path.end_with(end, width);
        let mut path = path.reversed();
        let start = path.end_with(start, width);
        ([start, end], path.reversed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arc() -> CurvedPath {
        CurvedPath::new((0.0, 0.0)).curve_to((0.0, 40.0), (40.0, 40.0), (40.0, 0.0))
    }

    #[test]
    fn bounds_of_curves() {
        // The control points lie outside.
        let r = arc().bounds();
        assert!((r.ury - 30.0).abs() < 1e-9 && r.llx == 0.0 && r.urx == 40.0 && r.lly == 0.0, "{r:?}");
        let overshoot = CurvedPath::new((0.0, 0.0)).curve_to((-10.0, 0.0), (20.0, 0.0), (10.0, 0.0)).bounds();
        assert!(overshoot.llx < -1.0 && overshoot.llx > -10.0 && overshoot.urx > 11.0 && overshoot.urx < 20.0);
        let line = CurvedPath::new((5.0, 6.0)).line_to((1.0, 2.0)).bounds();
        assert_eq!(line, Rect { llx: 1.0, lly: 2.0, urx: 5.0, ury: 6.0 });
        // Every flattened point is inside.
        assert!(arc().points().iter().all(|p| p.0 >= r.llx && p.0 <= r.urx && p.1 >= r.lly && p.1 <= r.ury + 1e-9));
    }

    #[test]
    fn operands_are_read_back() {
        let path = arc().line_to((50.0, 5.0));
        let Object::Array(items) = path.to_object() else { panic!() };
        let operands: Vec<Vec<f64>> =
            items.iter().map(|o| o.as_array().unwrap().iter().map(|n| n.as_number().unwrap()).collect()).collect();
        assert_eq!(operands.iter().map(Vec::len).collect::<Vec<_>>(), [2, 6, 2]);
        assert_eq!(CurvedPath::from_operands(&operands), Some(path.clone()));
        assert_eq!(path.reversed().reversed(), path);
        for wrong in [vec![], vec![vec![1.0; 6]], vec![vec![1.0; 2], vec![1.0; 4]]] {
            assert_eq!(CurvedPath::from_operands(&wrong), None);
        }
    }

    #[test]
    fn endings_shorten_curves() {
        let (shapes, path) = arc().with_endings((LineEnding::None, LineEnding::ClosedArrow), 1.0);
        assert!(shapes[0].bounds().is_none() && shapes[1].bounds().is_some());
        // An arrow of line width 1 is 8 long.
        let end = path.steps[0].end();
        assert!(((end.0 - 40.0).hypot(end.1) - 8.0).abs() < 1e-6 && path.start == (0.0, 0.0));
        // Endings that are longer than the path, and paths without length.
        let (_, short) = CurvedPath::new((0.0, 0.0))
            .line_to((1.0, 0.0))
            .with_endings((LineEnding::ClosedArrow, LineEnding::ClosedArrow), 1.0);
        assert!(short.check().is_ok());
        let (_, dot) = CurvedPath::new((3.0, 3.0))
            .curve_to((3.0, 3.0), (3.0, 3.0), (3.0, 3.0))
            .with_endings((LineEnding::Circle, LineEnding::OpenArrow), 1.0);
        assert!(dot.check().is_ok());
    }

    #[test]
    fn smooth_curves() {
        assert_eq!(CurvedPath::through(&[]), None);
        assert!(CurvedPath::through(&[(1.0, 1.0)]).unwrap().check().is_err());
        // Points on a line stay there.
        let line = CurvedPath::through(&[(0.0, 0.0), (6.0, 6.0), (12.0, 12.0)]).unwrap();
        assert!(line.points().iter().all(|(x, y)| (x - y).abs() < 1e-9));
        assert_eq!(line.points().len(), 33);
        assert!(CurvedPath::new((0.0, 0.0)).line_to((f64::NAN, 0.0)).check().is_err());
    }
}
