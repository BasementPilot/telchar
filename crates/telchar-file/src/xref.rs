//! Cross-reference table (ISO 32000-2 7.5.4).

use telchar_syntax::{Error, ErrorKind, MAX_GENERATION, Result};
use std::collections::BTreeMap;
use std::io::Write;

/// One cross-reference entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XrefEntry {
    /// A free entry (`f`): the next free object number and the generation
    /// number to use when the object number is reused.
    Free {
        /// Object number of the next free object (0 terminates the list).
        next: u64,
        /// Generation number.
        generation: u16,
    },
    /// An in-use entry (`n`).
    InUse {
        /// Byte offset of the object from the `%PDF-` header.
        offset: u64,
        /// Generation number.
        generation: u16,
    },
}

impl XrefEntry {
    /// The entry's generation number.
    #[must_use]
    pub fn generation(&self) -> u16 {
        match self {
            Self::Free { generation, .. } | Self::InUse { generation, .. } => *generation,
        }
    }
}

/// One cross-reference section: object number to entry.
pub type XrefSection = BTreeMap<u32, XrefEntry>;

/// Largest value of the 10-digit offset field.
const MAX_FIELD: u64 = 9_999_999_999;

/// Parses a cross-reference section starting at the `xref` keyword at `pos`.
/// Returns the section and the offset just after the last entry.
pub fn parse_xref_section(input: &[u8], pos: usize) -> Result<(XrefSection, usize)> {
    if !input.get(pos..).is_some_and(|s| s.starts_with(b"xref")) {
        return Err(Error::at(ErrorKind::InvalidXref, pos, "expected 'xref'"));
    }
    let mut p = eol(input, pos + 4).ok_or_else(|| Error::at(ErrorKind::InvalidXref, pos + 4, "EOL after 'xref'"))?;
    let mut section = XrefSection::new();
    loop {
        let q = skip_ws(input, p);
        if input.get(q..).is_some_and(|s| s.starts_with(b"trailer")) {
            if section.is_empty() {
                return Err(Error::at(ErrorKind::InvalidXref, q, "cross-reference section without subsections"));
            }
            return Ok((section, q));
        }
        // Subsection header: two integers separated by a SPACE, then EOL.
        let (first, after_first) = digits(input, p).ok_or_else(|| {
            Error::at(ErrorKind::InvalidXref, p, "expected subsection header or 'trailer' (comments are not permitted)")
        })?;
        if input.get(after_first) != Some(&b' ') {
            return Err(Error::at(ErrorKind::InvalidXref, after_first, "subsection header: SPACE expected"));
        }
        let (count, after_count) = digits(input, after_first + 1)
            .ok_or_else(|| Error::at(ErrorKind::InvalidXref, after_first + 1, "subsection header: entry count"))?;
        p = eol(input, after_count)
            .ok_or_else(|| Error::at(ErrorKind::InvalidXref, after_count, "subsection header: EOL expected"))?;
        for i in 0..count {
            let number = first
                .checked_add(i)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| Error::at(ErrorKind::InvalidXref, p, "object number out of range"))?;
            let entry = parse_entry(input, p)?;
            if section.insert(number, entry).is_some() {
                return Err(Error::at(
                    ErrorKind::InvalidXref,
                    p,
                    format!("object {number} has more than one entry in this section"),
                ));
            }
            p += 20;
        }
    }
}

/// Parses one 20-byte entry `nnnnnnnnnn ggggg n eol`.
fn parse_entry(input: &[u8], p: usize) -> Result<XrefEntry> {
    let e =
        input.get(p..p + 20).ok_or_else(|| Error::at(ErrorKind::InvalidXref, p, "truncated cross-reference entry"))?;
    let bad = || Error::at(ErrorKind::InvalidXref, p, "malformed 20-byte cross-reference entry");
    if !e[..10].iter().all(u8::is_ascii_digit) || e[10] != b' ' || !e[11..16].iter().all(u8::is_ascii_digit) {
        return Err(bad());
    }
    if e[16] != b' ' || !matches!(&e[18..20], b" \r" | b" \n" | b"\r\n") {
        return Err(bad());
    }
    let field = decimal(&e[..10]);
    let generation = u16::try_from(decimal(&e[11..16]))
        .map_err(|_| Error::at(ErrorKind::InvalidXref, p + 11, "generation number exceeds 65535"))?;
    match e[17] {
        b'n' => Ok(XrefEntry::InUse { offset: field, generation }),
        b'f' => Ok(XrefEntry::Free { next: field, generation }),
        _ => Err(bad()),
    }
}

fn decimal(digits: &[u8]) -> u64 {
    digits.iter().fold(0u64, |acc, d| acc * 10 + u64::from(d - b'0'))
}

fn digits(input: &[u8], p: usize) -> Option<(u64, usize)> {
    let len = input.get(p..)?.iter().take_while(|b| b.is_ascii_digit()).count();
    if len == 0 || len > 10 {
        return None;
    }
    Some((decimal(&input[p..p + len]), p + len))
}

fn eol(input: &[u8], p: usize) -> Option<usize> {
    match (input.get(p), input.get(p + 1)) {
        (Some(b'\r'), Some(b'\n')) => Some(p + 2),
        (Some(b'\r' | b'\n'), _) => Some(p + 1),
        _ => None,
    }
}

