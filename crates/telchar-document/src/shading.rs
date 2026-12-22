//! Shadings (ISO 32000-2 8.7.4): function-based, axial, radial, triangle
//! meshes, and Coons and tensor-product patch meshes.

use crate::builder::DocumentBuilder;
use crate::color::ColorSpace;
use crate::content::ContentBuilder;
use crate::function::Function;
use crate::geometry::{Matrix, Rect, numbers};
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, ObjectId, Result};

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// The `Function` entry of a shading: one function with an output per colour
/// component, or one single-output function per component.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorFunction(Vec<Function>);

impl From<Function> for ColorFunction {
    fn from(f: Function) -> Self {
        Self(vec![f])
    }
}

impl From<Vec<Function>> for ColorFunction {
    fn from(f: Vec<Function>) -> Self {
        Self(f)
    }
}

impl ColorFunction {
    /// The colour components for a point of the domain.
    pub fn eval(&self, inputs: &[f64]) -> Result<Vec<f64>> {
        let mut out = Vec::new();
        for function in &self.0 {
            out.extend(function.eval(inputs)?);
        }
        Ok(out)
    }

    /// As [`eval`](Self::eval), but where a calculator program is undefined,
    /// its value very close to there.
    pub fn eval_near(&self, inputs: &[f64]) -> Result<Vec<f64>> {
        let values = self.0.iter().map(|function| function.eval_near(inputs));
        Ok(values.collect::<Result<Vec<_>>>()?.concat())
    }

    /// The domain of the first function.
    #[must_use]
    pub fn domain(&self) -> Vec<[f64; 2]> {
        self.0.first().map(Function::domain).unwrap_or_default()
    }

    /// Checks the functions for a colour space with `components` and returns
    /// their common domain, that of the first function.
    fn check(&self, inputs: usize, components: usize) -> Result<Vec<[f64; 2]>> {
        let [first, rest @ ..] = self.0.as_slice() else {
            return Err(bad("a shading needs a colour function"));
        };
        let complete = if rest.is_empty() {
            first.outputs() == components
        } else {
            self.0.len() == components && self.0.iter().all(|f| f.outputs() == 1)
        };
        if !complete {
            return Err(bad("the shading functions shall return one value per colour component (8.7.4.5)"));
        }
        let domain = first.domain();
        for f in &self.0 {
            f.validate()?;
            let d = f.domain();
            if d.len() != inputs {
                return Err(bad(format!("the shading function shall have {inputs} input(s) (8.7.4.5)")));
            }
            if d.iter().zip(&domain).any(|(d, want)| d[0] > want[0] || d[1] < want[1]) {
                return Err(bad("the shading functions shall share the domain of the first one"));
            }
        }
        Ok(domain)
    }

    fn write(&self, doc: &mut DocumentBuilder) -> Result<Object> {
        match self.0.as_slice() {
            [one] => one.write(doc),
            many => Ok(Object::Array(many.iter().map(|f| f.write(doc)).collect::<Result<_>>()?)),
        }
    }
}

/// How a mesh vertex or patch connects to the previous triangle or patch:
/// the edge flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MeshEdge {
    /// 0: starts a new, unconnected triangle or patch.
    #[default]
    New,
    /// 1: shares side bc of the previous triangle, or the previous patch's
    /// edge from its second to its third corner.
    First,
    /// 2: shares side ac of the previous triangle, or the edge from the
    /// third to the fourth corner.
    Second,
    /// 3: shares the edge from the fourth to the first corner; patches only.
    Third,
}

/// A vertex of a triangle mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshVertex {
    /// Connection to the previous triangle. Ignored by lattice meshes and
    /// for the second and third vertex of a new triangle.
    pub edge: MeshEdge,
    /// Position in the target coordinate space.
    pub point: (f64, f64),
    /// Colour components, or the parameter of the mesh's function.
    pub color: Vec<f64>,
}

