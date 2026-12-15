//! Type 2 charstrings (Adobe Technical Note #5177): the programs that draw
//! the glyphs of CFF fonts.

use crate::reader::font_error;
use telchar_syntax::Result;
use std::collections::BTreeSet;
use std::ops::Range;

pub(crate) const RETURN: u8 = 11;
const ENDCHAR: u8 = 14;

/// Limits against programs that never end. The standard permits 10 nested
/// calls and 48 operands; some fonts need more.
const MAX_DEPTH: usize = 32;
const MAX_STACK: usize = 513;
const MAX_STEPS: usize = 1_000_000;

/// The subroutines that a charstring can call, as ranges of `data`.
pub(crate) struct Subroutines<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) global: &'a [Range<usize>],
    pub(crate) local: &'a [Range<usize>],
}

/// What is added to the number of a subroutine in a charstring.
pub(crate) fn bias(count: usize) -> i64 {
    match count {
        0..1240 => 107,
        1240..33900 => 1131,
        _ => 32768,
    }
}

/// A part of an outline, with absolute coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Segment {
    Move([f64; 2]),
    Line([f64; 2]),
    Curve([f64; 6]),
}

/// The result of a charstring.
#[derive(Debug, Clone, Default)]
pub(crate) struct Glyph {
    /// The difference to `nominalWidthX`, if given.
    width: Option<f64>,
    segments: Vec<Segment>,
    /// The subroutines that were called.
    pub(crate) global: BTreeSet<usize>,
    pub(crate) local: BTreeSet<usize>,
    /// For accented characters: the position of the accent, and the codes of
    /// the base and the accent in the standard encoding.
    pub(crate) parts: Option<(f64, f64, u8, u8)>,
}

impl Glyph {
    /// Adds the outline of another glyph, moved by (dx, dy).
    pub(crate) fn add(&mut self, other: &Self, dx: f64, dy: f64) {
        self.segments.extend(other.segments.iter().map(|s| match *s {
            Segment::Move([x, y]) => Segment::Move([x + dx, y + dy]),
            Segment::Line([x, y]) => Segment::Line([x + dx, y + dy]),
            Segment::Curve([a, b, c, d, e, f]) => Segment::Curve([a + dx, b + dy, c + dx, d + dy, e + dx, f + dy]),
        }));
    }

    /// The exact bounding box; `None` without an outline.
    pub(crate) fn bbox(&self) -> Option<[f64; 4]> {
        let mut bbox: Option<[f64; 4]> = None;
        let mut include = |[x, y]: [f64; 2]| {
            let [left, bottom, right, top] = bbox.unwrap_or([x, y, x, y]);
            bbox = Some([left.min(x), bottom.min(y), right.max(x), top.max(y)]);
        };
        let mut from = [0.0, 0.0];
        // The start of a contour counts when something is drawn from there.
        let mut start = None;
        for segment in &self.segments {
            match *segment {
                Segment::Move(p) => {
                    start = Some(p);
                    from = p;
                }
                Segment::Line(p) => {
                    start.take().into_iter().chain([p]).for_each(&mut include);
                    from = p;
                }
                Segment::Curve([a, b, c, d, e, f]) => {
                    start.take().into_iter().chain([[e, f]]).for_each(&mut include);
                    for t in extrema([from[0], a, c, e]).into_iter().chain(extrema([from[1], b, d, f])).flatten() {
                        include([bezier([from[0], a, c, e], t), bezier([from[1], b, d, f], t)]);
                    }
                    from = [e, f];
                }
            }
        }
        bbox
    }

    /// The outline as a charstring without subroutines and hints.
    pub(crate) fn to_charstring(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(width) = self.width {
            number(&mut out, width);
        }
        let mut at = [0.0, 0.0];
        for segment in &self.segments {
            let (points, operator): (&[f64], u8) = match segment {
                Segment::Move(p) => (p, 21),
                Segment::Line(p) => (p, 5),
                Segment::Curve(p) => (p, 8),
            };
            for &[x, y] in points.as_chunks::<2>().0 {
                number(&mut out, x - at[0]);
                number(&mut out, y - at[1]);
                at = [x, y];
            }
            out.push(operator);
        }
        out.push(ENDCHAR);
        out
    }
}

