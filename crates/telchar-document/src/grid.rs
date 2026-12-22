//! Pictures that are calculated: areas as pixels, and what makes them soft,
//! for shadows and for filters of SVG images (ADR 0056).

use crate::appearance::DeviceColor;
use crate::builder::DocumentBuilder;
use crate::coverage::path::Point;
use crate::coverage::raster::{Pixels, Rule, fill};
use crate::geometry::{Matrix, Rect};
use crate::image::{ImageOptions, ImageSource};
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{ObjectId, Result};

/// The most pixels of a picture; with more, they are larger.
pub(crate) const MAX_PIXELS: f64 = 4_000_000.0;

/// Colours multiplied by their opacity, and the opacity, from 0 to 1.
pub(crate) type Pixel = [f32; 4];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Grid {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) pixels: Vec<Pixel>,
    /// The standard deviation of what made it soft, in pixels. Nothing in it
    /// is finer.
    pub(crate) softness: f64,
}

/// Where a grid is: the corner of its first pixel, and pixels per unit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub(crate) left: f64,
    pub(crate) top: f64,
    pub(crate) scale: f64,
    pub(crate) width: usize,
    pub(crate) height: usize,
}

impl Frame {
    /// Pixels for an area, with at most `scale` for each unit. The second
    /// coordinate is that of rows.
    pub(crate) fn new(area: Rect, scale: f64) -> Self {
        Self::limited(area, scale, MAX_PIXELS)
    }

    pub(crate) fn limited(area: Rect, scale: f64, pixels: f64) -> Self {
        let (width, height) = (area.width().max(1e-9), area.height().max(1e-9));
        let most = (pixels / (width * height)).sqrt().min(20_000.0 / width.max(height));
        let scale = if scale.is_finite() && scale > 0.0 { scale.min(most) } else { most };
        let count = |size: f64| ((size * scale - 1e-6).ceil().max(1.0)) as usize;
        Self { left: area.llx, top: area.lly, scale, width: count(width), height: count(height) }
    }

    /// From units to pixels.
    pub(crate) fn matrix(&self) -> Matrix {
        let Self { left, top, scale, .. } = *self;
        Matrix { a: scale, b: 0.0, c: 0.0, d: scale, e: -left * scale, f: -top * scale }
    }

    fn pixels(&self) -> Pixels {
        Pixels { left: 0, top: 0, right: self.width as i32, bottom: self.height as i32 }
    }

    /// Draws a picture whose unit square, with its first row at 1, is placed
    /// by a matrix to pixels. `paint` gets the indices of pixels.
    pub(crate) fn draw(&self, picture: &Grid, matrix: &Matrix, paint: &mut dyn FnMut(usize, Pixel)) {
        let Some(inverse) = matrix.inverse() else { return };
        // Where a pixel covers several of the picture, it has their average.
        let per_pixel = |count: usize, size: f64| (count as f64 / size.max(1e-9)).round().clamp(1.0, 1e6) as usize;
        let step = per_pixel(picture.width, matrix.a.hypot(matrix.b))
            .min(per_pixel(picture.height, matrix.c.hypot(matrix.d)))
            .min(picture.width.min(picture.height));
        let smaller;
        let (columns, rows) = (picture.width as f64, picture.height as f64);
        let picture = if step > 1 {
            smaller = picture.averaged([0, 0, picture.width, picture.height], step, false);
            &smaller
        } else {
            picture
        };
        let step = step.max(1) as f64;
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| matrix.apply(x, y)).to_vec();
        self.fill(&[corners], Rule::NonZero, &mut |at, part| {
            let (x, y) = ((at % self.width) as f64 + 0.5, (at / self.width) as f64 + 0.5);
            let (u, v) = inverse.apply(x, y);
            let color = picture.between(u * columns / step - 0.5, (1.0 - v) * rows / step - 0.5);
            paint(at, color.map(|value| value * part));
        });
    }

    pub(crate) fn empty(&self) -> Grid {
        Grid { width: self.width, height: self.height, pixels: vec![[0.0; 4]; self.width * self.height], softness: 0.0 }
    }

    /// Covers of polygons in pixels, from 0 to 1, with the index of each
    /// pixel.
    pub(crate) fn fill(&self, polygons: &[Vec<Point>], rule: Rule, paint: &mut dyn FnMut(usize, f32)) {
        fill(polygons, rule, self.pixels(), &mut |row| {
            let start = row.y as usize * self.width + row.x as usize;
            row.coverage.iter().enumerate().for_each(|(i, part)| paint(start + i, f32::from(*part) / 255.0));
        });
    }
}

