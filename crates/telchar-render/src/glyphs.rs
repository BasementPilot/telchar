//! How much of each pixel a glyph covers, kept for the next time that the
//! same glyph is painted in the same size. Text repeats its glyphs very
//! often, and scan conversion is most of the work of painting them.
//!
//! A glyph can begin anywhere in a pixel. Here it begins at one of a few
//! places in each, so that few pictures of it are enough. Which one depends
//! only on where the glyph is on the page, so that parts of a page look the
//! same as the whole.

use crate::path::{SharedPath, extent};
use std::collections::HashMap;
use std::rc::Rc;
use telchar_document::Matrix;
use telchar_document::coverage::raster::{Pixels, Rule, fill};

/// The places in a pixel, across and down. No glyph moves by more than a
/// sixteenth of a pixel, which is also the height of the rows in which areas
/// are measured.
const PLACES: i32 = 8;
/// Larger glyphs, in pixels across or down, are painted directly: they are
/// rare, and each would need much memory.
const LARGEST: f64 = 64.0;
/// Positions further away are outside of every picture.
const FAR: f64 = 1e6;
/// The most bytes in each of the two halves of the memory.
const MAX_BYTES: usize = 1 << 22;

/// The outline, how it is enlarged and turned, and the place in the pixel.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    outline: u64,
    matrix: [u64; 4],
    place: [i32; 2],
}

/// The coverage of a glyph whose origin is in the pixel (0, 0).
pub(crate) struct GlyphRaster {
    pub(crate) area: Pixels,
    coverage: Vec<u8>,
}

impl GlyphRaster {
    /// The coverage of the pixels from `left` to before `right` in a row.
    /// They have to be in the area.
    pub(crate) fn row(&self, y: i32, left: i32, right: i32) -> &[u8] {
        let start = (y - self.area.top) as usize * self.area.width();
        &self.coverage[start + (left - self.area.left) as usize..start + (right - self.area.left) as usize]
    }
}

/// The glyphs that were painted. If there are too many, those are forgotten
/// that were not used for the longest time.
#[derive(Default)]
pub(crate) struct Glyphs {
    recent: HashMap<Key, Rc<GlyphRaster>>,
    older: HashMap<Key, Rc<GlyphRaster>>,
    /// How much memory the recent ones need.
    bytes: usize,
}

impl Glyphs {
    /// The glyph, and the pixel where its origin is. `None` if it has to be
    /// painted directly.
    pub(crate) fn get(&mut self, path: &SharedPath, matrix: &Matrix) -> Option<(Rc<GlyphRaster>, [i32; 2])> {
        if !path.is_glyph || !(matrix.e.abs() < FAR && matrix.f.abs() < FAR) {
            return None;
        }
        let [left, bottom, right, top] = path.extent?;
        let corners = [(left, bottom), (right, bottom), (right, top), (left, top)];
        let [left, top, right, bottom] = extent(&corners.map(|(x, y)| matrix.apply(x, y)))?;
        // NaN is not smaller either.
        if !(right - left < LARGEST && bottom - top < LARGEST) {
            return None;
        }
        let nearest = [matrix.e, matrix.f].map(|v| (v * f64::from(PLACES)).round() as i32);
        let place = nearest.map(|v| v.rem_euclid(PLACES));
        let pixel = nearest.map(|v| v.div_euclid(PLACES));
        let key = Key { outline: path.hash, matrix: [matrix.a, matrix.b, matrix.c, matrix.d].map(f64::to_bits), place };
        if let Some(known) = self.recent.get(&key) {
            return Some((Rc::clone(known), pixel));
        }
        let raster = self.older.remove(&key).unwrap_or_else(|| {
            let [e, f] = place.map(|v| f64::from(v) / f64::from(PLACES));
            Rc::new(raster(path, &Matrix { e, f, ..*matrix }))
        });
        let bytes = raster.coverage.len() + size_of::<(Key, GlyphRaster)>();
        if self.bytes + bytes > MAX_BYTES {
            self.older = std::mem::take(&mut self.recent);
            self.bytes = 0;
        }
        self.bytes += bytes;
        self.recent.insert(key, Rc::clone(&raster));
        Some((raster, pixel))
    }
}

