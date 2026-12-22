//! Certificate revocation lists (RFC 5280 5) and OCSP (RFC 6960).

use crate::der::{self, Reader, Value};
use crate::names::{ALL_REASONS, GeneralName, MAX_COMPARISONS, Point, named_bits, same_name};
use crate::x509::extension;
use crate::{Certificate, Error, Result, SignatureAlgorithm, Time, key, oid};
use std::collections::BTreeMap;
use telchar_crypto::Hash;

/// What revocation data says about a certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The certificate was not revoked when the data was issued.
    Good,
    /// The certificate was revoked at this time, with the reason code of RFC
    /// 5280 5.3.1 if one is given.
    Revoked(Time, Option<u8>),
}

/// A statement about one certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Evidence {
    /// The statement.
    pub status: Status,
    /// When it was known to be correct.
    pub this_update: Time,
    /// When newer data will be available.
    pub next_update: Option<Time>,
}

/// Serial numbers as DER integers.
#[derive(Debug, Clone)]
struct Revoked {
    serial: Vec<u8>,
    time: Time,
    reason: Option<u8>,
    /// Index of the certificate's issuer in `issuers` of the list.
    issuer: usize,
}

/// The reason code removeFromCRL: no longer on hold.
const REMOVED: u8 = 8;
/// The reason code certificateHold.
pub(crate) const HOLD: u8 = 6;

/// A certificate revocation list.
#[derive(Debug, Clone)]
pub struct RevocationList {
    der: Vec<u8>,
    signed: Vec<u8>,
    signature: Vec<u8>,
    algorithm: Result<SignatureAlgorithm>,
    /// The issuer of the list, and those of certificates in indirect lists.
    issuers: Vec<Vec<u8>>,
    this_update: Time,
    next_update: Option<Time>,
    revoked: Vec<Revoked>,
    /// The kinds of certificates the list covers.
    users: bool,
    authorities: bool,
    /// If not empty, the list covers only certificates with one of these
    /// distribution points.
    points: Vec<GeneralName>,
    /// The reasons that the list covers.
    reasons: u16,
    /// The list contains certificates of other issuers.
    indirect: bool,
    /// The content of the issuing distribution point.
    scope: Option<Vec<u8>>,
    authority_key: Option<Vec<u8>>,
    number: Option<Vec<u8>>,
    /// The number of the complete list that a delta list extends.
    base: Option<Vec<u8>>,
    /// The list has critical extensions that are not processed.
    unusable: bool,
}

/// Compares big-endian numbers.
fn less(a: &[u8], b: &[u8]) -> bool {
    let strip = |n: &[u8]| n[n.iter().position(|&b| b != 0).unwrap_or(n.len())..].to_vec();
    let (a, b) = (strip(a), strip(b));
    (a.len(), &a) < (b.len(), &b)
}

impl RevocationList {
    /// Reads a list in DER.
    pub fn from_der(bytes: &[u8]) -> Result<Self> {
        let list = der::single(bytes)?;
        if list.tag != der::SEQUENCE {
            return Err(Error::Malformed("not a certificate revocation list".into()));
        }
        let mut reader = list.reader();
        let signed = reader.expect(der::SEQUENCE)?;
        let algorithm = reader.expect(der::SEQUENCE)?;
        let signature = reader.next()?.bit_string()?;
        let mut fields = signed.reader();
        fields.optional(der::INTEGER)?;
        fields.expect(der::SEQUENCE)?;
        let issuer_name = fields.expect(der::SEQUENCE)?.encoded;
        let this_update = Time::parse(&fields.next()?)?;
        let next_update = match fields.peek() {
            Some(der::UTC_TIME | der::GENERALIZED_TIME) => Some(Time::parse(&fields.next()?)?),
            _ => None,
        };
        let mut out = Self {
            der: bytes.to_vec(),
            signed: signed.encoded.to_vec(),
            signature: signature.to_vec(),
            algorithm: SignatureAlgorithm::parse(&algorithm, None),
            issuers: vec![issuer_name.to_vec()],
            this_update,
            next_update,
            revoked: Vec::new(),
            users: true,
            authorities: true,
            points: Vec::new(),
            reasons: ALL_REASONS,
            indirect: false,
            scope: None,
            authority_key: None,
            number: None,
            base: None,
            unusable: false,
        };
        if let Some(entries) = fields.optional(der::SEQUENCE)? {
            let mut issuer = 0;
            let mut known = BTreeMap::from([(issuer_name.to_vec(), 0)]);
            for entry in entries.reader().values()? {
                out.add_entry(&entry, &mut issuer, &mut known)?;
            }
        }
        if let Some(extensions) = fields.optional(der::context(0))? {
            for value in extensions.reader().sequence()?.values()? {
                let (name, critical, content) = extension(&value)?;
                match name.as_str() {
                    oid::ISSUING_DISTRIBUTION_POINT => {
                        out.add_scope(der::open(content)?)?;
                        out.scope = Some(content.to_vec());
                    }
                    oid::CRL_NUMBER => out.number = Some(Reader::new(content).unsigned()?.to_vec()),
                    oid::DELTA_CRL => out.base = Some(Reader::new(content).unsigned()?.to_vec()),
                    oid::AUTHORITY_KEY_ID => {
                        out.authority_key = der::open(content)?.optional(der::implicit(0))?.map(|v| v.content.to_vec());
                    }
                    _ => out.unusable |= critical,
                }
            }
        }
        Ok(out)
    }

