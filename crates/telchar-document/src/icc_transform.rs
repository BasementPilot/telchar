//! Calculating with ICC profiles (ISO 32000-2 8.6.5.5, ICC.1:2010): from device
//! values to the profile connection space, from there to sRGB, and back.
//! Conversions for printing and the pictures of pages share it (ADR 0035).
//!
//! The order of the steps is that of ICC.1:2010 10.8 to 10.11 and Annex F.
//! How to interpolate is left open there. Between the points of tables with
//! three inputs, this uses tetrahedra, as most programs do, because the gray
//! axis stays smooth. Tables behind L*a*b* are interpolated along all axes, as
//! in LittleCMS: their gray axis is one of the sides.

use crate::graphics::RenderingIntent;
use crate::icc::{IccClass, IccColorSpace, IccProfile};
use std::sync::OnceLock;

pub type Xyz = [f64; 3];
pub type Matrix3 = [[f64; 3]; 3];

/// The illuminant of the connection space (ICC.1:2010 7.2.16).
pub const D50: Xyz = [0.9642, 1.0, 0.8249];
/// From the connection space to the light of red, green and blue of sRGB
/// (IEC 61966-2-1), adapted to D50 like the profiles of sRGB.
const TO_SRGB: Matrix3 = [
    [3.134_186_4, -1.617_209_0, -0.490_694_1],
    [-0.978_748_5, 1.916_130_1, 0.033_433_4],
    [0.071_963_9, -0.228_993_9, 1.405_753_7],
];
/// The other way around.
const FROM_SRGB: Matrix3 = [
    [0.436_041_251, 0.385_112_922, 0.143_045_851],
    [0.222_484_538, 0.716_905_082, 0.060_610_387],
    [0.013_920_200, 0.097_067_262, 0.713_912_595],
];
/// The black of the perceptual intent in version 4 (ICC.1:2010 6.3.4.3).
const PERCEPTUAL_BLACK: Xyz = [0.003_36, 0.003_473_1, 0.002_87];
/// More points than any profile has.
const MAX_POINTS: usize = 20_000_000;

pub fn apply(m: &Matrix3, v: Xyz) -> Xyz {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

/// The curve of sRGB, continued below 0.
pub fn encoded(light: f64) -> f64 {
    let v = light.abs();
    let out = if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    out.copysign(light)
}

pub fn srgb_of(xyz: Xyz) -> [f64; 3] {
    apply(&TO_SRGB, xyz).map(encoded)
}

pub fn xyz_of_srgb(rgb: [f64; 3]) -> Xyz {
    let light = |v: f64| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    apply(&FROM_SRGB, rgb.map(light))
}

/// `None` if there is none.
pub fn inverse(m: &Matrix3) -> Option<Matrix3> {
    let minor = |r: usize, c: usize| {
        let (r1, r2, c1, c2) = ((r + 1) % 3, (r + 2) % 3, (c + 1) % 3, (c + 2) % 3);
        m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]
    };
    let determinant: f64 = (0..3).map(|c| m[0][c] * minor(0, c)).sum();
    let out = [0, 1, 2].map(|r| [0, 1, 2].map(|c| minor(c, r) / determinant));
    out.iter().flatten().all(|v| v.is_finite()).then_some(out)
}

/// The part of the white in a coordinate of L*a*b* (8.6.5.4).
fn cube(t: f64) -> f64 {
    if t >= 6.0 / 29.0 { t * t * t } else { 108.0 / 841.0 * (t - 4.0 / 29.0) }
}

fn root(v: f64) -> f64 {
    if v >= 216.0 / 24389.0 { v.cbrt() } else { v * 841.0 / 108.0 + 4.0 / 29.0 }
}

/// What is linear in L*, a* and b*, and gives XYZ with [`cube`].
fn roots_of_lab([l, a, b]: [f64; 3]) -> [f64; 3] {
    let m = (l + 16.0) / 116.0;
    [m + a / 500.0, m, m - b / 200.0]
}

/// L*a*b* relative to the white of the connection space.
pub fn xyz_of_lab(lab: [f64; 3]) -> Xyz {
    let roots = roots_of_lab(lab);
    [0, 1, 2].map(|i| D50[i] * cube(roots[i]))
}

/// L* for a part of the light of white.
pub fn lightness(y: f64) -> f64 {
    116.0 * root(y) - 16.0
}

// Reading

fn byte(data: &[u8], at: usize) -> Option<usize> {
    data.get(at).map(|&v| usize::from(v))
}

fn short(data: &[u8], at: usize) -> Option<usize> {
    let b = data.get(at..at.checked_add(2)?)?;
    Some(usize::from(u16::from_be_bytes([b[0], b[1]])))
}

fn long(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn offset(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(long(data, at)?).ok()
}

/// A number with 16 bits behind the point.
fn fixed(data: &[u8], at: usize) -> Option<f64> {
    Some(f64::from(long(data, at)? as i32) / 65536.0)
}

fn tag<'p>(profile: &'p [u8], name: &[u8; 4]) -> Option<&'p [u8]> {
    let count = offset(profile, 128)?;
    let entry = profile.get(132..)?.as_chunks::<12>().0.iter().take(count).find(|e| e.starts_with(name))?;
    let at = offset(entry, 4)?;
    profile.get(at..at.checked_add(offset(entry, 8)?)?)
}

fn xyz_tag(profile: &[u8], name: &[u8; 4]) -> Option<Xyz> {
    let data = tag(profile, name).filter(|t| t.starts_with(b"XYZ "))?;
    Some([fixed(data, 8)?, fixed(data, 12)?, fixed(data, 16)?])
}

