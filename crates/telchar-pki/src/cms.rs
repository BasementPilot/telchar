//! Signatures in the Cryptographic Message Syntax (RFC 5652) with the
//! attributes of CAdES (ETSI EN 319 122-1).

use crate::der::{self, Value};
use crate::names::same_name;
use crate::pkcs12::KeyStore;
use crate::revocation::{OcspResponse, RevocationList};
use crate::{Certificate, Error, PrivateKey, PublicKey, Result, SignatureAlgorithm, Time, key, oid};
use std::collections::BTreeSet;
use telchar_crypto::{Hash, Random};

/// A key that signs, with its certificate.
///
/// [`KeySigner`] uses a [`PrivateKey`]. Implement this trait for keys in
/// smart cards, hardware security modules or remote services.
pub trait Signer {
    /// The certificate of the key.
    fn certificate(&self) -> &Certificate;

    /// Further certificates to embed, usually those of the issuers.
    fn chain(&self) -> &[Certificate] {
        &[]
    }

    /// The algorithm that [`Signer::sign`] uses.
    fn algorithm(&self) -> SignatureAlgorithm;

    /// Signs `message`, which is not hashed yet. ECDSA signatures are
    /// returned as a DER sequence of r and s.
    fn sign(&mut self, message: &[u8]) -> Result<Vec<u8>>;
}

/// A signer with a private key in memory.
#[derive(Debug, Clone)]
pub struct KeySigner {
    key: PrivateKey,
    certificate: Certificate,
    chain: Vec<Certificate>,
    algorithm: SignatureAlgorithm,
    random: Random,
}

impl KeySigner {
    /// A signer; `random` supplies the salt of RSASSA-PSS and the blinding
    /// of RSA. The key must belong to the certificate.
    pub fn new(key: PrivateKey, certificate: Certificate, random: Random) -> Result<Self> {
        let public = key.public_key()?;
        if certificate.public_key()? != &public {
            return Err(Error::Key("the private key does not belong to the certificate".into()));
        }
        Ok(Self { algorithm: public.default_algorithm(), key, certificate, chain: Vec::new(), random })
    }

    /// A signer from PEM texts: the private key, and the certificates, of
    /// which the first one belongs to the key.
    pub fn from_pem(key: &str, certificates: &str, random: Random) -> Result<Self> {
        let mut certificates = Certificate::from_pem(certificates)?;
        if certificates.is_empty() {
            return Err(Error::Malformed("no certificate in the PEM text".into()));
        }
        let certificate = certificates.remove(0);
        Ok(Self::new(PrivateKey::from_pem(key)?, certificate, random)?.with_chain(certificates))
    }

    /// A signer from a PKCS #12 file, whose other certificates are embedded.
    pub fn from_pkcs12(file: &[u8], password: &str, random: Random) -> Result<Self> {
        let (key, certificate, chain) = KeyStore::from_der(file, password)?.identity()?;
        Ok(Self::new(key, certificate, random)?.with_chain(chain))
    }

    /// Adds certificates to embed.
    #[must_use]
    pub fn with_chain(mut self, chain: Vec<Certificate>) -> Self {
        self.chain = chain;
        self
    }

    /// Selects the algorithm, which the standards must allow for the key.
    pub fn with_algorithm(mut self, algorithm: SignatureAlgorithm) -> Result<Self> {
        if !self.certificate.public_key()?.allows(algorithm) {
            return Err(Error::Key(format!("{algorithm} is not allowed for this key")));
        }
        self.algorithm = algorithm;
        Ok(self)
    }
}

impl Signer for KeySigner {
    fn certificate(&self) -> &Certificate {
        &self.certificate
    }

    fn chain(&self) -> &[Certificate] {
        &self.chain
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        self.algorithm
    }

    fn sign(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        self.key.sign(self.algorithm, message, &mut self.random)
    }
}

/// `SEQUENCE { type, SET { value } }`
fn attribute(name: &str, value: &[u8]) -> Vec<u8> {
    der::sequence(&[&der::oid(name), &der::encode(der::SET, &[value])])
}

/// The identifiers of algorithms as CMS names them: RSA with PKCS #1 v1.5
/// only by the kind of key (RFC 3370 3.2).
fn encode_algorithm(algorithm: SignatureAlgorithm) -> Vec<u8> {
    match algorithm {
        SignatureAlgorithm::RsaPkcs1(_) => der::sequence(&[&der::oid(oid::RSA), &der::NULL]),
        other => other.encode(),
    }
}

