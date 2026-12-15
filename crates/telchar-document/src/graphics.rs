//! Graphics state parameter dictionaries (ISO 32000-2 8.4.5), functions
//! (7.10.3, 7.10.4), axial and radial shadings (8.7.4.5.3, 8.7.4.5.4),
//! shading patterns (8.7.4) and form XObjects (8.10).

use crate::builder::Resources;
use crate::content::{ContentBuilder, LineCap, LineJoin};
use crate::geometry::{Matrix, Rect, number};
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, Result, Stream};

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

fn numbers(v: &[f64]) -> Object {
    Object::Array(v.iter().map(|&x| number(x)).collect())
}

/// Blend modes (11.3.5, Tables 134 and 135).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    /// The blend mode name. (`Compatible` is deprecated in PDF 2.0 and not offered.)
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Multiply => "Multiply",
            Self::Screen => "Screen",
            Self::Overlay => "Overlay",
            Self::Darken => "Darken",
            Self::Lighten => "Lighten",
            Self::ColorDodge => "ColorDodge",
            Self::ColorBurn => "ColorBurn",
            Self::HardLight => "HardLight",
            Self::SoftLight => "SoftLight",
            Self::Difference => "Difference",
            Self::Exclusion => "Exclusion",
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Color => "Color",
            Self::Luminosity => "Luminosity",
        }
    }
}

/// Rendering intents (8.6.5.8, Table 69).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum RenderingIntent {
    AbsoluteColorimetric,
    RelativeColorimetric,
    Saturation,
    Perceptual,
}

impl RenderingIntent {
    fn name(self) -> &'static str {
        match self {
            Self::AbsoluteColorimetric => "AbsoluteColorimetric",
            Self::RelativeColorimetric => "RelativeColorimetric",
            Self::Saturation => "Saturation",
            Self::Perceptual => "Perceptual",
        }
    }
}

/// A graphics state parameter dictionary (Table 57). Unset fields are omitted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtGState {
    /// `LW`
    pub line_width: Option<f64>,
    /// `LC`
    pub line_cap: Option<LineCap>,
    /// `LJ`
    pub line_join: Option<LineJoin>,
    /// `ML`
    pub miter_limit: Option<f64>,
    /// `D`: dash array and phase.
    pub dash: Option<(Vec<f64>, f64)>,
    /// `RI`
    pub rendering_intent: Option<RenderingIntent>,
    /// `OP` (stroking overprint).
    pub overprint_stroke: Option<bool>,
    /// `op` (non-stroking overprint).
    pub overprint_fill: Option<bool>,
    /// `OPM` (0 or 1).
    pub overprint_mode: Option<u8>,
    /// `FL`
    pub flatness: Option<f64>,
    /// `SM`
    pub smoothness: Option<f64>,
    /// `SA`
    pub stroke_adjustment: Option<bool>,
    /// `BM`
    pub blend_mode: Option<BlendMode>,
    /// `CA`: stroking alpha 0.0-1.0.
    pub stroke_alpha: Option<f64>,
    /// `ca`: non-stroking alpha 0.0-1.0.
    pub fill_alpha: Option<f64>,
    /// `AIS`
    pub alpha_is_shape: Option<bool>,
    /// `TK`
    pub text_knockout: Option<bool>,
}

