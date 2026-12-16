//! Geospatial features (ISO 32000-2 12.10): where the content of a map or
//! satellite image is on the earth.
//!
//! ```
//! use telchar_document::{CoordinateSystem, GeoMeasure};
//!
//! // Latitude and longitude of three corners of a map, WGS 84.
//! let map = GeoMeasure::new(CoordinateSystem::wgs84())
//!     .with_point((0.0, 0.0), (52.50, 13.30))
//!     .with_point((1.0, 0.0), (52.50, 13.50))
//!     .with_point((0.0, 1.0), (52.60, 13.30));
//! let (latitude, longitude) = map.position((0.5, 0.5)).unwrap();
//! assert!((latitude - 52.55).abs() < 1e-9 && (longitude - 13.4).abs() < 1e-9);
//! ```

use crate::annotation::Point;
use crate::geometry::number;
use crate::structure::err;
use telchar_syntax::{Dictionary, Name, Object, PdfString, Result, encode_text_string};

/// A coordinate system of the earth (Tables 270 and 271). Telchar stores
/// the description, it does not convert between coordinate systems.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinateSystem {
    /// Whether positions are easting and northing on a plane, and not
    /// latitude and longitude in degrees.
    pub projected: bool,
    /// The code in the EPSG database.
    pub epsg: Option<u32>,
    /// The description as Well Known Text (ISO 19162).
    pub wkt: Option<String>,
}

impl CoordinateSystem {
    /// WGS 84, the coordinate system of satellite navigation, as Well Known
    /// Text. Viewers understand it more often than the EPSG code 4326.
    #[must_use]
    pub fn wgs84() -> Self {
        Self::geographic_wkt(
            r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]]"#,
        )
    }

    /// A geographic coordinate system by its EPSG code, for example 4258
    /// for ETRS89.
    ///
    /// Adobe Acrobat recognises such a map but shows every position as 0, 0
    /// and wrong distances. It needs the description as text: see
    /// [`wgs84`](Self::wgs84) and [`geographic_wkt`](Self::geographic_wkt).
    #[must_use]
    pub fn geographic(epsg: u32) -> Self {
        Self { projected: false, epsg: Some(epsg), wkt: None }
    }

    /// A projected coordinate system by its EPSG code, for example 25832
    /// for UTM zone 32N with ETRS89. [`wkt`](Self::wkt) can be set as well,
    /// for viewers that do not know the codes.
    #[must_use]
    pub fn projected(epsg: u32) -> Self {
        Self { projected: true, epsg: Some(epsg), wkt: None }
    }

    /// A geographic coordinate system as Well Known Text.
    #[must_use]
    pub fn geographic_wkt(wkt: impl Into<String>) -> Self {
        Self { projected: false, epsg: None, wkt: Some(wkt.into()) }
    }

    /// A projected coordinate system as Well Known Text.
    #[must_use]
    pub fn projected_wkt(wkt: impl Into<String>) -> Self {
        Self { projected: true, epsg: None, wkt: Some(wkt.into()) }
    }

    fn to_dictionary(&self) -> Result<Dictionary> {
        let kind = if self.projected { "PROJCS" } else { "GEOGCS" };
        let mut d = Dictionary::new().with("Type", Object::name(kind));
        match (self.epsg, &self.wkt) {
            (None, None) => return Err(err("a coordinate system needs an EPSG code or a description (12.10.3)")),
            (Some(_), Some(_)) if !self.projected => {
                return Err(err("a geographic coordinate system has either an EPSG code or a description (Table 270)"));
            }
            _ => {}
        }
        if let Some(epsg) = self.epsg {
            d.set("EPSG", Object::Integer(epsg.into()));
        }
        if let Some(wkt) = &self.wkt {
            if !wkt.is_ascii() || wkt.trim().is_empty() {
                return Err(err("the description of a coordinate system shall be ASCII text (Tables 270 and 271)"));
            }
            d.set("WKT", PdfString::literal(wkt.clone().into_bytes()));
        }
        Ok(d)
    }
}

/// Units of length for users (`PDU`, Table 269).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LengthUnit {
    /// Metres.
    Metre,
    /// Kilometres.
    Kilometre,
    /// International feet.
    Foot,
    /// US survey feet.
    SurveyFoot,
    /// International miles.
    Mile,
    /// Nautical miles.
    NauticalMile,
}

