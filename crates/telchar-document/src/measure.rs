//! Measurement properties (ISO 32000-2 12.9): the scale of drawings, measured
//! values as text, and viewports. Maps are in [`crate::geospatial`].
//!
//! ```
//! use telchar_document::{Annotation, Document, DocumentBuilder, PageBuilder, Rect, RectilinearMeasure, Viewport};
//!
//! // 1 cm on paper is 1 m, and 1 cm has 72 / 2.54 units.
//! let scale = RectilinearMeasure::uniform("1 cm = 1 m", "m", 2.54 / 72.0);
//! let mut doc = DocumentBuilder::new();
//! let mut page = PageBuilder::new(Rect::a4());
//! let wall = [(100.0, 100.0), (100.0 + 360.0 / 2.54, 100.0)];
//! assert_eq!(scale.ruler().distance_text(&wall).unwrap(), "5 m");
//! page.add_viewport(Viewport::new(Rect::new(50.0, 50.0, 500.0, 700.0)).with_measure(scale.clone()));
//! // The contents of the annotation are the measured length.
//! page.add_annotation(&mut doc, Annotation::line(wall[0], wall[1]).with_measure(scale))?;
//! doc.add_page(page)?;
//! let bytes = doc.finish()?;
//!
//! let read = Document::open(&bytes)?;
//! let page = &read.pages()?[0];
//! assert_eq!(read.viewports(page)?.len(), 1);
//! assert_eq!(read.annotations(page)?[0].contents.as_deref(), Some("5 m"));
//! assert!(read.check().is_empty());
//! # Ok::<(), telchar_syntax::Error>(())
//! ```

use crate::annotation::{Annotation, AnnotationKind, CurveKind, CurvedShape, Point};
use crate::builder::{DocumentBuilder, PageBuilder};
use crate::geometry::{Rect, number};
use crate::geospatial::{GeoMeasure, PointData};
use crate::structure::err;
use telchar_file::Version;
use telchar_syntax::{Dictionary, Object, ObjectId, Result, encode_text_string};

/// Most decimal places that can be shown.
pub(crate) const MAX_DECIMALS: u32 = 12;

/// How the fractional part of a value is shown (`F` and `D`, Table 268).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FractionStyle {
    /// With up to this many decimal places, at most 12.
    Decimals(u32),
    /// As a fraction with this denominator, such as `5/8`.
    Denominator(u32),
    /// Rounded to a whole number.
    Round,
    /// Cut off to a whole number.
    Truncate,
}

/// How values in one unit are shown (Table 268).
#[derive(Debug, Clone, PartialEq)]
pub struct NumberFormat {
    /// `U`: the label of the unit.
    pub unit: String,
    /// `C`: how many of this unit are in one of the previous format. For the
    /// first format, see [`RectilinearMeasure`].
    pub factor: f64,
    /// How the fraction is shown. Only that of the last format matters.
    pub fraction: FractionStyle,
    /// `FD`: whether zeros at the end of decimals are kept, and fractions not
    /// reduced.
    pub exact: bool,
    /// `RT`: the text between thousands, a comma by default.
    pub thousands: String,
    /// `RD`: the decimal separator, a period by default.
    pub decimal: String,
    /// `PS`: the text before the label, a space by default.
    pub before_unit: String,
    /// `SS`: the text after the label, a space by default.
    pub after_unit: String,
    /// `O`: whether the label is in front of the value.
    pub unit_first: bool,
}

impl NumberFormat {
    /// A format with up to two decimal places, the default of the standard.
    #[must_use]
    pub fn new(unit: impl Into<String>, factor: f64) -> Self {
        Self {
            unit: unit.into(),
            factor,
            fraction: FractionStyle::Decimals(2),
            exact: false,
            thousands: ",".into(),
            decimal: ".".into(),
            before_unit: " ".into(),
            after_unit: " ".into(),
            unit_first: false,
        }
    }

    /// Sets how the fractional part is shown.
    #[must_use]
    pub fn with_fraction(mut self, fraction: FractionStyle) -> Self {
        self.fraction = fraction;
        self
    }

    /// Keeps zeros at the end of decimals, and does not reduce fractions.
    #[must_use]
    pub fn exact(mut self) -> Self {
        self.exact = true;
        self
    }

    /// Sets the text between thousands, which may be empty, and the decimal
    /// separator.
    #[must_use]
    pub fn with_separators(mut self, thousands: impl Into<String>, decimal: impl Into<String>) -> Self {
        self.thousands = thousands.into();
        self.decimal = decimal.into();
        self
    }

