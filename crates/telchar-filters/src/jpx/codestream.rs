//! The codestream: markers, the main header and the headers of the tile-parts
//! (T.800, Annex A).

use super::{Reader, bad, unsupported};
use std::collections::BTreeMap;
use telchar_syntax::Result;

/// The first two markers of every codestream.
pub(super) const START: [u8; 4] = [0xFF, 0x4F, 0xFF, 0x51];

const SOC: u16 = 0xFF4F;
const SIZ: u16 = 0xFF51;
const COD: u16 = 0xFF52;
const COC: u16 = 0xFF53;
const QCD: u16 = 0xFF5C;
const QCC: u16 = 0xFF5D;
const RGN: u16 = 0xFF5E;
const POC: u16 = 0xFF5F;
const PPM: u16 = 0xFF60;
const PPT: u16 = 0xFF61;
const SOT: u16 = 0xFF90;
const SOD: u16 = 0xFF93;
const EOC: u16 = 0xFFD9;

/// The most bits that a sample can have here: as many as fit in an `i32`.
const MOST_BITS: u8 = 31;

/// A component: its samples are at multiples of `dx` and `dy` in the grid.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Component {
    pub(super) bits: u8,
    pub(super) signed: bool,
    pub(super) dx: u32,
    pub(super) dy: u32,
}

/// A rectangle; `x1` and `y1` are outside.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Area {
    pub(super) x0: u32,
    pub(super) y0: u32,
    pub(super) x1: u32,
    pub(super) y1: u32,
}

impl Area {
    pub(super) fn width(&self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    pub(super) fn height(&self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    /// The number of samples.
    pub(super) fn len(&self) -> u64 {
        u64::from(self.width()) * u64::from(self.height())
    }

    /// The samples at multiples of `dx` and `dy` (B-1, B-12).
    pub(super) fn divided(&self, dx: u32, dy: u32) -> Self {
        Self { x0: self.x0.div_ceil(dx), y0: self.y0.div_ceil(dy), x1: self.x1.div_ceil(dx), y1: self.y1.div_ceil(dy) }
    }

    pub(super) fn intersection(&self, other: &Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }
}

/// Image, tiles and components on the reference grid (A.5.1).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Size {
    pub(super) image: Area,
    /// The position of the first tile, and the size of all.
    tile: (u32, u32),
    tile_size: (u32, u32),
    pub(super) components: Vec<Component>,
}

impl Size {
    fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader(data);
        // Rsiz: the two highest bits announce extensions (Table A.10, NOTE 1).
        if r.u16()? & 0x8000 != 0 {
            return Err(unsupported("JPEG 2000 codestreams with extensions of ITU-T T.801 are not supported"));
        }
        let (x1, y1, x0, y0) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        let tile_size = (r.u32()?, r.u32()?);
        let tile = (r.u32()?, r.u32()?);
        let count = r.u16()?;
        if count == 0 || count > 16384 {
            return Err(bad("the number of components shall be 1 to 16384"));
        }
        let mut components = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let (depth, dx, dy) = (r.u8()?, r.u8()?, r.u8()?);
            let bits = (depth & 0x7F) + 1;
            if bits > 38 || dx == 0 || dy == 0 {
                return Err(bad("a component has an invalid depth or distance of samples"));
            }
            if bits > MOST_BITS {
                return Err(unsupported("JPEG 2000 samples with more than 31 bits are not supported"));
            }
            components.push(Component { bits, signed: depth & 0x80 != 0, dx: dx.into(), dy: dy.into() });
        }
        let after = |start: u32, size: u32, image: u32| u64::from(start) + u64::from(size) > u64::from(image);
        let valid = x0 < x1
            && y0 < y1
            && tile.0 <= x0
            && tile.1 <= y0
            && after(tile.0, tile_size.0, x0)
            && after(tile.1, tile_size.1, y0);
        if !valid {
            return Err(bad("the sizes of the image and of the tiles contradict each other"));
        }
        let size = Self { image: Area { x0, y0, x1, y1 }, tile, tile_size, components };
        let (across, down) = size.tiles();
        if u64::from(across) * u64::from(down) > 65535 {
            return Err(bad("there are more than 65535 tiles"));
        }
        Ok(size)
    }

    /// How many tiles there are across and down (B-5).
    fn tiles(&self) -> (u32, u32) {
        (
            (self.image.x1 - self.tile.0).div_ceil(self.tile_size.0),
            (self.image.y1 - self.tile.1).div_ceil(self.tile_size.1),
        )
    }

    pub(super) fn tile_count(&self) -> u32 {
        let (across, down) = self.tiles();
        across * down
    }

    /// The part of the image in a tile (B-7 to B-10).
    pub(super) fn tile_area(&self, index: u32) -> Area {
        let across = self.tiles().0;
        let edge = |start: u32, size: u32, n: u32| {
            u32::try_from(u64::from(start) + u64::from(size) * u64::from(n)).unwrap_or(u32::MAX)
        };
        let (p, q) = (index % across, index / across);
        Area {
            x0: edge(self.tile.0, self.tile_size.0, p),
            y0: edge(self.tile.1, self.tile_size.1, q),
            x1: edge(self.tile.0, self.tile_size.0, p + 1),
            y1: edge(self.tile.1, self.tile_size.1, q + 1),
        }
        .intersection(&self.image)
    }
}