impl ExtGState {
    /// The dictionary, validating ranges.
    pub fn to_dictionary(&self) -> Result<Dictionary> {
        let mut d = Dictionary::new().with("Type", Object::name("ExtGState"));
        let unit = |v: f64, what: &str| {
            if (0.0..=1.0).contains(&v) { Ok(number(v)) } else { Err(bad(format!("{what} shall be 0.0 to 1.0"))) }
        };
        if let Some(v) = self.line_width {
            if v < 0.0 || !v.is_finite() {
                return Err(bad("LW shall be a non-negative number"));
            }
            d.set("LW", number(v));
        }
        if let Some(v) = self.line_cap {
            d.set("LC", v as i64);
        }
        if let Some(v) = self.line_join {
            d.set("LJ", v as i64);
        }
        if let Some(v) = self.miter_limit {
            if v < 1.0 {
                return Err(bad("ML shall be at least 1"));
            }
            d.set("ML", number(v));
        }
        if let Some((array, phase)) = &self.dash {
            if array.iter().any(|&x| x < 0.0) {
                return Err(bad("dash lengths shall be non-negative"));
            }
            d.set("D", Object::Array(vec![numbers(array), number(*phase)]));
        }
        if let Some(v) = self.rendering_intent {
            d.set("RI", Object::name(v.name()));
        }
        if let Some(v) = self.overprint_stroke {
            d.set("OP", v);
        }
        if let Some(v) = self.overprint_fill {
            d.set("op", v);
        }
        if let Some(v) = self.overprint_mode {
            if v > 1 {
                return Err(bad("OPM shall be 0 or 1"));
            }
            d.set("OPM", i64::from(v));
        }
        if let Some(v) = self.flatness {
            if !(0.0..=100.0).contains(&v) {
                return Err(bad("flatness shall be 0 to 100 (10.7.2)"));
            }
            d.set("FL", number(v));
        }
        if let Some(v) = self.smoothness {
            d.set("SM", unit(v, "SM")?);
        }
        if let Some(v) = self.stroke_adjustment {
            d.set("SA", v);
        }
        if let Some(v) = self.blend_mode {
            d.set("BM", Object::name(v.name()));
        }
        if let Some(v) = self.stroke_alpha {
            d.set("CA", unit(v, "CA")?);
        }
        if let Some(v) = self.fill_alpha {
            d.set("ca", unit(v, "ca")?);
        }
        if let Some(v) = self.alpha_is_shape {
            d.set("AIS", v);
        }
        if let Some(v) = self.text_knockout {
            d.set("TK", v);
        }
        Ok(d)
    }
}

/// A 1-input function (7.10).
#[derive(Debug, Clone, PartialEq)]
pub enum Function {
    /// Type 2: `y = C0 + x^N (C1 - C0)` over `domain` (7.10.3).
    Exponential {
        /// Domain [t0, t1].
        domain: [f64; 2],
        /// Value at x = 0.
        c0: Vec<f64>,
        /// Value at x = 1.
        c1: Vec<f64>,
        /// Exponent.
        n: f64,
    },
    /// Type 3: stitches functions over subdomains (7.10.4).
    Stitching {
        /// Domain [t0, t1].
        domain: [f64; 2],
        /// The k functions.
        functions: Vec<Function>,
        /// k - 1 increasing bounds inside the domain.
        bounds: Vec<f64>,
        /// 2k numbers mapping each subdomain to its function's domain.
        encode: Vec<f64>,
    },
}

impl Function {
    /// A linear gradient from `from` to `to` over [0, 1].
    #[must_use]
    pub fn linear(from: &[f64], to: &[f64]) -> Self {
        Self::Exponential { domain: [0.0, 1.0], c0: from.to_vec(), c1: to.to_vec(), n: 1.0 }
    }

    /// A multi-stop gradient: `stops` are (position, colour) with positions
    /// increasing from 0.0 to 1.0.
    pub fn gradient(stops: &[(f64, Vec<f64>)]) -> Result<Self> {
        if stops.len() < 2 || stops[0].0 != 0.0 || stops[stops.len() - 1].0 != 1.0 {
            return Err(bad("a gradient needs at least two stops from 0.0 to 1.0"));
        }
        if stops.len() == 2 {
            return Ok(Self::linear(&stops[0].1, &stops[1].1));
        }
        let functions = stops.windows(2).map(|w| Self::linear(&w[0].1, &w[1].1)).collect();
        let bounds = stops[1..stops.len() - 1].iter().map(|s| s.0).collect();
        let encode = (0..stops.len() - 1).flat_map(|_| [0.0, 1.0]).collect();
        let f = Self::Stitching { domain: [0.0, 1.0], functions, bounds, encode };
        f.validate()?;
        Ok(f)
    }

    /// Number of output values.
    #[must_use]
    pub fn outputs(&self) -> usize {
        match self {
            Self::Exponential { c0, .. } => c0.len(),
            Self::Stitching { functions, .. } => functions.first().map_or(0, Self::outputs),
        }
    }

