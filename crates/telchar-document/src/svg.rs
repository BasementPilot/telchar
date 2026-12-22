//! SVG images: logos, diagrams and symbols, drawn as paths, gradients and text
//! of PDF, so that they stay sharp at every size (ADR 0055).

mod canvas;
mod draw;
mod filter;
mod noise;
mod raster;
mod server;
mod style;
mod text;
mod tree;
mod values;

use crate::builder::{DocumentBuilder, ResourceKind, Resources};
use crate::color::ColorSpace;
use crate::content::ContentBuilder;
use crate::geometry::{Matrix, Rect};
use crate::graphics::FormBuilder;
use crate::text::FontId;
use crate::transparency::TransparencyGroup;
use canvas::Canvas;
use draw::{Painter, view_box};
use std::collections::BTreeMap;
use style::Style;
use telchar_fonts::color::GlyphColor;
use telchar_syntax::{Error, ErrorKind, ObjectId, Result};
use tree::Tree;

/// The largest file that a compressed one can contain.
const MAX_SIZE: usize = 1 << 28;

fn err(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, format!("SVG image: {}", message.into()))
}

fn unsupported(what: &str) -> Error {
    Error::unsupported("SVG", format!("SVG images with {what}"))
}

/// A font for the text of an image.
#[derive(Debug, Clone)]
struct SvgFont {
    family: String,
    weight: u16,
    italic: bool,
    id: FontId,
}

/// An SVG image (Scalable Vector Graphics).
///
/// [`DocumentBuilder::add_svg`] makes a form XObject of it, which is drawn like
/// a picture. Shapes stay shapes, and text stays text that can be searched
/// for.
///
/// It draws what still images consist of: paths and basic shapes, gradients
/// and patterns, groups, symbols, clipping paths, masks, opacity and blend
/// modes, markers, filters such as blurs and shadows, pictures that are in the
/// file itself, text, also along a path, and style sheets. Like in browsers, scripts in images do not run.
/// What it does not know is an error of the kind
/// [`ErrorKind::Unsupported`] and not left out: some filters, animations,
/// `foreignObject`, vertical text, and whatever is in other files.
///
/// ```
/// use telchar_document::{DocumentBuilder, PageBuilder, Rect, SvgImage};
///
/// # fn main() -> telchar_syntax::Result<()> {
/// let logo = SvgImage::parse(
///     br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 20">
///         <circle cx="10" cy="10" r="9" fill="teal"/>
///         <path d="M20 10h18" stroke="teal" stroke-width="3"/>
///     </svg>"#,
/// )?;
/// let mut doc = DocumentBuilder::new();
/// let id = doc.add_svg(&logo)?;
/// let mut page = PageBuilder::new(Rect::a4());
/// // 200 points wide, and as high as the image wants.
/// let (width, height) = logo.size();
/// page.draw_image(id, 72.0, 700.0, 200.0, 200.0 * height / width);
/// doc.add_page(page)?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct SvgImage {
    tree: Tree,
    /// In pixels.
    size: (f64, f64),
    fonts: Vec<SvgFont>,
    default_font: Option<FontId>,
}

