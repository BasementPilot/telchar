//! Seed values: what the author of a form demands or suggests for the
//! signature in a field (ISO 32000-2 12.7.5.5, Tables 237 and 238).

use crate::builder::DocumentBuilder;
use crate::fields::FormField;
use crate::reader::Document;
use crate::signature::{AllowedChanges, SignatureFormat, invalid};
use telchar_file::Hash;
use telchar_file::pki::chain::{Problem, Purpose, Store};
use telchar_file::pki::cms::SignaturePolicy;
use telchar_file::pki::{Certificate, hash_name};
use telchar_syntax::{Dictionary, Error, Name, Object, PdfString, Result, decode_text_string, encode_text_string};

/// A value for a signature that has to be used, or is only recommended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seed<T> {
    /// The value, or the possible ones.
    pub value: T,
    /// Whether signing shall not take place without it (`Ff`).
    pub required: bool,
}

impl<T> Seed<T> {
    /// A value that has to be used.
    pub fn required(value: T) -> Self {
        Self { value, required: true }
    }

    /// A recommendation.
    pub fn suggested(value: T) -> Self {
        Self { value, required: false }
    }
}

/// The type of signature that belongs into a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedPurpose {
    /// An approval signature.
    Approval,
    /// A certification signature that permits these changes.
    Certification(AllowedChanges),
}

/// Whether signing locks the document against all changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockDocument {
    /// It does.
    Yes,
    /// It does not.
    No,
    /// The program decides.
    Auto,
}

/// The seed values of a signature field (Table 237).
///
/// [`Document::sign`] follows those that are required and refuses to sign if
/// it cannot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeedValues {
    /// The signature handler (`Filter`).
    pub handler: Option<Seed<String>>,
    /// The formats of the signature value (`SubFilter`), the preferred one
    /// first.
    pub formats: Option<Seed<Vec<String>>>,
    /// The hash functions for signatures with RSA (`DigestMethod`).
    pub digests: Option<Seed<Vec<Hash>>>,
    /// The seed values that a program has to know (`V`): 1 for PDF 1.5, 2
    /// for PDF 1.7, 3 for PDF 2.0.
    ///
    /// Acrobat Reader ignores signatures in fields that have this entry as an
    /// integer, which PDF 2.0 demands; leave it out of files for Acrobat.
    pub version: Option<Seed<i64>>,
    /// The properties of the certificate (`Cert`).
    pub certificate: Option<CertificateSeed>,
    /// The reasons for signing. If required and empty, the signature shall
    /// not state a reason.
    pub reasons: Option<Seed<Vec<String>>>,
    /// The type of signature (`MDP`), always required.
    pub purpose: Option<SeedPurpose>,
    /// The address of a time-stamp authority, and whether the signature shall
    /// have a time-stamp.
    pub time_stamp: Option<Seed<String>>,
    /// The possible attestations of a certification signature
    /// (`LegalAttestation`).
    pub attestations: Option<Seed<Vec<String>>>,
    /// Whether the signature contains revocation data (`AddRevInfo`).
    pub revocation_data: Option<Seed<bool>>,
    /// Whether signing locks the document (PDF 2.0).
    pub lock_document: Option<Seed<LockDocument>>,
    /// The name of the appearance (`AppearanceFilter`, PDF 2.0).
    pub appearance: Option<Seed<String>>,
}

/// The seed values for the certificate of the signer (Table 238).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CertificateSeed {
    /// The acceptable certificates.
    pub subjects: Option<Seed<Vec<Certificate>>>,
    /// The issuers, one of which the certificate shall lead to.
    pub issuers: Option<Seed<Vec<Certificate>>>,
    /// Object identifiers of certificate policies. They only count together
    /// with `issuers`.
    pub policies: Option<Seed<Vec<String>>>,
    /// Attributes of the subject's name, all of which the certificate shall
    /// have: an object identifier such as `2.5.4.10`, or a name such as `O`,
    /// and the value.
    pub names: Option<Seed<Vec<(String, String)>>>,
    /// Acceptable key usages: strings of up to nine characters `0`, `1` and
    /// `X` in the order of Table 238.
    pub key_usages: Option<Seed<Vec<String>>>,
    /// An address, see `url_type`.
    pub url: Option<Seed<String>>,
    /// The purpose of the address. The default is `Browser`: a page where
    /// the signer can obtain a certificate.
    pub url_type: Option<String>,
    /// The policy that the signature shall name (PDF 2.0).
    pub signature_policy: Option<SignaturePolicy>,
    /// What the signature may mean, as object identifiers. `None` or an
    /// empty string allow all that the signature policy defines.
    pub commitments: Option<Vec<String>>,
}

