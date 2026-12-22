//! X.509 certificates (RFC 5280).

use crate::der::{self, Reader, Value};
use crate::names::{GeneralName, NameConstraints, Point, named_bits, relative_names, same_name};
use crate::{Error, PublicKey, Result, SignatureAlgorithm, Time, oid, pem};
use std::collections::BTreeSet;
use telchar_crypto::Hash;

/// The permitted uses of a key (RFC 5280 4.2.1.3) that matter here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyUsage(u16);

impl KeyUsage {
    fn has(self, bit: u32) -> bool {
        self.0 & (0x8000 >> bit) != 0
    }

    /// Signatures other than those on certificates and CRLs.
    #[must_use]
    pub fn digital_signature(self) -> bool {
        self.has(0)
    }

    /// Content commitment, formerly called non-repudiation.
    #[must_use]
    pub fn content_commitment(self) -> bool {
        self.has(1)
    }

    /// Encryption of keys.
    #[must_use]
    pub fn key_encipherment(self) -> bool {
        self.has(2)
    }

    /// Agreement on keys.
    #[must_use]
    pub fn key_agreement(self) -> bool {
        self.has(4)
    }

    /// The nine uses in the order of RFC 5280, as ISO 32000-2 Table 238
    /// lists them.
    #[must_use]
    pub fn all(self) -> [bool; 9] {
        std::array::from_fn(|bit| self.has(bit as u32))
    }

    /// Signatures on certificates.
    #[must_use]
    pub fn certificate_sign(self) -> bool {
        self.has(5)
    }

    /// Signatures on certificate revocation lists.
    #[must_use]
    pub fn crl_sign(self) -> bool {
        self.has(6)
    }
}

