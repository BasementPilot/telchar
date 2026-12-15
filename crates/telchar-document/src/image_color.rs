//! The colour space that a PNG file states without an ICC profile: code
//! points (`cICP`), sRGB, or a gamma value and primaries. PDF has no such
//! statements for images, so that they become ICC profiles (ISO 32000-2
//! 8.6.5.5).

use crate::graphics::RenderingIntent;
use crate::icc::{IccProfile, ToneCurve};
use telchar_images::image::ColorChunks;
use telchar_syntax::{Error, ErrorKind, Result};

type Point = (f64, f64);

const D65: Point = (0.3127, 0.3290);
/// CIE illuminant C, as in H.273.
const C: Point = (0.310, 0.316);
/// Red, green and blue of sRGB and BT.709.
const BT709: [Point; 3] = [(0.64, 0.33), (0.30, 0.60), (0.15, 0.06)];

/// White, and red, green and blue of a code (H.273, Table 2).
fn primaries(code: u8) -> Option<(Point, [Point; 3])> {
    Some(match code {
        1 => (D65, BT709),
        4 => (C, [(0.67, 0.33), (0.21, 0.71), (0.14, 0.08)]),
        5 => (D65, [(0.64, 0.33), (0.29, 0.60), (0.15, 0.06)]),
        6 | 7 => (D65, [(0.630, 0.340), (0.310, 0.595), (0.155, 0.070)]),
        8 => (C, [(0.681, 0.319), (0.243, 0.692), (0.145, 0.049)]),
        9 => (D65, [(0.708, 0.292), (0.170, 0.797), (0.131, 0.046)]),
        11 => ((0.314, 0.351), [(0.680, 0.320), (0.265, 0.690), (0.150, 0.060)]),
        12 => (D65, [(0.680, 0.320), (0.265, 0.690), (0.150, 0.060)]),
        22 => (D65, [(0.630, 0.340), (0.295, 0.605), (0.155, 0.077)]),
        _ => return None,
    })
}

/// The curve of a code (H.273, Table 3). Those for high dynamic range have
/// no equivalent here.
fn transfer(code: u8) -> Option<ToneCurve> {
    Some(match code {
        1 | 6 | 14 | 15 => ToneCurve::Bt709,
        4 => ToneCurve::Gamma(2.2),
        5 => ToneCurve::Gamma(2.8),
        8 => ToneCurve::Gamma(1.0),
        13 => ToneCurve::Srgb,
        _ => return None,
    })
}

fn profile(name: &str, gray: bool, white: Point, primaries: [Point; 3], curve: ToneCurve) -> Result<IccProfile> {
    if gray { IccProfile::gray(name, curve) } else { IccProfile::rgb(name, white, primaries, curve) }
}

/// The profile of code points, if they have an equivalent.
fn of_code_points([color, curve, matrix, full]: [u8; 4], gray: bool) -> Option<Result<IccProfile>> {
    let ((white, points), curve) = (primaries(color)?, transfer(curve)?);
    (matrix == 0 && full == 1).then(|| {
        let name = format!("H.273 primaries {color}");
        profile(&name, gray, white, points, curve)
    })
}

