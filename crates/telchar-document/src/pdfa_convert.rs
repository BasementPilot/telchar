//! Converting existing files to PDF/A (ADR 0047). What has one certain
//! meaning is repaired, what PDF/A forbids is removed, and what cannot be
//! decided here is reported instead of a file. The rules are those of
//! [`crate::pdfa`]; the repairs of single objects are in
//! [`crate::pdfa_repair`].

use crate::annotation_reader::annotation_list;
use crate::color::ColorSpace;
use crate::content_use::{Devices, GRAY, NONE, RGB, Visitor};
use crate::font_embed::GivenFont;
use crate::form_reader::{FieldType, FieldValue};
use crate::geometry::Rect;
use crate::icc::{IccColorSpace, IccProfile};
use crate::metadata::Metadata;
use crate::output_intent::{OutputIntent, OutputIntentSubtype};
use crate::pdfa::{PdfaLevel, check_packet, identified, permits_annotation};
use crate::pdfa_repair::Repair;
use crate::reader::{Document, PageInfo};
use crate::redaction::remove_signatures;
use crate::rewrite::Rewrite;
use crate::structure::err;
use crate::xmp::namespace::DC;
use crate::xmp::{Xmp, XmpProperty, XmpValue};
use crate::xmp_schema::{EXTENSION, Schemas, XmpSchema};
use crate::{DocumentBuilder, StandardType, standard::NAMESPACE_PDF_1_7};
use std::collections::BTreeSet;
use telchar_file::{Diagnostic, FdfFile, IncrementalUpdate, Version, XrefMode};
use telchar_filters::{Level, encode_zlib};
use telchar_fonts::Font;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, Result, Stream, encode_text_string};

const PDFA_ID: &str = "http://www.aiim.org/pdfa/ns/id/";
const PDFUA_ID: &str = "http://www.aiim.org/pdfua/ns/id/";
const PDFX_ID: &str = "http://www.npes.org/pdfx/ns/id/";
const PDFX: &str = "http://ns.adobe.com/pdfx/1.3/";
/// Values of an annotation that matter for its look are nested less deeply.
const MAX_NESTING: usize = 8;
/// At most so many values of all annotations are examined to draw them, or a
/// few for each byte of a large file.
const MAX_VALUES: usize = 1_000_000;
const VALUES_PER_BYTE: usize = 4;
/// If one field cannot be drawn, at most so many are tried one by one.
const MAX_SINGLE_FIELDS: usize = 200;

/// How [`Document::convert_to_pdfa`] works.
#[derive(Debug, Clone, Default)]
pub struct PdfaOptions {
    intent: Option<OutputIntent>,
    remove_signatures: bool,
    decrypt: bool,
    fonts: Vec<GivenFont>,
}

impl PdfaOptions {
    /// Takes the output intent from the document, or sRGB if it has none,
    /// and fails rather than lose a signature or the encryption.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The output intent of the new file. If the document uses `DeviceCMYK`,
    /// its profile has to be one for CMYK: only the author knows for which
    /// printing condition the inks are meant.
    #[must_use]
    pub fn output_intent(mut self, intent: OutputIntent) -> Self {
        self.intent = Some(intent);
        self
    }

    /// A font for text whose font is not embedded. It is used for fonts with
    /// the name of the font file; `Arial,Bold` and `Arial-BoldMT` are the same.
    ///
    /// A font is only embedded if it has all the characters that are shown,
    /// with the widths that the document states, so that everything stays in
    /// its place. Otherwise `problems` says why.
    #[must_use]
    pub fn font(mut self, font: Font) -> Self {
        self.fonts.push(GivenFont { name: None, font });
        self
    }

    /// Like [`font`](Self::font), for a font that has another name in the
    /// document. Letters can look different then. The names that need this
    /// most often are those of the standard fonts (ISO 32000-2 9.6.2.2), such
    /// as `Helvetica`, for which there are fonts with the same widths.
    #[must_use]
    pub fn font_for(mut self, name: impl Into<String>, font: Font) -> Self {
        self.fonts.push(GivenFont { name: Some(name.into()), font });
        self
    }

