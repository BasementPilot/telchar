//! PNG decoding (ISO/IEC 15948 / W3C PNG) into PDF image samples.
//!
//! Chunk CRCs are verified, IHDR is validated, unknown critical chunks are
//! errors, Adam7 interlacing is supported, alpha is split into a soft mask,
//! palette transparency becomes an 8-bit soft mask and grey/RGB `tRNS`
//! becomes a colour key mask (8.9.6.4). What the file says about its colours
//! (`cICP`, `iCCP`, `sRGB`, `gAMA`, `cHRM`) is kept; other ancillary chunks
//! are ignored.

use crate::image::{ColorChunks, ColorSpace, Image, read_sample, row_bytes, write_sample};
use telchar_filters::{PredictorParams, decode_predictor, decode_zlib};
use telchar_syntax::{Error, ErrorKind, Result};

const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
/// Limit on the size of a decompressed ICC profile.
const MAX_PROFILE: usize = 16 * 1024 * 1024;
/// Adam7 passes: (x0, y0, dx, dy).
const ADAM7: [(u32, u32, u32, u32); 7] =
    [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];

fn err(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("PNG: {}", m.into()))
}

/// Whether `data` starts with the PNG signature.
#[must_use]
pub fn is_png(data: &[u8]) -> bool {
    data.starts_with(SIGNATURE)
}

/// CRC-32 (ISO 3309 / ITU-T V.42, as used by PNG).
#[must_use]
pub fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (n, slot) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *slot = c;
    }
    !data.iter().fold(!0u32, |c, &b| table[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8))
}

struct Header {
    width: u32,
    height: u32,
    bits: u8,
    color_type: u8,
    interlaced: bool,
}

impl Header {
    fn channels(&self) -> usize {
        match self.color_type {
            0 | 3 => 1,
            4 => 2,
            2 => 3,
            _ => 4,
        }
    }
}

/// Decodes a PNG file. `max_pixels` bounds width x height.
pub fn decode_png(data: &[u8], max_pixels: u64) -> Result<Image> {
    if !is_png(data) {
        return Err(err("missing signature"));
    }
    let mut pos = 8usize;
    let mut header: Option<Header> = None;
    let mut palette: Option<Vec<u8>> = None;
    let mut trns: Option<Vec<u8>> = None;
    let mut profile: Option<Vec<u8>> = None;
    let mut chunks = ColorChunks::default();
    let mut idat = Vec::new();
    let mut seen_idat = false;
    let mut idat_closed = false;
    let mut ended = false;
    while pos < data.len() {
        let len = data.get(pos..pos + 4).ok_or_else(|| err("truncated chunk"))?;
        let len = u32::from_be_bytes([len[0], len[1], len[2], len[3]]) as usize;
        let end = pos.checked_add(12 + len).filter(|&e| e <= data.len()).ok_or_else(|| err("truncated chunk"))?;
        let tag = &data[pos + 4..pos + 8];
        let body = &data[pos + 8..pos + 8 + len];
        let crc = u32::from_be_bytes([data[end - 4], data[end - 3], data[end - 2], data[end - 1]]);
        if crc32(&data[pos + 4..pos + 8 + len]) != crc {
            return Err(err(format!("CRC mismatch in chunk {}", String::from_utf8_lossy(tag))));
        }
        if header.is_none() && tag != b"IHDR" {
            return Err(err("IHDR shall be the first chunk"));
        }
        if seen_idat && tag != b"IDAT" {
            // Any other chunk after IDAT ends the IDAT run.
            idat_closed = true;
        }
        match tag {
            b"IHDR" => header = Some(parse_ihdr(body, max_pixels)?),
            b"PLTE" => {
                if body.is_empty() || !body.len().is_multiple_of(3) || body.len() > 768 {
                    return Err(err("invalid PLTE length"));
                }
                palette = Some(body.to_vec());
            }
            b"tRNS" => trns = Some(body.to_vec()),
            b"iCCP" => {
                if profile.is_some() || palette.is_some() || seen_idat {
                    return Err(err("iCCP shall occur once, before PLTE and IDAT"));
                }
                profile = Some(parse_iccp(body)?);
            }
            b"cICP" | b"sRGB" | b"gAMA" | b"cHRM" => {
                if palette.is_some() || seen_idat || !color_chunk(&mut chunks, tag, body)? {
                    let tag = String::from_utf8_lossy(tag);
                    return Err(err(format!("{tag} shall occur once, before PLTE and IDAT")));
                }
            }
            b"IDAT" => {
                if idat_closed {
                    return Err(err("IDAT chunks shall be consecutive"));
                }
                seen_idat = true;
                idat.extend_from_slice(body);
            }
            b"IEND" => {
                ended = true;
                break;
            }
            other => {
                if other[0].is_ascii_uppercase() {
                    return Err(err(format!("unknown critical chunk {}", String::from_utf8_lossy(other))));
                }
                // Ancillary chunk: ignored.
            }
        }
        pos = end;
    }
    let h = header.ok_or_else(|| err("no IHDR"))?;
    if !ended {
        return Err(err("missing IEND"));
    }
    if idat.is_empty() {
        return Err(err("no image data"));
    }
    if h.color_type == 3 && palette.is_none() {
        return Err(err("palette image without PLTE"));
    }
    let raw_len = expected_raw_len(&h)?;
    let raw = decode_zlib(&idat, raw_len)?;
    if raw.len() != raw_len {
        return Err(err(format!("decompressed data has {} bytes, {raw_len} expected", raw.len())));
    }
    let channels = h.channels();
    let full_row = row_bytes(h.width, channels, h.bits);
    let pixels = if h.interlaced { deinterlace(&raw, &h)? } else { decode_predictor(&raw, &params(&h, h.width))? };
    debug_assert_eq!(pixels.len(), full_row * h.height as usize);
    let mut image = split(&h, pixels, palette, trns)?;
    image.icc_profile = profile;
    image.color_chunks = chunks;
    Ok(image)
}

