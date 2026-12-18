//! The extensions dictionary (ISO 32000-2 7.12), for developers and for ISO
//! technical specifications that extend PDF 2.0.

use crate::header::Version;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, Name, Object, PdfString, Result, decode_text_string, encode_text_string,
};

fn err(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, message)
}

/// An extension of PDF by a developer (Table 49).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeveloperExtension {
    /// The prefix of the developer: four characters, which should be
    /// registered (Annex E).
    pub prefix: String,
    /// The version of PDF that is extended (`BaseVersion`).
    pub base_version: Version,
    /// The number of the extension (`ExtensionLevel`).
    pub level: i64,
    /// Where the extension is documented. Required from PDF 2.0 on; earlier
    /// files do not have it.
    pub url: String,
    /// More about the revision of the extension (PDF 2.0).
    pub revision: Option<String>,
}

impl DeveloperExtension {
    /// An extension without information about its revision.
    #[must_use]
    pub fn new(prefix: impl Into<String>, base_version: Version, level: i64, url: impl Into<String>) -> Self {
        Self { prefix: prefix.into(), base_version, level, url: url.into(), revision: None }
    }

    /// Adds the extension to the catalog of a document of the given
    /// version, unless it is there already.
    pub fn declare(&self, catalog: &mut Dictionary, version: Version) -> Result<()> {
        if self.prefix.len() != 4 || !self.prefix.bytes().all(|b| b.is_ascii_graphic()) || self.prefix == "Type" {
            return Err(err(format!("'{}' is not a developer prefix of four characters (Annex E)", self.prefix)));
        }
        if self.base_version > version {
            let message = format!("an extension of PDF {} cannot be in a file of PDF {version}", self.base_version);
            return Err(err(message + " (7.12.4)"));
        }
        let is_new = version >= Version::PDF_2_0;
        if is_new && (self.url.is_empty() || !self.url.is_ascii()) {
            return Err(err("an extension needs a URL in ASCII (Table 49)"));
        }
        if !is_new && self.revision.is_some() {
            return Err(err("the revision of an extension requires PDF 2.0 (Table 49)"));
        }
        let mut extensions = match catalog.get("Extensions") {
            None => Dictionary::new().with("Type", Object::name("Extensions")),
            Some(Object::Dictionary(d)) => d.clone(),
            Some(_) => return Err(err("the catalog's Extensions shall be a direct dictionary (7.12.1)")),
        };
        let mut entry = Dictionary::new()
            .with("Type", Object::name("DeveloperExtensions"))
            .with("BaseVersion", Name::new(self.base_version.to_string().into_bytes())?)
            .with("ExtensionLevel", self.level);
        if is_new {
            entry.set("URL", PdfString::literal(self.url.as_bytes().to_vec()));
        }
        if let Some(revision) = &self.revision {
            entry.set("ExtensionRevision", encode_text_string(revision));
        }
        let entry = Object::Dictionary(entry);
        let value = match extensions.get(&self.prefix) {
            None => entry,
            Some(Object::Array(entries)) if entries.contains(&entry) => return Ok(()),
            Some(existing) if *existing == entry => return Ok(()),
            Some(_) if !is_new => {
                return Err(err("several extensions of one developer require PDF 2.0 (Table 48)"));
            }
            Some(Object::Array(entries)) => Object::Array([entries.as_slice(), &[entry]].concat()),
            Some(existing) => Object::Array(vec![existing.clone(), entry]),
        };
        extensions.insert(Name::new(self.prefix.as_bytes().to_vec())?, value);
        catalog.set("Extensions", extensions);
        Ok(())
    }

