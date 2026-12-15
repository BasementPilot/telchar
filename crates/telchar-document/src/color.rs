//! Colour spaces (ISO 32000-2 8.6): device, CIE-based (CalGray, CalRGB, Lab,
//! ICCBased) and special (Indexed, Separation, DeviceN, Pattern), and the
//! operators that select them (8.6.8).

use crate::builder::{DocumentBuilder, ResourceKind, Resources};
use crate::content::ContentBuilder;
use crate::function::Function;
use crate::geometry::{is_increasing, number, numbers};
use crate::icc::{IccColorSpace, IccProfile};
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, PdfString, Result};
use std::sync::Arc;

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// The D50 white point of print workflows, CIE 1931 XYZ.
pub const WHITE_D50: [f64; 3] = [0.9642, 1.0, 0.8249];
/// The D65 white point of displays, CIE 1931 XYZ.
pub const WHITE_D65: [f64; 3] = [0.9505, 1.0, 1.0890];

/// A colour space (8.6.3).
#[derive(Debug, Clone, PartialEq)]
pub enum ColorSpace {
    /// DeviceGray (8.6.4.2)
    DeviceGray,
    /// DeviceRGB (8.6.4.3)
    DeviceRgb,
    /// DeviceCMYK (8.6.4.4)
    DeviceCmyk,
    /// CalGray: gamma-decoded gray relative to a white point (8.6.5.2).
    CalGray {
        /// Diffuse white point, XYZ with Y = 1.
        white_point: [f64; 3],
        /// Diffuse black point, XYZ (default `[0 0 0]`).
        black_point: [f64; 3],
        /// Gamma (default 1).
        gamma: f64,
    },
    /// CalRGB: gamma-decoded RGB with a matrix to XYZ (8.6.5.3).
    CalRgb {
        /// Diffuse white point, XYZ with Y = 1.
        white_point: [f64; 3],
        /// Diffuse black point, XYZ (default `[0 0 0]`).
        black_point: [f64; 3],
        /// Gamma of red, green and blue.
        gamma: [f64; 3],
        /// `[XA YA ZA XB YB ZB XC YC ZC]`.
        matrix: [f64; 9],
    },
    /// CIE 1976 L\*a\*b\* (8.6.5.4).
    Lab {
        /// Diffuse white point, XYZ with Y = 1.
        white_point: [f64; 3],
        /// Diffuse black point, XYZ (default `[0 0 0]`).
        black_point: [f64; 3],
        /// Valid intervals of a\* and b\*.
        range: [[f64; 2]; 2],
    },
    /// A colour space defined by an ICC profile (8.6.5.5).
    IccBased(IccProfile),
    /// A colour table (8.6.6.3).
    Indexed {
        /// Any colour space except Indexed and Pattern.
        base: Box<ColorSpace>,
        /// One byte per component and entry, at most 256 entries. 0 and 255
        /// stand for the ends of the component's range.
        lookup: Vec<u8>,
    },
    /// One named colourant (8.6.6.4).
    Separation {
        /// The colourant; `All` and `None` have special meanings.
        name: Name,
        /// Device or CIE-based space used if the colourant is not available.
        alternate: Box<ColorSpace>,
        /// Maps the tint to the alternate space.
        tint: Function,
    },
    /// Several named colourants (8.6.6.5).
    DeviceN(Box<DeviceN>),
    /// Patterns; uncoloured tiling patterns need the underlying space in
    /// which their colour is given (8.6.6.2, 8.7.3.3).
    Pattern(Option<Box<ColorSpace>>),
}

/// The parameters of a DeviceN colour space (8.6.6.5).
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceN {
    /// The colourants, all different (except `None`).
    pub names: Vec<Name>,
    /// Device or CIE-based space used if a colourant is not available.
    pub alternate: ColorSpace,
    /// Maps the tints to the alternate space.
    pub tint: Function,
    /// Optional information about the colourants.
    pub attributes: Option<DeviceNAttributes>,
}

/// DeviceN attributes (Table 70).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeviceNAttributes {
    /// Whether the space is an NChannel space, which makes the descriptions
    /// of its colourants mandatory.
    pub nchannel: bool,
    /// Separation spaces describing individual spot colourants.
    pub colorants: Vec<ColorSpace>,
    /// The process colour space and the names of its components (Table 71).
    pub process: Option<(ColorSpace, Vec<Name>)>,
    /// Ink characteristics for blending.
    pub mixing_hints: Option<MixingHints>,
}

/// Ink characteristics (Table 72).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MixingHints {
    /// Solidity per colourant: 0.0 transparent to 1.0 opaque. The name
    /// `Default` stands for all others; `printing_order` is needed as well.
    pub solidities: Vec<(Name, f64)>,
    /// The order in which the inks are laid down.
    pub printing_order: Vec<Name>,
    /// Dot gain curves per colourant, mapping 0–1 to 0–1. The name
    /// `Default` stands for all others.
    pub dot_gain: Vec<(Name, Function)>,
}

const UNIT: [f64; 2] = [0.0, 1.0];

fn check_points(white: &[f64; 3], black: &[f64; 3]) -> Result<()> {
    let positive = |v: f64| v > 0.0 && v.is_finite();
    if !positive(white[0]) || white[1] != 1.0 || !positive(white[2]) {
        return Err(bad("WhitePoint shall have positive X and Z and Y = 1.0 (Table 62)"));
    }
    if !black.iter().all(|v| *v >= 0.0 && v.is_finite()) {
        return Err(bad("BlackPoint shall be non-negative (Table 62)"));
    }
    Ok(())
}

