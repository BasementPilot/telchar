//! Variable fonts (ISO/IEC 14496-22, 7): axes, and fonts with fixed outlines
//! and metrics for chosen values of the axes.

use crate::glyf::{self, Shape, round};
use crate::reader::{Reader, font_error, u16_at};
use std::collections::BTreeMap;
use telchar_syntax::{Error, Result};

pub(crate) type Tables = BTreeMap<[u8; 4], Vec<u8>>;

/// An axis of a variable font, such as the weight.
#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    /// The tag, such as `wght` (weight), `wdth` (width), `opsz` (optical
    /// size) or `slnt` (slant).
    pub tag: [u8; 4],
    /// The lowest value.
    pub min: f64,
    /// The value that applies if none is chosen.
    pub default: f64,
    /// The highest value.
    pub max: f64,
    /// The name of the axis for people, if the font has one.
    pub name: Option<String>,
    pub(crate) name_id: u16,
}

/// An instance that the designer of a variable font has named.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedInstance {
    /// The name, such as "Bold".
    pub name: Option<String>,
    /// The value of each axis.
    pub coordinates: Vec<([u8; 4], f64)>,
    pub(crate) name_id: u16,
}

fn fixed(r: &mut Reader<'_>) -> Result<f64> {
    Ok(f64::from(r.i32()?) / 65536.0)
}

fn f2dot14(r: &mut Reader<'_>) -> Result<f64> {
    Ok(f64::from(r.i16()?) / 16384.0)
}

/// Reads the table `fvar`.
pub(crate) fn axes(fvar: &[u8]) -> Result<(Vec<Axis>, Vec<NamedInstance>)> {
    let mut r = Reader::at(fvar, 4);
    let at = usize::from(r.u16()?);
    r.skip(2)?;
    let (axis_count, axis_size) = (usize::from(r.u16()?), usize::from(r.u16()?));
    let (instance_count, instance_size) = (usize::from(r.u16()?), usize::from(r.u16()?));
    let mut axes = Vec::with_capacity(axis_count);
    for i in 0..axis_count {
        let mut r = Reader::at(fvar, at + i * axis_size);
        let tag = r.bytes(4)?.try_into().map_err(|_| font_error("tag"))?;
        let (min, default, max) = (fixed(&mut r)?, fixed(&mut r)?, fixed(&mut r)?);
        r.skip(2)?;
        if min > default || default > max {
            return Err(font_error("an axis has a default value outside of its range"));
        }
        axes.push(Axis { tag, min, default, max, name: None, name_id: r.u16()? });
    }
    let at = at + axis_count * axis_size;
    let mut instances = Vec::with_capacity(instance_count);
    for i in 0..instance_count {
        let mut r = Reader::at(fvar, at + i * instance_size);
        let name_id = r.u16()?;
        r.skip(2)?;
        let coordinates = axes.iter().map(|a: &Axis| Ok((a.tag, fixed(&mut r)?))).collect::<Result<_>>()?;
        instances.push(NamedInstance { name: None, coordinates, name_id });
    }
    Ok((axes, instances))
}

/// Maps values of the axes to the range from -1 to 1.
pub(crate) fn normalize(axes: &[Axis], avar: Option<&[u8]>, values: &[f64]) -> Result<Vec<f64>> {
    let mut out: Vec<f64> = axes
        .iter()
        .zip(values)
        .map(|(axis, &v)| {
            if v < axis.default {
                (v - axis.default) / (axis.default - axis.min)
            } else if v > axis.default {
                (v - axis.default) / (axis.max - axis.default)
            } else {
                0.0
            }
        })
        // The precision that fonts have.
        .map(|v| (v * 16384.0).round() / 16384.0)
        .collect();
    let Some(avar) = avar else { return Ok(out) };
    let mut r = Reader::new(avar);
    if r.u16()? != 1 {
        return Err(Error::unsupported("9.6.3", "variable fonts whose axes depend on each other (avar version 2)"));
    }
    r.skip(6)?;
    for v in &mut out {
        let count = r.u16()?;
        let map = (0..count).map(|_| Ok((f2dot14(&mut r)?, f2dot14(&mut r)?))).collect::<Result<Vec<_>>>()?;
        let after = map.iter().position(|&(from, _)| from >= *v);
        *v = match after.map(|i| (i.checked_sub(1).and_then(|i| map.get(i)), map[i])) {
            Some((_, (from, to))) if from == *v => to,
            Some((Some(&(a, x)), (b, y))) => x + (y - x) * (*v - a) / (b - a),
            _ => *v,
        };
    }
    Ok(out)
}

