//! Function objects (ISO 32000-2 7.10): sampled (Type 0), exponential
//! interpolation (Type 2), stitching (Type 3) and PostScript calculator
//! (Type 4) functions, with evaluation.

use crate::builder::DocumentBuilder;
use crate::calculator::Calculator;
use crate::geometry::{is_increasing, number, numbers};
use telchar_syntax::{Dictionary, Error, ErrorKind, Object, Result};

/// Largest number of sample values accepted in a Type 0 function.
pub const MAX_SAMPLES: usize = 1 << 26;

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// `Interpolate` of 7.10.1; an empty source interval maps to `y0`.
fn interpolate(x: f64, [x0, x1]: [f64; 2], [y0, y1]: [f64; 2]) -> f64 {
    if x0 == x1 { y0 } else { y0 + (x - x0) * (y1 - y0) / (x1 - x0) }
}

fn pairs(v: &[[f64; 2]]) -> Object {
    numbers(v.as_flattened())
}

fn clip(values: &mut [f64], range: &[[f64; 2]]) {
    for (v, r) in values.iter_mut().zip(range) {
        *v = v.clamp(r[0], r[1]);
    }
}

fn check_intervals(v: &[[f64; 2]], what: &str) -> Result<()> {
    if v.is_empty() || !v.iter().all(is_increasing) {
        return Err(bad(format!("{what} needs increasing finite intervals (Table 38)")));
    }
    Ok(())
}

/// The table of a Type 0 function (Table 39).
#[derive(Debug, Clone, PartialEq)]
pub struct Sampled {
    domain: Vec<[f64; 2]>,
    range: Vec<[f64; 2]>,
    size: Vec<usize>,
    bits: u8,
    encode: Vec<[f64; 2]>,
    decode: Vec<[f64; 2]>,
    samples: Vec<u32>,
}

impl Sampled {
    /// A table of sample values. `size` gives the samples per input, the
    /// first input varies fastest, and each sample has one `bits`-bit value
    /// per output.
    pub fn new(
        domain: Vec<[f64; 2]>,
        range: Vec<[f64; 2]>,
        size: Vec<usize>,
        bits: u8,
        samples: Vec<u32>,
    ) -> Result<Self> {
        check_intervals(&domain, "Domain")?;
        check_intervals(&range, "Range")?;
        if !matches!(bits, 1 | 2 | 4 | 8 | 12 | 16 | 24 | 32) {
            return Err(bad("BitsPerSample shall be 1, 2, 4, 8, 12, 16, 24 or 32 (Table 39)"));
        }
        if size.len() != domain.len() || size.contains(&0) {
            return Err(bad("Size needs one positive integer per input (Table 39)"));
        }
        let count = sample_count(&size, range.len())?;
        if samples.len() != count {
            return Err(bad(format!("{} sample values given, {count} needed (7.10.2)", samples.len())));
        }
        if samples.iter().any(|&s| u64::from(s) >> bits != 0) {
            return Err(bad(format!("a sample value does not fit {bits} bits")));
        }
        let encode = size.iter().map(|&s| [0.0, (s - 1) as f64]).collect();
        Ok(Self { decode: range.clone(), domain, range, size, bits, encode, samples })
    }

    /// Samples `f` on a regular grid over the domain. Results are clipped to
    /// the range.
    pub fn from_fn(
        domain: Vec<[f64; 2]>,
        range: Vec<[f64; 2]>,
        size: Vec<usize>,
        bits: u8,
        mut f: impl FnMut(&[f64]) -> Vec<f64>,
    ) -> Result<Self> {
        check_intervals(&domain, "Domain")?;
        check_intervals(&range, "Range")?;
        if size.len() != domain.len() || size.contains(&0) || !(1..=32).contains(&bits) {
            return Err(bad("Size needs one positive integer per input (Table 39)"));
        }
        let max = max_sample(bits);
        let total = sample_count(&size, range.len())?;
        let mut samples = Vec::with_capacity(total);
        let mut index = vec![0usize; size.len()];
        while samples.len() < total {
            let input: Vec<f64> = index
                .iter()
                .zip(&size)
                .zip(&domain)
                .map(|((&i, &s), &d)| interpolate(i as f64, [0.0, (s - 1) as f64], d))
                .collect();
            let output = f(&input);
            if output.len() != range.len() || output.iter().any(|v| !v.is_finite()) {
                return Err(bad("the sampled function shall return one finite value per Range interval"));
            }
            for (v, r) in output.iter().zip(&range) {
                samples.push((interpolate(v.clamp(r[0], r[1]), *r, [0.0, max])).round() as u32);
            }
            // Odometer: the first input varies fastest.
            for (i, s) in index.iter_mut().zip(&size) {
                *i += 1;
                if *i < *s {
                    break;
                }
                *i = 0;
            }
        }
        Self::new(domain, range, size, bits, samples)
    }

