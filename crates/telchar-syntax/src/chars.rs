//! Character classes of ISO 32000-2 7.2.3.

/// White-space characters (Table 1): NUL, HT, LF, FF, CR, SP.
#[must_use]
pub const fn is_whitespace(b: u8) -> bool {
    matches!(b, 0x00 | 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

/// Delimiter characters (Table 2) outside Type 4 PostScript calculator
/// functions: `( ) < > [ ] / %`.
///
/// `{` and `}` are delimiters only inside Type 4 functions (7.10.5); everywhere
/// else they are regular characters.
#[must_use]
pub const fn is_delimiter(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'/' | b'%')
}

/// Regular characters: everything that is neither white-space nor a delimiter,
/// including bytes outside the ASCII range.
#[must_use]
pub const fn is_regular(b: u8) -> bool {
    !is_whitespace(b) && !is_delimiter(b)
}

/// End-of-line characters (CR and LF), 7.2.3.
#[must_use]
pub const fn is_eol(b: u8) -> bool {
    matches!(b, b'\r' | b'\n')
}

/// Value of an ASCII hexadecimal digit.
#[must_use]
pub const fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_1_whitespace() {
        for b in [0u8, 9, 10, 12, 13, 32] {
            assert!(is_whitespace(b), "{b}");
        }
        for b in [8u8, 11, 31, 33, 0xA0] {
            assert!(!is_whitespace(b), "{b}");
        }
    }

    #[test]
    fn table_2_delimiters() {
        for b in *b"()<>[]/%" {
            assert!(is_delimiter(b));
            assert!(!is_regular(b));
        }
        // Curly braces are regular outside Type 4 functions.
        assert!(is_regular(b'{'));
        assert!(is_regular(b'}'));
        assert!(is_regular(0xFF));
        assert!(is_regular(b'#'));
    }

    #[test]
    fn hex_digits() {
        assert_eq!(hex_value(b'0'), Some(0));
        assert_eq!(hex_value(b'a'), Some(10));
        assert_eq!(hex_value(b'F'), Some(15));
        assert_eq!(hex_value(b'g'), None);
    }
}
