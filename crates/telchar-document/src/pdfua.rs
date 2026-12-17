//! PDF/UA-2 (ISO 14289-2:2024): files that are accessible.
//!
//! The rules for the content are those of Well-Tagged PDF 1.0 for
//! accessibility, which has the same clauses with the same numbers and is
//! freely available; see [`Document::check_wtpdf`]. Added is the
//! identification in the metadata. The text of ISO 14289-2 was not at hand.
//! Many requirements need human judgement: whether the tags fit to what is
//! seen, or an alternative text to its picture. A file without messages can
//! therefore still fail the standard.

use crate::builder::DocumentBuilder;
use crate::metadata::Metadata;
use crate::reader::Document;
use crate::structure::err;
use crate::wtpdf::WtpdfLevel;
use crate::xmp::XmpProperty;
use telchar_file::{Diagnostic, Version};
use telchar_syntax::Result;

const PDFUA_ID: &str = "http://www.aiim.org/pdfua/ns/id/";

const IDENTIFICATION: &str = "PDF/UA-2 identification";

impl DocumentBuilder {
    /// A document that follows PDF/UA-2 (see the [module](crate::pdfua)).
    ///
    /// The metadata shall have a title, which viewers show in place of the
    /// file name, and a language. All content has to be tagged or an
    /// artifact. [`DocumentBuilder::finish`] examines the file with
    /// [`Document::check_pdfua`] and returns an error instead of a file if
    /// there is any message.
    pub fn pdf_ua2(metadata: &Metadata) -> Result<Self> {
        let mut doc = Self::new();
        doc.set_metadata(metadata)?;
        doc.follow_pdf_ua2()?;
        Ok(doc)
    }

    /// Makes a document that has metadata follow PDF/UA-2 as well as, for
    /// example, PDF/A-4.
    pub fn follow_pdf_ua2(&mut self) -> Result<()> {
        if self.version() < Version::PDF_2_0 {
            return Err(err("PDF/UA-2 is based on PDF 2.0"));
        }
        let Some(metadata) = self.metadata.clone().map(|(_, metadata)| metadata) else {
            return Err(err("PDF/UA-2 needs metadata with a title and a language"));
        };
        let is_empty = |text: &Option<String>| text.as_ref().is_none_or(|t| t.trim().is_empty());
        if is_empty(&metadata.title) || is_empty(&metadata.language) {
            return Err(err("the metadata of PDF/UA-2 shall have a title and a language"));
        }
        self.pdfua = true;
        self.set_display_doc_title();
        self.set_metadata(&metadata)
    }
}

/// The metadata of a file that follows PDF/UA-2.
pub(crate) fn identified(metadata: &Metadata) -> Result<Metadata> {
    let mut metadata = metadata.clone();
    metadata.properties.retain(|p| p.namespace() != PDFUA_ID);
    metadata.properties.push(XmpProperty::new(PDFUA_ID, "part", "2")?);
    metadata.properties.push(XmpProperty::new(PDFUA_ID, "rev", "2024")?);
    Ok(metadata)
}

/// Checks a file of [`DocumentBuilder::pdf_ua2`].
pub(crate) fn require(bytes: &[u8]) -> Result<()> {
    let found = Document::open(bytes)?.check_pdfua();
    let messages: Vec<String> = found.iter().map(|d| format!("{}: {}", d.clause, d.message)).collect();
    if messages.is_empty() { Ok(()) } else { Err(err(messages.join("; "))) }
}

impl Document<'_> {
    /// The part of PDF/UA that the metadata claim to follow. Whether the
    /// claim is true is another question.
    #[must_use]
    pub fn pdfua_part(&self) -> Option<u32> {
        self.xmp().ok()??.text(PDFUA_ID, "part")?.parse().ok()
    }

    /// Checks what a program can find out about PDF/UA-2 (see the
    /// [module](crate::pdfua)): the rules of [`Document::check_wtpdf`] for
    /// accessibility, which include those of [`Document::check`], and the
    /// identification.
    #[must_use]
    pub fn check_pdfua(&self) -> Vec<Diagnostic> {
        let mut out = self.check_wtpdf(WtpdfLevel::Accessibility);
        let mut push = |message: String| out.push(Diagnostic { clause: IDENTIFICATION, message });
        match self.xmp() {
            Ok(Some(xmp)) => {
                for (name, expected) in [("part", "2"), ("rev", "2024")] {
                    match xmp.text(PDFUA_ID, name) {
                        Some(value) if value == expected => {}
                        Some(value) => push(format!("pdfuaid:{name} is {value:?}, not {expected}")),
                        None => push(format!("the metadata shall contain pdfuaid:{name}")),
                    }
                }
                let text = self.metadata_xml().ok().flatten().unwrap_or_default();
                if crate::pdfa::prefixes_of(&text, PDFUA_ID).iter().any(|p| *p != "pdfuaid") {
                    push("the prefix of the identification shall be pdfuaid".into());
                }
            }
            Ok(None) => push("the catalog shall have a metadata stream".into()),
            Err(e) => push(format!("the metadata cannot be read: {}", e.message)),
        }
        out
    }
}
