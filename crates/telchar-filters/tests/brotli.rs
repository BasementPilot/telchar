#![allow(clippy::unwrap_used, missing_docs)]
//! Brotli data that the library of its authors has packed
//! (`tools/make_brotli_data.py`).

use telchar_filters::decode_brotli;
use telchar_syntax::ErrorKind;

fn data(name: &str) -> Vec<u8> {
    let path = format!("{}/../../tests/fixtures/brotli/{name}.br", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(path).unwrap()
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg()))
    })
}

#[test]
fn data_of_the_library() {
    // Sizes and sums of the original data, which the tool prints.
    for (name, size, sum) in [
        ("text", 19116, 1_746_405_300),
        ("binary", 26000, 125_609_095),
        ("empty", 0, 0),
        ("zeros", 70000, 2_796_144_860),
        ("short", 5, 4_157_704_578),
    ] {
        let decoded = decode_brotli(&data(name), 100_000).unwrap();
        assert_eq!((decoded.len(), crc32(&decoded)), (size, sum), "{name}");
    }
}

#[test]
fn words_of_the_dictionary() {
    // "text" refers to them; nothing in the data themselves has these letters.
    let decoded = decode_brotli(&data("text"), 100_000).unwrap();
    assert!(decoded.windows(12).any(|part| part == b"<div class=\""));
}

#[test]
fn the_limit_is_exact() {
    for (name, size) in [("text", 19116), ("zeros", 70000)] {
        assert!(decode_brotli(&data(name), size).is_ok());
        assert_eq!(decode_brotli(&data(name), size - 1).unwrap_err().kind, ErrorKind::LimitExceeded);
    }
}

#[test]
fn shortened_data_are_errors() {
    for name in ["text", "binary", "zeros", "short"] {
        let data = data(name);
        for end in (0..data.len()).step_by(data.len().div_ceil(300)) {
            assert!(decode_brotli(&data[..end], 100_000).is_err(), "{name} {end}");
        }
    }
}

#[test]
fn damaged_data_do_not_panic() {
    for name in ["text", "binary", "zeros"] {
        let data = data(name);
        for i in 0..500 {
            let mut damaged = data.clone();
            let at = i * 7919 % data.len();
            damaged[at] ^= 1 << (i % 8);
            if let Ok(decoded) = decode_brotli(&damaged, 100_000) {
                assert!(decoded.len() <= 100_000);
            }
        }
    }
}
