//! PDF file structure (ISO 32000-2:2020 clause 7.5): header, body,
//! cross-reference table, trailer and incremental updates, plus file
//! identifiers (14.4).
//!
//! ```
//! use telchar_file::{FileWriter, PdfFile, TrailerInfo, Version, check_file};
//! use telchar_syntax::{Dictionary, Object};
//!
//! let mut w = FileWriter::new(Version::PDF_2_0);
//! let pages = w.reserve();
//! let root = w.add(Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", pages));
//! w.set(pages, Dictionary::new().with("Type", Object::name("Pages")).with("Kids", Object::Array(vec![])).with("Count", 0)).unwrap();
//! let bytes = w.write(&TrailerInfo { root, info: None }).unwrap();
//!
//! let file = PdfFile::parse(&bytes).unwrap();
//! assert_eq!(file.root().unwrap(), root);
//! assert!(check_file(&file).is_empty());
//! ```
#![forbid(unsafe_code)]

pub mod check;
pub mod extension;
pub mod fdf;
pub mod header;
mod hints;
mod hybrid;
mod identity;
pub mod integrity;
mod linearize;
pub mod linearized;
pub mod public_key;
pub mod reader;
pub mod repair;
pub mod security;
pub mod writer;
pub mod xref;

pub use telchar_crypto::{Hash, Random, md5};
pub use telchar_pki as pki;

pub use check::{Diagnostic, check_file};
pub use extension::{DeveloperExtension, IsoExtension};
pub use fdf::FdfFile;
pub use header::{Header, Version, parse_header};
pub use identity::ObjectKey;
pub use integrity::{ByteRange, UnsignedFile};
pub use linearized::Linearization;
pub use public_key::RecipientRights;
pub use reader::{FileForThread, PdfFile, Section, SectionKind, parse_startxref};
pub use repair::{Repaired, repair, repair_with_recipient};
pub use security::{
    Access, CryptMethod, Encryption, EncryptionAlgorithm, EncryptionInfo, Permissions, SecurityHandler,
};
pub use writer::{FileWriter, IncrementalUpdate, OBJECTS_PER_STREAM, TrailerInfo, XrefMode};
pub use xref::{XrefEntry, XrefSection, XrefStreamLayout};
