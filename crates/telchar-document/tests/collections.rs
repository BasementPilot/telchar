//! Collections (12.3.5, 7.11.6), navigators (12.3.6) and unencrypted wrapper
//! documents (7.6.7).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use telchar_document::{
    AttachedFile, Collection, CollectionColors, CollectionField, CollectionFieldKind as Kind, CollectionItem,
    CollectionLayout, CollectionSplit, CollectionValue, CollectionView, Document, DocumentBuilder, EncryptedPayload,
    Folder, ImageSource, PageBuilder, Rect, Relationship, Requirement, RequirementKind,
};
use telchar_file::{Encryption, FileWriter, Random, TrailerInfo, Version};
use telchar_images::{ColorSpace as ImageColorSpace, Image};
use telchar_syntax::{Object, ObjectId, PdfDate, Result};

fn with_page() -> DocumentBuilder {
    let mut doc = DocumentBuilder::new();
    doc.add_page(PageBuilder::new(Rect::a5())).unwrap();
    doc
}

fn date() -> PdfDate {
    PdfDate::parse("D:20260701090000Z").unwrap()
}

fn text(object: impl Into<Object>) -> String {
    let text = String::from_utf8(telchar_syntax::to_vec(&object.into()).unwrap()).unwrap();
    [" /", " (", " <", " ["].iter().fold(text, |text, pair| text.replace(pair, &pair[1..]))
}

fn field(kind: Kind) -> CollectionField {
    CollectionField::new(kind, "x")
}

fn attach(doc: &mut DocumentBuilder, name: &str) {
    let file = doc.add_file(&AttachedFile::embedded(name, "x")).unwrap();
    doc.attach_file(name, file).unwrap();
}

fn fails(build: impl Fn(&mut DocumentBuilder) -> Result<()>) -> String {
    let mut doc = with_page();
    match build(&mut doc) {
        Err(e) => e.to_string(),
        Ok(()) => doc.finish().unwrap_err().to_string(),
    }
}

/// The mailbox of the standard's examples.
#[test]
fn mailbox() {
    let mut doc = with_page();
    let mail = AttachedFile::embedded("lunch.txt", "Let's have lunch")
        .with_created(date())
        .with_item("from", "Tom Jones")
        .with_item("subject", CollectionItem::from("Let's have lunch on Friday!").with_prefix("Re: "))
        .with_item("date", date())
        .with_item("score", 2.5)
        .with_item("pages", CollectionItem::from(3));
    let first = doc.add_file(&mail).unwrap();
    doc.attach_file("Doc1", first).unwrap();
    attach(&mut doc, "other.txt");
    let collection = Collection::new()
        .with_field("from", CollectionField::new(Kind::Text, "From"))
        .with_field("date", CollectionField::new(Kind::Date, "Date received"))
        .with_field("subject", CollectionField::new(Kind::Text, "Subject").editable())
        .with_field("score", field(Kind::Number).hidden())
        .with_field("pages", field(Kind::Number))
        .with_field("file", field(Kind::FileName))
        .with_field("desc", field(Kind::Description))
        .with_field("mod", field(Kind::Modified))
        .with_field("created", field(Kind::Created))
        .with_field("size", field(Kind::Size))
        .with_field("stored", field(Kind::CompressedSize))
        .with_initial_file(first)
        .sorted_by("date", false);
    doc.set_collection(collection).unwrap();
    let bytes = doc.finish().unwrap();

    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    let collection = read.collection().unwrap().unwrap();
    assert_eq!(collection.view, CollectionView::Details);
    assert_eq!(collection.initial.as_deref(), Some("Doc1"));
    assert_eq!(collection.sort, [("date".to_owned(), false)]);
    assert_eq!(text(collection.dict.get("Sort").unwrap().clone()), "<</Type/CollectionSort/S/date/A false>>");
    let keys: Vec<&str> = collection.fields.iter().map(|(k, _)| k.as_str()).collect();
    let expected = ["from", "date", "subject", "score", "pages", "file", "desc", "mod", "created", "size", "stored"];
    assert_eq!(keys, expected);
    let subject = &collection.fields[2].1;
    assert_eq!(subject, &CollectionField::new(Kind::Text, "Subject").editable());
    assert!(!collection.fields[3].1.visible);

    assert!(collection.folders.is_empty());
    let file = &collection.files[0];
    assert_eq!((file.key.as_str(), file.file.name.as_str(), file.folder), ("Doc1", "lunch.txt", None));
    assert_eq!(file.items["from"], "Tom Jones".into());
    assert_eq!(file.items["subject"].prefix.as_deref(), Some("Re: "));
    assert_eq!(file.items["date"], date().into());
    assert_eq!(file.items["score"], CollectionValue::Real(2.5).into());
    assert_eq!(file.items["pages"], CollectionValue::Integer(3).into());
    assert!(collection.files[1].items.is_empty());

    let plain = with_page().finish().unwrap();
    assert_eq!(Document::open(&plain).unwrap().collection().unwrap(), None);
}

