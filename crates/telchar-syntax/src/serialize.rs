//! Object serializer (ISO 32000-2 7.3).
//!
//! Output is canonical and deterministic: names escape every byte outside
//! `!`..`~` plus `#` and delimiters, literal strings escape `\`, `(`, `)`,
//! CR and other control bytes, reals never use exponent notation, and
//! dictionaries keep insertion order. Serialization is iterative.

use crate::chars::is_delimiter;
use crate::error::{Error, ErrorKind, Result};
use crate::object::{IndirectBody, IndirectObject, Name, Object, ObjectId, PdfString, Stream, StringFormat};
use std::io::Write;

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Appends the serialization of `obj` to `out`.
pub fn write_object(out: &mut Vec<u8>, obj: &Object) -> Result<()> {
    enum Work<'o> {
        Obj(&'o Object),
        Key(&'o Name),
        Lit(&'static [u8]),
    }
    let mut work = vec![Work::Obj(obj)];
    while let Some(item) = work.pop() {
        match item {
            Work::Lit(b) => out.extend_from_slice(b),
            Work::Key(n) => write_name(out, n),
            Work::Obj(o) => match o {
                Object::Null => out.extend_from_slice(b"null"),
                Object::Boolean(true) => out.extend_from_slice(b"true"),
                Object::Boolean(false) => out.extend_from_slice(b"false"),
                Object::Integer(i) => out.extend_from_slice(i.to_string().as_bytes()),
                Object::Real(r) => write_real(out, *r)?,
                Object::String(s) => write_string(out, s),
                Object::Name(n) => write_name(out, n),
                Object::Reference(id) => write_reference(out, *id),
                Object::Array(items) => {
                    out.push(b'[');
                    work.push(Work::Lit(b"]"));
                    for (i, item) in items.iter().enumerate().rev() {
                        work.push(Work::Obj(item));
                        if i > 0 {
                            work.push(Work::Lit(b" "));
                        }
                    }
                }
                Object::Dictionary(d) => {
                    out.extend_from_slice(b"<<");
                    work.push(Work::Lit(b">>"));
                    let entries: Vec<_> = d.iter().collect();
                    for (i, (k, v)) in entries.into_iter().enumerate().rev() {
                        work.push(Work::Obj(v));
                        work.push(Work::Lit(b" "));
                        work.push(Work::Key(k));
                        if i > 0 {
                            work.push(Work::Lit(b" "));
                        }
                    }
                }
            },
        }
    }
    Ok(())
}

/// Serializes `obj` into a new buffer.
pub fn to_vec(obj: &Object) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    write_object(&mut out, obj)?;
    Ok(out)
}

/// Writes `n g R`.
pub fn write_reference(out: &mut Vec<u8>, id: ObjectId) {
    // Writing to a Vec cannot fail.
    let _ = write!(out, "{} {} R", id.number, id.generation);
}

/// Writes a real number in decimal notation (7.3.3: no exponent, no radix).
///
/// A trailing `.0` is kept for integral values so that the value reads back
/// as a real. Fails for NaN and infinities.
pub fn write_real(out: &mut Vec<u8>, r: f64) -> Result<()> {
    if !r.is_finite() {
        return Err(Error::new(ErrorKind::NonFiniteReal, format!("cannot write {r}")));
    }
    let r = if r == 0.0 { 0.0 } else { r }; // normalise -0
    // Rust's `Display` for f64 prints the shortest round-tripping decimal
    // representation and never uses exponent notation.
    let s = r.to_string();
    out.extend_from_slice(s.as_bytes());
    if !s.contains('.') {
        out.extend_from_slice(b".0");
    }
    Ok(())
}

/// Writes a name with `#xx` escapes (7.3.5 rules a-c).
pub fn write_name(out: &mut Vec<u8>, name: &Name) {
    out.push(b'/');
    for &b in name.as_bytes() {
        if (0x21..=0x7E).contains(&b) && b != b'#' && !is_delimiter(b) {
            out.push(b);
        } else {
            out.extend_from_slice(&[b'#', HEX[usize::from(b >> 4)], HEX[usize::from(b & 0xF)]]);
        }
    }
}

/// Writes a string in its preferred format (7.3.4).
pub fn write_string(out: &mut Vec<u8>, s: &PdfString) {
    match s.format() {
        StringFormat::Literal => write_literal_string(out, s.as_bytes()),
        StringFormat::Hexadecimal => write_hex_string(out, s.as_bytes()),
    }
}

/// Writes a literal string (7.3.4.2).
///
/// Parentheses and backslash are always escaped, so balance never matters.
/// CR is escaped because an unescaped CR would read back as LF. Other
/// control bytes use three-digit octal escapes, which are unambiguous even
/// when followed by a digit.
pub fn write_literal_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b'(');
    for &b in bytes {
        match b {
            b'(' | b')' | b'\\' => out.extend_from_slice(&[b'\\', b]),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0C => out.extend_from_slice(b"\\f"),
            0x00..=0x1F | 0x7F => {
                out.extend_from_slice(&[b'\\', b'0' + (b >> 6), b'0' + ((b >> 3) & 7), b'0' + (b & 7)]);
            }
            _ => out.push(b),
        }
    }
    out.push(b')');
}

/// Writes a hexadecimal string (7.3.4.3).
pub fn write_hex_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b'<');
    for &b in bytes {
        out.extend_from_slice(&[HEX[usize::from(b >> 4)], HEX[usize::from(b & 0xF)]]);
    }
    out.push(b'>');
}

