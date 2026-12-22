//! What programs need to draw a page, besides the operations of its content:
//! the outlines of the glyphs of its fonts (ISO 32000-2 9), and the samples
//! of its images (8.9).

use crate::color::ColorSpace;
use crate::decode::decode_damaged_with;
use crate::field_font::FontReader;
use crate::font_program::{FontProgram, Selected};
use crate::geometry::Rect;
use crate::glyph_font::{GlyphDescriptions, GlyphFont};
use crate::reader::Document;
use crate::redact_image::{Samples, color_space, plain_image, size};
use crate::rewrite::Rewrite;
use crate::structure::err;
use std::sync::Arc;
use telchar_fonts::{EmbeddedOutlines, Outline};
use telchar_images::{read_sample, row_bytes};
use telchar_syntax::{Dictionary, Error, ErrorKind, Object, ObjectId, Result, Stream};

/// The largest image that is decoded, in bytes.
const MAX_IMAGE: usize = 1 << 29;
/// The most columns or rows. Each row is converted as a whole.
const MAX_SIDE: u32 = 1 << 24;
/// Of larger images, one byte in so many has to be there, so that a few bytes
/// do not cost much time and memory.
const SMALL_IMAGE: usize = 1 << 24;
const MAX_MISSING: usize = 256;

/// A font of a file, for drawing text.
#[derive(Debug)]
pub struct DrawnFont {
    name: String,
    is_type3: bool,
    glyphs: GlyphFont,
    program: FontProgram,
    outlines: Option<EmbeddedOutlines>,
}

/// The fonts of a document that were read last.
#[derive(Debug, Clone, Default)]
pub(crate) struct RecentFonts {
    /// Those that were used last are at the end.
    fonts: Vec<(ObjectId, Arc<DrawnFont>)>,
}

impl RecentFonts {
    /// Most files have fewer fonts, and subsets of less than 100 kilobytes.
    const MAX_FONTS: usize = 128;
    const MAX_BYTES: usize = 32 << 20;

    fn get(&mut self, id: ObjectId) -> Option<Arc<DrawnFont>> {
        let at = self.fonts.iter().rposition(|(other, _)| *other == id)?;
        let found = self.fonts.remove(at);
        let font = Arc::clone(&found.1);
        self.fonts.push(found);
        Some(font)
    }

    fn insert(&mut self, id: ObjectId, font: Arc<DrawnFont>) {
        self.fonts.push((id, font));
        let mut bytes = 0;
        let fits = |(_, font): &&(ObjectId, Arc<DrawnFont>)| {
            bytes += font.outlines.as_ref().map_or(0, EmbeddedOutlines::size);
            bytes <= Self::MAX_BYTES
        };
        let kept = self.fonts.iter().rev().take(Self::MAX_FONTS).take_while(fits).count();
        self.fonts.drain(..self.fonts.len() - kept);
    }
}

/// The first glyph of a string, for font size 1.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawnGlyph {
    /// The number of bytes of its code.
    pub length: usize,
    /// How far the next glyph is away: to the right, or upwards in vertical
    /// writing.
    pub advance: f64,
    /// The position of the current point as seen from the origin of the
    /// glyph. Only vertical writing has another one than (0, 0) (9.7.4.3).
    pub origin: (f64, f64),
    /// About what the glyph covers, as seen from the current point.
    pub area: Rect,
    /// Whether word spacing applies (9.3.3).
    pub is_space: bool,
    /// The characters, if they are known.
    pub text: Option<String>,
    /// The number of the glyph in the embedded font program; 0 if the
    /// program does not have it. The character code of Type 3 fonts. `None`
    /// without a program, or without a description.
    pub glyph: Option<u16>,
}

impl Document<'_> {
    /// The font with this object identifier, for drawing. The document keeps
    /// the fonts that were used last, so that each is read only once for many
    /// pages.
    pub fn drawn_font(&self, id: ObjectId) -> Result<Arc<DrawnFont>> {
        if let Some(font) = self.recent_fonts.borrow_mut().get(id) {
            return Ok(font);
        }
        let font = Arc::new(DrawnFont::read(self, &self.file().get_dictionary(id)?)?);
        self.recent_fonts.borrow_mut().insert(id, Arc::clone(&font));
        Ok(font)
    }
}

impl DrawnFont {
    /// How its codes become glyphs and characters.
    pub(crate) fn glyphs(&self) -> &GlyphFont {
        &self.glyphs
    }

