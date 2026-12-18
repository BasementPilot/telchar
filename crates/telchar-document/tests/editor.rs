#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Changing attached files, collections, viewports, document parts and
//! requirements of existing documents (ISO 32000-2 7.11.4, 12.3.5, 12.9,
//! 12.11 and 14.12).

use std::slice::from_ref;
use telchar_document::{
    AttachedFile, Collection, CollectionField, CollectionFieldKind, CollectionItem, CollectionLayout, CollectionValue,
    CollectionView, Document, DocumentBuilder, DocumentEditor, DocumentPart, EncryptedPayload, Encryption, Folder,
    PageBuilder, PartValue, RectilinearMeasure, Requirement, RequirementKind, SignatureFormat, Viewport,
};
use telchar_document::{Permissions, Rect};
use telchar_file::{DeveloperExtension, IncrementalUpdate, Version};
use telchar_syntax::{Dictionary, IndirectBody, Object, PdfDate, Result};

const NONE: [String; 0] = [];

fn builder(pages: usize) -> DocumentBuilder {
    let mut doc = DocumentBuilder::new();
    for _ in 0..pages {
        doc.add_page(PageBuilder::new(Rect::from_size(200.0, 100.0))).unwrap();
    }
    doc
}

fn date() -> PdfDate {
    PdfDate::parse("D:20261201120000Z").unwrap()
}

fn messages(bytes: &[u8]) -> Vec<String> {
    Document::open(bytes).unwrap().check().into_iter().map(|d| d.to_string()).collect()
}

