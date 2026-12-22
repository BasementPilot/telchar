//! Reading and checking measures, viewports (ISO 32000-2 12.9) and geospatial
//! data (12.10).

use crate::annotation::Point;
use crate::annotation_reader::{numbers_of, points, text};
use crate::geospatial::{
    AngleUnit, AreaUnit, CoordinateSystem, GeoMeasure, GeoPoint, LengthUnit, PointData, PointValue, is_in_unit_square,
    is_on_earth,
};
use crate::measure::{FractionStyle, MAX_DECIMALS, Measure, NumberFormat, RectilinearMeasure, Viewport};
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use crate::tags::Push;
use telchar_file::PdfFile;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, Result, read_text_string};

impl Document<'_> {
    /// The regions of a page that have their own scale (12.9.1), in drawing
    /// order. See [`viewport_at`](crate::viewport_at) for the one of a point.
    ///
    /// Fails if one of them cannot be used. What can be ignored, such as
    /// invalid units, is only reported by [`Document::check`].
    pub fn viewports(&self, page: &PageInfo) -> Result<Vec<Viewport>> {
        self.page_viewports(page, &mut |_, _| {}).into_iter().collect()
    }

    /// The measure of an annotation, image or form: `dict` is
    /// [`AnnotationInfo::dict`](crate::AnnotationInfo::dict) or the
    /// dictionary of the stream.
    pub fn measure_of(&self, dict: &Dictionary) -> Result<Option<Measure>> {
        Reader { file: self.file(), push: &mut |_, _| {} }.measure_of(dict)
    }

    /// The data of points of an image or form (12.10.5).
    pub fn point_data_of(&self, dict: &Dictionary) -> Result<Vec<PointData>> {
        Reader { file: self.file(), push: &mut |_, _| {} }.point_data_of(dict)
    }

    fn page_viewports(&self, page: &PageInfo, push: &mut Push<'_>) -> Vec<Result<Viewport>> {
        let items = match page.dict.get("VP").map(|o| self.file().resolve(o)).transpose() {
            Err(e) => return vec![Err(e)],
            Ok(None | Some(Object::Null)) => return Vec::new(),
            Ok(Some(Object::Array(items))) => items,
            Ok(Some(_)) => return vec![Err(err("VP shall be an array (Table 31)"))],
        };
        items.iter().map(|item| Reader { file: self.file(), push }.viewport(item)).collect()
    }

    pub(crate) fn check_measures(&self, pages: &[PageInfo], push: &mut Push<'_>) {
        for (index, page) in pages.iter().enumerate() {
            let place = format!("page {}", index + 1);
            let mut report = |clause, message: String| push(clause, format!("{place}: {message}"));
            for viewport in self.page_viewports(page, &mut report) {
                if let Err(e) = viewport {
                    report("12.9.1", e.message);
                }
            }
            // Damaged annotations are reported elsewhere.
            for annotation in self.annotations(page).unwrap_or_default() {
                if matches!(annotation.subtype.as_str(), "Line" | "Polygon" | "PolyLine") {
                    self.check_measure(&annotation.dict, &mut |clause, message| {
                        push(clause, format!("{place}, {} annotation: {message}", annotation.subtype));
                    });
                }
            }
        }
        for id in self.file().object_ids() {
            let Ok(Some(IndirectBody::Stream(stream))) = self.file().get(id) else { continue };
            let subtype = stream.dict.get_name("Subtype");
            if subtype.is_some_and(|s| *s == *"Image" || *s == *"Form") {
                self.check_measure(&stream.dict, &mut |clause, message| {
                    push(clause, format!("object {id}: {message}"))
                });
            }
        }
    }

    fn check_measure(&self, dict: &Dictionary, push: &mut Push<'_>) {
        let mut reader = Reader { file: self.file(), push };
        let result = reader.measure_of(dict).and_then(|measure| {
            let points = reader.point_data_of(dict)?;
            reader.check_use(&points, measure.as_ref());
            Ok(())
        });
        if let Err(e) = result {
            push("12.9.1", e.message);
        }
    }
}

