//! Colours as sRGB (ISO 32000-2 8.6, 10.3). A colour space becomes a
//! [`Converter`] once, with everything else that colours depend on: the
//! rendering intent, black point compensation, the default colour spaces and
//! the output intent. Where none of them says what a device colour means, it
//! is converted as 10.4.2 states.

use crate::icc::{D50, Fast, Matrix3, Transform, Xyz, apply, srgb_of, xyz_of_lab};
use telchar_document::{ColorSpace, DecodedImage, Function, IccColorSpace, IccProfile, RenderingIntent};
use telchar_images::read_sample;
use std::collections::HashMap;
use std::rc::Rc;

pub(crate) type Rgb = [u8; 3];

/// A colour space with a number that no other one has.
#[derive(Debug)]
pub(crate) struct Space {
    pub(crate) space: ColorSpace,
    pub(crate) number: u64,
}

/// What device colours mean. The order is gray, RGB, CMYK.
#[derive(Debug, Default)]
pub(crate) struct Devices {
    /// The default colour spaces of the resources (8.6.5.6).
    pub(crate) defaults: [Option<Rc<Space>>; 3],
    /// The profiles of the output intents (14.11.5), or of the caller.
    pub(crate) output: [Option<Rc<Space>>; 3],
}

/// What a conversion depends on besides the colour space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Look {
    pub(crate) intent: RenderingIntent,
    /// Black point compensation (8.6.5.9).
    pub(crate) compensates: bool,
}

/// The number of a space, and what else its colours depend on.
pub(crate) type ConverterKey = (u64, Look, [u64; 6]);

/// A profile and what was made of it.
struct Known {
    profile: IccProfile,
    made: Vec<(Look, Option<Rc<Transform>>)>,
}

/// All conversions of a picture, and those of the last one.
#[derive(Default)]
pub(crate) struct Converters {
    known: Vec<Known>,
    made: HashMap<ConverterKey, Rc<Converter>>,
    last: HashMap<ConverterKey, Rc<Converter>>,
    /// Whether the one that is made at the moment is exact.
    is_exact: bool,
}

impl Converters {
    /// Begins another picture, and forgets what the last one did not use.
    pub(crate) fn begin(&mut self) {
        self.last = std::mem::take(&mut self.made);
        let is_used = |transform: &Option<Rc<Transform>>| transform.as_ref().is_some_and(|t| Rc::strong_count(t) > 1);
        self.known.retain(|known| known.made.iter().any(|(_, transform)| is_used(transform)));
    }

    /// `number` stands for the space.
    pub(crate) fn get(&mut self, space: &ColorSpace, number: u64, devices: &Devices, look: Look) -> Rc<Converter> {
        let of = |spaces: &[Option<Rc<Space>>; 3]| [0, 1, 2].map(|i| spaces[i].as_ref().map_or(0, |s| s.number));
        let ([a, b, c], [d, e, f]) = (of(&devices.defaults), of(&devices.output));
        let key = (number, look, [a, b, c, d, e, f]);
        if let Some(found) = self.made.get(&key) {
            return Rc::clone(found);
        }
        let converter = self.last.remove(&key).unwrap_or_else(|| {
            self.is_exact = true;
            let node = self.node(space, devices, true, look);
            Rc::new(Converter { node, is_exact: self.is_exact, key })
        });
        self.made.insert(key, Rc::clone(&converter));
        converter
    }