/// Samples of 1 or 2 bytes as parts of the greatest value.
fn samples(data: &[u8], at: usize, count: usize, bytes: usize) -> Option<Vec<f32>> {
    let data = data.get(at..at.checked_add(count.checked_mul(bytes)?)?)?;
    Some(match bytes {
        1 => data.iter().map(|&v| f32::from(v) / 255.0).collect(),
        _ => data.as_chunks::<2>().0.iter().map(|&b| f32::from(u16::from_be_bytes(b)) / 65535.0).collect(),
    })
}

/// A function from 0..1 to 0..1.
#[derive(Debug, Clone, PartialEq)]
enum Curve {
    Identity,
    Table(Vec<f32>),
    /// The kind, and g, a, b, c, d, e, f (ICC.1:2010 10.16).
    Parametric(usize, [f64; 7]),
}

impl Curve {
    /// `curv` or `para`, and how many bytes it has.
    fn read(data: &[u8]) -> Option<(Self, usize)> {
        if data.starts_with(b"curv") {
            let count = offset(data, 8)?;
            let curve = match count {
                0 => Self::Identity,
                1 => Self::Parametric(0, [short(data, 12)? as f64 / 256.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
                _ => Self::Table(samples(data, 12, count, 2)?),
            };
            return Some((curve, 12 + 2 * count));
        }
        if !data.starts_with(b"para") {
            return None;
        }
        let kind = short(data, 8)?;
        let count = *[1, 3, 4, 5, 7].get(kind)?;
        let mut values = [0.0; 7];
        for (i, value) in values.iter_mut().enumerate().take(count) {
            *value = fixed(data, 12 + 4 * i)?;
        }
        Some((Self::Parametric(kind, values), 12 + 4 * count))
    }

    /// Several curves; each of them begins at a multiple of 4 bytes.
    fn read_all(mut data: &[u8], count: usize) -> Option<Vec<Self>> {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let (curve, length) = Self::read(data)?;
            out.push(curve);
            data = data.get(length.next_multiple_of(4)..).unwrap_or_default();
        }
        Some(out)
    }

    fn at(&self, x: f64) -> f64 {
        let x = x.clamp(0.0, 1.0);
        let out = match self {
            Self::Identity => x,
            Self::Table(values) => {
                let at = x * (values.len() - 1) as f64;
                let first = at as usize;
                let (a, b) = (f64::from(values[first]), f64::from(values[(first + 1).min(values.len() - 1)]));
                a + (b - a) * at.fract()
            }
            Self::Parametric(kind, [g, a, b, c, d, e, f]) => {
                let power = || (a * x + b).max(0.0).powf(*g);
                match kind {
                    0 => x.powf(*g),
                    1 if a * x + b >= 0.0 => power(),
                    1 => 0.0,
                    2 if a * x + b >= 0.0 => power() + c,
                    2 => *c,
                    _ if x >= *d => power() + e,
                    _ => c * x + f,
                }
            }
        };
        // Also for NaN.
        if out > 0.0 { out.min(1.0) } else { 0.0 }
    }
}

/// A table with a value for each combination of inputs. The last input
/// changes first.
#[derive(Debug, Clone, PartialEq)]
pub struct Grid<const N: usize> {
    points: Vec<usize>,
    values: Vec<[f32; N]>,
    /// Between all corners, instead of those of a tetrahedron.
    is_linear: bool,
}

/// The most inputs of a table.
const MAX_INPUTS: usize = 4;

impl<const N: usize> Grid<N> {
    pub fn new(points: Vec<usize>, values: Vec<[f32; N]>) -> Option<Self> {
        let count = points.iter().try_fold(1usize, |n, &p| n.checked_mul(p))?;
        let fits = (1..=MAX_INPUTS).contains(&points.len()) && points.iter().all(|&p| p >= 2);
        (fits && count == values.len()).then_some(Self { points, values, is_linear: false })
    }

    /// The last three inputs together, all others one after the other.
    pub fn at(&self, inputs: &[f32]) -> [f32; N] {
        let mut base = 0;
        // How far it is to the next point, and the part of the way there.
        let mut steps = [(0usize, 0f32); MAX_INPUTS];
        let mut stride = self.values.len();
        for ((&points, &input), step) in self.points.iter().zip(inputs).zip(&mut steps) {
            stride /= points;
            let at = input.clamp(0.0, 1.0) * (points - 1) as f32;
            let first = (at as usize).min(points - 2);
            base += first * stride;
            *step = (stride, at - first as f32);
        }
        let count = self.points.len();
        if self.is_linear {
            return self.linear(base, &steps[..count]);
        }
        let (outer, inner) = steps[..count].split_at(count.saturating_sub(3));
        match outer {
            [(stride, part), ..] if *part > 0.0 => {
                let (a, b) = (self.simplex(base, inner), self.simplex(base + stride, inner));
                std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
            }
            _ => self.simplex(base, inner),
        }
    }

    fn linear(&self, base: usize, steps: &[(usize, f32)]) -> [f32; N] {
        let Some((&(stride, part), rest)) = steps.split_first() else { return self.values[base] };
        let a = self.linear(base, rest);
        if part <= 0.0 {
            return a;
        }
        let b = self.linear(base + stride, rest);
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
    }