/// Writes an indirect object definition (7.3.10), including streams (7.3.8).
///
/// For streams the `Length` entry is set to the data length, `stream` is
/// followed by LF, and an EOL (not counted in `Length`) precedes `endstream`.
pub fn write_indirect_object(out: &mut Vec<u8>, obj: &IndirectObject) -> Result<()> {
    let _ = writeln!(out, "{} {} obj", obj.id.number, obj.id.generation);
    match &obj.body {
        IndirectBody::Object(o) => write_object(out, o)?,
        IndirectBody::Stream(s) => write_stream(out, s)?,
    }
    out.extend_from_slice(b"\nendobj\n");
    Ok(())
}

fn write_stream(out: &mut Vec<u8>, s: &Stream) -> Result<()> {
    let mut dict = s.dict.clone();
    dict.set("Length", s.data.len());
    write_object(out, &Object::Dictionary(dict))?;
    out.extend_from_slice(b"\nstream\n");
    out.extend_from_slice(&s.data);
    out.extend_from_slice(b"\nendstream");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::Dictionary;
    use crate::parser::{parse_indirect_object, parse_object};

    fn ser(o: &Object) -> String {
        String::from_utf8(to_vec(o).unwrap()).unwrap()
    }

    #[test]
    fn scalars() {
        assert_eq!(ser(&Object::Null), "null");
        assert_eq!(ser(&Object::Boolean(true)), "true");
        assert_eq!(ser(&Object::Integer(-98)), "-98");
        assert_eq!(ser(&Object::Real(34.5)), "34.5");
        assert_eq!(ser(&Object::Real(-0.002)), "-0.002");
        assert_eq!(ser(&Object::Real(4.0)), "4.0");
        assert_eq!(ser(&Object::Real(-0.0)), "0.0");
        assert_eq!(ser(&Object::Real(1e21)), "1000000000000000000000.0");
        assert_eq!(ser(&Object::Real(1e-7)), "0.0000001");
    }

    #[test]
    fn non_finite_real_rejected() {
        assert_eq!(to_vec(&Object::Real(f64::NAN)).unwrap_err().kind, ErrorKind::NonFiniteReal);
        assert_eq!(to_vec(&Object::Real(f64::INFINITY)).unwrap_err().kind, ErrorKind::NonFiniteReal);
    }

    #[test]
    fn names() {
        assert_eq!(ser(&Object::name("Type")), "/Type");
        assert_eq!(ser(&Object::Name(Name::new(b"Lime Green".to_vec()).unwrap())), "/Lime#20Green");
        assert_eq!(ser(&Object::Name(Name::new(b"F#()".to_vec()).unwrap())), "/F#23#28#29");
        assert_eq!(ser(&Object::Name(Name::new(vec![0xC3, 0xA9]).unwrap())), "/#C3#A9");
        assert_eq!(ser(&Object::Name(Name::new(Vec::new()).unwrap())), "/");
    }

    #[test]
    fn strings() {
        let s = |b: &[u8]| ser(&Object::String(PdfString::literal(b.to_vec())));
        assert_eq!(s(b"a(b)c\\"), r"(a\(b\)c\\)");
        assert_eq!(s(b"\r\n\t"), r"(\r\n\t)");
        assert_eq!(s(b"\x05\x33"), r"(\0053)");
        assert_eq!(ser(&Object::String(PdfString::hex(vec![0x90, 0x1F, 0xA3]))), "<901FA3>");
        assert_eq!(ser(&Object::String(PdfString::hex(vec![]))), "<>");
    }

    #[test]
    fn containers() {
        let d = Dictionary::new()
            .with("Type", Object::name("Page"))
            .with("Kids", Object::Array(vec![Object::Reference(ObjectId::new(3, 0).unwrap()), Object::Integer(1)]))
            .with("Empty", Object::Array(vec![]))
            .with("Sub", Dictionary::new());
        assert_eq!(ser(&Object::Dictionary(d)), "<</Type /Page /Kids [3 0 R 1] /Empty [] /Sub <<>>>>");
    }

    #[test]
    fn round_trip_all_bytes() {
        let all: Vec<u8> = (0u8..=255).collect();
        for o in [
            Object::String(PdfString::literal(all.clone())),
            Object::String(PdfString::hex(all.clone())),
            Object::Name(Name::new(all[1..].to_vec()).unwrap()),
        ] {
            assert_eq!(parse_object(&to_vec(&o).unwrap()).unwrap(), o);
        }
    }

    #[test]
    fn round_trip_reals() {
        for r in [0.1, -3.62, 123.6, 1.0 / 3.0, 1e-30, 3.4e38, f64::MIN_POSITIVE, 12345678.9] {
            assert_eq!(parse_object(&to_vec(&Object::Real(r)).unwrap()).unwrap(), Object::Real(r));
        }
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let mut o = Object::Integer(1);
        for _ in 0..100_000 {
            o = Object::Array(vec![o]);
        }
        let bytes = to_vec(&o).unwrap();
        assert_eq!(bytes.len(), 200_001);
        // Drop iteratively to avoid recursive Drop overflow.
        let mut cur = o;
        while let Object::Array(mut v) = cur {
            cur = v.pop().unwrap_or(Object::Null);
        }
    }

    #[test]
    fn indirect_stream_round_trip() {
        let obj = IndirectObject {
            id: ObjectId::new(4, 0).unwrap(),
            body: IndirectBody::Stream(Stream::new(Dictionary::new().with("Length", 999), b"0 0 m 10 10 l S".to_vec())),
        };
        let mut out = Vec::new();
        write_indirect_object(&mut out, &obj).unwrap();
        assert!(out.starts_with(b"4 0 obj\n<</Length 15>>\nstream\n"));
        let back = parse_indirect_object(&out, 0).unwrap();
        assert_eq!(back.body.as_stream().unwrap().data, b"0 0 m 10 10 l S");
        assert_eq!(back.body.as_stream().unwrap().dict.get_integer("Length"), Some(15));
    }
}