impl MeshVertex {
    /// A vertex of a new triangle or of a lattice.
    #[must_use]
    pub fn new(x: f64, y: f64, color: &[f64]) -> Self {
        Self { edge: MeshEdge::New, point: (x, y), color: color.to_vec() }
    }

    /// A vertex that forms a triangle with an edge of the previous one.
    #[must_use]
    pub fn connected(edge: MeshEdge, x: f64, y: f64, color: &[f64]) -> Self {
        Self { edge, point: (x, y), color: color.to_vec() }
    }
}

/// A Coons or tensor-product patch.
///
/// The control points run around the boundary, starting with a corner: four
/// per Bézier curve, adjacent curves sharing their corner (Figure 45). A
/// tensor-product patch continues with its four internal points. The colours
/// belong to control points 1, 4, 7 and 10.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    /// Connection to the previous patch.
    pub edge: MeshEdge,
    /// 12 (Coons) or 16 (tensor) control points; a connected patch omits the
    /// first four.
    pub points: Vec<(f64, f64)>,
    /// Four corner colours; a connected patch omits the first two.
    pub colors: Vec<Vec<f64>>,
}

impl Patch {
    /// An unconnected patch.
    #[must_use]
    pub fn new(points: &[(f64, f64)], colors: [&[f64]; 4]) -> Self {
        Self { edge: MeshEdge::New, points: points.to_vec(), colors: colors.map(<[f64]>::to_vec).to_vec() }
    }

    /// A patch continuing at an edge of the previous patch.
    #[must_use]
    pub fn connected(edge: MeshEdge, points: &[(f64, f64)], colors: [&[f64]; 2]) -> Self {
        Self { edge, points: points.to_vec(), colors: colors.map(<[f64]>::to_vec).to_vec() }
    }

    fn check(&self, total_points: usize, first: bool) -> Result<()> {
        let new = self.edge == MeshEdge::New;
        if first && !new {
            return Err(bad("the first patch of a mesh shall not be connected (8.7.4.5.7)"));
        }
        let (points, colors) = if new { (total_points, 4) } else { (total_points - 4, 2) };
        if self.points.len() != points || self.colors.len() != colors {
            return Err(bad(format!("the patch needs {points} control points and {colors} colours (Tables 84, 85)")));
        }
        Ok(())
    }
}

/// The geometry of a shading and how it is coloured.
#[derive(Debug, Clone, PartialEq)]
pub enum Geometry {
    /// Type 1: a 2-input function over a rectangle, its domain.
    FunctionBased {
        /// Maps the domain to the target coordinate space.
        matrix: Option<Matrix>,
        /// The colour at each point.
        function: ColorFunction,
    },
    /// Type 2: along the line from (x0, y0) to (x1, y1).
    Axial {
        /// `[x0 y0 x1 y1]`
        coords: [f64; 4],
        /// The colour along the line.
        function: ColorFunction,
        /// Whether to extend beyond the start and end.
        extend: [bool; 2],
    },
    /// Type 3: between two circles.
    Radial {
        /// `[x0 y0 r0 x1 y1 r1]`
        coords: [f64; 6],
        /// The colour between the circles.
        function: ColorFunction,
        /// Whether to extend beyond the start and end.
        extend: [bool; 2],
    },
    /// Type 4: Gouraud-shaded triangles.
    Triangles(Vec<MeshVertex>),
    /// Type 5: Gouraud-shaded triangles between rows of vertices.
    Lattice {
        /// Vertices per row.
        columns: usize,
        /// The vertices, row by row.
        vertices: Vec<MeshVertex>,
    },
    /// Type 6: Coons patches.
    Coons(Vec<Patch>),
    /// Type 7: tensor-product patches.
    Tensor(Vec<Patch>),
}

