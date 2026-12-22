//! Reading and checking the signatures of a document (ISO 32000-2 12.8).
//!
//! A signature answers several separate questions, and so does a
//! [`SignatureReport`]: whether the signed bytes are unchanged, whether later
//! updates only made permitted changes, and whether the certificate leads to
//! somebody that the application trusts.

use crate::fields::{FormField, LockedFields};
use crate::modification::forbidden_changes;
use crate::reader::Document;
use crate::seed_value::{Facts, SeedValues};
use crate::signature::{AllowedChanges, AuthenticationMethod, FieldLock, invalid};
use std::collections::BTreeSet;
use telchar_file::Hash;
use telchar_file::integrity::{ByteRange, signature_error};
use telchar_file::pki::chain::{Purpose, Store, Validation};
use telchar_file::pki::cms::{self, SignedData};
use telchar_file::pki::revocation::{OcspResponse, RevocationList};
use telchar_file::pki::tsp::Token;
use telchar_file::pki::{Certificate, SignatureAlgorithm, Time};
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, PdfDate, Result, UtOffset, decode_text_string};

/// The types of signatures (12.8.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SignatureKind {
    /// An approval signature.
    Approval,
    /// The certification signature of the author, which restricts changes.
    Certification,
    /// A document time-stamp (12.8.5).
    DocumentTimeStamp,
}

/// A signed signature field.
#[derive(Debug, Clone, PartialEq)]
pub struct SignatureInfo {
    /// The fully qualified name of the field.
    pub field: String,
    /// The type of signature.
    pub kind: SignatureKind,
    /// `SubFilter`, the format of the signature value.
    pub format: String,
    /// The signature value with its padding.
    pub contents: Vec<u8>,
    /// The signed bytes of the file, or why they cannot be determined.
    pub range: Result<ByteRange>,
    /// The changes that a certification signature permits.
    pub certifies: Option<AllowedChanges>,
    /// The fields that are locked by the signature.
    pub lock: Option<FieldLock>,
    /// The signer according to the signature dictionary (not verified).
    pub name: Option<String>,
    /// The reason for signing.
    pub reason: Option<String>,
    /// The place of signing.
    pub location: Option<String>,
    /// How to reach the signer.
    pub contact: Option<String>,
    /// The time of signing that the signer claims (not verified).
    pub claimed_time: Option<PdfDate>,
    /// According to the signer, the number of pages altered, of fields
    /// altered and of fields filled in since the previous signature
    /// (`Changes`).
    pub changes: Option<[i64; 3]>,
    /// The program that the signer used, with its version if known
    /// (`Prop_Build`).
    pub application: Option<String>,
    /// How the signer proved who they are (`Prop_AuthType`).
    pub authentication: Option<AuthenticationMethod>,
    /// How many seconds before signing that was (`Prop_AuthTime`).
    pub authentication_age: Option<i64>,
    /// The signature dictionary.
    pub dict: Dictionary,
}

impl SignatureInfo {
    /// End of the signed revision; 0 if unknown.
    fn end(&self) -> usize {
        self.range.as_ref().map_or(0, |r| r.end)
    }
}

/// Information about the validation of a signature in the document security
/// store (Table 262).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationRecord {
    /// The name of the signature field, if the signature is in the document.
    pub field: Option<String>,
    /// When the record was made, as stated (`TU`).
    pub created: Option<PdfDate>,
    /// When it was made according to a time-stamp for the signature (`TS`).
    /// The authority is not checked.
    pub stamped: Option<Time>,
}

/// Settings for [`Document::verify_signatures`].
#[derive(Debug, Clone, Copy, Default)]
pub struct VerificationOptions {
    /// The time for which certificates are checked unless a time-stamp
    /// proves an earlier one. The default is the system time.
    pub time: Option<Time>,
}

/// Where the time of a check comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TimeSource {
    /// The time of verification; nothing proves an earlier one.
    Verification,
    /// A trusted time-stamp in the signature.
    SignatureTimeStamp,
    /// A trusted later time-stamp of the document.
    DocumentTimeStamp,
}

/// What is wrong with a signature.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SignatureProblem {
    /// The signature or its dictionary does not follow the standard, or
    /// uses a feature that is not supported.
    Format(String),
    /// The cryptographic check failed.
    Invalid(cms::Invalid),
    /// Updates after signing changed something that shall not change.
    ForbiddenChanges(Vec<String>),
}

impl std::fmt::Display for SignatureProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format(message) => f.write_str(message),
            Self::Invalid(invalid) => write!(f, "{invalid}"),
            Self::ForbiddenChanges(changes) => write!(f, "forbidden changes after signing: {}", changes.join("; ")),
        }
    }
}

