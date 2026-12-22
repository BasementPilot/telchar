//! Tiles: sub-bands, precincts, code-blocks and the packets with their data
//! (T.800, Annex B), then the way back to samples (Annexes E to H).

use super::block::{Band, BlockDecoder, Segments, passes_in_segment};
use super::codestream::{Area, Codestream, Component, Style, TileCoding, TileData, Volume};
use super::wavelet::{Sample, combine};
use super::{bad, limit, unsupported};
use telchar_syntax::Result;

/// The most precincts and code-blocks in a tile. They need memory before
/// there are data for them.
const MOST_PARTS: u64 = 1 << 22;

/// How often a precinct may be looked at that has nothing more to read.
const MOST_SKIPPED: u64 = 1 << 28;

/// The bits of a packet header (B.10.1).
struct HeaderBits<'a> {
    data: &'a [u8],
    at: usize,
    byte: u8,
    left: u32,
    /// Whether more was read than there is.
    is_over: bool,
}

impl HeaderBits<'_> {
    fn bit(&mut self) -> bool {
        if self.left == 0 {
            self.left = if self.byte == 0xFF { 7 } else { 8 };
            self.byte = self.data.get(self.at).copied().unwrap_or(0);
            self.is_over |= self.at >= self.data.len();
            self.at += 1;
        }
        self.left -= 1;
        self.byte >> self.left & 1 != 0
    }

    fn number(&mut self, bits: u32) -> u64 {
        (0..bits).fold(0, |value, _| value << 1 | u64::from(self.bit()))
    }

    /// Table B.4.
    fn passes(&mut self) -> u32 {
        if !self.bit() {
            return 1;
        }
        if !self.bit() {
            return 2;
        }
        for (bits, first) in [(2, 3), (5, 6)] {
            let value = self.number(bits) as u32;
            if value + 1 < 1 << bits {
                return first + value;
            }
        }
        37 + self.number(7) as u32
    }

    /// Where the header ends: after 0xFF, there is one more byte.
    fn end(&self) -> usize {
        self.at + usize::from(self.byte == 0xFF)
    }
}

/// A tag tree (B.10.2).
struct TagTree {
    /// Width and first node of each level, beginning with the leaves.
    levels: Vec<(usize, usize)>,
    /// What the value is at least, and whether it is known.
    nodes: Vec<(u32, bool)>,
}

impl TagTree {
    fn new(width: usize, height: usize) -> Self {
        let (mut levels, mut count) = (Vec::new(), 0);
        let (mut w, mut h) = (width, height);
        loop {
            levels.push((w, count));
            count += w * h;
            if w * h <= 1 {
                break;
            }
            (w, h) = (w.div_ceil(2), h.div_ceil(2));
        }
        Self { levels, nodes: vec![(0, false); count] }
    }

    /// Whether the value of a leaf is less than `threshold`.
    fn is_below(&mut self, bits: &mut HeaderBits<'_>, (x, y): (usize, usize), threshold: u32) -> bool {
        let mut least = 0;
        let mut is_known = false;
        for (level, (width, first)) in self.levels.iter().enumerate().rev() {
            let node = &mut self.nodes[first + (y >> level) * width + (x >> level)];
            node.0 = node.0.max(least);
            while !node.1 && node.0 < threshold {
                if bits.bit() {
                    node.1 = true;
                } else {
                    node.0 += 1;
                }
            }
            (least, is_known) = *node;
        }
        is_known && least < threshold
    }
}

/// A sub-band of a resolution level.
struct SubBand {
    kind: Band,
    /// Where its coefficients are in the plane of the component.
    offset: (usize, usize),
    area: Area,
    /// The number of bit-planes, Mb (E-2), with those for regions of interest.
    planes: u32,
    step: f32,
}

#[derive(Default)]
struct Block {
    /// The first coefficient in the plane, and the size.
    place: (usize, usize),
    size: (usize, usize),
    zero_planes: u32,
    length_bits: u32,
    /// The passes so far, and how many more the last segment can have.
    passes: u32,
    open: u32,
    segments: Segments,
}

/// The code-blocks of a sub-band in a precinct.
struct Grid {
    width: usize,
    blocks: Vec<Block>,
    included: TagTree,
    zero_planes: TagTree,
}

struct Precinct {
    /// One for each sub-band of the resolution level.
    grids: Vec<Grid>,
    next_layer: u16,
}

