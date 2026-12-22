//! Text of SVG images: which characters, their places (SVG 1.1, 10), and the
//! glyphs of fonts.

use super::canvas::intersection;
use super::draw::{Painter, Thing, View, wider};
use super::style::{Anchor, Paint, Style};
use super::tree::Node;
use super::values::{Length, Point, Step, Track, length, lengths, numbers, opacity, rectangle, split_list};
use super::{SvgImage, err, unsupported};
use crate::builder::DocumentBuilder;
use crate::color::ColorSpace;
use crate::color_glyph::{Area, transformed};
use crate::geometry::{Matrix, Rect};
use crate::svg::canvas::Canvas;
use crate::text::{FontId, ShapedText};
use std::ops::Range;
use std::rc::Rc;
use telchar_fonts::bidi::{self, Directions};
use telchar_fonts::{Need, Shaping, is_combining_mark, is_invisible};
use telchar_syntax::Result;

/// Joins letters (ZERO WIDTH JOINER).
const JOINER: char = '\u{200D}';

#[derive(Debug, Clone, Copy, PartialEq)]
enum Rule {
    Under,
    Over,
    Through,
}

/// What characters of one element have in common.
#[derive(Debug, Clone)]
struct Span {
    style: Rc<Style>,
    /// How far the text is moved down.
    shift: f64,
    /// The element `textPath`.
    path: Option<usize>,
    /// The property `opacity` of all elements within `text`.
    opacity: f64,
}

#[derive(Debug, Clone)]
struct Character {
    c: char,
    span: usize,
    font: FontId,
    x: Option<f64>,
    y: Option<f64>,
    dx: Option<f64>,
    dy: Option<f64>,
    turn: Option<f64>,
}

impl Character {
    /// Whether it belongs to the character before.
    fn is_attached(&self) -> bool {
        is_combining_mark(self.c) || is_invisible(self.c)
    }
}

/// Glyphs with one place.
#[derive(Debug, Clone)]
pub(super) struct Piece {
    pub(super) style: Rc<Style>,
    pub(super) font: FontId,
    pub(super) text: ShapedText,
    /// From the beginning of the baseline, with y up, to user space.
    pub(super) matrix: Matrix,
    width: f64,
    /// The space after it, under which lines go on.
    space: f64,
    /// Above and below the baseline.
    height: [f64; 2],
    rules: Vec<(Rule, Rc<Style>)>,
    opacity: f64,
}

impl Piece {
    fn area(&self) -> Rect {
        transformed(Rect::new(0.0, self.height[1], self.width, self.height[0]), self.matrix)
    }
}

/// All text of an element.
pub(super) struct Layout {
    pub(super) pieces: Vec<Piece>,
    /// From the first to the last place, with `dx`.
    length: f64,
}

impl Layout {
    pub(super) fn area(&self) -> Area {
        self.pieces.iter().fold(Area::Nothing, |area, piece| area.and(Area::Rect(piece.area())))
    }
}

/// Collects the characters of an element.
struct Collector {
    characters: Vec<Character>,
    spans: Vec<Span>,
    /// Whether the next space is left out.
    after_space: bool,
}

/// The lines at the text of an element.
fn rules_of(style: &Style) -> Result<Vec<(Rule, Rc<Style>)>> {
    let mut out = Vec::new();
    for (value, style) in style.decorations.iter() {
        for word in value.split_whitespace() {
            let rule = match word {
                "underline" => Rule::Under,
                "overline" => Rule::Over,
                "line-through" => Rule::Through,
                "none" | "solid" | "inherit" => continue,
                _ => return Err(unsupported(&format!("the value {value} of text-decoration"))),
            };
            out.push((rule, style.clone()));
        }
    }
    Ok(out)
}

fn style_opacity(style: &Style, node: &Node) -> Result<Option<f64>> {
    Ok(style.property(node, "opacity")?.as_deref().and_then(opacity))
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{C}')
}

impl SvgImage {
    /// The fonts for a style, the best one first.
    fn fonts(&self, style: &Style) -> Vec<FontId> {
        let mut out = Vec::new();
        for family in style.families.iter() {
            let distance = |font: &&super::SvgFont| {
                (font.italic != style.italic, (i32::from(font.weight) - i32::from(style.weight)).abs())
            };
            let same = self.fonts.iter().filter(|font| font.family.eq_ignore_ascii_case(family));
            out.extend(same.min_by_key(distance).map(|font| font.id));
        }
        out.extend(self.default_font);
        out
    }

