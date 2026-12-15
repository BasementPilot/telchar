//! Document parts (14.12), go-to-document-part actions (12.6.4.5) and
//! document requirements (12.11).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_document::{
    Action, AttachedFile, Document, DocumentBuilder, DocumentPart, Metadata, PageBuilder, PartValue, Rect,
    Relationship, Requirement, RequirementKind, Target,
};
use telchar_file::{FileWriter, TrailerInfo, Version};
use telchar_syntax::{Dictionary, Object, ObjectId, PdfDate, encode_text_string};

fn with_pages(count: usize) -> DocumentBuilder {
    let mut doc = DocumentBuilder::new();
    for _ in 0..count {
        doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    }
    doc
}

fn text(object: impl Into<Object>) -> String {
    let text = String::from_utf8(telchar_syntax::to_vec(&object.into()).unwrap()).unwrap();
    [" /", " (", " <", " ["].iter().fold(text, |text, pair| text.replace(pair, &pair[1..]))
}

/// Builds the parts and returns the error of adding them or of `finish`.
fn fails(pages: usize, build: impl Fn(&mut DocumentBuilder) -> telchar_syntax::Result<()>) -> String {
    let mut doc = with_pages(pages);
    match build(&mut doc) {
        Err(e) => e.to_string(),
        Ok(()) => doc.finish().unwrap_err().to_string(),
    }
}

#[test]
fn hierarchy() {
    let mut doc = with_pages(5);
    let root = doc.add_part(None, DocumentPart::group()).unwrap();
    // The parts of the groups are added alternately.
    let first = doc.add_part(Some(root), DocumentPart::group().with_entry("Recipient", "Jörg")).unwrap();
    let second = doc.add_part(Some(root), DocumentPart::group()).unwrap();
    doc.add_part(Some(first), DocumentPart::pages(0..1)).unwrap();
    doc.add_part(Some(second), DocumentPart::pages(3..5)).unwrap();
    doc.add_part(Some(first), DocumentPart::pages(1..3)).unwrap();
    doc.set_part_level_names(["Job", "Letter", "Section"]).set_record_level(1);
    let bytes = doc.finish().unwrap();

    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let tree = read.document_parts().unwrap().unwrap();
    assert_eq!(tree.level_names, ["Job", "Letter", "Section"]);
    assert_eq!(tree.record_level, Some(1));
    let parts: Vec<_> = tree.parts.iter().map(|p| (p.level, p.parent, p.is_group, p.pages.clone())).collect();
    let expected = [
        (0, None, true, 0..5),
        (1, Some(0), true, 0..3),
        (2, Some(1), false, 0..1),
        (2, Some(1), false, 1..3),
        (1, Some(0), true, 3..5),
        (2, Some(4), false, 3..5),
    ];
    assert_eq!(parts, expected);
    assert_eq!(tree.parts[1].metadata.get("Recipient"), Some(&encode_text_string("Jörg").into()));
    // Only ranges of more than one page have an end.
    assert!(!tree.parts[2].dict.contains_key("End") && tree.parts[3].dict.contains_key("End"));
    for (index, page) in read.pages().unwrap().iter().enumerate() {
        let owner = tree.parts.iter().find(|p| !p.is_group && p.pages.contains(&index)).unwrap();
        assert_eq!(page.dict.get_reference("DPart"), Some(owner.id));
    }
}

#[test]
fn a_single_part() {
    let mut doc = with_pages(2);
    doc.add_part(None, DocumentPart::pages(0..2)).unwrap();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    assert_eq!(read.document_parts().unwrap().unwrap().parts.len(), 1);

    let bytes = with_pages(1).finish().unwrap();
    assert_eq!(Document::open(&bytes).unwrap().document_parts().unwrap(), None);
}

