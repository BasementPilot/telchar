//! JPEG inspection for DCTDecode pass-through (7.4.8, ISO/IEC 10918-1).
//!
//! The data is embedded unchanged; only the markers are read to obtain the
//! image dimensions, the components, how colours are stored, and the
//! embedded ICC profile.

use telchar_syntax::{Error, ErrorKind, Result};

/// Facts about a baseline or progressive JPEG file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JpegInfo {
    /// Width in samples.
    pub width: u16,
    /// Height in samples.
    pub height: u16,
    /// Colour components: 1 (grey), 3 (YCbCr/RGB) or 4 (CMYK/YCCK).
    pub components: u8,
    /// Whether the file is progressive. PDF supports this since PDF 1.3.
    pub progressive: bool,
    /// The transform code of the Adobe APP14 marker, if there is one.
    pub adobe_transform: Option<u8>,
    /// Whether the file has RGB samples without an Adobe marker that says
    /// so: its components are named `R`, `G` and `B`. PDF readers have to be
    /// told, because they expect YCbCr (Table 13).
    pub plain_rgb: bool,
    /// The embedded ICC profile (ICC.1:2010 B.4), joined but not checked.
    pub icc_profile: Option<Vec<u8>>,
}

fn err(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("JPEG: {}", m.into()))
}

