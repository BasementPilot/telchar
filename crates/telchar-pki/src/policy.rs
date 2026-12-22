//! Certificate policies of a chain (RFC 5280 6.1.2 to 6.1.5). Instead of the
//! tree, whose size can grow exponentially, every policy of a level occurs
//! once, with all policies of the trust anchor's domain it is derived from
//! (like RFC 9618).

use crate::{Certificate, oid};
use std::collections::{BTreeMap, BTreeSet};

type Set = BTreeSet<String>;

#[derive(Clone, Default)]
struct Node {
    /// Policies that the next certificate may name for this one.
    expected: Set,
    /// The policies of the first certificate, or the one after "any policy",
    /// that lead here.
    roots: Set,
}

/// The limits that certificates set for the rest of the chain.
#[derive(Clone, Copy)]
struct Limits {
    explicit: usize,
    mapping: usize,
    any: usize,
}

fn single(policy: &str) -> Set {
    Set::from([policy.to_owned()])
}

/// The roots of a node below `policy`.
fn roots(policy: &str, parent: &Node, child: &str) -> Set {
    if policy == oid::ANY_POLICY { single(child) } else { parent.roots.clone() }
}

/// Whether the policies of `chain`, which starts with the end certificate
/// and does not contain the trust anchor, are acceptable. If `accepted` is
/// not empty, the chain shall be valid for one of these policies.
pub(crate) fn acceptable(chain: &[&Certificate], accepted: &[String]) -> bool {
    let n = chain.len();
    let mut level = Some(BTreeMap::from([(
        oid::ANY_POLICY.to_owned(),
        Node { expected: single(oid::ANY_POLICY), roots: single(oid::ANY_POLICY) },
    )]));
    let mut limits = Limits { explicit: if accepted.is_empty() { n + 1 } else { 0 }, mapping: n + 1, any: n + 1 };
    for (i, certificate) in chain.iter().rev().enumerate() {
        let last = i + 1 == n;
        let extensions = &certificate.extensions;
        level = match (&extensions.policies, level) {
            (Some(policies), Some(previous)) => {
                let any = limits.any > 0 || (!last && certificate.is_self_issued());
                next_level(&previous, policies, any)
            }
            _ => None,
        };
        if limits.explicit == 0 && level.is_none() {
            return false;
        }
        let limit = |value: &mut usize, new: Option<u64>| {
            if let Some(new) = new {
                *value = (*value).min(usize::try_from(new).unwrap_or(usize::MAX));
            }
        };
        if last {
            limits.explicit = limits.explicit.saturating_sub(1);
            if extensions.explicit_policy == Some(0) {
                limits.explicit = 0;
            }
            break;
        }
        if extensions.policy_mappings.iter().any(|(a, b)| a == oid::ANY_POLICY || b == oid::ANY_POLICY) {
            return false;
        }
        level = level.and_then(|level| map(level, &extensions.policy_mappings, limits.mapping > 0));
        if !certificate.is_self_issued() {
            for value in [&mut limits.explicit, &mut limits.mapping, &mut limits.any] {
                *value = value.saturating_sub(1);
            }
        }
        limit(&mut limits.explicit, extensions.explicit_policy);
        limit(&mut limits.mapping, extensions.inhibit_mapping);
        limit(&mut limits.any, extensions.inhibit_any);
    }
    // The intersection with the accepted policies.
    let valid = level.is_some_and(|level| {
        accepted.is_empty()
            || level.values().any(|node| {
                accepted.iter().any(|policy| policy == oid::ANY_POLICY)
                    || node.roots.contains(oid::ANY_POLICY)
                    || node.roots.iter().any(|policy| accepted.contains(policy))
            })
    });
    limits.explicit > 0 || valid
}

