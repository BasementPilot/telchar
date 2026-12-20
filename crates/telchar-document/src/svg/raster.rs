//! The same picture as the content stream of a canvas, in pixels. Filters
//! calculate with them.

use super::canvas::Line;
use super::values::Step;
use crate::content::{FillRule, LineCap, LineJoin};
use crate::coverage::blend::Mode;
use crate::coverage::path::{self, Path, Point, scale_of};
use crate::coverage::raster::Rule;
use crate::coverage::stroke::{Cap, Join, Style, stroke};
use crate::geometry::Matrix;
use crate::grid::{Frame, Grid, Pixel, over};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use telchar_fonts::color::Paint as Gradient;
use telchar_syntax::Name;

/// How far lines may be away from curves, in pixels.
const TOLERANCE: f64 = 0.1;

/// What areas are filled with.
#[derive(Debug)]
pub(super) enum Source {
    Color([f32; 3]),
    /// A gradient with its colours at ascending places, and the matrix from
    /// pixels to its coordinates.
    Gradient(Gradient, Vec<(f64, [f32; 3])>, Matrix),
    /// The tile of a pattern, which begins at the origin, its size, and the
    /// matrix from pixels to its coordinates.
    Tile(Grid, Frame, (f64, f64), Matrix),
}

impl Source {
    fn at(&self, x: f64, y: f64) -> Pixel {
        let opaque = |[r, g, b]: [f32; 3]| [r, g, b, 1.0];
        match self {
            Self::Color(rgb) => opaque(*rgb),
            Self::Gradient(paint, stops, matrix) => {
                place(paint, matrix.apply(x, y)).map_or([0.0; 4], |at| opaque(color_at(stops, at)))
            }
            Self::Tile(grid, frame, (width, height), matrix) => {
                let (x, y) = matrix.apply(x, y);
                let (x, y) = (x.rem_euclid(*width) * frame.scale, y.rem_euclid(*height) * frame.scale);
                grid.between(x - 0.5, y - 0.5)
            }
        }
    }
}

/// Where in a gradient a point is.
fn place(paint: &Gradient, (x, y): Point) -> Option<f64> {
    match paint {
        Gradient::Linear { from, to, .. } => {
            let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
            Some(((x - from[0]) * dx + (y - from[1]) * dy) / (dx * dx + dy * dy))
        }
        Gradient::Radial { from, to, .. } => {
            // The largest circle through the point whose radius is not
            // negative (ISO 32000-2 8.7.4.5.4).
            let [dx, dy, dr] = [0, 1, 2].map(|i| to[i] - from[i]);
            let (px, py, r) = (x - from[0], y - from[1], from[2]);
            let a = dx * dx + dy * dy - dr * dr;
            let b = px * dx + py * dy + r * dr;
            let c = px * px + py * py - r * r;
            let roots = if a.abs() < 1e-12 {
                [c / (2.0 * b); 2]
            } else {
                let root = (b * b - a * c).sqrt();
                let (one, two) = ((b + root) / a, (b - root) / a);
                [one.max(two), one.min(two)]
            };
            roots.into_iter().find(|t| t.is_finite() && r + t * dr >= 0.0)
        }
        _ => None,
    }
}

fn color_at(stops: &[(f64, [f32; 3])], at: f64) -> [f32; 3] {
    let next = stops.partition_point(|stop| stop.0 <= at);
    match (next.checked_sub(1).and_then(|i| stops.get(i)), stops.get(next)) {
        (Some(a), Some(b)) => {
            let part = ((at - a.0) / (b.0 - a.0)) as f32;
            std::array::from_fn(|i| a.1[i] + (b.1[i] - a.1[i]) * part)
        }
        (Some(only), None) | (None, Some(only)) => only.1,
        (None, None) => [0.0; 3],
    }
}

#[derive(Debug, Clone)]
struct State {
    /// How much of each pixel is inside of the clipping paths.
    clip: Option<Rc<Vec<f32>>>,
    mask: Option<Rc<Vec<f32>>>,
    /// For areas and for lines.
    alpha: [f32; 2],
    sources: [Rc<Source>; 2],
    blend: Mode,
}

