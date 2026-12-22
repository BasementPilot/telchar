//! Geometry for redactions (ISO 32000-2 12.5.6.23): cutting convex areas out
//! of filled and stroked paths, so that nothing of them remains in the file.

use crate::annotation::Point;
use crate::content::Operation;
use crate::geometry::{Matrix, Rect};
use crate::structure::err;
use telchar_syntax::Result;

/// Upper bound on the lines that stand for one curve.
const MAX_STEPS: f64 = 64.0;

fn cross(o: Point, a: Point, b: Point) -> f64 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

fn between(a: Point, b: Point, t: f64) -> Point {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The smallest upright rectangle around points: left, bottom, right, top.
pub(crate) fn bounds(points: impl IntoIterator<Item = Point>) -> Option<Rect> {
    points.into_iter().fold(None, |r: Option<Rect>, (x, y)| {
        Some(r.map_or(Rect { llx: x, lly: y, urx: x, ury: y }, |r| Rect {
            llx: r.llx.min(x),
            lly: r.lly.min(y),
            urx: r.urx.max(x),
            ury: r.ury.max(y),
        }))
    })
}

pub(crate) fn rects_touch(a: &Rect, b: &Rect) -> bool {
    a.llx <= b.urx && b.llx <= a.urx && a.lly <= b.ury && b.lly <= a.ury
}

/// The common part, which can be empty (with negative sizes).
pub(crate) fn intersection(a: &Rect, b: &Rect) -> Rect {
    Rect { llx: a.llx.max(b.llx), lly: a.lly.max(b.lly), urx: a.urx.min(b.urx), ury: a.ury.min(b.ury) }
}

/// A convex polygon, counterclockwise.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Region(Vec<Point>);

impl Region {
    /// The convex hull, so that the order of the corners does not matter.
    /// `None` if it has no area.
    pub(crate) fn new(points: &[Point]) -> Option<Self> {
        if !points.iter().all(|p| p.0.is_finite() && p.1.is_finite()) {
            return None;
        }
        let mut sorted = points.to_vec();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        sorted.dedup();
        let half = |points: &mut dyn Iterator<Item = &Point>| {
            let mut out: Vec<Point> = Vec::new();
            for &p in points {
                while out.len() >= 2 && cross(out[out.len() - 2], out[out.len() - 1], p) <= 0.0 {
                    out.pop();
                }
                out.push(p);
            }
            out.pop();
            out
        };
        let mut hull = half(&mut sorted.iter());
        hull.extend(half(&mut sorted.iter().rev()));
        let area: f64 = edges(&hull).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum();
        (hull.len() >= 3 && area > 0.0).then_some(Self(hull))
    }

    pub(crate) fn from_rect(r: &Rect) -> Option<Self> {
        Self::new(&[(r.llx, r.lly), (r.urx, r.lly), (r.urx, r.ury), (r.llx, r.ury)])
    }

    pub(crate) fn points(&self) -> &[Point] {
        &self.0
    }

    pub(crate) fn bounds(&self) -> Rect {
        bounds(self.0.iter().copied()).unwrap_or(Rect { llx: 0.0, lly: 0.0, urx: 0.0, ury: 0.0 })
    }

    pub(crate) fn transformed(&self, m: &Matrix) -> Option<Self> {
        Self::new(&self.0.iter().map(|p| m.apply(p.0, p.1)).collect::<Vec<_>>())
    }

    /// With every edge moved outwards.
    pub(crate) fn grown(&self, by: f64) -> Self {
        if by == 0.0 {
            return self.clone();
        }
        let n = self.0.len();
        let moved = |i: usize| {
            let (a, b) = (self.0[i % n], self.0[(i + 1) % n]);
            let length = distance(a, b).max(f64::MIN_POSITIVE);
            let d = ((b.1 - a.1) / length * by, (a.0 - b.0) / length * by);
            ((a.0 + d.0, a.1 + d.1), (b.0 + d.0, b.1 + d.1))
        };
        let corner = |i: usize| {
            let ((a, b), (c, d)) = (moved(i + n - 1), moved(i));
            let (u, v) = ((b.0 - a.0, b.1 - a.1), (d.0 - c.0, d.1 - c.1));
            let det = u.0 * v.1 - u.1 * v.0;
            if det.abs() < 1e-12 * distance(a, b) * distance(c, d) {
                return c;
            }
            between(a, b, ((c.0 - a.0) * v.1 - (c.1 - a.1) * v.0) / det)
        };
        Self((0..n).map(corner).collect())
    }

    /// Whether the interiors of both overlap by more than `slack`.
    pub(crate) fn overlaps(&self, other: &Self, slack: f64) -> bool {
        // Two convex polygons are apart if an edge of one separates them.
        let apart = |p: &Self, q: &Self| {
            edges(&p.0).any(|(a, b)| {
                let length = distance(a, b).max(f64::MIN_POSITIVE);
                q.0.iter().all(|&c| cross(a, b, c) / length <= slack)
            })
        };
        !apart(self, other) && !apart(other, self)
    }

    /// What both have in common, unless that is only a thin line.
    pub(crate) fn common(&self, other: &Self) -> Option<Self> {
        let mut rest = self.0.clone();
        for edge in edges(&other.0) {
            rest = half(&rest, edge, true);
        }
        Self::unless_thin(&rest)
    }

    /// What is outside of another region, in convex parts.
    pub(crate) fn without(&self, other: &Self) -> Vec<Self> {
        if !self.overlaps(other, 0.0) {
            return vec![self.clone()];
        }
        let mut rest = self.0.clone();
        let mut out = Vec::new();
        for edge in edges(&other.0) {
            out.extend(Self::unless_thin(&half(&rest, edge, false)));
            rest = half(&rest, edge, true);
        }
        out
    }

    /// The same areas without overlaps.
    pub(crate) fn disjoint(regions: &[Self]) -> Vec<Self> {
        let mut out: Vec<Self> = Vec::new();
        for region in regions {
            let mut rest = vec![region.clone()];
            for known in &out {
                rest = rest.iter().flat_map(|part| part.without(known)).collect();
            }
            out.extend(rest);
        }
        out
    }

    /// Without what rounding leaves between neighbours.
    fn unless_thin(points: &[Point]) -> Option<Self> {
        let region = Self::new(points)?;
        let area: f64 = edges(&region.0).map(|(a, b)| cross(region.0[0], a, b)).sum();
        let around = region.bounds();
        (area > 0.01 * around.width().hypot(around.height())).then_some(region)
    }

    /// The part of a line inside of the region, as fractions of its length.
    /// Lines that are not further inside than `slack` count as outside, so
    /// that rounded numbers are not cut again.
    fn inside(&self, a: Point, b: Point, slack: f64) -> Option<(f64, f64)> {
        self.clipped(a, b, slack).and_then(|_| self.clipped(a, b, 0.0))
    }

    fn clipped(&self, a: Point, b: Point, slack: f64) -> Option<(f64, f64)> {
        let (mut from, mut to) = (0.0f64, 1.0f64);
        for (p, q) in edges(&self.0) {
            let length = distance(p, q).max(f64::MIN_POSITIVE);
            let (da, db) = (cross(p, q, a) / length - slack, cross(p, q, b) / length - slack);
            if da <= 0.0 && db <= 0.0 {
                return None;
            }
            if da < 0.0 {
                from = from.max(da / (da - db));
            } else if db < 0.0 {
                to = to.min(da / (da - db));
            }
        }
        (from < to).then_some((from, to))
    }
}

fn edges(points: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    points.iter().copied().zip(points.iter().copied().cycle().skip(1))
}

/// A part of a path behind a current point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Segment {
    Line(Point),
    Curve(Point, Point, Point),
}

