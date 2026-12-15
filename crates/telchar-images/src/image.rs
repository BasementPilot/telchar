//! Decoded image samples in the layout PDF image XObjects use (8.9.3).

use telchar_syntax::{Error, ErrorKind, Result};

/// The colour space of image samples (8.6.4, 8.6.6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColorSpace {
    /// DeviceGray, one component.
    Gray,
    /// DeviceRGB, three components.
    Rgb,
    /// DeviceCMYK, four components.
    Cmyk,
    /// Indexed over DeviceRGB: `palette` holds 3 bytes per entry (8.6.6.3).
    Indexed {
        /// RGB triplets, at most 256 entries.
        palette: Vec<u8>,
    },
}

impl ColorSpace {
    /// Number of colour components per sample.
    #[must_use]
    pub fn components(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed { .. } => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
        }
    }
}

/// How a PNG file states the meaning of its colours, apart from an ICC
/// profile. The values are those of the file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ColorChunks {
    /// `cICP`: colour primaries, transfer function, matrix coefficients
    /// (codes of ITU-T H.273) and whether the samples use the full range.
    pub code_points: Option<[u8; 4]>,
    /// `sRGB`: the colours are sRGB, with this rendering intent (0 to 3, as
    /// in ICC profiles).
    pub srgb: Option<u8>,
    /// `gAMA`: the exponent from light to samples, times 100000.
    pub gamma: Option<u32>,
    /// `cHRM`: x and y of white, red, green and blue, times 100000.
    pub chromaticities: Option<[u32; 8]>,
}

/// Image samples: rows start on byte boundaries, samples are packed high
/// bit first, 16-bit samples are big-endian (8.9.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Width in samples.
    pub width: u32,
    /// Height in samples.
    pub height: u32,
    /// Colour space.
    pub color: ColorSpace,
    /// Bits per component: 1, 2, 4, 8 or 16.
    pub bits: u8,
    /// Packed colour samples.
    pub data: Vec<u8>,
    /// Optional soft mask (alpha): DeviceGray samples with `alpha_bits` bits.
    pub alpha: Option<Vec<u8>>,
    /// Bits per alpha sample (8 or 16).
    pub alpha_bits: u8,
    /// Optional colour key: one exact value per component (8.9.6.4).
    pub color_key: Option<Vec<u16>>,
    /// The ICC profile of the colours (of the palette, if there is one), as
    /// found in the file and not checked.
    pub icc_profile: Option<Vec<u8>>,
    /// Other statements of a PNG file about its colours.
    pub color_chunks: ColorChunks,
}

/// Bytes per packed row of `width` samples with `components` x `bits`.
#[must_use]
pub fn row_bytes(width: u32, components: usize, bits: u8) -> usize {
    (width as usize * components * usize::from(bits)).div_ceil(8)
}

impl Image {
    /// Creates an image from packed samples, validating sizes (8.9.3, Table 87).
    pub fn new(width: u32, height: u32, color: ColorSpace, bits: u8, data: Vec<u8>) -> Result<Self> {
        let img = Self {
            width,
            height,
            color,
            bits,
            data,
            alpha: None,
            alpha_bits: 8,
            color_key: None,
            icc_profile: None,
            color_chunks: ColorChunks::default(),
        };
        img.validate()?;
        Ok(img)
    }

    /// Adds an 8-bit alpha channel (one byte per pixel) as soft mask.
    pub fn with_alpha8(mut self, alpha: Vec<u8>) -> Result<Self> {
        self.alpha = Some(alpha);
        self.alpha_bits = 8;
        self.validate()?;
        Ok(self)
    }

