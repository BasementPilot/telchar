//! Signing documents: signature fields (ISO 32000-2 12.7.5.5), signatures
//! (12.8.1 to 12.8.3), document time-stamps (12.8.5) and the document
//! security store (12.8.4.3).
//!
//! Every operation appends an incremental update, so earlier signatures
//! stay intact.

use crate::builder::DocumentBuilder;
use crate::fields::{FormField, LockedFields, fields, form};
use crate::geometry::Rect;
use crate::reader::Document;
use crate::verify::{SignatureKind, VerificationOptions};
use telchar_file::integrity::signature_error;
use telchar_file::pki::chain::Store;
use telchar_file::pki::cms::{self, Signer};
use telchar_file::pki::tsp::{self, TimestampAuthority};
use telchar_file::pki::{Certificate, PublicKey, SignatureAlgorithm, Time, hash_name};
use telchar_file::{Hash, IncrementalUpdate, IsoExtension, Random, Version};
use telchar_filters::flate_stream;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, Name, Object, ObjectId, PdfDate, PdfString, Result, Stream, encode_text_string,
};

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidSignature, message)
}

/// The format of a signature value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SignatureFormat {
    /// `ETSI.CAdES.detached` (PAdES), introduced with PDF 2.0.
    #[default]
    Cades,
    /// `adbe.pkcs7.detached`, which older readers understand too.
    Pkcs7,
}

/// The changes that a certification signature or a field lock permits
/// (Table 257). Each level includes the ones before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AllowedChanges {
    /// None, except data for long-term validation and document time-stamps.
    None = 1,
    /// Filling in form fields and signing.
    FillForms = 2,
    /// Also adding, changing and deleting annotations.
    Annotate = 3,
}

impl AllowedChanges {
    pub(crate) fn from_number(number: i64) -> Option<Self> {
        [Self::None, Self::FillForms, Self::Annotate].into_iter().find(|&v| v as i64 == number)
    }
}

/// What happens to a form when its signature field is signed (Table 236).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLock {
    /// The fields whose values may no longer change.
    pub fields: LockedFields,
    /// What may still be changed in the document.
    pub allowed: Option<AllowedChanges>,
}

impl FieldLock {
    fn to_dictionary(&self) -> Dictionary {
        let mut dict = Dictionary::new().with("Type", Object::name("SigFieldLock"));
        self.fields.write(&mut dict);
        if let Some(allowed) = self.allowed {
            dict.set("P", allowed as i64);
        }
        dict
    }
}

/// Where a signature is shown and what it looks like.
struct Appearance {
    page: usize,
    rect: Rect,
    content: Option<(Box<DocumentBuilder>, ObjectId)>,
}

/// Settings for [`Document::sign`].
///
/// ```no_run
/// use telchar_document::{Document, SignatureOptions};
/// use telchar_file::{Random, pki::cms::KeySigner};
///
/// # fn example(pdf: &[u8], key: &str, certificates: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
/// let mut signer = KeySigner::from_pem(key, certificates, Random::from_system()?)?;
/// let options = SignatureOptions::new().reason("Approved").location("Berlin");
/// let signed = Document::open(pdf)?.sign(&mut signer, options)?;
/// # Ok(signed) }
/// ```
#[derive(Default)]
pub struct SignatureOptions<'t> {
    field: Option<String>,
    appearance: Option<Appearance>,
    format: SignatureFormat,
    name: Option<String>,
    reason: Option<String>,
    location: Option<String>,
    contact: Option<String>,
    time: Option<Time>,
    certify: Option<AllowedChanges>,
    lock: Option<FieldLock>,
    reserve: Option<usize>,
    authority: Option<(&'t mut dyn TimestampAuthority, Hash)>,
    random: Option<Random>,
}

impl std::fmt::Debug for SignatureOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignatureOptions")
            .field("field", &self.field)
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

impl<'t> SignatureOptions<'t> {
    /// An invisible approval signature in a new field, with the current time.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Signs the field with this fully qualified name, or creates it. Without
    /// a name a new field `Signature1`, `Signature2` and so on is created.
    #[must_use]
    pub fn field(mut self, name: &str) -> Self {
        self.field = Some(name.into());
        self
    }

