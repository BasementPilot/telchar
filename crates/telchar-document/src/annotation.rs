//! Markup annotations and other annotations that carry graphics (ISO 32000-2
//! 12.5.6): notes, text boxes, lines, shapes, highlights, stamps, drawings,
//! watermarks, printer's marks and redactions.
//!
//! Links are in [`crate::navigation`], widgets in [`crate::form`] and icons
//! for attached files in [`crate::attachment`].
//!
//! ```
//! use telchar_document::{
//!     Annotation, AnnotationState, Document, DocumentBuilder, NoteIcon, PageBuilder, Rect, TextMarkup,
//! };
//!
//! let mut doc = DocumentBuilder::new();
//! let mut page = PageBuilder::new(Rect::a4());
//! let highlight = Annotation::markup(TextMarkup::Highlight, [Rect::new(72.0, 700.0, 200.0, 714.0)])
//!     .with_author("Ada")
//!     .with_contents("Is this number right?");
//! let highlight = page.add_annotation(&mut doc, highlight).unwrap();
//! let reply = Annotation::note(72.0, 700.0, NoteIcon::Comment)
//!     .with_author("Grace")
//!     .with_contents("Yes.")
//!     .in_reply_to(highlight);
//! page.add_annotation(&mut doc, reply).unwrap();
//! doc.add_page(page).unwrap();
//! let bytes = doc.finish().unwrap();
//!
//! let read = Document::open(&bytes).unwrap();
//! let page = &read.pages().unwrap()[0];
//! let annotations = read.annotations(page).unwrap();
//! assert_eq!(annotations[0].subtype, "Highlight");
//! assert_eq!(annotations[1].reply_to, annotations[0].id);
//! assert!(read.check().is_empty());
//! # let _ = AnnotationState::Accepted;
//! ```

use crate::annotation_path::CurvedPath;
use crate::appearance::{BorderStyle, DeviceColor};
use crate::artwork::{ArtworkAnnotation, CommentedView, MeasurementId};
use crate::attachment::FileAttachment;
use crate::form::TextStyle;
use crate::geometry::{Matrix, Rect};
use crate::graphics::BlendMode;
use crate::measure::RectilinearMeasure;
use crate::media::ScreenAnnotation;
use crate::optional::OptionalContent;
use crate::rich_media::RichMediaAnnotation;
use crate::rich_text::RichText;
use crate::text::FontId;
use telchar_syntax::{ObjectId, PdfDate};

/// A point on the page in default user space.
pub type Point = (f64, f64);

/// Identifies an annotation: one that was added to a page being built, or
/// one of an existing document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AnnotationId {
    pub(crate) object: ObjectId,
    /// Whether it is in an existing file.
    pub(crate) existing: bool,
}

impl AnnotationId {
    /// The identifier of the annotation dictionary. For annotations that
    /// were added to an existing document, it is only known after reading
    /// the new document.
    #[must_use]
    pub fn object(self) -> ObjectId {
        self.object
    }
}

/// An area of text: a quadrilateral (Table 182). The text stands on the edge
/// from the first to the second corner, the others follow counterclockwise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad(pub [Point; 4]);

impl From<Rect> for Quad {
    fn from(r: Rect) -> Self {
        Self([(r.llx, r.lly), (r.urx, r.lly), (r.urx, r.ury), (r.llx, r.ury)])
    }
}

impl Quad {
    /// A rectangle whose lower edge starts at (x, y) and is rotated
    /// counterclockwise by `radians`, for text that is not horizontal.
    #[must_use]
    pub fn rotated(x: f64, y: f64, width: f64, height: f64, radians: f64) -> Self {
        let m = Matrix::rotate(radians).then(&Matrix::translate(x, y));
        Self([(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)].map(|(x, y)| m.apply(x, y)))
    }

    /// The smallest upright rectangle around it.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        crate::annotation_shapes::bounds(self.0.iter().copied()).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
    }
}

/// The icon of a note (Table 175).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoteIcon {
    /// A speech bubble.
    Comment,
    /// A key.
    Key,
    /// A sheet of paper (the default).
    #[default]
    Note,
    /// A question mark.
    Help,
    /// A paragraph that is inserted.
    NewParagraph,
    /// A paragraph sign.
    Paragraph,
    /// A wedge that shows where to insert something.
    Insert,
}