    /// Sets the text before and after the label.
    #[must_use]
    pub fn with_spacing(mut self, before: impl Into<String>, after: impl Into<String>) -> Self {
        self.before_unit = before.into();
        self.after_unit = after.into();
        self
    }

    /// Puts the label in front of the value.
    #[must_use]
    pub fn with_unit_first(mut self) -> Self {
        self.unit_first = true;
        self
    }

    fn to_dictionary(&self) -> Result<Dictionary> {
        if !self.factor.is_finite() || self.factor <= 0.0 {
            return Err(err("the conversion factor of a number format shall be positive"));
        }
        let mut d = Dictionary::new()
            .with("Type", Object::name("NumberFormat"))
            .with("U", encode_text_string(&self.unit))
            .with("C", number(self.factor));
        match self.fraction {
            FractionStyle::Decimals(0) | FractionStyle::Round => d.set("F", Object::name("R")),
            FractionStyle::Decimals(2) => {}
            FractionStyle::Decimals(places) if places <= MAX_DECIMALS => {
                d.set("D", Object::Integer(10i64.pow(places)));
            }
            FractionStyle::Decimals(_) => return Err(err("a number format has too many decimal places")),
            FractionStyle::Denominator(0) => return Err(err("a denominator shall be positive (Table 268)")),
            FractionStyle::Denominator(denominator) => {
                d.set("F", Object::name("F"));
                d.set("D", Object::Integer(denominator.into()));
            }
            FractionStyle::Truncate => d.set("F", Object::name("T")),
        }
        if self.exact {
            d.set("FD", true);
        }
        let texts = [
            ("RT", &self.thousands, ","),
            ("RD", &self.decimal, "."),
            ("PS", &self.before_unit, " "),
            ("SS", &self.after_unit, " "),
        ];
        for (key, text, default) in texts {
            if text != default {
                d.set(key, encode_text_string(text));
            }
        }
        if self.unit_first {
            d.set("O", Object::name("P"));
        }
        Ok(d)
    }

    /// A value with its label. `fraction` comes from [`NumberFormat::split`].
    fn text(&self, whole: f64, fraction: &str, sign: &str) -> String {
        let mut value = sign.to_owned();
        let has_slash = !fraction.is_empty() && matches!(self.fraction, FractionStyle::Denominator(_));
        if !has_slash || whole > 0.0 {
            let digits = format!("{whole:.0}");
            for (index, digit) in digits.chars().enumerate() {
                if index > 0 && (digits.len() - index).is_multiple_of(3) {
                    value.push_str(&self.thousands);
                }
                value.push(digit);
            }
            if has_slash {
                value.push(' ');
            }
        }
        value.push_str(fraction);
        let label = format!("{}{}{}", self.before_unit, self.unit, self.after_unit);
        if self.unit_first { label + &value } else { value + &label }
    }

    /// Splits a positive value into a whole number and the text of its
    /// fraction.
    fn split(&self, value: f64) -> (f64, String) {
        let whole = value.trunc();
        match self.fraction {
            FractionStyle::Round | FractionStyle::Decimals(0) => (value.round(), String::new()),
            FractionStyle::Truncate => (whole, String::new()),
            FractionStyle::Decimals(places) => {
                let text = format!("{value:.*}", places.min(MAX_DECIMALS) as usize);
                let Some((integer, mut decimals)) = text.split_once('.') else {
                    return (value.round(), String::new());
                };
                if !self.exact {
                    decimals = decimals.trim_end_matches('0');
                }
                let separator = if self.decimal.is_empty() { "." } else { self.decimal.as_str() };
                let fraction = if decimals.is_empty() { String::new() } else { format!("{separator}{decimals}") };
                (integer.parse().unwrap_or(whole), fraction)
            }
            FractionStyle::Denominator(denominator) => {
                let denominator = denominator.max(1);
                let parts = ((value - whole) * f64::from(denominator)).round() as u32;
                match parts {
                    0 => (whole, String::new()),
                    _ if parts >= denominator => (whole + 1.0, String::new()),
                    _ => {
                        let divisor = if self.exact { 1 } else { greatest_divisor(parts, denominator) };
                        (whole, format!("{}/{}", parts / divisor, denominator / divisor))
                    }
                }
            }
        }
    }
}

