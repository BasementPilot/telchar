//! WebP files (RFC 9649): lossless images, lossy ones (a key frame of VP8,
//! RFC 6386), transparency, and ICC profiles. The pictures of an animation
//! after the first one are not read.

mod lossless;
mod lossy;
mod predict;
mod tables;

use crate::image::{ColorSpace, Image};
use lossy::Frame;
use telchar_syntax::{Error, ErrorKind, Result};

fn err(m: &str) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("WebP: {m}"))
}

/// Whether `data` starts with the signature of a WebP file.
#[must_use]
pub fn is_webp(data: &[u8]) -> bool {
    data.len() >= 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP"
}

/// The parts of a file in order: their names and data. What is missing at the
/// end is left out.
fn chunks(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let (head, body) = rest.split_at_checked(8)?;
        let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let (part, others) = body.split_at(size.min(body.len()));
        // Parts with an odd size have a byte more.
        rest = others.get(size % 2..).unwrap_or_default();
        Some((&head[..4], part))
    })
}

fn number(bytes: &[u8]) -> usize {
    bytes.iter().rev().fold(0, |value, byte| value << 8 | usize::from(*byte))
}

/// Colours as red, green and blue, and opacities.
struct Picture {
    width: usize,
    height: usize,
    colors: Vec<u8>,
    alpha: Option<Vec<u8>>,
}

/// Decodes a WebP file. `max_pixels` bounds width x height.
///
/// Of animations it decodes the first picture, with transparent pixels around
/// it if it is smaller than the area that the file states.
pub fn decode_webp(data: &[u8], max_pixels: u64) -> Result<Image> {
    if !is_webp(data) {
        return Err(err("missing signature"));
    }
    let end = number(&data[4..8]).saturating_add(8).min(data.len());
    let body = data.get(12..end).unwrap_or_default();
    let check = |width: usize, height: usize| {
        if (width as u64).saturating_mul(height as u64) > max_pixels {
            let message = format!("WebP: {width} x {height} pixels exceed the limit");
            return Err(Error::new(ErrorKind::LimitExceeded, message));
        }
        Ok(())
    };
    let (mut canvas, mut profile, mut alpha) = (None, None, None);
    let mut found = None;
    for (name, part) in chunks(body) {
        match name {
            b"VP8X" if part.len() >= 10 => {
                let (width, height) = (number(&part[4..7]) + 1, number(&part[7..10]) + 1);
                check(width, height)?;
                canvas = Some((width, height));
            }
            b"ICCP" => profile = Some(part.to_vec()),
            b"ALPH" => alpha = Some(part),
            b"VP8 " | b"VP8L" => {
                found = Some(((0, 0), picture(name, part, alpha, &check)?));
                break;
            }
            b"ANMF" if part.len() >= 16 => {
                let place = (2 * number(&part[..3]), 2 * number(&part[3..6]));
                let mut alpha = None;
                for (name, part) in chunks(&part[16..]) {
                    match name {
                        b"ALPH" => alpha = Some(part),
                        b"VP8 " | b"VP8L" => {
                            found = Some((place, picture(name, part, alpha, &check)?));
                            break;
                        }
                        _ => {}
                    }
                }
                break;
            }
            _ => {}
        }
    }
    let ((left, top), mut picture) = found.ok_or_else(|| err("the file has no picture"))?;
    if let Some((width, height)) = canvas
        && (width, height) != (picture.width, picture.height)
    {
        if left + picture.width > width || top + picture.height > height {
            return Err(err("the picture is larger than its area"));
        }
        picture = picture.on_canvas(left, top, width, height);
    }
    let (width, height) = (picture.width as u32, picture.height as u32);
    let mut image = Image::new(width, height, ColorSpace::Rgb, 8, picture.colors)?;
    if let Some(alpha) = picture.alpha.filter(|alpha| alpha.iter().any(|a| *a != 255)) {
        image = image.with_alpha8(alpha)?;
    }
    image.icc_profile = profile;
    Ok(image)
}

fn picture(
    name: &[u8],
    data: &[u8],
    alpha: Option<&[u8]>,
    check: &impl Fn(usize, usize) -> Result<()>,
) -> Result<Picture> {
    if name == b"VP8L" {
        let mut bits = lossless::Bits::new(data);
        if bits.read(8) != 0x2F {
            return Err(err("the lossless picture has no signature"));
        }
        let (width, height) = (bits.read(14) as usize + 1, bits.read(14) as usize + 1);
        let has_alpha = bits.read(1) == 1;
        if bits.read(3) != 0 {
            return Err(Error::unsupported("RFC 9649 3.4", "WebP: other versions of the lossless format"));
        }
        check(width, height)?;
        let pixels = lossless::decode(&mut bits, width, height)?;
        let colors = pixels.iter().flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8]).collect();
        let alpha = has_alpha.then(|| pixels.iter().map(|pixel| (pixel >> 24) as u8).collect());
        return Ok(Picture { width, height, colors, alpha });
    }
    let (width, height) = lossy::size(data)?;
    check(width, height)?;
    let frame = lossy::decode(data)?;
    let alpha = alpha.map(|alpha| opacities(alpha, width, height)).transpose()?;
    Ok(Picture { width, height, colors: frame.to_rgb(), alpha })
}

