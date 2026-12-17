//! The picture, and what is painted into it.

use crate::color::{Converter, ConverterKey, Rgb};
use crate::image::{Kind, Raster, colors, mask};
use crate::path::{Point, SharedPath, extent, scale_of};
use crate::raster::{Pixels, Row, Rule, fill, fill_pixels, upright_rectangle};
use crate::stroke::{Style, stroke};
use telchar_document::{DecodedImage, Matrix, RenderingIntent};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::rc::Rc;

/// How far lines may be away from curves, in pixels.
const TOLERANCE: f64 = 0.1;
/// Lines that are thinner than this, in pixels, are drawn this wide.
const THINNEST_LINE: f64 = 0.125;
/// How many clipping paths are kept.
const CLIPS: usize = 32;
/// The bytes of all images that are kept in the resolution of the picture.
const MAX_RASTERS: usize = 1 << 28;

/// What is painted.
#[derive(Debug, Clone)]
pub(crate) enum Shape {
    Fill {
        path: Rc<SharedPath>,
        rule: Rule,
    },
    Stroke {
        path: Rc<SharedPath>,
        style: Rc<Style>,
        /// Whether thin lines are at least one pixel wide (10.7.5).
        adjusted: bool,
    },
    Image(Rc<SharedImage>, Rc<Converter>),
    /// The samples say where to paint with the current colour.
    Stencil(Rc<SharedImage>),
}

/// An image that many items can have.
#[derive(Debug)]
pub(crate) struct SharedImage {
    pub(crate) image: DecodedImage,
    /// `Intent` (8.6.5.8).
    pub(crate) intent: Option<RenderingIntent>,
    /// Whether a device space takes the place of a profile that cannot be
    /// read.
    pub(crate) is_replaced: bool,
    /// Other images have other numbers.
    pub(crate) number: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub(crate) shape: Shape,
    /// To default user space.
    pub(crate) matrix: Matrix,
    pub(crate) color: Rgb,
    pub(crate) opacity: f64,
    /// The index of the clipping path.
    pub(crate) clip: Option<usize>,
}

impl Item {
    /// The number of its image.
    fn image(&self) -> Option<u64> {
        match &self.shape {
            Shape::Image(image, _) | Shape::Stencil(image) => Some(image.number),
            _ => None,
        }
    }
}

/// An area of default user space: all of these paths together. The glyphs of
/// text are separate (9.3.6).
pub(crate) type Area = Vec<(Rc<SharedPath>, Matrix, Rule)>;

/// The intersection of another clipping path with an area (8.5.4).
#[derive(Debug, Clone)]
pub(crate) struct Clip {
    pub(crate) outer: Option<usize>,
    pub(crate) area: Area,
}

/// Everything that a page shows, from the back to the front.
#[derive(Debug, Default)]
pub(crate) struct Picture {
    pub(crate) items: Vec<Item>,
    pub(crate) clips: Vec<Clip>,
}

/// The pixels that a clipping path lets through.
#[derive(Debug)]
struct Mask {
    area: Pixels,
    /// How much of each pixel of `area`; `None` if it is all.
    coverage: Option<Vec<u8>>,
}

impl Mask {
    /// The coverage from a position in `area` to the end of the row.
    fn row(&self, x: i32, y: i32) -> Option<&[u8]> {
        let (width, coverage) = (self.area.width(), self.coverage.as_ref()?);
        let (x, y) = ((x - self.area.left) as usize, (y - self.area.top) as usize);
        Some(&coverage[y * width + x..(y + 1) * width])
    }
}

pub(crate) struct Canvas {
    all: Pixels,
    /// Red, green, blue and opacity; the colours are multiplied with it.
    data: Vec<[u8; 4]>,
    /// What is painted at the moment.
    region: Pixels,
    masks: BTreeMap<usize, Rc<Mask>>,
    recent: VecDeque<usize>,
    /// How many pixels may still be painted.
    pub(crate) work: u64,
}

/// The product of two parts of 255.
fn times(a: u8, b: u8) -> u8 {
    ((u32::from(a) * u32::from(b) + 127) / 255) as u8
}

