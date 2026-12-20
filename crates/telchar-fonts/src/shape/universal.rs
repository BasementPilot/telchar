//! Syllables of the scripts that the specification of the Universal Shaping
//! Engine describes: what a character is comes from the Unicode Character
//! Database, except for those that shaping engines treat differently.

use super::syllable::Kinds::{Broken, Fixed, Other, Whole};
use super::syllable::Pattern::{All, Either, Many, Maybe, One};
use super::syllable::{Kinds, Pattern, SKIPPED, end_of, for_each, mask};
use super::{Feature, Item};
use crate::syllabic::{Kind, Positional, Syllabic, syllabic};
use telchar_syntax::Result;

/// Letters and digits.
const B: u64 = 1;
/// What stands for a letter.
const GB: u64 = 1 << 1;
/// Numbers that can be joined.
const N: u64 = 1 << 2;
const HN: u64 = 1 << 3;
/// Virama.
const H: u64 = 1 << 4;
/// A virama that can also be a mark for a vowel.
const HVM: u64 = 1 << 5;
/// Signs that put the next letter below.
const IS: u64 = 1 << 6;
const SAKOT: u64 = 1 << 7;
/// Repha.
pub(super) const R: u64 = 1 << 8;
const CS: u64 = 1 << 9;
const SUB: u64 = 1 << 10;
/// Marks that change consonants.
const CM_ABOVE: u64 = 1 << 11;
const CM_BELOW: u64 = 1 << 12;
const M_BEFORE: u64 = 1 << 13;
const M_ABOVE: u64 = 1 << 14;
const M_BELOW: u64 = 1 << 15;
const M_AFTER: u64 = 1 << 16;
const V_BEFORE: u64 = 1 << 17;
const V_ABOVE: u64 = 1 << 18;
const V_BELOW: u64 = 1 << 19;
const V_AFTER: u64 = 1 << 20;
const VM_BEFORE: u64 = 1 << 21;
const VM_ABOVE: u64 = 1 << 22;
const VM_BELOW: u64 = 1 << 23;
const VM_AFTER: u64 = 1 << 24;
const F_ABOVE: u64 = 1 << 25;
const F_BELOW: u64 = 1 << 26;
const F_AFTER: u64 = 1 << 27;
const FM_ABOVE: u64 = 1 << 28;
const FM_BELOW: u64 = 1 << 29;
const FM_AFTER: u64 = 1 << 30;
/// Marks of music.
const SM: u64 = 1 << 31;
const SYMBOL: u64 = 1 << 33;
const ZWNJ: u64 = 1 << 34;

/// What a repha stands before.
const AFTER_BASE: u64 = F_ABOVE
    | F_BELOW
    | F_AFTER
    | FM_ABOVE
    | FM_BELOW
    | FM_AFTER
    | M_BEFORE
    | M_ABOVE
    | M_BELOW
    | M_AFTER
    | V_BEFORE
    | V_ABOVE
    | V_BELOW
    | V_AFTER
    | VM_BEFORE
    | VM_ABOVE
    | VM_BELOW
    | VM_AFTER;