fn raster(path: &SharedPath, matrix: &Matrix) -> GlyphRaster {
    let polygons = path.transformed(matrix).polygons(crate::canvas::TOLERANCE);
    let area = extent(polygons.iter().flatten()).map_or(Pixels::NONE, Pixels::around);
    let width = area.width();
    let mut coverage = vec![0; width * area.height()];
    fill(&polygons, Rule::NonZero, area, &mut |row| {
        let at = (row.y - area.top) as usize * width + (row.x - area.left) as usize;
        coverage[at..at + row.coverage.len()].copy_from_slice(row.coverage);
    });
    GlyphRaster { area, coverage }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::PathExt as _;
    use telchar_fonts::{Outline, Segment};

    /// A triangle with a curve, 10 units wide and high.
    fn glyph() -> Rc<SharedPath> {
        let segments = vec![
            Segment::Move([0.0, 0.0]),
            Segment::Line([10.0, 0.0]),
            Segment::Curve([9.0, 5.0, 5.0, 9.0, 0.0, 10.0]),
        ];
        crate::path::Path::glyph(&Outline { segments })
    }

    fn at(scale: f64, e: f64, f: f64) -> Matrix {
        Matrix { a: scale, b: 0.0, c: 0.0, d: -scale, e, f }
    }

    #[test]
    fn the_same_place_in_other_pixels_is_the_same_raster() {
        let (mut glyphs, path) = (Glyphs::default(), glyph());
        let (first, pixel) = glyphs.get(&path, &at(1.0, 20.25, 30.5)).unwrap();
        assert_eq!(pixel, [20, 30]);
        for (e, f, pixel) in [(3.25, 4.5, [3, 4]), (-0.75, -7.5, [-1, -8]), (5.28, 0.46, [5, 0])] {
            let (other, found) = glyphs.get(&path, &at(1.0, e, f)).unwrap();
            assert_eq!(found, pixel);
            assert!(Rc::ptr_eq(&first, &other));
        }
        // Almost the next pixel is the next one.
        let (whole, _) = glyphs.get(&path, &at(1.0, 2.0, 2.0)).unwrap();
        let (next, pixel) = glyphs.get(&path, &at(1.0, 1.97, 2.03)).unwrap();
        assert!(Rc::ptr_eq(&whole, &next) && pixel == [2, 2]);
        // Another place, size or direction is another raster.
        for matrix in [at(1.0, 20.5, 30.5), at(1.5, 20.25, 30.5), at(-1.0, 20.25, 30.5)] {
            assert!(!Rc::ptr_eq(&first, &glyphs.get(&path, &matrix).unwrap().0));
        }
    }

    #[test]
    fn the_raster_is_what_is_painted_directly() {
        let (mut glyphs, path) = (Glyphs::default(), glyph());
        let matrix = at(1.3, 12.125, 20.875);
        let (raster, [x, y]) = glyphs.get(&path, &matrix).unwrap();
        let bounds = Pixels { left: 0, top: 0, right: 40, bottom: 40 };
        let area = raster.area.moved(x, y);
        let mut rows = 0;
        fill(&path.transformed(&matrix).polygons(crate::canvas::TOLERANCE), Rule::NonZero, bounds, &mut |row| {
            rows += 1;
            let right = row.x + row.coverage.len() as i32;
            assert!(row.y >= area.top && row.y < area.bottom && row.x >= area.left && right <= area.right);
            assert_eq!(raster.row(row.y - y, row.x - x, right - x), row.coverage);
        });
        assert_eq!(rows, area.bottom - area.top);
    }

    #[test]
    fn what_is_painted_directly() {
        let (mut glyphs, path) = (Glyphs::default(), glyph());
        assert!(glyphs.get(&path, &at(6.0, 0.0, 0.0)).is_some());
        for matrix in [at(6.5, 0.0, 0.0), at(1.0, 2e6, 0.0), at(1.0, 0.0, f64::NAN), at(f64::NAN, 0.0, 0.0)] {
            assert!(glyphs.get(&path, &matrix).is_none(), "{matrix:?}");
        }
        assert!(glyphs.get(&path, &at(f64::INFINITY, 0.0, 0.0)).is_none());
        // Other paths stay exactly where they are.
        let other = crate::path::Path::rect(&telchar_document::Rect::new(0.0, 0.0, 5.0, 5.0)).shared();
        assert!(glyphs.get(&other, &at(1.0, 0.0, 0.0)).is_none());
    }

    #[test]
    fn the_memory_is_limited() {
        let (mut glyphs, path) = (Glyphs::default(), glyph());
        let often = at(1.0, 0.0, 0.0);
        let (first, _) = glyphs.get(&path, &often).unwrap();
        let size = |map: &HashMap<Key, Rc<GlyphRaster>>| map.values().map(|r| r.coverage.len()).sum::<usize>();
        for i in 0..6000 {
            glyphs.get(&path, &at(5.0 + f64::from(i) / 1e4, 0.0, 0.0)).unwrap();
            assert!(glyphs.bytes <= MAX_BYTES);
            // What is used all the time stays.
            assert!(Rc::ptr_eq(&first, &glyphs.get(&path, &often).unwrap().0));
        }
        assert!(!glyphs.older.is_empty() && glyphs.recent.len() + glyphs.older.len() < 6000);
        assert!(size(&glyphs.recent) <= MAX_BYTES && size(&glyphs.older) <= MAX_BYTES);
    }
}
