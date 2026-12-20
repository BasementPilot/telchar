//! Soft shadows and glows, and pictures with soft edges (ADR 0056).
//!
//! PDF has no soft shadows: they are gray pictures with transparency, which
//! are calculated here. What throws the shadow stays as it is, so that text
//! can be searched and is sharp at every size.

use crate::annotation_path::{CurvedPath, PathStep};
use crate::appearance::DeviceColor;
use crate::builder::{DocumentBuilder, PageBuilder};
use crate::color_glyph::transformed;
use crate::content::FillRule;
use crate::conversion::rgb_samples;
use crate::coverage::path::{Path, Point, Step, extent};
use crate::coverage::raster::Rule;
use crate::coverage::stroke::{Cap, Join, Style, stroke};
use crate::geometry::{Matrix, Rect};
use crate::graphics::FormBuilder;
use crate::grid::{Frame, Grid, color_of, over, to_byte};
use crate::image::ImageSource;
use crate::lighting::Lighting;
use crate::text::{FontId, ShapedText};
use std::rc::Rc;
use telchar_filters::{DecodeLimits, decode_jpeg};
use telchar_fonts::Font;
use telchar_fonts::color::{ColorGlyph, Paint, PictureEdge};
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{Error, ErrorKind, ObjectId, Result};

/// The finest pixels of a shadow: 300 for each inch.
const FINEST: f64 = 300.0 / 72.0;
/// Paintings of glyphs within each other.
const MAX_DEPTH: usize = 64;
/// The most pixels of a picture that gets soft edges.
const MAX_PICTURE: usize = 100_000_000;

fn bad(message: &str) -> Error {
    Error::new(ErrorKind::InvalidContent, message)
}

fn unsupported(what: &str) -> Error {
    Error::new(ErrorKind::Unsupported("11.6.5"), format!("{what} are not supported"))
}

#[derive(Debug, Clone)]
enum Part {
    /// An area in user space.
    Area(Path, Rule),
    /// A picture, whose unit square is placed by the matrix.
    Picture(Rc<Grid>, Matrix),
}

/// What throws a shadow: shapes, text and pictures, in the coordinates in
/// which they are drawn.
///
/// ```
/// use telchar_document::{DocumentBuilder, PageBuilder, Rect, Shadow, Silhouette};
///
/// # fn main() -> telchar_syntax::Result<()> {
/// # let program = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
/// let mut doc = DocumentBuilder::new();
/// let font = doc.add_font(&program[..])?;
/// let title = doc.shape(font, "Telchar")?;
/// let mut what = Silhouette::new();
/// what.text(&doc, font, 48.0, 72.0, 700.0, &title)?;
/// // 3 points to the right, 3 down, and fading over 6 points.
/// let shadow = doc.add_shadow(&what, &Shadow::new((3.0, -3.0), 6.0))?;
///
/// let mut page = PageBuilder::new(Rect::a4());
/// page.draw_soft_image(shadow.as_ref());
/// page.draw_shaped_text(&mut doc, font, 48.0, 72.0, 700.0, &title)?;
/// doc.add_page(page)?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default)]
pub struct Silhouette {
    parts: Vec<Part>,
}