    /// Checks the constraints of Tables 38, 40 and 41.
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Exponential { domain, c0, c1, n } => {
                if domain[0] > domain[1] {
                    return Err(bad("Domain shall be increasing (Table 38)"));
                }
                if c0.len() != c1.len() || c0.is_empty() {
                    return Err(bad("C0 and C1 shall have the same, non-zero length (Table 40)"));
                }
                if n.fract() != 0.0 && domain[0] < 0.0 {
                    return Err(bad("a non-integer N requires a non-negative domain (7.10.3)"));
                }
                if *n < 0.0 && domain[0] <= 0.0 && domain[1] >= 0.0 {
                    return Err(bad("a negative N requires a domain excluding 0 (7.10.3)"));
                }
                Ok(())
            }
            Self::Stitching { domain, functions, bounds, encode } => {
                let k = functions.len();
                if k == 0 || bounds.len() != k - 1 || encode.len() != 2 * k {
                    return Err(bad("Stitching needs k functions, k - 1 bounds and 2k encode values (Table 41)"));
                }
                if domain[0] > domain[1] || (k > 1 && domain[0] == domain[1]) {
                    return Err(bad("Domain0 shall be less than Domain1 (7.10.4)"));
                }
                let mut last = domain[0];
                for &b in bounds {
                    if b < last || b > domain[1] {
                        return Err(bad("Bounds shall increase within the domain (7.10.4)"));
                    }
                    last = b;
                }
                let outputs = functions[0].outputs();
                for f in functions {
                    f.validate()?;
                    if f.outputs() != outputs {
                        return Err(bad("stitched functions shall have the same output dimension"));
                    }
                }
                Ok(())
            }
        }
    }

    /// Evaluates the function at `x` (inputs are clipped to the domain).
    #[must_use]
    pub fn eval(&self, x: f64) -> Vec<f64> {
        match self {
            Self::Exponential { domain, c0, c1, n } => {
                let x = x.clamp(domain[0], domain[1]);
                c0.iter().zip(c1).map(|(a, b)| a + x.powf(*n) * (b - a)).collect()
            }
            Self::Stitching { domain, functions, bounds, encode } => {
                let x = x.clamp(domain[0], domain[1]);
                let i = bounds.iter().position(|&b| x < b).unwrap_or(bounds.len());
                let lo = if i == 0 { domain[0] } else { bounds[i - 1] };
                let hi = if i == bounds.len() { domain[1] } else { bounds[i] };
                let (e0, e1) = (encode[2 * i], encode[2 * i + 1]);
                let t = if hi == lo { e0 } else { e0 + (x - lo) * (e1 - e0) / (hi - lo) };
                functions[i].eval(t)
            }
        }
    }

    /// The function dictionary.
    pub fn to_object(&self) -> Result<Object> {
        self.validate()?;
        Ok(Object::Dictionary(match self {
            Self::Exponential { domain, c0, c1, n } => Dictionary::new()
                .with("FunctionType", 2)
                .with("Domain", numbers(domain))
                .with("C0", numbers(c0))
                .with("C1", numbers(c1))
                .with("N", number(*n)),
            Self::Stitching { domain, functions, bounds, encode } => Dictionary::new()
                .with("FunctionType", 3)
                .with("Domain", numbers(domain))
                .with("Functions", Object::Array(functions.iter().map(Self::to_object).collect::<Result<_>>()?))
                .with("Bounds", numbers(bounds))
                .with("Encode", numbers(encode)),
        }))
    }
}

/// Device colour spaces usable by shadings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceColorSpace {
    /// DeviceGray
    Gray,
    /// DeviceRGB
    Rgb,
    /// DeviceCMYK
    Cmyk,
}

impl DeviceColorSpace {
    fn components(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Gray => "DeviceGray",
            Self::Rgb => "DeviceRGB",
            Self::Cmyk => "DeviceCMYK",
        }
    }
}

/// An axial (Type 2) or radial (Type 3) shading.
#[derive(Debug, Clone, PartialEq)]
pub struct Shading {
    /// Colour space.
    pub color_space: DeviceColorSpace,
    /// `[x0 y0 x1 y1]` (axial) or `[x0 y0 r0 x1 y1 r1]` (radial).
    pub coords: Vec<f64>,
    /// The colour function (1 input, one output per component).
    pub function: Function,
    /// Whether to extend beyond the start and end.
    pub extend: [bool; 2],
}

impl Shading {
    /// An axial shading from (x0, y0) to (x1, y1) (8.7.4.5.3).
    #[must_use]
    pub fn axial(color_space: DeviceColorSpace, from: (f64, f64), to: (f64, f64), function: Function) -> Self {
        Self { color_space, coords: vec![from.0, from.1, to.0, to.1], function, extend: [true, true] }
    }