fn greatest_divisor(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// The nearest whole number if the difference only comes from calculating
/// with floating-point numbers.
fn snapped(value: f64) -> f64 {
    let whole = value.round();
    if (value - whole).abs() <= 1e-9 * whole.abs().max(1.0) { whole } else { value }
}

/// Formats a value with a number format array (12.9.2). `value` is in the
/// units that the factor of the first format converts. Returns `None` if
/// there is no format or the value is not finite.
///
/// ```
/// use telchar_document::{FractionStyle, NumberFormat, format_measurement};
///
/// let formats = [
///     NumberFormat::new("mi", 1.0),
///     NumberFormat::new("ft", 5280.0),
///     NumberFormat::new("in", 12.0).with_fraction(FractionStyle::Denominator(8)),
/// ];
/// assert_eq!(format_measurement(1.4505, &formats).unwrap(), "1 mi 2,378 ft 7 5/8 in");
/// ```
#[must_use]
pub fn format_measurement(value: f64, formats: &[NumberFormat]) -> Option<String> {
    let last = formats.last()?;
    let mut rest = value.abs();
    let mut values: Vec<f64> = Vec::with_capacity(formats.len());
    for format in formats {
        let converted = snapped(rest * format.factor);
        if !converted.is_finite() {
            return None;
        }
        values.push(converted);
        rest = converted.fract();
        // Nothing is left for smaller units.
        if rest == 0.0 {
            break;
        }
    }
    // The last unit is rounded. That can complete one of the larger unit:
    // 11.99 in are 1 ft, not 12 in.
    let mut fraction = String::new();
    if values.len() == formats.len()
        && let Some(value) = values.last_mut()
    {
        (*value, fraction) = last.split(*value);
    }
    while values.len() > 1
        && let Some(&value) = values.last()
        && value > 0.0
        && value >= snapped(formats[values.len() - 1].factor)
    {
        values.pop();
        fraction.clear();
        if let Some(larger) = values.last_mut() {
            *larger = larger.trunc() + 1.0;
        }
    }
    let is_zero = !fraction.contains(|c| matches!(c, '1'..='9')) && values.iter().all(|v| v.trunc() == 0.0);
    let mut out = String::new();
    for (index, (format, number)) in formats.iter().zip(&values).enumerate() {
        let fraction = if index + 1 == values.len() { fraction.as_str() } else { "" };
        let sign = if index == 0 && value < 0.0 && !is_zero { "-" } else { "" };
        out.push_str(&format.text(number.trunc(), fraction, sign));
    }
    // The spaces around labels separate them from what follows.
    Some(out.trim().to_owned())
}

/// A coordinate system whose axes are perpendicular and linear (Table 267),
/// as in technical drawings.
///
/// The first format of `x` has the factor from units of the page to the
/// largest unit, for example from 1/72 inch to metres. The first formats of
/// the others convert what results from it: `distance` lengths, `area` areas
/// in its square, `angle` degrees, and `slope` the quotient of `y` and `x`.
#[derive(Debug, Clone, PartialEq)]
pub struct RectilinearMeasure {
    /// `R`: the scale as text, such as `1 cm = 1 m`.
    pub ratio: String,
    /// `X`: changes along the x axis, and along the y axis without `y`.
    pub x: Vec<NumberFormat>,
    /// `Y`: changes along the y axis, if its scale or unit is different.
    pub y: Vec<NumberFormat>,
    /// `D`: distances.
    pub distance: Vec<NumberFormat>,
    /// `A`: areas.
    pub area: Vec<NumberFormat>,
    /// `T`: angles. May be empty.
    pub angle: Vec<NumberFormat>,
    /// `S`: slopes. May be empty.
    pub slope: Vec<NumberFormat>,
    /// `O`: the origin of the coordinate system on the page. By default the
    /// first corner of the viewport.
    pub origin: Option<Point>,
    /// `CYX`: how many of the largest units of `x` are one of `y`. Without
    /// it, a measure with `y` has no distances, areas and angles.
    pub y_to_x: Option<f64>,
}

impl RectilinearMeasure {
    /// The same scale in all directions with one unit: `factor` units of
    /// length are one unit of the page. Angles are in degrees.
    #[must_use]
    pub fn uniform(ratio: impl Into<String>, unit: &str, factor: f64) -> Self {
        Self {
            ratio: ratio.into(),
            x: vec![NumberFormat::new(unit, factor)],
            y: Vec::new(),
            distance: vec![NumberFormat::new(unit, 1.0)],
            area: vec![NumberFormat::new(format!("{unit}\u{B2}"), 1.0)],
            angle: vec![NumberFormat::new("\u{B0}", 1.0).with_spacing("", " ")],
            slope: Vec::new(),
            origin: None,
            y_to_x: None,
        }
    }

    /// Replaces the formats of distances. The first one converts from the
    /// unit of `x`.
    #[must_use]
    pub fn with_distance(mut self, formats: impl Into<Vec<NumberFormat>>) -> Self {
        self.distance = formats.into();
        self
    }

    /// Replaces the formats of areas. The first one converts from the square
    /// of the unit of `x`.
    #[must_use]
    pub fn with_area(mut self, formats: impl Into<Vec<NumberFormat>>) -> Self {
        self.area = formats.into();
        self
    }

    /// Uses another scale or unit along the y axis. `to_x` is how many of the
    /// largest units of `x` are one of `y`; `None` if they cannot be
    /// compared, such as time and temperature.
    #[must_use]
    pub fn with_y(mut self, formats: impl Into<Vec<NumberFormat>>, to_x: Option<f64>) -> Self {
        self.y = formats.into();
        self.y_to_x = to_x;
        self
    }

    /// Sets the origin of the coordinate system on the page.
    #[must_use]
    pub fn with_origin(mut self, x: f64, y: f64) -> Self {
        self.origin = Some((x, y));
        self
    }

    /// Measures with the axes of the page, for annotations. For a viewport,
    /// see [`Viewport::ruler`].
    #[must_use]
    pub fn ruler(&self) -> Ruler<'_> {
        Ruler { measure: self, origin: self.origin.unwrap_or((0.0, 0.0)), x_axis: (1.0, 0.0) }
    }

    fn to_dictionary(&self) -> Result<Dictionary> {
        let mut d = Dictionary::new()
            .with("Type", Object::name("Measure"))
            .with("Subtype", Object::name("RL"))
            .with("R", encode_text_string(&self.ratio));
        let formats = [
            ("X", &self.x, true),
            ("Y", &self.y, false),
            ("D", &self.distance, true),
            ("A", &self.area, true),
            ("T", &self.angle, false),
            ("S", &self.slope, false),
        ];
        for (key, formats, required) in formats {
            if !formats.is_empty() {
                if formats.iter().skip(1).any(|f| f.factor <= 1.0) {
                    return Err(err(format!(
                        "the units of the number formats {key} shall be in descending order (12.9.1)"
                    )));
                }
                let formats = formats.iter().map(|f| Ok(f.to_dictionary()?.into()));
                d.set(key, Object::Array(formats.collect::<Result<_>>()?));
            } else if required {
                return Err(err(format!("a measure needs the number formats {key} (Table 267)")));
            }
        }
        if let Some((x, y)) = self.origin {
            if !x.is_finite() || !y.is_finite() {
                return Err(err("the origin of a measure shall be finite (Table 267)"));
            }
            d.set("O", Object::Array(vec![number(x), number(y)]));
        }
        if let Some(factor) = self.y_to_x {
            if self.y.is_empty() {
                return Err(err("a factor from y to x is only meaningful with formats for y (Table 267)"));
            }
            if !factor.is_finite() || factor <= 0.0 {
                return Err(err("the factor from y to x shall be positive"));
            }
            d.set("CYX", number(factor));
        }
        Ok(d)
    }
}

