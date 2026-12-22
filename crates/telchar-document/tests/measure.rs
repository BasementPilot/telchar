//! Measurement properties (12.9) and geospatial features (12.10).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_document::{
    AngleUnit, Annotation, AreaUnit, CoordinateSystem, Document, DocumentBuilder, FormBuilder, FractionStyle,
    GeoMeasure, ImageSource, LengthUnit, Measure, NumberFormat, PageBuilder, PointData, PointValue, Rect,
    RectilinearMeasure, Viewport, viewport_at,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{Object, ObjectId, Result};

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
}

/// The measure of the standard's example: 1 in is 0.1 mi.
fn miles() -> RectilinearMeasure {
    let mut measure = RectilinearMeasure::uniform("1in = 0.1 mi", "mi", 0.00139)
        .with_distance([
            NumberFormat::new("mi", 1.0),
            NumberFormat::new("ft", 5280.0),
            NumberFormat::new("in", 12.0).with_fraction(FractionStyle::Denominator(8)),
        ])
        .with_area([NumberFormat::new("acres", 640.0)]);
    measure.x[0].fraction = FractionStyle::Decimals(5);
    measure
}

fn map() -> GeoMeasure {
    GeoMeasure::new(CoordinateSystem::geographic(4326))
        .with_point((0.0, 0.0), (52.5, 13.3))
        .with_point((0.0, 1.0), (52.6, 13.3))
        .with_point((1.0, 1.0), (52.6, 13.5))
        .with_point((1.0, 0.0), (52.5, 13.5))
}

fn page_with(viewports: &[Viewport]) -> Result<Vec<u8>> {
    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::a5());
    for viewport in viewports {
        page.add_viewport(viewport.clone());
    }
    doc.add_page(page)?;
    doc.finish()
}

fn read(bytes: &[u8]) -> Vec<Viewport> {
    let doc = Document::open(bytes).unwrap();
    assert_eq!(doc.check(), []);
    doc.viewports(&doc.pages().unwrap()[0]).unwrap()
}

fn fails(viewport: Viewport) -> String {
    page_with(&[viewport]).unwrap_err().to_string()
}

#[test]
fn example_of_the_standard() {
    let viewport = Viewport::new(Rect::new(10.0, 20.0, 300.0, 400.0)).with_name("Trail").with_measure(miles());
    let read = read(&page_with(std::slice::from_ref(&viewport)).unwrap());
    assert_eq!(read, [viewport]);
    let ruler = read[0].ruler().unwrap();
    let length = 1.4505 / 0.00139;
    assert_eq!(ruler.distance_text(&[(10.0, 20.0), (10.0 + length, 20.0)]).unwrap(), "1 mi 2,378 ft 7 5/8 in");
    assert_eq!(ruler.coordinates_text((110.0, 20.0)).unwrap(), ("0.139 mi".into(), "0 mi".into()));
}

#[test]
fn every_option_is_read_back() {
    let formats = vec![
        NumberFormat::new("h", 0.5).with_separators("", ",").with_spacing("", "").with_unit_first(),
        NumberFormat::new("min", 60.0).with_fraction(FractionStyle::Truncate).exact(),
    ];
    let mut measure = miles().with_y(formats, Some(2.5)).with_origin(-3.5, 7.0);
    measure.slope = vec![NumberFormat::new("%", 100.0).with_fraction(FractionStyle::Round)];
    measure.angle = vec![NumberFormat::new("gon", 400.0 / 360.0).with_fraction(FractionStyle::Decimals(7))];
    let first = Viewport::rotated((200.0, 10.0), (20.0, 300.0)).with_measure(measure);
    let projected = CoordinateSystem { projected: true, epsg: Some(25833), wkt: Some("PROJCS[\"x\"]".into()) };
    let mut geo = GeoMeasure::new(projected)
        .with_point((0.0, 0.0), (380_000.0, 5_800_000.0))
        .with_point((1.0, 0.0), (381_000.0, 5_800_000.0))
        .with_point((1.0, 1.0), (381_000.0, 5_801_500.5))
        .with_bounds([(0.1, 0.1), (0.9, 0.1), (0.5, 0.75)])
        .with_display_system(CoordinateSystem::geographic_wkt("GEOGCS[\"y\"]"))
        .with_units(LengthUnit::NauticalMile, AreaUnit::Hectare, AngleUnit::Grad);
    geo.matrix = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 380_000.0, 5_800_000.0, 0.0]);
    let second = Viewport::new(Rect::new(0.0, 0.0, 100.0, 150.0))
        .with_measure(geo)
        .with_points(PointData::altitudes([(52.5, 13.4, 34.5), (52.6, 13.4, 38.0)]))
        .with_points(PointData::new(["LAT", "LON", "Place"]).with_point([52.5.into(), 13.4.into(), "Köln".into()]));
    let plain = Viewport::new(Rect::new(0.0, 0.0, 5.0, 5.0));
    let all = [first, second, plain];
    assert_eq!(read(&page_with(&all).unwrap()), all);
}