impl Silhouette {
    /// Nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn area(&mut self, path: Path, rule: Rule) -> &mut Self {
        self.parts.push(Part::Area(path, rule));
        self
    }

    /// Adds a rectangle.
    pub fn rectangle(&mut self, area: Rect) -> &mut Self {
        self.area(Path::rect(&area), Rule::NonZero)
    }

    /// Adds an ellipse with its centre and its radii.
    pub fn ellipse(&mut self, cx: f64, cy: f64, rx: f64, ry: f64) -> &mut Self {
        // Four curves are nearly an ellipse.
        const K: f64 = 0.552_284_75;
        let at = |x: f64, y: f64| (cx + x * rx, cy + y * ry);
        let steps = vec![
            Step::Move(at(1.0, 0.0)),
            Step::Curve(at(1.0, K), at(K, 1.0), at(0.0, 1.0)),
            Step::Curve(at(-K, 1.0), at(-1.0, K), at(-1.0, 0.0)),
            Step::Curve(at(-1.0, -K), at(-K, -1.0), at(0.0, -1.0)),
            Step::Curve(at(K, -1.0), at(1.0, -K), at(1.0, 0.0)),
            Step::Close,
        ];
        self.area(Path { steps }, Rule::NonZero)
    }

    /// Adds what is inside of paths, which are closed for this. Together they
    /// can have holes.
    pub fn fill(&mut self, paths: &[CurvedPath], rule: FillRule) -> &mut Self {
        let mut steps = Vec::new();
        for path in paths {
            add_steps(path, &mut steps);
            steps.push(Step::Close);
        }
        self.area(Path { steps }, if rule == FillRule::EvenOdd { Rule::EvenOdd } else { Rule::NonZero })
    }

    /// Adds a line along a path with ends without caps and round corners.
    pub fn stroke(&mut self, path: &CurvedPath, width: f64) -> &mut Self {
        let mut steps = Vec::new();
        add_steps(path, &mut steps);
        if width > 0.0 && width.is_finite() {
            let style =
                Style { width, cap: Cap::Butt, join: Join::Round, miter_limit: 10.0, dashes: Vec::new(), phase: 0.0 };
            let polygons = stroke(&Path { steps }.flattened(0.1 / FINEST), &style, 0.1 / FINEST);
            self.area(of_polygons(&polygons), Rule::NonZero);
        }
        self
    }

    /// Adds horizontal text that was shaped with `font`, with its baseline
    /// starting at (x, y), like [`PageBuilder::draw_shaped_text`].
    pub fn text(
        &mut self,
        doc: &DocumentBuilder,
        font: FontId,
        size: f64,
        x: f64,
        y: f64,
        text: &ShapedText,
    ) -> Result<&mut Self> {
        let place = Matrix::translate(x, y);
        self.parts.extend(text_parts(doc.font(font)?, size, text)?.into_iter().map(|part| match part {
            Part::Area(path, rule) => Part::Area(path.transformed(&place), rule),
            Part::Picture(grid, matrix) => Part::Picture(grid, matrix.then(&place)),
        }));
        Ok(self)
    }

    /// Adds a picture that fills a rectangle. What is transparent in it
    /// throws no shadow; of JPEG 2000 files, everything does.
    pub fn image(&mut self, image: &ImageSource, area: Rect) -> Result<&mut Self> {
        match image {
            ImageSource::Raw(raw) if raw.alpha.is_some() || raw.color_key.is_some() => {
                let matrix = Matrix { a: area.width(), b: 0.0, c: 0.0, d: area.height(), e: area.llx, f: area.lly };
                self.parts.push(Part::Picture(Rc::new(picture(image)?), matrix));
            }
            _ => {
                self.rectangle(area);
            }
        }
        Ok(self)
    }

    /// The rectangle around everything.
    fn extent(&self) -> Option<Rect> {
        let mut points = Vec::new();
        for part in &self.parts {
            match part {
                Part::Area(path, _) => path.steps.iter().for_each(|step| match *step {
                    Step::Move(p) | Step::Line(p) => points.push(p),
                    Step::Curve(a, b, c) => points.extend([a, b, c]),
                    Step::Close => {}
                }),
                Part::Picture(_, matrix) => {
                    let area = transformed(Rect::from_size(1.0, 1.0), *matrix);
                    points.extend([(area.llx, area.lly), (area.urx, area.ury)]);
                }
            }
        }
        extent(&points).map(|[llx, lly, urx, ury]| Rect { llx, lly, urx, ury })
    }

    /// How much of each pixel is covered, as the opacity of black.
    fn draw(&self, frame: &Frame) -> Grid {
        let mut out = frame.empty();
        let to_pixels = frame.matrix();
        for part in &self.parts {
            match part {
                Part::Area(path, rule) => {
                    let polygons = path.transformed(&to_pixels).polygons(0.1);
                    frame.fill(&polygons, *rule, &mut |at, part| {
                        out.pixels[at] = over(out.pixels[at], [0.0, 0.0, 0.0, part]);
                    });
                }
                Part::Picture(grid, matrix) => {
                    frame.draw(grid, &matrix.then(&to_pixels), &mut |at, pixel| {
                        out.pixels[at] = over(out.pixels[at], [0.0, 0.0, 0.0, pixel[3]]);
                    });
                }
            }
        }
        out
    }
}