    fn font_for(&self, doc: &DocumentBuilder, style: &Style, c: char) -> Result<FontId> {
        let fonts = self.fonts(style);
        let Some(first) = fonts.first() else {
            let families = style.families.join(", ");
            let families = if families.is_empty() { "no certain font".to_owned() } else { families };
            return Err(err(format!(
                "there is no font for text that wants {families}; give one with SvgImage::font or SvgImage::default_font"
            )));
        };
        let has = |font: &&FontId| doc.font(**font).map_or(true, |font| font.text_glyph(c).is_some());
        Ok(*fonts.iter().find(has).unwrap_or(first))
    }
}

impl Painter<'_> {
    /// Where the glyphs of the element `text` are.
    pub(super) fn layout(&mut self, node: usize, style: &Rc<Style>, view: View) -> Result<Layout> {
        let mut all = Collector { characters: Vec::new(), spans: Vec::new(), after_space: true };
        let span = Span { style: style.clone(), shift: 0.0, path: None, opacity: 1.0 };
        self.collect(node, span, view, &mut all, 0)?;
        if let Some(last) = all.characters.last()
            && last.c == ' '
            && !all.spans[last.span].style.keeps_spaces
        {
            all.characters.pop();
        }
        let attributes = &self.tree.nodes[node];
        let wanted = match attributes.attribute("textLength") {
            Some(value) => length(value)?.map(|length| length.resolve(style.font_size, view.0)),
            None => None,
        };
        let stretches = attributes.attribute("lengthAdjust") == Some("spacingAndGlyphs");
        let mut layout = self.place(&all, 0.0, 1.0)?;
        if let Some(wanted) = wanted {
            let starts = all.characters.iter().skip(1).filter(|c| c.x.is_some() || c.y.is_some()).count();
            if starts > 0 || all.spans.iter().any(|span| span.path.is_some()) {
                return Err(unsupported("textLength for a text of several parts"));
            }
            let width = layout.length;
            let count = all.characters.iter().filter(|c| !c.is_attached()).count();
            if stretches && width > 0.0 {
                layout = self.place(&all, 0.0, wanted / width)?;
            } else if count > 1 {
                layout = self.place(&all, (wanted - width) / (count - 1) as f64, 1.0)?;
            }
        }
        Ok(layout)
    }

    fn collect(&mut self, node: usize, mut span: Span, view: View, all: &mut Collector, depth: usize) -> Result<()> {
        self.count()?;
        let tree = self.tree;
        let attributes = &tree.nodes[node];
        let style = span.style.clone();
        let size = style.font_size;
        // The element `text` itself has none of these.
        if depth > 0
            && let Some(value) = style.property(attributes, "baseline-shift")?
        {
            span.shift += match value.as_str() {
                "baseline" | "inherit" => 0.0,
                "sub" => size * 0.2,
                "super" => -size * 0.4,
                _ => length(&value)?.map_or(0.0, |shift| -shift.resolve(size, size)),
            };
        }
        if depth > 0 && attributes.attribute("textLength").is_some() {
            return Err(unsupported("textLength for a part of a text"));
        }
        let start = all.characters.len();
        all.spans.push(span.clone());
        let number = all.spans.len() - 1;
        for &child in &attributes.children {
            let inner = &tree.nodes[child];
            match inner.tag.as_str() {
                "" => self.characters(&inner.text, &style, number, all)?,
                "tspan" | "a" | "textPath" => {
                    if style.property(inner, "display")?.as_deref() == Some("none") {
                        continue;
                    }
                    let mut next = Span { style: Rc::new(style.of(inner)?), ..span.clone() };
                    if let Some(value) = style_opacity(&next.style, inner)? {
                        next.opacity *= value;
                    }
                    if inner.tag == "textPath" {
                        // It cannot be in a part of a text (SVG 2, 11.8.1).
                        if !matches!(attributes.tag.as_str(), "text" | "a") {
                            continue;
                        }
                        if inner.attribute("side") == Some("right") {
                            return Err(unsupported("text on the other side of a path"));
                        }
                        next.path = Some(child);
                    }
                    self.collect(child, next, view, all, depth + 1)?;
                }
                "tref" => return Err(unsupported("the element tref")),
                _ => {}
            }
        }
        // The places in this element, for characters without one further inside.
        let list = |name: &str, whole: f64| -> Result<Vec<f64>> {
            let Some(value) = attributes.attribute(name) else { return Ok(Vec::new()) };
            let all = lengths(value)?.unwrap_or_default();
            Ok(all.into_iter().map(|one: Length| one.resolve(size, whole)).collect())
        };
        let (x, y) = (list("x", view.0)?, list("y", view.1)?);
        let (dx, dy) = (list("dx", view.0)?, list("dy", view.1)?);
        let turns = attributes.attribute("rotate").and_then(numbers).unwrap_or_default();
        let mut at = 0;
        for one in &mut all.characters[start..] {
            one.x = one.x.or(x.get(at).copied());
            one.y = one.y.or(y.get(at).copied());
            one.dx = one.dx.or(dx.get(at).copied());
            one.dy = one.dy.or(dy.get(at).copied());
            one.turn = one.turn.or(turns.get(at).or(turns.last()).copied());
            // Places are counted as in UTF-16.
            at += one.c.len_utf16();
        }
        Ok(())
    }

    fn characters(&mut self, text: &str, style: &Style, span: usize, all: &mut Collector) -> Result<()> {
        self.count_steps(text.len())?;
        for c in text.chars() {
            let c = if is_space(c) { ' ' } else { c };
            if c == ' ' && !style.keeps_spaces && all.after_space {
                continue;
            }
            // After one that is kept, others are kept as well (CSS Text 3, 4.1.1).
            all.after_space = c == ' ' && !style.keeps_spaces;
            let before = all.characters.last().filter(|before| before.span == span).map(|before| before.font);
            let font = match before {
                // Marks have the font of their letter.
                Some(font) if is_combining_mark(c) || is_invisible(c) => font,
                _ => self.image.font_for(self.doc, style, c)?,
            };
            all.characters.push(Character { c, span, font, x: None, y: None, dx: None, dy: None, turn: None });
        }
        Ok(())
    }

    /// Places all characters. `extra` is added to the space between them, and
    /// they are `stretch` times as wide.
    fn place(&mut self, all: &Collector, extra: f64, stretch: f64) -> Result<Layout> {
        let mut out = Layout { pieces: Vec::new(), length: 0.0 };
        let characters = &all.characters;
        let path_of = |i: usize| characters.get(i).and_then(|c| all.spans[c.span].path);
        // Where text would go on if there were no paths, and where it goes on
        // after one, until there is a new place (SVG 2, 11.5).
        let mut pen = (0.0, 0.0);
        let mut after = None;
        let mut start = 0;
        while start < characters.len() {
            let begins = |i: usize| {
                let one = &characters[i];
                // On a path, only `x` is a place.
                (one.x.is_some() || one.y.is_some() && path_of(i).is_none()) && !one.is_attached()
                    || path_of(i) != path_of(i - 1)
            };
            let end = (start + 1..characters.len()).find(|i| begins(*i)).unwrap_or(characters.len());
            (pen, after) = self.chunk(all, start..end, (pen, after), [extra, stretch], &mut out)?;
            start = end;
        }
        Ok(out)
    }

    /// Places characters that are one after the other, and returns where they
    /// end, and where the path ends that they are on.
    fn chunk(
        &mut self,
        all: &Collector,
        range: Range<usize>,
        (pen, after): (Point, Option<Point>),
        [extra, stretch]: [f64; 2],
        out: &mut Layout,
    ) -> Result<(Point, Option<Point>)> {
        let is_new = all.characters.get(range.start.wrapping_sub(1)).is_none_or(|before| {
            all.characters.get(range.start).is_some_and(|c| all.spans[c.span].path != all.spans[before.span].path)
        });
        let characters = &all.characters[range];
        let Some(first) = characters.first() else { return Ok((pen, after)) };
        let style = &all.spans[first.span].style;
        let track = all.spans[first.span].path.map(|node| self.track(node)).transpose()?;
        let (track, offset) = match track {
            Some(Some((track, offset))) => (Some(track), offset),
            // A path that does not exist shows nothing.
            Some(None) => return Ok((pen, after)),
            None => (None, 0.0),
        };
        let text: String = characters.iter().map(|one| one.c).collect();
        // The element `text` is the paragraph.
        let is_reversed = all.spans.first().is_some_and(|span| span.style.right_to_left);
        let levels = Directions::with_direction(&text, is_reversed).levels();
        // How far `dx` and `dy` move each character, and all after it.
        let mut moved = (0.0, 0.0);
        let mut moves = Vec::with_capacity(characters.len());
        for one in characters {
            // What is before the first one does not become wider.
            let factor = if moves.is_empty() { 1.0 } else { stretch };
            moved = (moved.0 + one.dx.unwrap_or(0.0) * factor, moved.1 + one.dy.unwrap_or(0.0));
            moves.push(moved);
        }
        // Where each character begins in the text.
        let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
        // Glyphs with the place of their beginning, until the width is known.
        let mut placed: Vec<(f64, f64, f64, Piece)> = Vec::new();
        let mut x = 0.0;
        // The place that counts as the one of the first character, without
        // `dx`, and the first and the last place of all.
        let mut begin = 0.0;
        let (mut left, mut right) = (f64::MAX, f64::MIN);
        for run in bidi::runs(&text, &levels) {
            let from = starts.partition_point(|at| *at < run.text.start);
            let to = starts.partition_point(|at| *at < run.text.end);
            let needs = Need::of(&text[run.text.clone()]);
            let spacing = |i: usize| {
                let style = &all.spans[characters[i].span].style;
                style.letter_spacing.resolve(style.font_size, style.font_size) * stretch + extra
            };
            let turn = |i: usize| characters[i].turn.unwrap_or(0.0);
            // Space between letters that have one glyph each is kerning.
            let is_simple = needs == Need::Nothing;
            let is_single = |i: usize| (spacing(i) != 0.0 && !is_simple) || turn(i) != 0.0 || track.is_some();
            let mut parts = Vec::new();
            let mut start = from;
            for i in from + 1..=to {
                let is_end = i == to || {
                    let (one, before) = (&characters[i], &characters[i - 1]);
                    !one.is_attached()
                        && before.c != JOINER
                        && (one.span != before.span
                            || one.font != before.font
                            || one.dx.is_some_and(|dx| dx != 0.0)
                            || one.dy.is_some_and(|dy| dy != 0.0)
                            || is_single(i)
                            || is_single(i - 1))
                };
                if is_end {
                    if needs == Need::Rules && is_single(start) {
                        return Err(unsupported("spaces within words of scripts whose letters join"));
                    }
                    parts.push(start..i);
                    start = i;
                }
            }
            if run.is_right_to_left() {
                parts.reverse();
            }
            for (number, part) in parts.iter().enumerate() {
                let one = &characters[part.start];
                let span = &all.spans[one.span];
                let size = span.style.font_size;
                let rules = rules_of(&span.style)?;
                let (dx, dy) = moves.get(part.start).copied().unwrap_or_default();
                if size <= 0.0 {
                    continue;
                }
                let content = text.get(starts[part.start]..starts.get(part.end).copied().unwrap_or(text.len()));
                let inner = if is_simple { spacing(part.start) } else { 0.0 };
                let content = content.unwrap_or_default();
                // Letters with places of their own are kerned as well.
                let next = parts.get(number + 1).map(|next| &characters[next.start]);
                let kerning = match (next, content.chars().last()) {
                    (Some(next), Some(last)) if is_simple && next.span == one.span && next.font == one.font => {
                        let pair =
                            self.glyphs(one.font, &String::from_iter([last, next.c]), false, &span.style, 0.0)?;
                        let alone = self.glyphs(one.font, &String::from(last), false, &span.style, 0.0)?;
                        let of = |text: &ShapedText| text.kerning.first().copied().unwrap_or(0.0);
                        if pair.glyphs.len() == 2 { (of(&pair) - of(&alone)) * size / 1000.0 * stretch } else { 0.0 }
                    }
                    _ => 0.0,
                };
                let mut content = content.to_owned();
                if needs == Need::Rules && run.is_right_to_left() {
                    // Letters stay joined to those that `dx` and `dy` move away.
                    if part.start > from && self.are_joined(characters, part.start)? {
                        content.insert(0, JOINER);
                    }
                    if part.end < to && self.are_joined(characters, part.end)? {
                        content.push(JOINER);
                    }
                }
                let text = self.glyphs(one.font, &content, run.is_right_to_left(), &span.style, inner / stretch)?;
                let (height, baseline) = match self.doc.font(one.font) {
                    Ok(font) => {
                        let metrics = font.metrics();
                        let scale = size / f64::from(metrics.units_per_em);
                        let [ascent, descent] = [metrics.ascent, metrics.descent].map(|v| f64::from(v) * scale);
                        let baseline = match &*span.style.baseline {
                            "middle" => f64::from(metrics.x_height) * scale / 2.0,
                            "central" => (ascent + descent) / 2.0,
                            "hanging" => ascent * 0.8,
                            "mathematical" => ascent * 0.5,
                            "text-before-edge" | "before-edge" | "text-top" => ascent,
                            "text-after-edge" | "after-edge" | "ideographic" | "text-bottom" => descent,
                            _ => 0.0,
                        };
                        ([ascent, descent], baseline)
                    }
                    // A Type 3 font.
                    Err(_) => ([size * 0.8, -size * 0.2], 0.0),
                };
                let width = text.width(size) * stretch;
                // If all goes to the right, all begins at the left end.
                if part.start == 0 && is_reversed {
                    // From right to left, its glyph is the last one.
                    let last = text.advances.iter().zip(&text.kerning).rfind(|glyph| *glyph.0 != 0.0);
                    let own = last.map_or(0.0, |(advance, kerning)| (advance + kerning) * size / 1000.0 * stretch);
                    begin = if run.is_right_to_left() { x + width - own } else { x };
                }
                let piece = Piece {
                    style: span.style.clone(),
                    font: one.font,
                    matrix: Matrix::IDENTITY,
                    width,
                    space: spacing(part.start) - inner,
                    height,
                    rules,
                    opacity: span.opacity,
                    text,
                };
                placed.push((x + dx, dy + span.shift + baseline, turn(part.start), piece));
                // Characters of several codes have the space after them once.
                left = left.min(x + dx);
                x += width + kerning + spacing(part.start) - inner;
                right = right.max(x + dx);
            }
        }
        if placed.is_empty() {
            (left, right) = (0.0, 0.0);
        }
        out.length += right - left;
        // The place of the first character is known, or it is after the text
        // before, which is at its right if the text goes to the left.
        let given = first.x.or((track.is_some() && is_new).then_some(0.0));
        let start = given.map_or(if is_reversed { pen.0 - x } else { pen.0 }, |given| given - begin);
        let anchor = start + begin + moves.first().map_or(0.0, |first| first.0);
        // The space after the last one does not count for its place.
        right -= extra;
        let before = match (style.anchor, style.right_to_left) {
            (Anchor::Start, false) | (Anchor::End, true) => left,
            (Anchor::Middle, _) => (left + right) / 2.0,
            (Anchor::End, false) | (Anchor::Start, true) => right,
        };
        let height = match first.y {
            Some(y) if track.is_none() => y,
            _ if track.is_some() && is_new => 0.0,
            _ => pen.1,
        };
        let is_moved = first.x.is_some() || first.y.is_some();
        let after = after.filter(|_| track.is_none() && !is_moved);
        let shift = match after {
            // The first one is where the path ends, whatever moves it.
            Some(end) => {
                let (dx, dy) = moves.first().copied().unwrap_or_default();
                (end.0 - begin - dx, end.1 - dy)
            }
            None => (anchor - before, height),
        };
        for (x, y, turn, mut piece) in placed {
            let place = match &track {
                None => Matrix::rotate(turn.to_radians()).then(&Matrix::translate(shift.0 + x, shift.1 + y)),
                Some(track) => {
                    // The middle of a glyph is on the path.
                    let middle = piece.width / 2.0;
                    let Some((point, angle)) = track.place(offset + shift.0 + x + middle) else { continue };
                    Matrix::rotate(turn.to_radians())
                        .then(&Matrix::translate(-middle, shift.1 + y))
                        .then(&Matrix::rotate(angle))
                        .then(&Matrix::translate(point.0, point.1))
                }
            };
            piece.matrix = Matrix::scale(stretch, -1.0).then(&place);
            // The width is now along the stretched baseline.
            piece.width /= stretch;
            piece.space /= stretch;
            out.pieces.push(piece);
        }
        let end = match &track {
            Some(track) => track.place(track.length()).map(|(end, _)| end),
            None => after,
        };
        // The anchor moves only this chunk.
        let next = start + if is_reversed { 0.0 } else { x };
        Ok(((next + moved.0, height + moved.1), end))
    }

    /// Whether a letter is joined to the one before it, so that both have other
    /// glyphs than alone.
    fn are_joined(&mut self, characters: &[Character], at: usize) -> Result<bool> {
        let before = characters[..at].iter().rfind(|one| !one.is_attached());
        let (Some(before), Some(after)) = (before, characters.get(at)) else { return Ok(false) };
        if before.font != after.font {
            return Ok(false);
        }
        let mut changes = |alone: char, joined: [char; 2]| -> Result<bool> {
            let shaping = Shaping { right_to_left: Some(true), ..Shaping::default() };
            let alone = self.doc.shape_with(after.font, &String::from(alone), &shaping)?;
            let joined = self.doc.shape_with(after.font, &String::from_iter(joined), &shaping)?;
            Ok(!alone.glyphs.iter().all(|glyph| joined.glyphs.contains(glyph)))
        };
        Ok(changes(before.c, [before.c, JOINER])? && changes(after.c, [JOINER, after.c])?)
    }

    fn glyphs(
        &mut self,
        font: FontId,
        text: &str,
        right_to_left: bool,
        style: &Style,
        between: f64,
    ) -> Result<ShapedText> {
        let mut shaping = Shaping { right_to_left: Some(right_to_left), ..Shaping::default() };
        if between != 0.0 {
            shaping = shaping.with_feature(b"liga", 0).with_feature(b"clig", 0).with_feature(b"calt", 0);
        }
        let is_type3 = self.doc.font(font).is_err();
        let mut shaped =
            if is_type3 { self.doc.shape(font, text)? } else { self.doc.shape_with(font, text, &shaping)? };
        let spacing = style.word_spacing.resolve(style.font_size, style.font_size) * 1000.0 / style.font_size;
        if spacing != 0.0 {
            for &space in &shaped.spaces {
                if let Some(kerning) = shaped.kerning.get_mut(space) {
                    *kerning += spacing;
                }
            }
        }
        if between != 0.0 {
            shaped.kerning.iter_mut().for_each(|kerning| *kerning += between * 1000.0 / style.font_size);
        }
        Ok(shaped)
    }

    /// The path of an element `textPath`, and where its text begins.
    fn track(&mut self, node: usize) -> Result<Option<(Track, f64)>> {
        let tree = self.tree;
        let attributes = &tree.nodes[node];
        let target = attributes.href().and_then(|href| href.strip_prefix('#')).and_then(|id| tree.find(id));
        let Some(target) = target else { return Ok(None) };
        let style = self.style_of(target)?;
        let view = self.view_at(target)?;
        let Some(steps) = self.shape(target, &style, view)? else { return Ok(None) };
        let matrix = self.matrix(target, &style, view)?;
        let steps: Vec<Step> = steps.into_iter().map(|step| step.transformed(&matrix)).collect();
        let track = Track::new(&steps);
        let offset = match attributes.attribute("startOffset") {
            Some(value) => {
                let own_size = self.style_of(node)?.font_size;
                let own = tree.nodes[target].attribute("pathLength").and_then(|v| v.trim().parse::<f64>().ok());
                let scale = own.filter(|own| *own > 0.0).map_or(1.0, |own| track.length() / own);
                let is_part = value.trim().ends_with('%');
                let offset = length(value)?.map_or(0.0, |v| v.resolve(own_size, track.length()));
                if is_part { offset } else { offset * scale }
            }
            None => 0.0,
        };
        Ok(Some((track, offset)))
    }

    pub(super) fn draw_text(
        &mut self,
        node: usize,
        style: &Rc<Style>,
        view: View,
        opacity: f64,
        canvas: &mut Canvas,
    ) -> Result<()> {
        let layout = self.layout(node, style, view)?;
        let Area::Rect(area) = layout.area() else { return Ok(()) };
        let mut rest = layout.pieces.as_slice();
        while let Some(first) = rest.first() {
            let same = |piece: &Piece| Rc::ptr_eq(&piece.style, &first.style) && piece.rules.len() == first.rules.len();
            let count = rest.iter().take_while(|piece| same(piece)).count();
            let (pieces, after) = rest.split_at(count);
            rest = after;
            let opacity = if self.clipping { opacity } else { opacity * first.opacity };
            // Also lines at invisible text are invisible.
            if opacity <= 0.0 || !first.style.visible {
                continue;
            }
            if opacity == 1.0 || first.rules.is_empty() && first.style.stroke == Paint::None {
                self.draw_pieces(pieces, area, view, opacity, canvas)?;
                continue;
            }
            // What is above something else does not show it.
            let reach = first.style.font_size + self.line_reach(&first.style, view);
            let part = intersection(canvas.area(), wider(area, reach));
            if part.width() > 0.0 && part.height() > 0.0 {
                let mut inner = canvas.inner(part);
                self.draw_pieces(pieces, area, view, 1.0, &mut inner)?;
                let form = self.finish(inner, part, ColorSpace::DeviceRgb, true)?;
                canvas.save();
                self.set_state(canvas, [opacity; 2])?;
                self.draw_form(canvas, form);
                canvas.restore();
            }
        }
        Ok(())
    }

    /// Draws glyphs of one style with their lines; `area` is that of the
    /// whole text.
    fn draw_pieces(
        &mut self,
        pieces: &[Piece],
        area: Rect,
        view: View,
        opacity: f64,
        canvas: &mut Canvas,
    ) -> Result<()> {
        let Some(first) = pieces.first() else { return Ok(()) };
        for through in [false, true] {
            for (number, (rule, style)) in first.rules.iter().enumerate() {
                if (*rule == Rule::Through) == through {
                    let mut steps = Vec::new();
                    for piece in pieces {
                        let style = piece.rules.get(number).map_or(style, |(_, style)| style);
                        let bar = self.bar(piece, *rule, style.font_size);
                        steps.extend(bar.into_iter().map(|step| step.transformed(&piece.matrix)));
                    }
                    let mut style = (**style).clone();
                    style.visible = true;
                    self.paint(&Thing::Path(&steps, 1.0), &style, Some(area), view, opacity, canvas)?;
                }
            }
            if !through {
                self.paint(&Thing::Text(pieces), &first.style, Some(area), view, opacity, canvas)?;
            }
        }
        Ok(())
    }

    /// A line under, over or through glyphs, with y up.
    fn bar(&self, piece: &Piece, rule: Rule, size: f64) -> Vec<Step> {
        let (mut thickness, mut middle) = (size / 20.0, if rule == Rule::Through { size * 0.3 } else { -size * 0.1 });
        if let Ok(font) = self.doc.font(piece.font) {
            let scale = size / f64::from(font.metrics().units_per_em);
            let value = |table: &[u8; 4], at: usize| {
                let bytes = font.table(table)?.get(at..at + 2)?;
                Some(f64::from(i16::from_be_bytes([bytes[0], bytes[1]])) * scale)
            };
            // `post`: position and thickness; `OS/2`: thickness and position of the strikeout.
            let [at, thick] = if rule == Rule::Through { [28, 26] } else { [8, 10] };
            let table = if rule == Rule::Through { b"OS/2" } else { b"post" };
            if let (Some(at), Some(thick)) = (value(table, at), value(table, thick).filter(|v| *v > 0.0)) {
                thickness = thick;
                middle = if rule == Rule::Through { at } else { at - thick / 2.0 };
            }
        }
        if rule == Rule::Over {
            middle = piece.height[0];
        }
        rectangle(0.0, middle - thickness / 2.0, (piece.width + piece.space).max(0.0), thickness, (0.0, 0.0))
    }
}

/// The families that texts want, in the order of the image.
pub(super) fn families(tree: &super::tree::Tree) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for node in &tree.nodes {
        let value = match (node.property("font-family"), node.property("font")) {
            (Some(value), _) => value,
            (_, Some(font)) => {
                // After the size, which begins with a digit.
                let at = font.split_whitespace().position(|word| word.starts_with(|c: char| c.is_ascii_digit()));
                let Some(at) = at else { continue };
                let words = font.split_whitespace().skip(at + 1);
                let families = words.collect::<Vec<_>>().join(" ");
                out.extend(split_list(&families).iter().map(|name| plain(name)));
                continue;
            }
            _ => continue,
        };
        out.extend(split_list(value).iter().map(|name| plain(name)));
    }
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|name| !name.is_empty() && seen.insert(name.to_lowercase()));
    out
}

fn plain(name: &str) -> String {
    name.trim_matches(['"', '\'']).trim().to_owned()
}
