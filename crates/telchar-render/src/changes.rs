//! Which pixels of two pictures can differ. The picture is divided into
//! tiles, and each of them gets a number that stands for everything that is
//! painted there, in its order. What is painted in tiles with the same number
//! is the same.

use crate::path::{extent, scale_of};
use crate::picture::{Clip, Item, Paint, Picture, Shape};
use std::hash::{DefaultHasher, Hash, Hasher};
use telchar_document::Matrix;
use telchar_document::coverage::raster::{Pixels, Rule};

/// The shortest side of a tile in pixels.
const SMALLEST: i32 = 16;
/// The most tiles across and down.
const MOST: i32 = 128;
/// How many times an item can be in a tile, all together.
const MOST_ENTRIES: usize = 20_000_000;
/// The most areas that are painted one after the other.
const MOST_AREAS: usize = 24;
/// How many tiles may be painted needlessly to have one area less.
const WASTE: i64 = 6;

pub(crate) fn hash_of(write: impl FnOnce(&mut DefaultHasher)) -> u64 {
    let mut hasher = DefaultHasher::new();
    write(&mut hasher);
    hasher.finish()
}

pub(crate) fn hash_numbers(numbers: &[f64], to: &mut DefaultHasher) {
    numbers.iter().for_each(|v| to.write_u64(v.to_bits()));
}

pub(crate) fn hash_matrix(m: &Matrix, to: &mut DefaultHasher) {
    hash_numbers(&[m.a, m.b, m.c, m.d, m.e, m.f], to);
}

/// The pixels that an item can touch at most, and those of the items in a
/// group.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub(crate) area: Pixels,
    pub(crate) inner: Vec<Place>,
}

/// Where the items of a picture are.
pub(crate) fn places(picture: &Picture, view: &Matrix, all: Pixels) -> Vec<Place> {
    places_of(&picture.items, &clips(&picture.clips, view, all), view, all)
}

fn places_of(items: &[Item], clips: &[(u64, Pixels)], view: &Matrix, all: Pixels) -> Vec<Place> {
    let place = |item: &Item| {
        let outer = item.clip.map_or(all, |clip| clips[clip].1);
        if let Shape::Group(group) = &item.shape {
            let inner = places_of(&group.items, clips, view, outer);
            return Place { area: around_all(&inner), inner };
        }
        let area = around(item, &item.matrix.then(view)).map_or(outer, |area| area.intersection(&outer));
        Place { area, inner: Vec::new() }
    };
    items.iter().map(place).collect()
}

/// The pixels that contain all of these places.
pub(crate) fn around_all(places: &[Place]) -> Pixels {
    let areas = places.iter().map(|place| place.area).filter(|area| !area.is_empty());
    areas.reduce(|a, b| union(&a, &b)).unwrap_or(Pixels::NONE)
}

/// Where everything is.
#[derive(Debug)]
pub(crate) struct Layout {
    /// The side of a tile.
    side: i32,
    columns: usize,
    /// In rows; `None` if there is too much to tell.
    tiles: Option<Vec<u64>>,
    /// How often an item was in a tile.
    entries: usize,
    pub(crate) places: Vec<Place>,
}

impl Layout {
    pub(crate) fn new(picture: &Picture, view: &Matrix, all: Pixels) -> Self {
        let side = (all.right.max(all.bottom) / MOST + 1).max(SMALLEST);
        let count = |length: i32| (length as usize).div_ceil(side as usize);
        let (columns, rows) = (count(all.right), count(all.bottom));
        let clips = clips(&picture.clips, view, all);
        let places = places_of(&picture.items, &clips, view, all);
        let mut out = Self { side, columns, tiles: Some(vec![0u64; columns * rows]), entries: 0, places: Vec::new() };
        out.enter(&picture.items, &places, &clips, 0);
        out.places = places;
        out
    }

