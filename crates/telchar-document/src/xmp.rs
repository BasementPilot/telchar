//! Metadata as data (ISO 32000-2 14.3.2): the model of XMP (ISO 16684-1),
//! and its form in RDF and XML.
//!
//! ```
//! use telchar_document::{Xmp, XmpProperty, XmpValue, xmp::namespace};
//!
//! let photo = Xmp::new()
//!     .with(XmpProperty::new(namespace::DC, "creator", XmpValue::sequence(["A. Autor"])).unwrap())
//!     .with(XmpProperty::new("http://ns.example.org/camera/", "Lens", "50 mm").unwrap());
//! let read = Xmp::parse(&photo.to_xml()).unwrap();
//! assert_eq!(read, photo);
//! assert_eq!(read.texts(namespace::DC, "creator"), ["A. Autor"]);
//! ```

use crate::language::select;
use crate::metadata::{Metadata, xml_escape};
use crate::production::Trapped;
use crate::xml::{Token, XmlReader};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;
use telchar_syntax::{Error, ErrorKind, PdfDate, Result};

/// Names of common namespaces.
pub mod namespace {
    /// Dublin Core: title, creator, description, rights and so on.
    pub const DC: &str = "http://purl.org/dc/elements/1.1/";
    /// The basic properties of XMP: dates and tools.
    pub const XMP: &str = "http://ns.adobe.com/xap/1.0/";
    /// Rights management.
    pub const XMP_RIGHTS: &str = "http://ns.adobe.com/xap/1.0/rights/";
    /// Media management: identifiers and the history of a document.
    pub const XMP_MM: &str = "http://ns.adobe.com/xap/1.0/mm/";
    /// Properties of PDF files.
    pub const PDF: &str = "http://ns.adobe.com/pdf/1.3/";
    /// PDF Declarations.
    pub const PDFD: &str = "http://pdfa.org/declarations/";
    /// RDF itself, for `rdf:type`.
    pub const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    /// XML itself, for `xml:lang`.
    pub const XML: &str = "http://www.w3.org/XML/1998/namespace";

    /// Prefixes that files usually have for them.
    pub(super) const PREFIXES: [(&str, &str); 23] = [
        (DC, "dc"),
        (XMP, "xmp"),
        (XMP_RIGHTS, "xmpRights"),
        (XMP_MM, "xmpMM"),
        ("http://ns.adobe.com/xap/1.0/bj/", "xmpBJ"),
        ("http://ns.adobe.com/xap/1.0/t/pg/", "xmpTPg"),
        ("http://ns.adobe.com/xap/1.0/sType/ResourceEvent#", "stEvt"),
        ("http://ns.adobe.com/xap/1.0/sType/ResourceRef#", "stRef"),
        ("http://ns.adobe.com/photoshop/1.0/", "photoshop"),
        ("http://ns.adobe.com/tiff/1.0/", "tiff"),
        ("http://ns.adobe.com/exif/1.0/", "exif"),
        (PDF, "pdf"),
        (PDFD, "pdfd"),
        ("http://www.aiim.org/pdfa/ns/id/", "pdfaid"),
        ("http://www.aiim.org/pdfua/ns/id/", "pdfuaid"),
        ("http://www.npes.org/pdfx/ns/id/", "pdfxid"),
        ("http://www.aiim.org/pdfa/ns/extension/", "pdfaExtension"),
        ("http://www.aiim.org/pdfa/ns/schema#", "pdfaSchema"),
        ("http://www.aiim.org/pdfa/ns/property#", "pdfaProperty"),
        ("http://www.aiim.org/pdfa/ns/type#", "pdfaType"),
        ("http://www.aiim.org/pdfa/ns/field#", "pdfaField"),
        ("urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#", "fx"),
        (RDF, "rdf"),
    ];
}

use namespace::{DC, PDF, PDFD, RDF, XML, XMP};

/// The namespace `x:xmpmeta` is in.
const META: &str = "adobe:ns:meta/";

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, format!("invalid metadata: {} (14.3.2, ISO 16684-1)", message.into()))
}

/// The value of a property.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum XmpValue {
    /// Text, which can stand for a number, a date and so on.
    Text(String),
    /// A URI, written as `rdf:resource`.
    Uri(String),
    /// A structure with fields.
    Structure(Vec<XmpProperty>),
    /// An unordered array, `rdf:Bag`.
    Bag(Vec<XmpItem>),
    /// An ordered array, `rdf:Seq`.
    Sequence(Vec<XmpItem>),
    /// Alternatives, `rdf:Alt`. The first is the default.
    Alternatives(Vec<XmpItem>),
}

