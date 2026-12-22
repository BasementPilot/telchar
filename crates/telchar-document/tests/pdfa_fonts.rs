//! Embedding given fonts while converting to PDF/A (ADR 0051).
//!
//! With the variable `PDFA_CASES`, the new files are written to that folder;
//! `tools/verify_pdfa.py` compares them with veraPDF.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::collections::BTreeMap;
use telchar_document::{Document, PdfaConversion, PdfaLevel, PdfaOptions};
use telchar_fonts::{EmbeddedProgram, Font, subset_with_codes};
use telchar_syntax::{Dictionary, IndirectBody, Object};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn font(name: &str) -> Font {
    Font::parse(data(name)).unwrap()
}

/// One page that shows a string (in angle brackets) with the font `/F`, which
/// is object 5, or the dictionary itself. Streams are `<<…>> stream:data`.
fn page(string: &str, font: &str, objects: &[String], catalog: &str) -> Vec<u8> {
    let content = format!("BT /F 20 Tf 10 10 Td {string} Tj ET");
    let mut bodies = vec![
        format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
        format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 50]/Contents 4 0 R/Resources<</ProcSet[/PDF]/Font<</F {font}>>>>>>"
        ),
        format!("<<>> stream:{content}"),
    ];
    bodies.extend(objects.iter().cloned());
    let (mut out, mut offsets) = ("%PDF-1.6\n%\u{e4}\u{e4}\n".to_owned(), Vec::new());
    for (index, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        let body = match body.split_once(">> stream:") {
            Some((dict, data)) => format!("{dict}/Length {}>>\nstream\n{data}\nendstream", data.len()),
            None => body.clone(),
        };
        out += &format!("{} 0 obj\n{body}\nendobj\n", index + 1);
    }
    let (start, size) = (out.len(), offsets.len() + 1);
    out += &format!("xref\n0 {size}\n0000000000 65535 f \n");
    offsets.iter().for_each(|offset| out += &format!("{offset:010} 00000 n \n"));
    out += &format!("trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF");
    out.into_bytes()
}

fn width(font: &Font, c: char) -> f64 {
    let glyph = font.glyph_index(c).unwrap_or(0);
    f64::from(font.advance(glyph)) * 1000.0 / f64::from(font.metrics().units_per_em)
}

/// A simple font with the widths of a font file for the codes 65 to 122.
fn simple(font: &Font, subtype: &str, name: &str, more: &str) -> String {
    let widths: String = ('A'..='z').map(|c| format!("{:.2} ", width(font, c))).collect();
    format!("<</Type/Font/Subtype/{subtype}/BaseFont/{name}/FirstChar 65/LastChar 122/Widths[{widths}]{more}>>")
}

fn convert(bytes: &[u8], level: PdfaLevel, options: &PdfaOptions) -> PdfaConversion {
    Document::open(bytes).unwrap().convert_to_pdfa(level, options).unwrap()
}

/// The new file, which follows the rules, and has the same text.
fn converted(name: &str, bytes: &[u8], level: PdfaLevel, options: &PdfaOptions) -> Vec<u8> {
    let result = convert(bytes, level, options);
    let pdf = result.pdf.unwrap_or_else(|| panic!("{name}: {:?}", result.problems));
    let embedded = result.changes.iter().filter(|c| c.what.contains("was embedded from the font file"));
    assert_eq!(embedded.map(|c| (c.count, c.is_loss)).collect::<Vec<_>>(), [(1, false)], "{name}");
    let (old, new) = (Document::open(bytes).unwrap(), Document::open(&pdf).unwrap());
    let text = |doc: &Document<'_>| doc.page_text(&doc.pages().unwrap()[0]).unwrap().text();
    assert_eq!(text(&old), text(&new), "{name}");
    assert_eq!(new.check(), [], "{name}");
    assert!(convert(&pdf, level, options).changes.is_empty(), "{name}");
    if let Some(folder) = std::env::var_os("PDFA_CASES") {
        let level = level.to_string();
        let path = std::path::Path::new(&folder).join(format!("converted-{name}-{}.pdf", &level["PDF/A-".len()..]));
        std::fs::write(path, &pdf).unwrap();
    }
    pdf
}