    /// Shows a new field on a page (counted from 0). Without
    /// [`SignatureOptions::appearance`] the rectangle stays empty.
    #[must_use]
    pub fn visible(mut self, page: usize, rect: Rect) -> Self {
        let content = self.appearance.and_then(|a| a.content);
        self.appearance = Some(Appearance { page, rect, content });
        self
    }

    /// What the signature field shows: the form XObject `form` created with
    /// `content`, scaled to the rectangle of the field. It can use text with
    /// embedded fonts, images and all other features of [`DocumentBuilder`].
    ///
    /// The appearance shall not claim that the signature is valid
    /// (12.7.5.5).
    #[must_use]
    pub fn appearance(mut self, content: DocumentBuilder, form: ObjectId) -> Self {
        let (page, rect) = self.appearance.map_or((0, Rect::new(0.0, 0.0, 0.0, 0.0)), |a| (a.page, a.rect));
        self.appearance = Some(Appearance { page, rect, content: Some((Box::new(content), form)) });
        self
    }

    /// Selects the format of the signature value.
    #[must_use]
    pub fn format(mut self, format: SignatureFormat) -> Self {
        self.format = format;
        self
    }

    /// The signer, if the certificate does not name them (Table 255).
    #[must_use]
    pub fn name(mut self, name: &str) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The reason for signing.
    #[must_use]
    pub fn reason(mut self, reason: &str) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// The place of signing.
    #[must_use]
    pub fn location(mut self, location: &str) -> Self {
        self.location = Some(location.into());
        self
    }

    /// How to reach the signer.
    #[must_use]
    pub fn contact(mut self, contact: &str) -> Self {
        self.contact = Some(contact.into());
        self
    }

    /// The time of signing that the signer claims, instead of the system
    /// time.
    #[must_use]
    pub fn time(mut self, time: Time) -> Self {
        self.time = Some(time);
        self
    }

    /// Makes the first signature of a document a certification signature,
    /// which says what may be changed afterwards (12.8.2.2).
    #[must_use]
    pub fn certify(mut self, allowed: AllowedChanges) -> Self {
        self.certify = Some(allowed);
        self
    }

    /// Locks form fields (12.8.2.4). An existing field may have a lock of its
    /// own, which applies instead.
    #[must_use]
    pub fn lock(mut self, lock: FieldLock) -> Self {
        self.lock = Some(lock);
        self
    }

    /// The bytes to reserve for the signature. The default suits signers
    /// whose certificates are embedded once; a time-stamp authority with
    /// many certificates may need more.
    #[must_use]
    pub fn reserve(mut self, bytes: usize) -> Self {
        self.reserve = Some(bytes);
        self
    }

    /// Adds a time-stamp of this authority to the signature, which proves
    /// when it existed.
    #[must_use]
    pub fn time_stamp(mut self, authority: &'t mut dyn TimestampAuthority) -> Self {
        self.authority = Some((authority, Hash::Sha256));
        self
    }

    /// Source of nonces and initialization vectors instead of the operating
    /// system. For reproducible tests only.
    #[must_use]
    pub fn random(mut self, random: Random) -> Self {
        self.random = Some(random);
        self
    }
}

fn pdf_date(time: Time) -> PdfString {
    PdfDate::from_unix(u64::try_from(time.0).unwrap_or(0)).to_pdf_string()
}

/// `DigestMethod` (Table 256, ISO/TS 32001 5.1.3).
fn digest_method(hash: Hash) -> Object {
    Object::name(match hash {
        Hash::Sha256 => "SHA256",
        Hash::Sha384 => "SHA384",
        Hash::Sha512 => "SHA512",
        other => hash_name(other),
    })
}

