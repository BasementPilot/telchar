//! Fax data (ISO 32000-2 7.4.6): files written by libtiff
//! (`tools/make_fax_fixtures.py`), the examples of T.4 and own data.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_filters::{CcittParams, DecodeLimits, decode_ccitt, decode_stream, encode_ccitt};
use telchar_syntax::{Dictionary, ErrorKind, Object, Stream};

const LIMIT: usize = 1 << 20;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fax/{name}.bin", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn params(k: i32, end_of_line: bool, byte_align: bool) -> CcittParams {
    CcittParams { k, end_of_line, byte_align, columns: 2700, black_is_1: true, ..Default::default() }
}

/// Bits written as 0 and 1; other characters are ignored.
fn bits(text: &str) -> Vec<u8> {
    let bits: Vec<u8> = text.bytes().filter(|b| matches!(b, b'0' | b'1')).map(|b| b - b'0').collect();
    bits.chunks(8).map(|c| c.iter().enumerate().fold(0, |byte, (i, bit)| byte | bit << (7 - i))).collect()
}

#[test]
fn data_of_libtiff() {
    let pixels = fixture("pixels");
    for (name, k, end_of_line, byte_align) in [
        ("group4", -1, false, false),
        ("group3-1d-eol", 0, true, false),
        ("group3-2d-eol", 4, true, false),
        ("group3-1d-eol-aligned", 0, true, true),
        ("group3-2d-eol-aligned", 4, true, true),
        ("huffman-aligned", 0, false, true),
    ] {
        let params = params(k, end_of_line, byte_align);
        assert!(decode_ccitt(&fixture(name), &params, LIMIT).unwrap() == pixels, "{name}");
        let rows = CcittParams { rows: 40, end_of_block: false, ..params };
        assert!(decode_ccitt(&fixture(name), &rows, LIMIT).unwrap() == pixels, "{name}");
    }
    // End-of-line patterns are accepted without being announced.
    for (name, k) in [("group3-1d-eol", 0), ("group3-2d-eol", 1)] {
        assert!(decode_ccitt(&fixture(name), &params(k, false, false), LIMIT).unwrap() == pixels, "{name}");
    }
    // Group 4 leaves no choice about the codes.
    let data = encode_ccitt(&pixels, &params(-1, false, false)).unwrap();
    assert!(data == fixture("group4"));
}

#[test]
fn every_combination_round_trips() {
    let pixels = fixture("pixels");
    for case in 0..64 {
        let bit = |i: i32| case >> i & 1 == 1;
        let params = CcittParams {
            k: [-1, 0, 1, 4][case as usize & 3],
            end_of_line: bit(2),
            byte_align: bit(3),
            end_of_block: bit(4),
            black_is_1: bit(5),
            columns: 2700,
            rows: 40,
            damaged_rows: 0,
        };
        let mut expected = pixels.clone();
        if !params.black_is_1 {
            // The free bits of the last byte count as white.
            expected.iter_mut().for_each(|b| *b = !*b);
        }
        let data = encode_ccitt(&expected, &params).unwrap();
        let decoded = decode_ccitt(&data, &params, LIMIT).unwrap_or_else(|e| panic!("{params:?}: {e}"));
        assert!(decoded == expected, "{params:?}");
        let dict = params.to_dict();
        assert_eq!(CcittParams::from_dict(Some(&dict)).unwrap().to_dict(), dict);
    }
    // Widths around the borders of bytes and of the code tables.
    for columns in [1, 7, 8, 9, 63, 64, 65, 2559, 2560, 2623, 2624, 5120, 5200] {
        for k in [-1, 0, 2] {
            let params = CcittParams { k, columns, black_is_1: true, ..Default::default() };
            let row = (columns as usize).div_ceil(8);
            let last = 0xFFu8 << (row * 8 - columns as usize);
            let mut data = vec![0; row * 4];
            data[row..2 * row].fill(0xFF);
            data[2 * row - 1] = last;
            data[2 * row] = 0x80;
            data[4 * row - 1] = last & last.wrapping_neg();
            let encoded = encode_ccitt(&data, &params).unwrap();
            let decoded = decode_ccitt(&encoded, &params, LIMIT).unwrap_or_else(|e| panic!("{columns} {k}: {e}"));
            assert!(decoded == data, "{columns} {k}");
        }
    }
}

