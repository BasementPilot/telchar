//! TrueType outlines: the records of the table `glyf` (ISO/IEC 14496-22).

use crate::outline::{Outline, Segment};
use crate::reader::{Reader, font_error};
use telchar_syntax::Result;

const MAX_DEPTH: usize = 16;
/// The most points of a glyph with its components.
const MAX_POINTS: usize = 200_000;
const MAX_COMPONENTS: usize = 10_000;

const WORDS: u16 = 0x0001;
const ARE_OFFSETS: u16 = 0x0002;
const ONE_SCALE: u16 = 0x0008;
const MORE: u16 = 0x0020;
const TWO_SCALES: u16 = 0x0040;
const MATRIX: u16 = 0x0080;
const INSTRUCTIONS: u16 = 0x0100;
const SCALED_OFFSET: u16 = 0x0800;

/// A point, which can be on the curve or control it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Point {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) on: bool,
}

/// A part of a composite glyph.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Component {
    flags: u16,
    pub(crate) glyph: u16,
    /// How far the part is moved, or the numbers of two points that shall
    /// coincide.
    pub(crate) args: [f64; 2],
    /// `[a b c d]`: x' = a x + c y, y' = b x + d y.
    matrix: [f64; 4],
}

impl Component {
    pub(crate) fn has_offset(&self) -> bool {
        self.flags & ARE_OFFSETS != 0
    }
}

/// A record of the table. Glyphs without an outline have no contours.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Shape {
    Simple {
        points: Vec<Point>,
        /// The number of points up to the end of each contour.
        ends: Vec<usize>,
        instructions: Vec<u8>,
        overlap: bool,
    },
    Composite {
        components: Vec<Component>,
        instructions: Vec<u8>,
    },
}

impl Shape {
    pub(crate) fn parse(data: &[u8]) -> Result<Self> {
        if data.is_empty() {
            return Ok(Self::Simple { points: Vec::new(), ends: Vec::new(), instructions: Vec::new(), overlap: false });
        }
        let mut r = Reader::new(data);
        let contours = r.i16()?;
        r.skip(8)?;
        // No other data have to follow then.
        if contours == 0 {
            return Self::parse(&[]);
        }
        if contours < 0 { Self::parse_composite(r) } else { Self::parse_simple(r, contours as usize) }
    }

    fn parse_simple(mut r: Reader<'_>, contours: usize) -> Result<Self> {
        let mut ends = Vec::with_capacity(contours);
        for _ in 0..contours {
            let end = usize::from(r.u16()?) + 1;
            if ends.last().is_some_and(|&last| end <= last) {
                return Err(font_error("the contours of a glyph are not in order"));
            }
            ends.push(end);
        }
        let count = ends.last().copied().unwrap_or(0);
        let length = r.u16()?;
        let instructions = r.bytes(usize::from(length))?.to_vec();
        let mut flags = Vec::with_capacity(count);
        while flags.len() < count {
            let flag = r.bytes(1)?[0];
            flags.push(flag);
            if flag & 8 != 0 {
                for _ in 0..r.bytes(1)?[0] {
                    flags.push(flag);
                }
            }
        }
        flags.truncate(count);
        let mut coordinates = |short: u8, same: u8| -> Result<Vec<f64>> {
            let mut value = 0i32;
            let mut read = |flag: &u8| {
                value += match (flag & short != 0, flag & same != 0) {
                    (true, positive) => {
                        let v = i32::from(r.bytes(1)?[0]);
                        if positive { v } else { -v }
                    }
                    (false, true) => 0,
                    (false, false) => i32::from(r.i16()?),
                };
                Ok(f64::from(value))
            };
            flags.iter().map(&mut read).collect()
        };
        let xs = coordinates(2, 16)?;
        let ys = coordinates(4, 32)?;
        let points = xs.iter().zip(&ys).zip(&flags).map(|((&x, &y), f)| Point { x, y, on: f & 1 != 0 }).collect();
        Ok(Self::Simple { points, ends, instructions, overlap: flags.first().is_some_and(|f| f & 0x40 != 0) })
    }

