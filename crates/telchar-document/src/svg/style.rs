//! The properties of elements that their children inherit.

use super::tree::Node;
use super::unsupported;
use super::values::{Length, Scanner, Unit, color, function, length, lengths, opacity, split_list, transform};
use crate::content::{FillRule, LineCap, LineJoin};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use telchar_fonts::color::GlyphColor;
use telchar_syntax::{Error, ErrorKind, Result};

/// The longest value after `var()` was replaced.
const MAX_VALUE: usize = 1 << 20;
/// Bytes in which `var()` is replaced, for a whole image.
const MAX_REPLACED: usize = 1 << 28;

/// What an area or a line is painted with.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Paint {
    None,
    Color(GlyphColor),
    /// The colour of the property `color`.
    Current,
    /// A gradient or a pattern, and what is used if there is none.
    Server(Rc<str>, Option<Box<Paint>>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Anchor {
    Start,
    Middle,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Part {
    Fill,
    Stroke,
    Markers,
}

#[derive(Debug, Clone)]
pub(super) struct Style {
    pub(super) color: GlyphColor,
    pub(super) fill: Paint,
    pub(super) fill_opacity: f64,
    pub(super) fill_rule: FillRule,
    pub(super) stroke: Paint,
    pub(super) stroke_opacity: f64,
    pub(super) stroke_width: Length,
    pub(super) cap: LineCap,
    pub(super) join: LineJoin,
    pub(super) miter_limit: f64,
    pub(super) dashes: Rc<[Length]>,
    pub(super) dash_offset: Length,
    pub(super) clip_rule: FillRule,
    /// `start`, `mid` and `end`.
    pub(super) markers: [Option<Rc<str>>; 3],
    pub(super) order: [Part; 3],
    pub(super) font_size: f64,
    pub(super) families: Rc<[String]>,
    pub(super) weight: u16,
    pub(super) italic: bool,
    pub(super) letter_spacing: Length,
    pub(super) word_spacing: Length,
    pub(super) anchor: Anchor,
    pub(super) baseline: Rc<str>,
    pub(super) right_to_left: bool,
    pub(super) keeps_spaces: bool,
    pub(super) visible: bool,
    /// Values of `text-decoration`, each with the style that its lines have.
    pub(super) decorations: Rc<[(Rc<str>, Rc<Style>)]>,
    custom: Rc<BTreeMap<String, String>>,
    /// See `MAX_REPLACED`; all styles of an image count together.
    replaced: Rc<Cell<usize>>,
}

impl Style {
    /// The initial values. `palette` has properties such as `--color0`.
    pub(super) fn initial(palette: BTreeMap<String, String>, current: GlyphColor) -> Self {
        let black = GlyphColor { rgb: Some([0; 3]), alpha: 1.0 };
        Self {
            color: current,
            // Glyphs of fonts have the colour of the text.
            fill: if current.rgb.is_none() { Paint::Current } else { Paint::Color(black) },
            fill_opacity: 1.0,
            fill_rule: FillRule::NonZero,
            stroke: Paint::None,
            stroke_opacity: 1.0,
            stroke_width: Length::px(1.0),
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 4.0,
            dashes: Rc::new([]),
            dash_offset: Length::px(0.0),
            clip_rule: FillRule::NonZero,
            markers: [None, None, None],
            order: [Part::Fill, Part::Stroke, Part::Markers],
            font_size: 16.0,
            families: Rc::new([]),
            weight: 400,
            italic: false,
            letter_spacing: Length::px(0.0),
            word_spacing: Length::px(0.0),
            anchor: Anchor::Start,
            baseline: Rc::from("auto"),
            right_to_left: false,
            keeps_spaces: false,
            visible: true,
            decorations: Rc::new([]),
            custom: Rc::new(palette),
            replaced: Rc::default(),
        }
    }

    /// The value of a property with its variables replaced. `None` also if a
    /// variable is missing.
    pub(super) fn property(&self, node: &Node, name: &str) -> Result<Option<String>> {
        node.property(name).map_or(Ok(None), |value| self.replaced(value, 0))
    }

    fn replaced(&self, value: &str, depth: usize) -> Result<Option<String>> {
        let Some(at) = value.find("var(") else { return Ok(Some(value.trim().to_owned())) };
        // Variables can multiply each other.
        self.replaced.set(self.replaced.get().saturating_add(value.len()));
        if depth > 30 || value.len() > MAX_VALUE || self.replaced.get() > MAX_REPLACED {
            return Err(Error::new(ErrorKind::LimitExceeded, "SVG image: the variables of a property are too long"));
        }
        let inside = &value[at + 4..];
        let mut open = 1;
        let end = inside.find(|c| {
            open += match c {
                '(' => 1,
                ')' => -1,
                _ => 0,
            };
            open == 0
        });
        let Some(end) = end else { return Ok(None) };
        let (name, other) = match inside[..end].split_once(',') {
            Some((name, other)) => (name, Some(other)),
            None => (&inside[..end], None),
        };
        let found = match self.custom.get(name.trim()) {
            Some(found) => self.replaced(found, depth + 1)?,
            None => None,
        };
        let found = match (found, other) {
            (Some(found), _) => found,
            (None, Some(other)) => match self.replaced(other, depth + 1)? {
                Some(other) => other,
                None => return Ok(None),
            },
            (None, None) => return Ok(None),
        };
        // Many elements can use the same long value.
        self.replaced.set(self.replaced.get().saturating_add(found.len()));
        self.replaced(&format!("{}{found}{}", &value[..at], &inside[end + 1..]), depth + 1)
    }

    /// The style of an element within this one.
    pub(super) fn of(&self, node: &Node) -> Result<Self> {
        let mut out = self.clone();
        if node.custom().next().is_some() {
            let mut custom = (*self.custom).clone();
            custom.extend(node.custom().map(|(name, value)| (name.clone(), value.clone())));
            out.custom = Rc::new(custom);
        }
        let initial = Self::initial(BTreeMap::new(), GlyphColor { rgb: Some([0; 3]), alpha: 1.0 });
        // The colour and the size of the font first: others refer to them.
        if let Some(value) = out.property(node, "color")? {
            match value.as_str() {
                "inherit" | "currentcolor" | "currentColor" => {}
                _ => out.color = color(&value)?.unwrap_or(self.color),
            }
        }
        if let Some(value) = out.property(node, "font")? {
            out.set_font(&value, self)?;
        }
        if let Some(value) = out.property(node, "font-size")? {
            out.font_size = font_size(&value, self.font_size)?.unwrap_or(self.font_size);
        }
        for (name, value) in node.properties() {
            if name.starts_with("--") || matches!(name, "color" | "font" | "font-size") {
                continue;
            }
            let Some(value) = out.replaced(value, 0)? else { continue };
            match value.as_str() {
                "inherit" | "unset" | "revert" => out.copy(name, self),
                "initial" => out.copy(name, &initial),
                _ => out.set(name, &value)?,
            }
        }
        for one in [&mut out.stroke_width, &mut out.dash_offset, &mut out.letter_spacing, &mut out.word_spacing] {
            *one = one.inherited(out.font_size);
        }
        if out.dashes.iter().any(|dash| matches!(dash.unit, Unit::Em(_))) {
            out.dashes = out.dashes.iter().map(|dash| dash.inherited(out.font_size)).collect();
        }
        match node.attribute("xml:space") {
            Some("preserve") => out.keeps_spaces = true,
            Some("default") => out.keeps_spaces = false,
            _ => {}
        }
        // Elements within this one cannot remove its lines.
        if let Some(value) = out.property(node, "text-decoration")? {
            let one = (Rc::from(value), Rc::new(out.clone()));
            out.decorations = self.decorations.iter().cloned().chain([one]).collect();
        }
        Ok(out)
    }

    /// Takes a property from another style; those that are not inherited are
    /// not here.
    fn copy(&mut self, name: &str, other: &Self) {
        match name {
            "fill" => self.fill = other.fill.clone(),
            "fill-opacity" => self.fill_opacity = other.fill_opacity,
            "fill-rule" => self.fill_rule = other.fill_rule,
            "stroke" => self.stroke = other.stroke.clone(),
            "stroke-opacity" => self.stroke_opacity = other.stroke_opacity,
            "stroke-width" => self.stroke_width = other.stroke_width,
            "stroke-linecap" => self.cap = other.cap,
            "stroke-linejoin" => self.join = other.join,
            "stroke-miterlimit" => self.miter_limit = other.miter_limit,
            "stroke-dasharray" => self.dashes = other.dashes.clone(),
            "stroke-dashoffset" => self.dash_offset = other.dash_offset,
            "clip-rule" => self.clip_rule = other.clip_rule,
            "marker-start" => self.markers[0] = other.markers[0].clone(),
            "marker-mid" => self.markers[1] = other.markers[1].clone(),
            "marker-end" => self.markers[2] = other.markers[2].clone(),
            "paint-order" => self.order = other.order,
            "font-family" => self.families = other.families.clone(),
            "font-weight" => self.weight = other.weight,
            "font-style" => self.italic = other.italic,
            "letter-spacing" => self.letter_spacing = other.letter_spacing,
            "word-spacing" => self.word_spacing = other.word_spacing,
            "text-anchor" => self.anchor = other.anchor,
            "dominant-baseline" => self.baseline = other.baseline.clone(),
            "direction" => self.right_to_left = other.right_to_left,
            "white-space" => self.keeps_spaces = other.keeps_spaces,
            "visibility" => self.visible = other.visible,
            _ => {}
        }
    }

    /// Sets a property. Wrong values change nothing, as in CSS.
    fn set(&mut self, name: &str, value: &str) -> Result<()> {
        let lower = value.to_ascii_lowercase();
        let number = || {
            let mut scanner = Scanner::new(value);
            scanner.number().filter(|_| scanner.rest.is_empty())
        };
        match name {
            "fill" => self.fill = paint(value)?.unwrap_or(self.fill.clone()),
            "stroke" => self.stroke = paint(value)?.unwrap_or(self.stroke.clone()),
            "fill-opacity" => self.fill_opacity = opacity(value).unwrap_or(self.fill_opacity),
            "stroke-opacity" => self.stroke_opacity = opacity(value).unwrap_or(self.stroke_opacity),
            "fill-rule" => self.fill_rule = rule(&lower).unwrap_or(self.fill_rule),
            "clip-rule" => self.clip_rule = rule(&lower).unwrap_or(self.clip_rule),
            "stroke-width" => {
                self.stroke_width = length(value)?.filter(|width| width.value >= 0.0).unwrap_or(self.stroke_width);
            }
            "stroke-linecap" => match lower.as_str() {
                "butt" => self.cap = LineCap::Butt,
                "round" => self.cap = LineCap::Round,
                "square" => self.cap = LineCap::ProjectingSquare,
                _ => {}
            },
            "stroke-linejoin" => match lower.as_str() {
                "miter" => self.join = LineJoin::Miter,
                "round" => self.join = LineJoin::Round,
                "bevel" => self.join = LineJoin::Bevel,
                "arcs" | "miter-clip" => return Err(unsupported(&format!("the value {value} of stroke-linejoin"))),
                _ => {}
            },
            "stroke-miterlimit" => self.miter_limit = number().filter(|v| *v >= 1.0).unwrap_or(self.miter_limit),
            "stroke-dasharray" if lower == "none" => self.dashes = Rc::new([]),
            "stroke-dasharray" => {
                if let Some(dashes) = lengths(value)? {
                    // One that is negative makes the line solid.
                    let is_wrong = dashes.iter().any(|dash| dash.value < 0.0);
                    self.dashes = if is_wrong { Rc::new([]) } else { dashes.into() };
                }
            }
            "stroke-dashoffset" => self.dash_offset = length(value)?.unwrap_or(self.dash_offset),
            "marker-start" | "marker-mid" | "marker-end" => {
                let at = ["marker-start", "marker-mid", "marker-end"].iter().position(|one| *one == name);
                if let Some(marker) = at.and_then(|at| self.markers.get_mut(at)) {
                    *marker = reference(value);
                }
            }
            "paint-order" => {
                let mut order = Vec::new();
                for word in lower.split_whitespace() {
                    match word {
                        "fill" => order.push(Part::Fill),
                        "stroke" => order.push(Part::Stroke),
                        "markers" => order.push(Part::Markers),
                        _ => {}
                    }
                }
                for part in [Part::Fill, Part::Stroke, Part::Markers] {
                    if !order.contains(&part) {
                        order.push(part);
                    }
                }
                self.order = order.try_into().unwrap_or(self.order);
            }
            "font-family" => self.families = families(value),
            "font-weight" => self.weight = weight(&lower, self.weight).unwrap_or(self.weight),
            "font-style" => self.italic = lower.starts_with("italic") || lower.starts_with("oblique"),
            "letter-spacing" if lower == "normal" => self.letter_spacing = Length::px(0.0),
            "letter-spacing" => self.letter_spacing = length(value)?.unwrap_or(self.letter_spacing),
            "word-spacing" if lower == "normal" => self.word_spacing = Length::px(0.0),
            "word-spacing" => self.word_spacing = length(value)?.unwrap_or(self.word_spacing),
            "text-anchor" => match lower.as_str() {
                "start" => self.anchor = Anchor::Start,
                "middle" => self.anchor = Anchor::Middle,
                "end" => self.anchor = Anchor::End,
                _ => {}
            },
            "dominant-baseline" => self.baseline = lower.into(),
            "direction" => self.right_to_left = lower == "rtl",
            "white-space" => self.keeps_spaces = matches!(lower.as_str(), "pre" | "break-spaces" | "pre-wrap"),
            "visibility" => self.visible = lower == "visible",
            "writing-mode" if !matches!(lower.as_str(), "lr" | "lr-tb" | "horizontal-tb" | "rl" | "rl-tb") => {
                return Err(unsupported("vertical text"));
            }
            "text-transform" if lower != "none" => return Err(unsupported("the property text-transform")),
            "font-variant" if !matches!(lower.as_str(), "normal" | "none") => {
                return Err(unsupported(&format!("the value {value} of font-variant")));
            }
            "rotate" | "scale" | "translate" | "offset-path" | "perspective" if lower != "none" => {
                return Err(unsupported(&format!("the property {name}")));
            }
            "animation" | "animation-name" if lower != "none" => return Err(unsupported("animations")),
            _ => {}
        }
        Ok(())
    }

    /// The property `font`, which sets several at once.
    fn set_font(&mut self, value: &str, parent: &Self) -> Result<()> {
        if value == "inherit" {
            return Ok(());
        }
        let mut rest = value.trim();
        let (mut italic, mut bold) = (false, 400);
        while let Some((word, after)) = rest.split_once(char::is_whitespace) {
            let lower = word.to_ascii_lowercase();
            if lower == "italic" || lower == "oblique" {
                italic = true;
            } else if let Some(found) = weight(&lower, parent.weight) {
                bold = found;
            } else if lower != "normal" {
                let size = word.split('/').next().unwrap_or_default();
                let Some(size) = font_size(size, parent.font_size)? else { return Ok(()) };
                let after = after.trim_start();
                // The height of lines may stand after a space.
                let after = match after.strip_prefix('/') {
                    Some(after) => after.trim_start().split_once(char::is_whitespace).map_or("", |(_, after)| after),
                    None => after,
                };
                self.font_size = size;
                self.families = families(after);
                (self.weight, self.italic) = (bold, italic);
                return Ok(());
            }
            rest = after.trim_start();
        }
        Ok(())
    }

    /// The paint with the current colour.
    pub(super) fn resolved(&self, paint: &Paint) -> Paint {
        match paint {
            Paint::Current => Paint::Color(self.color),
            Paint::Server(id, Some(other)) => Paint::Server(id.clone(), Some(Box::new(self.resolved(other)))),
            other => other.clone(),
        }
    }
}

/// Whether a declaration of a style sheet counts: wrong ones are left out, so
/// that one before them has an effect (CSS 2.2, 4.2). An error if it may be
/// right. Only values that `Style` reads are examined.
pub(super) fn is_right(name: &str, value: &str) -> Result<bool> {
    let lower = value.to_ascii_lowercase();
    if value.contains("var(") || matches!(lower.as_str(), "inherit" | "initial" | "unset" | "revert" | "revert-layer") {
        return Ok(true);
    }
    Ok(match name {
        "fill" | "stroke" => paint(value)?.is_some(),
        "color" | "stop-color" | "flood-color" | "lighting-color" => lower == "currentcolor" || color(value)?.is_some(),
        "opacity" | "fill-opacity" | "stroke-opacity" | "stop-opacity" | "flood-opacity" => opacity(value).is_some(),
        "fill-rule" | "clip-rule" => rule(&lower).is_some(),
        "stroke-width" => length(value)?.is_some_and(|width| width.value >= 0.0),
        "stroke-dashoffset" => length(value)?.is_some(),
        "stroke-dasharray" => {
            lower == "none" || lengths(value)?.is_some_and(|dashes| dashes.iter().all(|dash| dash.value >= 0.0))
        }
        "stroke-linecap" => matches!(lower.as_str(), "butt" | "round" | "square"),
        "stroke-linejoin" => matches!(lower.as_str(), "miter" | "round" | "bevel" | "arcs" | "miter-clip"),
        "stroke-miterlimit" => value.parse::<f64>().is_ok_and(|limit| limit >= 0.0),
        "letter-spacing" | "word-spacing" => lower == "normal" || length(value)?.is_some(),
        "font-size" => font_size(value, 16.0)?.is_some(),
        "font-weight" => weight(&lower, 400).is_some(),
        "font-style" => ["normal", "italic", "oblique"].iter().any(|style| lower.starts_with(style)),
        "text-anchor" => matches!(lower.as_str(), "start" | "middle" | "end"),
        "direction" => matches!(lower.as_str(), "ltr" | "rtl"),
        "visibility" => matches!(lower.as_str(), "visible" | "hidden" | "collapse"),
        "transform" => transform(value, 16.0, (1.0, 1.0))?.is_some(),
        "marker-start" | "marker-mid" | "marker-end" => lower == "none" || function(value, "url").is_some(),
        _ => true,
    })
}

fn rule(value: &str) -> Option<FillRule> {
    match value {
        "nonzero" => Some(FillRule::NonZero),
        "evenodd" => Some(FillRule::EvenOdd),
        _ => None,
    }
}

fn weight(value: &str, parent: u16) -> Option<u16> {
    match value {
        "normal" => Some(400),
        "bold" => Some(700),
        "bolder" => Some(if parent < 400 { 400 } else { parent.max(700) }),
        "lighter" => Some(if parent > 700 { 700 } else { parent.min(100) }),
        _ => value.parse().ok().filter(|weight| (1..=1000).contains(weight)),
    }
}

fn font_size(value: &str, parent: f64) -> Result<Option<f64>> {
    let size = match value.to_ascii_lowercase().as_str() {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" | "initial" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "smaller" => parent / 1.2,
        "larger" => parent * 1.2,
        "inherit" => parent,
        _ => return Ok(length(value)?.map(|size| size.resolve(parent, parent)).filter(|size| *size >= 0.0)),
    };
    Ok(Some(size))
}

fn families(value: &str) -> Rc<[String]> {
    split_list(value).into_iter().map(|name| name.trim_matches(['"', '\'']).trim().to_owned()).collect()
}

/// The id in `url(#id)`.
pub(super) fn reference(value: &str) -> Option<Rc<str>> {
    let inside = function(value, "url")?.trim().trim_matches(['"', '\'']).trim();
    inside.strip_prefix('#').map(Rc::from)
}

fn paint(value: &str) -> Result<Option<Paint>> {
    let value = value.trim();
    if value.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("url(")) {
        let Some(end) = value.find(')') else { return Ok(None) };
        let Some(id) = reference(&value[..=end]) else {
            return Err(unsupported("paints in other files"));
        };
        let other = value[end + 1..].trim();
        let other = match other.get(..4) {
            // A second one is an error (SVG 2, 13.2).
            Some(start) if start.eq_ignore_ascii_case("url(") => return Ok(None),
            _ if other.is_empty() => None,
            _ => paint(other)?,
        };
        return Ok(Some(Paint::Server(id, other.map(Box::new))));
    }
    Ok(match value.to_ascii_lowercase().as_str() {
        "none" => Some(Paint::None),
        "currentcolor" => Some(Paint::Current),
        "context-fill" | "context-stroke" => return Err(unsupported(&format!("the paint {value}"))),
        _ => color(value)?.map(Paint::Color),
    })
}

#[cfg(test)]
mod tests {
    use super::super::tree::Tree;
    use super::*;

    fn last(xml: &str) -> Result<Style> {
        let tree = Tree::parse(&format!("<svg>{xml}</svg>"))?;
        let mut style = Style::initial(BTreeMap::new(), GlyphColor { rgb: Some([0; 3]), alpha: 1.0 });
        // Each element is the only one in the one before.
        for node in tree.nodes.iter().filter(|node| !node.tag.is_empty()) {
            style = style.of(node)?;
        }
        Ok(style)
    }

    fn rgb(paint: &Paint) -> [u8; 3] {
        let Paint::Color(GlyphColor { rgb: Some(rgb), .. }) = paint else { panic!("{paint:?}") };
        *rgb
    }

    #[test]
    fn inherited_and_wrong_values() {
        let style =
            last("<g fill='red' stroke='blue' font-size='10'><g fill='wrong' stroke='inherit' font-size='2em'/></g>");
        let style = style.unwrap();
        assert_eq!((rgb(&style.fill), rgb(&style.stroke), style.font_size), ([255, 0, 0], [0, 0, 255], 20.0));
        let style = last("<g fill='red'><g style='fill:initial;stroke-dasharray:1 -1'/></g>").unwrap();
        assert_eq!((rgb(&style.fill), style.dashes.len()), ([0, 0, 0], 0));
    }

    #[test]
    fn variables() {
        let of = |inner: &str| last(&format!("<g style='--a: red; --b: var(--a)'>{inner}</g>"));
        assert_eq!(rgb(&of("<g fill='var(--b)'/>").unwrap().fill), [255, 0, 0]);
        assert_eq!(rgb(&of("<g fill='var(--c, rgb(1,2,var(--d, 3)))'/>").unwrap().fill), [1, 2, 3]);
        // Without a value, the property does not count.
        assert_eq!(rgb(&of("<g fill='var(--c)'/>").unwrap().fill), [0, 0, 0]);
        assert!(of("<g style='--a:var(--a);fill:var(--a)'/>").is_err());
        let long =
            "<g style='--a:var(--b)var(--b);--b:var(--c)var(--c);--c:var(--d)var(--d);--d:var(--a);fill:var(--a)'/>";
        assert_eq!(of(long).unwrap_err().kind, ErrorKind::LimitExceeded);
    }

    #[test]
    fn fonts() {
        let style = last("<text font='italic bold 12px/1.5 \"A B\", serif'/>").unwrap();
        assert!(style.italic && style.weight == 700 && style.font_size == 12.0);
        assert_eq!(*style.families, ["A B".to_owned(), "serif".to_owned()]);
        let style = last("<text style=\"font-weight:bolder;font-family:'X'\"/>").unwrap();
        assert_eq!((style.weight, &*style.families), (700, &["X".to_owned()][..]));
    }

    #[test]
    fn paints() {
        let of = |value: &str| last(&format!("<g fill='{value}'/>")).map(|style| style.fill);
        assert_eq!(of("url(#a)").unwrap(), Paint::Server("a".into(), None));
        assert_eq!(of("url( \"#a\" ) none").unwrap(), Paint::Server("a".into(), Some(Box::new(Paint::None))));
        assert_eq!(of("currentColor").unwrap(), Paint::Current);
        assert!(of("url(a.svg#b)").is_err() && of("context-fill").is_err());
        assert!(last("<g writing-mode='tb'/>").is_err() && last("<g style='animation: a 1s'/>").is_err());
    }
}
