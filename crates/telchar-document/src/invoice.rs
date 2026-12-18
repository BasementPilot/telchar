//! Electronic invoices that people and programs can read: ZUGFeRD, also
//! called Factur-X. The invoice is a PDF/A-3 or PDF/A-4f file, and the same
//! invoice as XML is attached to it.
//!
//! The application makes the XML. Telchar attaches it, writes the metadata
//! that belong to it and finds it in other files, but does not examine
//! amounts, taxes or codes. The rules are those of Factur-X 1.10 (ZUGFeRD
//! 2.6); see ADR 0037.

use crate::attachment::{AttachedFile, FileEntry, Relationship};
use crate::builder::DocumentBuilder;
use crate::content_use::Visitor;
use crate::metadata::Metadata;
use crate::pdfa::PdfaLevel;
use crate::reader::Document;
use crate::structure::err;
use crate::xml::{Token, XmlReader};
use crate::xmp::{Xmp, XmpProperty, XmpValue};
use crate::xmp_schema::{EXTENSION, SCHEMA, XmpCategory, XmpSchema};
use std::collections::BTreeSet;
use telchar_file::Diagnostic;
use telchar_syntax::{Dictionary, Object, ObjectId, PdfDate, Result};

/// The namespace of the metadata. The number sign belongs to it.
pub(crate) const FACTUR_X: &str = "urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#";
/// That of ZUGFeRD 2.0, which is deprecated.
pub(crate) const ZUGFERD_2_0: &str = "urn:zugferd:pdfa:CrossIndustryDocument:invoice:1p0#";

const FILE_NAMES: [&str; 3] = ["factur-x.xml", "xrechnung.xml", "zugferd-invoice.xml"];

const CONTAINER: &str = "ZUGFeRD file";
const METADATA: &str = "ZUGFeRD metadata";
const ATTACHMENT: &str = "ZUGFeRD attachment";
const CONTENT: &str = "ZUGFeRD XML";
const PAGES: &str = "ZUGFeRD pages";
const CLAUSE: &str = "14.13";

/// How much of an invoice the XML contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum InvoiceProfile {
    /// Only what is needed to book the invoice. Under the German VAT law,
    /// this is not an electronic invoice.
    Minimum,
    /// Without the items. Under the German VAT law, this is not an electronic
    /// invoice.
    BasicWl,
    /// With the most common data of the items.
    Basic,
    /// Everything that the European standard EN 16931 knows.
    En16931,
    /// More than EN 16931, for example several deliveries in one invoice.
    Extended,
    /// An invoice of the German standard `XRechnung`, for authorities.
    XRechnung,
}

impl InvoiceProfile {
    const ALL: [Self; 6] = [Self::Minimum, Self::BasicWl, Self::Basic, Self::En16931, Self::Extended, Self::XRechnung];

    /// The name in the metadata (`fx:ConformanceLevel`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Minimum => "MINIMUM",
            Self::BasicWl => "BASIC WL",
            Self::Basic => "BASIC",
            Self::En16931 => "EN 16931",
            Self::Extended => "EXTENDED",
            Self::XRechnung => "XRECHNUNG",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    /// The name of the attached file.
    #[must_use]
    pub fn file_name(self) -> &'static str {
        if self == Self::XRechnung { "xrechnung.xml" } else { "factur-x.xml" }
    }

    /// Whether the relationship between the XML and the pages is one that the
    /// profile permits. In Germany, only `Alternative` is permitted for the
    /// profiles from BASIC on.
    #[must_use]
    pub fn permits(self, relationship: &Relationship) -> bool {
        match self {
            Self::Minimum | Self::BasicWl => *relationship == Relationship::Data,
            Self::XRechnung => *relationship == Relationship::Alternative,
            _ => matches!(relationship, Relationship::Alternative | Relationship::Source | Relationship::Data),
        }
    }

    /// The profile and, for `XRechnung`, the version that the XML states
    /// (BT-24).
    fn from_guideline(text: &str) -> Option<(Self, Option<&str>)> {
        const EN: &str = "urn:cen.eu:en16931:2017";
        let simple = match text {
            "urn:factur-x.eu:1p0:minimum" | "urn:zugferd.de:2p0:minimum" => Some(Self::Minimum),
            "urn:factur-x.eu:1p0:basicwl" | "urn:zugferd.de:2p0:basicwl" => Some(Self::BasicWl),
            EN => Some(Self::En16931),
            _ => None,
        };
        if let Some(profile) = simple {
            return Some((profile, None));
        }
        let rest = text.strip_prefix(EN)?;
        match rest.strip_prefix("#compliant#").or_else(|| rest.strip_prefix("#conformant#"))? {
            "urn:factur-x.eu:1p0:basic" | "urn:zugferd.de:2p0:basic" => Some((Self::Basic, None)),
            "urn:factur-x.eu:1p0:extended" | "urn:zugferd.de:2p0:extended" => Some((Self::Extended, None)),
            // The extension of XRechnung names the standard before itself.
            other => {
                let (start, version) = other.rsplit_once("xrechnung_")?;
                let is_known = start.starts_with("urn:xeinkauf.de:kosit:") || start.starts_with("urn:xoev-de:kosit:");
                let is_number = version.split('.').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
                (is_known && is_number).then_some((Self::XRechnung, Some(version)))
            }
        }
    }
}