impl ColorSpace {
    /// The sRGB colour space, as an ICCBased space with a generated profile.
    pub fn srgb() -> Result<Self> {
        Ok(Self::IccBased(IccProfile::srgb()?))
    }

    /// CalGray with a black point of 0.
    #[must_use]
    pub fn cal_gray(white_point: [f64; 3], gamma: f64) -> Self {
        Self::CalGray { white_point, black_point: [0.0; 3], gamma }
    }

    /// Lab with a black point of 0 and a\*, b\* from -128 to 127.
    #[must_use]
    pub fn lab(white_point: [f64; 3]) -> Self {
        Self::Lab { white_point, black_point: [0.0; 3], range: [[-128.0, 127.0]; 2] }
    }

    /// A spot colour whose tint runs linearly from no ink to `full`, the
    /// colour of the solid ink in `alternate`.
    pub fn spot(name: &str, alternate: Self, full: &[f64]) -> Result<Self> {
        let none: Vec<f64> = match &alternate {
            Self::DeviceCmyk => vec![0.0; 4],
            Self::Lab { .. } => vec![100.0, 0.0, 0.0],
            Self::IccBased(p) if p.color_space() == IccColorSpace::Cmyk => vec![0.0; 4],
            Self::IccBased(p) if p.color_space() == IccColorSpace::Lab => vec![100.0, 0.0, 0.0],
            other => vec![1.0; other.components()],
        };
        let space = Self::Separation {
            name: Name::new(name)?,
            alternate: Box::new(alternate),
            tint: Function::linear(&none, full),
        };
        space.validate()?;
        Ok(space)
    }

    /// The family name (Table 61).
    #[must_use]
    pub fn family(&self) -> &'static str {
        match self {
            Self::DeviceGray => "DeviceGray",
            Self::DeviceRgb => "DeviceRGB",
            Self::DeviceCmyk => "DeviceCMYK",
            Self::CalGray { .. } => "CalGray",
            Self::CalRgb { .. } => "CalRGB",
            Self::Lab { .. } => "Lab",
            Self::IccBased(_) => "ICCBased",
            Self::Indexed { .. } => "Indexed",
            Self::Separation { .. } => "Separation",
            Self::DeviceN(_) => "DeviceN",
            Self::Pattern(_) => "Pattern",
        }
    }

    /// Whether this is a device colour space.
    #[must_use]
    pub fn is_device(&self) -> bool {
        matches!(self, Self::DeviceGray | Self::DeviceRgb | Self::DeviceCmyk)
    }

    /// Whether this is a special colour space (8.6.6).
    #[must_use]
    pub fn is_special(&self) -> bool {
        matches!(self, Self::Indexed { .. } | Self::Separation { .. } | Self::DeviceN(_) | Self::Pattern(_))
    }

    /// Whether the components are L\*, a\* and b\*, directly or through an
    /// ICC profile.
    #[must_use]
    pub fn is_lab(&self) -> bool {
        match self {
            Self::Lab { .. } => true,
            Self::IccBased(p) => p.color_space() == IccColorSpace::Lab,
            _ => false,
        }
    }

    /// The valid interval of every colour component. For a Pattern space
    /// these are the components of the underlying space.
    #[must_use]
    pub fn ranges(&self) -> Vec<[f64; 2]> {
        match self {
            Self::DeviceGray | Self::CalGray { .. } | Self::Separation { .. } => vec![UNIT],
            Self::DeviceRgb | Self::CalRgb { .. } => vec![UNIT; 3],
            Self::DeviceCmyk => vec![UNIT; 4],
            Self::Lab { range: [a, b], .. } => vec![[0.0, 100.0], *a, *b],
            Self::IccBased(p) if p.color_space() == IccColorSpace::Lab => {
                vec![[0.0, 100.0], [-128.0, 127.0], [-128.0, 127.0]]
            }
            Self::IccBased(p) => vec![UNIT; p.components()],
            Self::Indexed { base, lookup } => {
                vec![[0.0, (lookup.len() / base.components().max(1)).saturating_sub(1) as f64]]
            }
            Self::DeviceN(n) => vec![UNIT; n.names.len()],
            Self::Pattern(base) => base.as_ref().map_or_else(Vec::new, |b| b.ranges()),
        }
    }

    /// Number of colour components.
    #[must_use]
    pub fn components(&self) -> usize {
        self.ranges().len()
    }

    /// Checks `values` against the component count and ranges.
    pub(crate) fn check_color(&self, values: &[f64], what: &str) -> Result<()> {
        check_values(&self.ranges(), values).map_err(|m| bad(format!("{what}: {m}")))
    }

    /// Checks the constraints of Tables 62 to 72.
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::DeviceGray | Self::DeviceRgb | Self::DeviceCmyk | Self::IccBased(_) | Self::Pattern(None) => Ok(()),
            Self::CalGray { white_point, black_point, gamma } => {
                check_points(white_point, black_point)?;
                if !(*gamma > 0.0 && gamma.is_finite()) {
                    return Err(bad("Gamma shall be positive (Table 62)"));
                }
                Ok(())
            }
            Self::CalRgb { white_point, black_point, gamma, matrix } => {
                check_points(white_point, black_point)?;
                if !gamma.iter().all(|g| *g > 0.0 && g.is_finite()) || !matrix.iter().all(|v| v.is_finite()) {
                    return Err(bad("Gamma shall be positive and Matrix finite (Table 63)"));
                }
                Ok(())
            }
            Self::Lab { white_point, black_point, range } => {
                check_points(white_point, black_point)?;
                if !range.iter().all(is_increasing) {
                    return Err(bad("Range shall contain increasing intervals (Table 64)"));
                }
                Ok(())
            }
            Self::Indexed { base, lookup } => {
                if matches!(**base, Self::Indexed { .. } | Self::Pattern(_)) {
                    return Err(bad("the base of an Indexed space shall not be Indexed or Pattern (8.6.6.3)"));
                }
                base.validate()?;
                let m = base.components();
                if lookup.is_empty() || lookup.len() % m != 0 || lookup.len() / m > 256 {
                    return Err(bad("the colour table needs 1 to 256 complete entries (8.6.6.3)"));
                }
                Ok(())
            }
            Self::Separation { name, alternate, tint } => {
                if name.as_bytes().is_empty() {
                    return Err(bad("a Separation space needs a colourant name (8.6.6.4)"));
                }
                check_tint(1, alternate, tint)
            }
            Self::DeviceN(n) => n.validate(),
            Self::Pattern(Some(base)) => {
                if matches!(**base, Self::Pattern(_)) {
                    return Err(bad("the underlying space shall not be a Pattern space (8.7.3.3)"));
                }
                base.validate()
            }
        }
    }

    /// Writes the space: a name for device spaces and plain `Pattern`, an
    /// array otherwise.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder) -> Result<Object> {
        self.validate()?;
        let mut array = vec![Object::name(self.family())];
        match self {
            Self::DeviceGray | Self::DeviceRgb | Self::DeviceCmyk | Self::Pattern(None) => {
                return Ok(Object::name(self.family()));
            }
            Self::CalGray { white_point, black_point, gamma } => {
                let mut d = points(white_point, black_point);
                if *gamma != 1.0 {
                    d.set("Gamma", number(*gamma));
                }
                array.push(d.into());
            }
            Self::CalRgb { white_point, black_point, gamma, matrix } => {
                let d = points(white_point, black_point).with("Gamma", numbers(gamma)).with("Matrix", numbers(matrix));
                array.push(d.into());
            }
            Self::Lab { white_point, black_point, range } => {
                array.push(points(white_point, black_point).with("Range", numbers(range.as_flattened())).into());
            }
            Self::IccBased(profile) => array.push(doc.icc_stream(profile)?.into()),
            Self::Indexed { base, lookup } => {
                array.push(doc.color_space_object(base)?);
                array.push((lookup.len() / base.components() - 1).into());
                array.push(lookup_object(doc, lookup));
            }
            Self::Separation { name, alternate, tint } => {
                array.push(name.clone().into());
                array.push(doc.color_space_object(alternate)?);
                array.push(tint.write(doc)?);
            }
            Self::DeviceN(n) => n.write(doc, &mut array)?,
            Self::Pattern(Some(base)) => array.push(doc.color_space_object(base)?),
        }
        Ok(array.into())
    }
}

