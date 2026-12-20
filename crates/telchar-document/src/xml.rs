//! A small XML reader for rich text strings (12.7.4.3), spot colour data
//! (14.11.5), metadata (14.3.2) and SVG images.

use std::collections::BTreeMap;
use telchar_syntax::{Error, ErrorKind, Result};

/// Upper bound on the nesting of elements, against malicious files.
const MAX_DEPTH: usize = 64;

pub(crate) enum Token {
    /// The local name, and the attributes with their local names; or the
    /// names with their prefixes, see [`XmlReader::with_prefixes`].
    Start(String, Vec<(String, String)>),
    End,
    Text(String),
}

/// As much of XML as these need. Document type declarations are errors: entities could make a short text arbitrarily long.
pub(crate) struct XmlReader<'x> {
    /// What is read, and the clause about it, for messages.
    what: &'static str,
    clause: &'static str,
    rest: &'x str,
    open: Vec<&'x str>,
    seen_root: bool,
    /// Whether the element that was opened last ended with its start tag.
    is_empty: bool,
    prefixes: bool,
    /// Whether all characters were checked.
    checked: bool,
    max_depth: usize,
    entities: BTreeMap<String, String>,
    /// How many bytes entities may still add.
    budget: usize,
}

fn bad_xml(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, message)
}

fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

/// A character of XML 1.0 (2.2).
fn is_char(c: char) -> bool {
    !matches!(c, '\u{0}'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}')
}

/// All line ends are line feeds (XML 1.0, 2.11).
fn line_ends(text: &str) -> String {
    if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text.to_owned() }
}

fn unescape(text: &str, entities: &BTreeMap<String, String>, budget: &mut usize) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let (entity, after) = rest[at + 1..].split_once(';').ok_or_else(|| bad_xml("& without ;"))?;
        rest = after;
        if let Some(text) = entities.get(entity) {
            *budget = budget
                .checked_sub(text.len())
                .ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "the entities make the text too long"))?;
            out.push_str(text);
            continue;
        }
        let number = entity.strip_prefix('#').map(|n| match n.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => n.parse(),
        });
        out.push(match (entity, number) {
            ("amp", _) => '&',
            ("lt", _) => '<',
            ("gt", _) => '>',
            ("quot", _) => '"',
            ("apos", _) => '\'',
            // Only XHTML defines it, but it is common.
            ("nbsp", _) => '\u{A0}',
            (_, Some(Ok(code))) => char::from_u32(code)
                .filter(|&c| is_char(c))
                .ok_or_else(|| bad_xml(format!("the character reference {entity}")))?,
            _ => return Err(bad_xml(format!("the entity {entity}"))),
        });
    }
    out.push_str(rest);
    Ok(out)
}

impl<'x> XmlReader<'x> {
    pub(crate) fn new(xml: &'x str, what: &'static str, clause: &'static str) -> Self {
        let rest = xml.trim_start_matches('\u{FEFF}');
        Self {
            what,
            clause,
            rest,
            open: Vec::new(),
            seen_root: false,
            is_empty: false,
            prefixes: false,
            checked: false,
            max_depth: MAX_DEPTH,
            entities: BTreeMap::new(),
            budget: 1 << 22,
        }
    }

    /// Replaces entities by these texts.
    pub(crate) fn with_entities(mut self, entities: BTreeMap<String, String>) -> Self {
        self.entities = entities;
        self
    }

    pub(crate) fn with_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Leaves the prefixes of names in place.
    pub(crate) fn with_prefixes(mut self) -> Self {
        self.prefixes = true;
        self
    }

    fn name_of(&self, name: &str) -> String {
        if self.prefixes { name.to_owned() } else { local(name).to_owned() }
    }

    pub(crate) fn seen_root(&self) -> bool {
        self.seen_root
    }