fn add_steps(path: &CurvedPath, steps: &mut Vec<Step>) {
    steps.push(Step::Move(path.start));
    steps.extend(path.steps.iter().map(|step| match *step {
        PathStep::Line(end) => Step::Line(end),
        PathStep::Curve(a, b, end) => Step::Curve(a, b, end),
    }));
}

fn of_polygons(polygons: &[Vec<Point>]) -> Path {
    let mut steps = Vec::new();
    for polygon in polygons {
        let step = |(i, p): (usize, &Point)| if i == 0 { Step::Move(*p) } else { Step::Line(*p) };
        steps.extend(polygon.iter().enumerate().map(step));
        steps.push(Step::Close);
    }
    Path { steps }
}

/// The outlines of a text whose baseline begins at the origin; the last part
/// is the one of all glyphs without colours. Those with colours have the
/// outlines of their parts.
fn text_parts(font: &Font, size: f64, text: &ShapedText) -> Result<Vec<Part>> {
    if text.vertical {
        return Err(unsupported("shadows of vertical text"));
    }
    let unit = size / f64::from(font.metrics().units_per_em);
    let (mut out, mut plain, mut x) = (Vec::new(), Path::default(), 0.0);
    for (i, &glyph) in text.glyphs.iter().enumerate() {
        let (dx, dy) = text.offsets.get(i).copied().unwrap_or_default();
        let matrix = Matrix { a: unit, b: 0.0, c: 0.0, d: unit, e: (x + dx) * size / 1000.0, f: dy * size / 1000.0 };
        x += text.advances.get(i).unwrap_or(&0.0) + text.kerning.get(i).unwrap_or(&0.0);
        let color = if text.colored.contains_key(&i) { font.color_glyph(glyph)? } else { None };
        match color {
            Some(ColorGlyph::Painted { paint, .. }) => painted(font, &paint, matrix, 0, &mut out)?,
            Some(ColorGlyph::Picture(shown)) => {
                let image = ImageSource::from_bytes(&shown.data)?;
                let (width, height) = image.size();
                let (width, height) = (f64::from(width) * shown.pixel[0], f64::from(height) * shown.pixel[1]);
                let bottom = match shown.edge {
                    PictureEdge::Top(top) => top - height,
                    PictureEdge::Bottom(bottom) => bottom,
                };
                let place = Matrix { a: width, b: 0.0, c: 0.0, d: height, e: shown.left, f: bottom };
                out.push(Part::Picture(Rc::new(picture(&image)?), place.then(&matrix)));
            }
            // The outline without colours of SVG images is nearly the same.
            _ => plain.steps.extend(Path::of_outline(&font.outline(glyph)?).transformed(&matrix).steps),
        }
    }
    out.push(Part::Area(plain, Rule::NonZero));
    Ok(out)
}

/// The outline of a text for filters of SVG images.
pub(crate) fn text_outline(font: &Font, size: f64, text: &ShapedText) -> Result<Path> {
    let mut parts = text_parts(font, size, text)?;
    match parts.pop() {
        Some(Part::Area(path, _)) if parts.is_empty() => Ok(path),
        _ => Err(unsupported("filters of glyphs with colours")),
    }
}

