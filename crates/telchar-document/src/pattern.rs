//! Patterns (ISO 32000-2 8.7): coloured and uncoloured tiling patterns
//! (8.7.3) and the selection of patterns as colours.

use crate::builder::{DocumentBuilder, Resources};
use crate::content::ContentBuilder;
use crate::geometry::{Matrix, Rect, number, numbers};
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, ObjectId, Result};

/// How tile spacing is adjusted to device pixels (Table 74).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TilingType {
    /// 1: constant spacing, the cell may be distorted by up to one pixel.
    #[default]
    ConstantSpacing = 1,
    /// 2: the cell is not distorted, its spacing varies by up to one pixel.
    NoDistortion = 2,
    /// 3: constant spacing with more distortion for faster tiling.
    FasterTiling = 3,
}

/// A tiling pattern under construction (Table 74): its content is one cell,
/// which is repeated every `x_step` and `y_step` units.
#[derive(Debug, Clone)]
pub struct TilingPattern {
    bbox: Rect,
    steps: (f64, f64),
    colored: bool,
    tiling_type: TilingType,
    matrix: Option<Matrix>,
    resources: Resources,
    content: ContentBuilder,
}

impl TilingPattern {
    /// A coloured pattern: the cell specifies its own colours (8.7.3.2). The
    /// cell is clipped to `bbox`.
    #[must_use]
    pub fn colored(bbox: Rect, x_step: f64, y_step: f64) -> Self {
        Self {
            bbox,
            steps: (x_step, y_step),
            colored: true,
            tiling_type: TilingType::default(),
            matrix: None,
            resources: Resources::default(),
            content: ContentBuilder::new(),
        }
    }

    /// An uncoloured pattern: the cell is a stencil painted in a colour given
    /// with [`ContentBuilder::fill_uncolored_pattern`]. Colour operators in
    /// its content are errors, and it shall not paint images except stencil
    /// masks (8.7.3.3).
    #[must_use]
    pub fn uncolored(bbox: Rect, x_step: f64, y_step: f64) -> Self {
        Self { colored: false, content: ContentBuilder::uncolored(), ..Self::colored(bbox, x_step, y_step) }
    }

    /// Sets the pattern matrix, which maps pattern space to the default
    /// coordinate space of the page or form using the pattern (8.7.2).
    pub fn set_matrix(&mut self, matrix: Matrix) -> &mut Self {
        self.matrix = Some(matrix);
        self
    }

    /// Sets the tiling type.
    pub fn set_tiling_type(&mut self, tiling_type: TilingType) -> &mut Self {
        self.tiling_type = tiling_type;
        self
    }

    /// The content stream of the pattern cell.
    pub fn content(&mut self) -> &mut ContentBuilder {
        &mut self.content
    }

    /// The resources of the pattern cell.
    pub fn resources(&mut self) -> &mut Resources {
        &mut self.resources
    }

    pub(crate) fn write(self, doc: &mut DocumentBuilder) -> Result<ObjectId> {
        let bad = |m: &str| Err(Error::new(ErrorKind::InvalidContent, m));
        if !self.bbox.is_finite() {
            return bad("the pattern BBox shall be finite");
        }
        let (x, y) = self.steps;
        if !(x.is_finite() && y.is_finite()) || x == 0.0 || y == 0.0 {
            return bad("XStep and YStep shall not be zero (Table 74)");
        }
        let mut d = Dictionary::new()
            .with("Type", Object::name("Pattern"))
            .with("PatternType", 1)
            .with("PaintType", if self.colored { 1 } else { 2 })
            .with("TilingType", self.tiling_type as i64)
            .with("BBox", self.bbox.to_object())
            .with("XStep", number(x))
            .with("YStep", number(y))
            .with("Resources", self.resources.to_dictionary());
        if let Some(m) = self.matrix {
            let m = m.to_array();
            if !m.iter().all(|v| v.is_finite()) {
                return bad("the pattern Matrix shall be finite");
            }
            d.set("Matrix", numbers(&m));
        }
        if !self.colored {
            let resources = self.resources.to_dictionary();
            let xobjects = resources.get_dictionary("XObject");
            for id in xobjects.iter().flat_map(|d| d.iter()).filter_map(|(_, o)| o.as_reference()) {
                let object = doc.object(id);
                if crate::image::is_image(object) && !crate::image::is_stencil(object) {
                    return bad("an uncoloured pattern shall only paint images that are stencil masks (8.7.3.3)");
                }
            }
        }
        let data = self.content.finish()?;
        Ok(doc.add_stream(d, &data))
    }
}

impl ContentBuilder {
    /// Selects a coloured tiling pattern or a shading pattern for
    /// non-stroking operations: `/Pattern cs /P scn` (8.7.3.2).
    pub fn fill_pattern(&mut self, pattern: &Name) -> &mut Self {
        if self.color_op() {
            self.raw(b"/Pattern cs ");
            self.name(pattern);
            self.raw(b" scn\n");
            self.spaces.fill = None;
        }
        self
    }

    /// Selects a coloured tiling pattern or a shading pattern for stroking
    /// operations: `/Pattern CS /P SCN`.
    pub fn stroke_pattern(&mut self, pattern: &Name) -> &mut Self {
        if self.color_op() {
            self.raw(b"/Pattern CS ");
            self.name(pattern);
            self.raw(b" SCN\n");
            self.spaces.stroke = None;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::FillRule;

    fn write(p: TilingPattern) -> Result<ObjectId> {
        p.write(&mut DocumentBuilder::new())
    }

    #[test]
    fn colored_pattern() {
        let mut p = TilingPattern::colored(Rect::from_size(10.0, 10.0), 12.0, -12.0);
        p.set_matrix(Matrix::scale(0.4, 0.4)).set_tiling_type(TilingType::NoDistortion);
        p.content().fill_rgb(1.0, 0.0, 0.0).rect(0.0, 0.0, 5.0, 5.0).fill(FillRule::NonZero);
        assert!(write(p).is_ok(), "steps may be negative");
        for (x, y) in [(0.0, 1.0), (1.0, 0.0), (f64::NAN, 1.0)] {
            assert!(write(TilingPattern::colored(Rect::from_size(1.0, 1.0), x, y)).is_err());
        }
        let mut open = TilingPattern::colored(Rect::from_size(1.0, 1.0), 1.0, 1.0);
        open.content().save();
        assert!(write(open).is_err(), "unbalanced content");
    }

    #[test]
    fn uncolored_pattern_rejects_colors() {
        let cell = || TilingPattern::uncolored(Rect::from_size(10.0, 10.0), 10.0, 10.0);
        let mut p = cell();
        p.content().rect(0.0, 0.0, 5.0, 5.0).fill(FillRule::NonZero);
        assert!(write(p).is_ok());
        let name = Name::from_static("X");
        let operators: [&dyn Fn(&mut ContentBuilder); 5] = [
            &|c| {
                c.fill_gray(0.0);
            },
            &|c| {
                c.stroke_cmyk(0.0, 0.0, 0.0, 1.0);
            },
            &|c| {
                c.fill_pattern(&name);
            },
            &|c| {
                c.stroke_pattern(&name);
            },
            &|c| {
                c.shade(&name);
            },
        ];
        for op in operators {
            let mut p = cell();
            op(p.content());
            assert!(write(p).is_err());
        }
    }
}
