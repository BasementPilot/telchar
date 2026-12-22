//! Appearances in XFDF files: PDF objects as XML, in the Base64 encoding
//! (ISO 19444-1, the element `appearance`).

use crate::content::format_number;
use crate::metadata::xml_escape;
use crate::structure::err;
use crate::xfdf::{Element, from_hex, to_hex};
use telchar_file::FdfFile;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result, Stream};

/// Upper bound on the XML of an appearance. Objects that are used several
/// times are repeated.
const MAX_LENGTH: usize = 1 << 26;
/// Upper bound on the nesting, which readers have as well.
const MAX_DEPTH: usize = 60;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn to_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = (0..3).fold(0_u32, |bits, i| (bits << 8) | u32::from(chunk.get(i).copied().unwrap_or(0)));
        for i in 0..4 {
            let digit = (bits >> (18 - 6 * i)) as usize & 63;
            out.push(if i <= chunk.len() { char::from(ALPHABET[digit]) } else { '=' });
        }
    }
    out
}

pub(crate) fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0_u32, 0);
    let mut digits = text.bytes().filter(|b| !b.is_ascii_whitespace());
    for b in digits.by_ref() {
        if b == b'=' {
            break;
        }
        bits = (bits << 6) | ALPHABET.iter().position(|&a| a == b)? as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    digits.all(|b| b == b'=').then_some(out)
}

/// The content of the element `appearance` for the value of `AP`.
pub(crate) fn write_appearance(file: &FdfFile, appearance: &Object) -> Result<String> {
    let mut writer = Writer { file, out: String::new(), open: Vec::new(), depth: 0 };
    writer.object(" KEY=\"AP\"", appearance)?;
    Ok(to_base64(writer.out.as_bytes()))
}

struct Writer<'f> {
    file: &'f FdfFile,
    out: String,
    /// The objects that are being written, to find cycles.
    open: Vec<ObjectId>,
    depth: usize,
}

impl Writer<'_> {
    fn name(name: &Name) -> Result<String> {
        let name = name.as_str().filter(|n| !n.contains(char::is_control));
        name.map(xml_escape).ok_or_else(|| err("a name in an appearance is no text"))
    }

    fn simple(&mut self, tag: &str, key: &str, value: &str) {
        self.out.push_str(&format!("<{tag}{key} VAL=\"{value}\"/>"));
    }

    /// `key` is empty or an attribute.
    fn object(&mut self, key: &str, object: &Object) -> Result<()> {
        if self.out.len() > MAX_LENGTH || self.depth.max(self.open.len()) >= MAX_DEPTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "the appearance is too large for an XFDF file"));
        }
        match object {
            Object::Null => self.out.push_str(&format!("<NULL{key}/>")),
            Object::Boolean(value) => self.simple("BOOL", key, if *value { "true" } else { "false" }),
            Object::Integer(value) => self.simple("INT", key, &value.to_string()),
            Object::Real(value) => self.simple("FIXED", key, &format_number(*value)),
            Object::Name(name) => self.simple("NAME", key, &Self::name(name)?),
            Object::String(string) => match std::str::from_utf8(string.as_bytes()) {
                Ok(text) if text.bytes().all(|b| (b' '..=b'~').contains(&b)) => {
                    self.simple("STRING", key, &xml_escape(text));
                }
                _ => self.simple("STRING", &format!("{key} ENCODING=\"HEX\""), &to_hex(string.as_bytes())),
            },
            Object::Array(items) => {
                self.out.push_str(&format!("<ARRAY{key}>"));
                self.depth += 1;
                items.iter().try_for_each(|item| self.object("", item))?;
                self.depth -= 1;
                self.out.push_str("</ARRAY>");
            }
            Object::Dictionary(dict) => {
                self.out.push_str(&format!("<DICT{key}>"));
                self.entries(dict)?;
                self.out.push_str("</DICT>");
            }
            Object::Reference(id) => {
                if self.open.contains(id) {
                    return Err(err("an appearance contains itself"));
                }
                self.open.push(*id);
                match self.file.get(*id) {
                    None => self.object(key, &Object::Null)?,
                    Some(IndirectBody::Object(object)) => self.object(key, object)?,
                    Some(IndirectBody::Stream(stream)) => self.stream(key, stream)?,
                }
                self.open.pop();
            }
        }
        Ok(())
    }

    fn entries(&mut self, dict: &Dictionary) -> Result<()> {
        self.depth += 1;
        for (key, value) in dict.iter().filter(|(key, _)| **key != "Length") {
            let key = format!(" KEY=\"{}\"", Self::name(key)?);
            self.object(&key, value)?;
        }
        self.depth -= 1;
        Ok(())
    }

    fn stream(&mut self, key: &str, stream: &Stream) -> Result<()> {
        if stream.is_external() {
            return Err(err("the data of an appearance are in another file"));
        }
        if stream.data.len() > MAX_LENGTH / 2 {
            return Err(Error::new(ErrorKind::LimitExceeded, "the appearance is too large for an XFDF file"));
        }
        self.out.push_str(&format!("<STREAM{key}>"));
        self.entries(&stream.dict)?;
        self.simple("INT", " KEY=\"Length\"", &stream.data.len().to_string());
        self.out.push_str("<DATA MODE=\"RAW\" ENCODING=\"HEX\">");
        self.out.push_str(&to_hex(&stream.data));
        self.out.push_str("</DATA></STREAM>");
        Ok(())
    }
}