impl Segment {
    pub(crate) fn end(&self) -> Point {
        match *self {
            Self::Line(p) | Self::Curve(_, _, p) => p,
        }
    }

    fn controls(&self) -> Vec<Point> {
        match *self {
            Self::Line(p) => vec![p],
            Self::Curve(a, b, c) => vec![a, b, c],
        }
    }

    /// The ends of lines that are at most about `tolerance` away.
    fn flattened(&self, from: Point, tolerance: f64, out: &mut Vec<Point>) {
        match *self {
            Self::Line(p) => out.push(p),
            Self::Curve(b, c, d) => {
                let bend = |p: Point, q: Point, r: Point| (p.0 - 2.0 * q.0 + r.0).hypot(p.1 - 2.0 * q.1 + r.1);
                let steps = (0.75 * bend(from, b, c).max(bend(b, c, d)) / tolerance).sqrt().ceil();
                let steps = steps.clamp(1.0, MAX_STEPS) as u32;
                for i in 1..steps {
                    let t = f64::from(i) / f64::from(steps);
                    let (p, q, r) = (between(from, b, t), between(b, c, t), between(c, d, t));
                    out.push(between(between(p, q, t), between(q, r, t), t));
                }
                out.push(d);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Subpath {
    pub(crate) start: Point,
    pub(crate) segments: Vec<Segment>,
    pub(crate) closed: bool,
    /// The length of what was before it when it was a part of a longer path.
    /// Dashes depend on that.
    pub(crate) offset: f64,
}

impl Subpath {
    pub(crate) fn polygon(points: &[Point]) -> Self {
        let mut points = points.iter().copied();
        Self {
            start: points.next().unwrap_or_default(),
            segments: points.map(Segment::Line).collect(),
            closed: true,
            offset: 0.0,
        }
    }

    pub(crate) fn bounds(&self) -> Option<Rect> {
        bounds(std::iter::once(self.start).chain(self.segments.iter().flat_map(Segment::controls)))
    }

    pub(crate) fn flattened(&self, tolerance: f64) -> Vec<Point> {
        let mut out = vec![self.start];
        for segment in &self.segments {
            let from = out.last().copied().unwrap_or(self.start);
            segment.flattened(from, tolerance, &mut out);
        }
        out
    }
}

/// The operands, which shall be numbers.
pub(crate) fn values<const N: usize>(op: &Operation) -> Result<[f64; N]> {
    let mut out = [0.0; N];
    for (value, o) in out.iter_mut().zip(&op.operands) {
        *value = o.as_number().ok_or_else(|| err(format!("{} needs numbers (Annex A)", op.operator_str())))?;
    }
    Ok(out)
}

/// Carries out a path construction operator (Table 58), with the current
/// point.
pub(crate) fn construct(op: &Operation, path: &mut Vec<Subpath>, at: &mut Point) -> Result<()> {
    let mut add = |segment: Segment, from: Point| {
        // After `h`, a new subpath begins at the same point.
        if path.last().is_none_or(|s| s.closed) {
            path.push(Subpath { start: from, segments: Vec::new(), closed: false, offset: 0.0 });
        }
        if let Some(subpath) = path.last_mut() {
            subpath.segments.push(segment);
        }
    };
    match op.operator.as_slice() {
        b"m" => {
            let [x, y] = values(op)?;
            *at = (x, y);
            path.push(Subpath { start: *at, segments: Vec::new(), closed: false, offset: 0.0 });
        }
        b"re" => {
            let [x, y, w, h] = values(op)?;
            *at = (x, y);
            path.push(Subpath::polygon(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h)]));
        }
        b"h" => {
            if let Some(last) = path.last_mut() {
                last.closed = true;
                *at = last.start;
            }
        }
        b"l" => {
            let [x, y] = values(op)?;
            add(Segment::Line((x, y)), *at);
            *at = (x, y);
        }
        kind => {
            let segment = if kind == b"c" {
                let [a, b, c, d, e, f] = values(op)?;
                Segment::Curve((a, b), (c, d), (e, f))
            } else {
                let [a, b, c, d] = values(op)?;
                if kind == b"v" { Segment::Curve(*at, (a, b), (c, d)) } else { Segment::Curve((a, b), (c, d), (c, d)) }
            };
            add(segment, *at);
            *at = segment.end();
        }
    }
    Ok(())
}

pub(crate) fn path_bounds(path: &[Subpath]) -> Option<Rect> {
    let corners = path.iter().filter_map(Subpath::bounds).flat_map(|r| [(r.llx, r.lly), (r.urx, r.ury)]);
    bounds(corners)
}

/// How often a polygon goes around a point, counterclockwise.
fn winding(polygon: &[Point], p: Point) -> i64 {
    edges(polygon)
        .map(|(a, b)| {
            if a.1 <= p.1 && b.1 > p.1 && cross(a, b, p) > 0.0 {
                1
            } else if a.1 > p.1 && b.1 <= p.1 && cross(a, b, p) < 0.0 {
                -1
            } else {
                0
            }
        })
        .sum()
}

/// The part of a polygon left of the line from `p` to `q`, or right of it.
/// Within that half-plane the winding numbers stay the same, because
/// everything else moves onto the line.
fn half(polygon: &[Point], (p, q): (Point, Point), left: bool) -> Vec<Point> {
    let side = |c: Point| if left { cross(p, q, c) } else { -cross(p, q, c) };
    let mut out = Vec::with_capacity(polygon.len() + 2);
    for (a, b) in edges(polygon) {
        let (da, db) = (side(a), side(b));
        if da >= 0.0 {
            out.push(a);
        }
        if da > 0.0 && db < 0.0 || da < 0.0 && db > 0.0 {
            out.push(between(a, b, da / (da - db)));
        }
    }
    out.dedup();
    if out.len() < 3 { Vec::new() } else { out }
}

/// Divides what a filled path paints into convex areas. `None` if it is too
/// complicated for that.
pub(crate) fn painted_areas(path: &[Subpath], even_odd: bool, tolerance: f64) -> Option<Vec<Region>> {
    const MAX_LINES: usize = 200;
    let mut lines: Vec<(Point, Point)> = Vec::new();
    for subpath in path {
        lines.extend(edges(&subpath.flattened(tolerance)).filter(|(a, b)| a.1 != b.1));
        if lines.len() > MAX_LINES {
            return None;
        }
    }
    // Between these heights, no line begins, ends or crosses another one.
    let mut heights: Vec<f64> = lines.iter().flat_map(|(a, b)| [a.1, b.1]).collect();
    for (i, &(a, b)) in lines.iter().enumerate() {
        for &(c, d) in &lines[i + 1..] {
            let (from, to) = (cross(c, d, a), cross(c, d, b));
            if (from < 0.0) != (to < 0.0) {
                heights.push(between(a, b, from / (from - to)).1);
            }
        }
    }
    heights.sort_by(f64::total_cmp);
    heights.dedup();
    if heights.len() > 2 * MAX_LINES {
        return None;
    }
    let at = |line: usize, y: f64| {
        let (a, b) = lines[line];
        a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1)
    };
    let mut out = Vec::new();
    // Areas that go on: their lines left and right, and where they began.
    let mut open: Vec<(usize, usize, f64)> = Vec::new();
    for (i, &low) in heights.iter().enumerate() {
        let mut next = Vec::new();
        if let Some(high) = heights.get(i + 1) {
            let middle = f64::midpoint(low, *high);
            let is_there = |line: &usize| {
                let (a, b) = lines[*line];
                a.1.min(b.1) < middle && middle < a.1.max(b.1)
            };
            let mut row: Vec<usize> = (0..lines.len()).filter(is_there).collect();
            row.sort_by(|a, b| at(*a, middle).total_cmp(&at(*b, middle)));
            let (mut turns, mut left) = (0i64, None);
            for line in row {
                turns += if lines[line].1.1 > lines[line].0.1 { 1 } else { -1 };
                if if even_odd { turns % 2 != 0 } else { turns != 0 } {
                    left = left.or(Some(line));
                } else if let Some(left) = left.take() {
                    let before = open.iter().position(|area| (area.0, area.1) == (left, line));
                    next.push(before.map_or((left, line, low), |i| open.swap_remove(i)));
                }
            }
        }
        for (left, right, from) in std::mem::replace(&mut open, next) {
            let corners =
                [(at(left, from), from), (at(right, from), from), (at(right, low), low), (at(left, low), low)];
            out.extend(Region::new(&corners));
        }
    }
    (out.len() <= MAX_LINES).then_some(out)
}

/// Whether an edge of a filled path lies within a region.
pub(crate) fn crosses(path: &[Subpath], region: &Region, tolerance: f64) -> bool {
    let crosses =
        |s: &Subpath| edges(&s.flattened(tolerance)).any(|(a, b)| region.inside(a, b, tolerance / 10.0).is_some());
    let around = region.bounds();
    path.iter().any(|s| s.bounds().is_some_and(|b| rects_touch(&b, &around)) && crosses(s))
}

/// Removes a region from a filled path. `None` means that it has no part
/// there. `tolerance` is a small distance in the units of the path.
pub(crate) fn cut_fill(path: &[Subpath], region: &Region, even_odd: bool, tolerance: f64) -> Option<Vec<Subpath>> {
    let around = region.bounds();
    let near: Vec<bool> = path.iter().map(|s| s.bounds().is_some_and(|b| rects_touch(&b, &around))).collect();
    let polygons: Vec<Vec<Point>> =
        path.iter().zip(&near).filter(|(_, near)| **near).map(|(s, _)| s.flattened(tolerance)).collect();
    let crosses = polygons.iter().any(|p| edges(p).any(|(a, b)| region.inside(a, b, tolerance / 10.0).is_some()));
    if !crosses {
        // The region is completely inside or outside.
        let n = region.0.len() as f64;
        let middle = region.0.iter().fold((0.0, 0.0), |m, p| (m.0 + p.0 / n, m.1 + p.1 / n));
        let turns: i64 = polygons.iter().map(|p| winding(p, middle)).sum();
        let painted = if even_odd { turns % 2 != 0 } else { turns != 0 };
        if !painted {
            return None;
        }
        // A hole keeps the rest of the path as it is.
        let mut hole = region.0.clone();
        if turns > 0 {
            hole.reverse();
        }
        let count = if even_odd { 1 } else { turns.unsigned_abs() };
        if count <= 64 {
            let mut out = path.to_vec();
            out.extend((0..count).map(|_| Subpath::polygon(&hole)));
            return Some(out);
        }
    }
    let mut out: Vec<Subpath> = path.iter().zip(&near).filter(|(_, near)| !**near).map(|(s, _)| s.clone()).collect();
    for polygon in polygons {
        let mut rest = polygon;
        for edge in edges(&region.0) {
            let outside = half(&rest, edge, false);
            if !outside.is_empty() {
                out.push(Subpath::polygon(&outside));
            }
            rest = half(&rest, edge, true);
        }
    }
    Some(out)
}

/// Removes the parts of lines that are closer to a region than `reach`.
/// `None` means that there are none. `dashed` lines are not joined again at
/// the start of a closed path, because the dashes begin there.
pub(crate) fn cut_stroke(
    path: &[Subpath],
    region: &Region,
    reach: f64,
    dashed: bool,
    tolerance: f64,
) -> Option<Vec<Subpath>> {
    let region = region.grown(reach);
    let around = region.bounds();
    let mut changed = false;
    let mut out = Vec::new();
    for subpath in path {
        if !subpath.bounds().is_some_and(|b| rects_touch(&b, &around)) {
            out.push(subpath.clone());
            continue;
        }
        let mut pieces: Vec<Subpath> = Vec::new();
        let open = |start, length| {
            let offset = subpath.offset + length;
            Subpath { start, segments: Vec::new(), closed: false, offset }
        };
        let mut length = 0.0;
        let mut piece = Some(open(subpath.start, 0.0));
        let mut at = subpath.start;
        let mut cut = false;
        let closing = (subpath.closed && subpath.segments.last().is_some_and(|s| s.end() != subpath.start))
            .then_some(Segment::Line(subpath.start));
        for segment in subpath.segments.iter().chain(&closing) {
            let box_of = bounds(std::iter::once(at).chain(segment.controls()));
            let mut ends = Vec::new();
            segment.flattened(at, tolerance, &mut ends);
            let (start, before) = (at, length);
            let is_far = !box_of.is_some_and(|b| rects_touch(&b, &around));
            let mut lines = Vec::new();
            let mut hit = false;
            for end in ends {
                let inside = if is_far { None } else { region.inside(at, end, tolerance / 10.0) };
                hit |= inside.is_some();
                lines.push((at, end, inside, length));
                length += distance(at, end);
                at = end;
            }
            if !hit {
                piece.get_or_insert_with(|| open(start, before)).segments.push(*segment);
                continue;
            }
            cut = true;
            for (a, b, inside, before) in lines {
                let Some((from, to)) = inside else {
                    piece.get_or_insert_with(|| open(a, before)).segments.push(Segment::Line(b));
                    continue;
                };
                if from > 0.0 {
                    let end = Segment::Line(between(a, b, from));
                    piece.get_or_insert_with(|| open(a, before)).segments.push(end);
                }
                pieces.extend(piece.take().filter(|p| !p.segments.is_empty()));
                if to < 1.0 {
                    let mut next = open(between(a, b, to), before + to * distance(a, b));
                    next.segments.push(Segment::Line(b));
                    piece = Some(next);
                }
            }
        }
        if !cut {
            out.push(subpath.clone());
            continue;
        }
        changed = true;
        pieces.extend(piece.filter(|p| !p.segments.is_empty()));
        // The start of a closed path is a point like any other.
        if subpath.closed
            && !dashed
            && pieces.len() > 1
            && pieces[0].start == subpath.start
            && pieces.last().and_then(|p| p.segments.last()).is_some_and(|s| s.end() == subpath.start)
        {
            let first = pieces.remove(0);
            if let Some(last) = pieces.last_mut() {
                last.segments.extend(first.segments);
            }
        }
        out.append(&mut pieces);
    }
    changed.then_some(out)
}

/// The cells of a grid that a region touches: for each row the first column
/// and the one after the last.
pub(crate) fn cells(region: &Region, width: u32, height: u32) -> Vec<(u32, u32, u32)> {
    // Regions that only touch a cell by rounding do not count.
    const SLACK: f64 = 1e-6;
    let around = region.bounds();
    let index = |v: f64, limit: u32| v.clamp(0.0, f64::from(limit)) as u32;
    let mut out = Vec::new();
    for row in index((around.lly + SLACK).floor(), height)..index((around.ury - SLACK).ceil(), height) {
        let (low, high) = (f64::from(row) + SLACK, f64::from(row + 1) - SLACK);
        let part = half(&region.0, ((0.0, low), (1.0, low)), true);
        let part = half(&part, ((0.0, high), (1.0, high)), false);
        if let Some(r) = bounds(part) {
            let (from, to) = (index((r.llx + SLACK).floor(), width), index((r.urx - SLACK).ceil(), width));
            if from < to {
                out.push((row, from, to));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, size: f64) -> Subpath {
        Subpath::polygon(&[(x, y), (x + size, y), (x + size, y + size), (x, y + size)])
    }

    fn region(x: f64, y: f64, size: f64) -> Region {
        Region::from_rect(&Rect::new(x, y, x + size, y + size)).unwrap()
    }

    fn painted(path: &[Subpath], p: Point, even_odd: bool) -> bool {
        let turns: i64 = path.iter().map(|s| winding(&s.flattened(0.001), p)).sum();
        if even_odd { turns % 2 != 0 } else { turns != 0 }
    }

    #[test]
    fn regions_do_not_depend_on_the_order() {
        let r = Region::new(&[(0.0, 2.0), (3.0, 2.0), (0.0, 0.0), (3.0, 0.0)]).unwrap();
        assert_eq!(r, Region::from_rect(&Rect::new(0.0, 0.0, 3.0, 2.0)).unwrap());
        assert!(Region::new(&[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)]).is_none());
        assert!(Region::new(&[(0.0, 0.0), (f64::NAN, 1.0), (2.0, 0.0)]).is_none());
        let grown = r.grown(1.0);
        assert_eq!(grown, Region::from_rect(&Rect::new(-1.0, -1.0, 4.0, 3.0)).unwrap());
        assert!(r.overlaps(&region(2.0, 1.0, 5.0), 0.0) && !r.overlaps(&region(3.0, 0.0, 1.0), 0.0));
        assert!(!r.overlaps(&region(2.95, 0.0, 1.0), 0.1));
    }

    /// Compares the painted points with the definition, for many shapes.
    #[test]
    fn fills_are_cut_exactly() {
        // A star that crosses itself, a ring and a circle of curves.
        let star = Subpath::polygon(&[(5.0, 10.0), (8.0, 1.0), (0.5, 6.5), (9.5, 6.5), (2.0, 1.0)]);
        let mut inner = vec![(2.0, 2.0), (8.0, 2.0), (8.0, 8.0), (2.0, 8.0)];
        inner.reverse();
        let ring = [square(0.0, 0.0, 10.0), Subpath::polygon(&inner)];
        let k = 2.209;
        let circle = Subpath {
            start: (9.0, 5.0),
            segments: vec![
                Segment::Curve((9.0, 5.0 + k), (5.0 + k, 9.0), (5.0, 9.0)),
                Segment::Curve((5.0 - k, 9.0), (1.0, 5.0 + k), (1.0, 5.0)),
                Segment::Curve((1.0, 5.0 - k), (5.0 - k, 1.0), (5.0, 1.0)),
                Segment::Curve((5.0 + k, 1.0), (9.0, 5.0 - k), (9.0, 5.0)),
            ],
            closed: true,
            offset: 0.0,
        };
        let twice = [square(1.0, 1.0, 8.0), square(0.0, 0.0, 9.0), square(12.0, 12.0, 2.0)];
        let tilted = Region::new(&[(5.0, 2.0), (8.0, 5.0), (5.0, 8.0), (2.0, 5.0)]).unwrap();
        for path in [&[star][..], &ring, &[circle], &twice] {
            for region in [region(3.0, 3.0, 4.0), region(4.0, -1.0, 3.0), region(6.0, 5.0, 9.0), tilted.clone()] {
                for even_odd in [false, true] {
                    let cut = cut_fill(path, &region, even_odd, 0.001).unwrap_or_else(|| path.to_vec());
                    for i in 0..60 {
                        for j in 0..60 {
                            let p = (f64::from(i) * 0.2531 - 0.517, f64::from(j) * 0.2537 - 0.513);
                            let inside = edges(&region.0).all(|(a, b)| cross(a, b, p) > 0.0);
                            let expected = painted(path, p, even_odd) && !inside;
                            assert_eq!(painted(&cut, p, even_odd), expected, "{path:?} {region:?} {p:?}");
                        }
                    }
                    // Nothing is left to be cut.
                    assert_eq!(cut_fill(&cut, &region, even_odd, 0.001), None, "{path:?} {region:?}");
                }
            }
        }
    }

    #[test]
    fn areas_around_a_region_get_a_hole() {
        let cut = cut_fill(&[square(0.0, 0.0, 10.0)], &region(2.0, 2.0, 3.0), false, 0.01).unwrap();
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[0], square(0.0, 0.0, 10.0));
        assert_eq!(cut_fill(&[square(0.0, 0.0, 2.0)], &region(2.0, 0.0, 3.0), false, 0.01), None);
        // Completely covered.
        assert_eq!(cut_fill(&[square(3.0, 3.0, 1.0)], &region(2.0, 2.0, 3.0), false, 0.01), Some(Vec::new()));
    }

    #[test]
    fn lines_are_cut() {
        let line = |points: &[Point], closed| Subpath { closed, ..Subpath::polygon(points) };
        let r = region(2.0, -1.0, 2.0);
        let cut = cut_stroke(&[line(&[(0.0, 0.0), (10.0, 0.0)], false)], &r, 0.5, false, 1e-6).unwrap();
        assert_eq!(cut.len(), 2);
        assert!((cut[0].segments[0].end().0 - 1.5).abs() < 1e-3 && (cut[1].start.0 - 4.5).abs() < 1e-3);
        // On the edge.
        assert_eq!(cut_stroke(&[line(&[(0.0, 1.0), (10.0, 1.0)], false)], &r, 0.0, false, 1e-6), None);
        // A closed path that is cut once stays in one piece.
        let cut = cut_stroke(&[square(-5.0, 0.0, 8.0)], &region(2.0, 3.0, 2.0), 0.0, false, 1e-6).unwrap();
        assert_eq!((cut.len(), cut[0].closed, cut[0].segments.len()), (1, false, 5));
        // Dashes begin at the start; what is behind the gap continues them.
        let cut = cut_stroke(&[square(-5.0, 0.0, 8.0)], &region(2.0, 3.0, 2.0), 0.0, true, 1e-6).unwrap();
        assert_eq!(cut.len(), 2);
        assert!(cut[0].offset == 0.0 && (cut[1].offset - 13.0).abs() < 1e-3);
        // A dot and a covered line disappear.
        let dot = line(&[(3.0, 0.0), (3.0, 0.0)], false);
        assert_eq!(cut_stroke(&[dot, line(&[(2.5, 0.0), (3.0, 0.5)], false)], &r, 0.0, false, 1e-6), Some(Vec::new()));
        // Curves far away are kept.
        let curve = Subpath {
            start: (0.0, 0.0),
            segments: vec![Segment::Line((6.0, 0.0)), Segment::Curve((7.0, 0.0), (8.0, 1.0), (8.0, 5.0))],
            closed: false,
            offset: 0.0,
        };
        let cut = cut_stroke(&[curve], &r, 0.0, false, 1e-6).unwrap();
        assert!(matches!(cut[1].segments[1], Segment::Curve(..)));
    }

    #[test]
    fn cells_of_a_grid() {
        assert_eq!(cells(&region(1.5, 0.0, 2.0), 10, 10), [(0, 1, 4), (1, 1, 4)]);
        assert_eq!(cells(&region(8.0, 9.5, 5.0), 10, 10), [(9, 8, 10)]);
        assert!(cells(&region(20.0, 0.0, 5.0), 10, 10).is_empty());
        let triangle = Region::new(&[(0.0, 0.0), (4.0, 0.0), (0.0, 4.0)]).unwrap();
        assert_eq!(cells(&triangle, 4, 4), [(0, 0, 4), (1, 0, 3), (2, 0, 2), (3, 0, 1)]);
    }
}
