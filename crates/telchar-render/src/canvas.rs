//! The picture, and what is painted into it. Pages without transparency
//! groups are painted directly with bytes. All others are painted with more
//! exact numbers in the space where their colours are mixed, one part of the
//! page after the other, and become sRGB at the end (ISO 32000-2 11.4.7).

use crate::changes::{Place, around_all, places};
use crate::color::{Blending, Converter, Inks, part};
use crate::image::{PlacedImage, Rasters, times};
use crate::layer::{Cover, Layer, Limits, Look, MAX_CHANNELS, Source};
use crate::path::{Point, extent, scale_of};
use crate::picture::{Area, Effect, Group, Item, Paint, Picture, Shape, SoftMask, Tiling};
use crate::shade::{MeshRaster, PlacedShade, place_number};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::rc::Rc;
use telchar_document::Matrix;
use telchar_document::coverage::blend::Mode;
use telchar_document::coverage::raster::{Pixels, Row, Rule, fill, fill_pixels, upright_rectangle};
use telchar_document::coverage::stroke::{Style, stroke};

/// How far lines may be away from curves, in pixels.
pub(crate) const TOLERANCE: f64 = 0.1;
/// Lines that are thinner than this, in pixels, are drawn this wide.
const THINNEST_LINE: f64 = 0.125;
/// How many clipping paths are kept.
const CLIPS: usize = 32;
/// The bytes of soft masks, meshes and tiles that are kept.
const MOST_KEPT: usize = 1 << 28;
/// The most dashes of a path. With more, it is drawn in one piece.
const MOST_DASHES: f64 = 1_000_000.0;
/// How many pixels are painted at the same time.
const BAND: usize = 1 << 21;
/// The same for pages with groups, whose pixels need more memory.
const LAYER_BAND: usize = 1 << 19;
/// The most tiles of a pattern that are painted one by one, and the most
/// items in all of them.
const MOST_TILES: f64 = 4000.0;
const MOST_ITEMS: f64 = 200_000.0;
/// The same for patterns that need what is behind them, if a tile has at
/// least some pixels.
const MOST_ITEMS_ON_BACKDROP: f64 = 2_000_000.0;
const LEAST_TILE: f64 = 4.0;
/// Otherwise, one tile is painted with this many pixels for a pixel, and
/// repeated.
const FINER: f64 = 4.0;
/// The most pixels across and down of such a tile.
const LARGEST_TILE: f64 = 1024.0;
/// More neighbours than this do not reach into a tile.
const MOST_NEIGHBOURS: f64 = 8.0;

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

/// What items are painted on.
trait Surface {
    fn flat(&mut self, row: &Row<'_>, limits: Limits<'_>, ink: &[f32], look: &Look);
    fn image(&mut self, row: &Row<'_>, limits: Limits<'_>, image: &PlacedImage, look: &Look);
    fn each(&mut self, row: &Row<'_>, limits: Limits<'_>, source: &dyn Source, look: &Look);
    /// For groups, and for what depends on the backdrop.
    fn layer(&self) -> Option<&Layer>;
}

impl Surface for Layer {
    fn flat(&mut self, row: &Row<'_>, limits: Limits<'_>, ink: &[f32], look: &Look) {
        Self::flat(self, row, limits, ink, look);
    }

    fn image(&mut self, row: &Row<'_>, limits: Limits<'_>, image: &PlacedImage, look: &Look) {
        Self::each(self, row, limits, image, look);
    }

    fn each(&mut self, row: &Row<'_>, limits: Limits<'_>, source: &dyn Source, look: &Look) {
        Self::each(self, row, limits, source, look);
    }

    fn layer(&self) -> Option<&Layer> {
        Some(self)
    }
}

/// The pixels of the picture.
struct Bytes {
    all: Pixels,
    /// Red, green, blue and opacity; the colours are multiplied with it.
    data: Vec<[u8; 4]>,
}

impl Bytes {
    fn rows(&self, region: Pixels) -> impl Iterator<Item = std::ops::Range<usize>> + use<> {
        let (width, first, length) = (self.all.width(), region.left as usize, region.width());
        (region.top as usize..region.bottom as usize).map(move |y| y * width + first..y * width + first + length)
    }