/// Reads the content of the element `appearance`: the value of `AP`. Its
/// streams become objects of the file.
pub(crate) fn read_appearance(file: &mut FdfFile, text: &str) -> Result<Object> {
    let xml = from_base64(text).ok_or_else(|| err("an appearance in an XFDF file shall have the encoding Base64"))?;
    let xml = String::from_utf8(xml).map_err(|_| err("an appearance in an XFDF file shall be UTF-8"))?;
    let root = Element::parse(&xml, "an appearance in an XFDF file")?;
    match read_object(file, root)? {
        Object::Dictionary(dict) if dict.contains_key("N") => Ok(dict.into()),
        _ => Err(err("an appearance shall be a dictionary with the entry N (Table 170)")),
    }
}

fn read_object(file: &mut FdfFile, mut element: Element) -> Result<Object> {
    let tag = element.name.to_ascii_uppercase();
    let value = element.attributes.remove("VAL");
    // Definitions that are used in several places, for example.
    if let Some(other) = element.attributes.keys().find(|k| !["KEY", "ENCODING"].contains(&k.as_str())) {
        return Err(Error::unsupported("12.5.5", format!("the attribute {other} in appearances of XFDF files")));
    }
    let bad = || err(format!("an appearance in an XFDF file has an invalid {tag}"));
    let value_of = || value.clone().ok_or_else(bad);
    Ok(match tag.as_str() {
        "NULL" => Object::Null,
        "BOOL" => match value_of()?.to_ascii_lowercase().as_str() {
            "true" | "1" => true.into(),
            "false" | "0" => false.into(),
            _ => return Err(bad()),
        },
        "INT" => Object::Integer(value_of()?.trim().parse().map_err(|_| bad())?),
        "FIXED" => {
            let number: f64 = value_of()?.trim().parse().map_err(|_| bad())?;
            if !number.is_finite() {
                return Err(bad());
            }
            Object::Real(number)
        }
        "NAME" => Object::Name(Name::new(value_of()?.into_bytes())?),
        "STRING" => match element.attributes.get("ENCODING").map(String::as_str) {
            None | Some("ASCII") => PdfString::literal(value_of()?.into_bytes()).into(),
            Some("HEX") => PdfString::hex(from_hex(&value_of()?).ok_or_else(bad)?).into(),
            Some(_) => return Err(bad()),
        },
        "ARRAY" => {
            let items = element.children.into_iter().map(|child| read_object(file, child));
            Object::Array(items.collect::<Result<_>>()?)
        }
        "DICT" => read_entries(file, element.children)?.into(),
        "STREAM" => {
            let is_data = |c: &Element| c.name.eq_ignore_ascii_case("DATA");
            let at = element.children.iter().position(is_data).ok_or_else(bad)?;
            let data = element.children.remove(at);
            let mut dict = read_entries(file, element.children)?;
            dict.remove(b"Length");
            let attribute = |key: &str| data.attributes.get(key).map(|v| v.to_ascii_uppercase());
            let bytes = match attribute("ENCODING").as_deref() {
                Some("HEX") => from_hex(&data.text).ok_or_else(bad)?,
                None | Some("ASCII") => data.text.clone().into_bytes(),
                Some(_) => return Err(bad()),
            };
            match attribute("MODE").as_deref() {
                // The bytes of the file, with the filters.
                None | Some("RAW") => {}
                // After the filters.
                Some("FILTERED") => ["Filter", "DecodeParms"].iter().for_each(|k| drop(dict.remove(k.as_bytes()))),
                Some(_) => return Err(bad()),
            }
            file.add(Stream::new(dict, bytes))?.into()
        }
        _ => return Err(err(format!("an appearance in an XFDF file has an unknown element {tag}"))),
    })
}

