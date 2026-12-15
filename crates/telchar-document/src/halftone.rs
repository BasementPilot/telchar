//! Halftones (ISO 32000-2 10.6), and the functions of the graphics state for
//! the colours of a device: transfer functions (10.5), black generation and
//! undercolour removal (10.4.2.4).
//!
//! Telchar writes and reads them for production systems that need them. It
//! does not apply them, as it does not render pages.

use crate::builder::DocumentBuilder;
use crate::function::Function;
use crate::geometry::number;
use crate::reader::Document;
use crate::tags::Push;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result};
use std::collections::BTreeSet;

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// Checks that a function maps one number from 0 to 1 to one number in
/// `range`. The range is checked at some values.
fn check_unit_function(f: &Function, range: [f64; 2], what: &str) -> Result<()> {
    f.validate()?;
    let &[[low, high]] = f.domain().as_slice() else {
        return Err(bad(format!("{what} shall have one input")));
    };
    if f.outputs() != 1 || low > 0.0 || high < 1.0 {
        return Err(bad(format!("{what} shall map the interval from 0 to 1 to one number")));
    }
    for i in 0..=32 {
        let y = f.eval(&[f64::from(i) / 32.0])?;
        if !y.iter().all(|y| (range[0] - 1e-6..=range[1] + 1e-6).contains(y)) {
            return Err(bad(format!("{what} shall return values from {} to {}", range[0], range[1])));
        }
    }
    Ok(())
}

/// A black-generation or undercolour-removal function (`BG2`, `UCR2`).
#[derive(Debug, Clone, PartialEq)]
pub enum InkFunction {
    /// The function that was in effect at the start of the page.
    Default,
    /// Computes an amount of ink from the amount of black that the colour
    /// contains, 0 to 1: the amount of black, 0 to 1, or the amount by which
    /// the other inks are reduced, -1 to 1.
    Function(Function),
}

impl InkFunction {
    /// Writes `BG` or `UCR`; only `BG2` and `UCR2` can be `Default`.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder, d: &mut Dictionary, is_black: bool) -> Result<()> {
        let (key, newer, range) = if is_black { ("BG", "BG2", [0.0, 1.0]) } else { ("UCR", "UCR2", [-1.0, 1.0]) };
        match self {
            Self::Default => d.set(newer, Object::name("Default")),
            Self::Function(f) => {
                check_unit_function(f, range, key)?;
                d.set(key, f.write(doc)?);
            }
        }
        Ok(())
    }
}

/// A transfer function: it maps a colour component from 0 (dark) to 1 (light)
/// to the value for the device (10.5).
#[derive(Debug, Clone, PartialEq)]
pub enum TransferFunction {
    /// Changes nothing.
    Identity,
    /// A function from one number from 0 to 1 to another one.
    Function(Function),
}

impl TransferFunction {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Identity => Ok(()),
            Self::Function(f) => check_unit_function(f, [0.0, 1.0], "a transfer function"),
        }
    }

    fn write(&self, doc: &mut DocumentBuilder) -> Result<Object> {
        self.validate()?;
        match self {
            Self::Identity => Ok(Object::name("Identity")),
            Self::Function(f) => f.write(doc),
        }
    }
}

/// The transfer functions of a graphics state (`TR`, `TR2`). They are
/// deprecated since PDF 2.0; transfer functions of halftones are not.
#[derive(Debug, Clone, PartialEq)]
pub enum TransferFunctions {
    /// The functions that were in effect at the start of the page.
    Default,
    /// One function for all components.
    All(TransferFunction),
    /// Functions for red, green, blue and gray, or cyan, magenta, yellow and
    /// black.
    Components(Box<[TransferFunction; 4]>),
}

impl TransferFunctions {
    pub(crate) fn write(&self, doc: &mut DocumentBuilder, d: &mut Dictionary) -> Result<()> {
        match self {
            Self::Default => d.set("TR2", Object::name("Default")),
            Self::All(f) => d.set("TR", f.write(doc)?),
            Self::Components(f) => {
                d.set("TR", Object::Array(f.iter().map(|f| f.write(doc)).collect::<Result<_>>()?));
            }
        }
        Ok(())
    }
}