    /// Between the corners on the way to the opposite one, along the sides in
    /// the order of their parts.
    fn simplex(&self, base: usize, steps: &[(usize, f32)]) -> [f32; N] {
        let mut sorted = [(0usize, 0f32); 3];
        let sorted = &mut sorted[..steps.len()];
        sorted.copy_from_slice(steps);
        sorted.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        let mut corner = base;
        let mut out = self.values[corner];
        for &(stride, part) in sorted.iter().filter(|(_, part)| *part > 0.0) {
            let from = &self.values[corner];
            corner += stride;
            let to = &self.values[corner];
            for i in 0..N {
                out[i] += (to[i] - from[i]) * part;
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Stage {
    Curves(Vec<Curve>),
    Matrix(Matrix3, Xyz),
    /// To three values, such as the connection space.
    ToThree(Grid<3>),
    ToFour(Grid<4>),
}

impl Stage {
    /// The values behind the inputs stay 0.
    fn apply(&self, v: [f64; 4]) -> [f64; 4] {
        match self {
            Self::Curves(curves) => {
                let mut out = [0.0; 4];
                out.iter_mut().zip(curves).zip(v).for_each(|((out, curve), v)| *out = curve.at(v));
                out
            }
            Self::Matrix(m, add) => {
                let out = apply(m, [v[0], v[1], v[2]]);
                [out[0] + add[0], out[1] + add[1], out[2] + add[2], 0.0]
            }
            Self::ToThree(grid) => {
                let [a, b, c] = grid.at(&v.map(|v| v as f32)).map(f64::from);
                [a, b, c, 0.0]
            }
            Self::ToFour(grid) => grid.at(&v.map(|v| v as f32)).map(f64::from),
        }
    }

    fn table(points: Vec<usize>, outputs: usize, values: &[f32]) -> Option<Self> {
        match outputs {
            3 => Some(Self::ToThree(Grid::new(points, values.as_chunks::<3>().0.to_vec())?)),
            4 => Some(Self::ToFour(Grid::new(points, values.as_chunks::<4>().0.to_vec())?)),
            _ => None,
        }
    }
}

/// How the connection space is stored in values from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Xyz,
    Lab,
    /// Of `lut16Type`, where 1 is a bit more than 100 (ICC.1:2010 10.10).
    OldLab,
}

const OLD: f64 = 65535.0 / 65280.0;

impl Encoding {
    fn lab(self, v: [f64; 4]) -> [f64; 3] {
        let scale = if self == Self::OldLab { OLD } else { 1.0 };
        [v[0] * scale * 100.0, v[1] * scale * 255.0 - 128.0, v[2] * scale * 255.0 - 128.0]
    }

    fn of_lab(self, [l, a, b]: [f64; 3]) -> [f64; 4] {
        let scale = if self == Self::OldLab { OLD } else { 1.0 };
        [l / 100.0 / scale, (a + 128.0) / 255.0 / scale, (b + 128.0) / 255.0 / scale, 0.0]
    }

    fn xyz(v: [f64; 4]) -> Xyz {
        [v[0], v[1], v[2]].map(|v| v * (1.0 + 32767.0 / 32768.0))
    }

    fn of_xyz(self, xyz: Xyz) -> [f64; 4] {
        if self == Self::Xyz {
            let [x, y, z] = xyz.map(|v| v / (1.0 + 32767.0 / 32768.0));
            return [x, y, z, 0.0];
        }
        let [x, y, z] = [0, 1, 2].map(|i| root(xyz[i] / D50[i]));
        self.of_lab([116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)])
    }

    /// Relative to white, with [`cube`] undone.
    fn roots(self, v: [f64; 4]) -> [f64; 3] {
        if self == Self::Xyz {
            let xyz = Self::xyz(v);
            return [0, 1, 2].map(|i| root(xyz[i] / D50[i]));
        }
        roots_of_lab(self.lab(v))
    }
}

/// `lut8Type`, `lut16Type`, `lutAToBType` or `lutBToAType`.
#[derive(Debug, Clone, PartialEq)]
struct Table {
    stages: Vec<Stage>,
    /// Of the connection space.
    encoding: Encoding,
}

impl Table {
    /// `is_lab` is about the connection space.
    fn read(data: &[u8], inputs: usize, outputs: usize, is_lab: bool, is_from_pcs: bool) -> Option<Self> {
        if (byte(data, 8)?, byte(data, 9)?) != (inputs, outputs) {
            return None;
        }
        let encoding = match (is_lab, data.starts_with(b"mft2")) {
            (false, _) => Encoding::Xyz,
            (true, true) => Encoding::OldLab,
            (true, false) => Encoding::Lab,
        };
        let mut stages = match data.get(..4)? {
            b"mft1" => Self::old_stages(data, inputs, outputs, 48, [256; 2], 1)?,
            b"mft2" => Self::old_stages(data, inputs, outputs, 52, [short(data, 48)?, short(data, 50)?], 2)?,
            b"mAB " => Self::stages(data, inputs, outputs, true)?,
            b"mBA " => Self::stages(data, inputs, outputs, false)?,
            _ => return None,
        };
        if is_from_pcs && encoding == Encoding::Xyz && data.starts_with(b"mft") {
            let v = (0..9).map(|i| fixed(data, 12 + 4 * i)).collect::<Option<Vec<f64>>>()?;
            let rows = [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]];
            stages.insert(0, Stage::Matrix(rows, [0.0; 3]));
        }
        if is_from_pcs && is_lab {
            for stage in &mut stages {
                match stage {
                    Stage::ToThree(grid) => grid.is_linear = true,
                    Stage::ToFour(grid) => grid.is_linear = true,
                    _ => {}
                }
            }
        }
        Some(Self { stages, encoding })
    }

    /// The matrix of these types applies only to XYZ as input.
    fn old_stages(
        data: &[u8],
        inputs: usize,
        outputs: usize,
        mut at: usize,
        entries: [usize; 2],
        bytes: usize,
    ) -> Option<Vec<Stage>> {
        let points = byte(data, 10)?;
        let curves = |count: usize, entries: usize, at: &mut usize| {
            let read = (0..count).map(|_| {
                let values = samples(data, *at, entries, bytes).filter(|v| v.len() >= 2)?;
                *at += entries * bytes;
                Some(Curve::Table(values))
            });
            read.collect::<Option<Vec<_>>>().map(Stage::Curves)
        };
        let first = curves(inputs, entries[0], &mut at)?;
        let count = points.checked_pow(inputs as u32).filter(|c| *c <= MAX_POINTS)? * outputs;
        let table = Stage::table(vec![points; inputs], outputs, &samples(data, at, count, bytes)?)?;
        at += count * bytes;
        Some(vec![first, table, curves(outputs, entries[1], &mut at)?])
    }

    /// The parts are in the order of the letters from A to B, or the other
    /// way around. All but the curves B can be missing.
    fn stages(data: &[u8], inputs: usize, outputs: usize, is_to_pcs: bool) -> Option<Vec<Stage>> {
        let part = |at: usize| match offset(data, at)? {
            0 => Some(None),
            offset => data.get(offset..).map(Some),
        };
        let (device, pcs) = if is_to_pcs { (inputs, outputs) } else { (outputs, inputs) };
        if pcs != 3 {
            return None;
        }
        let curves = |at: usize, count: usize| match part(at)? {
            None => Some(None),
            Some(data) => Curve::read_all(data, count).map(|c| Some(Stage::Curves(c))),
        };
        let matrix = match part(16)? {
            None => None,
            Some(m) => {
                let v = (0..12).map(|i| fixed(m, 4 * i)).collect::<Option<Vec<f64>>>()?;
                Some(Stage::Matrix([[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]], [v[9], v[10], v[11]]))
            }
        };
        let table = match part(24)? {
            None if device != 3 => return None,
            None => None,
            Some(table) => {
                let points: Vec<usize> = table.get(..inputs)?.iter().map(|&p| usize::from(p)).collect();
                let count = points.iter().try_fold(outputs, |n, &p| n.checked_mul(p)).filter(|c| *c <= MAX_POINTS)?;
                let bytes = byte(table, 16).filter(|b| matches!(b, 1 | 2))?;
                Some(Stage::table(points, outputs, &samples(table, 20, count, bytes)?)?)
            }
        };
        let mut stages = [curves(28, device)?, table, curves(20, 3)?, matrix, curves(12, 3)?];
        if !is_to_pcs {
            stages.reverse();
        }
        Some(stages.into_iter().flatten().collect())
    }

    fn eval(&self, values: [f64; 4]) -> [f64; 4] {
        self.stages.iter().fold(values, |v, stage| stage.apply(v))
    }
}

/// From device values to the connection space.
#[derive(Debug, Clone, PartialEq)]
enum Model {
    Table(Table),
    /// Three curves and a matrix (ICC.1:2010 F.3).
    Matrix(Vec<Curve>, Matrix3),
    /// One curve for the light, or for L* (ICC.1:2010 F.2).
    Gray(Curve, bool),
}

impl Model {
    fn read(profile: &IccProfile, intent: RenderingIntent) -> Option<Self> {
        let data = profile.data();
        let is_lab = data.get(20..24)? == b"Lab ";
        let name = match intent {
            RenderingIntent::Perceptual => b"A2B0",
            RenderingIntent::Saturation => b"A2B2",
            RenderingIntent::RelativeColorimetric | RenderingIntent::AbsoluteColorimetric => b"A2B1",
        };
        if let Some(table) = tag(data, name).or_else(|| tag(data, b"A2B0")) {
            return Table::read(table, profile.components(), 3, is_lab, false).map(Self::Table);
        }
        let curve = |name| Some(Curve::read(tag(data, name)?)?.0);
        match profile.color_space() {
            IccColorSpace::Gray => Some(Self::Gray(curve(b"kTRC")?, is_lab)),
            IccColorSpace::Rgb if !is_lab => {
                let curves = vec![curve(b"rTRC")?, curve(b"gTRC")?, curve(b"bTRC")?];
                let [r, g, b] = [xyz_tag(data, b"rXYZ")?, xyz_tag(data, b"gXYZ")?, xyz_tag(data, b"bXYZ")?];
                Some(Self::Matrix(curves, [0, 1, 2].map(|i| [r[i], g[i], b[i]])))
            }
            _ => None,
        }
    }

