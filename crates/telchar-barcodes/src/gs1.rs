//! Element strings of GS1 (GS1 General Specifications): application
//! identifiers with values.

use crate::invalid;
use telchar_syntax::Result;

/// What a code contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Item {
    Byte(u8),
    /// FNC1, the end of a value whose length is not fixed.
    Separator,
}

/// The length of the value, for identifiers that begin with these digits.
/// No separator follows them.
const FIXED: [(&str, usize); 22] = [
    ("00", 18),
    ("01", 14),
    ("02", 14),
    ("03", 14),
    ("04", 16),
    ("11", 6),
    ("12", 6),
    ("13", 6),
    ("14", 6),
    ("15", 6),
    ("16", 6),
    ("17", 6),
    ("18", 6),
    ("19", 6),
    ("20", 2),
    ("31", 6),
    ("32", 6),
    ("33", 6),
    ("34", 6),
    ("35", 6),
    ("36", 6),
    ("41", 13),
];
/// Longer values do not exist.
const MAX_VALUE: usize = 90;

/// The check digit of the numbers of GS1 (modulo 10).
pub(crate) fn check_digit(digits: &str) -> u8 {
    let sum = |(i, b): (usize, u8)| usize::from(b.wrapping_sub(b'0')) * if i.is_multiple_of(2) { 3 } else { 1 };
    let sum: usize = digits.bytes().rev().enumerate().map(sum).sum();
    b'0' + ((10 - sum % 10) % 10) as u8
}

/// The items after the first FNC1, and the text for people.
pub(crate) fn items(elements: &[(&str, &str)]) -> Result<(Vec<Item>, String)> {
    if elements.is_empty() {
        return Err(invalid("a GS1 code needs an application identifier"));
    }
    let (mut items, mut text) = (Vec::new(), String::new());
    for (i, &(identifier, value)) in elements.iter().enumerate() {
        if !(2..=4).contains(&identifier.len()) || !identifier.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid(format!("the application identifier {identifier:?} shall have 2 to 4 digits")));
        }
        let wrong = |what: String| invalid(format!("the value of ({identifier}) {what}"));
        let is_allowed = |b: u8| b.is_ascii_alphanumeric() || b"!\"%&'()*+,-./:;<=>?_".contains(&b);
        if value.is_empty() || value.len() > MAX_VALUE || !value.bytes().all(is_allowed) {
            return Err(wrong("shall have 1 to 90 characters of the GS1 character set 82".into()));
        }
        let fixed = FIXED.iter().find(|(start, _)| identifier.starts_with(start));
        if let Some(&(start, length)) = fixed {
            if value.len() != length || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(wrong(format!("shall have {length} digits")));
            }
            if matches!(start, "00" | "01" | "02" | "03" | "41") {
                let (number, check) = value.split_at(length - 1);
                let expected = char::from(check_digit(number));
                if !check.starts_with(expected) {
                    return Err(wrong(format!("shall end with the check digit {expected}")));
                }
            }
        }
        items.extend(identifier.bytes().chain(value.bytes()).map(Item::Byte));
        if fixed.is_none() && i + 1 < elements.len() {
            items.push(Item::Separator);
        }
        text += &format!("({identifier}){value}");
    }
    Ok((items, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_strings() {
        let (codes, text) = items(&[("01", "09501101530003"), ("10", "AB-123"), ("17", "261231")]).unwrap();
        assert_eq!(text, "(01)09501101530003(10)AB-123(17)261231");
        // Only a value without a fixed length needs a separator.
        let at: Vec<usize> = (0..codes.len()).filter(|&i| codes[i] == Item::Separator).collect();
        assert_eq!(at, [24]);
        for wrong in [
            ("01", "09501101530004"),
            ("01", "9501101530003"),
            ("1", "1"),
            ("ab", "1"),
            ("10", ""),
            ("10", "Ä"),
            ("10", "a b"),
            ("17", "26123x"),
        ] {
            assert!(items(&[wrong]).is_err(), "{wrong:?}");
        }
        assert!(items(&[]).is_err() && items(&[("10", &"A".repeat(91))]).is_err());
    }
}