#[derive(Debug)]
pub(super) struct Raster {
    pub(super) frame: Frame,
    pub(super) grid: Grid,
    /// From the beginning of the content stream to pixels.
    base: Matrix,
    state: State,
    saved: Vec<State>,
    /// The patterns by their resource names.
    pub(super) patterns: BTreeMap<Name, Rc<Source>>,
    /// How many pixels were calculated.
    pub(super) work: Rc<Cell<u64>>,
    /// How many groups this one is in.
    pub(super) level: usize,
}

impl Raster {
    /// `base` leads from the beginning of the content stream to the units of
    /// the frame.
    pub(super) fn new(frame: Frame, base: &Matrix, work: Rc<Cell<u64>>, level: usize) -> Self {
        let black = Rc::new(Source::Color([0.0; 3]));
        let state =
            State { clip: None, mask: None, alpha: [1.0; 2], sources: [Rc::clone(&black), black], blend: Mode::Normal };
        work.set(work.get() + (frame.width * frame.height) as u64);
        Self {
            frame,
            grid: frame.empty(),
            base: base.then(&frame.matrix()),
            state,
            saved: Vec::new(),
            patterns: BTreeMap::new(),
            work,
            level,
        }
    }

    /// For a group that is drawn with a matrix.
    pub(super) fn inner(&self, matrix: &Matrix) -> Self {
        let mut out = Self::new(self.frame, &Matrix::IDENTITY, Rc::clone(&self.work), self.level + 1);
        out.base = matrix.then(&self.base);
        out
    }

    /// From user space to pixels.
    pub(super) fn to_pixels(&self, matrix: &Matrix) -> Matrix {
        matrix.then(&self.base)
    }

    pub(super) fn save(&mut self) {
        self.saved.push(self.state.clone());
    }

    pub(super) fn restore(&mut self) {
        if let Some(state) = self.saved.pop() {
            self.state = state;
        }
    }

    pub(super) fn set_alpha(&mut self, alpha: [f64; 2]) {
        self.state.alpha = alpha.map(|v| v as f32);
    }

    pub(super) fn set_blend(&mut self, name: &str) {
        self.state.blend = Mode::named(name.as_bytes()).unwrap_or_default();
    }

    /// Only the opacity or the luminosity of a group is shown from now on.
    pub(super) fn set_mask(&mut self, group: &Grid, by_luminosity: bool) {
        let value = |pixel: &Pixel| if by_luminosity { luminosity(*pixel) } else { pixel[3] };
        self.state.mask = Some(Rc::new(group.pixels.iter().map(value).collect()));
    }

    pub(super) fn set_source(&mut self, is_stroke: bool, source: Rc<Source>) {
        self.state.sources[usize::from(is_stroke)] = source;
    }

    pub(super) fn clip(&mut self, steps: &[Step], rule: FillRule, matrix: &Matrix) {
        let mut covers = vec![0.0; self.grid.pixels.len()];
        self.work.set(self.work.get() + covers.len() as u64);
        let polygons = of_steps(steps).transformed(&self.to_pixels(matrix)).polygons(TOLERANCE);
        let before = self.state.clip.take();
        self.frame.fill(&polygons, rule_of(rule), &mut |at, part| {
            covers[at] = part * before.as_ref().map_or(1.0, |before| before[at]);
        });
        self.state.clip = Some(Rc::new(covers));
    }

