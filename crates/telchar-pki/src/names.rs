//! Names of certificates, name constraints (RFC 5280 4.2.1.10) and
//! distribution points of revocation lists (4.2.1.13).

use crate::der::{self, Reader, Value};
use crate::{Error, Result};

/// Pairs of names that are compared at most; hostile certificates could have
/// lists for which this takes hours.
pub(crate) const MAX_COMPARISONS: usize = 1 << 20;

/// The content of a BIT STRING with at most 16 named bits, the first one at
/// the left.
pub(crate) fn named_bits(content: &[u8]) -> Result<u16> {
    let [unused @ 0..8, bits @ ..] = content else {
        return Err(Error::Malformed("invalid BIT STRING".into()));
    };
    let byte = |i| bits.get(i).copied().unwrap_or(0);
    let mask = if bits.len() == 1 { 0xff00u16 << unused } else { 0xffff };
    Ok(u16::from_be_bytes([byte(0), byte(1)]) & mask)
}

/// Attributes of a relative distinguished name: type and value.
pub(crate) type Attributes = Vec<(String, String)>;

/// The relative distinguished names of a Name.
pub(crate) fn relative_names(name: &[u8]) -> Result<Vec<Attributes>> {
    let mut out = Vec::new();
    for set in der::open(name)?.values()? {
        let mut attributes = Vec::new();
        for attribute in set.reader().values()? {
            let mut reader = attribute.reader();
            let name = reader.oid()?;
            let value = reader.next()?;
            let text = match value.tag {
                // BMPString
                0x1e => {
                    let units: Vec<u16> =
                        value.content.chunks(2).map(|c| c.iter().fold(0, |a, &b| a << 8 | u16::from(b))).collect();
                    String::from_utf16_lossy(&units)
                }
                // TeletexString, which is used as Latin-1 in practice.
                0x14 => value.content.iter().map(|&b| char::from(b)).collect(),
                _ => String::from_utf8_lossy(value.content).into_owned(),
            };
            attributes.push((name, text));
        }
        out.push(attributes);
    }
    Ok(out)
}

/// The form of names that is compared: differences in case and spacing do
/// not matter (RFC 5280 7.1, simplified: no Unicode normalization).
fn prepared(name: &[u8]) -> Option<Vec<Attributes>> {
    let mut names = relative_names(name).ok()?;
    for attributes in &mut names {
        for (_, value) in attributes.iter_mut() {
            *value = value.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        }
        attributes.sort();
    }
    Some(names)
}

/// Compares encoded names.
pub(crate) fn same_name(a: &[u8], b: &[u8]) -> bool {
    a == b || prepared(a).is_some_and(|a| Some(a) == prepared(b))
}

/// A GeneralName.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GeneralName {
    Email(String),
    Dns(String),
    /// An encoded Name.
    Directory(Vec<u8>),
    Uri(String),
    /// An IP address, in constraints followed by a mask.
    Address(Vec<u8>),
    /// Another kind with this tag.
    Other(u8),
}

/// The host in a URI, if it is a domain name.
fn host(uri: &str) -> Option<&str> {
    let rest = uri.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = host.split(':').next()?;
    let number = host.split('.').all(|part| part.parse::<u8>().is_ok());
    (!host.is_empty() && !host.starts_with('[') && !number).then_some(host)
}

/// A host name in lower case. A period at its end changes nothing about which
/// host that is.
fn absolute(host: &str) -> String {
    host.strip_suffix('.').unwrap_or(host).to_lowercase()
}

/// Whether `host` is `limit`, or below it if `limit` begins with a period.
fn host_matches(limit: &str, host: &str) -> bool {
    let (limit, host) = (absolute(limit), absolute(host));
    if limit.starts_with('.') { host.ends_with(&limit) } else { host == limit }
}

impl GeneralName {
    pub(crate) fn parse(value: &Value<'_>) -> Self {
        // These are ASCII (IA5String). Any other bytes stay different.
        let text = || value.content.iter().map(|&b| char::from(b)).collect();
        match value.tag {
            0x81 => Self::Email(text()),
            0x82 => Self::Dns(text()),
            0xa4 => Self::Directory(value.content.to_vec()),
            0x86 => Self::Uri(text()),
            0x87 => Self::Address(value.content.to_vec()),
            tag => Self::Other(tag),
        }
    }

    pub(crate) fn parse_all(names: Reader<'_>) -> Result<Vec<Self>> {
        Ok(names.values()?.iter().map(Self::parse).collect())
    }

