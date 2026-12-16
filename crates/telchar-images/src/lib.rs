//! Telchar's native image engine (ADR 0001): PNG decoding, JPEG
//! inspection for DCTDecode pass-through, and image samples in the layout
//! of PDF image XObjects (ISO 32000-2 8.9).
#![forbid(unsafe_code)]

pub mod image;
pub mod jpeg;
pub mod png;
mod png_writer;
pub mod stencil;

pub use image::{ColorChunks, ColorSpace, Image, read_sample, row_bytes, write_sample};
pub use jpeg::{JpegInfo, inspect_jpeg, is_jpeg};
pub use png::{crc32, decode_png, is_png};
pub use png_writer::{PngColor, encode_png};
pub use stencil::StencilMask;

/// Default limit on decoded pixels (width x height): 256 megapixels.
pub const DEFAULT_MAX_PIXELS: u64 = 256 * 1024 * 1024;
