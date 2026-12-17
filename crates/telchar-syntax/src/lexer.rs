//! Tokenizer for PDF syntax (ISO 32000-2 7.2 and 7.3).

use crate::chars::{hex_value, is_delimiter, is_regular, is_whitespace};
use crate::error::{Error, ErrorKind, Result};
use crate::object::{Name, PdfString};

/// The kind of a token.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind<'a> {
    /// An integer (7.3.3).
    Integer(i64),
    /// A real number (7.3.3).
    Real(f64),
    /// A literal or hexadecimal string (7.3.4).
    String(PdfString),
    /// A name (7.3.5).
    Name(Name),
    /// `[`
    ArrayStart,
    /// `]`
    ArrayEnd,
    /// `<<`
    DictStart,
    /// `>>`
    DictEnd,
    /// Any other run of regular characters: `true`, `false`, `null`, `obj`,
    /// `endobj`, `R`, `stream`, content stream operators, and so on.
    Keyword(&'a [u8]),
}

/// A token with its byte range in the input.
#[derive(Debug, Clone, PartialEq)]
pub struct Token<'a> {
    /// The token.
    pub kind: TokenKind<'a>,
    /// Offset of the first byte.
    pub start: usize,
    /// Offset one past the last byte.
    pub end: usize,
}

impl Token<'_> {
    /// Whether this is the keyword `kw`.
    #[must_use]
    pub fn is_keyword(&self, kw: &[u8]) -> bool {
        matches!(self.kind, TokenKind::Keyword(k) if k == kw)
    }
}

