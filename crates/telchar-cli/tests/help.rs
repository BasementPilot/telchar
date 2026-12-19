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
    assert_eq!(commands.len(), 32);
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
        assert!(code != 2 || errors.contains("--output") || errors.contains("--level"), "{name}: {errors}");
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