macro_rules! predefined {
    ($($name:ident $source:literal)*) => {
        /// The predefined spot functions (Table 126).
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[allow(missing_docs)]
        pub enum PredefinedSpot {
            $($name,)*
        }

        impl PredefinedSpot {
            /// All predefined spot functions.
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];

            /// The name in halftone dictionaries.
            #[must_use]
            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$name => stringify!($name),)*
                }
            }

            /// The program of a calculator function (7.10.5) with the same
            /// values.
            #[must_use]
            pub fn program(self) -> &'static str {
                match self {
                    $(Self::$name => $source,)*
                }
            }
        }
    };
}

predefined! {
    SimpleDot "{ dup mul exch dup mul add 1 exch sub }"
    InvertedSimpleDot "{ dup mul exch dup mul add 1 sub }"
    DoubleDot "{ 360 mul sin 2 div exch 360 mul sin 2 div add }"
    InvertedDoubleDot "{ 360 mul sin 2 div exch 360 mul sin 2 div add neg }"
    CosineDot "{ 180 mul cos exch 180 mul cos add 2 div }"
    Double "{ 360 mul sin 2 div exch 2 div 360 mul sin 2 div add }"
    InvertedDouble "{ 360 mul sin 2 div exch 2 div 360 mul sin 2 div add neg }"
    Line "{ exch pop abs neg }"
    LineX "{ pop }"
    LineY "{ exch pop }"
    Round "{ abs exch abs 2 copy add 1 le { dup mul exch dup mul add 1 exch sub } \
{ 1 sub dup mul exch 1 sub dup mul add 1 sub } ifelse }"
    Ellipse "{ abs exch abs 2 copy 3 mul exch 4 mul add 3 sub dup 0 lt \
{ pop dup mul exch 0.75 div dup mul add 4 div 1 exch sub } \
{ dup 1 gt { pop 1 exch sub dup mul exch 1 exch sub 0.75 div dup mul add 4 div 1 sub } \
{ 0.5 exch sub exch pop exch pop } ifelse } ifelse }"
    EllipseA "{ dup mul 0.9 mul exch dup mul add 1 exch sub }"
    InvertedEllipseA "{ dup mul 0.9 mul exch dup mul add 1 sub }"
    EllipseB "{ dup 5 mul 8 div mul exch dup mul exch add sqrt 1 exch sub }"
    EllipseC "{ dup mul exch dup mul 0.9 mul add 1 exch sub }"
    InvertedEllipseC "{ dup mul exch dup mul 0.9 mul add 1 sub }"
    Square "{ abs exch abs 2 copy lt { exch } if pop neg }"
    Cross "{ abs exch abs 2 copy gt { exch } if pop neg }"
    Rhomboid "{ abs exch abs 0.9 mul add 2 div }"
    Diamond "{ abs exch abs 2 copy add 0.75 le { dup mul exch dup mul add 1 exch sub } \
{ 2 copy add 1.23 le { 0.85 mul add 1 exch sub } \
{ 1 sub dup mul exch 1 sub dup mul add 1 sub } ifelse } ifelse }"
}

/// The order in which the pixels of a halftone cell change from black to
/// white (10.6.3).
#[derive(Debug, Clone, PartialEq)]
pub enum SpotFunction {
    /// One of the functions that every reader knows.
    Predefined(PredefinedSpot),
    /// A function of the position in the cell, two numbers from -1 to 1, with
    /// a value from -1 to 1. Low values turn white first.
    Function(Function),
    /// Names of functions, of which the reader takes the first one that it
    /// knows (PDF 2.0). They can be names that only some devices know.
    Names(Vec<Name>),
}

impl From<PredefinedSpot> for SpotFunction {
    fn from(spot: PredefinedSpot) -> Self {
        Self::Predefined(spot)
    }
}

