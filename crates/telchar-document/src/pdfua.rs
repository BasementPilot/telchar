//! PDF/UA (ISO 14289): files that are accessible.
//!
//! - PDF/UA-1 follows PDF 1.7. The rules are those of the validation profile
//!   of veraPDF, which has the ones that a program can check; the text of
//!   ISO 14289-1 was not at hand, so messages name a subject instead of a
//!   clause.
//! - PDF/UA-2 (2024) follows PDF 2.0. Its rules for the content are those of
//!   Well-Tagged PDF 1.0 for accessibility, which has the same clauses with
//!   the same numbers and is freely available; see
//!   [`Document::check_wtpdf`]. Added is the identification in the metadata.
//!   The text of ISO 14289-2 was not at hand either.
//!
//! A file can only follow one of them, since they need different versions of
//! PDF. Many requirements need human judgement: whether the tags fit to what
//! is seen, or an alternative text to its picture. A file without messages
//! can therefore still fail the standard.

use crate::builder::DocumentBuilder;
use crate::metadata::Metadata;
use crate::reader::Document;
use crate::structure::err;
use crate::wtpdf::WtpdfLevel;
use crate::xmp::XmpProperty;
use telchar_file::{Diagnostic, Version};
use telchar_syntax::Result;

const PDFUA_ID: &str = "http://www.aiim.org/pdfua/ns/id/";

impl DocumentBuilder {
    /// A document that follows PDF/UA-1, with PDF 1.7 (see the
    /// [module](crate::pdfua)).
    ///
    /// The metadata shall have a title, which viewers show in place of the
    /// file name, and a language. All content has to be tagged or an
    /// artifact. Structure types that are new in PDF 2.0 get an entry in the
    /// role map, for example `Strong` stands for `Span`, and notes get
    /// identifiers. [`DocumentBuilder::finish`] examines the file with
    /// [`Document::check_pdfua1`] and returns an error instead of a file if
    /// there is any message.
    pub fn pdf_ua1(metadata: &Metadata) -> Result<Self> {
        let mut doc = Self::with_version(Version::PDF_1_7);
        doc.set_metadata(metadata)?;
        doc.follow_pdf_ua1()?;
        Ok(doc)
    }

    /// Makes a document that has metadata follow PDF/UA-1 as well as, for
    /// example, PDF/A-3.
    pub fn follow_pdf_ua1(&mut self) -> Result<()> {
        if self.version() >= Version::PDF_2_0 || self.version() < (Version { major: 1, minor: 4 }) {
            return Err(err("PDF/UA-1 is based on PDF 1.7, and tags need at least PDF 1.4"));
        }
        self.follow_pdf_ua(1)
    }

    /// A document that follows PDF/UA-2 (see the [module](crate::pdfua)).
    ///
    /// The metadata shall have a title, which viewers show in place of the
    /// file name, and a language. All content has to be tagged or an
    /// artifact. [`DocumentBuilder::finish`] examines the file with
    /// [`Document::check_pdfua2`] and returns an error instead of a file if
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
        self.follow_pdf_ua(2)
    }

    fn follow_pdf_ua(&mut self, part: u8) -> Result<()> {
        let Some(metadata) = self.metadata.clone().map(|(_, metadata)| metadata) else {
            return Err(err(format!("PDF/UA-{part} needs metadata with a title and a language")));
        };
        let is_empty = |text: &Option<String>| text.as_ref().is_none_or(|t| t.trim().is_empty());
        if is_empty(&metadata.title) || is_empty(&metadata.language) {
            return Err(err(format!("the metadata of PDF/UA-{part} shall have a title and a language")));
        }
        self.pdfua = Some(part);
        self.set_display_doc_title();
        self.set_metadata(&metadata)
    }
}

/// The metadata of a file that follows a part of PDF/UA.
pub(crate) fn identified(metadata: &Metadata, part: u8) -> Result<Metadata> {
    let mut metadata = metadata.clone();
    metadata.properties.retain(|p| p.namespace() != PDFUA_ID);
    metadata.properties.push(XmpProperty::new(PDFUA_ID, "part", part.to_string())?);
    if part == 2 {
        metadata.properties.push(XmpProperty::new(PDFUA_ID, "rev", "2024")?);
    }
    Ok(metadata)
}

/// Checks a file of [`DocumentBuilder::pdf_ua1`] or
/// [`DocumentBuilder::pdf_ua2`].
pub(crate) fn require(bytes: &[u8], part: u8) -> Result<()> {
    let doc = Document::open(bytes)?;
    let found = if part == 1 { doc.check_pdfua1() } else { doc.check_pdfua2() };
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

    /// Checks the document against the part of PDF/UA that it claims to
    /// follow: [`Document::check_pdfua1`] or [`Document::check_pdfua2`].
    /// Without a claim, the version of PDF decides.
    #[must_use]
    pub fn check_pdfua(&self) -> Vec<Diagnostic> {
        let is_first = match self.pdfua_part() {
            Some(part @ (1 | 2)) => part == 1,
            _ => self.file().header_version() < Version::PDF_2_0,
        };
        if is_first { self.check_pdfua1() } else { self.check_pdfua2() }
    }

    /// Checks what a program can find out about PDF/UA-2 (see the
    /// [module](crate::pdfua)): the rules of [`Document::check_wtpdf`] for
    /// accessibility, which include those of [`Document::check`], and the
    /// identification.
    #[must_use]
    pub fn check_pdfua2(&self) -> Vec<Diagnostic> {
        let mut out = self.check_wtpdf(WtpdfLevel::Accessibility);
        let messages = self.pdfua_identification(&[("part", "2"), ("rev", "2024")]);
        out.extend(messages.into_iter().map(|message| Diagnostic { clause: "PDF/UA-2 identification", message }));
        out
    }

    /// Compares the identification in the metadata with what is expected.
    pub(crate) fn pdfua_identification(&self, expected: &[(&str, &str)]) -> Vec<String> {
        let xmp = match self.xmp() {
            Ok(Some(xmp)) => xmp,
            Ok(None) => return vec!["the catalog shall have a metadata stream".into()],
            Err(e) => return vec![format!("the metadata cannot be read: {}", e.message)],
        };
        let mut out = Vec::new();
        for (name, expected) in expected {
            match xmp.text(PDFUA_ID, name) {
                Some(value) if value == *expected => {}
                Some(value) => out.push(format!("pdfuaid:{name} is {value:?}, not {expected}")),
                None => out.push(format!("the metadata shall contain pdfuaid:{name}")),
            }
        }
        let text = self.metadata_xml().ok().flatten().unwrap_or_default();
        if crate::pdfa::prefixes_of(&text, PDFUA_ID).iter().any(|p| *p != "pdfuaid") {
            out.push("the prefix of the identification shall be pdfuaid".into());
        }
        out
    }
}