/// The outlines of a glyph with colours.
fn painted(font: &Font, paint: &Paint, matrix: Matrix, depth: usize, out: &mut Vec<Part>) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::new(ErrorKind::LimitExceeded, "the paintings of a glyph are nested too deeply"));
    }
    match paint {
        Paint::Layers(layers) => layers.iter().try_for_each(|layer| painted(font, layer, matrix, depth + 1, out)),
        Paint::Glyph { glyph, .. } => {
            let path = Path::of_outline(&font.outline(*glyph)?).transformed(&matrix);
            out.push(Part::Area(path, Rule::NonZero));
            Ok(())
        }
        Paint::Transformed { matrix: [a, b, c, d, e, f], paint } => {
            let own = Matrix { a: *a, b: *b, c: *c, d: *d, e: *e, f: *f };
            painted(font, paint, own.then(&matrix), depth + 1, out)
        }
        // One is drawn on the other in nearly all fonts.
        Paint::Composite { source, backdrop, .. } => {
            painted(font, backdrop, matrix, depth + 1, out)?;
            painted(font, source, matrix, depth + 1, out)
        }
        Paint::Solid(_) | Paint::Linear { .. } | Paint::Radial { .. } | Paint::Sweep { .. } => Ok(()),
    }
}

/// How a shadow looks, for [`DocumentBuilder::add_shadow`].
#[derive(Debug, Clone, PartialEq)]
pub struct Shadow {
    /// The colour. The default is black.
    pub color: DeviceColor,
    /// How opaque it is, from 0 to 1. The default is 0.5.
    pub opacity: f64,
    /// How far it is moved to the right and up, in points.
    pub offset: (f64, f64),
    /// Over which distance it fades at its edges, in points. 0 gives a sharp
    /// shadow. This is twice the standard deviation of the blur, as the blur
    /// radius of CSS.
    pub softness: f64,
}

impl Shadow {
    /// A black shadow with half opacity.
    #[must_use]
    pub fn new(offset: (f64, f64), softness: f64) -> Self {
        Self { color: DeviceColor::BLACK, opacity: 0.5, offset, softness }
    }

    /// Light of a colour on all sides.
    #[must_use]
    pub fn glow(color: DeviceColor, softness: f64) -> Self {
        Self { color, opacity: 1.0, offset: (0.0, 0.0), softness }
    }

    /// With another colour.
    #[must_use]
    pub fn with_color(mut self, color: DeviceColor) -> Self {
        self.color = color;
        self
    }

    /// With another opacity.
    #[must_use]
    pub fn with_opacity(mut self, opacity: f64) -> Self {
        self.opacity = opacity;
        self
    }

    fn check(&self) -> Result<()> {
        let is_small = |v: f64| v.abs() <= 14_400.0;
        if !(self.softness >= 0.0 && is_small(self.softness) && is_small(self.offset.0) && is_small(self.offset.1)) {
            return Err(bad("the softness and the offset of a shadow shall be numbers up to 14400"));
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(bad("the opacity of a shadow shall be from 0 to 1"));
        }
        Ok(())
    }
}

/// How a bevel looks, for [`DocumentBuilder::add_bevel`]: light and shade
/// along the edges inside shapes, as if they were raised with sloping
/// edges.
#[derive(Debug, Clone, PartialEq)]
pub struct Bevel {
    /// How wide the sloping edge is, in points.
    pub size: f64,
    /// The direction from which the light comes, in degrees counterclockwise
    /// from the right. The default is 135: from the upper left.
    pub angle: f64,
    /// How high the light is above the page, in degrees from 1 to 90. The
    /// default is 30; higher light gives less shade.
    pub elevation: f64,
    /// The colour of the light. The default is white.
    pub highlight: DeviceColor,
    /// The colour of the shade. The default is black.
    pub shade: DeviceColor,
    /// How opaque light and shade are at most, from 0 to 1. The default is
    /// 0.75.
    pub opacity: f64,
}

impl Bevel {
    /// A bevel with light from the upper left.
    #[must_use]
    pub fn new(size: f64) -> Self {
        Self {
            size,
            angle: 135.0,
            elevation: 30.0,
            highlight: DeviceColor::WHITE,
            shade: DeviceColor::BLACK,
            opacity: 0.75,
        }
    }

    fn check(&self) -> Result<()> {
        if !(self.size > 0.0 && self.size <= 14_400.0) {
            return Err(bad("the size of a bevel shall be above 0 and at most 14400"));
        }
        if !(self.angle.is_finite() && (1.0..=90.0).contains(&self.elevation)) {
            return Err(bad("the elevation of the light of a bevel shall be from 1 to 90 degrees"));
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(bad("the opacity of a bevel shall be from 0 to 1"));
        }
        self.highlight.check()?;
        self.shade.check()
    }
}