    /// Reads a font dictionary.
    pub fn read(doc: &Document<'_>, dict: &Dictionary) -> Result<Self> {
        let reader = FontReader::new(doc.file(), dict);
        let subtype = reader.get(dict, "Subtype")?;
        let name = reader.get(dict, "BaseFont")?;
        let name = name.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()).unwrap_or_default();
        Ok(Self {
            name,
            is_type3: subtype.as_name().is_some_and(|s| *s == "Type3"),
            glyphs: GlyphFont::with_reader(&reader)?,
            program: FontProgram::read(doc, &reader)?,
            outlines: reader.outlines(),
        })
    }

    /// The name of the font (`BaseFont`) without a subset tag.
    #[must_use]
    pub fn name(&self) -> &str {
        match self.name.split_once('+') {
            Some((tag, name)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => name,
            _ => &self.name,
        }
    }

    /// Whether the glyphs are content streams (9.6.4).
    #[must_use]
    pub fn is_type3(&self) -> bool {
        self.is_type3
    }

    /// The glyphs of a Type 3 font.
    #[must_use]
    pub fn descriptions(&self) -> Option<&GlyphDescriptions> {
        self.glyphs.descriptions()
    }

    /// Whether text goes from top to bottom.
    #[must_use]
    pub fn is_vertical(&self) -> bool {
        self.glyphs.is_vertical()
    }

    /// Whether there are outlines of glyphs.
    #[must_use]
    pub fn is_embedded(&self) -> bool {
        self.outlines.is_some()
    }

    /// The first glyph of a string; `None` if the string is empty.
    pub fn next(&self, string: &[u8]) -> Result<Option<DrawnGlyph>> {
        if string.is_empty() {
            return Ok(None);
        }
        let glyph = self.glyphs.next(string)?;
        let selected = match self.program.select(&string[..glyph.length], glyph.cid) {
            Selected::Glyph(glyph) => glyph,
            Selected::Missing | Selected::Unknown => 0,
        };
        Ok(Some(DrawnGlyph {
            length: glyph.length,
            advance: glyph.advance,
            origin: glyph.origin,
            area: glyph.area,
            is_space: glyph.is_space,
            text: glyph.text,
            glyph: match self.descriptions() {
                Some(glyphs) => string.first().filter(|&&code| glyphs.content(code).is_some()).map(|&c| c.into()),
                None => self.outlines.as_ref().map(|_| selected),
            },
        }))
    }

    /// The outlines of glyphs for font size 1. `None` if a glyph is damaged.
    #[must_use]
    pub fn outlines(&self, glyphs: &[u16]) -> Vec<Option<Outline>> {
        self.outlines.as_ref().map_or_else(|| vec![None; glyphs.len()], |outlines| outlines.get(glyphs))
    }
}

/// An image with its samples (8.9). Rows begin at whole bytes, see
/// [`telchar_images::read_sample`].
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedImage {
    /// Samples in a row.
    pub width: u32,
    /// Rows, from top to bottom.
    pub height: u32,
    /// Components of a sample.
    pub components: usize,
    /// Bits of a component: 1, 2, 4, 8 or 16.
    pub bits: u8,
    /// The samples.
    pub data: Vec<u8>,
    /// The colour space; `None` for stencil masks (8.9.6.2), and for masks of
    /// other images.
    pub color_space: Option<ColorSpace>,
    /// What the lowest and the highest value of each component mean, if it
    /// is not the usual (8.9.5.2).
    pub decode: Option<Vec<[f64; 2]>>,
    /// Whether the image shall look smooth when it is enlarged (8.9.5.3).
    pub interpolate: bool,
    /// The lowest and highest value of each component that are transparent
    /// (8.9.6.4).
    pub color_key: Option<Vec<[u16; 2]>>,
    /// What else is transparent.
    pub mask: Option<Box<DecodedMask>>,
    /// Why samples are missing, which are 0 then, or can be wrong. The data of
    /// the image are damaged.
    pub fault: Option<String>,
}

impl DecodedImage {
    /// Colours in place of the indices of an Indexed space.
    fn expand(&mut self) {
        let Some(ColorSpace::Indexed { base, lookup }) = &self.color_space else { return };
        let count = base.components();
        let last = (lookup.len() / count.max(1)).saturating_sub(1);
        let greatest = f64::from((1u32 << self.bits) - 1);
        let [low, high] = self.decode.as_ref().and_then(|d| d.first()).copied().unwrap_or([0.0, greatest]);
        let length = row_bytes(self.width, 1, self.bits);
        let mut data = Vec::with_capacity(self.width as usize * self.height as usize * count);
        for row in self.data.chunks_exact(length.max(1)) {
            for x in 0..self.width as usize {
                let index = low + f64::from(read_sample(row, x, self.bits)) / greatest * (high - low);
                let at = (index.max(0.0) as usize).min(last) * count;
                data.extend(lookup.get(at..at + count).unwrap_or(&[]));
            }
        }
        if data.len() == self.width as usize * self.height as usize * count {
            (self.data, self.components, self.bits, self.decode) = (data, count, 8, None);
            self.color_space = Some(ColorSpace::clone(base));
        }
    }
}

