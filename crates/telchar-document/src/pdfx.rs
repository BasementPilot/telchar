//! PDF/X-4 (ISO 15930-7): files for print production. Writing them with
//! [`DocumentBuilder::pdf_x4`], and checking files with
//! [`Document::check_pdfx`].
//!
//! The text of ISO 15930-7 was not available when this was written. The
//! rules are those on which several public sources agree (ADR 0033); where
//! only the standard can decide, a file gets a message in
//! [`PdfxReport::unsettled`]. An empty report is therefore no proof of
//! conformance.

use crate::builder::DocumentBuilder;
use crate::geometry::Rect;
use crate::icc::{IccClass, IccColorSpace};
use crate::metadata::Metadata;
use crate::metadata_reader::same;

use crate::output_intent::{OutputIntent, OutputIntentSubtype};
use crate::production::Trapped;
use crate::reader::{Document, PageInfo};
use crate::tags::Push;
use crate::xmp::{Xmp, XmpProperty, namespace};
use telchar_file::{Diagnostic, Version};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, PdfDate, Result};

/// The namespace of the identification.
const PDFX_ID: &str = "http://www.npes.org/pdfx/ns/id/";
const X4: &str = "PDF/X-4";
/// Stands for the identifier until the content of the file is known.
const NO_ID: &str = "uuid:00000000-0000-0000-0000-000000000000";
/// Programs round the corners of page boxes differently.
const TOLERANCE: f64 = 0.01;

const IDENTIFICATION: &str = "PDF/X-4 identification";
const METADATA: &str = "PDF/X-4 metadata";
const INTENT: &str = "PDF/X-4 output intent";
const BOXES: &str = "PDF/X-4 page boxes";
const INTERACTION: &str = "PDF/X-4 interaction";
const FORBIDDEN: &str = "PDF/X-4 forbidden features";
const COLOR: &str = "PDF/X-4 colour";

fn err(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, m)
}

/// The result of [`Document::check_pdfx`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfxReport {
    /// Violations of rules of PDF/X-4.
    pub problems: Vec<Diagnostic>,
    /// Features for which only the text of ISO 15930-7 can tell whether
    /// PDF/X-4 permits them.
    pub unsettled: Vec<Diagnostic>,
}

impl PdfxReport {
    /// Whether there are no messages of either kind.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.problems.is_empty() && self.unsettled.is_empty()
    }
}

impl DocumentBuilder {
    /// A document for print production that follows the known rules of
    /// PDF/X-4 (see the [module](crate::pdfx)).
    ///
    /// The metadata need a title and both dates. `trapped` is `False` unless
    /// they say otherwise, and the properties `xmpMM:DocumentID`,
    /// `VersionID` and `RenditionClass` are added if they are missing. The
    /// output intent needs the profile of a printing condition.
    ///
    /// Every page needs a [`PageBox::Trim`](crate::PageBox::Trim) or
    /// [`PageBox::Art`](crate::PageBox::Art), and device colours have to fit
    /// the output intent. [`DocumentBuilder::finish`] examines the file with
    /// [`Document::check_pdfx`] and returns an error instead of a file if
    /// there is any message.
    pub fn pdf_x4(metadata: &Metadata, intent: &OutputIntent) -> Result<Self> {
        if metadata.title.as_ref().is_none_or(|t| t.trim().is_empty()) {
            return Err(err("PDF/X-4 needs a title"));
        }
        if metadata.created.is_none() || metadata.modified.is_none() {
            return Err(err("PDF/X-4 needs the dates of creation and modification"));
        }
        if intent.subtype != OutputIntentSubtype::PdfX {
            return Err(err("PDF/X-4 needs an output intent of the subtype GTS_PDFX"));
        }
        let mut metadata = metadata.clone();
        metadata.trapped.get_or_insert(Trapped::False);
        for (uri, name, value) in [
            (PDFX_ID, "GTS_PDFXVersion", X4),
            (namespace::XMP_MM, "DocumentID", NO_ID),
            (namespace::XMP_MM, "VersionID", "1"),
            (namespace::XMP_MM, "RenditionClass", "default"),
        ] {
            if !metadata.properties.iter().any(|p| p.is(uri, name)) {
                metadata.properties.push(XmpProperty::new(uri, name, value)?);
            }
        }
        let mut doc = Self::with_version(Version { major: 1, minor: 6 });
        doc.pdfx = true;
        doc.set_metadata(&metadata)?;
        doc.add_output_intent(intent)?;
        Ok(doc)
    }
}

