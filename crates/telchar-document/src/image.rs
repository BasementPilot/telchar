//! Image XObjects (ISO 32000-2 8.9.5), soft masks (11.6.5.2), colour key
//! masks (8.9.6.4), Indexed colour spaces (8.6.6.3) and JPEG pass-through
//! (7.4.8), stencil and explicit masks (8.9.6.2, 8.9.6.3).

use crate::icc::{IccColorSpace, IccProfile};
use telchar_filters::{PredictorParams, encode_png, encode_zlib};
use telchar_images::{ColorSpace, Image, JpegInfo, StencilMask, inspect_jpeg};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Object, PdfString, Result, Stream};

/// An image ready to be embedded.
#[derive(Debug, Clone, PartialEq)]
pub enum ImageSource {
    /// Decoded samples (from PNG or built in memory).
    Raw(Image),
    /// A baseline or progressive JPEG file, embedded unchanged with DCTDecode.
    Jpeg {
        /// The marker information.
        info: JpegInfo,
        /// The JPEG file.
        data: Vec<u8>,
    },
}

impl ImageSource {
    /// Detects PNG or JPEG data and prepares it for embedding.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        if telchar_images::is_png(data) {
            Ok(Self::Raw(telchar_images::decode_png(data, telchar_images::DEFAULT_MAX_PIXELS)?))
        } else if telchar_images::is_jpeg(data) {
            Ok(Self::Jpeg { info: inspect_jpeg(data)?, data: data.to_vec() })
        } else {
            Err(Error::new(ErrorKind::InvalidContent, "image data is neither PNG nor JPEG"))
        }
    }

    /// Width and height in samples.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Raw(i) => (i.width, i.height),
            Self::Jpeg { info, .. } => (u32::from(info.width), u32::from(info.height)),
        }
    }

    /// The ICC profile in the file, which is not checked yet.
    #[must_use]
    pub fn icc_profile(&self) -> Option<&[u8]> {
        match self {
            Self::Raw(image) => image.icc_profile.as_deref(),
            Self::Jpeg { info, .. } => info.icc_profile.as_deref(),
        }
    }

    /// The image without its ICC profile, so that its colours are those of
    /// the device.
    #[must_use]
    pub fn without_icc_profile(mut self) -> Self {
        match &mut self {
            Self::Raw(image) => image.icc_profile = None,
            Self::Jpeg { info, .. } => info.icc_profile = None,
        }
        self
    }

    /// The colour space of the embedded profile.
    pub(crate) fn embedded_space(&self) -> Result<Option<crate::color::ColorSpace>> {
        let Some(data) = self.icc_profile() else { return Ok(None) };
        let expected = match self {
            Self::Raw(Image { color: ColorSpace::Gray, .. })
            | Self::Jpeg { info: JpegInfo { components: 1, .. }, .. } => IccColorSpace::Gray,
            Self::Raw(Image { color: ColorSpace::Cmyk, .. })
            | Self::Jpeg { info: JpegInfo { components: 4, .. }, .. } => IccColorSpace::Cmyk,
            _ => IccColorSpace::Rgb,
        };
        let unusable = |e: Error| {
            let m = format!("the ICC profile of the image cannot be used ({e}); without_icc_profile removes it");
            Error::new(e.kind, m)
        };
        let profile = IccProfile::parse(data).map_err(unusable)?;
        if profile.color_space() != expected {
            let m = format!("it is for {:?}, the image has {expected:?} samples", profile.color_space());
            return Err(unusable(Error::new(ErrorKind::InvalidContent, m)));
        }
        Ok(Some(crate::color::ColorSpace::IccBased(profile)))
    }
}

fn color_space_object(c: &ColorSpace) -> Object {
    match c {
        ColorSpace::Gray => Object::name("DeviceGray"),
        ColorSpace::Rgb => Object::name("DeviceRGB"),
        ColorSpace::Cmyk => Object::name("DeviceCMYK"),
        ColorSpace::Indexed { palette } => Object::Array(vec![
            Object::name("Indexed"),
            Object::name("DeviceRGB"),
            Object::from(palette.len() / 3 - 1),
            PdfString::hex(palette.clone()).into(),
        ]),
    }
}

/// The colour space of the image's samples when its colours are given in
/// `space`.
pub(crate) fn sample_space(source: &ImageSource, space: &crate::color::ColorSpace) -> Result<crate::color::ColorSpace> {
    use crate::color::ColorSpace as Space;
    let (components, samples) = match source {
        ImageSource::Raw(Image { color: ColorSpace::Indexed { palette }, .. }) => {
            (3, Space::Indexed { base: Box::new(space.clone()), lookup: palette.clone() })
        }
        ImageSource::Raw(i) => (i.color.components(), space.clone()),
        ImageSource::Jpeg { info, .. } => (usize::from(info.components), space.clone()),
    };
    if matches!(space, Space::Pattern(_)) || space.components() != components {
        return Err(Error::new(
            ErrorKind::InvalidContent,
            format!("the image has {components} colour components, {} has {}", space.family(), space.components()),
        ));
    }
    Ok(samples)
}

