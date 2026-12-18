//! Writing PNG files (ISO/IEC 15948) with 8 bits per sample.

use crate::png::crc32;
use telchar_filters::{Level, encode_zlib};
use telchar_syntax::{Error, ErrorKind, Result};

/// What the samples of a pixel are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PngColor {
    /// One byte.
    Gray,
    /// Three bytes.
    Rgb,
    /// Three bytes, and one for the opacity, with which the colours are not
    /// multiplied.
    Rgba,
}

impl PngColor {
    fn bytes(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }

    fn code(self) -> u8 {
        match self {
            Self::Gray => 0,
            Self::Rgb => 2,
            Self::Rgba => 6,
        }
    }
}

/// Writes a PNG file. The file states the size of the pixels if `dpi` is
/// given.
pub fn encode_png(width: u32, height: u32, color: PngColor, data: &[u8], dpi: Option<f64>) -> Result<Vec<u8>> {
    let bytes = color.bytes();
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err(Error::new(ErrorKind::OutOfRange, "a PNG file needs a width and a height"));
    }
    let row = (width as usize).saturating_mul(bytes);
    if row.checked_mul(height as usize) != Some(data.len()) {
        return Err(Error::new(ErrorKind::InvalidStream, "the number of samples does not fit the size of the picture"));
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = [width.to_be_bytes(), height.to_be_bytes()].concat();
    header.extend([8, color.code(), 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);
    if let Some(dpi) = dpi.filter(|d| d.is_finite() && *d > 0.0) {
        let per_metre = (dpi / 0.0254).round().clamp(1.0, f64::from(i32::MAX)) as u32;
        let mut size = [per_metre.to_be_bytes(), per_metre.to_be_bytes()].concat();
        size.push(1);
        chunk(&mut out, b"pHYs", &size);
    }
    let mut filtered = Vec::with_capacity(data.len() + height as usize);
    let above_first = vec![0; row];
    let mut above = above_first.as_slice();
    for line in data.chunks_exact(row) {
        add_filtered(&mut filtered, line, above, bytes);
        above = line;
    }
    chunk(&mut out, b"IDAT", &encode_zlib(&filtered, Level::Fast));
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// The row with the filter that gives the smallest differences, as the
/// standard recommends (12.7). Only filters that are fast are tried.
fn add_filtered(out: &mut Vec<u8>, line: &[u8], above: &[u8], bytes: usize) {
    let size = |filter: u8| -> u64 {
        (0..line.len()).map(|i| u64::from(difference(filter, line, above, i, bytes).cast_signed().unsigned_abs())).sum()
    };
    let filter = [2, 1, 0].into_iter().min_by_key(|&f| size(f)).unwrap_or(0);
    out.push(filter);
    out.extend((0..line.len()).map(|i| difference(filter, line, above, i, bytes)));
}

fn difference(filter: u8, line: &[u8], above: &[u8], i: usize, bytes: usize) -> u8 {
    let other = match filter {
        1 if i >= bytes => line[i - bytes],
        2 => above[i],
        _ => 0,
    };
    line[i].wrapping_sub(other)
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend(kind);
    out.extend(data);
    let sum = crc32(&out[start..]);
    out.extend(sum.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColorSpace, decode_png};

    #[test]
    fn the_decoder_reads_it() {
        for (color, bytes) in [(PngColor::Gray, 1), (PngColor::Rgb, 3), (PngColor::Rgba, 4)] {
            let data: Vec<u8> = (0..31 * 17 * bytes).map(|i| ((i * i) >> 5) as u8 ^ (i % 7) as u8).collect();
            let file = encode_png(31, 17, color, &data, Some(96.0)).unwrap();
            let image = decode_png(&file, 10_000).unwrap();
            assert_eq!((image.width, image.height, image.bits), (31, 17, 8));
            match color {
                PngColor::Gray => assert_eq!((image.color, image.data), (ColorSpace::Gray, data)),
                PngColor::Rgb => assert_eq!((image.color, image.data), (ColorSpace::Rgb, data)),
                PngColor::Rgba => {
                    let alpha: Vec<u8> = data.iter().skip(3).step_by(4).copied().collect();
                    assert_eq!(image.alpha, Some(alpha));
                    assert_eq!(image.data[..3], data[..3]);
                }
            }
        }
    }

    #[test]
    fn size_of_pixels() {
        let file = encode_png(1, 1, PngColor::Gray, &[7], Some(72.0)).unwrap();
        let at = file.windows(4).position(|w| w == b"pHYs").unwrap() + 4;
        assert_eq!(file[at..at + 9], [0, 0, 0x0B, 0x13, 0, 0, 0x0B, 0x13, 1]);
        assert!(!encode_png(1, 1, PngColor::Gray, &[7], None).unwrap().windows(4).any(|w| w == b"pHYs"));
    }

    #[test]
    fn wrong_sizes() {
        assert!(encode_png(0, 1, PngColor::Gray, &[], None).is_err());
        assert!(encode_png(2, 2, PngColor::Rgb, &[0; 11], None).is_err());
        assert!(encode_png(u32::MAX, u32::MAX, PngColor::Rgba, &[0; 4], None).is_err());
    }
}
