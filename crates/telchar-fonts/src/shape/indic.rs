//! Syllables of nine scripts of India. A consonant without a vowel gets a
//! virama, which fonts turn into a half letter, a letter below or after the
//! base or a repha, the sign of a ra above the syllable. The steps are those of
//! the OpenType specifications for these scripts.

use super::syllable::Kinds::{Broken, Fixed, Other, Whole};
use super::syllable::Pattern::{All, Either, Many, Maybe, One};
use super::syllable::{Kinds, Pattern, for_each, mask, turn_left_vowels};
use super::{Feature, Item, Rules};
use crate::font::Font;
use crate::syllabic::{Positional, Syllabic, syllabic};
use telchar_syntax::Result;

/// Consonants that are no ra.
const C: u64 = 1;
/// Vowels that are letters.
const V: u64 = 1 << 1;
/// Nukta: a dot that makes another consonant.
const N: u64 = 1 << 2;
/// Virama.
const H: u64 = 1 << 3;
const ZWNJ: u64 = 1 << 4;
const ZWJ: u64 = 1 << 5;
/// Vowel signs.
const M: u64 = 1 << 6;
/// Signs that end a syllable, such as an anusvara.
const SM: u64 = 1 << 7;
/// Marks of Vedic texts.
const A: u64 = 1 << 8;
/// What stands for a letter: digits, dashes and so on.
const PLACEHOLDER: u64 = 1 << 9;
const CIRCLE: u64 = 1 << 10;
/// A vowel sign that is written after another sign in some texts.
const MPST: u64 = 1 << 11;
/// A repha that is a character of its own.
pub(super) const REPHA: u64 = 1 << 12;
const RA: u64 = 1 << 13;
/// Consonants after the base.
const CM: u64 = 1 << 14;
const SYMBOL: u64 = 1 << 15;
/// Consonants with which others are stacked.
const CS: u64 = 1 << 16;

const CONSONANTS: u64 = C | CS | RA | CM | V | PLACEHOLDER | CIRCLE;
const JOINERS: u64 = ZWJ | ZWNJ;
const VOWEL_SIGNS: u64 = M | MPST;

// Places in a syllable, from left to right.
const RA_TO_BECOME_REPHA: u8 = 1;
const BEFORE_M: u8 = 2;
const BEFORE_C: u8 = 3;
pub(super) const BASE: u8 = 4;
const AFTER_MAIN: u8 = 5;
const BEFORE_SUB: u8 = 7;
const BELOW: u8 = 8;
const AFTER_SUB: u8 = 9;
const BEFORE_POST: u8 = 10;
const POST: u8 = 11;
const AFTER_POST: u8 = 12;
const SIGNS: u8 = 13;
const END: u8 = 14;

/// How a ra becomes a repha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Repha {
    /// From a ra with a virama.
    Implicit,
    /// Only with a zero width joiner after them.
    Explicit,
    /// It is a character of its own.
    Character,
}

/// What is special in a script.
#[derive(Debug, Clone, Copy)]
pub(super) struct Indic {
    /// The first character of the block.
    block: u32,
    virama: char,
    repha_place: u8,
    repha: Repha,
    /// Whether letters before the base can also get the forms below it.
    below_before: bool,
    /// The places of vowel signs above, below and after the letter.
    above: u8,
    below: u8,
    after: u8,
}

pub(super) const DEVANAGARI: Indic = Indic {
    block: 0x900,
    virama: '\u{94D}',
    repha_place: BEFORE_POST,
    repha: Repha::Implicit,
    below_before: true,
    above: AFTER_SUB,
    below: AFTER_SUB,
    after: AFTER_SUB,
};
pub(super) const BENGALI: Indic =
    Indic { block: 0x980, virama: '\u{9CD}', repha_place: AFTER_SUB, after: AFTER_POST, ..DEVANAGARI };
pub(super) const GURMUKHI: Indic = Indic {
    block: 0xA00,
    virama: '\u{A4D}',
    repha_place: BEFORE_SUB,
    above: AFTER_POST,
    below: AFTER_POST,
    after: AFTER_POST,
    ..DEVANAGARI
};
pub(super) const GUJARATI: Indic =
    Indic { block: 0xA80, virama: '\u{ACD}', below: AFTER_POST, after: AFTER_POST, ..DEVANAGARI };
