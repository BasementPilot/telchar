//! Glyphs with colours of their own, such as emoji. Type 0 fonts have only
//! outlines, so each such glyph is drawn as a glyph of a Type 3 font
//! (ISO 32000-2 9.6.4), with its text in the `ToUnicode` CMap (ADR 0053).

use crate::builder::{DocumentBuilder, ResourceKind, Resources};
use crate::color::ColorSpace;
use crate::content::{ContentBuilder, FillRule};
use crate::function::Function;
use crate::geometry::{Matrix, Rect, number, numbers};
use crate::graphics::{BlendMode, ExtGState, FormBuilder};
use crate::image::ImageSource;
use crate::svg::SvgImage;
use crate::text::unicode_cmap;
use crate::transparency::{SoftMask, TransparencyGroup};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;
use telchar_file::Version;
use telchar_fonts::color::{ColorGlyph, Composite, GlyphColor, GlyphPicture, Paint, PictureEdge};
use telchar_fonts::{Font, Segment};
use telchar_syntax::{Dictionary, Error, Name, Object, ObjectId, Result};

pub(crate) mod gradient;

use crate::shading::Shading;
use gradient::Opacity;

/// The names of the fonts for coloured glyphs in the resources, and of the one
/// that the text has otherwise.
#[derive(Debug, Clone)]
pub(crate) struct ColorNames {
    pub(crate) base: Name,
    pub(crate) fonts: BTreeMap<usize, Name>,
}

/// The codes of a font: without that of the space, to which word spacing
/// applies (9.3.3).
const CODES: std::ops::RangeInclusive<u8> = 33..=255;

/// A glyph with the text that it stands for.
type Shown = (u16, String);

/// Which glyph with colours a text shows instead of one of its codes. Only
/// [`DocumentBuilder::shape`] and similar functions make it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorCode {
    /// The number of the font.
    pub(crate) font: usize,
    pub(crate) code: u8,
    /// Whether the glyph can also be shown without colours.
    pub(crate) has_outline: bool,
    /// For vertical text: how far the glyph is to the left of and below the
    /// current position, in thousandths of the size.
    pub(crate) origin: [f64; 2],
    /// How far it is back to the middle from its right end.
    pub(crate) back: f64,
}

/// The Type 3 fonts for the coloured glyphs of a font.
#[derive(Debug, Clone, Default)]
pub(crate) struct ColorFonts {
    /// The font dictionaries, once a text was shown with them, and the glyphs.
    fonts: Vec<(Option<ObjectId>, Vec<Shown>)>,
    codes: BTreeMap<Shown, ColorCode>,
    /// Which glyphs have colours, and whether they have an outline, too.
    known: BTreeMap<u16, Option<bool>>,
    /// The documents of the table `SVG ` by their numbers.
    images: BTreeMap<usize, Arc<SvgImage>>,
}

impl ColorCode {
    /// The code in a font of an existing file.
    pub(crate) fn existing(font: usize, code: u8) -> Self {
        Self { font, code, has_outline: true, origin: [0.0; 2], back: 0.0 }
    }
}

impl ColorFonts {
    /// The code of a glyph, if it has colours.
    pub(crate) fn code(&mut self, font: &Font, glyph: u16, text: &str) -> Result<Option<ColorCode>> {
        let has_outline = match self.known.get(&glyph) {
            Some(known) => *known,
            None => {
                let found = font.color_glyph(glyph)?;
                if let Some(found) = &found {
                    self.check(font, glyph, found)?;
                }
                let known = found.map(|_| Ok::<_, Error>(font.glyph_bbox(glyph)?.is_some())).transpose()?;
                self.known.insert(glyph, known);
                known
            }
        };
        let Some(has_outline) = has_outline else { return Ok(None) };
        let what = (glyph, text.to_owned());
        if let Some(code) = self.codes.get(&what) {
            return Ok(Some(*code));
        }
        if self.fonts.last().is_none_or(|(_, glyphs)| glyphs.len() == CODES.count()) {
            self.fonts.push((None, Vec::new()));
        }
        let number = self.fonts.len() - 1;
        let glyphs = &mut self.fonts[number].1;
        let Some(code) = CODES.clone().nth(glyphs.len()) else { return Ok(None) };
        glyphs.push(what.clone());
        let code = ColorCode { font: number, code, has_outline, origin: [0.0; 2], back: 0.0 };
        self.codes.insert(what, code);
        Ok(Some(code))
    }

