#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! GIF, BMP, TIFF and WebP files. Those in `tests/fixtures/images/files` come from
//! `tools/verify_image_files.py`, which knows or asks Pillow what they show.

use telchar_filters::{Level, encode_zlib};
use telchar_images::{
    ColorSpace, DEFAULT_MAX_PIXELS, Image, TiffFile, crc32, decode_bmp, decode_gif, decode_webp, inspect_jpeg, is_bmp,
    is_gif, is_tiff, is_webp,
};
use telchar_syntax::{Error, ErrorKind, Result};

const FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/images/files");

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FOLDER}/{name}")).unwrap()
}

fn decode(data: &[u8], most: u64) -> Result<Image> {
    match data {
        _ if is_gif(data) => decode_gif(data, most),
        _ if is_bmp(data) => decode_bmp(data, most),
        _ if is_tiff(data) => TiffFile::parse(data)?.decode(0, most),
        _ if is_webp(data) => decode_webp(data, most),
        _ => Err(Error::new(ErrorKind::InvalidContent, "unknown")),
    }
}

fn message(data: &[u8]) -> String {
    decode(data, DEFAULT_MAX_PIXELS).unwrap_err().to_string()
}

#[test]
fn files_of_other_programs() {
    let expected = String::from_utf8(fixture("expected.txt")).unwrap();
    assert!(expected.lines().count() >= 35);
    for line in expected.lines() {
        let [name, width, height, sum] = line.split(' ').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let image = decode(&fixture(name), DEFAULT_MAX_PIXELS).unwrap();
        assert_eq!((image.width.to_string(), image.height.to_string()), (width.into(), height.into()), "{name}");
        assert_eq!(format!("{:08x}", crc32(&image.to_rgba8())), sum, "{name}");
        // The limit counts before memory is used.
        let most = u64::from(image.width) * u64::from(image.height);
        assert!(decode(&fixture(name), most).is_ok());
        assert_eq!(decode(&fixture(name), most - 1).unwrap_err().kind, ErrorKind::LimitExceeded, "{name}");
    }
}

/// Nothing that a file says may stop the program.
#[test]
fn damaged_files() {
    let mut state = 1u32;
    let mut random = |below: usize| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) as usize % below
    };
    for entry in std::fs::read_dir(FOLDER).unwrap() {
        let path = entry.unwrap().path();
        let good = std::fs::read(&path).unwrap();
        for length in (0..good.len()).step_by((good.len() / 60).max(1)) {
            let _ = decode(&good[..length], 1 << 16);
        }
        for _ in 0..400 {
            let mut bad = good.clone();
            for _ in 0..=random(3) {
                // Headers are at the beginning, or at the end of TIFF files.
                let at = match random(3) {
                    0 => random(bad.len().min(160)),
                    1 => bad.len() - 1 - random(bad.len().min(260)),
                    _ => random(bad.len()),
                };
                bad[at] = [0, 1, 0x7F, 0x80, 0xFF, random(256) as u8][random(6)];
            }
            let _ = decode(&bad, 1 << 16);
            if let Ok(file) = TiffFile::parse(&bad) {
                let _ = (file.resolution(0), file.is_fax(0), file.jpeg(0), file.icc_profile(0));
            }
        }
    }
}

/// A picture of 3 x 2 pixels in an area of 4 x 3 pixels.
fn gif(extension: &[u8], codes: &[u8]) -> Vec<u8> {
    let table = [255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9];
    [b"GIF89a\x04\0\x03\0\x81\0\0", &table[..], extension, b"\x2C\x01\0\x01\0\x03\0\x02\0\0", codes, b";"].concat()
}

/// Codes of 3 bits: clear, 0, 1, 2 (then 4 bits), 0, 1, 2, end.
const CODES: &[u8] = &[2, 4, 0x44, 0x04, 0x21, 0x05, 0];

