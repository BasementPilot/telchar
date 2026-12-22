//! Files with single damaged values, of which everything else can be read.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use telchar_document::{
    Document, DocumentAssembly, NameTree, OptimizeOptions, PageSelection, PdfaLevel, PdfaOptions, StructureKid,
    WtpdfLevel,
};
use telchar_syntax::{Object, ObjectId};

fn pdf(catalog: &str, page: &str, more: &[String], trailer: &str) -> Vec<u8> {
    let mut objects = vec![
        format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
        format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 300]{page}>>"),
    ];
    objects.extend_from_slice(more);
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
    }
    let (start, size) = (out.len(), objects.len() + 1);
    out.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").bytes());
    offsets.iter().for_each(|offset| out.extend(format!("{offset:010} 00000 n \n").bytes()));
    out.extend(format!("trailer\n<</Size {size}/Root 1 0 R{trailer}>>\nstartxref\n{start}\n%%EOF\n").bytes());
    out
}

fn checked(doc: &Document<'_>, clause: &str, part: &str) -> bool {
    doc.check().iter().any(|d| d.clause == clause && d.message.contains(part))
}

#[test]
fn text_strings_with_undefined_bytes() {
    // 0x7F has no character in PDFDocEncoding.
    let bytes = pdf(
        "/Outlines 5 0 R",
        "/Annots[<</Type/Annot/Subtype/Text/Rect[0 0 9 9]/Contents(no\\177te)>>]",
        &[
            "<</Title(a\\177b)/Author(c)>>".into(),
            "<</First 6 0 R/Last 6 0 R/Count 1>>".into(),
            "<</Title(d\\177)/Parent 5 0 R>>".into(),
        ],
        "/Info 4 0 R",
    );
    let doc = Document::open(&bytes).unwrap();
    let info = doc.info().unwrap();
    assert!(info.contains(&("Title".into(), "a\u{FFFD}b".into())) && info.contains(&("Author".into(), "c".into())));
    assert_eq!(doc.outline().unwrap()[0].title, "d\u{FFFD}");
    assert_eq!(doc.annotations(&doc.pages().unwrap()[0]).unwrap()[0].contents.as_deref(), Some("no\u{FFFD}te"));
    for place in ["/Title of object 4 0 R", "/Title of object 6 0 R", "/Contents of object 3 0 R"] {
        assert!(checked(&doc, "7.9.2.2", place), "{place}: {:?}", doc.check());
    }
}

#[test]
fn structure_elements_with_two_parents() {
    let bytes = pdf(
        "/StructTreeRoot 4 0 R/MarkInfo<</Marked true>>",
        "",
        &[
            "<</Type/StructTreeRoot/K[5 0 R 6 0 R 3 0 R/X]>>".into(),
            "<</S/Sect/P 4 0 R/K[7 0 R]>>".into(),
            "<</S/Sect/P 4 0 R/K[7 0 R 8 0 R]>>".into(),
            "<</S/P/P 5 0 R/T(one)>>".into(),
            "<</S/P/P 6 0 R/T(two)>>".into(),
        ],
        "",
    );
    let doc = Document::open(&bytes).unwrap();
    let tree = doc.structure().unwrap().unwrap();
    let titles: Vec<_> = tree.elements.iter().filter_map(|e| e.title.as_deref()).collect();
    assert_eq!(titles, ["one", "two"]);
    // Every child exists, and knows its parent.
    for (index, element) in tree.elements.iter().enumerate() {
        for kid in &element.kids {
            let StructureKid::Element(kid) = *kid else { continue };
            assert_eq!(tree.elements[kid].parent, Some(index));
        }
    }
    assert!(tree.roots.iter().all(|&root| tree.elements[root].parent.is_none()));
    assert!(checked(&doc, "14.7.2", "7 0 R occurs more than once"), "{:?}", doc.check());
}