impl XmpValue {
    /// An unordered array of texts.
    pub fn bag<T: Into<String>>(items: impl IntoIterator<Item = T>) -> Self {
        Self::Bag(items.into_iter().map(|t| XmpItem::from(t.into())).collect())
    }

    /// An ordered array of texts.
    pub fn sequence<T: Into<String>>(items: impl IntoIterator<Item = T>) -> Self {
        Self::Sequence(items.into_iter().map(|t| XmpItem::from(t.into())).collect())
    }

    /// The same text in several languages, for example `[("x-default",
    /// "Report"), ("de", "Bericht")]`. The default shall be first.
    pub fn localized<'t>(texts: impl IntoIterator<Item = (&'t str, &'t str)>) -> Self {
        let item = |(language, text): (&str, &str)| XmpItem {
            value: Self::Text(text.to_owned()),
            qualifiers: vec![XmpProperty::known(XML, "lang", Self::Text(language.to_owned()))],
        };
        Self::Alternatives(texts.into_iter().map(item).collect())
    }

    /// The text or URI of a simple value.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) | Self::Uri(text) => Some(text),
            _ => None,
        }
    }

    /// The items of an array; empty for other values.
    #[must_use]
    pub fn items(&self) -> &[XmpItem] {
        match self {
            Self::Bag(items) | Self::Sequence(items) | Self::Alternatives(items) => items,
            _ => &[],
        }
    }

    /// A field of a structure.
    #[must_use]
    pub fn field(&self, namespace: &str, name: &str) -> Option<&XmpValue> {
        let Self::Structure(fields) = self else { return None };
        fields.iter().find(|f| f.is(namespace, name)).map(|f| &f.value)
    }
}

impl From<String> for XmpValue {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<&str> for XmpValue {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<PdfDate> for XmpValue {
    fn from(date: PdfDate) -> Self {
        Self::Text(date.to_iso8601())
    }
}

/// An item of an array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmpItem {
    /// The value.
    pub value: XmpValue,
    /// Statements about the value, such as its language.
    pub qualifiers: Vec<XmpProperty>,
}

impl XmpItem {
    /// The language of the item (`xml:lang`).
    #[must_use]
    pub fn language(&self) -> Option<&str> {
        language(&self.qualifiers)
    }
}

impl<T: Into<XmpValue>> From<T> for XmpItem {
    fn from(value: T) -> Self {
        Self { value: value.into(), qualifiers: Vec::new() }
    }
}

fn language(qualifiers: &[XmpProperty]) -> Option<&str> {
    qualifiers.iter().find(|q| q.is(XML, "lang"))?.value.as_text()
}

/// A property, a field of a structure, or a qualifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmpProperty {
    /// Shared, since a small file can use a long name very often.
    namespace: Arc<str>,
    name: String,
    /// The value.
    pub value: XmpValue,
    /// Statements about the value, such as its language.
    pub qualifiers: Vec<XmpProperty>,
}

impl XmpProperty {
    /// A property with a name such as `creator` in a namespace such as
    /// [`namespace::DC`].
    pub fn new(namespace: &str, name: &str, value: impl Into<XmpValue>) -> Result<Self> {
        // Namespaces are joined with names, so they end with a separator.
        if namespace.is_empty() || namespace.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(bad(format!("'{namespace}' is not the name of a namespace")));
        }
        if !is_xml_name(name) || (namespace == RDF && name != "type") || (namespace == XML && name != "lang") {
            return Err(bad(format!("'{name}' is not the name of a property")));
        }
        Ok(Self { namespace: namespace.into(), name: name.to_owned(), value: value.into(), qualifiers: Vec::new() })
    }

    pub(crate) fn known(namespace: &str, name: &str, value: XmpValue) -> Self {
        Self { namespace: namespace.into(), name: name.to_owned(), value, qualifiers: Vec::new() }
    }

    /// Adds a statement about the value.
    #[must_use]
    pub fn with_qualifier(mut self, qualifier: XmpProperty) -> Self {
        self.qualifiers.push(qualifier);
        self
    }

    /// The name of the namespace.
    #[must_use]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// The name within the namespace.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the property has this name.
    #[must_use]
    pub fn is(&self, namespace: &str, name: &str) -> bool {
        self.name == name && *self.namespace == *namespace
    }
}

/// A name without a colon (XML 1.0 and Namespaces in XML).
fn is_xml_name(name: &str) -> bool {
    let start = |c: char| c.is_alphabetic() || c == '_';
    name.chars().next().is_some_and(start)
        && name.chars().all(|c| start(c) || c.is_numeric() || matches!(c, '-' | '.' | '\u{B7}' | '\u{300}'..='\u{36F}'))
}

/// Metadata of a document or of an object in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Xmp {
    /// What the metadata is about (`rdf:about`): usually empty for the
    /// object that it belongs to.
    pub about: String,
    /// The properties.
    pub properties: Vec<XmpProperty>,
}