    fn node(&mut self, space: &ColorSpace, devices: &Devices, defaults: bool, look: Look) -> Node {
        match space {
            ColorSpace::DeviceGray => self.device(0, devices, defaults, look),
            ColorSpace::DeviceRgb => self.device(1, devices, defaults, look),
            ColorSpace::DeviceCmyk => self.device(2, devices, defaults, look),
            ColorSpace::CalGray { gamma, .. } => Node::CalGray(*gamma),
            ColorSpace::CalRgb { white_point, gamma, matrix: m, .. } => {
                let matrix = [0, 1, 2].map(|row| [m[row], m[row + 3], m[row + 6]]);
                Node::CalRgb(*gamma, matrix, adaptation(white_point))
            }
            ColorSpace::Lab { range, .. } => Node::Lab(*range),
            ColorSpace::IccBased(profile) => match self.transform(profile, look) {
                Some(transform) => {
                    let is_plain = profile.color_space() == IccColorSpace::Rgb && is_srgb(&transform);
                    if is_plain { Node::Rgb } else { Node::Icc(transform) }
                }
                None => {
                    self.is_exact = false;
                    let same = match profile.color_space() {
                        IccColorSpace::Gray => ColorSpace::DeviceGray,
                        IccColorSpace::Rgb => ColorSpace::DeviceRgb,
                        IccColorSpace::Cmyk => ColorSpace::DeviceCmyk,
                        IccColorSpace::Lab => ColorSpace::lab(D50),
                    };
                    self.node(profile.alternate().unwrap_or(&same), devices, defaults, look)
                }
            },
            ColorSpace::Indexed { base, lookup } => {
                let ranges = base.ranges();
                let node = self.node(base, devices, defaults, look);
                let color = |entry: &[u8]| {
                    let values = entry.iter().zip(&ranges);
                    let values = values.map(|(&v, [low, high])| low + f64::from(v) / 255.0 * (high - low));
                    node.color(&values.collect::<Vec<_>>())
                };
                Node::Indexed(lookup.chunks_exact(ranges.len().max(1)).map(color).collect())
            }
            ColorSpace::Separation { alternate, tint, .. } => {
                Node::Tint(tint.clone(), 1, Box::new(self.node(alternate, devices, defaults, look)))
            }
            ColorSpace::DeviceN(n) => {
                let alternate = Box::new(self.node(&n.alternate, devices, defaults, look));
                Node::Tint(n.tint.clone(), n.names.len(), alternate)
            }
            ColorSpace::Pattern(_) => Node::Pattern,
        }
    }

    fn device(&mut self, index: usize, devices: &Devices, defaults: bool, look: Look) -> Node {
        if let Some(space) = devices.defaults[index].as_ref().filter(|_| defaults) {
            // It can be based on the same device space.
            return self.node(&space.space, devices, false, look);
        }
        let none = Devices::default();
        if let Some(output) = &devices.output[index] {
            return self.node(&output.space, &none, false, look);
        }
        match (index, &devices.output) {
            // For a press, gray is black ink (10.4.2.3).
            (0, [_, _, Some(cmyk)]) => Node::Black(Box::new(self.node(&cmyk.space, &none, false, look))),
            (0, [_, Some(rgb), _]) => Node::Equal(Box::new(self.node(&rgb.space, &none, false, look))),
            (0, _) => Node::Gray,
            (1, _) => Node::Rgb,
            _ => Node::Cmyk,
        }
    }

    /// The same profile can have been read several times.
    fn transform(&mut self, profile: &IccProfile, look: Look) -> Option<Rc<Transform>> {
        let is_same = |known: &Known| std::ptr::eq(known.profile.data(), profile.data());
        let found = self.known.iter().position(is_same);
        let found = found.or_else(|| self.known.iter().position(|known| known.profile.data() == profile.data()));
        let at = found.unwrap_or(self.known.len());
        if found.is_none() {
            self.known.push(Known { profile: profile.clone(), made: Vec::new() });
        }
        let known = &mut self.known[at];
        if let Some((_, transform)) = known.made.iter().find(|(old, _)| *old == look) {
            return transform.clone();
        }
        let transform = Transform::new(profile, look.intent, look.compensates).map(Rc::new);
        known.made.push((look, transform.clone()));
        transform
    }
}

/// Whether a transformation changes nothing that can be seen.
fn is_srgb(transform: &Transform) -> bool {
    (0..6 * 6 * 6u8).all(|i| {
        let color = [i % 6, i / 6 % 6, i / 36].map(|v| f64::from(v) / 5.0);
        transform.srgb(&color).iter().zip(color).all(|(a, b)| (a - b).abs() < 0.6 / 255.0)
    })
}

/// From colours that are seen under `white` to those that look the same
/// under D50 (the linear Bradford method, ICC.1:2010 Annex E).
fn adaptation(white: &Xyz) -> Matrix3 {
    const CONES: Matrix3 = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    const BACK: Matrix3 = [
        [0.986_992_9, -0.147_054_3, 0.159_962_7],
        [0.432_305_3, 0.518_360_3, 0.049_291_2],
        [-0.008_528_7, 0.040_042_8, 0.968_486_7],
    ];
    let (from, to) = (apply(&CONES, *white), apply(&CONES, D50));
    let columns = [0, 1, 2].map(|c| {
        let cones = [0, 1, 2].map(|i| CONES[i][c] * if from[i] > 1e-6 { to[i] / from[i] } else { 1.0 });
        apply(&BACK, cones)
    });
    [0, 1, 2].map(|row| [0, 1, 2].map(|c: usize| columns[c][row]))
}