    /// Whether a glyph can be drawn, so that an error comes with the text and
    /// not with the finished file.
    fn check(&mut self, font: &Font, glyph: u16, found: &ColorGlyph) -> Result<()> {
        match found {
            ColorGlyph::Painted { paint, .. } => check_paint(paint),
            ColorGlyph::Picture(picture) => ImageSource::from_bytes(&picture.data).map(|_| ()),
            ColorGlyph::Svg(svg) => {
                let image = match self.images.get(&svg.number) {
                    Some(image) => Arc::clone(image),
                    None => {
                        let image = Arc::new(SvgImage::parse(&svg.document)?);
                        self.images.insert(svg.number, Arc::clone(&image));
                        image
                    }
                };
                let units = f64::from(font.metrics().units_per_em);
                image
                    .write_glyph(&mut DocumentBuilder::new(), glyph, units, &svg.palette, &mut Resources::default())
                    .map(|_| ())
            }
            _ => Err(unsupported("an unknown format")),
        }
    }

    /// The dictionary of a font, which is written at the end.
    pub(crate) fn id(&mut self, font: usize, reserve: impl FnOnce() -> ObjectId) -> Option<ObjectId> {
        self.fonts.get_mut(font).map(|(id, _)| *id.get_or_insert_with(reserve))
    }

    /// How many fonts there are.
    pub(crate) fn count(&self) -> usize {
        self.fonts.len()
    }

    /// Writes the fonts that are used.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder, font: &Font) -> Result<()> {
        let mut painter =
            Painter { font, doc, images: &self.images, shadings: BTreeMap::new(), states: BTreeMap::new() };
        for (id, glyphs) in &self.fonts {
            if let Some(id) = id {
                painter.write_font(*id, glyphs)?;
            }
        }
        Ok(())
    }
}

fn unsupported(what: &str) -> Error {
    Error::unsupported(
        "9.6.4",
        format!("coloured glyphs with {what}; DocumentBuilder::set_color_glyphs turns them off"),
    )
}

fn check_paint(paint: &Paint) -> Result<()> {
    match paint {
        Paint::Layers(layers) => layers.iter().try_for_each(check_paint),
        Paint::Solid(_) => Ok(()),
        Paint::Linear { line, .. } | Paint::Radial { line, .. } | Paint::Sweep { line, .. } => {
            if line.stops.iter().any(|stop| stop.1.rgb.is_none()) {
                return Err(unsupported("gradients of the colour of the text"));
            }
            Ok(())
        }
        Paint::Glyph { paint, .. } | Paint::Transformed { paint, .. } => check_paint(paint),
        Paint::Composite { source, mode, backdrop } => {
            if *mode == Composite::Plus {
                return Err(unsupported("sums of colours, for which PDF has no blend mode"));
            }
            check_paint(source)?;
            check_paint(backdrop)
        }
    }
}

/// The blend mode (11.3.5) for a way to combine paintings.
fn blend_mode(mode: Composite) -> Option<BlendMode> {
    Some(match mode {
        Composite::Screen => BlendMode::Screen,
        Composite::Overlay => BlendMode::Overlay,
        Composite::Darken => BlendMode::Darken,
        Composite::Lighten => BlendMode::Lighten,
        Composite::ColorDodge => BlendMode::ColorDodge,
        Composite::ColorBurn => BlendMode::ColorBurn,
        Composite::HardLight => BlendMode::HardLight,
        Composite::SoftLight => BlendMode::SoftLight,
        Composite::Difference => BlendMode::Difference,
        Composite::Exclusion => BlendMode::Exclusion,
        Composite::Multiply => BlendMode::Multiply,
        Composite::Hue => BlendMode::Hue,
        Composite::Saturation => BlendMode::Saturation,
        Composite::Color => BlendMode::Color,
        Composite::Luminosity => BlendMode::Luminosity,
        _ => return None,
    })
}