/// Whether `data` starts with the JPEG SOI marker.
#[must_use]
pub fn is_jpeg(data: &[u8]) -> bool {
    data.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// The facts of a frame header: precision, height, width and components.
fn frame(seg: &[u8], progressive: bool) -> Result<JpegInfo> {
    let [precision, h1, h0, w1, w0, components, specification @ ..] = seg else {
        return Err(err("truncated frame header"));
    };
    let (height, width) = (u16::from_be_bytes([*h1, *h0]), u16::from_be_bytes([*w1, *w0]));
    if *precision != 8 {
        return Err(err("DCTDecode delivers 8-bit samples (Table 87)"));
    }
    if width == 0 || height == 0 {
        return Err(err("DNL-defined heights (height 0) are not supported"));
    }
    if !matches!(components, 1 | 3 | 4) {
        return Err(err("DCTDecode supports 1, 3 or 4 components (7.4.8)"));
    }
    if specification.len() != 3 * usize::from(*components) {
        return Err(err("the frame header has the wrong length"));
    }
    let names: Vec<u8> = specification.iter().step_by(3).copied().collect();
    Ok(JpegInfo {
        width,
        height,
        components: *components,
        progressive,
        adobe_transform: None,
        plain_rgb: names == *b"RGB",
        icc_profile: None,
    })
}

/// Joins the parts of a profile, which are numbered. If some are missing,
/// the size in the profile tells.
fn join_profile(mut parts: Vec<(u8, &[u8])>) -> Option<Vec<u8>> {
    parts.sort_by_key(|p| p.0);
    (!parts.is_empty()).then(|| parts.iter().flat_map(|p| p.1).copied().collect())
}

/// Reads the markers up to the first scan.
///
/// Baseline and progressive DCT frames (SOF0 and SOF2) are accepted, which
/// are the ones that DCTDecode supports (7.4.8); extended, lossless,
/// hierarchical and arithmetic-coded frames are errors.
pub fn inspect_jpeg(data: &[u8]) -> Result<JpegInfo> {
    if !is_jpeg(data) {
        return Err(err("missing SOI marker"));
    }
    let mut pos = 2usize;
    let mut info: Option<JpegInfo> = None;
    let mut adobe_transform = None;
    let mut jfif = false;
    let mut profile = Vec::new();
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
            return Err(err("no image data before EOI"));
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
            0xC0 | 0xC2 => {
                if info.is_some() {
                    return Err(err("more than one frame"));
                }
                info = Some(frame(seg, marker == 0xC2)?);
            }
            0xC1 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xDE => {
                return Err(Error::new(
                    ErrorKind::Unsupported("7.4.8"),
                    "DCTDecode requires baseline or progressive JPEG with Huffman coding",
                ));
            }
            0xDA => {
                let mut info = info.ok_or_else(|| err("no frame header before the image data"))?;
                // With a JFIF or Adobe marker the names mean nothing.
                info.plain_rgb &= !jfif && adobe_transform.is_none();
                info.adobe_transform = adobe_transform;
                info.icc_profile = join_profile(profile);
                return Ok(info);
            }
            0xE0 if seg.starts_with(b"JFIF\0") => jfif = true,
            0xE2 => {
                if let Some([number, _count, part @ ..]) = seg.strip_prefix(b"ICC_PROFILE\0") {
                    profile.push((*number, part));
                }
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

    const SCAN: [u8; 4] = [0xFF, 0xDA, 0, 2];

    fn segment(marker: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![0xFF, marker];
        out.extend_from_slice(&(content.len() as u16 + 2).to_be_bytes());
        out.extend_from_slice(content);
        out
    }

    fn file(segments: &[Vec<u8>]) -> Vec<u8> {
        [vec![0xFF, 0xD8], segments.concat(), SCAN.to_vec()].concat()
    }

    fn frame_header(marker: u8, names: &[u8]) -> Vec<u8> {
        let mut content = vec![8, 0, 2, 0, 3, names.len() as u8];
        content.extend(names.iter().flat_map(|&n| [n, 0x11, 0]));
        segment(marker, &content)
    }

    #[test]
    fn frames() {
        let info = inspect_jpeg(&file(&[frame_header(0xC0, &[1])])).unwrap();
        assert_eq!((info.width, info.height, info.components, info.progressive), (3, 2, 1, false));
        assert!(inspect_jpeg(&file(&[frame_header(0xC2, &[1])])).unwrap().progressive);
        for marker in [0xC1, 0xC3, 0xC5, 0xC9, 0xCA, 0xCF, 0xDE] {
            let error = inspect_jpeg(&file(&[frame_header(marker, &[1])])).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported("7.4.8"));
        }
        assert!(inspect_jpeg(&file(&[])).is_err());
        assert!(inspect_jpeg(&file(&[frame_header(0xC0, &[1]), frame_header(0xC0, &[1])])).is_err());
        assert!(inspect_jpeg(&file(&[frame_header(0xC0, &[1, 2])])).is_err(), "two components");
        assert!(inspect_jpeg(&file(&[segment(0xC0, &[8, 0, 2, 0, 3, 3, 1, 0x11, 0])])).is_err());
        assert!(inspect_jpeg(&file(&[segment(0xC0, &[12, 0, 2, 0, 3, 1, 1, 0x11, 0])])).is_err(), "12 bits");
        assert!(inspect_jpeg(b"\xFF\xD8\xFF\xD9").is_err());
        assert!(inspect_jpeg(b"GIF89a").is_err());
        let whole = file(&[frame_header(0xC0, &[1])]);
        for end in 0..whole.len() {
            assert!(inspect_jpeg(&whole[..end]).is_err(), "{end}");
        }
    }

    #[test]
    fn colors() {
        let adobe = segment(0xEE, b"Adobe\0\x64\0\0\0\0\0");
        let jfif = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        let rgb = frame_header(0xC0, b"RGB");
        assert!(inspect_jpeg(&file(std::slice::from_ref(&rgb))).unwrap().plain_rgb);
        assert!(!inspect_jpeg(&file(&[jfif, rgb.clone()])).unwrap().plain_rgb);
        // Also if the marker follows the frame header.
        let info = inspect_jpeg(&file(&[rgb, adobe])).unwrap();
        assert_eq!((info.plain_rgb, info.adobe_transform), (false, Some(0)));
        assert!(!inspect_jpeg(&file(&[frame_header(0xC0, &[1, 2, 3])])).unwrap().plain_rgb);
    }

    #[test]
    fn profiles() {
        let part = |number: u8, count: u8, data: &[u8]| {
            segment(0xE2, &[b"ICC_PROFILE\0", &[number, count][..], data].concat())
        };
        let frame = frame_header(0xC0, &[1]);
        let other = segment(0xE2, b"MPF\0");
        let info = inspect_jpeg(&file(&[part(2, 2, b"cd"), other.clone(), frame.clone(), part(1, 2, b"ab")])).unwrap();
        assert_eq!(info.icc_profile.as_deref(), Some(&b"abcd"[..]));
        assert_eq!(inspect_jpeg(&file(&[other, frame.clone()])).unwrap().icc_profile, None);
    }
}
