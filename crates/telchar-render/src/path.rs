//! Paths that many items have (ISO 32000-2 8.5.2).

use crate::changes::{hash_numbers, hash_of};
use std::hash::Hasher;
use std::rc::Rc;
pub(crate) use telchar_document::coverage::path::{Path, Point, Step, extent, scale_of};
use telchar_fonts::Outline;

/// A path that many items can have, with what is calculated only once.
#[derive(Debug)]
pub(crate) struct SharedPath {
    path: Path,
    /// Equal paths have the same.
    pub(crate) hash: u64,
    /// Around all points. `None` if there are none.
    pub(crate) extent: Option<[f64; 4]>,
    /// Whether it is the outline of a glyph, which is often painted again.
    pub(crate) is_glyph: bool,
}

impl std::ops::Deref for SharedPath {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

/// What only pictures need of paths.
pub(crate) trait PathExt {
    fn shared(self) -> Rc<SharedPath>;

    /// The outline of a glyph.
    fn glyph(outline: &Outline) -> Rc<SharedPath>;
}

impl PathExt for Path {
    fn shared(self) -> Rc<SharedPath> {
        Rc::new(measured(self))
    }

    /// The outline of a glyph.
    fn glyph(outline: &Outline) -> Rc<SharedPath> {
        Rc::new(SharedPath { is_glyph: true, ..measured(Path::of_outline(outline)) })
    }
}

fn measured(path: Path) -> SharedPath {
    let mut points: Vec<Point> = Vec::with_capacity(path.steps.len());
    let hash = hash_of(|to| {
        for step in &path.steps {
            let start = points.len();
            match *step {
                Step::Move(p) => points.push(p),
                Step::Line(p) => points.push(p),
                Step::Curve(a, b, c) => points.extend([a, b, c]),
                Step::Close => {}
            }
            to.write_u8(match step {
                Step::Move(_) => 0,
                Step::Line(_) => 1,
                Step::Curve(..) => 2,
                Step::Close => 3,
            });
            points[start..].iter().for_each(|&(x, y)| hash_numbers(&[x, y], to));
        }
    });
    // NaN would not be in the extent.
    let is_finite = points.iter().all(|p| p.0.is_finite() && p.1.is_finite());
    let extent = if is_finite { extent(&points) } else { Some([f64::NAN; 4]) };
    SharedPath { path, hash, extent, is_glyph: false }
}
