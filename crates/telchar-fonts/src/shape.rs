//! Shaping of text: which glyphs a run of text gets by the substitutions of
//! the font (table GSUB of ISO/IEC 14496-22), such as ligatures, contextual
//! alternates and the forms of Arabic letters, and where they are (table
//! GPOS), such as marks on their letters.
//!
//! A run has one font, one script and one direction. Dividing text into such
//! runs (the bidirectional algorithm) and into lines is the task of a layout
//! engine.

mod hangul;
mod indic;
mod khmer;
mod myanmar;
mod position;
mod reach;
mod syllable;
mod universal;

use crate::bidi::is_control;
use crate::bidi_data::{Class, class, mirrored};
use crate::combining::combining_class;
use crate::font::Font;
use crate::joining::{Joining, composed, decomposed, joining};
use crate::layout::{Budget, ClassDef, class_of, coverage_index};
use crate::reader::{Reader, font_error, u16_at};
use crate::variation::Store;
use position::{Attachment, MarkWidth};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use syllable::{Joiner, Script, mask};
use telchar_syntax::{Error, Result};

/// How to shape a run of text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shaping {
    /// Features that are switched on or off: the tag and 0 (off), 1 (on) or
    /// the number of an alternate. Features that typography needs for every
    /// text (`ccmp`, `locl`, `rlig`, `liga`, `clig`, `calt`, `rclt` and those
    /// for the forms of Arabic letters) are on unless they are switched off
    /// here, and so are those for positions (`mark`, `mkmk`, `abvm`, `blwm`,
    /// `curs`, `dist` and `kern`).
    pub features: Vec<([u8; 4], u16)>,
    /// The OpenType tag of the script, such as `latn`. `None` takes the one
    /// of the first letter.
    pub script: Option<[u8; 4]>,
    /// The OpenType tag of the language, such as `TRK ` for Turkish.
    pub language: Option<[u8; 4]>,
    /// Whether the text is for vertical writing. Marks stand on their letters
    /// as in horizontal text.
    pub vertical: bool,
    /// Whether the run goes from right to left, as the bidirectional algorithm
    /// says ([`crate::bidi`]). `None` takes the direction of the letters; then
    /// letters or digits of both directions are an error.
    pub right_to_left: Option<bool>,
}

impl Shaping {
    /// Switches a feature on (1) or off (0), or chooses an alternate.
    #[must_use]
    pub fn with_feature(mut self, tag: &[u8; 4], value: u16) -> Self {
        self.features.retain(|(other, _)| other != tag);
        self.features.push((*tag, value));
        self
    }
}

/// Where a glyph is, in font units. In vertical text, it is relative to the
/// place that the metrics for vertical writing give the glyph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Placement {
    /// How far the glyph is to the right of the pen.
    pub x: i32,
    /// How far it is above the baseline.
    pub y: i32,
    /// How far the pen moves after the glyph, to the right or down, with
    /// kerning. Marks take no room if the font has rules for positions (table
    /// GPOS).
    pub advance: i32,
    /// Whether the glyph is a mark on another one, with which it moves.
    pub is_attached: bool,
}

/// The glyphs for a part of the text that cannot be divided further.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cluster {
    /// The part of the text, as a range of bytes.
    pub text: Range<usize>,
    /// The glyphs. A ligature is one glyph for several characters.
    pub glyphs: Vec<u16>,
    /// The place of each glyph. The pen moves from left to right, also in
    /// text from right to left, where it begins with the last glyph of the
    /// last cluster.
    pub placements: Vec<Placement>,
    /// The characters that each glyph stands for. Marks have their own ones,
    /// if the characters of all glyphs together are equivalent to the text:
    /// marks can be in another order. Otherwise the first glyph stands for
    /// the whole text, and the others for nothing.
    pub characters: Vec<String>,
}

/// A shaped run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapedRun {
    /// The clusters in the order of the text.
    pub clusters: Vec<Cluster>,
    /// Whether the text runs from right to left, so that the last cluster is
    /// the leftmost one.
    pub right_to_left: bool,
}

/// A glyph of a line, with its place and the text that it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownGlyph<'r> {
    /// The glyph.
    pub glyph: u16,
    /// How far it is to the right of the start of the run, in font units.
    pub x: i32,
    /// How far it is above the baseline.
    pub y: i32,
    /// How far the pen moves after it. The sum is the width of the run.
    pub advance: i32,
    /// Whether it is a mark on another glyph.
    pub is_attached: bool,
    /// The bytes of the text that its cluster stands for. All glyphs of a
    /// cluster have the same: it is selected as a whole.
    pub text: Range<usize>,
    /// The characters that the glyph itself stands for
    /// ([`Cluster::characters`]), which is nothing for some.
    pub characters: &'r str,
}

impl ShapedRun {
    /// The glyphs of horizontal text in the order in which they are shown,
    /// from left to right, with their places.
    ///
    /// Clusters and the glyphs in them are in the order of the text. In a run
    /// from right to left, both are turned around here, so that marks come
    /// before their letter, as other shaping engines return them. Only the
    /// clusters turned around would be wrong: marks have places relative to
    /// the pen, which the letter moves.
    ///
    /// ```
    /// use telchar_fonts::{Font, Shaping};
    ///
    /// let font = Font::parse(&include_bytes!("../../../tests/fixtures/fonts/TelcharTestMarks.ttf")[..])?;
    /// // The letter shin with a vowel sign and a dot, and another shin.
    /// let run = font.shape("\u{5E9}\u{5B8}\u{5C1}\u{5E9}", &Shaping::default())?;
    /// let glyphs = run.left_to_right();
    /// // The second letter is on the left.
    /// assert_eq!((glyphs[0].x, glyphs[0].text.clone(), glyphs[0].characters), (0, 6..8, "\u{5E9}"));
    /// // The marks have a cluster together, because the font wants them in
    /// // another order than the text has.
    /// assert_eq!([&glyphs[1], &glyphs[2]].map(|g| (g.text.clone(), g.characters)), [
    ///     (2..6, "\u{5B8}"),
    ///     (2..6, "\u{5C1}"),
    /// ]);
    /// assert_eq!((glyphs[3].x, glyphs[3].text.clone()), (glyphs[0].advance, 0..2));
    /// # Ok::<(), telchar_syntax::Error>(())
    /// ```
    #[must_use]
    pub fn left_to_right(&self) -> Vec<ShownGlyph<'_>> {
        let mut glyphs: Vec<_> = self
            .clusters
            .iter()
            .flat_map(|cluster| {
                let characters = cluster.characters.iter().map(String::as_str).chain(std::iter::repeat(""));
                cluster.glyphs.iter().zip(&cluster.placements).zip(characters).map(
                    move |((&glyph, place), characters)| ShownGlyph {
                        glyph,
                        x: place.x,
                        y: place.y,
                        advance: place.advance,
                        is_attached: place.is_attached,
                        text: cluster.text.clone(),
                        characters,
                    },
                )
            })
            .collect();
        if self.right_to_left {
            glyphs.reverse();
        }
        let mut pen = 0i32;
        for glyph in &mut glyphs {
            glyph.x = glyph.x.saturating_add(pen);
            pen = pen.saturating_add(glyph.advance);
        }
        glyphs
    }
}

const RIGHT_TO_LEFT: &[(u32, u32)] =
    &[(0x0590, 0x08FF), (0xFB1D, 0xFDFF), (0xFE70, 0xFEFC), (0x10800, 0x10FFF), (0x1E800, 0x1EFFF)];

fn within(ranges: &[(u32, u32)], c: char) -> bool {
    ranges.iter().any(|&(first, last)| (first..=last).contains(&u32::from(c)))
}

/// Scripts by their letters, for the choice of rules in fonts.
const SCRIPTS: &[(u32, u32, &[u8; 4])] = &[
    (0x41, 0x24F, b"latn"),
    (0x250, 0x2AF, b"latn"),
    (0x370, 0x3FF, b"grek"),
    (0x400, 0x52F, b"cyrl"),
    (0x531, 0x58F, b"armn"),
    (0x590, 0x5FF, b"hebr"),
    (0x600, 0x6FF, b"arab"),
    (0x700, 0x74F, b"syrc"),
    (0x750, 0x77F, b"arab"),
    (0x780, 0x7BF, b"thaa"),
    (0x860, 0x86F, b"syrc"),
    (0x870, 0x8FF, b"arab"),
    (0xE00, 0xE7F, b"thai"),
    (0xE80, 0xEFF, b"lao "),
    (0x10A0, 0x10FF, b"geor"),
    (0x1100, 0x11FF, b"hang"),
    (0x1200, 0x139F, b"ethi"),
    (0x13A0, 0x13FF, b"cher"),
    (0x1E00, 0x1EFF, b"latn"),
    (0x1F00, 0x1FFF, b"grek"),
    (0x3041, 0x30FF, b"kana"),
    (0x3105, 0x312F, b"bopo"),
    (0x3131, 0x318E, b"hang"),
    (0x3400, 0x4DBF, b"hani"),
    (0x4E00, 0x9FFF, b"hani"),
    (0xA960, 0xA97C, b"hang"),
    (0xAC00, 0xD7A3, b"hang"),
    (0xD7B0, 0xD7FB, b"hang"),
    (0xF900, 0xFAFF, b"hani"),
    (0xFB1D, 0xFB4F, b"hebr"),
    (0xFB50, 0xFDFF, b"arab"),
    (0xFE70, 0xFEFC, b"arab"),
    (0x20000, 0x3FFFF, b"hani"),
];