/// What the marker segment COD says about all components (Table A.14).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Style {
    pub(super) order: u8,
    pub(super) layers: u16,
    pub(super) transform: bool,
}

/// How a component is coded (Table A.15).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Coding {
    pub(super) levels: u8,
    /// The exponents of the size of the code-blocks.
    pub(super) block: (u8, u8),
    /// Table A.19.
    pub(super) passes: u8,
    pub(super) reversible: bool,
    /// The exponents of the size of the precincts of each resolution level.
    precincts: Vec<u8>,
}

impl Coding {
    fn parse(r: &mut Reader<'_>, has_precincts: bool) -> Result<Self> {
        let levels = r.u8()?;
        let (width, height) = (r.u8()? & 15, r.u8()? & 15);
        let passes = r.u8()?;
        let transform = r.u8()?;
        if levels > 32 {
            return Err(bad("there are more than 32 decomposition levels"));
        }
        if width > 8 || height > 8 || width + height > 8 {
            return Err(bad("the size of the code-blocks is not valid"));
        }
        if passes & 0xC0 != 0 {
            return Err(unsupported("code-blocks of other Recommendations, such as ITU-T T.814, are not supported"));
        }
        if transform > 1 {
            return Err(bad("unknown wavelet transformation"));
        }
        let precincts = if has_precincts { r.take(usize::from(levels) + 1)?.to_vec() } else { Vec::new() };
        if precincts.iter().skip(1).any(|p| p & 15 == 0 || p >> 4 == 0) {
            return Err(bad("a precinct is too small for its resolution level"));
        }
        Ok(Self { levels, block: (width + 2, height + 2), passes, reversible: transform == 1, precincts })
    }

    pub(super) fn precinct(&self, resolution: u8) -> (u8, u8) {
        self.precincts.get(usize::from(resolution)).map_or((15, 15), |p| (p & 15, p >> 4))
    }
}

/// Quantization (A.6.4): the exponent and the mantissa of each sub-band.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Quantization {
    pub(super) guard: u8,
    /// Whether the first step applies to all sub-bands (E-5).
    derived: bool,
    steps: Vec<(u8, u16)>,
}

impl Quantization {
    /// The sub-bands of a component with 32 decomposition levels.
    const MOST_STEPS: usize = 3 * 32 + 1;

    fn parse(r: &mut Reader<'_>) -> Result<Self> {
        let style = r.u8()?;
        let steps: Vec<(u8, u16)> = match style & 31 {
            0 => r.rest().iter().take(Self::MOST_STEPS).map(|b| (b >> 3, 0)).collect(),
            1 | 2 => {
                let values = r.rest().as_chunks::<2>().0.iter().take(Self::MOST_STEPS).map(|b| u16::from_be_bytes(*b));
                values.map(|v| ((v >> 11) as u8, v & 0x7FF)).collect()
            }
            _ => return Err(bad("unknown style of quantization")),
        };
        if steps.is_empty() {
            return Err(bad("the quantization has no values"));
        }
        Ok(Self { guard: style >> 5, derived: style & 31 == 1, steps })
    }

    /// Exponent and mantissa of sub-band `index`, in the order of F.3.1.
    pub(super) fn step(&self, index: usize) -> Result<(u8, u16)> {
        if !self.derived {
            return self.steps.get(index).copied().ok_or_else(|| bad("a sub-band has no quantization"));
        }
        // The sub-bands of the highest level have the same exponent as the
        // first one, and those of each following level have one less.
        let (exponent, mantissa) = self.steps[0];
        let less = u8::try_from(index.saturating_sub(1) / 3).unwrap_or(u8::MAX);
        let exponent =
            exponent.checked_sub(less).ok_or_else(|| bad("the exponent of the quantization is too small"))?;
        Ok((exponent, mantissa))
    }
}

/// A part of the progression (A.6.6): all packets up to these limits that were
/// not there before.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Volume {
    pub(super) order: u8,
    pub(super) resolutions: (u8, u8),
    pub(super) components: (u16, u16),
    pub(super) layers: u16,
}

/// The marker segments of the main header or of a tile.
#[derive(Debug, Clone, Default)]
struct Header {
    style: Option<(Style, Coding)>,
    coding: BTreeMap<u16, Coding>,
    quantization: Option<Quantization>,
    quantizations: BTreeMap<u16, Quantization>,
    regions: BTreeMap<u16, u8>,
    volumes: Vec<Volume>,
}