#[test]
fn places_and_transparency_in_gif_files() {
    let file = gif(b"", CODES);
    let image = decode_gif(&file, DEFAULT_MAX_PIXELS).unwrap();
    assert!(matches!(&image.color, ColorSpace::Indexed { palette } if palette.len() == 12));
    assert_eq!((image.width, image.height), (4, 3));
    // What the picture does not cover is transparent.
    assert_eq!(image.alpha.as_deref(), Some(&[0, 0, 0, 0, 0, 255, 255, 255, 0, 255, 255, 255][..]));
    assert_eq!(image.data, [0, 0, 0, 0, 0, 0, 1, 2, 0, 0, 1, 2]);

    let clear = gif(b"\x21\xF9\x04\x01\0\0\x02\0\x21\xFE\x02hi\0", CODES);
    let alpha = decode_gif(&clear, DEFAULT_MAX_PIXELS).unwrap().alpha.unwrap();
    assert_eq!(alpha, [0, 0, 0, 0, 0, 255, 255, 0, 0, 255, 255, 0]);

    let profile = gif(b"\x21\xFF\x0BICCRGBG1012\x03abc\x01d\0", CODES);
    assert_eq!(decode_gif(&profile, DEFAULT_MAX_PIXELS).unwrap().icc_profile.as_deref(), Some(&b"abcd"[..]));
}

#[test]
fn errors_of_gif_files() {
    assert!(message(&gif(b"", &[2, 1, 0x44, 0])).contains("not complete"));
    // Cut off behind the last pixel, also within the codes.
    let file = gif(b"", CODES);
    for length in [file.len() - 1, file.len() - 2, file.len() - 3] {
        assert!(decode_gif(&file[..length], DEFAULT_MAX_PIXELS).is_ok(), "{length}");
    }
    assert!(message(&file[..file.len() - 5]).contains("not complete"));
    assert!(message(&gif(b"", &[9, 0])).contains("size of the LZW codes"));
    // The second code is 7, which does not exist yet.
    assert!(message(&gif(b"", &[2, 1, 0x3C, 0])).contains("no meaning"));
    assert!(message(&gif(b"\x99", CODES)).contains("unknown type"));
    assert!(message(b"GIF89a\x04\0\x03\0\0\0\0;").contains("no picture"));
    assert!(message(b"GIF89a\x04\0\x03\0\0\0\0\x2C\0\0\0\0\x01\0\x01\0\0\x02\0").contains("no colour table"));
}

/// The header of Windows with some fields, and what follows.
fn bmp(width: i32, height: i32, bits: u16, compression: u32, rest: &[u8], start: u32) -> Vec<u8> {
    let mut out = [b"BM".as_slice(), &[0; 8], &start.to_le_bytes(), &40u32.to_le_bytes()].concat();
    out.extend([width.to_le_bytes(), height.to_le_bytes()].concat());
    out.extend([1u16.to_le_bytes(), bits.to_le_bytes()].concat());
    out.extend([compression.to_le_bytes(), [0; 4], [0; 4], [0; 4], [0; 4], [0; 4]].concat());
    out.extend(rest);
    out
}