struct Resolution {
    area: Area,
    bands: Vec<SubBand>,
    precincts: Vec<Precinct>,
}

/// Where a precinct is in the progression (B.12.1).
#[derive(Clone, Copy)]
struct Place {
    component: u16,
    resolution: u8,
    precinct: u32,
    x: u32,
    y: u32,
}

/// The structure of a tile.
struct Layout {
    components: Vec<Vec<Resolution>>,
    places: Vec<Place>,
}

/// Divides the component with the samples `area` (B.5 to B.7).
fn resolutions(area: Area, bits: u8, tile: &TileCoding, parts: &mut u64) -> Result<Vec<Resolution>> {
    let coding = &tile.coding;
    // Coordinates in a sub-band (B-15); `high` is 1 for the high-pass filter.
    let reduced = |v: u32, level: u8, high: u32| -> u32 {
        let size = 1u64 << level;
        u64::from(v).saturating_sub(size / 2 * u64::from(high)).div_ceil(size) as u32
    };
    let sub_band = |level: u8, (across, down): (u32, u32)| Area {
        x0: reduced(area.x0, level, across),
        y0: reduced(area.y0, level, down),
        x1: reduced(area.x1, level, across),
        y1: reduced(area.y1, level, down),
    };
    let mut all: Vec<Resolution> = Vec::new();
    for r in 0..=coding.levels {
        let own = sub_band(coding.levels - r, (0, 0));
        let level = if r == 0 { coding.levels } else { coding.levels - r + 1 };
        let kinds: &[(Band, (u32, u32))] = match r {
            0 => &[(Band::LowLow, (0, 0))],
            _ => &[(Band::HighLow, (1, 0)), (Band::LowHigh, (0, 1)), (Band::HighHigh, (1, 1))],
        };
        let lower = all.last().map_or(Area::default(), |r| r.area);
        let mut bands = Vec::new();
        for (i, &(kind, high)) in kinds.iter().enumerate() {
            let index = if r == 0 { 0 } else { 3 * usize::from(r) - 2 + i };
            let area = sub_band(level, high);
            if area.is_empty() {
                // It also needs no quantization.
                bands.push(SubBand { kind, offset: (0, 0), area, planes: 0, step: 1.0 });
                continue;
            }
            let (exponent, mantissa) = tile.quantization.step(index)?;
            let planes = (u32::from(tile.quantization.guard) + u32::from(exponent)).saturating_sub(1);
            if planes > 31 {
                return Err(unsupported("JPEG 2000 coefficients with more than 31 bits are not supported"));
            }
            // E-3, E-4 and Table E.1.
            let range = i32::from(bits) + high.0 as i32 + high.1 as i32;
            let step = 2f32.powi(range - i32::from(exponent)) * (1.0 + f32::from(mantissa) / 2048.0);
            bands.push(SubBand {
                kind,
                offset: ((high.0 * lower.width()) as usize, (high.1 * lower.height()) as usize),
                area,
                planes: planes + u32::from(tile.shift),
                step,
            });
        }
        all.push(Resolution { area: own, bands, precincts: Vec::new() });
        *parts += 1;
    }
    // The plane has as many columns as the component.
    let stride = area.width() as usize;
    for (r, resolution) in all.iter_mut().enumerate() {
        let own = resolution.area;
        if own.is_empty() {
            continue;
        }
        let size = coding.precinct(r as u8);
        // In the sub-bands, a precinct has half the size, except for the first.
        let half = u8::from(r > 0);
        let block = (coding.block.0.min(size.0 - half), coding.block.1.min(size.1 - half));
        let last = ((own.x1 - 1) >> size.0, (own.y1 - 1) >> size.1);
        let first = (own.x0 >> size.0, own.y0 >> size.1);
        *parts += u64::from(last.0 - first.0 + 1) * u64::from(last.1 - first.1 + 1);
        check_parts(*parts)?;
        for py in first.1..=last.1 {
            for px in first.0..=last.0 {
                let mut grids = Vec::with_capacity(resolution.bands.len());
                for band in &resolution.bands {
                    let edge = |n: u32, size: u8| u32::try_from(u64::from(n) << (size - half)).unwrap_or(u32::MAX);
                    let precinct = Area {
                        x0: edge(px, size.0),
                        y0: edge(py, size.1),
                        x1: edge(px + 1, size.0),
                        y1: edge(py + 1, size.1),
                    };
                    grids.push(grid(band, &precinct.intersection(&band.area), block, stride, parts)?);
                }
                resolution.precincts.push(Precinct { grids, next_layer: 0 });
            }
        }
    }
    Ok(all)
}