#[test]
fn metadata_and_files() {
    let date = PdfDate::parse("D:20261215120000Z").unwrap();
    let mut doc = with_pages(1);
    let source = AttachedFile::embedded("letter.xml", "<letter/>")
        .with_media_type("text/xml")
        .with_modified(date)
        .with_relationship(Relationship::Source);
    let file = doc.add_file(&source).unwrap();
    let part = DocumentPart::pages(0..1)
        .with_entry("Text", "a")
        .with_entry("Date", date)
        .with_entry("Sheets", 3)
        .with_entry("Weight", 2.5)
        .with_entry("Duplex", true)
        .with_entry("List", PartValue::Array(vec!["x".into(), 1.into()]))
        .with_entry("cip4:Media", PartValue::Dictionary(vec![("Größe".into(), "A5".into())]))
        .with_metadata(Metadata { title: Some("Letter".into()), ..Metadata::default() })
        .with_file(file);
    doc.add_part(None, part).unwrap();
    let bytes = doc.finish().unwrap();

    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let part = read.document_parts().unwrap().unwrap().parts.remove(0);
    let written = text(part.metadata.clone());
    assert!(written.starts_with("<</Text(a)/Date(D:20261215120000Z)/Sheets 3/Weight 2.5/Duplex true"), "{written}");
    assert!(written.contains("/List[(x) 1]/cip4:Media<</Gr#C3#B6#C3#9Fe(A5)>>"), "{written}");
    let files = read.associated_files(&part.dict).unwrap();
    assert_eq!((files[0].name.as_str(), files[0].relationship.clone()), ("letter.xml", Relationship::Source));
    let stream = read.file().get(part.dict.get_reference("Metadata").unwrap()).unwrap().unwrap();
    assert!(stream.dictionary().unwrap().has_type("Metadata"));
}

#[test]
fn wrong_parts_are_refused() {
    let part = DocumentPart::pages;
    for (message, expected) in [
        (
            fails(1, |doc| {
                doc.add_part(None, part(0..1))?;
                doc.add_part(None, part(0..1)).map(drop)
            }),
            "only the first",
        ),
        (
            fails(2, |doc| {
                let root = doc.add_part(None, part(0..1))?;
                doc.add_part(Some(root), part(1..2)).map(drop)
            }),
            "not both",
        ),
        (
            fails(1, |doc| {
                let mut other = with_pages(0);
                other.reserve();
                let foreign = other.add_part(None, DocumentPart::group())?;
                doc.add_part(None, DocumentPart::group())?;
                doc.add_part(Some(foreign), part(0..1)).map(drop)
            }),
            "was not added",
        ),
        (fails(1, |doc| doc.add_part(None, part(0..0)).map(drop)), "at least one page"),
        (fails(1, |doc| doc.add_part(None, DocumentPart::group()).map(drop)), "shall not be empty"),
        (fails(2, |doc| doc.add_part(None, part(0..1)).map(drop)), "page index 1 belongs to no"),
        (fails(2, |doc| doc.add_part(None, part(1..2)).map(drop)), "shall begin with page index 0"),
        (fails(1, |doc| doc.add_part(None, part(0..2)).map(drop)), "page"),
        (
            fails(3, |doc| {
                let root = doc.add_part(None, DocumentPart::group())?;
                doc.add_part(Some(root), part(0..2))?;
                doc.add_part(Some(root), part(1..3)).map(drop)
            }),
            "shall begin with page index 2",
        ),
        (fails(1, |doc| doc.add_part(None, part(0..1).with_entry("1a", 1)).map(drop)), "not an XML name"),
        (
            fails(1, |doc| {
                let inner = PartValue::Dictionary(vec![("a b".into(), 1.into())]);
                doc.add_part(None, part(0..1).with_entry("a", inner)).map(drop)
            }),
            "not an XML name",
        ),
        (fails(1, |doc| doc.add_part(None, part(0..1).with_entry("a", 1).with_entry("a", 2)).map(drop)), "two values"),
        (fails(1, |doc| doc.add_part(None, part(0..1).with_entry("a", f64::NAN)).map(drop)), "finite"),
        (
            fails(1, |doc| {
                doc.add_part(None, part(0..1))?;
                doc.set_record_level(1);
                Ok(())
            }),
            "record level 1 does not exist",
        ),
        (
            fails(1, |doc| {
                doc.add_part(None, part(0..1))?;
                doc.set_part_level_names(["a", "b"]);
                Ok(())
            }),
            "need as many names",
        ),
        (
            fails(1, |doc| {
                doc.add_part(None, part(0..1))?;
                doc.set_part_level_names(["a b"]);
                Ok(())
            }),
            "not an XML name",
        ),
        (
            fails(1, |doc| {
                doc.set_record_level(0);
                Ok(())
            }),
            "there are no parts",
        ),
    ] {
        assert!(message.contains(expected), "{message} / {expected}");
    }
    let mut doc = DocumentBuilder::with_version(Version::PDF_1_7);
    assert!(doc.add_part(None, DocumentPart::group()).unwrap_err().to_string().contains("PDF 2.0"));
}

