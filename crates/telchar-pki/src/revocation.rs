//! Certificate revocation lists (RFC 5280 5) and OCSP (RFC 6960).

use crate::der::{self, Reader, Value};
use crate::x509::{extension, point_uris, same_name};
use crate::{Certificate, Error, Result, SignatureAlgorithm, Time, key, oid};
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
}

/// A certificate revocation list.
#[derive(Debug, Clone)]
pub struct RevocationList {
    der: Vec<u8>,
    signed: Vec<u8>,
    signature: Vec<u8>,
    algorithm: Result<SignatureAlgorithm>,
    issuer: Vec<u8>,
    this_update: Time,
    next_update: Option<Time>,
    revoked: Vec<Revoked>,
    /// The kinds of certificates the list covers.
    users: bool,
    authorities: bool,
    /// If not empty, the list covers only certificates with one of these
    /// distribution points.
    points: Vec<String>,
    /// The list has critical extensions that are not processed, such as
    /// those of delta and indirect lists.
    unusable: bool,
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
        let issuer = fields.expect(der::SEQUENCE)?.encoded;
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
            issuer: issuer.to_vec(),
            this_update,
            next_update,
            revoked: Vec::new(),
            users: true,
            authorities: true,
            points: Vec::new(),
            unusable: false,
        };
        if let Some(entries) = fields.optional(der::SEQUENCE)? {
            for entry in entries.reader().values()? {
                out.add_entry(&entry)?;
            }
        }
        if let Some(extensions) = fields.optional(der::context(0))? {
            for value in extensions.reader().sequence()?.values()? {
                let (name, critical, content) = extension(&value)?;
                if name == oid::ISSUING_DISTRIBUTION_POINT {
                    out.add_scope(der::open(content)?)?;
                } else if critical {
                    out.unusable = true;
                }
            }
        }
        Ok(out)
    }

    fn add_entry(&mut self, entry: &Value<'_>) -> Result<()> {
        let mut reader = entry.reader();
        let serial = reader.integer()?.to_vec();
        let time = Time::parse(&reader.next()?)?;
        let mut reason = None;
        if let Some(extensions) = reader.optional(der::SEQUENCE)? {
            for value in extensions.reader().values()? {
                let (name, critical, content) = extension(&value)?;
                if name == oid::CRL_REASON {
                    reason = der::single(content)?.content.first().copied();
                } else if critical {
                    self.unusable = true;
                }
            }
        }
        self.revoked.push(Revoked { serial, time, reason });
        Ok(())
    }

    /// IssuingDistributionPoint (RFC 5280 5.2.5).
    fn add_scope(&mut self, reader: Reader<'_>) -> Result<()> {
        for value in reader.values()? {
            let set = value.content.first().is_some_and(|&b| b != 0);
            match value.tag {
                0xa0 => {
                    self.points = point_uris(&value)?;
                    // Names that are no URI cannot be compared.
                    self.unusable |= self.points.is_empty();
                }
                0x81 if set => self.authorities = false,
                0x82 if set => self.users = false,
                0x81 | 0x82 => {}
                // Only some reasons, indirect, attribute certificates.
                0x83 => self.unusable = true,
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

    /// What the list says about `certificate`, which `issuer` issued. `None`
    /// if it does not cover the certificate or is not validly signed by the
    /// issuer. Delta and indirect lists are not supported.
    #[must_use]
    pub fn check(&self, certificate: &Certificate, issuer: &Certificate) -> Option<Evidence> {
        let covered = if certificate.is_authority() { self.authorities } else { self.users };
        let points = &self.points;
        let at_point = points.is_empty() || points.iter().any(|p| certificate.crl_urls().contains(p));
        if self.unusable
            || !covered
            || !at_point
            || !same_name(&self.issuer, certificate.issuer())
            || !same_name(&self.issuer, issuer.subject())
            || issuer.key_usage().is_some_and(|usage| !usage.crl_sign())
        {
            return None;
        }
        let algorithm = *self.algorithm.as_ref().ok()?;
        if !issuer.public_key().ok()?.verify(algorithm, &self.signed, &self.signature) {
            return None;
        }
        // Code 8 is removeFromCRL.
        let entry = self.revoked.iter().find(|r| r.serial == certificate.serial() && r.reason != Some(8));
        Some(Evidence {
            status: entry.map_or(Status::Good, |r| Status::Revoked(r.time, r.reason)),
            this_update: self.this_update,
            next_update: self.next_update,
        })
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
            && self.issuer_name == hash.digest(issuer.subject())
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
        &der::octets(&hash.digest(issuer.subject())),
        &der::octets(&hash.digest(issuer.public_key_bits())),
        &der::encode(der::INTEGER, &[certificate.serial()]),
    ]);
    // OCSPRequest { TBSRequest { requestList { Request { CertID } } } }
    let list = der::sequence(&[&der::sequence(&[&id])]);
    der::sequence(&[&der::sequence(&[&list])])
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn damaged_data_does_not_panic() {
        let (ca, cert) = (certificate("ca"), certificate("p256"));
        for name in ["ca.crl", "good.ocsp"] {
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
