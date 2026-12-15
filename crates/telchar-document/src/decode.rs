//! Stream decoding entry point (ISO 32000-2 7.4).

use telchar_syntax::{Error, Result, Stream};

/// Returns the decoded data of `stream`.
///
/// Streams without filters are returned unchanged. External streams (`F`)
/// and filtered streams raise [`telchar_syntax::ErrorKind::Unsupported`]
/// until the filter milestone is complete.
pub fn decode_stream(stream: &Stream) -> Result<Vec<u8>> {
    if stream.is_external() {
        return Err(Error::unsupported("7.3.8.1", "streams with external data (F) are not supported"));
    }
    if stream.has_filter() {
        return Err(Error::unsupported("7.4", "stream filters are not supported yet"));
    }
    Ok(stream.data.clone())
}