fn check_parts(parts: u64) -> Result<()> {
    if parts > MOST_PARTS {
        return Err(limit("a JPEG 2000 tile has too many precincts and code-blocks"));
    }
    Ok(())
}

/// The code-blocks in the part `area` of a sub-band.
fn grid(band: &SubBand, area: &Area, block: (u8, u8), stride: usize, parts: &mut u64) -> Result<Grid> {
    if area.is_empty() {
        let tree = || TagTree { levels: Vec::new(), nodes: Vec::new() };
        return Ok(Grid { width: 1, blocks: Vec::new(), included: tree(), zero_planes: tree() });
    }
    let first = (area.x0 >> block.0, area.y0 >> block.1);
    let last = ((area.x1 - 1) >> block.0, (area.y1 - 1) >> block.1);
    let (width, height) = (last.0 - first.0 + 1, last.1 - first.1 + 1);
    *parts += u64::from(width) * u64::from(height);
    check_parts(*parts)?;
    let mut blocks = Vec::with_capacity(width as usize * height as usize);
    for by in first.1..=last.1 {
        for bx in first.0..=last.0 {
            let edge = |n: u32, size: u8| u32::try_from(u64::from(n) << size).unwrap_or(u32::MAX);
            let own = Area {
                x0: edge(bx, block.0),
                y0: edge(by, block.1),
                x1: edge(bx + 1, block.0),
                y1: edge(by + 1, block.1),
            }
            .intersection(area);
            let x = (own.x0 - band.area.x0) as usize + band.offset.0;
            let y = (own.y0 - band.area.y0) as usize + band.offset.1;
            debug_assert!(x < stride);
            blocks.push(Block {
                place: (x, y),
                size: (own.width() as usize, own.height() as usize),
                length_bits: 3,
                ..Block::default()
            });
        }
    }
    let (width, height) = (width as usize, height as usize);
    Ok(Grid { width, blocks, included: TagTree::new(width, height), zero_planes: TagTree::new(width, height) })
}

impl Layout {
    fn new(components: &[Component], tile: &TileData) -> Result<Self> {
        let mut layout = Self { components: Vec::new(), places: Vec::new() };
        let mut parts = 0;
        for (c, (component, coding)) in components.iter().zip(&tile.components).enumerate() {
            let area = tile.area.divided(component.dx, component.dy);
            if area.is_empty() {
                layout.components.push(Vec::new());
                continue;
            }
            let all = resolutions(area, component.bits, coding, &mut parts)?;
            for (r, resolution) in all.iter().enumerate() {
                if resolution.precincts.is_empty() {
                    continue;
                }
                let size = coding.coding.precinct(r as u8);
                let level = usize::from(coding.coding.levels) - r;
                let first = (resolution.area.x0 >> size.0, resolution.area.y0 >> size.1);
                let across = ((resolution.area.x1 - 1) >> size.0) - first.0 + 1;
                // The first precinct can begin before the tile; its position
                // is the edge of the tile then.
                let position = |n: u32, size: u8, distance: u32, edge: u32| {
                    let value = (u64::from(n) << size << level).saturating_mul(u64::from(distance));
                    u32::try_from(value).unwrap_or(u32::MAX).max(edge)
                };
                for precinct in 0..resolution.precincts.len() as u32 {
                    layout.places.push(Place {
                        component: c as u16,
                        resolution: r as u8,
                        precinct,
                        x: position(first.0 + precinct % across, size.0, component.dx, tile.area.x0),
                        y: position(first.1 + precinct / across, size.1, component.dy, tile.area.y0),
                    });
                }
            }
            layout.components.push(all);
        }
        Ok(layout)
    }
}

/// Reads the packets of a tile.
struct Packets<'a> {
    data: &'a [u8],
    at: usize,
    headers: Option<(&'a [u8], usize)>,
    layout: &'a mut Layout,
    codings: &'a [TileCoding],
    skipped: u64,
}

