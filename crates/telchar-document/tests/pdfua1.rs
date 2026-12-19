//! The rules of `Document::check_pdfua1`, each with a file that breaks it.
//!
//! With the variable `PDFUA_CASES`, the files are written to that folder;
//! `tools/verify_pdfa.py` compares them with veraPDF.
#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use telchar_document::Document;

const METADATA: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:pdfuaid="http://www.aiim.org/pdfua/ns/id/"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Title</rdf:li></rdf:Alt></dc:title><pdfuaid:part>1</pdfuaid:part></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;

/// A small file. Objects 1 to 7 are the catalog, the page tree, the page, its
/// content, the metadata, the structure tree root and the parent tree; those
/// of `objects` follow from 8 on, the structure elements from 100 on.
struct Sample {
    header: &'static str,
    /// Elements as in `P{/Alt (x)}(* Span(*))`: entries in braces, children in
    /// parentheses, `*` for a content item and `@8` for annotation 8.
    tree: String,
    /// The text of each content item is replaced by this.
    content: String,
    catalog: String,
    root: String,
    page: String,
    metadata: String,
    trailer: String,
    objects: Vec<String>,
}

const LANG: &str = "/Lang (en)";
const VIEW: &str = "/MarkInfo <</Marked true>> /ViewerPreferences <</DisplayDocTitle true>>";

fn sample(tree: &str) -> Sample {
    Sample {
        header: "%PDF-1.7",
        tree: tree.into(),
        content: String::new(),
        catalog: format!("{LANG} {VIEW}"),
        root: String::new(),
        page: String::new(),
        metadata: METADATA.into(),
        trailer: String::new(),
        objects: Vec::new(),
    }
}

/// The written parts of a structure tree.
#[derive(Default)]
struct Tree {
    elements: BTreeMap<usize, String>,
    /// The parent of each content item.
    items: Vec<usize>,
    annotations: BTreeMap<usize, usize>,
}

impl Tree {
    /// Reads elements up to a closing parenthesis and returns their `K`.
    fn children(&mut self, text: &mut &str, parent: usize) -> String {
        let mut out = String::new();
        loop {
            *text = text.trim_start();
            match text.chars().next() {
                None => return out,
                Some(')') => {
                    *text = &text[1..];
                    return out;
                }
                Some('*') => {
                    write!(out, "{} ", self.items.len()).unwrap();
                    self.items.push(parent);
                    *text = &text[1..];
                }
                Some('@') => {
                    let end = text[1..].find(|c: char| !c.is_ascii_digit()).map_or(text.len(), |n| n + 1);
                    let object: usize = text[1..end].parse().unwrap();
                    write!(out, "<</Type /OBJR /Obj {object} 0 R>> ").unwrap();
                    self.annotations.insert(object, parent);
                    *text = &text[end..];
                }
                Some(_) => {
                    let end = text.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(text.len());
                    let (name, rest) = text.split_at(end);
                    assert!(!name.is_empty(), "{text}");
                    let id = 100 + self.elements.len();
                    self.elements.insert(id, String::new());
                    *text = rest;
                    let mut entries = "";
                    if let Some(rest) = text.strip_prefix('{') {
                        (entries, *text) = rest.split_once('}').unwrap();
                    }
                    let mut kids = String::new();
                    if let Some(rest) = text.strip_prefix('(') {
                        *text = rest;
                        kids = self.children(text, id);
                    }
                    let p = if entries.contains("/P ") { String::new() } else { format!("/P {parent} 0 R") };
                    let element = format!("<</Type /StructElem /S /{name} {p} /Pg 3 0 R {entries} /K [{kids}]>>");
                    self.elements.insert(id, element);
                    write!(out, "{id} 0 R ").unwrap();
                }
            }
        }
    }
}

impl Sample {
    fn with(mut self, change: impl FnOnce(&mut Self)) -> Self {
        change(&mut self);
        self
    }