/// Tables of at least this length are written as streams.
const STREAM_LOOKUP: usize = 256;

/// The table of an Indexed space: a string, or a stream if it is long
/// (8.6.6.3), because only the latter is compressed by itself and does not
/// need two digits per byte.
pub(crate) fn lookup_object(doc: &mut DocumentBuilder, lookup: &[u8]) -> Object {
    if doc.compress() && lookup.len() >= STREAM_LOOKUP {
        return doc.add_stream(Dictionary::new(), lookup).into();
    }
    PdfString::hex(lookup).into()
}

/// The dictionary that describes colourants by their Separation spaces, of
/// DeviceN attributes (Table 70) and printer's marks (Table 399).
pub(crate) fn write_colorants(doc: &mut DocumentBuilder, colorants: &[ColorSpace]) -> Result<Dictionary> {
    let mut entries = Dictionary::new();
    for c in colorants {
        if let ColorSpace::Separation { name, .. } = c {
            entries.insert(name.clone(), doc.color_space_object(c)?);
        }
    }
    Ok(entries)
}

/// Checks such a list, and returns the names.
pub(crate) fn check_colorants(colorants: &[ColorSpace]) -> Result<Vec<&Name>> {
    let mut described = Vec::new();
    for c in colorants {
        let ColorSpace::Separation { name, .. } = c else {
            return Err(bad("Colorants shall be described by Separation spaces (Tables 70, 399)"));
        };
        if described.contains(&name) {
            return Err(bad("a colourant is described twice in Colorants (Tables 70, 399)"));
        }
        c.validate()?;
        described.push(name);
    }
    Ok(described)
}

fn points(white: &[f64; 3], black: &[f64; 3]) -> Dictionary {
    let mut d = Dictionary::new().with("WhitePoint", numbers(white));
    if *black != [0.0; 3] {
        d.set("BlackPoint", numbers(black));
    }
    d
}