#[test]
fn bmp_files() {
    // Rows from the bottom, blue first, with a length that 4 divides.
    let rest = [1, 2, 3, 0, 4, 5, 6, 0];
    assert_eq!(decode_bmp(&bmp(1, 2, 24, 0, &rest, 54), 2).unwrap().data, [6, 5, 4, 3, 2, 1]);
    assert_eq!(decode_bmp(&bmp(1, -2, 24, 0, &rest, 54), 2).unwrap().data, [3, 2, 1, 6, 5, 4]);

    // Programs that do not know the opacity write 0.
    let masks = [0xFF_0000u32, 0xFF00, 0xFF, 0xFF00_0000].map(u32::to_le_bytes).concat();
    let with = |alpha: [u8; 2]| bmp(2, 1, 32, 6, &[&masks[..], &[3, 2, 1, alpha[0], 6, 5, 4, alpha[1]]].concat(), 70);
    assert_eq!(decode_bmp(&with([0, 0]), 2).unwrap().alpha, None);
    assert_eq!(decode_bmp(&with([0, 9]), 2).unwrap().alpha, Some(vec![0, 9]));

    // Indices that the colour table does not have are black.
    let image = decode_bmp(&bmp(2, 1, 8, 0, &[7, 8, 9, 0, 0, 5, 0, 0], 58), 2).unwrap();
    assert_eq!(image.to_rgba8(), [9, 8, 7, 255, 0, 0, 0, 255]);

    assert!(message(&bmp(1, 2, 24, 0, &rest[..6], 54)).contains("ends too early"));
    assert!(message(&bmp(0, 2, 24, 0, &rest, 54)).contains("width"));
    assert!(message(&bmp(-1, 2, 24, 0, &rest, 54)).contains("width"));
    assert!(message(&bmp(1, 0, 24, 0, &rest, 54)).contains("height"));
    assert!(message(&bmp(2, 1, 8, 0, &rest, 54)).contains("no colour table"));
    assert!(message(&bmp(1, -2, 8, 1, &rest, 58)).contains("begin at the top"));
    for (bits, compression) in [(24, 4), (24, 5), (12, 0), (24, 1), (64, 0)] {
        let error = decode_bmp(&bmp(1, 2, bits, compression, &rest, 54), 2).unwrap_err();
        assert!(matches!(error.kind, ErrorKind::Unsupported(_)), "{error}");
    }
    // A mask with a gap.
    let masks = [0x00F5_0000u32, 0xFF00, 0xFF].map(u32::to_le_bytes).concat();
    assert!(message(&bmp(1, 1, 32, 3, &[&masks[..], &[0; 4]].concat(), 66)).contains("mask"));
}

#[test]
fn colours_that_bmp_files_state() {
    let file = |space: &[u8; 4], profile: &[u8]| {
        let mut out = [&b"BM\0\0\0\0\0\0\0\0"[..], &138u32.to_le_bytes(), &124u32.to_le_bytes()].concat();
        out.extend([1u32.to_le_bytes(), 1u32.to_le_bytes(), [1, 0, 24, 0]].concat());
        out.resize(14 + 56, 0);
        out.extend(space.iter().rev());
        out.resize(14 + 108, 0);
        out.extend([2u32, 128, profile.len() as u32, 0].map(u32::to_le_bytes).concat());
        [&out[..], &[1, 2, 3, 0], profile].concat()
    };
    let image = decode_bmp(&file(b"MBED", b"colours"), 1).unwrap();
    assert_eq!(image.icc_profile.as_deref(), Some(&b"colours"[..]));
    let image = decode_bmp(&file(b"sRGB", b""), 1).unwrap();
    assert_eq!((image.color_chunks.srgb, image.data), (Some(1), vec![3, 2, 1]));
    assert!(message(&file(b"LINK", b"C:\\x")).contains("another file"));
    let mut cut = file(b"MBED", b"colours");
    cut.pop();
    assert!(message(&cut).contains("ICC profile"));
}

/// A field with short (3) or long (4) numbers.
type Field<'f> = (u16, u16, &'f [u32]);

/// A file in the order of Motorola with a page for each list of fields. The
/// data begin at 8.
fn tiff(data: &[u8], pages: &[&[Field<'_>]]) -> Vec<u8> {
    let mut out = [b"MM\0*\0\0\0\0", data].concat();
    let mut link = 4;
    for fields in pages {
        let mut entries = Vec::new();
        for (tag, kind, values) in *fields {
            let bytes: Vec<u8> = match kind {
                3 => values.iter().flat_map(|v| (*v as u16).to_be_bytes()).collect(),
                _ => values.iter().flat_map(|v| v.to_be_bytes()).collect(),
            };
            let count = if *kind == 5 { values.len() / 2 } else { values.len() } as u32;
            entries.extend([&tag.to_be_bytes()[..], &kind.to_be_bytes(), &count.to_be_bytes()].concat());
            if bytes.len() > 4 {
                entries.extend((out.len() as u32).to_be_bytes());
                out.extend(bytes);
            } else {
                entries.extend(bytes);
                entries.resize(entries.len().next_multiple_of(12), 0);
            }
        }
        let at = out.len() as u32;
        out[link..link + 4].copy_from_slice(&at.to_be_bytes());
        out.extend((fields.len() as u16).to_be_bytes());
        out.extend(entries);
        link = out.len();
        out.extend([0; 4]);
    }
    out
}

const GRAY: [Field<'_>; 7] =
    [(256, 3, &[2]), (257, 3, &[2]), (258, 3, &[8]), (262, 3, &[1]), (273, 4, &[8]), (277, 3, &[1]), (279, 4, &[4])];

/// The gray page with other fields; a field without values is left out.
fn gray<'f>(other: &[Field<'f>]) -> Vec<Field<'f>> {
    let kept = GRAY.iter().copied().filter(|(tag, ..)| !other.iter().any(|(o, ..)| o == tag));
    kept.chain(other.iter().copied()).filter(|(.., values)| !values.is_empty()).collect()
}

