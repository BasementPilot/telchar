//! The colours of shadings (ISO 32000-2 8.7.4.5).

use crate::changes::{hash_numbers, hash_of};
use crate::color::Converter;
use crate::layer::{Cover, MAX_CHANNELS, Source};
use crate::path::{Point, extent, scale_of};
use std::hash::Hash;
use std::rc::Rc;
use telchar_document::coverage::raster::Pixels;
use telchar_document::{ColorFunction, DrawnShading, Geometry, Matrix, MeshEdge, MeshVertex, Patch};

/// Steps of the colours along a shading.
const STEPS: usize = 1024;
/// The points across and down with which the edge of a shading is smoothed.
const POINTS: usize = 4;
/// The most parts into which a side of a patch is divided.
const MOST_PARTS: f64 = 64.0;

/// Colours that depend on one value, at equal steps.
#[derive(Debug)]
struct Ramp {
    domain: [f64; 2],
    channels: usize,
    colors: Vec<f32>,
}

impl Ramp {
    fn new(function: &ColorFunction, domain: [f64; 2], converter: &Converter) -> Self {
        let channels = converter.channels();
        let mut colors = vec![0.0; (STEPS + 1) * channels];
        for (i, color) in colors.chunks_exact_mut(channels).enumerate() {
            let t = domain[0] + i as f64 / STEPS as f64 * (domain[1] - domain[0]);
            converter.color(&function.eval_near(&[t]).unwrap_or_default(), color);
        }
        Self { domain, channels, colors }
    }

    /// `part` is from 0 to 1.
    fn at(&self, part: f64, color: &mut [f32]) {
        let at = part.clamp(0.0, 1.0) * STEPS as f64;
        let first = (at as usize).min(STEPS - 1);
        let (rest, n) = ((at - first as f64) as f32, self.channels);
        let (a, b) = (&self.colors[first * n..(first + 1) * n], &self.colors[(first + 1) * n..(first + 2) * n]);
        color.iter_mut().zip(a.iter().zip(b)).for_each(|(out, (a, b))| *out = a + (b - a) * rest);
    }

    fn at_value(&self, t: f64, color: &mut [f32]) {
        let [low, high] = self.domain;
        self.at(if high > low { (t - low) / (high - low) } else { 0.0 }, color);
    }
}

/// How the values at the points of a mesh become colours.
#[derive(Debug)]
enum MeshColors {
    Ramp(Ramp),
    Components(Rc<Converter>),
}

/// A part of a mesh in the space of the shading.
#[derive(Debug, Clone, PartialEq)]
struct Corner {
    point: Point,
    values: Vec<f64>,
}

/// 4 x 4 control points: the first index goes with u, and the second with v.
type Control = [[Point; 4]; 4];

/// The colours belong to (u, v) = (0, 0), (0, 1), (1, 1) and (1, 0).
#[derive(Debug, Clone, PartialEq)]
struct Tensor {
    control: Control,
    values: [Vec<f64>; 4],
}

#[derive(Debug)]
enum Kind {
    Function {
        /// From the space of the shading to the domain.
        inverse: Matrix,
        domain: [[f64; 2]; 2],
        function: ColorFunction,
        converter: Rc<Converter>,
    },
    Axial {
        coords: [f64; 4],
        extend: [bool; 2],
        ramp: Ramp,
    },
    Radial {
        coords: [f64; 6],
        extend: [bool; 2],
        ramp: Ramp,
    },
    Triangles(Vec<[Corner; 3]>, MeshColors),
    Patches(Vec<Tensor>, MeshColors),
    /// Nothing can be painted.
    Nothing,
}

/// A shading with the colours that are mixed.
#[derive(Debug)]
pub(crate) struct Shade {
    kind: Kind,
    bbox: Option<[f64; 4]>,
    /// Only for patterns.
    background: Option<Rc<[f32]>>,
    channels: usize,
    /// Equal shadings have the same.
    pub(crate) hash: u64,
}

/// Where a point is in a shading.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Spot {
    Outside,
    /// On the way from the start to the end.
    Part(f64),
    Point(f64, f64),
}

