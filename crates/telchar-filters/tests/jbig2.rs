//! JBIG2Decode (7.4.7).
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_filters::{Jbig2Image, decode_jbig2};

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter_map(|b| (b as char).to_digit(16)).map(|d| d as u8).collect();
    digits.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect()
}

/// The image in a BMP file, in the form of the filter.
fn bmp(file: &[u8]) -> (usize, Vec<u8>) {
    let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let (start, width, height, bits) = (number(10), number(18), number(22), usize::from(file[28]));
    let mut out = Vec::new();
    for y in (0..height).rev() {
        let row = &file[start + y * (width * bits).div_ceil(32) * 4..];
        let white = |x: usize| match bits {
            1 => file[start - 8 + 4 * usize::from(row[x / 8] >> (7 - x % 8) & 1)] != 0,
            _ => row[x * bits / 8] != 0,
        };
        let byte = |x: usize| (0..8).fold(0, |v, i| v << 1 | u8::from(x + i >= width || white(x + i)));
        out.extend((0..width).step_by(8).map(byte));
    }
    (width, out)
}

/// Compares the pages of a file with images; says what is different.
fn compare(file: &[u8], pages: &[Vec<u8>]) -> Vec<String> {
    let mut failed = Vec::new();
    for (i, expected) in pages.iter().enumerate() {
        let image = Jbig2Image::from_file(file, i as u32 + 1).unwrap();
        let (width, expected) = bmp(expected);
        assert_eq!((image.width as usize, image.height as usize), (width, expected.len() / width.div_ceil(8)));
        match decode_jbig2(&image.data, image.globals.as_deref(), 1 << 24) {
            Ok(pixels) if pixels == expected => {}
            Ok(_) => failed.push(format!("page {}: other pixels", i + 1)),
            Err(error) => failed.push(format!("page {}: {error}", i + 1)),
        }
    }
    failed
}

/// The conformance data of ITU-T T.88 (08/2018), K.1.3, which are not part of
/// this repository: the files `*.jb2` and `*.bmp` in `spec/itu/t88soft/data`.
///
/// Page 1 of the first file has other lengths of run codes than the same data in
/// H.1. In six files, the text region refers to no symbols, so that only the
/// generic region can be compared. One file has colours. PDFium and MuPDF
/// cannot decode these either.
#[test]
#[ignore = "needs data in spec/"]
fn conformance_data() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/itu/t88soft/data/");
    let read = |name: &str| std::fs::read(format!("{folder}{name}")).unwrap();
    for name in ["F01_200_TT9", "F01_200_TT10"] {
        assert_eq!(compare(&read(&format!("{name}.jb2")), &[read(&format!("{name}_TT00.bmp"))]), [""; 0], "{name}");
    }
    let pages = [0, 1, 2].map(|page| read(&format!("codeStreamTest1_TT1_TT{page:02}.bmp")));
    let mut file = read("codeStreamTest1_TT1.jb2");
    // As in H.1.
    file[0x9B..0x9D].copy_from_slice(&[0x01, 0x10]);
    assert_eq!(compare(&file, &pages), [""; 0]);
    // Without prediction, with it, and the template with 12 adaptive pixels.
    for name in ["TT2", "TT3", "TT4", "TT5", "TT7"] {
        let image = Jbig2Image::from_file(&read(&format!("codeStreamTest1_{name}.jb2")), 1).unwrap();
        // The page information, and the last segment, which has the type 39.
        let last = image.data.windows(7).rposition(|w| w[0..3] == [0, 0, 0] && w[4..7] == [39, 0, 1]).unwrap();
        let data = [&image.data[..30], &image.data[last..]].concat();
        let pixels = decode_jbig2(&data, None, 1 << 16).unwrap();
        // The text is in rows 1 to 8.
        let (_, expected) = bmp(&read(&format!("codeStreamTest1_{name}_TT00.bmp")));
        assert_eq!(pixels[9 * 8..], expected[9 * 8..], "{name}");
        assert!(decode_jbig2(&image.data, None, 1 << 16).is_err());
    }
    let colours = Jbig2Image::from_file(&read("codeStreamTest3_TT8.jb2"), 1).unwrap();
    assert!(decode_jbig2(&colours.data, None, 1 << 16).is_err());
}

/// Files from `tools/make_jbig2_fixtures.py`. The pixels are what was coded,
/// or what PDFium decodes.
#[test]
fn fixtures() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/jbig2/");
    let read = |name: String| std::fs::read(format!("{folder}{name}")).unwrap();
    let mut failed = Vec::new();
    for name in
        ["generic", "extended", "refinement", "stripes", "text", "huffman", "huffman-aggregated", "halftone", "waves"]
    {
        let image = Jbig2Image::from_file(&read(format!("{name}.jb2")), 1).unwrap();
        let expected = read(format!("{name}.bin"));
        assert_eq!(expected.len(), image.width.div_ceil(8) as usize * image.height as usize, "{name}");
        match decode_jbig2(&image.data, image.globals.as_deref(), 1 << 20) {
            Ok(pixels) if pixels == expected => {}
            Ok(pixels) => {
                let at = pixels.iter().zip(&expected).position(|(a, b)| a != b);
                failed.push(format!("{name}: {} bytes, differs at {at:?}", pixels.len()));
            }
            Err(error) => failed.push(format!("{name}: {error}")),
        }
    }
    assert_eq!(failed, [""; 0]);
}

