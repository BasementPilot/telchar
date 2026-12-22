//! Codes as others see them. The pictures were read by the decoder in MuPDF
//! (ZXing). `tools/verify_barcodes.py` does that with thousands of codes.
#![allow(clippy::unwrap_used, missing_docs)]

use telchar_barcodes::{AztecOptions, Barcode, DataMatrixShape, Pdf417Options, QrLevel, QrOptions};
use telchar_syntax::ErrorKind;

fn picture(code: &Barcode) -> Vec<String> {
    let row = |y| (0..code.width()).map(|x| if code.is_dark(x, y) { '#' } else { '.' }).collect();
    (0..code.height()).map(row).collect()
}

fn qr(level: QrLevel) -> QrOptions {
    QrOptions { level, ..QrOptions::default() }
}

#[test]
fn matrix_codes() {
    let code = Barcode::qr_code("01234567", &QrOptions::default()).unwrap();
    let expected = [
        "#######...###.#######",
        "#.....#.###...#.....#",
        "#.###.#..##...#.###.#",
        "#.###.#..#.##.#.###.#",
        "#.###.#.##.##.#.###.#",
        "#.....#....#..#.....#",
        "#######.#.#.#.#######",
        ".....................",
        "#.#.#.#...#.#...#..#.",
        "##.#....#.##.#.#...#.",
        "...##.###.##.###.###.",
        "##..##.#.#.###.##..#.",
        "..#..###.###.###....#",
        "........#.#...#....#.",
        "#######.....#...#...#",
        "#.....#...#...#..#.##",
        "#.###.#.###.#.#.###.#",
        "#.###.#..#.#.#.#.###.",
        "#.###.#.##.#.###..#.#",
        "#.....#....###.###...",
        "#######.#..#.###..#.#",
    ];
    assert_eq!(picture(&code), expected);
    assert_eq!((code.quiet_zone(), code.text(), code.is_linear()), ((4, 4), "01234567", false));

    let code = Barcode::data_matrix("123456", DataMatrixShape::Square).unwrap();
    let expected = [
        "#.#.#.#.#.",
        "##..#.##.#",
        "##.....#..",
        "##...###.#",
        "##....#...",
        "#.....####",
        "###.##....",
        "####.##..#",
        "#..###.#..",
        "##########",
    ];
    assert_eq!(picture(&code), expected);
    assert_eq!(code.quiet_zone(), (1, 1));
    let code = Barcode::data_matrix("123456", DataMatrixShape::Rectangle).unwrap();
    assert_eq!((code.width(), code.height()), (18, 8));
}

#[test]
fn bars() {
    for (code, expected) in [
        (Barcode::code_128("A1"), "##.#..#....#.#...##...#..###..##.#....#..##.##...###.#.##"),
        (Barcode::ean_8("9638507"), "#.#...#.##.#.####.####.#.##.###.#.#.#..###.###..#.#...#..#.###..#.#"),
        (Barcode::itf("12"), "#.#.###.#...#.#.###...###.#"),
        (Barcode::code_39("A"), "#...#.###.###.#.###.#.#...#.###.#...#.###.###.#"),
    ] {
        let code = code.unwrap();
        assert_eq!(picture(&code), [expected]);
        assert!(code.is_linear());
    }
    let code = Barcode::ean_13("4006381333931").unwrap();
    assert_eq!(code.quiet_zone(), (11, 7));
    // The same code with a zero at the beginning.
    let (upc, ean) = (Barcode::upc_a("036000291452").unwrap(), Barcode::ean_13("0036000291452").unwrap());
    assert_eq!(picture(&upc), picture(&ean));
}

#[test]
fn gs1() {
    let elements = [("01", "09501101530003"), ("10", "AB-123"), ("21", "7")];
    let code = Barcode::gs1_128(&elements).unwrap();
    assert_eq!(code.text(), "(01)09501101530003(10)AB-123(21)7");
    // Start C and FNC1 are the mark of GS1-128.
    assert!(picture(&code)[0].starts_with("##.#..###..####.#.###."));
    let code = Barcode::gs1_data_matrix(&elements, DataMatrixShape::Square).unwrap();
    assert_eq!(code.text(), "(01)09501101530003(10)AB-123(21)7");
    let error = Barcode::gs1_128(&[("01", "09501101530004")]).unwrap_err();
    assert!(error.message.contains("check digit 3"), "{error}");
    let long = "1".repeat(47);
    assert_eq!(Barcode::gs1_128(&[("10", &long)]).unwrap_err().kind, ErrorKind::LimitExceeded);
    assert!(Barcode::gs1_128(&[("10", &long[..46])]).is_ok());
}

