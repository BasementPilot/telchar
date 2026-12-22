//! Element strings of GS1 (GS1 General Specifications): application
//! identifiers with values, also as addresses on the web (GS1 Digital Link).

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

/// Identification keys that can begin a GS1 Digital Link, each with the
/// qualifiers that may follow it in the path, in their order, and with those
/// that may follow instead of them.
const KEYS: [(&str, &[&str], &[&str]); 16] = [
    ("01", &["22", "10", "21"], &["235"]),
    ("8006", &["22", "10", "21"], &[]),
    ("8013", &[], &[]),
    ("8010", &["8011"], &[]),
    ("414", &["254"], &["7040"]),
    ("415", &["8020"], &[]),
    ("417", &["7040"], &[]),
    ("8017", &["8019"], &[]),
    ("8018", &["8019"], &[]),
    ("00", &[], &[]),
    ("253", &[], &[]),
    ("255", &[], &[]),
    ("401", &[], &[]),
    ("402", &[], &[]),
    ("8003", &[], &[]),
    ("8004", &["7040"], &[]),
];

/// A GS1 Digital Link: an address on the web with GS1 element strings, for
/// a QR code that phones open and that tills read. `domain` is the start,
/// such as `https://id.gs1.org` or the producer's own. The first element
/// shall be an identification key such as a GTIN (01); its qualifiers
/// (for a GTIN: 22, 10, 21) follow in the path, in their order, and other
/// elements are attributes in the query.
///
/// ```
/// let link = telchar_barcodes::gs1_digital_link(
///     "https://example.com",
///     &[("01", "09506000134352"), ("17", "261231"), ("10", "AB/1")],
/// )?;
/// assert_eq!(link, "https://example.com/01/09506000134352/10/AB%2F1?17=261231");
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
pub fn gs1_digital_link(domain: &str, elements: &[(&str, &str)]) -> Result<String> {
    // The values are checked as those of other codes.
    items(elements)?;
    let start = domain.trim_end_matches('/');
    let host = start.strip_prefix("https://").or_else(|| start.strip_prefix("http://")).unwrap_or_default();
    if host.is_empty() || host.contains(['?', '#']) || !host.is_ascii() || host.contains(char::is_whitespace) {
        return Err(invalid("the domain of a GS1 Digital Link shall be an address with http:// or https://"));
    }
    let (key, value) = elements[0];
    let Some(&(_, usual, others)) = KEYS.iter().find(|(k, ..)| *k == key) else {
        return Err(invalid(format!("({key}) is no identification key that can begin a GS1 Digital Link")));
    };
    let has_usual = elements.iter().any(|(identifier, _)| usual.contains(identifier));
    let qualifiers = if has_usual { usual } else { others };
    let mut path = format!("{start}/{key}/{}", escaped(value));
    let mut query = Vec::new();
    let mut last = None;
    for &(identifier, value) in &elements[1..] {
        if elements.iter().filter(|(other, _)| *other == identifier).count() > 1 {
            return Err(invalid(format!("({identifier}) is given twice")));
        }
        if KEYS.iter().any(|(k, ..)| *k == identifier) {
            return Err(invalid(format!("a GS1 Digital Link has one identification key, not also ({identifier})")));
        }
        match qualifiers.iter().position(|q| *q == identifier) {
            Some(at) => last = last.max(Some(at)),
            None => query.push(format!("{identifier}={}", escaped(value))),
        }
    }
    // The qualifiers in their order, whichever order they were given in.
    for qualifier in qualifiers.iter().take(last.map_or(0, |at| at + 1)) {
        if let Some((_, value)) = elements.iter().find(|(identifier, _)| identifier == qualifier) {
            path += &format!("/{qualifier}/{}", escaped(value));
        }
    }
    if !query.is_empty() {
        path += &format!("?{}", query.join("&"));
    }
    Ok(path)
}

/// Characters other than letters, digits and `-._~` as %XX (RFC 3986 2.3).
fn escaped(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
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

    #[test]
    fn digital_links() {
        let gtin = ("01", "09506000134352");
        let link = |elements: &[(&str, &str)]| gs1_digital_link("https://id.gs1.org/", elements);
        // Qualifiers in their order; attributes as given.
        let found = link(&[gtin, ("21", "12345"), ("3103", "000189"), ("10", "ABC/1"), ("17", "261231")]).unwrap();
        assert_eq!(found, "https://id.gs1.org/01/09506000134352/10/ABC%2F1/21/12345?3103=000189&17=261231");
        assert_eq!(link(&[gtin]).unwrap(), "https://id.gs1.org/01/09506000134352");
        assert_eq!(
            link(&[("414", "9520123456788"), ("254", "32a%b")]).unwrap(),
            "https://id.gs1.org/414/9520123456788/254/32a%25b"
        );
        assert_eq!(link(&[("00", "106141412345678908")]).unwrap(), "https://id.gs1.org/00/106141412345678908");
        // Qualifiers that take the place of others, and those of other keys.
        for (elements, path) in [
            (&[gtin, ("235", "A1")][..], "01/09506000134352/235/A1"),
            (&[gtin, ("235", "A1"), ("10", "B")], "01/09506000134352/10/B?235=A1"),
            (&[("414", "9520123456788"), ("7040", "1ABC")], "414/9520123456788/7040/1ABC"),
            (&[("417", "9520123456788"), ("7040", "1ABC")], "417/9520123456788/7040/1ABC"),
            (&[("8004", "9520614141234567"), ("7040", "1ABC")], "8004/9520614141234567/7040/1ABC"),
            (&[("415", "9520123456788"), ("8020", "AB123")], "415/9520123456788/8020/AB123"),
        ] {
            assert_eq!(link(elements).unwrap(), format!("https://id.gs1.org/{path}"));
        }
        for (wrong, message) in [
            (link(&[("10", "ABC"), gtin]), "identification key"),
            (link(&[gtin, ("00", "106141412345678908")]), "one identification key"),
            (link(&[gtin, ("10", "A"), ("10", "B")]), "twice"),
            (link(&[("01", "09506000134353")]), "check digit"),
            (link(&[]), "application identifier"),
            (gs1_digital_link("id.gs1.org", &[gtin]), "http"),
            (gs1_digital_link("https://", &[gtin]), "http"),
            (gs1_digital_link("https://a b", &[gtin]), "http"),
        ] {
            let error = wrong.unwrap_err().to_string();
            assert!(error.contains(message), "{error} / {message}");
        }
    }
}