/// The part of a region for one axis: start, peak and end.
type Range = (f64, f64, f64);

/// How much the differences of a region count.
fn scalar(region: &[Range], coordinates: &[f64]) -> f64 {
    let factor = |(&(start, peak, end), &v): (&Range, &f64)| {
        if start > peak || peak > end || (start < 0.0 && end > 0.0) || peak == 0.0 || v == peak {
            1.0
        } else if v <= start || v >= end {
            0.0
        } else if v < peak {
            (v - start) / (peak - start)
        } else {
            (end - v) / (end - peak)
        }
    };
    region.iter().zip(coordinates).map(factor).product()
}

/// An item variation store, with the factors for chosen coordinates.
#[derive(Debug, Clone, Default)]
pub(crate) struct Store {
    /// For each set of items the factors of its regions, and the rows with
    /// a number for each of them, one after the other.
    sets: Vec<(Vec<f64>, Vec<i32>)>,
}

/// The most numbers in all sets of a store. Those of damaged fonts can have
/// thousands of sets that share their data.
const MAX_NUMBERS: usize = 1 << 24;

impl Store {
    pub(crate) fn parse(data: &[u8], at: usize, coordinates: &[f64]) -> Result<Self> {
        let data = data.get(at..).ok_or_else(|| font_error("variation store out of range"))?;
        let mut r = Reader::new(data);
        if r.u16()? != 1 {
            return Err(font_error("unknown format of a variation store"));
        }
        let regions_at = r.u32()? as usize;
        let count = r.u16()?;
        let mut regions = Reader::at(data, regions_at);
        let (axis_count, region_count) = (regions.u16()?, regions.u16()?);
        let mut scalars = Vec::new();
        for _ in 0..region_count {
            let region = (0..axis_count)
                .map(|_| Ok((f2dot14(&mut regions)?, f2dot14(&mut regions)?, f2dot14(&mut regions)?)))
                .collect::<Result<Vec<Range>>>()?;
            scalars.push(scalar(&region, coordinates));
        }
        let (mut sets, mut left) = (Vec::new(), MAX_NUMBERS);
        for _ in 0..count {
            let at = r.u32()? as usize;
            let mut r = Reader::at(data, at);
            let (items, words, used) = (r.u16()?, r.u16()?, r.u16()?);
            let (long, words) = (words & 0x8000 != 0, words & 0x7FFF);
            let numbers = (usize::from(items) + 1) * usize::from(used);
            left = left.checked_sub(numbers).ok_or_else(|| font_error("the variation store is too large"))?;
            let factors = (0..used)
                .map(|_| {
                    let region = usize::from(r.u16()?);
                    scalars.get(region).copied().ok_or_else(|| font_error("a variation names a missing region"))
                })
                .collect::<Result<Vec<f64>>>()?;
            let number = |i: u16| match (i < words, long) {
                (true, true) => r.i32(),
                (true, false) | (false, true) => r.i16().map(i32::from),
                (false, false) => Ok(i32::from(r.bytes(1)?[0] as i8)),
            };
            let rows = (0..items).flat_map(|_| 0..used).map(number).collect::<Result<Vec<i32>>>()?;
            sets.push((factors, rows));
        }
        Ok(Self { sets })
    }

    /// The difference for an item, 0 if it does not exist.
    pub(crate) fn delta(&self, (outer, inner): (u16, u16)) -> f64 {
        let Some((factors, rows)) = self.sets.get(usize::from(outer)) else { return 0.0 };
        let start = usize::from(inner) * factors.len();
        let row = rows.get(start..start + factors.len()).unwrap_or_default();
        row.iter().zip(factors).map(|(&d, f)| f64::from(d) * f).sum()
    }

    /// The factors of each set.
    pub(crate) fn factors(&self) -> Vec<Vec<f64>> {
        self.sets.iter().map(|(factors, _)| factors.clone()).collect()
    }
}