    /// Paints a row of pixels with colours that are multiplied with their
    /// opacity.
    fn row(&mut self, row: &Row<'_>, clip: Option<&[u8]>, color: impl Fn(i32, i32) -> [u8; 4], opacity: u8) {
        let at = row.y as usize * self.all.width() + row.x as usize;
        for (i, (pixel, &coverage)) in self.data[at..].iter_mut().zip(row.coverage).enumerate() {
            let mut part = clip.map_or(coverage, |clip| times(coverage, clip[i]));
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
}

impl Surface for Bytes {
    fn flat(&mut self, row: &Row<'_>, limits: Limits<'_>, ink: &[f32], look: &Look) {
        let [r, g, b] = [0, 1, 2].map(|i| part(ink.get(i).copied().unwrap_or(0.0)));
        self.row(row, limits.clip, |_, _| [r, g, b, 255], part(look.opacity));
    }

    fn image(&mut self, row: &Row<'_>, limits: Limits<'_>, image: &PlacedImage, look: &Look) {
        self.row(row, limits.clip, |x, y| image.rgb(x, y), part(look.opacity));
    }

    fn each(&mut self, row: &Row<'_>, limits: Limits<'_>, source: &dyn Source, look: &Look) {
        let color = |x: i32, y: i32| {
            let mut color = [0.0; MAX_CHANNELS];
            let [_, alpha] = source.at(x, y, &mut color[..3]);
            [color[0] * alpha, color[1] * alpha, color[2] * alpha, alpha].map(part)
        };
        self.row(row, limits.clip, color, part(look.opacity));
    }

    fn layer(&self) -> Option<&Layer> {
        None
    }
}

/// What is kept from one item to the next, and how many pixels may still be
/// painted.
pub(crate) struct Means<'m> {
    rasters: &'m mut Rasters,
    work: u64,
}

impl Means<'_> {
    fn spend(&mut self, pixels: usize) {
        self.work = self.work.saturating_sub(pixels as u64);
    }

    /// Fills polygons, unless their edges are more work than what is left:
    /// each of them is looked at in every row that it crosses.
    fn fill(&mut self, polygons: &[Vec<Point>], rule: Rule, area: Pixels, paint: &mut dyn FnMut(Row<'_>, &mut Self)) {
        let (top, bottom) = (f64::from(area.top), f64::from(area.bottom));
        let edge = |(a, b): (&Point, &Point)| 1.0 + (a.1.max(b.1).min(bottom) - a.1.min(b.1).max(top)).max(0.0) * 16.0;
        let edges = |p: &Vec<Point>| p.iter().zip(p.iter().cycle().skip(1)).map(edge).sum::<f64>();
        let edges = polygons.iter().map(edges).sum::<f64>() as u64;
        self.work = self.work.saturating_sub(edges);
        if self.work > 0 {
            fill(polygons, rule, area, &mut |row| paint(row, self));
        }
    }
}

pub(crate) struct Canvas {
    bytes: Bytes,
}

/// How much of each ink there is, for a proof: for each channel the pixels
/// in rows.
pub(crate) type Plates = Vec<Vec<u8>>;

impl Canvas {
    /// A canvas that is transparent.
    pub(crate) fn new(all: Pixels) -> Self {
        Self { bytes: Bytes { all, data: vec![[0; 4]; all.width() * all.height()] } }
    }

    /// Paints nothing but the background into a part of the canvas.
    pub(crate) fn clear(&mut self, region: Pixels, [r, g, b, a]: [u8; 4]) {
        let background = [r, g, b, 255].map(|v| times(v, a));
        self.bytes.rows(region).for_each(|row| self.bytes.data[row].fill(background));
    }

    /// Copies a part of the canvas into a picture of the same size. There,
    /// the colours are not multiplied with the opacity.
    pub(crate) fn copy(&self, region: Pixels, to: &mut [u8]) {
        let (to, _) = to.as_chunks_mut::<4>();
        for row in self.bytes.rows(region) {
            for (out, &[r, g, b, a]) in to[row.clone()].iter_mut().zip(&self.bytes.data[row]) {
                let of =
                    |v: u8| (u32::from(v) * 255 + u32::from(a) / 2).checked_div(u32::from(a)).unwrap_or(0).min(255);
                *out = if a == 255 { [r, g, b, a] } else { [of(r) as u8, of(g) as u8, of(b) as u8, a] };
            }
        }
    }