#[test]
fn nesting_is_limited() {
    let mut doc = with_pages(1);
    let mut parent = doc.add_part(None, DocumentPart::group()).unwrap();
    for _ in 1..64 {
        parent = doc.add_part(Some(parent), DocumentPart::group()).unwrap();
    }
    assert!(doc.add_part(Some(parent), DocumentPart::pages(0..1)).is_err());
}

#[test]
fn go_to_a_part() {
    for linearized in [false, true] {
        let mut doc = DocumentBuilder::new();
        let root = doc.add_part(None, DocumentPart::group()).unwrap();
        doc.add_part(Some(root), DocumentPart::pages(0..1)).unwrap();
        let second = doc.add_part(Some(root), DocumentPart::pages(1..2)).unwrap();
        let mut page = PageBuilder::new(Rect::a5());
        page.add_link(Rect::new(10.0, 10.0, 50.0, 30.0), Action::GoPart(second).into());
        doc.add_page(page).unwrap();
        doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
        doc.set_open_action(Target::from(Action::GoPart(second)));
        doc.set_linearized(linearized);
        let bytes = doc.finish().unwrap();
        let read = Document::open(&bytes).unwrap();
        assert_eq!(read.check(), []);
        assert_eq!(read.file().is_linearized(), linearized);
        let part = read.document_parts().unwrap().unwrap().parts[2].id;
        let actions = read.actions().unwrap();
        assert_eq!(actions.len(), 2);
        for action in actions {
            assert_eq!((action.kind.as_str(), action.dict.get_reference("Dp")), ("GoToDp", Some(part)));
        }
        if linearized {
            // The page that is opened is the first in the file.
            let parameters = String::from_utf8_lossy(&bytes[..300]).into_owned();
            let page = read.pages().unwrap()[1].id.number;
            assert!(parameters.contains(&format!("/O {page}")) && parameters.contains("/P 1"), "{parameters}");
        }
    }

    let refuse = |group: bool| {
        let mut other = with_pages(1);
        other.reserve();
        other.reserve();
        let foreign = other.add_part(None, DocumentPart::pages(0..1)).unwrap();
        let mut doc = with_pages(1);
        let root = doc.add_part(None, DocumentPart::group()).unwrap();
        doc.add_part(Some(root), DocumentPart::pages(0..1)).unwrap();
        doc.set_open_action(Target::from(Action::GoPart(if group { root } else { foreign })));
        doc.finish().unwrap_err().to_string()
    };
    assert!(refuse(true).contains("group"));
    assert!(refuse(false).contains("not added"));
}

