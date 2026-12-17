//! Images in the resolution of the picture (ISO 32000-2 8.9.5.1, 10.7.4).
//! Where an image has more samples than the picture has pixels, they are
//! averaged: the standard describes to pick one of them, which makes small
//! pictures illegible, and leaves the method to the program (10.7.1).

use crate::color::{Converter, Samples, row_of};
use telchar_document::DecodedImage;
use telchar_images::read_sample;

/// Samples from 0 to 255; colours are multiplied with their opacity.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Raster<const N: usize> {
    width: usize,
    height: usize,
    data: Vec<[u8; N]>,
    /// Whether to blend neighbours across and down.
    smooth: [bool; 2],
}

/// Averages samples so that at most a certain number of columns and rows
/// remains.
struct Reducer<const N: usize> {
    from: [usize; 2],
    to: [usize; 2],
    row: Vec<[f32; N]>,
    sum: Vec<[f32; N]>,
    /// How much of the current row of the result is there, in rows of the
    /// image.
    filled: f64,
    out: Vec<[u8; N]>,
}

impl<const N: usize> Reducer<N> {
    fn new(from: [u32; 2], size: [usize; 2]) -> Self {
        let from = from.map(|v| v as usize);
        let to = [size[0].clamp(1, from[0]), size[1].clamp(1, from[1])];
        let empty = vec![[0.0; N]; to[0]];
        Self { from, to, row: empty.clone(), sum: empty, filled: 0.0, out: Vec::with_capacity(to[0] * to[1]) }
    }

    fn add(&mut self, samples: &[[u8; N]]) {
        if self.from == self.to {
            self.out.extend_from_slice(samples);
            return;
        }
        self.narrow(samples);
        // Each row of the image belongs to one or two rows of the result.
        let height = self.from[1] as f64 / self.to[1] as f64;
        let now = (height - self.filled).min(1.0);
        self.accumulate(now / height);
        self.filled += now;
        if self.filled > height - 1e-6 {
            self.out.extend(self.sum.iter().map(|s| s.map(|v| (v + 0.5) as u8)));
            self.sum.fill([0.0; N]);
            self.filled = 1.0 - now;
            self.accumulate(self.filled / height);
        }
    }

    fn narrow(&mut self, samples: &[[u8; N]]) {
        if self.from[0] == self.to[0] {
            self.row.iter_mut().zip(samples).for_each(|(out, sample)| *out = sample.map(f32::from));
            return;
        }
        let part = self.to[0] as f64 / self.from[0] as f64;
        self.row.fill([0.0; N]);
        for (x, sample) in samples.iter().enumerate() {
            let (from, to) = (x as f64 * part, (x + 1) as f64 * part);
            let first = from as usize;
            let border = (first + 1) as f64;
            for (at, weight) in [(first, to.min(border) - from), (first + 1, to - border)] {
                if weight > 0.0
                    && let Some(out) = self.row.get_mut(at)
                {
                    out.iter_mut().zip(sample).for_each(|(o, &s)| *o += f32::from(s) * weight as f32);
                }
            }
        }
    }

    fn accumulate(&mut self, weight: f64) {
        if weight > 0.0 {
            for (sum, row) in self.sum.iter_mut().zip(&self.row) {
                sum.iter_mut().zip(row).for_each(|(s, r)| *s += r * weight as f32);
            }
        }
    }

    fn finish(mut self, interpolate: bool) -> Raster<N> {
        self.out.resize(self.to[0] * self.to[1], [0; N]);
        let smooth = [0, 1].map(|i| interpolate || self.to[i] < self.from[i]);
        Raster { width: self.to[0], height: self.to[1], data: self.out, smooth }
    }
}

impl<const N: usize> Raster<N> {
    pub(crate) fn bytes(&self) -> usize {
        self.data.len() * N
    }

