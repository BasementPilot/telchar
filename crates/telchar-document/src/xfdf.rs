//! Form data and annotations as XML (XFDF, ISO 19444-1), another form of the
//! files of [`crate::fdf`]. ISO 32000-2 refers to it in 12.7.6.2 and 12.7.8.
//!
//! ```
//! use telchar_document::{Fdf, FdfValue};
//!
//! let fdf = Fdf::new().with_field("person.name", "Erika Mustermann").with_field("newsletter", FdfValue::state("Yes")?);
//! let file = fdf.write_xfdf()?;
//! assert!(file.left_out.is_empty());
//!
//! let read = Fdf::parse_xfdf(&file.bytes)?;
//! assert_eq!(read.field("person.name").unwrap().value, Some("Erika Mustermann".into()));
//! // All values are texts in XFDF files.
//! assert_eq!(read.field("newsletter").unwrap().value, Some("Yes".into()));
//! # Ok::<(), telchar_syntax::Error>(())
//! ```
//!
//! Annotations are in `xfdf_annotation`, their appearances in `xfdf_object`.

use crate::fdf::{Fdf, FdfField, FdfScripts, FdfValue, FlagChange};
use crate::metadata::xml_escape;
use crate::rich_text::RichText;
use crate::structure::err;
use crate::xfdf_annotation::{read_annotations, write_annotations};
use crate::xml::{Token, XmlReader};
use std::collections::{BTreeMap, BTreeSet};
use telchar_syntax::{Error, ErrorKind, Result};

const NAMESPACE: &str = "http://ns.adobe.com/xfdf/";
/// Upper bound on the length of all names of fields together: the names of
/// parents count for each child, so a short file could have very long ones.
const MAX_NAMES: usize = 1 << 26;
/// Upper bound on the number of different things that are reported as not read.
const MAX_IGNORED: usize = 1000;

/// An XFDF file, see [`Fdf::write_xfdf`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct XfdfFile {
    /// The file. Its media type is `application/xfdf`, for older programs
    /// `application/vnd.adobe.xfdf`, and its extension `.xfdf`.
    pub bytes: Vec<u8>,
    /// What XFDF files cannot have, or Telchar does not write there, for
    /// example `Highlight on page 1: BM`.
    pub left_out: Vec<String>,
}

/// An element of an XFDF file.
#[derive(Default)]
pub(crate) struct Element {
    pub(crate) name: String,
    pub(crate) attributes: BTreeMap<String, String>,
    pub(crate) children: Vec<Element>,
    /// The text directly in it.
    pub(crate) text: String,
    /// What is between the tags of an element with rich text.
    inner: String,
}

impl Element {
    /// Reads a whole document. `what` is for messages.
    pub(crate) fn parse(xml: &str, what: &'static str) -> Result<Self> {
        let mut reader = XmlReader::new(xml, what, "ISO 19444-1");
        // Open elements, and what follows their start tag.
        let mut open: Vec<(Self, &str)> = Vec::new();
        let mut root = None;
        loop {
            let before = reader.rest();
            match reader.next()? {
                None => break,
                Some(Token::Start(name, attributes)) => {
                    let attributes = attributes.into_iter().collect();
                    open.push((Self { name, attributes, ..Self::default() }, reader.rest()));
                }
                Some(Token::Text(text)) => {
                    if let Some((element, _)) = open.last_mut() {
                        element.text.push_str(&text);
                    }
                }
                Some(Token::End) => {
                    let Some((mut element, start)) = open.pop() else { continue };
                    if element.name.ends_with("-richtext") {
                        element.inner = start[..start.len().saturating_sub(before.len())].to_owned();
                    }
                    match open.last_mut() {
                        Some((parent, _)) => parent.children.push(element),
                        None => root = Some(element),
                    }
                }
            }
        }
        root.ok_or_else(|| err(format!("{what} shall have a root element (ISO 19444-1)")))
    }

    /// Removes a child.
    pub(crate) fn take(&mut self, name: &str) -> Option<Self> {
        let at = self.children.iter().position(|c| c.name == name)?;
        Some(self.children.remove(at))
    }

    /// The rich text in this element. Some programs write the paragraphs
    /// without `body`, others only text.
    pub(crate) fn rich_text(&self) -> Result<Option<RichText>> {
        if self.inner.trim().is_empty() {
            return Ok(None);
        }
        if self.children.iter().any(|c| c.name == "body") {
            return RichText::parse(&self.inner).map(Some);
        }
        RichText::parse(&format!("<body>{}</body>", self.inner)).map(Some)
    }
}