    fn xyz(&self, values: [f64; 4]) -> Xyz {
        match self {
            Self::Table(table) => {
                let out = table.eval(values);
                match table.encoding {
                    Encoding::Xyz => Encoding::xyz(out),
                    encoding => xyz_of_lab(encoding.lab(out)),
                }
            }
            Self::Matrix(curves, m) => apply(m, [0, 1, 2].map(|i| curves[i].at(values[i]))),
            Self::Gray(curve, false) => D50.map(|v| v * curve.at(values[0])),
            Self::Gray(curve, true) => xyz_of_lab([100.0 * curve.at(values[0]), 0.0, 0.0]),
        }
    }
}

/// The darkest colour that a profile can describe, without its hue, as ISO
/// 18619 and the programs that came before it calculate it.
fn darkest(profile: &IccProfile, intent: RenderingIntent, model: &Model) -> Xyz {
    let is_relative = matches!(intent, RenderingIntent::RelativeColorimetric | RenderingIntent::AbsoluteColorimetric);
    if !is_relative && profile.version().0 >= 4 && matches!(model, Model::Table(_)) {
        return PERCEPTUAL_BLACK;
    }
    let device = match profile.color_space() {
        IccColorSpace::Lab => return [0.0; 3],
        IccColorSpace::Gray | IccColorSpace::Rgb => [0.0; 4],
        IccColorSpace::Cmyk => {
            // All inks together are darker than what is printed. The
            // perceptual table knows the black of the print.
            let is_lab = profile.data().get(20..24) == Some(b"Lab ");
            let printed = (is_relative && profile.class() == IccClass::Output && is_lab)
                .then(|| Table::read(tag(profile.data(), b"B2A0")?, 3, 4, true, true))
                .flatten();
            printed.map_or([1.0; 4], |table| table.eval(table.encoding.of_lab([0.0; 3])))
        }
    };
    let light = lightness(model.xyz(device)[1]).clamp(0.0, 50.0);
    xyz_of_lab([light, 0.0, 0.0])
}

/// The darkest colour that a profile gives for colours of the connection space,
/// as ISO 18619 estimates it: from how a ramp of grays comes back from the
/// device. `there` is the table for that.
fn darkest_printed(profile: &IccProfile, intent: RenderingIntent, model: &Model, there: &Table) -> Xyz {
    let is_relative = matches!(intent, RenderingIntent::RelativeColorimetric | RenderingIntent::AbsoluteColorimetric);
    if !is_relative && profile.version().0 >= 4 {
        return PERCEPTUAL_BLACK;
    }
    let first = if is_relative { darkest(profile, intent, model) } else { [0.0; 3] };
    let Some(back) = Model::read(profile, RenderingIntent::RelativeColorimetric) else { return first };
    let wanted = |i: usize| i as f64 * 100.0 / 255.0;
    let mut ramp: Vec<f64> =
        (0..256).map(|i| lightness(back.xyz(there.eval(there.encoding.of_lab([wanted(i), 0.0, 0.0])))[1])).collect();
    for i in (1..255).rev() {
        ramp[i] = ramp[i].min(ramp[i + 1]);
    }
    let (low, high) = (ramp[0], ramp[255]);
    if low.is_nan() || high.is_nan() || low >= high {
        return [0.0; 3];
    }
    let is_straight = |(i, got): (usize, &f64)| wanted(i) <= low + 0.2 * (high - low) || (wanted(i) - got).abs() < 4.0;
    if is_relative && ramp.iter().enumerate().all(is_straight) {
        return first;
    }
    // Where the end of the ramp would meet black if it did not become flat.
    let part = if is_relative { 0.1..0.5 } else { 0.03..0.25 };
    let points = ramp.iter().enumerate().map(|(i, got)| (wanted(i), (got - low) / (high - low)));
    let points: Vec<(f64, f64)> = points.filter(|(_, y)| part.contains(y)).collect();
    xyz_of_lab([parabola_root(&points).unwrap_or(0.0), 0.0, 0.0])
}

/// Where the parabola that fits best is 0, between 0 and 50.
fn parabola_root(points: &[(f64, f64)]) -> Option<f64> {
    if points.len() < 3 {
        return None;
    }
    let sum = |power: i32, with_y: bool| -> f64 {
        points.iter().map(|(x, y)| x.powi(power) * if with_y { *y } else { 1.0 }).sum()
    };
    let m = [
        [sum(0, false), sum(1, false), sum(2, false)],
        [sum(1, false), sum(2, false), sum(3, false)],
        [sum(2, false), sum(3, false), sum(4, false)],
    ];
    let [c, b, a] = apply(&inverse(&m)?, [sum(0, true), sum(1, true), sum(2, true)]);
    if a.abs() < 1e-10 {
        return None;
    }
    let d = b * b - 4.0 * a * c;
    (d > 0.0).then(|| ((d.sqrt() - b) / (2.0 * a)).clamp(0.0, 50.0))
}

/// What the connection space is multiplied with, and what is added, so that
/// white and black are those of sRGB. `there` is the table of the other
/// direction if that is the one that is used.
fn adjustment(
    profile: &IccProfile,
    intent: RenderingIntent,
    compensates: bool,
    model: &Model,
    there: Option<&Table>,
) -> (Xyz, Xyz) {
    let (mut scale, mut add) = ([1.0; 3], [0.0; 3]);
    if intent == RenderingIntent::AbsoluteColorimetric {
        // Displays of version 2 state their own white, to which the eye
        // is adapted (ICC.1:2010 6.3.2.2).
        let is_display = profile.class() == IccClass::Display && profile.version().0 < 4;
        let white = xyz_tag(profile.data(), b"wtpt").filter(|_| !is_display);
        scale = white.map_or(scale, |white| [0, 1, 2].map(|i| white[i] / D50[i]));
    } else if compensates {
        // The black of sRGB is 0.
        let black = match there {
            Some(there) => darkest_printed(profile, intent, model, there),
            None => darkest(profile, intent, model),
        };
        scale = [0, 1, 2].map(|i| D50[i] / (D50[i] - black[i]));
        add = [0, 1, 2].map(|i| -black[i] * scale[i]);
    }
    (scale, add)
}

/// From the values of a profile to sRGB.
#[derive(Debug)]
pub struct Transform {
    model: Model,
    is_lab: bool,
    /// What each coordinate of the connection space is multiplied with, and
    /// what is added.
    scale: Xyz,
    add: Xyz,
    fast: OnceLock<Option<Fast>>,
}

impl Transform {
    /// `None` if the profile is damaged.
    pub fn new(profile: &IccProfile, intent: RenderingIntent, compensates: bool) -> Option<Self> {
        let model = Model::read(profile, intent)?;
        let (scale, add) = adjustment(profile, intent, compensates, &model, None);
        let is_lab = profile.color_space() == IccColorSpace::Lab;
        Some(Self { model, is_lab, scale, add, fast: OnceLock::new() })
    }