    fn write(&self) -> Vec<u8> {
        let mut tree = Tree::default();
        let roots = tree.children(&mut self.tree.as_str(), 6);
        let mut content = String::new();
        for (mcid, parent) in tree.items.iter().enumerate() {
            let name = tree.elements[parent].split('/').nth(3).unwrap().split(' ').next().unwrap();
            writeln!(content, "/{name} <</MCID {mcid}>> BDC 10 10 5 5 re f EMC").unwrap();
        }
        content.push_str(&self.content);
        let items: String = tree.items.iter().map(|p| format!("{p} 0 R ")).collect();
        let keys: String = tree.annotations.iter().map(|(a, p)| format!("{a} {p} 0 R ")).collect();
        let mut objects: BTreeMap<usize, String> = tree.elements;
        let has_tree = !self.tree.is_empty();
        let structure = if has_tree { "/StructTreeRoot 6 0 R" } else { "" };
        for (i, object) in [
            format!("<</Type /Catalog /Pages 2 0 R /Metadata 5 0 R {structure} {}>>", self.catalog),
            "<</Type /Pages /Kids [3 0 R] /Count 1>>".into(),
            format!(
                "<</Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /StructParents 0 {}>>",
                if self.page.contains("/Resources") {
                    self.page.clone()
                } else {
                    format!("/Resources <<>> {}", self.page)
                }
            ),
            stream("", &content),
            stream("/Type /Metadata /Subtype /XML", &self.metadata),
            format!("<</Type /StructTreeRoot /K [{roots}] /ParentTree 7 0 R {}>>", self.root),
            format!("<</Nums [0 [{items}] {keys}]>>"),
        ]
        .into_iter()
        .chain(self.objects.iter().cloned())
        .enumerate()
        {
            if has_tree || !(6..=7).contains(&(i + 1)) {
                objects.insert(i + 1, object);
            }
        }
        let mut out = format!("{}\n%\u{e4}\u{f6}\u{fc}\u{df}\n", self.header);
        let mut xref = String::from("xref\n0 1\n0000000000 65535 f \n");
        for (id, object) in &objects {
            write!(xref, "{id} 1\n{:010} 00000 n \n", out.len()).unwrap();
            write!(out, "{id} 0 obj\n{object}\nendobj\n").unwrap();
        }
        let start = out.len();
        let size = objects.keys().last().unwrap() + 1;
        let id = "/ID [<00112233445566778899AABBCCDDEEFF> <00112233445566778899AABBCCDDEEFF>]";
        write!(out, "{xref}trailer\n<</Size {size} /Root 1 0 R {id} {}>>\nstartxref\n{start}\n%%EOF\n", self.trailer)
            .unwrap();
        out.into_bytes()
    }
}

fn stream(entries: &str, data: &str) -> String {
    format!("<<{entries} /Length {}>>\nstream\n{data}\nendstream", data.len())
}

/// The name of a file, what is expected of it (a part of the only message, or
/// nothing), and the file.
type Case = (&'static str, &'static str, Sample);