fn skip_ws(input: &[u8], mut p: usize) -> usize {
    while input.get(p).copied().is_some_and(telchar_syntax::chars::is_whitespace) {
        p += 1;
    }
    p
}

/// Writes a cross-reference section; contiguous object numbers form one subsection.
pub fn write_xref_section(out: &mut Vec<u8>, section: &XrefSection) -> Result<()> {
    out.extend_from_slice(b"xref\n");
    let numbers: Vec<u32> = section.keys().copied().collect();
    let mut i = 0;
    while i < numbers.len() {
        let start = numbers[i];
        let mut j = i + 1;
        while j < numbers.len() && numbers[j] == numbers[j - 1] + 1 {
            j += 1;
        }
        let _ = writeln!(out, "{} {}", start, j - i);
        for n in &numbers[i..j] {
            let entry = section.get(n).copied().unwrap_or(XrefEntry::Free { next: 0, generation: MAX_GENERATION });
            let (field, generation, kind) = match entry {
                XrefEntry::InUse { offset, generation } => (offset, generation, 'n'),
                XrefEntry::Free { next, generation } => (next, generation, 'f'),
            };
            if field > MAX_FIELD {
                return Err(Error::new(ErrorKind::InvalidXref, "offset does not fit 10 digits"));
            }
            // Exactly 20 bytes: SP LF is one of the permitted 2-byte EOLs.
            let _ = writeln!(out, "{field:010} {generation:05} {kind} ");
        }
        i = j;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section_of(text: &str) -> XrefSection {
        parse_xref_section(text.as_bytes(), 0).unwrap().0
    }

    /// 7.5.4 Example 2 (entries use CR LF).
    #[test]
    fn example_2() {
        let text = "xref\r\n0 6\r\n0000000003 65535 f\r\n0000000017 00000 n\r\n0000000081 00000 n\r\n\
                    0000000000 00007 f\r\n0000000331 00000 n\r\n0000000409 00000 n\r\ntrailer";
        let s = section_of(text);
        assert_eq!(s.len(), 6);
        assert_eq!(s[&0], XrefEntry::Free { next: 3, generation: 65535 });
        assert_eq!(s[&1], XrefEntry::InUse { offset: 17, generation: 0 });
        assert_eq!(s[&3], XrefEntry::Free { next: 0, generation: 7 });
        assert_eq!(s[&5], XrefEntry::InUse { offset: 409, generation: 0 });
    }

    /// 7.5.4 Example 3: four subsections.
    #[test]
    fn example_3() {
        let text = "xref\n0 1\n0000000000 65535 f \n3 1\n0000025325 00000 n \n23 2\n0000025518 00002 n \n\
                    0000025635 00000 n \n30 1\n0000025777 00000 n \ntrailer";
        let s = section_of(text);
        assert_eq!(s.keys().copied().collect::<Vec<_>>(), vec![0, 3, 23, 24, 30]);
        assert_eq!(s[&23], XrefEntry::InUse { offset: 25518, generation: 2 });
    }

    #[test]
    fn eol_variants() {
        for eol in [" \r", " \n", "\r\n"] {
            let text = format!("xref\n0 1\n0000000000 65535 f{eol}trailer");
            assert_eq!(section_of(&text).len(), 1);
        }
    }

    #[test]
    fn malformed() {
        let cases = [
            "xref\n0 1\n000000000 65535 f \ntrailer",       // 9 digits
            "xref\n0 1\n0000000000 65535 x \ntrailer",      // bad keyword
            "xref\n0 1\n0000000000 65535 f\n\ntrailer",     // LF LF is not a permitted EOL
            "xref\n0 1\n0000000000 99999 f \ntrailer",      // generation too large
            "xref\n0 2\n0000000000 65535 f \ntrailer",      // truncated
            "xref\n0  1\n0000000000 65535 f \ntrailer",     // two spaces
            "xref\n% c\n0 1\n0000000000 65535 f \ntrailer", // comment
            "xref\ntrailer",                                // no subsection
            "xrefx\n0 1\n0000000000 65535 f \ntrailer",
            "xref\n0 1\n0000000000 65535 f \n0 1\n0000000000 65535 f \ntrailer", // duplicate
        ];
        for c in cases {
            assert_eq!(parse_xref_section(c.as_bytes(), 0).unwrap_err().kind, ErrorKind::InvalidXref, "{c:?}");
        }
    }

    #[test]
    fn write_groups_subsections() {
        let mut s = XrefSection::new();
        s.insert(0, XrefEntry::Free { next: 0, generation: 65535 });
        s.insert(3, XrefEntry::InUse { offset: 25325, generation: 0 });
        s.insert(23, XrefEntry::InUse { offset: 25518, generation: 2 });
        s.insert(24, XrefEntry::InUse { offset: 25635, generation: 0 });
        let mut out = Vec::new();
        write_xref_section(&mut out, &s).unwrap();
        let text = String::from_utf8(out.clone()).unwrap();
        assert_eq!(
            text,
            "xref\n0 1\n0000000000 65535 f \n3 1\n0000025325 00000 n \n23 2\n0000025518 00002 n \n0000025635 00000 n \n"
        );
        out.extend_from_slice(b"trailer");
        assert_eq!(parse_xref_section(&out, 0).unwrap().0, s);
    }
}
