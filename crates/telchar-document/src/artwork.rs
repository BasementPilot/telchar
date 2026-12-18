//! 3D artwork (ISO 32000-2 13.6): models in the formats U3D and PRC, the
//! annotations that show them, measurements in space, and comments on views.
//!
//! Telchar embeds models as they are; it does not read or make them. The
//! views are in [`crate::view3d`].
//!
//! ```
//! use telchar_document::{
//!     Annotation, Artwork3D, ArtworkAnnotation, Document, DocumentBuilder, FormBuilder, Matrix3D, PageBuilder,
//!     Projection3D, Rect, View3D,
//! };
//!
//! # fn main() -> Result<(), telchar_syntax::Error> {
//! # let model = b"U3D\0".to_vec();
//! let mut doc = DocumentBuilder::new();
//! let camera = Matrix3D::look_at([8.0, 6.0, -10.0], [0.0; 3], [0.0, 1.0, 0.0]).unwrap_or(Matrix3D::IDENTITY);
//! let view = View3D::new("From the front").with_camera(camera).with_projection(Projection3D::perspective(30.0));
//! let artwork = doc.add_artwork(&Artwork3D::u3d(model).with_view(view))?;
//!
//! // Shown until the model is activated, and by viewers without 3D.
//! let rect = Rect::new(50.0, 50.0, 250.0, 200.0);
//! let mut poster = FormBuilder::new(rect);
//! poster.content().rectangle(rect).stroke();
//! let poster = doc.add_form(poster)?;
//! let mut page = PageBuilder::new(Rect::from_size(300.0, 250.0));
//! let annotation = Annotation::artwork(ArtworkAnnotation::new(rect, poster, artwork)).with_contents("A model");
//! page.add_annotation(&mut doc, annotation)?;
//! doc.add_page(page)?;
//! let bytes = doc.finish()?;
//! assert_eq!(Document::open(&bytes)?.check(), []);
//! # Ok(())
//! # }
//! ```

use crate::action::ScriptId;
use crate::annotation::{Annotation, AnnotationId, AnnotationKind};
use crate::builder::DocumentBuilder;
use crate::color::ColorSpace;
use crate::geometry::{Rect, number, numbers};
use crate::geospatial::GeoMeasure3D;
use crate::media::{rgb, set, typed};
use crate::structure::err;
use crate::view3d::{Point3D, View3D, ViewContext, cross, length};
use std::collections::BTreeMap;
use telchar_file::md5::md5;
use telchar_syntax::{Dictionary, Object, ObjectId, PdfString, Result, encode_text_string};

/// The format of a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArtworkFormat {
    /// Universal 3D (ECMA-363).
    U3d,
    /// Product Representation Compact (ISO 14739-1), for PDF 2.0.
    Prc,
}

impl ArtworkFormat {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::U3d => "U3D",
            Self::Prc => "PRC",
        }
    }

    /// What files in this format begin with.
    pub(crate) fn signature(self) -> &'static [u8] {
        match self {
            Self::U3d => b"U3D\0",
            Self::Prc => b"PRC",
        }
    }
}

/// How keyframe animations are played (Table 313).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationStyle {
    /// Only by scripts.
    #[default]
    None,
    /// From the begin to the end.
    Linear,
    /// Back and forth.
    Oscillating,
}

impl AnimationStyle {
    pub(crate) const NAMES: [&'static str; 3] = ["None", "Linear", "Oscillating"];
}

/// How an animation is played (Tables 312 and 337).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Animation {
    /// `Subtype`
    pub style: AnimationStyle,
    /// `PC` and `PlayCount`: how often; `None` for ever.
    pub count: Option<u32>,
    /// `TM` and `Speed`: the speed; 1 for that of the artwork.
    pub speed: f64,
}

impl Animation {
    /// Plays an animation for ever in its own speed.
    #[must_use]
    pub fn new(style: AnimationStyle) -> Self {
        Self { style, count: None, speed: 1.0 }
    }

    pub(crate) fn to_dictionary(self, [name, count, speed]: [&'static str; 3]) -> Result<Dictionary> {
        if !self.speed.is_finite() || self.speed <= 0.0 {
            return Err(err("the speed of an animation shall be positive (Tables 312 and 337)"));
        }
        let mut d = typed(name).with("Subtype", Object::name(AnimationStyle::NAMES[self.style as usize]));
        d.set(count, self.count.map_or(Object::Integer(-1), Object::from));
        if self.speed != 1.0 {
            d.set(speed, number(self.speed));
        }
        Ok(d)
    }
}

/// A model with its views (Table 311).
#[derive(Debug, Clone, PartialEq)]
pub struct Artwork3D {
    /// `Subtype`
    pub format: ArtworkFormat,
    /// The file. Telchar only checks its first bytes.
    pub data: Vec<u8>,
    /// `VA`: the views, in the order of menus.
    pub views: Vec<View3D>,
    /// `DV`: the index of the view that is shown first; that of the artwork
    /// without views, and the first one without an index.
    pub default_view: Option<usize>,
    /// `OnInstantiate`: a program that runs when the model is loaded, from
    /// [`DocumentBuilder::add_script_stream`].
    pub script: Option<ScriptId>,
    /// `AN`: how animations are played; not at all without one.
    pub animation: Option<Animation>,
    /// `ColorSpace`: that of the colours in the model, an RGB colour space
    /// (PDF 2.0).
    pub color_space: Option<ColorSpace>,
}

impl Artwork3D {
    /// A model from a file in this format.
    #[must_use]
    pub fn new(format: ArtworkFormat, data: impl Into<Vec<u8>>) -> Self {
        Self {
            format,
            data: data.into(),
            views: Vec::new(),
            default_view: None,
            script: None,
            animation: None,
            color_space: None,
        }
    }

