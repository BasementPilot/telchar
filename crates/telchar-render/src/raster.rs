//! Scan conversion (ISO 32000-2 10.7.4): how much of each pixel an area
//! covers. Every row of pixels is cut into thin rows; in each of them, the
//! parts inside the path are exact from left to right.

use crate::path::{Point, extent};

/// The thin rows of a row of pixels.
const ROWS: usize = 16;
/// Areas that are thinner than this (in pixels) are painted as one row or
/// column of pixels, so that they do not disappear (10.7.4).
const THINNEST: f64 = 1.0 / ROWS as f64;
/// Larger coordinates are far outside of every picture.
const FAR: f64 = 1e7;
/// A whole pixel in a thin row. Sums of whole numbers do not depend on where
/// they begin, so that parts of a picture are the same as the whole.
const WHOLE: i32 = 4096;

/// Whole pixels: the first ones, and the ones behind the last ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pixels {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) right: i32,
    pub(crate) bottom: i32,
}

impl Pixels {
    pub(crate) const NONE: Self = Self { left: 0, top: 0, right: 0, bottom: 0 };

    pub(crate) fn intersection(&self, other: &Self) -> Self {
        let out = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        if out.is_empty() { Self::NONE } else { out }
    }

    pub(crate) fn moved(&self, x: i32, y: i32) -> Self {
        Self { left: self.left + x, top: self.top + y, right: self.right + x, bottom: self.bottom + y }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    pub(crate) fn width(&self) -> usize {
        usize::try_from(self.right - self.left).unwrap_or(0)
    }

    pub(crate) fn height(&self) -> usize {
        usize::try_from(self.bottom - self.top).unwrap_or(0)
    }

    /// All pixels that an area touches. Differences that come from rounding
    /// do not count.
    pub(crate) fn around([left, top, right, bottom]: [f64; 4]) -> Self {
        const SLACK: f64 = 1e-3;
        let low = |v: f64| (v.clamp(-FAR, FAR) + SLACK).floor() as i32;
        let high = |v: f64| (v.clamp(-FAR, FAR) - SLACK).ceil() as i32;
        let (left, top) = (low(left), low(top));
        Self { left, top, right: high(right).max(left + 1), bottom: high(bottom).max(top + 1) }
    }
}

/// What is inside of a path (8.5.3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    NonZero,
    EvenOdd,
}

struct Edge {
    top: f64,
    bottom: f64,
    /// Where it is at `top`.
    x: f64,
    /// How far it moves to the right per unit downwards.
    slope: f64,
    /// 1 if it goes down, -1 if it goes up.
    direction: i32,
}

/// A row of pixels with the covered part of each, from 0 to 255.
pub(crate) struct Row<'a> {
    pub(crate) y: i32,
    /// The first pixel.
    pub(crate) x: i32,
    pub(crate) coverage: &'a [u8],
}

