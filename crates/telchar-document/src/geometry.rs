//! Rectangles (ISO 32000-2 7.9.5) and transformation matrices (8.3.3, 8.3.4).

use telchar_syntax::{Error, ErrorKind, Object, Result};

/// A rectangle `[llx lly urx ury]` in default user space units (7.9.5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Lower-left x.
    pub llx: f64,
    /// Lower-left y.
    pub lly: f64,
    /// Upper-right x.
    pub urx: f64,
    /// Upper-right y.
    pub ury: f64,
}

impl Rect {
    /// Creates a rectangle from two diagonally opposite corners, normalised so
    /// that `ll` is the lower-left corner.
    #[must_use]
    pub fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        Self { llx: x1.min(x2), lly: y1.min(y2), urx: x1.max(x2), ury: y1.max(y2) }
    }

    /// A rectangle at the origin with the given size.
    #[must_use]
    pub fn from_size(width: f64, height: f64) -> Self {
        Self::new(0.0, 0.0, width, height)
    }

    /// ISO 216 A4 portrait, 210 mm x 297 mm.
    #[must_use]
    pub fn a4() -> Self {
        Self::from_size(mm(210.0), mm(297.0))
    }

    /// ISO 216 A5 portrait, 148 mm x 210 mm.
    #[must_use]
    pub fn a5() -> Self {
        Self::from_size(mm(148.0), mm(210.0))
    }

    /// US Letter, 8.5 in x 11 in.
    #[must_use]
    pub fn letter() -> Self {
        Self::from_size(612.0, 792.0)
    }

    /// The same rectangle rotated by 90 degrees (width and height swapped).
    #[must_use]
    pub fn landscape(self) -> Self {
        Self::new(self.llx, self.lly, self.llx + self.height(), self.lly + self.width())
    }

    /// Width.
    #[must_use]
    pub fn width(&self) -> f64 {
        self.urx - self.llx
    }

    /// Height.
    #[must_use]
    pub fn height(&self) -> f64 {
        self.ury - self.lly
    }

    /// The PDF array form.
    #[must_use]
    pub fn to_object(&self) -> Object {
        Object::Array(vec![number(self.llx), number(self.lly), number(self.urx), number(self.ury)])
    }

    /// Parses an array of four numbers. The corners may be given in any order (7.9.5).
    pub fn from_object(obj: &Object) -> Result<Self> {
        let bad = || Error::new(ErrorKind::InvalidDocument, "a rectangle shall be an array of four numbers");
        let items = obj.as_array().ok_or_else(bad)?;
        let [a, b, c, d] = items else { return Err(bad()) };
        let n = |o: &Object| o.as_number().ok_or_else(bad);
        Ok(Self::new(n(a)?, n(b)?, n(c)?, n(d)?))
    }

    /// Whether all coordinates are finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        [self.llx, self.lly, self.urx, self.ury].iter().all(|v| v.is_finite())
    }
}

/// Millimetres to default user space units (1/72 inch).
#[must_use]
pub fn mm(value: f64) -> f64 {
    value * 72.0 / 25.4
}

/// An integral value becomes an integer object, anything else a real.
#[must_use]
pub fn number(v: f64) -> Object {
    if v.fract() == 0.0 && v.abs() < 1e15 { Object::Integer(v as i64) } else { Object::Real(v) }
}

/// An array of numbers.
pub(crate) fn numbers(v: &[f64]) -> Object {
    Object::Array(v.iter().map(|&x| number(x)).collect())
}

/// Whether `[min, max]` is a finite interval with min <= max.
pub(crate) fn is_increasing(interval: &[f64; 2]) -> bool {
    interval[0].is_finite() && interval[1].is_finite() && interval[0] <= interval[1]
}

/// A transformation matrix `[a b c d e f]` (8.3.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix {
    /// a
    pub a: f64,
    /// b
    pub b: f64,
    /// c
    pub c: f64,
    /// d
    pub d: f64,
    /// e (x translation)
    pub e: f64,
    /// f (y translation)
    pub f: f64,
}

