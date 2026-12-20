//! Telchar is a zero-dependency PDF 2.0 engine (ISO 32000-2) in pure, safe Rust.
//! It writes, reads, changes, signs, checks and renders PDF files, also as PDF/A,
//! PDF/UA, PDF/X and ZUGFeRD.
//!
//! This facade re-exports the layered crates:
//!
//! - [`syntax`](mod@syntax): objects, lexer, parser, serializer (7.2, 7.3)
//! - [`file`](mod@file): file structure, incremental updates, encryption, linearization, repair (7.5, 7.6)
//! - [`filters`]: compression and image filters (7.4)
//! - [`crypto`]: hash functions, AES, RSA, elliptic curves, random numbers
//! - [`pki`]: keys, X.509 certificates, CMS signatures, time-stamps
//! - [`fonts`]: font engine: parsing, metrics, shaping, subsetting (9)
//! - [`images`]: PNG, JPEG, WebP, TIFF, GIF and BMP images (8.9)
//! - [`barcodes`]: QR codes, Data Matrix, PDF417 and Aztec codes, barcodes, codes for payments
//! - [`document`](mod@document): pages, text, graphics, forms, annotations, tags, signatures, PDF/A, PDF/UA, PDF/X (7 to 14)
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

pub use telchar_barcodes as barcodes;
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
