//! Text: embedded fonts as Type 0 fonts with a CIDFontType2 (TrueType
//! outlines) or CIDFontType0 (CFF outlines) descendant (ISO 32000-2 9.7), for
//! horizontal and vertical writing (see [`crate::type3`] for Type 3 fonts), font descriptors (9.8), embedded subsets (9.9), ToUnicode CMaps
//! (9.10.3) and the text operators (9.3, 9.4).

use crate::color_glyph::{ColorCode, ColorFonts};
use crate::content::ContentBuilder;
use crate::drawing::DrawnFont;
use crate::marked::SpanProperties;
use crate::simple_font::{SimpleFont, free_code};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::{Arc, OnceLock};
use telchar_filters::flate_stream;
use telchar_fonts::{
    Cff, Font, Need, Outlines, Placement, Shaping, is_combining_mark, is_invisible, subset, subset_with_layout,
};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result, Stream};

/// A font registered with a [`crate::DocumentBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontId(pub(crate) usize);

/// Text mapped to glyphs, ready for the text-showing operators.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapedText {
    /// Glyph indices.
    pub glyphs: Vec<u16>,
    /// The character codes shown for each glyph. Normally equal to the
    /// glyph index; different when one glyph stands for several characters,
    /// so that every code maps to exactly one Unicode value (14.8.2.6).
    pub codes: Vec<u16>,
    /// Advance of each glyph in the direction of writing, to the right or
    /// down, in glyph space (1/1000 text space units, 9.2.4).
    pub advances: Vec<f64>,
    /// Kerning after each glyph in glyph space units (negative tightens);
    /// shown as `TJ` adjustments.
    pub kerning: Vec<f64>,
    /// How far each glyph is moved to the right and up in glyph space,
    /// without effect on the glyphs after it, as for marks on letters. Empty
    /// if none is. Glyphs are moved up with the text rise (9.3.7), for which
    /// the font size of [`ContentBuilder::font`] counts.
    pub offsets: Vec<(f64, f64)>,
    /// Whether this is for vertical writing. Such text needs the font
    /// resource from [`crate::DocumentBuilder::vertical_font_object`].
    pub vertical: bool,
    /// Whether the codes have one byte instead of two, as in simple fonts
    /// and Type 3 fonts.
    pub single_byte: bool,
    /// Groups of glyphs that show a text only together, as ranges of
    /// `glyphs`, with that text. They are shown as marked content with
    /// `ActualText` (14.9.4).
    pub replacements: Vec<(Range<usize>, String)>,
    /// For text from right to left: its words in the order of reading, as
    /// ranges of `glyphs`, which begin at the left end. They are shown in
    /// this order as marked content with the tag `ReversedChars`
    /// (14.8.2.5.3).
    pub reversed_words: Vec<Range<usize>>,
    /// The glyphs that are spaces between words (U+0020 and U+00A0), as
    /// indices into `glyphs`, for [`ShapedText::justified`].
    pub spaces: Vec<usize>,
    /// Which glyphs have colours of their own, by their place. `codes` has
    /// their outlines.
    pub colored: BTreeMap<usize, ColorCode>,
}

const ONLY_PICTURES: &str =
    "the font has only a picture of a glyph; draw the text with draw_text or draw_shaped_text, which show it";

impl ShapedText {
    /// The text with wider or narrower spaces between the words, so that it
    /// is `width` wide at font size `size`, as for a line of a justified
    /// paragraph. A text without spaces, or with a width or size that is not
    /// a usable number, stays as it is.
    ///
    /// The operator for word spacing (`Tw`) has no effect on fonts with codes
    /// of two bytes (9.3.3); this changes the kerning after the spaces.
    ///
    /// ```
    /// use telchar_document::{DocumentBuilder, PageBuilder, Rect};
    ///
    /// # fn main() -> telchar_syntax::Result<()> {
    /// # let program = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
    /// let mut doc = DocumentBuilder::new();
    /// let font = doc.add_font(&program[..])?;
    /// let line = doc.shape(font, "a line of a paragraph")?.justified(11.0, 150.0);
    /// let mut page = PageBuilder::new(Rect::a4());
    /// let width = page.draw_shaped_text(&mut doc, font, 11.0, 72.0, 700.0, &line)?;
    /// assert!((width - 150.0).abs() < 0.01);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn justified(mut self, size: f64, width: f64) -> Self {
        let extra = (width * 1000.0 / size - self.width_units()) / self.spaces.len() as f64;
        if extra.is_finite() {
            for &space in &self.spaces {
                if let Some(kerning) = self.kerning.get_mut(space) {
                    *kerning = round3(*kerning + extra);
                }
            }
        }
        self
    }

    /// The text without kerning, for operators that cannot show it
    /// ([`ContentBuilder::show_next_line`]). Marks are then where their own
    /// metrics put them.
    #[must_use]
    pub fn without_kerning(mut self) -> Self {
        self.kerning.fill(0.0);
        self.offsets.clear();
        self
    }

    /// Total advance in glyph space units (1/1000 em): the width, or the
    /// height of vertical text.
    #[must_use]
    pub fn width_units(&self) -> f64 {
        // The sum of nothing is -0, which the last 0 makes positive.
        self.advances.iter().sum::<f64>() + self.kerning.iter().sum::<f64>() + 0.0
    }

    /// Whether any kerning adjustment is non-zero.
    #[must_use]
    pub fn is_kerned(&self) -> bool {
        self.kerning.iter().any(|&k| k != 0.0)
    }

    /// How far a glyph is moved to the right and up.
    fn offset(&self, glyph: usize) -> (f64, f64) {
        self.offsets.get(glyph).copied().unwrap_or_default()
    }

    /// Width, or height of vertical text, in text space units for font size `size`, ignoring character
    /// spacing, word spacing and horizontal scaling (9.4.4).
    #[must_use]
    pub fn width(&self, size: f64) -> f64 {
        self.width_units() * size / 1000.0
    }

    /// The string operand: 2-byte big-endian character codes (9.7.5), or
    /// single bytes.
    #[must_use]
    pub fn encoded(&self) -> PdfString {
        self.string(&self.codes)
    }

    fn string(&self, codes: &[u16]) -> PdfString {
        if self.single_byte {
            return PdfString::literal(codes.iter().map(|g| g.to_be_bytes()[1]).collect::<Vec<u8>>());
        }
        PdfString::hex(codes.iter().flat_map(|g| g.to_be_bytes()).collect::<Vec<u8>>())
    }
}

/// The places of spaces in a text with one glyph for each character.
pub(crate) fn spaces(text: impl Iterator<Item = char>) -> Vec<usize> {
    text.enumerate().filter(|(_, c)| matches!(c, ' ' | '\u{A0}')).map(|(i, _)| i).collect()
}

/// How text is shaped if nobody asked for it. Letters with marks get no
/// ligatures, like the text without marks next to them, unless characters such
/// as joiners ask for them.
fn plain_shaping(need: Need, text: &str) -> Shaping {
    let shaping = Shaping::default();
    let asks = |c: char| !is_combining_mark(c) && Need::of(c.encode_utf8(&mut [0; 4])) == Need::Marks;
    if need > Need::Marks || text.chars().any(asks) {
        return shaping;
    }
    shaping.with_feature(b"liga", 0).with_feature(b"clig", 0).with_feature(b"calt", 0)
}

/// The same for vertical text, if it needs rules.
fn vertical_shaping(text: &str) -> Option<Shaping> {
    let need = Need::of(text);
    matches!(need, Need::Marks | Need::Rules).then(|| Shaping { vertical: true, ..plain_shaping(need, text) })
}