impl Xmp {
    /// No properties.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a property, instead of one with the same name.
    #[must_use]
    pub fn with(mut self, property: XmpProperty) -> Self {
        self.set(property);
        self
    }

    /// Adds a property, instead of one with the same name.
    pub fn set(&mut self, property: XmpProperty) {
        match self.properties.iter_mut().find(|p| p.is(&property.namespace, &property.name)) {
            Some(existing) => *existing = property,
            None => self.properties.push(property),
        }
    }

    /// The property with a name.
    #[must_use]
    pub fn get(&self, namespace: &str, name: &str) -> Option<&XmpProperty> {
        self.properties.iter().find(|p| p.is(namespace, name))
    }

    /// The text of a property: its value, the default of alternatives, or
    /// the first item of another array.
    #[must_use]
    pub fn text(&self, namespace: &str, name: &str) -> Option<&str> {
        self.localized(namespace, name, "")
    }

    /// The text of a property in a language. Without text in the language
    /// the result is the default.
    #[must_use]
    pub fn localized(&self, namespace: &str, name: &str, language: &str) -> Option<&str> {
        let value = &self.get(namespace, name)?.value;
        if let Some(text) = value.as_text() {
            return Some(text);
        }
        let texts = value.items().iter().filter_map(|i| Some((i.language().unwrap_or(""), i.value.as_text()?)));
        select(texts.clone(), language, "x-default").or_else(|| texts.clone().next().map(|(_, text)| text))
    }

    /// The texts of an array, or the only text of another property.
    #[must_use]
    pub fn texts(&self, namespace: &str, name: &str) -> Vec<&str> {
        match self.get(namespace, name).map(|p| &p.value) {
            None => Vec::new(),
            Some(value) => match value.as_text() {
                Some(text) => vec![text],
                None => value.items().iter().filter_map(|i| i.value.as_text()).collect(),
            },
        }
    }

    /// The date of a property.
    pub fn date(&self, namespace: &str, name: &str) -> Result<Option<PdfDate>> {
        self.text(namespace, name).map(|text| PdfDate::parse_iso8601(text.trim())).transpose()
    }

    /// The properties that [`Metadata`] knows; the others are in its
    /// `properties`. Text in other languages than the default, and dates
    /// that are not valid, are left out.
    #[must_use]
    pub fn to_metadata(&self) -> Metadata {
        let text = |namespace, name| self.text(namespace, name).map(str::to_owned);
        let date = |name| self.date(XMP, name).ok().flatten();
        let declarations = self.get(PDFD, "declarations").map_or(&[][..], |p| p.value.items());
        let uri = |item: &XmpItem| Some(item.value.field(PDFD, "conformsTo")?.as_text()?.to_owned());
        let known = [
            (DC, "format"),
            (DC, "title"),
            (DC, "creator"),
            (DC, "description"),
            (DC, "language"),
            (PDF, "Keywords"),
            (PDF, "Producer"),
            (PDF, "Trapped"),
            (XMP, "CreatorTool"),
            (XMP, "CreateDate"),
            (XMP, "ModifyDate"),
            (XMP, "MetadataDate"),
            (PDFD, "declarations"),
        ];
        let is_known = |p: &&XmpProperty| known.iter().any(|(namespace, name)| p.is(namespace, name));
        Metadata {
            title: text(DC, "title"),
            authors: self.texts(DC, "creator").into_iter().map(str::to_owned).collect(),
            subject: text(DC, "description"),
            keywords: text(PDF, "Keywords"),
            creator_tool: text(XMP, "CreatorTool"),
            producer: text(PDF, "Producer"),
            created: date("CreateDate"),
            modified: date("ModifyDate"),
            language: text(DC, "language"),
            declarations: declarations.iter().filter_map(uri).collect(),
            trapped: self.text(PDF, "Trapped").and_then(Trapped::from_name),
            properties: self.properties.iter().filter(|p| !is_known(p)).cloned().collect(),
        }
    }

    /// The XMP packet with these properties.
    #[must_use]
    pub fn to_xml(&self) -> String {
        let mut x = String::from(PACKET_START);
        write_description(&mut x, &self.about, &self.properties);
        x.push_str(PACKET_END);
        x
    }

