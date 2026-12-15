//! Telchar's native font engine: TrueType/OpenType (glyf and CFF) parsing, metrics,
//! character-to-glyph mapping, embedding permissions and subsetting, with no
//! external dependencies (ADR 0001).
//!
//! ```no_run
//! use telchar_fonts::Font;
//!
//! let font = Font::parse(std::fs::read("Inter-Regular.ttf").unwrap()).unwrap();
//! let width_units = font.text_advance("Hello");
//! let points = width_units as f64 * 12.0 / f64::from(font.metrics().units_per_em);
//! # let _ = points;
//! ```
#![forbid(unsafe_code)]

pub mod cff;
mod charstring;
pub mod font;
pub mod kerning;
mod layout;
mod reader;
pub mod subset;
mod vertical;

pub use cff::Cff;
pub use font::{Font, FontMetrics, Outlines, Permissions, TableRecord};
pub use kerning::Kerning;
pub use subset::{checksum, glyph_closure, subset, subset_with_cmap};