/// Measures points on a page. The numbers are in the largest units of `x`,
/// the texts have the units of the number formats.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ruler<'m> {
    measure: &'m RectilinearMeasure,
    origin: Point,
    /// The direction of x on the page; y is 90 degrees counterclockwise.
    x_axis: Point,
}

impl Ruler<'_> {
    /// Changes along the axes in their own units.
    fn change(&self, from: Point, to: Point) -> Option<Point> {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let (ax, ay) = self.x_axis;
        let x = self.measure.x.first()?.factor;
        let y = self.measure.y.first().map_or(x, |f| f.factor);
        Some(((dx * ax + dy * ay) * x, (dy * ax - dx * ay) * y))
    }

    /// Like `change`, with both values in the unit of x.
    fn comparable(&self, from: Point, to: Point) -> Option<Point> {
        let (x, y) = self.change(from, to)?;
        let factor = if self.measure.y.is_empty() { 1.0 } else { self.measure.y_to_x? };
        Some((x, y * factor))
    }

    /// The coordinates of a point, each in the largest unit of its axis.
    #[must_use]
    pub fn coordinates(&self, point: Point) -> Option<Point> {
        self.change(self.origin, point)
    }

    /// The coordinates of a point as text.
    #[must_use]
    pub fn coordinates_text(&self, point: Point) -> Option<(String, String)> {
        let (x, y) = self.coordinates(point)?;
        let formats = if self.measure.y.is_empty() { &self.measure.x } else { &self.measure.y };
        Some((format_converted(x, &self.measure.x)?, format_converted(y, formats)?))
    }

    /// The length of the line through these points.
    #[must_use]
    pub fn distance(&self, points: &[Point]) -> Option<f64> {
        points.windows(2).map(|p| self.comparable(p[0], p[1]).map(|(x, y)| x.hypot(y))).sum()
    }

    /// The length of the line through these points as text.
    #[must_use]
    pub fn distance_text(&self, points: &[Point]) -> Option<String> {
        format_measurement(self.distance(points)?, &self.measure.distance)
    }

    /// The area of the polygon with these corners. The edges shall not cross
    /// each other.
    #[must_use]
    pub fn area(&self, corners: &[Point]) -> Option<f64> {
        let first = *corners.first()?;
        let corners = corners.iter().map(|&p| self.comparable(first, p)).collect::<Option<Vec<Point>>>()?;
        let next = corners.iter().cycle().skip(1);
        let twice: f64 = corners.iter().zip(next).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum();
        Some(twice.abs() / 2.0)
    }

    /// The area of the polygon with these corners as text.
    #[must_use]
    pub fn area_text(&self, corners: &[Point]) -> Option<String> {
        format_measurement(self.area(corners)?, &self.measure.area)
    }

    /// The angle at `vertex` between two other points, 0 to 180 degrees.
    /// `None` if one of them is the vertex.
    #[must_use]
    pub fn angle(&self, from: Point, vertex: Point, to: Point) -> Option<f64> {
        let (a, b) = (self.comparable(vertex, from)?, self.comparable(vertex, to)?);
        if a == (0.0, 0.0) || b == (0.0, 0.0) {
            return None;
        }
        Some((a.0 * b.1 - a.1 * b.0).abs().atan2(a.0 * b.0 + a.1 * b.1).to_degrees())
    }

    /// The angle as text.
    #[must_use]
    pub fn angle_text(&self, from: Point, vertex: Point, to: Point) -> Option<String> {
        format_measurement(self.angle(from, vertex, to)?, &self.measure.angle)
    }

    /// The slope of a line: the change of y divided by that of x, in the
    /// largest units of the axes. `None` for lines along the y axis.
    #[must_use]
    pub fn slope(&self, from: Point, to: Point) -> Option<f64> {
        let (x, y) = self.change(from, to)?;
        (x != 0.0).then(|| y / x)
    }

    /// The slope of a line as text.
    #[must_use]
    pub fn slope_text(&self, from: Point, to: Point) -> Option<String> {
        format_measurement(self.slope(from, to)?, &self.measure.slope)
    }
}