    fn device(&self, values: &[f64]) -> [f64; 4] {
        if self.is_lab {
            let encoding = match &self.model {
                Model::Table(table) if table.encoding == Encoding::OldLab => Encoding::OldLab,
                _ => Encoding::Lab,
            };
            return encoding.of_lab([0, 1, 2].map(|i| values.get(i).copied().unwrap_or(0.0)));
        }
        std::array::from_fn(|i| values.get(i).copied().unwrap_or(0.0))
    }

    /// In the connection space, with a black like that of sRGB.
    pub fn xyz(&self, values: &[f64]) -> Xyz {
        let xyz = self.model.xyz(self.device(values));
        [0, 1, 2].map(|i| xyz[i] * self.scale[i] + self.add[i])
    }

    pub fn srgb(&self, values: &[f64]) -> [f64; 3] {
        srgb_of(self.xyz(values))
    }

    /// The same for many colours, if that is worth the preparation.
    pub fn fast(&self) -> Option<&Fast> {
        self.fast.get_or_init(|| Fast::new(self).filter(|fast| self.is_like(fast))).as_ref()
    }

    /// Tables with few points that are followed by steep curves, or that
    /// contain XYZ, need the exact calculation.
    fn is_like(&self, fast: &Fast) -> bool {
        (0..500u32).all(|i| {
            let color = [101, 211, 307, 401].map(|factor| f64::from(i * factor % 499) / 498.0);
            let exact = self.srgb(&color).map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            let color = fast.srgb(&[0, 1, 2, 3].map(|c| self.curve(c, color[c])));
            color.iter().zip(exact).all(|(a, b)| a.abs_diff(b) <= 2)
        })
    }

