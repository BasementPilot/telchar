//! Colours as sRGB (ISO 32000-2 8.6). Device colours are converted as 10.4.2
//! states; ICC profiles count as the device space with the same components.

use telchar_document::{ColorSpace, DecodedImage, IccColorSpace};
use telchar_images::read_sample;

pub(crate) type Rgb = [u8; 3];

/// The white point of sRGB.
const D65: [f64; 3] = [0.9505, 1.0, 1.089];
const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

/// Whether colours of a space look as the standard wants them to.
pub(crate) fn is_exact(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::DeviceGray | ColorSpace::DeviceRgb | ColorSpace::DeviceCmyk => true,
        ColorSpace::Indexed { base, .. } => is_exact(base),
        ColorSpace::Separation { alternate, .. } => is_exact(alternate),
        ColorSpace::DeviceN(n) => is_exact(&n.alternate),
        _ => false,
    }
}

/// The colour that is current after the space has been selected (Table 73).
pub(crate) fn initial(space: &ColorSpace) -> Vec<f64> {
    match space {
        ColorSpace::DeviceCmyk => vec![0.0, 0.0, 0.0, 1.0],
        ColorSpace::Separation { .. } | ColorSpace::DeviceN(_) => vec![1.0; space.components()],
        _ => space.ranges().iter().map(|[low, high]| 0f64.max(*low).min(*high)).collect(),
    }
}

/// A colour with the components of its space.
pub(crate) fn rgb(space: &ColorSpace, values: &[f64]) -> Rgb {
    parts(space, values).map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

fn parts(space: &ColorSpace, values: &[f64]) -> [f64; 3] {
    let v = |i: usize| values.get(i).copied().unwrap_or(0.0);
    let unit = |i: usize| v(i).clamp(0.0, 1.0);
    match space {
        ColorSpace::DeviceGray => [unit(0); 3],
        ColorSpace::DeviceRgb => [unit(0), unit(1), unit(2)],
        // 10.4.2.5
        ColorSpace::DeviceCmyk => [0, 1, 2].map(|i| 1.0 - (unit(i) + unit(3)).min(1.0)),
        ColorSpace::CalGray { gamma, .. } => [encoded(unit(0).powf(*gamma)); 3],
        ColorSpace::CalRgb { white_point, gamma, matrix: m, .. } => {
            let [a, b, c] = [0, 1, 2].map(|i| unit(i).powf(gamma[i]));
            of_xyz([0, 1, 2].map(|i| m[i] * a + m[i + 3] * b + m[i + 6] * c), white_point)
        }
        ColorSpace::Lab { white_point, .. } => of_lab([v(0), v(1), v(2)], white_point),
        ColorSpace::IccBased(profile) => match profile.color_space() {
            IccColorSpace::Gray => parts(&ColorSpace::DeviceGray, values),
            IccColorSpace::Rgb => parts(&ColorSpace::DeviceRgb, values),
            IccColorSpace::Cmyk => parts(&ColorSpace::DeviceCmyk, values),
            IccColorSpace::Lab => of_lab([v(0), v(1), v(2)], &D50),
        },
        ColorSpace::Indexed { base, lookup } => {
            let ranges = base.ranges();
            let count = ranges.len().max(1);
            let last = (lookup.len() / count).saturating_sub(1);
            let index = (v(0).max(0.0) as usize).min(last);
            let entry = ranges.iter().enumerate().map(|(i, [low, high])| {
                let byte = lookup.get(index * count + i).copied().unwrap_or(0);
                low + f64::from(byte) / 255.0 * (high - low)
            });
            parts(base, &entry.collect::<Vec<_>>())
        }
        ColorSpace::Separation { alternate, tint, .. } => match tint.eval(&[unit(0)]) {
            Ok(values) => parts(alternate, &values),
            Err(_) => [1.0 - unit(0); 3],
        },
        ColorSpace::DeviceN(n) => {
            let values: Vec<f64> = (0..n.names.len()).map(unit).collect();
            n.tint.eval(&values).map_or([0.5; 3], |values| parts(&n.alternate, &values))
        }
        // Nobody asks for the colour of a pattern.
        ColorSpace::Pattern(_) => [0.5; 3],
    }
}

fn encoded(light: f64) -> f64 {
    if light <= 0.003_130_8 { 12.92 * light.max(0.0) } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
}

fn of_xyz(xyz: [f64; 3], white: &[f64; 3]) -> [f64; 3] {
    let [x, y, z] = [0, 1, 2].map(|i| xyz[i] / white[i].max(1e-6) * D65[i]);
    [
        encoded(3.2406 * x - 1.5372 * y - 0.4986 * z),
        encoded(-0.9689 * x + 1.8758 * y + 0.0415 * z),
        encoded(0.0557 * x - 0.2040 * y + 1.0570 * z),
    ]
}

/// 8.6.5.4
fn of_lab([l, a, b]: [f64; 3], white: &[f64; 3]) -> [f64; 3] {
    let m = (l + 16.0) / 116.0;
    let g = |x: f64| if x >= 6.0 / 29.0 { x * x * x } else { 108.0 / 841.0 * (x - 4.0 / 29.0) };
    of_xyz([white[0] * g(m + a / 500.0), white[1] * g(m), white[2] * g(m - b / 200.0)], white)
}

/// The samples of an image as colours.
pub(crate) struct Samples<'i> {
    image: &'i DecodedImage,
    space: ColorSpace,
    ranges: Vec<[f64; 2]>,
    /// The colours of all values, if there is one component.
    table: Vec<Rgb>,
    /// The last colour. Neighbours are often the same.
    last: Option<(Vec<u16>, Rgb)>,
}

