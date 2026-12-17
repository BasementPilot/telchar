//! Views of 3D artwork (ISO 32000-2 13.6.4): cameras, projections,
//! backgrounds, lighting, cross sections and the state of nodes.
//!
//! The artwork itself is in [`crate::artwork`].

use crate::annotation::Point;
use crate::artwork::MeasurementId;
use crate::builder::DocumentBuilder;
use crate::geometry::{Rect, number, numbers};
use crate::media::{rgb, set, typed};
use crate::structure::err;
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result, encode_text_string};

/// A point or direction in space.
pub type Point3D = [f64; 3];

fn subtract(a: Point3D, b: Point3D) -> Point3D {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn cross(a: Point3D, b: Point3D) -> Point3D {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(crate) fn length(a: Point3D) -> f64 {
    a[0].hypot(a[1]).hypot(a[2])
}

/// A vector of length 1 in this direction.
fn unit(a: Point3D) -> Option<Point3D> {
    let length = length(a);
    (length.is_finite() && length > 0.0).then(|| a.map(|v| v / length))
}

/// A transformation in space (13.6.5): three rows for the axes, and one for
/// the origin. Points are row vectors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix3D(pub [f64; 12]);

impl Matrix3D {
    /// No change.
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);

    /// Moves by a distance.
    #[must_use]
    pub fn translate(by: Point3D) -> Self {
        let mut m = Self::IDENTITY;
        m.0[9..].copy_from_slice(&by);
        m
    }

    /// Scales along the axes.
    #[must_use]
    pub fn scale(by: Point3D) -> Self {
        let mut m = Self::IDENTITY;
        (m.0[0], m.0[4], m.0[8]) = (by[0], by[1], by[2]);
        m
    }

    /// The matrix `C2W` of a camera at `eye` that looks at `target`. `up` is
    /// a direction that is upwards in the picture.
    ///
    /// The camera looks along its z axis, with y upwards. The matrix is a
    /// rotation, so that x is to the left of the viewer: viewers show models
    /// with it as they are, not mirrored (see [`View3D::project`]). `None` if
    /// the directions are parallel or not finite.
    ///
    /// ```
    /// use telchar_document::Matrix3D;
    ///
    /// let camera = Matrix3D::look_at([0.0, 0.0, 10.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap();
    /// assert_eq!(camera.apply([0.0, 0.0, 10.0]), [0.0, 0.0, 0.0]);
    /// assert_eq!(camera.0[9..], [0.0, 0.0, 10.0]);
    /// ```
    #[must_use]
    pub fn look_at(eye: Point3D, target: Point3D, up: Point3D) -> Option<Self> {
        let forward = unit(subtract(target, eye))?;
        let right = cross(unit(up)?, forward);
        if length(right) < 1e-9 {
            return None;
        }
        let right = unit(right)?;
        let up = cross(forward, right);
        // Avoids negative zeros.
        let row = |v: Point3D| v.map(|v| v + 0.0);
        let ([a, b, c], [d, e, f], [g, h, i], [x, y, z]) = (row(right), row(up), row(forward), row(eye));
        Some(Self([a, b, c, d, e, f, g, h, i, x, y, z]))
    }

    /// Transforms a point.
    #[must_use]
    pub fn apply(&self, [x, y, z]: Point3D) -> Point3D {
        let m = &self.0;
        [0, 1, 2].map(|i| x * m[i] + y * m[i + 3] + z * m[i + 6] + m[i + 9])
    }

    /// This transformation, followed by another.
    #[must_use]
    pub fn then(&self, next: &Self) -> Self {
        let mut out = [0.0; 12];
        let origin = next.apply([0.0; 3]);
        for row in 0..4 {
            let at = &self.0[3 * row..3 * row + 3];
            let moved = next.apply([at[0], at[1], at[2]]);
            // Only the last row is a point, the others are directions.
            let moved = if row == 3 { moved } else { subtract(moved, origin) };
            out[3 * row..3 * row + 3].copy_from_slice(&moved);
        }
        Self(out)
    }

    /// The reverse transformation; `None` if there is none.
    #[must_use]
    pub fn inverse(&self) -> Option<Self> {
        let m = &self.0;
        let rows: [Point3D; 3] = [[m[0], m[1], m[2]], [m[3], m[4], m[5]], [m[6], m[7], m[8]]];
        let [a, b, c] = [cross(rows[1], rows[2]), cross(rows[2], rows[0]), cross(rows[0], rows[1])];
        let determinant = rows[0][0] * a[0] + rows[0][1] * a[1] + rows[0][2] * a[2];
        if !determinant.is_normal() {
            return None;
        }
        let mut out = Self([0.0; 12]);
        for i in 0..3 {
            for (j, column) in [a, b, c].iter().enumerate() {
                out.0[3 * i + j] = column[i] / determinant;
            }
        }
        let origin = out.apply([m[9], m[10], m[11]]);
        out.0[9..].copy_from_slice(&origin.map(|v| 0.0 - v));
        out.0.iter().all(|v| v.is_finite()).then_some(out)
    }

    pub(crate) fn to_object(self) -> Result<Object> {
        if self.0.iter().all(|v| v.is_finite()) {
            Ok(numbers(&self.0))
        } else {
            Err(err("a 3D matrix shall be finite (13.6.5)"))
        }
    }
}

/// Where the camera is (`MS`, Table 315).
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Camera {
    /// Where the artwork defines it.
    #[default]
    Artwork,
    /// `C2W`: the matrix from the coordinates of the camera to those of the
    /// world, see [`Matrix3D::look_at`].
    Matrix(Matrix3D),
    /// `U3DPath`: the view node of a U3D file with this identifier.
    Node(String),
}

/// `N` of perspectives without explicit planes, where its value is ignored.
const UNUSED_NEAR: f64 = 0.01;

/// The range of distances from the camera in which objects are drawn (`CS`,
/// Table 316).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Clipping {
    /// All objects are in the range.
    #[default]
    Automatic,
    /// Explicit distances.
    Range {
        /// `N`: the least distance.
        near: f64,
        /// `F`: the greatest distance; unlimited without one.
        far: Option<f64>,
    },
}