/// Keeps a statement about the colours. Returns whether it is the first one
/// of its kind.
fn color_chunk(chunks: &mut ColorChunks, tag: &[u8], body: &[u8]) -> Result<bool> {
    let invalid = || err(format!("invalid {} chunk", String::from_utf8_lossy(tag)));
    // PNG limits numbers to 31 bits.
    let numbers: Vec<u32> = body.as_chunks::<4>().0.iter().map(|b| u32::from_be_bytes(*b)).collect();
    let numbers = || if numbers.iter().all(|n| *n <= 0x7FFF_FFFF) { Ok(&numbers) } else { Err(invalid()) };
    Ok(match (tag, body.len()) {
        (b"cICP", 4) => chunks.code_points.replace([body[0], body[1], body[2], body[3]]).is_none(),
        (b"sRGB", 1) if body[0] <= 3 => chunks.srgb.replace(body[0]).is_none(),
        (b"gAMA", 4) => chunks.gamma.replace(numbers()?[0]).is_none(),
        (b"cHRM", 32) => {
            let values = <[u32; 8]>::try_from(numbers()?.as_slice()).map_err(|_| invalid())?;
            chunks.chromaticities.replace(values).is_none()
        }
        _ => return Err(invalid()),
    })
}

/// The profile after its name and the compression method.
fn parse_iccp(body: &[u8]) -> Result<Vec<u8>> {
    let name = body.iter().position(|&b| b == 0).filter(|n| (1..=79).contains(n));
    let Some([0, compressed @ ..]) = name.and_then(|n| body.get(n + 1..)) else {
        return Err(err("invalid iCCP chunk"));
    };
    decode_zlib(compressed, MAX_PROFILE)
}