/// Where a coordinate of a curve has its extrema, between its ends.
fn extrema([p0, p1, p2, p3]: [f64; 4]) -> [Option<f64>; 2] {
    // The derivative is proportional to a t² + b t + c.
    let (a, b, c) = (p3 - 3.0 * p2 + 3.0 * p1 - p0, 2.0 * (p2 - 2.0 * p1 + p0), p1 - p0);
    let inside = |t: f64| (t > 0.0 && t < 1.0).then_some(t);
    if a.abs() < 1e-9 {
        return [inside(-c / b), None];
    }
    let root = (b * b - 4.0 * a * c).sqrt();
    [inside((-b + root) / (2.0 * a)), inside((-b - root) / (2.0 * a))]
}

fn bezier([p0, p1, p2, p3]: [f64; 4], t: f64) -> f64 {
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
}

/// Writes a number: an integer if possible, otherwise 16.16 fixed.
fn number(out: &mut Vec<u8>, value: f64) {
    let fixed = (value * 65536.0).round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    if fixed & 0xFFFF != 0 {
        out.push(255);
        out.extend(fixed.to_be_bytes());
        return;
    }
    let value = (fixed >> 16) as i16;
    if (-107..=107).contains(&value) {
        out.push((value + 139) as u8);
    } else {
        out.push(28);
        out.extend(value.to_be_bytes());
    }
}

#[derive(Default)]
struct State {
    glyph: Glyph,
    stack: Vec<f64>,
    at: [f64; 2],
    stems: usize,
    has_width: bool,
    storage: Vec<f64>,
}

impl State {
    fn pop(&mut self) -> Result<f64> {
        self.stack.pop().ok_or_else(|| font_error("charstring operator without operands"))
    }

    /// The first operator that clears the stack can have the width before
    /// its operands; `has_one` says whether it does.
    fn width(&mut self, has_one: bool) {
        if !self.has_width && has_one && !self.stack.is_empty() {
            self.glyph.width = Some(self.stack.remove(0));
        }
        self.has_width = true;
    }

    fn hints(&mut self) {
        self.width(self.stack.len() % 2 == 1);
        self.stems += self.stack.len() / 2;
        self.stack.clear();
    }

    fn step(&mut self, dx: f64, dy: f64) -> [f64; 2] {
        self.at = [self.at[0] + dx, self.at[1] + dy];
        self.at
    }

    fn move_by(&mut self, dx: f64, dy: f64) {
        let p = self.step(dx, dy);
        self.glyph.segments.push(Segment::Move(p));
        self.stack.clear();
    }

    fn line(&mut self, dx: f64, dy: f64) {
        let p = self.step(dx, dy);
        self.glyph.segments.push(Segment::Line(p));
    }

    fn lines(&mut self, args: &[f64]) {
        args.as_chunks::<2>().0.iter().for_each(|&[dx, dy]| self.line(dx, dy));
    }

    fn curve(&mut self, d: [f64; 6]) {
        let [a, b] = self.step(d[0], d[1]);
        let [c, e] = self.step(d[2], d[3]);
        let [f, g] = self.step(d[4], d[5]);
        self.glyph.segments.push(Segment::Curve([a, b, c, e, f, g]));
    }

    fn curves(&mut self, args: &[f64]) {
        args.as_chunks::<6>().0.iter().for_each(|&d| self.curve(d));
    }

    /// `hvcurveto` and `vhcurveto`: the tangents at the start and the end are
    /// horizontal and vertical in turn.
    fn alternating_curves(&mut self, args: &[f64], mut horizontal: bool) {
        let (chunks, rest) = args.as_chunks::<4>();
        for (i, &[a, b, c, d]) in chunks.iter().enumerate() {
            let last = if i + 1 == chunks.len() { rest.first().copied().unwrap_or(0.0) } else { 0.0 };
            self.curve(if horizontal { [a, 0.0, b, c, last, d] } else { [0.0, a, b, c, d, last] });
            horizontal = !horizontal;
        }
    }

