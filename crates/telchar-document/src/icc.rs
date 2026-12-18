//! ICC profiles for ICCBased colour spaces (ISO 32000-2 8.6.5.5) and output
//! intents (14.11.5): validation of supplied profiles, and generation of
//! matrix/TRC display profiles such as sRGB.
//!
//! The profile format is defined by ICC.1:2010 (ISO 15076-1), the version
//! PDF 2.0 refers to (Table 66).

use crate::color::ColorSpace;
use std::sync::Arc;
use telchar_syntax::{Error, ErrorKind, Name, Result};

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// The data colour spaces of Table 67.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IccColorSpace {
    /// `GRAY`
    Gray,
    /// `RGB `
    Rgb,
    /// `CMYK`
    Cmyk,
    /// `Lab `
    Lab,
}

/// The profile classes of Table 67.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IccClass {
    /// `scnr`
    Input,
    /// `mntr`
    Display,
    /// `prtr`
    Output,
    /// `spac`
    ColorSpace,
}

/// A validated ICC profile. Cloning is cheap.
#[derive(Debug, Clone, PartialEq)]
pub struct IccProfile {
    data: Arc<[u8]>,
    class: IccClass,
    color_space: IccColorSpace,
    version: (u8, u8),
    from_cie: bool,
    alternate: Option<Arc<ColorSpace>>,
    metadata: Option<Arc<str>>,
}

/// The transfer curve of a generated profile: device value to linear light.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum ToneCurve {
    /// `Y = X^gamma`
    Gamma(f64),
    /// The piecewise curve of IEC 61966-2-1 (sRGB).
    Srgb,
    /// The curve of ITU-T H.273 for BT.709, BT.601 and BT.2020: the inverse
    /// of what cameras apply.
    Bt709,
}

/// The profile connection space illuminant D50 (ICC.1:2010 7.2.16).
const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

fn field(data: &[u8], at: usize) -> Option<[u8; 4]> {
    data.get(at..at.checked_add(4)?)?.try_into().ok()
}

fn word(data: &[u8], at: usize) -> Option<usize> {
    field(data, at).map(|b| u32::from_be_bytes(b) as usize)
}