/// A shading (Table 77).
#[derive(Debug, Clone, PartialEq)]
pub struct Shading {
    /// Any colour space except Pattern.
    pub color_space: ColorSpace,
    /// Geometry and colours.
    pub geometry: Geometry,
    /// For meshes: the colours are given as a parameter of this 1-input
    /// function instead of components.
    pub mesh_function: Option<ColorFunction>,
    /// Colour outside the shading; used by shading patterns only.
    pub background: Option<Vec<f64>>,
    /// Temporary clipping rectangle.
    pub bbox: Option<Rect>,
    /// Whether to filter the function against aliasing.
    pub anti_alias: bool,
    /// Bits per mesh coordinate (8, 16, 24 or 32) and colour component (8 or
    /// 16).
    pub mesh_bits: (u8, u8),
}

impl Shading {
    /// A shading of the given geometry.
    #[must_use]
    pub fn new(color_space: ColorSpace, geometry: Geometry) -> Self {
        Self {
            color_space,
            geometry,
            mesh_function: None,
            background: None,
            bbox: None,
            anti_alias: false,
            mesh_bits: (24, 16),
        }
    }

    /// A function-based shading (8.7.4.5.2): `function` gives the colour at
    /// each point of its domain, which `matrix` maps to the target space.
    #[must_use]
    pub fn function_based(color_space: ColorSpace, matrix: Option<Matrix>, function: impl Into<ColorFunction>) -> Self {
        Self::new(color_space, Geometry::FunctionBased { matrix, function: function.into() })
    }

    /// An axial shading from (x0, y0) to (x1, y1), extended at both ends
    /// (8.7.4.5.3).
    #[must_use]
    pub fn axial(
        color_space: ColorSpace,
        from: (f64, f64),
        to: (f64, f64),
        function: impl Into<ColorFunction>,
    ) -> Self {
        let coords = [from.0, from.1, to.0, to.1];
        Self::new(color_space, Geometry::Axial { coords, function: function.into(), extend: [true, true] })
    }

    /// A radial shading between two circles (x, y, radius), extended at both
    /// ends (8.7.4.5.4).
    #[must_use]
    pub fn radial(
        color_space: ColorSpace,
        start: (f64, f64, f64),
        end: (f64, f64, f64),
        function: impl Into<ColorFunction>,
    ) -> Self {
        let coords = [start.0, start.1, start.2, end.0, end.1, end.2];
        Self::new(color_space, Geometry::Radial { coords, function: function.into(), extend: [true, true] })
    }

    /// A free-form triangle mesh (8.7.4.5.5).
    #[must_use]
    pub fn triangles(color_space: ColorSpace, vertices: Vec<MeshVertex>) -> Self {
        Self::new(color_space, Geometry::Triangles(vertices))
    }

    /// A lattice-form triangle mesh with `columns` vertices per row
    /// (8.7.4.5.6).
    #[must_use]
    pub fn lattice(color_space: ColorSpace, columns: usize, vertices: Vec<MeshVertex>) -> Self {
        Self::new(color_space, Geometry::Lattice { columns, vertices })
    }

    /// A Coons patch mesh (8.7.4.5.7).
    #[must_use]
    pub fn coons(color_space: ColorSpace, patches: Vec<Patch>) -> Self {
        Self::new(color_space, Geometry::Coons(patches))
    }

    /// A tensor-product patch mesh (8.7.4.5.8).
    #[must_use]
    pub fn tensor(color_space: ColorSpace, patches: Vec<Patch>) -> Self {
        Self::new(color_space, Geometry::Tensor(patches))
    }

    /// Sets whether an axial or radial shading extends beyond its start and
    /// end. Other shadings do not extend.
    #[must_use]
    pub fn with_extend(mut self, start: bool, end: bool) -> Self {
        if let Geometry::Axial { extend, .. } | Geometry::Radial { extend, .. } = &mut self.geometry {
            *extend = [start, end];
        }
        self
    }

    /// Interprets the colours of a mesh as parameters of `function`.
    #[must_use]
    pub fn with_mesh_function(mut self, function: impl Into<ColorFunction>) -> Self {
        self.mesh_function = Some(function.into());
        self
    }

    /// Sets the background colour, shown by shading patterns only.
    #[must_use]
    pub fn with_background(mut self, color: &[f64]) -> Self {
        self.background = Some(color.to_vec());
        self
    }