#[test]
fn measuring() {
    let scale = RectilinearMeasure::uniform("1 pt = 2 m", "m", 2.0);
    let ruler = scale.ruler();
    let square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
    assert_eq!(ruler.distance(&square), Some(60.0));
    assert_eq!(ruler.area(&square), Some(400.0));
    assert_eq!(ruler.area_text(&square).unwrap(), "400 m\u{B2}");
    assert_eq!(ruler.angle_text((5.0, 0.0), (0.0, 0.0), (3.0, 3.0)).unwrap(), "45\u{B0}");
    assert_eq!(ruler.angle((-5.0, 0.0), (0.0, 0.0), (3.0, 0.0)), Some(180.0));
    assert_eq!(ruler.angle((0.0, 0.0), (0.0, 0.0), (3.0, 0.0)), None);
    assert_eq!(ruler.slope((0.0, 0.0), (4.0, 1.0)), Some(0.25));
    assert_eq!(ruler.slope((0.0, 0.0), (0.0, 1.0)), None);
    assert_eq!(ruler.slope_text((0.0, 0.0), (4.0, 1.0)), None, "there are no formats for slopes");
    assert_eq!(ruler.distance(&[]), Some(0.0));
    assert_eq!(ruler.area(&[]), None);
}

#[test]
fn different_axes() {
    // In X 1 unit is 1 m, in Y 1 unit is 30 cm.
    let y = [NumberFormat::new("cm", 30.0)];
    let scale = RectilinearMeasure::uniform("x", "m", 1.0).with_y(y.clone(), Some(0.01));
    let (a, b) = ((0.0, 0.0), (4.0, 10.0));
    assert_eq!(scale.ruler().coordinates(b), Some((4.0, 300.0)));
    assert_eq!(scale.ruler().distance(&[a, b]), Some(5.0));
    assert_eq!(scale.ruler().slope(a, b), Some(75.0));
    // Time and temperature cannot be compared.
    let scale = RectilinearMeasure::uniform("x", "h", 1.0).with_y(y, None);
    assert_eq!(scale.ruler().distance(&[a, b]), None);
    assert_eq!(scale.ruler().area(&[a, b, (3.0, 3.0)]), None);
    assert_eq!(scale.ruler().angle(b, a, (3.0, 3.0)), None);
    assert_eq!(scale.ruler().slope(a, b), Some(75.0));
    assert_eq!(scale.ruler().coordinates_text(b).unwrap(), ("4 h".into(), "300 cm".into()));
}