/// The rules that a signature follows (ETSI EN 319 122-1 5.2.9), which makes
/// it a signature of the kind EPES.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignaturePolicy {
    /// The object identifier of the policy in dotted notation.
    pub id: String,
    /// The digest of the document that describes the policy, if known.
    pub digest: Option<(Hash, Vec<u8>)>,
}

impl SignaturePolicy {
    fn encode(&self) -> Result<Vec<u8>> {
        let digest = match &self.digest {
            Some((hash, value)) => der::sequence(&[&key::encode_hash(*hash), &der::octets(value)]),
            None => Vec::new(),
        };
        Ok(der::sequence(&[&identifier(&self.id)?, &digest]))
    }
}

/// An object identifier that comes from the application.
fn identifier(name: &str) -> Result<Vec<u8>> {
    let encoded = der::oid(name);
    if der::single(&encoded)?.oid()? != name {
        return Err(Error::Malformed(format!("{name} is no object identifier")));
    }
    Ok(encoded)
}

/// What the signer signs besides the data.
#[derive(Debug, Clone, Default)]
pub struct SignedDetails {
    /// The rules for the signature.
    pub policy: Option<SignaturePolicy>,
    /// The object identifier of what the signature means, such as approval
    /// (ETSI EN 319 122-1 5.2.3).
    pub commitment: Option<String>,
    /// Revocation lists in DER for the certificates of the signer (ISO
    /// 32000-2 12.8.3.3.2).
    pub lists: Vec<Vec<u8>>,
    /// OCSP responses in DER for the certificates of the signer.
    pub responses: Vec<Vec<u8>>,
}

impl SignedDetails {
    fn attributes(&self) -> Result<Vec<Vec<u8>>> {
        let mut out = Vec::new();
        if let Some(policy) = &self.policy {
            out.push(attribute(oid::SIGNATURE_POLICY, &policy.encode()?));
        }
        if let Some(commitment) = &self.commitment {
            out.push(attribute(oid::COMMITMENT_TYPE, &der::sequence(&[&identifier(commitment)?])));
        }
        if !self.lists.is_empty() || !self.responses.is_empty() {
            let field = |number: u8, items: &[Vec<u8>]| match items {
                [] => Vec::new(),
                items => der::encode(der::context(number), &[&der::sequence(&[&items.concat()])]),
            };
            let value = der::sequence(&[&field(0, &self.lists), &field(1, &self.responses)]);
            out.push(attribute(oid::REVOCATION_INFO_ARCHIVAL, &value));
        }
        Ok(out)
    }
}

/// A new signature. Unsigned attributes can be added until it is encoded.
#[derive(Debug, Clone)]
pub struct Signature {
    content_type: &'static str,
    content: Option<Vec<u8>>,
    certificates: Vec<Vec<u8>>,
    hash: Vec<u8>,
    /// Version, signer identifier, digest algorithm, signed attributes and
    /// signature algorithm.
    signer: Vec<u8>,
    signature: Vec<u8>,
    unsigned: Vec<Vec<u8>>,
}

impl Signature {
    /// Signs data that is not part of the signature object, given by its
    /// digest with the hash function of the signer's algorithm.
    pub fn detached(signer: &mut dyn Signer, digest: &[u8]) -> Result<Self> {
        Self::detached_with(signer, digest, &SignedDetails::default())
    }

    /// Like [`Signature::detached`], and signs more details.
    pub fn detached_with(signer: &mut dyn Signer, digest: &[u8], details: &SignedDetails) -> Result<Self> {
        Self::create(signer, oid::DATA, None, digest, details)
    }

    pub(crate) fn encapsulated(signer: &mut dyn Signer, content_type: &'static str, content: Vec<u8>) -> Result<Self> {
        let digest = signer.algorithm().hash().digest(&content);
        Self::create(signer, content_type, Some(content), &digest, &SignedDetails::default())
    }