impl NoteIcon {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Comment => "Comment",
            Self::Key => "Key",
            Self::Note => "Note",
            Self::Help => "Help",
            Self::NewParagraph => "NewParagraph",
            Self::Paragraph => "Paragraph",
            Self::Insert => "Insert",
        }
    }
}

/// What a user thinks of an annotation (Table 174).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationState {
    /// The user marked it.
    Marked,
    /// The user removed the mark.
    Unmarked,
    /// The user agrees with the change.
    Accepted,
    /// The user disagrees with the change.
    Rejected,
    /// The change was cancelled.
    Cancelled,
    /// The change was completed.
    Completed,
    /// The user has no opinion.
    None,
}

impl AnnotationState {
    pub(crate) const ALL: [Self; 7] =
        [Self::Marked, Self::Unmarked, Self::Accepted, Self::Rejected, Self::Cancelled, Self::Completed, Self::None];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Marked => "Marked",
            Self::Unmarked => "Unmarked",
            Self::Accepted => "Accepted",
            Self::Rejected => "Rejected",
            Self::Cancelled => "Cancelled",
            Self::Completed => "Completed",
            Self::None => "None",
        }
    }

    pub(crate) fn model(self) -> &'static str {
        match self {
            Self::Marked | Self::Unmarked => "Marked",
            _ => "Review",
        }
    }
}

/// The end of a line (Table 179).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    /// Nothing (the default).
    #[default]
    None,
    /// A square.
    Square,
    /// A circle.
    Circle,
    /// A diamond.
    Diamond,
    /// An arrowhead of two lines.
    OpenArrow,
    /// A triangular arrowhead.
    ClosedArrow,
    /// A short line across the end.
    Butt,
    /// Two lines in the reverse direction of `OpenArrow`.
    ReverseOpenArrow,
    /// A triangle in the reverse direction of `ClosedArrow`.
    ReverseClosedArrow,
    /// A slanted line across the end.
    Slash,
}

impl LineEnding {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Square => "Square",
            Self::Circle => "Circle",
            Self::Diamond => "Diamond",
            Self::OpenArrow => "OpenArrow",
            Self::ClosedArrow => "ClosedArrow",
            Self::Butt => "Butt",
            Self::ReverseOpenArrow => "ROpenArrow",
            Self::ReverseClosedArrow => "RClosedArrow",
            Self::Slash => "Slash",
        }
    }
}

/// How text is marked (12.5.6.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextMarkup {
    /// Like with a highlighter pen.
    Highlight,
    /// A line below the text.
    Underline,
    /// A jagged line below the text.
    Squiggly,
    /// A line through the text.
    StrikeOut,
}

impl TextMarkup {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Highlight => "Highlight",
            Self::Underline => "Underline",
            Self::Squiggly => "Squiggly",
            Self::StrikeOut => "StrikeOut",
        }
    }
}

/// The standard names of rubber stamps (Table 184), or another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StampName {
    /// "Approved"
    Approved,
    /// "Experimental"
    Experimental,
    /// "Not approved"
    NotApproved,
    /// "As is"
    AsIs,
    /// "Expired"
    Expired,
    /// "Not for public release"
    NotForPublicRelease,
    /// "Confidential"
    Confidential,
    /// "Final"
    Final,
    /// "Sold"
    Sold,
    /// "Departmental"
    Departmental,
    /// "For comment"
    ForComment,
    /// "Top secret"
    TopSecret,
    /// "Draft"
    Draft,
    /// "For public release"
    ForPublicRelease,
    /// Another name.
    Custom(String),
}

impl StampName {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Approved => "Approved",
            Self::Experimental => "Experimental",
            Self::NotApproved => "NotApproved",
            Self::AsIs => "AsIs",
            Self::Expired => "Expired",
            Self::NotForPublicRelease => "NotForPublicRelease",
            Self::Confidential => "Confidential",
            Self::Final => "Final",
            Self::Sold => "Sold",
            Self::Departmental => "Departmental",
            Self::ForComment => "ForComment",
            Self::TopSecret => "TopSecret",
            Self::Draft => "Draft",
            Self::ForPublicRelease => "ForPublicRelease",
            Self::Custom(name) => name,
        }
    }
}