impl Matrix {
    /// The identity matrix.
    pub const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    /// Translation by (tx, ty) (8.3.4).
    #[must_use]
    pub fn translate(tx: f64, ty: f64) -> Self {
        Self { e: tx, f: ty, ..Self::IDENTITY }
    }

    /// Scaling by (sx, sy).
    #[must_use]
    pub fn scale(sx: f64, sy: f64) -> Self {
        Self { a: sx, d: sy, ..Self::IDENTITY }
    }

    /// Counter-clockwise rotation by `radians`.
    #[must_use]
    pub fn rotate(radians: f64) -> Self {
        let (s, c) = radians.sin_cos();
        Self { a: c, b: s, c: -s, d: c, e: 0.0, f: 0.0 }
    }

    /// `self` followed by `other` (matrix product `self x other`, 8.3.4).
    #[must_use]
    pub fn then(&self, other: &Self) -> Self {
        Self {
            a: self.a * other.a + self.b * other.c,
            b: self.a * other.b + self.b * other.d,
            c: self.c * other.a + self.d * other.c,
            d: self.c * other.b + self.d * other.d,
            e: self.e * other.a + self.f * other.c + other.e,
            f: self.e * other.b + self.f * other.d + other.f,
        }
    }

    /// Transforms a point.
    #[must_use]
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    /// The matrix that undoes this one, if there is one.
    #[must_use]
    pub fn inverse(&self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        let inverse = Self {
            a: self.d / det,
            b: -self.b / det,
            c: -self.c / det,
            d: self.a / det,
            e: (self.c * self.f - self.d * self.e) / det,
            f: (self.b * self.e - self.a * self.f) / det,
        };
        (det != 0.0 && inverse.to_array().iter().all(|v| v.is_finite())).then_some(inverse)
    }

    /// The six components.
    #[must_use]
    pub fn to_array(&self) -> [f64; 6] {
        [self.a, self.b, self.c, self.d, self.e, self.f]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_normalises_and_round_trips() {
        let r = Rect::new(612.0, 792.0, 0.0, 0.0);
        assert_eq!(r, Rect::letter());
        assert_eq!(Rect::from_object(&r.to_object()).unwrap(), r);
        assert_eq!(r.to_object(), Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]));
        assert!(Rect::from_object(&Object::Array(vec![1.into(), 2.into(), 3.into()])).is_err());
        assert!(Rect::from_object(&Object::Integer(1)).is_err());
    }

    #[test]
    fn paper_sizes() {
        let a4 = Rect::a4();
        assert!((a4.width() - 595.2756).abs() < 1e-3);
        assert!((a4.height() - 841.8898).abs() < 1e-3);
        let l = a4.landscape();
        assert_eq!((l.width(), l.height()), (a4.height(), a4.width()));
    }

    #[test]
    fn matrix_composition_8_3_4() {
        // Translate then scale: a point at the origin moves to (tx*sx, ty*sy).
        let m = Matrix::translate(10.0, 20.0).then(&Matrix::scale(2.0, 3.0));
        assert_eq!(m.apply(0.0, 0.0), (20.0, 60.0));
        let r = Matrix::rotate(std::f64::consts::FRAC_PI_2);
        let (x, y) = r.apply(1.0, 0.0);
        assert!(x.abs() < 1e-12 && (y - 1.0).abs() < 1e-12);
        assert_eq!(Matrix::IDENTITY.then(&m), m);
        let skewed = Matrix { a: 2.0, b: 1.0, c: -1.0, d: 3.0, e: 5.0, f: 7.0 };
        let (x, y) = skewed.apply(4.0, -2.0);
        let (x, y) = skewed.inverse().unwrap().apply(x, y);
        assert!((x - 4.0).abs() < 1e-12 && (y + 2.0).abs() < 1e-12);
        assert_eq!(Matrix::scale(0.0, 1.0).inverse(), None);
    }
}