/// Shapes a run. The result has no codes yet; with it comes the text that each
/// glyph stands for.
pub(crate) fn shape_run(font: &Font, text: &str, shaping: &Shaping, kern: bool) -> Result<(ShapedText, Vec<String>)> {
    let vertical = shaping.vertical;
    let without_kerning = shaping.clone().with_feature(b"kern", 0).with_feature(b"vkrn", 0);
    let mut run = font.shape(text, if kern { shaping } else { &without_kerning })?;
    // Vertical text runs down in every script; other text is shown from
    // left to right.
    let backwards = run.right_to_left && !vertical;
    if backwards {
        run.clusters.reverse();
    }
    let (mut replacements, mut reversed_words) = (Vec::new(), Vec::new());
    let mut word = 0;
    let (mut glyphs, mut texts, mut spaces) = (Vec::new(), Vec::new(), Vec::new());
    let mut placements: Vec<Placement> = Vec::new();
    for cluster in &run.clusters {
        let part = text.get(cluster.text.clone()).unwrap_or_default();
        let start = glyphs.len();
        if matches!(part, " " | "\u{A0}") {
            spaces.push(start);
        }
        let mut add = |g: u16, part: &str| {
            glyphs.push(g);
            texts.push(part.to_owned());
        };
        // Glyphs that stand for nothing have a WORD JOINER.
        let parts = |i: usize| match cluster.characters.get(i) {
            Some(own) if !own.is_empty() => own.as_str(),
            _ => "\u{2060}",
        };
        if backwards {
            cluster.glyphs.iter().enumerate().rev().for_each(|(i, &g)| add(g, parts(i)));
            placements.extend(cluster.placements.iter().rev());
        } else {
            cluster.glyphs.iter().enumerate().for_each(|(i, &g)| add(g, parts(i)));
            placements.extend(&cluster.placements);
        }
        if cluster.characters.concat() != part && !backwards {
            replacements.push((start..glyphs.len(), part.to_owned()));
        }
        // White space is only at the ends of strings (14.8.2.5.3). At
        // the right end, MuPDF finds it, too.
        if backwards && part.chars().any(char::is_whitespace) {
            reversed_words.push(word..glyphs.len());
            word = glyphs.len();
        }
    }
    if backwards {
        reversed_words.push(word..glyphs.len());
        reversed_words.retain(|w| !w.is_empty());
        reversed_words.reverse();
    }
    let scale = 1000.0 / f64::from(font.metrics().units_per_em);
    let units = |value: i32| round3(f64::from(value) * scale);
    // Glyphs move by their widths; the rest is kerning.
    let natural = |g: u16| if vertical { font.vertical_advance(g) } else { font.advance(g) };
    let mut kerning: Vec<f64> =
        glyphs.iter().zip(&placements).map(|(&g, at)| units(at.advance - i32::from(natural(g)))).collect();
    let advances = glyphs.iter().map(|&g| units(i32::from(natural(g)))).collect();
    let mut offsets: Vec<(f64, f64)> = placements.iter().map(|at| (units(at.x), units(at.y))).collect();
    // Letters that only move along the line are kerned on both sides.
    for i in 1..offsets.len() {
        if !placements[i].is_attached && offsets[i].1 == 0.0 {
            let (x, _) = std::mem::take(&mut offsets[i]);
            kerning[i - 1] = round3(kerning[i - 1] + x);
            kerning[i] = round3(kerning[i] - x);
        }
    }
    if offsets.iter().all(|&offset| offset == (0.0, 0.0)) {
        offsets.clear();
    }
    let shaped = ShapedText {
        colored: BTreeMap::new(),
        glyphs,
        codes: Vec::new(),
        advances,
        kerning,
        offsets,
        vertical,
        single_byte: false,
        replacements,
        reversed_words,
        spaces,
    };
    Ok((shaped, texts))
}

/// A font embedded in the document being built.
#[derive(Debug, Clone)]
pub(crate) struct EmbeddedFont {
    pub(crate) font: Font,
    /// The Type 0 font dictionary (reserved when the font is added).
    pub(crate) id: ObjectId,
    /// Whether this is a simple font (9.6), whose codes have one byte.
    simple: bool,
    /// The fonts for glyphs with colours; `None` if there are none or they are
    /// not wanted.
    pub(crate) color: Option<ColorFonts>,
    /// Used character codes: glyph and the text it represents.
    used: BTreeMap<u16, (u16, String)>,
    /// Codes assigned to further texts of an already used glyph. In simple
    /// fonts, all codes.
    aliases: BTreeMap<(u16, String), u16>,
    /// The codes of glyphs that are moved in vertical text, such as marks on
    /// letters: by how much in thousandths of the size, to the right and up.
    moved: BTreeMap<(u16, String, [i64; 2]), u16>,
    /// The Type 0 font dictionary for vertical writing, if it is used.
    vertical_id: Option<ObjectId>,
    /// The codes used in vertical text.
    vertical: BTreeSet<u16>,
    /// The metadata stream of the font program.
    pub(crate) metadata: Option<ObjectId>,
    /// The characters for which the program keeps the rules of shaping, so
    /// that others can type with it. Empty for other fonts.
    pub(crate) typed: BTreeSet<char>,
    /// The font for drawing pages that are not written, until further
    /// glyphs are used.
    pub(crate) drawn: OnceLock<Vec<(ObjectId, Arc<DrawnFont>)>>,
}

impl EmbeddedFont {
    pub(crate) fn new(font: Font, id: ObjectId) -> Result<Self> {
        if !font.permissions().allows_embedding() {
            return Err(Error::new(
                ErrorKind::InvalidDocument,
                "the font's licence (OS/2 fsType) does not permit embedding (9.9)",
            ));
        }
        Ok(Self {
            color: font.has_color().then(ColorFonts::default),
            font,
            id,
            simple: false,
            used: BTreeMap::new(),
            aliases: BTreeMap::new(),
            moved: BTreeMap::new(),
            vertical_id: None,
            vertical: BTreeSet::new(),
            metadata: None,
            typed: BTreeSet::new(),
            drawn: OnceLock::new(),
        })
    }

    /// The font dictionaries.
    pub(crate) fn ids(&self) -> impl Iterator<Item = ObjectId> {
        std::iter::once(self.id).chain(self.vertical_id)
    }

    /// A font with codes of one byte (see [`crate::simple_font`]).
    pub(crate) fn simple(font: Font, id: ObjectId) -> Result<Self> {
        Ok(Self { simple: true, ..Self::new(font, id)? })
    }