    fn create(
        signer: &mut dyn Signer,
        content_type: &'static str,
        content: Option<Vec<u8>>,
        digest: &[u8],
        details: &SignedDetails,
    ) -> Result<Self> {
        let algorithm = signer.algorithm();
        let hash = algorithm.hash();
        let certificate = signer.certificate().clone();
        if !certificate.public_key()?.allows(algorithm) {
            return Err(Error::Key(format!("{algorithm} is not allowed for new signatures with this key")));
        }
        if digest.len() != hash.size() {
            return Err(Error::Key("the digest does not fit the hash function of the signer".into()));
        }
        // SigningCertificateV2 { certs { ESSCertIDv2 { certHash } } }, whose
        // default hash function is SHA-256 (RFC 5035 4).
        let identity = der::sequence(&[&der::octets(&certificate.digest(Hash::Sha256))]);
        let identity = der::sequence(&[&der::sequence(&[&identity])]);
        let mut attributes = details.attributes()?;
        attributes.extend([
            attribute(oid::CONTENT_TYPE, &der::oid(content_type)),
            attribute(oid::MESSAGE_DIGEST, &der::octets(digest)),
            attribute(oid::SIGNING_CERTIFICATE_V2, &identity),
        ]);
        // Signed is the SET, encoded the implicitly tagged form (RFC 5652 5.4).
        let mut attributes = der::set_of(der::SET, attributes);
        let signature = signer.sign(&attributes)?;
        if !certificate.public_key()?.verify(algorithm, &attributes, &signature) {
            return Err(Error::Key("the signer returned a signature that does not fit its certificate".into()));
        }
        attributes[0] = der::context(0);
        let identifier = der::sequence(&[certificate.issuer(), &der::encode(der::INTEGER, &[certificate.serial()])]);
        let hash = key::encode_hash(hash);
        let signer_fields =
            [&der::small(1)[..], &identifier, &hash, &attributes, &encode_algorithm(algorithm)].concat();
        let mut certificates = vec![certificate.der().to_vec()];
        for other in signer.chain() {
            if !certificates.iter().any(|c| c == other.der()) {
                certificates.push(other.der().to_vec());
            }
        }
        Ok(Self { content_type, content, certificates, hash, signer: signer_fields, signature, unsigned: Vec::new() })
    }

    /// The signature value, which signature time-stamps cover.
    #[must_use]
    pub fn value(&self) -> &[u8] {
        &self.signature
    }

    /// Adds a time-stamp token for [`Signature::value`].
    pub fn add_time_stamp(&mut self, token: &[u8]) {
        self.unsigned.push(attribute(oid::SIGNATURE_TIME_STAMP, token));
    }

    /// Adds the MAC token of ISO/TS 32004 6.5.2.
    pub fn add_mac(&mut self, token: &[u8]) {
        self.unsigned.push(attribute(oid::MAC_DATA, token));
    }

    /// The ContentInfo with the SignedData in DER.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let content = self.content.as_ref().map(|c| der::encode(der::context(0), &[&der::octets(c)]));
        let content = der::sequence(&[&der::oid(self.content_type), &content.unwrap_or_default()]);
        let unsigned =
            if self.unsigned.is_empty() { Vec::new() } else { der::set_of(der::context(1), self.unsigned.clone()) };
        let signer = der::sequence(&[&self.signer, &der::octets(&self.signature), &unsigned]);
        let version = if self.content_type == oid::DATA { 1 } else { 3 };
        let signed = der::sequence(&[
            &der::small(version),
            &der::encode(der::SET, &[&self.hash]),
            &content,
            &der::set_of(der::context(0), self.certificates.clone()),
            &der::encode(der::SET, &[&signer]),
        ]);
        der::sequence(&[&der::oid(oid::SIGNED_DATA), &der::encode(der::context(0), &[&signed])])
    }
}

