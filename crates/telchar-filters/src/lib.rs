//! PDF stream filters (ISO 32000-2:2020 7.4), implemented natively:
//! ASCIIHexDecode, ASCII85Decode, LZWDecode, FlateDecode (RFC 1950/1951
//! inflate and deflate), RunLengthDecode and the TIFF/PNG predictors, and for
//! images CCITTFaxDecode, JBIG2Decode, DCTDecode (JPEG) and JPXDecode (JPEG 2000).
//! [`decode_brotli`] is for web fonts; PDF has no filter for it.
//!
//! ```
//! use telchar_filters::{DecodeLimits, decode_stream, flate_stream};
//! use telchar_syntax::Dictionary;
//!
//! let content = b"0 0 m 100 100 l S\n".repeat(100);
//! let stream = flate_stream(Dictionary::new(), &content);
//! assert!(stream.data.len() < content.len());
//! assert_eq!(decode_stream(&stream, &DecodeLimits::default()).unwrap(), content);
//! ```
#![forbid(unsafe_code)]

pub mod ascii;
mod bits;
pub mod brotli;
pub mod ccitt;
mod ccitt_tables;
pub mod chain;
pub mod dct;
pub mod deflate;
pub mod inflate;
pub mod jbig2;
pub mod jpeg_encoder;
pub mod jpx;
pub mod lzw;
mod mq;
pub mod predictor;
pub mod run_length;

pub use ascii::{decode_ascii_hex, decode_ascii85, encode_ascii_hex, encode_ascii85};
pub use brotli::decode_brotli;
pub use ccitt::{CcittParams, decode_ccitt, encode_ccitt};
pub use chain::{
    DecodeLimits, FilterSpec, decode_damaged_data, decode_data, decode_stream, filter_pipeline, flate_stream,
    is_image_filter,
};
pub use dct::{JpegSamples, decode_jpeg, jpeg_color_transform};
pub use deflate::{Level, deflate, encode_zlib};
pub use inflate::{adler32, decode_zlib, inflate};
pub use jbig2::{Jbig2Image, decode_jbig2};
pub use jpeg_encoder::{JpegOptions, encode_jpeg};
pub use jpx::{JpxChannel, JpxChannelKind, JpxColorSpace, JpxImage, JpxSamples, decode_jpx, jp2_from_codestream};
pub use lzw::{decode_lzw, encode_lzw};
pub use predictor::{PredictorParams, decode_predictor, encode_png};
pub use run_length::{decode_run_length, encode_run_length};
