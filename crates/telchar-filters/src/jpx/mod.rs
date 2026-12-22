//! JPXDecode (ISO 32000-2 7.4.9): JPEG 2000 images according to ITU-T T.800 |
//! ISO/IEC 15444-1, in the file format JP2 and in what JPX files have in
//! common with it.
//!
//! Clauses and annexes in comments of this module are those of T.800.

mod block;
mod codestream;
mod file;
mod tile;
mod wavelet;

use codestream::{Area, Codestream, Size};
use file::{Headers, Palette};
use std::collections::BTreeMap;
use telchar_syntax::{Error, ErrorKind, Result};

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, message)
}

fn limit(message: &str) -> Error {
    Error::new(ErrorKind::LimitExceeded, message)
}

fn unsupported(message: &str) -> Error {
    Error::unsupported("7.4.9", message)
}

/// Reads big-endian numbers.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a [u8] {
        self.0
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(count).ok_or_else(|| bad("JPEG 2000 data end too early"))?;
        self.0 = rest;
        Ok(part)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(self.take(2)?.iter().fold(0, |v, b| v << 8 | u16::from(*b)))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(self.take(4)?.iter().fold(0, |v, b| v << 8 | u32::from(*b)))
    }

    /// The contents of a marker segment, which begins with its length.
    fn segment(&mut self) -> Result<&'a [u8]> {
        let length = usize::from(self.u16()?).checked_sub(2).ok_or_else(|| bad("a marker segment is too short"))?;
        self.take(length)
    }
}

/// What the samples of a channel are (I.5.3.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum JpxChannelKind {
    /// A colour component; the first one is 0.
    Color(u16),
    /// Opacity.
    Opacity {
        /// Whether the colours are already multiplied with it.
        premultiplied: bool,
        /// Whether it applies to all colour components.
        for_all: bool,
    },
    /// Something else, or unknown.
    Other,
}

/// A channel of an image: a component of the codestream, or a column of the
/// palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpxChannel {
    /// Bits of each sample, 1 to 31.
    pub bits: u8,
    /// Whether the samples can be negative.
    pub signed: bool,
    /// What the samples are.
    pub kind: JpxChannelKind,
}

/// How a file specifies its colour space (I.5.3.3).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum JpxColorSpace {
    /// The number of a colour space: 16 is sRGB, 17 gray with the tone curve of
    /// sRGB, 18 sYCC. Files for PDF may also have 12, CMYK, and others.
    Enumerated(u32),
    /// An ICC profile.
    Icc(Vec<u8>),
    /// A method that is not known here, with its number.
    Other(u8),
}

/// What a JPEG 2000 file says about its image.
#[derive(Debug, Clone, PartialEq)]
pub struct JpxImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The channels, in the order of the file.
    pub channels: Vec<JpxChannel>,
    /// The specifications of the colour space, with the highest precedence and
    /// the best approximation first. A codestream without a file has none.
    pub color_spaces: Vec<JpxColorSpace>,
    /// Whether this is a file. A codestream alone is not allowed in PDF.
    pub is_file: bool,
    size: Size,
    /// The component of each channel, and the column of the palette.
    sources: Vec<(u16, Option<u8>)>,
    palette: Option<Palette>,
}

impl JpxImage {
    /// Whether data begin like a JPEG 2000 file or a codestream.
    #[must_use]
    pub fn is_jpx(data: &[u8]) -> bool {
        data.starts_with(&file::SIGNATURE) || data.starts_with(&codestream::START)
    }

    /// Reads the headers of a file or of a codestream, and checks that the data
    /// of all tiles are there. The samples are not decoded.
    pub fn read(data: &[u8]) -> Result<Self> {
        let (headers, stream) = file::split(data)?;
        Self::new(headers, Codestream::parse(stream)?.size)
    }

