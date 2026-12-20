//! Glyphs with colours of their own, such as emoji: the paintings of the
//! tables `COLR` (both versions) and `CPAL`, the pictures of the tables `sbix`
//! and `CBDT`, and the SVG images of the table `SVG `.

use crate::font::Font;
use crate::reader::{Reader, font_error};
use crate::variation::{IndexMap, Store};
use telchar_syntax::{Error, ErrorKind, Result};

/// How deeply paintings can be nested, and how many parts one glyph can have.
const MAX_DEPTH: usize = 64;
const MAX_PARTS: usize = 20_000;
/// The number that stands for the colour of the text in palettes.
const TEXT_COLOR: u16 = 0xFFFF;

/// A colour of a glyph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphColor {
    /// Red, green and blue (sRGB); `None` for the colour of the text.
    pub rgb: Option<[u8; 3]>,
    /// The opacity, from 0 to 1.
    pub alpha: f64,
}

/// How a gradient goes on before its first and after its last colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extend {
    /// With the first and the last colour.
    Pad,
    /// It begins again.
    Repeat,
    /// It goes back and forth.
    Reflect,
}

/// The colours of a gradient.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorLine {
    /// What happens outside.
    pub extend: Extend,
    /// Places, usually from 0 to 1, in ascending order, and their colours.
    pub stops: Vec<(f64, GlyphColor)>,
}

/// How two paintings are combined, with the names of the specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Composite {
    Clear,
    Source,
    Destination,
    SourceOver,
    DestinationOver,
    SourceIn,
    DestinationIn,
    SourceOut,
    DestinationOut,
    SourceAtop,
    DestinationAtop,
    Xor,
    Plus,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Multiply,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl Composite {
    const ALL: [Self; 28] = [
        Self::Clear,
        Self::Source,
        Self::Destination,
        Self::SourceOver,
        Self::DestinationOver,
        Self::SourceIn,
        Self::DestinationIn,
        Self::SourceOut,
        Self::DestinationOut,
        Self::SourceAtop,
        Self::DestinationAtop,
        Self::Xor,
        Self::Plus,
        Self::Screen,
        Self::Overlay,
        Self::Darken,
        Self::Lighten,
        Self::ColorDodge,
        Self::ColorBurn,
        Self::HardLight,
        Self::SoftLight,
        Self::Difference,
        Self::Exclusion,
        Self::Multiply,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];
}

/// How a glyph is painted, in font units.
#[derive(Debug, Clone, PartialEq)]
pub enum Paint {
    /// One above the other, the first at the bottom.
    Layers(Vec<Paint>),
    /// One colour everywhere.
    Solid(GlyphColor),
    /// A gradient along a line. The colours are the same on lines at right
    /// angles to it.
    Linear {
        /// The colours.
        line: ColorLine,
        /// Where the gradient is 0.
        from: [f64; 2],
        /// Where it is 1.
        to: [f64; 2],
    },
    /// A gradient between two circles.
    Radial {
        /// The colours.
        line: ColorLine,
        /// The centre and the radius of the circle for 0.
        from: [f64; 3],
        /// Those for 1.
        to: [f64; 3],
    },
    /// A gradient around a point.
    Sweep {
        /// The colours.
        line: ColorLine,
        /// The point.
        center: [f64; 2],
        /// The directions of 0 and 1 in degrees, counterclockwise from the
        /// right.
        angles: [f64; 2],
    },
    /// What is inside of the outline of a glyph.
    Glyph {
        /// The glyph.
        glyph: u16,
        /// What its outline is filled with.
        paint: Box<Paint>,
    },
    /// Moved, turned or otherwise transformed by a matrix `[a b c d e f]`.
    Transformed {
        /// The matrix, as in PDF.
        matrix: [f64; 6],
        /// What is transformed.
        paint: Box<Paint>,
    },
    /// Two paintings that are combined.
    Composite {
        /// What is painted on the backdrop.
        source: Box<Paint>,
        /// How.
        mode: Composite,
        /// What is painted before.
        backdrop: Box<Paint>,
    },
}