fn parse_ihdr(body: &[u8], max_pixels: u64) -> Result<Header> {
    if body.len() != 13 {
        return Err(err("IHDR shall be 13 bytes"));
    }
    let width = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
    let height = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
    let (bits, color_type, compression, filter, interlace) = (body[8], body[9], body[10], body[11], body[12]);
    if width == 0 || height == 0 || width > 0x7FFF_FFFF || height > 0x7FFF_FFFF {
        return Err(err("invalid dimensions"));
    }
    if u64::from(width) * u64::from(height) > max_pixels {
        return Err(Error::new(ErrorKind::LimitExceeded, "PNG: image exceeds the pixel limit"));
    }
    let valid = match color_type {
        0 => matches!(bits, 1 | 2 | 4 | 8 | 16),
        3 => matches!(bits, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(bits, 8 | 16),
        _ => false,
    };
    if !valid {
        return Err(err(format!("invalid colour type {color_type} / bit depth {bits}")));
    }
    if compression != 0 || filter != 0 || interlace > 1 {
        return Err(err("unsupported compression, filter or interlace method"));
    }
    Ok(Header { width, height, bits, color_type, interlaced: interlace == 1 })
}

fn params(h: &Header, columns: u32) -> PredictorParams {
    PredictorParams {
        predictor: 15,
        colors: h.channels(),
        bits_per_component: usize::from(h.bits),
        columns: columns as usize,
    }
}

fn pass_size(h: &Header, (x0, y0, dx, dy): (u32, u32, u32, u32)) -> (u32, u32) {
    let w = if h.width > x0 { (h.width - x0).div_ceil(dx) } else { 0 };
    let hh = if h.height > y0 { (h.height - y0).div_ceil(dy) } else { 0 };
    (w, hh)
}

fn expected_raw_len(h: &Header) -> Result<usize> {
    let channels = h.channels();
    let one = |w: u32, hh: u32| -> usize {
        if w == 0 || hh == 0 { 0 } else { (row_bytes(w, channels, h.bits) + 1) * hh as usize }
    };
    let total = if h.interlaced {
        ADAM7
            .iter()
            .map(|&p| {
                let (w, hh) = pass_size(h, p);
                one(w, hh)
            })
            .sum()
    } else {
        one(h.width, h.height)
    };
    Ok(total)
}

fn deinterlace(raw: &[u8], h: &Header) -> Result<Vec<u8>> {
    let channels = h.channels();
    let full_row = row_bytes(h.width, channels, h.bits);
    let mut out = vec![0u8; full_row * h.height as usize];
    let mut pos = 0usize;
    for pass in ADAM7 {
        let (w, hh) = pass_size(h, pass);
        if w == 0 || hh == 0 {
            continue;
        }
        let len = (row_bytes(w, channels, h.bits) + 1) * hh as usize;
        let sub =
            decode_predictor(raw.get(pos..pos + len).ok_or_else(|| err("truncated interlace pass"))?, &params(h, w))?;
        pos += len;
        let sub_row = row_bytes(w, channels, h.bits);
        let (x0, y0, dx, dy) = pass;
        for py in 0..hh {
            let y = y0 + py * dy;
            for px in 0..w {
                let x = x0 + px * dx;
                for c in 0..channels {
                    let v = read_sample(&sub[py as usize * sub_row..], px as usize * channels + c, h.bits);
                    write_sample(&mut out[y as usize * full_row..], x as usize * channels + c, h.bits, v);
                }
            }
        }
    }
    Ok(out)
}

/// Separates colour and alpha, and turns tRNS into a soft mask or colour key.
fn split(h: &Header, pixels: Vec<u8>, palette: Option<Vec<u8>>, trns: Option<Vec<u8>>) -> Result<Image> {
    let (w, hh) = (h.width, h.height);
    let n = w as usize * hh as usize;
    match h.color_type {
        0 | 2 => {
            let color = if h.color_type == 0 { ColorSpace::Gray } else { ColorSpace::Rgb };
            let mut img = Image::new(w, hh, color, h.bits, pixels)?;
            if let Some(t) = trns {
                let comps = img.color.components();
                if t.len() != comps * 2 {
                    return Err(err("tRNS has the wrong length"));
                }
                let mask = (1u32 << h.bits) - 1;
                img.color_key =
                    Some(t.chunks(2).map(|c| (u32::from(u16::from_be_bytes([c[0], c[1]])) & mask) as u16).collect());
            }
            Ok(img)
        }
        3 => {
            let palette = palette.ok_or_else(|| err("palette image without PLTE"))?;
            let entries = palette.len() / 3;
            let mut img = Image::new(w, hh, ColorSpace::Indexed { palette }, h.bits, pixels)?;
            let row = row_bytes(w, 1, h.bits);
            for y in 0..hh {
                for x in 0..w {
                    if usize::from(read_sample(&img.data[y as usize * row..], x as usize, h.bits)) >= entries {
                        return Err(err("palette index out of range"));
                    }
                }
            }
            if let Some(t) = trns {
                if t.len() > entries {
                    return Err(err("tRNS has more entries than the palette"));
                }
                let mut alpha = Vec::with_capacity(n);
                for y in 0..hh {
                    for x in 0..w {
                        let i = usize::from(read_sample(&img.data[y as usize * row..], x as usize, h.bits));
                        alpha.push(t.get(i).copied().unwrap_or(255));
                    }
                }
                img = img.with_alpha8(alpha)?;
            }
            Ok(img)
        }
        _ => {
            // 4 (grey + alpha) or 6 (RGBA): 8 or 16 bits per sample.
            let (comps, color) = if h.color_type == 4 { (1, ColorSpace::Gray) } else { (3, ColorSpace::Rgb) };
            let bytes = usize::from(h.bits / 8);
            let mut color_data = Vec::with_capacity(n * comps * bytes);
            let mut alpha = Vec::with_capacity(n * bytes);
            for px in pixels.chunks_exact((comps + 1) * bytes) {
                color_data.extend_from_slice(&px[..comps * bytes]);
                alpha.extend_from_slice(&px[comps * bytes..]);
            }
            let mut img = Image::new(w, hh, color, h.bits, color_data)?;
            img.alpha = Some(alpha);
            img.alpha_bits = h.bits;
            img.validate()?;
            Ok(img)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_check_value() {
        // The standard CRC-32 check value for "123456789".
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }
}
