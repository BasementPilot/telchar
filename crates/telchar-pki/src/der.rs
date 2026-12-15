//! Reading and writing the Distinguished Encoding Rules (ITU-T X.690).

use crate::{Error, Result};

pub(crate) const BOOLEAN: u8 = 0x01;
pub(crate) const INTEGER: u8 = 0x02;
pub(crate) const BIT_STRING: u8 = 0x03;
pub(crate) const OCTET_STRING: u8 = 0x04;
pub(crate) const OID: u8 = 0x06;
pub(crate) const ENUMERATED: u8 = 0x0a;
pub(crate) const UTC_TIME: u8 = 0x17;
pub(crate) const GENERALIZED_TIME: u8 = 0x18;
pub(crate) const SEQUENCE: u8 = 0x30;
pub(crate) const SET: u8 = 0x31;

/// Context-specific primitive tag `[n] IMPLICIT`.
pub(crate) const fn implicit(number: u8) -> u8 {
    0x80 | number
}

/// Context-specific constructed tag `[n]`.
pub(crate) const fn context(number: u8) -> u8 {
    0xa0 | number
}

fn malformed(message: &str) -> Error {
    Error::Malformed(message.into())
}

/// One encoded value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Value<'a> {
    pub(crate) tag: u8,
    pub(crate) content: &'a [u8],
    /// Tag, length and content.
    pub(crate) encoded: &'a [u8],
}

/// Reads consecutive values.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    pub(crate) fn rest(&self) -> &'a [u8] {
        self.rest
    }

    pub(crate) fn peek(&self) -> Option<u8> {
        self.rest.first().copied()
    }

    pub(crate) fn next(&mut self) -> Result<Value<'a>> {
        let end = || malformed("unexpected end of DER data");
        let [tag, first, rest @ ..] = self.rest else { return Err(end()) };
        if tag & 0x1f == 0x1f {
            return Err(Error::Unsupported("ASN.1 tag numbers above 30".into()));
        }
        let (length, rest) = match *first {
            short @ 0..0x80 => (usize::from(short), rest),
            0x80 => return Err(Error::Unsupported("indefinite lengths are not allowed in DER".into())),
            long => {
                let count = usize::from(long & 0x7f);
                let bytes = rest.get(..count).ok_or_else(end)?;
                if count > 4 {
                    return Err(malformed("DER length is too large"));
                }
                (bytes.iter().fold(0, |acc, &b| acc << 8 | usize::from(b)), &rest[count..])
            }
        };
        let content = rest.get(..length).ok_or_else(end)?;
        let size = self.rest.len() - rest.len() + length;
        let encoded = &self.rest[..size];
        self.rest = &self.rest[size..];
        Ok(Value { tag: *tag, content, encoded })
    }

    pub(crate) fn expect(&mut self, tag: u8) -> Result<Value<'a>> {
        let value = self.next()?;
        if value.tag == tag {
            Ok(value)
        } else {
            Err(Error::Malformed(format!("expected ASN.1 tag {tag:#04x}, found {:#04x}", value.tag)))
        }
    }

    /// The next value if it has this tag.
    pub(crate) fn optional(&mut self, tag: u8) -> Result<Option<Value<'a>>> {
        if self.peek() == Some(tag) { self.next().map(Some) } else { Ok(None) }
    }

    /// The contents of the next value, a SEQUENCE.
    pub(crate) fn sequence(&mut self) -> Result<Reader<'a>> {
        Ok(self.expect(SEQUENCE)?.reader())
    }

    pub(crate) fn oid(&mut self) -> Result<String> {
        self.expect(OID)?.oid()
    }

    pub(crate) fn octets(&mut self) -> Result<&'a [u8]> {
        Ok(self.expect(OCTET_STRING)?.content)
    }

    /// The bytes of an INTEGER.
    pub(crate) fn integer(&mut self) -> Result<&'a [u8]> {
        let content = self.expect(INTEGER)?.content;
        if content.is_empty() { Err(malformed("empty INTEGER")) } else { Ok(content) }
    }

    /// The bytes of an INTEGER that is not negative.
    pub(crate) fn unsigned(&mut self) -> Result<&'a [u8]> {
        let content = self.integer()?;
        if content[0] & 0x80 != 0 { Err(malformed("INTEGER is negative")) } else { Ok(content) }
    }

    /// A small number that is not negative.
    pub(crate) fn small(&mut self) -> Result<u64> {
        let content = self.unsigned()?;
        if content.len() > 8 {
            return Err(malformed("INTEGER is too large"));
        }
        Ok(content.iter().fold(0, |acc, &b| acc << 8 | u64::from(b)))
    }

    pub(crate) fn finish(&self) -> Result<()> {
        if self.is_empty() { Ok(()) } else { Err(malformed("unexpected data after an ASN.1 value")) }
    }

    /// All remaining values.
    pub(crate) fn values(mut self) -> Result<Vec<Value<'a>>> {
        let mut out = Vec::new();
        while !self.is_empty() {
            out.push(self.next()?);
        }
        Ok(out)
    }
}