    /// Reads the value of `Extensions`. `resolve` follows references, which
    /// are not allowed here, but occur.
    pub fn read(extensions: &Object, resolve: &dyn Fn(&Object) -> Result<Object>) -> Result<Vec<Self>> {
        let extensions = match extensions {
            Object::Null => return Ok(Vec::new()),
            Object::Dictionary(d) => d,
            _ => return Err(err("Extensions shall be a dictionary (7.12.1)")),
        };
        let mut out = Vec::new();
        for (prefix, value) in extensions.iter() {
            let name = String::from_utf8_lossy(prefix.as_bytes()).into_owned();
            let entries = match resolve(value)? {
                Object::Name(n) if *prefix == "Type" && n == "Extensions" => continue,
                Object::Array(items) => items,
                other => vec![other],
            };
            for entry in &entries {
                let wrong = |what: &str| err(format!("{what} of the extensions of {name} (Table 49)"));
                let Object::Dictionary(d) = resolve(entry)? else { return Err(wrong("the type")) };
                let get = |key: &str| d.get(key).map_or(Ok(Object::Null), resolve);
                if !matches!(get("Type")?, Object::Null) && !d.has_type("DeveloperExtensions") {
                    return Err(wrong("Type"));
                }
                let text = |key: &str| match get(key)? {
                    Object::Null => Ok(None),
                    Object::String(s) => Ok(Some(decode_text_string(s.as_bytes())?.text)),
                    _ => Err(wrong(key)),
                };
                let base = get("BaseVersion")?;
                let base = base.as_name().and_then(|n| Version::parse(n.as_bytes()).ok());
                out.push(Self {
                    prefix: name.clone(),
                    base_version: base.ok_or_else(|| wrong("BaseVersion"))?,
                    level: get("ExtensionLevel")?.as_integer().ok_or_else(|| wrong("ExtensionLevel"))?,
                    url: text("URL")?.unwrap_or_default(),
                    revision: text("ExtensionRevision")?,
                });
            }
        }
        Ok(out)
    }
}

/// An extension of PDF 2.0 that ISO published as a technical specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum IsoExtension {
    /// ISO/TS 32001: SHA-3 and SHAKE256.
    HashAlgorithms,
    /// ISO/TS 32002: signatures with elliptic curves.
    EllipticCurves,
    /// ISO/TS 32003: AES-GCM.
    AesGcm,
    /// ISO/TS 32004: integrity protection of encrypted files.
    IntegrityProtection,
}

impl IsoExtension {
    /// Level, revision and number in the address of the publisher.
    const fn entry(self) -> (i64, &'static str, u32) {
        match self {
            Self::HashAlgorithms => (32001, ":2022", 45874),
            Self::EllipticCurves => (32002, ":2022", 45875),
            Self::AesGcm => (32003, ":2023", 45876),
            Self::IntegrityProtection => (32004, ":2024", 45877),
        }
    }

    /// Whether the catalog declares the extension.
    #[must_use]
    pub fn is_declared(self, catalog: &Dictionary) -> bool {
        let level = self.entry().0;
        let matches = |o: &Object| o.as_dictionary().is_some_and(|d| d.get_integer("ExtensionLevel") == Some(level));
        match catalog.get_dictionary("Extensions").and_then(|e| e.get("ISO_")) {
            Some(Object::Array(items)) => items.iter().any(matches),
            Some(other) => matches(other),
            None => false,
        }
    }

