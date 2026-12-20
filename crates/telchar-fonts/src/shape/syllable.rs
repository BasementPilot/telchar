//! Scripts whose signs are put together to syllables and change places: which
//! rules are for which script, and what they have in common. The rules are
//! those that the specifications of OpenType describe for the scripts; where
//! these say nothing, what HarfBuzz does is the model (ADR 0048).

use super::{Characters, Feature, Item, Rules, is_combining_mark, is_format, khmer, myanmar, order_marks, universal};
use crate::font::Font;
use crate::shape::indic::{self, Indic};
use crate::syllabic::{Kind, Syllabic, divided, syllabic};
use telchar_syntax::{Error, Result};

/// Where features apply: the bits of the masks of glyphs and lookups.
pub(super) mod mask {
    /// All glyphs.
    pub(crate) const GLOBAL: u32 = 1;
    pub(crate) const RPHF: u32 = 1 << 1;
    pub(crate) const PREF: u32 = 1 << 2;
    pub(crate) const BLWF: u32 = 1 << 3;
    pub(crate) const ABVF: u32 = 1 << 4;
    pub(crate) const HALF: u32 = 1 << 5;
    pub(crate) const PSTF: u32 = 1 << 6;
    pub(crate) const CFAR: u32 = 1 << 7;
    pub(crate) const ISOL: u32 = 1 << 8;
    pub(crate) const FINA: u32 = 1 << 9;
    pub(crate) const MEDI: u32 = 1 << 10;
    pub(crate) const INIT: u32 = 1 << 11;
    pub(crate) const FIN2: u32 = 1 << 12;
    pub(crate) const FIN3: u32 = 1 << 13;
    pub(crate) const MED2: u32 = 1 << 14;
    pub(crate) const LJMO: u32 = 1 << 15;
    pub(crate) const VJMO: u32 = 1 << 16;
    pub(crate) const TJMO: u32 = 1 << 17;
}