    /// Reads a packet, or an XML document with RDF in it.
    pub fn parse(xml: &str) -> Result<Self> {
        let xml = if xml.contains('\r') { xml.replace("\r\n", "\n").replace('\r', "\n") } else { xml.to_owned() };
        let root = read_tree(&xml)?;
        let rdf = root.find_rdf().ok_or_else(|| bad("there is no rdf:RDF element"))?;
        let mut xmp = Self::new();
        let mut about: Option<&str> = None;
        for node in &rdf.children {
            for (namespace, name, value) in &node.attributes {
                // Old files have the attribute without a namespace.
                if name == "about" && (&**namespace == RDF || namespace.is_empty()) {
                    if about.is_some_and(|other| other != value) {
                        return Err(bad("the descriptions are about different things"));
                    }
                    about = Some(value);
                }
            }
            if !node.is(RDF, "Description") {
                xmp.properties.push(node.type_property());
            }
            xmp.properties.extend(node.attribute_properties()?);
            for child in &node.children {
                xmp.properties.push(child.property()?);
            }
            node.no_text()?;
        }
        xmp.about = about.unwrap_or_default().to_owned();
        Ok(xmp)
    }

    /// The names of properties that occur more than once.
    pub(crate) fn repeated(&self) -> Vec<&str> {
        let mut seen = std::collections::BTreeSet::new();
        self.properties.iter().filter(|p| !seen.insert((p.namespace(), p.name()))).map(XmpProperty::name).collect()
    }
}

impl From<&Metadata> for Xmp {
    fn from(metadata: &Metadata) -> Self {
        // The text is always valid, see the tests.
        Self::parse(&metadata.to_xmp()).unwrap_or_default()
    }
}

pub(crate) const PACKET_START: &str = "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
    <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
    <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n";
const PACKET_END: &str = "</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>";

/// Escapes an attribute value. A reader would turn white space other than
/// spaces into spaces.
fn escape(text: &str) -> String {
    xml_escape(text).replace('\n', "&#xA;").replace('\t', "&#x9;")
}

/// Writes an `rdf:Description` element with the properties.
pub(crate) fn write_description(x: &mut String, about: &str, properties: &[XmpProperty]) {
    let mut prefixes = BTreeMap::new();
    properties.iter().for_each(|p| collect_prefixes(p, &mut prefixes));
    let _ = write!(x, "<rdf:Description rdf:about=\"{}\"", escape(about));
    for (namespace, prefix) in &prefixes {
        if !matches!(*namespace, RDF | XML) {
            let _ = write!(x, "\n  xmlns:{prefix}=\"{}\"", escape(namespace));
        }
    }
    x.push_str(">\n");
    for property in properties {
        write_property(x, property, &prefixes);
        x.push('\n');
    }
    x.push_str("</rdf:Description>\n");
}

fn collect_prefixes<'p>(property: &'p XmpProperty, prefixes: &mut BTreeMap<&'p str, String>) {
    let namespace = &*property.namespace;
    if !prefixes.contains_key(namespace) {
        let known = namespace::PREFIXES.iter().find(|(n, _)| *n == namespace).map(|(_, prefix)| (*prefix).to_owned());
        let prefix = if namespace == XML { "xml".to_owned() } else { known.unwrap_or(format!("ns{}", prefixes.len())) };
        prefixes.insert(namespace, prefix);
    }
    property.qualifiers.iter().for_each(|q| collect_prefixes(q, prefixes));
    collect_value(&property.value, prefixes);
}

fn collect_value<'p>(value: &'p XmpValue, prefixes: &mut BTreeMap<&'p str, String>) {
    if let XmpValue::Structure(fields) = value {
        fields.iter().for_each(|f| collect_prefixes(f, prefixes));
    }
    for item in value.items() {
        item.qualifiers.iter().for_each(|q| collect_prefixes(q, prefixes));
        collect_value(&item.value, prefixes);
    }
}

fn write_property(x: &mut String, property: &XmpProperty, prefixes: &BTreeMap<&str, String>) {
    let tag = format!("{}:{}", prefixes.get(property.namespace()).map_or("", String::as_str), property.name);
    write_element(x, &tag, &property.value, &property.qualifiers, prefixes);
}

fn write_element(
    x: &mut String,
    tag: &str,
    value: &XmpValue,
    qualifiers: &[XmpProperty],
    prefixes: &BTreeMap<&str, String>,
) {
    let _ = write!(x, "<{tag}");
    if let Some(language) = language(qualifiers) {
        let _ = write!(x, " xml:lang=\"{}\"", escape(language));
    }
    if qualifiers.iter().any(|q| !q.is(XML, "lang")) {
        x.push_str(" rdf:parseType=\"Resource\">");
        write_element(x, "rdf:value", value, &[], prefixes);
        qualifiers.iter().filter(|q| !q.is(XML, "lang")).for_each(|q| write_property(x, q, prefixes));
        let _ = write!(x, "</{tag}>");
        return;
    }
    let (kind, items) = match value {
        XmpValue::Text(text) => {
            let _ = write!(x, ">{}</{tag}>", xml_escape(text));
            return;
        }
        XmpValue::Uri(uri) => {
            let _ = write!(x, " rdf:resource=\"{}\"/>", escape(uri));
            return;
        }
        XmpValue::Structure(fields) => {
            x.push_str(" rdf:parseType=\"Resource\">");
            fields.iter().for_each(|f| write_property(x, f, prefixes));
            let _ = write!(x, "</{tag}>");
            return;
        }
        XmpValue::Bag(items) => ("Bag", items),
        XmpValue::Sequence(items) => ("Seq", items),
        XmpValue::Alternatives(items) => ("Alt", items),
    };
    let _ = write!(x, "><rdf:{kind}>");
    items.iter().for_each(|item| write_element(x, "rdf:li", &item.value, &item.qualifiers, prefixes));
    let _ = write!(x, "</rdf:{kind}></{tag}>");
}