    /// Paints what touches a part of the canvas. `view` is from default user
    /// space to pixels, and `places` are those of the items. `work` is how
    /// many pixels may be painted. Returns whether everything was painted.
    /// `plates` get the inks instead of the picture.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint(
        &mut self,
        picture: &Picture,
        places: &[Place],
        view: &Matrix,
        region: Pixels,
        rasters: &mut Rasters,
        work: &mut u64,
        mut plates: Option<&mut Plates>,
    ) -> bool {
        let is_simple = picture.is_simple();
        let most = if is_simple { BAND } else { LAYER_BAND };
        let rows = (most / region.width().max(1)).max(1) as i32;
        let mut means = Means { rasters, work: *work };
        let mut is_complete = true;
        let mut top = region.top;
        while top < region.bottom && is_complete {
            let band = Pixels { top, bottom: (top + rows).min(region.bottom), ..region };
            top = band.bottom;
            let mut painter = Painter::new(picture, *view, band, self.bytes.all);
            if is_simple {
                is_complete = painter.paint(&picture.items, places, &mut self.bytes, &mut means);
                continue;
            }
            let mut layer = new_layer(band, &picture.blending);
            is_complete = painter.paint(&picture.items, places, &mut layer, &mut means);
            if let Some(plates) = &mut plates {
                for (channel, plate) in plates.iter_mut().enumerate() {
                    for (y, row) in (band.top..band.bottom).zip(self.bytes.rows(band)) {
                        let tints = (band.left..band.right).map(|x| part(layer.tint(x, y, channel)));
                        plate[row].iter_mut().zip(tints).for_each(|(out, tint)| *out = tint);
                    }
                }
                continue;
            }
            let inks = picture.blending.inks.as_deref();
            let source = Converted { inks, ..Converted::new(&layer, picture.converter.as_deref()) };
            let look = Look { opacity: 1.0, mode: Mode::Normal, is_shape: false, keeps: 0 };
            fill_pixels(band, &mut |row| self.bytes.each(&row, Limits::default(), &source, &look));
        }
        *work = means.work;
        is_complete
    }
}

fn new_layer(area: Pixels, blending: &Blending) -> Layer {
    Layer::new(area, blending.process, blending.spots())
}

/// The result of a group in the space of the group around.
struct Converted<'l> {
    layer: &'l Layer,
    converter: Option<&'l Converter>,
    /// Where a proof becomes the picture, the spot colours that end there.
    inks: Option<&'l Inks>,
    /// Neighbours often have the same colour.
    last: std::cell::Cell<([f32; 4], [f32; 4])>,
}

impl<'l> Converted<'l> {
    fn new(layer: &'l Layer, converter: Option<&'l Converter>) -> Self {
        Self { layer, converter, inks: None, last: std::cell::Cell::new(([f32::NAN; 4], [0.0; 4])) }
    }
}

impl Source for Converted<'_> {
    fn at(&self, x: i32, y: i32, color: &mut [f32]) -> Cover {
        let Some(converter) = self.converter else { return self.layer.at(x, y, color) };
        let mut own = [0.0; MAX_CHANNELS];
        let cover = self.layer.at(x, y, &mut own[..self.layer.channels]);
        if cover[1] > 0.0 {
            let (process, spots) = own[..self.layer.channels].split_at(self.layer.process);
            if let Some(inks) = self.inks
                && spots.iter().any(|spot| *spot < 1.0)
            {
                let proof = converter.proof(&own[..self.layer.channels], inks);
                color.iter_mut().zip(proof).for_each(|(out, v)| *out = v);
                return cover;
            }
            let (known, mut result) = self.last.get();
            let mut now = [0.0; 4];
            now.iter_mut().zip(process).for_each(|(now, v)| *now = *v);
            if now != known {
                converter.mixed_quickly(process, &mut result);
                self.last.set((now, result));
            }
            let count = converter.process().min(color.len());
            let (to, rest) = color.split_at_mut(count);
            to.iter_mut().zip(result).for_each(|(out, v)| *out = v);
            // Spot colours go through groups as they are (11.7.3).
            rest.iter_mut().zip(spots).for_each(|(out, v)| *out = *v);
        }
        cover
    }
}

/// The values of a soft mask.
struct SoftRaster {
    area: Pixels,
    values: Vec<f32>,
    outside: f32,
}

impl SoftRaster {
    fn row(&self, x: i32, y: i32, out: &mut Vec<f32>, length: usize) {
        out.clear();
        let is_row = (self.area.top..self.area.bottom).contains(&y);
        let value = |x: i32| {
            if !is_row || x < self.area.left || x >= self.area.right {
                return self.outside;
            }
            self.values[(y - self.area.top) as usize * self.area.width() + (x - self.area.left) as usize]
        };
        out.extend((x..x + length as i32).map(value));
    }
}

/// What gives the colours of an item.
enum Colors<'i> {
    Flat(&'i [f32]),
    Image(PlacedImage),
    Shade(PlacedShade),
    Tiles(Rc<Layer>),
    Repeated(Rc<Repeated>),
}

/// Paints a picture into a part of a canvas or of a group.
struct Painter<'p> {
    picture: &'p Picture,
    /// From the space of the picture to pixels.
    view: Matrix,
    region: Pixels,
    /// The whole page.
    all: Pixels,
    /// How many pixels there are for a pixel of the page.
    finer: f64,
    masks: BTreeMap<usize, Rc<Mask>>,
    recent: VecDeque<usize>,
    softs: HashMap<*const SoftMask, Rc<SoftRaster>>,
    meshes: HashMap<u64, Rc<MeshRaster>>,
    tiles: HashMap<*const Tiling, Rc<Layer>>,
    repeated: HashMap<*const Tiling, Rc<Repeated>>,
    /// The bytes of the last four, and of those of the groups around.
    kept: [usize; 2],
}

