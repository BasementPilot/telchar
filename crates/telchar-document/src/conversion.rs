//! Colours and images for printing: from RGB to the inks of a press, with the
//! ICC profiles of both (ISO 32000-2 8.6.5.5, 10.4).
//!
//! Nothing is converted unless an application asks for it. A document in
//! [PDF/X-4](crate::DocumentBuilder::pdf_x4) with CMYK inks refuses DeviceRGB,
//! so this is a way to bring such colours into it; keeping them in RGB with
//! their profile is another, which leaves the conversion to the printer.
//!
//! ```
//! # use telchar_document::{ConversionOptions, IccProfile, InkConverter};
//! # let profile = include_bytes!("../../../tests/fixtures/icc/TelcharTestCMYK.icc");
//! let press = IccProfile::parse(profile.to_vec())?;
//! let converter = InkConverter::new(&press, ConversionOptions::default())?;
//! let [c, m, y, k] = converter.color([0.0, 0.5, 1.0]);
//! assert!(c > m && m > y && y < 0.1 && k < 0.2);
//! # Ok::<(), telchar_syntax::Error>(())
//! ```

use crate::appearance::DeviceColor;
use crate::color::ColorSpace;
use crate::graphics::RenderingIntent;
use crate::icc::{IccColorSpace, IccProfile};
use crate::icc_transform::{D50, Reverse, Transform, lightness};
use crate::image::ImageSource;
use crate::jpeg2000::{StatedSpace, stated_space};
use telchar_filters::{JpxChannel, JpxColorSpace, JpxSamples, decode_jpeg};
use telchar_images::{ColorChunks, ColorSpace as Samples, Image, JpegInfo, read_sample, row_bytes};
use telchar_syntax::{Error, ErrorKind, Result};

/// The largest image that is decoded, in bytes.
const MAX_IMAGE: usize = 1 << 29;
/// Steps of the table for grays.
const GRAYS: usize = 1024;

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// How [`InkConverter`] converts colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConversionOptions {
    /// What happens to colours that the press cannot print. The default is
    /// the relative colorimetric intent, which keeps all others as they are.
    pub intent: RenderingIntent,
    /// Black becomes the darkest colour of the press, and the dark colours
    /// next to it stay different from each other (8.6.5.9). On by default.
    /// It has no effect with the absolute colorimetric intent.
    pub black_point_compensation: bool,
    /// Black and grays (red, green and blue are equal) are printed with black
    /// ink only. A profile makes them from all four inks, which is what
    /// photographs need, but small text gets coloured edges if the plates are
    /// not exactly aligned. Off by default. It applies to images only if all
    /// of their pixels are gray, because single ones would look like holes.
    pub pure_grays: bool,
}

impl Default for ConversionOptions {
    fn default() -> Self {
        Self { intent: RenderingIntent::RelativeColorimetric, black_point_compensation: true, pure_grays: false }
    }
}

impl ConversionOptions {
    /// Uses another rendering intent.
    #[must_use]
    pub fn with_intent(mut self, intent: RenderingIntent) -> Self {
        self.intent = intent;
        self
    }

    /// Turns black point compensation off.
    #[must_use]
    pub fn without_black_point_compensation(mut self) -> Self {
        self.black_point_compensation = false;
        self
    }

    /// Prints black and grays with black ink only.
    #[must_use]
    pub fn with_pure_grays(mut self) -> Self {
        self.pure_grays = true;
        self
    }
}

/// Converts RGB colours and images to the inks of a press. The profile is
/// usually the one of the output intent.
#[derive(Debug)]
pub struct InkConverter {
    options: ConversionOptions,
    /// What DeviceRGB means.
    device: Transform,
    press: Reverse,
    /// For gray values in equal steps of L*, how much black ink it takes.
    black: Vec<f64>,
}