impl Shade {
    /// `number` stands for the shading, and `converter` is for its colour
    /// space.
    pub(crate) fn new(drawn: &DrawnShading, number: u64, converter: &Rc<Converter>, is_pattern: bool) -> Self {
        let shading = &drawn.shading;
        let first = drawn.domain.first().copied().unwrap_or([0.0, 1.0]);
        let mesh_colors = || match &shading.mesh_function {
            Some(function) => {
                let domain = function.domain().first().copied().unwrap_or([0.0, 1.0]);
                MeshColors::Ramp(Ramp::new(function, domain, converter))
            }
            None => MeshColors::Components(Rc::clone(converter)),
        };
        let kind = match &shading.geometry {
            Geometry::FunctionBased { matrix, function } => {
                let inverse = matrix.unwrap_or(Matrix::IDENTITY).inverse();
                let second = drawn.domain.get(1).copied().unwrap_or([0.0, 1.0]);
                inverse.map_or(Kind::Nothing, |inverse| Kind::Function {
                    inverse,
                    domain: [first, second],
                    function: function.clone(),
                    converter: Rc::clone(converter),
                })
            }
            Geometry::Axial { coords, function, extend } => {
                Kind::Axial { coords: *coords, extend: *extend, ramp: Ramp::new(function, first, converter) }
            }
            Geometry::Radial { coords, function, extend } => {
                Kind::Radial { coords: *coords, extend: *extend, ramp: Ramp::new(function, first, converter) }
            }
            Geometry::Triangles(vertices) => Kind::Triangles(triangles(vertices), mesh_colors()),
            Geometry::Lattice { columns, vertices } => Kind::Triangles(lattice(*columns, vertices), mesh_colors()),
            Geometry::Coons(patches) | Geometry::Tensor(patches) => Kind::Patches(tensors(patches), mesh_colors()),
        };
        let background = shading.background.as_ref().filter(|_| is_pattern).map(|color| converter.ink(color));
        Self {
            kind,
            bbox: shading.bbox.map(|b| [b.llx, b.lly, b.urx, b.ury]),
            background,
            channels: converter.channels(),
            hash: hash_of(|to| (number, converter.key, is_pattern).hash(to)),
        }
    }

    fn spot(&self, (x, y): Point) -> Spot {
        if self.bbox.is_some_and(|[left, bottom, right, top]| x < left || x > right || y < bottom || y > top) {
            return Spot::Outside;
        }
        let part = |part: Option<f64>| part.map_or(Spot::Outside, Spot::Part);
        match &self.kind {
            Kind::Function { inverse, domain: [across, up], .. } => {
                let (u, v) = inverse.apply(x, y);
                let is_inside = (across[0]..=across[1]).contains(&u) && (up[0]..=up[1]).contains(&v);
                if is_inside { Spot::Point(u, v) } else { Spot::Outside }
            }
            Kind::Axial { coords, extend, .. } => part(axial(coords, *extend, x, y)),
            Kind::Radial { coords, extend, .. } => part(radial(coords, *extend, x, y)),
            Kind::Triangles(..) | Kind::Patches(..) | Kind::Nothing => Spot::Outside,
        }
    }

    fn color(&self, spot: Spot, color: &mut [f32]) {
        match (&self.kind, spot) {
            (Kind::Axial { ramp, .. } | Kind::Radial { ramp, .. }, Spot::Part(part)) => ramp.at(part, color),
            (Kind::Function { function, converter, .. }, Spot::Point(u, v)) => {
                converter.color(&function.eval_near(&[u, v]).unwrap_or_default(), color);
            }
            _ => {}
        }
    }

    fn is_mesh(&self) -> bool {
        matches!(self.kind, Kind::Triangles(..) | Kind::Patches(..))
    }
}

/// How far a point is along the line (8.7.4.5.3).
fn axial([x0, y0, x1, y1]: &[f64; 4], extend: [bool; 2], x: f64, y: f64) -> Option<f64> {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let length = dx * dx + dy * dy;
    let part = ((x - x0) * dx + (y - y0) * dy) / length;
    is_painted(part, extend).then(|| part.clamp(0.0, 1.0))
}

/// NaN is not.
fn is_painted(part: f64, extend: [bool; 2]) -> bool {
    (0.0..=1.0).contains(&part) || (part < 0.0 && extend[0]) || (part > 1.0 && extend[1])
}