/// What a rubber stamp shows (12.5.6.12).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Stamp {
    /// Text in a frame, scaled to the rectangle.
    Text {
        /// The name of the stamp.
        name: StampName,
        /// The text.
        text: String,
        /// The font.
        font: FontId,
    },
    /// An image XObject, see [`DocumentBuilder::add_image`]. Needs PDF 2.0.
    ///
    /// [`DocumentBuilder::add_image`]: crate::DocumentBuilder::add_image
    Image(ObjectId),
    /// A form XObject with other PDF content. Needs PDF 2.0.
    Snapshot(ObjectId),
}

/// The caption of a line, which shows the contents of the annotation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Caption {
    /// The font.
    pub font: FontId,
    /// The font size.
    pub size: f64,
    /// Whether it stands above the line instead of interrupting it. Captions
    /// that are longer than the line always do.
    pub above: bool,
    /// `CO`: moves the caption along the line and perpendicular to it.
    pub offset: Point,
}

impl Caption {
    /// A caption in the middle of the line.
    #[must_use]
    pub fn new(font: FontId, size: f64) -> Self {
        Self { font, size, above: false, offset: (0.0, 0.0) }
    }
}

/// Leader lines of a dimension line (Figure 80).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Leaders {
    /// `LL`: the distance between the measured points and the line. Positive
    /// values put the line to the left of the direction from start to end.
    pub length: f64,
    /// `LLE`: how far the leader lines extend beyond the line.
    pub extension: f64,
    /// `LLO`: the empty space between the points and the leader lines.
    pub offset: f64,
}

/// A straight line (12.5.6.7).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineShape {
    /// Where it starts. With leader lines, the measured point.
    pub start: Point,
    /// Where it ends.
    pub end: Point,
    /// The start and the end.
    pub endings: (LineEnding, LineEnding),
    /// The colour inside of the endings.
    pub interior: Option<DeviceColor>,
    /// Leader lines.
    pub leaders: Option<Leaders>,
    /// Shows the contents of the annotation as a caption.
    pub caption: Option<Caption>,
    /// Whether the line shows a dimension (`IT` `LineDimension`).
    pub dimension: bool,
}

/// A line from a text box to what it comments on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Callout {
    /// What the text is about.
    pub target: Point,
    /// Where the line bends.
    pub knee: Option<Point>,
    /// Where the line touches the text box.
    pub end: Point,
    /// The end of the line at the target.
    pub ending: LineEnding,
}

/// Text that is always visible (12.5.6.6). The text is the contents of the
/// annotation, the colour of the annotation that of the background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FreeText {
    /// The area of the text, including its border.
    pub rect: Rect,
    /// How the text looks. The border and the callout line have its colour.
    pub style: TextStyle,
    /// A line to what the text is about.
    pub callout: Option<Callout>,
    /// Draws the border like a cloud, with this intensity (up to 2).
    pub cloud: Option<f64>,
    /// Whether the text stands on the page like typed there
    /// (`IT` `FreeTextTypeWriter`).
    pub typewriter: bool,
}

/// Text that replaces redacted content (Table 195).
#[derive(Debug, Clone, PartialEq)]
pub struct Overlay {
    /// The text.
    pub text: String,
    /// How it looks.
    pub style: TextStyle,
    /// Whether the text is repeated to fill the area.
    pub repeat: bool,
}

/// Where a watermark is printed, whatever the size of the paper (Table 194).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixedPrint {
    /// Transforms the rectangle, for example to keep a distance from the
    /// edge of the paper.
    pub matrix: Matrix,
    /// The horizontal position as a fraction of the width of the paper.
    pub horizontal: f64,
    /// The vertical position as a fraction of the height of the paper.
    pub vertical: f64,
}

/// What the path of a [`CurvedShape`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveKind {
    /// The closed border of a polygon (12.5.6.9).
    Polygon,
    /// A polyline (12.5.6.9).
    PolyLine,
    /// A freehand drawing (12.5.6.13).
    Ink,
}

