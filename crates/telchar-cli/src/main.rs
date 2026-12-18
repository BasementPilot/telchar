//! `telchar`: inspect and check PDF files.
//!
//! ```text
//! telchar info <file>      version, objects, pages
//! telchar check <file>     conformance diagnostics (exit code 1 if any)
//! telchar wtpdf <file>     check, plus the machine-checkable rules of
//!                           Well-Tagged PDF 1.0 for accessibility
//! telchar pdfx <file>      the known rules of PDF/X-4 for print production
//! telchar pdfa <file> [--level 3b|3u|4|4e|4f]
//!                           the rules of PDF/A for long-term preservation, for
//!                           the level that the file claims or another one
//! telchar invoice <file> [--output <file.xml>]
//!                           the electronic invoice (ZUGFeRD, Factur-X) with
//!                           its profile, and the rules for the PDF file;
//!                           writes the XML, whose amounts are not checked
//! telchar pdfua <file>     the machine-checkable rules of PDF/UA-2 for
//!                           accessibility
//! telchar tags <file>      the structure tree (tagged PDF)
//! telchar pages <file>     page boxes and rotation
//! telchar objects <file>   every indirect object
//! telchar metadata <file>  the metadata (XMP) of the document and of objects,
//!                           private data of applications, and extensions
//! telchar names <file>     the named objects, pages and templates
//! telchar files <file> [--extract <folder>]
//!                           attached files; writes them to the folder
//! telchar collection <file>
//!                           the collection (portfolio): fields, folders, files
//! telchar layers <file>    the layers (optional content) and their states
//! telchar parts <file>     the document parts with their metadata
//! telchar requirements <file>
//!                           what the file requires of programs
//! telchar measures <file>  the scales of drawings and the positions of maps
//! telchar annotations <file>
//!                           the annotations of each page
//! telchar media <file>     sound, video and 3D artwork, with the views;
//!                           `files --extract` writes the files
//! telchar actions <file>   what the file does when it is opened, printed,
//!                           clicked and so on, with its scripts; nothing
//!                           is executed
//! telchar fields <file>    the form fields with their values
//! telchar fill <file> <name>=<value>... --output <new file> [--font <file>]
//!                           fills in the form. Check boxes are "on" or
//!                           "off"; repeat a name to select several options;
//!                           an empty value clears a field. The font is for
//!                           characters that the form's fonts do not have
//! telchar export <file> --output <new file.fdf>
//!                           writes form data and annotations as FDF file
//! telchar import <file> <data.fdf> --output <new file> [--font <file>]
//!                           takes over form data and annotations
//! telchar text <file> [--page <number>] [--annotations] [--positions]
//!                           the text of the pages, also of annotations and
//!                           form fields if wanted; with --positions a line
//!                           for each word: page, area and text
//! telchar assemble <file>[=<pages>]... --output <new file>
//!                 [--remove-signatures] [--decrypt]
//!                           a new document with the pages of one or several
//!                           others, all or such as "1-3,7,12-", in this order
//! telchar repair <file> --output <new file>
//!                           a file that can be read, if the structure of this
//!                           one is damaged, and what was wrong
//! telchar redact <file> --output <new file> [--remove-signatures]
//!                 [--remove-undecodable-images] [--decrypt]
//!                           removes what the redaction annotations mark and
//!                           lists where the removed text still occurs (exit
//!                           code 1 if it does)
//! telchar render <file> [--page <number>] [--dpi <number> | --fit <width>x<height>]
//!                 [--box media|crop|bleed|trim|art] [--transparent]
//!                 [--font <file>] [--cmyk <profile.icc>] [--output <picture.png>]
//!                 [--print] [--proof] [--guidelines] [--no-annotations]
//!                           draws a page (the first one, 96 dpi) as PNG file
//!                           and lists what it does not show exactly. The
//!                           font is for text whose font is not embedded,
//!                           the profile for DeviceCMYK without output intent.
//!                           --print shows the annotations and layers of the
//!                           printed page, --proof what overprints, and
//!                           --guidelines the page boundaries
//! telchar render <file> --plates <folder> [...]
//!                           writes a PNG file for each ink of the page
//! telchar signatures <file> [--trust <certificates.pem>]
//!                           checks the signatures (exit code 1 unless all
//!                           are valid and, with --trust, trusted)
//! ```
//!
//! `--password <password>` opens an encrypted file. Other users of the
//! computer may be able to see command lines; alternatively set the
//! environment variable `TELCHAR_PASSWORD`.
//!
//! `--key <file>` opens a file that is encrypted for the holder of a
//! certificate. The file contains the private key and the certificate, in PEM
//! or PKCS #12; the password is the one of this file.
#![forbid(unsafe_code)]