fn script_of(text: &str) -> Option<[u8; 4]> {
    text.chars().filter(|c| c.is_alphabetic() && !matches!(c, 'ª' | 'º')).find_map(|c| {
        let code = u32::from(c);
        SCRIPTS.iter().find(|s| (s.0..=s.1).contains(&code)).map(|s| *s.2)
    })
}

/// A number for the script of a letter, to tell different scripts apart.
/// `None` for characters that belong to many scripts.
pub(crate) fn script_number(c: char) -> Option<u32> {
    let code = u32::from(c);
    if let Some(first) = syllable::first_of_script(c) {
        return Some(first);
    }
    if !c.is_alphabetic() || matches!(c, 'ª' | 'º') {
        return None;
    }
    SCRIPTS.iter().find(|s| (s.0..=s.1).contains(&code)).map(|s| u32::from_be_bytes(*s.2))
}

/// What a text needs to look right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    /// One glyph for each character, one after the other, is right, though
    /// rules of the font can make it look better.
    Nothing,
    /// There are marks, which can need a place on their letters, or
    /// characters that change others, such as selectors and joiners.
    Marks,
    /// Letters run from right to left.
    Order,
    /// Letters join their neighbours or change places, so that the text is
    /// wrong without the rules of the font. Whether it runs from right to
    /// left is not said.
    Rules,
}

impl Need {
    /// What a text needs, at most.
    ///
    /// ```
    /// use telchar_fonts::Need;
    ///
    /// assert_eq!(Need::of("Straße 5"), Need::Nothing);
    /// assert_eq!(Need::of("x\u{302}"), Need::Marks);
    /// assert_eq!(Need::of("שלום"), Need::Order);
    /// assert_eq!(Need::of("سلام"), Need::Rules);
    /// assert_eq!(Need::of("हिन्दी"), Need::Rules);
    /// ```
    #[must_use]
    pub fn of(text: &str) -> Self {
        // Most texts have no such characters.
        if text.chars().all(|c| c < '\u{300}') {
            return Self::Nothing;
        }
        text.chars().map(Self::of_character).max().unwrap_or(Self::Nothing)
    }

