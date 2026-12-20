//! Image XObjects (ISO 32000-2 8.9.5), soft masks (11.6.5.2), colour key
//! masks (8.9.6.4), Indexed colour spaces (8.6.6.3), stencil and explicit
//! masks (8.9.6.2, 8.9.6.3), and data that are embedded as they are: JPEG
//! (7.4.8), facsimile (7.4.6), JBIG2 (7.4.7) and JPEG 2000 (7.4.9).

use crate::geometry::numbers;
use crate::graphics::RenderingIntent;
use crate::icc::{IccColorSpace, IccProfile};
use crate::image_color::{code_point_profile, stated_intent, stated_profile};
use crate::optional::OptionalContent;
use telchar_filters::{
    CcittParams, DecodeLimits, Jbig2Image, JpxColorSpace, JpxImage, PredictorParams, decode_ccitt, decode_jbig2,
    encode_ccitt, encode_png, encode_zlib, jp2_from_codestream,
};
use telchar_images::{ColorChunks, ColorSpace, Image, JpegInfo, StencilMask, TiffFile, inspect_jpeg};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Object, ObjectId, PdfString, Result, Stream};

/// An image ready to be embedded.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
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
    /// A black-and-white image in facsimile coding, see [`ImageSource::fax`].
    Fax {
        /// The size and the coding. `rows` is known.
        params: CcittParams,
        /// The coded lines.
        data: Vec<u8>,
    },
    /// A black-and-white image as JBIG2 data, see [`ImageSource::jbig2`].
    Jbig2(Jbig2Image),
    /// A JPEG 2000 file, see [`ImageSource::jpeg2000`].
    Jpeg2000 {
        /// What the file says about the image.
        info: JpxImage,
        /// The file.
        data: Vec<u8>,
    },
}

/// How an image is painted, apart from its samples (Table 87), for
/// [`DocumentBuilder::add_image_with`](crate::DocumentBuilder::add_image_with).
/// The default is what [`add_image`](crate::DocumentBuilder::add_image) does.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageOptions {
    /// The colour space of the samples, instead of the one in the file. It
    /// has as many components as the image. For an image with a palette it
    /// replaces the space of the palette.
    pub space: Option<crate::color::ColorSpace>,
    /// A stencil mask: the image is only painted where the mask is
    /// (8.9.6.3). See [`add_masked_image`](crate::DocumentBuilder::add_masked_image).
    pub mask: Option<ObjectId>,
    /// The opacity of the image, for example of a JPEG file: a gray image
    /// without transparency, which may have another size (11.6.5.2).
    pub soft_mask: Option<Image>,
    /// The samples are already mixed with this colour according to their
    /// opacity, for example with black for premultiplied alpha (`Matte`). It
    /// has one value for each component of the colour space, for an image
    /// with a palette for those of the space of the palette. Telchar
    /// does not mix them.
    pub matte: Option<Vec<f64>>,
    /// The values for the least and the greatest sample of each component
    /// (8.9.5.2), such as `[1.0, 0.0]` for a negative. For images with a palette
    /// they are indices.
    pub decode: Option<Vec<f64>>,
    /// Asks for smooth transitions between samples when the image is
    /// enlarged (8.9.5.3). It is a hint: some readers ignore it.
    pub interpolate: bool,
    /// The rendering intent, instead of the one in the graphics state.
    pub intent: Option<RenderingIntent>,
    /// Other versions of the image, for example for printing (8.9.5.4).
    pub alternates: Vec<AlternateImage>,
}

/// Another version of an image (Table 89).
#[derive(Debug, Clone, PartialEq)]
pub struct AlternateImage {
    /// The image or stencil mask, which has no versions itself.
    pub image: ObjectId,
    /// Whether it is printed instead of the image. This applies to one
    /// version at most, and not if the image itself belongs to a layer.
    pub for_printing: bool,
    /// When this version can be used: if the image itself belongs to a layer
    /// that is off, the first visible version replaces it.
    pub visibility: Option<OptionalContent>,
}

impl AlternateImage {
    /// A version for printing.
    #[must_use]
    pub fn for_printing(image: ObjectId) -> Self {
        Self { image, for_printing: true, visibility: None }
    }
}