    /// The value at a position from (0, 0), the upper left corner, to (1, 1).
    pub(crate) fn at(&self, x: f64, y: f64) -> [u8; N] {
        let axis = |v: f64, length: usize, smooth: bool| {
            let last = length - 1;
            if !smooth {
                let at = ((v * length as f64).max(0.0) as usize).min(last);
                return (at, at, 0.0);
            }
            // Small differences come from rounding.
            let at = (v * length as f64 - 0.5).clamp(0.0, last as f64);
            let at = if (at - at.round()).abs() < 1e-3 { at.round() } else { at };
            (at as usize, (at as usize + 1).min(last), at.fract() as f32)
        };
        let (left, right, dx) = axis(x, self.width, self.smooth[0]);
        let (top, bottom, dy) = axis(y, self.height, self.smooth[1]);
        let get = |x: usize, y: usize| self.data[y * self.width + x];
        let a = get(left, top);
        if dx == 0.0 && dy == 0.0 {
            return a;
        }
        let (b, c, d) = (get(right, top), get(left, bottom), get(right, bottom));
        let mix = |a: f32, b: f32, part: f32| a + (b - a) * part;
        std::array::from_fn(|i| {
            let of = |v: [u8; N]| f32::from(v[i]);
            (mix(mix(of(a), of(b), dx), mix(of(c), of(d), dx), dy) + 0.5) as u8
        })
    }
}

/// The colours of an image for at most `size` pixels.
pub(crate) fn colors(image: &DecodedImage, converter: &Converter, size: [usize; 2]) -> Raster<4> {
    let mut reducer = Reducer::new([image.width, image.height], size);
    let mut samples = Samples::new(image, converter);
    let matte = image.mask.as_ref().and_then(|m| Some((&m.image, m.matte.as_ref()?)));
    // It only makes sense if every sample has its own opacity (11.6.5.2).
    let matte = matte.filter(|(mask, _)| (mask.width, mask.height) == (image.width, image.height));
    let matte = matte.map(|(mask, matte)| (mask, converter.rgb(matte).map(f32::from)));
    let mut row = Vec::with_capacity(image.width as usize);
    let mut opacity = Vec::new();
    for y in 0..image.height {
        samples.row(y, &mut row);
        if let Some((mask, matte)) = &matte {
            opacities(mask, y, Kind::Soft, &mut opacity);
            for (color, &[alpha]) in row.iter_mut().zip(&opacity) {
                let part = f32::from(alpha) / 255.0;
                for (c, m) in color.iter_mut().zip(matte) {
                    *c = if alpha == 0 { 0 } else { (m + (f32::from(*c) - m) / part + 0.5) as u8 };
                }
            }
        }
        reducer.add(&row);
    }
    reducer.finish(image.interpolate)
}

/// What the samples of a mask are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Opacities.
    Soft,
    /// 0 is painted, and 1 is not (8.9.6.2).
    Stencil,
}