/// The mask of an image.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedMask {
    /// One component for each sample.
    pub image: DecodedImage,
    /// Whether the samples are opacities (11.6.5.2). Otherwise, the value 1
    /// is transparent, and 0 is not (8.9.6.3).
    pub is_soft: bool,
    /// The colour with which the image has been mixed already.
    pub matte: Option<Vec<f64>>,
}

impl Document<'_> {
    /// Decodes an image XObject, or an inline image whose colour space is not
    /// the name of a resource.
    pub fn decoded_image(&self, stream: &Stream) -> Result<DecodedImage> {
        let mut objects = Rewrite::new(self.file());
        let stream = plain_image(&mut objects, stream)?;
        let dict = &stream.dict;
        if objects.entry(dict, "ImageMask")? == Object::Boolean(true) {
            return samples(&objects, &stream, 1, Some(1));
        }
        let space = dict.get("ColorSpace").unwrap_or(&Object::Null);
        let components = color_space(&objects, space)?.0;
        let mut image = samples(&objects, &stream, components, None)?;
        image.color_space = Some(match self.color_space(space) {
            Ok(space) => space,
            // The profile is in JPEG 2000 data, or it is damaged.
            Err(error) => match components {
                1 => ColorSpace::DeviceGray,
                3 => ColorSpace::DeviceRgb,
                4 => ColorSpace::DeviceCmyk,
                _ => return Err(error),
            },
        });
        // A soft mask overrides the entry Mask (Table 87).
        let soft = objects.stream(dict.get("SMask").unwrap_or(&Object::Null))?;
        if let Some((_, soft)) = soft {
            let matte = objects.numbers(&soft.dict, "Matte")?;
            if matte.is_some() {
                // It has the components of the base space (Table 144).
                image.expand();
            }
            let matte = matte.filter(|m| m.len() == image.components);
            let soft = plain_image(&mut objects, &soft)?;
            let image_of_mask = samples(&objects, &soft, 1, None)?;
            image.mask = Some(Box::new(DecodedMask { image: image_of_mask, is_soft: true, matte }));
            return Ok(image);
        }
        let mask = objects.entry(dict, "Mask")?;
        if let Some((_, hard)) = objects.stream(&mask)? {
            let hard = plain_image(&mut objects, &hard)?;
            let image_of_mask = samples(&objects, &hard, 1, Some(1))?;
            image.mask = Some(Box::new(DecodedMask { image: image_of_mask, is_soft: false, matte: None }));
        } else if let Object::Array(ranges) = &mask {
            let value = |o: &Object| -> Result<u16> {
                let value = objects.resolve(o)?.as_integer().ok_or_else(|| err("a colour key shall be integers"))?;
                Ok(value.clamp(0, 0xFFFF) as u16)
            };
            let ranges = ranges.as_chunks::<2>().0.iter().map(|[low, high]| Ok([value(low)?, value(high)?]));
            image.color_key = Some(ranges.collect::<Result<Vec<_>>>()?).filter(|r| r.len() == components);
        }
        Ok(image)
    }
}

/// The samples of an image without JPEG or JPEG 2000 data, and the entries
/// that all kinds of images have.
fn samples(objects: &Rewrite<'_, '_>, stream: &Stream, components: usize, bits: Option<u8>) -> Result<DecodedImage> {
    let (width, height) = size(objects, &stream.dict)?;
    let depth = bits.map_or_else(
        || objects.entry(&stream.dict, "BitsPerComponent").map(|b| b.as_integer()),
        |b| Ok(Some(b.into())),
    );
    let depth = depth?.and_then(|b| u8::try_from(b).ok()).unwrap_or(16);
    let length = row_bytes(width, components, depth).checked_mul(height as usize);
    let length = length.filter(|&length| length <= MAX_IMAGE && width.max(height) <= MAX_SIDE);
    let length = length.ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "an image is too large to be decoded"))?;
    let (data, fault) = decode_damaged_with(objects, stream);
    if let Some(error) = fault.as_ref().filter(|_| data.is_empty()) {
        return Err(error.clone());
    }
    if length > SMALL_IMAGE && data.len() < length / MAX_MISSING {
        return Err(err("nearly all data of a large image are missing"));
    }
    let samples = Samples::of_data(objects, stream, components, bits, data)?;
    let Samples { data, width, height, components, bits } = samples;
    let decode = objects.numbers(&stream.dict, "Decode")?;
    let decode = decode.map(|d| d.as_chunks::<2>().0.to_vec()).filter(|d| d.len() == components);
    let interpolate = objects.entry(&stream.dict, "Interpolate")? == Object::Boolean(true);
    Ok(DecodedImage {
        width,
        height,
        components,
        bits,
        data,
        color_space: None,
        decode,
        interpolate,
        color_key: None,
        mask: None,
        fault: fault.map(|error| error.message),
    })
}