    /// `issuer` is the one of the entry before (RFC 5280 5.3.3).
    /// `known` are the places of the names in `issuers`.
    fn add_entry(&mut self, entry: &Value<'_>, issuer: &mut usize, known: &mut BTreeMap<Vec<u8>, usize>) -> Result<()> {
        let mut reader = entry.reader();
        let serial = reader.integer()?.to_vec();
        let time = Time::parse(&reader.next()?)?;
        let mut reason = None;
        if let Some(extensions) = reader.optional(der::SEQUENCE)? {
            for value in extensions.reader().values()? {
                let (name, critical, content) = extension(&value)?;
                match name.as_str() {
                    oid::CRL_REASON => reason = der::single(content)?.content.first().copied(),
                    oid::CERTIFICATE_ISSUER => {
                        let names = GeneralName::parse_all(der::open(content)?)?;
                        let name = names.into_iter().find_map(|name| match name {
                            GeneralName::Directory(name) => Some(name),
                            _ => None,
                        });
                        let name = name.ok_or_else(|| Error::Malformed("issuer of a revoked certificate".into()))?;
                        *issuer = *known.entry(name).or_insert_with_key(|name| {
                            self.issuers.push(name.clone());
                            self.issuers.len() - 1
                        });
                    }
                    _ => self.unusable |= critical,
                }
            }
        }
        self.revoked.push(Revoked { serial, time, reason, issuer: *issuer });
        Ok(())
    }

    /// IssuingDistributionPoint (RFC 5280 5.2.5).
    fn add_scope(&mut self, reader: Reader<'_>) -> Result<()> {
        for value in reader.values()? {
            let set = value.content.first().is_some_and(|&b| b != 0);
            match value.tag {
                0xa0 => {
                    let mut point = Point::default();
                    point.read_name(&value)?;
                    self.points = point.names(&self.issuers[0]);
                }
                0x81 if set => self.authorities = false,
                0x82 if set => self.users = false,
                0x81 | 0x82 => {}
                0x83 => self.reasons = named_bits(value.content)? & ALL_REASONS,
                0x84 => self.indirect = set,
                // Attribute certificates.
                _ => self.unusable |= set,
            }
        }
        Ok(())
    }

    /// The encoded list.
    #[must_use]
    pub fn der(&self) -> &[u8] {
        &self.der
    }

    /// Time of issue and of the next issue.
    #[must_use]
    pub fn period(&self) -> (Time, Option<Time>) {
        (self.this_update, self.next_update)
    }

    /// Whether this is a delta list, which contains only the changes since a
    /// complete list.
    #[must_use]
    pub fn is_delta(&self) -> bool {
        self.base.is_some()
    }