impl Grid {
    /// Makes the picture soft (a Gaussian blur), with standard deviations in
    /// pixels. Outside, everything is transparent.
    pub(crate) fn blur(&mut self, x: f64, y: f64) {
        if x > 0.0 {
            let width = self.width;
            let mut pass = Pass::new(x, width);
            self.pixels.chunks_exact_mut(width).for_each(|row| pass.apply(row));
        }
        if y > 0.0 {
            let mut pass = Pass::new(y, self.height);
            let mut column = vec![[0.0; 4]; self.height];
            for at in 0..self.width {
                for (to, row) in column.iter_mut().zip(self.pixels.chunks_exact(self.width)) {
                    *to = row[at];
                }
                pass.apply(&mut column);
                for (from, row) in column.iter().zip(self.pixels.chunks_exact_mut(self.width)) {
                    row[at] = *from;
                }
            }
        }
        // Both directions have to be soft.
        self.softness = self.softness.hypot(x.min(y).max(0.0));
    }

    /// Moves the picture by pixels, which need not be whole.
    pub(crate) fn offset(&self, x: f64, y: f64) -> Self {
        let mut out = self.clone();
        let (left, top) = (x.floor(), y.floor());
        let (u, v) = ((x - left) as f32, (y - top) as f32);
        let get = |column: i64, row: i64| {
            let inside = (0..self.width as i64).contains(&column) && (0..self.height as i64).contains(&row);
            if inside { self.pixels[row as usize * self.width + column as usize] } else { [0.0; 4] }
        };
        let far = |v: f64| v.clamp(-1e6, 1e6) as i64;
        let (left, top) = (far(left), far(top));
        for (i, pixel) in out.pixels.iter_mut().enumerate() {
            let (column, row) = ((i % self.width) as i64 - left, (i / self.width) as i64 - top);
            let (a, b) = (get(column, row), get(column - 1, row));
            let (c, d) = (get(column, row - 1), get(column - 1, row - 1));
            for (channel, value) in pixel.iter_mut().enumerate() {
                let above = c[channel] * (1.0 - u) + d[channel] * u;
                let here = a[channel] * (1.0 - u) + b[channel] * u;
                *value = here * (1.0 - v) + above * v;
            }
        }
        out
    }

    /// The greatest or the least value around each pixel. Outside, there is
    /// nothing.
    pub(crate) fn spread(&self, x: usize, y: usize, is_dilate: bool) -> Self {
        let mut out = self.clone();
        let pick = |a: f32, b: f32| if is_dilate { a.max(b) } else { a.min(b) };
        for (reach, step, count) in [(x, 1, self.width), (y, self.width, self.height)] {
            let before = out.pixels.clone();
            for (i, pixel) in out.pixels.iter_mut().enumerate() {
                let place = i / step % count;
                if !is_dilate && (place < reach || place + reach >= count) {
                    *pixel = [0.0; 4];
                    continue;
                }
                let first = i - place.min(reach) * step;
                let last = i + (count - 1 - place).min(reach) * step;
                for other in (first..=last).step_by(step) {
                    *pixel = std::array::from_fn(|c| pick(pixel[c], before[other][c]));
                }
            }
        }
        out
    }

    fn upside_down(&self) -> Self {
        let pixels = self.pixels.chunks_exact(self.width).rev().flatten().copied().collect();
        Self { pixels, ..*self }
    }

    /// The colour of everything, if there is only one.
    fn single(&self) -> Option<[u8; 3]> {
        let mut found = None;
        for pixel in &self.pixels {
            // The colour of what is hardly visible is not known well.
            if pixel[3] > 0.02 {
                let rgb = color_of(*pixel);
                match found {
                    None => found = Some(rgb),
                    Some(known) if known == rgb => {}
                    Some(_) => return None,
                }
            }
        }
        Some(found.unwrap_or_default())
    }

