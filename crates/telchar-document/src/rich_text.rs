//! Rich text strings (`RV`, `RC`) and default style strings (`DS`) of form
//! fields and annotations (ISO 32000-2 12.7.4.3). The standard takes the
//! format from the XML Forms Architecture (XFA): XHTML with few elements and
//! CSS properties.
//!
//! ```
//! use telchar_document::{Paragraph, RichText, ParagraphAlign, TextFormat};
//!
//! let text = RichText::new()
//!     .with(Paragraph::new().text("Delivery ").styled("by Friday", TextFormat::new().bold().color(200, 0, 0)))
//!     .with(Paragraph::new().aligned(ParagraphAlign::Right).text("E = mc").styled("2", TextFormat::new().superscript()));
//! assert_eq!(text.plain_text(), "Delivery by Friday\nE = mc2");
//! assert_eq!(RichText::parse(&text.to_xml()?)?, text);
//! # Ok::<(), telchar_syntax::Error>(())
//! ```

use crate::metadata::xml_escape;
use crate::structure::err;
use telchar_syntax::{Error, ErrorKind, Result};

/// Upper bound on the nesting of elements.
const MAX_DEPTH: usize = 64;
/// Upper bound on the names in [`RichText::ignored`].
const MAX_IGNORED: usize = 100;

/// How the lines of a paragraph are aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParagraphAlign {
    /// To the left.
    Left,
    /// In the middle.
    Center,
    /// To the right.
    Right,
    /// On both sides, except for the last line.
    Justify,
    /// On both sides, also the last line.
    JustifyAll,
}

/// How text is underlined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Underline {
    /// With one line.
    Single,
    /// With two lines.
    Double,
    /// With one line, but not between words.
    Words,
    /// With two lines, but not between words.
    DoubleWords,
}

/// Small text above or below the baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    /// Below the baseline, like the 2 in H₂O.
    Sub,
    /// Above the baseline, like the 2 in m².
    Super,
}

/// How characters look. What is `None` comes from the style of the field or
/// annotation.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextFormat {
    /// `font-family`: the names of fonts, the preferred one first.
    pub families: Vec<String>,
    /// `font-size` in points.
    pub size: Option<f64>,
    /// `font-weight`. Telchar knows normal and bold (600 and more).
    pub bold: Option<bool>,
    /// `font-style`
    pub italic: Option<bool>,
    /// `color`: the sRGB components.
    pub color: Option<[u8; 3]>,
    /// `text-decoration`: lines below the text.
    pub underline: Option<Underline>,
    /// `text-decoration`: a line through the text.
    pub line_through: bool,
    /// `vertical-align`: how far the baseline is raised, in points.
    pub rise: f64,
    /// Whether it is a subscript or superscript.
    pub script: Option<Script>,
}

impl TextFormat {
    /// The default format.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Prefers the font with this name.
    #[must_use]
    pub fn family(mut self, name: impl Into<String>) -> Self {
        self.families.push(name.into());
        self
    }

    /// Sets the font size.
    #[must_use]
    pub fn size(mut self, size: f64) -> Self {
        self.size = Some(size);
        self
    }

    /// Makes the text bold.
    #[must_use]
    pub fn bold(mut self) -> Self {
        self.bold = Some(true);
        self
    }

    /// Makes the text italic.
    #[must_use]
    pub fn italic(mut self) -> Self {
        self.italic = Some(true);
        self
    }

    /// Sets the sRGB colour.
    #[must_use]
    pub fn color(mut self, red: u8, green: u8, blue: u8) -> Self {
        self.color = Some([red, green, blue]);
        self
    }

    /// Underlines the text.
    #[must_use]
    pub fn underlined(mut self, underline: Underline) -> Self {
        self.underline = Some(underline);
        self
    }

    /// Strikes the text out.
    #[must_use]
    pub fn struck_out(mut self) -> Self {
        self.line_through = true;
        self
    }

