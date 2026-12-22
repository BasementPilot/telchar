//! LZW and Flate predictor functions (7.4.4.4, Tables 8-10).

use telchar_syntax::{Dictionary, Error, ErrorKind, Result};

/// Predictor parameters from a `DecodeParms` dictionary (Table 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PredictorParams {
    /// 1 (none), 2 (TIFF) or 10-15 (PNG).
    pub predictor: i64,
    /// Colour components per sample (default 1).
    pub colors: usize,
    /// Bits per component: 1, 2, 4, 8 or 16 (default 8).
    pub bits_per_component: usize,
    /// Samples per row (default 1).
    pub columns: usize,
}

impl Default for PredictorParams {
    fn default() -> Self {
        Self { predictor: 1, colors: 1, bits_per_component: 8, columns: 1 }
    }
}

fn err(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, message)
}

impl PredictorParams {
    /// Reads Table 8 entries, validating their ranges.
    pub fn from_dict(d: Option<&Dictionary>) -> Result<Self> {
        let mut p = Self::default();
        let Some(d) = d else { return Ok(p) };
        let get = |key: &str, default: i64| -> Result<i64> {
            match d.get(key) {
                None => Ok(default),
                Some(o) => o.as_integer().ok_or_else(|| err(format!("DecodeParms {key} shall be an integer"))),
            }
        };
        p.predictor = get("Predictor", 1)?;
        if !matches!(p.predictor, 1 | 2 | 10..=15) {
            return Err(err(format!("Predictor {} is not one of 1, 2, 10-15 (Table 10)", p.predictor)));
        }
        let colors = get("Colors", 1)?;
        let bpc = get("BitsPerComponent", 8)?;
        let columns = get("Columns", 1)?;
        if colors < 1 || columns < 1 {
            return Err(err("Colors and Columns shall be at least 1"));
        }
        if !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
            return Err(err("BitsPerComponent shall be 1, 2, 4, 8 or 16"));
        }
        p.colors = usize::try_from(colors).map_err(|_| err("Colors too large"))?;
        p.bits_per_component = bpc as usize;
        p.columns = usize::try_from(columns).map_err(|_| err("Columns too large"))?;
        Ok(p)
    }

    /// Bytes per row, rounded up to a whole byte.
    fn row_bytes(&self) -> Result<usize> {
        self.colors
            .checked_mul(self.bits_per_component)
            .and_then(|b| b.checked_mul(self.columns))
            .map(|bits| bits.div_ceil(8))
            .ok_or_else(|| err("predictor row size overflows"))
    }

    /// Bytes per complete pixel, at least 1 (PNG "bpp").
    fn pixel_bytes(&self) -> usize {
        self.colors.saturating_mul(self.bits_per_component).div_ceil(8).max(1)
    }
}

/// Reverses the predictor applied before encoding.
pub fn decode_predictor(data: &[u8], p: &PredictorParams) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    predictor_into(data, p, &mut out).map(|()| out)
}

/// The rows before an error are in `out`, which is empty at first.
pub(crate) fn predictor_into(data: &[u8], p: &PredictorParams, out: &mut Vec<u8>) -> Result<()> {
    match p.predictor {
        1 => out.extend_from_slice(data),
        2 => *out = decode_tiff(data, p)?,
        _ => decode_png(data, p, out)?,
    }
    Ok(())
}