    /// What [`crate::simple_font`] needs, if this is a simple font.
    pub(crate) fn as_simple(&self) -> Option<SimpleFont<'_>> {
        let codes = self.used.iter().filter_map(|(&code, what)| Some((u8::try_from(code).ok()?, what.clone())));
        self.simple.then(|| SimpleFont {
            font: &self.font,
            codes: codes.collect(),
            metadata: self.metadata,
            editable: false,
        })
    }

    fn scale(&self) -> f64 {
        1000.0 / f64::from(self.font.metrics().units_per_em)
    }

    pub(crate) fn glyph_width(&self, glyph: u16) -> f64 {
        round3(f64::from(self.font.advance(glyph)) * self.scale())
    }

    /// The Type 0 font dictionary for vertical writing.
    pub(crate) fn vertical_id(&mut self, reserve: impl FnOnce() -> ObjectId) -> ObjectId {
        if self.vertical_id.is_none() {
            self.drawn = OnceLock::new();
        }
        *self.vertical_id.get_or_insert_with(reserve)
    }

    /// The character code for glyph `g` standing for `text`. The glyph index is
    /// used unless it already represents another character (for example
    /// HYPHEN-MINUS and SOFT HYPHEN sharing a glyph, 14.8.2.3); then a code
    /// after the last glyph index is assigned.
    pub(crate) fn code_for(&mut self, g: u16, text: &str) -> Result<u16> {
        // Most characters were used before, with the glyph index as the code.
        if !self.simple && self.used.get(&g).is_some_and(|(glyph, known)| *glyph == g && known == text) {
            return Ok(g);
        }
        let what = (g, text.to_owned());
        if let Some(&code) = self.aliases.get(&what) {
            return Ok(code);
        }
        if self.simple {
            let code = free_code(text, |code| self.used.contains_key(&code.into())).map(u16::from);
            let code = code.ok_or_else(|| {
                Error::new(
                    ErrorKind::LimitExceeded,
                    "a simple font has codes for at most 255 glyphs (9.6); use add_font",
                )
            })?;
            self.aliases.insert(what.clone(), code);
            self.assign(code, what);
            return Ok(code);
        }
        match self.used.get(&g) {
            None => {
                self.assign(g, what);
                return Ok(g);
            }
            Some(existing) if *existing == what => return Ok(g),
            Some(_) => {}
        }
        let code = self.further_code()?;
        self.aliases.insert(what.clone(), code);
        self.assign(code, what);
        Ok(code)
    }

    /// The code of a glyph that is moved in vertical text.
    fn moved_code(&mut self, glyph: u16, text: &str, (x, y): (f64, f64)) -> Result<u16> {
        let key = (glyph, text.to_owned(), [x, y].map(|v| v.round() as i64));
        if let Some(&code) = self.moved.get(&key) {
            return Ok(code);
        }
        let code = self.further_code()?;
        self.moved.insert(key, code);
        self.assign(code, (glyph, text.to_owned()));
        Ok(code)
    }

    /// A code that is not the number of the glyph.
    fn further_code(&self) -> Result<u16> {
        // Large fonts have no codes after the last glyph. There, the last
        // unused code is taken, unless the whole font is embedded.
        let further = self.aliases.len() + self.moved.len();
        let after = u16::try_from(usize::from(self.font.num_glyphs()) + further).ok();
        let code = match after.filter(|code| !self.used.contains_key(code)) {
            None if !self.font.permissions().no_subsetting() => {
                (1..=u16::MAX).rev().find(|code| !self.used.contains_key(code))
            }
            after => after,
        };
        code.ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "no free character codes left in the font"))
    }

    fn assign(&mut self, code: u16, what: (u16, String)) {
        self.used.insert(code, what);
        self.drawn = OnceLock::new();
    }

    fn use_vertically(&mut self, code: u16) {
        if self.vertical.insert(code) {
            self.drawn = OnceLock::new();
        }
    }

    /// The used glyphs, without duplicates.
    fn glyphs(&self) -> BTreeSet<u16> {
        self.used.values().map(|(g, _)| *g).collect()
    }

    /// The same for a text with one glyph for each character.
    fn colors_of(&mut self, glyphs: &[u16], text: &str) -> Result<BTreeMap<usize, ColorCode>> {
        if !self.font.has_color() {
            return Ok(BTreeMap::new());
        }
        self.color_codes(glyphs, &text.chars().map(String::from).collect::<Vec<_>>())
    }

    /// Finds the glyphs with colours, and what could not be seen.
    fn color_codes(&mut self, glyphs: &[u16], texts: &[String]) -> Result<BTreeMap<usize, ColorCode>> {
        let mut out = BTreeMap::new();
        let only_pictures = self.font.has_only_pictures();
        for (i, (&glyph, text)) in glyphs.iter().zip(texts).enumerate() {
            let code = match &mut self.color {
                Some(fonts) => fonts.code(&self.font, glyph, text)?,
                None => None,
            };
            if let Some(mut code) = code {
                let origin = f64::from(self.font.vertical_origin(glyph)?) * self.scale();
                code.back = round3(self.glyph_width(glyph) / 2.0);
                code.origin = [code.back, round3(origin)];
                out.insert(i, code);
            } else if only_pictures && text.chars().any(|c| !c.is_whitespace() && !is_invisible(c)) {
                let message =
                    format!("the font {} has only pictures, and none that can stand for {text:?}", self.base_name());
                return Err(Error::new(ErrorKind::InvalidContent, message));
            }
        }
        Ok(out)
    }

    /// Maps `text` to glyphs and records them. Characters the font does not
    /// cover are an error rather than a silent `.notdef`.
    pub(crate) fn shape(&mut self, text: &str, kern: bool) -> Result<ShapedText> {
        let mut glyphs = Vec::with_capacity(text.len());
        let mut codes = Vec::with_capacity(text.len());
        let mut advances = Vec::with_capacity(text.len());
        for c in text.chars() {
            let g = self.glyph(c)?;
            codes.push(self.code_for(g, c.encode_utf8(&mut [0; 4]))?);
            glyphs.push(g);
            advances.push(self.glyph_width(g));
        }
        let kerning = self.kerning_for(&glyphs, kern);
        let colored = self.colors_of(&glyphs, text)?;
        Ok(ShapedText {
            colored,
            glyphs,
            codes,
            advances,
            kerning,
            offsets: Vec::new(),
            vertical: false,
            single_byte: self.simple,
            replacements: Vec::new(),
            reversed_words: Vec::new(),
            spaces: spaces(text.chars()),
        })
    }

    /// The same for horizontal text of any script: what needs the rules of the
    /// font or runs from right to left is shaped by them.
    pub(crate) fn shape_plain(&mut self, text: &str, kern: bool) -> Result<ShapedText> {
        match Need::of(text) {
            Need::Nothing => self.shape(text, kern),
            need => self.shape_with(text, &plain_shaping(need, text), kern),
        }
    }

    /// Width of horizontal text at size 1000, without recording glyphs.
    pub(crate) fn measure(&self, text: &str, kern: bool) -> Result<f64> {
        let need = Need::of(text);
        if need != Need::Nothing {
            return Ok(shape_run(&self.font, text, &plain_shaping(need, text), kern)?.0.width_units());
        }
        let glyphs = text.chars().map(|c| self.glyph(c)).collect::<Result<Vec<u16>>>()?;
        let advances: f64 = glyphs.iter().map(|&g| self.glyph_width(g)).sum();
        let kerning: f64 = self.kerning_for(&glyphs, kern).iter().sum();
        // The sum of nothing is -0, which the last 0 makes positive.
        Ok(advances + kerning + 0.0)
    }

    /// Makes a glyph available for text that is not known yet.
    pub(crate) fn add_glyph(&mut self, glyph: u16, text: &str) -> Result<u16> {
        match self.used.get(&glyph) {
            Some((known, _)) if *known == glyph => Ok(glyph),
            _ => self.code_for(glyph, text),
        }
    }

    /// The text of a code that is in use.
    pub(crate) fn text_of(&self, code: u16) -> Option<&str> {
        self.used.get(&code).map(|(_, text)| text.as_str())
    }

    /// The same for vertical writing, with the vertical forms of glyphs.
    pub(crate) fn shape_vertical(&mut self, text: &str, kern: bool) -> Result<ShapedText> {
        self.require_vertical()?;
        if let Some(shaping) = vertical_shaping(text) {
            return self.shape_with(text, &shaping, kern);
        }
        let mut glyphs = Vec::with_capacity(text.len());
        let mut codes = Vec::with_capacity(text.len());
        for c in text.chars() {
            let g = self.font.vertical_form(self.glyph(c)?);
            let code = self.code_for(g, c.encode_utf8(&mut [0; 4]))?;
            self.use_vertically(code);
            codes.push(code);
            glyphs.push(g);
        }
        let advances = glyphs.iter().map(|&g| self.glyph_height(g)).collect();
        let kerning = self.vertical_kerning_for(&glyphs, kern);
        let colored = self.colors_of(&glyphs, text)?;
        Ok(ShapedText {
            colored,
            glyphs,
            codes,
            advances,
            kerning,
            offsets: Vec::new(),
            vertical: true,
            single_byte: false,
            replacements: Vec::new(),
            reversed_words: Vec::new(),
            spaces: spaces(text.chars()),
        })
    }

    /// Whether glyphs with colours are shown with them.
    pub(crate) fn set_color(&mut self, colors: bool) {
        if !colors {
            self.color = None;
        } else if self.color.is_none() && self.font.has_color() {
            self.color = Some(ColorFonts::default());
        }
    }

    /// Simple fonts have only one writing mode (9.7.1).
    pub(crate) fn require_vertical(&self) -> Result<()> {
        if self.simple {
            return Err(Error::new(ErrorKind::InvalidContent, "simple fonts have no vertical writing mode (9.7.1)"));
        }
        Ok(())
    }

    /// Maps `text` to glyphs with the substitutions of the font.
    pub(crate) fn shape_with(&mut self, text: &str, shaping: &Shaping, kern: bool) -> Result<ShapedText> {
        let vertical = shaping.vertical;
        if vertical {
            self.require_vertical()?;
        }
        let (mut shaped, texts) = shape_run(&self.font, text, shaping, kern)?;
        if self.font.has_color() {
            shaped.colored = self.color_codes(&shaped.glyphs, &texts)?;
        }
        for (i, (&glyph, text)) in shaped.glyphs.iter().zip(&texts).enumerate() {
            let offset = shaped.offset(i);
            let code = if vertical && offset != (0.0, 0.0) && !shaped.colored.contains_key(&i) {
                // No operator moves a glyph to the side in vertical text, but
                // the metrics of its code can.
                self.moved_code(glyph, text, offset)?
            } else {
                self.code_for(glyph, text)?
            };
            if vertical && let Some(colored) = shaped.colored.get_mut(&i) {
                colored.origin = [colored.origin[0] - offset.0, colored.origin[1] - offset.1];
                colored.back += offset.0;
            }
            if vertical {
                self.use_vertically(code);
            }
            shaped.codes.push(code);
        }
        if vertical {
            shaped.offsets.clear();
        }
        shaped.single_byte = self.simple;
        Ok(shaped)
    }

    /// The glyph of a character, or an error if the font does not have it.
    pub(crate) fn glyph(&self, c: char) -> Result<u16> {
        self.font.text_glyph(c).ok_or_else(|| {
            let hint = if c.is_control() { "; a text is one line without control characters" } else { "" };
            Error::new(
                ErrorKind::InvalidContent,
                format!("character U+{:04X} is not in font {}{hint}", u32::from(c), self.base_name()),
            )
        })
    }

    /// The height of vertical text at size 1000, without recording glyphs.
    pub(crate) fn measure_vertical(&self, text: &str, kern: bool) -> Result<f64> {
        self.require_vertical()?;
        if let Some(shaping) = vertical_shaping(text) {
            return Ok(shape_run(&self.font, text, &shaping, kern)?.0.width_units());
        }
        let glyphs = text.chars().map(|c| Ok(self.font.vertical_form(self.glyph(c)?))).collect::<Result<Vec<u16>>>()?;
        let kerning: f64 = self.vertical_kerning_for(&glyphs, kern).iter().sum();
        Ok(glyphs.iter().map(|&g| self.glyph_height(g)).sum::<f64>() + kerning)
    }

    /// How far vertical text moves down after a glyph.
    fn glyph_height(&self, glyph: u16) -> f64 {
        round3(f64::from(self.font.vertical_advance(glyph)) * self.scale())
    }

    fn vertical_kerning_for(&self, glyphs: &[u16], kern: bool) -> Vec<f64> {
        let between = |pair: &[u16]| round3(f64::from(self.font.vertical_kerning(pair[0], pair[1])) * self.scale());
        let mut kerning: Vec<f64> = glyphs.windows(2).map(|pair| if kern { between(pair) } else { 0.0 }).collect();
        kerning.resize(glyphs.len(), 0.0);
        kerning
    }

    pub(crate) fn kerning_for(&self, glyphs: &[u16], kern: bool) -> Vec<f64> {
        let scale = self.scale();
        (0..glyphs.len())
            .map(|i| match glyphs.get(i + 1) {
                Some(&next) if kern => round3(f64::from(self.font.kerning(glyphs[i], next)) * scale),
                _ => 0.0,
            })
            .collect()
    }

    pub(crate) fn base_name(&self) -> String {
        base_font_name(&self.font)
    }

    /// Six uppercase letters derived from the font name, the glyph set and
    /// `salt` (9.9.2). The builder varies `salt` until tags are unique.
    pub(crate) fn subset_tag(&self, salt: u64) -> String {
        subset_tag(&self.font, &self.glyphs(), salt)
    }

    /// Writes the font program, descriptor, CIDFont and ToUnicode CMap
    /// through `add` and returns the Type 0 font dictionaries: one for each
    /// writing mode, with the same descendant.
    pub(crate) fn finish(
        &self,
        tag: &str,
        compress: bool,
        mut add: impl FnMut(IndirectBody) -> ObjectId,
    ) -> Result<Vec<(ObjectId, Dictionary)>> {
        let stream = |dict: Dictionary, data: &[u8]| -> IndirectBody {
            if compress { flate_stream(dict, data).into() } else { Stream::new(dict, data.to_vec()).into() }
        };
        let used = self.glyphs();
        let cff = self.font.outlines() == Outlines::Cff;
        // Fonts that forbid subsetting are embedded with all glyphs and
        // therefore carry no subset tag (9.9.2).
        let whole = self.font.permissions().no_subsetting();
        let base = if whole { self.base_name() } else { format!("{tag}+{}", self.base_name()) };
        // Table 124 / 125: FontFile2 (with Length1) for TrueType outlines,
        // FontFile3 /CIDFontType0C for CFF outlines.
        let (file_key, mut file_dict, program) = if cff {
            let mut cids: BTreeMap<u16, u16> = self.used.iter().map(|(&code, (g, _))| (code, *g)).collect();
            if whole {
                for g in 0..self.font.num_glyphs() {
                    cids.entry(g).or_insert(g);
                }
            }
            let table = self.font.table(b"CFF ").unwrap_or_default();
            let program = Cff::parse(table)?.subset(&base, self.font.metrics().units_per_em, &cids)?;
            ("FontFile3", Dictionary::new().with("Subtype", Object::name("CIDFontType0C")), program)
        } else {
            let program = if self.typed.is_empty() {
                subset(&self.font, &used)?
            } else {
                subset_with_layout(&self.font, &used, &self.typed)?
            };
            ("FontFile2", Dictionary::new().with("Length1", program.len()), program)
        };
        if let Some(metadata) = self.metadata {
            file_dict.set("Metadata", metadata);
        }
        let base_name = Name::new(base.clone().into_bytes())?;
        let font_file = add(stream(file_dict, &program));
        let latin = self.used.values().all(|(_, text)| text.chars().all(is_standard_latin));
        let descriptor_id = add(descriptor(&self.font, &base_name, latin).with(file_key, font_file).into());

        // 9.7.4.2: CIDs are character codes. The charset of the CFF program
        // maps them to glyphs; TrueType needs CIDToGIDMap: the identity, or a
        // stream if several CIDs share a glyph.
        let mut cid_font = Dictionary::new()
            .with("Type", Object::name("Font"))
            .with("Subtype", Object::name(if cff { "CIDFontType0" } else { "CIDFontType2" }))
            .with("BaseFont", base_name.clone())
            .with(
                "CIDSystemInfo",
                Dictionary::new()
                    .with("Registry", PdfString::literal(b"Adobe".to_vec()))
                    .with("Ordering", PdfString::literal(b"Identity".to_vec()))
                    .with("Supplement", 0),
            )
            .with("FontDescriptor", descriptor_id)
            // An integer before PDF 2.0. W has every glyph that is shown.
            .with("DW", crate::geometry::number(self.glyph_width(0).round()))
            .with("W", self.widths_array());
        self.set_vertical_metrics(&mut cid_font)?;
        if !cff && self.aliases.is_empty() && self.moved.is_empty() {
            cid_font.set("CIDToGIDMap", Object::name("Identity"));
        } else if !cff {
            let last = self.used.keys().next_back().copied().unwrap_or(0);
            let mut map = vec![0; (usize::from(last) + 1) * 2];
            for (&code, (g, _)) in &self.used {
                let at = usize::from(code) * 2;
                map[at..at + 2].copy_from_slice(&g.to_be_bytes());
            }
            cid_font.set("CIDToGIDMap", add(stream(Dictionary::new(), &map)));
        }
        let cid_font_id = add(cid_font.into());

        let characters = self.used.iter().map(|(&code, (_, text))| (code, text.as_str()));
        let to_unicode = add(stream(Dictionary::new(), unicode_cmap(characters, 2).as_bytes()));

        // The identity, so that codes are CIDs. For Type 0 CIDFonts, the
        // name of the CMap is a part of the name (Table 119).
        let type0 = |cmap: &'static str| -> Result<Dictionary> {
            let name = if cff { Name::new(format!("{base}-{cmap}").into_bytes())? } else { base_name.clone() };
            Ok(Dictionary::new()
                .with("Type", Object::name("Font"))
                .with("Subtype", Object::name("Type0"))
                .with("BaseFont", name)
                .with("Encoding", Object::name(cmap))
                .with("DescendantFonts", Object::Array(vec![cid_font_id.into()]))
                .with("ToUnicode", to_unicode))
        };
        let mut fonts = vec![(self.id, type0("Identity-H")?)];
        if let Some(id) = self.vertical_id {
            fonts.push((id, type0("Identity-V")?));
        }
        Ok(fonts)
    }

    /// `DW2` and `W2` (9.7.4.3) for the glyphs of vertical text. The most
    /// frequent metrics are the default.
    fn set_vertical_metrics(&self, cid_font: &mut Dictionary) -> Result<()> {
        let mut metrics: BTreeMap<u16, (i16, u16)> = BTreeMap::new();
        let mut frequency: BTreeMap<(i16, u16), usize> = BTreeMap::new();
        let moved: BTreeMap<u16, [i64; 2]> = self.moved.iter().map(|((.., offset), code)| (*code, *offset)).collect();
        for code in &self.vertical {
            let Some((g, _)) = self.used.get(code) else { continue };
            let value = (self.font.vertical_origin(*g)?, self.font.vertical_advance(*g));
            metrics.insert(*code, value);
            *frequency.entry(value).or_default() += 1;
        }
        let Some((&default, _)) = frequency.iter().max_by_key(|(_, n)| **n) else { return Ok(()) };
        let number = |v: f64| crate::geometry::number(round3(v));
        let scaled = |(origin, advance): (i16, u16)| {
            (number(f64::from(origin) * self.scale()), number(-f64::from(advance) * self.scale()))
        };
        let (origin, advance) = scaled(default);
        cid_font.set("DW2", Object::Array(vec![origin, advance]));
        // The horizontal position of the origin is half of the width. The
        // Windows PDF engine takes half of DW without an entry in W2.
        let default_width = self.glyph_width(0);
        let others = metrics.into_iter().filter_map(|(code, value)| {
            let width = self.glyph_width(self.used.get(&code)?.0);
            let (origin, advance) = scaled(value);
            let Some(&[x, y]) = moved.get(&code) else {
                let is_other = value != default || width != default_width;
                return is_other.then(|| (code, [advance, number(width / 2.0), origin]));
            };
            let origin = f64::from(value.0) * self.scale() - y as f64;
            Some((code, [advance, number(width / 2.0 - x as f64), number(round3(origin))]))
        });
        let others = runs(others);
        if !others.is_empty() {
            cid_font.set("W2", Object::Array(others));
        }
        Ok(())
    }

    /// The `W` array (9.7.4.3).
    fn widths_array(&self) -> Object {
        let widths = self.used.iter().map(|(&code, (g, _))| (code, [crate::geometry::number(self.glyph_width(*g))]));
        Object::Array(runs(widths))
    }
}