    /// Makes the text a superscript.
    #[must_use]
    pub fn superscript(mut self) -> Self {
        self.script = Some(Script::Super);
        self
    }

    /// Makes the text a subscript.
    #[must_use]
    pub fn subscript(mut self) -> Self {
        self.script = Some(Script::Sub);
        self
    }

    /// This format, with gaps filled from `default`.
    pub(crate) fn or(&self, default: &Self) -> Self {
        let mut out = self.clone();
        out.families.extend(default.families.iter().cloned());
        out.size = self.size.or(default.size);
        out.bold = self.bold.or(default.bold);
        out.italic = self.italic.or(default.italic);
        out.color = self.color.or(default.color);
        out
    }

    /// The CSS declarations, without the subscript and superscript.
    fn to_css(&self) -> Result<Vec<String>> {
        let mut css = Vec::new();
        if !self.families.is_empty() {
            let mut names = Vec::new();
            for name in &self.families {
                if name.is_empty() || name.contains(['\'', '"', '\\', ';']) || name.chars().any(char::is_control) {
                    return Err(err(format!("{name:?} is no name of a font family")));
                }
                names.push(format!("'{name}'"));
            }
            css.push(format!("font-family:{}", names.join(",")));
        }
        if let Some(size) = self.size {
            if !(size.is_finite() && size > 0.0) {
                return Err(err("the font size of rich text shall be positive"));
            }
            css.push(format!("font-size:{}", points(size)));
        }
        if let Some(bold) = self.bold {
            css.push(format!("font-weight:{}", if bold { "bold" } else { "normal" }));
        }
        if let Some(italic) = self.italic {
            css.push(format!("font-style:{}", if italic { "italic" } else { "normal" }));
        }
        if let Some([r, g, b]) = self.color {
            css.push(format!("color:#{r:02X}{g:02X}{b:02X}"));
        }
        let mut decoration: Vec<&str> = match self.underline {
            None => Vec::new(),
            Some(Underline::Single) => vec!["underline"],
            Some(Underline::Double) => vec!["double"],
            Some(Underline::Words) => vec!["word"],
            Some(Underline::DoubleWords) => vec!["double", "word"],
        };
        if self.line_through {
            decoration.push("line-through");
        }
        if !decoration.is_empty() {
            css.push(format!("text-decoration:{}", decoration.join(" ")));
        }
        if !self.rise.is_finite() {
            return Err(err("the baseline of rich text shall be a finite number"));
        }
        if self.rise != 0.0 {
            css.push(format!("vertical-align:{}", points(self.rise)));
        }
        Ok(css)
    }
}

fn points(value: f64) -> String {
    format!("{}pt", crate::content::format_number(value))
}

/// Text in one format. Line feeds are line breaks within the paragraph, tabs
/// go to the next tab stop.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextRun {
    /// The text.
    pub text: String,
    /// How it looks.
    pub format: TextFormat,
}

/// A paragraph. Lengths are in points.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Paragraph {
    /// The text.
    pub runs: Vec<TextRun>,
    /// `text-align`; `None` is the alignment of the field or annotation.
    pub align: Option<ParagraphAlign>,
    /// `margin-left`
    pub left: f64,
    /// `margin-right`
    pub right: f64,
    /// `margin-top`: the space above.
    pub above: f64,
    /// `margin-bottom`: the space below.
    pub below: f64,
    /// `text-indent`: how far the first line is indented further.
    pub indent: f64,
    /// `line-height`: the distance of the baselines; `None` depends on the
    /// tallest character of each line.
    pub line_height: Option<f64>,
    /// `tab-interval`: the distance of the tab stops; `None` is half an inch.
    pub tab_interval: Option<f64>,
}

impl Paragraph {
    /// An empty paragraph.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds text in the default format.
    #[must_use]
    pub fn text(self, text: impl Into<String>) -> Self {
        self.styled(text, TextFormat::default())
    }

    /// Adds text.
    #[must_use]
    pub fn styled(mut self, text: impl Into<String>, format: TextFormat) -> Self {
        self.runs.push(TextRun { text: text.into(), format });
        self
    }

