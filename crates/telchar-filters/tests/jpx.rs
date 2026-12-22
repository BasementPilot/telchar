//! JPEG 2000 (7.4.9). The fixtures come from `tools/make_jpx_fixtures.py`, which
//! compares them with OpenJPEG.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_filters::{
    DecodeLimits, FilterSpec, JpxChannelKind, JpxColorSpace, JpxImage, JpxSamples, decode_data, decode_jpx,
    jp2_from_codestream,
};
use telchar_syntax::{ErrorKind, Name};

const LIMIT: usize = 1 << 24;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/jpx/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn decode(data: &[u8]) -> telchar_syntax::Result<JpxSamples> {
    JpxImage::read(data)?.decode(data, LIMIT)
}

#[test]
fn fixtures() {
    let lossless = [
        "bypass",
        "terminate",
        "causal",
        "segmentation",
        "bypass-terminate",
        "all-styles",
        "region",
        "lrcp",
        "rlcp",
        "rpcl",
        "pcrl",
        "cprl",
        "changes",
        "changes-in-tiles",
        "depths",
        "palette",
        "bilevel",
        "opacity",
        "premultiplied",
        "sycc",
        "cmyk",
        "openjpeg-lossless",
    ];
    // The standard leaves the precision to the decoder, and OpenJPEG has a
    // less exact filter constant.
    let lossy = ["derived", "expounded", "openjpeg-lossy"];
    for (names, tolerance) in [(&lossless[..], 0), (&lossy[..], 1)] {
        for name in names {
            let decoded = decode(&fixture(&format!("{name}.jp2"))).unwrap();
            assert_eq!((decoded.image.width, decoded.image.height), (61, 47), "{name}");
            let (samples, expected) = (decoded.samples.concat(), fixture(&format!("{name}.bin")));
            let size = expected.len() / samples.len();
            let expected: Vec<i32> = match size {
                2 => expected.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]).into()).collect(),
                _ => expected.chunks(4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect(),
            };
            assert_eq!(samples.len(), expected.len(), "{name}");
            let worst = samples.iter().zip(&expected).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= tolerance, "{name}: differs by {worst}");
        }
    }
}

/// The codestream of T.800, J.10.
fn example() -> Vec<u8> {
    let hex = "FF4FFF5100290000000000010000000900000000000000000000000100000009\
               00000000000000000001070101FF5C00074040484850FF52000C000000010001\
               04040001FF90000A00000000001E0001FF93C7D40C018F0DC8755DC07C21800FB176FFD9";
    let digits: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    digits.chunks(2).map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap()).collect()
}

#[test]
fn example_of_the_standard() {
    let image = decode(&example()).unwrap();
    assert!(!image.image.is_file);
    assert_eq!(image.samples, [[101, 103, 104, 105, 96, 97, 96, 102, 109]]);
    assert_eq!(decode_jpx(&example(), LIMIT).unwrap(), [101, 103, 104, 105, 96, 97, 96, 102, 109]);

    let file = jp2_from_codestream(&example()).unwrap();
    let image = JpxImage::read(&file).unwrap();
    assert!(image.is_file);
    assert_eq!(image.color_spaces, [JpxColorSpace::Enumerated(17)]);
    assert_eq!(decode_jpx(&file, LIMIT).unwrap(), decode_jpx(&example(), LIMIT).unwrap());
    assert!(jp2_from_codestream(&file).is_err());

    // Later tile-parts can be missing packets at their end (B.11).
    let mut short = example();
    short.truncate(0o133);
    let start = short.len();
    short[0o115] = (start - 0o104) as u8;
    // Only the low-pass coefficients are left.
    assert_eq!(decode(&short).unwrap().samples[0].len(), 9);
}