pub(super) const ORIYA: Indic = Indic {
    block: 0xB00,
    virama: '\u{B4D}',
    repha_place: AFTER_MAIN,
    above: AFTER_MAIN,
    after: AFTER_POST,
    ..DEVANAGARI
};
pub(super) const TAMIL: Indic = Indic {
    block: 0xB80,
    virama: '\u{BCD}',
    repha_place: AFTER_POST,
    below: AFTER_POST,
    after: AFTER_POST,
    ..DEVANAGARI
};
pub(super) const TELUGU: Indic = Indic {
    block: 0xC00,
    virama: '\u{C4D}',
    repha_place: AFTER_POST,
    repha: Repha::Explicit,
    below_before: false,
    above: BEFORE_SUB,
    below: BEFORE_SUB,
    after: AFTER_SUB,
};
pub(super) const KANNADA: Indic = Indic { block: 0xC80, virama: '\u{CCD}', repha: Repha::Implicit, ..TELUGU };
pub(super) const MALAYALAM: Indic = Indic {
    block: 0xD00,
    virama: '\u{D4D}',
    repha_place: AFTER_MAIN,
    repha: Repha::Character,
    below: AFTER_POST,
    after: AFTER_POST,
    ..DEVANAGARI
};

/// What a character is in a syllable.
pub(super) fn category(c: char) -> u64 {
    use Syllabic as Y;
    match u32::from(c) {
        0x930 | 0x9B0 | 0x9F0 | 0xA30 | 0xAB0 | 0xB30 | 0xBB0 | 0xC30 | 0xCB0 | 0xD30 => return RA,
        0x25CC => return CIRCLE,
        0x953 | 0x954 => return SM,
        0xA72 | 0xA73 => return C,
        0xA40 => return MPST,
        0xA51 => return M,
        0xAFB | 0xB55 => return N,
        0x980 | 0x9FC | 0xC80 | 0xD04 | 0x25FB..=0x25FE | 0x2010..=0x2014 => return PLACEHOLDER,
        0xCF1 | 0xCF2 => return CS,
        0xA8F2..=0xA8F7 | 0x1CE9..=0x1CEC | 0x1CEE..=0x1CF1 => return SYMBOL,
        _ => {}
    }
    match syllabic(c).0 {
        Y::Avagraha => SYMBOL,
        Y::Bindu | Y::GeminationMark | Y::SyllableModifier | Y::Visarga => SM,
        Y::BrahmiJoiningNumber | Y::ConsonantPlaceholder | Y::Number | Y::NumberJoiner => PLACEHOLDER,
        Y::CantillationMark => A,
        Y::Consonant | Y::ConsonantDead | Y::ConsonantHeadLetter | Y::ConsonantInitialPostfixed => C,
        Y::ConsonantFinal | Y::ConsonantMedial | Y::ConsonantSubjoined | Y::ConsonantSucceedingRepha => CM,
        Y::ConsonantKiller | Y::PureKiller | Y::VowelDependent => M,
        Y::ConsonantPrecedingRepha => REPHA,
        Y::ConsonantWithStacker => CS,
        Y::InvisibleStacker | Y::Virama => H,
        Y::Joiner => ZWJ,
        Y::NonJoiner => ZWNJ,
        Y::Nukta | Y::ToneMark => N,
        Y::Vowel | Y::VowelIndependent => V,
        Y::ConsonantPrefixed | Y::ModifyingLetter | Y::Other | Y::RegisterShifter | Y::ToneLetter => 0,
    }
}

const HALANT_GROUP: Pattern = All(&[Maybe(&One(JOINERS)), One(H), Maybe(&All(&[One(ZWJ), Maybe(&One(N))]))]);
const CONSONANT: Pattern = All(&[One(C | RA), Maybe(&One(ZWJ)), Maybe(&NUKTA)]);
const NUKTA: Pattern = All(&[One(N), Maybe(&One(N))]);
const VOWEL_GROUP: Pattern =
    All(&[Many(&One(JOINERS)), Either(&[One(M), All(&[Maybe(&One(SM)), One(MPST)])]), Maybe(&One(N)), Maybe(&One(H))]);
const SIGNS_AT_THE_END: Pattern =
    All(&[Maybe(&All(&[Maybe(&One(JOINERS)), One(SM), Maybe(&One(SM)), Maybe(&One(ZWNJ))])), Many(&One(A))]);