    /// A model from a U3D file.
    #[must_use]
    pub fn u3d(data: impl Into<Vec<u8>>) -> Self {
        Self::new(ArtworkFormat::U3d, data)
    }

    /// A model from a PRC file.
    #[must_use]
    pub fn prc(data: impl Into<Vec<u8>>) -> Self {
        Self::new(ArtworkFormat::Prc, data)
    }

    /// Adds a view.
    #[must_use]
    pub fn with_view(mut self, view: View3D) -> Self {
        self.views.push(view);
        self
    }

    /// Sets how animations are played.
    #[must_use]
    pub fn with_animation(mut self, animation: Animation) -> Self {
        self.animation = Some(animation);
        self
    }
}

/// A model that was added with [`DocumentBuilder::add_artwork`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ArtworkId(pub(crate) ObjectId);

/// A model that several annotations share, so that a change in one of them
/// is visible in all (13.6.3.3). See [`DocumentBuilder::share_artwork`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SharedArtworkId(pub(crate) ObjectId);

/// A measurement that was added with [`DocumentBuilder::add_measurement`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MeasurementId(pub(crate) ObjectId);

/// The views that an annotation can show, with their names for actions.
pub(crate) type ViewList = Vec<(ObjectId, String)>;

/// A model in the document.
#[derive(Debug)]
struct Entry {
    views: ViewList,
    checksum: [u8; 16],
}

/// What the builder knows about 3D artwork.
#[derive(Debug, Default)]
pub(crate) struct ArtworkState {
    artworks: BTreeMap<ArtworkId, Entry>,
    shared: BTreeMap<SharedArtworkId, ArtworkId>,
    /// The artwork of 3D annotations.
    annotations: BTreeMap<ObjectId, ArtworkId>,
    /// The measurements, and their projection annotations.
    pub(crate) measurements: BTreeMap<ObjectId, Option<ObjectId>>,
}

impl ArtworkState {
    /// The views of each 3D annotation.
    pub(crate) fn views(&self) -> impl Iterator<Item = (ObjectId, &ViewList)> {
        self.annotations.iter().filter_map(|(id, artwork)| Some((*id, &self.artworks.get(artwork)?.views)))
    }
}

/// Where the artwork of an annotation comes from (`3DD`, Table 309).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtworkSource {
    /// The annotation has its own state of the model.
    Own(ArtworkId),
    /// It shares the state with other annotations.
    Shared(SharedArtworkId),
}

impl From<ArtworkId> for ArtworkSource {
    fn from(id: ArtworkId) -> Self {
        Self::Own(id)
    }
}

impl From<SharedArtworkId> for ArtworkSource {
    fn from(id: SharedArtworkId) -> Self {
        Self::Shared(id)
    }
}

/// When 3D artwork or rich media are activated (Tables 310 and 335).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivateWhen {
    /// When a user or script does it.
    #[default]
    Explicit,
    /// When the page is opened.
    PageOpen,
    /// When a part of the page becomes visible.
    PageVisible,
}

impl ActivateWhen {
    pub(crate) fn name(self) -> Object {
        Object::name(match self {
            Self::Explicit => "XA",
            Self::PageOpen => "PO",
            Self::PageVisible => "PV",
        })
    }
}

/// When 3D artwork or rich media are deactivated (Tables 310 and 336).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeactivateWhen {
    /// When a user or script does it.
    Explicit,
    /// When the page is closed.
    PageClose,
    /// When the page becomes invisible.
    PageInvisible,
}

impl DeactivateWhen {
    pub(crate) fn name(self) -> Object {
        Object::name(match self {
            Self::Explicit => "XD",
            Self::PageClose => "PC",
            Self::PageInvisible => "PI",
        })
    }
}

/// The state of a model (13.6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtworkStatus {
    /// Not loaded.
    Uninstantiated,
    /// Loaded, but scripts do not animate it.
    Instantiated,
    /// Loaded and animated.
    Live,
}

impl ArtworkStatus {
    fn name(self) -> Object {
        Object::name(match self {
            Self::Uninstantiated => "U",
            Self::Instantiated => "I",
            Self::Live => "L",
        })
    }
}

/// The least, the greatest and the initial size of a window, in units of the
/// page (Table 339).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowExtent {
    /// `Default`
    pub initial: f64,
    /// `Min`
    pub least: f64,
    /// `Max`
    pub greatest: f64,
}

