//! Signing documents: signature fields (ISO 32000-2 12.7.5.5), signatures
//! (12.8.1 to 12.8.3), document time-stamps (12.8.5) and the document
//! security store (12.8.4.3).
//!
//! Every operation appends an incremental update, so earlier signatures
//! stay intact.

use crate::attestation::{LegalAttestation, count_update};
use crate::builder::DocumentBuilder;
use crate::fields::{FormField, LockedFields, fields, form};
use crate::geometry::Rect;
use crate::modification::count_changes;
use crate::reader::{Document, existing};
use crate::seed_value::{Facts, SeedValues};
use crate::verify::{SignatureKind, VerificationOptions};
use telchar_file::integrity::signature_error;
use telchar_file::pki::chain::Store;
use telchar_file::pki::cms::{self, SignaturePolicy, SignedDetails, Signer};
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
#[non_exhaustive]
pub enum SignatureFormat {
    /// `ETSI.CAdES.detached` (PAdES), introduced with PDF 2.0.
    #[default]
    Cades,
    /// `adbe.pkcs7.detached`, which older readers understand too.
    Pkcs7,
}

impl SignatureFormat {
    pub(crate) const ALL: [Self; 2] = [Self::Cades, Self::Pkcs7];

    /// `SubFilter` (Table 255).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Cades => "ETSI.CAdES.detached",
            Self::Pkcs7 => "adbe.pkcs7.detached",
        }
    }
}

/// How the signer proved to the application who they are (`Prop_AuthType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AuthenticationMethod {
    /// A number.
    Pin,
    /// A password.
    Password,
    /// A fingerprint.
    Fingerprint,
}

impl AuthenticationMethod {
    const ALL: [Self; 3] = [Self::Pin, Self::Password, Self::Fingerprint];

    fn name(self) -> &'static str {
        match self {
            Self::Pin => "PIN",
            Self::Password => "Password",
            Self::Fingerprint => "Fingerprint",
        }
    }

    pub(crate) fn from_name(name: &Name) -> Option<Self> {
        Self::ALL.into_iter().find(|method| name == method.name())
    }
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
    pub(crate) fn to_dictionary(&self) -> Dictionary {
        let mut dict = Dictionary::new().with("Type", Object::name("SigFieldLock"));
        self.fields.write(&mut dict);
        if let Some(allowed) = self.allowed {
            dict.set("P", allowed as i64);
        }
        dict
    }
}

/// The signature handler that Telchar names (`Filter`), which common
/// programs know.
const HANDLER: &str = "Adobe.PPKLite";

/// What a store knows about the certificates of a chain.
#[derive(Default)]
struct Evidence {
    certificates: Vec<Vec<u8>>,
    responses: Vec<Vec<u8>>,
    lists: Vec<Vec<u8>>,
}