pub(super) fn category(c: char) -> u64 {
    use Positional as P;
    use Syllabic as Y;
    match u32::from(c) {
        0x200D | 0x34F | 0x180B..=0x180D | 0x180F | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF => return SKIPPED,
        0x1A60 => return SAKOT,
        0xDCA => return HVM,
        0x25CC => return GB,
        0x1B6B..=0x1B73 => return SM,
        // Where the engine does not follow the database.
        0xF7F => return SYMBOL,
        0xF3E | 0x10A0C => return V_AFTER,
        0xF3F => return V_BEFORE,
        0x1112A | 0x1112B | 0x11131 | 0x11132 => return V_ABOVE,
        0x11127..=0x11129 | 0x1112D | 0x11130 => return V_BELOW,
        0xF86 | 0xF87 | 0x193A | 0x1A7B | 0x1A7C | 0xAA29 | 0x11302 | 0x11303 | 0x114C1 => return VM_ABOVE,
        0x1BF2 | 0x1BF3 => return IS,
        0xF72 | 0xF7A..=0xF7D | 0xF80 | 0xF18 | 0xF19 => return V_BELOW,
        0xF74 | 0x1A18 | 0xAAB4 => return V_ABOVE,
        0xF00 | 0xF01 | 0xF04..=0xF06 | 0x111DA => return B,
        0x1A7F | 0x10A0D => return VM_BELOW,
        0x11134 => return CM_ABOVE,
        0xF71 | 0x10A38 => return CM_BELOW,
        0xA9BE | 0x11942 => return M_AFTER,
        0xAA35 => return M_ABOVE,
        _ => {}
    }
    // Marks of scripts that the database does not describe: those that change
    // letters, and tones.
    match u32::from(c) {
        0x10D27 | 0x18A9 | 0x1E94A => return CM_ABOVE,
        0x859..=0x85B | 0x10AE5 | 0x10AE6 | 0x10F46..=0x10F50 | 0x10F82..=0x10F85 => return CM_BELOW,
        0x7EB..=0x7F3 | 0x7FD | 0x10D24..=0x10D26 | 0x1E944..=0x1E949 => return VM_ABOVE,
        0x16F4F => return CM_BELOW,
        0x16F51..=0x16F87 => return V_AFTER,
        0x16F8F..=0x16F92 => return VM_AFTER,
        _ => {}
    }
    let (what, place, kind) = syllabic(c);
    let is_letter = kind == Kind::Letter;
    // Places: before, above, below and after the letter.
    let placed = |places: [u64; 4]| match place {
        P::Left | P::TopAndLeft | P::TopAndLeftAndRight | P::LeftAndRight => places[0],
        P::Top | P::TopAndBottom | P::TopAndBottomAndRight | P::TopAndRight => places[1],
        P::Bottom | P::Overstruck | P::BottomAndRight | P::BottomAndLeft => places[2],
        P::TopAndBottomAndLeft => places[0],
        _ => places[3],
    };
    match what {
        Y::Number | Y::Consonant | Y::ConsonantHeadLetter | Y::ToneLetter | Y::VowelIndependent => B,
        Y::Avagraha
        | Y::Bindu
        | Y::ConsonantFinal
        | Y::ConsonantMedial
        | Y::ConsonantSubjoined
        | Y::Vowel
        | Y::VowelDependent
            if is_letter =>
        {
            B
        }
        Y::BrahmiJoiningNumber => N,
        Y::NumberJoiner => HN,
        Y::ConsonantPlaceholder => GB,
        Y::ConsonantFinal | Y::ConsonantSucceedingRepha => placed([F_AFTER, F_ABOVE, F_BELOW, F_AFTER]),
        Y::SyllableModifier => match place {
            P::Top => FM_ABOVE,
            P::Bottom => FM_BELOW,
            _ => FM_AFTER,
        },
        Y::ConsonantMedial | Y::ConsonantInitialPostfixed => placed([M_BEFORE, M_ABOVE, M_BELOW, M_AFTER]),
        Y::Nukta | Y::GeminationMark | Y::ConsonantKiller => placed([CM_BELOW, CM_ABOVE, CM_BELOW, CM_BELOW]),
        Y::ConsonantSubjoined => SUB,
        Y::ConsonantWithStacker => CS,
        Y::Virama => H,
        Y::InvisibleStacker => IS,
        Y::ConsonantPrecedingRepha | Y::ConsonantPrefixed => R,
        Y::PureKiller | Y::Vowel | Y::VowelDependent => placed([V_BEFORE, V_ABOVE, V_BELOW, V_AFTER]),
        Y::ToneMark | Y::CantillationMark | Y::RegisterShifter | Y::Visarga | Y::Bindu => {
            placed([VM_BEFORE, VM_ABOVE, VM_BELOW, VM_AFTER])
        }

        Y::NonJoiner => ZWNJ,
        _ => SYMBOL,
    }
}