impl SpotFunction {
    fn validate(&self) -> Result<()> {
        let f = match self {
            Self::Predefined(_) => return Ok(()),
            Self::Names(names) if names.is_empty() => {
                return Err(bad("SpotFunction needs at least one name (Table 128)"));
            }
            Self::Names(_) => return Ok(()),
            Self::Function(f) => f,
        };
        f.validate()?;
        let domain = f.domain();
        let is_covered = domain.len() == 2 && domain.iter().all(|d| d[0] <= -1.0 && d[1] >= 1.0);
        if !is_covered || f.outputs() != 1 {
            return Err(bad("a spot function maps two numbers from -1 to 1 to one number (10.6.3)"));
        }
        for i in 0..81 {
            let values = f.eval(&[f64::from(i % 9) / 4.0 - 1.0, f64::from(i / 9) / 4.0 - 1.0])?;
            if values.iter().any(|v| !(-1.0 - 1e-6..=1.0 + 1e-6).contains(v)) {
                return Err(bad("a spot function shall return numbers from -1 to 1 (10.6.3)"));
            }
        }
        Ok(())
    }

    fn write(&self, doc: &mut DocumentBuilder) -> Result<Object> {
        Ok(match self {
            Self::Predefined(spot) => Object::name(spot.name()),
            Self::Function(f) => f.write(doc)?,
            Self::Names(names) => Object::Array(names.iter().cloned().map(Object::Name).collect()),
        })
    }
}

/// How a halftone turns gray levels into dots (Table 127).
#[derive(Debug, Clone, PartialEq)]
pub enum Screen {
    /// Type 1: cells with a spot function.
    Spot {
        /// Cells per inch.
        frequency: f64,
        /// Counterclockwise rotation in degrees, relative to the device.
        angle: f64,
        /// The order of the pixels in a cell.
        function: SpotFunction,
        /// Whether frequency and angle shall be as exact as possible.
        accurate: bool,
    },
    /// Type 6: threshold values for a rectangle of device pixels, row by
    /// row. Pixels with a lower gray level become black.
    Threshold {
        /// Pixels in a row.
        width: u32,
        /// The number of rows.
        height: u32,
        /// One value per pixel.
        values: Vec<u8>,
    },
    /// Type 10: threshold values for two squares, which together make a cell
    /// with an angle (Figure 66).
    AngledThreshold {
        /// The side of the first square in device pixels.
        x_square: u32,
        /// The side of the second one.
        y_square: u32,
        /// The values of the first square, then those of the second one.
        values: Vec<u8>,
    },
    /// Type 16: threshold values with 16 bits for one or two rectangles.
    Threshold16 {
        /// Width and height of the first rectangle.
        size: (u32, u32),
        /// Width and height of the second one.
        second: Option<(u32, u32)>,
        /// The values of the first rectangle, then those of the second one.
        values: Vec<u16>,
    },
    /// Type 5: a halftone for each colourant.
    Colorants {
        /// Names of colourants and their halftones: `Cyan`, `Red`, `Gray`
        /// and so on, or names of spot colours. Halftones of spot colours
        /// need a transfer function, and then the default one as well.
        colorants: Vec<(Name, Halftone)>,
        /// The halftone for all others.
        default: Box<Halftone>,
    },
}

/// A halftone dictionary (10.6.5).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Halftone {
    /// `HalftoneName`: a halftone that the device may know by this name. If
    /// it does not, the rest counts.
    pub name: Option<Vec<u8>>,
    /// The screen. It can only be missing if there is a name.
    pub screen: Option<Screen>,
    /// Overrides the transfer function of the graphics state. Not for
    /// [`Screen::Colorants`], whose halftones have their own ones.
    pub transfer: Option<TransferFunction>,
}

impl From<Screen> for Halftone {
    fn from(screen: Screen) -> Self {
        Self { screen: Some(screen), ..Self::default() }
    }
}

/// The colour components of device colour spaces (10.6.5.6).
const PRIMARY: [&str; 8] = ["Gray", "Red", "Green", "Blue", "Cyan", "Magenta", "Yellow", "Black"];
/// The other keys of a Type 5 halftone (Table 132).
const RESERVED: [&str; 4] = ["Type", "HalftoneType", "HalftoneName", "Default"];

impl Halftone {
    /// A screen with a predefined spot function (Type 1).
    #[must_use]
    pub fn spot(frequency: f64, angle: f64, function: PredefinedSpot) -> Self {
        Screen::Spot { frequency, angle, function: function.into(), accurate: false }.into()
    }