    /// Clips the shading to a rectangle.
    #[must_use]
    pub fn with_bbox(mut self, bbox: Rect) -> Self {
        self.bbox = Some(bbox);
        self
    }

    /// The entries common to all shadings (Table 77).
    fn common(&self, doc: &mut DocumentBuilder, shading_type: i64) -> Result<Dictionary> {
        if matches!(self.color_space, ColorSpace::Pattern(_)) {
            return Err(bad("a shading shall not use a Pattern colour space (Table 77)"));
        }
        let mut d = Dictionary::new()
            .with("ShadingType", shading_type)
            .with("ColorSpace", doc.color_space_object(&self.color_space)?);
        if let Some(b) = &self.background {
            self.color_space.check_color(b, "Background")?;
            d.set("Background", numbers(b));
        }
        if let Some(b) = &self.bbox {
            if !b.is_finite() {
                return Err(bad("the shading BBox shall be finite"));
            }
            d.set("BBox", b.to_object());
        }
        if self.anti_alias {
            d.set("AntiAlias", true);
        }
        Ok(d)
    }

    /// Checks a colour function and returns its domain. Functions exclude
    /// Indexed colour spaces (8.7.4.4).
    fn function_domain(&self, f: &ColorFunction, inputs: usize) -> Result<Vec<[f64; 2]>> {
        if matches!(self.color_space, ColorSpace::Indexed { .. }) {
            return Err(bad("a shading with a function shall not use an Indexed colour space (8.7.4.4)"));
        }
        f.check(inputs, self.color_space.components())
    }

    /// Writes the shading as an indirect dictionary (Types 1 to 3) or stream
    /// (Types 4 to 7).
    pub(crate) fn write(&self, doc: &mut DocumentBuilder) -> Result<ObjectId> {
        let mesh = matches!(
            self.geometry,
            Geometry::Triangles(_) | Geometry::Lattice { .. } | Geometry::Coons(_) | Geometry::Tensor(_)
        );
        if self.mesh_function.is_some() && !mesh {
            return Err(bad("a mesh function applies to shading types 4 to 7 only"));
        }
        let (shading_type, coords, function, extend) = match &self.geometry {
            Geometry::FunctionBased { matrix, function } => {
                let domain = self.function_domain(function, 2)?;
                let mut d = self.common(doc, 1)?;
                if domain != [[0.0, 1.0]; 2] {
                    d.set("Domain", numbers(domain.as_flattened()));
                }
                if let Some(m) = matrix {
                    if !m.to_array().iter().all(|v| v.is_finite()) {
                        return Err(bad("the shading Matrix shall be finite"));
                    }
                    d.set("Matrix", numbers(&m.to_array()));
                }
                d.set("Function", function.write(doc)?);
                return Ok(doc.add_object(d));
            }
            Geometry::Axial { coords, function, extend } => (2, coords.as_slice(), function, extend),
            Geometry::Radial { coords, function, extend } => {
                if coords[2] < 0.0 || coords[5] < 0.0 {
                    return Err(bad("radial shading radii shall be non-negative (Table 80)"));
                }
                (3, coords.as_slice(), function, extend)
            }
            _ => return self.write_mesh(doc),
        };
        if !coords.iter().all(|v| v.is_finite()) {
            return Err(bad("shading coordinates shall be finite"));
        }
        let domain = self.function_domain(function, 1)?;
        let mut d = self.common(doc, shading_type)?.with("Coords", numbers(coords));
        if domain != [[0.0, 1.0]] {
            d.set("Domain", numbers(domain.as_flattened()));
        }
        d.set("Function", function.write(doc)?);
        d.set("Extend", Object::Array(vec![extend[0].into(), extend[1].into()]));
        Ok(doc.add_object(d))
    }