    fn parse_composite(mut r: Reader<'_>) -> Result<Self> {
        let mut components = Vec::new();
        loop {
            let flags = r.u16()?;
            let glyph = r.u16()?;
            let args = match (flags & WORDS != 0, flags & ARE_OFFSETS != 0) {
                (true, true) => [f64::from(r.i16()?), f64::from(r.i16()?)],
                (true, false) => [f64::from(r.u16()?), f64::from(r.u16()?)],
                (false, true) => [f64::from(r.bytes(1)?[0] as i8), f64::from(r.bytes(1)?[0] as i8)],
                (false, false) => [f64::from(r.bytes(1)?[0]), f64::from(r.bytes(1)?[0])],
            };
            let mut scale = || Ok::<f64, telchar_syntax::Error>(f64::from(r.i16()?) / 16384.0);
            let matrix = if flags & ONE_SCALE != 0 {
                let s = scale()?;
                [s, 0.0, 0.0, s]
            } else if flags & TWO_SCALES != 0 {
                [scale()?, 0.0, 0.0, scale()?]
            } else if flags & MATRIX != 0 {
                [scale()?, scale()?, scale()?, scale()?]
            } else {
                [1.0, 0.0, 0.0, 1.0]
            };
            components.push(Component { flags, glyph, args, matrix });
            if components.len() > MAX_COMPONENTS {
                return Err(font_error("a composite glyph has too many components"));
            }
            if flags & MORE == 0 {
                break;
            }
        }
        let instructions = if components.iter().any(|c| c.flags & INSTRUCTIONS != 0) {
            let length = r.u16()?;
            r.bytes(usize::from(length))?.to_vec()
        } else {
            Vec::new()
        };
        Ok(Self::Composite { components, instructions })
    }

    /// The record, with coordinates rounded to whole units. `bbox` is
    /// xMin, yMin, xMax, yMax. Fails if a point is too far away for the format,
    /// or too far from the one before.
    pub(crate) fn write(&self, bbox: [i16; 4]) -> Result<Vec<u8>> {
        let too_far = || font_error("the points of a glyph are too far apart");
        let mut out = Vec::new();
        let contours = match self {
            Self::Simple { ends, .. } if ends.is_empty() => return Ok(out),
            Self::Simple { ends, .. } => ends.len() as i16,
            Self::Composite { .. } => -1,
        };
        out.extend(contours.to_be_bytes());
        out.extend(bbox.iter().flat_map(|v| v.to_be_bytes()));
        match self {
            Self::Simple { points, ends, instructions, overlap } => {
                out.extend(ends.iter().flat_map(|&end| (end as u16).wrapping_sub(1).to_be_bytes()));
                out.extend((instructions.len() as u16).to_be_bytes());
                out.extend(instructions);
                let (mut xs, mut ys) = (Vec::new(), Vec::new());
                let mut last = [0i32; 2];
                for (i, point) in points.iter().enumerate() {
                    let mut flag = u8::from(point.on) | if *overlap && i == 0 { 0x40 } else { 0 };
                    let at = [round(point.x), round(point.y)];
                    for (axis, out) in [&mut xs, &mut ys].into_iter().enumerate() {
                        let (short, same) = ((2u8 << axis), (16u8 << axis));
                        match at[axis].saturating_sub(last[axis]) {
                            0 => flag |= same,
                            d @ 1..=255 => {
                                flag |= short | same;
                                out.push(d as u8);
                            }
                            d @ -255..=-1 => {
                                flag |= short;
                                out.push(-d as u8);
                            }
                            d => out.extend(i16::try_from(d).map_err(|_| too_far())?.to_be_bytes()),
                        }
                    }
                    last = at;
                    out.push(flag);
                }
                out.extend(xs);
                out.extend(ys);
            }
            Self::Composite { components, instructions } => {
                for c in components {
                    let args = c.args.map(round);
                    let possible = if c.has_offset() { -32768..=32767 } else { 0..=65535 };
                    if !args.iter().all(|a| possible.contains(a)) {
                        return Err(too_far());
                    }
                    let small = if c.has_offset() { -128..=127 } else { 0..=255 };
                    let is_small = args.iter().all(|a| small.contains(a));
                    out.extend((c.flags & !WORDS | if is_small { 0 } else { WORDS }).to_be_bytes());
                    out.extend(c.glyph.to_be_bytes());
                    for arg in args {
                        if is_small { out.push(arg as u8) } else { out.extend((arg as u16).to_be_bytes()) }
                    }
                    let [a, b, d, e] = c.matrix.map(|v| ((v * 16384.0).round() as i16).to_be_bytes());
                    if c.flags & ONE_SCALE != 0 {
                        out.extend(a);
                    } else if c.flags & TWO_SCALES != 0 {
                        out.extend([a, e].concat());
                    } else if c.flags & MATRIX != 0 {
                        out.extend([a, b, d, e].concat());
                    }
                }
                if components.iter().any(|c| c.flags & INSTRUCTIONS != 0) {
                    out.extend((instructions.len() as u16).to_be_bytes());
                    out.extend(instructions);
                }
            }
        }
        Ok(out)
    }
}