    fn of_character(c: char) -> Self {
        let code = u32::from(c);
        if code < 0x300 {
            return Self::Nothing;
        }
        // Forms of Arabic letters that are characters of their own do not
        // change any more.
        let is_form = matches!(code, 0xFB50..=0xFDFF | 0xFE70..=0xFEFC);
        match joining(c) {
            _ if is_form => Self::Order,
            Some(Joining::Dual | Joining::Left | Joining::Right) => Self::Rules,
            _ if syllable::first_of_script(c).is_some() || hangul::is_letter(c) => Self::Rules,
            Some(Joining::Transparent) if !is_format(c) => Self::Marks,
            _ if matches!(class(c), Class::R | Class::Al | Class::An) || is_control(c) => Self::Order,
            // Joiners and selectors, and parts of emoji: colours of skin and
            // the letters of flags.
            _ if is_invisible(c) || matches!(code, 0x1F3FB..=0x1F3FF | 0x1F1E6..=0x1F1FF) => Self::Marks,
            _ => Self::Nothing,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Item {
    glyph: u16,
    /// The characters that the glyph stands for, as a range of bytes.
    text: Range<usize>,
    /// The features with limits that apply, as bits of [`mask`].
    mask: u32,
    /// The syllable, for scripts whose signs change places, or 0.
    syllable: u32,
    /// What the character is in its syllable; a bit for the rules of the
    /// script, or 0.
    category: u64,
    /// Where it is in its syllable.
    position: u8,
    /// Whether the character belongs to a word.
    is_word: bool,
    joiner: Option<Joiner>,
    is_substituted: bool,
    is_ligated: bool,
    /// Whether the last change was a division into several glyphs.
    is_multiplied: bool,
    /// The ligature that this is or to which the mark belongs, or 0.
    ligature: usize,
    /// The part of the ligature that the mark follows, from 1, or the number
    /// among the glyphs that replace a single one. 0 for ligatures.
    component: usize,
    /// How many parts the ligature has; 0 for other glyphs.
    parts: usize,
    /// Whether it is one of several glyphs that replace a single one.
    is_part: bool,
    x: i32,
    y: i32,
    advance: i32,
    attachment: Option<Attachment>,
}

impl Item {
    fn placement(&self) -> Placement {
        let is_attached = self.attachment.is_some_and(|a| !a.is_cursive);
        Placement { x: self.x, y: self.y, advance: self.advance, is_attached }
    }
}

/// The order of marks on a letter for shaping. Fonts expect another one for
/// some Arabic and Hebrew marks than the canonical order: a shadda, a dagesh
/// or the dot of a shin is nearer to the letter than vowels.
fn mark_order(c: char) -> u8 {
    match c {
        // Tibetan: a sign that belongs to the letter, and one below all others
        '\u{F39}' => return 127,
        '\u{FC6}' => return 254,
        // Tai Tham: the sign that puts the next letter below
        '\u{1A60}' => return 254,
        _ => {}
    }
    match combining_class(c) {
        // Hebrew
        class @ 10..=26 => {
            const ORDER: [u8; 17] = [22, 15, 16, 17, 23, 18, 19, 20, 21, 14, 24, 12, 25, 13, 10, 11, 26];
            ORDER.get(usize::from(class - 10)).copied().unwrap_or(class)
        }
        // Arabic: first the shadda, then the vowels.
        33 => 27,
        class @ 27..=32 => class + 1,
        // Thai: sara u and sara uu
        103 => 3,
        // Telugu: signs for the length of a vowel, before the virama
        84 => 4,
        91 => 5,
        // Tibetan: first the vowels below
        130 => 132,
        132 => 131,
        class => class,
    }
}

/// Arabic marks that change the letter, such as a hamza, which come before
/// vowels (UTR #53).
fn changes_letter(c: char) -> bool {
    matches!(
        u32::from(c),
        0x654 | 0x655 | 0x658 | 0x6DC | 0x6E3 | 0x6E7 | 0x6E8 | 0x8CA | 0x8CB | 0x8CD..=0x8CF | 0x8D3 | 0x8F3
    )
}

/// Characters and the part of the text that each one stands for.
type Characters = Vec<(char, Range<usize>)>;

/// Lets characters that changed places stand for their text together.
fn merge(characters: &mut [(char, Range<usize>)]) {
    let start = characters.iter().map(|c| c.1.start).min().unwrap_or(0);
    let end = characters.iter().map(|c| c.1.end).max().unwrap_or(0);
    characters.iter_mut().for_each(|c| c.1 = start..end);
}

/// Puts the marks of each letter into the order that fonts expect.
fn order_marks(characters: &mut Characters) {
    let mut start = 0;
    while start < characters.len() {
        let length = characters[start..].iter().take_while(|c| mark_order(c.0) != 0).count();
        let marks = &mut characters[start..start + length];
        if marks.len() > 1 {
            let before: Vec<char> = marks.iter().map(|m| m.0).collect();
            marks.sort_by_key(|m| mark_order(m.0));
            let mut front = 0;
            for class in [220, 230] {
                let lower = marks[front..].iter().take_while(|m| mark_order(m.0) < class).count();
                let changing = marks[front + lower..]
                    .iter()
                    .take_while(|m| mark_order(m.0) == class && changes_letter(m.0))
                    .count();
                marks[front..front + lower + changing].rotate_right(changing);
                front += changing;
            }
            if marks.iter().map(|m| m.0).ne(before) {
                merge(marks);
            }
        }
        start += length + 1;
    }
}

/// Whether two texts differ only in the order of marks that do not interact,
/// such as one above and one below the letter.
fn is_equivalent(a: &str, b: &str) -> bool {
    let ordered = |text: &str| {
        let mut characters: Vec<char> = text.chars().collect();
        for marks in characters.split_mut(|&c| combining_class(c) == 0) {
            marks.sort_by_key(|&c| combining_class(c));
        }
        characters
    };
    a == b || ordered(a) == ordered(b)
}

/// Divides the Thai and Lao vowels that consist of a ring above the letter and
/// a glyph after it. Tone marks are above the ring.
fn divide_vowels(characters: &mut Characters, has_glyph: impl Fn(char) -> bool) {
    let mut at = 0;
    while at < characters.len() {
        let parts = match characters[at].0 {
            '\u{E33}' => ('\u{E4D}', '\u{E32}'),
            '\u{EB3}' => ('\u{ECD}', '\u{EB2}'),
            _ => {
                at += 1;
                continue;
            }
        };
        if has_glyph(parts.0) && has_glyph(parts.1) {
            let is_above = |c: char| matches!(u32::from(c) & !0x80, 0xE31 | 0xE34..=0xE37 | 0xE3B | 0xE47..=0xE4E);
            let above = characters[..at].iter().rev().take_while(|c| is_above(c.0)).count();
            characters[at].0 = parts.1;
            let range = characters[at].1.clone();
            characters.insert(at - above, (parts.0, range));
            merge(&mut characters[at - above..at + 2]);
            at += 1;
        }
        at += 1;
    }
}

impl Font {
    /// Shapes a run of text. Characters that the font does not cover are an
    /// error, and so are text with letters or digits of both directions (see
    /// [`crate::bidi`]), and letters that join if the font has no rules for
    /// that.
    ///
    /// Variation selectors choose the form of a character that the font has
    /// for them (`cmap` format 14); without such a form, the usual one is
    /// shown. Single letters of Korean are put together to syllables.
    ///
    /// In many scripts of South and South East Asia, such as Devanagari,
    /// Khmer and Myanmar, letters are joined and signs change places within a
    /// syllable. All glyphs of a syllable belong to one or several clusters in
    /// the order of writing. Signs without a letter get a dotted circle. Text
    /// in two of these scripts, or with a font that has no rules for the
    /// script, is an error.
    ///
    /// Marks are placed by the rules of the font (table GPOS). A font without
    /// such rules leaves them where their own metrics put them.
    pub fn shape(&self, text: &str, shaping: &Shaping) -> Result<ShapedRun> {
        let mut items = Vec::new();
        let syllables = Script::of(text)?;
        let (mut to_right, mut to_left) = (false, false);
        for c in text.chars() {
            // Digits of some scripts run from right to left, too.
            if c.is_numeric() && matches!(class(c), Class::R) || c.is_alphabetic() && within(RIGHT_TO_LEFT, c) {
                to_left = true;
            } else if c.is_numeric() || c.is_alphabetic() {
                to_right = true;
            }
        }
        if !to_left && !to_right {
            // Marks alone.
            to_left = text.chars().any(|c| within(RIGHT_TO_LEFT, c));
        }
        if let Some(direction) = shaping.right_to_left {
            to_left = direction;
        } else if to_left && to_right {
            return Err(Error::unsupported(
                "9.4",
                "text with letters or digits of both directions needs the bidirectional algorithm (telchar_fonts::bidi); shape each run alone",
            ));
        }
        let scripts: Vec<[u8; 4]> = match (shaping.script, syllables) {
            (Some(script), _) => vec![script],
            (None, Some(syllables)) => syllables.tags(),
            (None, None) => script_of(text).into_iter().collect(),
        };
        let gdef = self.table(b"GDEF");
        let mut positions = match self.table(b"GPOS") {
            Some(gpos) => {
                let features = position::features(shaping.vertical);
                Some(Rules {
                    variations: self.layout_variations(),
                    right_to_left: to_left && !shaping.vertical,
                    ..Rules::new(gpos, gdef, self.coordinates(), &scripts, shaping, &features, true)?
                })
            }
            None => None,
        };
        let places_marks = positions.as_ref().is_some_and(|p| p.places_marks);

        let mut characters: Characters = Vec::new();
        for (at, c) in text.char_indices() {
            let range = at..at + c.len_utf8();
            let c = if to_left { mirrored(c) } else { c };
            if syllables.is_none() && places_marks && self.text_glyph(c).is_none() {
                self.divide(c, &mut characters, &range);
            } else {
                characters.push((c, range));
            }
        }
        if let Some(syllables) = syllables {
            characters = syllables.prepare(self, characters);
        } else {
            order_marks(&mut characters);
            if places_marks {
                divide_vowels(&mut characters, |c| self.glyph_index(c).is_some());
            }
        }
        let (characters, chosen) = self.choose_variants(hangul::prepare(self, self.compose(characters)));
        for ((c, range), chosen) in characters.iter().zip(chosen) {
            let joiner = Joiner::of(*c);
            let glyph = chosen.or_else(|| self.text_glyph(*c)).or(joiner.map(|_| 0)).ok_or_else(|| {
                let name = self.postscript_name().unwrap_or_default();
                Error::new(
                    telchar_syntax::ErrorKind::InvalidContent,
                    format!("character U+{:04X} is not in font {name}", u32::from(*c)),
                )
            })?;
            items.push(Item { glyph, joiner, mask: mask::GLOBAL, text: range.clone(), ..Item::default() });
        }
        if let Some(syllables) = syllables {
            syllables.divide(&characters, &mut items);
        }
        // What fonts do not say about their marks, characters do.
        let marks: BTreeSet<u16> =
            characters.iter().zip(&items).filter(|(c, _)| is_combining_mark(c.0)).map(|(_, i)| i.glyph).collect();
        let letters: Vec<char> = characters.iter().map(|c| c.0).collect();
        join(&letters, &mut items);
        let has_jamo = hangul::choose_forms(&characters, &mut items);
        let is_joined = syllables.is_none_or(|script| script.joins)
            && items.iter().any(|i| i.mask & (mask::INIT | mask::MEDI | mask::FINA) != 0);
        let is_chosen = |(tag, _): &([u8; 4], u16)| matches!(tag, b"curs" | b"init" | b"medi" | b"fina");
        let mut can_join = positions.as_ref().is_some_and(|p| p.has(b"curs")) || shaping.features.iter().any(is_chosen);
        let mut can_stack = false;
        if let Some(gsub) = self.table(b"GSUB") {
            let mut features = syllables.map_or_else(|| default_features(shaping.vertical), Script::features);
            if has_jamo {
                // Contextual alternates are not meant for these letters.
                features.retain(|feature| feature.tag != *b"calt");
            }
            let mut rules = Rules::new(gsub, gdef, self.coordinates(), &scripts, shaping, &features, false)?;
            rules.places_marks = places_marks;
            rules.definitions.marks.clone_from(&marks);
            if let Some(syllables) = syllables {
                syllables.check(Some(&rules))?;
            }
            can_join |= [b"init", b"medi", b"fina"].into_iter().any(|tag| rules.has(tag));
            can_stack = [b"ljmo", b"vjmo", b"tjmo"].into_iter().any(|tag| rules.has(tag));
            if rules.has(b"stch") && text.contains('\u{70F}') {
                return Err(Error::unsupported("9.4", "the Syriac mark for abbreviations (U+070F)"));
            }
            rules.apply(&mut items, self.num_glyphs(), |stage, items| match syllables {
                Some(syllables) => syllables.before(stage, self, Some(&rules), items),
                None => Ok(()),
            })?;
        } else if let Some(syllables) = syllables {
            syllables.order_only(self, &mut items)?;
        }
        if is_joined && !can_join || has_jamo && !can_stack {
            // Letters side by side could look like a right text.
            return Err(Error::unsupported("9.4", "letters that join, with a font that has no rules for them"));
        }
        // Joiners have done their work, and are not shown.
        items.retain(|item| item.joiner.is_none() || item.is_substituted);
        let wants = |tag: &[u8; 4]| !shaping.features.contains(&(*tag, 0));
        if let Some(positions) = &mut positions {
            positions.definitions.marks = marks;
        }
        if shaping.vertical {
            for i in 0..items.len() {
                let next = items.get(i + 1).filter(|_| wants(b"vkrn")).map(|n| n.glyph);
                let glyph = items[i].glyph;
                let kerning = next.map_or(0, |next| self.vertical_kerning(glyph, next));
                items[i].advance = i32::from(self.vertical_advance(glyph)) + i32::from(kerning);
            }
            if let Some(rules) = &positions {
                position::place_vertically(self, &mut items, rules)?;
            }
        } else {
            let width = match syllables {
                Some(syllables) if syllables.marks_take_room() => MarkWidth::Own,
                Some(_) => MarkWidth::NoneBefore,
                None => MarkWidth::NoneAfter,
            };
            position::place(self, &mut items, positions.as_ref(), wants(b"kern"), to_left, width)?;
        }

        // Glyphs whose characters overlap belong together.
        let mut clusters: Vec<Cluster> = Vec::new();
        for item in items {
            match clusters.last_mut() {
                Some(last) if item.text.start < last.text.end => {
                    last.text = last.text.start.min(item.text.start)..last.text.end.max(item.text.end);
                    last.glyphs.push(item.glyph);
                    last.placements.push(item.placement());
                    // The characters of glyphs can have changed places.
                    let start = item.text.start;
                    while let Some(i) = clusters.len().checked_sub(2).filter(|&i| start < clusters[i].text.end) {
                        let Some(last) = clusters.pop() else { break };
                        let before = &mut clusters[i];
                        before.text = before.text.start.min(last.text.start)..before.text.end.max(last.text.end);
                        before.glyphs.extend(last.glyphs);
                        before.placements.extend(last.placements);
                    }
                }
                _ => clusters.push(Cluster {
                    characters: Vec::new(),
                    placements: vec![item.placement()],
                    text: item.text,
                    glyphs: vec![item.glyph],
                }),
            }
        }
        // Characters without a glyph belong to the cluster before.
        let mut end = text.len();
        for cluster in clusters.iter_mut().rev() {
            cluster.text.end = end;
            end = cluster.text.start;
        }
        if let Some(first) = clusters.first_mut() {
            first.text.start = 0;
        }
        for cluster in &mut clusters {
            cluster.characters = self.characters(text.get(cluster.text.clone()).unwrap_or_default(), &cluster.glyphs);
        }
        Ok(ShapedRun { clusters, right_to_left: to_left })
    }

    /// Which characters each glyph of a cluster stands for.
    fn characters(&self, text: &str, glyphs: &[u16]) -> Vec<String> {
        let mut rest: Vec<char> = text.chars().collect();
        let mut out = vec![String::new(); glyphs.len()];
        for (own, &glyph) in out.iter_mut().zip(glyphs).skip(1) {
            let is_own = |c: &char| is_combining_mark(*c) && self.glyph_index(*c) == Some(glyph);
            if let Some(at) = rest.iter().position(is_own) {
                own.push(rest.remove(at));
            }
        }
        if let Some(first) = out.first_mut() {
            *first = rest.into_iter().collect();
        }
        if !is_equivalent(&out.concat(), text) {
            out.fill(String::new());
        }
        if out.iter().all(String::is_empty)
            && let Some(first) = out.first_mut()
        {
            text.clone_into(first);
        }
        out
    }

    /// Divides a character without a glyph into a letter and marks, if the
    /// font has glyphs for these.
    fn divide(&self, c: char, characters: &mut Characters, range: &Range<usize>) {
        let mut letter = c;
        let mut marks = Vec::new();
        while self.glyph_index(letter).is_none() {
            match decomposed(letter) {
                Some((first, mark)) if self.glyph_index(mark).is_some() => {
                    letter = first;
                    marks.push(mark);
                }
                _ => {
                    (letter, marks) = (c, Vec::new());
                    break;
                }
            }
        }
        characters.extend(std::iter::once(letter).chain(marks.into_iter().rev()).map(|c| (c, range.clone())));
    }

    /// Finds the glyphs that variation selectors choose. Selectors for which
    /// the font has no form remain; they are not shown.
    fn choose_variants(&self, characters: Characters) -> (Characters, Vec<Option<u16>>) {
        let mut out = Characters::with_capacity(characters.len());
        let mut chosen: Vec<Option<u16>> = Vec::with_capacity(characters.len());
        for (c, range) in characters {
            if is_variation_selector(c)
                && let (Some(last), Some(glyph @ None)) = (out.last_mut(), chosen.last_mut())
                && let Some(form) = self.variant_glyph(last.0, c)
            {
                *glyph = Some(form);
                last.1.end = last.1.end.max(range.end);
                continue;
            }
            out.push((c, range));
            chosen.push(None);
        }
        (out, chosen)
    }

    /// Composes letters and marks: one glyph is better than two, if the font
    /// has it.
    fn compose(&self, characters: Characters) -> Characters {
        let mut letter = 0;
        let mut out: Characters = Vec::with_capacity(characters.len());
        for (c, range) in characters {
            let class = mark_order(c);
            // A mark of the same kind between both stays nearer to the letter.
            let is_next = out.len() == letter + 1 || out.last().is_some_and(|last| mark_order(last.0) < class);
            if is_next
                && let Some(first) = out.get_mut(letter)
                && !syllable::stays_divided(first.0)
                // The Bengali letter is one that the normal forms leave divided.
                && let Some(both) =
                    if (first.0, c) == ('\u{9AF}', '\u{9BC}') { Some('\u{9DF}') } else { composed(first.0, c) }
                && self.glyph_index(both).is_some()
            {
                *first = (both, first.1.start.min(range.start)..first.1.end.max(range.end));
                continue;
            }
            out.push((c, range));
            if class == 0 {
                letter = out.len() - 1;
            }
        }
        out
    }
}

/// Chooses the forms of letters that join their neighbours.
fn join(characters: &[char], items: &mut [Item]) {
    let letters: Vec<(usize, Option<Joining>)> = characters
        .iter()
        .map(|&c| joining(c))
        .enumerate()
        .filter(|(_, kind)| *kind != Some(Joining::Transparent))
        .collect();
    let is_alaph = |index: usize| characters.get(index) == Some(&'\u{710}');
    let to_next = |kind: Option<Joining>| matches!(kind, Some(Joining::Dual | Joining::Left | Joining::Causing));
    let to_last = |kind: Option<Joining>| matches!(kind, Some(Joining::Dual | Joining::Right | Joining::Causing));
    for (n, &(index, kind)) in letters.iter().enumerate() {
        if !matches!(kind, Some(Joining::Dual | Joining::Left | Joining::Right)) {
            continue;
        }
        let before = n.checked_sub(1).is_some_and(|i| to_next(letters[i].1)) && to_last(kind);
        let after = letters.get(n + 1).is_some_and(|l| to_last(l.1)) && to_next(kind);
        if let Some(item) = items.get_mut(index) {
            if is_alaph(index) {
                let last = n.checked_sub(1).map(|i| letters[i]).filter(|last| last.1.is_some());
                let is_end = letters.get(n + 1).is_none_or(|next| next.1.is_none());
                item.mask |= alaph_form(before, last.and_then(|last| characters.get(last.0)), is_end);
                continue;
            }
            let form = match (before, after) {
                (false, false) => mask::ISOL,
                (false, true) => mask::INIT,
                (true, true) => mask::MEDI,
                (true, false) => mask::FINA,
            };
            item.mask |= form;
            // Selectors for the forms of Mongolian letters go with them.
            let next = characters.iter().zip(&mut *items).skip(index + 1);
            next.take_while(|(c, _)| matches!(u32::from(**c), 0x180B..=0x180D | 0x180F)).for_each(|i| i.1.mask |= form);
        }
    }
}

/// The form of the Syriac letter Alaph, which depends on the letter before it:
/// whether that joins it, and whether it is a Dalath or Rish.
fn alaph_form(is_joined: bool, last: Option<&char>, is_end: bool) -> u32 {
    match last {
        Some(_) if is_joined => {
            if is_end {
                mask::FINA
            } else {
                mask::MED2
            }
        }
        Some('\u{715}' | '\u{716}' | '\u{72A}' | '\u{72F}') if is_end => mask::FIN3,
        Some(_) if is_end => mask::FIN2,
        _ => mask::ISOL,
    }
}

/// A feature of the plan for a script.
#[derive(Debug, Clone, Copy)]
struct Feature {
    tag: [u8; 4],
    /// The lookups of a stage see what the stages before have made.
    stage: usize,
    /// To which glyphs it applies.
    mask: u32,
    rule: Matching,
}

/// Which glyphs the lookups of a feature see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Matching {
    /// Only those of one syllable.
    per_syllable: bool,
    /// Whether a non-joiner is seen in a context.
    sees_non_joiner: bool,
    /// Whether a joiner is seen.
    sees_joiner: bool,
}

impl Feature {
    fn new(tag: &[u8; 4], stage: usize) -> Self {
        Self { tag: *tag, stage, mask: mask::GLOBAL, rule: Matching::default() }
    }

    fn per_syllable(mut self) -> Self {
        self.rule.per_syllable = true;
        self
    }

    /// The font has rules for joiners in this feature.
    fn with_joiner(mut self) -> Self {
        self.rule.sees_joiner = true;
        self
    }

    /// The font has rules for joiners and non-joiners in this feature.
    fn with_joiners(mut self) -> Self {
        self.rule.sees_non_joiner = true;
        self.with_joiner()
    }
}

/// Where the next glyphs of a rule are.
#[derive(Debug, Clone, Copy)]
struct Side {
    forward: bool,
    /// Whether they are around the input, which does not change them.
    is_context: bool,
    /// The syllable to which they have to belong.
    syllable: Option<u32>,
}

impl Side {
    fn input(syllable: Option<u32>) -> Self {
        Self { forward: true, is_context: false, syllable }
    }
}

/// Substitutions for scripts without syllables.
fn default_features(vertical: bool) -> Vec<Feature> {
    let mut out = vec![Feature::new(b"rvrn", 0), Feature::new(b"ccmp", 1), Feature::new(b"locl", 1)];
    let letters = [(b"ljmo", mask::LJMO), (b"vjmo", mask::VJMO), (b"tjmo", mask::TJMO)];
    out.extend(letters.map(|(tag, mask)| Feature { mask, ..Feature::new(tag, 1) }));
    let forms = [
        (b"isol", mask::ISOL),
        (b"fina", mask::FINA),
        (b"fin2", mask::FIN2),
        (b"fin3", mask::FIN3),
        (b"medi", mask::MEDI),
        (b"med2", mask::MED2),
        (b"init", mask::INIT),
    ];
    out.extend((2..).zip(forms).map(|(stage, (tag, mask))| Feature { mask, ..Feature::new(tag, stage) }));
    out.push(Feature::new(b"rlig", 9));
    out.extend([b"calt", b"clig", b"liga", b"rclt"].map(|tag| Feature::new(tag, 10)));
    if vertical {
        out.push(Feature::new(b"vert", 10));
    }
    // Only to know whether the font has it.
    out.push(Feature { mask: 0, ..Feature::new(b"stch", 10) });
    out
}

/// Whether a character is a mark that stands above, below or in the letter
/// before it.
#[must_use]
pub fn is_combining_mark(c: char) -> bool {
    joining(c) == Some(Joining::Transparent) && !is_format(c) && !is_invisible(c)
}

/// Whether a character chooses the form of the one before it, and is not
/// shown itself: for example, whether an emoji is coloured, or one of several
/// ways to write a Chinese or Japanese character.
#[must_use]
pub fn is_variation_selector(c: char) -> bool {
    matches!(u32::from(c), 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)
}

/// Whether a character is never shown itself, so that a font does not need a
/// glyph for it: joiners, controls for the direction and selectors.
#[must_use]
pub fn is_invisible(c: char) -> bool {
    Joiner::of(c).is_some()
}

/// Characters that control others and are no marks.
fn is_format(c: char) -> bool {
    matches!(
        u32::from(c),
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890 | 0x891 | 0x8E2 | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF
    )
}

/// The lookups of a stage in their order: to which glyphs they apply, the
/// value of the feature and what they see.
type Stage = BTreeMap<u16, (u32, u16, Matching)>;

/// The substitutions or the positions of a font that apply to a run.
struct Rules<'a> {
    /// The table GSUB or GPOS.
    table: &'a [u8],
    has_positions: bool,
    lookup_list: usize,
    definitions: Definitions<'a>,
    stages: Vec<Stage>,
    /// The lookups of each feature that the script has.
    lookups: BTreeMap<[u8; 4], Vec<u16>>,
    /// The script for which the rules are, if the font has one that fits.
    script: Option<[u8; 4]>,
    /// Whether the font has rules for the places of marks.
    places_marks: bool,
    /// Whether it has rules for kerning.
    has_kerning: bool,
    right_to_left: bool,
    variations: Store,
    /// How many subtables, rules and ligatures may still be compared.
    steps: Cell<usize>,
}

/// The table GDEF: which glyphs are marks.
#[derive(Default)]
struct Definitions<'a> {
    data: &'a [u8],
    classes: Option<ClassDef>,
    mark_classes: Option<ClassDef>,
    mark_sets: usize,
    /// The glyphs of characters that are marks, for fonts without classes.
    marks: BTreeSet<u16>,
}

