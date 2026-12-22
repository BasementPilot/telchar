//! Filter pipelines (7.3.8.2 Table 5, 7.4.1 Table 6).

use crate::ascii::{ascii_hex_into, ascii85_into, decode_ascii_hex};
use crate::ccitt::{CcittParams, decode_ccitt};
use crate::dct::{decode_jpeg, jpeg_color_transform};
use crate::deflate::{Level, encode_zlib};
use crate::inflate::{decode_zlib, zlib_into};
use crate::jbig2::decode_jbig2;
use crate::jpx::decode_jpx;
use crate::lzw::{decode_lzw, lzw_into};
use crate::predictor::{PredictorParams, decode_predictor, predictor_into};
use crate::run_length::run_length_into;
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, Result, Stream};

/// Resource limits for decoding untrusted data.
#[derive(Debug, Clone, Copy)]
pub struct DecodeLimits {
    /// Maximum decoded size of one stream, in bytes (guards against
    /// decompression bombs).
    pub max_output: usize,
    /// Maximum number of filters in one pipeline.
    pub max_filters: usize,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self { max_output: 512 * 1024 * 1024, max_filters: 8 }
    }
}

/// One filter of a pipeline with its parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct FilterSpec {
    /// The filter name, for example `FlateDecode`.
    pub name: Name,
    /// The parameter dictionary, if any.
    pub params: Option<Dictionary>,
    /// For JBIG2Decode: the decoded data of the stream `JBIG2Globals`, if
    /// the parameters refer to one (Table 12). [`filter_pipeline`] cannot follow
    /// the reference and leaves this empty.
    pub globals: Option<Vec<u8>>,
}

/// Reads `Filter` and `DecodeParms` (Table 5) into a pipeline, in the order
/// the filters are applied when decoding.
pub fn filter_pipeline(dict: &Dictionary) -> Result<Vec<FilterSpec>> {
    let names: Vec<Name> = match dict.get("Filter") {
        None => return Ok(Vec::new()),
        Some(Object::Name(n)) => vec![n.clone()],
        Some(Object::Array(items)) => items
            .iter()
            .map(|o| o.as_name().cloned().ok_or_else(|| bad("Filter array elements shall be names")))
            .collect::<Result<_>>()?,
        Some(_) => return Err(bad("Filter shall be a name or an array of names")),
    };
    let params: Vec<Option<Dictionary>> = match dict.get("DecodeParms") {
        None => vec![None; names.len()],
        Some(Object::Dictionary(d)) if names.len() == 1 => vec![Some(d.clone())],
        Some(Object::Array(items)) if items.len() == names.len() => items
            .iter()
            .map(|o| match o {
                Object::Null => Ok(None),
                Object::Dictionary(d) => Ok(Some(d.clone())),
                _ => Err(bad("DecodeParms array elements shall be dictionaries or null")),
            })
            .collect::<Result<_>>()?,
        Some(_) => return Err(bad("DecodeParms shall match Filter: one dictionary or an array of the same length")),
    };
    Ok(names.into_iter().zip(params).map(|(name, params)| FilterSpec { name, params, globals: None }).collect())
}

fn bad(message: &str) -> Error {
    Error::new(ErrorKind::InvalidStream, message)
}

/// Decodes a stream's data through its whole filter pipeline.
///
/// Callers that only pass image data through should check
/// [`is_image_filter`] first. JBIG2 data with global segments need [`decode_data`], which can be given these. External streams
/// (`F`) are not supported.
pub fn decode_stream(stream: &Stream, limits: &DecodeLimits) -> Result<Vec<u8>> {
    if stream.is_external() {
        return Err(Error::unsupported("7.3.8.1", "streams with external data (F) are not supported"));
    }
    decode_data(&stream.data, &filter_pipeline(&stream.dict)?, limits)
}

/// Decodes `data` through `pipeline`.
pub fn decode_data(data: &[u8], pipeline: &[FilterSpec], limits: &DecodeLimits) -> Result<Vec<u8>> {
    if pipeline.len() > limits.max_filters {
        return Err(Error::new(ErrorKind::LimitExceeded, "too many filters in one stream"));
    }
    let mut current = data.to_vec();
    for spec in pipeline {
        current = decode_one(&current, spec, limits)?;
        if current.len() > limits.max_output {
            return Err(Error::new(ErrorKind::LimitExceeded, "decoded stream exceeds the size limit"));
        }
    }
    Ok(current)
}

