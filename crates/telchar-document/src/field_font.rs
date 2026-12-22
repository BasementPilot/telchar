//! Fonts for the text of form fields (ISO 32000-2 12.7.4.3): how characters
//! are encoded and how wide they are, for new fonts and for those of
//! existing forms.
//!
//! Programs that fill in a form type with the font that the field names, so
//! such a font contains all characters somebody may need, not only those in
//! use. Latin text uses a simple TrueType font with `WinAnsiEncoding`, which
//! every program can type with; other scripts need a Type 0 font.

use crate::builder::{DocumentBuilder, ResourceKind};
use crate::cmap::{CMap, to_unicode};
use crate::color_glyph::{ColorCode, ColorNames};
use crate::content::ContentBuilder;
use crate::decode::decode_with;
use crate::drawing::DrawnFont;
use crate::glyph_font::GlyphFont;
use crate::graphics::FormBuilder;
use crate::marked::SpanProperties;
use crate::simple_font::{SimpleFont, win_ansi_read};
use crate::standard_fonts as tables;
use crate::structure::err;
use crate::text::{EmbeddedFont, FontId, ShapedText, base_font_name, round3, shape_run};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};
use telchar_file::PdfFile;
use telchar_fonts::bidi::{self, Directions};
use telchar_fonts::{EmbeddedOutlines, EmbeddedProgram, Font, Need, Outlines, Shaping, is_invisible};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result};

/// A font for the text of form fields, see
/// [`DocumentBuilder::add_field_font`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FieldFont(pub(crate) usize);

/// How to show text with a font.
#[derive(Debug, Clone)]
pub(crate) struct TextFont {
    /// The character code and the width (thousandths of the font size) of
    /// every character.
    codes: BTreeMap<char, (Vec<u8>, f64)>,
    /// Height above the baseline for font size 1.
    pub(crate) ascent: f64,
    /// Depth below the baseline for font size 1, not negative.
    pub(crate) descent: f64,
    shaper: Option<Arc<Shaper>>,
    colors: Option<Colors>,
}

/// The glyphs that have colours of their own. Type 3 fonts show them, which
/// are in the default resources, too: `FF1C1` belongs to `FF1` (ADR 0053).
#[derive(Debug, Clone, Default)]
struct Colors {
    fonts: Vec<Object>,
    /// The names of the fonts in the resources of the appearance.
    names: Option<ColorNames>,
    characters: BTreeMap<char, ColorCode>,
    glyphs: BTreeMap<u16, ColorCode>,
}

/// The name of a font with colours for a field font.
fn color_name(font: &Name, number: usize) -> Result<Name> {
    Name::new([font.as_bytes(), format!("C{}", number + 1).as_bytes()].concat())
}

/// Character codes, and the glyphs with colours between them.
#[derive(Debug, Default)]
struct Codes {
    parts: Vec<(Option<ColorCode>, Vec<u8>)>,
    width: f64,
}

/// A font program with its rules, for text whose letters join or change
/// places.
#[derive(Debug)]
struct Shaper {
    font: Font,
    /// The character code and the width of every glyph.
    glyphs: BTreeMap<u16, (u16, f64)>,
}

/// A part of a line as it is shown, from left to right.
enum Part {
    Codes(Codes),
    /// The same with the text in the order of reading.
    Turned(Codes, String),
    Shaped(ShapedText),
}

impl Part {
    /// The width for font size 1000.
    fn width(&self) -> f64 {
        match self {
            Self::Codes(codes) | Self::Turned(codes, _) => codes.width,
            Self::Shaped(text) => text.width_units(),
        }
    }
}

impl Shaper {
    fn shape(&self, text: &str, right_to_left: bool, colors: Option<&Colors>) -> Result<ShapedText> {
        let shaping = Shaping { right_to_left: Some(right_to_left), ..Shaping::default() };
        let (mut shaped, texts) = shape_run(&self.font, text, &shaping, true)?;
        let scale = 1000.0 / f64::from(self.font.metrics().units_per_em);
        let is_seen =
            |c: char| !c.is_whitespace() && !c.is_control() && !matches!(u32::from(c), 0x34F | 0x200B..=0x206F);
        for (i, (&glyph, own)) in shaped.glyphs.iter().zip(&texts).enumerate() {
            let &(code, width) = self.glyphs.get(&glyph).ok_or_else(|| {
                let message = format!("the font of the form field lacks a glyph for {text:?}");
                Error::new(ErrorKind::InvalidContent, message)
            })?;
            shaped.codes.push(code);
            // The widths in the file count.
            let difference = width - f64::from(self.font.advance(glyph)) * scale;
            shaped.advances[i] = width;
            if difference.abs() > 0.5 {
                shaped.kerning[i] = round3(shaped.kerning[i] - difference);
            }
            if let Some(color) = colors.and_then(|colors| colors.glyphs.get(&glyph)) {
                shaped.colored.insert(i, *color);
                continue;
            }
            // Other programs leave out glyphs, but not the rules that lead to
            // them.
            let has_outlines = self.font.outlines() != Outlines::TrueType || !self.font.glyph_data(glyph)?.is_empty();
            if !has_outlines && own.chars().any(is_seen) {
                let message = format!("the font of the form field has no outlines for {own:?}");
                return Err(Error::new(ErrorKind::InvalidContent, message));
            }
        }
        // All of it stands for the text, since the codes may say other texts.
        shaped.reversed_words.clear();
        shaped.replacements.clear();
        if !shaped.glyphs.is_empty() {
            shaped.replacements.push((0..shaped.glyphs.len(), text.to_owned()));
        }
        Ok(shaped)
    }
}

/// Whether a font can show a text, or why not.
pub(crate) fn check_program(font: &Font, text: &str) -> Result<()> {
    let is_seen = |c: &char| !c.is_control() && !is_invisible(*c);
    if let Some(c) = text.chars().filter(is_seen).find(|&c| font.text_glyph(c).is_none()) {
        return Err(no_character(c));
    }
    for line in text.split(char::is_control).filter(|line| Need::of(line) >= Need::Order) {
        for run in bidi::runs(line, &Directions::new(line).levels()) {
            let shaping = Shaping { right_to_left: Some(run.is_right_to_left()), ..Shaping::default() };
            font.shape(line.get(run.text).unwrap_or_default(), &shaping)?;
        }
    }
    Ok(())
}

/// What a run needs whose direction is known.
fn need_of(run: &str) -> Need {
    let visible: String = run.chars().filter(|&c| !bidi::is_control(c)).collect();
    Need::of(&visible)
}

fn no_character(c: char) -> Error {
    let message = format!("the font of the form field has no character U+{:04X}", u32::from(c));
    Error::new(ErrorKind::InvalidContent, message)
}