/// The colour that is current after the space has been selected (Table 73).
pub(crate) fn initial(space: &ColorSpace) -> Vec<f64> {
    match space {
        ColorSpace::DeviceCmyk => vec![0.0, 0.0, 0.0, 1.0],
        ColorSpace::Separation { .. } | ColorSpace::DeviceN(_) => vec![1.0; space.components()],
        _ => space.ranges().iter().map(|[low, high]| 0f64.max(*low).min(*high)).collect(),
    }
}

#[derive(Debug)]
enum Node {
    Gray,
    Rgb,
    Cmyk,
    /// Gray as black ink.
    Black(Box<Node>),
    /// Gray as equal parts of red, green and blue.
    Equal(Box<Node>),
    CalGray(f64),
    /// Gamma, the matrix of the space, and the adaptation to D50.
    CalRgb([f64; 3], Matrix3, Matrix3),
    /// With the ranges of a* and b*.
    Lab([[f64; 2]; 2]),
    Icc(Rc<Transform>),
    Indexed(Vec<[f64; 3]>),
    Tint(Function, usize, Box<Node>),
    Pattern,
}

impl Node {
    fn color(&self, values: &[f64]) -> [f64; 3] {
        let v = |i: usize| values.get(i).copied().unwrap_or(0.0);
        let unit = |i: usize| v(i).clamp(0.0, 1.0);
        match self {
            Self::Gray => [unit(0); 3],
            Self::Rgb => [unit(0), unit(1), unit(2)],
            // 10.4.2.5
            Self::Cmyk => [0, 1, 2].map(|i| 1.0 - (unit(i) + unit(3)).min(1.0)),
            Self::Black(cmyk) => cmyk.color(&[0.0, 0.0, 0.0, 1.0 - unit(0)]),
            Self::Equal(rgb) => rgb.color(&[unit(0); 3]),
            Self::CalGray(gamma) => srgb_of(D50.map(|white| white * unit(0).powf(*gamma))),
            Self::CalRgb(gamma, matrix, adaptation) => {
                let light = [0, 1, 2].map(|i| unit(i).powf(gamma[i]));
                srgb_of(apply(adaptation, apply(matrix, light)))
            }
            // Both are relative to their white (8.6.5.4).
            Self::Lab([a, b]) => {
                srgb_of(xyz_of_lab([v(0).clamp(0.0, 100.0), v(1).max(a[0]).min(a[1]), v(2).max(b[0]).min(b[1])]))
            }
            Self::Icc(transform) => transform.srgb(values),
            Self::Indexed(colors) => {
                let last = colors.len().saturating_sub(1);
                colors.get((v(0).max(0.0) as usize).min(last)).copied().unwrap_or_default()
            }
            Self::Tint(function, count, alternate) => {
                let values: Vec<f64> = (0..*count).map(unit).collect();
                function.eval(&values).map_or([0.5; 3], |values| alternate.color(&values))
            }
            // Nobody asks for the colour of a pattern.
            Self::Pattern => [0.5; 3],
        }
    }
}

/// From the colours of a space to sRGB.
#[derive(Debug)]
pub(crate) struct Converter {
    node: Node,
    /// Whether all profiles could be used.
    pub(crate) is_exact: bool,
    pub(crate) key: ConverterKey,
}

impl Converter {
    pub(crate) fn rgb(&self, values: &[f64]) -> Rgb {
        self.node.color(values).map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
    }
}

/// With fewer pixels, images are converted one colour after the other.
const MANY: usize = 50_000;
/// How many colours of an image are remembered: a power of 2.
const REMEMBERED: usize = 1 << 12;