impl<'i> Samples<'i> {
    pub(crate) fn new(image: &'i DecodedImage) -> Self {
        let space = image.color_space.clone().unwrap_or(ColorSpace::DeviceGray);
        let ranges = image.decode.clone().unwrap_or_else(|| usual_decode(&space, image.bits));
        let mut out = Self { image, space, ranges, table: Vec::new(), last: None };
        if image.components == 1 {
            // 16 bits are more than a picture shows.
            let greatest = (1u16 << image.bits.min(8)) - 1;
            out.table = (0..=greatest).map(|v| out.color(&[f64::from(v) / f64::from(greatest)])).collect();
        }
        out
    }

    /// The colour for samples as parts of the greatest value.
    fn color(&self, parts: &[f64]) -> Rgb {
        let values: Vec<f64> = parts.iter().zip(&self.ranges).map(|(p, [low, high])| low + p * (high - low)).collect();
        rgb(&self.space, &values)
    }

    /// The colours of a row. Samples that the colour key hides are
    /// transparent.
    pub(crate) fn row(&mut self, y: u32, out: &mut Vec<[u8; 4]>) {
        out.clear();
        let image = self.image;
        let line = row_of(image, y);
        let (width, n) = (image.width as usize, image.components);
        let is_plain = matches!(self.space, ColorSpace::DeviceRgb) && image.decode.is_none() && image.bits == 8;
        if is_plain && image.color_key.is_none() {
            out.extend(line.as_chunks::<3>().0.iter().take(width).map(|&[r, g, b]| [r, g, b, 255]));
            return;
        }
        let greatest = f64::from((1u32 << image.bits) - 1);
        let mut values = vec![0u16; n];
        for x in 0..width {
            for (c, value) in values.iter_mut().enumerate() {
                *value = read_sample(line, x * n + c, image.bits);
            }
            let color = match &self.last {
                _ if n == 1 => self.table[usize::from(if image.bits == 16 { values[0] >> 8 } else { values[0] })],
                Some((last, color)) if *last == values => *color,
                _ => {
                    let parts: Vec<f64> = values.iter().map(|&v| f64::from(v) / greatest).collect();
                    let color = self.color(&parts);
                    self.last = Some((values.clone(), color));
                    color
                }
            };
            let is_hidden = image
                .color_key
                .as_ref()
                .is_some_and(|key| key.iter().zip(&values).all(|([low, high], value)| (low..=high).contains(&value)));
            out.push(if is_hidden { [0; 4] } else { [color[0], color[1], color[2], 255] });
        }
    }
}

/// What the samples of an image mean without `Decode` (Table 88).
fn usual_decode(space: &ColorSpace, bits: u8) -> Vec<[f64; 2]> {
    match space {
        ColorSpace::Indexed { .. } => vec![[0.0, f64::from((1u32 << bits) - 1)]],
        _ => space.ranges(),
    }
}

/// The bytes of a row.
pub(crate) fn row_of(image: &DecodedImage, y: u32) -> &[u8] {
    let length = telchar_images::row_bytes(image.width, image.components, image.bits);
    let at = y as usize * length;
    &image.data[at..at + length]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_colors_10_4_2() {
        assert_eq!(rgb(&ColorSpace::DeviceGray, &[0.5]), [128; 3]);
        assert_eq!(rgb(&ColorSpace::DeviceRgb, &[1.0, 0.2, -3.0]), [255, 51, 0]);
        assert_eq!(rgb(&ColorSpace::DeviceCmyk, &[1.0, 0.2, 0.0, 0.2]), [0, 153, 204]);
        assert_eq!(rgb(&ColorSpace::DeviceCmyk, &[0.0, 0.0, 0.0, 1.0]), [0; 3]);
    }

    #[test]
    fn other_spaces() {
        let lab = ColorSpace::lab([0.9505, 1.0, 1.089]);
        assert_eq!(rgb(&lab, &[100.0, 0.0, 0.0]), [255; 3]);
        assert_eq!(rgb(&lab, &[0.0, 0.0, 0.0]), [0; 3]);
        // The middle of sRGB has a lightness of 53.6.
        let gray = rgb(&lab, &[53.585, 0.0, 0.0]);
        assert!(gray.iter().all(|v| v.abs_diff(128) <= 1), "{gray:?}");
        let spot = ColorSpace::spot("Spot", ColorSpace::DeviceRgb, &[1.0, 0.5, 0.0]).unwrap();
        assert_eq!(rgb(&spot, &[1.0]), [255, 128, 0]);
        assert_eq!(initial(&spot), [1.0]);
        let table = ColorSpace::Indexed { base: Box::new(ColorSpace::DeviceRgb), lookup: vec![0, 0, 0, 9, 8, 7] };
        assert_eq!(rgb(&table, &[1.0]), [9, 8, 7]);
        // Too large an index is the last one (8.6.6.3).
        assert_eq!(rgb(&table, &[7.0]), [9, 8, 7]);
    }
}
