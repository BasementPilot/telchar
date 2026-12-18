//! Text strings (ISO 32000-2 7.9.2): PDFDocEncoding (Annex D.3), UTF-16BE
//! and (PDF 2.0) UTF-8, each with byte order mark, plus language escape
//! sequences (7.9.2.2.2).

use crate::error::{Error, ErrorKind, Result};
use crate::object::PdfString;

/// PDFDocEncoding code points for bytes 0x18-0x1F (Table D.3).
const PDFDOC_18: [char; 8] =
    ['\u{02D8}', '\u{02C7}', '\u{02C6}', '\u{02D9}', '\u{02DD}', '\u{02DB}', '\u{02DA}', '\u{02DC}'];
/// PDFDocEncoding code points for bytes 0x80-0xA0 (Table D.3); 0x9F is undefined.
const PDFDOC_80: [Option<char>; 33] = [
    Some('\u{2022}'),
    Some('\u{2020}'),
    Some('\u{2021}'),
    Some('\u{2026}'),
    Some('\u{2014}'),
    Some('\u{2013}'),
    Some('\u{0192}'),
    Some('\u{2044}'),
    Some('\u{2039}'),
    Some('\u{203A}'),
    Some('\u{2212}'),
    Some('\u{2030}'),
    Some('\u{201E}'),
    Some('\u{201C}'),
    Some('\u{201D}'),
    Some('\u{2018}'),
    Some('\u{2019}'),
    Some('\u{201A}'),
    Some('\u{2122}'),
    Some('\u{FB01}'),
    Some('\u{FB02}'),
    Some('\u{0141}'),
    Some('\u{0152}'),
    Some('\u{0160}'),
    Some('\u{0178}'),
    Some('\u{017D}'),
    Some('\u{0131}'),
    Some('\u{0142}'),
    Some('\u{0153}'),
    Some('\u{0161}'),
    Some('\u{017E}'),
    None,
    Some('\u{20AC}'),
];

/// The character for a PDFDocEncoding byte, `None` if undefined (Table D.3).
/// Control codes other than TAB, LF and CR are undefined.
#[must_use]
pub fn pdfdoc_to_char(b: u8) -> Option<char> {
    match b {
        0x09 | 0x0A | 0x0D | 0x20..=0x7E | 0xA1..=0xAC | 0xAE..=0xFF => Some(char::from(b)),
        0x18..=0x1F => Some(PDFDOC_18[usize::from(b - 0x18)]),
        0x80..=0xA0 => PDFDOC_80[usize::from(b - 0x80)],
        _ => None,
    }
}

/// The PDFDocEncoding byte for a character, if it can be encoded.
#[must_use]
pub fn char_to_pdfdoc(c: char) -> Option<u8> {
    match c {
        '\t' | '\n' | '\r' | ' '..='~' | '\u{A1}'..='\u{AC}' | '\u{AE}'..='\u{FF}' => Some(c as u8),
        _ => {
            if let Some(i) = PDFDOC_18.iter().position(|&x| x == c) {
                return Some(0x18 + i as u8);
            }
            PDFDOC_80.iter().position(|&x| x == Some(c)).map(|i| 0x80 + i as u8)
        }
    }
}

/// A decoded text string with any language escapes removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextString {
    /// The text.
    pub text: String,
    /// Language tags from escape sequences, with their character offsets.
    pub languages: Vec<(usize, String)>,
}

fn err(m: &str) -> Error {
    Error::new(ErrorKind::InvalidString, format!("text string (7.9.2): {m}"))
}

/// Decodes a text string (7.9.2.2).
pub fn decode_text_string(bytes: &[u8]) -> Result<TextString> {
    let raw: String = if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        if rest.len() % 2 != 0 {
            return Err(err("UTF-16BE data has an odd length"));
        }
        let units: Vec<u16> = rest.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16(&units).map_err(|_| err("invalid UTF-16BE (unpaired surrogate)"))?
    } else if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8(rest.to_vec()).map_err(|_| err("invalid UTF-8"))?
    } else {
        bytes
            .iter()
            .map(|&b| pdfdoc_to_char(b).ok_or_else(|| err(&format!("byte 0x{b:02X} is undefined in PDFDocEncoding"))))
            .collect::<Result<String>>()?
    };
    // Language escapes: ESC ll [cc] ESC (only meaningful in Unicode strings,
    // but ESC is undefined in PDFDocEncoding anyway).
    let mut text = String::with_capacity(raw.len());
    let mut languages = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1B}' {
            let tag: String = chars.by_ref().take_while(|&x| x != '\u{1B}').collect();
            if !(tag.len() == 2 || tag.len() == 4) || !tag.is_ascii() {
                return Err(err("malformed language escape sequence (7.9.2.2.2)"));
            }
            languages.push((text.chars().count(), tag));
        } else {
            text.push(c);
        }
    }
    Ok(TextString { text, languages })
}

/// Decodes a text string that a person will read. Unlike with
/// [`decode_text_string`], what is damaged becomes U+FFFD, and language escape
/// sequences are left out.
///
/// ```
/// assert_eq!(telchar_syntax::read_text_string(b"Title\0"), "Title\u{FFFD}");
/// ```
#[must_use]
pub fn read_text_string(bytes: &[u8]) -> String {
    if let Ok(decoded) = decode_text_string(bytes) {
        return decoded.text;
    }
    let raw: String = if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units = rest.chunks(2).map(|c| c.try_into().map_or(0xFFFD, u16::from_be_bytes));
        char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    } else if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else {
        bytes.iter().map(|&b| pdfdoc_to_char(b).unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    };
    // Only complete escape sequences are known to be no text.
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw.as_str();
    while let Some((before, after)) = rest.split_once('\u{1B}') {
        text.push_str(before);
        rest = match after.split_once('\u{1B}') {
            Some((tag, behind)) if matches!(tag.len(), 2 | 4) && tag.is_ascii() => behind,
            _ => {
                text.push(char::REPLACEMENT_CHARACTER);
                after
            }
        };
    }
    text.push_str(rest);
    text
}