/// `Ff` bits of Table 237.
const HANDLER: i64 = 1;
const FORMATS: i64 = 1 << 1;
const VERSION: i64 = 1 << 2;
const REASONS: i64 = 1 << 3;
const ATTESTATIONS: i64 = 1 << 4;
const REVOCATION: i64 = 1 << 5;
const DIGESTS: i64 = 1 << 6;
const LOCK: i64 = 1 << 7;
const APPEARANCE: i64 = 1 << 8;

/// `Ff` bits of Table 238.
const SUBJECTS: i64 = 1;
const ISSUERS: i64 = 1 << 1;
const POLICIES: i64 = 1 << 2;
const NAMES: i64 = 1 << 3;
const KEY_USAGES: i64 = 1 << 5;
const URL: i64 = 1 << 6;

/// Names for `DigestMethod` (Table 237), except for RIPEMD160.
const HASHES: [(&str, Hash); 4] =
    [("SHA1", Hash::Sha1), ("SHA256", Hash::Sha256), ("SHA384", Hash::Sha384), ("SHA512", Hash::Sha512)];

/// The usual names of attributes (RFC 4519, RFC 4514) and their types.
const ATTRIBUTES: [(&str, &str); 22] = [
    ("CN", "2.5.4.3"),
    ("commonName", "2.5.4.3"),
    ("SN", "2.5.4.4"),
    ("surname", "2.5.4.4"),
    ("serialNumber", "2.5.4.5"),
    ("C", "2.5.4.6"),
    ("countryName", "2.5.4.6"),
    ("L", "2.5.4.7"),
    ("localityName", "2.5.4.7"),
    ("ST", "2.5.4.8"),
    ("street", "2.5.4.9"),
    ("O", "2.5.4.10"),
    ("organizationName", "2.5.4.10"),
    ("OU", "2.5.4.11"),
    ("organizationalUnitName", "2.5.4.11"),
    ("title", "2.5.4.12"),
    ("GN", "2.5.4.42"),
    ("givenName", "2.5.4.42"),
    ("DC", "0.9.2342.19200300.100.1.25"),
    ("UID", "0.9.2342.19200300.100.1.1"),
    ("E", "1.2.840.113549.1.9.1"),
    ("emailAddress", "1.2.840.113549.1.9.1"),
];

/// The type of an attribute that is given by its name or its identifier.
fn attribute_type(name: &str) -> &str {
    ATTRIBUTES.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map_or(name, |(_, id)| id)
}

fn hash_by_name(name: &Name) -> Option<Hash> {
    HASHES.iter().find(|(known, _)| name == known).map(|(_, hash)| *hash)
}

/// The name of a hash function, also if a program wrote a string, which is
/// reported elsewhere.
fn hash_name_of(_: &Document<'_>, object: &Object) -> Option<Name> {
    match object {
        Object::Name(name) => Some(name.clone()),
        Object::String(text) => Name::new(text.as_bytes().to_vec()).ok(),
        _ => None,
    }
}

fn hash_to_name(hash: Hash) -> Result<Object> {
    let found = HASHES.iter().find(|(_, known)| *known == hash);
    found.map(|(name, _)| Object::name(name)).ok_or_else(|| invalid("the hash function has no name in Table 237"))
}

fn ascii(text: &str, what: &str) -> Result<Object> {
    if !text.is_ascii() || text.chars().any(char::is_control) {
        return Err(invalid(format!("{what} shall be an ASCII string")));
    }
    Ok(PdfString::literal(text.as_bytes().to_vec()).into())
}

fn texts(values: &[String]) -> Object {
    Object::Array(values.iter().map(|v| encode_text_string(v).into()).collect())
}

/// Writes a dictionary whose entries can be required.
struct Writer {
    dict: Dictionary,
    flags: i64,
}