impl InkConverter {
    /// A converter for a profile with CMYK inks. Colours without a profile of
    /// their own are sRGB.
    ///
    /// An error if the profile is for other colours, or if it has no
    /// transformation from the CIE space to the inks.
    pub fn new(press: &IccProfile, options: ConversionOptions) -> Result<Self> {
        if press.color_space() != IccColorSpace::Cmyk {
            return Err(bad(format!("the profile is for {:?}, not for CMYK inks", press.color_space())));
        }
        let unusable = || bad("the ICC profile has no usable transformation from the CIE space (8.6.5.5)");
        let device = Self::source(&IccProfile::srgb()?, options)?;
        let reverse = Reverse::new(press, options.intent, options.black_point_compensation);
        let inks = Transform::new(press, options.intent, false).ok_or_else(unusable)?;
        Ok(Self { options, device, press: reverse.ok_or_else(unusable)?, black: black_ink(&inks) })
    }

    /// The same with another meaning of RGB colours without a profile, for
    /// example of Adobe RGB.
    pub fn with_rgb(mut self, profile: &IccProfile) -> Result<Self> {
        self.device = Self::source(profile, self.options)?;
        Ok(self)
    }

    fn source(profile: &IccProfile, options: ConversionOptions) -> Result<Transform> {
        if profile.color_space() != IccColorSpace::Rgb {
            return Err(bad(format!("the profile is for {:?}, not for RGB colours", profile.color_space())));
        }
        Transform::new(profile, options.intent, options.black_point_compensation)
            .ok_or_else(|| bad("the ICC profile of the RGB colours is damaged"))
    }

    fn inks(&self, from: &Transform, rgb: [f64; 3], pure_grays: bool) -> [f64; 4] {
        let rgb = rgb.map(|v| if v > 0.0 { v.min(1.0) } else { 0.0 });
        let xyz = from.xyz(&rgb);
        if pure_grays && rgb[0] == rgb[1] && rgb[1] == rgb[2] {
            // The profile says how light the gray is.
            let light = lightness(xyz[1] / D50[1]).clamp(0.0, 100.0) / 100.0;
            let at = light * GRAYS as f64;
            let first = (at as usize).min(GRAYS - 1);
            let (a, b) = (self.black[first], self.black[first + 1]);
            return [0.0, 0.0, 0.0, a + (b - a) * (at - first as f64)];
        }
        self.press.device(xyz).map(|v| v.clamp(0.0, 1.0))
    }

    /// The inks for a colour, each from 0 (none) to 1.
    #[must_use]
    pub fn color(&self, rgb: [f64; 3]) -> [f64; 4] {
        self.inks(&self.device, rgb, self.options.pure_grays)
    }

    /// The same for a device colour. Gray and CMYK stay as they are, because
    /// gray is black ink on a press already.
    #[must_use]
    pub fn device_color(&self, color: DeviceColor) -> DeviceColor {
        match color {
            DeviceColor::Rgb(r, g, b) => {
                let [c, m, y, k] = self.color([r, g, b]);
                DeviceColor::Cmyk(c, m, y, k)
            }
            other => other,
        }
    }