    /// Replaces the default `Encode` array (one interval per input).
    pub fn with_encode(mut self, encode: Vec<[f64; 2]>) -> Result<Self> {
        if encode.len() != self.domain.len() || !encode.as_flattened().iter().all(|v| v.is_finite()) {
            return Err(bad("Encode needs two finite numbers per input (Table 39)"));
        }
        self.encode = encode;
        Ok(self)
    }

    /// Replaces the default `Decode` array (one interval per output), for
    /// example to represent a value exactly (7.10.2, NOTE 3).
    pub fn with_decode(mut self, decode: Vec<[f64; 2]>) -> Result<Self> {
        if decode.len() != self.range.len() || !decode.as_flattened().iter().all(|v| v.is_finite()) {
            return Err(bad("Decode needs two finite numbers per output (Table 39)"));
        }
        self.decode = decode;
        Ok(self)
    }

    /// The samples as a continuous bit stream, high-order bits first.
    fn data(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.samples.len() * usize::from(self.bits) / 8 + 1);
        let (mut acc, mut held) = (0u64, 0u32);
        for &s in &self.samples {
            acc = (acc << self.bits) | u64::from(s);
            held += u32::from(self.bits);
            while held >= 8 {
                held -= 8;
                out.push((acc >> held) as u8);
            }
        }
        if held > 0 {
            out.push((acc << (8 - held)) as u8);
        }
        out
    }

    /// Multilinear interpolation between the surrounding samples.
    fn eval(&self, x: &[f64]) -> Vec<f64> {
        let n = self.range.len();
        // Corners of the surrounding cell: (index of the sample, weight).
        let mut corners = vec![(0usize, 1.0f64)];
        let mut stride = 1usize;
        for (i, &v) in x.iter().enumerate() {
            let last = (self.size[i] - 1) as f64;
            let e = interpolate(v.clamp(self.domain[i][0], self.domain[i][1]), self.domain[i], self.encode[i])
                .clamp(0.0, last);
            let (low, t) = (e.floor() as usize, e.fract());
            let mut next = Vec::with_capacity(corners.len() * 2);
            for &(at, w) in &corners {
                next.push((at + low * stride, w * (1.0 - t)));
                if t > 0.0 {
                    next.push((at + (low + 1) * stride, w * t));
                }
            }
            corners = next;
            stride *= self.size[i];
        }
        let max = max_sample(self.bits);
        let mut out: Vec<f64> = (0..n)
            .map(|j| {
                let r: f64 = corners.iter().map(|&(at, w)| w * f64::from(self.samples[at * n + j])).sum();
                interpolate(r, [0.0, max], self.decode[j])
            })
            .collect();
        clip(&mut out, &self.range);
        out
    }
}

fn max_sample(bits: u8) -> f64 {
    ((1u64 << bits) - 1) as f64
}

fn sample_count(size: &[usize], outputs: usize) -> Result<usize> {
    size.iter()
        .try_fold(outputs, |n, &s| n.checked_mul(s))
        .filter(|&n| n <= MAX_SAMPLES)
        .ok_or_else(|| bad("the sample table is too large"))
}

