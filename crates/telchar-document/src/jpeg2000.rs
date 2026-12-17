//! JPEG 2000 data of images (ISO 32000-2 7.4.9), which state their colour
//! space and can contain their opacity.

use crate::decode::{Objects, resolved_pipeline};
use crate::icc::IccProfile;
use crate::image_color::stated_profile;
use crate::rewrite::Rewrite;
use telchar_filters::{DecodeLimits, FilterSpec, JpxChannelKind, JpxColorSpace, JpxImage, decode_data};
use telchar_images::ColorChunks;
use telchar_syntax::{Dictionary, Error, ErrorKind, Object, Result, Stream};

const CLAUSE: &str = "7.4.9";

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, message)
}

/// A colour space of JPEG 2000 data.
pub(crate) enum StatedSpace {
    Cmyk,
    /// sRGB, also as sYCC, or gray with its tone curve.
    Srgb,
    Profile(IccProfile),
}

/// The best colour space that fits the image, if Telchar knows one. Profiles
/// that PDF does not permit do not count.
pub(crate) fn stated_space(image: &JpxImage) -> Option<StatedSpace> {
    let count = image.colors().len();
    image.color_spaces.iter().find_map(|space| match space {
        JpxColorSpace::Enumerated(12) if count == 4 => Some(StatedSpace::Cmyk),
        JpxColorSpace::Enumerated(16 | 18) if count == 3 => Some(StatedSpace::Srgb),
        JpxColorSpace::Enumerated(17) if count == 1 => Some(StatedSpace::Srgb),
        JpxColorSpace::Icc(data) => {
            IccProfile::parse(data.as_slice()).ok().filter(|p| p.components() == count).map(StatedSpace::Profile)
        }
        _ => None,
    })
}

/// The device space with a number of components.
pub(crate) fn device_space(components: usize) -> Option<&'static str> {
    match components {
        1 => Some("DeviceGray"),
        3 => Some("DeviceRGB"),
        4 => Some("DeviceCMYK"),
        _ => None,
    }
}

/// Whether the luminance and chrominance of sYCC would be taken for the
/// components of another space.
pub(crate) fn is_ycc(image: &JpxImage) -> bool {
    image.color_spaces.first() == Some(&JpxColorSpace::Enumerated(18))
}

/// The value of `SMaskInData` for the opacity in the data (Table 87).
pub(crate) fn mask_in_data(image: &JpxImage) -> Result<i64> {
    match image.opacities().as_slice() {
        [] => Ok(0),
        [channel] => match image.channels[*channel].kind {
            JpxChannelKind::Opacity { premultiplied, for_all: true } => Ok(if premultiplied { 2 } else { 1 }),
            _ => Err(bad("the opacity in the JPEG 2000 data shall apply to all colours (7.4.9)")),
        },
        _ => Err(bad("the JPEG 2000 data shall not have more than one opacity channel (7.4.9)")),
    }
}

impl crate::reader::Document<'_> {
    /// The JPEG 2000 data of a stream, if that is its last filter.
    pub(crate) fn jpeg2000_data(&self, stream: &Stream) -> Result<Option<Vec<u8>>> {
        jpx_data(self, stream)
    }
}

/// The JPEG 2000 data of a stream, if that is its last filter.
pub(crate) fn jpx_data(objects: &dyn Objects, stream: &Stream) -> Result<Option<Vec<u8>>> {
    Ok(encoded_data(objects, stream, "JPXDecode")?.map(|(_, data)| data))
}

/// What the last filter of a stream decodes, if it is `filter`.
pub(crate) fn encoded_data(
    objects: &dyn Objects,
    stream: &Stream,
    filter: &str,
) -> Result<Option<(FilterSpec, Vec<u8>)>> {
    if stream.is_external() {
        return Ok(None);
    }
    let mut pipeline = resolved_pipeline(objects, &stream.dict, ["Filter", "DecodeParms"])?;
    match pipeline.pop() {
        Some(last) if last.name == filter => {
            Ok(Some((last, decode_data(&stream.data, &pipeline, &DecodeLimits::default())?)))
        }
        _ => Ok(None),
    }
}