/// A signature reference dictionary (Table 256).
fn signature_reference(method: &'static str, hash: Hash, parameters: Dictionary) -> Dictionary {
    let parameters = parameters.with("Type", Object::name("TransformParams")).with("V", Object::name("1.2"));
    Dictionary::new()
        .with("Type", Object::name("SigRef"))
        .with("TransformMethod", Object::name(method))
        .with("TransformParams", parameters)
        .with("DigestMethod", digest_method(hash))
}

/// The state of a document that is being updated.
struct Revision<'d, 'f, 'a> {
    document: &'d Document<'a>,
    update: IncrementalUpdate<'f, 'a>,
    catalog: Dictionary,
    random: Random,
}

impl<'d, 'a> Revision<'d, 'd, 'a> {
    fn new(document: &'d Document<'a>, random: Option<Random>) -> Result<Self> {
        let mut random = match random {
            Some(random) => random,
            None => Random::from_system().map_err(|e| Error::new(ErrorKind::InvalidEncryption, e.to_string()))?,
        };
        let mut update = IncrementalUpdate::new(document.file());
        update.set_random(Random::from_seed(&random.bytes::<32>()));
        update.set_id_entropy(random.bytes::<16>());
        Ok(Self { document, update, catalog: document.catalog().clone(), random })
    }

    /// Adds a field to the form, and its widget to a page.
    fn add_field(&mut self, name: &str, appearance: Option<&Appearance>, entries: Dictionary) -> Result<ObjectId> {
        if name.is_empty() || name.contains('.') {
            return Err(invalid("a new signature field needs a name without periods (12.7.4.2)"));
        }
        let pages = self.document.pages()?;
        let index = appearance.map_or(0, |a| a.page);
        let page = pages.get(index).ok_or_else(|| invalid(format!("the document has no page {index}")))?;
        let rect = appearance.map_or(Rect::new(0.0, 0.0, 0.0, 0.0), |a| a.rect);
        if !rect.is_finite() {
            return Err(invalid("the rectangle of the signature field shall be finite"));
        }
        let mut field = Dictionary::new()
            .with("Type", Object::name("Annot"))
            .with("Subtype", Object::name("Widget"))
            .with("Rect", rect.to_object())
            // Print and Locked (Table 167).
            .with("F", 132)
            .with("P", page.id)
            .with("FT", Object::name("Sig"))
            .with("T", encode_text_string(name));
        for (key, value) in entries.iter() {
            field.insert(key.clone(), value.clone());
        }
        let id = self.update.add(field);

        let append = |list: Option<Object>| match list {
            None | Some(Object::Null) => Ok(Object::Array(vec![id.into()])),
            Some(Object::Array(mut items)) => {
                items.push(id.into());
                Ok(Object::Array(items))
            }
            Some(_) => Err(invalid("Annots and Fields shall be arrays")),
        };
        let file = self.document.file();
        match page.dict.get("Annots") {
            Some(Object::Reference(list)) => {
                let annotations = append(Some(file.resolve(&Object::Reference(*list))?))?;
                self.update.set(*list, annotations)?;
            }
            other => {
                let mut dict = page.dict.clone();
                dict.set("Annots", append(other.cloned())?);
                self.update.set(page.id, dict)?;
            }
        }
        let mut form = form(file, &self.catalog)?.unwrap_or_default();
        match form.get("Fields") {
            Some(Object::Reference(list)) => {
                let list = *list;
                let fields = append(Some(file.resolve(&Object::Reference(list))?))?;
                self.update.set(list, fields)?;
            }
            other => {
                let fields = append(other.cloned())?;
                form.set("Fields", fields);
            }
        }
        self.set_form(form)?;
        Ok(id)
    }

    /// Stores the form with the flags of signed documents (Table 225).
    fn set_form(&mut self, mut form: Dictionary) -> Result<()> {
        if !form.contains_key("Fields") {
            return Err(invalid("AcroForm has no Fields (Table 224)"));
        }
        // SignaturesExist and AppendOnly.
        form.set("SigFlags", form.get_integer("SigFlags").unwrap_or(0) | 3);
        match self.catalog.get("AcroForm") {
            Some(Object::Reference(id)) => self.update.set(*id, form)?,
            _ => self.catalog.set("AcroForm", form),
        }
        Ok(())
    }

    /// Stores the catalog if it was changed.
    fn finish_catalog(&mut self) -> Result<()> {
        if self.catalog != *self.document.catalog() {
            self.update.set(self.document.catalog_id(), self.catalog.clone())?;
        }
        Ok(())
    }

    fn require_version(&mut self, version: Version) {
        if self.document.version() < version {
            let name = format!("{version}").into_bytes();
            if let Ok(name) = Name::new(name) {
                self.catalog.set("Version", name);
            }
        }
    }
}