impl WindowExtent {
    fn to_dictionary(self) -> Result<Dictionary> {
        let valid = [self.initial, self.least, self.greatest].iter().all(|v| v.is_finite() && *v > 0.0);
        if !valid || self.least > self.initial || self.initial > self.greatest {
            return Err(err("the size of a window shall be between the least and the greatest one (Table 339)"));
        }
        Ok(Dictionary::new()
            .with("Default", number(self.initial))
            .with("Max", number(self.greatest))
            .with("Min", number(self.least)))
    }
}

/// The edge of the page to which the distance of a window refers (Table 340).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAlignment {
    /// The left edge, or the top.
    Near,
    /// The middle.
    Center,
    /// The right edge, or the bottom.
    Far,
}

impl WindowAlignment {
    pub(crate) const NAMES: [&'static str; 3] = ["Near", "Center", "Far"];
}

/// A window of its own for 3D artwork and rich media (Tables 339 and 340).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PresentationWindow {
    /// `Width`
    pub width: WindowExtent,
    /// `Height`
    pub height: WindowExtent,
    /// `HAlign` and `HOffset`: the horizontal place.
    pub horizontal: (WindowAlignment, f64),
    /// `VAlign` and `VOffset`: the vertical place.
    pub vertical: (WindowAlignment, f64),
}

impl Default for PresentationWindow {
    /// The default of the standard, in the upper right corner.
    fn default() -> Self {
        Self {
            width: WindowExtent { initial: 288.0, least: 72.0, greatest: 576.0 },
            height: WindowExtent { initial: 216.0, least: 72.0, greatest: 432.0 },
            horizontal: (WindowAlignment::Far, 18.0),
            vertical: (WindowAlignment::Near, 18.0),
        }
    }
}

impl PresentationWindow {
    fn to_dictionary(self) -> Result<Dictionary> {
        if !self.horizontal.1.is_finite() || !self.vertical.1.is_finite() {
            return Err(err("the place of a window shall be finite (Table 340)"));
        }
        let name = |alignment: WindowAlignment| Object::name(WindowAlignment::NAMES[alignment as usize]);
        let position = typed("RichMediaPosition")
            .with("HAlign", name(self.horizontal.0))
            .with("VAlign", name(self.vertical.0))
            .with("HOffset", number(self.horizontal.1))
            .with("VOffset", number(self.vertical.1));
        Ok(typed("RichMediaWindow")
            .with("Width", self.width.to_dictionary()?)
            .with("Height", self.height.to_dictionary()?)
            .with("Position", position))
    }
}

/// How 3D artwork and rich media are shown while they are active (Tables 310
/// and 338). `None` leaves the choice to the viewer, or to the default of the
/// standard.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ActivePresentation {
    /// `Style` and `Window`: a window of its own, instead of the area of the
    /// annotation (PDF 2.0).
    pub window: Option<PresentationWindow>,
    /// `Transparent`: whether the page is visible behind it (PDF 2.0).
    pub transparent: bool,
    /// `TB` and `Toolbar`: whether a toolbar is shown.
    pub toolbar: Option<bool>,
    /// `NP` and `NavigationPane`: whether the parts of the model are listed.
    pub navigation_pane: Option<bool>,
}

impl ActivePresentation {
    /// `Style`, `Window` and `Transparent`, which are the same in both
    /// dictionaries.
    pub(crate) fn write_window(&self, d: &mut Dictionary) -> Result<()> {
        if let Some(window) = self.window {
            d.set("Style", Object::name("Windowed"));
            d.set("Window", window.to_dictionary()?);
        }
        if self.transparent {
            d.set("Transparent", true);
        }
        Ok(())
    }
}

/// When a model is active (Table 310).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArtworkActivation {
    /// `A`
    pub activate: ActivateWhen,
    /// `AIS`: the state after that, instantiated or live.
    pub active_state: ArtworkStatus,
    /// `D`
    pub deactivate: DeactivateWhen,
    /// `DIS`: the state after that.
    pub inactive_state: ArtworkStatus,
    /// How it is shown.
    pub presentation: ActivePresentation,
}

impl Default for ArtworkActivation {
    fn default() -> Self {
        Self {
            activate: ActivateWhen::Explicit,
            active_state: ArtworkStatus::Live,
            deactivate: DeactivateWhen::PageInvisible,
            inactive_state: ArtworkStatus::Uninstantiated,
            presentation: ActivePresentation::default(),
        }
    }
}

impl ArtworkActivation {
    fn to_dictionary(self, doc: &DocumentBuilder) -> Result<Dictionary> {
        if self.active_state == ArtworkStatus::Uninstantiated {
            return Err(err("active artwork is instantiated or live (AIS, Table 310)"));
        }
        let p = &self.presentation;
        if p.window.is_some() || p.transparent {
            doc.require_version(2, 0, "a window for 3D artwork (Style and Transparent, Table 310)")?;
        }
        if p.toolbar.is_some() || p.navigation_pane.is_some() {
            doc.require_version(1, 7, "a toolbar for 3D artwork (TB and NP, Table 310)")?;
        }
        let mut d = Dictionary::new()
            .with("A", self.activate.name())
            .with("AIS", self.active_state.name())
            .with("D", self.deactivate.name())
            .with("DIS", self.inactive_state.name());
        set(&mut d, "TB", p.toolbar);
        set(&mut d, "NP", p.navigation_pane);
        p.write_window(&mut d)?;
        Ok(d)
    }
}