/// Where something is painted: the content and its resources.
struct Target<'a> {
    content: &'a mut ContentBuilder,
    resources: &'a mut Resources,
}

/// Writes glyph descriptions.
struct Painter<'a> {
    font: &'a Font,
    doc: &'a mut DocumentBuilder,
    images: &'a BTreeMap<usize, Arc<SvgImage>>,
    /// What was written before, by its description.
    shadings: BTreeMap<String, ObjectId>,
    states: BTreeMap<String, ObjectId>,
}

impl Painter<'_> {
    fn write_font(&mut self, id: ObjectId, glyphs: &[Shown]) -> Result<()> {
        let mut resources = Resources::default();
        let first = i64::from(*CODES.start());
        let (mut procedures, mut differences) = (Dictionary::new(), vec![Object::from(first)]);
        let mut widths = Vec::new();
        let mut bounds = Area::Nothing;
        for (glyph, text) in glyphs {
            let width = f64::from(self.font.advance(*glyph));
            let mut content = ContentBuilder::new();
            content.op(&[width, 0.0], "d0");
            let area = self.glyph(*glyph, &mut Target { content: &mut content, resources: &mut resources })?;
            bounds = bounds.and(area);
            let stream = self.doc.add_stream(Dictionary::new(), &content.finish()?);
            let name = glyph_name(text, |name| procedures.contains_key(name));
            let name = Name::new(name.into_bytes())?;
            differences.push(Object::Name(name.clone()));
            procedures.insert(name, stream);
            widths.push(number(width));
        }
        let codes = CODES.map(u16::from).zip(glyphs.iter().map(|(_, text)| text.as_str()));
        let unicode = self.doc.add_stream(Dictionary::new(), unicode_cmap(codes, 1).as_bytes());
        let encoding =
            Dictionary::new().with("Type", Object::name("Encoding")).with("Differences", Object::Array(differences));
        let bounds = if let Area::Rect(area) = bounds { area } else { Rect::from_size(0.0, 0.0) }.to_object();
        let scale = 1.0 / f64::from(self.font.metrics().units_per_em);
        let mut dict = Dictionary::new()
            .with("Type", Object::name("Font"))
            .with("Subtype", Object::name("Type3"))
            .with("FontBBox", bounds.clone())
            .with("FontMatrix", numbers(&[scale, 0.0, 0.0, scale, 0.0, 0.0]))
            .with("CharProcs", procedures)
            .with("Encoding", encoding)
            .with("FirstChar", first)
            .with("LastChar", first + widths.len() as i64 - 1)
            .with("Widths", Object::Array(widths))
            .with("Resources", resources.to_dictionary())
            .with("ToUnicode", unicode);
        // Required in tagged documents, possible since PDF 1.5 (9.8.1).
        if self.doc.version() >= (Version { major: 1, minor: 5 }) {
            let name = format!("{}-Color", crate::text::base_font_name(self.font));
            let descriptor = Dictionary::new()
                .with("Type", Object::name("FontDescriptor"))
                .with("FontName", Object::Name(Name::new(name.into_bytes())?))
                .with("Flags", 4)
                .with("FontBBox", bounds)
                .with("ItalicAngle", 0);
            dict.set("FontDescriptor", self.doc.add_object(descriptor));
        }
        self.doc.set_object(id, dict)
    }

    /// Draws a glyph in font units, and returns where it is.
    fn glyph(&mut self, glyph: u16, to: &mut Target<'_>) -> Result<Area> {
        match self.font.color_glyph(glyph)? {
            Some(ColorGlyph::Painted { paint, bounds }) => {
                let rect = |[left, bottom, right, top]: [f64; 4]| Rect::new(left, bottom, right, top);
                let area = match (bounds, self.area(&paint)?) {
                    (Some(bounds), _) => rect(bounds),
                    (None, Area::Rect(area)) => area,
                    (None, Area::Nothing) => return Ok(Area::Nothing),
                    (None, Area::Everything) => rect(self.font.metrics().bbox.map(f64::from)),
                };
                to.content.save();
                if bounds.is_some() {
                    to.content.rectangle(area).clip(FillRule::NonZero).end_path();
                }
                self.paint(&paint, area, to)?;
                to.content.restore();
                Ok(Area::Rect(area))
            }
            Some(ColorGlyph::Picture(picture)) => self.picture(&picture, to),
            Some(ColorGlyph::Svg(svg)) => {
                let Some(image) = self.images.get(&svg.number) else { return Ok(Area::Nothing) };
                let units = f64::from(self.font.metrics().units_per_em);
                let Some((content, area)) = image.write_glyph(self.doc, glyph, units, &svg.palette, to.resources)?
                else {
                    return Ok(Area::Nothing);
                };
                to.content.save().rectangle(area).clip(FillRule::NonZero).end_path().raw(&content);
                to.content.restore();
                Ok(Area::Rect(area))
            }
            _ => Ok(Area::Nothing),
        }
    }

    fn picture(&mut self, picture: &GlyphPicture, to: &mut Target<'_>) -> Result<Area> {
        let image = ImageSource::from_bytes(&picture.data)?;
        let (width, height) = image.size();
        let (width, height) = (f64::from(width) * picture.pixel[0], f64::from(height) * picture.pixel[1]);
        let bottom = match picture.edge {
            PictureEdge::Top(top) => top - height,
            PictureEdge::Bottom(bottom) => bottom,
        };
        let image = to.resources.add(ResourceKind::XObject, self.doc.add_image(&image)?);
        to.content.draw_image(&image, picture.left, bottom, width, height);
        Ok(Area::Rect(Rect::new(picture.left, bottom, picture.left + width, bottom + height)))
    }

    /// Where a painting is.
    fn area(&self, paint: &Paint) -> Result<Area> {
        Ok(match paint {
            Paint::Layers(layers) => {
                let mut all = Area::Nothing;
                for layer in layers {
                    all = all.and(self.area(layer)?);
                }
                all
            }
            Paint::Solid(_) | Paint::Linear { .. } | Paint::Radial { .. } | Paint::Sweep { .. } => Area::Everything,
            Paint::Glyph { glyph, .. } => match self.font.outline(*glyph)?.bbox() {
                Some([left, bottom, right, top]) => Area::Rect(Rect::new(left, bottom, right, top)),
                None => Area::Nothing,
            },
            Paint::Transformed { matrix, paint } => match self.area(paint)? {
                Area::Rect(area) => Area::Rect(transformed(area, matrix_of(*matrix))),
                other => other,
            },
            Paint::Composite { source, backdrop, .. } => self.area(source)?.and(self.area(backdrop)?),
        })
    }

    /// Paints within `area`, which is in the coordinates of the painting.
    fn paint(&mut self, paint: &Paint, area: Rect, to: &mut Target<'_>) -> Result<()> {
        match paint {
            Paint::Layers(layers) => layers.iter().try_for_each(|layer| self.paint(layer, area, to)),
            Paint::Solid(color) => {
                to.content.save();
                self.choose_color(*color, to)?;
                to.content.rectangle(area).fill(FillRule::NonZero).restore();
                Ok(())
            }
            Paint::Glyph { glyph, paint } => self.fill_glyph(*glyph, paint, area, to),
            Paint::Transformed { matrix, paint } => {
                let matrix = matrix_of(*matrix);
                // What has no width is not visible.
                let Some(inverse) = matrix.inverse() else { return Ok(()) };
                to.content.save().transform(matrix);
                self.paint(paint, transformed(area, inverse), to)?;
                to.content.restore();
                Ok(())
            }
            Paint::Composite { source, mode, backdrop } => self.composite(source, *mode, backdrop, area, to),
            Paint::Linear { line, .. } | Paint::Radial { line, .. } | Paint::Sweep { line, .. } => {
                let stops = gradient::stops(line, paint, area)?;
                if let Some(color) = gradient::single(&stops) {
                    return self.paint(&Paint::Solid(color), area, to);
                }
                let Some((colors, opacity)) = gradient::shadings(paint, stops, area)? else { return Ok(()) };
                to.content.save();
                match opacity {
                    Opacity::Same(alpha) => self.choose_alpha(alpha, to)?,
                    Opacity::Gradient(mask) => {
                        let mut form = FormBuilder::new(area);
                        form.set_group(TransparencyGroup::isolated(ColorSpace::DeviceGray));
                        let mask = self.shading(&mask)?;
                        let name = form.resources().add(ResourceKind::Shading, mask);
                        form.content().shade(&name);
                        let group = self.doc.add_form(form)?;
                        self.choose_mask(SoftMask::Luminosity { group, backdrop: None, transfer: None }, to)?;
                    }
                }
                let colors = self.shading(&colors)?;
                to.content.shade(&to.resources.add(ResourceKind::Shading, colors)).restore();
                Ok(())
            }
        }
    }

    fn fill_glyph(&mut self, glyph: u16, paint: &Paint, area: Rect, to: &mut Target<'_>) -> Result<()> {
        let outline = self.font.outline(glyph)?;
        let Some([left, bottom, right, top]) = outline.bbox() else { return Ok(()) };
        let (x, y) = (|v: f64| v.clamp(area.llx, area.urx), |v: f64| v.clamp(area.lly, area.ury));
        let inside = Rect::new(x(left), y(bottom), x(right), y(top));
        // A colour is the same wherever it is moved to.
        let mut filling = paint;
        while let Paint::Transformed { paint, .. } = filling {
            filling = paint;
        }
        to.content.save();
        if let Paint::Solid(color) = filling {
            self.choose_color(*color, to)?;
            draw_path(to.content, &outline.segments);
            to.content.fill(FillRule::NonZero);
        } else {
            draw_path(to.content, &outline.segments);
            to.content.clip(FillRule::NonZero).end_path();
            self.paint(paint, inside, to)?;
        }
        to.content.restore();
        Ok(())
    }

    fn composite(
        &mut self,
        source: &Paint,
        mode: Composite,
        backdrop: &Paint,
        area: Rect,
        to: &mut Target<'_>,
    ) -> Result<()> {
        use Composite as C;
        match mode {
            C::Clear => Ok(()),
            C::Source => self.paint(source, area, to),
            C::Destination => self.paint(backdrop, area, to),
            C::SourceOver => {
                self.paint(backdrop, area, to)?;
                self.paint(source, area, to)
            }
            C::DestinationOver => {
                self.paint(source, area, to)?;
                self.paint(backdrop, area, to)
            }
            C::SourceIn => self.masked(source, backdrop, false, area, to),
            C::DestinationIn => self.masked(backdrop, source, false, area, to),
            C::SourceOut => self.masked(source, backdrop, true, area, to),
            C::DestinationOut => self.masked(backdrop, source, true, area, to),
            // These consist of two of the others, which do not overlap where
            // the paintings are opaque.
            C::SourceAtop | C::DestinationAtop | C::Xor => {
                // Each painting is written once: they can contain others.
                let (source, backdrop) = (self.group(source, area)?, self.group(backdrop, area)?);
                match mode {
                    C::SourceAtop => {
                        self.masked_group(backdrop, source, true, to)?;
                        self.masked_group(source, backdrop, false, to)
                    }
                    C::DestinationAtop => {
                        self.masked_group(source, backdrop, true, to)?;
                        self.masked_group(backdrop, source, false, to)
                    }
                    _ => {
                        self.masked_group(source, backdrop, true, to)?;
                        self.masked_group(backdrop, source, true, to)
                    }
                }
            }
            _ => {
                let blend = blend_mode(mode).ok_or_else(|| unsupported("sums of colours"))?;
                // The colours of the page have no part in this.
                let mut form = FormBuilder::new(area);
                form.set_group(TransparencyGroup::isolated(ColorSpace::DeviceRgb));
                let above = self.group(source, area)?;
                let mut inner = Target { content: &mut form.content, resources: &mut form.resources };
                self.paint(backdrop, area, &mut inner)?;
                self.choose_state(ExtGState { blend_mode: Some(blend), ..ExtGState::default() }, &mut inner)?;
                inner.content.draw_xobject(&inner.resources.add(ResourceKind::XObject, above));
                let form = self.doc.add_form(form)?;
                to.content.draw_xobject(&to.resources.add(ResourceKind::XObject, form));
                Ok(())
            }
        }
    }

    /// A painting as a transparency group.
    fn group(&mut self, paint: &Paint, area: Rect) -> Result<ObjectId> {
        let mut form = FormBuilder::new(area);
        form.set_group(TransparencyGroup::isolated(ColorSpace::DeviceRgb));
        self.paint(paint, area, &mut Target { content: &mut form.content, resources: &mut form.resources })?;
        self.doc.add_form(form)
    }

    /// A painting where another one is, or where it is not.
    fn masked(&mut self, paint: &Paint, mask: &Paint, outside: bool, area: Rect, to: &mut Target<'_>) -> Result<()> {
        let (mask, shown) = (self.group(mask, area)?, self.group(paint, area)?);
        self.masked_group(shown, mask, outside, to)
    }

    fn masked_group(&mut self, shown: ObjectId, mask: ObjectId, outside: bool, to: &mut Target<'_>) -> Result<()> {
        let transfer = outside.then(|| Function::linear(&[1.0], &[0.0]));
        to.content.save();
        self.choose_mask(SoftMask::Alpha { group: mask, transfer }, to)?;
        to.content.draw_xobject(&to.resources.add(ResourceKind::XObject, shown)).restore();
        Ok(())
    }

    fn choose_color(&mut self, color: GlyphColor, to: &mut Target<'_>) -> Result<()> {
        // Without a colour, the glyph has that of the text.
        if let Some([r, g, b]) = color.rgb.map(|rgb| rgb.map(|v| f64::from(v) / 255.0)) {
            to.content.fill_rgb(r, g, b);
        }
        self.choose_alpha(color.alpha, to)
    }

    fn choose_alpha(&mut self, alpha: f64, to: &mut Target<'_>) -> Result<()> {
        let alpha = (alpha * 1000.0).round() / 1000.0;
        if alpha < 1.0 {
            self.choose_state(ExtGState { fill_alpha: Some(alpha), ..ExtGState::default() }, to)?;
        }
        Ok(())
    }

    fn choose_mask(&mut self, mask: SoftMask, to: &mut Target<'_>) -> Result<()> {
        self.choose_state(ExtGState { soft_mask: Some(mask), ..ExtGState::default() }, to)
    }

    fn choose_state(&mut self, state: ExtGState, to: &mut Target<'_>) -> Result<()> {
        let key = format!("{state:?}");
        let id = match self.states.get(&key) {
            Some(id) => *id,
            None => {
                let id = self.doc.add_ext_gstate(&state)?;
                self.states.insert(key, id);
                id
            }
        };
        to.content.graphics_state(&to.resources.add(ResourceKind::ExtGState, id));
        Ok(())
    }

    fn shading(&mut self, shading: &Shading) -> Result<ObjectId> {
        let key = format!("{shading:?}");
        if let Some(id) = self.shadings.get(&key) {
            return Ok(*id);
        }
        let id = self.doc.add_shading(shading)?;
        self.shadings.insert(key, id);
        Ok(id)
    }
}

