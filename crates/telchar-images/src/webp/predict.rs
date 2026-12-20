//! What blocks of lossy WebP images are expected to look like (RFC 6386 12).

use super::lossy::Plane;

// The order of the modes is that of the table of their probabilities. Large
// blocks have the first four.
pub(super) const DC: u8 = 0;
pub(super) const TM: u8 = 1;
pub(super) const VE: u8 = 2;
pub(super) const HE: u8 = 3;
pub(super) const RD: u8 = 4;
pub(super) const VR: u8 = 5;
pub(super) const LD: u8 = 6;
pub(super) const VL: u8 = 7;
pub(super) const HD: u8 = 8;
pub(super) const HU: u8 = 9;

/// Pixels above and left of the picture.
const ABOVE: u8 = 127;
const LEFT: u8 = 129;

impl Plane {
    /// The pixel above and left of a place.
    fn corner(&self, left: usize, top: usize) -> u8 {
        match (left, top) {
            (_, 0) => ABOVE,
            (0, _) => LEFT,
            _ => self.data[(top - 1) * self.stride + left - 1],
        }
    }

    fn above(&self, left: usize, top: usize, out: &mut [u8]) {
        if top > 0 {
            let at = (top - 1) * self.stride + left;
            out.copy_from_slice(&self.data[at..at + out.len()]);
        }
    }

    fn left(&self, left: usize, top: usize, out: &mut [u8]) {
        if left > 0 {
            let first = top * self.stride + left - 1;
            out.iter_mut().zip(self.data[first..].iter().step_by(self.stride)).for_each(|(out, pixel)| *out = *pixel);
        }
    }

    fn fill(&mut self, left: usize, top: usize, size: usize, pixel: impl Fn(usize, usize) -> u8) {
        let first = top * self.stride + left;
        for (y, line) in self.data[first..].chunks_mut(self.stride).take(size).enumerate() {
            line[..size].iter_mut().enumerate().for_each(|(x, out)| *out = pixel(x, y));
        }
    }
}

/// A macroblock, or the part of it in a plane for colours.
pub(super) fn large_block(plane: &mut Plane, x: usize, y: usize, size: usize, mode: u8) {
    let (left, top) = (x * size, y * size);
    let (mut above, mut beside) = ([ABOVE; 16], [LEFT; 16]);
    let (above, beside) = (&mut above[..size], &mut beside[..size]);
    plane.above(left, top, above);
    plane.left(left, top, beside);
    match mode {
        VE => plane.fill(left, top, size, |x, _| above[x]),
        HE => plane.fill(left, top, size, |_, y| beside[y]),
        TM => {
            let corner = plane.corner(left, top);
            plane.fill(left, top, size, |x, y| true_motion(above[x], beside[y], corner));
        }
        _ => {
            // Only pixels of the picture count.
            let edges = [(top > 0).then_some(&*above), (left > 0).then_some(&*beside)];
            let edges = edges.into_iter().flatten();
            let (sum, count) = edges
                .flatten()
                .fold((0, 0), |(sum, count): (usize, usize), pixel| (sum + usize::from(*pixel), count + 1));
            let value = (sum + count / 2).checked_div(count).unwrap_or(128);
            plane.fill(left, top, size, |_, _| value as u8);
        }
    }
}

fn true_motion(above: u8, left: u8, corner: u8) -> u8 {
    (i16::from(above) + i16::from(left) - i16::from(corner)).clamp(0, 255) as u8
}

/// A block with four pixels on each side. `next` has the pixels above and to
/// the right if they are not those above the next block.
pub(super) fn small_block(plane: &mut Plane, left: usize, top: usize, mode: u8, next: Option<[u8; 4]>) {
    // The pixels around it, from the lower left corner to the upper right one.
    let mut edge = [ABOVE; 13];
    let mut beside = [LEFT; 4];
    plane.left(left, top, &mut beside);
    beside.iter().rev().zip(&mut edge).for_each(|(pixel, out)| *out = *pixel);
    edge[4] = plane.corner(left, top);
    match next {
        Some(next) => {
            plane.above(left, top, &mut edge[5..9]);
            edge[9..].copy_from_slice(&next);
        }
        None => plane.above(left, top, &mut edge[5..]),
    }
    let e = |at: usize| u16::from(edge[at]);
    let two = |at: usize| ((e(at) + e(at + 1) + 1) >> 1) as u8;
    // Around a pixel.
    let three = |at: usize| ((e(at - 1) + 2 * e(at) + e(at + 1) + 2) >> 2) as u8;
    let ends = |a: usize, b: usize| ((e(a) + 3 * e(b) + 2) >> 2) as u8;
    match mode {
        DC => {
            let sum: u16 = (0..4).chain(5..9).map(e).sum();
            plane.fill(left, top, 4, |_, _| ((sum + 4) >> 3) as u8);
        }
        TM => plane.fill(left, top, 4, |x, y| true_motion(edge[5 + x], edge[3 - y], edge[4])),
        VE => plane.fill(left, top, 4, |x, _| three(5 + x)),
        HE => plane.fill(left, top, 4, |_, y| if y == 3 { ends(1, 0) } else { three(3 - y) }),
        LD => plane.fill(left, top, 4, |x, y| if x + y == 6 { ends(11, 12) } else { three(6 + x + y) }),
        RD => plane.fill(left, top, 4, |x, y| three(4 + x - y)),
        VR => plane.fill(left, top, 4, |x, y| match (x, y) {
            (0, 3) => three(2),
            (0, 2) => three(3),
            (_, 0 | 2) => two(4 + x - y / 2),
            _ => three(4 + x - y / 2),
        }),
        VL => plane.fill(left, top, 4, |x, y| match (x, y) {
            (3, 2) => three(10),
            (3, 3) => three(11),
            (_, 0 | 2) => two(5 + x + y / 2),
            _ => three(6 + x + y / 2),
        }),
        HD => plane.fill(left, top, 4, |x, y| match (x, y) {
            (2 | 3, 0) => three(3 + x),
            (0 | 2, _) => two(3 + x / 2 - y),
            _ => three(4 + x / 2 - y),
        }),
        _ => plane.fill(left, top, 4, |x, y| match x + 2 * y {
            at @ (0 | 2 | 4) => two(2 - at / 2),
            at @ (1 | 3) => three(2 - at / 2),
            5 => ends(1, 0),
            _ => edge[0],
        }),
    }
}