    /// Sets the alignment.
    #[must_use]
    pub fn aligned(mut self, align: ParagraphAlign) -> Self {
        self.align = Some(align);
        self
    }

    fn push(&mut self, c: char, format: &TextFormat) {
        match self.runs.last_mut() {
            Some(run) if run.format == *format => run.text.push(c),
            _ => self.runs.push(TextRun { text: c.into(), format: format.clone() }),
        }
    }

    fn to_css(&self) -> Result<String> {
        let mut css = Vec::new();
        if let Some(align) = self.align {
            css.push(format!("text-align:{}", align_name(align)));
        }
        for (key, value) in [
            ("margin-left", self.left),
            ("margin-right", self.right),
            ("margin-top", self.above),
            ("margin-bottom", self.below),
            ("text-indent", self.indent),
        ] {
            if !value.is_finite() {
                return Err(err("the margins of a paragraph shall be finite numbers"));
            }
            if value != 0.0 {
                css.push(format!("{key}:{}", points(value)));
            }
        }
        for (key, value) in [("line-height", self.line_height), ("tab-interval", self.tab_interval)] {
            if let Some(value) = value {
                if !(value.is_finite() && value > 0.0) {
                    return Err(err(format!("{key} of a paragraph shall be positive")));
                }
                css.push(format!("{key}:{}", points(value)));
            }
        }
        Ok(css.join(";"))
    }
}

fn align_name(align: ParagraphAlign) -> &'static str {
    match align {
        ParagraphAlign::Left => "left",
        ParagraphAlign::Center => "center",
        ParagraphAlign::Right => "right",
        ParagraphAlign::Justify => "justify",
        ParagraphAlign::JustifyAll => "justify-all",
    }
}

/// Text with paragraphs and formats.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RichText {
    /// The paragraphs.
    pub paragraphs: Vec<Paragraph>,
    /// The elements and style declarations that Telchar does not know, after
    /// reading. The contents of such elements are no part of the text, as
    /// the format demands. Writing leaves them out.
    pub ignored: Vec<String>,
}

impl From<&str> for RichText {
    /// Text in the default format. Every line is a paragraph.
    fn from(text: &str) -> Self {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let paragraph = |line: &str| if line.is_empty() { Paragraph::new() } else { Paragraph::new().text(line) };
        Self { paragraphs: text.split('\n').map(paragraph).collect(), ignored: Vec::new() }
    }
}

impl RichText {
    /// Without text.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a paragraph.
    #[must_use]
    pub fn with(mut self, paragraph: Paragraph) -> Self {
        self.paragraphs.push(paragraph);
        self
    }

    /// The text without formats, with a line feed between paragraphs.
    #[must_use]
    pub fn plain_text(&self) -> String {
        let text = |p: &Paragraph| p.runs.iter().map(|run| run.text.as_str()).collect::<String>();
        self.paragraphs.iter().map(text).collect::<Vec<_>>().join("\n")
    }

    /// Reads a rich text string.
    pub fn parse(xml: &str) -> Result<Self> {
        let mut reader = Reader::default();
        let mut tokens =
            XmlReader { rest: xml.trim_start_matches('\u{FEFF}'), open: Vec::new(), seen_root: false, is_empty: false };
        while let Some(token) = tokens.next()? {
            match token {
                Token::Start(name, attributes) => reader.start(&name, &attributes)?,
                Token::End => reader.end(),
                Token::Text(text) => reader.text(&text),
            }
        }
        if !tokens.seen_root {
            return Err(err("a rich text string shall be an XML document (12.7.4.3)"));
        }
        reader.end_paragraph();
        Ok(reader.out)
    }

