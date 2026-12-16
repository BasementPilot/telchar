#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Linearized documents (ISO 32000-2 Annex F).

use telchar_document::{
    AttachedFile, Destination, Document, DocumentBuilder, Element, Encryption, EncryptionAlgorithm, ImageSource, Layer,
    Link, Metadata, OutlineItem, PageBuilder, PageLabel, Rect, StandardType, Target, XrefMode,
};
use telchar_file::{IncrementalUpdate, PdfFile, Version, check_file};
use telchar_images::{ColorSpace, Image};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, PdfString, Stream};

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");

const MODES: [XrefMode; 3] = [XrefMode::Table, XrefMode::Stream, XrefMode::ObjectStreams];

/// Text in a shared font, an image of every page, one for even and one for
/// all pages, links, an outline, attachments, layers, structure and labels.
fn sample(pages: usize) -> DocumentBuilder {
    let mut doc = DocumentBuilder::new();
    doc.set_metadata(&Metadata { title: Some("Linearisiert".into()), ..Metadata::default() }).unwrap();
    let font = doc.add_font(FONT).unwrap();
    let mut image = |value: u8| {
        let samples = (0..=255u8).map(|i| i.wrapping_mul(value)).collect();
        doc.add_image(&ImageSource::Raw(Image::new(16, 16, ColorSpace::Gray, 8, samples).unwrap())).unwrap()
    };
    let (all, even) = (image(1), image(3));
    let own: Vec<ObjectId> = (0..pages).map(|i| image((i % 250) as u8 + 5)).collect();
    let root = doc.add_element(None, StandardType::Document).unwrap();
    let layer = doc.add_layer(Layer::new("Images")).unwrap();
    let file = doc.add_file(&AttachedFile::embedded("a.txt", vec![b'a'; 5000])).unwrap();
    doc.attach_file("a", file).unwrap();
    for (index, own) in own.into_iter().enumerate() {
        let mut page = PageBuilder::new(Rect::from_size(200.0, 300.0));
        let paragraph = doc.add_element(Some(root), StandardType::P).unwrap();
        page.begin_tag(&mut doc, paragraph).unwrap();
        page.draw_text(&mut doc, font, 12.0, 10.0, 200.0, &format!("Seite {index}")).unwrap();
        page.end_tag();
        let figure = doc.add_element(Some(root), Element::new(StandardType::Figure).with_alt("x")).unwrap();
        page.begin_tag(&mut doc, figure).unwrap().begin_layer(layer);
        page.draw_image(all, 10.0, 10.0, 50.0, 50.0).draw_image(own, 10.0, 70.0, 50.0, 50.0);
        if index % 2 == 0 {
            page.draw_image(even, 70.0, 10.0, 50.0, 50.0);
        }
        page.end_layer().end_tag();
        let link = Link::new(
            Rect::new(10.0, 200.0, 60.0, 212.0),
            Target::Destination(Destination::page_top((index + 1) % pages, 300.0)),
        );
        let element = doc.add_element(Some(paragraph), StandardType::Link).unwrap();
        page.add_tagged_link(&mut doc, element, link.with_contents("next")).unwrap();
        doc.add_page(page).unwrap();
    }
    let item = |i: usize| OutlineItem::new(format!("Seite {i}"), Target::Destination(Destination::page_top(i, 300.0)));
    doc.set_outline((0..pages).map(|i| item(i).with_child(item(i))).collect());
    doc.add_named_destination("ende", Destination::page_top(pages - 1, 300.0));
    doc.add_page_labels(0, PageLabel { style: None, prefix: Some("S".into()), start: 1 });
    doc
}