#[test]
fn folders() {
    for linearized in [false, true] {
        let mut doc = with_page();
        doc.set_linearized(linearized);
        let image = Image::new(1, 1, ImageColorSpace::Rgb, 8, vec![1, 2, 3]).unwrap();
        let image = doc.add_image(&ImageSource::Raw(image)).unwrap();
        let root = doc.add_folder(None, Folder::new("Project")).unwrap();
        let plans = Folder::new("plans")
            .with_description("Drawings")
            .with_created(date())
            .with_modified(date())
            .with_item("state", "open")
            .with_thumbnail(image);
        let plans = doc.add_folder(Some(root), plans).unwrap();
        let mails = doc.add_folder(Some(root), Folder::new("Mails")).unwrap();
        // Equal names are possible in different folders.
        let nested = doc.add_folder(Some(plans), Folder::new("Mails")).unwrap();
        for (folder, name) in [(plans, "a.txt"), (mails, "a.txt"), (nested, "名前.txt"), (root, "b.txt")] {
            let file = AttachedFile::embedded(name, "x").with_thumbnail(image);
            let file = doc.add_file(&file).unwrap();
            doc.attach_file_in(folder, file).unwrap();
        }
        attach(&mut doc, "loose.txt");
        let collection = Collection::new()
            .with_field("state", field(Kind::Text))
            .with_view(CollectionView::Navigator(vec![
                CollectionLayout::Custom("X_Wall".into()),
                CollectionLayout::Tree,
            ]))
            .with_split(CollectionSplit::Vertical(Some(30.0)))
            .with_colors(CollectionColors { card_border: Some([0.0, 0.5, 1.0]), ..Default::default() });
        doc.set_collection(collection).unwrap();
        let bytes = doc.finish().unwrap();

        let read = Document::open(&bytes).unwrap();
        assert_eq!(read.check(), []);
        assert_eq!(read.file().is_linearized(), linearized);
        let c = read.collection().unwrap().unwrap();
        // Siblings are in the order of their names.
        let folders: Vec<_> = c.folders.iter().map(|f| (f.number, f.name.as_str(), f.parent)).collect();
        let expected = [(0, "Project", None), (2, "Mails", Some(0)), (1, "plans", Some(0)), (3, "Mails", Some(2))];
        assert_eq!(folders, expected);
        assert_eq!(c.folders[2].items["state"], "open".into());
        assert!(c.folders[2].dict.contains_key("Thumb") && c.folders[0].dict.contains_key("Free"));
        let files: Vec<_> = c.files.iter().map(|f| (f.file.name.as_str(), f.folder)).collect();
        for expected in
            [("a.txt", Some(2)), ("a.txt", Some(1)), ("名前.txt", Some(3)), ("b.txt", Some(0)), ("loose.txt", Some(0))]
        {
            assert!(files.contains(&expected), "{expected:?}: {files:?}");
        }
        let layouts = vec![CollectionLayout::Custom("X_Wall".into()), CollectionLayout::Tree];
        assert_eq!(c.view, CollectionView::Navigator(layouts));
        assert_eq!(c.split, Some(CollectionSplit::Vertical(Some(30.0))));
        assert_eq!(c.colors.unwrap().card_border, Some([0.0, 0.5, 1.0]));
        assert_eq!(c.colors.unwrap().background, None);
    }
}