#[test]
fn pages_of_tiff_files() {
    let small = gray(&[(254, 4, &[1])]);
    let mask = gray(&[(254, 4, &[4])]);
    let second = gray(&[(254, 4, &[2]), (273, 4, &[12]), (282, 5, &[300, 1]), (283, 5, &[600, 2]), (274, 3, &[3])]);
    let third = gray(&[(282, 5, &[100, 1]), (283, 5, &[50, 1]), (296, 3, &[3]), (274, 3, &[6])]);
    let data = [1, 2, 3, 4, 5, 6, 7, 8];
    let file = tiff(&data, &[&GRAY, &small, &mask, &second, &third]);
    let file = TiffFile::parse(&file).unwrap();
    assert_eq!(file.page_count(), 3);
    let pixels = |page| file.decode(page, 4).unwrap().data;
    assert_eq!((pixels(0), pixels(1), pixels(2)), (vec![1, 2, 3, 4], vec![8, 7, 6, 5], vec![3, 1, 4, 2]));
    assert_eq!((file.resolution(0), file.resolution(1)), (None, Some((300.0, 300.0))));
    // In centimetres, and turned.
    assert_eq!(file.resolution(2), Some((127.0, 254.0)));
    assert_eq!(file.decode(3, 4).unwrap_err().kind, ErrorKind::OutOfRange);
    assert!(file.resolution(3).is_none() && !file.is_fax(3) && file.jpeg(3).is_err());
}

