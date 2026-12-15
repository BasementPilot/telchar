//! Appearance streams for rich text (ISO 32000-2 12.7.4.3): which font each
//! run has, line breaks, alignment and decorations.

use crate::appearance::DeviceColor;
use crate::content::{ContentBuilder, FillRule};
use crate::field_font::TextFont;
use crate::geometry::{Matrix, Rect};
use crate::rich_text::{DefaultStyle, Paragraph, ParagraphAlign, RichText, Script, TextFormat, Underline};
use telchar_syntax::{Name, Object, Result};

/// The distance of tab stops, if the text does not say it.
const TAB_INTERVAL: f64 = 36.0;
/// Sizes and positions of subscripts and superscripts in the format.
const SCRIPT_SIZE: f64 = 0.66;
const SUBSCRIPT: f64 = -0.15;
const SUPERSCRIPT: f64 = 0.31;
/// How bold and italic text looks without a font for it.
const BOLD_STROKE: f64 = 0.03;
const ITALIC_SLANT: f64 = 0.21;

/// What the name of a font says about it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Face {
    family: String,
    bold: bool,
    italic: bool,
}

impl Face {
    /// Interprets a `BaseFont`, or the name of a family.
    pub(crate) fn new(name: &str) -> Self {
        let is_tag = |t: &str| t.len() == 6 && t.bytes().all(|b| b.is_ascii_uppercase());
        let name = match name.split_once('+') {
            Some((tag, name)) if is_tag(tag) => name,
            _ => name,
        };
        let name: String = name.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
        let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
        let (bold, italic) = (has(&["bold", "black", "heavy"]), has(&["italic", "oblique"]));
        let mut family = name.split(['-', ',']).next().unwrap_or_default();
        for suffix in ["mt", "ps", "variable", "regular", "italic", "oblique", "bold"] {
            family = family.strip_suffix(suffix).unwrap_or(family);
        }
        let family = match family {
            "arial" => "helvetica",
            "timesnewroman" => "times",
            "couriernew" => "courier",
            other => other,
        };
        Self { family: family.to_owned(), bold, italic }
    }

    /// Chooses the font for a format among those that `usable` permits. The
    /// families of the format count, then the family of the default font,
    /// then the default font itself.
    pub(crate) fn choose(
        faces: &[Self],
        default: Option<usize>,
        format: &TextFormat,
        usable: &dyn Fn(usize) -> bool,
    ) -> Option<usize> {
        let wanted = (format.bold == Some(true), format.italic == Some(true));
        let families = format.families.iter().map(|name| Self::new(name).family);
        let own = default.and_then(|i| faces.get(i)).map(|face| face.family.clone());
        for family in families.chain(own) {
            let candidates = faces.iter().enumerate().filter(|(i, face)| face.family == family && usable(*i));
            // Styles can be added to a font, but not removed from it.
            let penalty = |face: &Face| {
                let cost = |has: bool, wanted: bool| match (has, wanted) {
                    (true, false) => 4,
                    (false, true) => 1,
                    _ => 0,
                };
                cost(face.bold, wanted.0) + cost(face.italic, wanted.1)
            };
            if let Some((index, _)) = candidates.min_by_key(|(i, face)| (penalty(face), default != Some(*i), *i)) {
                return Some(index);
            }
        }
        default.filter(|&i| usable(i))
    }
}

/// A font that rich text can use.
pub(crate) struct RichFont<'t> {
    pub(crate) font: &'t TextFont,
    /// Its name in the resources.
    pub(crate) resource: &'t Name,
    pub(crate) face: Face,
}

/// How a run is drawn.
#[derive(Debug, Clone, PartialEq)]
struct RunStyle {
    font: usize,
    /// Nothing for the default size, which may depend on the area.
    size: Option<f64>,
    color: DeviceColor,
    bold: bool,
    italic: bool,
    underline: Option<Underline>,
    line_through: bool,
    rise: f64,
    script: Option<Script>,
}

struct Cell {
    c: char,
    style: usize,
}

struct Block<'t> {
    paragraph: &'t Paragraph,
    align: ParagraphAlign,
    line_height: Option<f64>,
    cells: Vec<Cell>,
    /// The style of empty lines.
    empty: usize,
}

/// Where rich text goes, and what it looks like without formats.
pub(crate) struct RichLayout<'t> {
    pub(crate) fonts: &'t [RichFont<'t>],
    pub(crate) area: Rect,
    /// The space of the border at each side.
    pub(crate) margin: f64,
    /// Whether lines are broken. Otherwise a line is in the middle.
    pub(crate) multiline: bool,
    /// The size of `DA`; 0 depends on the area.
    pub(crate) size: f64,
    pub(crate) color: DeviceColor,
    /// `Q`
    pub(crate) alignment: i64,
    pub(crate) style: &'t DefaultStyle,
}