/// How the syllables of a script are formed.
#[derive(Debug, Clone, Copy)]
pub(super) enum Engine {
    Indic(&'static Indic),
    Khmer,
    Myanmar,
    /// The scripts that the Universal Shaping Engine describes.
    Universal,
}

/// A script.
#[derive(Debug)]
pub(super) struct Script {
    /// Its tags in fonts with spaces between them, the preferred one first.
    tags: &'static str,
    pub(super) engine: Engine,
    /// Whether letters join their neighbours, as in Arabic. Otherwise, forms
    /// for the beginning and the end are for whole syllables.
    pub(super) joins: bool,
    /// Whether text cannot be read without the rules of the font.
    needs_rules: bool,
    ranges: &'static [(u32, u32)],
    name: &'static str,
}

const fn script(
    name: &'static str,
    tags: &'static str,
    engine: Engine,
    needs_rules: bool,
    ranges: &'static [(u32, u32)],
) -> Script {
    Script { tags, engine, joins: false, needs_rules, ranges, name }
}

/// A script whose letters join. Text without rules for that is refused when
/// letters meet.
const fn joining(name: &'static str, tags: &'static str, ranges: &'static [(u32, u32)]) -> Script {
    Script { tags, engine: Engine::Universal, joins: true, needs_rules: false, ranges, name }
}

const SCRIPTS: &[Script] = &[
    script("Devanagari", "dev2 deva", Engine::Indic(&indic::DEVANAGARI), true, &[(0x900, 0x97F), (0xA8E0, 0xA8FF)]),
    script("Bengali", "bng2 beng", Engine::Indic(&indic::BENGALI), true, &[(0x980, 0x9FF)]),
    script("Gurmukhi", "gur2 guru", Engine::Indic(&indic::GURMUKHI), true, &[(0xA00, 0xA7F)]),
    script("Gujarati", "gjr2 gujr", Engine::Indic(&indic::GUJARATI), true, &[(0xA80, 0xAFF)]),
    script("Oriya", "ory2 orya", Engine::Indic(&indic::ORIYA), true, &[(0xB00, 0xB7F)]),
    script("Tamil", "tml2 taml", Engine::Indic(&indic::TAMIL), true, &[(0xB80, 0xBFF)]),
    script("Telugu", "tel2 telu", Engine::Indic(&indic::TELUGU), true, &[(0xC00, 0xC7F)]),
    script("Kannada", "knd2 knda", Engine::Indic(&indic::KANNADA), true, &[(0xC80, 0xCFF)]),
    script("Malayalam", "mlm2 mlym", Engine::Indic(&indic::MALAYALAM), true, &[(0xD00, 0xD7F)]),
    script("Sinhala", "sinh", Engine::Universal, true, &[(0xD80, 0xDFF)]),
    script("Tibetan", "tibt", Engine::Universal, true, &[(0xF00, 0xFFF)]),
    script("Myanmar", "mym2", Engine::Myanmar, true, &[(0x1000, 0x109F), (0xA9E0, 0xA9FF), (0xAA60, 0xAA7F)]),
    script("Khmer", "khmr", Engine::Khmer, true, &[(0x1780, 0x17FF)]),
    script("Tagalog", "tglg", Engine::Universal, false, &[(0x1700, 0x171F)]),
    joining("N'Ko", "nko", &[(0x7C0, 0x7FF)]),
    joining("Mandaic", "mand", &[(0x840, 0x85F)]),
    joining("Mongolian", "mong", &[(0x1800, 0x18AF)]),
    joining("Phags-pa", "phag", &[(0xA840, 0xA87F)]),
    joining("Manichaean", "mani", &[(0x10AC0, 0x10AFF)]),
    joining("Psalter Pahlavi", "phlp", &[(0x10B80, 0x10BAF)]),
    joining("Hanifi Rohingya", "rohg", &[(0x10D00, 0x10D3F)]),
    joining("Sogdian", "sogd", &[(0x10F30, 0x10F6F)]),
    joining("Old Uyghur", "ougr", &[(0x10F70, 0x10FAF)]),
    joining("Chorasmian", "chrs", &[(0x10FB0, 0x10FDF)]),
    joining("Adlam", "adlm", &[(0x1E900, 0x1E95F)]),
    script("Hanunoo", "hano", Engine::Universal, false, &[(0x1720, 0x173F)]),
    script("Buhid", "buhd", Engine::Universal, false, &[(0x1740, 0x175F)]),
    script("Tagbanwa", "tagb", Engine::Universal, false, &[(0x1760, 0x177F)]),
    script("Tai Le", "tale", Engine::Universal, false, &[(0x1950, 0x197F)]),
    script("Limbu", "limb", Engine::Universal, false, &[(0x1900, 0x194F)]),
    script("Buginese", "bugi", Engine::Universal, false, &[(0x1A00, 0x1A1F)]),
    script("Tai Tham", "lana", Engine::Universal, false, &[(0x1A20, 0x1AAF)]),
    script("Balinese", "bali", Engine::Universal, true, &[(0x1B00, 0x1B7F)]),
    script("Sundanese", "sund", Engine::Universal, false, &[(0x1B80, 0x1BBF), (0x1CC0, 0x1CCF)]),
    script("Batak", "batk", Engine::Universal, false, &[(0x1BC0, 0x1BFF)]),
    script("Lepcha", "lepc", Engine::Universal, false, &[(0x1C00, 0x1C4F)]),
    script("Syloti Nagri", "sylo", Engine::Universal, false, &[(0xA800, 0xA82F)]),
    script("Saurashtra", "saur", Engine::Universal, false, &[(0xA880, 0xA8DF)]),
    script("Kayah Li", "kali", Engine::Universal, false, &[(0xA900, 0xA92F)]),
    script("Rejang", "rjng", Engine::Universal, false, &[(0xA930, 0xA95F)]),
    script("Javanese", "java", Engine::Universal, true, &[(0xA980, 0xA9DF)]),
    script("Cham", "cham", Engine::Universal, false, &[(0xAA00, 0xAA5F)]),
    script("Tai Viet", "tavt", Engine::Universal, false, &[(0xAA80, 0xAADF)]),
    script("Meetei Mayek", "mtei", Engine::Universal, false, &[(0xAAE0, 0xAAFF), (0xABC0, 0xABFF)]),
    script("Kharoshthi", "khar", Engine::Universal, true, &[(0x10A00, 0x10A5F)]),
    script("Brahmi", "brah", Engine::Universal, true, &[(0x11000, 0x1107F)]),
    script("Kaithi", "kthi", Engine::Universal, true, &[(0x11080, 0x110CF)]),
    script("Chakma", "cakm", Engine::Universal, true, &[(0x11100, 0x1114F)]),
    script("Mahajani", "mahj", Engine::Universal, false, &[(0x11150, 0x1117F)]),
    script("Sharada", "shrd", Engine::Universal, true, &[(0x11180, 0x111DF)]),
    script("Khojki", "khoj", Engine::Universal, true, &[(0x11200, 0x1124F)]),
    script("Multani", "mult", Engine::Universal, false, &[(0x11280, 0x112AF)]),
    script("Khudawadi", "sind", Engine::Universal, true, &[(0x112B0, 0x112FF)]),
    script("Grantha", "gran", Engine::Universal, true, &[(0x11300, 0x1137F)]),
    script("Newa", "newa", Engine::Universal, true, &[(0x11400, 0x1147F)]),
    script("Tirhuta", "tirh", Engine::Universal, true, &[(0x11480, 0x114DF)]),
    script("Siddham", "sidd", Engine::Universal, true, &[(0x11580, 0x115FF)]),
    script("Modi", "modi", Engine::Universal, true, &[(0x11600, 0x1165F)]),
    script("Takri", "takr", Engine::Universal, true, &[(0x11680, 0x116CF)]),
    script("Ahom", "ahom", Engine::Universal, true, &[(0x11700, 0x1174F)]),
    script("Dogra", "dogr", Engine::Universal, true, &[(0x11800, 0x1184F)]),
    script("Dives Akuru", "diak", Engine::Universal, true, &[(0x11900, 0x1195F)]),
    script("Nandinagari", "nand", Engine::Universal, true, &[(0x119A0, 0x119FF)]),
    script("Zanabazar Square", "zanb", Engine::Universal, true, &[(0x11A00, 0x11A4F)]),
    script("Soyombo", "soyo", Engine::Universal, true, &[(0x11A50, 0x11AAF)]),
    script("Bhaiksuki", "bhks", Engine::Universal, true, &[(0x11C00, 0x11C6F)]),
    script("Marchen", "marc", Engine::Universal, true, &[(0x11C70, 0x11CBF)]),
    script("Masaram Gondi", "gonm", Engine::Universal, true, &[(0x11D00, 0x11D5F)]),
    script("Gunjala Gondi", "gong", Engine::Universal, true, &[(0x11D60, 0x11DAF)]),
    script("Makasar", "maka", Engine::Universal, false, &[(0x11EE0, 0x11EFF)]),
    script("Kawi", "kawi", Engine::Universal, true, &[(0x11F00, 0x11F5F)]),
    script("Miao", "plrd", Engine::Universal, false, &[(0x16F00, 0x16F9F)]),
];

fn script_with(c: char) -> Option<&'static Script> {
    let code = u32::from(c);
    // Both kinds of danda and the marks for Vedic texts belong to many scripts.
    if matches!(code, 0x951..=0x954 | 0x964 | 0x965) {
        return None;
    }
    SCRIPTS.iter().find(|s| s.ranges.iter().any(|&(first, last)| (first..=last).contains(&code)))
}

