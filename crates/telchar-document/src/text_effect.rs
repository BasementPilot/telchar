//! How text looks beyond its colour: outlines, fills with gradients or
//! pictures, invisible text, and text along a path (ADR 0059).
//!
//! Everything stays text: it can be selected, searched and read aloud. The
//! looks are those of the text rendering modes (9.3.6) and of patterns
//! (8.7); a path places each glyph with its own text matrix (9.4.2).

use crate::annotation::Point;
use crate::annotation_path::CurvedPath;
use crate::appearance::DeviceColor;
use crate::builder::{DocumentBuilder, PageBuilder, ResourceKind, Resources};
use crate::content::{ContentBuilder, LineJoin};
use crate::geometry::{Matrix, Rect};
use crate::graphics::FormBuilder;
use crate::marked::SpanProperties;
use crate::pattern::TilingPattern;
use crate::text::{FontId, ShapedText, TextRenderingMode};
use std::collections::BTreeMap;
use telchar_syntax::{Error, ErrorKind, ObjectId, Result};

/// Straight lines for each curve of a path that carries text.
const LINES_PER_CURVE: u32 = 64;

/// What paints the inside or the outline of text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TextPaint {
    /// A colour.
    Color(DeviceColor),
    /// A pattern from [`DocumentBuilder::add_shading_pattern`] (a gradient),
    /// [`DocumentBuilder::add_picture_pattern`] or
    /// [`DocumentBuilder::add_tiling_pattern`] with its own colours. It lies
    /// in the space of the page or form, not of the text (8.7.2).
    Pattern(ObjectId),
}

impl TextPaint {
    fn check(self) -> Result<()> {
        match self {
            Self::Color(color) => color.check(),
            Self::Pattern(_) => Ok(()),
        }
    }

    fn fill(self, resources: &mut Resources, content: &mut ContentBuilder) {
        match self {
            Self::Color(color) => color.fill(content),
            Self::Pattern(id) => {
                let name = resources.add(ResourceKind::Pattern, id);
                content.fill_pattern(&name);
            }
        }
    }

    fn stroke(self, resources: &mut Resources, content: &mut ContentBuilder) {
        match self {
            Self::Color(color) => color.stroke(content),
            Self::Pattern(id) => {
                let name = resources.add(ResourceKind::Pattern, id);
                content.stroke_pattern(&name);
            }
        }
    }
}

/// The line around each glyph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextOutline {
    /// How wide the line is, in points. Half of it lies inside the glyph.
    pub width: f64,
    /// What paints it.
    pub paint: TextPaint,
    /// How lines meet at corners. Round joins keep sharp corners of glyphs
    /// from sticking out.
    pub join: LineJoin,
}

impl TextOutline {
    /// A line of a colour with round corners.
    #[must_use]
    pub fn new(width: f64, color: DeviceColor) -> Self {
        Self { width, paint: TextPaint::Color(color), join: LineJoin::Round }
    }
}

/// How text is painted, for [`PageBuilder::draw_text_with_look`].
///
/// Without inside and outline, the text is invisible, as the text that
/// recognition of characters puts on a scan.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextLook {
    /// What paints the inside of the glyphs; `None` leaves it empty.
    pub fill: Option<TextPaint>,
    /// The line around the glyphs, drawn over the inside.
    pub outline: Option<TextOutline>,
}

impl TextLook {
    /// Glyphs filled with a pattern, such as a gradient or a picture.
    #[must_use]
    pub fn filled(paint: TextPaint) -> Self {
        Self { fill: Some(paint), outline: None }
    }

    /// Only the outlines of the glyphs.
    #[must_use]
    pub fn outlined(outline: TextOutline) -> Self {
        Self { fill: None, outline: Some(outline) }
    }

    /// Text that is not seen, but can be selected and searched.
    #[must_use]
    pub fn invisible() -> Self {
        Self::default()
    }

    /// With a line around the glyphs.
    #[must_use]
    pub fn with_outline(mut self, outline: TextOutline) -> Self {
        self.outline = Some(outline);
        self
    }

    fn mode(&self) -> TextRenderingMode {
        match (self.fill.is_some(), self.outline.is_some()) {
            (true, false) => TextRenderingMode::Fill,
            (false, true) => TextRenderingMode::Stroke,
            (true, true) => TextRenderingMode::FillStroke,
            (false, false) => TextRenderingMode::Invisible,
        }
    }

    fn check(&self) -> Result<()> {
        if let Some(fill) = self.fill {
            fill.check()?;
        }
        if let Some(outline) = self.outline {
            outline.paint.check()?;
            if !(outline.width.is_finite() && outline.width > 0.0 && outline.width <= 1000.0) {
                return Err(bad("the width of an outline of text shall be above 0 and at most 1000"));
            }
        }
        Ok(())
    }