/// A size of the view box (`PS` and `OB`, Table 316).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BoxSize {
    /// The width.
    #[default]
    Width,
    /// The height.
    Height,
    /// The smaller one.
    Smaller,
    /// The greater one.
    Greater,
}

impl BoxSize {
    fn name(self) -> Object {
        Object::name(match self {
            Self::Width => "W",
            Self::Height => "H",
            Self::Smaller => "Min",
            Self::Greater => "Max",
        })
    }

    fn of(self, (width, height): (f64, f64)) -> f64 {
        match self {
            Self::Width => width,
            Self::Height => height,
            Self::Smaller => width.min(height),
            Self::Greater => width.max(height),
        }
    }
}

/// The diameter of the field of view on the page (`PS`, Table 316).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldDiameter {
    /// A size of the view box.
    Box(BoxSize),
    /// A length in units of the page.
    Length(f64),
}

impl Default for FieldDiameter {
    fn default() -> Self {
        Self::Box(BoxSize::Width)
    }
}

/// How the space is projected to the page (Table 316).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Projection3D {
    /// Distant objects are smaller.
    Perspective {
        /// `FOV`: the angle of the field of view in degrees.
        field_of_view: f64,
        /// `PS`: the diameter of the field of view on the page.
        diameter: FieldDiameter,
        /// `CS`
        clipping: Clipping,
    },
    /// Objects have the same size at all distances.
    Orthographic {
        /// `OS`: the scale.
        scale: f64,
        /// `OB`: a size of the view box to which the picture is fitted in
        /// addition (PDF 1.7).
        fit: Option<BoxSize>,
        /// `CS`
        clipping: Clipping,
    },
}

impl Projection3D {
    /// A perspective projection. The field of view, in degrees, is as wide as
    /// the view box.
    #[must_use]
    pub fn perspective(field_of_view: f64) -> Self {
        Self::Perspective { field_of_view, diameter: FieldDiameter::default(), clipping: Clipping::Automatic }
    }

    /// An orthographic projection: a unit of the artwork has this length on
    /// the page.
    #[must_use]
    pub fn orthographic(scale: f64) -> Self {
        Self::Orthographic { scale, fit: None, clipping: Clipping::Automatic }
    }

    /// Where a point in the coordinates of the camera is in a view box of
    /// this width and height, relative to its centre. Positive x is to the
    /// left, see [`View3D::project`].
    ///
    /// `None` if it is outside the range of distances, or if the standard does
    /// not say how large the picture is (`OB` of orthographic projections).
    #[must_use]
    pub fn project(&self, [x, y, z]: Point3D, size: (f64, f64)) -> Option<Point> {
        let (Self::Perspective { clipping, .. } | Self::Orthographic { clipping, .. }) = self;
        if let Clipping::Range { near, far } = clipping
            && (z < *near || far.is_some_and(|far| z > far))
        {
            return None;
        }
        let scale = match *self {
            // The near plane cancels out: the point is at x * near / z, and
            // the radius of the field is near * tan(angle / 2).
            Self::Perspective { field_of_view, diameter, .. } => {
                let diameter = match diameter {
                    FieldDiameter::Box(of) => of.of(size),
                    FieldDiameter::Length(length) => length,
                };
                if z <= 0.0 {
                    return None;
                }
                diameter / (2.0 * (field_of_view / 2.0).to_radians().tan() * z)
            }
            Self::Orthographic { scale, fit: None, .. } => scale,
            Self::Orthographic { .. } => return None,
        };
        let point = (-x * scale, y * scale);
        (point.0.is_finite() && point.1.is_finite()).then_some(point)
    }