#[test]
fn wrong_collections_are_refused() {
    let set = |doc: &mut DocumentBuilder, c: Collection| doc.set_collection(c).map(drop);
    let only = |c: Collection| fails(|doc| set(doc, c.clone()));
    let item = |doc: &mut DocumentBuilder, key: &str, value: CollectionItem| {
        doc.add_file(&AttachedFile::embedded("a", "").with_item(key, value)).map(drop)
    };
    let new = Collection::new;
    let colors = CollectionColors { background: Some([0.0, 0.0, 1.1]), ..Default::default() };
    let no_value = CollectionItem { value: None, prefix: None };
    for (message, expected) in [
        (only(new().with_field("a", field(Kind::Size)).with_field("a", field(Kind::Size))), "exists twice"),
        (only(new().with_field("Type", field(Kind::Size))), "reserved"),
        (only(new().sorted_by("a", true)), "not a field"),
        (only(new().with_view(CollectionView::Navigator(vec![]))), "last layout"),
        (only(new().with_view(CollectionView::Navigator(vec![CollectionLayout::Custom("X".into())]))), "last layout"),
        (only(new().with_colors(colors)), "0 to 1"),
        (only(new().with_split(CollectionSplit::Horizontal(Some(101.0)))), "0 to 100"),
        (only(new().with_split(CollectionSplit::Horizontal(Some(f64::NAN)))), "0 to 100"),
        (
            fails(|doc| {
                let file = doc.add_file(&AttachedFile::embedded("a", ""))?;
                set(doc, new().with_initial_file(file))
            }),
            "shall be attached",
        ),
        (fails(|doc| item(doc, "a", "x".into())), "need a collection"),
        (fails(|doc| doc.add_folder(None, Folder::new("a")).map(drop)), "need a collection"),
        (
            fails(|doc| {
                item(doc, "a", "x".into())?;
                set(doc, new())
            }),
            "has no field",
        ),
        (
            fails(|doc| {
                item(doc, "a", "x".into())?;
                set(doc, new().with_field("a", field(Kind::Date)))
            }),
            "another type",
        ),
        (
            fails(|doc| {
                doc.add_folder(None, Folder::new("a").with_item("a", 1.5))?;
                set(doc, new().with_field("a", field(Kind::Size)))
            }),
            "another type",
        ),
        (fails(|doc| item(doc, "a", f64::INFINITY.into())), "finite"),
        (fails(|doc| item(doc, "Type", "x".into())), "reserved"),
        (fails(|doc| item(doc, "a", no_value.clone())), "no value"),
        (
            fails(|doc| {
                let number = doc.add_object(Object::from(1));
                doc.add_file(&AttachedFile::embedded("a", "").with_thumbnail(number)).map(drop)
            }),
            "thumbnail",
        ),
    ] {
        assert!(message.contains(expected), "{message} / {expected}");
    }

    let mut old = DocumentBuilder::with_version(Version::PDF_1_7);
    assert!(old.add_folder(None, Folder::new("a")).is_err());
    old.add_page(PageBuilder::new(Rect::a5())).unwrap();
    attach(&mut old, "a.txt");
    old.set_collection(new().with_field("s", field(Kind::Size)).with_view(CollectionView::Tiles)).unwrap();
    let bytes = old.finish().unwrap();
    assert_eq!(Document::open(&bytes).unwrap().check(), []);
    for modern in [
        new().with_field("s", field(Kind::CompressedSize)),
        new().with_view(CollectionView::Navigator(vec![CollectionLayout::Tree])),
        new().with_split(CollectionSplit::Unsplit),
        new().with_colors(CollectionColors::default()),
    ] {
        let mut old = DocumentBuilder::with_version(Version::PDF_1_7);
        old.add_page(PageBuilder::new(Rect::a5())).unwrap();
        old.set_collection(modern).unwrap();
        assert!(old.finish().unwrap_err().to_string().contains("PDF 2.0"));
    }
    let mut older = DocumentBuilder::with_version(Version { major: 1, minor: 6 });
    assert!(older.set_collection(new()).is_err());
}