/// The XML that is written, and what cannot be written.
#[derive(Default)]
pub(crate) struct Output {
    pub(crate) xml: String,
    pub(crate) left_out: Vec<String>,
}

impl Output {
    /// Text for an element or attribute. XML has no control characters.
    pub(crate) fn escape(&mut self, text: &str, what: &str) -> String {
        let lost = |c: char| (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{FFFE}' | '\u{FFFF}');
        if text.contains(lost) {
            self.left_out.push(format!("{what}: control characters"));
        }
        xml_escape(text)
    }

    pub(crate) fn attribute(&mut self, name: &str, value: &str, what: &str) {
        // White space in attributes would become spaces (XML 1.0, 3.3.3).
        let value = self.escape(value, what).replace('\n', "&#xA;").replace('\t', "&#x9;");
        self.xml.push_str(&format!(" {name}=\"{value}\""));
    }

    pub(crate) fn element(&mut self, name: &str, text: &str, what: &str) {
        let text = self.escape(text, what);
        self.xml.push_str(&format!("<{name}>{text}</{name}>"));
    }

    /// An element with rich text.
    pub(crate) fn rich(&mut self, name: &str, text: &RichText) -> Result<()> {
        let xml = text.to_xml()?;
        let body = xml.strip_prefix("<?xml version=\"1.0\"?>").unwrap_or(&xml);
        self.xml.push_str(&format!("<{name}>{body}</{name}>"));
        Ok(())
    }
}

/// The text of a file: UTF-8, or what its first bytes say.
fn decode(bytes: &[u8]) -> Result<String> {
    let bad = || Error::new(ErrorKind::InvalidDocument, "the XFDF file does not have the encoding that it names");
    let utf_16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let (pairs, rest) = bytes.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|&pair| unit(pair)).collect();
        if rest.is_empty() { String::from_utf16(&units).map_err(|_| bad()) } else { Err(bad()) }
    };
    // XML 1.0, appendix F.
    match bytes {
        [0xFE, 0xFF, rest @ ..] => return utf_16(rest, u16::from_be_bytes),
        [0xFF, 0xFE, rest @ ..] => return utf_16(rest, u16::from_le_bytes),
        [0, b'<', ..] => return utf_16(bytes, u16::from_be_bytes),
        [b'<', 0, ..] => return utf_16(bytes, u16::from_le_bytes),
        _ => {}
    }
    let head = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let head = if head.starts_with(b"<?xml") { head.split(|&b| b == b'>').next().unwrap_or_default() } else { &[] };
    let head = String::from_utf8_lossy(head);
    let encoding = head.split_once("encoding").and_then(|(_, rest)| rest.split(['"', '\'']).nth(1));
    match encoding.map(str::to_ascii_uppercase).as_deref() {
        None | Some("UTF-8" | "UTF8" | "US-ASCII") => String::from_utf8(bytes.to_vec()).map_err(|_| bad()),
        Some("ISO-8859-1") => Ok(bytes.iter().map(|&b| char::from(b)).collect()),
        Some(name) => Err(Error::unsupported("12.7.8", format!("XFDF files in the encoding {name}"))),
    }
}

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// Hexadecimal digits with white space between them.
pub(crate) fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> =
        text.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_digit(16).map(|d| d as u8)).collect();
    let digits = digits?;
    let (pairs, rest) = digits.as_chunks::<2>();
    rest.is_empty().then(|| pairs.iter().map(|[high, low]| high << 4 | low).collect())
}

/// Remembers something that is not read.
pub(crate) fn ignore(ignored: &mut Vec<String>, what: String) {
    if ignored.len() < MAX_IGNORED && !ignored.contains(&what) {
        ignored.push(what);
    }
}

impl Fdf {
    /// Whether a file looks like XFDF and not like FDF.
    #[must_use]
    pub fn is_xfdf(bytes: &[u8]) -> bool {
        let bytes = [&[0xEF, 0xBB, 0xBF][..], &[0xFE, 0xFF], &[0xFF, 0xFE]]
            .iter()
            .find_map(|mark| bytes.strip_prefix(*mark))
            .unwrap_or(bytes);
        bytes.iter().find(|b| !b.is_ascii_whitespace() && **b != 0) == Some(&b'<')
    }

