//! Appearance streams of form fields (ISO 32000-2 12.7.4.3, 12.5.5): frames,
//! check marks, captions and variable text. New documents and filled-in
//! forms use the same code.

use crate::content::{ContentBuilder, FillRule, LineCap, LineJoin, Operation, parse_content};
use crate::field_font::TextFont;
use crate::geometry::{Matrix, Rect, numbers};
use crate::rich_text::RichText;
use crate::structure::err;
use telchar_fonts::bidi::{Directions, visual_order};
use telchar_syntax::{Dictionary, Error, Name, Object, Result, write_object};

/// A colour in a device colour space, for the colours of form fields
/// (Table 192 and `DA`, 12.7.4.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DeviceColor {
    /// `DeviceGray`: 0 is black, 1 is white.
    Gray(f64),
    /// `DeviceRGB`.
    Rgb(f64, f64, f64),
    /// `DeviceCMYK`.
    Cmyk(f64, f64, f64, f64),
}

impl DeviceColor {
    /// Black.
    pub const BLACK: Self = Self::Gray(0.0);
    /// White.
    pub const WHITE: Self = Self::Gray(1.0);

    pub(crate) fn components(self) -> Vec<f64> {
        match self {
            Self::Gray(g) => vec![g],
            Self::Rgb(r, g, b) => vec![r, g, b],
            Self::Cmyk(c, m, y, k) => vec![c, m, y, k],
        }
    }

    /// Reads the array form of Table 192; no components mean no colour.
    pub(crate) fn from_components(values: &[f64]) -> Option<Self> {
        match *values {
            [g] => Some(Self::Gray(g)),
            [r, g, b] => Some(Self::Rgb(r, g, b)),
            [c, m, y, k] => Some(Self::Cmyk(c, m, y, k)),
            _ => None,
        }
    }

    /// Moves the components into their range, as viewers do for the operators
    /// that set colours (8.6.4).
    pub(crate) fn clamped(self) -> Self {
        let in_range = |v: f64| v.clamp(0.0, 1.0);
        match self {
            Self::Gray(g) => Self::Gray(in_range(g)),
            Self::Rgb(r, g, b) => Self::Rgb(in_range(r), in_range(g), in_range(b)),
            Self::Cmyk(c, m, y, k) => Self::Cmyk(in_range(c), in_range(m), in_range(y), in_range(k)),
        }
    }

    pub(crate) fn check(self) -> Result<()> {
        if self.components().iter().all(|v| (0.0..=1.0).contains(v)) {
            Ok(())
        } else {
            Err(err("colour components shall be between 0.0 and 1.0 (Table 192)"))
        }
    }

    pub(crate) fn fill(self, content: &mut ContentBuilder) {
        match self {
            Self::Gray(g) => content.fill_gray(g),
            Self::Rgb(r, g, b) => content.fill_rgb(r, g, b),
            Self::Cmyk(c, m, y, k) => content.fill_cmyk(c, m, y, k),
        };
    }

    pub(crate) fn stroke(self, content: &mut ContentBuilder) {
        match self {
            Self::Gray(g) => content.stroke_gray(g),
            Self::Rgb(r, g, b) => content.stroke_rgb(r, g, b),
            Self::Cmyk(c, m, y, k) => content.stroke_cmyk(c, m, y, k),
        };
    }

    /// The operator that selects the colour for text, with its operands.
    pub(crate) fn operator(self) -> Vec<u8> {
        let mut content = ContentBuilder::new();
        self.fill(&mut content);
        content.finish().unwrap_or_default().trim_ascii_end().to_vec()
    }
}

/// The style of a border (Table 168).
#[derive(Debug, Clone, PartialEq, Default)]
pub enum BorderStyle {
    /// A solid line.
    #[default]
    Solid,
    /// A dashed line with the lengths of dashes and gaps in turn (8.4.3.6).
    /// Gaps are as long as the dashes if there is one length.
    Dashed(Vec<f64>),
    /// Raised above the page.
    Beveled,
    /// Recessed into the page.
    Inset,
    /// A line at the bottom.
    Underline,
}

impl BorderStyle {
    /// The lengths of dashes and gaps; empty for solid lines.
    pub(crate) fn dashes(&self) -> &[f64] {
        if let Self::Dashed(lengths) = self { lengths } else { &[] }
    }

    /// Whether the style is made for rectangles only.
    pub(crate) fn needs_rectangle(&self) -> bool {
        matches!(self, Self::Beveled | Self::Inset | Self::Underline)
    }