/// A unit and its relation to others (Table 325): `m` and `n` of the
/// equation below.
#[derive(Debug, Clone, PartialEq)]
pub struct UnitScale {
    /// The label, such as `mm`.
    pub label: String,
    /// `TSm`, `USm` or `DSm`
    pub m: f64,
    /// `TSn`, `USn` or `DSn`
    pub n: f64,
}

impl UnitScale {
    /// A unit with the scale 1.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self::scaled(label, 1.0, 1.0)
    }

    /// A unit with a scale.
    #[must_use]
    pub fn scaled(label: impl Into<String>, m: f64, n: f64) -> Self {
        Self { label: label.into(), m, n }
    }
}

/// The units of a model (Table 325, PDF 2.0).
///
/// A distance X in the coordinates of the model is displayed as Y = m / n · X.
/// The scales of the display unit are multiplied by those of the others.
/// (13.6.7.2 also says in words that `m` units of the model are `n` real
/// ones, which would be the reverse. Telchar follows the equation.)
///
/// ```
/// use telchar_document::{UnitScale, Units3D};
///
/// // A model in inches, displayed in millimetres.
/// let units = Units3D { display: Some(UnitScale::scaled("mm", 25.4, 1.0)), ..Units3D::new(UnitScale::new("in")) };
/// assert_eq!(units.display(2.0), (50.8, "mm"));
/// ```
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Units3D {
    /// `TU`, `TSm` and `TSn`: the unit of the model when it was created.
    pub creation: Option<UnitScale>,
    /// `UU`, `USm` and `USn`: the unit that a user set later.
    pub user: Option<UnitScale>,
    /// `DU`, `DSm` and `DSn`: the unit for display.
    pub display: Option<UnitScale>,
}

impl Units3D {
    /// The unit of a model.
    #[must_use]
    pub fn new(creation: UnitScale) -> Self {
        Self { creation: Some(creation), user: None, display: None }
    }

    /// The value and unit that a viewer displays for a distance in the
    /// coordinates of the model.
    #[must_use]
    pub fn display(&self, distance: f64) -> (f64, &str) {
        let (mut m, mut n, mut label) = (1.0, 1.0, "Model Units");
        for unit in [&self.creation, &self.user].into_iter().flatten() {
            (m, n, label) = (unit.m, unit.n, &unit.label);
        }
        if let Some(unit) = &self.display {
            (m, n, label) = (m * unit.m, n * unit.n, &unit.label);
        }
        (m / n * distance, label)
    }

    fn to_dictionary(&self) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        for (unit, [label, m, n]) in [
            (&self.creation, ["TU", "TSm", "TSn"]),
            (&self.user, ["UU", "USm", "USn"]),
            (&self.display, ["DU", "DSm", "DSn"]),
        ] {
            let Some(unit) = unit else { continue };
            if !(unit.m.is_finite() && unit.n.is_finite() && unit.m > 0.0 && unit.n > 0.0) || unit.label.is_empty() {
                return Err(err(format!("a 3D unit needs a label and positive scales ({label}, Table 325)")));
            }
            d.set(label, encode_text_string(&unit.label));
            d.set(m, number(unit.m));
            d.set(n, number(unit.n));
        }
        Ok(d)
    }
}

/// Shows a model on a page (12.5.6.25 and 13.6.2).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtworkAnnotation {
    /// The area.
    pub rect: Rect,
    /// A form XObject that is shown before the model is activated, and by
    /// viewers that cannot show it.
    pub form: ObjectId,
    /// `3DD`: the model.
    pub artwork: ArtworkSource,
    /// `3DV`: the index of the first view; that of the artwork without one.
    pub view: Option<usize>,
    /// `3DA`: when the model is active.
    pub activation: Option<ArtworkActivation>,
    /// `3DI`: whether users can move the model. Otherwise only scripts do.
    pub interactive: bool,
    /// `3DB`: the area of the model on the page, inside of `rect`.
    pub view_box: Option<Rect>,
    /// `3DU`: the units of the model (PDF 2.0).
    pub units: Option<Units3D>,
    /// `GEO`: where on the earth the model is (PDF 2.0).
    pub position: Option<GeoMeasure3D>,
}

impl ArtworkAnnotation {
    /// Shows a model. The form is shown before it is activated.
    #[must_use]
    pub fn new(rect: Rect, form: ObjectId, artwork: impl Into<ArtworkSource>) -> Self {
        Self {
            rect,
            form,
            artwork: artwork.into(),
            view: None,
            activation: None,
            interactive: true,
            view_box: None,
            units: None,
            position: None,
        }
    }

