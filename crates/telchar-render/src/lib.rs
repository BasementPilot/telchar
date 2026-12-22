//! Pictures of PDF pages (ISO 32000-2 8 to 11), for previews in any size: a
//! page goes in, an image comes out. The page can be one of a file, or a
//! [`PageBuilder`] that was never written to a file.
//!
//! ```
//! use telchar_document::{DocumentBuilder, FillRule, PageBuilder, Rect};
//! use telchar_render::{RenderOptions, Size, render_unwritten};
//!
//! let doc = DocumentBuilder::new();
//! let mut page = PageBuilder::new(Rect::from_size(100.0, 50.0));
//! page.content().fill_rgb(1.0, 0.0, 0.0).rect(0.0, 0.0, 50.0, 50.0).fill(FillRule::NonZero);
//!
//! let options = RenderOptions { size: Size::Dpi(144.0), ..RenderOptions::default() };
//! let picture = render_unwritten(&doc, &page, &options)?;
//! assert_eq!((picture.width, picture.height), (200, 100));
//! assert_eq!(picture.pixel(10, 10), [255, 0, 0, 255]);
//! assert_eq!(picture.pixel(150, 10), [255; 4]);
//! assert!(picture.warnings.is_empty());
//! let png: Vec<u8> = picture.to_png()?;
//! # Ok::<(), telchar_syntax::Error>(())
//! ```
//!
//! [`Preview`] is for many pages, because it keeps what the next one can use
//! again, and for pages that change, such as in an editor: it paints only what
//! is different.
//!
//! Annotations and form fields are painted with their appearances, as on the
//! screen or as in print ([`RenderOptions::purpose`]). With
//! [`RenderOptions::proof`], the picture shows what a press makes of the page:
//! what overprints, and spot colours. [`separate_page`] gives the plates.
//!
//! What cannot be drawn exactly is in [`Rendering::warnings`].
#![forbid(unsafe_code)]

mod canvas;
mod changes;
mod color;
mod compare;
mod difference;
mod glyphs;
mod guides;
mod image;
mod interpret;
mod layer;
mod path;
mod picture;
mod preview;
mod shade;

pub use compare::{ChangedWord, CompareOptions, Comparison, PagePair, TextChange, compare_documents, draw_comparison};
use guides::Guide;
pub use preview::{PixelArea, Preview};
use telchar_document::{Document, DocumentBuilder, IccProfile, Matrix, PageBox, PageBuilder, PageInfo, Rect};
use telchar_fonts::Font;
use telchar_images::{PngColor, encode_png};
use telchar_syntax::{Error, ErrorKind, ObjectId, Result};

/// How large a picture is.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Size {
    /// Pixels per inch of the page.
    Dpi(f64),
    /// Pixels per unit of default user space, which is usually 1/72 inch.
    Scale(f64),
    /// As large as possible, but not more than this many pixels wide and
    /// high.
    Fit {
        /// The greatest width.
        width: u32,
        /// The greatest height.
        height: u32,
    },
}

/// How the size of a page becomes a whole number of pixels. The scale is the
/// same in all cases: at 72 pixels per inch, a point is a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Rounding {
    /// Up, so that nothing of the page is cut off. The upper left corner of
    /// the picture is that of the page, and there can be some paper beyond
    /// the right and the lower edge.
    #[default]
    Up,
    /// To the nearest number, as other programs do. The lower left corner of
    /// the picture is that of the page, so that a page whose origin is there
    /// keeps its pixels at whole units. At the right and the upper edge, up to
    /// half a pixel is cut off or added.
    Nearest,
}

/// A font for text whose font is not embedded in the file.
#[derive(Debug, Clone)]
pub struct RenderFont {
    /// The name of the font that it replaces, such as `Helvetica-Bold`.
    /// `None` is for all that have no font of their own.
    pub name: Option<String>,
    /// The font. Its outlines are used, and the widths are those of the file.
    pub font: Font,
}