/// Decodes `data` through `pipeline` as far as possible, for showing damaged
/// files. The error says why the result is incomplete, or that a checksum is
/// wrong. Data of image filters are complete or missing.
#[must_use]
pub fn decode_damaged_data(data: &[u8], pipeline: &[FilterSpec], limits: &DecodeLimits) -> (Vec<u8>, Option<Error>) {
    if pipeline.len() > limits.max_filters {
        return (Vec::new(), Some(Error::new(ErrorKind::LimitExceeded, "too many filters in one stream")));
    }
    let mut current = data.to_vec();
    let mut first = None;
    for spec in pipeline {
        current = match decode_one(&current, spec, limits) {
            Ok(next) => next,
            Err(error) => {
                first.get_or_insert(error);
                decode_start(&current, spec, limits)
            }
        };
        if current.len() > limits.max_output {
            return (Vec::new(), Some(Error::new(ErrorKind::LimitExceeded, "decoded stream exceeds the size limit")));
        }
    }
    (current, first)
}

/// What comes before the error in the data of a filter.
fn decode_start(data: &[u8], spec: &FilterSpec, limits: &DecodeLimits) -> Vec<u8> {
    let params = spec.params.as_ref();
    let mut out = Vec::new();
    // The errors are known.
    let _ = match spec.name.as_bytes() {
        b"ASCIIHexDecode" => ascii_hex_into(data, &mut out),
        b"ASCII85Decode" => ascii85_into(data, limits.max_output, &mut out),
        b"RunLengthDecode" => run_length_into(data, limits.max_output, &mut out),
        b"FlateDecode" => zlib_into(data, limits.max_output, &mut out),
        b"LZWDecode" => {
            let early = params.and_then(|d| d.get("EarlyChange")) != Some(&Object::Integer(0));
            lzw_into(data, early, limits.max_output, &mut out)
        }
        _ => return out,
    };
    if !matches!(spec.name.as_bytes(), b"FlateDecode" | b"LZWDecode") {
        return out;
    }
    let mut rows = Vec::new();
    let _ = PredictorParams::from_dict(params).and_then(|p| predictor_into(&out, &p, &mut rows));
    rows
}

fn decode_one(data: &[u8], spec: &FilterSpec, limits: &DecodeLimits) -> Result<Vec<u8>> {
    let params = spec.params.as_ref();
    match spec.name.as_bytes() {
        b"ASCIIHexDecode" => decode_ascii_hex(data),
        b"ASCII85Decode" => {
            let mut out = Vec::new();
            ascii85_into(data, limits.max_output, &mut out).map(|()| out)
        }
        b"RunLengthDecode" => {
            let mut out = Vec::new();
            run_length_into(data, limits.max_output, &mut out).map(|()| out)
        }
        b"FlateDecode" => {
            let p = PredictorParams::from_dict(params)?;
            decode_predictor(&decode_zlib(data, limits.max_output)?, &p)
        }
        b"LZWDecode" => {
            let p = PredictorParams::from_dict(params)?;
            let early = match params.and_then(|d| d.get("EarlyChange")) {
                None => true,
                Some(Object::Integer(0)) => false,
                Some(Object::Integer(1)) => true,
                Some(_) => return Err(bad("EarlyChange shall be 0 or 1")),
            };
            decode_predictor(&decode_lzw(data, early, limits.max_output)?, &p)
        }
        b"DCTDecode" => Ok(decode_jpeg(data, jpeg_color_transform(params)?, limits.max_output)?.samples),
        b"JPXDecode" => decode_jpx(data, limits.max_output),
        b"JBIG2Decode" => {
            let refers = params.and_then(|d| d.get("JBIG2Globals")).is_some_and(|o| *o != Object::Null);
            if refers && spec.globals.is_none() {
                return Err(bad("the stream JBIG2Globals is needed to decode JBIG2 data (Table 12)"));
            }
            decode_jbig2(data, spec.globals.as_deref(), limits.max_output)
        }
        b"CCITTFaxDecode" => decode_ccitt(data, &CcittParams::from_dict(params)?, limits.max_output),
        // The file layer decrypts streams and removes other crypt filters
        // than Identity, which passes data through (Table 26).
        b"Crypt" => match params.and_then(|d| d.get_name("Name")) {
            Some(name) if *name != "Identity" => Err(bad("the stream is still encrypted (7.4.10)")),
            _ => Ok(data.to_vec()),
        },
        // Abbreviations are valid only in inline images (8.9.7, Table 92).
        other => Err(Error::new(
            ErrorKind::InvalidStream,
            format!("unknown stream filter /{}", String::from_utf8_lossy(other)),
        )),
    }
}

/// Whether `name` is a filter that produces image samples and is typically
/// passed through rather than decoded (7.4.6-7.4.9).
#[must_use]
pub fn is_image_filter(name: &Name) -> bool {
    matches!(name.as_bytes(), b"DCTDecode" | b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode")
}

/// Builds a FlateDecode stream from unencoded data, keeping the data
/// unencoded when compression would not make it smaller.
#[must_use]
pub fn flate_stream(mut dict: Dictionary, data: &[u8]) -> Stream {
    let compressed = encode_zlib(data, Level::Default);
    if compressed.len() < data.len() {
        dict.set("Filter", Object::name("FlateDecode"));
        Stream::new(dict, compressed)
    } else {
        Stream::new(dict, data.to_vec())
    }
}