/// The alternate space shall be a device or CIE-based space, and the tint
/// transformation shall map `inputs` tints to it (8.6.6.4, 8.6.6.5).
fn check_tint(inputs: usize, alternate: &ColorSpace, tint: &Function) -> Result<()> {
    if alternate.is_special() {
        return Err(bad("the alternate space shall be a device or CIE-based space (8.6.6.4)"));
    }
    alternate.validate()?;
    tint.validate()?;
    let domain = tint.domain();
    if domain.len() != inputs || tint.outputs() != alternate.components() {
        return Err(bad(format!(
            "the tint transformation maps {} to {} values, needed are {inputs} to {} (8.6.6.4)",
            domain.len(),
            tint.outputs(),
            alternate.components()
        )));
    }
    if domain.iter().any(|d| d[0] > 0.0 || d[1] < 1.0) {
        return Err(bad("the domain of the tint transformation shall include 0.0 to 1.0"));
    }
    Ok(())
}

impl DeviceN {
    fn validate(&self) -> Result<()> {
        if self.names.is_empty() {
            return Err(bad("a DeviceN space needs at least one colourant (8.6.6.5)"));
        }
        for (i, n) in self.names.iter().enumerate() {
            if n.as_bytes().is_empty() || *n == "All" {
                return Err(bad("DeviceN colourants shall be named and not be All (8.6.6.5)"));
            }
            if *n != "None" && self.names[..i].contains(n) {
                return Err(bad("DeviceN colourant names shall differ from one another (8.6.6.5)"));
            }
        }
        check_tint(self.names.len(), &self.alternate, &self.tint)?;
        self.attributes.as_ref().map_or(Ok(()), |a| a.validate(&self.names))
    }

    fn write(&self, doc: &mut DocumentBuilder, array: &mut Vec<Object>) -> Result<()> {
        array.push(names(&self.names));
        array.push(doc.color_space_object(&self.alternate)?);
        array.push(self.tint.write(doc)?);
        if let Some(a) = &self.attributes {
            array.push(a.write(doc)?.into());
        }
        Ok(())
    }
}

fn names(v: &[Name]) -> Object {
    Object::Array(v.iter().cloned().map(Object::from).collect())
}

impl DeviceNAttributes {
    fn validate(&self, names: &[Name]) -> Result<()> {
        let described = check_colorants(&self.colorants)?;
        let mut process_names: &[Name] = &[];
        let mut cmyk = false;
        if let Some((space, components)) = &self.process {
            if space.is_special() || space.is_lab() {
                return Err(bad("the process space shall be a device or CIE-based space except Lab (Table 71)"));
            }
            space.validate()?;
            if components.len() != space.components() {
                return Err(bad("Components needs one name per process component (Table 71)"));
            }
            process_names = components;
            cmyk = space.components() == 4;
        }
        if let Some(h) = &self.mixing_hints {
            h.validate(names)?;
        }
        if !self.nchannel {
            return Ok(());
        }
        // The stricter rules of NChannel spaces (8.6.6.5).
        let cmyk_name = |n: &Name| ["Cyan", "Magenta", "Yellow", "Black"].iter().any(|c| *n == **c);
        for n in names {
            if *n == "None" {
                return Err(bad("NChannel spaces shall not use the colourant None (8.6.6.5)"));
            }
            if !process_names.contains(n) && !cmyk_name(n) && !described.contains(&n) {
                return Err(bad(format!("NChannel colourant {n:?} needs an entry in Colorants (Table 70)")));
            }
        }
        if names.iter().any(cmyk_name) && !cmyk {
            return Err(bad("CMYK colourants in an NChannel space need a CMYK process space (8.6.6.5)"));
        }
        if !process_names.is_empty() && !cmyk && !names.windows(process_names.len()).any(|w| w == process_names) {
            return Err(bad("process components shall appear sequentially in the names array (8.6.6.5)"));
        }
        Ok(())
    }

    fn write(&self, doc: &mut DocumentBuilder) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        if self.nchannel {
            d.set("Subtype", Object::name("NChannel"));
        }
        if !self.colorants.is_empty() {
            d.set("Colorants", write_colorants(doc, &self.colorants)?);
        }
        if let Some((space, components)) = &self.process {
            d.set(
                "Process",
                Dictionary::new()
                    .with("ColorSpace", doc.color_space_object(space)?)
                    .with("Components", names(components)),
            );
        }
        if let Some(h) = &self.mixing_hints {
            d.set("MixingHints", h.write(doc)?);
        }
        Ok(d)
    }
}

impl MixingHints {
    pub(crate) fn validate(&self, colorants: &[Name]) -> Result<()> {
        if self.solidities.iter().any(|(_, s)| !(0.0..=1.0).contains(s)) {
            return Err(bad("solidities shall be 0.0 to 1.0 (Table 72)"));
        }
        if !self.solidities.is_empty() && self.printing_order.is_empty() {
            return Err(bad("PrintingOrder shall be present with Solidities (Table 72)"));
        }
        if !(self.solidities.is_empty() && self.printing_order.is_empty())
            && !colorants.iter().all(|n| self.printing_order.contains(n))
        {
            return Err(bad("PrintingOrder shall list every colourant (Table 72)"));
        }
        for (_, f) in &self.dot_gain {
            f.validate()?;
            if f.domain().len() != 1 || f.outputs() != 1 {
                return Err(bad("DotGain functions shall map one value to one value (Table 72)"));
            }
        }
        Ok(())
    }