/// What a picture is for. It decides which annotations and layers are there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Purpose {
    /// The page as viewers show it.
    #[default]
    Screen,
    /// The page as it is printed: only annotations with the flag `Print`
    /// (12.5.3), and with the layers that are for printing (8.11.4.4).
    Print,
}

/// How to draw a page.
#[derive(Debug, Clone)]
pub struct RenderOptions {
    /// The size; 96 pixels per inch by default.
    pub size: Size,
    /// What happens to a part of a pixel at the edges: the size is rounded up
    /// by default.
    ///
    /// ```
    /// use telchar_document::{DocumentBuilder, PageBuilder, Rect};
    /// use telchar_render::{RenderOptions, Rounding, Size, render_unwritten};
    ///
    /// let (doc, page) = (DocumentBuilder::new(), PageBuilder::new(Rect::from_size(100.25, 20.25)));
    /// let mut options = RenderOptions { size: Size::Dpi(72.0), ..RenderOptions::default() };
    /// let picture = render_unwritten(&doc, &page, &options)?;
    /// assert_eq!((picture.width, picture.height), (101, 21));
    ///
    /// options.rounding = Rounding::Nearest;
    /// let picture = render_unwritten(&doc, &page, &options)?;
    /// assert_eq!((picture.width, picture.height), (100, 20));
    /// # Ok::<(), telchar_syntax::Error>(())
    /// ```
    pub rounding: Rounding,
    /// Which part of the page is shown: `CropBox` by default, as in viewers.
    /// `None` is the whole `MediaBox`.
    pub page_box: Option<PageBox>,
    /// How far the page is turned clockwise in addition to its own `Rotate`:
    /// a multiple of 90 degrees.
    pub rotate: i32,
    /// Red, green, blue and opacity of the paper: white by default.
    /// `[0; 4]` is transparent.
    pub background: [u8; 4],
    /// Fonts that take the place of those that are not embedded.
    pub fonts: Vec<RenderFont>,
    /// What DeviceCMYK means if the file has no output intent with a CMYK
    /// profile. Without both, its colours are converted with the simple
    /// formula of 10.4.2.5, and are more vivid than in print.
    pub cmyk_profile: Option<IccProfile>,
    /// Whether the picture is for the screen, the default, or for printing.
    pub purpose: Purpose,
    /// Whether annotations and form fields are painted: yes by default.
    pub annotations: bool,
    /// The magnification with which the picture is seen: 1, the default, is
    /// the actual size of the page. It has nothing to do with the number of
    /// pixels. Layers can be only for some magnifications, and some
    /// annotations always have the same size.
    pub zoom: f64,
    /// Layers that are on or off, whatever the document says, by their
    /// identifiers ([`telchar_document::LayerInfo::id`],
    /// [`telchar_document::LayerId::object`]).
    pub layers: Vec<(ObjectId, bool)>,
    /// Whether the picture shows what a press makes of the page (10.8.3). The
    /// colours are mixed as inks: those of the output intent, or of
    /// `cmyk_profile`, or else of plain CMYK, and all spot colours. Only then
    /// does overprinting have an effect (8.6.7), which is why viewers have
    /// such a mode as well. It takes longer, and is off by default.
    pub proof: bool,
    /// Whether there are lines around the boundaries that the page states,
    /// such as the trim box, in the style that the page wants (14.11.2.2).
    /// Together with a `page_box` of `None`, this shows the whole page with
    /// its bleed.
    pub guidelines: bool,
    /// The most pixels of a picture. More are an error.
    pub max_pixels: u64,
    /// How many pixels may be painted, counting those again that are painted
    /// several times. After that, the rest of the page is missing.
    pub max_work: u64,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            size: Size::Dpi(96.0),
            rounding: Rounding::Up,
            page_box: Some(PageBox::Crop),
            rotate: 0,
            background: [255; 4],
            fonts: Vec::new(),
            cmyk_profile: None,
            purpose: Purpose::Screen,
            annotations: true,
            zoom: 1.0,
            layers: Vec::new(),
            proof: false,
            guidelines: false,
            max_pixels: 100_000_000,
            max_work: 5_000_000_000,
        }
    }
}