    /// Whether both name the same.
    pub(crate) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Directory(a), Self::Directory(b)) => same_name(a, b),
            (Self::Other(_), _) => false,
            _ => self == other,
        }
    }

    fn same_kind(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Other(a), Self::Other(b)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    /// Whether `name`, of the same kind, is in the subtree of `self`. `None`
    /// if that cannot be decided.
    fn contains(&self, name: &Self) -> Option<bool> {
        Some(match (self, name) {
            (Self::Email(limit), Self::Email(name)) => {
                let (local, host) = name.rsplit_once('@')?;
                match limit.rsplit_once('@') {
                    Some((mailbox, domain)) => mailbox == local && absolute(domain) == absolute(host),
                    None => host_matches(limit, host),
                }
            }
            (Self::Dns(limit), Self::Dns(name)) => {
                let (limit, name) = (absolute(limit.trim_start_matches('.')), absolute(name));
                limit.is_empty() || name.strip_suffix(&limit).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
            }
            (Self::Directory(limit), Self::Directory(name)) => prepared(name)?.starts_with(&prepared(limit)?),
            (Self::Uri(limit), Self::Uri(name)) => host_matches(limit, host(name)?),
            (Self::Address(limit), Self::Address(name)) => {
                let (address, mask) = limit.split_at(limit.len() / 2);
                if address.len() != mask.len() {
                    return None;
                }
                address.len() == name.len()
                    && address.iter().zip(name).zip(mask).all(|((a, b), mask)| a & mask == b & mask)
            }
            _ => return None,
        })
    }
}

/// The names that a certification authority may certify.
#[derive(Debug, Clone, Default)]
pub(crate) struct NameConstraints {
    permitted: Vec<GeneralName>,
    excluded: Vec<GeneralName>,
}

impl NameConstraints {
    pub(crate) fn parse(reader: Reader<'_>) -> Result<Self> {
        let mut out = Self::default();
        for value in reader.values()? {
            let mut trees = Vec::new();
            for tree in value.reader().values()? {
                let mut fields = tree.reader();
                trees.push(GeneralName::parse(&fields.next()?));
                // `minimum` is 0 and `maximum` absent (RFC 5280 4.2.1.10).
                if !fields.is_empty() {
                    return Err(Error::Unsupported("name constraints with distances".into()));
                }
            }
            match value.tag {
                0xa0 => out.permitted = trees,
                0xa1 => out.excluded = trees,
                _ => return Err(Error::Malformed("invalid name constraints".into())),
            }
        }
        Ok(out)
    }

    /// Whether all `names` are permitted.
    pub(crate) fn allow(&self, names: &[GeneralName]) -> bool {
        if names.len().saturating_mul(self.permitted.len() + self.excluded.len()) > MAX_COMPARISONS {
            return false;
        }
        names.iter().all(|name| {
            let of_kind = |list: &'_ [GeneralName]| -> Vec<Option<bool>> {
                list.iter().filter(|limit| limit.same_kind(name)).map(|limit| limit.contains(name)).collect()
            };
            let permitted = of_kind(&self.permitted);
            (permitted.is_empty() || permitted.contains(&Some(true)))
                && of_kind(&self.excluded).iter().all(|found| *found == Some(false))
        })
    }
}

/// All reasons for a revocation that lists may be divided by: bits 1 to 8 of
/// ReasonFlags.
pub(crate) const ALL_REASONS: u16 = 0x7f80;

/// Where a revocation list for a certificate can be found.
#[derive(Debug, Clone, Default)]
pub(crate) struct Point {
    full: Vec<GeneralName>,
    /// An encoded RelativeDistinguishedName.
    relative: Option<Vec<u8>>,
    pub(crate) reasons: Option<u16>,
    /// Names of the issuers of indirect lists.
    pub(crate) issuers: Vec<Vec<u8>>,
}

impl Point {
    #[cfg(test)]
    pub(crate) fn of(name: GeneralName) -> Self {
        Self { full: vec![name], ..Self::default() }
    }