/// The first character of the script of a letter whose syllables need rules.
pub(super) fn first_of_script(c: char) -> Option<u32> {
    script_with(c)?.ranges.first().map(|range| range.0)
}

impl Script {
    pub(super) fn tags(&self) -> Vec<[u8; 4]> {
        self.tags.split(' ').filter_map(|tag| format!("{tag:4}").into_bytes().try_into().ok()).collect()
    }

    /// The script of a text whose syllables need rules, if it has one.
    pub(super) fn of(text: &str) -> Result<Option<&'static Self>> {
        let mut found: Option<&'static Self> = None;
        for script in text.chars().filter_map(script_with) {
            match found {
                Some(first) if first.name != script.name => {
                    let message = format!("text in {} and {}; shape each run alone", first.name, script.name);
                    return Err(crate::reader::font_error(message));
                }
                _ => found = Some(script),
            }
        }
        Ok(found)
    }

    /// Fails if the font cannot show the script, since a wrong text could look
    /// like a right one.
    pub(super) fn check(&self, rules: Option<&Rules<'_>>) -> Result<()> {
        let is_own = rules
            .is_some_and(|r| !matches!(&r.script, None | Some([b'D' | b'd', ..]) | Some([b'l', b'a', b't', b'n'])));
        if self.needs_rules && !is_own && !rules.is_some_and(|r| r.script.is_some_and(|s| self.tags().contains(&s))) {
            return Err(Error::unsupported("9.4", format!("{} with a font that has no rules for it", self.name)));
        }
        Ok(())
    }

    pub(super) fn features(&self) -> Vec<Feature> {
        match self.engine {
            Engine::Indic(_) => indic::features(),
            Engine::Khmer => khmer::features(),
            Engine::Myanmar => myanmar::features(),
            Engine::Universal => universal::features(),
        }
    }

    /// Whether marks take no room. That is so before the rules for positions
    /// apply, unlike for other scripts.
    pub(super) fn marks_take_room(&self) -> bool {
        matches!(self.engine, Engine::Indic(_) | Engine::Khmer)
    }

    /// Divides and composes characters, so that each part can get its place.
    pub(super) fn prepare(&self, font: &Font, characters: Characters) -> Characters {
        let mut out = Characters::with_capacity(characters.len());
        let has_circle = font.glyph_index(CIRCLE).is_some();
        let mut before = ['\0'; 2];
        for (c, range) in characters {
            if has_circle && looks_like_another(before, c) {
                out.push((CIRCLE, range.clone()));
            }
            before = [before[1], c];
            let mut parts = Vec::new();
            divide(font, c, &mut parts);
            out.extend(parts.into_iter().map(|c| (c, range.clone())));
        }
        order_marks(&mut out);
        out
    }

    /// Finds the syllables.
    pub(super) fn divide(&self, characters: &Characters, items: &mut [Item]) {
        let category: fn(char) -> u64 = match self.engine {
            Engine::Indic(_) => indic::category,
            Engine::Khmer => khmer::category,
            Engine::Myanmar => myanmar::category,
            Engine::Universal => universal::category,
        };
        for (item, (c, _)) in items.iter_mut().zip(characters) {
            item.category = category(*c);
            let is_mark = syllabic(*c).2 == Kind::Mark || is_combining_mark(*c);
            item.is_word = is_mark || c.is_alphabetic() || is_format(*c);
            if let Engine::Indic(script) = self.engine {
                item.position = script.position(*c, item.category);
            }
        }
        let patterns = match self.engine {
            Engine::Indic(_) => indic::SYLLABLES,
            Engine::Khmer => khmer::SYLLABLES,
            Engine::Myanmar => myanmar::SYLLABLES,
            Engine::Universal => universal::SYLLABLES,
        };
        if matches!(self.engine, Engine::Universal) {
            // A non-joiner before a mark does not end the syllable.
            for i in 0..items.len() {
                if items[i].joiner == Some(Joiner::Prevents) {
                    let next = items[i + 1..].iter().zip(&characters[i + 1..]).find(|(i, _)| i.category != SKIPPED);
                    if next.is_some_and(|(_, c)| syllabic(c.0).2 == Kind::Mark) {
                        items[i].category = SKIPPED;
                    }
                }
            }
        }
        find(items, patterns);
    }

    /// Puts a dotted circle into syllables without a letter, if the font has
    /// one.
    fn add_circles(&self, font: &Font, items: &mut Vec<Item>) {
        let (category, repha) = match self.engine {
            Engine::Indic(_) => (indic::category(CIRCLE), indic::REPHA),
            Engine::Khmer => (khmer::category(CIRCLE), 0),
            Engine::Myanmar => (myanmar::category(CIRCLE), 0),
            Engine::Universal => (universal::category(CIRCLE), universal::R),
        };
        let Some(glyph) = font.glyph_index(CIRCLE) else { return };
        if !items.iter().any(|i| Kinds::of(i) == Kinds::Broken) {
            return;
        }
        let mut out: Vec<Item> = Vec::with_capacity(items.len() + 1);
        let mut waits = false;
        for item in items.drain(..) {
            let is_new = out.last().is_none_or(|last| last.syllable != item.syllable);
            // It follows a repha, which is written before its letter.
            if waits && (is_new || item.category & repha == 0) {
                out.extend(out.last().map(|last| circle(last, glyph, category)));
                waits = false;
            }
            if is_new && Kinds::of(&item) == Kinds::Broken {
                if item.category & repha == 0 {
                    out.push(circle(&item, glyph, category));
                } else {
                    waits = true;
                }
            }
            out.push(item);
        }
        if waits {
            out.extend(out.last().map(|last| circle(last, glyph, category)));
        }
        *items = out;
    }

    /// Orders the glyphs for a font without lookups.
    pub(super) fn order_only(&self, font: &Font, items: &mut Vec<Item>) -> Result<()> {
        self.check(None)?;
        let last = self.features().iter().map(|f| f.stage).max().unwrap_or(0);
        (0..=last).try_for_each(|stage| self.before(stage, font, None, items))
    }

    /// What happens before the lookups of a stage.
    pub(super) fn before(
        &self,
        stage: usize,
        font: &Font,
        rules: Option<&Rules<'_>>,
        items: &mut Vec<Item>,
    ) -> Result<()> {
        let orders = match self.engine {
            Engine::Indic(_) => indic::FIRST_STAGE,
            Engine::Khmer => khmer::FIRST_STAGE,
            Engine::Myanmar => myanmar::FIRST_STAGE,
            Engine::Universal => universal::ORDER_STAGE,
        };
        // Fonts with rules for any script do not expect circles.
        let is_for_any = rules.is_some_and(|r| r.script.is_some_and(|s| [*b"DFLT", *b"dflt", *b"latn"].contains(&s)));
        if stage == orders && !is_for_any {
            self.add_circles(font, items);
        }
        match self.engine {
            Engine::Indic(script) => rules.map_or(Ok(()), |rules| script.before(stage, font, rules, items)),
            Engine::Khmer => khmer::before(stage, items),
            Engine::Myanmar => myanmar::before(stage, items),
            Engine::Universal => universal::before(stage, items, self.joins),
        }
    }
}