impl TextFont {
    pub(crate) fn new(codes: BTreeMap<char, (Vec<u8>, f64)>, (ascent, descent): (f64, f64)) -> Self {
        Self { codes, ascent, descent, shaper: None, colors: None }
    }

    /// Says which name the font has in the resources of an appearance. The
    /// fonts with colours get names after it, see [`Self::color_fonts`].
    pub(crate) fn set_name(&mut self, name: &Name) -> Result<()> {
        if let Some(colors) = &mut self.colors {
            let fonts = (0..colors.fonts.len()).map(|i| Ok((i, color_name(name, i)?))).collect::<Result<_>>()?;
            colors.names = Some(ColorNames { base: name.clone(), fonts });
        }
        Ok(())
    }

    /// The fonts with colours that the resources need besides this one.
    pub(crate) fn color_fonts(&self) -> impl Iterator<Item = (&Name, &Object)> {
        self.colors.iter().flat_map(|colors| {
            let names = colors.names.iter().flat_map(|names| names.fonts.values());
            names.zip(&colors.fonts)
        })
    }

    /// Replaces them by copies in another file.
    pub(crate) fn set_color_fonts(&mut self, fonts: &[ObjectId]) {
        if let Some(colors) = &mut self.colors {
            colors.fonts = fonts.iter().map(|id| (*id).into()).collect();
        }
    }

    /// Finds the fonts with colours that belong to a font of an existing form.
    fn read_colors(
        &mut self,
        file: &PdfFile<'_>,
        font: &Object,
        dict: &Dictionary,
        defaults: &Dictionary,
    ) -> Result<()> {
        let Object::Dictionary(defaults) = file.resolve(defaults.get("Font").unwrap_or(&Object::Null))? else {
            return Ok(());
        };
        let Some((name, _)) = defaults.iter().find(|(_, other)| *other == font) else { return Ok(()) };
        let mut colors = Colors::default();
        let mut codes: BTreeMap<String, Vec<ColorCode>> = BTreeMap::new();
        while let Some(font) = defaults.get_bytes(color_name(name, colors.fonts.len())?.as_bytes()) {
            let Object::Dictionary(dict) = file.resolve(font)? else { break };
            if dict.get_name("Subtype").is_none_or(|subtype| *subtype != "Type3") {
                break;
            }
            for (code, text) in to_unicode(file, &dict)? {
                if let [code] = code[..] {
                    codes.entry(text).or_default().push(ColorCode::existing(colors.fonts.len(), code));
                }
            }
            colors.fonts.push(font.clone());
        }
        if colors.fonts.is_empty() {
            return Ok(());
        }
        if let Some(shaper) = &self.shaper {
            let texts = to_unicode(file, dict)?;
            let mut glyphs: BTreeMap<&str, Vec<u16>> = BTreeMap::new();
            for (&glyph, (code, _)) in &shaper.glyphs {
                if let Some(text) = texts.get(code.to_be_bytes().as_slice()) {
                    glyphs.entry(text).or_default().push(glyph);
                }
            }
            for (text, glyphs) in glyphs {
                // Some of several glyphs with the same text cannot be told apart.
                let codes = codes.get(text).filter(|codes| codes.len() == glyphs.len());
                colors.glyphs.extend(glyphs.into_iter().zip(codes.into_iter().flatten().copied()));
            }
        }
        for (text, codes) in codes {
            let Some(c) = single(&text) else { continue };
            let of_glyph = || colors.glyphs.get(&self.shaper.as_ref()?.font.glyph_index(c)?);
            let code = if let [code] = codes[..] { Some(code) } else { of_glyph().copied() };
            colors.characters.extend(code.map(|code| (c, code)));
        }
        self.colors = Some(colors);
        Ok(())
    }

    /// The code and width of a character. No-break spaces and soft hyphens
    /// look like spaces and hyphens (Annex D.2, notes 5 and 6).
    fn glyph(&self, c: char) -> Option<&(Vec<u8>, f64)> {
        let like = match c {
            '\u{A0}' => ' ',
            '\u{AD}' => '-',
            // Units have characters of their own besides the Greek letters.
            '\u{B5}' => 'μ',
            '\u{2126}' => 'Ω',
            '\u{2206}' => 'Δ',
            _ => c,
        };
        self.codes.get(&c).or_else(|| self.codes.get(&like))
    }

    /// Whether each character of a text has its own glyph, in this order.
    pub(crate) fn is_plain(&self, text: &str) -> bool {
        match Need::of(text) {
            Need::Nothing => !text.chars().any(is_invisible),
            // The places that the font gives marks need its rules.
            Need::Marks => self.shaper.is_none(),
            Need::Order | Need::Rules => false,
        }
    }

    fn codes(&self, text: impl Iterator<Item = char>) -> Result<Codes> {
        let mut out = Codes::default();
        for c in text.filter(|&c| !is_invisible(c)) {
            let (code, own) = self.glyph(c).ok_or_else(|| no_character(c))?;
            out.width += own;
            if let Some(color) = self.colors.as_ref().and_then(|colors| colors.characters.get(&c)) {
                out.parts.push((Some(*color), vec![color.code]));
                continue;
            }
            match out.parts.last_mut() {
                Some((None, codes)) => codes.extend_from_slice(code),
                _ => out.parts.push((None, code.clone())),
            }
        }
        Ok(out)
    }

    /// Divides a line into parts. `levels` has the direction of each
    /// character; otherwise the line is a paragraph.
    fn parts(&self, line: &str, levels: Option<&[u8]>) -> Result<Vec<Part>> {
        if self.is_plain(line) && levels.is_none_or(|levels| levels.iter().all(|level| level % 2 == 0)) {
            return Ok(vec![Part::Codes(self.codes(line.chars())?)]);
        }
        let own;
        let levels = match levels {
            Some(levels) => levels,
            None => {
                own = Directions::new(line).levels();
                &own
            }
        };
        let part = |run: bidi::Run| {
            let text = line.get(run.text.clone()).unwrap_or_default();
            self.part(text, run.is_right_to_left())
        };
        bidi::runs(line, levels).into_iter().map(part).collect()
    }

    fn part(&self, text: &str, right_to_left: bool) -> Result<Part> {
        let need = need_of(text);
        // The character that is missing says more than its glyph or a rule.
        let missing = || text.chars().find(|&c| self.glyph(c).is_none() && !is_invisible(c));
        let has_marks = || text.chars().any(telchar_fonts::is_combining_mark);
        match &self.shaper {
            Some(shaper) if need != Need::Nothing => {
                let shaped = shaper.shape(text, right_to_left, self.colors.as_ref()).map(Part::Shaped);
                return shaped.map_err(|error| missing().map_or(error, no_character));
            }
            None if need == Need::Rules || right_to_left && has_marks() => {
                let message = format!("{text:?} with a font of a form field that has no rules for it");
                return Err(missing().map_or_else(|| Error::unsupported("9.4", message), no_character));
            }
            _ => {}
        }
        if !right_to_left {
            return Ok(Part::Codes(self.codes(text.chars())?));
        }
        let turned: String = text.chars().rev().map(bidi::mirrored).collect();
        let codes = self.codes(turned.chars())?;
        if turned == text {
            return Ok(Part::Codes(codes));
        }
        Ok(Part::Turned(codes, text.to_owned()))
    }