fn structure_cases() -> Vec<Case> {
    const ROW: &str = "/A <</O /Table /Scope /Row>>";
    const COLUMN: &str = "/A <</O /Table /Scope /Column>>";
    let table = |rows: &str| {
        let rows = rows.replace("{R}", &format!("{{{ROW}}}")).replace("{C}", &format!("{{{COLUMN}}}"));
        sample(&format!("Document(Table({rows}))"))
    };
    vec![
        ("plain", "", sample("Document(P(*))")),
        ("no-tree", "no structure tree", sample("")),
        ("sect-root", "", sample("Sect(P(*)) Sect(P(*))")),
        ("roles", "", sample("Document(Para(*))").with(|s| s.root = "/RoleMap <</Para /Text /Text /P>>".into())),
        ("no-role", "neither standard nor", sample("Document(Para(*))")),
        ("new-type", "neither standard nor", sample("Document(Strong(*))")),
        (
            "circle",
            "in a circle",
            sample("Document(Para(*))").with(|s| s.root = "/RoleMap <</Para /X /X /Para>>".into()),
        ),
        (
            "remapped",
            "shall not be in the role map",
            sample("Document(P(*))").with(|s| s.root = "/RoleMap <</P /Span>>".into()),
        ),
        ("unused-remap", "", sample("Document(P(*))").with(|s| s.root = "/RoleMap <</H1 /Span>>".into())),
        ("same-role", "in a circle", sample("Document(P(*))").with(|s| s.root = "/RoleMap <</P /P>>".into())),
        ("no-parent", "shall refer to its parent", sample("Document(P{/P null}(*))")),
        // Tables.
        ("table", "", table("TR(TH{C}(*) TH{C}(*)) TR(TD(*) TD(*))")),
        ("table-parts", "", table("Caption(*) THead(TR(TH{C}(*))) TBody(TR(TD(*))) TBody(TR(TD(*))) TFoot(TR(TD(*)))")),
        ("table-caption-last", "", table("TR(TH{C}(*)) TR(TD(*)) Caption(*)")),
        ("table-caption-between", "first or last", table("TR(TH{C}(*)) Caption(*) TR(TD(*))")),
        ("table-captions", "at most one Caption", table("Caption(*) TR(TH{C}(*)) TR(TD(*)) Caption(*)")),
        ("table-p", "shall not contain P", table("P(*) TR(TH{C}(*)) TR(TD(*))")),
        ("table-unknown", "neither standard nor", table("X(*) TR(TH{C}(*)) TR(TD(*))")),
        ("table-div", "", table("Div(TR(TH{C}(*)) TR(TD(*)))")),
        ("table-nonstruct", "", table("NonStruct(TR(TH{C}(*)) TR(TD(*)))")),
        ("tr-p", "shall not contain P", table("TR(TH{C}(*) P(*))")),
        ("tr-nonstruct", "", table("TR(NonStruct(TH{C}(*))) TR(TD(*))")),
        ("thead-p", "shall not contain P", table("THead(TR(TH{C}(*)) P(*)) TBody(TR(TD(*)))")),
        ("two-theads", "at most one THead", table("THead(TR(TH{C}(*))) THead(TR(TH{C}(*))) TBody(TR(TD(*)))")),
        ("two-tfoots", "at most one TFoot", table("TFoot(TR(TH{C}(*))) TFoot(TR(TH{C}(*))) TBody(TR(TD(*)))")),
        ("thead-only", "shall have TBody", table("THead(TR(TH{C}(*))) TR(TD(*))")),
        ("tfoot-only", "shall have TBody", table("TFoot(TR(TH{C}(*))) TR(TD(*))")),
        ("tr-alone", "shall not be in Document", sample("Document(TR(TD(*)))")),
        ("tr-in-root", "shall not be in the structure tree root", sample("TR(TD(*))")),
        ("td-alone", "shall not be in Document", sample("Document(TD(*))")),
        ("th-alone", "shall not be in Document", sample("Document(TH(*))")),
        ("tbody-alone", "shall not be in Document", sample("Document(TBody(TR(TD(*))))")),
        ("no-header", "", table("TR(TD(*) TD(*)) TR(TD(*) TD(*))")),
        ("no-scope", "Scope", table("TR(TH(*) TH(*)) TR(TD(*) TD(*))")),
        ("no-scope-row", "Scope", table("TR(TH(*) TD(*)) TR(TH(*) TD(*))")),
        ("scope-elsewhere", "", table("TR(TH{C}(*) TD(*)) TR(TD(*) TD(*))")),
        ("scope-of-some", "Scope", table("TR(TH{C}(*) TH(*)) TR(TD(*) TD(*))")),
        ("scope-wrong", "", table("TR(TH{R}(*) TH{R}(*)) TR(TD(*) TD(*))")),
        ("scope-below", "", table("TR(TD(*) TD(*)) TR(TH{C}(*) TH{C}(*))")),
        ("scope-right", "", table("TR(TD(*) TH{R}(*)) TR(TD(*) TH{R}(*))")),
        ("scope-after", "Scope", table("TR(TD(*)) TR(TH(*))")),
        ("only-headers", "", table("TR(TH(*) TH(*))")),
        ("scope-spanned", "", table("TR(TH{/A <</O /Table /Scope /Column /ColSpan 2>>}(*)) TR(TD(*) TD(*))")),
        (
            "headers",
            "",
            table("TR(TH{/ID (a)}(*)) TR(TD{/A <</O /Table /Headers [(a)]>>}(*))")
                .with(|s| s.root = "/IDTree <</Names [(a) 103 0 R]>>".into()),
        ),
        (
            "headers-unknown",
            "Headers",
            table("TR(TH{/ID (a)}(*)) TR(TD{/A <</O /Table /Headers [(b)]>>}(*))")
                .with(|s| s.root = "/IDTree <</Names [(a) 103 0 R]>>".into()),
        ),
        (
            "headers-empty",
            "Scope",
            table("TR(TH{/ID (a)}(*)) TR(TD{/A <</O /Table /Headers []>>}(*))")
                .with(|s| s.root = "/IDTree <</Names [(a) 103 0 R]>>".into()),
        ),
        (
            "headers-some",
            "Scope",
            table("TR(TH{/ID (a)}(*) TH(*)) TR(TD{/A <</O /Table /Headers [(a)]>>}(*) TD(*))")
                .with(|s| s.root = "/IDTree <</Names [(a) 103 0 R]>>".into()),
        ),
        ("short-row", "not regular", table("TR(TH{C}(*) TH{C}(*)) TR(TD(*))")),
        ("long-row", "not regular", table("TR(TH{C}(*)) TR(TD(*) TD(*))")),
        (
            "spans",
            "",
            table("TR(TH{/A <</O /Table /Scope /Column /RowSpan 2>>}(*) TH{C}(*)) TR(TD(*)) TR(TD(*) TD(*))"),
        ),
        ("span-too-long", "not regular", table("TR(TH{C}(*) TH{C}(*)) TR(TD{/A <</O /Table /RowSpan 2>>}(*) TD(*))")),
        (
            "span-over-parts",
            "",
            table(
                "THead(TR(TH{/A <</O /Table /Scope /Column /RowSpan 2>>}(*) TH{C}(*))) TBody(TR(TD(*)) TR(TD(*) TD(*)))",
            ),
        ),
        (
            "overlap",
            "not regular",
            table(
                "TR(TH{C}(*) TH{/A <</O /Table /Scope /Column /RowSpan 2>>}(*)) TR(TD{/A <</O /Table /ColSpan 2>>}(*))",
            ),
        ),
        ("empty-table", "", table("")),
        // Lists and tables of contents.
        ("list", "", sample("Document(L(Caption(*) LI(Lbl(*) LBody(*)) LI(LBody(*)) L(LI(LBody(*)))))")),
        ("list-p", "shall not contain P", sample("Document(L(P(*)))")),
        ("list-caption", "its first element", sample("Document(L(LI(LBody(*)) Caption(*)))")),
        ("li-p", "shall not contain P", sample("Document(L(LI(P(*))))")),
        ("li-content", "", sample("Document(L(LI(*)))")),
        ("li-alone", "shall not be in Document", sample("Document(LI(LBody(*)))")),
        ("lbody-alone", "shall not be in Document", sample("Document(LBody(*))")),
        ("lbl-alone", "", sample("Document(Lbl(*))")),
        ("toc", "", sample("Document(TOC(Caption(*) TOCI(*) TOC(TOCI(*))))")),
        ("toc-p", "shall not contain P", sample("Document(TOC(P(*)))")),
        ("toc-caption", "its first element", sample("Document(TOC(TOCI(*) Caption(*)))")),
        ("toci-alone", "shall not be in Document", sample("Document(TOCI(*))")),
        // Headings.
        ("headings", "", sample("Document(H1(*) H2(*) H3(*) H2(*) H1(*) H1(*))")),
        ("heading-first", "first heading shall have level 1", sample("Document(H2(*))")),
        ("heading-gap", "left out after a heading of level 1", sample("Document(H1(*) H3(*))")),
        (
            "heading-role",
            "left out",
            sample("Document(H1(*) Deep(*))").with(|s| s.root = "/RoleMap <</Deep /H3>>".into()),
        ),
        ("heading-seven", "neither standard nor", sample("Document(H1(*) H7(*))")),
        ("h", "", sample("Document(H(*) Sect(H(*) P(*)) Sect(H(*)))")),
        ("h-twice", "several H elements", sample("Document(H(*) H(*))")),
        ("h-and-h1", "both H and", sample("Document(H(*) Sect(H1(*)))")),
        // Descriptions and notes.
        ("figure", "Alt or ActualText", sample("Document(Figure(*))")),
        ("figure-alt", "", sample("Document(Figure{/Alt (x)}(*))")),
        ("figure-empty-alt", "Alt or ActualText", sample("Document(Figure{/Alt ()}(*))")),
        ("figure-actual-text", "", sample("Document(Figure{/ActualText (x)}(*))")),
        ("figure-empty-text", "", sample("Document(Figure{/ActualText ()}(*))")),
        ("formula", "Alt or ActualText", sample("Document(Formula(*))")),
        ("formula-alt", "", sample("Document(Formula{/Alt (x)}(*))")),
        ("note", "shall have an ID", sample("Document(Note(*))")),
        ("note-empty-id", "shall have an ID", sample("Document(Note{/ID ()}(*))")),
        (
            "notes",
            "",
            sample("Document(Note{/ID (a)}(*) Note{/ID (b)}(*))")
                .with(|s| s.root = "/IDTree <</Names [(a) 101 0 R (b) 102 0 R]>>".into()),
        ),
        (
            "notes-same-id",
            "that of another note",
            sample("Document(Note{/ID (a)}(*) Note{/ID (a)}(*))")
                .with(|s| s.root = "/IDTree <</Names [(a) 101 0 R]>>".into()),
        ),
        ("form-role", "", sample("Document(Form{/A <</O /PrintField /Role /tv>>}(*))")),
        ("form-content", "only child", sample("Document(Form(*))")),
    ]
}