/// A certificate.
#[derive(Debug, Clone)]
pub struct Certificate {
    der: Vec<u8>,
    signed: Vec<u8>,
    signature: Vec<u8>,
    algorithm: Result<SignatureAlgorithm>,
    serial: Vec<u8>,
    issuer: Vec<u8>,
    subject: Vec<u8>,
    not_before: Time,
    not_after: Time,
    key_info: Vec<u8>,
    key_bits: Vec<u8>,
    public_key: Result<PublicKey>,
    pub(crate) extensions: Extensions,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Extensions {
    /// `pathLenConstraint` of a certification authority.
    pub(crate) authority: Option<Option<u64>>,
    pub(crate) key_usage: Option<KeyUsage>,
    pub(crate) purposes: Option<Vec<String>>,
    pub(crate) purposes_critical: bool,
    subject_key: Option<Vec<u8>>,
    authority_key: Option<Vec<u8>>,
    ocsp: Vec<String>,
    issuers: Vec<String>,
    pub(crate) points: Vec<Point>,
    crl_urls: Vec<String>,
    delta_urls: Vec<String>,
    alternative: Vec<GeneralName>,
    pub(crate) name_constraints: Option<NameConstraints>,
    /// `None` without the extension.
    pub(crate) policies: Option<Vec<String>>,
    /// Policies of the issuer and what the subject calls them.
    pub(crate) policy_mappings: Vec<(String, String)>,
    /// Certificates that may follow until policies are required, must not be
    /// mapped, and "any policy" has no meaning.
    pub(crate) explicit_policy: Option<u64>,
    pub(crate) inhibit_mapping: Option<u64>,
    pub(crate) inhibit_any: Option<u64>,
    /// Critical extensions that are not processed.
    pub(crate) unknown: Vec<String>,
}

impl PartialEq for Certificate {
    fn eq(&self, other: &Self) -> bool {
        self.der == other.der
    }
}

impl Eq for Certificate {}

/// The uniformResourceIdentifier entries of GeneralNames.
pub(crate) fn uris(names: Reader<'_>) -> Result<Vec<String>> {
    let values = names.values()?;
    let uris = values.iter().filter(|v| v.tag == der::implicit(6));
    Ok(uris.map(|v| String::from_utf8_lossy(v.content).into_owned()).collect())
}

impl Extensions {
    fn parse(list: Reader<'_>) -> Result<Self> {
        let mut out = Self::default();
        let mut seen = BTreeSet::new();
        for value in list.values()? {
            let (name, critical, content) = extension(&value)?;
            if !seen.insert(name.clone()) {
                return Err(Error::Malformed(format!("extension {name} occurs twice")));
            }
            let inner = der::single(content)?;
            match name.as_str() {
                oid::BASIC_CONSTRAINTS => {
                    let mut reader = inner.reader();
                    if reader.optional(der::BOOLEAN)?.map(|v| v.boolean()).transpose()? == Some(true) {
                        out.authority = Some(if reader.is_empty() { None } else { Some(reader.small()?) });
                    }
                }
                oid::KEY_USAGE => {
                    out.key_usage = Some(KeyUsage(named_bits(inner.content)?));
                }
                oid::EXTENDED_KEY_USAGE => {
                    out.purposes = Some(inner.reader().values()?.iter().map(Value::oid).collect::<Result<_>>()?);
                    out.purposes_critical = critical;
                }
                oid::SUBJECT_KEY_ID => out.subject_key = Some(inner.content.to_vec()),
                oid::AUTHORITY_KEY_ID => {
                    out.authority_key = inner.reader().optional(der::implicit(0))?.map(|v| v.content.to_vec());
                }
                oid::AUTHORITY_INFO_ACCESS => {
                    for access in inner.reader().values()? {
                        let mut reader = access.reader();
                        let method = reader.oid()?;
                        let found = uris(Reader::new(reader.rest()))?;
                        match method.as_str() {
                            oid::OCSP => out.ocsp.extend(found),
                            oid::CA_ISSUERS => out.issuers.extend(found),
                            _ => {}
                        }
                    }
                }
                oid::CRL_DISTRIBUTION_POINTS | oid::FRESHEST_CRL => {
                    let points: Vec<Point> =
                        inner.reader().values()?.iter().map(Point::parse).collect::<Result<_>>()?;
                    let urls = points.iter().flat_map(Point::urls).cloned().collect();
                    if name == oid::FRESHEST_CRL {
                        out.delta_urls = urls;
                    } else {
                        (out.crl_urls, out.points) = (urls, points);
                    }
                }
                oid::SUBJECT_ALT_NAME => out.alternative = GeneralName::parse_all(inner.reader())?,
                oid::NAME_CONSTRAINTS => match NameConstraints::parse(inner.reader()) {
                    Ok(constraints) => out.name_constraints = Some(constraints),
                    // Shall be critical (RFC 5280 4.2.1.10).
                    Err(_) => out.unknown.push(name),
                },
                oid::CERTIFICATE_POLICIES => {
                    let policies = inner.reader().values()?;
                    out.policies = Some(policies.iter().map(|p| p.reader().oid()).collect::<Result<_>>()?);
                }
                oid::POLICY_MAPPINGS => {
                    for pair in inner.reader().values()? {
                        let mut reader = pair.reader();
                        out.policy_mappings.push((reader.oid()?, reader.oid()?));
                    }
                }
                oid::POLICY_CONSTRAINTS => {
                    for value in inner.reader().values()? {
                        let number = der::encode(der::INTEGER, &[value.content]);
                        let number = Some(Reader::new(&number).small()?);
                        match value.tag {
                            0x80 => out.explicit_policy = number,
                            0x81 => out.inhibit_mapping = number,
                            _ => return Err(Error::Malformed("invalid policy constraints".into())),
                        }
                    }
                }
                oid::INHIBIT_ANY_POLICY => out.inhibit_any = Some(Reader::new(inner.encoded).small()?),
                oid::QC_STATEMENTS => {}
                _ if critical => out.unknown.push(name),
                _ => {}
            }
        }
        Ok(out)
    }
}

/// Identifier, criticality and content of an Extension.
pub(crate) fn extension<'a>(value: &Value<'a>) -> Result<(String, bool, &'a [u8])> {
    let mut reader = value.reader();
    let name = reader.oid()?;
    let critical = reader.optional(der::BOOLEAN)?.map(|v| v.boolean()).transpose()?.unwrap_or(false);
    Ok((name, critical, reader.octets()?))
}