/// Which item of a store belongs to a glyph; without a map they are in the
/// order of the glyphs.
pub(crate) struct IndexMap(Option<Vec<(u16, u16)>>);

impl IndexMap {
    pub(crate) fn parse(data: &[u8], at: usize) -> Result<Self> {
        if at == 0 {
            return Ok(Self(None));
        }
        let mut r = Reader::at(data, at);
        let format = r.bytes(1)?[0];
        let entry = r.bytes(1)?[0];
        let count = if format == 0 { u32::from(r.u16()?) } else { r.u32()? };
        let size = usize::from(entry >> 4 & 3) + 1;
        let inner_bits = u32::from(entry & 15) + 1;
        let mut map = Vec::new();
        for _ in 0..count.min(65536) {
            let value = r.bytes(size)?.iter().fold(0u32, |v, &b| v << 8 | u32::from(b));
            map.push(((value >> inner_bits) as u16, (value & ((1 << inner_bits) - 1)) as u16));
        }
        Ok(Self(Some(map)))
    }

    /// The same for numbers of 32 bits, which name the set, too, if there is no
    /// map.
    pub(crate) fn item_of(&self, number: u32) -> Option<(u16, u16)> {
        match &self.0 {
            None => Some(((number >> 16) as u16, number as u16)),
            Some(map) => map.get(number as usize).or(map.last()).copied(),
        }
    }

    fn item(&self, glyph: u16) -> Option<(u16, u16)> {
        match &self.0 {
            None => Some((0, glyph)),
            // The last entry is for all further glyphs.
            Some(map) => map.get(usize::from(glyph)).or(map.last()).copied(),
        }
    }
}

/// Numbers of points in a packed form; `None` stands for all points.
fn packed_points(r: &mut Reader<'_>) -> Result<Option<Vec<usize>>> {
    let first = r.bytes(1)?[0];
    let count = match first {
        0 => return Ok(None),
        1..=127 => usize::from(first),
        _ => usize::from(first & 0x7F) << 8 | usize::from(r.bytes(1)?[0]),
    };
    let mut out = Vec::with_capacity(count);
    let mut point = 0usize;
    while out.len() < count {
        let control = r.bytes(1)?[0];
        for _ in 0..=(control & 0x7F) {
            point += if control & 0x80 != 0 { usize::from(r.u16()?) } else { usize::from(r.bytes(1)?[0]) };
            out.push(point);
        }
    }
    out.truncate(count);
    Ok(Some(out))
}

fn packed_deltas(r: &mut Reader<'_>, count: usize) -> Result<Vec<f64>> {
    let mut out = Vec::with_capacity(count);
    while out.len() < count {
        let control = r.bytes(1)?[0];
        for _ in 0..=(control & 0x3F) {
            out.push(match control & 0xC0 {
                0x80 => 0.0,
                0x40 => f64::from(r.i16()?),
                0xC0 => f64::from(r.i32()?),
                _ => f64::from(r.bytes(1)?[0] as i8),
            });
        }
    }
    out.truncate(count);
    Ok(out)
}

/// A variation of some points: the factor, the points (`None` for all) and
/// one or two differences for each of them.
type Variation = (f64, Option<Vec<usize>>, Vec<Vec<f64>>);

/// Reads the variations in `data`, whose header begins at `at`, for items
/// with `dimensions` coordinates. Only those that apply are returned.
fn tuple_variations(
    data: &[u8],
    at: usize,
    shared: &[Vec<f64>],
    coordinates: &[f64],
    points: usize,
    dimensions: usize,
) -> Result<Vec<Variation>> {
    let mut r = Reader::at(data, at);
    let count = r.u16()?;
    let mut body = Reader::at(data, usize::from(r.u16()?));
    let common = if count & 0x8000 != 0 { packed_points(&mut body)? } else { None };
    let mut out = Vec::new();
    for _ in 0..count & 0x0FFF {
        let size = usize::from(r.u16()?);
        let index = r.u16()?;
        let mut tuple = || coordinates.iter().map(|_| f2dot14(&mut r)).collect::<Result<Vec<f64>>>();
        let peak = if index & 0x8000 != 0 {
            tuple()?
        } else {
            let shared = shared.get(usize::from(index & 0x0FFF));
            shared.ok_or_else(|| font_error("a variation names a missing shared tuple"))?.clone()
        };
        let region: Vec<Range> = if index & 0x4000 != 0 {
            let (start, end) = (tuple()?, tuple()?);
            start.iter().zip(&peak).zip(&end).map(|((&s, &p), &e)| (s, p, e)).collect()
        } else {
            peak.iter().map(|&p| (p.min(0.0), p, p.max(0.0))).collect()
        };
        let mut own = Reader::new(body.bytes(size)?);
        let factor = scalar(&region, coordinates);
        if factor == 0.0 {
            continue;
        }
        let numbers = if index & 0x2000 != 0 { packed_points(&mut own)? } else { common.clone() };
        let count = numbers.as_ref().map_or(points, Vec::len);
        let deltas = (0..dimensions).map(|_| packed_deltas(&mut own, count)).collect::<Result<_>>()?;
        out.push((factor, numbers, deltas));
    }
    Ok(out)
}