/// A ToUnicode CMap (9.10.3) for codes of `bytes` bytes: UTF-16BE values, at
/// most 100 mappings per `beginbfchar` block (Adobe TN #5014).
pub(crate) fn unicode_cmap<'a>(entries: impl Iterator<Item = (u16, &'a str)>, bytes: usize) -> String {
    let digits = bytes * 2;
    let mut s = format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<{:0digits$}> <{}>\nendcodespacerange\n",
        0,
        "F".repeat(digits)
    );
    let entries: Vec<(u16, &str)> = entries.collect();
    for chunk in entries.chunks(100) {
        let _ = writeln!(s, "{} beginbfchar", chunk.len());
        for (code, text) in chunk {
            let utf16: String = text.encode_utf16().map(|u| format!("{u:04X}")).collect();
            let _ = writeln!(s, "<{code:0digits$X}> <{utf16}>");
        }
        s.push_str("endbfchar\n");
    }
    s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    s
}

/// Metrics for ascending CIDs as runs `c [...]` of consecutive CIDs, the
/// first format of `W` and `W2` (9.7.4.3).
fn runs<const N: usize>(metrics: impl Iterator<Item = (u16, [Object; N])>) -> Vec<Object> {
    let mut groups: Vec<(u16, u16, Vec<Object>)> = Vec::new();
    for (cid, values) in metrics {
        match groups.last_mut() {
            Some((_, last, run)) if *last + 1 == cid => {
                *last = cid;
                run.extend(values);
            }
            _ => groups.push((cid, cid, values.into())),
        }
    }
    groups.into_iter().flat_map(|(first, _, run)| [Object::from(u32::from(first)), Object::Array(run)]).collect()
}

