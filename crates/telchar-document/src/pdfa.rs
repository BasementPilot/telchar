//! PDF/A (ISO 19005): files that look the same in many years. Writing them
//! with [`DocumentBuilder::pdf_a`], and checking files with
//! [`Document::check_pdfa`].
//!
//! The texts of ISO 19005-2, -3 and -4 were not available when this was
//! written. The rules are those that the validator veraPDF publishes, and the
//! results are compared with it (ADR 0036). A file without messages has
//! therefore been examined with care, but this is no certificate.

use crate::builder::DocumentBuilder;
use crate::content_use::{CMYK, GRAY, RGB};
use crate::geometry::Rect;
use crate::icc::{IccClass, IccColorSpace, IccProfile};
use crate::metadata::Metadata;
use crate::output_intent::{OutputIntent, OutputIntentSubtype};
use crate::pdfa_content::Target;
use crate::reader::{Document, PageInfo};
use crate::xmp::{Xmp, XmpProperty};
use crate::xmp_schema::{self, Schemas, XmpSchema};
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::{Diagnostic, Version};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result};

/// The namespace of the identification.
pub(crate) const PDFA_ID: &str = "http://www.aiim.org/pdfa/ns/id/";

pub(crate) const TEXT: &str = "PDF/A text";
pub(crate) const PRIVATE_USE: &str = "ActualText shall not contain private use characters";
const STRUCTURE: &str = "PDF/A file structure";
const IDENTIFICATION: &str = "PDF/A identification";
const METADATA: &str = "PDF/A metadata";
const INTENT: &str = "PDF/A output intent";
const GRAPHICS: &str = "PDF/A graphics";
const ANNOTATIONS: &str = "PDF/A annotations";
const FORMS: &str = "PDF/A forms";
const ACTIONS: &str = "PDF/A actions";
const SIGNATURES: &str = "PDF/A signatures";
const FILES: &str = "PDF/A embedded files";
const LAYERS: &str = "PDF/A layers";
const LIMITS: &str = "PDF/A limits";

/// More messages than this about a subject help nobody.
const MAX_FINDINGS: usize = 1000;
/// How deep objects are nested in each other at most.
pub(crate) const MAX_NESTING: usize = 256;
/// How deep embedded PDF/A-4 files are examined.
const MAX_EMBEDDED: usize = 4;

fn err(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, m)
}

/// A level of PDF/A that Telchar writes and checks.
///
/// The accessible levels PDF/A-2a and 3a are not here: for accessible files
/// there is PDF/UA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum PdfaLevel {
    /// PDF/A-2b, based on PDF 1.7: the look is preserved. Only PDF/A-1 and
    /// PDF/A-2 files can be embedded; otherwise the rules are those of
    /// PDF/A-3b.
    A2b,
    /// PDF/A-2u: in addition, the text can be extracted.
    A2u,
    /// PDF/A-3b, based on PDF 1.7: the look is preserved. Files of any
    /// format can be embedded.
    A3b,
    /// PDF/A-3u: in addition, the text can be extracted.
    A3u,
    /// PDF/A-4, based on PDF 2.0. Only PDF/A files can be embedded.
    A4,
    /// PDF/A-4e, for engineering: with 3D models and rich media.
    A4e,
    /// PDF/A-4f: with embedded files of any format.
    A4f,
}

impl PdfaLevel {
    /// The part of ISO 19005: 2, 3 or 4.
    #[must_use]
    pub fn part(self) -> u8 {
        match self {
            Self::A2b | Self::A2u => 2,
            Self::A3b | Self::A3u => 3,
            Self::A4 | Self::A4e | Self::A4f => 4,
        }
    }

    /// Whether the level is one of those based on PDF 1.7.
    pub(crate) fn is_old(self) -> bool {
        self.part() < 4
    }

    /// The conformance level that the metadata state.
    #[must_use]
    pub fn conformance(self) -> Option<&'static str> {
        match self {
            Self::A2b | Self::A3b => Some("B"),
            Self::A2u | Self::A3u => Some("U"),
            Self::A4 => None,
            Self::A4e => Some("E"),
            Self::A4f => Some("F"),
        }
    }
}

impl std::fmt::Display for PdfaLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let suffix = self.conformance().unwrap_or_default().to_ascii_lowercase();
        write!(f, "PDF/A-{}{suffix}", self.part())
    }
}

/// Messages, each only once.
#[derive(Default)]
pub(crate) struct Findings {
    pub(crate) list: Vec<Diagnostic>,
    seen: BTreeMap<&'static str, BTreeSet<String>>,
}

impl Findings {
    pub(crate) fn add(&mut self, clause: &'static str, message: String) {
        let seen = self.seen.entry(clause).or_default();
        if seen.len() < MAX_FINDINGS && seen.insert(message.clone()) {
            self.list.push(Diagnostic { clause, message });
        }
    }

    pub(crate) fn at(&mut self, clause: &'static str, place: &str, what: impl AsRef<str>) {
        self.add(clause, format!("{place}: {}", what.as_ref()));
    }
}