impl<'p> Painter<'p> {
    fn new(picture: &'p Picture, view: Matrix, region: Pixels, all: Pixels) -> Self {
        Self {
            picture,
            view,
            region,
            all,
            finer: 1.0,
            masks: BTreeMap::new(),
            recent: VecDeque::new(),
            softs: HashMap::new(),
            meshes: HashMap::new(),
            tiles: HashMap::new(),
            repeated: HashMap::new(),
            kept: [0; 2],
        }
    }

    /// Makes room for something else that is kept.
    fn keep(&mut self, bytes: usize) {
        let [own, around] = &mut self.kept;
        if *own + *around + bytes > MOST_KEPT {
            self.softs.clear();
            self.meshes.clear();
            self.tiles.clear();
            self.repeated.clear();
            *own = 0;
        }
        *own += bytes;
    }

    /// Returns whether everything was painted.
    fn paint<S: Surface>(&mut self, items: &[Item], places: &[Place], to: &mut S, means: &mut Means<'_>) -> bool {
        let mut clip = (None, Rc::new(Mask { area: self.region, coverage: None }));
        for (item, place) in items.iter().zip(places) {
            // In a knockout group, they remove what is below.
            if item.opacity <= 0.0 && to.layer().is_none() {
                continue;
            }
            let area = place.area.intersection(&self.region);
            if area.is_empty() {
                continue;
            }
            if means.work == 0 {
                return false;
            }
            if clip.0 != item.clip {
                clip = (item.clip, self.mask(item.clip, means));
            }
            let area = area.intersection(&clip.1.area);
            if !area.is_empty() {
                self.item(item, place, area, &clip.1, to, means);
            }
        }
        // Whatever used it up may be incomplete.
        means.work > 0
    }