impl<'a> Value<'a> {
    /// Reads the content of a constructed value.
    pub(crate) fn reader(&self) -> Reader<'a> {
        Reader::new(self.content)
    }

    /// An object identifier in dotted notation.
    pub(crate) fn oid(&self) -> Result<String> {
        let bad = || malformed("invalid OBJECT IDENTIFIER");
        if self.tag != OID || self.content.last().is_none_or(|b| b & 0x80 != 0) {
            return Err(bad());
        }
        let (mut out, mut value) = (String::new(), 0u64);
        for byte in self.content {
            value = value.checked_mul(128).ok_or_else(bad)? | u64::from(byte & 0x7f);
            if byte & 0x80 != 0 {
                continue;
            }
            if out.is_empty() {
                let first = (value / 40).min(2);
                out = format!("{first}.{}", value - 40 * first);
            } else {
                out.push_str(&format!(".{value}"));
            }
            value = 0;
        }
        Ok(out)
    }

    /// The bytes of a BIT STRING with a whole number of bytes.
    pub(crate) fn bit_string(&self) -> Result<&'a [u8]> {
        match (self.tag, self.content) {
            (BIT_STRING, [0, bytes @ ..]) => Ok(bytes),
            _ => Err(malformed("expected a BIT STRING of whole bytes")),
        }
    }

    pub(crate) fn boolean(&self) -> Result<bool> {
        match (self.tag, self.content) {
            (BOOLEAN, [byte]) => Ok(*byte != 0),
            _ => Err(malformed("invalid BOOLEAN")),
        }
    }
}

/// Parses exactly one value.
pub(crate) fn single(bytes: &[u8]) -> Result<Value<'_>> {
    let mut reader = Reader::new(bytes);
    let value = reader.next()?;
    reader.finish()?;
    Ok(value)
}

/// Reads the content of exactly one SEQUENCE.
pub(crate) fn open(bytes: &[u8]) -> Result<Reader<'_>> {
    let mut reader = Reader::new(bytes);
    let content = reader.sequence()?;
    reader.finish()?;
    Ok(content)
}

/// Encodes a value from the parts of its content.
pub(crate) fn encode(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let length: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = vec![tag];
    if length < 0x80 {
        out.push(length as u8);
    } else {
        let bytes = length.to_be_bytes();
        let start = bytes.iter().position(|&b| b != 0).unwrap_or(0);
        out.push(0x80 | (bytes.len() - start) as u8);
        out.extend_from_slice(&bytes[start..]);
    }
    out.extend(parts.iter().copied().flatten());
    out
}

pub(crate) fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    encode(SEQUENCE, parts)
}

/// A SET OF, whose elements DER sorts (X.690 11.6).
pub(crate) fn set_of(tag: u8, mut elements: Vec<Vec<u8>>) -> Vec<u8> {
    elements.sort();
    encode(tag, &elements.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

pub(crate) fn octets(bytes: &[u8]) -> Vec<u8> {
    encode(OCTET_STRING, &[bytes])
}

/// An INTEGER from a big-endian number that is not negative.
pub(crate) fn unsigned(bytes: &[u8]) -> Vec<u8> {
    let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
    let bytes = &bytes[start..];
    if bytes.first().is_none_or(|b| b & 0x80 != 0) {
        encode(INTEGER, &[&[0], bytes])
    } else {
        encode(INTEGER, &[bytes])
    }
}

pub(crate) fn small(number: u64) -> Vec<u8> {
    unsigned(&number.to_be_bytes())
}

/// Encodes an identifier in dotted notation. All callers pass constants or
/// identifiers that were read from DER.
pub(crate) fn oid(dotted: &str) -> Vec<u8> {
    let mut arcs = dotted.split('.').map(|arc| arc.parse::<u64>().unwrap_or(0));
    let first = arcs.next().unwrap_or(0) * 40 + arcs.next().unwrap_or(0);
    let mut content = Vec::new();
    for arc in std::iter::once(first).chain(arcs) {
        let groups = (64 - arc.leading_zeros()).div_ceil(7).max(1);
        for group in (0..groups).rev() {
            content.push((arc >> (7 * group)) as u8 & 0x7f | if group > 0 { 0x80 } else { 0 });
        }
    }
    encode(OID, &[&content])
}

pub(crate) const NULL: [u8; 2] = [5, 0];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers() {
        for text in ["1.2.840.113549.1.7.2", "2.5.29.15", "0.4.0.1862.1.1", "1.0.32004.1.2", "2.999.3", "1.3.14.3.2.26"]
        {
            let encoded = oid(text);
            assert_eq!(single(&encoded).unwrap().oid().unwrap(), text);
        }
        assert_eq!(oid("1.2.840.113549"), [6, 6, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d]);
        for bad in [&[6, 0][..], &[6, 1, 0x80], &[6, 11, 1, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1]] {
            assert!(single(bad).unwrap().oid().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn lengths() {
        for length in [0usize, 1, 127, 128, 255, 256, 70_000] {
            let encoded = octets(&vec![7; length]);
            let value = single(&encoded).unwrap();
            assert_eq!((value.content.len(), value.encoded.len()), (length, encoded.len()));
            assert!(single(&encoded[..encoded.len() - 1]).is_err());
        }
        for bad in [&[][..], &[4], &[4, 1], &[4, 0x80, 0, 0], &[4, 0x85, 0, 0, 0, 0, 1, 0], &[0x1f, 1, 0], &[4, 0, 0]] {
            assert!(single(bad).is_err(), "{bad:?}");
        }
        assert!(single(&[4, 0x84, 255, 255, 255, 255, 0]).is_err());
    }

    #[test]
    fn integers() {
        assert_eq!(small(0), [2, 1, 0]);
        assert_eq!(small(127), [2, 1, 127]);
        assert_eq!(small(128), [2, 2, 0, 128]);
        assert_eq!(Reader::new(&small(65_537)).small().unwrap(), 65_537);
        assert!(Reader::new(&[2, 1, 0x80]).unsigned().is_err());
        assert!(Reader::new(&[2, 0]).integer().is_err());
        assert!(Reader::new(&[2, 9, 1, 0, 0, 0, 0, 0, 0, 0, 0]).small().is_err());
    }

    #[test]
    fn sets_are_sorted() {
        assert_eq!(set_of(SET, vec![small(3), small(1)]), [0x31, 6, 2, 1, 1, 2, 1, 3]);
    }
}