/// The differences of the points between those that have explicit ones
/// (IUP): interpolated along one axis.
fn interpolate(deltas: &mut [Option<f64>], at: &[f64], ends: &[usize]) {
    let mut start = 0;
    for &end in ends {
        let known: Vec<usize> = (start..end).filter(|&i| deltas[i].is_some()).collect();
        let (Some(&first), Some(&last)) = (known.first(), known.last()) else {
            start = end;
            continue;
        };
        let pairs = known.windows(2).map(|w| (w[0], w[1])).chain([(last, first)]);
        for (a, b) in pairs.collect::<Vec<_>>() {
            let (da, db) = (deltas[a].unwrap_or(0.0), deltas[b].unwrap_or(0.0));
            let between: Vec<usize> = if a < b { (a + 1..b).collect() } else { (a + 1..end).chain(start..b).collect() };
            let ((low, dl), (high, dh)) =
                if at[a] <= at[b] { ((at[a], da), (at[b], db)) } else { ((at[b], db), (at[a], da)) };
            for i in between {
                let v = at[i];
                deltas[i] = Some(if low == high {
                    if da == db { da } else { 0.0 }
                } else if v <= low {
                    dl
                } else if v >= high {
                    dh
                } else {
                    dl + (dh - dl) * (v - low) / (high - low)
                });
            }
        }
        start = end;
    }
}

/// The table `gvar`.
struct GlyphVariations<'a> {
    data: &'a [u8],
    shared: Vec<Vec<f64>>,
    /// Where the data of each glyph are.
    glyphs: Vec<std::ops::Range<usize>>,
}

impl<'a> GlyphVariations<'a> {
    fn parse(data: &'a [u8], axes: usize) -> Result<Self> {
        let mut r = Reader::at(data, 4);
        if usize::from(r.u16()?) != axes {
            return Err(font_error("gvar has another number of axes than fvar"));
        }
        let shared_count = r.u16()?;
        let shared_at = r.u32()? as usize;
        let glyph_count = r.u16()?;
        let long = r.u16()? & 1 != 0;
        let base = r.u32()? as usize;
        let offsets = (0..=glyph_count)
            .map(|_| Ok(base.saturating_add(if long { r.u32()? as usize } else { usize::from(r.u16()?) * 2 })))
            .collect::<Result<Vec<usize>>>()?;
        let mut r = Reader::at(data, shared_at);
        let shared = (0..shared_count).map(|_| (0..axes).map(|_| f2dot14(&mut r)).collect()).collect::<Result<_>>()?;
        Ok(Self { data, shared, glyphs: offsets.windows(2).map(|w| w[0]..w[1]).collect() })
    }

    /// The sum of the differences for each point, x and y.
    fn deltas(&self, glyph: u16, at: &[[f64; 2]], ends: &[usize], coordinates: &[f64]) -> Result<Vec<[f64; 2]>> {
        let mut out = vec![[0.0; 2]; at.len()];
        let range = self.glyphs.get(usize::from(glyph)).cloned().unwrap_or(0..0);
        if range.is_empty() {
            return Ok(out);
        }
        let data = self.data.get(range).ok_or_else(|| font_error("gvar is truncated"))?;
        for (factor, numbers, deltas) in tuple_variations(data, 0, &self.shared, coordinates, at.len(), 2)? {
            for (axis, deltas) in deltas.iter().enumerate() {
                let Some(numbers) = &numbers else {
                    out.iter_mut().zip(deltas).for_each(|(o, d)| o[axis] += d * factor);
                    continue;
                };
                let mut all = vec![None; at.len()];
                for (&point, &delta) in numbers.iter().zip(deltas) {
                    if let Some(slot) = all.get_mut(point) {
                        *slot = Some(delta);
                    }
                }
                interpolate(&mut all, &at.iter().map(|p| p[axis]).collect::<Vec<_>>(), ends);
                out.iter_mut().zip(all).for_each(|(o, d)| o[axis] += d.unwrap_or(0.0) * factor);
            }
        }
        Ok(out)
    }
}