    /// Writes the rich text string.
    pub fn to_xml(&self) -> Result<String> {
        let mut out = String::from(
            "<?xml version=\"1.0\"?><body xmlns=\"http://www.w3.org/1999/xhtml\" \
             xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xfa:contentType=\"text/html\" \
             xfa:APIVersion=\"Telchar:",
        );
        out.push_str(env!("CARGO_PKG_VERSION"));
        out.push_str("\" xfa:spec=\"2.4\">");
        for paragraph in &self.paragraphs {
            let css = paragraph.to_css()?;
            out.push_str("<p");
            push_style(&mut out, &css);
            out.push('>');
            write_runs(&mut out, paragraph)?;
            out.push_str("</p>");
        }
        out.push_str("</body>");
        Ok(out)
    }
}

fn push_style(out: &mut String, css: &str) {
    if !css.is_empty() {
        out.push_str(&format!(" style=\"{}\"", xml_escape(css)));
    }
}

/// Pieces of a run that need an element of their own.
#[derive(Clone, Copy, PartialEq)]
enum PieceKind {
    Plain,
    /// Spaces that white space compression would remove.
    Spaces,
    Break,
    Tab,
}

fn write_runs(out: &mut String, paragraph: &Paragraph) -> Result<()> {
    let characters: Vec<char> = paragraph.runs.iter().flat_map(|run| run.text.chars()).collect();
    let kind = |i: usize| {
        let edge = |c: Option<&char>| matches!(c, None | Some('\n'));
        match characters[i] {
            '\n' => PieceKind::Break,
            '\t' => PieceKind::Tab,
            ' ' => {
                let before = if i == 0 { None } else { characters.get(i - 1) };
                if edge(before) || before == Some(&' ') || edge(characters.get(i + 1)) {
                    PieceKind::Spaces
                } else {
                    PieceKind::Plain
                }
            }
            _ => PieceKind::Plain,
        }
    };
    let mut at = 0;
    for run in &paragraph.runs {
        let css = run.format.to_css()?;
        let end = at + run.text.chars().count();
        while at < end {
            let piece = kind(at);
            let length = if matches!(piece, PieceKind::Break | PieceKind::Tab) {
                1
            } else {
                (at..end).take_while(|&i| kind(i) == piece).count()
            };
            let text: String = characters[at..at + length].iter().collect();
            at += length;
            if let Some(c) =
                text.chars().find(|&c| (c.is_control() && c != '\n' && c != '\t') || c > '\u{FFFD}' && c < '\u{10000}')
            {
                return Err(err(format!("rich text cannot have the character U+{:04X}", u32::from(c))));
            }
            let mut css = css.clone();
            let content = match piece {
                PieceKind::Break => {
                    out.push_str("<br/>");
                    continue;
                }
                PieceKind::Plain => xml_escape(&text),
                PieceKind::Spaces => {
                    css.push("xfa-spacerun:yes".into());
                    "&#160;".repeat(length)
                }
                PieceKind::Tab => {
                    css.push("xfa-tab-count:1".into());
                    String::new()
                }
            };
            let content = match run.format.script {
                None => content,
                Some(Script::Sub) => format!("<sub>{content}</sub>"),
                Some(Script::Super) => format!("<sup>{content}</sup>"),
            };
            if css.is_empty() {
                out.push_str(&content);
            } else {
                out.push_str("<span");
                push_style(out, &css.join(";"));
                out.push('>');
                out.push_str(&content);
                out.push_str("</span>");
            }
        }
    }
    Ok(())
}

/// The formats inside of an element.
#[derive(Debug, Clone, Default)]
struct Scope {
    text: TextFormat,
    paragraph: Paragraph,
    /// Whether no-break spaces stand for spaces.
    spaces: bool,
    /// Tab stops to advance.
    tabs: usize,
    is_paragraph: bool,
}

#[derive(Debug, Default)]
struct Reader {
    out: RichText,
    scopes: Vec<Scope>,
    /// The depth inside of an unknown element.
    skipped: usize,
    paragraph: Option<Paragraph>,
    /// Whether white space at this place is dropped.
    after_space: bool,
    /// Whether the last character is a space that is dropped at the end of a
    /// line.
    soft_space: bool,
}