/// Formats a value to which the factor of the first format was applied.
fn format_converted(value: f64, formats: &[NumberFormat]) -> Option<String> {
    let mut formats = formats.to_vec();
    formats.first_mut()?.factor = 1.0;
    format_measurement(value, &formats)
}

/// The coordinate system of a region of a page, an image or a form
/// (Table 266).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Measure {
    /// Perpendicular, linear axes.
    Rectilinear(RectilinearMeasure),
    /// Positions on the earth (PDF 2.0).
    Geospatial(GeoMeasure),
    /// Another kind, which can only be read.
    Other(String),
}

impl From<RectilinearMeasure> for Measure {
    fn from(v: RectilinearMeasure) -> Self {
        Self::Rectilinear(v)
    }
}

impl From<GeoMeasure> for Measure {
    fn from(v: GeoMeasure) -> Self {
        Self::Geospatial(v)
    }
}

impl Measure {
    fn to_dictionary(&self, version: Version) -> Result<Dictionary> {
        match self {
            Self::Rectilinear(measure) => measure.to_dictionary(),
            Self::Geospatial(measure) if version >= Version::PDF_2_0 => measure.to_dictionary(),
            Self::Geospatial(_) => Err(err("geospatial measures require PDF 2.0 (12.10)")),
            Self::Other(name) => Err(err(format!("measures of the type {name} cannot be written (Table 266)"))),
        }
    }
}