impl Header {
    /// Reads a marker segment that is allowed in both kinds of headers.
    fn read(&mut self, marker: u16, data: &[u8], components: usize) -> Result<()> {
        let mut r = Reader(data);
        let index = |r: &mut Reader<'_>| -> Result<u16> {
            let index = if components < 257 { r.u8()?.into() } else { r.u16()? };
            if usize::from(index) >= components {
                return Err(bad("a marker segment is for a component that does not exist"));
            }
            Ok(index)
        };
        match marker {
            COD => {
                let flags = r.u8()?;
                let (order, layers, transform) = (r.u8()?, r.u16()?, r.u8()?);
                if order > 4 || layers == 0 || transform > 1 {
                    return Err(bad("the coding style has an invalid value"));
                }
                let coding = Coding::parse(&mut r, flags & 1 != 0)?;
                self.style = Some((Style { order, layers, transform: transform == 1 }, coding));
            }
            COC => {
                let component = index(&mut r)?;
                let flags = r.u8()?;
                self.coding.insert(component, Coding::parse(&mut r, flags & 1 != 0)?);
            }
            QCD => self.quantization = Some(Quantization::parse(&mut r)?),
            QCC => {
                let component = index(&mut r)?;
                self.quantizations.insert(component, Quantization::parse(&mut r)?);
            }
            RGN => {
                let component = index(&mut r)?;
                if r.u8()? != 0 {
                    return Err(bad("unknown style of a region of interest"));
                }
                self.regions.insert(component, r.u8()?);
            }
            POC => {
                let short = components < 257;
                while !r.rest().is_empty() {
                    let first = r.u8()?;
                    let component = if short { r.u8()?.into() } else { r.u16()? };
                    let layers = r.u16()?;
                    let last = r.u8()?;
                    let end = if short { r.u8()?.into() } else { r.u16()? };
                    // Zero stands for 256 or 16384: for all of them.
                    let end = if end == 0 { u16::MAX } else { end };
                    let order = r.u8()?;
                    if order > 4 || last <= first || end <= component {
                        return Err(bad("the progression order change has an invalid value"));
                    }
                    let (resolutions, components) = ((first, last), (component, end));
                    self.volumes.push(Volume { order, resolutions, components, layers });
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// The data of a tile from all of its tile-parts.
#[derive(Debug, Clone, Default)]
struct Tile<'a> {
    header: Header,
    data: Vec<&'a [u8]>,
    /// The packet headers, if they are not among the data.
    packet_headers: Option<Vec<u8>>,
    parts: u32,
}

/// Everything that is needed to decode a tile.
#[derive(Debug)]
pub(super) struct TileData {
    pub(super) area: Area,
    pub(super) style: Style,
    pub(super) components: Vec<TileCoding>,
    pub(super) volumes: Vec<Volume>,
    pub(super) data: Vec<u8>,
    pub(super) packet_headers: Option<Vec<u8>>,
}

/// How a component is coded in a tile.
#[derive(Debug, Clone)]
pub(super) struct TileCoding {
    pub(super) coding: Coding,
    pub(super) quantization: Quantization,
    /// By how many bit-planes a region of interest is shifted (Annex H).
    pub(super) shift: u8,
}

#[derive(Debug)]
pub(super) struct Codestream<'a> {
    pub(super) size: Size,
    main: Header,
    tiles: BTreeMap<u32, Tile<'a>>,
}

impl<'a> Codestream<'a> {
    pub(super) fn parse(data: &'a [u8]) -> Result<Self> {
        let mut r = Reader(data);
        if r.u16()? != SOC || r.u16()? != SIZ {
            return Err(bad("the codestream does not start with SOC and SIZ"));
        }
        let size = Size::parse(r.segment()?)?;
        let count = size.components.len();
        let mut main = Header::default();
        let mut packed = BTreeMap::new();
        let mut marker = r.u16()?;
        while marker != SOT {
            match marker {
                0xFF30..=0xFF3F => {}
                SOD | EOC | PPT => return Err(bad("a marker is not allowed in the main header")),
                PPM => {
                    let (index, part) = r.segment()?.split_first().ok_or_else(|| bad("an empty marker segment"))?;
                    packed.insert(*index, part);
                }
                0xFF00.. => main.read(marker, r.segment()?, count)?,
                _ => return Err(bad("the main header has an invalid marker")),
            }
            marker = r.u16()?;
        }
        if main.style.is_none() || main.quantization.is_none() {
            return Err(bad("the main header needs the marker segments COD and QCD"));
        }
        let has_packed = !packed.is_empty();
        let packed: Vec<u8> = packed.into_values().flatten().copied().collect();
        let mut packed = Reader(&packed);

        let mut tiles: BTreeMap<u32, Tile<'a>> = BTreeMap::new();
        while marker == SOT {
            let rest = r.rest();
            let mut head = Reader(r.segment()?);
            let (index, length, part) = (u32::from(head.u16()?), head.u32()?, head.u8()?);
            if index >= size.tile_count() {
                return Err(bad("a tile-part is for a tile that does not exist"));
            }
            // The length counts from the marker. Zero is for all up to EOC.
            let length = match usize::try_from(length) {
                Ok(0) => rest.len() - if rest.ends_with(&EOC.to_be_bytes()) { 2 } else { 0 },
                Ok(length) => length.checked_sub(2).ok_or_else(|| bad("a tile-part has an invalid length"))?,
                Err(_) => return Err(bad("a tile-part has an invalid length")),
            };
            let mut part_data = Reader(rest.get(..length).ok_or_else(|| bad("the data of a tile-part are missing"))?);
            part_data.segment()?;
            r = Reader(&rest[length..]);

            let tile = tiles.entry(index).or_default();
            if tile.parts != u32::from(part) {
                return Err(bad("the tile-parts are not in order"));
            }
            tile.parts += 1;
            let mut headers = BTreeMap::new();
            loop {
                match part_data.u16()? {
                    SOD => break,
                    0xFF30..=0xFF3F => {}
                    PPT => {
                        let segment = part_data.segment()?;
                        let (index, part) = segment.split_first().ok_or_else(|| bad("an empty marker segment"))?;
                        headers.insert(*index, part);
                    }
                    marker @ 0xFF00.. if marker != EOC && marker != SOT => {
                        tile.header.read(marker, part_data.segment()?, count)?;
                    }
                    _ => return Err(bad("the header of a tile-part has an invalid marker")),
                }
            }
            if has_packed {
                let length = usize::try_from(packed.u32()?).unwrap_or(usize::MAX);
                tile.packet_headers.get_or_insert_default().extend_from_slice(packed.take(length)?);
            } else if !headers.is_empty() {
                let all = tile.packet_headers.get_or_insert_default();
                headers.values().for_each(|part| all.extend_from_slice(part));
            }
            tile.data.push(part_data.rest());
            // A missing EOC does no harm.
            marker = if r.rest().is_empty() { EOC } else { r.u16()? };
        }
        if marker != EOC {
            return Err(bad("a tile-part is followed by something else"));
        }
        if tiles.len() < size.tile_count() as usize {
            return Err(bad("the data of a tile are missing"));
        }
        Ok(Self { size, main, tiles })
    }

    /// The data of a tile, with what applies to it: the header of the tile
    /// comes before the main header, and in each of them, what is said about
    /// a component before what is said about all.
    pub(super) fn tile(&self, index: u32) -> Result<TileData> {
        let missing = || bad("the data of a tile are missing");
        let tile = self.tiles.get(&index).ok_or_else(missing)?;
        let (main, own) = (&self.main, &tile.header);
        let (style, _) = own.style.as_ref().or(main.style.as_ref()).ok_or_else(missing)?;
        let mut components = Vec::with_capacity(self.size.components.len());
        for component in 0..self.size.components.len() as u16 {
            let coding = (own.coding.get(&component))
                .or(own.style.as_ref().map(|s| &s.1))
                .or(main.coding.get(&component))
                .or(main.style.as_ref().map(|s| &s.1));
            let quantization = (own.quantizations.get(&component))
                .or(own.quantization.as_ref())
                .or(main.quantizations.get(&component))
                .or(main.quantization.as_ref());
            let shift = own.regions.get(&component).or(main.regions.get(&component));
            components.push(TileCoding {
                coding: coding.ok_or_else(missing)?.clone(),
                quantization: quantization.ok_or_else(missing)?.clone(),
                shift: shift.copied().unwrap_or(0),
            });
        }
        let volumes = if own.volumes.is_empty() { &main.volumes } else { &own.volumes };
        let all = Volume { order: style.order, resolutions: (0, 33), components: (0, u16::MAX), layers: style.layers };
        Ok(TileData {
            area: self.size.tile_area(index),
            style: *style,
            components,
            volumes: if volumes.is_empty() { vec![all] } else { volumes.clone() },
            data: tile.data.concat(),
            packet_headers: tile.packet_headers.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each tile has a copy for every component.
    #[test]
    fn steps_that_no_sub_band_has() {
        for style in [0x40, 0x42] {
            let data = [&[style][..], &[0x48; 60000]].concat();
            let quantization = Quantization::parse(&mut Reader(&data)).unwrap();
            assert_eq!(quantization.steps.len(), 97);
            assert!(quantization.step(96).is_ok() && quantization.step(97).is_err());
        }
    }
}