#[test]
fn names_in_folders() {
    let tree = |doc: &mut DocumentBuilder| {
        doc.set_collection(Collection::new())?;
        doc.add_folder(None, Folder::new("root"))
    };
    for (message, expected) in [
        (
            fails(|doc| {
                tree(doc)?;
                doc.add_folder(None, Folder::new("b")).map(drop)
            }),
            "only the first",
        ),
        (fails(|doc| doc.add_folder(None, Folder::new("a/b")).map(drop)), "not a valid name"),
        (
            fails(|doc| {
                let root = tree(doc)?;
                let file = doc.add_file(&AttachedFile::embedded("a/b", ""))?;
                doc.attach_file_in(root, file)
            }),
            "not a valid name",
        ),
        (
            fails(|doc| {
                let root = tree(doc)?;
                doc.add_folder(Some(root), Folder::new("Straße"))?;
                doc.add_folder(Some(root), Folder::new("STRASSE")).map(drop)
            }),
            "twice",
        ),
        (
            fails(|doc| {
                let root = tree(doc)?;
                doc.add_folder(Some(root), Folder::new("a"))?;
                let file = doc.add_file(&AttachedFile::embedded("A", ""))?;
                doc.attach_file_in(root, file)
            }),
            "twice",
        ),
        (
            fails(|doc| {
                tree(doc)?;
                attach(doc, "<7>a.txt");
                Ok(())
            }),
            "missing folder",
        ),
        (
            fails(|doc| {
                let root = tree(doc)?;
                let file = doc.add_file(&AttachedFile::external("a"))?;
                doc.attach_file_in(root, file)
            }),
            "embedded",
        ),
        (
            fails(|doc| {
                let mut other = with_page();
                let root = tree(&mut other)?;
                let second = other.add_folder(Some(root), Folder::new("b"))?;
                tree(doc)?;
                doc.add_folder(Some(second), Folder::new("c")).map(drop)
            }),
            "was not added",
        ),
    ] {
        assert!(message.contains(expected), "{message} / {expected}");
    }
}

fn encrypted(password: &str) -> Vec<u8> {
    let mut doc = with_page();
    doc.set_encryption(Encryption::new(password, "owner").with_random(Random::from_seed(b"test"))).unwrap();
    doc.finish().unwrap()
}

/// A file that says it needs another security handler.
fn encrypted_by(handler: &str, password: &str) -> Vec<u8> {
    let mut data = encrypted(password);
    let at = data.windows(9).position(|w| w == b"/Standard").unwrap();
    data[at + 1..at + 9].copy_from_slice(handler.as_bytes());
    data
}

#[test]
fn wrapper_documents() {
    for password in ["secret", ""] {
        let data = encrypted_by("Acme:Cry", password);
        let mut doc = with_page();
        doc.set_encrypted_payload(&EncryptedPayload::new(data.clone(), "Acme:Cry", date()).with_version("1.0"))
            .unwrap();
        let bytes = doc.finish().unwrap();
        let read = Document::open(&bytes).unwrap();
        assert_eq!(read.check(), []);
        let payload = read.encrypted_payload().unwrap().unwrap();
        assert_eq!((payload.filter.as_str(), payload.version.as_deref()), ("Acme:Cry", Some("1.0")));
        assert_eq!(payload.file.name, "Acme_Cry Protected PDF.pdf");
        assert_eq!(payload.file.relationship, Relationship::EncryptedPayload);
        assert_eq!(payload.file.description.as_deref(), Some("This embedded file is encrypted using Acme:Cry"));
        assert_eq!(read.file_data(&payload.file).unwrap().unwrap(), data);
        let collection = read.collection().unwrap().unwrap();
        assert_eq!(collection.view, CollectionView::Hidden);
        assert_eq!(collection.initial.as_deref(), Some("Acme_Cry Protected PDF.pdf"));
        assert_eq!(read.associated_files(read.catalog()).unwrap(), [payload.file]);
    }
    let plain = with_page().finish().unwrap();
    assert_eq!(Document::open(&plain).unwrap().encrypted_payload().unwrap(), None);
}