/// Fills polygons, which are closed implicitly, within `bounds`.
pub(crate) fn fill(polygons: &[Vec<Point>], rule: Rule, bounds: Pixels, paint: &mut dyn FnMut(Row<'_>)) {
    if bounds.is_empty() || polygons.iter().flatten().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return;
    }
    let Some(area) = extent(polygons.iter().flatten()) else { return };
    let inside = Pixels::around(area).intersection(&bounds);
    if inside.is_empty() {
        return;
    }
    if area[2] - area[0] < THINNEST || area[3] - area[1] < THINNEST {
        return fill_pixels(inside, paint);
    }
    const FULL: i32 = WHOLE * ROWS as i32;
    let edges = edges(polygons, inside);
    let (left, width) = (f64::from(inside.left), inside.width());
    let mut next = 0;
    let mut active: Vec<usize> = Vec::new();
    let mut crossings: Vec<(f64, i32)> = Vec::new();
    // How much the covered part grows from pixel to pixel.
    let mut growth = vec![0i32; width + 2];
    let mut coverage = vec![0u8; width];
    for y in inside.top..inside.bottom {
        let (top, bottom) = (f64::from(y), f64::from(y + 1));
        active.retain(|&i| edges[i].bottom > top);
        while edges.get(next).is_some_and(|e| e.top < bottom) {
            if edges[next].bottom > top {
                active.push(next);
            }
            next += 1;
        }
        if active.is_empty() {
            continue;
        }
        let mut touched = (width, 0);
        for row in 0..ROWS {
            let at = top + (row as f64 + 0.5) / ROWS as f64;
            crossings.clear();
            for edge in active.iter().map(|&i| &edges[i]) {
                if edge.top <= at && at < edge.bottom {
                    let x = edge.x + (at - edge.top) * edge.slope - left;
                    crossings.push((x.clamp(0.0, width as f64), edge.direction));
                }
            }
            crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            let mut start = 0.0;
            for &(x, direction) in &crossings {
                let before = is_inside(winding, rule);
                winding += direction;
                match (before, is_inside(winding, rule)) {
                    (false, true) => start = x,
                    (true, false) if x > start => {
                        touched = (touched.0.min(start as usize), touched.1.max(x.ceil() as usize));
                        for (x, sign) in [(start, 1), (x, -1)] {
                            let pixel = x as usize;
                            let part = ((x - pixel as f64) * f64::from(WHOLE) + 0.5) as i32;
                            growth[pixel] += sign * (WHOLE - part);
                            growth[pixel + 1] += sign * part;
                        }
                    }
                    _ => {}
                }
            }
        }
        let (from, to) = (touched.0, touched.1.min(width));
        if from < to {
            let mut sum = 0;
            for x in from..to {
                sum += growth[x];
                coverage[x] = ((sum * 255 + FULL / 2) / FULL) as u8;
            }
            growth[from..to + 2].fill(0);
            paint(Row { y, x: inside.left + from as i32, coverage: &coverage[from..to] });
        }
    }
}

/// The edges that matter for the rows of `inside`, from top to bottom.
fn edges(polygons: &[Vec<Point>], inside: Pixels) -> Vec<Edge> {
    let limit = |v: f64| v.clamp(-FAR, FAR);
    let mut edges: Vec<Edge> = Vec::new();
    for polygon in polygons {
        for (&a, &b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
            let (a, b) = ((limit(a.0), limit(a.1)), (limit(b.0), limit(b.1)));
            let (from, to, direction) = if a.1 < b.1 { (a, b, 1) } else { (b, a, -1) };
            if from.1 < to.1 && to.1 > f64::from(inside.top) && from.1 < f64::from(inside.bottom) {
                let slope = (to.0 - from.0) / (to.1 - from.1);
                edges.push(Edge { top: from.1, bottom: to.1, x: from.0, slope, direction });
            }
        }
    }
    edges.sort_by(|a, b| a.top.total_cmp(&b.top));
    edges
}