    pub(crate) fn write(&self, doc: &mut DocumentBuilder) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        if !self.solidities.is_empty() {
            let mut s = Dictionary::new();
            for (n, v) in &self.solidities {
                s.insert(n.clone(), number(*v));
            }
            d.set("Solidities", s);
        }
        if !self.printing_order.is_empty() {
            d.set("PrintingOrder", names(&self.printing_order));
        }
        if !self.dot_gain.is_empty() {
            let mut g = Dictionary::new();
            for (n, f) in &self.dot_gain {
                g.insert(n.clone(), f.write(doc)?);
            }
            d.set("DotGain", g);
        }
        Ok(d)
    }
}

pub(crate) type Ranges = Arc<[[f64; 2]]>;

fn check_values(ranges: &[[f64; 2]], values: &[f64]) -> std::result::Result<(), String> {
    if values.len() != ranges.len() {
        return Err(format!("{} colour components given, {} needed (8.6.8)", values.len(), ranges.len()));
    }
    match values.iter().zip(ranges).find(|(v, r)| !(r[0]..=r[1]).contains(*v)) {
        Some((v, r)) => Err(format!("colour component {v} is outside {} to {}", r[0], r[1])),
        None => Ok(()),
    }
}

/// A colour space written to a document by
/// [`DocumentBuilder::add_color_space`].
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddedColorSpace {
    pub(crate) object: Object,
    pub(crate) space: ColorSpace,
}

impl EmbeddedColorSpace {
    /// The object to refer to the colour space with: a name or a reference.
    #[must_use]
    pub fn object(&self) -> &Object {
        &self.object
    }
}

/// A colour space under its name in a resource dictionary, for use with the
/// operators `cs`, `CS`, `scn` and `SCN`.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedColorSpace {
    name: Name,
    ranges: Ranges,
    pattern: bool,
    /// Whether `SC` and `sc` can set its colours.
    basic: bool,
}

impl NamedColorSpace {
    /// The operand of `cs` and `CS`.
    #[must_use]
    pub fn name(&self) -> &Name {
        &self.name
    }

    /// The number of components of image samples; `None` for patterns,
    /// which images cannot use.
    pub(crate) fn image_components(&self) -> Option<usize> {
        (!self.pattern).then_some(self.ranges.len())
    }
}

impl Resources {
    /// Registers a colour space. Device spaces and plain `Pattern` are
    /// selected by their own names and need no resource (Table 73).
    pub fn add_color_space(&mut self, space: &EmbeddedColorSpace) -> NamedColorSpace {
        let name = match &space.object {
            Object::Name(n) => n.clone(),
            o => self.add(ResourceKind::ColorSpace, o.clone()),
        };
        NamedColorSpace {
            name,
            ranges: space.space.ranges().into(),
            pattern: matches!(space.space, ColorSpace::Pattern(_)),
            basic: !matches!(
                space.space,
                ColorSpace::Pattern(_)
                    | ColorSpace::IccBased(_)
                    | ColorSpace::Separation { .. }
                    | ColorSpace::DeviceN { .. }
            ),
        }
    }

    /// Makes `space` the default for DeviceGray, DeviceRGB or DeviceCMYK,
    /// chosen by its number of components (8.6.5.6): colours given in that
    /// device space are then interpreted in `space`.
    pub fn set_default_color_space(&mut self, space: &EmbeddedColorSpace) -> Result<()> {
        let s = &space.space;
        if s.is_lab() || matches!(s, ColorSpace::Indexed { .. } | ColorSpace::Pattern(_)) {
            return Err(bad("a default colour space shall not be Lab, Indexed or Pattern (8.6.5.6)"));
        }
        let key = match s.components() {
            1 => "DefaultGray",
            3 => "DefaultRGB",
            4 => "DefaultCMYK",
            n => return Err(bad(format!("no device colour space has {n} components (8.6.5.6)"))),
        };
        self.insert(ResourceKind::ColorSpace, Name::from_static(key), space.object.clone())
    }
}

/// The colour spaces selected in a content stream; `None` while unknown or a
/// pattern.
#[derive(Debug, Clone, Default)]
pub(crate) struct PaintSpaces {
    fill: PaintSpace,
    stroke: PaintSpace,
}

#[derive(Debug, Clone, Default)]
struct PaintSpace {
    ranges: Option<Ranges>,
    /// Whether `SC` and `sc` can set colours.
    basic: bool,
}

impl PaintSpaces {
    pub(crate) fn set(&mut self, stroke: bool, ranges: Option<Ranges>, basic: bool) {
        *(if stroke { &mut self.stroke } else { &mut self.fill }) = PaintSpace { ranges, basic };
    }
}

impl ContentBuilder {
    fn select_space(&mut self, space: &NamedColorSpace, stroke: bool) {
        if !self.color_op() {
            return;
        }
        self.name(&space.name);
        self.raw(if stroke { b" CS\n" } else { b" cs\n" });
        self.spaces.set(stroke, (!space.pattern).then(|| Arc::clone(&space.ranges)), space.basic);
    }

    fn set_color(&mut self, values: &[f64], stroke: bool, only_basic: bool) {
        if !self.color_op() {
            return;
        }
        let PaintSpace { ranges, basic } = if stroke { &self.spaces.stroke } else { &self.spaces.fill }.clone();
        let Some(ranges) = ranges else {
            return self.fail("select a colour space before its components (8.6.8)");
        };
        if only_basic && !basic {
            return self.fail("SC and sc are only for device, CIE-based (not ICCBased) and Indexed spaces (Table 73)");
        }
        let operator = match (stroke, only_basic) {
            (true, true) => "SC",
            (false, true) => "sc",
            (true, false) => "SCN",
            (false, false) => "scn",
        };
        match check_values(&ranges, values) {
            Ok(()) => self.op(values, operator),
            Err(m) => self.fail(m),
        }
    }