/// Completes a file of [`DocumentBuilder::pdf_x4`] and checks it.
pub(crate) fn complete(mut bytes: Vec<u8>) -> Result<Vec<u8>> {
    // Metadata are never compressed, and both identifiers have the same length.
    let element = format!("<xmpMM:DocumentID>{NO_ID}");
    if let Some(at) = bytes.windows(element.len()).position(|w| w == element.as_bytes()) {
        let (at, id) = (at + element.len() - NO_ID.len(), uuid(&bytes)?);
        bytes[at..at + NO_ID.len()].copy_from_slice(id.as_bytes());
    }
    let report = Document::open(&bytes)?.check_pdfx();
    let messages: Vec<String> =
        report.problems.iter().chain(&report.unsettled).map(|d| format!("{}: {}", d.clause, d.message)).collect();
    if messages.is_empty() { Ok(bytes) } else { Err(err(messages.join("; "))) }
}

/// An identifier from that of the file, which depends on all of its content.
fn uuid(bytes: &[u8]) -> Result<String> {
    let doc = Document::open(bytes)?;
    let id = doc.file().trailer().get_array("ID").and_then(|a| a.first().cloned());
    let Some(Object::String(id)) = id else { return Err(err("the file has no identifier")) };
    let mut id: [u8; 16] = id.as_bytes().try_into().map_err(|_| err("the file identifier shall have 16 bytes"))?;
    // Version 8, made by the application, and the variant of RFC 9562.
    id[6] = id[6] & 0x0F | 0x80;
    id[8] = id[8] & 0x3F | 0x80;
    let hex: Vec<String> = id.iter().map(|b| format!("{b:02x}")).collect();
    let part = |range: std::ops::Range<usize>| hex[range].concat();
    Ok(format!("uuid:{}-{}-{}-{}-{}", part(0..4), part(4..6), part(6..8), part(8..10), part(10..16)))
}