/// Reports what is wrong with the JPEG 2000 data of an image and the entries
/// that belong to them. The samples are not decoded.
pub(crate) fn check(
    data: &[u8],
    dict: &Dictionary,
    size: [Option<i64>; 2],
    components: Option<usize>,
    push: &mut crate::tags::Push<'_>,
) {
    let image = match JpxImage::read(data) {
        Ok(image) => image,
        Err(e) if matches!(e.kind, ErrorKind::Unsupported(_)) => return,
        Err(e) => {
            push(CLAUSE, e.message);
            return;
        }
    };
    if !image.is_file {
        push(CLAUSE, "the data shall be a JPEG 2000 file, not only a codestream".into());
    }
    let stated = [image.width, image.height];
    if size != stated.map(|v| Some(i64::from(v))) {
        let [width, height] = stated;
        push(CLAUSE, format!("the JPEG 2000 data has {width} x {height} samples, unlike Width and Height"));
    }
    let colors = image.colors().len();
    if dict.get("ImageMask") == Some(&Object::Boolean(true)) {
        if image.channels.len() != 1 || image.channels[0].bits != 1 {
            push(CLAUSE, "the JPEG 2000 data of a stencil mask shall have one channel with 1 bit".into());
        }
        return;
    }
    let excluded = |space: &JpxColorSpace| matches!(space, JpxColorSpace::Enumerated(19) | JpxColorSpace::Other(_));
    if dict.contains_key("ColorSpace") {
        // An Indexed space can also replace the palette in the file.
        let indices = image.clone().without_palette().colors().len();
        if components.is_some_and(|n| n != colors && (n, indices) != (1, 1)) {
            push(CLAUSE, format!("the JPEG 2000 data has {colors} colour channels, unlike its ColorSpace"));
        }
    } else if stated_space(&image).is_none()
        && image.color_spaces.iter().all(|s| excluded(s) || matches!(s, JpxColorSpace::Icc(_)))
    {
        push(CLAUSE, "the JPEG 2000 data has no colour space that PDF permits".into());
    }
    match dict.get("SMaskInData").map(Object::as_integer) {
        None | Some(Some(0)) => {}
        Some(Some(value @ (1 | 2))) => {
            if dict.contains_key("SMask") {
                push(CLAUSE, "with SMaskInData, there shall be no SMask".into());
            }
            match mask_in_data(&image) {
                Err(e) => push(CLAUSE, e.message),
                Ok(0) => push(CLAUSE, "SMaskInData shall be 0, as the JPEG 2000 data has no opacity".into()),
                Ok(found) if found != value => {
                    push(CLAUSE, format!("SMaskInData shall be {found} for the opacity in the JPEG 2000 data"));
                }
                Ok(_) => {}
            }
        }
        Some(_) => push("8.9.5.1", "SMaskInData shall be 0, 1 or 2 (Table 87)".into()),
    }
}