    fn to_dictionary(self, doc: &DocumentBuilder) -> Result<Dictionary> {
        let positive = |v: f64, what: &str| {
            if v.is_finite() && v > 0.0 {
                Ok(number(v))
            } else {
                Err(err(format!("{what} shall be positive (Table 316)")))
            }
        };
        let (mut d, clipping) = match self {
            Self::Perspective { field_of_view, diameter, clipping } => {
                if !(0.0..=180.0).contains(&field_of_view) {
                    return Err(err("the field of view shall be between 0 and 180 degrees (FOV, Table 316)"));
                }
                let mut d = Dictionary::new().with("Subtype", Object::name("P")).with("FOV", number(field_of_view));
                d.set(
                    "PS",
                    match diameter {
                        FieldDiameter::Box(size) => size.name(),
                        FieldDiameter::Length(length) => positive(length, "the diameter PS")?,
                    },
                );
                (d, clipping)
            }
            Self::Orthographic { scale, fit, clipping } => {
                let mut d = Dictionary::new().with("Subtype", Object::name("O")).with("OS", positive(scale, "OS")?);
                if let Some(fit) = fit {
                    doc.require_version(1, 7, "fitting an orthographic projection (OB, Table 316)")?;
                    d.set("OB", fit.name());
                }
                (d, clipping)
            }
        };
        let is_perspective = matches!(self, Self::Perspective { .. });
        match clipping {
            Clipping::Automatic => {
                d.set("CS", Object::name("ANF"));
                if is_perspective {
                    // Table 316 requires N of every perspective, although it
                    // only has a meaning with explicit planes.
                    d.set("N", number(UNUSED_NEAR));
                }
            }
            Clipping::Range { near, far } => {
                if !near.is_finite() || near < 0.0 || is_perspective && near == 0.0 {
                    return Err(err("the near plane shall be in front of the camera (N, Table 316)"));
                }
                if far.is_some_and(|far| !far.is_finite() || far <= near) {
                    return Err(err("the far plane shall be behind the near one (F, Table 316)"));
                }
                d.set("CS", Object::name("XNF"));
                d.set("N", number(near));
                set(&mut d, "F", far.map(number));
            }
        }
        Ok(d)
    }
}

/// The background of a view (Table 317).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Background3D {
    /// `C`: the colour in `DeviceRGB`.
    pub color: [f64; 3],
    /// `EA`: whether it fills the whole annotation, not only the view box.
    pub entire_annotation: bool,
}

impl Background3D {
    /// A colour behind the view box.
    #[must_use]
    pub fn new(color: [f64; 3]) -> Self {
        Self { color, entire_annotation: false }
    }
}

/// An array with the colour space and the components.
fn space_and_color(color: [f64; 3]) -> Result<Object> {
    rgb(color)?;
    let space = std::iter::once(Object::name("DeviceRGB"));
    Ok(Object::Array(space.chain(color.map(number)).collect()))
}

/// How artwork is drawn (Table 319).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderStyle {
    /// Surfaces with textures and light.
    Solid,
    /// `Solid` with edges in the auxiliary colour.
    SolidWireframe,
    /// `Solid` with added transparency.
    Transparent,
    /// `Transparent` with edges in the auxiliary colour.
    TransparentWireframe,
    /// Only the edges of the boxes around the nodes.
    BoundingBox,
    /// The boxes with transparent faces.
    TransparentBoundingBox,
    /// The boxes with transparent faces and edges.
    TransparentBoundingBoxOutline,
    /// Only the edges, in the auxiliary colour.
    Wireframe,
    /// Only the edges, in colours from the surfaces.
    ShadedWireframe,
    /// `Wireframe` without edges that are hidden by surfaces.
    HiddenWireframe,
    /// Only the vertices, in the auxiliary colour.
    Vertices,
    /// Only the vertices, in colours from the surfaces.
    ShadedVertices,
    /// Silhouettes in the auxiliary colour, and faces in the face colour.
    Illustration,
    /// `Solid` with silhouettes.
    SolidOutline,
    /// `Illustration` with light and colours of the surfaces.
    ShadedIllustration,
}

impl RenderStyle {
    pub(crate) const NAMES: [&'static str; 15] = [
        "Solid",
        "SolidWireframe",
        "Transparent",
        "TransparentWireframe",
        "BoundingBox",
        "TransparentBoundingBox",
        "TransparentBoundingBoxOutline",
        "Wireframe",
        "ShadedWireframe",
        "HiddenWireframe",
        "Vertices",
        "ShadedVertices",
        "Illustration",
        "SolidOutline",
        "ShadedIllustration",
    ];
}

