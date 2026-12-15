//! Stream decoding entry point (ISO 32000-2 7.4).

use telchar_filters::DecodeLimits;
use telchar_syntax::{Result, Stream};

/// Returns the decoded data of `stream` using the default [`DecodeLimits`].
pub fn decode_stream(stream: &Stream) -> Result<Vec<u8>> {
    telchar_filters::decode_stream(stream, &DecodeLimits::default())
}