impl LengthUnit {
    pub(crate) const KEYS: [(&'static str, Self); 6] = [
        ("M", Self::Metre),
        ("KM", Self::Kilometre),
        ("FT", Self::Foot),
        ("USFT", Self::SurveyFoot),
        ("MI", Self::Mile),
        ("NM", Self::NauticalMile),
    ];
}

/// Units of area for users (`PDU`, Table 269).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AreaUnit {
    /// Square metres.
    SquareMetre,
    /// Hectares.
    Hectare,
    /// Square kilometres.
    SquareKilometre,
    /// Square feet (US survey).
    SquareFoot,
    /// Acres.
    Acre,
    /// Square miles.
    SquareMile,
}

impl AreaUnit {
    pub(crate) const KEYS: [(&'static str, Self); 6] = [
        ("SQM", Self::SquareMetre),
        ("HA", Self::Hectare),
        ("SQKM", Self::SquareKilometre),
        ("SQFT", Self::SquareFoot),
        ("A", Self::Acre),
        ("SQMI", Self::SquareMile),
    ];
}

/// Units of angles for users (`PDU`, Table 269).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AngleUnit {
    /// Degrees.
    Degree,
    /// Grads, 1/400 of a circle.
    Grad,
}

impl AngleUnit {
    pub(crate) const KEYS: [(&'static str, Self); 2] = [("DEG", Self::Degree), ("GRD", Self::Grad)];
}

fn unit_name<T: PartialEq>(keys: &[(&'static str, T)], unit: &T) -> Object {
    Object::name(keys.iter().find(|(_, u)| u == unit).map_or("", |(key, _)| key))
}

/// A point of the content and its position on the earth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoPoint {
    /// Where it is in the region: (0, 0) is the lower left corner and (1, 1)
    /// the upper right one. `None` if a file does not say it.
    pub local: Option<Point>,
    /// Latitude and longitude in degrees, or easting and northing in a
    /// projected coordinate system.
    pub position: Point,
}

/// The relation between a region and the earth (Table 269, PDF 2.0).
#[derive(Debug, Clone, PartialEq)]
pub struct GeoMeasure {
    /// `GCS`: the coordinate system of the positions.
    pub system: CoordinateSystem,
    /// `GPTS` and `LPTS`: points with their positions.
    pub points: Vec<GeoPoint>,
    /// `Bounds`: the polygon in which the positions are valid, also called
    /// the neatline. Everything if it is `None`.
    pub bounds: Option<Vec<Point>>,
    /// `DCS`: the coordinate system in which users see positions.
    pub display_system: Option<CoordinateSystem>,
    /// `PDU`: the units that users see.
    pub units: Option<(LengthUnit, AreaUnit, AngleUnit)>,
    /// `PCSM`: transforms the region into the projected coordinate system.
    /// Other programs prefer it to the points, [`GeoMeasure::position`] does
    /// not use it.
    pub matrix: Option<[f64; 12]>,
}

impl GeoMeasure {
    /// A relation that still needs points.
    #[must_use]
    pub fn new(system: CoordinateSystem) -> Self {
        Self { system, points: Vec::new(), bounds: None, display_system: None, units: None, matrix: None }
    }

    /// Adds a point: where it is in the region, from (0, 0) at the lower left
    /// to (1, 1) at the upper right corner, and on the earth, as latitude and
    /// longitude or as easting and northing. Three points that are not on a
    /// line are necessary, the four corners are usual.
    #[must_use]
    pub fn with_point(mut self, local: Point, position: Point) -> Self {
        self.points.push(GeoPoint { local: Some(local), position });
        self
    }

    /// Limits where the positions are valid. The corners are given like
    /// points in the region.
    #[must_use]
    pub fn with_bounds(mut self, corners: impl Into<Vec<Point>>) -> Self {
        self.bounds = Some(corners.into());
        self
    }

    /// Sets the coordinate system in which users see positions.
    #[must_use]
    pub fn with_display_system(mut self, system: CoordinateSystem) -> Self {
        self.display_system = Some(system);
        self
    }

    /// Sets the units that users see.
    #[must_use]
    pub fn with_units(mut self, length: LengthUnit, area: AreaUnit, angle: AngleUnit) -> Self {
        self.units = Some((length, area, angle));
        self
    }

    /// The position on the earth of a point in the region, from the affine
    /// transformation that fits the points best. It is exact for maps in
    /// the projection of the coordinate system. For latitudes and longitudes
    /// it is an approximation that is only good for small areas (12.10.4).
    #[must_use]
    pub fn position(&self, local: Point) -> Option<Point> {
        fit(self.points.iter().filter_map(|p| Some((p.local?, p.position))), local)
    }

    /// The point in the region for a position on the earth, the reverse of
    /// [`GeoMeasure::position`].
    #[must_use]
    pub fn locate(&self, position: Point) -> Option<Point> {
        fit(self.points.iter().filter_map(|p| Some((p.position, p.local?))), position)
    }

    pub(crate) fn to_dictionary(&self) -> Result<Dictionary> {
        let locals: Vec<Point> = self.points.iter().filter_map(|p| p.local).collect();
        if locals.len() != self.points.len() {
            return Err(err("each point of a geospatial measure needs its place in the region (Table 269)"));
        }
        let inside = |points: &[Point]| points.iter().all(|p| is_in_unit_square(*p));
        if !inside(&locals) || !self.bounds.as_deref().is_none_or(inside) {
            return Err(err("the points and bounds in the region shall be 0 to 1 (Table 269)"));
        }
        let positions: Vec<Point> = self.points.iter().map(|p| p.position).collect();
        let valid = |p: &Point| p.0.is_finite() && p.1.is_finite() && (self.system.projected || is_on_earth(*p));
        if !positions.iter().all(valid) {
            return Err(err("a position shall be latitude and longitude in degrees, in this order (Table 269)"));
        }
        if self.position((0.0, 0.0)).is_none() {
            return Err(err("a geospatial measure needs three points that are not on a line"));
        }
        let mut d = Dictionary::new()
            .with("Type", Object::name("Measure"))
            .with("Subtype", Object::name("GEO"))
            .with("GCS", self.system.to_dictionary()?)
            .with("GPTS", pairs(&positions))
            .with("LPTS", pairs(&locals));
        if let Some(bounds) = &self.bounds {
            if bounds.len() < 3 {
                return Err(err("the bounds of a geospatial measure need at least three corners"));
            }
            d.set("Bounds", pairs(bounds));
        }
        if let Some(system) = &self.display_system {
            d.set("DCS", system.to_dictionary()?);
        }
        if let Some(units) = &self.units {
            d.set("PDU", unit_names(units));
        }
        if let Some(matrix) = self.matrix {
            if !self.system.projected {
                return Err(err("a matrix needs a projected coordinate system (Table 269)"));
            }
            if !matrix.iter().all(|v| v.is_finite()) {
                return Err(err("the matrix of a geospatial measure shall be finite"));
            }
            d.set("PCSM", Object::Array(matrix.map(number).to_vec()));
        }
        Ok(d)
    }
}

pub(crate) fn is_in_unit_square((x, y): Point) -> bool {
    (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)
}

/// Whether these can be a latitude and a longitude in degrees.
pub(crate) fn is_on_earth((latitude, longitude): Point) -> bool {
    latitude.abs() <= 90.0 && longitude.abs() <= 180.0
}

fn pairs(points: &[Point]) -> Object {
    Object::Array(points.iter().flat_map(|p| [number(p.0), number(p.1)]).collect())
}

/// Applies the affine transformation to `at` that fits the pairs with the
/// least squares. `None` if the points are on a line.
fn fit(pairs: impl Iterator<Item = (Point, Point)>, at: Point) -> Option<Point> {
    let pairs: Vec<(Point, Point)> = pairs.collect();
    if pairs.len() < 3 {
        return None;
    }
    let mean = |value: fn(&(Point, Point)) -> f64| pairs.iter().map(value).sum::<f64>() / pairs.len() as f64;
    let from = (mean(|p| p.0.0), mean(|p| p.0.1));
    let to = (mean(|p| p.1.0), mean(|p| p.1.1));
    let sum = |value: fn(Point, Point) -> f64| -> f64 {
        pairs.iter().map(|(a, b)| value((a.0 - from.0, a.1 - from.1), (b.0 - to.0, b.1 - to.1))).sum()
    };
    let (xx, xy, yy) = (sum(|a, _| a.0 * a.0), sum(|a, _| a.0 * a.1), sum(|a, _| a.1 * a.1));
    let determinant = xx * yy - xy * xy;
    if !determinant.is_finite() || determinant <= 1e-12 * xx * yy {
        return None;
    }
    let (dx, dy) = (at.0 - from.0, at.1 - from.1);
    let apply = |x: f64, y: f64| (dx * (x * yy - y * xy) + dy * (y * xx - x * xy)) / determinant;
    let first = to.0 + apply(sum(|a, b| a.0 * b.0), sum(|a, b| a.1 * b.0));
    let second = to.1 + apply(sum(|a, b| a.0 * b.1), sum(|a, b| a.1 * b.1));
    (first.is_finite() && second.is_finite()).then_some((first, second))
}

/// `PDU`
fn unit_names((length, area, angle): &(LengthUnit, AreaUnit, AngleUnit)) -> Object {
    Object::Array(vec![
        unit_name(&LengthUnit::KEYS, length),
        unit_name(&AreaUnit::KEYS, area),
        unit_name(&AngleUnit::KEYS, angle),
    ])
}

/// A point of 3D artwork whose position on the earth is known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoPoint3D {
    /// The point in the world coordinates of the artwork.
    pub local: [f64; 3],
    /// Latitude and longitude in degrees, or easting and northing in the
    /// projected coordinate system, and the elevation.
    pub position: [f64; 3],
}

/// Where 3D artwork is on the earth (Table 269, PDF 2.0), for
/// [`ArtworkAnnotation::position`](crate::ArtworkAnnotation::position).
#[derive(Debug, Clone, PartialEq)]
pub struct GeoMeasure3D {
    /// `GCS`: the coordinate system of the positions.
    pub system: CoordinateSystem,
    /// `GPTS` and `LPTS`: at least four points that are not in a plane.
    pub points: Vec<GeoPoint3D>,
    /// `DCS`: the coordinate system in which users see positions.
    pub display_system: Option<CoordinateSystem>,
    /// `PDU`: the units that users see.
    pub units: Option<(LengthUnit, AreaUnit, AngleUnit)>,
}

impl GeoMeasure3D {
    /// A position without points.
    #[must_use]
    pub fn new(system: CoordinateSystem) -> Self {
        Self { system, points: Vec::new(), display_system: None, units: None }
    }

    /// Adds a point.
    #[must_use]
    pub fn with_point(mut self, local: [f64; 3], position: [f64; 3]) -> Self {
        self.points.push(GeoPoint3D { local, position });
        self
    }

    pub(crate) fn to_dictionary(&self) -> Result<Dictionary> {
        for point in &self.points {
            let [latitude, longitude, _] = point.position;
            if !point.position.iter().chain(&point.local).all(|v| v.is_finite())
                || !self.system.projected && !is_on_earth((latitude, longitude))
            {
                return Err(err("a position shall be latitude, longitude in degrees and elevation (Table 269)"));
            }
        }
        if !spans_space(&self.points) {
            return Err(err("the position of 3D artwork needs four points that are not in a plane"));
        }
        let triples =
            |of: fn(&GeoPoint3D) -> [f64; 3]| Object::Array(self.points.iter().flat_map(of).map(number).collect());
        let mut d = Dictionary::new()
            .with("Type", Object::name("Measure"))
            .with("Subtype", Object::name("GEO"))
            .with("GCS", self.system.to_dictionary()?)
            .with("GPTS", triples(|p| p.position))
            .with("LPTS", triples(|p| p.local));
        if let Some(system) = &self.display_system {
            d.set("DCS", system.to_dictionary()?);
        }
        if let Some(units) = &self.units {
            d.set("PDU", unit_names(units));
        }
        Ok(d)
    }
}

/// Whether the places of the points are not all in a plane, so that they
/// determine an affine transformation.
fn spans_space(points: &[GeoPoint3D]) -> bool {
    let Some((first, others)) = points.split_first() else { return false };
    let edges: Vec<[f64; 3]> = others.iter().map(|p| [0, 1, 2].map(|i| p.local[i] - first.local[i])).collect();
    let length = crate::view3d::length;
    let longest = |vectors: &mut dyn Iterator<Item = [f64; 3]>| {
        vectors.fold([0.0; 3], |best, v| if length(v) > length(best) { v } else { best })
    };
    let a = longest(&mut edges.iter().copied());
    let normal = longest(&mut edges.iter().map(|b| crate::view3d::cross(a, *b)));
    let height = |v: &[f64; 3]| (v[0] * normal[0] + v[1] * normal[1] + v[2] * normal[2]).abs();
    edges.iter().any(|v| height(v) > 1e-9 * length(normal) * length(a))
}

/// A value of a point.
#[derive(Debug, Clone, PartialEq)]
pub enum PointValue {
    /// A number.
    Number(f64),
    /// Text. Not for the predefined names.
    Text(String),
    /// Another object of an existing file. It cannot be written.
    Other(Object),
}

impl From<f64> for PointValue {
    fn from(v: f64) -> Self {
        Self::Number(v)
    }
}

impl From<&str> for PointValue {
    fn from(v: &str) -> Self {
        Self::Text(v.into())
    }
}

/// Data of points on the earth, such as altitudes (Table 272, PDF 2.0).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PointData {
    /// What the values of each point are. `LAT` (latitude in degrees), `LON`
    /// (longitude in degrees) and `ALT` (altitude in metres) are predefined.
    pub names: Vec<String>,
    /// The values of each point, in the order of the names.
    pub points: Vec<Vec<PointValue>>,
}

impl PointData {
    /// The names that the standard defines. Their values are numbers.
    pub(crate) const NUMBERS: [&'static str; 3] = ["LAT", "LON", "ALT"];

    /// Data with these names, without points.
    #[must_use]
    pub fn new<S: Into<String>>(names: impl IntoIterator<Item = S>) -> Self {
        Self { names: names.into_iter().map(Into::into).collect(), points: Vec::new() }
    }

    /// Latitudes, longitudes and altitudes.
    #[must_use]
    pub fn altitudes(points: impl IntoIterator<Item = (f64, f64, f64)>) -> Self {
        let points = points.into_iter().map(|(a, b, c)| [a, b, c].map(PointValue::Number).to_vec());
        Self { names: Self::NUMBERS.map(String::from).to_vec(), points: points.collect() }
    }

    /// Adds a point with a value for each name.
    #[must_use]
    pub fn with_point(mut self, values: impl Into<Vec<PointValue>>) -> Self {
        self.points.push(values.into());
        self
    }

    pub(crate) fn to_dictionary(&self) -> Result<Dictionary> {
        if self.names.is_empty() {
            return Err(err("point data need names for their values (Table 272)"));
        }
        if let Some((_, twice)) = self.names.iter().enumerate().find(|(i, n)| self.names[..*i].contains(n)) {
            return Err(err(format!("point data have the name {twice:?} twice")));
        }
        let mut points = Vec::with_capacity(self.points.len());
        for point in &self.points {
            if point.len() != self.names.len() {
                return Err(err("each point shall have a value for each name (Table 272)"));
            }
            let mut values = Vec::with_capacity(point.len());
            for (name, value) in self.names.iter().zip(point) {
                values.push(match value {
                    PointValue::Number(v) if !v.is_finite() => {
                        return Err(err("the values of points shall be finite"));
                    }
                    PointValue::Number(v) => number(*v),
                    _ if Self::NUMBERS.contains(&name.as_str()) => {
                        return Err(err(format!("the values {name} of points shall be numbers (Table 272)")));
                    }
                    PointValue::Text(text) => encode_text_string(text).into(),
                    PointValue::Other(_) => return Err(err("this value of a point cannot be written")),
                });
            }
            points.push(Object::Array(values));
        }
        let names = self.names.iter().map(|n| Ok(Name::new(n.clone().into_bytes())?.into()));
        Ok(Dictionary::new()
            .with("Type", Object::name("PtData"))
            .with("Subtype", Object::name("Cloud"))
            .with("Names", Object::Array(names.collect::<Result<_>>()?))
            .with("XPTS", Object::Array(points)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affine_fit() {
        let transform = |(x, y): Point| (500_000.0 + 300.0 * x - 40.0 * y, 5_800_000.0 + 30.0 * x + 200.0 * y);
        let mut measure = GeoMeasure::new(CoordinateSystem::projected(25832));
        for local in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.2, 0.9)] {
            measure = measure.with_point(local, transform(local));
        }
        let close = |a: Point, b: Point, by: f64| (a.0 - b.0).abs() < by && (a.1 - b.1).abs() < by;
        for local in [(0.5, 0.5), (0.0, 1.0)] {
            assert!(close(measure.position(local).unwrap(), transform(local), 1e-6));
            assert!(close(measure.locate(transform(local)).unwrap(), local, 1e-9));
        }
        let mut line = GeoMeasure::new(CoordinateSystem::geographic(4326));
        assert_eq!(line.position((0.0, 0.0)), None);
        for i in 0..4 {
            let v = f64::from(i) / 4.0;
            line = line.with_point((v, v), (v, v));
            assert_eq!(line.position((0.0, 0.0)), None);
        }
    }
}