fn part(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

impl Canvas {
    /// A canvas that is transparent.
    pub(crate) fn new(all: Pixels) -> Self {
        let data = vec![[0; 4]; all.width() * all.height()];
        Self { all, data, region: all, masks: BTreeMap::new(), recent: VecDeque::new(), work: u64::MAX }
    }

    fn rows(&self, region: Pixels) -> impl Iterator<Item = std::ops::Range<usize>> + use<> {
        let (width, first, length) = (self.all.width(), region.left as usize, region.width());
        (region.top as usize..region.bottom as usize).map(move |y| y * width + first..y * width + first + length)
    }

    /// Paints nothing but the background into a part of the canvas.
    pub(crate) fn clear(&mut self, region: Pixels, [r, g, b, a]: [u8; 4]) {
        let background = [r, g, b, 255].map(|v| times(v, a));
        self.rows(region).for_each(|row| self.data[row].fill(background));
    }

    /// Copies a part of the canvas into a picture of the same size. There,
    /// the colours are not multiplied with the opacity.
    pub(crate) fn copy(&self, region: Pixels, to: &mut [u8]) {
        let (to, _) = to.as_chunks_mut::<4>();
        for row in self.rows(region) {
            for (out, &[r, g, b, a]) in to[row.clone()].iter_mut().zip(&self.data[row]) {
                let of =
                    |v: u8| (u32::from(v) * 255 + u32::from(a) / 2).checked_div(u32::from(a)).unwrap_or(0).min(255);
                *out = if a == 255 { [r, g, b, a] } else { [of(r) as u8, of(g) as u8, of(b) as u8, a] };
            }
        }
    }

    /// Paints what touches a part of the canvas. `view` is from default user
    /// space to pixels, and `boxes` are the pixels that the items can touch.
    /// Returns whether everything was painted.
    pub(crate) fn paint(
        &mut self,
        picture: &Picture,
        boxes: &[Pixels],
        view: &Matrix,
        region: Pixels,
        rasters: &mut Rasters,
    ) -> bool {
        self.region = region;
        self.masks.clear();
        self.recent.clear();
        let mut clip = (None, Rc::new(Mask { area: region, coverage: None }));
        for (item, area) in picture.items.iter().zip(boxes) {
            if item.opacity <= 0.0 || area.intersection(&region).is_empty() {
                continue;
            }
            if self.work == 0 {
                return false;
            }
            if clip.0 != item.clip {
                clip = (item.clip, self.mask(picture, item.clip, view));
            }
            if !clip.1.area.is_empty() {
                self.item(item, &clip.1, &item.matrix.then(view), rasters);
            }
        }
        true
    }

    fn mask(&mut self, picture: &Picture, clip: Option<usize>, view: &Matrix) -> Rc<Mask> {
        let mut missing = Vec::new();
        let mut at = clip;
        let mut mask = loop {
            let Some(index) = at else { break Rc::new(Mask { area: self.region, coverage: None }) };
            if let Some(mask) = self.masks.get(&index) {
                break Rc::clone(mask);
            }
            missing.push(index);
            at = picture.clips[index].outer;
        };
        for index in missing.into_iter().rev() {
            mask = Rc::new(self.narrowed(&mask, &picture.clips[index].area, view));
            self.masks.insert(index, Rc::clone(&mask));
            self.recent.push_back(index);
            if self.recent.len() > CLIPS
                && let Some(old) = self.recent.pop_front()
            {
                self.masks.remove(&old);
            }
        }
        mask
    }

    fn narrowed(&mut self, outer: &Mask, area: &Area, view: &Matrix) -> Mask {
        let parts: Vec<(Vec<Vec<Point>>, Rule)> = area
            .iter()
            .map(|(path, matrix, rule)| (path.transformed(&matrix.then(view)).polygons(TOLERANCE), *rule))
            .collect();
        let points = parts.iter().flat_map(|(polygons, _)| polygons.iter().flatten());
        let around = extent(points.filter(|p| p.0.is_finite() && p.1.is_finite()));
        let Some(around) = around else { return Mask { area: Pixels::NONE, coverage: None } };
        let area = Pixels::around(around).intersection(&outer.area);
        let is_rectangle = matches!(parts.as_slice(), [(polygons, _)] if upright_rectangle(polygons).is_some());
        if area.is_empty() || (is_rectangle && outer.coverage.is_none()) {
            // Every pixel that it touches (10.7.4).
            return Mask { area, coverage: None };
        }
        let width = area.width();
        let size = width * area.height();
        self.work = self.work.saturating_sub(size as u64);
        let mut coverage = vec![if is_rectangle { 255 } else { 0u8 }; size];
        for (polygons, rule) in parts.iter().filter(|_| !is_rectangle) {
            fill(polygons, *rule, area, &mut |row| {
                let at = (row.y - area.top) as usize * width + (row.x - area.left) as usize;
                for (out, &new) in coverage[at..].iter_mut().zip(row.coverage) {
                    *out = 255 - times(255 - *out, 255 - new);
                }
            });
        }
        for (y, line) in (area.top..area.bottom).zip(coverage.chunks_exact_mut(width)) {
            if let Some(outer) = outer.row(area.left, y) {
                line.iter_mut().zip(outer).for_each(|(c, &o)| *c = times(*c, o));
            }
        }
        Mask { area, coverage: Some(coverage) }
    }

    fn item(&mut self, item: &Item, clip: &Mask, matrix: &Matrix, rasters: &mut Rasters) {
        match &item.shape {
            Shape::Fill { path, rule } => {
                let polygons = path.transformed(matrix).polygons(TOLERANCE);
                self.polygons(&polygons, *rule, clip, item);
            }
            Shape::Stroke { path, style, adjusted } => {
                let scale = scale_of(matrix);
                if !scale.is_finite() || scale <= 1e-9 {
                    return;
                }
                // A width of 0 is a line of one pixel (8.4.3.2).
                let pixels = match style.width * scale {
                    0.0 => 1.0,
                    w if *adjusted && w < 0.5 => 1.0,
                    w => w.max(THINNEST_LINE),
                };
                let style = Style { width: pixels / scale, ..Style::clone(style) };
                let tolerance = TOLERANCE / scale;
                let mut polygons = stroke(&path.flattened(tolerance), &style, tolerance);
                for p in polygons.iter_mut().flatten() {
                    *p = matrix.apply(p.0, p.1);
                }
                self.polygons(&polygons, Rule::NonZero, clip, item);
            }
            Shape::Image(image, _) | Shape::Stencil(image) => self.image(image, clip, matrix, item, rasters),
        }
    }

    fn polygons(&mut self, polygons: &[Vec<Point>], rule: Rule, clip: &Mask, item: &Item) {
        let [r, g, b] = item.color;
        let color = [r, g, b, 255];
        fill(polygons, rule, clip.area, &mut |row| self.row(&row, clip, |_, _| color, part(item.opacity)));
    }

    /// Paints a row of pixels with colours that are multiplied with their
    /// opacity.
    fn row(&mut self, row: &Row<'_>, clip: &Mask, color: impl Fn(i32, i32) -> [u8; 4], opacity: u8) {
        self.work = self.work.saturating_sub(row.coverage.len() as u64);
        let at = row.y as usize * self.all.width() + row.x as usize;
        let mask = clip.row(row.x, row.y);
        for (i, (pixel, &coverage)) in self.data[at..].iter_mut().zip(row.coverage).enumerate() {
            let mut part = mask.map_or(coverage, |mask| times(coverage, mask[i]));
            if opacity != 255 {
                part = times(part, opacity);
            }
            if part == 0 {
                continue;
            }
            let color = color(row.x + i as i32, row.y);
            let rest = 255 - times(color[3], part);
            for (out, new) in pixel.iter_mut().zip(color) {
                let sum = u32::from(new) * u32::from(part) + u32::from(*out) * u32::from(rest);
                *out = ((sum + 127) / 255).min(255) as u8;
            }
        }
    }

    /// Paints an image into the unit square of `matrix` (8.9.5.1).
    fn image(&mut self, image: &SharedImage, clip: &Mask, matrix: &Matrix, item: &Item, rasters: &mut Rasters) {
        let (matrix, is_whole) = fitted(matrix);
        let Some(inverse) = matrix.inverse() else { return };
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| matrix.apply(x, y));
        let Some(around) = extent(&corners).filter(|e| e.iter().all(|v| v.is_finite())) else { return };
        let area = Pixels::around(around).intersection(&clip.area);
        if area.is_empty() {
            return;
        }
        let length = |x: f64, y: f64| x.hypot(y).ceil().clamp(1.0, 1e6) as usize;
        let size = [length(matrix.a, matrix.b), length(matrix.c, matrix.d)];
        let converter = match &item.shape {
            Shape::Image(_, converter) => Some(&**converter),
            _ => None,
        };
        let raster = rasters.get(image, converter, size, &mut self.work);
        let [r, g, b] = item.color;
        let plain = [r, g, b, 255];
        let color = |x: i32, y: i32| {
            let (u, v) = inverse.apply(f64::from(x) + 0.5, f64::from(y) + 0.5);
            raster.at(u, 1.0 - v, plain)
        };
        let mut paint = |row: Row<'_>| self.row(&row, clip, color, part(item.opacity));
        if is_whole {
            fill_pixels(area, &mut paint);
        } else {
            fill(&[corners.to_vec()], Rule::NonZero, area, &mut paint);
        }
    }
}

