//! Paths (ISO 32000-2 8.5.2), and lines in place of their curves.

use crate::changes::{hash_numbers, hash_of};
use telchar_document::{Matrix, Rect};
use telchar_fonts::{Outline, Segment};
use std::hash::Hasher;
use std::rc::Rc;

pub(crate) type Point = (f64, f64);

/// Upper bound on the lines that stand for one curve.
const MAX_STEPS: f64 = 256.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Step {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Path {
    pub(crate) steps: Vec<Step>,
}

/// A path that many items can have, with what is calculated only once.
#[derive(Debug)]
pub(crate) struct SharedPath {
    path: Path,
    /// Equal paths have the same.
    pub(crate) hash: u64,
    /// Around all points. `None` if there are none.
    pub(crate) extent: Option<[f64; 4]>,
    /// Whether it is the outline of a glyph, which is often painted again.
    pub(crate) is_glyph: bool,
}

impl std::ops::Deref for SharedPath {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

/// A subpath of straight lines.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Polyline {
    pub(crate) points: Vec<Point>,
    /// For every point, whether it is inside of a curve and no corner.
    pub(crate) smooth: Vec<bool>,
    pub(crate) closed: bool,
}

impl Polyline {
    fn push(&mut self, point: Point, smooth: bool) {
        self.points.push(point);
        self.smooth.push(smooth);
    }
}

impl Path {
    pub(crate) fn shared(self) -> Rc<SharedPath> {
        Rc::new(self.measured())
    }

    /// The outline of a glyph.
    pub(crate) fn glyph(outline: &Outline) -> Rc<SharedPath> {
        Rc::new(SharedPath { is_glyph: true, ..Self::of_outline(outline).measured() })
    }

    fn measured(self) -> SharedPath {
        let mut points: Vec<Point> = Vec::with_capacity(self.steps.len());
        let hash = hash_of(|to| {
            for step in &self.steps {
                let start = points.len();
                match *step {
                    Step::Move(p) => points.push(p),
                    Step::Line(p) => points.push(p),
                    Step::Curve(a, b, c) => points.extend([a, b, c]),
                    Step::Close => {}
                }
                to.write_u8(match step {
                    Step::Move(_) => 0,
                    Step::Line(_) => 1,
                    Step::Curve(..) => 2,
                    Step::Close => 3,
                });
                points[start..].iter().for_each(|&(x, y)| hash_numbers(&[x, y], to));
            }
        });
        // NaN would not be in the extent.
        let is_finite = points.iter().all(|p| p.0.is_finite() && p.1.is_finite());
        let extent = if is_finite { extent(&points) } else { Some([f64::NAN; 4]) };
        SharedPath { path: self, hash, extent, is_glyph: false }
    }

    pub(crate) fn rect(r: &Rect) -> Self {
        let mut out = Self::default();
        out.add_rect(r.llx, r.lly, r.width(), r.height());
        out
    }

    pub(crate) fn add_rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        self.steps.extend([
            Step::Move((x, y)),
            Step::Line((x + w, y)),
            Step::Line((x + w, y + h)),
            Step::Line((x, y + h)),
            Step::Close,
        ]);
    }

    fn of_outline(outline: &Outline) -> Self {
        let mut steps = Vec::with_capacity(outline.segments.len() + 4);
        for segment in &outline.segments {
            match *segment {
                Segment::Move([x, y]) => {
                    if !steps.is_empty() {
                        steps.push(Step::Close);
                    }
                    steps.push(Step::Move((x, y)));
                }
                Segment::Line([x, y]) => steps.push(Step::Line((x, y))),
                Segment::Curve([a, b, c, d, e, f]) => steps.push(Step::Curve((a, b), (c, d), (e, f))),
            }
        }
        if !steps.is_empty() {
            steps.push(Step::Close);
        }
        Self { steps }
    }

    pub(crate) fn transformed(&self, m: &Matrix) -> Self {
        let at = |p: Point| m.apply(p.0, p.1);
        let steps = self.steps.iter().map(|step| match *step {
            Step::Move(p) => Step::Move(at(p)),
            Step::Line(p) => Step::Line(at(p)),
            Step::Curve(a, b, c) => Step::Curve(at(a), at(b), at(c)),
            Step::Close => Step::Close,
        });
        Self { steps: steps.collect() }
    }

    /// The subpaths with lines that are at most about `tolerance` away from
    /// the curves. Subpaths that consist of a single open point are left out
    /// (8.5.3.2, 8.5.3.3).
    pub(crate) fn flattened(&self, tolerance: f64) -> Vec<Polyline> {
        let mut out: Vec<Polyline> = Vec::new();
        let mut current = Polyline::default();
        let mut at = (0.0, 0.0);
        let finish = |current: &mut Polyline, out: &mut Vec<Polyline>| {
            let done = std::mem::take(current);
            if done.closed || done.points.len() > 1 {
                out.push(done);
            }
        };
        for step in &self.steps {
            if current.points.is_empty() && !matches!(step, Step::Move(_) | Step::Close) {
                // After `h`, a new subpath begins at the same point.
                current.push(at, false);
            }
            match *step {
                Step::Move(p) => {
                    finish(&mut current, &mut out);
                    current.push(p, false);
                    at = p;
                }
                Step::Line(p) => {
                    current.push(p, false);
                    at = p;
                }
                Step::Curve(b, c, d) => {
                    flatten(at, b, c, d, tolerance, &mut current);
                    at = d;
                }
                Step::Close => {
                    if let Some(&start) = current.points.first() {
                        current.closed = true;
                        at = start;
                        finish(&mut current, &mut out);
                    }
                }
            }
        }
        finish(&mut current, &mut out);
        out
    }

    /// The same as polygons.
    pub(crate) fn polygons(&self, tolerance: f64) -> Vec<Vec<Point>> {
        self.flattened(tolerance).into_iter().map(|line| line.points).collect()
    }
}