/// A file for a security handler that Telchar does not know.
#[test]
fn payload_for_another_security_handler() {
    let data = encrypted_by("AcmeSafe", "x");
    let mut doc = with_page();
    doc.set_encrypted_payload(&EncryptedPayload::new(data, "AcmeSafe", date()).with_description("Ask Acme")).unwrap();
    let bytes = doc.finish().unwrap();
    let read = Document::open(&bytes).unwrap();
    assert_eq!(read.check(), []);
    assert_eq!(read.encrypted_payload().unwrap().unwrap().file.description.as_deref(), Some("Ask Acme"));
}

#[test]
fn wrong_wrappers_are_refused() {
    let payload = || EncryptedPayload::new(encrypted("x"), "Standard", date());
    let plain = with_page().finish().unwrap();
    let set = |doc: &mut DocumentBuilder| doc.set_encrypted_payload(&payload()).map(drop);
    for (message, expected) in [
        (
            fails(|doc| doc.set_encrypted_payload(&EncryptedPayload::new(plain.clone(), "A", date())).map(drop)),
            "shall be encrypted",
        ),
        (fails(|doc| doc.set_encrypted_payload(&EncryptedPayload::new("x", "A", date())).map(drop)), "not a valid PDF"),
        (
            fails(|doc| doc.set_encrypted_payload(&EncryptedPayload::new(encrypted("x"), "", date())).map(drop)),
            "needs the name",
        ),
        (fails(|doc| doc.set_encrypted_payload(&payload().with_version("1.x")).map(drop)), "integers and periods"),
        (
            fails(|doc| doc.set_encrypted_payload(&EncryptedPayload::new(encrypted("x"), "Acme", date())).map(drop)),
            "security handler Standard, not Acme",
        ),
        (
            fails(|doc| {
                set(doc)?;
                set(doc)
            }),
            "another collection",
        ),
        (
            fails(|doc| {
                set(doc)?;
                doc.set_collection(Collection::new()).map(drop)
            }),
            "is fixed",
        ),
        (
            fails(|doc| {
                set(doc)?;
                attach(doc, "a.txt");
                Ok(())
            }),
            "no other attachments",
        ),
        (
            fails(|doc| {
                set(doc)?;
                doc.set_encryption(Encryption::new("a", "b"))
            }),
            "shall not be encrypted",
        ),
        (
            fails(|doc| {
                set(doc)?;
                doc.add_requirement(Requirement::new(RequirementKind::Collection)).map(drop)
            }),
            "should not require",
        ),
    ] {
        assert!(message.contains(expected), "{message} / {expected}");
    }
    let mut old = DocumentBuilder::with_version(Version::PDF_1_7);
    assert!(old.set_encrypted_payload(&payload()).unwrap_err().to_string().contains("PDF 2.0"));
}