use telchar::document::{AllowedChanges, SignatureKind, SignatureReport, TimeSource, VerificationOptions};
use telchar::document::{
    AnnotationInfo, ChoiceKind, CollectionFile, CollectionValue, Document, Fdf, FdfScripts, FieldInfo, FieldSelection,
    FieldType, FieldValue, FileEntry, IccProfile, Measure, MediaInfo, MultimediaKind, NameTree, PageBox, PageInfo,
    PdfaLevel, Permissions, PieceInfo, Redacted, RedactionOptions, StructureKid, ViewInfo, WtpdfLevel, XmpProperty,
    XmpValue,
};
use telchar::document::{Assembled, AssemblyOptions, DocumentAssembly, PageSelection, TextOptions};
use telchar::file::{CryptMethod, Random, SecurityHandler};
use telchar::fonts::Font;
use telchar::pki::{Certificate, chain::Store, envelope::KeyRecipient, pkcs12::KeyStore};
use telchar::render::{Purpose, RenderFont, RenderOptions, Size, render_page, separate_page};
use telchar::syntax::{IndirectBody, Object, decode_text_string, read_text_string, to_vec};
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str| {
        let before = args.len();
        args.retain(|a| a != name);
        args.len() != before
    };
    let mut redaction = RedactionOptions::new();
    let mut assembly = AssemblyOptions::new();
    if flag("--remove-signatures") {
        redaction = redaction.remove_signatures();
        assembly = assembly.remove_signatures();
    }
    if flag("--remove-undecodable-images") {
        redaction = redaction.remove_undecodable_images();
    }
    if flag("--decrypt") {
        redaction = redaction.decrypt();
        assembly = assembly.decrypt();
    }
    let switches = ["--transparent", "--print", "--proof", "--guidelines", "--no-annotations"].map(&mut flag);
    let [annotations, positions] = ["--annotations", "--positions"].map(&mut flag);
    let mut options = [const { None }; 13];
    let names = [
        "--password",
        "--key",
        "--trust",
        "--extract",
        "--output",
        "--font",
        "--page",
        "--dpi",
        "--fit",
        "--box",
        "--cmyk",
        "--plates",
        "--level",
    ];
    for (name, value) in names.into_iter().zip(&mut options) {
        if let Some(at) = args.iter().position(|a| a == name) {
            if at + 1 >= args.len() {
                eprintln!("error: {name} needs a value");
                return ExitCode::from(2);
            }
            *value = Some(args.remove(at + 1));
            args.remove(at);
        }
    }
    let [password, key, trust, folder, output, font, page, dpi, fit, page_box, cmyk, plates, level] = options;
    let password = password.or_else(|| std::env::var("TELCHAR_PASSWORD").ok()).unwrap_or_default();
    let (Some(command), Some(path)) = (args.first(), args.get(1)) else {
        eprintln!(
            "usage: telchar <info|check|wtpdf|pdfx|pdfa|invoice|pdfua|tags|pages|objects|metadata|names|files|collection|layers|parts|requirements|measures|annotations|media|actions|fields|fill|export|import|text|assemble|repair|redact|render|signatures> <file.pdf> [<name>=<value>...|<data.fdf>] [--password <password>] [--key <file>] [--trust <certificates.pem>] [--extract <folder>] [--output <file.pdf>] [--font <file>]"
        );
        return ExitCode::from(2);
    };
    if command == "assemble" {
        let result = assemble(&args[1..], &password, key.as_deref(), output.as_deref(), assembly);
        return result.unwrap_or_else(|e| {
            eprintln!("error: {e}");
            ExitCode::from(2)
        });
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::from(2);
        }
    };
    let access = match Access::new(password, key.as_deref()) {
        Ok(access) => access,
        Err(e) => {
            eprintln!("error: cannot read the key: {e}");
            return ExitCode::from(2);
        }
    };
    let trusted = trust.map(|path| {
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        Certificate::from_pem(&text).map_err(|e| e.to_string())
    });
    let trusted = match trusted.transpose() {
        Ok(trusted) => trusted,
        Err(e) => {
            eprintln!("error: cannot read the trusted certificates: {e}");
            return ExitCode::from(2);
        }
    };
    let result = if command == "repair" {
        repair(&bytes, &access, output.as_deref())
    } else if command == "fill" {
        fill(&bytes, &access, &args[2..], output.as_deref(), font.as_deref())
    } else if command == "render" {
        let what = Picture { page, dpi, fit, page_box, switches, font, cmyk };
        let result = match &plates {
            Some(folder) => separate(&bytes, &access, &what, folder),
            None => render(&bytes, &access, &what, output.as_deref().unwrap_or("page.png")),
        };
        let result = result.unwrap_or_else(|e| {
            eprintln!("error: {e}");
            ExitCode::from(2)
        });
        Ok(result)
    } else if command == "text" {
        text(&bytes, &access, page.as_deref(), annotations, positions)
    } else if command == "redact" {
        redact(&bytes, &access, output.as_deref(), &redaction)
    } else if command == "pdfa" {
        pdfa(&bytes, &access, level.as_deref())
    } else if command == "invoice" {
        invoice(&bytes, &access, output.as_deref())
    } else if command == "export" {
        export(&bytes, &access, output.as_deref())
    } else if command == "import" {
        import(&bytes, &access, args.get(2).map(String::as_str), output.as_deref(), font.as_deref())
    } else {
        run(command, &bytes, &access, trusted, folder.as_deref())
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            use telchar::ErrorKind::{InvalidHeader, InvalidTrailer, InvalidXref};
            if command != "repair" && matches!(e.kind, InvalidHeader | InvalidTrailer | InvalidXref) {
                eprintln!("note: `telchar repair` can put files with a damaged structure together again");
            }
            ExitCode::from(2)
        }
    }
}