    /// Reads an XFDF file.
    ///
    /// All values are texts there: a check box has a [`FdfValue::Text`] with
    /// its state, which [`FormFiller::import`] accepts. Annotations come
    /// without appearances, except for stamps; [`Annotator::import`] draws
    /// them. [`Fdf::ignored`] names what Telchar does not read, such as links.
    ///
    /// [`FormFiller::import`]: crate::FormFiller::import
    /// [`Annotator::import`]: crate::Annotator::import
    pub fn parse_xfdf(bytes: &[u8]) -> Result<Self> {
        let root = Element::parse(&decode(bytes)?, "an XFDF file")?;
        if root.name != "xfdf" {
            return Err(err(format!("the root element of an XFDF file shall be xfdf, not {}", root.name)));
        }
        let mut out = Self::new();
        let mut length = 0;
        for mut element in root.children {
            match element.name.as_str() {
                "f" => out.source = element.attributes.remove("href").filter(|name| !name.is_empty()),
                "ids" => {
                    let mut id = |key: &str| from_hex(element.attributes.remove(key).unwrap_or_default().as_str());
                    match (id("original"), id("modified")) {
                        (Some(first), Some(second)) if !first.is_empty() => {
                            // New documents have the same identifier twice.
                            let second = if second.is_empty() { first.clone() } else { second };
                            out.source_id = Some((first, second));
                        }
                        // Some programs write other texts; nothing depends on them.
                        _ => ignore(&mut out.ignored, "ids".to_owned()),
                    }
                }
                "fields" => {
                    for field in element.children {
                        read_field(field, "", &mut out, &mut length)?;
                    }
                }
                "annots" => read_annotations(element, &mut out)?,
                name => ignore(&mut out.ignored, name.to_owned()),
            }
        }
        Ok(out)
    }

    /// Writes the data as an XFDF file.
    ///
    /// It has the source with its identifier, the values of fields, and
    /// annotations. All values become texts, so the data can be read again
    /// but are not always equal. [`XfdfFile::left_out`] says what does not
    /// get into the file. Of appearances, only those of stamps do: programs
    /// draw other annotations anew.
    pub fn write_xfdf(&self) -> Result<XfdfFile> {
        let mut out = Output::default();
        let others = [
            ("the status", self.status.is_some()),
            ("the target", self.target.is_some()),
            ("the document", self.source_data.is_some()),
            ("the incremental updates", self.differences.is_some()),
            ("the embedded FDF files", !self.embedded.is_empty()),
            ("the pages from templates", !self.pages.is_empty()),
            ("the scripts", self.scripts != FdfScripts::default()),
        ];
        out.left_out.extend(others.iter().filter(|(_, present)| *present).map(|(what, _)| (*what).to_owned()));
        out.xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.xml.push_str(&format!("<xfdf xmlns=\"{NAMESPACE}\" xml:space=\"preserve\">"));
        if let Some(source) = &self.source {
            out.xml.push_str("<f");
            out.attribute("href", source, "the name of the document");
            out.xml.push_str("/>");
        }
        if let Some((first, second)) = &self.source_id {
            out.xml.push_str(&format!("<ids original=\"{}\" modified=\"{}\"/>", to_hex(first), to_hex(second)));
        }
        if !self.fields.is_empty() {
            out.xml.push_str("<fields>");
            write_fields(&self.fields, &mut out)?;
            out.xml.push_str("</fields>");
        }
        if !self.annotations.is_empty() {
            out.xml.push_str("<annots>");
            write_annotations(self, &mut out)?;
            out.xml.push_str("</annots>");
        }
        out.xml.push_str("</xfdf>\n");
        Ok(XfdfFile { bytes: out.xml.into_bytes(), left_out: out.left_out })
    }
}