impl Picture {
    fn on_canvas(self, left: usize, top: usize, width: usize, height: usize) -> Self {
        let mut out = Self { width, height, colors: vec![0; 3 * width * height], alpha: None };
        let mut opacities = vec![0; width * height];
        for y in 0..self.height {
            let (from, to) = (y * self.width, (top + y) * width + left);
            let line = from..from + self.width;
            out.colors[3 * to..3 * (to + self.width)].copy_from_slice(&self.colors[3 * line.start..3 * line.end]);
            match &self.alpha {
                Some(alpha) => opacities[to..to + self.width].copy_from_slice(&alpha[line]),
                None => opacities[to..to + self.width].fill(255),
            }
        }
        out.alpha = Some(opacities);
        out
    }
}

/// The opacities of a lossy image (RFC 9649 2.7.1.2).
fn opacities(data: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
    let (kind, data) = data.split_first().ok_or_else(|| err("the opacities are empty"))?;
    let mut out: Vec<u8> = match kind & 3 {
        0 => data.get(..width * height).ok_or_else(|| err("the opacities are not complete"))?.to_vec(),
        1 => {
            let pixels = lossless::decode(&mut lossless::Bits::new(data), width, height)?;
            pixels.iter().map(|pixel| (pixel >> 8) as u8).collect()
        }
        _ => return Err(err("the opacities have an unknown compression")),
    };
    let filter = kind >> 2 & 3;
    if filter == 0 {
        return Ok(out);
    }
    for at in 0..out.len() {
        let (x, y) = (at % width, at / width);
        let expected = match (x, y, filter) {
            (0, 0, _) => 0,
            (_, 0, _) | (1.., _, 1) => out[at - 1],
            (0, _, _) | (_, _, 2) => out[at - width],
            _ => {
                let [left, top, corner] = [at - 1, at - width, at - width - 1].map(|at| i16::from(out[at]));
                (left + top - corner).clamp(0, 255) as u8
            }
        };
        out[at] = out[at].wrapping_add(expected);
    }
    Ok(out)
}

impl Frame {
    /// Red, green and blue (ITU-R BT.601 with the range 16 to 235). Colours
    /// between their samples are interpolated.
    fn to_rgb(&self) -> Vec<u8> {
        let [luma, first, second] = &self.planes;
        let (across, down) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut out = Vec::with_capacity(3 * self.width * self.height);
        // Each sample counts 9, 3, 3 and 1 sixteenths, with rounding in two
        // steps as in other programs.
        let line = |plane: &lossy::Plane, y: usize| -> Vec<i32> {
            let near = y / 2;
            let far = if y % 2 == 1 { (near + 1).min(down - 1) } else { near.saturating_sub(1) };
            let row = |y: usize| &plane.data[y * plane.stride..][..across];
            let (near, far) = (row(near), row(far));
            let sample = |row: &[u8], x: usize| i32::from(row[x]);
            (0..self.width)
                .map(|x| {
                    let here = x / 2;
                    let next = if x % 2 == 1 { here + 1 } else { here.wrapping_sub(1) };
                    if next >= across {
                        return (3 * sample(near, here) + sample(far, here) + 2) >> 2;
                    }
                    let (a, b) = (sample(near, here), sample(near, next));
                    let (c, d) = (sample(far, here), sample(far, next));
                    let diagonal = (a + b + c + d + 8 + 2 * (b + c)) >> 3;
                    (diagonal + a) >> 1
                })
                .collect()
        };
        for y in 0..self.height {
            let (u, v) = (line(first, y), line(second, y));
            let luma = &luma.data[y * luma.stride..][..self.width];
            for ((y, u), v) in luma.iter().zip(u).zip(v) {
                let light = (i32::from(*y) * 19077) >> 8;
                let red = light + ((v * 26149) >> 8) - 14234;
                let green = light - ((u * 6419) >> 8) - ((v * 13320) >> 8) + 8708;
                let blue = light + ((u * 33050) >> 8) - 17685;
                out.extend([red, green, blue].map(|value| (value >> 6).clamp(0, 255) as u8));
            }
        }
        out
    }
}