/// A rectangular region of a page with its own scale (Table 265).
#[derive(Debug, Clone, PartialEq)]
pub struct Viewport {
    /// `BBox`: the lower left corner as seen from the measuring coordinate
    /// system, and the opposite one. They determine the direction of the
    /// axes:
    ///
    /// | Second corner relative to the first | Direction of x on the page |
    /// |---|---|
    /// | above, to the right | right |
    /// | above, to the left | up |
    /// | below, to the left | left |
    /// | below, to the right | down |
    ///
    /// y is always 90 degrees counterclockwise from x.
    pub corners: (Point, Point),
    /// A title for users.
    pub name: Option<String>,
    /// The scale and the units.
    pub measure: Option<Measure>,
    /// Data of points. Only with a geospatial measure.
    pub points: Vec<PointData>,
}

impl Viewport {
    /// A region whose axes have the directions of those of the page.
    #[must_use]
    pub fn new(rect: Rect) -> Self {
        Self::rotated((rect.llx, rect.lly), (rect.urx, rect.ury))
    }

    /// A region with axes in other directions, see [`Viewport::corners`].
    #[must_use]
    pub fn rotated(first: Point, opposite: Point) -> Self {
        Self { corners: (first, opposite), name: None, measure: None, points: Vec::new() }
    }

    /// Sets the title.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the scale and the units.
    #[must_use]
    pub fn with_measure(mut self, measure: impl Into<Measure>) -> Self {
        self.measure = Some(measure.into());
        self
    }

    /// Adds data of points (12.10.5).
    #[must_use]
    pub fn with_points(mut self, points: PointData) -> Self {
        self.points.push(points);
        self
    }

    /// The region on the page.
    #[must_use]
    pub fn rect(&self) -> Rect {
        let (a, b) = self.corners;
        Rect::new(a.0, a.1, b.0, b.1)
    }

    /// The directions of x and y on the page.
    fn axes(&self) -> (Point, Point) {
        let (a, b) = self.corners;
        let x = match (b.0 >= a.0, b.1 >= a.1) {
            (true, true) => (1.0, 0.0),
            (false, true) => (0.0, 1.0),
            (false, false) => (-1.0, 0.0),
            (true, false) => (0.0, -1.0),
        };
        (x, (-x.1, x.0))
    }

    /// Measures in this region, if it has a rectilinear measure.
    #[must_use]
    pub fn ruler(&self) -> Option<Ruler<'_>> {
        let Some(Measure::Rectilinear(measure)) = &self.measure else { return None };
        Some(Ruler { measure, origin: measure.origin.unwrap_or(self.corners.0), x_axis: self.axes().0 })
    }

    /// The size of the region along its own axes.
    fn size(&self) -> (f64, f64) {
        let rect = self.rect();
        if self.axes().0.0 == 0.0 { (rect.height(), rect.width()) } else { (rect.width(), rect.height()) }
    }

    /// The position on the earth of a point of the page, if the region has a
    /// geospatial measure. See [`GeoMeasure::position`].
    #[must_use]
    pub fn position(&self, point: Point) -> Option<Point> {
        let Some(Measure::Geospatial(measure)) = &self.measure else { return None };
        let ((x, y), (width, height)) = (self.axes(), self.size());
        let (dx, dy) = (point.0 - self.corners.0.0, point.1 - self.corners.0.1);
        measure.position(((dx * x.0 + dy * x.1) / width, (dx * y.0 + dy * y.1) / height))
    }

    /// The point of the page for a position on the earth, if the region has
    /// a geospatial measure. See [`GeoMeasure::locate`].
    #[must_use]
    pub fn locate(&self, position: Point) -> Option<Point> {
        let Some(Measure::Geospatial(measure)) = &self.measure else { return None };
        let ((x, y), (width, height)) = (self.axes(), self.size());
        let (u, v) = measure.locate(position)?;
        let (u, v) = (u * width, v * height);
        Some((self.corners.0.0 + u * x.0 + v * y.0, self.corners.0.1 + u * x.1 + v * y.1))
    }

    fn to_dictionary(&self, version: Version) -> Result<Dictionary> {
        let (a, b) = self.corners;
        if ![a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite()) || a.0 == b.0 || a.1 == b.1 {
            return Err(err("a viewport shall be finite and not empty (Table 265)"));
        }
        let corners = [a.0, a.1, b.0, b.1].map(number).to_vec();
        let mut d = Dictionary::new().with("Type", Object::name("Viewport")).with("BBox", Object::Array(corners));
        if let Some(name) = &self.name {
            d.set("Name", encode_text_string(name));
        }
        if let Some(measure) = &self.measure {
            d.set("Measure", measure.to_dictionary(version)?);
        }
        if let Some(points) = point_data(&self.points, self.measure.as_ref())? {
            d.set("PtData", points);
        }
        Ok(d)
    }
}