/// The last circle that goes through a point (8.7.4.5.4).
fn radial([x0, y0, r0, x1, y1, r1]: &[f64; 6], extend: [bool; 2], x: f64, y: f64) -> Option<f64> {
    let (dx, dy, dr, px, py) = (x1 - x0, y1 - y0, r1 - r0, x - x0, y - y0);
    let a = dx * dx + dy * dy - dr * dr;
    let b = px * dx + py * dy + r0 * dr;
    let c = px * px + py * py - r0 * r0;
    let size = dx * dx + dy * dy + dr * dr;
    if size == 0.0 {
        return None;
    }
    let parts = if a.abs() < 1e-9 * size {
        [c / (2.0 * b), f64::NAN]
    } else {
        let root = (b * b - a * c).sqrt();
        let (one, other) = ((b + root) / a, (b - root) / a);
        [one.max(other), one.min(other)]
    };
    let is_valid = |part: &f64| is_painted(*part, extend) && r0 + part * dr >= 0.0;
    parts.into_iter().find(is_valid).map(|part| part.clamp(0.0, 1.0))
}

// Meshes

fn corner(vertex: &MeshVertex) -> Corner {
    Corner { point: vertex.point, values: vertex.color.clone() }
}

/// 8.7.4.5.5
fn triangles(vertices: &[MeshVertex]) -> Vec<[Corner; 3]> {
    let mut out: Vec<[Corner; 3]> = Vec::new();
    let mut rest = vertices;
    while let [vertex, others @ ..] = rest {
        match (vertex.edge, out.last(), others) {
            (MeshEdge::First, Some([_, b, c]), _) => out.push([b.clone(), c.clone(), corner(vertex)]),
            (MeshEdge::Second, Some([a, _, c]), _) => out.push([a.clone(), c.clone(), corner(vertex)]),
            (_, _, [b, c, after @ ..]) => {
                out.push([corner(vertex), corner(b), corner(c)]);
                rest = after;
                continue;
            }
            _ => break,
        }
        rest = others;
    }
    out
}

/// 8.7.4.5.6
fn lattice(columns: usize, vertices: &[MeshVertex]) -> Vec<[Corner; 3]> {
    let rows: Vec<&[MeshVertex]> = vertices.chunks_exact(columns.max(2)).collect();
    let mut out = Vec::new();
    for pair in rows.windows(2) {
        let [above, below] = pair else { continue };
        for (top, bottom) in above.windows(2).zip(below.windows(2)) {
            let ([a, b], [c, d]) = (top, bottom) else { continue };
            out.push([corner(a), corner(b), corner(c)]);
            out.push([corner(b), corner(c), corner(d)]);
        }
    }
    out
}

/// Patches with all of their points (8.7.4.5.7, 8.7.4.5.8).
fn tensors(patches: &[Patch]) -> Vec<Tensor> {
    let mut out: Vec<Tensor> = Vec::new();
    // The boundary and the colours of the last patch.
    let mut last: Option<(Vec<Point>, Vec<Vec<f64>>)> = None;
    for patch in patches {
        let (mut points, mut values) = (patch.points.clone(), patch.colors.clone());
        if patch.edge != MeshEdge::New {
            let Some((before, colors)) = &last else { break };
            let first = match patch.edge {
                MeshEdge::First => 1,
                MeshEdge::Second => 2,
                _ => 3,
            };
            points = (0..4).map(|i| before[(first * 3 + i) % 12]).chain(points).collect();
            values = [colors[first].clone(), colors[(first + 1) % 4].clone()].into_iter().chain(values).collect();
        }
        let (Some(boundary), Ok(colors)) = (points.get(..12), <[Vec<f64>; 4]>::try_from(values.clone())) else { break };
        let b = |i: usize| boundary[i];
        let mut control: Control = [
            [b(0), b(1), b(2), b(3)],
            [b(11), (0.0, 0.0), (0.0, 0.0), b(4)],
            [b(10), (0.0, 0.0), (0.0, 0.0), b(5)],
            [b(9), b(8), b(7), b(6)],
        ];
        let inner = match points.get(12..16) {
            Some(&[a, b, c, d]) => [[a, b], [d, c]],
            _ => inner_points(&control),
        };
        for (column, inner) in control[1..3].iter_mut().zip(inner) {
            column[1..3].copy_from_slice(&inner);
        }
        out.push(Tensor { control, values: colors });
        last = Some((boundary.to_vec(), values));
    }
    out
}