    fn new(headers: Headers, size: Size) -> Result<Self> {
        let Headers { is_file, color_spaces, palette, mapping, definitions } = headers;
        let direct = |i: usize| (i as u16, None);
        let sources: Vec<_> =
            if mapping.is_empty() { (0..size.components.len()).map(direct).collect() } else { mapping };
        let mut channels = Vec::with_capacity(sources.len());
        for (component, column) in &sources {
            let component =
                size.components.get(usize::from(*component)).ok_or_else(|| bad("a channel has no component"))?;
            let (bits, signed) = match column {
                None => (component.bits, component.signed),
                Some(column) => palette
                    .as_ref()
                    .and_then(|p| p.columns.get(usize::from(*column)).copied())
                    .ok_or_else(|| bad("a channel has no column in the palette"))?,
            };
            channels.push(JpxChannel { bits, signed, kind: JpxChannelKind::Other });
        }
        let colors = color_spaces.first().and_then(|space| match space {
            JpxColorSpace::Enumerated(16 | 18) => Some(3),
            JpxColorSpace::Enumerated(17) => Some(1),
            JpxColorSpace::Enumerated(12) => Some(4),
            JpxColorSpace::Icc(profile) => match profile.get(16..20) {
                Some(b"GRAY") => Some(1),
                Some(b"CMYK") => Some(4),
                Some(_) => Some(3),
                None => None,
            },
            _ => None,
        });
        if definitions.is_empty() {
            for (i, channel) in channels.iter_mut().enumerate().take(colors.unwrap_or(usize::MAX)) {
                channel.kind = JpxChannelKind::Color(i as u16);
            }
        }
        let count = definitions.iter().filter(|d| d.kind == 0 && (1..0xFFFF).contains(&d.association)).count();
        // How many associations with colours each channel has.
        let mut associations = BTreeMap::new();
        for definition in definitions.iter().filter(|d| (1..0xFFFF).contains(&d.association)) {
            *associations.entry(definition.channel).or_insert(0) += 1;
        }
        for definition in &definitions {
            let own = associations.get(&definition.channel).copied().unwrap_or(0);
            let channel = channels
                .get_mut(usize::from(definition.channel))
                .ok_or_else(|| bad("a channel that does not exist has a definition"))?;
            channel.kind = match (definition.kind, definition.association) {
                (0, 1..=0xFFFE) => JpxChannelKind::Color(definition.association - 1),
                (1 | 2, association) => JpxChannelKind::Opacity {
                    premultiplied: definition.kind == 2,
                    for_all: association == 0 || own >= count,
                },
                _ => JpxChannelKind::Other,
            };
        }
        // I.5.3.1.1: without a common factor, the size is that of the grid.
        let factor = size.components.iter().fold(0, |f, c| gcd(gcd(f, c.dx), c.dy));
        let area = size.image.divided(factor, factor);
        if area.is_empty() {
            return Err(bad("the image is empty"));
        }
        let (width, height) = (area.width(), area.height());
        Ok(Self { width, height, channels, color_spaces, is_file, size, sources, palette })
    }

    /// The same image without its palette: the indices become the only
    /// colour component. Without a palette, nothing changes.
    #[must_use]
    pub fn without_palette(mut self) -> Self {
        if self.palette.take().is_some() {
            let components = self.size.components.iter().enumerate();
            self.sources = components.clone().map(|(i, _)| (i as u16, None)).collect();
            let kind = |i| if i == 0 { JpxChannelKind::Color(0) } else { JpxChannelKind::Other };
            self.channels =
                components.map(|(i, c)| JpxChannel { bits: c.bits, signed: c.signed, kind: kind(i) }).collect();
        }
        self
    }

    /// The numbers of the channels with the colour components, in the order of
    /// the colour space.
    #[must_use]
    pub fn colors(&self) -> Vec<usize> {
        let color = |(i, channel): (usize, &JpxChannel)| match channel.kind {
            JpxChannelKind::Color(color) => Some((color, i)),
            _ => None,
        };
        let mut colors: Vec<_> = self.channels.iter().enumerate().filter_map(color).collect();
        colors.sort_unstable();
        colors.into_iter().map(|(_, i)| i).collect()
    }

    /// The numbers of the channels with opacity.
    #[must_use]
    pub fn opacities(&self) -> Vec<usize> {
        let is_opacity = |i: &usize| matches!(self.channels[*i].kind, JpxChannelKind::Opacity { .. });
        (0..self.channels.len()).filter(is_opacity).collect()
    }