/// Encodes `text` as a text string: PDFDocEncoding when every character is
/// representable (and the result does not start with a byte order mark),
/// otherwise UTF-16BE with BOM.
#[must_use]
pub fn encode_text_string(text: &str) -> PdfString {
    let pdfdoc: Option<Vec<u8>> = text.chars().map(char_to_pdfdoc).collect();
    match pdfdoc {
        Some(bytes) if !bytes.starts_with(&[0xFE, 0xFF]) && !bytes.starts_with(&[0xEF, 0xBB, 0xBF]) => {
            PdfString::literal(bytes)
        }
        _ => {
            let mut bytes = vec![0xFE, 0xFF];
            for u in text.encode_utf16() {
                bytes.extend_from_slice(&u.to_be_bytes());
            }
            PdfString::hex(bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_text_can_still_be_read() {
        let cases: [(&[u8], &str); 9] = [
            (b"plain", "plain"),
            (b"a\x00b", "a\u{FFFD}b"),
            (b"\xFE\xFF\x00a\x00", "a\u{FFFD}"),
            (b"\xFE\xFF\xD8\x00\x00a", "\u{FFFD}a"),
            (b"\xEF\xBB\xBFa\xFFb", "a\u{FFFD}b"),
            // The first escape sequence is complete, and the second is not.
            (b"\xFE\xFF\x00\x1B\x00d\x00e\x00\x1B\x00a\x00\x1B\x00b", "a\u{FFFD}b"),
            (b"\xEF\xBB\xBF\x1Ba", "\u{FFFD}a"),
            (b"\xEF\xBB\xBF\x1B\xC3\xA4\x1Bx", "\u{FFFD}\u{E4}\u{FFFD}x"),
            (b"", ""),
        ];
        for (bytes, text) in cases {
            assert_eq!(read_text_string(bytes), text, "{bytes:?}");
        }
    }

    #[test]
    fn spec_example_utf16() {
        // 7.9.2.2 Example 2: the Russian word for "test".
        let bytes = [0xFE, 0xFF, 0x04, 0x42, 0x04, 0x35, 0x04, 0x41, 0x04, 0x42];
        assert_eq!(decode_text_string(&bytes).unwrap().text, "тест");
        assert_eq!(encode_text_string("тест").as_bytes(), bytes);
    }

    #[test]
    fn spec_example_pdfdoc() {
        // 7.9.2.2 Example 1: byte 0x8B is PER MILLE SIGN.
        assert_eq!(decode_text_string(b"text\x8B").unwrap().text, "text\u{2030}");
        assert_eq!(encode_text_string("text\u{2030}").as_bytes(), b"text\x8B");
    }

    #[test]
    fn utf8_with_bom_and_supplementary_characters() {
        let mut b = vec![0xEF, 0xBB, 0xBF];
        b.extend_from_slice("Grüße 😀".as_bytes());
        assert_eq!(decode_text_string(&b).unwrap().text, "Grüße 😀");
        // Supplementary characters need surrogate pairs in UTF-16BE.
        let s = encode_text_string("😀");
        assert_eq!(s.as_bytes(), [0xFE, 0xFF, 0xD8, 0x3D, 0xDE, 0x00]);
        assert_eq!(decode_text_string(s.as_bytes()).unwrap().text, "😀");
    }

    #[test]
    fn pdfdoc_table_round_trip() {
        for b in 0u8..=255 {
            if let Some(c) = pdfdoc_to_char(b) {
                assert_eq!(char_to_pdfdoc(c), Some(b), "0x{b:02X}");
            }
        }
        for undefined in [0x00, 0x08, 0x7F, 0x9F, 0xAD] {
            assert_eq!(pdfdoc_to_char(undefined), None, "0x{undefined:02X}");
        }
        assert_eq!(pdfdoc_to_char(0x18), Some('\u{02D8}'));
        assert_eq!(pdfdoc_to_char(0xA0), Some('€'));
        assert_eq!(char_to_pdfdoc('\u{A0}'), None, "NBSP is not in PDFDocEncoding");
    }

    #[test]
    fn language_escapes() {
        let mut b = vec![0xFE, 0xFF];
        for u in "\u{1B}deDE\u{1B}Hallo \u{1B}en\u{1B}world".encode_utf16() {
            b.extend_from_slice(&u.to_be_bytes());
        }
        let t = decode_text_string(&b).unwrap();
        assert_eq!(t.text, "Hallo world");
        assert_eq!(t.languages, vec![(0, "deDE".to_string()), (6, "en".to_string())]);
    }

    #[test]
    fn errors() {
        assert!(decode_text_string(&[0xFE, 0xFF, 0x00]).is_err(), "odd length");
        assert!(decode_text_string(&[0xFE, 0xFF, 0xD8, 0x00]).is_err(), "unpaired surrogate");
        assert!(decode_text_string(&[0xEF, 0xBB, 0xBF, 0xFF]).is_err(), "invalid UTF-8");
        assert!(decode_text_string(&[0x9F]).is_err(), "undefined PDFDocEncoding byte");
        // A PDFDocEncoded string that would start with a BOM is written as UTF-16BE.
        assert_eq!(encode_text_string("þÿ").as_bytes()[..2], [0xFE, 0xFF]);
        assert_eq!(decode_text_string(encode_text_string("þÿ").as_bytes()).unwrap().text, "þÿ");
    }
}