    /// The reasons for a revocation that the list covers for `certificate`;
    /// 0 if it says nothing about it. The signature is not checked.
    pub(crate) fn covers(&self, certificate: &Certificate) -> u16 {
        let kind = if certificate.is_authority() { self.authorities } else { self.users };
        if self.unusable || !kind {
            return 0;
        }
        let names: usize = certificate.extensions.points.iter().map(|point| point.names(&[]).len() + 1).sum();
        if names.saturating_mul(self.points.len()) > MAX_COMPARISONS {
            return 0;
        }
        // RFC 5280 6.3.3: the points of the certificate, and at last its
        // issuer without a point.
        let default = Point::default();
        let points = certificate.extensions.points.iter().chain([&default]);
        points.fold(0, |reasons, point| {
            let own = same_name(&self.issuers[0], certificate.issuer());
            let issued = if point.issuers.is_empty() {
                own
            } else {
                point.issuers.iter().any(|name| same_name(name, &self.issuers[0])) && (self.indirect || own)
            };
            let mut names = point.names(&self.issuers[0]);
            if names.is_empty() {
                names.extend(point.issuers.iter().cloned().map(GeneralName::Directory));
            }
            let named = self.points.is_empty() || self.points.iter().any(|a| names.iter().any(|b| a.same(b)));
            if issued && named { reasons | point.reasons.unwrap_or(ALL_REASONS) & self.reasons } else { reasons }
        })
    }

    /// Whether `signer` has the name of the list's issuer and its key signed
    /// the list.
    pub(crate) fn is_signed_by(&self, signer: &Certificate) -> bool {
        let (Ok(algorithm), Ok(key)) = (&self.algorithm, signer.public_key()) else { return false };
        same_name(&self.issuers[0], signer.subject())
            && signer.key_usage().is_none_or(|usage| usage.crl_sign())
            && key.verify(*algorithm, &self.signed, &self.signature)
    }

    /// Whether this delta list contains the changes since `list` (RFC 5280
    /// 5.2.4).
    pub(crate) fn extends(&self, list: &Self) -> bool {
        let (Some(base), Some(number), Some(complete)) = (&self.base, &self.number, &list.number) else { return false };
        !list.is_delta()
            && same_name(&self.issuers[0], &list.issuers[0])
            && self.scope == list.scope
            && self.authority_key == list.authority_key
            && !less(complete, base)
            && less(complete, number)
    }

    fn entry(&self, certificate: &Certificate) -> Option<&Revoked> {
        let of_issuer = |entry: &&Revoked| same_name(&self.issuers[entry.issuer], certificate.issuer());
        self.revoked.iter().filter(|entry| entry.serial == certificate.serial()).find(of_issuer)
    }

    /// What the entries say about `certificate`, after the changes of
    /// `delta`.
    pub(crate) fn evidence(&self, certificate: &Certificate, delta: Option<&Self>) -> Evidence {
        let entry = delta.and_then(|delta| delta.entry(certificate)).or_else(|| self.entry(certificate));
        let revoked = entry.filter(|entry| entry.reason != Some(REMOVED));
        let newest = delta.unwrap_or(self);
        Evidence {
            status: revoked.map_or(Status::Good, |r| Status::Revoked(r.time, r.reason)),
            this_update: newest.this_update,
            next_update: newest.next_update,
        }
    }

    /// What the list says about `certificate`. `None` if it does not cover
    /// the certificate or `issuer` did not validly sign it.
    ///
    /// `issuer` is the issuer of the list, for indirect lists somebody else
    /// than that of the certificate. Delta lists and lists for some reasons
    /// only can just show that a certificate is revoked;
    /// [`Store::status`](crate::chain::Store::status) combines them.
    #[must_use]
    pub fn check(&self, certificate: &Certificate, issuer: &Certificate) -> Option<Evidence> {
        let reasons = self.covers(certificate);
        if reasons == 0 || !self.is_signed_by(issuer) {
            return None;
        }
        let evidence = self.evidence(certificate, None);
        let complete = reasons == ALL_REASONS && !self.is_delta();
        (complete || evidence.status != Status::Good).then_some(evidence)
    }
}

/// CertID of an OCSP request and its status.
#[derive(Debug, Clone)]
struct Single {
    hash: Result<Hash>,
    issuer_name: Vec<u8>,
    issuer_key: Vec<u8>,
    serial: Vec<u8>,
    status: Option<Status>,
    this_update: Time,
    next_update: Option<Time>,
    unusable: bool,
}

/// A successful OCSP response.
#[derive(Debug, Clone)]
pub struct OcspResponse {
    der: Vec<u8>,
    signed: Vec<u8>,
    signature: Vec<u8>,
    algorithm: Result<SignatureAlgorithm>,
    produced_at: Time,
    certificates: Vec<Certificate>,
    singles: Vec<Single>,
    nonce: Option<Vec<u8>>,
    unusable: bool,
}