impl<'a> Definitions<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let version = r.u32()?;
        let classes = usize::from(r.u16()?);
        r.skip(4)?;
        let mark_classes = usize::from(r.u16()?);
        let mark_sets = if version >= 0x0001_0002 { usize::from(r.u16()?) } else { 0 };
        let class_def = |at: usize| if at == 0 { Ok(None) } else { ClassDef::parse(data, at).map(Some) };
        let (classes, mark_classes) = (class_def(classes)?, class_def(mark_classes)?);
        Ok(Self { data, classes, mark_classes, mark_sets, marks: BTreeSet::new() })
    }

    fn class(&self, glyph: u16) -> u16 {
        match &self.classes {
            Some(classes) => classes.class(glyph),
            None if self.marks.contains(&glyph) => 3,
            None => 0,
        }
    }

    fn is_mark(&self, glyph: u16) -> bool {
        self.class(glyph) == 3
    }

    /// Whether a lookup with these flags does not see a glyph.
    fn ignores(&self, flags: u16, mark_set: Option<u16>, glyph: u16) -> bool {
        match self.class(glyph) {
            1 => flags & 2 != 0,
            2 => flags & 4 != 0,
            3 if flags & 8 != 0 => true,
            3 if mark_set.is_some() => !mark_set.is_some_and(|set| self.in_mark_set(set, glyph).unwrap_or(false)),
            3 if flags & 0xFF00 != 0 => self.mark_classes.as_ref().map_or(0, |c| c.class(glyph)) != flags >> 8,
            _ => false,
        }
    }

    fn in_mark_set(&self, set: u16, glyph: u16) -> Result<bool> {
        if self.mark_sets == 0 || set >= u16_at(self.data, self.mark_sets + 2)? {
            return Ok(false);
        }
        let at = Reader::at(self.data, self.mark_sets + 4 + usize::from(set) * 4).u32()? as usize;
        Ok(coverage_index(self.data, self.mark_sets + at, glyph)?.is_some())
    }
}