/// The points that make a tensor-product patch of a Coons patch
/// (8.7.4.5.8).
fn inner_points(p: &Control) -> [[Point; 2]; 2] {
    let of = |i: usize, j: usize| {
        // The nearest corner is (i, j) of the corners, the others are
        // mirrored.
        let near = |a: usize, flip: bool| if flip { 3 - a } else { a };
        let at = |a: usize, b: usize| p[near(a, i == 1)][near(b, j == 1)];
        let sum = |v: fn(Point) -> f64| {
            (-4.0 * v(at(0, 0)) + 6.0 * (v(at(0, 1)) + v(at(1, 0))) - 2.0 * (v(at(0, 3)) + v(at(3, 0)))
                + 3.0 * (v(at(3, 1)) + v(at(1, 3)))
                - v(at(3, 3)))
                / 9.0
        };
        (sum(|p| p.0), sum(|p| p.1))
    };
    [[of(0, 0), of(0, 1)], [of(1, 0), of(1, 1)]]
}

fn bernstein(t: f64) -> [f64; 4] {
    let s = 1.0 - t;
    [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
}

impl Tensor {
    /// The point and the values for a pair of coordinates.
    fn at(&self, u: f64, v: f64) -> Corner {
        let (across, up) = (bernstein(u), bernstein(v));
        let mut point = (0.0, 0.0);
        for (column, a) in self.control.iter().zip(across) {
            for (p, b) in column.iter().zip(up) {
                point.0 += p.0 * a * b;
                point.1 += p.1 * a * b;
            }
        }
        let weights = [(1.0 - u) * (1.0 - v), (1.0 - u) * v, u * v, u * (1.0 - v)];
        let value = |i: usize| self.values.iter().zip(weights).map(|(c, w)| c.get(i).copied().unwrap_or(0.0) * w).sum();
        Corner { point, values: (0..self.values[0].len()).map(value).collect() }
    }

    fn transformed(&self, m: &Matrix) -> Self {
        let control = self.control.map(|column| column.map(|p| m.apply(p.0, p.1)));
        Self { control, values: self.values.clone() }
    }

    /// The triangles in the order in which they are painted: where the patch covers itself, the part with the greatest v
    /// and then the greatest u is on top.
    fn divide(&self, paint: &mut impl FnMut(&[Corner; 3])) {
        let length =
            |points: [Point; 4]| points.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1)).sum::<f64>();
        let parts = |longest: f64| (longest / 4.0).ceil().clamp(1.0, MOST_PARTS) as usize;
        let up = (0..4).map(|i| length(self.control[i])).fold(0.0, f64::max);
        let across = (0..4).map(|j| length([0, 1, 2, 3].map(|i: usize| self.control[i][j]))).fold(0.0, f64::max);
        let (columns, rows) = (parts(across), parts(up));
        let part = |i: usize, of: usize| i as f64 / of as f64;
        let row = |j: usize| (0..=columns).map(|i| self.at(part(i, columns), part(j, rows))).collect::<Vec<_>>();
        let mut below = row(0);
        for j in 1..=rows {
            let above = row(j);
            for i in 0..columns {
                let [a, b, c, d] = [&below[i], &below[i + 1], &above[i], &above[i + 1]].map(Corner::clone);
                paint(&[a, b.clone(), c.clone()]);
                paint(&[b, c, d]);
            }
            below = above;
        }
    }
}

/// The pixels of a mesh. Each has the colour of its centre: meshes beside
/// each other have neither gaps nor seams between them.
pub(crate) struct MeshRaster {
    pub(crate) area: Pixels,
    channels: usize,
    colors: Vec<f32>,
    is_inside: Vec<bool>,
}

