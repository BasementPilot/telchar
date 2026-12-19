//! BMP files of Windows and OS/2: 1 to 32 bits for each pixel, colour
//! tables, run lengths, bit masks, and the colours that versions 4 and 5
//! state.

use crate::image::{ColorSpace, Image, row_bytes, write_sample};
use telchar_syntax::{Error, ErrorKind, Result};

/// The sizes of the known headers.
const HEADERS: [usize; 8] = [12, 16, 40, 52, 56, 64, 108, 124];

fn err(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("BMP: {}", m.into()))
}

fn unsupported(m: &str) -> Error {
    Error::unsupported("8.9", format!("BMP: {m}"))
}

fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

fn long(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(short(data, at)?) | u32::from(short(data, at + 2)?) << 16)
}

/// Whether `data` starts with the signature of a BMP file and a known header.
#[must_use]
pub fn is_bmp(data: &[u8]) -> bool {
    data.starts_with(b"BM") && long(data, 14).is_some_and(|size| HEADERS.contains(&(size as usize)))
}

/// How the pixels are stored.
enum Coding {
    Plain,
    Runs,
    Masks([u32; 4]),
}

/// Decodes a BMP file. `max_pixels` bounds width x height.
///
/// Pixels with a colour table keep it, others become RGB with 8 bits. The
/// opacity counts if the file has a mask for it, unless it is 0 everywhere,
/// which programs write that do not know it. Gammas and primary colours in the file are
/// ignored; sRGB and ICC profiles are kept.
pub fn decode_bmp(data: &[u8], max_pixels: u64) -> Result<Image> {
    if !is_bmp(data) {
        return Err(err("missing signature or unknown header"));
    }
    let early = || err("the file ends too early");
    let start = long(data, 10).ok_or_else(early)? as usize;
    let dib = &data[14..];
    let size = long(dib, 0).ok_or_else(early)? as usize;
    let header = dib.get(..size).ok_or_else(early)?;
    let is_old = size == 12;
    let field = |at: usize| long(header, at).unwrap_or(0);
    let (width, height, bits) = if is_old {
        let field = |at: usize| i64::from(short(header, at).unwrap_or(0));
        (field(4), field(6), field(10))
    } else {
        let bits = i64::from(short(header, 14).unwrap_or(0));
        (i64::from(field(4) as i32), i64::from(field(8) as i32), bits)
    };
    let (is_downward, height) = (height < 0, height.unsigned_abs());
    let width = u64::try_from(width).ok().filter(|w| *w > 0).ok_or_else(|| err("the width is invalid"))?;
    if height == 0 {
        return Err(err("the height is invalid"));
    }
    if width.saturating_mul(height) > max_pixels {
        return Err(Error::new(ErrorKind::LimitExceeded, format!("BMP: {width} x {height} pixels exceed the limit")));
    }
    let coding = match (field(16), bits) {
        (_, 1 | 2 | 4 | 8 | 24) if is_old || field(16) == 0 => Coding::Plain,
        (0, 16) if !is_old => Coding::Masks([0x7C00, 0x03E0, 0x001F, 0]),
        (0, 32) if !is_old => Coding::Masks([0x00FF_0000, 0xFF00, 0xFF, 0]),
        (1, 8) | (2, 4) if size != 64 && size != 16 => Coding::Runs,
        (code @ (3 | 6), 16 | 32) if size != 64 && size != 16 => {
            // Since version 3 the masks are in the header, before they follow it.
            let count = if size >= 56 || code == 6 { 4 } else { 3 };
            let mut masks = [0; 4];
            for (i, mask) in masks.iter_mut().take(count).enumerate() {
                *mask = long(dib, 40 + 4 * i).ok_or_else(early)?;
            }
            Coding::Masks(masks)
        }
        (4 | 5, _) => return Err(unsupported("JPEG or PNG data in the file")),
        (code, bits) => return Err(unsupported(&format!("{bits} bits for each pixel with the compression {code}"))),
    };
    let (columns, rows, bits) = (width as usize, height as usize, bits as u8);
    let pixels = data.get(start..).ok_or_else(early)?;
    // The row of the image for a row of the file.
    let place = |row: usize| if is_downward { row } else { rows - 1 - row };
    // Rows have a multiple of 4 bytes.
    let length = row_bytes(width as u32, 1, bits);
    let stride = length.next_multiple_of(4);
    let needed = stride.checked_mul(rows - 1).and_then(|n| n.checked_add(length));
    if !matches!(coding, Coding::Runs) && needed.is_none_or(|needed| needed > pixels.len()) {
        return Err(early());
    }
    let lines = || pixels.chunks(stride).take(rows).map(|row| &row[..length]).enumerate();

    let mut image = if bits <= 8 {
        let mut out = vec![0; length * rows];
        if matches!(coding, Coding::Runs) {
            if is_downward {
                return Err(err("compressed rows cannot begin at the top"));
            }
            runs(pixels, (columns, rows), bits, &mut out)?;
        } else {
            for (row, line) in lines() {
                out[place(row) * length..][..length].copy_from_slice(line);
            }
        }
        // The colours follow the header: blue, green, red, and 0 in new files.
        let entry = if is_old { 3 } else { 4 };
        let most = 1 << bits;
        let stated = if is_old || size < 36 { 0 } else { field(32) as usize };
        let stated = if stated == 0 || stated > most { most } else { stated };
        let space = start.saturating_sub(14 + size) / entry;
        let table = dib.get(size..).unwrap_or_default().chunks_exact(entry).take(stated.min(space));
        let mut palette: Vec<u8> = table.flat_map(|c| [c[2], c[1], c[0]]).collect();
        if palette.is_empty() {
            return Err(err("there is no colour table"));
        }
        // Indices without a colour are black.
        palette.resize(most * 3, 0);
        Image::new(width as u32, height as u32, ColorSpace::Indexed { palette }, bits, out)?
    } else {
        let mut out = vec![0; columns * rows * 3];
        let mut alpha = None;
        if let Coding::Masks(masks) = coding {
            let channels = masks.map(channel);
            let [Some(red), Some(green), Some(blue), opacity] = channels else {
                return Err(err("a mask of the colours is invalid"));
            };
            if masks[3] != 0 && opacity.is_none() {
                return Err(err("the mask of the opacity is invalid"));
            }
            let bytes = usize::from(bits / 8);
            let mut opacities = opacity.map(|_| vec![0; columns * rows]);
            for (row, line) in lines() {
                let first = place(row) * columns;
                for (x, pixel) in line.chunks_exact(bytes).enumerate() {
                    let pixel = pixel.iter().rev().fold(0, |all, byte| all << 8 | u32::from(*byte));
                    let at = (first + x) * 3;
                    out[at..at + 3].copy_from_slice(&[red, green, blue].map(|c| value(pixel, c)));
                    if let (Some(all), Some(opacity)) = (&mut opacities, opacity) {
                        all[first + x] = value(pixel, opacity);
                    }
                }
            }
            alpha = opacities.filter(|all| all.iter().any(|a| *a != 0) && all.iter().any(|a| *a != 255));
        } else {
            for (row, line) in lines() {
                let target = out[place(row) * columns * 3..].as_chunks_mut::<3>().0;
                target
                    .iter_mut()
                    .zip(line.as_chunks::<3>().0)
                    .for_each(|(to, c)| to.copy_from_slice(&[c[2], c[1], c[0]]));
            }
        }
        let image = Image::new(width as u32, height as u32, ColorSpace::Rgb, 8, out)?;
        match alpha {
            Some(alpha) => image.with_alpha8(alpha)?,
            None => image,
        }
    };
    if size >= 108 {
        let intent = match (size, field(108)) {
            (124, 1) => 2,
            (124, 2) => 1,
            (124, 8) => 3,
            _ => 0,
        };
        match &field(56).to_be_bytes() {
            b"sRGB" | b"Win " => image.color_chunks.srgb = Some(intent),
            b"MBED" if size == 124 => {
                let (at, length) = (field(112) as usize, field(116) as usize);
                let profile = at.checked_add(length).and_then(|end| dib.get(at..end));
                image.icc_profile = Some(profile.ok_or_else(|| err("the ICC profile is not in the file"))?.to_vec());
            }
            b"LINK" => return Err(unsupported("the colours are described by another file")),
            _ => {}
        }
    }
    Ok(image)
}

