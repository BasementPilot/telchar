//! Generic regions (ITU-T T.88, 6.2) and their refinement (6.3).

use super::bad;
use super::bitmap::{Bitmap, Budget};
use crate::ccitt::decode_mmr;
use crate::mq::{Context, MqDecoder};
use telchar_syntax::Result;

/// After how many pixels of a row decoding stops if the data have ended.
const LONG_ROW: usize = 1 << 16;

/// The place of an adaptive pixel of a template, relative to the current
/// pixel.
pub(super) type Place = (i8, i8);

/// A template (Figures 3 to 6): for every row its distance and its first and
/// last column, and the usual places of the adaptive pixels. Contexts have the
/// pixels in reading order.
struct Template {
    rows: &'static [(usize, i64, i64)],
    adaptive: &'static [Place],
    /// The context for typical rows (Figures 8 to 11).
    typical: usize,
}

const TEMPLATES: [Template; 4] = [
    Template {
        rows: &[(2, -2, 2), (1, -3, 3), (0, -4, -1)],
        adaptive: &[(3, -1), (-3, -1), (2, -2), (-2, -2)],
        typical: 0b1001_1011_0010_0101,
    },
    Template { rows: &[(2, -1, 2), (1, -2, 3), (0, -3, -1)], adaptive: &[(3, -1)], typical: 0b0_0111_1001_0101 },
    Template { rows: &[(2, -1, 1), (1, -2, 2), (0, -2, -1)], adaptive: &[(2, -1)], typical: 0b00_1110_0101 },
    Template { rows: &[(1, -3, 2), (0, -4, -1)], adaptive: &[(2, -1)], typical: 0b01_1001_0101 },
];

/// The usual places of the extended template (Table 5).
const EXTENDED: [Place; 12] =
    [(-2, 0), (0, -2), (-2, -1), (-1, -2), (1, -2), (2, -1), (-3, 0), (-4, 0), (2, -2), (3, -1), (-2, -2), (-3, -1)];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GenericParams {
    pub(super) template: usize,
    pub(super) extended: bool,
    pub(super) typical: bool,
    pub(super) adaptive: Vec<Place>,
}

impl GenericParams {
    /// How many adaptive pixels there are.
    pub(super) fn adaptive_pixels(template: usize, extended: bool) -> usize {
        if extended && template == 0 { EXTENDED.len() } else { TEMPLATES[template & 3].adaptive.len() }
    }

    /// The contexts, in their first state.
    pub(super) fn contexts() -> Vec<Context> {
        vec![0; 1 << 16]
    }
}

/// The places shall precede the current pixel (Figure 7).
pub(super) fn check_places(places: &[Place]) -> Result<()> {
    match places.iter().all(|(x, y)| *y < 0 || (*y == 0 && *x < 0)) {
        true => Ok(()),
        false => Err(bad("an adaptive template pixel is not before the current one (T.88, Figure 7)")),
    }
}

/// Decodes a region with arithmetic coding. Pixels that are 1 in `skip` are
/// not coded.
pub(super) fn decode_generic(
    mq: &mut MqDecoder<'_>,
    contexts: &mut [Context],
    (width, height): (usize, usize),
    params: &GenericParams,
    skip: Option<&Bitmap>,
    budget: &mut Budget,
) -> Result<Bitmap> {
    check_places(&params.adaptive)?;
    let mut out = budget.bitmap(width, height)?;
    // There can be billions of empty rows.
    if out.data.is_empty() {
        return Ok(out);
    }
    let template = &TEMPLATES[params.template & 3];
    let usual: &[Place] = if params.extended { &EXTENDED } else { template.adaptive };
    // The bit of every adaptive pixel that is elsewhere.
    let bit_of = |place: Place| {
        let mut bit = 0;
        for (dy, first, last) in template.rows.iter().rev() {
            if -i64::from(place.1) == *dy as i64 {
                return bit + (last - i64::from(place.0)) as usize;
            }
            bit += (last - first + 1) as usize;
        }
        bit
    };
    let moved: Vec<(usize, Place)> =
        usual.iter().zip(&params.adaptive).filter(|(a, b)| a != b).map(|(a, b)| (bit_of(*a), *b)).collect();
    let cleared = moved.iter().fold(usize::MAX, |mask, (bit, _)| mask & !(1 << bit));

    let mut same = false;
    for y in 0..height {
        if mq.is_over() {
            return Err(bad("the arithmetic coded data end too early"));
        }
        if params.typical {
            same ^= mq.decode(&mut contexts[template.typical]) == 1;
            if same {
                if y > 0 {
                    out.data.copy_within((y - 1) * width..y * width, y * width);
                }
                continue;
            }
        }
        let (above, current) = out.data.split_at_mut(y * width);
        let current = &mut current[..width];
        let row = |dy: usize| if dy <= y { &above[(y - dy) * width..(y - dy + 1) * width] } else { &[][..] };
        let rows = [row(1), row(2)];
        // Every row of the template is a window that moves to the right.
        let mut windows = [0usize; 3];
        for (window, (dy, _, last)) in windows.iter_mut().zip(template.rows) {
            for x in 0..*last {
                *window = *window << 1 | usize::from(rows[dy - 1].get(x as usize).copied().unwrap_or(0));
            }
        }
        for x in 0..width {
            // Rows can be very long.
            if x % LONG_ROW == LONG_ROW - 1 && mq.is_over() {
                return Err(bad("the arithmetic coded data end too early"));
            }
            let mut context = 0;
            for (window, (dy, first, last)) in windows.iter_mut().zip(template.rows) {
                let next = match dy {
                    0 if x == 0 => 0,
                    0 => current[x - 1],
                    _ => rows[dy - 1].get(x + *last as usize).copied().unwrap_or(0),
                };
                let length = last - first + 1;
                *window = (*window << 1 | usize::from(next)) & ((1 << length) - 1);
                context = context << length | *window;
            }
            if skip.is_some_and(|skip| skip.data[y * width + x] == 1) {
                continue;
            }
            if !moved.is_empty() {
                context &= cleared;
                for (bit, (dx, dy)) in &moved {
                    let column = x.checked_add_signed(isize::from(*dx)).filter(|column| *column < width);
                    let distance = usize::from(dy.unsigned_abs());
                    let pixel = match column {
                        Some(column) if distance == 0 => current[column],
                        Some(column) if distance <= y => above[(y - distance) * width + column],
                        _ => 0,
                    };
                    context |= usize::from(pixel) << bit;
                }
            }
            current[x] = mq.decode(&mut contexts[context]) as u8;
        }
    }
    Ok(out)
}

