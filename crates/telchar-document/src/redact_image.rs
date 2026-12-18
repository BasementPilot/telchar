//! Destroying the samples of images under redactions (ISO 32000-2
//! 12.5.6.23). Masks only make the empty place transparent; the data are
//! gone from the file.

use crate::geometry::Matrix;
use crate::jpeg2000::{self, encoded_data};
use crate::redact_path::{Region, cells};
use crate::rewrite::Rewrite;
use crate::structure::err;
use telchar_filters::{DecodeLimits, decode_jpeg, flate_stream, jpeg_color_transform};
use telchar_images::{read_sample, row_bytes, write_sample};
use telchar_syntax::{Dictionary, ErrorKind, Object, Result, Stream};

/// Images with more samples or rows are treated like those that Telchar
/// cannot decode: what is under a redaction is found row by row.
const MAX_SAMPLES: u64 = 1 << 28;
const MAX_ROWS: u32 = 1 << 20;

fn is_too_large((width, height): (u32, u32)) -> bool {
    height > MAX_ROWS || u64::from(width) * u64::from(height) > MAX_SAMPLES
}

pub(crate) enum CleanImage {
    Unchanged,
    /// Nothing is left, or Telchar cannot decode the image.
    Removed {
        undecodable: bool,
    },
    Changed(Box<Stream>),
}

/// Entries that could contain the image a second time, or describe the old
/// data.
const DROPPED: [&[u8]; 13] = [
    b"Filter",
    b"DecodeParms",
    b"Length",
    b"DL",
    b"F",
    b"FFilter",
    b"FDecodeParms",
    b"Metadata",
    b"Alternates",
    b"OPI",
    b"PieceInfo",
    b"ID",
    b"SMaskInData",
];

/// Samples in rows of whole bytes.
pub(crate) struct Samples {
    pub(crate) data: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) components: usize,
    pub(crate) bits: u8,
}

impl Samples {
    pub(crate) fn read(
        objects: &Rewrite<'_, '_>,
        stream: &Stream,
        components: usize,
        bits: Option<u8>,
    ) -> Result<Self> {
        Self::of_data(objects, stream, components, bits, objects.decode(stream)?)
    }

    /// The samples in `data`, the decoded data of the stream. Missing ones
    /// are 0.
    pub(crate) fn of_data(
        objects: &Rewrite<'_, '_>,
        stream: &Stream,
        components: usize,
        bits: Option<u8>,
        mut data: Vec<u8>,
    ) -> Result<Self> {
        let (width, height) = size(objects, &stream.dict)?;
        let bits = match bits {
            Some(bits) => bits,
            None => objects
                .entry(&stream.dict, "BitsPerComponent")?
                .as_integer()
                .and_then(|b| u8::try_from(b).ok())
                .filter(|b| matches!(b, 1 | 2 | 4 | 8 | 16))
                .ok_or_else(|| err("BitsPerComponent shall be 1, 2, 4, 8 or 16 (Table 87)"))?,
        };
        let length = row_bytes(width, components, bits)
            .checked_mul(height as usize)
            .filter(|&length| length <= 1 << 31)
            .ok_or_else(|| err("an image is too large"))?;
        data.resize(length, 0);
        Ok(Self { data, width, height, components, bits })
    }

    fn fill(&mut self, regions: &[Region], to_unit: &Matrix, values: &[u16]) {
        let row = row_bytes(self.width, self.components, self.bits);
        for (y, from, to) in covered(regions, to_unit, self.width, self.height) {
            let line = &mut self.data[y as usize * row..(y as usize + 1) * row];
            for x in from..to {
                for (c, &value) in values.iter().enumerate() {
                    write_sample(line, x as usize * self.components + c, self.bits, value);
                }
            }
        }
    }

    /// Divides the samples so that there are at least as many as in `other`.
    /// The image looks the same.
    fn divide(&mut self, other: (u32, u32)) -> Result<()> {
        let (across, down) = (other.0.div_ceil(self.width), other.1.div_ceil(self.height));
        if across <= 1 && down <= 1 {
            return Ok(());
        }
        let too_large = || err("an image is too large");
        let width = self.width.checked_mul(across).ok_or_else(too_large)?;
        let height = self.height.checked_mul(down).ok_or_else(too_large)?;
        let (old, new) =
            (row_bytes(self.width, self.components, self.bits), row_bytes(width, self.components, self.bits));
        let length = new.checked_mul(height as usize).filter(|&l| l <= 1 << 31).ok_or_else(too_large)?;
        let mut data = Vec::with_capacity(length);
        let mut wide = vec![0; new];
        for line in self.data.chunks_exact(old) {
            for x in 0..width as usize {
                for c in 0..self.components {
                    let value = read_sample(line, x / across as usize * self.components + c, self.bits);
                    write_sample(&mut wide, x * self.components + c, self.bits, value);
                }
            }
            (0..down).for_each(|_| data.extend_from_slice(&wide));
        }
        (self.data, self.width, self.height) = (data, width, height);
        Ok(())
    }

    fn stream(self, mut dict: Dictionary) -> Stream {
        dict.set("Width", self.width);
        dict.set("Height", self.height);
        plain_stream(dict, &self.data)
    }
}