/// An image in the resolution of the picture.
struct ImageRaster {
    /// Stencil masks have none.
    colors: Option<Raster<4>>,
    mask: Option<Raster<1>>,
}

impl ImageRaster {
    fn new(image: &DecodedImage, converter: Option<&Converter>, size: [usize; 2]) -> Self {
        let Some(converter) = converter else {
            return Self { colors: None, mask: Some(mask(image, Kind::Stencil, size)) };
        };
        let kind = |is_soft: bool| if is_soft { Kind::Soft } else { Kind::Stencil };
        let mask = image.mask.as_ref().map(|m| mask(&m.image, kind(m.is_soft), size));
        Self { colors: Some(colors(image, converter, size)), mask }
    }

    /// `plain` is the colour of stencil masks.
    fn at(&self, x: f64, y: f64, plain: [u8; 4]) -> [u8; 4] {
        let color = self.colors.as_ref().map_or(plain, |c| c.at(x, y));
        self.mask.as_ref().map_or(color, |mask| {
            let [part] = mask.at(x, y);
            color.map(|v| times(v, part))
        })
    }

    fn bytes(&self) -> usize {
        self.colors.as_ref().map_or(0, Raster::bytes) + self.mask.as_ref().map_or(0, Raster::bytes)
    }
}

/// The number of an image, its colours if it is no stencil mask, and the size.
type RasterKey = (u64, Option<ConverterKey>, [usize; 2]);