#[test]
fn errors_of_tiff_files() {
    let data = [1, 2, 3, 4, 5, 6, 7, 8];
    let of = |other: &[Field<'_>]| message(&tiff(&data, &[&gray(other)]));
    assert!(of(&[(256, 3, &[])]).contains("width"));
    assert!(of(&[(257, 3, &[0])]).contains("height"));
    assert!(of(&[(262, 3, &[])]).contains("meaning"));
    assert!(of(&[(273, 4, &[])]).contains("places"));
    assert!(of(&[(273, 4, &[9999])]).contains("not in the file"));
    assert!(of(&[(279, 4, &[3])]).contains("not complete"));
    assert!(of(&[(278, 3, &[1])]).contains("not enough strips"));
    assert!(of(&[(277, 3, &[3]), (262, 3, &[2]), (258, 3, &[8, 8, 4])]).contains("bits"));
    assert!(of(&[(262, 3, &[2])]).contains("not enough samples"));
    assert!(of(&[(262, 3, &[3])]).contains("colour table"));
    assert!(of(&[(259, 3, &[4])]).contains("1 bit"));
    assert!(of(&[(322, 3, &[5]), (323, 3, &[16])]).contains("tiles"));
    assert!(of(&[(256, 4, &[u32::MAX])]).contains("too wide"));
    // One strip of an old file that does not state its length.
    assert!(decode(&tiff(&data, &[&gray(&[(279, 4, &[])])]), 4).is_ok());

    for other in [
        &[(259, 3, &[6][..])][..],
        &[(259, 3, &[50000])],
        &[(259, 3, &[34712])],
        &[(259, 3, &[12345])],
        &[(262, 3, &[8])],
        &[(262, 3, &[32803])],
        &[(258, 3, &[32])],
        &[(258, 3, &[12])],
        &[(339, 3, &[2])],
        &[(277, 3, &[33])],
        &[(259, 3, &[8]), (317, 3, &[3])],
        &[(262, 3, &[5]), (277, 3, &[4]), (332, 3, &[2]), (256, 3, &[1]), (257, 3, &[1])],
    ] {
        let error = decode(&tiff(&data, &[&gray(other)]), 4).unwrap_err();
        assert!(matches!(error.kind, ErrorKind::Unsupported(_)), "{other:?}: {error}");
    }

    let mut circle = tiff(&data, &[&GRAY]);
    let end = circle.len() - 4;
    circle.copy_within(4..8, end);
    assert!(message(&circle).contains("circle"));
    assert!(message(b"II*\0\0\0\0\0").contains("no page"));
    assert!(message(b"II*\0\xFF\0\0\0").contains("not in the file"));
    assert!(message(b"II+\0\x04\0\0\0\x10\0\0\0\0\0\0\0").contains("header"));
    let only_small = tiff(&data, &[&gray(&[(255, 3, &[2])])]);
    assert!(message(&only_small).contains("no page"));
}

/// Data that become much larger than the image says.
#[test]
fn bombs_are_stopped() {
    let data = encode_zlib(&vec![0; 50 << 20], Level::Fast);
    let length = [data.len() as u32];
    let fields = gray(&[(259, 3, &[8]), (279, 4, &length)]);
    let error = decode(&tiff(&data, &[&fields]), 4).unwrap_err();
    assert_eq!(error.kind, ErrorKind::LimitExceeded);
}

#[test]
fn a_page_that_is_one_jpeg_image() {
    let data = fixture("rgb-jpeg.tif");
    let file = TiffFile::parse(&data).unwrap();
    let decoded = file.decode(0, DEFAULT_MAX_PIXELS).unwrap();
    let jpeg = file.jpeg(0).unwrap().unwrap();
    let info = inspect_jpeg(&jpeg).unwrap();
    assert_eq!((u32::from(info.width), u32::from(info.height)), (decoded.width, decoded.height));
    let alone = telchar_filters::decode_jpeg(&jpeg, None, 1 << 20).unwrap();
    assert_eq!(alone.samples, decoded.data);
    // Other pages are not.
    for name in ["rgba8.tif", "fax-group4.tif"] {
        assert_eq!(TiffFile::parse(&fixture(name)).unwrap().jpeg(0).unwrap(), None);
    }
}

#[test]
fn colours_that_need_a_calculation() {
    let ycc = |pixel: [u32; 3]| {
        let data = pixel.map(|v| v as u8);
        let fields = gray(&[
            (256, 3, &[1]),
            (257, 3, &[1]),
            (258, 3, &[8, 8, 8]),
            (262, 3, &[6]),
            (277, 3, &[3]),
            (279, 4, &[3]),
            (530, 3, &[1, 1]),
        ]);
        decode(&tiff(&data, &[&fields]), 1).unwrap().data
    };
    assert_eq!(ycc([100, 128, 128]), [100, 100, 100]);
    assert_eq!(ycc([76, 85, 255]), [254, 0, 0]);
    // Colours that are mixed with black, half and not at all opaque.
    let data = [60, 30, 0, 128, 0, 0, 0, 0];
    let fields = |kind: &'static [u32]| {
        gray(&[(257, 3, &[1]), (258, 3, &[8; 4]), (262, 3, &[2]), (277, 3, &[4]), (279, 4, &[8]), (338, 3, kind)])
    };
    let image = decode(&tiff(&data, &[&fields(&[1])]), 2).unwrap();
    assert_eq!((image.data, image.alpha), (vec![120, 60, 0, 0, 0, 0], Some(vec![128, 0])));
    let image = decode(&tiff(&data, &[&fields(&[2])]), 2).unwrap();
    assert_eq!((image.data, image.alpha), (vec![60, 30, 0, 0, 0, 0], Some(vec![128, 0])));
    // A fourth sample without a meaning.
    assert_eq!(decode(&tiff(&data, &[&fields(&[0])]), 2).unwrap().alpha, None);
}