    fn set_uncolored(&mut self, space: &NamedColorSpace, values: &[f64], pattern: &Name, stroke: bool) {
        if !space.pattern || space.ranges.is_empty() {
            return self.fail("an uncoloured pattern needs a Pattern space with an underlying space (8.7.3.3)");
        }
        if let Err(m) = check_values(&space.ranges, values) {
            return self.fail(m);
        }
        if !self.color_op() {
            return;
        }
        self.select_space(space, stroke);
        for &v in values {
            self.num(v);
            self.raw(b" ");
        }
        self.name(pattern);
        self.raw(if stroke { b" SCN\n" } else { b" scn\n" });
    }

    /// `cs`: selects the colour space for non-stroking operations and its
    /// initial colour (8.6.8).
    pub fn fill_color_space(&mut self, space: &NamedColorSpace) -> &mut Self {
        self.select_space(space, false);
        self
    }

    /// `CS`: selects the colour space for stroking operations.
    pub fn stroke_color_space(&mut self, space: &NamedColorSpace) -> &mut Self {
        self.select_space(space, true);
        self
    }

    /// `scn`: sets the non-stroking colour in the space selected before with
    /// [`ContentBuilder::fill_color_space`]. Number and range of the
    /// components are checked.
    pub fn fill_color(&mut self, components: &[f64]) -> &mut Self {
        self.set_color(components, false, false);
        self
    }

    /// `sc`: like [`ContentBuilder::fill_color`], but only for device and
    /// CIE-based spaces except ICCBased, and for Indexed spaces.
    pub fn fill_basic_color(&mut self, components: &[f64]) -> &mut Self {
        self.set_color(components, false, true);
        self
    }

    /// `SC`: like [`ContentBuilder::fill_basic_color`] for stroking.
    pub fn stroke_basic_color(&mut self, components: &[f64]) -> &mut Self {
        self.set_color(components, true, true);
        self
    }

    /// `SCN`: sets the stroking colour in the current stroking space.
    pub fn stroke_color(&mut self, components: &[f64]) -> &mut Self {
        self.set_color(components, true, false);
        self
    }

    /// Selects an uncoloured tiling pattern in the colour `components` of
    /// the space underlying `space`: `/CS cs c1 ... cn /P scn` (8.7.3.3).
    pub fn fill_uncolored_pattern(&mut self, space: &NamedColorSpace, components: &[f64], pattern: &Name) -> &mut Self {
        self.set_uncolored(space, components, pattern, false);
        self
    }