/// The profile for the statements of a PNG file that has no usable ICC
/// profile: `cICP`, then `sRGB`, then `gAMA` and `cHRM`. `None` if there are
/// none.
pub(crate) fn stated_profile(chunks: &ColorChunks, gray: bool) -> Result<Option<IccProfile>> {
    if let Some(profile) = code_point_profile(chunks, gray) {
        return profile.map(Some);
    }
    if chunks.srgb.is_some() {
        return profile("sRGB", gray, D65, BT709, ToneCurve::Srgb).map(Some);
    }
    // A gamma value of 0 has no meaning.
    let gamma = chunks.gamma.filter(|g| *g > 0).map(|g| 100_000.0 / f64::from(g));
    let points = chunks.chromaticities.filter(|_| !gray);
    if gamma.is_some() || points.is_some() {
        let points: Option<[Point; 4]> = points.map(|v| {
            let at = |i: usize| (f64::from(v[i]) / 1e5, f64::from(v[i + 1]) / 1e5);
            [at(0), at(2), at(4), at(6)]
        });
        // What is missing is assumed to be as in sRGB, the usual case.
        let [white, red, green, blue] = points.unwrap_or([D65, BT709[0], BT709[1], BT709[2]]);
        let curve = gamma.map_or(ToneCurve::Srgb, ToneCurve::Gamma);
        return profile("Calibrated colours of a PNG file", gray, white, [red, green, blue], curve).map(Some);
    }
    match chunks.code_points {
        Some([color, curve, matrix, full]) => Err(Error::new(
            ErrorKind::Unsupported("8.6.5.5"),
            format!("no ICC profile is known for the code points {color}, {curve}, {matrix}, {full} (cICP)"),
        )),
        None => Ok(None),
    }
}

/// The profile of `cICP`, which precedes an ICC profile in the file.
pub(crate) fn code_point_profile(chunks: &ColorChunks, gray: bool) -> Option<Result<IccProfile>> {
    chunks.code_points.and_then(|points| of_code_points(points, gray))
}

/// The rendering intent of `sRGB`, unless something else decides about the
/// colours.
pub(crate) fn stated_intent(chunks: &ColorChunks) -> Option<RenderingIntent> {
    Some(match chunks.srgb? {
        0 => RenderingIntent::Perceptual,
        1 => RenderingIntent::RelativeColorimetric,
        2 => RenderingIntent::Saturation,
        _ => RenderingIntent::AbsoluteColorimetric,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priorities() {
        let srgb = IccProfile::rgb("sRGB", D65, BT709, ToneCurve::Srgb).unwrap();
        let all = ColorChunks {
            code_points: Some([12, 13, 0, 1]),
            srgb: Some(0),
            gamma: Some(45455),
            chromaticities: Some([31270, 32900, 64000, 33000, 30000, 60000, 15000, 6000]),
        };
        let get = |c: ColorChunks| stated_profile(&c, false).unwrap().unwrap();
        assert_ne!(get(all), srgb, "Display P3");
        for hdr in [[9, 16, 0, 1], [9, 18, 0, 1], [1, 13, 0, 0], [1, 13, 1, 1], [2, 2, 0, 1]] {
            let chunks = ColorChunks { code_points: Some(hdr), ..all };
            assert_eq!(get(chunks), srgb, "{hdr:?} falls back");
            let error = stated_profile(&ColorChunks { code_points: Some(hdr), ..ColorChunks::default() }, false);
            assert!(matches!(error.unwrap_err().kind, ErrorKind::Unsupported(_)));
        }
        let calibrated = get(ColorChunks { code_points: None, srgb: None, ..all });
        assert_ne!(calibrated, srgb);
        // The usual values are those of sRGB, so that they can be left out.
        assert_eq!(get(ColorChunks { gamma: Some(45455), ..ColorChunks::default() }), calibrated);
        assert_eq!(stated_profile(&ColorChunks { gamma: Some(0), ..ColorChunks::default() }, false).unwrap(), None);
        let only_points = ColorChunks { chromaticities: all.chromaticities, ..ColorChunks::default() };
        assert_eq!(stated_profile(&only_points, true).unwrap(), None, "gray has no primaries");
        let gray = stated_profile(&all, true).unwrap().unwrap();
        assert_eq!(gray.components(), 1);
    }

    #[test]
    fn all_codes_are_profiles() {
        let mut known = 0;
        for color in 0..=255 {
            for curve in 0..=255 {
                let chunks = ColorChunks { code_points: Some([color, curve, 0, 1]), ..ColorChunks::default() };
                known += usize::from(stated_profile(&chunks, false).is_ok_and(|p| p.is_some()));
            }
        }
        assert_eq!(known, 10 * 8);
    }
}
