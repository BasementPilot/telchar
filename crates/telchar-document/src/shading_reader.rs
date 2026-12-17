//! Reading shadings (ISO 32000-2 8.7.4).

use crate::color::ColorSpace;
use crate::geometry::{Matrix, Rect};
use crate::reader::Document;
use crate::shading::{ColorFunction, Geometry, MeshEdge, MeshVertex, Patch, Shading};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Object, Result, Stream};

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// A shading of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawnShading {
    /// The shading. Coordinates and colours of meshes are decoded.
    pub shading: Shading,
    /// `Domain`: the part of the inputs of the function that is used. Empty
    /// for meshes.
    pub domain: Vec<[f64; 2]>,
}

/// Values of some bits, beginning with the highest ones.
struct Bits<'b> {
    data: &'b [u8],
    /// In bits.
    at: usize,
}

impl Bits<'_> {
    fn next(&mut self, count: u32) -> Option<u32> {
        let mut out = 0u64;
        for _ in 0..count {
            let byte = self.data.get(self.at / 8)?;
            out = out << 1 | u64::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        u32::try_from(out).ok()
    }

    /// The rest of a byte is not used.
    fn align(&mut self) {
        self.at = self.at.next_multiple_of(8);
    }
}

/// The data of a mesh, which is a sequence of points and colours.
struct Mesh<'b> {
    bits: Bits<'b>,
    coordinate: u32,
    component: u32,
    flag: u32,
    /// `Decode`: x, y, and the components.
    ranges: Vec<[f64; 2]>,
}

impl Mesh<'_> {
    fn value(&mut self, bits: u32, index: usize) -> Option<f64> {
        let greatest = ((1u64 << bits) - 1) as f64;
        let [low, high] = self.ranges[index];
        Some(low + f64::from(self.bits.next(bits)?) / greatest * (high - low))
    }

    fn edge(&mut self) -> Option<MeshEdge> {
        Some(match self.bits.next(self.flag)? & 3 {
            0 => MeshEdge::New,
            1 => MeshEdge::First,
            2 => MeshEdge::Second,
            _ => MeshEdge::Third,
        })
    }

    fn point(&mut self) -> Option<(f64, f64)> {
        Some((self.value(self.coordinate, 0)?, self.value(self.coordinate, 1)?))
    }

    fn color(&mut self) -> Option<Vec<f64>> {
        (2..self.ranges.len()).map(|i| self.value(self.component, i)).collect()
    }

    /// Without its edge flag. The next one begins at a whole byte.
    fn vertex(&mut self, edge: MeshEdge) -> Option<MeshVertex> {
        let (point, color) = (self.point()?, self.color()?);
        self.bits.align();
        Some(MeshVertex { edge, point, color })
    }

    /// Triangles (8.7.4.5.5). What is not complete at the end is left out.
    fn triangles(&mut self) -> Result<Vec<MeshVertex>> {
        let mut out: Vec<MeshVertex> = Vec::new();
        while let Some(edge) = self.edge() {
            if edge == MeshEdge::Third || (edge != MeshEdge::New && out.is_empty()) {
                return Err(bad("a vertex of a mesh has an edge flag that is not valid (Table 81)"));
            }
            let Some(vertex) = self.vertex(edge) else { break };
            let complete = out.len();
            out.push(vertex);
            if edge == MeshEdge::New {
                for _ in 0..2 {
                    // The flags of these two are ignored.
                    let Some(vertex) = self.edge().and_then(|_| self.vertex(edge)) else {
                        out.truncate(complete);
                        return Ok(out);
                    };
                    out.push(vertex);
                }
            }
        }
        Ok(out)
    }

    fn patches(&mut self, count: usize) -> Result<Vec<Patch>> {
        let mut out: Vec<Patch> = Vec::new();
        while let Some(edge) = self.edge() {
            let is_new = edge == MeshEdge::New;
            if !is_new && out.is_empty() {
                return Err(bad("the first patch of a mesh shall not be connected (8.7.4.5.7)"));
            }
            let (points, colors) = if is_new { (count, 4) } else { (count - 4, 2) };
            let points: Option<Vec<_>> = (0..points).map(|_| self.point()).collect();
            let colors: Option<Vec<_>> = (0..colors).map(|_| self.color()).collect();
            let (Some(points), Some(colors)) = (points, colors) else { break };
            self.bits.align();
            out.push(Patch { edge, points, colors });
        }
        Ok(out)
    }
}