    /// Reads a DistributionPoint.
    pub(crate) fn parse(value: &Value<'_>) -> Result<Self> {
        let mut out = Self::default();
        for field in value.reader().values()? {
            match field.tag {
                0xa0 => out.read_name(&field)?,
                0x81 => out.reasons = Some(named_bits(field.content)?),
                0xa2 => {
                    for name in GeneralName::parse_all(field.reader())? {
                        if let GeneralName::Directory(name) = name {
                            out.issuers.push(name);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// Reads a DistributionPointName inside its `[0]` wrapper.
    pub(crate) fn read_name(&mut self, value: &Value<'_>) -> Result<()> {
        let name = value.reader().next()?;
        match name.tag {
            0xa0 => self.full = GeneralName::parse_all(name.reader())?,
            0xa1 => self.relative = Some(der::encode(der::SET, &[name.content])),
            _ => return Err(Error::Malformed("name of a distribution point".into())),
        }
        Ok(())
    }

    /// The names of the point. `issuer` is the one of the list.
    pub(crate) fn names(&self, issuer: &[u8]) -> Vec<GeneralName> {
        let mut out = self.full.clone();
        if let (Some(relative), Ok(base)) = (&self.relative, der::single(issuer)) {
            out.push(GeneralName::Directory(der::sequence(&[base.content, relative])));
        }
        out
    }

    pub(crate) fn urls(&self) -> impl Iterator<Item = &String> {
        self.full.iter().filter_map(|name| match name {
            GeneralName::Uri(uri) => Some(uri),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allows(limit: &GeneralName, name: &GeneralName) -> bool {
        let one = |v: &GeneralName| vec![v.clone()];
        let permitted = NameConstraints { permitted: one(limit), excluded: Vec::new() }.allow(&one(name));
        let excluded = NameConstraints { permitted: Vec::new(), excluded: one(limit) }.allow(&one(name));
        assert!(!(permitted && excluded), "{limit:?} {name:?}");
        permitted
    }

    #[test]
    fn subtrees() {
        let email = |s: &str| GeneralName::Email(s.into());
        let dns = |s: &str| GeneralName::Dns(s.into());
        let uri = |s: &str| GeneralName::Uri(s.into());
        // The examples of RFC 5280 4.2.1.10.
        assert!(allows(&email("root@example.com"), &email("root@Example.com")));
        assert!(!allows(&email("root@example.com"), &email("Root@example.com")));
        assert!(allows(&email("example.com"), &email("a@example.com")));
        assert!(!allows(&email("example.com"), &email("a@host.example.com")));
        assert!(allows(&email(".example.com"), &email("a@host.example.com")));
        assert!(!allows(&email(".example.com"), &email("a@example.com")));
        assert!(allows(&dns("host.example.com"), &dns("www.host.example.com")));
        assert!(allows(&dns("host.example.com"), &dns("host.example.com")));
        assert!(!allows(&dns("host.example.com"), &dns("host1.example.com")));
        assert!(!allows(&dns("host.example.com"), &dns("myhost.example.com")));
        assert!(allows(&uri("host.example.com"), &uri("https://user@host.example.com:8080/x?y")));
        assert!(!allows(&uri(".example.com"), &uri("https://example.com/")));
        // The same hosts, as absolute names.
        assert!(allows(&dns("example.com"), &dns("www.example.com.")));
        assert!(allows(&dns("example.com."), &dns("www.example.com")));
        assert!(allows(&uri("host.example.com"), &uri("https://host.example.com./")));
        assert!(allows(&email("example.com"), &email("a@example.com.")));
        assert!(!allows(&dns("example.com"), &dns("www.example.com..")));
        assert!(allows(&uri(".example.com"), &uri("ftp://a.b.example.com")));
        let address = |b: &[u8]| GeneralName::Address(b.to_vec());
        let network = address(&[192, 0, 2, 0, 255, 255, 255, 0]);
        assert!(allows(&network, &address(&[192, 0, 2, 77])));
        assert!(!allows(&network, &address(&[192, 0, 3, 77])));
        // Another kind of name is not limited.
        assert!(NameConstraints { permitted: vec![network], excluded: vec![] }.allow(&[dns("example.com")]));
        // What cannot be compared is not permitted, and neither is it when
        // such names are excluded.
        for (limit, name) in [
            (uri("example.com"), uri("urn:isbn:1")),
            (uri("example.com"), uri("http://192.0.2.1/")),
            (email("example.com"), email("nobody")),
            (GeneralName::Other(0xa0), GeneralName::Other(0xa0)),
        ] {
            assert!(
                !NameConstraints { permitted: vec![limit.clone()], excluded: vec![] }
                    .allow(std::slice::from_ref(&name))
            );
            assert!(!NameConstraints { permitted: vec![], excluded: vec![limit] }.allow(&[name]));
        }
    }

    /// Comparing all pairs would take minutes.
    #[test]
    fn many_names() {
        let names = |start: usize| -> Vec<GeneralName> {
            (start..start + 20_000).map(|i| GeneralName::Dns(format!("host{i}.example.org"))).collect()
        };
        let start = std::time::Instant::now();
        assert!(!NameConstraints { permitted: names(0), excluded: names(50_000) }.allow(&names(0)));
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
        assert!(NameConstraints { permitted: names(0), excluded: names(50_000) }.allow(&names(0)[..20]));
    }

    #[test]
    fn bits() {
        assert_eq!(named_bits(&[7, 0xff]).unwrap(), 0x8000);
        assert_eq!(named_bits(&[0, 1, 2]).unwrap(), 0x0102);
        assert_eq!(named_bits(&[0]).unwrap(), 0);
        assert!(named_bits(&[]).is_err() && named_bits(&[8, 1]).is_err());
    }
}