/// How artwork is drawn, with the colours (Table 318).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderMode {
    /// `Subtype`
    pub style: RenderStyle,
    /// `AC`: the auxiliary colour in `DeviceRGB`, black without one.
    pub auxiliary: Option<[f64; 3]>,
    /// `FC`: the colour of faces for [`RenderStyle::Illustration`]; that of
    /// the background without one.
    pub face: Option<[f64; 3]>,
    /// `O`: the opacity of styles that add transparency; 0.5 without one.
    pub opacity: Option<f64>,
    /// `CV`: the least angle between faces, in degrees, at which their common
    /// edge is part of a silhouette; 45 without one.
    pub crease: Option<f64>,
}

impl From<RenderStyle> for RenderMode {
    fn from(style: RenderStyle) -> Self {
        Self { style, auxiliary: None, face: None, opacity: None, crease: None }
    }
}

fn opacity(value: f64, what: &str) -> Result<Object> {
    if (0.0..=1.0).contains(&value) {
        Ok(number(value))
    } else {
        Err(err(format!("the opacity of {what} shall be between 0 and 1")))
    }
}

impl RenderMode {
    fn to_dictionary(self) -> Result<Dictionary> {
        let mut d = typed("3DRenderMode").with("Subtype", Object::name(RenderStyle::NAMES[self.style as usize]));
        set(&mut d, "AC", self.auxiliary.map(space_and_color).transpose()?);
        if self.face.is_some() && self.style != RenderStyle::Illustration {
            return Err(err("only the render mode Illustration has a colour of faces (FC, Table 318)"));
        }
        set(&mut d, "FC", self.face.map(space_and_color).transpose()?);
        set(&mut d, "O", self.opacity.map(|o| opacity(o, "a render mode (O, Table 318)")).transpose()?);
        if let Some(crease) = self.crease {
            if !crease.is_finite() {
                return Err(err("the crease value shall be finite (CV, Table 318)"));
            }
            d.set("CV", number(crease));
        }
        Ok(d)
    }
}

/// The lights of a view (Table 321).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lighting {
    /// As the artwork defines them.
    Artwork,
    /// None.
    None,
    /// Three grey lights from different directions.
    White,
    /// Three light ones, like daylight.
    Day,
    /// Three weak ones, like moonlight.
    Night,
    /// Three strong ones.
    Hard,
    /// Red, green and blue ones.
    Primary,
    /// Three blue ones.
    Blue,
    /// Three red ones.
    Red,
    /// Six, along the axes.
    Cube,
    /// Three grey ones and one at the camera.
    Cad,
    /// One at the camera.
    Headlamp,
}

impl Lighting {
    pub(crate) const NAMES: [&'static str; 12] =
        ["Artwork", "None", "White", "Day", "Night", "Hard", "Primary", "Blue", "Red", "Cube", "CAD", "Headlamp"];
}

/// An axis of the world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis3D {
    /// x
    X,
    /// y
    Y,
    /// z
    Z,
}

/// A plane that cuts off a part of the artwork (Table 322).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrossSection {
    /// `C`: a point on the plane, around which it is rotated.
    pub center: Point3D,
    /// `O`: the axis to which the plane is perpendicular before it is
    /// rotated. The part on the positive side is cut off.
    pub axis: Axis3D,
    /// `O`: the rotation in degrees around the other two axes, in the order
    /// x, y, z.
    pub rotation: (f64, f64),
    /// `PV`: whether the plane is visible. This is the default.
    pub show_plane: bool,
    /// `PO`: the opacity of the plane; 0.5 without one.
    pub plane_opacity: Option<f64>,
    /// `PC`: the colour of the plane in `DeviceRGB`; white without one.
    pub plane_color: Option<[f64; 3]>,
    /// `IV`: whether the intersection with the artwork is marked. This is the
    /// default.
    pub show_intersection: bool,
    /// `IC`: the colour of the intersection in `DeviceRGB`; green without
    /// one.
    pub intersection_color: Option<[f64; 3]>,
    /// `ST`: whether the part that is cut off remains transparent (PDF 2.0).
    pub show_transparent: bool,
    /// `SC`: whether the cut faces are closed, as if the artwork was solid
    /// (PDF 2.0).
    pub capping: bool,
}

impl CrossSection {
    /// A plane through a point, perpendicular to an axis.
    #[must_use]
    pub fn new(axis: Axis3D, center: Point3D) -> Self {
        Self {
            center,
            axis,
            rotation: (0.0, 0.0),
            show_plane: true,
            plane_opacity: None,
            plane_color: None,
            show_intersection: true,
            intersection_color: None,
            show_transparent: false,
            capping: false,
        }
    }