fn document_cases() -> Vec<Case> {
    let plain = || sample("Document(P(*))");
    let metadata = |from: &str, to: &str| {
        assert!(METADATA.contains(from));
        let text = METADATA.replace(from, to);
        plain().with(|s| s.metadata = text)
    };
    let catalog = |text: &str| plain().with(|s| s.catalog = text.into());
    let layers = |text: &str| {
        plain().with(|s| {
            s.catalog += &format!("/OCProperties <</OCGs [8 0 R] {text}>>");
            s.objects = vec!["<</Type /OCG /Name (Layer)>>".into()];
        })
    };
    let file = |text: &str| {
        plain().with(|s| {
            s.catalog += "/Names <</EmbeddedFiles <</Names [(a) 8 0 R]>>>>";
            s.objects =
                vec![format!("<</Type /Filespec {text} /EF <</F 9 0 R>>>>"), stream("/Type /EmbeddedFile", "x")];
        })
    };
    let xfa = |text: &str| {
        let data = format!(
            "<xdp:xdp xmlns:xdp='http://ns.adobe.com/xdp/'><config xmlns='http://www.xfa.org/schema/xci/1.0/'><acrobat><acrobat7><dynamicRender>{text}</dynamicRender></acrobat7></acrobat></config></xdp:xdp>"
        );
        plain().with(|s| {
            s.catalog += "/AcroForm <</Fields [] /XFA 8 0 R>>";
            s.objects = vec![stream("", &data)];
        })
    };
    vec![
        ("version-2", "this file has 2.0", plain().with(|s| s.header = "%PDF-2.0")),
        ("version-1.4", "", plain().with(|s| s.header = "%PDF-1.4")),
        ("part-2", "pdfuaid:part is \"2\"", metadata("part>1<", "part>2<")),
        ("no-part", "shall contain pdfuaid:part", metadata("<pdfuaid:part>1</pdfuaid:part>", "")),
        ("other-prefix", "the prefix", metadata("pdfuaid", "ua")),
        (
            "no-title",
            "shall have a title",
            metadata("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Title</rdf:li></rdf:Alt></dc:title>", ""),
        ),
        ("not-marked", "Marked true", catalog("/Lang (en) /ViewerPreferences <</DisplayDocTitle true>>")),
        (
            "suspects",
            "Suspects",
            catalog(
                "/Lang (en) /MarkInfo <</Marked true /Suspects true>> /ViewerPreferences <</DisplayDocTitle true>>",
            ),
        ),
        ("no-display-title", "DisplayDocTitle", catalog("/Lang (en) /MarkInfo <</Marked true>>")),
        ("no-lang", "language of the metadata", catalog(VIEW)),
        ("bad-lang", "no language identifier", catalog(&format!("{VIEW} /Lang (en_GB)"))),
        ("empty-lang", "no language identifier", catalog(&format!("{VIEW} /Lang ()"))),
        ("long-lang", "", catalog(&format!("{VIEW} /Lang (de-Latn-DE-1996)"))),
        ("element-lang", "no language identifier", sample("Document(P{/Lang (en_GB)}(*))")),
        ("layers", "", layers("/D <</Name (a)>>")),
        ("layers-no-name", "shall have a Name", layers("/D <<>>")),
        ("layers-empty-name", "shall have a Name", layers("/D <</Name ()>>")),
        ("layers-other-no-name", "shall have a Name", layers("/D <</Name (a)>> /Configs [<<>>]")),
        ("layers-as", "(AS)", layers("/D <</Name (a) /AS []>>")),
        ("file", "", file("/F (a) /UF (a)")),
        ("file-no-uf", "F and UF", file("/F (a)")),
        ("file-no-f", "F and UF", file("/UF (a)")),
        ("file-empty-uf", "F and UF", file("/F (a) /UF ()")),
        ("xfa", "", xfa("forbidden")),
        ("xfa-dynamic", "dynamic XFA", xfa("required")),
    ]
}