    /// Fails if the font cannot show a text.
    pub(crate) fn check(&self, text: &str) -> Result<()> {
        text.split(['\r', '\n']).try_for_each(|line| self.parts(line, None).map(|_| ()))
    }

    /// Shows a line at the current position. `levels` has the direction of
    /// each character, if it is a part of a paragraph.
    pub(crate) fn show(&self, content: &mut ContentBuilder, line: &str, levels: Option<&[u8]>) -> Result<()> {
        let string = |codes: Vec<u8>| {
            Object::String(if codes.is_ascii() { PdfString::literal(codes) } else { PdfString::hex(codes) })
        };
        let names = self.colors.as_ref().and_then(|colors| colors.names.as_ref());
        let show = |content: &mut ContentBuilder, codes: Codes| -> Result<()> {
            for (color, codes) in codes.parts {
                let Some(color) = color else {
                    content.object(&string(codes));
                    content.raw(b" Tj\n");
                    continue;
                };
                let font = names.and_then(|names| Some((names.fonts.get(&color.font)?, &names.base)));
                let Some(((font, base), size)) = font.zip(content.font_size) else {
                    return Err(err("the fonts for glyphs with colours have no names"));
                };
                content.font(font, size).object(&string(codes));
                content.raw(b" Tj\n");
                content.font(base, size);
            }
            Ok(())
        };
        for part in self.parts(line, levels)? {
            match part {
                Part::Codes(codes) if codes.parts.is_empty() && line.is_empty() => {
                    content.object(&string(Vec::new()));
                    content.raw(b" Tj\n");
                }
                Part::Codes(codes) => show(content, codes)?,
                Part::Turned(codes, text) => {
                    content.begin_span(&SpanProperties { actual_text: Some(text), ..SpanProperties::default() });
                    show(content, codes)?;
                    content.end_marked_content();
                }
                Part::Shaped(text) => {
                    content.color_names = names.cloned();
                    content.show(&text);
                    content.color_names = None;
                }
            }
        }
        Ok(())
    }

    /// The width for font size 1. Characters that the font does not have
    /// count nothing.
    pub(crate) fn width(&self, text: &str) -> f64 {
        if !self.is_plain(text)
            && let Ok(parts) = self.parts(text, None)
        {
            return parts.iter().map(|part| part.width() / 1000.0).sum();
        }
        text.chars().filter_map(|c| self.glyph(c)).map(|(_, w)| w / 1000.0).sum()
    }

    /// The parts of a text that cannot be divided further, in the order of
    /// reading: their number of characters and their widths for font size 1.
    /// `levels` has the direction of each character.
    pub(crate) fn clusters(&self, text: &str, levels: &[u8]) -> Vec<(usize, f64)> {
        let single = |c: char| (1, self.glyph(c).map_or(0.0, |(_, w)| w / 1000.0));
        if self.is_plain(text) {
            return text.chars().map(single).collect();
        }
        let mut runs = bidi::runs(text, levels);
        runs.sort_by_key(|run| run.text.start);
        let mut out: Vec<(usize, f64)> = Vec::new();
        for run in runs {
            let part = text.get(run.text.clone()).unwrap_or_default();
            let shaping = Shaping { right_to_left: Some(run.is_right_to_left()), ..Shaping::default() };
            let shaped = match &self.shaper {
                Some(shaper) if need_of(part) != Need::Nothing => shaper.font.shape(part, &shaping).ok(),
                _ => None,
            };
            let Some((shaped, shaper)) = shaped.zip(self.shaper.as_ref()) else {
                for c in part.chars() {
                    match out.last_mut() {
                        Some((count, width)) if telchar_fonts::is_combining_mark(c) => {
                            *count += 1;
                            *width += single(c).1;
                        }
                        _ => out.push(single(c)),
                    }
                }
                continue;
            };
            let em = f64::from(shaper.font.metrics().units_per_em);
            for cluster in shaped.clusters {
                let count = part.get(cluster.text).unwrap_or_default().chars().count();
                out.push((count, cluster.placements.iter().map(|at| f64::from(at.advance)).sum::<f64>() / em));
            }
        }
        out
    }

    /// The distance of lines for font size 1.
    pub(crate) fn line_height(&self) -> f64 {
        self.ascent + self.descent
    }

    fn of(font: &Font, codes: BTreeMap<char, (Vec<u8>, f64)>) -> Self {
        let m = font.metrics();
        let em = f64::from(m.units_per_em);
        Self::new(codes, (f64::from(m.ascent) / em, f64::from(m.descent.min(0)).abs() / em))
    }
}

/// A field font of a document being built.
#[derive(Debug, Clone)]
pub(crate) struct FieldFontEntry {
    /// Its name in the default resources (`DR`).
    pub(crate) name: Name,
    pub(crate) id: ObjectId,
    /// The name of the font without a subset tag.
    pub(crate) base: String,
    pub(crate) text: TextFont,
    /// The font and characters of a simple font. Type 0 fonts are written
    /// with the other fonts of the document.
    pub(crate) simple: Option<(Font, BTreeSet<char>)>,
    /// The simple font as it is drawn from the finished file.
    pub(crate) drawn: OnceLock<Arc<DrawnFont>>,
}

fn glyph_width(font: &Font, c: char) -> Option<f64> {
    let glyph = font.glyph_index(c)?;
    Some(round3(f64::from(font.advance(glyph)) * 1000.0 / f64::from(font.metrics().units_per_em)))
}

impl FieldFontEntry {
    /// The font and those for its glyphs with colours, with their names.
    pub(crate) fn objects(&self) -> Vec<(Name, ObjectId)> {
        let colors = self.text.color_fonts().filter_map(|(name, font)| Some((name.clone(), font.as_reference()?)));
        std::iter::once((self.name.clone(), self.id)).chain(colors).collect()
    }

    /// Adds them to the resources of an appearance.
    pub(crate) fn add_to(&self, form: &mut FormBuilder) -> Result<()> {
        self.objects().into_iter().try_for_each(|(name, id)| form.resources().insert(ResourceKind::Font, name, id))
    }