/// Checks the rules of PDF/A.
fn pdfa(bytes: &[u8], access: &Access, level: Option<&str>) -> telchar::Result<ExitCode> {
    let doc = access.open(bytes)?;
    let levels = [PdfaLevel::A3b, PdfaLevel::A3u, PdfaLevel::A4, PdfaLevel::A4e, PdfaLevel::A4f];
    let named = |name: &str| levels.into_iter().find(|l| l.to_string().strip_prefix("PDF/A-") == Some(name));
    let Some(level) = level.map_or_else(|| doc.pdfa_level(), named) else {
        eprintln!("error: the file claims no level of PDF/A that is known here: use --level 3b, 3u, 4, 4e or 4f");
        return Ok(ExitCode::from(2));
    };
    let problems = doc.check_pdfa(level);
    for d in &problems {
        println!("{d}");
    }
    if problems.is_empty() {
        println!("no problems found for {level}");
        println!("note: the rules are those of veraPDF, not from the text of ISO 19005");
    }
    Ok(if problems.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// Finds the electronic invoice, writes its XML and checks the file.
fn invoice(bytes: &[u8], access: &Access, output: Option<&str>) -> telchar::Result<ExitCode> {
    let doc = access.open(bytes)?;
    let Some(invoice) = doc.invoice()? else {
        println!("no electronic invoice");
        return Ok(ExitCode::from(1));
    };
    let profile = invoice.profile.map_or("unknown profile", |p| p.name());
    let version = invoice.version.as_deref().unwrap_or("without version");
    println!("{profile} {version}: {}, {} bytes", invoice.file.name, invoice.xml.len());
    if let Some(output) = output {
        if let Err(e) = std::fs::write(output, &invoice.xml) {
            eprintln!("error: cannot write {output}: {e}");
            return Ok(ExitCode::from(2));
        }
        println!("{output}");
    }
    let report = doc.check_invoice();
    report.problems.iter().for_each(|d| println!("problem: {d}"));
    report.warnings.iter().for_each(|d| println!("warning: {d}"));
    Ok(if report.problems.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// Shows the text of pages.
fn text(
    bytes: &[u8],
    access: &Access,
    page: Option<&str>,
    annotations: bool,
    positions: bool,
) -> telchar::Result<ExitCode> {
    let doc = access.open(bytes)?;
    let pages = doc.pages()?;
    let range = match page.map(|page| page.parse::<usize>().ok().filter(|p| (1..=pages.len()).contains(p))) {
        None => 0..pages.len(),
        Some(Some(page)) => page - 1..page,
        Some(None) => {
            eprintln!("error: --page needs a number from 1 to {}", pages.len());
            return Ok(ExitCode::from(2));
        }
    };
    let mut reader = doc.text_reader(&TextOptions { annotations, layers: None })?;
    let mut out = std::io::stdout().lock();
    let mut has_faults = false;
    for index in range {
        let text = reader.page(&pages[index])?;
        let mut shown = String::new();
        if positions {
            for word in text.lines().iter().flat_map(|line| &line.words) {
                let area = word.quad.bounds();
                let area = [area.llx, area.lly, area.urx, area.ury].map(|v| format!("{v:.2}")).join(" ");
                shown.push_str(&format!("{}\t{area}\t{}\n", index + 1, word.text));
            }
        } else {
            shown = text.text();
            // Like other programs do, a form feed ends a page.
            shown.push('\u{C}');
            shown.push('\n');
        }
        if out.write_all(shown.as_bytes()).is_err() {
            // The reader of a pipe has seen enough.
            return Ok(ExitCode::SUCCESS);
        }
        for fault in &text.faults {
            has_faults = true;
            eprintln!("page {}: {fault}", index + 1);
        }
    }
    Ok(if has_faults { ExitCode::from(1) } else { ExitCode::SUCCESS })
}

/// The pages of a list such as `1-3,7,12-`, counted from 0.
fn page_list(list: &str, count: usize) -> Option<Vec<usize>> {
    let number = |text: &str, default: usize| match text {
        "" => Some(default),
        _ => text.parse::<usize>().ok().filter(|n| (1..=count).contains(n)),
    };
    let mut out = Vec::new();
    for part in list.split(',') {
        match part.split_once('-') {
            None => out.push(number(part, 0)?.checked_sub(1)?),
            Some((from, to)) => {
                let (from, to) = (number(from, 1)?, number(to, count)?);
                // 3-1 stands for the reverse order.
                if from <= to { out.extend(from - 1..to) } else { out.extend((to - 1..from).rev()) }
            }
        }
    }
    Some(out)
}

/// Puts pages of files together to a new one.
fn assemble(
    files: &[String],
    password: &str,
    key: Option<&str>,
    output: Option<&str>,
    options: AssemblyOptions,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let output = output.ok_or("name the new file with --output")?;
    let mut assembly = DocumentAssembly::with_options(options);
    for name in files {
        // File names can contain an equals sign, too.
        let (path, list) = match name.rsplit_once('=') {
            Some((path, list)) if !std::path::Path::new(name).exists() => (path, Some(list)),
            _ => (name.as_str(), None),
        };
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
        let access = Access::new(password.to_owned(), key).map_err(|e| format!("cannot read the key: {e}"))?;
        let doc = access.open(&bytes).map_err(|e| format!("{path}: {e}"))?;
        let count = doc.pages()?.len();
        let selection = match list {
            None => PageSelection::all(),
            Some(list) => {
                let pages = page_list(list, count);
                PageSelection::pages(pages.ok_or_else(|| format!("{path} has {count} pages, not {list:?}"))?)
            }
        };
        assembly.append(&doc, &selection).map_err(|e| format!("{path}: {e}"))?;
    }
    let Assembled { pdf, notes } = assembly.finish()?;
    let written = write_new(output, &pdf)?;
    notes.iter().for_each(|note| println!("note: {note}"));
    Ok(written)
}

/// The options of the command `render`.
struct Picture {
    page: Option<String>,
    dpi: Option<String>,
    fit: Option<String>,
    page_box: Option<String>,
    /// `--transparent`, `--print`, `--proof`, `--guidelines` and
    /// `--no-annotations`.
    switches: [bool; 5],
    font: Option<String>,
    cmyk: Option<String>,
}

impl Picture {
    fn options(&self) -> Result<RenderOptions, Box<dyn std::error::Error>> {
        let mut options = RenderOptions::default();
        match (&self.dpi, &self.fit) {
            (Some(_), Some(_)) => return Err("--dpi and --fit exclude each other".into()),
            (Some(dpi), None) => options.size = Size::Dpi(dpi.parse().map_err(|_| "--dpi needs a number")?),
            (None, Some(fit)) => {
                let size = fit.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                let (width, height) = size.ok_or("--fit needs a width and a height, such as 200x300")?;
                options.size = Size::Fit { width, height };
            }
            (None, None) => {}
        }
        options.page_box = match self.page_box.as_deref() {
            Some("media") => None,
            None | Some("crop") => Some(PageBox::Crop),
            Some("bleed") => Some(PageBox::Bleed),
            Some("trim") => Some(PageBox::Trim),
            Some("art") => Some(PageBox::Art),
            Some(_) => return Err("--box needs media, crop, bleed, trim or art".into()),
        };
        let [transparent, print, proof, guidelines, no_annotations] = self.switches;
        if transparent {
            options.background = [0; 4];
        }
        if print {
            options.purpose = Purpose::Print;
        }
        (options.proof, options.guidelines, options.annotations) = (proof, guidelines, !no_annotations);
        if let Some(path) = &self.font {
            options.fonts.push(RenderFont { name: None, font: Font::parse(std::fs::read(path)?)? });
        }
        if let Some(path) = &self.cmyk {
            options.cmyk_profile = Some(IccProfile::parse(std::fs::read(path)?)?);
        }
        Ok(options)
    }

    fn page(&self, doc: &Document<'_>) -> Result<PageInfo, Box<dyn std::error::Error>> {
        let number: usize = self.page.as_deref().unwrap_or("1").parse().map_err(|_| "--page needs a number")?;
        let pages = doc.pages()?;
        let page = number.checked_sub(1).and_then(|i| pages.get(i)).cloned();
        Ok(page.ok_or_else(|| format!("there is no page {number}, the file has {}", pages.len()))?)
    }
}

fn render(bytes: &[u8], access: &Access, what: &Picture, output: &str) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let options = what.options()?;
    let doc = access.open(bytes)?;
    let picture = render_page(&doc, &what.page(&doc)?, &options)?;
    std::fs::write(output, picture.to_png()?)?;
    println!("{output}: {} x {} pixels, {:.1} dpi", picture.width, picture.height, picture.dpi);
    for warning in &picture.warnings {
        println!("not exact: {}", printable(&warning.to_string()));
    }
    Ok(ExitCode::SUCCESS)
}

/// Writes a picture of each ink.
fn separate(
    bytes: &[u8],
    access: &Access,
    what: &Picture,
    folder: &str,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let options = what.options()?;
    let doc = access.open(bytes)?;
    let inks = separate_page(&doc, &what.page(&doc)?, &options)?;
    std::fs::create_dir_all(folder)?;
    for (i, plate) in inks.plates.iter().enumerate() {
        // Names come from the file, and could be paths.
        let name: String = plate.name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).take(60).collect();
        let path = std::path::Path::new(folder).join(format!("{}-{name}.png", i + 1));
        std::fs::write(&path, inks.to_png(plate)?)?;
        let most = plate.pixels.iter().max().copied().unwrap_or(0);
        println!("{}: {}, at most {:.0} %", path.display(), printable(&plate.name), f64::from(most) / 2.55);
    }
    for warning in &inks.warnings {
        println!("not exact: {}", printable(&warning.to_string()));
    }
    Ok(ExitCode::SUCCESS)
}

/// What files are opened with.
struct Access {
    password: String,
    key: Option<KeyRecipient>,
}

impl Access {
    fn new(password: String, key: Option<&str>) -> Result<Self, Box<dyn std::error::Error>> {
        let Some(path) = key else { return Ok(Self { password, key: None }) };
        let (key, certificate, _) = KeyStore::from_file(&std::fs::read(path)?, &password)?.identity()?;
        let key = KeyRecipient::new(key, certificate, Random::from_system()?)?;
        Ok(Self { password, key: Some(key) })
    }

    fn open<'a>(&self, bytes: &'a [u8]) -> telchar::Result<Document<'a>> {
        match &self.key {
            Some(key) => Document::open_with_recipient(bytes, &mut key.clone()),
            None => Document::open_with_password(bytes, &self.password),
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

/// Prints the result of checking one signature.
fn print_report(report: &SignatureReport, with_trust: bool) {
    let info = &report.signature;
    let kind = match (info.kind, info.certifies) {
        (SignatureKind::DocumentTimeStamp, _) => "document time-stamp",
        (_, Some(AllowedChanges::None)) => "certification, no changes allowed",
        (_, Some(AllowedChanges::FillForms)) => "certification, allows filling in forms and signing",
        (_, Some(AllowedChanges::Annotate)) => "certification, allows forms, signing and annotations",
        _ => "approval signature",
    };
    println!("{} ({kind}, {})", info.field, info.format);
    println!("  valid: {}", if report.is_valid() { "yes" } else { "NO" });
    for problem in &report.problems {
        println!("    {problem}");
    }
    let algorithm = report.algorithm.map(|a| format!(", {a}")).unwrap_or_default();
    if let Some(certificate) = &report.certificate {
        println!("  signer: {}{algorithm}", certificate.subject_name());
    }
    println!("  covers: {}", if report.covers_file { "the whole file" } else { "an earlier version of the file" });
    for (label, text) in [("reason", &info.reason), ("location", &info.location), ("contact", &info.contact)] {
        if let Some(text) = text {
            println!("  {label}: {}", printable(text));
        }
    }
    if let Some(time) = info.claimed_time_utc() {
        println!("  claimed time: {time}");
    }
    if let Some(application) = &info.application {
        println!("  program: {}", printable(application));
    }
    if let Some([pages, altered, filled]) = info.changes {
        println!("  changes since the last signature: {pages} pages, {altered} fields altered, {filled} filled in");
    }
    if let Some(time) = report.stamped_time {
        println!("  time-stamp: {time}");
    }
    if !with_trust {
        return;
    }
    if let Some(problem) = &report.time_stamp_problem {
        println!("    time-stamp not used: {problem}");
    }
    let source = match report.time_source {
        TimeSource::Verification => "now",
        TimeSource::SignatureTimeStamp => "time-stamp of the signature",
        TimeSource::DocumentTimeStamp => "document time-stamp",
    };
    println!("  trusted: {} (on {}, {source})", if report.is_trusted() { "yes" } else { "NO" }, report.time);
    if let Some(validation) = &report.validation {
        for problem in &validation.problems {
            println!("    {problem}");
        }
        for name in &validation.unknown_revocation {
            println!("    revocation status unknown: {name}");
        }
    }
}

/// Replaces control characters, which could confuse a terminal.
fn printable(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { '\u{FFFD}' } else { c }).collect()
}

fn describe_measure(measure: &Measure) -> String {
    match measure {
        Measure::Rectilinear(measure) => printable(&measure.ratio),
        Measure::Geospatial(measure) => {
            let system = match (measure.system.epsg, &measure.system.wkt) {
                (Some(code), _) => format!("EPSG {code}"),
                (None, wkt) => printable(wkt.as_deref().unwrap_or("unknown coordinate system")),
            };
            let positions: Vec<String> =
                measure.points.iter().map(|p| format!("({}, {})", p.position.0, p.position.1)).collect();
            format!("{system}, {}", positions.join(" "))
        }
        Measure::Other(subtype) => format!("type {}", printable(subtype)),
    }
}

/// Prints a property with its parts.
fn print_property(name: &str, value: &XmpValue, qualifiers: &[XmpProperty], depth: usize) {
    let indent = "  ".repeat(depth);
    let qualifiers: Vec<String> = qualifiers
        .iter()
        .map(|q| format!(" [{}: {}]", printable(q.name()), printable(q.value.as_text().unwrap_or("..."))))
        .collect();
    let qualifiers = qualifiers.concat();
    if let Some(text) = value.as_text() {
        println!("{indent}{}: {}{qualifiers}", printable(name), printable(text));
        return;
    }
    println!("{indent}{}:{qualifiers}", printable(name));
    if let XmpValue::Structure(fields) = value {
        for field in fields {
            print_property(field.name(), &field.value, &field.qualifiers, depth + 1);
        }
    }
    for item in value.items() {
        print_property("-", &item.value, &item.qualifiers, depth + 1);
    }
}

/// Prints the properties, ordered by namespace.
fn print_properties(properties: &[XmpProperty]) {
    let mut namespaces: Vec<&str> = properties.iter().map(XmpProperty::namespace).collect();
    namespaces.sort_unstable();
    namespaces.dedup();
    for namespace in namespaces {
        println!("  {}", printable(namespace));
        for property in properties.iter().filter(|p| p.namespace() == namespace) {
            print_property(property.name(), &property.value, &property.qualifiers, 2);
        }
    }
}

fn print_pieces(owner: &str, pieces: &[PieceInfo]) {
    for piece in pieces {
        let state = if piece.is_current { "" } else { ", may be out of date" };
        let modified = piece.modified.map_or("no date".to_owned(), |d| d.to_iso8601());
        println!("data of {} for {owner}: {modified}{state}", printable(&piece.name));
    }
}

/// Prints an attached file.
fn print_file(file: &FileEntry) {
    print!("{}", printable(&file.name));
    if let Some(size) = file.size {
        print!("  {size} bytes");
    }
    if let Some(media_type) = &file.media_type {
        print!("  {}", printable(media_type));
    }
    if file.stream.is_none() {
        print!("  (not embedded)");
    }
    println!();
    if let Some(description) = &file.description {
        println!("  {}", printable(description));
    }
    // The first one is the file itself.
    for (name, _) in file.related.iter().skip(1) {
        println!("  related file: {}", printable(name));
    }
}

fn print_collection_file(file: &CollectionFile) {
    print!("  ");
    print_file(&file.file);
    for (key, item) in &file.items {
        let value = match &item.value {
            Some(CollectionValue::Text(text)) => text.clone(),
            Some(CollectionValue::Date(date)) => date.to_string(),
            Some(CollectionValue::Integer(v)) => v.to_string(),
            Some(CollectionValue::Real(v)) => v.to_string(),
            None => String::new(),
        };
        println!("    {} = {}{}", printable(key), printable(item.prefix.as_deref().unwrap_or("")), printable(&value));
    }
}

/// A name for a file in the output folder. The document states the name, so
/// it must not lead to another folder or to a device.
fn safe_name(name: &str, index: usize) -> String {
    let last = name.rsplit(['/', '\\', ':']).next().unwrap_or_default();
    let clean: String = last.chars().map(|c| if c.is_control() || "<>\"|?*".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim_matches(['.', ' ']);
    let stem = clean.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || ["COM", "LPT"].iter().any(|p| stem.strip_prefix(p).is_some_and(|n| n.chars().count() == 1));
    if clean.is_empty() || device { format!("attachment-{}", index + 1) } else { clean.to_owned() }
}

/// Prints what a rendition can play.
fn print_media(media: &MediaInfo) {
    let file = media.file.as_ref().map_or("no file", |f| f.name.as_str());
    let kind = media.media_type.as_deref().map(|t| format!(" ({t})")).unwrap_or_default();
    let part = if media.is_section { ", a part of it" } else { "" };
    println!("    plays {}{}{part}", printable(file), printable(&kind));
}

/// Prints the views of 3D artwork; `first` is the one that is shown first.
fn print_views(views: &[ViewInfo], first: Option<usize>) {
    for (index, view) in views.iter().enumerate() {
        let first = if first == Some(index) { ", shown first" } else { "" };
        println!("    view {}{first}", printable(&view.name));
    }
}

/// Prints an annotation; `number` finds the number of another one.
fn print_annotation(annotation: &AnnotationInfo, number: impl Fn(&AnnotationInfo) -> Option<usize>) {
    let rect = [annotation.rect.llx, annotation.rect.lly, annotation.rect.urx, annotation.rect.ury];
    let rect = rect.map(|v| ((v * 100.0).round() / 100.0).to_string()).join(" ");
    print!("  {} [{rect}]", printable(&annotation.subtype));
    if let Some(author) = &annotation.author {
        print!(", by {}", printable(author));
    }
    if let Some(target) = number(annotation) {
        print!(", {} number {target}", if annotation.grouped { "grouped with" } else { "answers" });
    }
    if let Some(state) = &annotation.state {
        print!(", state {}", printable(state));
    }
    // The flag Hidden (Table 167).
    if annotation.flags & 2 != 0 {
        print!(", hidden");
    }
    println!();
    for line in annotation.contents.iter().flat_map(|c| c.split(['\r', '\n'])).filter(|line| !line.is_empty()) {
        println!("       {}", printable(line));
    }
}

/// Prints a form field.
fn print_field(field: &FieldInfo) {
    let kind = match &field.field_type {
        FieldType::Text { multiline: true, .. } => "text, several lines",
        FieldType::Text { password: true, .. } => "password",
        FieldType::Text { .. } => "text",
        FieldType::CheckBox { .. } => "check box",
        FieldType::Radio { .. } => "radio buttons",
        FieldType::Choice { kind: ChoiceKind::ListBox { .. }, .. } => "list box",
        FieldType::Choice { .. } => "combo box",
        FieldType::Button => "push-button",
        FieldType::Signature => "signature",
    };
    print!("{} ({kind}", printable(&field.name));
    for (set, text) in [
        (field.read_only, "read-only"),
        (field.required, "required"),
        (field.no_export, "not submitted"),
        (field.rich.is_some(), "rich text"),
        (field.has_scripts, "has scripts"),
    ] {
        if set {
            print!(", {text}");
        }
    }
    print!(")");
    match (&field.value, &field.field_type) {
        (FieldValue::None, _) => {}
        (FieldValue::Text(text), _) => print!(": {}", printable(text)),
        (FieldValue::Selected(_), FieldType::CheckBox { .. }) => print!(": on"),
        (FieldValue::Selected(options), _) => print!(": {}", printable(&options.join(" | "))),
    }
    println!();
    if let Some(description) = &field.description {
        println!("  {}", printable(description));
    }
    let options: Vec<&str> = match &field.field_type {
        FieldType::Radio { options, .. } => options.iter().map(String::as_str).collect(),
        FieldType::Choice { options, .. } => options.iter().map(|o| o.text.as_str()).collect(),
        _ => Vec::new(),
    };
    if !options.is_empty() {
        println!("  options: {}", printable(&options.join(" | ")));
    }
}

/// The values of `name=value` arguments, in the order of the names.
fn parse_values(arguments: &[String]) -> Result<Vec<(&str, Vec<&str>)>, String> {
    let mut values: Vec<(&str, Vec<&str>)> = Vec::new();
    for argument in arguments {
        let (name, value) = argument.split_once('=').ok_or_else(|| format!("{argument} is not <name>=<value>"))?;
        match values.iter_mut().find(|(other, _)| *other == name) {
            Some((_, list)) => list.push(value),
            None => values.push((name, vec![value])),
        }
    }
    Ok(values)
}

/// Fills in a form and writes the result to a new file.
fn fill(
    bytes: &[u8],
    access: &Access,
    arguments: &[String],
    output: Option<&str>,
    font: Option<&str>,
) -> telchar::Result<ExitCode> {
    let usage = |message: &str| {
        eprintln!("error: {message}");
        Ok(ExitCode::from(2))
    };
    let Some(output) = output else { return usage("name the new file with --output") };
    let values = match parse_values(arguments) {
        Ok(values) => values,
        Err(message) => return usage(&message),
    };
    let doc = access.open(bytes)?;
    let fields = doc.form()?.map(|form| form.fields).unwrap_or_default();
    let mut form = doc.fill_form()?;
    if let Some(font) = font {
        form.set_fallback_font(std::fs::read(font)?)?;
    }
    for (name, values) in values {
        let field = fields.iter().find(|f| f.name == name);
        let check_box = field.is_some_and(|f| matches!(f.field_type, FieldType::CheckBox { .. }));
        match values.as_slice() {
            [state] if check_box => {
                if !["on", "off"].contains(state) {
                    return usage(&format!("the check box {name} can be on or off"));
                }
                form.set_checked(name, *state == "on")?;
            }
            [""] => {
                form.set(name, &FieldValue::None)?;
            }
            [text] if field.is_none_or(|f| matches!(f.field_type, FieldType::Text { .. })) => {
                form.set_text(name, text)?;
            }
            options => {
                form.select(name, options)?;
            }
        }
        if field.is_some_and(|f| f.has_scripts) {
            eprintln!("note: {name} has scripts, which were not run");
        }
    }
    let filled = form.finish()?;
    write_new(output, &filled)
}

/// Never overwrites a file.
fn write_new(path: &str, bytes: &[u8]) -> telchar::Result<ExitCode> {
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    out.write_all(bytes)?;
    println!("wrote {path}");
    Ok(ExitCode::SUCCESS)
}

/// Puts a file with a damaged structure together again.
fn repair(bytes: &[u8], access: &Access, output: Option<&str>) -> telchar::Result<ExitCode> {
    let Some(output) = output else {
        eprintln!("error: name the new file with --output");
        return Ok(ExitCode::from(2));
    };
    let repaired = match &access.key {
        Some(key) => telchar::file::repair_with_recipient(bytes, &mut key.clone())?,
        None => telchar::file::repair(bytes, &access.password)?,
    };
    for note in &repaired.notes {
        println!("{note}");
    }
    if repaired.notes.is_empty() {
        println!("the structure is not damaged");
    }
    write_new(output, &repaired.pdf)
}

/// Writes the values of the form and the annotations as form data.
fn export(bytes: &[u8], access: &Access, output: Option<&str>) -> telchar::Result<ExitCode> {
    let Some(output) = output else {
        eprintln!("error: name the new file with --output");
        return Ok(ExitCode::from(2));
    };
    let doc = access.open(bytes)?;
    let mut data = doc.export_fields(&FieldSelection::All)?;
    doc.export_annotations(&mut data, |_, _| true)?;
    write_new(output, &data.write()?)
}

/// Applies the redaction annotations, and reports what was removed.
fn redact(
    bytes: &[u8],
    access: &Access,
    output: Option<&str>,
    options: &RedactionOptions,
) -> telchar::Result<ExitCode> {
    let Some(output) = output else {
        eprintln!("error: name the new file with --output");
        return Ok(ExitCode::from(2));
    };
    let Redacted { pdf, report } = access.open(bytes)?.apply_redactions(options)?;
    let written = write_new(output, &pdf)?;
    for page in &report.pages {
        println!("page {}", page.page + 1);
        // The removed text itself is not shown.
        println!("  pieces of text removed: {}", page.text.len());
        println!("  images changed: {}, removed: {}", page.images_changed, page.images_removed);
        println!("  graphics cut or removed: {}", page.graphics);
        println!("  annotations removed: {}", page.annotations);
    }
    for trace in &report.traces {
        println!("removed text still occurs: {} ({})", trace.text, trace.place);
    }
    for place in &report.still_used {
        println!("the original of something that was changed is still used: {place}");
    }
    for place in &report.unsearched {
        println!("not searched: {place}");
    }
    Ok(if report.traces.is_empty() && report.still_used.is_empty() { written } else { ExitCode::from(1) })
}

/// Takes over form data, in up to two incremental updates.
fn import(
    bytes: &[u8],
    access: &Access,
    data: Option<&str>,
    output: Option<&str>,
    font: Option<&str>,
) -> telchar::Result<ExitCode> {
    let (Some(data), Some(output)) = (data, output) else {
        eprintln!("error: name the form data, and the new file with --output");
        return Ok(ExitCode::from(2));
    };
    let mut data = Fdf::parse(&std::fs::read(data)?)?;
    let mut bytes = bytes.to_vec();
    let doc = access.open(&bytes)?;
    if data.is_from(&doc) == Some(false) {
        eprintln!("note: the form data come from another document");
    }
    for key in &data.ignored {
        eprintln!("note: {key} of the form data was ignored");
    }
    if data.scripts != FdfScripts::default() {
        eprintln!("note: the form data have scripts, which were not run");
    }
    if data.differences.is_some() {
        eprintln!("note: the form data also have incremental updates, whose values count if they are signed");
    }
    if !data.pages.is_empty() {
        let pages = doc.import_pages(&data, &[])?;
        for name in pages.missing {
            eprintln!("note: pages from templates of the file {name} were not created");
        }
        (bytes, data) = (pages.bytes, pages.data);
    }
    if !data.fields.is_empty() {
        let doc = access.open(&bytes)?;
        let mut form = doc.fill_form()?;
        if let Some(font) = font {
            form.set_fallback_font(std::fs::read(font)?)?;
        }
        let report = form.import(&data)?;
        for name in report.unknown {
            eprintln!("note: the form has no field {name}");
        }
        for (name, key) in report.ignored {
            eprintln!("note: {key} of the field {name} was ignored");
        }
        bytes = form.finish()?;
    }
    if !data.annotations().is_empty() {
        let doc = access.open(&bytes)?;
        let mut annotator = doc.annotate()?;
        let report = annotator.import(&data)?;
        for name in report.skipped {
            eprintln!("note: the annotation {name} is there already");
        }
        for name in report.unknown_layers {
            eprintln!("note: the document has no layer {name}, so its annotations are always visible");
        }
        bytes = annotator.finish()?;
    }
    write_new(output, &bytes)
}

fn run(
    command: &str,
    bytes: &[u8],
    access: &Access,
    trusted: Option<Vec<Certificate>>,
    folder: Option<&str>,
) -> telchar::Result<ExitCode> {
    let doc = access.open(bytes)?;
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
                    if e.streams == CryptMethod::Identity {
                        print!("encrypted: only attached files, {}", e.embedded_files);
                    } else {
                        print!("encrypted: {}", e.streams);
                    }
                    match e.handler {
                        SecurityHandler::Standard => print!(", revision {}", e.revision),
                        SecurityHandler::PublicKey => print!(", for holders of certificates"),
                    }
                    println!(", opened as {:?}", e.access);
                    println!("allowed:   {}", allowed(e.allowed()));
                }
            }
            println!("linearized: {}", if doc.file().is_linearized() { "yes" } else { "no" });
            println!("metadata:  {}", if doc.metadata_xml()?.is_some() { "XMP stream" } else { "none" });
            Ok(ExitCode::SUCCESS)
        }
        "check" | "wtpdf" | "pdfua" => {
            let diags = match command {
                "wtpdf" => doc.check_wtpdf(WtpdfLevel::Accessibility),
                "pdfua" => doc.check_pdfua(),
                _ => doc.check(),
            };
            for d in &diags {
                println!("{d}");
            }
            if diags.is_empty() {
                println!("no problems found");
                if command != "check" {
                    println!("note: many requirements need human judgement and are not checked");
                }
                Ok(ExitCode::SUCCESS)
            } else {
                Ok(ExitCode::from(1))
            }
        }
        "pdfx" => {
            let report = doc.check_pdfx();
            for d in &report.problems {
                println!("{d}");
            }
            for d in &report.unsettled {
                println!("not settled without ISO 15930-7: {d}");
            }
            if report.is_empty() {
                println!("no problems found");
                println!("note: the rules come from public sources, not from the text of ISO 15930-7");
            }
            Ok(if report.problems.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) })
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
                for (key, value) in [
                    ("T", &e.title),
                    ("Lang", &e.language),
                    ("Alt", &e.alt),
                    ("ActualText", &e.actual_text),
                    ("Phoneme", &e.phoneme),
                ] {
                    if let Some(v) = value {
                        print!(" {key}={v:?}");
                    }
                }
                for class in &e.classes {
                    print!(" .{class}");
                }
                for p in e.user_properties() {
                    print!(" {:?}={}", p.name, p.formatted.unwrap_or_else(|| value_text(&p.value)));
                }
                for k in &e.kids {
                    match k {
                        StructureKid::Element(_) => {}
                        StructureKid::Content { page, stream, mcid, .. } => {
                            let number = pages.iter().position(|p| p.id == *page).map_or(0, |n| n + 1);
                            let form = stream.map(|id| format!(" form {id}")).unwrap_or_default();
                            print!(" [page {number}{form} MCID {mcid}]");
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
            let mut code = ExitCode::SUCCESS;
            for id in doc.file().object_ids() {
                let body = match doc.file().get(id) {
                    Ok(body) => body,
                    Err(error) => {
                        println!("{} {} obj", id.number, id.generation);
                        eprintln!("error: object {id}: {error}");
                        code = ExitCode::FAILURE;
                        continue;
                    }
                };
                match body {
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
            Ok(code)
        }
        "metadata" => {
            let mut code = ExitCode::SUCCESS;
            match doc.xmp() {
                Ok(Some(xmp)) => {
                    println!("the document");
                    print_properties(&xmp.properties);
                }
                Ok(None) => println!("no metadata of the document"),
                Err(error) => {
                    eprintln!("error: the metadata of the document: {error}");
                    code = ExitCode::FAILURE;
                }
            }
            for found in doc.object_metadata() {
                println!("object {}", found.object);
                match doc.metadata_stream(found.stream) {
                    Ok(xmp) => print_properties(&xmp.properties),
                    Err(error) => println!("  {error}"),
                }
            }
            print_pieces("the document", &doc.document_pieces()?);
            for (index, page) in doc.pages()?.iter().enumerate() {
                print_pieces(&format!("page {}", index + 1), &doc.page_pieces(page)?);
            }
            for id in doc.file().object_ids() {
                // Damaged objects are no reason to leave out the others.
                if let Ok(Some(IndirectBody::Stream(form))) = doc.file().get(id)
                    && form.dict.get_name("Subtype").is_some_and(|name| *name == "Form")
                {
                    print_pieces(&format!("form {id}"), &doc.form_pieces(id)?);
                }
            }
            for extension in doc.extensions()? {
                print!("extension {} {}", printable(&extension.prefix), extension.base_version);
                print!(", level {}", extension.level);
                println!("  {}", printable(&extension.url));
            }
            Ok(code)
        }
        "names" => {
            let mut found = false;
            let mut code = ExitCode::SUCCESS;
            for tree in NameTree::ALL {
                let entries = doc.name_tree(tree).unwrap_or_else(|error| {
                    eprintln!("error: {}: {error}", tree.key());
                    (found, code) = (true, ExitCode::FAILURE);
                    Vec::new()
                });
                for (name, value) in entries {
                    found = true;
                    let name = read_text_string(&name);
                    print!("{}: {}", tree.key(), printable(&name));
                    match value.as_reference() {
                        Some(id) => println!("  {id}"),
                        None => println!(),
                    }
                }
            }
            if !found {
                println!("no names");
            }
            Ok(code)
        }
        "files" => {
            let files = doc.attachments()?;
            for (_, file) in &files {
                print_file(file);
            }
            if files.is_empty() {
                println!("no attached files");
            }
            if let Some(folder) = folder {
                for (index, (_, file)) in files.iter().enumerate() {
                    let Some(data) = doc.file_data(file)? else { continue };
                    let path = std::path::Path::new(folder).join(safe_name(&file.name, index));
                    // Never overwrites a file.
                    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
                    out.write_all(&data)?;
                    println!("wrote {}", path.display());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "collection" => {
            if let Some(payload) = doc.encrypted_payload()? {
                let version = payload.version.map(|v| format!(" {v}")).unwrap_or_default();
                println!("wrapper of a document encrypted with {}{}", printable(&payload.filter), printable(&version));
            }
            let Some(collection) = doc.collection()? else {
                println!("no collection");
                return Ok(ExitCode::SUCCESS);
            };
            for (key, field) in &collection.fields {
                println!("field {}: {} ({:?})", printable(key), printable(&field.name), field.kind);
            }
            for (index, folder) in collection.folders.iter().enumerate() {
                let mut path = folder.name.clone();
                let mut parent = folder.parent;
                while let Some(folder) = parent.and_then(|p| collection.folders.get(p)) {
                    path = format!("{}/{path}", folder.name);
                    parent = folder.parent;
                }
                println!("{}/", printable(&path));
                collection.files.iter().filter(|f| f.folder == Some(index)).for_each(print_collection_file);
            }
            collection.files.iter().filter(|f| f.folder.is_none()).for_each(print_collection_file);
            Ok(ExitCode::SUCCESS)
        }
        "layers" => {
            let Some(layers) = doc.layers()? else {
                println!("no layers");
                return Ok(ExitCode::SUCCESS);
            };
            for group in layers.groups() {
                println!("{:<4} {}", if layers.is_on(group.id) { "on" } else { "off" }, group.name);
            }
            for (index, name) in layers.configurations(&doc)?.iter().enumerate() {
                println!("configuration {}: {}", index + 1, name.as_deref().unwrap_or("(no name)"));
            }
            Ok(ExitCode::SUCCESS)
        }
        "parts" => {
            let Some(tree) = doc.document_parts()? else {
                println!("no document parts");
                return Ok(ExitCode::SUCCESS);
            };
            for part in &tree.parts {
                let name = tree.level_names.get(part.level).map_or("part", String::as_str);
                let record = if tree.record_level == Some(part.level) { ", record" } else { "" };
                print!(
                    "{}{}: pages {} to {}",
                    "  ".repeat(part.level),
                    printable(name),
                    part.pages.start + 1,
                    part.pages.end
                );
                println!("{record}");
                for (key, value) in part.metadata.iter() {
                    let key = printable(&String::from_utf8_lossy(key.as_bytes()));
                    let value = match doc.file().resolve(value)? {
                        Object::String(s) => decode_text_string(s.as_bytes())?.text,
                        other => String::from_utf8_lossy(&to_vec(&other)?).into_owned(),
                    };
                    println!("{}  {key} = {}", "  ".repeat(part.level), printable(&value));
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "requirements" => {
            let requirements = doc.requirements()?;
            for requirement in &requirements {
                print!("{}: penalty {}", printable(&requirement.kind), requirement.penalty);
                match (&requirement.version, &requirement.extension) {
                    (Some(version), _) => println!(", version {}", printable(version)),
                    (_, Some(e)) => {
                        println!(", extension {} {} of PDF {}", printable(&e.prefix), e.level, e.base_version)
                    }
                    _ => println!(),
                }
            }
            if requirements.is_empty() {
                println!("no requirements");
            }
            Ok(ExitCode::SUCCESS)
        }
        "measures" => {
            let mut none = true;
            for (index, page) in doc.pages()?.iter().enumerate() {
                for viewport in doc.viewports(page)? {
                    let r = viewport.rect();
                    print!("page {}, viewport [{} {} {} {}]", index + 1, r.llx, r.lly, r.urx, r.ury);
                    if let Some(name) = &viewport.name {
                        print!(" {}", printable(name));
                    }
                    println!(": {}", viewport.measure.as_ref().map_or("no measure".into(), describe_measure));
                    none = false;
                }
                for annotation in doc.annotations(page)? {
                    if let Some(measure) = doc.measure_of(&annotation.dict)? {
                        let contents = printable(annotation.contents.as_deref().unwrap_or_default());
                        let subtype = printable(&annotation.subtype);
                        println!("page {}, {subtype} {contents}: {}", index + 1, describe_measure(&measure));
                        none = false;
                    }
                }
            }
            if none {
                println!("no measures");
            }
            Ok(ExitCode::SUCCESS)
        }
        "actions" => {
            let actions = doc.actions()?;
            for action in &actions {
                print!("{}: {}", printable(&action.place.to_string()), printable(&action.kind));
                // What matters most about an action: where it leads.
                for key in ["URI", "F", "N", "D"] {
                    if let Some(value) = action.dict.get(key) {
                        print!(" {key}={}", printable(&String::from_utf8_lossy(&to_vec(value)?)));
                    }
                }
                println!();
                match action.script(&doc) {
                    Ok(None) => {}
                    Ok(Some(script)) => script.lines().for_each(|line| println!("    {}", printable(line))),
                    Err(e) => println!("    (damaged script: {e})"),
                }
            }
            if actions.is_empty() {
                println!("no actions");
            }
            Ok(ExitCode::SUCCESS)
        }
        "media" => {
            let mut none = true;
            for (index, page) in doc.pages()?.iter().enumerate() {
                for media in doc.multimedia(page)? {
                    none = false;
                    let title = media.title.or(media.contents).unwrap_or_default();
                    let title = printable(&title);
                    match &media.kind {
                        MultimediaKind::Screen(renditions) => {
                            println!("page {}, player {title}", index + 1);
                            renditions.iter().for_each(print_media);
                        }
                        MultimediaKind::Artwork(artwork) => {
                            let (format, size) = (printable(&artwork.format), doc.artwork_data(artwork)?.len());
                            println!("page {}, 3D artwork {title}: {format}, {size} bytes", index + 1);
                            print_views(&artwork.views, artwork.first_view);
                        }
                        MultimediaKind::RichMedia { assets, configurations, views } => {
                            println!("page {}, rich media {title}", index + 1);
                            for scene in configurations {
                                let name = printable(scene.name.as_deref().unwrap_or_default());
                                let files = scene.instances.iter().map(|(kind, file)| format!("{file} ({kind})"));
                                let files = printable(&files.collect::<Vec<_>>().join(", "));
                                println!("    scene {name}: {}, {files}", printable(&scene.kind));
                            }
                            for (name, _) in assets {
                                println!("    file {}", printable(name));
                            }
                            print_views(views, None);
                        }
                    }
                }
            }
            for (name, renditions) in doc.renditions()? {
                none = false;
                println!("rendition {}", printable(&name));
                renditions.iter().for_each(print_media);
            }
            if none {
                println!("no media");
            }
            Ok(ExitCode::SUCCESS)
        }
        "annotations" => {
            let mut none = true;
            for (index, page) in doc.pages()?.iter().enumerate() {
                let all = doc.annotations(page)?;
                if !all.is_empty() {
                    println!("page {}", index + 1);
                    none = false;
                }
                for (number, annotation) in all.iter().enumerate() {
                    print!("{:>4}", number + 1);
                    print_annotation(annotation, |a| {
                        let target = a.reply_to?;
                        all.iter().position(|other| other.id == Some(target)).map(|at| at + 1)
                    });
                }
            }
            if none {
                println!("no annotations");
            }
            Ok(ExitCode::SUCCESS)
        }
        "fields" => {
            let Some(form) = doc.form()? else {
                println!("no form");
                return Ok(ExitCode::SUCCESS);
            };
            form.fields.iter().for_each(print_field);
            if form.has_xfa {
                println!("note: the form is also defined with XFA, which is not read");
            }
            Ok(ExitCode::SUCCESS)
        }
        "signatures" => {
            let with_trust = trusted.is_some();
            let store = Store { trusted: trusted.unwrap_or_default(), ..Store::default() };
            let reports = doc.verify_signatures(&store, &VerificationOptions::default())?;
            for report in &reports {
                print_report(report, with_trust);
            }
            for record in doc.validation_records()? {
                let name = record.field.map_or("another version".into(), |f| printable(&f));
                let time = record.stamped.map(|t| format!(", time-stamp {t}")).unwrap_or_default();
                println!("validation data for {name}{time}");
            }
            if let Some(text) = doc.legal_attestation()?.and_then(|legal| legal.attestation) {
                println!("legal attestation: {}", printable(&text));
            }
            if reports.is_empty() {
                println!("the document is not signed");
            } else if !with_trust {
                println!("note: signers are not checked; name trusted certificates with --trust");
            }
            let accepted = |r: &SignatureReport| if with_trust { r.is_trusted() } else { r.is_valid() };
            Ok(if reports.iter().all(accepted) { ExitCode::SUCCESS } else { ExitCode::from(1) })
        }
        other => {
            eprintln!("unknown command '{other}'");
            Ok(ExitCode::from(2))
        }
    }
}

/// A simple value of a user property.
fn value_text(value: &Object) -> String {
    match value {
        Object::String(s) => match decode_text_string(s.as_bytes()) {
            Ok(decoded) => format!("{:?}", decoded.text),
            Err(_) => "(invalid)".into(),
        },
        Object::Integer(i) => i.to_string(),
        Object::Real(r) => r.to_string(),
        Object::Boolean(b) => b.to_string(),
        _ => "...".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_of_fields() {
        let arguments = ["a=1=2", "b=x", "c=", "b=y"].map(String::from);
        let values = parse_values(&arguments).unwrap();
        assert_eq!(values, [("a", vec!["1=2"]), ("b", vec!["x", "y"]), ("c", vec![""])]);
        assert!(parse_values(&["a".to_owned()]).is_err());
    }

    #[test]
    fn names_from_documents_are_safe() {
        for (name, expected) in [
            ("a.txt", "a.txt"),
            ("Größe 1.txt", "Größe 1.txt"),
            ("../../a.txt", "a.txt"),
            ("..\\a.txt", "a.txt"),
            ("C:\\x\\a.txt", "a.txt"),
            ("a.txt:stream", "stream"),
            ("a\\/b", "b"),
            ("..", "attachment-3"),
            ("", "attachment-3"),
            ("a/", "attachment-3"),
            ("nul.txt", "attachment-3"),
            ("CON .x", "attachment-3"),
            ("COM1", "attachment-3"),
            ("COMA1", "COMA1"),
            (".hidden. ", "hidden"),
            ("a\nb?", "a_b_"),
        ] {
            assert_eq!(safe_name(name, 2), expected, "{name}");
        }
    }
}