impl Reader {
    fn start(&mut self, name: &str, attributes: &[(String, String)]) -> Result<()> {
        if self.skipped > 0 {
            self.skipped += 1;
            return Ok(());
        }
        let mut scope = self.scopes.last().cloned().unwrap_or_default();
        scope.is_paragraph = false;
        scope.tabs = 0;
        match name {
            "html" | "body" | "span" => {}
            "p" => {
                self.end_paragraph();
                scope.is_paragraph = true;
            }
            "b" => scope.text.bold = Some(true),
            "i" => scope.text.italic = Some(true),
            "sub" => scope.text.script = Some(Script::Sub),
            "sup" => scope.text.script = Some(Script::Super),
            "br" => {}
            _ => {
                ignore(&mut self.out.ignored, name);
                self.skipped = 1;
                return Ok(());
            }
        }
        if let Some((_, css)) = attributes.iter().find(|(key, _)| key == "style") {
            apply_css(css, &mut scope, &mut self.out.ignored);
        }
        if name == "p" {
            self.paragraph = Some(scope.paragraph.clone());
            self.after_space = true;
            self.soft_space = false;
        } else if name == "br" {
            self.hard('\n', &scope);
            self.after_space = true;
        }
        for _ in 0..scope.tabs {
            self.hard('\t', &scope);
        }
        self.scopes.push(scope);
        Ok(())
    }

    fn end(&mut self) {
        if self.skipped > 0 {
            self.skipped -= 1;
        } else if self.scopes.pop().is_some_and(|scope| scope.is_paragraph) {
            self.end_paragraph();
        }
    }

    fn end_paragraph(&mut self) {
        self.drop_soft_space();
        self.out.paragraphs.extend(self.paragraph.take());
    }

    fn drop_soft_space(&mut self) {
        if std::mem::take(&mut self.soft_space)
            && let Some(paragraph) = &mut self.paragraph
            && let Some(run) = paragraph.runs.last_mut()
        {
            run.text.pop();
            if run.text.is_empty() {
                paragraph.runs.pop();
            }
        }
    }

    /// Adds a character that is no white space.
    fn hard(&mut self, c: char, scope: &Scope) {
        if c == '\n' {
            self.drop_soft_space();
        }
        // Text outside of paragraphs is one, too.
        if self.paragraph.is_none() {
            self.after_space = false;
        }
        let paragraph = self.paragraph.get_or_insert_with(|| scope.paragraph.clone());
        paragraph.push(c, &scope.text);
        self.after_space = false;
        self.soft_space = false;
    }

    fn text(&mut self, text: &str) {
        if self.skipped > 0 {
            return;
        }
        let scope = self.scopes.last().cloned().unwrap_or_default();
        for c in text.chars() {
            match c {
                ' ' | '\t' | '\n' | '\r' => {
                    if let Some(paragraph) = &mut self.paragraph
                        && !self.after_space
                    {
                        paragraph.push(' ', &scope.text);
                        self.after_space = true;
                        self.soft_space = true;
                    }
                }
                '\u{A0}' if scope.spaces => self.hard(' ', &scope),
                _ => self.hard(c, &scope),
            }
        }
    }
}

fn ignore(list: &mut Vec<String>, what: &str) {
    if list.len() < MAX_IGNORED && !list.iter().any(|other| other == what) {
        list.push(what.to_owned());
    }
}

/// Splits at `separator` outside of quotation marks.
fn split_quoted(text: &str, separator: impl Fn(char) -> bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut quote = None;
    let mut start = 0;
    for (i, c) in text.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if separator(c) => {
                parts.push(text[start..i].trim());
                start = i + c.len_utf8();
            }
            None => {}
        }
    }
    parts.push(text[start..].trim());
    parts.retain(|part| !part.is_empty());
    parts
}