    /// Larger pixels where nothing is lost with them, and no empty edges.
    /// Returns the grid and its place.
    fn reduced(&self, frame: Frame) -> Option<(Self, Frame)> {
        let seen = |pixel: &Pixel| pixel[3] >= 0.5 / 255.0;
        let rows = |row: &&[Pixel]| row.iter().any(seen);
        let top = self.pixels.chunks_exact(self.width).position(|row| rows(&row))?;
        let bottom = self.pixels.chunks_exact(self.width).rposition(|row| rows(&row))? + 1;
        let columns = |at: &usize| self.pixels.iter().skip(*at).step_by(self.width).any(seen);
        let left = (0..self.width).find(columns)?;
        let right = (0..self.width).rev().find(columns)? + 1;
        // A flood is as soft as can be, but it has edges.
        let is_flood = self.softness > self.width.max(self.height) as f64;
        let step = if is_flood { 1 } else { ((self.softness / 5.0).floor() as usize).max(1) };
        // An edge of one pixel, so that programs that smooth pictures do not
        // repeat the last one.
        let (left, top) = (left.saturating_sub(step), top.saturating_sub(step));
        let (right, bottom) = ((right + step).min(self.width), (bottom + step).min(self.height));
        let (width, height) = ((right - left).div_ceil(step), (bottom - top).div_ceil(step));
        let grid = self.averaged([left, top, right, bottom], step, true);
        let place = Frame {
            left: frame.left + left as f64 / frame.scale,
            top: frame.top + top as f64 / frame.scale,
            scale: frame.scale / step as f64,
            width,
            height,
        };
        Some((grid, place))
    }

    /// Squares of pixels of a part as one. At the right and at the bottom,
    /// they can have fewer pixels; what is missing is transparent if
    /// `is_wide`, and does not count otherwise.
    fn averaged(&self, [left, top, right, bottom]: [usize; 4], step: usize, is_wide: bool) -> Self {
        let (width, height) = ((right - left).div_ceil(step), (bottom - top).div_ceil(step));
        let mut pixels = Vec::with_capacity(width * height);
        for row in 0..height {
            for column in 0..width {
                let mut sum = [0.0; 4];
                let mut count = 0;
                for y in (top + row * step)..(top + (row + 1) * step).min(self.height) {
                    for x in (left + column * step)..(left + (column + 1) * step).min(self.width) {
                        count += 1;
                        let pixel = self.pixels[y * self.width + x];
                        sum.iter_mut().zip(pixel).for_each(|(sum, value)| *sum += value);
                    }
                }
                let count = if is_wide { step * step } else { count };
                pixels.push(sum.map(|value| value / count as f32));
            }
        }
        Self { width, height, pixels, softness: 0.0 }
    }

    /// The colour between the middles of pixels. The last ones go on at the
    /// edges.
    pub(crate) fn between(&self, x: f64, y: f64) -> Pixel {
        let (x, y) = (x.clamp(0.0, (self.width - 1) as f64), y.clamp(0.0, (self.height - 1) as f64));
        let (column, row) = (x as usize, y as usize);
        let (u, v) = ((x - column as f64) as f32, (y - row as f64) as f32);
        let (right, below) = ((column + 1).min(self.width - 1), (row + 1).min(self.height - 1));
        let at = |column: usize, row: usize| self.pixels[row * self.width + column];
        let (a, b, c, d) = (at(column, row), at(right, row), at(column, below), at(right, below));
        std::array::from_fn(|i| (a[i] * (1.0 - u) + b[i] * u) * (1.0 - v) + (c[i] * (1.0 - u) + d[i] * u) * v)
    }

    /// Adds the picture to a document, and returns it with its rectangle in
    /// the units of the frame. `None` if nothing is visible. With `color`,
    /// only the opacity of the picture counts. The first row is the highest
    /// one if `is_down`.
    pub(crate) fn write(
        &self,
        frame: Frame,
        color: Option<DeviceColor>,
        is_down: bool,
        doc: &mut DocumentBuilder,
    ) -> Result<Option<(ObjectId, Rect)>> {
        let byte = |v: f64| to_byte(v.clamp(0.0, 1.0) as f32);
        let color = match color {
            None => self.single().map(|rgb| (ColorSpace::Rgb, rgb.to_vec())),
            Some(DeviceColor::Gray(v)) => Some((ColorSpace::Gray, vec![byte(v)])),
            Some(DeviceColor::Rgb(r, g, b)) => Some((ColorSpace::Rgb, vec![byte(r), byte(g), byte(b)])),
            Some(DeviceColor::Cmyk(c, m, y, k)) => Some((ColorSpace::Cmyk, vec![byte(c), byte(m), byte(y), byte(k)])),
        };
        let Some((mut grid, place)) = self.reduced(frame) else { return Ok(None) };
        if !is_down {
            grid = grid.upside_down();
        }
        let (width, height) = (grid.width as u32, grid.height as u32);
        let image = match color {
            // One colour needs no data.
            Some((ColorSpace::Rgb, rgb)) => {
                let data = vec![0; grid.width.div_ceil(8) * grid.height];
                Image::new(width, height, ColorSpace::Indexed { palette: rgb }, 1, data)?
            }
            Some((space, values)) => Image::new(width, height, space, 8, values.repeat(grid.pixels.len()))?,
            None => {
                let data = grid.pixels.iter().flat_map(|pixel| color_of(*pixel)).collect();
                Image::new(width, height, ColorSpace::Rgb, 8, data)?
            }
        };
        let alpha = grid.pixels.iter().map(|pixel| to_byte(pixel[3])).collect();
        let options = ImageOptions { interpolate: true, ..ImageOptions::default() };
        let id = doc.add_image_with(&ImageSource::Raw(image.with_alpha8(alpha)?), &options)?;
        let size = |count: usize| count as f64 / place.scale;
        let (llx, lly) = (place.left, place.top);
        Ok(Some((id, Rect { llx, lly, urx: llx + size(place.width), ury: lly + size(place.height) })))
    }
}