/// A polygon, polyline or drawing with curves (`Path`). Needs PDF 2.0.
///
/// `Vertices` or `InkList` are written as well, with short straight lines
/// instead of curves, for programs that do not know `Path`.
#[derive(Debug, Clone, PartialEq)]
pub struct CurvedShape {
    /// What it is.
    pub kind: CurveKind,
    /// The path.
    pub path: CurvedPath,
    /// The start and the end of a polyline.
    pub endings: (LineEnding, LineEnding),
    /// The colour inside of a polygon or of the endings of a polyline.
    pub interior: Option<DeviceColor>,
}

/// A border (12.5.4).
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationBorder {
    /// The width; 0 for no border.
    pub width: f64,
    /// The style.
    pub style: BorderStyle,
    /// The horizontal and vertical radius of round corners. Only solid and
    /// dashed borders have them, because they need the entry `Border`
    /// instead of `BS`.
    pub corners: Option<Point>,
}

impl Default for AnnotationBorder {
    /// A solid line of width 1, the border of annotations that do not
    /// mention any.
    fn default() -> Self {
        Self { width: 1.0, style: BorderStyle::Solid, corners: None }
    }
}

impl AnnotationBorder {
    /// A border without round corners.
    #[must_use]
    pub fn new(width: f64, style: BorderStyle) -> Self {
        Self { width, style, corners: None }
    }
}

/// Own appearances of an annotation: form XObjects, which are scaled to its
/// rectangle (12.5.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Appearances {
    /// `N`: shown and printed instead of what Telchar draws.
    pub normal: Option<ObjectId>,
    /// `R`: shown while the cursor is above the annotation.
    pub rollover: Option<ObjectId>,
    /// `D`: shown while the mouse button is pressed.
    pub down: Option<ObjectId>,
}

/// How an annotation is blended with the page below it (11.3.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationBlend {
    /// The appearance contains the blend mode. All viewers show that.
    Appearance(BlendMode),
    /// The entry `BM` has the blend mode, and the appearance does not. Needs
    /// PDF 2.0. Viewers that do not know the entry, such as PDFium and
    /// MuPDF in 2026, show the annotation without blending.
    Entry(BlendMode),
}

