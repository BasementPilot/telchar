//! Shaping of text: which glyphs a run of text gets by the substitutions of
//! the font (table GSUB of ISO/IEC 14496-22), such as ligatures, contextual
//! alternates and the forms of Arabic letters.
//!
//! A run has one font, one script and one direction. Dividing text into such
//! runs (the bidirectional algorithm) and into lines is the task of a layout
//! engine, and so is the placement of combining marks (GPOS), which keep the
//! place that their own metrics give them.

use crate::font::Font;
use crate::joining::{Joining, composed, joining};
use crate::layout::{ClassDef, Coverage};
use crate::reader::{Reader, font_error, u16_at};
use telchar_syntax::{Error, Result};
use std::collections::BTreeMap;
use std::ops::Range;

/// How to shape a run of text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shaping {
    /// Features that are switched on or off: the tag and 0 (off), 1 (on) or
    /// the number of an alternate. Features that typography needs for every
    /// text (`ccmp`, `locl`, `rlig`, `liga`, `clig`, `calt`, `rclt` and those
    /// for the forms of Arabic letters) are on unless they are switched off
    /// here.
    pub features: Vec<([u8; 4], u16)>,
    /// The OpenType tag of the script, such as `latn`. `None` takes the one
    /// of the first letter.
    pub script: Option<[u8; 4]>,
    /// The OpenType tag of the language, such as `TRK ` for Turkish.
    pub language: Option<[u8; 4]>,
    /// Whether the text is for vertical writing.
    pub vertical: bool,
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

/// The glyphs for a part of the text that cannot be divided further.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cluster {
    /// The part of the text, as a range of bytes.
    pub text: Range<usize>,
    /// The glyphs. A ligature is one glyph for several characters.
    pub glyphs: Vec<u16>,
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

/// Scripts whose signs change places or have other rules that need an engine
/// of their own.
const COMPLEX: &[(u32, u32, &str)] = &[
    (0x0700, 0x074F, "Syriac"),
    (0x0900, 0x0DFF, "the scripts of India"),
    (0x0F00, 0x0FFF, "Tibetan"),
    (0x1000, 0x109F, "Myanmar"),
    (0x1100, 0x11FF, "Hangul with single letters"),
    (0x1700, 0x17FF, "Khmer and others"),
    (0x1900, 0x1CFF, "scripts of South East Asia"),
    (0xA800, 0xA8FF, "scripts of South Asia"),
    (0xA900, 0xABFF, "scripts of South East Asia"),
    (0x10A00, 0x10A5F, "Kharoshthi"),
    (0x11000, 0x11FFF, "scripts of South Asia"),
];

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
    (0x750, 0x77F, b"arab"),
    (0x780, 0x7BF, b"thaa"),
    (0x7C0, 0x7FF, b"nko "),
    (0x840, 0x85F, b"mand"),
    (0x860, 0x8FF, b"arab"),
    (0xE00, 0xE7F, b"thai"),
    (0xE80, 0xEFF, b"lao "),
    (0x10A0, 0x10FF, b"geor"),
    (0x1200, 0x139F, b"ethi"),
    (0x13A0, 0x13FF, b"cher"),
    (0x1800, 0x18AF, b"mong"),
    (0x1E00, 0x1EFF, b"latn"),
    (0x1F00, 0x1FFF, b"grek"),
    (0x3041, 0x30FF, b"kana"),
    (0x3105, 0x312F, b"bopo"),
    (0x3400, 0x4DBF, b"hani"),
    (0x4E00, 0x9FFF, b"hani"),
    (0xAC00, 0xD7A3, b"hang"),
    (0xF900, 0xFAFF, b"hani"),
    (0xFB1D, 0xFB4F, b"hebr"),
    (0xFB50, 0xFDFF, b"arab"),
    (0xFE70, 0xFEFC, b"arab"),
    (0x10D00, 0x10D3F, b"rohg"),
    (0x1E900, 0x1E95F, b"adlm"),
    (0x20000, 0x3FFFF, b"hani"),
];

fn script_of(text: &str) -> Option<[u8; 4]> {
    text.chars().filter(|c| c.is_alphabetic() && !matches!(c, 'ª' | 'º')).find_map(|c| {
        let code = u32::from(c);
        SCRIPTS.iter().find(|s| (s.0..=s.1).contains(&code)).map(|s| *s.2)
    })
}