fn read_entries(file: &mut FdfFile, children: Vec<Element>) -> Result<Dictionary> {
    let mut dict = Dictionary::new();
    for mut child in children {
        let key = child.attributes.remove("KEY").filter(|key| !key.is_empty());
        let key = key.ok_or_else(|| err("an entry of an appearance in an XFDF file has no KEY"))?;
        dict.insert(Name::new(key.into_bytes())?, read_object(file, child)?);
    }
    Ok(dict)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// RFC 4648, clause 10.
    #[test]
    fn base64() {
        for (plain, coded) in
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("foobar", "Zm9vYmFy")]
        {
            assert_eq!(to_base64(plain.as_bytes()), coded);
            assert_eq!(from_base64(coded).unwrap(), plain.as_bytes());
        }
        assert_eq!(from_base64("Zm9v\r\n Yg = =").unwrap(), b"foob");
        assert!(from_base64("Zm9*").is_none() && from_base64("Zg==Zg").is_none());
    }

    #[test]
    fn all_types_of_objects() {
        let mut file = FdfFile::new();
        let shared = file.add(Object::Integer(7)).unwrap();
        let data = Dictionary::new().with("Filter", Object::name("ASCIIHexDecode"));
        let form = file.add(Stream::new(data, b"41>".to_vec())).unwrap();
        let odd = Dictionary::new()
            .with("Null", Object::Array(vec![Object::Null, true.into(), Object::Real(-0.5)]))
            .with("Text", PdfString::literal("a<\"&"))
            .with("Bytes", PdfString::hex(vec![0, 255]))
            .with("Shared", shared);
        let appearance = Dictionary::new().with("N", form).with("Odd", odd.clone());
        let written = write_appearance(&file, &appearance.into()).unwrap();

        let mut other = FdfFile::new();
        let Object::Dictionary(read) = read_appearance(&mut other, &written).unwrap() else { unreachable!() };
        let stream = other.get(read.get_reference("N").unwrap()).unwrap().as_stream().unwrap();
        assert_eq!((stream.data.as_slice(), stream.has_filter()), (&b"41>"[..], true));
        assert_eq!(read.get_dictionary("Odd"), Some(&odd.with("Shared", 7)));
    }

    #[test]
    fn cycles_and_invalid_appearances() {
        let mut file = FdfFile::new();
        let id = file.reserve().unwrap();
        file.set(id, Object::Array(vec![id.into()]));
        assert!(write_appearance(&file, &id.into()).is_err());

        for xml in [
            "<DICT KEY='AP'/>",
            "<ARRAY/>",
            "<DICT><INT KEY='N'/></DICT>",
            "<DICT><INT VAL='1'/></DICT>",
            "<DICT><FIXED KEY='N' VAL='inf'/></DICT>",
            "<DICT><BOOL KEY='N' VAL='x'/></DICT>",
            "<DICT><STREAM KEY='N'/></DICT>",
            "<DICT><STREAM KEY='N'><DATA MODE='X'/></STREAM></DICT>",
            "<DICT><STREAM KEY='N'><DATA ENCODING='HEX'>0</DATA></STREAM></DICT>",
            "<DICT><DICT KEY='N' REF='x'/></DICT>",
            "<DICT><OTHER KEY='N' VAL='1'/></DICT>",
        ] {
            assert!(read_appearance(&mut file, &to_base64(xml.as_bytes())).is_err(), "{xml}");
        }
        // Decoded data no longer have the filters.
        let xml = "<dict KEY='AP'><stream KEY='N'><name KEY='Filter' VAL='FlateDecode'/>\
            <data MODE='filtered' ENCODING='ascii'>0 0 9 9 re f</data></stream></dict>";
        let read = read_appearance(&mut file, &to_base64(xml.as_bytes())).unwrap();
        let id = read.as_dictionary().and_then(|d| d.get_reference("N")).unwrap();
        let stream = file.get(id).unwrap().as_stream().unwrap();
        assert_eq!((stream.data.as_slice(), stream.has_filter()), (&b"0 0 9 9 re f"[..], false));
    }
}