    fn write_mesh(&self, doc: &mut DocumentBuilder) -> Result<ObjectId> {
        let (coordinate_bits, component_bits) = self.mesh_bits;
        if !matches!(coordinate_bits, 8 | 16 | 24 | 32) || !matches!(component_bits, 8 | 16) {
            return Err(bad("mesh coordinates use 8, 16, 24 or 32 bits and components 8 or 16"));
        }
        // Colour data: components in the ranges of the space, or a parameter
        // in the domain of the function.
        let colors = match &self.mesh_function {
            Some(f) => self.function_domain(f, 1)?,
            None => {
                self.color_space.validate()?;
                self.color_space.ranges()
            }
        };
        let mut w = MeshWriter {
            bounds: self.bounds()?,
            colors,
            coordinate_bytes: usize::from(coordinate_bits / 8),
            component_bytes: usize::from(component_bits / 8),
            data: Vec::new(),
        };
        let mut columns = None;
        let shading_type = match &self.geometry {
            Geometry::Triangles(vertices) => {
                write_triangles(&mut w, vertices)?;
                4
            }
            Geometry::Lattice { columns: k, vertices } => {
                if *k < 2 || vertices.len() % k != 0 || vertices.len() < 2 * k {
                    return Err(bad("a lattice needs at least two complete rows of at least two vertices (Table 82)"));
                }
                columns = Some(*k);
                for v in vertices {
                    w.point(v.point);
                    w.color(&v.color)?;
                }
                5
            }
            Geometry::Coons(patches) => write_patches(&mut w, patches, 12).map(|()| 6)?,
            Geometry::Tensor(patches) => write_patches(&mut w, patches, 16).map(|()| 7)?,
            _ => return Err(bad("not a mesh shading")),
        };
        let decode: Vec<f64> = w.bounds.as_flattened().iter().chain(w.colors.as_flattened()).copied().collect();
        let mut d = self
            .common(doc, shading_type)?
            .with("BitsPerCoordinate", i64::from(coordinate_bits))
            .with("BitsPerComponent", i64::from(component_bits))
            .with("Decode", numbers(&decode));
        match columns {
            Some(k) => d.set("VerticesPerRow", k),
            None => d.set("BitsPerFlag", 8),
        }
        if let Some(f) = &self.mesh_function {
            d.set("Function", f.write(doc)?);
        }
        Ok(doc.add_stream(d, &w.data))
    }

    /// The intervals of x and y covered by the mesh's points.
    fn bounds(&self) -> Result<[[f64; 2]; 2]> {
        let points: Vec<(f64, f64)> = match &self.geometry {
            Geometry::Triangles(v) | Geometry::Lattice { vertices: v, .. } => v.iter().map(|v| v.point).collect(),
            Geometry::Coons(p) | Geometry::Tensor(p) => p.iter().flat_map(|p| p.points.iter().copied()).collect(),
            _ => Vec::new(),
        };
        if points.is_empty() {
            return Err(bad("the mesh is empty (8.7.4.5)"));
        }
        if !points.iter().all(|p| p.0.is_finite() && p.1.is_finite()) {
            return Err(bad("shading coordinates shall be finite"));
        }
        let interval = |get: fn(&(f64, f64)) -> f64| {
            let (low, high) = points
                .iter()
                .map(get)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| (low.min(v), high.max(v)));
            // An empty interval could not be decoded.
            if low < high { [low, high] } else { [low, low + 1.0] }
        };
        Ok([interval(|p| p.0), interval(|p| p.1)])
    }
}

/// Encodes mesh data. All fields are whole bytes, so no vertex or patch
/// needs padding.
struct MeshWriter {
    bounds: [[f64; 2]; 2],
    colors: Vec<[f64; 2]>,
    coordinate_bytes: usize,
    component_bytes: usize,
    data: Vec<u8>,
}

impl MeshWriter {
    /// Inverse of the `Decode` mapping of 8.9.5.2.
    fn value(&mut self, v: f64, [low, high]: [f64; 2], bytes: usize) {
        let max = ((1u64 << (8 * bytes)) - 1) as f64;
        let t = if high > low { (v - low) / (high - low) } else { 0.0 };
        let encoded = (t * max).round().clamp(0.0, max) as u32;
        self.data.extend_from_slice(&encoded.to_be_bytes()[4 - bytes..]);
    }

