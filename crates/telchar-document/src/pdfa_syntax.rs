//! What PDF/A demands of the bytes of a file, beyond what makes it readable:
//! the header, the ends of lines around keywords, hexadecimal strings, and
//! the limits of PDF/A-2 and PDF/A-3.

use crate::pdfa::Findings;
use crate::reader::Document;
use telchar_file::{SectionKind, XrefEntry};
use telchar_syntax::{IndirectBody, Item, Lexer, ObjectId, Parser, ParserOptions, TokenKind};

const STRUCTURE: &str = "PDF/A file structure";
const LIMITS: &str = "PDF/A limits";

fn is_white(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

/// The length of the EOL marker at the start of data.
fn line_end(data: &[u8]) -> usize {
    match data {
        [b'\r', b'\n', ..] => 2,
        [b'\r' | b'\n', ..] => 1,
        _ => 0,
    }
}

/// The length of the EOL marker at the end of data.
fn line_end_before(data: &[u8]) -> usize {
    match data {
        [.., b'\r', b'\n'] => 2,
        [.., b'\r' | b'\n'] => 1,
        _ => 0,
    }
}

/// Checks the strings, numbers and names in a part of a file or of content.
fn check_tokens(data: &[u8], place: &str, has_limits: bool, found: &mut Findings) {
    let mut lexer = Lexer::new(data);
    while let Ok(Some(token)) = lexer.next_token() {
        check_token(&token.kind, &data[token.start..token.end], place, has_limits, found);
    }
}

fn check_token(kind: &TokenKind<'_>, raw: &[u8], place: &str, has_limits: bool, found: &mut Findings) {
    if matches!(kind, TokenKind::String(_))
        && raw.starts_with(b"<")
        && raw.iter().filter(|b| b.is_ascii_hexdigit()).count() % 2 != 0
    {
        found.at(STRUCTURE, place, "a hexadecimal string has an odd number of digits");
    }
    if !has_limits {
        return;
    }
    let excess = match kind {
        TokenKind::Integer(v) => i32::try_from(*v).is_err().then_some("an integer does not fit into 32 bits"),
        TokenKind::Real(v) => {
            let size = v.abs();
            (size > 3.403e38 || (size != 0.0 && size < 1.175e-38)).then_some("a real number is out of range")
        }
        TokenKind::String(s) => (s.as_bytes().len() > 32767).then_some("a string is longer than 32767 bytes"),
        TokenKind::Name(n) => (n.as_bytes().len() > 127).then_some("a name is longer than 127 bytes"),
        _ => None,
    };
    if let Some(what) = excess {
        found.at(LIMITS, place, what);
    }
}

/// Checks the operands in content.
pub(crate) fn check_content(data: &[u8], place: &str, has_limits: bool, found: &mut Findings) {
    let mut parser = Parser::with_options(data, ParserOptions { max_depth: 64, allow_references: false });
    let mut start = 0;
    let mut searched = crate::inline_image::Searched::default();
    while let Ok(Some(item)) = parser.parse_item() {
        match item {
            Item::Object(_) => check_tokens(&data[start..parser.position()], place, has_limits, found),
            Item::Keyword(b"BI", at) => {
                if crate::inline_image::read(&mut parser, at, true, &mut searched).is_err() {
                    return;
                }
            }
            Item::Keyword(keyword, _) => {
                if crate::content::operator_arity(keyword).is_none() {
                    let name = String::from_utf8_lossy(keyword).into_owned();
                    found.at("PDF/A graphics", place, format!("the operator {name} does not exist"));
                }
            }
        }
        start = parser.position();
    }
}

impl Document<'_> {
    pub(crate) fn pdfa_syntax(&self, part: u8, found: &mut Findings) {
        let file = self.file();
        let (input, header) = (file.input(), file.header());
        if header.base != 0 {
            found.add(STRUCTURE, "the header shall be at the start of the file".into());
        }
        let (major, name) = if part == 4 { (b'2', "2.n") } else { (b'1', "1.n, with n up to 7") };
        let is_version = match input.get(header.base..).unwrap_or_default() {
            [b'%', b'P', b'D', b'F', b'-', m, b'.', n, rest @ ..] => {
                *m == major && n.is_ascii_digit() && (part == 4 || *n <= b'7') && line_end(rest) > 0
            }
            _ => false,
        };
        if !is_version {
            found.add(STRUCTURE, format!("the version in the header shall be {name}"));
        }
        if !header.has_binary_comment {
            let what = "a comment with four bytes above 127 shall follow the header";
            found.add(STRUCTURE, what.into());
        }
        if file.trailer().get_array("ID").is_none_or(<[_]>::is_empty) {
            found.add(STRUCTURE, "the trailer shall have an ID".into());
        }
        if file.trailer().contains_key("Encrypt") {
            found.add(STRUCTURE, "the file shall not be encrypted".into());
        }
        if let Some(at) = input.windows(5).rposition(|w| w == b"%%EOF") {
            let rest = &input[at + 5..];
            if rest.len() != line_end(rest) {
                found.add(STRUCTURE, "there shall be no data after the last %%EOF".into());
            }
        }
        for section in file.sections() {
            if section.kind != SectionKind::Table {
                continue;
            }
            let at = usize::try_from(section.offset).unwrap_or(usize::MAX).saturating_add(header.base);
            let rest = input.get(at..).and_then(|rest| rest.strip_prefix(b"xref")).unwrap_or_default();
            let end = line_end(rest);
            if end == 0 || !rest.get(end).is_some_and(u8::is_ascii_digit) {
                found.add(STRUCTURE, "one EOL marker shall be between xref and the first subsection".into());
            }
        }
        let (mut count, has_limits) = (0usize, part < 4);
        for (&number, entry) in file.xref() {
            match *entry {
                XrefEntry::InUse { offset, generation } => {
                    count += 1;
                    let at = usize::try_from(offset).unwrap_or(usize::MAX).saturating_add(header.base);
                    self.object_syntax(ObjectId { number, generation }, at, has_limits, found);
                }
                XrefEntry::Compressed { .. } => count += 1,
                XrefEntry::Free { .. } | XrefEntry::Null { .. } => {}
            }
        }
        if has_limits && count > 8_388_607 {
            found.add(LIMITS, format!("the file has {count} indirect objects, more than 8388607"));
        }
    }

    fn object_syntax(&self, id: ObjectId, at: usize, has_limits: bool, found: &mut Findings) {
        let input = self.file().input();
        // Other checks report objects that cannot be read.
        let Ok(Some(body)) = self.file().get(id) else { return };
        let place = format!("object {id}");
        let mut spacing = |what: &str| found.at(STRUCTURE, &place, what);
        if line_end_before(&input[..at.min(input.len())]) == 0 {
            spacing("an EOL marker shall be before the object number");
        }
        let mut lexer = Lexer::at(input, at);
        let mut ends = Vec::new();
        for _ in 0..3 {
            let Ok(Some(token)) = lexer.next_token() else { return };
            ends.push((token.start, token.end));
        }
        let [number, generation, keyword] = ends[..] else { return };
        let is_single = |a: usize, b: usize| b == a + 1 && is_white(input[a]);
        if !is_single(number.1, generation.0) || !is_single(generation.1, keyword.0) {
            spacing("one white-space character shall be between the numbers and obj");
        }
        if line_end(&input[keyword.1..]) == 0 {
            spacing("an EOL marker shall follow obj");
        }
        let mut end = None;
        while let Ok(Some(token)) = lexer.next_token() {
            if token.is_keyword(b"stream") {
                end = self.stream_syntax(&body, token.end, &place, found);
                break;
            }
            if token.is_keyword(b"endobj") {
                end = Some(token.start);
                break;
            }
            check_token(&token.kind, &input[token.start..token.end], &place, has_limits, found);
        }
        if let Some(end) = end
            && (line_end_before(&input[..end]) == 0 || line_end(&input[end + b"endobj".len()..]) == 0)
        {
            found.at(STRUCTURE, &place, "EOL markers shall be before and after endobj");
        }
        if let IndirectBody::Stream(stream) = &body
            && stream.dict.has_type("ObjStm")
            && let Ok(data) = self.stream_data(stream)
        {
            check_tokens(&data, &place, has_limits, found);
        }
    }

    /// Checks the keywords around the data of a stream. Returns where
    /// `endobj` begins.
    fn stream_syntax(&self, body: &IndirectBody, at: usize, place: &str, found: &mut Findings) -> Option<usize> {
        let input = self.file().input();
        let stream = body.as_stream()?;
        let start = at + line_end(&input[at..]);
        if !matches!(input[at..start], [.., b'\n']) {
            found.at(STRUCTURE, place, "stream shall be followed by CR and LF, or by LF");
        }
        let end = start.checked_add(stream.data.len())?;
        let rest = input.get(end..)?;
        let gap = line_end(rest);
        if gap == 0 || !rest[gap..].starts_with(b"endstream") {
            let what = "Length shall be the number of bytes before an EOL marker and endstream";
            found.at(STRUCTURE, place, what);
        }
        let mut lexer = Lexer::at(input, end);
        while let Ok(Some(token)) = lexer.next_token() {
            if token.is_keyword(b"endobj") {
                return Some(token.start);
            }
        }
        None
    }
}