/// A stream with new data and the entries that still apply.
pub(crate) fn plain_stream(mut dict: Dictionary, data: &[u8]) -> Stream {
    for key in DROPPED {
        dict.remove(key);
    }
    flate_stream(dict, data)
}

pub(crate) fn size(objects: &Rewrite<'_, '_>, dict: &Dictionary) -> Result<(u32, u32)> {
    let get = |key| {
        let value = objects.entry(dict, key)?.as_integer().and_then(|v| u32::try_from(v).ok());
        value.filter(|&v| v > 0).ok_or_else(|| err(format!("{key} of an image shall be positive (Table 87)")))
    };
    Ok((get("Width")?, get("Height")?))
}

/// The samples under the regions. `to_unit` maps the page to the unit square
/// of the image, whose first row is at the top (8.9.5.1).
fn covered(regions: &[Region], to_unit: &Matrix, width: u32, height: u32) -> Vec<(u32, u32, u32)> {
    let (w, h) = (f64::from(width), f64::from(height));
    let to_samples = to_unit.then(&Matrix { a: w, b: 0.0, c: 0.0, d: -h, e: 0.0, f: h });
    regions.iter().filter_map(|r| r.transformed(&to_samples)).flat_map(|r| cells(&r, width, height)).collect()
}

fn covers_all(mut spans: Vec<(u32, u32, u32)>, width: u32, height: u32) -> bool {
    spans.sort_unstable();
    let mut spans = spans.into_iter().peekable();
    (0..height).all(|row| {
        let mut end = 0;
        while let Some((_, from, to)) = spans.next_if(|s| s.0 == row) {
            if from <= end {
                end = end.max(to);
            }
        }
        end >= width
    })
}

/// The number of components, and whether the greatest values are white.
pub(crate) fn color_space(objects: &Rewrite<'_, '_>, space: &Object) -> Result<(usize, bool)> {
    let space = objects.resolve(space)?;
    let items: Vec<Object> = match space {
        Object::Array(items) => items.iter().map(|o| objects.resolve(o)).collect::<Result<_>>()?,
        other => vec![other],
    };
    let family = items.first().and_then(Object::as_name);
    let family = family.ok_or_else(|| err("an image shall have a ColorSpace (Table 87)"))?;
    Ok(match family.as_bytes() {
        b"DeviceGray" | b"CalGray" => (1, true),
        b"DeviceRGB" | b"CalRGB" => (3, true),
        b"DeviceCMYK" => (4, false),
        b"Lab" => (3, false),
        b"Indexed" | b"Separation" => (1, false),
        b"DeviceN" => {
            let names = items.get(1).and_then(Object::as_array).map_or(0, <[Object]>::len);
            if names == 0 {
                return Err(err("a DeviceN colour space shall have colourants (8.6.6.5)"));
            }
            (names, false)
        }
        b"ICCBased" => {
            let profile = items.get(1).map(|o| objects.stream(o)).transpose()?.flatten();
            let n = profile.and_then(|(_, s)| s.dict.get_integer("N")).and_then(|n| usize::try_from(n).ok());
            let n = n.filter(|n| matches!(n, 1 | 3 | 4));
            let n = n.ok_or_else(|| err("N of an ICC profile shall be 1, 3 or 4 (Table 65)"))?;
            (n, n != 4)
        }
        _ => return Err(err("a colour space is not valid for images (Table 87)")),
    })
}

/// Whether `Decode` reverses the first component.
fn is_reversed(objects: &Rewrite<'_, '_>, dict: &Dictionary) -> Result<bool> {
    Ok(matches!(objects.numbers(dict, "Decode")?.as_deref(), Some([low, high, ..]) if low > high))
}

fn greatest(bits: u8) -> u16 {
    ((1u32 << bits) - 1) as u16
}

/// Removes the part of an image under the regions, which are areas of the
/// page. `matrix` maps the unit square to the page. Colour spaces of inline
/// images shall already be replaced by the resources.
pub(crate) fn clean_image(
    objects: &mut Rewrite<'_, '_>,
    image: &Stream,
    matrix: &Matrix,
    regions: &[Region],
) -> Result<CleanImage> {
    let Some(to_unit) = matrix.inverse() else {
        // An image without area is not visible.
        return Ok(CleanImage::Removed { undecodable: false });
    };
    let (width, height) = size(objects, &image.dict)?;
    if is_too_large((width, height)) {
        return Ok(CleanImage::Removed { undecodable: true });
    }
    let spans = covered(regions, &to_unit, width, height);
    if spans.is_empty() {
        return Ok(CleanImage::Unchanged);
    }
    // A finer mask can show parts of a sample outside of the regions.
    let (mut fine, mut spans) = ((width, height), spans);
    for key in ["SMask", "Mask"] {
        if let Some((_, mask)) = image.dict.get(key).map(|o| objects.stream(o)).transpose()?.flatten() {
            let (w, h) = size(objects, &mask.dict)?;
            fine = (fine.0.max(w), fine.1.max(h));
        }
    }
    if is_too_large(fine) {
        return Ok(CleanImage::Removed { undecodable: true });
    }
    if fine != (width, height) {
        spans = covered(regions, &to_unit, fine.0, fine.1);
    }
    if covers_all(spans, fine.0, fine.1) {
        return Ok(CleanImage::Removed { undecodable: false });
    }
    match clean_samples(objects, image, &to_unit, regions) {
        Ok(stream) => Ok(CleanImage::Changed(Box::new(stream))),
        // Damaged data as well: what they show somewhere else is not known.
        Err(error)
            if matches!(
                error.kind,
                ErrorKind::Unsupported(_) | ErrorKind::InvalidStream | ErrorKind::LimitExceeded
            ) =>
        {
            Ok(CleanImage::Removed { undecodable: true })
        }
        Err(error) => Err(error),
    }
}