    fn mask(&mut self, clip: Option<usize>, means: &mut Means<'_>) -> Rc<Mask> {
        let mut missing = Vec::new();
        let mut at = clip;
        let mut mask = loop {
            let Some(index) = at else { break Rc::new(Mask { area: self.region, coverage: None }) };
            if let Some(mask) = self.masks.get(&index) {
                break Rc::clone(mask);
            }
            missing.push(index);
            at = self.picture.clips[index].outer;
        };
        for index in missing.into_iter().rev() {
            mask = Rc::new(narrowed(&mask, &self.picture.clips[index].area, &self.view, means));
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

    /// Paints an item. `area` is what it can touch inside of `clip`.
    fn item<S: Surface>(
        &mut self,
        item: &Item,
        place: &Place,
        area: Pixels,
        clip: &Mask,
        to: &mut S,
        means: &mut Means<'_>,
    ) {
        let Effect { mode, mask, is_shape, keeps } = item.effect.as_deref().cloned().unwrap_or_default();
        let look = Look { opacity: item.opacity as f32, mode, is_shape, keeps };
        let soft = mask.map(|mask| self.soft(&mask, means));
        let mut values = Vec::new();
        let mut limits = |row: &Row<'_>, paint: &mut dyn FnMut(Limits<'_>)| {
            let clip = clip.row(row.x, row.y);
            if let Some(soft) = &soft {
                soft.row(row.x, row.y, &mut values, row.coverage.len());
            }
            paint(Limits { clip, soft: soft.as_ref().map(|_| values.as_slice()) });
        };
        if let Shape::Group(group) = &item.shape {
            let Some(layer) = to.layer().and_then(|around| self.group(group, &place.inner, area, around, means)) else {
                return;
            };
            let source = Converted::new(&layer, group.converter.as_deref());
            means.spend(area.width() * area.height());
            fill_pixels(area, &mut |row| limits(&row, &mut |limits| to.each(&row, limits, &source, &look)));
            return;
        }
        let matrix = item.matrix.then(&self.view);
        let Some(colors) = self.colors(item, &matrix, area, to, means) else { return };
        let mut paint = |row: Row<'_>, means: &mut Means<'_>| {
            means.spend(row.coverage.len());
            limits(&row, &mut |limits| match &colors {
                Colors::Flat(ink) => to.flat(&row, limits, ink, &look),
                Colors::Image(image) => to.image(&row, limits, image, &look),
                Colors::Shade(shade) => to.each(&row, limits, shade, &look),
                Colors::Tiles(layer) => to.each(&row, limits, &**layer, &look),
                Colors::Repeated(tile) => to.each(&row, limits, &**tile, &look),
            });
        };
        match &item.shape {
            Shape::Fill { path, rule } => {
                if let Some((glyph, [x, y])) = means.rasters.glyphs.get(path, &matrix) {
                    let own = glyph.area.moved(x, y).intersection(&area);
                    for row in own.top..own.bottom {
                        let coverage = glyph.row(row - y, own.left - x, own.right - x);
                        paint(Row { y: row, x: own.left, coverage }, means);
                    }
                    return;
                }
                let polygons = path.transformed(&matrix).polygons(TOLERANCE);
                means.fill(&polygons, *rule, area, &mut paint);
            }
            Shape::Stroke { path, style, adjusted } => {
                if let Some(polygons) = self.line(path, style, *adjusted, &matrix) {
                    means.fill(&polygons, Rule::NonZero, area, &mut paint);
                }
            }
            Shape::Image(..) => {
                if let Colors::Image(image) = &colors {
                    cover(image, area, &mut |row| paint(row, means));
                }
            }
            Shape::Stencil(image) => {
                let mut work = means.work;
                let placed = PlacedImage::new(image, None, &matrix, area, means.rasters, &mut work);
                means.work = work;
                if let Some(image) = placed {
                    let mut coverage = Vec::new();
                    cover(&image, area, &mut |row| {
                        let opacity = |i: usize| image.opacity(row.x + i as i32, row.y);
                        coverage.clear();
                        coverage.extend(row.coverage.iter().enumerate().map(|(i, &c)| times(c, opacity(i))));
                        paint(Row { coverage: &coverage, ..row }, means);
                    });
                }
            }
            Shape::All => fill_pixels(area, &mut |row| paint(row, means)),
            Shape::Group(_) => {}
        }
    }

    /// The area of a line in pixels.
    fn line(
        &self,
        path: &crate::path::SharedPath,
        style: &Rc<Style>,
        adjusted: bool,
        matrix: &Matrix,
    ) -> Option<Vec<Vec<Point>>> {
        let scale = scale_of(matrix);
        if !scale.is_finite() || scale <= 1e-9 {
            return None;
        }
        // A width of 0 is a line of one pixel (8.4.3.2).
        let pixels = match style.width * scale / self.finer {
            0.0 => 1.0,
            w if adjusted && w < 0.5 => 1.0,
            w => w.max(THINNEST_LINE),
        };
        let mut style = Style { width: pixels * self.finer / scale, ..Style::clone(style) };
        let tolerance = TOLERANCE / scale;
        let lines = path.flattened(tolerance);
        let length = |points: &Vec<Point>| points.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1)).sum();
        let length: f64 = lines.iter().map(|line| -> f64 { length(&line.points) }).sum();
        if length / style.dashes.iter().sum::<f64>() * style.dashes.len() as f64 > MOST_DASHES {
            style.dashes.clear();
        }
        let mut polygons = stroke(&lines, &style, tolerance);
        for p in polygons.iter_mut().flatten() {
            *p = matrix.apply(p.0, p.1);
        }
        Some(polygons)
    }

    fn colors<'i, S: Surface>(
        &mut self,
        item: &'i Item,
        matrix: &Matrix,
        area: Pixels,
        to: &S,
        means: &mut Means<'_>,
    ) -> Option<Colors<'i>> {
        if let Shape::Image(image, converter) = &item.shape {
            let mut work = means.work;
            let placed = PlacedImage::new(image, Some(converter), matrix, area, means.rasters, &mut work);
            means.work = work;
            return placed.map(Colors::Image);
        }
        match &item.paint {
            Paint::Flat(ink) => Some(Colors::Flat(ink)),
            Paint::Shading(shade, matrix) => {
                let matrix = matrix.then(&self.view);
                let number = place_number(shade, &matrix);
                let known = self.meshes.get(&number);
                let mesh = match known.filter(|known| known.area.intersection(&area) == area) {
                    Some(mesh) => Some(Rc::clone(mesh)),
                    // Many items, such as glyphs, can have the same.
                    None => {
                        let area = if known.is_some() { self.region } else { area };
                        shade.mesh(&matrix, area, &mut means.work).map(Rc::new)
                    }
                };
                if let Some(mesh) = &mesh
                    && !self.meshes.get(&number).is_some_and(|known| Rc::ptr_eq(known, mesh))
                {
                    self.keep(mesh.bytes());
                    self.meshes.insert(number, Rc::clone(mesh));
                }
                PlacedShade::new(shade, &matrix, mesh).map(Colors::Shade)
            }
            Paint::Tiling(tiling) => self.tiling(tiling, area, to, means),
        }
    }

    /// Paints a group that is inside of another one (11.4).
    fn group(
        &mut self,
        group: &Group,
        places: &[Place],
        area: Pixels,
        around: &Layer,
        means: &mut Means<'_>,
    ) -> Option<Layer> {
        let mut layer = if group.converter.is_some() {
            around.other_group(area, group.blending.process, group.blending.spots(), group.knockout)
        } else {
            around.group(area, group.isolated, group.knockout)
        };
        means.spend(area.width() * area.height());
        // Its clipping paths are only needed inside of it.
        let region = std::mem::replace(&mut self.region, area);
        let masks = std::mem::take(&mut self.masks);
        let recent = std::mem::take(&mut self.recent);
        let kept = (std::mem::take(&mut self.meshes), std::mem::take(&mut self.tiles), std::mem::take(&mut self.softs));
        let repeated = std::mem::take(&mut self.repeated);
        let [own, outer] = self.kept;
        self.kept = [0, own + outer];
        let is_complete = self.paint(&group.items, places, &mut layer, means);
        (self.region, self.masks, self.recent) = (region, masks, recent);
        (self.meshes, self.tiles, self.softs) = kept;
        (self.repeated, self.kept) = (repeated, [own, outer]);
        is_complete.then_some(layer)
    }

    /// The values of a soft mask (11.5).
    fn soft(&mut self, mask: &Rc<SoftMask>, means: &mut Means<'_>) -> Rc<SoftRaster> {
        if let Some(raster) = self.softs.get(&Rc::as_ptr(mask)) {
            return Rc::clone(raster);
        }
        let picture = &mask.picture;
        let places = places(picture, &self.view, self.region);
        let area = around_all(&places);
        let luminosity = |color: &[f32]| match &mask.luminosity {
            Some(converter) => converter.light(color),
            None => Blending::luminosity(color),
        };
        let outside = mask.value(mask.backdrop.as_ref().map_or(0.0, |color| luminosity(color)));
        let mut layer = new_layer(area, &picture.blending);
        if let Some(backdrop) = &mask.backdrop {
            layer.fill(backdrop);
        }
        means.spend(area.width() * area.height());
        self.other(picture, self.view, area).paint(&picture.items, &places, &mut layer, means);
        let mut values = Vec::with_capacity(area.width() * area.height());
        let mut color = [0.0; MAX_CHANNELS];
        let color = &mut color[..layer.channels];
        let mut last = (Vec::new(), 0.0);
        for y in area.top..area.bottom {
            for x in area.left..area.right {
                if mask.backdrop.is_none() {
                    values.push(mask.value(layer.alpha(x, y)));
                    continue;
                }
                layer.at(x, y, color);
                if last.0 != *color {
                    last = (color.to_vec(), mask.value(luminosity(color)));
                }
                values.push(last.1);
            }
        }
        self.keep(values.len() * size_of::<f32>());
        let raster = Rc::new(SoftRaster { area, values, outside });
        self.softs.insert(Rc::as_ptr(mask), Rc::clone(&raster));
        raster
    }

    /// A painter for a picture inside of this one.
    fn other<'o>(&self, picture: &'o Picture, view: Matrix, region: Pixels) -> Painter<'o> {
        let kept = [0, self.kept[0] + self.kept[1]];
        Painter { finer: self.finer, kept, ..Painter::new(picture, view, region, self.all) }
    }

    // Tiling patterns (8.7.3)

    fn tiling<S: Surface>(
        &mut self,
        tiling: &Rc<Tiling>,
        area: Pixels,
        to: &S,
        means: &mut Means<'_>,
    ) -> Option<Colors<'static>> {
        let key = Rc::as_ptr(tiling);
        let matrix = tiling.matrix.then(&self.view);
        // The whole page decides, so that each part of it looks the same.
        let count =
            tiles_in(tiling, &matrix, self.all).map(|[left, bottom, right, top]| (right - left) * (top - bottom));
        let items = tiling.picture.items.len() as f64;
        let sizes = [matrix.a.hypot(matrix.b) * tiling.steps[0], matrix.c.hypot(matrix.d) * tiling.steps[1]];
        let is_few = count.is_some_and(|count| {
            let is_on_backdrop = tiling.picture.uses_backdrop && sizes.iter().all(|size| size.abs() >= LEAST_TILE);
            (count <= MOST_TILES && count * items <= MOST_ITEMS)
                || (is_on_backdrop && count * items <= MOST_ITEMS_ON_BACKDROP)
        });
        if !is_few {
            if let Some(tile) = self.repeated.get(&key) {
                return Some(Colors::Repeated(Rc::clone(tile)));
            }
            let tile = Rc::new(self.repeat(tiling, &matrix, means)?);
            self.keep(tile.layer.bytes());
            self.repeated.insert(key, Rc::clone(&tile));
            return Some(Colors::Repeated(tile));
        }
        if tiling.picture.uses_backdrop
            && let Some(around) = to.layer()
        {
            // The tiles see what is behind them (11.6.7).
            let mut layer = around.group(area, false, false);
            self.paint_tiles(tiling, &matrix, None, &mut layer, means);
            return Some(Colors::Tiles(Rc::new(layer)));
        }
        let known = self.tiles.get(&key).filter(|known| known.area.intersection(&area) == area);
        if let Some(known) = known {
            return Some(Colors::Tiles(Rc::clone(known)));
        }
        // Many items, such as glyphs, can have the same pattern.
        let area = if self.tiles.contains_key(&key) { self.region } else { area };
        let mut layer = new_layer(area, &tiling.picture.blending);
        self.paint_tiles(tiling, &matrix, None, &mut layer, means);
        self.keep(layer.bytes());
        let layer = Rc::new(layer);
        self.tiles.insert(key, Rc::clone(&layer));
        Some(Colors::Tiles(layer))
    }

    /// Paints all tiles that touch a layer, or `most` of them on each side of
    /// the first one.
    fn paint_tiles(&self, tiling: &Tiling, matrix: &Matrix, most: Option<f64>, to: &mut Layer, means: &mut Means<'_>) {
        let Some(tiles) = tiles_in(tiling, matrix, to.area) else { return };
        let [left, bottom, right, top] = tiles.map(|v| most.map_or(v, |most| v.clamp(-most, most)));
        let picture = &tiling.picture;
        let [across, up] = tiling.steps;
        let is_separate = tiling.bbox.width() <= across * 1.0001 && tiling.bbox.height() <= up * 1.0001;
        for row in bottom as i64..top as i64 {
            for column in left as i64..right as i64 {
                let view = Matrix::translate(column as f64 * across, row as f64 * up).then(matrix);
                let places = places(picture, &view, to.area);
                let area = around_all(&places);
                if area.is_empty() {
                    continue;
                }
                let mut painter = self.other(picture, view, area);
                if is_separate && !picture.uses_backdrop {
                    means.spend(area.width() * area.height());
                    let mut tile = new_layer(area, &picture.blending);
                    painter.paint(&picture.items, &places, &mut tile, means);
                    to.add(&tile);
                } else {
                    painter.paint(&picture.items, &places, to, means);
                }
            }
        }
    }

    /// One tile with more pixels than necessary, together with the parts of
    /// its neighbours.
    fn repeat(&self, tiling: &Tiling, matrix: &Matrix, means: &mut Means<'_>) -> Option<Repeated> {
        let inverse = matrix.inverse()?;
        let [across, up] = tiling.steps;
        let wanted = [matrix.a.hypot(matrix.b) * across, matrix.c.hypot(matrix.d) * up];
        let size = wanted.map(|length| (length * FINER).ceil().clamp(FINER, LARGEST_TILE));
        let area = Pixels { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 };
        let view = Matrix::scale(size[0] / across, size[1] / up);
        let mut layer = new_layer(area, &tiling.picture.blending);
        let finer = self.finer * (size[0] * size[1] / (wanted[0] * wanted[1]).max(1e-9)).sqrt();
        let painter = Painter { finer, ..self.other(&tiling.picture, view, area) };
        painter.paint_tiles(tiling, &view, Some(MOST_NEIGHBOURS), &mut layer, means);
        Some(Repeated { layer, inverse, steps: tiling.steps, is_small: wanted.iter().all(|w| *w < 1.0) })
    }
}

