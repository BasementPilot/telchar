//! Draws the elements of an SVG image.

use super::canvas::{Canvas, Ink, Line, intersection};
use super::style::{Paint, Part, Style};
use super::text::Piece;
use super::tree::Tree;
use super::values::{
    Length, Point, Scanner, Step, Track, bounds, color, ellipse, length, numbers, opacity, path, rectangle, transform,
};
use super::{SvgImage, err, unsupported};
use crate::builder::{DocumentBuilder, ResourceKind, Resources};
use crate::color::ColorSpace;
use crate::color_glyph::{Area, transformed};
use crate::content::{FillRule, LineCap};
use crate::geometry::{Matrix, Rect};
use crate::graphics::{BlendMode, ExtGState, FormBuilder};
use crate::grid::Grid;
use crate::image::ImageSource;
use crate::shadow::{picture, text_outline};
use crate::text::TextRenderingMode;
use crate::transparency::{SoftMask, TransparencyGroup};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use telchar_fonts::color::GlyphColor;
use telchar_syntax::{Error, ErrorKind, ObjectId, Result};

/// Width and height of what percentages refer to.
pub(super) type View = (f64, f64);

/// The size that `use` gives to what it shows.
pub(super) type Instance = Option<[Option<Length>; 2]>;

/// Upper bounds against images in which a few elements refer to each other.
const MAX_DRAWN: usize = 500_000;
const MAX_DEPTH: usize = 90;
/// Lines and curves of paths, and characters, each time that they are needed,
/// besides some for each byte of the image.
const MAX_STEPS: usize = 10_000_000;
const STEPS_PER_BYTE: usize = 16;
/// Pixels that filters calculate.
const MAX_WORK: u64 = 3_000_000_000;
/// Groups in each other within a filter, which all need memory.
const MAX_LEVELS: usize = 12;
/// Images within images.
const MAX_IMAGES: usize = 4;

/// What is painted.
pub(super) enum Thing<'p> {
    /// A path, and how many units a unit of its dashes has.
    Path(&'p [Step], f64),
    Text(&'p [Piece]),
}

/// What can be seen of something.
enum Clip {
    Everything,
    Nothing,
    /// Within all of these.
    Paths(Vec<(Vec<Step>, FillRule)>),
    Group(ObjectId),
}

pub(super) struct Painter<'a> {
    pub(super) doc: &'a mut DocumentBuilder,
    pub(super) image: &'a SvgImage,
    pub(super) tree: &'a Tree,
    /// The style that the root element inherits.
    root: Style,
    /// Graphics states by their description.
    states: BTreeMap<String, ObjectId>,
    /// Gradients by theirs.
    pub(super) shadings: BTreeMap<String, ObjectId>,
    /// Pictures by their elements, and whether they are groups, with their
    /// sizes.
    images: BTreeMap<(usize, bool), (ObjectId, View)>,
    drawn: usize,
    steps: usize,
    depth: usize,
    /// Elements that others refer to and that are being drawn.
    pub(super) used: Vec<usize>,
    /// The size that `use` gives to what it shows.
    instance: Instance,
    /// The size of the user space of the root element.
    whole: View,
    /// Whether only shapes matter, for a clipping path.
    pub(super) clipping: bool,
    /// How many images this one is in.
    nested: usize,
    /// Whether something without a colour has the one of the text.
    pub(super) inherits: bool,
    /// How many pixels were calculated for filters.
    pub(super) work: Rc<Cell<u64>>,
    /// Those of groups that are not drawn yet.
    grids: BTreeMap<ObjectId, Grid>,
    pub(super) has_blend: bool,
}

impl<'a> Painter<'a> {
    pub(super) fn new(doc: &'a mut DocumentBuilder, image: &'a SvgImage, root: Style, nested: usize) -> Self {
        Self {
            doc,
            image,
            tree: &image.tree,
            inherits: root.color.rgb.is_none(),
            root,
            states: BTreeMap::new(),
            shadings: BTreeMap::new(),
            images: BTreeMap::new(),
            drawn: 0,
            steps: 0,
            depth: 0,
            used: Vec::new(),
            instance: None,
            whole: (0.0, 0.0),
            clipping: false,
            nested,
            work: Rc::default(),
            grids: BTreeMap::new(),
            has_blend: false,
        }
    }

    pub(super) fn count(&mut self) -> Result<()> {
        self.drawn += 1;
        if self.drawn > MAX_DRAWN {
            return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: too many elements are drawn"));
        }
        self.check_work()
    }

    /// An error if `use` repeats long paths or texts too often.
    pub(super) fn count_steps(&mut self, more: usize) -> Result<()> {
        self.steps = self.steps.saturating_add(more);
        if self.steps > self.tree.length.saturating_mul(STEPS_PER_BYTE).saturating_add(MAX_STEPS) {
            return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: too many lines and characters are drawn"));
        }
        Ok(())
    }

    /// An error if filters need too much time.
    pub(super) fn check_work(&self) -> Result<()> {
        if self.work.get() > MAX_WORK {
            return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: the filters need too much time"));
        }
        Ok(())
    }