/// What a reader sees of a document, without object numbers.
fn view(bytes: &[u8], password: &str) -> Vec<String> {
    let doc = Document::open_with_password(bytes, password).unwrap();
    assert_eq!(doc.check(), vec![]);
    let mut out = Vec::new();
    for page in doc.pages().unwrap() {
        out.push(String::from_utf8_lossy(&doc.page_content(&page).unwrap()).into_owned());
        out.push(describe(&doc, &page.resources.clone().into(), 0));
        out.push(format!("{:?}", page.dict.get("MediaBox")));
    }
    for (name, file) in doc.attachments().unwrap() {
        out.push(format!("{name} {:?}", doc.file_data(&file).unwrap().unwrap().len()));
    }
    let outline = doc.catalog().get("Outlines").cloned();
    out.push(outline.map(|o| describe(&doc, &o, 0)).unwrap_or_default());
    out.push(format!("{:?}", doc.named_destinations().unwrap().len()));
    out
}

/// An object with the objects it refers to.
fn describe(doc: &Document<'_>, object: &Object, depth: usize) -> String {
    if depth > 6 {
        return String::new();
    }
    match object {
        Object::Reference(id) => match doc.file().get(*id).unwrap() {
            Some(body) => match (body.dictionary(), body.as_stream()) {
                (Some(d), Some(s)) => format!("{} {}", describe(doc, &d.clone().into(), depth + 1), s.data.len()),
                (Some(d), None) if d.has_type("Page") => "page".into(),
                (Some(d), None) => describe(doc, &d.clone().into(), depth + 1),
                (None, _) => describe(doc, &doc.file().resolve(object).unwrap(), depth + 1),
            },
            None => "null".into(),
        },
        Object::Array(items) => items.iter().map(|o| describe(doc, o, depth + 1) + ",").collect(),
        Object::Dictionary(d) => d.iter().map(|(k, v)| format!("{k:?}:{} ", describe(doc, v, depth + 1))).collect(),
        other => format!("{other:?}"),
    }
}

#[test]
fn same_document() {
    for pages in [1, 2, 5] {
        let expected = view(&sample(pages).finish().unwrap(), "");
        for mode in MODES {
            for open in [None, Some(pages - 1)] {
                let mut doc = sample(pages);
                doc.set_xref_mode(mode).unwrap();
                doc.set_linearized(true);
                if open.is_some() {
                    // A named destination.
                    doc.set_open_action(Target::Named("ende".into()));
                }
                let bytes = doc.finish().unwrap();
                let file = PdfFile::parse(&bytes).unwrap();
                assert!(file.is_linearized());
                let parameters = file.linearization().unwrap();
                assert_eq!(parameters.pages, pages as u64);
                assert_eq!(parameters.first_page, open.unwrap_or(0) as u64, "{mode:?}");
                assert_eq!(view(&bytes, ""), expected, "{pages} {mode:?}");
                let page = Document::open(&bytes).unwrap().pages().unwrap()[open.unwrap_or(0)].id;
                assert_eq!(page.number, parameters.first_page_object);
            }
        }
    }
}

#[test]
fn output_is_reproducible() {
    let write = || {
        let mut doc = sample(3);
        doc.set_linearized(true);
        doc.finish().unwrap()
    };
    assert_eq!(write(), write());
}

#[test]
fn many_pages() {
    let mut doc = sample(300);
    doc.set_xref_mode(XrefMode::ObjectStreams).unwrap();
    doc.set_linearized(true);
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    assert_eq!(doc.pages().unwrap().len(), 300);
}

#[test]
fn encrypted() {
    let expected = view(&sample(3).finish().unwrap(), "");
    for mode in MODES {
        for algorithm in [EncryptionAlgorithm::Aes256Cbc, EncryptionAlgorithm::Aes256Gcm] {
            for files_only in [false, true] {
                let mut doc = sample(3);
                doc.set_xref_mode(mode).unwrap();
                doc.set_linearized(true);
                let mut encryption = Encryption::new("user", "owner").with_algorithm(algorithm).with_mac();
                if files_only {
                    encryption = Encryption::new("user", "owner").with_algorithm(algorithm).with_only_embedded_files();
                }
                doc.set_encryption(encryption).unwrap();
                let bytes = doc.finish().unwrap();
                let file = PdfFile::parse_with_password(&bytes, "user").unwrap();
                assert!(file.is_linearized());
                assert!(matches!((files_only, file.verify_mac()), (false, Some(Ok(()))) | (true, None)));
                assert_eq!(view(&bytes, "user").len(), expected.len());
                let content = |bytes, password| {
                    let doc = Document::open_with_password(bytes, password).unwrap();
                    doc.pages().unwrap().iter().map(|p| doc.page_content(p).unwrap()).collect::<Vec<_>>()
                };
                assert_eq!(content(&bytes, "user"), content(&sample(3).finish().unwrap(), ""));
            }
        }
    }
}