/// 6.1.3 (d)
fn next_level(previous: &BTreeMap<String, Node>, policies: &[String], any: bool) -> Option<BTreeMap<String, Node>> {
    let mut out: BTreeMap<String, Node> = BTreeMap::new();
    let mut add = |policy: &str, roots: Set| {
        let node = out.entry(policy.to_owned()).or_default();
        node.expected = single(policy);
        node.roots.extend(roots);
    };
    for policy in policies.iter().filter(|p| *p != oid::ANY_POLICY) {
        let mut found = false;
        for (parent, node) in previous.iter().filter(|(_, node)| node.expected.contains(policy)) {
            add(policy, roots(parent, node, policy));
            found = true;
        }
        if !found && previous.contains_key(oid::ANY_POLICY) {
            add(policy, single(policy));
        }
    }
    if any && policies.iter().any(|p| p == oid::ANY_POLICY) {
        for (parent, node) in previous {
            for policy in node.expected.iter().filter(|p| !policies.contains(p) || *p == oid::ANY_POLICY) {
                add(policy, roots(parent, node, policy));
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// 6.1.4 (b)
fn map(
    mut level: BTreeMap<String, Node>,
    mappings: &[(String, String)],
    allowed: bool,
) -> Option<BTreeMap<String, Node>> {
    let sources: Set = mappings.iter().map(|(from, _)| from.clone()).collect();
    for source in sources {
        if !allowed {
            level.remove(&source);
            continue;
        }
        let targets = mappings.iter().filter(|(from, _)| *from == source).map(|(_, to)| to.clone()).collect();
        if let Some(node) = level.get_mut(&source) {
            node.expected = targets;
        } else if level.contains_key(oid::ANY_POLICY) {
            let roots = single(&source);
            level.insert(source, Node { expected: targets, roots });
        }
    }
    (!level.is_empty()).then_some(level)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x509::tests::certificate;

    #[test]
    fn chains() {
        let check = |authority: &str, name: &str, accepted: &[&str]| {
            let accepted: Vec<String> = accepted.iter().map(|&p| p.to_owned()).collect();
            acceptable(&[&certificate(name), &certificate(authority)], &accepted)
        };
        assert!(check("policy-ca", "policy-good", &[]));
        assert!(check("policy-ca", "policy-mapped", &[]));
        assert!(check("policy-ca", "policy-any", &[]));
        assert!(!check("policy-ca", "policy-other", &[]));
        assert!(!check("policy-ca", "policy-none", &[]));
        assert!(check("no-any-ca", "no-any-good", &[]));
        assert!(!check("no-any-ca", "no-any-bad", &[]));
        // Policies that the user demands, in terms of the authority.
        assert!(check("policy-ca", "policy-good", &["1.2.3.1"]));
        assert!(!check("policy-ca", "policy-good", &["1.2.3.2"]));
        assert!(check("policy-ca", "policy-mapped", &["1.2.3.2", "1.2.3.8"]));
        assert!(!check("policy-ca", "policy-mapped", &["1.2.4.2"]));
        assert!(check("policy-ca", "policy-any", &["1.2.3.2"]));
        assert!(!check("policy-ca", "policy-any", &["1.2.3.9"]));
        assert!(check("no-any-ca", "no-any-good", &["1.2.3.1"]));
        // "Any policy" stands for all of them (RFC 5280 6.1.1 (c)).
        assert!(check("policy-ca", "policy-good", &["2.5.29.32.0"]));
        assert!(!check("ca", "p256", &["2.5.29.32.0"]));
        // Without policies and without demands everything is acceptable.
        assert!(check("ca", "p256", &[]));
        assert!(!check("ca", "p256", &["1.2.3.1"]));
    }

    #[test]
    fn mappings() {
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        let any = || BTreeMap::from([(oid::ANY_POLICY.to_owned(), Node { expected: single("x"), roots: single("x") })]);
        let mapped = map(any(), &[pair("1.1", "2.1"), pair("1.1", "2.2")], true).unwrap();
        assert_eq!(mapped["1.1"].expected.len(), 2);
        assert_eq!(mapped["1.1"].roots, single("1.1"));
        let next = next_level(&mapped, &["2.2".to_owned()], false).unwrap();
        assert_eq!(next["2.2"].roots, single("1.1"));
        assert!(map(BTreeMap::from([("1.1".to_owned(), Node::default())]), &[pair("1.1", "2.1")], false).is_none());
    }
}