/// Files without `Lang` in the catalog, and a title without language.
fn language_cases() -> Vec<Case> {
    let metadata = METADATA.replace("<rdf:li xml:lang=\"x-default\">", "<rdf:li xml:lang=\"en\">");
    let unknown = |tree: &str| {
        sample(tree).with(|s| {
            s.catalog = VIEW.into();
            s.metadata.clone_from(&metadata);
        })
    };
    let marked =
        |content: &str| unknown("Document(P(*))").with(|s| s.content = format!("/P <</MCID 0>> BDC {content} EMC"));
    vec![
        ("lang-nothing", "", unknown("Document(P(*))")),
        ("lang-alt", "language of Alt", unknown("Document(P{/Alt (x)}(*))")),
        ("lang-alt-own", "", unknown("Document(P{/Alt (x) /Lang (en)}(*))")),
        ("lang-alt-parent", "", unknown("Document{/Lang (en)}(Sect(P{/Alt (x)}(*)))")),
        ("lang-e", "language of E", unknown("Document(P{/E (x)}(*))")),
        ("lang-actual", "language of ActualText", unknown("Document(P{/ActualText (x)}(*))")),
        (
            "lang-outline",
            "language of the outline",
            unknown("Document(P(*))").with(|s| {
                s.catalog += "/Outlines 8 0 R";
                s.objects = vec![
                    "<</First 9 0 R /Last 9 0 R /Count 1>>".into(),
                    "<</Title (a) /Parent 8 0 R /Dest [3 0 R /Fit]>>".into(),
                ];
            }),
        ),
        ("lang-span", "language of a replacement", marked("/Span <</ActualText (x)>> BDC 1 1 1 1 re f EMC")),
        ("lang-span-own", "", marked("/Span <</ActualText (x) /Lang (en)>> BDC 1 1 1 1 re f EMC")),
        ("lang-span-around", "", marked("/Span <</Lang (en)>> BDC /Span <</Alt (x)>> BDC 1 1 1 1 re f EMC EMC")),
        (
            "lang-span-bad",
            "no language identifier",
            marked("/Span <</ActualText (x) /Lang (en_GB)>> BDC 1 1 1 1 re f EMC"),
        ),
        (
            "lang-contents",
            "language of Contents",
            unknown("Document(P(*) Annot(@8))").with(|s| {
                s.page = "/Tabs /S /Annots [8 0 R]".into();
                s.objects = vec![annotation("/Text", "/Contents (x)")];
            }),
        ),
        (
            "lang-field",
            "language of the name of the field",
            unknown("Document(P(*) Form(@8))").with(|s| {
                s.catalog += "/AcroForm <</Fields [8 0 R]>>";
                s.page = "/Tabs /S /Annots [8 0 R]".into();
                s.objects = vec![annotation("/Widget", "/FT /Tx /T (a) /TU (b)"), form("", "")];
            }),
        ),
    ]
}