/// A name that no field has yet.
fn free_name(fields: &[FormField], stem: &str) -> String {
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    (1..).map(|n| format!("{stem}{n}")).find(|name| !names.contains(&name.as_str())).unwrap_or_default()
}

impl<'a> Document<'a> {
    /// The nodes of the form's field tree, parents before children (12.7.4).
    pub fn form_fields(&self) -> Result<Vec<FormField>> {
        fields(self.file(), self.catalog())
    }

    /// Signs the document and returns the new file.
    ///
    /// The signature covers the whole file. Fails if an earlier signature
    /// does not permit signing.
    pub fn sign(&self, signer: &mut dyn Signer, options: SignatureOptions<'_>) -> Result<Vec<u8>> {
        let algorithm = signer.algorithm();
        let hash = algorithm.hash();
        let fields = self.form_fields()?;
        let signatures = self.signatures()?;
        let earlier = signatures.iter().filter(|s| s.kind != SignatureKind::DocumentTimeStamp).count();
        if options.certify.is_some() && earlier > 0 {
            return Err(invalid("a certification signature shall be the first signature of a document (12.8.1)"));
        }
        if self.allowed_changes()? == AllowedChanges::None {
            return Err(invalid("an earlier signature does not permit any changes (12.8.2.2)"));
        }
        let mut revision = Revision::new(self, options.random)?;

        let name = options.field.unwrap_or_else(|| free_name(&fields, "Signature"));
        let existing = fields.iter().find(|f| f.name == name);
        let locked = signatures.iter().filter_map(|s| s.lock.as_ref()).any(|lock| lock.fields.contains(&name));
        if locked {
            return Err(invalid(format!("an earlier signature locks the field {name} (12.8.2.4)")));
        }
        let mut lock = options.lock;
        if let Some(field) = existing {
            if !field.is_signature() {
                return Err(invalid(format!("the field {name} is no signature field")));
            }
            if field.value.is_some() {
                return Err(invalid(format!("the field {name} is signed already")));
            }
            if options.appearance.as_ref().is_some_and(|a| a.rect.width() != 0.0) {
                return Err(invalid(format!("the field {name} exists and has a position already")));
            }
            self.check_seed_value(field)?;
            if let Some(dict) = self.resolved_dictionary(&field.dict, "Lock")? {
                lock = Some(self.read_lock(&dict)?);
            }
        }

        let signature = revision.update.allocate();
        let mut dict = Dictionary::new()
            .with("Type", Object::name("Sig"))
            .with("Filter", Object::name("Adobe.PPKLite"))
            .with(
                "SubFilter",
                Object::name(match options.format {
                    SignatureFormat::Cades => "ETSI.CAdES.detached",
                    SignatureFormat::Pkcs7 => "adbe.pkcs7.detached",
                }),
            )
            .with("M", pdf_date(options.time.unwrap_or_else(Time::now)));
        let texts = [
            ("Name", options.name),
            ("Reason", options.reason),
            ("Location", options.location),
            ("ContactInfo", options.contact),
        ];
        for (key, text) in texts {
            if let Some(text) = text {
                dict.set(key, encode_text_string(&text));
            }
        }
        let mut references = Vec::new();
        if let Some(allowed) = options.certify {
            let parameters = Dictionary::new().with("P", allowed as i64);
            references.push(signature_reference("DocMDP", hash, parameters).into());
            let mut permissions = self.resolved_dictionary(self.catalog(), "Perms")?.unwrap_or_default();
            permissions.set("DocMDP", signature);
            revision.catalog.set("Perms", permissions);
        }
        if let Some(lock) = &lock {
            let mut parameters = Dictionary::new();
            lock.fields.write(&mut parameters);
            // Data refers to the object that is compared (Table 256).
            let reference = signature_reference("FieldMDP", hash, parameters).with("Data", self.catalog_id());
            references.push(reference.into());
        }
        if !references.is_empty() {
            dict.set("Reference", Object::Array(references));
        }
        revision.update.set(signature, dict)?;

        let mut entries = Dictionary::new().with("V", signature);
        let mut appearance = options.appearance;
        if let Some((content, form)) = appearance.as_mut().and_then(|a| a.content.take()) {
            let form = content.copy_to_update(form, &mut revision.update)?;
            entries.set("AP", Dictionary::new().with("N", form));
        }
        match existing {
            Some(field) => {
                let mut changed = field.dict.clone();
                let Some(widget) = field.widgets.first().copied() else {
                    return Err(invalid(format!("the field {name} has no widget annotation")));
                };
                if widget != field.id
                    && let Some(appearance) = entries.remove(b"AP")
                {
                    let mut dict = self.file().get_dictionary(widget)?;
                    dict.set("AP", appearance);
                    revision.update.set(widget, dict)?;
                }
                for (key, value) in entries.iter() {
                    changed.insert(key.clone(), value.clone());
                }
                revision.update.set(field.id, changed)?;
                let form = form_of(self)?;
                revision.set_form(form)?;
            }
            None => {
                if let Some(lock) = &lock {
                    let lock = revision.update.add(lock.to_dictionary());
                    entries.set("Lock", lock);
                }
                revision.add_field(&name, appearance.as_ref(), entries)?;
            }
        }

        if matches!(
            signer.certificate().public_key().map_err(signature_error)?,
            PublicKey::Ec(_) | PublicKey::Edwards(..)
        ) {
            IsoExtension::EllipticCurves.declare(&mut revision.catalog)?;
            revision.require_version(Version::PDF_2_0);
        }
        if matches!(hash, Hash::Sha3_256 | Hash::Sha3_384 | Hash::Sha3_512 | Hash::Shake256) {
            IsoExtension::HashAlgorithms.declare(&mut revision.catalog)?;
            revision.require_version(Version::PDF_2_0);
        }
        if options.format == SignatureFormat::Cades {
            revision.require_version(Version::PDF_2_0);
        }
        revision.finish_catalog()?;

        let reserve = options.reserve.unwrap_or_else(|| estimate(signer, options.authority.is_some()));
        let mut unsigned = revision.update.write_for_signature(signature, reserve)?;
        let mut value = cms::Signature::detached(signer, &unsigned.digest(hash)).map_err(signature_error)?;
        if let Some((authority, hash)) = options.authority {
            let digest = hash.digest(value.value());
            let token = tsp::obtain(authority, hash, &digest, &mut revision.random).map_err(signature_error)?;
            value.add_time_stamp(&token);
        }
        if let Some(token) = unsigned.mac_token(value.value())? {
            value.add_mac(&token);
        }
        unsigned.finish(&value.encode())
    }