/// The capacities that the standards state.
#[test]
fn capacities() {
    for (level, digits, capitals, bytes) in [
        (QrLevel::Low, 7089, 4296, 2953),
        (QrLevel::Medium, 5596, 3391, 2331),
        (QrLevel::Quartile, 3993, 2420, 1663),
        (QrLevel::High, 3057, 1852, 1273),
    ] {
        for (text, count) in [("1", digits), ("A", capitals), ("a", bytes)] {
            assert_eq!(Barcode::qr_code(&text.repeat(count), &qr(level)).unwrap().width(), 177, "{level:?} {text}");
            let error = Barcode::qr_code(&text.repeat(count + 1), &qr(level)).unwrap_err();
            assert_eq!(error.kind, ErrorKind::LimitExceeded, "{level:?} {text}");
        }
        assert!(Barcode::qr_code_of_bytes(&vec![0xFF; bytes], &qr(level)).is_ok());
        assert!(Barcode::qr_code_of_bytes(&vec![0xFF; bytes + 1], &qr(level)).is_err());
    }
    let square = DataMatrixShape::Square;
    for (text, count) in [("1", 3116), ("A", 2335), ("a", 2335)] {
        assert_eq!(Barcode::data_matrix(&text.repeat(count), square).unwrap().width(), 144, "{text}");
        let error = Barcode::data_matrix(&text.repeat(count + 1), square).unwrap_err();
        assert_eq!(error.kind, ErrorKind::LimitExceeded, "{text}");
    }
    assert!(Barcode::data_matrix_of_bytes(&[0xFF; 1555], square).is_ok());
    assert!(Barcode::data_matrix_of_bytes(&[0xFF; 1556], square).is_err());
    // Rectangles are small.
    assert!(Barcode::data_matrix(&"1".repeat(98), DataMatrixShape::Rectangle).is_ok());
    assert!(Barcode::data_matrix(&"1".repeat(99), DataMatrixShape::Rectangle).is_err());
}

#[test]
fn options_of_qr_codes() {
    let wide = |options: &QrOptions, text| Barcode::qr_code(text, options).unwrap().width();
    assert_eq!(wide(&QrOptions { min_version: 5, ..QrOptions::default() }, "A"), 37);
    assert_eq!(wide(&qr(QrLevel::Low), "https://example.org/"), 25);
    assert_eq!(wide(&qr(QrLevel::High), "https://example.org/"), 29);
    // The mark for UTF-8 takes 12 bits.
    let plain = QrOptions { mark_utf8: false, ..QrOptions::default() };
    assert_eq!(wide(&plain, "äöüäöüaa"), 21);
    assert_eq!(wide(&QrOptions::default(), "äöüäöüaa"), 25);
    for min_version in [0, 41] {
        assert!(Barcode::qr_code("A", &QrOptions { min_version, ..QrOptions::default() }).is_err());
    }
}

#[test]
fn wrong_contents() {
    let square = DataMatrixShape::Square;
    let options = QrOptions::default();
    for (name, result) in [
        ("empty QR", Barcode::qr_code("", &options)),
        ("empty bytes", Barcode::qr_code_of_bytes(&[], &options)),
        ("empty Data Matrix", Barcode::data_matrix("", square)),
        ("empty Data Matrix of bytes", Barcode::data_matrix_of_bytes(&[], square)),
        ("no elements", Barcode::gs1_data_matrix(&[], square)),
        ("empty Code 128", Barcode::code_128("")),
        ("umlaut in Code 128", Barcode::code_128("ä")),
        ("empty Code 39", Barcode::code_39("")),
        ("small letter in Code 39", Barcode::code_39("a")),
        ("asterisk in Code 39", Barcode::code_39("A*")),
        ("odd ITF", Barcode::itf("123")),
        ("empty ITF", Barcode::itf("")),
        ("letters in ITF", Barcode::itf("1A")),
        ("umlaut in ITF", Barcode::itf("ä")),
        ("wrong check digit", Barcode::itf_14("15400141288764")),
        ("umlauts in EAN", Barcode::ean_8("äöüa")),
    ] {
        assert_eq!(result.unwrap_err().kind, ErrorKind::OutOfRange, "{name}");
    }
    for result in [
        Barcode::code_128(&"A".repeat(81)),
        Barcode::code_39(&"A".repeat(81)),
        Barcode::itf(&"1".repeat(82)),
        Barcode::qr_code(&"1".repeat(1_000_000), &options),
        Barcode::data_matrix(&"1".repeat(1_000_000), square),
    ] {
        assert_eq!(result.unwrap_err().kind, ErrorKind::LimitExceeded);
    }
}