#[test]
fn codes_by_hand() {
    // T.6, Table 1: a black run of 3 at column 2, moved, joined and gone.
    let params = CcittParams { columns: 8, black_is_1: true, ..CcittParams::group4(8, 0) };
    let data = bits(
        "001 0111 10  1
         011 010  1
         000011 000010  1
         0001 1
         000000000001 000000000001",
    );
    let rows = decode_ccitt(&data, &params, LIMIT).unwrap();
    assert_eq!(rows, [0b0011_1000, 0b0001_0000, 0b0000_0100, 0]);
}

#[test]
fn errors_of_data() {
    let group4 = CcittParams::group4(8, 0);
    let message = |text: &str, params: &CcittParams| decode_ccitt(&bits(text), params, LIMIT).unwrap_err();
    for (data, part) in [
        ("0000000011", "unknown code"),
        ("011", "outside of its line"),
        ("001 10011 11 1", "longer than Columns"),
        ("001 0000000001 1", "unknown code"),
        ("001 0111", "fax"),
    ] {
        let error = message(data, &group4);
        assert!(error.kind == ErrorKind::InvalidStream && error.message.contains(part), "{data}: {error}");
    }
    assert!(matches!(message("0000001111", &group4).kind, ErrorKind::Unsupported(_)));
    // White lines need one bit each.
    assert_eq!(decode_ccitt(&[0xFF; 100], &group4, 10).unwrap_err().kind, ErrorKind::LimitExceeded);
    assert_eq!(decode_ccitt(&[], &group4, 10).unwrap(), []);
    // What follows the last line does not matter.
    let rows = CcittParams { rows: 2, ..group4.clone() };
    assert_eq!(decode_ccitt(&bits("11 000000001"), &rows, LIMIT).unwrap(), [0xFF; 2]);

    assert!(encode_ccitt(&[0; 3], &CcittParams::group4(16, 0)).is_err());
    assert!(encode_ccitt(&[0; 4], &CcittParams::group4(16, 3)).is_err());
    assert!(encode_ccitt(&[0; 4], &CcittParams::group4(0, 0)).is_err());
    // Lines without pixels would need no data and never end.
    for k in [-1, 0, 4] {
        let error = decode_ccitt(&[0x55; 10], &CcittParams { k, columns: 0, ..CcittParams::default() }, LIMIT);
        assert!(error.unwrap_err().message.contains("Columns"));
    }
}

#[test]
fn damaged_rows() {
    let eol = "000000000001";
    // Lines of 8 pixels: 2 white, 3 black, 3 white; an unknown code; all white.
    let (good, wrong, white) = ("0111 10 1000", "000000001", "10011");
    let text = format!("{eol}{good}{eol}{wrong}{eol}{wrong}{eol}{white}{}", eol.repeat(6));
    let params = |damaged_rows| CcittParams {
        columns: 8,
        end_of_line: true,
        black_is_1: true,
        damaged_rows,
        ..Default::default()
    };
    assert!(decode_ccitt(&bits(&text), &params(1), LIMIT).is_err());
    let line = 0b0011_1000;
    assert_eq!(decode_ccitt(&bits(&text), &params(2), LIMIT).unwrap(), [line, line, 0, 0]);
    let unannounced = CcittParams { end_of_line: false, ..params(2) };
    assert!(decode_ccitt(&bits(&text), &unannounced, LIMIT).is_err());
}

#[test]
fn parameters_of_streams() {
    let decode = |parms: Dictionary| {
        let dict = Dictionary::new().with("Filter", Object::name("CCITTFaxDecode")).with("DecodeParms", parms);
        decode_stream(&Stream::new(dict, bits("1 1")), &DecodeLimits::default())
    };
    assert_eq!(decode(CcittParams::group4(8, 2).to_dict()).unwrap(), [0xFF; 2]);
    // Group 4 data have no end-of-line patterns, so they cannot be promised.
    let with = |k: i32| CcittParams { k, end_of_line: true, ..CcittParams::default() }.to_dict();
    assert_eq!((with(-1).get("EndOfLine"), with(0).get("EndOfLine")), (None, Some(&true.into())));
    let group4 = Dictionary::new().with("K", -7).with("Columns", 16).with("Rows", 2).with("EndOfBlock", false);
    assert_eq!(decode(group4.clone()).unwrap(), [0xFF; 4]);
    for (key, value) in [
        ("K", Object::name("G4")),
        ("Columns", 0.into()),
        ("Columns", (-8).into()),
        ("Rows", Object::Real(1.5)),
        ("BlackIs1", 1.into()),
        ("EndOfLine", 1.into()),
    ] {
        assert!(decode(group4.clone().with(key, value.clone())).is_err(), "{key} {value:?}");
    }
}