    /// Adds a document time-stamp (12.8.5), which proves that the file with
    /// all its signatures and validation data existed at that time.
    ///
    /// This is permitted whatever earlier signatures say. `random` replaces
    /// the operating system as the source of nonces in reproducible tests.
    pub fn add_document_time_stamp(
        &self,
        authority: &mut dyn TimestampAuthority,
        random: Option<Random>,
    ) -> Result<Vec<u8>> {
        const RESERVE: usize = 16_384;
        let name = free_name(&self.form_fields()?, "TimeStamp");
        let mut revision = Revision::new(self, random)?;
        let signature = revision.update.add(
            Dictionary::new()
                .with("Type", Object::name("DocTimeStamp"))
                .with("Filter", Object::name("Adobe.PPKLite"))
                .with("SubFilter", Object::name("ETSI.RFC3161")),
        );
        revision.add_field(&name, None, Dictionary::new().with("V", signature))?;
        revision.require_version(Version::PDF_2_0);
        revision.finish_catalog()?;
        let mut unsigned = revision.update.write_for_signature(signature, RESERVE)?;
        let digest = unsigned.digest(Hash::Sha256);
        let mut token = tsp::obtain(authority, Hash::Sha256, &digest, &mut revision.random).map_err(signature_error)?;
        let data = cms::SignedData::from_der(&token).map_err(signature_error)?;
        let value = data.signers().first().map(cms::SignerInfo::value).unwrap_or_default();
        if let Some(mac) = unsigned.mac_token(value)? {
            token = cms::add_mac(&token, &mac).map_err(signature_error)?;
        }
        unsigned.finish(&token)
    }