/// The type of an annotation, with the entries specific to it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum AnnotationKind {
    /// A sticky note (12.5.6.4). It keeps its size and orientation when the
    /// page is magnified or rotated.
    Note {
        /// The upper left corner of the icon.
        position: Point,
        /// The icon.
        icon: NoteIcon,
        /// Whether the note is open at the beginning.
        open: bool,
    },
    /// An invisible reply that says what its author thinks (12.5.6.3).
    State(AnnotationState),
    /// Text on the page.
    FreeText(FreeText),
    /// A straight line.
    Line(LineShape),
    /// A rectangle (12.5.6.8).
    Rectangle {
        /// The area, including the border.
        rect: Rect,
        /// The colour inside.
        interior: Option<DeviceColor>,
        /// Draws the border like a cloud, with this intensity (up to 2).
        cloud: Option<f64>,
    },
    /// An ellipse (12.5.6.8).
    Ellipse {
        /// The area, including the border.
        rect: Rect,
        /// The colour inside.
        interior: Option<DeviceColor>,
        /// Draws the border like a cloud, with this intensity (up to 2).
        cloud: Option<f64>,
    },
    /// A closed polygon (12.5.6.9).
    Polygon {
        /// The corners.
        vertices: Vec<Point>,
        /// The colour inside.
        interior: Option<DeviceColor>,
        /// Draws the border like a cloud, with this intensity (up to 2).
        cloud: Option<f64>,
    },
    /// Connected lines (12.5.6.9).
    PolyLine {
        /// The points.
        vertices: Vec<Point>,
        /// The start and the end.
        endings: (LineEnding, LineEnding),
        /// The colour inside of the endings.
        interior: Option<DeviceColor>,
    },
    /// A polygon, polyline or drawing with curves.
    Curve(CurvedShape),
    /// Marked text (12.5.6.10).
    Markup {
        /// How it is marked.
        markup: TextMarkup,
        /// The areas of the words or lines.
        quads: Vec<Quad>,
    },
    /// Shows that text was or should be inserted (12.5.6.11).
    Caret {
        /// The area.
        rect: Rect,
        /// Whether a new paragraph is meant.
        paragraph: bool,
    },
    /// A rubber stamp.
    Stamp {
        /// The area.
        rect: Rect,
        /// What it shows.
        stamp: Stamp,
    },
    /// A freehand drawing (12.5.6.13).
    Ink {
        /// The points of each line.
        lines: Vec<Vec<Point>>,
    },
    /// An icon that opens a file (12.5.6.15).
    File(FileAttachment),
    /// A comment or measurement that belongs to a running environment, such
    /// as an activated 3D model (12.5.6.24). Needs PDF 2.0.
    Projection {
        /// The area; it can be empty.
        rect: Rect,
        /// A form XObject that is shown, if any.
        form: Option<ObjectId>,
    },
    /// Graphics that are printed at a fixed size and position (12.5.6.22).
    Watermark {
        /// The area.
        rect: Rect,
        /// A form XObject.
        form: ObjectId,
        /// The position on paper.
        fixed_print: Option<FixedPrint>,
    },
    /// A mark outside of the trim box for production (12.5.6.20, 14.11.3).
    PrinterMark {
        /// The area.
        rect: Rect,
        /// A form XObject.
        form: ObjectId,
        /// The type of the mark, such as `ColorBar`.
        name: Option<String>,
        /// Other appearances of the mark, for example for other regions or
        /// production facilities, with their names. `form` is shown, under
        /// the name `Default`; production software can choose another one.
        alternatives: Vec<(String, ObjectId)>,
    },
    /// Content that is to be removed (12.5.6.23). This only marks it;
    /// [`Document::apply_redactions`](crate::Document::apply_redactions)
    /// removes it.
    Redaction {
        /// The areas.
        areas: Vec<Quad>,
        /// The colour, in `DeviceRGB`, of the areas after the removal.
        interior: Option<[f64; 3]>,
        /// The text after the removal.
        overlay: Option<Overlay>,
        /// A form XObject that is drawn after the removal instead of colour
        /// and text, with its origin at the lower left corner of the
        /// annotation rectangle (`RO`).
        form: Option<ObjectId>,
    },
    /// A region where media play, and which starts actions (12.5.6.18).
    Screen(ScreenAnnotation),
    /// A 3D model (12.5.6.25, 13.6.2).
    Artwork(Box<ArtworkAnnotation>),
    /// Rich media: sound, video and 3D models with scripts (13.7.2). Needs
    /// PDF 2.0.
    RichMedia(RichMediaAnnotation),
}

/// A window with the text of an annotation (12.5.6.14).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Popup {
    /// Where the window is.
    pub rect: Rect,
    /// Whether it is open at the beginning.
    pub open: bool,
}

/// How an annotation refers to another one on its page (Table 172).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reply {
    /// The other annotation.
    pub to: AnnotationId,
    /// Whether the two form a group instead of a discussion.
    pub group: bool,
}

/// An annotation to be added to a page. See the [module](self) for an
/// example.
#[derive(Debug, Clone, PartialEq)]
pub struct Annotation {
    /// The type.
    pub kind: AnnotationKind,
    /// `Contents`: the text, or a description of the annotation.
    pub contents: Option<String>,
    /// `T`: who added it.
    pub author: Option<String>,
    /// `Subj`: what it is about.
    pub subject: Option<String>,
    /// `NM`: a name that is unique on the page.
    pub name: Option<String>,
    /// `CreationDate`
    pub created: Option<PdfDate>,
    /// `M`: when it was last modified.
    pub modified: Option<PdfDate>,
    /// `C`: the colour of lines, of the icon, or, for text boxes, of the
    /// background.
    pub color: Option<DeviceColor>,
    /// The width of lines and borders.
    pub line_width: f64,
    /// The style of lines and borders. Only rectangles and text boxes can
    /// have styles other than solid and dashed.
    pub border_style: BorderStyle,
    /// The horizontal and vertical radius of the corners of a rectangle or
    /// text box, see [`AnnotationBorder::corners`].
    pub corners: Option<Point>,
    /// Own appearances instead of what Telchar draws, and those for
    /// interaction.
    pub appearances: Appearances,
    /// `Name`: the name of an own icon, see [`Annotation::with_own_icon`].
    pub icon_name: Option<String>,
    /// The blend mode. By default, highlights darken what is below them, and
    /// other annotations cover it.
    pub blend: Option<AnnotationBlend>,
    /// `CA`: the opacity from 0 to 1.
    pub opacity: f64,
    /// `Lang`: the language of the texts. Needs PDF 2.0.
    pub language: Option<String>,
    /// Whether it is printed.
    pub print: bool,
    /// Whether it is neither shown nor printed.
    pub hidden: bool,
    /// Whether users cannot move, change or delete it.
    pub locked: bool,
    /// A window for the text. Viewers also show the text without one.
    pub popup: Option<Popup>,
    /// The annotation that this one replies to.
    pub reply: Option<Reply>,
    /// `OC`: when it is visible (8.11.3.3).
    pub visibility: Option<OptionalContent>,
    /// `Measure`: the scale of a line, polygon or polyline (12.9), see
    /// [`Annotation::with_measure`].
    pub measure: Option<RectilinearMeasure>,
    /// `RC`: the contents with formats, see
    /// [`Annotation::with_rich_contents`].
    pub rich: Option<RichText>,
    /// Whether the annotation belongs to geographic data
    /// (`ExData` `MarkupGeo`, Table 173). Needs PDF 2.0.
    pub geographic: bool,
    /// The view of a 3D model that this is a comment on (`ExData`
    /// `Markup3D`), see [`Annotation::with_commented_view`].
    pub commented_view: Option<CommentedView>,
    /// The measurement in the space of a 3D model that this projection
    /// annotation is the comment of (`ExData` `3DM`), see
    /// [`Annotation::with_measurement`].
    pub measurement: Option<MeasurementId>,
}