impl Certificate {
    /// Reads a certificate in DER.
    pub fn from_der(bytes: &[u8]) -> Result<Self> {
        let certificate = der::single(bytes)?;
        if certificate.tag != der::SEQUENCE {
            return Err(Error::Malformed("not a certificate".into()));
        }
        let mut reader = certificate.reader();
        let signed = reader.expect(der::SEQUENCE)?;
        let algorithm = reader.expect(der::SEQUENCE)?;
        let signature = reader.next()?.bit_string()?;
        let mut fields = signed.reader();
        fields.optional(der::context(0))?;
        let serial = fields.integer()?;
        if fields.expect(der::SEQUENCE)?.encoded != algorithm.encoded {
            return Err(Error::Malformed("the certificate names two signature algorithms".into()));
        }
        let issuer = fields.expect(der::SEQUENCE)?.encoded;
        let mut validity = fields.sequence()?;
        let (not_before, not_after) = (Time::parse(&validity.next()?)?, Time::parse(&validity.next()?)?);
        let subject = fields.expect(der::SEQUENCE)?.encoded;
        let key = fields.expect(der::SEQUENCE)?;
        let mut key_reader = key.reader();
        key_reader.next()?;
        let key_bits = key_reader.next()?.bit_string()?;
        fields.optional(der::implicit(1))?;
        fields.optional(der::implicit(2))?;
        let extensions = match fields.optional(der::context(3))? {
            Some(value) => Extensions::parse(value.reader().sequence()?)?,
            None => Extensions::default(),
        };
        Ok(Self {
            der: bytes.to_vec(),
            signed: signed.encoded.to_vec(),
            signature: signature.to_vec(),
            algorithm: SignatureAlgorithm::parse(&algorithm, None),
            serial: serial.to_vec(),
            issuer: issuer.to_vec(),
            subject: subject.to_vec(),
            not_before,
            not_after,
            key_info: key.encoded.to_vec(),
            key_bits: key_bits.to_vec(),
            public_key: PublicKey::parse(&key),
            extensions,
        })
    }

    /// Reads all certificates of a PEM text.
    pub fn from_pem(text: &str) -> Result<Vec<Self>> {
        let blocks = pem::decode(text)?;
        blocks.iter().filter(|(label, _)| label == "CERTIFICATE").map(|(_, der)| Self::from_der(der)).collect()
    }

    /// The encoded certificate.
    #[must_use]
    pub fn der(&self) -> &[u8] {
        &self.der
    }

    /// The serial number, a big-endian number.
    #[must_use]
    pub fn serial(&self) -> &[u8] {
        &self.serial
    }

    /// The encoded name of the subject.
    #[must_use]
    pub fn subject(&self) -> &[u8] {
        &self.subject
    }

    /// The encoded name of the issuer.
    #[must_use]
    pub fn issuer(&self) -> &[u8] {
        &self.issuer
    }

    /// The subject for display, such as `CN=Example, O=Company, C=DE`.
    #[must_use]
    pub fn subject_name(&self) -> String {
        display_name(&self.subject)
    }

    /// The issuer for display.
    #[must_use]
    pub fn issuer_name(&self) -> String {
        display_name(&self.issuer)
    }

    /// The common name of the subject, or the whole name if it has none.
    #[must_use]
    pub fn common_name(&self) -> String {
        let attributes = name_attributes(&self.subject).unwrap_or_default();
        let common = attributes.into_iter().rev().find(|(name, _)| name == "2.5.4.3");
        common.map_or_else(|| self.subject_name(), |(_, value)| value)
    }

    /// Start and end of the validity period.
    #[must_use]
    pub fn validity(&self) -> (Time, Time) {
        (self.not_before, self.not_after)
    }

    /// The public key; an error if its algorithm is not supported.
    pub fn public_key(&self) -> Result<&PublicKey> {
        self.public_key.as_ref().map_err(Clone::clone)
    }

    /// The encoded SubjectPublicKeyInfo.
    #[must_use]
    pub fn public_key_info(&self) -> &[u8] {
        &self.key_info
    }

    /// The bits of the public key, which OCSP identifies issuers by.
    pub(crate) fn public_key_bits(&self) -> &[u8] {
        &self.key_bits
    }

    /// The algorithm of the signature on this certificate.
    pub fn signature_algorithm(&self) -> Result<SignatureAlgorithm> {
        self.algorithm.clone()
    }

    /// Whether the certificate belongs to a certification authority.
    #[must_use]
    pub fn is_authority(&self) -> bool {
        self.extensions.authority.is_some()
    }

    /// The key usage extension.
    #[must_use]
    pub fn key_usage(&self) -> Option<KeyUsage> {
        self.extensions.key_usage
    }

    /// The subject key identifier.
    #[must_use]
    pub fn subject_key_id(&self) -> Option<&[u8]> {
        self.extensions.subject_key.as_deref()
    }

    /// Addresses where OCSP requests can be sent.
    #[must_use]
    pub fn ocsp_urls(&self) -> &[String] {
        &self.extensions.ocsp
    }