    /// Checks the dashes.
    pub(crate) fn check(&self) -> Result<()> {
        if let Self::Dashed(lengths) = self
            && !(lengths.iter().all(|l| l.is_finite() && *l >= 0.0) && lengths.iter().any(|l| *l > 0.0))
        {
            return Err(err("a dash pattern shall not be negative or empty (8.4.3.6)"));
        }
        Ok(())
    }

    /// A border style dictionary (Table 168).
    pub(crate) fn to_dictionary(&self, width: f64) -> Result<Dictionary> {
        self.check()?;
        let name = match self {
            Self::Solid => "S",
            Self::Dashed(_) => "D",
            Self::Beveled => "B",
            Self::Inset => "I",
            Self::Underline => "U",
        };
        let mut d = Dictionary::new().with("W", crate::geometry::number(width)).with("S", Object::name(name));
        if let Self::Dashed(lengths) = self {
            d.set("D", numbers(lengths));
        }
        Ok(d)
    }

    /// The style with this name. Unknown styles are solid lines (Table 168),
    /// and dashes that cannot be drawn are replaced by the default.
    pub(crate) fn from_entries(name: Option<&[u8]>, dashes: Option<Vec<f64>>) -> Self {
        match name {
            Some(b"D") => {
                let given = dashes.map(Self::Dashed).filter(|style| style.check().is_ok());
                given.unwrap_or_else(|| Self::Dashed(vec![3.0]))
            }
            Some(b"B") => Self::Beveled,
            Some(b"I") => Self::Inset,
            Some(b"U") => Self::Underline,
            _ => Self::Solid,
        }
    }
}

/// Adds a rectangle with elliptical corners to the path.
pub(crate) fn rounded(content: &mut ContentBuilder, r: Rect, horizontal: f64, vertical: f64) {
    // Where the control points are, as seen from the corner.
    const CORNER: f64 = 1.0 - 0.552_284_75;
    let (h, v) = (horizontal.clamp(0.0, r.width() / 2.0), vertical.clamp(0.0, r.height() / 2.0));
    let (k, m) = (h * CORNER, v * CORNER);
    content.move_to(r.llx + h, r.lly).line_to(r.urx - h, r.lly);
    content.curve_to(r.urx - k, r.lly, r.urx, r.lly + m, r.urx, r.lly + v).line_to(r.urx, r.ury - v);
    content.curve_to(r.urx, r.ury - m, r.urx - k, r.ury, r.urx - h, r.ury).line_to(r.llx + h, r.ury);
    content.curve_to(r.llx + k, r.ury, r.llx, r.ury - m, r.llx, r.ury - v).line_to(r.llx, r.lly + v);
    content.curve_to(r.llx, r.lly + m, r.llx + k, r.lly, r.llx + h, r.lly).close_path();
}

/// The mark of a check box or radio button that is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mark {
    /// A tick.
    #[default]
    Check,
    /// Two crossed lines.
    Cross,
    /// A filled circle; the frame is round as well.
    Circle,
    /// A filled diamond.
    Diamond,
    /// A filled square.
    Square,
    /// A filled star.
    Star,
}

/// Background and border of a widget.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Frame {
    /// The bounding box of the appearance.
    pub(crate) area: Rect,
    pub(crate) background: Option<DeviceColor>,
    pub(crate) border: Option<DeviceColor>,
    pub(crate) width: f64,
    pub(crate) style: BorderStyle,
    /// Whether it is a circle.
    pub(crate) round: bool,
    /// The horizontal and vertical radius of the corners (`Border`).
    pub(crate) corners: (f64, f64),
}

fn inset(r: Rect, by: f64) -> Rect {
    Rect { llx: r.llx + by, lly: r.lly + by, urx: r.urx - by, ury: r.ury - by }
}

impl Frame {
    /// The space that the border takes at each side.
    pub(crate) fn margin(&self) -> f64 {
        match self.style {
            _ if self.border.is_none() => 0.0,
            BorderStyle::Beveled | BorderStyle::Inset => 2.0 * self.width,
            _ => self.width,
        }
    }

    fn path(&self, content: &mut ContentBuilder, by: f64) {
        let r = inset(self.area, by);
        if self.round {
            let radius = r.width().min(r.height()) / 2.0;
            content.ellipse((r.llx + r.urx) / 2.0, (r.lly + r.ury) / 2.0, radius, radius);
        } else if self.corners.0 > 0.0 && self.corners.1 > 0.0 {
            rounded(content, r, self.corners.0 - by, self.corners.1 - by);
        } else {
            content.rectangle(r);
        }
    }