/// A function object (7.10).
#[derive(Debug, Clone, PartialEq)]
pub enum Function {
    /// Type 0: interpolates in a table of samples (7.10.2).
    Sampled(Sampled),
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
    /// Type 4: a PostScript calculator program (7.10.5).
    Calculator {
        /// One interval per input.
        domain: Vec<[f64; 2]>,
        /// One interval per output.
        range: Vec<[f64; 2]>,
        /// The program.
        program: Calculator,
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

    /// A calculator function from its program text.
    pub fn calculator(domain: &[[f64; 2]], range: &[[f64; 2]], source: &str) -> Result<Self> {
        let f =
            Self::Calculator { domain: domain.to_vec(), range: range.to_vec(), program: Calculator::parse(source)? };
        f.validate()?;
        Ok(f)
    }

    /// The domain: one interval per input value.
    #[must_use]
    pub fn domain(&self) -> Vec<[f64; 2]> {
        match self {
            Self::Sampled(s) => s.domain.clone(),
            Self::Exponential { domain, .. } | Self::Stitching { domain, .. } => vec![*domain],
            Self::Calculator { domain, .. } => domain.clone(),
        }
    }

    /// Number of output values.
    #[must_use]
    pub fn outputs(&self) -> usize {
        match self {
            Self::Sampled(s) => s.range.len(),
            Self::Exponential { c0, .. } => c0.len(),
            Self::Stitching { functions, .. } => functions.first().map_or(0, Self::outputs),
            Self::Calculator { range, .. } => range.len(),
        }
    }

    /// Checks the constraints of Tables 38 to 41 and 7.10.5.3. Calculator
    /// programs are run at the corners and the centre of their domain.
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Sampled(_) => Ok(()), // checked on construction
            Self::Exponential { domain, c0, c1, n } => {
                if !is_increasing(domain) {
                    return Err(bad("Domain shall be increasing (Table 38)"));
                }
                if c0.len() != c1.len() || c0.is_empty() {
                    return Err(bad("C0 and C1 shall have the same, non-zero length (Table 40)"));
                }
                if !n.is_finite() || c0.iter().chain(c1).any(|v| !v.is_finite()) {
                    return Err(bad("C0, C1 and N shall be finite numbers (Table 40)"));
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
                if !is_increasing(domain) || (k > 1 && domain[0] == domain[1]) {
                    return Err(bad("Domain0 shall be less than Domain1 (7.10.4)"));
                }
                if encode.iter().any(|v| !v.is_finite()) {
                    return Err(bad("Encode shall contain finite numbers (Table 41)"));
                }
                let mut last = domain[0];
                for &b in bounds {
                    if !(last..=domain[1]).contains(&b) {
                        return Err(bad("Bounds shall increase within the domain (7.10.4)"));
                    }
                    last = b;
                }
                let outputs = functions[0].outputs();
                for f in functions {
                    f.validate()?;
                    if f.domain().len() != 1 {
                        return Err(bad("stitched functions shall have one input (Table 41)"));
                    }
                    if f.outputs() != outputs {
                        return Err(bad("stitched functions shall have the same output dimension"));
                    }
                }
                Ok(())
            }
            Self::Calculator { domain, range, .. } => {
                check_intervals(domain, "Domain")?;
                check_intervals(range, "Range")?;
                let centre: Vec<f64> = domain.iter().map(|d| f64::midpoint(d[0], d[1])).collect();
                self.eval(&centre)?;
                // All corners up to six inputs, otherwise the two extremes.
                let m = domain.len();
                let corners = if m <= 6 { (0..1u64 << m).collect() } else { vec![0, u64::MAX] };
                for mask in corners {
                    let corner: Vec<f64> =
                        domain.iter().enumerate().map(|(i, d)| d[usize::from(mask >> (i % 64) & 1 == 1)]).collect();
                    self.eval(&corner)?;
                }
                Ok(())
            }
        }
    }