/// The glyph of brackets in text from right to left.
fn mirrored(c: char) -> char {
    const PAIRS: [(char, char); 10] = [
        ('(', ')'),
        ('[', ']'),
        ('{', '}'),
        ('<', '>'),
        ('«', '»'),
        ('‹', '›'),
        ('≤', '≥'),
        ('\u{2329}', '\u{232A}'),
        ('⟨', '⟩'),
        ('⟦', '⟧'),
    ];
    PAIRS.iter().find_map(|&(a, b)| if c == a { Some(b) } else { (c == b).then_some(a) }).unwrap_or(c)
}

#[derive(Debug, Clone)]
struct Item {
    glyph: u16,
    /// The characters that the glyph stands for, as a range of bytes.
    text: Range<usize>,
    /// The feature for the form of a letter that joins others.
    form: Option<[u8; 4]>,
}

impl Font {
    /// Shapes a run of text. Characters that the font does not cover are an
    /// error, and so are scripts that need more than substitutions, and text
    /// with letters or digits of both directions.
    pub fn shape(&self, text: &str, shaping: &Shaping) -> Result<ShapedRun> {
        let mut items = Vec::new();
        let (mut to_right, mut to_left) = (false, false);
        for c in text.chars() {
            let code = u32::from(c);
            if let Some((.., name)) = COMPLEX.iter().find(|s| (s.0..=s.1).contains(&code)) {
                return Err(Error::unsupported("9.4", format!("shaping of {name}")));
            }
            if c.is_numeric() || c.is_alphabetic() && !within(RIGHT_TO_LEFT, c) {
                to_right = true;
            } else if c.is_alphabetic() {
                to_left = true;
            }
        }
        if to_left && to_right {
            return Err(font_error(
                "text with letters or digits of both directions needs the bidirectional algorithm; shape each run alone",
            ));
        }
        let mut characters: Vec<(char, Range<usize>)> = Vec::new();
        for (at, c) in text.char_indices() {
            let end = at + c.len_utf8();
            // A letter with a mark is better than both, if the font has it.
            if let Some((letter, range)) = characters.last_mut()
                && let Some(both) = composed(*letter, c).filter(|&both| self.glyph_index(both).is_some())
            {
                (*letter, range.end) = (both, end);
                continue;
            }
            characters.push((if to_left { mirrored(c) } else { c }, at..end));
        }
        for (c, range) in &characters {
            let glyph = self.glyph_index(*c).ok_or_else(|| {
                let name = self.postscript_name().unwrap_or_default();
                Error::new(
                    telchar_syntax::ErrorKind::InvalidContent,
                    format!("character U+{:04X} is not in font {name}", u32::from(*c)),
                )
            })?;
            items.push(Item { glyph, text: range.clone(), form: None });
        }
        let letters: Vec<char> = characters.iter().map(|c| c.0).collect();
        join(&letters, &mut items);
        if let Some(gsub) = self.table(b"GSUB") {
            let script = shaping.script.or_else(|| script_of(text));
            let rules = Rules::new(gsub, self.table(b"GDEF"), self.coordinates(), script, shaping)?;
            rules.apply(&mut items, self.num_glyphs())?;
        }

        // Glyphs whose characters overlap belong together.
        let mut clusters: Vec<Cluster> = Vec::new();
        for item in items {
            match clusters.last_mut() {
                Some(last) if item.text.start < last.text.end => {
                    last.text.end = last.text.end.max(item.text.end);
                    last.glyphs.push(item.glyph);
                }
                _ => clusters.push(Cluster { text: item.text, glyphs: vec![item.glyph] }),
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
        Ok(ShapedRun { clusters, right_to_left: to_left })
    }
}

/// Chooses the forms of letters that join their neighbours.
fn join(letters: &[char], items: &mut [Item]) {
    let letters: Vec<(usize, Option<Joining>)> = letters
        .iter()
        .map(|&c| joining(c))
        .enumerate()
        .filter(|(_, kind)| *kind != Some(Joining::Transparent))
        .collect();
    let to_next = |kind: Option<Joining>| matches!(kind, Some(Joining::Dual | Joining::Left | Joining::Causing));
    let to_last = |kind: Option<Joining>| matches!(kind, Some(Joining::Dual | Joining::Right | Joining::Causing));
    for (n, &(index, kind)) in letters.iter().enumerate() {
        if !matches!(kind, Some(Joining::Dual | Joining::Left | Joining::Right)) {
            continue;
        }
        let before = n.checked_sub(1).is_some_and(|i| to_next(letters[i].1)) && to_last(kind);
        let after = letters.get(n + 1).is_some_and(|l| to_last(l.1)) && to_next(kind);
        if let Some(item) = items.get_mut(index) {
            item.form = Some(match (before, after) {
                (false, false) => *b"isol",
                (false, true) => *b"init",
                (true, true) => *b"medi",
                (true, false) => *b"fina",
            });
        }
    }
}

const FORMS: [&[u8; 4]; 4] = [b"isol", b"fina", b"medi", b"init"];

/// Features for every text.
const DEFAULT: [&[u8; 4]; 8] = [b"rvrn", b"ccmp", b"locl", b"rlig", b"calt", b"clig", b"liga", b"rclt"];

type Stage = BTreeMap<u16, (Option<[u8; 4]>, u16)>;

/// The substitutions of a font that apply to a run.
struct Rules<'a> {
    gsub: &'a [u8],
    lookup_list: usize,
    definitions: Definitions<'a>,
    /// The lookups of each stage with the form that they are for and the
    /// value of the feature.
    stages: Vec<Stage>,
}

/// The table GDEF: which glyphs are marks.
#[derive(Default)]
struct Definitions<'a> {
    data: &'a [u8],
    classes: Option<ClassDef>,
    mark_classes: Option<ClassDef>,
    mark_sets: usize,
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
        Ok(Self { data, classes: class_def(classes)?, mark_classes: class_def(mark_classes)?, mark_sets })
    }

    fn is_mark(&self, glyph: u16) -> bool {
        self.classes.as_ref().is_some_and(|c| c.class(glyph) == 3)
    }

    /// Whether a lookup with these flags does not see a glyph.
    fn ignores(&self, flags: u16, mark_set: Option<u16>, glyph: u16) -> bool {
        match self.classes.as_ref().map_or(0, |c| c.class(glyph)) {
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
        Ok(Coverage::parse(self.data, self.mark_sets + at)?.index(glyph).is_some())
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
}

/// The glyphs of the run, with limits for rules that never end.
struct Buffer {
    items: Vec<Item>,
    operations: usize,
    limit: usize,
}

const MAX_DEPTH: usize = 8;

impl<'a> Rules<'a> {
    fn new(
        gsub: &'a [u8],
        gdef: Option<&'a [u8]>,
        coordinates: &[f64],
        script: Option<[u8; 4]>,
        shaping: &Shaping,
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
        if let Some(system) = language_system(gsub, script_list, script, shaping.language)? {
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
        let mut stages = vec![Stage::new(); 8];
        for (index, required) in features {
            let record = feature_list + 2 + usize::from(index) * 6;
            let tag: [u8; 4] = Reader::at(gsub, record).bytes(4)?.try_into().map_err(|_| font_error("tag"))?;
            let chosen = shaping.features.iter().find(|(t, _)| *t == tag).map(|f| f.1);
            let is_default =
                required || DEFAULT.contains(&&tag) || FORMS.contains(&&tag) || shaping.vertical && tag == *b"vert";
            let value = chosen.unwrap_or(u16::from(is_default));
            if value == 0 {
                continue;
            }
            let form = FORMS.iter().position(|f| **f == tag);
            let stage = match &tag {
                b"rvrn" => 0,
                b"ccmp" | b"locl" => 1,
                _ => match form {
                    Some(i) => 2 + i,
                    None if &tag == b"rlig" => 6,
                    None => 7,
                },
            };
            let at = match replaced.as_ref().and_then(|r| r.get(&index)) {
                Some(&at) => at,
                None => feature_list + usize::from(u16_at(gsub, record + 4)?),
            };
            let mut r = Reader::at(gsub, at + 2);
            for _ in 0..r.u16()? {
                stages[stage].entry(r.u16()?).or_insert((form.map(|_| tag), value));
            }
        }
        Ok(Self { gsub, lookup_list, definitions, stages })
    }

    fn lookup(&self, index: u16, value: u16) -> Result<Lookup> {
        let gsub = self.gsub;
        if index >= u16_at(gsub, self.lookup_list)? {
            return Err(font_error("GSUB names a missing lookup"));
        }
        let at = self.lookup_list + usize::from(u16_at(gsub, self.lookup_list + 2 + usize::from(index) * 2)?);
        let mut r = Reader::at(gsub, at);
        let (mut kind, flags, count) = (r.u16()?, r.u16()?, r.u16()?);
        let is_extension = kind == 7;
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
        Ok(Lookup { kind, flags, mark_set, subtables, value })
    }

    fn apply(&self, items: &mut Vec<Item>, num_glyphs: u16) -> Result<()> {
        let limit = items.len() * 64 + 1024;
        let mut buffer = Buffer { items: std::mem::take(items), operations: limit * 256, limit };
        for stage in &self.stages {
            for (&index, &(form, value)) in stage {
                let lookup = self.lookup(index, value)?;
                let allowed = |item: &Item| form.is_none() || item.form == form;
                if lookup.kind == 8 {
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
        if forward { (at + 1..items.len()).find(seen) } else { (0..at).rev().find(seen) }
    }

    /// Applies a lookup at a position. Returns the position after what it
    /// has matched.
    fn apply_at(&self, lookup: &Lookup, buffer: &mut Buffer, at: usize, depth: usize) -> Result<Option<usize>> {
        let left = buffer.operations.checked_sub(1);
        buffer.operations = left.ok_or_else(|| font_error("the substitutions of the font do not end"))?;
        let glyph = buffer.items[at].glyph;
        if self.ignores(lookup, glyph) {
            return Ok(None);
        }
        for &sub in &lookup.subtables {
            let next = match lookup.kind {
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
        let at = sub + usize::from(u16_at(self.gsub, offset_at)?);
        Ok(Coverage::parse(self.gsub, at)?.index(glyph))
    }

    fn single(&self, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let glyph = buffer.items[at].glyph;
        let Some(index) = self.covered(sub, sub + 2, glyph)? else { return Ok(None) };
        buffer.items[at].glyph = match u16_at(self.gsub, sub)? {
            1 => glyph.wrapping_add(u16_at(self.gsub, sub + 4)?),
            2 => u16_at(self.gsub, sub + 6 + index * 2)?,
            _ => return Ok(None),
        };
        Ok(Some(at + 1))
    }

    fn multiple(&self, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let Some(index) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let mut r = Reader::at(self.gsub, sub + usize::from(u16_at(self.gsub, sub + 6 + index * 2)?));
        let count = r.u16()?;
        let glyphs = (0..count).map(|_| r.u16()).collect::<Result<Vec<u16>>>()?;
        // A letter that becomes a letter and a mark would need the placement
        // of the mark, so it remains as it is.
        if glyphs.iter().skip(1).any(|&g| self.definitions.is_mark(g)) {
            return Ok(None);
        }
        let item = buffer.items[at].clone();
        let new = glyphs.iter().map(|&glyph| Item { glyph, ..item.clone() });
        buffer.items.splice(at..=at, new);
        if buffer.items.len() > buffer.limit {
            return Err(font_error("the substitutions of the font do not end"));
        }
        Ok(Some(at + glyphs.len()))
    }

    fn alternate(&self, buffer: &mut Buffer, at: usize, sub: usize, value: u16) -> Result<Option<usize>> {
        let Some(index) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let set = sub + usize::from(u16_at(self.gsub, sub + 6 + index * 2)?);
        if value == 0 || value > u16_at(self.gsub, set)? {
            return Ok(None);
        }
        buffer.items[at].glyph = u16_at(self.gsub, set + usize::from(value) * 2)?;
        Ok(Some(at + 1))
    }

    fn ligature(&self, lookup: &Lookup, buffer: &mut Buffer, at: usize, sub: usize) -> Result<Option<usize>> {
        let Some(index) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let set = sub + usize::from(u16_at(self.gsub, sub + 6 + index * 2)?);
        for i in 0..usize::from(u16_at(self.gsub, set)?) {
            let mut r = Reader::at(self.gsub, set + usize::from(u16_at(self.gsub, set + 2 + i * 2)?));
            let glyph = r.u16()?;
            let count = r.u16()?;
            let mut matched = vec![at];
            for _ in 1..count {
                let wanted = r.u16()?;
                let last = matched.last().copied().unwrap_or(at);
                match self.neighbour(lookup, &buffer.items, last, true) {
                    Some(next) if buffer.items[next].glyph == wanted => matched.push(next),
                    _ => break,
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
            buffer.items[at].glyph = glyph;
            for &gone in matched[1..].iter().rev() {
                buffer.items.remove(gone);
            }
            return Ok(Some(at + 1));
        }
        Ok(None)
    }

    /// Finds glyphs after (or before) a position that fit `count` times.
    fn sequence(
        &self,
        lookup: &Lookup,
        items: &[Item],
        mut at: usize,
        count: u16,
        forward: bool,
        mut fits: impl FnMut(usize, u16) -> Result<bool>,
    ) -> Result<Option<Vec<usize>>> {
        let mut matched = Vec::with_capacity(usize::from(count).min(64));
        for i in 0..usize::from(count) {
            match self.neighbour(lookup, items, at, forward) {
                Some(next) if fits(i, items[next].glyph)? => {
                    matched.push(next);
                    at = next;
                }
                _ => return Ok(None),
            }
        }
        Ok(Some(matched))
    }

    /// Lookups for glyphs in a context (types 5 and 6, formats 1 to 3).
    fn context(
        &self,
        lookup: &Lookup,
        buffer: &mut Buffer,
        at: usize,
        sub: usize,
        depth: usize,
    ) -> Result<Option<usize>> {
        let gsub = self.gsub;
        let chained = lookup.kind == 6;
        let glyph = buffer.items[at].glyph;
        let format = u16_at(gsub, sub)?;
        if format == 3 {
            let mut r = Reader::at(gsub, sub + 2);
            let coverages = |r: &mut Reader<'_>| {
                let count = r.u16()?;
                (0..count).map(|_| Ok(sub + usize::from(r.u16()?))).collect::<Result<Vec<usize>>>()
            };
            let (before, input, after, records);
            if chained {
                (before, input, after) = (coverages(&mut r)?, coverages(&mut r)?, coverages(&mut r)?);
                records = r.u16()?;
            } else {
                let count = r.u16()?;
                records = r.u16()?;
                input = (0..count).map(|_| Ok(sub + usize::from(r.u16()?))).collect::<Result<Vec<usize>>>()?;
                (before, after) = (Vec::new(), Vec::new());
            }
            let covers = |at: usize, glyph: u16| Ok::<bool, Error>(Coverage::parse(gsub, at)?.index(glyph).is_some());
            let Some((&first, rest)) = input.split_first() else { return Ok(None) };
            if !covers(first, glyph)? {
                return Ok(None);
            }
            let items = &buffer.items;
            let found = self.sequence(lookup, items, at, rest.len() as u16, true, |i, g| covers(rest[i], g))?;
            let Some(found) = found else { return Ok(None) };
            let last = found.last().copied().unwrap_or(at);
            if self.sequence(lookup, items, at, before.len() as u16, false, |i, g| covers(before[i], g))?.is_none()
                || self.sequence(lookup, items, last, after.len() as u16, true, |i, g| covers(after[i], g))?.is_none()
            {
                return Ok(None);
            }
            let matched = [vec![at], found].concat();
            return self.nested(buffer, matched, r, records, depth).map(Some);
        }
        if !matches!(format, 1 | 2) {
            return Ok(None);
        }
        let Some(index) = self.covered(sub, sub + 2, glyph)? else { return Ok(None) };
        // Format 1 names glyphs, format 2 classes of glyphs.
        let mut r = Reader::at(gsub, sub + 4);
        let classes = if format == 2 {
            let count = if chained { 3 } else { 1 };
            let classes = (0..count)
                .map(|_| {
                    let at = usize::from(r.u16()?);
                    if at == 0 { Ok(ClassDef::none()) } else { ClassDef::parse(gsub, sub + at) }
                })
                .collect::<Result<Vec<_>>>()?;
            Some(classes)
        } else {
            None
        };
        // The order is: before, input, after.
        let value = |which: usize, glyph: u16| match &classes {
            Some(classes) => classes.get(which).or(classes.first()).map_or(0, |c| c.class(glyph)),
            None => glyph,
        };
        let input_class = if chained { 1 } else { 0 };
        let set = if classes.is_some() { usize::from(value(input_class, glyph)) } else { index };
        let sets = r.u16()?;
        if set >= usize::from(sets) {
            return Ok(None);
        }
        r.skip(set * 2)?;
        let set = usize::from(r.u16()?);
        if set == 0 {
            return Ok(None);
        }
        let set = sub + set;
        for i in 0..usize::from(u16_at(gsub, set)?) {
            let mut r = Reader::at(gsub, set + usize::from(u16_at(gsub, set + 2 + i * 2)?));
            let list = |r: &mut Reader<'_>, count: u16| (0..count).map(|_| r.u16()).collect::<Result<Vec<u16>>>();
            let (before, input, after, records);
            if chained {
                let count = r.u16()?;
                before = list(&mut r, count)?;
                let count = r.u16()?;
                input = list(&mut r, count.saturating_sub(1))?;
                let count = r.u16()?;
                after = list(&mut r, count)?;
                records = r.u16()?;
            } else {
                let count = r.u16()?;
                records = r.u16()?;
                input = list(&mut r, count.saturating_sub(1))?;
                (before, after) = (Vec::new(), Vec::new());
            }
            let items = &buffer.items;
            let fits = |which: usize, wanted: &[u16], i: usize, g: u16| Ok(wanted[i] == value(which, g));
            let found =
                self.sequence(lookup, items, at, input.len() as u16, true, |i, g| fits(input_class, &input, i, g))?;
            let Some(found) = found else { continue };
            let last = found.last().copied().unwrap_or(at);
            if self.sequence(lookup, items, at, before.len() as u16, false, |i, g| fits(0, &before, i, g))?.is_none()
                || self.sequence(lookup, items, last, after.len() as u16, true, |i, g| fits(2, &after, i, g))?.is_none()
            {
                continue;
            }
            let matched = [vec![at], found].concat();
            return self.nested(buffer, matched, r, records, depth).map(Some);
        }
        Ok(None)
    }

    /// Applies the lookups that belong to a context at its glyphs.
    fn nested(
        &self,
        buffer: &mut Buffer,
        mut matched: Vec<usize>,
        mut records: Reader<'_>,
        count: u16,
        depth: usize,
    ) -> Result<usize> {
        let mut end = matched.last().map_or(0, |&l| l + 1);
        for _ in 0..count {
            let (sequence, index) = (usize::from(records.u16()?), records.u16()?);
            let Some(&at) = matched.get(sequence) else { continue };
            if depth == MAX_DEPTH || at >= buffer.items.len() {
                continue;
            }
            let length = buffer.items.len();
            let lookup = self.lookup(index, 1)?;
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
        let gsub = self.gsub;
        let Some(index) = self.covered(sub, sub + 2, buffer.items[at].glyph)? else { return Ok(None) };
        let mut r = Reader::at(gsub, sub + 4);
        for forward in [false, true] {
            let count = r.u16()?;
            let coverages = (0..count).map(|_| Ok(sub + usize::from(r.u16()?))).collect::<Result<Vec<usize>>>()?;
            let fits = |i: usize, g: u16| Ok(Coverage::parse(gsub, coverages[i])?.index(g).is_some());
            if self.sequence(lookup, &buffer.items, at, count, forward, fits)?.is_none() {
                return Ok(None);
            }
        }
        if index >= usize::from(r.u16()?) {
            return Ok(None);
        }
        r.skip(index * 2)?;
        buffer.items[at].glyph = r.u16()?;
        Ok(Some(at + 1))
    }
}

/// Where the features for a script and a language are.
fn language_system(
    table: &[u8],
    list: usize,
    script: Option<[u8; 4]>,
    language: Option<[u8; 4]>,
) -> Result<Option<usize>> {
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
    for tag in script.iter().chain([b"DFLT", b"dflt", b"latn"]) {
        found = find(table, list, tag)?;
        if found.is_some() {
            break;
        }
    }
    let Some(script) = found.map(|offset| list + offset) else { return Ok(None) };
    let system = match language {
        Some(tag) => find(table, script + 2, &tag)?,
        None => None,
    };
    let system = system.unwrap_or(usize::from(u16_at(table, script)?));
    Ok((system != 0).then_some(script + system))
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