    pub(super) fn enter(&mut self) -> Result<()> {
        self.count()?;
        if self.depth >= MAX_DEPTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: the elements are nested too deeply"));
        }
        self.depth += 1;
        Ok(())
    }

    pub(super) fn leave(&mut self) {
        self.depth -= 1;
    }

    /// The style of an element where it stands in the file.
    pub(super) fn style_of(&self, node: usize) -> Result<Style> {
        let mut chain: Vec<usize> = std::iter::successors(Some(node), |node| self.tree.nodes[*node].parent).collect();
        chain.reverse();
        chain.into_iter().try_fold(self.root.clone(), |style, node| style.of(&self.tree.nodes[node]))
    }

    /// The size that percentages of an element are of, where it stands in the
    /// file: those of gradients, masks and others and of what is in them are
    /// not of where they are used.
    pub(super) fn view_at(&self, node: usize) -> Result<View> {
        let above = std::iter::successors(self.tree.nodes[node].parent, |node| self.tree.nodes[*node].parent);
        let mut views: Vec<usize> =
            above.filter(|node| matches!(self.tree.nodes[*node].tag.as_str(), "svg" | "symbol")).collect();
        // The root element.
        views.pop();
        views.into_iter().rev().try_fold(self.whole, |whole, node| {
            let style = self.style_of(node)?;
            let [_, _, width, height] = self.viewport(node, &style, whole, None)?;
            Ok(self.view(node, width, height)?.map_or(whole, |(_, inner)| inner))
        })
    }

    pub(super) fn find(&self, id: &str, tags: &[&str]) -> Option<usize> {
        self.tree.find(id).filter(|node| tags.contains(&self.tree.nodes[*node].tag.as_str()))
    }

    /// The whole image, `size` pixels large.
    pub(super) fn draw_root(&mut self, size: View, canvas: &mut Canvas) -> Result<()> {
        self.check_animations()?;
        let root = self.root.clone();
        let style = root.of(&self.tree.nodes[0])?;
        for name in ["background", "background-color"] {
            let Some(value) = style.property(&self.tree.nodes[0], name)? else { continue };
            if let Some(GlyphColor { rgb: Some(rgb), alpha }) = color(&value)? {
                canvas.save();
                self.set_state(canvas, [alpha; 2])?;
                canvas.set_ink(false, Ink::Color(rgb));
                canvas.draw_path(&rectangle(0.0, 0.0, size.0, size.1, (0.0, 0.0)), false, FillRule::NonZero);
                canvas.restore();
            }
        }
        self.whole = self.view(0, size.0, size.1)?.map_or(size, |(_, inner)| inner);
        self.instance = Some([Some(Length::px(size.0)), Some(Length::px(size.1))]);
        self.draw(0, &root, size, canvas)
    }

    /// A glyph of a font, with the part of font units where it can be. The
    /// resources are added to others.
    pub(super) fn draw_glyph(
        &mut self,
        node: usize,
        units: f64,
        resources: &Resources,
    ) -> Result<Option<(Canvas, Rect)>> {
        self.check_animations()?;
        let flip = Matrix::scale(1.0, -1.0);
        // The size of the image is the one of the font, and what is outside
        // of it is visible.
        let Some((matrix, view)) = self.view(0, units, units)? else { return Ok(None) };
        self.whole = view;
        let tree = self.tree;
        let mut above: Vec<usize> =
            std::iter::successors(tree.nodes[node].parent, |node| tree.nodes[*node].parent).collect();
        above.reverse();
        let mut style = self.root.clone();
        let mut total = Matrix::IDENTITY;
        for node in above {
            style = style.of(&tree.nodes[node])?;
            if node != 0 {
                total = self.matrix(node, &style, view)?.then(&total);
            }
        }
        let total = total.then(&matrix).then(&flip);
        let far = Rect::new(-4.0 * units, -4.0 * units, 5.0 * units, 5.0 * units);
        let area = if node == 0 {
            let style = style.of(&tree.nodes[0])?;
            self.children_area(0, &style, view, true)?
        } else {
            self.child_area(node, &style, view, None, true)?
        };
        let area = match area {
            Area::Nothing => return Ok(None),
            Area::Rect(area) => intersection(transformed(area, total), far),
            Area::Everything => far,
        };
        if area.width() <= 0.0 || area.height() <= 0.0 {
            return Ok(None);
        }
        let mut canvas = Canvas::new(area, Matrix::IDENTITY);
        canvas.resources = resources.clone();
        if !canvas.transform(total) {
            return Ok(None);
        }
        if node == 0 {
            let style = style.of(&tree.nodes[0])?;
            self.draw_children(0, &style, view, &mut canvas)?;
        } else {
            self.draw(node, &style, view, &mut canvas)?;
        }
        Ok(Some((canvas, area)))
    }

    fn check_animations(&self) -> Result<()> {
        const ANIMATIONS: [&str; 5] = ["animate", "animateTransform", "animateMotion", "animateColor", "set"];
        if self.tree.nodes.iter().any(|node| ANIMATIONS.contains(&node.tag.as_str())) {
            return Err(unsupported("animations"));
        }
        Ok(())
    }

    pub(super) fn draw(&mut self, node: usize, parent: &Style, view: View, canvas: &mut Canvas) -> Result<()> {
        self.enter()?;
        let instance = self.instance.take();
        let result = self.draw_element(node, parent, view, instance, canvas);
        self.leave();
        result
    }

    pub(super) fn draw_children(&mut self, node: usize, style: &Style, view: View, canvas: &mut Canvas) -> Result<()> {
        let tree = self.tree;
        tree.elements(node).try_for_each(|child| self.draw(child, style, view, canvas))
    }

    /// The transformation of an element, with the place of `use`: that is also
    /// where its clipping path, its mask and its filter are (SVG 2, 5.5).
    pub(super) fn matrix(&mut self, node: usize, style: &Style, view: View) -> Result<Matrix> {
        let matrix = self.own_matrix(node, style, view)?;
        if self.tree.nodes[node].tag != "use" {
            return Ok(matrix);
        }
        let x = self.length(node, "x", style, view.0)?.unwrap_or(0.0);
        let y = self.length(node, "y", style, view.1)?.unwrap_or(0.0);
        Ok(Matrix::translate(x, y).then(&matrix))
    }

    fn own_matrix(&mut self, node: usize, style: &Style, view: View) -> Result<Matrix> {
        let element = &self.tree.nodes[node];
        let name = match element.tag.as_str() {
            "pattern" => "patternTransform",
            "linearGradient" | "radialGradient" => "gradientTransform",
            _ => "transform",
        };
        let value = match style.property(element, "transform")? {
            Some(value) => Some(value),
            None => element.attribute(name).map(str::to_owned),
        };
        let Some(value) = value else { return Ok(Matrix::IDENTITY) };
        let Some(matrix) = transform(&value, style.font_size, view)? else { return Ok(Matrix::IDENTITY) };
        if style.property(element, "transform-box")?.is_some_and(|value| value != "view-box") {
            return Err(unsupported("the property transform-box"));
        }
        let Some(origin) = style.property(element, "transform-origin")? else { return Ok(matrix) };
        let mut places = [0.0, 0.0];
        let mut words: Vec<&str> = origin.split_whitespace().collect();
        // Words can be in the other order.
        if let [first, second, ..] = words.as_mut_slice()
            && (matches!(*first, "top" | "bottom") || matches!(*second, "left" | "right"))
        {
            std::mem::swap(first, second);
        }
        for (i, word) in words.iter().take(2).enumerate() {
            let whole = if i == 0 { view.0 } else { view.1 };
            match *word {
                "left" => places[0] = 0.0,
                "right" => places[0] = view.0,
                "top" => places[1] = 0.0,
                "bottom" => places[1] = view.1,
                "center" => places[i] = whole / 2.0,
                _ => places[i] = length(word)?.map_or(0.0, |v| v.resolve(style.font_size, whole)),
            }
        }
        if let [one] = words.as_slice() {
            // The other one is the middle.
            if matches!(*one, "top" | "bottom") {
                places[0] = view.0 / 2.0;
            } else {
                places[1] = view.1 / 2.0;
            }
        }
        let [x, y] = places;
        Ok(Matrix::translate(-x, -y).then(&matrix).then(&Matrix::translate(x, y)))
    }

    fn draw_element(
        &mut self,
        node: usize,
        parent: &Style,
        view: View,
        instance: Instance,
        canvas: &mut Canvas,
    ) -> Result<()> {
        let tree = self.tree;
        let element = &tree.nodes[node];
        match element.tag.as_str() {
            "symbol" if instance.is_none() => return Ok(()),
            // Text of glyphs is not shown (OpenType, table `SVG `).
            "text" if self.inherits => return Ok(()),
            "svg" | "symbol" | "g" | "a" | "use" | "switch" | "image" | "text" | "path" | "rect" | "circle"
            | "ellipse" | "line" | "polyline" | "polygon" => {}
            "foreignObject" => {
                return if parent.property(element, "display")?.as_deref() == Some("none") {
                    Ok(())
                } else {
                    Err(unsupported("the element foreignObject"))
                };
            }
            // Definitions, and what SVG does not know.
            _ => return Ok(()),
        }
        let style = Rc::new(parent.of(element)?);
        if style.property(element, "display")?.as_deref() == Some("none") {
            return Ok(());
        }
        let matrix = self.matrix(node, &style, view)?;
        let mut group = Group::default();
        if !self.clipping {
            group = self.group_properties(node, &style)?;
        }
        if group.opacity <= 0.0 {
            return Ok(());
        }
        let clip = match style.property(element, "clip-path")?.filter(|value| value != "none") {
            Some(value) => {
                let Some(id) = super::style::reference(&value) else {
                    return Err(unsupported(&format!("the clipping path {value}")));
                };
                canvas.save();
                let result = if canvas.transform(matrix) {
                    self.clip(&id, node, &style, view, instance, canvas)
                } else {
                    Ok(Clip::Nothing)
                };
                let clip = result?;
                canvas.restore();
                clip
            }
            None => Clip::Everything,
        };
        if matches!(clip, Clip::Nothing) {
            return Ok(());
        }
        let is_saved = matrix != Matrix::IDENTITY || !matches!(clip, Clip::Everything) || group.needs_form();
        if !is_saved && group.opacity == 1.0 {
            return self.contents(node, &style, view, instance, 1.0, canvas);
        }
        canvas.save();
        if canvas.transform(matrix) {
            self.draw_group(node, &style, view, instance, &group, clip, canvas)?;
        }
        canvas.restore();
        Ok(())
    }

    /// Draws an element whose transformation is in effect.
    #[allow(clippy::too_many_arguments)]
    fn draw_group(
        &mut self,
        node: usize,
        style: &Rc<Style>,
        view: View,
        instance: Instance,
        group: &Group,
        clip: Clip,
        canvas: &mut Canvas,
    ) -> Result<()> {
        let mut masks = Vec::new();
        match clip {
            Clip::Paths(paths) => paths.iter().for_each(|(steps, rule)| canvas.clip(steps, *rule)),
            Clip::Group(group) => masks.push(SoftMask::Alpha { group, transfer: None }),
            Clip::Everything | Clip::Nothing => {}
        }
        if let Some(id) = &group.mask {
            match self.mask(id, node, style, view, instance, canvas)? {
                Some(Some(mask)) => masks.push(mask),
                // A mask without size hides everything.
                Some(None) => return Ok(()),
                None => {}
            }
        }
        if masks.is_empty() && !group.needs_form() && (group.opacity == 1.0 || self.is_single(node, style)) {
            return self.contents(node, style, view, instance, group.opacity, canvas);
        }
        if canvas.raster.as_ref().is_some_and(|raster| raster.level >= MAX_LEVELS) {
            return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: too many groups in each other in a filter"));
        }
        let (mut form, area) = if let Some(filter) = &group.filter {
            let Some(found) = self.filtered(node, style, view, instance, filter, canvas)? else { return Ok(()) };
            found
        } else {
            let area = match self.area_of(node, style, view, instance, true)? {
                Area::Nothing => return Ok(()),
                Area::Rect(area) => intersection(canvas.area(), area),
                Area::Everything => canvas.area(),
            };
            if area.width() <= 0.0 || area.height() <= 0.0 {
                return Ok(());
            }
            let mut inner = canvas.inner(area);
            self.contents(node, style, view, instance, 1.0, &mut inner)?;
            (self.finish(inner, area, ColorSpace::DeviceRgb, group.is_isolated)?, area)
        };
        let last = masks.pop();
        for mask in masks {
            let mut outer = canvas.inner(area);
            self.set_mask(&mut outer, mask)?;
            self.draw_form(&mut outer, form);
            form = self.finish(outer, area, ColorSpace::DeviceRgb, true)?;
        }
        if let Some(mask) = last {
            self.set_mask(canvas, mask)?;
        }
        if let Some(blend_mode) = group.blend {
            self.has_blend = true;
            if let Some(raster) = &mut canvas.raster {
                raster.set_blend(blend_mode.name());
            }
            self.use_state(canvas, &ExtGState { blend_mode: Some(blend_mode), ..ExtGState::default() })?;
        }
        self.set_state(canvas, [group.opacity; 2])?;
        self.draw_form(canvas, form);
        Ok(())
    }

    /// Draws a form of [`Painter::finish`].
    pub(super) fn draw_form(&mut self, canvas: &mut Canvas, form: ObjectId) {
        let name = canvas.resources.add(ResourceKind::XObject, form);
        canvas.content.draw_xobject(&name);
        if let (Some(raster), Some(grid)) = (&mut canvas.raster, self.grids.remove(&form)) {
            raster.draw_group(&grid);
        }
    }

    /// A transparency group with this content, which is used once.
    pub(super) fn finish(
        &mut self,
        mut canvas: Canvas,
        area: Rect,
        space: ColorSpace,
        isolated: bool,
    ) -> Result<ObjectId> {
        let raster = canvas.raster.take();
        let mut form = FormBuilder::new(area);
        form.set_group(if isolated { TransparencyGroup::isolated(space) } else { TransparencyGroup::default() });
        (form.content, form.resources) = (canvas.take_content(), canvas.resources);
        let id = self.doc.add_form(form)?;
        if let Some(raster) = raster {
            self.grids.insert(id, raster.grid);
        }
        Ok(id)
    }

    fn use_state(&mut self, canvas: &mut Canvas, state: &ExtGState) -> Result<()> {
        let name = self.state(canvas, state)?;
        canvas.content.graphics_state(&name);
        Ok(())
    }

    fn state(&mut self, canvas: &mut Canvas, state: &ExtGState) -> Result<telchar_syntax::Name> {
        let key = format!("{state:?}");
        let id = match self.states.get(&key) {
            Some(id) => *id,
            None => {
                let id = self.doc.add_ext_gstate(state)?;
                self.states.insert(key, id);
                id
            }
        };
        Ok(canvas.resources.add(ResourceKind::ExtGState, id))
    }

    pub(super) fn set_mask(&mut self, canvas: &mut Canvas, mask: SoftMask) -> Result<()> {
        if let Some(raster) = &mut canvas.raster {
            let (SoftMask::Alpha { group, .. } | SoftMask::Luminosity { group, .. }) = &mask else {
                return Err(unsupported("such masks"));
            };
            if let Some(grid) = self.grids.remove(group) {
                raster.set_mask(&grid, matches!(mask, SoftMask::Luminosity { .. }));
            }
        }
        self.use_state(canvas, &ExtGState { soft_mask: Some(mask), ..ExtGState::default() })
    }

    /// Sets the opacity of areas and of lines.
    pub(super) fn set_state(&mut self, canvas: &mut Canvas, alpha: [f64; 2]) -> Result<()> {
        let [fill, stroke] = alpha.map(|alpha| (alpha * 1000.0).round() / 1000.0);
        if let Some(raster) = &mut canvas.raster {
            raster.set_alpha([fill, stroke]);
        }
        if canvas.opacity().is_none() && fill == 1.0 && stroke == 1.0 {
            return Ok(());
        }
        let state = ExtGState { fill_alpha: Some(fill), stroke_alpha: Some(stroke), ..ExtGState::default() };
        let name = self.state(canvas, &state)?;
        if canvas.opacity() != Some(&name) {
            canvas.set_opacity(name);
        }
        Ok(())
    }

    /// The properties that make an element a group.
    fn group_properties(&mut self, node: usize, style: &Style) -> Result<Group> {
        let element = &self.tree.nodes[node];
        let mut out = Group::default();
        if let Some(value) = style.property(element, "opacity")? {
            out.opacity = opacity(&value).unwrap_or(1.0);
        }
        if let Some(value) = style.property(element, "filter")?.filter(|value| value != "none") {
            out.filter = Some(value);
        }
        if let Some(value) = style.property(element, "mask")?.filter(|value| value != "none") {
            let Some(id) = super::style::reference(&value) else {
                return Err(unsupported(&format!("the mask {value}")));
            };
            out.mask = Some(id);
        }
        if let Some(value) = style.property(element, "mix-blend-mode")? {
            out.blend = match value.to_ascii_lowercase().as_str() {
                "multiply" => Some(BlendMode::Multiply),
                "screen" => Some(BlendMode::Screen),
                "overlay" => Some(BlendMode::Overlay),
                "darken" => Some(BlendMode::Darken),
                "lighten" => Some(BlendMode::Lighten),
                "color-dodge" => Some(BlendMode::ColorDodge),
                "color-burn" => Some(BlendMode::ColorBurn),
                "hard-light" => Some(BlendMode::HardLight),
                "soft-light" => Some(BlendMode::SoftLight),
                "difference" => Some(BlendMode::Difference),
                "exclusion" => Some(BlendMode::Exclusion),
                "hue" => Some(BlendMode::Hue),
                "saturation" => Some(BlendMode::Saturation),
                "color" => Some(BlendMode::Color),
                "luminosity" => Some(BlendMode::Luminosity),
                "plus-lighter" | "plus-darker" => return Err(unsupported(&format!("the blend mode {value}"))),
                _ => None,
            };
        }
        out.is_alone = style.property(element, "isolation")?.as_deref() == Some("isolate");
        Ok(out)
    }

    /// Whether an element paints only once at each place, so that its opacity
    /// is the one of what it paints.
    fn is_single(&self, node: usize, style: &Style) -> bool {
        match self.tree.nodes[node].tag.as_str() {
            "image" => true,
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                (style.fill == Paint::None || style.stroke == Paint::None) && style.markers.iter().all(Option::is_none)
            }
            _ => false,
        }
    }

    /// Draws what an element shows itself.
    pub(super) fn contents(
        &mut self,
        node: usize,
        style: &Rc<Style>,
        view: View,
        instance: Instance,
        opacity: f64,
        canvas: &mut Canvas,
    ) -> Result<()> {
        let tree = self.tree;
        match tree.nodes[node].tag.as_str() {
            "g" | "a" => self.draw_children(node, style, view, canvas),
            "svg" | "symbol" => {
                let [x, y, width, height] = self.viewport(node, style, view, instance)?;
                let Some((matrix, inner)) = self.view(node, width, height)? else { return Ok(()) };
                canvas.save();
                if canvas.transform(Matrix::translate(x, y)) {
                    // The form has the size of the image.
                    if node != 0 && self.is_cut(node, style)? {
                        canvas.clip_rectangle(Rect::from_size(width, height));
                    }
                    if canvas.transform(matrix) {
                        self.draw_children(node, style, inner, canvas)?;
                    }
                }
                canvas.restore();
                Ok(())
            }
            "switch" => match self.chosen(node) {
                Some(child) => self.draw(child, style, view, canvas),
                None => Ok(()),
            },
            "use" => {
                let Some((target, size)) = self.target(node)? else { return Ok(()) };
                self.used.push(target);
                self.instance = matches!(tree.nodes[target].tag.as_str(), "svg" | "symbol").then_some(size);
                let result = self.draw(target, style, view, canvas);
                self.used.pop();
                result
            }
            "image" => self.draw_image(node, style, view, opacity, canvas),
            "text" => self.draw_text(node, style, view, opacity, canvas),
            _ => {
                let Some(steps) = self.shape(node, style, view)? else { return Ok(()) };
                if !steps.iter().any(|step| !matches!(step, Step::Move(_))) {
                    return Ok(());
                }
                let own = tree.nodes[node].attribute("pathLength").and_then(|v| v.trim().parse::<f64>().ok());
                let scale = match own.filter(|own| *own > 0.0 && !style.dashes.is_empty()) {
                    Some(own) => Track::new(&steps).length() / own,
                    None => 1.0,
                };
                let area = bounds(&steps);
                let thing = Thing::Path(&steps, scale);
                let has_markers = matches!(tree.nodes[node].tag.as_str(), "path" | "line" | "polyline" | "polygon")
                    && style.markers.iter().any(Option::is_some)
                    && !self.clipping;
                let non_scaling = self.is_non_scaling(node, style)?;
                if !has_markers {
                    return self.paint_with(&thing, style, area, view, opacity, non_scaling, canvas);
                }
                // Markers are between the area and the line if the order says so.
                for part in style.order {
                    let mut only = (**style).clone();
                    match part {
                        Part::Fill => only.stroke = Paint::None,
                        Part::Stroke => only.fill = Paint::None,
                        Part::Markers => {
                            self.draw_markers(&steps, style, view, canvas)?;
                            continue;
                        }
                    }
                    self.paint_with(&thing, &only, area, view, opacity, non_scaling, canvas)?;
                }
                Ok(())
            }
        }
    }

    fn is_non_scaling(&self, node: usize, style: &Style) -> Result<bool> {
        Ok(style.property(&self.tree.nodes[node], "vector-effect")?.as_deref() == Some("non-scaling-stroke"))
    }

    /// Whether what is outside of the viewport is cut off.
    pub(super) fn is_cut(&self, node: usize, style: &Style) -> Result<bool> {
        let overflow = style.property(&self.tree.nodes[node], "overflow")?;
        Ok(!matches!(overflow.as_deref(), Some("visible" | "auto")))
    }

    /// A length of an attribute or a property in user units.
    pub(super) fn length(&self, node: usize, name: &str, style: &Style, whole: f64) -> Result<Option<f64>> {
        let element = &self.tree.nodes[node];
        let value = match style.property(element, name)?.filter(|value| value != "auto") {
            Some(value) => Some(value),
            None => element.attribute(name).map(str::to_owned),
        };
        Ok(value.map_or(Ok(None), |value| length(&value))?.map(|value| value.resolve(style.font_size, whole)))
    }

    /// x, y, width and height of `svg` and `symbol`.
    fn viewport(&self, node: usize, style: &Style, view: View, instance: Instance) -> Result<[f64; 4]> {
        let [width, height] = instance.unwrap_or_default();
        let given = |value: Option<Length>, whole: f64| value.map(|value| value.resolve(style.font_size, whole));
        let size = |given: Option<f64>, name: &str, whole: f64| -> Result<f64> {
            Ok(match given {
                Some(given) => given,
                None => self.length(node, name, style, whole)?.unwrap_or(whole),
            })
        };
        let place = |name: &str, whole: f64| -> Result<f64> {
            Ok(if node == 0 { 0.0 } else { self.length(node, name, style, whole)?.unwrap_or(0.0) })
        };
        Ok([
            place("x", view.0)?,
            place("y", view.1)?,
            size(given(width, view.0), "width", view.0)?,
            size(given(height, view.1), "height", view.1)?,
        ])
    }

    /// How the `viewBox` of an element fills a size, and the size of its
    /// content; `None` if nothing is visible.
    pub(super) fn view(&self, node: usize, width: f64, height: f64) -> Result<Option<(Matrix, View)>> {
        if width <= 0.0 || height <= 0.0 {
            return Ok(None);
        }
        let element = &self.tree.nodes[node];
        let Some(area) = element.attribute("viewBox").and_then(view_box) else {
            return Ok(Some((Matrix::IDENTITY, (width, height))));
        };
        if area.width() <= 0.0 || area.height() <= 0.0 {
            return Ok(None);
        }
        let fit = element.attribute("preserveAspectRatio").unwrap_or_default();
        Ok(Some((fitted(area, (width, height), fit), (area.width(), area.height()))))
    }

    /// The child of `switch` that is shown.
    fn chosen(&self, node: usize) -> Option<usize> {
        self.tree.elements(node).find(|child| {
            let child = &self.tree.nodes[*child];
            let english = |value: &str| value.split(',').any(|one| one.trim().to_ascii_lowercase().starts_with("en"));
            !matches!(child.tag.as_str(), "foreignObject" | "title" | "desc" | "metadata")
                && child.attribute("requiredExtensions").is_none_or(str::is_empty)
                && child.attribute("systemLanguage").is_none_or(english)
        })
    }

    /// What `use` shows, and its size.
    fn target(&self, node: usize) -> Result<Option<(usize, [Option<Length>; 2])>> {
        let element = &self.tree.nodes[node];
        let Some(href) = element.href() else { return Ok(None) };
        let Some(id) = href.strip_prefix('#') else {
            return Err(unsupported("elements of other files"));
        };
        let Some(target) = self.tree.find(id) else { return Ok(None) };
        // What contains itself is not shown.
        let mut above = std::iter::successors(Some(node), |node| self.tree.nodes[*node].parent);
        if self.used.contains(&target) || above.any(|one| one == target) {
            return Ok(None);
        }
        let mut size = [None; 2];
        for (size, name) in size.iter_mut().zip(["width", "height"]) {
            *size = element.value(name).map_or(Ok(None), length)?;
        }
        Ok(Some((target, size)))
    }

    /// The outline of a basic shape or a path.
    pub(super) fn shape(&mut self, node: usize, style: &Style, view: View) -> Result<Option<Vec<Step>>> {
        let diagonal = diagonal(view);
        let of = |name: &str, whole: f64| self.length(node, name, style, whole);
        let x = |name: &str| of(name, view.0).map(Option::unwrap_or_default);
        let y = |name: &str| of(name, view.1).map(Option::unwrap_or_default);
        let element = &self.tree.nodes[node];
        let steps = match element.tag.as_str() {
            "path" => {
                let data = match element.property("d").and_then(|value| super::values::function(value, "path")) {
                    Some(data) => data.trim().trim_matches(['"', '\'']),
                    None => element.attribute("d").unwrap_or_default(),
                };
                Some(path(data))
            }
            "rect" => {
                let (width, height) = (x("width")?, y("height")?);
                if width <= 0.0 || height <= 0.0 {
                    return Ok(None);
                }
                // One that is missing is like the other one.
                let radius = |name| of(name, if name == "rx" { view.0 } else { view.1 });
                let (rx, ry) = (radius("rx")?.filter(|r| *r >= 0.0), radius("ry")?.filter(|r| *r >= 0.0));
                let (rx, ry) = (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0));
                Some(rectangle(x("x")?, y("y")?, width, height, (rx.min(width / 2.0), ry.min(height / 2.0))))
            }
            "circle" => {
                let r = of("r", diagonal)?.unwrap_or(0.0);
                (r > 0.0).then(|| Ok::<_, Error>(ellipse(x("cx")?, y("cy")?, r, r))).transpose()?
            }
            "ellipse" => {
                let (rx, ry) = (of("rx", view.0)?, of("ry", view.1)?);
                let (rx, ry) = (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0));
                (rx > 0.0 && ry > 0.0).then(|| Ok::<_, Error>(ellipse(x("cx")?, y("cy")?, rx, ry))).transpose()?
            }
            "line" => Some(vec![Step::Move((x("x1")?, y("y1")?)), Step::Line((x("x2")?, y("y2")?))]),
            "polyline" | "polygon" => {
                let mut scanner = Scanner::new(element.attribute("points").unwrap_or_default());
                let mut steps = Vec::new();
                // What is before an error is shown.
                while let Some(x) = scanner.number() {
                    scanner.skip_separator();
                    let Some(y) = scanner.number() else { break };
                    scanner.skip_separator();
                    steps.push(if steps.is_empty() { Step::Move((x, y)) } else { Step::Line((x, y)) });
                }
                if element.tag == "polygon" && !steps.is_empty() {
                    steps.push(Step::Close);
                }
                Some(steps)
            }
            _ => None,
        };
        self.count_steps(steps.as_ref().map_or(0, Vec::len))?;
        Ok(steps)
    }

    /// Where an element is, without its own transformation; with `with_lines`,
    /// everything that it can paint.
    pub(super) fn area_of(
        &mut self,
        node: usize,
        style: &Rc<Style>,
        view: View,
        instance: Instance,
        with_lines: bool,
    ) -> Result<Area> {
        self.enter()?;
        let area = self.element_area(node, style, view, instance, with_lines);
        self.leave();
        area
    }

    fn children_area(&mut self, node: usize, style: &Style, view: View, with_lines: bool) -> Result<Area> {
        let tree = self.tree;
        let mut all = Area::Nothing;
        for child in tree.elements(node) {
            all = all.and(self.child_area(child, style, view, None, with_lines)?);
        }
        Ok(all)
    }

    fn child_area(
        &mut self,
        child: usize,
        parent: &Style,
        view: View,
        instance: Instance,
        with_lines: bool,
    ) -> Result<Area> {
        let element = &self.tree.nodes[child];
        if element.tag == "symbol" && instance.is_none() {
            return Ok(Area::Nothing);
        }
        let style = Rc::new(parent.of(element)?);
        if style.property(element, "display")?.as_deref() == Some("none") {
            return Ok(Area::Nothing);
        }
        let matrix = self.matrix(child, &style, view)?;
        let filter = if with_lines { style.property(element, "filter")?.filter(|value| value != "none") } else { None };
        let area = match filter {
            Some(filter) => self.filtered_area(child, &style, view, instance, &filter)?,
            None => self.area_of(child, &style, view, instance, with_lines)?,
        };
        Ok(match area {
            Area::Rect(area) => Area::Rect(transformed(area, matrix)),
            other => other,
        })
    }

    fn element_area(
        &mut self,
        node: usize,
        style: &Rc<Style>,
        view: View,
        instance: Instance,
        with_lines: bool,
    ) -> Result<Area> {
        let moved = |area: Area, matrix: Matrix| match area {
            Area::Rect(area) => Area::Rect(transformed(area, matrix)),
            other => other,
        };
        let tree = self.tree;
        Ok(match tree.nodes[node].tag.as_str() {
            "g" | "a" => self.children_area(node, style, view, with_lines)?,
            "svg" | "symbol" => {
                let [x, y, width, height] = self.viewport(node, style, view, instance)?;
                let Some((matrix, inner)) = self.view(node, width, height)? else { return Ok(Area::Nothing) };
                let area = self.children_area(node, style, inner, with_lines)?;
                moved(area, matrix.then(&Matrix::translate(x, y)))
            }
            "switch" => match self.chosen(node) {
                Some(child) => self.child_area(child, style, view, None, with_lines)?,
                None => Area::Nothing,
            },
            "use" => {
                let Some((target, size)) = self.target(node)? else { return Ok(Area::Nothing) };
                self.used.push(target);
                let instance = matches!(tree.nodes[target].tag.as_str(), "svg" | "symbol").then_some(size);
                let area = self.child_area(target, style, view, instance, with_lines);
                self.used.pop();
                area?
            }
            "image" => {
                let size = self.image_place(node, style, view, None)?;
                size.map_or(Area::Everything, |[x, y, w, h]| {
                    Area::Rect(Rect { llx: x, lly: y, urx: x + w, ury: y + h })
                })
            }
            "text" if self.inherits => Area::Nothing,
            "text" => {
                let area = self.layout(node, style, view)?.area();
                match area {
                    // Letters can be larger than their font says.
                    Area::Rect(area) if with_lines => {
                        let more = style.font_size + self.line_reach(style, view);
                        Area::Rect(wider(area, more))
                    }
                    other => other,
                }
            }
            _ => {
                let Some(steps) = self.shape(node, style, view)? else { return Ok(Area::Nothing) };
                let Some(area) = bounds(&steps) else { return Ok(Area::Nothing) };
                if !with_lines {
                    return Ok(Area::Rect(area));
                }
                if style.markers.iter().any(Option::is_some) || self.is_non_scaling(node, style)? {
                    return Ok(Area::Everything);
                }
                Area::Rect(wider(area, self.line_reach(style, view)))
            }
        })
    }

    /// How far a line can be away from its path.
    pub(super) fn line_reach(&self, style: &Style, view: View) -> f64 {
        if style.stroke == Paint::None {
            return 0.0;
        }
        let width = style.stroke_width.resolve(style.font_size, diagonal(view));
        width / 2.0 * style.miter_limit.max(1.5)
    }

    /// The rectangle around an element that others are relative to.
    fn object_area(&mut self, node: usize, style: &Rc<Style>, view: View, instance: Instance) -> Result<Option<Rect>> {
        Ok(match self.area_of(node, style, view, instance, false)? {
            Area::Rect(area) => Some(area),
            Area::Nothing => None,
            Area::Everything => return Err(unsupported("masks that are relative to an image without a size")),
        })
    }

    /// What a clipping path leaves of an element.
    fn clip(
        &mut self,
        id: &str,
        node: usize,
        style: &Rc<Style>,
        view: View,
        instance: Instance,
        canvas: &Canvas,
    ) -> Result<Clip> {
        // One that does not exist changes nothing.
        let Some(clip) = self.find(id, &["clipPath"]) else { return Ok(Clip::Everything) };
        let unit = if self.tree.nodes[clip].attribute("clipPathUnits") == Some("objectBoundingBox") {
            match self.object_area(node, style, view, instance)? {
                Some(area) if area.width() > 0.0 && area.height() > 0.0 => unit_matrix(area),
                _ => return Ok(Clip::Nothing),
            }
        } else {
            Matrix::IDENTITY
        };
        if self.used.contains(&clip) {
            return Ok(Clip::Everything);
        }
        self.enter()?;
        self.used.push(clip);
        let result = self.clip_of(clip, unit, (node, style, instance), view, canvas);
        self.used.pop();
        self.leave();
        result
    }

    /// `of` is the element that is clipped.
    fn clip_of(
        &mut self,
        clip: usize,
        unit: Matrix,
        of: (usize, &Rc<Style>, Instance),
        view: View,
        canvas: &Canvas,
    ) -> Result<Clip> {
        let tree = self.tree;
        let style = self.style_of(clip)?;
        let inside = self.view_at(clip)?;
        let matrix = self.matrix(clip, &style, inside)?.then(&unit);
        let mut paths: Option<Vec<(Vec<Step>, FillRule)>> = Some(Vec::new());
        let mut count = 0;
        for child in tree.elements(clip) {
            let element = &tree.nodes[child];
            if !matches!(
                element.tag.as_str(),
                "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "text" | "use"
            ) {
                continue;
            }
            let child_style = style.of(element)?;
            if child_style.property(element, "display")?.as_deref() == Some("none") || !child_style.visible {
                continue;
            }
            count += 1;
            let is_clipped = child_style.property(element, "clip-path")?.is_some_and(|value| value != "none");
            let steps = if is_clipped || matches!(element.tag.as_str(), "text" | "use") {
                paths = None;
                continue;
            } else {
                self.shape(child, &child_style, inside)?
            };
            let place = self.matrix(child, &child_style, inside)?.then(&matrix);
            let steps: Vec<Step> = steps.unwrap_or_default().iter().map(|step| step.transformed(&place)).collect();
            if bounds(&steps).is_some_and(|area| area.width() > 0.0 && area.height() > 0.0)
                && let Some(paths) = &mut paths
            {
                paths.push((steps, child_style.clip_rule));
            }
        }
        if count == 0 {
            return Ok(Clip::Nothing);
        }
        // The clipping path can have one itself.
        let outer = style.property(&tree.nodes[clip], "clip-path")?.filter(|value| value != "none");
        if outer.is_none()
            && let Some(paths) = paths
        {
            if paths.is_empty() {
                return Ok(Clip::Nothing);
            }
            if let [_] = paths.as_slice() {
                return Ok(Clip::Paths(paths));
            }
            // Several that do not touch each other are one path.
            let areas: Vec<Rect> = paths.iter().filter_map(|(steps, _)| bounds(steps)).collect();
            let touch = |a: &Rect, b: &Rect| a.llx <= b.urx && b.llx <= a.urx && a.lly <= b.ury && b.lly <= a.ury;
            let rule = paths[0].1;
            if paths.len() <= 200
                && paths.iter().all(|path| path.1 == rule)
                && areas.iter().enumerate().all(|(i, a)| !areas[..i].iter().any(|b| touch(a, b)))
            {
                return Ok(Clip::Paths(vec![(paths.into_iter().flat_map(|path| path.0).collect(), rule)]));
            }
        }
        // Everything else is a mask.
        let area = canvas.area();
        let mut inner = canvas.inner(area);
        let before = std::mem::replace(&mut self.clipping, true);
        let result = self.draw_clip(clip, &style, matrix, inside, &mut inner);
        self.clipping = before;
        result?;
        let mut group = self.finish(inner, area, ColorSpace::DeviceGray, true)?;
        if let Some(value) = outer {
            let Some(id) = super::style::reference(&value) else {
                return Err(unsupported(&format!("the clipping path {value}")));
            };
            let mut shown = canvas.inner(area);
            // It has units of its own, for the same element.
            match self.clip(&id, of.0, of.1, view, of.2, canvas)? {
                Clip::Nothing => return Ok(Clip::Nothing),
                Clip::Everything => {}
                Clip::Paths(paths) => paths.iter().for_each(|(steps, rule)| shown.clip(steps, *rule)),
                Clip::Group(group) => self.set_mask(&mut shown, SoftMask::Alpha { group, transfer: None })?,
            }
            self.draw_form(&mut shown, group);
            group = self.finish(shown, area, ColorSpace::DeviceGray, true)?;
        }
        Ok(Clip::Group(group))
    }

    fn draw_clip(&mut self, clip: usize, style: &Style, matrix: Matrix, view: View, canvas: &mut Canvas) -> Result<()> {
        if !canvas.transform(matrix) {
            return Ok(());
        }
        let tree = self.tree;
        for child in tree.elements(clip) {
            // Groups are not allowed here.
            if !matches!(tree.nodes[child].tag.as_str(), "g" | "svg" | "image" | "a" | "switch") {
                self.draw(child, style, view, canvas)?;
            }
        }
        Ok(())
    }

    /// A mask: `None` if there is none, `Some(None)` if it hides everything.
    #[allow(clippy::option_option)]
    fn mask(
        &mut self,
        id: &str,
        node: usize,
        style: &Rc<Style>,
        view: View,
        instance: Instance,
        canvas: &Canvas,
    ) -> Result<Option<Option<SoftMask>>> {
        let Some(mask) = self.find(id, &["mask"]).filter(|mask| !self.used.contains(mask)) else { return Ok(None) };
        let element = &self.tree.nodes[mask];
        let by_object = element.attribute("maskUnits") != Some("userSpaceOnUse");
        let contents_by_object = element.attribute("maskContentUnits") == Some("objectBoundingBox");
        let unit = if by_object || contents_by_object {
            match self.object_area(node, style, view, instance)? {
                Some(area) if area.width() > 0.0 && area.height() > 0.0 => unit_matrix(area),
                _ => return Ok(Some(None)),
            }
        } else {
            Matrix::IDENTITY
        };
        let mask_style = self.style_of(mask)?;
        let inside = self.view_at(mask)?;
        let whole = if by_object { (1.0, 1.0) } else { inside };
        let place = |name: &str, whole: f64, default: f64| -> Result<f64> {
            Ok(self.length(mask, name, &mask_style, whole)?.unwrap_or(default * whole))
        };
        let (x, y) = (place("x", whole.0, -0.1)?, place("y", whole.1, -0.1)?);
        let (width, height) = (place("width", whole.0, 1.2)?, place("height", whole.1, 1.2)?);
        if width <= 0.0 || height <= 0.0 {
            return Ok(Some(None));
        }
        let mut region = Rect { llx: x, lly: y, urx: x + width, ury: y + height };
        if by_object {
            region = transformed(region, unit);
        }
        let area = intersection(canvas.area(), region);
        if area.width() <= 0.0 || area.height() <= 0.0 {
            return Ok(Some(None));
        }
        let mut inner = canvas.inner(area);
        // The form is cut there, its pixels are not.
        if let Some(raster) = &mut inner.raster {
            let steps = rectangle(area.llx, area.lly, area.width(), area.height(), (0.0, 0.0));
            raster.clip(&steps, FillRule::NonZero, &Matrix::IDENTITY);
        }
        self.enter()?;
        self.used.push(mask);
        let result = if !contents_by_object || inner.transform(unit) {
            self.draw_children(mask, &mask_style, inside, &mut inner)
        } else {
            Ok(())
        };
        self.used.pop();
        self.leave();
        result?;
        let mut group = self.finish(inner, area, ColorSpace::DeviceRgb, true)?;
        let is_alpha = mask_style.property(element, "mask-type")?.as_deref() == Some("alpha");
        let of = |group| match is_alpha {
            true => SoftMask::Alpha { group, transfer: None },
            false => SoftMask::Luminosity { group, backdrop: None, transfer: None },
        };
        // The mask can have one itself.
        if let Some(value) = mask_style.property(element, "mask")?
            && let Some(id) = super::style::reference(&value)
        {
            self.used.push(mask);
            let other = self.mask(&id, node, style, view, instance, canvas);
            self.used.pop();
            match other? {
                None => {}
                Some(None) => return Ok(Some(None)),
                Some(Some(other)) => {
                    let mut shown = canvas.inner(area);
                    self.set_mask(&mut shown, other)?;
                    self.draw_form(&mut shown, group);
                    group = self.finish(shown, area, ColorSpace::DeviceRgb, true)?;
                }
            }
        }
        Ok(Some(Some(of(group))))
    }

    /// Paints areas and lines.
    pub(super) fn paint(
        &mut self,
        thing: &Thing<'_>,
        style: &Style,
        area: Option<Rect>,
        view: View,
        opacity: f64,
        canvas: &mut Canvas,
    ) -> Result<()> {
        self.paint_with(thing, style, area, view, opacity, false, canvas)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_with(
        &mut self,
        thing: &Thing<'_>,
        style: &Style,
        area: Option<Rect>,
        view: View,
        opacity: f64,
        non_scaling: bool,
        canvas: &mut Canvas,
    ) -> Result<()> {
        if !style.visible {
            return Ok(());
        }
        // PDF fills what has no area with a thin line (8.5.3.3.1), and SVG
        // does not.
        let solid = if let Thing::Path(steps, _) = thing { with_area(steps) } else { None };
        let filled = match &solid {
            Some(steps) => (!steps.is_empty()).then_some(Thing::Path(steps, 1.0)),
            None => None,
        };
        let is_flat = solid.is_some() && filled.is_none();
        let filled = filled.as_ref().unwrap_or(thing);
        if self.clipping {
            if is_flat {
                return Ok(());
            }
            canvas.set_ink(false, Ink::Color([0; 3]));
            return self.put(filled, false, style, style.clip_rule, canvas);
        }
        let line = self.line(thing, style, view);
        let reach = if line.is_some() { self.line_reach(style, view) } else { 0.0 };
        let painted = area.map(|area| wider(area, reach));
        let fill = if is_flat {
            None
        } else {
            self.ready(&style.resolved(&style.fill), style.fill_opacity * opacity, area, painted, canvas)?
        };
        let stroke = match line {
            Some(_) => {
                self.ready(&style.resolved(&style.stroke), style.stroke_opacity * opacity, area, painted, canvas)?
            }
            None => None,
        };
        // Both at once, where that gives the same.
        if let (Some(fill), Some(stroke), Some(line), Thing::Path(steps, _)) = (&fill, &stroke, &line, thing)
            && style.order[0] == Part::Fill
            && solid.is_none()
            && !non_scaling
            && with_points(steps, style, 0).is_none()
            && let (Some(Ink::Color(_)), Some(Ink::Color(_))) = (&fill.ink, &stroke.ink)
            && fill.alpha == 1.0
            && stroke.alpha == 1.0
        {
            self.set_state(canvas, [1.0; 2])?;
            for (is_stroke, ready) in [(false, fill), (true, stroke)] {
                if let Some(ink) = &ready.ink {
                    canvas.set_ink(is_stroke, ink.clone());
                }
            }
            canvas.set_line(line);
            canvas.draw_both(steps, style.fill_rule);
            return Ok(());
        }
        for part in style.order {
            let (ready, is_stroke) = match part {
                Part::Fill => (&fill, false),
                Part::Stroke => (&stroke, true),
                Part::Markers => continue,
            };
            let Some(ready) = ready else { continue };
            let is_saved = ready.mask.is_some() || self.inherits || (is_stroke && non_scaling);
            if is_saved {
                canvas.save();
            }
            if let Some(mask) = &ready.mask {
                self.set_mask(canvas, mask.clone())?;
            }
            let alpha = if is_stroke { [1.0, ready.alpha] } else { [ready.alpha, 1.0] };
            self.set_state(canvas, alpha)?;
            match &ready.ink {
                Some(ink) => canvas.set_ink(is_stroke, ink.clone()),
                None if is_stroke => return Err(unsupported("lines of the colour of the text")),
                None => {}
            }
            if is_stroke && let Some(line) = &line {
                canvas.set_line(line);
            }
            match thing {
                Thing::Path(steps, _) if is_stroke && non_scaling => {
                    let total = canvas.total();
                    let Some(inverse) = total.inverse() else { return Ok(()) };
                    canvas.transform(inverse);
                    let steps: Vec<Step> = steps.iter().map(|step| step.transformed(&total)).collect();
                    self.put(&Thing::Path(&steps, 1.0), true, style, style.fill_rule, canvas)?;
                }
                _ => self.put(if is_stroke { thing } else { filled }, is_stroke, style, style.fill_rule, canvas)?,
            }
            if is_saved {
                canvas.restore();
            }
        }
        Ok(())
    }

    /// The parameters of lines; `None` without a line.
    fn line(&self, thing: &Thing<'_>, style: &Style, view: View) -> Option<Line> {
        let whole = diagonal(view);
        let width = style.stroke_width.resolve(style.font_size, whole);
        if width <= 0.0 || style.stroke == Paint::None {
            return None;
        }
        let scale = if let Thing::Path(_, scale) = thing { *scale } else { 1.0 };
        let mut dashes: Vec<f64> =
            style.dashes.iter().map(|dash| dash.resolve(style.font_size, whole) * scale).collect();
        let sum: f64 = dashes.iter().sum();
        if sum <= 0.0 || !sum.is_finite() {
            dashes.clear();
        }
        if dashes.len() % 2 == 1 {
            dashes.extend_from_within(..);
        }
        let mut phase = 0.0;
        if !dashes.is_empty() {
            // PDF has no negative phase.
            let length: f64 = dashes.iter().sum();
            phase = (style.dash_offset.resolve(style.font_size, whole) * scale).rem_euclid(length);
        }
        Some(Line { width, cap: style.cap, join: style.join, miter_limit: style.miter_limit, dashes, phase })
    }

    /// Fills a thing or draws its line with what is chosen already.
    fn put(
        &mut self,
        thing: &Thing<'_>,
        is_stroke: bool,
        style: &Style,
        rule: FillRule,
        canvas: &mut Canvas,
    ) -> Result<()> {
        match thing {
            Thing::Path(steps, _) => {
                let changed = if is_stroke { with_points(steps, style, canvas.content.more_decimals) } else { None };
                canvas.draw_path(changed.as_deref().unwrap_or(steps), is_stroke, rule);
            }
            Thing::Text(pieces) => {
                canvas.set_mode(if is_stroke { TextRenderingMode::Stroke } else { TextRenderingMode::Fill });
                for piece in *pieces {
                    canvas.save();
                    if canvas.transform(piece.matrix) {
                        let size = piece.style.font_size;
                        self.doc.show_text(
                            &mut canvas.resources,
                            &mut canvas.content,
                            piece.font,
                            size,
                            (0.0, 0.0),
                            &piece.text,
                        )?;
                        if canvas.raster.is_some() {
                            let outline = text_outline(self.doc.font(piece.font)?, size, &piece.text)?;
                            canvas.draw_pixels(&outline, is_stroke, FillRule::NonZero);
                        }
                    }
                    canvas.restore();
                }
            }
        }
        Ok(())
    }

    /// x, y, width and height of an image; `None` if the size is the one of
    /// the file, which is in `natural`.
    fn image_place(&self, node: usize, style: &Style, view: View, natural: Option<View>) -> Result<Option<[f64; 4]>> {
        let of = |name: &str, whole: f64| self.length(node, name, style, whole);
        let (x, y) = (of("x", view.0)?.unwrap_or(0.0), of("y", view.1)?.unwrap_or(0.0));
        let size = match (of("width", view.0)?, of("height", view.1)?, natural) {
            (Some(width), Some(height), _) => (width, height),
            (_, _, None) => return Ok(None),
            (None, None, Some(size)) => size,
            (Some(width), None, Some((w, h))) => (width, width * h / w),
            (None, Some(height), Some((w, h))) => (height * w / h, height),
        };
        Ok(Some([x, y, size.0, size.1]))
    }

    fn draw_image(
        &mut self,
        node: usize,
        style: &Rc<Style>,
        view: View,
        opacity: f64,
        canvas: &mut Canvas,
    ) -> Result<()> {
        if !style.visible || self.clipping {
            return Ok(());
        }
        let element = &self.tree.nodes[node];
        let Some(href) = element.href().filter(|href| !href.is_empty()) else { return Ok(()) };
        // The opacity is the one of an image as a whole.
        let is_group = opacity < 1.0;
        let known = self.images.get(&(node, is_group)).copied().filter(|_| canvas.raster.is_none());
        let mut grid = None;
        let (id, size) = match known {
            Some(known) => known,
            None => self.read_image(href, is_group, canvas.raster.is_some().then_some(&mut grid))?,
        };
        self.images.insert((node, is_group), (id, size));
        let Some([x, y, width, height]) = self.image_place(node, style, view, Some(size))? else { return Ok(()) };
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let fit = element.attribute("preserveAspectRatio").unwrap_or_default();
        let whole = Rect::from_size(size.0, size.1);
        let matrix = fitted(whole, (width, height), fit).then(&Matrix::translate(x, y));
        let placed = transformed(whole, matrix);
        let frame = Rect { llx: x, lly: y, urx: x + width, ury: y + height };
        canvas.save();
        let is_larger = placed.width() > frame.width() + 1e-6 || placed.height() > frame.height() + 1e-6;
        if is_larger && self.is_cut(node, style)? {
            canvas.clip_rectangle(frame);
        }
        self.set_state(canvas, [opacity; 2])?;
        // Pictures have their top at 1.
        if canvas.transform(Matrix { a: size.0, b: 0.0, c: 0.0, d: -size.1, e: 0.0, f: size.1 }.then(&matrix)) {
            let name = canvas.resources.add(ResourceKind::XObject, id);
            canvas.content.draw_xobject(&name);
            let matrix = canvas.matrix();
            if let (Some(raster), Some(grid)) = (&mut canvas.raster, &grid) {
                raster.draw_picture(grid, &matrix);
            }
        }
        canvas.restore();
        Ok(())
    }

    /// Adds the picture of an element to the document, and returns it with
    /// its size. Filters also need its pixels, in `grid`.
    fn read_image(&mut self, href: &str, is_group: bool, grid: Option<&mut Option<Grid>>) -> Result<(ObjectId, View)> {
        let Some(data) = data_url(href) else {
            return Err(unsupported("pictures in other files; only those within the image are drawn"));
        };
        let data = data.ok_or_else(|| err("the data of a picture is damaged"))?;
        let is_svg = data.starts_with(&[0x1F, 0x8B])
            || std::str::from_utf8(&data)
                .is_ok_and(|text| text.trim_start_matches('\u{FEFF}').trim_start().starts_with('<'));
        if is_svg {
            if self.nested >= MAX_IMAGES {
                return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: too many images in each other"));
            }
            if grid.is_some() {
                return Err(unsupported("filters of SVG images within an image"));
            }
            let mut inner = SvgImage::parse(&data)?;
            inner.fonts.clone_from(&self.image.fonts);
            inner.default_font = self.image.default_font;
            return Ok((inner.write(self.doc, self.nested + 1, is_group)?, inner.pixels()));
        }
        let image = ImageSource::from_bytes(&data)?;
        if let Some(grid) = grid {
            *grid = Some(picture(&image)?);
        }
        let size = image.size();
        Ok((self.doc.add_image(&image)?, (f64::from(size.0), f64::from(size.1))))
    }

    /// Draws the markers of a path (SVG 1.1, 11.6).
    fn draw_markers(&mut self, steps: &[Step], style: &Rc<Style>, view: View, canvas: &mut Canvas) -> Result<()> {
        if !style.visible {
            return Ok(());
        }
        let corners = corners_of(steps);
        let last = corners.len().saturating_sub(1);
        let width = style.stroke_width.resolve(style.font_size, diagonal(view));
        for (i, (place, angle)) in corners.iter().enumerate() {
            // A path of one point has both.
            for (at, wanted) in [(0, i == 0), (1, i > 0 && i < last), (2, i == last)] {
                if wanted && let Some(id) = &style.markers[at] {
                    let Some(marker) = self.find(id, &["marker"]).filter(|one| !self.used.contains(one)) else {
                        continue;
                    };
                    self.used.push(marker);
                    let result = self.draw_marker(marker, *place, *angle, at == 0, width, canvas);
                    self.used.pop();
                    result?;
                }
            }
        }
        Ok(())
    }

    fn draw_marker(
        &mut self,
        marker: usize,
        (x, y): Point,
        angle: f64,
        is_start: bool,
        line_width: f64,
        canvas: &mut Canvas,
    ) -> Result<()> {
        let style = self.style_of(marker)?;
        let element = &self.tree.nodes[marker];
        let width = self.length(marker, "markerWidth", &style, 0.0)?.unwrap_or(3.0);
        let height = self.length(marker, "markerHeight", &style, 0.0)?.unwrap_or(3.0);
        let Some((matrix, inner)) = self.view(marker, width, height)? else { return Ok(()) };
        let place = |name: &str, whole: f64| -> Result<f64> {
            Ok(match element.attribute(name) {
                Some("left" | "top") | None => 0.0,
                Some("center") => whole / 2.0,
                Some("right" | "bottom") => whole,
                Some(value) => length(value)?.map_or(0.0, |v| v.resolve(style.font_size, whole)),
            })
        };
        let origin = matrix.apply(place("refX", inner.0)?, place("refY", inner.1)?);
        let turn = match element.attribute("orient").map(str::trim) {
            Some("auto") => angle,
            Some("auto-start-reverse") => angle + if is_start { std::f64::consts::PI } else { 0.0 },
            Some(value) => super::values::angle(value).unwrap_or(0.0).to_radians(),
            None => 0.0,
        };
        let scale = if element.attribute("markerUnits") == Some("userSpaceOnUse") { 1.0 } else { line_width };
        let placed = Matrix::translate(-origin.0, -origin.1)
            .then(&Matrix::scale(scale, scale))
            .then(&Matrix::rotate(turn))
            .then(&Matrix::translate(x, y));
        let is_cut = self.is_cut(marker, &style)?;
        self.enter()?;
        canvas.save();
        if canvas.transform(placed) {
            if is_cut {
                canvas.clip_rectangle(Rect::from_size(width, height));
            }
            if canvas.transform(matrix) {
                self.draw_children(marker, &style, inner, canvas)?;
            }
        }
        canvas.restore();
        self.leave();
        Ok(())
    }
}

