//! Stroking (ISO 32000-2 8.4.3, 8.5.3.2): the area of a line with its ends,
//! corners and dashes, as polygons that overlap. All of them go around in the
//! same direction, so that the nonzero rule gives their union.

use crate::path::{Point, Polyline};

/// The most dashes of a path. More than this cannot be told apart.
const MAX_DASHES: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cap {
    Butt,
    Round,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Join {
    Miter,
    Round,
    Bevel,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Style {
    pub(crate) width: f64,
    pub(crate) cap: Cap,
    pub(crate) join: Join,
    pub(crate) miter_limit: f64,
    pub(crate) dashes: Vec<f64>,
    pub(crate) phase: f64,
}

/// A line without repeated points.
struct Line {
    points: Vec<Point>,
    smooth: Vec<bool>,
    closed: bool,
    /// Of a dash without length.
    direction: Option<Point>,
}

impl Line {
    fn of(polyline: &Polyline) -> Self {
        let mut out = Self { points: Vec::new(), smooth: Vec::new(), closed: polyline.closed, direction: None };
        for (&p, &smooth) in polyline.points.iter().zip(&polyline.smooth) {
            out.push(p, smooth);
        }
        while out.closed && out.points.len() > 1 && out.points.first() == out.points.last() {
            out.points.pop();
            out.smooth.pop();
        }
        out
    }

    fn push(&mut self, p: Point, smooth: bool) {
        if self.points.last() != Some(&p) {
            self.points.push(p);
            self.smooth.push(smooth);
        }
    }
}

fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn unit(a: Point, b: Point) -> Point {
    let length = distance(a, b).max(f64::MIN_POSITIVE);
    ((b.0 - a.0) / length, (b.1 - a.1) / length)
}

fn moved(p: Point, direction: Point, by: f64) -> Point {
    (p.0 + direction.0 * by, p.1 + direction.1 * by)
}

/// The polygons of a stroke in user space. `tolerance` is how far lines may
/// be away from arcs.
pub(crate) fn stroke(lines: &[Polyline], style: &Style, tolerance: f64) -> Vec<Vec<Point>> {
    let mut pen = Pen { half: style.width / 2.0, style, tolerance, out: Vec::new() };
    let total: f64 = style.dashes.iter().sum();
    let is_dashed = total > 0.0 && total.is_finite() && style.dashes.iter().all(|&d| d >= 0.0);
    for polyline in lines {
        let line = Line::of(polyline);
        if line.points.len() < 2 {
            // Only round caps have no direction (8.5.3.2).
            if let (Cap::Round, Some(&p)) = (style.cap, line.points.first()) {
                pen.circle(p);
            }
        } else if let Some(parts) = is_dashed.then(|| dashes(&line, style, total)).flatten() {
            parts.iter().for_each(|part| pen.line(part));
        } else {
            pen.line(&line);
        }
    }
    pen.out
}

/// Cuts a line into dashes (8.4.3.6). `None` if it stays in one piece, also
/// because there are too many.
fn dashes(line: &Line, style: &Style, total: f64) -> Option<Vec<Line>> {
    let count = line.points.len();
    let ends = (0..if line.closed { count } else { count - 1 }).map(|i| (i, (i + 1) % count));
    let length: f64 = ends.clone().map(|(a, b)| distance(line.points[a], line.points[b])).sum();
    if !length.is_finite() || length / total * style.dashes.len() as f64 > MAX_DASHES as f64 {
        return None;
    }
    let dash = |index: usize| style.dashes[index % style.dashes.len()];
    // Where in the pattern the line begins. An odd number of lengths means
    // something else every second time.
    let mut left = style.phase.rem_euclid(total * (1 + style.dashes.len() % 2) as f64);
    let mut index = 0;
    while left > 0.0 && left >= dash(index) {
        left -= dash(index);
        index += 1;
    }
    let mut rest = dash(index) - left;
    let starts_on = index % 2 == 0;
    let begin = |p: Point, direction: Point| Line {
        points: vec![p],
        smooth: vec![false],
        closed: false,
        direction: Some(direction),
    };
    let mut current = starts_on.then(|| begin(line.points[0], unit(line.points[0], line.points[1])));
    let mut out: Vec<Line> = Vec::new();
    for (a, b) in ends {
        let (from, to) = (line.points[a], line.points[b]);
        let (length, direction) = (distance(from, to), unit(from, to));
        let mut at = 0.0;
        while rest <= length - at {
            at += rest;
            let p = moved(from, direction, at);
            match current.take() {
                Some(mut dash) => {
                    dash.push(p, false);
                    out.push(dash);
                }
                None => current = Some(begin(p, direction)),
            }
            index += 1;
            rest = dash(index);
            if out.len() > 2 * MAX_DASHES {
                return None;
            }
        }
        rest -= length - at;
        if let Some(dash) = &mut current {
            dash.push(to, line.smooth[b]);
        }
    }
    let Some(mut last) = current else { return Some(out) };
    if line.closed && starts_on {
        if out.is_empty() {
            return None;
        }
        // The last dash of a closed path continues as the first one.
        let first = out.remove(0);
        if let Some(corner) = last.smooth.last_mut() {
            *corner = line.smooth[0];
        }
        last.points.extend(&first.points[1..]);
        last.smooth.extend(&first.smooth[1..]);
        out.push(last);
    } else if last.points.len() > 1 {
        out.push(last);
    }
    Some(out)
}

struct Pen<'s> {
    half: f64,
    style: &'s Style,
    tolerance: f64,
    out: Vec<Vec<Point>>,
}

impl Pen<'_> {
    fn add(&mut self, mut polygon: Vec<Point>) {
        let next = polygon.iter().cycle().skip(1);
        let area: f64 = polygon.iter().zip(next).map(|(a, b)| a.0 * b.1 - a.1 * b.0).sum();
        if area < 0.0 {
            polygon.reverse();
        }
        if area != 0.0 {
            self.out.push(polygon);
        }
    }

    fn line(&mut self, line: &Line) {
        let points = &line.points;
        let count = points.len();
        if count < 2 {
            // The caps of a dash without length.
            let (Some(&p), Some(d)) = (points.first(), line.direction) else { return };
            match self.style.cap {
                Cap::Butt => {}
                Cap::Round => self.circle(p),
                Cap::Square => self.segment(moved(p, d, -self.half), moved(p, d, self.half)),
            }
            return;
        }
        let segments = if line.closed { count } else { count - 1 };
        for i in 0..segments {
            let (mut a, mut b) = (points[i], points[(i + 1) % count]);
            let d = unit(a, b);
            if i > 0 || line.closed {
                let before = points[(i + count - 1) % count];
                self.corner(a, unit(before, a), d, line.smooth[i]);
            }
            if !line.closed {
                for (is_end, p, sign) in [(i == 0, &mut a, -1.0), (i == segments - 1, &mut b, 1.0)] {
                    match self.style.cap {
                        Cap::Round if is_end => self.circle(*p),
                        Cap::Square if is_end => *p = moved(*p, d, sign * self.half),
                        _ => {}
                    }
                }
            }
            self.segment(a, b);
        }
    }

    fn segment(&mut self, a: Point, b: Point) {
        let d = unit(a, b);
        let side = (-d.1, d.0);
        let corner = |p, sign: f64| moved(p, side, sign * self.half);
        self.add(vec![corner(a, 1.0), corner(b, 1.0), corner(b, -1.0), corner(a, -1.0)]);
    }

    /// What is between two segments on the outer side of a corner
    /// (Table 54).
    fn corner(&mut self, p: Point, from: Point, to: Point, smooth: bool) {
        let cross = from.0 * to.1 - from.1 * to.0;
        let dot = (from.0 * to.0 + from.1 * to.1).clamp(-1.0, 1.0);
        if cross.abs() < 1e-9 && dot > 0.0 {
            return;
        }
        // The outer side is on the right in a left turn.
        let sign = if cross > 0.0 { -1.0 } else { 1.0 };
        let outer = |d: Point| moved(p, (-d.1, d.0), sign * self.half);
        let (a, b) = (outer(from), outer(to));
        if smooth || self.style.join == Join::Round {
            return self.arc(p, a, b, -sign * dot.acos());
        }
        // The miter is 1 / sin(phi / 2) line widths long, with the angle phi
        // between the segments (8.4.3.5).
        let sine = ((1.0 + dot) / 2.0).sqrt();
        if self.style.join == Join::Miter && sine * self.style.miter_limit >= 1.0 {
            let middle = unit((0.0, 0.0), (a.0 + b.0 - 2.0 * p.0, a.1 + b.1 - 2.0 * p.1));
            self.add(vec![p, a, moved(p, middle, self.half / sine), b]);
        } else {
            self.add(vec![p, a, b]);
        }
    }

    /// How many lines stand for an arc.
    fn steps(&self, angle: f64) -> usize {
        let step = 2.0 * (1.0 - self.tolerance / self.half).clamp(-1.0, 1.0).acos();
        (angle.abs() / step.max(0.05)).ceil().max(1.0) as usize
    }

    /// The sector around `p` from `a` to `b`, which is `angle` further.
    fn arc(&mut self, p: Point, a: Point, b: Point, angle: f64) {
        let steps = self.steps(angle);
        let r = (a.0 - p.0, a.1 - p.1);
        let mut polygon = vec![p, a];
        for i in 1..steps {
            let (sin, cos) = (angle * i as f64 / steps as f64).sin_cos();
            polygon.push((p.0 + r.0 * cos - r.1 * sin, p.1 + r.0 * sin + r.1 * cos));
        }
        polygon.push(b);
        self.add(polygon);
    }

    fn circle(&mut self, p: Point) {
        let steps = self.steps(std::f64::consts::TAU).max(8);
        let at = |i: usize| (std::f64::consts::TAU * i as f64 / steps as f64).sin_cos();
        self.add((0..steps).map(at).map(|(sin, cos)| (p.0 + self.half * cos, p.1 + self.half * sin)).collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::{Pixels, Rule, fill};
    use std::f64::consts::PI;

    fn style(width: f64, cap: Cap, join: Join) -> Style {
        Style { width, cap, join, miter_limit: 10.0, dashes: Vec::new(), phase: 0.0 }
    }

    fn line(points: &[Point], closed: bool) -> Polyline {
        Polyline { points: points.to_vec(), smooth: vec![false; points.len()], closed }
    }

    /// The covered area, measured with ten pixels per unit.
    fn area(polygons: &[Vec<Point>]) -> f64 {
        let bounds = Pixels { left: -1000, top: -1000, right: 1000, bottom: 1000 };
        let larger = |p: &Vec<Point>| p.iter().map(|&(x, y)| (x * 10.0, y * 10.0)).collect();
        let polygons: Vec<Vec<Point>> = polygons.iter().map(larger).collect();
        let mut sum = 0.0;
        fill(&polygons, Rule::NonZero, bounds, &mut |row| {
            sum += row.coverage.iter().map(|&c| f64::from(c) / 25500.0).sum::<f64>();
        });
        sum
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 0.005 * b.max(1.0), "{a} instead of {b}");
    }

    #[test]
    fn caps_table_53() {
        let l = [line(&[(0.0, 0.0), (10.0, 0.0)], false)];
        let of = |cap| area(&stroke(&l, &style(2.0, cap, Join::Miter), 0.001));
        near(of(Cap::Butt), 20.0);
        near(of(Cap::Square), 24.0);
        near(of(Cap::Round), 20.0 + PI);
    }

    #[test]
    fn joins_table_54() {
        let corner = [line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)], false)];
        let of = |join| area(&stroke(&corner, &style(2.0, Cap::Butt, join), 0.001));
        // Two segments that overlap in a square of 1, and the outer square.
        near(of(Join::Miter), 40.0);
        near(of(Join::Bevel), 39.5);
        near(of(Join::Round), 39.0 + PI / 4.0);
        // Closed: four mitred corners.
        let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0)];
        let miter = style(2.0, Cap::Butt, Join::Miter);
        near(area(&stroke(&[line(&corners, true)], &miter, 0.001)), 144.0 - 64.0);
        // Drawn back to the start without `h`, one corner is missing.
        near(area(&stroke(&[line(&corners, false)], &miter, 0.001)), 79.0);
    }

    #[test]
    fn miter_limit_8_4_3_5() {
        // How far the corner of an angle reaches.
        let tip = |degrees: f64, miter_limit: f64| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let l = [line(&[(50.0, 0.0), (0.0, 0.0), (50.0 * cos, 50.0 * sin)], false)];
            let style = Style { miter_limit, ..style(2.0, Cap::Butt, Join::Miter) };
            let points = stroke(&l, &style, 0.001);
            points.iter().flatten().map(|p| p.0.hypot(p.1)).filter(|d| *d < 40.0).fold(0.0, f64::max)
        };
        for (limit, angle) in [(1.414, 90.0), (2.0, 60.0), (10.0, 11.5)] {
            near(tip(angle + 0.2, limit), 1.0 / ((angle + 0.2f64) / 2.0).to_radians().sin());
            near(tip(angle - 0.2, limit), 1.0);
        }
    }

    #[test]
    fn dashes_table_55() {
        let l = Line::of(&line(&[(0.0, 0.0), (20.0, 0.0)], false));
        let cuts = |lengths: &[f64], phase: f64| {
            let style = Style { dashes: lengths.to_vec(), phase, ..style(1.0, Cap::Butt, Join::Miter) };
            let parts = dashes(&l, &style, lengths.iter().sum()).unwrap();
            parts.iter().take(3).map(|p| (p.points[0].0, p.points[p.points.len() - 1].0)).collect::<Vec<_>>()
        };
        assert_eq!(cuts(&[3.0], 0.0), [(0.0, 3.0), (6.0, 9.0), (12.0, 15.0)]);
        assert_eq!(cuts(&[2.0], 1.0), [(0.0, 1.0), (3.0, 5.0), (7.0, 9.0)]);
        assert_eq!(cuts(&[2.0, 1.0], 0.0), [(0.0, 2.0), (3.0, 5.0), (6.0, 8.0)]);
        assert_eq!(cuts(&[3.0, 5.0], 6.0), [(2.0, 5.0), (10.0, 13.0), (18.0, 20.0)]);
        assert_eq!(cuts(&[2.0, 3.0], 11.0), [(0.0, 1.0), (4.0, 6.0), (9.0, 11.0)]);
        assert_eq!(cuts(&[2.0, 1.0, 3.0], 0.0), [(0.0, 2.0), (3.0, 6.0), (8.0, 9.0)]);
        assert_eq!(cuts(&[2.0, 1.0, 3.0], -2.0), [(2.0, 4.0), (5.0, 8.0), (10.0, 11.0)]);
    }

    #[test]
    fn dashes_go_around_corners() {
        let square = line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], true);
        let style = Style { dashes: vec![6.0, 8.0], phase: 3.0, ..style(1.0, Cap::Butt, Join::Miter) };
        let parts = dashes(&Line::of(&square), &style, 14.0).unwrap();
        // 3 at the start, 11 to 17, 25 to 31, and 39 to 40, which goes on as
        // the first one.
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].points, [(10.0, 1.0), (10.0, 7.0)]);
        assert_eq!(parts[1].points, [(5.0, 10.0), (0.0, 10.0), (0.0, 9.0)]);
        assert_eq!(parts[2].points, [(0.0, 1.0), (0.0, 0.0), (3.0, 0.0)]);
    }

    #[test]
    fn without_length_8_5_3_2() {
        let point = [line(&[(5.0, 5.0)], true)];
        let of = |cap| area(&stroke(&point, &style(2.0, cap, Join::Miter), 0.001));
        near(of(Cap::Round), PI);
        assert_eq!((of(Cap::Butt), of(Cap::Square)), (0.0, 0.0));
        // Dashes without length have a direction.
        let l = [line(&[(0.0, 0.0), (10.0, 0.0)], false)];
        let dotted = |cap| {
            let style = Style { dashes: vec![0.0, 4.0], ..style(2.0, cap, Join::Miter) };
            area(&stroke(&l, &style, 0.001))
        };
        near(dotted(Cap::Round), 3.0 * PI);
        near(dotted(Cap::Square), 12.0);
        assert_eq!(dotted(Cap::Butt), 0.0);
    }

    #[test]
    fn too_many_dashes_are_a_line() {
        let l = [line(&[(0.0, 0.0), (10.0, 0.0)], false)];
        let fine = Style { dashes: vec![1e-9], ..style(2.0, Cap::Butt, Join::Miter) };
        near(area(&stroke(&l, &fine, 0.001)), 20.0);
        let invalid = Style { dashes: vec![-1.0, 2.0], ..fine };
        near(area(&stroke(&l, &invalid, 0.001)), 20.0);
    }
}