/// A measurement in points.
fn length(value: &str) -> Option<f64> {
    let value = value.trim().to_ascii_lowercase();
    if value == "0" {
        return Some(0.0);
    }
    let (number, unit) = value.split_at_checked(value.len().checked_sub(2)?)?;
    let factor = match unit {
        "pt" => 1.0,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        _ => return None,
    };
    number.trim().parse::<f64>().ok().map(|n| n * factor).filter(|n| n.is_finite() && n.abs() < 1e6)
}

fn weight(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "normal" => Some(false),
        "bold" => Some(true),
        // Not a size in the shorthand: those have units.
        value if value.len() == 3 && value.ends_with("00") => value.parse::<u16>().ok().map(|w| w >= 600),
        _ => None,
    }
}

fn families(value: &str) -> Vec<String> {
    let unquoted = |name: &str| name.trim_matches(['\'', '"']).trim().to_owned();
    split_quoted(value, |c| c == ',').into_iter().map(unquoted).filter(|name| !name.is_empty()).collect()
}

fn color(value: &str) -> Option<[u8; 3]> {
    if let Some(hex) = value.strip_prefix('#') {
        let digits = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok().filter(|_| digits)?.to_be_bytes();
        return Some([r, g, b]);
    }
    let list = value.strip_prefix("rgb(")?.strip_suffix(')')?;
    let parts: Option<Vec<u8>> = list.split(',').map(|v| v.trim().parse().ok()).collect();
    parts?.try_into().ok()
}

/// Applies the declarations of a `style` attribute.
fn apply_css(css: &str, scope: &mut Scope, ignored: &mut Vec<String>) {
    for declaration in split_quoted(css, |c| c == ';') {
        let (key, value) = declaration.split_once(':').unwrap_or((declaration, ""));
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        if apply_property(&key, value, scope).is_none() {
            ignore(ignored, &format!("{key}:{value}"));
        }
    }
}

/// `None` if the property or its value is not known.
fn apply_property(key: &str, value: &str, scope: &mut Scope) -> Option<()> {
    let (text, paragraph) = (&mut scope.text, &mut scope.paragraph);
    let lower = value.to_ascii_lowercase();
    let positive = |value: &str| length(value).filter(|&v| v > 0.0);
    match key {
        "font-family" => text.families = Some(families(value)).filter(|f| !f.is_empty())?,
        "font-size" => text.size = Some(positive(value)?),
        "font-weight" => text.bold = Some(weight(value)?),
        "font-style" => {
            text.italic = Some(match lower.as_str() {
                "normal" => false,
                "italic" | "oblique" => true,
                _ => return None,
            });
        }
        "font-stretch" if lower == "normal" => {}
        "font" => {
            // Some programs write the size after the name of the font.
            let mut names = Vec::new();
            let (mut bold, mut italic, mut size, mut leading) = (false, false, None, None);
            for part in split_quoted(value, |c| c.is_whitespace()) {
                let (first, second) = part.split_once('/').unwrap_or((part, ""));
                let word = part.to_ascii_lowercase();
                if word == "normal" {
                } else if word == "italic" || word == "oblique" {
                    italic = true;
                } else if let Some(w) = weight(part) {
                    bold = w;
                } else if let Some(s) = positive(first) {
                    size = Some(s);
                    leading = positive(second);
                } else {
                    names.push(part);
                }
            }
            let names = families(&names.join(" "));
            if names.is_empty() && size.is_none() {
                return None;
            }
            (text.bold, text.italic) = (Some(bold), Some(italic));
            text.size = size.or(text.size);
            paragraph.line_height = leading.or(paragraph.line_height);
            if !names.is_empty() {
                text.families = names;
            }
        }
        "color" => text.color = Some(color(&lower)?),
        "text-decoration" => {
            let words: Vec<&str> = lower.split_whitespace().collect();
            if words.is_empty()
                || words.iter().any(|w| !["none", "underline", "word", "double", "line-through"].contains(w))
            {
                return None;
            }
            let has = |word: &str| words.contains(&word);
            text.line_through = has("line-through");
            text.underline = match (has("double"), has("word")) {
                (true, true) => Some(Underline::DoubleWords),
                (true, false) => Some(Underline::Double),
                (false, true) => Some(Underline::Words),
                _ => has("underline").then_some(Underline::Single),
            };
        }
        "vertical-align" => text.rise = if lower == "baseline" { 0.0 } else { length(value)? },
        "text-align" => {
            let all = [
                ParagraphAlign::Left,
                ParagraphAlign::Center,
                ParagraphAlign::Right,
                ParagraphAlign::Justify,
                ParagraphAlign::JustifyAll,
            ];
            paragraph.align = Some(all.into_iter().find(|&align| align_name(align) == lower)?);
        }
        "margin-left" => paragraph.left = length(value)?,
        "margin-right" => paragraph.right = length(value)?,
        "margin-top" => paragraph.above = length(value)?,
        "margin-bottom" => paragraph.below = length(value)?,
        "margin" => {
            let values: Vec<f64> = value.split_whitespace().map(length).collect::<Option<_>>()?;
            let (top, right, bottom, left) = match values[..] {
                [a] => (a, a, a, a),
                [v, h] => (v, h, v, h),
                [t, h, b] => (t, h, b, h),
                [t, r, b, l] => (t, r, b, l),
                _ => return None,
            };
            (paragraph.above, paragraph.right, paragraph.below, paragraph.left) = (top, right, bottom, left);
        }
        "text-indent" => paragraph.indent = length(value)?,
        "line-height" if lower == "normal" => paragraph.line_height = None,
        "line-height" => paragraph.line_height = Some(positive(value)?),
        "tab-interval" => paragraph.tab_interval = Some(positive(value)?),
        "xfa-spacerun" if lower == "yes" => scope.spaces = true,
        "xfa-tab-count" => scope.tabs = value.parse().ok().filter(|&n| n <= 100)?,
        _ => return None,
    }
    Some(())
}