fn webp(parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut data = b"WEBP".to_vec();
    for (name, part) in parts {
        data.extend([&name[..], &(part.len() as u32).to_le_bytes(), part, &[0][..part.len() % 2]].concat());
    }
    [&b"RIFF"[..], &(data.len() as u32).to_le_bytes(), &data].concat()
}

/// The data of the first part of a fixture that has a name.
fn part_of(file: &str, name: &[u8; 4]) -> Vec<u8> {
    let data = fixture(file);
    let at = data.windows(4).position(|window| window == name).unwrap();
    let size = u32::from_le_bytes(data[at + 4..at + 8].try_into().unwrap()) as usize;
    data[at + 8..at + 8 + size].to_vec()
}

#[test]
fn parts_of_webp_files() {
    // One red pixel: a lossless picture with five codes that each have one symbol.
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |value: u32, count: u32| bits.extend((0..count).map(|i| value >> i & 1 == 1));
    put(0x2F, 8);
    for (value, count) in [(0, 14), (0, 14), (0, 1), (0, 3), (0, 1), (0, 1), (0, 1)] {
        put(value, count);
    }
    for symbol in [0, 255, 0, 255, 0] {
        // Simple, one symbol, with eight bits.
        put(0b101, 3);
        put(symbol, 8);
    }
    let pixel: Vec<u8> = bits
        .chunks(8)
        .map(|byte| byte.iter().enumerate().fold(0, |value, (i, bit)| value | u8::from(*bit) << i))
        .collect();
    let image = decode(&webp(&[(b"VP8L", &pixel)]), 1).unwrap();
    assert_eq!((image.data.as_slice(), &image.alpha, &image.icc_profile), (&[255, 0, 0][..], &None, &None));

    // In an area of 3 x 1 pixels, as the first picture of an animation.
    let extended = |width: u8| [0x22, 0, 0, 0, width - 1, 0, 0, 0, 0, 0];
    let frame = |left: u8| [&[left, 0, 0, 0, 0, 0][..], &[0; 10], &webp(&[(b"VP8L", &pixel)])[12..]].concat();
    let file = webp(&[(b"VP8X", &extended(3)), (b"ICCP", b"abc"), (b"ANIM", &[0; 6]), (b"ANMF", &frame(1))]);
    let image = decode(&file, 3).unwrap();
    assert_eq!((image.data, image.alpha), (vec![0, 0, 0, 0, 0, 0, 255, 0, 0], Some(vec![0, 0, 255])));
    assert_eq!(image.icc_profile.as_deref(), Some(&b"abc"[..]));
    assert_eq!(decode(&file, 2).unwrap_err().kind, ErrorKind::LimitExceeded);
    let file = webp(&[(b"VP8X", &extended(2)), (b"ANMF", &frame(1))]);
    assert!(message(&file).contains("larger than its area"));

    // Opacities that are not compressed, with each way to predict them.
    let lossy = part_of("lossy.webp", b"VP8 ");
    let alpha = |kind: u8| [vec![kind], (0..67 * 67).map(|i| (i % 5) as u8).collect()].concat();
    let of = |kind| decode(&webp(&[(b"ALPH", &alpha(kind)), (b"VP8 ", &lossy)]), 1 << 16).unwrap().alpha.unwrap();
    assert_eq!(of(0)[..6], [0, 1, 2, 3, 4, 0]);
    assert_eq!((&of(4)[..6], of(4)[67]), (&[0, 1, 3, 6, 10, 10][..], 2));
    assert_eq!((of(8)[5], of(8)[67], of(8)[68]), (10, 2, 4));
    // The pixel to the left, 2, with that above, 1, less that in the corner, 0.
    assert_eq!((of(12)[67], of(12)[68]), (2, 6));
    for (kind, length, text) in [(0, 9, "not complete"), (2, 4490, "unknown compression"), (0, 0, "empty")] {
        let file = webp(&[(b"ALPH", &alpha(kind)[..length]), (b"VP8 ", &lossy)]);
        assert!(message(&file).contains(text), "{text}");
    }
}

