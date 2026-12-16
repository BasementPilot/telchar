//! Outlines of glyphs, whatever the format of the font.

/// A part of an outline, with absolute coordinates in font units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    /// Begins a contour at a point. Contours are always closed.
    Move([f64; 2]),
    /// A line to a point.
    Line([f64; 2]),
    /// A cubic Bézier curve: two control points and the end point.
    Curve([f64; 6]),
}

/// The outline of a glyph. The quadratic curves of TrueType fonts appear as
/// the equivalent cubic ones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outline {
    /// The contours, one after the other.
    pub segments: Vec<Segment>,
}

impl Outline {
    /// Adds another outline, transformed by the matrix `[a b c d e f]`.
    pub(crate) fn add(&mut self, other: &Self, [a, b, c, d, e, f]: [f64; 6]) {
        let map = |x: f64, y: f64| [a * x + c * y + e, b * x + d * y + f];
        self.segments.extend(other.segments.iter().map(|s| match *s {
            Segment::Move([x, y]) => Segment::Move(map(x, y)),
            Segment::Line([x, y]) => Segment::Line(map(x, y)),
            Segment::Curve([p, q, r, s, t, u]) => {
                let ([p, q], [r, s], [t, u]) = (map(p, q), map(r, s), map(t, u));
                Segment::Curve([p, q, r, s, t, u])
            }
        }));
    }

    /// The exact bounding box (xMin, yMin, xMax, yMax); `None` without an
    /// outline.
    #[must_use]
    pub fn bbox(&self) -> Option<[f64; 4]> {
        let mut bbox: Option<[f64; 4]> = None;
        let mut include = |[x, y]: [f64; 2]| {
            let [left, bottom, right, top] = bbox.unwrap_or([x, y, x, y]);
            bbox = Some([left.min(x), bottom.min(y), right.max(x), top.max(y)]);
        };
        let mut from = [0.0, 0.0];
        // The start of a contour counts when something is drawn from there.
        let mut start = None;
        for segment in &self.segments {
            match *segment {
                Segment::Move(p) => {
                    start = Some(p);
                    from = p;
                }
                Segment::Line(p) => {
                    start.take().into_iter().chain([p]).for_each(&mut include);
                    from = p;
                }
                Segment::Curve([a, b, c, d, e, f]) => {
                    start.take().into_iter().chain([[e, f]]).for_each(&mut include);
                    for t in extrema([from[0], a, c, e]).into_iter().chain(extrema([from[1], b, d, f])).flatten() {
                        include([bezier([from[0], a, c, e], t), bezier([from[1], b, d, f], t)]);
                    }
                    from = [e, f];
                }
            }
        }
        bbox
    }

    /// Where a horizontal line at the height `y` is inside of the outline,
    /// from left to right.
    #[must_use]
    pub fn spans(&self, y: f64) -> Vec<(f64, f64)> {
        const STEPS: u32 = 16;
        // Where the outline crosses the line, and in which direction.
        let mut crossings: Vec<(f64, i32)> = Vec::new();
        let mut cross = |[x0, y0]: [f64; 2], [x1, y1]: [f64; 2]| {
            if (y0 <= y) != (y1 <= y) {
                let x = x0 + (x1 - x0) * (y - y0) / (y1 - y0);
                crossings.push((x, if y1 > y0 { 1 } else { -1 }));
            }
        };
        let (mut start, mut from) = ([0.0, 0.0], [0.0, 0.0]);
        for segment in &self.segments {
            match *segment {
                Segment::Move(p) => {
                    cross(from, start);
                    (start, from) = (p, p);
                }
                Segment::Line(p) => {
                    cross(from, p);
                    from = p;
                }
                Segment::Curve([a, b, c, d, e, f]) => {
                    let origin = from;
                    for step in 1..=STEPS {
                        let t = f64::from(step) / f64::from(STEPS);
                        let p = [bezier([origin[0], a, c, e], t), bezier([origin[1], b, d, f], t)];
                        cross(from, p);
                        from = p;
                    }
                }
            }
        }
        cross(from, start);
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut spans = Vec::new();
        let (mut winding, mut left) = (0, 0.0);
        for (x, direction) in crossings {
            if winding == 0 {
                left = x;
            }
            winding += direction;
            if winding == 0 && x > left {
                spans.push((left, x));
            }
        }
        spans
    }
}

/// Where a coordinate of a curve has its extrema, between its ends.
fn extrema([p0, p1, p2, p3]: [f64; 4]) -> [Option<f64>; 2] {
    // The derivative is proportional to a t² + b t + c.
    let (a, b, c) = (p3 - 3.0 * p2 + 3.0 * p1 - p0, 2.0 * (p2 - 2.0 * p1 + p0), p1 - p0);
    let inside = |t: f64| (t > 0.0 && t < 1.0).then_some(t);
    if a.abs() < 1e-9 {
        return [inside(-c / b), None];
    }
    let root = (b * b - 4.0 * a * c).sqrt();
    [inside((-b + root) / (2.0 * a)), inside((-b - root) / (2.0 * a))]
}

fn bezier([p0, p1, p2, p3]: [f64; 4], t: f64) -> f64 {
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_of_a_frame() {
        // A square with a hole.
        let square = |a: f64, b: f64, clockwise: bool| {
            let mut points = vec![[b, a], [b, b], [a, b]];
            if clockwise {
                points.reverse();
            }
            [Segment::Move([a, a])].into_iter().chain(points.into_iter().map(Segment::Line)).collect::<Vec<_>>()
        };
        let outline = Outline { segments: [square(0.0, 100.0, false), square(20.0, 80.0, true)].concat() };
        assert_eq!(outline.spans(50.0), [(0.0, 20.0), (80.0, 100.0)]);
        assert_eq!(outline.spans(10.0), [(0.0, 100.0)]);
        assert!(outline.spans(150.0).is_empty());
        assert_eq!(outline.bbox(), Some([0.0, 0.0, 100.0, 100.0]));
        let mut twice = Outline::default();
        twice.add(&outline, [2.0, 0.0, 0.0, 1.0, 5.0, 0.0]);
        assert_eq!(twice.spans(50.0), [(5.0, 45.0), (165.0, 205.0)]);
        assert!(Outline::default().spans(0.0).is_empty());
    }
}