    /// Permits documents that are signed. The signatures are removed, because
    /// they cannot stay valid.
    #[must_use]
    pub fn remove_signatures(mut self) -> Self {
        self.remove_signatures = true;
        self
    }

    /// Permits encrypted documents. PDF/A files are never encrypted.
    #[must_use]
    pub fn decrypt(mut self) -> Self {
        self.decrypt = true;
        self
    }
}

/// Something that [`Document::convert_to_pdfa`] has changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfaChange {
    /// What was changed.
    pub what: String,
    /// How often.
    pub count: usize,
    /// Whether something is missing now that the document had, such as a
    /// script. Otherwise only the way in which it is stored has changed.
    pub is_loss: bool,
}

impl std::fmt::Display for PdfaChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { what, count, .. } = self;
        if *count == 1 { f.write_str(what) } else { write!(f, "{what} ({count} times)") }
    }
}

/// The result of [`Document::convert_to_pdfa`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PdfaConversion {
    /// The new file, for which [`Document::check_pdfa`] has no messages.
    /// `None` if there are `problems`.
    pub pdf: Option<Vec<u8>>,
    /// What was changed, the losses first.
    pub changes: Vec<PdfaChange>,
    /// What is in the way of PDF/A and has to be solved where the document
    /// comes from, such as fonts that are not embedded and
    /// for which no font was given.
    pub problems: Vec<Diagnostic>,
}

/// The changes, each with their number.
#[derive(Debug, Default)]
pub(crate) struct Changes(Vec<PdfaChange>);

impl Changes {
    fn add(&mut self, what: &str, is_loss: bool) {
        match self.0.iter_mut().find(|c| c.what == what && c.is_loss == is_loss) {
            Some(change) => change.count += 1,
            None => self.0.push(PdfaChange { what: what.to_owned(), count: 1, is_loss }),
        }
    }

    pub(crate) fn fixed(&mut self, what: &str) {
        self.add(what, false);
    }

    pub(crate) fn lost(&mut self, what: &str) {
        self.add(what, true);
    }
}

/// The device colours that the content chooses, and the pages with
/// transparency, by their number from 1.
struct UsedDevices {
    all: Devices,
    page: usize,
    transparent: BTreeSet<usize>,
}

impl Visitor for UsedDevices {
    fn page(&mut self, number: usize, _: &PageInfo) {
        self.page = number;
    }

    fn transparency(&mut self, _: &str) {
        self.transparent.insert(self.page);
    }

    fn devices(&mut self, _: &str, devices: Devices, _: Option<&ColorSpace>, _: &str) {
        self.all = self.all.and(devices);
    }

    fn group(&mut self, _: &str, devices: Devices, _: Option<&ColorSpace>) {
        self.all = self.all.and(devices);
    }

    fn chosen(&mut self, _: &str, devices: Devices, _: Option<&ColorSpace>) {
        self.all = self.all.and(devices);
    }
}

