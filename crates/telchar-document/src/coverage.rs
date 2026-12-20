//! Which pixels an area covers, and how colours are mixed. This is for the crate `telchar-render`, and no
//! part of the API: it can change at any time.

#![allow(missing_docs, missing_debug_implementations, clippy::must_use_candidate, clippy::missing_panics_doc)]

pub mod blend;
pub mod path;
pub mod raster;
pub mod stroke;