const YELLOW: DeviceColor = DeviceColor::Rgb(1.0, 0.85, 0.2);
const RED: DeviceColor = DeviceColor::Rgb(0.85, 0.1, 0.1);

impl Annotation {
    /// An annotation of any kind.
    #[must_use]
    pub fn new(kind: AnnotationKind) -> Self {
        let color = match &kind {
            AnnotationKind::Note { .. } | AnnotationKind::Markup { markup: TextMarkup::Highlight, .. } => Some(YELLOW),
            AnnotationKind::FreeText(_)
            | AnnotationKind::State(_)
            | AnnotationKind::File(_)
            | AnnotationKind::Projection { .. }
            | AnnotationKind::Watermark { .. }
            | AnnotationKind::PrinterMark { .. }
            | AnnotationKind::Screen(_)
            | AnnotationKind::Artwork(_)
            | AnnotationKind::RichMedia(_) => None,
            _ => Some(RED),
        };
        let typewriter = matches!(&kind, AnnotationKind::FreeText(text) if text.typewriter);
        Self {
            kind,
            contents: None,
            author: None,
            subject: None,
            name: None,
            created: None,
            modified: None,
            color,
            line_width: if typewriter { 0.0 } else { 1.0 },
            border_style: BorderStyle::Solid,
            corners: None,
            appearances: Appearances::default(),
            icon_name: None,
            blend: None,
            opacity: 1.0,
            language: None,
            print: true,
            hidden: false,
            locked: false,
            popup: None,
            reply: None,
            visibility: None,
            measure: None,
            rich: None,
            geographic: false,
            commented_view: None,
            measurement: None,
        }
    }

    /// A note whose icon has its upper left corner at (x, y).
    #[must_use]
    pub fn note(x: f64, y: f64, icon: NoteIcon) -> Self {
        Self::new(AnnotationKind::Note { position: (x, y), icon, open: false })
    }

    /// What the author thinks of another annotation.
    #[must_use]
    pub fn state(state: AnnotationState, author: impl Into<String>, of: AnnotationId) -> Self {
        Self::new(AnnotationKind::State(state)).with_author(author).in_reply_to(of)
    }

    /// A text box.
    #[must_use]
    pub fn free_text(rect: Rect, style: TextStyle, text: impl Into<String>) -> Self {
        let kind = FreeText { rect, style, callout: None, cloud: None, typewriter: false };
        Self::new(AnnotationKind::FreeText(kind)).with_contents(text)
    }

    /// A line.
    #[must_use]
    pub fn line(start: Point, end: Point) -> Self {
        Self::new(AnnotationKind::Line(LineShape {
            start,
            end,
            endings: (LineEnding::None, LineEnding::None),
            interior: None,
            leaders: None,
            caption: None,
            dimension: false,
        }))
    }