    /// Decodes the samples of the image, which was read from the same `data`.
    /// `max_output` limits their size in bytes, with one or two bytes for each.
    pub fn decode(self, data: &[u8], max_output: usize) -> Result<JpxSamples> {
        let (_, stream) = file::split(data)?;
        let stream = Codestream::parse(stream)?;
        if stream.size != self.size {
            return Err(bad("these are not the data of this image"));
        }
        let components = &self.size.components;
        let bytes = |bits: u8| if bits > 8 { 2 } else { 1 };
        let pixels = u64::from(self.width) * u64::from(self.height);
        let areas: Vec<Area> = components.iter().map(|c| self.size.image.divided(c.dx, c.dy)).collect();
        let coded = components.iter().zip(&areas).map(|(c, area)| area.len().saturating_mul(bytes(c.bits)));
        let total = coded.fold(0, u64::saturating_add);
        let output = self.channels.iter().map(|c| pixels.saturating_mul(bytes(c.bits))).fold(0, u64::saturating_add);
        if total.max(output) > max_output as u64 {
            return Err(limit("the JPEG 2000 image exceeds the size limit"));
        }
        // Each of them takes time, even if the tiles have hardly any pixels.
        if u64::from(self.size.tile_count()) * components.len() as u64 > 1 << 22 {
            return Err(limit("the JPEG 2000 image has too many tiles and components"));
        }
        let mut planes: Vec<Vec<i32>> = areas.iter().map(|area| vec![0; area.len() as usize]).collect();
        for tile in 0..self.size.tile_count() {
            for ((area, samples), (plane, all)) in
                tile::decode_tile(&stream, tile)?.iter().zip(planes.iter_mut().zip(&areas))
            {
                if area.is_empty() {
                    continue;
                }
                let stride = all.width() as usize;
                let first = (area.y0 - all.y0) as usize * stride + (area.x0 - all.x0) as usize;
                let rows = plane[first..].chunks_mut(stride).zip(samples.chunks(area.width() as usize));
                rows.for_each(|(to, from)| to[..from.len()].copy_from_slice(from));
            }
        }
        // Components can have fewer samples than the image has pixels.
        let (x0, y0) = (self.size.image.x0, self.size.image.y0);
        let factor = components.iter().fold(0, |f, c| gcd(gcd(f, c.dx), c.dy));
        let mut uses = vec![0; components.len()];
        self.sources.iter().for_each(|s| uses[usize::from(s.0)] += 1);
        let mut samples = Vec::with_capacity(self.channels.len());
        for (component, column) in &self.sources {
            let index = usize::from(*component);
            let (c, area) = (&components[index], &areas[index]);
            uses[index] -= 1;
            let mut plane = if uses[index] == 0 { std::mem::take(&mut planes[index]) } else { planes[index].clone() };
            if (area.width(), area.height()) != (self.width, self.height) {
                if area.is_empty() {
                    return Err(bad("a component has no samples"));
                }
                let at = |i: u32, start: u32, distance: u32, first: u32, count: u32| {
                    let position = (u64::from(start.div_ceil(factor)) + u64::from(i)) * u64::from(factor);
                    let sample = (position / u64::from(distance)).saturating_sub(first.into());
                    sample.min(u64::from(count) - 1) as usize
                };
                let columns: Vec<usize> = (0..self.width).map(|x| at(x, x0, c.dx, area.x0, area.width())).collect();
                let mut all = Vec::with_capacity(pixels as usize);
                for y in 0..self.height {
                    let row = at(y, y0, c.dy, area.y0, area.height()) * area.width() as usize;
                    all.extend(columns.iter().map(|x| plane[row + x]));
                }
                plane = all;
            }
            if let (Some(column), Some(palette)) = (column, &self.palette) {
                // Indices behind the end are not defined; the last entry counts.
                let column = &palette.entries[usize::from(*column)];
                plane.iter_mut().for_each(|v| *v = column[(*v).clamp(0, column.len() as i32 - 1) as usize]);
            }
            samples.push(plane);
        }
        Ok(JpxSamples { image: self, samples })
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// A decoded JPEG 2000 image.
#[derive(Debug, Clone, PartialEq)]
pub struct JpxSamples {
    /// What the file says about the image.
    pub image: JpxImage,
    /// The samples of each channel, row by row.
    pub samples: Vec<Vec<i32>>,
}

impl JpxSamples {
    /// The samples of some channels as PDF expects them (8.9.5.2): one pixel
    /// after the other, with rows of whole bytes. The result begins with
    /// the number of bits: 1, 2, 4, 8 or 16, whatever the largest samples need.
    ///
    /// With `scale`, the whole range of each channel becomes the whole
    /// range of that number of bits. Without, the values stay, as indices of an
    /// Indexed colour space need it.
    #[must_use]
    pub fn pack(&self, channels: &[usize], scale: bool) -> (u8, Vec<u8>) {
        let sources: Vec<(&JpxChannel, &Vec<i32>)> =
            channels.iter().filter_map(|i| Some((self.image.channels.get(*i)?, self.samples.get(*i)?))).collect();
        let most = sources.iter().map(|(c, _)| c.bits).max().unwrap_or(8);
        let bits = [1, 2, 4, 8].into_iter().find(|b| *b >= most).unwrap_or(16);
        let top = (1i64 << bits) - 1;
        let convert = |channel: &JpxChannel, value: i32| -> u32 {
            let half = if channel.signed { 1i64 << (channel.bits - 1) } else { 0 };
            let (value, range) = (i64::from(value) + half, (1i64 << channel.bits) - 1);
            let value = if scale && channel.bits != bits { (value * top + range / 2) / range } else { value };
            value.clamp(0, top) as u32
        };
        let width = self.image.width as usize;
        let row = (width * sources.len() * usize::from(bits)).div_ceil(8);
        let mut packed = Vec::with_capacity(row * self.image.height as usize);
        for y in 0..self.image.height as usize {
            let (mut value, mut count) = (0u32, 0);
            for at in y * width..(y + 1) * width {
                for (channel, samples) in &sources {
                    value = value << bits | convert(channel, samples[at]);
                    count += bits;
                    while count >= 8 {
                        count -= 8;
                        packed.push((value >> count) as u8);
                    }
                }
            }
            if count > 0 {
                packed.push((value << (8 - count)) as u8);
            }
        }
        (bits, packed)
    }

    /// Converts sYCC (colour space 18) to sRGB (16), which PDF can express. Other
    /// images stay as they are.
    pub fn ycc_to_rgb(&mut self) {
        let colors = self.image.colors();
        let &[y, b, r] = colors.as_slice() else { return };
        if self.image.color_spaces.first() != Some(&JpxColorSpace::Enumerated(18)) {
            return;
        }
        let full = |i: usize| ((1i64 << self.image.channels[i].bits) - 1) as f64;
        let offset = |i: usize| {
            let channel = self.image.channels[i];
            if channel.signed { 0.0 } else { f64::from(1u32 << (channel.bits - 1)) }
        };
        let (luma, blue, red) = ((full(y), offset(y)), (full(b), offset(b)), (full(r), offset(r)));
        let luma_offset =
            if self.image.channels[y].signed { f64::from(1u32 << (self.image.channels[y].bits - 1)) } else { 0.0 };
        for at in 0..self.samples[y].len() {
            let v = (f64::from(self.samples[y][at]) + luma_offset) / luma.0;
            let cb = (f64::from(self.samples[b][at]) - blue.1) / blue.0;
            let cr = (f64::from(self.samples[r][at]) - red.1) / red.0;
            // IEC 61966-2-1, Amendment 1, with the matrix of ITU-R BT.601.
            let rgb = [v + 1.402 * cr, v - 0.344_136 * cb - 0.714_136 * cr, v + 1.772 * cb];
            for (channel, value) in [y, b, r].into_iter().zip(rgb) {
                let top = ((1i64 << self.image.channels[channel].bits) - 1) as f64;
                self.samples[channel][at] = (value.clamp(0.0, 1.0) * top).round() as i32;
            }
        }
        for channel in [y, b, r] {
            self.image.channels[channel].signed = false;
        }
        self.image.color_spaces[0] = JpxColorSpace::Enumerated(16);
    }
}

/// Decodes the colour components of a JPEG 2000 image as the filter does:
/// packed samples, see [`JpxSamples::pack`]. The colour space sYCC becomes sRGB.
///
/// `max_output` limits the size of the image in bytes.
pub fn decode_jpx(data: &[u8], max_output: usize) -> Result<Vec<u8>> {
    let mut samples = JpxImage::read(data)?.decode(data, max_output)?;
    samples.ycc_to_rgb();
    Ok(samples.pack(&samples.image.colors(), true).1)
}

/// Makes a JP2 file from a codestream with one component (gray) or three
/// (sRGB). With other numbers, the codestream does not tell the colour space.
pub fn jp2_from_codestream(codestream: &[u8]) -> Result<Vec<u8>> {
    let image = JpxImage::read(codestream)?;
    if image.is_file {
        return Err(bad("this is already a file"));
    }
    let space = match image.size.components.len() {
        1 => 17,
        3 => 16,
        _ => return Err(unsupported("the colour space of a JPEG 2000 codestream without a file is not known")),
    };
    Ok(file::wrap(codestream, &image.size, space))
}