#[test]
fn name_trees_in_a_wrong_order() {
    let names = |tree: &str| {
        let dest = "[3 0 R/Fit]";
        pdf(&format!("/Names<</Dests {}>>", tree.replace('@', dest)), "", &["<<>>".into()], "")
    };
    for (tree, keys) in [
        ("<</Names[(b)@(a)@]>>", vec!["b", "a"]),
        ("<</Names[(a)@(a)@]>>", vec!["a", "a"]),
        ("<<>>", vec![]),
        ("<</Kids[4 0 R]>>", vec![]),
    ] {
        let bytes = names(tree);
        let doc = Document::open(&bytes).unwrap();
        let found = doc.name_tree(NameTree::Destinations).unwrap();
        assert_eq!(found.iter().map(|(k, _)| str::from_utf8(k).unwrap()).collect::<Vec<_>>(), keys, "{tree}");
        assert_eq!(doc.named_destinations().unwrap().len(), keys.len());
        assert!(doc.check().iter().any(|d| d.clause == "7.9.6"), "{tree}: {:?}", doc.check());
    }
    let bytes = names("<</Names[(a)@(b)@]>>");
    assert!(!Document::open(&bytes).unwrap().check().iter().any(|d| d.clause == "7.9.6"));
}

/// Numbers mean the same in any order, if none is repeated.
#[test]
fn number_trees_in_a_wrong_order() {
    let labels = |tree: &str| pdf(&format!("/PageLabels {tree}"), "", &[], "");
    let bytes = labels("<</Nums[0<</S/r>>]>>");
    assert!(!Document::open(&bytes).unwrap().check().iter().any(|d| d.clause == "7.9.7"));
    let bytes = labels("<</Nums[5<</S/D>>0<</S/r>>]>>");
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.page_labels().unwrap().unwrap(), ["i"]);
    assert!(doc.check().iter().any(|d| d.message.contains("sorted")), "{:?}", doc.check());
    let bytes = labels("<</Nums[0<</S/D>>0<</S/r>>]>>");
    assert!(Document::open(&bytes).unwrap().page_labels().is_err());
    let bytes = labels("<</Nums[0<</S/r>>0<</S/r>>]>>");
    assert_eq!(Document::open(&bytes).unwrap().page_labels().unwrap().unwrap(), ["i"]);

    // The structure of content items, of a page whose number is not first.
    let bytes = pdf(
        "/StructTreeRoot 4 0 R/MarkInfo<</Marked true>>",
        "/StructParents 7/Contents 6 0 R/Resources<<>>",
        &[
            "<</Type/StructTreeRoot/K[5 0 R]/ParentTree<</Nums[9[]7[5 0 R]]>>>>".into(),
            "<</S/P/P 4 0 R/Pg 3 0 R/K 0/ActualText(text)>>".into(),
            "<</Length 29>>stream\n/P <</MCID 0>> BDC\n(x) Tj EMC\nendstream".into(),
        ],
        "",
    );
    let doc = Document::open(&bytes).unwrap();
    let tree = doc.structure().unwrap().unwrap();
    assert_eq!(tree.elements[0].actual_text.as_deref(), Some("text"));
    assert!(doc.check().iter().any(|d| d.message.contains("sorted")), "{:?}", doc.check());
    assert!(!doc.check().iter().any(|d| d.clause == "14.7.5.4"), "{:?}", doc.check());
}

#[test]
fn pages_without_resources() {
    let doc = pdf("", "", &[], "");
    let doc = Document::open(&doc).unwrap();
    assert!(doc.pages().unwrap()[0].resources.is_empty());
    assert!(checked(&doc, "7.7.3.3", "has no Resources"));
    let empty = pdf("", "/Resources<<>>", &[], "");
    assert!(!checked(&Document::open(&empty).unwrap(), "7.7.3.3", "has no Resources"));
}

#[test]
fn filters_that_are_other_objects() {
    let content = "<</Length 42/Filter 5 0 R>>stream\n\
                   4254202F46203132205466202861292054204554 >\nendstream";
    let bytes = pdf("", "/Contents 4 0 R", &[content.into(), "[6 0 R]".into(), "/ASCIIHexDecode".into()], "");
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.page_content(&doc.pages().unwrap()[0]).unwrap(), b"BT /F 12 Tf (a) T ET");
}