    pub(crate) fn draw(&self, content: &mut ContentBuilder) {
        let w = self.width;
        content.save();
        if let Some(color) = self.background {
            color.fill(content);
            self.path(content, 0.0);
            content.fill(FillRule::NonZero);
        }
        let Some(color) = self.border.filter(|_| w > 0.0) else {
            content.restore();
            return;
        };
        if !self.round && matches!(self.style, BorderStyle::Beveled | BorderStyle::Inset) {
            // Light from the upper left.
            let (o, i) = (inset(self.area, w), inset(self.area, 2.0 * w));
            let shades = if self.style == BorderStyle::Beveled { (1.0, 0.5) } else { (0.5, 0.75) };
            content.fill_gray(shades.0).move_to(o.llx, o.lly).line_to(o.llx, o.ury).line_to(o.urx, o.ury);
            content.line_to(i.urx, i.ury).line_to(i.llx, i.ury).line_to(i.llx, i.lly).fill(FillRule::NonZero);
            content.fill_gray(shades.1).move_to(o.urx, o.ury).line_to(o.urx, o.lly).line_to(o.llx, o.lly);
            content.line_to(i.llx, i.lly).line_to(i.urx, i.lly).line_to(i.urx, i.ury).fill(FillRule::NonZero);
        }
        color.stroke(content);
        content.line_width(w);
        if let BorderStyle::Dashed(lengths) = &self.style {
            content.dash(lengths, 0.0);
        }
        if self.style == BorderStyle::Underline {
            let y = self.area.lly + w / 2.0;
            content.move_to(self.area.llx, y).line_to(self.area.urx, y);
        } else {
            self.path(content, w / 2.0);
        }
        content.stroke().restore();
    }
}

/// Draws a mark into the middle of `area`.
pub(crate) fn draw_mark(content: &mut ContentBuilder, mark: Mark, area: Rect, color: DeviceColor) {
    let size = area.width().min(area.height()).max(0.0);
    let (x0, y0) = ((area.llx + area.urx - size) / 2.0, (area.lly + area.ury - size) / 2.0);
    let at = |x: f64, y: f64| (x0 + x * size, y0 + y * size);
    content.save();
    match mark {
        Mark::Check | Mark::Cross => {
            color.stroke(content);
            content.line_width(size * 0.12).line_cap(LineCap::Round).line_join(LineJoin::Round);
            let lines: &[&[(f64, f64)]] = match mark {
                Mark::Check => &[&[(0.2, 0.5), (0.42, 0.26), (0.8, 0.76)]],
                _ => &[&[(0.22, 0.22), (0.78, 0.78)], &[(0.22, 0.78), (0.78, 0.22)]],
            };
            for line in lines {
                for (i, &(x, y)) in line.iter().enumerate() {
                    let (x, y) = at(x, y);
                    if i == 0 {
                        content.move_to(x, y)
                    } else {
                        content.line_to(x, y)
                    };
                }
            }
            content.stroke();
        }
        Mark::Circle => {
            color.fill(content);
            let (x, y) = at(0.5, 0.5);
            content.ellipse(x, y, size * 0.25, size * 0.25).fill(FillRule::NonZero);
        }
        Mark::Diamond | Mark::Square | Mark::Star => {
            color.fill(content);
            let points: Vec<(f64, f64)> = match mark {
                Mark::Diamond => vec![(0.5, 0.18), (0.82, 0.5), (0.5, 0.82), (0.18, 0.5)],
                Mark::Square => vec![(0.25, 0.25), (0.75, 0.25), (0.75, 0.75), (0.25, 0.75)],
                _ => (0..10)
                    .map(|i| {
                        let radius = if i % 2 == 0 { 0.38 } else { 0.15 };
                        let angle = std::f64::consts::PI * (0.5 + f64::from(i) / 5.0);
                        (0.5 + radius * angle.cos(), 0.48 + radius * angle.sin())
                    })
                    .collect(),
            };
            for (i, (x, y)) in points.into_iter().enumerate() {
                let (x, y) = at(x, y);
                if i == 0 {
                    content.move_to(x, y)
                } else {
                    content.line_to(x, y)
                };
            }
            content.close_path().fill(FillRule::NonZero);
        }
    }
    content.restore();
}

