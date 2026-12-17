//! Blend functions (ISO 32000-2 11.3.5). All values are additive: 1 is the
//! most light, also for inks (11.3.5.2).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum Mode {
    #[default]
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

impl Mode {
    /// `None` for names that the standard does not have.
    pub(crate) fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"Normal" | b"Compatible" => Self::Normal,
            b"Multiply" => Self::Multiply,
            b"Screen" => Self::Screen,
            b"Overlay" => Self::Overlay,
            b"Darken" => Self::Darken,
            b"Lighten" => Self::Lighten,
            b"ColorDodge" => Self::ColorDodge,
            b"ColorBurn" => Self::ColorBurn,
            b"HardLight" => Self::HardLight,
            b"SoftLight" => Self::SoftLight,
            b"Difference" => Self::Difference,
            b"Exclusion" => Self::Exclusion,
            b"Hue" => Self::Hue,
            b"Saturation" => Self::Saturation,
            b"Color" => Self::Color,
            b"Luminosity" => Self::Luminosity,
            _ => return None,
        })
    }

    fn is_separable(self) -> bool {
        !matches!(self, Self::Hue | Self::Saturation | Self::Color | Self::Luminosity)
    }

    /// The mode for spot colours: one that keeps white, or Normal
    /// (11.7.4.2).
    fn of_spots(self) -> Self {
        match self {
            Self::Difference | Self::Exclusion => Self::Normal,
            mode if !mode.is_separable() => Self::Normal,
            mode => mode,
        }
    }

    /// B(backdrop, source). The first `process` values belong together, and
    /// the others are spot colours.
    pub(crate) fn mix(self, process: usize, backdrop: &[f32], source: &[f32], out: &mut [f32]) {
        let of_spots = self.of_spots();
        for (i, (out, (&b, &s))) in out.iter_mut().zip(backdrop.iter().zip(source)).enumerate() {
            *out = if i < process { self.separate(b, s) } else { of_spots.separate(b, s) };
        }
        if self.is_separable() {
            return;
        }
        match process {
            // Gray has neither hue nor saturation.
            0..=2 => out[0] = if self == Self::Luminosity { source[0] } else { backdrop[0] },
            _ => {
                let three = |v: &[f32]| [v[0], v[1], v[2]];
                out[..3].copy_from_slice(&self.together(three(backdrop), three(source)));
                if process > 3 {
                    // Black (11.3.5.3).
                    out[3] = if self == Self::Luminosity { source[3] } else { backdrop[3] };
                }
            }
        }
    }

    /// Table 134. The modes of Table 135 are like Normal.
    fn separate(self, b: f32, s: f32) -> f32 {
        let hard = |b: f32, s: f32| if s <= 0.5 { b * 2.0 * s } else { screen(b, 2.0 * s - 1.0) };
        match self {
            Self::Multiply => b * s,
            Self::Screen => screen(b, s),
            Self::Overlay => hard(s, b),
            Self::Darken => b.min(s),
            Self::Lighten => b.max(s),
            Self::ColorDodge if b <= 0.0 => 0.0,
            Self::ColorDodge if b >= 1.0 - s => 1.0,
            Self::ColorDodge => b / (1.0 - s),
            Self::ColorBurn if b >= 1.0 => 1.0,
            Self::ColorBurn if 1.0 - b >= s => 0.0,
            Self::ColorBurn => 1.0 - (1.0 - b) / s,
            Self::HardLight => hard(b, s),
            Self::SoftLight if s <= 0.5 => b - (1.0 - 2.0 * s) * b * (1.0 - b),
            Self::SoftLight => {
                let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                b + (2.0 * s - 1.0) * (d - b)
            }
            Self::Difference => (b - s).abs(),
            Self::Exclusion => b + s - 2.0 * b * s,
            _ => s,
        }
    }

    /// Table 135.
    fn together(self, b: [f32; 3], s: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Hue => with_luminosity(with_saturation(s, saturation(b)), luminosity(b)),
            Self::Saturation => with_luminosity(with_saturation(b, saturation(s)), luminosity(b)),
            Self::Color => with_luminosity(s, luminosity(b)),
            _ => with_luminosity(b, luminosity(s)),
        }
    }
}

fn screen(b: f32, s: f32) -> f32 {
    b + s - b * s
}

