//! Document metadata (ISO 32000-2 14.3): an XMP metadata stream (14.3.2,
//! ISO 16684-1) written natively, plus the document information dictionary
//! entries PDF 2.0 still allows (CreationDate, ModDate; 14.3.3).

use crate::production::Trapped;
use crate::xmp::{PACKET_START, XmpProperty, write_description};
use telchar_syntax::{Dictionary, Object, PdfDate, encode_text_string};
use std::fmt::Write as _;

/// Document-level metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    /// `dc:title`.
    pub title: Option<String>,
    /// `dc:creator` (ordered list of authors).
    pub authors: Vec<String>,
    /// `dc:description`.
    pub subject: Option<String>,
    /// `pdf:Keywords`.
    pub keywords: Option<String>,
    /// `xmp:CreatorTool`: the application that created the original document.
    pub creator_tool: Option<String>,
    /// `pdf:Producer`: the PDF writer. Defaults to [`PRODUCER`].
    pub producer: Option<String>,
    /// `xmp:CreateDate` and Info `CreationDate`.
    pub created: Option<PdfDate>,
    /// `xmp:ModifyDate`, `xmp:MetadataDate` and Info `ModDate`.
    pub modified: Option<PdfDate>,
    /// `dc:language` and the catalog `Lang` entry (a BCP 47 tag, 14.9.2).
    pub language: Option<String>,
    /// PDF Declarations (`pdfd:conformsTo` URIs), for example
    /// [`WTPDF_ACCESSIBILITY`]. A declaration is the author's statement;
    /// Telchar does not verify it.
    pub declarations: Vec<String>,
    /// `pdf:Trapped`: whether the document includes traps (14.11.6). Files
    /// before PDF 2.0 also have it in the information dictionary.
    pub trapped: Option<Trapped>,
    /// Properties other than those above, for example of an organisation.
    pub properties: Vec<XmpProperty>,
}

/// Declaration of the Well-Tagged PDF 1.0 conformance level for reuse (6.1.2,
/// as corrected by PDF Association erratum 395: no slash before `#`).
pub const WTPDF_REUSE: &str = "http://pdfa.org/declarations/wtpdf#reuse1.0";
/// Declaration of the Well-Tagged PDF 1.0 conformance level for accessibility
/// (6.1.3, erratum 395).
pub const WTPDF_ACCESSIBILITY: &str = "http://pdfa.org/declarations/wtpdf#accessibility1.0";

/// The producer name written when none is given.
pub const PRODUCER: &str = concat!("Telchar ", env!("CARGO_PKG_VERSION"));

/// Escapes text for XML character data and attribute values. Characters
/// that XML 1.0 does not allow are dropped.
#[must_use]
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // A reader would turn it into a line feed.
            '\r' => out.push_str("&#xD;"),
            '\t' | '\n' => out.push(c),
            '\u{0}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}' => {}
            _ => out.push(c),
        }
    }
    out
}

