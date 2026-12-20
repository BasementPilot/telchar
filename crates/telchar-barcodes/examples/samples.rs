//! Writes many codes as lines of text, for `tools/verify_barcodes.py`: the
//! kind, the content in hexadecimal digits, the width, the quiet zone on both
//! sides, and the modules.
#![allow(clippy::unwrap_used)]

use std::fmt::Write as _;
use telchar_barcodes::{AztecOptions, Barcode, DataMatrixShape, Pdf417Options, QrLevel, QrOptions};

const LEVELS: [QrLevel; 4] = [QrLevel::Low, QrLevel::Medium, QrLevel::Quartile, QrLevel::High];

/// Numbers that are the same in each run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % limit
    }

    /// A text of parts from different alphabets.
    fn text(&mut self, length: usize, alphabets: &[&str]) -> String {
        let mut out = String::new();
        let mut count = 0;
        while count < length {
            let alphabet: Vec<char> = alphabets[self.below(alphabets.len())].chars().collect();
            let part = (1 + self.below(12)).min(length - count);
            out.extend((0..part).map(|_| alphabet[self.below(alphabet.len())]));
            count += part;
        }
        out
    }
}

struct Samples(String);

impl Samples {
    fn add(&mut self, kind: &str, content: &[u8], code: &Barcode, logo: impl Fn(usize, usize) -> bool) {
        let hex: String = content.iter().map(|b| format!("{b:02x}")).collect();
        let (left, right) = code.quiet_zone();
        write!(self.0, "{kind} {hex} {} {left} {right} ", code.width()).unwrap();
        for y in 0..code.height() {
            self.0.extend((0..code.width()).map(|x| if code.is_dark(x, y) || logo(x, y) { '1' } else { '0' }));
        }
        self.0.push('\n');
    }
}