impl IccProfile {
    /// Checks the header and tag table of a profile. Profiles of the
    /// classes and colour spaces of Table 67 in ICC versions 2 to 4 are
    /// accepted if they contain the transformation to the CIE space.
    pub fn parse(data: impl Into<Vec<u8>>) -> Result<Self> {
        let data: Vec<u8> = data.into();
        let truncated = || bad("truncated ICC profile");
        if data.len() < 132 {
            return Err(truncated());
        }
        if field(&data, 36) != Some(*b"acsp") {
            return Err(bad("not an ICC profile: signature 'acsp' is missing"));
        }
        if word(&data, 0) != Some(data.len()) {
            return Err(bad("the ICC profile size field does not match the data length"));
        }
        let version = (data[8], data[9] >> 4);
        if !(2..=4).contains(&version.0) {
            return Err(Error::new(
                ErrorKind::Unsupported("8.6.5.5"),
                format!("ICC profile version {}.{}", version.0, version.1),
            ));
        }
        let class = match &data[12..16] {
            b"scnr" => IccClass::Input,
            b"mntr" => IccClass::Display,
            b"prtr" => IccClass::Output,
            b"spac" => IccClass::ColorSpace,
            _ => return Err(bad("the ICC profile class shall be scnr, mntr, prtr or spac (Table 67)")),
        };
        let color_space = match &data[16..20] {
            b"GRAY" => IccColorSpace::Gray,
            b"RGB " => IccColorSpace::Rgb,
            b"CMYK" => IccColorSpace::Cmyk,
            b"Lab " => IccColorSpace::Lab,
            _ => return Err(bad("the ICC colour space shall be GRAY, RGB, CMYK or Lab (Table 67)")),
        };
        if !matches!(&data[20..24], b"XYZ " | b"Lab ") {
            return Err(bad("the ICC profile connection space shall be XYZ or Lab"));
        }
        let count = word(&data, 128).ok_or_else(truncated)?;
        if count > (data.len() - 132) / 12 {
            return Err(truncated());
        }
        let mut tags = Vec::with_capacity(count);
        for i in 0..count {
            let at = 132 + 12 * i;
            let (Some(signature), Some(offset), Some(size)) =
                (field(&data, at), word(&data, at + 4), word(&data, at + 8))
            else {
                return Err(truncated());
            };
            if offset < 132 + 12 * count || offset.checked_add(size).is_none_or(|end| end > data.len()) {
                return Err(bad(format!(
                    "ICC tag '{}' lies outside the profile",
                    String::from_utf8_lossy(&signature).escape_default()
                )));
            }
            tags.push(signature);
        }
        let has = |wanted: &[&[u8; 4]]| wanted.iter().all(|w| tags.contains(w));
        // Matrix/TRC and gray models work in both directions.
        let model = match color_space {
            IccColorSpace::Gray => has(&[b"kTRC"]),
            IccColorSpace::Rgb => has(&[b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC", b"bTRC"]),
            IccColorSpace::Cmyk | IccColorSpace::Lab => false,
        };
        if !model && !has(&[b"A2B0"]) {
            return Err(bad("the ICC profile has no transformation to the CIE space (8.6.5.5)"));
        }
        let from_cie = model || has(&[b"B2A0"]);
        Ok(Self { data: data.into(), class, color_space, version, from_cie, alternate: None, metadata: None })
    }

    /// The sRGB colour space (IEC 61966-2-1) as an ICC version 4 display
    /// profile generated by this library.
    pub fn srgb() -> Result<Self> {
        Self::rgb("sRGB IEC61966-2.1", (0.3127, 0.3290), [(0.64, 0.33), (0.30, 0.60), (0.15, 0.06)], ToneCurve::Srgb)
    }

    /// A matrix/TRC display profile from the CIE 1931 chromaticities of the
    /// white point and the red, green and blue primaries.
    pub fn rgb(description: &str, white: (f64, f64), primaries: [(f64, f64); 3], curve: ToneCurve) -> Result<Self> {
        let in_gamut = |(x, y): (f64, f64)| x > 0.0 && y > 0.0 && x + y < 1.0;
        if !in_gamut(white) || !primaries.iter().all(|&(x, y)| x >= 0.0 && y > 0.0 && x + y <= 1.0) {
            return Err(bad("invalid chromaticity coordinates"));
        }
        let xyz = |(x, y): (f64, f64)| [x / y, 1.0, (1.0 - x - y) / y];
        let white = xyz(white);
        // Columns are the primaries, scaled so that they add up to white.
        let columns = transpose(primaries.map(xyz));
        let scale = apply(&invert(&columns)?, white);
        let device = columns.map(|row| [row[0] * scale[0], row[1] * scale[1], row[2] * scale[2]]);
        let adaptation = bradford(white)?;
        let colorants = transpose(multiply(&adaptation, &device));
        if colorants.iter().flatten().any(|v| !v.is_finite()) {
            return Err(bad("the primaries do not span a colour space"));
        }
        let curve = curve_tag(curve)?;
        let mut tags = vec![
            (*b"desc", text_tag(description)),
            (*b"cprt", text_tag("No copyright, use freely")),
            (*b"wtpt", xyz_tag(D50)),
            (*b"chad", matrix_tag(&adaptation)),
        ];
        for (signature, c) in [*b"rXYZ", *b"gXYZ", *b"bXYZ"].into_iter().zip(colorants) {
            tags.push((signature, xyz_tag(c)));
        }
        for signature in [*b"rTRC", *b"gTRC", *b"bTRC"] {
            tags.push((signature, curve.clone()));
        }
        Self::parse(assemble(*b"RGB ", &tags))
    }

    /// A gray display profile (white point D50) with the given curve.
    pub fn gray(description: &str, curve: ToneCurve) -> Result<Self> {
        let tags = [
            (*b"desc", text_tag(description)),
            (*b"cprt", text_tag("No copyright, use freely")),
            (*b"wtpt", xyz_tag(D50)),
            (*b"kTRC", curve_tag(curve)?),
        ];
        Self::parse(assemble(*b"GRAY", &tags))
    }

    /// Sets the colour space for programs that cannot process the profile
    /// (`Alternate`, Table 65). Without it they use the device space with
    /// the same number of components. It shall have as many components as the
    /// profile and shall not be a Pattern space; colour values are used in it
    /// without conversion.
    pub fn with_alternate(mut self, alternate: ColorSpace) -> Result<Self> {
        if matches!(alternate, ColorSpace::Pattern(_)) || alternate.components() != self.components() {
            return Err(bad(
                "the alternate space shall have the components of the profile and not be Pattern (Table 65)",
            ));
        }
        alternate.validate()?;
        self.alternate = Some(Arc::new(alternate));
        Ok(self)
    }

    /// Sets metadata about the colour space: an XMP packet (`Metadata`,
    /// 14.3.2).
    pub fn with_metadata(mut self, xmp: &str) -> Result<Self> {
        if !xmp.contains("RDF") {
            return Err(bad("metadata of a profile shall be an XMP packet (14.3.2)"));
        }
        self.metadata = Some(xmp.into());
        Ok(self)
    }

    /// The colour space set by [`IccProfile::with_alternate`].
    #[must_use]
    pub fn alternate(&self) -> Option<&ColorSpace> {
        self.alternate.as_deref()
    }

    /// The XMP packet about the colour space.
    #[must_use]
    pub fn metadata(&self) -> Option<&str> {
        self.metadata.as_deref()
    }

    /// The profile bytes.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The profile class.
    #[must_use]
    pub fn class(&self) -> IccClass {
        self.class
    }

    /// The colour space of the device side.
    #[must_use]
    pub fn color_space(&self) -> IccColorSpace {
        self.color_space
    }

    /// Major and minor ICC version.
    #[must_use]
    pub fn version(&self) -> (u8, u8) {
        self.version
    }

    /// Number of colour components (`N`, Table 65).
    #[must_use]
    pub fn components(&self) -> usize {
        match self.color_space {
            IccColorSpace::Gray => 1,
            IccColorSpace::Rgb | IccColorSpace::Lab => 3,
            IccColorSpace::Cmyk => 4,
        }
    }

    /// Whether the profile also converts from the CIE space, as blending
    /// colour spaces (8.6.5.5) and output intents (14.11.5) need.
    #[must_use]
    pub fn converts_from_cie(&self) -> bool {
        self.from_cie
    }
}

/// What an ICC profile of any class and number of colourants says about
/// itself, for [`ProfileReference`](crate::ProfileReference).
#[derive(Debug, Default)]
pub(crate) struct ProfileFacts {
    /// Bytes 8 to 11 of the header.
    pub(crate) version: [u8; 4],
    /// The signature of the colour space of the device side.
    pub(crate) color_space: [u8; 4],
    /// `profileDescriptionTag`
    pub(crate) description: Option<String>,
    /// The names in `colorantTableTag`.
    pub(crate) colorants: Vec<Name>,
}

impl ProfileFacts {
    pub(crate) fn read(data: &[u8]) -> Result<Self> {
        let (Some(version), Some(color_space), Some(b"acsp")) = (field(data, 8), field(data, 16), data.get(36..40))
        else {
            return Err(bad("not an ICC profile"));
        };
        let tag = |wanted: &[u8; 4]| {
            let table = data.get(132..)?.as_chunks::<12>().0;
            let entry = table.iter().take(word(data, 128)?).find(|e| e.starts_with(wanted))?;
            let at = word(entry, 4)?;
            data.get(at..at.checked_add(word(entry, 8)?)?)
        };
        let mut colorants = Vec::new();
        if let Some(table) = tag(b"clrt")
            && table.starts_with(b"clrt")
        {
            // ICC.1:2010 10.5: a name of 32 bytes and three PCS values each.
            let entries = table.get(12..).unwrap_or_default().as_chunks::<38>().0;
            for entry in entries.iter().take(word(table, 8).unwrap_or(0)) {
                colorants.push(Name::new(entry[..32].split(|&b| b == 0).next().unwrap_or_default())?);
            }
        }
        Ok(Self { version, color_space, description: tag(b"desc").and_then(description), colorants })
    }
}

/// The text of a description tag: `desc` in version 2, `mluc` in version 4.
fn description(tag: &[u8]) -> Option<String> {
    if tag.starts_with(b"desc") {
        let text = tag.get(12..12usize.checked_add(word(tag, 8)?)?)?;
        let text = text.split(|&b| b == 0).next()?;
        return Some(text.iter().map(|&b| char::from(b)).collect());
    }
    if !tag.starts_with(b"mluc") || word(tag, 8)? == 0 {
        return None;
    }
    // The first translation.
    let (length, at) = (word(tag, 20)?, word(tag, 24)?);
    let units = tag.get(at..at.checked_add(length)?)?.as_chunks::<2>().0;
    let units: Vec<u16> = units.iter().map(|&b| u16::from_be_bytes(b)).collect();
    Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned())
}

type Matrix3 = [[f64; 3]; 3];

fn transpose(m: Matrix3) -> Matrix3 {
    std::array::from_fn(|i| std::array::from_fn(|j| m[j][i]))
}

fn apply(m: &Matrix3, v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn multiply(a: &Matrix3, b: &Matrix3) -> Matrix3 {
    let columns = transpose(*b);
    transpose(columns.map(|c| apply(a, c)))
}

fn invert(m: &Matrix3) -> Result<Matrix3> {
    let minor = |i: usize, j: usize| {
        let (r0, r1, c0, c1) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
        m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]
    };
    let det = m[0][0] * minor(0, 0) + m[0][1] * minor(0, 1) + m[0][2] * minor(0, 2);
    if !det.is_finite() || det.abs() < 1e-12 {
        return Err(bad("the primaries do not span a colour space"));
    }
    Ok(std::array::from_fn(|i| std::array::from_fn(|j| minor(j, i) / det)))
}

/// The linearized Bradford adaptation from `white` to D50 (ICC.1:2010 Annex E).
fn bradford(white: [f64; 3]) -> Result<Matrix3> {
    const CONE: Matrix3 = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let (from, to) = (apply(&CONE, white), apply(&CONE, D50));
    let scaled: Matrix3 = std::array::from_fn(|i| CONE[i].map(|v| v * to[i] / from[i]));
    Ok(multiply(&invert(&CONE)?, &scaled))
}

fn fixed(out: &mut Vec<u8>, v: f64) {
    out.extend_from_slice(&((v * 65536.0).round() as i32).to_be_bytes());
}

fn tag(signature: &[u8; 4], values: &[f64]) -> Vec<u8> {
    let mut out = signature.to_vec();
    out.extend_from_slice(&[0; 4]);
    values.iter().for_each(|&v| fixed(&mut out, v));
    out
}

fn xyz_tag(v: [f64; 3]) -> Vec<u8> {
    tag(b"XYZ ", &v)
}

fn matrix_tag(m: &Matrix3) -> Vec<u8> {
    tag(b"sf32", m.as_flattened())
}

/// `parametricCurveType`: function type 0 or 3 (ICC.1:2010 10.16).
fn curve_tag(curve: ToneCurve) -> Result<Vec<u8>> {
    let (kind, params): (u8, &[f64]) = match &curve {
        ToneCurve::Gamma(g) if *g > 0.0 && *g < 100.0 => (0, std::slice::from_ref(g)),
        ToneCurve::Gamma(_) => return Err(bad("gamma shall be positive")),
        ToneCurve::Srgb => (3, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045]),
        ToneCurve::Bt709 => (3, &[1.0 / 0.45, 1.0 / 1.099, 0.099 / 1.099, 1.0 / 4.5, 0.081]),
    };
    let mut out = b"para\0\0\0\0\0".to_vec();
    out.extend_from_slice(&[kind, 0, 0]);
    params.iter().for_each(|&v| fixed(&mut out, v));
    Ok(out)
}

