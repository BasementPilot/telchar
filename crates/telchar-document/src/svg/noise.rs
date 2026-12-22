//! Noise and displacement of filters: `feTurbulence` with the reference
//! code of Filter Effects Module Level 1 (15.27, Perlin noise), and
//! `feDisplacementMap` (15.11).

use crate::geometry::Rect;
use crate::grid::{Frame, Grid, Pixel};

const SIZE: usize = 0x100;
const MASK: i64 = 0xff;
const PERLIN: i64 = 0x1000;
const RAND_M: i64 = 2_147_483_647;
const RAND_A: i64 = 16807;
const RAND_Q: i64 = 127_773;
const RAND_R: i64 = 2836;

/// What `feTurbulence` makes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Turbulence {
    pub(super) frequency: [f64; 2],
    pub(super) octaves: u32,
    pub(super) seed: f64,
    /// `fractalNoise` instead of `turbulence`.
    pub(super) is_fractal: bool,
    /// The tile whose edges fit together, if they shall.
    pub(super) stitch: Option<Rect>,
}

/// The tables of the noise for a seed.
struct Lattice {
    selector: [usize; SIZE + SIZE + 2],
    gradient: Box<[[[f64; 2]; SIZE + SIZE + 2]; 4]>,
}

fn random(seed: i64) -> i64 {
    let result = RAND_A * (seed % RAND_Q) - RAND_R * (seed / RAND_Q);
    if result <= 0 { result + RAND_M } else { result }
}

impl Lattice {
    fn new(seed: i64) -> Self {
        let mut seed = if seed <= 0 { -(seed % (RAND_M - 1)) + 1 } else { seed };
        seed = seed.min(RAND_M - 1);
        let mut selector = [0; SIZE + SIZE + 2];
        let mut gradient = Box::new([[[0.0; 2]; SIZE + SIZE + 2]; 4]);
        for table in gradient.iter_mut() {
            for (i, entry) in table.iter_mut().enumerate().take(SIZE) {
                selector[i] = i;
                for value in entry.iter_mut() {
                    seed = random(seed);
                    *value = ((seed % (2 * SIZE as i64)) - SIZE as i64) as f64 / SIZE as f64;
                }
                let length = entry[0].hypot(entry[1]);
                if length > 0.0 {
                    *entry = entry.map(|v| v / length);
                }
            }
        }
        for i in (1..SIZE).rev() {
            seed = random(seed);
            selector.swap(i, (seed % SIZE as i64) as usize);
        }
        for i in 0..SIZE + 2 {
            selector[SIZE + i] = selector[i];
            for table in gradient.iter_mut() {
                table[SIZE + i] = table[i];
            }
        }
        Self { selector, gradient }
    }

    fn noise(&self, channel: usize, [x, y]: [f64; 2], stitch: Option<&Stitch>) -> f64 {
        // Beyond this, numbers have no fractions, and the noise is 0.
        let lattice = |v: f64| {
            let t = (v + PERLIN as f64).clamp(-1e15, 1e15);
            let whole = t as i64;
            (whole, whole + 1, t - whole as f64)
        };
        let (mut bx0, mut bx1, rx0) = lattice(x);
        let (mut by0, mut by1, ry0) = lattice(y);
        let (rx1, ry1) = (rx0 - 1.0, ry0 - 1.0);
        // The code of the standard masks the points first, and so never
        // stitches; browsers wrap them first, as here.
        if let Some(stitch) = stitch {
            let wrap = |b: &mut i64, at: i64, size: i64| {
                if *b >= at {
                    *b -= size;
                }
            };
            wrap(&mut bx0, stitch.wrap_x, stitch.width);
            wrap(&mut bx1, stitch.wrap_x, stitch.width);
            wrap(&mut by0, stitch.wrap_y, stitch.height);
            wrap(&mut by1, stitch.wrap_y, stitch.height);
        }
        let [bx0, bx1, by0, by1] = [bx0, bx1, by0, by1].map(|b| (b & MASK) as usize);
        let (i, j) = (self.selector[bx0], self.selector[bx1]);
        let pick = |at: usize| self.gradient[channel][self.selector[at]];
        let (q00, q10, q01, q11) = (pick(i + by0), pick(j + by0), pick(i + by1), pick(j + by1));
        let curve = |t: f64| t * t * (3.0 - 2.0 * t);
        let lerp = |t: f64, a: f64, b: f64| a + t * (b - a);
        let (sx, sy) = (curve(rx0), curve(ry0));
        let a = lerp(sx, rx0 * q00[0] + ry0 * q00[1], rx1 * q10[0] + ry0 * q10[1]);
        let b = lerp(sx, rx0 * q01[0] + ry1 * q01[1], rx1 * q11[0] + ry1 * q11[1]);
        lerp(sy, a, b)
    }
}