/// Changes a 16-bit value of a table, if the table is long enough.
fn change(table: Option<&mut Vec<u8>>, at: usize, value: impl FnOnce(i16) -> i32) {
    if let Some([a, b]) = table.and_then(|t| t.get_mut(at..at + 2)) {
        let new = value(i16::from_be_bytes([*a, *b])).clamp(-32768, 65535) as u16;
        [*a, *b] = new.to_be_bytes();
    }
}

fn required<'t>(tables: &'t Tables, tag: &[u8; 4]) -> Result<&'t [u8]> {
    let table = tables.get(tag).map(Vec::as_slice);
    table.ok_or_else(|| font_error(format!("table '{}' is missing", String::from_utf8_lossy(tag))))
}

/// Advances and side bearings for all glyphs.
fn read_metrics(header: &[u8], data: &[u8], count: u16) -> Result<Vec<(u16, i16)>> {
    let long = u16_at(header, 34)?;
    let mut r = Reader::new(data);
    let mut last = 0;
    (0..count)
        .map(|glyph| {
            if glyph < long {
                last = r.u16()?;
            }
            Ok((last, r.i16()?))
        })
        .collect()
}

pub(crate) fn advances(header: &[u8], data: &[u8], count: u16) -> Result<Vec<u16>> {
    Ok(read_metrics(header, data, count)?.into_iter().map(|(advance, _)| advance).collect())
}

fn write_metrics(tables: &mut Tables, header: &[u8; 4], tag: &[u8; 4], metrics: &[(u16, i16)]) {
    let bytes = metrics.iter().flat_map(|(a, b)| [a.to_be_bytes(), b.to_be_bytes()].concat()).collect();
    tables.insert(*tag, bytes);
    change(tables.get_mut(header), 34, |_| metrics.len() as i32);
}

