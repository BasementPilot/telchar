//! Colours of pictures that are changed: grey, two colours, brightness,
//! contrast and saturation (ADR 0059).
//!
//! The formulas are those of the CSS filter functions `grayscale`,
//! `brightness`, `contrast` and `saturate` (Filter Effects Module Level 1,
//! 13.2), applied to the sRGB values, as browsers apply them. The result
//! has samples instead of the data of a file.

use crate::image::ImageSource;
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{Error, ErrorKind, Result};

/// The weights of red, green and blue for grey (Rec. 709).
const LUMA: [f64; 3] = [0.2126, 0.7152, 0.0722];

/// Changes of the colours of a picture, for [`ImageSource::adjusted`].
/// They apply in this order; 1 changes nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorAdjustment {
    /// Multiplies all values: 0 is black, 2 twice as bright.
    pub brightness: f64,
    /// Moves values away from the middle grey (above 1) or towards it.
    pub contrast: f64,
    /// 0 is grey, above 1 the colours are stronger.
    pub saturation: f64,
}

impl Default for ColorAdjustment {
    fn default() -> Self {
        Self { brightness: 1.0, contrast: 1.0, saturation: 1.0 }
    }
}

impl ColorAdjustment {
    fn check(&self) -> Result<()> {
        let values = [self.brightness, self.contrast, self.saturation];
        if values.iter().all(|v| v.is_finite() && (0.0..=100.0).contains(v)) {
            Ok(())
        } else {
            Err(bad("brightness, contrast and saturation shall be from 0 to 100"))
        }
    }

    fn apply(&self, rgb: [f64; 3]) -> [f64; 3] {
        let clamp = |v: f64| v.clamp(0.0, 1.0);
        let rgb = rgb.map(|v| clamp(v * self.brightness));
        let rgb = rgb.map(|v| clamp((v - 0.5) * self.contrast + 0.5));
        saturated(rgb, self.saturation)
    }
}

/// The matrix of `saturate` (13.2.4 and feColorMatrix, 15.10).
fn saturated([r, g, b]: [f64; 3], s: f64) -> [f64; 3] {
    let row = |own: usize| {
        let mut sum = 0.0;
        for (i, (&weight, value)) in [0.213, 0.715, 0.072].iter().zip([r, g, b]).enumerate() {
            let factor = if i == own { weight + (1.0 - weight) * s } else { weight - weight * s };
            sum += factor * value;
        }
        sum.clamp(0.0, 1.0)
    };
    [row(0), row(1), row(2)]
}

fn bad(message: &str) -> Error {
    Error::new(ErrorKind::InvalidContent, message)
}

fn checked_color(color: [f64; 3]) -> Result<[f64; 3]> {
    if color.iter().all(|v| (0.0..=1.0).contains(v)) {
        Ok(color)
    } else {
        Err(bad("the components of a colour shall be from 0 to 1"))
    }
}