    /// Checks dimensions, bit depth, data length and palette.
    pub fn validate(&self) -> Result<()> {
        let bad = |m: &str| Err(Error::new(ErrorKind::InvalidContent, format!("image: {m}")));
        if self.width == 0 || self.height == 0 {
            return bad("width and height shall be positive");
        }
        if !matches!(self.bits, 1 | 2 | 4 | 8 | 16) {
            return bad("BitsPerComponent shall be 1, 2, 4, 8 or 16 (Table 87)");
        }
        if let ColorSpace::Indexed { palette } = &self.color {
            if palette.is_empty() || palette.len() % 3 != 0 || palette.len() > 256 * 3 {
                return bad("an Indexed palette shall hold 1 to 256 RGB entries (8.6.6.3)");
            }
            if self.bits == 16 {
                return bad("Indexed images use at most 8 bits per index");
            }
        }
        let expected = row_bytes(self.width, self.color.components(), self.bits)
            .checked_mul(self.height as usize)
            .ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "image too large"))?;
        if self.data.len() != expected {
            return bad(&format!("sample data has {} bytes, {expected} expected", self.data.len()));
        }
        if let Some(a) = &self.alpha {
            let n = self.width as usize * self.height as usize * usize::from(self.alpha_bits / 8);
            if !matches!(self.alpha_bits, 8 | 16) || a.len() != n {
                return bad("alpha shall have one 8- or 16-bit sample per pixel");
            }
        }
        if let Some(k) = &self.color_key
            && k.len() != self.color.components()
        {
            return bad("a colour key needs one value per component");
        }
        Ok(())
    }

    /// Sample `c` of pixel (x, y) as an unsigned integer.
    #[must_use]
    pub fn sample(&self, x: u32, y: u32, c: usize) -> u16 {
        let comps = self.color.components();
        let row = row_bytes(self.width, comps, self.bits);
        let index = x as usize * comps + c;
        let line = &self.data[y as usize * row..];
        read_sample(line, index, self.bits)
    }

    /// Converts to 8-bit RGBA (for display and verification). Colour keys
    /// become alpha 0; 16-bit values are reduced to their high byte.
    #[must_use]
    pub fn to_rgba8(&self) -> Vec<u8> {
        let to8 = |v: u16, bits: u8| -> u8 {
            match bits {
                16 => (v >> 8) as u8,
                8 => v as u8,
                b => (u32::from(v) * 255 / ((1u32 << b) - 1)) as u8,
            }
        };
        let mut out = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for y in 0..self.height {
            for x in 0..self.width {
                let samples: Vec<u16> = (0..self.color.components()).map(|c| self.sample(x, y, c)).collect();
                let rgb = match &self.color {
                    ColorSpace::Gray => [to8(samples[0], self.bits); 3],
                    ColorSpace::Rgb => {
                        [to8(samples[0], self.bits), to8(samples[1], self.bits), to8(samples[2], self.bits)]
                    }
                    ColorSpace::Cmyk => {
                        let k = 255 - u32::from(to8(samples[3], self.bits));
                        let ch = |v: u16| ((255 - u32::from(to8(v, self.bits))) * k / 255) as u8;
                        [ch(samples[0]), ch(samples[1]), ch(samples[2])]
                    }
                    ColorSpace::Indexed { palette } => {
                        let i = usize::from(samples[0]) * 3;
                        [
                            palette.get(i).copied().unwrap_or(0),
                            palette.get(i + 1).copied().unwrap_or(0),
                            palette.get(i + 2).copied().unwrap_or(0),
                        ]
                    }
                };
                let mut a = 255u8;
                if let Some(alpha) = &self.alpha {
                    let p = y as usize * self.width as usize + x as usize;
                    a = if self.alpha_bits == 16 { alpha[p * 2] } else { alpha[p] };
                }
                if self.color_key.as_deref() == Some(samples.as_slice()) {
                    a = 0;
                }
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
            }
        }
        out
    }
}

/// Reads sample `index` (0-based, across the row) of a packed row.
#[must_use]
pub fn read_sample(line: &[u8], index: usize, bits: u8) -> u16 {
    match bits {
        8 => u16::from(line[index]),
        16 => u16::from_be_bytes([line[index * 2], line[index * 2 + 1]]),
        b => {
            let bit = index * usize::from(b);
            let shift = 8 - usize::from(b) - bit % 8;
            (u16::from(line[bit / 8]) >> shift) & ((1 << b) - 1)
        }
    }
}

/// Writes sample `index` of a packed row.
pub fn write_sample(line: &mut [u8], index: usize, bits: u8, value: u16) {
    match bits {
        8 => line[index] = value as u8,
        16 => line[index * 2..index * 2 + 2].copy_from_slice(&value.to_be_bytes()),
        b => {
            let bit = index * usize::from(b);
            let shift = 8 - usize::from(b) - bit % 8;
            let mask = (((1u16 << b) - 1) << shift) as u8;
            line[bit / 8] = (line[bit / 8] & !mask) | (((value << shift) as u8) & mask);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_samples() {
        let mut row = vec![0u8; 2];
        for i in 0..5 {
            write_sample(&mut row, i, 2, (i % 4) as u16);
        }
        assert_eq!((0..5).map(|i| read_sample(&row, i, 2)).collect::<Vec<_>>(), vec![0, 1, 2, 3, 0]);
        let mut row16 = vec![0u8; 4];
        write_sample(&mut row16, 1, 16, 0xABCD);
        assert_eq!(read_sample(&row16, 1, 16), 0xABCD);
    }

    #[test]
    fn validation() {
        assert!(Image::new(2, 2, ColorSpace::Rgb, 8, vec![0; 12]).is_ok());
        assert!(Image::new(2, 2, ColorSpace::Rgb, 8, vec![0; 11]).is_err());
        assert!(Image::new(3, 1, ColorSpace::Gray, 1, vec![0]).is_ok(), "rows are padded to bytes");
        assert!(Image::new(0, 1, ColorSpace::Gray, 8, vec![]).is_err());
        assert!(Image::new(1, 1, ColorSpace::Gray, 3, vec![0]).is_err());
        assert!(Image::new(1, 1, ColorSpace::Indexed { palette: vec![] }, 8, vec![0]).is_err());
        let img = Image::new(1, 1, ColorSpace::Gray, 8, vec![7]).unwrap();
        assert!(img.clone().with_alpha8(vec![1, 2]).is_err());
        assert_eq!(img.with_alpha8(vec![9]).unwrap().to_rgba8(), vec![7, 7, 7, 9]);
    }
}