    /// What has not been read yet.
    pub(crate) fn rest(&self) -> &'x str {
        self.rest
    }

    /// The next part; `None` at the end of the document.
    pub(crate) fn next(&mut self) -> Result<Option<Token>> {
        let valid = if self.checked { Ok(()) } else { self.characters() };
        self.checked = true;
        valid
            .and_then(|()| self.token())
            .map_err(|e| Error::new(e.kind, format!("invalid {}: {} ({})", self.what, e.message, self.clause)))
    }

    fn characters(&self) -> Result<()> {
        match self.rest.chars().find(|&c| !is_char(c)) {
            Some(c) => Err(bad_xml(format!("the character U+{:04X}", u32::from(c)))),
            None => Ok(()),
        }
    }

    fn until(&mut self, end: &str) -> Result<&'x str> {
        let (inside, rest) = self.rest.split_once(end).ok_or_else(|| bad_xml(format!("{end} is missing")))?;
        self.rest = rest;
        Ok(inside)
    }

    fn name(&mut self) -> Result<&'x str> {
        let end = self.rest.find(|c: char| c.is_whitespace() || "/>=<\"'&".contains(c)).unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        if name.is_empty() {
            return Err(bad_xml("a name is missing"));
        }
        self.rest = rest;
        Ok(name)
    }

    fn token(&mut self) -> Result<Option<Token>> {
        if std::mem::take(&mut self.is_empty) {
            self.open.pop();
            return Ok(Some(Token::End));
        }
        loop {
            if self.rest.is_empty() {
                return if self.open.is_empty() { Ok(None) } else { Err(bad_xml("an element is not closed")) };
            }
            let Some(rest) = self.rest.strip_prefix('<') else {
                let end = self.rest.find('<').unwrap_or(self.rest.len());
                let (text, rest) = self.rest.split_at(end);
                self.rest = rest;
                if self.open.is_empty() {
                    if text.trim().is_empty() {
                        continue;
                    }
                    return Err(bad_xml("text outside of the root element"));
                }
                return Ok(Some(Token::Text(unescape(&line_ends(text), &self.entities, &mut self.budget)?)));
            };
            if let Some(rest) = rest.strip_prefix('?') {
                self.rest = rest;
                self.until("?>")?;
            } else if let Some(rest) = rest.strip_prefix("!--") {
                self.rest = rest;
                self.until("-->")?;
            } else if let Some(rest) = rest.strip_prefix("![CDATA[")
                && !self.open.is_empty()
            {
                self.rest = rest;
                return Ok(Some(Token::Text(line_ends(self.until("]]>")?))));
            } else if rest.starts_with('!') {
                return Err(bad_xml("a declaration that is not allowed"));
            } else if let Some(rest) = rest.strip_prefix('/') {
                self.rest = rest;
                let name = self.name()?;
                if self.open.pop() != Some(name) || !self.until(">")?.trim().is_empty() {
                    return Err(bad_xml(format!("the end tag {name}")));
                }
                return Ok(Some(Token::End));
            } else {
                self.rest = rest;
                return self.start_tag().map(Some);
            }
        }
    }

    fn start_tag(&mut self) -> Result<Token> {
        if self.open.is_empty() && std::mem::replace(&mut self.seen_root, true) {
            return Err(bad_xml("more than one root element"));
        }
        if self.open.len() >= self.max_depth {
            return Err(Error::new(ErrorKind::LimitExceeded, "the elements are nested too deeply"));
        }
        let name = self.name()?;
        let mut attributes: Vec<(String, String)> = Vec::new();
        let mut keys = Vec::new();
        loop {
            self.rest = self.rest.trim_start();
            if let Some(rest) = self.rest.strip_prefix('>') {
                self.rest = rest;
                self.open.push(name);
                break;
            }
            if let Some(rest) = self.rest.strip_prefix("/>") {
                self.rest = rest;
                self.open.push(name);
                self.is_empty = true;
                break;
            }
            let key = self.name()?;
            let value = self.rest.trim_start().strip_prefix('=').map(str::trim_start);
            let value = value.ok_or_else(|| bad_xml(format!("the attribute {key} has no value")))?;
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
            let quote = quote.ok_or_else(|| bad_xml(format!("the value of {key} has no quotation marks")))?;
            self.rest = &value[1..];
            let value = self.until(if quote == '"' { "\"" } else { "'" })?;
            if value.contains('<') {
                return Err(bad_xml(format!("the value of {key} contains <")));
            }
            if keys.contains(&key) {
                return Err(bad_xml(format!("the attribute {key} occurs twice")));
            }
            keys.push(key);
            // White space becomes a space, unless it is a character reference
            // (XML 1.0, 3.3.3).
            let value = line_ends(value).replace(['\t', '\n'], " ");
            attributes.push((self.name_of(key), unescape(&value, &self.entities, &mut self.budget)?));
        }
        Ok(Token::Start(self.name_of(name), attributes))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn read(xml: &str) -> Result<Vec<String>> {
        let mut reader = XmlReader::new(xml, "test", "0");
        let mut out = Vec::new();
        while let Some(token) = reader.next()? {
            match token {
                Token::Start(name, attributes) => {
                    out.push(name);
                    out.extend(attributes.into_iter().map(|(k, v)| format!("{k}={v}")));
                }
                Token::Text(text) => out.push(text),
                Token::End => {}
            }
        }
        Ok(out)
    }

    /// XML 1.0, 2.11 and 3.3.3.
    #[test]
    fn line_ends_and_white_space() {
        let found = read("<a b='1\t2\r\n3&#xA;4&#13;'>x\r\ny\rz&#xD;<![CDATA[\r\n&]]>\u{85}</a>").unwrap();
        assert_eq!(found, ["a", "b=1 2 3\n4\r", "x\ny\nz\r", "\n&", "\u{85}"]);
    }

    #[test]
    fn not_well_formed() {
        for xml in [
            "<a>\u{F}</a>",
            "<a b='\u{0}'/>",
            "<a><!-- \u{1} --></a>",
            "<a>&#0;</a>",
            "<a>&#xFFFF;</a>",
            "<a b='1' b='2'/>",
            "<a>",
            "<a></b>",
            "<!DOCTYPE a><a/>",
            "<a/><b/>",
        ] {
            assert!(read(xml).is_err(), "{xml:?}");
        }
        assert_eq!(read("<a x:b='1' y:b='2'/>").unwrap(), ["a", "b=1", "b=2"]);
    }
}