    /// Writes a simple font (Table 109) and its subset.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder, tags: &mut Vec<String>) -> Result<()> {
        let Some((font, characters)) = &self.simple else { return Ok(()) };
        let codes = tables::WIN_ANSI.iter().filter(|(_, c)| characters.contains(c));
        let codes = codes.filter_map(|&(code, c)| Some((code, (font.glyph_index(c)?, c.to_string())))).collect();
        SimpleFont { font, codes, metadata: None, editable: true }.write(doc, self.id, tags)
    }
}

impl DocumentBuilder {
    /// Makes a font available for form fields, with the characters of
    /// Western European languages (those of `WinAnsiEncoding`) that it has.
    ///
    /// The licence of the font shall permit editing, not only previewing and
    /// printing, because others will type with it (`fsType`).
    pub fn add_field_font(&mut self, font: FontId) -> Result<FieldFont> {
        self.add_field_font_with(font, "")
    }

    /// Like [`DocumentBuilder::add_field_font`], with further characters that
    /// may be typed, for example those of the Greek alphabet. Fails if the
    /// font does not have one of them.
    ///
    /// For scripts whose letters join or change places, such as Arabic and
    /// Devanagari, all glyphs that text of these characters can need are
    /// embedded, and TrueType fonts with their rules, so that others can fill
    /// in the form. Values can have both directions.
    ///
    /// Emoji and other glyphs with colours of their own are shown with them,
    /// unless [`DocumentBuilder::set_color_glyphs`] says otherwise, if they are
    /// among `characters`. Programs that fill in the form know only the
    /// outlines of the font, if it has any;
    /// [`FormFiller`](crate::FormFiller) shows the colours again.
    pub fn add_field_font_with(&mut self, font: FontId, characters: &str) -> Result<FieldFont> {
        let mut reserved = Vec::new();
        let added = self.try_add_field_font(font, characters, &mut reserved);
        if added.is_err() {
            // The document can still be finished without the font.
            reserved.into_iter().try_for_each(|id| self.set_object(id, Object::Null))?;
        }
        added
    }

    fn try_add_field_font(
        &mut self,
        font: FontId,
        characters: &str,
        reserved: &mut Vec<ObjectId>,
    ) -> Result<FieldFont> {
        let has_colors = self.shows_colors(font)?;
        let font = self.font(font)?.clone();
        if !font.permissions().allows_editing() {
            return Err(err("the font's licence (OS/2 fsType) does not permit editing, which form fields need"));
        }
        let latin: BTreeMap<char, u8> = tables::WIN_ANSI.iter().rev().map(|&(code, c)| (c, code)).collect();
        let simple = characters.chars().all(|c| latin.contains_key(&c));
        let characters: String = characters.chars().filter(|&c| !bidi::is_control(c)).collect();
        if let Some(c) = characters.chars().find(|&c| font.glyph_index(c).is_none() && !is_invisible(c)) {
            return Err(Error::new(
                ErrorKind::InvalidContent,
                format!("character U+{:04X} is not in font {}", u32::from(c), base_font_name(&font)),
            ));
        }
        let available: BTreeSet<char> =
            latin.keys().copied().chain(characters.chars()).filter(|&c| font.glyph_index(c).is_some()).collect();
        let index = self.form.fonts.len();
        let name = Name::new(format!("FF{}", self.form.first_font + index + 1).into_bytes())?;
        let id = self.reserve();
        reserved.push(id);
        let mut codes = BTreeMap::new();
        let (mut shaper, mut colors) = (None, None);
        if simple {
            for &c in &available {
                codes.insert(c, (vec![latin[&c]], glyph_width(&font, c).unwrap_or(0.0)));
            }
        } else {
            let mut embedded = EmbeddedFont::new(font.clone(), id)?;
            embedded.set_color(false);
            for &c in &available {
                let Some(glyph) = font.glyph_index(c) else { continue };
                let code = embedded.code_for(glyph, c.encode_utf8(&mut [0; 4]))?;
                codes.insert(c, (code.to_be_bytes().to_vec(), embedded.glyph_width(glyph)));
            }
            if Need::of(&characters) != Need::Nothing {
                let mut glyphs = BTreeMap::new();
                let mut typed = available.clone();
                typed.extend(characters.chars().filter(|&c| is_invisible(c)));
                for (glyph, text) in font.reachable_glyphs(&typed)? {
                    glyphs.insert(glyph, (embedded.add_glyph(glyph, &text)?, embedded.glyph_width(glyph)));
                }
                embedded.typed = typed;
                shaper = Some(Arc::new(Shaper { font: font.clone(), glyphs }));
            }
            if has_colors {
                colors = self.field_colors(&mut embedded, &mut codes, shaper.as_deref(), &characters)?;
            }
            let fonts = colors.iter().flat_map(|colors| &colors.fonts);
            reserved.extend(fonts.filter_map(Object::as_reference));
            if font.has_only_pictures() {
                let is_seen = |c: &char| !c.is_whitespace() && !is_invisible(*c);
                let has_color = |c: &char| colors.as_ref().is_some_and(|colors| colors.characters.contains_key(c));
                if let Some(c) = characters.chars().find(|c| is_seen(c) && !has_color(c)) {
                    let message = format!("the font has only pictures, and none for U+{:04X}", u32::from(c));
                    return Err(Error::new(ErrorKind::InvalidContent, message));
                }
                codes.retain(|c, _| !is_seen(c) || has_color(c));
            }
            self.embed_font(embedded);
        }
        let mut text = TextFont { shaper, colors, ..TextFont::of(&font, codes) };
        text.set_name(&name)?;
        let base = base_font_name(&font);
        let simple = simple.then_some((font, available));
        self.form.fonts.push(FieldFontEntry { name, id, base, text, simple, drawn: OnceLock::new() });
        Ok(FieldFont(index))
    }
}

impl DocumentBuilder {
    /// The glyphs of a field font that have colours.
    fn field_colors(
        &mut self,
        font: &mut EmbeddedFont,
        codes: &mut BTreeMap<char, (Vec<u8>, f64)>,
        shaper: Option<&Shaper>,
        wanted: &str,
    ) -> Result<Option<Colors>> {
        font.set_color(true);
        let Some(mut fonts) = font.color.take() else { return Ok(None) };
        let mut colors = Colors::default();
        let mut find = |glyph: u16, text: &str| match fonts.code(&font.font, glyph, text) {
            // Characters that nobody asked for may remain without colours.
            Err(error)
                if matches!(error.kind, ErrorKind::Unsupported(_)) && !text.chars().any(|c| wanted.contains(c)) =>
            {
                Ok(None)
            }
            other => other,
        };
        for (&glyph, (code, _)) in shaper.iter().flat_map(|shaper| &shaper.glyphs) {
            // The same text as in the other font, and the order of the glyphs,
            // are how `read_colors` finds it.
            if let Some(code) = find(glyph, font.text_of(*code).unwrap_or_default())? {
                colors.glyphs.insert(glyph, code);
            }
        }
        for &c in codes.keys() {
            if let Some(glyph) = font.font.glyph_index(c)
                && let Some(code) = find(glyph, c.encode_utf8(&mut [0; 4]))?
            {
                colors.characters.insert(c, code);
            }
        }
        for number in 0..fonts.count() {
            colors.fonts.extend(fonts.id(number, || self.reserve()).map(Object::from));
        }
        font.color = Some(fonts);
        Ok(Some(colors).filter(|colors| !colors.fonts.is_empty()))
    }
}