impl ImageSource {
    /// Detects PNG, JPEG, JPEG 2000, JBIG2, TIFF, GIF, BMP or WebP data and prepares
    /// it for embedding. Of files with several pages it takes the first one;
    /// [`Jbig2Image::from_file`] and [`ImageSource::tiff_page`] are for others.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        if telchar_images::is_png(data) {
            Ok(Self::Raw(telchar_images::decode_png(data, telchar_images::DEFAULT_MAX_PIXELS)?))
        } else if telchar_images::is_jpeg(data) {
            Ok(Self::Jpeg { info: inspect_jpeg(data)?, data: data.to_vec() })
        } else if Jbig2Image::is_file(data) {
            Self::jbig2(Jbig2Image::from_file(data, 1)?)
        } else if JpxImage::is_jpx(data) {
            Self::jpeg2000(data.to_vec())
        } else if telchar_images::is_tiff(data) {
            Self::tiff_page(&TiffFile::parse(data)?, 0)
        } else if telchar_images::is_gif(data) {
            Ok(Self::Raw(telchar_images::decode_gif(data, telchar_images::DEFAULT_MAX_PIXELS)?))
        } else if telchar_images::is_bmp(data) {
            Ok(Self::Raw(telchar_images::decode_bmp(data, telchar_images::DEFAULT_MAX_PIXELS)?))
        } else if telchar_images::is_webp(data) {
            Ok(Self::Raw(telchar_images::decode_webp(data, telchar_images::DEFAULT_MAX_PIXELS)?))
        } else {
            let formats = "PNG, JPEG, JPEG 2000, JBIG2, TIFF, GIF, BMP or WebP";
            Err(Error::new(ErrorKind::InvalidContent, format!("the data is not an image: {formats}")))
        }
    }

    /// A page of a TIFF file, counted from 0, without loss. Facsimiles become
    /// Group 4 data, and a page that is a single JPEG image is embedded as it
    /// is. All others are decoded.
    pub fn tiff_page(file: &TiffFile<'_>, page: usize) -> Result<Self> {
        if let Some(data) = file.jpeg(page)? {
            let mut info = inspect_jpeg(&data)?;
            info.icc_profile = file.icc_profile(page)?.or(info.icc_profile);
            return Ok(Self::Jpeg { info, data });
        }
        let image = file.decode(page, telchar_images::DEFAULT_MAX_PIXELS)?;
        if file.is_fax(page) && image.icc_profile.is_none() {
            return Self::to_fax(&image);
        }
        Ok(Self::Raw(image))
    }

    /// Facsimile data (CCITT Group 3 or 4) to be embedded as they are, for
    /// example a strip of a TIFF file. They are decoded once to see that they
    /// are complete. If `rows` is 0, the height follows from the data.
    ///
    /// The image is gray: black and white have their usual meaning, and
    /// `black_is_1` has no effect. [`add_stencil_image`] paints its black
    /// pixels in any colour.
    ///
    /// [`add_stencil_image`]: crate::DocumentBuilder::add_stencil_image
    pub fn fax(data: Vec<u8>, mut params: CcittParams) -> Result<Self> {
        params.black_is_1 = false;
        let pixels = decode_ccitt(&data, &params, DecodeLimits::default().max_output)?;
        let rows = pixels.len() / telchar_images::row_bytes(params.columns, 1, 1);
        if rows == 0 || (params.rows != 0 && params.rows as usize != rows) {
            return Err(bad(format!("the fax data has {rows} lines, not {}", params.rows)));
        }
        params.rows = u32::try_from(rows).map_err(|_| bad("the fax data has too many lines"))?;
        Ok(Self::Fax { params, data })
    }

    /// Codes a black-and-white image as Group 4 data, which are often smaller
    /// than with the usual compression. The image is gray with 1 bit, and
    /// has neither transparency nor stated colours.
    pub fn to_fax(image: &Image) -> Result<Self> {
        image.validate()?;
        let plain = image.color == ColorSpace::Gray
            && image.bits == 1
            && image.alpha.is_none()
            && image.color_key.is_none()
            && image.icc_profile.is_none()
            && image.color_chunks == ColorChunks::default();
        if !plain {
            return Err(bad("only plain gray images with 1 bit can be facsimile data (7.4.6)"));
        }
        let params = CcittParams::group4(image.width, image.height);
        Ok(Self::Fax { data: encode_ccitt(&image.data, &params)?, params })
    }

    /// JBIG2 data to be embedded as they are. They are decoded once to see
    /// that they are complete. Pages of a file share their global segments.
    pub fn jbig2(image: Jbig2Image) -> Result<Self> {
        let pixels = decode_jbig2(&image.data, image.globals.as_deref(), DecodeLimits::default().max_output)?;
        let length = telchar_images::row_bytes(image.width, 1, 1).checked_mul(image.height as usize);
        if length != Some(pixels.len()) {
            return Err(bad("the JBIG2 data do not have the stated size"));
        }
        Ok(Self::Jbig2(image))
    }

    /// A JPEG 2000 file (JP2, or JPX with the features that PDF permits) to be
    /// embedded as it is. A codestream alone becomes a file if it has one
    /// component (gray) or three (sRGB). The headers and the division
    /// into tiles are checked, the samples are not decoded.
    ///
    /// The colour space is the one in the file, unless the document states
    /// another; opacity in the file takes effect.
    pub fn jpeg2000(mut data: Vec<u8>) -> Result<Self> {
        let mut info = JpxImage::read(&data)?;
        if !info.is_file {
            data = jp2_from_codestream(&data)?;
            info = JpxImage::read(&data)?;
        }
        if info.colors().is_empty() {
            return Err(bad("the JPEG 2000 file has no colour channels (7.4.9)"));
        }
        crate::jpeg2000::mask_in_data(&info)?;
        Ok(Self::Jpeg2000 { info, data })
    }

    /// Width and height in samples.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Raw(i) => (i.width, i.height),
            Self::Jpeg { info, .. } => (u32::from(info.width), u32::from(info.height)),
            Self::Fax { params, .. } => (params.columns, params.rows),
            Self::Jbig2(image) => (image.width, image.height),
            Self::Jpeg2000 { info, .. } => (info.width, info.height),
        }
    }

    /// How many numbers a sample has.
    pub(crate) fn sample_components(&self) -> usize {
        match self {
            Self::Raw(image) => image.color.components(),
            Self::Jpeg { info, .. } => usize::from(info.components),
            Self::Fax { .. } | Self::Jbig2(_) => 1,
            Self::Jpeg2000 { info, .. } => info.colors().len(),
        }
    }

    /// How many numbers a colour has.
    pub(crate) fn color_components(&self) -> usize {
        match self {
            Self::Raw(Image { color: ColorSpace::Indexed { .. }, .. }) => 3,
            _ => self.sample_components(),
        }
    }

    /// Whether the image itself has an opacity or a colour key.
    pub(crate) fn is_transparent(&self) -> bool {
        match self {
            Self::Raw(image) => image.alpha.is_some() || image.color_key.is_some(),
            Self::Jpeg2000 { info, .. } => !info.opacities().is_empty(),
            _ => false,
        }
    }

    /// The ICC profile in the file, which is not checked yet.
    #[must_use]
    pub fn icc_profile(&self) -> Option<&[u8]> {
        match self {
            Self::Raw(image) => image.icc_profile.as_deref(),
            Self::Jpeg { info, .. } => info.icc_profile.as_deref(),
            Self::Fax { .. } | Self::Jbig2(_) => None,
            Self::Jpeg2000 { info, .. } => match info.color_spaces.first() {
                Some(JpxColorSpace::Icc(profile)) => Some(profile),
                _ => None,
            },
        }
    }

    /// The image without its ICC profile and other statements about its
    /// colours, so that they are those of the device. Only the colour space sYCC
    /// of JPEG 2000 files stays, as no other space has such samples.
    #[must_use]
    pub fn without_icc_profile(mut self) -> Self {
        match &mut self {
            Self::Raw(image) => {
                image.icc_profile = None;
                image.color_chunks = ColorChunks::default();
            }
            Self::Jpeg { info, .. } => info.icc_profile = None,
            Self::Fax { .. } | Self::Jbig2(_) => {}
            Self::Jpeg2000 { info, .. } => {
                if !crate::jpeg2000::is_ycc(info) {
                    info.color_spaces.clear();
                }
            }
        }
        self
    }

    /// Whether the file says what its colours mean.
    pub(crate) fn has_stated_colors(&self) -> bool {
        self.icc_profile().is_some() || matches!(self, Self::Raw(image) if image.color_chunks != ColorChunks::default())
    }

    /// The rendering intent in the file.
    pub(crate) fn stated_intent(&self) -> Option<RenderingIntent> {
        match self {
            // Other statements precede the one about sRGB.
            Self::Raw(image) if image.icc_profile.is_none() && image.color_chunks.code_points.is_none() => {
                stated_intent(&image.color_chunks)
            }
            _ => None,
        }
    }

    /// The colour space of the embedded profile, or of other statements in
    /// the file.
    pub(crate) fn embedded_space(&self) -> Result<Option<crate::color::ColorSpace>> {
        if let Self::Jpeg2000 { info, .. } = self {
            // The file itself says it.
            return if info.color_spaces.is_empty() || crate::jpeg2000::stated_space(info).is_some() {
                Ok(None)
            } else {
                Err(bad("PDF does not permit the colour space of the JPEG 2000 file, or it is not known (7.4.9); \
                     state one, or without_icc_profile ignores it"))
            };
        }
        if let Self::Raw(image) = self {
            let gray = image.color == ColorSpace::Gray;
            let stated = match (code_point_profile(&image.color_chunks, gray), &image.icc_profile) {
                (None, Some(_)) => None,
                // PNG files do not have CMYK samples.
                _ if image.color == ColorSpace::Cmyk => None,
                _ => stated_profile(&image.color_chunks, gray).map_err(|e| {
                    let m = format!("the colours of the image are not known ({e}); without_icc_profile ignores that");
                    Error::new(e.kind, m)
                })?,
            };
            if let Some(profile) = stated {
                return Ok(Some(crate::color::ColorSpace::IccBased(profile)));
            }
        }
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
        other => (other.sample_components(), space.clone()),
    };
    if matches!(source, ImageSource::Jpeg2000 { info, .. } if crate::jpeg2000::is_ycc(info)) {
        return Err(bad("the samples of the JPEG 2000 file are sYCC, not colours of another space (7.4.9)"));
    }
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
    // A hint for readers (Table 5).
    dict.set("DL", data.len());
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