    /// A radial shading between two circles (8.7.4.5.4).
    #[must_use]
    pub fn radial(
        color_space: DeviceColorSpace,
        start: (f64, f64, f64),
        end: (f64, f64, f64),
        function: Function,
    ) -> Self {
        Self {
            color_space,
            coords: vec![start.0, start.1, start.2, end.0, end.1, end.2],
            function,
            extend: [true, true],
        }
    }

    /// The shading dictionary (Tables 77, 79, 80).
    pub fn to_dictionary(&self) -> Result<Dictionary> {
        let shading_type = match self.coords.len() {
            4 => 2,
            6 => 3,
            _ => return Err(bad("Coords shall have 4 (axial) or 6 (radial) numbers")),
        };
        if shading_type == 3 && (self.coords[2] < 0.0 || self.coords[5] < 0.0) {
            return Err(bad("radial shading radii shall be non-negative (Table 80)"));
        }
        if self.function.outputs() != self.color_space.components() {
            return Err(bad("the shading function shall return one value per colour component"));
        }
        Ok(Dictionary::new()
            .with("ShadingType", shading_type)
            .with("ColorSpace", Object::name(self.color_space.name()))
            .with("Coords", numbers(&self.coords))
            .with("Function", self.function.to_object()?)
            .with("Extend", Object::Array(vec![self.extend[0].into(), self.extend[1].into()])))
    }

    /// A shading pattern dictionary (PatternType 2, Table 76) for this shading.
    pub fn pattern(&self, matrix: Option<Matrix>) -> Result<Dictionary> {
        let mut d = Dictionary::new()
            .with("Type", Object::name("Pattern"))
            .with("PatternType", 2)
            .with("Shading", self.to_dictionary()?);
        if let Some(m) = matrix {
            d.set("Matrix", numbers(&m.to_array()));
        }
        Ok(d)
    }
}

/// A form XObject under construction (8.10).
#[derive(Debug, Clone)]
pub struct FormBuilder {
    bbox: Rect,
    matrix: Option<Matrix>,
    resources: Resources,
    content: ContentBuilder,
}

impl FormBuilder {
    /// A form with bounding box `bbox` in form space.
    #[must_use]
    pub fn new(bbox: Rect) -> Self {
        Self { bbox, matrix: None, resources: Resources::default(), content: ContentBuilder::new() }
    }

    /// Sets the form matrix (form space to user space).
    pub fn set_matrix(&mut self, matrix: Matrix) -> &mut Self {
        self.matrix = Some(matrix);
        self
    }

    /// The form's content stream.
    pub fn content(&mut self) -> &mut ContentBuilder {
        &mut self.content
    }

    /// The form's own resources (an independent form XObject, 8.10.1).
    pub fn resources(&mut self) -> &mut Resources {
        &mut self.resources
    }

    /// Finishes the form: dictionary entries of Table 93 and content.
    pub(crate) fn finish(self) -> Result<(Dictionary, Vec<u8>)> {
        if !self.bbox.is_finite() {
            return Err(bad("BBox shall be finite"));
        }
        let mut d = Dictionary::new()
            .with("Type", Object::name("XObject"))
            .with("Subtype", Object::name("Form"))
            .with("BBox", self.bbox.to_object())
            .with("Resources", self.resources.to_dictionary());
        if let Some(m) = self.matrix {
            d.set("Matrix", numbers(&m.to_array()));
        }
        Ok((d, self.content.finish()?))
    }
}

impl ContentBuilder {
    /// `sh`: paints a shading resource over the current clipping area (8.7.4.2).
    pub fn shade(&mut self, shading: &Name) -> &mut Self {
        if self.in_path() {
            self.fail("sh is not allowed inside a path object");
            return self;
        }
        self.name(shading);
        self.raw(b" sh\n");
        self
    }

    /// Selects a pattern for non-stroking operations: `/Pattern cs /P scn` (8.7.3).
    pub fn fill_pattern(&mut self, pattern: &Name) -> &mut Self {
        self.raw(b"/Pattern cs ");
        self.name(pattern);
        self.raw(b" scn\n");
        self
    }

    /// Selects a pattern for stroking operations: `/Pattern CS /P SCN`.
    pub fn stroke_pattern(&mut self, pattern: &Name) -> &mut Self {
        self.raw(b"/Pattern CS ");
        self.name(pattern);
        self.raw(b" SCN\n");
        self
    }
}