/// The bounding box and matrix of an appearance that is rotated
/// counterclockwise (`R`, Table 192) inside of a rectangle.
pub(crate) fn rotated(rect: Rect, rotation: i64) -> (Rect, Option<Matrix>) {
    let (w, h) = (rect.width(), rect.height());
    let matrix = |a, b, c, d, e, f| Some(Matrix { a, b, c, d, e, f });
    match rotation.rem_euclid(360) {
        90 => (Rect::from_size(h, w), matrix(0.0, 1.0, -1.0, 0.0, w, 0.0)),
        180 => (Rect::from_size(w, h), matrix(-1.0, 0.0, 0.0, -1.0, w, h)),
        270 => (Rect::from_size(h, w), matrix(0.0, -1.0, 1.0, 0.0, 0.0, h)),
        _ => (Rect::from_size(w, h), None),
    }
}

/// A default appearance string (`DA`, 12.7.4.3).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DefaultAppearance {
    operations: Vec<Operation>,
    /// Its font in the default resources.
    pub(crate) font: Name,
    /// The font size; 0 means that it depends on the field and its text.
    pub(crate) size: f64,
}

/// Operators that are allowed in text objects (Figure 9), except for those
/// that show text or need other resources than fonts and colours.
const ALLOWED: [&[u8]; 30] = [
    b"Tc", b"Tw", b"Tz", b"TL", b"Tf", b"Tr", b"Ts", b"Td", b"TD", b"Tm", b"T*", b"g", b"G", b"rg", b"RG", b"k", b"K",
    b"cs", b"CS", b"sc", b"SC", b"scn", b"SCN", b"w", b"J", b"j", b"M", b"d", b"ri", b"gs",
];

impl DefaultAppearance {
    pub(crate) fn to_bytes(font: &Name, size: f64, color: DeviceColor) -> Result<Vec<u8>> {
        let mut out = color.operator();
        out.push(b' ');
        write_object(&mut out, &Object::Name(font.clone()))?;
        out.extend_from_slice(format!(" {} Tf", crate::content::format_number(size)).as_bytes());
        Ok(out)
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self> {
        let operations = parse_content(data)?;
        if let Some(op) = operations.iter().find(|op| !ALLOWED.contains(&op.operator.as_slice())) {
            return Err(err(format!("DA shall not contain the operator {} (12.7.4.3)", op.operator_str())));
        }
        if operations.iter().filter(|op| op.operator == b"Tm").count() > 1 {
            return Err(err("DA shall contain at most one Tm operator (12.7.4.3)"));
        }
        let font = operations.iter().rev().find(|op| op.operator == b"Tf");
        match font.map(|op| op.operands.as_slice()) {
            Some([Object::Name(font), size]) => {
                let size = size.as_number().ok_or_else(|| err("the font size in DA shall be a number"))?.abs();
                Ok(Self { font: font.clone(), size, operations: operations.clone() })
            }
            _ => Err(err("DA shall select a font with Tf (12.7.4.3)")),
        }
    }

    /// The colour of text, black if the string sets none in a device colour
    /// space.
    pub(crate) fn color(&self) -> DeviceColor {
        let is_color = |op: &&Operation| matches!(op.operator.as_slice(), b"g" | b"rg" | b"k");
        let values = self.operations.iter().rev().find(is_color).map(|op| &op.operands);
        let values: Option<Vec<f64>> = values.and_then(|v| v.iter().map(Object::as_number).collect());
        values.and_then(|v| DeviceColor::from_components(&v)).map_or(DeviceColor::BLACK, DeviceColor::clamped)
    }

    /// Writes the string with the font that is used, its size, and the
    /// position of the first line.
    fn write(&self, content: &mut ContentBuilder, font: &Name, size: f64, x: f64, y: f64) {
        let mut positioned = false;
        for op in &self.operations {
            match (op.operator.as_slice(), op.operands.as_slice()) {
                (b"Tf", _) => {
                    content.font(font, size);
                }
                (b"Tm", [a, b, c, d, ..]) => {
                    let number = |o: &Object| o.as_number().unwrap_or(0.0);
                    content.text_matrix(Matrix { a: number(a), b: number(b), c: number(c), d: number(d), e: x, f: y });
                    positioned = true;
                }
                // The place of glyphs that the font moves depends on these.
                (operator @ (b"Tc" | b"Tw" | b"Ts"), [value]) => {
                    let value = value.as_number().unwrap_or(0.0);
                    match operator {
                        b"Tc" => content.character_spacing(value),
                        b"Tw" => content.word_spacing(value),
                        _ => content.text_rise(value),
                    };
                }
                // The position is determined here.
                (b"Td" | b"TD" | b"T*", _) => {}
                (operator, operands) => {
                    for operand in operands {
                        content.object(operand);
                        content.raw(b" ");
                    }
                    content.raw(operator);
                    content.raw(b"\n");
                }
            }
        }
        if !positioned {
            content.text_matrix(Matrix::translate(x, y));
        }
    }
}

/// What a field shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Shown {
    /// A single line.
    Line(String),
    /// Several lines, broken between words.
    Paragraphs(String),
    /// One character in each of so many cells.
    Comb(String, usize),
    /// Text with formats, and whether it can have several lines.
    Rich(RichText, bool),
    /// The options of a list box from the first visible one, and whether
    /// they are selected.
    List(Vec<(String, bool)>),
}