/// A PDF tokenizer over a byte slice.
#[derive(Debug, Clone)]
pub struct Lexer<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    /// Creates a lexer positioned at the start of `input`.
    #[must_use]
    pub fn new(input: &'a [u8]) -> Self {
        Self { input, pos: 0 }
    }

    /// Creates a lexer positioned at `pos`.
    #[must_use]
    pub fn at(input: &'a [u8], pos: usize) -> Self {
        Self { input, pos: pos.min(input.len()) }
    }

    /// The whole input.
    #[must_use]
    pub fn input(&self) -> &'a [u8] {
        self.input
    }

    /// Current byte offset.
    #[must_use]
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Moves to byte offset `pos` (clamped to the input length).
    pub fn set_position(&mut self, pos: usize) {
        self.pos = pos.min(self.input.len());
    }

    fn peek_byte(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    /// Skips white-space and comments; comments count as white-space (7.2.4).
    pub fn skip_whitespace(&mut self) {
        while let Some(b) = self.peek_byte() {
            if is_whitespace(b) {
                self.pos += 1;
            } else if b == b'%' {
                while let Some(c) = self.peek_byte() {
                    if c == b'\r' || c == b'\n' {
                        break;
                    }
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    /// Returns the next token, or `None` at end of input.
    pub fn next_token(&mut self) -> Result<Option<Token<'a>>> {
        self.skip_whitespace();
        let start = self.pos;
        let Some(b) = self.peek_byte() else { return Ok(None) };
        let kind = match b {
            b'[' => {
                self.pos += 1;
                TokenKind::ArrayStart
            }
            b']' => {
                self.pos += 1;
                TokenKind::ArrayEnd
            }
            b'(' => TokenKind::String(self.literal_string()?),
            b')' => return Err(Error::at(ErrorKind::InvalidString, start, "unbalanced RIGHT PARENTHESIS")),
            b'<' => {
                if self.input.get(self.pos + 1) == Some(&b'<') {
                    self.pos += 2;
                    TokenKind::DictStart
                } else {
                    TokenKind::String(self.hex_string()?)
                }
            }
            b'>' => {
                if self.input.get(self.pos + 1) == Some(&b'>') {
                    self.pos += 2;
                    TokenKind::DictEnd
                } else {
                    return Err(Error::at(
                        ErrorKind::UnexpectedToken,
                        start,
                        "single '>' outside a hexadecimal string",
                    ));
                }
            }
            b'/' => TokenKind::Name(self.name()?),
            _ => {
                let run = self.regular_run();
                classify_regular(run).map_err(|e| e.with_offset(start))?
            }
        };
        Ok(Some(Token { kind, start, end: self.pos }))
    }

    fn regular_run(&mut self) -> &'a [u8] {
        let start = self.pos;
        while self.peek_byte().is_some_and(is_regular) {
            self.pos += 1;
        }
        &self.input[start..self.pos]
    }

    /// 7.3.4.2 Literal strings.
    fn literal_string(&mut self) -> Result<PdfString> {
        let start = self.pos;
        self.pos += 1; // '('
        let mut out = Vec::new();
        let mut depth = 1usize;
        loop {
            let Some(b) = self.peek_byte() else {
                return Err(Error::at(ErrorKind::InvalidString, start, "unterminated literal string"));
            };
            self.pos += 1;
            match b {
                b'(' => {
                    depth += 1;
                    out.push(b);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(PdfString::literal(out));
                    }
                    out.push(b);
                }
                // An unescaped EOL (CR, LF or CR LF) is read as a single LF.
                b'\r' => {
                    if self.peek_byte() == Some(b'\n') {
                        self.pos += 1;
                    }
                    out.push(b'\n');
                }
                b'\\' => self.escape(&mut out, start)?,
                _ => out.push(b),
            }
        }
    }

    /// Table 3 escape sequences.
    fn escape(&mut self, out: &mut Vec<u8>, string_start: usize) -> Result<()> {
        let Some(c) = self.peek_byte() else {
            return Err(Error::at(ErrorKind::InvalidString, string_start, "unterminated literal string"));
        };
        self.pos += 1;
        match c {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0C),
            b'(' | b')' | b'\\' => out.push(c),
            // Backslash at end of line: both are disregarded (line continuation).
            b'\r' => {
                if self.peek_byte() == Some(b'\n') {
                    self.pos += 1;
                }
            }
            b'\n' => {}
            b'0'..=b'7' => {
                // One to three octal digits; high-order overflow is ignored.
                let mut value = u32::from(c - b'0');
                for _ in 0..2 {
                    match self.peek_byte() {
                        Some(d @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(d - b'0');
                            self.pos += 1;
                        }
                        _ => break,
                    }
                }
                out.push((value & 0xFF) as u8);
            }
            // Any other character: the REVERSE SOLIDUS is ignored.
            other => out.push(other),
        }
        Ok(())
    }

    /// 7.3.4.3 Hexadecimal strings.
    fn hex_string(&mut self) -> Result<PdfString> {
        let start = self.pos;
        self.pos += 1; // '<'
        let mut out = Vec::new();
        let mut high: Option<u8> = None;
        loop {
            let Some(b) = self.peek_byte() else {
                return Err(Error::at(ErrorKind::InvalidString, start, "unterminated hexadecimal string"));
            };
            self.pos += 1;
            if b == b'>' {
                // An odd final digit is followed by an assumed 0.
                if let Some(h) = high {
                    out.push(h << 4);
                }
                return Ok(PdfString::hex(out));
            }
            if is_whitespace(b) {
                continue;
            }
            let Some(v) = hex_value(b) else {
                return Err(Error::at(
                    ErrorKind::InvalidString,
                    self.pos - 1,
                    format!("invalid byte 0x{b:02X} in hexadecimal string"),
                ));
            };
            match high.take() {
                None => high = Some(v),
                Some(h) => out.push((h << 4) | v),
            }
        }
    }

    /// 7.3.5 Name objects.
    fn name(&mut self) -> Result<Name> {
        let start = self.pos;
        self.pos += 1; // '/'
        // Few names contain escapes.
        let rest = self.input.get(self.pos..).unwrap_or_default();
        let length = rest.iter().position(|&b| !is_regular(b)).unwrap_or(rest.len());
        let plain = rest.get(..length).unwrap_or_default();
        if !plain.contains(&b'#') {
            self.pos += length;
            return Name::from_slice(plain).map_err(|e| e.with_offset(start));
        }
        let mut out = Vec::new();
        while let Some(b) = self.peek_byte() {
            if !is_regular(b) {
                break;
            }
            if b == b'#' {
                let hi = self.input.get(self.pos + 1).copied().and_then(hex_value);
                let lo = self.input.get(self.pos + 2).copied().and_then(hex_value);
                let (Some(hi), Some(lo)) = (hi, lo) else {
                    return Err(Error::at(
                        ErrorKind::InvalidName,
                        self.pos,
                        "NUMBER SIGN in a name shall be followed by two hexadecimal digits",
                    ));
                };
                out.push((hi << 4) | lo);
                self.pos += 3;
            } else {
                out.push(b);
                self.pos += 1;
            }
        }
        Name::new(out).map_err(|e| e.with_offset(start))
    }
}