    /// An image with the inks instead of its RGB samples. The profile of the
    /// image counts, or other statements in its file, such as a gamma value.
    ///
    /// The size and the transparency stay: a colour that stands for nothing
    /// becomes an opacity. Samples have 8 bits, or 16 if the image has. Images with
    /// a palette get samples for each pixel. Gray and CMYK images are returned as
    /// they are.
    pub fn image(&self, image: &ImageSource) -> Result<ImageSource> {
        let own = image.embedded_space()?;
        let Some(rgb) = rgb_samples(image)? else { return Ok(image.clone()) };
        let own = match (&own, image) {
            (Some(ColorSpace::IccBased(profile)), _) => Some(Self::source(profile, self.options)?),
            (_, ImageSource::Jpeg2000 { info, .. }) => match stated_space(info) {
                Some(StatedSpace::Profile(profile)) => Some(Self::source(&profile, self.options)?),
                Some(StatedSpace::Srgb) => Some(Self::source(&IccProfile::srgb()?, self.options)?),
                _ => None,
            },
            _ => None,
        };
        let from = own.as_ref().unwrap_or(&self.device);
        rgb.validate()?;
        let is_fine = rgb.bits == 16;
        let (width, height) = (rgb.width as usize, rgb.height as usize);
        let mut data = Vec::with_capacity(width * height * if is_fine { 8 } else { 4 });
        // Many pixels are like some that were there before.
        let mut known: Vec<Option<([u16; 3], [u8; 8])>> = vec![None; 1 << 16];
        let greatest = f64::from((1u32 << rgb.bits) - 1);
        let palette = match &rgb.color {
            Samples::Indexed { palette } => palette.as_chunks::<3>().0,
            _ => &[],
        };
        let greatest = if palette.is_empty() { greatest } else { 255.0 };
        let pixel = |line: &[u8], x: usize| {
            if palette.is_empty() {
                return [0, 1, 2].map(|c| read_sample(line, 3 * x + c, rgb.bits));
            }
            // Indices behind the end are the last entry (8.6.6.3).
            let index = usize::from(read_sample(line, x, rgb.bits)).min(palette.len() - 1);
            palette[index].map(u16::from)
        };
        let row = row_bytes(rgb.width, rgb.color.components(), rgb.bits);
        let is_gray = |line: &[u8]| (0..width).all(|x| matches!(pixel(line, x), [r, g, b] if r == g && g == b));
        let pure_grays = self.options.pure_grays && rgb.data.chunks_exact(row).all(is_gray);
        for line in rgb.data.chunks_exact(row) {
            for x in 0..width {
                let pixel = pixel(line, x);
                let [r, g, b] = pixel.map(u32::from);
                let place = (r.wrapping_mul(0x9E37) ^ g.wrapping_mul(0x79B9_0101) ^ b.wrapping_mul(0x7F4A_7C15)) >> 8;
                let slot = &mut known[(place & 0xFFFF) as usize];
                let inks = match slot {
                    Some((color, inks)) if *color == pixel => *inks,
                    _ => {
                        let inks = self.inks(from, pixel.map(|v| f64::from(v) / greatest), pure_grays);
                        let mut out = [0; 8];
                        for (out, v) in out.as_chunks_mut::<2>().0.iter_mut().zip(inks) {
                            *out = if is_fine {
                                ((v * 65535.0 + 0.5) as u16).to_be_bytes()
                            } else {
                                [(v * 255.0 + 0.5) as u8, 0]
                            };
                        }
                        *slot = Some((pixel, out));
                        out
                    }
                };
                if is_fine {
                    data.extend(inks);
                } else {
                    data.extend([inks[0], inks[2], inks[4], inks[6]]);
                }
            }
        }
        let (alpha, alpha_bits) = opacity(&rgb);
        let bits = if is_fine { 16 } else { 8 };
        let mut out = Image::new(rgb.width, rgb.height, Samples::Cmyk, bits, data)?;
        (out.alpha, out.alpha_bits) = (alpha, alpha_bits);
        out.validate()?;
        Ok(ImageSource::Raw(out))
    }
}

/// The opacity of an image; a colour key becomes one.
fn opacity(image: &Image) -> (Option<Vec<u8>>, u8) {
    match (&image.alpha, &image.color_key) {
        (Some(alpha), _) => (Some(alpha.clone()), image.alpha_bits),
        (None, None) => (None, 8),
        (None, Some(key)) => {
            let is_key = |x, y| key.iter().enumerate().all(|(c, k)| image.sample(x, y, c) == *k);
            let pixels = (0..image.height).flat_map(|y| (0..image.width).map(move |x| (x, y)));
            (Some(pixels.map(|(x, y)| if is_key(x, y) { 0 } else { 255 }).collect()), 8)
        }
    }
}