/// The font descriptor (Table 120) without the font program. `latin` says
/// whether all characters belong to the standard Latin character set.
pub(crate) fn descriptor(font: &Font, name: &Name, latin: bool) -> Dictionary {
    let m = font.metrics();
    let scale = 1000.0 / f64::from(m.units_per_em);
    let s = |v: i16| crate::geometry::number(round3(f64::from(v) * scale));
    let mut flags = 0i64;
    if m.fixed_pitch {
        flags |= 1;
    }
    if m.serif == Some(true) {
        flags |= 2;
    }
    // Symbolic and Nonsymbolic are mutually exclusive (Table 121).
    flags |= if latin { 32 } else { 4 };
    if m.italic || m.italic_angle != 0.0 {
        flags |= 64;
    }
    Dictionary::new()
        .with("Type", Object::name("FontDescriptor"))
        .with("FontName", name.clone())
        .with("Flags", flags)
        .with("FontBBox", Object::Array(m.bbox.iter().map(|&v| s(v)).collect()))
        .with("ItalicAngle", crate::geometry::number(m.italic_angle))
        .with("Ascent", s(m.ascent))
        .with("Descent", s(m.descent.min(0)))
        .with("CapHeight", s(m.cap_height))
        .with("XHeight", s(m.x_height))
        // 0 = unknown stem thickness (Table 120).
        .with("StemV", crate::geometry::number((font.stem_width().unwrap_or(0.0) * scale).round()))
        .with("FontWeight", i64::from(nearest_weight(m.weight)))
}