impl OcspResponse {
    /// Reads an OCSPResponse in DER.
    pub fn from_der(bytes: &[u8]) -> Result<Self> {
        let mut reader = der::open(bytes)?;
        let status = reader.expect(der::ENUMERATED)?.content;
        if status != [0] {
            return Err(Error::External(format!("the OCSP responder reports error {status:?}")));
        }
        let mut wrapped = reader.expect(der::context(0))?.reader().sequence()?;
        if wrapped.oid()? != oid::OCSP_BASIC {
            return Err(Error::Unsupported("type of OCSP response".into()));
        }
        let mut basic = der::open(wrapped.octets()?)?;
        let signed = basic.expect(der::SEQUENCE)?;
        let algorithm = basic.expect(der::SEQUENCE)?;
        let signature = basic.next()?.bit_string()?;
        let mut certificates = Vec::new();
        if let Some(list) = basic.optional(der::context(0))? {
            for value in list.reader().sequence()?.values()? {
                certificates.push(Certificate::from_der(value.encoded)?);
            }
        }
        let mut data = signed.reader();
        data.optional(der::context(0))?;
        // The responder is found by its certificate.
        data.next()?;
        let mut out = Self {
            der: bytes.to_vec(),
            signed: signed.encoded.to_vec(),
            signature: signature.to_vec(),
            algorithm: SignatureAlgorithm::parse(&algorithm, None),
            produced_at: Time::parse(&data.next()?)?,
            certificates,
            singles: data.sequence()?.values()?.iter().map(Single::parse).collect::<Result<_>>()?,
            nonce: None,
            unusable: false,
        };
        if let Some(extensions) = data.optional(der::context(1))? {
            for value in extensions.reader().sequence()?.values()? {
                let (name, critical, content) = extension(&value)?;
                if name == "1.3.6.1.5.5.7.48.1.2" {
                    out.nonce = Some(content.to_vec());
                } else {
                    out.unusable |= critical;
                }
            }
        }
        Ok(out)
    }

    /// The encoded response.
    #[must_use]
    pub fn der(&self) -> &[u8] {
        &self.der
    }

    /// When the response was signed.
    #[must_use]
    pub fn produced_at(&self) -> Time {
        self.produced_at
    }

    /// Certificates that the response contains.
    #[must_use]
    pub fn certificates(&self) -> &[Certificate] {
        &self.certificates
    }

    /// The content of the nonce extension.
    #[must_use]
    pub fn nonce(&self) -> Option<&[u8]> {
        self.nonce.as_deref()
    }

    /// What the response says about `certificate`, which `issuer` issued.
    /// `None` if it does not cover the certificate, the responder does not
    /// know it, or the signature is not that of the issuer or of a responder
    /// the issuer has authorized (RFC 6960 4.2.2.2).
    #[must_use]
    pub fn check(&self, certificate: &Certificate, issuer: &Certificate) -> Option<Evidence> {
        let single = self.singles.iter().find(|s| s.covers(certificate, issuer))?;
        let algorithm = *self.algorithm.as_ref().ok()?;
        let signed_by = |signer: &Certificate| {
            signer.public_key().is_ok_and(|key| key.verify(algorithm, &self.signed, &self.signature))
        };
        let authorized = |signer: &Certificate| {
            let (start, end) = signer.validity();
            let purposes = signer.extensions.purposes.as_deref().unwrap_or_default();
            purposes.iter().any(|p| p == oid::OCSP_SIGNING)
                && signer.extensions.unknown.is_empty()
                && (start..=end).contains(&self.produced_at)
                && signer.may_be_issued_by(issuer)
                && signer.is_signed_by(issuer)
        };
        if self.unusable || !(signed_by(issuer) || self.certificates.iter().any(|c| signed_by(c) && authorized(c))) {
            return None;
        }
        Some(Evidence { status: single.status?, this_update: single.this_update, next_update: single.next_update })
    }
}