/// Character widths for font size 1000.
type Widths = &'static [(char, u16)];

/// Widths, ascent and descent of a standard 14 font (9.6.2.2).
fn standard_font(name: &str) -> Option<(Option<Widths>, f64, f64)> {
    let name = name.replace([' ', ','], "-");
    let bold = name.contains("Bold");
    let italic = name.contains("Italic") || name.contains("Oblique");
    if name.starts_with("Helvetica") || name.starts_with("Arial") {
        Some((Some(if bold { tables::HELVETICA_BOLD } else { tables::HELVETICA }), 0.718, 0.207))
    } else if name.starts_with("Times") {
        let widths = match (bold, italic) {
            (false, false) => tables::TIMES_ROMAN,
            (true, false) => tables::TIMES_BOLD,
            (false, true) => tables::TIMES_ITALIC,
            (true, true) => tables::TIMES_BOLDITALIC,
        };
        Some((Some(widths), 0.683, 0.217))
    } else if name.starts_with("Courier") {
        Some((None, 0.629, 0.157))
    } else {
        None
    }
}

/// Codes, names, characters and widths of the glyphs of a symbol font.
type Symbols = &'static [(u8, &'static str, char, u16)];

/// The standard 14 fonts with an encoding of their own (Annex D.5, D.6).
fn symbol_font(name: &str) -> Option<Symbols> {
    let is = |other: &str| name.strip_prefix(other).is_some_and(|rest| rest.is_empty() || rest.starts_with([',', '-']));
    if is("Symbol") || is("SymbolMT") {
        Some(tables::SYMBOL)
    } else if is("ZapfDingbats") {
        Some(tables::ZAPF_DINGBATS)
    } else {
        None
    }
}

