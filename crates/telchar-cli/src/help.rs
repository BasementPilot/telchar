//! What `telchar --help` shows: the commands and their options.

/// A command of the program.
pub(crate) struct Command {
    pub(crate) name: &'static str,
    /// What follows the name.
    arguments: &'static str,
    /// One line for the list of commands.
    summary: &'static str,
    /// Further lines for the help about this command.
    details: &'static str,
}

const fn command(name: &'static str, arguments: &'static str, summary: &'static str, details: &'static str) -> Command {
    Command { name, arguments, summary, details }
}

/// The commands in the order of the list, in groups with a title.
pub(crate) const GROUPS: [(&str, &[Command]); 4] = [
    (
        "Look at a file",
        &[
            command("info", "<file>", "version, pages, encryption and document information", ""),
            command(
                "text",
                "<file> [--page <number>] [--annotations] [--positions]",
                "the text of the pages",
                "--page <number>  only this page\n\
                 --annotations    also the text of annotations and form fields\n\
                 --positions      a line for each word: page, area and text",
            ),
            command(
                "render",
                "<file> [options]",
                "draw a page as PNG picture",
                "Draws the first page with 96 dpi to page.png, unless options say otherwise,\n\
                 and lists what the picture does not show exactly.\n\n\
                 --output <picture.png>  the new file\n\
                 --page <number>         the page\n\
                 --dpi <number>          the resolution\n\
                 --fit <width>x<height>  the largest size in pixels, instead of --dpi\n\
                 --box <box>             the area: media, crop, bleed, trim or art\n\
                 --transparent           without white paper\n\
                 --no-annotations        without annotations and form fields\n\
                 --print                 annotations and layers of the printed page\n\
                 --proof                 show what overprints\n\
                 --guidelines            show the page boundaries\n\
                 --font <file>           for text whose font is not embedded\n\
                 --cmyk <profile.icc>    for DeviceCMYK without output intent\n\
                 --plates <folder>       a picture for each ink instead of one picture",
            ),
            command(
                "compare",
                "<file> <new file> [options]",
                "what is different between two files",
                "Lists changed words, and pages that were added, were removed or look\n\
                 different. The exit code is 1 if there are differences, and 2 if the files\n\
                 cannot be compared completely.\n\n\
                 --output <folder>  draw both versions of changed pages side by side: removed\n\
                 \x20                  words red, added ones green, other changes framed\n\
                 --only-text        do not compare how the pages look\n\
                 --dpi <number>     the resolution for comparing and drawing (default 96)\n\n\
                 Also --box, --no-annotations, --print, --proof, --font and --cmyk as for\n\
                 render.",
            ),
            command("pages", "<file>", "page boxes and rotation", ""),
            command("tags", "<file>", "the structure tree of a tagged file", ""),
            command("objects", "<file>", "every indirect object", ""),
            command(
                "metadata",
                "<file>",
                "metadata (XMP), private data and extensions",
                "Shows the metadata of the document and of objects, private data of\n\
                 applications, and the extensions that the file uses.",
            ),
            command("names", "<file>", "named objects, pages and templates", ""),
            command(
                "files",
                "<file> [--extract <folder>]",
                "attached files",
                "--extract <folder>  write the attached files to this folder",
            ),
            command("collection", "<file>", "the collection (portfolio): fields, folders and files", ""),
            command("layers", "<file>", "layers (optional content) and their states", ""),
            command("parts", "<file>", "document parts with their metadata", ""),
            command("requirements", "<file>", "what the file requires of programs", ""),
            command("measures", "<file>", "scales of drawings and positions of maps", ""),
            command("annotations", "<file>", "annotations of each page", ""),
            command(
                "media",
                "<file>",
                "sound, video and 3D artwork",
                "Also lists the views of 3D artwork. `telchar files <file> --extract <folder>`\n\
                 writes the files.",
            ),
            command(
                "actions",
                "<file>",
                "what the file does when it is opened, clicked and so on",
                "Also shows scripts. Nothing is executed.",
            ),
        ],
    ),
    (
        "Check a file (exit code 1 if there are problems)",
        &[
            command("check", "<file>", "the rules of PDF 2.0 (ISO 32000-2)", ""),
            command(
                "pdfa",
                "<file> [--level 2b|2u|3b|3u|4|4e|4f]",
                "PDF/A for long-term preservation",
                "--level <level>  this level instead of the one that the file claims\n\n\
                 The rules are those of veraPDF, not from the text of ISO 19005.",
            ),
            command(
                "pdfua",
                "<file> [--part 1|2]",
                "PDF/UA for accessibility",
                "--part <part>    this part instead of the one that the file claims; without\n\
                 \x20                a claim, part 1 for files before PDF 2.0\n\n\
                 Covers the rules that a program can check. Many others need human judgement.",
            ),
            command(
                "wtpdf",
                "<file>",
                "Well-Tagged PDF 1.0 for accessibility",
                "Covers the rules that a program can check. Many others need human judgement.",
            ),
            command(
                "pdfx",
                "<file>",
                "PDF/X-4 for print production",
                "The rules come from public sources, not from the text of ISO 15930-7.",
            ),
            command(
                "invoice",
                "<file> [--output <file.xml>]",
                "electronic invoice (ZUGFeRD, Factur-X)",
                "Shows the profile and checks the rules for the PDF file. The amounts in the\n\
                 invoice are not checked.\n\n\
                 --output <file.xml>  write the XML of the invoice",
            ),
            command(
                "signatures",
                "<file> [--trust <certificates.pem>]",
                "the signatures",
                "The exit code is 0 only if all signatures are valid and, with --trust,\n\
                 trusted.\n\n\
                 --trust <certificates.pem>  the certificates to trust",
            ),
        ],
    ),
    (
        "Forms",
        &[
            command("fields", "<file>", "form fields with their values", ""),
            command(
                "fill",
                "<file> <name>=<value>... --output <new file> [--font <file>]",
                "fill in a form",
                "Check boxes are \"on\" or \"off\". Repeat a name to select several options. An\n\
                 empty value clears a field.\n\n\
                 --output <new file>  the filled in form\n\
                 --font <file>        for characters that the fonts of the form do not have",
            ),
            command(
                "export",
                "<file> --output <new file>",
                "write form data and annotations as FDF or XFDF file",
                "--output <new file>  the new file: XFDF (XML) if its name ends with .xfdf",
            ),
            command(
                "import",
                "<file> <data file> --output <new file> [--font <file>]",
                "take over form data and annotations of an FDF or XFDF file",
                "--output <new file>  the filled in form\n\
                 --font <file>        for characters that the fonts of the form do not have, and\n\
                 \x20                    for text boxes and stamps without appearance",
            ),
        ],
    ),
    (
        "Make a new file (the old one is not changed)",
        &[
            command(
                "assemble",
                "<file>[=<pages>]... --output <new file> [options]",
                "merge, split and reorder pages of one or several files",
                "Pages are all, or such as \"1-3,7,12-\", in this order:\n\
                 telchar assemble a.pdf=1-3 b.pdf --output new.pdf\n\n\
                 --output <new file>  the new file\n\
                 --remove-signatures  permit that signatures are lost\n\
                 --decrypt            permit that the new file is not encrypted",
            ),
            command(
                "to-pdfa",
                "<file> --output <new file> [options]",
                "convert to PDF/A",
                "Repairs what has one certain meaning and removes what PDF/A forbids, such as\n\
                 scripts. The look stays. Says what was changed and what was lost. If something\n\
                 is in the way, such as fonts that are not embedded, no file is written (exit\n\
                 code 1).\n\n\
                 --output <new file>    the new file\n\
                 --level <level>        2b, 2u, 3b, 3u, 4, 4e or 4f; without this, 3b for files\n\
                 \x20                      before PDF 2.0, otherwise 4, or 4f with attached files\n\
                 --cmyk <profile.icc>   the printing condition, for files with CMYK colours\n\
                 --font <file>          for text whose font is not embedded; repeat this for\n\
                 \x20                      several fonts. <name>=<file> is for a font that has\n\
                 \x20                      another name, such as Helvetica=LiberationSans.ttf\n\
                 --remove-signatures    permit that signatures are lost\n\
                 --decrypt              permit that the new file is not encrypted",
            ),
            command(
                "optimize",
                "<file> --output <new file> [options]",
                "make a file smaller",
                "Merges equal fonts and images, compresses better and leaves out what is not in\n\
                 use, also glyphs of embedded fonts. Without --max-dpi, everything looks\n\
                 exactly as before.\n\n\
                 --output <new file>     the new file\n\
                 --max-dpi <number>      reduce images with more pixels for an inch, such as\n\
                 \x20                       150 for screens or 300 for printing\n\
                 --quality <number>      of reduced photos, from 1 to 100 (default 85)\n\
                 --keep-fonts            leave fonts as they are, for changing text later\n\
                 --discard-private-data  leave out data for certain programs, and small\n\
                 \x20                       pictures of pages\n\
                 --remove-signatures     permit that signatures are lost\n\
                 --decrypt               permit that the new file is not encrypted",
            ),
            command(
                "redact",
                "<file> --output <new file> [options]",
                "remove what redaction annotations mark",
                "Lists where the removed text still occurs, with exit code 1 if it does.\n\n\
                 --output <new file>          the new file\n\
                 --remove-undecodable-images  remove marked images as a whole if their data\n                             \
                 are damaged\n\
                 --remove-signatures          permit that signatures are lost\n\
                 --decrypt                    permit that the new file is not encrypted",
            ),
            command(
                "stamp",
                "<file> --output <new file> [settings] --text <text>...",
                "add page numbers, headers, footers, watermarks or pictures",
                "Each --text and --picture is drawn with the settings that come before it,\n\
                 so that one call can add several things. Placeholders in texts: {page},\n\
                 {pages}, {label} (the page label of the file) and {number}, which counts\n\
                 the stamped pages, for Bates numbers.\n\n\
                 --output <new file>   the new file\n\
                 --text <text>         a line of text\n\
                 --picture <file>      PNG, JPEG, WebP, TIFF, GIF, BMP or SVG\n\n\
                 Settings:\n\
                 --font <file>         the font of texts (needed for them)\n\
                 --size <points>       the size of texts (default 10)\n\
                 --width <points>      the width of pictures (default: their own size, at\n\
                 \x20                     most what fits)\n\
                 --at <place>          top-left, top, top-right, left, center, right,\n\
                 \x20                     bottom-left, bottom (default) or bottom-right\n\
                 --margin <points>     the distance from the edges (default 28, 1 cm)\n\
                 --color <#rrggbb>     the colour of texts (default black)\n\
                 --opacity <0 to 1>    1 is opaque (default)\n\
                 --angle <degrees>     turned counter-clockwise; texts in the center follow\n\
                 \x20                     the diagonal unless this is given\n\
                 --below, --above      behind or in front of the content (default)\n\
                 --pages <list>        such as 1,3-5,8- (default all)\n\
                 --start <number>      the first {number} (default 1)\n\
                 --digits <count>      zeros in front of {number} up to this length\n\n\
                 Example: --font Arial.ttf --at bottom-right --text \"{page} / {pages}\"\n\
                 \x20 --at center --size 60 --opacity 0.2 --text DRAFT",
            ),
            command(
                "sign",
                "<file> --key <file> --output <new file> [options]",
                "sign a file with your certificate",
                "Earlier signatures stay valid, if they permit another one.\n\n\
                 --output <new file>      the signed file\n\
                 --key <file>             private key with its certificate (PKCS #12 such as\n\
                 \x20                        .p12 and .pfx, or PEM)\n\
                 --key-password <text>    the password of this file. Others on the computer may\n\
                 \x20                        see it; the variable TELCHAR_KEY_PASSWORD is safer\n\
                 --certificates <file>    the certificate (PEM), if it is not with the key, and\n\
                 \x20                        those of the authorities that issued it\n\
                 --password <text>        the password of an encrypted document, also in the\n\
                 \x20                        variable TELCHAR_PASSWORD\n\
                 --time-stamp <address>   proves the time with this time-stamp authority, which\n\
                 \x20                        gets a hash value of the signature (http://)\n\
                 --field <name>           the signature field, which is made if it is missing\n\
                 --reason, --location, --contact, --name <text>\n\
                 \x20                        details of the signature\n\
                 --certify <changes>      certify the document, and permit later changes: none,\n\
                 \x20                        forms (also signing) or annotations (also forms)\n\
                 --long-term              stores in the file what shows that the certificates\n\
                 \x20                        were not revoked, from the addresses that they name\n\
                 \x20                        (OCSP, revocation lists), so that the signature can\n\
                 \x20                        still be checked when these are gone (PAdES B-LT)\n\
                 --trust <file>           with --long-term: the root certificate (PEM), if\n\
                 \x20                        --certificates does not contain it\n\
                 --archive                with --long-term and --time-stamp: then adds a time-\n\
                 \x20                        stamp of the whole document (PAdES B-LTA)\n\n\
                 Without these, the signature is invisible:\n\n\
                 --area <left>,<bottom>,<width>,<height>\n\
                 \x20                        its place in points, from the lower left corner; not\n\
                 \x20                        for existing fields\n\
                 --page <number>          the page (default 1)\n\
                 --font <file>            shows name, time, reason and location with this font\n\
                 --picture <file>         shows a picture",
            ),
            command(
                "repair",
                "<file> --output <new file>",
                "make a file with a damaged structure readable",
                "Also says what was wrong.\n\n\
                 --output <new file>  the new file",
            ),
        ],
    ),
];