/// Decodes a region with Group 4 coding, and says how many bytes it has.
pub(super) fn decode_generic_mmr(
    data: &[u8],
    (width, height): (usize, usize),
    budget: &mut Budget,
) -> Result<(Bitmap, usize)> {
    let mut out = budget.bitmap(width, height)?;
    if width == 0 {
        return Ok((out, 0));
    }
    let (lines, length) = decode_mmr(data, width, height)?;
    for (row, line) in out.data.chunks_exact_mut(width).zip(&lines) {
        for run in line.chunks(2) {
            row[run[0].min(width)..run.get(1).copied().unwrap_or(width)].fill(1);
        }
    }
    Ok((out, length))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RefinementParams {
    /// The template with 10 pixels instead of 13.
    pub(super) small: bool,
    pub(super) typical: bool,
    /// Two places, for the large template.
    pub(super) adaptive: [Place; 2],
}

impl RefinementParams {
    pub(super) fn contexts() -> Vec<Context> {
        vec![0; 1 << 13]
    }
}

/// Decodes a region as a change of `reference`, whose first pixel is at
/// (dx, dy) of the new one.
pub(super) fn decode_refinement(
    mq: &mut MqDecoder<'_>,
    contexts: &mut [Context],
    (width, height): (usize, usize),
    reference: &Bitmap,
    (dx, dy): (i64, i64),
    params: &RefinementParams,
    budget: &mut Budget,
) -> Result<Bitmap> {
    // Figures 12 and 13: pixels of the new bitmap, then of the reference.
    const LARGE: [(i64, i64); 8] = [(0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];
    const SMALL: [(i64, i64); 6] = [(0, -1), (-1, 0), (0, 0), (1, 0), (0, 1), (1, 1)];
    let first = if params.small { (-1, -1) } else { params.adaptive[0] };
    check_places(&[first])?;
    let first = (i64::from(first.0), i64::from(first.1));
    let mut old: Vec<(i64, i64)> = Vec::new();
    if params.small {
        old.extend(SMALL);
    } else {
        old.push((i64::from(params.adaptive[1].0), i64::from(params.adaptive[1].1)));
        old.extend(LARGE);
    }
    // Figures 14 and 15.
    let typical = if params.small { 0b00_0000_1000 } else { 0b0000_0001_0000 };

    let mut out = budget.bitmap(width, height)?;
    if out.data.is_empty() {
        return Ok(out);
    }
    let mut predicted = false;
    for y in 0..height as i64 {
        if mq.is_over() {
            return Err(bad("the arithmetic coded data end too early"));
        }
        if params.typical {
            predicted ^= mq.decode(&mut contexts[typical]) == 1;
        }
        for x in 0..width as i64 {
            if x % LONG_ROW as i64 == LONG_ROW as i64 - 1 && mq.is_over() {
                return Err(bad("the arithmetic coded data end too early"));
            }
            let (rx, ry) = (x.saturating_sub(dx), y.saturating_sub(dy));
            let at = |(dx, dy): &(i64, i64)| reference.get(rx.saturating_add(*dx), ry.saturating_add(*dy));
            let mut value = None;
            if predicted {
                // Figure 16.
                let sum: u8 = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))).map(|p| at(&p)).sum();
                value = sum.is_multiple_of(9).then_some(sum / 9);
            }
            let value = value.unwrap_or_else(|| {
                let new = [first, (0, -1), (1, -1), (-1, 0)];
                let context = new.iter().fold(0, |c, (dx, dy)| c << 1 | usize::from(out.get(x + dx, y + dy)));
                let context = old.iter().fold(context, |c, p| c << 1 | usize::from(at(p)));
                mq.decode(&mut contexts[context]) as u8
            });
            out.data[y as usize * width + x as usize] = value;
        }
    }
    Ok(out)
}