/// Changes the document, which has to be without problems afterwards.
fn edit(bytes: &[u8], change: impl FnOnce(&mut DocumentEditor<'_, '_>)) -> Vec<u8> {
    let doc = Document::open(bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    change(&mut editor);
    let out = editor.finish().unwrap();
    assert_eq!(messages(&out), NONE);
    assert!(out.starts_with(bytes));
    out
}

fn error(bytes: &[u8], change: impl FnOnce(&mut DocumentEditor<'_, '_>) -> Result<()>) -> String {
    let doc = Document::open(bytes).unwrap();
    let mut editor = doc.edit().unwrap();
    match change(&mut editor) {
        Err(e) => e.message,
        Ok(()) => editor.finish().unwrap_err().message,
    }
}

/// The names of the attachments with their data.
fn attachments(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let doc = Document::open(bytes).unwrap();
    let all = doc.attachments().unwrap();
    all.into_iter().map(|(name, file)| (name, doc.file_data(&file).unwrap().unwrap())).collect()
}

fn names(bytes: &[u8]) -> Vec<String> {
    attachments(bytes).into_iter().map(|(name, _)| name).collect()
}

fn set(bytes: &[u8], change: impl FnOnce(&Document<'_>, &mut IncrementalUpdate<'_, '_>)) -> Vec<u8> {
    let doc = Document::open(bytes).unwrap();
    let mut update = IncrementalUpdate::new(doc.file());
    change(&doc, &mut update);
    update.write().unwrap()
}

#[test]
fn nothing_changes() {
    let bytes = portfolio();
    assert_eq!(edit(&bytes, |_| {}), bytes);
    let same = edit(&bytes, |e| {
        e.collection().unwrap();
        e.requirements().unwrap();
        e.attachment("<1>a.txt").unwrap();
        let one = e.folder(1).unwrap();
        assert_eq!(e.move_file("<1>a.txt", Some(one)).unwrap(), "<1>a.txt");
    });
    assert_eq!(same, bytes);
}

#[test]
fn attached_files() {
    // A document without any.
    let bytes = builder(1).finish().unwrap();
    let many = edit(&bytes, |e| {
        for i in 0..100 {
            let file = e.add_file(&AttachedFile::embedded(format!("{i}.txt"), format!("data {i}"))).unwrap();
            e.attach_file(&format!("Größe {i:03}"), file).unwrap();
        }
    });
    let all = attachments(&many);
    assert_eq!((all.len(), all[99].clone()), (100, ("Größe 099".into(), b"data 99".to_vec())));

    let fewer = edit(&many, |e| {
        for i in 1..100 {
            e.remove_attachment(&format!("Größe {i:03}")).unwrap();
        }
        // One file with two names.
        let file = e.attachment("Größe 000").unwrap();
        e.attach_file("again", file).unwrap();
    });
    assert_eq!(attachments(&fewer), [("Größe 000".into(), b"data 0".to_vec()), ("again".into(), b"data 0".to_vec())]);
    let none = edit(&fewer, |e| {
        e.remove_attachment("again").unwrap();
        e.remove_attachment("Größe 000").unwrap();
    });
    let doc = Document::open(&none).unwrap();
    assert!(attachments(&none).is_empty());
    assert!(!doc.catalog().get_dictionary("Names").unwrap().contains_key("EmbeddedFiles"));

    assert!(error(&many, |e| e.remove_attachment("none")).contains("no attachment \"none\""));
    let twice = error(&many, |e| {
        let file = e.add_file(&AttachedFile::embedded("a", "")).unwrap();
        e.attach_file("Größe 001", file)
    });
    assert!(twice.contains("two attachments"), "{twice}");
    let external = error(&many, |e| {
        let file = e.add_file(&AttachedFile::external("a")).unwrap();
        e.attach_file("a", file)
    });
    assert!(external.contains("only embedded"), "{external}");
}

/// Direct file specifications, names in an indirect dictionary with other
/// trees, and a key in another encoding.
#[test]
fn unusual_name_trees() {
    let mut doc = builder(1);
    doc.add_script("start", "app.beep();").unwrap();
    let bytes = doc.finish().unwrap();
    let bytes = set(&bytes, |doc, update| {
        let stream = telchar_syntax::Stream::new(
            Dictionary::new().with("Type", Object::name("EmbeddedFile")),
            b"direct".to_vec(),
        );
        let stream = update.add(stream);
        let spec = Dictionary::new()
            .with("Type", Object::name("Filespec"))
            .with("F", telchar_syntax::PdfString::literal("x"))
            .with("UF", telchar_syntax::PdfString::literal("x"))
            .with("EF", Dictionary::new().with("F", stream));
        // UTF-8 (PDF 2.0).
        let key = telchar_syntax::PdfString::literal([b"\xEF\xBB\xBF".as_slice(), "Größe".as_bytes()].concat());
        let tree = Dictionary::new().with("Names", Object::Array(vec![key.into(), spec.into()]));
        let names = doc.catalog().get_dictionary("Names").unwrap().clone().with("EmbeddedFiles", tree);
        let names = update.add(names);
        update.set(doc.catalog_id(), doc.catalog().clone().with("Names", names)).unwrap();
    });
    let out = edit(&bytes, |e| {
        let file = e.add_file(&AttachedFile::embedded("b", "new")).unwrap();
        assert!(e.attach_file("Größe", file).is_err());
        e.attach_file("b", file).unwrap();
    });
    assert_eq!(attachments(&out), [("b".into(), b"new".to_vec()), ("Größe".into(), b"direct".to_vec())]);
    let doc = Document::open(&out).unwrap();
    assert_eq!(doc.name_tree(telchar_document::NameTree::Scripts).unwrap().len(), 1);
}

fn fields() -> Collection {
    let text = |name: &str| CollectionField::new(CollectionFieldKind::Text, name);
    Collection::new()
        .with_field("kind", text("Kind"))
        .with_field("pages", CollectionField::new(CollectionFieldKind::Number, "Pages"))
}

/// Folders 0 "Root", 1 "One" with a.txt, 2 "Two", 3 "Two/Three" with b.txt.
fn portfolio() -> Vec<u8> {
    let mut doc = builder(1);
    let root = doc.add_folder(None, Folder::new("Root")).unwrap();
    let one = doc.add_folder(Some(root), Folder::new("One").with_item("kind", "folder")).unwrap();
    let two = doc.add_folder(Some(root), Folder::new("Two").with_description("second")).unwrap();
    let three = doc.add_folder(Some(two), Folder::new("Three")).unwrap();
    let a = AttachedFile::embedded("a.txt", "A").with_item("kind", "text").with_item("pages", 3);
    let a = doc.add_file(&a).unwrap();
    doc.attach_file_in(one, a).unwrap();
    let b = doc.add_file(&AttachedFile::embedded("b.txt", "B")).unwrap();
    doc.attach_file_in(three, b).unwrap();
    doc.set_collection(fields().with_initial_file(a).sorted_by("kind", true)).unwrap();
    doc.finish().unwrap()
}

fn folder_paths(bytes: &[u8]) -> Vec<String> {
    let info = Document::open(bytes).unwrap().collection().unwrap().unwrap();
    let path = |mut index: usize| {
        let mut path = info.folders[index].name.clone();
        while let Some(parent) = info.folders[index].parent {
            path = format!("{}/{path}", info.folders[parent].name);
            index = parent;
        }
        path
    };
    (0..info.folders.len()).map(|i| format!("{} {}", info.folders[i].number, path(i))).collect()
}

#[test]
fn folders_and_files() {
    let bytes = portfolio();
    assert_eq!(messages(&bytes), NONE);
    let before = Document::open(&bytes).unwrap().collection().unwrap().unwrap();
    let out = edit(&bytes, |e| {
        let root = e.root_folder().unwrap();
        let four = e.add_folder(root, Folder::new("Four")).unwrap();
        let (one, two, three) = (e.folder(1).unwrap(), e.folder(2).unwrap(), e.folder(3).unwrap());
        e.rename_folder(two, "Second").unwrap();
        e.move_folder(three, four).unwrap();
        assert_eq!(e.move_file("<1>a.txt", Some(four)).unwrap(), "<4>a.txt");
        e.remove_folder(one).unwrap();
        assert!(e.folder(1).is_err() && e.add_folder(one, Folder::new("x")).is_err());
        let file = e.add_file(&AttachedFile::embedded("new.txt", "N").with_item("pages", 1)).unwrap();
        e.attach_file_in(two, file).unwrap();
    });
    assert_eq!(folder_paths(&out), ["0 Root", "2 Root/Second", "4 Root/Four", "3 Root/Four/Three"]);
    assert_eq!(names(&out), ["<2>new.txt", "<3>b.txt", "<4>a.txt"]);
    let after = Document::open(&out).unwrap().collection().unwrap().unwrap();
    // The first file has another name, and folders keep their objects.
    assert_eq!(after.initial.as_deref(), Some("<4>a.txt"));
    assert_eq!((&after.fields, &after.sort), (&before.fields, &before.sort));
    assert_eq!(after.folders[1].id, before.folders[2].id);
    assert!(after.folders[1].dict.contains_key("Desc"));
    let free: Vec<i64> =
        after.folders[0].dict.get_array("Free").unwrap().iter().filter_map(Object::as_integer).collect();
    assert_eq!(free, [1, 1, 5, i64::from(i32::MAX)]);

    // Once more, also out of the folders.
    let last = edit(&out, |e| {
        assert_eq!(e.move_file("<4>a.txt", None).unwrap(), "a.txt");
        let four = e.folder(4).unwrap();
        e.set_folder(four, Folder::new("Vier").with_item("pages", 2)).unwrap();
        e.remove_attachment("<2>new.txt").unwrap();
    });
    assert_eq!(names(&last), ["<3>b.txt", "a.txt"]);
    assert_eq!(folder_paths(&last), ["0 Root", "2 Root/Second", "4 Root/Vier", "3 Root/Vier/Three"]);

    let gone = edit(&out, |e| e.remove_attachment("<4>a.txt").unwrap());
    assert_eq!(Document::open(&gone).unwrap().collection().unwrap().unwrap().initial, None);

    type Change = fn(&mut DocumentEditor<'_, '_>) -> Result<()>;
    let cases: [(Change, &str); 12] = [
        (|e| e.folder(1).and_then(|f| e.remove_folder(f)), "only empty folders"),
        (|e| e.folder(2).and_then(|f| e.remove_folder(f)), "only empty folders"),
        (|e| e.folder(0).and_then(|f| e.remove_folder(f)), "only empty folders"),
        (
            |e| {
                let (two, three) = (e.folder(2)?, e.folder(3)?);
                e.move_folder(two, three)
            },
            "into itself",
        ),
        (|e| e.folder(0).and_then(|f| e.rename_folder(f, "a/b")), "not a valid name"),
        (|e| e.folder(0).and_then(|f| e.add_folder(f, Folder::new("ONE"))).map(drop), "twice"),
        (|e| e.add_folder(None, Folder::new("x")).map(drop), "no parent"),
        (|e| e.folder(9).map(drop), "no folder with the number 9"),
        (
            |e| {
                let (file, two) = (e.attachment("<1>a.txt")?, e.folder(2)?);
                e.attach_file_in(two, file)
            },
            "move_file",
        ),
        (
            |e| {
                let root = e.folder(0)?;
                e.move_file("<1>a.txt", Some(root))?;
                let file = e.add_file(&AttachedFile::embedded("a.txt", "2"))?;
                e.attach_file_in(root, file)
            },
            "two attachments",
        ),
        (
            |e| {
                let file = e.add_file(&AttachedFile::embedded("x.txt", "2").with_item("size", 3))?;
                e.attach_file("x", file)
            },
            "no field \"size\"",
        ),
        (|e| e.builder().add_folder(None, Folder::new("x")).map(drop), "methods of the editor"),
    ];
    for (change, message) in cases {
        let found = error(&bytes, change);
        assert!(found.contains(message), "{found}");
    }
}

#[test]
fn large_folder_numbers() {
    let bytes = portfolio();
    let last = Document::open(&bytes).unwrap().collection().unwrap().unwrap().folders[2].clone();
    for number in [i64::from(i32::MAX), i64::MAX] {
        let changed = set(&bytes, |_, update| {
            update.set(last.id, last.dict.clone().with("ID", number)).unwrap();
        });
        let out = edit(&changed, |e| {
            let root = e.root_folder().unwrap();
            e.add_folder(root, Folder::new("New")).unwrap();
        });
        assert!(folder_paths(&out).contains(&"2 Root/New".to_owned()), "{:?}", folder_paths(&out));
    }
}

#[test]
fn fields_of_collections() {
    let bytes = portfolio();
    // Entries of others stay.
    let bytes = set(&bytes, |doc, update| {
        let own = update.add(Dictionary::new().with("Own", 1));
        let dict = doc.catalog().get_dictionary("Collection").unwrap().clone();
        let navigator = Dictionary::new().with("Type", Object::name("Navigator")).with("Layout", Object::name("Tree"));
        let navigator = update.add(navigator.with("DWRK_Own", own));
        let dict = dict.with("DWRK_Own", own).with("Navigator", navigator).with("View", Object::name("C"));
        update.set(doc.catalog_id(), doc.catalog().clone().with("Collection", dict)).unwrap();
    });
    assert_eq!(messages(&bytes), NONE);
    let dropped = error(&bytes, |e| {
        let collection = e.collection()?.unwrap();
        e.set_collection(collection.without_field("pages"))
    });
    assert!(dropped.contains("no field \"pages\""), "{dropped}");
    let out = edit(&bytes, |e| {
        let date = CollectionField::new(CollectionFieldKind::Date, "When");
        let collection = e.collection().unwrap().unwrap().without_field("pages").with_field("when", date);
        e.set_collection(collection.without_initial_file().unsorted().sorted_by("when", false)).unwrap();
        let file = e.attachment("<1>a.txt").unwrap();
        e.set_items(file, [("when", self::date())]).unwrap();
        let three = e.attachment("<3>b.txt").unwrap();
        e.set_items(three, [("kind", CollectionItem::from("x").with_prefix("The "))]).unwrap();
    });
    let doc = Document::open(&out).unwrap();
    let info = doc.collection().unwrap().unwrap();
    assert_eq!(info.fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["kind", "when"]);
    assert_eq!((info.initial, info.sort), (None, vec![("when".into(), false)]));
    assert_eq!(info.files[0].items["when"].value, Some(CollectionValue::Date(self::date())));
    assert!(info.files[0].items.len() == 1 && info.files[1].items["kind"].prefix.as_deref() == Some("The "));
    assert_eq!(info.view, CollectionView::Navigator(vec![CollectionLayout::Tree]));
    let own = |dict: &Dictionary| doc.file().get_dictionary(dict.get_reference("DWRK_Own").unwrap()).unwrap();
    assert_eq!(own(&info.dict).get_integer("Own"), Some(1));
    let navigator = doc.file().get_dictionary(info.dict.get_reference("Navigator").unwrap()).unwrap();
    assert_eq!(own(&navigator).get_integer("Own"), Some(1));

    let typed = error(&bytes, |e| {
        let file = e.attachment("<1>a.txt")?;
        e.set_items(file, [("pages", "three")])
    });
    assert!(typed.contains("another type"), "{typed}");

    // Without values.
    let bare = edit(&out, |e| {
        let file = e.attachment("<1>a.txt").unwrap();
        e.set_items(file, [] as [(&str, &str); 0]).unwrap();
    });
    let doc = Document::open(&bare).unwrap();
    assert!(doc.collection().unwrap().unwrap().files[0].items.is_empty());
}

#[test]
fn new_and_removed_collections() {
    let mut doc = builder(1);
    let file = doc.add_file(&AttachedFile::embedded("a.txt", "A")).unwrap();
    doc.attach_file("a.txt", file).unwrap();
    let bytes = doc.finish().unwrap();
    let out = edit(&bytes, |e| {
        assert_eq!((e.collection().unwrap(), e.root_folder().unwrap()), (None, None));
        let file = e.attachment("a.txt").unwrap();
        e.set_items(file, [("kind", "x")]).unwrap();
        e.set_collection(fields().with_initial_file(file)).unwrap();
        let root = e.add_folder(None, Folder::new("Root")).unwrap();
        e.move_file("a.txt", Some(root)).unwrap();
    });
    let info = Document::open(&out).unwrap().collection().unwrap().unwrap();
    assert_eq!((info.initial.as_deref(), info.files.len()), (Some("<0>a.txt"), 1));
    assert_eq!(info.files[0].items.len(), 1);
    let removed = edit(&out, |e| {
        e.move_file("<0>a.txt", None).unwrap();
        e.remove_collection().unwrap();
    });
    assert!(Document::open(&removed).unwrap().collection().unwrap().is_none());
    assert_eq!(names(&removed), ["a.txt"]);
    let folder = error(&bytes, |e| e.add_folder(None, Folder::new("Root")).map(drop));
    assert!(folder.contains("need a collection"), "{folder}");
}

#[test]
fn viewports() {
    let mut doc = builder(1);
    let mut page = PageBuilder::new(Rect::from_size(200.0, 100.0));
    let first = Viewport::new(Rect::from_size(100.0, 100.0)).with_name("Left");
    page.add_viewport(first.clone());
    doc.add_page(page).unwrap();
    let bytes = doc.finish().unwrap();
    let measure = RectilinearMeasure::uniform("1 cm = 1 m", "m", 0.035_278);
    let second = Viewport::new(Rect::new(100.0, 0.0, 200.0, 100.0)).with_measure(measure);
    let out = edit(&bytes, |e| {
        let pages = Document::open(&bytes).unwrap().pages().unwrap();
        let mut all = Document::open(&bytes).unwrap().viewports(&pages[1]).unwrap();
        all.push(second.clone());
        e.set_viewports(1, &all).unwrap();
        e.set_viewports(0, from_ref(&second)).unwrap();
    });
    let doc = Document::open(&out).unwrap();
    let pages = doc.pages().unwrap();
    assert_eq!(&doc.viewports(&pages[0]).unwrap(), from_ref(&second));
    assert_eq!(doc.viewports(&pages[1]).unwrap(), [first, second.clone()]);
    assert!(doc.viewports(&pages[0]).unwrap()[0].ruler().unwrap().distance(&[(0.0, 0.0), (100.0, 0.0)]).is_some());
    let none = edit(&out, |e| e.set_viewports(1, &[]).unwrap());
    let doc = Document::open(&none).unwrap();
    assert!(!doc.pages().unwrap()[1].dict.contains_key("VP"));
    assert!(error(&bytes, |e| e.set_viewports(2, &[])).contains("no page 2"));
}

#[test]
fn versions() {
    let mut doc = DocumentBuilder::with_version(Version { major: 1, minor: 5 });
    doc.add_page(PageBuilder::new(Rect::from_size(200.0, 100.0))).unwrap();
    let bytes = doc.finish().unwrap();
    let view = Viewport::new(Rect::from_size(100.0, 100.0));
    assert!(error(&bytes, |e| e.set_viewports(0, from_ref(&view))).contains("PDF 1.6"));
    assert!(error(&bytes, |e| e.add_part(None, DocumentPart::pages(0..1)).map(drop)).contains("PDF 2.0"));
    let doc = Document::open(&bytes).unwrap();
    assert!(doc.edit_with_version(Version { major: 1, minor: 4 }).is_err());
    let mut editor = doc.edit_with_version(Version::PDF_2_0).unwrap();
    editor.set_viewports(0, &[view]).unwrap();
    editor.add_part(None, DocumentPart::pages(0..1)).unwrap();
    let out = editor.finish().unwrap();
    assert_eq!(messages(&out), NONE);
    assert_eq!(Document::open(&out).unwrap().version(), Version::PDF_2_0);
}

#[test]
fn document_parts() {
    let mut doc = builder(4);
    let file = doc.add_file(&AttachedFile::embedded("a.csv", "1").with_modified(date())).unwrap();
    let root = doc.add_part(None, DocumentPart::group()).unwrap();
    let first = DocumentPart::pages(0..2).with_entry("Name", "Ada").with_entry("Copies", 2).with_file(file);
    doc.add_part(Some(root), first).unwrap();
    doc.add_part(Some(root), DocumentPart::pages(2..4).with_entry("Name", "Grace")).unwrap();
    doc.set_record_level(1).set_part_level_names(["all", "letter"]);
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    let tree = doc.document_parts().unwrap().unwrap();

    // The second part is divided.
    let out = edit(&bytes, |e| {
        e.clear_parts().set_record_level(1);
        let root = e.part(&tree.parts[0]).unwrap();
        let root = e.add_part(None, root).unwrap();
        let first = e.part(&tree.parts[1]).unwrap().with_entry("Copies", 3).with_entry("New", PartValue::Array(vec![]));
        e.add_part(Some(root), first).unwrap();
        let second = e.part(&tree.parts[2]).unwrap().with_pages(2..3);
        e.add_part(Some(root), second).unwrap();
        let last = e.add_file(&AttachedFile::embedded("b.csv", "2").with_modified(date())).unwrap();
        e.add_part(Some(root), DocumentPart::pages(3..4).with_entry("Name", "Edsger").with_file(last)).unwrap();
    });
    let doc = Document::open(&out).unwrap();
    let new = doc.document_parts().unwrap().unwrap();
    assert_eq!((new.record_level, new.level_names.len()), (Some(1), 0));
    let ranges: Vec<_> = new.parts.iter().map(|p| p.pages.clone()).collect();
    assert_eq!(ranges, [0..4, 0..2, 2..3, 3..4]);
    assert_eq!(
        new.parts[..3].iter().map(|p| p.id).collect::<Vec<_>>(),
        tree.parts.iter().map(|p| p.id).collect::<Vec<_>>()
    );
    let first = &new.parts[1];
    assert!(first.metadata.get_integer("Copies") == Some(3) && first.metadata.contains_key("New"));
    assert!(first.metadata.contains_key("Name"));
    assert_eq!(doc.associated_files(&first.dict).unwrap()[0].name, "a.csv");
    assert_eq!(doc.associated_files(&new.parts[3].dict).unwrap()[0].name, "b.csv");

    let none = edit(&out, |e| {
        e.clear_parts();
    });
    let doc = Document::open(&none).unwrap();
    assert!(doc.document_parts().unwrap().is_none());
    assert!(doc.pages().unwrap().iter().all(|p| !p.dict.contains_key("DPart")));

    let new = |e: &mut DocumentEditor<'_, '_>| e.add_part(None, DocumentPart::pages(0..4));
    assert!(error(&bytes, |e| new(e).map(drop)).contains("clear_parts"));
    assert!(
        error(&bytes, |e| e.clear_parts().add_part(None, DocumentPart::pages(0..3)).map(drop)).contains("page index 3")
    );
    assert!(
        error(&bytes, |e| {
            e.set_record_level(1);
            Ok(())
        })
        .contains("no new parts")
    );
    let twice = error(&bytes, |e| {
        let root = e.part(&tree.parts[0])?;
        let id = e.clear_parts().add_part(None, root.clone())?;
        e.add_part(Some(id), root).map(drop)
    });
    assert!(twice.contains("used already"), "{twice}");
    // A part of one document is nothing for another one.
    let doc = Document::open(&bytes).unwrap();
    let part = doc.edit().unwrap().part(&tree.parts[1]).unwrap();
    assert!(builder(4).add_part(None, part).unwrap_err().message.contains("another document"));
}

#[test]
fn requirements() {
    let mut doc = builder(1);
    doc.add_script("check", "app.beep();").unwrap();
    doc.add_script("other", "app.beep();").unwrap();
    doc.add_requirement(Requirement::new(RequirementKind::Scripts).replaces_script("check").with_penalty(10)).unwrap();
    doc.add_requirement(Requirement::new(RequirementKind::U3D).with_version("1.1.3")).unwrap();
    let bytes = doc.finish().unwrap();
    let extension = DeveloperExtension::new("DWRK", Version::PDF_2_0, 3, "https://example.org/");
    let encryption = Encryption::new("never", "stored").with_mac();
    let recipients = Encryption::for_recipients(&[], telchar_file::RecipientRights::Owner);
    let out = edit(&bytes, |e| {
        let mut all = e.requirements().unwrap();
        assert_eq!(all[0].name(), "EnableJavaScripts");
        let first = all.remove(0).replaces_script("other").with_penalty(100);
        all.insert(0, first);
        all.push(Requirement::encryption(&encryption).with_penalty(50));
        all.push(Requirement::encryption(&recipients));
        all.push(
            Requirement::new(RequirementKind::ModificationDetection).with_signature_format(SignatureFormat::Cades),
        );
        all.push(Requirement::vendor("DWRK_Magic").with_version("1.2.3").ignored_if_unknown());
        all.push(Requirement::new(RequirementKind::Forms).with_extension(extension.clone()));
        e.set_requirements(all).unwrap();
        assert_eq!(e.requirements().unwrap().len(), 7);
    });
    let doc = Document::open(&out).unwrap();
    let all = doc.requirements().unwrap();
    let kinds: Vec<&str> = all.iter().map(|r| r.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["EnableJavaScripts", "U3D", "Encryption", "Encryption", "DigSigMDP", "DWRK_Magic", "AcroFormInteract"]
    );
    assert_eq!((all[0].scripts.len(), all[0].penalty, all[1].version.as_deref()), (2, 100, Some("1.1.3")));
    let method = all[2].dict.get_dictionary("Encrypt").unwrap();
    assert_eq!((method.get_integer("V"), method.get_integer("R")), (Some(5), Some(6)));
    assert!(["O", "U", "OE", "UE", "P", "Perms", "KDFSalt"].iter().all(|k| !method.contains_key(k)));
    assert!(method.get_dictionary("CF").unwrap().contains_key("StdCF"));
    assert!(all[3].dict.get_dictionary("Encrypt").unwrap().get_name("SubFilter").is_some());
    assert!(all[4].dict.get_dictionary("DigSig").unwrap().get_name("SubFilter").is_some());
    assert_eq!(all[5].version.as_deref(), Some("1.2.3"));
    assert_eq!((&all[6].version, &all[6].extension), (&None, &Some(extension)));
    assert_eq!(all[6].dict.get_dictionary("V").unwrap().len(), 1);

    let none = edit(&out, |e| e.set_requirements([]).unwrap());
    assert!(!Document::open(&none).unwrap().catalog().contains_key("Requirements"));

    let one = |requirement: Requirement| error(&bytes, |e| e.set_requirements([requirement]));
    let extension = || DeveloperExtension::new("DWRK", Version::PDF_2_0, 3, "https://example.org/");
    for (requirement, message) in [
        (Requirement::new(RequirementKind::Encryption), "method of encryption"),
        (Requirement::vendor("Magic"), "prefix"),
        (Requirement::vendor("DWRK_x").with_version("1"), "not a version"),
        (Requirement::new(RequirementKind::PRC).with_extension(extension()), "extension"),
        (Requirement::new(RequirementKind::Forms).with_extension(extension()).with_version("2.0"), "extension"),
        (Requirement::new(RequirementKind::Forms).with_signature_format(SignatureFormat::Cades), "signatures"),
        (Requirement::new(RequirementKind::Scripts).replaces_script("gone"), "does not exist"),
    ] {
        let found = one(requirement);
        assert!(found.contains(message), "{found}");
    }
    let direct = error(&bytes, |e| e.builder().add_requirement(Requirement::new(RequirementKind::Forms)).map(drop));
    assert!(direct.contains("set_requirements"), "{direct}");
}

#[test]
fn damaged_requirements() {
    let bytes = builder(1).finish().unwrap();
    let with = |text: &str| {
        let list = telchar_syntax::parse_object(text.as_bytes()).unwrap();
        let bytes = set(&bytes, |doc, update| {
            update.set(doc.catalog_id(), doc.catalog().clone().with("Requirements", list)).unwrap();
        });
        messages(&bytes).join("\n")
    };
    assert_eq!(with("[<</S/Encryption/Encrypt<</Filter/Standard/V 5>>>>]"), "");
    assert!(with("[<</S/Encryption>>]").contains("Table 274"));
    assert!(with("[<</S/Encryption/Encrypt<</V 5>>>>]").contains("Table 20"));
    assert!(with("[<</S/DigSig/DigSig 1>>]").contains("Table 255"));
    assert!(with("[<</S/Markup/DigSig<</Filter/X>>>>]").contains("only for requirements about signatures"));
    assert!(with("[<</S/Markup/V<<>>>>]").contains("12.11.4"));
    let extension = "<</BaseVersion/2.0/ExtensionLevel 1/URL(a)>>";
    assert!(with(&format!("[<</S/Markup/V<</ABCD{extension}/EFGH{extension}>>>>]")).contains("12.11.4"));
    assert!(with(&format!("[<</S/PRC/V<</ABCD{extension}>>>>]")).contains("no meaning"));
}

#[test]
fn wrapper_documents() {
    let mut inner = builder(1);
    inner.set_encryption(Encryption::new("a", "b")).unwrap();
    let payload = EncryptedPayload::new(inner.finish().unwrap(), "Standard", date());
    let mut doc = builder(1);
    doc.set_encrypted_payload(&payload).unwrap();
    doc.add_requirement(Requirement::encryption(&Encryption::new("a", "b"))).unwrap();
    assert!(doc.finish().unwrap_err().message.contains("should not require Encryption"));

    let mut doc = builder(1);
    doc.set_encrypted_payload(&payload).unwrap();
    let bytes = doc.finish().unwrap();
    assert!(error(&bytes, |e| e.collection().map(drop)).contains("7.6.7"));
    let collection = || [Requirement::new(RequirementKind::Collection)];
    assert!(error(&bytes, |e| e.set_requirements(collection())).contains("should not require Collection"));
    edit(&bytes, |e| e.set_requirements([Requirement::new(RequirementKind::Navigation)]).unwrap());
    let bad = set(&bytes, |doc, update| {
        let list = telchar_syntax::parse_object(b"[<</S/Collection>>]").unwrap();
        update.set(doc.catalog_id(), doc.catalog().clone().with("Requirements", list)).unwrap();
    });
    assert!(messages(&bad).iter().any(|m| m.contains("should not be required")));
}

#[test]
fn encrypted_documents() {
    let mut doc = builder(1);
    let encryption = Encryption::new("user", "owner").with_permissions(Permissions::from_bits(0, 6)).with_mac();
    doc.set_encryption(encryption).unwrap();
    let bytes = doc.finish().unwrap();
    assert!(Document::open_with_password(&bytes, "user").unwrap().edit().is_err());
    let owner = Document::open_with_password(&bytes, "owner").unwrap();
    let mut editor = owner.edit().unwrap();
    let file = editor.add_file(&AttachedFile::embedded("a", "secret text")).unwrap();
    editor.attach_file("a", file).unwrap();
    let out = editor.finish().unwrap();
    assert!(!out.windows(6).any(|w| w == b"secret"));
    let doc = Document::open_with_password(&out, "user").unwrap();
    assert!(doc.check().is_empty(), "{:?}", doc.check());
    let (_, file) = doc.attachments().unwrap().remove(0);
    assert_eq!(doc.file_data(&file).unwrap().unwrap(), b"secret text");
}

#[test]
fn other_content_of_the_builder() {
    let bytes = builder(1).finish().unwrap();
    let pages = error(&bytes, |e| e.builder().add_page(PageBuilder::new(Rect::from_size(9.0, 9.0))).map(drop));
    assert!(pages.contains("insert_pages"), "{pages}");
    // What nothing refers to is not written.
    let same = edit(&bytes, |e| {
        e.add_file(&AttachedFile::embedded("a", "b")).unwrap();
    });
    assert_eq!(same, bytes);
    let doc = Document::open(&bytes).unwrap();
    assert!(matches!(doc.file().get(doc.catalog_id()).unwrap(), Some(IndirectBody::Object(_))));
}