    /// Fills a path or draws a line along it.
    pub(super) fn draw(&mut self, path: &Path, line: Option<&Line>, rule: FillRule, matrix: &Matrix) {
        let to_pixels = self.to_pixels(matrix);
        let (polygons, rule) = match line {
            None => (path.transformed(&to_pixels).polygons(TOLERANCE), rule_of(rule)),
            Some(line) => {
                let tolerance = TOLERANCE / scale_of(&to_pixels).max(1e-12);
                let mut polygons = stroke(&path.flattened(tolerance), &style_of(line), tolerance);
                polygons.iter_mut().flatten().for_each(|p| *p = to_pixels.apply(p.0, p.1));
                (polygons, Rule::NonZero)
            }
        };
        let source = Rc::clone(&self.state.sources[usize::from(line.is_some())]);
        let alpha = self.state.alpha[usize::from(line.is_some())];
        let (frame, width) = (self.frame, self.frame.width);
        let mut count = 0;
        frame.fill(&polygons, rule, &mut |at, part| {
            count += 1;
            let pixel = source.at((at % width) as f64 + 0.5, (at / width) as f64 + 0.5);
            self.put(at, pixel.map(|value| value * part * alpha));
        });
        self.work.set(self.work.get() + count);
    }

    /// Draws a picture whose unit square is placed by a matrix.
    pub(super) fn draw_picture(&mut self, picture: &Grid, matrix: &Matrix) {
        let to_pixels = self.to_pixels(matrix);
        let (frame, alpha) = (self.frame, self.state.alpha[0]);
        let mut count = picture.pixels.len() as u64;
        frame.draw(picture, &to_pixels, &mut |at, pixel| {
            count += 1;
            self.put(at, pixel.map(|value| value * alpha));
        });
        self.work.set(self.work.get() + count);
    }

    /// Draws a group with the same pixels.
    pub(super) fn draw_group(&mut self, group: &Grid) {
        let alpha = self.state.alpha[0];
        self.work.set(self.work.get() + group.pixels.len() as u64);
        for (at, pixel) in group.pixels.iter().enumerate().filter(|(_, pixel)| pixel[3] > 0.0) {
            self.put(at, pixel.map(|value| value * alpha));
        }
    }

    fn put(&mut self, at: usize, mut pixel: Pixel) {
        for covers in [&self.state.clip, &self.state.mask].into_iter().flatten() {
            pixel = pixel.map(|value| value * covers[at]);
        }
        let below = &mut self.grid.pixels[at];
        *below = blended(*below, pixel, self.state.blend);
    }
}

/// A colour above another one (ISO 32000-2 11.3.6).
pub(super) fn blended(below: Pixel, above: Pixel, mode: Mode) -> Pixel {
    if mode == Mode::Normal || below[3] <= 0.0 || above[3] <= 0.0 {
        return over(below, above);
    }
    let plain = |[r, g, b, a]: Pixel| [r, g, b].map(|value| (value / a).min(1.0));
    let (b, s) = (plain(below), plain(above));
    let mut mixed = [0.0; 3];
    mode.mix(3, &b, &s, &mut mixed);
    let alpha = below[3] * above[3];
    let mut out = over(below, above);
    for (i, value) in out.iter_mut().take(3).enumerate() {
        // Where both are, the mixed colour replaces the one above.
        *value += alpha * (mixed[i] - s[i]);
    }
    out
}

/// On black.
fn luminosity([r, g, b, _]: Pixel) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn rule_of(rule: FillRule) -> Rule {
    if rule == FillRule::EvenOdd { Rule::EvenOdd } else { Rule::NonZero }
}

pub(super) fn of_steps(steps: &[Step]) -> Path {
    let step = |step: &Step| match *step {
        Step::Move(p) => path::Step::Move(p),
        Step::Line(p) => path::Step::Line(p),
        Step::Curve(a, b, c) | Step::Arc(a, b, c) => path::Step::Curve(a, b, c),
        Step::Close => path::Step::Close,
    };
    Path { steps: steps.iter().map(step).collect() }
}

fn style_of(line: &Line) -> Style {
    Style {
        width: line.width,
        cap: match line.cap {
            LineCap::Butt => Cap::Butt,
            LineCap::Round => Cap::Round,
            LineCap::ProjectingSquare => Cap::Square,
        },
        join: match line.join {
            LineJoin::Miter => Join::Miter,
            LineJoin::Round => Join::Round,
            LineJoin::Bevel => Join::Bevel,
        },
        miter_limit: line.miter_limit,
        dashes: line.dashes.clone(),
        phase: line.phase,
    }
}
