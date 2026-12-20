//! A picture that follows a page while it changes.

use crate::canvas::{Canvas, Plates};
use crate::changes::{Layout, places};
use crate::image::Rasters;
use crate::interpret::{Cache, Interpreter};
use crate::{Frame, RenderOptions, Rendering, guides};
use telchar_document::coverage::raster::Pixels;
use telchar_document::{Document, DocumentBuilder, PageBuilder, PageInfo};
use telchar_syntax::{Error, ErrorKind, Result};

/// A rectangle of pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelArea {
    /// The first column.
    pub x: u32,
    /// The first row.
    pub y: u32,
    /// Columns.
    pub width: u32,
    /// Rows.
    pub height: u32,
}

/// The picture of a page that changes, such as in an editor: every call
/// gets the whole page, finds out what is different, and paints only that.
/// The result is the same as that of [`crate::render_page`] and
/// [`crate::render_unwritten`].
///
/// It is also the fastest way to draw many pages of a file, one after the
/// other with [`Preview::draw_page`], because it keeps the pictures of glyphs.
///
/// ```
/// use telchar_document::{DocumentBuilder, FillRule, PageBuilder, Rect};
/// use telchar_render::{Preview, RenderOptions};
///
/// let doc = DocumentBuilder::new();
/// let page = |x: f64| {
///     let mut page = PageBuilder::new(Rect::from_size(300.0, 300.0));
///     page.content().rect(10.0, 10.0, 50.0, 50.0).rect(x, 200.0, 10.0, 10.0).fill(FillRule::NonZero);
///     page
/// };
/// let mut preview = Preview::new(RenderOptions::default());
/// let areas = preview.draw_unwritten(&doc, &page(100.0))?;
/// assert_eq!((areas[0].width, areas[0].height), (400, 400));
///
/// // Nothing has changed, and then only a small part.
/// assert!(preview.draw_unwritten(&doc, &page(100.0))?.is_empty());
/// let areas = preview.draw_unwritten(&doc, &page(102.0))?;
/// assert!(areas.iter().all(|a| a.width < 400));
/// let rgba: Vec<u8> = preview.picture().part(areas[0]);
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
pub struct Preview {
    options: RenderOptions,
    picture: Rendering,
    canvas: Option<Canvas>,
    frame: Option<Frame>,
    /// What is in the canvas. `None` if it is not complete.
    layout: Option<Layout>,
    /// Whether it was painted without groups, and where colours were mixed.
    way: Option<(bool, [u64; 2])>,
    cache: Cache,
    rasters: Rasters,
}

impl std::fmt::Debug for Preview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size = (self.picture.width, self.picture.height);
        f.debug_struct("Preview").field("size", &size).finish_non_exhaustive()
    }
}

impl Preview {
    /// A preview without a picture: [`Preview::picture`] has no pixels until
    /// a page is drawn.
    #[must_use]
    pub fn new(options: RenderOptions) -> Self {
        Self {
            options,
            picture: Rendering { width: 0, height: 0, pixels: Vec::new(), dpi: 0.0, warnings: Vec::new() },
            canvas: None,
            frame: None,
            layout: None,
            way: None,
            cache: Cache::default(),
            rasters: Rasters::default(),
        }
    }

    /// Other options, such as another size, for the next time that the page
    /// is drawn.
    pub fn set_options(&mut self, options: RenderOptions) {
        self.options = options;
        self.layout = None;
        self.cache.forget_fonts();
    }

    /// The picture of the last page that was drawn.
    #[must_use]
    pub fn picture(&self) -> &Rendering {
        &self.picture
    }

    /// The picture without the preview.
    #[must_use]
    pub fn into_picture(self) -> Rendering {
        self.picture
    }

    /// Draws a page that is not written yet, like [`crate::render_unwritten`],
    /// and returns the areas of the picture that are painted again. All other
    /// pixels are the same as before.
    ///
    /// Programs can make the page anew every time. They should keep the
    /// [`DocumentBuilder`], so that its fonts and images do not have to be
    /// read again. After an error, the picture is the same as before.
    pub fn draw_unwritten(&mut self, doc: &DocumentBuilder, page: &PageBuilder) -> Result<Vec<PixelArea>> {
        let doc = doc.unwritten_page(page)?;
        let pages = doc.pages()?;
        let page = pages.first().ok_or_else(|| Error::new(ErrorKind::InvalidDocument, "the page is missing"))?;
        self.draw_page(&doc, page)
    }