/// Rounds halves up, as fonts do.
pub(crate) fn round(value: f64) -> i32 {
    (value + 0.5).floor() as i32
}

/// The points of a glyph and the ends of its contours.
type Points = (Vec<Point>, Vec<usize>);

/// Follows the components of glyphs, whose records `data` returns.
fn flatten<'a>(
    glyph: u16,
    data: &dyn Fn(u16) -> Result<&'a [u8]>,
    depth: usize,
    components_left: &mut usize,
) -> Result<Points> {
    if depth > MAX_DEPTH {
        return Err(font_error("composite glyphs are nested too deeply"));
    }
    let components = match Shape::parse(data(glyph)?)? {
        Shape::Simple { points, ends, .. } => return Ok((points, ends)),
        Shape::Composite { components, .. } => components,
    };
    let (mut points, mut ends): Points = Default::default();
    for component in components {
        let left = components_left.checked_sub(1);
        *components_left = left.ok_or_else(|| font_error("a composite glyph has too many components"))?;
        let (mut part, part_ends) = flatten(component.glyph, data, depth + 1, components_left)?;
        let [a, b, c, d] = component.matrix;
        for p in &mut part {
            (p.x, p.y) = (a * p.x + c * p.y, b * p.x + d * p.y);
        }
        let [mut dx, mut dy] = component.args;
        if !component.has_offset() {
            let (Some(to), Some(from)) = (points.get(dx as usize), part.get(dy as usize)) else {
                return Err(font_error("a component of a glyph is aligned with a missing point"));
            };
            let (to, from): (&Point, &Point) = (to, from);
            (dx, dy) = (to.x - from.x, to.y - from.y);
        } else if component.flags & SCALED_OFFSET != 0 {
            (dx, dy) = (dx * a.hypot(b), dy * c.hypot(d));
        }
        if points.len() + part.len() > MAX_POINTS {
            return Err(font_error("a glyph has too many points"));
        }
        ends.extend(part_ends.iter().map(|end| end + points.len()));
        points.extend(part.iter().map(|p| Point { x: p.x + dx, y: p.y + dy, on: p.on }));
    }
    Ok((points, ends))
}

/// The outline of a glyph. `data` returns the records of glyphs.
pub(crate) fn outline<'a>(glyph: u16, data: &dyn Fn(u16) -> Result<&'a [u8]>) -> Result<Outline> {
    let (points, ends) = flatten(glyph, data, 0, &mut MAX_COMPONENTS.clone())?;
    let mut segments = Vec::new();
    let mut start = 0;
    for end in ends {
        contour(&points[start..end], &mut segments);
        start = end;
    }
    Ok(Outline { segments })
}

