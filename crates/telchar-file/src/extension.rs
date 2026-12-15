//! The extensions dictionary (ISO 32000-2 7.12) for ISO technical
//! specifications that extend PDF 2.0.

use telchar_syntax::{Dictionary, Error, ErrorKind, Object, PdfString, Result};

/// An extension of PDF 2.0 that ISO published as a technical specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
