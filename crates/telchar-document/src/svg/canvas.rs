//! A content stream with what is known about its graphics state.

use super::raster::{Raster, Source, of_steps};
use super::values::{Step, rectangle};
use crate::builder::Resources;
use crate::color_glyph::transformed;
use crate::content::{ContentBuilder, FillRule, LineCap, LineJoin};
use crate::coverage::path::{Path, scale_of};
use crate::geometry::{Matrix, Rect};
use crate::text::TextRenderingMode;
use std::rc::Rc;
use telchar_syntax::Name;

/// A colour or a pattern.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Ink {
    Color([u8; 3]),
    Pattern(Name),
}

/// The parameters of lines in user space.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    pub(super) width: f64,
    pub(super) cap: LineCap,
    pub(super) join: LineJoin,
    pub(super) miter_limit: f64,
    pub(super) dashes: Vec<f64>,
    pub(super) phase: f64,
}

#[derive(Debug, Clone)]
struct State {
    /// For areas and for lines.
    inks: [Option<Ink>; 2],
    line: Line,
    /// The name of the graphics state with the opacity.
    opacity: Option<Name>,
    mode: TextRenderingMode,
    matrix: Matrix,
    area: Rect,
}

#[derive(Debug)]
pub(super) struct Canvas {
    pub(super) content: ContentBuilder,
    pub(super) resources: Resources,
    state: State,
    saved: Vec<State>,
    /// From the beginning of this stream to the coordinates of the picture.
    base: Matrix,
    /// The same in pixels, inside of filters.
    pub(super) raster: Option<Raster>,
    has_lines: bool,
    has_text: bool,
}

impl Canvas {
    /// Nothing outside of `area` is visible.
    pub(super) fn new(area: Rect, base: Matrix) -> Self {
        let line = Line {
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 10.0,
            dashes: Vec::new(),
            phase: 0.0,
        };
        let state = State {
            inks: [None, None],
            line,
            opacity: None,
            mode: TextRenderingMode::Fill,
            matrix: Matrix::IDENTITY,
            area,
        };
        let mut out = Self {
            content: ContentBuilder::new(),
            resources: Resources::default(),
            state,
            saved: Vec::new(),
            base,
            raster: None,
            has_lines: false,
            has_text: false,
        };
        out.set_decimals();
        out
    }

    /// Images with small coordinates are enlarged, and so would be what
    /// rounding changes.
    fn set_decimals(&mut self) {
        let larger = scale_of(&self.total()).log10().ceil() - 2.0;
        self.content.more_decimals = larger.clamp(0.0, 30.0) as usize;
    }

    /// The content of a form or pattern. These begin with the parameters that
    /// hold where they are drawn (8.10.1), not with the usual ones.
    pub(super) fn take_content(&mut self) -> ContentBuilder {
        let mut content = std::mem::take(&mut self.content);
        if self.has_text {
            content.prepend(b"0 Tc\n0 Tw\n100 Tz\n0 Ts\n0 Tr\n");
        }
        if self.has_lines {
            content.prepend(b"1 w\n0 J\n0 j\n10 M\n[] 0 d\n");
        }
        content
    }

    /// For a group that is drawn here and now.
    pub(super) fn inner(&self, area: Rect) -> Self {
        let mut out = Self::new(area, self.total());
        out.raster = self.raster.as_ref().map(|raster| raster.inner(&self.matrix()));
        out
    }

    /// What is visible, in user space.
    pub(super) fn area(&self) -> Rect {
        self.state.area
    }

    /// From user space to the beginning of this stream, as for patterns.
    pub(super) fn matrix(&self) -> Matrix {
        self.state.matrix
    }

    /// From user space to the coordinates of the picture.
    pub(super) fn total(&self) -> Matrix {
        self.state.matrix.then(&self.base)
    }