#[test]
fn updates_make_an_ordinary_file() {
    let mut doc = sample(2);
    doc.set_linearized(true);
    let bytes = doc.finish().unwrap();
    let file = PdfFile::parse(&bytes).unwrap();
    let mut update = IncrementalUpdate::new(&file);
    update.add(Dictionary::new());
    let updated = update.write().unwrap();
    let file = PdfFile::parse(&updated).unwrap();
    assert!(!file.is_linearized() && file.linearization().is_some());
    assert_eq!(Document::open(&updated).unwrap().check(), vec![]);
    assert!(file.revision(bytes.len()).unwrap().is_linearized());
    let mut doc = sample(2);
    doc.set_linearized(false);
    assert!(PdfFile::parse(&doc.finish().unwrap()).unwrap().linearization().is_none());
}

#[test]
fn outlines_at_the_beginning() {
    let mut doc = sample(3);
    doc.set_linearized(true);
    doc.set_catalog_entry("PageMode", Object::name("UseOutlines")).unwrap();
    let bytes = doc.finish().unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(doc.check(), vec![]);
    let end = doc.file().linearization().unwrap().first_page_end;
    let outline = doc.catalog().get_reference("Outlines").unwrap();
    let place = |id: ObjectId| match doc.file().xref()[&id.number] {
        telchar_file::XrefEntry::InUse { offset, .. } => offset,
        _ => 0,
    };
    let items = doc.file().get_dictionary(outline).unwrap();
    assert!(place(outline) < end && place(items.get_reference("Last").unwrap()) < end);
}

/// Pages with inherited attributes, odd references, and old versions.
#[test]
fn unusual_structures() {
    let build = |version, change: &dyn Fn(&mut telchar_file::FileWriter, &mut Dictionary, &mut Vec<Dictionary>)| {
        let mut file = telchar_file::FileWriter::new(version);
        file.set_linearized(true);
        let (root, tree, left) = (file.reserve(), file.reserve(), file.reserve());
        let pages: Vec<ObjectId> = (0..3).map(|_| file.reserve()).collect();
        let mut dictionaries: Vec<Dictionary> = pages
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let parent = if i < 2 { left } else { tree };
                Dictionary::new().with("Type", Object::name("Page")).with("Parent", parent)
            })
            .collect();
        let mut catalog = Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", tree);
        change(&mut file, &mut catalog, &mut dictionaries);
        for (id, d) in pages.iter().zip(dictionaries) {
            file.set(*id, d).unwrap();
        }
        let node = |kids: Vec<Object>, count: i64| {
            Dictionary::new().with("Type", Object::name("Pages")).with("Kids", Object::Array(kids)).with("Count", count)
        };
        let box_ = Rect::from_size(50.0, 60.0).to_object();
        file.set(left, node(vec![pages[0].into(), pages[1].into()], 2).with("Parent", tree).with("Rotate", 90))
            .unwrap();
        let top =
            node(vec![left.into(), pages[2].into()], 3).with("MediaBox", box_).with("Resources", Dictionary::new());
        file.set(tree, top).unwrap();
        file.set(root, catalog).unwrap();
        file.write(&telchar_file::TrailerInfo { root, info: None })
    };
    for version in [Version::PDF_2_0, Version { major: 1, minor: 2 }] {
        let bytes = build(version, &|_, _, _| {}).unwrap();
        let doc = Document::open(&bytes).unwrap();
        let diagnostics = doc.check();
        assert_eq!(diagnostics, vec![]);
        let pages = doc.pages().unwrap();
        assert_eq!(pages[1].dict.get_integer("Rotate"), Some(90), "the page has the inherited attributes itself");
        assert!(pages[1].dict.contains_key("MediaBox") && !pages[2].dict.contains_key("Rotate"));
    }
    // Cycles, missing objects and objects without use.
    let bytes = build(Version::PDF_2_0, &|file, catalog, pages| {
        let cycle = file.reserve();
        file.set(cycle, Dictionary::new().with("Self", cycle)).unwrap();
        pages[1].set("PieceInfo", cycle);
        pages[2].set("PieceInfo", cycle);
        pages[2].set("Metadata", ObjectId { number: 500, generation: 0 });
        let unused = file.add(Dictionary::new());
        file.add(Object::Reference(unused));
        catalog
            .set("OpenAction", Object::Array(vec![ObjectId { number: 6, generation: 0 }.into(), Object::name("Fit")]));
    })
    .unwrap();
    let doc = Document::open(&bytes).unwrap();
    assert_eq!(check_file(doc.file()), vec![]);
    assert_eq!(doc.file().linearization().unwrap().first_page, 2);
    assert_eq!(doc.pages().unwrap()[2].dict.get("Metadata"), None, "null is the same as no entry");

    let mut empty = DocumentBuilder::new();
    empty.set_linearized(true);
    assert!(empty.finish().is_err(), "there is no first page");
}