    /// Sets the transfer function.
    #[must_use]
    pub fn with_transfer(mut self, transfer: TransferFunction) -> Self {
        self.transfer = Some(transfer);
        self
    }

    /// Checks the constraints of Tables 128 to 132.
    pub fn validate(&self) -> Result<()> {
        if let Some(transfer) = &self.transfer {
            transfer.validate()?;
        }
        let Some(screen) = &self.screen else {
            let is_named = self.name.is_some();
            return if is_named { Ok(()) } else { Err(bad("a halftone needs a type or a HalftoneName (10.6.5.1)")) };
        };
        match screen {
            Screen::Spot { frequency, angle, function, .. } => {
                if !(frequency.is_finite() && *frequency > 0.0 && angle.is_finite()) {
                    return Err(bad("Frequency shall be positive and Angle finite (Table 128)"));
                }
                function.validate()
            }
            Screen::Threshold { width, height, values } => check_array(values.len(), &[(*width, *height)], "10.6.5.3"),
            Screen::AngledThreshold { x_square: x, y_square: y, values } => {
                check_array(values.len(), &[(*x, *x), (*y, *y)], "10.6.5.4")
            }
            Screen::Threshold16 { size, second, values } => {
                let rectangles: Vec<_> = std::iter::once(*size).chain(*second).collect();
                check_array(values.len(), &rectangles, "10.6.5.5")
            }
            Screen::Colorants { colorants, default } => self.validate_colorants(colorants, default),
        }
    }

    fn validate_colorants(&self, colorants: &[(Name, Self)], default: &Self) -> Result<()> {
        if self.transfer.is_some() {
            return Err(bad("the colourants of a Type 5 halftone have transfer functions, not itself (Table 132)"));
        }
        let mut seen = BTreeSet::new();
        for (name, halftone) in colorants {
            let text = String::from_utf8_lossy(name.as_bytes());
            if RESERVED.contains(&&*text) || !seen.insert(name.as_bytes()) {
                return Err(bad(format!("{text} is not possible as a colourant, or is there twice (Table 132)")));
            }
            if !PRIMARY.contains(&&*text) && halftone.transfer.is_none() {
                return Err(bad(format!("the halftone of the colourant {text} needs a TransferFunction (10.5)")));
            }
            if !PRIMARY.contains(&&*text) && default.transfer.is_none() {
                return Err(bad(format!("with the colourant {text}, Default needs a TransferFunction (Table 132)")));
            }
        }
        for halftone in colorants.iter().map(|(_, h)| h).chain([default]) {
            if matches!(halftone.screen, Some(Screen::Colorants { .. })) {
                return Err(bad("the halftones of a Type 5 halftone shall not be of Type 5 (10.6.5.6)"));
            }
            halftone.validate()?;
        }
        Ok(())
    }

    fn write(&self, doc: &mut DocumentBuilder) -> Result<ObjectId> {
        let mut d = Dictionary::new().with("Type", Object::name("Halftone"));
        if let Some(name) = &self.name {
            d.set("HalftoneName", PdfString::literal(name.clone()));
        }
        if let Some(transfer) = &self.transfer {
            d.set("TransferFunction", transfer.write(doc)?);
        }
        let mut sizes: Vec<(&'static str, u32)> = Vec::new();
        let (kind, data) = match &self.screen {
            None => return Ok(doc.add_object(d)),
            Some(Screen::Spot { frequency, angle, function, accurate }) => {
                d.set("Frequency", number(*frequency));
                d.set("Angle", number(*angle));
                d.set("SpotFunction", function.write(doc)?);
                if *accurate {
                    d.set("AccurateScreens", true);
                }
                (1, None)
            }
            Some(Screen::Threshold { width, height, values }) => {
                sizes.extend([("Width", *width), ("Height", *height)]);
                (6, Some(values.clone()))
            }
            Some(Screen::AngledThreshold { x_square, y_square, values }) => {
                sizes.extend([("Xsquare", *x_square), ("Ysquare", *y_square)]);
                (10, Some(values.clone()))
            }
            Some(Screen::Threshold16 { size, second, values }) => {
                sizes.extend([("Width", size.0), ("Height", size.1)]);
                if let Some((width, height)) = *second {
                    sizes.extend([("Width2", width), ("Height2", height)]);
                }
                (16, Some(values.iter().flat_map(|v| v.to_be_bytes()).collect()))
            }
            Some(Screen::Colorants { colorants, default }) => {
                for (name, halftone) in colorants {
                    d.insert(name.clone(), halftone.write(doc)?);
                }
                d.set("Default", default.write(doc)?);
                (5, None)
            }
        };
        d.set("HalftoneType", kind);
        for (key, value) in sizes {
            d.set(key, value);
        }
        Ok(match data {
            Some(data) => doc.add_stream(d, &data),
            None => doc.add_object(d),
        })
    }
}

/// Checks the number of threshold values for rectangles of these sizes.
fn check_array(given: usize, rectangles: &[(u32, u32)], clause: &str) -> Result<()> {
    if rectangles.iter().any(|&(width, height)| width == 0 || height == 0) {
        return Err(bad(format!("the sizes of a threshold array shall be positive ({clause})")));
    }
    let needed: u128 = rectangles.iter().map(|&(width, height)| u128::from(width) * u128::from(height)).sum();
    if needed != given as u128 {
        return Err(bad(format!("{given} threshold values given, {needed} needed ({clause})")));
    }
    Ok(())
}

/// The halftone of a graphics state (`HT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurrentHalftone {
    /// The halftone that was in effect at the start of the page.
    Default,
    /// A halftone from [`DocumentBuilder::add_halftone`].
    Halftone(ObjectId),
}

