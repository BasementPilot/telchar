//! Object parser (ISO 32000-2 7.3).
//!
//! The parser is iterative: nesting depth is bounded by
//! [`ParserOptions::max_depth`] instead of the call stack.

use crate::chars::is_whitespace;
use crate::error::{Error, ErrorKind, Result};
use crate::lexer::{
    Lexer, Token, TokenKind, is_token_boundary, is_valid_generation_number_syntax, is_valid_object_number_syntax,
};
use crate::object::{Dictionary, IndirectBody, IndirectObject, Name, Object, ObjectId, Stream};
use std::collections::BTreeSet;

/// Parser configuration.
#[derive(Debug, Clone, Copy)]
pub struct ParserOptions {
    /// Maximum nesting depth of arrays and dictionaries.
    pub max_depth: usize,
    /// Whether `n g R` is recognised as an indirect reference. Content
    /// streams forbid references (7.8.2), so content parsing turns this off.
    pub allow_references: bool,
}

impl Default for ParserOptions {
    fn default() -> Self {
        Self { max_depth: 256, allow_references: true }
    }
}

/// An item read in content-stream mode: an operand or an operator keyword.
#[derive(Debug, Clone, PartialEq)]
pub enum Item<'a> {
    /// A direct object (operand).
    Object(Object),
    /// A keyword that is not `true`, `false` or `null` (operator).
    Keyword(&'a [u8], usize),
}

/// Callback used to resolve an indirect stream `Length` (7.3.10 Example 3).
pub type LengthResolver<'r> = dyn FnMut(ObjectId) -> Result<Option<i64>> + 'r;

enum Frame {
    Array(Vec<Object>, usize),
    Dict { dict: Dictionary, key: Option<Name>, seen: BTreeSet<Name>, start: usize },
}

/// PDF object parser.
#[derive(Debug, Clone)]
pub struct Parser<'a> {
    lexer: Lexer<'a>,
    peeked: Vec<Token<'a>>,
    options: ParserOptions,
}

impl<'a> Parser<'a> {
    /// Creates a parser at the start of `input` with default options.
    #[must_use]
    pub fn new(input: &'a [u8]) -> Self {
        Self::with_options(input, ParserOptions::default())
    }

    /// Creates a parser with explicit options.
    #[must_use]
    pub fn with_options(input: &'a [u8], options: ParserOptions) -> Self {
        Self { lexer: Lexer::new(input), peeked: Vec::new(), options }
    }

    /// Creates a parser positioned at `pos`.
    #[must_use]
    pub fn at(input: &'a [u8], pos: usize) -> Self {
        Self { lexer: Lexer::at(input, pos), peeked: Vec::new(), options: ParserOptions::default() }
    }

    /// The current byte offset (start of the next unconsumed token).
    #[must_use]
    pub fn position(&self) -> usize {
        self.peeked.last().map_or_else(|| self.lexer.position(), |t| t.start)
    }

    /// Moves the parser to `pos`, discarding look-ahead.
    pub fn set_position(&mut self, pos: usize) {
        self.peeked.clear();
        self.lexer.set_position(pos);
    }