/// Random objects that refer to each other, without any order.
#[test]
fn random_documents() {
    let mut state = 0x2026_1215_u64;
    let mut random = move |limit: usize| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize % limit
    };
    for round in 0..150 {
        let mut doc = DocumentBuilder::new();
        doc.set_linearized(true);
        doc.set_xref_mode(MODES[round % 3]).unwrap();
        let objects: Vec<ObjectId> = (0..1 + random(30)).map(|_| doc.reserve()).collect();
        for &id in &objects {
            let targets = (0..random(4)).map(|_| objects[random(objects.len())].into()).collect();
            let dict = Dictionary::new().with("Links", Object::Array(targets));
            if random(3) == 0 {
                doc.set_object(id, telchar_syntax::Stream::new(dict, vec![7; random(300)])).unwrap();
            } else {
                doc.set_object(id, dict).unwrap();
            }
        }
        for _ in 0..1 + random(6) {
            let mut page = PageBuilder::new(Rect::from_size(10.0, 10.0));
            for _ in 0..random(4) {
                page.add_xobject(objects[random(objects.len())]);
            }
            doc.add_page(page).unwrap();
        }
        doc.set_catalog_entry("PieceInfo", objects[random(objects.len())]).unwrap();
        let bytes = doc.finish().unwrap();
        let file = PdfFile::parse(&bytes).unwrap();
        assert!(file.is_linearized());
        assert_eq!(check_file(&file), vec![], "round {round}");
    }
}

#[test]
fn diagnostics() {
    let mut doc = sample(4);
    doc.set_linearized(true);
    let bytes = doc.finish().unwrap();
    let find = |text: &str| bytes.windows(text.len()).position(|w| w == text.as_bytes()).unwrap();
    let messages = |bytes: &[u8]| -> Vec<String> {
        check_file(&PdfFile::parse(bytes).unwrap()).iter().map(ToString::to_string).collect()
    };
    assert!(messages(&bytes).is_empty());
    // Change one digit of each parameter. All numbers have several digits,
    // except N.
    for (key, text) in [
        ("/H [", "hint tables cannot be checked"),
        ("/O ", "O is not the object number"),
        ("/E ", "E is not the end"),
        ("/N ", "N is"),
        ("/T ", "T is not"),
    ] {
        let mut changed = bytes.clone();
        let at = find(key) + key.len();
        changed[at] = if changed[at] == b'1' { b'2' } else { b'1' };
        let found = messages(&changed);
        assert!(found.iter().any(|m| m.contains(text)), "{key}: {found:?}");
    }
    let mut changed = bytes.clone();
    changed[find("/L ") + 3] ^= 1;
    let file = PdfFile::parse(&changed).unwrap();
    assert!(!file.is_linearized());
    assert_eq!(check_file(&file), vec![], "a file with another length is an ordinary file");
}

