//! Telchar: a zero-dependency PDF processing engine written in pure Rust,
//! targeting ISO 32000-2 (PDF 2.0).
//!
//! This facade re-exports the layered crates:
//!
//! - [`syntax`](mod@syntax): objects, lexer, parser, serializer (7.2, 7.3)
//! - [`file`](mod@file): header, cross-reference table, trailer, incremental updates (7.5), encryption (7.6)
//! - [`filters`]: stream filters, Flate compression (7.4)
//! - [`crypto`]: hash functions, AES, RSA, elliptic curves, random numbers
//! - [`pki`]: keys, X.509 certificates, CMS signatures, time-stamps
//! - [`fonts`]: native TrueType font engine: parsing, metrics, subsetting (9)
//! - [`images`]: native image engine: PNG decoding, JPEG inspection (8.9)
//! - [`document`](mod@document): catalog, page tree, content streams, graphics (7.7, 7.8, 8)
//! - [`render`]: pictures of pages (8 to 11)
//!
//! The [guide](mod@guide) shows how to do common tasks.
//!
//! ```
//! use telchar::document::{DocumentBuilder, FillRule, PageBuilder, Rect};
//!
//! let mut doc = DocumentBuilder::new();
//! let mut page = PageBuilder::new(Rect::a4());
//! page.content().fill_rgb(0.1, 0.3, 0.8).ellipse(297.0, 421.0, 150.0, 100.0).fill(FillRule::NonZero);
//! doc.add_page(page)?;
//! let pdf: Vec<u8> = doc.finish()?;
//! assert!(pdf.starts_with(b"%PDF-2.0"));
//! # Ok::<(), telchar::Error>(())
//! ```
#![forbid(unsafe_code)]

pub mod guide {
    #![doc = include_str!("guide.md")]
}

pub use telchar_crypto as crypto;
pub use telchar_document as document;
pub use telchar_file as file;
pub use telchar_filters as filters;
pub use telchar_fonts as fonts;
pub use telchar_images as images;
pub use telchar_pki as pki;
pub use telchar_render as render;
pub use telchar_syntax as syntax;

pub use telchar_syntax::{Error, ErrorKind, Result};

/// Compiles the program in the README.
#[cfg(doctest)]
#[doc = include_str!("../../../README.md")]
struct Readme;