/// A lookup while it is applied.
struct Lookup {
    kind: u16,
    flags: u16,
    mark_set: Option<u16>,
    subtables: Vec<usize>,
    /// Which alternate is chosen.
    value: u16,
    rule: Matching,
    /// To which glyphs the feature applies.
    mask: u32,
}

/// The glyphs of the run, with limits for rules that never end.
struct Buffer {
    items: Vec<Item>,
    operations: usize,
    limit: usize,
    /// The number of the last ligature.
    ligatures: usize,
}

const MAX_DEPTH: usize = 8;
/// How many subtables, rules and ligatures are compared for a run, and how many
/// more for each of its glyphs.
const MAX_STEPS: usize = 1 << 24;
const MAX_STEPS_PER_GLYPH: usize = 1 << 19;

impl<'a> Rules<'a> {
    fn new(
        gsub: &'a [u8],
        gdef: Option<&'a [u8]>,
        coordinates: &[f64],
        scripts: &[[u8; 4]],
        shaping: &Shaping,
        plan: &[Feature],
        has_positions: bool,
    ) -> Result<Self> {
        let mut r = Reader::new(gsub);
        let version = r.u32()?;
        let script_list = usize::from(r.u16()?);
        let feature_list = usize::from(r.u16()?);
        let lookup_list = usize::from(r.u16()?);
        let variations = if version > 0x0001_0000 { r.u32()? as usize } else { 0 };
        let definitions = gdef.map(Definitions::parse).transpose()?.unwrap_or_default();
        let replaced = if variations == 0 { None } else { replaced_features(gsub, variations, coordinates)? };

        // The features of the language system.
        let mut features: Vec<(u16, bool)> = Vec::new();
        let (script, system) = language_system(gsub, script_list, scripts, shaping.language)?;
        if let Some(system) = system {
            let mut r = Reader::at(gsub, system + 2);
            let required = r.u16()?;
            if required != 0xFFFF {
                features.push((required, true));
            }
            let count = r.u16()?;
            for _ in 0..count {
                features.push((r.u16()?, false));
            }
        }
        let (mut places_marks, mut has_kerning) = (false, false);
        let last = plan.iter().map(|f| f.stage).max().unwrap_or(0);
        let mut stages = vec![Stage::new(); last + 1];
        let mut lookups: BTreeMap<[u8; 4], Vec<u16>> = BTreeMap::new();
        let mut budget = Budget::new();
        for (index, required) in features {
            let record = feature_list + 2 + usize::from(index) * 6;
            let tag: [u8; 4] = Reader::at(gsub, record).bytes(4)?.try_into().map_err(|_| font_error("tag"))?;
            let chosen = shaping.features.iter().find(|(t, _)| *t == tag).map(|f| f.1);
            let planned = plan.iter().find(|f| f.tag == tag).copied();
            has_kerning |= tag == *b"kern";
            let value = chosen.unwrap_or(u16::from(required || planned.is_some()));
            if value == 0 {
                continue;
            }
            places_marks |= has_positions && matches!(&tag, b"mark" | b"abvm" | b"blwm");
            let feature = planned.unwrap_or(Feature::new(&tag, last));
            let at = match replaced.as_ref().and_then(|r| r.get(&index)) {
                Some(&at) => at,
                None => feature_list + usize::from(u16_at(gsub, record + 4)?),
            };
            let own = lookups.entry(tag).or_default();
            let mut r = Reader::at(gsub, at + 2);
            let count = r.u16()?;
            budget.take(usize::from(count))?;
            for _ in 0..count {
                let index = r.u16()?;
                own.push(index);
                let entry = stages[feature.stage].entry(index).or_insert((0, value, feature.rule));
                entry.0 |= feature.mask;
            }
        }
        Ok(Self {
            table: gsub,
            has_positions,
            lookup_list,
            definitions,
            stages,
            lookups,
            script,
            places_marks,
            has_kerning,
            right_to_left: false,
            variations: Store::default(),
            steps: Cell::new(MAX_STEPS),
        })
    }

    /// Counts what is compared: thousands of subtables and rules can share
    /// their data, so that a small font would keep the program busy for
    /// hours.
    fn step(&self, count: usize) -> Result<()> {
        let left = self.steps.get().checked_sub(count);
        self.steps.set(left.ok_or_else(|| font_error("the font has too many rules"))?);
        Ok(())
    }