/// A picture of a glyph.
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphPicture {
    /// The file: PNG or JPEG.
    pub data: Vec<u8>,
    /// How large one pixel is, in font units.
    pub pixel: [f64; 2],
    /// Where the left end of the picture is, in font units.
    pub left: f64,
    /// Its upper or lower end.
    pub edge: PictureEdge,
}

/// Where a picture stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PictureEdge {
    /// The height of its upper end, in font units.
    Top(f64),
    /// The height of its lower end.
    Bottom(f64),
}

/// A glyph with colours of its own.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ColorGlyph {
    /// Areas with colours.
    Painted {
        /// What is painted.
        paint: Paint,
        /// Nothing is visible outside of this rectangle (xMin, yMin, xMax,
        /// yMax).
        bounds: Option<[f64; 4]>,
    },
    /// A picture.
    Picture(GlyphPicture),
    /// An SVG image.
    Svg(GlyphSvg),
}

/// A document of the table `SVG `, which has the images of some glyphs.
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphSvg {
    /// The document, which can be compressed (gzip). The element for a glyph
    /// has the identifier `glyph` with the number of the glyph. The y axis
    /// goes down from the baseline, and a pixel is a font unit.
    pub document: Vec<u8>,
    /// Which one of the font it is.
    pub number: usize,
    /// The first palette, for the variables `--color0`, `--color1` and so on.
    pub palette: Vec<GlyphColor>,
}

impl Font {
    /// How a glyph looks in colour, with the first palette of the font;
    /// `None` if it has only an outline. Of several pictures, it is the
    /// largest one.
    pub fn color_glyph(&self, glyph: u16) -> Result<Option<ColorGlyph>> {
        if let Some(colr) = self.table(b"COLR")
            && let Some(found) = ColorTable::new(self, colr)?.glyph(glyph)?
        {
            return Ok(Some(found));
        }
        if let Some(svg) = self.table(b"SVG ")
            && let Some(found) = self.svg_document(svg, glyph)?
        {
            return Ok(Some(ColorGlyph::Svg(found)));
        }
        if let Some(sbix) = self.table(b"sbix")
            && let Some(picture) = self.sbix_picture(sbix, glyph)?
        {
            return Ok(Some(ColorGlyph::Picture(picture)));
        }
        if let (Some(places), Some(data)) = (self.table(b"CBLC"), self.table(b"CBDT")) {
            return Ok(self.bitmap_picture(places, data, glyph)?.map(ColorGlyph::Picture));
        }
        Ok(None)
    }

    /// Whether glyphs can have colours.
    #[must_use]
    pub fn has_color(&self) -> bool {
        [b"COLR", b"SVG ", b"sbix", b"CBDT"].iter().any(|tag| self.table(tag).is_some())
    }

    /// Whether the font has only pictures, no outlines at all.
    #[must_use]
    pub fn has_only_pictures(&self) -> bool {
        self.table(b"glyf").is_some_and(<[u8]>::is_empty) && self.has_color()
    }

    /// The document with a glyph in the table `SVG `.
    fn svg_document(&self, svg: &[u8], glyph: u16) -> Result<Option<GlyphSvg>> {
        let mut r = Reader::at(svg, 2);
        let list = r.u32()? as usize;
        let mut r = Reader::at(svg, list);
        for number in 0..usize::from(r.u16()?) {
            let (first, last, offset, length) = (r.u16()?, r.u16()?, r.u32()? as usize, r.u32()? as usize);
            if !(first..=last).contains(&glyph) {
                continue;
            }
            let document = Reader::at(svg, list.saturating_add(offset)).bytes(length)?.to_vec();
            let palette = match self.table(b"CPAL") {
                Some(cpal) => palette(cpal)?,
                None => Vec::new(),
            };
            let color = |[r, g, b, a]: [u8; 4]| GlyphColor { rgb: Some([r, g, b]), alpha: f64::from(a) / 255.0 };
            return Ok(Some(GlyphSvg { document, number, palette: palette.into_iter().map(color).collect() }));
        }
        Ok(None)
    }