/// Stands for a missing letter below or beside a mark.
const CIRCLE: char = '\u{25CC}';

/// Divides a character completely, as far as the font has glyphs.
fn divide(font: &Font, c: char, parts: &mut Vec<char>) {
    // Khmer vowels around a letter have no decomposition in Unicode.
    if matches!(c, '\u{17BE}'..='\u{17C0}' | '\u{17C4}' | '\u{17C5}') && font.glyph_index('\u{17C1}').is_some() {
        parts.extend(['\u{17C1}', c]);
        return;
    }
    // These letters are more than a letter with a mark.
    let is_whole = matches!(c, '\u{931}' | '\u{9DC}' | '\u{9DD}' | '\u{B94}');
    let mut letter = c;
    let mut marks = Vec::new();
    let (mut best, mut count) = (c, 0);
    while let Some((first, mark)) = divided(letter).filter(|_| !is_whole) {
        if font.glyph_index(mark).is_none() {
            break;
        }
        letter = first;
        marks.push(mark);
        if font.glyph_index(letter).is_some() {
            (best, count) = (letter, marks.len());
        }
    }
    parts.push(best);
    parts.extend(marks[..count].iter().rev());
}

/// Whether a character is not composed with a mark again: parts of a vowel
/// sign stay apart.
pub(super) fn stays_divided(c: char) -> bool {
    syllabic(c).2 == Kind::Mark
}