    /// Evaluates the function. Inputs are clipped to the domain, outputs to
    /// the range. Fails if the number of inputs is wrong or a calculator
    /// program raises an error.
    pub fn eval(&self, x: &[f64]) -> Result<Vec<f64>> {
        let inputs = self.domain().len();
        if x.len() != inputs || x.iter().any(|v| v.is_nan()) {
            return Err(bad(format!("the function takes {inputs} input values")));
        }
        Ok(match self {
            Self::Sampled(s) => s.eval(x),
            Self::Exponential { domain, c0, c1, n } => {
                let x = x[0].clamp(domain[0], domain[1]);
                c0.iter().zip(c1).map(|(a, b)| a + x.powf(*n) * (b - a)).collect()
            }
            Self::Stitching { domain, functions, bounds, encode } => {
                let x = x[0].clamp(domain[0], domain[1]);
                let i = bounds.iter().position(|&b| x < b).unwrap_or(bounds.len());
                let lo = if i == 0 { domain[0] } else { bounds[i - 1] };
                let hi = if i == bounds.len() { domain[1] } else { bounds[i] };
                return functions[i].eval(&[interpolate(x, [lo, hi], [encode[2 * i], encode[2 * i + 1]])]);
            }
            Self::Calculator { domain, range, program } => {
                let x: Vec<f64> = x.iter().zip(domain).map(|(v, d)| v.clamp(d[0], d[1])).collect();
                let mut out = program.run(&x)?;
                if out.len() != range.len() {
                    return Err(bad(format!(
                        "the calculator function leaves {} operands, Range needs {} (7.10.5.3)",
                        out.len(),
                        range.len()
                    )));
                }
                clip(&mut out, range);
                out
            }
        })
    }