#[test]
fn directions_of_viewports() {
    let scale = RectilinearMeasure::uniform("x", "m", 1.0);
    // The point (12, 23) in viewports between (10, 20) and (110, 220).
    for (first, opposite, expected) in [
        ((10.0, 20.0), (110.0, 220.0), (2.0, 3.0)),
        ((110.0, 20.0), (10.0, 220.0), (3.0, 98.0)),
        ((110.0, 220.0), (10.0, 20.0), (98.0, 197.0)),
        ((10.0, 220.0), (110.0, 20.0), (197.0, 2.0)),
    ] {
        let viewport = Viewport::rotated(first, opposite).with_measure(scale.clone());
        assert_eq!(viewport.ruler().unwrap().coordinates((12.0, 23.0)), Some(expected));
        // Inside, all coordinates are positive, also on the earth.
        let map = viewport.with_measure(map());
        assert!(close(map.position(first).unwrap(), (52.5, 13.3)));
        assert!(close(map.position(opposite).unwrap(), (52.6, 13.5)));
        assert!(close(map.locate(map.position((12.0, 23.0)).unwrap()).unwrap(), (12.0, 23.0)));
    }
}

#[test]
fn the_last_viewport_is_in_front() {
    let viewport = |size, name: &str| Viewport::new(Rect::new(0.0, 0.0, size, size)).with_name(name);
    let all = [viewport(100.0, "back"), viewport(50.0, "front")];
    let name = |p| viewport_at(&all, p).and_then(|v| v.name.as_deref());
    assert_eq!(name((10.0, 10.0)), Some("front"));
    assert_eq!(name((50.0, 50.0)), Some("front"));
    assert_eq!(name((60.0, 10.0)), Some("back"));
    assert_eq!(name((101.0, 10.0)), None);
}

#[test]
fn annotations() {
    let scale = RectilinearMeasure::uniform("1 pt = 1 m", "m", 1.0);
    let corners = [(10.0, 10.0), (40.0, 10.0), (40.0, 50.0)];
    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::a5());
    let shapes = [
        Annotation::line((10.0, 10.0), (40.0, 50.0)),
        Annotation::poly_line(corners),
        Annotation::polygon(corners),
        Annotation::polygon(corners).with_contents("My area"),
    ];
    for shape in shapes {
        page.add_annotation(&mut doc, shape.with_measure(scale.clone())).unwrap();
    }
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), []);
    let read = doc.annotations(&doc.pages().unwrap()[0]).unwrap();
    let expected = [
        ("LineDimension", "50 m"),
        ("PolyLineDimension", "70 m"),
        ("PolygonDimension", "600 m\u{B2}"),
        ("PolygonDimension", "My area"),
    ];
    for (annotation, (intent, contents)) in read.iter().zip(expected) {
        assert_eq!(annotation.contents.as_deref(), Some(contents));
        assert_eq!(*annotation.dict.get_name("IT").unwrap(), intent);
        assert_eq!(doc.measure_of(&annotation.dict).unwrap(), Some(scale.clone().into()));
    }

    // Adding to an existing document.
    let mut annotator = doc.annotate().unwrap();
    annotator.add(0, Annotation::line((0.0, 0.0), (7.0, 0.0)).with_measure(scale.clone())).unwrap();
    let bytes = annotator.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), []);
    assert_eq!(doc.annotations(&doc.pages().unwrap()[0]).unwrap()[4].contents.as_deref(), Some("7 m"));

    let mut doc = DocumentBuilder::new();
    let mut page = PageBuilder::new(Rect::a5());
    let wrong = Annotation::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)).with_measure(scale.clone());
    assert!(page.add_annotation(&mut doc, wrong).unwrap_err().to_string().contains("only lines"));
    let mut doc = DocumentBuilder::with_version(Version { major: 1, minor: 6 });
    let line = Annotation::line((0.0, 0.0), (7.0, 0.0)).with_measure(scale);
    assert!(page.add_annotation(&mut doc, line).unwrap_err().to_string().contains("PDF 1.7"));
}