/// What makes an element a group.
#[derive(Debug)]
struct Group {
    opacity: f64,
    /// The property `filter`.
    filter: Option<String>,
    mask: Option<Rc<str>>,
    blend: Option<BlendMode>,
    /// The property `isolation`.
    is_alone: bool,
    is_isolated: bool,
}

impl Default for Group {
    fn default() -> Self {
        Self { opacity: 1.0, filter: None, mask: None, blend: None, is_alone: false, is_isolated: true }
    }
}

impl Group {
    fn needs_form(&self) -> bool {
        self.filter.is_some() || self.mask.is_some() || self.blend.is_some() || self.is_alone
    }
}

/// The path with short lines for subpaths that are only points, if it has
/// such. Their ends are visible; programs disagree about points of PDF, and
/// squares have no direction there (8.5.3.2). The lines are longer than what
/// rounding to so many more decimals removes.
fn with_points(steps: &[Step], style: &Style, more_decimals: usize) -> Option<Vec<Step>> {
    let length = match style.stroke_width.unit {
        _ if style.cap == LineCap::Butt => return None,
        super::values::Unit::Px(factor) => style.stroke_width.value * factor * 0.001,
        _ => style.font_size * 0.0001,
    };
    let is_point = |part: &[Step]| {
        let Some(Step::Move(start)) = part.first() else { return false };
        part.len() > 1
            && part[1..].iter().all(|step| match step {
                Step::Move(p) | Step::Line(p) => p == start,
                Step::Curve(a, b, c) | Step::Arc(a, b, c) => [a, b, c].iter().all(|p| *p == start),
                Step::Close => true,
            })
    };
    let (mut out, mut changed, mut rest) = (Vec::new(), false, steps);
    while let Some(&first) = rest.first() {
        let next = rest.iter().skip(1).position(|step| matches!(step, Step::Move(_))).map_or(rest.len(), |at| at + 1);
        let (part, after) = rest.split_at(next);
        rest = after;
        if is_point(part)
            && let Step::Move((x, y)) = first
        {
            out.extend([first, Step::Line((x + length.max(10f64.powi(-5 - more_decimals as i32)), y))]);
            changed = true;
        } else {
            out.extend_from_slice(part);
        }
    }
    changed.then_some(out)
}