impl MeshRaster {
    /// `None` if the shading is no mesh.
    /// `work` becomes less by the pixels of all parts, and nothing is painted
    /// after it.
    pub(crate) fn new(shade: &Shade, matrix: &Matrix, area: Pixels, work: &mut u64) -> Option<Self> {
        let moved = |corner: &Corner| Corner { point: matrix.apply(corner.point.0, corner.point.1), ..corner.clone() };
        let is_here = |points: &mut dyn Iterator<Item = Point>| {
            let points: Vec<Point> = points.collect();
            let is_finite = points.iter().all(|p| p.0.is_finite() && p.1.is_finite());
            let around = extent(&points).filter(|_| is_finite);
            around.is_some_and(|around| !Pixels::around(around).intersection(&area).is_empty())
        };
        let colors = match &shade.kind {
            Kind::Triangles(_, colors) | Kind::Patches(_, colors) => colors,
            _ => return None,
        };
        let count = match (colors, &shade.kind) {
            (MeshColors::Components(_), Kind::Triangles(triangles, _)) => triangles.first().map(|t| t[0].values.len()),
            (MeshColors::Components(_), Kind::Patches(patches, _)) => patches.first().map(|p| p.values[0].len()),
            _ => None,
        };
        let count = count.unwrap_or(1).max(1);
        let size = area.width() * area.height();
        let mut values = vec![0f32; size * count];
        let mut is_inside = vec![false; size];
        let mut paint = |triangle: &[Corner; 3]| {
            if *work > 0 {
                let pixels = paint_triangle(triangle, area, count, &mut values, &mut is_inside);
                *work = work.saturating_sub(1 + pixels as u64);
            }
        };
        match &shade.kind {
            Kind::Triangles(triangles, _) => {
                for triangle in triangles {
                    let triangle = [0, 1, 2].map(|i| moved(&triangle[i]));
                    if is_here(&mut triangle.iter().map(|c| c.point)) {
                        paint(&triangle);
                    }
                }
            }
            Kind::Patches(patches, _) => {
                for patch in patches {
                    let patch = patch.transformed(matrix);
                    if is_here(&mut patch.control.iter().flatten().copied()) {
                        patch.divide(&mut paint);
                    }
                }
            }
            _ => {}
        }
        let channels = shade.channels;
        let mut out = vec![0f32; size * channels];
        for (at, color) in out.chunks_exact_mut(channels).enumerate().filter(|(at, _)| is_inside[*at]) {
            let values = &values[at * count..(at + 1) * count];
            match colors {
                MeshColors::Ramp(ramp) => ramp.at_value(f64::from(values[0]), color),
                MeshColors::Components(converter) => {
                    let mut wide = [0f64; MAX_CHANNELS];
                    wide.iter_mut().zip(values).for_each(|(wide, &v)| *wide = f64::from(v));
                    converter.color(&wide[..count.min(MAX_CHANNELS)], color);
                }
            }
        }
        Some(Self { area, channels, colors: out, is_inside })
    }

    pub(crate) fn bytes(&self) -> usize {
        self.colors.len() * size_of::<f32>() + self.is_inside.len()
    }

    fn at(&self, x: i32, y: i32, color: &mut [f32]) -> f32 {
        let at = (y - self.area.top) as usize * self.area.width() + (x - self.area.left) as usize;
        color.copy_from_slice(&self.colors[at * self.channels..(at + 1) * self.channels]);
        if self.is_inside[at] { 1.0 } else { 0.0 }
    }
}