    /// The input slice.
    #[must_use]
    pub fn input(&self) -> &'a [u8] {
        self.lexer.input()
    }

    /// Reads the next token, honouring look-ahead.
    pub fn next_token(&mut self) -> Result<Option<Token<'a>>> {
        match self.peeked.pop() {
            Some(t) => Ok(Some(t)),
            None => self.lexer.next_token(),
        }
    }

    /// Peeks at the `n`-th (0-based) upcoming token.
    fn peek_nth(&mut self, n: usize) -> Result<Option<&Token<'a>>> {
        // `peeked` is a stack: the next token is last.
        while self.peeked.len() <= n {
            match self.lexer.next_token()? {
                Some(t) => self.peeked.insert(0, t),
                None => return Ok(None),
            }
        }
        let idx = self.peeked.len() - 1 - n;
        Ok(self.peeked.get(idx))
    }

    /// Whether only white-space and comments remain.
    pub fn at_end(&mut self) -> Result<bool> {
        Ok(self.peek_nth(0)?.is_none())
    }

    /// Parses one direct object (or reference).
    pub fn parse_object(&mut self) -> Result<Object> {
        let pos = self.position();
        let Some(tok) = self.next_token()? else {
            return Err(Error::at(ErrorKind::UnexpectedEof, pos, "expected an object"));
        };
        self.parse_from(tok)
    }

    /// Reads an operand or an operator keyword (content-stream mode, 7.8.2).
    /// Returns `None` at end of input.
    pub fn parse_item(&mut self) -> Result<Option<Item<'a>>> {
        let Some(tok) = self.next_token()? else { return Ok(None) };
        if let TokenKind::Keyword(kw) = tok.kind
            && !matches!(kw, b"true" | b"false" | b"null")
        {
            return Ok(Some(Item::Keyword(kw, tok.start)));
        }
        Ok(Some(Item::Object(self.parse_from(tok)?)))
    }

    fn parse_from(&mut self, first: Token<'a>) -> Result<Object> {
        let mut stack: Vec<Frame> = Vec::new();
        let mut next = Some(first);
        loop {
            let tok = match next.take() {
                Some(t) => t,
                None => {
                    let pos = self.position();
                    self.next_token()?.ok_or_else(|| {
                        let start = match stack.last() {
                            Some(Frame::Array(_, s) | Frame::Dict { start: s, .. }) => *s,
                            None => pos,
                        };
                        Error::at(ErrorKind::UnexpectedEof, start, "unterminated array or dictionary")
                    })?
                }
            };
            let start = tok.start;
            let value = match tok.kind {
                TokenKind::ArrayStart | TokenKind::DictStart => {
                    if stack.len() >= self.options.max_depth {
                        return Err(Error::at(ErrorKind::LimitExceeded, start, "maximum nesting depth exceeded"));
                    }
                    if tok.kind == TokenKind::ArrayStart {
                        stack.push(Frame::Array(Vec::new(), start));
                    } else {
                        stack.push(Frame::Dict { dict: Dictionary::new(), key: None, seen: BTreeSet::new(), start });
                    }
                    continue;
                }
                TokenKind::ArrayEnd => match stack.pop() {
                    Some(Frame::Array(items, _)) => Object::Array(items),
                    _ => return Err(Error::at(ErrorKind::UnexpectedToken, start, "unexpected ']'")),
                },
                TokenKind::DictEnd => match stack.pop() {
                    Some(Frame::Dict { dict, key: None, .. }) => Object::Dictionary(dict),
                    Some(Frame::Dict { key: Some(k), .. }) => {
                        return Err(Error::at(
                            ErrorKind::InvalidDictionary,
                            start,
                            format!("dictionary key {k:?} has no value"),
                        ));
                    }
                    _ => return Err(Error::at(ErrorKind::UnexpectedToken, start, "unexpected '>>'")),
                },
                TokenKind::Integer(i) => self.integer_or_reference(i, &tok)?,
                TokenKind::Real(r) => Object::Real(r),
                TokenKind::String(s) => Object::String(s),
                TokenKind::Name(n) => Object::Name(n),
                TokenKind::Keyword(b"true") => Object::Boolean(true),
                TokenKind::Keyword(b"false") => Object::Boolean(false),
                TokenKind::Keyword(b"null") => Object::Null,
                TokenKind::Keyword(kw) => {
                    return Err(Error::at(
                        ErrorKind::UnexpectedToken,
                        start,
                        format!("unexpected keyword '{}'", String::from_utf8_lossy(kw)),
                    ));
                }
            };
            match stack.last_mut() {
                None => return Ok(value),
                Some(Frame::Array(items, _)) => items.push(value),
                Some(Frame::Dict { dict, key, seen, .. }) => match key.take() {
                    None => match value {
                        Object::Name(n) => {
                            if !seen.insert(n.clone()) {
                                return Err(Error::at(
                                    ErrorKind::InvalidDictionary,
                                    start,
                                    format!("duplicate dictionary key {n:?}"),
                                ));
                            }
                            *key = Some(n);
                        }
                        other => {
                            return Err(Error::at(
                                ErrorKind::InvalidDictionary,
                                start,
                                format!("dictionary key shall be a name, found {}", other.type_name()),
                            ));
                        }
                    },
                    Some(k) => dict.append(k, value),
                },
            }
        }
    }

    /// Recognises `n g R` after an integer `n` (7.3.10).
    fn integer_or_reference(&mut self, value: i64, tok: &Token<'a>) -> Result<Object> {
        if !self.options.allow_references {
            return Ok(Object::Integer(value));
        }
        let gen_value = match self.peek_nth(0)? {
            Some(Token { kind: TokenKind::Integer(g), .. }) => *g,
            _ => return Ok(Object::Integer(value)),
        };
        if !self.peek_nth(1)?.is_some_and(|t| t.is_keyword(b"R")) {
            return Ok(Object::Integer(value));
        }
        let gen_tok = self.next_token()?;
        let _r = self.next_token()?;
        let input = self.lexer.input();
        let num_raw = input.get(tok.start..tok.end).unwrap_or_default();
        let gen_raw = gen_tok.as_ref().and_then(|g| input.get(g.start..g.end)).unwrap_or_default();
        let id = object_id_from(value, num_raw, gen_value, gen_raw).map_err(|e| e.with_offset(tok.start))?;
        Ok(Object::Reference(id))
    }

    /// Parses an indirect object definition `n g obj ... endobj` at the
    /// current position (7.3.10), including stream objects (7.3.8).
    ///
    /// `resolve_length` resolves an indirect `Length` entry.
    pub fn parse_indirect_object(&mut self, resolve_length: &mut LengthResolver<'_>) -> Result<IndirectObject> {
        let start = self.position();
        let id = self.parse_object_header()?;
        let object = self.parse_object()?;
        let pos = self.position();
        let Some(tok) = self.next_token()? else {
            return Err(Error::at(ErrorKind::InvalidIndirectObject, pos, "missing endobj"));
        };
        if tok.is_keyword(b"endobj") {
            return Ok(IndirectObject { id, body: IndirectBody::Object(object) });
        }
        if !tok.is_keyword(b"stream") {
            return Err(Error::at(ErrorKind::InvalidIndirectObject, tok.start, "expected endobj or stream"));
        }
        let Object::Dictionary(dict) = object else {
            return Err(Error::at(ErrorKind::InvalidStream, start, "a stream shall begin with a dictionary"));
        };
        let stream = self.parse_stream_body(dict, tok.end, resolve_length)?;
        Ok(IndirectObject { id, body: IndirectBody::Stream(stream) })
    }

    /// Parses `n g obj` and returns the identifier.
    pub fn parse_object_header(&mut self) -> Result<ObjectId> {
        let start = self.position();
        let num = self.next_token()?;
        let gen_tok = self.next_token()?;
        let obj = self.next_token()?;
        match (num, gen_tok, obj) {
            (
                Some(n @ Token { kind: TokenKind::Integer(nv), .. }),
                Some(g @ Token { kind: TokenKind::Integer(gv), .. }),
                Some(o),
            ) if o.is_keyword(b"obj") => {
                let input = self.lexer.input();
                let nraw = input.get(n.start..n.end).unwrap_or_default();
                let graw = input.get(g.start..g.end).unwrap_or_default();
                object_id_from(nv, nraw, gv, graw).map_err(|e| e.with_offset(start))
            }
            _ => Err(Error::at(ErrorKind::InvalidIndirectObject, start, "expected 'n g obj'")),
        }
    }

    fn parse_stream_body(
        &mut self,
        dict: Dictionary,
        keyword_end: usize,
        resolve_length: &mut LengthResolver<'_>,
    ) -> Result<Stream> {
        // Discard any look-ahead: stream data is raw bytes.
        self.peeked.clear();
        let input = self.lexer.input();
        // 7.3.8.1: `stream` shall be followed by CR LF or LF, not CR alone.
        let data_start = match (input.get(keyword_end), input.get(keyword_end + 1)) {
            (Some(b'\r'), Some(b'\n')) => keyword_end + 2,
            (Some(b'\n'), _) => keyword_end + 1,
            (Some(b'\r'), _) => {
                return Err(Error::at(
                    ErrorKind::InvalidStream,
                    keyword_end,
                    "'stream' shall not be followed by CARRIAGE RETURN alone",
                ));
            }
            _ => return Err(Error::at(ErrorKind::InvalidStream, keyword_end, "'stream' shall be followed by EOL")),
        };
        let length = match dict.get("Length") {
            Some(Object::Integer(n)) => Some(*n),
            Some(Object::Reference(id)) => resolve_length(*id)?,
            _ => None,
        };
        let Some(length) = length else {
            return Err(Error::at(ErrorKind::InvalidStream, keyword_end, "stream dictionary has no integer Length"));
        };
        let length = usize::try_from(length)
            .map_err(|_| Error::at(ErrorKind::InvalidStream, keyword_end, "negative stream Length"))?;
        let data_end = data_start
            .checked_add(length)
            .filter(|&e| e <= input.len())
            .ok_or_else(|| Error::at(ErrorKind::InvalidStream, data_start, "stream Length exceeds the input"))?;
        let data = input[data_start..data_end].to_vec();
        // Optional EOL before `endstream`, which is not part of the data.
        let mut p = data_end;
        if input.get(p) == Some(&b'\r') {
            p += 1;
        }
        if input.get(p) == Some(&b'\n') {
            p += 1;
        }
        if !input[p.min(input.len())..].starts_with(b"endstream") || !is_token_boundary(input, p + 9) {
            return Err(Error::at(
                ErrorKind::InvalidStream,
                data_end,
                "stream data not followed by 'endstream' (wrong Length?)",
            ));
        }
        p += 9;
        // 7.3.8.1: only white-space between endstream and endobj.
        while input.get(p).copied().is_some_and(is_whitespace) {
            p += 1;
        }
        if !input[p.min(input.len())..].starts_with(b"endobj") || !is_token_boundary(input, p + 6) {
            return Err(Error::at(ErrorKind::InvalidStream, p, "expected 'endobj' after 'endstream'"));
        }
        self.lexer.set_position(p + 6);
        Ok(Stream::new(dict, data))
    }
}