/// The samples of an image as colours.
pub(crate) struct Samples<'i> {
    image: &'i DecodedImage,
    converter: &'i Converter,
    ranges: Vec<[f64; 2]>,
    /// The colours of all values, if there is one component.
    table: Vec<Rgb>,
    /// For profiles: the first step for all values of each component.
    fast: Option<(&'i Fast, Vec<Vec<f32>>)>,
    /// Colours that were calculated, at places that depend on the samples.
    known: Vec<Option<(u64, Rgb)>>,
}

impl<'i> Samples<'i> {
    pub(crate) fn new(image: &'i DecodedImage, converter: &'i Converter) -> Self {
        let space = image.color_space.as_ref().unwrap_or(&ColorSpace::DeviceGray);
        let ranges = image.decode.clone().unwrap_or_else(|| usual_decode(space, image.bits));
        let mut out = Self { image, converter, ranges, table: Vec::new(), fast: None, known: Vec::new() };
        // 16 bits are more than a picture shows.
        let greatest = (1u16 << image.bits.min(8)) - 1;
        let parts = || (0..=greatest).map(|v| f64::from(v) / f64::from(greatest));
        if image.components == 1 {
            out.table = parts().map(|part| out.color(&[part])).collect();
        } else if let Node::Icc(transform) = &converter.node
            && image.width as usize * image.height as usize > MANY
            && let Some(fast) = transform.fast()
        {
            let table = |(c, [low, high]): (usize, &[f64; 2])| {
                parts().map(|part| transform.curve(c, low + part * (high - low))).collect()
            };
            out.fast = Some((fast, out.ranges.iter().enumerate().map(table).collect()));
        }
        out
    }

    /// The colour for samples as parts of the greatest value.
    fn color(&self, parts: &[f64]) -> Rgb {
        let values: Vec<f64> = parts.iter().zip(&self.ranges).map(|(p, [low, high])| low + p * (high - low)).collect();
        self.converter.rgb(&values)
    }

    fn pixel(&mut self, values: &[u16]) -> Rgb {
        let index = |v: u16| usize::from(if self.image.bits == 16 { v >> 8 } else { v });
        if let [value] = values {
            return self.table[index(*value)];
        }
        if let Some((fast, tables)) = &self.fast {
            let mut inputs = [0f32; 4];
            for ((input, table), &value) in inputs.iter_mut().zip(tables).zip(values) {
                *input = table[index(value)];
            }
            return fast.srgb(&inputs);
        }
        // Colours with more components are not remembered.
        let key = (values.len() <= 4).then(|| values.iter().fold(0u64, |key, &v| key << 16 | u64::from(v)));
        let at = key.map_or(0, |key| (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 52) as usize % REMEMBERED);
        if let (Some(key), Some(Some((known, color)))) = (key, self.known.get(at))
            && *known == key
        {
            return *color;
        }
        let greatest = f64::from((1u32 << self.image.bits) - 1);
        let parts: Vec<f64> = values.iter().map(|&v| f64::from(v) / greatest).collect();
        let color = self.color(&parts);
        if let Some(key) = key {
            self.known.resize(REMEMBERED, None);
            self.known[at] = Some((key, color));
        }
        color
    }