#[test]
fn channels() {
    let image = JpxImage::read(&fixture("depths.jp2")).unwrap();
    let kinds: Vec<_> = image.channels.iter().map(|c| (c.bits, c.signed, c.kind)).collect();
    let opacity = JpxChannelKind::Opacity { premultiplied: false, for_all: true };
    let color = JpxChannelKind::Color;
    assert_eq!(kinds, [(1, false, opacity), (12, true, color(2)), (5, false, color(1)), (16, false, color(0))]);
    assert_eq!((image.colors(), image.opacities()), (vec![3, 2, 1], vec![0]));

    let palette = JpxImage::read(&fixture("palette.jp2")).unwrap();
    assert_eq!((palette.colors(), palette.opacities()), (vec![0, 1, 2], vec![3]));
    let data = fixture("palette.jp2");
    let indices = palette.without_palette();
    assert_eq!((indices.colors(), indices.channels[0].bits), (vec![0], 3));
    let indices = indices.decode(&data, LIMIT).unwrap();
    assert!(indices.samples[0].iter().all(|v| (0..8).contains(v)));
    let (bits, packed) = indices.pack(&[0], false);
    assert_eq!((bits, packed.len()), (4, 31 * 47));
    assert_eq!(i32::from(packed[0] >> 4), indices.samples[0][0]);
}

/// Boxes at the top level of a file: their kind and where they are.
fn top_boxes(data: &[u8]) -> Vec<([u8; 4], std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 8 <= data.len() {
        let length = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let length = if length == 0 { data.len() - at } else { length };
        out.push((data[at + 4..at + 8].try_into().unwrap(), at..at + length));
        at += length;
    }
    out
}

/// Some writers put the Component Mapping box behind the header.
#[test]
fn a_component_mapping_after_the_header() {
    let data = fixture("palette.jp2");
    let boxes = top_boxes(&data);
    let (_, header) = boxes.iter().find(|(kind, _)| kind == b"jp2h").unwrap().clone();
    let inner = top_boxes(&data[header.start + 8..header.end]);
    let (_, mapping) = inner.iter().find(|(kind, _)| kind == b"cmap").unwrap().clone();
    let mapping = header.start + 8 + mapping.start..header.start + 8 + mapping.end;
    let moved = |keep: bool| {
        let mut out = data[..header.start].to_vec();
        let length = u32::try_from(header.len() - mapping.len()).unwrap();
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(&data[header.start + 4..mapping.start]);
        out.extend_from_slice(&data[mapping.end..header.end]);
        if keep {
            out.extend_from_slice(&data[mapping.clone()]);
        }
        out.extend_from_slice(&data[header.end..]);
        out
    };
    assert_eq!(decode(&moved(true)).unwrap(), decode(&data).unwrap());
    assert!(decode(&moved(false)).unwrap_err().message.contains("need each other"));
}

#[test]
fn packed_samples() {
    let samples = decode(&fixture("depths.jp2")).unwrap();
    let (bits, packed) = samples.pack(&[0], true);
    assert_eq!((bits, packed.len()), (1, 8 * 47));
    assert_eq!(i32::from(packed[0] >> 7), samples.samples[0][0]);
    // 5 bits become 8, and signed samples start at 0.
    let (bits, packed) = samples.pack(&[2], true);
    assert_eq!(bits, 8);
    assert_eq!(f64::from(packed[7]), (f64::from(samples.samples[2][7]) * 255.0 / 31.0).round());
    let (bits, packed) = samples.pack(&[1], false);
    assert_eq!(bits, 16);
    assert_eq!(i32::from(u16::from_be_bytes([packed[8], packed[9]])), samples.samples[1][4] + 2048);

    let mut image = decode(&fixture("sycc.jp2")).unwrap();
    let (y, b, r) = (image.samples[0][100], image.samples[1][100], image.samples[2][100]);
    image.ycc_to_rgb();
    let red = (f64::from(y) + 1.402 * (f64::from(r) - 128.0)).round().clamp(0.0, 255.0);
    let blue = (f64::from(y) + 1.772 * (f64::from(b) - 128.0)).round().clamp(0.0, 255.0);
    assert_eq!((f64::from(image.samples[0][100]), f64::from(image.samples[2][100])), (red, blue));
    assert_eq!(image.image.color_spaces, [JpxColorSpace::Enumerated(16)]);
}

#[test]
fn as_a_filter() {
    let data = fixture("openjpeg-lossless.jp2");
    let filter = [FilterSpec { name: Name::new("JPXDecode").unwrap(), params: None, globals: None }];
    let decoded = decode_data(&data, &filter, &DecodeLimits::default()).unwrap();
    assert_eq!(decoded.len(), 61 * 47 * 3);
    let small = DecodeLimits { max_output: 61 * 47 * 3 - 1, ..DecodeLimits::default() };
    assert!(matches!(decode_data(&data, &filter, &small).unwrap_err().kind, ErrorKind::LimitExceeded));
}