impl DocumentBuilder {
    /// A document that follows PDF/A (see the [module](crate::pdfa)).
    ///
    /// The header, the identification in the metadata and, before PDF/A-4, the
    /// descriptions of properties that PDF/A does not know are written
    /// automatically. For own properties, add a description with
    /// [`XmpSchema::container`] to [`Metadata::properties`].
    ///
    /// Without an output intent, content may only use device-independent
    /// colours; with [`OutputIntent::srgb`] also `DeviceRGB` and
    /// `DeviceGray`. All fonts have to be embedded.
    ///
    /// [`DocumentBuilder::finish`] examines the file with
    /// [`Document::check_pdfa`] and returns an error instead of a file if
    /// there is any message.
    pub fn pdf_a(level: PdfaLevel, metadata: &Metadata, intent: Option<&OutputIntent>) -> Result<Self> {
        let mut doc = if level.is_old() { Self::with_version(Version { major: 1, minor: 7 }) } else { Self::new() };
        doc.pdfa = Some(level);
        doc.set_metadata(metadata)?;
        if let Some(intent) = intent {
            if intent.subtype != OutputIntentSubtype::PdfA {
                return Err(err("PDF/A needs an output intent of the subtype GTS_PDFA1"));
            }
            doc.add_output_intent(intent)?;
        }
        Ok(doc)
    }
}

/// The metadata of a file that follows a level of PDF/A.
pub(crate) fn identified(metadata: &Metadata, level: PdfaLevel) -> Result<Metadata> {
    let mut metadata = metadata.clone();
    metadata.properties.retain(|p| p.namespace() != PDFA_ID);
    metadata.properties.push(XmpProperty::new(PDFA_ID, "part", level.part().to_string())?);
    if let Some(conformance) = level.conformance() {
        metadata.properties.push(XmpProperty::new(PDFA_ID, "conformance", conformance)?);
    }
    if !level.is_old() {
        metadata.properties.push(XmpProperty::new(PDFA_ID, "rev", "2020")?);
        return Ok(metadata);
    }
    let xmp = Xmp::from(&metadata);
    let mut known = Schemas::predefined();
    known.extend(&xmp);
    let is_used = |schema: &XmpSchema| {
        let is_missing = |name: &str| !known.describes(&schema.namespace, name);
        schema.properties.iter().any(|p| is_missing(&p.name) && xmp.get(&schema.namespace, &p.name).is_some())
    };
    let missing: Vec<XmpSchema> = XmpSchema::well_known().into_iter().filter(is_used).collect();
    if missing.is_empty() {
        return Ok(metadata);
    }
    xmp_schema::describe(&mut metadata, &missing)?;
    Ok(metadata)
}

/// Checks a file of [`DocumentBuilder::pdf_a`].
pub(crate) fn require(bytes: &[u8], level: PdfaLevel) -> Result<()> {
    let found = Document::open(bytes)?.check_pdfa(level);
    let messages: Vec<String> = found.iter().map(|d| format!("{}: {}", d.clause, d.message)).collect();
    if messages.is_empty() { Ok(()) } else { Err(err(messages.join("; "))) }
}