/// Adds the MAC token of ISO/TS 32004 6.5.2 as an unsigned attribute to the
/// only signer of an existing signature, such as a document time-stamp.
pub fn add_mac(signature: &[u8], token: &[u8]) -> Result<Vec<u8>> {
    let (signature, _) = der::from_ber(signature)?;
    let mut reader = der::open(&signature)?;
    let name = reader.expect(der::OID)?;
    let signed = reader.expect(der::context(0))?.reader().expect(der::SEQUENCE)?;
    let mut fields = signed.reader().values()?;
    let last = fields.pop().filter(|v| v.tag == der::SET);
    let signers = last.ok_or_else(|| Error::Malformed("SignedData without signers".into()))?.reader().values()?;
    let [signer] = signers[..] else {
        return Err(Error::Unsupported("SignedData with several signers".into()));
    };
    let mut parts = signer.reader().values()?;
    let mut unsigned = vec![attribute(oid::MAC_DATA, token)];
    if let Some(existing) = parts.pop_if(|v| v.tag == der::context(1)) {
        unsigned.extend(existing.reader().values()?.iter().map(|v| v.encoded.to_vec()));
    }
    let before = |values: &[Value<'_>]| values.iter().flat_map(|v| v.encoded).copied().collect::<Vec<u8>>();
    let signer = der::sequence(&[&before(&parts), &der::set_of(der::context(1), unsigned)]);
    let signed = der::sequence(&[&before(&fields), &der::encode(der::SET, &[&signer])]);
    Ok(der::sequence(&[name.encoded, &der::encode(der::context(0), &[&signed])]))
}

/// An attribute with its values in DER.
#[derive(Debug, Clone)]
struct Attribute {
    name: String,
    values: Vec<Vec<u8>>,
}

fn parse_attributes(value: &Value<'_>) -> Result<Vec<Attribute>> {
    let mut out: Vec<Attribute> = Vec::new();
    let mut seen = BTreeSet::new();
    for value in value.reader().values()? {
        let mut reader = value.reader();
        let name = reader.oid()?;
        let values = reader.expect(der::SET)?.reader().values()?;
        if !seen.insert(name.clone()) {
            return Err(Error::Malformed(format!("attribute {name} occurs twice")));
        }
        out.push(Attribute { name, values: values.iter().map(|v| v.encoded.to_vec()).collect() });
    }
    Ok(out)
}

fn find<'a>(attributes: &'a [Attribute], name: &str) -> Option<&'a [u8]> {
    match &attributes.iter().find(|a| a.name == name)?.values[..] {
        [value] => Some(value),
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum Identifier {
    IssuerAndSerial(Vec<u8>, Vec<u8>),
    KeyId(Vec<u8>),
}

/// The signature of one signer.
#[derive(Debug, Clone)]
pub struct SignerInfo {
    identifier: Identifier,
    hash: Hash,
    hash_name: Vec<u8>,
    algorithm: SignatureAlgorithm,
    algorithm_name: Vec<u8>,
    /// As a SET, the form that is signed.
    signed: Option<Vec<u8>>,
    signed_attributes: Vec<Attribute>,
    unsigned_attributes: Vec<Attribute>,
    signature: Vec<u8>,
}

/// A parsed SignedData object.
#[derive(Debug, Clone)]
pub struct SignedData {
    content_type: String,
    content: Option<Vec<u8>>,
    certificates: Vec<Certificate>,
    lists: Vec<RevocationList>,
    signers: Vec<SignerInfo>,
    length: usize,
}

/// Why a signature is not valid.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Invalid {
    /// The signed data was changed.
    Digest,
    /// The signature value does not belong to the attributes and the key.
    Signature,
    /// A signed attribute that the standard requires is missing.
    MissingAttribute(&'static str),
    /// The signed attributes name another certificate or algorithm.
    Mismatch(&'static str),
    /// The check needs a feature that is not supported.
    Unsupported(String),
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Digest => f.write_str("the signed data was changed"),
            Self::Signature => f.write_str("the signature does not belong to the key of the certificate"),
            Self::MissingAttribute(name) => write!(f, "the signed attribute {name} is missing"),
            Self::Mismatch(what) => write!(f, "the signed attributes name another {what}"),
            Self::Unsupported(what) => write!(f, "not supported: {what}"),
        }
    }
}

impl SignedData {
    /// Reads a ContentInfo with SignedData in DER or BER. Data after it, such
    /// as the padding in PDF files, is ignored; see [`SignedData::length`].
    pub fn from_der(bytes: &[u8]) -> Result<Self> {
        let (bytes, length) = der::from_ber(bytes)?;
        let mut reader = der::open(&bytes)?;
        let name = reader.oid()?;
        if name != oid::SIGNED_DATA {
            return Err(Error::Malformed(format!("expected SignedData, found content type {name}")));
        }
        let mut fields = reader.expect(der::context(0))?.reader().sequence()?;
        fields.small()?;
        fields.expect(der::SET)?;
        let mut encapsulated = fields.sequence()?;
        let content_type = encapsulated.oid()?;
        let content = match encapsulated.optional(der::context(0))? {
            // PKCS #7 allowed any type; an OCTET STRING is used in practice.
            Some(value) => Some(value.reader().octets()?.to_vec()),
            None => None,
        };
        let mut out =
            Self { content_type, content, certificates: Vec::new(), lists: Vec::new(), signers: Vec::new(), length };
        if let Some(value) = fields.optional(der::context(0))? {
            // Other choices are obsolete or attribute certificates. A
            // certificate that cannot be read matters only if it is needed.
            let values = value.reader().values()?;
            let certificates = values.iter().filter(|v| v.tag == der::SEQUENCE);
            out.certificates = certificates.filter_map(|v| Certificate::from_der(v.encoded).ok()).collect();
        }
        if let Some(value) = fields.optional(der::context(1))? {
            let values = value.reader().values()?;
            let lists = values.iter().filter(|v| v.tag == der::SEQUENCE);
            out.lists = lists.filter_map(|v| RevocationList::from_der(v.encoded).ok()).collect();
        }
        for value in fields.expect(der::SET)?.reader().values()? {
            out.signers.push(SignerInfo::parse(&value)?);
        }
        Ok(out)
    }