    pub(super) fn save(&mut self) {
        self.content.save();
        self.saved.push(self.state.clone());
        if let Some(raster) = &mut self.raster {
            raster.save();
        }
    }

    pub(super) fn restore(&mut self) {
        self.content.restore();
        if let Some(state) = self.saved.pop() {
            self.state = state;
            self.set_decimals();
        }
        if let Some(raster) = &mut self.raster {
            raster.restore();
        }
    }

    /// `false` if everything is on one line, so that nothing is visible.
    pub(super) fn transform(&mut self, matrix: Matrix) -> bool {
        let Some(inverse) = matrix.inverse() else { return false };
        if matrix != Matrix::IDENTITY {
            let numbers: Vec<String> = matrix.to_array().iter().map(|v| precise(*v)).collect();
            self.content.raw(format!("{} cm\n", numbers.join(" ")).as_bytes());
            self.state.matrix = matrix.then(&self.state.matrix);
            self.state.area = transformed(self.state.area, inverse);
            self.set_decimals();
        }
        true
    }

    pub(super) fn path(&mut self, steps: &[Step]) {
        let content = &mut self.content;
        for step in steps {
            match *step {
                Step::Move((x, y)) => content.move_to(x, y),
                Step::Line((x, y)) => content.line_to(x, y),
                Step::Curve(a, b, c) | Step::Arc(a, b, c) => content.curve_to(a.0, a.1, b.0, b.1, c.0, c.1),
                Step::Close => content.close_path(),
            };
        }
    }

    /// Fills a path, or draws a line along it.
    pub(super) fn draw_path(&mut self, steps: &[Step], is_stroke: bool, rule: FillRule) {
        self.path(steps);
        if is_stroke {
            self.content.stroke()
        } else {
            self.content.fill(rule)
        };
        if self.raster.is_some() {
            self.draw_pixels(&of_steps(steps), is_stroke, rule);
        }
    }

    /// Fills a path and draws a line along it.
    pub(super) fn draw_both(&mut self, steps: &[Step], rule: FillRule) {
        self.path(steps);
        self.content.fill_stroke(rule);
        if self.raster.is_some() {
            let path = of_steps(steps);
            self.draw_pixels(&path, false, rule);
            self.draw_pixels(&path, true, rule);
        }
    }

    pub(super) fn draw_pixels(&mut self, path: &Path, is_stroke: bool, rule: FillRule) {
        if let Some(raster) = &mut self.raster {
            raster.draw(path, is_stroke.then_some(&self.state.line), rule, &self.state.matrix);
        }
    }

    pub(super) fn clip(&mut self, steps: &[Step], rule: FillRule) {
        self.path(steps);
        self.content.clip(rule).end_path();
        if let Some(raster) = &mut self.raster {
            raster.clip(steps, rule, &self.state.matrix);
        }
        if let Some(area) = super::values::bounds(steps) {
            self.state.area = intersection(self.state.area, area);
        }
    }

    pub(super) fn clip_rectangle(&mut self, area: Rect) {
        self.content.rectangle(area).clip(FillRule::NonZero).end_path();
        if let Some(raster) = &mut self.raster {
            let steps = rectangle(area.llx, area.lly, area.width(), area.height(), (0.0, 0.0));
            raster.clip(&steps, FillRule::NonZero, &self.state.matrix);
        }
        self.state.area = intersection(self.state.area, area);
    }

    pub(super) fn set_ink(&mut self, is_stroke: bool, ink: Ink) {
        if let Some(raster) = &mut self.raster {
            let source = match &ink {
                Ink::Color(rgb) => Some(Rc::new(Source::Color(rgb.map(|v| f32::from(v) / 255.0)))),
                Ink::Pattern(name) => raster.patterns.get(name).map(Rc::clone),
            };
            if let Some(source) = source {
                raster.set_source(is_stroke, source);
            }
        }
        let known = &mut self.state.inks[usize::from(is_stroke)];
        if known.as_ref() == Some(&ink) {
            return;
        }
        match &ink {
            Ink::Color(rgb) => {
                let [r, g, b] = rgb.map(|v| f64::from(v) / 255.0);
                // Shorter, and the same colour in the group's colour space.
                if is_stroke {
                    self.content.stroke_rgb(r, g, b)
                } else {
                    self.content.fill_rgb(r, g, b)
                };
            }
            Ink::Pattern(name) => {
                if is_stroke {
                    self.content.stroke_pattern(name)
                } else {
                    self.content.fill_pattern(name)
                };
            }
        }
        *known = Some(ink);
    }