/// Writes the values of a triangle to the pixels whose centres are inside.
/// Returns how many pixels it looked at.
fn paint_triangle(
    triangle: &[Corner; 3],
    area: Pixels,
    count: usize,
    values: &mut [f32],
    is_inside: &mut [bool],
) -> usize {
    let [a, b, c] = [0, 1, 2].map(|i| triangle[i].point);
    let Some([left, top, right, bottom]) = extent(&[a, b, c]) else { return 0 };
    let around = Pixels::around([left, top, right, bottom]).intersection(&area);
    let size = (b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1);
    if around.is_empty() || !size.is_normal() {
        return 0;
    }
    for y in around.top..around.bottom {
        for x in around.left..around.right {
            let at = (y - area.top) as usize * area.width() + (x - area.left) as usize;
            let p = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            let second = ((p.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (p.1 - a.1)) / size;
            let third = ((b.0 - a.0) * (p.1 - a.1) - (p.0 - a.0) * (b.1 - a.1)) / size;
            let weights = [1.0 - second - third, second, third];
            if weights.iter().any(|w| *w < -1e-9) {
                continue;
            }
            is_inside[at] = true;
            for (i, out) in values[at * count..(at + 1) * count].iter_mut().enumerate() {
                let value = |corner: usize| triangle[corner].values.get(i).copied().unwrap_or(0.0) * weights[corner];
                *out = (value(0) + value(1) + value(2)) as f32;
            }
        }
    }
    around.width() * around.height()
}

/// A shading in pixels.
pub(crate) struct PlacedShade {
    shade: Rc<Shade>,
    /// From pixels to the space of the shading.
    inverse: Matrix,
    /// Whether it has edges that are smoothed. Those of types 1 and 4 to 7 are
    /// not: files put several of them beside each other, and both would let
    /// some of the page through.
    is_bounded: bool,
    mesh: Option<Rc<MeshRaster>>,
}

impl PlacedShade {
    /// `matrix` is from the space of the shading to pixels. Meshes need their
    /// pixels.
    pub(crate) fn new(shade: &Rc<Shade>, matrix: &Matrix, mesh: Option<Rc<MeshRaster>>) -> Option<Self> {
        let inverse = matrix.inverse().filter(|_| scale_of(matrix).is_finite())?;
        let is_bounded = match &shade.kind {
            Kind::Axial { extend, .. } => shade.bbox.is_some() || *extend != [true, true],
            Kind::Radial { .. } => true,
            _ => false,
        };
        Some(Self { shade: Rc::clone(shade), inverse, is_bounded, mesh })
    }

    fn spot(&self, x: f64, y: f64) -> Spot {
        self.shade.spot(self.inverse.apply(x, y))
    }

    /// The colour, and how much of the pixel it covers.
    fn own(&self, x: i32, y: i32, color: &mut [f32]) -> f32 {
        let (left, top) = (f64::from(x), f64::from(y));
        if let Some(mesh) = &self.mesh {
            let coverage = mesh.at(x, y, color);
            let (u, v) = self.inverse.apply(left + 0.5, top + 0.5);
            let is_outside = |[l, b, r, t]: [f64; 4]| u < l || u > r || v < b || v > t;
            return if self.shade.bbox.is_some_and(is_outside) { 0.0 } else { coverage };
        }
        let center = self.spot(left + 0.5, top + 0.5);
        let is_there = center != Spot::Outside;
        let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
        let is_even = !self.is_bounded
            || corners.iter().all(|(dx, dy)| (self.spot(left + dx, top + dy) != Spot::Outside) == is_there);
        if is_even {
            self.shade.color(center, color);
            return if is_there { 1.0 } else { 0.0 };
        }
        let mut sum = [0f32; MAX_CHANNELS];
        let mut count = 0;
        for i in 0..POINTS * POINTS {
            let offset = |i: usize| (i as f64 + 0.5) / POINTS as f64;
            let spot = self.spot(left + offset(i % POINTS), top + offset(i / POINTS));
            if spot != Spot::Outside {
                count += 1;
                self.shade.color(spot, color);
                sum.iter_mut().zip(&*color).for_each(|(sum, c)| *sum += c);
            }
        }
        color.iter_mut().zip(sum).for_each(|(c, sum)| *c = sum / count.max(1) as f32);
        count as f32 / (POINTS * POINTS) as f32
    }
}

impl Source for PlacedShade {
    fn at(&self, x: i32, y: i32, color: &mut [f32]) -> Cover {
        let shape = self.own(x, y, color);
        match &self.shade.background {
            Some(background) => {
                color.iter_mut().zip(&**background).for_each(|(c, b)| *c = b + (*c - b) * shape);
                [1.0; 2]
            }
            None => [shape; 2],
        }
    }
}

impl Shade {
    /// The pixels of a mesh; `None` for other shadings.
    pub(crate) fn mesh(&self, matrix: &Matrix, area: Pixels, work: &mut u64) -> Option<MeshRaster> {
        if self.is_mesh() { MeshRaster::new(self, matrix, area, work) } else { None }
    }
}

/// A number for the place of a shading.
pub(crate) fn place_number(shade: &Shade, m: &Matrix) -> u64 {
    hash_of(|to| {
        shade.hash.hash(to);
        hash_numbers(&m.to_array(), to);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axial_8_7_4_5_3() {
        let coords = [1.0, 0.0, 3.0, 0.0];
        let at = |extend, x| axial(&coords, extend, x, 7.0);
        assert_eq!(at([false; 2], 1.5), Some(0.25));
        assert_eq!((at([false; 2], 0.0), at([false; 2], 4.0)), (None, None));
        assert_eq!((at([true; 2], 0.0), at([true; 2], 4.0)), (Some(0.0), Some(1.0)));
        // Without a length, nothing is painted.
        assert_eq!(axial(&[1.0; 4], [true; 2], 5.0, 1.0), None);
    }

    #[test]
    fn radial_8_7_4_5_4() {
        // Circles in each other.
        let rings = [0.0, 0.0, 1.0, 0.0, 0.0, 3.0];
        assert_eq!(radial(&rings, [false; 2], 2.0, 0.0), Some(0.5));
        assert_eq!(radial(&rings, [false; 2], 0.5, 0.0), None);
        assert_eq!(radial(&rings, [true; 2], 0.5, 0.0), Some(0.0));
        assert_eq!(radial(&rings, [true; 2], 9.0, 0.0), Some(1.0));
        // A cylinder: the later circle is on top.
        let cylinder = [0.0, 0.0, 1.0, 4.0, 0.0, 1.0];
        assert_eq!(radial(&cylinder, [false; 2], 1.0, 0.0), Some(0.5));
        assert_eq!(radial(&cylinder, [true; 2], 2.0, 1.5), None);
        // A cone ends at its tip.
        let cone = [0.0, 0.0, 0.0, 4.0, 0.0, 1.0];
        assert_eq!(radial(&cone, [true; 2], -1.0, 0.0), None);
        assert!(radial(&cone, [true; 2], 40.0, 0.0).is_some());
        assert_eq!(radial(&[1.0; 6], [true; 2], 1.0, 1.0), None);
    }

    #[test]
    fn coons_patches_have_inner_points() {
        // A square whose sides are divided evenly is flat.
        let third = |i: usize| i as f64 / 3.0;
        let at = |x, y| (third(x), third(y));
        let boundary = [
            at(0, 0),
            at(0, 1),
            at(0, 2),
            at(0, 3),
            at(1, 3),
            at(2, 3),
            at(3, 3),
            at(3, 2),
            at(3, 1),
            at(3, 0),
            at(2, 0),
            at(1, 0),
        ];
        let patch = Patch::new(&boundary, [&[0.0], &[1.0], &[2.0], &[3.0]]);
        let next = Patch::connected(MeshEdge::Second, &[at(4, 0); 8], [&[7.0], &[8.0]]);
        let found = tensors(&[patch, next]);
        for (i, column) in found[0].control.iter().enumerate() {
            for (j, p) in column.iter().enumerate() {
                assert!((p.0 - third(i)).abs() < 1e-9 && (p.1 - third(j)).abs() < 1e-9, "{i} {j} {p:?}");
            }
        }
        let middle = found[0].at(0.5, 0.25);
        assert!((middle.point.0 - 0.5).abs() < 1e-9 && (middle.point.1 - 0.25).abs() < 1e-9);
        assert!((middle.values[0] - (0.375 * 3.0 + 0.125 * 3.0)).abs() < 1e-9, "{middle:?}");
        // The side from the third to the fourth corner is shared.
        assert_eq!(found[1].control[0], [at(3, 3), at(3, 2), at(3, 1), at(3, 0)]);
        assert_eq!(found[1].values.concat(), [2.0, 3.0, 7.0, 8.0]);
    }

    #[test]
    fn triangles_8_7_4_5_5() {
        let vertex = |edge, v: f64| MeshVertex::connected(edge, v, 0.0, &[v]);
        let vertices = [
            vertex(MeshEdge::New, 1.0),
            vertex(MeshEdge::New, 2.0),
            vertex(MeshEdge::New, 3.0),
            vertex(MeshEdge::First, 4.0),
            vertex(MeshEdge::Second, 5.0),
            vertex(MeshEdge::New, 6.0),
        ];
        let found = triangles(&vertices);
        let numbers: Vec<[f64; 3]> = found.iter().map(|t| [0, 1, 2].map(|i| t[i].values[0])).collect();
        assert_eq!(numbers, [[1.0, 2.0, 3.0], [2.0, 3.0, 4.0], [2.0, 4.0, 5.0]]);
        assert_eq!(lattice(3, &vertices).len(), 4);
    }
}