    /// Stores the certificates and revocation data that validate the
    /// signatures in the document (12.8.4.3), so that they can be checked
    /// when the sources no longer exist.
    ///
    /// `store` contains the trusted certificates and all data that the
    /// application has obtained. Only what contributes to the chains of
    /// trusted signatures and time-stamps at the time `now` is stored. Fails
    /// if there is nothing to store.
    pub fn add_validation_data(&self, store: &Store, now: Time, random: Option<Random>) -> Result<Vec<u8>> {
        let mut revision = Revision::new(self, random)?;
        let mut dss = self.resolved_dictionary(self.catalog(), "DSS")?.unwrap_or_default();
        dss.set("Type", Object::name("DSS"));
        let mut pool = Pool::default();
        for key in ["Certs", "OCSPs", "CRLs"] {
            pool.load(self, &dss, key)?;
        }
        let known = pool.known.len();
        let mut records = self.resolved_dictionary(&dss, "VRI")?.unwrap_or_default();
        let options = VerificationOptions { time: Some(now) };
        for report in self.verify_signatures(store, &options)? {
            if !report.is_trusted() {
                continue;
            }
            let chains = report.validation.iter().chain(&report.time_stamp_validation).map(|v| v.chain.clone());
            let available = self.store_for(&report, store);
            let mut selected: [Vec<Object>; 3] = Default::default();
            for chain in chains {
                for (i, certificate) in chain.iter().enumerate() {
                    pool.select(&mut revision.update, &mut selected[0], "Certs", certificate.der())?;
                    let Some(issuer) = chain.get(i + 1) else { continue };
                    for response in available.responses.iter().filter(|r| r.check(certificate, issuer).is_some()) {
                        pool.select(&mut revision.update, &mut selected[1], "OCSPs", response.der())?;
                        // The responder is needed for validation as well.
                        for responder in response.certificates() {
                            pool.select(&mut revision.update, &mut selected[0], "Certs", responder.der())?;
                        }
                    }
                    for list in available.lists.iter().filter(|l| l.check(certificate, issuer).is_some()) {
                        pool.select(&mut revision.update, &mut selected[2], "CRLs", list.der())?;
                    }
                }
            }
            let mut record = Dictionary::new().with("Type", Object::name("VRI"));
            for (key, objects) in ["Cert", "OCSP", "CRL"].into_iter().zip(selected) {
                if !objects.is_empty() {
                    record.set(key, Object::Array(objects));
                }
            }
            // The digest includes the padding (Table 261 note a).
            let digest = Hash::Sha1.digest(&report.signature.contents);
            let key: String = digest.iter().map(|b| format!("{b:02X}")).collect();
            records.insert(Name::new(key)?, revision.update.add(record));
        }
        if pool.known.len() == known {
            return Err(invalid("there is no new validation data for trusted signatures"));
        }
        for key in ["Certs", "OCSPs", "CRLs"] {
            let objects: Vec<Object> =
                pool.known.iter().filter(|(k, ..)| *k == key).map(|(_, _, id)| (*id).into()).collect();
            if !objects.is_empty() {
                dss.set(key, Object::Array(objects));
            }
        }
        dss.set("VRI", records);
        let dss = revision.update.add(dss);
        revision.catalog.set("DSS", dss);
        revision.require_version(Version::PDF_2_0);
        revision.finish_catalog()?;
        revision.update.write()
    }