    /// Puts items into the tiles. `group` stands for the groups around.
    fn enter(&mut self, items: &[Item], places: &[Place], clips: &[(u64, Pixels)], group: u64) {
        let side = self.side;
        for (item, place) in items.iter().zip(places).filter(|(_, place)| !place.area.is_empty()) {
            let area = place.area;
            let (left, right) = ((area.left / side) as usize, ((area.right - 1) / side) as usize);
            let (top, bottom) = ((area.top / side) as usize, ((area.bottom - 1) / side) as usize);
            self.entries += (right - left + 1) * (bottom - top + 1);
            let Some(tiles) = self.tiles.as_mut().filter(|_| self.entries <= MOST_ENTRIES) else {
                self.tiles = None;
                return;
            };
            let number = number(item, item.clip.map_or(0, |clip| clips[clip].0), group);
            for row in top..=bottom {
                for tile in &mut tiles[row * self.columns + left..=row * self.columns + right] {
                    // Another order gives another number.
                    *tile = (tile.rotate_left(5) ^ number).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                }
            }
            // Only what is at the same pixels matters, also in a group.
            if let Shape::Group(group) = &item.shape {
                self.enter(&group.items, &place.inner, clips, number);
            }
        }
    }

    /// The areas where another picture of the same size can have other
    /// pixels. `None` if this cannot be told.
    pub(crate) fn changes(&self, other: &Self, all: Pixels) -> Option<Vec<Pixels>> {
        let (old, new) = (self.tiles.as_ref()?, other.tiles.as_ref()?);
        if old.len() != new.len() || self.columns != other.columns {
            return None;
        }
        let mut areas: Vec<Pixels> = Vec::new();
        for (row, (old, new)) in old.chunks(self.columns).zip(new.chunks(self.columns)).enumerate() {
            let changed = |x: usize| old[x] != new[x];
            let mut x = 0;
            while x < old.len() {
                let start = x;
                while x < old.len() && changed(x) {
                    x += 1;
                }
                if x > start {
                    let (left, top) = (start as i32, row as i32);
                    add(&mut areas, Pixels { left, top, right: x as i32, bottom: top + 1 });
                }
                x += 1;
            }
        }
        if areas.len() > MOST_AREAS {
            let one = areas.iter().copied().reduce(|a, b| union(&a, &b));
            areas = one.into_iter().collect();
        }
        let side = self.side;
        let pixels = |t: Pixels| Pixels {
            left: t.left * side,
            top: t.top * side,
            right: t.right * side,
            bottom: t.bottom * side,
        };
        Some(areas.into_iter().map(|tiles| pixels(tiles).intersection(&all)).collect())
    }
}