/// A default style string (`DS`).
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct DefaultStyle {
    pub(crate) text: TextFormat,
    pub(crate) align: Option<ParagraphAlign>,
    pub(crate) line_height: Option<f64>,
}

impl DefaultStyle {
    /// Reads a string. Returns also the declarations that are not known.
    pub(crate) fn parse(css: &str) -> (Self, Vec<String>) {
        let (mut scope, mut ignored) = (Scope::default(), Vec::new());
        apply_css(css, &mut scope, &mut ignored);
        let Paragraph { align, line_height, .. } = scope.paragraph;
        (Self { text: scope.text, align, line_height }, ignored)
    }

    pub(crate) fn to_css(&self) -> Result<String> {
        let mut css = self.text.to_css()?;
        css.extend(self.align.map(|align| format!("text-align:{}", align_name(align))));
        Ok(css.join(";"))
    }
}

enum Token {
    /// The local name, and the attributes with their local names.
    Start(String, Vec<(String, String)>),
    End,
    Text(String),
}

/// As much of XML as rich text needs. Document type declarations are
/// errors: entities could make a short text arbitrarily long.
struct XmlReader<'x> {
    rest: &'x str,
    open: Vec<&'x str>,
    seen_root: bool,
    /// Whether the element that was opened last ended with its start tag.
    is_empty: bool,
}

fn bad_xml(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, format!("invalid rich text: {} (12.7.4.3)", message.into()))
}

fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

fn unescape(text: &str) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let (entity, after) = rest[at + 1..].split_once(';').ok_or_else(|| bad_xml("& without ;"))?;
        rest = after;
        let number = entity.strip_prefix('#').map(|n| match n.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => n.parse(),
        });
        out.push(match (entity, number) {
            ("amp", _) => '&',
            ("lt", _) => '<',
            ("gt", _) => '>',
            ("quot", _) => '"',
            ("apos", _) => '\'',
            // Only XHTML defines it, but it is common.
            ("nbsp", _) => '\u{A0}',
            (_, Some(Ok(code))) => char::from_u32(code)
                .filter(|&c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
                .ok_or_else(|| bad_xml(format!("the character reference {entity}")))?,
            _ => return Err(bad_xml(format!("the entity {entity}"))),
        });
    }
    out.push_str(rest);
    Ok(out)
}