/// A hand-made file. Objects 4 to 15 can be given; 1 is the catalog, with
/// these entries, 16 an embedded file and 17 its specification.
fn raw(catalog: &str, specification: &str, objects: &[(u32, &str)]) -> Vec<u8> {
    let object = |source: &str| telchar_syntax::parse_object(source.as_bytes()).unwrap();
    let mut file = FileWriter::new(Version::PDF_2_0);
    let ids: Vec<ObjectId> = (0..17).map(|_| file.reserve()).collect();
    let id = |number: u32| ids[number as usize - 1];
    file.set(id(1), object(&format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"))).unwrap();
    file.set(id(2), object("<</Type/Pages/Kids[3 0 R]/Count 1>>")).unwrap();
    file.set(id(3), object("<</Type/Page/Parent 2 0 R/Resources<<>>/MediaBox[0 0 9 9]>>")).unwrap();
    let embedded = object("<</Type/EmbeddedFile/Subtype/text#2Fplain/Params<</ModDate(D:2026)>>>>");
    let Object::Dictionary(embedded) = embedded else { panic!("a dictionary") };
    let data = if specification.contains("EncryptedPayload") { encrypted("x") } else { b"x".to_vec() };
    file.set(id(16), telchar_syntax::Stream::new(embedded, data)).unwrap();
    let specification = format!("<</Type/Filespec/F(a)/UF(a)/EF<</F 16 0 R>>{specification}>>");
    file.set(id(17), object(&specification)).unwrap();
    for number in 4..16 {
        let source = objects.iter().find(|(n, _)| *n == number).map_or("null", |(_, source)| source);
        file.set(id(number), object(source)).unwrap();
    }
    file.write(&TrailerInfo { root: id(1), info: None }).unwrap()
}

fn problems(bytes: &[u8]) -> Vec<String> {
    let found = Document::open(bytes).unwrap().check();
    found.into_iter().map(|d| format!("{} {}", d.clause, d.message)).collect()
}

const NAMES: &str = "/Names<</EmbeddedFiles<</Names[(a)17 0 R]>>>>";

#[test]
fn diagnostics_of_collections() {
    let check = |collection: &str| problems(&raw(&format!("{NAMES}/Collection{collection}"), "", &[]));
    for (source, expected) in [
        (" 1", "12.3.5 Collection shall be a dictionary"),
        ("<</Type/X>>", "shall be Collection"),
        ("<</D/a>>", "D of the collection"),
        ("<</View/X>>", "View shall be"),
        ("<</View(D)>>", "View shall be"),
        ("<</View/C>>", "shall have a Navigator"),
        ("<</View/C/Navigator<</Layout/Tree>>>>", "indirect reference (Table 153)"),
        ("<</Navigator<</Layout[/Tree/X]>>>>", "12.3.6 Layout shall end"),
        ("<</Navigator<<>>>>", "Layout shall end"),
        ("<</Schema<</a 1>>>>", "field a: a field shall be a dictionary"),
        ("<</Schema<</a<</N(a)>>>>>>", "Subtype shall be one"),
        ("<</Schema<</a<</N(a)/Subtype/X>>>>>>", "Subtype shall be one"),
        ("<</Schema<</a<</Subtype/S>>>>>>", "N shall be"),
        ("<</Schema<</a<</Type/X/Subtype/S/N(a)>>>>>>", "Type shall be CollectionField"),
        ("<</Schema<</a<</Subtype/S/N(a)/O(1)>>>>>>", "O shall be an integer"),
        ("<</Schema<</a<</Subtype/S/N(a)/V 1>>>>>>", "shall be booleans"),
        ("<</Sort<<>>>>", "S of the sort dictionary"),
        ("<</Sort<</S/b>>>>", "sorted by \"b\""),
        ("<</Schema<</a<</Subtype/S/N(a)>>>>/Sort<</S/a/A 1>>>>", "A of the sort dictionary shall be"),
        ("<</Schema<</a<</Subtype/S/N(a)>>>>/Sort<</S/a/A[1]>>>>", "shall contain booleans"),
        ("<</Colors<</Background[0 0]>>>>", "Background shall be three numbers"),
        ("<</Colors<</PrimaryText[0 0 2]>>>>", "PrimaryText shall be three numbers"),
        ("<</Colors<</PrimaryText[0 0 1 2]>>>>", "PrimaryText shall be three numbers"),
        ("<</Split<</Direction/X>>>>", "Direction shall be"),
        ("<</Split<</Direction/H/Position 101>>>>", "Position shall be"),
    ] {
        let found = check(source);
        assert!(found.iter().any(|p| p.contains(expected)), "{source}: {found:?}");
    }
    for source in [
        "<<>>",
        "<</D(missing)>>",
        "<</Schema<</b<</Subtype/S/N(b)/O 2>>/a<</Subtype/Size/N(a)/O 1>>>>/Sort<</S[/a/b]/A[false]>>>>",
        "<</Split<</Direction/N>>>>",
    ] {
        assert_eq!(check(source), Vec::<String>::new(), "{source}");
    }
}

#[test]
fn sorting_rules() {
    let read = |sort: &str| {
        let fields = "/a<</Subtype/S/N(a)/O 2>>/b<</Subtype/S/N(b)/O 1>>/c<</Subtype/S/N(c)>>";
        let bytes = raw(&format!("{NAMES}/Collection<</Schema<<{fields}>>/Sort<<{sort}>>>>"), "", &[]);
        let collection = Document::open(&bytes).unwrap().collection().unwrap().unwrap();
        let keys: Vec<String> = collection.fields.into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["b", "a", "c"]);
        collection.sort.into_iter().map(|(_, ascending)| ascending).collect::<Vec<bool>>()
    };
    assert_eq!(read("/S/a"), [true]);
    assert_eq!(read("/S[/a/b]/A false"), [false, false]);
    assert_eq!(read("/S[/a/b]/A[false]"), [false, true], "missing entries are true");
    assert_eq!(read("/S/a/A[false true]"), [false], "extra entries are ignored");
}

#[test]
fn diagnostics_of_items() {
    let schema = "/Collection<</Schema<</s<</Subtype/S/N(s)>>/d<</Subtype/D/N(d)>>/n<</Subtype/N/N(n)>>\
                  /f<</Subtype/F/N(f)>>>>>>";
    let check = |items: &str| problems(&raw(&format!("{NAMES}{schema}"), "/CI 4 0 R", &[(4, items)]));
    for (items, expected) in [
        ("<</Type/X>>", "shall be CollectionItem"),
        ("<</s 1>>", "7.11.6 file \"a\": the item s has another type"),
        ("<</d(yesterday)>>", "the item d has another type"),
        ("<</n(1)>>", "the item n has another type"),
        ("<</n<</D(1)>>>>", "the item n has another type"),
        ("<</s/Name>>", "the item s shall be"),
        ("<</s<</Type/X/D(a)>>>>", "shall be CollectionSubitem"),
    ] {
        let found = check(items);
        assert!(found.iter().any(|p| p.contains(expected)), "{items}: {found:?}");
    }
    assert_eq!(check("<</s<</P(Re:)>>/d(D:2026)/n 1.5/f(x)/other 3>>"), Vec::<String>::new());
    let direct = problems(&raw(&format!("{NAMES}{schema}"), "/CI<<>>", &[]));
    assert!(direct.iter().any(|p| p.contains("CI of the file")), "{direct:?}");
    let thumb = problems(&raw(NAMES, "/Thumb 3 0 R", &[]));
    assert!(thumb.iter().any(|p| p.contains("12.3.4 Thumb of file")), "{thumb:?}");
}

#[test]
fn diagnostics_of_folders() {
    let root = "<</ID 0/Name(root)/Child 5 0 R>>";
    let first = "<</ID 1/Name(one)/Parent 4 0 R/Next 6 0 R>>";
    let second = "<</ID 2/Name(two)/Parent 4 0 R>>";
    let names = "/Names<</EmbeddedFiles<</Names[(<2>a)17 0 R]>>>>/Collection<</Folders 4 0 R>>";
    let check =
        |root: &str, first: &str, second: &str| problems(&raw(names, "", &[(4, root), (5, first), (6, second)]));
    assert_eq!(check(root, first, second), Vec::<String>::new());
    for (root, first, second, expected) in [
        ("<</ID -1/Name(root)>>", first, second, "ID of folder 4 0 R"),
        ("<</ID 0/Name(root)/Parent 5 0 R/Child 5 0 R>>", first, second, "Parent of folder 4 0 R"),
        ("<</ID 0/Name(root)/Next 5 0 R>>", first, second, "no siblings"),
        ("<</ID 0/Name(root)/Child 5 0 R/Free[2 9]>>", first, second, "Free of the root"),
        ("<</ID 0/Name(root)/Child 5 0 R/Free[9 3]>>", first, second, "Free of the root"),
        ("<</ID 0/Name(root)/Child 5 0 R/Free[3]>>", first, second, "Free of the root"),
        ("<</ID 0/Name(root)/Child 5 0 R/Free 3>>", first, second, "Free of the root"),
        ("<</ID 0/Name(root)/Child<<>>>>", first, second, "Child of folder 4 0 R"),
        ("<</Type/X/ID 0/Name(root)/Child 5 0 R>>", first, second, "shall be Folder"),
        ("<</ID 0/Name(root)>>", first, second, "a folder that does not exist"),
        (root, "<</ID 2/Name(one)/Parent 4 0 R/Next 6 0 R>>", second, "two folders have the ID 2"),
        (root, "<</ID 1/Name(TWO)/Parent 4 0 R/Next 6 0 R>>", second, "contains \"two\" twice"),
        (root, "<</ID 1/Name(a:b)/Parent 4 0 R/Next 6 0 R>>", second, "folder 5 0 R has no valid name"),
        (root, "<</ID 1/Parent 4 0 R/Next 6 0 R>>", second, "folder 5 0 R has no valid name"),
        (root, "<</ID 1/Name(one)/Next 6 0 R>>", second, "Parent of folder 5 0 R"),
        (root, "<</ID 1/Name(one)/Parent 4 0 R/Next 5 0 R>>", second, "in the hierarchy twice"),
        (root, "<</ID 1/Name(one)/Parent 4 0 R/Child 4 0 R>>", second, "in the hierarchy twice"),
        (root, first, "<</ID 2/Name(two)/Parent 4 0 R/ModDate(today)>>", "ModDate of folder 6 0 R"),
        (root, first, "<</ID 2/Name(two)/Parent 4 0 R/Free[3 4]>>", "only the root folder"),
        (root, first, "<</ID 2/Name(two)/Parent 4 0 R/Thumb 3 0 R>>", "Thumb of folder 6 0 R"),
    ] {
        let found = check(root, first, second);
        assert!(found.iter().any(|p| p.contains(expected)), "{expected}: {found:?}");
    }
    let direct = problems(&raw("/Collection<</Folders<<>>>>", "", &[]));
    assert!(direct.iter().any(|p| p.contains("Folders shall be an indirect")), "{direct:?}");
}

#[test]
fn diagnostics_of_wrappers() {
    let specification = "/AFRelationship/EncryptedPayload/EP<</Subtype/Standard>>";
    let collection = "/Collection<</D(a)/View/H>>";
    let good = format!("{NAMES}{collection}/AF[17 0 R]");
    assert_eq!(problems(&raw(&good, specification, &[])), Vec::<String>::new());
    let two = "/Names<</EmbeddedFiles<</Names[(a)17 0 R(b)4 0 R]>>>>";
    for (catalog, specification, expected) in [
        (format!("{NAMES}{collection}"), specification, "shall be in AF"),
        (format!("{collection}/AF[17 0 R]"), specification, "the only attachment"),
        (format!("{two}{collection}/AF[17 0 R]"), specification, "the only attachment"),
        (format!("{NAMES}/AF[17 0 R]"), specification, "View H"),
        (format!("{NAMES}/Collection<</D(a)>>/AF[17 0 R]"), specification, "View H"),
        (format!("{NAMES}/Collection<</D(b)/View/H>>/AF[17 0 R]"), specification, "View H"),
        (good.clone(), "/AFRelationship/EncryptedPayload/EP<<>>", "shall have a Subtype"),
        (good.clone(), "/AFRelationship/EncryptedPayload/EP<</Subtype/A/Version/x>>", "integers and periods"),
        (good.clone(), "/AFRelationship/EncryptedPayload", "EP"),
        (
            good.clone(),
            "/AFRelationship/EncryptedPayload/EP<</Subtype/Acme>>",
            "handler Standard, but its Subtype is Acme",
        ),
    ] {
        let found = problems(&raw(&catalog, specification, &[(4, "<</Type/Filespec/F(b)/UF(b)/EF<</F 16 0 R>>>>")]));
        assert!(found.iter().any(|p| p.contains(expected)), "{expected}: {found:?}");
    }
}