impl Single {
    fn parse(value: &Value<'_>) -> Result<Self> {
        let mut reader = value.reader();
        let mut id = reader.sequence()?;
        let hash = key::parse_hash(&id.expect(der::SEQUENCE)?);
        let (issuer_name, issuer_key) = (id.octets()?.to_vec(), id.octets()?.to_vec());
        let serial = id.integer()?.to_vec();
        let status = reader.next()?;
        let status = match status.tag {
            0x80 => Some(Status::Good),
            0xa1 => {
                let mut inner = status.reader();
                let time = Time::parse(&inner.next()?)?;
                let reason = match inner.optional(der::context(0))? {
                    Some(v) => v.reader().expect(der::ENUMERATED)?.content.first().copied(),
                    None => None,
                };
                Some(Status::Revoked(time, reason))
            }
            _ => None,
        };
        let this_update = Time::parse(&reader.next()?)?;
        let next_update = match reader.optional(der::context(0))? {
            Some(v) => Some(Time::parse(&v.reader().next()?)?),
            None => None,
        };
        let mut unusable = false;
        if let Some(extensions) = reader.optional(der::context(1))? {
            for value in extensions.reader().sequence()?.values()? {
                unusable |= extension(&value)?.1;
            }
        }
        Ok(Self { hash, issuer_name, issuer_key, serial, status, this_update, next_update, unusable })
    }

    fn covers(&self, certificate: &Certificate, issuer: &Certificate) -> bool {
        let Ok(hash) = self.hash else { return false };
        !self.unusable
            && self.serial == certificate.serial()
            && self.issuer_name == hash.digest(certificate.issuer())
            && self.issuer_key == hash.digest(issuer.public_key_bits())
    }
}