/// The example of ISO 32000-2, 7.4.7: a text region with one symbol, which is
/// in the global segments.
const GLOBALS: &str = "0000000000010000000032000003fffdff02fefefe00000001000000012ae225aea9a5a538b4d9999c5c8e56ef0f872
    7f2b53d4e37ef795cc5506dffac";
const PAGE: &str = "000000013000010000001300000034000000420000000000000000400000
    00000002062000010000001e00000034000000420000000000000000020010000000
    0231db51ce51ffac";

#[test]
fn example_of_pdf() {
    let (globals, page) = (hex(GLOBALS), hex(PAGE));
    let pixels = decode_jbig2(&page, Some(&globals), 1 << 16).unwrap();
    assert_eq!(pixels.len(), 7 * 66);
    let black: u32 = pixels.iter().map(|byte| byte.count_zeros()).sum();
    assert_eq!(black, 234);
    // The file that the example is made from has two more segments.
    let mut file = hex("974a42320d0a1a0a0100000001");
    file.extend(&globals);
    file.extend(&page);
    file.extend(hex("0000000331000100000000 0000000433010000000000"));
    let image = Jbig2Image::from_file(&file, 1).unwrap();
    assert_eq!((image.width, image.height), (52, 66));
    assert_eq!((image.data, image.globals), (page.clone(), Some(globals.clone())));
    assert!(Jbig2Image::from_file(&file, 2).is_err());
    assert!(Jbig2Image::from_file(&page, 1).is_err());

    // The symbol is missing.
    assert!(decode_jbig2(&page, None, 1 << 16).is_err());
    // There is no page.
    assert!(decode_jbig2(&globals, None, 1 << 16).is_err());
    assert!(decode_jbig2(&[page.clone(), page.clone()].concat(), Some(&globals), 1 << 16).is_err());
    let error = decode_jbig2(&page, Some(&globals), 100).unwrap_err();
    assert_eq!(error.kind, telchar_syntax::ErrorKind::LimitExceeded);
}

/// Damaged data give errors or other pixels, but never a panic, and do not
/// need more memory than permitted.
#[test]
fn damaged_data() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/jbig2/");
    let mut random = 1u32;
    let mut next = |below: usize| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 8) as usize % below
    };
    for name in ["generic", "refinement", "stripes", "text", "huffman", "huffman-aggregated", "halftone"] {
        let image = Jbig2Image::from_file(&std::fs::read(format!("{folder}{name}.jb2")).unwrap(), 1).unwrap();
        for _ in 0..60 {
            let mut data = image.data.clone();
            for _ in 0..=next(3) {
                let at = next(data.len());
                data[at] ^= 1 << next(8);
            }
            data.truncate(data.len() - if next(3) == 0 { next(data.len()) } else { 0 });
            let _ = decode_jbig2(&data, None, 1 << 14);
        }
    }
}

/// A row of 64 million pixels whose data end after two bytes.
#[test]
fn long_rows_without_data() {
    let data = hex("00000000 30 00 01 00000013  04000000 00000001 00000000 00000000 00 0000
         00000001 26 00 01 0000001C  04000000 00000001 00000000 00000000 00  00 03FFFDFF02FEFEFE  0000");
    let start = std::time::Instant::now();
    let error = decode_jbig2(&data, None, 1 << 26).unwrap_err();
    assert!(error.message.contains("end too early"), "{error:?}");
    assert!(start.elapsed() < std::time::Duration::from_millis(500), "{:?}", start.elapsed());
}

/// Two pages with global segments.
#[test]
fn pages_of_a_file() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/jbig2/");
    let file = std::fs::read(format!("{folder}pages.jb2")).unwrap();
    let mut pixels = Vec::new();
    for page in [1, 2] {
        let image = Jbig2Image::from_file(&file, page).unwrap();
        assert_eq!((image.width, image.height), (360, 80));
        pixels.extend(decode_jbig2(&image.data, image.globals.as_deref(), 1 << 16).unwrap());
        assert_eq!(Jbig2Image::from_segments(image.data.clone(), image.globals.clone()).unwrap(), image);
        // Pages that are global, and global segments that belong to a page.
        assert!(Jbig2Image::from_segments(image.globals.clone().unwrap(), None).is_err());
        assert!(Jbig2Image::from_segments(image.data.clone(), Some(image.data)).is_err());
    }
    assert_eq!(pixels, std::fs::read(format!("{folder}pages.bin")).unwrap());
    assert!(Jbig2Image::from_file(&file, 3).is_err());
    assert!(Jbig2Image::from_file(&file, 0).is_err());
    assert!(Jbig2Image::from_file(&file[..file.len() - 20], 1).is_err());

    // Random access: all headers, then all data.
    let mut headers: Vec<u8> = Vec::new();
    let (mut data, mut at): (Vec<u8>, usize) = (Vec::new(), 13);
    while at < file.len() {
        let refers = usize::from(file[at + 5] >> 5);
        let end = at + 6 + refers + 1 + 4;
        let length = u32::from_be_bytes(file[end - 4..end].try_into().unwrap()) as usize;
        headers.extend(&file[at..end]);
        data.extend(&file[end..end + length]);
        at = end + length;
    }
    let mut other = file[..13].to_vec();
    other[8] = 0;
    other.extend(headers.into_iter().chain(data));
    assert_eq!(Jbig2Image::from_file(&other, 2).unwrap(), Jbig2Image::from_file(&file, 2).unwrap());
}