/// The background of selected options.
const SELECTED: DeviceColor = DeviceColor::Rgb(0.6, 0.75, 0.86);

/// The smallest font size that is chosen automatically.
const SMALLEST: f64 = 4.0;

/// Text in an appearance stream.
pub(crate) struct VariableText<'t> {
    pub(crate) appearance: &'t DefaultAppearance,
    pub(crate) font: &'t TextFont,
    /// The resource name of `font`.
    pub(crate) resource: &'t Name,
    pub(crate) area: Rect,
    /// The space of the border at each side.
    pub(crate) margin: f64,
    /// `Q`: 0 left, 1 centred, 2 right.
    pub(crate) alignment: i64,
}

/// Line breaks, tabs and other control characters as spaces.
fn one_line(text: &str) -> String {
    text.replace("\r\n", " ").chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// A line as it is shown.
struct Line {
    x: f64,
    y: f64,
    text: String,
    /// The direction of each character, if the line is a part of a
    /// paragraph with both directions.
    levels: Option<Vec<u8>>,
}

/// A paragraph that is broken into lines.
struct Paragraph {
    text: String,
    /// `None` if all of it runs from left to right.
    directions: Option<Directions>,
    /// The parts that stay together: how many characters and bytes they have,
    /// and their widths for font size 1.
    clusters: Vec<(usize, usize, f64)>,
}

/// A part of a paragraph that fits into a line.
struct Broken<'p> {
    paragraph: &'p Paragraph,
    bytes: std::ops::Range<usize>,
    /// The number of the first character.
    first: usize,
}

impl Broken<'_> {
    /// The line without spaces at its end.
    fn to_line(&self, font: &TextFont, start: impl Fn(f64) -> f64, y: f64, size: f64) -> Line {
        let text = self.paragraph.text.get(self.bytes.clone()).unwrap_or_default().trim_end().to_owned();
        let count = text.chars().count();
        let levels = self.paragraph.directions.as_ref().map(|d| d.line(self.first..self.first + count));
        Line { x: start(font.width(&text) * size), y, text, levels }
    }
}