impl Packets<'_> {
    /// Counts places that are examined without reading a packet.
    fn skip(&mut self, places: u64) -> Result<()> {
        self.skipped += places;
        if self.skipped > MOST_SKIPPED {
            return Err(limit("the progression of a JPEG 2000 tile is too complicated"));
        }
        Ok(())
    }

    /// Reads a part of the progression. The result is whether there can be
    /// more data: the last packets may be missing (B.11).
    fn volume(&mut self, volume: &Volume, style: Style) -> Result<bool> {
        let layers = volume.layers.min(style.layers);
        let next = |layout: &Layout, p: &Place| {
            let resolution = &layout.components[usize::from(p.component)][usize::from(p.resolution)];
            resolution.precincts[p.precinct as usize].next_layer
        };
        // Each of many changes of the progression examines all places.
        self.skip(self.layout.places.len() as u64)?;
        let is_part = |p: &&Place| {
            (volume.resolutions.0..volume.resolutions.1).contains(&p.resolution)
                && (volume.components.0..volume.components.1).contains(&p.component)
                && next(self.layout, p) < layers
        };
        let mut places: Vec<Place> = self.layout.places.iter().filter(is_part).copied().collect();
        places.sort_by_key(|p| {
            let (c, r) = (u32::from(p.component), u32::from(p.resolution));
            match volume.order {
                0 | 1 => [r, c, 0, 0, p.precinct],
                2 => [r, p.y, p.x, c, p.precinct],
                3 => [p.y, p.x, c, r, p.precinct],
                _ => [c, p.y, p.x, r, p.precinct],
            }
        });
        // For which precincts each layer is read before the next layer.
        let groups: Vec<&[Place]> = match volume.order {
            0 => vec![places.as_slice()],
            1 => places.chunk_by(|a, b| a.resolution == b.resolution).collect(),
            _ => places.chunks(1).collect(),
        };
        for group in groups {
            let first = group.iter().map(|p| next(self.layout, p)).min().unwrap_or(0);
            for layer in first..layers {
                for place in group {
                    if next(self.layout, place) != layer {
                        self.skip(1)?;
                    } else if !self.packet(place, layer)? {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    /// Reads a packet (B.9, B.10). The result is false if the data end.
    fn packet(&mut self, place: &Place, layer: u16) -> Result<bool> {
        // Neither the header nor data of code-blocks can begin with markers.
        if self.data[self.at..].starts_with(&[0xFF, 0x91]) {
            self.at = (self.at + 6).min(self.data.len());
        }
        let (data, at) = self.headers.unwrap_or((self.data, self.at));
        if at >= data.len() {
            return Ok(false);
        }
        let mut bits = HeaderBits { data, at, byte: 0, left: 0, is_over: false };
        let style = self.codings[usize::from(place.component)].coding.passes;
        let resolution = &mut self.layout.components[usize::from(place.component)][usize::from(place.resolution)];
        let precinct = &mut resolution.precincts[place.precinct as usize];
        precinct.next_layer = layer + 1;
        // Grid, block, passes, bytes, and whether a new segment begins.
        let mut pieces: Vec<(usize, usize, u32, u64, bool)> = Vec::new();
        if bits.bit() {
            for (g, grid) in precinct.grids.iter_mut().enumerate() {
                for (b, block) in grid.blocks.iter_mut().enumerate() {
                    let leaf = (b % grid.width, b / grid.width);
                    let is_first = block.passes == 0;
                    let is_included = match is_first {
                        true => grid.included.is_below(&mut bits, leaf, u32::from(layer) + 1),
                        false => bits.bit(),
                    };
                    if bits.is_over {
                        return Ok(false);
                    }
                    if !is_included {
                        continue;
                    }
                    if is_first {
                        while !grid.zero_planes.is_below(&mut bits, leaf, block.zero_planes + 1) {
                            block.zero_planes += 1;
                            if bits.is_over {
                                return Ok(false);
                            }
                            if block.zero_planes > 300 {
                                return Err(bad("a code-block has too many bit-planes"));
                            }
                        }
                    }
                    let mut passes = bits.passes();
                    while bits.bit() {
                        block.length_bits += 1;
                        if block.length_bits > 32 {
                            return Err(bad("the length of a code-block is not valid"));
                        }
                    }
                    while passes > 0 {
                        let is_new = block.open == 0;
                        if is_new {
                            block.open = passes_in_segment(style, block.passes);
                        }
                        let count = passes.min(block.open);
                        let length = bits.number(block.length_bits + count.ilog2());
                        pieces.push((g, b, count, length, is_new));
                        block.open -= count;
                        block.passes += count;
                        passes -= count;
                    }
                }
            }
        }
        if bits.is_over {
            return Ok(false);
        }
        let mut end = bits.end();
        if data.get(end..).is_some_and(|rest| rest.starts_with(&[0xFF, 0x92])) {
            end += 2;
        }
        match &mut self.headers {
            Some((_, at)) => *at = end,
            None => self.at = end.min(self.data.len()),
        }
        for (g, b, passes, length, is_new) in pieces {
            let length = usize::try_from(length).unwrap_or(usize::MAX);
            let Some(part) = self.data[self.at..].get(..length) else {
                return Ok(false);
            };
            self.at += length;
            let segments = &mut precinct.grids[g].blocks[b].segments;
            segments.data.extend_from_slice(part);
            match segments.parts.last_mut() {
                Some(last) if !is_new => *last = (last.0 + passes, last.1 + length),
                _ => segments.parts.push((passes, length)),
            }
        }
        Ok(true)
    }
}

/// The samples of a component in a tile.
enum Plane {
    Whole(Vec<i32>),
    Real(Vec<f32>),
}

/// Decodes the code-blocks and combines the sub-bands.
fn plane<T: Sample>(resolutions: &[Resolution], coding: &TileCoding, decoder: &mut BlockDecoder) -> Result<Vec<T>> {
    let area = resolutions.last().map_or(Area::default(), |r| r.area);
    let stride = area.width() as usize;
    let mut plane = vec![T::default(); stride * area.height() as usize];
    for resolution in resolutions {
        for precinct in &resolution.precincts {
            for (grid, band) in precinct.grids.iter().zip(&resolution.bands) {
                for block in grid.blocks.iter().filter(|b| !b.segments.parts.is_empty()) {
                    let planes = (band.planes.checked_sub(block.zero_planes))
                        .ok_or_else(|| bad("a code-block has too many bit-planes"))?;
                    let (magnitudes, negative) =
                        decoder.decode(block.size, band.kind, coding.coding.passes, planes, &block.segments)?;
                    let rows = magnitudes.chunks(block.size.0).zip(negative.chunks(block.size.0));
                    for (y, (magnitudes, negative)) in rows.enumerate() {
                        let start = (block.place.1 + y) * stride + block.place.0;
                        for ((to, &magnitude), &negative) in plane[start..].iter_mut().zip(magnitudes).zip(negative) {
                            // H.1: what is above the bit-planes of the
                            // background belongs to the region of interest.
                            let is_shifted = coding.shift > 0 && magnitude >> 1 >> coding.shift != 0;
                            let magnitude = if is_shifted { magnitude >> coding.shift | 1 } else { magnitude };
                            *to = T::new(magnitude, negative, band.step);
                        }
                    }
                }
            }
        }
        // The lower resolution levels are the sub-band LL of this one.
        if !std::ptr::eq(resolution, &resolutions[0]) {
            let area = resolution.area;
            let size = (area.width() as usize, area.height() as usize);
            combine(&mut plane, stride, size, (area.x0 % 2 == 1, area.y0 % 2 == 1));
        }
    }
    Ok(plane)
}

/// Decodes a tile. The results are the areas of the components in this tile
/// with their samples.
pub(super) fn decode_tile(stream: &Codestream<'_>, index: u32) -> Result<Vec<(Area, Vec<i32>)>> {
    let tile = stream.tile(index)?;
    let components = &stream.size.components;
    let mut layout = Layout::new(components, &tile)?;
    let headers = tile.packet_headers.as_deref().map(|h| (h, 0));
    let (data, codings) = (tile.data.as_slice(), tile.components.as_slice());
    let mut packets = Packets { data, at: 0, headers, layout: &mut layout, codings, skipped: 0 };
    for volume in &tile.volumes {
        if !packets.volume(volume, tile.style)? {
            break;
        }
    }
    let mut decoder = BlockDecoder::default();
    let mut planes = Vec::with_capacity(components.len());
    for (resolutions, coding) in layout.components.iter().zip(&tile.components) {
        planes.push(match coding.coding.reversible {
            true => Plane::Whole(plane(resolutions, coding, &mut decoder)?),
            false => Plane::Real(plane(resolutions, coding, &mut decoder)?),
        });
    }
    if tile.style.transform {
        let [first, second, third, ..] = planes.as_mut_slice() else {
            return Err(bad("the component transformation needs three components"));
        };
        match (first, second, third) {
            (Plane::Whole(y), Plane::Whole(u), Plane::Whole(v)) if y.len() == u.len() && y.len() == v.len() => {
                // G.2.2.
                for ((y, u), v) in y.iter_mut().zip(u).zip(v) {
                    let green = y.wrapping_sub(u.wrapping_add(*v) >> 2);
                    (*y, *u, *v) = (v.wrapping_add(green), green, u.wrapping_add(green));
                }
            }
            (Plane::Real(y), Plane::Real(b), Plane::Real(r)) if y.len() == b.len() && y.len() == r.len() => {
                // G.3.2.
                for ((y, b), r) in y.iter_mut().zip(b).zip(r) {
                    let (luma, blue, red) = (*y, *b, *r);
                    *y = luma + 1.402 * red;
                    *b = luma - 0.34413 * blue - 0.71414 * red;
                    *r = luma + 1.772 * blue;
                }
            }
            _ => return Err(bad("the component transformation needs three equal components")),
        }
    }
    let mut results = Vec::with_capacity(components.len());
    for (plane, component) in planes.into_iter().zip(components) {
        // G.1.2. Values out of range come from quantization.
        let half = 1i64 << (component.bits - 1);
        let (shift, least) = if component.signed { (0, -half) } else { (half, 0) };
        let finish = |v: i64| (v + shift).clamp(least, least + 2 * half - 1) as i32;
        let samples = match plane {
            Plane::Whole(values) => values.into_iter().map(|v| finish(v.into())).collect(),
            Plane::Real(values) => values.into_iter().map(|v| finish(v.round() as i64)).collect(),
        };
        results.push((tile.area.divided(component.dx, component.dy), samples));
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of B.10.8, Table B.5: a grid of 3 x 2 code-blocks in two
    /// layers. Only the first header of the sub-band is checked.
    #[test]
    fn tag_trees() {
        // The bits of both layers, without what does not belong to the trees.
        let bits: Vec<bool> = "11100011110100010011100011".bytes().map(|b| b == b'1').collect();
        let bytes: Vec<u8> =
            bits.chunks(8).map(|c| c.iter().enumerate().fold(0, |v, (i, b)| v | u8::from(*b) << (7 - i))).collect();
        let mut bits = HeaderBits { data: &bytes, at: 0, byte: 0, left: 0, is_over: false };
        let (mut included, mut zeros) = (TagTree::new(3, 2), TagTree::new(3, 2));
        let mut value = |bits: &mut HeaderBits<'_>, leaf| (0..).find(|v| zeros.is_below(bits, leaf, v + 1)).unwrap();
        assert!(included.is_below(&mut bits, (0, 0), 1));
        assert_eq!(value(&mut bits, (0, 0)), 3);
        assert!(included.is_below(&mut bits, (1, 0), 1));
        assert_eq!(value(&mut bits, (1, 0)), 4);
        for leaf in [(2, 0), (0, 1), (1, 1), (2, 1)] {
            assert!(!included.is_below(&mut bits, leaf, 1));
        }
        assert!(!included.is_below(&mut bits, (2, 0), 2));
        assert!(!included.is_below(&mut bits, (0, 1), 2));
        assert!(included.is_below(&mut bits, (1, 1), 2));
        assert_eq!(value(&mut bits, (1, 1)), 3);
        assert!(included.is_below(&mut bits, (2, 1), 2));
        assert_eq!(value(&mut bits, (2, 1)), 6);
    }

    #[test]
    fn numbers_of_passes() {
        let passes = |data: &[u8]| HeaderBits { data, at: 0, byte: 0, left: 0, is_over: false }.passes();
        assert_eq!(passes(&[0x00]), 1);
        assert_eq!(passes(&[0x80]), 2);
        assert_eq!(passes(&[0b1100_0000]), 3);
        assert_eq!(passes(&[0b1110_0000]), 5);
        assert_eq!(passes(&[0b1111_0000, 0]), 6);
        assert_eq!(passes(&[0b1111_1111, 0b0000_0000]), 36);
        // After 0xFF, a bit is skipped.
        assert_eq!(passes(&[0b1111_1111, 0b0111_1111, 0x80]), 164);
    }
}