impl Writer {
    fn set<T>(
        &mut self,
        key: &'static str,
        flag: i64,
        seed: Option<&Seed<T>>,
        write: impl Fn(&T) -> Result<Object>,
    ) -> Result<()> {
        if let Some(seed) = seed {
            self.dict.set(key, write(&seed.value)?);
            if seed.required {
                self.flags |= flag;
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Dictionary {
        if self.flags != 0 {
            self.dict.set("Ff", self.flags);
        }
        self.dict
    }
}

impl SeedValues {
    /// The dictionary of Table 237.
    pub(crate) fn to_dictionary(&self) -> Result<Dictionary> {
        let name = |text: &String| Ok(Object::Name(Name::new(text.clone().into_bytes())?));
        let mut out = Writer { dict: Dictionary::new().with("Type", Object::name("SV")), flags: 0 };
        out.set("Filter", HANDLER, self.handler.as_ref(), name)?;
        out.set("SubFilter", FORMATS, self.formats.as_ref(), |formats| {
            if formats.is_empty() {
                return Err(invalid("the seed values list no format"));
            }
            Ok(Object::Array(formats.iter().map(name).collect::<Result<_>>()?))
        })?;
        out.set("DigestMethod", DIGESTS, self.digests.as_ref(), |hashes| {
            if hashes.is_empty() {
                return Err(invalid("the seed values list no hash function"));
            }
            Ok(Object::Array(hashes.iter().map(|h| hash_to_name(*h)).collect::<Result<_>>()?))
        })?;
        out.set("V", VERSION, self.version.as_ref(), |version| match version {
            1..=3 => Ok((*version).into()),
            _ => Err(invalid("the version of seed values shall be 1, 2 or 3 (Table 237)")),
        })?;
        if let Some(certificate) = &self.certificate {
            out.dict.set("Cert", certificate.to_dictionary()?);
        }
        out.set("Reasons", REASONS, self.reasons.as_ref(), |reasons| {
            // A period stands for no reason.
            Ok(if reasons.is_empty() { texts(&[".".to_owned()]) } else { texts(reasons) })
        })?;
        if self.reasons.as_ref().is_some_and(|r| !r.required && r.value.is_empty()) {
            return Err(invalid("only a required absence of reasons can be expressed (Table 237)"));
        }
        if let Some(purpose) = self.purpose {
            let number = match purpose {
                SeedPurpose::Approval => 0,
                SeedPurpose::Certification(allowed) => allowed as i64,
            };
            out.dict.set("MDP", Dictionary::new().with("P", number));
        }
        if let Some(seed) = &self.time_stamp {
            let url = ascii(&seed.value, "the address of a time-stamp authority")?;
            out.dict.set("TimeStamp", Dictionary::new().with("URL", url).with("Ff", i64::from(seed.required)));
        }
        out.set("LegalAttestation", ATTESTATIONS, self.attestations.as_ref(), |values| Ok(texts(values)))?;
        out.set("AddRevInfo", REVOCATION, self.revocation_data.as_ref(), |value| {
            // Table 237: true only with these formats.
            let suits = |f: &String| matches!(f.as_str(), "adbe.pkcs7.detached" | "adbe.pkcs7.sha1");
            if *value && self.formats.as_ref().is_some_and(|f| !f.value.iter().any(suits)) {
                return Err(invalid(
                    "revocation data in the signature needs the format adbe.pkcs7.detached (Table 237)",
                ));
            }
            Ok((*value).into())
        })?;
        out.set("LockDocument", LOCK, self.lock_document.as_ref(), |lock| {
            Ok(Object::name(match lock {
                LockDocument::Yes => "true",
                LockDocument::No => "false",
                LockDocument::Auto => "auto",
            }))
        })?;
        out.set("AppearanceFilter", APPEARANCE, self.appearance.as_ref(), |name| Ok(encode_text_string(name).into()))?;
        Ok(out.finish())
    }
}

impl CertificateSeed {
    fn to_dictionary(&self) -> Result<Dictionary> {
        let mut out = Writer { dict: Dictionary::new().with("Type", Object::name("SVCert")), flags: 0 };
        let certificates = |list: &Vec<Certificate>| {
            if list.is_empty() {
                return Err(invalid("the seed values list no certificate"));
            }
            Ok(Object::Array(list.iter().map(|c| PdfString::hex(c.der().to_vec()).into()).collect()))
        };
        let strings = |what: &'static str| {
            move |list: &Vec<String>| Ok(Object::Array(list.iter().map(|s| ascii(s, what)).collect::<Result<_>>()?))
        };
        out.set("Subject", SUBJECTS, self.subjects.as_ref(), certificates)?;
        out.set("Issuer", ISSUERS, self.issuers.as_ref(), certificates)?;
        if self.policies.is_some() && self.issuers.is_none() {
            return Err(invalid("seed values for certificate policies need issuers (Table 238)"));
        }
        out.set("OID", POLICIES, self.policies.as_ref(), strings("a certificate policy"))?;
        out.set("SubjectDN", NAMES, self.names.as_ref(), |names| {
            let mut dict = Dictionary::new();
            for (name, value) in names {
                if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.') {
                    return Err(invalid(format!("{name:?} is no name of an attribute (Table 238)")));
                }
                if dict.contains_key(name) {
                    return Err(invalid(format!("the attribute {name} occurs twice in the seed values")));
                }
                dict.insert(Name::new(name.clone().into_bytes())?, encode_text_string(value));
            }
            Ok(Object::Array(vec![dict.into()]))
        })?;
        out.set("KeyUsage", KEY_USAGES, self.key_usages.as_ref(), |usages| {
            if usages.iter().any(|usage| usage.len() > 9 || usage.bytes().any(|b| !matches!(b, b'0' | b'1' | b'X'))) {
                return Err(invalid("a key usage consists of up to nine characters 0, 1 and X (Table 238)"));
            }
            strings("a key usage")(usages)
        })?;
        out.set("URL", URL, self.url.as_ref(), |url| ascii(url, "the address in the seed values"))?;
        if let Some(kind) = &self.url_type {
            out.dict.set("URLType", Name::new(kind.clone().into_bytes())?);
        }
        if let Some(policy) = &self.signature_policy {
            out.dict.set("SignaturePolicyOID", ascii(&policy.id, "a signature policy")?);
            if let Some((hash, value)) = &policy.digest {
                out.dict.set("SignaturePolicyHashValue", PdfString::hex(value.clone()));
                out.dict.set("SignaturePolicyHashAlgorithm", hash_to_name(*hash)?);
            }
            if let Some(commitments) = &self.commitments {
                out.dict.set("SignaturePolicyCommitmentType", strings("a commitment type")(commitments)?);
            }
        } else if self.commitments.is_some() {
            return Err(invalid("commitment types need a signature policy (Table 238)"));
        }
        Ok(out.finish())
    }

    /// What is wrong with a certificate according to the required values.
    fn violations(&self, certificate: &Certificate, chain: &[Certificate]) -> Vec<String> {
        let mut out = Vec::new();
        let mut demand = |required: bool, kept: bool, what: &str| {
            if required && !kept {
                out.push(what.to_owned());
            }
        };
        if let Some(seed) = &self.subjects {
            demand(seed.required, seed.value.contains(certificate), "the certificate is not one of the listed ones");
        }
        if let Some(seed) = &self.issuers {
            let store = Store { trusted: seed.value.clone(), certificates: chain.to_vec(), ..Store::default() };
            let time = certificate.validity().0;
            let found = store.validate(certificate, Purpose::Signing, time);
            let kept = !found.problems.contains(&Problem::Untrusted);
            demand(seed.required, kept, "the certificate does not come from one of the listed issuers");
            if let Some(policies) = &self.policies {
                let kept = policies.value.iter().all(|policy| certificate.policies().contains(policy));
                demand(policies.required, kept, "the certificate does not have the listed certificate policies");
            }
        }
        if let Some(seed) = &self.names {
            let present = certificate.subject_attributes();
            let kept = seed.value.iter().all(|(name, value)| {
                let kind = attribute_type(name);
                present.iter().any(|(k, v)| k == kind && v.trim() == value.trim())
            });
            demand(seed.required, kept, "the name in the certificate does not have the listed attributes");
        }
        if let Some(seed) = &self.key_usages {
            let fits = |pattern: &String| {
                let usage = certificate.key_usage().map(|usage| usage.all());
                pattern.bytes().zip(0..9).all(|(wanted, i)| {
                    let set = usage.map(|usage| usage[i]);
                    match wanted {
                        b'1' => set == Some(true),
                        b'0' => set == Some(false),
                        _ => true,
                    }
                })
            };
            demand(seed.required, seed.value.iter().any(fits), "the certificate has none of the listed key usages");
        }
        // The address of the default type is for people only.
        let special = self.url_type.as_deref().is_some_and(|kind| kind != "Browser");
        if let Some(seed) = &self.url {
            demand(seed.required && special, false, "the type of the address in the seed values is not supported");
        }
        out
    }
}

/// The properties of a signature that seed values refer to.
pub(crate) struct Facts<'x> {
    pub(crate) handler: &'x str,
    pub(crate) format: &'x str,
    /// The hash function of a signature with RSA.
    pub(crate) hash: Option<Hash>,
    pub(crate) reason: Option<&'x str>,
    pub(crate) certifies: Option<AllowedChanges>,
    pub(crate) time_stamp: bool,
    pub(crate) attestation: Option<&'x str>,
    pub(crate) revocation_data: bool,
    pub(crate) locks_document: bool,
    /// `None` if it cannot be known.
    pub(crate) appearance: Option<Option<&'x str>>,
    pub(crate) certificate: &'x Certificate,
    pub(crate) chain: &'x [Certificate],
    pub(crate) policy: Option<&'x SignaturePolicy>,
    pub(crate) commitment: Option<&'x str>,
}