/// Replaces the outlines and metrics of a font by those of the instance at
/// the coordinates, which are normalized.
pub(crate) fn apply(tables: &mut Tables, axes: &[Axis], values: &[f64], coordinates: &[f64]) -> Result<()> {
    let count = u16_at(required(tables, b"maxp")?, 4)?;
    let mut horizontal = read_metrics(required(tables, b"hhea")?, required(tables, b"hmtx")?, count)?;
    let mut vertical = match (tables.get(b"vhea"), tables.get(b"vmtx")) {
        (Some(header), Some(data)) => Some(read_metrics(header, data, count)?),
        _ => None,
    };
    if let Some(gvar) = tables.get(b"gvar").cloned() {
        let gvar = GlyphVariations::parse(&gvar, axes.len())?;
        vary_glyphs(tables, &gvar, coordinates, &mut horizontal, &mut vertical)?;
    } else {
        for (tag, metrics) in [(b"HVAR", Some(&mut horizontal)), (b"VVAR", vertical.as_mut())] {
            let (Some(data), Some(metrics)) = (tables.get(tag), metrics) else { continue };
            let store = Store::parse(data, Reader::at(data, 4).u32()? as usize, coordinates)?;
            let map = IndexMap::parse(data, Reader::at(data, 8).u32()? as usize)?;
            for (glyph, (advance, _)) in (0u16..).zip(metrics) {
                let delta = map.item(glyph).map_or(0.0, |item| store.delta(item));
                *advance = round(f64::from(*advance) + delta).clamp(0, 65535) as u16;
            }
        }
    }
    write_metrics(tables, b"hhea", b"hmtx", &horizontal);
    if let Some(vertical) = vertical {
        write_metrics(tables, b"vhea", b"vmtx", &vertical);
    }
    vary_metrics(tables, coordinates)?;
    if let (Some(cvar), Some(cvt)) = (tables.get(b"cvar").cloned(), tables.get_mut(b"cvt ")) {
        let count = cvt.len() / 2;
        let mut sums = vec![0.0; count];
        for (factor, numbers, deltas) in tuple_variations(&cvar, 4, &[], coordinates, count, 1)? {
            let numbers = numbers.unwrap_or_else(|| (0..count).collect());
            for (point, delta) in numbers.iter().zip(&deltas[0]) {
                if let Some(sum) = sums.get_mut(*point) {
                    *sum += delta * factor;
                }
            }
        }
        for (i, sum) in sums.into_iter().enumerate() {
            change(Some(&mut *cvt), i * 2, |v| round(f64::from(v) + sum));
        }
    }
    for (axis, &value) in axes.iter().zip(values) {
        match &axis.tag {
            b"wght" => change(tables.get_mut(b"OS/2"), 4, |_| round(value).clamp(1, 1000)),
            b"slnt" => {
                if let Some(angle) = tables.get_mut(b"post").and_then(|t| t.get_mut(4..8)) {
                    angle.copy_from_slice(&((value.clamp(-90.0, 90.0) * 65536.0) as i32).to_be_bytes());
                }
            }
            b"ital" if value >= 0.5 => {
                change(tables.get_mut(b"head"), 44, |v| i32::from(v as u16 | 2));
                change(tables.get_mut(b"OS/2"), 62, |v| i32::from(v as u16 & !0x40 | 1));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Metrics of the whole font (`MVAR`).
fn vary_metrics(tables: &mut Tables, coordinates: &[f64]) -> Result<()> {
    let Some(mvar) = tables.get(b"MVAR").cloned() else { return Ok(()) };
    let mut r = Reader::at(&mvar, 6);
    let (size, count, store) = (usize::from(r.u16()?), r.u16()?, usize::from(r.u16()?));
    if store == 0 {
        return Ok(());
    }
    let store = Store::parse(&mvar, store, coordinates)?;
    for i in 0..usize::from(count) {
        let mut r = Reader::at(&mvar, 12 + i * size);
        let tag = r.bytes(4)?;
        let delta = store.delta((r.u16()?, r.u16()?));
        let (table, at) = match tag {
            b"hasc" => (b"OS/2", 68),
            b"hdsc" => (b"OS/2", 70),
            b"hlgp" => (b"OS/2", 72),
            b"hcla" => (b"OS/2", 74),
            b"hcld" => (b"OS/2", 76),
            b"xhgt" => (b"OS/2", 86),
            b"cpht" => (b"OS/2", 88),
            b"vasc" => (b"vhea", 4),
            b"vdsc" => (b"vhea", 6),
            b"undo" => (b"post", 8),
            b"unds" => (b"post", 10),
            _ => continue,
        };
        change(tables.get_mut(table), at, |v| round(f64::from(v) + delta));
    }
    Ok(())
}

fn vary_glyphs(
    tables: &mut Tables,
    gvar: &GlyphVariations<'_>,
    coordinates: &[f64],
    horizontal: &mut [(u16, i16)],
    vertical: &mut Option<Vec<(u16, i16)>>,
) -> Result<()> {
    let long = u16_at(required(tables, b"head")?, 50)? != 0;
    let (glyf, loca) = (required(tables, b"glyf")?, required(tables, b"loca")?);
    let mut r = Reader::new(loca);
    let offsets = (0..=horizontal.len())
        .map(|_| Ok(if long { r.u32()? as usize } else { usize::from(r.u16()?) * 2 }))
        .collect::<Result<Vec<usize>>>()?;

    let mut records: Vec<Vec<u8>> = Vec::with_capacity(horizontal.len());
    // The origins of the glyphs for horizontal and vertical writing.
    let mut origins = Vec::with_capacity(horizontal.len());
    for (glyph, range) in (0u16..).zip(offsets.windows(2)) {
        let data = glyf.get(range[0]..range[1]).ok_or_else(|| font_error("loca is damaged"))?;
        let mut shape = Shape::parse(data)?;
        let (mut at, ends): (Vec<[f64; 2]>, &[usize]) = match &shape {
            Shape::Simple { points, ends, .. } => (points.iter().map(|p| [p.x, p.y]).collect(), ends),
            Shape::Composite { components, .. } => {
                (components.iter().map(|c| if c.has_offset() { c.args } else { [0.0; 2] }).collect(), &[])
            }
        };
        // Four more points say where the glyph begins and ends.
        let mut bounds = Reader::at(data, 2);
        let (left, top) = if data.is_empty() {
            (0.0, 0.0)
        } else {
            let left = f64::from(bounds.i16()?);
            bounds.skip(4)?;
            (left, f64::from(bounds.i16()?))
        };
        let index = usize::from(glyph);
        let (advance, bearing) = horizontal[index];
        let start = left - f64::from(bearing);
        let (height, above) = vertical.as_ref().map_or((0, 0), |v| v[index]);
        let upper = top + f64::from(above);
        let count = at.len();
        at.extend([[start, 0.0], [start + f64::from(advance), 0.0], [0.0, upper], [0.0, upper - f64::from(height)]]);

        let deltas = gvar.deltas(glyph, &at, ends, coordinates)?;
        for (p, d) in at.iter_mut().zip(deltas) {
            *p = [p[0] + d[0], p[1] + d[1]];
        }
        match &mut shape {
            Shape::Simple { points, .. } => points.iter_mut().zip(&at).for_each(|(p, at)| [p.x, p.y] = *at),
            Shape::Composite { components, .. } => {
                let moved = components.iter_mut().zip(&at).filter(|(c, _)| c.has_offset());
                moved.for_each(|(c, at)| c.args = *at);
            }
        }
        horizontal[index].0 = round(at[count + 1][0] - at[count][0]).clamp(0, 65535) as u16;
        if let Some(vertical) = vertical {
            vertical[index].0 = round(at[count + 2][1] - at[count + 3][1]).clamp(0, 65535) as u16;
        }
        origins.push((at[count][0], at[count + 2][1]));
        records.push(shape.write([0; 4])?);
    }

    // With all glyphs known, also the boxes of the composite ones.
    let data = |glyph: u16| {
        records.get(usize::from(glyph)).map(Vec::as_slice).ok_or_else(|| font_error("a component is missing"))
    };
    let mut boxes = Vec::with_capacity(records.len());
    for glyph in 0..records.len() as u16 {
        let bbox = glyf::outline(glyph, &data)?.bbox().unwrap_or_default();
        boxes.push([bbox[0].floor(), bbox[1].floor(), bbox[2].ceil(), bbox[3].ceil()].map(|v| v as i16));
    }
    let (mut new, mut new_loca) = (Vec::new(), Vec::new());
    for (i, mut record) in records.into_iter().enumerate() {
        new_loca.extend((new.len() as u32).to_be_bytes());
        let [left, .., top] = boxes[i];
        if !record.is_empty() {
            for (slot, v) in record[2..10].as_chunks_mut::<2>().0.iter_mut().zip(boxes[i]) {
                *slot = v.to_be_bytes();
            }
            horizontal[i].1 = round(f64::from(left) - origins[i].0) as i16;
            if let Some(vertical) = vertical {
                vertical[i].1 = round(origins[i].1 - f64::from(top)) as i16;
            }
        }
        new.append(&mut record);
        new.resize(new.len().next_multiple_of(4), 0);
    }
    new_loca.extend((new.len() as u32).to_be_bytes());
    let all = boxes
        .iter()
        .filter(|b| **b != [0; 4])
        .copied()
        .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
    tables.insert(*b"glyf", new);
    tables.insert(*b"loca", new_loca);
    if let Some(head) = tables.get_mut(b"head").and_then(|t| t.get_mut(36..52)) {
        head[14..16].copy_from_slice(&[0, 1]);
        for (slot, v) in head.as_chunks_mut::<2>().0.iter_mut().zip(all.unwrap_or_default()) {
            *slot = v.to_be_bytes();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions() {
        let region = [(0.0, 1.0, 1.0), (-1.0, -0.5, 0.0)];
        assert_eq!(scalar(&region, &[1.0, -0.5]), 1.0);
        assert_eq!(scalar(&region, &[0.5, -0.75]), 0.25);
        assert_eq!(scalar(&region, &[0.5, 0.0]), 0.0);
        assert_eq!(scalar(&[(0.0, 0.0, 0.0)], &[0.3]), 1.0);
        // Ranges that the standard says to ignore.
        assert_eq!(scalar(&[(-1.0, 0.5, 1.0), (0.5, 0.2, 1.0)], &[0.1, 0.1]), 1.0);
    }

    #[test]
    fn axes_are_normalized() {
        let axis = |min, default, max| Axis { tag: *b"wght", min, default, max, name: None, name_id: 0 };
        let axes = [axis(100.0, 400.0, 900.0), axis(0.0, 0.0, 10.0)];
        assert_eq!(normalize(&axes, None, &[250.0, 5.0]).unwrap(), [-0.5, 0.5]);
        // One axis with a segment from 0.5 to 0.25, and one without.
        let words = [1, 0, 0, 2, 4, 0xC000, 0xC000, 0, 0, 0x2000, 0x1000, 0x4000, 0x4000, 0u16];
        let avar: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
        assert_eq!(normalize(&axes, Some(&avar), &[775.0, 5.0]).unwrap(), [0.625, 0.5]);
        assert_eq!(normalize(&axes, Some(&avar), &[650.0, 0.0]).unwrap(), [0.25, 0.0]);
        assert!(normalize(&axes, Some(&[0, 2, 0, 0]), &[1.0, 0.0]).is_err());
    }

    #[test]
    fn points_between_are_interpolated() {
        let mut deltas = [Some(10.0), None, Some(30.0), None, None];
        interpolate(&mut deltas, &[0.0, 50.0, 100.0, 200.0, -5.0], &[5]);
        assert_eq!(deltas, [10.0, 20.0, 30.0, 30.0, 10.0].map(Some));
        let mut one = [None, Some(7.0), None, None];
        interpolate(&mut one, &[0.0, 1.0, 2.0, 3.0], &[3, 4]);
        assert_eq!(one, [Some(7.0), Some(7.0), Some(7.0), None]);
    }

    #[test]
    fn packed_numbers() {
        // The example of the standard.
        let data = [0x03, 0x0A, 0x97, 0x00, 0xC6, 0x87, 0x41, 0x10, 0x22, 0xFB, 0x34];
        let deltas = packed_deltas(&mut Reader::new(&data), 14).unwrap();
        assert_eq!(deltas[..4], [10.0, -105.0, 0.0, -58.0]);
        assert_eq!(deltas[4..12], [0.0; 8]);
        assert_eq!(deltas[12..], [4130.0, -1228.0]);
        let points = packed_points(&mut Reader::new(&[4, 1, 3, 2, 0x81, 1, 0, 0, 1])).unwrap().unwrap();
        assert_eq!(points, [3, 5, 261, 262]);
        assert_eq!(packed_points(&mut Reader::new(&[0])).unwrap(), None);
        assert!(packed_points(&mut Reader::new(&[2, 0, 1])).is_err());
    }

    #[test]
    fn stores_with_shared_data() {
        /// A store with one region, and `sets` times the same set.
        fn store(sets: u16, items: u16, used: u16) -> Vec<u8> {
            let at = 8 + 4 * u32::from(sets);
            let mut out = [&[0, 1], &at.to_be_bytes()[..], &sets.to_be_bytes()].concat();
            (0..sets).for_each(|_| out.extend((at + 10).to_be_bytes()));
            for value in [1, 1, 0, 0x4000, 0x4000, items, used, used] {
                out.extend(u16::to_be_bytes(value));
            }
            (0..used).for_each(|_| out.extend([0, 0]));
            out.extend([0, 7].repeat(usize::from(items) * usize::from(used)));
            out
        }
        let small = Store::parse(&store(3, 4, 2), 0, &[0.5]).unwrap();
        assert_eq!([(0, 0), (2, 3), (2, 4), (3, 0)].map(|item| small.delta(item)), [7.0, 7.0, 0.0, 0.0]);
        // Rows without numbers need no memory.
        let empty = Store::parse(&store(300, u16::MAX, 0), 0, &[0.5]).unwrap();
        assert_eq!((empty.delta((299, 7)), empty.sets.iter().map(|set| set.1.len()).sum::<usize>()), (0.0, 0));
        assert!(Store::parse(&store(300, u16::MAX, 1), 0, &[0.5]).is_err());
    }
}