/// Why a font was not embedded.
fn reason(bytes: &[u8], options: &PdfaOptions) -> String {
    let result = convert(bytes, PdfaLevel::A3b, options);
    assert!(result.pdf.is_none());
    let reasons = result.problems.iter().filter(|p| p.clause == "9.9").map(|p| p.message.clone());
    reasons.collect::<Vec<_>>().join("\n")
}

fn dictionary(pdf: &[u8], key: &str) -> Dictionary {
    let doc = Document::open(pdf).unwrap();
    let found = doc.file().object_ids().find_map(|id| match doc.file().get(id).unwrap() {
        Some(IndirectBody::Object(Object::Dictionary(dict))) if dict.contains_key(key) => Some(dict),
        _ => None,
    });
    found.unwrap()
}

fn program(pdf: &[u8], key: &str) -> EmbeddedProgram {
    let doc = Document::open(pdf).unwrap();
    let id = dictionary(pdf, key).get_reference(key).unwrap();
    let Some(IndirectBody::Stream(stream)) = doc.file().get(id).unwrap() else { panic!() };
    EmbeddedProgram::parse(&doc.stream_data(&stream).unwrap()).unwrap()
}

#[test]
fn truetype_files() {
    let inter = font("Inter-Regular.ttf");
    let options = PdfaOptions::new().font(inter.clone());
    let cases = [
        ("win", "TrueType", "InterVariable", "/Encoding/WinAnsiEncoding", "<416273>"),
        // The encoding becomes one that PDF/A permits.
        ("standard", "Type1", "InterVariable,Regular", "", "<416273>"),
        ("mac", "Type1", "ABCDEF+InterVariable-Regular", "/Encoding/MacRomanEncoding", "<416273>"),
        ("other", "MMType1", "InterVariable", "/Encoding<</Differences[65/eacute/Alpha/ydieresis]>>", "<41426143>"),
    ];
    for (name, subtype, base, encoding, string) in cases {
        let mut dict = simple(&inter, subtype, base, encoding);
        if name == "other" {
            let widths: String = "éΑÿ".chars().map(|c| format!("{:.2} ", width(&inter, c))).collect();
            let a = format!("{:.2}", width(&inter, 'a'));
            let zeros = "0 ".repeat(29);
            dict = format!(
                "<</Type/Font/Subtype/{subtype}/BaseFont/{base}/FirstChar 65/LastChar 97/Widths[{widths}{zeros}{a}]{encoding}>>"
            );
        }
        for level in [PdfaLevel::A3b, PdfaLevel::A3u, PdfaLevel::A4] {
            let pdf = converted(&format!("font-{name}"), &page(string, "5 0 R", &[dict.clone()], ""), level, &options);
            let new = dictionary(&pdf, "BaseFont");
            assert!(new.get_name("Subtype").is_some_and(|s| *s == "TrueType"));
            let base = String::from_utf8(new.get_name("BaseFont").unwrap().as_bytes().to_vec()).unwrap();
            assert!(base.len() == 20 && base.ends_with("+InterVariable"), "{base}");
            // Only what is shown is in the file.
            let map = program(&pdf, "FontFile2").subtable(3, 1).unwrap().clone();
            assert_eq!(map.len(), (string.len() - 2) / 2, "{name}");
        }
        // A font in the resources themselves.
        converted(&format!("font-direct-{name}"), &page(string, &dict, &[], ""), PdfaLevel::A3b, &options);
    }
}

#[test]
fn cff_files() {
    let file = font("TelcharTestCFF.otf");
    let dict = simple(&file, "TrueType", "Some,Bold", "/Encoding/WinAnsiEncoding");
    let options = PdfaOptions::new().font_for("Some-Bold", file);
    let pdf = converted("font-cff", &page("<4142>", "5 0 R", &[dict], ""), PdfaLevel::A3u, &options);
    let new = dictionary(&pdf, "BaseFont");
    assert!(new.get_name("Subtype").is_some_and(|s| *s == "Type1"));
    assert_eq!(program(&pdf, "FontFile3").glyph_names().collect::<Vec<_>>().len(), 3);

    let file = font("TelcharTestCID.otf");
    let c = ('A'..='Z').find(|&c| file.glyph_index(c).is_some_and(|g| g != 0)).unwrap();
    let dict = simple(&file, "Type1", "Some", "/Encoding/WinAnsiEncoding");
    let bytes = page(&format!("<{:02X}>", c as u32), "5 0 R", &[dict], "");
    converted("font-cid", &bytes, PdfaLevel::A3b, &PdfaOptions::new().font_for("Some", file));
}