/// The image of a soft mask (Table 143).
fn soft_mask_stream((width, height): (u32, u32), bits: u8, data: &[u8], compress: bool) -> Result<Stream> {
    let dict = base_dict(width, height)
        .with("ColorSpace", Object::name("DeviceGray"))
        .with("BitsPerComponent", i64::from(bits));
    sample_stream(dict, data, width, 1, bits, compress)
}

/// Builds the image XObject stream and, if needed, its soft mask stream.
/// `add_smask` stores the soft mask and returns its reference.
pub(crate) fn image_streams(
    source: &ImageSource,
    space: Option<Object>,
    compress: bool,
    mut add_smask: impl FnMut(Stream) -> ObjectId,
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
        ImageSource::Fax { .. } | ImageSource::Jbig2(_) => {
            let (dict, data) = bilevel_stream(source)?;
            let space = space.unwrap_or_else(|| Object::name("DeviceGray"));
            Ok(Stream::new(dict.with("ColorSpace", space), data))
        }
        ImageSource::Jpeg2000 { info, data } => {
            let mut dict = base_dict(info.width, info.height).with("Filter", Object::name("JPXDecode"));
            let space = match space {
                None if info.color_spaces.is_empty() => {
                    let name = crate::jpeg2000::device_space(info.colors().len());
                    Some(Object::name(name.ok_or_else(|| bad("no device colour space fits the JPEG 2000 file"))?))
                }
                space => space,
            };
            if let Some(space) = space {
                dict.set("ColorSpace", space);
            }
            // It has no effect (Table 87), but some readers need it for palettes.
            let mut bits = info.colors().into_iter().map(|c| info.channels[c].bits);
            if let Some(first @ (1 | 2 | 4 | 8 | 16)) = bits.next()
                && bits.all(|b| b == first)
            {
                dict.set("BitsPerComponent", i64::from(first));
            }
            let mask = crate::jpeg2000::mask_in_data(info)?;
            if mask != 0 {
                dict.set("SMaskInData", mask);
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
                let size = (img.width, img.height);
                dict.set("SMask", add_smask(soft_mask_stream(size, img.alpha_bits, alpha, compress)?));
            }
            sample_stream(dict, &img.data, img.width, img.color.components(), img.bits, compress)
        }
    }
}

