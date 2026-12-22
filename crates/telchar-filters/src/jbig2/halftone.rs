//! Pattern dictionaries (ITU-T T.88, 6.7) and halftone regions (6.6).

use super::bitmap::{Bitmap, Budget, Operator};
use super::generic::{GenericParams, decode_generic, decode_generic_mmr};
use super::{bad, log2_ceil};
use crate::mq::MqDecoder;
use telchar_syntax::{Error, ErrorKind, Result};

/// The parameters for patterns and for the planes of their numbers, where
/// only the first adaptive pixel differs.
fn generic_params(template: usize, first: (i8, i8)) -> GenericParams {
    let mut adaptive = vec![first, (-3, -1), (2, -2), (-2, -2)];
    adaptive.truncate(GenericParams::adaptive_pixels(template, false));
    GenericParams { template, extended: false, typical: false, adaptive }
}

/// Decodes the patterns, which all have the same size. `template` is `None`
/// for Group 4 coding.
pub(super) fn decode_patterns(
    data: &[u8],
    template: Option<usize>,
    (width, height): (u8, u8),
    greatest: u32,
    budget: &mut Budget,
) -> Result<Vec<Bitmap>> {
    if width == 0 || height == 0 {
        return Err(bad("patterns shall have a size (T.88, 7.4.4.1)"));
    }
    let (columns, rows) = (usize::from(width), usize::from(height));
    let count = greatest as usize + 1;
    let size = (count.saturating_mul(columns), rows);
    let all = match template {
        None => decode_generic_mmr(data, size, budget)?.0,
        Some(template) => {
            // Table 27. The place of the pixel has only 8 bits.
            let first = i8::try_from(-i16::from(width));
            let first = first.map_err(|_| bad("arithmetic coded patterns are wider than 128 pixels"))?;
            let contexts = &mut GenericParams::contexts();
            let params = generic_params(template, (first, 0));
            decode_generic(&mut MqDecoder::new(data), contexts, size, &params, None, budget)?
        }
    };
    (0..count).map(|i| all.part((i * columns) as i64, 0, columns, rows, budget)).collect()
}

/// The parameters of a halftone region (Table 20).
pub(super) struct HalftoneParams {
    pub(super) size: (usize, usize),
    /// `None` for Group 4 coding.
    pub(super) template: Option<usize>,
    pub(super) skip: bool,
    pub(super) background: bool,
    pub(super) operator: Operator,
    pub(super) grid: (u32, u32),
    pub(super) origin: (i32, i32),
    pub(super) vector: (u16, u16),
}

pub(super) fn decode_halftone(
    data: &[u8],
    params: &HalftoneParams,
    patterns: &[Bitmap],
    budget: &mut Budget,
) -> Result<Bitmap> {
    let Some(pattern) = patterns.first() else { return Err(bad("a halftone region has no patterns")) };
    let mut out = budget.bitmap(params.size.0, params.size.1)?;
    if params.background {
        out.data.fill(1);
    }
    let (width, height) = (params.grid.0 as usize, params.grid.1 as usize);
    let cells = width.checked_mul(height).filter(|cells| *cells <= 1 << 31);
    let cells = cells.ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "a halftone region is too large"))?;
    budget.take(cells.saturating_mul(4))?;
    let place = |index: usize| {
        let (m, n) = ((index / width) as i64, (index % width) as i64);
        let (rx, ry) = (i64::from(params.vector.0), i64::from(params.vector.1));
        ((i64::from(params.origin.0) + m * ry + n * rx) >> 8, (i64::from(params.origin.1) + m * rx - n * ry) >> 8)
    };

    // 6.6.5.1
    let mut skip = None;
    if params.skip && params.template.is_some() {
        let mut mask = budget.bitmap(width, height)?;
        for (i, pixel) in mask.data.iter_mut().enumerate() {
            let (x, y) = place(i);
            let outside = x + pattern.width as i64 <= 0
                || x >= out.width as i64
                || y + pattern.height as i64 <= 0
                || y >= out.height as i64;
            *pixel = u8::from(outside);
        }
        skip = Some(mask);
    }

    // Annex C: the planes of the numbers, in Gray code.
    let mut values = vec![0u32; cells];
    let mut contexts = GenericParams::contexts();
    let (mut mq, mut at) = (MqDecoder::new(data), 0);
    for _ in 0..log2_ceil(patterns.len()) {
        let plane = match params.template {
            None => {
                let (plane, length) = decode_generic_mmr(data.get(at..).unwrap_or(&[]), (width, height), budget)?;
                at += length;
                plane
            }
            Some(template) => {
                let generic = generic_params(template, if template <= 1 { (3, -1) } else { (2, -1) });
                decode_generic(&mut mq, &mut contexts, (width, height), &generic, skip.as_ref(), budget)?
            }
        };
        for (value, bit) in values.iter_mut().zip(&plane.data) {
            *value = *value << 1 | (*value & 1 ^ u32::from(*bit));
        }
    }
    for (i, value) in values.iter().enumerate() {
        let pattern = patterns.get(*value as usize).ok_or_else(|| bad("a halftone region has an unknown pattern"))?;
        let (x, y) = place(i);
        budget.draws(pattern)?;
        out.draw(pattern, x, y, params.operator);
    }
    Ok(out)
}