    /// A picture of the table `sbix`.
    fn sbix_picture(&self, sbix: &[u8], glyph: u16) -> Result<Option<GlyphPicture>> {
        let mut r = Reader::at(sbix, 4);
        let count = r.u32()?;
        let mut best: Option<(u16, GlyphPicture)> = None;
        // Places count from the lower left corner of the outline, if there is one.
        let corner = self.glyph_bbox(glyph)?.map_or([0.0; 2], |[x, y, ..]| [f64::from(x), f64::from(y)]);
        for _ in 0..count.min(256) {
            let strike = sbix.get(r.u32()? as usize..).ok_or_else(|| font_error("a size of sbix is outside"))?;
            let size = Reader::new(strike).u16()?;
            if size == 0 || best.as_ref().is_some_and(|(other, _)| *other >= size) {
                continue;
            }
            let mut glyph = glyph;
            // A picture can name another glyph with the same one.
            for _ in 0..4 {
                let mut places = Reader::at(strike, 4 + 4 * usize::from(glyph));
                let (start, end) = (places.u32()? as usize, places.u32()? as usize);
                if end <= start + 8 {
                    break;
                }
                let data = strike.get(start..end).ok_or_else(|| font_error("a picture of sbix is outside"))?;
                let mut r = Reader::new(data);
                let (x, y) = (r.i16()?, r.i16()?);
                match r.bytes(4)? {
                    b"dupe" => glyph = r.u16()?,
                    b"png " | b"jpg " => {
                        let scale = f64::from(self.metrics().units_per_em) / f64::from(size);
                        let picture = GlyphPicture {
                            data: data[8..].to_vec(),
                            pixel: [scale; 2],
                            left: f64::from(x) * scale + corner[0],
                            edge: PictureEdge::Bottom(f64::from(y) * scale + corner[1]),
                        };
                        best = Some((size, picture));
                        break;
                    }
                    other => {
                        let message = format!("pictures of glyphs as {:?}", String::from_utf8_lossy(other));
                        return Err(Error::unsupported("9.6.4", message));
                    }
                }
            }
        }
        Ok(best.map(|(_, picture)| picture))
    }

    /// A picture of the table `CBDT`, whose places are in `CBLC`.
    fn bitmap_picture(&self, places: &[u8], data: &[u8], glyph: u16) -> Result<Option<GlyphPicture>> {
        let mut sizes = Reader::at(places, 4);
        let count = sizes.u32()?;
        let mut best: Option<(u8, GlyphPicture)> = None;
        for _ in 0..count.min(256) {
            let lists_at = sizes.u32()? as usize;
            sizes.skip(4)?;
            let lists = sizes.u32()?;
            sizes.skip(4 + 24)?;
            let (first, last) = (sizes.u16()?, sizes.u16()?);
            let [across, down, ..] = *sizes.bytes(4)? else { continue };
            let is_smaller = best.as_ref().is_some_and(|(other, _)| *other >= down);
            if across == 0 || down == 0 || is_smaller || !(first..=last).contains(&glyph) {
                continue;
            }
            let Some((format, record, metrics)) = bitmap_place(places, lists_at, lists, glyph)? else { continue };
            let mut r = Reader::new(data.get(record).ok_or_else(|| font_error("a picture of CBDT is outside"))?);
            // Height, width and the distances of the left and the upper end.
            let metrics = match format {
                17 => Some(r.bytes(5)?),
                18 => Some(r.bytes(8)?),
                19 => metrics,
                _ => return Err(Error::unsupported("9.6.4", format!("pictures of glyphs in the format {format}"))),
            };
            let metrics = metrics.ok_or_else(|| font_error("a picture has no metrics"))?;
            let length = r.u32()? as usize;
            let em = f64::from(self.metrics().units_per_em);
            let pixel = [em / f64::from(across), em / f64::from(down)];
            let picture = GlyphPicture {
                data: r.bytes(length)?.to_vec(),
                pixel,
                left: f64::from(metrics[2] as i8) * pixel[0],
                edge: PictureEdge::Top(f64::from(metrics[3] as i8) * pixel[1]),
            };
            best = Some((down, picture));
        }
        Ok(best.map(|(_, picture)| picture))
    }
}