impl Document<'_> {
    /// The level of PDF/A that the metadata claim, if it is one that
    /// [`Document::check_pdfa`] knows. Whether the claim is true is another
    /// question.
    #[must_use]
    pub fn pdfa_level(&self) -> Option<PdfaLevel> {
        let xmp = self.xmp().ok()??;
        match (xmp.text(PDFA_ID, "part")?, xmp.text(PDFA_ID, "conformance")) {
            ("2", Some("B")) => Some(PdfaLevel::A2b),
            ("2", Some("U" | "A")) => Some(PdfaLevel::A2u),
            ("3", Some("B")) => Some(PdfaLevel::A3b),
            ("3", Some("U" | "A")) => Some(PdfaLevel::A3u),
            ("4", None) => Some(PdfaLevel::A4),
            ("4", Some("E")) => Some(PdfaLevel::A4e),
            ("4", Some("F")) => Some(PdfaLevel::A4f),
            _ => None,
        }
    }

    /// Checks the document against the rules of a level of PDF/A (see the
    /// [module](crate::pdfa)). [`Document::check`] examines what applies to
    /// all PDF files.
    ///
    /// Not checked: the tags that level A demands before PDF/A-4, and embedded
    /// files that claim to be PDF/A-1.
    #[must_use]
    pub fn check_pdfa(&self, level: PdfaLevel) -> Vec<Diagnostic> {
        self.pdfa_findings(level, 0)
    }

    fn pdfa_findings(&self, level: PdfaLevel, depth: usize) -> Vec<Diagnostic> {
        let mut found = Findings::default();
        self.pdfa_syntax(level.part(), &mut found);
        self.pdfa_catalog(level, &mut found);
        self.pdfa_metadata(level, &mut found);
        let target = self.pdfa_target(self.catalog(), "the document", &mut found);
        match self.pages() {
            Err(e) => found.add(STRUCTURE, format!("the pages cannot be read: {}", e.message)),
            Ok(pages) => {
                for (index, page) in pages.iter().enumerate() {
                    self.pdfa_page(index + 1, page, level, &mut found);
                }
                if let Err(e) = self.pdfa_content(&pages, level, target, &mut found) {
                    found.add(GRAPHICS, format!("the content cannot be examined: {}", e.message));
                }
            }
        }
        self.pdfa_actions(level, &mut found);
        self.pdfa_forms(level, &mut found);
        self.pdfa_layers(level, &mut found);
        self.pdfa_objects(level, depth, &mut found);
        found.list
    }

    pub(crate) fn pdfa_entry(&self, dict: &Dictionary, key: &str) -> Option<Object> {
        dict.get(key).and_then(|o| self.file().resolve(o).ok()).filter(|o| *o != Object::Null)
    }

    fn pdfa_dictionary(&self, dict: &Dictionary, key: &str) -> Dictionary {
        self.resolved_dictionary(dict, key).ok().flatten().unwrap_or_default()
    }

    fn pdfa_catalog(&self, level: PdfaLevel, found: &mut Findings) {
        let (catalog, is_old) = (self.catalog(), level.is_old());
        if let (false, Some(version)) = (is_old, self.pdfa_entry(catalog, "Version")) {
            let name = version.as_name().map(Name::as_bytes).unwrap_or_default();
            if !matches!(name, [b'2', b'.', b'0'..=b'9']) {
                found.add(STRUCTURE, "Version in the catalog shall be 2.n".into());
            }
        }
        if !is_old && self.file().trailer().contains_key("Info") {
            let info = self.pdfa_dictionary(self.file().trailer(), "Info");
            if !catalog.contains_key("PieceInfo") {
                found.add(METADATA, "the trailer shall not have Info without PieceInfo in the catalog".into());
            }
            if info.len() != 1 || !info.contains_key("ModDate") {
                found.add(METADATA, "the information dictionary shall only contain ModDate".into());
            }
        }
        if self.pdfa_entry(catalog, "NeedsRendering") == Some(Object::Boolean(true)) {
            found.add(FORMS, "the catalog shall not have the entry NeedsRendering".into());
        }
        if catalog.contains_key("Requirements") {
            found.add(ACTIONS, "the catalog shall not have the entry Requirements".into());
        }
        if self.pdfa_dictionary(catalog, "Names").contains_key("AlternatePresentations") {
            found.add(ACTIONS, "there shall be no AlternatePresentations".into());
        }
        let permissions = self.pdfa_dictionary(catalog, "Perms");
        if permissions.iter().any(|(key, _)| !matches!(key.as_bytes(), b"UR3" | b"DocMDP")) {
            found.add(SIGNATURES, "Perms shall only contain UR3 and DocMDP".into());
        }
        self.pdfa_events(catalog, "the document", level, found);
    }

    /// Checks additional actions (`AA`) other than those of form fields.
    fn pdfa_events(&self, owner: &Dictionary, place: &str, level: PdfaLevel, found: &mut Findings) {
        if !owner.contains_key("AA") {
            return;
        }
        if level.is_old() {
            found.at(ACTIONS, place, "there shall be no additional actions (AA)");
        } else if !self.pdfa_dictionary(owner, "AA").iter().all(|(key, _)| permits_event(key)) {
            found.at(ACTIONS, place, "additional actions shall only be for the events E, X, D, U, Fo and Bl");
        }
    }

    fn pdfa_metadata(&self, level: PdfaLevel, found: &mut Findings) {
        let xml = match self.metadata_xml() {
            Ok(Some(xml)) => xml,
            Ok(None) => return found.add(METADATA, "the document shall have a metadata stream".into()),
            Err(e) => return found.add(METADATA, format!("the metadata cannot be read: {}", e.message)),
        };
        let xmp = match Xmp::parse(&xml) {
            Ok(xmp) => xmp,
            Err(e) => return found.add(METADATA, format!("the metadata cannot be read: {}", e.message)),
        };
        check_packet(&xml, "the metadata", level, found);
        match xmp.text(PDFA_ID, "part") {
            None => found.add(IDENTIFICATION, "the metadata shall contain pdfaid:part".into()),
            Some(part) if part != level.part().to_string() => {
                found.add(IDENTIFICATION, format!("pdfaid:part is {part:?}, not {}", level.part()));
            }
            Some(_) => {}
        }
        let conformance = xmp.text(PDFA_ID, "conformance");
        let is_level = match level {
            // Higher levels include the lower ones.
            PdfaLevel::A2b | PdfaLevel::A3b => matches!(conformance, Some("A" | "B" | "U")),
            PdfaLevel::A2u | PdfaLevel::A3u => matches!(conformance, Some("A" | "U")),
            _ => conformance == level.conformance(),
        };
        if !is_level {
            let stated = conformance.map_or("missing".into(), |c| format!("{c:?}"));
            found.add(IDENTIFICATION, format!("pdfaid:conformance is {stated}, which does not stand for {level}"));
        }
        if !level.is_old() && xmp.text(PDFA_ID, "rev") != Some("2020") {
            found.add(IDENTIFICATION, "pdfaid:rev shall be 2020".into());
        }
        let mut schemas = Schemas::predefined();
        if level.is_old() {
            let mut problems = schemas.extend(&xmp);
            problems.extend(schemas.check(&xmp));
            problems.into_iter().for_each(|what| found.add(METADATA, what));
        }
        for other in self.object_metadata() {
            let place = format!("the metadata of object {}", other.object);
            let read = self.metadata_text(other.stream).and_then(|xml| Ok((Xmp::parse(&xml)?, xml)));
            let xmp = match read {
                Ok((xmp, xml)) => {
                    check_packet(&xml, &place, level, found);
                    xmp
                }
                Err(e) => {
                    found.at(METADATA, &place, e.message);
                    continue;
                }
            };
            if level.is_old() {
                let mut schemas = schemas.clone();
                let mut problems = schemas.extend(&xmp);
                problems.extend(schemas.check(&xmp));
                problems.into_iter().for_each(|what| found.at(METADATA, &place, what));
            }
        }
    }

    /// Checks the output intents of the document or of a page. Returns the
    /// profile of the one for PDF/A.
    pub(crate) fn pdfa_target(&self, owner: &Dictionary, place: &str, found: &mut Findings) -> Option<Target> {
        let Object::Array(list) = self.pdfa_entry(owner, "OutputIntents")? else {
            found.at(INTENT, place, "OutputIntents shall be an array");
            return None;
        };
        let (mut profiles, mut target) = (BTreeSet::new(), None);
        for intent in &list {
            let Ok(Object::Dictionary(intent)) = self.file().resolve(intent) else {
                found.at(INTENT, place, "an output intent shall be a dictionary");
                continue;
            };
            let Some(profile) = intent.get_reference("DestOutputProfile") else { continue };
            profiles.insert(profile);
            if target.is_some() || !intent.get_name("S").is_some_and(|s| *s == "GTS_PDFA1") {
                continue;
            }
            match self.target_profile(profile) {
                Ok(profile) => target = Some(profile),
                Err(e) => found.at(INTENT, place, format!("the profile of the output intent: {}", e.message)),
            }
        }
        if profiles.len() > 1 {
            found.at(INTENT, place, "all output intents shall have the same profile object");
        }
        target
    }

    pub(crate) fn target_profile(&self, id: ObjectId) -> Result<Target> {
        let Some(IndirectBody::Stream(stream)) = self.file().get(id)? else {
            return Err(err("DestOutputProfile shall be a stream"));
        };
        let data = self.stream_data(&stream)?;
        let profile = IccProfile::parse(data.clone())?;
        if !matches!(profile.class(), IccClass::Output | IccClass::Display) {
            return Err(err("the class shall be prtr or mntr"));
        }
        if profile.version().0 >= 5 {
            return Err(err("the version shall be less than 5"));
        }
        let devices = match profile.color_space() {
            IccColorSpace::Gray => GRAY,
            IccColorSpace::Rgb => RGB,
            IccColorSpace::Cmyk => CMYK,
            IccColorSpace::Lab => return Err(err("the colour space shall be gray, RGB or CMYK")),
        };
        Ok((devices, data))
    }

    fn pdfa_page(&self, number: usize, page: &PageInfo, level: PdfaLevel, found: &mut Findings) {
        let place = format!("page {number}");
        if level.is_old() {
            for key in ["MediaBox", "CropBox", "BleedBox", "TrimBox", "ArtBox"] {
                let own = self.pdfa_entry(&page.dict, key).and_then(|o| Rect::from_object(&o).ok());
                let rect = if key == "MediaBox" { Some(page.media_box) } else { own };
                let is_valid = |size: f64| (3.0..=14400.0).contains(&size.abs());
                if rect.is_some_and(|r| !is_valid(r.width()) || !is_valid(r.height())) {
                    found.at(LIMITS, &place, format!("the sides of {key} shall be between 3 and 14400 units"));
                }
            }
        }
        if page.dict.contains_key("PresSteps") {
            found.at(ACTIONS, &place, "there shall be no PresSteps");
        }
        self.pdfa_events(&page.dict, &place, level, found);
        let annotations = self.pdfa_entry(&page.dict, "Annots").unwrap_or(Object::Null);
        for (index, annotation) in annotations.as_array().unwrap_or_default().iter().enumerate() {
            match self.file().resolve(annotation) {
                Ok(Object::Dictionary(dict)) => {
                    let name = dict.get_name("Subtype").map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
                    let kind = name.unwrap_or_default();
                    let place = format!("annotation {} ({kind}) of page {number}", index + 1);
                    self.pdfa_annotation(&dict, &kind, &place, level, found);
                }
                _ => found.at(ANNOTATIONS, &place, "an annotation shall be a dictionary"),
            }
        }
    }

    fn pdfa_annotation(&self, dict: &Dictionary, kind: &str, place: &str, level: PdfaLevel, found: &mut Findings) {
        if !permits_annotation(level, kind) {
            found.at(ANNOTATIONS, place, format!("{level} does not permit this type"));
        }
        match self.pdfa_entry(dict, "F").map(|f| f.as_integer()) {
            None if kind == "Popup" => {}
            None => found.at(ANNOTATIONS, place, "the flags (F) are missing"),
            // Print, but not Invisible, Hidden, NoView or ToggleNoView.
            Some(Some(flags)) if flags & 0b1_0010_0111 == 0b100 => {}
            Some(_) => found.at(ANNOTATIONS, place, "the annotation shall be printed, and not be hidden (F)"),
        }
        self.pdfa_appearance(dict, kind, place, level, found);
        if kind != "Widget" {
            // Older parts only have rules for those of widgets, pages and the document.
            if !level.is_old() {
                self.pdfa_events(dict, place, level, found);
            }
        } else if dict.contains_key("A") {
            found.at(FORMS, place, "form fields shall not have an action (A)");
        } else if level.is_old() && dict.contains_key("AA") {
            found.at(FORMS, place, "form fields shall not have additional actions (AA)");
        }
    }

    fn pdfa_appearance(&self, dict: &Dictionary, kind: &str, place: &str, level: PdfaLevel, found: &mut Findings) {
        let Some(looks) = self.pdfa_entry(dict, "AP") else {
            let area = self.pdfa_entry(dict, "Rect").and_then(|o| Rect::from_object(&o).ok());
            let is_empty = area.is_some_and(|r| r.width() == 0.0 && r.height() == 0.0);
            let is_exempt = matches!(kind, "Popup" | "Link") || (kind == "Projection" && !level.is_old());
            if !is_empty && !is_exempt {
                found.at(ANNOTATIONS, place, "there shall be an appearance (AP)");
            }
            return;
        };
        let looks = looks.as_dictionary().cloned().unwrap_or_default();
        if looks.len() != 1 || !looks.contains_key("N") {
            found.at(ANNOTATIONS, place, "AP shall only contain N");
        }
        let Some(normal) = looks.get("N") else { return };
        let field = crate::form_reader::inherited(self.file(), dict, "FT").ok().flatten();
        let is_button = kind == "Widget" && matches!(&field, Some(Object::Name(n)) if *n == "Btn");
        let stream = normal.as_reference().and_then(|id| self.file().stream_dictionary(id).ok().flatten());
        if is_button == stream.is_some() {
            let what = if is_button { "a dictionary with a stream for each state" } else { "a stream" };
            found.at(ANNOTATIONS, place, format!("N in AP shall be {what}"));
        }
    }

    fn pdfa_actions(&self, level: PdfaLevel, found: &mut Findings) {
        let actions = match self.actions() {
            Ok(actions) => actions,
            Err(e) => return found.add(ACTIONS, format!("the actions cannot be read: {}", e.message)),
        };
        for action in actions {
            let place = action.place.to_string();
            if !permits_action(level, &action.kind, &action.dict) {
                found.at(
                    ACTIONS,
                    &place,
                    match action.kind.as_str() {
                        "Named" => "a named action shall go to the next, previous, first or last page".into(),
                        kind => format!("{level} does not permit the action {kind}"),
                    },
                );
            }
        }
    }

    fn pdfa_forms(&self, level: PdfaLevel, found: &mut Findings) {
        let form = self.pdfa_dictionary(self.catalog(), "AcroForm");
        if self.pdfa_entry(&form, "NeedAppearances").is_some_and(|o| o != Object::Boolean(false)) {
            found.add(FORMS, "NeedAppearances shall not be true".into());
        }
        if form.contains_key("XFA") {
            found.add(FORMS, "there shall be no XFA form".into());
        }
        if !level.is_old() {
            return;
        }
        for field in self.form_fields().unwrap_or_default() {
            if field.dict.contains_key("AA") {
                found.add(FORMS, format!("the form field {:?} shall not have additional actions (AA)", field.name));
            }
        }
        let is_restricted = self.pdfa_dictionary(self.catalog(), "Perms").contains_key("DocMDP");
        for signature in self.signatures().unwrap_or_default() {
            let place = format!("the signature {:?}", signature.field);
            let covers_file = signature.range.as_ref().is_ok_and(|range| {
                let covered = self.file().input().get(..range.end).unwrap_or_default();
                covered.trim_ascii_end().ends_with(b"%%EOF")
            });
            if !covers_file {
                found.at(SIGNATURES, &place, "it shall cover the whole file except for itself");
            }
            let references = self.pdfa_entry(&signature.dict, "Reference").unwrap_or(Object::Null);
            let has_digest = references.as_array().unwrap_or_default().iter().any(|reference| {
                let Ok(Object::Dictionary(d)) = self.file().resolve(reference) else { return false };
                ["DigestLocation", "DigestMethod", "DigestValue"].iter().any(|key| d.contains_key(key))
            });
            if is_restricted && has_digest {
                found.at(SIGNATURES, &place, "its references shall not have digests next to DocMDP");
            }
            let Some(Object::String(contents)) = self.pdfa_entry(&signature.dict, "Contents") else { continue };
            match telchar_file::pki::cms::SignedData::from_der(contents.as_bytes()) {
                Ok(data) => match data.signers() {
                    [signer] if signer.certificate(data.certificates()).is_some() => {}
                    [_] => found.at(SIGNATURES, &place, "the certificate of the signer shall be in the signature"),
                    _ => found.at(SIGNATURES, &place, "there shall be one signer"),
                },
                Err(e) => found.at(SIGNATURES, &place, format!("it cannot be read: {e}")),
            }
        }
    }

    fn pdfa_layers(&self, level: PdfaLevel, found: &mut Findings) {
        let properties = self.pdfa_dictionary(self.catalog(), "OCProperties");
        let list = |key: &str| match self.pdfa_entry(&properties, key) {
            Some(Object::Array(list)) => list,
            _ => Vec::new(),
        };
        let groups: BTreeSet<ObjectId> = list("OCGs").iter().filter_map(Object::as_reference).collect();
        let mut configurations: Vec<Object> = properties.get("D").cloned().into_iter().collect();
        configurations.extend(list("Configs"));
        let mut names = BTreeSet::new();
        for configuration in &configurations {
            let Ok(Object::Dictionary(dict)) = self.file().resolve(configuration) else { continue };
            match self.pdfa_entry(&dict, "Name") {
                Some(Object::String(name)) => {
                    let text = telchar_syntax::decode_text_string(name.as_bytes()).map(|t| t.text).unwrap_or_default();
                    if text.is_empty() {
                        found.add(LAYERS, "the name of a configuration of layers shall not be empty".into());
                    } else if !names.insert(text.clone()) {
                        found.add(LAYERS, format!("several configurations of layers have the name {text:?}"));
                    }
                }
                _ => found.add(LAYERS, "every configuration of layers shall have a Name".into()),
            }
            if level.is_old() && dict.contains_key("AS") {
                found.add(LAYERS, "configurations of layers shall not change states automatically (AS)".into());
            }
            if let Some(order) = self.pdfa_entry(&dict, "Order") {
                let mut listed = BTreeSet::new();
                self.collect_groups(&order, MAX_NESTING, &mut listed);
                if !groups.is_subset(&listed) {
                    found.add(LAYERS, "Order of a configuration shall contain all layers".into());
                }
            }
        }
    }

    fn collect_groups(&self, order: &Object, depth: usize, out: &mut BTreeSet<ObjectId>) {
        let Some(depth) = depth.checked_sub(1) else { return };
        for item in order.as_array().unwrap_or_default() {
            // Each list once, however often others name it.
            if item.as_reference().is_some_and(|id| !out.insert(id)) {
                continue;
            }
            if let Ok(nested @ Object::Array(_)) = self.file().resolve(item) {
                self.collect_groups(&nested, depth, out);
            }
        }
    }

    /// What a file shall not contain, wherever it is.
    fn pdfa_objects(&self, level: PdfaLevel, depth: usize, found: &mut Findings) {
        let mut associated = BTreeSet::new();
        let mut files: Vec<(Option<ObjectId>, Dictionary)> = Vec::new();
        for id in self.file().object_ids() {
            let body = match self.file().get(id) {
                Ok(Some(body)) => body,
                Ok(None) => continue,
                Err(e) => {
                    found.add(STRUCTURE, format!("object {id} cannot be read: {}", e.message));
                    continue;
                }
            };
            let place = format!("object {id}");
            let mut visit = |dict: &Dictionary, is_top: bool| {
                // Document parts are new in PDF 2.0.
                if let Some(Object::Array(list)) = self.pdfa_entry(dict, "AF")
                    && (!level.is_old() || !dict.has_type("DPart"))
                {
                    associated.extend(list.iter().filter_map(Object::as_reference));
                }
                // PDF/A-3 speaks of all file specifications here.
                if dict.contains_key("EF") || (level.part() == 3 && dict.has_type("Filespec")) {
                    files.push((is_top.then_some(id), dict.clone()));
                }
                self.pdfa_dictionary_entries(&place, dict, level, found);
            };
            match &body {
                IndirectBody::Object(object) => each_dictionary(object, true, MAX_NESTING, &mut visit),
                IndirectBody::Stream(stream) => {
                    visit(&stream.dict, true);
                    for (_, value) in stream.dict.iter() {
                        each_dictionary(value, false, MAX_NESTING, &mut visit);
                    }
                    self.pdfa_stream(&place, &stream.dict, level, found);
                }
            }
        }
        let mut examined = BTreeMap::new();
        for (id, dict) in &files {
            let is_associated = id.is_some_and(|id| associated.contains(&id));
            self.pdfa_file(*id, dict, level, is_associated, depth, &mut examined, found);
        }
        let names = self.pdfa_dictionary(self.catalog(), "Names");
        if level == PdfaLevel::A4f && self.pdfa_entry(&names, "EmbeddedFiles").is_none() {
            found.add(FILES, "PDF/A-4f needs embedded files in the name tree EmbeddedFiles".into());
        }
    }

    fn pdfa_dictionary_entries(&self, place: &str, dict: &Dictionary, level: PdfaLevel, found: &mut Findings) {
        let is_pdfx = || dict.get_name("S").is_some_and(|s| *s == "GTS_PDFX");
        if dict.contains_key("DestOutputProfileRef") && (!level.is_old() || is_pdfx()) {
            found.at(INTENT, place, "the profile shall be in the file, not referred to");
        }
        if !level.is_old()
            && let Some(Object::String(text)) = self.pdfa_entry(dict, "ActualText")
            && let Ok(text) = telchar_syntax::decode_text_string(text.as_bytes())
            && has_private_use(&text.text)
        {
            found.at(TEXT, place, PRIVATE_USE);
        }
        let has_name = |dict: &Dictionary| {
            let name = dict.get_name("S");
            name.is_none_or(|name| std::str::from_utf8(name.as_bytes()).is_ok())
        };
        if dict.has_type("StructElem") && !has_name(dict) {
            found.at(STRUCTURE, place, "the name of a structure type shall be valid UTF-8");
        }
    }

    fn pdfa_stream(&self, place: &str, dict: &Dictionary, level: PdfaLevel, found: &mut Findings) {
        if ["F", "FFilter", "FDecodeParms"].iter().any(|key| dict.contains_key(key)) {
            found.at(STRUCTURE, place, "the data of a stream shall not be in another file");
        }
        let parameters = self.pdfa_entry(dict, "DecodeParms");
        for (index, filter) in self.filter_names(dict).iter().enumerate() {
            let is_permitted = match filter.as_bytes() {
                b"ASCIIHexDecode" | b"ASCII85Decode" | b"FlateDecode" | b"RunLengthDecode" | b"CCITTFaxDecode"
                | b"JBIG2Decode" | b"DCTDecode" | b"JPXDecode" => true,
                b"Crypt" => {
                    let own = match &parameters {
                        Some(Object::Array(list)) => list.get(index).and_then(|o| self.file().resolve(o).ok()),
                        other => other.clone(),
                    };
                    let name = own.as_ref().and_then(Object::as_dictionary).and_then(|d| d.get_name("Name"));
                    name.is_some_and(|n| *n == "Identity")
                }
                _ => false,
            };
            if !is_permitted {
                found.at(STRUCTURE, place, format!("the filter {filter:?} shall not be used"));
            }
        }
        let is = |key: &str, value: &str| dict.get_name(key).is_some_and(|n| *n == value);
        if is("Subtype", "PS") || (is("Subtype", "Form") && (is("Subtype2", "PS") || dict.contains_key("PS"))) {
            found.at(GRAPHICS, place, "there shall be no PostScript XObjects");
        }
        if is("Subtype", "Form") && dict.contains_key("Ref") {
            found.at(GRAPHICS, place, "there shall be no reference XObjects");
        }
        if is("Subtype", "Form") && dict.contains_key("OPI") {
            found.at(GRAPHICS, place, "there shall be no OPI information");
        }
        if level == PdfaLevel::A4e && dict.has_type("3D") && !is("Subtype", "U3D") && !is("Subtype", "PRC") {
            found.at(ANNOTATIONS, place, "a 3D model shall be U3D or PRC");
        }
    }

    /// Checks a file specification. `examined` has the results for the
    /// embedded files, which several specifications can share.
    #[expect(clippy::too_many_arguments, reason = "all are different things")]
    fn pdfa_file(
        &self,
        id: Option<ObjectId>,
        dict: &Dictionary,
        level: PdfaLevel,
        is_associated: bool,
        depth: usize,
        examined: &mut BTreeMap<ObjectId, std::result::Result<(), String>>,
        found: &mut Findings,
    ) {
        let name = match self.pdfa_entry(dict, "UF").or_else(|| self.pdfa_entry(dict, "F")) {
            Some(Object::String(s)) => telchar_syntax::decode_text_string(s.as_bytes()).map(|t| t.text).ok(),
            _ => None,
        };
        let place = match (name, id) {
            (Some(name), _) => format!("the file {name:?}"),
            (None, Some(id)) => format!("the file specification {id}"),
            (None, None) => "a file specification".into(),
        };
        if dict.contains_key("EF") && !(dict.contains_key("F") && dict.contains_key("UF")) {
            found.at(FILES, &place, "the file specification shall have the entries F and UF");
        }
        if level.part() != 2 && self.pdfa_entry(dict, "AFRelationship").is_none_or(|o| o.as_name().is_none()) {
            found.at(FILES, &place, "the file specification shall have an AFRelationship");
        }
        if level.part() == 3 && !is_associated {
            found.at(FILES, &place, "the file specification shall be in the AF of the document or of a part of it");
        }
        let embedded = self.pdfa_dictionary(dict, "EF");
        let streams: BTreeSet<ObjectId> = embedded.iter().filter_map(|(_, o)| o.as_reference()).collect();
        for stream in streams {
            let Ok(Some(entries)) = self.file().stream_dictionary(stream) else { continue };
            if level.part() != 2 && !is_media_type(entries.get_name("Subtype").map(Name::as_bytes).unwrap_or_default())
            {
                found.at(FILES, &place, "the embedded file shall have a media type (Subtype)");
            }
            if matches!(level, PdfaLevel::A2b | PdfaLevel::A2u | PdfaLevel::A4)
                && let Err(what) = examined.entry(stream).or_insert_with(|| self.embedded_pdfa(stream, level, depth))
            {
                found.at(FILES, &place, what);
            }
        }
    }

    /// Whether an embedded file can be part of a PDF/A-2 or PDF/A-4 file.
    fn embedded_pdfa(&self, stream: ObjectId, host: PdfaLevel, depth: usize) -> std::result::Result<(), String> {
        let not_pdfa = || {
            match host.part() {
                2 => "PDF/A-2 only permits embedded files that are PDF/A-1 or PDF/A-2",
                _ => "only PDF/A-4f permits embedded files that are not PDF/A",
            }
            .to_owned()
        };
        let data = self.embedded_data(stream).map_err(|e| e.message)?;
        let doc = Document::open(&data).map_err(|_| not_pdfa())?;
        let part = doc.xmp().ok().flatten().and_then(|xmp| Some(xmp.text(PDFA_ID, "part")?.to_owned()));
        match (part.as_deref(), doc.pdfa_level()) {
            (Some("1"), _) => Ok(()),
            (Some("2" | "4"), Some(level)) if level.part() > host.part() => Err(not_pdfa()),
            (Some("2" | "4"), Some(level)) if depth < MAX_EMBEDDED => match doc.pdfa_findings(level, depth + 1).first()
            {
                None => Ok(()),
                Some(first) => Err(format!("the embedded file does not follow {level}: {}", first.message)),
            },
            (Some("2" | "4"), Some(_)) => Err("the files are embedded in each other too deeply".into()),
            _ => Err(not_pdfa()),
        }
    }
}