impl<'x> XmlReader<'x> {
    fn until(&mut self, end: &str) -> Result<&'x str> {
        let (inside, rest) = self.rest.split_once(end).ok_or_else(|| bad_xml(format!("{end} is missing")))?;
        self.rest = rest;
        Ok(inside)
    }

    fn name(&mut self) -> Result<&'x str> {
        let end = self.rest.find(|c: char| c.is_whitespace() || "/>=<\"'&".contains(c)).unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        if name.is_empty() {
            return Err(bad_xml("a name is missing"));
        }
        self.rest = rest;
        Ok(name)
    }

    fn next(&mut self) -> Result<Option<Token>> {
        if std::mem::take(&mut self.is_empty) {
            self.open.pop();
            return Ok(Some(Token::End));
        }
        loop {
            if self.rest.is_empty() {
                return if self.open.is_empty() { Ok(None) } else { Err(bad_xml("an element is not closed")) };
            }
            let Some(rest) = self.rest.strip_prefix('<') else {
                let end = self.rest.find('<').unwrap_or(self.rest.len());
                let (text, rest) = self.rest.split_at(end);
                self.rest = rest;
                if self.open.is_empty() {
                    if text.trim().is_empty() {
                        continue;
                    }
                    return Err(bad_xml("text outside of the root element"));
                }
                return Ok(Some(Token::Text(unescape(text)?)));
            };
            if let Some(rest) = rest.strip_prefix('?') {
                self.rest = rest;
                self.until("?>")?;
            } else if let Some(rest) = rest.strip_prefix("!--") {
                self.rest = rest;
                self.until("-->")?;
            } else if let Some(rest) = rest.strip_prefix("![CDATA[")
                && !self.open.is_empty()
            {
                self.rest = rest;
                return Ok(Some(Token::Text(self.until("]]>")?.to_owned())));
            } else if rest.starts_with('!') {
                return Err(bad_xml("a declaration that is not allowed"));
            } else if let Some(rest) = rest.strip_prefix('/') {
                self.rest = rest;
                let name = self.name()?;
                if self.open.pop() != Some(name) || !self.until(">")?.trim().is_empty() {
                    return Err(bad_xml(format!("the end tag {name}")));
                }
                return Ok(Some(Token::End));
            } else {
                self.rest = rest;
                return self.start_tag().map(Some);
            }
        }
    }

    fn start_tag(&mut self) -> Result<Token> {
        if self.open.is_empty() && std::mem::replace(&mut self.seen_root, true) {
            return Err(bad_xml("more than one root element"));
        }
        if self.open.len() >= MAX_DEPTH {
            return Err(Error::new(
                ErrorKind::LimitExceeded,
                "the elements of a rich text string are nested too deeply",
            ));
        }
        let name = self.name()?;
        let mut attributes: Vec<(String, String)> = Vec::new();
        loop {
            self.rest = self.rest.trim_start();
            if let Some(rest) = self.rest.strip_prefix('>') {
                self.rest = rest;
                self.open.push(name);
                break;
            }
            if let Some(rest) = self.rest.strip_prefix("/>") {
                self.rest = rest;
                self.open.push(name);
                self.is_empty = true;
                break;
            }
            let key = self.name()?;
            let value = self.rest.trim_start().strip_prefix('=').map(str::trim_start);
            let value = value.ok_or_else(|| bad_xml(format!("the attribute {key} has no value")))?;
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
            let quote = quote.ok_or_else(|| bad_xml(format!("the value of {key} has no quotation marks")))?;
            self.rest = &value[1..];
            let value = self.until(if quote == '"' { "\"" } else { "'" })?;
            if value.contains('<') {
                return Err(bad_xml(format!("the value of {key} contains <")));
            }
            attributes.push((local(key).to_owned(), unescape(value)?));
        }
        Ok(Token::Start(local(name).to_owned(), attributes))
    }
}