fn to_byte(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The grey value of a pixel.
fn luma(pixel: &[u8; 3]) -> f64 {
    LUMA.iter().zip(pixel).map(|(weight, v)| weight * f64::from(*v) / 255.0).sum::<f64>().clamp(0.0, 1.0)
}

impl ImageSource {
    /// The picture in grey, with one channel, as `grayscale(1)` of CSS.
    /// Transparency stays.
    pub fn grayscale(&self) -> Result<Self> {
        let plain = self.plain_pixels()?;
        let data = plain.data.as_chunks::<3>().0.iter().map(|pixel| to_byte(luma(pixel))).collect();
        let mut out = Image::new(plain.width, plain.height, ColorSpace::Gray, 8, data)?;
        if let Some(alpha) = plain.alpha {
            out = out.with_alpha8(alpha)?;
        }
        Ok(Self::Raw(out))
    }

    /// The picture in two colours: black becomes `dark`, white `light`,
    /// and the greys between them, as in printing with two inks. Colours
    /// are red, green and blue from 0 to 1.
    pub fn duotone(&self, dark: [f64; 3], light: [f64; 3]) -> Result<Self> {
        let (dark, light) = (checked_color(dark)?, checked_color(light)?);
        let plain = self.plain_pixels()?;
        let data = plain
            .data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|pixel| {
                let t = luma(pixel);
                [0, 1, 2].map(|i| to_byte(dark[i] + (light[i] - dark[i]) * t))
            })
            .collect();
        let mut out = Image::new(plain.width, plain.height, ColorSpace::Rgb, 8, data)?;
        if let Some(alpha) = plain.alpha {
            out = out.with_alpha8(alpha)?;
        }
        Ok(Self::Raw(out))
    }

    /// The picture with other brightness, contrast and saturation.
    pub fn adjusted(&self, adjustment: &ColorAdjustment) -> Result<Self> {
        adjustment.check()?;
        let mut plain = self.plain_pixels()?;
        for pixel in plain.data.as_chunks_mut::<3>().0 {
            let rgb = adjustment.apply(pixel.map(|v| f64::from(v) / 255.0));
            *pixel = rgb.map(to_byte);
        }
        Ok(Self::Raw(plain))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> ImageSource {
        // Red, green, blue, white, black and a grey that is half transparent.
        let data = vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 128, 128, 128];
        let image = Image::new(3, 2, ColorSpace::Rgb, 8, data).unwrap();
        ImageSource::Raw(image.with_alpha8(vec![255, 255, 255, 255, 255, 128]).unwrap())
    }

    fn samples(image: &ImageSource) -> (Vec<u8>, Option<Vec<u8>>, ColorSpace) {
        let ImageSource::Raw(raw) = image else { panic!("not raw") };
        (raw.data.clone(), raw.alpha.clone(), raw.color.clone())
    }

    #[test]
    fn grey() {
        let (data, alpha, color) = samples(&picture().grayscale().unwrap());
        assert_eq!(color, ColorSpace::Gray);
        assert_eq!(data, vec![54, 182, 18, 255, 0, 128]);
        assert_eq!(alpha.unwrap()[5], 128);
    }

    #[test]
    fn two_colours() {
        let image = picture().duotone([0.0, 0.0, 0.4], [1.0, 0.8, 0.2]).unwrap();
        let (data, alpha, color) = samples(&image);
        assert_eq!(color, ColorSpace::Rgb);
        // White and black become the two colours.
        assert_eq!(&data[9..15], &[255, 204, 51, 0, 0, 102]);
        assert!(alpha.is_some());
        assert!(picture().duotone([0.0, 0.0, 1.5], [1.0; 3]).is_err());
        assert!(picture().duotone([0.0; 3], [f64::NAN, 0.0, 0.0]).is_err());
    }

    #[test]
    fn adjustments() {
        // Nothing changes by default.
        let (data, ..) = samples(&picture().adjusted(&ColorAdjustment::default()).unwrap());
        assert_eq!(data, samples(&picture()).0);
        let dark = ColorAdjustment { brightness: 0.5, ..ColorAdjustment::default() };
        assert_eq!(&samples(&picture().adjusted(&dark).unwrap()).0[9..12], &[128, 128, 128]);
        let flat = ColorAdjustment { contrast: 0.0, ..ColorAdjustment::default() };
        assert!(samples(&picture().adjusted(&flat).unwrap()).0.iter().all(|v| *v == 128));
        let grey = ColorAdjustment { saturation: 0.0, ..ColorAdjustment::default() };
        let (data, ..) = samples(&picture().adjusted(&grey).unwrap());
        assert_eq!(&data[0..3], &[54, 54, 54]);
        let strong = ColorAdjustment { saturation: 2.0, ..ColorAdjustment::default() };
        let (data, ..) = samples(&picture().adjusted(&strong).unwrap());
        assert_eq!(&data[0..3], &[255, 0, 0]);
        for wrong in [-1.0, f64::INFINITY, 101.0] {
            let adjustment = ColorAdjustment { contrast: wrong, ..ColorAdjustment::default() };
            assert!(picture().adjusted(&adjustment).is_err());
        }
    }

    #[test]
    fn cmyk_is_not_supported() {
        let image = ImageSource::Raw(Image::new(1, 1, ColorSpace::Cmyk, 8, vec![0, 0, 0, 0]).unwrap());
        let found = image.grayscale().map_err(|e| e.kind);
        assert!(matches!(found, Err(ErrorKind::Unsupported(_))));
    }
}