impl VariableText<'_> {
    /// The area for text.
    fn inner(&self) -> Rect {
        let across = self.margin + 2.0;
        let up = self.margin + 1.0;
        Rect {
            llx: self.area.llx + across,
            lly: self.area.lly + up,
            urx: (self.area.urx - across).max(self.area.llx + across),
            ury: (self.area.ury - up).max(self.area.lly + up),
        }
    }

    /// Divides text into paragraphs and measures them.
    fn paragraphs(&self, text: &str) -> Vec<Paragraph> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let paragraph = |text: &str| {
            let text = one_line(text);
            let directions = (!self.font.is_plain(&text)).then(|| Directions::new(&text));
            let levels = directions.as_ref().map(Directions::levels).unwrap_or_default();
            let mut characters = text.chars();
            let mut clusters = Vec::new();
            for (count, width) in self.font.clusters(&text, &levels) {
                clusters.push((count, characters.by_ref().take(count).map(char::len_utf8).sum(), width));
            }
            Paragraph { text, directions, clusters }
        };
        text.split('\n').map(paragraph).collect()
    }

    /// Breaks paragraphs into lines that fit, between words where possible.
    fn lines<'p>(&self, paragraphs: &'p [Paragraph], size: f64) -> Vec<Broken<'p>> {
        let available = self.inner().width() / size;
        let mut lines = Vec::new();
        for paragraph in paragraphs {
            let mut line = Broken { paragraph, bytes: 0..0, first: 0 };
            let (mut width, mut character) = (0.0, 0);
            let mut rest = paragraph.clusters.as_slice();
            while !rest.is_empty() {
                // A word with the space after it, which may stick out at the
                // end of a line.
                let mut end = line.bytes.end;
                let mut length = 0;
                let mut is_space = false;
                while let Some((_, bytes, _)) = rest.get(length).filter(|_| !is_space) {
                    is_space = paragraph.text.get(end..end + bytes) == Some(" ");
                    end += bytes;
                    length += 1;
                }
                let (word, after) = rest.split_at(length);
                rest = after;
                let own: f64 = word[..length - usize::from(is_space)].iter().map(|cluster| cluster.2).sum();
                let mut turn = |line: &mut Broken<'p>, width: &mut f64, character: usize| {
                    let next = Broken { paragraph, bytes: line.bytes.end..line.bytes.end, first: character };
                    lines.push(std::mem::replace(line, next));
                    *width = 0.0;
                };
                if width + own > available && !line.bytes.is_empty() {
                    turn(&mut line, &mut width, character);
                }
                for (i, &(count, bytes, w)) in word.iter().enumerate() {
                    let is_last_space = is_space && i + 1 == length;
                    if !is_last_space && width + w > available && !line.bytes.is_empty() {
                        turn(&mut line, &mut width, character);
                    }
                    line.bytes.end += bytes;
                    character += count;
                    width += w;
                }
            }
            lines.push(line);
        }
        lines
    }

    /// What the cells of a comb contain, from left to right: a letter with its
    /// marks, or a syllable.
    fn combed(&self, text: &str) -> Vec<String> {
        if self.font.is_plain(text) {
            return text.chars().map(String::from).collect();
        }
        let levels = Directions::new(text).levels();
        let mut characters = text.chars();
        let mut parts = Vec::new();
        let mut at = 0;
        for (count, _) in self.font.clusters(text, &levels) {
            let part: String = characters.by_ref().take(count).collect();
            parts.push((part, levels.get(at).copied().unwrap_or(0)));
            at += count;
        }
        let order = visual_order(&parts.iter().map(|part| part.1).collect::<Vec<_>>());
        order.into_iter().filter_map(|i| parts.get(i)).map(|part| part.0.clone()).collect()
    }

    /// The font size: the given one, or the largest one that fits.
    fn size(&self, shown: &Shown) -> f64 {
        if self.appearance.size > 0.0 {
            return self.appearance.size;
        }
        let inner = self.inner();
        let height = inner.height() / self.font.line_height();
        match shown {
            Shown::Line(text) => {
                let width = self.font.width(text);
                let size = if width > 0.0 { height.min(inner.width() / width) } else { height };
                size.max(SMALLEST)
            }
            Shown::Comb(_, cells) => height.min(self.area.width() / *cells as f64).max(SMALLEST),
            Shown::List(_) => 12.0f64.min(height).max(SMALLEST),
            // Laid out by `RichLayout`.
            Shown::Rich(..) => 12.0,
            Shown::Paragraphs(text) => {
                let paragraphs = self.paragraphs(text);
                let fits = |size: f64| self.lines(&paragraphs, size).len() as f64 * self.font.line_height() * size;
                let sizes = (0..=32).map(|i| 12.0 - f64::from(i) / 4.0);
                sizes.into_iter().find(|&size| fits(size) <= inner.height()).unwrap_or(SMALLEST)
            }
        }
    }

    fn start(&self, width: f64) -> f64 {
        let inner = self.inner();
        match self.alignment {
            1 => (inner.llx + inner.urx - width) / 2.0,
            2 => inner.urx - width,
            _ => inner.llx,
        }
    }

    /// Draws a marked-content sequence `Tx` and returns whether the text
    /// fits into the field.
    pub(crate) fn draw(&self, content: &mut ContentBuilder, shown: &Shown) -> Result<bool> {
        content.begin_marked_content(&Name::from_static("Tx"), None);
        let fits = self.draw_text(content, shown);
        content.end_marked_content();
        fits
    }

    /// The same without the marked-content sequence, for captions.
    pub(crate) fn draw_text(&self, content: &mut ContentBuilder, shown: &Shown) -> Result<bool> {
        let shown = match shown {
            Shown::Line(text) => &Shown::Line(one_line(text)),
            other => other,
        };
        let size = self.size(shown);
        let inner = self.inner();
        let (ascent, leading) = (self.font.ascent * size, self.font.line_height() * size);
        // The baseline of a single line in the middle.
        let middle = (inner.lly + inner.ury - leading) / 2.0 + self.font.descent * size;
        let top = inner.ury - ascent;
        // A tolerance for rounding.
        let slack = 0.01;
        let mut fits = true;
        let mut selected = Vec::new();
        let mut lines: Vec<Line> = Vec::new();
        // Text that is too long shows its beginning.
        let visible = |text: &str, width: f64| {
            let start = self.start(width);
            let is_turned =
                width > inner.width() && !self.font.is_plain(text) && Directions::new(text).is_right_to_left();
            if is_turned { inner.urx - width } else { start.max(inner.llx) }
        };
        match shown {
            Shown::Line(text) => {
                let width = self.font.width(text) * size;
                fits = width <= inner.width() + slack && leading <= inner.height() + 2.0 + slack;
                lines.push(Line { x: visible(text, width), y: middle, text: text.clone(), levels: None });
            }
            Shown::Paragraphs(text) => {
                let paragraphs = self.paragraphs(text);
                let broken = self.lines(&paragraphs, size);
                fits = broken.len() as f64 * leading <= inner.height() + slack;
                for (i, line) in broken.iter().enumerate() {
                    lines.push(line.to_line(self.font, |width| self.start(width), top - i as f64 * leading, size));
                }
            }
            Shown::Rich(..) => return Err(err("rich text has another layout")),
            Shown::Comb(text, cells) => {
                let parts = self.combed(text);
                let count = parts.len();
                fits = count <= *cells;
                let free = cells.saturating_sub(count);
                let first = match self.alignment {
                    1 => free / 2,
                    2 => free,
                    _ => 0,
                };
                let cell = self.area.width() / (*cells).max(1) as f64;
                for (i, text) in parts.into_iter().enumerate() {
                    let x = self.area.llx + ((first + i) as f64 + 0.5) * cell - self.font.width(&text) * size / 2.0;
                    lines.push(Line { x, y: middle, text, levels: None });
                }
            }
            Shown::List(options) => {
                for (i, (text, is_selected)) in options.iter().enumerate() {
                    let y = top - i as f64 * leading;
                    if y + ascent < inner.lly {
                        break;
                    }
                    let text = one_line(text);
                    let width = self.font.width(&text) * size;
                    fits &= width <= inner.width() + slack;
                    if *is_selected {
                        selected.push(Rect::new(
                            self.area.llx + self.margin,
                            y - self.font.descent * size,
                            self.area.urx - self.margin,
                            y + ascent,
                        ));
                    }
                    lines.push(Line { x: visible(&text, width), y, text, levels: None });
                }
            }
        }
        lines.retain(|line| !line.text.is_empty());
        if lines.is_empty() && selected.is_empty() {
            return Ok(fits);
        }
        content.save();
        content.rectangle(inset(self.area, self.margin)).clip(FillRule::NonZero).end_path();
        if !selected.is_empty() {
            SELECTED.fill(content);
            for area in selected {
                content.rectangle(area);
            }
            // Black, like the initial colour: DA may not set one.
            content.fill(FillRule::NonZero).fill_gray(0.0);
        }
        if let Some(&Line { mut x, mut y, .. }) = lines.first() {
            content.begin_text();
            self.appearance.write(content, self.resource, size, x, y);
            for (i, line) in lines.iter().enumerate() {
                if i > 0 {
                    content.move_text(line.x - x, line.y - y);
                    (x, y) = (line.x, line.y);
                }
                self.font.show(content, &line.text, line.levels.as_deref())?;
            }
            content.end_text();
        }
        content.restore();
        Ok(fits)
    }
}