impl std::fmt::Display for InvoiceProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// An invoice to attach with [`DocumentBuilder::set_invoice`].
#[derive(Debug, Clone, PartialEq)]
pub struct Invoice {
    xml: Vec<u8>,
    modified: PdfDate,
    profile: InvoiceProfile,
    version: String,
    relationship: Relationship,
    is_german: bool,
}

impl Invoice {
    /// An invoice of the syntax UN/CEFACT Cross Industry Invoice. The XML
    /// states its profile itself. `modified` is when it was last changed.
    pub fn new(xml: impl Into<Vec<u8>>, modified: PdfDate) -> Result<Self> {
        let xml = xml.into();
        let content = Content::read(&xml)?;
        let is_german = content.is_between("DE");
        let guideline = content.guideline.ok_or_else(|| err("the XML of the invoice does not state its profile"))?;
        let (profile, version) = InvoiceProfile::from_guideline(&guideline)
            .ok_or_else(|| err(format!("the XML of the invoice states the unknown profile {guideline:?}")))?;
        let version = version.unwrap_or("1.0").to_owned();
        let relationship = match profile {
            InvoiceProfile::Minimum | InvoiceProfile::BasicWl => Relationship::Data,
            _ => Relationship::Alternative,
        };
        Ok(Self { xml, modified, profile, version, relationship, is_german })
    }

    /// The profile that the XML states.
    #[must_use]
    pub fn profile(&self) -> InvoiceProfile {
        self.profile
    }

    /// Sets how the XML relates to the pages. France permits `Source` and
    /// `Data` for the profiles BASIC, EN 16931 and EXTENDED; the default
    /// `Alternative` is right everywhere, and the only one for an invoice
    /// between German parties.
    pub fn with_relationship(mut self, relationship: Relationship) -> Result<Self> {
        if let Some(message) = unfit_relationship(self.profile, &relationship, self.is_german) {
            return Err(err(message));
        }
        self.relationship = relationship;
        Ok(self)
    }

    /// The metadata of a file with this invoice.
    pub(crate) fn identified(&self, metadata: &Metadata) -> Result<Metadata> {
        let mut metadata = metadata.clone();
        metadata.properties.retain(|p| p.namespace() != FACTUR_X);
        for (name, value) in [
            ("DocumentType", "INVOICE"),
            ("DocumentFileName", self.profile.file_name()),
            ("Version", &self.version),
            ("ConformanceLevel", self.profile.name()),
        ] {
            metadata.properties.push(XmpProperty::new(FACTUR_X, name, value)?);
        }
        if !is_described(&Xmp::from(&metadata)) {
            crate::xmp_schema::describe(&mut metadata, &[schema()])?;
        }
        Ok(metadata)
    }
}

/// The description of the metadata, which PDF/A-3 demands. The meanings are
/// not prescribed, only the names.
fn schema() -> XmpSchema {
    let external = XmpCategory::External;
    XmpSchema::new("Factur-X PDFA Extension Schema", FACTUR_X, "fx")
        .with("DocumentType", "Text", external, "What the document is")
        .with("DocumentFileName", "Text", external, "The name of the attached file with the XML")
        .with("Version", "Text", external, "The version of the specification of the XML")
        .with("ConformanceLevel", "Text", external, "The profile of the XML")
}

/// Whether the metadata describe the namespace of the invoice.
fn is_described(xmp: &Xmp) -> bool {
    let schemas = xmp.get(EXTENSION, "schemas").map(|p| p.value.items()).unwrap_or_default();
    let namespace =
        |value: &XmpValue| value.field(SCHEMA, "namespaceURI").and_then(XmpValue::as_text) == Some(FACTUR_X);
    schemas.iter().any(|item| namespace(&item.value))
}