impl SeedValues {
    /// The first format that Telchar can write.
    pub(crate) fn preferred_format(&self) -> Option<SignatureFormat> {
        let formats = self.formats.as_ref()?.value.iter();
        formats.filter_map(|name| SignatureFormat::ALL.into_iter().find(|f| f.name() == name)).next()
    }

    /// Which required values a signature does not have.
    pub(crate) fn violations(&self, facts: &Facts<'_>) -> Vec<String> {
        let mut out = Vec::new();
        let mut demand = |required: bool, kept: bool, what: String| {
            if required && !kept {
                out.push(what);
            }
        };
        if let Some(seed) = &self.handler {
            demand(seed.required, seed.value == facts.handler, format!("the handler {} is needed", seed.value));
        }
        if let Some(seed) = &self.formats {
            let kept = seed.value.iter().any(|f| f == facts.format);
            demand(seed.required, kept, format!("the format shall be one of {}", seed.value.join(", ")));
        }
        if let (Some(seed), Some(hash)) = (&self.digests, facts.hash) {
            let names: Vec<&str> = seed.value.iter().map(|h| hash_name(*h)).collect();
            let what = match names.is_empty() {
                true => "the hash functions that the field permits are not supported".to_owned(),
                false => format!("the hash function shall be one of {}", names.join(", ")),
            };
            demand(seed.required, seed.value.contains(&hash), what);
        }
        if let Some(seed) = &self.version {
            demand(seed.required, seed.value <= 3, format!("seed values of version {} are not known", seed.value));
        }
        if let Some(seed) = &self.reasons {
            if seed.value.is_empty() {
                demand(seed.required, facts.reason.is_none(), "the signature shall not state a reason".into());
            } else {
                let kept = facts.reason.is_some_and(|reason| seed.value.iter().any(|r| r == reason));
                demand(seed.required, kept, format!("the reason shall be one of {:?}", seed.value));
            }
        }
        match (self.purpose, facts.certifies) {
            (None, _) | (Some(SeedPurpose::Approval), None) => {}
            (Some(SeedPurpose::Approval), Some(_)) => {
                demand(true, false, "the field is for an approval signature".into());
            }
            (Some(SeedPurpose::Certification(allowed)), found) => {
                let what = format!("the field is for a certification signature with P {}", allowed as i64);
                demand(true, found == Some(allowed), what);
            }
        }
        if let Some(seed) = &self.time_stamp {
            let what = format!("the signature shall have a time-stamp, for example of {}", seed.value);
            demand(seed.required, facts.time_stamp, what);
        }
        // Attestations belong to certification signatures (12.8.7).
        if let Some(seed) = &self.attestations
            && facts.certifies.is_some()
        {
            let kept = facts.attestation.is_some_and(|text| seed.value.iter().any(|a| a == text));
            demand(seed.required, kept, format!("the legal attestation shall be one of {:?}", seed.value));
        }
        if let Some(seed) = &self.revocation_data {
            let what = "the signature shall contain revocation data of its certificates".into();
            demand(seed.required && seed.value, facts.revocation_data, what);
        }
        if let Some(seed) = &self.lock_document {
            match seed.value {
                LockDocument::Yes => {
                    demand(seed.required, facts.locks_document, "signing shall lock the document".into());
                }
                LockDocument::No => {
                    demand(seed.required, !facts.locks_document, "signing shall not lock the document".into());
                }
                LockDocument::Auto => {}
            }
        }
        if let (Some(seed), Some(appearance)) = (&self.appearance, facts.appearance) {
            let what = format!("the signature shall have the appearance {:?}", seed.value);
            demand(seed.required, appearance == Some(seed.value.as_str()), what);
        }
        if let Some(seed) = &self.certificate {
            if let Some(policy) = &seed.signature_policy {
                let kept = facts.policy.is_some_and(|found| found.id == policy.id);
                demand(true, kept, format!("the signature shall name the signature policy {}", policy.id));
                let commitments = seed.commitments.as_deref().unwrap_or_default();
                let free = commitments.is_empty() || commitments.iter().any(String::is_empty);
                let kept = facts.commitment.is_none_or(|c| free || commitments.iter().any(|known| known == c));
                demand(true, kept, format!("the commitment type shall be one of {}", commitments.join(", ")));
            }
            out.extend(seed.violations(facts.certificate, facts.chain));
        }
        out
    }
}