impl Document<'_> {
    /// Converts the document to PDF/A (see the [module](crate::pdfa)), with
    /// the same look.
    ///
    /// Repaired is what has one certain meaning: the structure of the file,
    /// metadata, output intents, default colour spaces, flags and missing
    /// appearances of annotations, descriptions of attached files, and so on.
    /// What PDF/A forbids is removed, such as scripts, films and sounds; the
    /// pictures that stand for films stay. Attached files stay.
    ///
    /// A file is only returned if [`Document::check_pdfa`] has no message
    /// about it. Otherwise `problems` says what is in the way. Often these are
    /// fonts that are not embedded ([`PdfaOptions::font`]), or characters without Unicode values;
    /// [`PdfaLevel::A2b`] and [`PdfaLevel::A3b`] do not demand the latter.
    ///
    /// Choose a level of part 3 for documents up to PDF 1.7, and of part 4
    /// for PDF 2.0. Converting in the other direction works, too, but what is
    /// new in PDF 2.0 then means nothing to programs that only know PDF 1.7.
    /// [`PdfaLevel::A4`] only permits attached files that are PDF/A
    /// themselves, [`PdfaLevel::A4f`] all.
    ///
    /// ```
    /// use telchar_document::{Document, DocumentBuilder, PageBuilder, PdfaLevel, PdfaOptions, Rect};
    ///
    /// let mut doc = DocumentBuilder::new();
    /// doc.add_page(PageBuilder::new(Rect::a4()))?;
    /// let bytes = doc.finish()?;
    /// let result = Document::open(&bytes)?.convert_to_pdfa(PdfaLevel::A4, &PdfaOptions::new())?;
    /// let pdf = result.pdf.expect("nothing is in the way");
    /// assert_eq!(Document::open(&pdf)?.pdfa_level(), Some(PdfaLevel::A4));
    /// # Ok::<(), telchar_syntax::Error>(())
    /// ```
    pub fn convert_to_pdfa(&self, level: PdfaLevel, options: &PdfaOptions) -> Result<PdfaConversion> {
        let is_signed = self.permit_rewriting(options.remove_signatures, options.decrypt)?;
        let mut changes = Changes::default();
        if self.file().encryption().is_some() {
            changes.lost("the encryption was removed");
        }
        let mut current = None;
        if is_signed || self.file().encryption().is_some() {
            let mut objects = Rewrite::new(self.file());
            if is_signed {
                let mut catalog = self.catalog().clone();
                remove_signatures(&mut objects, &mut catalog, &self.form_fields()?)?;
                objects.set(self.catalog_id(), catalog);
                changes.lost("the signatures were removed");
            }
            let info = self.file().trailer().get_reference("Info");
            current = Some(objects.write(self.version(), XrefMode::Table, None, self.catalog_id(), info)?);
        }
        // Each step reads the result of the one before.
        let drawn = match &current {
            Some(bytes) => Document::open(bytes)?.draw_annotations(level, &mut changes)?,
            None => self.draw_annotations(level, &mut changes)?,
        };
        let current = drawn.or(current);
        let drawn = match &current {
            Some(bytes) => Document::open(bytes)?.draw_fields(&mut changes)?,
            None => self.draw_fields(&mut changes)?,
        };
        let current = drawn.or(current);
        let (pdf, reasons) = match &current {
            Some(bytes) => Document::open(bytes)?.written_as_pdfa(level, options, &mut changes)?,
            None => self.written_as_pdfa(level, options, &mut changes)?,
        };
        let mut problems = Document::open(&pdf)?.check_pdfa(level);
        if !problems.is_empty() {
            problems.extend(reasons.into_iter().map(|reason| Diagnostic { clause: "9.9", message: reason }));
        }
        let mut changes = changes.0;
        changes.sort_by_key(|change| !change.is_loss);
        Ok(PdfaConversion { pdf: problems.is_empty().then_some(pdf), changes, problems })
    }

    fn written_as_pdfa(
        &self,
        level: PdfaLevel,
        options: &PdfaOptions,
        changes: &mut Changes,
    ) -> Result<(Vec<u8>, Vec<String>)> {
        let mut catalog = self.catalog().clone();
        let mut repair =
            Repair { objects: Rewrite::new(self.file()), level, changes, default_rgb: None, fonts: Vec::new() };
        let embedded = self.embed_fonts(&options.fonts, &mut repair.objects, repair.changes)?;
        repair.fonts = embedded.direct;
        self.set_output_intent(&mut catalog, options.intent.as_ref(), &mut repair)?;
        if level.is_old() && self.version() >= Version::PDF_2_0 {
            self.map_new_types(&mut catalog, &mut repair)?;
        }
        let root = self.catalog_id();
        repair.pages(&self.pages()?)?;
        repair.catalog(&mut catalog)?;
        repair.objects.set(root, catalog);
        repair.everything(root)?;
        self.repair_object_metadata(&mut repair)?;

        let mut metadata = self.metadata_for(level, repair.changes)?;
        let complete = self.texts_in_all_languages(&metadata);
        let stated = self.resolved_dictionary(self.file().trailer(), "Info").ok().flatten().unwrap_or_default();
        let info = if level.is_old() {
            let mut info = stated;
            ["GTS_PDFXVersion", "GTS_PDFXConformance"].iter().for_each(|key| drop(info.remove(key.as_bytes())));
            for (key, value) in metadata.info_dictionary().unwrap_or_default().iter() {
                info.insert(key.clone(), value.clone());
            }
            (!info.is_empty()).then(|| repair.objects.add(info))
        } else {
            let known = |key: &Name| {
                let names = [
                    "Title",
                    "Author",
                    "Subject",
                    "Keywords",
                    "Creator",
                    "Producer",
                    "CreationDate",
                    "ModDate",
                    "Trapped",
                ];
                names.iter().any(|name| *key == **name)
            };
            let other: Vec<String> =
                stated.iter().filter(|(key, _)| !known(key)).map(|(key, _)| format!("{key:?}")).collect();
            if !other.is_empty() {
                let what = format!("own entries of the information dictionary were removed: {}", other.join(", "));
                repair.changes.lost(&what);
            }
            None
        };
        let stream = repair.objects.add(Object::Null);
        let mut catalog = repair.objects.get(root)?.and_then(dictionary_of).unwrap_or_default();
        catalog.set("Metadata", stream);
        repair.objects.set(root, catalog);
        let version =
            if level.is_old() { Version { major: 1, minor: 7 } } else { self.version().max(Version::PDF_2_0) };
        loop {
            let mut xml = identified(&metadata, level)?.to_xmp();
            if !complete.is_empty() {
                let mut xmp = Xmp::parse(&xml)?;
                complete.iter().for_each(|property| xmp.set(property.clone()));
                xml = xmp.to_xml();
            }
            repair.objects.set(stream, metadata_stream(xml));
            let pdf = repair.objects.write(version, XrefMode::ObjectStreams, None, root, info)?;
            let count = metadata.properties.len();
            metadata.properties.retain(|p| p.namespace() != PDFUA_ID);
            // A claim that was true before shall be true afterwards.
            if metadata.properties.len() == count || Document::open(&pdf)?.check_pdfua().is_empty() {
                return Ok((pdf, embedded.reasons));
            }
            repair.changes.lost("the metadata no longer claim PDF/UA, whose rules the file does not follow");
        }
    }

    /// The properties of which [`Metadata`] only has a part: titles and
    /// descriptions in several languages, and lists of languages.
    fn texts_in_all_languages(&self, metadata: &Metadata) -> Vec<XmpProperty> {
        let Ok(Some(xmp)) = self.xmp() else { return Vec::new() };
        let same_text = |name, text: &Option<String>| {
            let property = xmp.get(DC, name)?;
            let XmpValue::Alternatives(items) = &property.value else { return None };
            let has_languages = items.iter().all(|i| i.value.as_text().is_some() && i.language().is_some())
                && items.iter().any(|i| i.language() == Some("x-default"));
            (items.len() > 1 && has_languages && xmp.text(DC, name) == text.as_deref()).then_some(property)
        };
        let languages = xmp.get(DC, "language").filter(|property| {
            let XmpValue::Bag(items) = &property.value else { return false };
            let has = |language: &str| items.iter().any(|i| i.value.as_text() == Some(language));
            items.len() > 1 && metadata.language.as_deref().is_some_and(has)
        });
        [same_text("title", &metadata.title), same_text("description", &metadata.subject), languages]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }

    /// The metadata without what PDF/A does not permit.
    fn metadata_for(&self, level: PdfaLevel, changes: &mut Changes) -> Result<Metadata> {
        let xmp = match self.xmp() {
            Ok(xmp) => xmp,
            Err(_) => {
                changes.lost("the metadata could not be read, and were made anew from the information dictionary");
                None
            }
        };
        if xmp.is_none() {
            changes.fixed("metadata were added");
        }
        let mut metadata = self.completed_metadata(xmp)?;
        let claim = if level.is_old() { "1" } else { "2" };
        let keeps_claim =
            metadata.properties.iter().any(|p| p.is(PDFUA_ID, "part") && p.value.as_text() == Some(claim));
        if !keeps_claim && metadata.properties.iter().any(|p| p.is(PDFUA_ID, "part")) {
            changes.lost("the metadata no longer claim PDF/UA, whose part is for another version of PDF");
        }
        metadata.properties.retain(|p| match p.namespace() {
            PDFA_ID => false,
            PDFUA_ID => keeps_claim,
            _ => true,
        });
        let is_pdfx =
            |p: &XmpProperty| p.namespace() == PDFX_ID || (p.namespace() == PDFX && p.name().starts_with("GTS_"));
        if metadata.properties.iter().any(is_pdfx) {
            changes.lost("the metadata no longer claim PDF/X, for which the file was not examined");
            metadata.properties.retain(|p| !is_pdfx(p));
        }
        if level.is_old() {
            let removed = remove_unknown(&mut metadata.properties, true);
            if !removed.is_empty() {
                changes.lost(&format!("metadata that PDF/A does not know were removed: {}", removed.join(", ")));
            }
        }
        Ok(metadata)
    }

    fn repair_object_metadata(&self, repair: &mut Repair<'_, '_, '_>) -> Result<()> {
        for other in self.object_metadata() {
            let mut xmp = Xmp::new();
            match self.metadata_text(other.stream).and_then(|xml| Ok((Xmp::parse(&xml)?, xml))) {
                Err(_) => repair.changes.lost("metadata of an image or another object could not be read"),
                Ok((read, xml)) => {
                    let mut found = crate::pdfa::Findings::default();
                    check_packet(&xml, "", repair.level, &mut found);
                    xmp = read;
                    let removed =
                        if repair.level.is_old() { remove_unknown(&mut xmp.properties, false) } else { Vec::new() };
                    if removed.is_empty() && found.list.is_empty() {
                        continue;
                    }
                    if !removed.is_empty() {
                        repair.changes.lost("metadata of an image or another object that PDF/A does not know");
                    }
                }
            }
            repair.objects.set(other.stream, metadata_stream(xmp.to_xml()));
        }
        Ok(())
    }

    /// Chooses the output intent, and the default colour space for RGB that
    /// the content needs with it.
    fn set_output_intent(
        &self,
        catalog: &mut Dictionary,
        wanted: Option<&OutputIntent>,
        repair: &mut Repair<'_, '_, '_>,
    ) -> Result<()> {
        let mut existing = Vec::new();
        if let Object::Array(list) = repair.objects.entry(catalog, "OutputIntents")? {
            for intent in &list {
                if let Object::Dictionary(dict) = repair.objects.resolve(intent)? {
                    existing.push(dict);
                }
            }
        }
        let is_pdfa = |dict: &Dictionary| dict.get_name("S").is_some_and(|s| *s == "GTS_PDFA1");
        let target = |dict: &Dictionary| {
            let id = dict.get_reference("DestOutputProfile")?;
            Some((id, self.target_profile(id).ok()?.0))
        };
        // One for PDF/A comes first, then one of another standard.
        let found = [true, false].into_iter().find_map(|wanted| {
            let mut fitting = existing.iter().filter(|dict| is_pdfa(dict) == wanted);
            fitting.find_map(|dict| target(dict).map(|target| (dict.clone(), target)))
        });
        let (mut own, (profile, devices)) = match (wanted, found) {
            (None, Some((dict, target))) => {
                if !is_pdfa(&dict) {
                    repair.changes.fixed("the output intent of another standard also stands for PDF/A now");
                }
                (dict, target)
            }
            (wanted, _) => {
                let intent = match wanted {
                    Some(intent) => intent.clone(),
                    None => OutputIntent::srgb()?,
                };
                let Some(profile) = &intent.profile else {
                    return Err(err("the output intent for PDF/A needs an ICC profile"));
                };
                if intent.subtype != OutputIntentSubtype::PdfA {
                    return Err(err("PDF/A needs an output intent of the subtype GTS_PDFA1"));
                }
                intent.validate()?;
                let devices = match profile.color_space() {
                    IccColorSpace::Gray => GRAY,
                    IccColorSpace::Rgb => RGB,
                    IccColorSpace::Cmyk => crate::content_use::CMYK,
                    IccColorSpace::Lab => NONE,
                };
                let mut dict = Dictionary::new()
                    .with("Type", Object::name("OutputIntent"))
                    .with("OutputConditionIdentifier", encode_text_string(&intent.identifier));
                for (key, value) in
                    [("OutputCondition", &intent.condition), ("RegistryName", &intent.registry), ("Info", &intent.info)]
                {
                    if let Some(value) = value {
                        dict.set(key, encode_text_string(value));
                    }
                }
                let id = repair.objects.add(icc_stream(profile));
                dict.set("DestOutputProfile", id);
                repair.changes.fixed(match wanted {
                    Some(_) => "the chosen output intent was added",
                    None => "an output intent for sRGB was added",
                });
                (dict, (id, devices))
            }
        };
        own.set("S", Object::name("GTS_PDFA1"));
        own.remove(b"DestOutputProfileRef");
        let mut list = vec![Object::Dictionary(own)];
        for mut dict in existing.into_iter().filter(|dict| !is_pdfa(dict)) {
            // All of them shall have the same profile.
            if dict.get_reference("DestOutputProfile").is_none_or(|id| id == profile) {
                dict.remove(b"DestOutputProfileRef");
                list.push(dict.into());
            } else {
                repair.changes.lost("an output intent with another profile was removed");
            }
        }
        catalog.set("OutputIntents", Object::Array(list));

        let pages = self.pages()?;
        let mut used = UsedDevices { all: NONE, page: 0, transparent: BTreeSet::new() };
        self.visit_content(&pages, true, &mut used);
        if used.all.without(devices.and(GRAY)).names().any(|name| name == "DeviceRGB") {
            let stream = repair.objects.add(icc_stream(&IccProfile::srgb()?));
            let space = Object::Array(vec![Object::name("ICCBased"), stream.into()]);
            // Transparent pages shall not blend in other colours than before.
            for page in pages.iter().enumerate().filter(|(i, _)| used.transparent.contains(&(i + 1))).map(|(_, p)| p) {
                let mut dict = page.dict.clone();
                let mut group = repair.objects.dictionary(&dict, "Group")?;
                if !group.contains_key("CS") {
                    group.set("S", Object::name("Transparency"));
                    group.set("CS", space.clone());
                    dict.set("Group", group);
                    repair.objects.set(page.id, dict);
                }
            }
            repair.default_rgb = Some(space);
            repair.changes.fixed("DeviceRGB stands for sRGB now, because the output intent is for other colours");
        }
        Ok(())
    }

    /// PDF 1.7 has no namespaces: types that are new in PDF 2.0, and those of
    /// other namespaces, need an entry in the role map.
    fn map_new_types(&self, catalog: &mut Dictionary, repair: &mut Repair<'_, '_, '_>) -> Result<()> {
        let Ok(Some(tree)) = self.structure() else { return Ok(()) };
        let Some(IndirectBody::Object(Object::Dictionary(mut root))) = repair.objects.get(tree.root)? else {
            return Ok(());
        };
        let mut roles = repair.objects.dictionary(&root, "RoleMap")?;
        let count = roles.len();
        for element in &tree.elements {
            let is_old = StandardType::from_name(&element.name, NAMESPACE_PDF_1_7).is_some();
            if let (false, Some(role)) = (is_old, element.standard.and_then(StandardType::in_pdf_1_7))
                && !roles.contains_key(&element.name)
            {
                roles.insert(
                    Name::new(element.name.clone().into_bytes())?,
                    Object::Name(Name::new(role.name().into_owned().into_bytes())?),
                );
            }
        }
        if roles.len() > count {
            root.set("RoleMap", roles);
            repair.changes.fixed("structure types of PDF 2.0 are mapped to those of PDF 1.7");
            repair.objects.set(tree.root, root);
            catalog.set("StructTreeRoot", tree.root);
        }
        Ok(())
    }

    /// Draws annotations that come without an appearance.
    fn draw_annotations(&self, level: PdfaLevel, changes: &mut Changes) -> Result<Option<Vec<u8>>> {
        let file = self.file();
        let mut builder = DocumentBuilder::with_version(self.version());
        let mut drawn = Vec::new();
        let mut left = MAX_VALUES.max(file.input().len().saturating_mul(VALUES_PER_BYTE));
        for page in self.pages()? {
            for object in annotation_list(file, &page).unwrap_or_default() {
                let Some(id) = object.as_reference() else { continue };
                let Object::Dictionary(dict) = file.resolve(&object)? else { continue };
                let kind = dict.get_name("Subtype").and_then(Name::as_str).unwrap_or_default().to_owned();
                let is_other = matches!(kind.as_str(), "Popup" | "Link" | "Widget");
                let is_hidden = self.pdfa_entry(&dict, "F").and_then(|f| f.as_integer()).is_some_and(|f| f & 2 != 0);
                if is_other || is_hidden || !permits_annotation(level, &kind) || self.has_look(&dict) {
                    continue;
                }
                let Object::Dictionary(flat) = self.flat(&dict.into(), MAX_NESTING, &mut left) else { continue };
                if left == 0 {
                    // Not all values are there.
                    break;
                }
                let copy = builder.add_object(flat.clone());
                if builder.draw_missing(&FdfFile::new(), &flat, &kind, copy, None).unwrap_or(false) {
                    let look = builder.object_dictionary(copy)?.clone();
                    if let Some(form) = look.get_dictionary("AP").and_then(|ap| ap.get_reference("N")) {
                        drawn.push((id, form, look));
                    }
                }
            }
        }
        if drawn.is_empty() {
            return Ok(None);
        }
        let mut update = IncrementalUpdate::new(file);
        let forms: Vec<ObjectId> = drawn.iter().map(|(_, form, _)| *form).collect();
        let forms = builder.copy_all(&forms, &std::collections::BTreeMap::new(), &mut update)?;
        for ((id, _, look), form) in drawn.into_iter().zip(forms) {
            let mut dict = file.get_dictionary(id)?;
            dict.set("AP", Dictionary::new().with("N", form));
            for key in ["Rect", "RD"] {
                dict.remove(key.as_bytes());
                if let Some(value) = look.get(key) {
                    dict.set(key, value.clone());
                }
            }
            update.set(id, dict)?;
            changes.fixed("an annotation without appearance got one");
        }
        update.write().map(Some)
    }

    /// Whether an annotation has a normal appearance, or needs none.
    fn has_look(&self, dict: &Dictionary) -> bool {
        let area = self.pdfa_entry(dict, "Rect").and_then(|o| Rect::from_object(&o).ok());
        let looks = self.pdfa_entry(dict, "AP");
        let has_normal = looks.as_ref().and_then(Object::as_dictionary).is_some_and(|ap| ap.contains_key("N"));
        has_normal || area.is_none_or(|r| r.width() == 0.0 || r.height() == 0.0)
    }

    /// An object without references. `left` is how many values there may be,
    /// as arrays can name the same ones again and again.
    fn flat(&self, object: &Object, depth: usize, left: &mut usize) -> Object {
        let Some(rest) = left.checked_sub(1) else { return Object::Null };
        *left = rest;
        let Some(depth) = depth.checked_sub(1) else { return Object::Null };
        match self.file().resolve(object).unwrap_or(Object::Null) {
            Object::Array(items) => Object::Array(items.iter().map(|o| self.flat(o, depth, left)).collect()),
            Object::Dictionary(dict) => {
                let mut out = Dictionary::new();
                for (key, value) in dict.iter() {
                    let leads_away = ["P", "Parent", "Popup", "IRT", "A", "AA", "FS", "OC", "AF"];
                    if !leads_away.iter().any(|k| *key == **k) {
                        out.insert(key.clone(), self.flat(value, depth, left));
                    }
                }
                out.into()
            }
            Object::Reference(_) => Object::Null,
            other => other,
        }
    }

    /// Draws text and choice fields that come without an appearance, or whose
    /// appearances a viewer should have made.
    fn draw_fields(&self, changes: &mut Changes) -> Result<Option<Vec<u8>>> {
        let form = self.resolved_dictionary(self.catalog(), "AcroForm")?.unwrap_or_default();
        let needs_all = self.pdfa_entry(&form, "NeedAppearances") == Some(Object::Boolean(true));
        let mut wanted: Vec<(String, FieldValue)> = Vec::new();
        for field in self.form()?.map(|form| form.fields).unwrap_or_default() {
            let is_drawn = matches!(field.field_type, FieldType::Text { .. } | FieldType::Choice { .. });
            let lacks_look =
                field.widgets.iter().any(|w| self.file().get_dictionary(*w).is_ok_and(|d| !self.has_look(&d)));
            if is_drawn && (needs_all || lacks_look) {
                wanted.push((field.name, field.value));
            }
        }
        let draw = |fields: &[(String, FieldValue)]| -> Result<Vec<u8>> {
            let mut filler = self.fill_form()?;
            filler.remove_xfa();
            for (name, value) in fields {
                filler.set(name, value)?;
            }
            filler.finish()
        };
        if wanted.is_empty() {
            return Ok(None);
        }
        let drawn = match draw(&wanted) {
            Ok(bytes) => bytes,
            // Some have no font, or a value that does not fit.
            Err(_) => {
                wanted.truncate(MAX_SINGLE_FIELDS);
                wanted.retain(|field| draw(std::slice::from_ref(field)).is_ok());
                match draw(&wanted) {
                    Ok(bytes) if !wanted.is_empty() => bytes,
                    _ => return Ok(None),
                }
            }
        };
        wanted.iter().for_each(|_| changes.fixed("a form field without appearance got one"));
        Ok(Some(drawn))
    }
}