    /// An arrow that points to `end`.
    #[must_use]
    pub fn arrow(start: Point, end: Point) -> Self {
        Self::new(AnnotationKind::Line(LineShape {
            start,
            end,
            endings: (LineEnding::None, LineEnding::OpenArrow),
            interior: None,
            leaders: None,
            caption: None,
            dimension: false,
        }))
    }

    /// A rectangle without fill.
    #[must_use]
    pub fn rectangle(rect: Rect) -> Self {
        Self::new(AnnotationKind::Rectangle { rect, interior: None, cloud: None })
    }

    /// An ellipse without fill.
    #[must_use]
    pub fn ellipse(rect: Rect) -> Self {
        Self::new(AnnotationKind::Ellipse { rect, interior: None, cloud: None })
    }

    /// A polygon without fill.
    #[must_use]
    pub fn polygon(vertices: impl Into<Vec<Point>>) -> Self {
        Self::new(AnnotationKind::Polygon { vertices: vertices.into(), interior: None, cloud: None })
    }

    /// Connected lines.
    #[must_use]
    pub fn poly_line(vertices: impl Into<Vec<Point>>) -> Self {
        let endings = (LineEnding::None, LineEnding::None);
        Self::new(AnnotationKind::PolyLine { vertices: vertices.into(), endings, interior: None })
    }

    /// A closed polygon with curves. Needs PDF 2.0.
    #[must_use]
    pub fn curved_polygon(path: CurvedPath) -> Self {
        Self::curve(CurveKind::Polygon, path)
    }

    /// A line with curves. Needs PDF 2.0.
    #[must_use]
    pub fn curved_line(path: CurvedPath) -> Self {
        Self::curve(CurveKind::PolyLine, path)
    }

    /// A freehand drawing of one curved line. Needs PDF 2.0.
    #[must_use]
    pub fn curved_ink(path: CurvedPath) -> Self {
        Self::curve(CurveKind::Ink, path)
    }

    fn curve(kind: CurveKind, path: CurvedPath) -> Self {
        let endings = (LineEnding::None, LineEnding::None);
        Self::new(AnnotationKind::Curve(CurvedShape { kind, path, endings, interior: None }))
    }

    /// A projection annotation without appearance, which belongs to a
    /// running environment. Needs PDF 2.0.
    #[must_use]
    pub fn projection(rect: Rect) -> Self {
        Self::new(AnnotationKind::Projection { rect, form: None })
    }

    /// Marked text in the given areas, usually one for each line.
    #[must_use]
    pub fn markup<Q: Into<Quad>>(markup: TextMarkup, areas: impl IntoIterator<Item = Q>) -> Self {
        Self::new(AnnotationKind::Markup { markup, quads: areas.into_iter().map(Into::into).collect() })
    }

    /// A caret.
    #[must_use]
    pub fn caret(rect: Rect) -> Self {
        Self::new(AnnotationKind::Caret { rect, paragraph: false })
    }

    /// A rubber stamp with the text of its name in capital letters.
    #[must_use]
    pub fn stamp(rect: Rect, name: StampName, font: FontId) -> Self {
        let mut text = String::new();
        for c in name.name().chars() {
            if c.is_uppercase() && !text.is_empty() && !text.ends_with(' ') {
                text.push(' ');
            }
            text.extend(c.to_uppercase());
        }
        Self::new(AnnotationKind::Stamp { rect, stamp: Stamp::Text { name, text, font } })
    }

    /// A freehand drawing.
    #[must_use]
    pub fn ink(lines: impl Into<Vec<Vec<Point>>>) -> Self {
        Self::new(AnnotationKind::Ink { lines: lines.into() })
    }

    /// A watermark that shows a form XObject.
    #[must_use]
    pub fn watermark(rect: Rect, form: ObjectId) -> Self {
        Self::new(AnnotationKind::Watermark { rect, form, fixed_print: None })
    }

    /// Marks areas whose content is to be removed by
    /// [`Document::apply_redactions`](crate::Document::apply_redactions).
    /// They will be black then.
    #[must_use]
    pub fn redaction<Q: Into<Quad>>(areas: impl IntoIterator<Item = Q>) -> Self {
        let areas = areas.into_iter().map(Into::into).collect();
        Self::new(AnnotationKind::Redaction { areas, interior: Some([0.0; 3]), overlay: None, form: None })
    }