#[test]
fn text_of_damaged_content() {
    let content = "<</Length 44/Filter/ASCIIHexDecode>>stream\n\
                   4254202F462031322054662028486929 20546A 20ZZ\nendstream";
    let page = "/Contents 4 0 R/Resources<</Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>";
    let bytes = pdf("", page, &[content.into()], "");
    let doc = Document::open(&bytes).unwrap();
    let pages = doc.pages().unwrap();
    assert!(doc.page_content(&pages[0]).is_err());
    let text = doc.page_text(&pages[0]).unwrap();
    assert_eq!(text.text().trim(), "Hi");
    assert!(text.faults.iter().any(|f| f.contains("invalid byte")), "{:?}", text.faults);
    let (data, errors) = doc.damaged_page_content(&pages[0]).unwrap();
    assert!(data.starts_with(b"BT /F 12 Tf (Hi) Tj ") && errors.len() == 1);
}

fn stream(entries: &str, data: &str) -> String {
    format!("<<{entries}/Length {}>>stream\n{data}\nendstream", data.len())
}

/// Objects of which each names the next one twice, so that there are 2^29 ways
/// to the last. The first one has the number `first`.
fn doubled(first: usize, make: impl Fn(&str) -> String, last: &str) -> Vec<String> {
    let next = |i| make(&format!("{0} 0 R {0} 0 R", first + i + 1));
    (0..29).map(next).chain([last.to_owned()]).collect()
}

/// The checks and conversions end, whatever they find.
fn all_end(bytes: &[u8]) {
    let doc = Document::open(bytes).unwrap();
    let _ = doc.check();
    let _ = doc.check_wtpdf(WtpdfLevel::Accessibility);
    let _ = doc.check_pdfua();
    let _ = doc.check_pdfua1();
    let _ = doc.check_pdfx();
    for level in [PdfaLevel::A2b, PdfaLevel::A4f] {
        let _ = doc.check_pdfa(level);
        let _ = doc.convert_to_pdfa(level, &PdfaOptions::new());
    }
    let _ = doc.optimize(&OptimizeOptions::new());
    let mut assembly = DocumentAssembly::new();
    if assembly.append(&doc, &PageSelection::all()).is_ok() {
        let _ = assembly.finish();
    }
}

#[test]
fn actions_that_name_the_same_ones_again() {
    let dead = "/S/GoTo/D[99 0 R/Fit]";
    let actions = doubled(4, |next| format!("<<{dead}/Next[{next}]>>"), &format!("<<{dead}>>"));
    all_end(&pdf("/OpenAction 4 0 R", "", &actions, ""));
    let lists = doubled(4, |next| format!("[{next}]"), "<</S/URI/URI(a)>>");
    all_end(&pdf(
        "/OpenAction<</S/URI/URI(b)/Next 4 0 R>>",
        "/Annots[<</Subtype/Link/Rect[0 0 9 9]/A 4 0 R>>]",
        &lists,
        "",
    ));
    let scripts = doubled(4, |next| format!("<</S/JavaScript/JS(a)/Next[{next}]>>"), "<</S/JavaScript/JS(a)>>");
    all_end(&pdf("", "/AA<</O 4 0 R>>", &scripts, ""));
}

#[test]
fn lists_of_layers_that_name_the_same_ones_again() {
    let layers = |more: Vec<String>, properties: &str, content: &str| {
        let mut objects = vec!["<</Type/OCG/Name(a)>>".to_owned(), stream("", content)];
        objects.extend(more);
        let page = "/Contents 5 0 R/Resources<</Properties<</M 6 0 R>>>>";
        pdf(&format!("/OCProperties<</OCGs[4 0 R]/D<</Name(x){properties}>>>>"), page, &objects, "")
    };
    all_end(&layers(doubled(6, |next| format!("[{next}]"), "[4 0 R]"), "/Order 6 0 R", ""));

    let mut condition = vec!["<</Type/OCMD/VE 7 0 R>>".to_owned()];
    condition.extend(doubled(7, |next| format!("[/And {next}]"), "[/Not 4 0 R]"));
    let bytes = layers(condition, "", "/OC/M BDC 0 0 1 1 re f EMC");
    all_end(&bytes);
    let doc = Document::open(&bytes).unwrap();
    let content = Object::Reference(ObjectId::new(6, 0).unwrap());
    assert!(!doc.layers().unwrap().unwrap().is_visible(&doc, &content).unwrap());
}

