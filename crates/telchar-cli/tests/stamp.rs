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
        (vec!["--output", output, "--picture", "missing.png"], "cannot read"),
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