    pub(super) fn opacity(&self) -> Option<&Name> {
        self.state.opacity.as_ref()
    }

    pub(super) fn set_opacity(&mut self, name: Name) {
        self.content.graphics_state(&name);
        self.state.opacity = Some(name);
    }

    pub(super) fn set_line(&mut self, line: &Line) {
        // Content streams have few decimals, and not all dashes may be 0.
        let least = 0.5 * 10f64.powi(-6 - self.content.more_decimals as i32);
        let mut line = line.clone();
        if line.dashes.iter().all(|dash| *dash < least) {
            line.dashes.clear();
            line.phase = 0.0;
        }
        self.has_lines = true;
        let known = &mut self.state.line;
        if known.width != line.width {
            self.content.line_width(line.width);
        }
        if known.cap != line.cap {
            self.content.line_cap(line.cap);
        }
        if known.join != line.join {
            self.content.line_join(line.join);
        }
        if known.miter_limit != line.miter_limit {
            self.content.miter_limit(line.miter_limit);
        }
        if (&known.dashes, known.phase) != (&line.dashes, line.phase) {
            self.content.dash(&line.dashes, line.phase);
        }
        *known = line;
    }

    pub(super) fn set_mode(&mut self, mode: TextRenderingMode) {
        self.has_text = true;
        if self.state.mode != mode {
            self.content.rendering_mode(mode);
            self.state.mode = mode;
        }
    }
}

/// Numbers of matrices need more digits than places: images with large
/// coordinates are scaled by small factors.
fn precise(v: f64) -> String {
    if !v.is_finite() || v.abs() < 1e-30 {
        return "0".into();
    }
    let digits = (9 - v.abs().log10().floor() as i32).clamp(0, 40) as usize;
    let text = format!("{v:.digits$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_owned() } else { text }
}

/// An empty rectangle if there is none.
pub(super) fn intersection(a: Rect, b: Rect) -> Rect {
    let (llx, lly) = (a.llx.max(b.llx), a.lly.max(b.lly));
    Rect { llx, lly, urx: a.urx.min(b.urx).max(llx), ury: a.ury.min(b.ury).max(lly) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_matrices() {
        assert_eq!(precise(1.0), "1");
        assert_eq!(precise(-0.5), "-0.5");
        assert_eq!(precise(1000.0), "1000");
        assert_eq!(precise(0.000_012_345_678_912_3), "0.00001234567891");
        assert_eq!(precise(0.0), "0");
    }

    #[test]
    fn only_changes_are_written() {
        let mut canvas = Canvas::new(Rect::from_size(10.0, 10.0), Matrix::IDENTITY);
        canvas.set_ink(false, Ink::Color([255, 0, 0]));
        canvas.save();
        canvas.set_ink(false, Ink::Color([255, 0, 0]));
        assert!(canvas.transform(Matrix::scale(2.0, 5.0)));
        assert_eq!(canvas.area(), Rect::from_size(5.0, 2.0));
        canvas.restore();
        assert_eq!(canvas.area(), Rect::from_size(10.0, 10.0));
        assert!(!canvas.transform(Matrix::scale(0.0, 1.0)));
        assert_eq!(canvas.content.finish().unwrap(), b"1 0 0 rg\nq\n2 0 0 5 0 0 cm\nQ\n");
    }
}
