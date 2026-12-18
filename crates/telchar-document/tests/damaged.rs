//! Files with single damaged values, of which everything else can be read.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use telchar_document::{Document, NameTree, StructureKid};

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