    /// Operators that draw a path.
    fn draw(&mut self, operator: u8) {
        let args = std::mem::take(&mut self.stack);
        match operator {
            5 => self.lines(&args),
            8 => self.curves(&args),
            24 => {
                let (curves, line) = args.split_at(args.len().saturating_sub(2));
                self.curves(curves);
                self.lines(line);
            }
            25 => {
                let (lines, curve) = args.split_at(args.len().saturating_sub(6));
                self.lines(lines);
                self.curves(curve);
            }
            6 | 7 => {
                let mut horizontal = operator == 6;
                for d in args {
                    if horizontal {
                        self.line(d, 0.0)
                    } else {
                        self.line(0.0, d)
                    }
                    horizontal = !horizontal;
                }
            }
            26 | 27 => {
                // An additional operand is the other coordinate of the start.
                let (mut other, args) = match args.as_slice() {
                    [first, rest @ ..] if args.len() % 4 == 1 => (*first, rest),
                    all => (0.0, all),
                };
                for &[a, b, c, d] in args.as_chunks::<4>().0 {
                    self.curve(if operator == 27 { [a, other, b, c, d, 0.0] } else { [other, a, b, c, 0.0, d] });
                    other = 0.0;
                }
            }
            _ => self.alternating_curves(&args, operator == 31),
        }
    }

    fn flex(&mut self, operator: u8) -> Result<()> {
        let args = std::mem::take(&mut self.stack);
        let (first, second) = match (operator, args.as_slice()) {
            (34, &[a, b, c, d, e, f, g, ..]) => ([a, 0.0, b, c, d, 0.0], [e, 0.0, f, -c, g, 0.0]),
            (35, &[a, b, c, d, e, f, g, h, i, j, k, l, ..]) => ([a, b, c, d, e, f], [g, h, i, j, k, l]),
            (36, &[a, b, c, d, e, f, g, h, i, ..]) => ([a, b, c, d, e, 0.0], [f, 0.0, g, h, i, -(b + d + h)]),
            (37, &[a, b, c, d, e, f, g, h, i, j, k, ..]) => {
                let (dx, dy) = (a + c + e + g + i, b + d + f + h + j);
                // The last point returns to the start in one direction.
                let (x, y) = if dx.abs() > dy.abs() { (k, -dy) } else { (-dx, k) };
                ([a, b, c, d, e, f], [g, h, i, j, x, y])
            }
            _ => return Err(font_error("flex operator without its operands")),
        };
        self.curve(first);
        self.curve(second);
        Ok(())
    }