/// Paints whole pixels.
pub(crate) fn fill_pixels(pixels: Pixels, paint: &mut dyn FnMut(Row<'_>)) {
    let coverage = vec![255; pixels.width()];
    if !pixels.is_empty() {
        (pixels.top..pixels.bottom).for_each(|y| paint(Row { y, x: pixels.left, coverage: &coverage }));
    }
}

fn is_inside(winding: i32, rule: Rule) -> bool {
    match rule {
        Rule::NonZero => winding != 0,
        Rule::EvenOdd => winding % 2 != 0,
    }
}

/// The extent of an upright rectangle, if the polygons are nothing else.
pub(crate) fn upright_rectangle(polygons: &[Vec<Point>]) -> Option<[f64; 4]> {
    let [points] = polygons else { return None };
    let mut points = points.as_slice();
    if points.len() == 5 && points[0] == points[4] {
        points = &points[..4];
    }
    let [a, b, c, d] = points else { return None };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let is_upright = |a: &Point, b: &Point, c: &Point, d: &Point| {
        near(a.1, b.1) && near(b.0, c.0) && near(c.1, d.1) && near(d.0, a.0)
    };
    (is_upright(a, b, c, d) || is_upright(b, c, d, a)).then(|| extent(points)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Pixels = Pixels { left: 0, top: 0, right: 8, bottom: 4 };

    fn picture(polygons: &[Vec<Point>], rule: Rule) -> Vec<[u8; 8]> {
        let mut out = vec![[0; 8]; 4];
        fill(polygons, rule, ALL, &mut |row| {
            let x = row.x as usize;
            out[row.y as usize][x..x + row.coverage.len()].copy_from_slice(row.coverage);
        });
        out
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
        vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
    }

    #[test]
    fn parts_of_pixels() {
        let out = picture(&[rect(1.25, 1.0, 4.5, 2.5)], Rule::NonZero);
        assert_eq!(out[0], [0; 8]);
        assert_eq!(out[1], [0, 191, 255, 255, 128, 0, 0, 0]);
        assert_eq!(out[2], [0, 96, 128, 128, 64, 0, 0, 0]);
        assert_eq!(out[3], [0; 8]);
        // Half of a pixel under a diagonal.
        let out = picture(&[vec![(0.0, 0.0), (4.0, 0.0), (0.0, 4.0)]], Rule::NonZero);
        assert_eq!(out[0], [255, 255, 255, 128, 0, 0, 0, 0]);
        assert_eq!(out[3], [128, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn rules_8_5_3_3() {
        let twice = [rect(0.0, 0.0, 4.0, 4.0), rect(2.0, 0.0, 6.0, 4.0)];
        assert_eq!(picture(&twice, Rule::NonZero)[0], [255, 255, 255, 255, 255, 255, 0, 0]);
        assert_eq!(picture(&twice, Rule::EvenOdd)[0], [255, 255, 0, 0, 255, 255, 0, 0]);
        // In the other direction, the overlap is not inside either.
        let mut hole = twice.clone();
        hole[1].reverse();
        assert_eq!(picture(&hole, Rule::NonZero)[0], [255, 255, 0, 0, 255, 255, 0, 0]);
    }

    #[test]
    fn nothing_disappears_10_7_4() {
        let line = picture(&[rect(1.0, 2.3, 5.0, 2.3)], Rule::NonZero);
        assert_eq!(line[2], [0, 255, 255, 255, 255, 0, 0, 0]);
        assert_eq!(line[1], [0; 8]);
        let point = picture(&[vec![(3.5, 1.5)]], Rule::NonZero);
        assert_eq!(point[1], [0, 0, 0, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn far_and_damaged_coordinates() {
        let huge = picture(&[rect(-1e300, -1e300, 1e300, 1e300)], Rule::NonZero);
        assert!(huge.iter().all(|row| *row == [255; 8]));
        let left = picture(&[rect(-20.0, 1.0, -10.0, 2.0)], Rule::NonZero);
        let nan = picture(&[vec![(f64::NAN, 0.0), (1.0, 1.0), (2.0, 5.0)]], Rule::NonZero);
        assert!(left.iter().chain(&nan).all(|row| *row == [0; 8]));
        assert!(picture(&[], Rule::NonZero).iter().all(|row| *row == [0; 8]));
    }

    #[test]
    fn upright_rectangles() {
        assert_eq!(upright_rectangle(&[rect(1.0, 2.0, 3.0, 4.0)]), Some([1.0, 2.0, 3.0, 4.0]));
        let turned = vec![(1.0, 0.0), (2.0, 1.0), (1.0, 2.0), (0.0, 1.0)];
        assert_eq!(upright_rectangle(&[turned]), None);
        assert_eq!(upright_rectangle(&[rect(0.0, 0.0, 1.0, 1.0), rect(0.0, 0.0, 1.0, 1.0)]), None);
        assert_eq!(Pixels::around([0.5, 1.0, 2.000_01, 3.0]), Pixels { left: 0, top: 1, right: 2, bottom: 3 });
    }
}