#[test]
fn images_and_forms() {
    let mut doc = DocumentBuilder::new();
    let image = Image::new(1, 1, ColorSpace::Gray, 8, vec![0]).unwrap();
    let image = doc.add_image(&ImageSource::Raw(image)).unwrap();
    let form = doc.add_form(FormBuilder::new(Rect::new(0.0, 0.0, 9.0, 9.0))).unwrap();
    let points = PointData::altitudes([(52.5, 13.4, 34.5)]);
    doc.set_measure(image, &map().into(), std::slice::from_ref(&points)).unwrap();
    let scale = Measure::from(miles());
    doc.set_measure(form, &scale, &[]).unwrap();
    let error = doc.set_measure(form, &scale, std::slice::from_ref(&points)).unwrap_err().to_string();
    assert!(error.contains("need a geospatial measure"), "{error}");
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    let other = doc.add_object(Object::Dictionary(telchar_syntax::Dictionary::new()));
    assert!(doc.set_measure(other, &scale, &[]).unwrap_err().to_string().contains("only viewports"));
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), []);
    let Some(telchar_syntax::IndirectBody::Stream(stream)) = doc.file().get(image).unwrap() else { panic!() };
    assert_eq!(doc.measure_of(&stream.dict).unwrap(), Some(map().into()));
    assert_eq!(doc.point_data_of(&stream.dict).unwrap(), [points]);

    let mut doc = DocumentBuilder::with_version(Version::PDF_1_7);
    let form = doc.add_form(FormBuilder::new(Rect::new(0.0, 0.0, 9.0, 9.0))).unwrap();
    assert!(doc.set_measure(form, &scale, &[]).unwrap_err().to_string().contains("PDF 2.0"));
}

#[test]
fn versions_of_viewports() {
    let write = |minor, measure: Measure| {
        let mut doc = DocumentBuilder::with_version(Version { major: 1, minor });
        let mut page = PageBuilder::new(Rect::a5());
        page.add_viewport(Viewport::new(Rect::new(0.0, 0.0, 9.0, 9.0)).with_measure(measure));
        doc.add_page(page).and_then(|_| doc.finish()).map(|_| ()).map_err(|e| e.to_string())
    };
    assert!(write(5, miles().into()).unwrap_err().contains("PDF 1.6"));
    assert_eq!(write(6, miles().into()), Ok(()));
    assert!(write(7, map().into()).unwrap_err().contains("PDF 2.0"));
}

#[test]
fn rejected_measures() {
    let region = || Viewport::new(Rect::new(0.0, 0.0, 9.0, 9.0));
    let with = |change: fn(&mut RectilinearMeasure)| {
        let mut measure = miles();
        change(&mut measure);
        fails(region().with_measure(measure))
    };
    assert!(fails(Viewport::rotated((1.0, 1.0), (1.0, 5.0))).contains("not empty"));
    assert!(fails(Viewport::rotated((1.0, 1.0), (f64::NAN, 5.0))).contains("finite"));
    assert!(fails(region().with_measure(Measure::Other("X".into()))).contains("cannot be written"));
    assert!(with(|m| m.x.clear()).contains("formats X"));
    assert!(with(|m| m.distance.clear()).contains("formats D"));
    assert!(with(|m| m.area.clear()).contains("formats A"));
    assert!(with(|m| m.x[0].factor = 0.0).contains("positive"));
    assert!(with(|m| m.x[0].factor = f64::INFINITY).contains("positive"));
    assert!(with(|m| m.x[0].fraction = FractionStyle::Denominator(0)).contains("denominator"));
    assert!(with(|m| m.x[0].fraction = FractionStyle::Decimals(13)).contains("decimal places"));
    assert!(with(|m| m.distance.reverse()).contains("descending"));
    assert!(with(|m| m.origin = Some((f64::NAN, 0.0))).contains("origin"));
    assert!(with(|m| m.y_to_x = Some(1.0)).contains("only meaningful"));
    assert!(with(|m| (m.y, m.y_to_x) = (m.x.clone(), Some(-1.0))).contains("positive"));

    let geo = |change: fn(&mut GeoMeasure)| {
        let mut measure = map();
        change(&mut measure);
        fails(region().with_measure(measure))
    };
    assert!(geo(|m| m.points.truncate(2)).contains("three points"));
    assert!(geo(|m| m.points[0].local = None).contains("place in the region"));
    assert!(geo(|m| m.points[0].local = Some((2.0, 0.0))).contains("0 to 1"));
    assert!(geo(|m| m.points[0].position = (113.0, 52.0)).contains("latitude and longitude"));
    assert!(geo(|m| m.points[0].position.0 = f64::NAN).contains("latitude and longitude"));
    assert!(geo(|m| m.bounds = Some(vec![(0.0, 0.0), (0.0, 1.5), (1.0, 1.0)])).contains("0 to 1"));
    assert!(geo(|m| m.bounds = Some(vec![(0.0, 0.0)])).contains("three corners"));
    assert!(geo(|m| m.matrix = Some([1.0; 12])).contains("projected"));
    assert!(geo(|m| (m.system.projected, m.matrix) = (true, Some([f64::NAN; 12]))).contains("finite"));
    assert!(geo(|m| m.system.epsg = None).contains("needs an EPSG code"));
    assert!(geo(|m| m.system.wkt = Some("x".into())).contains("either an EPSG code"));
    assert!(geo(|m| m.system = CoordinateSystem::geographic_wkt("Köln")).contains("ASCII"));
    assert!(geo(|m| m.display_system = Some(CoordinateSystem::projected_wkt(" "))).contains("ASCII"));

    let data = |points: PointData| fails(region().with_measure(map()).with_points(points));
    assert!(data(PointData::default()).contains("need names"));
    assert!(data(PointData::new(["a", "a"])).contains("twice"));
    assert!(data(PointData::new(["a", "b"]).with_point([1.0.into()])).contains("a value for each name"));
    assert!(data(PointData::new(["LAT"]).with_point(["x".into()])).contains("shall be numbers"));
    assert!(data(PointData::new(["a"]).with_point([f64::NAN.into()])).contains("finite"));
    assert!(data(PointData::new(["a"]).with_point([PointValue::Other(Object::Null)])).contains("cannot be written"));
    assert!(fails(region().with_points(PointData::new(["a"]))).contains("geospatial measure"));
}

