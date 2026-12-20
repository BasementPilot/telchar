//! Korean text of single letters (jamo): syllables get the glyph of the whole
//! syllable if Unicode and the font have one. Otherwise, as in old texts, the
//! font has forms of the letters that fit together (features `ljmo`, `vjmo`
//! and `tjmo`).

use super::{Characters, Item, mask, merge};
use crate::font::Font;

/// The first syllable of Unicode (3.12 of the Unicode Standard), and the
/// letters before the first one of each kind.
const FIRST: u32 = 0xAC00;
const LEADING: u32 = 0x1100;
const VOWEL: u32 = 0x1161;
const TRAILING: u32 = 0x11A7;
const VOWELS: u32 = 21;
const TRAILINGS: u32 = 28;

fn is_leading(c: char) -> bool {
    matches!(u32::from(c), 0x1100..=0x115F | 0xA960..=0xA97C)
}

fn is_vowel(c: char) -> bool {
    matches!(u32::from(c), 0x1160..=0x11A7 | 0xD7B0..=0xD7C6)
}

fn is_trailing(c: char) -> bool {
    matches!(u32::from(c), 0x11A8..=0x11FF | 0xD7CB..=0xD7FB)
}

/// Whether a character is a single letter of a syllable.
pub(super) fn is_letter(c: char) -> bool {
    is_leading(c) || is_vowel(c) || is_trailing(c)
}

/// Marks for the tone, which are written after the syllable, but stand on its
/// left side.
pub(super) fn is_tone(c: char) -> bool {
    matches!(c, '\u{302E}' | '\u{302F}')
}

/// The syllable of two or three letters, if they are modern ones.
pub(super) fn syllable(leading: char, vowel: char, trailing: Option<char>) -> Option<char> {
    let l = u32::from(leading).checked_sub(LEADING).filter(|l| *l < 19)?;
    let v = u32::from(vowel).checked_sub(VOWEL).filter(|v| *v < VOWELS)?;
    let t = match trailing {
        None => 0,
        Some(c) => u32::from(c).checked_sub(TRAILING).filter(|t| (1..TRAILINGS).contains(t))?,
    };
    char::from_u32(FIRST + (l * VOWELS + v) * TRAILINGS + t)
}

/// The letters of a syllable.
pub(super) fn letters(c: char) -> Option<(char, char, Option<char>)> {
    let number = u32::from(c).checked_sub(FIRST).filter(|n| *n < 19 * VOWELS * TRAILINGS)?;
    let (syllable, trailing) = (number / TRAILINGS, number % TRAILINGS);
    let trailing = if trailing == 0 { None } else { Some(char::from_u32(TRAILING + trailing)?) };
    Some((char::from_u32(LEADING + syllable / VOWELS)?, char::from_u32(VOWEL + syllable % VOWELS)?, trailing))
}

/// Replaces letters by syllables and the other way around, so that the font
/// has glyphs for them, and puts marks for the tone before their syllables.
pub(super) fn prepare(font: &Font, characters: Characters) -> Characters {
    if !characters.iter().any(|(c, _)| is_letter(*c) || is_tone(*c) || letters(*c).is_some()) {
        return characters;
    }
    let has = |c: char| font.glyph_index(c).is_some();
    let mut out = Characters::with_capacity(characters.len());
    let mut at = 0;
    // Where the last syllable begins, if it ends at the end of `out`.
    let mut last = None;
    while let Some((c, range)) = characters.get(at).cloned() {
        let next = |i: usize| characters.get(at + i).map(|c| c.0);
        let start = out.len();
        if is_tone(c) {
            let is_spacing = font.glyph_index(c).is_some_and(|glyph| font.advance(glyph) != 0);
            out.push((c, range.clone()));
            match last {
                Some(first) => {
                    if is_spacing {
                        out[first..].rotate_right(1);
                    }
                    merge(&mut out[first..]);
                }
                None if has('\u{25CC}') => {
                    out.insert(if is_spacing { start + 1 } else { start }, ('\u{25CC}', range));
                }
                None => {}
            }
            last = None;
            at += 1;
            continue;
        }
        let (parts, count) = match (letters(c), next(1)) {
            (None, Some(vowel)) if is_leading(c) && is_vowel(vowel) => {
                let trailing = next(2).filter(|c| is_trailing(*c));
                let count = 2 + usize::from(trailing.is_some());
                (Some((c, vowel, trailing)), count)
            }
            (Some((leading, vowel, None)), Some(trailing)) if is_trailing(trailing) => {
                (Some((leading, vowel, Some(trailing))), 2)
            }
            (parts, _) => (parts, 1),
        };
        last = None;
        if let Some((leading, vowel, trailing)) = parts {
            last = Some(start);
            let whole = syllable(leading, vowel, trailing).filter(|c| has(*c));
            if let Some(whole) = whole {
                out.push((whole, range));
            } else if letters(c).is_none() || [Some(leading), Some(vowel), trailing].into_iter().flatten().all(has) {
                out.extend([Some(leading), Some(vowel), trailing].into_iter().flatten().map(|c| (c, range.clone())));
            } else {
                // The font has too little; what is missing is found later.
                out.extend(characters[at..at + count].iter().cloned());
            }
            let end = characters[at + count - 1].1.end;
            out[start..].iter_mut().for_each(|c| c.1.end = end);
        } else {
            out.push((c, range));
        }
        at += count;
    }
    out
}

/// Marks the letters of syllables for their features. Returns whether there
/// are such syllables.
pub(super) fn choose_forms(characters: &Characters, items: &mut [Item]) -> bool {
    let is = |at: usize, kind: fn(char) -> bool| characters.get(at).is_some_and(|c| kind(c.0));
    let mut found = false;
    for at in 0..characters.len() {
        if is(at, is_leading) && is(at + 1, is_vowel) {
            found = true;
            let count = 2 + usize::from(is(at + 2, is_trailing));
            for (item, mask) in items[at..at + count].iter_mut().zip([mask::LJMO, mask::VJMO, mask::TJMO]) {
                item.mask |= mask;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syllables_and_letters() {
        assert_eq!(syllable('\u{1112}', '\u{1161}', Some('\u{11AB}')), Some('한'));
        assert_eq!(syllable('\u{1100}', '\u{1161}', None), Some('가'));
        assert_eq!(syllable('\u{1112}', '\u{1175}', Some('\u{11C2}')), Some('\u{D7A3}'));
        assert_eq!(letters('한'), Some(('\u{1112}', '\u{1161}', Some('\u{11AB}'))));
        assert_eq!(letters('\u{D7A3}'), Some(('\u{1112}', '\u{1175}', Some('\u{11C2}'))));
        assert_eq!(letters('\u{D7A4}'), None);
        // Old letters have no syllables.
        assert_eq!(syllable('\u{1113}', '\u{1161}', None), None);
        assert_eq!(syllable('\u{1100}', '\u{1176}', None), None);
        assert_eq!(syllable('\u{1100}', '\u{1161}', Some('\u{11C3}')), None);
        for c in ('\u{AC00}'..='\u{D7A3}').step_by(97) {
            let (l, v, t) = letters(c).unwrap();
            assert_eq!(syllable(l, v, t), Some(c));
        }
    }
}