/// Whether a level permits annotations of a type.
pub(crate) fn permits_annotation(level: PdfaLevel, kind: &str) -> bool {
    match kind {
        "Text" | "Link" | "FreeText" | "Line" | "Square" | "Circle" | "Polygon" | "PolyLine" | "Highlight"
        | "Underline" | "Squiggly" | "StrikeOut" | "Stamp" | "Caret" | "Ink" | "Popup" | "Widget" | "PrinterMark"
        | "TrapNet" | "Watermark" | "Redact" => true,
        "FileAttachment" => level.is_old() || level == PdfaLevel::A4f,
        "Projection" => !level.is_old(),
        "3D" | "RichMedia" => level == PdfaLevel::A4e,
        _ => false,
    }
}

/// Whether a level permits an action.
pub(crate) fn permits_action(level: PdfaLevel, kind: &str, dict: &Dictionary) -> bool {
    match kind {
        "GoTo" | "GoToR" | "GoToE" | "Thread" | "URI" | "SubmitForm" => true,
        "Named" => {
            let is_known = |n: &Name| ["NextPage", "PrevPage", "FirstPage", "LastPage"].iter().any(|k| *n == **k);
            dict.get_name("N").is_some_and(is_known)
        }
        "JavaScript" | "RichMediaExecute" | "GoToDp" => !level.is_old(),
        "SetOCGState" | "GoTo3DView" => level == PdfaLevel::A4e,
        _ => false,
    }
}