impl Document<'_> {
    /// Checks the document against the rules of PDF/X-4 that are known (see
    /// the [module](crate::pdfx)). [`Document::check`] examines what applies
    /// to all PDF files.
    ///
    /// Not examined are entries that only a program for PDF 1.7 or later knows
    /// and that do not change what is printed.
    #[must_use]
    pub fn check_pdfx(&self) -> PdfxReport {
        let mut report = PdfxReport::default();
        let PdfxReport { problems, unsettled } = &mut report;
        let mut push = |clause: &'static str, message: String| problems.push(Diagnostic { clause, message });
        let mut ask = |clause: &'static str, message: String| unsettled.push(Diagnostic { clause, message });
        if self.version() >= Version::PDF_2_0 {
            push(IDENTIFICATION, format!("PDF/X-4 is based on PDF 1.6, but the file has version {}", self.version()));
        }
        if self.file().encryption().is_some() {
            push(FORBIDDEN, "the file shall not be encrypted".into());
        }
        self.pdfx_metadata(&mut push);
        let device = self.pdfx_intent(&mut push);
        match self.pages() {
            Err(e) => push("PDF/X-4 pages", format!("the pages cannot be read: {}", e.message)),
            Ok(pages) => {
                for (index, page) in pages.iter().enumerate() {
                    if page.dict.contains_key("OutputIntents") {
                        push(INTENT, format!("page {} shall not have output intents of its own", index + 1));
                    }
                    self.pdfx_boxes(index + 1, page, &mut push, &mut ask);
                }
                self.pdfx_content(&pages, device, &mut push, &mut ask);
            }
        }
        self.pdfx_interaction(&mut push, &mut ask);
        self.pdfx_preferences(&mut ask);
        self.pdfx_objects(&mut push, &mut ask);
        report
    }

    fn pdfx_metadata(&self, push: &mut Push<'_>) {
        let xmp = match self.xmp() {
            Ok(Some(xmp)) => xmp,
            Ok(None) => return push(METADATA, "the document shall have a metadata stream".into()),
            Err(e) => return push(METADATA, format!("the metadata cannot be read: {}", e.message)),
        };
        match xmp.text(PDFX_ID, "GTS_PDFXVersion") {
            Some(X4) => {}
            Some(other) => push(IDENTIFICATION, format!("pdfxid:GTS_PDFXVersion is {other:?}, not {X4:?}")),
            None => push(IDENTIFICATION, "the metadata shall contain pdfxid:GTS_PDFXVersion".into()),
        }
        if xmp.to_metadata().title.is_none_or(|t| t.trim().is_empty()) {
            push(METADATA, "dc:title is missing".into());
        }
        for (uri, prefix, name) in [
            (namespace::XMP, "xmp", "CreateDate"),
            (namespace::XMP, "xmp", "ModifyDate"),
            (namespace::XMP, "xmp", "MetadataDate"),
            (namespace::XMP_MM, "xmpMM", "DocumentID"),
            (namespace::XMP_MM, "xmpMM", "VersionID"),
            (namespace::XMP_MM, "xmpMM", "RenditionClass"),
        ] {
            if xmp.text(uri, name).is_none_or(|t| t.trim().is_empty()) {
                push(METADATA, format!("{prefix}:{name} is missing"));
            }
        }
        match xmp.text(namespace::PDF, "Trapped") {
            Some("True" | "False") => {}
            Some(other) => push(METADATA, format!("pdf:Trapped shall be True or False, not {other:?}")),
            None => push(METADATA, "pdf:Trapped is missing".into()),
        }
        self.pdfx_info(&xmp, push);
    }

    /// The information dictionary may be missing, but shall not contradict
    /// the metadata stream.
    fn pdfx_info(&self, xmp: &Xmp, push: &mut Push<'_>) {
        if let Ok(Some(info)) = self.resolved_dictionary(self.file().trailer(), "Info")
            && let Some(name) = info.get_name("Trapped")
            && xmp.text(namespace::PDF, "Trapped").is_some_and(|t| t.as_bytes() != name.as_bytes())
        {
            push(METADATA, format!("Trapped is {name:?} in Info, but not in the metadata stream"));
        }
        let metadata = xmp.to_metadata();
        for (key, value) in self.info().unwrap_or_default() {
            let equal = |other: &Option<String>| other.as_deref().unwrap_or_default() == value;
            let date = |other: &Option<PdfDate>| match (PdfDate::parse(&value), other) {
                (Ok(a), Some(b)) => same(&a, b),
                _ => false,
            };
            let agrees = match key.as_str() {
                "Title" => equal(&metadata.title),
                "Subject" => equal(&metadata.subject),
                "Keywords" => equal(&metadata.keywords),
                "Creator" => equal(&metadata.creator_tool),
                "Producer" => equal(&metadata.producer),
                "Author" => ["; ", ", "].iter().any(|separator| metadata.authors.join(separator) == value),
                "CreationDate" => date(&metadata.created),
                "ModDate" => date(&metadata.modified),
                "GTS_PDFXVersion" => value == X4,
                _ => true,
            };
            // Empty entries say nothing.
            if !agrees && !value.is_empty() {
                push(METADATA, format!("{key} is {value:?} in Info, but not in the metadata stream"));
            }
        }
    }

    /// Checks the output intents. Returns the colour space of the intended
    /// device, if it is known.
    fn pdfx_intent(&self, push: &mut Push<'_>) -> Option<IccColorSpace> {
        let intents = match self.output_intents() {
            Ok(intents) => intents,
            Err(e) => {
                push(INTENT, format!("the output intents cannot be read: {}", e.message));
                return None;
            }
        };
        let intents: Vec<_> = intents.iter().filter(|i| i.subtype == OutputIntentSubtype::PdfX).collect();
        let [intent] = intents.as_slice() else {
            push(INTENT, format!("the document shall have one output intent GTS_PDFX, but has {}", intents.len()));
            return None;
        };
        if intent.identifier.is_empty() {
            push(INTENT, "OutputConditionIdentifier is missing".into());
        }
        let Some(profile) = &intent.profile else {
            push(INTENT, "the profile of the printing condition shall be embedded (DestOutputProfile)".into());
            return None;
        };
        if profile.class() != IccClass::Output {
            push(INTENT, format!("the profile shall be one for printers, not of the class {:?}", profile.class()));
        }
        if profile.color_space() == IccColorSpace::Lab {
            push(INTENT, "the profile shall be one for gray, RGB or CMYK".into());
            return None;
        }
        Some(profile.color_space())
    }

    fn pdfx_boxes(&self, number: usize, page: &PageInfo, push: &mut Push<'_>, ask: &mut Push<'_>) {
        let read = |key: &str| {
            let value = self.file().resolve(page.dict.get(key)?).ok()?;
            Rect::from_object(&value).ok()
        };
        let (trim, art, bleed) = (read("TrimBox"), read("ArtBox"), read("BleedBox"));
        let (name, finished) = match (trim, art) {
            (Some(trim), None) => ("TrimBox", trim),
            (None, Some(art)) => ("ArtBox", art),
            (Some(trim), Some(_)) => {
                push(BOXES, format!("page {number} shall not have both TrimBox and ArtBox"));
                ("TrimBox", trim)
            }
            (None, None) => return push(BOXES, format!("page {number} shall have a TrimBox or an ArtBox")),
        };
        let media = ("MediaBox", page.media_box);
        let pairs = [
            (name, finished, bleed.map(|b| ("BleedBox", b))),
            (name, finished, Some(media)),
            ("BleedBox", bleed.unwrap_or(finished), bleed.map(|_| media)),
        ];
        for (inner, rect, outer) in pairs {
            if let Some((label, outer)) = outer
                && !contains(&outer, &rect)
            {
                push(BOXES, format!("the {inner} of page {number} extends beyond its {label}"));
            }
        }
        if !contains(&page.crop_box, &finished) {
            ask(BOXES, format!("the {name} of page {number} extends beyond its CropBox"));
        }
        let annotations = match self.annotations(page) {
            Ok(annotations) => annotations,
            Err(e) => return push(INTERACTION, format!("annotations of page {number} cannot be read: {}", e.message)),
        };
        for (index, annotation) in annotations.iter().enumerate() {
            let kind = annotation.subtype.as_str();
            let label = format!("the annotation {} ({kind}) of page {number}", index + 1);
            let inside = |area: &Rect| overlap(&annotation.rect, area);
            if matches!(kind, "Popup" | "TrapNet") {
                continue;
            }
            if inside(&finished) {
                push(INTERACTION, format!("{label} shall be outside of the {name}"));
            } else if kind != "PrinterMark" && bleed.as_ref().is_some_and(inside) {
                push(INTERACTION, format!("{label} shall be outside of the BleedBox"));
            } else if kind != "PrinterMark" && bleed.is_none() && inside(&page.crop_box) {
                // The CropBox is the default of BleedBox.
                ask(INTERACTION, format!("{label} is in the CropBox of a page without BleedBox"));
            }
        }
    }

    fn pdfx_interaction(&self, push: &mut Push<'_>, ask: &mut Push<'_>) {
        match self.actions() {
            Ok(actions) => {
                for action in actions {
                    push(INTERACTION, format!("{}: there shall be no actions ({})", action.place, action.kind));
                }
            }
            Err(e) => push(INTERACTION, format!("the actions cannot be read: {}", e.message)),
        }
        match self.form_fields() {
            Ok(fields) => {
                for field in fields {
                    if field.field_type.as_ref().is_some_and(|t| *t == "Sig") {
                        ask(INTERACTION, format!("the form field {:?} is for a signature", field.name));
                    } else {
                        push(INTERACTION, format!("there shall be no form fields such as {:?}", field.name));
                    }
                }
            }
            Err(e) => push(INTERACTION, format!("the form fields cannot be read: {}", e.message)),
        }
        if let Ok(Some(form)) = self.resolved_dictionary(self.catalog(), "AcroForm")
            && form.contains_key("XFA")
        {
            push(INTERACTION, "there shall be no XFA form".into());
        }
        if let Ok(Some(layers)) = self.resolved_dictionary(self.catalog(), "OCProperties") {
            let mut configurations = vec![layers.get("D").cloned().unwrap_or(Object::Null)];
            let others = layers.get("Configs").and_then(|o| self.file().resolve(o).ok());
            configurations.extend(others.iter().filter_map(Object::as_array).flatten().cloned());
            let automatic = |o: &Object| {
                self.file().resolve(o).is_ok_and(|o| o.as_dictionary().is_some_and(|d| d.contains_key("AS")))
            };
            if configurations.iter().any(automatic) {
                ask(INTERACTION, "a configuration of layers changes their states automatically (AS)".into());
            }
        }
    }

    /// Viewer preferences that choose a page boundary.
    fn pdfx_preferences(&self, ask: &mut Push<'_>) {
        let Ok(Some(preferences)) = self.resolved_dictionary(self.catalog(), "ViewerPreferences") else { return };
        for key in ["ViewArea", "ViewClip", "PrintArea", "PrintClip"] {
            // The CropBox is the default of all of them (Table 147).
            let value = preferences.get(key).and_then(|o| self.file().resolve(o).ok()).unwrap_or(Object::Null);
            if value != Object::Null && value.as_name().is_none_or(|n| *n != "CropBox") {
                ask(BOXES, format!("{key} in the viewer preferences selects another boundary than the CropBox"));
            }
        }
    }

    /// The version of a stream with an ICC profile that is newer than 4.2.
    /// PDF 1.6 names ICC.1:2003-09 (4.1); the files that the Ghent Workgroup
    /// publishes for PDF/X-4 have profiles with the version 4.2, too.
    fn newer_profile(&self, stream: &telchar_syntax::Stream) -> Option<(u8, u8)> {
        stream.dict.get_integer("N").filter(|_| !stream.dict.contains_key("Type"))?;
        let data = self.stream_data(stream).ok()?;
        let version = (*data.get(8)?, *data.get(9)? >> 4);
        (data.get(36..40) == Some(b"acsp") && version > (4, 2)).then_some(version)
    }

    /// What a file shall not contain, wherever it is.
    fn pdfx_objects(&self, push: &mut Push<'_>, ask: &mut Push<'_>) {
        for id in self.file().object_ids() {
            let body = match self.file().get(id) {
                Ok(Some(body)) => body,
                Ok(None) => continue,
                Err(e) => {
                    push("PDF/X-4 objects", format!("object {id} cannot be read: {}", e.message));
                    continue;
                }
            };
            let dict = match &body {
                IndirectBody::Stream(stream) => &stream.dict,
                IndirectBody::Object(Object::Dictionary(d)) => {
                    if d.contains_key("DestOutputProfileRef") {
                        push(INTENT, format!("{id}: the profile shall be in the file, not referred to"));
                    }
                    continue;
                }
                IndirectBody::Object(_) => continue,
            };
            if let IndirectBody::Stream(stream) = &body
                && let Some((major, minor)) = self.newer_profile(stream)
            {
                ask(COLOR, format!("{id}: the ICC profile has version {major}.{minor}, which is newer than 4.2"));
            }
            if dict.contains_key("F") {
                push(FORBIDDEN, format!("{id}: the data of a stream shall not be in another file"));
            }
            if self.filter_names(dict).iter().any(|n| *n == "LZWDecode") {
                push(FORBIDDEN, format!("{id}: the filter LZWDecode shall not be used"));
            }
            if dict.has_type("EmbeddedFile") {
                ask(FORBIDDEN, format!("{id} is an embedded file"));
            }
            let is = |key: &str, value: &str| dict.get_name(key).is_some_and(|n| *n == value);
            let (is_form, is_image) = (is("Subtype", "Form"), is("Subtype", "Image"));
            if is("Subtype", "PS") || (is_form && (is("Subtype2", "PS") || dict.contains_key("PS"))) {
                push(FORBIDDEN, format!("{id}: there shall be no PostScript XObjects"));
            }
            if is_form && dict.contains_key("Ref") {
                push(FORBIDDEN, format!("{id}: there shall be no reference XObjects"));
            }
            if (is_form || is_image) && dict.contains_key("OPI") {
                push(FORBIDDEN, format!("{id}: there shall be no OPI information"));
            }
            if is_image && dict.contains_key("Alternates") {
                ask(FORBIDDEN, format!("{id}: the image has alternate images"));
            }
        }
    }

    /// The names of the filters of a stream.
    pub(crate) fn filter_names(&self, dict: &Dictionary) -> Vec<Name> {
        let Some(filter) = dict.get("Filter").and_then(|f| self.file().resolve(f).ok()) else { return Vec::new() };
        let list = filter.as_array().unwrap_or(std::slice::from_ref(&filter));
        list.iter().filter_map(|f| self.file().resolve(f).ok()?.as_name().cloned()).collect()
    }
}

fn contains(outer: &Rect, inner: &Rect) -> bool {
    inner.llx >= outer.llx - TOLERANCE
        && inner.lly >= outer.lly - TOLERANCE
        && inner.urx <= outer.urx + TOLERANCE
        && inner.ury <= outer.ury + TOLERANCE
}

/// Whether the rectangles have an area in common, not only an edge.
fn overlap(a: &Rect, b: &Rect) -> bool {
    a.llx < b.urx - TOLERANCE && b.llx < a.urx - TOLERANCE && a.lly < b.ury - TOLERANCE && b.lly < a.ury - TOLERANCE
}
