//! Which glyphs any text of some characters can get, for fonts that are
//! embedded before the text is known, such as those of form fields.

use super::{
    Matching, Need, Rules, Shaping, default_features, hangul, is_variation_selector, script_number, script_of,
    syllable::Script,
};
use crate::bidi_data::mirrored;
use crate::font::Font;
use crate::joining::{compositions, decomposed};
use crate::layout::{Coverage, coverage_index};
use crate::reader::{Reader, font_error, u16_at};
use crate::syllabic::divided;
use std::collections::{BTreeMap, BTreeSet};
use telchar_syntax::Result;

/// How many subtables, rules and ligatures are compared with all glyphs.
const MAX_STEPS: usize = 1 << 27;
/// The longest text of a ligature in bytes. Ligatures of ligatures of
/// ligatures could stand for any length.
const MAX_TEXT: usize = 1024;

/// The glyphs with the text that each one stands for.
type Glyphs = BTreeMap<u16, String>;

impl Font {
    /// All glyphs that [`Font::shape`] can give any text of these characters,
    /// if no features are switched on or off, with the text that each one
    /// stands for alone. Characters without a glyph are ignored.
    ///
    /// A few of the glyphs may never appear, because it is not examined
    /// whether letters can follow each other.
    pub fn reachable_glyphs(&self, characters: &BTreeSet<char>) -> Result<BTreeMap<u16, String>> {
        let all = self.prepared(characters);
        let mut out = Glyphs::new();
        // What was asked for comes first, if characters share a glyph.
        for &c in characters.iter().chain(&all) {
            if let Some(glyph) = self.text_glyph(c) {
                out.entry(glyph).or_insert_with(|| c.into());
            }
        }
        // The rules depend on the script.
        let mut scripts: BTreeMap<Option<u32>, String> = BTreeMap::new();
        for &c in &all {
            scripts.entry(script_number(c)).or_default().push(c);
        }
        for (c, selector, glyph) in self.variants_of(&all, characters) {
            out.entry(glyph).or_insert_with(|| String::from_iter([c, selector]));
        }
        let Some(gsub) = self.table(b"GSUB") else { return Ok(out) };
        let common = scripts.remove(&None).unwrap_or_default();
        if scripts.is_empty() {
            scripts.insert(None, String::new());
        }
        for text in scripts.values() {
            let syllables = Script::of(text)?;
            let tags = syllables.map_or_else(|| script_of(text).into_iter().collect(), Script::tags);
            let plan = syllables.map_or_else(|| default_features(false), Script::features);
            let gdef = self.table(b"GDEF");
            let rules = Rules::new(gsub, gdef, self.coordinates(), &tags, &Shaping::default(), &plan, false)?;
            let own: BTreeSet<char> = text.chars().chain(common.chars()).collect();
            let variants = self.variants_of(&own, characters).into_iter().map(|variant| variant.2);
            let mut own: Glyphs = own
                .iter()
                .filter_map(|&c| self.text_glyph(c))
                .chain(variants)
                .filter_map(|glyph| Some((glyph, out.get(&glyph)?.clone())))
                .collect();
            rules.reach(&mut own, self.num_glyphs())?;
            for (glyph, text) in own {
                out.entry(glyph).or_insert(text);
            }
        }
        Ok(out)
    }

    /// The glyphs that the variation selectors among `selectors` choose for
    /// `characters`.
    pub(crate) fn variants_of(
        &self,
        characters: &BTreeSet<char>,
        selectors: &BTreeSet<char>,
    ) -> Vec<(char, char, u16)> {
        let selectors = selectors.iter().copied().filter(|&c| is_variation_selector(c));
        let of =
            |selector| characters.iter().filter_map(move |&c| Some((c, selector, self.variant_glyph(c, selector)?)));
        selectors.flat_map(of).collect()
    }

    /// The characters with those that take their place before the rules of the
    /// font apply.
    pub(crate) fn prepared(&self, characters: &BTreeSet<char>) -> BTreeSet<char> {
        let mut all = characters.clone();
        let mut open: Vec<char> = all.iter().copied().collect();
        while let Some(c) = open.pop() {
            let parts = [decomposed(c), divided(c)].into_iter().flatten().flat_map(|(a, b)| [a, b]);
            let vowel = match c {
                '\u{E33}' => Some(['\u{E4D}', '\u{E32}']),
                '\u{EB3}' => Some(['\u{ECD}', '\u{EB2}']),
                _ => None,
            };
            for c in parts.chain(vowel.into_iter().flatten()).chain([mirrored(c)]) {
                if all.insert(c) {
                    open.push(c);
                }
            }
        }
        // Korean syllables and their letters.
        for (leading, vowel, trailing) in characters.iter().filter_map(|&c| hangul::letters(c)) {
            all.extend([Some(leading), Some(vowel), trailing].into_iter().flatten());
        }
        let trailing: Vec<Option<char>> = std::iter::once(None).chain(all.iter().copied().map(Some)).collect();
        let is_jamo = |c: &&char| hangul::is_letter(**c);
        let jamo: Vec<char> = all.iter().filter(is_jamo).copied().collect();
        for &leading in &jamo {
            for &vowel in jamo.iter().filter(|&&vowel| hangul::syllable(leading, vowel, None).is_some()) {
                all.extend(trailing.iter().filter_map(|&trailing| hangul::syllable(leading, vowel, trailing)));
            }
        }
        // Each composition can be a part of another one.
        loop {
            let new: Vec<char> = compositions(&all).filter(|c| !all.contains(c)).collect();
            if new.is_empty() {
                break;
            }
            all.extend(new);
        }
        if all.contains(&'\u{9AF}') && all.contains(&'\u{9BC}') {
            all.insert('\u{9DF}');
        }
        // The place of signs without a letter.
        if characters.iter().any(|&c| Need::of_character(c) == Need::Rules) {
            all.insert('\u{25CC}');
        }
        all.retain(|&c| self.text_glyph(c).is_some());
        all
    }
}

