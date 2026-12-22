//! `telchar stamp`.
#![allow(missing_docs, clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;
use telchar::document::Document;

const FONT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");

fn file(name: &str) -> String {
    format!("{}/../../{name}", env!("CARGO_MANIFEST_DIR"))
}

/// Exit code, standard output and standard error.
fn telchar(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_telchar"))
        .args(args)
        .env_remove("TELCHAR_PASSWORD")
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .output()
        .unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (out.status.code().unwrap(), text(out.stdout), text(out.stderr))
}

/// A new file that is removed at the end.
struct New(PathBuf);

impl New {
    fn file(name: &str) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("stamp-{name}-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    fn name(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for New {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The text of each page.
fn texts(path: &str, password: &str) -> Vec<String> {
    let bytes = std::fs::read(path).unwrap();
    let doc = Document::open_with_password(&bytes, password).unwrap();
    assert!(doc.check().is_empty(), "{:?}", doc.check());
    doc.pages().unwrap().iter().map(|page| doc.page_text(page).unwrap().text()).collect()
}

#[test]
fn page_numbers_headers_and_watermarks() {
    let new = New::file("letter");
    let letter = file("examples/output/letter.pdf");
    let (code, out, errors) = telchar(&[
        "stamp",
        &letter,
        "--output",
        new.name(),
        "--font",
        FONT,
        "--at",
        "bottom-right",
        "--text",
        "Page {page} of {pages}",
        "--at",
        "top",
        "--pages",
        "2-",
        "--start",
        "41",
        "--digits",
        "6",
        "--text",
        "ACME{number}",
        "--at",
        "center",
        "--size",
        "60",
        "--opacity",
        "0.2",
        "--color",
        "#c00000",
        "--below",
        "--pages",
        "1",
        "--text",
        "DRAFT",
        "--picture",
        &file("tests/fixtures/svg/shapes.svg"),
    ]);
    assert_eq!((code, errors.as_str()), (0, ""), "{out}");
    let pages = texts(new.name(), "");
    assert_eq!(pages.len(), 4);
    assert!(pages[0].contains("Page 1 of 4") && pages[0].contains("DRAFT"), "{}", pages[0]);
    assert!(!pages[0].contains("ACME"));
    assert!(pages[1].contains("ACME000041") && pages[3].contains("ACME000043"), "{}", pages[3]);
    assert!(!pages[3].contains("DRAFT"));
    // Still accessible.
    let (code, out, _) = telchar(&["pdfua", new.name()]);
    assert_eq!(code, 0, "{out}");
    // Never overwritten.
    let (code, _, errors) = telchar(&["stamp", &letter, "--output", new.name(), "--font", FONT, "--text", "x"]);
    assert_eq!(code, 2, "{errors}");
}

/// The opacity is for the picture as a whole: neither do its shapes show
/// through each other, nor does the opacity of one of them replace it.
#[test]
fn opacity_of_pictures() {
    let (new, blank) = (New::file("opacity"), New::file("blank"));
    let mut doc = telchar::document::DocumentBuilder::new();
    doc.add_page(telchar::document::PageBuilder::new(telchar::document::Rect::from_size(100.0, 100.0))).unwrap();
    std::fs::write(&blank.0, doc.finish().unwrap()).unwrap();
    let svg = New(blank.0.with_extension("svg"));
    let shapes = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"100\"><rect width=\"60\" height=\"60\"/>\
        <rect x=\"30\" y=\"30\" width=\"60\" height=\"60\"/><rect x=\"70\" width=\"20\" height=\"20\" opacity=\"0.5\"/></svg>";
    std::fs::write(&svg.0, shapes).unwrap();
    let place = ["--at", "center", "--margin", "0", "--width", "100", "--opacity", "0.2"];
    let call = ["stamp", blank.name(), "--output", new.name(), "--picture", svg.name()];
    let (code, _, errors) = telchar(&[&call[..4], &place, &call[4..]].concat());
    assert_eq!((code, errors.as_str()), (0, ""));
    let bytes = std::fs::read(&new.0).unwrap();
    let doc = Document::open(&bytes).unwrap();
    let options = telchar::render::RenderOptions {
        size: telchar::render::Size::Scale(1.0),
        ..telchar::render::RenderOptions::default()
    };
    let picture = telchar::render::render_page(&doc, &doc.pages().unwrap()[0], &options).unwrap();
    let gray = [(10, 10), (45, 45), (80, 80), (80, 10)].map(|(x, y)| picture.pixel(x, y)[0]);
    assert_eq!(gray, [204, 204, 204, 229]);
}

#[test]
fn encrypted_files() {
    let new = New::file("encrypted");
    let encrypted = file("examples/output/encrypted.pdf");
    let call = ["stamp", &encrypted, "--output", new.name(), "--font", FONT, "--text", "Copy"];
    let (code, _, errors) = telchar(&call);
    assert_eq!(code, 2, "{errors}");
    let (code, _, errors) = telchar(&[&call[..], &["--password", "owner"]].concat());
    assert_eq!((code, errors.as_str()), (0, ""));
    assert!(texts(new.name(), "user")[0].contains("Copy"));
}

#[test]
fn pages_that_are_listed_twice_get_one_stamp() {
    let new = New::file("twice");
    let letter = file("examples/output/letter.pdf");
    let call = ["stamp", &letter, "--output", new.name(), "--font", FONT, "--pages", "1-3,2", "--text", "No {number}."];
    let (code, _, errors) = telchar(&call);
    assert_eq!((code, errors.as_str()), (0, ""));
    let texts = texts(new.name(), "");
    let count = |page: usize| texts[page].matches("No ").count();
    assert_eq!([count(0), count(1), count(2), count(3)], [1, 1, 1, 0]);
}

#[test]
fn wrong_calls() {
    let letter = file("examples/output/letter.pdf");
    let new = New::file("wrong");
    let output = new.name();
    for (call, message) in [
        (vec!["--output", output, "--text", "x"], "needs --font"),
        (vec!["--output", output], "--text or --picture"),
        (vec!["--font", FONT, "--text", "x"], "--output"),
        (vec!["--output", output, "--at", "middle", "--text", "x"], "--at needs"),
        (vec!["--output", output, "--font", FONT, "--pages", "9", "--text", "x"], "has 4 pages"),
        (vec!["--output", output, "--opacity", "2", "--font", FONT, "--text", "x"], "from 0 to 1"),
        (vec!["--output", output, "--color", "red", "--text", "x"], "#808080"),
        (vec!["--output", output, "--digits", "0", "--text", "x"], "1 to 20"),
        (
            vec!["--output", output, "--font", FONT, "--start", "18446744073709551615", "--text", "{number}"],
            "--start is too large",
        ),
        (vec!["--output", output, "--picture", "missing.png"], "cannot read"),
        // Settings after the text would be ignored.
        (vec!["--output", output, "--font", FONT, "--text", "x", "--size", "20"], "--size has no effect"),
        (vec!["--output", output, "--frame", "1", "--text", "x"], "no option --frame"),
    ] {
        let (code, _, errors) = telchar(&[&["stamp", &letter][..], &call].concat());
        assert!(code == 2 && errors.contains(message), "{call:?}: {errors}");
    }
    let (code, _, errors) =
        telchar(&["stamp", &file("examples/output/signed.pdf"), "--output", output, "--font", FONT, "--text", "x"]);
    assert!(code == 2 && errors.contains("signed"), "{errors}");
    assert!(!new.0.exists());
}