    fn to_dictionary(self, doc: &DocumentBuilder) -> Result<Dictionary> {
        if !self.center.iter().chain([&self.rotation.0, &self.rotation.1]).all(|v| v.is_finite()) {
            return Err(err("the place of a cross section shall be finite (Table 322)"));
        }
        let (a, b) = (number(self.rotation.0), number(self.rotation.1));
        let orientation = match self.axis {
            Axis3D::X => vec![Object::Null, a, b],
            Axis3D::Y => vec![a, Object::Null, b],
            Axis3D::Z => vec![a, b, Object::Null],
        };
        let mut d = typed("3DCrossSection")
            .with("C", numbers(&self.center))
            .with("O", Object::Array(orientation))
            .with("PV", self.show_plane)
            .with("IV", self.show_intersection);
        set(&mut d, "PO", self.plane_opacity.map(|o| opacity(o, "a cutting plane (PO, Table 322)")).transpose()?);
        set(&mut d, "PC", self.plane_color.map(space_and_color).transpose()?);
        set(&mut d, "IC", self.intersection_color.map(space_and_color).transpose()?);
        for (key, value) in [("ST", self.show_transparent), ("SC", self.capping)] {
            if value {
                doc.require_version(2, 0, "ST and SC of cross sections (Table 322)")?;
                d.set(key, true);
            }
        }
        Ok(d)
    }
}

/// An instance of rich media, by its place in
/// [`RichMedia::configurations`](crate::RichMedia::configurations).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InstanceIndex {
    /// The index of the configuration.
    pub configuration: usize,
    /// The index among its instances.
    pub instance: usize,
}

/// Data that an instance of rich media gets when a view is shown (Table 345).
/// Their meaning depends on the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceData {
    /// The instance.
    pub instance: InstanceIndex,
    /// The data.
    pub data: String,
}

/// The state of a node of the artwork in a view (Table 323).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Node3D {
    /// `N`: the name of the node in a U3D file, or its UUID in a PRC file.
    pub name: String,
    /// `O`: its opacity.
    pub opacity: Option<f64>,
    /// `V`: whether it is visible.
    pub visible: Option<bool>,
    /// `M`: its place, relative to its parent.
    pub matrix: Option<Matrix3D>,
    /// `RM`: how it is drawn (PDF 2.0).
    pub render_mode: Option<RenderMode>,
    /// `Instance` and `Data`: data for rich media (PDF 2.0).
    pub data: Option<InstanceData>,
}

impl Node3D {
    /// A node without changes.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Self::default() }
    }

    /// Hides or shows the node.
    #[must_use]
    pub fn with_visibility(mut self, visible: bool) -> Self {
        self.visible = Some(visible);
        self
    }

    /// Sets the opacity.
    #[must_use]
    pub fn with_opacity(mut self, opacity: f64) -> Self {
        self.opacity = Some(opacity);
        self
    }

    fn to_dictionary(&self, context: &ViewContext<'_>) -> Result<Dictionary> {
        if self.name.is_empty() {
            return Err(err("a node of 3D artwork needs its name (N, Table 323)"));
        }
        let mut d = typed("3DNode").with("N", encode_text_string(&self.name));
        set(&mut d, "O", self.opacity.map(|o| opacity(o, "a node (O, Table 323)")).transpose()?);
        set(&mut d, "V", self.visible);
        set(&mut d, "M", self.matrix.map(Matrix3D::to_object).transpose()?);
        if let Some(mode) = self.render_mode {
            context.doc.require_version(2, 0, "the render mode of a node (RM, Table 323)")?;
            d.set("RM", mode.to_dictionary()?);
        }
        if let Some(data) = &self.data {
            d.set("Instance", context.instance(data.instance)?);
            d.set("Data", encode_text_string(&data.data));
        }
        Ok(d)
    }
}