/// The version of the program.
pub(crate) const VERSION: &str = concat!("telchar ", env!("CARGO_PKG_VERSION"), "\n");

const ENCRYPTED: &str = "\
Encrypted files:
  --password <password>  the password. Others on the computer may see it in the
                         command line; the variable TELCHAR_PASSWORD is safer
  --key <file>           private key and certificate (PEM or PKCS #12) for files
                         that are encrypted for their holder; the password is
                         then the one of this file
";

pub(crate) fn find(name: &str) -> Option<&'static Command> {
    GROUPS.iter().flat_map(|(_, commands)| *commands).find(|c| c.name == name)
}

/// The help about the program.
pub(crate) fn overview() -> String {
    let mut out = String::from(
        "Telchar reads, checks, changes and draws PDF files.\n\n\
         Usage: telchar <command> <file> [options]\n",
    );
    for (title, commands) in GROUPS {
        out.push_str(&format!("\n{title}:\n"));
        for c in commands {
            out.push_str(&format!("  {:<13} {}\n", c.name, c.summary));
        }
    }
    out.push_str(&format!(
        "\n{ENCRYPTED}\n\
         `telchar help <command>` explains a command, `telchar --version` shows the version.\n\
         Exit codes: 0 if all is well, 1 if problems were found, 2 for errors.\n"
    ));
    out
}

impl Command {
    /// How the command is called.
    pub(crate) fn usage(&self) -> String {
        format!("Usage: telchar {} {}\n", self.name, self.arguments)
    }

    /// The help about the command.
    pub(crate) fn help(&self) -> String {
        let mut out = format!("telchar {}: {}\n\n{}\n", self.name, self.summary, self.usage());
        if !self.details.is_empty() {
            out.push_str(&format!("{}\n\n", self.details));
        }
        // This one has its own meaning of the key.
        if self.name == "sign" { out.trim_end().to_owned() + "\n" } else { out + ENCRYPTED }
    }
}