/// Whether PDF/A-4 permits actions for an event.
pub(crate) fn permits_event(key: &Name) -> bool {
    ["E", "X", "D", "U", "Fo", "Bl"].iter().any(|known| *key == **known)
}

pub(crate) fn each_dictionary(object: &Object, is_top: bool, depth: usize, visit: &mut dyn FnMut(&Dictionary, bool)) {
    let Some(depth) = depth.checked_sub(1) else { return };
    match object {
        Object::Array(items) => items.iter().for_each(|o| each_dictionary(o, false, depth, visit)),
        Object::Dictionary(dict) => {
            visit(dict, is_top);
            dict.iter().for_each(|(_, o)| each_dictionary(o, false, depth, visit));
        }
        _ => {}
    }
}

pub(crate) fn has_private_use(text: &str) -> bool {
    text.chars().any(|c| matches!(u32::from(c), 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x10_0000..=0x10_FFFD))
}

pub(crate) fn is_media_type(name: &[u8]) -> bool {
    let is_part = |part: &[u8]| {
        !part.is_empty() && part.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+' | b'.'))
    };
    let mut parts = name.split(|b| *b == b'/');
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if is_part(a) && is_part(b))
}

/// Checks the header of a packet, and the prefixes that PDF/A prescribes.
pub(crate) fn check_packet(xml: &str, place: &str, level: PdfaLevel, found: &mut Findings) {
    let header = xml.split_once("<?xpacket").and_then(|(_, rest)| rest.split_once("?>")).map_or("", |(h, _)| h);
    for name in ["bytes", "encoding"] {
        if header.split(name).skip(1).any(|rest| rest.trim_start().starts_with('=')) {
            found.at(METADATA, place, format!("the header of the packet shall not have the attribute {name}"));
        }
    }
    let mut prefixes = vec![(PDFA_ID, "pdfaid")];
    if level.is_old() {
        prefixes.extend(xmp_schema::PREFIXES);
    }
    for (uri, prefix) in prefixes {
        if let Some(other) = prefixes_of(xml, uri).iter().find(|p| **p != prefix) {
            found.at(METADATA, place, format!("the prefix of {uri} shall be {prefix}, not {other:?}"));
        }
    }
}

