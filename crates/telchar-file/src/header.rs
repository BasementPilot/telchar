//! File header (ISO 32000-2 7.5.2).

use std::fmt;
use telchar_syntax::{Error, ErrorKind, Result};

/// A PDF version `major.minor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// 1 or 2.
    pub major: u8,
    /// 0 to 9.
    pub minor: u8,
}

impl Version {
    /// PDF 1.7 (ISO 32000-1).
    pub const PDF_1_7: Self = Self { major: 1, minor: 7 };
    /// PDF 2.0 (ISO 32000-2).
    pub const PDF_2_0: Self = Self { major: 2, minor: 0 };

    /// Parses `1.n` or `2.n` (as used in the header and the catalog `Version` name).
    pub fn parse(text: &[u8]) -> Result<Self> {
        match text {
            [major @ (b'1' | b'2'), b'.', minor @ b'0'..=b'9'] => Ok(Self { major: major - b'0', minor: minor - b'0' }),
            _ => Err(Error::new(
                ErrorKind::InvalidHeader,
                format!("invalid PDF version '{}'", String::from_utf8_lossy(text)),
            )),
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The located file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Offset of the `%` of `%PDF-` in the input. All file offsets are
    /// relative to this position (7.5.2).
    pub base: usize,
    /// Version from the header.
    pub version: Version,
    /// Offset just after the header's EOL marker.
    pub end: usize,
    /// Whether the next line is a comment with at least four bytes >= 128 (7.5.2).
    pub has_binary_comment: bool,
}

/// Finds and parses the header. Arbitrary bytes may precede `%PDF-`.
pub fn parse_header(input: &[u8]) -> Result<Header> {
    let base = find(input, b"%PDF-").ok_or_else(|| Error::new(ErrorKind::InvalidHeader, "no '%PDF-' header found"))?;
    let version_start = base + 5;
    let version_bytes = input
        .get(version_start..version_start + 3)
        .ok_or_else(|| Error::at(ErrorKind::InvalidHeader, base, "truncated header"))?;
    let version = Version::parse(version_bytes).map_err(|e| e.with_offset(base))?;
    // "followed by a single EOL marker"
    let after = version_start + 3;
    let end = match (input.get(after), input.get(after + 1)) {
        (Some(b'\r'), Some(b'\n')) => after + 2,
        (Some(b'\r' | b'\n'), _) => after + 1,
        _ => {
            return Err(Error::at(ErrorKind::InvalidHeader, after, "header shall be followed by a single EOL marker"));
        }
    };
    let has_binary_comment = binary_comment_at(input, end);
    Ok(Header { base, version, end, has_binary_comment })
}

fn binary_comment_at(input: &[u8], pos: usize) -> bool {
    if input.get(pos) != Some(&b'%') {
        return false;
    }
    let line = input[pos + 1..].iter().take_while(|&&b| b != b'\r' && b != b'\n');
    line.filter(|&&b| b >= 128).count() >= 4
}

/// Writes the header and, when `binary` is set, the binary marker comment.
pub fn write_header(out: &mut Vec<u8>, version: Version, binary: bool) {
    out.extend_from_slice(format!("%PDF-{version}\n").as_bytes());
    if binary {
        // Four bytes >= 128 so transfer tools treat the file as binary (7.5.2).
        out.extend_from_slice(b"%\xE2\xE3\xCF\xD3\n");
    }
}

pub(crate) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub(crate) fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepted_versions() {
        for v in ["1.0", "1.1", "1.2", "1.3", "1.4", "1.5", "1.6", "1.7", "2.0"] {
            let input = format!("%PDF-{v}\n");
            let h = parse_header(input.as_bytes()).unwrap();
            assert_eq!(h.version.to_string(), v);
            assert_eq!(h.base, 0);
        }
    }

    #[test]
    fn leading_garbage_sets_base() {
        let h = parse_header(b"junk\x00\x01%PDF-2.0\r\n%\x80\x81\x82\x83\n").unwrap();
        assert_eq!(h.base, 6);
        assert_eq!(h.end, 16);
        assert!(h.has_binary_comment);
    }

    #[test]
    fn invalid_headers() {
        for bad in
            [&b"%PDF-3.0\n"[..], b"%PDF-1.10\n", b"%PDF-2.0", b"%PDF-2.0 \n", b"%PDF-1.x\n", b"PDF-1.7\n", b"%PDF-"]
        {
            assert_eq!(parse_header(bad).unwrap_err().kind, ErrorKind::InvalidHeader, "{bad:?}");
        }
    }

    #[test]
    fn binary_comment_needs_four_high_bytes() {
        assert!(!parse_header(b"%PDF-2.0\n%\x80\x81\x82\n").unwrap().has_binary_comment);
        assert!(!parse_header(b"%PDF-2.0\n1 0 obj\n").unwrap().has_binary_comment);
        let mut out = Vec::new();
        write_header(&mut out, Version::PDF_2_0, true);
        assert!(parse_header(&out).unwrap().has_binary_comment);
    }
}