/// Outlines enclose exactly the dark modules: crossing edges to the left of
/// a module are counted, as a program that fills the path does it.
#[test]
fn outlines_cover_the_dark_modules() {
    for code in [
        Barcode::qr_code("https://example.org/outlines", &qr(QrLevel::High)).unwrap(),
        Barcode::data_matrix("outlines", DataMatrixShape::Rectangle).unwrap(),
        Barcode::code_128("outlines").unwrap(),
    ] {
        let outlines = code.outlines();
        for y in 0..code.height() {
            for x in 0..code.width() {
                let mut winding = 0;
                for outline in &outlines {
                    for (a, b) in outline.iter().zip(outline.iter().cycle().skip(1)) {
                        assert!((a.0 == b.0) != (a.1 == b.1), "edges are straight");
                        if a.0 == b.0 && a.0 <= x {
                            winding += i32::from(a.1 <= y && y < b.1) - i32::from(b.1 <= y && y < a.1);
                        }
                    }
                }
                assert_eq!(winding, -i32::from(code.is_dark(x, y)), "{x} {y}");
            }
        }
    }
}

#[test]
fn space_for_a_logo() {
    let options = |level, logo_percent| QrOptions { level, logo_percent, ..QrOptions::default() };
    let text = "https://example.org/";
    let plain = Barcode::qr_code(text, &qr(QrLevel::High)).unwrap();
    assert_eq!(plain.logo_space(), 0);
    for percent in [1, 10, 20, 25, 30] {
        let code = Barcode::qr_code(text, &options(QrLevel::High, percent)).unwrap();
        let (side, space) = (code.width(), code.logo_space());
        assert!(space % 2 == 1 && space * 100 >= side * usize::from(percent), "{percent} {side} {space}");
        assert!(space * 100 < side * usize::from(percent) + 200, "{percent} {side} {space}");
        let middle = (side - space) / 2..(side + space) / 2;
        assert!(middle.clone().all(|y| middle.clone().all(|x| !code.is_dark(x, y))), "{percent}");
    }
    // Less correction needs a smaller logo, and no code permits a large one.
    assert!(Barcode::qr_code(text, &options(QrLevel::Low, 10)).is_ok());
    for (level, percent) in [(QrLevel::Low, 30), (QrLevel::High, 50), (QrLevel::High, 100), (QrLevel::High, 255)] {
        let error = Barcode::qr_code(text, &options(level, percent)).unwrap_err();
        assert_eq!(error.kind, ErrorKind::OutOfRange);
        assert!(error.message.contains("logo"), "{error}");
    }
    // Too much text is another error.
    let error = Barcode::qr_code(&"a".repeat(1274), &options(QrLevel::High, 20)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::LimitExceeded);
}

#[test]
fn finders() {
    let code = Barcode::qr_code("finders", &QrOptions::default()).unwrap();
    let (finders, rest) = code.split_finders();
    // 33 dark modules in each.
    let count = |code: &Barcode| picture(code).concat().matches('#').count();
    assert_eq!((count(&finders), count(&finders) + count(&rest)), (99, count(&code)));
    assert!(finders.is_dark(20, 0) && finders.is_dark(0, 20) && !finders.is_dark(20, 20) && !rest.is_dark(0, 0));
    assert_eq!((finders.width(), finders.height(), finders.quiet_zone()), (21, 21, (4, 4)));
    // A Micro QR code has one.
    for text in ["1", "12345", "FINDERS", "all fifteen byt"] {
        let code = Barcode::micro_qr_code(text, QrLevel::Low).unwrap();
        let (finders, rest) = code.split_finders();
        assert_eq!((count(&finders), count(&finders) + count(&rest)), (33, count(&code)), "{text}");
    }
    let code = Barcode::data_matrix("finders", DataMatrixShape::Square).unwrap();
    let (finders, rest) = code.split_finders();
    assert_eq!((count(&finders), rest), (0, code));
}

#[test]
fn aztec_codes() {
    let options = AztecOptions::default();
    let code = Barcode::aztec("Aztec 1", &options).unwrap();
    let expected: [&str; 15] = [
        "....#.###..##.#",
        "..##.##....####",
        ".###.....##.##.",
        ".#############.",
        "####.......##..",
        "..##.#####.#.##",
        "####.#...#.##..",
        ".#.#.#.#.#.#.#.",
        "##.#.#...#.#...",
        ".###.#####.##.#",
        ".###.......##.#",
        "...##########..",
        "##..##...##..##",
        ".#.##...###.#..",
        "...##..#.###..#",
    ];
    assert_eq!(picture(&code), expected);
    assert_eq!((code.quiet_zone(), code.text()), ((0, 0), "Aztec 1"));
    // The capacities that the standard states for the largest code.
    for (text, count) in [("1", 3832), ("A", 3067)] {
        assert_eq!(Barcode::aztec(&text.repeat(count), &options).unwrap().width(), 151, "{text}");
        let error = Barcode::aztec(&text.repeat(count + 2), &options).unwrap_err();
        assert_eq!(error.kind, ErrorKind::LimitExceeded, "{text}");
    }
    assert_eq!(Barcode::aztec_of_bytes(&[0xC1; 1914], &options).unwrap().width(), 151);
    assert!(Barcode::aztec_of_bytes(&[0xC1; 1920], &options).is_err());
    // More correction makes the code larger.
    let more = AztecOptions { correction_percent: 80 };
    assert!(Barcode::aztec("Aztec 1", &more).unwrap().width() > 15);
    for result in [
        Barcode::aztec("", &options),
        Barcode::aztec_of_bytes(&[], &options),
        Barcode::aztec("A", &AztecOptions { correction_percent: 4 }),
        Barcode::aztec("A", &AztecOptions { correction_percent: 96 }),
    ] {
        assert_eq!(result.unwrap_err().kind, ErrorKind::OutOfRange);
    }
    assert_eq!(Barcode::aztec(&"1".repeat(1_000_000), &options).unwrap_err().kind, ErrorKind::LimitExceeded);
}