    /// Whether the font has a feature for the script.
    fn has(&self, tag: &[u8; 4]) -> bool {
        self.lookups.contains_key(tag)
    }

    /// Whether a feature replaces exactly these glyphs, one after the other.
    /// `without_context`: rules that need other glyphs around them do not
    /// count.
    fn would_apply(&self, tag: &[u8; 4], glyphs: &[u16], without_context: bool) -> Result<bool> {
        let Some((&first, rest)) = glyphs.split_first() else { return Ok(false) };
        for &index in self.lookups.get(tag).into_iter().flatten() {
            let lookup = self.lookup(index, 1, Matching::default())?;
            for &sub in &lookup.subtables {
                self.step(1)?;
                let fits = match lookup.kind {
                    1..=3 | 8 => rest.is_empty() && self.covered(sub, sub + 2, first)?.is_some(),
                    4 => self.has_ligature(sub, first, rest)?,
                    5 | 6 => self
                        .each_context(&lookup, sub, first, |context| {
                            if context.input.len() != rest.len()
                                || without_context && !(context.before.is_empty() && context.after.is_empty())
                            {
                                return Ok(None);
                            }
                            for (wanted, &glyph) in context.input.iter().zip(rest) {
                                if !context.fits(self.table, *wanted, glyph)? {
                                    return Ok(None);
                                }
                            }
                            Ok(Some(()))
                        })?
                        .is_some(),
                    _ => false,
                };
                if fits {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn has_ligature(&self, sub: usize, first: u16, rest: &[u16]) -> Result<bool> {
        let Some(index) = self.covered(sub, sub + 2, first)? else { return Ok(false) };
        let set = sub + usize::from(u16_at(self.table, sub + 6 + index * 2)?);
        for i in 0..usize::from(u16_at(self.table, set)?) {
            self.step(1)?;
            let mut r = Reader::at(self.table, set + usize::from(u16_at(self.table, set + 2 + i * 2)?) + 2);
            if usize::from(r.u16()?) != rest.len() + 1 {
                continue;
            }
            if rest.iter().map(|_| r.u16()).collect::<Result<Vec<u16>>>()? == rest {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn lookup(&self, index: u16, value: u16, rule: Matching) -> Result<Lookup> {
        let gsub = self.table;
        if index >= u16_at(gsub, self.lookup_list)? {
            return Err(font_error("GSUB or GPOS names a missing lookup"));
        }
        let at = self.lookup_list + usize::from(u16_at(gsub, self.lookup_list + 2 + usize::from(index) * 2)?);
        let mut r = Reader::at(gsub, at);
        let (mut kind, flags, count) = (r.u16()?, r.u16()?, r.u16()?);
        let is_extension = kind == if self.has_positions { 9 } else { 7 };
        self.step(usize::from(count))?;
        let mut subtables = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let mut sub = at + usize::from(r.u16()?);
            if is_extension {
                kind = u16_at(gsub, sub + 2)?;
                sub += Reader::at(gsub, sub + 4).u32()? as usize;
            }
            subtables.push(sub);
        }
        let mark_set = if flags & 0x10 != 0 { Some(r.u16()?) } else { None };
        Ok(Lookup { kind, flags, mark_set, subtables, value, rule, mask: u32::MAX })
    }

    /// Applies all stages. `before` can change the glyphs before each of them.
    fn apply(
        &self,
        items: &mut Vec<Item>,
        num_glyphs: u16,
        mut before: impl FnMut(usize, &mut Vec<Item>) -> Result<()>,
    ) -> Result<()> {
        let limit = items.len() * 64 + 1024;
        self.steps.set(self.steps.get().saturating_add(items.len().saturating_mul(MAX_STEPS_PER_GLYPH)));
        let mut buffer = Buffer { items: std::mem::take(items), operations: limit * 256, limit, ligatures: 0 };
        for (number, stage) in self.stages.iter().enumerate() {
            before(number, &mut buffer.items)?;
            for (&index, &(mask, value, rule)) in stage {
                let mut lookup = self.lookup(index, value, rule)?;
                lookup.mask = if self.has_positions { u32::MAX } else { mask };
                let allowed = |item: &Item| item.mask & lookup.mask != 0;
                if lookup.kind == 8 && !self.has_positions {
                    for at in (0..buffer.items.len()).rev() {
                        if allowed(&buffer.items[at]) {
                            self.apply_at(&lookup, &mut buffer, at, 0)?;
                        }
                    }
                    continue;
                }
                let mut at = 0;
                while at < buffer.items.len() {
                    let next =
                        if allowed(&buffer.items[at]) { self.apply_at(&lookup, &mut buffer, at, 0)? } else { None };
                    at = next.unwrap_or(at + 1);
                }
            }
        }
        if buffer.items.iter().any(|i| i.glyph >= num_glyphs) {
            return Err(font_error("GSUB names a missing glyph"));
        }
        *items = buffer.items;
        Ok(())
    }

    fn ignores(&self, lookup: &Lookup, glyph: u16) -> bool {
        self.definitions.ignores(lookup.flags, lookup.mark_set, glyph)
    }

    /// The next glyph after `at` that the lookup sees, or the last one
    /// before.
    fn neighbour(&self, lookup: &Lookup, items: &[Item], at: usize, forward: bool) -> Option<usize> {
        let seen = |i: &usize| !self.ignores(lookup, items[*i].glyph);
        let found = if forward { (at + 1..items.len()).find(seen) } else { (0..at).rev().find(seen) };
        let passed = found.map_or(if forward { items.len() - at } else { at }, |found| found.abs_diff(at));
        // The next step finds that none is left.
        self.steps.set(self.steps.get().saturating_sub(passed));
        found
    }

    /// The next glyph that the lookup sees, if it fits. Joiners that do not
    /// fit are skipped, if the feature does not see them. `forward` says in
    /// which direction.
    fn next_fitting(
        &self,
        lookup: &Lookup,
        items: &[Item],
        mut at: usize,
        Side { forward, is_context, syllable }: Side,
        mut fits: impl FnMut(&Item) -> Result<bool>,
    ) -> Result<Option<usize>> {
        while let Some(next) = self.neighbour(lookup, items, at, forward) {
            let item = &items[next];
            let is_other = syllable.is_some_and(|s| s != item.syllable);
            if is_other || !is_context && item.mask & lookup.mask == 0 {
                return Ok(None);
            }
            if fits(item)? {
                return Ok(Some(next));
            }
            let is_skipped = match item.joiner.filter(|_| !item.is_substituted) {
                Some(Joiner::Prevents) => is_context && !lookup.rule.sees_non_joiner,
                Some(Joiner::Joins) => is_context || !lookup.rule.sees_joiner,
                Some(Joiner::Nothing) => true,
                Some(Joiner::Seen) | None => false,
            };
            if !is_skipped {
                return Ok(None);
            }
            at = next;
        }
        Ok(None)
    }

    /// Applies a lookup at a position. Returns the position after what it
    /// has matched.
    fn apply_at(&self, lookup: &Lookup, buffer: &mut Buffer, at: usize, depth: usize) -> Result<Option<usize>> {
        let left = buffer.operations.checked_sub(1);
        buffer.operations = left.ok_or_else(|| font_error("the rules of the font do not end"))?;
        let glyph = buffer.items[at].glyph;
        if self.ignores(lookup, glyph) {
            return Ok(None);
        }
        for &sub in &lookup.subtables {
            self.step(1)?;
            let next = match lookup.kind {
                _ if self.has_positions => self.position(lookup, buffer, at, sub, depth)?,
                1 => self.single(buffer, at, sub)?,
                2 => self.multiple(buffer, at, sub)?,
                3 => self.alternate(buffer, at, sub, lookup.value)?,
                4 => self.ligature(lookup, buffer, at, sub)?,
                5 | 6 => self.context(lookup, buffer, at, sub, depth)?,
                8 => self.reverse(lookup, buffer, at, sub)?,
                _ => None,
            };
            if next.is_some() {
                return Ok(next);
            }
        }
        Ok(None)
    }

    fn covered(&self, sub: usize, offset_at: usize, glyph: u16) -> Result<Option<usize>> {
        let at = sub + usize::from(u16_at(self.table, offset_at)?);
        coverage_index(self.table, at, glyph)
    }

    fn single(&self, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let glyph = buffer.items[at].glyph;
        let Some(index) = self.covered(sub, sub + 2, glyph)? else { return Ok(None) };
        buffer.items[at].glyph = match u16_at(self.table, sub)? {
            1 => glyph.wrapping_add(u16_at(self.table, sub + 4)?),
            2 => u16_at(self.table, sub + 6 + index * 2)?,
            _ => return Ok(None),
        };
        buffer.items[at].is_substituted = true;
        Ok(Some(at + 1))
    }

    fn multiple(&self, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let Some(index) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let mut r = Reader::at(self.table, sub + usize::from(u16_at(self.table, sub + 6 + index * 2)?));
        let count = r.u16()?;
        self.step(usize::from(count))?;
        let glyphs = (0..count).map(|_| r.u16()).collect::<Result<Vec<u16>>>()?;
        // A letter that becomes a letter and a mark remains as it is if
        // nothing places the mark.
        if !self.places_marks && glyphs.iter().skip(1).any(|&g| self.definitions.is_mark(g)) {
            return Ok(None);
        }
        let item = buffer.items[at].clone();
        let is_divided = glyphs.len() > 1;
        let new = glyphs.iter().enumerate().map(|(i, &glyph)| {
            // A mark on a ligature stays on its part.
            let component = if is_divided && item.ligature == 0 { i } else { item.component };
            let parts = if is_divided { 0 } else { item.parts };
            Item {
                glyph,
                component,
                parts,
                is_part: is_divided || item.is_part,
                is_substituted: true,
                is_multiplied: is_divided || item.is_multiplied,
                ..item.clone()
            }
        });
        buffer.items.splice(at..=at, new);
        if buffer.items.len() > buffer.limit {
            return Err(font_error("the rules of the font do not end"));
        }
        Ok(Some(at + glyphs.len()))
    }

    fn alternate(&self, buffer: &mut Buffer, at: usize, sub: usize, value: u16) -> Result<Option<usize>> {
        let Some(index) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let set = sub + usize::from(u16_at(self.table, sub + 6 + index * 2)?);
        if value == 0 || value > u16_at(self.table, set)? {
            return Ok(None);
        }
        buffer.items[at].glyph = u16_at(self.table, set + usize::from(value) * 2)?;
        buffer.items[at].is_substituted = true;
        Ok(Some(at + 1))
    }

    fn ligature(&self, lookup: &Lookup, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let Some(index) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let set = sub + usize::from(u16_at(self.table, sub + 6 + index * 2)?);
        for i in 0..usize::from(u16_at(self.table, set)?) {
            self.step(1)?;
            let mut r = Reader::at(self.table, set + usize::from(u16_at(self.table, set + 2 + i * 2)?));
            let glyph = r.u16()?;
            let count = r.u16()?;
            let mut matched = vec![at];
            for _ in 1..count {
                let wanted = r.u16()?;
                let last = matched.last().copied().unwrap_or(at);
                let first = &buffer.items[at];
                let syllable = lookup.rule.per_syllable.then_some(first.syllable);
                let fits = |item: &Item| Ok(item.glyph == wanted && belong_together(first, item));
                match self.next_fitting(lookup, &buffer.items, last, Side::input(syllable), fits)? {
                    Some(next) => matched.push(next),
                    None => break,
                }
            }
            if matched.len() != usize::from(count.max(1)) {
                continue;
            }
            // Marks between the parts remain after the ligature, in the same
            // cluster.
            let last = matched.last().copied().unwrap_or(at);
            let part = &buffer.items[at..=last];
            let start = part.iter().map(|i| i.text.start).min().unwrap_or(0);
            let end = part.iter().map(|i| i.text.end).max().unwrap_or(0);
            buffer.items[at..=last].iter_mut().for_each(|i| i.text = start..end);
            self.number_parts(buffer, &matched);
            let item = &mut buffer.items[at];
            (item.glyph, item.is_substituted) = (glyph, true);
            if matched.len() > 1 {
                (item.is_ligated, item.is_multiplied, item.is_part) = (true, false, false);
            }
            for &gone in matched[1..].iter().rev() {
                buffer.items.remove(gone);
            }
            return Ok(Some(at + 1));
        }
        Ok(None)
    }

    /// Numbers the parts of a new ligature, so that marks find their place on
    /// it. Glyphs that replace only marks, or a letter and its marks, are no
    /// ligatures in this sense.
    fn number_parts(&self, buffer: &mut Buffer, matched: &[usize]) {
        let Some((&at, rest)) = matched.split_first() else { return };
        let items = &mut buffer.items;
        let is_mark = self.definitions.is_mark(items[at].glyph);
        let is_ligature = rest.iter().any(|&i| !self.definitions.is_mark(items[i].glyph));
        // The font can say that a ligature is one letter.
        let is_one = |glyph: u16| self.definitions.classes.is_some() && self.definitions.class(glyph) != 2;
        let parts_of = |item: &Item| if is_one(item.glyph) { 1 } else { item.parts.max(1) };
        // What the last part was before, and how many parts are before it.
        let (mut old, mut count, mut before) = (items[at].ligature, parts_of(&items[at]), 0);
        let component = |item: &Item, before: usize, count: usize| {
            before + if item.component == 0 { count } else { item.component.min(count) }
        };
        if is_ligature {
            buffer.ligatures += 1;
            let parts = matched.iter().map(|&i| parts_of(&items[i])).sum();
            let first = &mut items[at];
            (first.ligature, first.component, first.parts, first.is_part) = (buffer.ligatures, 0, parts, false);
        }
        for pair in matched.windows(2) {
            if is_ligature {
                for item in &mut items[pair[0] + 1..pair[1]] {
                    item.component = component(item, before, count);
                    item.ligature = buffer.ligatures;
                }
            }
            before += count;
            (old, count) = (items[pair[1]].ligature, parts_of(&items[pair[1]]));
        }
        if old == 0 || !is_ligature && is_mark {
            return;
        }
        // Marks that were on the last part follow.
        let last = matched.last().copied().unwrap_or(at);
        let new = items[at].ligature;
        for item in items.iter_mut().skip(last + 1).take_while(|i| i.ligature == old && i.component > 0) {
            item.component = component(item, before, count);
            item.ligature = new;
        }
    }

    /// Finds glyphs after (or before) a position that fit `wanted`.
    fn sequence(
        &self,
        lookup: &Lookup,
        items: &[Item],
        mut at: usize,
        side: Side,
        wanted: &[Wanted],
        context: &Context<'_>,
    ) -> Result<Option<Vec<usize>>> {
        let mut matched = Vec::with_capacity(wanted.len().min(64));
        for &wanted in wanted {
            let fits = |item: &Item| context.fits(self.table, wanted, item.glyph);
            match self.next_fitting(lookup, items, at, side, fits)? {
                Some(next) => {
                    matched.push(next);
                    at = next;
                }
                None => return Ok(None),
            }
        }
        Ok(Some(matched))
    }

    /// Lookups for glyphs in a context (types 5 and 6).
    fn context(
        &self,
        lookup: &Lookup,
        buffer: &mut Buffer,
        at: usize,
        sub: usize,
        depth: usize,
    ) -> Result<Option<usize>> {
        let items = &buffer.items;
        let syllable = lookup.rule.per_syllable.then_some(items[at].syllable);
        let found = self.each_context(lookup, sub, items[at].glyph, |context| {
            let Some(found) = self.sequence(lookup, items, at, Side::input(syllable), &context.input, context)? else {
                return Ok(None);
            };
            let last = found.last().copied().unwrap_or(at);
            // As other engines do it, what follows several glyphs can belong
            // to another syllable.
            let syllable_after = syllable.filter(|_| found.is_empty());
            let after = Side { forward: true, is_context: true, syllable: syllable_after };
            if self
                .sequence(
                    lookup,
                    items,
                    at,
                    Side { forward: false, is_context: true, syllable },
                    &context.before,
                    context,
                )?
                .is_none()
                || self.sequence(lookup, items, last, after, &context.after, context)?.is_none()
            {
                return Ok(None);
            }
            Ok(Some(([vec![at], found].concat(), context.records, context.count)))
        })?;
        let Some((matched, records, count)) = found else { return Ok(None) };
        self.nested(lookup, buffer, matched, (records, count), depth).map(Some)
    }

    /// Calls `act` for each context of a subtable whose first glyph fits,
    /// until it returns something (formats 1 to 3).
    fn each_context<T>(
        &self,
        lookup: &Lookup,
        sub: usize,
        glyph: u16,
        mut act: impl FnMut(&Context<'a>) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        let table = self.table;
        let chained = lookup.kind == if self.has_positions { 8 } else { 6 };
        let format = u16_at(table, sub)?;
        if format == 3 {
            let mut r = Reader::at(table, sub + 2);
            let coverages = |r: &mut Reader<'_>, count: u16| {
                (0..count).map(|_| Ok(Wanted::Coverage(sub + usize::from(r.u16()?)))).collect::<Result<Vec<_>>>()
            };
            let (mut before, mut after) = (Vec::new(), Vec::new());
            let (mut input, count);
            if chained {
                let n = r.u16()?;
                before = coverages(&mut r, n)?;
                let n = r.u16()?;
                input = coverages(&mut r, n)?;
                let n = r.u16()?;
                after = coverages(&mut r, n)?;
                count = r.u16()?;
            } else {
                let n = r.u16()?;
                count = r.u16()?;
                input = coverages(&mut r, n)?;
            }
            self.step(before.len() + input.len() + after.len())?;
            if input.is_empty() {
                return Ok(None);
            }
            let first = input.remove(0);
            let context = Context { before, input, after, records: r, count, classes: [0; 3] };
            return if context.fits(table, first, glyph)? { act(&context) } else { Ok(None) };
        }
        if !matches!(format, 1 | 2) {
            return Ok(None);
        }
        let Some(index) = self.covered(sub, sub + 2, glyph)? else { return Ok(None) };
        // Format 1 names glyphs, format 2 classes of glyphs. The order of the
        // classes is: before, input, after.
        let mut r = Reader::at(table, sub + 4);
        let mut classes = [0; 3];
        if format == 2 {
            for class in classes.iter_mut().take(if chained { 3 } else { 1 }) {
                let at = usize::from(r.u16()?);
                *class = if at == 0 { 0 } else { sub + at };
            }
            if !chained {
                classes = [classes[0]; 3];
            }
        }
        let set = match (format, classes[1]) {
            (1, _) => index,
            (_, 0) => 0,
            (_, at) => usize::from(class_of(table, at, glyph)?),
        };
        if set >= usize::from(r.u16()?) {
            return Ok(None);
        }
        r.skip(set * 2)?;
        let set = usize::from(r.u16()?);
        if set == 0 {
            return Ok(None);
        }
        let set = sub + set;
        for i in 0..usize::from(u16_at(table, set)?) {
            self.step(1)?;
            let mut r = Reader::at(table, set + usize::from(u16_at(table, set + 2 + i * 2)?));
            let list = |r: &mut Reader<'_>, count: u16, which: usize| {
                let wanted = |value| if format == 1 { Wanted::Glyph(value) } else { Wanted::Class(which, value) };
                (0..count).map(|_| r.u16().map(wanted)).collect::<Result<Vec<_>>>()
            };
            let (mut before, mut after) = (Vec::new(), Vec::new());
            let (input, count);
            if chained {
                let n = r.u16()?;
                before = list(&mut r, n, 0)?;
                let n = r.u16()?;
                input = list(&mut r, n.saturating_sub(1), 1)?;
                let n = r.u16()?;
                after = list(&mut r, n, 2)?;
                count = r.u16()?;
            } else {
                let n = r.u16()?;
                count = r.u16()?;
                input = list(&mut r, n.saturating_sub(1), 1)?;
            }
            self.step(before.len() + input.len() + after.len())?;
            let found = act(&Context { before, input, after, records: r, count, classes })?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// Applies the lookups that belong to a context at its glyphs.
    fn nested(
        &self,
        outer: &Lookup,
        buffer: &mut Buffer,
        mut matched: Vec<usize>,
        (mut records, count): (Reader<'_>, u16),
        depth: usize,
    ) -> Result<usize> {
        self.step(usize::from(count))?;
        let mut end = matched.last().map_or(0, |&l| l + 1);
        for _ in 0..count {
            let (sequence, index) = (usize::from(records.u16()?), records.u16()?);
            let Some(&at) = matched.get(sequence) else { continue };
            if depth == MAX_DEPTH || at >= buffer.items.len() {
                continue;
            }
            let length = buffer.items.len();
            let lookup = Lookup { mask: outer.mask, ..self.lookup(index, 1, outer.rule)? };
            if self.apply_at(&lookup, buffer, at, depth + 1)?.is_none() {
                continue;
            }
            // What was matched moves when the number of glyphs changes.
            let now = buffer.items.len();
            if now > length {
                let more = now - length;
                matched.iter_mut().skip(sequence + 1).for_each(|m| *m += more);
                matched.splice(sequence + 1..sequence + 1, at + 1..=at + more);
                end += more;
            } else if now < length {
                let less = length - now;
                let gone = matched.len().min(sequence + 1 + less);
                matched.drain(sequence + 1..gone);
                matched.iter_mut().skip(sequence + 1).for_each(|m| *m = m.saturating_sub(less));
                end = end.saturating_sub(less).max(at + 1);
            }
        }
        Ok(end.min(buffer.items.len()))
    }

    /// Reverse chaining single substitution (type 8).
    fn reverse(&self, lookup: &Lookup, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let gsub = self.table;
        let Some(index) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let syllable = lookup.rule.per_syllable.then_some(buffer.items[at].syllable);
        let mut r = Reader::at(gsub, sub + 4);
        for forward in [false, true] {
            let count = r.u16()?;
            let wanted = (0..count).map(|_| Ok(Wanted::Coverage(sub + usize::from(r.u16()?))));
            let wanted = wanted.collect::<Result<Vec<_>>>()?;
            let context = Context::default();
            if self
                .sequence(lookup, &buffer.items, at, Side { forward, is_context: true, syllable }, &wanted, &context)?
                .is_none()
            {
                return Ok(None);
            }
        }
        if index >= usize::from(r.u16()?) {
            return Ok(None);
        }
        r.skip(index * 2)?;
        buffer.items[at].glyph = r.u16()?;
        buffer.items[at].is_substituted = true;
        Ok(Some(at + 1))
    }
}

/// What a glyph in a context has to be.
#[derive(Debug, Clone, Copy)]
enum Wanted {
    Glyph(u16),
    /// A class of one of the three class definitions.
    Class(usize, u16),
    /// One of a Coverage table.
    Coverage(usize),
}

/// Glyphs around which lookups are applied. The first glyph of the input is
/// not in `input`.
#[derive(Debug, Clone, Default)]
struct Context<'a> {
    before: Vec<Wanted>,
    input: Vec<Wanted>,
    after: Vec<Wanted>,
    records: Reader<'a>,
    count: u16,
    /// Where the class definitions are; 0 if there is none.
    classes: [usize; 3],
}

impl Context<'_> {
    fn fits(&self, table: &[u8], wanted: Wanted, glyph: u16) -> Result<bool> {
        Ok(match wanted {
            Wanted::Glyph(other) => glyph == other,
            Wanted::Class(which, class) => match self.classes.get(which) {
                None | Some(0) => class == 0,
                Some(&at) => class_of(table, at, glyph)? == class,
            },
            Wanted::Coverage(at) => coverage_index(table, at, glyph)?.is_some(),
        })
    }
}

/// Whether two glyphs can be parts of one ligature: marks on different parts
/// of another ligature cannot.
fn belong_together(first: &Item, next: &Item) -> bool {
    let is_on_ligature = |item: &Item| item.ligature != 0 && item.component != 0;
    if is_on_ligature(first) {
        return (first.ligature, first.component) == (next.ligature, next.component);
    }
    !is_on_ligature(next) || first.ligature == next.ligature
}

/// The first of some scripts that the font has, and where its features for a
/// language are.
fn language_system(
    table: &[u8],
    list: usize,
    scripts: &[[u8; 4]],
    language: Option<[u8; 4]>,
) -> Result<(Option<[u8; 4]>, Option<usize>)> {
    /// The offset of the record with a tag.
    fn find(table: &[u8], mut at: usize, tag: &[u8; 4]) -> Result<Option<usize>> {
        let count = u16_at(table, at)?;
        for _ in 0..count {
            let mut r = Reader::at(table, at + 2);
            if r.bytes(4)? == tag {
                return Ok(Some(usize::from(r.u16()?)));
            }
            at += 6;
        }
        Ok(None)
    }
    let mut found = None;
    for tag in scripts.iter().chain([b"DFLT", b"dflt", b"latn"]) {
        found = find(table, list, tag)?.map(|offset| (*tag, list + offset));
        if found.is_some() {
            break;
        }
    }
    let Some((tag, script)) = found else { return Ok((None, None)) };
    let system = match language {
        Some(tag) => find(table, script + 2, &tag)?,
        None => None,
    };
    let system = system.unwrap_or(usize::from(u16_at(table, script)?));
    Ok((Some(tag), (system != 0).then_some(script + system)))
}

/// The features that the first fitting record of the feature variations
/// replaces, with the offsets of the new ones.
fn replaced_features(gsub: &[u8], at: usize, coordinates: &[f64]) -> Result<Option<BTreeMap<u16, usize>>> {
    let mut r = Reader::at(gsub, at + 4);
    let count = r.u32()?;
    for _ in 0..count {
        let (conditions, substitution) = (r.u32()? as usize, r.u32()? as usize);
        let mut fits = true;
        if conditions != 0 {
            let set = at + conditions;
            let mut offsets = Reader::at(gsub, set + 2);
            for _ in 0..u16_at(gsub, set)? {
                let mut condition = Reader::at(gsub, set + offsets.u32()? as usize);
                let (format, axis) = (condition.u16()?, usize::from(condition.u16()?));
                let (low, high) = (f64::from(condition.i16()?) / 16384.0, f64::from(condition.i16()?) / 16384.0);
                let value = coordinates.get(axis).copied().unwrap_or(0.0);
                fits &= format == 1 && (low..=high).contains(&value);
            }
        }
        if !fits {
            continue;
        }
        if substitution == 0 {
            return Ok(None);
        }
        let substitution = at + substitution;
        let mut r = Reader::at(gsub, substitution + 4);
        let mut out = BTreeMap::new();
        for _ in 0..r.u16()? {
            let feature = r.u16()?;
            out.insert(feature, substitution + r.u32()? as usize);
        }
        return Ok(Some(out));
    }
    Ok(None)
}