    fn flag(&mut self, edge: MeshEdge) {
        self.data.push(edge as u8);
    }

    fn point(&mut self, (x, y): (f64, f64)) {
        self.value(x, self.bounds[0], self.coordinate_bytes);
        self.value(y, self.bounds[1], self.coordinate_bytes);
    }

    fn color(&mut self, color: &[f64]) -> Result<()> {
        if color.len() != self.colors.len() || !color.iter().zip(&self.colors).all(|(v, r)| (r[0]..=r[1]).contains(v)) {
            return Err(bad(format!("mesh colour {color:?} does not fit the colour space or function domain")));
        }
        for (i, &v) in color.iter().enumerate() {
            self.value(v, self.colors[i], self.component_bytes);
        }
        Ok(())
    }
}

fn write_triangles(w: &mut MeshWriter, vertices: &[MeshVertex]) -> Result<()> {
    let mut at = 0;
    while let Some(v) = vertices.get(at) {
        let count = match v.edge {
            MeshEdge::New => 3,
            MeshEdge::Third => return Err(bad("triangle edge flags shall be 0, 1 or 2 (Table 81)")),
            _ if at == 0 => return Err(bad("the first vertex shall start a new triangle (8.7.4.5.5)")),
            _ => 1,
        };
        let Some(group) = vertices.get(at..at + count) else {
            return Err(bad("the mesh ends with an incomplete triangle (8.7.4.5.5)"));
        };
        for v in group {
            w.flag(if count == 3 { MeshEdge::New } else { v.edge });
            w.point(v.point);
            w.color(&v.color)?;
        }
        at += count;
    }
    Ok(())
}

/// Control points first, then the colours (Tables 84 and 85).
fn write_patches(w: &mut MeshWriter, patches: &[Patch], points: usize) -> Result<()> {
    for (i, p) in patches.iter().enumerate() {
        p.check(points, i == 0)?;
        w.flag(p.edge);
        p.points.iter().for_each(|&q| w.point(q));
        p.colors.iter().try_for_each(|c| w.color(c))?;
    }
    Ok(())
}