impl Rules<'_> {
    /// Adds what the lookups make of the glyphs, until nothing is new.
    fn reach(&self, glyphs: &mut Glyphs, count: u16) -> Result<()> {
        self.steps.set(MAX_STEPS);
        let mut lookups: BTreeSet<u16> = self.stages.iter().flat_map(|stage| stage.keys().copied()).collect();
        loop {
            let before = (glyphs.len(), lookups.len());
            for index in lookups.clone() {
                let lookup = self.lookup(index, 1, Matching::default())?;
                for &sub in &lookup.subtables {
                    self.step(1 + glyphs.len())?;
                    if matches!(lookup.kind, 5 | 6) {
                        for &glyph in glyphs.keys() {
                            self.each_context(&lookup, sub, glyph, |context| {
                                self.step(usize::from(context.count))?;
                                let mut records = context.records;
                                for _ in 0..context.count {
                                    records.skip(2)?;
                                    lookups.insert(records.u16()?);
                                }
                                Ok(None::<()>)
                            })?;
                        }
                    } else {
                        let new = self.replaced(lookup.kind, sub, glyphs, count)?;
                        glyphs.extend(new);
                    }
                }
            }
            if (glyphs.len(), lookups.len()) == before {
                return Ok(());
            }
        }
    }

    /// The new glyphs that a subtable makes of the known ones. The font has
    /// `num_glyphs` glyphs.
    fn replaced(&self, kind: u16, sub: usize, glyphs: &Glyphs, num_glyphs: u16) -> Result<Glyphs> {
        let table = self.table;
        let mut out = Glyphs::new();
        let mut add = |glyph: u16, text: &str| {
            if glyph < num_glyphs && !glyphs.contains_key(&glyph) && !out.contains_key(&glyph) {
                out.insert(glyph, text.to_owned());
            }
        };
        let format = u16_at(table, sub)?;
        let coverage = sub + usize::from(u16_at(table, sub + 2)?);
        // Coverage tables are often much shorter than the list of glyphs.
        let covered: Vec<(u16, usize)> = if u16_at(table, coverage + 2)? < 16 {
            Coverage::parse(table, coverage)?.glyphs()
        } else {
            let index = |&glyph: &u16| Ok(coverage_index(table, coverage, glyph)?.map(|index| (glyph, index)));
            glyphs.keys().filter_map(|glyph| index(glyph).transpose()).collect::<Result<_>>()?
        };
        for (glyph, index) in covered {
            let Some(text) = glyphs.get(&glyph) else { continue };
            let table_of =
                |index: usize| Ok::<_, telchar_syntax::Error>(sub + usize::from(u16_at(table, sub + 6 + index * 2)?));
            match kind {
                1 if format == 1 => add(glyph.wrapping_add(u16_at(table, sub + 4)?), text),
                1 if format == 2 => add(u16_at(table, sub + 6 + index * 2)?, text),
                2 => {
                    let mut r = Reader::at(table, table_of(index)?);
                    let count = r.u16()?;
                    self.step(usize::from(count))?;
                    for i in 0..count {
                        // Only the first one stands for the text.
                        add(r.u16()?, if i == 0 { text } else { "\u{2060}" });
                    }
                }
                3 => {
                    let set = table_of(index)?;
                    if u16_at(table, set)? > 0 {
                        add(u16_at(table, set + 2)?, text);
                    }
                }
                4 => {
                    let set = table_of(index)?;
                    for i in 0..usize::from(u16_at(table, set)?) {
                        self.step(1)?;
                        let mut r = Reader::at(table, set + usize::from(u16_at(table, set + 2 + i * 2)?));
                        let (new, count) = (r.u16()?, r.u16()?);
                        if glyphs.contains_key(&new) {
                            continue;
                        }
                        let mut whole = text.clone();
                        let mut is_possible = true;
                        for _ in 1..count {
                            self.step(1)?;
                            if whole.len() > MAX_TEXT {
                                return Err(font_error("a ligature stands for too much text"));
                            }
                            match glyphs.get(&r.u16()?) {
                                Some(text) => whole.push_str(text),
                                None => {
                                    is_possible = false;
                                    break;
                                }
                            }
                        }
                        if is_possible {
                            add(new, &whole);
                        }
                    }
                }
                8 => {
                    let mut r = Reader::at(table, sub + 4);
                    for _ in 0..2 {
                        let count = usize::from(r.u16()?);
                        r.skip(count * 2)?;
                    }
                    if index < usize::from(r.u16()?) {
                        r.skip(index * 2)?;
                        add(r.u16()?, text);
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }
}