/// The text of an XML file in UTF-8 or UTF-16 (XML 1.0, 4.3.3).
fn decode(xml: &[u8]) -> Result<String> {
    let units = |from: fn([u8; 2]) -> u16| -> Result<String> {
        let (pairs, []) = xml[2..].as_chunks::<2>() else { return Err(err("the XML ends within a character")) };
        let units = pairs.iter().map(|&pair| from(pair));
        char::decode_utf16(units).collect::<std::result::Result<_, _>>().map_err(|_| err("the XML is not valid UTF-16"))
    };
    match xml {
        [0xFE, 0xFF, ..] => units(u16::from_be_bytes),
        [0xFF, 0xFE, ..] => units(u16::from_le_bytes),
        _ => {
            let text = std::str::from_utf8(xml).map_err(|_| err("the XML is neither UTF-8 nor UTF-16"))?;
            Ok(text.strip_prefix('\u{FEFF}').unwrap_or(text).to_owned())
        }
    }
}

/// What is read of the XML. Missing and empty values are `None`.
#[derive(Default)]
struct Content {
    /// The identifier of the specification that the invoice follows (BT-24).
    guideline: Option<String>,
    /// The countries of the seller (BT-40) and the buyer (BT-55).
    seller: Option<String>,
    buyer: Option<String>,
}

impl Content {
    /// Other documents than invoices are errors.
    fn read(xml: &[u8]) -> Result<Self> {
        const ROOT: &str = "CrossIndustryInvoice";
        let text = decode(xml)?;
        let mut reader = XmlReader::new(&text, "the invoice", CLAUSE);
        let mut open: Vec<String> = Vec::new();
        let mut out = Self::default();
        // The whole text is read, so that damaged files are noticed.
        while let Some(token) = reader.next()? {
            match token {
                Token::Start(name, _) => {
                    if open.is_empty() && name != ROOT {
                        return Err(err(format!("the XML is no Cross Industry Invoice, but {name:?}")));
                    }
                    open.push(name);
                }
                Token::End => {
                    open.pop();
                }
                Token::Text(text) => {
                    let path: Vec<&str> = open.iter().skip(1).map(String::as_str).collect();
                    let field = match path.as_slice() {
                        ["ExchangedDocumentContext", "GuidelineSpecifiedDocumentContextParameter", "ID"] => {
                            &mut out.guideline
                        }
                        [
                            "SupplyChainTradeTransaction",
                            "ApplicableHeaderTradeAgreement",
                            party @ ("SellerTradeParty" | "BuyerTradeParty"),
                            "PostalTradeAddress",
                            "CountryID",
                        ] => {
                            if *party == "SellerTradeParty" {
                                &mut out.seller
                            } else {
                                &mut out.buyer
                            }
                        }
                        _ => continue,
                    };
                    field.get_or_insert_default().push_str(&text);
                }
            }
        }
        for field in [&mut out.guideline, &mut out.seller, &mut out.buyer] {
            *field = field.take().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
        }
        Ok(out)
    }

    /// Whether both parties are in the country.
    fn is_between(&self, country: &str) -> bool {
        [&self.seller, &self.buyer].iter().all(|c| c.as_deref() == Some(country))
    }
}

/// Why a relationship is not permitted (6.2.2, BR-HYBRID-11).
fn unfit_relationship(profile: InvoiceProfile, relationship: &Relationship, is_german: bool) -> Option<String> {
    let found = relationship.name();
    if !profile.permits(relationship) {
        return Some(format!("the relationship {found} is not permitted for the profile {profile}"));
    }
    let is_small = matches!(profile, InvoiceProfile::Minimum | InvoiceProfile::BasicWl);
    (is_german && !is_small && *relationship != Relationship::Alternative).then(|| {
        format!("the relationship shall be Alternative for the profile {profile} between German parties, not {found}")
    })
}

impl DocumentBuilder {
    /// Makes the document an electronic invoice (ZUGFeRD, Factur-X): attaches
    /// the XML and writes the metadata.
    ///
    /// The document shall be one of [`DocumentBuilder::pdf_a`] for PDF/A-3 or
    /// PDF/A-4f, and shall show the same invoice on its pages, as text.
    /// PDF/A-3 is the better choice if the receiver is not known: the
    /// specification permits PDF/A-4f, but some programs reject it.
    /// [`DocumentBuilder::finish`] examines the file by the rules of
    /// [`Document::check_invoice`], too, and refuses what is a warning there
    /// for existing files. Only that a profile is no electronic invoice in
    /// Germany, and how other forms of the invoice should be named, is left
    /// to `check_invoice`.
    pub fn set_invoice(&mut self, invoice: &Invoice) -> Result<()> {
        if !matches!(self.pdfa, Some(PdfaLevel::A3b | PdfaLevel::A3u | PdfaLevel::A4f)) {
            return Err(err("an electronic invoice shall be a PDF/A-3 or PDF/A-4f file, see DocumentBuilder::pdf_a"));
        }
        if self.invoice.is_some() {
            return Err(err("a document shall only contain one electronic invoice"));
        }
        let name = invoice.profile.file_name();
        let file = AttachedFile::embedded(name, invoice.xml.clone())
            .with_media_type("text/xml")
            .with_description("The invoice as XML")
            .with_relationship(invoice.relationship.clone())
            .with_modified(invoice.modified);
        let file = self.add_file(&file)?;
        self.attach_file(name, file)?;
        self.associate_file(file)?;
        self.invoice = Some(invoice.clone());
        // The metadata of pdf_a are written again with those of the invoice.
        let metadata = self.metadata.as_ref().map(|(_, metadata)| metadata.clone()).unwrap_or_default();
        self.set_metadata(&metadata)
    }
}

