//! Generates `examples/output/measure.pdf`: a floor plan with its scale and
//! dimension lines, a diagram whose axes have different units, and a map that
//! knows where it is on the earth.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar::document::{
    AngleUnit, Annotation, AnnotationKind, AreaUnit, Caption, CoordinateSystem, DeviceColor, DocumentBuilder, FillRule,
    FontId, FractionStyle, GeoMeasure, Leaders, LengthUnit, LineEnding, Metadata, NumberFormat, PageBuilder, PointData,
    Rect, RectilinearMeasure, Viewport, mm,
};

const FONT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
const BLUE: DeviceColor = DeviceColor::Rgb(0.1, 0.3, 0.7);

/// A dimension line with leaders. Its caption is the measured length.
fn dimension(font: FontId, from: (f64, f64), to: (f64, f64), distance: f64, scale: &RectilinearMeasure) -> Annotation {
    let mut line = Annotation::line(from, to);
    if let AnnotationKind::Line(shape) = &mut line.kind {
        shape.endings = (LineEnding::ClosedArrow, LineEnding::ClosedArrow);
        shape.interior = Some(BLUE);
        shape.leaders = Some(Leaders { length: distance, extension: 4.0, offset: 3.0 });
        shape.caption = Some(Caption::new(font, 9.0));
    }
    line.with_color(BLUE).with_line_width(0.7).with_measure(scale.clone())
}

fn plan(doc: &mut DocumentBuilder, font: FontId) -> telchar::Result<()> {
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_text(doc, font, 20.0, 60.0, 770.0, "Floor plan, 1 : 100")?;

    // 1 cm on paper is 1 m.
    let mut scale = RectilinearMeasure::uniform("1 cm = 1 m", "m", 0.1 / mm(1.0));
    for formats in [&mut scale.x, &mut scale.distance, &mut scale.area] {
        formats[0] = formats[0].clone().exact();
    }
    let (left, bottom) = (110.0, 440.0);
    let at = |x: f64, y: f64| (left + mm(10.0 * x), bottom + mm(10.0 * y));
    let walls = [at(0.0, 0.0), at(12.0, 0.0), at(12.0, 5.5), at(7.25, 5.5), at(7.25, 9.0), at(0.0, 9.0)];
    let content = page.content();
    content.fill_rgb(0.96, 0.95, 0.9).stroke_gray(0.15).line_width(4.0).move_to(walls[0].0, walls[0].1);
    for corner in &walls[1..] {
        content.line_to(corner.0, corner.1);
    }
    content.close_path().fill_stroke(FillRule::NonZero);
    content.fill_gray(0.0);

    for annotation in [
        dimension(font, walls[0], walls[1], -32.0, &scale),
        dimension(font, walls[0], walls[5], 32.0, &scale),
        dimension(font, walls[5], walls[4], 24.0, &scale),
        dimension(font, walls[2], walls[1], 24.0, &scale),
    ] {
        page.add_annotation(doc, annotation)?;
    }
    let floor = Annotation::polygon(walls.to_vec()).with_color(BLUE).with_line_width(0.5).with_measure(scale.clone());
    let area = floor.contents.clone().unwrap_or_default();
    page.add_annotation(doc, floor.with_subject("Floor area"))?;
    page.draw_text(doc, font, 12.0, at(1.0, 4.5).0, at(1.0, 4.5).1, &format!("Floor area: {area}"))?;
    let region = Rect::new(60.0, 390.0, 535.0, 740.0);
    page.add_viewport(Viewport::new(region).with_name("Floor plan").with_measure(scale.with_origin(left, bottom)));

    // Hours and degrees cannot be compared: there are no distances.
    let mut hours = RectilinearMeasure::uniform("in X 1 in = 2 h, in Y 1 in = 10 \u{B0}C", "h", 2.0 / 72.0)
        .with_y([NumberFormat::new("\u{B0}C", 10.0 / 72.0).with_fraction(FractionStyle::Decimals(1))], None);
    hours.x =
        vec![NumberFormat::new("h", 2.0 / 72.0), NumberFormat::new("min", 60.0).with_fraction(FractionStyle::Round)];
    let region = Rect::new(90.0, 110.0, 522.0, 326.0);
    page.draw_text(doc, font, 12.0, 90.0, 340.0, "Temperature of a morning")?;
    let content = page.content();
    content.stroke_gray(0.85).line_width(0.5);
    for step in 0..=12 {
        let x = region.llx + 36.0 * f64::from(step);
        content.move_to(x, region.lly).line_to(x, region.ury).stroke();
    }
    for step in 0..=6 {
        let y = region.lly + 36.0 * f64::from(step);
        content.move_to(region.llx, y).line_to(region.urx, y).stroke();
    }
    content.stroke_rgb(0.8, 0.2, 0.1).line_width(1.5);
    let temperature = |hour: f64| 15.0 - 7.0 * ((hour - 3.0) / 12.0 * std::f64::consts::PI).cos();
    for half in 0..=24 {
        let hour = f64::from(half) / 2.0;
        let (x, y) = (region.llx + hour * 36.0, region.lly + temperature(hour) * 7.2);
        if half == 0 {
            content.move_to(x, y)
        } else {
            content.line_to(x, y)
        };
    }
    content.stroke();
    for step in [0, 6, 12] {
        let x = region.llx + 36.0 * f64::from(step);
        page.draw_text(doc, font, 9.0, x - 6.0, 96.0, &format!("{step} h"))?;
    }
    for step in [0, 10, 20, 30] {
        let y = region.lly + 7.2 * f64::from(step);
        page.draw_text(doc, font, 9.0, 56.0, y - 3.0, &format!("{step} \u{B0}C"))?;
    }
    page.add_viewport(Viewport::new(region).with_name("Temperature").with_measure(hours));
    doc.add_page(page)?;
    Ok(())
}