/// The border and appearance characteristics of a widget (Tables 168 and
/// 192) as dictionary entries.
pub(crate) fn characteristics(frame: &Frame, rotation: i64) -> Result<(Dictionary, Dictionary)> {
    let mut mk = Dictionary::new();
    if rotation != 0 {
        mk.set("R", rotation);
    }
    for (key, color) in [("BC", frame.border), ("BG", frame.background)] {
        if let Some(color) = color {
            color.check()?;
            mk.set(key, numbers(&color.components()));
        }
    }
    let bs = frame.style.to_dictionary(if frame.border.is_some() { frame.width } else { 0.0 })?;
    Ok((mk, bs))
}

/// Reads what [`characteristics`] writes. `resolve` follows references.
pub(crate) fn read_frame(
    widget: &Dictionary,
    area: Rect,
    resolve: &dyn Fn(&Object) -> Result<Object>,
) -> Result<(Frame, i64)> {
    let get = |dict: &Dictionary, key: &str| dict.get(key).map_or(Ok(Object::Null), resolve);
    let values = |dict: &Dictionary, key: &str| -> Result<Option<Vec<f64>>> {
        let Object::Array(items) = get(dict, key)? else { return Ok(None) };
        let values = items.iter().map(|o| Ok(resolve(o)?.as_number())).collect::<Result<Option<Vec<f64>>>>()?;
        Ok(Some(values.ok_or_else(|| err(format!("{key} of a widget shall contain numbers")))?))
    };
    let mk = get(widget, "MK")?.as_dictionary().cloned().unwrap_or_default();
    let bs = get(widget, "BS")?.as_dictionary().cloned().unwrap_or_default();
    let color = |key| {
        Ok::<_, Error>(values(&mk, key)?.and_then(|v| DeviceColor::from_components(&v)).map(DeviceColor::clamped))
    };
    let mut width = get(&bs, "W")?.as_number();
    if width.is_none() && bs.is_empty() {
        width = values(widget, "Border").ok().flatten().and_then(|b| b.get(2).copied());
    }
    let style = BorderStyle::from_entries(get(&bs, "S")?.as_name().map(Name::as_bytes), values(&bs, "D")?);
    let width = width.unwrap_or(1.0).max(0.0);
    let frame =
        Frame { area, background: color("BG")?, border: color("BC")?, width, style, round: false, corners: (0.0, 0.0) };
    Ok((frame, get(&mk, "R")?.as_integer().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_appearances() {
        let da = DefaultAppearance::to_bytes(&Name::from_static("F1"), 0.0, DeviceColor::Rgb(0.0, 0.0, 1.0)).unwrap();
        assert_eq!(da, b"0 0 1 rg /F1 0 Tf");
        let parsed = DefaultAppearance::parse(&da).unwrap();
        assert_eq!((parsed.font, parsed.size), (Name::from_static("F1"), 0.0));
        for bad in ["0 g", "/F1 12 Tf ET Q", "/F1 Tf", "/F1 12 Tf (a) Tj", "/F1 12 Tf 1 0 0 1 0 0 Tm 1 0 0 1 0 0 Tm"] {
            assert!(DefaultAppearance::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn text_matrices_keep_their_shape() {
        let da = DefaultAppearance::parse(b"1 0 0.2 1 5 5 Tm 0 g /F1 12 Tf").unwrap();
        let mut content = ContentBuilder::new();
        content.begin_text();
        da.write(&mut content, &Name::from_static("F2"), 9.0, 3.0, 4.0);
        content.end_text();
        assert_eq!(content.finish().unwrap(), b"BT\n1 0 0.2 1 3 4 Tm\n0 g\n/F2 9 Tf\nET\n");
    }

    #[test]
    fn rotations_fill_the_rectangle() {
        for rotation in [0, 90, 180, 270] {
            let (area, matrix) = rotated(Rect::new(10.0, 10.0, 40.0, 20.0), rotation);
            let matrix = matrix.unwrap_or(Matrix::translate(0.0, 0.0));
            let (a, b) = (matrix.apply(area.llx, area.lly), matrix.apply(area.urx, area.ury));
            let transformed = Rect::new(a.0, a.1, b.0, b.1);
            assert_eq!(transformed, Rect::from_size(30.0, 10.0), "{rotation}");
        }
    }

    #[test]
    fn frames_are_read_back() {
        let area = Rect::from_size(20.0, 10.0);
        for style in
            [BorderStyle::Solid, BorderStyle::Dashed(vec![2.0, 1.0, 4.0]), BorderStyle::Beveled, BorderStyle::Inset]
        {
            let border = Some(DeviceColor::Cmyk(0.0, 0.0, 0.0, 1.0));
            let frame = Frame {
                area,
                background: Some(DeviceColor::WHITE),
                border,
                width: 2.0,
                style,
                round: false,
                corners: (0.0, 0.0),
            };
            let (mk, bs) = characteristics(&frame, 90).unwrap();
            let widget = Dictionary::new().with("MK", mk).with("BS", bs);
            assert_eq!(read_frame(&widget, area, &|o| Ok(o.clone())).unwrap(), (frame, 90));
        }
    }
}