/// The subpaths that have an area, if there are others.
fn with_area(steps: &[Step]) -> Option<Vec<Step>> {
    let mut out: Vec<Step> = Vec::new();
    let mut rest = steps;
    while !rest.is_empty() {
        let next = rest.iter().skip(1).position(|step| matches!(step, Step::Move(_))).map_or(rest.len(), |at| at + 1);
        let (part, after) = rest.split_at(next);
        rest = after;
        let mut points = part.iter().flat_map(|step| match *step {
            Step::Move(p) | Step::Line(p) => vec![p],
            Step::Curve(a, b, c) | Step::Arc(a, b, c) => vec![a, b, c],
            Step::Close => Vec::new(),
        });
        let Some(first) = points.next() else { continue };
        let mut direction = None;
        let is_area = points.any(|p| {
            let (x, y) = (p.0 - first.0, p.1 - first.1);
            match direction {
                None if x == 0.0 && y == 0.0 => false,
                None => {
                    direction = Some((x, y));
                    false
                }
                Some((dx, dy)) => {
                    let cross: f64 = x * dy - y * dx;
                    cross.abs() > 1e-9 * f64::hypot(x, y) * f64::hypot(dx, dy)
                }
            }
        });
        if is_area {
            out.extend_from_slice(part);
        }
    }
    (out.len() != steps.len()).then_some(out)
}