/// The names in `Differences` (Table 112).
pub(crate) fn differences(reader: &FontReader<'_, '_>) -> Result<BTreeMap<u8, String>> {
    let mut out = BTreeMap::new();
    let encoding = reader.dictionary(reader.dict, "Encoding")?;
    let mut code = 0i64;
    for item in reader.get(&encoding, "Differences")?.as_array().unwrap_or_default() {
        match reader.file.resolve(item)? {
            Object::Integer(i) => code = i,
            Object::Name(name) => {
                if let Ok(code) = u8::try_from(code) {
                    out.insert(code, String::from_utf8_lossy(name.as_bytes()).into_owned());
                }
                code = code.saturating_add(1);
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Whether the font Symbol has a glyph with this name (Annex D.5).
pub(crate) fn is_symbol(name: &str) -> bool {
    tables::SYMBOL.iter().any(|(_, n, ..)| *n == name)
}

/// The character for a glyph name (Adobe Glyph List). The fonts of form fields
/// have the characters of Latin text and of the font Symbol.
pub(crate) fn glyph_character(name: &[u8]) -> Option<char> {
    let name = std::str::from_utf8(name).ok()?;
    static NAMES: OnceLock<HashMap<&str, char>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let mut names = HashMap::new();
        let symbols = tables::SYMBOL.iter().map(|&(_, name, c, _)| (name, c));
        for (name, c) in tables::GLYPH_NAMES.iter().copied().chain(symbols) {
            names.entry(name).or_insert(c);
        }
        names
    });
    names.get(name).copied().or_else(|| telchar_fonts::glyph_name::character(name))
}

/// The CIDs in all ranges of `W` or `W2` together. Each CID can have metrics
/// once, so that this is generous; without a limit, a small file with many
/// ranges would take hours.
pub(crate) const MAX_RANGES: i64 = 1 << 22;

/// The widths of all single-byte codes, and the ascent and descent.
pub(crate) type CodeWidths = (Vec<Option<f64>>, (f64, f64));

/// A font dictionary of an existing file.
pub(crate) struct FontReader<'r, 'a> {
    pub(crate) file: &'r PdfFile<'a>,
    pub(crate) dict: &'r Dictionary,
    program: OnceCell<Option<ProgramData>>,
}

/// The program that a font embeds (9.9).
struct ProgramData {
    data: Vec<u8>,
    /// `None` if it is damaged.
    program: Option<Arc<EmbeddedProgram>>,
}

impl<'r, 'a> FontReader<'r, 'a> {
    pub(crate) fn new(file: &'r PdfFile<'a>, dict: &'r Dictionary) -> Self {
        Self { file, dict, program: OnceCell::new() }
    }
}

impl FontReader<'_, '_> {
    /// The embedded program is read once, because that takes most of the
    /// time. Damaged data count as missing.
    fn program_data(&self) -> Option<&ProgramData> {
        let read = || {
            let is_composite = self.dict.get_name("Subtype").is_some_and(|s| *s == "Type0");
            let cid_font = if is_composite { Some(self.cid_font().ok()?) } else { None };
            let descriptor = self.dictionary(cid_font.as_ref().unwrap_or(self.dict), "FontDescriptor").ok()?;
            let id = ["FontFile", "FontFile2", "FontFile3"].iter().find_map(|key| descriptor.get_reference(key))?;
            let Ok(Some(IndirectBody::Stream(stream))) = self.file.get(id) else { return None };
            let data = decode_with(self.file, &stream).ok()?;
            let program = EmbeddedProgram::parse(&data).ok().map(Arc::new);
            Some(ProgramData { data, program })
        };
        self.program.get_or_init(read).as_ref()
    }

    /// The embedded program, if there is one that is not damaged.
    pub(crate) fn program(&self) -> Option<Arc<EmbeddedProgram>> {
        self.program_data()?.program.clone()
    }

    /// The outlines of the embedded program. They can be there even if
    /// other parts of it are damaged.
    pub(crate) fn outlines(&self) -> Option<EmbeddedOutlines> {
        let ProgramData { data, program } = self.program_data()?;
        program.as_ref().map_or_else(|| EmbeddedOutlines::parse(data), |program| program.outlines(data)).ok()
    }

    pub(crate) fn get(&self, dict: &Dictionary, key: &str) -> Result<Object> {
        dict.get(key).map_or(Ok(Object::Null), |o| self.file.resolve(o))
    }

    pub(crate) fn dictionary(&self, dict: &Dictionary, key: &str) -> Result<Dictionary> {
        Ok(self.get(dict, key)?.as_dictionary().cloned().unwrap_or_default())
    }

    /// Ascent and descent from the descriptor, if they make sense.
    pub(crate) fn heights(&self, descriptor: &Dictionary, default: (f64, f64)) -> Result<(f64, f64)> {
        let get = |key| Ok::<_, Error>(self.get(descriptor, key)?.as_number().unwrap_or(0.0).abs() / 1000.0);
        let heights = (get("Ascent")?, get("Descent")?);
        Ok(if (0.3..2.0).contains(&heights.0) && heights.1 < 1.0 { heights } else { default })
    }

    /// The name of the font without a subset tag, and whether it had one.
    fn base_name(&self) -> Result<(String, bool)> {
        let base = self.get(self.dict, "BaseFont")?;
        let base = base.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()).unwrap_or_default();
        let is_tag = |t: &str| t.len() == 6 && t.bytes().all(|b| b.is_ascii_uppercase());
        Ok(match base.split_once('+') {
            Some((tag, name)) if is_tag(tag) => (name.to_owned(), true),
            _ => (base, false),
        })
    }

    /// The names of the glyphs of the fonts Symbol and ZapfDingbats.
    pub(crate) fn built_in_names(&self) -> Result<Option<BTreeMap<u8, String>>> {
        let symbols = symbol_font(&self.base_name()?.0);
        Ok(symbols.map(|s| s.iter().map(|&(code, name, ..)| (code, name.to_owned())).collect()))
    }

    /// The characters of the codes of a simple font (9.6.5), without those of
    /// ligatures.
    pub(crate) fn encoding(&self) -> Result<BTreeMap<u8, char>> {
        Ok(self.texts()?.into_iter().filter_map(|(code, text)| Some((code, single(&text)?))).collect())
    }

    /// The text of the codes of a simple font, from its encoding (9.6.5,
    /// 9.10.2).
    pub(crate) fn texts(&self) -> Result<BTreeMap<u8, String>> {
        let encoding = self.get(self.dict, "Encoding")?;
        let dict = encoding.as_dictionary().cloned().unwrap_or_default();
        let base = match &encoding {
            Object::Name(_) => encoding.clone(),
            _ => self.get(&dict, "BaseEncoding")?,
        };
        let descriptor = self.dictionary(self.dict, "FontDescriptor")?;
        let has_program =
            ["FontFile", "FontFile2", "FontFile3"].iter().any(|key| descriptor.get_reference(key).is_some());
        let is_true_type = self.dict.get_name("Subtype").is_some_and(|s| *s == "TrueType");
        let is_symbolic = self.get(&descriptor, "Flags")?.as_integer().unwrap_or(0) & 4 != 0;
        let mut symbols = symbol_font(&self.base_name()?.0);
        // Encodings for Latin text do not make sense for the standard symbol
        // fonts, but an embedded font can have one.
        if has_program && base.as_name().is_some() && !(is_true_type && is_symbolic) {
            symbols = None;
        }
        let text = |name: &str| {
            let symbol = symbols.and_then(|s| s.iter().find(|(_, n, ..)| *n == name));
            let character = symbol.map(|&(.., c, _)| c).or_else(|| glyph_character(name.as_bytes()));
            character.map(String::from).or_else(|| telchar_fonts::glyph_name::text(name)).filter(|t| !t.is_empty())
        };
        let table = |table: &[(u8, char)]| table.iter().map(|&(code, c)| (code, c.into())).collect();
        let own = if !is_true_type && base.as_name().is_none() { self.program_names() } else { None };
        let mut map: BTreeMap<u8, String> = match (own, symbols, base.as_name().map(Name::as_bytes)) {
            (Some(names), ..) => names.iter().filter_map(|(code, name)| Some((*code, text(name)?))).collect(),
            (None, Some(symbols), _) => symbols.iter().map(|&(code, _, c, _)| (code, c.into())).collect(),
            (None, None, Some(b"WinAnsiEncoding")) => win_ansi_read().map(|(code, c)| (code, c.into())).collect(),
            (None, None, Some(b"MacRomanEncoding")) => table(tables::MAC_ROMAN),
            (None, None, _) => table(tables::STANDARD),
        };
        let mut code = 0u8;
        for item in self.get(&dict, "Differences")?.as_array().unwrap_or_default() {
            match self.file.resolve(item)? {
                Object::Integer(i) => {
                    code = u8::try_from(i).map_err(|_| err("codes in Differences shall be 0 to 255 (9.6.5.1)"))?;
                }
                Object::Name(name) => {
                    match std::str::from_utf8(name.as_bytes()).ok().and_then(text) {
                        Some(text) => map.insert(code, text),
                        None => map.remove(&code),
                    };
                    code = code.wrapping_add(1);
                }
                _ => return Err(err("Differences shall contain integers and names (Table 112)")),
            }
        }
        Ok(map)
    }

    /// The encoding that is built into the program of a Type 1 font. Damaged
    /// programs say nothing.
    fn program_names(&self) -> Option<BTreeMap<u8, String>> {
        let program = self.program().filter(|program| program.is_cff())?;
        let names = program.encoding().into_iter().map(|(code, n)| (code, n.to_owned())).collect();
        Some(names).filter(|names: &BTreeMap<_, _>| !names.is_empty())
    }

    /// The widths of all codes of a simple font in glyph space, `None` for
    /// characters of standard fonts that are not known, with ascent and
    /// descent for font size 1.
    pub(crate) fn code_widths(&self) -> Result<CodeWidths> {
        let descriptor = self.dictionary(self.dict, "FontDescriptor")?;
        let base = self.base_name()?.0;
        let standard = standard_font(&base);
        let heights = self.heights(&descriptor, standard.map_or((0.9, 0.25), |(_, up, down)| (up, down)))?;
        if let Object::Array(list) = self.get(self.dict, "Widths")? {
            let first = self.get(self.dict, "FirstChar")?.as_integer().unwrap_or(0);
            let missing = self.get(&descriptor, "MissingWidth")?.as_number().unwrap_or(0.0);
            let width = |code: i64| -> Result<Option<f64>> {
                let width = code.checked_sub(first).and_then(|i| usize::try_from(i).ok()).and_then(|i| list.get(i));
                let width = width.map(|o| self.file.resolve(o)).transpose()?;
                Ok(Some(width.and_then(|o| o.as_number()).unwrap_or(missing)))
            };
            return Ok(((0..256).map(width).collect::<Result<_>>()?, heights));
        }
        let widths = match standard {
            Some((None, ..)) => vec![Some(600.0); 256],
            Some((Some(table), ..)) => {
                let encoding = self.encoding()?;
                let width = |code: u8| {
                    let c = encoding.get(&code)?;
                    table.iter().find(|(other, _)| other == c).map(|&(_, w)| f64::from(w))
                };
                (0..=255).map(width).collect()
            }
            None => match symbol_font(&base) {
                Some(symbols) => {
                    let encoding = self.encoding()?;
                    (0..=255).map(|code| symbol_width(symbols, *encoding.get(&code)?)).collect()
                }
                None => return Err(err(format!("the font {base} has no Widths (Table 109)"))),
            },
        };
        Ok((widths, heights))
    }

    fn simple(&self) -> Result<TextFont> {
        let (base, subset) = self.base_name()?;
        let symbols = symbol_font(&base);
        let descriptor = self.dictionary(self.dict, "FontDescriptor")?;
        let standard = standard_font(&base);
        let first = self.get(self.dict, "FirstChar")?.as_integer().unwrap_or(0);
        let widths = self.get(self.dict, "Widths")?;
        let missing = self.get(&descriptor, "MissingWidth")?.as_number().unwrap_or(0.0);
        let mut codes: BTreeMap<char, (Vec<u8>, f64)> = BTreeMap::new();
        for (code, c) in self.encoding()? {
            let width = match &widths {
                Object::Array(widths) => {
                    let index = i64::from(code).checked_sub(first).and_then(|i| usize::try_from(i).ok());
                    match index.and_then(|i| widths.get(i)) {
                        Some(width) => self.file.resolve(width)?.as_number().unwrap_or(missing),
                        None => missing,
                    }
                }
                _ => match standard {
                    Some((Some(table), ..)) => {
                        table.iter().find(|(other, _)| *other == c).map_or(0.0, |&(_, w)| f64::from(w))
                    }
                    Some((None, ..)) => 600.0,
                    None => match symbols {
                        Some(symbols) => symbol_width(symbols, c).unwrap_or(0.0),
                        None => return Err(err(format!("the font {base} has no Widths (Table 109)"))),
                    },
                },
            };
            // Subsets lack characters; those have no width.
            if width > 0.0 || !subset && widths.as_array().is_some() {
                codes.entry(c).or_insert((vec![code], width));
            }
        }
        let default = match (standard, symbols) {
            (Some((_, ascent, descent)), _) => (ascent, descent),
            // The boxes of the fonts, for letters with accents and signs.
            (None, Some(_)) => (0.82, 0.2),
            (None, None) => (0.75, 0.25),
        };
        Ok(TextFont::new(codes, self.heights(&descriptor, default)?))
    }

    /// The widths of the CIDs (9.7.4.3).
    pub(crate) fn cid_widths(&self, cid_font: &Dictionary) -> Result<BTreeMap<i64, f64>> {
        let mut widths = BTreeMap::new();
        let mut room = MAX_RANGES;
        let bad = || err("W shall contain CIDs and widths (9.7.4.3)");
        let items = self.get(cid_font, "W")?;
        let mut items = items.as_array().unwrap_or_default().iter();
        while let Some(first) = items.next() {
            let first = self.file.resolve(first)?.as_integer().ok_or_else(bad)?;
            match self.file.resolve(items.next().ok_or_else(bad)?)? {
                Object::Array(list) => {
                    for (i, width) in (0..).zip(&list) {
                        widths.insert(
                            first.checked_add(i).ok_or_else(bad)?,
                            self.file.resolve(width)?.as_number().ok_or_else(bad)?,
                        );
                    }
                }
                Object::Integer(last) if (0..=0xFFFF).contains(&first) && last <= 0xFFFF => {
                    let width = self.file.resolve(items.next().ok_or_else(bad)?)?.as_number().ok_or_else(bad)?;
                    room -= last.saturating_sub(first).max(0);
                    if room < 0 {
                        return Err(bad());
                    }
                    widths.extend((first..=last).map(|cid| (cid, width)));
                }
                _ => return Err(bad()),
            }
        }
        Ok(widths)
    }

    pub(crate) fn cid_font(&self) -> Result<Dictionary> {
        let descendants = self.get(self.dict, "DescendantFonts")?;
        match descendants.as_array().and_then(<[Object]>::first) {
            Some(font) => Ok(self.file.resolve(font)?.as_dictionary().cloned().unwrap_or_default()),
            None => Err(err("DescendantFonts shall be an array with one font (Table 119)")),
        }
    }

    fn composite(&self) -> Result<TextFont> {
        let map = CMap::read(self)?;
        if map.is_vertical {
            return Err(Error::unsupported("9.7.4.3", "form fields with vertical writing"));
        }
        let cid_font = self.cid_font()?;
        // The first source that the font has (9.10.2).
        let mut characters: Vec<(Vec<u8>, char)> = to_unicode(self.file, self.dict)?
            .into_iter()
            .filter_map(|(code, text)| Some((code, single(&text)?)))
            .collect();
        if characters.is_empty() {
            let texts = map.texts(self, &cid_font)?;
            let of_cid = |cid| single(texts.get(&u16::try_from(cid).ok()?)?);
            if !texts.is_empty() {
                characters.extend(map.codes().into_iter().filter_map(|(code, cid)| Some((code, of_cid(cid)?))));
            }
        }
        if characters.is_empty() {
            characters = self.characters_of_program(&cid_font, &map)?;
        }
        let widths = self.cid_widths(&cid_font)?;
        let default = self.get(&cid_font, "DW")?.as_number().unwrap_or(1000.0);
        let mut codes = BTreeMap::new();
        for (code, c) in characters {
            let (length, cid) = map.next(&code);
            if length == code.len() && !code.is_empty() {
                codes.entry(c).or_insert((code, widths.get(&cid).copied().unwrap_or(default)));
            }
        }
        let descriptor = self.dictionary(&cid_font, "FontDescriptor")?;
        let shaper = self.shaper(&cid_font, &map, &widths, default)?.map(Arc::new);
        Ok(TextFont { shaper, ..TextFont::new(codes, self.heights(&descriptor, (0.75, 0.25))?) })
    }

    /// The program of a font with its rules, if it has any. They are only in
    /// fonts for typing, and in those that are embedded as they are.
    fn shaper(
        &self,
        cid_font: &Dictionary,
        map: &CMap,
        widths: &BTreeMap<i64, f64>,
        default: f64,
    ) -> Result<Option<Shaper>> {
        let Some((program, glyph_of)) = self.true_type(cid_font)? else { return Ok(None) };
        // Reading all of a font takes time.
        let directory = program.get(..1024.min(program.len())).unwrap_or_default();
        if !directory.windows(4).any(|tag| matches!(tag, b"GSUB" | b"GPOS")) {
            return Ok(None);
        }
        let Ok(font) = Font::parse(program) else { return Ok(None) };
        let mut glyphs = BTreeMap::new();
        for (code, cid) in map.codes() {
            let Ok(code) = <[u8; 2]>::try_from(code) else { return Ok(None) };
            let Some(glyph) = glyph_of(cid).filter(|&glyph| glyph < font.num_glyphs()) else { continue };
            let width = widths.get(&cid).copied().unwrap_or(default);
            glyphs.entry(glyph).or_insert((u16::from_be_bytes(code), width));
        }
        Ok(Some(Shaper { font, glyphs }))
    }
}

impl FontReader<'_, '_> {
    /// The embedded TrueType program of a CIDFont, and which glyph a CID has
    /// (9.7.4.2).
    #[allow(clippy::type_complexity)]
    fn true_type(&self, cid_font: &Dictionary) -> Result<Option<(Vec<u8>, impl Fn(i64) -> Option<u16> + use<>)>> {
        let descriptor = self.dictionary(cid_font, "FontDescriptor")?;
        let stream = |dict: &Dictionary, key: &str| -> Result<Option<Vec<u8>>> {
            match dict.get_reference(key).map(|id| self.file.get(id)).transpose()?.flatten() {
                Some(IndirectBody::Stream(stream)) => decode_with(self.file, &stream).map(Some),
                _ => Ok(None),
            }
        };
        let Some(program) = stream(&descriptor, "FontFile2")? else { return Ok(None) };
        let glyphs = stream(cid_font, "CIDToGIDMap")?;
        let glyph_of = move |cid: i64| {
            let cid = u16::try_from(cid).ok()?;
            match &glyphs {
                None => Some(cid),
                Some(table) => table.as_chunks::<2>().0.get(usize::from(cid)).map(|&b| u16::from_be_bytes(b)),
            }
        };
        Ok(Some((program, glyph_of)))
    }

    /// The codes of the characters in the `cmap` table of an embedded
    /// TrueType font, for fonts without `ToUnicode`.
    fn characters_of_program(&self, cid_font: &Dictionary, map: &CMap) -> Result<Vec<(Vec<u8>, char)>> {
        let missing = || Error::unsupported("9.10.2", "form fields with fonts that do not tell their characters");
        let (program, glyph_of) = self.true_type(cid_font)?.ok_or_else(missing)?;
        let font = Font::parse(program).map_err(|_| missing())?;
        let mut by_glyph: BTreeMap<u16, Vec<char>> = BTreeMap::new();
        for c in (' '..=char::MAX).filter(|c| !c.is_control()) {
            if let Some(glyph) = font.glyph_index(c).filter(|&glyph| glyph != 0) {
                by_glyph.entry(glyph).or_default().push(c);
            }
        }
        let mut out = Vec::new();
        for (code, cid) in map.codes() {
            let characters = glyph_of(cid).and_then(|glyph| by_glyph.get(&glyph));
            out.extend(characters.into_iter().flatten().map(|&c| (code.clone(), c)));
        }
        if out.is_empty() { Err(missing()) } else { Ok(out) }
    }

    /// The characters of a Type 3 font (9.6.4).
    fn type3(&self) -> Result<TextFont> {
        let font = GlyphFont::read(self.file, self.dict)?;
        let (codes, heights) = font.characters()?;
        let mut map = BTreeMap::new();
        for (c, code, width) in codes {
            map.entry(c).or_insert((code, width));
        }
        Ok(TextFont::new(map, heights))
    }
}

fn symbol_width(symbols: Symbols, c: char) -> Option<f64> {
    symbols.iter().find(|(.., other, _)| *other == c).map(|&(.., width)| f64::from(width))
}

/// Reads how to show text with a font of an existing file.
pub(crate) fn read_font(file: &PdfFile<'_>, dict: &Dictionary) -> Result<TextFont> {
    let reader = FontReader::new(file, dict);
    match dict.get_name("Subtype").map(Name::as_bytes) {
        Some(b"Type1" | b"MMType1" | b"TrueType") => reader.simple(),
        Some(b"Type0") => reader.composite(),
        Some(b"Type3") => reader.type3(),
        _ => Err(err("a font has no valid Subtype (Table 108)")),
    }
}

/// The same for a font that may belong to a form with these default resources,
/// with the fonts for its glyphs that have colours.
pub(crate) fn read_field_font(
    file: &PdfFile<'_>,
    font: &Object,
    dict: &Dictionary,
    defaults: &Dictionary,
) -> Result<TextFont> {
    let mut out = read_font(file, dict)?;
    if dict.get_name("Subtype").is_some_and(|subtype| *subtype == "Type0") {
        out.read_colors(file, font, dict, defaults)?;
    }
    Ok(out)
}

/// The only character of a text.
fn single(text: &str) -> Option<char> {
    let mut characters = text.chars();
    characters.next().filter(|_| characters.next().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_names() {
        assert_eq!(glyph_character(b"germandbls"), Some('ß'));
        assert_eq!(glyph_character(b"Euro"), Some('€'));
        assert_eq!(glyph_character(b"uni0416"), Some('Ж'));
        assert_eq!(glyph_character(b"u1F600"), Some('😀'));
        assert_eq!(glyph_character(b"uni12"), None);
        assert_eq!(glyph_character(b"a20"), None);
        assert_eq!((glyph_character(b"alpha"), glyph_character(b"Omega")), (Some('α'), Some('Ω')));
    }

    #[test]
    fn standard_widths() {
        let width = |font: &str, c: char| {
            let (table, ..) = standard_font(font).unwrap();
            table.unwrap().iter().find(|(other, _)| *other == c).unwrap().1
        };
        // Values of Adobe's font metric files.
        assert_eq!((width("Helvetica", 'A'), width("Helvetica", 'i')), (667, 222));
        assert_eq!((width("Helvetica-Bold", 'i'), width("Arial,Bold", 'i')), (278, 278));
        assert_eq!((width("Times-Roman", 'm'), width("Times-BoldItalic", 'W')), (778, 889));
        assert!(standard_font("Courier-Bold").unwrap().0.is_none());
        assert!(standard_font("Inter").is_none());
    }

    #[test]
    fn symbol_fonts() {
        let find = |font: &str, c: char| {
            let &(code, _, _, width) = symbol_font(font).unwrap().iter().find(|(.., other, _)| *other == c).unwrap();
            (code, width)
        };
        // Annex D.5 and D.6, and Adobe's font metric files.
        assert_eq!(find("Symbol", 'α'), (0o141, 631));
        assert_eq!(find("Symbol,Bold", '∑'), (0o345, 713));
        assert_eq!(find("SymbolMT", '€'), (0o240, 750));
        assert_eq!(find("ZapfDingbats", '✔'), (0o64, 846));
        assert_eq!(find("ZapfDingbats", '①'), (0o254, 788));
        assert!(symbol_font("SymbolNeu").is_none() && symbol_font("Helvetica").is_none());
    }
}
