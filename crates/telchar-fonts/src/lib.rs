//! Telchar's native font engine: TrueType, OpenType (glyf, CFF and CFF2),
//! variable, CFF and Type 1 fonts, web fonts (WOFF, WOFF2); metrics, character-to-glyph mapping,
//! embedding permissions and subsetting, with no external dependencies
//! (ADR 0001, 0031, 0054).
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

pub mod bidi;
mod bidi_data;
pub mod cff;
mod cff2;
mod charstring;
pub mod color;
mod combining;
pub mod embedded;
pub mod embedded_subset;
pub mod font;
mod glyf;
pub mod glyph_name;
mod joining;
pub mod kerning;
mod layout;
pub mod outline;
mod reader;
pub mod shape;
pub mod subset;
mod syllabic;
mod type1;
mod variation;
mod vertical;
mod web_font;

pub use cff::Cff;
pub use embedded::{EmbeddedOutlines, EmbeddedProgram};
pub use embedded_subset::{GlyphLookup, subset_embedded};
pub use font::{Font, FontMetrics, Outlines, Permissions, TableRecord};
pub use kerning::Kerning;
pub use outline::{Outline, Segment};
pub use shape::{
    Cluster, Need, Placement, ShapedRun, Shaping, ShownGlyph, is_combining_mark, is_invisible, is_variation_selector,
};
pub use subset::{
    checksum, glyph_closure, open_type_with_names, subset, subset_with_cmap, subset_with_codes, subset_with_layout,
};
pub use variation::{Axis, NamedInstance};