impl Document<'_> {
    /// Reads a shading: a dictionary, a stream, or a reference to one.
    pub fn shading(&self, object: &Object) -> Result<DrawnShading> {
        let body = match object {
            Object::Reference(id) => self.file().get(*id)?,
            other => Some(other.clone().into()),
        };
        let (dict, stream) = match body {
            Some(IndirectBody::Stream(stream)) => (stream.dict.clone(), Some(stream)),
            Some(IndirectBody::Object(object)) => match self.file().resolve(&object)? {
                Object::Dictionary(dict) => (dict, None),
                _ => return Err(bad("a shading shall be a dictionary or a stream (8.7.4.3)")),
            },
            None => return Err(bad("a shading is missing (8.7.4.3)")),
        };
        let space = dict.get("ColorSpace").ok_or_else(|| bad("a shading shall have a colour space (Table 77)"))?;
        let color_space = self.color_space(space)?;
        if matches!(color_space, ColorSpace::Pattern(_)) {
            return Err(bad("a shading shall not use a Pattern colour space (Table 77)"));
        }
        let functions = self.shading_functions(&dict, color_space.components())?;
        let has_function = functions.is_some();
        if has_function && matches!(color_space, ColorSpace::Indexed { .. }) {
            return Err(bad("a shading with a function shall not use an Indexed colour space (8.7.4.4)"));
        }
        let needed = || functions.clone().ok_or_else(|| bad("a shading needs the entry Function (8.7.4.5)"));
        let pairs = |key: &str, default: &[[f64; 2]]| -> Result<Vec<[f64; 2]>> {
            let Some(values) = self.shading_numbers(&dict, key)? else { return Ok(default.to_vec()) };
            match values.as_chunks::<2>() {
                (pairs, []) if pairs.len() == default.len() => Ok(pairs.to_vec()),
                _ => Err(bad(format!("{key} of a shading shall have {} pairs (8.7.4.5)", default.len()))),
            }
        };
        let coordinates = |count: usize| {
            let values = self.shading_numbers(&dict, "Coords")?.filter(|c| c.len() == count);
            values.ok_or_else(|| bad(format!("Coords of the shading shall have {count} numbers (8.7.4.5)")))
        };
        let extend = || -> Result<[bool; 2]> {
            let items = dict.get("Extend").map(|o| self.file().resolve(o)).transpose()?;
            let items = items.as_ref().and_then(Object::as_array).unwrap_or_default();
            let mut out = [false; 2];
            for (out, item) in out.iter_mut().zip(items) {
                *out = self.file().resolve(item)? == Object::Boolean(true);
            }
            Ok(out)
        };
        let kind = self.shading_integer(&dict, "ShadingType")?;
        let mut domain = Vec::new();
        let geometry = match (kind, &stream) {
            (1, _) => {
                domain = pairs("Domain", &[[0.0, 1.0]; 2])?;
                let matrix = match self.shading_numbers(&dict, "Matrix")?.as_deref() {
                    None => None,
                    Some(&[a, b, c, d, e, f]) => Some(Matrix { a, b, c, d, e, f }),
                    Some(_) => return Err(bad("Matrix of a shading shall have six numbers (Table 78)")),
                };
                Geometry::FunctionBased { matrix, function: needed()? }
            }
            (2, _) => {
                domain = pairs("Domain", &[[0.0, 1.0]])?;
                let c = coordinates(4)?;
                Geometry::Axial { coords: [c[0], c[1], c[2], c[3]], function: needed()?, extend: extend()? }
            }
            (3, _) => {
                domain = pairs("Domain", &[[0.0, 1.0]])?;
                let c = coordinates(6)?;
                if c[2] < 0.0 || c[5] < 0.0 {
                    return Err(bad("the radii of a shading shall not be negative (Table 80)"));
                }
                let coords = [c[0], c[1], c[2], c[3], c[4], c[5]];
                Geometry::Radial { coords, function: needed()?, extend: extend()? }
            }
            (4..=7, Some(stream)) => self.mesh(&dict, stream, kind, &color_space, has_function)?,
            (4..=7, None) => return Err(bad("a mesh shall be a stream (8.7.4.3)")),
            _ => return Err(bad(format!("{kind} is not a type of shadings (Table 77)"))),
        };
        let background = self.shading_numbers(&dict, "Background")?;
        let bbox = match self.shading_numbers(&dict, "BBox")?.as_deref() {
            Some(&[a, b, c, d]) => Some(Rect::new(a, b, c, d)),
            _ => None,
        };
        let is_mesh = kind >= 4;
        let shading = Shading {
            background: background.filter(|b| b.len() == color_space.components()),
            color_space,
            geometry,
            mesh_function: functions.filter(|_| is_mesh),
            bbox,
            anti_alias: dict.get("AntiAlias") == Some(&Object::Boolean(true)),
            mesh_bits: (32, 16),
        };
        Ok(DrawnShading { shading, domain })
    }

    fn mesh(
        &self,
        dict: &Dictionary,
        stream: &Stream,
        kind: i64,
        space: &ColorSpace,
        has_function: bool,
    ) -> Result<Geometry> {
        let data = self.stream_data(stream)?;
        let bits = |key: &str, allowed: &[u32]| {
            let value = u32::try_from(self.shading_integer(dict, key)?).ok().filter(|v| allowed.contains(v));
            value.ok_or_else(|| bad(format!("{key} of a mesh is not valid (Table 81)")))
        };
        let ranges = self.shading_numbers(dict, "Decode")?.unwrap_or_default();
        let count = 2 + if has_function { 1 } else { space.components() };
        // Some programs write more pairs than necessary.
        let ranges: Vec<[f64; 2]> = ranges.as_chunks::<2>().0.iter().copied().take(count).collect();
        if ranges.len() != count {
            return Err(bad(format!("Decode of a mesh shall have {count} pairs (Table 81)")));
        }
        let mut mesh = Mesh {
            bits: Bits { data: &data, at: 0 },
            coordinate: bits("BitsPerCoordinate", &[1, 2, 4, 8, 12, 16, 24, 32])?,
            component: bits("BitsPerComponent", &[1, 2, 4, 8, 12, 16])?,
            flag: if kind == 5 { 0 } else { bits("BitsPerFlag", &[2, 4, 8])? },
            ranges,
        };
        Ok(match kind {
            4 => Geometry::Triangles(mesh.triangles()?),
            5 => {
                let columns = usize::try_from(self.shading_integer(dict, "VerticesPerRow")?).ok().filter(|c| *c >= 2);
                let columns = columns.ok_or_else(|| bad("VerticesPerRow shall be at least 2 (Table 82)"))?;
                let mut vertices: Vec<MeshVertex> = std::iter::from_fn(|| mesh.vertex(MeshEdge::New)).collect();
                vertices.truncate(vertices.len() / columns * columns);
                Geometry::Lattice { columns, vertices }
            }
            6 => Geometry::Coons(mesh.patches(12)?),
            _ => Geometry::Tensor(mesh.patches(16)?),
        })
    }

    fn shading_functions(&self, dict: &Dictionary, components: usize) -> Result<Option<ColorFunction>> {
        let Some(object) = dict.get("Function") else { return Ok(None) };
        let functions = match self.file().resolve(object)? {
            Object::Null => return Ok(None),
            Object::Array(items) => items.iter().map(|o| self.function(o)).collect::<Result<Vec<_>>>()?,
            _ => vec![self.function(object)?],
        };
        if functions.iter().map(crate::function::Function::outputs).sum::<usize>() != components {
            return Err(bad("the functions of a shading shall return one value per colour component (8.7.4.5)"));
        }
        Ok(Some(functions.into()))
    }

    fn shading_numbers(&self, dict: &Dictionary, key: &str) -> Result<Option<Vec<f64>>> {
        let Some(object) = dict.get(key) else { return Ok(None) };
        let Object::Array(items) = self.file().resolve(object)? else { return Ok(None) };
        let number = |o: &Object| {
            let value = self.file().resolve(o)?.as_number().filter(|v| v.is_finite());
            value.ok_or_else(|| bad(format!("{key} of a shading shall consist of numbers (8.7.4.5)")))
        };
        items.iter().map(number).collect::<Result<_>>().map(Some)
    }

    fn shading_integer(&self, dict: &Dictionary, key: &str) -> Result<i64> {
        let value = dict.get(key).map(|o| self.file().resolve(o)).transpose()?;
        value.and_then(|v| v.as_integer()).ok_or_else(|| bad(format!("a shading needs the entry {key} (8.7.4.5)")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::{DocumentBuilder, PageBuilder};
    use crate::function::Function;

    fn read(shading: &Shading) -> DrawnShading {
        let mut doc = DocumentBuilder::new();
        let id = doc.add_shading(shading).unwrap();
        doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
        let bytes = doc.finish().unwrap();
        Document::open(&bytes).unwrap().shading(&id.into()).unwrap()
    }

    fn red_blue() -> Function {
        Function::linear(&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0])
    }

    #[test]
    fn what_was_written_is_read() {
        let matrix = Some(Matrix { a: 2.0, b: 0.0, c: 0.0, d: 3.0, e: 4.0, f: 5.0 });
        let source = "{ 0 }";
        let field = Function::calculator(&[[0.0, 1.0]; 2], &[[0.0, 1.0]; 3], source).unwrap();
        for shading in [
            Shading::function_based(ColorSpace::DeviceRgb, matrix, field),
            Shading::axial(ColorSpace::DeviceRgb, (1.0, 2.0), (3.0, 4.0), red_blue())
                .with_extend(false, true)
                .with_background(&[0.0, 1.0, 0.0])
                .with_bbox(Rect::new(1.0, 2.0, 3.0, 4.0)),
            Shading::radial(ColorSpace::DeviceRgb, (0.0, 0.0, 1.0), (5.0, 0.0, 2.0), red_blue()),
        ] {
            let drawn = read(&shading);
            assert_eq!(drawn.shading.geometry, shading.geometry);
            assert_eq!((drawn.shading.background, drawn.shading.bbox), (shading.background, shading.bbox));
            assert!(drawn.domain.iter().all(|d| *d == [0.0, 1.0]));
        }
    }

    fn near(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn meshes() {
        let vertex = |x, y, v| MeshVertex::new(x, y, &[v, 0.0, 1.0 - v]);
        let mut triangles = vec![vertex(0.0, 0.0, 0.0), vertex(9.0, 0.0, 0.5), vertex(0.0, 9.0, 1.0)];
        triangles.push(MeshVertex::connected(MeshEdge::Second, 5.0, 5.0, &[0.0, 1.0, 0.0]));
        let same = |a: &[MeshVertex], b: &[MeshVertex]| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    a.edge == b.edge
                        && near(&[a.point.0, a.point.1], &[b.point.0, b.point.1])
                        && near(&a.color, &b.color)
                })
        };
        match read(&Shading::triangles(ColorSpace::DeviceRgb, triangles.clone())).shading.geometry {
            Geometry::Triangles(read) => assert!(same(&read, &triangles), "{read:?}"),
            other => panic!("{other:?}"),
        }
        let lattice: Vec<_> = (0..6).map(|i| vertex(f64::from(i % 3), f64::from(i / 3), f64::from(i) / 5.0)).collect();
        match read(&Shading::lattice(ColorSpace::DeviceRgb, 3, lattice.clone())).shading.geometry {
            Geometry::Lattice { columns: 3, vertices } => assert!(same(&vertices, &lattice)),
            other => panic!("{other:?}"),
        }
        // With a function, there is one value for each corner.
        let points: Vec<(f64, f64)> = (0..16).map(|i| (f64::from(i), f64::from(i * i))).collect();
        let first = |count: usize| Patch::new(&points[..count], [&[0.0], &[0.2], &[0.4], &[1.0]]);
        let second = |count: usize| Patch::connected(MeshEdge::Third, &points[4..count], [&[0.1], &[0.9]]);
        for count in [12, 16] {
            let patches = vec![first(count), second(count)];
            let shading = if count == 12 {
                Shading::coons(ColorSpace::DeviceRgb, patches.clone())
            } else {
                Shading::tensor(ColorSpace::DeviceRgb, patches.clone())
            };
            let drawn = read(&shading.with_mesh_function(red_blue())).shading;
            assert!(drawn.mesh_function.is_some());
            let (Geometry::Coons(read) | Geometry::Tensor(read)) = drawn.geometry else { panic!() };
            assert_eq!(read.len(), 2);
            for (a, b) in read.iter().zip(&patches) {
                assert_eq!((a.edge, a.points.len()), (b.edge, b.points.len()));
                assert!(a.points.iter().zip(&b.points).all(|(a, b)| near(&[a.0, a.1], &[b.0, b.1])));
                assert!(a.colors.iter().zip(&b.colors).all(|(a, b)| near(a, b)));
            }
        }
    }

    /// Values that do not fill whole bytes.
    #[test]
    fn small_values() {
        // Flag (2 bits), x and y (4 bits), gray (2 bits): 12 bits and 4 more.
        let data = [0b0000_0000, 0b0000_0000, 0b0011_1100, 0b0001_0000, 0b0000_0011, 0b1111_0000, 0b0111_1111];
        let mut bits = Bits { data: &data, at: 0 };
        assert_eq!((bits.next(2), bits.next(4), bits.next(6)), (Some(0), Some(0), Some(0)));
        bits.align();
        assert_eq!((bits.next(2), bits.next(4)), (Some(0), Some(15)));
        let ranges = vec![[0.0, 15.0], [0.0, 30.0], [0.0, 1.0]];
        let mut mesh = Mesh { bits: Bits { data: &data, at: 0 }, coordinate: 4, component: 2, flag: 2, ranges };
        let vertices = mesh.triangles().unwrap();
        // The fourth vertex is not complete.
        assert_eq!(vertices.len(), 3);
        assert_eq!((vertices[1].point, vertices[1].color[0]), ((15.0, 0.0), 1.0 / 3.0));
        assert_eq!((vertices[2].point, vertices[2].color[0]), ((0.0, 30.0), 1.0));
    }

    #[test]
    fn damaged_shadings() {
        let source = |entries: &str| telchar_syntax::parse_object(format!("<<{entries}>>").as_bytes()).unwrap();
        let mut doc = DocumentBuilder::new();
        doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
        let bytes = doc.finish().unwrap();
        let doc = Document::open(&bytes).unwrap();
        let function = "/Function<</FunctionType 2/Domain[0 1]/C0[0]/C1[1]/N 1>>";
        let good = format!("/ShadingType 2/ColorSpace/DeviceGray/Coords[0 0 1 1]{function}");
        assert!(doc.shading(&source(&good)).is_ok());
        for wrong in [
            String::new(),
            good.replace("DeviceGray", "DeviceRGB"),
            good.replace("DeviceGray", "Pattern"),
            good.replace("[0 0 1 1]", "[0 0 1]"),
            good.replace("Type 2", "Type 3"),
            good.replace("ShadingType 2", "ShadingType 4"),
            good.replace("ShadingType 2", "ShadingType 8"),
            good.replace("/Function<<", "/Other<<"),
            format!("{good}/Domain[0 1 2]"),
        ] {
            assert!(doc.shading(&source(&wrong)).is_err(), "{wrong}");
        }
        assert!(doc.shading(&Object::Integer(1)).is_err());
    }
}