    /// Addresses of certificate revocation lists.
    #[must_use]
    pub fn crl_urls(&self) -> &[String] {
        &self.extensions.crl_urls
    }

    /// Addresses of delta revocation lists, which contain the changes since
    /// a complete list.
    #[must_use]
    pub fn delta_crl_urls(&self) -> &[String] {
        &self.extensions.delta_urls
    }

    /// The identifiers of the policies that the certificate was issued under.
    #[must_use]
    pub fn policies(&self) -> &[String] {
        self.extensions.policies.as_deref().unwrap_or_default()
    }

    /// The attributes of the subject's name: object identifier of the type,
    /// and value.
    #[must_use]
    pub fn subject_attributes(&self) -> Vec<(String, String)> {
        name_attributes(&self.subject).unwrap_or_default()
    }

    /// All names that name constraints apply to (RFC 5280 4.2.1.10).
    pub(crate) fn names(&self) -> Vec<GeneralName> {
        let mut out = self.extensions.alternative.clone();
        let attributes = name_attributes(&self.subject);
        // An empty address is outside of all constraints.
        let unreadable = attributes.is_err().then(|| GeneralName::Email(String::new()));
        let attributes = attributes.unwrap_or_default();
        if !out.iter().any(|name| matches!(name, GeneralName::Email(_))) {
            let old = attributes.iter().filter(|(name, _)| name == "1.2.840.113549.1.9.1");
            out.extend(old.map(|(_, address)| GeneralName::Email(address.clone())).chain(unreadable));
        }
        if !der::open(&self.subject).is_ok_and(|names| names.is_empty()) {
            out.push(GeneralName::Directory(self.subject.clone()));
        }
        out
    }

    /// Addresses of certificates of the issuer.
    #[must_use]
    pub fn issuer_urls(&self) -> &[String] {
        &self.extensions.issuers
    }

    /// Whether subject and issuer have the same name.
    #[must_use]
    pub fn is_self_issued(&self) -> bool {
        same_name(&self.subject, &self.issuer)
    }

    /// Whether names and key identifiers allow `issuer` to have issued this
    /// certificate.
    #[must_use]
    pub fn may_be_issued_by(&self, issuer: &Self) -> bool {
        let keys = self.extensions.authority_key.as_deref().zip(issuer.subject_key_id());
        same_name(&self.issuer, &issuer.subject) && keys.is_none_or(|(a, b)| a == b)
    }

    /// Checks the signature on this certificate with the key of `issuer`.
    #[must_use]
    pub fn is_signed_by(&self, issuer: &Self) -> bool {
        match (&self.algorithm, &issuer.public_key) {
            (Ok(algorithm), Ok(key)) => key.verify(*algorithm, &self.signed, &self.signature),
            _ => false,
        }
    }

    /// The digest of the encoded certificate.
    #[must_use]
    pub fn digest(&self, hash: Hash) -> Vec<u8> {
        hash.digest(&self.der)
    }
}

/// The attributes of a Name in their order: type and value.
fn name_attributes(name: &[u8]) -> Result<Vec<(String, String)>> {
    Ok(relative_names(name)?.into_iter().flatten().collect())
}