impl ContentBuilder {
    /// `sh`: paints a shading resource over the current clipping area (8.7.4.2).
    pub fn shade(&mut self, shading: &Name) -> &mut Self {
        if self.color_op() && self.page_op("sh") {
            self.name(shading);
            self.raw(b" sh\n");
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::Document;

    /// The written shading dictionary and the decoded stream data.
    fn written(s: &Shading) -> (Dictionary, Vec<u8>) {
        let mut doc = DocumentBuilder::new();
        doc.set_compress(false);
        let id = doc.add_shading(s).unwrap();
        doc.add_page(crate::builder::PageBuilder::new(Rect::a4())).unwrap();
        let bytes = doc.finish().unwrap();
        let read = Document::open(&bytes).unwrap();
        let body = read.file().get(id).unwrap().unwrap();
        (body.dictionary().unwrap().clone(), body.as_stream().map(|s| s.data.clone()).unwrap_or_default())
    }

    fn fails(s: &Shading) {
        assert!(s.write(&mut DocumentBuilder::new()).is_err(), "{s:?}");
    }

    fn red_blue() -> Function {
        Function::linear(&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0])
    }

    #[test]
    fn axial_and_radial() {
        let s = Shading::axial(ColorSpace::DeviceRgb, (0.0, 0.0), (100.0, 0.0), red_blue());
        let (d, _) = written(&s);
        assert_eq!(d.get_integer("ShadingType"), Some(2));
        assert_eq!(d.get_array("Extend").unwrap(), [Object::Boolean(true), Object::Boolean(true)]);
        assert!(!d.contains_key("Domain"), "default");
        let (d, _) = written(&s.clone().with_extend(false, true).with_background(&[0.0; 3]).with_bbox(Rect::a4()));
        assert_eq!(d.get_array("Extend").unwrap()[0], Object::Boolean(false));
        assert!(d.contains_key("Background") && d.contains_key("BBox"));
        // One function per component, and a domain other than 0 to 1.
        let each = |a: f64, b: f64| Function::Exponential {
            domain: [0.0, 2.0],
            c0: vec![a],
            c1: vec![b],
            n: 1.0,
            range: None,
        };
        let split = Shading::axial(
            ColorSpace::DeviceRgb,
            (0.0, 0.0),
            (1.0, 0.0),
            vec![each(0.0, 0.5), each(0.5, 0.0), each(0.2, 0.3)],
        );
        let (d, _) = written(&split);
        assert_eq!(d.get_array("Function").unwrap().len(), 3);
        assert_eq!(d.get_array("Domain").unwrap()[1], Object::Integer(2));

        let gray = || Function::linear(&[0.0], &[1.0]);
        let r = Shading::radial(ColorSpace::DeviceGray, (0.0, 0.0, 0.0), (0.0, 0.0, 50.0), gray());
        assert_eq!(written(&r).0.get_integer("ShadingType"), Some(3));
        fails(&Shading::axial(ColorSpace::DeviceCmyk, (0.0, 0.0), (1.0, 0.0), gray()));
        fails(&Shading::radial(ColorSpace::DeviceGray, (0.0, 0.0, -1.0), (0.0, 0.0, 5.0), gray()));
        fails(&Shading::axial(ColorSpace::DeviceGray, (f64::NAN, 0.0), (1.0, 0.0), gray()));
        fails(&Shading::axial(ColorSpace::DeviceRgb, (0.0, 0.0), (1.0, 0.0), vec![gray(), gray()]));
        fails(&Shading::axial(ColorSpace::DeviceGray, (0.0, 0.0), (1.0, 0.0), vec![]));
        fails(&Shading::axial(ColorSpace::Pattern(None), (0.0, 0.0), (1.0, 0.0), gray()));
        fails(&s.with_background(&[2.0, 0.0, 0.0]));
        let indexed = ColorSpace::Indexed { base: Box::new(ColorSpace::DeviceGray), lookup: vec![0, 255] };
        fails(&Shading::axial(indexed, (0.0, 0.0), (1.0, 0.0), gray()));
    }

    #[test]
    fn function_based_8_7_4_5_2() {
        let f = Function::calculator(&[[0.0, 2.0], [0.0, 1.0]], &[[0.0, 1.0]; 3], "{exch 2 div exch 0}").unwrap();
        let s = Shading::function_based(ColorSpace::DeviceRgb, Some(Matrix::scale(72.0, 72.0)), f.clone());
        let (d, _) = written(&s);
        assert_eq!(d.get_integer("ShadingType"), Some(1));
        assert_eq!(d.get_array("Domain").unwrap().len(), 4);
        assert_eq!(d.get_array("Matrix").unwrap().len(), 6);
        fails(&Shading::function_based(ColorSpace::DeviceRgb, None, red_blue()));
        fails(&s.with_mesh_function(red_blue()));
        fails(&Shading::axial(ColorSpace::DeviceRgb, (0.0, 0.0), (1.0, 0.0), f));
    }

    #[test]
    fn triangle_mesh_encoding_8_7_4_5_5() {
        let v = |x, y, c| MeshVertex::new(x, y, &[c]);
        let mut s = Shading::triangles(
            ColorSpace::DeviceGray,
            vec![
                v(0.0, 10.0, 0.0),
                v(100.0, 10.0, 1.0),
                v(0.0, 20.0, 0.5),
                MeshVertex::connected(MeshEdge::First, 100.0, 20.0, &[1.0]),
            ],
        );
        s.mesh_bits = (16, 8);
        let (d, data) = written(&s);
        assert_eq!(d.get_integer("ShadingType"), Some(4));
        assert_eq!(d.get_integer("BitsPerFlag"), Some(8));
        assert_eq!(d.get_array("Decode").unwrap(), [0, 100, 10, 20, 0, 1].map(Object::Integer));
        assert_eq!(
            data,
            [
                0, 0, 0, 0, 0, 0, //
                0, 255, 255, 0, 0, 255, //
                0, 0, 0, 255, 255, 128, //
                1, 255, 255, 255, 255, 255,
            ]
        );
        let mesh = |v: Vec<MeshVertex>| Shading::triangles(ColorSpace::DeviceGray, v);
        fails(&mesh(vec![]));
        fails(&mesh(vec![v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0)]));
        fails(&mesh(vec![MeshVertex::connected(MeshEdge::First, 0.0, 0.0, &[0.0]); 3]));
        let mut wrong = vec![v(0.0, 0.0, 0.0); 3];
        wrong.push(MeshVertex::connected(MeshEdge::Third, 0.0, 0.0, &[0.0]));
        fails(&mesh(wrong));
        fails(&mesh(vec![v(0.0, 0.0, 1.5); 3]));
        fails(&mesh(vec![MeshVertex::new(0.0, 0.0, &[0.0, 0.0]); 3]));
        fails(&mesh(vec![v(f64::INFINITY, 0.0, 0.0); 3]));
        s.mesh_bits = (12, 8);
        fails(&s);
    }

