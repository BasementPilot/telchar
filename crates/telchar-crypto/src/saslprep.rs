//! SASLprep, the stringprep profile for user names and passwords (RFC 4013,
//! RFC 3454), which ISO 32000-2 7.6.4.3.3 requires for passwords.
//!
//! It uses Unicode 3.2 normalization: characters added later are
//! "unassigned" and not allowed in a new password.

use crate::stringprep_tables::{
    COMBINING_CLASSES, COMPOSITIONS, DECOMPOSITIONS, LEFT_TO_RIGHT, MAPPED_TO_NOTHING, PROHIBITED, RIGHT_TO_LEFT,
    SPACES, UNASSIGNED,
};

/// Why a string is not a valid password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaslprepError {
    /// It contains this prohibited character (2.3).
    Prohibited(char),
    /// It contains this character, which Unicode 3.2 does not define (2.5).
    Unassigned(char),
    /// It mixes writing directions (2.4).
    MixedDirections,
}

impl std::fmt::Display for SaslprepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Prohibited(c) => write!(f, "character U+{:04X} is not allowed", u32::from(*c)),
            Self::Unassigned(c) => write!(f, "character U+{:04X} is not defined in Unicode 3.2", u32::from(*c)),
            Self::MixedDirections => {
                f.write_str("right-to-left text shall begin and end so and contain no left-to-right letters")
            }
        }
    }
}

impl std::error::Error for SaslprepError {}

/// Whether the string is kept or only compared (RFC 3454 section 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Usage {
    /// For a new password: unassigned characters are errors.
    Stored,
    /// For testing a password: unassigned characters are accepted.
    Query,
}

fn contains(ranges: &[(u32, u32)], c: char) -> bool {
    let c = u32::from(c);
    let after = ranges.partition_point(|&(start, _)| start <= c);
    after.checked_sub(1).is_some_and(|i| c <= ranges[i].1)
}

/// Prepares `text`.
pub fn saslprep(text: &str, usage: Usage) -> Result<String, SaslprepError> {
    // 2.1 Mapping.
    let mapped =
        text.chars().filter(|&c| !contains(MAPPED_TO_NOTHING, c)).map(|c| if contains(SPACES, c) { ' ' } else { c });
    // 2.2 Normalization.
    let normalized = nfkc(mapped);
    // 2.3 Prohibited output and 2.5 unassigned code points.
    for &c in &normalized {
        if contains(PROHIBITED, c) {
            return Err(SaslprepError::Prohibited(c));
        }
        if usage == Usage::Stored && contains(UNASSIGNED, c) {
            return Err(SaslprepError::Unassigned(c));
        }
    }
    // 2.4 Bidirectional characters (RFC 3454 section 6).
    let is_right = |c: &char| contains(RIGHT_TO_LEFT, *c);
    if normalized.iter().any(is_right)
        && (normalized.iter().any(|&c| contains(LEFT_TO_RIGHT, c))
            || !normalized.first().is_some_and(is_right)
            || !normalized.last().is_some_and(is_right))
    {
        return Err(SaslprepError::MixedDirections);
    }
    Ok(normalized.into_iter().collect())
}

// Hangul syllables are composed arithmetically (Unicode 3.2, 3.12).
const SYLLABLES: u32 = 0xac00;
const LEADING: u32 = 0x1100;
const VOWEL: u32 = 0x1161;
const TRAILING: u32 = 0x11a7;
const VOWELS: u32 = 21;
const TRAILINGS: u32 = 28;
const SYLLABLE_COUNT: u32 = 19 * VOWELS * TRAILINGS;

fn combining_class(c: char) -> u8 {
    COMBINING_CLASSES.binary_search_by_key(&u32::from(c), |e| e.0).map_or(0, |i| COMBINING_CLASSES[i].1)
}