/// Something that the picture does not show exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// The clause of ISO 32000-2.
    pub clause: &'static str,
    /// What is different.
    pub message: String,
}

impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.clause, self.message)
    }
}

/// The picture of a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendering {
    /// Pixels in a row.
    pub width: u32,
    /// Rows.
    pub height: u32,
    /// Red, green, blue (sRGB) and opacity of every pixel, in rows from the
    /// top. The colours are not multiplied with the opacity, as in the
    /// `ImageData` of browsers.
    pub pixels: Vec<u8>,
    /// Pixels per inch.
    pub dpi: f64,
    /// What is missing or different.
    pub warnings: Vec<Warning>,
}

impl Rendering {
    /// A pixel: red, green, blue and opacity; transparent outside of the
    /// picture.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = y as usize * self.width as usize + x as usize;
        let pixel = self.pixels.as_chunks::<4>().0.get(at).filter(|_| x < self.width);
        pixel.copied().unwrap_or_default()
    }

    /// The pixels of a part of the picture, in rows; what is outside of the
    /// picture is left out.
    #[must_use]
    pub fn part(&self, area: PixelArea) -> Vec<u8> {
        let (width, pixels) = (self.width as usize, self.pixels.as_chunks::<4>().0);
        let (left, right) = (area.x as usize, (area.x as usize).saturating_add(area.width as usize).min(width));
        let rows = pixels.chunks(width.max(1)).skip(area.y as usize).take(area.height as usize);
        rows.filter_map(|row| row.get(left..right)).flatten().flatten().copied().collect()
    }

    /// The picture as a PNG file.
    pub fn to_png(&self) -> Result<Vec<u8>> {
        let pixels = self.pixels.as_chunks::<4>().0;
        if pixels.iter().any(|p| p[3] != 255) {
            return encode_png(self.width, self.height, PngColor::Rgba, &self.pixels, Some(self.dpi));
        }
        let mut rgb = Vec::with_capacity(pixels.len() * 3);
        pixels.iter().for_each(|&[r, g, b, _]| rgb.extend([r, g, b]));
        encode_png(self.width, self.height, PngColor::Rgb, &rgb, Some(self.dpi))
    }
}

/// Draws a page of a file. Damaged parts are left out with a warning.
///
/// The document keeps the fonts for other pages, but the pictures of glyphs are
/// made anew in every call. To draw many pages, use one [`Preview`] for all of
/// them: pages of text can take half of the time then.
pub fn render_page(doc: &Document<'_>, page: &PageInfo, options: &RenderOptions) -> Result<Rendering> {
    let mut preview = Preview::new(options.clone());
    preview.draw_page(doc, page)?;
    Ok(preview.into_picture())
}

/// Draws a page that is not written yet, with the fonts, images and layers of
/// its document. The picture is the same as that of the page in the finished
/// file. Neither the page nor the document changes.
pub fn render_unwritten(doc: &DocumentBuilder, page: &PageBuilder, options: &RenderOptions) -> Result<Rendering> {
    let mut preview = Preview::new(options.clone());
    preview.draw_unwritten(doc, page)?;
    Ok(preview.into_picture())
}

/// One ink of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plate {
    /// `Cyan`, `Magenta`, `Yellow`, `Black`, or the name of a spot colour.
    pub name: String,
    /// How much ink there is at every pixel, in rows from the top: 0 is none,
    /// and 255 is all.
    pub pixels: Vec<u8>,
}