/// Validates object/generation numbers per errata #379 and 7.5.4.
fn object_id_from(num: i64, num_raw: &[u8], generation: i64, gen_raw: &[u8]) -> Result<ObjectId> {
    if !is_valid_object_number_syntax(num_raw) {
        return Err(Error::new(
            ErrorKind::InvalidObjectNumber,
            format!("invalid object number '{}'", String::from_utf8_lossy(num_raw)),
        ));
    }
    if !is_valid_generation_number_syntax(gen_raw) {
        return Err(Error::new(
            ErrorKind::InvalidObjectNumber,
            format!("invalid generation number '{}'", String::from_utf8_lossy(gen_raw)),
        ));
    }
    let number =
        u32::try_from(num).map_err(|_| Error::new(ErrorKind::InvalidObjectNumber, "object number out of range"))?;
    let generation = u16::try_from(generation)
        .map_err(|_| Error::new(ErrorKind::InvalidObjectNumber, "generation number exceeds 65535"))?;
    ObjectId::new(number, generation)
}

/// Parses exactly one object from `input`; trailing tokens are an error.
pub fn parse_object(input: &[u8]) -> Result<Object> {
    let mut p = Parser::new(input);
    let obj = p.parse_object()?;
    if !p.at_end()? {
        return Err(Error::at(ErrorKind::UnexpectedToken, p.position(), "trailing data after object"));
    }
    Ok(obj)
}