/// An element with the names of its namespaces.
struct Node {
    namespace: Arc<str>,
    name: String,
    attributes: Vec<(Arc<str>, String, String)>,
    children: Vec<Node>,
    text: String,
}

/// The prefixes in scope. The last namespace of a prefix counts.
struct Scope(BTreeMap<String, Vec<Arc<str>>>);

impl Scope {
    /// The namespace and the local name.
    fn resolve(&self, name: &str, attribute: bool) -> Result<(Arc<str>, String)> {
        let (prefix, local) = name.split_once(':').unwrap_or(("", name));
        // Attributes are not in the default namespace.
        let found = if attribute && prefix.is_empty() { None } else { self.0.get(prefix).and_then(|n| n.last()) };
        match found {
            Some(namespace) => Ok((namespace.clone(), local.to_owned())),
            None if prefix.is_empty() => Ok(("".into(), local.to_owned())),
            None => Err(bad(format!("the prefix {prefix} is not declared"))),
        }
    }
}

/// Reads XML into a tree. Its depth is limited by [`XmlReader`].
fn read_tree(xml: &str) -> Result<Node> {
    let mut reader = XmlReader::new(xml, "metadata", "14.3.2").with_prefixes();
    let mut scope = Scope(BTreeMap::from([("xml".to_owned(), vec![Arc::from(XML)])]));
    // Open elements, with the prefixes that they declare.
    let mut open: Vec<(Node, Vec<String>)> = Vec::new();
    let mut root = None;
    while let Some(token) = reader.next()? {
        match token {
            Token::Start(name, attributes) => {
                let mut declared = Vec::new();
                for (key, value) in &attributes {
                    let prefix = if key == "xmlns" { Some("") } else { key.strip_prefix("xmlns:") };
                    if let Some(prefix) = prefix {
                        scope.0.entry(prefix.to_owned()).or_default().push(value.as_str().into());
                        declared.push(prefix.to_owned());
                    }
                }
                let (namespace, name) = scope.resolve(&name, false)?;
                let mut node =
                    Node { namespace, name, attributes: Vec::new(), children: Vec::new(), text: String::new() };
                for (key, value) in attributes {
                    if key != "xmlns" && !key.starts_with("xmlns:") {
                        let (namespace, name) = scope.resolve(&key, true)?;
                        node.attributes.push((namespace, name, value));
                    }
                }
                open.push((node, declared));
            }
            Token::Text(text) => {
                if let Some((node, _)) = open.last_mut() {
                    node.text.push_str(&text);
                }
            }
            Token::End => {
                let Some((node, declared)) = open.pop() else { continue };
                for prefix in declared {
                    scope.0.entry(prefix).or_default().pop();
                }
                match open.last_mut() {
                    Some((parent, _)) => parent.children.push(node),
                    None => root = Some(node),
                }
            }
        }
    }
    root.ok_or_else(|| bad("it is empty"))
}

/// A value and its qualifiers.
type Qualified = (XmpValue, Vec<XmpProperty>);

/// Makes `rdf:value` the value, and the other fields its qualifiers.
fn qualified(mut fields: Vec<XmpProperty>) -> Qualified {
    match fields.iter().position(|f| f.is(RDF, "value")) {
        None => (XmpValue::Structure(fields), Vec::new()),
        Some(at) => {
            let value = fields.remove(at);
            let mut qualifiers = value.qualifiers;
            qualifiers.append(&mut fields);
            (value.value, qualifiers)
        }
    }
}

impl Node {
    fn is(&self, namespace: &str, name: &str) -> bool {
        self.name == name && *self.namespace == *namespace
    }

    /// The first `rdf:RDF` element. It is in `x:xmpmeta`, if that is there.
    fn find_rdf(&self) -> Option<&Self> {
        if self.is(RDF, "RDF") {
            return Some(self);
        }
        let in_meta = self.children.iter().find(|c| c.is(META, "xmpmeta")).and_then(Self::find_rdf);
        in_meta.or_else(|| self.children.iter().find_map(Self::find_rdf))
    }