/// `PtData` of a viewport, image or form.
fn point_data(points: &[PointData], measure: Option<&Measure>) -> Result<Option<Object>> {
    if points.is_empty() {
        return Ok(None);
    }
    if !matches!(measure, Some(Measure::Geospatial(_))) {
        return Err(err("point data need a geospatial measure (12.10.5)"));
    }
    let mut all = points.iter().map(|p| Ok(p.to_dictionary()?.into())).collect::<Result<Vec<Object>>>()?;
    Ok(Some(if all.len() == 1 { all.remove(0) } else { Object::Array(all) }))
}

/// The viewport of a point: the last one that contains it, as later ones are
/// in front of earlier ones (12.9.1). Measurements that begin there use it
/// for all of their points.
#[must_use]
pub fn viewport_at(viewports: &[Viewport], point: Point) -> Option<&Viewport> {
    viewports.iter().rev().find(|v| {
        let r = v.rect();
        (r.llx..=r.urx).contains(&point.0) && (r.lly..=r.ury).contains(&point.1)
    })
}

impl PageBuilder {
    /// Adds a region with its own scale (12.9.1), in front of those that were
    /// added before.
    pub fn add_viewport(&mut self, viewport: Viewport) -> &mut Self {
        self.view.viewports.push(viewport);
        self
    }
}

impl DocumentBuilder {
    /// Sets the scale of an image or form XObject, with data of points for a
    /// geospatial one. Requires PDF 2.0 (Tables 87 and 93).
    pub fn set_measure(&mut self, xobject: ObjectId, measure: &Measure, points: &[PointData]) -> Result<()> {
        let version = self.version();
        if version < Version::PDF_2_0 {
            return Err(err("measures of images and forms require PDF 2.0 (Tables 87 and 93)"));
        }
        let measure_entry = measure.to_dictionary(version)?;
        let points = point_data(points, Some(measure))?;
        let dict = self.object_dictionary(xobject)?;
        if !dict.get_name("Subtype").is_some_and(|s| *s == *"Image" || *s == *"Form") {
            return Err(err("only viewports, annotations, images and forms have a measure (Table 266)"));
        }
        dict.set("Measure", measure_entry);
        if let Some(points) = points {
            dict.set("PtData", points);
        }
        Ok(())
    }

    pub(crate) fn write_viewports(&self, viewports: &[Viewport], dict: &mut Dictionary) -> Result<()> {
        if viewports.is_empty() {
            return Ok(());
        }
        if self.version() < (Version { major: 1, minor: 6 }) {
            return Err(err("viewports require PDF 1.6 (Table 31)"));
        }
        let all = viewports.iter().map(|v| Ok(v.to_dictionary(self.version())?.into())).collect::<Result<_>>()?;
        dict.set("VP", Object::Array(all));
        Ok(())
    }
}

impl Annotation {
    /// Sets the scale of a line, polygon or polyline, which then shows a
    /// dimension. Without other contents, they are the measured length, or
    /// the area of a polygon.
    #[must_use]
    pub fn with_measure(mut self, measure: RectilinearMeasure) -> Self {
        if self.contents.is_none() {
            let ruler = measure.ruler();
            self.contents = match &self.kind {
                AnnotationKind::Line(line) => ruler.distance_text(&[line.start, line.end]),
                AnnotationKind::PolyLine { vertices, .. } => ruler.distance_text(vertices),
                AnnotationKind::Polygon { vertices, .. } => ruler.area_text(vertices),
                AnnotationKind::Curve(CurvedShape { kind: CurveKind::PolyLine, path, .. }) => {
                    ruler.distance_text(&path.points())
                }
                AnnotationKind::Curve(CurvedShape { kind: CurveKind::Polygon, path, .. }) => {
                    ruler.area_text(&path.points())
                }
                _ => None,
            };
        }
        self.measure = Some(measure);
        self
    }