    /// The identifier of the content type.
    #[must_use]
    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    /// The signed content, unless the signature is detached.
    #[must_use]
    pub fn content(&self) -> Option<&[u8]> {
        self.content.as_deref()
    }

    /// The embedded certificates.
    #[must_use]
    pub fn certificates(&self) -> &[Certificate] {
        &self.certificates
    }

    /// The embedded certificate revocation lists, including those of the
    /// attribute of ISO 32000-2 12.8.3.3.2.
    #[must_use]
    pub fn lists(&self) -> Vec<RevocationList> {
        let archived = self.signers.iter().flat_map(|s| s.archived(0));
        self.lists.iter().cloned().chain(archived.filter_map(|der| RevocationList::from_der(&der).ok())).collect()
    }

    /// The OCSP responses in the attribute of ISO 32000-2 12.8.3.3.2.
    #[must_use]
    pub fn responses(&self) -> Vec<OcspResponse> {
        let archived = self.signers.iter().flat_map(|s| s.archived(1));
        archived.filter_map(|der| OcspResponse::from_der(&der).ok()).collect()
    }

    /// The signatures.
    #[must_use]
    pub fn signers(&self) -> &[SignerInfo] {
        &self.signers
    }

    /// Length of the object in bytes.
    #[must_use]
    pub fn length(&self) -> usize {
        self.length
    }
}

impl SignerInfo {
    fn parse(value: &Value<'_>) -> Result<Self> {
        let mut reader = value.reader();
        reader.small()?;
        let identifier = reader.next()?;
        let identifier = match identifier.tag {
            der::SEQUENCE => {
                let mut inner = identifier.reader();
                let issuer = inner.expect(der::SEQUENCE)?.encoded.to_vec();
                Identifier::IssuerAndSerial(issuer, inner.integer()?.to_vec())
            }
            0x80 => Identifier::KeyId(identifier.content.to_vec()),
            _ => return Err(Error::Malformed("signer identifier".into())),
        };
        let hash_name = reader.expect(der::SEQUENCE)?;
        let hash = key::parse_hash(&hash_name)?;
        let signed = reader.optional(der::context(0))?;
        let algorithm_name = reader.expect(der::SEQUENCE)?;
        let algorithm = SignatureAlgorithm::parse(&algorithm_name, Some(hash))?;
        let signature = reader.octets()?.to_vec();
        let unsigned = reader.optional(der::context(1))?;
        Ok(Self {
            identifier,
            hash,
            hash_name: hash_name.encoded.to_vec(),
            algorithm,
            algorithm_name: algorithm_name.content.to_vec(),
            signed_attributes: signed.map_or_else(|| Ok(Vec::new()), |v| parse_attributes(&v))?,
            signed: signed.map(|v| der::encode(der::SET, &[v.content])),
            unsigned_attributes: unsigned.map_or_else(|| Ok(Vec::new()), |v| parse_attributes(&v))?,
            signature,
        })
    }

    /// The hash function that the signed data is digested with.
    #[must_use]
    pub fn hash(&self) -> Hash {
        self.hash
    }

    /// The signature algorithm.
    #[must_use]
    pub fn algorithm(&self) -> SignatureAlgorithm {
        self.algorithm
    }

    /// The signature value.
    #[must_use]
    pub fn value(&self) -> &[u8] {
        &self.signature
    }