    /// The colours of a row. Samples that the colour key hides are
    /// transparent.
    pub(crate) fn row(&mut self, y: u32, out: &mut Vec<[u8; 4]>) {
        out.clear();
        let image = self.image;
        let line = row_of(image, y);
        let (width, n) = (image.width as usize, image.components);
        let is_plain = matches!(self.converter.node, Node::Rgb) && image.decode.is_none() && image.bits == 8;
        if is_plain && image.color_key.is_none() {
            out.extend(line.as_chunks::<3>().0.iter().take(width).map(|&[r, g, b]| [r, g, b, 255]));
            return;
        }
        let mut values = vec![0u16; n];
        for x in 0..width {
            for (c, value) in values.iter_mut().enumerate() {
                *value = read_sample(line, x * n + c, image.bits);
            }
            let [r, g, b] = self.pixel(&values);
            let is_hidden = image
                .color_key
                .as_ref()
                .is_some_and(|key| key.iter().zip(&values).all(|([low, high], value)| (low..=high).contains(&value)));
            out.push(if is_hidden { [0; 4] } else { [r, g, b, 255] });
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
pub(crate) mod tests {
    use super::*;

    const CMYK: &[u8] = include_bytes!("../../../tests/fixtures/icc/TelcharTestCMYK.icc");
    const LOOK: Look = Look { intent: RenderingIntent::RelativeColorimetric, compensates: true };

    /// Without default colour spaces and output intents.
    pub(crate) fn converter(space: &ColorSpace) -> Rc<Converter> {
        Converters::default().get(space, 1, &Devices::default(), LOOK)
    }

    fn rgb(space: &ColorSpace, values: &[f64]) -> Rgb {
        converter(space).rgb(values)
    }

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

    /// The primaries and the white of sRGB, with light instead of its curve.
    #[test]
    fn calibrated_spaces_8_6_5_3() {
        let matrix = [0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505];
        let white_point = [0.9505, 1.0, 1.089];
        let space = ColorSpace::CalRgb { white_point, black_point: [0.0; 3], gamma: [1.0; 3], matrix };
        assert_eq!(rgb(&space, &[1.0; 3]), [255; 3]);
        assert_eq!(rgb(&space, &[0.0; 3]), [0; 3]);
        let near = |a: Rgb, b: Rgb| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
        let color = rgb(&space, &[1.0, 0.0, 0.215_861]);
        assert!(near(color, [255, 0, 128]), "{color:?}");
        assert_eq!(rgb(&ColorSpace::cal_gray(white_point, 1.0), &[0.215_861]), [128; 3]);
    }

    #[test]
    fn what_device_colors_mean() {
        let space = |space, number| Some(Rc::new(Space { space, number }));
        let profile = ColorSpace::IccBased(IccProfile::parse(CMYK).unwrap());
        let mut all = Converters::default();
        let press = Devices { output: [None, None, space(profile.clone(), 7)], ..Devices::default() };
        let mut color = |device: &ColorSpace, devices: &Devices, values: &[f64]| {
            all.get(device, 1 + device.components() as u64, devices, LOOK).rgb(values)
        };
        let ink = color(&ColorSpace::DeviceCmyk, &press, &[0.0, 0.0, 0.0, 0.7]);
        assert_eq!(ink, rgb(&profile, &[0.0, 0.0, 0.0, 0.7]));
        assert_ne!(ink, rgb(&ColorSpace::DeviceCmyk, &[0.0, 0.0, 0.0, 0.7]));
        // Gray is black ink, and RGB has no meaning there.
        assert_eq!(color(&ColorSpace::DeviceGray, &press, &[0.3]), ink);
        assert_eq!(color(&ColorSpace::DeviceRgb, &press, &[0.2, 0.4, 0.6]), [51, 102, 153]);
        // A default colour space comes first, and can use the device space.
        let name = telchar_syntax::Name::new("Black").unwrap();
        let tint = Function::linear(&[0.0; 4], &[0.0, 0.0, 0.0, 1.0]);
        let gray = ColorSpace::Separation { name, alternate: Box::new(ColorSpace::DeviceCmyk), tint };
        let both = Devices { defaults: [space(gray, 8), None, None], ..press };
        assert_eq!(color(&ColorSpace::DeviceGray, &both, &[0.7]), ink);
        let table = ColorSpace::Indexed { base: Box::new(ColorSpace::DeviceGray), lookup: vec![0, 255] };
        assert_eq!(all.get(&table, 20, &both, LOOK).rgb(&[0.0]), [255; 3]);
    }

    #[test]
    fn profiles_are_read_once() {
        let space = || ColorSpace::IccBased(IccProfile::parse(CMYK).unwrap());
        let none = Devices::default();
        let mut all = Converters::default();
        let transform = |converter: &Converter| match &converter.node {
            Node::Icc(transform) => Rc::as_ptr(transform),
            _ => panic!("no profile"),
        };
        let first = transform(&all.get(&space(), 1, &none, LOOK));
        assert_eq!(transform(&all.get(&space(), 2, &none, LOOK)), first);
        // Also if only the conversion itself was used in between.
        for _ in 0..3 {
            all.begin();
            assert_eq!(transform(&all.get(&space(), 1, &none, LOOK)), first);
        }
        assert_eq!(transform(&all.get(&space(), 3, &none, LOOK)), first);
        all.begin();
        all.begin();
        assert!(all.made.is_empty() && all.last.is_empty() && all.known.is_empty());
        assert!(matches!(converter(&ColorSpace::srgb().unwrap()).node, Node::Rgb));
    }
}