    /// The same for a page of a file.
    pub fn draw_page(&mut self, doc: &Document<'_>, page: &PageInfo) -> Result<Vec<PixelArea>> {
        self.draw(doc, page, None)
    }

    /// Draws a page. `plates` gets the names and the pixels of the inks
    /// instead of the picture.
    pub(crate) fn draw(
        &mut self,
        doc: &Document<'_>,
        page: &PageInfo,
        plates: Option<&mut (Vec<Vec<u8>>, Plates)>,
    ) -> Result<Vec<PixelArea>> {
        let frame = Frame::new(doc, page, &self.options)?;
        let mut interpreter = Interpreter::new(doc, &self.options, frame.turns, &mut self.cache);
        match doc.damaged_page_content(page) {
            Ok((data, errors)) => {
                errors.iter().for_each(|error| interpreter.damaged(error));
                interpreter.page(&data, page, self.options.cmyk_profile.as_ref());
            }
            Err(error) => interpreter.damaged(&error),
        }
        let (picture, mut warnings) = interpreter.finish();
        let all = Pixels { left: 0, top: 0, right: frame.width as i32, bottom: frame.height as i32 };
        let layout = Layout::new(&picture, &frame.view, all);

        let is_same_frame = self.frame.as_ref() == Some(&frame);
        // Bytes and more exact numbers are not rounded in the same way.
        let way = (picture.is_simple(), picture.blending.key());
        let is_same_way = self.way.replace(way) == Some(way);
        let last = self.layout.take().filter(|_| is_same_frame && is_same_way);
        let areas = last.and_then(|last| last.changes(&layout, all));
        let areas = areas.unwrap_or_else(|| vec![all]);
        let mut canvas = self.canvas.take().filter(|_| is_same_frame).unwrap_or_else(|| Canvas::new(all));
        let mut work = self.options.max_work;
        let mut is_complete = true;
        let mut plates = plates.map(|(names, plates)| {
            *names = picture.blending.names();
            *plates = vec![vec![0; all.width() * all.height()]; names.len()];
            plates
        });
        let guides = guides::picture(&frame.guides);
        let over = guides.as_ref().map(|guides| places(guides, &frame.view, all));
        for area in &areas {
            canvas.clear(*area, self.options.background);
            let (view, rasters) = (&frame.view, &mut self.rasters);
            let plates = plates.as_deref_mut();
            is_complete &= canvas.paint(&picture, &layout.places, view, *area, rasters, &mut work, plates);
            if let (Some(guides), Some(places)) = (&guides, &over) {
                is_complete &= canvas.paint(guides, places, view, *area, rasters, &mut work, None);
            }
        }
        let mut images = std::collections::BTreeSet::new();
        picture.images(&mut images);
        self.rasters.keep(&images);
        if !is_complete {
            let message = "the page is too complex to be drawn completely".to_owned();
            warnings.push(crate::Warning { clause: "10.7", message });
        }
        if !is_same_frame {
            self.picture.pixels = vec![0; all.width() * all.height() * 4];
        }
        areas.iter().for_each(|area| canvas.copy(*area, &mut self.picture.pixels));
        self.picture.width = frame.width;
        self.picture.height = frame.height;
        self.picture.dpi = frame.dpi;
        self.picture.warnings = warnings;
        self.layout = is_complete.then_some(layout);
        self.canvas = Some(canvas);
        self.frame = Some(frame);
        Ok(areas.into_iter().filter(|a| !a.is_empty()).map(PixelArea::from).collect())
    }
}

impl From<Pixels> for PixelArea {
    fn from(p: Pixels) -> Self {
        Self { x: p.left as u32, y: p.top as u32, width: p.width() as u32, height: p.height() as u32 }
    }
}