#[test]
fn numbers_at_the_limits() {
    let least = i64::MIN;
    let outline = [
        format!("<</First 5 0 R/Last 5 0 R/Count {least}>>"),
        format!("<</Title(a)/Parent 4 0 R/Count {least}/First 6 0 R/Last 6 0 R/Dest[3 0 R/Fit]>>"),
        "<</Title(b)/Parent 5 0 R/Dest[3 0 R/Fit]>>".into(),
    ];
    let bytes = pdf("/Outlines 4 0 R", "", &outline, "");
    assert!(Document::open(&bytes).unwrap().outline().is_err());
    all_end(&bytes);
}

#[test]
fn tables_with_enormous_spans() {
    let mut objects = vec![
        "<</Type/StructTreeRoot/K 5 0 R>>".to_owned(),
        "<</Type/StructElem/S/Table/P 4 0 R/K 6 0 R>>".into(),
        format!("<</Type/StructElem/S/TR/P 5 0 R/K[{}]>>", (7..3007).map(|n| format!("{n} 0 R ")).collect::<String>()),
    ];
    let cell = "<</Type/StructElem/S/TD/P 6 0 R/A<</O/Table/ColSpan 100000>>>>";
    objects.extend((0..3000).map(|_| cell.to_owned()));
    let bytes = pdf("/MarkInfo<</Marked true>>/StructTreeRoot 4 0 R", "", &objects, "");
    let found = Document::open(&bytes).unwrap().check_wtpdf(WtpdfLevel::Accessibility);
    assert!(found.iter().any(|d| d.message.contains("implausible")), "{:?}", &found[..found.len().min(9)]);
}

#[test]
fn files_in_files_that_are_embedded_often() {
    let xmp = "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
               <rdf:Description rdf:about='' xmlns:pdfaid='http://www.aiim.org/pdfa/ns/id/'><pdfaid:part>2</pdfaid:part>\
               <pdfaid:conformance>B</pdfaid:conformance></rdf:Description></rdf:RDF></x:xmpmeta>";
    let mut file = pdf("", "", &[], "");
    for _ in 0..5 {
        let data: String = file.iter().map(|b| format!("{b:02X}")).chain([">".into()]).collect();
        let mut objects =
            vec![stream("/Type/EmbeddedFile/Filter/ASCIIHexDecode", &data), stream("/Type/Metadata/Subtype/XML", xmp)];
        objects.extend((0..100).map(|_| "<</Type/Filespec/F(a)/UF(a)/EF<</F 4 0 R>>>>".to_owned()));
        file = pdf("/Metadata 5 0 R", "", &objects, "");
    }
    assert!(!Document::open(&file).unwrap().check_pdfa(PdfaLevel::A2b).is_empty());
}

#[test]
fn content_with_too_many_states() {
    // Each form chooses 60 patterns, modes or fonts for the next one.
    let choices: [fn(usize) -> String; 4] = [
        |i| format!("/Pattern cs /P{i} scn"),
        |i| format!("/Pattern CS /P{i} SCN"),
        |i| format!("{} Tr", i + 3),
        |i| format!("/F{i} 1 Tf"),
    ];
    let names = |letter: &str| (0..60).map(|i| format!("/{letter}{i}<</A {i}>>")).collect::<String>();
    let forms = "/X0 6 0 R/X1 7 0 R/X2 8 0 R/X3 9 0 R/X4 10 0 R";
    let mut objects =
        vec![format!("<</Pattern<<{}>>/Font<<{}>>/XObject<<{forms}>>>>", names("P"), names("F")), stream("", "/X0 Do")];
    let form = "/Type/XObject/Subtype/Form/BBox[0 0 1 1]/Resources 4 0 R";
    for (i, choice) in choices.iter().enumerate() {
        objects.push(stream(form, &(0..60).map(|n| format!("{} /X{} Do ", choice(n), i + 1)).collect::<String>()));
    }
    objects.push(stream(form, "0 0 1 1 re B"));
    let bytes = pdf("", "/Resources 4 0 R/Contents 5 0 R", &objects, "");
    let found = Document::open(&bytes).unwrap().check_pdfa(PdfaLevel::A4);
    // What is not examined is no secret.
    assert!(found.iter().any(|d| d.message.contains("too many different graphics states")), "{:?}", found.len());
}