impl SvgImage {
    /// Reads an SVG file in UTF-8, also if it is compressed (`.svgz`).
    pub fn parse(data: &[u8]) -> Result<Self> {
        let unpacked;
        let data = if data.starts_with(&[0x1F, 0x8B]) {
            unpacked = gunzip(data)?;
            &unpacked
        } else {
            data
        };
        if data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF]) {
            return Err(unsupported("text in UTF-16; convert the file to UTF-8"));
        }
        let text = std::str::from_utf8(data).map_err(|_| err("the file is not UTF-8"))?;
        let tree = Tree::parse(text)?;
        let size = size(&tree)?;
        Ok(Self { tree, size, fonts: Vec::new(), default_font: None })
    }

    /// The width and the height that the image wants, in points. A pixel of
    /// SVG is 3/4 of a point.
    #[must_use]
    pub fn size(&self) -> (f64, f64) {
        (self.size.0 * 0.75, self.size.1 * 0.75)
    }

    pub(super) fn pixels(&self) -> (f64, f64) {
        self.size
    }

    /// The families of fonts that the image names, also generic ones such as
    /// `sans-serif`, each once.
    #[must_use]
    pub fn font_families(&self) -> Vec<String> {
        text::families(&self.tree)
    }

    /// Whether the image has text, for which it needs fonts.
    #[must_use]
    pub fn has_text(&self) -> bool {
        self.tree.nodes.iter().any(|node| node.tag == "text")
    }

    /// Gives a font for a family, with its weight (400 is normal, 700 bold)
    /// and whether it is italic. Text gets the one that is most like what it
    /// wants. The font belongs to the document that the image is added to.
    pub fn font(&mut self, family: &str, weight: u16, italic: bool, font: FontId) -> &mut Self {
        self.fonts.push(SvgFont { family: family.to_owned(), weight, italic, id: font });
        self
    }

    /// Gives the font for text whose families have none, and for characters
    /// that their fonts do not have. Without one, such text is an error.
    pub fn default_font(&mut self, font: FontId) -> &mut Self {
        self.default_font = Some(font);
        self
    }

    /// Draws the glyph of a font whose image this is in font units, and
    /// returns the content and where something can be visible. `None` if the
    /// image does not have it. No form surrounds the content if it can be
    /// avoided: some programs do not draw forms with the colour of the text.
    pub(crate) fn write_glyph(
        &self,
        doc: &mut DocumentBuilder,
        glyph: u16,
        units: f64,
        palette: &[GlyphColor],
        resources: &mut Resources,
    ) -> Result<Option<(Vec<u8>, Rect)>> {
        let Some(node) = self.tree.find(&format!("glyph{glyph}")) else { return Ok(None) };
        let value = |color: &GlyphColor| {
            let [r, g, b] = color.rgb.unwrap_or_default();
            format!("rgba({r},{g},{b},{})", color.alpha)
        };
        let palette = palette.iter().enumerate().map(|(i, color)| (format!("--color{i}"), value(color))).collect();
        let text = GlyphColor { rgb: None, alpha: 1.0 };
        let mut painter = Painter::new(doc, self, Style::initial(palette, text), 0);
        let Some((mut canvas, area)) = painter.draw_glyph(node, units, resources)? else { return Ok(None) };
        if !painter.has_blend {
            let content = canvas.take_content().finish()?;
            *resources = canvas.resources;
            return Ok(Some((content, area)));
        }
        let mut form = FormBuilder::new(area);
        form.set_group(TransparencyGroup::isolated(ColorSpace::DeviceRgb));
        (form.content, form.resources) = (canvas.take_content(), canvas.resources);
        let mut content = ContentBuilder::new();
        content.draw_xobject(&resources.add(ResourceKind::XObject, doc.add_form(form)?));
        Ok(Some((content.finish()?, area)))
    }

    fn write(&self, doc: &mut DocumentBuilder, nested: usize, is_group: bool) -> Result<ObjectId> {
        let (width, height) = self.size;
        let area = Rect::from_size(width, height);
        let black = GlyphColor { rgb: Some([0; 3]), alpha: 1.0 };
        let mut painter = Painter::new(doc, self, Style::initial(BTreeMap::new(), black), nested);
        // The coordinates of SVG go down.
        let flip = Matrix { a: 1.0, b: 0.0, c: 0.0, d: -1.0, e: 0.0, f: height };
        let mut canvas = Canvas::new(area, flip);
        canvas.transform(flip);
        painter.draw_root(self.size, &mut canvas)?;
        let has_blend = painter.has_blend;
        let mut form = FormBuilder::new(area);
        form.set_matrix(Matrix::scale(1.0 / width, 1.0 / height));
        if has_blend || is_group {
            // Colours are mixed with those of the image only.
            form.set_group(TransparencyGroup::isolated(ColorSpace::DeviceRgb));
        }
        (form.content, form.resources) = (canvas.take_content(), canvas.resources);
        doc.add_form(form)
    }
}

impl DocumentBuilder {
    /// Adds an SVG image as a form XObject, 1 unit wide and 1 unit high like
    /// pictures, so that
    /// [`PageBuilder::draw_image`](crate::PageBuilder::draw_image) draws it.
    ///
    /// Colours are device colours (RGB). Text needs the fonts of
    /// [`SvgImage::font`] and [`SvgImage::default_font`].
    pub fn add_svg(&mut self, image: &SvgImage) -> Result<ObjectId> {
        image.write(self, 0, false)
    }
}

/// The size of the root element in pixels.
fn size(tree: &Tree) -> Result<(f64, f64)> {
    let root = &tree.nodes[0];
    let view = root.attribute("viewBox").and_then(view_box).filter(|view| view.width() > 0.0 && view.height() > 0.0);
    let of = |name: &str| -> Result<Option<f64>> {
        let value = root.value(name).map_or(Ok(None), values::length)?;
        // A part of the page is not a size.
        Ok(value.filter(|value| value.unit != values::Unit::Percent).map(|value| value.resolve(16.0, 0.0)))
    };
    let size = match (of("width")?, of("height")?, view) {
        (Some(width), Some(height), _) => (width, height),
        (Some(width), None, Some(view)) => (width, width * view.height() / view.width()),
        (None, Some(height), Some(view)) => (height * view.width() / view.height(), height),
        (None, None, Some(view)) => (view.width(), view.height()),
        // As in browsers.
        (width, height, None) => (width.unwrap_or(300.0), height.unwrap_or(150.0)),
    };
    if size.0 <= 0.0 || size.1 <= 0.0 {
        return Err(err("the image has no size"));
    }
    Ok(size)
}

/// Unpacks a gzip file (RFC 1952).
pub(crate) fn gunzip(data: &[u8]) -> Result<Vec<u8>> {
    let damaged = || err("the compressed file is damaged");
    let (Some(&[0x1F, 0x8B, 8, flags]), Some(_)) = (data.first_chunk::<4>(), data.get(..10)) else {
        return Err(damaged());
    };
    let mut at = 10;
    if flags & 4 != 0 {
        let length = data.get(at..at + 2).ok_or_else(damaged)?;
        at += 2 + usize::from(u16::from_le_bytes([length[0], length[1]]));
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            let rest = data.get(at..).ok_or_else(damaged)?;
            at += rest.iter().position(|byte| *byte == 0).ok_or_else(damaged)? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    let packed = data.get(at..).ok_or_else(damaged)?;
    let (out, used) = telchar_filters::inflate(packed, MAX_SIZE)?;
    let check = packed.get(used..used + 4).ok_or_else(damaged)?;
    if check != telchar_images::crc32(&out).to_le_bytes() {
        return Err(damaged());
    }
    Ok(out)
}