/// Reads dictionaries and reports what is wrong but can be ignored.
struct Reader<'r, 'a, 'p> {
    file: &'r PdfFile<'a>,
    push: &'r mut Push<'p>,
}

impl Reader<'_, '_, '_> {
    fn get(&self, dict: &Dictionary, key: &str) -> Result<Option<Object>> {
        let value = dict.get(key).map(|o| self.file.resolve(o)).transpose()?;
        Ok(value.filter(|v| *v != Object::Null))
    }

    fn name(&self, dict: &Dictionary, key: &str) -> Result<Option<Name>> {
        Ok(self.get(dict, key)?.as_ref().and_then(Object::as_name).cloned())
    }

    fn report(&mut self, clause: &'static str, message: impl Into<String>) {
        (self.push)(clause, message.into());
    }

    /// Checks an optional `Type`.
    fn check_type(&mut self, dict: &Dictionary, name: &str) -> Result<()> {
        if self.get(dict, "Type")?.is_some_and(|t| t.as_name().is_none_or(|t| *t != *name)) {
            self.report("12.9.1", format!("the Type of this dictionary shall be {name}"));
        }
        Ok(())
    }

    /// Pairs of numbers; `None` if the entry is missing.
    fn pairs(&self, dict: &Dictionary, key: &str) -> Result<Option<Vec<Point>>> {
        if self.get(dict, key)?.is_none() {
            return Ok(None);
        }
        match numbers_of(self.file, dict.get(key))? {
            Some(values) if values.len().is_multiple_of(2) => Ok(Some(points(&values))),
            _ => Err(err(format!("{key} shall be an array of pairs of numbers"))),
        }
    }

    fn viewport(&mut self, object: &Object) -> Result<Viewport> {
        let Object::Dictionary(dict) = self.file.resolve(object)? else {
            return Err(err("a viewport shall be a dictionary (Table 265)"));
        };
        self.check_type(&dict, "Viewport")?;
        let corners = self.pairs(&dict, "BBox")?.unwrap_or_default();
        let [first, opposite] = corners[..] else {
            return Err(err("the BBox of a viewport shall be a rectangle (Table 265)"));
        };
        if first.0 == opposite.0 || first.1 == opposite.1 {
            return Err(err("the BBox of a viewport is empty (Table 265)"));
        }
        let mut viewport = Viewport::rotated(first, opposite);
        viewport.name = text(self.file, &dict, "Name")?;
        viewport.measure = self.measure_of(&dict)?;
        viewport.points = self.point_data_of(&dict)?;
        self.check_use(&viewport.points, viewport.measure.as_ref());
        Ok(viewport)
    }

    fn check_use(&mut self, points: &[PointData], measure: Option<&Measure>) {
        if !points.is_empty() && !matches!(measure, Some(Measure::Geospatial(_))) {
            self.report("12.10.5", "PtData is only for objects with a geospatial measure");
        }
    }

    fn measure_of(&mut self, dict: &Dictionary) -> Result<Option<Measure>> {
        let dict = match self.get(dict, "Measure")? {
            None => return Ok(None),
            Some(Object::Dictionary(dict)) => dict,
            Some(_) => return Err(err("Measure shall be a dictionary (Table 266)")),
        };
        self.check_type(&dict, "Measure")?;
        let subtype = match self.get(&dict, "Subtype")? {
            None => "RL".to_owned(),
            Some(Object::Name(name)) => String::from_utf8_lossy(name.as_bytes()).into_owned(),
            Some(_) => return Err(err("the Subtype of a measure shall be a name (Table 266)")),
        };
        Ok(Some(match subtype.as_str() {
            "RL" => Measure::Rectilinear(self.rectilinear(&dict)?),
            "GEO" => Measure::Geospatial(self.geospatial(&dict)?),
            _ => Measure::Other(subtype),
        }))
    }

    fn rectilinear(&mut self, dict: &Dictionary) -> Result<RectilinearMeasure> {
        let ratio = text(self.file, dict, "R")?;
        if ratio.is_none() {
            self.report("12.9.1", "a measure shall have the scale ratio R (Table 267)");
        }
        let origin = match self.pairs(dict, "O")?.as_deref() {
            None => None,
            Some(&[origin]) => Some(origin),
            Some(_) => return Err(err("O of a measure shall have two numbers (Table 267)")),
        };
        let y_to_x = match self.get(dict, "CYX")? {
            None => None,
            Some(value) => Some(value.as_number().ok_or_else(|| err("CYX shall be a number (Table 267)"))?),
        };
        Ok(RectilinearMeasure {
            ratio: ratio.unwrap_or_default(),
            x: self.number_formats(dict, "X", true)?,
            y: self.number_formats(dict, "Y", false)?,
            distance: self.number_formats(dict, "D", true)?,
            area: self.number_formats(dict, "A", true)?,
            angle: self.number_formats(dict, "T", false)?,
            slope: self.number_formats(dict, "S", false)?,
            origin,
            y_to_x,
        })
    }

    fn number_formats(&mut self, dict: &Dictionary, key: &str, required: bool) -> Result<Vec<NumberFormat>> {
        let items = match self.get(dict, key)? {
            None => {
                if required {
                    self.report("12.9.1", format!("a measure shall have the number formats {key} (Table 267)"));
                }
                return Ok(Vec::new());
            }
            Some(Object::Array(items)) => items,
            Some(_) => return Err(err(format!("{key} of a measure shall be an array (Table 267)"))),
        };
        if items.is_empty() {
            self.report("12.9.1", format!("the number format array {key} is empty"));
        }
        let formats = items.iter().map(|o| self.number_format(o)).collect::<Result<Vec<_>>>()?;
        if formats.iter().skip(1).any(|f| f.factor <= 1.0) {
            self.report("12.9.1", format!("the units in {key} shall be in descending order"));
        }
        Ok(formats)
    }

    fn number_format(&mut self, object: &Object) -> Result<NumberFormat> {
        let Object::Dictionary(dict) = self.file.resolve(object)? else {
            return Err(err("a number format shall be a dictionary (Table 268)"));
        };
        self.check_type(&dict, "NumberFormat")?;
        let unit = text(self.file, &dict, "U")?;
        if unit.is_none() {
            self.report("12.9.1", "a number format shall have the label U (Table 268)");
        }
        let Some(factor) = self.get(&dict, "C")?.and_then(|c| c.as_number()) else {
            return Err(err("a number format shall have the conversion factor C (Table 268)"));
        };
        let mut format = NumberFormat::new(unit.unwrap_or_default(), factor);

        let style = self.name(&dict, "F")?;
        let style = style.as_ref().map_or("D".as_bytes(), Name::as_bytes);
        let precision = self.get(&dict, "D")?;
        let precision = match (&precision, style) {
            (None, _) | (_, b"R" | b"T") => None,
            (Some(value), _) => {
                // Denominators are smaller than the largest power of ten.
                let largest = if style == b"D" { i64::MAX } else { u32::MAX.into() };
                let value = value.as_integer().filter(|v| (1..=largest).contains(v));
                let valid = value.filter(|v| style != b"D" || v % 10 == 0);
                if valid.is_none() {
                    self.report(
                        "12.9.1",
                        "D of a number format shall be a positive integer, a multiple of 10 for decimals",
                    );
                }
                valid
            }
        };
        format.fraction = match style {
            b"D" => FractionStyle::Decimals(precision.map_or(2, |p| p.ilog10().min(MAX_DECIMALS))),
            b"F" => FractionStyle::Denominator(precision.and_then(|p| u32::try_from(p).ok()).unwrap_or(16)),
            b"R" => FractionStyle::Round,
            b"T" => FractionStyle::Truncate,
            _ => {
                self.report("12.9.1", "F of a number format shall be D, F, R or T (Table 268)");
                FractionStyle::Decimals(2)
            }
        };
        format.exact = self.get(&dict, "FD")? == Some(Object::Boolean(true));
        for (key, target) in [
            ("RT", &mut format.thousands),
            ("RD", &mut format.decimal),
            ("PS", &mut format.before_unit),
            ("SS", &mut format.after_unit),
        ] {
            if let Some(text) = text(self.file, &dict, key)? {
                *target = text;
            }
        }
        format.unit_first = match self.name(&dict, "O")? {
            None => false,
            Some(name) if name == "S" => false,
            Some(name) if name == "P" => true,
            Some(_) => {
                self.report("12.9.1", "O of a number format shall be S or P (Table 268)");
                false
            }
        };
        Ok(format)
    }

    fn geospatial(&mut self, dict: &Dictionary) -> Result<GeoMeasure> {
        let Some(system) = self.coordinate_system(dict, "GCS")? else {
            return Err(err("a geospatial measure shall have a coordinate system GCS (Table 269)"));
        };
        let Some(positions) = self.pairs(dict, "GPTS")? else {
            return Err(err("a geospatial measure shall have the positions GPTS (Table 269)"));
        };
        if !system.projected && !positions.iter().all(|p| is_on_earth(*p)) {
            self.report("12.10.2", "GPTS shall be pairs of latitude and longitude in degrees");
        }
        let locals = self.pairs(dict, "LPTS")?;
        if let Some(locals) = &locals {
            if locals.len() != positions.len() {
                return Err(err("LPTS and GPTS shall have the same number of points (Table 269)"));
            }
            if !locals.iter().all(|p| is_in_unit_square(*p)) {
                self.report("12.10.2", "LPTS shall be points in a unit square");
            }
        }
        let bounds = self.pairs(dict, "Bounds")?;
        if let Some(bounds) = &bounds
            && !bounds.iter().all(|p| is_in_unit_square(*p))
        {
            self.report("12.10.2", "Bounds shall be points in a unit square");
        }
        let local = |index: usize| locals.as_ref().and_then(|l| l.get(index)).copied();
        let points = positions.iter().enumerate().map(|(i, &position)| GeoPoint { local: local(i), position });
        // Only meaningful with a projected coordinate system.
        let matrix = if system.projected && self.get(dict, "PCSM")?.is_some() {
            let values = numbers_of(self.file, dict.get("PCSM"))?;
            let matrix = values.and_then(|v| <[f64; 12]>::try_from(v).ok());
            if matrix.is_none() {
                self.report("12.10.2", "PCSM shall have twelve numbers");
            }
            matrix
        } else {
            None
        };
        Ok(GeoMeasure {
            points: points.collect(),
            bounds,
            display_system: self.coordinate_system(dict, "DCS")?,
            units: self.units(dict)?,
            matrix,
            system,
        })
    }

    fn units(&mut self, dict: &Dictionary) -> Result<Option<(LengthUnit, AreaUnit, AngleUnit)>> {
        fn find<T: Copy>(keys: &[(&str, T)], name: Option<&Name>) -> Option<T> {
            keys.iter().find(|(key, _)| name.is_some_and(|n| *n == **key)).map(|(_, unit)| *unit)
        }
        let Some(value) = self.get(dict, "PDU")? else { return Ok(None) };
        let mut names = Vec::new();
        for item in value.as_array().unwrap_or_default() {
            names.push(self.file.resolve(item)?.as_name().cloned());
        }
        let units = (|| {
            let [length, area, angle] = &names[..] else { return None };
            Some((
                find(&LengthUnit::KEYS, length.as_ref())?,
                find(&AreaUnit::KEYS, area.as_ref())?,
                find(&AngleUnit::KEYS, angle.as_ref())?,
            ))
        })();
        if units.is_none() {
            self.report("12.10.2", "PDU shall name a unit of length, of area and of angles (Table 269)");
        }
        Ok(units)
    }

    fn coordinate_system(&mut self, dict: &Dictionary, key: &str) -> Result<Option<CoordinateSystem>> {
        let dict = match self.get(dict, key)? {
            None => return Ok(None),
            Some(Object::Dictionary(dict)) => dict,
            Some(_) => return Err(err(format!("{key} shall be a dictionary (Table 269)"))),
        };
        let projected = match self.name(&dict, "Type")? {
            Some(name) if name == "GEOGCS" => false,
            Some(name) if name == "PROJCS" => true,
            _ => return Err(err(format!("the Type of {key} shall be GEOGCS or PROJCS (Tables 270 and 271)"))),
        };
        let clause = if projected { "12.10.4" } else { "12.10.3" };
        let epsg = self.get(&dict, "EPSG")?;
        let code = epsg.as_ref().and_then(Object::as_integer).and_then(|v| u32::try_from(v).ok());
        if epsg.is_some() && code.is_none() {
            self.report(clause, format!("EPSG of {key} shall be a code"));
        }
        let wkt = match self.get(&dict, "WKT")? {
            None => None,
            Some(Object::String(wkt)) => Some(String::from_utf8_lossy(wkt.as_bytes()).into_owned()),
            Some(_) => {
                self.report(clause, format!("WKT of {key} shall be a string"));
                None
            }
        };
        if wkt.as_ref().is_some_and(|w| !w.is_ascii()) {
            self.report(clause, format!("WKT of {key} shall be ASCII text"));
        }
        match (&epsg, &wkt) {
            (None, None) => self.report(clause, format!("{key} shall have an EPSG code or a description WKT")),
            (Some(_), Some(_)) if !projected => {
                self.report(clause, format!("{key} shall not have both EPSG and WKT (Table 270)"));
            }
            _ => {}
        }
        Ok(Some(CoordinateSystem { projected, epsg: code, wkt }))
    }

    fn point_data_of(&mut self, dict: &Dictionary) -> Result<Vec<PointData>> {
        match self.get(dict, "PtData")? {
            None => Ok(Vec::new()),
            Some(Object::Dictionary(dict)) => Ok(vec![self.point_data(&dict)?]),
            Some(Object::Array(items)) => {
                let mut all = Vec::with_capacity(items.len());
                for item in &items {
                    let Object::Dictionary(dict) = self.file.resolve(item)? else {
                        return Err(err("the items of PtData shall be dictionaries (12.10.5)"));
                    };
                    all.push(self.point_data(&dict)?);
                }
                Ok(all)
            }
            Some(_) => Err(err("PtData shall be a dictionary or an array (12.10.5)")),
        }
    }

    fn point_data(&mut self, dict: &Dictionary) -> Result<PointData> {
        for (key, expected) in [("Type", "PtData"), ("Subtype", "Cloud")] {
            if self.name(dict, key)?.is_none_or(|n| *n.as_bytes() != *expected.as_bytes()) {
                self.report("12.10.5", format!("the {key} of point data shall be {expected} (Table 272)"));
            }
        }
        let (Some(Object::Array(names)), Some(Object::Array(tuples))) =
            (self.get(dict, "Names")?, self.get(dict, "XPTS")?)
        else {
            return Err(err("point data shall have the arrays Names and XPTS (Table 272)"));
        };
        let mut data = PointData::default();
        for name in &names {
            let Object::Name(name) = self.file.resolve(name)? else {
                return Err(err("the Names of point data shall be names (Table 272)"));
            };
            data.names.push(String::from_utf8_lossy(name.as_bytes()).into_owned());
        }
        let mut wrong_type = false;
        for tuple in &tuples {
            let values = match self.file.resolve(tuple)? {
                Object::Array(values) if values.len() == names.len() => values,
                _ => return Err(err("each item of XPTS shall have a value for each name (Table 272)")),
            };
            let mut point = Vec::with_capacity(values.len());
            for (name, value) in data.names.iter().zip(&values) {
                let value = self.file.resolve(value)?;
                point.push(match (value.as_number(), value) {
                    (Some(number), _) => PointValue::Number(number),
                    (None, other) => {
                        wrong_type |= PointData::NUMBERS.contains(&name.as_str());
                        match other {
                            Object::String(text) => PointValue::Text(read_text_string(text.as_bytes())),
                            other => PointValue::Other(other),
                        }
                    }
                });
            }
            data.points.push(point);
        }
        if wrong_type {
            self.report("12.10.5", "the values of LAT, LON and ALT shall be numbers (Table 272)");
        }
        Ok(data)
    }
}