/// A page with these entries, next to an object 4.
fn raw(page: &str, other: &str) -> Vec<u8> {
    let object = |source: &str| telchar_syntax::parse_object(source.as_bytes()).unwrap();
    let mut file = FileWriter::new(Version::PDF_2_0);
    let ids: Vec<ObjectId> = (0..4).map(|_| file.reserve()).collect();
    file.set(ids[0], object("<</Type/Catalog/Pages 2 0 R>>")).unwrap();
    file.set(ids[1], object("<</Type/Pages/Kids[3 0 R]/Count 1>>")).unwrap();
    file.set(ids[2], object(&format!("<</Type/Page/Parent 2 0 R/Resources<<>>/MediaBox[0 0 9 9]{page}>>"))).unwrap();
    file.set(ids[3], object(other)).unwrap();
    file.write(&TrailerInfo { root: ids[0], info: None }).unwrap()
}

fn problems(bytes: &[u8]) -> Vec<String> {
    let found = Document::open(bytes).unwrap().check();
    found.into_iter().map(|d| format!("{} {}", d.clause, d.message)).collect()
}

#[track_caller]
fn one_problem(measure: &str, expected: &str) {
    let found = problems(&raw(&format!("/VP[<</BBox[0 0 9 9]{measure}>>]"), "null"));
    assert!(found.len() == 1 && found[0].contains(expected), "{measure}: {found:?}");
}

#[test]
fn defaults_of_the_standard() {
    let bytes = raw(
        "/VP 4 0 R",
        "[<</BBox[9 9 0 0]/Measure<</R(x)/X[<</U(m)/C 2>>]/D[<</U(m)/C 1/F/F>>]/A[<</U(a)/C 1/RD()>>]>>>>]",
    );
    assert_eq!(problems(&bytes), [""; 0]);
    let doc = Document::open(&bytes).unwrap();
    let viewports = doc.viewports(&doc.pages().unwrap()[0]).unwrap();
    let Some(Measure::Rectilinear(measure)) = &viewports[0].measure else { panic!("RL is the default") };
    assert_eq!(measure.x, [NumberFormat::new("m", 2.0)]);
    assert_eq!(measure.distance[0].fraction, FractionStyle::Denominator(16));
    assert_eq!(viewports[0].ruler().unwrap().coordinates((9.0, 9.0)), Some((0.0, 0.0)));
}