fn main() {
    let digits = "0123456789";
    let capitals = "ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";
    let small = "abcdefghijklmnopqrstuvwxyz";
    let signs = "!\"#&'()*,;<=>?@[\\]^_`{|}~";
    let latin = "äöüßÄÖÜéèçñ§°";
    let other = "Łódź€Ω中文字漢日本";
    let mut random = Random(1);
    let none = |_, _| false;
    let mut samples = Samples(String::new());

    // Every version with every level, with a text that fills it.
    for version in 1..=40 {
        for level in LEVELS {
            let options = QrOptions { level, min_version: version, ..QrOptions::default() };
            let length = 3 + random.below(12);
            let text = random.text(length, &[digits, capitals, small]);
            samples.add("QRCODE", text.as_bytes(), &Barcode::qr_code(&text, &options).unwrap(), none);
        }
    }
    for i in 0..400 {
        let options = QrOptions { level: LEVELS[i % 4], ..QrOptions::default() };
        let length = 1 + random.below(if i % 10 == 0 { 1200 } else { 120 });
        let alphabets: &[&str] = match i % 3 {
            0 => &[digits, capitals, small],
            1 => &[digits, small, signs, latin],
            _ => &[digits, capitals, small, latin, other],
        };
        let text = random.text(length, alphabets);
        samples.add("QRCODE", text.as_bytes(), &Barcode::qr_code(&text, &options).unwrap(), none);
    }
    // Micro QR: every symbol, with texts that fill it or not.
    for i in 0..400 {
        let level = LEVELS[i % 3];
        let alphabets: &[&str] = match i % 4 {
            0 => &[digits],
            1 => &[digits, capitals],
            2 => &[digits, capitals, small],
            _ => &[small, latin],
        };
        let length = 1 + random.below(36);
        let text = random.text(length, alphabets);
        if let Ok(code) = Barcode::micro_qr_code(&text, level) {
            samples.add("MICROQRCODE", text.as_bytes(), &code, none);
        }
    }
    // GS1 in QR codes, with % among capitals.
    for i in 0..200 {
        let length = 1 + random.below(20);
        let lot = random.text(length, &[digits, "ABCDEFGHIJKLMNOPQRSTUVWXYZ", "%%%-./*:", small]);
        let length = 1 + random.below(20);
        let serial = random.text(length, &[digits, "ABCXYZ%"]);
        let elements = [("01", "09501101530003"), ("10", &*lot), ("21", &*serial), ("17", "261231")];
        let options = QrOptions { level: LEVELS[i % 4], ..QrOptions::default() };
        let code = Barcode::gs1_qr_code(&elements, &options).unwrap();
        samples.add("GS1-QRCODE", code.text().as_bytes(), &code, none);
    }
    // GS1 DataBar: GTINs, and element strings of all kinds.
    for i in 0..300 {
        let gtin = random.text(13, &[digits]);
        let code = Barcode::gs1_databar(&gtin).unwrap();
        samples.add("DATABAR", code.text().as_bytes(), &code, none);
        let check = code.text()[4..].to_owned();
        let length = 1 + random.below(16);
        let lot = random.text(length, &[digits, "ABCDEFGHIJKLMNOPQRSTUVWXYZ", "*,-./", small, "!%&()+:;<=>?_"]);
        let weight = random.text(6, &[digits]);
        let elements: Vec<(&str, &str)> = match i % 4 {
            0 => vec![("01", &check)],
            1 => vec![("01", &check), ("3103", &weight), ("10", &lot)],
            2 => vec![("10", &lot), ("17", "261231"), ("21", &weight)],
            _ => vec![("01", &check), ("10", &lot), ("21", &lot)],
        };
        if let Ok(code) = Barcode::gs1_databar_expanded(&elements) {
            samples.add("GS1-DATABAREXPANDED", code.text().as_bytes(), &code, none);
        }
    }
    // A logo: a checkerboard or a dark square, which covers the middle.
    for i in 0..400 {
        let options = QrOptions { level: LEVELS[i % 4], logo_percent: 8 + (i % 23) as u8, ..QrOptions::default() };
        let length = 1 + random.below(if i % 10 == 0 { 800 } else { 120 });
        let text = random.text(length, &[digits, capitals, small]);
        if let Ok(code) = Barcode::qr_code(&text, &options) {
            let (middle, space) = (code.width() / 2, code.logo_space() / 2);
            samples.add("QRCODE-LOGO", text.as_bytes(), &code, |x, y| {
                let is_inside = x.abs_diff(middle) <= space && y.abs_diff(middle) <= space;
                is_inside && (i % 2 == 0 || (x + y) % 2 == 0)
            });
        }
    }
    // Data Matrix: lengths up to the largest size.
    for i in 0..500 {
        let length = 1 + random.below(if i % 5 == 0 { 1200 } else { 90 });
        let alphabets: &[&str] = match i % 6 {
            0 => &[digits],
            1 => &[digits, capitals],
            2 => &[small],
            3 => &[digits, capitals, small, signs],
            4 => &[digits, small, latin],
            _ => &[small, other],
        };
        let text = random.text(length, alphabets);
        if let Ok(code) = Barcode::data_matrix(&text, DataMatrixShape::Square) {
            samples.add("DATAMATRIX", text.as_bytes(), &code, none);
        }
        let text: String = text.chars().take(1 + i % 60).collect();
        if let Ok(code) = Barcode::data_matrix(&text, DataMatrixShape::Rectangle) {
            samples.add("DATAMATRIX", text.as_bytes(), &code, none);
        }
    }
    // PDF417 and Aztec: all sizes, levels and modes.
    let controls = "\t\n\r\u{1}\u{1f}";
    for i in 0..700 {
        let length = 1 + random.below(if i % 5 == 0 { 1500 } else { 90 });
        let alphabets: &[&str] = match i % 7 {
            0 => &[digits],
            1 => &[digits, capitals, ". , : "],
            2 => &[small, capitals],
            3 => &[digits, capitals, small, signs, controls],
            4 => &[digits, small, latin],
            5 => &[digits, "0123456789012345678901234567890", capitals, other],
            _ => &[small, other],
        };
        let text = random.text(length, alphabets);
        let options = Pdf417Options {
            level: (i % 3 != 0).then_some((i % 9) as u8),
            columns: (i % 4 == 0).then_some(1 + i % 30),
            ..Pdf417Options::default()
        };
        if let Ok(code) = Barcode::pdf417(&text, &options) {
            // The lowest levels do not repair a spot.
            let kind = if options.level.is_some_and(|level| level < 2) { "PDF417-LOW" } else { "PDF417" };
            samples.add(kind, text.as_bytes(), &code, none);
        }
        let options = AztecOptions { correction_percent: if i % 2 == 0 { 23 } else { (5 + i % 60) as u8 } };
        if let Ok(code) = Barcode::aztec(&text, &options) {
            samples.add("AZTEC", text.as_bytes(), &code, none);
        }
    }
    for i in 0..300 {
        let alphabets: &[&str] =
            if i % 3 == 0 { &[digits, capitals, controls, small] } else { &[digits, capitals, small, signs] };
        let length = 1 + random.below(40);
        let text = random.text(length, alphabets);
        samples.add("CODE128", text.as_bytes(), &Barcode::code_128(&text).unwrap(), none);
        let length = 1 + random.below(30);
        let text = random.text(length, &[digits, capitals]).replace(['*', ':'], "");
        if !text.is_empty() {
            samples.add("CODE39", text.as_bytes(), &Barcode::code_39(&text).unwrap(), none);
        }
        let length = 2 * (3 + random.below(12));
        let text = random.text(length, &[digits]);
        samples.add("ITF", text.as_bytes(), &Barcode::itf(&text).unwrap(), none);
        for (kind, length, code) in [
            ("EAN13", 12, Barcode::ean_13 as fn(&str) -> telchar_syntax::Result<Barcode>),
            ("EAN8", 7, Barcode::ean_8),
            ("UPCA", 11, Barcode::upc_a),
            ("ITF", 13, Barcode::itf_14),
        ] {
            let code = code(&random.text(length, &[digits])).unwrap();
            samples.add(kind, code.text().as_bytes(), &code, none);
        }
        let length = 1 + random.below(12);
        let lot = random.text(length, &[digits, small, "ABCXYZ-./"]);
        let length = 1 + random.below(12);
        let serial = random.text(length, &[digits, "ABCXYZ"]);
        let elements = [("01", "09501101530003"), ("10", &*lot), ("17", "261231"), ("21", &*serial)];
        let code = Barcode::gs1_data_matrix(&elements, DataMatrixShape::Square).unwrap();
        samples.add("GS1-DATAMATRIX", code.text().as_bytes(), &code, none);
        let code = Barcode::gs1_128(&elements[1..]).unwrap();
        samples.add("GS1-CODE128", code.text().as_bytes(), &code, none);
    }
    print!("{}", samples.0);
}