/// The entries and the data of a black-and-white image that is coded. Black
/// is 0. The entry for global segments is up to the caller.
fn bilevel_stream(source: &ImageSource) -> Result<(Dictionary, Vec<u8>)> {
    let (width, height) = source.size();
    let dict = base_dict(width, height).with("BitsPerComponent", 1);
    Ok(match source {
        ImageSource::Fax { params, data } => {
            let params = CcittParams { black_is_1: false, ..params.clone() }.to_dict();
            let dict = dict.with("Filter", Object::name("CCITTFaxDecode"));
            (if params.is_empty() { dict } else { dict.with("DecodeParms", params) }, data.clone())
        }
        ImageSource::Jbig2(image) => (dict.with("Filter", Object::name("JBIG2Decode")), image.data.clone()),
        ImageSource::Jpeg2000 { info, data } => {
            if info.channels.len() != 1 || info.channels[0].bits != 1 || info.channels[0].signed {
                return Err(bad("JPEG 2000 data of a stencil mask shall have one channel with 1 bit (7.4.9)"));
            }
            (dict.with("Filter", Object::name("JPXDecode")), data.clone())
        }
        _ => return Err(bad("only facsimile, JBIG2 and JPEG 2000 data can be a stencil mask as they are (8.9.6.2)")),
    })
}