/// Hint tables with any wrong bit do not cause panics, and wrong locations
/// are found.
#[test]
fn damaged_hint_tables() {
    let mut doc = sample(4);
    doc.set_linearized(true);
    let bytes = doc.finish().unwrap();
    let file = PdfFile::parse(&bytes).unwrap();
    let (at, length) = file.linearization().unwrap().hints;
    let (at, end) = (at as usize, (at + length) as usize);
    let number = *file.xref().keys().next_back().unwrap();
    let id = ObjectId { number, generation: 0 };
    let Some(telchar_syntax::IndirectBody::Stream(stream)) = file.get(id).unwrap() else { panic!() };
    let data = telchar_filters::decode_stream(&stream, &telchar_filters::DecodeLimits::default()).unwrap();
    let shared = stream.dict.get_integer("S").unwrap() as usize;
    let outline = stream.dict.get_integer("O").unwrap() as usize;
    let (mut checked, mut missed) = (0, Vec::new());
    for bit in 0..outline * 8 {
        let mut changed = data.clone();
        changed[bit / 8] ^= 0x80 >> (bit % 8);
        let mut dict = stream.dict.clone();
        dict.remove(b"Filter");
        let mut object = Vec::new();
        let body = telchar_filters::flate_stream(dict, &changed).into();
        telchar_syntax::write_indirect_object(&mut object, &telchar_syntax::IndirectObject { id, body }).unwrap();
        if object.len() > end - at {
            continue;
        }
        object.resize(end - at, b' ');
        let mut damaged = bytes.clone();
        damaged[at..end].copy_from_slice(&object);
        checked += 1;
        if check_file(&PdfFile::parse(&damaged).unwrap()).is_empty() {
            missed.push(bit / 8);
        }
    }
    assert!(checked > 100, "{checked}");
    // Everything that states the place of an object is found to be wrong.
    // Nothing contradicts other positions of first references (the
    // denominator is at 35) and the unused bits after each item. No shared
    // objects are outside of the first page, so the first 8 bytes of the
    // second table have no meaning.
    let places = |byte: usize| byte < 33 || (shared + 8..shared + 17).contains(&byte);
    assert!(!missed.iter().any(|&b| places(b)), "{missed:?} {shared}");
}