/// The inks of a page, for checks before it is printed (10.8).
#[derive(Debug, Clone, PartialEq)]
pub struct Separations {
    /// Pixels in a row.
    pub width: u32,
    /// Rows.
    pub height: u32,
    /// Pixels per inch.
    pub dpi: f64,
    /// Cyan, magenta, yellow, black, and then the spot colours that the page
    /// uses.
    pub plates: Vec<Plate>,
    /// What is missing or different.
    pub warnings: Vec<Warning>,
}

impl Separations {
    /// The plate of an ink.
    #[must_use]
    pub fn plate(&self, name: &str) -> Option<&Plate> {
        self.plates.iter().find(|plate| plate.name == name)
    }

    /// A plate as a PNG file, in which ink is black.
    pub fn to_png(&self, plate: &Plate) -> Result<Vec<u8>> {
        let gray: Vec<u8> = plate.pixels.iter().map(|ink| 255 - ink).collect();
        encode_png(self.width, self.height, PngColor::Gray, &gray, Some(self.dpi))
    }
}

/// The inks of a page of a file, with what overprints, and with all the spot
/// colours that it has. Of the options, `background`, `proof` and
/// `guidelines` do not matter.
///
/// ```
/// use telchar_document::{ColorSpace, DocumentBuilder, FillRule, PageBuilder, Rect};
/// use telchar_render::{RenderOptions, separate_unwritten};
///
/// let mut doc = DocumentBuilder::new();
/// let orange = ColorSpace::spot("Orange", ColorSpace::DeviceCmyk, &[0.0, 0.5, 1.0, 0.0])?;
/// let orange = doc.add_color_space(&orange)?;
/// let mut page = PageBuilder::new(Rect::from_size(72.0, 72.0));
/// let orange = page.resources().add_color_space(&orange);
/// page.content().fill_color_space(&orange).fill_color(&[0.4]).rect(0.0, 0.0, 72.0, 72.0).fill(FillRule::NonZero);
///
/// let inks = separate_unwritten(&doc, &page, &RenderOptions::default())?;
/// assert_eq!(inks.plate("Orange").map(|plate| plate.pixels[0]), Some(102));
/// assert_eq!(inks.plate("Yellow").map(|plate| plate.pixels[0]), Some(0));
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
pub fn separate_page(doc: &Document<'_>, page: &PageInfo, options: &RenderOptions) -> Result<Separations> {
    let mut preview = Preview::new(RenderOptions { proof: true, guidelines: false, ..options.clone() });
    let mut plates = Default::default();
    preview.draw(doc, page, Some(&mut plates))?;
    let Rendering { width, height, dpi, warnings, .. } = preview.into_picture();
    let plate =
        |(name, pixels): (Vec<u8>, Vec<u8>)| Plate { name: String::from_utf8_lossy(&name).into_owned(), pixels };
    let plates = plates.0.into_iter().zip(plates.1).map(plate).collect();
    Ok(Separations { width, height, dpi, plates, warnings })
}

/// The same for a page that is not written yet.
pub fn separate_unwritten(doc: &DocumentBuilder, page: &PageBuilder, options: &RenderOptions) -> Result<Separations> {
    let doc = doc.unwritten_page(page)?;
    let pages = doc.pages()?;
    let page = pages.first().ok_or_else(|| Error::new(ErrorKind::InvalidDocument, "the page is missing"))?;
    separate_page(&doc, page, options)
}

/// The size of the picture, and where the page is in it.
#[derive(Debug, PartialEq)]
struct Frame {
    width: u32,
    height: u32,
    view: Matrix,
    dpi: f64,
    /// How often the page is turned clockwise.
    turns: i64,
    guides: Vec<Guide>,
}