/// The RGB samples of an image, or `None` if it has other colours.
pub(crate) fn rgb_samples(image: &ImageSource) -> Result<Option<Image>> {
    Ok(match image {
        ImageSource::Raw(raw) if matches!(raw.color, Samples::Rgb | Samples::Indexed { .. }) => Some(raw.clone()),
        ImageSource::Jpeg { info: info @ JpegInfo { components: 3, .. }, data } => {
            let decoded = decode_jpeg(data, info.plain_rgb.then_some(false), MAX_IMAGE)?;
            Some(Image::new(decoded.width, decoded.height, Samples::Rgb, 8, decoded.samples)?)
        }
        ImageSource::Jpeg2000 { info, data } if info.colors().len() == 3 => {
            if matches!(info.color_spaces.first(), Some(JpxColorSpace::Enumerated(14))) {
                return Err(bad("the JPEG 2000 file has L*a*b* colours, not RGB"));
            }
            let mut decoded = info.clone().decode(data, MAX_IMAGE)?;
            decoded.ycc_to_rgb();
            let mask = crate::jpeg2000::mask_in_data(info)?;
            if mask == 2 {
                separate_opacity(&mut decoded);
            }
            let (bits, samples) = decoded.pack(&decoded.image.colors(), true);
            let mut out = Image::new(info.width, info.height, Samples::Rgb, bits, samples)?;
            if mask != 0 {
                let (alpha_bits, alpha) = decoded.pack(&info.opacities(), true);
                if !matches!(alpha_bits, 8 | 16) {
                    let row = row_bytes(info.width, 1, alpha_bits);
                    let top = (1u16 << alpha_bits) - 1;
                    let line = |line: &[u8]| {
                        (0..info.width as usize)
                            .map(|x| (read_sample(line, x, alpha_bits) * 255 / top) as u8)
                            .collect::<Vec<_>>()
                    };
                    out.alpha = Some(alpha.chunks_exact(row).flat_map(line).collect());
                } else {
                    (out.alpha, out.alpha_bits) = (Some(alpha), alpha_bits);
                }
            }
            out.color_chunks = ColorChunks::default();
            Some(out)
        }
        _ => None,
    })
}

/// The colours themselves, instead of those mixed with black according to
/// their opacity.
fn separate_opacity(image: &mut JpxSamples) {
    let [opacity] = image.image.opacities()[..] else { return };
    let value = |channel: JpxChannel, v: i32| {
        let half = if channel.signed { 1i64 << (channel.bits - 1) } else { 0 };
        (i64::from(v) + half) as f64 / ((1i64 << channel.bits) - 1) as f64
    };
    for c in image.image.colors() {
        let channel = image.image.channels[c];
        for at in 0..image.samples[c].len() {
            let alpha = value(image.image.channels[opacity], image.samples[opacity][at]);
            let color = value(channel, image.samples[c][at]);
            let color = if alpha > 0.0 { (color / alpha).clamp(0.0, 1.0) } else { 0.0 };
            let half = if channel.signed { 1i64 << (channel.bits - 1) } else { 0 };
            let top = ((1i64 << channel.bits) - 1) as f64;
            image.samples[c][at] = ((color * top).round() as i64 - half) as i32;
        }
    }
}

/// For each lightness from that of black ink alone to that of paper, how much
/// black ink gives it.
fn black_ink(inks: &Transform) -> Vec<f64> {
    let light = |k: f64| lightness(inks.xyz(&[0.0, 0.0, 0.0, k])[1] / D50[1]);
    let (paper, black) = (light(0.0), light(1.0));
    let find = |i: usize| {
        let wanted = black + (paper - black) * i as f64 / GRAYS as f64;
        let (mut less, mut more) = (0.0, 1.0);
        for _ in 0..30 {
            let middle = (less + more) / 2.0;
            if light(middle) > wanted { less = middle } else { more = middle }
        }
        (less + more) / 2.0
    };
    let mut out: Vec<f64> = (0..=GRAYS).map(find).collect();
    // Exactly, whatever the curve does.
    (out[0], out[GRAYS]) = (1.0, 0.0);
    out
}