/// A picture with the place where it belongs, for
/// [`PageBuilder::draw_soft_image`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoftImage {
    /// The image XObject.
    pub image: ObjectId,
    /// Where it is drawn.
    pub area: Rect,
}

impl DocumentBuilder {
    /// Makes the shadow of shapes, text and pictures. Draw it before them.
    /// `None` if there is nothing to see.
    ///
    /// The shadow is transparent, which PDF/A-1 and older versions of PDF/X
    /// do not allow.
    pub fn add_shadow(&mut self, what: &Silhouette, shadow: &Shadow) -> Result<Option<SoftImage>> {
        shadow.check()?;
        let Some(area) = what.extent() else { return Ok(None) };
        let deviation = shadow.softness / 2.0;
        // The picture ends where nothing can be seen any more.
        let area = wider(area, deviation * 3.2 + 1.0 / FINEST)?;
        let frame = Frame::new(area, if deviation > 0.0 { (10.0 / deviation).min(FINEST) } else { FINEST });
        let mut grid = what.draw(&frame);
        grid.blur(deviation * frame.scale, deviation * frame.scale);
        let frame = Frame { left: frame.left + shadow.offset.0, top: frame.top + shadow.offset.1, ..frame };
        self.write_shadow(grid, frame, shadow)
    }

    /// Makes a shadow that falls into shapes from their edges, as if they
    /// were cut out. Draw it after them. `None` if there is nothing to see.
    ///
    /// Without an offset, and with a light colour, it is a glow inside.
    pub fn add_inner_shadow(&mut self, what: &Silhouette, shadow: &Shadow) -> Result<Option<SoftImage>> {
        shadow.check()?;
        let Some(area) = what.extent() else { return Ok(None) };
        let deviation = shadow.softness / 2.0;
        // The blur outside of the shapes is moved into them.
        let reach = deviation * 3.2 + shadow.offset.0.abs().max(shadow.offset.1.abs());
        let frame = Frame::new(wider(area, reach + 1.0 / FINEST)?, FINEST);
        let grid = what.draw(&frame);
        let mut soft = grid.clone();
        soft.blur(deviation * frame.scale, deviation * frame.scale);
        let mut soft = soft.offset(shadow.offset.0 * frame.scale, shadow.offset.1 * frame.scale);
        for (pixel, shape) in soft.pixels.iter_mut().zip(&grid.pixels) {
            pixel[3] = (1.0 - pixel[3]) * shape[3];
        }
        soft.softness = 0.0;
        self.write_shadow(soft, frame, shadow)
    }

    /// Makes light and shade along the edges inside shapes, text and
    /// pictures, which look raised then. Draw them after the shapes: first
    /// the light, then the shade, as they are in the list. The list is empty
    /// if there is nothing to see.
    ///
    /// The steepest part of the edge stands at 45 degrees. Light and shade
    /// are transparent, which PDF/A-1 and older versions of PDF/X do not
    /// allow.
    pub fn add_bevel(&mut self, what: &Silhouette, bevel: &Bevel) -> Result<Vec<SoftImage>> {
        bevel.check()?;
        let Some(area) = what.extent() else { return Ok(Vec::new()) };
        let frame = Frame::new(wider(area, 1.0 / FINEST)?, FINEST);
        let shape = what.draw(&frame);
        let deviation = bevel.size / 2.0;
        let mut soft = shape.clone();
        soft.blur(deviation * frame.scale, deviation * frame.scale);
        // A blurred edge is steepest in its middle, by 1 / (sqrt(2 pi) s).
        let surface_scale = (2.0 * std::f64::consts::PI).sqrt() * deviation / 2.0;
        let normals = Lighting::normals(&soft, surface_scale, frame.scale);
        let (angle, elevation) = (bevel.angle.to_radians(), bevel.elevation.to_radians());
        let light = [angle.cos() * elevation.cos(), angle.sin() * elevation.cos(), elevation.sin()];
        let flat = elevation.sin();
        let (mut bright, mut dark) = (frame.empty(), frame.empty());
        for (i, normal) in normals.iter().enumerate() {
            let shown = shape.pixels[i][3] * bevel.opacity as f32;
            let lit = normal[0] * light[0] + normal[1] * light[1] + normal[2] * light[2];
            bright.pixels[i][3] = (((lit - flat) / (1.0 - flat).max(1e-9)).clamp(0.0, 1.0) as f32) * shown;
            dark.pixels[i][3] = (((flat - lit) / flat).clamp(0.0, 1.0) as f32) * shown;
        }
        let mut out = Vec::new();
        for (grid, color) in [(bright, bevel.highlight), (dark, bevel.shade)] {
            if let Some((image, area)) = grid.write(frame, Some(color), false, self)? {
                out.push(SoftImage { image, area });
            }
        }
        Ok(out)
    }