/// `multiLocalizedUnicodeType` with one English record (ICC.1:2010 10.13).
fn text_tag(text: &str) -> Vec<u8> {
    let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut out = b"mluc\0\0\0\0\0\0\0\x01\0\0\0\x0cenUS".to_vec();
    out.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
    out.extend_from_slice(&28u32.to_be_bytes());
    out.extend_from_slice(&utf16);
    out
}

/// Header, tag table and tag data; equal tags share their data.
fn assemble(color_space: [u8; 4], tags: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut data: Vec<u8> = Vec::new();
    let mut table: Vec<(usize, usize)> = Vec::new();
    let base = 132 + 12 * tags.len();
    for (i, (_, body)) in tags.iter().enumerate() {
        if let Some(same) = tags[..i].iter().position(|(_, b)| b == body) {
            table.push(table[same]);
            continue;
        }
        table.push((base + data.len(), body.len()));
        data.extend_from_slice(body);
        data.resize(data.len().next_multiple_of(4), 0);
    }
    let mut out = Vec::with_capacity(base + data.len());
    out.extend_from_slice(&((base + data.len()) as u32).to_be_bytes());
    out.extend_from_slice(&[0; 4]); // preferred CMM
    // Nothing here is newer than 4.1 (ICC.1:2003-09), which PDF 1.6 names.
    out.extend_from_slice(&[4, 0x10, 0, 0]);
    out.extend_from_slice(b"mntr");
    out.extend_from_slice(&color_space);
    out.extend_from_slice(b"XYZ ");
    // A fixed creation date keeps the output reproducible.
    for v in [2026u16, 1, 1, 0, 0, 0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(b"acsp");
    out.resize(68, 0); // platform, flags, manufacturer, model, attributes, perceptual intent
    D50.iter().for_each(|&v| fixed(&mut out, v));
    out.resize(128, 0); // creator, profile ID, reserved
    out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
    for ((signature, _), (offset, size)) in tags.iter().zip(table) {
        out.extend_from_slice(signature);
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(size as u32).to_be_bytes());
    }
    out.extend_from_slice(&data);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A profile with the given header fields and (empty) tags.
    pub(crate) fn synthetic(class: &[u8; 4], space: &[u8; 4], tags: &[&[u8; 4]]) -> Vec<u8> {
        let tags: Vec<([u8; 4], Vec<u8>)> = tags.iter().map(|t| (**t, vec![0; 8])).collect();
        let mut p = assemble(*space, &tags);
        p[12..16].copy_from_slice(class);
        p
    }

    fn tag_data<'a>(p: &'a [u8], signature: &[u8; 4]) -> &'a [u8] {
        let n = word(p, 128).unwrap();
        let at = (0..n).map(|i| 132 + 12 * i).find(|&at| &p[at..at + 4] == signature).unwrap();
        let (offset, size) = (word(p, at + 4).unwrap(), word(p, at + 8).unwrap());
        &p[offset..offset + size]
    }

    fn fixed_values(t: &[u8]) -> Vec<f64> {
        t[8..].chunks(4).map(|c| f64::from(i32::from_be_bytes(c.try_into().unwrap())) / 65536.0).collect()
    }

    #[test]
    fn srgb_profile_contents() {
        let p = IccProfile::srgb().unwrap();
        assert_eq!((p.class(), p.color_space(), p.version()), (IccClass::Display, IccColorSpace::Rgb, (4, 1)));
        assert_eq!(p.components(), 3);
        assert!(p.converts_from_cie());
        // Published D50-adapted sRGB colorants.
        for (signature, want) in [
            (b"rXYZ", [0.43607, 0.22249, 0.01392]),
            (b"gXYZ", [0.38515, 0.71687, 0.09708]),
            (b"bXYZ", [0.14307, 0.06061, 0.71410]),
        ] {
            let got = fixed_values(tag_data(p.data(), signature));
            assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 3e-4), "{got:?} {want:?}");
        }
        // The colorants add up to the D50 white point.
        let sum: f64 = [b"rXYZ", b"gXYZ", b"bXYZ"].iter().map(|s| fixed_values(tag_data(p.data(), s))[0]).sum();
        assert!((sum - D50[0]).abs() < 1e-4, "{sum}");
        assert_eq!(tag_data(p.data(), b"rTRC"), tag_data(p.data(), b"bTRC"));
        assert_eq!(IccProfile::parse(p.data()).unwrap(), p);
    }

    #[test]
    fn generated_profile_errors() {
        assert!(IccProfile::rgb("x", (0.0, 0.0), [(0.64, 0.33), (0.3, 0.6), (0.15, 0.06)], ToneCurve::Srgb).is_err());
        assert!(IccProfile::rgb("x", (0.3, 0.3), [(0.3, 0.3); 3], ToneCurve::Srgb).is_err(), "degenerate");
        assert!(IccProfile::gray("x", ToneCurve::Gamma(0.0)).is_err());
        assert!(IccProfile::gray("x", ToneCurve::Gamma(f64::NAN)).is_err());
        assert_eq!(IccProfile::gray("x", ToneCurve::Gamma(2.2)).unwrap().components(), 1);
    }

    #[test]
    fn parsed_profiles() {
        let cmyk = IccProfile::parse(synthetic(b"prtr", b"CMYK", &[b"A2B0", b"B2A0"])).unwrap();
        assert_eq!((cmyk.components(), cmyk.converts_from_cie()), (4, true));
        let scanner = IccProfile::parse(synthetic(b"scnr", b"RGB ", &[b"A2B0"])).unwrap();
        assert!(!scanner.converts_from_cie());
        for (class, space, tags) in [
            (b"link", b"CMYK", &[b"A2B0"][..]),
            (b"mntr", b"HSV ", &[b"A2B0"]),
            (b"prtr", b"CMYK", &[b"B2A0"]),
            (b"mntr", b"RGB ", &[b"rXYZ"]),
        ] {
            assert!(IccProfile::parse(synthetic(class, space, tags)).is_err());
        }
    }

    #[test]
    fn damaged_profiles() {
        let good = IccProfile::srgb().unwrap().data().to_vec();
        let damaged = |at: usize, v: &[u8]| {
            let mut p = good.clone();
            p[at..at + v.len()].copy_from_slice(v);
            IccProfile::parse(p)
        };
        assert!(IccProfile::parse(Vec::new()).is_err());
        assert!(IccProfile::parse(&good[..good.len() - 1]).is_err(), "truncated");
        assert!(damaged(36, b"xxxx").is_err());
        assert!(damaged(20, b"xxxx").is_err());
        assert!(damaged(128, &[0xFF; 4]).is_err(), "tag count");
        assert!(damaged(136, &[0xFF; 4]).is_err(), "tag offset");
        assert!(damaged(136, &[0; 4]).is_err(), "tag inside the header");
        assert_eq!(damaged(8, &[5]).unwrap_err().kind, ErrorKind::Unsupported("8.6.5.5"));
    }
}