/// The format of a picture, where it is in `CBDT`, and metrics for all of its
/// list.
type BitmapPlace<'a> = (u16, std::ops::Range<usize>, Option<&'a [u8]>);

fn bitmap_place(places: &[u8], at: usize, lists: u32, glyph: u16) -> Result<Option<BitmapPlace<'_>>> {
    let mut r = Reader::at(places, at);
    for _ in 0..lists {
        let (first, last, offset) = (r.u16()?, r.u16()?, r.u32()? as usize);
        if !(first..=last).contains(&glyph) {
            continue;
        }
        let index = usize::from(glyph - first);
        let mut list = Reader::at(places, at.saturating_add(offset));
        let (kind, format, start) = (list.u16()?, list.u16()?, list.u32()? as usize);
        let mut metrics = None;
        let (from, to) = match kind {
            1 => {
                list.skip(4 * index)?;
                (list.u32()? as usize, list.u32()? as usize)
            }
            2 | 5 => {
                let size = list.u32()? as usize;
                metrics = Some(list.bytes(8)?);
                let mut place = Some(index);
                if kind == 5 {
                    let count = list.u32()? as usize;
                    place = None;
                    for i in 0..count {
                        if list.u16()? == glyph {
                            place = Some(i);
                            break;
                        }
                    }
                }
                let Some(from) = place.and_then(|place| place.checked_mul(size)) else { continue };
                (from, from.saturating_add(size))
            }
            3 => {
                list.skip(2 * index)?;
                (usize::from(list.u16()?), usize::from(list.u16()?))
            }
            4 => {
                let count = list.u32()?;
                let mut found = None;
                for _ in 0..count {
                    let (id, from) = (list.u16()?, list.u16()?);
                    if id == glyph {
                        list.skip(2)?;
                        found = Some((usize::from(from), usize::from(list.u16()?)));
                        break;
                    }
                }
                let Some(found) = found else { continue };
                found
            }
            _ => return Err(font_error("unknown list of pictures")),
        };
        if to > from {
            return Ok(Some((format, start.saturating_add(from)..start.saturating_add(to), metrics)));
        }
    }
    Ok(None)
}

/// The table `COLR` with the first palette.
struct ColorTable<'a> {
    font: &'a Font,
    colr: &'a [u8],
    palette: Vec<[u8; 4]>,
    /// The differences of an instance of a variable font.
    variations: Option<(IndexMap, Store)>,
}

/// The first palette of a font: red, green, blue and opacity.
fn palette(cpal: &[u8]) -> Result<Vec<[u8; 4]>> {
    let mut r = Reader::at(cpal, 2);
    let count = usize::from(r.u16()?);
    r.skip(4)?;
    let colors = r.u32()? as usize;
    let first = usize::from(r.u16()?);
    let mut r = Reader::at(cpal, colors.saturating_add(4 * first));
    (0..count).map(|_| r.bytes(4).map(|b| [b[2], b[1], b[0], b[3]])).collect()
}

/// What has been read of one glyph.
#[derive(Default)]
struct Progress {
    parts: usize,
    /// The glyphs whose paintings are being read.
    open: Vec<u16>,
}

impl<'a> ColorTable<'a> {
    fn new(font: &'a Font, colr: &'a [u8]) -> Result<Self> {
        let cpal = font.table(b"CPAL").ok_or_else(|| font_error("the table CPAL is missing"))?;
        let palette = palette(cpal)?;
        let mut variations = None;
        if !font.coordinates().is_empty() && Reader::new(colr).u16()? > 0 {
            let mut r = Reader::at(colr, 26);
            let (map, store) = (r.u32()? as usize, r.u32()? as usize);
            if store != 0 {
                variations = Some((IndexMap::parse(colr, map)?, Store::parse(colr, store, font.coordinates())?));
            }
        }
        Ok(Self { font, colr, palette, variations })
    }