/// The image XObject of a stencil mask that paints the black pixels.
pub(crate) fn stencil_image_stream(source: &ImageSource) -> Result<Stream> {
    let (dict, data) = bilevel_stream(source)?;
    Ok(Stream::new(dict.with("ImageMask", true), data))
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

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// Checks a `Decode` array for a number of components (8.9.5.2).
pub(crate) fn decode_array(decode: &[f64], components: usize) -> Result<Object> {
    if decode.len() != 2 * components || decode.iter().any(|v| !v.is_finite()) {
        return Err(bad(format!("Decode needs {} finite numbers for this image (8.9.5.2)", 2 * components)));
    }
    Ok(numbers(decode))
}

impl ImageOptions {
    /// The image of the soft mask, after the checks of Table 143.
    pub(crate) fn soft_mask_stream(&self, image: &ImageSource, compress: bool) -> Result<Option<Stream>> {
        let Some(mask) = &self.soft_mask else { return Ok(None) };
        mask.validate()?;
        if mask.color != ColorSpace::Gray || mask.alpha.is_some() || mask.color_key.is_some() {
            return Err(bad("a soft mask shall be a gray image without transparency (Table 143)"));
        }
        if self.mask.is_some() || image.is_transparent() {
            return Err(bad("the image has another mask already, which a soft mask would replace (Table 87)"));
        }
        soft_mask_stream((mask.width, mask.height), mask.bits, &mask.data, compress).map(Some)
    }

    /// The matte colour, after the checks of 11.6.5.2. `ranges` are those of
    /// the colour space, or of the one of the palette.
    pub(crate) fn matte(&self, image: &ImageSource, ranges: &[[f64; 2]]) -> Result<Option<Object>> {
        let Some(matte) = &self.matte else { return Ok(None) };
        let own = matches!(image, ImageSource::Raw(i) if i.alpha.is_some());
        match &self.soft_mask {
            Some(mask) if (mask.width, mask.height) != image.size() => {
                return Err(bad("with a matte colour, the soft mask shall have the size of the image (Table 143)"));
            }
            None if !own => return Err(bad("a matte colour needs a soft mask (11.6.5.2)")),
            _ => {}
        }
        let valid =
            matte.len() == ranges.len() && matte.iter().zip(ranges).all(|(v, [low, high])| (low..=high).contains(&v));
        if !valid {
            return Err(bad("the matte colour shall be a colour in the space of the image (Table 144)"));
        }
        if let ImageSource::Raw(image) = image
            && self.decode.is_none()
            && ranges.iter().all(|r| *r == [0.0, 1.0])
            && !self.is_mixed(image, matte)
        {
            return Err(bad("the samples are not mixed with the matte colour according to their opacity (11.6.5.2)"));
        }
        Ok(Some(numbers(matte)))
    }

    /// Whether all samples can be mixtures of a colour with the matte
    /// colour: the nearer, the less opaque. Colours of palettes are not
    /// examined.
    fn is_mixed(&self, image: &Image, matte: &[f64]) -> bool {
        if matches!(image.color, ColorSpace::Indexed { .. }) {
            return true;
        }
        let greatest = |bits: u8| f64::from((1u32 << bits) - 1);
        let (alpha, bits) = match (&image.alpha, &self.soft_mask) {
            (Some(alpha), _) => (alpha, image.alpha_bits),
            (None, Some(mask)) => (&mask.data, mask.bits),
            _ => return true,
        };
        let row = telchar_images::row_bytes(image.width, 1, bits);
        // Both values are rounded.
        let slack = 1.0 / greatest(image.bits) + 1.0 / greatest(bits);
        (0..image.height).all(|y| {
            let Some(line) = alpha.get(y as usize * row..) else { return true };
            (0..image.width).all(|x| {
                let alpha = f64::from(telchar_images::read_sample(line, x as usize, bits)) / greatest(bits);
                matte.iter().enumerate().all(|(c, m)| {
                    let sample = f64::from(image.sample(x, y, c)) / greatest(image.bits);
                    (m * (1.0 - alpha) - slack..=m + alpha * (1.0 - m) + slack).contains(&sample)
                })
            })
        })
    }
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