/// Percentages of lengths that are neither horizontal nor vertical.
pub(super) fn diagonal((width, height): View) -> f64 {
    ((width * width + height * height) / 2.0).sqrt()
}

pub(super) fn wider(area: Rect, by: f64) -> Rect {
    Rect { llx: area.llx - by, lly: area.lly - by, urx: area.urx + by, ury: area.ury + by }
}

/// From the square of size 1 to a rectangle.
pub(super) fn unit_matrix(area: Rect) -> Matrix {
    Matrix { a: area.width(), b: 0.0, c: 0.0, d: area.height(), e: area.llx, f: area.lly }
}

pub(super) fn view_box(value: &str) -> Option<Rect> {
    let [x, y, width, height] = numbers(value)?.try_into().ok()?;
    Some(Rect { llx: x, lly: y, urx: x + width, ury: y + height })
}

/// Puts an area into a size as `preserveAspectRatio` says.
pub(super) fn fitted(area: Rect, (width, height): View, value: &str) -> Matrix {
    let (x, y) = (width / area.width(), height / area.height());
    let mut words = value.split_whitespace().filter(|word| *word != "defer");
    let align = words.next().unwrap_or("xMidYMid");
    if align == "none" {
        return Matrix::translate(-area.llx, -area.lly).then(&Matrix::scale(x, y));
    }
    let scale = if words.next() == Some("slice") { x.max(y) } else { x.min(y) };
    let part = |low: &str, high: &str| {
        if align.contains(low) {
            0.0
        } else if align.contains(high) {
            1.0
        } else {
            0.5
        }
    };
    let rest = (width - area.width() * scale, height - area.height() * scale);
    Matrix::translate(-area.llx, -area.lly)
        .then(&Matrix::scale(scale, scale))
        .then(&Matrix::translate(rest.0 * part("xMin", "xMax"), rest.1 * part("YMin", "YMax")))
}