/// The numbers of the tiles that touch an area: the first column and row,
/// and those behind the last ones.
fn tiles_in(tiling: &Tiling, matrix: &Matrix, area: Pixels) -> Option<[f64; 4]> {
    let inverse = matrix.inverse()?;
    let [left, top, right, bottom] = [area.left, area.top, area.right, area.bottom].map(f64::from);
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)].map(|(x, y)| inverse.apply(x, y));
    let [left, bottom, right, top] = extent(&corners).filter(|e| e.iter().all(|v| v.is_finite()))?;
    let ([across, up], b) = (tiling.steps, &tiling.bbox);
    let out = [
        ((left - b.urx) / across).floor(),
        ((bottom - b.ury) / up).floor(),
        ((right - b.llx) / across).floor() + 1.0,
        ((top - b.lly) / up).floor() + 1.0,
    ];
    out.iter().all(|v| v.abs() < 1e15).then_some(out)
}

/// A pattern with very many tiles.
struct Repeated {
    /// One tile, beginning at the origin of pattern space.
    layer: Layer,
    /// From pixels to pattern space.
    inverse: Matrix,
    steps: [f64; 2],
    /// Whether each pixel has more than one tile.
    is_small: bool,
}

impl Source for Repeated {
    fn at(&self, x: i32, y: i32, color: &mut [f32]) -> Cover {
        const POINTS: i32 = 4;
        let [width, height] = [self.layer.area.right, self.layer.area.bottom];
        let mut sum = [0.0; MAX_CHANNELS + 1];
        let n = color.len();
        let mut add = |x: i32, y: i32| {
            let [_, alpha] = self.layer.at(x, y, color);
            sum.iter_mut().zip(&*color).for_each(|(sum, c)| *sum += c * alpha);
            sum[n] += alpha;
        };
        let mut count = POINTS * POINTS;
        if self.is_small {
            count = width * height;
            (0..count).for_each(|i| add(i % width, i / width));
        } else {
            for i in 0..count {
                let offset = |i: i32| (f64::from(i) + 0.5) / f64::from(POINTS);
                let (u, v) = self.inverse.apply(f64::from(x) + offset(i % POINTS), f64::from(y) + offset(i / POINTS));
                let part = |v: f64, step: f64, size: i32| {
                    ((v / step).rem_euclid(1.0) * f64::from(size)).min(f64::from(size - 1)) as i32
                };
                add(part(u, self.steps[0], width), part(v, self.steps[1], height));
            }
        }
        let alpha = sum[n];
        if alpha > 0.0 {
            color.iter_mut().zip(sum).for_each(|(c, sum)| *c = sum / alpha);
        }
        [alpha / count as f32; 2]
    }
}