/// Classifies a run of regular characters as a number or keyword.
///
/// Grammar (7.3.3, errata #300/#327, `PDF-Integer.ebnf`, `PDF-Real.ebnf`):
/// `integer = [+|-] digit+` and `real = [+|-] ("." digit+ | digit+ "." digit*)`.
fn classify_regular(run: &[u8]) -> Result<TokenKind<'_>> {
    match number_shape(run) {
        NumberShape::Integer => {
            let text = std::str::from_utf8(run).map_err(|_| Error::new(ErrorKind::InvalidNumber, "non-ASCII"))?;
            text.parse::<i64>()
                .map(TokenKind::Integer)
                .map_err(|_| Error::new(ErrorKind::InvalidNumber, format!("integer {text} out of range")))
        }
        NumberShape::Real => {
            let text = std::str::from_utf8(run).map_err(|_| Error::new(ErrorKind::InvalidNumber, "non-ASCII"))?;
            match text.parse::<f64>() {
                Ok(v) if v.is_finite() => Ok(TokenKind::Real(v)),
                _ => Err(Error::new(ErrorKind::InvalidNumber, format!("real {text} out of range"))),
            }
        }
        NumberShape::NotANumber => Ok(TokenKind::Keyword(run)),
    }
}

enum NumberShape {
    Integer,
    Real,
    NotANumber,
}

fn number_shape(run: &[u8]) -> NumberShape {
    let body = match run.first() {
        Some(b'+' | b'-') => &run[1..],
        _ => run,
    };
    let mut digits_before = 0usize;
    let mut digits_after = 0usize;
    let mut dot = false;
    for &b in body {
        match b {
            b'0'..=b'9' if dot => digits_after += 1,
            b'0'..=b'9' => digits_before += 1,
            b'.' if !dot => dot = true,
            _ => return NumberShape::NotANumber,
        }
    }
    match (dot, digits_before, digits_after) {
        (false, 1.., _) => NumberShape::Integer,
        (true, 1.., _) | (true, 0, 1..) => NumberShape::Real,
        _ => NumberShape::NotANumber,
    }
}

/// Whether `raw` is a valid object number per errata #379 (Figure 1c):
/// a non-zero digit followed by digits, no sign, no leading zero.
#[must_use]
pub fn is_valid_object_number_syntax(raw: &[u8]) -> bool {
    matches!(raw.first(), Some(b'1'..=b'9')) && raw.iter().all(u8::is_ascii_digit)
}

/// Whether `raw` is a valid generation number per errata #379 (Figure 1d):
/// `0`, or an object number.
#[must_use]
pub fn is_valid_generation_number_syntax(raw: &[u8]) -> bool {
    raw == b"0" || is_valid_object_number_syntax(raw)
}

