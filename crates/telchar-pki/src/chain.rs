//! Checking certificates against trust anchors (a subset of RFC 5280 6).
//!
//! Checked are signatures, names, validity periods, basic constraints with
//! path lengths, key usage and revocation. Certificates with critical
//! extensions that are not processed, in particular name and policy
//! constraints, are reported and never accepted silently.

use crate::revocation::{Evidence, OcspResponse, RevocationList, Status};
use crate::{Certificate, Time, oid};

/// What the end certificate is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Signing documents.
    Signing,
    /// Issuing time-stamps, which requires a critical extended key usage
    /// with this only purpose (RFC 3161 2.3).
    TimeStamping,
}

/// The certificates and revocation data available for a check.
#[derive(Debug, Clone, Default)]
pub struct Store {
    /// Certificates that are trusted without further checks.
    pub trusted: Vec<Certificate>,
    /// Other certificates that may be part of a chain.
    pub certificates: Vec<Certificate>,
    /// Certificate revocation lists.
    pub lists: Vec<RevocationList>,
    /// OCSP responses.
    pub responses: Vec<OcspResponse>,
}

/// Why a certificate is not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Problem {
    /// No chain leads to a trusted certificate.
    Untrusted,
    /// The certificate with this name was not valid at the time of the check.
    NotValidAt(String, Time),
    /// The certificate with this name was revoked at this time.
    Revoked(String, Time),
    /// A certificate that is no certification authority issued another one,
    /// or an authority issued more levels than it may.
    Constraints(String),
    /// The key of the certificate with this name may not be used like this.
    KeyUsage(String),
    /// The certificate with this name has a critical extension that is not
    /// supported.
    CriticalExtension(String, String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Untrusted => f.write_str("no chain to a trusted certificate"),
            Self::NotValidAt(name, time) => write!(f, "the certificate of {name} was not valid on {time}"),
            Self::Revoked(name, time) => write!(f, "the certificate of {name} was revoked on {time}"),
            Self::Constraints(name) => write!(f, "{name} was not allowed to issue the certificate below it"),
            Self::KeyUsage(name) => write!(f, "the certificate of {name} is not meant for this use"),
            Self::CriticalExtension(name, oid) => {
                write!(f, "the certificate of {name} has the unsupported critical extension {oid}")
            }
        }
    }
}

/// The result of a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    /// The certificates from the checked one to the trusted one, or as far
    /// as issuers were found.
    pub chain: Vec<Certificate>,
    /// Why the certificate is not accepted; empty if it is.
    pub problems: Vec<Problem>,
    /// Names of the certificates whose revocation status is unknown because
    /// no suitable data is available.
    pub unknown_revocation: Vec<String>,
}

impl Validation {
    /// Whether the certificate is trusted. The revocation status may still
    /// be unknown.
    #[must_use]
    pub fn is_trusted(&self) -> bool {
        self.problems.is_empty()
    }
}

const MAX_DEPTH: usize = 10;
/// Limits the work for sets of certificates that form many chains.
const MAX_SIGNATURES: usize = 200;
/// How long OCSP responses without a next update are considered current.
const DAY: i64 = 86_400;

impl Store {
    /// Checks whether `certificate` was acceptable at `time`.
    #[must_use]
    pub fn validate(&self, certificate: &Certificate, purpose: Purpose, time: Time) -> Validation {
        let mut best: Option<Validation> = None;
        let mut budget = MAX_SIGNATURES;
        self.search(&mut vec![certificate], purpose, time, &mut budget, &mut best);
        best.unwrap_or_else(|| Validation {
            chain: vec![certificate.clone()],
            problems: vec![Problem::Untrusted],
            unknown_revocation: Vec::new(),
        })
    }

    /// The certificates from `certificate` to a self-issued one, as far as
    /// they are known. Useful to embed them in a document.
    #[must_use]
    pub fn chain(&self, certificate: &Certificate) -> Vec<Certificate> {
        let mut out = vec![certificate.clone()];
        while out.len() < MAX_DEPTH {
            let last = &out[out.len() - 1];
            let issuer =
                self.candidates().find(|c| !out.contains(c) && last.may_be_issued_by(c) && last.is_signed_by(c));
            let Some(issuer) = issuer.filter(|_| !last.is_self_issued()) else { break };
            out.push(issuer.clone());
        }
        out
    }

    fn candidates(&self) -> impl Iterator<Item = &Certificate> {
        self.trusted.iter().chain(&self.certificates)
    }