/// Reads a field and its children. `length` counts what the names need.
fn read_field(mut element: Element, parent: &str, out: &mut Fdf, length: &mut usize) -> Result<()> {
    if element.name != "field" {
        ignore(&mut out.ignored, format!("fields/{}", element.name));
        return Ok(());
    }
    let partial = element.attributes.remove("name").filter(|name| !name.is_empty());
    let partial = partial.ok_or_else(|| err("a field in an XFDF file shall have a name (ISO 19444-1)"))?;
    let name = if parent.is_empty() { partial } else { format!("{parent}.{partial}") };
    *length += name.len();
    if *length > MAX_NAMES {
        return Err(Error::new(ErrorKind::LimitExceeded, "the names of the fields are too long"));
    }
    let mut values = Vec::new();
    let mut rich = None;
    let mut ignored = Vec::new();
    let mut kids = Vec::new();
    for child in element.children {
        match child.name.as_str() {
            "field" => kids.push(child),
            "value" => {
                if let Some(other) = child.children.first() {
                    return Err(err(format!(
                        "the value of {name} shall be text and not have an element {}",
                        other.name
                    )));
                }
                values.push(child.text);
            }
            "value-richtext" => rich = child.rich_text()?,
            other => ignored.push(other.to_owned()),
        }
    }
    ignored.extend(element.attributes.into_keys());
    let value = match values.len() {
        // Some programs write only the rich text.
        0 => rich.as_ref().map(|rich| FdfValue::Text(rich.plain_text())),
        1 => values.pop().map(FdfValue::Text),
        _ => Some(FdfValue::Selected(values)),
    };
    if value.is_some() || kids.is_empty() {
        out.fields.push(FdfField { name: name.clone(), value, rich, ignored, ..FdfField::default() });
    } else {
        ignored.into_iter().for_each(|key| ignore(&mut out.ignored, format!("field/{key}")));
    }
    kids.into_iter().try_for_each(|kid| read_field(kid, &name, out, length))
}

/// Writes the fields below those that are the same for several ones.
fn write_fields(fields: &[FdfField], out: &mut Output) -> Result<()> {
    let mut names = BTreeSet::new();
    // Children of a field shall be together, whatever the order is.
    let mut order: BTreeMap<&str, usize> = BTreeMap::new();
    let mut sorted: Vec<(Vec<usize>, &FdfField)> = Vec::with_capacity(fields.len());
    for field in fields {
        if !names.insert(field.name.as_str()) {
            return Err(err(format!("the field {} occurs twice", field.name)));
        }
        // 64 elements can be open when reading, two of them around these.
        if field.name.split('.').any(str::is_empty) || field.name.split('.').count() > 60 {
            return Err(err(format!("{:?} is no name of a field (12.7.4.2)", field.name)));
        }
        let ends = field.name.match_indices('.').map(|(at, _)| at).chain([field.name.len()]);
        let path = ends.map(|end| {
            let next = order.len();
            *order.entry(&field.name[..end]).or_insert(next)
        });
        sorted.push((path.collect(), field));
    }
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut open: Vec<usize> = Vec::new();
    for (path, field) in sorted {
        let same = open.iter().zip(&path).take_while(|(a, b)| a == b).count();
        for _ in same..open.len() {
            out.xml.push_str("</field>");
        }
        for partial in field.name.split('.').skip(same) {
            out.xml.push_str("<field");
            out.attribute("name", partial, &field.name);
            out.xml.push('>');
        }
        write_value(field, out)?;
        open = path;
    }
    open.iter().for_each(|_| out.xml.push_str("</field>"));
    Ok(())
}

fn write_value(field: &FdfField, out: &mut Output) -> Result<()> {
    let name = &field.name;
    match &field.value {
        None => {}
        Some(FdfValue::Text(text)) => out.element("value", text, name),
        Some(FdfValue::State(state)) => match state.as_str() {
            Some(text) => out.element("value", text, name),
            None => return Err(err(format!("the state of the field {name} is no text, which XFDF files need"))),
        },
        Some(FdfValue::Selected(texts)) if texts.is_empty() => out.element("value", "", name),
        Some(FdfValue::Selected(texts)) => texts.iter().for_each(|text| out.element("value", text, name)),
        Some(FdfValue::File { name: file, data }) => {
            out.element("value", file, name);
            if data.is_some() {
                out.left_out.push(format!("{name}: the contents of the file"));
            }
        }
    }
    if let Some(rich) = &field.rich {
        out.rich("value-richtext", rich)?;
    }
    let others = [
        ("the flags", field.flags != FlagChange::default() || field.widget_flags != FlagChange::default()),
        ("the appearance", field.appearance.is_some()),
        ("the options", field.options.is_some()),
    ];
    out.left_out.extend(others.iter().filter(|o| o.1).map(|(what, _)| format!("{name}: {what}")));
    Ok(())
}