impl Frame {
    fn new(doc: &Document<'_>, page: &PageInfo, options: &RenderOptions) -> Result<Self> {
        let invalid = |message: &str| Error::new(ErrorKind::OutOfRange, message);
        if options.rotate % 90 != 0 {
            return Err(invalid("pages can only be turned by multiples of 90 degrees"));
        }
        if options.cmyk_profile.as_ref().is_some_and(|profile| profile.components() != 4) {
            return Err(invalid("the profile for DeviceCMYK shall have four components"));
        }
        if !options.zoom.is_finite() || options.zoom <= 0.0 {
            return Err(invalid("the magnification of a picture shall be positive"));
        }
        let area = shown_area(doc, page, options.page_box);
        let unit = page.dict.get("UserUnit").map(|u| doc.file().resolve(u)).transpose()?;
        let unit = unit.and_then(|u| u.as_number()).filter(|u| *u > 0.0).unwrap_or(1.0);
        let turns = (page.rotate / 90 + i64::from(options.rotate) / 90).rem_euclid(4);
        let (w, h) = if turns % 2 == 0 { (area.width(), area.height()) } else { (area.height(), area.width()) };
        let scale = match options.size {
            Size::Dpi(dpi) => dpi * unit / 72.0,
            Size::Scale(scale) => scale,
            Size::Fit { width, height } => (f64::from(width) / w).min(f64::from(height) / h),
        };
        if !scale.is_finite() || scale <= 0.0 {
            return Err(invalid("the size of a picture shall be positive"));
        }
        let pixels = |length: f64| {
            let length = length * scale;
            match options.rounding {
                // Differences that come from calculating do not add a pixel.
                Rounding::Up => (length - 1e-3).ceil(),
                Rounding::Nearest => length.round(),
            }
            .max(1.0)
        };
        let (width, height) = (pixels(w), pixels(h));
        if width * height > options.max_pixels as f64 || width.max(height) > 1e6 {
            return Err(Error::new(ErrorKind::LimitExceeded, format!("a picture of {width} x {height} pixels")));
        }
        let s = scale;
        // Pixels are counted from the top, and the page is turned clockwise.
        let mut view = match turns {
            0 => Matrix { a: s, b: 0.0, c: 0.0, d: -s, e: -area.llx * s, f: area.ury * s },
            1 => Matrix { a: 0.0, b: s, c: s, d: 0.0, e: -area.lly * s, f: -area.llx * s },
            2 => Matrix { a: -s, b: 0.0, c: 0.0, d: s, e: area.urx * s, f: -area.lly * s },
            _ => Matrix { a: 0.0, b: -s, c: -s, d: 0.0, e: area.ury * s, f: area.urx * s },
        };
        if options.rounding == Rounding::Nearest {
            // The lower edge of the page is that of the picture.
            view.f = height
                + s * match turns {
                    0 => area.lly,
                    1 => -area.urx,
                    2 => -area.ury,
                    _ => area.llx,
                };
        }
        let guides = if options.guidelines { guides::of_page(doc, page) } else { Vec::new() };
        Ok(Self { width: width as u32, height: height as u32, view, dpi: scale * 72.0 / unit, turns, guides })
    }
}

/// A page boundary (14.11.2) as far as it is on the page.
fn shown_area(doc: &Document<'_>, page: &PageInfo, page_box: Option<PageBox>) -> Rect {
    let media = page.media_box;
    let key = match page_box {
        None => return media,
        Some(PageBox::Crop) => None,
        Some(PageBox::Bleed) => Some("BleedBox"),
        Some(PageBox::Trim) => Some("TrimBox"),
        Some(PageBox::Art) => Some("ArtBox"),
    };
    let stated = key.and_then(|key| doc.file().resolve(page.dict.get(key)?).ok());
    let area = stated.and_then(|o| Rect::from_object(&o).ok()).unwrap_or(page.crop_box);
    let area = Rect {
        llx: area.llx.max(media.llx),
        lly: area.lly.max(media.lly),
        urx: area.urx.min(media.urx),
        ury: area.ury.min(media.ury),
    };
    if area.width() > 0.0 && area.height() > 0.0 { area } else { media }
}