    /// Adds the developer extensions dictionary to the catalog unless it is
    /// there already. Returns whether the catalog was changed.
    pub fn declare(self, catalog: &mut Dictionary) -> Result<bool> {
        if self.is_declared(catalog) {
            return Ok(false);
        }
        let mut extensions = match catalog.remove(b"Extensions") {
            None => Dictionary::new().with("Type", Object::name("Extensions")),
            Some(Object::Dictionary(d)) => d,
            Some(_) => {
                return Err(Error::new(
                    ErrorKind::InvalidDocument,
                    "the catalog's Extensions shall be a direct dictionary (7.12.1)",
                ));
            }
        };
        let mut entries = match extensions.remove(b"ISO_") {
            None => Vec::new(),
            Some(Object::Array(items)) => items,
            Some(other) => vec![other],
        };
        let (level, revision, page) = self.entry();
        entries.push(
            Dictionary::new()
                .with("Type", Object::name("DeveloperExtensions"))
                .with("BaseVersion", Object::name("2.0"))
                .with("ExtensionLevel", level)
                .with("ExtensionRevision", PdfString::literal(revision))
                .with("URL", PdfString::literal(format!("https://www.iso.org/standard/{page}.html")))
                .into(),
        );
        extensions.set("ISO_", Object::Array(entries));
        catalog.set("Extensions", extensions);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_of_developers() {
        let read = |catalog: &Dictionary| {
            DeveloperExtension::read(catalog.get("Extensions").unwrap(), &|o| Ok(o.clone())).unwrap()
        };
        let mut catalog = Dictionary::new();
        let first = DeveloperExtension::new("ACME", Version::PDF_1_7, 3, "https://example.org/3");
        let mut second = DeveloperExtension::new("ACME", Version::PDF_2_0, 4, "https://example.org/4");
        second.revision = Some("\u{e4}".into());
        for extension in [&first, &first, &second, &second] {
            extension.declare(&mut catalog, Version::PDF_2_0).unwrap();
        }
        IsoExtension::AesGcm.declare(&mut catalog).unwrap();
        let all = read(&catalog);
        assert_eq!(all[..2], [first.clone(), second.clone()]);
        assert_eq!((all.len(), all[2].prefix.as_str(), all[2].level), (3, "ISO_", 32003));
        // Before PDF 2.0.
        let mut old = Dictionary::new();
        first.declare(&mut old, Version::PDF_1_7).unwrap();
        assert_eq!(read(&old), [DeveloperExtension { url: String::new(), ..first.clone() }]);
        assert!(DeveloperExtension { level: 4, ..first.clone() }.declare(&mut old, Version::PDF_1_7).is_err());
        assert!(second.declare(&mut old, Version::PDF_1_7).is_err());
        for wrong in [
            DeveloperExtension { prefix: "ACMEX".into(), ..first.clone() },
            DeveloperExtension { prefix: "Type".into(), ..first.clone() },
            DeveloperExtension { url: String::new(), ..first.clone() },
        ] {
            assert!(wrong.declare(&mut Dictionary::new(), Version::PDF_2_0).is_err(), "{wrong:?}");
        }
        assert!(first.declare(&mut Dictionary::new().with("Extensions", 1), Version::PDF_2_0).is_err());
    }

    #[test]
    fn invalid_extensions() {
        for wrong in [
            "1",
            "<</ACME 1>>",
            "<</ACME<</BaseVersion 1.7/ExtensionLevel 1>>>>",
            "<</ACME<</BaseVersion/1.7>>>>",
            "<</ACME[<</BaseVersion/1.7/ExtensionLevel 1/URL 1>>]>>",
            "<</ACME<</Type/X/BaseVersion/1.7/ExtensionLevel 1>>>>",
            "<</Type/X>>",
        ] {
            let object = telchar_syntax::parse_object(wrong.as_bytes()).unwrap();
            assert!(DeveloperExtension::read(&object, &|o| Ok(o.clone())).is_err(), "{wrong}");
        }
        assert_eq!(DeveloperExtension::read(&Object::Null, &|o| Ok(o.clone())).unwrap(), []);
    }

    #[test]
    fn declarations_are_added_once() {
        let mut catalog = Dictionary::new();
        assert!(IsoExtension::AesGcm.declare(&mut catalog).unwrap());
        assert!(!IsoExtension::AesGcm.declare(&mut catalog).unwrap());
        assert!(IsoExtension::EllipticCurves.declare(&mut catalog).unwrap());
        assert!(!IsoExtension::HashAlgorithms.is_declared(&catalog));
        let entries = catalog.get_dictionary("Extensions").unwrap().get_array("ISO_").unwrap();
        assert_eq!(entries.len(), 2);
        // Other extensions stay.
        let other = Dictionary::new().with("BaseVersion", Object::name("2.0")).with("ExtensionLevel", 24064);
        let mut catalog = Dictionary::new().with("Extensions", Dictionary::new().with("ISO_", other));
        assert!(IsoExtension::AesGcm.declare(&mut catalog).unwrap());
        assert_eq!(catalog.get_dictionary("Extensions").unwrap().get_array("ISO_").unwrap().len(), 2);
        assert!(IsoExtension::AesGcm.declare(&mut Dictionary::new().with("Extensions", 1)).is_err());
    }
}
