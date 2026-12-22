#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! What can still be read of damaged data (ISO 32000-2 7.4).

use telchar_filters::{
    DecodeLimits, Level, decode_damaged_data, decode_data, encode_ascii_hex, encode_ascii85, encode_lzw,
    encode_run_length, encode_zlib, filter_pipeline,
};
use telchar_syntax::{ErrorKind, Object, parse_object};

fn decode(filters: &str, data: &[u8]) -> (Vec<u8>, Option<String>) {
    let Object::Dictionary(dict) = parse_object(filters.as_bytes()).unwrap() else { panic!("{filters}") };
    let pipeline = filter_pipeline(&dict).unwrap();
    let limits = DecodeLimits::default();
    let (out, error) = decode_damaged_data(data, &pipeline, &limits);
    // Both ways agree on what is damaged.
    match decode_data(data, &pipeline, &limits) {
        Ok(all) => assert_eq!((&all, &error), (&out, &None)),
        Err(strict) => assert_eq!(Some(&strict), error.as_ref()),
    }
    (out, error.map(|e| e.message))
}

#[test]
fn the_start_of_damaged_data() {
    let text: Vec<u8> = (0..4000_u32).flat_map(|i| format!("{} 0 m ", i * i % 977).into_bytes()).collect();
    let cut = |mut data: Vec<u8>| {
        data.truncate(data.len() / 2);
        data
    };
    let mut hex = encode_ascii_hex(&text);
    let mut base85 = encode_ascii85(&text);
    let mut lzw = encode_lzw(&text);
    let (middle, half) = (hex.len() / 2, base85.len() / 2);
    hex[middle] = b'x';
    base85[half] = 0x7F;
    let third = lzw.len() / 3;
    lzw[third..third + 40].fill(0xFF);
    let run_length = encode_run_length(&text);
    let cases = [
        ("<</Filter/FlateDecode>>", cut(encode_zlib(&text, Level::Default))),
        ("<</Filter/LZWDecode>>", lzw),
        ("<</Filter/ASCIIHexDecode>>", hex),
        ("<</Filter/ASCII85Decode>>", base85),
        ("<</Filter/RunLengthDecode>>", run_length[..run_length.len() / 2].to_vec()),
        ("<</Filter[/ASCII85Decode/FlateDecode]>>", encode_ascii85(&cut(encode_zlib(&text, Level::Default)))),
    ];
    for (filters, data) in cases {
        let (out, error) = decode(filters, &data);
        assert!(error.is_some(), "{filters}");
        let same = out.iter().zip(&text).take_while(|(a, b)| a == b).count();
        assert!(same > 2000, "{filters}: {same} of {}", text.len());
    }
}

#[test]
fn complete_data_with_an_error_at_the_end() {
    let mut zlib = encode_zlib(b"0 0 10 10 re f", Level::Default);
    *zlib.last_mut().unwrap() ^= 1;
    let (out, error) = decode("<</Filter/FlateDecode>>", &zlib);
    assert_eq!(out, b"0 0 10 10 re f");
    assert!(error.unwrap().contains("Adler-32"));
    // One character is left over (7.4.3).
    let mut base85 = encode_ascii85(b"01234567");
    base85.truncate(base85.len() - 2);
    base85.extend_from_slice(b"!~>");
    let (out, error) = decode("<</Filter/ASCII85Decode>>", &base85);
    assert_eq!(out, b"01234567");
    assert!(error.unwrap().contains("only one character"));
}

#[test]
fn rows_with_a_predictor() {
    // The predictor Up: each row adds 1.
    let rows: Vec<u8> = (0..1000).flat_map(|_| [2, 1, 1, 1]).collect();
    let mut data = encode_zlib(&rows, Level::Default);
    let end = data.len() - 1;
    data[end] ^= 1;
    let (out, error) = decode("<</Filter/FlateDecode/DecodeParms<</Predictor 12/Columns 3>>>>", &data);
    assert!(error.is_some());
    assert_eq!((out.len(), &out[..6]), (3000, [1, 1, 1, 2, 2, 2].as_slice()));
}

#[test]
fn nothing_can_be_read() {
    assert_eq!(decode("<</Filter/FlateDecode>>", b"no zlib data").0, b"");
    assert_eq!(decode("<</Filter/Unknown>>", b"data").0, b"");
    assert_eq!(decode("<</Filter/DCTDecode>>", b"data").0, b"");
    let Object::Dictionary(dict) = parse_object(b"<</Filter/FlateDecode>>").unwrap() else { panic!() };
    let limits = DecodeLimits { max_output: 100, ..DecodeLimits::default() };
    let data = encode_zlib(&[0; 5000], Level::Default);
    let (out, error) = decode_damaged_data(&data, &filter_pipeline(&dict).unwrap(), &limits);
    assert!(out.len() <= 100);
    assert_eq!(error.unwrap().kind, ErrorKind::LimitExceeded);
}

/// The rows before one that is damaged remain.
#[test]
fn a_row_with_an_unknown_predictor() {
    let mut rows = [2, 1, 1, 1].repeat(100);
    rows.extend([9, 1, 1, 1, 2, 1, 1, 1]);
    let filter = "<</Filter/FlateDecode/DecodeParms<</Predictor 12/Columns 3>>>>";
    let (out, error) = decode(filter, &encode_zlib(&rows, Level::Default));
    assert!(error.unwrap().contains("tag 9"));
    assert_eq!((out.len(), &out[297..]), (300, [100, 100, 100].as_slice()));
}

/// Filters after another one stop at the limit too, and not behind their data,
/// which can be 64 times as long.
#[test]
fn the_limit_applies_to_every_filter() {
    let limits = DecodeLimits { max_output: 1000, ..DecodeLimits::default() };
    for (filter, data) in [("RunLengthDecode", [129, 0].repeat(400)), ("ASCII85Decode", b"z".repeat(900))] {
        let dict = format!("<</Filter[/FlateDecode/{filter}]>>");
        let Object::Dictionary(dict) = parse_object(dict.as_bytes()).unwrap() else { panic!() };
        let (pipeline, data) = (filter_pipeline(&dict).unwrap(), encode_zlib(&data, Level::Default));
        assert_eq!(decode_data(&data, &pipeline, &limits).unwrap_err().kind, ErrorKind::LimitExceeded, "{filter}");
        let (out, error) = decode_damaged_data(&data, &pipeline, &limits);
        assert!((800..=1000).contains(&out.len()), "{filter}: {}", out.len());
        assert_eq!(error.unwrap().kind, ErrorKind::LimitExceeded);
    }
}