pub(crate) fn to_byte(value: f32) -> u8 {
    (value * 255.0 + 0.5) as u8
}

/// The colour without the opacity.
pub(crate) fn color_of([r, g, b, a]: Pixel) -> [u8; 3] {
    if a <= 0.0 { [0; 3] } else { [r, g, b].map(|value| to_byte(value / a)) }
}

pub(crate) fn over(below: Pixel, above: Pixel) -> Pixel {
    let rest = 1.0 - above[3];
    std::array::from_fn(|i| above[i] + below[i] * rest)
}

/// Makes rows soft. From a certain size on, three averages one after the other
/// are as good as the Gaussian function.
struct Pass {
    /// Weights from the middle outwards, or none.
    weights: Vec<f32>,
    /// For each average: how many pixels before and after.
    averages: [(usize, usize); 3],
    copy: Vec<Pixel>,
}

impl Pass {
    fn new(deviation: f64, length: usize) -> Self {
        let mut out = Self { weights: Vec::new(), averages: [(0, 0); 3], copy: vec![[0.0; 4]; length] };
        if deviation < 0.01 {
            // Nothing that can be seen, and its square can be 0.
            out.weights = vec![1.0];
        } else if deviation < 4.0 {
            let count = (deviation * 3.5).ceil() as usize + 1;
            let weight = |i: usize| (-((i * i) as f64) / (2.0 * deviation * deviation)).exp();
            let sum: f64 = (0..count).map(|i| if i == 0 { 1.0 } else { 2.0 * weight(i) }).sum();
            out.weights = (0..count).map(|i| (weight(i) / sum) as f32).collect();
        } else {
            let size = (deviation.min(1e6) * 3.0 * (2.0 * std::f64::consts::PI).sqrt() / 4.0 + 0.5).floor() as usize;
            let half = size / 2;
            out.averages =
                if size % 2 == 1 { [(half, half); 3] } else { [(half, half - 1), (half - 1, half), (half, half)] };
        }
        out
    }