    fn write_shadow(&mut self, mut grid: Grid, frame: Frame, shadow: &Shadow) -> Result<Option<SoftImage>> {
        grid.pixels.iter_mut().for_each(|pixel| pixel[3] *= shadow.opacity as f32);
        let written = grid.write(frame, Some(shadow.color), false, self)?;
        Ok(written.map(|(image, area)| SoftImage { image, area }))
    }
}

impl PageBuilder {
    /// Draws a shadow at its place, if there is one.
    pub fn draw_soft_image(&mut self, image: Option<&SoftImage>) -> &mut Self {
        if let Some(SoftImage { image, area }) = image {
            self.draw_image(*image, area.llx, area.lly, area.width(), area.height());
        }
        self
    }
}

impl FormBuilder {
    /// Draws a shadow at its place, if there is one.
    pub fn draw_soft_image(&mut self, image: Option<&SoftImage>) -> &mut Self {
        if let Some(SoftImage { image, area }) = image {
            self.draw_image(*image, area.llx, area.lly, area.width(), area.height());
        }
        self
    }
}

impl ImageSource {
    /// The picture with edges that fade over `width` pixels. Where it was
    /// transparent already, it fades in the same way.
    ///
    /// The result has samples instead of the data of a file. Pictures with
    /// CMYK colours and scans of one bit are not supported.
    pub fn with_soft_edges(&self, width: f64) -> Result<Self> {
        let deviation = checked(width)? / 2.0;
        let plain = self.plain_pixels()?;
        let (columns, rows) = (plain.width as usize, plain.height as usize);
        let opacity = |i: usize| plain.alpha.as_ref().map_or(255, |alpha| alpha[i]);
        // With an edge around it, so that the borders fade as well.
        let edge = (deviation * 3.2).ceil().min(4096.0) as usize + 1;
        let (wide, high) = (columns + 2 * edge, rows + 2 * edge);
        if wide.saturating_mul(high) > MAX_PICTURE {
            return Err(Error::new(ErrorKind::LimitExceeded, "the picture is too large for soft edges"));
        }
        let frame = Frame { left: 0.0, top: 0.0, scale: 1.0, width: wide, height: high };
        let mut grid = frame.empty();
        for row in 0..rows {
            let start = (row + edge) * wide + edge;
            for (column, pixel) in grid.pixels[start..start + columns].iter_mut().enumerate() {
                pixel[3] = f32::from(opacity(row * columns + column)) / 255.0;
            }
        }
        grid.blur(deviation, deviation);
        let mut alpha = Vec::with_capacity(columns * rows);
        for row in 0..rows {
            for column in 0..columns {
                // It is one half at the edge.
                let soft = grid.pixels[(row + edge) * wide + edge + column][3];
                let own = f32::from(opacity(row * columns + column));
                alpha.push((own * (2.0 * soft - 1.0).clamp(0.0, 1.0) + 0.5) as u8);
            }
        }
        Ok(Self::Raw(plain.with_alpha8(alpha)?))
    }