impl Evidence {
    fn find(store: &Store, chain: Vec<Certificate>) -> Self {
        fn add(list: &mut Vec<Vec<u8>>, der: &[u8]) -> bool {
            let new = !list.iter().any(|known| known == der);
            if new {
                list.push(der.to_vec());
            }
            new
        }
        let mut out = Self::default();
        let mut pending = vec![chain];
        while let Some(chain) = pending.pop() {
            for (i, certificate) in chain.iter().enumerate() {
                add(&mut out.certificates, certificate.der());
                let Some(issuer) = chain.get(i + 1) else { continue };
                for response in store.responses.iter().filter(|r| r.check(certificate, issuer).is_some()) {
                    add(&mut out.responses, response.der());
                    // The responder is needed for validation as well.
                    for responder in response.certificates() {
                        add(&mut out.certificates, responder.der());
                    }
                }
                for (list, signer) in store.lists_for(certificate, issuer) {
                    // So is the signer of an indirect list, with its chain.
                    if add(&mut out.lists, list.der()) && signer != issuer {
                        pending.push(store.chain(signer));
                    }
                }
            }
        }
        out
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
    format: Option<SignatureFormat>,
    name: Option<String>,
    reason: Option<String>,
    location: Option<String>,
    contact: Option<String>,
    time: Option<Time>,
    certify: Option<AllowedChanges>,
    lock: Option<FieldLock>,
    reserve: Option<usize>,
    application: Option<(String, String)>,
    authentication: Option<(AuthenticationMethod, u32)>,
    attestation: Option<String>,
    details: SignedDetails,
    evidence: Option<&'t Store>,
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

    /// Selects the format of the signature value instead of the one that the
    /// seed values of the field prefer, or else [`SignatureFormat::Cades`].
    #[must_use]
    pub fn format(mut self, format: SignatureFormat) -> Self {
        self.format = Some(format);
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

    /// The author's explanation of contents that can look different on other
    /// systems, for a certification signature (12.8.7). The number of such
    /// contents is added in any case.
    #[must_use]
    pub fn attestation(mut self, text: &str) -> Self {
        self.attestation = Some(text.into());
        self
    }

    /// The program that the signer uses (`Prop_Build`).
    #[must_use]
    pub fn application(mut self, name: &str, version: &str) -> Self {
        self.application = Some((name.into(), version.into()));
        self
    }

    /// How the signer proved to the application who they are, and how many
    /// seconds ago (`Prop_AuthType` and `Prop_AuthTime`).
    #[must_use]
    pub fn authenticated(mut self, method: AuthenticationMethod, seconds: u32) -> Self {
        self.authentication = Some((method, seconds));
        self
    }

    /// The rules that the signature follows, which the signer knows and
    /// accepts.
    #[must_use]
    pub fn policy(mut self, policy: SignaturePolicy) -> Self {
        self.details.policy = Some(policy);
        self
    }

    /// What the signature means, as the object identifier of a commitment
    /// type (ETSI EN 319 122-1 5.2.3).
    #[must_use]
    pub fn commitment(mut self, identifier: &str) -> Self {
        self.details.commitment = Some(identifier.into());
        self
    }

    /// Includes the revocation lists and OCSP responses in `store` for the
    /// certificates of the signer (12.8.3.3.2). Only for
    /// [`SignatureFormat::Pkcs7`]; for the other format see
    /// [`Document::add_validation_data`].
    #[must_use]
    pub fn revocation_data(mut self, store: &'t Store) -> Self {
        self.evidence = Some(store);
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
        match existing(file, page.dict.get("Annots")) {
            Some(list) => {
                let annotations = append(Some(file.resolve(&Object::Reference(list))?))?;
                self.update.set(list, annotations)?;
            }
            None => {
                let mut dict = page.dict.clone();
                let direct = page.dict.get("Annots").filter(|o| o.as_reference().is_none());
                dict.set("Annots", append(direct.cloned())?);
                self.update.set(page.id, dict)?;
            }
        }
        let mut form = form(file, &self.catalog)?.unwrap_or_default();
        match existing(file, form.get("Fields")) {
            Some(list) => {
                let fields = append(Some(file.resolve(&Object::Reference(list))?))?;
                self.update.set(list, fields)?;
            }
            None => {
                let direct = form.get("Fields").filter(|o| o.as_reference().is_none());
                let fields = append(direct.cloned())?;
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
        match existing(self.document.file(), self.catalog.get("AcroForm")) {
            Some(id) => self.update.set(id, form)?,
            None => self.catalog.set("AcroForm", form),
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
    /// does not permit signing, or if the field has seed values
    /// ([`Document::seed_values`]) that the options do not meet.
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
        let mut seeds = SeedValues::default();
        if let Some(field) = existing {
            if !field.is_signature() {
                return Err(invalid(format!("the field {name} is no signature field")));
            }
            let value = field.value.as_ref().map(|v| self.file().resolve(v)).transpose()?;
            if value.is_some_and(|value| value != Object::Null) {
                return Err(invalid(format!("the field {name} is signed already")));
            }
            if options.appearance.as_ref().is_some_and(|a| a.rect.width() != 0.0) {
                return Err(invalid(format!("the field {name} exists and has a position already")));
            }
            seeds = self.binding_seeds(field)?;
            if let Some(dict) = self.resolved_dictionary(&field.dict, "Lock")? {
                lock = Some(self.read_lock(&dict)?);
            }
        }

        let format = options.format.or_else(|| seeds.preferred_format()).unwrap_or_default();
        let mut details = options.details;
        if let Some(store) = options.evidence {
            if format != SignatureFormat::Pkcs7 {
                let message = "revocation data in the signature needs the format adbe.pkcs7.detached (12.8.3.3.2)";
                return Err(invalid(message));
            }
            let mut store = store.clone();
            store.certificates.extend_from_slice(signer.chain());
            let found = Evidence::find(&store, store.chain(signer.certificate()));
            if found.lists.is_empty() && found.responses.is_empty() {
                return Err(invalid("there is no revocation data for the certificate of the signer"));
            }
            (details.lists, details.responses) = (found.lists, found.responses);
        }
        if options.attestation.is_some() && options.certify.is_none() {
            return Err(invalid("a legal attestation belongs to a certification signature (12.8.7)"));
        }
        let attestation = match options.attestation {
            Some(text) => Some(text),
            None => self.legal_attestation()?.and_then(|legal| legal.attestation),
        };
        let locks = lock.as_ref().and_then(|lock| lock.allowed);
        let mut violations = seeds.violations(&Facts {
            handler: HANDLER,
            format: format.name(),
            hash: matches!(algorithm, SignatureAlgorithm::RsaPkcs1(_) | SignatureAlgorithm::RsaPss(..)).then_some(hash),
            reason: options.reason.as_deref(),
            certifies: options.certify,
            time_stamp: options.authority.is_some(),
            attestation: attestation.as_deref(),
            revocation_data: options.evidence.is_some(),
            locks_document: options.certify.min(locks).or(options.certify).or(locks) == Some(AllowedChanges::None),
            appearance: None,
            certificate: signer.certificate(),
            chain: signer.chain(),
            policy: details.policy.as_ref(),
            commitment: details.commitment.as_deref(),
        });
        // Of several formats, the first one that the program supports.
        if let Some(first) = seeds.preferred_format().filter(|first| *first != format)
            && seeds.formats.as_ref().is_some_and(|f| f.required)
        {
            violations.push(format!("the format shall be {}", first.name()));
        }
        if !violations.is_empty() {
            let message = format!("the seed values of the field {name} are not met: {}", violations.join("; "));
            return Err(Error::new(ErrorKind::InvalidSignature, message));
        }

        let signature = revision.update.allocate();
        let mut dict = Dictionary::new()
            .with("Type", Object::name("Sig"))
            .with("Filter", Object::name(HANDLER))
            .with("SubFilter", Object::name(format.name()))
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
        if let Some((name, version)) = options.application {
            // Adobe PDF Signature Build Dictionary Specification.
            let app =
                Dictionary::new().with("Name", Name::new(name.into_bytes())?).with("REx", encode_text_string(&version));
            let module = Dictionary::new().with("Name", Object::name("Telchar"));
            dict.set("Prop_Build", Dictionary::new().with("Filter", module).with("App", app));
        }
        if let Some((method, seconds)) = options.authentication {
            dict.set("Prop_AuthTime", i64::from(seconds));
            dict.set("Prop_AuthType", Object::name(method.name()));
        }
        if let Some(range) = signatures.last().and_then(|s| s.range.as_ref().ok()) {
            let changes = count_changes(&self.revision(range.end)?, self)?;
            dict.set("Changes", Object::Array(changes.into_iter().map(Object::Integer).collect()));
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
                if let Some(lock) = lock.as_ref().filter(|_| !field.dict.contains_key("Lock")) {
                    let lock = revision.update.add(lock.to_dictionary());
                    entries.set("Lock", lock);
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
        if format == SignatureFormat::Cades {
            revision.require_version(Version::PDF_2_0);
        }
        if options.certify.is_some() {
            let mut legal = count_update(&revision.catalog, &revision.update);
            legal.attestation = attestation;
            if legal != LegalAttestation::default() {
                revision.catalog.set("Legal", legal.to_dictionary());
            }
        }
        revision.finish_catalog()?;

        let more: usize = details.lists.iter().chain(&details.responses).map(|d| d.len() + 8).sum();
        let reserve = options.reserve.unwrap_or_else(|| estimate(signer, options.authority.is_some()) + more);
        let mut unsigned = revision.update.write_for_signature(signature, reserve)?;
        let mut value =
            cms::Signature::detached_with(signer, &unsigned.digest(hash), &details).map_err(signature_error)?;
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
        self.store_validation_data(store, now, None, random)
    }

    /// Like [`Document::add_validation_data`], and proves with a time-stamp
    /// for each signature when its data was stored (`TS`, Table 262).
    pub fn add_stamped_validation_data(
        &self,
        store: &Store,
        now: Time,
        authority: &mut dyn TimestampAuthority,
        random: Option<Random>,
    ) -> Result<Vec<u8>> {
        self.store_validation_data(store, now, Some(authority), random)
    }

    fn store_validation_data(
        &self,
        store: &Store,
        now: Time,
        mut authority: Option<&mut dyn TimestampAuthority>,
        random: Option<Random>,
    ) -> Result<Vec<u8>> {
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
                let found = Evidence::find(&available, chain);
                for (i, key, items) in
                    [(0, "Certs", found.certificates), (1, "OCSPs", found.responses), (2, "CRLs", found.lists)]
                {
                    for item in items {
                        pool.select(&mut revision.update, &mut selected[i], key, &item)?;
                    }
                }
            }
            let mut record = Dictionary::new().with("Type", Object::name("VRI")).with("TU", pdf_date(now));
            if let Some(authority) = authority.as_deref_mut() {
                let value = report.signature.value();
                let digest = Hash::Sha256.digest(&value);
                let token =
                    tsp::obtain(authority, Hash::Sha256, &digest, &mut revision.random).map_err(signature_error)?;
                record.set("TS", revision.update.add(flate_stream(Dictionary::new(), &token)));
            }
            for (key, objects) in ["Cert", "OCSP", "CRL"].into_iter().zip(selected) {
                if !objects.is_empty() {
                    record.set(key, Object::Array(objects));
                }
            }
            records.insert(Name::new(report.signature.record_key())?, revision.update.add(record));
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