impl CurrentHalftone {
    pub(crate) fn write(self, doc: &DocumentBuilder) -> Result<Object> {
        match self {
            Self::Default => Ok(Object::name("Default")),
            Self::Halftone(id) => {
                let halftone = doc.object(id).and_then(IndirectBody::dictionary);
                if halftone.is_none_or(|d| !d.has_type("Halftone")) {
                    return Err(bad("HT shall be a halftone (Table 57)"));
                }
                Ok(id.into())
            }
        }
    }
}

impl DocumentBuilder {
    /// Adds a halftone (10.6.5), to be selected with the field `halftone` of
    /// [`ExtGState`](crate::graphics::ExtGState).
    pub fn add_halftone(&mut self, halftone: &Halftone) -> Result<ObjectId> {
        halftone.validate()?;
        halftone.write(self)
    }
}

impl Document<'_> {
    /// Reads a halftone (10.6.5): a dictionary or stream, or a reference to
    /// one. It is checked like one to be written.
    pub fn halftone(&self, object: &Object) -> Result<Halftone> {
        let halftone = self.read_halftone(object, true)?;
        halftone.validate()?;
        Ok(halftone)
    }

    fn read_halftone(&self, object: &Object, is_outermost: bool) -> Result<Halftone> {
        let body = match object {
            Object::Reference(id) => self.file().get(*id)?,
            other => Some(other.clone().into()),
        };
        let (dict, stream) = match body {
            Some(IndirectBody::Stream(stream)) => (stream.dict.clone(), Some(stream)),
            Some(IndirectBody::Object(Object::Dictionary(dict))) => (dict, None),
            _ => return Err(bad("a halftone shall be a dictionary or a stream (10.6.5.1)")),
        };
        let get = |key: &str| dict.get(key).map_or(Ok(Object::Null), |o| self.file().resolve(o));
        let real = |key: &str| {
            let missing = || bad(format!("a halftone needs the number {key} (10.6.5)"));
            get(key)?.as_number().ok_or_else(missing)
        };
        let size = |key: &str| {
            let missing = || bad(format!("a halftone needs the positive integer {key} (10.6.5)"));
            get(key)?.as_integer().and_then(|v| u32::try_from(v).ok()).ok_or_else(missing)
        };
        let data = || match &stream {
            Some(stream) => self.stream_data(stream),
            None => Err(bad("a halftone with a threshold array shall be a stream (10.6.5.1)")),
        };
        let name = match get("HalftoneName")? {
            Object::Null => None,
            Object::String(name) => Some(name.as_bytes().to_vec()),
            _ => return Err(bad("HalftoneName shall be a string (10.6.5)")),
        };
        let transfer = match dict.get("TransferFunction") {
            None | Some(Object::Null) => None,
            Some(f) => Some(self.transfer_function(f)?),
        };
        let screen = match get("HalftoneType")? {
            Object::Null if name.is_some() => None,
            Object::Integer(1) => Some(Screen::Spot {
                frequency: real("Frequency")?,
                angle: real("Angle")?,
                function: self.spot_function(dict.get("SpotFunction").unwrap_or(&Object::Null))?,
                accurate: get("AccurateScreens")? == Object::Boolean(true),
            }),
            Object::Integer(5) if is_outermost => {
                let mut colorants = Vec::new();
                for (key, value) in dict.iter() {
                    if RESERVED.iter().all(|reserved| key.as_bytes() != reserved.as_bytes()) {
                        colorants.push((key.clone(), self.read_halftone(value, false)?));
                    }
                }
                let default = dict.get("Default").ok_or_else(|| bad("a Type 5 halftone needs Default (Table 132)"))?;
                Some(Screen::Colorants { colorants, default: Box::new(self.read_halftone(default, false)?) })
            }
            Object::Integer(5) => {
                return Err(bad("the halftones of a Type 5 halftone shall not be of Type 5 (10.6.5.6)"));
            }
            Object::Integer(6) => {
                Some(Screen::Threshold { width: size("Width")?, height: size("Height")?, values: data()? })
            }
            Object::Integer(10) => Some(Screen::AngledThreshold {
                x_square: size("Xsquare")?,
                y_square: size("Ysquare")?,
                values: data()?,
            }),
            Object::Integer(16) => {
                let second = if dict.contains_key("Width2") || dict.contains_key("Height2") {
                    Some((size("Width2")?, size("Height2")?))
                } else {
                    None
                };
                let data = data()?;
                let (values, []) = data.as_chunks::<2>() else {
                    return Err(bad("threshold values of 16 bits need two bytes each (10.6.5.5)"));
                };
                let values = values.iter().map(|v| u16::from_be_bytes(*v)).collect();
                Some(Screen::Threshold16 { size: (size("Width")?, size("Height")?), second, values })
            }
            _ => return Err(bad("HalftoneType shall be 1, 5, 6, 10 or 16 (Table 127)")),
        };
        Ok(Halftone { name, screen, transfer })
    }

    fn spot_function(&self, object: &Object) -> Result<SpotFunction> {
        match self.file().resolve(object)? {
            Object::Name(name) => {
                let known = PredefinedSpot::ALL.iter().find(|spot| name.as_bytes() == spot.name().as_bytes());
                Ok(known.map_or_else(|| SpotFunction::Names(vec![name]), |spot| SpotFunction::Predefined(*spot)))
            }
            Object::Array(items) => {
                let mut names = Vec::with_capacity(items.len());
                for item in &items {
                    match self.file().resolve(item)? {
                        Object::Name(name) => names.push(name),
                        _ => return Err(bad("an array as SpotFunction shall consist of names (Table 128)")),
                    }
                }
                Ok(SpotFunction::Names(names))
            }
            _ => self.function(object).map(SpotFunction::Function),
        }
    }

    fn transfer_function(&self, object: &Object) -> Result<TransferFunction> {
        match self.file().resolve(object)? {
            Object::Name(name) if name.as_bytes() == b"Identity" => Ok(TransferFunction::Identity),
            Object::Name(_) => Err(bad("the only name of a transfer function is Identity (10.5)")),
            _ => self.function(object).map(TransferFunction::Function),
        }
    }

    /// Checks the entries of a graphics state parameter dictionary that this
    /// module is about (Table 57).
    pub(crate) fn check_device_state(&self, d: &Dictionary, push: &mut Push<'_>) {
        let is_default = |o: &Object| matches!(self.file().resolve(o), Ok(Object::Name(n)) if n == "Default");
        for (key, range) in [("BG", [0.0, 1.0]), ("BG2", [0.0, 1.0]), ("UCR", [-1.0, 1.0]), ("UCR2", [-1.0, 1.0])] {
            let Some(value) = d.get(key).filter(|o| !(key.ends_with('2') && is_default(o))) else { continue };
            if let Err(e) = self.function(value).and_then(|f| check_unit_function(&f, range, key)) {
                push("10.4.2.4", format!("{key}: {}", e.message));
            }
        }
        for key in ["TR", "TR2"] {
            let Some(value) = d.get(key).filter(|o| !(key == "TR2" && is_default(o))) else { continue };
            let functions = match self.file().resolve(value) {
                Ok(Object::Array(items)) => {
                    if items.len() != 4 {
                        push("10.5", format!("{key} shall be one function or an array of four (Table 57)"));
                    }
                    items
                }
                _ => vec![value.clone()],
            };
            for f in &functions {
                if let Err(e) = self.transfer_function(f).and_then(|f| f.validate()) {
                    push("10.5", format!("{key}: {}", e.message));
                }
            }
        }
        if let Some(value) = d.get("HT").filter(|o| !is_default(o))
            && let Err(e) = self.halftone(value)
        {
            push("10.6.5", format!("HT: {}", e.message));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formulas of Table 126, compared with the programs.
    fn formula(spot: PredefinedSpot, x: f64, y: f64) -> f64 {
        use PredefinedSpot as P;
        let sin = |degrees: f64| degrees.to_radians().sin();
        let cos = |degrees: f64| degrees.to_radians().cos();
        let (a, b) = (x.abs(), y.abs());
        let corner = (a - 1.0).powi(2) + (b - 1.0).powi(2) - 1.0;
        match spot {
            P::SimpleDot => 1.0 - (x * x + y * y),
            P::InvertedSimpleDot => x * x + y * y - 1.0,
            P::DoubleDot => f64::midpoint(sin(360.0 * x), sin(360.0 * y)),
            P::InvertedDoubleDot => -f64::midpoint(sin(360.0 * x), sin(360.0 * y)),
            P::CosineDot => f64::midpoint(cos(180.0 * x), cos(180.0 * y)),
            P::Double => f64::midpoint(sin(180.0 * x), sin(360.0 * y)),
            P::InvertedDouble => -f64::midpoint(sin(180.0 * x), sin(360.0 * y)),
            P::Line => -b,
            P::LineX => x,
            P::LineY => y,
            P::Round if a + b <= 1.0 => 1.0 - (x * x + y * y),
            P::Round => corner,
            P::Ellipse => {
                let w = 3.0 * a + 4.0 * b - 3.0;
                if w < 0.0 {
                    1.0 - (x * x + (b / 0.75).powi(2)) / 4.0
                } else if w > 1.0 {
                    ((1.0 - a).powi(2) + ((1.0 - b) / 0.75).powi(2)) / 4.0 - 1.0
                } else {
                    0.5 - w
                }
            }
            P::EllipseA => 1.0 - (x * x + 0.9 * y * y),
            P::InvertedEllipseA => x * x + 0.9 * y * y - 1.0,
            P::EllipseB => 1.0 - (x * x + 5.0 / 8.0 * y * y).sqrt(),
            P::EllipseC => 1.0 - (0.9 * x * x + y * y),
            P::InvertedEllipseC => 0.9 * x * x + y * y - 1.0,
            P::Square => -a.max(b),
            P::Cross => -a.min(b),
            P::Rhomboid => f64::midpoint(0.9 * a, b),
            P::Diamond if a + b <= 0.75 => 1.0 - (x * x + y * y),
            P::Diamond if a + b <= 1.23 => 1.0 - (0.85 * a + b),
            P::Diamond => corner,
        }
    }

    #[test]
    fn predefined_spot_functions() {
        assert_eq!(PredefinedSpot::ALL.len(), 21);
        for &spot in PredefinedSpot::ALL {
            let f = Function::calculator(&[[-1.0, 1.0]; 2], &[[-1.0, 1.0]], spot.program()).unwrap();
            SpotFunction::Function(f.clone()).validate().unwrap();
            for (x, y) in [(0.1, 0.2), (-0.3, 0.9), (0.55, -0.4), (-0.95, -0.85), (0.0, 0.0), (0.6, 0.5), (0.4, 0.45)] {
                let (got, want) = (f.eval(&[x, y]).unwrap()[0], formula(spot, x, y).clamp(-1.0, 1.0));
                assert!((got - want).abs() < 1e-9, "{spot:?} at {x} {y}: {got}, {want}");
            }
        }
    }
}