/// The data in a URL; `None` if it refers to a file.
#[allow(clippy::option_option)]
fn data_url(url: &str) -> Option<Option<Vec<u8>>> {
    let rest = url.get(..5).filter(|start| start.eq_ignore_ascii_case("data:")).and_then(|_| url.get(5..))?;
    let Some((kind, data)) = rest.split_once(',') else { return Some(None) };
    let mut bytes = Vec::with_capacity(data.len());
    let raw = data.as_bytes();
    let mut at = 0;
    while let Some(&byte) = raw.get(at) {
        let code = (byte == b'%')
            .then(|| data.get(at + 1..at + 3).and_then(|digits| u8::from_str_radix(digits, 16).ok()))
            .flatten();
        bytes.push(code.unwrap_or(byte));
        at += if code.is_some() { 3 } else { 1 };
    }
    if kind.trim_end().to_ascii_lowercase().ends_with(";base64") {
        return Some(std::str::from_utf8(&bytes).ok().and_then(crate::xfdf_object::from_base64));
    }
    Some(Some(bytes))
}

/// The corners of a path with the direction for their markers in radians.
fn corners_of(steps: &[Step]) -> Vec<(Point, f64)> {
    /// A corner with the directions of the lines before and after it.
    type Corner = (Point, Option<Point>, Option<Point>);
    let unit = |from: Point, to: Point| {
        let (x, y) = (to.0 - from.0, to.1 - from.1);
        let length = x.hypot(y);
        (length > 0.0).then(|| (x / length, y / length))
    };
    let mut corners: Vec<Corner> = Vec::new();
    let mut start = 0;
    let mut at = (0.0, 0.0);
    let mut is_closed = false;
    for step in steps {
        let was_closed = std::mem::replace(&mut is_closed, matches!(step, Step::Close));
        match *step {
            // The path goes on where it was closed, which is a corner already.
            Step::Move(p) if was_closed && p == at => start = corners.len().saturating_sub(1),
            Step::Move(p) => {
                start = corners.len();
                corners.push((p, None, None));
                at = p;
            }
            Step::Line(p) => {
                let direction = unit(at, p);
                if let Some(last) = corners.last_mut() {
                    last.2 = last.2.or(direction);
                }
                corners.push((p, direction.or(corners.last().and_then(|last| last.1)), None));
                at = p;
            }
            Step::Curve(a, b, end) | Step::Arc(a, b, end) => {
                let first = unit(at, a).or_else(|| unit(at, b)).or_else(|| unit(at, end));
                let last = unit(b, end).or_else(|| unit(a, end)).or_else(|| unit(at, end));
                if let Some(corner) = corners.last_mut() {
                    corner.2 = corner.2.or(first);
                }
                // The parts of an arc have no corners between them: the next
                // one replaces this.
                if let Step::Curve(..) = step {
                    corners.push((end, last, None));
                }
                at = end;
            }
            Step::Close => {
                let Some(&(p, _, out)) = corners.get(start) else { continue };
                let direction = unit(at, p);
                let before = corners.last().and_then(|last| last.1);
                if let Some(last) = corners.last_mut() {
                    last.2 = last.2.or(direction).or(out);
                }
                let into = direction.or(before);
                if let Some(first) = corners.get_mut(start) {
                    first.1 = into;
                }
                corners.push((p, into, out));
                at = p;
            }
        }
    }
    let angle = |(_, before, after): &Corner| match (before, after) {
        (Some(a), Some(b)) => {
            let (x, y) = (a.0 + b.0, a.1 + b.1);
            if x.hypot(y) < 1e-9 { a.1.atan2(a.0) + std::f64::consts::FRAC_PI_2 } else { y.atan2(x) }
        }
        (Some(a), None) | (None, Some(a)) => a.1.atan2(a.0),
        (None, None) => 0.0,
    };
    corners.iter().map(|corner| (corner.0, angle(corner))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_of_views() {
        let area = Rect::new(10.0, 10.0, 30.0, 20.0);
        let of = |value: &str| {
            let placed = transformed(area, fitted(area, (100.0, 100.0), value));
            [placed.llx, placed.lly, placed.urx, placed.ury]
        };
        assert_eq!(of(""), [0.0, 25.0, 100.0, 75.0]);
        assert_eq!(of("xMinYMax"), [0.0, 50.0, 100.0, 100.0]);
        assert_eq!(of("xMaxYMid slice"), [-100.0, 0.0, 100.0, 100.0]);
        assert_eq!(of("none"), [0.0, 0.0, 100.0, 100.0]);
        assert!(view_box("0 0 10").is_none());
    }

    #[test]
    fn urls_with_data() {
        assert_eq!(data_url("data:text/plain;base64,QUJD"), Some(Some(b"ABC".to_vec())));
        assert_eq!(data_url("data:text/plain;base64,QUJ%44"), Some(Some(b"ABC".to_vec())));
        assert_eq!(data_url("data:,A%42%zz"), Some(Some(b"AB%zz".to_vec())));
        assert_eq!(data_url("data:;base64,?"), Some(None));
        assert_eq!(data_url("a.png"), None);
    }

    #[test]
    fn corners_for_markers() {
        let of = |data: &str| {
            let corners = corners_of(&path(data));
            corners.iter().map(|(p, angle)| (*p, angle.to_degrees().round())).collect::<Vec<_>>()
        };
        assert_eq!(of("M0 0H10V10"), [((0.0, 0.0), 0.0), ((10.0, 0.0), 45.0), ((10.0, 10.0), 90.0)]);
        let closed = of("M0 0H10V10H0Z");
        assert_eq!((closed.len(), closed[0].1, closed[4]), (5, -45.0, ((0.0, 0.0), -45.0)));
        // What follows a closed part begins at its last corner.
        assert_eq!(of("M0 0H10V10zH-5").len(), 5);
        assert_eq!(of("M0 0H10V10zM1 1H-5").len(), 6);
        // The parts of an arc have no corners.
        assert_eq!(of("M0 0A5 5 0 0 1 10 0").len(), 2);
    }
}
