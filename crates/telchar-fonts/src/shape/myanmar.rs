//! Syllables of Myanmar and of the languages that use its letters. Fonts have
//! rules for them under the tag `mym2`.

use super::syllable::Kinds::{Broken, Other, Whole};
use super::syllable::Pattern::{All, Either, Many, Maybe, One};
use super::syllable::{Kinds, Pattern, for_each, mask, turn_left_vowels};
use super::{Feature, Item};
use crate::syllabic::{Positional, Syllabic, syllabic};
use telchar_syntax::Result;

const C: u64 = 1;
/// Letters that can become a kinzi.
const RA: u64 = 1 << 1;
/// Vowels that are letters.
const V: u64 = 1 << 2;
/// The sign that puts the next letter below.
const H: u64 = 1 << 3;
const JOINERS: u64 = 1 << 4;
const PLACEHOLDER: u64 = 1 << 5;
/// Asat: the letter has no vowel.
const ASAT: u64 = 1 << 6;
const MEDIAL_Y: u64 = 1 << 7;
const MEDIAL_R: u64 = 1 << 8;
const MEDIAL_W: u64 = 1 << 9;
const MEDIAL_H: u64 = 1 << 10;
const MEDIAL_L: u64 = 1 << 11;
const VOWEL_BEFORE: u64 = 1 << 12;
const VOWEL_ABOVE: u64 = 1 << 13;
const VOWEL_BELOW: u64 = 1 << 14;
const VOWEL_AFTER: u64 = 1 << 15;
/// Anusvara and similar signs.
const ANUSVARA: u64 = 1 << 16;
/// The dot below.
const DOT: u64 = 1 << 17;
/// Tones of Pwo Karen.
const TONE: u64 = 1 << 18;
/// Visarga and other signs at the end.
const SIGN: u64 = 1 << 19;
const VARIANT: u64 = 1 << 20;
/// Letters with which others are stacked.
const CS: u64 = 1 << 21;

const CONSONANTS: u64 = C | CS | RA | V | PLACEHOLDER;

const BEFORE_M: u8 = 2;
const BEFORE_C: u8 = 3;
const BASE: u8 = 4;
const AFTER_MAIN: u8 = 5;
const BEFORE_SUB: u8 = 7;
const BELOW: u8 = 8;
const AFTER_SUB: u8 = 9;

pub(super) fn category(c: char) -> u64 {
    use Syllabic as Y;
    match u32::from(c) {
        0x1004 | 0x101B | 0x105A => return RA,
        0x1032 | 0x1036 => return ANUSVARA,
        0x1037 | 0xAA7C | 0xAA7D => return DOT,
        0x109C => return SIGN,
        0x103A => return ASAT,
        0x103B | 0x105E | 0x105F => return MEDIAL_Y,
        0x103C => return MEDIAL_R,
        0x103D | 0x1082 => return MEDIAL_W,
        0x103E => return MEDIAL_H,
        0x1060 => return MEDIAL_L,
        0x1063 | 0x1064 | 0x1069..=0x106D | 0xAA7B => return TONE,
        0x104E => return C,
        0x104A | 0x104B | 0x25CC => return PLACEHOLDER,
        0xFE00..=0xFE0F => return VARIANT,
        _ => {}
    }
    match syllabic(c) {
        (Y::Consonant, ..) => C,
        (Y::VowelIndependent, ..) => V,
        (Y::ConsonantWithStacker, ..) => CS,
        (Y::InvisibleStacker | Y::Virama, ..) => H,
        (Y::Joiner | Y::NonJoiner, ..) => JOINERS,
        (Y::ConsonantPlaceholder | Y::Number, ..) => PLACEHOLDER,
        (Y::Visarga | Y::ToneMark | Y::SyllableModifier, ..) => SIGN,
        (Y::Bindu, ..) => ANUSVARA,
        (Y::VowelDependent, place, _) => match place {
            Positional::Left => VOWEL_BEFORE,
            Positional::Top => VOWEL_ABOVE,
            Positional::Bottom => VOWEL_BELOW,
            _ => VOWEL_AFTER,
        },
        _ => 0,
    }
}