    fn no_text(&self) -> Result<()> {
        if self.text.trim().is_empty() { Ok(()) } else { Err(bad(format!("{} has text between elements", self.name))) }
    }

    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(n, key, _)| key == name && **n == *RDF).map(|(_, _, value)| value.as_str())
    }

    /// The type of an element that is not an `rdf:Description`.
    fn type_property(&self) -> XmpProperty {
        XmpProperty::known(RDF, "type", XmpValue::Uri(format!("{}{}", self.namespace, self.name)))
    }

    /// The attributes that are properties.
    fn attribute_properties(&self) -> Result<Vec<XmpProperty>> {
        let mut out = Vec::new();
        for (namespace, name, value) in &self.attributes {
            let value = match (&**namespace, name.as_str()) {
                (RDF, "type") => XmpValue::Uri(value.clone()),
                (RDF, "value") => XmpValue::Text(value.clone()),
                (RDF, "about" | "parseType" | "resource" | "datatype") | (XML, _) | ("", _) => continue,
                (RDF, _) => return Err(bad(format!("the attribute rdf:{name} is not allowed"))),
                _ => XmpValue::Text(value.clone()),
            };
            let qualifiers = Vec::new();
            out.push(XmpProperty { namespace: namespace.clone(), name: name.clone(), value, qualifiers });
        }
        Ok(out)
    }

    /// The element as a property.
    fn property(&self) -> Result<XmpProperty> {
        if self.namespace.is_empty() {
            return Err(bad(format!("the property {} has no namespace", self.name)));
        }
        if *self.namespace == *RDF && !matches!(self.name.as_str(), "type" | "value") {
            return Err(bad(format!("rdf:{} is not a property", self.name)));
        }
        let (value, qualifiers) = self.value()?;
        Ok(XmpProperty { namespace: self.namespace.clone(), name: self.name.clone(), value, qualifiers })
    }

    /// The value of a property or of an item of an array.
    fn value(&self) -> Result<Qualified> {
        let (value, mut qualifiers) = self.unqualified()?;
        let language = self.attributes.iter().find(|(namespace, name, _)| name == "lang" && **namespace == *XML);
        if let Some((_, _, language)) = language {
            qualifiers.insert(0, XmpProperty::known(XML, "lang", XmpValue::Text(language.clone())));
        }
        Ok((value, qualifiers))
    }

    fn fields(&self) -> Result<Vec<XmpProperty>> {
        self.no_text()?;
        self.children.iter().map(Self::property).collect()
    }

    fn unqualified(&self) -> Result<Qualified> {
        match self.attribute("parseType") {
            Some("Resource") => return Ok(qualified(self.fields()?)),
            Some(other) => return Err(bad(format!("rdf:parseType {other} is not allowed"))),
            None => {}
        }
        let attributes = self.attribute_properties()?;
        let node = match self.children.as_slice() {
            [] => {
                if let Some(uri) = self.attribute("resource") {
                    return Ok((XmpValue::Uri(uri.to_owned()), attributes));
                }
                if attributes.is_empty() {
                    return Ok((XmpValue::Text(self.text.clone()), Vec::new()));
                }
                self.no_text()?;
                return Ok(qualified(attributes));
            }
            [node] => node,
            _ => return Err(bad(format!("{} contains more than one element", self.name))),
        };
        self.no_text()?;
        if !attributes.is_empty() {
            return Err(bad(format!("{} has attributes and an element", self.name)));
        }
        let array = match (&*node.namespace, node.name.as_str()) {
            (RDF, "Bag") => XmpValue::Bag,
            (RDF, "Seq") => XmpValue::Sequence,
            (RDF, "Alt") => XmpValue::Alternatives,
            _ => {
                let mut fields = node.attribute_properties()?;
                if !node.is(RDF, "Description") {
                    fields.push(node.type_property());
                }
                fields.extend(node.fields()?);
                return Ok(qualified(fields));
            }
        };
        node.no_text()?;
        let mut items = Vec::with_capacity(node.children.len());
        for child in &node.children {
            if !child.is(RDF, "li") {
                return Err(bad(format!("an array contains {}", child.name)));
            }
            let (value, qualifiers) = child.value()?;
            items.push(XmpItem { value, qualifiers });
        }
        Ok((array(items), Vec::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "http://ns.example.org/a/";

    fn rdf(content: &str) -> Result<Xmp> {
        Xmp::parse(&format!(
            "<rdf:RDF xmlns:rdf='{RDF}' xmlns:a='{NS}' xmlns:dc='{DC}' xmlns:xmp='{XMP}' xmlns:pdf='{PDF}'>{content}</rdf:RDF>"
        ))
    }

    fn property(name: &str, value: impl Into<XmpValue>) -> XmpProperty {
        XmpProperty::new(NS, name, value).unwrap()
    }

    /// The same structure in all forms of RDF that XMP allows.
    #[test]
    fn forms_of_structures() {
        let expected = property("s", XmpValue::Structure(vec![property("x", "1"), property("y", "2")]));
        for form in [
            "<a:s rdf:parseType='Resource'><a:x>1</a:x><a:y>2</a:y></a:s>",
            "<a:s><rdf:Description><a:x>1</a:x><a:y>2</a:y></rdf:Description></a:s>",
            "<a:s><rdf:Description a:x='1' a:y='2'/></a:s>",
            "<a:s><rdf:Description a:x='1'><a:y>2</a:y></rdf:Description></a:s>",
            "<a:s a:x='1' a:y='2'/>",
        ] {
            let xmp = rdf(&format!("<rdf:Description rdf:about=''>{form}</rdf:Description>")).unwrap();
            assert_eq!(xmp.properties, std::slice::from_ref(&expected), "{form}");
        }
    }

    #[test]
    fn forms_of_qualifiers() {
        let expected = property("p", "v").with_qualifier(property("q", "w"));
        for form in [
            "<a:p rdf:parseType='Resource'><rdf:value>v</rdf:value><a:q>w</a:q></a:p>",
            "<a:p><rdf:Description><a:q>w</a:q><rdf:value>v</rdf:value></rdf:Description></a:p>",
            "<a:p rdf:value='v' a:q='w'/>",
        ] {
            let xmp = rdf(&format!("<rdf:Description>{form}</rdf:Description>")).unwrap();
            assert_eq!(xmp.properties, std::slice::from_ref(&expected), "{form}");
        }
        let xmp =
            rdf("<rdf:Description a:n='3'><a:u rdf:resource='urn:x'/><a:t xml:lang='de'>ja</a:t></rdf:Description>");
        let xmp = xmp.unwrap();
        assert_eq!(xmp.text(NS, "n"), Some("3"));
        assert_eq!(xmp.get(NS, "u").unwrap().value, XmpValue::Uri("urn:x".into()));
        assert_eq!(language(&xmp.get(NS, "t").unwrap().qualifiers), Some("de"));
        // An element with a type of its own.
        let xmp = rdf("<rdf:Description><a:e><a:T><a:x>1</a:x></a:T></a:e></rdf:Description>").unwrap();
        let value = &xmp.get(NS, "e").unwrap().value;
        assert_eq!(value.field(RDF, "type").unwrap().as_text(), Some("http://ns.example.org/a/T"));
        assert_eq!(value.field(NS, "x").unwrap().as_text(), Some("1"));
    }

    #[test]
    fn writing_and_reading_again() {
        let nested = XmpValue::Structure(vec![
            property("list", XmpValue::bag(["1 < 2 & \"3\"", " two\r\nlines "])),
            property("empty", ""),
        ]);
        let item = XmpItem { value: nested.clone(), qualifiers: vec![property("q", XmpValue::Uri("urn:a&b".into()))] };
        let xmp = Xmp {
            about: "uuid:1".into(),
            properties: vec![
                property("text", "Grüße €").with_qualifier(XmpProperty::new(XML, "lang", "de").unwrap()),
                property("items", XmpValue::Sequence(vec![item, XmpItem::from("plain")])),
                property("structure", nested).with_qualifier(property("note", "n")),
                XmpProperty::new("urn:other:", "é-1.x", XmpValue::localized([("x-default", "a"), ("de", "b")]))
                    .unwrap(),
                XmpProperty::new(RDF, "type", XmpValue::Uri("urn:t".into())).unwrap(),
                property("nothing", XmpValue::Alternatives(vec![])),
            ],
        };
        assert_eq!(Xmp::parse(&xmp.to_xml()).unwrap(), xmp);
        assert_eq!(Xmp::parse(&Xmp::new().to_xml()).unwrap(), Xmp::new());
        assert!(xmp.repeated().is_empty());
        let mut twice = xmp.clone();
        twice.properties.push(property("text", "again"));
        assert_eq!(twice.repeated(), ["text"]);
        assert_eq!(xmp.clone().with(property("text", "new")).properties.len(), xmp.properties.len());
    }

    #[test]
    fn texts_in_languages() {
        let title = XmpValue::localized([("x-default", "Report"), ("de-DE", "Bericht"), ("en-US", "Report")]);
        let xmp = Xmp::new().with(XmpProperty::new(DC, "title", title).unwrap());
        assert_eq!(xmp.localized(DC, "title", "de"), Some("Bericht"));
        assert_eq!(xmp.localized(DC, "title", "DE-de"), Some("Bericht"));
        assert_eq!(xmp.localized(DC, "title", "fr"), Some("Report"));
        assert_eq!(xmp.texts(DC, "title").len(), 3);
        let first = Xmp::new().with(property("a", XmpValue::bag(["one", "two"])));
        assert_eq!(first.text(NS, "a"), Some("one"));
        assert_eq!(first.text(NS, "b"), None);
    }

    #[test]
    fn known_metadata() {
        let metadata = Metadata {
            title: Some("T & <t>".into()),
            authors: vec!["A".into(), "B".into()],
            subject: Some("S".into()),
            keywords: Some("k, l".into()),
            creator_tool: Some("tool".into()),
            producer: Some("p".into()),
            created: Some(PdfDate::parse("D:20260102030405+01'00").unwrap()),
            modified: Some(PdfDate::utc(2026, 12, 15, 0, 0, 0).unwrap()),
            language: Some("en-GB".into()),
            declarations: vec![crate::metadata::WTPDF_REUSE.into()],
            trapped: Some(Trapped::False),
            properties: vec![property("other", "value"), property("list", XmpValue::bag(["x"]))],
        };
        let xmp = Xmp::from(&metadata);
        assert!(!xmp.properties.is_empty());
        assert_eq!(xmp.to_metadata(), metadata);
        let default = Xmp::from(&Metadata::default()).to_metadata();
        assert_eq!(default, Metadata { producer: Some(crate::metadata::PRODUCER.into()), ..Metadata::default() });
        // Invalid values are left out, and reported where they are asked for.
        let wrong = rdf("<rdf:Description xmp:CreateDate='yesterday' pdf:Trapped='maybe'/>").unwrap();
        assert_eq!(wrong.to_metadata(), Metadata::default());
        assert!(wrong.date(XMP, "CreateDate").is_err());
    }

    #[test]
    fn errors() {
        for (content, message) in [
            ("<rdf:Description rdf:about='a'/><rdf:Description rdf:about='b'/>", "different things"),
            ("<rdf:Description>text</rdf:Description>", "text between"),
            ("<rdf:Description><a:p>text<a:q/></a:p></rdf:Description>", "text between"),
            ("<rdf:Description><a:p><a:q/><a:r/></a:p></rdf:Description>", "more than one element"),
            ("<rdf:Description><a:p rdf:parseType='Literal'/></rdf:Description>", "parseType"),
            ("<rdf:Description><a:p rdf:ID='x'/></rdf:Description>", "rdf:ID"),
            ("<rdf:Description><a:p><rdf:Bag><a:x/></rdf:Bag></a:p></rdf:Description>", "an array contains"),
            ("<rdf:Description><p/></rdf:Description>", "no namespace"),
            ("<rdf:Description><rdf:li/></rdf:Description>", "not a property"),
            ("<rdf:Description><b:p/></rdf:Description>", "prefix b"),
            ("<rdf:Description><a:p a:x='1'><rdf:Bag/></a:p></rdf:Description>", "attributes and an element"),
        ] {
            let error = rdf(content).unwrap_err();
            assert!(error.message.contains(message), "{content}: {error}");
        }
        for (xml, message) in
            [("", "empty"), ("<a/>", "no rdf:RDF"), ("<!DOCTYPE a><a/>", "declaration"), ("<a", "attribute")]
        {
            let error = Xmp::parse(xml).unwrap_err();
            assert!(error.message.contains(message) || message == "attribute", "{xml}: {error}");
        }
        let deep = format!("{}{}", "<a>".repeat(100), "</a>".repeat(100));
        assert_eq!(Xmp::parse(&deep).unwrap_err().kind, ErrorKind::LimitExceeded);
        for (namespace, name) in [("", "a"), ("a b", "a"), (NS, "1a"), (NS, "a:b"), (NS, ""), (RDF, "li"), (XML, "x")] {
            assert!(XmpProperty::new(namespace, name, "").is_err(), "{namespace} {name}");
        }
    }

    /// Prefixes are local to the elements that declare them.
    #[test]
    fn scopes() {
        let xmp = rdf(&format!(
            "<rdf:Description><b:p xmlns:b='urn:1'>1</b:p><b:p xmlns:b='urn:2'>2</b:p>\
             <p xmlns='{NS}' x='ignored'>3</p></rdf:Description>"
        ));
        let xmp = xmp.unwrap();
        assert_eq!(xmp.text("urn:1", "p"), Some("1"));
        assert_eq!(xmp.text("urn:2", "p"), Some("2"));
        assert_eq!(xmp.text(NS, "p"), Some("3"));
    }
}