/// What can follow the first letter.
const TAIL: Pattern = All(&[
    Many(&All(&[HALANT_GROUP, CONSONANT])),
    Maybe(&One(CM)),
    Either(&[HALANT_GROUP, All(&[One(H), One(ZWNJ)]), Many(&VOWEL_GROUP)]),
    SIGNS_AT_THE_END,
]);
const FIRST_RA: Pattern = Either(&[All(&[One(RA), One(H)]), One(REPHA)]);

pub(super) const SYLLABLES: &[(Kinds, Pattern)] = &[
    (Whole, All(&[Maybe(&One(REPHA | CS)), CONSONANT, TAIL])),
    (Whole, All(&[Maybe(&FIRST_RA), One(V), Maybe(&NUKTA), Either(&[One(ZWJ), TAIL])])),
    (
        Whole,
        All(&[
            Either(&[All(&[Maybe(&One(REPHA | CS)), One(PLACEHOLDER)]), All(&[Maybe(&FIRST_RA), One(CIRCLE)])]),
            Maybe(&NUKTA),
            TAIL,
        ]),
    ),
    (Fixed, All(&[One(SYMBOL), Maybe(&One(N)), SIGNS_AT_THE_END])),
    (Broken, All(&[Maybe(&FIRST_RA), Maybe(&NUKTA), TAIL])),
    (Other, One(u64::MAX)),
];

/// The lookups of each of these features see what the one before has made.
const BASIC: [(&[u8; 4], u32); 11] = [
    (b"nukt", mask::GLOBAL),
    (b"akhn", mask::GLOBAL),
    (b"rphf", mask::RPHF),
    (b"rkrf", mask::GLOBAL),
    (b"pref", mask::PREF),
    (b"blwf", mask::BLWF),
    (b"abvf", mask::ABVF),
    (b"half", mask::HALF),
    (b"pstf", mask::PSTF),
    (b"vatu", mask::GLOBAL),
    (b"cjct", mask::GLOBAL),
];
pub(super) const FIRST_STAGE: usize = 2;
const LAST_STAGE: usize = FIRST_STAGE + BASIC.len();

pub(super) fn features() -> Vec<Feature> {
    let mut out = vec![Feature::new(b"rvrn", 0)];
    out.extend([b"locl", b"ccmp"].map(|tag| Feature::new(tag, 1).per_syllable()));
    for (stage, (tag, mask)) in (FIRST_STAGE..).zip(BASIC) {
        out.push(Feature { mask, ..Feature::new(tag, stage).per_syllable().with_joiners() });
    }
    out.push(Feature { mask: mask::INIT, ..Feature::new(b"init", LAST_STAGE).per_syllable().with_joiners() });
    let last = [b"pres", b"abvs", b"blws", b"psts", b"haln"];
    out.extend(last.map(|tag| Feature::new(tag, LAST_STAGE).per_syllable().with_joiners()));
    out.extend([b"rlig", b"calt", b"clig", b"rclt"].map(|tag| Feature::new(tag, LAST_STAGE)));
    out
}

/// Whether a glyph still is a character of these categories.
fn is(item: &Item, categories: u64) -> bool {
    item.category & categories != 0 && !item.is_ligated
}

fn is_ligature(item: &Item) -> bool {
    item.is_ligated && !item.is_multiplied
}

/// Moves a glyph within a syllable.
fn relocate(items: &mut [Item], from: usize, to: usize) {
    if from < to {
        items[from..=to].rotate_left(1);
    } else {
        items[to..=from].rotate_right(1);
    }
}

impl Indic {
    /// Where a character is in a syllable before letters are combined.
    pub(super) fn position(&self, c: char, category: u64) -> u8 {
        use Positional as P;
        if category & CONSONANTS != 0 {
            return BASE;
        }
        match c {
            '\u{A51}' => return BELOW,
            '\u{B01}' => return BEFORE_SUB,
            _ => {}
        }
        if category & (SM | A | SYMBOL) != 0 {
            return SIGNS;
        }
        if category & VOWEL_SIGNS == 0 {
            return END;
        }
        match syllabic(c).1 {
            P::Left | P::VisualOrderLeft | P::BottomAndLeft | P::TopAndBottomAndLeft => BEFORE_M,
            P::Top | P::TopAndLeft => self.above,
            P::Bottom | P::TopAndBottom => self.below,
            P::Overstruck => AFTER_MAIN,
            P::Na => END,
            _ => match u32::from(c) {
                // In these, the signs after the letter are parts of it.
                0xC3E..=0xC42 | 0xCBE..=0xCC2 | 0xCD7..=0xCFF => BEFORE_SUB,
                _ => self.after,
            },
        }
    }