    /// Sets the first view.
    #[must_use]
    pub fn with_view(mut self, index: usize) -> Self {
        self.view = Some(index);
        self
    }

    /// Sets when the model is active.
    #[must_use]
    pub fn with_activation(mut self, activation: ArtworkActivation) -> Self {
        self.activation = Some(activation);
        self
    }

    /// The entries of Table 309.
    pub(crate) fn entries(&self, doc: &mut DocumentBuilder, id: ObjectId) -> Result<Dictionary> {
        doc.require_version(1, 6, "a 3D annotation (13.6.2)")?;
        let (artwork, object) = match self.artwork {
            ArtworkSource::Own(artwork) => (artwork, artwork.0),
            ArtworkSource::Shared(shared) => {
                let artwork = doc.artwork.shared.get(&shared);
                (*artwork.ok_or_else(|| err("the shared artwork is not in this document"))?, shared.0)
            }
        };
        let Some(entry) = doc.artwork.artworks.get(&artwork) else {
            return Err(err("the 3D artwork was not added to this document"));
        };
        let mut d = Dictionary::new().with("Subtype", Object::name("3D")).with("3DD", object);
        if let Some(view) = self.view {
            if view >= entry.views.len() {
                return Err(err(format!("the 3D artwork has no view {view} (3DV, Table 309)")));
            }
            d.set("3DV", view);
        }
        set(&mut d, "3DA", self.activation.map(|a| a.to_dictionary(doc)).transpose()?);
        if !self.interactive {
            d.set("3DI", false);
        }
        if let Some(view_box) = self.view_box {
            let r = self.rect;
            crate::annotation_writer::check_rect(view_box)?;
            let inside =
                view_box.llx >= r.llx && view_box.lly >= r.lly && view_box.urx <= r.urx && view_box.ury <= r.ury;
            if !inside {
                return Err(err("the 3D view box shall be in the rectangle of the annotation (3DB, Table 309)"));
            }
            // Relative to the centre of the annotation.
            let (x, y) = (f64::midpoint(r.llx, r.urx), f64::midpoint(r.lly, r.ury));
            d.set("3DB", numbers(&[view_box.llx - x, view_box.lly - y, view_box.urx - x, view_box.ury - y]));
        }
        if let Some(units) = &self.units {
            doc.require_version(2, 0, "the units of 3D artwork (3DU, Table 309)")?;
            d.set("3DU", units.to_dictionary()?);
        }
        if let Some(position) = &self.position {
            doc.require_version(2, 0, "the position of 3D artwork on the earth (GEO, Table 309)")?;
            d.set("GEO", position.to_dictionary()?);
        }
        doc.artwork.annotations.insert(id, artwork);
        Ok(d)
    }
}

/// What a measurement of a model measures (13.6.7.3). All points are in world
/// coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MeasurementKind {
    /// The distance between two points (`LD3`, Table 327).
    Linear {
        /// `AP`: the normal of the plane on which the measurement is drawn.
        plane: Point3D,
        /// `A1` and `A2`: the points.
        points: [Point3D; 2],
    },
    /// The distance between two parallel lines, or of a point from a line
    /// (`PD3`, Table 328).
    Perpendicular {
        /// `AP`: the normal of the plane on which the measurement is drawn.
        plane: Point3D,
        /// `A1` and `A2`: points on the lines.
        points: [Point3D; 2],
        /// `D1`: the direction of the lines.
        direction: Point3D,
    },
    /// The angle between two lines (`AD3`, Table 329).
    Angular {
        /// `AP`: the normal of the plane on which the measurement is drawn.
        plane: Point3D,
        /// `A1` and `A2`: points on the lines.
        points: [Point3D; 2],
        /// `D1` and `D2`: the directions of the lines.
        directions: [Point3D; 2],
        /// `TX`: the direction of the text.
        text_direction: Point3D,
        /// `DR`: whether the value is in degrees, not in radians.
        degrees: bool,
    },
    /// The radius or diameter of a circle or arc (`RD3`, Table 330).
    Radial {
        /// `AP`: the normal of the plane on which the measurement is drawn.
        plane: Point3D,
        /// `A1`: the centre.
        center: Point3D,
        /// `A2`: a point on the circle.
        point: Point3D,
        /// `A3` and `A4`: the ends of an arc.
        arc: Option<[Point3D; 2]>,
        /// `TX`: the direction of the text.
        text_direction: Point3D,
        /// `R`: whether the value is the diameter, not the radius.
        diameter: bool,
        /// `SC`: whether the circle is drawn.
        show_circle: bool,
        /// `EL`: the length of the line next to the text, in points; 60
        /// without one.
        extension: Option<f64>,
    },
    /// A text that belongs to a point (`3DC`, Table 331).
    Note {
        /// `A1`: the point.
        point: Point3D,
        /// `TB`: the columns and rows of the text box.
        size: Option<(u32, u32)>,
    },
}