    /// Writes `Measure` and the intent (Tables 178 and 181).
    pub(crate) fn measure_entries(&self, version: Version, dict: &mut Dictionary) -> Result<()> {
        let Some(measure) = &self.measure else { return Ok(()) };
        if version < Version::PDF_1_7 {
            return Err(err("measures of annotations require PDF 1.7 (Tables 178 and 181)"));
        }
        let intent = match &self.kind {
            AnnotationKind::Line(_) => "LineDimension",
            AnnotationKind::PolyLine { .. } | AnnotationKind::Curve(CurvedShape { kind: CurveKind::PolyLine, .. }) => {
                "PolyLineDimension"
            }
            AnnotationKind::Polygon { cloud: None, .. }
            | AnnotationKind::Curve(CurvedShape { kind: CurveKind::Polygon, .. }) => "PolygonDimension",
            AnnotationKind::Polygon { .. } => "PolygonCloud",
            _ => return Err(err("only lines, polygons and polylines have a measure (12.5.6.7, 12.5.6.9)")),
        };
        dict.set("IT", Object::name(intent));
        dict.set("Measure", measure.to_dictionary()?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(value: f64, format: NumberFormat) -> String {
        format_measurement(value, &[format]).unwrap()
    }

    #[test]
    fn styles_of_fractions() {
        let n = || NumberFormat::new("m", 1.0);
        for (value, expected) in [
            (0.0, "0 m"),
            (1.5, "1.5 m"),
            (1.999, "2 m"),
            (1.994, "1.99 m"),
            (1_234_567.891, "1,234,567.89 m"),
            (999.0, "999 m"),
            (1000.0, "1,000 m"),
            (-1.25, "-1.25 m"),
            (-0.001, "0 m"),
            (0.1 * 3.0 * 10.0, "3 m"),
        ] {
            assert_eq!(one(value, n()), expected);
        }
        assert_eq!(one(1.999, n().exact()), "2.00 m");
        assert_eq!(one(1.5, n().exact()), "1.50 m");
        assert_eq!(one(-0.001, n().exact()), "0.00 m");
        assert_eq!(one(1.5, n().with_fraction(FractionStyle::Round)), "2 m");
        assert_eq!(one(1.9, n().with_fraction(FractionStyle::Truncate)), "1 m");
        assert_eq!(one(0.12345, n().with_fraction(FractionStyle::Decimals(4))), "0.1235 m");
        let eighths = n().with_fraction(FractionStyle::Denominator(8));
        assert_eq!(one(2.5, eighths.clone()), "2 1/2 m");
        assert_eq!(one(2.5, eighths.clone().exact()), "2 4/8 m");
        assert_eq!(one(0.25, eighths.clone()), "1/4 m");
        assert_eq!(one(-0.25, eighths.clone()), "-1/4 m");
        assert_eq!(one(2.99, eighths.clone()), "3 m");
        assert_eq!(one(2.01, eighths), "2 m");
    }

    #[test]
    fn separators_and_labels() {
        let german = NumberFormat::new("m", 1.0).with_separators(".", ",");
        assert_eq!(one(1234.5, german), "1.234,5 m");
        let plain = NumberFormat::new("m", 1.0).with_separators("", "");
        assert_eq!(one(1234.5, plain), "1234.5 m", "an empty decimal separator is the default");
        let money = NumberFormat::new("$", 1.0).with_spacing("", "").with_unit_first().exact();
        assert_eq!(one(1234.5, money), "$1,234.50");
        let degrees = NumberFormat::new("\u{B0}", 1.0).with_spacing("", " ");
        assert_eq!(one(45.0, degrees), "45\u{B0}");
    }

    #[test]
    fn several_units() {
        let formats = [
            NumberFormat::new("mi", 1.0),
            NumberFormat::new("ft", 5280.0),
            NumberFormat::new("in", 12.0).with_fraction(FractionStyle::Denominator(8)),
        ];
        let show = |v| format_measurement(v, &formats).unwrap();
        assert_eq!(show(1.4505), "1 mi 2,378 ft 7 5/8 in");
        assert_eq!(show(1.5), "1 mi 2,640 ft");
        assert_eq!(show(2.0), "2 mi");
        // Rounding completes a foot, and here even a mile.
        assert_eq!(show(1.0 + 11.99 / 63360.0), "1 mi 1 ft");
        assert_eq!(show(2.0 - 0.01 / 63360.0), "2 mi");
        assert_eq!(show(0.0), "0 mi");
        assert_eq!(show(-1.5), "-1 mi 2,640 ft");
        assert_eq!(format_measurement(1.0, &[]), None);
        assert_eq!(format_measurement(f64::NAN, &formats), None);
        assert_eq!(format_measurement(f64::INFINITY, &formats), None);
    }
}
