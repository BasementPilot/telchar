//! Cross-reference table (ISO 32000-2 7.5.4).

use std::collections::BTreeMap;
use std::io::Write;
use telchar_syntax::{Dictionary, Error, ErrorKind, MAX_GENERATION, Object, Result};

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
    /// An in-use entry (`n`, or type 1 in a cross-reference stream).
    InUse {
        /// Byte offset of the object from the `%PDF-` header.
        offset: u64,
        /// Generation number.
        generation: u16,
    },
    /// A compressed object stored in an object stream (type 2, 7.5.8.3).
    /// Its generation number is implicitly 0.
    Compressed {
        /// Object number of the object stream.
        stream: u32,
        /// Index of the object within the object stream.
        index: u32,
    },
    /// An entry of a type other than 0, 1 or 2: a reference to the null
    /// object (7.5.8.3), which still hides entries of older sections.
    Null {
        /// The type value found.
        kind: u64,
    },
}

impl XrefEntry {
    /// The entry's generation number.
    #[must_use]
    pub fn generation(&self) -> u16 {
        match self {
            Self::Free { generation, .. } | Self::InUse { generation, .. } => *generation,
            Self::Compressed { .. } | Self::Null { .. } => 0,
        }
    }

    /// Whether the entry describes an object that exists (types 1 and 2).
    #[must_use]
    pub fn is_in_use(&self) -> bool {
        matches!(self, Self::InUse { .. } | Self::Compressed { .. })
    }
}

/// One cross-reference section: object number to entry.
pub type XrefSection = BTreeMap<u32, XrefEntry>;

/// Maximum number of entries in all cross-reference streams of a file. The
/// entries of a few kilobytes of compressed data could need all memory.
pub(crate) const MAX_STREAM_ENTRIES: usize = 1 << 25;

/// Largest value of the 10-digit offset field.
const MAX_FIELD: u64 = 9_999_999_999;

/// Parses a cross-reference section starting at the `xref` keyword at `pos`.
/// Returns the section and the offset just after the last entry. White-space
/// in other places than the standard says is an error.
pub fn parse_xref_section(input: &[u8], pos: usize) -> Result<(XrefSection, usize)> {
    let mut spaces = None;
    let parsed = read_xref_section(input, pos, &mut spaces)?;
    match spaces {
        None => Ok(parsed),
        Some(at) => Err(Error::at(ErrorKind::InvalidXref, at, "subsection header: white-space that is not permitted")),
    }
}