    /// Like [`ContentBuilder::fill_uncolored_pattern`] for stroking.
    pub fn stroke_uncolored_pattern(
        &mut self,
        space: &NamedColorSpace,
        components: &[f64],
        pattern: &Name,
    ) -> &mut Self {
        self.set_uncolored(space, components, pattern, true);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icc::tests::synthetic;

    fn name(s: &str) -> Name {
        Name::new(s).unwrap()
    }

    fn written(space: &ColorSpace) -> Vec<Object> {
        space.write(&mut DocumentBuilder::new()).unwrap().as_array().unwrap().to_vec()
    }

    #[test]
    fn cie_based_spaces_8_6_5() {
        // 8.6.5.2 EXAMPLE 2 and 8.6.5.3 EXAMPLE.
        let gray = written(&ColorSpace::cal_gray(WHITE_D65, 2.222));
        assert_eq!(gray[0], Object::name("CalGray"));
        let d = gray[1].as_dictionary().unwrap();
        assert_eq!(d.get("Gamma"), Some(&Object::Real(2.222)));
        assert!(!d.contains_key("BlackPoint"), "default omitted");
        let rgb = ColorSpace::CalRgb {
            white_point: WHITE_D65,
            black_point: [0.01; 3],
            gamma: [1.8; 3],
            matrix: [0.4497, 0.2446, 0.0252, 0.3163, 0.6720, 0.1412, 0.1845, 0.0833, 0.9227],
        };
        let d = written(&rgb)[1].as_dictionary().unwrap().clone();
        assert_eq!(d.get_array("Matrix").unwrap().len(), 9);
        assert_eq!(d.get_array("BlackPoint").unwrap().len(), 3);
        let lab = ColorSpace::lab(WHITE_D65);
        assert_eq!(lab.ranges(), vec![[0.0, 100.0], [-128.0, 127.0], [-128.0, 127.0]]);
        assert_eq!(written(&lab)[1].as_dictionary().unwrap().get_array("Range").unwrap().len(), 4);

        for white in [[0.9505, 0.9, 1.089], [0.0, 1.0, 1.0], [1.0, 1.0, f64::NAN]] {
            assert!(ColorSpace::cal_gray(white, 1.0).validate().is_err());
        }
        assert!(ColorSpace::cal_gray(WHITE_D50, 0.0).validate().is_err());
        let lab =
            |black_point, range| ColorSpace::Lab { white_point: WHITE_D50, black_point, range }.validate().is_err();
        assert!(lab([-1.0, 0.0, 0.0], [[0.0, 1.0]; 2]));
        assert!(lab([0.0; 3], [[1.0, 0.0], [0.0, 1.0]]));
    }

    #[test]
    fn icc_based_space_is_shared() {
        let mut doc = DocumentBuilder::new();
        let a = doc.add_color_space(&ColorSpace::srgb().unwrap()).unwrap();
        let b = doc.add_color_space(&ColorSpace::srgb().unwrap()).unwrap();
        assert_eq!(a, b, "equal colour spaces are written once");
        assert!(a.object().as_reference().is_some());
        let lab = IccProfile::parse(synthetic(b"spac", b"Lab ", &[b"A2B0"])).unwrap();
        assert_eq!(ColorSpace::IccBased(lab).ranges()[1], [-128.0, 127.0], "Table 68");
    }

    #[test]
    fn indexed_spaces_8_6_6_3() {
        let table = vec![0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0xB5, 0x73, 0x42];
        let s = ColorSpace::Indexed { base: Box::new(ColorSpace::DeviceRgb), lookup: table.clone() };
        assert_eq!(s.ranges(), vec![[0.0, 4.0]]);
        assert_eq!(written(&s)[2], Object::Integer(4), "hival");
        let indexed = |base, lookup| ColorSpace::Indexed { base: Box::new(base), lookup }.validate();
        assert!(indexed(ColorSpace::DeviceRgb, table[..4].to_vec()).is_err(), "incomplete entry");
        assert!(indexed(ColorSpace::DeviceGray, vec![0; 257]).is_err(), "hival above 255");
        assert!(indexed(ColorSpace::DeviceGray, vec![]).is_err());
        assert!(indexed(s, vec![0]).is_err(), "Indexed base");
        assert!(indexed(ColorSpace::Pattern(None), vec![0]).is_err());
    }

    #[test]
    fn separation_8_6_6_4() {
        // EXAMPLE 2.
        let program = "{dup 0.84 mul exch 0.00 exch dup 0.44 mul exch 0.21 mul}";
        let logo = ColorSpace::Separation {
            name: name("LogoGreen"),
            alternate: Box::new(ColorSpace::DeviceCmyk),
            tint: Function::calculator(&[UNIT], &[UNIT; 4], program).unwrap(),
        };
        let a = written(&logo);
        assert_eq!(a[1], Object::Name(name("LogoGreen")));
        assert_eq!(a[2], Object::name("DeviceCMYK"));
        assert!(a[3].as_reference().is_some());
        let spot = ColorSpace::spot("Orange", ColorSpace::lab(WHITE_D50), &[65.0, 55.0, 75.0]).unwrap();
        let ColorSpace::Separation { tint, .. } = &spot else { panic!() };
        assert_eq!(tint.eval(&[0.0]).unwrap(), vec![100.0, 0.0, 0.0], "no ink is paper white");
        assert!(ColorSpace::spot("X", ColorSpace::DeviceRgb, &[1.0]).is_err(), "component count");
        assert!(ColorSpace::spot("", ColorSpace::DeviceRgb, &[1.0; 3]).is_err());
        assert!(ColorSpace::spot("X", logo, &[1.0]).is_err(), "special alternate space");
        let narrow = Function::Exponential { domain: [0.0, 0.5], c0: vec![0.0], c1: vec![1.0], n: 1.0, range: None };
        let s = ColorSpace::Separation { name: name("X"), alternate: Box::new(ColorSpace::DeviceGray), tint: narrow };
        assert!(s.validate().is_err(), "tints run to 1.0");
    }

    fn two_inks(names: [&str; 2], attributes: Option<DeviceNAttributes>) -> ColorSpace {
        ColorSpace::DeviceN(Box::new(DeviceN {
            names: names.map(name).to_vec(),
            alternate: ColorSpace::DeviceCmyk,
            // (black, orange) -> (0, orange / 2, orange, black)
            tint: Function::calculator(&[UNIT; 2], &[UNIT; 4], "{0 3 1 roll dup 0.5 mul exch 3 -1 roll}").unwrap(),
            attributes,
        }))
    }

    #[test]
    fn device_n_8_6_6_5() {
        let ColorSpace::DeviceN(n) = two_inks(["Black", "Orange"], None) else { panic!() };
        assert_eq!(n.tint.eval(&[0.25, 1.0]).unwrap(), vec![0.0, 0.5, 1.0, 0.25]);
        assert_eq!(two_inks(["Black", "Orange"], None).components(), 2);
        assert!(two_inks(["None", "None"], None).validate().is_ok());
        assert!(two_inks(["A", "A"], None).validate().is_err());
        assert!(two_inks(["A", "All"], None).validate().is_err());
        let orange = ColorSpace::spot("Orange", ColorSpace::DeviceCmyk, &[0.0, 0.5, 1.0, 0.0]).unwrap();
        let full = DeviceNAttributes {
            nchannel: true,
            colorants: vec![orange.clone()],
            process: Some((ColorSpace::DeviceCmyk, ["Cyan", "Magenta", "Yellow", "Black"].map(name).to_vec())),
            mixing_hints: Some(MixingHints {
                solidities: vec![(name("Orange"), 0.5)],
                printing_order: ["Black", "Orange"].map(name).to_vec(),
                dot_gain: vec![(name("Orange"), Function::linear(&[0.0], &[1.0]))],
            }),
        };
        let a = written(&two_inks(["Black", "Orange"], Some(full.clone())));
        let d = a[4].as_dictionary().unwrap();
        assert_eq!(d.get_name("Subtype").unwrap(), "NChannel");
        assert!(d.get_dictionary("Colorants").unwrap().contains_key("Orange"));
        assert_eq!(d.get_dictionary("Process").unwrap().get_array("Components").unwrap().len(), 4);
        assert!(d.get_dictionary("MixingHints").unwrap().contains_key("PrintingOrder"));

        let check = |names, a: DeviceNAttributes| two_inks(names, Some(a)).validate();
        let plain = DeviceNAttributes { mixing_hints: None, ..full.clone() };
        assert!(check(["Black", "Orange"], plain.clone()).is_ok());
        assert!(check(["Black", "Green"], plain.clone()).is_err(), "Green is not described");
        assert!(check(["Black", "None"], plain.clone()).is_err(), "None in NChannel");
        assert!(check(["Black", "Orange"], DeviceNAttributes { process: None, ..plain.clone() }).is_err());
        let rgb = Some((ColorSpace::DeviceRgb, ["R", "G", "B"].map(name).to_vec()));
        assert!(check(["R", "Orange"], DeviceNAttributes { process: rgb, ..plain.clone() }).is_err(), "part of RGB");
        let wrong = Some((ColorSpace::DeviceCmyk, vec![name("Black")]));
        assert!(check(["Black", "Orange"], DeviceNAttributes { process: wrong, ..plain.clone() }).is_err());
        let order = MixingHints { solidities: vec![(name("Orange"), 0.5)], ..MixingHints::default() };
        assert!(check(["Black", "Orange"], DeviceNAttributes { mixing_hints: Some(order), ..full }).is_err());
        let twice = DeviceNAttributes { colorants: vec![orange.clone(), orange], ..plain };
        assert!(check(["Black", "Orange"], twice).is_err());
    }

    #[test]
    fn color_operators_8_6_8() {
        let mut doc = DocumentBuilder::new();
        let mut r = Resources::default();
        let lab = r.add_color_space(&doc.add_color_space(&ColorSpace::lab(WHITE_D50)).unwrap());
        let rgb = r.add_color_space(&doc.add_color_space(&ColorSpace::DeviceRgb).unwrap());
        let under = ColorSpace::Pattern(Some(Box::new(ColorSpace::DeviceRgb)));
        let pattern = r.add_color_space(&doc.add_color_space(&under).unwrap());
        assert_eq!(*rgb.name(), "DeviceRGB");
        let p1 = name("P1");

        let mut c = ContentBuilder::new();
        c.fill_color_space(&lab).fill_color(&[50.0, -20.0, 30.0]);
        c.save().stroke_color_space(&rgb).stroke_color(&[0.0, 1.0, 0.0]).restore();
        c.fill_uncolored_pattern(&pattern, &[0.3, 0.75, 0.21], &p1);
        let text = String::from_utf8(c.finish().unwrap()).unwrap();
        assert!(text.contains("/CS1 cs\n50 -20 30 scn\n"), "{text}");
        assert!(text.contains("/DeviceRGB CS\n0 1 0 SCN\n"));
        assert!(text.contains("/CS2 cs\n0.3 0.75 0.21 /P1 scn\n"), "8.7.3.3 EXAMPLE 2: {text}");

        let fails = |f: &dyn Fn(&mut ContentBuilder)| {
            let mut c = ContentBuilder::new();
            f(&mut c);
            assert!(c.finish().is_err());
        };
        fails(&|c| {
            c.fill_color(&[0.0]);
        });
        fails(&|c| {
            c.fill_color_space(&lab).fill_color(&[0.0, 0.0]);
        });
        fails(&|c| {
            c.fill_color_space(&lab).fill_color(&[101.0, 0.0, 0.0]);
        });
        fails(&|c| {
            // Q restores the colour space as well.
            c.save().fill_color_space(&lab).restore().fill_color(&[1.0, 0.0, 0.0]);
        });
        fails(&|c| {
            c.fill_color_space(&lab).fill_pattern(&p1).fill_color(&[1.0, 0.0, 0.0]);
        });
        fails(&|c| {
            c.fill_uncolored_pattern(&rgb, &[0.0; 3], &p1);
        });
        fails(&|c| {
            c.fill_uncolored_pattern(&pattern, &[0.0], &p1);
        });
        fails(&|c| {
            c.move_to(0.0, 0.0).fill_color_space(&lab).stroke();
        });
    }

    #[test]
    fn default_color_spaces_8_6_5_6() {
        let mut doc = DocumentBuilder::new();
        let mut r = Resources::default();
        let mut set = |s: &ColorSpace| r.set_default_color_space(&doc.add_color_space(s).unwrap());
        set(&ColorSpace::srgb().unwrap()).unwrap();
        set(&ColorSpace::cal_gray(WHITE_D50, 1.8)).unwrap();
        assert!(set(&ColorSpace::srgb().unwrap()).is_err(), "already set");
        assert!(set(&ColorSpace::lab(WHITE_D50)).is_err());
        assert!(set(&two_inks(["A", "B"], None)).is_err());
        let d = r.to_dictionary();
        let spaces = d.get_dictionary("ColorSpace").unwrap();
        assert!(spaces.contains_key("DefaultRGB") && spaces.contains_key("DefaultGray"));
    }
}