/// The prefixes that XML declares for a namespace; empty for the default
/// namespace.
pub(crate) fn prefixes_of<'x>(xml: &'x str, uri: &str) -> Vec<&'x str> {
    let mut out = Vec::new();
    for (at, _) in xml.match_indices(uri) {
        let is_whole = xml[at + uri.len()..].starts_with(['"', '\'']);
        let before = xml[..at].strip_suffix(['"', '\'']).map(str::trim_end).and_then(|b| b.strip_suffix('='));
        let (true, Some(before)) = (is_whole, before) else { continue };
        let name = before.trim_end();
        let name = name.rsplit(|c: char| c.is_whitespace()).next().unwrap_or(name);
        if name == "xmlns" {
            out.push("");
        } else if let Some(prefix) = name.strip_prefix("xmlns:") {
            out.push(prefix);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_types() {
        for name in ["text/xml", "application/vnd.ms-excel", "image/svg+xml"] {
            assert!(is_media_type(name.as_bytes()), "{name}");
        }
        for name in ["", "xml", "text/", "/xml", "text/xml/2", "text/x ml"] {
            assert!(!is_media_type(name.as_bytes()), "{name}");
        }
    }

    #[test]
    fn packet_headers() {
        let check = |xml: &str| {
            let mut found = Findings::default();
            check_packet(xml, "here", PdfaLevel::A3b, &mut found);
            found.list.len()
        };
        assert_eq!(check("<?xpacket begin=\"\" id=\"W5\"?><a/>"), 0);
        assert_eq!(check("<?xpacket begin=\"\" bytes=\"100\"?>"), 1);
        assert_eq!(check("<?xpacket begin='' encoding = 'UTF-8' bytes='1'?>"), 2);
        assert_eq!(check(&format!("<a xmlns:pdfaid=\"{PDFA_ID}\"/>")), 0);
        assert_eq!(check(&format!("<a xmlns:id='{PDFA_ID}'/>")), 1);
        assert_eq!(check(&format!("<a\nxmlns = '{PDFA_ID}'/>")), 1);
        // Text and longer names are something else.
        assert_eq!(check(&format!("<a xmlns:id='{PDFA_ID}x/'>{PDFA_ID}</a>")), 0);
    }

    #[test]
    fn private_use_characters() {
        assert!(!has_private_use("Größe \u{1F600}"));
        assert!(has_private_use("a\u{E000}"));
        assert!(has_private_use("\u{F0001}"));
    }

    #[test]
    fn names_of_levels() {
        let levels = [
            PdfaLevel::A2b,
            PdfaLevel::A2u,
            PdfaLevel::A3b,
            PdfaLevel::A3u,
            PdfaLevel::A4,
            PdfaLevel::A4e,
            PdfaLevel::A4f,
        ];
        let names = levels.map(|level| level.to_string());
        assert_eq!(names, ["PDF/A-2b", "PDF/A-2u", "PDF/A-3b", "PDF/A-3u", "PDF/A-4", "PDF/A-4e", "PDF/A-4f"]);
    }
}