#[test]
fn fonts_with_codes() {
    let inter = font("Inter-Regular.ttf");
    let codes: BTreeMap<u8, u16> = [(0x61, 'x'), (0x62, 'y')].map(|(b, c)| (b, inter.glyph_index(c).unwrap())).into();
    let file = Font::parse(subset_with_codes(&inter, &codes).unwrap()).unwrap();
    let widths = format!("{:.2} {:.2}", width(&inter, 'x'), width(&inter, 'y'));
    let dict = |name: &str, more: &str| {
        format!(
            "<</Type/Font/Subtype/TrueType/BaseFont/{name}/FirstChar 97/LastChar 98/Widths[{widths}]\
             /FontDescriptor 6 0 R{more}>>"
        )
    };
    let descriptor = |flags: u32| {
        format!(
            "<</Type/FontDescriptor/FontName/Dings/Flags {flags}/FontBBox[0 0 9 9]/ItalicAngle 0/Ascent 9/Descent 0\
             /CapHeight 9/StemV 9>>"
        )
    };
    let options = PdfaOptions::new().font_for("Dings", file);
    let bytes = page("<6162>", "5 0 R", &[dict("Dings", ""), descriptor(4)], "");
    let pdf = converted("font-symbolic", &bytes, PdfaLevel::A3b, &options);
    assert!(!dictionary(&pdf, "BaseFont").contains_key("Encoding"));
    assert_eq!(program(&pdf, "FontFile2").subtable(3, 0).unwrap().len(), 2);
    // Its codes are not those of Latin text.
    let bytes = page("<6162>", "5 0 R", &[dict("Dings", "/Encoding/WinAnsiEncoding"), descriptor(32)], "");
    assert!(reason(&bytes, &options).contains("no glyph for 2 of the characters"));
}

#[test]
fn composite_fonts() {
    let inter = font("Inter-Regular.ttf");
    let options = PdfaOptions::new().font(inter.clone());
    let unicode = "<<>> stream:/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
                   /CMapName /X def /CMapType 2 def\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
                   2 beginbfchar <0007> <0041> <0009> <00E9> endbfchar\nendcmap end end";
    let fonts = |more: &str, (a, b): (f64, f64)| {
        vec![
            format!(
                "<</Type/Font/Subtype/Type0/BaseFont/InterVariable/Encoding/Identity-H/DescendantFonts[6 0 R]{more}>>"
            ),
            format!(
                "<</Type/Font/Subtype/CIDFontType2/BaseFont/InterVariable/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)\
                 /Supplement 0>>/W[7[{a:.2}]9[{b:.2}]]>>"
            ),
            unicode.to_owned(),
        ]
    };
    let widths = (width(&inter, 'A'), width(&inter, 'é'));
    let bytes = page("<00070009>", "5 0 R", &fonts("/ToUnicode 7 0 R", widths), "");
    let pdf = converted("font-composite", &bytes, PdfaLevel::A3u, &options);
    assert!(dictionary(&pdf, "CIDToGIDMap").get_reference("CIDToGIDMap").is_some());
    // The numbers of glyphs say nothing without the characters.
    let bytes = page("<00070009>", "5 0 R", &fonts("", widths), "");
    assert!(reason(&bytes, &options).contains("does not say what 2 of the codes mean"));
    let bytes = page("<00070009>", "5 0 R", &fonts("/ToUnicode 7 0 R", (widths.0, widths.1 + 50.0)), "");
    assert!(reason(&bytes, &options).contains("for the code 0009"));
    let vertical: Vec<String> =
        fonts("/ToUnicode 7 0 R", widths).iter().map(|o| o.replace("Identity-H", "Identity-V")).collect();
    assert!(reason(&page("<0007>", "5 0 R", &vertical, ""), &options).contains("vertical writing"));

    // The characters of a CMap that is predefined.
    let fonts = vec![
        "<</Type/Font/Subtype/Type0/BaseFont/Some/Encoding/UniGB-UCS2-H/DescendantFonts[6 0 R]>>".to_owned(),
        format!(
            "<</Type/Font/Subtype/CIDFontType0/BaseFont/Some/CIDSystemInfo<</Registry(Adobe)/Ordering(GB1)\
             /Supplement 4>>/DW {:.2}>>",
            width(&inter, 'A')
        ),
    ];
    let options = PdfaOptions::new().font_for("Some", inter);
    let pdf = converted("font-predefined", &page("<0041>", "5 0 R", &fonts, ""), PdfaLevel::A3b, &options);
    assert!(dictionary(&pdf, "CIDToGIDMap").get_name("Subtype").is_some_and(|s| *s == "CIDFontType2"));
}