#[test]
fn pdf417_codes() {
    let options = Pdf417Options { columns: Some(1), level: Some(1), row_height: 3 };
    let code = Barcode::pdf417("PDF417", &options).unwrap();
    let expected: [&str; 9] = [
        "########.#.#.#...#####.#.#.#####..#####.#.#..#####.###.#.#.###......#######.#...#.#..#",
        "########.#.#.#...####.#.#...#.....##.##.....####.#.####.#.#..#......#######.#...#.#..#",
        "########.#.#.#...##.#.#.#####.....#.##.#.....###...#.#.#...####.....#######.#...#.#..#",
        "########.#.#.#...##.#.####..#####.#.#....##.....##.##.#.####.#####..#######.#...#.#..#",
        "########.#.#.#...####.#.###...###.####..#.###..###.####.#.###..###..#######.#...#.#..#",
        "########.#.#.#...#####.#.###....#.#.###.....#..##..####.#.####...#..#######.#...#.#..#",
        "########.#.#.#...###.#..###.#####.##.##....#...#...#.#..###.###.....#######.#...#.#..#",
        "########.#.#.#...#.#.######...###.##...#.....###.#.#.#.######.###...#######.#...#.#..#",
        "########.#.#.#...#.#..##.#####....#..###......#.##.######.#..##...#.#######.#...#.#..#",
    ];
    let rows = picture(&code);
    assert_eq!(rows.iter().step_by(3).collect::<Vec<_>>(), expected.iter().collect::<Vec<_>>());
    assert!(rows.chunks(3).all(|rows| rows[0] == rows[1] && rows[0] == rows[2]));
    assert_eq!((code.quiet_zone(), code.text(), code.width()), ((2, 2), "PDF417", 86));
    // The capacities that the standard states.
    let low = Pdf417Options { level: Some(0), ..Pdf417Options::default() };
    for (text, count) in [("1", 2710), ("A", 1850)] {
        assert!(Barcode::pdf417(&text.repeat(count), &low).is_ok(), "{text}");
        let error = Barcode::pdf417(&text.repeat(count + 1), &low).unwrap_err();
        assert_eq!(error.kind, ErrorKind::LimitExceeded, "{text}");
    }
    assert!(Barcode::pdf417_of_bytes(&[0xFF; 1108], &low).is_ok());
    assert!(Barcode::pdf417_of_bytes(&[0xFF; 1109], &low).is_err());
    // At most 90 rows, and at least 3.
    let narrow = Pdf417Options { columns: Some(1), ..low };
    assert_eq!(Barcode::pdf417(&"A".repeat(174), &narrow).unwrap().height(), 270);
    assert_eq!(Barcode::pdf417(&"A".repeat(175), &narrow).unwrap_err().kind, ErrorKind::LimitExceeded);
    assert_eq!(Barcode::pdf417("A", &Pdf417Options { columns: Some(30), ..low }).unwrap().height(), 9);
    let default = Pdf417Options::default();
    for result in [
        Barcode::pdf417("", &default),
        Barcode::pdf417_of_bytes(&[], &default),
        Barcode::pdf417("A", &Pdf417Options { columns: Some(0), ..default }),
        Barcode::pdf417("A", &Pdf417Options { columns: Some(31), ..default }),
        Barcode::pdf417("A", &Pdf417Options { level: Some(9), ..default }),
        Barcode::pdf417("A", &Pdf417Options { row_height: 2, ..default }),
        Barcode::pdf417("A", &Pdf417Options { row_height: 101, ..default }),
    ] {
        assert_eq!(result.unwrap_err().kind, ErrorKind::OutOfRange);
    }
    assert_eq!(Barcode::pdf417(&"1".repeat(1_000_000), &default).unwrap_err().kind, ErrorKind::LimitExceeded);
}