/// A font name for `BaseFont` without characters that need escapes.
pub(crate) fn base_font_name(font: &Font) -> String {
    let ps = font.postscript_name().unwrap_or("Font");
    // PostScript names are printable ASCII without delimiters or spaces.
    ps.chars().filter(|c| c.is_ascii_graphic() && !"[](){}<>/%".contains(*c)).collect()
}

/// Six uppercase letters derived from the font name, the glyphs and `salt`
/// (9.9.2). The builder varies `salt` until tags are unique.
pub(crate) fn subset_tag(font: &Font, glyphs: &BTreeSet<u16>, salt: u64) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut feed = |b: u8| {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    base_font_name(font).bytes().for_each(&mut feed);
    for g in glyphs {
        g.to_be_bytes().into_iter().for_each(&mut feed);
    }
    (0..6)
        .map(|_| {
            let letter = char::from(b'A' + (h % 26) as u8);
            h /= 26;
            letter
        })
        .collect()
}

pub(crate) fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// FontWeight shall be one of 100, 200, ..., 900 (Table 120).
fn nearest_weight(w: u16) -> u16 {
    (w.clamp(100, 900).saturating_add(50) / 100 * 100).clamp(100, 900)
}

/// Whether `c` belongs to the Standard Latin character set (Annex D.2):
/// printable ASCII, the Latin-1 supplement and the additional characters of
/// the standard, Mac Roman and WinAnsi encodings.
pub(crate) fn is_standard_latin(c: char) -> bool {
    matches!(c,
        ' '..='~' | '\u{A0}'..='\u{FF}' | '\u{131}' | '\u{141}' | '\u{142}' | '\u{152}' | '\u{153}' | '\u{160}'
        | '\u{161}' | '\u{178}' | '\u{17D}' | '\u{17E}' | '\u{192}' | '\u{2C6}' | '\u{2C7}' | '\u{2D8}'..='\u{2DD}'
        | '\u{2013}' | '\u{2014}' | '\u{2018}'..='\u{201A}' | '\u{201C}'..='\u{201E}' | '\u{2020}'..='\u{2022}'
        | '\u{2026}' | '\u{2030}' | '\u{2039}' | '\u{203A}' | '\u{2044}' | '\u{20AC}' | '\u{2122}' | '\u{2212}'
        | '\u{FB01}' | '\u{FB02}')
}

/// Text rendering modes (9.3.6, Table 104).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextRenderingMode {
    /// 0: fill.
    Fill = 0,
    /// 1: stroke.
    Stroke = 1,
    /// 2: fill, then stroke.
    FillStroke = 2,
    /// 3: neither (invisible).
    Invisible = 3,
    /// 4: fill and add to clipping path.
    FillClip = 4,
    /// 5: stroke and add to clipping path.
    StrokeClip = 5,
    /// 6: fill, stroke and add to clipping path.
    FillStrokeClip = 6,
    /// 7: add to clipping path.
    Clip = 7,
}

impl ContentBuilder {
    fn require_text(&mut self, op: &str) {
        if !self.in_text {
            self.fail(format!("'{op}' is only allowed inside a text object (9.4.1)"));
        }
    }

    /// `BT`: begins a text object (9.4.1). Text objects shall not nest.
    pub fn begin_text(&mut self) -> &mut Self {
        if self.in_text {
            self.fail("BT inside a text object (9.4.1)");
        } else if self.in_path() {
            self.fail("BT inside a path object (8.2)");
        } else {
            (self.in_text, self.text_depth) = (true, self.state_depth());
            self.op(&[], "BT");
        }
        self
    }

    /// `ET`: ends the text object.
    pub fn end_text(&mut self) -> &mut Self {
        if self.in_text && self.marks.last().is_some_and(|m| m.in_text) {
            self.fail("ET inside a marked-content sequence opened after BT (14.6.1)");
        } else if self.in_text && self.state_depth() != self.text_depth {
            self.fail("q/Q and BT/ET shall be properly nested (9.4.1)");
        } else if self.in_text {
            self.in_text = false;
            self.op(&[], "ET");
        } else {
            self.fail("ET without BT (9.4.1)");
        }
        self
    }

    /// `Tf`: selects a font resource and size (9.3.1).
    pub fn font(&mut self, font: &Name, size: f64) -> &mut Self {
        if self.graphics_state_op("Tf") {
            self.name(font);
            self.raw(b" ");
            self.op(&[size], "Tf");
            self.font_size = Some(size);
        }
        self
    }

    /// `Tc`: character spacing (9.3.2).
    pub fn character_spacing(&mut self, spacing: f64) -> &mut Self {
        self.spacing[0] = spacing != 0.0;
        if self.graphics_state_op("Tc") {
            self.op(&[spacing], "Tc");
        }
        self
    }

    /// `Tw`: word spacing (9.3.3). It applies only to the single-byte code
    /// 32, so it has an effect with simple fonts
    /// ([`crate::DocumentBuilder::add_simple_font`]) and Type 3 fonts, but not
    /// with the 2-byte encoding of other embedded fonts; there, use
    /// [`ContentBuilder::show_adjusted`] instead.
    pub fn word_spacing(&mut self, spacing: f64) -> &mut Self {
        self.spacing[1] = spacing != 0.0;
        if self.graphics_state_op("Tw") {
            self.op(&[spacing], "Tw");
        }
        self
    }

    /// `Tz`: horizontal scaling in percent (9.3.4).
    pub fn horizontal_scaling(&mut self, percent: f64) -> &mut Self {
        if self.graphics_state_op("Tz") {
            self.op(&[percent], "Tz");
        }
        self
    }

    /// `TL`: leading (9.3.5).
    pub fn leading(&mut self, leading: f64) -> &mut Self {
        if self.graphics_state_op("TL") {
            self.op(&[leading], "TL");
        }
        self
    }

    /// `Tr`: text rendering mode (9.3.6).
    pub fn rendering_mode(&mut self, mode: TextRenderingMode) -> &mut Self {
        if self.graphics_state_op("Tr") {
            self.op(&[f64::from(mode as u8)], "Tr");
        }
        self
    }

    /// `Ts`: text rise (9.3.7).
    pub fn text_rise(&mut self, rise: f64) -> &mut Self {
        if self.graphics_state_op("Ts") {
            self.op(&[rise], "Ts");
        }
        self.rise = rise;
        self
    }

    /// `Td`: moves to the start of the next line, offset by (tx, ty) (9.4.2).
    pub fn move_text(&mut self, tx: f64, ty: f64) -> &mut Self {
        self.require_text("Td");
        self.op(&[tx, ty], "Td");
        self
    }

    /// `TD`: like [`ContentBuilder::move_text`], and sets the leading to
    /// -`ty` (9.4.2).
    pub fn move_text_with_leading(&mut self, tx: f64, ty: f64) -> &mut Self {
        self.require_text("TD");
        self.op(&[tx, ty], "TD");
        self
    }