    /// The values at the beginning of [`Fast::srgb`].
    pub fn curve(&self, component: usize, value: f64) -> f32 {
        let curve = match &self.model {
            Model::Matrix(curves, _) => curves.get(component),
            Model::Table(Table { stages, .. }) => match stages.first() {
                Some(Stage::Curves(curves)) => curves.get(component),
                _ => None,
            },
            Model::Gray(..) => None,
        };
        curve.map_or(value.clamp(0.0, 1.0), |curve| curve.at(value)) as f32
    }
}

/// Steps of the tables for curves in the other direction.
const INVERSE_STEPS: usize = 4096;

/// A curve in the other direction.
#[derive(Debug, Clone, PartialEq)]
enum Inverse {
    Power(f64),
    /// At the squares of equal steps, because most curves are steep near 0.
    Table(Vec<f32>),
}

impl Inverse {
    fn new(curve: &Curve) -> Self {
        match curve {
            Curve::Identity => return Self::Power(1.0),
            Curve::Parametric(0, [g, ..]) if *g > 0.0 => return Self::Power(1.0 / g),
            _ => {}
        }
        let is_falling = curve.at(0.0) > curve.at(1.0);
        let find = |i: usize| {
            let wanted = (i as f64 / INVERSE_STEPS as f64).powi(2);
            let (mut low, mut high) = (0.0, 1.0);
            for _ in 0..30 {
                let middle = (low + high) / 2.0;
                if (curve.at(middle) < wanted) != is_falling { low = middle } else { high = middle }
            }
            high as f32
        };
        Self::Table((0..=INVERSE_STEPS).map(find).collect())
    }