    fn arithmetic(&mut self, operator: u8) -> Result<()> {
        let truth = |b: bool| f64::from(u8::from(b));
        let value = match operator {
            // The obsolete dotsection.
            0 => {
                self.stack.clear();
                return Ok(());
            }
            18 => {
                self.pop()?;
                return Ok(());
            }
            5 => truth(self.pop()? == 0.0),
            9 => self.pop()?.abs(),
            14 => -self.pop()?,
            26 => self.pop()?.max(0.0).sqrt(),
            // Any number greater than 0 and at most 1 is random.
            23 => 0.5,
            20 => {
                let (i, v) = (self.pop()?, self.pop()?);
                if !(0.0..32.0).contains(&i) {
                    return Err(font_error("charstring storage out of range"));
                }
                self.storage.resize(32, 0.0);
                self.storage[i as usize] = v;
                return Ok(());
            }
            21 => {
                let i = self.pop()?;
                self.storage.get(i.max(0.0) as usize).copied().unwrap_or(0.0)
            }
            22 => {
                let (v2, v1, s2, s1) = (self.pop()?, self.pop()?, self.pop()?, self.pop()?);
                if v1 <= v2 { s1 } else { s2 }
            }
            27 => {
                let v = self.pop()?;
                self.stack.push(v);
                v
            }
            29 => {
                let i = self.pop()?.max(0.0) as usize;
                let at = self.stack.len().checked_sub(i + 1);
                let value = at.and_then(|at| self.stack.get(at)).copied();
                value.ok_or_else(|| font_error("charstring index out of range"))?
            }
            30 => {
                let (shift, n) = (self.pop()?, self.pop()?);
                let start = (n >= 0.0).then(|| self.stack.len().checked_sub(n as usize)).flatten();
                let part = &mut self.stack[start.ok_or_else(|| font_error("charstring roll out of range"))?..];
                if !part.is_empty() {
                    let shift = (shift as i64).rem_euclid(part.len() as i64) as usize;
                    part.rotate_right(shift);
                }
                return Ok(());
            }
            3 | 4 | 10 | 11 | 12 | 15 | 24 | 28 => {
                let (b, a) = (self.pop()?, self.pop()?);
                match operator {
                    3 => truth(a != 0.0 && b != 0.0),
                    4 => truth(a != 0.0 || b != 0.0),
                    10 => a + b,
                    11 => a - b,
                    12 if b == 0.0 => return Err(font_error("charstring divides by 0")),
                    12 => a / b,
                    15 => truth(a == b),
                    24 => a * b,
                    _ => {
                        self.stack.push(b);
                        a
                    }
                }
            }
            _ => return Err(font_error(format!("unknown charstring operator 12 {operator}"))),
        };
        // `dup` and `random` make the stack grow.
        if self.stack.len() >= MAX_STACK {
            return Err(font_error("too many operands in a charstring"));
        }
        self.stack.push(value);
        Ok(())
    }
}