/// Between two points that are not on the curve there is one that is.
fn contour(points: &[Point], out: &mut Vec<Segment>) {
    let middle = |a: &Point, b: &Point| [(a.x + b.x) / 2.0, (a.y + b.y) / 2.0];
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return };
    let (start, rest) = match (first.on, last.on) {
        (true, _) => ([first.x, first.y], &points[1..]),
        (false, true) => ([last.x, last.y], &points[..points.len() - 1]),
        (false, false) => (middle(first, last), points),
    };
    if points.len() < 2 {
        return;
    }
    out.push(Segment::Move(start));
    let mut at = start;
    let curve = |at: &mut [f64; 2], c: &Point, to: [f64; 2]| {
        let toward = |p: [f64; 2]| [p[0] + (c.x - p[0]) * 2.0 / 3.0, p[1] + (c.y - p[1]) * 2.0 / 3.0];
        let ([a, b], [d, e]) = (toward(*at), toward(to));
        *at = to;
        Segment::Curve([a, b, d, e, to[0], to[1]])
    };
    let mut control: Option<&Point> = None;
    for p in rest {
        match (control.take(), p.on) {
            (None, true) => {
                at = [p.x, p.y];
                out.push(Segment::Line(at));
            }
            (None, false) => control = Some(p),
            (Some(c), true) => out.push(curve(&mut at, c, [p.x, p.y])),
            (Some(c), false) => {
                out.push(curve(&mut at, c, middle(c, p)));
                control = Some(p);
            }
        }
    }
    if let Some(c) = control {
        out.push(curve(&mut at, c, start));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f64, y: f64, on: bool) -> Point {
        Point { x, y, on }
    }

    #[test]
    fn simple_glyphs() {
        let shape = Shape::Simple {
            points: vec![
                point(0.0, 0.0, true),
                point(300.0, -400.0, true),
                point(310.0, -400.0, false),
                point(310.0, 10.0, true),
                point(5.0, 5.0, false),
                point(25.0, 5.0, false),
            ],
            ends: vec![4, 6],
            instructions: vec![1, 2, 3],
            overlap: true,
        };
        let data = shape.write([1, 2, 3, 4]).unwrap();
        assert_eq!(Shape::parse(&data).unwrap(), shape);
        let outline = outline(0, &|_| Ok(&data[..])).unwrap();
        // The second contour has no point on the curve.
        assert_eq!(outline.segments.len(), 3 + 3);
        assert_eq!(outline.segments[3], Segment::Move([15.0, 5.0]));
        assert_eq!(outline.bbox(), Some([0.0, -400.0, 310.0, 10.0]));
        assert_eq!(Shape::parse(&[]).unwrap().write([0; 4]).unwrap(), []);
        for n in 1..data.len() {
            assert!(Shape::parse(&data[..n]).is_err(), "{n}");
        }
    }

    #[test]
    fn composite_glyphs() {
        let square = Shape::Simple {
            points: [(0.0, 0.0), (10.0, 0.0), (10.0, 20.0), (0.0, 20.0)].map(|(x, y)| point(x, y, true)).to_vec(),
            ends: vec![4],
            instructions: Vec::new(),
            overlap: false,
        };
        let component = |flags: u16, args: [f64; 2], matrix: [f64; 4]| Component { flags, glyph: 0, args, matrix };
        let shape = Shape::Composite {
            components: vec![
                component(ARE_OFFSETS | MORE | WORDS, [300.0, -5.0], [1.0, 0.0, 0.0, 1.0]),
                component(ARE_OFFSETS | MORE | MATRIX | INSTRUCTIONS, [7.0, 8.0], [0.0, 1.0, -1.0, 0.0]),
                component(ARE_OFFSETS | MORE | TWO_SCALES | SCALED_OFFSET, [100.0, 50.0], [2.0 - 0.5, 0.0, 0.0, 0.5]),
                // The point 1 of this part shall be where the point 2 is.
                component(ONE_SCALE, [2.0, 1.0], [0.5, 0.0, 0.0, 0.5]),
            ],
            instructions: vec![9],
        };
        let (square, data) = (square.write([0; 4]).unwrap(), shape.write([0; 4]).unwrap());
        assert_eq!(Shape::parse(&data).unwrap(), shape);
        let (points, ends) = flatten(1, &|g| Ok(if g == 0 { &square[..] } else { &data[..] }), 0, &mut 10).unwrap();
        assert_eq!(ends, [4, 8, 12, 16]);
        let at = |i: usize| (points[i].x, points[i].y);
        assert_eq!((at(0), at(2)), ((300.0, -5.0), (310.0, 15.0)));
        assert_eq!((at(5), at(7)), ((7.0, 18.0), (-13.0, 8.0)));
        assert_eq!((at(8), at(10)), ((150.0, 25.0), (165.0, 35.0)));
        assert_eq!((at(13), at(12)), ((310.0, 15.0), (305.0, 15.0)));
        // A glyph that contains itself.
        assert!(outline(0, &|_| Ok(&data[..])).is_err());
    }

    #[test]
    fn points_that_the_format_cannot_hold() {
        let simple = |points: &[(f64, f64)]| {
            let points: Vec<Point> = points.iter().map(|&(x, y)| point(x, y, true)).collect();
            Shape::Simple { ends: vec![points.len()], points, instructions: Vec::new(), overlap: false }.write([0; 4])
        };
        assert!(simple(&[(-16384.0, 0.0), (16383.0, 0.0)]).is_ok());
        for points in [[(0.0, 0.0), (40000.0, 0.0)], [(-30000.0, 0.0), (30000.0, 0.0)], [(1e30, 0.0), (-1e30, 0.0)]] {
            assert!(simple(&points).is_err(), "{points:?}");
        }
        let composite = |flags, x| {
            let component = Component { flags, glyph: 0, args: [x, 0.0], matrix: [1.0, 0.0, 0.0, 1.0] };
            Shape::Composite { components: vec![component], instructions: Vec::new() }.write([0; 4])
        };
        assert!(composite(ARE_OFFSETS, 32767.0).is_ok() && composite(0, 65535.0).is_ok());
        assert!(composite(ARE_OFFSETS, 32768.0).is_err() && composite(0, -1.0).is_err());
    }

    #[test]
    fn glyphs_without_contours() {
        // Nothing has to follow the bounding box.
        assert_eq!(outline(0, &|_| Ok(&[0; 10])).unwrap(), Outline::default());
        assert_eq!(outline(0, &|_| Ok(&[0; 12])).unwrap(), Outline::default());
    }
}