const DOTS: Pattern = Maybe(&All(&[One(DOT), Maybe(&One(ASAT))]));
const MEDIALS: Pattern = All(&[
    Maybe(&One(MEDIAL_Y)),
    Maybe(&One(ASAT)),
    Maybe(&One(MEDIAL_R)),
    Maybe(&All(&[
        Either(&[
            All(&[One(MEDIAL_W), Maybe(&One(MEDIAL_H)), Maybe(&One(MEDIAL_L))]),
            All(&[One(MEDIAL_H), Maybe(&One(MEDIAL_L))]),
            One(MEDIAL_L),
        ]),
        Maybe(&One(ASAT)),
    ])),
]);
const VOWELS: Pattern = All(&[
    Many(&All(&[One(VOWEL_BEFORE), Maybe(&One(VARIANT))])),
    Many(&One(VOWEL_ABOVE)),
    Many(&One(VOWEL_BELOW)),
    Many(&One(ANUSVARA)),
    DOTS,
]);
const VOWELS_AFTER: Pattern = All(&[
    One(VOWEL_AFTER),
    Maybe(&One(MEDIAL_H)),
    Maybe(&One(MEDIAL_L)),
    Many(&One(ASAT)),
    Many(&One(VOWEL_ABOVE)),
    Many(&One(ANUSVARA)),
    DOTS,
]);
const TONES: Pattern =
    Either(&[One(SIGN), All(&[One(TONE), Many(&One(ANUSVARA)), Maybe(&One(DOT)), Maybe(&One(ASAT))])]);
const TAIL: Pattern = All(&[
    Many(&All(&[One(H), One(C | RA | V), Maybe(&One(VARIANT))])),
    Either(&[
        One(H),
        All(&[Many(&One(ASAT)), MEDIALS, VOWELS, Many(&VOWELS_AFTER), Many(&TONES), Maybe(&One(JOINERS))]),
    ]),
]);
const KINZI: Pattern = All(&[One(RA), One(ASAT), One(H)]);

pub(super) const SYLLABLES: &[(Kinds, Pattern)] = &[
    (Other, One(JOINERS)),
    (Whole, All(&[Maybe(&Either(&[KINZI, One(CS)])), One(C | RA | V | PLACEHOLDER), Maybe(&One(VARIANT)), TAIL])),
    (Broken, All(&[Maybe(&KINZI), Maybe(&One(VARIANT)), TAIL])),
    (Other, One(u64::MAX)),
];

pub(super) const FIRST_STAGE: usize = 2;

pub(super) fn features() -> Vec<Feature> {
    let mut out = vec![Feature::new(b"rvrn", 0)];
    out.extend([b"locl", b"ccmp"].map(|tag| Feature::new(tag, 1).per_syllable()));
    for (stage, tag) in (2..).zip([b"rphf", b"pref", b"blwf", b"pstf"]) {
        out.push(Feature::new(tag, stage).per_syllable().with_joiners());
    }
    out.extend([b"pres", b"abvs", b"blws", b"psts"].map(|tag| Feature::new(tag, 6).with_joiners()));
    out.extend([b"rlig", b"calt", b"clig", b"liga", b"rclt"].map(|tag| Feature::new(tag, 6)));
    out
}

pub(super) fn before(stage: usize, items: &mut [Item]) -> Result<()> {
    if stage == FIRST_STAGE {
        return for_each(items, |syllable, _| {
            order(syllable);
            Ok(())
        });
    }
    Ok(())
}

fn order(items: &mut [Item]) {
    let end = items.len();
    let has_kinzi = end >= 3 && items[0].category == RA && items[1].category == ASAT && items[2].category == H;
    let limit = if has_kinzi { 3 } else { 0 };
    let base = items[limit..].iter().position(|i| i.category & CONSONANTS != 0).map(|i| i + limit);
    let base = base.unwrap_or(if has_kinzi { 0 } else { limit });
    items[..limit].iter_mut().for_each(|i| i.position = AFTER_MAIN);
    let mut at = limit;
    while at < base {
        items[at].position = BEFORE_C;
        at += 1;
    }
    if at < end {
        items[at].position = BASE;
        at += 1;
    }
    let mut position = AFTER_MAIN;
    for i in at..end {
        items[i].position = match items[i].category {
            MEDIAL_R => BEFORE_C,
            VOWEL_BEFORE => BEFORE_M,
            VARIANT => items[i - 1].position,
            VOWEL_BELOW if matches!(position, AFTER_MAIN | BELOW) => {
                position = BELOW;
                position
            }
            ANUSVARA if position == BELOW => BEFORE_SUB,
            _ => {
                if position == BELOW {
                    position = AFTER_SUB;
                }
                position
            }
        };
    }
    items.sort_by_key(|i| i.position);
    turn_left_vowels(items, BEFORE_M, VOWEL_BEFORE);
    items.iter_mut().for_each(|i| i.mask |= mask::GLOBAL);
}
