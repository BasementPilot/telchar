//! Checking certificates against trust anchors (RFC 5280 6).
//!
//! Checked are signatures, names, validity periods, basic constraints with
//! path lengths, name constraints, policies, key usage and revocation.
//! Certificates with other critical extensions are reported and never
//! accepted silently.

use crate::names::ALL_REASONS;
use crate::revocation::{Evidence, HOLD, OcspResponse, RevocationList, Status};
use crate::{Certificate, Time, oid, policy};

/// What the end certificate is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Purpose {
    /// Signing documents.
    Signing,
    /// Issuing time-stamps, which requires a critical extended key usage
    /// with this only purpose (RFC 3161 2.3).
    TimeStamping,
    /// Signing revocation lists for other issuers. Whether the certificate is
    /// revoked itself is not checked.
    RevocationLists,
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
    /// Object identifiers of certificate policies. Unless empty, a chain
    /// shall be valid for one of them.
    pub policies: Vec<String>,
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
    /// An issuer may not certify the names of the certificate with this name.
    Names(String),
    /// The chain is not valid for a required policy.
    Policies,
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
            Self::Names(name) => write!(f, "the names of {name} are outside the constraints of an issuer"),
            Self::Policies => f.write_str("the certificates are not valid for a required policy"),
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
        let best = best.unwrap_or_else(|| Validation {
            chain: vec![certificate.clone()],
            problems: vec![Problem::Untrusted],
            unknown_revocation: Vec::new(),
        });
        if !best.problems.contains(&Problem::Untrusted) {
            return best;
        }
        // The search did not look at the revocation data.
        let chain: Vec<&Certificate> = best.chain.iter().collect();
        self.check(&chain, purpose, time, false, true)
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
        // Files can have certificates that form many chains, and many lists.
        let result = self.check(chain, purpose, time, trusted, trusted);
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

    fn check(
        &self,
        chain: &[&Certificate],
        purpose: Purpose,
        time: Time,
        trusted: bool,
        revocation: bool,
    ) -> Validation {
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
                    Purpose::RevocationLists => usage.is_none_or(|u| u.crl_sign()),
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
                if let Some(limits) = &certificate.extensions.name_constraints {
                    // Only the end certificate if it is self-issued.
                    let below = chain[..i].iter().enumerate().filter(|(j, c)| *j == 0 || !c.is_self_issued());
                    for (_, other) in below.filter(|(_, c)| !limits.allow(&c.names())) {
                        let problem = Problem::Names(other.common_name());
                        if !problems.contains(&problem) {
                            problems.push(problem);
                        }
                    }
                }
            }
            if purpose == Purpose::RevocationLists || !revocation {
                continue;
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
        // The policies of a trust anchor do not matter.
        if trusted && chain.len() > 1 && !policy::acceptable(&chain[..chain.len() - 1], &self.policies) {
            problems.push(Problem::Policies);
        }
        Validation { chain: chain.iter().map(|&c| c.clone()).collect(), problems, unknown_revocation }
    }

    /// The certificates that trusted ones issued, directly or through other
    /// authorities. Whether their chains are valid is not checked: this only
    /// limits the work for certificates that anybody can make.
    fn anchored(&self) -> Vec<&Certificate> {
        let mut out: Vec<&Certificate> = self.trusted.iter().collect();
        let mut rest: Vec<&Certificate> = self.certificates.iter().filter(|c| !self.trusted.contains(c)).collect();
        let mut next = 0;
        while let Some(&issuer) = out.get(next) {
            next += 1;
            if issuer.is_authority() {
                rest.retain(|c| {
                    let issued = c.may_be_issued_by(issuer) && c.is_signed_by(issuer);
                    if issued {
                        out.push(c);
                    }
                    !issued
                });
            }
        }
        out
    }

    /// The validly signed revocation lists that say something about
    /// `certificate`, which `issuer` issued, each with the certificate of
    /// its signer.
    #[must_use]
    pub fn lists_for<'a>(
        &'a self,
        certificate: &Certificate,
        issuer: &'a Certificate,
    ) -> Vec<(&'a RevocationList, &'a Certificate)> {
        let covering = self.lists.iter().filter(|list| list.covers(certificate) != 0);
        // The issuer itself, or somebody else with a trusted chain.
        let mut others = None;
        let mut signer = |list: &'a RevocationList| {
            if list.is_signed_by(issuer) {
                return Some(issuer);
            }
            let trusted = |c: &Certificate| self.validate(c, Purpose::RevocationLists, list.period().0).is_trusted();
            let others = others.get_or_insert_with(|| self.anchored());
            others.iter().copied().find(|&c| c != issuer && list.is_signed_by(c) && trusted(c))
        };
        covering.filter_map(|list| Some((list, signer(list)?))).collect()
    }

    /// The status of `certificate` at `time` according to all data that was
    /// current at that time or issued later.
    ///
    /// Delta lists complete the lists that they extend, and lists for some
    /// reasons only count if together they cover all reasons.
    #[must_use]
    pub fn status(&self, certificate: &Certificate, issuer: &Certificate, time: Time) -> Option<Status> {
        let lists: Vec<&RevocationList> =
            self.lists_for(certificate, issuer).into_iter().map(|(list, _)| list).collect();
        // The statement, the reasons that it covers, and whether it comes
        // from a list.
        let mut found: Vec<(Evidence, u16, bool)> = Vec::new();
        for list in &lists {
            let reasons = list.covers(certificate);
            if list.is_delta() {
                let evidence = list.evidence(certificate, None);
                if evidence.status != Status::Good {
                    found.push((evidence, reasons, true));
                }
                continue;
            }
            found.push((list.evidence(certificate, None), reasons, true));
            for delta in lists.iter().filter(|delta| delta.extends(list)) {
                found.push((list.evidence(certificate, Some(delta)), reasons, true));
            }
        }
        let from_responses = self.responses.iter().filter_map(|r| r.check(certificate, issuer));
        found.extend(from_responses.map(|evidence| (evidence, ALL_REASONS, false)));

        let mut covered = 0;
        for (Evidence { status, this_update, next_update }, reasons, list) in &found {
            if let Status::Revoked(when, reason) = status
                && *when <= time
            {
                // A certificate may be released from hold.
                let released = *reason == Some(HOLD)
                    && found.iter().any(|(other, reasons, _)| {
                        // Bit 6 of ReasonFlags.
                        reasons & 0x8000 >> HOLD != 0
                            && other.status == Status::Good
                            && other.this_update > *this_update
                            && other.this_update <= time
                    });
                if released {
                    continue;
                }
                return Some(*status);
            }
            let end = next_update.unwrap_or(Time(this_update.0.saturating_add(DAY)));
            // Lists omit revoked certificates after they have expired.
            let complete = !list || *this_update <= certificate.validity().1 || *status != Status::Good;
            if complete && time <= end.max(*this_update) {
                covered |= reasons;
            }
        }
        (covered == ALL_REASONS).then_some(Status::Good)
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
    fn constraints() {
        let mut store = store();
        store.certificates.extend([certificate("names-ca"), certificate("policy-ca"), certificate("no-any-ca")]);
        for good in ["names-good", "policy-good", "policy-mapped", "policy-any", "no-any-good", "names-address"] {
            assert_eq!(problems(&store, good, date(2026, 6)), [], "{good}");
        }
        for bad in ["names-subject", "names-email", "names-excluded", "names-old-email"] {
            assert!(matches!(problems(&store, bad, date(2026, 6))[..], [Problem::Names(_)]), "{bad}");
        }
        for bad in ["policy-other", "policy-none", "no-any-bad"] {
            assert_eq!(problems(&store, bad, date(2026, 6)), [Problem::Policies], "{bad}");
        }
        store.policies = vec!["1.2.3.2".into()];
        assert_eq!(problems(&store, "policy-mapped", date(2026, 6)), []);
        assert_eq!(problems(&store, "policy-good", date(2026, 6)), [Problem::Policies]);
    }

    #[test]
    fn special_lists() {
        let lists = |names: &[&str]| -> Vec<RevocationList> {
            names.iter().map(|n| RevocationList::from_der(&fixture(&format!("{n}.crl"))).unwrap()).collect()
        };
        let ca = certificate("ca");
        let status = |store: &Store, name: &str, time| store.status(&certificate(name), &ca, time);
        let mut store = store();
        store.lists = lists(&["base", "delta"]);
        // On hold until the delta list was issued.
        assert!(matches!(status(&store, "p256", date(2026, 3)), Some(Status::Revoked(_, Some(HOLD)))));
        assert_eq!(status(&store, "p256", date(2026, 9)), Some(Status::Good));
        assert!(matches!(status(&store, "p384", date(2026, 9)), Some(Status::Revoked(_, Some(1)))));
        assert_eq!(status(&store, "rsa", date(2026, 9)), Some(Status::Good));
        store.lists = lists(&["delta"]);
        assert_eq!(status(&store, "rsa", date(2026, 9)), None);
        assert!(matches!(status(&store, "p384", date(2026, 9)), Some(Status::Revoked(..))));

        // The signer of an indirect list needs a chain of its own.
        store.lists = lists(&["indirect"]);
        assert_eq!(status(&store, "indirect", date(2026, 9)), None);
        store.certificates.push(certificate("lister"));
        assert_eq!(status(&store, "indirect", date(2026, 9)), Some(Status::Good));
        assert!(matches!(status(&store, "indirect-revoked", date(2026, 9)), Some(Status::Revoked(..))));
        let used = store.lists_for(&certificate("indirect"), &ca);
        assert_eq!(used[0].1, &certificate("lister"));
        store.trusted.clear();
        assert_eq!(status(&store, "indirect", date(2026, 9)), None);

        store.lists = lists(&["compromise"]);
        assert_eq!(status(&store, "parted", date(2026, 9)), None);
        store.lists = lists(&["compromise", "other-reasons"]);
        assert_eq!(status(&store, "parted", date(2026, 9)), Some(Status::Good));
    }

    #[test]
    fn release_from_hold() {
        use crate::revocation::tests::list;
        let hold = list(date(2026, 1), None, Some(HOLD));
        let status = |lists: &[RevocationList]| {
            let store = Store { lists: lists.to_vec(), ..store() };
            store.status(&certificate("p256"), &certificate("ca"), date(2026, 3))
        };
        assert!(matches!(status(std::slice::from_ref(&hold)), Some(Status::Revoked(..))));
        assert_eq!(status(&[hold.clone(), list(date(2026, 2), None, None)]), Some(Status::Good));
        // A list for compromised keys says nothing about it.
        let other = list(date(2026, 2), Some(0x40), None);
        assert!(matches!(status(&[hold, other]), Some(Status::Revoked(..))));
    }

    /// Anybody can make many authorities with the same name, and lists that
    /// none of them signed.
    #[test]
    fn many_certificates_and_lists() {
        use crate::{PrivateKey, der};
        let key = PrivateKey::from_pem(&String::from_utf8(fixture("p256.key")).unwrap()).unwrap();
        let algorithm = key.public_key().unwrap().default_algorithm();
        let mut random = telchar_crypto::Random::from_seed(b"many");
        let mut sign = |fields: &[&[u8]], broken: bool| {
            let fields = der::sequence(fields);
            let mut signature = key.sign(algorithm, &fields, &mut random).unwrap();
            if broken {
                // The end of the number `s`.
                *signature.last_mut().unwrap() ^= 1;
            }
            der::sequence(&[&fields, &algorithm.encode(), &der::encode(der::BIT_STRING, &[&[0], &signature])])
        };
        let common = der::sequence(&[&der::oid("2.5.4.3"), &der::encode(0x0c, &[b"X"])]);
        let name = der::sequence(&[&der::encode(der::SET, &[&common])]);
        let time = |year: &str| der::encode(der::GENERALIZED_TIME, &[format!("{year}0101000000Z").as_bytes()]);
        let period = der::sequence(&[&time("2020"), &time("2090")]);
        let authority = der::sequence(&[&der::encode(0x01, &[&[0xff]])]);
        let authority = der::sequence(&[&der::oid("2.5.29.19"), &der::octets(&authority)]);
        let extensions = der::encode(der::context(3), &[&der::sequence(&[&authority])]);
        let version = der::encode(der::context(0), &[&der::small(2)]);
        let info = certificate("p256").public_key_info().to_vec();
        let mut store = store();
        for number in 1..=12 {
            let serial = der::small(number);
            let fields: [&[u8]; 8] =
                [&version, &serial, &algorithm.encode(), &name, &period, &name, &info, &extensions];
            store.certificates.push(Certificate::from_der(&sign(&fields, false)).unwrap());
            let fields: [&[u8]; 5] = [&der::small(1), &algorithm.encode(), &name, &time("2021"), &time("2090")];
            store.lists.push(RevocationList::from_der(&sign(&fields, true)).unwrap());
        }
        let checked = store.certificates.last().unwrap();
        let start = std::time::Instant::now();
        let result = store.validate(checked, Purpose::Signing, date(2026, 6));
        assert_eq!(result.problems, [Problem::Untrusted]);
        assert!(result.chain.len() > 1 && result.unknown_revocation.len() == result.chain.len());
        // Six of each took minutes.
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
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