impl Metadata {
    /// The XMP packet (ISO 16684-1) for these values.
    #[must_use]
    pub fn to_xmp(&self) -> String {
        let mut x = String::from(PACKET_START);
        x.push_str(
            "<rdf:Description rdf:about=\"\"\n  xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n  \
             xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n  xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">\n\
             <dc:format>application/pdf</dc:format>\n",
        );
        let alt = |x: &mut String, tag: &str, v: &str| {
            let _ = writeln!(
                x,
                "<{tag}><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></{tag}>",
                xml_escape(v)
            );
        };
        if let Some(t) = &self.title {
            alt(&mut x, "dc:title", t);
        }
        if !self.authors.is_empty() {
            x.push_str("<dc:creator><rdf:Seq>");
            for a in &self.authors {
                let _ = write!(x, "<rdf:li>{}</rdf:li>", xml_escape(a));
            }
            x.push_str("</rdf:Seq></dc:creator>\n");
        }
        if let Some(s) = &self.subject {
            alt(&mut x, "dc:description", s);
        }
        if let Some(l) = &self.language {
            let _ = writeln!(x, "<dc:language><rdf:Bag><rdf:li>{}</rdf:li></rdf:Bag></dc:language>", xml_escape(l));
        }
        if let Some(k) = &self.keywords {
            let _ = writeln!(x, "<pdf:Keywords>{}</pdf:Keywords>", xml_escape(k));
        }
        let _ =
            writeln!(x, "<pdf:Producer>{}</pdf:Producer>", xml_escape(self.producer.as_deref().unwrap_or(PRODUCER)));
        if let Some(trapped) = self.trapped {
            let _ = writeln!(x, "<pdf:Trapped>{}</pdf:Trapped>", trapped.name());
        }
        if let Some(c) = &self.creator_tool {
            let _ = writeln!(x, "<xmp:CreatorTool>{}</xmp:CreatorTool>", xml_escape(c));
        }
        if let Some(d) = &self.created {
            let _ = writeln!(x, "<xmp:CreateDate>{}</xmp:CreateDate>", d.to_iso8601());
        }
        if let Some(d) = &self.modified {
            let _ = writeln!(x, "<xmp:ModifyDate>{}</xmp:ModifyDate>", d.to_iso8601());
            let _ = writeln!(x, "<xmp:MetadataDate>{}</xmp:MetadataDate>", d.to_iso8601());
        }
        if !self.declarations.is_empty() {
            x.push_str("<pdfd:declarations xmlns:pdfd=\"http://pdfa.org/declarations/\"><rdf:Bag>\n");
            for d in &self.declarations {
                let _ = writeln!(
                    x,
                    "<rdf:li rdf:parseType=\"Resource\"><pdfd:conformsTo>{}</pdfd:conformsTo></rdf:li>",
                    xml_escape(d)
                );
            }
            x.push_str("</rdf:Bag></pdfd:declarations>\n");
        }
        x.push_str("</rdf:Description>\n");
        if !self.properties.is_empty() {
            write_description(&mut x, "", &self.properties);
        }
        x.push_str("</rdf:RDF>\n</x:xmpmeta>\n");
        // Padding lets tools update the packet in place.
        for _ in 0..20 {
            x.push_str(&" ".repeat(99));
            x.push('\n');
        }
        x.push_str("<?xpacket end=\"w\"?>");
        x
    }

    /// The document information dictionary with only the entries PDF 2.0
    /// does not deprecate (14.3.3), or `None` when there are no dates.
    #[must_use]
    pub fn info_dictionary(&self) -> Option<Dictionary> {
        if self.created.is_none() && self.modified.is_none() {
            return None;
        }
        let mut d = Dictionary::new();
        if let Some(c) = &self.created {
            d.set("CreationDate", c.to_pdf_string());
        }
        if let Some(m) = &self.modified {
            d.set("ModDate", m.to_pdf_string());
        }
        Some(d)
    }

    /// The catalog `Lang` value, if a language is set.
    #[must_use]
    pub fn lang(&self) -> Option<Object> {
        self.language.as_deref().map(|l| Object::String(encode_text_string(l)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_escaping() {
        assert_eq!(xml_escape("a<b>&\"c'\u{1}"), "a&lt;b&gt;&amp;&quot;c&apos;");
    }

    #[test]
    fn xmp_contains_values() {
        let m = Metadata {
            title: Some("Bericht & <Analyse>".into()),
            authors: vec!["A. Autor".into(), "B. Bauer".into()],
            language: Some("de-DE".into()),
            created: Some(PdfDate::utc(2026, 12, 15, 10, 0, 0).unwrap()),
            ..Metadata::default()
        };
        let x = m.to_xmp();
        assert!(x.starts_with("<?xpacket begin=\"\u{FEFF}\""));
        assert!(x.ends_with("<?xpacket end=\"w\"?>"));
        assert!(x.contains("Bericht &amp; &lt;Analyse&gt;"));
        assert!(x.contains("<rdf:li>A. Autor</rdf:li><rdf:li>B. Bauer</rdf:li>"));
        assert!(x.contains("<xmp:CreateDate>2026-12-15T10:00:00Z</xmp:CreateDate>"));
        assert!(x.contains(PRODUCER));
        let info = m.info_dictionary().unwrap();
        assert_eq!(info.len(), 1);
        assert!(Metadata::default().info_dictionary().is_none());
    }
}