/// Normalization form KC.
fn nfkc(text: impl Iterator<Item = char>) -> Vec<char> {
    let mut out = Vec::new();
    for c in text {
        let code = u32::from(c);
        if let Some(s) = code.checked_sub(SYLLABLES).filter(|&s| s < SYLLABLE_COUNT) {
            let parts = [
                LEADING + s / (VOWELS * TRAILINGS),
                VOWEL + s % (VOWELS * TRAILINGS) / TRAILINGS,
                TRAILING + s % TRAILINGS,
            ];
            out.extend(parts.iter().filter(|&&p| p != TRAILING).filter_map(|&p| char::from_u32(p)));
        } else if let Ok(i) = DECOMPOSITIONS.binary_search_by_key(&code, |e| e.0) {
            out.extend(DECOMPOSITIONS[i].1.chars());
        } else {
            out.push(c);
        }
    }
    // Canonical order: sort runs of combining characters by class.
    for run in out.chunk_by_mut(|_, b| combining_class(*b) != 0) {
        let start = usize::from(run.first().is_some_and(|&c| combining_class(c) == 0));
        run[start..].sort_by_key(|&c| combining_class(c));
    }
    compose(&out)
}

fn compose(text: &[char]) -> Vec<char> {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    let mut starter: Option<usize> = None;
    // Class of the last character kept after the starter.
    let mut last_class = 0;
    for &c in text {
        let class = combining_class(c);
        if let Some(s) = starter {
            let adjacent = s + 1 == out.len();
            if (adjacent || (last_class != 0 && last_class < class))
                && let Some(composed) = pair(out[s], c)
            {
                out[s] = composed;
                continue;
            }
        }
        if class == 0 {
            starter = Some(out.len());
        }
        last_class = class;
        out.push(c);
    }
    out
}

fn pair(a: char, b: char) -> Option<char> {
    let (a, b) = (u32::from(a), u32::from(b));
    if let (Some(l), Some(v)) = (a.checked_sub(LEADING), b.checked_sub(VOWEL))
        && l < 19
        && v < VOWELS
    {
        return char::from_u32(SYLLABLES + (l * VOWELS + v) * TRAILINGS);
    }
    if let (Some(s), Some(t)) = (a.checked_sub(SYLLABLES), b.checked_sub(TRAILING))
        && s < SYLLABLE_COUNT
        && s.is_multiple_of(TRAILINGS)
        && (1..TRAILINGS).contains(&t)
    {
        return char::from_u32(a + t);
    }
    let i = COMPOSITIONS.binary_search_by_key(&(a, b), |e| (e.0, e.1)).ok()?;
    char::from_u32(COMPOSITIONS[i].2)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4013 section 3.
    #[test]
    fn rfc_4013_examples() {
        let prep = |s| saslprep(s, Usage::Stored);
        assert_eq!(prep("I\u{ad}X").unwrap(), "IX");
        assert_eq!(prep("user").unwrap(), "user");
        assert_eq!(prep("USER").unwrap(), "USER");
        assert_eq!(prep("\u{aa}").unwrap(), "a");
        assert_eq!(prep("\u{2168}").unwrap(), "IX");
        assert_eq!(prep("\u{7}"), Err(SaslprepError::Prohibited('\u{7}')));
        assert_eq!(prep("\u{627}1"), Err(SaslprepError::MixedDirections));
        assert_eq!(prep("").unwrap(), "");
        assert_eq!(prep("a\u{a0}b").unwrap(), "a b");
    }

    #[test]
    fn unassigned_characters() {
        let emoji = "\u{1f600}";
        assert_eq!(saslprep(emoji, Usage::Stored), Err(SaslprepError::Unassigned('\u{1f600}')));
        assert_eq!(saslprep(emoji, Usage::Query).unwrap(), emoji);
    }

    /// Cases computed with Python's stringprep and unicodedata modules.
    #[test]
    fn agrees_with_python() {
        let parse = |s: &str| -> String {
            s.split_whitespace().map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap()).collect()
        };
        let cases = include_str!("../../../tests/fixtures/saslprep.txt");
        let mut count = 0;
        for line in cases.lines() {
            let (input, expected) = line.split_once(';').unwrap();
            let actual = saslprep(&parse(input), Usage::Stored);
            if expected == "!" {
                assert!(actual.is_err(), "{input}");
            } else {
                assert_eq!(actual, Ok(parse(expected)), "{input}");
            }
            count += 1;
        }
        assert_eq!(count, 500);
    }
}
