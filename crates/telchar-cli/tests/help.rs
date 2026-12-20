//! The version, the help and the messages about wrong calls.
#![allow(missing_docs, clippy::unwrap_used, clippy::panic)]

use std::process::Command;

/// Exit code, standard output and standard error.
fn telchar(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_telchar"))
        .args(args)
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .output()
        .unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (out.status.code().unwrap(), text(out.stdout), text(out.stderr))
}

/// The names in the list of commands.
fn commands() -> Vec<String> {
    let (_, help, _) = telchar(&["--help"]);
    let lists = help.split("Encrypted files:").next().unwrap();
    lists.lines().filter_map(|l| l.strip_prefix("  ")).map(|l| l.split(' ').next().unwrap().to_owned()).collect()
}

#[test]
fn version() {
    for flag in ["--version", "-V"] {
        let expected = format!("telchar {}\n", env!("CARGO_PKG_VERSION"));
        assert_eq!(telchar(&[flag]), (0, expected, String::new()));
    }
}

#[test]
fn help_about_the_program() {
    let (code, help, errors) = telchar(&["--help"]);
    assert!(code == 0 && errors.is_empty() && help.contains("Usage: telchar <command> <file>"), "{help}");
    assert_eq!(telchar(&["-h"]).1, help);
    assert_eq!(telchar(&["help"]).1, help);
    // Without a command it is an error, so that scripts notice.
    assert_eq!(telchar(&[]), (2, String::new(), help));
}

#[test]
fn help_about_each_command() {
    let commands = commands();
    assert_eq!(commands.len(), 34);
    for name in &commands {
        let (code, help, errors) = telchar(&["help", name]);
        assert!(code == 0 && errors.is_empty(), "{name}: {errors}");
        assert!(help.contains(&format!("Usage: telchar {name} <file>")), "{help}");
        assert!(help.lines().all(|l| l.chars().count() <= 80), "{help}");
        for same in [&[name, "--help"][..], &[name, "file.pdf", "-h"], &["--help", name]] {
            assert_eq!(telchar(same).1, help);
        }
    }
    assert!(telchar(&["--help"]).1.lines().all(|l| l.chars().count() <= 84));
}

#[test]
fn every_command_of_the_help_exists() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/vector-graphics.pdf");
    for name in commands() {
        let (code, _, errors) = telchar(&[&name, file]);
        let asks = ["--output", "--level", "the old file and the new one"].iter().any(|what| errors.contains(what));
        assert!(code != 2 || asks, "{name}: {errors}");
    }
}

#[test]
fn exit_codes_of_a_comparison() {
    let file = |name: &str| format!("{}/../../examples/output/{name}", env!("CARGO_MANIFEST_DIR"));
    let (one, other) = (file("vector-graphics.pdf"), file("vector-graphics-objstm.pdf"));
    let (code, out, _) = telchar(&["compare", &one, &other]);
    assert!(code == 0 && out == "no differences found\n", "{out}");
    let (code, out, _) = telchar(&["compare", &one, &file("letter.pdf"), "--only-text"]);
    assert!(code == 1 && out.contains("page 4 of the new file was added"), "{out}");
    for wrong in [&["missing.pdf"][..], &[&other, "--page", "1"], &[&other, "--dpi", "0"]] {
        let (code, out, errors) = telchar(&[&["compare", &one], wrong].concat());
        assert!(code == 2 && !out.contains("no differences") && !errors.is_empty(), "{out}{errors}");
    }
}

#[test]
fn wrong_calls_are_explained() {
    let (code, out, errors) = telchar(&["validate", "a.pdf"]);
    assert!(code == 2 && out.is_empty() && errors.contains("`validate`") && errors.contains("--help"), "{errors}");
    assert_eq!(telchar(&["help", "validate"]), (2, String::new(), errors));
    let (code, _, errors) = telchar(&["check"]);
    assert!(code == 2 && errors.contains("needs a file\nUsage: telchar check <file>"), "{errors}");
}

#[test]
fn values_of_options_are_not_calls_for_help() {
    let (code, _, errors) = telchar(&["info", "missing.pdf", "--password", "--help"]);
    assert!(code == 2 && errors.contains("cannot read missing.pdf"), "{errors}");
}

#[test]
fn parts_of_pdfua() {
    let file = |name| format!("{}/../../examples/output/{name}", env!("CARGO_MANIFEST_DIR"));
    for (name, claimed, other) in [("pdfa3.pdf", "1", "2"), ("pdfa4.pdf", "2", "1")] {
        let file = file(name);
        for args in [&["pdfua", &file][..], &["pdfua", &file, "--part", claimed]] {
            assert!(telchar(args).1.contains("no problems found"), "{args:?}");
        }
        let (code, out, _) = telchar(&["pdfua", &file, "--part", other]);
        assert!(code == 1 && out.contains(&format!("PDF/UA-{other} identification")), "{out}");
        let (code, out, errors) = telchar(&["pdfua", &file, "--part", "3"]);
        assert!(code == 2 && out.is_empty() && errors.contains("needs 1 or 2"), "{errors}");
    }
}

#[test]
fn exit_codes_of_a_conversion() {
    let example = format!("{}/../../examples/output/vector-graphics.pdf", env!("CARGO_MANIFEST_DIR"));
    let profile = format!("{}/../../tests/fixtures/icc/TelcharTestCMYK.icc", env!("CARGO_MANIFEST_DIR"));
    let new = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("archive-{}.pdf", std::process::id()));
    let call = ["to-pdfa", &example, "--output", new.to_str().unwrap(), "--level", "3b"];
    // The example has CMYK colours, whose printing condition nobody knows.
    let (code, out, _) = telchar(&call);
    assert!(code == 1 && !new.exists() && out.contains("DeviceCMYK") && out.contains("--cmyk"), "{out}");
    let (code, out, errors) = telchar(&[&call[..], &["--cmyk", &profile]].concat());
    let claimed = telchar(&["pdfa", new.to_str().unwrap()]).0;
    std::fs::remove_file(&new).unwrap();
    assert!((code, claimed) == (0, 0) && out.contains("changed: the chosen output intent"), "{out}{errors}");
    let (code, _, errors) = telchar(&["to-pdfa", &example, "--output", "none.pdf", "--font", "Some=none.ttf"]);
    assert!(code == 2 && errors.contains("cannot read the font Some=none.ttf"), "{errors}");
    let (code, _, errors) = telchar(&["to-pdfa", &example, "--output", "none.pdf", "--level", "1a"]);
    assert!(code == 2 && errors.contains("--level needs"), "{errors}");
}