pub(crate) fn luminosity([r, g, b]: [f32; 3]) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn saturation(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

/// `SetLum` and `ClipColor`.
fn with_luminosity(c: [f32; 3], wanted: f32) -> [f32; 3] {
    let add = wanted - luminosity(c);
    let mut c = c.map(|v| v + add);
    let (l, low, high) = (luminosity(c), c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    if low < 0.0 && l > low {
        c = c.map(|v| l + (v - l) * l / (l - low));
    }
    if high > 1.0 && high > l {
        c = c.map(|v| l + (v - l) * (1.0 - l) / (high - l));
    }
    c.map(|v| v.clamp(0.0, 1.0))
}

/// `SetSat`.
fn with_saturation(c: [f32; 3], wanted: f32) -> [f32; 3] {
    let low = c[0].min(c[1]).min(c[2]);
    let range = saturation(c);
    if range > 0.0 { c.map(|v| (v - low) / range * wanted) } else { [0.0; 3] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(mode: &[u8], b: f32, s: f32) -> f32 {
        let mut out = [0.0];
        Mode::named(mode).unwrap().mix(1, &[b], &[s], &mut out);
        out[0]
    }

    #[test]
    fn separable_modes_table_134() {
        let cases: [(&str, f32, f32, f32); 22] = [
            ("Normal", 0.2, 0.7, 0.7),
            ("Compatible", 0.2, 0.7, 0.7),
            ("Multiply", 0.5, 0.4, 0.2),
            ("Screen", 0.5, 0.4, 0.7),
            ("Overlay", 0.25, 0.4, 0.2),
            ("Overlay", 0.75, 0.4, 0.7),
            ("Darken", 0.5, 0.4, 0.4),
            ("Lighten", 0.5, 0.4, 0.5),
            ("ColorDodge", 0.2, 0.5, 0.4),
            ("ColorDodge", 0.0, 1.0, 0.0),
            ("ColorDodge", 0.1, 1.0, 1.0),
            ("ColorBurn", 0.8, 0.5, 0.6),
            ("ColorBurn", 1.0, 0.0, 1.0),
            ("ColorBurn", 0.9, 0.0, 0.0),
            ("HardLight", 0.4, 0.25, 0.2),
            ("HardLight", 0.4, 0.75, 0.7),
            ("SoftLight", 0.5, 0.25, 0.375),
            ("SoftLight", 0.64, 1.0, 0.8),
            ("SoftLight", 0.25, 1.0, 0.5),
            ("Difference", 0.3, 0.8, 0.5),
            ("Exclusion", 0.5, 0.2, 0.5),
            ("Hue", 0.3, 0.8, 0.3),
        ];
        for (mode, b, s, expected) in cases {
            let found = one(mode.as_bytes(), b, s);
            assert!((found - expected).abs() < 1e-6, "{mode} {b} {s}: {found}");
        }
        assert_eq!(one(b"Luminosity", 0.3, 0.8), 0.8);
        assert_eq!(Mode::named(b"Bogus"), None);
    }

    #[test]
    fn other_modes_table_135() {
        let mix = |mode: Mode, b: [f32; 3], s: [f32; 3]| {
            let mut out = [0.0; 3];
            mode.mix(3, &b, &s, &mut out);
            out
        };
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        let (gray, red) = ([0.5; 3], [1.0, 0.0, 0.0]);
        // The luminosity of the result is that of the backdrop.
        let colored = mix(Mode::Color, gray, red);
        assert!((luminosity(colored) - 0.5).abs() < 1e-5 && colored[0] == 1.0, "{colored:?}");
        assert!(near(mix(Mode::Luminosity, red, gray), colored));
        assert!(near(mix(Mode::Hue, gray, red), gray));
        assert!(near(mix(Mode::Saturation, red, gray), [0.3; 3]));
        assert!(near(mix(Mode::Saturation, [0.6, 0.4, 0.2], [0.6, 0.4, 0.2]), [0.6, 0.4, 0.2]));
    }

    #[test]
    fn black_and_spot_colors() {
        let (b, s) = ([0.5, 0.5, 0.5, 0.2, 0.4], [1.0, 0.0, 0.0, 0.9, 0.5]);
        let mix = |mode: Mode| {
            let mut out = [0.0; 5];
            mode.mix(4, &b, &s, &mut out);
            [out[3], out[4]]
        };
        assert_eq!(mix(Mode::Hue), [0.2, 0.5]);
        assert_eq!(mix(Mode::Luminosity), [0.9, 0.5]);
        assert_eq!(mix(Mode::Multiply), [0.9 * 0.2, 0.2]);
        // White would not stay white.
        assert_eq!(mix(Mode::Difference)[1], 0.5);
    }
}