    pub(super) fn before(&self, stage: usize, font: &Font, rules: &Rules<'_>, items: &mut [Item]) -> Result<()> {
        let is_old = !matches!(rules.script, Some([.., b'2']));
        // Rules of old fonts that need a context do not say what a letter is.
        let without_context = !is_old && self.block != MALAYALAM.block;
        let virama = font.glyph_index(self.virama);
        if stage == FIRST_STAGE {
            if let Some(virama) = virama {
                let mut known = std::collections::BTreeMap::new();
                for item in items.iter_mut().filter(|i| i.position == BASE) {
                    if let Some(position) = known.get(&item.glyph) {
                        item.position = *position;
                        continue;
                    }
                    let around = [virama, item.glyph, virama];
                    let has = |tag| -> Result<bool> {
                        Ok(rules.would_apply(tag, &around[..2], without_context)?
                            || rules.would_apply(tag, &around[1..], without_context)?)
                    };
                    let position = if has(b"blwf")? || has(b"vatu")? {
                        BELOW
                    } else if has(b"pstf")? || has(b"pref")? {
                        POST
                    } else {
                        BASE
                    };
                    known.insert(item.glyph, position);
                    item.position = position;
                }
            }
            return for_each(items, |syllable, _| self.order(rules, syllable, is_old, without_context));
        }
        if stage == LAST_STAGE {
            let has_pre_base = rules.has(b"pref");
            return for_each(items, |syllable, in_word| {
                self.order_again(syllable, virama, has_pre_base, !in_word);
                Ok(())
            });
        }
        Ok(())
    }