/// Checks a file of [`DocumentBuilder::set_invoice`].
pub(crate) fn require(bytes: &[u8]) -> Result<()> {
    let report = Document::open(bytes)?.examine_invoice(true);
    let all = report.problems.iter().chain(&report.warnings);
    let messages: Vec<String> = all.map(|d| format!("{}: {}", d.clause, d.message)).collect();
    if messages.is_empty() { Ok(()) } else { Err(err(messages.join("; "))) }
}

/// The electronic invoice in a file, see [`Document::invoice`].
#[derive(Debug, Clone, PartialEq)]
pub struct InvoiceFile {
    /// The XML as it is in the file.
    pub xml: Vec<u8>,
    /// The attached file.
    pub file: FileEntry,
    /// The profile that the metadata state; if they state none that is
    /// known, that of the XML.
    pub profile: Option<InvoiceProfile>,
    /// The version of the specification of the XML that the metadata state.
    pub version: Option<String>,
}

/// What [`Document::check_invoice`] found out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InvoiceReport {
    /// What breaks a rule.
    pub problems: Vec<Diagnostic>,
    /// What should be different. The invoice can still be used.
    pub warnings: Vec<Diagnostic>,
}

impl InvoiceReport {
    /// Whether there are neither problems nor warnings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.problems.is_empty() && self.warnings.is_empty()
    }
}

/// An attached file and where the document lists it.
struct Candidate {
    entry: FileEntry,
    is_attached: bool,
    is_associated: bool,
}

/// The metadata about the invoice: the namespace and four properties.
struct Stated {
    namespace: &'static str,
    kind: Option<String>,
    file_name: Option<String>,
    version: Option<String>,
    level: Option<String>,
}

impl Stated {
    fn read(xmp: &Xmp) -> Option<Self> {
        [FACTUR_X, ZUGFERD_2_0].into_iter().find_map(|namespace| {
            let get = |name: &str| xmp.text(namespace, name).map(|t| t.trim().to_owned());
            let [kind, file_name, version, level] =
                ["DocumentType", "DocumentFileName", "Version", "ConformanceLevel"].map(get);
            let is_there = [&kind, &file_name, &version, &level].into_iter().any(Option::is_some);
            is_there.then_some(Self { namespace, kind, file_name, version, level })
        })
    }
}