pub(crate) fn dictionary_of(body: IndirectBody) -> Option<Dictionary> {
    if let IndirectBody::Object(Object::Dictionary(dict)) = body { Some(dict) } else { None }
}

fn metadata_stream(xml: String) -> Stream {
    Stream::new(crate::metadata_reader::stream_entries(), xml.into_bytes())
}

fn icc_stream(profile: &IccProfile) -> Stream {
    let components = i64::try_from(profile.components()).unwrap_or(3);
    let dict = Dictionary::new().with("N", components).with("Filter", Object::name("FlateDecode"));
    Stream::new(dict, encode_zlib(profile.data(), Level::Best))
}

/// Removes properties that PDF/A-3 does not permit without a description, and
/// returns their names. `adds_descriptions` if those that Telchar knows are
/// described later.
fn remove_unknown(properties: &mut Vec<XmpProperty>, adds_descriptions: bool) -> Vec<String> {
    let mut known = Schemas::predefined();
    let container: Vec<XmpProperty> = properties.iter().filter(|p| p.is(EXTENSION, "schemas")).cloned().collect();
    let with = |p: XmpProperty| Xmp::new().with(p);
    let mut own = known.clone();
    if container.iter().all(|p| own.extend(&with(p.clone())).is_empty()) {
        known = own;
    } else {
        properties.retain(|p| !p.is(EXTENSION, "schemas"));
    }
    if adds_descriptions {
        known.extend(&with(XmpSchema::container(&XmpSchema::well_known())));
    }
    let mut removed = Vec::new();
    properties.retain(|p| {
        let is_known = known.check(&with(p.clone())).is_empty();
        if !is_known {
            removed.push(p.name().to_owned());
        }
        is_known
    });
    removed
}