    #[test]
    fn lattice_and_mesh_function() {
        let vertices: Vec<MeshVertex> =
            (0..6).map(|i| MeshVertex::new(f64::from(i % 3), f64::from(i / 3), &[f64::from(i) / 5.0])).collect();
        let s = Shading::lattice(ColorSpace::DeviceRgb, 3, vertices.clone()).with_mesh_function(red_blue());
        let (d, data) = written(&s);
        assert_eq!(d.get_integer("ShadingType"), Some(5));
        assert_eq!(d.get_integer("VerticesPerRow"), Some(3));
        assert!(!d.contains_key("BitsPerFlag") && d.contains_key("Function"));
        assert_eq!(d.get_array("Decode").unwrap().len(), 6, "one parameter instead of three components");
        assert_eq!(data.len(), 6 * (3 + 3 + 2));
        fails(&Shading::lattice(ColorSpace::DeviceRgb, 3, vertices.clone()));
        fails(&Shading::lattice(ColorSpace::DeviceGray, 4, vertices.clone()));
        fails(&Shading::lattice(ColorSpace::DeviceGray, 6, vertices.clone()));
        fails(&Shading::lattice(ColorSpace::DeviceGray, 1, vertices));
    }

    #[test]
    fn patch_meshes_8_7_4_5_7() {
        let ring: Vec<(f64, f64)> = (0..12).map(|i| (f64::from(i), f64::from(i % 5))).collect();
        let gray: [&[f64]; 4] = [&[0.0], &[0.3], &[0.6], &[1.0]];
        let first = Patch::new(&ring, gray);
        let next = Patch::connected(MeshEdge::Second, &ring[4..], [&[0.1], &[0.2]]);
        let (d, data) = written(&Shading::coons(ColorSpace::DeviceGray, vec![first.clone(), next.clone()]));
        assert_eq!(d.get_integer("ShadingType"), Some(6));
        assert_eq!(data.len(), (1 + 12 * 6 + 4 * 2) + (1 + 8 * 6 + 2 * 2));
        assert_eq!(data[81], 2, "edge flag of the second patch");
        let tensor: Vec<(f64, f64)> = ring.iter().copied().chain([(5.0, 5.0); 4]).collect();
        let (d, data) = written(&Shading::tensor(ColorSpace::DeviceGray, vec![Patch::new(&tensor, gray)]));
        assert_eq!(d.get_integer("ShadingType"), Some(7));
        assert_eq!(data.len(), 1 + 16 * 6 + 4 * 2);
        fails(&Shading::coons(ColorSpace::DeviceGray, vec![next]));
        fails(&Shading::coons(ColorSpace::DeviceGray, vec![Patch::new(&tensor, gray)]));
        fails(&Shading::tensor(ColorSpace::DeviceGray, vec![first]));
        fails(&Shading::coons(ColorSpace::DeviceGray, vec![]));
    }
}