/// A measurement in the space of a model (13.6.7.3, PDF 2.0).
#[derive(Debug, Clone, PartialEq)]
pub struct Measurement3D {
    /// What is measured.
    pub kind: MeasurementKind,
    /// `V`: the value, which Telchar does not compute. Not for notes.
    pub value: f64,
    /// `U`: the unit. Not for angles and notes.
    pub unit: String,
    /// `TP`: where the text is, in world coordinates.
    pub text_position: Point3D,
    /// `TY`: which direction is upwards for the text. Not for notes.
    pub text_up: Point3D,
    /// `TRL`: the name for users.
    pub name: Option<String>,
    /// `UT`: the text after the value, or that of a note.
    pub text: Option<String>,
    /// `N1` and `N2`: the nodes to which the points belong. The measurement is
    /// only shown if these are visible.
    pub nodes: [Option<String>; 2],
    /// `TS`: the size of the text in points; 12 without one.
    pub text_size: Option<f64>,
    /// `C`: the colour in `DeviceRGB`; white without one. Acrobat Reader
    /// always uses white, which needs a background that is not light.
    pub color: Option<[f64; 3]>,
    /// `P`: the number of decimals; 3 without one.
    pub decimals: Option<u32>,
}

impl Measurement3D {
    /// A measurement with a value and its unit. The text is at a position,
    /// and `up` is upwards for it.
    #[must_use]
    pub fn new(kind: MeasurementKind, value: f64, unit: impl Into<String>, position: Point3D, up: Point3D) -> Self {
        Self {
            kind,
            value,
            unit: unit.into(),
            text_position: position,
            text_up: up,
            name: None,
            text: None,
            nodes: [None, None],
            text_size: None,
            color: None,
            decimals: None,
        }
    }

    /// A text at a position, with a line to a point of the model.
    #[must_use]
    pub fn note(text: impl Into<String>, point: Point3D, position: Point3D) -> Self {
        let kind = MeasurementKind::Note { point, size: None };
        Self { text: Some(text.into()), ..Self::new(kind, 0.0, "", position, [0.0, 1.0, 0.0]) }
    }

    /// Sets the name for users.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    fn to_dictionary(&self) -> Result<Dictionary> {
        let point = |p: Point3D| {
            if p.iter().all(|v| v.is_finite()) {
                Ok(numbers(&p))
            } else {
                Err(err("the points of a 3D measurement shall be finite (13.6.7.3)"))
            }
        };
        let direction = |p: Point3D| {
            if length(p) > 0.0 { point(p) } else { Err(err("a direction of a 3D measurement is missing (13.6.7.3)")) }
        };
        let mut d = typed("3DMeasure").with("TP", point(self.text_position)?);
        let subtype = match &self.kind {
            MeasurementKind::Linear { plane, points: [a, b] } => {
                d = d.with("AP", direction(*plane)?).with("A1", point(*a)?).with("A2", point(*b)?);
                "LD3"
            }
            MeasurementKind::Perpendicular { plane, points: [a, b], direction: line } => {
                d = d.with("AP", direction(*plane)?).with("A1", point(*a)?).with("A2", point(*b)?);
                d.set("D1", direction(*line)?);
                "PD3"
            }
            MeasurementKind::Angular { plane, points: [a, b], directions: [c, e], text_direction, degrees } => {
                if length(cross(*c, *e)) <= 1e-9 * length(*c) * length(*e) {
                    return Err(err("the angle between parallel directions cannot be shown (13.6.7.3.4)"));
                }
                d = d.with("AP", direction(*plane)?).with("A1", point(*a)?).with("A2", point(*b)?);
                d = d.with("D1", direction(*c)?).with("D2", direction(*e)?).with("TX", direction(*text_direction)?);
                d.set("DR", *degrees);
                "AD3"
            }
            MeasurementKind::Radial {
                plane,
                center,
                point: on_circle,
                arc,
                text_direction,
                diameter,
                show_circle,
                extension,
            } => {
                d = d.with("AP", direction(*plane)?).with("A1", point(*center)?).with("A2", point(*on_circle)?);
                d.set("TX", direction(*text_direction)?);
                if let Some([start, end]) = arc {
                    d = d.with("A3", point(*start)?).with("A4", point(*end)?);
                }
                d = d.with("R", !diameter).with("SC", *show_circle);
                if let Some(extension) = extension {
                    if !extension.is_finite() || *extension < 0.0 {
                        return Err(err("the length of the line next to a text shall not be negative (EL, Table 330)"));
                    }
                    d.set("EL", number(*extension));
                }
                "RD3"
            }
            MeasurementKind::Note { point: anchor, size } => {
                d.set("A1", point(*anchor)?);
                if let Some((columns, rows)) = size {
                    d.set("TB", Object::Array(vec![(*columns).into(), (*rows).into()]));
                }
                "3DC"
            }
        };
        d.set("Subtype", Object::name(subtype));
        let is_note = matches!(self.kind, MeasurementKind::Note { .. });
        if !is_note {
            if !self.value.is_finite() {
                return Err(err("the value of a 3D measurement shall be finite (V, 13.6.7.3)"));
            }
            d.set("V", number(self.value));
            d.set("TY", direction(self.text_up)?);
            if !matches!(self.kind, MeasurementKind::Angular { .. }) {
                d.set("U", encode_text_string(&self.unit));
            }
            set(&mut d, "P", self.decimals);
        } else if self.decimals.is_some() {
            return Err(err("a 3D note has no decimals (Table 331)"));
        }
        set(&mut d, "TRL", self.name.as_deref().map(encode_text_string));
        set(&mut d, "UT", self.text.as_deref().map(encode_text_string));
        for (key, node) in ["N1", "N2"].into_iter().zip(&self.nodes) {
            let Some(node) = node else { continue };
            let used = match self.kind {
                MeasurementKind::Radial { .. } => key == "N2",
                MeasurementKind::Note { .. } => key == "N1",
                _ => true,
            };
            if !used {
                return Err(err(format!("this type of 3D measurement has no entry {key} (Tables 330 and 331)")));
            }
            d.set(key, encode_text_string(node));
        }
        if let Some(size) = self.text_size {
            if !size.is_finite() || size <= 0.0 {
                return Err(err("the size of the text of a 3D measurement shall be positive (TS, 13.6.7.3)"));
            }
            d.set("TS", number(size));
        }
        set(&mut d, "C", self.color.map(rgb).transpose()?);
        Ok(d)
    }
}