    /// Sets the graphics state for the look; the caller saves and restores.
    fn apply(&self, resources: &mut Resources, content: &mut ContentBuilder) {
        if let Some(fill) = self.fill {
            fill.fill(resources, content);
        }
        if let Some(outline) = self.outline {
            outline.paint.stroke(resources, content);
            content.line_width(outline.width).line_join(outline.join);
        }
        content.rendering_mode(self.mode());
    }
}

fn bad(message: &str) -> Error {
    Error::new(ErrorKind::InvalidContent, message)
}

fn unsupported(clause: &'static str, what: &str) -> Error {
    Error::unsupported(clause, format!("{what} are not supported"))
}

impl DocumentBuilder {
    /// A pattern that repeats a picture: once it fills `area`, and then
    /// the areas of the same size around it (8.7.3). As
    /// [`TextPaint::Pattern`], it fills text with the picture.
    ///
    /// `image` is an image XObject, for example from
    /// [`DocumentBuilder::add_image`].
    pub fn add_picture_pattern(&mut self, image: ObjectId, area: Rect) -> Result<ObjectId> {
        let (width, height) = (area.width(), area.height());
        let is_usable = |v: f64| v.is_finite() && v > 0.0;
        if !(is_usable(width) && is_usable(height) && area.llx.is_finite() && area.lly.is_finite()) {
            return Err(bad("the area of a picture pattern shall have a width and a height above 0"));
        }
        let mut pattern = TilingPattern::colored(Rect::new(0.0, 0.0, width, height), width, height);
        pattern.set_matrix(Matrix::translate(area.llx, area.lly));
        let name = pattern.resources().add(ResourceKind::XObject, image);
        pattern.content().draw_image(&name, 0.0, 0.0, width, height);
        self.add_tiling_pattern(pattern)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn show_text_with_look(
        &mut self,
        resources: &mut Resources,
        content: &mut ContentBuilder,
        font: FontId,
        size: f64,
        at: Point,
        text: &ShapedText,
        look: &TextLook,
    ) -> Result<f64> {
        look.check()?;
        if !text.colored.is_empty() {
            return Err(unsupported(
                "9.3.6",
                "looks of glyphs with colours of their own (switch them off with set_color_glyphs before shaping)",
            ));
        }
        content.save();
        look.apply(resources, content);
        let width = self.show_text(resources, content, font, size, at, text);
        content.restore();
        width
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn show_text_on_path(
        &mut self,
        resources: &mut Resources,
        content: &mut ContentBuilder,
        font: FontId,
        size: f64,
        path: &CurvedPath,
        start: f64,
        text: &ShapedText,
    ) -> Result<f64> {
        if text.vertical {
            return Err(unsupported("9.4.2", "paths for vertical text"));
        }
        if !text.reversed_words.is_empty() {
            return Err(unsupported("9.4.2", "paths for text from right to left"));
        }
        if !text.colored.is_empty() {
            return Err(unsupported(
                "9.4.2",
                "glyphs with colours of their own on paths (switch them off with set_color_glyphs before shaping)",
            ));
        }
        path.check()?;
        if !(start.is_finite() && size.is_finite() && size > 0.0) {
            return Err(bad("the start on a path and the font size shall be numbers, the size above 0"));
        }
        let track = Track::new(path);
        let object = self.font_object(font)?;
        let name = resources.add(ResourceKind::Font, object);
        let unit = size / 1000.0;
        let ends: BTreeMap<usize, usize> =
            text.replacements.iter().map(|(range, _)| (range.end, range.start)).collect();
        let starts: BTreeMap<usize, &str> =
            text.replacements.iter().map(|(range, actual)| (range.start, actual.as_str())).collect();
        content.begin_text().font(&name, size);
        let mut x = start;
        for i in 0..text.glyphs.len() {
            if ends.contains_key(&i) {
                content.end_marked_content();
            }
            if let Some(actual) = starts.get(&i) {
                content.begin_span(&SpanProperties {
                    actual_text: Some((*actual).to_owned()),
                    ..SpanProperties::default()
                });
            }
            let advance = text.advances.get(i).copied().unwrap_or(0.0) * unit;
            let (dx, dy) = text.offsets.get(i).map_or((0.0, 0.0), |&(dx, dy)| (dx * unit, dy * unit));
            // The middle of a glyph decides where it is, as in SVG.
            if let Some(((px, py), angle)) = track.place(x + dx + advance / 2.0) {
                let (sin, cos) = angle.sin_cos();
                let (ox, oy) = (px - cos * advance / 2.0 - sin * dy, py - sin * advance / 2.0 + cos * dy);
                content.text_matrix(Matrix { a: cos, b: sin, c: -sin, d: cos, e: ox, f: oy });
                content.show(&single(text, i));
            }
            x += advance + text.kerning.get(i).copied().unwrap_or(0.0) * unit;
        }
        if ends.contains_key(&text.glyphs.len()) {
            content.end_marked_content();
        }
        content.end_text();
        Ok(text.width(size))
    }
}

/// One glyph of a text.
fn single(text: &ShapedText, i: usize) -> ShapedText {
    let one = |list: &[f64]| list.get(i).copied().into_iter().collect();
    ShapedText {
        glyphs: text.glyphs.get(i).copied().into_iter().collect(),
        codes: text.codes.get(i).copied().into_iter().collect(),
        advances: one(&text.advances),
        kerning: Vec::new(),
        offsets: Vec::new(),
        vertical: false,
        single_byte: text.single_byte,
        replacements: Vec::new(),
        reversed_words: Vec::new(),
        spaces: Vec::new(),
        colored: BTreeMap::new(),
    }
}

/// A path as straight lines, with the length until each point.
struct Track {
    points: Vec<(Point, f64)>,
}

impl Track {
    fn new(path: &CurvedPath) -> Self {
        let mut points = Vec::new();
        let mut length = 0.0;
        let mut last: Option<Point> = None;
        for point in path.points_with(LINES_PER_CURVE) {
            if let Some(before) = last {
                length += (point.0 - before.0).hypot(point.1 - before.1);
            }
            points.push((point, length));
            last = Some(point);
        }
        Self { points }
    }

    /// The point after a length, and the direction there in radians.
    fn place(&self, at: f64) -> Option<(Point, f64)> {
        let length = self.points.last()?.1;
        if !(0.0..=length).contains(&at) {
            return None;
        }
        // The first piece that ends there or later and has a length.
        let i = self.points.partition_point(|point| point.1 < at).max(1);
        let i = (i..self.points.len())
            .find(|i| self.points[*i].1 > self.points[i - 1].1)
            .or_else(|| (1..i.min(self.points.len())).rev().find(|i| self.points[*i].1 > self.points[i - 1].1))?;
        let ((from, before), (to, after)) = (self.points[i - 1], self.points[i]);
        let t = (at - before) / (after - before);
        Some(((from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t), (to.1 - from.1).atan2(to.0 - from.0)))
    }
}

impl PageBuilder {
    /// Draws text with an outline, filled with a pattern, or invisible, in
    /// a self-contained text object, and returns its width. The text stays
    /// text (9.3.6); the graphics state is as before afterwards.
    ///
    /// Glyphs with colours of their own are an error: shape the text after
    /// [`DocumentBuilder::set_color_glyphs`] with `false`.
    ///
    /// ```
    /// use telchar_document::{DeviceColor, DocumentBuilder, PageBuilder, Rect, TextLook, TextOutline, TextPaint};
    ///
    /// # fn main() -> telchar_syntax::Result<()> {
    /// # let program = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
    /// let mut doc = DocumentBuilder::new();
    /// let font = doc.add_font(&program[..])?;
    /// let mut page = PageBuilder::new(Rect::a4());
    /// let text = doc.shape(font, "Hollow")?;
    /// let look = TextLook::outlined(TextOutline::new(1.0, DeviceColor::Rgb(0.6, 0.1, 0.1)));
    /// page.draw_text_with_look(&mut doc, font, 48.0, 72.0, 700.0, &text, &look)?;
    /// let look = TextLook::filled(TextPaint::Color(DeviceColor::WHITE))
    ///     .with_outline(TextOutline::new(2.0, DeviceColor::BLACK));
    /// page.draw_text_with_look(&mut doc, font, 48.0, 72.0, 620.0, &text, &look)?;
    /// # Ok(())
    /// # }
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_with_look(
        &mut self,
        doc: &mut DocumentBuilder,
        font: FontId,
        size: f64,
        x: f64,
        y: f64,
        text: &ShapedText,
        look: &TextLook,
    ) -> Result<f64> {
        let (resources, content) = self.parts();
        doc.show_text_with_look(resources, content, font, size, (x, y), text, look)
    }

    /// Draws text along a path, beginning `start` points after its
    /// beginning, and returns the width of the text. Each glyph stands
    /// upright on the path where its middle is; glyphs whose middle is
    /// beyond the end are left out, as in SVG. The text is on the left of
    /// the path: to the right of a path that goes up, it would be upside
    /// down.
    ///
    /// Text from right to left, vertical text and glyphs with colours of
    /// their own are not supported.
    ///
    /// ```
    /// use telchar_document::{CurvedPath, DocumentBuilder, PageBuilder, Rect};
    ///
    /// # fn main() -> telchar_syntax::Result<()> {
    /// # let program = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
    /// let mut doc = DocumentBuilder::new();
    /// let font = doc.add_font(&program[..])?;
    /// let mut page = PageBuilder::new(Rect::a4());
    /// let arc = CurvedPath::new((100.0, 600.0)).curve_to((150.0, 700.0), (350.0, 700.0), (400.0, 600.0));
    /// let text = doc.shape(font, "Along a curve")?;
    /// page.draw_text_on_path(&mut doc, font, 24.0, &arc, 40.0, &text)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn draw_text_on_path(
        &mut self,
        doc: &mut DocumentBuilder,
        font: FontId,
        size: f64,
        path: &CurvedPath,
        start: f64,
        text: &ShapedText,
    ) -> Result<f64> {
        let (resources, content) = self.parts();
        doc.show_text_on_path(resources, content, font, size, path, start, text)
    }
}

impl FormBuilder {
    /// Draws text with a look, like [`PageBuilder::draw_text_with_look`].
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_with_look(
        &mut self,
        doc: &mut DocumentBuilder,
        font: FontId,
        size: f64,
        x: f64,
        y: f64,
        text: &ShapedText,
        look: &TextLook,
    ) -> Result<f64> {
        let (resources, content) = self.parts();
        doc.show_text_with_look(resources, content, font, size, (x, y), text, look)
    }