    fn apply(&mut self, row: &mut [Pixel]) {
        if !self.weights.is_empty() {
            self.copy.copy_from_slice(row);
            for (i, pixel) in row.iter_mut().enumerate() {
                let mut sum = self.copy[i].map(|value| value * self.weights[0]);
                for (distance, weight) in self.weights.iter().enumerate().skip(1) {
                    let before = i.checked_sub(distance).and_then(|at| self.copy.get(at));
                    for other in before.into_iter().chain(self.copy.get(i + distance)) {
                        sum.iter_mut().zip(other).for_each(|(sum, value)| *sum += value * weight);
                    }
                }
                *pixel = sum;
            }
            return;
        }
        for (before, after) in self.averages {
            self.copy.copy_from_slice(row);
            let factor = 1.0 / (before + after + 1) as f64;
            let mut sum = [0.0f64; 4];
            let change = |sum: &mut [f64; 4], pixel: Option<&Pixel>, sign: f64| {
                if let Some(pixel) = pixel {
                    sum.iter_mut().zip(pixel).for_each(|(sum, value)| *sum += sign * f64::from(*value));
                }
            };
            for at in 0..after.min(self.copy.len()) {
                change(&mut sum, self.copy.get(at), 1.0);
            }
            for (i, pixel) in row.iter_mut().enumerate() {
                change(&mut sum, self.copy.get(i + after), 1.0);
                *pixel = sum.map(|value| (value * factor).max(0.0) as f32);
                change(&mut sum, i.checked_sub(before).and_then(|at| self.copy.get(at)), -1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(size: usize) -> Grid {
        let frame = Frame::new(Rect::from_size(size as f64, size as f64), 1.0);
        let mut grid = frame.empty();
        grid.pixels[size / 2 * size + size / 2] = [1.0; 4];
        grid
    }

    #[test]
    fn blurs_are_gaussian() {
        for deviation in [0.6, 1.9, 3.9, 4.0, 8.0] {
            let mut grid = point(101);
            grid.blur(deviation, deviation);
            let (mut sum, mut spread) = (0.0, 0.0);
            for (i, pixel) in grid.pixels.iter().enumerate() {
                let x = (i % 101) as f64 - 50.0;
                sum += f64::from(pixel[3]);
                spread += f64::from(pixel[3]) * x * x;
            }
            assert!((sum - 1.0).abs() < 1e-3, "{deviation}: {sum}");
            // Three boxes, as SVG defines them, are up to 7 % narrower.
            assert!((spread.sqrt() - deviation).abs() < deviation * 0.07, "{deviation}: {}", spread.sqrt());
            // The same on both sides.
            let row = &grid.pixels[50 * 101..51 * 101];
            assert!((0..50).all(|i| (row[i][3] - row[100 - i][3]).abs() < 1e-6));
        }
        // Larger than the picture.
        let mut grid = point(5);
        grid.blur(50.0, 0.0);
        assert!(grid.pixels.iter().all(|pixel| pixel[3] < 0.1));
    }

    #[test]
    fn moves() {
        let grid = point(5);
        assert_eq!(grid.offset(1.0, -1.0).pixels[8], [1.0; 4]);
        assert_eq!(grid.offset(0.5, 0.0).pixels[12], [0.5; 4]);
        assert!(grid.offset(1e300, 0.0).pixels.iter().all(|pixel| pixel[3] == 0.0));
    }

    #[test]
    fn sizes_of_frames() {
        let frame = Frame::new(Rect::new(1.0, 2.0, 3.0, 5.0), 10.0);
        assert_eq!((frame.width, frame.height, frame.matrix().apply(2.0, 3.0)), (20, 30, (10.0, 10.0)));
        let huge = Frame::new(Rect::from_size(1e6, 1e6), 10.0);
        assert!(huge.width * huge.height <= MAX_PIXELS as usize + 5000);
        let thin = Frame::new(Rect::from_size(1e6, 1.0), 10.0);
        assert!(thin.width <= 20_001 && thin.height == 1);
    }

    #[test]
    fn written_pictures_are_small() {
        let frame = Frame::new(Rect::from_size(101.0, 101.0), 1.0);
        let mut doc = DocumentBuilder::new();
        let (_, area) = point(101).write(frame, None, true, &mut doc).unwrap().unwrap();
        assert_eq!(area, Rect::new(49.0, 49.0, 52.0, 52.0));
        let mut soft = point(101);
        soft.pixels.iter_mut().for_each(|pixel| *pixel = pixel.map(|v| v * 1000.0));
        soft.blur(10.0, 10.0);
        let (reduced, place) = soft.reduced(frame).unwrap();
        assert_eq!((place.scale, reduced.width < 52), (0.5, true));
        assert!(frame.empty().write(frame, None, true, &mut doc).unwrap().is_none());
    }

    #[test]
    fn tiny_blurs_change_nothing() {
        for deviation in [1e-200, 1e-170, 1e-5] {
            let mut grid = point(9);
            grid.blur(deviation, deviation);
            assert_eq!(grid.pixels, point(9).pixels, "{deviation}");
        }
    }

    #[test]
    fn enormous_blurs_end() {
        // The time is that of the picture, not of the blur.
        let mut grid = point(1000);
        grid.blur(1e12, 1e12);
        assert!(grid.pixels.iter().all(|pixel| pixel[3] < 1e-6));
    }

    #[test]
    fn small_pictures_keep_their_edges() {
        // Two pixels become one, but the last row and column have only one.
        let picture = Grid { width: 101, height: 101, pixels: vec![[1.0; 4]; 101 * 101], softness: 0.0 };
        let frame = Frame::new(Rect::from_size(50.0, 50.0), 1.0);
        frame.draw(&picture, &Matrix::scale(50.0, 50.0), &mut |at, pixel| {
            assert!(pixel[3] > 0.99, "{at}: {pixel:?}");
        });
    }
}