/// Where a painting is.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Area {
    Nothing,
    Rect(Rect),
    Everything,
}

impl Area {
    pub(crate) fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nothing, area) | (area, Self::Nothing) => area,
            (Self::Rect(a), Self::Rect(b)) => {
                Self::Rect(Rect::new(a.llx.min(b.llx), a.lly.min(b.lly), a.urx.max(b.urx), a.ury.max(b.ury)))
            }
            _ => Self::Everything,
        }
    }
}

fn matrix_of([a, b, c, d, e, f]: [f64; 6]) -> Matrix {
    Matrix { a, b, c, d, e, f }
}

/// The rectangle around a transformed one.
pub(crate) fn transformed(area: Rect, matrix: Matrix) -> Rect {
    let corners = corners(area).map(|(x, y)| matrix.apply(x, y));
    let (x, y) = (corners.map(|p| p.0), corners.map(|p| p.1));
    let min = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
    let max = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
    Rect::new(min(x), min(y), max(x), max(y))
}

pub(crate) fn corners(area: Rect) -> [(f64, f64); 4] {
    [(area.llx, area.lly), (area.urx, area.lly), (area.llx, area.ury), (area.urx, area.ury)]
}

fn draw_path(content: &mut ContentBuilder, segments: &[Segment]) {
    let mut is_open = false;
    for segment in segments {
        match *segment {
            Segment::Move([x, y]) => {
                if is_open {
                    content.close_path();
                }
                content.move_to(x, y);
                is_open = true;
            }
            Segment::Line([x, y]) => {
                content.line_to(x, y);
            }
            Segment::Curve([a, b, c, d, e, f]) => {
                content.curve_to(a, b, c, d, e, f);
            }
        }
    }
    if is_open {
        content.close_path();
    }
}