/// Four pages with two articles, thumbnail images and renditions.
fn with_all_tables(mode: XrefMode, overflow: bool) -> Vec<u8> {
    let mut file = telchar_file::FileWriter::new(Version::PDF_2_0);
    file.set_linearized(true);
    file.set_hint_overflow(overflow);
    file.set_xref_mode(mode).unwrap();
    let (root, tree) = (file.reserve(), file.reserve());
    let pages: Vec<ObjectId> = (0..4).map(|_| file.reserve()).collect();
    let typed = |name: &'static str| Dictionary::new().with("Type", Object::name(name));
    let list = |ids: &[ObjectId]| Object::Array(ids.iter().map(|&id| id.into()).collect());

    // An article over pages 0, 2 and 2, and one on page 3. The beads have no
    // T, the pages no B, and one information dictionary is direct.
    let threads: Vec<ObjectId> = (0..2).map(|_| file.reserve()).collect();
    for (thread, places) in threads.iter().zip([vec![0, 2, 2], vec![3]]) {
        let beads: Vec<ObjectId> = places.iter().map(|_| file.reserve()).collect();
        for (i, page) in places.iter().enumerate() {
            let (next, previous) = (beads[(i + 1) % beads.len()], beads[(i + beads.len() - 1) % beads.len()]);
            let bead = typed("Bead").with("P", pages[*page]).with("N", next).with("V", previous);
            file.set(beads[i], bead.with("R", Rect::from_size(5.0, 5.0).to_object())).unwrap();
        }
        let info = Dictionary::new().with("Title", PdfString::literal(b"Article"));
        let info = if places.len() > 1 { file.add(info).into() } else { Object::from(info) };
        file.set(*thread, typed("Thread").with("F", beads[0]).with("I", info)).unwrap();
    }

    // Images of pages 1 and 3 share a colour space; page 2 uses that of page
    // 1 again, and the contents of page 3 paint its image.
    let colors = file.add(Object::Array(vec![
        Object::name("Indexed"),
        Object::name("DeviceGray"),
        1.into(),
        PdfString::hex(vec![0, 255]).into(),
    ]));
    let mut image = |size: usize| {
        let d = typed("XObject").with("Subtype", Object::name("Image")).with("Width", 8).with("Height", size);
        file.add(Stream::new(d.with("ColorSpace", colors).with("BitsPerComponent", 1), vec![0x55; size]))
    };
    let images = [image(8), image(3)];
    let rendition = |file: &mut telchar_file::FileWriter, name: &[u8]| {
        file.add(typed("Rendition").with("S", Object::name("MR")).with("N", PdfString::literal(name)))
    };
    let (used, unused) = (rendition(&mut file, b"used"), rendition(&mut file, b"unused"));
    for (index, page) in pages.iter().enumerate() {
        let mut d = typed("Page").with("Parent", tree).with("MediaBox", Rect::from_size(50.0, 60.0).to_object());
        let mut resources = Dictionary::new();
        match index {
            1 | 2 => d.set("Thumb", images[0]),
            3 => {
                d.set("Thumb", images[1]);
                resources.set("XObject", Dictionary::new().with("Im", images[1]));
                d.set("Contents", file.add(Stream::new(Dictionary::new(), b"q 9 0 0 9 0 0 cm /Im Do Q".to_vec())));
            }
            _ => {}
        }
        if index < 2 {
            let action = Dictionary::new().with("S", Object::name("Rendition")).with("R", used).with("OP", 0);
            d.set("AA", Dictionary::new().with("O", action));
        }
        file.set(*page, d.with("Resources", resources)).unwrap();
    }
    let names = Object::Array(vec![
        PdfString::literal(b"a").into(),
        used.into(),
        PdfString::literal(b"b").into(),
        unused.into(),
    ]);
    let names = file.add(Dictionary::new().with("Names", names));
    file.set(tree, typed("Pages").with("Kids", list(&pages)).with("Count", 4)).unwrap();
    let catalog = typed("Catalog")
        .with("Pages", tree)
        .with("Threads", list(&threads))
        .with("Names", Dictionary::new().with("Renditions", names))
        .with("AcroForm", Dictionary::new().with("Fields", Object::Array(Vec::new())));
    file.set(root, catalog).unwrap();
    file.write(&telchar_file::TrailerInfo { root, info: None }).unwrap()
}