#[test]
fn errors_of_webp_files() {
    assert!(message(&webp(&[])).contains("no picture"));
    assert!(message(&webp(&[(b"EXIF", b"abc")])).contains("no picture"));
    let lossless = part_of("lossless.webp", b"VP8L");
    let lossy = part_of("lossy.webp", b"VP8 ");
    for (name, data) in [(b"VP8L", &lossless), (b"VP8 ", &lossy)] {
        assert!(decode(&webp(&[(name, data)]), 1 << 16).is_ok());
        assert!(message(&webp(&[(name, &data[..data.len() / 2])])).contains("not complete"));
        let mut bad = data.clone();
        (bad[0], bad[3]) = (0, 0);
        assert!(decode(&webp(&[(name, &bad)]), 1 << 16).is_err());
    }
    let mut other = lossless.clone();
    other[4] |= 0x20;
    assert!(matches!(decode(&webp(&[(b"VP8L", &other)]), 1 << 16).unwrap_err().kind, ErrorKind::Unsupported(_)));
    let mut other = lossy.clone();
    other[0] |= 1;
    assert!(message(&webp(&[(b"VP8 ", &other)])).contains("no key frame"));
    other[0] = other[0] & !1 | 0xE;
    assert!(matches!(decode(&webp(&[(b"VP8 ", &other)]), 1 << 16).unwrap_err().kind, ErrorKind::Unsupported(_)));
    other[6..10].fill(0);
    assert!(message(&webp(&[(b"VP8 ", &other)])).contains("empty"));
}

#[test]
fn packed_bits() {
    let of = |data: &[u8]| {
        let mut block = data.to_vec();
        block.resize(16, 0);
        decode(&tiff(&block, &[&gray(&[(259, 3, &[32773]), (279, 4, &[data.len() as u32])])]), 4)
    };
    // 128 does nothing, and more than the pixels does not matter.
    assert_eq!(of(&[128, 1, 5, 6, 128, 255, 7]).unwrap().data, [5, 6, 7, 7]);
    assert_eq!(of(&[2, 1, 2, 3, 200, 9, 200, 9]).unwrap().data, [1, 2, 3, 9]);
    assert!(of(&[3, 1, 2, 3]).unwrap_err().message.contains("not complete"));
    assert!(of(&[2, 1, 2, 3, 200]).unwrap_err().message.contains("not complete"));
}

/// Strips that all have the same data, which is far longer than one of them.
#[test]
fn strips_that_share_their_data() {
    let of = |compression: u32, data: &[u8], strips: u32| {
        let places = vec![8; strips as usize];
        let lengths = vec![data.len() as u32; strips as usize];
        let fields: [Field<'_>; 6] = [
            (256, 3, &[1]),
            (257, 4, &[strips]),
            (278, 3, &[1]),
            (259, 3, &[compression]),
            (273, 4, &places),
            (279, 4, &lengths),
        ];
        decode(&tiff(data, &[&gray(&fields)]), u64::from(strips))
    };
    let start = std::time::Instant::now();
    assert_eq!(of(1, &[7; 1 << 20], 20000).unwrap().data, vec![7; 20000]);
    assert_eq!(of(32773, &[129, 7].repeat(20000), 5000).unwrap().data, vec![7; 5000]);
    assert!(start.elapsed() < std::time::Duration::from_secs(3), "{:?}", start.elapsed());
    let packed = encode_zlib(&[7; 1 << 20], Level::Default);
    assert_eq!(of(8, &packed, 20).unwrap().data, [7; 20]);
    assert_eq!(of(8, &packed, 100).unwrap_err().kind, ErrorKind::LimitExceeded);
}