    fn at(&self, offset: usize) -> Reader<'a> {
        Reader::at(self.colr, offset)
    }

    fn glyph(&self, glyph: u16) -> Result<Option<ColorGlyph>> {
        let mut r = self.at(0);
        let version = r.u16()?;
        if version > 0
            && let Some(at) = self.painting(glyph)?
        {
            let mut progress = Progress { open: vec![glyph], ..Progress::default() };
            let paint = self.paint(at, 0, &mut progress)?;
            return Ok(Some(ColorGlyph::Painted { paint, bounds: self.bounds(glyph)? }));
        }
        let (count, glyphs, layers, layer_count) =
            (usize::from(r.u16()?), r.u32()? as usize, r.u32()? as usize, r.u16()?);
        for i in 0..count {
            let mut r = self.at(glyphs.saturating_add(6 * i));
            if r.u16()? != glyph {
                continue;
            }
            let (first, number) = (r.u16()?, r.u16()?);
            if u32::from(first) + u32::from(number) > u32::from(layer_count) {
                return Err(font_error("the layers of a glyph are outside"));
            }
            let mut r = self.at(layers.saturating_add(4 * usize::from(first)));
            let layer = |_| {
                let (glyph, color) = (r.u16()?, r.u16()?);
                let paint = Box::new(Paint::Solid(self.color(color, 1.0)?));
                Ok(Paint::Glyph { glyph, paint })
            };
            let paint = Paint::Layers((0..number).map(layer).collect::<Result<_>>()?);
            return Ok(Some(ColorGlyph::Painted { paint, bounds: None }));
        }
        Ok(None)
    }

    /// Where the painting of a glyph is.
    fn painting(&self, glyph: u16) -> Result<Option<usize>> {
        let list = self.at(14).u32()? as usize;
        if list == 0 {
            return Ok(None);
        }
        let count = self.at(list).u32()? as usize;
        // The glyphs are in ascending order.
        let (mut low, mut high) = (0, count);
        while low < high {
            let middle = low + (high - low) / 2;
            let mut r = self.at(list.saturating_add(4).saturating_add(middle.saturating_mul(6)));
            let (found, offset) = (r.u16()?, r.u32()? as usize);
            match found.cmp(&glyph) {
                std::cmp::Ordering::Equal => return Ok(Some(list.saturating_add(offset))),
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
            }
        }
        Ok(None)
    }

    /// The rectangle outside of which a glyph is not visible.
    fn bounds(&self, glyph: u16) -> Result<Option<[f64; 4]>> {
        let list = self.at(22).u32()? as usize;
        if list == 0 {
            return Ok(None);
        }
        let mut r = self.at(list.saturating_add(1));
        for _ in 0..r.u32()? {
            let (first, last, offset) = (r.u16()?, r.u16()?, offset24(&mut r)?);
            if (first..=last).contains(&glyph) {
                let mut r = self.at(list.saturating_add(offset));
                let varies = r.bytes(1)?[0] == 2;
                let values = self.numbers::<4>(&mut r, varies)?;
                return Ok(Some(values));
            }
        }
        Ok(None)
    }

    fn color(&self, number: u16, alpha: f64) -> Result<GlyphColor> {
        let alpha = alpha.clamp(0.0, 1.0);
        if number == TEXT_COLOR {
            return Ok(GlyphColor { rgb: None, alpha });
        }
        let found = self.palette.get(usize::from(number));
        let &[r, g, b, a] = found.ok_or_else(|| font_error(format!("the palette has no colour {number}")))?;
        Ok(GlyphColor { rgb: Some([r, g, b]), alpha: alpha * f64::from(a) / 255.0 })
    }

    /// How much value number `index` after `base` differs in this instance.
    fn delta(&self, base: u32, index: u32) -> f64 {
        let Some((map, store)) = &self.variations else { return 0.0 };
        let Some(number) = base.checked_add(index).filter(|_| base != u32::MAX) else { return 0.0 };
        map.item_of(number).map_or(0.0, |item| store.delta(item))
    }

    /// Numbers of 16 bits, and the place of their differences after them.
    fn numbers<const N: usize>(&self, r: &mut Reader<'_>, varies: bool) -> Result<[f64; N]> {
        let mut values = [0.0; N];
        for value in &mut values {
            *value = f64::from(r.i16()?);
        }
        if varies {
            let base = r.u32()?;
            for (i, value) in (0..).zip(&mut values) {
                *value += self.delta(base, i);
            }
        }
        Ok(values)
    }

    fn line(&self, at: usize, varies: bool) -> Result<ColorLine> {
        let mut r = self.at(at);
        let extend = match r.bytes(1)?[0] {
            1 => Extend::Repeat,
            2 => Extend::Reflect,
            _ => Extend::Pad,
        };
        let count = r.u16()?;
        let mut stops = Vec::new();
        for _ in 0..count {
            let (offset, color, alpha) = (r.i16()?, r.u16()?, r.i16()?);
            let base = if varies { r.u32()? } else { u32::MAX };
            let offset = (f64::from(offset) + self.delta(base, 0)) / 16384.0;
            let alpha = (f64::from(alpha) + self.delta(base, 1)) / 16384.0;
            stops.push((offset, self.color(color, alpha)?));
        }
        if stops.is_empty() {
            return Err(font_error("a gradient has no colours"));
        }
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(ColorLine { extend, stops })
    }

    fn paint(&self, at: usize, depth: usize, progress: &mut Progress) -> Result<Paint> {
        progress.parts += 1;
        if depth > MAX_DEPTH || progress.parts > MAX_PARTS {
            return Err(Error::new(ErrorKind::LimitExceeded, "font: the painting of a glyph has too many parts"));
        }
        let mut r = self.at(at);
        let format = r.bytes(1)?[0];
        // Those with an odd number have differences for variable fonts, up to
        // the one that combines two paintings.
        let varies = matches!(format, 3 | 5 | 7 | 9 | 13 | 15 | 17 | 19 | 21 | 23 | 25 | 27 | 29 | 31);
        let half_turns = |v: f64| v / 16384.0 * 180.0;
        let around = |[a, b, c, d]: [f64; 4], [x, y]: [f64; 2]| [a, b, c, d, x - a * x - c * y, y - b * x - d * y];
        let rotation = |degrees: f64| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            [cos, sin, -sin, cos]
        };
        let skew = |x: f64, y: f64| [1.0, y.to_radians().tan(), -x.to_radians().tan(), 1.0];
        let inner = |r: &mut Reader<'_>| Ok::<_, Error>(at.saturating_add(offset24(r)?));
        let (matrix, paint) = match format {
            1 => {
                let (count, first) = (r.bytes(1)?[0], r.u32()? as usize);
                let list = self.at(18).u32()? as usize;
                let total = self.at(list).u32()? as usize;
                if list == 0 || first.saturating_add(usize::from(count)) > total {
                    return Err(font_error("the layers of a glyph are outside"));
                }
                let mut places = self.at(list.saturating_add(4).saturating_add(first.saturating_mul(4)));
                let mut layers = Vec::new();
                for _ in 0..count {
                    let at = list.saturating_add(places.u32()? as usize);
                    layers.push(self.paint(at, depth + 1, progress)?);
                }
                return Ok(Paint::Layers(layers));
            }
            2 | 3 => {
                let color = r.u16()?;
                let [alpha] = self.numbers(&mut r, varies)?;
                return Ok(Paint::Solid(self.color(color, alpha / 16384.0)?));
            }
            4 | 5 => {
                let line = self.line(inner(&mut r)?, varies)?;
                let [x0, y0, x1, y1, x2, y2] = self.numbers(&mut r, varies)?;
                // The third point turns the lines of the same colour.
                let (dx, dy) = (x2 - x0, y2 - y0);
                let length = dx * dx + dy * dy;
                let cross = dy * (x1 - x0) - dx * (y1 - y0);
                if length == 0.0 || cross == 0.0 {
                    // Nothing is painted then.
                    return Ok(Paint::Layers(Vec::new()));
                }
                let to = [x0 + dy * cross / length, y0 - dx * cross / length];
                return Ok(Paint::Linear { line, from: [x0, y0], to });
            }
            6 | 7 => {
                let line = self.line(inner(&mut r)?, varies)?;
                let [x0, y0, r0, x1, y1, r1] = self.numbers(&mut r, varies)?;
                // The radii have no sign.
                let radius = |v: f64| if v < 0.0 { v + 65536.0 } else { v };
                return Ok(Paint::Radial { line, from: [x0, y0, radius(r0)], to: [x1, y1, radius(r1)] });
            }
            8 | 9 => {
                let line = self.line(inner(&mut r)?, varies)?;
                let [x, y, start, end] = self.numbers(&mut r, varies)?;
                let angles = [start, end].map(|v| half_turns(v) + 180.0);
                return Ok(Paint::Sweep { line, center: [x, y], angles });
            }
            10 => {
                let (at, glyph) = (inner(&mut r)?, r.u16()?);
                if glyph >= self.font.num_glyphs() {
                    return Err(font_error("a painting names a missing glyph"));
                }
                return Ok(Paint::Glyph { glyph, paint: Box::new(self.paint(at, depth + 1, progress)?) });
            }
            11 => {
                let glyph = r.u16()?;
                let Some(at) = self.painting(glyph)?.filter(|_| !progress.open.contains(&glyph)) else {
                    return Err(font_error("a painting names itself or a glyph without one"));
                };
                progress.open.push(glyph);
                let paint = self.paint(at, depth + 1, progress);
                progress.open.pop();
                return paint;
            }
            32 => {
                let (source, mode, backdrop) = (inner(&mut r)?, r.bytes(1)?[0], inner(&mut r)?);
                let mode = Composite::ALL.get(usize::from(mode)).copied();
                return Ok(Paint::Composite {
                    source: Box::new(self.paint(source, depth + 1, progress)?),
                    mode: mode.ok_or_else(|| font_error("unknown way to combine paintings"))?,
                    backdrop: Box::new(self.paint(backdrop, depth + 1, progress)?),
                });
            }
            12 | 13 => {
                let (paint, at) = (inner(&mut r)?, inner(&mut r)?);
                let mut r = self.at(at);
                let mut values = [0.0; 6];
                for value in &mut values {
                    *value = f64::from(r.i32()?);
                }
                if varies {
                    let base = r.u32()?;
                    for (i, value) in (0..).zip(&mut values) {
                        *value += self.delta(base, i);
                    }
                }
                (values.map(|v| v / 65536.0), paint)
            }
            14 | 15 => {
                let paint = inner(&mut r)?;
                let [x, y] = self.numbers(&mut r, varies)?;
                ([1.0, 0.0, 0.0, 1.0, x, y], paint)
            }
            16..=31 => {
                let paint = inner(&mut r)?;
                // Scaled by two numbers or one, turned or slanted, and that
                // around the origin or another point.
                let is_centered = matches!(format, 18 | 19 | 22 | 23 | 26 | 27 | 30 | 31);
                let is_single = matches!(format, 20..=27);
                let (values, center) = match (is_single, is_centered) {
                    (true, false) => {
                        let [v] = self.numbers(&mut r, varies)?;
                        ([v, v], [0.0; 2])
                    }
                    (true, true) => {
                        let [v, x, y] = self.numbers(&mut r, varies)?;
                        ([v, v], [x, y])
                    }
                    (false, false) => (self.numbers(&mut r, varies)?, [0.0; 2]),
                    (false, true) => {
                        let [a, b, x, y] = self.numbers(&mut r, varies)?;
                        ([a, b], [x, y])
                    }
                };
                let linear = match format {
                    16..=23 => [values[0] / 16384.0, 0.0, 0.0, values[1] / 16384.0],
                    24..=27 => rotation(half_turns(values[0])),
                    _ => skew(half_turns(values[0]), half_turns(values[1])),
                };
                (around(linear, center), paint)
            }
            _ => return Err(font_error(format!("unknown kind of painting: {format}"))),
        };
        Ok(Paint::Transformed { matrix, paint: Box::new(self.paint(paint, depth + 1, progress)?) })
    }
}

fn offset24(r: &mut Reader<'_>) -> Result<usize> {
    Ok(r.bytes(3)?.iter().fold(0, |v, &b| v << 8 | usize::from(b)))
}