    /// The certificate of the signer among `certificates`.
    #[must_use]
    pub fn certificate<'a>(&self, certificates: &'a [Certificate]) -> Option<&'a Certificate> {
        let matching = || {
            certificates.iter().filter(|c| match &self.identifier {
                Identifier::IssuerAndSerial(issuer, serial) => c.serial() == serial && same_name(c.issuer(), issuer),
                Identifier::KeyId(id) => c.subject_key_id() == Some(id),
            })
        };
        matching().find(|c| self.names_certificate(c) == Some(true)).or_else(|| matching().next())
    }

    /// Whether the signing-certificate attribute names this certificate;
    /// `None` without such an attribute.
    #[must_use]
    pub fn names_certificate(&self, certificate: &Certificate) -> Option<bool> {
        let v2 = find(&self.signed_attributes, oid::SIGNING_CERTIFICATE_V2);
        let v1 = find(&self.signed_attributes, oid::SIGNING_CERTIFICATE);
        let check = |value: &[u8], default: Hash| -> Result<bool> {
            // SigningCertificate { certs { ESSCertID { [hash], certHash, .. } } }
            let mut id = der::open(value)?.sequence()?.sequence()?;
            let hash = match id.optional(der::SEQUENCE)? {
                Some(algorithm) => key::parse_hash(&algorithm)?,
                None => default,
            };
            Ok(id.octets()? == certificate.digest(hash))
        };
        match (v2, v1) {
            (Some(value), _) => Some(check(value, Hash::Sha256).unwrap_or(false)),
            (None, Some(value)) => Some(check(value, Hash::Sha1).unwrap_or(false)),
            (None, None) => None,
        }
    }

    /// The signing time that the signer claims.
    #[must_use]
    pub fn signing_time(&self) -> Option<Time> {
        Time::parse(&der::single(find(&self.signed_attributes, oid::SIGNING_TIME)?).ok()?).ok()
    }

    /// The rules that the signature follows, if it names some.
    #[must_use]
    pub fn policy(&self) -> Option<SignaturePolicy> {
        let read = |value: &[u8]| -> Result<SignaturePolicy> {
            let mut reader = der::open(value)?;
            let id = reader.oid()?;
            let digest = match reader.optional(der::SEQUENCE)? {
                Some(digest) => {
                    let mut digest = digest.reader();
                    Some((key::parse_hash(&digest.expect(der::SEQUENCE)?)?, digest.octets()?.to_vec()))
                }
                None => None,
            };
            Ok(SignaturePolicy { id, digest })
        };
        read(find(&self.signed_attributes, oid::SIGNATURE_POLICY)?).ok()
    }

    /// The object identifier of what the signature means, if it says so.
    #[must_use]
    pub fn commitment(&self) -> Option<String> {
        der::open(find(&self.signed_attributes, oid::COMMITMENT_TYPE)?).ok()?.oid().ok()
    }

    /// Whether the signer signed revocation data (ISO 32000-2 12.8.3.3.2).
    #[must_use]
    pub fn has_revocation_data(&self) -> bool {
        !self.archived(0).is_empty() || !self.archived(1).is_empty()
    }

    /// The time-stamp tokens for the signature value.
    #[must_use]
    pub fn time_stamps(&self) -> Vec<&[u8]> {
        let attribute = self.unsigned_attributes.iter().find(|a| a.name == oid::SIGNATURE_TIME_STAMP);
        attribute.into_iter().flat_map(|a| &a.values).map(Vec::as_slice).collect()
    }

    /// The MAC token of ISO/TS 32004 6.5.2.
    #[must_use]
    pub fn mac(&self) -> Option<&[u8]> {
        find(&self.unsigned_attributes, oid::MAC_DATA)
    }

    /// Entries of the RevocationInfoArchival attribute (12.8.3.3.2):
    /// `[0]` lists, `[1]` OCSP responses.
    fn archived(&self, kind: u8) -> Vec<Vec<u8>> {
        let read = || -> Result<Vec<Vec<u8>>> {
            let Some(value) = find(&self.signed_attributes, oid::REVOCATION_INFO_ARCHIVAL) else {
                return Ok(Vec::new());
            };
            let fields = der::open(value)?.values()?;
            let Some(field) = fields.iter().find(|v| v.tag == der::context(kind)) else { return Ok(Vec::new()) };
            Ok(field.reader().sequence()?.values()?.iter().map(|v| v.encoded.to_vec()).collect())
        };
        read().unwrap_or_default()
    }

    /// Checks the signature with the key of `certificate` for content of
    /// type `content_type` that has this digest with [`SignerInfo::hash`].
    ///
    /// Says nothing about whether the certificate is trusted.
    pub fn verify(
        &self,
        certificate: &Certificate,
        content_type: &str,
        digest: &[u8],
    ) -> std::result::Result<(), Invalid> {
        let key: &PublicKey = certificate.public_key().map_err(|e| Invalid::Unsupported(e.to_string()))?;
        let Some(signed) = &self.signed else {
            if content_type != oid::DATA {
                return Err(Invalid::MissingAttribute("content-type"));
            }
            if self.algorithm.hash() != self.hash || matches!(key, PublicKey::Edwards(..)) {
                return Err(Invalid::Unsupported("this algorithm without signed attributes".into()));
            }
            // Cannot tell changed data from a wrong signature.
            return if key.verify_digest(self.algorithm, digest, &self.signature) {
                Ok(())
            } else {
                Err(Invalid::Digest)
            };
        };
        if !key.verify(self.algorithm, signed, &self.signature) {
            return Err(Invalid::Signature);
        }
        let required = |name, label| find(&self.signed_attributes, name).ok_or(Invalid::MissingAttribute(label));
        if required(oid::CONTENT_TYPE, "content-type")? != der::oid(content_type) {
            return Err(Invalid::Mismatch("type of content"));
        }
        if required(oid::MESSAGE_DIGEST, "message-digest")? != der::octets(digest) {
            return Err(Invalid::Digest);
        }
        if self.names_certificate(certificate) == Some(false) {
            return Err(Invalid::Mismatch("certificate"));
        }
        if let Some(value) = find(&self.signed_attributes, oid::ALGORITHM_PROTECTION) {
            // { digestAlgorithm, [1] signatureAlgorithm } (RFC 6211)
            let expected = [&self.hash_name[..], &der::encode(der::context(1), &[&self.algorithm_name])].concat();
            if value != der::sequence(&[&expected]) {
                return Err(Invalid::Mismatch("algorithm"));
            }
        }
        Ok(())
    }
}