fn union(a: &Pixels, b: &Pixels) -> Pixels {
    Pixels {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

/// Adds an area, together with others if that paints little more.
fn add(areas: &mut Vec<Pixels>, mut new: Pixels) {
    let size = |p: &Pixels| i64::from(p.right - p.left) * i64::from(p.bottom - p.top);
    while let Some(at) = areas.iter().position(|old| size(&union(old, &new)) <= size(old) + size(&new) + WASTE) {
        new = union(&areas.swap_remove(at), &new);
    }
    areas.push(new);
}

/// The number and the pixels of each clipping path.
fn clips(clips: &[Clip], view: &Matrix, all: Pixels) -> Vec<(u64, Pixels)> {
    let mut out: Vec<(u64, Pixels)> = Vec::with_capacity(clips.len());
    for clip in clips {
        let (number, outer) = clip.outer.map_or((0, all), |outer| out[outer]);
        let mut area = Some(Pixels::NONE);
        let number = hash_of(|to| {
            to.write_u64(number);
            for (path, matrix, rule) in &clip.area {
                to.write_u64(path.hash);
                hash_matrix(matrix, to);
                to.write_u8(u8::from(*rule == Rule::EvenOdd));
                let part = path.extent.map(|extent| touched(extent, &matrix.then(view), 0.0));
                let part = part.unwrap_or(Some(Pixels::NONE));
                area = match (area, part) {
                    (Some(a), Some(b)) if a.is_empty() => Some(b),
                    (Some(a), Some(b)) if b.is_empty() => Some(a),
                    (Some(a), Some(b)) => Some(union(&a, &b)),
                    _ => None,
                };
            }
        });
        out.push((number, area.map_or(outer, |area| area.intersection(&outer))));
    }
    out
}

/// A number for everything that decides how an item looks, except for the
/// items of a group.
fn number(item: &Item, clip: u64, group: u64) -> u64 {
    hash_of(|to| {
        (clip, group).hash(to);
        hash_matrix(&item.matrix, to);
        hash_numbers(&[item.opacity], to);
        match &item.paint {
            Paint::Flat(ink) => ink.iter().for_each(|v| to.write_u32(v.to_bits())),
            Paint::Shading(shade, matrix) => {
                (1u8, shade.hash).hash(to);
                hash_matrix(matrix, to);
            }
            Paint::Tiling(tiling) => (2u8, tiling.hash).hash(to),
        }
        if let Some(effect) = &item.effect {
            (effect.mode, effect.is_shape, effect.keeps, effect.mask.as_ref().map(|mask| mask.hash)).hash(to);
        }
        match &item.shape {
            Shape::Fill { path, rule } => {
                to.write_u8(u8::from(*rule == Rule::EvenOdd));
                to.write_u64(path.hash);
            }
            Shape::Stroke { path, style, adjusted } => {
                to.write_u8(2 + u8::from(*adjusted));
                to.write_u64(path.hash);
                hash_numbers(&[style.width, style.miter_limit, style.phase], to);
                hash_numbers(&style.dashes, to);
                (style.cap as u8, style.join as u8).hash(to);
            }
            Shape::Image(image, converter) => (4u8, image.number, converter.key).hash(to),
            Shape::Stencil(image) => (5u8, image.number).hash(to),
            Shape::All => to.write_u8(6),
            Shape::Group(group) => {
                let converter = group.converter.as_ref().map(|c| c.key);
                (7u8, group.isolated, group.knockout, group.blending.key(), converter).hash(to);
            }
        }
    })
}

impl Picture {
    /// A number for everything that decides how the picture looks.
    pub(crate) fn hash(&self) -> u64 {
        fn of_items(items: &[Item], clips: &[(u64, Pixels)], to: &mut DefaultHasher) {
            to.write_usize(items.len());
            for item in items {
                to.write_u64(number(item, item.clip.map_or(0, |clip| clips[clip].0), 0));
                if let Shape::Group(group) = &item.shape {
                    of_items(&group.items, clips, to);
                }
            }
        }
        let clips = clips(&self.clips, &Matrix::IDENTITY, Pixels::NONE);
        hash_of(|to| {
            self.blending.key().hash(to);
            of_items(&self.items, &clips, to);
        })
    }
}

/// The pixels that an item can touch. `None` if it cannot be told.
fn around(item: &Item, matrix: &Matrix) -> Option<Pixels> {
    match &item.shape {
        Shape::Fill { path, .. } => path.extent.map_or(Some(Pixels::NONE), |e| touched(e, matrix, 0.0)),
        Shape::Stroke { path, style, .. } => {
            let Some([left, top, right, bottom]) = path.extent else { return Some(Pixels::NONE) };
            // Lines are at least as wide as a pixel, or as painted.
            let scale = scale_of(matrix);
            let width = style.width.max(if scale > 0.0 { 1.0 / scale } else { 0.0 });
            let out = width * 0.5 * style.miter_limit.max(1.5);
            touched([left - out, top - out, right + out, bottom + out], matrix, 0.0)
        }
        // They can be moved to whole pixels.
        Shape::Image(..) | Shape::Stencil(_) => touched([0.0, 0.0, 1.0, 1.0], matrix, 1.0),
        Shape::All | Shape::Group(_) => None,
    }
}

/// The pixels around a rectangle, and one more on each side because of
/// rounding.
fn touched([left, top, right, bottom]: [f64; 4], matrix: &Matrix, more: f64) -> Option<Pixels> {
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)].map(|(x, y)| matrix.apply(x, y));
    if corners.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return None;
    }
    let [left, top, right, bottom] = extent(&corners)?;
    let more = more + 1.0;
    Some(Pixels::around([left - more, top - more, right + more, bottom + more]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_are_joined_if_that_wastes_little() {
        let area = |left, top, right, bottom| Pixels { left, top, right, bottom };
        let mut areas = Vec::new();
        add(&mut areas, area(0, 0, 10, 1));
        add(&mut areas, area(0, 1, 9, 2));
        assert_eq!(areas, [area(0, 0, 10, 2)]);
        add(&mut areas, area(5, 40, 6, 41));
        assert_eq!(areas.len(), 2);
        // This one joins both.
        add(&mut areas, area(0, 2, 10, 41));
        assert_eq!(areas, [area(0, 0, 10, 41)]);
    }
}