/// Reads the entries of a seed value dictionary and reports those with
/// wrong types.
struct Reader<'x, 'a> {
    document: &'x Document<'a>,
    dict: Dictionary,
    flags: i64,
    table: &'static str,
    problems: &'x mut Vec<String>,
}

impl<'x, 'a> Reader<'x, 'a> {
    fn new(document: &'x Document<'a>, dict: Dictionary, table: &'static str, problems: &'x mut Vec<String>) -> Self {
        let mut out = Self { document, dict, flags: 0, table, problems };
        out.flags = out.value("Ff", "an integer", |_, o| o.as_integer()).unwrap_or(0);
        out
    }

    fn value<T>(&mut self, key: &str, kind: &str, read: impl Fn(&Document<'_>, &Object) -> Option<T>) -> Option<T> {
        let value = self.document.file().resolve(self.dict.get(key)?).ok()?;
        if value == Object::Null {
            return None;
        }
        let read = read(self.document, &value);
        if read.is_none() {
            self.problems.push(format!("{key} shall be {kind} ({})", self.table));
        }
        read
    }

    fn seed<T>(
        &mut self,
        key: &str,
        flag: i64,
        kind: &str,
        read: impl Fn(&Document<'_>, &Object) -> Option<T>,
    ) -> Option<Seed<T>> {
        let value = self.value(key, kind, read)?;
        Some(Seed { value, required: self.flags & flag != 0 })
    }
}

fn name(_: &Document<'_>, object: &Object) -> Option<String> {
    object.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned())
}

fn text(_: &Document<'_>, object: &Object) -> Option<String> {
    match object {
        Object::String(s) => decode_text_string(s.as_bytes()).ok().map(|t| t.text),
        _ => None,
    }
}

fn bytes(_: &Document<'_>, object: &Object) -> Option<Vec<u8>> {
    match object {
        Object::String(s) => Some(s.as_bytes().to_vec()),
        _ => None,
    }
}

fn list<T>(read: impl Fn(&Document<'_>, &Object) -> Option<T>) -> impl Fn(&Document<'_>, &Object) -> Option<Vec<T>> {
    move |document, object| {
        let items = object.as_array()?.iter();
        items.map(|item| read(document, &document.file().resolve(item).ok()?)).collect()
    }
}

fn certificate(document: &Document<'_>, object: &Object) -> Option<Certificate> {
    Certificate::from_der(&bytes(document, object)?).ok()
}

fn dictionary(_: &Document<'_>, object: &Object) -> Option<Dictionary> {
    object.as_dictionary().cloned()
}

impl SeedValues {
    pub(crate) fn read(document: &Document<'_>, dict: Dictionary, problems: &mut Vec<String>) -> Self {
        let mut r = Reader::new(document, dict, "Table 237", problems);
        let mut out = Self {
            handler: r.seed("Filter", HANDLER, "a name", name),
            formats: r.seed("SubFilter", FORMATS, "an array of names", list(name)),
            digests: r
                .seed("DigestMethod", DIGESTS, "an array of names", list(hash_name_of))
                .map(|s| Seed { value: s.value.iter().filter_map(hash_by_name).collect(), required: s.required }),
            // Some writers use real numbers.
            version: r.seed("V", VERSION, "an integer", |_, o| o.as_number().map(|v| v.ceil() as i64)),
            certificate: None,
            reasons: r.seed("Reasons", REASONS, "an array of text strings", list(text)),
            purpose: None,
            time_stamp: None,
            attestations: r.seed("LegalAttestation", ATTESTATIONS, "an array of text strings", list(text)),
            revocation_data: r.seed("AddRevInfo", REVOCATION, "a boolean", |_, o| match o {
                Object::Boolean(value) => Some(*value),
                _ => None,
            }),
            lock_document: r.seed("LockDocument", LOCK, "true, false or auto", |_, o| match o {
                Object::Name(n) if *n == "true" => Some(LockDocument::Yes),
                Object::Name(n) if *n == "false" => Some(LockDocument::No),
                Object::Name(n) if *n == "auto" => Some(LockDocument::Auto),
                _ => None,
            }),
            appearance: r.seed("AppearanceFilter", APPEARANCE, "a text string", text),
        };
        // A required absence of reasons.
        let required = r.flags & REASONS != 0;
        match &mut out.reasons {
            None if required && !r.dict.contains_key("Reasons") => out.reasons = Some(Seed::required(Vec::new())),
            Some(seed) if required && seed.value == ["."] => seed.value.clear(),
            _ => {}
        }
        if let Some(mdp) = r.value("MDP", "a dictionary", dictionary) {
            match mdp.get("P").map(Object::as_integer) {
                None => {}
                Some(Some(0)) => out.purpose = Some(SeedPurpose::Approval),
                Some(number) => match number.and_then(AllowedChanges::from_number) {
                    Some(allowed) => out.purpose = Some(SeedPurpose::Certification(allowed)),
                    None => r.problems.push("P in MDP shall be an integer from 0 to 3 (Table 237)".into()),
                },
            }
        }
        if let Some(stamp) = r.value("TimeStamp", "a dictionary", dictionary) {
            let mut inner = Reader::new(document, stamp, "Table 237", r.problems);
            let required = inner.flags & 1 != 0;
            let value = inner.value("URL", "an ASCII string", text);
            if value.is_none() {
                inner.problems.push("a time-stamp dictionary needs a URL (Table 237)".into());
            }
            out.time_stamp = Some(Seed { value: value.unwrap_or_default(), required });
        }
        if let Some(dict) = r.value("Cert", "a dictionary", dictionary) {
            out.certificate = Some(CertificateSeed::read(document, dict, r.problems));
        }
        out
    }
}

impl CertificateSeed {
    fn read(document: &Document<'_>, dict: Dictionary, problems: &mut Vec<String>) -> Self {
        let mut r = Reader::new(document, dict, "Table 238", problems);
        let certificates = "an array of DER-encoded certificates";
        let mut out = Self {
            subjects: r.seed("Subject", SUBJECTS, certificates, list(certificate)),
            issuers: r.seed("Issuer", ISSUERS, certificates, list(certificate)).filter(|s| !s.value.is_empty()),
            policies: r.seed("OID", POLICIES, "an array of strings", list(text)),
            names: r
                .seed(
                    "SubjectDN",
                    NAMES,
                    "an array of dictionaries with text strings",
                    list(|document, o| {
                        let entries = o.as_dictionary()?.iter();
                        let entry = |(key, value): (&Name, &Object)| {
                            let value = document.file().resolve(value).ok()?;
                            Some((String::from_utf8_lossy(key.as_bytes()).into_owned(), text(document, &value)?))
                        };
                        entries.map(entry).collect::<Option<Vec<_>>>()
                    }),
                )
                .map(|s| Seed { value: s.value.into_iter().flatten().collect(), required: s.required }),
            key_usages: r.seed("KeyUsage", KEY_USAGES, "an array of strings", list(text)),
            url: r.seed("URL", URL, "an ASCII string", text),
            url_type: r.value("URLType", "a name", name),
            signature_policy: None,
            commitments: None,
        };
        if let Some(id) = r.value("SignaturePolicyOID", "an ASCII string", text) {
            let value = r.value("SignaturePolicyHashValue", "a string", bytes);
            let hash = r.value("SignaturePolicyHashAlgorithm", "the name of a hash function", |_, o| {
                o.as_name().and_then(hash_by_name)
            });
            out.signature_policy = Some(SignaturePolicy { id, digest: hash.zip(value) });
            out.commitments = r.value("SignaturePolicyCommitmentType", "an array of strings", list(text));
        }
        out
    }
}

impl DocumentBuilder {
    /// States what the signature in a field shall or should be like. The
    /// field with this name was added with
    /// [`PageBuilder::add_signature_field`](crate::PageBuilder::add_signature_field).
    pub fn set_seed_values(&mut self, field: &str, seeds: &SeedValues) -> Result<&mut Self> {
        let dict = seeds.to_dictionary()?;
        let id = self.add_object(dict);
        self.set_signature_entry(field, "SV", id)?;
        Ok(self)
    }
}

impl Document<'_> {
    /// The seed values of the signature field with this fully qualified name
    /// (12.7.5.5), or `None` if it has none.
    pub fn seed_values(&self, field: &str) -> Result<Option<SeedValues>> {
        let fields = self.form_fields()?;
        let field = fields.iter().find(|f| f.name == field && f.is_signature());
        let field = field.ok_or_else(|| invalid(format!("there is no signature field {field:?}")))?;
        Ok(self.seeds_of(field, &mut Vec::new())?.filter(|s| *s != SeedValues::default()))
    }

    pub(crate) fn seeds_of(&self, field: &FormField, problems: &mut Vec<String>) -> Result<Option<SeedValues>> {
        let Some(dict) = self.resolved_dictionary(&field.dict, "SV")? else { return Ok(None) };
        if dict.contains_key("Type") && !dict.has_type("SV") {
            problems.push("the Type of a seed value dictionary shall be SV (Table 237)".into());
        }
        Ok(Some(SeedValues::read(self, dict, problems)))
    }

    /// The seed values that apply when a field is signed. Entries that
    /// cannot be understood are an error if anything is required.
    pub(crate) fn binding_seeds(&self, field: &FormField) -> Result<SeedValues> {
        let mut problems = Vec::new();
        let seeds = self.seeds_of(field, &mut problems)?.unwrap_or_default();
        match problems.first() {
            Some(problem) => Err(Error::unsupported(
                "12.7.5.5",
                format!("the field {} has seed values that cannot be followed: {problem}", field.name),
            )),
            None => Ok(seeds),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_names() {
        assert_eq!(attribute_type("cn"), "2.5.4.3");
        assert_eq!(attribute_type("O"), "2.5.4.10");
        assert_eq!(attribute_type("1.2.3"), "1.2.3");
    }

    #[test]
    fn unusable_seed_values() {
        let refused = |seeds: SeedValues| seeds.to_dictionary().unwrap_err().message;
        let base = SeedValues::default;
        let formats = |list: &[&str]| Some(Seed::required(list.iter().map(|&f| f.to_owned()).collect::<Vec<_>>()));
        assert!(refused(SeedValues { formats: formats(&[]), ..base() }).contains("no format"));
        assert!(refused(SeedValues { digests: Some(Seed::required(vec![])), ..base() }).contains("no hash"));
        assert!(refused(SeedValues { digests: Some(Seed::required(vec![Hash::Sha3_256])), ..base() }).contains("237"));
        assert!(refused(SeedValues { version: Some(Seed::required(4)), ..base() }).contains("1, 2 or 3"));
        assert!(refused(SeedValues { reasons: Some(Seed::suggested(vec![])), ..base() }).contains("absence"));
        let cades = SeedValues {
            formats: formats(&["ETSI.CAdES.detached"]),
            revocation_data: Some(Seed::required(true)),
            ..base()
        };
        assert!(refused(cades).contains("adbe.pkcs7.detached"));
        let certificate = |seed| SeedValues { certificate: Some(seed), ..base() };
        let none = CertificateSeed::default;
        let strings = |text: &str| Some(Seed::required(vec![text.to_owned()]));
        for (seed, expected) in [
            (CertificateSeed { policies: strings("1.2.3"), ..none() }, "need issuers"),
            (CertificateSeed { key_usages: strings("1X2"), ..none() }, "0, 1 and X"),
            (CertificateSeed { key_usages: strings("1111111111"), ..none() }, "0, 1 and X"),
            (CertificateSeed { commitments: Some(vec![]), ..none() }, "signature policy"),
            (CertificateSeed { url: Some(Seed::required("\u{fc}".into())), ..none() }, "ASCII"),
            (
                CertificateSeed { names: Some(Seed::required(vec![("a b".into(), "x".into())])), ..none() },
                "no name of an attribute",
            ),
        ] {
            let message = refused(certificate(seed));
            assert!(message.contains(expected), "{message} / {expected}");
        }
    }
}