/// The place and the greatest value of a mask, whose bits have to be together.
fn channel(mask: u32) -> Option<(u32, u32)> {
    let shift = mask.trailing_zeros();
    let greatest = mask.checked_shr(shift)?;
    (greatest & greatest.wrapping_add(1) == 0).then_some((shift, greatest))
}

fn value(pixel: u32, (shift, greatest): (u32, u32)) -> u8 {
    let (value, greatest) = (u64::from(pixel >> shift & greatest), u64::from(greatest));
    ((value * 255 + greatest / 2) / greatest) as u8
}

/// Decodes run lengths. Pixels that are left out have the index 0.
fn runs(data: &[u8], (columns, rows): (usize, usize), bits: u8, out: &mut [u8]) -> Result<()> {
    let stride = row_bytes(columns as u32, 1, bits);
    let (mut x, mut y) = (0, 0);
    let mut set = |x: usize, y: usize, index: u8| {
        // Some files have a few pixels more than they need.
        if x < columns && y < rows {
            write_sample(&mut out[(rows - 1 - y) * stride..], x, bits, u16::from(index));
        }
    };
    let nibble = |byte: u8, i: usize| if i.is_multiple_of(2) { byte >> 4 } else { byte & 15 };
    let mut at = 0;
    // The last rows can be left out, but not cut off.
    while y < rows {
        let pair = data.get(at..at + 2).ok_or_else(|| err("the file ends too early"))?;
        at += 2;
        match (pair[0], pair[1]) {
            (0, 0) => (x, y) = (0, y + 1),
            (0, 1) => return Ok(()),
            (0, 2) => {
                let step = data.get(at..at + 2).ok_or_else(|| err("the file ends too early"))?;
                (x, y) = (x + usize::from(step[0]), y + usize::from(step[1]));
                at += 2;
            }
            (0, count) => {
                let count = usize::from(count);
                let length = row_bytes(count as u32, 1, bits);
                let plain = data.get(at..at + length).ok_or_else(|| err("the file ends too early"))?;
                (0..count).for_each(|i| set(x + i, y, if bits == 8 { plain[i] } else { nibble(plain[i / 2], i) }));
                at += length.next_multiple_of(2);
                x += count;
            }
            (count, color) => {
                let count = usize::from(count);
                (0..count).for_each(|i| set(x + i, y, if bits == 8 { color } else { nibble(color, i) }));
                x += count;
            }
        }
    }
    Ok(())
}
