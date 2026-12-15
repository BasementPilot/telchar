//! JPEG inspection for DCTDecode pass-through (7.4.8, ISO/IEC 10918-1).
//!
//! The data is embedded unchanged; only the markers are read to obtain the
//! image dimensions, component count and the Adobe APP14 transform flag.

use telchar_syntax::{Error, ErrorKind, Result};

/// Facts about a baseline JPEG file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegInfo {
    /// Width in samples.
    pub width: u16,
    /// Height in samples.
    pub height: u16,
    /// Colour components: 1 (grey), 3 (YCbCr/RGB) or 4 (CMYK/YCCK).
    pub components: u8,
    /// Whether an Adobe APP14 marker is present, and its transform code.
    pub adobe_transform: Option<u8>,
}

fn err(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("JPEG: {}", m.into()))
}

/// Whether `data` starts with the JPEG SOI marker.
#[must_use]
pub fn is_jpeg(data: &[u8]) -> bool {
    data.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// Reads the markers up to the first frame header.
///
/// Only baseline DCT frames (SOF0) are accepted, since DCTDecode decodes
/// "JPEG baseline format" (7.4.8); progressive, lossless, hierarchical and
/// arithmetic-coded frames are errors.
pub fn inspect_jpeg(data: &[u8]) -> Result<JpegInfo> {
    if !is_jpeg(data) {
        return Err(err("missing SOI marker"));
    }
    let mut pos = 2usize;
    let mut adobe_transform = None;
    loop {
        // Skip fill bytes.
        while data.get(pos) == Some(&0xFF) && data.get(pos + 1) == Some(&0xFF) {
            pos += 1;
        }
        let (Some(&0xFF), Some(&marker)) = (data.get(pos), data.get(pos + 1)) else {
            return Err(err("expected a marker"));
        };
        pos += 2;
        if matches!(marker, 0xD0..=0xD7 | 0x01) {
            continue; // standalone markers
        }
        if marker == 0xD9 {
            return Err(err("no frame header before EOI"));
        }
        let len = data
            .get(pos..pos + 2)
            .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
            .ok_or_else(|| err("truncated segment"))?;
        if len < 2 || pos + len > data.len() {
            return Err(err("invalid segment length"));
        }
        let seg = &data[pos + 2..pos + len];
        match marker {
            0xC0 => {
                if seg.len() < 6 {
                    return Err(err("truncated SOF0"));
                }
                let precision = seg[0];
                let height = u16::from_be_bytes([seg[1], seg[2]]);
                let width = u16::from_be_bytes([seg[3], seg[4]]);
                let components = seg[5];
                if precision != 8 {
                    return Err(err("baseline JPEG uses 8-bit samples"));
                }
                if width == 0 || height == 0 {
                    return Err(err("DNL-defined heights (height 0) are not supported"));
                }
                if !matches!(components, 1 | 3 | 4) {
                    return Err(err("DCTDecode supports 1, 3 or 4 components (7.4.8)"));
                }
                return Ok(JpegInfo { width, height, components, adobe_transform });
            }
            0xC1..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(Error::new(
                    ErrorKind::Unsupported("7.4.8"),
                    format!("JPEG frame type SOF{} is not baseline; DCTDecode requires baseline JPEG", marker - 0xC0),
                ));
            }
            0xEE if seg.len() >= 12 && seg.starts_with(b"Adobe") => adobe_transform = Some(seg[11]),
            _ => {}
        }
        pos += len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_markers() {
        let sof = [0xFF, 0xD8, 0xFF, 0xC0, 0, 11, 8, 0, 2, 0, 3, 1, 1, 0x11, 0];
        let info = inspect_jpeg(&sof).unwrap();
        assert_eq!((info.width, info.height, info.components), (3, 2, 1));
        let progressive = [0xFF, 0xD8, 0xFF, 0xC2, 0, 11, 8, 0, 2, 0, 3, 1, 1, 0x11, 0];
        assert_eq!(inspect_jpeg(&progressive).unwrap_err().kind, ErrorKind::Unsupported("7.4.8"));
        assert!(inspect_jpeg(b"\xFF\xD8\xFF\xD9").is_err());
        assert!(inspect_jpeg(b"GIF89a").is_err());
    }
}