pub(crate) fn form_stream(dict: Dictionary, data: Vec<u8>, compress: bool) -> Stream {
    if compress { telchar_filters::flate_stream(dict, &data) } else { Stream::new(dict, data) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponential_function_7_10_3() {
        let f = Function::linear(&[0.0, 0.5], &[1.0, 0.5]);
        assert_eq!(f.eval(0.25), vec![0.25, 0.5]);
        assert_eq!(f.eval(2.0), vec![1.0, 0.5], "clipped to the domain");
        let sq = Function::Exponential { domain: [0.0, 1.0], c0: vec![0.0], c1: vec![1.0], n: 2.0 };
        assert_eq!(sq.eval(0.5), vec![0.25]);
        assert!(
            Function::Exponential { domain: [-1.0, 1.0], c0: vec![0.0], c1: vec![1.0], n: 0.5 }.validate().is_err()
        );
        assert!(
            Function::Exponential { domain: [-1.0, 1.0], c0: vec![0.0], c1: vec![1.0], n: -1.0 }.validate().is_err()
        );
        assert!(
            Function::Exponential { domain: [0.0, 1.0], c0: vec![0.0], c1: vec![1.0, 2.0], n: 1.0 }.validate().is_err()
        );
    }

    #[test]
    fn stitching_function_7_10_4() {
        let f = Function::gradient(&[(0.0, vec![1.0]), (0.5, vec![0.0]), (1.0, vec![1.0])]).unwrap();
        assert_eq!(f.eval(0.0), vec![1.0]);
        assert_eq!(f.eval(0.25), vec![0.5]);
        assert_eq!(f.eval(0.5), vec![0.0]);
        assert_eq!(f.eval(0.75), vec![0.5]);
        assert!(Function::gradient(&[(0.0, vec![1.0])]).is_err());
        assert!(Function::gradient(&[(0.0, vec![1.0]), (0.7, vec![0.0]), (0.6, vec![0.0]), (1.0, vec![1.0])]).is_err());
        let Object::Dictionary(d) = f.to_object().unwrap() else { panic!() };
        assert_eq!(d.get_integer("FunctionType"), Some(3));
        assert_eq!(d.get_array("Bounds").unwrap().len(), 1);
        assert_eq!(d.get_array("Encode").unwrap().len(), 4);
    }

    #[test]
    fn ext_gstate_validation() {
        let g = ExtGState { fill_alpha: Some(0.5), blend_mode: Some(BlendMode::Multiply), ..ExtGState::default() };
        let d = g.to_dictionary().unwrap();
        assert_eq!(d.get_name("BM").unwrap(), "Multiply");
        assert_eq!(d.get("ca"), Some(&Object::Real(0.5)));
        assert!(ExtGState { fill_alpha: Some(1.5), ..ExtGState::default() }.to_dictionary().is_err());
        assert!(ExtGState { miter_limit: Some(0.5), ..ExtGState::default() }.to_dictionary().is_err());
        assert!(ExtGState { overprint_mode: Some(2), ..ExtGState::default() }.to_dictionary().is_err());
    }

    #[test]
    fn shading_dictionaries() {
        let s = Shading::axial(
            DeviceColorSpace::Rgb,
            (0.0, 0.0),
            (100.0, 0.0),
            Function::linear(&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]),
        );
        assert_eq!(s.to_dictionary().unwrap().get_integer("ShadingType"), Some(2));
        let r = Shading::radial(
            DeviceColorSpace::Gray,
            (0.0, 0.0, 0.0),
            (0.0, 0.0, 50.0),
            Function::linear(&[0.0], &[1.0]),
        );
        assert_eq!(r.to_dictionary().unwrap().get_integer("ShadingType"), Some(3));
        let wrong = Shading::axial(DeviceColorSpace::Cmyk, (0.0, 0.0), (1.0, 0.0), Function::linear(&[0.0], &[1.0]));
        assert!(wrong.to_dictionary().is_err(), "1 output for 4 components");
        let neg = Shading::radial(
            DeviceColorSpace::Gray,
            (0.0, 0.0, -1.0),
            (0.0, 0.0, 5.0),
            Function::linear(&[0.0], &[1.0]),
        );
        assert!(neg.to_dictionary().is_err());
        assert_eq!(s.pattern(None).unwrap().get_integer("PatternType"), Some(2));
    }
}