/// A hand-made file with two pages 10 and 11 and these objects. Entries of
/// the catalog and the pages are given without the brackets.
fn raw(catalog: &str, pages: [&str; 2], objects: &[(u32, &str)]) -> Vec<u8> {
    let object = |source: &str| telchar_syntax::parse_object(source.as_bytes()).unwrap();
    let mut file = FileWriter::new(Version::PDF_2_0);
    let ids: Vec<ObjectId> = (0..20).map(|_| file.reserve()).collect();
    let id = |number: u32| *ids.iter().find(|i| i.number == number).unwrap();
    for (number, extra) in [(10, pages[0]), (11, pages[1])] {
        let page = format!("<</Type/Page/Parent 2 0 R/Resources<<>>/MediaBox[0 0 9 9]{extra}>>");
        file.set(id(number), object(&page)).unwrap();
    }
    file.set(id(2), object("<</Type/Pages/Kids[10 0 R 11 0 R]/Count 2>>")).unwrap();
    file.set(id(1), object(&format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"))).unwrap();
    for (number, source) in objects {
        file.set(id(*number), object(source)).unwrap();
    }
    let used: Vec<u32> = [1, 2, 10, 11].into_iter().chain(objects.iter().map(|(n, _)| *n)).collect();
    for free in ids.iter().filter(|i| !used.contains(&i.number)) {
        file.set(*free, Object::Null).unwrap();
    }
    file.write(&TrailerInfo { root: id(1), info: None }).unwrap()
}

fn problems(bytes: &[u8]) -> Vec<String> {
    let found = Document::open(bytes).unwrap().check();
    found.into_iter().map(|d| format!("{} {}", d.clause, d.message)).collect()
}

const PAGES: [&str; 2] = ["/DPart 5 0 R", "/DPart 6 0 R"];
const ROOT: &str = "<</DPartRootNode 4 0 R>>";
const GROUP: &str = "<</Parent 3 0 R/DParts[[5 0 R][6 0 R]]>>";
const FIRST: &str = "<</Parent 4 0 R/Start 10 0 R>>";
const SECOND: &str = "<</Parent 4 0 R/Start 11 0 R>>";

#[test]
fn files_of_others() {
    // Without the optional types, and with several arrays of parts.
    let bytes = raw("/DPartRoot 3 0 R", PAGES, &[(3, ROOT), (4, GROUP), (5, FIRST), (6, SECOND)]);
    assert_eq!(problems(&bytes), Vec::<String>::new());
    let parts = Document::open(&bytes).unwrap().document_parts().unwrap().unwrap().parts;
    assert_eq!(parts.iter().map(|p| p.pages.clone()).collect::<Vec<_>>(), [0..2, 0..1, 1..2]);
}

#[test]
fn damaged_parts() {
    let with = |root: &str, group: &str, first: &str, second: &str| {
        raw("/DPartRoot 3 0 R", PAGES, &[(3, root), (4, group), (5, first), (6, second)])
    };
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (raw("/DPartRoot<<>>", ["", ""], &[]), "14.12 DPartRoot shall be an indirect reference"),
        (raw("", ["/DPart 5 0 R", ""], &[(5, FIRST)]), "14.12.3 DPart of page 10 0 R shall be"),
        (with("<<>>", GROUP, FIRST, SECOND), "DPartRootNode shall be an indirect"),
        (with("<</Type/X/DPartRootNode 4 0 R>>", GROUP, FIRST, SECOND), "shall be DPartRoot"),
        (with("<</DPartRootNode 4 0 R/RecordLevel 2>>", GROUP, FIRST, SECOND), "RecordLevel shall be a level"),
        (with("<</DPartRootNode 4 0 R/RecordLevel -1>>", GROUP, FIRST, SECOND), "RecordLevel shall be a level"),
        (with("<</DPartRootNode 4 0 R/NodeNameList[/a]>>", GROUP, FIRST, SECOND), "NodeNameList shall have"),
        (with("<</DPartRootNode 4 0 R/NodeNameList[/a/b#20c]>>", GROUP, FIRST, SECOND), "NodeNameList shall have"),
        (with(ROOT, "<</Parent 3 0 R/DParts 1>>", FIRST, SECOND), "array of arrays"),
        (with(ROOT, "<</Parent 3 0 R/DParts[5 0 R 6 0 R]>>", FIRST, SECOND), "array of arrays"),
        (with(ROOT, "<</Parent 3 0 R/DParts[]>>", FIRST, SECOND), "shall not be empty"),
        (with(ROOT, "<</Parent 3 0 R/DParts[[5 0 R 5 0 R]]>>", FIRST, SECOND), "more than one parent"),
        (with(ROOT, "<</Parent 3 0 R/DParts[[5 0 R 4 0 R]]>>", FIRST, SECOND), "more than one parent"),
        (with(ROOT, "<</Parent 3 0 R>>", FIRST, SECOND), "neither DParts nor Start"),
        (with(ROOT, "<</Parent 3 0 R/DParts[[5 0 R]]/Start 10 0 R>>", FIRST, SECOND), "both DParts and Start"),
        (with(ROOT, "<</Parent 3 0 R/End 11 0 R/DParts[[5 0 R 6 0 R]]>>", FIRST, SECOND), "End without Start"),
        (with(ROOT, "<</Parent 5 0 R/DParts[[5 0 R 6 0 R]]>>", FIRST, SECOND), "Parent of document part 4 0 R"),
        (with(ROOT, "<</Parent 3 0 R/DParts[[5 0 R]]>>", FIRST, SECOND), "page 11 0 R belongs to no"),
        (with(ROOT, "<</Parent 3 0 R/DParts[[6 0 R 5 0 R]]>>", FIRST, SECOND), "not in order"),
        (with(ROOT, GROUP, "<</Type/X/Parent 4 0 R/Start 10 0 R>>", SECOND), "shall be DPart (Table 409)"),
        (with(ROOT, GROUP, "<</Parent 4 0 R/Start 2 0 R>>", SECOND), "Start of document part 5 0 R shall be a page"),
        (with(ROOT, GROUP, "<</Parent 4 0 R/Start 10 0 R/End 10 0 R>>", SECOND), "shall not have End"),
        (with(ROOT, GROUP, "<</Parent 4 0 R/Start 10 0 R/End 11 0 R>>", SECOND), "in an earlier part"),
        (with(ROOT, GROUP, FIRST, "<</Parent 4 0 R/Start 11 0 R/End 10 0 R>>"), "wrong order"),
        (with(ROOT, GROUP, "<</Parent 4 0 R/Start 10 0 R/DPM<</a#20b 1>>>>", SECOND), "14.12.4.2 DPM"),
        (with(ROOT, GROUP, "<</Parent 4 0 R/Start 10 0 R/DPM<</a[<</b/Name>>]>>>>", SECOND), "values shall be"),
        (with(ROOT, GROUP, "<</Parent 4 0 R/Start 10 0 R/Metadata 10 0 R>>", SECOND), "shall be a metadata stream"),
        (with(ROOT, GROUP, "<</Parent 4 0 R/Start 10 0 R/AF 1>>", SECOND), "AF of object 5 0 R"),
        (raw("/OpenAction<</S/GoToDp>>", ["", ""], &[]), "shall have the entry Dp"),
        (raw("/OpenAction<</S/GoToDp/Dp 2 0 R>>", ["", ""], &[]), "Dp shall refer to a document part"),
    ];
    for (bytes, expected) in cases {
        let found = problems(&bytes);
        assert!(found.iter().any(|p| p.contains(expected)), "{expected}: {found:?}");
    }
    // Metadata that contains itself.
    let part = "<</Parent 4 0 R/Start 10 0 R/DPM 7 0 R>>";
    let objects = [(3, ROOT), (4, GROUP), (5, part), (6, SECOND), (7, "<</a 7 0 R/b 7 0 R>>")];
    let found = problems(&raw("/DPartRoot 3 0 R", PAGES, &objects));
    assert!(found.iter().any(|p| p.contains("too deeply")), "{found:?}");
}

#[test]
fn requirements() {
    let mut doc = with_pages(1);
    doc.add_script("check", "app.alert('old viewer');").unwrap();
    doc.add_script("more", "app.beep();").unwrap();
    let kinds = [
        Requirement::new(RequirementKind::Scripts).replaces_script("check").replaces_script("more"),
        Requirement::new(RequirementKind::U3D).with_version("1.0.0").with_penalty(0),
        Requirement::new(RequirementKind::Transitions).with_version("2.0").replaces_script("check"),
        // The same feature in different versions.
        Requirement::new(RequirementKind::Transitions).with_version("1.5").with_penalty(99),
    ];
    for requirement in kinds {
        doc.add_requirement(requirement).unwrap();
    }
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let found = read.requirements().unwrap();
    let values: Vec<_> = found.iter().map(|r| (r.kind.as_str(), r.version.as_deref(), r.penalty)).collect();
    let expected = [
        ("EnableJavaScripts", None, 100),
        ("U3D", Some("1.0.0"), 0),
        ("Transitions", Some("2.0"), 100),
        ("Transitions", Some("1.5"), 99),
    ];
    assert_eq!(values, expected);
    assert_eq!(found[0].scripts, ["check", "more"]);
    assert_eq!(
        text(found[2].dict.clone()),
        "<</Type/Requirement/S/Transitions/V/2.0/RH<</Type/ReqHandler/S/JS/Script(check)>>>>"
    );
}

#[test]
fn wrong_requirements_are_refused() {
    let add = |requirement: Requirement| with_pages(1).add_requirement(requirement).map(drop).unwrap_err().to_string();
    let of = Requirement::new;
    assert!(add(of(RequirementKind::Forms).with_penalty(101)).contains("0 to 100"));
    for version in ["2", "2.0.0", "2.x", ".0", "", "+2.0"] {
        assert!(add(of(RequirementKind::Forms).with_version(version)).contains("not a version"), "{version}");
    }
    assert!(add(of(RequirementKind::PRC).with_version("1.0")).contains("not a version"));
    let mut doc = with_pages(1);
    doc.add_requirement(of(RequirementKind::Forms).replaces_script("x")).unwrap();
    assert!(doc.finish().unwrap_err().to_string().contains("script that does not exist"));

    // PDF 1.7 has only one type.
    let mut doc = DocumentBuilder::with_version(Version::PDF_1_7);
    assert!(doc.add_requirement(of(RequirementKind::Scripts)).is_ok());
    assert!(doc.add_requirement(of(RequirementKind::Scripts).with_penalty(1)).is_err());
    assert!(doc.add_requirement(of(RequirementKind::Forms)).is_err());
    assert!(
        DocumentBuilder::with_version(Version { major: 1, minor: 4 })
            .add_requirement(of(RequirementKind::Scripts))
            .is_err()
    );
}

#[test]
fn damaged_requirements() {
    let check = |source: &str| problems(&raw(&format!("/Requirements {source}"), ["", ""], &[]));
    for (source, expected) in [
        ("1", "12.11.1 Requirements shall be an array"),
        ("[1]", "shall contain dictionaries"),
        ("[<<>>]", "shall have a type S"),
        ("[<</Type/X/S/Markup>>]", "Type shall be Requirement"),
        ("[<</S/Fly>>]", "12.11.2 requirement Fly"),
        ("[<</S/Markup/V 2.0>>]", "12.11.4 requirement Markup"),
        ("[<</S/Markup/V<</A<<>>/B<<>>>>>>]", "12.11.4 requirement Markup"),
        ("[<</S/Markup/Penalty 101>>]", "0 to 100"),
        ("[<</S/Markup/Penalty -1>>]", "0 to 100"),
        ("[<</S/Encryption>>]", "Encrypt is required"),
        ("[<</S/Markup/RH 1>>]", "RH shall be"),
        ("[<</S/Markup/RH[<<>>]>>]", "shall have a type S (Table 276)"),
        ("[<</S/Markup/RH<</S/JS/Script(gone)>>>>]", "12.11.5 requirement Markup: the document has no script \"gone\""),
    ] {
        let found = check(source);
        assert!(found.iter().any(|p| p.contains(expected)), "{source}: {found:?}");
    }
    // Vendors, extensions and unknown handlers are allowed.
    for source in [
        "[<</S/ABCD_Fly/V/1.2.3.4>>]",
        "[<</S/Markup/V<</ADBE<</BaseVersion/1.7/ExtensionLevel 3>>>>>>]",
        "[<</S/Markup/RH[<</S/NoOp>><</S/Other>>]>>]",
        "[<</S/Encryption/Encrypt<</Filter/Standard/V 5>>>>]",
    ] {
        assert_eq!(check(source), Vec::<String>::new(), "{source}");
    }
}

#[test]
fn entries_are_not_set_twice() {
    for key in ["DPartRoot", "Requirements"] {
        let mut doc = with_pages(1);
        doc.add_part(None, DocumentPart::pages(0..1)).unwrap();
        doc.add_requirement(Requirement::new(RequirementKind::Forms)).unwrap();
        doc.set_catalog_entry(key, Dictionary::new()).unwrap();
        assert!(doc.finish().unwrap_err().to_string().contains(key));
    }
}