struct Line {
    /// The characters, without spaces at the end, with their positions.
    start: usize,
    end: usize,
    x: Vec<f64>,
    baseline: f64,
}

impl<'t> RichLayout<'t> {
    fn inner(&self) -> Rect {
        let (across, up) = (self.margin + 2.0, self.margin + 1.0);
        Rect {
            llx: self.area.llx + across,
            lly: self.area.lly + up,
            urx: (self.area.urx - across).max(self.area.llx + across),
            ury: (self.area.ury - up).max(self.area.lly + up),
        }
    }

    /// Chooses the fonts. `pick` returns one for a format and a text.
    fn blocks(
        &self,
        text: &'t RichText,
        pick: &dyn Fn(&TextFormat, &str) -> Result<usize>,
    ) -> Result<(Vec<Block<'t>>, Vec<RunStyle>)> {
        let mut styles: Vec<RunStyle> = Vec::new();
        let mut style_of = |format: &TextFormat, text: &str| -> Result<usize> {
            let format = format.or(&self.style.text);
            let font = pick(&format, text)?;
            let face = &self.fonts[font].face;
            let color = format.color.map(|c| c.map(|v| f64::from(v) / 255.0));
            let style = RunStyle {
                font,
                size: format.size,
                color: color.map_or(self.color, |[r, g, b]| DeviceColor::Rgb(r, g, b)),
                bold: format.bold == Some(true) && !face.bold,
                italic: format.italic == Some(true) && !face.italic,
                underline: format.underline,
                line_through: format.line_through,
                rise: format.rise,
                script: format.script,
            };
            Ok(styles.iter().position(|other| *other == style).unwrap_or_else(|| {
                styles.push(style);
                styles.len() - 1
            }))
        };
        let quadding = match self.alignment {
            1 => ParagraphAlign::Center,
            2 => ParagraphAlign::Right,
            _ => ParagraphAlign::Left,
        };
        let mut blocks = Vec::new();
        for paragraph in &text.paragraphs {
            let mut cells = Vec::new();
            for run in &paragraph.runs {
                let style = style_of(&run.format, &run.text)?;
                cells.extend(run.text.chars().map(|c| Cell { c, style }));
            }
            let empty = match cells.last() {
                Some(cell) => cell.style,
                None => style_of(&TextFormat::default(), "")?,
            };
            blocks.push(Block {
                paragraph,
                align: paragraph.align.or(self.style.align).unwrap_or(quadding),
                line_height: paragraph.line_height.or(self.style.line_height),
                cells,
                empty,
            });
        }
        Ok((blocks, styles))
    }

    fn size_of(style: &RunStyle, default: f64) -> f64 {
        style.size.unwrap_or(default) * if style.script.is_some() { SCRIPT_SIZE } else { 1.0 }
    }

    fn rise_of(style: &RunStyle, default: f64) -> f64 {
        let size = style.size.unwrap_or(default);
        style.rise
            + match style.script {
                None => 0.0,
                Some(Script::Sub) => SUBSCRIPT * size,
                Some(Script::Super) => SUPERSCRIPT * size,
            }
    }