    /// `Tm`: sets the text matrix and text line matrix (9.4.2).
    pub fn text_matrix(&mut self, m: crate::geometry::Matrix) -> &mut Self {
        self.require_text("Tm");
        self.op(&m.to_array(), "Tm");
        self
    }

    /// `T*`: moves to the start of the next line using the leading (9.4.2).
    pub fn next_line(&mut self) -> &mut Self {
        self.require_text("T*");
        self.op(&[], "T*");
        self
    }

    /// Shows shaped text (9.4.3): `Tj`, or `TJ` when the text is kerned
    /// (a kerning value k becomes the TJ number -k). Vertical text needs a
    /// font for vertical writing. Glyphs that are moved up or down, such as
    /// marks, are shown with the text rise (`Ts`), which is then as before.
    pub fn show(&mut self, text: &ShapedText) -> &mut Self {
        // The numbers are subtracted from the position, which moves down in
        // vertical text.
        let sign = if text.vertical { 1.0 } else { -1.0 };
        let adjust: Vec<f64> =
            if text.is_kerned() { text.kerning.iter().map(|k| sign * k).collect() } else { Vec::new() };
        self.show_parts(text, &adjust)
    }

    /// `'`: moves to the next line using the leading, and shows text (9.4.3).
    /// The text cannot be kerned; use [`ContentBuilder::next_line`] and
    /// [`ContentBuilder::show`] for such text, or
    /// [`ShapedText::without_kerning`].
    pub fn show_next_line(&mut self, text: &ShapedText) -> &mut Self {
        self.show_line(text, "'")
    }

    /// `"`: sets word and character spacing, which stay in effect, and does
    /// the same as [`ContentBuilder::show_next_line`] (9.4.3).
    pub fn show_next_line_spaced(&mut self, word: f64, character: f64, text: &ShapedText) -> &mut Self {
        self.spacing = [character != 0.0, word != 0.0];
        for spacing in [word, character] {
            self.num(spacing);
            self.raw(b" ");
        }
        self.show_line(text, "\"")
    }

    fn show_line(&mut self, text: &ShapedText, operator: &str) -> &mut Self {
        self.require_text(operator);
        if text.is_kerned() {
            self.fail(format!("{operator} cannot show kerned text; use T* and TJ, or text without kerning (9.4.3)"));
        }
        if !text.offsets.is_empty() {
            self.fail(format!("{operator} cannot move single glyphs; use T* and TJ, or text without kerning (9.4.3)"));
        }
        if text.colored.values().any(|code| !code.has_outline) {
            self.fail(ONLY_PICTURES);
        }
        if !text.replacements.is_empty() || !text.reversed_words.is_empty() {
            self.fail(format!("{operator} cannot show marked content; use T* and Tj for this text (14.6)"));
        }
        self.object(&Object::String(text.encoded()));
        self.raw(b" ");
        self.op(&[], operator);
        self
    }

    /// `TJ`: shows glyphs with individual position adjustments. `adjust[i]`
    /// (in thousandths of a text space unit, subtracted from the position,
    /// 9.4.3) is applied after glyph `i`. It replaces the kerning, which for
    /// text with marks also takes back their widths, so begin with the
    /// negative values of [`ShapedText::kerning`] there. The glyphs are moved by
    /// [`ShapedText::offsets`] in addition.
    pub fn show_adjusted(&mut self, text: &ShapedText, adjust: &[f64]) -> &mut Self {
        self.show_parts(text, adjust)
    }

    /// Shows the parts of a text with and without replacement text.
    fn show_parts(&mut self, text: &ShapedText, adjust: &[f64]) -> &mut Self {
        if !text.reversed_words.is_empty() {
            return self.show_reversed(text, adjust);
        }
        let moved;
        let adjust = if text.offsets.is_empty() {
            adjust
        } else {
            if !self.can_move_glyphs(text) {
                return self;
            }
            // A glyph that is moved begins elsewhere, and the next one does
            // not.
            let after = |i: usize| {
                let step = text.offset(i + 1).0 - text.offset(i).0;
                round3(adjust.get(i).copied().unwrap_or(0.0) - step)
            };
            moved = (0..text.codes.len()).map(after).collect::<Vec<f64>>();
            &moved
        };
        let mut at = 0;
        for (range, replacement) in &text.replacements {
            if range.start < at || range.end > text.codes.len() || range.is_empty() {
                return self.fail_with("the replacements of shaped text shall be ascending ranges of its glyphs");
            }
            self.show_range(text, adjust, at..range.start);
            self.begin_span(&SpanProperties { actual_text: Some(replacement.clone()), ..SpanProperties::default() });
            self.show_range(text, adjust, range.clone());
            self.end_marked_content();
            at = range.end;
        }
        if at < text.codes.len() || text.codes.is_empty() {
            self.show_range(text, adjust, at..text.codes.len());
        }
        self
    }

    /// Whether single glyphs of a text can be moved in the current state.
    fn can_move_glyphs(&mut self, text: &ShapedText) -> bool {
        if text.offsets.len() != text.codes.len() || text.vertical {
            self.fail("the offsets of shaped text shall be those of all its glyphs, and horizontal");
            return false;
        }
        // Spacing would separate a letter from its mark.
        let is_moved = |i: usize| text.offset(i) != (0.0, 0.0);
        let after_space = || text.single_byte && text.spaces.iter().any(|&i| is_moved(i + 1));
        if self.spacing[0] || self.spacing[1] && after_space() {
            self.fail("character spacing cannot apply to text with marks on letters; use show_adjusted");
            return false;
        }
        if self.font_size.is_none() && text.offsets.iter().any(|offset| offset.1 != 0.0) {
            self.fail("the marks of a text need the font size; choose the font first (9.3.1)");
            return false;
        }
        true
    }

    /// Shows a glyph with its colours, if there is a font with them, and then
    /// moves by `adjust`. Returns whether it did.
    fn show_in_color(&mut self, text: &ShapedText, at: usize, adjust: f64) -> bool {
        let Some(code) = text.colored.get(&at) else { return false };
        let name = self.color_names.as_ref().and_then(|names| Some((names.fonts.get(&code.font)?, &names.base)));
        let Some(((font, base), size)) = name.map(|(a, b)| (a.clone(), b.clone())).zip(self.font_size) else {
            if !code.has_outline {
                self.fail(ONLY_PICTURES);
            }
            return false;
        };
        let string = Object::String(PdfString::hex(vec![code.code]));
        let show = |content: &mut Self, items: Vec<Object>| {
            content.object(&Object::Array(items));
            content.raw(b" TJ\n");
        };
        self.font(&font, size);
        let number = crate::geometry::number;
        if text.vertical {
            // These fonts write only to the right (9.7.1): back to the middle,
            // and then down with the other font.
            let [x, y] = code.origin;
            let rise = self.rise;
            self.raise(rise, -y);
            show(self, vec![number(x), string, number(code.back)]);
            self.raise(rise, 0.0);
            self.font(&base, size);
            let advance = text.advances.get(at).copied().unwrap_or(0.0);
            // Some programs move to the side for a number without a string.
            let empty = Object::String(PdfString::hex(Vec::new()));
            show(self, vec![empty, number(round3(advance + adjust))]);
        } else {
            let mut items = vec![string];
            if adjust != 0.0 {
                items.push(number(round3(adjust)));
            }
            show(self, items);
            self.font(&base, size);
        }
        true
    }