/// An image with JPEG 2000 data as one with plain samples that looks the
/// same. Others stay as they are.
pub(crate) fn plain_image(objects: &mut Rewrite<'_, '_>, stream: &Stream) -> Result<Stream> {
    let Some(data) = jpx_data(objects, stream)? else { return Ok(stream.clone()) };
    let mut dict = stream.dict.clone();
    for key in ["Filter", "DecodeParms", "DL", "SMaskInData"] {
        dict.remove(key.as_bytes());
    }
    let mut image = JpxImage::read(&data)?;
    let limit = DecodeLimits::default().max_output;
    dict.set("Width", image.width);
    dict.set("Height", image.height);
    let has_one = |image: &JpxImage| image.colors().len() == 1;

    if objects.entry(&dict, "ImageMask")? == Object::Boolean(true) {
        let samples = image.decode(&data, limit)?;
        if !has_one(&samples.image) || samples.image.channels[samples.image.colors()[0]].bits != 1 {
            return Err(bad("the JPEG 2000 data of a stencil mask shall have one channel with 1 bit (7.4.9)"));
        }
        return Ok(Stream::new(dict, samples.pack(&samples.image.colors(), false).1));
    }

    let space = objects.entry(&dict, "ColorSpace")?;
    let family = match &space {
        Object::Array(items) => items.first().map_or(Ok(Object::Null), |o| objects.resolve(o))?,
        other => other.clone(),
    };
    let indexed = family.as_name().is_some_and(|n| *n == "Indexed");
    if indexed && !has_one(&image) {
        image = image.without_palette();
    }
    let mut samples = image.decode(&data, limit)?;
    let converted = space == Object::Null && is_ycc(&samples.image);
    if space == Object::Null {
        // Decode is only for a ColorSpace (Table 87).
        dict.remove(b"Decode");
        samples.ycc_to_rgb();
        let space = match stated_space(&samples.image) {
            Some(StatedSpace::Cmyk) => Object::name("DeviceCMYK"),
            Some(StatedSpace::Srgb) => {
                let chunks = ColorChunks { srgb: Some(0), ..ColorChunks::default() };
                icc_based(objects, stated_profile(&chunks, has_one(&samples.image))?)?
            }
            Some(StatedSpace::Profile(profile)) => icc_based(objects, Some(profile))?,
            None if samples.image.color_spaces.iter().any(|s| matches!(s, JpxColorSpace::Enumerated(_))) => {
                return Err(Error::unsupported(CLAUSE, "the colour space of the JPEG 2000 data is not known"));
            }
            None => Object::name(
                device_space(samples.image.colors().len())
                    .ok_or_else(|| bad("the colour space of the JPEG 2000 data is not valid (7.4.9)"))?,
            ),
        };
        dict.set("ColorSpace", space);
    }
    let colors = samples.image.colors();
    let (bits, packed) = samples.pack(&colors, !indexed);
    dict.set("BitsPerComponent", i64::from(bits));
    let greatest = |bits: u8| (1i64 << bits) - 1;

    if indexed && let Some(decode) = objects.numbers(&dict, "Decode")? {
        // It is for the number of bits in the file (8.9.5.2).
        if let [low, high] = decode[..] {
            let from = samples.image.channels[colors[0]].bits;
            let high = low + (high - low) * greatest(bits) as f64 / greatest(from) as f64;
            dict.set("Decode", crate::geometry::numbers(&[low, high]));
        }
    }
    // Opacity in the data overrides the other masks.
    let in_data = objects.entry(&stream.dict, "SMaskInData")?.as_integer().unwrap_or(0);
    if in_data != 0 {
        let found = mask_in_data(&samples.image)?;
        dict.remove(b"Mask");
        dict.remove(b"SMask");
        if found != 0 {
            let (bits, alpha) = samples.pack(&samples.image.opacities(), true);
            let mut mask = Dictionary::new()
                .with("Type", Object::name("XObject"))
                .with("Subtype", Object::name("Image"))
                .with("Width", samples.image.width)
                .with("Height", samples.image.height)
                .with("ColorSpace", Object::name("DeviceGray"))
                .with("BitsPerComponent", i64::from(bits));
            if in_data == 2 {
                if indexed || family.as_name().is_some_and(|n| *n == "Lab") {
                    return Err(Error::unsupported(CLAUSE, "premultiplied opacity in this colour space"));
                }
                // The samples were mixed with 0 (11.6.5.2).
                mask.set("Matte", Object::Array(vec![Object::Integer(0); colors.len()]));
            }
            dict.set("SMask", objects.add(Stream::new(mask, alpha)));
        }
    } else if let Object::Array(ranges) = objects.entry(&dict, "Mask")? {
        // Sample values that are transparent (8.9.6.4).
        if converted {
            return Err(Error::unsupported(CLAUSE, "colour key masking of sYCC"));
        }
        let mut out = Vec::with_capacity(ranges.len());
        for (i, value) in ranges.iter().enumerate() {
            let value = objects.resolve(value)?.as_integer();
            let value = value.ok_or_else(|| bad("a colour key shall be integers (8.9.6.4)"))?;
            let from = colors.get(i / 2).map_or(bits, |c| samples.image.channels[*c].bits);
            let top = greatest(from);
            let value = value.clamp(0, top);
            out.push(Object::Integer(if indexed || from == bits {
                value
            } else {
                // As the samples.
                (value * greatest(bits) + top / 2) / top
            }));
        }
        dict.set("Mask", Object::Array(out));
    }
    Ok(Stream::new(dict, packed))
}

fn icc_based(objects: &mut Rewrite<'_, '_>, profile: Option<IccProfile>) -> Result<Object> {
    let profile = profile.ok_or_else(|| bad("there is no ICC profile"))?;
    let mut dict = Dictionary::new().with("N", profile.components());
    if profile.color_space() == crate::icc::IccColorSpace::Lab {
        dict.set("Range", Object::Array([0, 100, -128, 127, -128, 127].map(Object::Integer).to_vec()));
    }
    let id = objects.add(telchar_filters::flate_stream(dict, profile.data()));
    Ok(Object::Array(vec![Object::name("ICCBased"), id.into()]))
}