#[test]
fn threads_thumbnails_and_renditions() {
    for mode in MODES {
        for overflow in [false, true] {
            let bytes = with_all_tables(mode, overflow);
            let doc = Document::open(&bytes).unwrap();
            let file = doc.file();
            assert!(file.is_linearized());
            assert_eq!(check_file(file), vec![], "{mode:?} {overflow}");
            let parameters = file.linearization().unwrap();
            assert_eq!(parameters.overflow_hints.is_some(), overflow);
            let (at, _) = parameters.hints;
            let Some(number) = file.xref().iter().find_map(|(n, e)| match e {
                telchar_file::XrefEntry::InUse { offset, .. } if *offset == at => Some(*n),
                _ => None,
            }) else {
                panic!()
            };
            let hints = file.stream_dictionary(ObjectId { number, generation: 0 }).unwrap().unwrap();
            for key in ["S", "T", "A", "R", "V"] {
                assert!(hints.contains_key(key), "{key}");
            }
            // Beads lead to the thread, pages to their beads.
            let pages = doc.pages().unwrap();
            let beads: Vec<usize> = pages.iter().map(|p| p.dict.get_array("B").map_or(0, <[Object]>::len)).collect();
            assert_eq!(beads, [1, 0, 2, 1]);
            let bead = pages[3].dict.get_array("B").unwrap()[0].as_reference().unwrap();
            let thread = file.get_dictionary(bead).unwrap().get_reference("T").unwrap();
            assert!(file.get_dictionary(thread).unwrap().get_reference("I").is_some());
            // Every thumbnail image is an object of its own, with the same contents.
            let thumbs: Vec<_> = pages.iter().filter_map(|p| p.dict.get_reference("Thumb")).collect();
            assert!(thumbs.len() == 3 && thumbs[0] != thumbs[1]);
            let data = |id| match file.get(id).unwrap() {
                Some(IndirectBody::Stream(s)) => s.data.clone(),
                other => panic!("{other:?}"),
            };
            assert_eq!(data(thumbs[0]), data(thumbs[1]));
            assert_eq!(data(thumbs[2]).len(), 3);
        }
    }
    // A document without such tables has nothing for a second stream.
    let mut doc = DocumentBuilder::new();
    doc.add_page(PageBuilder::new(Rect::from_size(10.0, 10.0))).unwrap();
    doc.set_linearized(true);
    doc.set_hint_overflow(true);
    let bytes = doc.finish().unwrap();
    let file = PdfFile::parse(&bytes).unwrap();
    assert!(file.linearization().unwrap().overflow_hints.is_none());
    assert_eq!(check_file(&file), vec![]);
}

#[test]
fn overflow_with_encryption() {
    let expected = view(&sample(3).finish().unwrap(), "");
    for mode in MODES {
        let mut doc = sample(3);
        doc.set_xref_mode(mode).unwrap();
        doc.set_linearized(true);
        doc.set_hint_overflow(true);
        doc.set_encryption(Encryption::new("user", "owner").with_mac()).unwrap();
        let bytes = doc.finish().unwrap();
        let file = PdfFile::parse_with_password(&bytes, "user").unwrap();
        assert!(file.is_linearized() && file.linearization().unwrap().overflow_hints.is_some());
        assert!(matches!(file.verify_mac(), Some(Ok(()))));
        assert_eq!(view(&bytes, "user").len(), expected.len());
    }
}

/// Changes of every byte of the tables for the document.
#[test]
fn damaged_document_tables() {
    let bytes = with_all_tables(XrefMode::Table, true);
    let file = PdfFile::parse(&bytes).unwrap();
    let (at, length) = file.linearization().unwrap().overflow_hints.unwrap();
    let (at, end) = (at as usize, (at + length) as usize);
    let id = ObjectId { number: *file.xref().keys().next_back().unwrap(), generation: 0 };
    let Some(IndirectBody::Stream(stream)) = file.get(id).unwrap() else { panic!() };
    let data = telchar_filters::decode_stream(&stream, &telchar_filters::DecodeLimits::default()).unwrap();
    let (mut checked, mut found) = (0, 0);
    for bit in 0..data.len() * 8 {
        let mut changed = data.clone();
        changed[bit / 8] ^= 1 << (bit % 8);
        let mut object = Vec::new();
        let body = telchar_filters::flate_stream(Dictionary::new(), &changed).into();
        telchar_syntax::write_indirect_object(&mut object, &telchar_syntax::IndirectObject { id, body }).unwrap();
        if object.len() > end - at {
            continue;
        }
        object.resize(end - at, b' ');
        let mut damaged = bytes.clone();
        damaged[at..end].copy_from_slice(&object);
        let messages = check_file(&PdfFile::parse(&damaged).unwrap());
        checked += 1;
        found += usize::from(messages.iter().any(|m| m.to_string().contains("hint table")));
    }
    // The rest is in groups without objects, and in unused bits.
    assert!(checked > 100 && found * 10 > checked * 7, "{found} of {checked}");
}