    /// Sets the text rise for a glyph that is moved up by `height` in glyph
    /// space.
    fn raise(&mut self, rise: f64, height: f64) {
        self.op(&[rise + height / 1000.0 * self.font_size.unwrap_or(0.0)], "Ts");
    }

    /// Shows words from right to left in the order of reading, each from its
    /// left end.
    fn show_reversed(&mut self, text: &ShapedText, adjust: &[f64]) -> &mut Self {
        let mut covered: Vec<&Range<usize>> = text.reversed_words.iter().collect();
        covered.sort_unstable_by_key(|w| w.start);
        let mut at = 0;
        for word in covered {
            if word.start != at || word.is_empty() {
                break;
            }
            at = word.end;
        }
        if at != text.codes.len() || text.advances.len() != at || !text.replacements.is_empty() || text.vertical {
            return self.fail_with("the words of reversed text shall be horizontal and cover all its glyphs");
        }
        // The words are placed by their widths, which spacing would change.
        if self.spacing[0] || self.spacing[1] && text.single_byte {
            return self
                .fail_with("character and word spacing cannot apply to text from right to left; use show_adjusted");
        }
        if !text.offsets.is_empty() && !self.can_move_glyphs(text) {
            return self;
        }
        self.require_text("TJ");
        let adjust_after = |i: usize| adjust.get(i).copied().unwrap_or(0.0);
        // The left ends of the glyphs, and the right end of the text.
        let mut edges = vec![0.0];
        for (i, advance) in text.advances.iter().enumerate() {
            edges.push(edges[i] + advance - adjust_after(i));
        }
        self.begin_marked_content(&Name::from_static("ReversedChars"), None);
        let (mut pen, mut height) = (0.0, 0.0);
        let rise = self.rise;
        let move_to = |items: &mut Vec<Object>, pen: f64, to: f64| {
            let distance = round3(pen - to);
            if distance != 0.0 {
                items.push(crate::geometry::number(distance));
            }
        };
        // Only the characters within a string are reversed, so that the parts
        // between adjustments begin with the right one, too. With an operator
        // for each string, PDFium keeps their order.
        for word in &text.reversed_words {
            let mut end = word.end;
            while end > word.start {
                let has_color = |i: usize| text.colored.contains_key(&i);
                let is_end = |&i: &usize| {
                    adjust_after(i) != 0.0 || text.offset(i) != text.offset(i + 1) || has_color(i) || has_color(i + 1)
                };
                let start = (word.start..end - 1).rev().find(is_end).map_or(word.start, |i| i + 1);
                let (x, y) = text.offset(start);
                if y != height {
                    self.raise(rise, y);
                    height = y;
                }
                let mut items: Vec<Object> = Vec::new();
                move_to(&mut items, pen, edges[start] + x);
                if has_color(start) && self.color_names.is_some() {
                    self.show_items(text, &mut items, &mut Vec::new());
                }
                if !self.show_in_color(text, start, 0.0) {
                    items.push(Object::String(text.string(&text.codes[start..end])));
                    self.show_items(text, &mut items, &mut Vec::new());
                }
                pen = edges[end - 1] + x + text.advances[end - 1];
                end = start;
            }
        }
        if height != 0.0 {
            self.raise(rise, 0.0);
        }
        let mut items = Vec::new();
        move_to(&mut items, pen, edges[text.codes.len()]);
        if !items.is_empty() {
            self.object(&Object::Array(items));
            self.raw(b" TJ\n");
        }
        self.end_marked_content()
    }

    fn fail_with(&mut self, message: &str) -> &mut Self {
        self.fail(message);
        self
    }

    /// `Tj`, or `TJ` if there are adjustments.
    fn show_range(&mut self, text: &ShapedText, adjust: &[f64], range: Range<usize>) {
        if range.is_empty() && !text.codes.is_empty() {
            return;
        }
        let codes = text.codes.get(range.clone()).unwrap_or_default();
        let adjust = adjust.get(range.start..).unwrap_or_default();
        let adjust = adjust.get(..codes.len()).unwrap_or(adjust);
        if adjust.is_empty() && text.colored.is_empty() {
            self.require_text("Tj");
            self.object(&Object::String(text.string(codes)));
            self.raw(b" Tj\n");
            return;
        }
        self.require_text("TJ");
        let mut items = Vec::new();
        if range.start == 0 && text.offset(0).0 != 0.0 {
            items.push(crate::geometry::number(-text.offset(0).0));
        }
        let mut run: Vec<u16> = Vec::new();
        let (rise, mut height) = (self.rise, 0.0);
        for (i, g) in codes.iter().enumerate() {
            let y = text.offset(range.start + i).1;
            if y != height {
                self.show_items(text, &mut items, &mut run);
                self.raise(rise, y);
                height = y;
            }
            let a = adjust.get(i).copied().unwrap_or(0.0);
            if text.colored.contains_key(&(range.start + i)) {
                if self.color_names.is_some() {
                    self.show_items(text, &mut items, &mut run);
                }
                if self.show_in_color(text, range.start + i, a) {
                    continue;
                }
            }
            run.push(*g);
            if a != 0.0 {
                items.push(Object::String(text.string(&std::mem::take(&mut run))));
                items.push(crate::geometry::number(round3(a)));
            }
        }
        self.show_items(text, &mut items, &mut run);
        if height != 0.0 {
            self.raise(rise, 0.0);
        }
    }

    /// `TJ` with the strings and numbers so far.
    fn show_items(&mut self, text: &ShapedText, items: &mut Vec<Object>, run: &mut Vec<u16>) {
        if !run.is_empty() {
            items.push(Object::String(text.string(&std::mem::take(run))));
        }
        if !items.is_empty() {
            self.object(&Object::Array(std::mem::take(items)));
            self.raw(b" TJ\n");
        }
    }

    /// Whether a text object is open.
    #[must_use]
    pub fn in_text(&self) -> bool {
        self.in_text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_are_rounded_to_hundreds() {
        assert_eq!(nearest_weight(400), 400);
        assert_eq!(nearest_weight(449), 400);
        assert_eq!(nearest_weight(450), 500);
        assert_eq!(nearest_weight(1), 100);
        assert_eq!(nearest_weight(1000), 900);
    }

    #[test]
    fn standard_latin() {
        assert!("Hello, Wörld! ß € – “quotes”".chars().all(is_standard_latin));
        assert!(!is_standard_latin('Ω'));
        assert!(!is_standard_latin('Ж'));
    }

    #[test]
    fn text_operators_need_text_object() {
        let mut c = ContentBuilder::new();
        c.move_text(1.0, 1.0);
        assert!(c.finish().is_err());
        let mut c = ContentBuilder::new();
        c.begin_text().begin_text();
        assert!(c.finish().is_err());
        let mut c = ContentBuilder::new();
        c.begin_text();
        assert!(c.finish().is_err(), "unclosed text object");
        let mut c = ContentBuilder::new();
        c.end_text();
        assert!(c.finish().is_err());
    }

    #[test]
    fn show_adjusted_groups_runs() {
        let t = ShapedText {
            glyphs: vec![1, 2, 3],
            colored: BTreeMap::new(),
            codes: vec![1, 2, 3],
            advances: vec![500.0; 3],
            kerning: vec![0.0; 3],
            offsets: Vec::new(),
            vertical: false,
            single_byte: false,
            replacements: Vec::new(),
            reversed_words: Vec::new(),
            spaces: Vec::new(),
        };
        let mut c = ContentBuilder::new();
        c.begin_text().show_adjusted(&t, &[0.0, -120.0]).end_text();
        let bytes = c.finish().unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), "BT\n[<00010002> -120 <0003>] TJ\nET\n");
    }
}