#[test]
fn what_does_not_fit() {
    let inter = font("Inter-Regular.ttf");
    let helvetica = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_owned();
    let bytes = page("<4142>", "5 0 R", &[helvetica], "");
    // Another name is no reason to take the font.
    assert_eq!(reason(&bytes, &PdfaOptions::new().font(inter.clone())), "");
    let options = PdfaOptions::new().font_for("Helvetica", inter.clone());
    assert!(reason(&bytes, &options).contains("it has other widths"), "{}", reason(&bytes, &options));

    let dict = simple(&inter, "Type1", "InterVariable", "/Encoding<</Differences[65/uni4E00]>>");
    let bytes = page("<4142>", "5 0 R", &[dict], "");
    assert!(reason(&bytes, &PdfaOptions::new().font(inter.clone())).contains("no glyph for 1 of the characters"));

    // fsType 2: only with the permission of the owner.
    let mut forbidden = data("Inter-Regular.ttf");
    let at = forbidden.windows(4).position(|w| w == b"OS/2").unwrap() + 8;
    let table = u32::from_be_bytes(forbidden[at..at + 4].try_into().unwrap()) as usize;
    forbidden[table + 9] = 2;
    let options = PdfaOptions::new().font(Font::parse(forbidden).unwrap());
    let bytes = page("<4142>", "5 0 R", &[simple(&inter, "Type1", "InterVariable", "")], "");
    assert!(reason(&bytes, &options).contains("licence"));

    // Text that nobody sees needs no font.
    let bytes = page("3 Tr <4142>", "5 0 R", &[simple(&inter, "Type1", "InterVariable", "")], "");
    let result = convert(&bytes, PdfaLevel::A3b, &PdfaOptions::new().font(inter));
    assert!(result.pdf.is_some() && !result.changes.iter().any(|c| c.what.contains("font")));
}

#[test]
fn fonts_for_typing_get_all_characters() {
    let inter = font("Inter-Regular.ttf");
    let dict = simple(&inter, "TrueType", "InterVariable", "/Encoding/WinAnsiEncoding");
    let form = "/AcroForm<</Fields[]/DR<</Font<</F 5 0 R>>>>>>";
    let bytes = page("<4142>", "5 0 R", &[dict], form);
    let pdf = converted("font-typed", &bytes, PdfaLevel::A3b, &PdfaOptions::new().font(inter));
    let count = program(&pdf, "FontFile2").subtable(3, 1).unwrap().len();
    // The widths of other codes are not stated, and stay as they are.
    assert!((58..100).contains(&count), "{count}");
}

#[test]
fn long_documents_keep_all_glyphs() {
    let inter = font("Inter-Regular.ttf");
    let options = PdfaOptions::new().font(inter.clone());
    // More different strings than are kept, and only then another letter.
    let letters = |n: usize| -> String { format!("{n:06}").bytes().map(|b| char::from(b - b'0' + b'a')).collect() };
    let strings: String = (0..100_010).map(|n| format!("({}) Tj ", letters(n))).collect();
    let bytes = page(
        &(strings + "(Z)"),
        "5 0 R",
        &[simple(&inter, "TrueType", "InterVariable", "/Encoding/WinAnsiEncoding")],
        "",
    );
    let pdf = convert(&bytes, PdfaLevel::A3b, &options).pdf.unwrap();
    assert_eq!(program(&pdf, "FontFile2").subtable(3, 1).unwrap().len(), 11);
}