#[derive(Debug, Clone, Copy)]
struct Stitch {
    width: i64,
    height: i64,
    wrap_x: i64,
    wrap_y: i64,
}

impl Turbulence {
    /// The noise in a frame, as colours with opacity.
    pub(super) fn grid(&self, frame: &Frame) -> Grid {
        // Truncated towards zero, as the code of the standard does.
        let lattice = Lattice::new(self.seed.clamp(-1e15, 1e15) as i64);
        let mut frequency = self.frequency;
        let mut stitch = None;
        if let Some(tile) = self.stitch {
            // Frequencies that fit the tile.
            for (value, size) in frequency.iter_mut().zip([tile.width(), tile.height()]) {
                if *value != 0.0 && size > 0.0 {
                    let (low, high) = ((size * *value).floor() / size, (size * *value).ceil() / size);
                    *value = if low > 0.0 && *value / low < high / *value { low } else { high };
                }
            }
            let width = (tile.width() * frequency[0] + 0.5) as i64;
            let height = (tile.height() * frequency[1] + 0.5) as i64;
            stitch = Some(Stitch {
                width,
                height,
                wrap_x: (tile.llx * frequency[0] + PERLIN as f64 + width as f64) as i64,
                wrap_y: (tile.lly * frequency[1] + PERLIN as f64 + height as f64) as i64,
            });
        }
        let mut pixels = Vec::with_capacity(frame.width * frame.height);
        for row in 0..frame.height {
            for column in 0..frame.width {
                let x = frame.left + (column as f64 + 0.5) / frame.scale;
                let y = frame.top + (row as f64 + 0.5) / frame.scale;
                let mut values = [0.0; 4];
                for (channel, value) in values.iter_mut().enumerate() {
                    let mut stitch = stitch;
                    let mut point = [x * frequency[0], y * frequency[1]];
                    let (mut sum, mut ratio) = (0.0, 1.0);
                    for _ in 0..self.octaves {
                        let noise = lattice.noise(channel, point, stitch.as_ref());
                        sum += if self.is_fractal { noise } else { noise.abs() } / ratio;
                        point = point.map(|v| v * 2.0);
                        ratio *= 2.0;
                        if let Some(stitch) = &mut stitch {
                            let twice = |v: i64| v.saturating_mul(2);
                            stitch.width = twice(stitch.width);
                            stitch.wrap_x = twice(stitch.wrap_x).saturating_sub(PERLIN);
                            stitch.height = twice(stitch.height);
                            stitch.wrap_y = twice(stitch.wrap_y).saturating_sub(PERLIN);
                        }
                    }
                    let color = if self.is_fractal { (sum * 255.0 + 255.0) / 2.0 } else { sum * 255.0 };
                    *value = (color.clamp(0.0, 255.0) / 255.0) as f32;
                }
                // The colours are not multiplied by the opacity.
                let alpha = values[3];
                pixels.push([values[0] * alpha, values[1] * alpha, values[2] * alpha, alpha]);
            }
        }
        Grid { width: frame.width, height: frame.height, pixels, softness: 0.0 }
    }
}