/// Parses a section in which the lines with the numbers of a subsection can
/// have further spaces, as many programs write one at the end. `spaces` is
/// where the first one is.
pub(crate) fn read_xref_section(input: &[u8], pos: usize, spaces: &mut Option<usize>) -> Result<(XrefSection, usize)> {
    if !input.get(pos..).is_some_and(|s| s.starts_with(b"xref")) {
        return Err(Error::at(ErrorKind::InvalidXref, pos, "expected 'xref'"));
    }
    let mut p = eol(input, pos + 4).ok_or_else(|| Error::at(ErrorKind::InvalidXref, pos + 4, "EOL after 'xref'"))?;
    let mut section = XrefSection::new();
    // The second section of a hybrid-reference file has the subsection `0 0`.
    let mut subsections = false;
    loop {
        let q = skip_ws(input, p);
        if input.get(q..).is_some_and(|s| s.starts_with(b"trailer")) {
            if !subsections {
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
        let mut skip_spaces = |from: usize| {
            let end = skip_blanks(input, from);
            if end > from {
                spaces.get_or_insert(from);
            }
            end
        };
        let count_start = skip_spaces(after_first + 1);
        let (count, after_count) = digits(input, count_start)
            .ok_or_else(|| Error::at(ErrorKind::InvalidXref, count_start, "subsection header: entry count"))?;
        let after_count = skip_spaces(after_count);
        subsections = true;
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

/// Skips spaces and tabs.
fn skip_blanks(input: &[u8], p: usize) -> usize {
    p + input.get(p..).unwrap_or_default().iter().take_while(|b| matches!(b, b' ' | b'\t')).count()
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
                XrefEntry::Compressed { .. } | XrefEntry::Null { .. } => {
                    return Err(Error::new(
                        ErrorKind::InvalidXref,
                        "compressed objects need a cross-reference stream (7.5.8)",
                    ));
                }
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

/// Field widths and subsections of a cross-reference stream (Table 17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XrefStreamLayout {
    /// `W`: byte widths of the three fields.
    pub widths: [usize; 3],
    /// `Index`: (first object number, count) pairs.
    pub index: Vec<(u32, u32)>,
}

impl XrefStreamLayout {
    /// Reads `W`, `Index` and `Size` from a cross-reference stream dictionary.
    pub fn from_dict(dict: &Dictionary) -> Result<Self> {
        let bad = |m: &str| Error::new(ErrorKind::InvalidXref, format!("cross-reference stream: {m}"));
        let direct_int = |o: &Object| -> Result<u64> {
            match o {
                Object::Integer(i) => u64::try_from(*i).map_err(|_| bad("negative value")),
                _ => Err(bad("W, Index and Size shall be direct integers")),
            }
        };
        let w = dict.get_array("W").ok_or_else(|| bad("W is required"))?;
        let [w0, w1, w2] = w else { return Err(bad("W shall have three elements")) };
        let widths = [direct_int(w0)? as usize, direct_int(w1)? as usize, direct_int(w2)? as usize];
        if widths[1] == 0 {
            return Err(bad("the second element of W shall not be zero"));
        }
        if widths.iter().any(|&x| x > 8) {
            return Err(bad("field widths above 8 bytes are not supported"));
        }
        let size = direct_int(dict.get("Size").ok_or_else(|| bad("Size is required"))?)?;
        let index = match dict.get("Index") {
            None => vec![(0, u32::try_from(size).map_err(|_| bad("Size too large"))?)],
            Some(Object::Array(items)) => {
                if items.len() % 2 != 0 {
                    return Err(bad("Index shall contain pairs of integers"));
                }
                let mut out = Vec::new();
                for pair in items.chunks(2) {
                    let first = u32::try_from(direct_int(&pair[0])?).map_err(|_| bad("Index out of range"))?;
                    let count = u32::try_from(direct_int(&pair[1])?).map_err(|_| bad("Index out of range"))?;
                    out.push((first, count));
                }
                // Sorted ascending and not overlapping.
                for w in out.windows(2) {
                    if u64::from(w[0].0) + u64::from(w[0].1) > u64::from(w[1].0) {
                        return Err(bad("Index subsections shall be sorted and shall not overlap"));
                    }
                }
                out
            }
            Some(_) => return Err(bad("Index shall be a direct array")),
        };
        Ok(Self { widths, index })
    }
}

/// Decodes cross-reference stream data (7.5.8.3, Table 18).
pub fn parse_xref_stream_data(data: &[u8], layout: &XrefStreamLayout) -> Result<XrefSection> {
    let entry_len: usize = layout.widths.iter().sum();
    let total: u64 = layout.index.iter().map(|&(_, c)| u64::from(c)).sum();
    if total > MAX_STREAM_ENTRIES as u64 {
        return Err(Error::new(ErrorKind::LimitExceeded, "too many cross-reference entries"));
    }
    let needed = usize::try_from(total)
        .ok()
        .and_then(|t| t.checked_mul(entry_len))
        .ok_or_else(|| Error::new(ErrorKind::InvalidXref, "cross-reference stream too large"))?;
    if data.len() < needed {
        return Err(Error::new(
            ErrorKind::InvalidXref,
            format!("cross-reference stream data has {} bytes, {needed} needed", data.len()),
        ));
    }
    let field = |bytes: &[u8]| bytes.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
    let mut section = XrefSection::new();
    let mut pos = 0usize;
    for &(first, count) in &layout.index {
        for k in 0..count {
            let number =
                first.checked_add(k).ok_or_else(|| Error::new(ErrorKind::InvalidXref, "object number out of range"))?;
            let e = &data[pos..pos + entry_len];
            pos += entry_len;
            let (a, rest) = e.split_at(layout.widths[0]);
            let (b, c) = rest.split_at(layout.widths[1]);
            let kind = if layout.widths[0] == 0 { 1 } else { field(a) };
            let (f2, f3) = (field(b), field(c));
            let generation = |v: u64| {
                u16::try_from(v).map_err(|_| Error::new(ErrorKind::InvalidXref, "generation number exceeds 65535"))
            };
            let entry = match kind {
                0 => XrefEntry::Free { next: f2, generation: generation(f3)? },
                1 => XrefEntry::InUse { offset: f2, generation: generation(f3)? },
                2 => XrefEntry::Compressed {
                    stream: u32::try_from(f2)
                        .map_err(|_| Error::new(ErrorKind::InvalidXref, "object stream number out of range"))?,
                    index: u32::try_from(f3)
                        .map_err(|_| Error::new(ErrorKind::InvalidXref, "object stream index out of range"))?,
                },
                other => XrefEntry::Null { kind: other },
            };
            if section.insert(number, entry).is_some() {
                return Err(Error::new(ErrorKind::InvalidXref, format!("object {number} listed twice")));
            }
        }
    }
    Ok(section)
}

/// Encodes a section as cross-reference stream data. Returns the data, `W`
/// and `Index` (contiguous runs of object numbers).
#[must_use]
pub fn write_xref_stream_data(section: &XrefSection) -> (Vec<u8>, [usize; 3], Vec<(u32, u32)>) {
    let fields = |e: &XrefEntry| -> (u64, u64, u64) {
        match *e {
            XrefEntry::Free { next, generation } => (0, next, u64::from(generation)),
            XrefEntry::InUse { offset, generation } => (1, offset, u64::from(generation)),
            XrefEntry::Compressed { stream, index } => (2, u64::from(stream), u64::from(index)),
            XrefEntry::Null { kind } => (kind, 0, 0),
        }
    };
    let bytes_for = |v: u64| ((64 - v.leading_zeros()) as usize).div_ceil(8).max(1);
    let (mut w0, mut w1, mut w2) = (1usize, 1usize, 0usize);
    for e in section.values() {
        let (a, b, c) = fields(e);
        w0 = w0.max(bytes_for(a));
        w1 = w1.max(bytes_for(b));
        if c > 0 {
            w2 = w2.max(bytes_for(c));
        }
    }
    let mut data = Vec::with_capacity(section.len() * (w0 + w1 + w2));
    let mut index: Vec<(u32, u32)> = Vec::new();
    for (&n, e) in section {
        match index.last_mut() {
            Some((first, count)) if *first + *count == n => *count += 1,
            _ => index.push((n, 1)),
        }
        let (a, b, c) = fields(e);
        for (v, w) in [(a, w0), (b, w1), (c, w2)] {
            data.extend_from_slice(&v.to_be_bytes()[8 - w..]);
        }
    }
    (data, [w0, w1, w2], index)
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

    /// Distiller and others write a space at the end of these lines.
    #[test]
    fn spaces_in_subsection_headers() {
        for (text, at) in [
            ("xref\n0 1 \n0000000000 65535 f \ntrailer", 8),
            ("xref\r0 1 \t \r0000000000 65535 f\r\ntrailer", 8),
            ("xref\n0   1\n0000000000 65535 f \ntrailer", 7),
        ] {
            let mut spaces = None;
            let (section, end) = read_xref_section(text.as_bytes(), 0, &mut spaces).unwrap();
            assert_eq!((section.len(), end, spaces), (1, text.len() - 7, Some(at)), "{text:?}");
            assert_eq!(parse_xref_section(text.as_bytes(), 0).unwrap_err().offset, Some(at as u64));
        }
        let mut spaces = None;
        read_xref_section(b"xref\n0 1\n0000000000 65535 f \ntrailer", 0, &mut spaces).unwrap();
        assert_eq!(spaces, None);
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

#[cfg(test)]
mod stream_tests {
    use super::*;

    fn layout(w: [i64; 3], size: i64, index: Option<Vec<i64>>) -> Result<XrefStreamLayout> {
        let mut d =
            Dictionary::new().with("W", Object::Array(w.iter().map(|&x| x.into()).collect())).with("Size", size);
        if let Some(i) = index {
            d.set("Index", Object::Array(i.into_iter().map(Object::from).collect()));
        }
        XrefStreamLayout::from_dict(&d)
    }

    #[test]
    fn table_18_entry_types() {
        let l = layout([1, 2, 1], 4, None).unwrap();
        let data = [0, 0, 0, 255, 1, 0, 17, 0, 2, 0, 9, 3, 7, 0, 0, 0];
        let s = parse_xref_stream_data(&data, &l).unwrap();
        assert_eq!(s[&0], XrefEntry::Free { next: 0, generation: 255 });
        assert_eq!(s[&1], XrefEntry::InUse { offset: 17, generation: 0 });
        assert_eq!(s[&2], XrefEntry::Compressed { stream: 9, index: 3 });
        assert_eq!(s[&3], XrefEntry::Null { kind: 7 });
    }

    #[test]
    fn zero_width_fields_use_defaults() {
        // W [0 2 0]: type defaults to 1, generation to 0.
        let l = layout([0, 2, 0], 2, None).unwrap();
        let s = parse_xref_stream_data(&[0x01, 0x00, 0x00, 0x10], &l).unwrap();
        assert_eq!(s[&0], XrefEntry::InUse { offset: 256, generation: 0 });
        assert_eq!(s[&1], XrefEntry::InUse { offset: 16, generation: 0 });
    }

    #[test]
    fn index_subsections() {
        let l = layout([1, 1, 0], 31, Some(vec![3, 1, 30, 1])).unwrap();
        let s = parse_xref_stream_data(&[1, 9, 1, 50], &l).unwrap();
        assert_eq!(s.keys().copied().collect::<Vec<_>>(), vec![3, 30]);
    }

    #[test]
    fn layout_errors() {
        assert!(layout([1, 0, 1], 1, None).is_err(), "W[1] = 0");
        assert!(layout([1, 9, 1], 1, None).is_err(), "too wide");
        assert!(layout([1, 2, 1], 10, Some(vec![0, 5, 3, 2])).is_err(), "overlap");
        assert!(layout([1, 2, 1], 10, Some(vec![0, 5, 7])).is_err(), "odd Index");
        let l = layout([1, 2, 1], 3, None).unwrap();
        assert!(parse_xref_stream_data(&[0; 11], &l).is_err(), "short data");
    }

    #[test]
    fn write_read_round_trip() {
        let mut s = XrefSection::new();
        s.insert(0, XrefEntry::Free { next: 0, generation: 65535 });
        s.insert(1, XrefEntry::InUse { offset: 15, generation: 0 });
        s.insert(2, XrefEntry::InUse { offset: 70_000, generation: 0 });
        s.insert(3, XrefEntry::Compressed { stream: 2, index: 0 });
        s.insert(10, XrefEntry::Compressed { stream: 2, index: 300 });
        let (data, w, index) = write_xref_stream_data(&s);
        assert_eq!(w, [1, 3, 2]);
        assert_eq!(index, vec![(0, 4), (10, 1)]);
        let d = Dictionary::new()
            .with("W", Object::Array(w.iter().map(|&x| x.into()).collect()))
            .with("Size", 11)
            .with("Index", Object::Array(index.iter().flat_map(|&(a, b)| [a.into(), b.into()]).collect()));
        let l = XrefStreamLayout::from_dict(&d).unwrap();
        assert_eq!(parse_xref_stream_data(&data, &l).unwrap(), s);
    }
}