fn map(doc: &mut DocumentBuilder, font: FontId) -> telchar::Result<()> {
    let mut page = PageBuilder::new(Rect::a4());
    page.draw_text(doc, font, 20.0, 60.0, 770.0, "An invented island at a real place")?;
    let region = Rect::new(80.0, 240.0, 500.0, 700.0);
    let (south, north, west, east) = (54.40, 54.44, 12.00, 12.063);
    let measure = GeoMeasure::new(CoordinateSystem::geographic(4326))
        .with_point((0.0, 0.0), (south, west))
        .with_point((0.0, 1.0), (north, west))
        .with_point((1.0, 1.0), (north, east))
        .with_point((1.0, 0.0), (south, east))
        .with_bounds([(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)])
        .with_units(LengthUnit::Kilometre, AreaUnit::SquareKilometre, AngleUnit::Degree);
    let places =
        [("Lighthouse", 54.431, 12.021, 24.0), ("Harbour", 54.412, 12.043, 1.5), ("Hill", 54.424, 12.037, 61.0)];
    let mut data = PointData::new(["LAT", "LON", "ALT", "Place"]);
    for (name, latitude, longitude, altitude) in places {
        data = data.with_point([latitude.into(), longitude.into(), altitude.into(), name.into()]);
    }
    let viewport = Viewport::new(region).with_name("Island").with_measure(measure).with_points(data);

    let content = page.content();
    content.fill_rgb(0.78, 0.88, 0.96).rectangle(region).fill(FillRule::NonZero);
    content.fill_rgb(0.86, 0.91, 0.76).stroke_rgb(0.5, 0.6, 0.4).line_width(1.0);
    let outline = (0..72).map(|step| {
        let angle = f64::from(step) * std::f64::consts::TAU / 72.0;
        let radius = 1.0 + 0.13 * (3.0 * angle).sin() + 0.06 * (5.0 * angle + 1.0).cos();
        (54.4205 + 0.0135 * radius * angle.sin(), 12.0315 + 0.021 * radius * angle.cos())
    });
    for (index, position) in outline.enumerate() {
        let (x, y) = viewport.locate(position).unwrap();
        if index == 0 {
            content.move_to(x, y)
        } else {
            content.line_to(x, y)
        };
    }
    content.close_path().fill_stroke(FillRule::NonZero);
    content.fill_gray(0.0);
    for step in 1..4 {
        let latitude = south + 0.01 * f64::from(step);
        let (_, y) = viewport.locate((latitude, west)).unwrap();
        page.content().stroke_gray(0.6).line_width(0.3).move_to(region.llx, y).line_to(region.urx, y).stroke();
        page.draw_text(doc, font, 8.0, region.llx - 40.0, y - 3.0, &format!("{latitude:.2}\u{B0} N"))?;
        let longitude = west + 0.02 * f64::from(step);
        let (x, _) = viewport.locate((south, longitude)).unwrap();
        page.content().stroke_gray(0.6).line_width(0.3).move_to(x, region.lly).line_to(x, region.ury).stroke();
        page.draw_text(doc, font, 8.0, x - 16.0, region.lly - 14.0, &format!("{longitude:.2}\u{B0} E"))?;
    }
    for (name, latitude, longitude, _) in places {
        let (x, y) = viewport.locate((latitude, longitude)).unwrap();
        page.content().fill_rgb(0.75, 0.1, 0.1).ellipse(x, y, 3.0, 3.0).fill(FillRule::NonZero);
        page.content().fill_gray(0.0);
        page.draw_text(doc, font, 10.0, x + 6.0, y - 3.5, name)?;
    }
    page.draw_text(doc, font, 10.0, 80.0, 190.0, "Programs that know geospatial PDF files show the position")?;
    page.draw_text(doc, font, 10.0, 80.0, 176.0, "below the pointer as latitude and longitude (WGS 84).")?;
    page.add_viewport(viewport);
    doc.add_page(page)?;
    Ok(())
}

fn main() -> telchar::Result<()> {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata { title: Some("Measures and maps".into()), ..Metadata::default() })?;
    let font = doc.add_font(std::fs::read(FONT)?)?;
    plan(&mut doc, font)?;
    map(&mut doc, font)?;
    let bytes = doc.finish()?;
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output");
    std::fs::create_dir_all(dir)?;
    std::fs::write(format!("{dir}/measure.pdf"), &bytes)?;
    println!("wrote measure.pdf ({} bytes)", bytes.len());
    Ok(())
}