/// Moves the pixels of `input` by the colours of `map`: by `scale` times
/// the value of the channels `channels` less one half. The values of `map`
/// are those without opacity.
pub(super) fn displaced(input: &Grid, map: &Grid, scale: [f64; 2], channels: [usize; 2]) -> Grid {
    let mut out = Grid { width: input.width, height: input.height, pixels: Vec::new(), softness: 0.0 };
    out.pixels.reserve(input.width * input.height);
    for (i, pixel) in map.pixels.iter().enumerate() {
        let plain = |channel: usize| -> f64 {
            let alpha = pixel[3];
            if channel == 3 {
                f64::from(alpha)
            } else if alpha > 0.0 {
                f64::from(pixel[channel] / alpha)
            } else {
                0.0
            }
        };
        let (column, row) = ((i % input.width) as f64, (i / input.width) as f64);
        let x = column + scale[0] * (plain(channels[0]) - 0.5);
        let y = row + scale[1] * (plain(channels[1]) - 0.5);
        let inside = x >= 0.0 && y >= 0.0 && x < input.width as f64 && y < input.height as f64;
        let taken: Pixel =
            if inside { input.pixels[y.floor() as usize * input.width + x.floor() as usize] } else { [0.0; 4] };
        out.pixels.push(taken);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_the_standard() {
        // The generator of Park and Miller: the 10000th number from 1.
        let mut seed = 1;
        for _ in 0..10_000 {
            seed = random(seed);
        }
        assert_eq!(seed, 1_043_618_065);
        let lattice = Lattice::new(0);
        // A permutation, repeated after its end.
        let mut sorted = lattice.selector[..SIZE].to_vec();
        sorted.sort_unstable();
        assert!(sorted.iter().enumerate().all(|(i, v)| i == *v));
        assert_eq!(lattice.selector[SIZE..SIZE + 2], lattice.selector[..2]);
        // Gradients have the length 1, and the noise is 0 at the lattice.
        let g = lattice.gradient[2][17];
        assert!((g[0].hypot(g[1]) - 1.0).abs() < 1e-12);
        assert_eq!(lattice.noise(0, [3.0, 5.0], None), 0.0);
        assert!(lattice.noise(0, [3.3, 5.6], None).abs() <= 1.0);
        assert!(lattice.noise(0, [1e30, -1e30], None).abs() <= 1.0);
    }

    #[test]
    fn noise_in_a_frame() {
        let frame = Frame { left: 0.0, top: 0.0, scale: 1.0, width: 16, height: 8 };
        let turbulence = Turbulence { frequency: [0.05; 2], octaves: 2, seed: 3.0, is_fractal: false, stitch: None };
        let grid = turbulence.grid(&frame);
        assert_eq!(grid.pixels.len(), 128);
        assert!(grid.pixels.iter().all(|p| p[..3].iter().all(|v| *v <= p[3] + 1e-6)));
        // Other seeds give other noise; the fraction of a seed is cut off.
        let other = Turbulence { seed: 4.0, ..turbulence }.grid(&frame);
        assert_ne!(grid, other);
        assert_eq!(Turbulence { seed: 3.9, ..turbulence }.grid(&frame), grid);
        // Fractal noise is around one half.
        let fractal = Turbulence { is_fractal: true, ..turbulence }.grid(&frame);
        let mean = fractal.pixels.iter().map(|p| f64::from(p[3])).sum::<f64>() / 128.0;
        assert!((mean - 0.5).abs() < 0.15, "{mean}");
        // Without octaves, there is nothing.
        let none = Turbulence { octaves: 0, ..turbulence }.grid(&frame);
        assert!(none.pixels.iter().all(|p| *p == [0.0; 4]));
    }

    #[test]
    fn stitched_tiles_fit() {
        // Pixels whose middles are at 0, 1, ... 40.
        let frame = Frame { left: -0.5, top: -0.5, scale: 1.0, width: 41, height: 41 };
        let tile = Rect { llx: 0.0, lly: 0.0, urx: 32.0, ury: 32.0 };
        let turbulence =
            Turbulence { frequency: [0.1; 2], octaves: 3, seed: 1.0, is_fractal: true, stitch: Some(tile) };
        let grid = turbulence.grid(&frame);
        let at = |x: usize, y: usize| grid.pixels[y * 41 + x];
        // The noise at the end of the tile is that at its beginning.
        for i in 0..32 {
            assert_eq!(at(32, i), at(0, i), "{i}");
            assert_eq!(at(i, 32), at(i, 0), "{i}");
        }
        let free = Turbulence { stitch: None, ..turbulence }.grid(&frame);
        assert_ne!(free.pixels[32], free.pixels[0]);
    }

    #[test]
    fn displacement() {
        let input = Grid {
            width: 3,
            height: 1,
            pixels: vec![[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]],
            softness: 0.0,
        };
        // Red of 1 moves by half the scale: each pixel takes the next one.
        let map = Grid { pixels: vec![[1.0, 0.5, 0.0, 1.0]; 3], ..input.clone() };
        let out = displaced(&input, &map, [2.0, 2.0], [0, 1]);
        assert_eq!(out.pixels, vec![input.pixels[1], input.pixels[2], [0.0; 4]]);
        // A colour of one half does nothing.
        let still = Grid { pixels: vec![[0.25, 0.25, 0.0, 0.5]; 3], ..input.clone() };
        assert_eq!(displaced(&input, &still, [9.0, 9.0], [0, 1]).pixels, input.pixels);
    }
}
