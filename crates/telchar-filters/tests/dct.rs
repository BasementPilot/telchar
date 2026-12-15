//! JPEG (7.4.8). The fixtures come from `tools/make_jpeg_fixtures.py`, which
//! computes their pixels and compares them with libjpeg.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_filters::{DecodeLimits, FilterSpec, decode_data, decode_jpeg};
use telchar_syntax::{Dictionary, ErrorKind, Name};

const LIMIT: usize = 1 << 24;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn fixtures() {
    for (name, components, tolerance) in [
        ("plain", 3, 1),
        ("fractions", 3, 1),
        ("411", 3, 1),
        ("scans", 3, 1),
        ("extended", 4, 1),
        ("ycck", 4, 1),
        ("rgb", 3, 1),
        ("two", 2, 1),
        // Pixels of libjpeg, which computes with integers.
        ("progressive", 3, 3),
        ("progressive-422", 3, 3),
    ] {
        let image = decode_jpeg(&fixture(&format!("jpeg/{name}.jpg")), None, LIMIT).unwrap();
        assert_eq!((image.width, image.height, image.components), (53, 38, components), "{name}");
        let expected = fixture(&format!("jpeg/{name}.bin"));
        assert_eq!(image.samples.len(), expected.len());
        let worst = image.samples.iter().zip(&expected).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= tolerance, "{name}: differs by {worst}");
    }
}

/// Table 13.
#[test]
fn color_transform() {
    let decode = |name: &str, transform| decode_jpeg(&fixture(name), transform, LIMIT).unwrap().samples;
    // Without a marker of Adobe, the entry counts; 1 is the default for three components.
    assert_eq!(decode("jpeg/plain.jpg", None), decode("jpeg/plain.jpg", Some(true)));
    let raw = decode("jpeg/plain.jpg", Some(false));
    assert_ne!(raw, decode("jpeg/plain.jpg", None));
    // These files have the same coefficients, and one has the marker.
    assert_eq!(raw, decode("jpeg/rgb.jpg", None));
    assert_eq!(raw, decode("jpeg/rgb.jpg", Some(true)));
    assert_eq!(decode("jpeg/ycck.jpg", None), decode("jpeg/ycck.jpg", Some(false)));
    assert_eq!(decode("jpeg/two.jpg", None), decode("jpeg/two.jpg", Some(true)));

    let run = |value: i64| {
        let params = Some(Dictionary::new().with("ColorTransform", value));
        let filter = [FilterSpec { name: Name::new("DCTDecode").unwrap(), params, globals: None }];
        decode_data(&fixture("jpeg/plain.jpg"), &filter, &DecodeLimits::default())
    };
    assert_eq!(run(0).unwrap(), raw);
    assert!(run(2).is_err());
}

fn segment_at(data: &[u8], marker: u8) -> usize {
    data.windows(2).position(|w| w == [0xFF, marker]).unwrap()
}

#[test]
fn damaged_data() {
    let plain = fixture("jpeg/plain.jpg");
    let error = |data: &[u8]| decode_jpeg(data, None, LIMIT).unwrap_err();
    assert!(matches!(decode_jpeg(&plain, None, 53 * 38 * 3 - 1).unwrap_err().kind, ErrorKind::LimitExceeded));
    for data in [&b""[..], b"GIF89a", b"\xFF\xD8", b"\xFF\xD8\xFF\xD9"] {
        assert_eq!(error(data).kind, ErrorKind::InvalidStream);
    }
    // Only the marker for the end may be missing.
    assert!(decode_jpeg(&plain[..plain.len() - 2], None, LIMIT).is_ok());
    for length in (0..plain.len() - 4).step_by(41) {
        assert!(decode_jpeg(&plain[..length], None, LIMIT).is_err(), "{length}");
    }
    let progressive = fixture("jpeg/progressive.jpg");
    for length in (0..progressive.len() - 4).step_by(41) {
        assert!(decode_jpeg(&progressive[..length], None, LIMIT).is_err(), "{length}");
    }

    let with = |marker: u8, offset: usize, value: u8| {
        let mut data = plain.clone();
        let at = segment_at(&data, marker) + offset;
        data[at] = value;
        error(&data)
    };
    // Processes and a precision that PDF does not permit.
    for marker in [0xC3, 0xC5, 0xC9, 0xCA, 0xCF, 0xDE] {
        assert!(matches!(with(0xC0, 1, marker).kind, ErrorKind::Unsupported("7.4.8")), "{marker:X}");
    }
    assert!(matches!(with(0xC0, 4, 12).kind, ErrorKind::Unsupported("7.4.8")));
    // No width, no height without DNL, sampling factors, tables, identifiers.
    for (marker, offset, value) in
        [(0xC0, 8, 0), (0xC0, 6, 0), (0xC0, 11, 0x51), (0xC0, 11, 0x10), (0xC0, 12, 3), (0xC0, 13, 1), (0xDA, 6, 0x22)]
    {
        assert_eq!(with(marker, offset, value).kind, ErrorKind::InvalidStream, "{marker:X} {offset}");
    }
    // A component twice, and a restart marker that is missing.
    let at = segment_at(&plain, 0xDA);
    let end = plain.len() - 2;
    assert_eq!(error(&[&plain[..end], &plain[at..]].concat()).kind, ErrorKind::InvalidStream);
    let mut data = fixture("jpeg/fractions.jpg");
    let at = segment_at(&data, 0xD1);
    data[at + 1] = 0xD2;
    assert!(error(&data).message.contains("restart"));

    // Whatever is changed, the result is an image or an error.
    let mut seed = 7u32;
    for name in ["plain", "fractions", "scans", "extended", "progressive", "progressive-422"] {
        let original = fixture(&format!("jpeg/{name}.jpg"));
        for _ in 0..200 {
            let mut data = original.clone();
            for _ in 0..3 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (seed >> 8) as usize % data.len();
                data[at] = (seed >> 3) as u8;
            }
            let _ = decode_jpeg(&data, None, LIMIT);
        }
    }
}

/// Later scans of a progressive image can be absent.
#[test]
fn fewer_scans() {
    let whole = fixture("jpeg/progressive.jpg");
    let all = decode_jpeg(&whole, None, LIMIT).unwrap().samples;
    let second = segment_at(&whole[segment_at(&whole, 0xDA) + 2..], 0xDA) + segment_at(&whole, 0xDA) + 2;
    // A table can come before the header of the second scan.
    let first = [&whole[..second], &[0xFF, 0xD9]].concat();
    let coarse = decode_jpeg(&first, None, LIMIT).unwrap().samples;
    let mean = all.iter().zip(&coarse).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / all.len() as f64;
    assert!(mean > 1.0 && mean < 40.0, "{mean}");
}