/// The rows of an image.
fn cover(image: &PlacedImage, area: Pixels, paint: &mut dyn FnMut(Row<'_>)) {
    match &image.corners {
        None => fill_pixels(image.area.intersection(&area), paint),
        Some(corners) => fill(std::slice::from_ref(corners), Rule::NonZero, area, paint),
    }
}

/// The part of a clipping path that is in another area.
fn narrowed(outer: &Mask, area: &Area, view: &Matrix, means: &mut Means<'_>) -> Mask {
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
    means.spend(size);
    let mut coverage = vec![if is_rectangle { 255 } else { 0u8 }; size];
    for (polygons, rule) in parts.iter().filter(|_| !is_rectangle) {
        means.fill(polygons, *rule, area, &mut |row, _| {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::Layout;
    use crate::path::{Path, PathExt as _, SharedPath, Step};
    use crate::picture::Clip;

    const ONE: Matrix = Matrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rc<SharedPath> {
        let mut path = Path::default();
        path.add_rect(x, y, w, h);
        path.shared()
    }

    fn item(x: f64, y: f64, w: f64, h: f64, color: [u8; 3]) -> Item {
        let shape = Shape::Fill { path: rect(x, y, w, h), rule: Rule::NonZero };
        let paint = Paint::Flat(color.map(|v| f32::from(v) / 255.0).into());
        Item { shape, matrix: ONE, paint, opacity: 1.0, clip: None, effect: None }
    }

    fn canvas(picture: &Picture, background: [u8; 4], work: u64) -> (bool, Vec<u8>) {
        let all = Pixels { left: 0, top: 0, right: 4, bottom: 2 };
        let mut canvas = Canvas::new(all);
        canvas.clear(all, background);
        let places = Layout::new(picture, &ONE, all).places;
        let mut work = work;
        let is_complete = canvas.paint(picture, &places, &ONE, all, &mut Rasters::default(), &mut work, None);
        let mut out = vec![0; 32];
        canvas.copy(all, &mut out);
        (is_complete, out)
    }

    fn painted(item: Item, clips: Vec<Clip>, background: [u8; 4]) -> Vec<[u8; 4]> {
        let (is_complete, out) =
            canvas(&Picture { items: vec![item], clips, ..Picture::new(Blending::srgb()) }, background, u64::MAX);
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
    fn what_is_kept_is_limited() {
        let picture = Picture::new(Blending::srgb());
        let all = Pixels { left: 0, top: 0, right: 4, bottom: 2 };
        let mut painter = Painter::new(&picture, ONE, all, all);
        let mesh = || Rc::new(SoftRaster { area: all, values: Vec::new(), outside: 0.0 });
        for i in 0..5usize {
            painter.keep(MOST_KEPT / 4);
            painter.softs.insert(std::ptr::without_provenance(i), mesh());
        }
        assert_eq!(painter.softs.len(), 1);
        // Pictures inside of this one count it as well.
        let mut inner = painter.other(&picture, ONE, all);
        inner.softs.insert(std::ptr::null(), mesh());
        inner.keep(MOST_KEPT);
        assert!(inner.softs.is_empty());
    }

    #[test]
    fn the_work_is_limited() {
        let items = vec![item(0.0, 0.0, 4.0, 2.0, [0; 3]); 10];
        let picture = Picture { items, ..Picture::new(Blending::srgb()) };
        assert!(!canvas(&picture, [0; 4], 20).0);
        // The edges count as well.
        assert!(canvas(&picture, [0; 4], 1000).0);
    }
}
