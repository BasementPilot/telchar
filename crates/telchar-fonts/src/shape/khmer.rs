//! Khmer syllables. A coeng (U+17D2) makes the next letter a form below or
//! after the base; a ra gets a form before it. Vowel signs stand before, above,
//! below and after the letter.

use super::syllable::Kinds::{Broken, Other, Whole};
use super::syllable::Pattern::{All, Many, Maybe, One};
use super::syllable::{Kinds, Pattern, for_each, mask};
use super::{Feature, Item};
use crate::syllabic::{Positional, Syllabic, syllabic};
use telchar_syntax::Result;

const C: u64 = 1;
const RA: u64 = 1 << 1;
/// The coeng.
const H: u64 = 1 << 2;
const ZWNJ: u64 = 1 << 3;
const ZWJ: u64 = 1 << 4;
/// What stands for a letter.
const PLACEHOLDER: u64 = 1 << 5;
/// Signs that change the sound of the letter.
const SHIFTER: u64 = 1 << 6;
/// Signs above, which can be between vowel signs.
const ABOVE: u64 = 1 << 7;
/// Signs at the end.
const LAST: u64 = 1 << 8;
const VOWEL_ABOVE: u64 = 1 << 9;
const VOWEL_BELOW: u64 = 1 << 10;
const VOWEL_BEFORE: u64 = 1 << 11;
const VOWEL_AFTER: u64 = 1 << 12;

const JOINERS: u64 = ZWJ | ZWNJ;

pub(super) fn category(c: char) -> u64 {
    use Syllabic as Y;
    match u32::from(c) {
        0x179A => return RA,
        0x17B4 | 0x17B5 => return 0,
        0x17C9 | 0x17CA | 0x17CC => return SHIFTER,
        0x17C6 | 0x17CB | 0x17CD..=0x17D1 => return ABOVE,
        0x17C7 | 0x17C8 | 0x17D3 | 0x17DD => return LAST,
        0x17BE => return VOWEL_ABOVE,
        0x17BF | 0x17C0 | 0x17C4 | 0x17C5 => return VOWEL_AFTER,
        0x17D9 | 0x25CC => return PLACEHOLDER,
        _ => {}
    }
    match syllabic(c) {
        (Y::Consonant | Y::VowelIndependent, ..) => C,
        (Y::InvisibleStacker, ..) => H,
        (Y::Joiner, ..) => ZWJ,
        (Y::NonJoiner, ..) => ZWNJ,
        (Y::ConsonantPlaceholder | Y::Number, ..) => PLACEHOLDER,
        (Y::VowelDependent, place, _) => match place {
            Positional::Left => VOWEL_BEFORE,
            Positional::Top => VOWEL_ABOVE,
            Positional::Bottom => VOWEL_BELOW,
            _ => VOWEL_AFTER,
        },
        _ => 0,
    }
}

const SIGNS: Pattern = Many(&All(&[Many(&One(JOINERS)), One(ABOVE)]));
const LETTER: Pattern = All(&[One(C | RA), Maybe(&SHIFT)]);
const SHIFT: Pattern = All(&[Maybe(&One(JOINERS)), One(SHIFTER)]);
const VOWELS: Pattern = All(&[
    Maybe(&One(VOWEL_BEFORE)),
    SIGNS,
    Maybe(&One(VOWEL_BELOW)),
    SIGNS,
    Maybe(&All(&[Maybe(&One(JOINERS)), One(VOWEL_ABOVE)])),
    SIGNS,
    Maybe(&One(VOWEL_AFTER)),
]);
const TAIL: Pattern = All(&[
    Maybe(&One(SHIFTER)),
    Many(&All(&[One(H), LETTER])),
    super::syllable::Pattern::Either(&[
        One(H),
        All(&[SIGNS, VOWELS, SIGNS, Maybe(&All(&[One(H), One(C | RA)])), Many(&One(LAST))]),
    ]),
]);

pub(super) const SYLLABLES: &[(Kinds, Pattern)] = &[
    (Whole, All(&[super::syllable::Pattern::Either(&[LETTER, One(PLACEHOLDER)]), TAIL])),
    (Broken, TAIL),
    (Other, One(u64::MAX)),
];

pub(super) const FIRST_STAGE: usize = 1;

pub(super) fn features() -> Vec<Feature> {
    let mut out = vec![Feature::new(b"rvrn", 0)];
    out.extend([b"locl", b"ccmp"].map(|tag| Feature::new(tag, 1).per_syllable()));
    let basic = [
        (b"pref", mask::PREF),
        (b"blwf", mask::BLWF),
        (b"abvf", mask::ABVF),
        (b"pstf", mask::PSTF),
        (b"cfar", mask::CFAR),
    ];
    out.extend(basic.map(|(tag, mask)| Feature { mask, ..Feature::new(tag, 1).per_syllable().with_joiners() }));
    out.extend([b"pres", b"abvs", b"blws", b"psts"].map(|tag| Feature::new(tag, 2).with_joiners()));
    out.extend([b"rlig", b"calt", b"clig", b"rclt"].map(|tag| Feature::new(tag, 2)));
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
    items[1..].iter_mut().for_each(|i| i.mask |= mask::BLWF | mask::ABVF | mask::PSTF);
    let mut coengs = 0;
    for i in 1..end {
        if items[i].category == H && coengs <= 2 && i + 1 < end {
            coengs += 1;
            if items[i + 1].category == RA {
                // A ra below another letter stands before it.
                items[i..i + 2].iter_mut().for_each(|i| i.mask |= mask::PREF);
                items[..i + 2].rotate_right(2);
                items[i + 2..].iter_mut().for_each(|i| i.mask |= mask::CFAR);
                coengs = 2;
            }
        } else if items[i].category == VOWEL_BEFORE {
            items[..=i].rotate_right(1);
        }
    }
}