#[test]
fn diagnostics_of_rectilinear_measures() {
    let rest = "/D[<</U(m)/C 1>>]/A[<</U(m)/C 1>>]";
    for (source, expected) in [
        ("/Type/X", "12.9.1 page 1: the Type of this dictionary shall be Viewport"),
        ("/Measure 1", "Measure shall be a dictionary"),
        ("/Measure<</Subtype 1>>", "Subtype of a measure shall be a name"),
    ] {
        one_problem(source, expected);
    }
    let with = |x: &str, expected: &str| one_problem(&format!("/Measure<</R(x)/X[{x}]{rest}>>"), expected);
    with("", "array X is empty");
    with("1", "number format shall be a dictionary");
    with("<</U(m)>>", "conversion factor C");
    with("<</C 1>>", "label U");
    with("<</U(m)/C 1/F/X>>", "F of a number format");
    with("<</U(m)/C 1/D 5>>", "a multiple of 10 for decimals");
    with("<</U(m)/C 1/F/F/D 0>>", "positive integer");
    with("<</U(m)/C 1/O/X>>", "O of a number format");
    with("<</U(m)/C 1/Type/X>>", "shall be NumberFormat");
    with("<</U(m)/C 1>><</U(m)/C .5>>", "descending order");
    one_problem(&format!("/Measure<</X[<</U(m)/C 1>>]{rest}>>"), "scale ratio R");
    one_problem(&format!("/Measure<</R(x){rest}>>"), "number formats X");
    one_problem(&format!("/Measure<</R(x)/X 1{rest}>>"), "X of a measure shall be an array");
    one_problem(&format!("/Measure<</R(x)/X[<</U(m)/C 1>>]{rest}/O[1]>>"), "pairs of numbers");
    one_problem(&format!("/Measure<</R(x)/X[<</U(m)/C 1>>]{rest}/O[1 2 3 4]>>"), "O of a measure");
    one_problem(&format!("/Measure<</R(x)/X[<</U(m)/C 1>>]{rest}/CYX/a>>"), "CYX shall be a number");
}

#[test]
fn diagnostics_of_geospatial_measures() {
    let system = "/GCS<</Type/GEOGCS/EPSG 4326>>";
    let points = "/GPTS[1 1 1 2 2 1]/LPTS[0 0 0 1 1 0]";
    let with = |source: &str, expected: &str| one_problem(&format!("/Measure<</Subtype/GEO{source}>>"), expected);
    with(points, "coordinate system GCS");
    with(system, "positions GPTS");
    with(&format!("{system}/GPTS[1 1 1]"), "GPTS shall be an array of pairs");
    with(&format!("{system}/GPTS[1 1 100 1]"), "12.10.2 page 1: GPTS shall be pairs of latitude");
    with(&format!("{system}/GPTS[1 1 1 2]/LPTS[0 0]"), "same number of points");
    with(&format!("{system}/GPTS[1 1]/LPTS[0 2]"), "LPTS shall be points in a unit square");
    with(&format!("{system}{points}/Bounds[0 0 0 2 1 1]"), "Bounds shall be points");
    with(&format!("{system}{points}/PDU[/M/M/M]"), "PDU shall name");
    with(&format!("{system}{points}/PDU 1"), "PDU shall name");
    with(&format!("{system}{points}/DCS 1"), "DCS shall be a dictionary");
    with(&format!("{points}/GCS<</EPSG 1>>"), "GEOGCS or PROJCS");
    with(&format!("{points}/GCS<</Type/GEOGCS>>"), "12.10.3 page 1: GCS shall have an EPSG code");
    with(&format!("{points}/GCS<</Type/PROJCS>>"), "12.10.4 page 1: GCS shall have an EPSG code");
    with(&format!("{points}/GCS<</Type/GEOGCS/EPSG 1/WKT(x)>>"), "shall not have both");
    with(&format!("{points}/GCS<</Type/GEOGCS/EPSG(x)>>"), "EPSG of GCS shall be a code");
    with(&format!("{points}/GCS<</Type/GEOGCS/EPSG 1/WKT 1>>"), "WKT of GCS shall be a string");
    with(&format!("{points}/GCS<</Type/GEOGCS/WKT<E4>>>"), "ASCII");
    with(&format!("{points}/GCS<</Type/PROJCS/EPSG 1>>/PCSM[1 2]"), "twelve numbers");

    // Allowed: both descriptions of a projected system, and a matrix that is
    // ignored.
    for source in [
        format!("{points}/GCS<</Type/PROJCS/EPSG 1/WKT(x)>>"),
        format!("{system}{points}/PCSM[1 2]"),
        format!("{system}/GPTS[1 1]"),
    ] {
        let page = format!("/VP[<</BBox[0 0 9 9]/Measure<</Subtype/GEO{source}>>>>]");
        assert_eq!(problems(&raw(&page, "null")), [""; 0]);
    }
}