fn between(a: Point, b: Point, t: f64) -> Point {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn flatten(a: Point, b: Point, c: Point, d: Point, tolerance: f64, out: &mut Polyline) {
    let bend = |p: Point, q: Point, r: Point| (p.0 - 2.0 * q.0 + r.0).hypot(p.1 - 2.0 * q.1 + r.1);
    let steps = (0.75 * bend(a, b, c).max(bend(b, c, d)) / tolerance).sqrt().ceil();
    // NaN is not at least 1.
    let steps = if steps >= 1.0 { steps.min(MAX_STEPS) as u32 } else { 1 };
    for i in 1..steps {
        let t = f64::from(i) / f64::from(steps);
        let (p, q, r) = (between(a, b, t), between(b, c, t), between(c, d, t));
        out.push(between(between(p, q, t), between(q, r, t), t), true);
    }
    out.push(d, false);
}

/// The smallest upright rectangle around points: the lowest x and y, and the
/// highest ones.
pub(crate) fn extent<'a>(points: impl IntoIterator<Item = &'a Point>) -> Option<[f64; 4]> {
    points.into_iter().fold(None, |r: Option<[f64; 4]>, &(x, y)| {
        let [a, b, c, d] = r.unwrap_or([x, y, x, y]);
        Some([a.min(x), b.min(y), c.max(x), d.max(y)])
    })
}

/// How much a matrix enlarges areas, as a factor for lengths.
pub(crate) fn scale_of(m: &Matrix) -> f64 {
    (m.a * m.d - m.b * m.c).abs().sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_become_lines_near_them() {
        // A quarter of a circle.
        let k = 0.552_284_75;
        let path = Path {
            steps: vec![Step::Move((1.0, 0.0)), Step::Curve((1.0, k), (k, 1.0), (0.0, 1.0)), Step::Line((0.0, 0.0))],
        };
        let lines = path.flattened(0.001);
        assert_eq!(lines.len(), 1);
        let points = &lines[0].points;
        assert!(points.len() > 5 && points.len() < 60, "{}", points.len());
        for pair in points[..points.len() - 1].windows(2) {
            let middle = between(pair[0], pair[1], 0.5);
            assert!((middle.0.hypot(middle.1) - 1.0).abs() < 0.0015);
        }
        // Only the points inside of the curve are smooth.
        assert_eq!(lines[0].smooth.iter().filter(|s| !**s).count(), 3);
    }

    #[test]
    fn subpaths_8_5_2() {
        let p = |x: f64| (x, 0.0);
        // After `h`, lines continue at the start; a last `m` draws nothing.
        let steps = vec![
            Step::Close,
            Step::Move(p(1.0)),
            Step::Line(p(2.0)),
            Step::Close,
            Step::Line(p(3.0)),
            Step::Move(p(9.0)),
        ];
        let lines = Path { steps }.flattened(0.1);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].closed && !lines[1].closed);
        assert_eq!(lines[1].points, [p(1.0), p(3.0)]);
        let nan = Path { steps: vec![Step::Curve(p(f64::NAN), p(1.0), p(f64::INFINITY))] };
        assert!(nan.flattened(0.1)[0].points.len() <= 257);
    }
}