fn form(entries: &str, content: &str) -> String {
    stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {entries}"), content)
}

/// Annotation 8, whose appearance is object 9 if `entries` does not say else.
fn annotation(subtype: &str, entries: &str) -> String {
    let rect = if entries.contains("/Rect") { "" } else { "/Rect [10 10 50 50]" };
    format!("<</Type /Annot /Subtype {subtype} {rect} /StructParent 8 {entries}>>")
}

fn content_cases() -> Vec<Case> {
    let content = |text: &str| sample("Document(P(*))").with(|s| s.content = text.into());
    let with_form = |tree: &str, text: &str, entries: &str, inner: &str| {
        sample(tree).with(|s| {
            s.content = text.into();
            s.page = "/Resources <</XObject <</F 8 0 R>>>>".into();
            s.objects = vec![form(entries, inner)];
        })
    };
    vec![
        ("content-unmarked", "neither tagged nor", content("1 1 1 1 re f")),
        ("content-artifact", "", content("/Artifact BMC 1 1 1 1 re f EMC")),
        ("content-nothing", "", content("1 1 1 1 re n 1 0 0 rg")),
        ("content-clip", "", content("1 1 1 1 re W n")),
        ("content-other-mark", "neither tagged nor", content("/P BMC 1 1 1 1 re f EMC")),
        ("content-unknown-item", "neither tagged nor", content("/P <</MCID 7>> BDC 1 1 1 1 re f EMC")),
        (
            "content-artifact-inside",
            "artifacts are within",
            content("/P <</MCID 0>> BDC /Artifact BMC 1 1 1 1 re f EMC EMC"),
        ),
        (
            "content-inside-artifact",
            "within artifacts",
            content("/Artifact BMC /P <</MCID 0>> BDC 1 1 1 1 re f EMC EMC"),
        ),
        ("content-inline-image", "neither tagged nor", content("BI /W 1 /H 1 /BPC 1 /IM true ID \u{1} EI")),
        ("form-unmarked", "neither tagged nor", with_form("Document(P(*))", "/F Do", "", "1 1 1 1 re f")),
        ("form-artifact", "", with_form("Document(P(*))", "/Artifact BMC /F Do EMC", "", "1 1 1 1 re f")),
        ("form-tagged", "", with_form("Document(P(*))", "/P <</MCID 0>> BDC /F Do EMC", "", "1 1 1 1 re f")),
        ("form-marks-artifact", "", with_form("Document(P(*))", "/F Do", "", "/Artifact BMC 1 1 1 1 re f EMC")),
        ("form-empty", "", with_form("Document(P(*))", "/F Do", "", "")),
        (
            "form-reference",
            "reference XObject",
            with_form("Document(P(*))", "/Artifact BMC /F Do EMC", "/Ref <</F (a.pdf) /Page 0>>", "1 1 1 1 re f"),
        ),
        (
            "appearance-unmarked",
            "",
            sample("Document(P(*) Annot(@8))").with(|s| {
                s.page = "/Tabs /S /Annots [8 0 R]".into();
                s.objects = vec![annotation("/Stamp", "/Contents (x) /AP <</N 9 0 R>>"), form("", "1 1 1 1 re f")];
            }),
        ),
    ]
}