fn opacities(image: &DecodedImage, y: u32, kind: Kind, out: &mut Vec<[u8; 1]>) {
    out.clear();
    let line = row_of(image, y);
    let [low, high] = image.decode.as_ref().and_then(|d| d.first()).copied().unwrap_or([0.0, 1.0]);
    let greatest = f64::from((1u32 << image.bits) - 1);
    let opacity = |value: f64| {
        let part = low + value / greatest * (high - low);
        let part = if kind == Kind::Stencil { 1.0 - part } else { part };
        (part.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    };
    if image.bits == 16 {
        out.extend((0..image.width as usize).map(|x| [opacity(f64::from(read_sample(line, x, 16)))]));
    } else {
        let table: Vec<u8> = (0..1u16 << image.bits).map(|v| opacity(f64::from(v))).collect();
        out.extend((0..image.width as usize).map(|x| [table[usize::from(read_sample(line, x, image.bits))]]));
    }
}

/// The opacities of a mask for at most `size` pixels.
pub(crate) fn mask(image: &DecodedImage, kind: Kind, size: [usize; 2]) -> Raster<1> {
    let mut reducer = Reducer::new([image.width, image.height], size);
    let mut row = Vec::with_capacity(image.width as usize);
    for y in 0..image.height {
        opacities(image, y, kind, &mut row);
        reducer.add(&row);
    }
    reducer.finish(image.interpolate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::tests::converter;
    use telchar_document::{ColorSpace, DecodedMask};

    fn image(width: u32, height: u32, components: usize, bits: u8, data: Vec<u8>) -> DecodedImage {
        let space = if components == 3 { ColorSpace::DeviceRgb } else { ColorSpace::DeviceGray };
        DecodedImage {
            width,
            height,
            components,
            bits,
            data,
            color_space: Some(space),
            decode: None,
            interpolate: false,
            color_key: None,
            mask: None,
        }
    }

    fn converted(image: &DecodedImage, size: [usize; 2]) -> Raster<4> {
        colors(image, &converter(image.color_space.as_ref().unwrap()), size)
    }

    #[test]
    fn averages() {
        // 3 samples for 2 pixels: the middle one belongs to both.
        let across = converted(&image(3, 1, 1, 8, vec![0, 90, 240]), [2, 1]);
        assert_eq!(across.data.iter().map(|c| c[0]).collect::<Vec<_>>(), [30, 190]);
        let down = converted(&image(1, 3, 1, 8, vec![0, 90, 240]), [5, 2]);
        assert_eq!((down.width, down.height), (1, 2));
        assert_eq!(down.data.iter().map(|c| c[0]).collect::<Vec<_>>(), [30, 190]);
        // A constant stays the same in every size.
        let flat = image(17, 13, 3, 8, vec![77; 17 * 13 * 3]);
        for size in 1..20 {
            assert!(converted(&flat, [size, size + 3]).data.iter().all(|c| *c == [77, 77, 77, 255]), "{size}");
        }
    }

    #[test]
    fn positions() {
        let gray = image(2, 1, 1, 8, vec![0, 200]);
        let sharp = converted(&gray, [100, 100]);
        assert_eq!((sharp.at(0.49, 0.5)[0], sharp.at(0.51, 0.5)[0]), (0, 200));
        assert_eq!((sharp.at(-1.0, 0.0)[0], sharp.at(2.0, 1.0)[0]), (0, 200));
        let smooth = converted(&DecodedImage { interpolate: true, ..gray }, [100, 100]);
        assert_eq!([0.0, 0.25, 0.5, 0.75, 1.0].map(|x| smooth.at(x, 0.5)[0]), [0, 0, 100, 200, 200]);
    }

    #[test]
    fn masks() {
        let bits = image(4, 1, 1, 1, vec![0b0101_0000]);
        let values = |m: Raster<1>| m.data.concat();
        assert_eq!(values(mask(&bits, Kind::Stencil, [4, 1])), [255, 0, 255, 0]);
        assert_eq!(values(mask(&bits, Kind::Soft, [4, 1])), [0, 255, 0, 255]);
        let reversed = DecodedImage { decode: Some(vec![[1.0, 0.0]]), ..bits };
        assert_eq!(values(mask(&reversed, Kind::Stencil, [4, 1])), [0, 255, 0, 255]);
        assert_eq!(values(mask(&reversed, Kind::Soft, [2, 1])), [128, 128]);
        assert_eq!(values(mask(&image(1, 1, 1, 16, vec![0x80, 0]), Kind::Soft, [1, 1])), [128]);
    }

    #[test]
    fn color_key_and_matte() {
        let key = DecodedImage { color_key: Some(vec![[1, 2]]), ..image(4, 1, 1, 2, vec![0b0001_1011]) };
        assert_eq!(converted(&key, [4, 1]).data, [[0, 0, 0, 255], [0; 4], [0; 4], [255; 4]]);
        // 100 at half opacity over black was stored as 50.
        let mask = DecodedMask { image: image(2, 1, 1, 8, vec![128, 0]), is_soft: true, matte: Some(vec![0.0]) };
        let mixed = DecodedImage { mask: Some(Box::new(mask)), ..image(2, 1, 1, 8, vec![50, 0]) };
        assert_eq!(converted(&mixed, [2, 1]).data, [[100, 100, 100, 255], [0, 0, 0, 255]]);
    }
}