/// A named view of 3D artwork (Table 315).
///
/// What a view does not state stays as the view before it left it: cutting
/// planes, the state of nodes and the background. Views that should always
/// look the same need an empty or other list of `cross_sections`,
/// `reset_nodes` and a `background`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct View3D {
    /// `XN`: the name for users.
    pub name: String,
    /// `IN`: the name for actions; the same as `name` without one.
    pub internal_name: Option<String>,
    /// `MS`: where the camera is.
    pub camera: Camera,
    /// `CO`: the distance from the camera to the point around which users
    /// rotate it.
    pub orbit: Option<f64>,
    /// `P`: the projection. Without one, the field of view has 90 degrees.
    pub projection: Option<Projection3D>,
    /// `O`: a form XObject that is drawn over the artwork, in the coordinates
    /// of the camera. It needs an explicit camera and projection.
    pub overlay: Option<ObjectId>,
    /// `BG`: the background; white without one.
    pub background: Option<Background3D>,
    /// `RM`: how the artwork is drawn (PDF 1.7).
    pub render_mode: Option<RenderMode>,
    /// `LS`: the lights (PDF 1.7).
    pub lighting: Option<Lighting>,
    /// `SA`: the planes that cut the artwork (PDF 1.7). An empty list removes
    /// those that users added.
    pub cross_sections: Option<Vec<CrossSection>>,
    /// `NA`: the state of nodes (PDF 1.7).
    pub nodes: Vec<Node3D>,
    /// `NR`: whether all nodes first return to the state in the artwork
    /// (PDF 1.7).
    pub reset_nodes: bool,
    /// `MA`: measurements from
    /// [`DocumentBuilder::add_measurement`] (PDF 2.0).
    pub measurements: Vec<MeasurementId>,
    /// `Snapshot`: an image XObject that shows the view (Table 344). Only for
    /// [rich media](crate::rich_media).
    pub snapshot: Option<ObjectId>,
    /// `Params`: data for rich media (Table 344).
    pub parameters: Vec<InstanceData>,
}

/// The view that an action shows (`V`, Table 220).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewTarget {
    /// The view with this index.
    Index(usize),
    /// The view with this [internal name](View3D::reference).
    Name(String),
    /// The first one.
    First,
    /// The last one.
    Last,
    /// The one after the current one.
    Next,
    /// The one before the current one.
    Previous,
    /// The one that is shown first.
    Default,
}

impl ViewTarget {
    pub(crate) fn to_object(&self) -> Object {
        Object::name(match self {
            Self::Index(index) => return (*index).into(),
            Self::Name(name) => return encode_text_string(name).into(),
            Self::First => "F",
            Self::Last => "L",
            Self::Next => "N",
            Self::Previous => "P",
            Self::Default => "D",
        })
    }
}

/// What views refer to.
pub(crate) struct ViewContext<'c> {
    pub(crate) doc: &'c DocumentBuilder,
    /// The instances of each configuration; `None` for 3D annotations.
    pub(crate) instances: Option<&'c [Vec<ObjectId>]>,
    /// Whether the artwork is in the PRC format.
    pub(crate) is_prc: bool,
}

impl ViewContext<'_> {
    fn instance(&self, index: InstanceIndex) -> Result<ObjectId> {
        let instances =
            self.instances.ok_or_else(|| err("data for instances are only for rich media (Tables 323 and 344)"))?;
        instances
            .get(index.configuration)
            .and_then(|c| c.get(index.instance))
            .copied()
            .ok_or_else(|| err("a view refers to an instance that the rich media do not have (Table 345)"))
    }
}