/// What a syllable is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum Kinds {
    /// A letter with everything that belongs to it.
    Whole,
    /// Symbols and other syllables in which nothing changes places.
    Fixed,
    /// Marks without a letter.
    Broken,
    /// A character that is not part of a syllable.
    Other,
}

impl Kinds {
    pub(super) fn of(item: &Item) -> Self {
        match item.syllable % 4 {
            0 => Self::Whole,
            1 => Self::Fixed,
            2 => Self::Broken,
            _ => Self::Other,
        }
    }
}

/// A pattern for the categories of characters.
#[derive(Debug)]
pub(super) enum Pattern {
    /// One character of these categories.
    One(u64),
    /// All of them, one after the other.
    All(&'static [Pattern]),
    /// One of them.
    Either(&'static [Pattern]),
    Maybe(&'static Pattern),
    /// Any number, also none.
    Many(&'static Pattern),
}

/// Syllables are at most so long; what follows begins a new one.
const LONGEST: usize = 120;

impl Pattern {
    /// Where the pattern can end if it begins at one of `starts`; both are
    /// sets of positions, as bits.
    fn ends(&self, text: &[u64], starts: u128) -> u128 {
        match self {
            Self::One(wanted) => {
                let (mut rest, mut ends) = (starts, 0);
                while rest != 0 {
                    let at = rest.trailing_zeros() as usize;
                    rest &= rest - 1;
                    if text.get(at).is_some_and(|category| category & wanted != 0) {
                        ends |= 2 << at;
                    }
                }
                ends
            }
            Self::All(parts) => parts.iter().fold(starts, |at, part| if at == 0 { 0 } else { part.ends(text, at) }),
            Self::Either(parts) => parts.iter().fold(0, |ends, part| ends | part.ends(text, starts)),
            Self::Maybe(part) => starts | part.ends(text, starts),
            Self::Many(part) => {
                let (mut all, mut new) = (starts, starts);
                while new != 0 {
                    new = part.ends(text, new) & !all;
                    all |= new;
                }
                all
            }
        }
    }

    /// How many characters the longest match at the beginning has.
    fn longest(&self, text: &[u64]) -> usize {
        self.ends(text, 1).checked_ilog2().unwrap_or(0) as usize
    }
}

/// The category of characters that do not matter for the limits of syllables.
pub(super) const SKIPPED: u64 = 1 << 63;

/// Divides glyphs into syllables by the pattern with the longest match, the
/// first one of equally long ones.
fn find(items: &mut [Item], patterns: &[(Kinds, Pattern)]) {
    let seen: Vec<usize> = (0..items.len()).filter(|&i| items[i].category != SKIPPED).collect();
    let categories: Vec<u64> = seen.iter().map(|&i| items[i].category).collect();
    let (mut at, mut number, mut start) = (0, 1, 0);
    while at < categories.len() {
        let text = &categories[at..categories.len().min(at + LONGEST)];
        let length = text.iter().take_while(|c| **c != 0).count();
        let (mut kind, mut best) = (Kinds::Other, 0);
        for (other, pattern) in patterns {
            let found = pattern.longest(&text[..length]);
            if found > best {
                (kind, best) = (*other, found);
            }
        }
        at += best.max(1);
        let end = seen.get(at).copied().unwrap_or(items.len());
        items[start..end].iter_mut().for_each(|i| i.syllable = number * 4 + kind as u32);
        start = end;
        number += 1;
    }
    // Only characters that do not matter.
    items[start..].iter_mut().for_each(|i| i.syllable = number * 4 + Kinds::Other as u32);
}

/// Whether a vowel sign after a letter looks like another letter: the Unicode
/// Standard says that such a vowel is not written like that. A dotted circle
/// between them shows the mistake.
fn looks_like_another(before: [char; 2], sign: char) -> bool {
    matches!(
        (before[1], sign),
        (
            '\u{905}',
            '\u{93A}' | '\u{93B}' | '\u{93E}' | '\u{945}' | '\u{946}' | '\u{949}'
                ..='\u{94C}' | '\u{94F}' | '\u{956}' | '\u{957}'
        ) | ('\u{906}', '\u{93A}' | '\u{945}'..='\u{948}')
            | ('\u{909}', '\u{941}')
            | ('\u{90F}', '\u{945}'..='\u{947}')
            | ('\u{985}', '\u{9BE}')
            | ('\u{98B}', '\u{9C3}')
            | ('\u{98C}', '\u{9E2}')
            | ('\u{A05}', '\u{A3E}' | '\u{A48}' | '\u{A4C}')
            | ('\u{A72}', '\u{A3F}' | '\u{A40}' | '\u{A47}')
            | ('\u{A73}', '\u{A41}' | '\u{A42}' | '\u{A4B}')
            | ('\u{A85}', '\u{ABE}' | '\u{AC5}' | '\u{AC7}'..='\u{AC9}' | '\u{ACB}' | '\u{ACC}')
            | ('\u{AC5}', '\u{ABE}')
            | ('\u{B05}', '\u{B3E}')
            | ('\u{B0F}' | '\u{B13}', '\u{B57}')
            | ('\u{B85}', '\u{BC2}')
            | ('\u{C12}', '\u{C4C}' | '\u{C55}')
            | ('\u{C3F}' | '\u{C46}' | '\u{C4A}', '\u{C55}')
            | ('\u{C89}' | '\u{C8B}', '\u{CBE}')
            | ('\u{C92}', '\u{CCC}')
            | ('\u{D07}' | '\u{D09}', '\u{D57}')
            | ('\u{D0E}', '\u{D46}')
            | ('\u{D12}', '\u{D3E}' | '\u{D57}')
            | ('\u{D85}', '\u{DCF}'..='\u{DD1}')
            | ('\u{D8B}' | '\u{D8F}' | '\u{D94}', '\u{DDF}')
            | ('\u{D8D}', '\u{DD8}')
            | ('\u{D91}', '\u{DCA}' | '\u{DD9}' | '\u{DDA}' | '\u{DDC}'..='\u{DDE}')
            | ('\u{11005}', '\u{11038}')
            | ('\u{1100B}', '\u{1103E}')
            | ('\u{1100F}', '\u{11042}')
            | ('\u{11200}', '\u{1122C}' | '\u{11231}' | '\u{11233}')
            | ('\u{11206}', '\u{1122C}')
            | ('\u{1122C}', '\u{11230}' | '\u{11231}')
            | ('\u{11240}', '\u{1122E}')
            | ('\u{112B0}', '\u{112E0}' | '\u{112E5}'..='\u{112E8}')
            | ('\u{11481}', '\u{114B0}')
            | ('\u{1148B}' | '\u{1148D}', '\u{114BA}')
            | ('\u{114AA}', '\u{114B5}' | '\u{114B6}')
            | ('\u{11600}' | '\u{11601}', '\u{11639}' | '\u{1163A}')
            | ('\u{11680}', '\u{116AD}' | '\u{116B4}' | '\u{116B5}')
            | ('\u{11686}', '\u{116B2}')
    ) || (before, sign) == (['\u{930}', '\u{94D}'], '\u{907}')
}

/// A dotted circle in the syllable of another glyph.
fn circle(other: &Item, glyph: u16, category: u64) -> Item {
    Item {
        glyph,
        category,
        position: indic::BASE,
        text: other.text.clone(),
        syllable: other.syllable,
        mask: mask::GLOBAL,
        ..Item::default()
    }
}

/// The end of the syllable that begins at a glyph.
pub(super) fn end_of(items: &[Item], start: usize) -> usize {
    let syllable = items[start].syllable;
    start + items[start..].iter().take_while(|i| i.syllable == syllable).count()
}

/// The syllables in which glyphs can change places.
/// `act` also gets whether a word goes on before it.
pub(super) fn for_each(items: &mut [Item], mut act: impl FnMut(&mut [Item], bool) -> Result<()>) -> Result<()> {
    let mut at = 0;
    while at < items.len() {
        let end = end_of(items, at);
        if matches!(Kinds::of(&items[at]), Kinds::Whole | Kinds::Broken) {
            let in_word = at > 0 && items[at - 1].is_word;
            act(&mut items[at..end], in_word)?;
        }
        at = end;
    }
    Ok(())
}

/// Vowel signs before the letter in the order of writing: the last one is
/// nearest to the letter. What follows a sign stays with it.
pub(super) fn turn_left_vowels(items: &mut [Item], position: u8, vowels: u64) {
    let Some(first) = items.iter().position(|i| i.position == position) else { return };
    let last = items.iter().rposition(|i| i.position == position).unwrap_or(first);
    if first == last {
        return;
    }
    items[first..=last].reverse();
    let mut start = first;
    for at in first..=last {
        if items[at].category & vowels != 0 {
            items[start..=at].reverse();
            start = at + 1;
        }
    }
}

/// How characters that join others or prevent it do that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Joiner {
    /// U+200C
    Prevents,
    /// U+200D
    Joins,
    /// Two Khmer letters for vowels that are not written, controls for the
    /// direction and variation selectors.
    Nothing,
    /// Characters that rules of fonts see like letters: the selectors for
    /// Mongolian letters, tags of emoji and U+034F.
    Seen,
}

impl Joiner {
    pub(super) fn of(c: char) -> Option<Self> {
        match syllabic(c).0 {
            _ if matches!(c, '\u{17B4}' | '\u{17B5}' | '\u{180E}')
                || crate::bidi::is_control(c)
                || super::is_variation_selector(c) =>
            {
                Some(Self::Nothing)
            }
            _ if matches!(u32::from(c), 0x34F | 0x180B..=0x180D | 0x180F | 0xE0020..=0xE007F) => Some(Self::Seen),
            Syllabic::NonJoiner => Some(Self::Prevents),
            Syllabic::Joiner => Some(Self::Joins),
            _ => None,
        }
    }
}