/// Runs a charstring.
pub(crate) fn run(program: &[u8], subrs: &Subroutines<'_>) -> Result<Glyph> {
    let mut state = State::default();
    let mut calls: Vec<&[u8]> = Vec::new();
    let mut code = program;
    for _ in 0..MAX_STEPS {
        let Some((&b0, rest)) = code.split_first() else {
            // A subroutine without `return` ends as well.
            match calls.pop() {
                Some(caller) => code = caller,
                None => return Ok(state.glyph),
            }
            continue;
        };
        code = rest;
        let mut take = |n: usize| -> Result<&[u8]> {
            let (taken, rest) = code.split_at_checked(n).ok_or_else(|| font_error("truncated charstring"))?;
            code = rest;
            Ok(taken)
        };
        let operand = match b0 {
            28 => {
                let b = take(2)?;
                Some(f64::from(i16::from_be_bytes([b[0], b[1]])))
            }
            32..=246 => Some(f64::from(b0) - 139.0),
            247..=250 => Some((f64::from(b0) - 247.0) * 256.0 + f64::from(take(1)?[0]) + 108.0),
            251..=254 => Some((251.0 - f64::from(b0)) * 256.0 - f64::from(take(1)?[0]) - 108.0),
            255 => {
                let b = take(4)?;
                Some(f64::from(i32::from_be_bytes([b[0], b[1], b[2], b[3]])) / 65536.0)
            }
            _ => None,
        };
        if let Some(value) = operand {
            if state.stack.len() >= MAX_STACK {
                return Err(font_error("too many operands in a charstring"));
            }
            state.stack.push(value);
            continue;
        }
        match b0 {
            1 | 3 | 18 | 23 => state.hints(),
            19 | 20 => {
                state.hints();
                take(state.stems.div_ceil(8))?;
            }
            21 => {
                state.width(state.stack.len() > 2);
                let (dy, dx) = (state.pop()?, state.pop()?);
                state.move_by(dx, dy);
            }
            22 | 4 => {
                state.width(state.stack.len() > 1);
                let d = state.pop()?;
                if b0 == 22 { state.move_by(d, 0.0) } else { state.move_by(0.0, d) }
            }
            5..=8 | 24..=27 | 30 | 31 => state.draw(b0),
            10 | 29 => {
                let number = state.pop()? as i64;
                let (list, used) = if b0 == 10 {
                    (subrs.local, &mut state.glyph.local)
                } else {
                    (subrs.global, &mut state.glyph.global)
                };
                let number = usize::try_from(number + bias(list.len())).ok();
                let found = number.and_then(|n| Some((n, subrs.data.get(list.get(n)?.clone())?)));
                let (number, body) = found.ok_or_else(|| font_error("call of a missing subroutine"))?;
                used.insert(number);
                if calls.len() == MAX_DEPTH {
                    return Err(font_error("too many nested subroutines"));
                }
                calls.push(code);
                code = body;
            }
            RETURN => match calls.pop() {
                Some(caller) => code = caller,
                None => return Err(font_error("return outside of a subroutine")),
            },
            ENDCHAR => {
                state.width(matches!(state.stack.len(), 1 | 5));
                if let &[dx, dy, base, accent] = state.stack.as_slice() {
                    state.glyph.parts = Some((dx, dy, base as u8, accent as u8));
                }
                return Ok(state.glyph);
            }
            12 => match take(1)?[0] {
                operator @ 34..=37 => state.flex(operator)?,
                operator => state.arithmetic(operator)?,
            },
            _ => return Err(font_error(format!("unknown charstring operator {b0}"))),
        }
    }
    Err(font_error("a charstring does not end"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Subroutines<'static> = Subroutines { data: &[], global: &[], local: &[] };

    /// Numbers from -107 to 107 are operands; 1000 + x is the operator x.
    fn program(items: &[i32]) -> Vec<u8> {
        items.iter().map(|&i| if i >= 1000 { (i - 1000) as u8 } else { (i + 139) as u8 }).collect()
    }

    fn glyph(items: &[i32]) -> Glyph {
        run(&program(items), &NONE).unwrap()
    }

    #[test]
    fn paths() {
        use Segment::{Curve, Line, Move};
        // Width, stems and a mask, whose byte is not an operator.
        let g = glyph(&[7, 10, 20, 30, 40, 1018, 1, 2, 1019, 1014, 5, 6, 1021, 10, 20, 1006, 1, 2, 1005, 1014]);
        assert_eq!(g.width, Some(7.0));
        assert_eq!(g.segments, [Move([5.0, 6.0]), Line([15.0, 6.0]), Line([15.0, 26.0]), Line([16.0, 28.0])]);
        assert_eq!(g.bbox(), Some([5.0, 6.0, 16.0, 28.0]));
        let curves = |items: &[i32]| glyph(&[&[0, 1022], items, &[1014]].concat()).segments[1..].to_vec();
        assert_eq!(curves(&[1, 2, 3, 4, 5, 6, 1008]), [Curve([1.0, 2.0, 4.0, 6.0, 9.0, 12.0])]);
        assert_eq!(curves(&[1, 2, 3, 4, 5, 6, 7, 8, 1024])[1], Line([16.0, 20.0]));
        assert_eq!(curves(&[7, 8, 1, 2, 3, 4, 5, 6, 1025])[1], Curve([8.0, 10.0, 11.0, 14.0, 16.0, 20.0]));
        assert_eq!(curves(&[9, 1, 2, 3, 4, 1026]), [Curve([9.0, 1.0, 11.0, 4.0, 11.0, 8.0])]);
        assert_eq!(curves(&[9, 1, 2, 3, 4, 1027]), [Curve([1.0, 9.0, 3.0, 12.0, 7.0, 12.0])]);
        assert_eq!(
            curves(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 1031]),
            [Curve([1.0, 0.0, 3.0, 3.0, 3.0, 7.0]), Curve([3.0, 12.0, 9.0, 19.0, 17.0, 28.0])]
        );
        assert_eq!(curves(&[1, 2, 3, 4, 1030]), [Curve([0.0, 1.0, 2.0, 4.0, 6.0, 4.0])]);
        for (items, end) in [
            (&[1, 2, 3, 4, 5, 6, 7, 1012, 1034][..], [25.0, 0.0]),
            (&[1, 2, 3, 4, 5, 6, 1, 2, 3, 4, 5, 6, 50, 1012, 1035], [18.0, 24.0]),
            (&[1, 2, 3, 4, 5, 6, 7, 8, 9, 1012, 1036], [31.0, 0.0]),
            (&[9, 2, 9, 2, 9, 2, 9, 2, 9, 2, 7, 1012, 1037], [52.0, 0.0]),
            (&[2, 9, 2, 9, 2, 9, 2, 9, 2, 9, 7, 1012, 1037], [0.0, 52.0]),
        ] {
            let segments = curves(items);
            assert_eq!(segments.len(), 2);
            let Curve([.., x, y]) = segments[1] else { panic!() };
            assert_eq!([x, y], end, "{items:?}");
        }
    }

    #[test]
    fn bounding_boxes_are_exact() {
        // A curve reaches three quarters of the height of its controls.
        let g = glyph(&[0, 0, 1021, 0, 100, 60, 0, 0, -100, 1008, 1014]);
        assert_eq!(g.bbox(), Some([0.0, 0.0, 60.0, 75.0]));
        assert_eq!(glyph(&[1014]).bbox(), None);
        assert_eq!(glyph(&[50, 50, 1021, 1014]).bbox(), None);
    }

    #[test]
    fn arithmetic() {
        // Each leaves the x and y of a move.
        for (items, expected) in [
            (&[1, 7, 2, 1012, 1012][..], [1.0, 3.5]),
            (&[1, 2, 3, 1012, 1010], [1.0, 5.0]),
            (&[1, 2, 3, 1012, 1024], [1.0, 6.0]),
            (&[1, 2, 1012, 1028], [2.0, 1.0]),
            (&[4, 1012, 1027], [4.0, 4.0]),
            (&[4, 5, 1, 1012, 1029, 1012, 1010], [4.0, 9.0]),
            (&[1, 2, 3, 3, 1, 1012, 1030, 1012, 1018], [3.0, 1.0]),
            (&[8, 3, 4, 1, 2, 1012, 1022], [8.0, 3.0]),
            (&[8, 6, 3, 1012, 1020, 3, 1012, 1021], [8.0, 6.0]),
            (&[-4, 1012, 1009, 4, 1012, 1026], [4.0, 2.0]),
        ] {
            let mut items = items.to_vec();
            items.extend([1021, 1014]);
            assert_eq!(glyph(&items).segments, [Segment::Move(expected)], "{items:?}");
        }
    }

    #[test]
    fn charstrings_are_written() {
        let g =
            glyph(&[9, 1, 2, 1021, 107, 107, 107, 107, 1005, 1, 2, 3, 4, 5, 6, 1008, 1, 3, 1012, 1012, 0, 1005, 1014]);
        let again = run(&g.to_charstring(), &NONE).unwrap();
        assert_eq!(again.width, Some(9.0));
        assert_eq!(again.segments.len(), g.segments.len());
        let (a, b) = (g.bbox().unwrap(), again.bbox().unwrap());
        assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4), "{a:?} {b:?}");
    }

    #[test]
    fn damaged_charstrings() {
        for wrong in [
            &[1021][..],
            &[1011],
            &[1010],
            &[1, 1010],
            &[1028],
            &[1012],
            &[1012, 1099],
            &[1002],
            &[1, 2, 1019],
            &[1, 0, 1012, 1012],
            &[1, 1012, 1035],
            &[5, 1012, 1029],
            &[5, 1, 1012, 1030],
            &[1, 99, 1012, 1020],
        ] {
            assert!(run(&program(wrong), &NONE).is_err(), "{wrong:?}");
        }
        // A subroutine that calls itself.
        let body = program(&[-107, 1010, -107, 1010]);
        let range = 0..body.len();
        let subrs = Subroutines { data: &body, global: &[], local: std::slice::from_ref(&range) };
        assert!(run(&body, &subrs).is_err());
        assert!(run(&program(&[1, 1012, 1023]).repeat(600), &NONE).is_err(), "the stack overflows");
    }
}