    /// Finds the base of a syllable and brings the characters into the order
    /// that the lookups expect.
    fn order(&self, rules: &Rules<'_>, items: &mut [Item], is_old: bool, without_context: bool) -> Result<()> {
        let end = items.len();
        if self.block == KANNADA.block && end >= 3 && is(&items[0], RA) && is(&items[1], H) && is(&items[2], ZWJ) {
            // The joiner shall keep the ra from becoming a repha.
            items.swap(1, 2);
        }
        let mut base = end;
        let mut has_repha = false;
        let mut limit = 0;
        let has_feature = rules.has(b"rphf");
        let fits = match self.repha {
            Repha::Implicit => end >= 3 && !is(&items[2], JOINERS),
            Repha::Explicit => end >= 3 && is(&items[2], ZWJ),
            Repha::Character => false,
        };
        if has_feature && fits {
            let glyphs = [items[0].glyph, items[1].glyph, items[2].glyph];
            if rules.would_apply(b"rphf", &glyphs[..2], without_context)?
                || self.repha == Repha::Explicit && rules.would_apply(b"rphf", &glyphs, without_context)?
            {
                (limit, base, has_repha) = (2, 0, true);
            }
        } else if self.repha == Repha::Character && is(&items[0], REPHA) {
            (limit, base, has_repha) = (1, 0, true);
        }
        if has_repha {
            limit += items[limit..].iter().take_while(|i| is(i, JOINERS)).count();
        }

        // The base is the last consonant that has no form below or after
        // another one.
        let mut seen_below = false;
        for i in (limit..end).rev() {
            if is(&items[i], CONSONANTS) {
                base = i;
                if items[i].position != BELOW && (items[i].position != POST || seen_below) {
                    break;
                }
                seen_below |= items[i].position == BELOW;
            } else if i > 0 && is(&items[i], ZWJ) && is(&items[i - 1], H) {
                // A joiner after a virama asks for a half letter.
                break;
            }
        }
        if has_repha && base == 0 && limit <= 2 {
            has_repha = false;
        }
        items[..base].iter_mut().for_each(|i| i.position = i.position.min(BEFORE_C));
        if let Some(item) = items.get_mut(base) {
            item.position = BASE;
        }
        if has_repha {
            items[0].position = RA_TO_BECOME_REPHA;
        }
        if is_old {
            self.move_virama(items, base);
        }

        // Signs stay with what they follow.
        let mut last = 0;
        for i in 0..end {
            if items[i].category & (JOINERS | N | CM | H) != 0 {
                items[i].position = last;
                if items[i].category == H && last == BEFORE_M {
                    // A virama after a vowel sign before the letter belongs to
                    // the letter.
                    if let Some(j) = (0..i).rev().find(|&j| items[j].position != BEFORE_M) {
                        items[i].position = items[j].position;
                    }
                }
            } else if items[i].position != SIGNS {
                if items[i].category == MPST && i > 0 && items[i - 1].category == SM {
                    items[i - 1].position = items[i].position;
                }
                last = items[i].position;
            }
        }
        // Consonants after the base have what is between them and the one
        // before.
        let mut last = base;
        for i in base + 1..end {
            if is(&items[i], CONSONANTS) {
                let position = items[i].position;
                items[last + 1..i].iter_mut().filter(|i| i.position < SIGNS).for_each(|i| i.position = position);
                last = i;
            } else if items[i].category & VOWEL_SIGNS != 0 {
                last = i;
            }
        }

        items.sort_by_key(|i| i.position);
        turn_left_vowels(items, BEFORE_M, VOWEL_SIGNS);
        let base = items.iter().position(|i| i.position == BASE).unwrap_or(end);
        for item in items.iter_mut().take_while(|i| i.position == RA_TO_BECOME_REPHA) {
            item.mask |= mask::RPHF;
        }
        let before = mask::HALF | if !is_old && self.below_before { mask::BLWF } else { 0 };
        items[..base].iter_mut().for_each(|i| i.mask |= before);
        items[end.min(base + 1)..].iter_mut().for_each(|i| i.mask |= mask::BLWF | mask::ABVF | mask::PSTF);
        if is_old && self.block == DEVANAGARI.block {
            // The eyelash form of ra needs a joiner in old fonts.
            for i in 0..base.saturating_sub(1) {
                if items[i].category == RA
                    && items[i + 1].category == H
                    && (i + 2 == base || items[i + 2].category != ZWJ)
                {
                    items[i..i + 2].iter_mut().for_each(|i| i.mask |= mask::BLWF);
                }
            }
        }
        if rules.has(b"pref") && base + 2 < end {
            // A ra below that is written before the base.
            for i in base + 1..end - 1 {
                if rules.would_apply(b"pref", &[items[i].glyph, items[i + 1].glyph], without_context)? {
                    items[i..i + 2].iter_mut().for_each(|i| i.mask |= mask::PREF);
                    break;
                }
            }
        }
        // After a non-joiner, letters before it do not become half letters.
        for i in 1..end {
            if items[i].category == ZWNJ {
                for j in (0..i).rev() {
                    items[j].mask &= !mask::HALF;
                    if is(&items[j], CONSONANTS) {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// Old fonts expect the first virama after the base at the end.
    fn move_virama(&self, items: &mut [Item], base: usize) {
        let Some(virama) = (base + 1..items.len()).find(|&i| items[i].category == H) else { return };
        let wanted = CONSONANTS | if self.block == KANNADA.block { H } else { 0 };
        let Some(to) = (virama + 1..items.len()).rev().find(|&i| is(&items[i], wanted)) else { return };
        if items[to].category != H {
            relocate(items, virama, to);
        }
    }

    /// Puts vowel signs, rephas and ra below into their places, when it is
    /// known which letters have been combined.
    fn order_again(&self, items: &mut [Item], virama: Option<u16>, has_pre_base: bool, is_first: bool) {
        let end = items.len();
        for item in items.iter_mut() {
            // A combination that was divided again leaves a virama.
            if Some(item.glyph) == virama && item.is_ligated && item.is_multiplied {
                item.category = H;
                (item.is_ligated, item.is_multiplied) = (false, false);
            }
        }
        let is_kerala = matches!(self.block, 0xB80 | 0xD00);
        let mut has_pre_base = has_pre_base;
        let mut base = items.iter().position(|i| i.position >= BASE).unwrap_or(end);
        if base < end {
            if has_pre_base
                && let Some(i) = (base + 1..end).find(|&i| items[i].mask & mask::PREF != 0)
                && !(items[i].is_substituted && is_ligature(&items[i]))
            {
                // The font has no such form: it is an ordinary letter.
                base = i + items[i..].iter().take_while(|i| is(i, H)).count();
                if let Some(item) = items.get_mut(base) {
                    item.position = BASE;
                }
                has_pre_base = false;
            }
            if self.block == MALAYALAM.block && base < end {
                // Letters below that have no form of their own.
                let mut i = base + 1;
                while i < end {
                    i += items[i..].iter().take_while(|i| is(i, JOINERS)).count();
                    if i == end || !is(&items[i], H) {
                        break;
                    }
                    i += 1;
                    i += items[i..].iter().take_while(|i| is(i, JOINERS)).count();
                    if i < end && is(&items[i], CONSONANTS) && items[i].position == BELOW {
                        base = i;
                        items[base].position = BASE;
                    } else {
                        break;
                    }
                    i += 1;
                }
            }
            if base > 0 && items.get(base).is_some_and(|i| i.position > BASE) {
                base -= 1;
            }
        }
        if base == end && base > 0 && is(&items[base - 1], ZWJ) {
            base -= 1;
        }
        if base < end {
            while base > 0 && is(&items[base], N | H) {
                base -= 1;
            }
        }

        if end > 1 && base > 0 {
            self.move_vowels(items, &mut base, is_kerala);
        }
        if end > 1
            && items[0].position == RA_TO_BECOME_REPHA
            && ((items[0].category == REPHA) != is_ligature(&items[0]))
        {
            let to = self.place_of_repha(items, base);
            relocate(items, 0, to);
            if 0 < base && base <= to {
                base -= 1;
            }
        }
        if has_pre_base
            && let Some(i) = (end.min(base + 1)..end).find(|&i| items[i].mask & mask::PREF != 0)
            && is_ligature(&items[i])
        {
            let mut to = base;
            if !is_kerala {
                while to > 0 && !is(&items[to - 1], VOWEL_SIGNS | H) {
                    to -= 1;
                }
            }
            if to > 0 && is(&items[to - 1], H) && is(&items[to], JOINERS) {
                to += 1;
            }
            relocate(items, i, to);
        }
        if is_first && items[0].position == BEFORE_M {
            items[0].mask |= mask::INIT;
        }
    }

    /// Moves vowel signs that stand before the letter behind the half letters.
    fn move_vowels(&self, items: &mut [Item], base: &mut usize, is_kerala: bool) {
        let mut to = if *base == items.len() { base.saturating_sub(2) } else { *base - 1 };
        if !is_kerala {
            loop {
                while to > 0 && !is(&items[to], VOWEL_SIGNS | H) {
                    to -= 1;
                }
                if !is(&items[to], H) || items[to].position == BEFORE_M {
                    to = 0;
                } else if items.get(to + 1).is_some_and(|i| is(i, ZWJ)) && to > 0 {
                    to -= 1;
                    continue;
                }
                break;
            }
        }
        if to == 0 || items[to].position == BEFORE_M {
            return;
        }
        for i in (1..=to).rev() {
            if items[i - 1].position == BEFORE_M {
                if i - 1 < *base && *base <= to {
                    *base -= 1;
                }
                relocate(items, i - 1, to);
                to -= 1;
            }
        }
    }

    /// Where the repha goes that is at the beginning.
    fn place_of_repha(&self, items: &[Item], base: usize) -> usize {
        let end = items.len();
        // After the first virama that is seen before the base.
        if let Some(virama) = (1..base).find(|&i| is(&items[i], H)) {
            let has_joiner = virama + 1 < base && is(&items[virama + 1], JOINERS);
            return virama + usize::from(has_joiner);
        }
        let behind = |fits: &dyn Fn(u8) -> bool| {
            base + items[end.min(base + 1)..].iter().take_while(|i| fits(i.position)).count()
        };
        if self.repha_place == AFTER_MAIN && base < end {
            return behind(&|position| position <= AFTER_MAIN);
        }
        if self.repha_place == AFTER_SUB && base < end {
            return behind(&|position| !matches!(position, POST | AFTER_POST | SIGNS));
        }
        // At the end, but before signs such as an anusvara, and before a
        // virama that is seen if there are vowel signs.
        let mut to = end - 1;
        while to > 0 && items[to].position == SIGNS {
            to -= 1;
        }
        if is(&items[to], H) {
            let mut i = base + 1;
            while i < to {
                to -= usize::from(items[i].category & VOWEL_SIGNS != 0);
                i += 1;
            }
        }
        to
    }
}