/// The name of a glyph from which programs can tell its text, too.
fn glyph_name(text: &str, is_used: impl Fn(&str) -> bool) -> String {
    let mut name = String::new();
    // Names have at most 127 bytes in old files.
    for c in text.chars().take(12) {
        let _ = write!(name, "{}u{:04X}", if name.is_empty() { "" } else { "_" }, u32::from(c));
    }
    let mut own = name.clone();
    let mut number = 1;
    while own.is_empty() || is_used(&own) {
        own = format!("{name}.alt{number}");
        number += 1;
    }
    own
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_tell_the_text() {
        assert_eq!(glyph_name("\u{1F469}\u{200D}\u{1F680}", |_| false), "u1F469_u200D_u1F680");
        assert_eq!(glyph_name("\u{2764}", |name| name == "u2764"), "u2764.alt1");
        assert_eq!(glyph_name("", |_| false), ".alt1");
    }

    #[test]
    fn paintings_within_paintings_are_written_once() {
        let data = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/TelcharTestColor.ttf");
        let font = Font::parse(std::fs::read(data).unwrap()).unwrap();
        let color = || Box::new(Paint::Solid(GlyphColor { rgb: Some([255, 0, 0]), alpha: 0.5 }));
        let modes = [Composite::Xor, Composite::SourceAtop, Composite::DestinationAtop];
        let mut paint = color();
        for i in 0..12 {
            paint = Box::new(Paint::Composite { source: paint, mode: modes[i % 3], backdrop: color() });
        }
        let mut doc = DocumentBuilder::new();
        let images = BTreeMap::new();
        let mut painter =
            Painter { font: &font, doc: &mut doc, images: &images, shadings: BTreeMap::new(), states: BTreeMap::new() };
        let (mut content, mut resources) = (ContentBuilder::new(), Resources::default());
        let mut to = Target { content: &mut content, resources: &mut resources };
        painter.paint(&paint, Rect::from_size(100.0, 100.0), &mut to).unwrap();
        // Two groups and two states for each, not twice as many at each level.
        assert!(doc.reserve().number < 100);
    }
}