/// Whether a token boundary exists at `pos` (end of input, white-space or delimiter).
#[must_use]
pub fn is_token_boundary(input: &[u8], pos: usize) -> bool {
    input.get(pos).is_none_or(|&b| is_whitespace(b) || is_delimiter(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(input: &[u8]) -> Vec<TokenKind<'_>> {
        let mut lx = Lexer::new(input);
        let mut out = Vec::new();
        while let Some(t) = lx.next_token().unwrap() {
            out.push(t.kind);
        }
        out
    }

    fn string_of(input: &[u8]) -> Vec<u8> {
        match tokens(input).as_slice() {
            [TokenKind::String(s)] => s.as_bytes().to_vec(),
            other => panic!("not a single string: {other:?}"),
        }
    }

    fn name_of(input: &[u8]) -> Vec<u8> {
        match tokens(input).as_slice() {
            [TokenKind::Name(n)] => n.as_bytes().to_vec(),
            other => panic!("not a single name: {other:?}"),
        }
    }

    #[test]
    fn comment_example_7_2_4() {
        let t = tokens(b"abc%comment (/%) blah blah blah\n123");
        assert_eq!(t, vec![TokenKind::Keyword(b"abc"), TokenKind::Integer(123)]);
    }

    #[test]
    fn integers_example_1_with_errata_300() {
        let t = tokens(b"123 43445 +17 -98 0 00987");
        assert_eq!(
            t,
            vec![
                TokenKind::Integer(123),
                TokenKind::Integer(43445),
                TokenKind::Integer(17),
                TokenKind::Integer(-98),
                TokenKind::Integer(0),
                TokenKind::Integer(987),
            ]
        );
    }

    #[test]
    fn reals_example_2_with_errata_300() {
        let t = tokens(b"34.5 -3.62 +123.6 4. -.002 0.0 009.87");
        assert_eq!(
            t,
            vec![
                TokenKind::Real(34.5),
                TokenKind::Real(-3.62),
                TokenKind::Real(123.6),
                TokenKind::Real(4.0),
                TokenKind::Real(-0.002),
                TokenKind::Real(0.0),
                TokenKind::Real(9.87),
            ]
        );
    }

    #[test]
    fn non_decimal_and_exponent_forms_are_not_numbers() {
        // 7.3.3: no radix or exponential notation.
        assert_eq!(tokens(b"16#FFFE"), vec![TokenKind::Keyword(b"16#FFFE")]);
        assert_eq!(tokens(b"6.02E23"), vec![TokenKind::Keyword(b"6.02E23")]);
        assert_eq!(tokens(b"."), vec![TokenKind::Keyword(b".")]);
        assert_eq!(tokens(b"+"), vec![TokenKind::Keyword(b"+")]);
        assert_eq!(tokens(b"1.2.3"), vec![TokenKind::Keyword(b"1.2.3")]);
        assert_eq!(tokens(b"--1"), vec![TokenKind::Keyword(b"--1")]);
    }

    #[test]
    fn integer_overflow_is_an_error() {
        let mut lx = Lexer::new(b"99999999999999999999");
        assert_eq!(lx.next_token().unwrap_err().kind, ErrorKind::InvalidNumber);
    }

    #[test]
    fn literal_strings_example_1() {
        assert_eq!(string_of(b"(This is a string)"), b"This is a string");
        assert_eq!(string_of(b"(Strings can contain newlines\nand such.)"), b"Strings can contain newlines\nand such.");
        assert_eq!(
            string_of(
                b"(Strings can contain balanced parentheses ()\nand special characters ( * ! & } ^ %and so on) .)"
            ),
            b"Strings can contain balanced parentheses ()\nand special characters ( * ! & } ^ %and so on) ."
        );
        assert_eq!(string_of(b"()"), b"");
    }

    #[test]
    fn literal_string_escapes_table_3() {
        assert_eq!(string_of(br"(\n\r\t\b\f\(\)\\)"), b"\n\r\t\x08\x0C()\\");
        // Unknown escape: the backslash is ignored.
        assert_eq!(string_of(br"(\q)"), b"q");
    }

    #[test]
    fn literal_string_line_continuation_example_2() {
        assert_eq!(string_of(b"(These \\\ntwo strings \\\nare the same.)"), b"These two strings are the same.");
        assert_eq!(string_of(b"(a\\\r\nb)"), b"ab");
        assert_eq!(string_of(b"(a\\\rb)"), b"ab");
    }

    #[test]
    fn literal_string_eol_normalisation_example_3() {
        assert_eq!(string_of(b"(x\r\n)"), b"x\n");
        assert_eq!(string_of(b"(x\r)"), b"x\n");
        assert_eq!(string_of(b"(x\n)"), b"x\n");
        assert_eq!(string_of(b"(x\\n)"), b"x\n");
    }

    #[test]
    fn literal_string_octal_examples_4_and_5() {
        assert_eq!(string_of(br"(\245two\307)"), b"\xA5two\xC7");
        assert_eq!(string_of(br"(\0053)"), b"\x053");
        assert_eq!(string_of(br"(\053)"), b"+");
        assert_eq!(string_of(br"(\53)"), b"+");
        assert_eq!(string_of(br"(\5)"), b"\x05");
        // High-order overflow is ignored: \777 = 511 -> 0xFF.
        assert_eq!(string_of(br"(\777)"), b"\xFF");
    }

    #[test]
    fn literal_string_errors() {
        assert_eq!(Lexer::new(b"(abc").next_token().unwrap_err().kind, ErrorKind::InvalidString);
        assert_eq!(Lexer::new(b"(a(b)").next_token().unwrap_err().kind, ErrorKind::InvalidString);
        assert_eq!(Lexer::new(b")").next_token().unwrap_err().kind, ErrorKind::InvalidString);
        assert_eq!(Lexer::new(b"(abc\\").next_token().unwrap_err().kind, ErrorKind::InvalidString);
    }

    #[test]
    fn hex_strings_7_3_4_3() {
        assert_eq!(string_of(b"<4E6F762073686D6F7A206B6120706F702E>"), b"Nov shmoz ka pop.");
        assert_eq!(string_of(b"<901FA3>"), b"\x90\x1F\xA3");
        assert_eq!(string_of(b"<901FA>"), b"\x90\x1F\xA0");
        assert_eq!(string_of(b"<>"), b"");
        assert_eq!(string_of(b"< 9 0\n1f\tA 3 >"), b"\x90\x1F\xA3");
        assert_eq!(Lexer::new(b"<12G4>").next_token().unwrap_err().kind, ErrorKind::InvalidString);
        assert_eq!(Lexer::new(b"<1234").next_token().unwrap_err().kind, ErrorKind::InvalidString);
    }

    #[test]
    fn names_table_4() {
        let cases: &[(&[u8], &[u8])] = &[
            (b"/Name1", b"Name1"),
            (b"/ASomewhatLongerName", b"ASomewhatLongerName"),
            (b"/A;Name_With-Various***Characters?", b"A;Name_With-Various***Characters?"),
            (b"/1.2", b"1.2"),
            (b"/$$", b"$$"),
            (b"/@pattern", b"@pattern"),
            (b"/.notdef", b".notdef"),
            (b"/Lime#20Green", b"Lime Green"),
            (b"/paired#28#29parentheses", b"paired()parentheses"),
            (b"/The_Key_of_F#23_Minor", b"The_Key_of_F#_Minor"),
            (b"/A#42", b"AB"),
            (b"/ALongNameThatDoesNotFitIntoTheShortForm", b"ALongNameThatDoesNotFitIntoTheShortForm"),
            (b"/ALongNameWithAnEscapeThatDoes#4eotFit", b"ALongNameWithAnEscapeThatDoesNotFit"),
        ];
        for (input, expected) in cases {
            assert_eq!(name_of(input), *expected, "{}", String::from_utf8_lossy(input));
        }
    }

    #[test]
    fn empty_name_and_delimited_names() {
        assert_eq!(name_of(b"/"), b"");
        assert_eq!(
            tokens(b"/A/B[/C]"),
            vec![
                TokenKind::Name(Name::from_static("A")),
                TokenKind::Name(Name::from_static("B")),
                TokenKind::ArrayStart,
                TokenKind::Name(Name::from_static("C")),
                TokenKind::ArrayEnd,
            ]
        );
    }

    #[test]
    fn name_errors() {
        assert_eq!(Lexer::new(b"/A#4").next_token().unwrap_err().kind, ErrorKind::InvalidName);
        assert_eq!(Lexer::new(b"/A#G0").next_token().unwrap_err().kind, ErrorKind::InvalidName);
        assert_eq!(Lexer::new(b"/A#00").next_token().unwrap_err().kind, ErrorKind::InvalidName);
        let error = Lexer::new(b"  /A\x01B").next_token().map(|t| t.map(|t| t.start));
        assert_eq!(error.unwrap(), Some(2), "control characters other than null are regular");
    }

    #[test]
    fn dictionary_delimiters_and_curly_braces() {
        assert_eq!(
            tokens(b"<</A{x}>>"),
            vec![TokenKind::DictStart, TokenKind::Name(Name::new(b"A{x}".to_vec()).unwrap()), TokenKind::DictEnd]
        );
        assert_eq!(Lexer::new(b">").next_token().unwrap_err().kind, ErrorKind::UnexpectedToken);
    }

    #[test]
    fn object_number_syntax_errata_379() {
        assert!(is_valid_object_number_syntax(b"1"));
        assert!(is_valid_object_number_syntax(b"120"));
        assert!(!is_valid_object_number_syntax(b"0"));
        assert!(!is_valid_object_number_syntax(b"01"));
        assert!(!is_valid_object_number_syntax(b"+1"));
        assert!(is_valid_generation_number_syntax(b"0"));
        assert!(!is_valid_generation_number_syntax(b"00"));
        assert!(!is_valid_generation_number_syntax(b"-1"));
    }

    #[test]
    fn token_offsets() {
        let mut lx = Lexer::new(b"  /A  12");
        let t = lx.next_token().unwrap().unwrap();
        assert_eq!((t.start, t.end), (2, 4));
        let t = lx.next_token().unwrap().unwrap();
        assert_eq!((t.start, t.end), (6, 8));
        assert!(lx.next_token().unwrap().is_none());
    }
}