impl Document<'_> {
    /// The electronic invoice (ZUGFeRD, Factur-X) in this document, or `None`
    /// if it has none.
    ///
    /// The metadata say which attached file it is. Without metadata, files
    /// with the prescribed names are looked for. Two different ones are an
    /// error, and no guess. The XML is untrusted data of the sender.
    pub fn invoice(&self) -> Result<Option<InvoiceFile>> {
        // Damaged metadata are like missing ones; check_invoice reports them.
        let stated = self.xmp().ok().flatten().and_then(|xmp| Stated::read(&xmp));
        let name = stated.as_ref().and_then(|s| s.file_name.as_deref());
        let files = self.invoice_candidates()?;
        let found = primary(&files, name);
        let file = match found.as_slice() {
            [file] => file.entry.clone(),
            [] => match name {
                Some(name) => return Err(err(format!("the invoice {name:?} is not attached"))),
                None => return Ok(None),
            },
            several => return Err(err(ambiguous(several))),
        };
        let Some(xml) = self.file_data(&file)? else {
            return Err(err(format!("the invoice {:?} is not embedded", file.name)));
        };
        let in_metadata = stated.as_ref().and_then(|s| InvoiceProfile::from_name(s.level.as_deref()?));
        let in_xml = || {
            let text = Content::read(&xml).ok()?.guideline?;
            Some(InvoiceProfile::from_guideline(&text)?.0)
        };
        let profile = in_metadata.or_else(in_xml);
        Ok(Some(InvoiceFile { profile, version: stated.and_then(|s| s.version), file, xml }))
    }

    /// The files attached to the document or associated with it, each once.
    fn invoice_candidates(&self) -> Result<Vec<Candidate>> {
        let attached = self.attachments()?.into_iter().map(|(_, entry)| (entry, true));
        let associated = self.associated_files(self.catalog())?.into_iter().map(|entry| (entry, false));
        let mut out: Vec<Candidate> = Vec::new();
        for (entry, is_attached) in attached.chain(associated) {
            let is_same = |c: &&mut Candidate| {
                (entry.id.is_some() && c.entry.id == entry.id)
                    || (entry.stream.is_some() && c.entry.stream == entry.stream && c.entry.name == entry.name)
            };
            match out.iter_mut().find(is_same) {
                Some(known) => {
                    known.is_attached |= is_attached;
                    known.is_associated |= !is_attached;
                }
                None => out.push(Candidate { entry, is_attached, is_associated: !is_attached }),
            }
        }
        Ok(out)
    }

    /// Checks the rules of ZUGFeRD for the PDF file (see the
    /// [module](crate::invoice)).
    ///
    /// The metadata shall claim PDF/A-3 or PDF/A-4f; whether that is true is
    /// the question of [`Document::check_pdfa`]. Of the XML, only the profile
    /// and the countries of the parties are read: the schemas and business
    /// rules need another program. Whether the pages show the same invoice
    /// cannot be checked either, only that they show text.
    ///
    /// Between German parties, faults of the metadata and pages without text
    /// are warnings, as the specification demands for a transition period
    /// (BR-FX-DE-03).
    #[must_use]
    pub fn check_invoice(&self) -> InvoiceReport {
        self.examine_invoice(false)
    }

    /// `is_new`: for a file that Telchar writes, without weaker rules and
    /// without hints that are no faults of the file.
    fn examine_invoice(&self, is_new: bool) -> InvoiceReport {
        let mut report = InvoiceReport::default();
        let InvoiceReport { problems, warnings } = &mut report;
        let mut push = |clause: &'static str, message: String| problems.push(Diagnostic { clause, message });
        let mut warn = |clause: &'static str, message: String| warnings.push(Diagnostic { clause, message });
        match self.pdfa_level() {
            Some(PdfaLevel::A3b | PdfaLevel::A3u | PdfaLevel::A4f) => {}
            Some(level) => push(CONTAINER, format!("the file shall be PDF/A-3 or PDF/A-4f, not {level}")),
            None => push(CONTAINER, "the metadata shall state PDF/A-3 or PDF/A-4f".into()),
        }
        let stated = match self.xmp() {
            Ok(xmp) => xmp.and_then(|xmp| {
                let stated = Stated::read(&xmp)?;
                self.check_invoice_metadata(&xmp, &stated, &mut push, &mut warn);
                Some(stated)
            }),
            Err(e) => {
                push(METADATA, format!("the metadata cannot be read: {}", e.message));
                None
            }
        };
        if stated.is_none() {
            push(METADATA, "the metadata about the invoice (fx) are missing".into());
        }
        let files = match self.invoice_candidates() {
            Ok(files) => files,
            Err(e) => {
                push(ATTACHMENT, format!("the attached files cannot be read: {}", e.message));
                return report;
            }
        };
        let name = stated.as_ref().and_then(|s| s.file_name.as_deref());
        let found = primary(&files, name);
        let mut is_german = false;
        match found.as_slice() {
            [] => push(ATTACHMENT, format!("the invoice {} is not attached", name.unwrap_or("factur-x.xml"))),
            [file] => {
                let content = self.check_invoice_file(file, stated.as_ref(), &mut push, &mut warn);
                let level = stated.as_ref().and_then(|s| InvoiceProfile::from_name(s.level.as_deref()?));
                if let Some(content) = content {
                    let in_xml = content.guideline.as_deref().and_then(InvoiceProfile::from_guideline);
                    if let Some(profile) = level.or(in_xml.map(|(profile, _)| profile)) {
                        national_rules(profile, &content, is_new, &mut push, &mut warn);
                    }
                    is_german = content.is_between("DE");
                }
            }
            several => push(ATTACHMENT, ambiguous(several)),
        }
        let found: Vec<ObjectId> = found.iter().filter_map(|f| f.entry.stream).collect();
        self.check_other_files(&files, &found, is_new, &mut push, &mut warn);
        if let Ok(pages) = self.pages() {
            let mut text = VisibleText::default();
            self.visit_content(&pages, true, &mut text);
            if !text.is_shown && !text.is_unreadable {
                // BR-HYBRID-21.
                push(PAGES, "the pages show no text; the invoice shall not only be a picture".into());
            }
        }
        if is_german && !is_new {
            // BR-FX-DE-03.
            let is_weaker = |d: &Diagnostic| [METADATA, PAGES].contains(&d.clause);
            let (mut weaker, problems): (Vec<_>, _) = report.problems.into_iter().partition(is_weaker);
            weaker.append(&mut report.warnings);
            report = InvoiceReport { problems, warnings: weaker };
        }
        report
    }

    /// All embedded files except for the invoice (6.4, BR-HYBRID-16, 19, 20).
    fn check_other_files(
        &self,
        files: &[Candidate],
        invoices: &[ObjectId],
        is_new: bool,
        push: &mut dyn FnMut(&'static str, String),
        warn: &mut dyn FnMut(&'static str, String),
    ) {
        let mut others: Vec<FileEntry> = files.iter().map(|f| f.entry.clone()).collect();
        for page in self.pages().unwrap_or_default() {
            let annotations = self.file_annotations(&page).map(|list| list.into_iter().map(|(_, f)| f).collect());
            for list in [self.associated_files(&page.dict), annotations] {
                match list {
                    Ok(list) => others.extend(list),
                    Err(e) => push(ATTACHMENT, format!("the files of a page cannot be read: {}", e.message)),
                }
            }
        }
        let mut seen: BTreeSet<ObjectId> = invoices.iter().copied().collect();
        for entry in others {
            if entry.stream.is_none_or(|id| !seen.insert(id)) {
                continue;
            }
            let name = &entry.name;
            if FILE_NAMES.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                push(ATTACHMENT, format!("another file has the name of an invoice, {name:?}"));
            }
            let data = match self.file_data(&entry) {
                Ok(data) => data.unwrap_or_default(),
                Err(e) => {
                    push(ATTACHMENT, format!("the file {name:?} cannot be read: {}", e.message));
                    continue;
                }
            };
            let media_type = entry.media_type.as_deref().unwrap_or_default();
            match fits(media_type, name, &data) {
                None => {
                    push(ATTACHMENT, format!("files of the type {media_type:?} such as {name:?} are not permitted"));
                }
                Some(false) => push(ATTACHMENT, format!("the content of {name:?} is not of the type {media_type}")),
                Some(true) => {}
            }
            if let Some(expected) = other_form(&data).filter(|expected| expected != name && !is_new) {
                let what = "is an invoice, too. If it is the same one, its name shall be";
                warn(ATTACHMENT, format!("{name:?} {what} {expected}"));
            }
        }
    }

    fn check_invoice_metadata(
        &self,
        xmp: &Xmp,
        stated: &Stated,
        push: &mut dyn FnMut(&'static str, String),
        warn: &mut dyn FnMut(&'static str, String),
    ) {
        let is_old = stated.namespace == ZUGFERD_2_0;
        let expected = if is_old { "zf" } else { "fx" };
        if is_old {
            warn(METADATA, "the metadata are those of ZUGFeRD 2.0, which are deprecated".into());
        }
        let xml = self.metadata_xml().ok().flatten().unwrap_or_default();
        if crate::pdfa::prefixes_of(&xml, stated.namespace).iter().any(|p| *p != expected) {
            push(METADATA, format!("the prefix of the metadata about the invoice shall be {expected}"));
        }
        if !is_old && !is_described(xmp) {
            push(METADATA, "the extension schema with the namespace of the invoice is missing".into());
        }
        match stated.kind.as_deref() {
            Some("INVOICE") => {}
            Some(other) => push(METADATA, format!("{expected}:DocumentType is {other:?}, not INVOICE")),
            None => push(METADATA, format!("{expected}:DocumentType is missing")),
        }
        let profile = stated.level.as_deref().map(InvoiceProfile::from_name);
        match (profile, &stated.level) {
            (Some(None), Some(level)) => {
                push(METADATA, format!("{expected}:ConformanceLevel is {level:?}, which is no profile"));
            }
            (None, _) => push(METADATA, format!("{expected}:ConformanceLevel is missing")),
            _ => {}
        }
        let profile = profile.flatten();
        match (stated.file_name.as_deref(), profile) {
            (None, _) => push(METADATA, format!("{expected}:DocumentFileName is missing")),
            (Some("zugferd-invoice.xml"), _) if is_old => {}
            (Some(name), Some(profile)) if is_old || name != profile.file_name() => {
                let right = if is_old { "zugferd-invoice.xml" } else { profile.file_name() };
                push(METADATA, format!("{expected}:DocumentFileName is {name:?}, not {right}"));
            }
            (Some(name), None) if is_old || !FILE_NAMES[..2].contains(&name) => {
                push(METADATA, format!("{expected}:DocumentFileName is {name:?}, which is not permitted"));
            }
            _ => {}
        }
        match stated.version.as_deref() {
            None => push(METADATA, format!("{expected}:Version is missing")),
            Some("2p0") if is_old => {}
            // That of XRechnung is compared with the XML.
            Some(_) if !is_old && profile == Some(InvoiceProfile::XRechnung) => {}
            Some("1.0") if !is_old => {}
            // Older values of the list of codes are still read (BR-HYBRID-09).
            Some(other) if is_old || ["1p0", "2p0", "2p1", "2p2"].contains(&other) => {
                let right = if is_old { "2p0" } else { "1.0" };
                warn(METADATA, format!("{expected}:Version is {other:?}, not {right}"));
            }
            Some(other) => push(METADATA, format!("{expected}:Version is {other:?}, not 1.0")),
        }
    }

    fn check_invoice_file(
        &self,
        file: &Candidate,
        stated: Option<&Stated>,
        push: &mut dyn FnMut(&'static str, String),
        warn: &mut dyn FnMut(&'static str, String),
    ) -> Option<Content> {
        let (entry, name) = (&file.entry, &file.entry.name);
        if !file.is_attached {
            push(ATTACHMENT, format!("{name} shall be in the list of attached files (EmbeddedFiles)"));
        }
        if !file.is_associated {
            push(ATTACHMENT, format!("{name} shall be associated with the document (AF of the catalog)"));
        }
        let expected = stated.and_then(|s| s.file_name.as_deref()).unwrap_or(name);
        let specification = entry.id.and_then(|id| self.file().resolve(&id.into()).ok());
        let specification = specification.as_ref().and_then(Object::as_dictionary);
        if let Some(Ok(Object::String(f))) = specification.and_then(|d| d.get("F")).map(|f| self.file().resolve(f))
            && f.as_bytes() != expected.as_bytes()
        {
            let f = String::from_utf8_lossy(f.as_bytes()).into_owned();
            push(METADATA, format!("F of the attached file is {f:?}, unlike {expected:?} in the metadata"));
        }
        if !matches!(entry.media_type.as_deref(), Some("text/xml" | "application/xml")) {
            let found = entry.media_type.as_deref().unwrap_or("missing");
            push(ATTACHMENT, format!("the media type of {name} shall be text/xml or application/xml, but is {found}"));
        }
        if entry.modified.is_none() {
            warn(ATTACHMENT, format!("{name} should state when it was modified (ModDate)"));
        }
        let in_metadata = stated.and_then(|s| InvoiceProfile::from_name(s.level.as_deref()?));
        let xml = match self.file_data(entry) {
            Ok(Some(xml)) => xml,
            Ok(None) => {
                push(ATTACHMENT, format!("{name} is not embedded"));
                return None;
            }
            Err(e) => {
                push(ATTACHMENT, format!("{name} cannot be read: {}", e.message));
                return None;
            }
        };
        let content = match Content::read(&xml) {
            Ok(content) => Some(content),
            Err(e) => {
                push(CONTENT, format!("{name}: {}", e.message));
                None
            }
        };
        let in_xml = match content.as_ref().map(|c| c.guideline.as_deref()) {
            None => None,
            Some(None) => {
                push(CONTENT, format!("{name} does not state its profile"));
                None
            }
            Some(Some(text)) => match InvoiceProfile::from_guideline(text) {
                None => {
                    warn(CONTENT, format!("{name} states the unknown profile {text:?}"));
                    None
                }
                Some((profile, version)) => {
                    if let Some(other) = in_metadata.filter(|p| *p != profile) {
                        warn(CONTENT, format!("{name} has the profile {profile}, but the metadata say {other}"));
                    }
                    let in_metadata = stated.and_then(|s| s.version.as_deref());
                    if let (Some(version), Some(other)) = (version, in_metadata)
                        && version != other
                    {
                        warn(CONTENT, format!("{name} has the version {version}, but the metadata say {other}"));
                    }
                    Some(profile)
                }
            },
        };
        let is_german = content.as_ref().is_some_and(|c| c.is_between("DE"));
        if let Some(profile) = in_metadata.or(in_xml)
            && let Some(message) = unfit_relationship(profile, &entry.relationship, is_german)
        {
            push(ATTACHMENT, message);
        }
        content
    }
}

/// Rules of single countries. `is_new` as in [`Document::examine_invoice`].
fn national_rules(
    profile: InvoiceProfile,
    content: &Content,
    is_new: bool,
    push: &mut dyn FnMut(&'static str, String),
    warn: &mut dyn FnMut(&'static str, String),
) {
    // BR-HYBRID-DE-01 and 02. MINIMUM need not state the country of the buyer.
    let is_german = content.seller.as_deref() == Some("DE") && content.buyer.as_deref().is_none_or(|b| b == "DE");
    if !is_new && is_german && matches!(profile, InvoiceProfile::Minimum | InvoiceProfile::BasicWl) {
        let what = "this is no electronic invoice under the German VAT law";
        warn(CONTENT, format!("with the profile {profile}, {what}"));
    }
    // BR-HYBRID-FR-01.
    if profile == InvoiceProfile::XRechnung && content.is_between("FR") {
        push(CONTENT, "the profile XRECHNUNG shall not be used between French parties".into());
    }
}

/// Whether the content of another attached file is of its type; `None` if the
/// type is not permitted (6.4). Text, CSV and JSON have no mark.
fn fits(media_type: &str, name: &str, data: &[u8]) -> Option<bool> {
    let starts = |marks: &[&[u8]]| Some(marks.iter().any(|mark| data.starts_with(mark)));
    let essence = media_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    match essence.as_str() {
        // Readers accept other bytes before the header.
        "application/pdf" => Some(data.windows(5).take(1024).any(|w| w == b"%PDF-")),
        "text/plain" | "text/csv" | "application/json" => {
            Some(!data.contains(&0) || data.starts_with(&[0xFE, 0xFF]) || data.starts_with(&[0xFF, 0xFE]))
        }
        // In any encoding: after the byte order mark and white space.
        "text/xml" | "application/xml" => {
            let is_before = |b: &&u8| matches!(b, 0 | 0xEF | 0xBB | 0xBF | 0xFE | 0xFF) || b.is_ascii_whitespace();
            Some(data.iter().find(|b| !is_before(b)) == Some(&b'<'))
        }
        "image/gif" => starts(&[b"GIF87a", b"GIF89a"]),
        "image/tiff" => starts(&[b"II*\0", b"MM\0*"]),
        "image/jpeg" => starts(&[b"\xFF\xD8\xFF"]),
        "application/vnd.ms-excel" => starts(&[b"\xD0\xCF\x11\xE0"]),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/vnd.oasis.opendocument.spreadsheet" => starts(&[b"PK\x03\x04"]),
        // Only as another form of the invoice.
        "application/edifact" if name == EDIFACT => Some(true),
        _ => None,
    }
}

const EDIFACT: &str = "factur-xedifact.edi";

/// The name for an invoice of the formats EDIFACT or UBL.
fn other_form(data: &[u8]) -> Option<&'static str> {
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]);
    let head = head.trim_start_matches('\u{FEFF}').trim_start();
    if ["UNA", "UNB+"].iter().any(|mark| head.starts_with(mark)) && head.contains("INVOIC") {
        return Some(EDIFACT);
    }
    let is_ubl = ["Invoice-2", "CreditNote-2"]
        .iter()
        .any(|name| head.contains(&format!("urn:oasis:names:specification:ubl:schema:xsd:{name}")));
    (head.starts_with('<') && is_ubl).then_some("factur-xubl.xml")
}

/// Whether the pages show text that can be seen.
#[derive(Default)]
struct VisibleText {
    is_shown: bool,
    is_unreadable: bool,
}

impl Visitor for VisibleText {
    fn text(&mut self, _: &str, _: Option<ObjectId>, _: &Dictionary, mode: i64, strings: &[Object]) {
        // Neither invisible text nor text that only clips (9.3.6).
        let is_text = |o: &Object| matches!(o, Object::String(s) if !s.as_bytes().is_empty());
        self.is_shown |= !matches!(mode, 3 | 7) && strings.iter().any(is_text);
    }

    fn unreadable(&mut self, _: &str, _: &str, _: &str) {
        self.is_unreadable = true;
    }
}

/// The files that can be the invoice: those with the name, and others with
/// one of the prescribed names.
fn primary<'c>(files: &'c [Candidate], name: Option<&str>) -> Vec<&'c Candidate> {
    let is_invoice =
        |c: &&Candidate| Some(c.entry.name.as_str()) == name || FILE_NAMES.contains(&c.entry.name.as_str());
    files.iter().filter(is_invoice).collect()
}

fn ambiguous(files: &[&Candidate]) -> String {
    let label = |c: &&Candidate| match c.entry.id.or(c.entry.stream) {
        Some(id) => format!("{} ({id})", c.entry.name),
        None => c.entry.name.clone(),
    };
    let names: Vec<String> = files.iter().map(label).collect();
    format!("there shall be one invoice, but there are {}: {}", names.len(), names.join(", "))
}