    fn at(&self, v: f64) -> f64 {
        let v = v.clamp(0.0, 1.0);
        match self {
            Self::Power(g) => v.powf(*g),
            Self::Table(table) => {
                let at = v.sqrt() * INVERSE_STEPS as f64;
                let first = (at as usize).min(INVERSE_STEPS - 1);
                let (a, b) = (f64::from(table[first]), f64::from(table[first + 1]));
                a + (b - a) * (at - first as f64)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Device {
    Table(Table),
    Matrix(Matrix3, [Inverse; 3]),
    /// Whether the curve is for L*.
    Gray(Inverse, bool),
}

/// From the connection space to the values of a profile, or of another space
/// with curves and a matrix.
#[derive(Debug, Clone, PartialEq)]
pub struct Reverse {
    device: Device,
    scale: Xyz,
    add: Xyz,
}

impl Reverse {
    /// `None` if the profile is damaged or has only the other direction.
    pub fn new(profile: &IccProfile, intent: RenderingIntent, compensates: bool) -> Option<Self> {
        let model = Model::read(profile, intent)?;
        let data = profile.data();
        let is_lab = data.get(20..24)? == b"Lab ";
        let name = match intent {
            RenderingIntent::Perceptual => b"B2A0",
            RenderingIntent::Saturation => b"B2A2",
            RenderingIntent::RelativeColorimetric | RenderingIntent::AbsoluteColorimetric => b"B2A1",
        };
        let table = tag(data, name).or_else(|| tag(data, b"B2A0"));
        let device = match (table, &model) {
            _ if profile.color_space() == IccColorSpace::Lab => return None,
            (Some(table), _) if profile.components() != 1 => {
                Device::Table(Table::read(table, 3, profile.components(), is_lab, true)?)
            }
            (_, Model::Matrix(curves, m)) => {
                let [r, g, b] = curves.as_slice() else { return None };
                Device::Matrix(inverse(m)?, [r, g, b].map(Inverse::new))
            }
            (_, Model::Gray(curve, is_lab)) => Device::Gray(Inverse::new(curve), *is_lab),
            _ => return None,
        };
        let there = if let Device::Table(table) = &device { Some(table) } else { None };
        let (scale, add) = adjustment(profile, intent, compensates, &model, there);
        Some(Self { device, scale, add })
    }

    /// For CalRGB, whose matrix is for the connection space.
    pub fn of_rgb(gamma: [f64; 3], m: &Matrix3) -> Option<Self> {
        let device = Device::Matrix(inverse(m)?, gamma.map(|g| Inverse::Power(1.0 / g)));
        Some(Self { device, scale: [1.0; 3], add: [0.0; 3] })
    }

    /// For CalGray.
    pub fn of_gray(gamma: f64) -> Self {
        Self { device: Device::Gray(Inverse::Power(1.0 / gamma), false), scale: [1.0; 3], add: [0.0; 3] }
    }

    pub fn device(&self, xyz: Xyz) -> [f64; 4] {
        let xyz = [0, 1, 2].map(|i| (xyz[i] - self.add[i]) / self.scale[i]);
        match &self.device {
            Device::Table(table) => table.eval(table.encoding.of_xyz(xyz)),
            Device::Matrix(m, curves) => {
                let light = apply(m, xyz);
                [curves[0].at(light[0]), curves[1].at(light[1]), curves[2].at(light[2]), 0.0]
            }
            Device::Gray(curve, false) => [curve.at(xyz[1]), 0.0, 0.0, 0.0],
            Device::Gray(curve, true) => [curve.at(lightness(xyz[1]) / 100.0), 0.0, 0.0, 0.0],
        }
    }
}

/// A transformation for the many pixels of an image: like [`Transform`], but
/// with everything behind the table calculated only at its points. If there
/// is something else than straight lines behind it, this is not quite exact.
#[derive(Debug)]
pub struct Fast {
    /// Values that give XYZ with [`cube`].
    grid: Option<Grid<3>>,
    /// From XYZ relative to white, or from light, to red, green and blue.
    matrix: [[f32; 3]; 3],
    add: [f32; 3],
}

impl Fast {
    fn new(transform: &Transform) -> Option<Self> {
        let scale = transform.scale;
        let add = apply(&TO_SRGB, transform.add).map(|v| v as f32);
        let narrow = |m: Matrix3| m.map(|row| row.map(|v| v as f32));
        match &transform.model {
            Model::Matrix(_, m) => {
                let columns: Matrix3 = [0, 1, 2].map(|c| apply(&TO_SRGB, [0, 1, 2].map(|row| m[row][c] * scale[row])));
                let matrix = narrow([0, 1, 2].map(|row| [0, 1, 2].map(|c: usize| columns[c][row])));
                Some(Self { grid: None, matrix, add })
            }
            Model::Table(table) if !transform.is_lab => {
                let (grid, rest) = match table.stages.as_slice() {
                    [Stage::Curves(_), Stage::ToThree(grid), rest @ ..] | [Stage::ToThree(grid), rest @ ..] => {
                        (grid, rest)
                    }
                    _ => return None,
                };
                let node = |&[a, b, c]: &[f32; 3]| {
                    let start = [f64::from(a), f64::from(b), f64::from(c), 0.0];
                    table.encoding.roots(rest.iter().fold(start, |v, stage| stage.apply(v))).map(|v| v as f32)
                };
                let grid = Grid::new(grid.points.clone(), grid.values.iter().map(node).collect())?;
                let matrix = narrow(TO_SRGB.map(|row| [0, 1, 2].map(|i| row[i] * scale[i] * D50[i])));
                Some(Self { grid: Some(grid), matrix, add })
            }
            _ => None,
        }
    }

    /// The colour for values that have passed [`Transform::curve`].
    pub fn srgb(&self, values: &[f32]) -> [u8; 3] {
        self.color(values).map(|v| (v + 0.5) as u8)
    }

    /// The same from 0 to 255, but not rounded.
    pub fn color(&self, values: &[f32]) -> [f32; 3] {
        let v = match &self.grid {
            Some(grid) => {
                grid.at(values).map(|t| if t >= 6.0 / 29.0 { t * t * t } else { 108.0 / 841.0 * (t - 4.0 / 29.0) })
            }
            None => [values[0], values[1], values[2]],
        };
        let table = encoding_table();
        [0, 1, 2].map(|i| {
            let [a, b, c] = self.matrix[i];
            let light = a * v[0] + b * v[1] + c * v[2] + self.add[i];
            let at = light.clamp(0.0, 1.0) * STEPS as f32;
            let first = at as usize;
            table[first] + (table[first + 1] - table[first]) * (at - first as f32)
        })
    }
}

/// Steps of the table for the curve of sRGB.
const STEPS: usize = 4096;

fn encoding_table() -> &'static [f32] {
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    TABLE.get_or_init(|| (0..STEPS + 2).map(|i| (encoded((i as f64 / STEPS as f64).min(1.0)) * 255.0) as f32).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icc::ToneCurve;

    const CMYK: &[u8] = include_bytes!("../../../tests/fixtures/icc/TelcharTestCMYK.icc");

    fn bytes(v: [f64; 3]) -> [u8; 3] {
        v.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
    }

    #[test]
    fn srgb_stays_the_same() {
        let profile = IccProfile::srgb().unwrap();
        for intent in [RenderingIntent::RelativeColorimetric, RenderingIntent::AbsoluteColorimetric] {
            let transform = Transform::new(&profile, intent, true).unwrap();
            let fast = transform.fast().unwrap();
            for i in 0..1000u32 {
                let color = [i % 10, i / 10 % 10, i / 100].map(|v| f64::from(v) / 9.0);
                let expected = bytes(color);
                assert_eq!(bytes(transform.srgb(&color)), expected);
                let values = [0, 1, 2].map(|c| transform.curve(c, color[c]));
                assert_eq!(fast.srgb(&values), expected);
            }
        }
    }

    #[test]
    fn curves_10_16() {
        let table = Curve::Table(vec![0.0, 0.5, 0.6]);
        assert_eq!((table.at(0.25), table.at(1.0), table.at(7.0)), (0.25, f64::from(0.6f32), f64::from(0.6f32)));
        let mut gamma = b"curv\0\0\0\0\0\0\0\x01\x02\0".to_vec();
        assert_eq!(Curve::read(&gamma).unwrap().0.at(0.5), 0.25);
        gamma.truncate(13);
        assert!(Curve::read(&gamma).is_none());
        let parametric = |kind, values| Curve::Parametric(kind, values);
        let values = [2.0, 1.0, -0.5, 0.25, 0.6, 0.1, 0.2];
        for (kind, low, high) in [(0, 0.16, 0.64), (1, 0.0, 0.09), (2, 0.25, 0.34), (4, 0.3, 0.19)] {
            let curve = parametric(kind, values);
            assert!((curve.at(0.4) - low).abs() < 1e-9, "{kind}");
            assert!((curve.at(0.8) - high).abs() < 1e-9, "{kind}");
        }
        assert_eq!(parametric(1, [f64::NAN; 7]).at(0.5), 0.0);
    }

    #[test]
    fn grids_between_points() {
        // The sum of the inputs is exact everywhere.
        let values = (0..16).map(|i: u32| [(i & 1) + (i >> 1 & 1) + (i >> 2 & 1) + (i >> 3 & 1)]).collect::<Vec<_>>();
        let grid = Grid::new(vec![2; 4], values.into_iter().map(|[v]| [v as f32]).collect()).unwrap();
        for v in [[0.1, 0.9, 0.3, 0.4], [1.0; 4], [0.0; 4], [0.5, 0.5, 0.5, 0.2]] {
            assert!((grid.at(&v)[0] - v.iter().sum::<f32>()).abs() < 1e-6);
        }
        assert!(Grid::new(vec![2, 1], vec![[0.0]; 2]).is_none());
        assert!(Grid::new(vec![2, 2], vec![[0.0]; 3]).is_none());
    }

    #[test]
    fn paper_and_black_of_a_print() {
        let profile = IccProfile::parse(CMYK).unwrap();
        let of = |intent, compensates, color: [f64; 4]| {
            bytes(Transform::new(&profile, intent, compensates).unwrap().srgb(&color))
        };
        let relative = RenderingIntent::RelativeColorimetric;
        assert!(of(relative, true, [0.0; 4]).iter().all(|v| *v >= 254));
        // The paper is not white, and all inks together are not black.
        let [r, g, b] = of(RenderingIntent::AbsoluteColorimetric, true, [0.0; 4]);
        assert!(r < 250 && g < 250 && b < 252, "{r} {g} {b}");
        let dark = |compensates| of(relative, compensates, [0.8, 0.7, 0.6, 0.95])[1];
        assert!(dark(true) < dark(false), "{} {}", dark(true), dark(false));
    }

    #[test]
    fn many_colors_are_like_single_ones() {
        let profile = IccProfile::parse(CMYK).unwrap();
        let transform = Transform::new(&profile, RenderingIntent::Perceptual, true).unwrap();
        let fast = transform.fast().unwrap();
        for i in 0..6561u32 {
            let color = [i % 9, i / 9 % 9, i / 81 % 9, i / 729].map(|v| f64::from(v) / 8.3 + 0.01);
            let values = [0, 1, 2, 3].map(|c| transform.curve(c, color[c]));
            let (one, many) = (bytes(transform.srgb(&color)), fast.srgb(&values));
            assert!(one.iter().zip(many).all(|(a, b)| a.abs_diff(b) <= 1), "{color:?} {one:?} {many:?}");
        }
    }

    /// Light between two points is not linear in the values of sRGB.
    #[test]
    fn tables_that_need_the_exact_way() {
        let corners = (0..8u8).map(|i| [i >> 2, i >> 1 & 1, i & 1].map(|v| f32::from(v) * 0.45)).collect();
        let stages = vec![Stage::ToThree(Grid::new(vec![2; 3], corners).unwrap())];
        let mut transform = Transform {
            model: Model::Table(Table { stages, encoding: Encoding::Xyz }),
            is_lab: false,
            scale: [1.0; 3],
            add: [0.0; 3],
            fast: OnceLock::new(),
        };
        assert!(transform.fast().is_none());
        transform.model = Model::read(&IccProfile::parse(CMYK).unwrap(), RenderingIntent::Perceptual).unwrap();
        transform.fast = OnceLock::new();
        assert!(transform.fast().is_some());
    }

    #[test]
    fn gray_profiles() {
        let profile = IccProfile::gray("x", ToneCurve::Gamma(1.0)).unwrap();
        let transform = Transform::new(&profile, RenderingIntent::RelativeColorimetric, true).unwrap();
        assert_eq!(bytes(transform.srgb(&[0.215_861])), [128; 3]);
        assert!(transform.fast().is_none());
    }

    #[test]
    fn damaged_profiles_do_not_panic() {
        let intents = [RenderingIntent::Perceptual, RenderingIntent::AbsoluteColorimetric];
        let mut seed = 1u64;
        for _ in 0..3000 {
            let mut data = if seed & 64 == 0 { CMYK.to_vec() } else { IccProfile::srgb().unwrap().data().to_vec() };
            for _ in 0..3 {
                seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
                // Most of the structure is at the beginning.
                let at = (seed >> 33) as usize % if seed & 1 == 0 { 400 } else { data.len() };
                data[at] = (seed >> 24) as u8;
            }
            if let Ok(profile) = IccProfile::parse(data) {
                for transform in intents.iter().filter_map(|&i| Transform::new(&profile, i, true)) {
                    transform.srgb(&[0.5, 0.2, 1.0, 0.0]);
                }
            }
        }
    }
}
