//! `telchar`: inspect and check PDF files.
//!
//! ```text
//! telchar info <file>      version, objects, pages
//! telchar check <file>     conformance diagnostics (exit code 1 if any)
//! telchar wtpdf <file>     check, plus the machine-checkable rules of
//!                           Well-Tagged PDF 1.0 for accessibility
//! telchar tags <file>      the structure tree (tagged PDF)
//! telchar pages <file>     page boxes and rotation
//! telchar objects <file>   every indirect object
//! ```
//!
//! `--password <password>` opens an encrypted file. Other users of the
//! computer may be able to see command lines; alternatively set the
//! environment variable `TELCHAR_PASSWORD`.
#![forbid(unsafe_code)]

use telchar::document::{Document, Permissions, StructureKid, WtpdfLevel};
use telchar::syntax::{IndirectBody, to_vec};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut password = std::env::var("TELCHAR_PASSWORD").unwrap_or_default();
    if let Some(at) = args.iter().position(|a| a == "--password") {
        if at + 1 >= args.len() {
            eprintln!("error: --password needs a value");
            return ExitCode::from(2);
        }
        password = args.remove(at + 1);
        args.remove(at);
    }
    let (Some(command), Some(path)) = (args.first(), args.get(1)) else {
        eprintln!("usage: telchar <info|check|wtpdf|tags|pages|objects> <file.pdf> [--password <password>]");
        return ExitCode::from(2);
    };
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::from(2);
        }
    };
    match run(command, &bytes, &password) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn allowed(p: Permissions) -> String {
    let names: Vec<&str> = [
        (p.print, "print"),
        (p.print_high_quality, "print-high-quality"),
        (p.modify, "modify"),
        (p.copy, "copy"),
        (p.annotate, "annotate"),
        (p.fill_forms, "fill-forms"),
        (p.assemble, "assemble"),
    ]
    .iter()
    .filter_map(|&(set, name)| set.then_some(name))
    .collect();
    if names.is_empty() { "viewing only".into() } else { names.join(", ") }
}

fn run(command: &str, bytes: &[u8], password: &str) -> telchar::Result<ExitCode> {
    let doc = Document::open_with_password(bytes, password)?;
    match command {
        "info" => {
            println!("version:   {}", doc.version());
            println!("header:    {}", doc.file().header_version());
            println!("sections:  {}", doc.file().sections().len());
            println!("objects:   {}", doc.file().object_ids().count());
            println!("pages:     {}", doc.pages()?.len());
            for (key, value) in doc.info()? {
                println!("{:<10} {value}", format!("{key}:"));
            }
            println!("tagged:    {}", if doc.is_tagged()? { "yes" } else { "no" });
            match doc.file().encryption() {
                None => println!("encrypted: no"),
                Some(e) => {
                    println!("encrypted: {}, revision {}, opened as {:?}", e.streams, e.revision, e.access);
                    println!("allowed:   {}", allowed(e.allowed()));
                }
            }
            println!("metadata:  {}", if doc.metadata_xml()?.is_some() { "XMP stream" } else { "none" });
            Ok(ExitCode::SUCCESS)
        }
        "check" | "wtpdf" => {
            let diags = if command == "wtpdf" { doc.check_wtpdf(WtpdfLevel::Accessibility) } else { doc.check() };
            for d in &diags {
                println!("{d}");
            }
            if diags.is_empty() {
                println!("no problems found");
                if command == "wtpdf" {
                    println!("note: many WTPDF requirements need human judgement and are not checked");
                }
                Ok(ExitCode::SUCCESS)
            } else {
                Ok(ExitCode::from(1))
            }
        }
        "tags" => {
            let Some(tree) = doc.structure()? else {
                println!("no structure tree");
                return Ok(ExitCode::SUCCESS);
            };
            let pages = doc.pages()?;
            for (i, e) in tree.elements.iter().enumerate() {
                print!("{}{}", "  ".repeat(tree.depth(i)), e.name);
                if let Some(t) = e.standard.map(|t| t.name()).filter(|t| *t != e.name) {
                    print!(" ({t})");
                }
                for (key, value) in
                    [("T", &e.title), ("Lang", &e.language), ("Alt", &e.alt), ("ActualText", &e.actual_text)]
                {
                    if let Some(v) = value {
                        print!(" {key}={v:?}");
                    }
                }
                for k in &e.kids {
                    match k {
                        StructureKid::Element(_) => {}
                        StructureKid::Content { page, mcid, .. } => {
                            let number = pages.iter().position(|p| p.id == *page).map_or(0, |n| n + 1);
                            print!(" [page {number} MCID {mcid}]");
                        }
                        StructureKid::Object { object, .. } => print!(" [object {object}]"),
                    }
                }
                println!();
            }
            Ok(ExitCode::SUCCESS)
        }
        "pages" => {
            for (i, p) in doc.pages()?.iter().enumerate() {
                let m = p.media_box;
                println!(
                    "{:>5}  {}  MediaBox [{} {} {} {}]  Rotate {}",
                    i + 1,
                    p.id,
                    m.llx,
                    m.lly,
                    m.urx,
                    m.ury,
                    p.rotate
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        "objects" => {
            for id in doc.file().object_ids() {
                match doc.file().get(id)? {
                    Some(IndirectBody::Object(o)) => {
                        println!("{} {} obj {}", id.number, id.generation, String::from_utf8_lossy(&to_vec(&o)?));
                    }
                    Some(IndirectBody::Stream(s)) => println!(
                        "{} {} obj {} stream ({} bytes)",
                        id.number,
                        id.generation,
                        String::from_utf8_lossy(&to_vec(&telchar::syntax::Object::Dictionary(s.dict))?),
                        s.data.len()
                    ),
                    None => {}
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        other => {
            eprintln!("unknown command '{other}'");
            Ok(ExitCode::from(2))
        }
    }
}