/// The content type of ordinary data, which detached signatures of PDF
/// files use.
pub const DATA: &str = oid::DATA;

/// The content of a DER-encoded OCTET STRING, which is how PKCS #1
/// signatures without CMS are stored in PDF files. Data after it is ignored.
pub fn octet_string(bytes: &[u8]) -> Result<Vec<u8>> {
    Ok(der::Reader::new(bytes).octets()?.to_vec())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::x509::tests::{certificate, fixture};

    /// The time is not quadratic in the number of attributes.
    #[test]
    fn many_attributes() {
        let one = |i: u32| der::sequence(&[&der::oid(&format!("1.2.{i}")), &der::encode(der::SET, &[])]);
        let list: Vec<u8> = (0..100_000).flat_map(one).collect();
        let list = der::encode(der::SET, &[&list]);
        let start = std::time::Instant::now();
        assert_eq!(parse_attributes(&der::single(&list).unwrap()).unwrap().len(), 100_000);
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    pub(crate) fn signer(name: &str) -> KeySigner {
        let text = |suffix: &str| String::from_utf8(fixture(&format!("{name}.{suffix}"))).unwrap();
        let random = Random::from_seed(name.as_bytes());
        KeySigner::from_pem(&text("key"), &text("pem"), random).unwrap().with_chain(vec![certificate("ca")])
    }

    const NAMES: [&str; 9] = ["rsa", "p256", "p384", "p521", "bp256", "bp384", "bp512", "ed25519", "ed448"];

    #[test]
    fn signatures_of_openssl() {
        let content = fixture("content.txt");
        for (file, name) in [("rsa", "rsa"), ("rsa-pss", "rsa"), ("p256", "p256"), ("bp384", "bp384"), ("ber", "p256")]
        {
            let bytes = fixture(&format!("openssl-{file}.p7s"));
            let data = SignedData::from_der(&bytes).unwrap();
            assert_eq!(data.length(), bytes.len());
            assert_eq!(data.content(), (file == "ber").then_some(&content[..]));
            let signer = &data.signers()[0];
            let cert = signer.certificate(data.certificates()).unwrap();
            assert_eq!(cert, &certificate(name));
            assert_eq!(signer.names_certificate(cert), Some(true));
            assert!(signer.signing_time().is_some());
            let digest = signer.hash().digest(&content);
            assert_eq!(signer.verify(cert, DATA, &digest), Ok(()), "{file}");
            assert_eq!(signer.verify(cert, DATA, &signer.hash().digest(b"x")), Err(Invalid::Digest));
            assert_eq!(signer.verify(cert, oid::TST_INFO, &digest), Err(Invalid::Mismatch("type of content")));
            assert!(signer.verify(&certificate("ca"), DATA, &digest).is_err());
        }
    }

    #[test]
    fn own_signatures() {
        for name in NAMES {
            let mut signer = signer(name);
            let digest = signer.algorithm().hash().digest(b"content");
            let mut signature = Signature::detached(&mut signer, &digest).unwrap();
            signature.add_time_stamp(&der::sequence(&[&der::small(1)]));
            let mut encoded = signature.encode();
            let length = encoded.len();
            encoded.extend([0; 100]);
            let data = SignedData::from_der(&encoded).unwrap();
            assert_eq!((data.length(), data.content_type()), (length, DATA));
            assert_eq!(data.certificates().len(), 2);
            let info = &data.signers()[0];
            assert_eq!(info.value(), signature.value());
            let cert = info.certificate(data.certificates()).unwrap();
            assert_eq!(info.verify(cert, DATA, &digest), Ok(()), "{name}");
            assert_eq!(info.names_certificate(cert), Some(true));
            assert_eq!(info.time_stamps(), [der::sequence(&[&der::small(1)])]);
            assert!(info.mac().is_none());
            let with_mac = add_mac(&encoded[..length], &der::sequence(&[&der::small(2)])).unwrap();
            let data = SignedData::from_der(&with_mac).unwrap();
            assert_eq!(data.signers()[0].mac().unwrap(), der::sequence(&[&der::small(2)]));
            assert_eq!(data.signers()[0].time_stamps().len(), 1);
            assert_eq!(data.signers()[0].verify(cert, DATA, &digest), Ok(()));
        }
    }

    #[test]
    fn signed_details() {
        let digest = Hash::Sha256.digest(b"data");
        let policy = SignaturePolicy { id: "1.2.3.4".into(), digest: Some((Hash::Sha384, vec![7; 48])) };
        let unknown = SignaturePolicy { digest: None, ..policy.clone() };
        for policy in [policy, unknown] {
            let details = SignedDetails {
                policy: Some(policy.clone()),
                commitment: Some("1.2.840.113549.1.9.16.6.5".into()),
                lists: vec![fixture("ca.crl")],
                responses: vec![fixture("good.ocsp")],
            };
            let signature = Signature::detached_with(&mut signer("p256"), &digest, &details).unwrap().encode();
            let data = SignedData::from_der(&signature).unwrap();
            let info = &data.signers()[0];
            info.verify(&certificate("p256"), DATA, &digest).unwrap();
            assert_eq!(info.policy(), Some(policy));
            assert_eq!(info.commitment().as_deref(), Some("1.2.840.113549.1.9.16.6.5"));
            assert!(info.has_revocation_data());
            assert_eq!((data.lists().len(), data.responses().len()), (1, 1));
        }
        let plain = Signature::detached(&mut signer("p256"), &digest).unwrap().encode();
        let data = SignedData::from_der(&plain).unwrap();
        let info = &data.signers()[0];
        assert!(info.policy().is_none() && info.commitment().is_none() && !info.has_revocation_data());
        let wrong = SignedDetails { commitment: Some("approval".into()), ..SignedDetails::default() };
        assert!(Signature::detached_with(&mut signer("p256"), &digest, &wrong).is_err());
    }

    #[test]
    fn refused_signers() {
        let signer = signer("p256");
        assert!(signer.clone().with_algorithm(SignatureAlgorithm::Ecdsa(Hash::Sha1)).is_err());
        assert!(signer.clone().with_algorithm(SignatureAlgorithm::Ed25519).is_err());
        assert!(signer.clone().with_algorithm(SignatureAlgorithm::Ecdsa(Hash::Sha3_256)).is_ok());
        let other = KeySigner::new(signer.key.clone(), certificate("p384"), Random::from_seed(b"x"));
        assert!(matches!(other, Err(Error::Key(_))));
        assert!(Signature::detached(&mut signer.clone(), &[0; 48]).is_err());
    }

    #[test]
    fn changed_signatures_are_invalid() {
        let mut signer = signer("ed25519");
        let digest = Hash::Sha512.digest(b"content");
        let encoded = Signature::detached(&mut signer, &digest).unwrap().encode();
        let cert = certificate("ed25519");
        let certificates = Certificate::from_der(cert.der()).unwrap();
        let attributes = encoded.windows(digest.len()).position(|w| w == digest).unwrap();
        for i in 0..encoded.len() {
            let mut bad = encoded.clone();
            bad[i] ^= 1;
            let Ok(data) = SignedData::from_der(&bad) else { continue };
            let result = data.signers().first().map(|s| s.verify(&certificates, DATA, &digest));
            if i >= attributes {
                assert!(!matches!(result, Some(Ok(()))), "byte {i}");
            }
        }
    }
}
