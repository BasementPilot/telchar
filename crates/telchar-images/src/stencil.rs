//! Stencil masks: one bit per sample that says whether a place is painted
//! (ISO 32000-2 8.9.6.2).

use crate::image::{ColorSpace, Image, row_bytes, write_sample};
use telchar_syntax::{Error, ErrorKind, Result};

/// A monochrome mask, for painting with the current colour or for cutting
/// out parts of another image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StencilMask {
    /// Width in samples.
    pub width: u32,
    /// Height in samples.
    pub height: u32,
    /// Packed samples, high bit first. Every row starts at a new byte.
    pub data: Vec<u8>,
    /// The sample value that is painted: `true` for 1, `false` for 0. The
    /// other value leaves the page as it is.
    pub painted: bool,
}

impl StencilMask {
    /// A mask from packed samples, in which the value `painted` is painted.
    pub fn new(width: u32, height: u32, data: Vec<u8>, painted: bool) -> Result<Self> {
        let mask = Self { width, height, data, painted };
        mask.validate()?;
        Ok(mask)
    }

    /// A mask that is painted where `alpha`, with one byte per sample, is
    /// at least `threshold`. With this, images with a hard edge need no
    /// transparency.
    pub fn from_alpha(width: u32, height: u32, alpha: &[u8], threshold: u8) -> Result<Self> {
        let size = (width as usize).checked_mul(height as usize);
        if width == 0 || height == 0 || size != Some(alpha.len()) {
            return Err(Error::new(ErrorKind::InvalidContent, "a mask needs one alpha value for each of its samples"));
        }
        let row = row_bytes(width, 1, 1);
        let mut data = vec![0; row * height as usize];
        for (line, values) in data.chunks_exact_mut(row).zip(alpha.chunks_exact(width as usize)) {
            for (x, value) in values.iter().enumerate() {
                write_sample(line, x, 1, u16::from(*value >= threshold));
            }
        }
        Self::new(width, height, data, true)
    }

    /// A mask from a black-and-white image, such as a scan: black is
    /// painted.
    pub fn from_image(image: &Image) -> Result<Self> {
        image.validate()?;
        if image.color != ColorSpace::Gray || image.bits != 1 || image.alpha.is_some() || image.color_key.is_some() {
            return Err(Error::new(
                ErrorKind::InvalidContent,
                "only gray images with one bit per sample and without transparency can become a stencil mask",
            ));
        }
        Self::new(image.width, image.height, image.data.clone(), false)
    }

    /// Checks the dimensions and the length of the data.
    pub fn validate(&self) -> Result<()> {
        let expected = row_bytes(self.width, 1, 1).checked_mul(self.height as usize);
        if self.width == 0 || self.height == 0 || expected != Some(self.data.len()) {
            return Err(Error::new(
                ErrorKind::InvalidContent,
                format!("a mask of {} x {} samples cannot have {} bytes", self.width, self.height, self.data.len()),
            ));
        }
        Ok(())
    }

    /// Whether the sample at (x, y) is painted. Outside of the mask nothing
    /// is.
    #[must_use]
    pub fn paints(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let at = y as usize * row_bytes(self.width, 1, 1) + x as usize / 8;
        self.data.get(at).is_some_and(|byte| (byte >> (7 - x % 8) & 1 == 1) == self.painted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        let mask = StencilMask::from_alpha(9, 2, &[0, 127, 128, 255, 0, 0, 0, 0, 200, 9, 9, 9, 9, 9, 9, 9, 9, 9], 128);
        let mask = mask.unwrap();
        assert_eq!(mask.data, [0b0011_0000, 0b1000_0000, 0, 0]);
        assert!(mask.paints(2, 0) && mask.paints(8, 0) && !mask.paints(1, 0) && !mask.paints(9, 0));
        let inverse = StencilMask { painted: false, ..mask };
        assert!(!inverse.paints(2, 0) && inverse.paints(1, 0) && !inverse.paints(0, 2));
        assert!(StencilMask::from_alpha(2, 2, &[0; 3], 1).is_err());
        assert!(StencilMask::from_alpha(0, 2, &[], 1).is_err());
        assert!(StencilMask::new(9, 1, vec![0], true).is_err());

        let image = Image::new(2, 1, ColorSpace::Gray, 1, vec![0b1000_0000]).unwrap();
        let mask = StencilMask::from_image(&image).unwrap();
        assert!(!mask.paints(0, 0) && mask.paints(1, 0), "black is painted");
        let gray = Image::new(2, 1, ColorSpace::Gray, 8, vec![0, 1]).unwrap();
        assert!(StencilMask::from_image(&gray).is_err());
    }
}