/// Images in the sizes that are needed, as long as they are in the picture.
#[derive(Default)]
pub(crate) struct Rasters {
    kept: HashMap<RasterKey, Rc<ImageRaster>>,
    bytes: usize,
}

impl Rasters {
    fn get(
        &mut self,
        shared: &SharedImage,
        converter: Option<&Converter>,
        size: [usize; 2],
        work: &mut u64,
    ) -> Rc<ImageRaster> {
        let image = &shared.image;
        // More pixels than samples make no difference.
        let mask = image.mask.as_ref().map_or((0, 0), |m| (m.image.width, m.image.height));
        let most = [image.width.max(mask.0), image.height.max(mask.1)];
        let size = [size[0].min(most[0] as usize), size[1].min(most[1] as usize)];
        let key = (shared.number, converter.map(|c| c.key), size);
        if let Some(raster) = self.kept.get(&key) {
            return Rc::clone(raster);
        }
        *work = work.saturating_sub(u64::from(image.width) * u64::from(image.height));
        let raster = Rc::new(ImageRaster::new(image, converter, size));
        if self.bytes + raster.bytes() <= MAX_RASTERS {
            self.bytes += raster.bytes();
            self.kept.insert(key, Rc::clone(&raster));
        }
        raster
    }

    /// Forgets what is not in the picture any more.
    pub(crate) fn keep(&mut self, picture: &Picture) {
        let numbers: BTreeSet<u64> = picture.items.iter().filter_map(Item::image).collect();
        self.kept.retain(|(number, ..), _| numbers.contains(number));
        self.bytes = self.kept.values().map(|raster| raster.bytes()).sum();
    }
}