/// A segment with a number up to 256.
fn segment(number: u8, kind: u8, refers_to: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, number, kind];
    if refers_to.len() > 4 {
        out.extend((0xE000_0000 | refers_to.len() as u32).to_be_bytes());
        out.resize(out.len() + (refers_to.len() + 1).div_ceil(8), 0);
    } else {
        out.push((refers_to.len() as u8) << 5);
    }
    out.extend(refers_to);
    out.push(1);
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(data);
    out
}

/// The information about a page, and with one more byte, the start of a region.
fn sizes(width: u32, height: u32, more: usize) -> Vec<u8> {
    [&width.to_be_bytes()[..], &height.to_be_bytes(), &vec![0; more]].concat()
}

/// 146 bytes that draw a pattern of 255 x 255 pixels 90,000 times.
#[test]
fn patterns_that_are_drawn_too_often() {
    let patterns = [&[1, 255, 255, 0, 0, 0, 0][..], &[0xFF; 40]].concat();
    let halftone = |across: u32| [sizes(255, 255, 10), sizes(across, 300, 20)].concat();
    let data = |across: u32| {
        [
            segment(0, 48, &[], &sizes(255, 255, 11)),
            segment(1, 16, &[], &patterns),
            segment(2, 22, &[1], &halftone(across)),
        ]
        .concat()
    };
    assert_eq!(decode_jbig2(&data(0), None, 1 << 17).unwrap(), [0xFF; 32 * 255]);
    let error = decode_jbig2(&data(300), None, 1 << 17).unwrap_err();
    assert!(error.message.contains("too many symbols or patterns"), "{error:?}");
}

/// Billions of rows without pixels.
#[test]
fn empty_regions_need_no_time() {
    let generic = [&sizes(0, u32::MAX, 9)[..], &[4, 2, 255], &[0; 8]].concat();
    let refinement = [&sizes(0, u32::MAX, 9)[..], &[1], &[0; 8]].concat();
    let page = segment(0, 48, &[], &sizes(8, 8, 11));
    let data = [page, segment(1, 38, &[], &generic), segment(2, 42, &[], &refinement)].concat();
    assert_eq!(decode_jbig2(&data, None, 1 << 16).unwrap(), [0xFF; 8]);
    assert_eq!(decode_jbig2(&segment(0, 48, &[], &sizes(0, u32::MAX, 11)), None, 1 << 16).unwrap(), []);
}

/// A dictionary of 1000 empty symbols that another one refers to 1000 times.
#[test]
fn symbols_of_too_many_references() {
    let bits = |text: String| -> Vec<u8> {
        let byte = |part: &[u8]| part.iter().enumerate().fold(0, |byte, (i, bit)| byte | (bit - b'0') << (7 - i));
        text.as_bytes().chunks(8).map(byte).collect()
    };
    let head = |symbols: u32| [&[0, 1][..], &symbols.to_be_bytes(), &symbols.to_be_bytes()].concat();
    // One class of height with symbols of width 0; then all are exported.
    let symbols = bits(format!("0{}11111100000", "0".repeat(1000)));
    let first = [head(1000), symbols, bits(format!("00000110{:016b}", 1000 - 272))].concat();
    // Exports none of its input.
    let second = |times: u32| [head(0), bits(format!("111{:032b}", times * 1000 - 65808))].concat();
    let data = |times: u32| {
        [
            segment(0, 48, &[], &sizes(8, 8, 11)),
            segment(1, 0, &[], &first),
            segment(2, 0, &vec![1; times as usize], &second(times)),
        ]
        .concat()
    };
    assert_eq!(decode_jbig2(&data(100), None, 1 << 18).unwrap(), [0xFF; 8]);
    let error = decode_jbig2(&data(1000), None, 1 << 18).unwrap_err();
    assert_eq!(error.kind, telchar_syntax::ErrorKind::LimitExceeded);
}