#[test]
fn diagnostics_of_point_data() {
    let measure = "/Measure<</Subtype/GEO/GCS<</Type/GEOGCS/EPSG 4326>>/GPTS[1 1]>>";
    let with = |source: &str, expected: &str| one_problem(&format!("{measure}/PtData {source}"), expected);
    with("1", "PtData shall be a dictionary");
    with("[1]", "items of PtData");
    with("<</Type/PtData/Subtype/Cloud>>", "Names and XPTS");
    with("<</Type/PtData/Subtype/Cloud/Names[1]/XPTS[]>>", "shall be names");
    with("<</Type/PtData/Subtype/Cloud/Names[/LAT]/XPTS[[1 2]]>>", "a value for each name");
    with("<</Type/PtData/Subtype/Cloud/Names[/LAT]/XPTS[1]>>", "a value for each name");
    with("<</Type/PtData/Subtype/Cloud/Names[/LAT]/XPTS[[(x)]]>>", "shall be numbers");
    with("<</Type/PtData/Names[/LAT]/XPTS[[1]]>>", "the Subtype of point data shall be Cloud");
    one_problem("/PtData<</Type/PtData/Subtype/Cloud/Names[/LAT]/XPTS[[1]]>>", "12.10.5 page 1: PtData is only for");
}

#[test]
fn damaged_viewports() {
    for (page, expected) in [
        ("/VP 1", "VP shall be an array"),
        ("/VP[1]", "a viewport shall be a dictionary"),
        ("/VP[<<>>]", "BBox of a viewport shall be a rectangle"),
        ("/VP[<</BBox[1 2 3]>>]", "pairs of numbers"),
        ("/VP[<</BBox[1 1 1 5]>>]", "is empty"),
    ] {
        let bytes = raw(page, "null");
        let found = problems(&bytes);
        assert!(found.len() == 1 && found[0].contains(expected), "{page}: {found:?}");
        let doc = Document::open(&bytes).unwrap();
        assert!(doc.viewports(&doc.pages().unwrap()[0]).is_err());
    }
    // One damaged viewport does not hide the problems of others.
    assert_eq!(problems(&raw("/VP[1<</BBox[0 0 1 1]/Type/X>>]", "null")).len(), 2);
    let line = "<</Type/Annot/Subtype/Line/Rect[0 0 9 9]/L[0 0 1 1]/Contents(x)/Measure<</R(x)>>>>";
    let found = problems(&raw("/Annots[4 0 R]", line));
    let count = found.iter().filter(|p| p.contains("page 1, Line annotation: a measure shall have")).count();
    assert_eq!(count, 3, "{found:?}");
}

#[test]
fn many_decimal_places() {
    for places in [9, 10, 12] {
        let mut measure = miles();
        measure.x[0].fraction = FractionStyle::Decimals(places);
        let viewport = Viewport::new(Rect::new(10.0, 20.0, 300.0, 400.0)).with_measure(measure);
        assert_eq!(read(&page_with(std::slice::from_ref(&viewport)).unwrap()), [viewport]);
    }
}