/// The matrix of an image so that it covers whole pixels, if it is upright:
/// those whose centres are inside (10.7.4), but at least one.
fn fitted(m: &Matrix) -> (Matrix, bool) {
    let small = |v: f64| v.abs() < 1e-3;
    // The position and the length of a side.
    let fit = |from: f64, by: f64| {
        let (low, high) = (from.min(from + by), from.max(from + by));
        let (mut first, mut end) = ((low - 1e-6).round(), (high - 1e-6).round());
        if end <= first {
            first = low.floor();
            end = first + 1.0;
        }
        if by < 0.0 { (end, first - end) } else { (first, end - first) }
    };
    if small(m.b) && small(m.c) {
        let ((e, a), (f, d)) = (fit(m.e, m.a), fit(m.f, m.d));
        (Matrix { a, b: 0.0, c: 0.0, d, e, f }, true)
    } else if small(m.a) && small(m.d) {
        let ((e, c), (f, b)) = (fit(m.e, m.c), fit(m.f, m.b));
        (Matrix { a: 0.0, b, c, d: 0.0, e, f }, true)
    } else {
        (*m, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::Layout;
    use crate::path::{Path, Step};

    const ONE: Matrix = Matrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rc<SharedPath> {
        let mut path = Path::default();
        path.add_rect(x, y, w, h);
        path.shared()
    }

    fn item(x: f64, y: f64, w: f64, h: f64, color: Rgb) -> Item {
        let shape = Shape::Fill { path: rect(x, y, w, h), rule: Rule::NonZero };
        Item { shape, matrix: ONE, color, opacity: 1.0, clip: None }
    }

    fn canvas(picture: &Picture, background: [u8; 4], work: u64) -> (bool, Vec<u8>) {
        let all = Pixels { left: 0, top: 0, right: 4, bottom: 2 };
        let mut canvas = Canvas::new(all);
        canvas.work = work;
        canvas.clear(all, background);
        let boxes = Layout::new(picture, &ONE, all).boxes;
        let is_complete = canvas.paint(picture, &boxes, &ONE, all, &mut Rasters::default());
        let mut out = vec![0; 32];
        canvas.copy(all, &mut out);
        (is_complete, out)
    }

    fn painted(item: Item, clips: Vec<Clip>, background: [u8; 4]) -> Vec<[u8; 4]> {
        let (is_complete, out) = canvas(&Picture { items: vec![item], clips }, background, u64::MAX);
        assert!(is_complete);
        out.as_chunks::<4>().0.to_vec()
    }

    #[test]
    fn opacity_and_edges() {
        let red = item(0.5, 0.0, 2.5, 1.0, [255, 0, 0]);
        let on_white = painted(red.clone(), Vec::new(), [255; 4]);
        assert_eq!(on_white[..4], [[255, 127, 127, 255], [255, 0, 0, 255], [255, 0, 0, 255], [255; 4]]);
        assert_eq!(on_white[4], [255; 4]);
        // Without a background, the colour stays pure.
        let clear = painted(red.clone(), Vec::new(), [0; 4]);
        assert_eq!(clear[..2], [[255, 0, 0, 128], [255, 0, 0, 255]]);
        assert_eq!(clear[3], [0; 4]);
        let faint = painted(Item { opacity: 0.2, ..red }, Vec::new(), [255; 4]);
        assert_eq!(faint[1], [255, 204, 204, 255]);
    }

    #[test]
    fn clips_8_5_4() {
        let green = item(0.0, 0.0, 4.0, 2.0, [0, 255, 0]);
        // A rectangle lets every pixel through that it touches; then half
        // of a pixel under a diagonal.
        let wedge = Path { steps: vec![Step::Move((0.0, 0.0)), Step::Line((2.0, 0.0)), Step::Line((0.0, 2.0))] };
        let clips = vec![
            Clip { outer: None, area: vec![(rect(0.0, 0.0, 1.5, 0.5), ONE, Rule::NonZero)] },
            Clip { outer: Some(0), area: vec![(wedge.shared(), ONE, Rule::NonZero)] },
        ];
        let out = painted(Item { clip: Some(1), ..green.clone() }, clips, [0; 4]);
        let parts: Vec<u8> = out.iter().map(|p| p[3]).collect();
        assert_eq!(parts, [255, 128, 0, 0, 0, 0, 0, 0]);
        // Nothing is inside of an empty path.
        let nothing = vec![Clip { outer: None, area: Vec::new() }];
        let out = painted(Item { clip: Some(0), ..green }, nothing, [0; 4]);
        assert!(out.iter().all(|p| *p == [0; 4]));
    }

    #[test]
    fn images_cover_whole_pixels_10_7_4() {
        let m = |a, b, c, d, e, f| Matrix { a, b, c, d, e, f };
        assert_eq!(fitted(&m(2.2, 0.0, 0.0, -3.0, 1.4, 5.6)), (m(3.0, 0.0, 0.0, -3.0, 1.0, 6.0), true));
        // Thin ones do not disappear.
        assert_eq!(fitted(&m(0.1, 0.0, 0.0, 4.0, 1.2, 0.0)).0, m(1.0, 0.0, 0.0, 4.0, 1.0, 0.0));
        assert_eq!(fitted(&m(0.0, 2.0, -3.0, 0.0, 4.0, 1.0)).0, m(0.0, 2.0, -3.0, 0.0, 4.0, 1.0));
        assert!(!fitted(&m(1.0, 1.0, -1.0, 1.0, 0.0, 0.0)).1);
    }

    #[test]
    fn the_work_is_limited() {
        let items = vec![item(0.0, 0.0, 4.0, 2.0, [0; 3]); 10];
        let picture = Picture { items, clips: Vec::new() };
        assert!(!canvas(&picture, [0; 4], 20).0);
        assert!(canvas(&picture, [0; 4], 100).0);
    }
}