    fn search<'a>(
        &'a self,
        chain: &mut Vec<&'a Certificate>,
        purpose: Purpose,
        time: Time,
        budget: &mut usize,
        best: &mut Option<Validation>,
    ) {
        let done = |best: &Option<Validation>| best.as_ref().is_some_and(Validation::is_trusted);
        let last = chain[chain.len() - 1];
        let trusted = self.trusted.contains(last);
        let better = |new: &Validation, old: &Validation| {
            let anchored = |v: &Validation| !v.problems.contains(&Problem::Untrusted);
            (anchored(new), old.problems.len(), new.chain.len()) > (anchored(old), new.problems.len(), old.chain.len())
        };
        let result = self.check(chain, purpose, time, trusted);
        if best.as_ref().is_none_or(|old| better(&result, old)) {
            *best = Some(result);
        }
        if trusted || chain.len() == MAX_DEPTH {
            return;
        }
        for issuer in self.candidates() {
            if done(best) {
                return;
            }
            if chain.contains(&issuer) || !last.may_be_issued_by(issuer) {
                continue;
            }
            let Some(rest) = budget.checked_sub(1) else { return };
            *budget = rest;
            if last.is_signed_by(issuer) {
                chain.push(issuer);
                self.search(chain, purpose, time, budget, best);
                chain.pop();
            }
        }
    }

    fn check(&self, chain: &[&Certificate], purpose: Purpose, time: Time, trusted: bool) -> Validation {
        let mut problems = Vec::new();
        let mut unknown_revocation = Vec::new();
        if !trusted {
            problems.push(Problem::Untrusted);
        }
        let mut levels = 0;
        for (i, certificate) in chain.iter().enumerate() {
            let name = certificate.common_name();
            let (start, end) = certificate.validity();
            if !(start..=end).contains(&time) {
                problems.push(Problem::NotValidAt(name.clone(), time));
            }
            for extension in &certificate.extensions.unknown {
                problems.push(Problem::CriticalExtension(name.clone(), extension.clone()));
            }
            let usage = certificate.key_usage();
            if i == 0 {
                let purposes = certificate.extensions.purposes.as_deref();
                let suitable = match purpose {
                    Purpose::Signing => usage.is_none_or(|u| u.digital_signature() || u.content_commitment()),
                    Purpose::TimeStamping => {
                        certificate.extensions.purposes_critical
                            && purposes.is_some_and(|p| p == [oid::TIME_STAMPING])
                            && usage.is_none_or(|u| u.digital_signature() || u.content_commitment())
                    }
                };
                if !suitable {
                    problems.push(Problem::KeyUsage(name.clone()));
                }
            } else {
                match certificate.extensions.authority {
                    Some(limit) if limit.is_none_or(|limit| levels <= limit) => {}
                    _ => problems.push(Problem::Constraints(name.clone())),
                }
                if usage.is_some_and(|u| !u.certificate_sign()) {
                    problems.push(Problem::KeyUsage(name.clone()));
                }
                if !certificate.is_self_issued() {
                    levels += 1;
                }
            }
            // The status of a trust anchor is the user's decision.
            if let Some(issuer) = chain.get(i + 1) {
                match self.status(certificate, issuer, time) {
                    Some(Status::Revoked(when, _)) => problems.push(Problem::Revoked(name, when)),
                    Some(Status::Good) => {}
                    None => unknown_revocation.push(name),
                }
            } else if !trusted {
                unknown_revocation.push(name);
            }
        }
        Validation { chain: chain.iter().map(|&c| c.clone()).collect(), problems, unknown_revocation }
    }

    /// The status of `certificate` at `time` according to all data that was
    /// current at that time or issued later.
    #[must_use]
    pub fn status(&self, certificate: &Certificate, issuer: &Certificate, time: Time) -> Option<Status> {
        let from_lists = self.lists.iter().filter_map(|l| l.check(certificate, issuer).map(|e| (e, true)));
        let from_responses = self.responses.iter().filter_map(|r| r.check(certificate, issuer).map(|e| (e, false)));
        let mut good = None;
        for (Evidence { status, this_update, next_update }, list) in from_lists.chain(from_responses) {
            match status {
                Status::Revoked(when, _) if when <= time => return Some(status),
                _ => {}
            }
            let end = next_update.unwrap_or(Time(this_update.0.saturating_add(DAY)));
            // Lists omit revoked certificates after they have expired.
            let complete = !list || this_update <= certificate.validity().1 || status != Status::Good;
            if complete && time <= end.max(this_update) {
                good = Some(Status::Good);
            }
        }
        good
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x509::tests::{certificate, fixture};

    fn date(year: u32, month: u32) -> Time {
        Time::from_utc([year, month, 15, 0, 0, 0]).unwrap()
    }

    fn store() -> Store {
        Store { trusted: vec![certificate("root")], certificates: vec![certificate("ca")], ..Store::default() }
    }

    fn problems(store: &Store, name: &str, time: Time) -> Vec<Problem> {
        store.validate(&certificate(name), Purpose::Signing, time).problems
    }

    #[test]
    fn trusted_chain() {
        let result = store().validate(&certificate("p256"), Purpose::Signing, date(2026, 6));
        assert!(result.is_trusted(), "{:?}", result.problems);
        let names: Vec<String> = result.chain.iter().map(Certificate::common_name).collect();
        assert_eq!(names, ["Signer p256", "Telchar Test CA", "Telchar Test Root"]);
        assert_eq!(result.unknown_revocation, names[..2]);
        assert_eq!(store().chain(&certificate("p256")), result.chain);
        // A trusted end certificate needs no issuer.
        let own = Store { trusted: vec![certificate("self-pss")], ..Store::default() };
        assert!(problems(&own, "self-pss", date(2026, 6)).is_empty());
    }

    #[test]
    fn untrusted_chains() {
        let no_anchor = Store { trusted: Vec::new(), ..store() };
        assert_eq!(problems(&no_anchor, "p256", date(2026, 6)), [Problem::Untrusted]);
        let no_intermediate = Store { certificates: Vec::new(), ..store() };
        assert_eq!(problems(&no_intermediate, "p256", date(2026, 6)), [Problem::Untrusted]);
        assert_eq!(problems(&store(), "self-pss", date(2026, 6)), [Problem::Untrusted]);
    }

    #[test]
    fn rejected_certificates() {
        let mut store = store();
        store.certificates.extend([certificate("p256"), certificate("sub-ca")]);
        assert!(problems(&store, "expired", date(2020, 6)).is_empty());
        assert!(matches!(problems(&store, "expired", date(2026, 6))[..], [Problem::NotValidAt(..)]));
        assert!(matches!(problems(&store, "p256", date(2019, 6))[..], [Problem::NotValidAt(..), ..]));
        assert!(matches!(problems(&store, "critical", date(2026, 6))[..], [Problem::CriticalExtension(..)]));
        let issued = problems(&store, "issued-by-leaf", date(2026, 6));
        assert!(
            matches!(issued[..], [Problem::Constraints(..), Problem::KeyUsage(..), Problem::Constraints(..)]),
            "{issued:?}"
        );
        assert!(matches!(problems(&store, "below-sub-ca", date(2026, 6))[..], [Problem::Constraints(..)]));
        assert!(matches!(problems(&store, "ca", date(2026, 6))[..], [Problem::KeyUsage(..)]));
    }

    #[test]
    fn purposes() {
        let check = |name| store().validate(&certificate(name), Purpose::TimeStamping, date(2026, 6)).problems;
        assert!(check("tsa").is_empty());
        assert!(matches!(check("p256")[..], [Problem::KeyUsage(_)]));
        assert!(matches!(check("ocsp")[..], [Problem::KeyUsage(_)]));
    }

    #[test]
    fn revocation() {
        let mut store = store();
        store.lists = ["ca.crl", "root.crl"].map(|n| RevocationList::from_der(&fixture(n)).unwrap()).to_vec();
        let result = store.validate(&certificate("p256"), Purpose::Signing, date(2026, 6));
        assert!(result.is_trusted() && result.unknown_revocation.is_empty());
        // The list is also usable for times before its issue, but not after
        // its end.
        assert!(store.validate(&certificate("p256"), Purpose::Signing, date(2024, 6)).unknown_revocation.is_empty());
        assert_eq!(store.validate(&certificate("p256"), Purpose::Signing, date(2027, 6)).unknown_revocation.len(), 2);
        assert!(matches!(problems(&store, "revoked", date(2026, 6))[..], [Problem::Revoked(..)]));
        assert!(matches!(problems(&store, "revoked", date(2028, 6))[..], [Problem::Revoked(..)]));
        assert!(problems(&store, "revoked", date(2025, 5)).is_empty(), "revoked later");
        // The expired certificate is not in the list, which says nothing.
        let result = store.validate(&certificate("expired"), Purpose::Signing, date(2020, 6));
        assert_eq!(result.unknown_revocation, ["Expired"]);

        store.lists.clear();
        store.responses = vec![OcspResponse::from_der(&fixture("revoked.ocsp")).unwrap()];
        assert!(matches!(problems(&store, "revoked", date(2026, 6))[..], [Problem::Revoked(..)]));
        store.responses = vec![OcspResponse::from_der(&fixture("good.ocsp")).unwrap()];
        assert_eq!(store.validate(&certificate("p256"), Purpose::Signing, date(2026, 6)).unknown_revocation.len(), 1);
    }
}