impl View3D {
    /// The view that the artwork defines, with this name.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Self::default() }
    }

    /// Sets the camera.
    #[must_use]
    pub fn with_camera(mut self, matrix: Matrix3D) -> Self {
        self.camera = Camera::Matrix(matrix);
        self
    }

    /// Sets the projection.
    #[must_use]
    pub fn with_projection(mut self, projection: Projection3D) -> Self {
        self.projection = Some(projection);
        self
    }

    /// Sets the background.
    #[must_use]
    pub fn with_background(mut self, color: [f64; 3]) -> Self {
        self.background = Some(Background3D::new(color));
        self
    }

    /// Sets how the artwork is drawn.
    #[must_use]
    pub fn with_render_mode(mut self, mode: impl Into<RenderMode>) -> Self {
        self.render_mode = Some(mode.into());
        self
    }

    /// Sets the lights.
    #[must_use]
    pub fn with_lighting(mut self, lighting: Lighting) -> Self {
        self.lighting = Some(lighting);
        self
    }

    /// Adds a cross section.
    #[must_use]
    pub fn with_cross_section(mut self, section: CrossSection) -> Self {
        self.cross_sections.get_or_insert_default().push(section);
        self
    }

    /// Changes a node.
    #[must_use]
    pub fn with_node(mut self, node: Node3D) -> Self {
        self.nodes.push(node);
        self
    }

    /// The name by which actions refer to the view.
    #[must_use]
    pub fn reference(&self) -> &str {
        self.internal_name.as_deref().unwrap_or(&self.name)
    }

    /// Where a point in world coordinates is on the page if the artwork fills
    /// this view box. `None` if it is not visible, or if the camera is not a
    /// matrix.
    ///
    /// The z axis of the camera points away from the viewer and y upwards, as
    /// in 13.6.5. The standard also says that x is to the right, but these
    /// axes would be left-handed, and all models in right-handed coordinates
    /// would be mirrored. Acrobat Reader shows x to the left instead, and so
    /// does this calculation.
    ///
    /// ```
    /// use telchar_document::{Matrix3D, Projection3D, Rect, View3D};
    ///
    /// let camera = Matrix3D::look_at([0.0, 0.0, -10.0], [0.0; 3], [0.0, 1.0, 0.0]).unwrap();
    /// let view = View3D::new("Front").with_camera(camera).with_projection(Projection3D::orthographic(20.0));
    /// assert_eq!(view.project([1.0, 2.0, 0.0], Rect::from_size(100.0, 80.0)), Some((30.0, 80.0)));
    /// ```
    #[must_use]
    pub fn project(&self, point: Point3D, view_box: Rect) -> Option<Point> {
        let Camera::Matrix(camera) = &self.camera else { return None };
        let projection = self.projection.unwrap_or(Projection3D::perspective(90.0));
        let (x, y) = projection.project(camera.inverse()?.apply(point), (view_box.width(), view_box.height()))?;
        Some((x + f64::midpoint(view_box.llx, view_box.urx), y + f64::midpoint(view_box.lly, view_box.ury)))
    }

    pub(crate) fn to_dictionary(&self, context: &ViewContext<'_>) -> Result<Dictionary> {
        let doc = context.doc;
        if self.name.is_empty() {
            return Err(err("a 3D view needs a name for users (XN, Table 315)"));
        }
        let mut d = typed("3DView").with("XN", encode_text_string(&self.name));
        set(&mut d, "IN", self.internal_name.as_deref().map(encode_text_string));
        match &self.camera {
            Camera::Artwork => {}
            Camera::Matrix(matrix) => {
                if matrix.inverse().is_none() {
                    return Err(err("the matrix of a camera shall be invertible (13.6.5)"));
                }
                d.set("MS", Object::name("M"));
                d.set("C2W", matrix.to_object()?);
            }
            Camera::Node(node) => {
                if context.is_prc {
                    return Err(err("PRC artwork has no view nodes for cameras (MS, Table 315)"));
                }
                d.set("MS", Object::name("U3D"));
                d.set("U3DPath", encode_text_string(node));
            }
        }
        if let Some(orbit) = self.orbit {
            if self.camera == Camera::Artwork || !orbit.is_finite() || orbit < 0.0 {
                return Err(err(
                    "the centre of orbit needs a camera and a distance that is not negative (CO, Table 315)",
                ));
            }
            d.set("CO", number(orbit));
        }
        set(&mut d, "P", self.projection.map(|p| p.to_dictionary(doc)).transpose()?);
        if let Some(overlay) = self.overlay {
            if self.camera == Camera::Artwork || self.projection.is_none() {
                return Err(err("a graphic over a 3D view needs a camera and a projection (O, Table 315)"));
            }
            doc.form_box(overlay)?;
            d.set("O", overlay);
        }
        if let Some(background) = self.background {
            let entire = background.entire_annotation;
            let mut dict = typed("3DBG").with("Subtype", Object::name("SC")).with("CS", Object::name("DeviceRGB"));
            dict.set("C", rgb(background.color)?);
            set(&mut dict, "EA", entire.then_some(true));
            d.set("BG", dict);
        }
        let uses_1_7 = self.render_mode.is_some()
            || self.lighting.is_some()
            || self.cross_sections.is_some()
            || !self.nodes.is_empty()
            || self.reset_nodes;
        if uses_1_7 {
            doc.require_version(1, 7, "changing how artwork is drawn (RM, LS, SA, NA and NR, Table 315)")?;
        }
        set(&mut d, "RM", self.render_mode.map(RenderMode::to_dictionary).transpose()?);
        if let Some(lighting) = self.lighting {
            let name = Object::name(Lighting::NAMES[lighting as usize]);
            d.set("LS", typed("3DLightingScheme").with("Subtype", name));
        }
        if let Some(sections) = &self.cross_sections {
            let sections = sections.iter().map(|s| Ok(s.to_dictionary(doc)?.into()));
            d.set("SA", Object::Array(sections.collect::<Result<_>>()?));
        }
        if !self.nodes.is_empty() || self.reset_nodes {
            for (i, node) in self.nodes.iter().enumerate() {
                if self.nodes[..i].iter().any(|n| n.name == node.name) {
                    return Err(err(format!("the node '{}' is twice in a 3D view (N, Table 323)", node.name)));
                }
            }
            let nodes = self.nodes.iter().map(|n| Ok(n.to_dictionary(context)?.into()));
            d.set("NA", Object::Array(nodes.collect::<Result<_>>()?));
            // NA only has a meaning together with this entry.
            d.set("NR", self.reset_nodes);
        }
        if !self.measurements.is_empty() {
            doc.require_version(2, 0, "3D measurements (MA, Table 315)")?;
            if self.measurements.iter().any(|m| !doc.artwork.measurements.contains_key(&m.0)) {
                return Err(err("a 3D measurement was not added to this document"));
            }
            d.set("MA", Object::Array(self.measurements.iter().map(|m| m.0.into()).collect()));
        }
        if let Some(snapshot) = self.snapshot {
            if context.instances.is_none() {
                return Err(err("only views of rich media have a snapshot (Table 344)"));
            }
            let is_image = matches!(doc.object(snapshot), Some(IndirectBody::Stream(s))
                if s.dict.get_name("Subtype").is_some_and(|n| *n == "Image"));
            if !is_image {
                return Err(err("the snapshot of a view shall be an image XObject (Table 344)"));
            }
            d.set("Snapshot", snapshot);
        }
        if !self.parameters.is_empty() {
            let parameters = self.parameters.iter().map(|p| {
                let instance = context.instance(p.instance)?;
                Ok(Dictionary::new().with("Instance", instance).with("Data", encode_text_string(&p.data)).into())
            });
            d.set("Params", Object::Array(parameters.collect::<Result<_>>()?));
        }
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point3D, b: Point3D) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9)
    }

    #[test]
    fn matrices() {
        let m = Matrix3D::scale([2.0, 3.0, 4.0]).then(&Matrix3D::translate([1.0, 1.0, 1.0]));
        assert_eq!(m.apply([1.0, 1.0, 1.0]), [3.0, 4.0, 5.0]);
        let camera = Matrix3D::look_at([3.0, -4.0, 5.0], [1.0, 1.0, 1.0], [0.0, 0.0, 1.0]).unwrap();
        let back = camera.inverse().unwrap();
        assert!(close(back.apply(camera.apply([0.3, 0.4, 0.5])), [0.3, 0.4, 0.5]));
        assert!(close(camera.then(&back).apply([7.0, 8.0, 9.0]), [7.0, 8.0, 9.0]));
        // The target is straight ahead, and what is above it is higher.
        let [x, y, z] = back.apply([1.0, 1.0, 1.0]);
        assert!(x.abs() < 1e-9 && y.abs() < 1e-9 && (z - 45f64.sqrt()).abs() < 1e-9);
        assert!(back.apply([1.0, 1.0, 2.0])[1] > 0.0);
        assert!(Matrix3D::scale([1.0, 0.0, 1.0]).inverse().is_none());
    }

    #[test]
    fn cameras_need_directions() {
        let origin = [0.0; 3];
        assert!(Matrix3D::look_at(origin, origin, [0.0, 1.0, 0.0]).is_none());
        assert!(Matrix3D::look_at(origin, [0.0, 5.0, 0.0], [0.0, 1.0, 0.0]).is_none());
        assert!(Matrix3D::look_at(origin, [0.0, 5.0, 0.0], origin).is_none());
        assert!(Matrix3D::look_at(origin, [0.0, f64::NAN, 0.0], [0.0, 1.0, 0.0]).is_none());
        // The space has x to the right, y upwards and z into the page.
        let same = Matrix3D::look_at(origin, [0.0, 0.0, 5.0], [0.0, 1.0, 0.0]).unwrap();
        assert_eq!(same, Matrix3D::IDENTITY);
    }

    #[test]
    fn projections() {
        let size = (200.0, 100.0);
        let p = Projection3D::perspective(90.0);
        // At 45 degrees from the axis, a point is at the edge of the field.
        let (x, y) = p.project([3.0, 0.0, 3.0], size).unwrap();
        assert!((x + 100.0).abs() < 1e-9 && y == 0.0);
        assert_eq!(p.project([0.0, 0.0, -1.0], size), None);
        let field = |diameter| Projection3D::Perspective {
            field_of_view: 90.0,
            diameter,
            clipping: Clipping::Range { near: 1.0, far: Some(5.0) },
        };
        for (diameter, expected) in [
            (FieldDiameter::Box(BoxSize::Height), 50.0),
            (FieldDiameter::Box(BoxSize::Smaller), 50.0),
            (FieldDiameter::Box(BoxSize::Greater), 100.0),
            (FieldDiameter::Length(30.0), 15.0),
        ] {
            let (x, _) = field(diameter).project([2.0, 0.0, 2.0], size).unwrap();
            assert!((x + expected).abs() < 1e-9, "{diameter:?}");
            assert_eq!(field(diameter).project([0.0, 0.0, 0.5], size), None);
            assert_eq!(field(diameter).project([0.0, 0.0, 5.5], size), None);
        }
        assert_eq!(Projection3D::orthographic(2.0).project([1.0, 2.0, -9.0], size), Some((-2.0, 4.0)));
        let fitted =
            Projection3D::Orthographic { scale: 1.0, fit: Some(BoxSize::Width), clipping: Clipping::Automatic };
        assert_eq!(fitted.project([1.0, 2.0, 3.0], size), None);
    }
}