#[test]
fn damaged_data() {
    assert!(JpxImage::read(b"").is_err());
    assert!(JpxImage::read(b"\x89PNG\r\n\x1a\n").is_err());
    let with = |at: usize, value: u8| {
        let mut data = example();
        data[at] = value;
        decode(&data)
    };
    // Extensions, no components, more than 31 bits, no distance, code-blocks
    // that are too large or of another Recommendation, another tile.
    assert!(matches!(with(0o6, 0x80).unwrap_err().kind, ErrorKind::Unsupported(_)));
    assert!(with(0o51, 0).is_err());
    assert!(matches!(with(0o52, 31).unwrap_err().kind, ErrorKind::Unsupported(_)));
    assert!(with(0o52, 38).is_err());
    assert!(with(0o53, 0).is_err());
    assert!(with(0o100, 5).is_err());
    assert!(matches!(with(0o102, 0x40).unwrap_err().kind, ErrorKind::Unsupported(_)));
    assert!(with(0o111, 1).is_err());
    // A tile-part that is longer than the file.
    assert!(with(0o114, 1).is_err());

    // Whatever is changed, the result is an image or an error.
    let mut seed = 7u32;
    for name in ["all-styles", "rpcl", "rlcp", "changes", "palette", "derived", "region"] {
        let original = fixture(&format!("{name}.jp2"));
        for _ in 0..60 {
            let mut data = original.clone();
            for _ in 0..3 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (seed >> 8) as usize % if seed & 64 == 0 { data.len() } else { 400 };
                data[at] = (seed >> 3) as u8;
            }
            let _ = decode(&data);
        }
        for length in (0..original.len()).step_by(37) {
            assert!(decode(&original[..length]).is_err() || length > original.len() - 3);
        }
    }
}

/// 65,535 definitions of the same channel.
#[test]
fn many_definitions_of_channels() {
    let file = jp2_from_codestream(&example()).unwrap();
    let mut definitions = u16::MAX.to_be_bytes().to_vec();
    definitions.extend([0, 0, 0, 1, 0, 1].repeat(usize::from(u16::MAX)));
    let header = top_boxes(&file).into_iter().find(|(kind, _)| kind == b"jp2h").unwrap().1;
    let mut contents = file[header.start + 8..header.end].to_vec();
    contents.extend((definitions.len() as u32 + 8).to_be_bytes());
    contents.extend(b"cdef");
    contents.extend(definitions);
    let head = [&(contents.len() as u32 + 8).to_be_bytes()[..], b"jp2h"].concat();
    let data = [&file[..header.start], &head, &contents, &file[header.end..]].concat();
    let start = std::time::Instant::now();
    let image = JpxImage::read(&data).unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(3), "{:?}", start.elapsed());
    assert_eq!(image.channels[0].kind, JpxChannelKind::Opacity { premultiplied: false, for_all: true });
}

/// Changes of the progression that select nothing among a million precincts.
#[test]
fn many_changes_of_the_progression() {
    let number = |value: u32| value.to_be_bytes();
    let mut data = vec![0xFF, 0x4F, 0xFF, 0x51, 0, 41, 0, 0];
    data.extend([1000, 1000, 0, 0, 1000, 1000, 0, 0].into_iter().flat_map(number));
    data.extend([0, 1, 7, 1, 1]);
    // Precincts of one pixel.
    data.extend([0xFF, 0x52, 0, 13, 1, 0, 0, 1, 0, 0, 4, 4, 0, 1, 0, 0xFF, 0x5C, 0, 4, 0x40, 0x48]);
    let changes = [5, 0, 0, 1, 6, 1, 0].repeat(9000);
    data.extend([0xFF, 0x5F]);
    data.extend((changes.len() as u16 + 2).to_be_bytes());
    data.extend(changes);
    data.extend([0xFF, 0x90, 0, 10, 0, 0, 0, 0, 0, 15, 0, 1, 0xFF, 0x93, 0x80, 0xFF, 0xD9]);
    let error = decode(&data).unwrap_err();
    assert!(error.message.contains("progression"), "{error:?}");
}