    /// The picture out of focus. `softness` is twice the standard deviation
    /// in pixels, as in [`Shadow::softness`]. Its edges stay where they are,
    /// and keep their opacity if the picture is opaque.
    ///
    /// Drawn behind a clipping path, it looks like frosted glass in front of
    /// the picture. The result has samples instead of the data of a file.
    pub fn blurred(&self, softness: f64) -> Result<Self> {
        let deviation = checked(softness)? / 2.0;
        let plain = self.plain_pixels()?;
        if plain.data.len() / 3 > MAX_PICTURE {
            return Err(Error::new(ErrorKind::LimitExceeded, "the picture is too large to be blurred"));
        }
        let mut grid = grid_of(&plain);
        grid.blur(deviation, deviation);
        // Outside of the picture, nothing has a colour. Dividing by the
        // opacity leaves the average of what is inside.
        let data = grid.pixels.iter().flat_map(|pixel| color_of(*pixel)).collect();
        let mut out = Image::new(plain.width, plain.height, ColorSpace::Rgb, 8, data)?;
        out.icc_profile = plain.icc_profile;
        if plain.alpha.is_some() {
            out = out.with_alpha8(grid.pixels.iter().map(|pixel| to_byte(pixel[3])).collect())?;
        }
        Ok(Self::Raw(out))
    }

    /// Samples with three colours of 8 bits.
    pub(crate) fn plain_pixels(&self) -> Result<Image> {
        let source = match self {
            Self::Raw(raw) if raw.color == ColorSpace::Cmyk => None,
            Self::Raw(raw) => Some(raw.clone()),
            Self::Jpeg { info, data } if info.components == 1 => {
                let decoded = decode_jpeg(data, None, DecodeLimits::default().max_output)?;
                Some(Image::new(decoded.width, decoded.height, ColorSpace::Gray, 8, decoded.samples)?)
            }
            Self::Jpeg { info, .. } => {
                let mut image = rgb_samples(self)?;
                if let Some(image) = &mut image {
                    image.icc_profile.clone_from(&info.icc_profile);
                }
                image
            }
            _ => rgb_samples(self)?,
        };
        let source = source.ok_or_else(|| unsupported("effects for pictures with such colours"))?;
        let rgba = source.to_rgba8();
        let data = rgba.as_chunks::<4>().0.iter().flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]).collect();
        let mut out = Image::new(source.width, source.height, ColorSpace::Rgb, 8, data)?;
        if source.color != ColorSpace::Gray {
            out.icc_profile = source.icc_profile;
        }
        if source.alpha.is_some() || source.color_key.is_some() {
            out = out.with_alpha8(rgba.as_chunks::<4>().0.iter().map(|pixel| pixel[3]).collect())?;
        }
        Ok(out)
    }
}

fn checked(size: f64) -> Result<f64> {
    if (0.0..=10_000.0).contains(&size) {
        Ok(size)
    } else {
        Err(bad("the size of an effect shall be from 0 to 10000 pixels"))
    }
}

fn grid_of(image: &Image) -> Grid {
    let opacity = |i: usize| image.alpha.as_ref().map_or(1.0, |alpha| f32::from(alpha[i]) / 255.0);
    let pixel = |(i, rgb): (usize, &[u8; 3])| {
        let alpha = opacity(i);
        let part = |v: u8| f32::from(v) / 255.0 * alpha;
        [part(rgb[0]), part(rgb[1]), part(rgb[2]), alpha]
    };
    Grid {
        width: image.width as usize,
        height: image.height as usize,
        pixels: image.data.as_chunks::<3>().0.iter().enumerate().map(pixel).collect(),
        softness: 0.0,
    }
}

/// The samples of a picture.
pub(crate) fn picture(image: &ImageSource) -> Result<Grid> {
    Ok(grid_of(&image.plain_pixels()?))
}

fn wider(area: Rect, by: f64) -> Result<Rect> {
    let out = Rect { llx: area.llx - by, lly: area.lly - by, urx: area.urx + by, ury: area.ury + by };
    if out.is_finite() { Ok(out) } else { Err(bad("a shadow needs finite coordinates")) }
}