    /// Draws text along a path, like [`PageBuilder::draw_text_on_path`].
    pub fn draw_text_on_path(
        &mut self,
        doc: &mut DocumentBuilder,
        font: FontId,
        size: f64,
        path: &CurvedPath,
        start: f64,
        text: &ShapedText,
    ) -> Result<f64> {
        let (resources, content) = self.parts();
        doc.show_text_on_path(resources, content, font, size, path, start, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTER: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

    fn setup() -> (DocumentBuilder, FontId, PageBuilder) {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_font(INTER).unwrap();
        (doc, font, PageBuilder::new(Rect::a4()))
    }

    fn operations(page: &mut PageBuilder) -> String {
        String::from_utf8(page.content().clone().finish().unwrap()).unwrap()
    }

    #[test]
    fn looks_are_rendering_modes() {
        let (mut doc, font, mut page) = setup();
        let text = doc.shape(font, "Ab").unwrap();
        let outline = TextOutline::new(1.5, DeviceColor::Rgb(1.0, 0.0, 0.0));
        let gradient = TextPaint::Pattern(ObjectId::new(90, 0).unwrap());
        for (look, expected) in [
            (TextLook::outlined(outline), "1 0 0 RG 1.5 w 1 j 1 Tr"),
            (TextLook::filled(gradient).with_outline(outline), "/Pattern cs /P1 scn 1 0 0 RG 1.5 w 1 j 2 Tr"),
            (TextLook::invisible(), "3 Tr"),
        ] {
            let mut page2 = PageBuilder::new(Rect::a4());
            page2.draw_text_with_look(&mut doc, font, 20.0, 10.0, 10.0, &text, &look).unwrap();
            let ops = operations(&mut page2).replace('\n', " ");
            assert!(ops.starts_with(&format!("q {expected} BT")), "{ops}");
            assert!(ops.trim_end().ends_with("Q"), "{ops}");
        }
        // The state is as before.
        page.draw_text_with_look(&mut doc, font, 20.0, 0.0, 0.0, &text, &TextLook::outlined(outline)).unwrap();
        page.draw_text(&mut doc, font, 20.0, 0.0, 0.0, "x").unwrap();
        let ops = operations(&mut page);
        assert_eq!(ops.matches("Tr").count(), 1, "{ops}");
    }

    #[test]
    fn wrong_looks() {
        let (mut doc, font, mut page) = setup();
        let text = doc.shape(font, "A").unwrap();
        for width in [0.0, -1.0, f64::NAN, 2000.0] {
            let look = TextLook::outlined(TextOutline::new(width, DeviceColor::BLACK));
            assert!(page.draw_text_with_look(&mut doc, font, 20.0, 0.0, 0.0, &text, &look).is_err());
        }
        let look = TextLook::filled(TextPaint::Color(DeviceColor::Gray(2.0)));
        assert!(page.draw_text_with_look(&mut doc, font, 20.0, 0.0, 0.0, &text, &look).is_err());
        let image = ObjectId::new(5, 0).unwrap();
        assert!(doc.add_picture_pattern(image, Rect::new(0.0, 0.0, 0.0, 10.0)).is_err());
        assert!(doc.add_picture_pattern(image, Rect::new(0.0, 0.0, 10.0, f64::INFINITY)).is_err());
        assert!(doc.add_picture_pattern(image, Rect::new(5.0, 5.0, 25.0, 15.0)).is_ok());
    }

    #[test]
    fn glyphs_follow_the_path() {
        let (mut doc, font, mut page) = setup();
        let text = doc.shape(font, "AVA").unwrap();
        // Straight up: each glyph is turned by 90 degrees.
        let up = CurvedPath::new((100.0, 100.0)).line_to((100.0, 400.0));
        let width = page.draw_text_on_path(&mut doc, font, 10.0, &up, 5.0, &text).unwrap();
        assert!((width - text.width(10.0)).abs() < 1e-9);
        let ops = operations(&mut page);
        let matrices: Vec<&str> = ops.lines().filter(|line| line.ends_with(" Tm")).collect();
        assert_eq!(matrices.len(), 3, "{ops}");
        assert!(matrices[0].starts_with("0 1 -1 0 100 105 Tm"), "{ops}");
        // Kerning moves the next glyph.
        let second = 105.0 + (text.advances[0] + text.kerning[0]) / 100.0;
        let found: f64 = matrices[1].split(' ').nth(5).unwrap().parse().unwrap();
        assert!((found - second).abs() < 1e-4, "{ops}");
    }

    #[test]
    fn glyphs_beyond_the_end_are_left_out() {
        let (mut doc, font, mut page) = setup();
        let text = doc.shape(font, "MMMM").unwrap();
        let short = CurvedPath::new((0.0, 0.0)).line_to((20.0, 0.0));
        page.draw_text_on_path(&mut doc, font, 10.0, &short, 0.0, &text).unwrap();
        let ops = operations(&mut page);
        // An M of Inter is about 9 points wide at this size: two fit.
        assert_eq!(ops.lines().filter(|line| line.ends_with(" Tm")).count(), 2, "{ops}");
        // Before the beginning, too.
        let mut page = PageBuilder::new(Rect::a4());
        page.draw_text_on_path(&mut doc, font, 10.0, &short, -100.0, &text).unwrap();
        assert_eq!(operations(&mut page).matches(" Tm").count(), 0);
    }

    #[test]
    fn curves_and_errors_of_paths() {
        let (mut doc, font, mut page) = setup();
        let text = doc.shape(font, "round").unwrap();
        let arc = CurvedPath::new((0.0, 0.0)).curve_to((0.0, 100.0), (100.0, 100.0), (100.0, 0.0));
        page.draw_text_on_path(&mut doc, font, 12.0, &arc, 10.0, &text).unwrap();
        let ops = operations(&mut page);
        assert_eq!(ops.matches(" Tm").count(), 5, "{ops}");
        let empty = CurvedPath::new((0.0, 0.0));
        assert!(page.draw_text_on_path(&mut doc, font, 12.0, &empty, 0.0, &text).is_err());
        assert!(page.draw_text_on_path(&mut doc, font, 12.0, &arc, f64::NAN, &text).is_err());
        assert!(page.draw_text_on_path(&mut doc, font, 0.0, &arc, 0.0, &text).is_err());
        let mut reversed = text.clone();
        reversed.reversed_words = std::iter::once(0..5).collect();
        let found = page.draw_text_on_path(&mut doc, font, 12.0, &arc, 0.0, &reversed);
        assert!(matches!(found.map_err(|e| e.kind), Err(ErrorKind::Unsupported(_))));
        let mut vertical = text;
        vertical.vertical = true;
        assert!(page.draw_text_on_path(&mut doc, font, 12.0, &arc, 0.0, &vertical).is_err());
    }

    #[test]
    fn replacements_keep_their_text() {
        let (mut doc, font, mut page) = setup();
        let mut text = doc.shape(font, "abc").unwrap();
        text.replacements = vec![(1..3, "bc".into())];
        let line = CurvedPath::new((0.0, 0.0)).line_to((300.0, 0.0));
        page.draw_text_on_path(&mut doc, font, 12.0, &line, 0.0, &text).unwrap();
        let ops = operations(&mut page);
        assert_eq!(ops.matches("BDC").count(), 1, "{ops}");
        assert_eq!(ops.matches("EMC").count(), 1, "{ops}");
        assert!(ops.find("EMC") < ops.find("ET"), "{ops}");
    }
}