/// An OCSP request for `certificate`, which `issuer` issued, to send to one
/// of [`Certificate::ocsp_urls`] as `application/ocsp-request`.
///
/// It identifies the certificate with SHA-1, as RFC 6960 and RFC 5019
/// require responders to support; this does not affect the security of the
/// response.
#[must_use]
pub fn ocsp_request(certificate: &Certificate, issuer: &Certificate) -> Vec<u8> {
    let hash = Hash::Sha1;
    let algorithm = der::sequence(&[&der::oid(key::hash_oid(hash)), &der::NULL]);
    let id = der::sequence(&[
        &algorithm,
        &der::octets(&hash.digest(certificate.issuer())),
        &der::octets(&hash.digest(issuer.public_key_bits())),
        &der::encode(der::INTEGER, &[certificate.serial()]),
    ]);
    // OCSPRequest { TBSRequest { requestList { Request { CertID } } } }
    let list = der::sequence(&[&der::sequence(&[&id])]);
    der::sequence(&[&der::sequence(&[&list])])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::x509::tests::{certificate, fixture};

    fn date(year: u32, month: u32) -> Time {
        Time::from_utc([year, month, 1, 0, 0, 0]).unwrap()
    }

    #[test]
    fn lists() {
        let (ca, root) = (certificate("ca"), certificate("root"));
        let list = |name: &str| RevocationList::from_der(&fixture(name)).unwrap();
        let crl = list("ca.crl");
        assert_eq!(crl.period(), (date(2026, 1), Some(date(2027, 1))));
        assert_eq!(crl.check(&certificate("p256"), &ca).unwrap().status, Status::Good);
        let revoked = crl.check(&certificate("revoked"), &ca).unwrap();
        assert_eq!(revoked.status, Status::Revoked(date(2025, 6), Some(1)));
        assert!(crl.check(&ca, &root).is_none(), "other issuer");
        assert_eq!(list("root.crl").check(&ca, &root).unwrap().status, Status::Good);
        assert!(list("foreign.crl").check(&certificate("p256"), &ca).is_none(), "wrong signature");
        // Scope of the list.
        assert!(list("point.crl").check(&certificate("p256"), &ca).is_some());
        assert!(list("point.crl").check(&certificate("revoked"), &ca).is_none(), "no distribution point");
        assert!(list("other-point.crl").check(&certificate("p256"), &ca).is_none());
        assert!(list("authority.crl").check(&certificate("p256"), &ca).is_none());
        assert!(list("authority.crl").check(&certificate("sub-ca"), &ca).is_some());
    }

    #[test]
    fn special_lists() {
        let (ca, lister) = (certificate("ca"), certificate("lister"));
        let list = |name: &str| RevocationList::from_der(&fixture(name)).unwrap();
        let (base, delta, later) = (list("base.crl"), list("delta.crl"), list("later-delta.crl"));
        assert!(delta.is_delta() && !base.is_delta());
        assert!(delta.extends(&base) && !later.extends(&base) && !base.extends(&base) && !delta.extends(&delta));
        assert!(!delta.extends(&list("ca.crl")), "without a number");
        // Alone, a delta list can only show a revocation.
        assert_eq!(delta.check(&certificate("p384"), &ca).unwrap().status, Status::Revoked(date(2025, 6), Some(1)));
        assert!(delta.check(&certificate("p256"), &ca).is_none());
        let on_hold = base.evidence(&certificate("p256"), None);
        assert_eq!(on_hold.status, Status::Revoked(date(2025, 6), Some(HOLD)));
        assert_eq!(base.evidence(&certificate("p256"), Some(&delta)).status, Status::Good);

        let indirect = list("indirect.crl");
        assert_eq!(indirect.check(&certificate("indirect"), &lister).unwrap().status, Status::Good);
        let revoked = indirect.check(&certificate("indirect-revoked"), &lister).unwrap();
        assert_eq!(revoked.status, Status::Revoked(date(2025, 6), Some(4)));
        assert!(indirect.check(&certificate("indirect"), &ca).is_none());
        assert!(indirect.check(&certificate("p256"), &lister).is_none(), "does not name the list");
        assert!(list("not-indirect.crl").check(&certificate("indirect"), &lister).is_none());

        let parts = ["compromise.crl", "other-reasons.crl"].map(list);
        assert!(parts.iter().all(|l| l.check(&certificate("parted"), &ca).is_none()));
        assert_eq!(parts.iter().fold(0, |all, l| all | l.covers(&certificate("parted"))), ALL_REASONS);
        assert!(parts.iter().all(|l| l.covers(&certificate("p256")) == 0));
    }

    #[test]
    fn numbers() {
        assert!(less(&[0, 1], &[2]) && less(&[255], &[1, 0]) && !less(&[2], &[0, 2]) && !less(&[1, 0], &[255]));
    }

    #[test]
    fn responses() {
        let ca = certificate("ca");
        let response = |name: &str| OcspResponse::from_der(&fixture(name)).unwrap();
        for name in ["good.ocsp", "direct.ocsp"] {
            let good = response(name).check(&certificate("p256"), &ca).unwrap();
            assert_eq!((good.status, good.this_update), (Status::Good, date(2026, 1)), "{name}");
            assert!(response(name).check(&certificate("p384"), &ca).is_none());
        }
        let revoked = response("revoked.ocsp").check(&certificate("revoked"), &ca).unwrap();
        assert_eq!(revoked.status, Status::Revoked(date(2025, 6), Some(4)));
        assert!(response("unauthorized.ocsp").check(&certificate("p256"), &ca).is_none());
        // tryLater
        assert!(matches!(OcspResponse::from_der(&[0x30, 3, 0x0a, 1, 3]), Err(Error::External(_))));
    }

    /// The issuer is identified by its name in the certificate that is checked
    /// (RFC 6960 4.1.1), which the issuer may write in another way.
    #[test]
    fn names_of_issuers_in_responses() {
        let cert = certificate("p256");
        let mut der = certificate("ca").der().to_vec();
        let text = b"\x0c\x0fTelchar Test CA";
        let at = der.windows(text.len()).rposition(|w| w == text).unwrap();
        // PrintableString instead of UTF8String.
        der[at] = 0x13;
        let ca = Certificate::from_der(&der).unwrap();
        assert!(cert.may_be_issued_by(&ca) && ca.subject() != cert.issuer());
        let good = OcspResponse::from_der(&fixture("good.ocsp")).unwrap();
        assert_eq!(good.check(&cert, &ca).unwrap().status, Status::Good);
        assert_eq!(ocsp_request(&cert, &ca), ocsp_request(&cert, &certificate("ca")));
    }

    /// A list of `ca`, with these reasons in its scope and an entry
    /// for `p256` with this reason.
    pub(crate) fn list(this_update: Time, scope: Option<u8>, reason: Option<u8>) -> RevocationList {
        let ca = certificate("ca");
        let key = key::PrivateKey::from_pem(&String::from_utf8(fixture("ca.key")).unwrap()).unwrap();
        let algorithm = key.public_key().unwrap().default_algorithm();
        let time = Time::encode_generalized;
        let extension =
            |id: &str, content: &[u8]| der::sequence(&[&der::sequence(&[&der::oid(id), &der::octets(content)])]);
        let entry = reason.map(|reason| {
            der::sequence(&[&der::sequence(&[
                &der::encode(der::INTEGER, &[certificate("p256").serial()]),
                &time(this_update),
                &extension(oid::CRL_REASON, &der::encode(der::ENUMERATED, &[&[reason]])),
            ])])
        });
        let scope = scope.map(|bits| {
            let scope = der::sequence(&[&der::encode(0x83, &[&[0, bits]])]);
            der::encode(der::context(0), &[&extension(oid::ISSUING_DISTRIBUTION_POINT, &scope)])
        });
        let signed = der::sequence(&[
            &der::small(1),
            &algorithm.encode(),
            ca.subject(),
            &time(this_update),
            &time(Time(this_update.0 + 100 * 86_400)),
            &entry.unwrap_or_default(),
            &scope.unwrap_or_default(),
        ]);
        let signature = key.sign(algorithm, &signed, &mut telchar_crypto::Random::from_seed(b"list")).unwrap();
        let signature = der::encode(der::BIT_STRING, &[&[0], &signature]);
        RevocationList::from_der(&der::sequence(&[&signed, &algorithm.encode(), &signature])).unwrap()
    }

    /// Comparing all pairs of names would take minutes.
    #[test]
    fn many_distribution_points() {
        let names = |start: usize| -> Vec<GeneralName> {
            let name =
                |i| der::sequence(&[&der::encode(der::SET, &[&der::sequence(&[&der::oid(&format!("1.2.{i}"))])])]);
            (start..start + 5_000).map(|i| GeneralName::Directory(name(i))).collect()
        };
        let mut list = RevocationList::from_der(&fixture("ca.crl")).unwrap();
        let mut cert = certificate("p256");
        assert_eq!(list.covers(&cert), ALL_REASONS);
        list.points = names(0);
        cert.extensions.points = names(5_000).into_iter().map(Point::of).collect();
        let start = std::time::Instant::now();
        assert_eq!(list.covers(&cert), 0);
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    /// The time is not quadratic in the number of issuers.
    #[test]
    fn many_issuers() {
        let name = |i: usize| {
            let text = der::encode(0x0c, &[format!("{i}").as_bytes()]);
            der::sequence(&[&der::encode(der::SET, &[&der::sequence(&[&der::oid("2.5.4.3"), &text])])])
        };
        let time = Time::encode_generalized(date(2026, 1));
        let entry = |i: usize| {
            let issuer = der::octets(&der::sequence(&[&der::encode(0xa4, &[&name(i)])]));
            let extension = der::sequence(&[&der::oid(oid::CERTIFICATE_ISSUER), &issuer]);
            der::sequence(&[&der::small(1), &time, &der::sequence(&[&extension])])
        };
        let entries: Vec<u8> = (0..80_000).flat_map(|i| entry(i % 70_000)).collect();
        let algorithm = der::sequence(&[&der::oid("1.2.840.10045.4.3.2")]);
        let signed = der::sequence(&[&algorithm, &name(0), &time, &der::sequence(&[&entries])]);
        let bytes = der::sequence(&[&signed, &algorithm, &der::encode(der::BIT_STRING, &[&[0, 1]])]);
        let start = std::time::Instant::now();
        let list = RevocationList::from_der(&bytes).unwrap();
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
        assert_eq!((list.issuers.len(), list.revoked.len(), list.revoked[70_009].issuer), (70_000, 80_000, 9));
    }

    #[test]
    fn damaged_data_does_not_panic() {
        let (ca, cert) = (certificate("ca"), certificate("p256"));
        for name in ["ca.crl", "good.ocsp", "indirect.crl"] {
            let bytes = fixture(name);
            for i in 0..bytes.len() {
                let mut bad = bytes.clone();
                bad[i] ^= 0x21;
                if let Ok(list) = RevocationList::from_der(&bad) {
                    assert!(list.check(&cert, &ca).is_none() || list.signed == bytes, "{i}");
                }
                let _ = OcspResponse::from_der(&bad).map(|r| r.check(&cert, &ca));
                let _ = RevocationList::from_der(&bytes[..i]).is_err() && OcspResponse::from_der(&bytes[..i]).is_err();
            }
        }
    }
}