/// The view of a model to which a comment belongs (13.6.6). Viewers only show
/// the comment while this view is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommentedView {
    /// The 3D annotation, a new one or one of an existing document.
    pub annotation: AnnotationId,
    /// The index of the view.
    pub view: usize,
}

/// The external data of a comment on a view (Table 324).
/// Whether an annotation is a comment on a 3D view (13.6.6).
///
/// Such comments are last in `Annots`: Acrobat Reader crashes when it opens
/// a page on which another markup annotation comes after one of them.
pub(crate) fn is_view_comment(file: Option<&telchar_file::PdfFile<'_>>, annotation: &Dictionary) -> bool {
    let Some(mut data) = annotation.get("ExData").cloned() else { return false };
    if let Some(file) = file {
        data = file.resolve(&data).unwrap_or(Object::Null);
    }
    data.as_dictionary().and_then(|d| d.get_name("Subtype")).is_some_and(|s| *s == "Markup3D")
}

pub(crate) fn markup_data(annotation: ObjectId, view: ObjectId, checksum: [u8; 16]) -> Dictionary {
    typed("ExData")
        .with("Subtype", Object::name("Markup3D"))
        .with("3DA", annotation)
        .with("3DV", view)
        .with("MD5", PdfString::hex(checksum.to_vec()))
}

impl Annotation {
    /// Shows a model.
    #[must_use]
    pub fn artwork(artwork: ArtworkAnnotation) -> Self {
        Self::new(AnnotationKind::Artwork(Box::new(artwork)))
    }

    /// States that this is a comment on a view of a model (PDF 1.7).
    ///
    /// Telchar writes such comments after all other annotations of the page,
    /// because Acrobat Reader crashes if other markup follows them.
    #[must_use]
    pub fn with_commented_view(mut self, annotation: AnnotationId, view: usize) -> Self {
        self.commented_view = Some(CommentedView { annotation, view });
        self
    }

    /// States that a projection annotation is the comment of a measurement in
    /// space (13.6.7.4).
    ///
    /// Viewers draw the measurement itself. The rectangle of the annotation
    /// should be empty: Acrobat Reader hangs if it covers the active model.
    #[must_use]
    pub fn with_measurement(mut self, measurement: MeasurementId) -> Self {
        self.measurement = Some(measurement);
        self
    }
}