    /// The lines of each block, and whether everything fits.
    fn lines(&self, blocks: &[Block<'t>], styles: &[RunStyle], default: f64) -> (Vec<Vec<Line>>, bool) {
        // A tolerance for rounding.
        let slack = 0.01;
        let inner = self.inner();
        let width_of = |cell: &Cell| {
            let style = &styles[cell.style];
            let c = if cell.c.is_control() { ' ' } else { cell.c };
            self.fonts[style.font].font.width(c.encode_utf8(&mut [0; 4])) * Self::size_of(style, default)
        };
        let mut fits = true;
        let mut out = Vec::with_capacity(blocks.len());
        let mut bottom = inner.ury;
        let mut baseline = None;
        for block in blocks {
            let p = block.paragraph;
            let tab = p.tab_interval.unwrap_or(TAB_INTERVAL);
            let mut lines = Vec::new();
            let mut gap = p.above;
            let mut start = 0;
            let mut first = true;
            loop {
                let left = inner.llx + p.left + if first { p.indent } else { 0.0 };
                let available = inner.urx - p.right - left;
                let mut x = vec![0.0];
                let mut at = 0.0;
                let mut end = start;
                let mut possible = None;
                // Whether the paragraph or a line break ends the line.
                let mut last = true;
                while let Some(cell) = block.cells.get(end) {
                    if cell.c == '\n' {
                        break;
                    }
                    let width = if cell.c == '\t' { tab - at % tab } else { width_of(cell) };
                    if self.multiline && cell.c != ' ' && at + width > available + slack && end > start {
                        end = possible.unwrap_or(end);
                        last = false;
                        break;
                    }
                    at += width;
                    x.push(at);
                    end += 1;
                    if matches!(cell.c, ' ' | '\t') {
                        possible = Some(end);
                    }
                }
                let next = end + usize::from(last);
                let trimmed = (start..end).rev().find(|&i| block.cells[i].c != ' ').map_or(start, |i| i + 1);
                let width = x[trimmed - start];
                fits &= width <= available + slack;
                let free = available - width;
                let shift = match block.align {
                    ParagraphAlign::Center => free / 2.0,
                    ParagraphAlign::Right => free,
                    _ => 0.0,
                };
                // Text that is too long shows its beginning.
                let shift = left + shift.max(0.0);
                x.truncate(trimmed - start + 1);
                let is_justified = match block.align {
                    ParagraphAlign::Justify => !last,
                    ParagraphAlign::JustifyAll => true,
                    _ => false,
                };
                let spaces = (start..trimmed).filter(|&i| block.cells[i].c == ' ').count();
                if is_justified && spaces > 0 && free > 0.0 {
                    let mut seen = 0;
                    for i in start..trimmed {
                        x[i - start] += seen as f64 * free / spaces as f64;
                        seen += usize::from(block.cells[i].c == ' ');
                    }
                    if let Some(last) = x.last_mut() {
                        *last += free;
                    }
                }
                x.iter_mut().for_each(|x| *x += shift);

                let used = block.cells[start..trimmed].iter().map(|cell| cell.style);
                let used = used.chain((trimmed == start).then_some(block.empty));
                let (mut ascent, mut descent) = (0.0f64, 0.0f64);
                for style in used.map(|style| &styles[style]) {
                    let (font, size) = (self.fonts[style.font].font, Self::size_of(style, default));
                    let rise = Self::rise_of(style, default);
                    ascent = ascent.max(font.ascent * size + rise);
                    descent = descent.max(font.descent * size - rise);
                }
                let y = match (block.line_height, baseline) {
                    (Some(height), Some(previous)) => previous - height - gap,
                    _ => bottom - gap - ascent,
                };
                gap = 0.0;
                (baseline, bottom) = (Some(y), y - descent);
                lines.push(Line { start, end: trimmed, x, baseline: y });
                first = false;
                start = next;
                // A line break at the end is followed by an empty line.
                if last && next > block.cells.len() {
                    break;
                }
            }
            bottom -= p.below;
            baseline = baseline.map(|y: f64| y - p.below);
            out.push(lines);
        }
        let free = bottom - inner.lly;
        if !self.multiline {
            // Like the single line of other fields, with some tolerance.
            fits &= free >= -2.0 - slack;
            out.iter_mut().flatten().for_each(|line| line.baseline -= free / 2.0);
        }
        (out, fits && (free >= -slack || !self.multiline))
    }

    /// Draws a marked-content sequence `Tx`, and returns whether the text
    /// fits into the area.
    pub(crate) fn draw(
        &self,
        content: &mut ContentBuilder,
        text: &'t RichText,
        pick: &dyn Fn(&TextFormat, &str) -> Result<usize>,
    ) -> Result<bool> {
        let (blocks, styles) = self.blocks(text, pick)?;
        let size = if self.size > 0.0 {
            self.size
        } else {
            let sizes = (0..=32).map(|i| 12.0 - f64::from(i) / 4.0);
            sizes.into_iter().find(|&size| self.lines(&blocks, &styles, size).1).unwrap_or(4.0)
        };
        let (lines, fits) = self.lines(&blocks, &styles, size);
        content.begin_marked_content(&Name::from_static("Tx"), None);
        content.save();
        let m = self.margin;
        let (a, zero) = (self.area, 0.0f64);
        content.rectangle(Rect {
            llx: a.llx + m,
            lly: a.lly + m,
            urx: a.llx + m + (a.width() - 2.0 * m).max(zero),
            ury: a.lly + m + (a.height() - 2.0 * m).max(zero),
        });
        content.clip(FillRule::NonZero).end_path();

        let mut decorations = Vec::new();
        let mut in_text = false;
        let mut current: Option<&RunStyle> = None;
        for (block, lines) in blocks.iter().zip(&lines) {
            for line in lines {
                let cells = &block.cells[line.start..line.end];
                let mut at = 0;
                while at < cells.len() {
                    let index = cells[at].style;
                    let style = &styles[index];
                    let first = at;
                    let mut shown = String::new();
                    // Pieces end where the positions are not those of the
                    // font: after tabs and the spaces of justified lines.
                    while at < cells.len() && cells[at].style == index {
                        let c = cells[at].c;
                        at += 1;
                        if c == '\t' {
                            break;
                        }
                        shown.push(if c.is_control() { ' ' } else { c });
                        if c == ' ' {
                            break;
                        }
                    }
                    let (x, end) = (line.x[first], line.x[at]);
                    let (size, y) = (Self::size_of(style, size), line.baseline + Self::rise_of(style, size));
                    // Where the word ends that a space follows.
                    let word = line.x[at - usize::from(matches!(cells[at - 1].c, ' ' | '\t'))];
                    decorate(&mut decorations, style, (x, word, end, y), size);
                    if shown.is_empty() {
                        continue;
                    }
                    if !std::mem::replace(&mut in_text, true) {
                        content.begin_text();
                    }
                    if current != Some(style) {
                        style.color.fill(content);
                        content.font(self.fonts[style.font].resource, size);
                        let was_bold = current.is_some_and(|style| style.bold);
                        if style.bold {
                            style.color.stroke(content);
                            content.op(&[size * BOLD_STROKE], "w");
                        }
                        if style.bold != was_bold {
                            content.op(&[if style.bold { 2.0 } else { 0.0 }], "Tr");
                        }
                        current = Some(style);
                    }
                    let slant = if style.italic { ITALIC_SLANT } else { 0.0 };
                    content.text_matrix(Matrix { c: slant, ..Matrix::translate(x, y) });
                    content.object(&Object::String(self.fonts[style.font].font.encode(&shown)?));
                    content.raw(b" Tj\n");
                }
            }
        }
        if in_text {
            content.end_text();
        }
        for (color, rect) in join(decorations) {
            color.fill(content);
            content.rectangle(rect).fill(FillRule::NonZero);
        }
        content.restore();
        content.end_marked_content();
        Ok(fits)
    }
}

/// Adds the lines below and through a piece of text.
fn decorate(out: &mut Vec<(DeviceColor, Rect)>, style: &RunStyle, (x, word, end, y): (f64, f64, f64, f64), size: f64) {
    let thickness = size * 0.05;
    let mut line = |position: f64, end: f64| {
        let y = y + position * size;
        if end > x {
            out.push((style.color, Rect { llx: x, lly: y, urx: end, ury: y + thickness }));
        }
    };
    let below = match style.underline {
        Some(Underline::Words | Underline::DoubleWords) => word,
        _ => end,
    };
    if style.underline.is_some() {
        line(-0.12, below);
    }
    if matches!(style.underline, Some(Underline::Double | Underline::DoubleWords)) {
        line(-0.21, below);
    }
    if style.line_through {
        line(0.26, end);
    }
}

/// Joins lines that touch each other.
fn join(lines: Vec<(DeviceColor, Rect)>) -> Vec<(DeviceColor, Rect)> {
    let mut out: Vec<(DeviceColor, Rect)> = Vec::new();
    for (color, rect) in lines {
        let before = out.iter_mut().rev().take(3).find(|(other, r)| {
            *other == color && r.lly == rect.lly && r.ury == rect.ury && (r.urx - rect.llx).abs() < 0.001
        });
        match before {
            Some((_, r)) => r.urx = rect.urx,
            None => out.push((color, rect)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_fonts() {
        let face = |name| {
            let Face { family, bold, italic } = Face::new(name);
            (family, bold, italic)
        };
        assert_eq!(face("ABCDEF+Inter-Regular"), ("inter".into(), false, false));
        assert_eq!(face("ArialBoldItalicMT"), ("helvetica".into(), true, true));
        assert_eq!(face("InterVariable"), ("inter".into(), false, false));
        assert_eq!(face("Arial,BoldItalic"), ("helvetica".into(), true, true));
        assert_eq!(face("TimesNewRomanPS-ItalicMT"), ("times".into(), false, true));
        assert_eq!(face("Times New Roman"), ("times".into(), false, false));
        assert_eq!(face("Helvetica-Oblique"), ("helvetica".into(), false, true));
    }

    #[test]
    fn choice_of_fonts() {
        let faces = ["Inter-Regular", "Inter-Bold", "Courier", "Helvetica-BoldOblique"].map(Face::new);
        let choose = |format: TextFormat| Face::choose(&faces, Some(0), &format, &|_| true);
        let new = TextFormat::new;
        assert_eq!(choose(new()), Some(0));
        assert_eq!(choose(new().bold()), Some(1));
        assert_eq!(choose(new().bold().italic()), Some(1));
        assert_eq!(choose(new().italic()), Some(0));
        assert_eq!(choose(new().family("Unknown").family("Courier New").bold()), Some(2));
        assert_eq!(choose(new().family("Arial")), Some(3));
        assert_eq!(choose(new().family("Unknown")), Some(0));
        let without_default = |i: usize| i != 0;
        assert_eq!(Face::choose(&faces, Some(0), &new(), &without_default), Some(1));
        assert_eq!(Face::choose(&faces[..1], Some(0), &new(), &without_default), None);
    }
}