fn annotation_cases() -> Vec<Case> {
    let annotated = |tree: &str, subtype: &str, entries: &str| {
        sample(&format!("Document(P(*) {tree})")).with(|s| {
            s.page = "/Tabs /S /Annots [8 0 R]".into();
            s.objects = vec![annotation(subtype, entries)];
        })
    };
    let field = |tree: &str, entries: &str| {
        annotated(tree, "/Widget", &format!("/FT /Tx /T (a) {entries}"))
            .with(|s| s.catalog += "/AcroForm <</Fields [8 0 R]>>")
    };
    let clip = |entries: &str| {
        annotated("Annot(@8)", "/Screen", "/Contents (x) /A 9 0 R").with(|s| {
            let clip = format!("<</Type /MediaClip /S /MCD /D 10 0 R {entries}>>");
            s.objects.push("<</S /Rendition /OP 0 /AN 8 0 R /R 11 0 R>>".into());
            s.objects.push("<</Type /Filespec /F (a.mp4)>>".into());
            s.objects.push(format!("<</Type /Rendition /S /MR /C {clip}>>"));
        })
    };
    vec![
        ("annot", "", annotated("Annot(@8)", "/Text", "/Contents (x)")),
        ("annot-alt", "", annotated("Annot{/Alt (x)}(@8)", "/Text", "")),
        ("annot-p", "in an Annot element", annotated("P(@8)", "/Text", "/Contents (x)")),
        ("annot-untagged", "in an Annot element", annotated("", "/Text", "/Contents (x)")),
        ("annot-no-contents", "shall have Contents", annotated("Annot(@8)", "/Text", "")),
        ("annot-empty-contents", "shall have Contents", annotated("Annot(@8)", "/Text", "/Contents ()")),
        ("annot-hidden", "", annotated("", "/Text", "/F 2")),
        ("annot-no-view", "in an Annot element", annotated("", "/Text", "/F 32 /Contents (x)")),
        ("annot-outside", "", annotated("", "/Text", "/Rect [300 300 310 310]")),
        ("annot-edge", "", annotated("", "/Text", "/Rect [200 10 210 20]")),
        ("annot-partly", "in an Annot element", annotated("", "/Text", "/Contents (x) /Rect [190 10 210 20]")),
        ("popup", "in an Annot element", annotated("", "/Popup", "/Contents (x)")),
        (
            "no-tabs",
            "Tabs S",
            annotated("Annot(@8)", "/Text", "/Contents (x)").with(|s| s.page = "/Annots [8 0 R]".into()),
        ),
        (
            "tabs-r",
            "Tabs S",
            annotated("Annot(@8)", "/Text", "/Contents (x)").with(|s| s.page = "/Tabs /R /Annots [8 0 R]".into()),
        ),
        ("tabs-empty", "", sample("Document(P(*))").with(|s| s.page = "/Annots []".into())),
        ("link", "", annotated("Link(@8)", "/Link", "/Contents (x)")),
        ("link-reference", "in a Link element", annotated("Reference(@8)", "/Link", "/Contents (x)")),
        ("link-no-contents", "description in Contents", annotated("Link{/Alt (x)}(@8)", "/Link", "")),
        ("link-untagged", "in a Link element", annotated("", "/Link", "/Contents (x)")),
        ("trap", "no trap networks", annotated("Annot(@8)", "/TrapNet", "/Contents (x)")),
        ("mark", "", annotated("", "/PrinterMark", "/Contents (x)")),
        ("mark-tagged", "shall not be in the structure", annotated("Annot(@8)", "/PrinterMark", "/Contents (x)")),
        ("field", "", field("Form(@8)", "/TU (b)")),
        ("field-alt", "", field("Form{/Alt (b)}(@8)", "")),
        ("field-no-tu", "name for users", field("Form(@8)", "")),
        ("field-p", "in a Form element", field("P(@8)", "/TU (b)")),
        ("field-with-label", "only child", field("Form(Lbl(*) @8)", "/TU (b)")),
        ("field-with-role", "", field("Form{/A <</O /PrintField /Role /tv>>}(Lbl(*) @8)", "/TU (b)")),
        ("field-hidden", "", field("", "/F 2")),
        ("clip", "", clip("/CT (video/mp4) /Alt [(en) (x)]")),
        ("clip-no-type", "type of its data", clip("/Alt [(en) (x)]")),
        ("clip-no-alt", "shall have descriptions", clip("/CT (video/mp4)")),
        ("clip-odd-alt", "shall have descriptions", clip("/CT (video/mp4) /Alt [(en)]")),
    ]
}

#[test]
fn every_rule() {
    let folder = std::env::var_os("PDFUA_CASES");
    let cases = [structure_cases(), document_cases(), language_cases(), content_cases(), annotation_cases()];
    let mut wrong = String::new();
    for (name, expected, sample) in cases.into_iter().flatten() {
        let bytes = sample.write();
        if let Some(folder) = &folder {
            std::fs::write(std::path::Path::new(folder).join(format!("{name}-ua1.pdf")), &bytes).unwrap();
        }
        let messages: Vec<String> =
            Document::open(&bytes).unwrap().check_pdfua1().iter().map(ToString::to_string).collect();
        let is_right = match expected {
            "" => messages.is_empty(),
            _ => !messages.is_empty() && messages.iter().any(|m| m.contains(expected)),
        };
        if !is_right {
            writeln!(wrong, "{name}: {expected:?}, but {messages:#?}").unwrap();
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}