const MODIFIERS: Pattern = All(&[Many(&One(CM_ABOVE)), Many(&One(CM_BELOW))]);
const CONSONANTS: Pattern =
    All(&[MODIFIERS, Many(&All(&[Either(&[All(&[One(H | HVM | IS | SAKOT), One(B)]), One(SUB)]), MODIFIERS]))]);
const MIDDLE: Pattern = All(&[
    CONSONANTS,
    Maybe(&One(M_BEFORE)),
    Maybe(&One(M_ABOVE)),
    Maybe(&One(M_BELOW)),
    Maybe(&One(M_AFTER)),
    Either(&[All(&[Many(&One(V_BEFORE)), Many(&One(V_ABOVE)), Many(&One(V_BELOW)), Many(&One(V_AFTER))]), One(H)]),
    Maybe(&One(HVM)),
    Many(&One(VM_BEFORE)),
    Many(&One(VM_ABOVE)),
    Many(&One(VM_BELOW)),
    Many(&One(VM_AFTER)),
    Many(&All(&[One(SAKOT), One(B)])),
]);
const TAIL: Pattern = All(&[
    MIDDLE,
    Many(&One(F_ABOVE)),
    Many(&One(F_BELOW)),
    Many(&One(F_AFTER)),
    Either(&[All(&[Many(&One(FM_ABOVE)), Many(&One(FM_BELOW))]), Maybe(&One(FM_AFTER))]),
]);
const MUSIC: Pattern = All(&[One(SM), Many(&One(SM)), Maybe(&One(ZWNJ))]);
const NUMBERS: Pattern = Many(&All(&[One(HN), One(N)]));

/// What can follow the first letter.
const REST: Pattern =
    All(&[Either(&[TAIL, All(&[CONSONANTS, One(IS)]), All(&[MIDDLE, One(SAKOT)])]), Maybe(&One(ZWNJ))]);

pub(super) const SYLLABLES: &[(Kinds, Pattern)] = &[
    (Whole, All(&[Maybe(&One(R | CS)), One(B | GB), REST])),
    (Whole, All(&[One(SYMBOL), REST])),
    (Whole, All(&[One(SYMBOL), MUSIC])),
    (Fixed, All(&[One(N), NUMBERS, Maybe(&One(HN)), Maybe(&One(ZWNJ))])),
    (Broken, All(&[Maybe(&One(R)), Either(&[REST, MUSIC, All(&[NUMBERS, One(HN), Maybe(&One(ZWNJ))])])])),
    (Other, One(u64::MAX)),
];

const FIRST_STAGE: usize = 1;
const REPHA_STAGE: usize = 2;
const PREF_STAGE: usize = 3;
const BASIC_STAGE: usize = 4;
pub(super) const ORDER_STAGE: usize = 5;
const LAST_STAGE: usize = 6;

pub(super) fn features() -> Vec<Feature> {
    let mut out = vec![Feature::new(b"rvrn", 0)];
    out.extend([b"locl", b"ccmp", b"nukt"].map(|tag| Feature::new(tag, 1).per_syllable()));
    out.push(Feature::new(b"akhn", 1).per_syllable().with_joiner());
    out.push(Feature { mask: mask::RPHF, ..Feature::new(b"rphf", REPHA_STAGE).per_syllable().with_joiner() });
    out.push(Feature::new(b"pref", PREF_STAGE).per_syllable().with_joiner());
    let basic = [b"rkrf", b"abvf", b"blwf", b"half", b"pstf", b"vatu", b"cjct"];
    out.extend(basic.map(|tag| Feature::new(tag, BASIC_STAGE).per_syllable().with_joiner()));
    // The form depends on the place of a syllable in its word.
    let forms = [(b"isol", mask::ISOL), (b"init", mask::INIT), (b"medi", mask::MEDI), (b"fina", mask::FINA)];
    out.extend(forms.map(|(tag, mask)| Feature { mask, ..Feature::new(tag, ORDER_STAGE) }));
    let last = [b"abvs", b"blws", b"haln", b"pres", b"psts"];
    out.extend(last.map(|tag| Feature::new(tag, LAST_STAGE).with_joiner()));
    out.extend([b"rlig", b"calt", b"clig", b"liga", b"rclt"].map(|tag| Feature::new(tag, LAST_STAGE)));
    out
}