    /// Writes the function: Types 2 and 3 as a dictionary, Types 0 and 4 as
    /// an indirect stream of `doc`.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder) -> Result<Object> {
        self.validate()?;
        Ok(match self {
            Self::Sampled(s) => {
                let mut d = Dictionary::new()
                    .with("FunctionType", 0)
                    .with("Domain", pairs(&s.domain))
                    .with("Range", pairs(&s.range))
                    .with("Size", Object::Array(s.size.iter().map(|&v| Object::from(v)).collect()))
                    .with("BitsPerSample", i64::from(s.bits));
                if s.encode.iter().zip(&s.size).any(|(e, &n)| *e != [0.0, (n - 1) as f64]) {
                    d.set("Encode", pairs(&s.encode));
                }
                if s.decode != s.range {
                    d.set("Decode", pairs(&s.decode));
                }
                doc.add_stream(d, &s.data()).into()
            }
            Self::Exponential { domain, c0, c1, n } => Dictionary::new()
                .with("FunctionType", 2)
                .with("Domain", numbers(domain))
                .with("C0", numbers(c0))
                .with("C1", numbers(c1))
                .with("N", number(*n))
                .into(),
            Self::Stitching { domain, functions, bounds, encode } => Dictionary::new()
                .with("FunctionType", 3)
                .with("Domain", numbers(domain))
                .with("Functions", Object::Array(functions.iter().map(|f| f.write(doc)).collect::<Result<_>>()?))
                .with("Bounds", numbers(bounds))
                .with("Encode", numbers(encode))
                .into(),
            Self::Calculator { domain, range, program } => {
                let d =
                    Dictionary::new().with("FunctionType", 4).with("Domain", pairs(domain)).with("Range", pairs(range));
                doc.add_stream(d, program.source().as_bytes()).into()
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponential_function_7_10_3() {
        let f = Function::linear(&[0.0, 0.5], &[1.0, 0.5]);
        assert_eq!(f.eval(&[0.25]).unwrap(), vec![0.25, 0.5]);
        assert_eq!(f.eval(&[2.0]).unwrap(), vec![1.0, 0.5], "clipped to the domain");
        assert!(f.eval(&[0.0, 0.0]).is_err() && f.eval(&[f64::NAN]).is_err());
        let e = |domain, c1: Vec<f64>, n| Function::Exponential { domain, c0: vec![0.0], c1, n };
        assert_eq!(e([0.0, 1.0], vec![1.0], 2.0).eval(&[0.5]).unwrap(), vec![0.25]);
        assert!(e([-1.0, 1.0], vec![1.0], 0.5).validate().is_err());
        assert!(e([-1.0, 1.0], vec![1.0], -1.0).validate().is_err());
        assert!(e([0.0, 1.0], vec![1.0, 2.0], 1.0).validate().is_err());
        assert!(e([0.0, 1.0], vec![f64::NAN], 1.0).validate().is_err());
        assert!(e([1.0, 0.0], vec![1.0], 1.0).validate().is_err());
    }

    #[test]
    fn stitching_function_7_10_4() {
        let f = Function::gradient(&[(0.0, vec![1.0]), (0.5, vec![0.0]), (1.0, vec![1.0])]).unwrap();
        for (x, y) in [(0.0, 1.0), (0.25, 0.5), (0.5, 0.0), (0.75, 0.5), (1.0, 1.0)] {
            assert_eq!(f.eval(&[x]).unwrap(), vec![y]);
        }
        assert!(Function::gradient(&[(0.0, vec![1.0])]).is_err());
        assert!(Function::gradient(&[(0.0, vec![1.0]), (0.7, vec![0.0]), (0.6, vec![0.0]), (1.0, vec![1.0])]).is_err());
        let two_inputs = Function::calculator(&[[0.0, 1.0]; 2], &[[0.0, 1.0]], "{mul}").unwrap();
        let wrong = Function::Stitching {
            domain: [0.0, 1.0],
            functions: vec![two_inputs],
            bounds: vec![],
            encode: vec![0.0, 1.0],
        };
        assert!(wrong.validate().is_err(), "stitched functions take one input");
    }

    #[test]
    fn sampled_function_layout_7_10_2() {
        // EXAMPLE 2: 21 x 31 samples of 4 bits occupy 326 bytes.
        let s = Sampled::from_fn(vec![[-1.0, 1.0]; 2], vec![[-1.0, 1.0]], vec![21, 31], 4, |x| vec![x[0]]).unwrap();
        assert_eq!(s.data().len(), 326);
        // First input fastest: the first byte holds f(-1.0, -1) and f(-0.9, -1).
        assert_eq!(s.data()[0], 0x01);
        // 12-bit values without padding, high-order bits first.
        let s = Sampled::new(vec![[0.0, 1.0]], vec![[0.0, 1.0]], vec![3], 12, vec![0xABC, 0xDEF, 0x123]).unwrap();
        assert_eq!(s.data(), [0xAB, 0xCD, 0xEF, 0x12, 0x30]);
        let s = Sampled::new(vec![[0.0, 1.0]], vec![[0.0, 1.0]], vec![2], 32, vec![u32::MAX, 1]).unwrap();
        assert_eq!(s.data(), [255, 255, 255, 255, 0, 0, 0, 1]);
    }

    #[test]
    fn sampled_function_evaluation() {
        // Multilinear interpolation reproduces a bilinear function exactly
        // at the grid points and closely in between.
        let f = Function::Sampled(
            Sampled::from_fn(vec![[0.0, 2.0], [0.0, 1.0]], vec![[0.0, 2.0], [0.0, 1.0]], vec![3, 2], 16, |x| {
                vec![x[0] * x[1], x[1]]
            })
            .unwrap(),
        );
        for (x, want) in [([1.0, 1.0], [1.0, 1.0]), ([2.0, 0.5], [1.0, 0.5]), ([0.5, 0.5], [0.25, 0.5])] {
            let got = f.eval(&x).unwrap();
            assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-4), "{x:?}: {got:?}");
        }
        assert!((f.eval(&[9.0, 9.0]).unwrap()[0] - 2.0).abs() < 1e-9, "inputs are clipped");
        // EXAMPLE 3: Decode [-1 1.1429] lets sample 7 represent 0.0 exactly.
        let s = Sampled::new(vec![[0.0, 14.0]], vec![[-1.0, 1.0]], vec![15], 4, (0..15).collect())
            .unwrap()
            .with_decode(vec![[-1.0, -1.0 + 15.0 / 7.0]])
            .unwrap();
        let f = Function::Sampled(s);
        assert!(f.eval(&[7.0]).unwrap()[0].abs() < 1e-12);
        assert!((f.eval(&[14.0]).unwrap()[0] - 1.0).abs() < 1e-12);
        // A reversed Encode array reads the table backwards.
        let s = Sampled::new(vec![[0.0, 1.0]], vec![[0.0, 1.0]], vec![2], 8, vec![0, 255]).unwrap();
        let f = Function::Sampled(s.with_encode(vec![[1.0, 0.0]]).unwrap());
        assert_eq!(f.eval(&[0.25]).unwrap(), vec![0.75]);
        // Size 1 maps every input to the single value.
        let one = Sampled::new(vec![[0.0, 1.0]], vec![[0.0, 1.0]], vec![1], 1, vec![1]).unwrap();
        assert_eq!(Function::Sampled(one).eval(&[0.3]).unwrap(), vec![1.0]);
    }

    #[test]
    fn sampled_function_errors() {
        let unit = || vec![[0.0, 1.0]];
        assert!(Sampled::new(unit(), unit(), vec![2], 3, vec![0, 1]).is_err(), "bits");
        assert!(Sampled::new(unit(), unit(), vec![2], 8, vec![0]).is_err(), "too few samples");
        assert!(Sampled::new(unit(), unit(), vec![2], 8, vec![0, 256]).is_err(), "sample too large");
        assert!(Sampled::new(unit(), unit(), vec![0], 8, vec![]).is_err(), "empty");
        assert!(Sampled::new(unit(), unit(), vec![2, 2], 8, vec![0; 4]).is_err(), "Size length");
        assert!(Sampled::new(vec![[1.0, 0.0]], unit(), vec![2], 8, vec![0, 1]).is_err(), "Domain order");
        assert!(Sampled::new(unit(), vec![], vec![2], 8, vec![]).is_err(), "Range is required");
        assert!(Sampled::new(unit(), unit(), vec![usize::MAX], 8, vec![]).is_err());
        assert!(Sampled::from_fn(unit(), unit(), vec![2], 8, |_| vec![]).is_err());
        assert!(Sampled::from_fn(unit(), unit(), vec![2], 8, |_| vec![f64::NAN]).is_err());
        assert!(Sampled::from_fn(unit(), unit(), vec![2], 0, |_| vec![0.0]).is_err());
        let ok = Sampled::new(unit(), unit(), vec![2], 8, vec![0, 1]).unwrap();
        assert!(ok.clone().with_encode(vec![]).is_err());
        assert!(ok.with_decode(vec![[0.0, f64::INFINITY]]).is_err());
    }

    #[test]
    fn calculator_function_7_10_5() {
        let f =
            Function::calculator(&[[-1.0, 1.0]; 2], &[[-1.0, 1.0]], "{360 mul sin 2 div exch 360 mul sin 2 div add}")
                .unwrap();
        assert!((f.eval(&[0.25, 0.25]).unwrap()[0] - 1.0).abs() < 1e-12);
        // 7.10.1 EXAMPLE: clipping of inputs and outputs.
        let f = Function::calculator(&[[-1.0, 1.0]], &[[0.0, 10.0]], "{2 add}").unwrap();
        assert_eq!(f.eval(&[6.0]).unwrap(), vec![3.0]);
        let f = Function::calculator(&[[-10.0, 10.0]; 2], &[[0.0, 100.0]], "{exch 3 mul add}").unwrap();
        assert_eq!(f.eval(&[-6.0, 4.0]).unwrap(), vec![0.0]);
        assert!(Function::calculator(&[[0.0, 1.0]], &[[0.0, 1.0]], "{dup}").is_err(), "two results");
        assert!(Function::calculator(&[[0.0, 1.0]], &[[0.0, 1.0]], "{pop}").is_err(), "no result");
        assert!(Function::calculator(&[[0.0, 1.0]], &[[0.0, 1.0]], "{1 exch div}").is_err(), "1/0 at a corner");
        assert!(Function::calculator(&[[0.0, 1.0]], &[], "{pop}").is_err(), "Range is required");
        // More inputs than corners are enumerated for.
        assert!(Function::calculator(&[[0.0, 1.0]; 8], &[[0.0, 8.0]], "{add add add add add add add}").is_ok());
    }

    #[test]
    fn written_objects() {
        let mut doc = DocumentBuilder::new();
        let Object::Dictionary(d) = Function::gradient(&[(0.0, vec![1.0]), (0.5, vec![0.0]), (1.0, vec![1.0])])
            .unwrap()
            .write(&mut doc)
            .unwrap()
        else {
            panic!("Type 3 is a dictionary")
        };
        assert_eq!(d.get_integer("FunctionType"), Some(3));
        assert_eq!(d.get_array("Bounds").unwrap().len(), 1);
        assert_eq!(d.get_array("Encode").unwrap().len(), 4);
        let f = Function::calculator(&[[0.0, 1.0]], &[[0.0, 1.0]], "{1 exch sub}").unwrap();
        assert!(f.write(&mut doc).unwrap().as_reference().is_some(), "Type 4 is an indirect stream");
    }
}
