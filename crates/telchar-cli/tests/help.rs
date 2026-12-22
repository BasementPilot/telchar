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
    assert_eq!(commands.len(), 36);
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

/// They are errors: nobody would notice that they do nothing.
#[test]
fn options_that_a_command_does_not_have() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/vector-graphics.pdf");
    for (call, message) in [
        (&["render", file, "--dip", "300"][..], "no option --dip"),
        (&["signatures", file, "--trusted", "ca.pem"], "no option --trusted"),
        (&["pages", file, "--page", "1"], "no option --page"),
        (&["info", file, "--print"], "no option --print"),
        (&["info", file, "other.pdf"], "other.pdf is too much"),
        (&["text", file, "--page", "1", "--page", "2"], "--page is there twice"),
        (&["text", file, "--page=1"], "no option --page=1"),
    ] {
        let (code, out, errors) = telchar(call);
        assert!(code == 2 && out.is_empty() && errors.contains(message), "{call:?}: {errors}");
    }
    // Values can look like options, and options can be anywhere.
    let (code, _, errors) = telchar(&["--password", "--print", "info", file]);
    assert_eq!((code, errors.as_str()), (0, ""));
    let (_, _, errors) = telchar(&["fill", file, "--a=b", "--output", "none.pdf"]);
    assert!(errors.contains("no interactive form"), "{errors}");
}

/// A new folder that is removed at the end.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A file with a page and these objects from number 4 on.
fn pdf(catalog: &str, objects: &[&str]) -> Vec<u8> {
    let mut out = format!(
        "%PDF-2.0\n1 0 obj<</Type/Catalog/Pages 2 0 R{catalog}>>endobj\n\
         2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]>>endobj\n"
    );
    for (i, object) in objects.iter().enumerate() {
        out += &format!("{} 0 obj{object}endobj\n", i + 4);
    }
    // Without a table, which is found again.
    let repaired = telchar::file::repair((out + "trailer<</Root 1 0 R>>\n").as_bytes(), "").unwrap();
    repaired.pdf
}

#[test]
fn the_input_is_never_overwritten() {
    let folder = Folder::new("overwrite");
    let file = folder.file("a.pdf");
    let bytes = pdf("", &[]);
    std::fs::write(&file, &bytes).unwrap();
    for name in ["render", "invoice"] {
        let same = folder.file("./a.pdf");
        let (code, _, errors) = telchar(&[name, &file, "--output", &same]);
        assert!(code == 2 && errors.contains("would be overwritten"), "{errors}");
    }
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
}

#[test]
fn attached_files_with_the_same_name() {
    let folder = Folder::new("attached");
    let file = folder.file("a.pdf");
    let stream = |data: &str| format!("<</Type/EmbeddedFile/Length {}>>stream\n{data}\nendstream ", data.len());
    let names = "/Names<</EmbeddedFiles<</Names[(a)4 0 R(b)5 0 R(c)6 0 R(d)7 0 R]>>>>";
    let specification =
        |name: &str, number: u32| format!("<</Type/Filespec/F({name})/UF({name})/EF<</F {number} 0 R>>>>");
    let damaged = "<</Type/EmbeddedFile/Filter/FlateDecode/Length 3>>stream\nxyz\nendstream ";
    let objects = [
        specification("a.txt", 8),
        specification("x/A.txt", 9),
        specification("bad.txt", 10),
        specification("last.txt", 11),
        stream("one"),
        stream("two"),
        damaged.to_owned(),
        stream("three"),
    ];
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    std::fs::write(&file, pdf(names, &objects)).unwrap();
    // The folder is made, and a damaged file does not hide the others.
    let (code, _, errors) = telchar(&["files", &file, "--extract", &folder.file("new")]);
    assert!(code == 2 && errors.contains("bad.txt") && errors.lines().count() == 1, "{errors}");
    let read = |name: &str| std::fs::read_to_string(folder.0.join("new").join(name)).unwrap();
    assert_eq!([read("a.txt"), read("2-A.txt"), read("last.txt")], ["one", "two", "three"]);
    // They are not overwritten the next time.
    let (code, out, _) = telchar(&["files", &file, "--extract", &folder.file("new")]);
    assert!(code == 2 && !out.contains("wrote"), "{out}");
}

#[test]
fn texts_of_documents_do_not_control_the_terminal() {
    let folder = Folder::new("control");
    let file = folder.file("a.pdf");
    // ESC [ 3 1 m, and a line feed.
    let name = "<FEFF001B005B00330031006D000A0078>";
    let catalog = "/OCProperties<</OCGs[4 0 R]/D<</Order[4 0 R]>>>>/StructTreeRoot 5 0 R/MarkInfo<</Marked true>>";
    let objects = [
        format!("<</Type/OCG/Name {name}>>"),
        "<</Type/StructTreeRoot/K 6 0 R>>".to_owned(),
        "<</Type/StructElem/S/P#1B#5B31m/P 5 0 R>>".to_owned(),
    ];
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    std::fs::write(&file, pdf(catalog, &objects)).unwrap();
    let (code, out, _) = telchar(&["layers", &file]);
    assert_eq!((code, out.as_str()), (0, "on   \u{FFFD}[31m\u{FFFD}x\n"));
    let (code, out, _) = telchar(&["tags", &file]);
    assert_eq!((code, out.as_str()), (0, "P\u{FFFD}[31m\n"));
}

/// Nor can the name of a field add lines to the report about its signature.
#[test]
fn names_of_signature_fields_stay_in_one_line() {
    let folder = Folder::new("line");
    let file = folder.file("a.pdf");
    let mut bytes =
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/pki/signed-detached.pdf")).unwrap();
    let name = bytes.windows(11).position(|part| part == b"(Signature)").unwrap();
    bytes[name..name + 11].copy_from_slice(b"(S\\nx: yes)");
    std::fs::write(&file, bytes).unwrap();
    let (_, out, _) = telchar(&["signatures", &file]);
    assert!(out.starts_with("S\u{FFFD}x: yes ("), "{out}");
}

/// `telchar objects file.pdf | head -1`
#[test]
fn pipes_that_are_closed() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/output/fonts.pdf");
    for name in ["objects", "metadata", "text"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_telchar"))
            .args([name, file])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdout.take());
        let out = child.wait_with_output().unwrap();
        let errors = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.code() == Some(0) && errors.is_empty(), "{name}: {errors}");
    }
}

#[test]
fn page_lists_of_files_without_pages() {
    let folder = Folder::new("empty");
    let file = folder.file("a.pdf");
    let bytes = String::from_utf8(pdf("", &[])).unwrap().replace("[3 0 R]/Count 1", "[     ]/Count 0");
    let bytes = bytes.replace("[3 0 R] /Count 1", "[     ] /Count 0");
    std::fs::write(&file, bytes).unwrap();
    let (code, _, errors) = telchar(&["assemble", &format!("{file}=-"), "--output", &folder.file("b.pdf")]);
    assert!(code == 2 && errors.contains("has 0 pages"), "{errors}");
    // Pages are counted from 1, also in messages.
    let tagged = format!("{}/../../examples/output/tagged.pdf=1,3,2-3", env!("CARGO_MANIFEST_DIR"));
    let (code, _, errors) = telchar(&["assemble", &tagged, "--output", &folder.file("b.pdf")]);
    assert!(code == 2 && errors.contains("has page 3 twice"), "{errors}");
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