/// An image with JPEG or JPEG 2000 data as one with plain samples.
pub(crate) fn plain_image(objects: &mut Rewrite<'_, '_>, stream: &Stream) -> Result<Stream> {
    let Some((filter, data)) = encoded_data(objects, stream, "DCTDecode")? else {
        return jpeg2000::plain_image(objects, stream);
    };
    let transform = jpeg_color_transform(filter.params.as_ref())?;
    let image = decode_jpeg(&data, transform, DecodeLimits::default().max_output)?;
    let space = stream.dict.get("ColorSpace").unwrap_or(&Object::Null);
    if color_space(objects, space)?.0 != image.components {
        return Err(err(format!("the JPEG data have {} components, unlike the ColorSpace", image.components)));
    }
    let mut dict = stream.dict.clone();
    for key in ["Filter", "DecodeParms", "DL"] {
        dict.remove(key.as_bytes());
    }
    // The size in the data counts for readers.
    dict.set("Width", image.width);
    dict.set("Height", image.height);
    dict.set("BitsPerComponent", 8);
    Ok(Stream::new(dict, image.samples))
}

fn clean_samples(
    objects: &mut Rewrite<'_, '_>,
    image: &Stream,
    to_unit: &Matrix,
    regions: &[Region],
) -> Result<Stream> {
    let image = &plain_image(objects, image)?;
    let mut dict = image.dict.clone();
    let reversed = is_reversed(objects, &dict)?;
    if objects.entry(&dict, "ImageMask")? == Object::Boolean(true) {
        let mut samples = Samples::read(objects, image, 1, Some(1))?;
        // 0 paints, unless Decode is reversed (8.9.6.2).
        samples.fill(regions, to_unit, &[u16::from(!reversed)]);
        return Ok(samples.stream(dict));
    }
    let (components, white) = color_space(objects, dict.get("ColorSpace").unwrap_or(&Object::Null))?;
    let mut samples = Samples::read(objects, image, components, None)?;
    let mut values = vec![if white && !reversed { greatest(samples.bits) } else { 0 }; components];

    let soft = dict.get("SMask").map(|o| objects.stream(o)).transpose()?.flatten();
    let mask = objects.entry(&dict, "Mask")?;
    if let Some((_, soft)) = &soft {
        let soft = &plain_image(objects, soft)?;
        let reversed = is_reversed(objects, &soft.dict)?;
        let mut alpha = Samples::read(objects, soft, 1, None)?;
        let transparent = if reversed { greatest(alpha.bits) } else { 0 };
        alpha.divide((samples.width, samples.height))?;
        samples.divide((alpha.width, alpha.height))?;
        alpha.fill(regions, to_unit, &[transparent]);
        dict.set("SMask", objects.add(alpha.stream(soft.dict.clone())));
    }
    if let Some((_, hard)) = objects.stream(&mask)? {
        let hard = plain_image(objects, &hard)?;
        let reversed = is_reversed(objects, &hard.dict)?;
        let mut stencil = Samples::read(objects, &hard, 1, Some(1))?;
        stencil.divide((samples.width, samples.height))?;
        samples.divide((stencil.width, stencil.height))?;
        stencil.fill(regions, to_unit, &[u16::from(!reversed)]);
        dict.set("Mask", objects.add(stencil.stream(hard.dict)));
    } else if let Object::Array(ranges) = &mask {
        // Colours in these ranges are transparent (8.9.6.4).
        for (value, range) in values.iter_mut().zip(ranges.as_chunks::<2>().0) {
            *value = objects.resolve(&range[0])?.as_integer().and_then(|v| u16::try_from(v).ok()).unwrap_or(0);
        }
    } else if soft.is_none() {
        let (width, height) = (samples.width, samples.height);
        let data = vec![0; row_bytes(width, 1, 1) * height as usize];
        let mut stencil = Samples { data, width, height, components: 1, bits: 1 };
        stencil.fill(regions, to_unit, &[1]);
        let mask = Dictionary::new()
            .with("Type", Object::name("XObject"))
            .with("Subtype", Object::name("Image"))
            .with("Width", i64::from(width))
            .with("Height", i64::from(height))
            .with("ImageMask", true)
            .with("BitsPerComponent", 1);
        dict.set("Mask", objects.add(stencil.stream(mask)));
    }
    samples.fill(regions, to_unit, &values);
    Ok(samples.stream(dict))
}