impl DocumentBuilder {
    /// Adds a model, for one or several annotations.
    pub fn add_artwork(&mut self, artwork: &Artwork3D) -> Result<ArtworkId> {
        let format = artwork.format;
        match format {
            ArtworkFormat::U3d => self.require_version(1, 6, "3D artwork (13.6)")?,
            ArtworkFormat::Prc => self.require_version(2, 0, "3D artwork in the format PRC (Table 311)")?,
        }
        if !artwork.data.starts_with(format.signature()) {
            return Err(err(format!("the 3D artwork is not a file in the format {}", format.name())));
        }
        let mut d = typed("3D").with("Subtype", Object::name(format.name()));
        for (i, view) in artwork.views.iter().enumerate() {
            if artwork.views[..i].iter().any(|v| v.reference() == view.reference()) {
                return Err(err(format!("two 3D views have the name '{}' (IN, Table 315)", view.reference())));
            }
        }
        let context = ViewContext { doc: self, instances: None, is_prc: format == ArtworkFormat::Prc };
        let views = artwork.views.iter().map(|v| v.to_dictionary(&context)).collect::<Result<Vec<_>>>()?;
        // The first view is the default, but Acrobat Reader only shows it
        // when the model is activated if it is named.
        if let Some(index) = artwork.default_view.or((!views.is_empty()).then_some(0)) {
            if index >= views.len() {
                return Err(err(format!("the 3D artwork has no view {index} (DV, Table 311)")));
            }
            d.set("DV", index);
        }
        if let Some(script) = artwork.script {
            if !self.view.script_streams.contains(&script) {
                return Err(err("the script of 3D artwork was not added to this document"));
            }
            d.set("OnInstantiate", script.0);
        }
        let keys = ["3DAnimationStyle", "PC", "TM"];
        set(&mut d, "AN", artwork.animation.map(|a| a.to_dictionary(keys)).transpose()?);
        if let Some(space) = &artwork.color_space {
            self.require_version(2, 0, "the colour space of 3D artwork (ColorSpace, Table 311)")?;
            let is_rgb = match space {
                ColorSpace::DeviceRgb | ColorSpace::CalRgb { .. } => true,
                ColorSpace::IccBased(profile) => profile.color_space() == crate::icc::IccColorSpace::Rgb,
                _ => false,
            };
            if !is_rgb {
                return Err(err(
                    "the colour space of 3D artwork shall be DeviceRGB, CalRGB or an RGB profile (Table 311)",
                ));
            }
            let space = self.color_space_object(space)?;
            d.set("ColorSpace", space);
        }
        let names = artwork.views.iter().map(|v| v.reference().to_owned());
        let views: ViewList = views.into_iter().map(|v| self.add_object(v)).zip(names).collect();
        if !views.is_empty() {
            d.set("VA", Object::Array(views.iter().map(|(id, _)| (*id).into()).collect()));
        }
        let id = ArtworkId(self.add_stream(d, &artwork.data));
        self.artwork.artworks.insert(id, Entry { views, checksum: md5(&artwork.data) });
        Ok(id)
    }

    /// Makes a model that several annotations share. If users change it in one
    /// of them, for example by moving a part, it changes in all.
    pub fn share_artwork(&mut self, artwork: ArtworkId) -> Result<SharedArtworkId> {
        if !self.artwork.artworks.contains_key(&artwork) {
            return Err(err("the 3D artwork was not added to this document"));
        }
        let id = SharedArtworkId(self.add_object(typed("3DRef").with("3DD", artwork.0)));
        self.artwork.shared.insert(id, artwork);
        Ok(id)
    }

    /// Adds a measurement for [`View3D::measurements`].
    pub fn add_measurement(&mut self, measurement: &Measurement3D) -> Result<MeasurementId> {
        self.require_version(2, 0, "a 3D measurement (13.6.7.3)")?;
        let id = self.add_object(measurement.to_dictionary()?);
        self.artwork.measurements.insert(id, None);
        Ok(MeasurementId(id))
    }

    /// `ExData` for a comment on a view of a new annotation.
    pub(crate) fn commented_view(&self, comment: CommentedView) -> Result<Dictionary> {
        self.require_version(1, 7, "a comment on 3D artwork (13.6.6)")?;
        let id = comment.annotation.object;
        let artwork = (!comment.annotation.existing).then(|| self.artwork.annotations.get(&id)).flatten();
        let Some(entry) = artwork.and_then(|a| self.artwork.artworks.get(a)) else {
            return Err(err("the comment is not about a 3D annotation of this document (3DA, Table 324)"));
        };
        let Some((view, _)) = entry.views.get(comment.view) else {
            return Err(err(format!("the 3D artwork has no view {} (3DV, Table 324)", comment.view)));
        };
        Ok(markup_data(id, *view, entry.checksum))
    }

    /// `ExData` for the projection annotation of a measurement, which then
    /// refers to the annotation.
    pub(crate) fn measurement_comment(&mut self, id: MeasurementId, annotation: ObjectId) -> Result<Dictionary> {
        match self.artwork.measurements.get_mut(&id.0) {
            None => return Err(err("the 3D measurement was not added to this document")),
            Some(Some(_)) => return Err(err("the 3D measurement already has a projection annotation (13.6.7.4)")),
            Some(comment) => *comment = Some(annotation),
        }
        self.object_dictionary(id.0)?.set("S", annotation);
        Ok(typed("ExData").with("Subtype", Object::name("3DM")).with("M3DREF", id.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_follow_the_algorithm_of_the_standard() {
        assert_eq!(Units3D::default().display(3.0), (3.0, "Model Units"));
        let mut units = Units3D::new(UnitScale::scaled("cm", 1.0, 2.0));
        assert_eq!(units.display(3.0), (1.5, "cm"));
        // The unit of the user replaces that of the creation, the one for
        // display is applied in addition.
        units.user = Some(UnitScale::scaled("m", 3.0, 1.0));
        assert_eq!(units.display(3.0), (9.0, "m"));
        units.display = Some(UnitScale::scaled("km", 1.0, 1000.0));
        assert_eq!(units.display(1000.0), (3.0, "km"));
        let d = units.to_dictionary().unwrap();
        assert_eq!(d.len(), 9);
        units.user = Some(UnitScale::scaled("", 1.0, 1.0));
        assert!(units.to_dictionary().is_err());
        assert!(Units3D::new(UnitScale::scaled("m", 0.0, 1.0)).to_dictionary().is_err());
    }
}