pub(super) fn before(stage: usize, items: &mut [Item], joins: bool) -> Result<()> {
    match stage {
        // As long as each glyph is a character.
        FIRST_STAGE => {
            let mut at = 0;
            while at < items.len() {
                let end = end_of(items, at);
                let length = if items[at].category == R { 1 } else { 3 };
                items[at..end.min(at + length)].iter_mut().for_each(|i| i.mask |= mask::RPHF);
                at = end;
            }
        }
        REPHA_STAGE => items.iter_mut().for_each(|i| i.is_substituted = false),
        PREF_STAGE => {
            each_syllable(items, |syllable| {
                let repha = syllable.iter_mut().take_while(|i| i.mask & mask::RPHF != 0).find(|i| i.is_substituted);
                if let Some(item) = repha {
                    item.category = R;
                }
            });
            items.iter_mut().for_each(|i| i.is_substituted = false);
        }
        BASIC_STAGE => each_syllable(items, |syllable| {
            // Letters that the font puts before the base are like vowel signs.
            if let Some(item) = syllable.iter_mut().find(|i| i.is_substituted) {
                item.category = V_BEFORE;
            }
        }),
        ORDER_STAGE => {
            if !joins {
                choose_forms(items);
            }
            return for_each(items, |syllable, _| {
                order(syllable);
                Ok(())
            });
        }
        _ => {}
    }
    Ok(())
}

/// Marks whether each syllable is alone, or where it is in its word.
fn choose_forms(items: &mut [Item]) {
    let (mut at, mut is_in_word) = (0, false);
    while at < items.len() {
        let end = end_of(items, at);
        // White space and punctuation are not part of a word.
        let is_syllable =
            |item: &Item| item.is_word && Kinds::of(item) != Kinds::Other || Kinds::of(item) == Kinds::Broken;
        let goes_on = items.get(end).is_some_and(is_syllable);
        let is_one = is_syllable(&items[at]);
        let form = match (is_in_word, goes_on) {
            (false, false) => mask::ISOL,
            (false, true) => mask::INIT,
            (true, true) => mask::MEDI,
            (true, false) => mask::FINA,
        };
        if is_one {
            items[at..end].iter_mut().for_each(|i| i.mask |= form);
        }
        is_in_word = is_one;
        at = end;
    }
}

fn each_syllable(items: &mut [Item], mut act: impl FnMut(&mut [Item])) {
    let mut at = 0;
    while at < items.len() {
        let end = end_of(items, at);
        act(&mut items[at..end]);
        at = end;
    }
}

fn order(items: &mut [Item]) {
    let end = items.len();
    let is_virama = |item: &Item| item.category & (H | HVM | IS) != 0 && !item.is_ligated;
    if items[0].category == R && end > 1 {
        // The repha goes to the end, but before signs and a virama.
        for i in 1..end {
            let is_after = items[i].category & AFTER_BASE != 0 || is_virama(&items[i]);
            if is_after || i == end - 1 {
                let to = if is_after { i - 1 } else { i };
                items[..=to].rotate_left(1);
                break;
            }
        }
    }
    // Signs before the letter go to the beginning, or behind a virama.
    let mut to = 0;
    for i in 0..end {
        if is_virama(&items[i]) {
            to = i + 1;
        } else if items[i].category & (V_BEFORE | VM_BEFORE) != 0 && items[i].component == 0 && to < i {
            items[to..=i].rotate_right(1);
        }
    }
}