/// The result of checking one signature.
#[derive(Debug, Clone, PartialEq)]
pub struct SignatureReport {
    /// The signature.
    pub signature: SignatureInfo,
    /// Why the signature is not valid; empty if it is.
    pub problems: Vec<SignatureProblem>,
    /// Whether the signature covers the whole file, so that there are no
    /// later updates.
    pub covers_file: bool,
    /// The algorithm of the signature.
    pub algorithm: Option<SignatureAlgorithm>,
    /// The certificate of the signer or time-stamp authority.
    pub certificate: Option<Certificate>,
    /// The check of the certificate.
    pub validation: Option<Validation>,
    /// The time for which the certificate was checked. For a document
    /// time-stamp, see [`SignatureReport::stamped_time`].
    pub time: Time,
    /// Where that time comes from.
    pub time_source: TimeSource,
    /// The time that the time-stamp in the signature, or the document
    /// time-stamp itself, states. Only proven if its authority is trusted.
    pub stamped_time: Option<Time>,
    /// The check of the authority of the time-stamp in the signature.
    pub time_stamp_validation: Option<Validation>,
    /// Why the time-stamp in the signature was not used.
    pub time_stamp_problem: Option<String>,
}

impl SignatureReport {
    /// Whether the signature is correct and only permitted changes followed.
    /// Says nothing about who signed; see [`SignatureReport::is_trusted`].
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.problems.is_empty()
    }

    /// Whether the signature is valid and its certificate leads to a trusted
    /// one. The revocation status may be unknown
    /// ([`Validation::unknown_revocation`]).
    #[must_use]
    pub fn is_trusted(&self) -> bool {
        self.is_valid() && self.validation.as_ref().is_some_and(Validation::is_trusted)
    }
}

/// Whether a signature dictionary is a document time-stamp (Table 255).
pub(crate) fn is_time_stamp(dict: &Dictionary) -> bool {
    dict.has_type("DocTimeStamp") || dict.get_name("SubFilter").is_some_and(|n| *n == "ETSI.RFC3161")
}

/// A revision that ends with a signature.
struct SignedRevision<'a> {
    document: Document<'a>,
    signatures: Vec<SignatureInfo>,
    allowed: AllowedChanges,
    /// The changes since then that are not permitted, for the fields that a
    /// signature locks.
    changes: Vec<(Option<LockedFields>, Vec<String>)>,
}

impl<'a> SignedRevision<'a> {
    fn read(current: &Document<'a>, end: usize) -> Result<Self> {
        let document = current.revision(end)?;
        let (signatures, allowed) = (document.signatures()?, document.allowed_changes()?);
        Ok(Self { document, signatures, allowed, changes: Vec::new() })
    }

    fn changes_until(&mut self, current: &Document<'_>, signature: &SignatureInfo) -> Result<Vec<String>> {
        // The permissions are those that were signed.
        let original = self.signatures.iter().find(|s| s.field == signature.field);
        let Some(original) = original.filter(|s| s.contents == signature.contents) else {
            return Err(invalid("the revision does not contain the signature"));
        };
        let locked = original.lock.as_ref().map(|l| &l.fields);
        if let Some((_, changes)) = self.changes.iter().find(|(known, _)| known.as_ref() == locked) {
            return Ok(changes.clone());
        }
        let changes = forbidden_changes(&self.document, current, self.allowed, locked)?;
        self.changes.push((locked.cloned(), changes.clone()));
        Ok(changes)
    }
}

/// The cryptographic part of a check.
struct Checked {
    problems: Vec<SignatureProblem>,
    algorithm: Option<SignatureAlgorithm>,
    certificate: Option<Certificate>,
    /// Tokens and the signature value they are for.
    time_stamps: Vec<Vec<u8>>,
    value: Vec<u8>,
    token: Option<Token>,
}

impl Checked {
    fn failed(problem: SignatureProblem) -> Self {
        Self {
            problems: vec![problem],
            algorithm: None,
            certificate: None,
            time_stamps: Vec::new(),
            value: Vec::new(),
            token: None,
        }
    }
}