fn decode_png(data: &[u8], p: &PredictorParams, out: &mut Vec<u8>) -> Result<()> {
    let row = p.row_bytes()?;
    let bpp = p.pixel_bytes();
    out.reserve(data.len());
    // A row cannot be longer than the data, whatever the parameters say.
    let width = row.min(data.len());
    let mut prev = vec![0u8; width];
    let mut cur = vec![0u8; width];
    for chunk in data.chunks(row.saturating_add(1)) {
        let (&tag, bytes) = chunk.split_first().ok_or_else(|| err("empty PNG predictor row"))?;
        // A short final row is decoded as far as it goes.
        cur[..bytes.len()].copy_from_slice(bytes);
        let n = bytes.len();
        for i in 0..n {
            let left = if i >= bpp { cur[i - bpp] } else { 0 };
            let up = prev[i];
            let up_left = if i >= bpp { prev[i - bpp] } else { 0 };
            let pred = match tag {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, up_left),
                t => return Err(err(format!("invalid PNG predictor tag {t}"))),
            };
            cur[i] = cur[i].wrapping_add(pred);
        }
        out.extend_from_slice(&cur[..n]);
        std::mem::swap(&mut prev, &mut cur);
    }
    Ok(())
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = ((p - i16::from(a)).abs(), (p - i16::from(b)).abs(), (p - i16::from(c)).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn decode_tiff(data: &[u8], p: &PredictorParams) -> Result<Vec<u8>> {
    let row = p.row_bytes()?;
    let mut out = data.to_vec();
    let bpc = p.bits_per_component;
    for line in out.chunks_mut(row) {
        match bpc {
            8 => {
                for i in p.colors..line.len() {
                    line[i] = line[i].wrapping_add(line[i - p.colors]);
                }
            }
            16 => {
                let step = 2 * p.colors;
                let mut i = step;
                while i + 1 < line.len() {
                    let prev = u16::from_be_bytes([line[i - step], line[i - step + 1]]);
                    let v = u16::from_be_bytes([line[i], line[i + 1]]).wrapping_add(prev);
                    line[i..i + 2].copy_from_slice(&v.to_be_bytes());
                    i += 2;
                }
            }
            _ => {
                // 1, 2 or 4 bits: unpack, add modulo 2^bpc, repack.
                let samples = p.columns * p.colors;
                let mask = (1u16 << bpc) - 1;
                let get = |line: &[u8], k: usize| -> u16 {
                    let bit = k * bpc;
                    (u16::from(line[bit / 8]) >> (8 - bpc - bit % 8)) & mask
                };
                for k in p.colors..samples {
                    if (k * bpc) / 8 >= line.len() {
                        break;
                    }
                    let v = (get(line, k) + get(line, k - p.colors)) & mask;
                    let bit = k * bpc;
                    let shift = 8 - bpc - bit % 8;
                    line[bit / 8] = (line[bit / 8] & !((mask as u8) << shift)) | ((v as u8) << shift);
                }
            }
        }
    }
    Ok(out)
}

/// Applies PNG prediction for encoding (Predictor 15: the filter with the
/// smallest sum of absolute differences is chosen per row).
pub fn encode_png(data: &[u8], p: &PredictorParams) -> Result<Vec<u8>> {
    let row = p.row_bytes()?;
    let bpp = p.pixel_bytes();
    if row == 0 || !data.len().is_multiple_of(row) {
        return Err(err("data length is not a whole number of rows"));
    }
    let zero = vec![0u8; row];
    let mut out = Vec::with_capacity(data.len() + data.len() / row);
    let mut prev: &[u8] = &zero;
    let mut candidates = vec![vec![0u8; row]; 5];
    for cur in data.chunks(row) {
        // The bytes to the left and above it; 0 for the first pixel.
        let start = bpp.min(row);
        let (first, rest) = cur.split_at(start);
        let (left, up, up_left) = (&cur[..row - start], &prev[start..], &prev[..row - start]);
        for (tag, cand) in candidates.iter_mut().enumerate() {
            let (cand_first, cand_rest) = cand.split_at_mut(start);
            for ((out, x), up) in cand_first.iter_mut().zip(first).zip(prev) {
                let pred = match tag {
                    0 | 1 => 0,
                    3 => up / 2,
                    _ => *up,
                };
                *out = x.wrapping_sub(pred);
            }
            let places = cand_rest.iter_mut().zip(rest).zip(left.iter().zip(up).zip(up_left));
            match tag {
                0 => cand_rest.copy_from_slice(rest),
                1 => places.for_each(|((out, x), ((left, _), _))| *out = x.wrapping_sub(*left)),
                2 => places.for_each(|((out, x), ((_, up), _))| *out = x.wrapping_sub(*up)),
                3 => places.for_each(|((out, x), ((left, up), _))| {
                    *out = x.wrapping_sub(((u16::from(*left) + u16::from(*up)) / 2) as u8);
                }),
                _ => places
                    .for_each(|((out, x), ((left, up), corner))| *out = x.wrapping_sub(paeth(*left, *up, *corner))),
            }
        }
        let score = |c: &[u8]| c.iter().map(|&b| u64::from((b as i8).unsigned_abs())).sum::<u64>();
        let (best, _) = candidates.iter().enumerate().min_by_key(|(_, c)| score(c)).unwrap_or((0, &candidates[0]));
        out.push(best as u8);
        out.extend_from_slice(&candidates[best]);
        prev = cur;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use telchar_syntax::Object;

    fn params(predictor: i64, colors: usize, bpc: usize, columns: usize) -> PredictorParams {
        PredictorParams { predictor, colors, bits_per_component: bpc, columns }
    }

    fn image(len: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * 7 + i / 13) % 251) as u8).collect()
    }

    #[test]
    fn png_round_trip() {
        for (colors, bpc, columns) in [(1, 8, 10), (3, 8, 7), (4, 16, 5), (1, 1, 19), (3, 4, 3)] {
            let p = params(15, colors, bpc, columns);
            let data = image(p.row_bytes().unwrap() * 9);
            let enc = encode_png(&data, &p).unwrap();
            assert_eq!(enc.len(), data.len() + 9);
            assert_eq!(decode_predictor(&enc, &p).unwrap(), data);
        }
    }

    #[test]
    fn png_each_tag_decodes() {
        // One row of 4 grey samples; each tag applied by hand.
        let p = params(10, 1, 8, 4);
        // Row 1 raw [10 20 30 40]; row 2 with tag 2 (Up) diffs [1 1 1 1].
        let enc = [0, 10, 20, 30, 40, 2, 1, 1, 1, 1, 1, 5, 5, 5, 5, 3, 0, 0, 0, 0, 4, 0, 0, 0, 0];
        let dec = decode_predictor(&enc, &p).unwrap();
        assert_eq!(&dec[..8], &[10, 20, 30, 40, 11, 21, 31, 41]);
        assert_eq!(&dec[8..12], &[5, 10, 15, 20], "Sub");
        assert_eq!(&dec[12..16], &[2, 6, 10, 15], "Average: (left + up) / 2");
        assert_eq!(&dec[16..20], &[2, 6, 10, 15], "Paeth with zero diffs");
        assert!(decode_predictor(&[5, 1, 2, 3, 4], &p).is_err(), "tag 5 is invalid");
    }

    #[test]
    fn tiff_predictor_2() {
        // 8-bit RGB: each component predicted from the previous pixel's component.
        let p = params(2, 3, 8, 3);
        let enc = [10, 20, 30, 1, 2, 3, 1, 2, 3];
        assert_eq!(decode_predictor(&enc, &p).unwrap(), [10, 20, 30, 11, 22, 33, 12, 24, 36]);
        // 16-bit grey.
        let p = params(2, 1, 16, 2);
        assert_eq!(decode_predictor(&[0x01, 0xFF, 0x00, 0x02], &p).unwrap(), [0x01, 0xFF, 0x02, 0x01]);
        // 4-bit grey: samples 3, +2, +15 (mod 16) -> 3, 5, 4.
        let p = params(2, 1, 4, 3);
        assert_eq!(decode_predictor(&[0x32, 0xF0], &p).unwrap(), [0x35, 0x40]);
        // 1-bit: 1, +1, +0 -> 1, 0, 0.
        let p = params(2, 1, 1, 3);
        assert_eq!(decode_predictor(&[0b1100_0000], &p).unwrap(), [0b1000_0000]);
    }

    #[test]
    fn params_validation() {
        let d = Dictionary::new().with("Predictor", 12).with("Colors", 3).with("Columns", 100);
        let p = PredictorParams::from_dict(Some(&d)).unwrap();
        assert_eq!((p.predictor, p.colors, p.bits_per_component, p.columns), (12, 3, 8, 100));
        for bad in [
            Dictionary::new().with("Predictor", 3),
            Dictionary::new().with("Predictor", 12).with("BitsPerComponent", 3),
            Dictionary::new().with("Predictor", 12).with("Columns", 0),
            Dictionary::new().with("Predictor", Object::name("x")),
        ] {
            assert!(PredictorParams::from_dict(Some(&bad)).is_err());
        }
    }

    #[test]
    fn rows_longer_than_the_data() {
        // Only the data are decoded; the stated row would need 160 GiB.
        let p = params(12, 1 << 32, 8, 40);
        assert_eq!(decode_predictor(&[2, 1, 2, 3], &p).unwrap(), [1, 2, 3]);
        let p = params(2, 1 << 32, 8, 40);
        assert_eq!(decode_predictor(&[1, 2, 3], &p).unwrap(), [1, 2, 3]);
    }

    /// Prediction before the filters were applied one after another.
    fn old_encode_png(data: &[u8], p: &PredictorParams) -> Result<Vec<u8>> {
        let row = p.row_bytes()?;
        let bpp = p.pixel_bytes();
        if row == 0 || !data.len().is_multiple_of(row) {
            return Err(err("data length is not a whole number of rows"));
        }
        let zero = vec![0u8; row];
        let mut out = Vec::with_capacity(data.len() + data.len() / row);
        let mut prev: &[u8] = &zero;
        let mut candidates = vec![vec![0u8; row]; 5];
        for cur in data.chunks(row) {
            for (tag, cand) in candidates.iter_mut().enumerate() {
                for i in 0..row {
                    let left = if i >= bpp { cur[i - bpp] } else { 0 };
                    let up_left = if i >= bpp { prev[i - bpp] } else { 0 };
                    let pred = match tag {
                        0 => 0,
                        1 => left,
                        2 => prev[i],
                        3 => ((u16::from(left) + u16::from(prev[i])) / 2) as u8,
                        _ => paeth(left, prev[i], up_left),
                    };
                    cand[i] = cur[i].wrapping_sub(pred);
                }
            }
            let score = |c: &[u8]| c.iter().map(|&b| u64::from((b as i8).unsigned_abs())).sum::<u64>();
            let (best, _) = candidates.iter().enumerate().min_by_key(|(_, c)| score(c)).unwrap_or((0, &candidates[0]));
            out.push(best as u8);
            out.extend_from_slice(&candidates[best]);
            prev = cur;
        }
        Ok(out)
    }

    #[test]
    fn png_prediction_is_the_same_as_before() {
        let mut state = 5u32;
        for (colors, bpc, columns) in
            [(1, 8, 1), (1, 8, 37), (3, 8, 20), (4, 8, 9), (4, 16, 7), (1, 1, 61), (3, 4, 5), (2, 2, 3)]
        {
            let p = params(15, colors, bpc, columns);
            let data: Vec<u8> = (0..p.row_bytes().unwrap() * 23)
                .map(|i| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    // Smooth parts and noise, so that each filter wins somewhere.
                    if i % 50 < 30 { (i / 3) as u8 } else { (state >> 24) as u8 }
                })
                .collect();
            assert_eq!(encode_png(&data, &p).unwrap(), old_encode_png(&data, &p).unwrap());
        }
    }
}
