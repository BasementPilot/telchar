//! GIF files (GIF87a and GIF89a): the first picture as indices into its
//! colour table. The pictures of an animation that follow are not read, and
//! neither is the aspect ratio of the pixels.

use crate::image::{ColorSpace, Image};
use telchar_syntax::{Error, ErrorKind, Result};

/// The greatest number of codes: they have up to 12 bits.
const MAX_CODES: usize = 4096;

fn err(m: &str) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("GIF: {m}"))
}

/// Whether `data` starts with the signature of a GIF file.
#[must_use]
pub fn is_gif(data: &[u8]) -> bool {
    data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")
}

/// Reads parts of a file in order.
struct Parts<'a>(&'a [u8]);

impl<'a> Parts<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(length).ok_or_else(|| err("the file ends too early"))?;
        self.0 = rest;
        Ok(part)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    /// Blocks of up to 255 bytes until an empty one, joined.
    fn blocks(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            match self.byte()? {
                0 => return Ok(out),
                length => out.extend_from_slice(self.take(usize::from(length))?),
            }
        }
    }

    /// A colour table, if the flags say that there is one.
    fn colors(&mut self, flags: u8) -> Result<Option<&'a [u8]>> {
        if flags & 0x80 == 0 {
            return Ok(None);
        }
        self.take(3 << ((flags & 7) + 1)).map(Some)
    }
}

/// Decodes the first picture of a GIF file. `max_pixels` bounds width x height.
///
/// The image has the size of the whole area that the file states. What its
/// first picture leaves free is transparent.
pub fn decode_gif(data: &[u8], max_pixels: u64) -> Result<Image> {
    if !is_gif(data) {
        return Err(err("missing signature"));
    }
    let mut parts = Parts(&data[6..]);
    let number = |bytes: &[u8]| usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
    let screen = parts.take(7)?;
    let (mut width, mut height) = (number(screen), number(&screen[2..]));
    let common = parts.colors(screen[4])?;
    let (mut transparent, mut profile) = (None, None);
    loop {
        match parts.byte()? {
            // An extension.
            0x21 => {
                let label = parts.byte()?;
                let is_profile = label == 0xFF && parts.0.starts_with(b"\x0BICCRGBG1012");
                if is_profile {
                    parts.take(12)?;
                }
                let body = parts.blocks()?;
                if is_profile {
                    profile = Some(body);
                } else if let (0xF9, [flags, _, _, index, ..]) = (label, body.as_slice()) {
                    transparent = (flags & 1 != 0).then_some(*index);
                }
            }
            0x2C => break,
            0x3B => return Err(err("the file has no picture")),
            _ => return Err(err("a block has an unknown type")),
        }
    }
    let place = parts.take(9)?;
    let (left, top, across, down) = (number(place), number(&place[2..]), number(&place[4..]), number(&place[6..]));
    if across == 0 || down == 0 {
        return Err(err("the picture is empty"));
    }
    // Some files state an area that is too small for their picture.
    (width, height) = (width.max(left + across), height.max(top + down));
    if (width * height) as u64 > max_pixels {
        return Err(Error::new(ErrorKind::LimitExceeded, format!("GIF: {width} x {height} pixels exceed the limit")));
    }
    let palette = parts.colors(place[8])?.or(common).ok_or_else(|| err("the picture has no colour table"))?;
    let size = parts.byte()?;
    // Some files are cut off behind the last pixel.
    let mut codes = Vec::new();
    while let Ok(length @ 1..) = parts.byte() {
        let length = usize::from(length).min(parts.0.len());
        codes.extend_from_slice(parts.take(length)?);
    }
    let indices = decode_low_lzw(&codes, size, across * down)?;
    if indices.len() < across * down {
        return Err(err("the picture is not complete"));
    }

    let is_free = (across, down) != (width, height);
    let mut out = vec![0; width * height];
    let mut alpha = is_free.then(|| vec![0; width * height]);
    for (line, row) in indices.chunks_exact(across).zip(rows(down, place[8] & 0x40 != 0)) {
        let start = (top + row) * width + left;
        out[start..start + across].copy_from_slice(line);
        if let Some(alpha) = &mut alpha {
            alpha[start..start + across].fill(255);
        }
    }
    if let Some(transparent) = transparent.filter(|index| indices.contains(index)) {
        let alpha = alpha.get_or_insert_with(|| vec![255; width * height]);
        alpha.iter_mut().zip(&out).filter(|(_, index)| **index == transparent).for_each(|(alpha, _)| *alpha = 0);
    }
    // Indices without a colour are black.
    let mut palette = palette.to_vec();
    let used = indices.iter().max().map_or(0, |index| (usize::from(*index) + 1) * 3);
    palette.resize(palette.len().max(used), 0);
    let mut image = Image::new(width as u32, height as u32, ColorSpace::Indexed { palette }, 8, out)?;
    image.icc_profile = profile;
    match alpha {
        Some(alpha) => image.with_alpha8(alpha),
        None => Ok(image),
    }
}

/// The rows in the order of the file.
fn rows(count: usize, is_interlaced: bool) -> Vec<usize> {
    if !is_interlaced {
        return (0..count).collect();
    }
    let passes = [(0, 8), (4, 8), (2, 4), (1, 2)];
    passes.into_iter().flat_map(|(first, step)| (first..count).step_by(step)).collect()
}

/// Decodes LZW codes whose first bit is the lowest one, as in GIF files and
/// old TIFF files. `size` is the number of bits of a value. At most `length` values
/// are returned; codes without a meaning are errors.
pub(crate) fn decode_low_lzw(data: &[u8], size: u8, length: usize) -> Result<Vec<u8>> {
    if !(1..=8).contains(&size) {
        return Err(err("the size of the LZW codes is invalid"));
    }
    let clear = 1usize << size;
    // Each code but the plain values is another one and a value.
    let mut before = [0u16; MAX_CODES];
    let mut value = [0u8; MAX_CODES];
    (0..clear).for_each(|i| value[i] = i as u8);
    let (mut next, mut width) = (clear + 2, u32::from(size) + 1);
    let mut last: Option<(usize, u8)> = None;
    let mut out = Vec::with_capacity(length.min(data.len().saturating_mul(4)));
    let (mut bits, mut count) = (0u32, 0);
    let mut bytes = data.iter();
    let mut stack = Vec::new();
    while out.len() < length {
        while count < width {
            let Some(byte) = bytes.next() else { return Ok(out) };
            bits |= u32::from(*byte) << count;
            count += 8;
        }
        let code = (bits & ((1 << width) - 1)) as usize;
        bits >>= width;
        count -= width;
        if code == clear {
            (next, width, last) = (clear + 2, u32::from(size) + 1, None);
            continue;
        }
        if code == clear + 1 {
            break;
        }
        let Some((last_code, last_first)) = last else {
            if code > clear {
                return Err(err("an LZW code has no meaning"));
            }
            out.push(code as u8);
            last = Some((code, code as u8));
            continue;
        };
        if code > next || (code == next && next == MAX_CODES) {
            return Err(err("an LZW code has no meaning"));
        }
        let mut at = code;
        if code == next {
            // What this code adds is known from the one before.
            stack.push(last_first);
            at = last_code;
        }
        while at > clear {
            stack.push(value[at]);
            at = usize::from(before[at]);
        }
        let first = value[at];
        out.push(first);
        out.extend(stack.drain(..).rev());
        if next < MAX_CODES {
            (before[next], value[next]) = (last_code as u16, first);
            next += 1;
            if next == 1 << width && width < 12 {
                width += 1;
            }
        }
        last = Some((code, first));
    }
    out.truncate(length);
    Ok(out)
}
