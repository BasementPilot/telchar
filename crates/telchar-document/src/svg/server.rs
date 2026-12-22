//! Gradients and patterns of SVG images (SVG 1.1, 13) as patterns of PDF
//! (ISO 32000-2 8.7).

use super::canvas::{Canvas, Ink, intersection};
use super::draw::{Painter, View, diagonal, unit_matrix, view_box};
use super::raster::{Raster, Source};
use super::style::{Paint, Style};
use super::unsupported;
use super::values::{Length, color, length, opacity, rectangle};
use crate::builder::ResourceKind;
use crate::color::ColorSpace;
use crate::color_glyph::gradient::{self, Opacity};
use crate::color_glyph::transformed;
use crate::content::FillRule;
use crate::coverage::path::scale_of;
use crate::geometry::{Matrix, Rect};
use crate::grid::Frame;
use crate::pattern::TilingPattern;
use crate::shading::Shading;
use crate::transparency::SoftMask;
use std::rc::Rc;
use telchar_fonts::color::{ColorLine, Extend, GlyphColor, Paint as Gradient};
use telchar_syntax::{Error, ErrorKind, Name, ObjectId, Result};

/// What can be painted with now.
pub(super) struct Ready {
    /// `None` for the colour of the text.
    pub(super) ink: Option<Ink>,
    pub(super) alpha: f64,
    pub(super) mask: Option<SoftMask>,
}