/// Encodes packed samples: Flate with PNG prediction (Predictor 15) when
/// compression is on (7.4.4.4), raw otherwise.
fn sample_stream(
    mut dict: Dictionary,
    data: &[u8],
    width: u32,
    components: usize,
    bits: u8,
    compress: bool,
) -> Result<Stream> {
    if !compress {
        return Ok(Stream::new(dict, data.to_vec()));
    }
    let params = PredictorParams {
        predictor: 15,
        colors: components,
        bits_per_component: usize::from(bits),
        columns: width as usize,
    };
    let predicted = encode_png(data, &params)?;
    let compressed = encode_zlib(&predicted, telchar_filters::Level::Default);
    dict.set("Filter", Object::name("FlateDecode"));
    dict.set(
        "DecodeParms",
        Dictionary::new()
            .with("Predictor", 15)
            .with("Colors", components)
            .with("BitsPerComponent", i64::from(bits))
            .with("Columns", width),
    );
    Ok(Stream::new(dict, compressed))
}

fn base_dict(width: u32, height: u32) -> Dictionary {
    Dictionary::new()
        .with("Type", Object::name("XObject"))
        .with("Subtype", Object::name("Image"))
        .with("Width", width)
        .with("Height", height)
}

/// Builds the image XObject stream and, if needed, its soft mask stream.
/// `add_smask` stores the soft mask and returns its reference.
pub(crate) fn image_streams(
    source: &ImageSource,
    space: Option<Object>,
    compress: bool,
    mut add_smask: impl FnMut(Stream) -> telchar_syntax::ObjectId,
) -> Result<Stream> {
    match source {
        ImageSource::Jpeg { info, data } => {
            let mut dict = base_dict(u32::from(info.width), u32::from(info.height))
                .with(
                    "ColorSpace",
                    space.unwrap_or_else(|| {
                        Object::name(match info.components {
                            1 => "DeviceGray",
                            3 => "DeviceRGB",
                            _ => "DeviceCMYK",
                        })
                    }),
                )
                .with("BitsPerComponent", 8)
                .with("Filter", Object::name("DCTDecode"));
            if info.components == 4 && info.adobe_transform.is_some() {
                // Adobe-written CMYK JPEGs store inverted values.
                dict.set(
                    "Decode",
                    Object::Array([1, 0, 1, 0, 1, 0, 1, 0].iter().map(|&v| Object::Integer(v)).collect()),
                );
            }
            if info.plain_rgb {
                // Table 13: without it, YCbCr would be assumed.
                dict.set("DecodeParms", Dictionary::new().with("ColorTransform", 0));
            }
            Ok(Stream::new(dict, data.clone()))
        }
        ImageSource::Raw(img) => {
            img.validate()?;
            let mut dict = base_dict(img.width, img.height)
                .with("ColorSpace", space.unwrap_or_else(|| color_space_object(&img.color)))
                .with("BitsPerComponent", i64::from(img.bits));
            if let Some(key) = &img.color_key {
                // Colour key mask: [min1 max1 ... minn maxn] (8.9.6.4).
                dict.set(
                    "Mask",
                    Object::Array(
                        key.iter().flat_map(|&k| [Object::from(u32::from(k)), Object::from(u32::from(k))]).collect(),
                    ),
                );
            }
            if let Some(alpha) = &img.alpha {
                let smask_dict = base_dict(img.width, img.height)
                    .with("ColorSpace", Object::name("DeviceGray"))
                    .with("BitsPerComponent", i64::from(img.alpha_bits));
                let smask = sample_stream(smask_dict, alpha, img.width, 1, img.alpha_bits, compress)?;
                dict.set("SMask", add_smask(smask));
            }
            sample_stream(dict, &img.data, img.width, img.color.components(), img.bits, compress)
        }
    }
}

/// The image XObject of a stencil mask (8.9.6.2).
pub(crate) fn stencil_stream(mask: &StencilMask, compress: bool) -> Result<Stream> {
    mask.validate()?;
    let mut dict = base_dict(mask.width, mask.height).with("ImageMask", true).with("BitsPerComponent", 1);
    if mask.painted {
        // By default, samples with the value 0 are painted.
        dict.set("Decode", Object::Array(vec![1.into(), 0.into()]));
    }
    sample_stream(dict, &mask.data, mask.width, 1, 1, compress)
}

/// Whether a stream with these entries is an image XObject.
pub(crate) fn is_image_dictionary(dict: &Dictionary) -> bool {
    dict.get_name("Subtype").is_some_and(|s| *s == "Image")
}

pub(crate) fn is_image(object: Option<&IndirectBody>) -> bool {
    matches!(object, Some(IndirectBody::Stream(s)) if is_image_dictionary(&s.dict))
}

/// Whether an object is the image XObject of a stencil mask.
pub(crate) fn is_stencil(object: Option<&IndirectBody>) -> bool {
    is_image(object)
        && matches!(object, Some(IndirectBody::Stream(s)) if s.dict.get("ImageMask") == Some(&Object::Boolean(true)))
}