impl<'a> Document<'a> {
    /// The document as it was when its file ended at `end`, for example the
    /// [`ByteRange::end`] of a signature: the version that was signed.
    pub fn revision(&self, end: usize) -> Result<Document<'a>> {
        Document::from_file(self.file().revision(end)?)
    }

    /// The signed signature fields in the order of signing.
    pub fn signatures(&self) -> Result<Vec<SignatureInfo>> {
        let mut out = Vec::new();
        for field in self.form_fields()?.iter().filter(|f| f.is_signature()) {
            match field.value.as_ref().map(|v| self.file().resolve(v)).transpose()? {
                None | Some(Object::Null) => {}
                Some(Object::Dictionary(dict)) => out.push(self.read_signature(field, &dict)?),
                Some(_) => {
                    return Err(invalid(format!("V of the field {} shall be a dictionary (12.7.5.5)", field.name)));
                }
            }
        }
        out.sort_by_key(SignatureInfo::end);
        Ok(out)
    }

    fn read_signature(&self, field: &FormField, dict: &Dictionary) -> Result<SignatureInfo> {
        let contents = match dict.get("Contents") {
            Some(Object::String(s)) => s.as_bytes().to_vec(),
            _ => Vec::new(),
        };
        let range = if contents.is_empty() {
            Err(invalid("Contents shall be a direct string (Table 255)"))
        } else {
            ByteRange::parse(dict.get("ByteRange").unwrap_or(&Object::Null), self.file().input(), &contents)
        };
        let mut certifies = None;
        let mut fields = None;
        let references = dict.get("Reference").map(|o| self.file().resolve(o)).transpose()?;
        for reference in references.as_ref().and_then(Object::as_array).unwrap_or_default() {
            let Object::Dictionary(reference) = self.file().resolve(reference)? else { continue };
            let parameters = self.resolved_dictionary(&reference, "TransformParams")?.unwrap_or_default();
            match reference.get_name("TransformMethod").map(|n| n.as_bytes()) {
                Some(b"DocMDP") => {
                    let number = parameters.get_integer("P").unwrap_or(2);
                    // An unknown value shall not permit more than a known one.
                    certifies = Some(AllowedChanges::from_number(number).unwrap_or(AllowedChanges::None));
                }
                Some(b"FieldMDP") => fields = Some(LockedFields::read(self.file(), &parameters)?),
                _ => {}
            }
        }
        let lock = self.resolved_dictionary(&field.dict, "Lock")?.map(|d| self.read_lock(&d)).transpose()?;
        let allowed = lock.as_ref().and_then(|l| l.allowed);
        // The lock of the field counts if the signer did not copy it.
        let lock = fields.or(lock.map(|l| l.fields)).map(|fields| FieldLock { fields, allowed });
        let text = |key: &str| match dict.get(key) {
            Some(Object::String(s)) => decode_text_string(s.as_bytes()).ok().map(|t| t.text),
            _ => None,
        };
        let kind = match certifies {
            _ if is_time_stamp(dict) => SignatureKind::DocumentTimeStamp,
            Some(_) => SignatureKind::Certification,
            None => SignatureKind::Approval,
        };
        let build = self.resolved_dictionary(dict, "Prop_Build").ok().flatten();
        let app = build.and_then(|b| self.resolved_dictionary(&b, "App").ok().flatten()).unwrap_or_default();
        let application = app.get_name("Name").map(|name| {
            let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
            match app.get("REx") {
                Some(Object::String(s)) => {
                    let version = decode_text_string(s.as_bytes()).map(|t| t.text).unwrap_or_default();
                    format!("{name} {version}")
                }
                _ => name,
            }
        });
        Ok(SignatureInfo {
            field: field.name.clone(),
            kind,
            format: dict.get_name("SubFilter").and_then(|n| n.as_str()).unwrap_or_default().to_owned(),
            contents,
            range,
            certifies,
            lock,
            name: text("Name"),
            reason: text("Reason"),
            location: text("Location"),
            contact: text("ContactInfo"),
            claimed_time: text("M").and_then(|m| PdfDate::parse(&m).ok()),
            changes: dict.get("Changes").and_then(changes_of),
            application,
            authentication: dict.get_name("Prop_AuthType").and_then(AuthenticationMethod::from_name),
            authentication_age: dict.get_integer("Prop_AuthTime"),
            dict: dict.clone(),
        })
    }

    /// What may be changed in the document according to its signatures.
    ///
    /// Without a certification signature this is [`AllowedChanges::Annotate`]
    /// (Table 236). Says nothing about documents without signatures, which
    /// may be changed at will.
    pub fn allowed_changes(&self) -> Result<AllowedChanges> {
        let limits = self.signatures()?;
        let limits = limits.iter().flat_map(|s| [s.certifies, s.lock.as_ref().and_then(|l| l.allowed)]);
        Ok(limits.flatten().min().unwrap_or(AllowedChanges::Annotate))
    }

    /// Checks all signatures in the order of signing.
    ///
    /// `store` contains the certificates that the application trusts and any
    /// other validation data it has. Data in the document and its signatures
    /// is used as well, but never trusted by itself. Nothing is downloaded.
    ///
    /// Certificates are checked for the earliest time at which the signature
    /// is proven to exist: that of trusted time-stamps in the signature or of
    /// the document, or else the time of the check.
    pub fn verify_signatures(&self, store: &Store, options: &VerificationOptions) -> Result<Vec<SignatureReport>> {
        let signatures = self.signatures()?;
        let mut store = store.clone();
        self.add_document_data(&mut store);
        let mut proven = (options.time.unwrap_or_else(Time::now), TimeSource::Verification);
        let mut reports = Vec::with_capacity(signatures.len());
        // Many fields can have the same signature, which is checked once: the
        // results for signatures of the same revision, and this revision.
        let mut known: Vec<SignatureReport> = Vec::new();
        let mut revision = None;
        // From the last one, because later time-stamps prove the time of
        // earlier signatures (12.8.5.3).
        for (i, signature) in signatures.iter().enumerate().rev() {
            known.retain(|report| report.signature.end() == signature.end());
            let same = known.iter().find(|report| report.signature.dict == signature.dict);
            let mut report = if let Some(same) = same {
                SignatureReport { signature: signature.clone(), ..same.clone() }
            } else {
                let checked = match &signature.range {
                    Ok(range) => self.check_value(signature, *range, &store),
                    Err(e) => Checked::failed(SignatureProblem::Format(e.message.clone())),
                };
                let report = self.validate(signature.clone(), checked, &store, proven);
                if signature.range.is_ok() {
                    known.push(report.clone());
                }
                report
            };
            if report.is_valid()
                && signature.kind == SignatureKind::DocumentTimeStamp
                && report.validation.as_ref().is_some_and(Validation::is_trusted)
                && let Some(time) = report.stamped_time
                && time <= proven.0
            {
                proven = (time, TimeSource::DocumentTimeStamp);
            }
            let earlier = signatures[..i].iter().any(|s| s.kind != SignatureKind::DocumentTimeStamp);
            if signature.kind == SignatureKind::Certification && earlier {
                let message = "a certification signature shall be the first signature (12.8.1)";
                report.problems.push(SignatureProblem::Format(message.into()));
            }
            if let Ok(range) = signature.range
                && !report.covers_file
            {
                let (_, signed) = match revision.take().filter(|(end, _)| *end == range.end) {
                    Some(known) => revision.insert(known),
                    None => revision.insert((range.end, SignedRevision::read(self, range.end))),
                };
                let changes = match signed {
                    Ok(signed) => signed.changes_until(self, signature),
                    Err(e) => Err(e.clone()),
                };
                match changes {
                    Ok(changes) if changes.is_empty() => {}
                    Ok(changes) => report.problems.push(SignatureProblem::ForbiddenChanges(changes)),
                    Err(e) => {
                        let message = format!("the signed revision cannot be compared: {}", e.message);
                        report.problems.push(SignatureProblem::Format(message));
                    }
                }
            }
            reports.push(report);
        }
        reports.reverse();
        Ok(reports)
    }

    /// The cryptographic check according to the format (12.8.3).
    fn check_value(&self, signature: &SignatureInfo, range: ByteRange, store: &Store) -> Checked {
        let input = self.file().input();
        let format = |message: String| Checked::failed(SignatureProblem::Format(message));
        match signature.format.as_str() {
            "ETSI.RFC3161" => {
                let token = match Token::from_der(&signature.contents) {
                    Ok(token) => token,
                    Err(e) => return format(signature_error(e).message),
                };
                let mut problems = Vec::new();
                if !token.covers(&range.digest(input, token.hash())) {
                    problems.push(SignatureProblem::Invalid(cms::Invalid::Digest));
                } else if let Err(e) = token.verify(store, token.time()) {
                    problems.push(SignatureProblem::Invalid(e));
                }
                let certificates = [token.signed_data().certificates(), &store.certificates].concat();
                let signer = token.signed_data().signers().first();
                Checked {
                    problems,
                    algorithm: signer.map(cms::SignerInfo::algorithm),
                    certificate: signer.and_then(|s| s.certificate(&certificates)).cloned(),
                    time_stamps: Vec::new(),
                    value: Vec::new(),
                    token: Some(token),
                }
            }
            "adbe.x509.rsa_sha1" => self.check_pkcs1(signature, range),
            "adbe.pkcs7.detached" | "adbe.pkcs7.sha1" | "ETSI.CAdES.detached" => {
                let data = match SignedData::from_der(&signature.contents) {
                    Ok(data) => data,
                    Err(e) => return format(signature_error(e).message),
                };
                let [signer] = data.signers() else {
                    return format("the signature shall have exactly one signer (12.8.3.3.1)".into());
                };
                let digest = if signature.format == "adbe.pkcs7.sha1" {
                    let digest = range.digest(input, Hash::Sha1);
                    if data.content() != Some(&digest) {
                        return Checked::failed(SignatureProblem::Invalid(cms::Invalid::Digest));
                    }
                    signer.hash().digest(&digest)
                } else if data.content().is_some() {
                    return format("a detached signature shall not contain data (12.8.3.3.1)".into());
                } else {
                    range.digest(input, signer.hash())
                };
                let certificates = [data.certificates(), &store.certificates, &store.trusted].concat();
                let certificate = signer.certificate(&certificates).cloned();
                let mut problems = Vec::new();
                match &certificate {
                    None => problems.push(SignatureProblem::Format("the certificate of the signer is missing".into())),
                    Some(certificate) => {
                        if let Err(e) = signer.verify(certificate, data.content_type(), &digest) {
                            problems.push(SignatureProblem::Invalid(e));
                        } else if data.content_type() != cms::DATA {
                            problems.push(SignatureProblem::Format("the content type shall be data".into()));
                        } else if signature.format == "ETSI.CAdES.detached"
                            && signer.names_certificate(certificate).is_none()
                        {
                            let missing = cms::Invalid::MissingAttribute("signing-certificate");
                            problems.push(SignatureProblem::Invalid(missing));
                        }
                    }
                }
                Checked {
                    problems,
                    algorithm: Some(signer.algorithm()),
                    certificate,
                    time_stamps: signer.time_stamps().into_iter().map(<[u8]>::to_vec).collect(),
                    value: signer.value().to_vec(),
                    token: None,
                }
            }
            "" => format("the signature has no SubFilter, so its format is unknown".into()),
            other => format(format!("signatures of the format {other} are not supported")),
        }
    }

    /// The deprecated format `adbe.x509.rsa_sha1` (12.8.3.2).
    fn check_pkcs1(&self, signature: &SignatureInfo, range: ByteRange) -> Checked {
        let format = |message: &str| Checked::failed(SignatureProblem::Format(message.into()));
        let certificate = signature.certificates().into_iter().next();
        let Some(certificate) = certificate else { return format("Cert is required for this format (Table 255)") };
        let Ok(value) = cms::octet_string(&signature.contents) else {
            return format("Contents shall be a DER-encoded PKCS #1 object (12.8.3.2)");
        };
        let key = match certificate.public_key() {
            Ok(key) => key,
            Err(e) => return format(&e.to_string()),
        };
        let input = self.file().input();
        // Newer hash functions are permitted as well (Table 260).
        let hash = [Hash::Sha1, Hash::Sha256, Hash::Sha384, Hash::Sha512]
            .into_iter()
            .find(|&h| key.verify_digest(SignatureAlgorithm::RsaPkcs1(h), &range.digest(input, h), &value));
        Checked {
            problems: if hash.is_some() { Vec::new() } else { vec![SignatureProblem::Invalid(cms::Invalid::Digest)] },
            algorithm: hash.map(SignatureAlgorithm::RsaPkcs1),
            certificate: Some(certificate),
            time_stamps: Vec::new(),
            value,
            token: None,
        }
    }

    /// Checks the certificate at the best known time.
    fn validate(
        &self,
        signature: SignatureInfo,
        checked: Checked,
        store: &Store,
        proven: (Time, TimeSource),
    ) -> SignatureReport {
        let input = self.file().input();
        let covers_file = input.get(signature.end()..).is_some_and(|rest| rest.iter().all(u8::is_ascii_whitespace));
        let mut report = SignatureReport {
            signature,
            problems: checked.problems,
            covers_file,
            algorithm: checked.algorithm,
            certificate: checked.certificate,
            validation: None,
            time: proven.0,
            time_source: proven.1,
            stamped_time: checked.token.as_ref().map(Token::time),
            time_stamp_validation: None,
            time_stamp_problem: None,
        };
        if let Some(token) = &checked.token {
            report.validation = token.verify(store, proven.0).ok();
            return report;
        }
        let mut store = store.clone();
        add_signature_data(&mut store, &report.signature);
        for bytes in &checked.time_stamps {
            let result = Token::from_der(bytes).map_err(|e| e.to_string()).and_then(|token| {
                if !token.covers(&token.hash().digest(&checked.value)) {
                    return Err("the time-stamp belongs to another signature".to_owned());
                }
                let validation = token.verify(&store, proven.0).map_err(|e| e.to_string())?;
                Ok((token.time(), validation))
            });
            match result {
                Err(problem) => report.time_stamp_problem = Some(problem),
                Ok((time, validation)) => {
                    let trusted = validation.is_trusted();
                    report.stamped_time = Some(time);
                    if !trusted {
                        let problems: Vec<String> = validation.problems.iter().map(ToString::to_string).collect();
                        report.time_stamp_problem = Some(problems.join("; "));
                    }
                    report.time_stamp_validation = Some(validation);
                    if trusted && time <= proven.0 {
                        (report.time, report.time_source) = (time, TimeSource::SignatureTimeStamp);
                        report.time_stamp_problem = None;
                        break;
                    }
                }
            }
        }
        report.validation = report.certificate.as_ref().map(|c| store.validate(c, Purpose::Signing, report.time));
        report
    }

    /// The streams of one array of the document security store (Table 261),
    /// decoded. References that lead nowhere are skipped.
    pub(crate) fn dss_streams(&self, dss: &Dictionary, key: &str) -> Result<Vec<(ObjectId, Vec<u8>)>> {
        self.unread_streams(dss, key, &mut BTreeSet::new())
    }

    /// The same without the streams in `read`, to which it adds the others.
    fn unread_streams(
        &self,
        dss: &Dictionary,
        key: &str,
        read: &mut BTreeSet<ObjectId>,
    ) -> Result<Vec<(ObjectId, Vec<u8>)>> {
        let list = dss.get(key).map(|o| self.file().resolve(o)).transpose()?;
        let mut out = Vec::new();
        for id in list.as_ref().and_then(Object::as_array).unwrap_or_default().iter().filter_map(Object::as_reference) {
            if !read.insert(id) {
                continue;
            }
            if let Ok(Some(IndirectBody::Stream(stream))) = self.file().get(id)
                && let Ok(data) = self.stream_data(&stream)
            {
                out.push((id, data));
            }
        }
        Ok(out)
    }

    /// Adds the validation data of the document to `store`. Data that cannot
    /// be read is of no use and does no harm.
    fn add_document_data(&self, store: &mut Store) {
        let Ok(Some(dss)) = self.resolved_dictionary(self.catalog(), "DSS") else { return };
        let mut read = BTreeSet::new();
        let mut add = |dict: &Dictionary, [certificates, responses, lists]: [&str; 3]| {
            let mut streams = |key| {
                let streams = self.unread_streams(dict, key, &mut read).unwrap_or_default();
                streams.into_iter().map(|(_, data)| data)
            };
            store.certificates.extend(streams(certificates).filter_map(|d| Certificate::from_der(&d).ok()));
            store.responses.extend(streams(responses).filter_map(|d| OcspResponse::from_der(&d).ok()));
            store.lists.extend(streams(lists).filter_map(|d| RevocationList::from_der(&d).ok()));
        };
        add(&dss, ["Certs", "OCSPs", "CRLs"]);
        // The arrays shall have all data of the records, but may not.
        for (_, record) in self.records(&dss) {
            add(&record, ["Cert", "OCSP", "CRL"]);
        }
    }

    /// The records of the document security store for single signatures.
    fn records(&self, dss: &Dictionary) -> Vec<(Name, Dictionary)> {
        let records = self.resolved_dictionary(dss, "VRI").ok().flatten().unwrap_or_default();
        let read = |(key, value): (&Name, &Object)| {
            Some((key.clone(), self.file().resolve(value).ok()?.as_dictionary()?.clone()))
        };
        records.iter().filter_map(read).collect()
    }

    /// The time-stamp in a record.
    fn record_token(&self, record: &Dictionary) -> Option<Token> {
        let id = record.get_reference("TS")?;
        let Ok(Some(IndirectBody::Stream(stream))) = self.file().get(id) else { return None };
        Token::from_der(&self.stream_data(&stream).ok()?).ok()
    }

    /// What the document security store says about when the validation data
    /// of the signatures was collected (12.8.4.3).
    pub fn validation_records(&self) -> Result<Vec<ValidationRecord>> {
        let Some(dss) = self.resolved_dictionary(self.catalog(), "DSS")? else { return Ok(Vec::new()) };
        let signatures = self.signatures()?;
        let read = |(key, record): (Name, Dictionary)| {
            let signature = signatures.iter().find(|s| key == s.record_key().as_str());
            let token = self.record_token(&record).filter(|token| {
                signature.is_some_and(|s| token.covers(&token.hash().digest(&s.value())))
                    && token.verify_signature().is_ok()
            });
            ValidationRecord {
                field: signature.map(|s| s.field.clone()),
                created: self.date(&record, "TU").ok().flatten(),
                stamped: token.map(|t| t.time()),
            }
        };
        Ok(self.records(&dss).into_iter().map(read).collect())
    }

    /// All validation data for the signature of `report`.
    pub(crate) fn store_for(&self, report: &SignatureReport, store: &Store) -> Store {
        let mut store = store.clone();
        self.add_document_data(&mut store);
        add_signature_data(&mut store, &report.signature);
        store
    }

    /// Diagnostics of signature fields and dictionaries.
    pub(crate) fn check_signatures(&self, push: &mut impl FnMut(&'static str, String)) {
        let signatures = match self.signatures() {
            Ok(signatures) => signatures,
            Err(e) => return push(e.kind.clause(), e.to_string()),
        };
        let fields = self.form_fields().unwrap_or_default();
        let form = crate::fields::form(self.file(), self.catalog()).ok().flatten().unwrap_or_default();
        if !signatures.is_empty() && form.get_integer("SigFlags").unwrap_or(0) & 3 != 3 {
            push("12.7.3", "SigFlags of a signed document shall have the bits SignaturesExist and AppendOnly".into());
        }
        for s in &signatures {
            let mut report = |clause, message: &str| push(clause, format!("signature field {}: {message}", s.field));
            if let Err(e) = &s.range {
                report("12.8.1", &e.message);
            }
            if !s.dict.contains_key("Filter") {
                report("12.8.1", "Filter is required (Table 255)");
            }
            let is_same = |f: &&FormField| f.name == s.field && f.is_signature();
            let id = fields.iter().find(is_same).and_then(|f| f.value.as_ref()?.as_reference());
            let stored = id.and_then(|id| self.file().get_stored(id).ok().flatten());
            let stored = stored.as_ref().and_then(IndirectBody::dictionary).unwrap_or(&s.dict);
            let indirect = |(_, v): (_, &Object)| contains_reference(v, false);
            if stored.iter().any(indirect) {
                report("12.8.1", "all values of the signature dictionary shall be direct objects (Table 255)");
            }
            if s.format != "adbe.x509.rsa_sha1" && s.dict.contains_key("Cert") {
                report("12.8.1", "Cert shall not be used with this SubFilter (Table 255)");
            }
            for key in ["Reference", "Changes", "Prop_AuthTime", "Prop_AuthType"] {
                if s.kind == SignatureKind::DocumentTimeStamp && s.dict.contains_key(key) {
                    report("12.8.5", &format!("a document time-stamp shall not have the entry {key} (Table 255)"));
                }
            }
            if s.dict.contains_key("Changes") && s.changes.is_none() {
                report("12.8.1", "Changes shall be an array of three integers (Table 255)");
            }
            if s.dict.contains_key("Prop_AuthType") && s.authentication.is_none() {
                report("12.8.1", "Prop_AuthType shall be PIN, Password or Fingerprint (Table 255)");
            }
            if s.dict.contains_key("Prop_AuthTime") && s.authentication_age.is_none_or(|n| n < 0) {
                report("12.8.1", "Prop_AuthTime shall be a number of seconds (Table 255)");
            }
            if s.dict.get("Prop_Build").is_some_and(|o| o.as_dictionary().is_none()) {
                report("12.8.1", "Prop_Build shall be a dictionary (Table 255)");
            }
        }
        if signatures.iter().filter(|s| s.kind == SignatureKind::Certification).count() > 1 {
            push("12.8.1", "a document shall have at most one certification signature".into());
        }
        self.check_seed_values(&signatures, push);
        self.check_records(push);
    }

    /// Checks locks and seed values, and whether signatures follow them.
    fn check_seed_values(&self, signatures: &[SignatureInfo], push: &mut impl FnMut(&'static str, String)) {
        let fields = self.form_fields().unwrap_or_default();
        for field in fields.iter().filter(|f| f.is_signature()) {
            let mut report = |message: String| push("12.7.5.5", format!("signature field {}: {message}", field.name));
            for key in ["Lock", "SV"] {
                if field.dict.get(key).is_some_and(|o| !matches!(o, Object::Reference(_) | Object::Null)) {
                    report(format!("{key} shall be an indirect reference (Table 235)"));
                }
            }
            let methods = self.resolved_dictionary(&field.dict, "SV").ok().flatten().unwrap_or_default();
            let methods = methods.get("DigestMethod").and_then(|o| self.file().resolve(o).ok());
            let methods = methods.as_ref().and_then(Object::as_array).unwrap_or_default();
            if methods.iter().any(|o| matches!(o, Object::String(_))) {
                report("DigestMethod shall be an array of names (Table 237)".into());
            }
            let mut problems = Vec::new();
            let seeds = match self.seeds_of(field, &mut problems) {
                Ok(seeds) => seeds,
                Err(e) => {
                    report(e.message);
                    continue;
                }
            };
            problems.into_iter().for_each(&mut report);
            let signature = signatures.iter().find(|s| s.field == field.name);
            if let (Some(seeds), Some(signature)) = (seeds, signature) {
                for violation in self.seed_violations(&seeds, signature) {
                    report(format!("the signature does not follow the seed values: {violation} (Table 237)"));
                }
            }
        }
    }

    /// The required seed values that a signature does not follow.
    fn seed_violations(&self, seeds: &SeedValues, signature: &SignatureInfo) -> Vec<String> {
        let Ok(data) = SignedData::from_der(&signature.contents) else { return Vec::new() };
        let Some(signer) = data.signers().first() else { return Vec::new() };
        let Some(certificate) = signer.certificate(data.certificates()) else { return Vec::new() };
        let hash = match signer.algorithm() {
            SignatureAlgorithm::RsaPkcs1(hash) | SignatureAlgorithm::RsaPss(hash, ..) => Some(hash),
            _ => None,
        };
        let handler = signature.dict.get_name("Filter").and_then(|n| n.as_str()).unwrap_or_default();
        let attestation = self.legal_attestation().ok().flatten().and_then(|legal| legal.attestation);
        let (policy, commitment) = (signer.policy(), signer.commitment());
        let allowed = [signature.certifies, signature.lock.as_ref().and_then(|lock| lock.allowed)];
        seeds.violations(&Facts {
            handler,
            format: &signature.format,
            hash,
            reason: signature.reason.as_deref(),
            certifies: signature.certifies,
            time_stamp: !signer.time_stamps().is_empty(),
            attestation: attestation.as_deref(),
            revocation_data: signer.has_revocation_data(),
            locks_document: allowed.contains(&Some(AllowedChanges::None)),
            appearance: None,
            certificate,
            chain: data.certificates(),
            policy: policy.as_ref(),
            commitment: commitment.as_deref(),
        })
    }

    /// Checks the records of single signatures (Table 262).
    fn check_records(&self, push: &mut impl FnMut(&'static str, String)) {
        let Ok(Some(dss)) = self.resolved_dictionary(self.catalog(), "DSS") else { return };
        for (key, record) in self.records(&dss) {
            let name = String::from_utf8_lossy(key.as_bytes()).into_owned();
            let mut report = |message: &str| push("12.8.4.3", format!("VRI {name}: {message}"));
            if name.len() != 40 || !name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')) {
                report("the key shall be an SHA-1 digest in uppercase hexadecimal digits (Table 261)");
            }
            if record.contains_key("TU") && !matches!(self.date(&record, "TU"), Ok(Some(_))) {
                report("TU shall be a date (Table 262)");
            }
            if record.contains_key("TS") && self.record_token(&record).is_none() {
                report("TS shall be a stream with a time-stamp (Table 262)");
            }
        }
    }
}

/// Whether a value contains references, except for `Data` of a signature
/// reference dictionary, which is one (Table 256).
fn contains_reference(value: &Object, data: bool) -> bool {
    match value {
        Object::Reference(_) => !data,
        Object::Array(items) => items.iter().any(|o| contains_reference(o, false)),
        Object::Dictionary(d) => d.iter().any(|(k, v)| contains_reference(v, *k == "Data")),
        _ => false,
    }
}

/// The three numbers of `Changes` (Table 255).
fn changes_of(object: &Object) -> Option<[i64; 3]> {
    match object.as_array()? {
        [a, b, c] => {
            let numbers = [a.as_integer()?, b.as_integer()?, c.as_integer()?];
            numbers.iter().all(|n| *n >= 0).then_some(numbers)
        }
        _ => None,
    }
}

impl SignatureInfo {
    /// The key of the signature in the document security store: a digest
    /// that includes the padding (Table 261 note a).
    pub(crate) fn record_key(&self) -> String {
        Hash::Sha1.digest(&self.contents).iter().map(|b| format!("{b:02X}")).collect()
    }

    /// The signature value without certificates and attributes; empty if
    /// the signature cannot be read.
    pub(crate) fn value(&self) -> Vec<u8> {
        if self.format == "adbe.x509.rsa_sha1" {
            return cms::octet_string(&self.contents).unwrap_or_default();
        }
        let data = SignedData::from_der(&self.contents).ok();
        data.and_then(|d| d.signers().first().map(|s| s.value().to_vec())).unwrap_or_default()
    }

    /// The certificates in the signature.
    #[must_use]
    pub fn certificates(&self) -> Vec<Certificate> {
        if self.format == "adbe.x509.rsa_sha1" {
            let strings = match self.dict.get("Cert") {
                Some(Object::Array(items)) => items.as_slice(),
                Some(single) => std::slice::from_ref(single),
                None => &[],
            };
            let read = |o: &Object| match o {
                Object::String(s) => Certificate::from_der(s.as_bytes()).ok(),
                _ => None,
            };
            return strings.iter().filter_map(read).collect();
        }
        SignedData::from_der(&self.contents).map(|d| d.certificates().to_vec()).unwrap_or_default()
    }
}

/// Adds the certificates and revocation data in a signature and its
/// time-stamps.
fn add_signature_data(store: &mut Store, signature: &SignatureInfo) {
    let mut add = |data: &SignedData| {
        store.certificates.extend_from_slice(data.certificates());
        store.lists.extend(data.lists());
        store.responses.extend(data.responses());
    };
    let Ok(data) = SignedData::from_der(&signature.contents) else {
        store.certificates.extend(signature.certificates());
        return;
    };
    add(&data);
    for token in data.signers().iter().flat_map(cms::SignerInfo::time_stamps) {
        if let Ok(token) = SignedData::from_der(token) {
            add(&token);
        }
    }
}

impl SignatureInfo {
    /// The claimed time of signing in UTC.
    #[must_use]
    pub fn claimed_time_utc(&self) -> Option<Time> {
        let date = self.claimed_time?;
        let [month, day, hour, minute, second] =
            [date.month, date.day, date.hour, date.minute, date.second].map(u32::from);
        let local = Time::from_utc([u32::from(date.year), month, day, hour, minute, second])?;
        let offset = match date.offset {
            UtOffset::Unspecified | UtOffset::Utc => 0,
            UtOffset::Offset { positive, hours, minutes } => {
                let seconds = i64::from(hours) * 3600 + i64::from(minutes) * 60;
                if positive { seconds } else { -seconds }
            }
        };
        Some(Time(local.0 - offset))
    }
}