impl Painter<'_> {
    /// Makes a paint ready for something in `area`, which with its line is in
    /// `painted`. `None` if nothing is painted.
    pub(super) fn ready(
        &mut self,
        paint: &Paint,
        alpha: f64,
        area: Option<Rect>,
        painted: Option<Rect>,
        canvas: &mut Canvas,
    ) -> Result<Option<Ready>> {
        match paint {
            Paint::None | Paint::Current => Ok(None),
            Paint::Color(color) => {
                let alpha = color.alpha * alpha;
                Ok((alpha > 0.0).then(|| Ready { ink: color.rgb.map(Ink::Color), alpha, mask: None }))
            }
            Paint::Server(id, other) => {
                if alpha <= 0.0 {
                    return Ok(None);
                }
                let (Some(area), Some(painted)) = (area, painted) else { return Ok(None) };
                match self.find(id, &["linearGradient", "radialGradient", "pattern"]) {
                    None => match other {
                        Some(other) => self.ready(other, alpha, Some(area), Some(painted), canvas),
                        None => Ok(None),
                    },
                    Some(node) => {
                        let view = self.view_at(node)?;
                        if self.tree.nodes[node].tag == "pattern" {
                            self.pattern(node, alpha, area, view, canvas)
                        } else {
                            self.gradient(node, alpha, area, painted, view, canvas)
                        }
                    }
                }
            }
        }
    }

    /// An element and those that it takes missing values from.
    fn chain(&self, node: usize, tags: &[&str]) -> Vec<usize> {
        let mut out = vec![node];
        while let Some(next) = out
            .last()
            .and_then(|last| self.tree.nodes[*last].href())
            .and_then(|href| href.strip_prefix('#'))
            .and_then(|id| self.find(id, tags))
            .filter(|next| !out.contains(next))
        {
            out.push(next);
        }
        out
    }

    fn first<'t>(&'t self, chain: &[usize], name: &str) -> Option<&'t str> {
        chain.iter().find_map(|node| self.tree.nodes[*node].attribute(name))
    }

    fn gradient(
        &mut self,
        node: usize,
        alpha: f64,
        area: Rect,
        painted: Rect,
        view: View,
        canvas: &mut Canvas,
    ) -> Result<Option<Ready>> {
        let chain = self.chain(node, &["linearGradient", "radialGradient"]);
        let style = self.style_of(node)?;
        if style.property(&self.tree.nodes[node], "color-interpolation")?.as_deref() == Some("linearRGB") {
            return Err(unsupported("gradients in linear light"));
        }
        let mut stops = self.stops(&chain)?;
        let solid = |color: GlyphColor| {
            let alpha = alpha * color.alpha;
            (alpha > 0.0).then(|| Ready { ink: color.rgb.map(Ink::Color), alpha, mask: None })
        };
        let Some(&(_, last)) = stops.last() else { return Ok(None) };
        if let Some(color) = gradient::single(&stops) {
            return Ok(solid(color));
        }
        if stops.iter().any(|stop| stop.1.rgb.is_none()) {
            return Err(unsupported("gradients of the colour of the text"));
        }
        let by_object = self.first(&chain, "gradientUnits") != Some("userSpaceOnUse");
        let mut matrix = Matrix::IDENTITY;
        if let Some(from) = chain.iter().find(|node| {
            let node = &self.tree.nodes[**node];
            node.attribute("gradientTransform").is_some() || node.property("transform").is_some()
        }) {
            let whole = if by_object { (1.0, 1.0) } else { view };
            matrix = self.matrix(*from, &style, whole)?;
        }
        if by_object {
            // Without a size, nothing is painted.
            if area.width() <= 0.0 || area.height() <= 0.0 {
                return Ok(None);
            }
            matrix = matrix.then(&unit_matrix(area));
        }
        let Some(inverse) = matrix.inverse() else { return Ok(None) };
        let whole = if by_object { (1.0, 1.0) } else { view };
        let get = |name: &str, default: &str, whole: f64| -> Result<f64> {
            let value = length(self.first(&chain, name).unwrap_or(default))?;
            let value = value.or(length(default)?).unwrap_or(Length::px(0.0));
            Ok(value.resolve(style.font_size, whole))
        };
        let extend = match self.first(&chain, "spreadMethod") {
            Some("reflect") => Extend::Reflect,
            Some("repeat") => Extend::Repeat,
            _ => Extend::Pad,
        };
        if extend != Extend::Pad {
            // The part from 0 to 1 is repeated, also without stops there.
            if let Some(&(at, first)) = stops.first()
                && at > 0.0
            {
                stops.insert(0, (0.0, first));
            }
            if stops.last().is_some_and(|stop| stop.0 < 1.0) {
                stops.push((1.0, last));
            }
        }
        let line = ColorLine { extend, stops };
        let paint = if self.tree.nodes[node].tag == "linearGradient" {
            let from = [get("x1", "0%", whole.0)?, get("y1", "0%", whole.1)?];
            let to = [get("x2", "100%", whole.0)?, get("y2", "0%", whole.1)?];
            if from == to {
                return Ok(solid(last));
            }
            Gradient::Linear { line: line.clone(), from, to }
        } else {
            let (cx, cy) = (get("cx", "50%", whole.0)?, get("cy", "50%", whole.1)?);
            let r = get("r", "50%", diagonal(whole))?;
            let or = |name: &str, other: f64, whole: f64| match self.first(&chain, name) {
                Some(_) => get(name, "50%", whole),
                None => Ok(other),
            };
            let (fx, fy, fr) = (or("fx", cx, whole.0)?, or("fy", cy, whole.1)?, get("fr", "0%", diagonal(whole))?);
            if r <= 0.0 {
                return Ok(if r == 0.0 { solid(last) } else { None });
            }
            Gradient::Radial { line: line.clone(), from: [fx, fy, fr.max(0.0)], to: [cx, cy, r] }
        };
        let visible = intersection(painted, wider_than_nothing(canvas.area()));
        if visible.width() <= 0.0 || visible.height() <= 0.0 {
            return Ok(None);
        }
        let area = transformed(visible, inverse);
        let own = |error: Error| match error.kind {
            ErrorKind::Unsupported(_) => unsupported("gradients that are repeated too often"),
            _ => error,
        };
        let stops = gradient::stops(&line, &paint, area).map_err(own)?;
        let places = stops.clone();
        let Some((colors, opacities)) = gradient::shadings(&paint, stops, area).map_err(own)? else {
            return Ok(None);
        };
        let (alpha, mask) = match opacities {
            Opacity::Same(same) => (alpha * same, None),
            Opacity::Gradient(opacities) => {
                let mut inner = canvas.inner(visible);
                let pattern = self.shading(&opacities, matrix, &inner)?;
                let name = inner.resources.add(ResourceKind::Pattern, pattern);
                let opacity = |color: &GlyphColor| [color.alpha as f32; 3];
                know_gradient(&mut inner, &name, &paint, &places, matrix, opacity);
                inner.set_ink(false, Ink::Pattern(name));
                let (width, height) = (visible.width(), visible.height());
                let steps = rectangle(visible.llx, visible.lly, width, height, (0.0, 0.0));
                inner.draw_path(&steps, false, FillRule::NonZero);
                let group = self.finish(inner, visible, ColorSpace::DeviceGray, true)?;
                (alpha, Some(SoftMask::Luminosity { group, backdrop: None, transfer: None }))
            }
        };
        if alpha <= 0.0 {
            return Ok(None);
        }
        let pattern = self.shading(&colors, matrix, canvas)?;
        let name = canvas.resources.add(ResourceKind::Pattern, pattern);
        let rgb = |color: &GlyphColor| color.rgb.unwrap_or_default().map(|v| f32::from(v) / 255.0);
        know_gradient(canvas, &name, &paint, &places, matrix, rgb);
        Ok(Some(Ready { ink: Some(Ink::Pattern(name)), alpha, mask }))
    }

    /// A shading as a pattern for a canvas.
    fn shading(&mut self, shading: &Shading, matrix: Matrix, canvas: &Canvas) -> Result<ObjectId> {
        let matrix = matrix.then(&canvas.matrix());
        let key = format!("{shading:?}{matrix:?}");
        if let Some(id) = self.shadings.get(&key) {
            return Ok(*id);
        }
        let id = self.doc.add_shading_pattern(shading, Some(matrix))?;
        self.shadings.insert(key, id);
        Ok(id)
    }

    /// The colours of a gradient, at places from 0 to 1 in ascending order.
    fn stops(&self, chain: &[usize]) -> Result<Vec<(f64, GlyphColor)>> {
        let stops_of = |node: usize| self.tree.elements(node).filter(|child| self.tree.nodes[*child].tag == "stop");
        let Some(node) = chain.iter().copied().find(|node| stops_of(*node).next().is_some()) else {
            return Ok(Vec::new());
        };
        let style = self.style_of(node)?;
        let mut out: Vec<(f64, GlyphColor)> = Vec::new();
        for stop in stops_of(node) {
            let element = &self.tree.nodes[stop];
            let style = style.of(element)?;
            let offset = element.attribute("offset").and_then(opacity).unwrap_or(0.0);
            let before = out.last().map_or(0.0, |last| last.0);
            let black = GlyphColor { rgb: Some([0; 3]), alpha: 1.0 };
            let mut found = match style.property(element, "stop-color")?.as_deref() {
                Some(value) if value.eq_ignore_ascii_case("currentcolor") => style.color,
                Some(value) => color(value)?.unwrap_or(black),
                None => black,
            };
            if let Some(value) = style.property(element, "stop-opacity")? {
                found.alpha *= opacity(&value).unwrap_or(1.0);
            }
            out.push((offset.max(before), found));
        }
        Ok(out)
    }

    fn pattern(
        &mut self,
        node: usize,
        alpha: f64,
        area: Rect,
        view: View,
        canvas: &mut Canvas,
    ) -> Result<Option<Ready>> {
        let chain = self.chain(node, &["pattern"]);
        let by_object = self.first(&chain, "patternUnits") != Some("userSpaceOnUse");
        let style = self.style_of(node)?;
        if by_object && (area.width() <= 0.0 || area.height() <= 0.0) {
            return Ok(None);
        }
        let whole = if by_object { (1.0, 1.0) } else { view };
        let get = |name: &str, whole: f64| -> Result<f64> {
            let value = self.first(&chain, name).map_or(Ok(None), length)?;
            Ok(value.map_or(0.0, |value| value.resolve(style.font_size, whole)))
        };
        let (mut x, mut y) = (get("x", whole.0)?, get("y", whole.1)?);
        let (mut width, mut height) = (get("width", whole.0)?, get("height", whole.1)?);
        if by_object {
            (x, y) = (area.llx + x * area.width(), area.lly + y * area.height());
            (width, height) = (width * area.width(), height * area.height());
        }
        if width <= 0.0 || height <= 0.0 {
            return Ok(None);
        }
        let Some(content) = chain.iter().copied().find(|node| self.tree.elements(*node).next().is_some()) else {
            return Ok(None);
        };
        // What contains itself is not shown.
        if self.used.contains(&content) {
            return Ok(None);
        }
        let mut matrix = Matrix::IDENTITY;
        if let Some(from) = chain.iter().find(|node| {
            let node = &self.tree.nodes[**node];
            node.attribute("patternTransform").is_some() || node.property("transform").is_some()
        }) {
            matrix = self.matrix(*from, &style, view)?;
        }
        let matrix = Matrix::translate(x, y).then(&matrix);
        if matrix.inverse().is_none() {
            return Ok(None);
        }
        let (inner_matrix, inner_view) = match self.first(&chain, "viewBox").and_then(view_box) {
            Some(shown) if shown.width() <= 0.0 || shown.height() <= 0.0 => return Ok(None),
            Some(shown) => {
                let fit = self.first(&chain, "preserveAspectRatio").unwrap_or_default();
                (super::draw::fitted(shown, (width, height), fit), (shown.width(), shown.height()))
            }
            None if self.first(&chain, "patternContentUnits") == Some("objectBoundingBox") => {
                (Matrix::translate(0.0, 0.0).then(&Matrix::scale(area.width(), area.height())), (1.0, 1.0))
            }
            // The content is not moved with the tile in the second case.
            None => (Matrix::IDENTITY, view),
        };
        let content_style: Style = self.style_of(content)?;
        if content_style.color.rgb.is_none() {
            return Err(unsupported("patterns in glyphs of the colour of the text"));
        }
        let tile = Rect::from_size(width, height);
        let is_cut = self.is_cut(node, &style)?;
        if !is_cut {
            return Err(unsupported("patterns whose tiles overlap"));
        }
        let mut inner = Canvas::new(tile, matrix.then(&canvas.total()));
        if let Some(raster) = &canvas.raster {
            let scale = scale_of(&raster.to_pixels(&matrix.then(&canvas.matrix())));
            let frame = Frame::limited(tile, scale, 1_500_000.0);
            inner.raster = Some(Raster::new(frame, &Matrix::IDENTITY, Rc::clone(&raster.work), raster.level + 1));
        }
        self.used.push(content);
        self.enter()?;
        let result = if inner.transform(inner_matrix) {
            self.draw_children(content, &content_style, inner_view, &mut inner)
        } else {
            Ok(())
        };
        self.leave();
        self.used.pop();
        result?;
        let grid = inner.raster.take().map(|raster| (raster.grid, raster.frame));
        let mut pattern = TilingPattern::colored(tile, width, height);
        pattern.set_matrix(matrix.then(&canvas.matrix()));
        *pattern.content() = inner.take_content();
        *pattern.resources() = inner.resources;
        let id = self.doc.add_tiling_pattern(pattern)?;
        let name = canvas.resources.add(ResourceKind::Pattern, id);
        let placed = matrix.then(&canvas.matrix());
        if let (Some(raster), Some((grid, frame))) = (&mut canvas.raster, grid)
            && let Some(inverse) = raster.to_pixels(&placed).inverse()
        {
            let source = Source::Tile(grid, frame, (width, height), inverse);
            raster.patterns.insert(name.clone(), Rc::new(source));
        }
        Ok(Some(Ready { ink: Some(Ink::Pattern(name)), alpha, mask: None }))
    }
}

/// The pixels of a canvas need to know its gradients.
fn know_gradient(
    canvas: &mut Canvas,
    name: &Name,
    paint: &Gradient,
    stops: &[(f64, GlyphColor)],
    matrix: Matrix,
    value: impl Fn(&GlyphColor) -> [f32; 3],
) {
    let placed = matrix.then(&canvas.matrix());
    if let Some(raster) = &mut canvas.raster
        && let Some(inverse) = raster.to_pixels(&placed).inverse()
    {
        let stops = stops.iter().map(|(at, color)| (*at, value(color))).collect();
        raster.patterns.insert(name.clone(), Rc::new(Source::Gradient(paint.clone(), stops, inverse)));
    }
}

/// A canvas can be so small that rounding matters.
fn wider_than_nothing(area: Rect) -> Rect {
    super::draw::wider(area, 1e-6)
}