/// Parses one indirect object from `input` at `offset`, with no indirect `Length` resolution.
pub fn parse_indirect_object(input: &[u8], offset: usize) -> Result<IndirectObject> {
    let mut p = Parser::at(input, offset);
    p.parse_indirect_object(&mut |_| Ok(None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::PdfString;

    fn id(n: u32, g: u16) -> ObjectId {
        ObjectId::new(n, g).unwrap()
    }

    #[test]
    #[allow(clippy::approx_constant)] // the value 3.14 is the spec example
    fn array_example_7_3_6() {
        let o = parse_object(b"[549 3.14 false (Ralph) /SomeName]").unwrap();
        assert_eq!(
            o,
            Object::Array(vec![
                Object::Integer(549),
                Object::Real(3.14),
                Object::Boolean(false),
                Object::String(PdfString::literal(b"Ralph".to_vec())),
                Object::name("SomeName"),
            ])
        );
    }

    #[test]
    fn dictionary_example_7_3_7() {
        let src = b"<</Type /Example /Subtype /DictionaryExample /Version 0.01 /IntegerItem 12 \
            /StringItem (a string) /Subdictionary << /Item1 0.4 /Item2 true /LastItem (not !) /VeryLastItem (OK) >> >>";
        let o = parse_object(src).unwrap();
        let d = o.as_dictionary().unwrap();
        assert!(d.has_type("Example"));
        assert_eq!(d.get("Version"), Some(&Object::Real(0.01)));
        assert_eq!(d.get_integer("IntegerItem"), Some(12));
        let sub = d.get_dictionary("Subdictionary").unwrap();
        assert_eq!(sub.get("Item2"), Some(&Object::Boolean(true)));
        assert_eq!(sub.len(), 4);
    }

    #[test]
    fn references() {
        assert_eq!(parse_object(b"12 0 R").unwrap(), Object::Reference(id(12, 0)));
        assert_eq!(
            parse_object(b"[1 0 R 2 3 4 5 0 R]").unwrap(),
            Object::Array(vec![
                Object::Reference(id(1, 0)),
                Object::Integer(2),
                Object::Integer(3),
                Object::Integer(4),
                Object::Reference(id(5, 0)),
            ])
        );
    }

    #[test]
    fn reference_numbers_errata_379() {
        assert_eq!(parse_object(b"01 0 R").unwrap_err().kind, ErrorKind::InvalidObjectNumber);
        assert_eq!(parse_object(b"+1 0 R").unwrap_err().kind, ErrorKind::InvalidObjectNumber);
        assert_eq!(parse_object(b"0 0 R").unwrap_err().kind, ErrorKind::InvalidObjectNumber);
        assert_eq!(parse_object(b"1 00 R").unwrap_err().kind, ErrorKind::InvalidObjectNumber);
        assert_eq!(parse_object(b"1 65536 R").unwrap_err().kind, ErrorKind::InvalidObjectNumber);
        assert_eq!(parse_object(b"1 65535 R").unwrap(), Object::Reference(id(1, 65535)));
        // Without R it is just integers.
        assert!(parse_object(b"[01 0]").is_ok());
    }

    #[test]
    fn null_dictionary_value_is_absent() {
        let o = parse_object(b"<</A null /B 1>>").unwrap();
        let d = o.as_dictionary().unwrap();
        assert!(!d.contains_key("A"));
        assert_eq!(d.len(), 1);
    }

    #[test]
    fn dictionary_errors() {
        assert_eq!(parse_object(b"<</A 1 /A 2>>").unwrap_err().kind, ErrorKind::InvalidDictionary);
        assert_eq!(parse_object(b"<</A>>").unwrap_err().kind, ErrorKind::InvalidDictionary);
        assert_eq!(parse_object(b"<<1 2>>").unwrap_err().kind, ErrorKind::InvalidDictionary);
        assert_eq!(parse_object(b"<</A 1").unwrap_err().kind, ErrorKind::UnexpectedEof);
        assert_eq!(parse_object(b"<</A 1]").unwrap_err().kind, ErrorKind::UnexpectedToken);
        assert_eq!(parse_object(b"[1 2>>").unwrap_err().kind, ErrorKind::UnexpectedToken);
        assert_eq!(parse_object(b"]").unwrap_err().kind, ErrorKind::UnexpectedToken);
        assert_eq!(parse_object(b"").unwrap_err().kind, ErrorKind::UnexpectedEof);
        assert_eq!(parse_object(b"1 2").unwrap_err().kind, ErrorKind::UnexpectedToken);
        assert_eq!(parse_object(b"endobj").unwrap_err().kind, ErrorKind::UnexpectedToken);
    }

    #[test]
    fn nesting_limit() {
        let deep = "[".repeat(300) + &"]".repeat(300);
        assert_eq!(parse_object(deep.as_bytes()).unwrap_err().kind, ErrorKind::LimitExceeded);
        let ok = "[".repeat(200) + &"]".repeat(200);
        assert!(parse_object(ok.as_bytes()).is_ok());
        // Very deep input does not overflow the stack.
        let huge = "[".repeat(1_000_000);
        assert_eq!(parse_object(huge.as_bytes()).unwrap_err().kind, ErrorKind::LimitExceeded);
    }

    #[test]
    fn indirect_object_example_1() {
        let o = parse_indirect_object(b"12 0 obj\n(Brillig)\nendobj", 0).unwrap();
        assert_eq!(o.id, id(12, 0));
        assert_eq!(o.body, IndirectBody::Object(Object::String(PdfString::literal(b"Brillig".to_vec()))));
    }

    #[test]
    fn indirect_object_of_reference_chain() {
        let o = parse_indirect_object(b"3 0 obj 4 0 R endobj", 0).unwrap();
        assert_eq!(o.body, IndirectBody::Object(Object::Reference(id(4, 0))));
    }

    #[test]
    fn indirect_object_errors() {
        assert_eq!(parse_indirect_object(b"12 0 obj (x)", 0).unwrap_err().kind, ErrorKind::InvalidIndirectObject);
        assert_eq!(parse_indirect_object(b"12 0 (x) endobj", 0).unwrap_err().kind, ErrorKind::InvalidIndirectObject);
        assert_eq!(parse_indirect_object(b"012 0 obj 1 endobj", 0).unwrap_err().kind, ErrorKind::InvalidObjectNumber);
        assert_eq!(parse_indirect_object(b"1 0 obj 1 foo", 0).unwrap_err().kind, ErrorKind::InvalidIndirectObject);
    }

    #[test]
    fn stream_object() {
        let src = b"7 0 obj\n<</Length 5>>\nstream\nhello\nendstream\nendobj\n";
        let o = parse_indirect_object(src, 0).unwrap();
        let s = o.body.as_stream().unwrap();
        assert_eq!(s.data, b"hello");
        // CR LF after stream keyword, no EOL before endstream.
        let src = b"7 0 obj <</Length 5>> stream\r\nhelloendstream endobj";
        assert_eq!(parse_indirect_object(src, 0).unwrap().body.as_stream().unwrap().data, b"hello");
    }

    #[test]
    fn stream_with_indirect_length_example_3() {
        let src = b"7 0 obj <</Length 8 0 R>>\nstream\nBT ET\nendstream\nendobj";
        let mut p = Parser::new(src);
        let o = p
            .parse_indirect_object(&mut |rid| {
                assert_eq!(rid, ObjectId::new(8, 0).unwrap());
                Ok(Some(5))
            })
            .unwrap();
        assert_eq!(o.body.as_stream().unwrap().data, b"BT ET");
    }

    #[test]
    fn stream_errors() {
        let cases: &[&[u8]] = &[
            b"7 0 obj <</Length 5>> stream\rhello\nendstream endobj",
            b"7 0 obj <</Length 4>> stream\nhello\nendstream endobj",
            b"7 0 obj <</Length 99>> stream\nhello\nendstream endobj",
            b"7 0 obj <</Length -1>> stream\nhello\nendstream endobj",
            b"7 0 obj <<>> stream\nhello\nendstream endobj",
            b"7 0 obj <</Length 5>> stream hello\nendstream endobj",
            b"7 0 obj <</Length 5>> stream\nhello\nendstream x endobj",
            b"7 0 obj <</Length 5>> stream\nhello\nendstreamendobj",
            b"7 0 obj [1] stream\nhello\nendstream endobj",
        ];
        for c in cases {
            let err = parse_indirect_object(c, 0).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidStream, "{}: {err}", String::from_utf8_lossy(c));
        }
    }

    #[test]
    fn content_mode_items() {
        let mut p =
            Parser::with_options(b"1 0 0 RG /F1 12 Tf 1 0 R", ParserOptions { allow_references: false, max_depth: 8 });
        let mut items = Vec::new();
        while let Some(i) = p.parse_item().unwrap() {
            items.push(i);
        }
        assert_eq!(items.len(), 10);
        assert!(matches!(items[3], Item::Keyword(b"RG", _)));
        assert!(matches!(items[9], Item::Keyword(b"R", _)));
    }

    #[test]
    fn many_keys_take_no_longer() {
        let entries: String = (0..200_000).map(|i| format!("/Key{i} {i} ")).collect();
        let start = std::time::Instant::now();
        let object = parse_object(format!("<<{entries}>>").as_bytes()).unwrap();
        assert_eq!(object.as_dictionary().unwrap().len(), 200_000);
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
        let error = parse_object(format!("<<{entries}/Key5 null>>").as_bytes()).unwrap_err();
        assert!(error.message.contains("duplicate"), "{error}");
    }
}