    /// Sets the text with formats, and its plain text as contents. Text boxes
    /// show it, other annotations have it in their windows. The fonts of text
    /// boxes are chosen like those of [`TextField::rich`](crate::TextField::rich).
    #[must_use]
    pub fn with_rich_contents(mut self, text: RichText) -> Self {
        self.contents = Some(text.plain_text());
        self.rich = Some(text);
        self
    }

    /// Sets the text.
    #[must_use]
    pub fn with_contents(mut self, contents: impl Into<String>) -> Self {
        self.contents = Some(contents.into());
        self
    }

    /// Sets who added the annotation.
    #[must_use]
    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.author = Some(author.into());
        self
    }

    /// Sets the subject.
    #[must_use]
    pub fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// Sets the name, which shall be unique on the page.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the dates of creation and modification.
    #[must_use]
    pub fn with_date(mut self, date: PdfDate) -> Self {
        self.created = Some(date);
        self.modified = Some(date);
        self
    }

    /// Sets the colour; `None` draws no lines, or no background.
    #[must_use]
    pub fn with_color(mut self, color: impl Into<Option<DeviceColor>>) -> Self {
        self.color = color.into();
        self
    }

    /// Sets the width of lines and borders.
    #[must_use]
    pub fn with_line_width(mut self, width: f64) -> Self {
        self.line_width = width;
        self
    }

    /// Draws dashed lines.
    #[must_use]
    pub fn with_dash(mut self, dash: f64, gap: f64) -> Self {
        self.border_style = BorderStyle::Dashed(vec![dash, gap]);
        self
    }

    /// Sets the style of lines and borders.
    #[must_use]
    pub fn with_border_style(mut self, style: BorderStyle) -> Self {
        self.border_style = style;
        self
    }

    /// Makes the corners of a rectangle or text box round.
    #[must_use]
    pub fn with_corners(mut self, horizontal: f64, vertical: f64) -> Self {
        self.corners = Some((horizontal, vertical));
        self
    }

    /// Shows a form XObject instead of what Telchar draws.
    #[must_use]
    pub fn with_appearance(mut self, form: ObjectId) -> Self {
        self.appearances.normal = Some(form);
        self
    }

    /// Shows a form XObject while the cursor is above the annotation.
    #[must_use]
    pub fn with_rollover(mut self, form: ObjectId) -> Self {
        self.appearances.rollover = Some(form);
        self
    }

    /// Shows a form XObject while the mouse button is pressed.
    #[must_use]
    pub fn with_down(mut self, form: ObjectId) -> Self {
        self.appearances.down = Some(form);
        self
    }

    /// Gives a note or an attached file an icon of its own: a name, and a
    /// form XObject that draws it. The icon of a note has the size of the
    /// form.
    #[must_use]
    pub fn with_own_icon(mut self, name: impl Into<String>, form: ObjectId) -> Self {
        self.icon_name = Some(name.into());
        self.with_appearance(form)
    }

    /// Blends the annotation with the page. The appearance contains the
    /// blend mode, so that all viewers show it; see [`AnnotationBlend`].
    #[must_use]
    pub fn with_blend_mode(mut self, mode: BlendMode) -> Self {
        self.blend = Some(AnnotationBlend::Appearance(mode));
        self
    }

    /// Sets the opacity.
    #[must_use]
    pub fn with_opacity(mut self, opacity: f64) -> Self {
        self.opacity = opacity;
        self
    }

    /// Adds a window for the text.
    #[must_use]
    pub fn with_popup(mut self, rect: Rect, open: bool) -> Self {
        self.popup = Some(Popup { rect, open });
        self
    }

    /// Makes this a reply to another annotation of the same page.
    #[must_use]
    pub fn in_reply_to(mut self, to: AnnotationId) -> Self {
        self.reply = Some(Reply { to, group: false });
        self
    }

    /// Makes this a part of the group of another annotation of the same
    /// page, the primary one. Its text, author and dates are ignored then.
    #[must_use]
    pub fn grouped_with(mut self, primary: AnnotationId) -> Self {
        self.reply = Some(Reply { to: primary, group: true });
        self
    }
}