    pub(crate) fn resolved_dictionary(&self, dict: &Dictionary, key: &str) -> Result<Option<Dictionary>> {
        match dict.get(key).map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => Ok(None),
            Some(Object::Dictionary(d)) => Ok(Some(d)),
            Some(_) => Err(Error::new(ErrorKind::InvalidDocument, format!("{key} shall be a dictionary"))),
        }
    }

    pub(crate) fn read_lock(&self, dict: &Dictionary) -> Result<FieldLock> {
        Ok(FieldLock {
            fields: LockedFields::read(self.file(), dict)?,
            allowed: dict.get_integer("P").and_then(AllowedChanges::from_number),
        })
    }

    /// Seed values that shall be honoured are not supported (Table 237).
    fn check_seed_value(&self, field: &FormField) -> Result<()> {
        match self.resolved_dictionary(&field.dict, "SV")? {
            Some(seed) if seed.get_integer("Ff").unwrap_or(0) != 0 => Err(Error::unsupported(
                "12.7.5.5",
                format!("the field {} has binding seed values, which are not supported", field.name),
            )),
            _ => Ok(()),
        }
    }
}

fn form_of(document: &Document<'_>) -> Result<Dictionary> {
    Ok(form(document.file(), document.catalog())?.unwrap_or_default())
}

/// The space that a signature needs at most, unless the authority embeds
/// unusually many certificates.
fn estimate(signer: &dyn Signer, time_stamp: bool) -> usize {
    let certificates: usize =
        std::iter::once(signer.certificate()).chain(signer.chain()).map(|c: &Certificate| c.der().len()).sum();
    let value = match signer.algorithm() {
        SignatureAlgorithm::RsaPkcs1(_) | SignatureAlgorithm::RsaPss(..) => 1024,
        _ => 160,
    };
    // Attributes, names and the MAC token of encrypted files.
    certificates + value + 2048 + if time_stamp { 12_288 } else { 0 }
}

/// Streams of the document security store: key of the array, content and
/// identifier.
#[derive(Default)]
struct Pool {
    known: Vec<(&'static str, Vec<u8>, ObjectId)>,
}

impl Pool {
    fn load(&mut self, document: &Document<'_>, dss: &Dictionary, key: &'static str) -> Result<()> {
        for (id, data) in document.dss_streams(dss, key)? {
            self.known.push((key, data, id));
        }
        Ok(())
    }

    /// Adds `data` to the store unless it is there, and to `selected`.
    fn select(
        &mut self,
        update: &mut IncrementalUpdate<'_, '_>,
        selected: &mut Vec<Object>,
        key: &'static str,
        data: &[u8],
    ) -> Result<()> {
        let found = self.known.iter().find(|(k, d, _)| *k == key && d == data).map(|(.., id)| *id);
        let id = found.unwrap_or_else(|| {
            let stream: Stream = flate_stream(Dictionary::new(), data);
            let id = update.add(stream);
            self.known.push((key, data.to_vec(), id));
            id
        });
        let reference = Object::Reference(id);
        if !selected.contains(&reference) {
            selected.push(reference);
        }
        Ok(())
    }
}

impl DocumentBuilder {
    /// An unsigned signature field merged with a widget annotation, without
    /// its position.
    pub(crate) fn signature_field(&mut self, name: &str, lock: Option<&FieldLock>) -> Result<Dictionary> {
        if name.is_empty() || name.contains('.') || self.field_names.iter().any(|n| n == name) {
            let message = format!("the signature field name {name:?} is empty, contains a period or is used already");
            return Err(invalid(message));
        }
        self.field_names.push(name.to_owned());
        let mut field = Dictionary::new()
            .with("Type", Object::name("Annot"))
            .with("Subtype", Object::name("Widget"))
            // Print (Table 167).
            .with("F", 4)
            .with("FT", Object::name("Sig"))
            .with("T", encode_text_string(name));
        if let Some(lock) = lock {
            field.set("Lock", self.add_object(lock.to_dictionary()));
        }
        Ok(field)
    }
}