fn display_name(name: &[u8]) -> String {
    let attributes = name_attributes(name).unwrap_or_default();
    let part = |(name, value): &(String, String)| {
        let short = match name.as_str() {
            "2.5.4.3" => "CN",
            "2.5.4.4" => "SN",
            "2.5.4.42" => "GN",
            "2.5.4.5" => "serialNumber",
            "2.5.4.6" => "C",
            "2.5.4.7" => "L",
            "2.5.4.8" => "ST",
            "2.5.4.10" => "O",
            "2.5.4.11" => "OU",
            "2.5.4.97" => "organizationIdentifier",
            "1.2.840.113549.1.9.1" => "E",
            other => other,
        };
        // RFC 4514 2.4
        let escaped: String = value
            .chars()
            .flat_map(|c| if ",+\"\\<>;=".contains(c) { vec!['\\', c] } else { vec![c] })
            .filter(|c| !c.is_control())
            .collect();
        format!("{short}={escaped}")
    };
    attributes.iter().rev().map(part).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/../../tests/fixtures/pki/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    pub(crate) fn certificate(name: &str) -> Certificate {
        Certificate::from_pem(&String::from_utf8(fixture(&format!("{name}.pem"))).unwrap()).unwrap().remove(0)
    }

    #[test]
    fn fields() {
        let cert = certificate("p256");
        assert_eq!(cert.subject_name(), "CN=Signer p256, O=Telchar Test, C=DE");
        assert_eq!(cert.common_name(), "Signer p256");
        assert_eq!(cert.issuer_name(), "CN=Telchar Test CA, O=Telchar Test, C=DE");
        assert_eq!(cert.validity().0.to_string(), "2020-01-01 00:00:00 UTC");
        assert_eq!(cert.validity().1.to_string(), "2120-01-01 00:00:00 UTC");
        assert_eq!(cert.ocsp_urls(), ["http://ocsp.invalid/"]);
        assert_eq!(cert.crl_urls(), ["http://crl.invalid/ca.crl"]);
        assert_eq!(cert.public_key().unwrap().describe(), "P-256");
        let usage = cert.key_usage().unwrap();
        assert!(usage.digital_signature() && usage.content_commitment());
        assert!(!usage.certificate_sign() && !usage.crl_sign());
        assert!(!cert.is_authority() && !cert.is_self_issued());
        let ca = certificate("ca");
        assert_eq!(ca.extensions.authority, Some(Some(0)));
        assert!(ca.key_usage().unwrap().certificate_sign());
        assert_eq!(certificate("critical").extensions.unknown, ["1.2.3.4"]);
        assert_eq!(certificate("tsa").extensions.purposes.unwrap(), [oid::TIME_STAMPING]);
    }

    #[test]
    fn signatures() {
        let (root, ca) = (certificate("root"), certificate("ca"));
        assert!(root.is_signed_by(&root) && ca.is_signed_by(&root));
        for name in ["rsa", "p256", "p384", "p521", "bp256", "bp384", "bp512", "ed25519", "ed448"] {
            let cert = certificate(name);
            assert!(cert.may_be_issued_by(&ca) && cert.is_signed_by(&ca), "{name}");
            assert!(!cert.may_be_issued_by(&root) && !cert.is_signed_by(&root), "{name}");
        }
        let pss = certificate("self-pss");
        assert!(pss.is_signed_by(&pss));
        assert!(matches!(pss.signature_algorithm(), Ok(SignatureAlgorithm::RsaPss(Hash::Sha256, 32))));
        // A changed certificate.
        let mut bytes = ca.der().to_vec();
        let at = bytes.windows(7).position(|w| w == b"Telchar").unwrap();
        bytes[at] = b't';
        let changed = Certificate::from_der(&bytes).unwrap();
        assert!(changed.may_be_issued_by(&root), "names ignore case");
        assert!(!changed.is_signed_by(&root));
    }

    /// The time is not quadratic in the number of extensions.
    #[test]
    fn many_extensions() {
        let one = |i: u32| der::sequence(&[&der::oid(&format!("1.2.{i}")), &der::octets(&der::NULL)]);
        let mut list: Vec<u8> = (0..100_000).flat_map(one).collect();
        let start = std::time::Instant::now();
        assert!(Extensions::parse(Reader::new(&list)).is_ok());
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
        list.extend(one(7));
        assert!(Extensions::parse(Reader::new(&list)).is_err());
    }

    /// Constraints hold for a name that cannot be read, which other programs
    /// may read nevertheless.
    #[test]
    fn unreadable_names_are_constrained() {
        let limits = certificate("names-ca").extensions.name_constraints.unwrap();
        let mut cert = certificate("names-subject");
        cert.extensions.alternative.clear();
        assert!(!limits.allow(&cert.names()));
        // Another attribute without a value.
        let empty = der::encode(der::SET, &[&der::sequence(&[&der::oid("2.5.4.3")])]);
        cert.subject = der::sequence(&[der::single(&cert.subject).unwrap().content, &empty]);
        assert!(!limits.allow(&cert.names()));
        cert.subject = der::sequence(&[]);
        assert!(limits.allow(&cert.names()));
    }

    #[test]
    fn damaged_certificates_do_not_panic() {
        let der = certificate("rsa").der().to_vec();
        for length in 0..der.len() {
            assert!(Certificate::from_der(&der[..length]).is_err());
        }
        for i in 0..der.len() {
            let mut bad = der.clone();
            bad[i] ^= 0x15;
            if let Ok(cert) = Certificate::from_der(&bad) {
                let _ = (cert.subject_name(), cert.issuer_name());
            }
        }
    }
}
