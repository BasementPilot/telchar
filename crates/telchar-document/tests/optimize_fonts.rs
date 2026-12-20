//! Fonts with only the glyphs in use (ADR 0050).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use telchar_document::{Document, DocumentBuilder, Field, OptimizeOptions, Optimized, PageBuilder, Rect, TextField};
use telchar_document::{TextStyle, Widget};
use telchar_fonts::{EmbeddedProgram, Font, subset};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId};

type Part = (String, Vec<u8>);

/// A file with these objects, whose numbers start at 1. The first one is the
/// catalog. Those with data are streams.
fn pdf(objects: &[Part]) -> Vec<u8> {
    let mut out = [&b"%PDF-1.7\n%"[..], &[200; 4], b"\n"].concat();
    let mut offsets = Vec::new();
    for (i, (entries, data)) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        if data.is_empty() {
            out.extend(entries.bytes());
        } else {
            out.extend(format!("<<{entries}/Length {}>>stream\n", data.len()).bytes());
            out.extend(data);
            out.extend(b"\nendstream");
        }
        out.extend(b"\nendobj\n");
    }
    let (start, size) = (out.len(), objects.len() + 1);
    out.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n").bytes());
    out
}

fn object(text: impl Into<String>) -> Part {
    (text.into(), Vec::new())
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../tests/fixtures/fonts/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// One page (object 3) with the font `/F` (object 5), this content, and more
/// objects from 5 on. `more` are entries of the catalog.
fn page(catalog: &str, content: &str, objects: Vec<Part>) -> Vec<u8> {
    let mut all = vec![
        object(format!("<</Type/Catalog/Pages 2 0 R{catalog}>>")),
        object("<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 300 300]>>"),
        object("<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>"),
        (String::new(), content.into()),
    ];
    all.extend(objects);
    pdf(&all)
}

fn descriptor(name: &str, flags: u32, file: &str) -> Part {
    object(format!(
        "<</Type/FontDescriptor/FontName/{name}/Flags {flags}/FontBBox[0 0 1000 1000]/ItalicAngle 0/Ascent 800\
         /Descent -200/CapHeight 700/StemV 80/{file}>>"
    ))
}

fn widths(font: &Font, text: impl Iterator<Item = char>) -> String {
    text.map(|c| format!("{} ", font.advance(font.glyph_index(c).unwrap_or(0)))).collect()
}

/// A simple TrueType font (objects 5 to 7).
fn simple(content: &str) -> (Font, Vec<u8>) {
    let font = Font::parse(fixture("TelcharTestMarks.ttf")).unwrap();
    let widths = widths(&font, (b'a'..=b'x').map(char::from));
    let dict = format!(
        "<</Type/Font/Subtype/TrueType/BaseFont/Test/Encoding/WinAnsiEncoding/FirstChar 97/LastChar 120/Widths[{widths}]\
         /FontDescriptor 6 0 R>>"
    );
    let program = fixture("TelcharTestMarks.ttf");
    let parts = vec![object(dict), descriptor("Test", 32, "FontFile2 7 0 R"), (String::new(), program)];
    (font, page("", content, parts))
}

fn optimize(bytes: &[u8], options: &OptimizeOptions) -> Optimized {
    let old = Document::open(bytes).unwrap();
    let result = old.optimize(options).unwrap();
    let new = Document::open(&result.pdf).unwrap();
    assert_eq!(new.check(), vec![]);
    let text =
        |doc: &Document<'_>| doc.pages().unwrap().iter().map(|p| doc.page_text(p).unwrap().text()).collect::<String>();
    assert_eq!(text(&old), text(&new));
    result
}

fn dictionaries(bytes: &[u8], key: &str) -> Vec<Dictionary> {
    let doc = Document::open(bytes).unwrap();
    let dict = |id| match doc.file().get(id).unwrap() {
        Some(IndirectBody::Object(Object::Dictionary(dict))) if dict.contains_key(key) => Some(dict),
        _ => None,
    };
    doc.file().object_ids().filter_map(dict).collect()
}

fn data(bytes: &[u8], id: ObjectId) -> Vec<u8> {
    let doc = Document::open(bytes).unwrap();
    let Some(IndirectBody::Stream(stream)) = doc.file().get(id).unwrap() else { panic!() };
    doc.stream_data(&stream).unwrap()
}

/// The only font program.
fn program(bytes: &[u8], key: &str) -> (Dictionary, EmbeddedProgram) {
    let descriptors = dictionaries(bytes, key);
    let ids: BTreeSet<ObjectId> = descriptors.iter().map(|d| d.get_reference(key).unwrap()).collect();
    assert_eq!(ids.len(), 1);
    let program = data(bytes, *ids.first().unwrap());
    (descriptors[0].clone(), EmbeddedProgram::parse(&program).unwrap())
}

fn name(dict: &Dictionary, key: &str) -> String {
    String::from_utf8(dict.get_name(key).unwrap().as_bytes().to_vec()).unwrap()
}

#[test]
fn simple_truetype_fonts() {
    let (font, bytes) = simple("BT /F 20 Tf 20 100 Td (ab) Tj ET");
    let result = optimize(&bytes, &OptimizeOptions::new());
    assert_eq!((result.subset_fonts, result.merged_fonts), (1, 0));
    let (descriptor, new) = program(&result.pdf, "FontFile2");
    // The tag is the same in both dictionaries (9.9.2).
    let tagged = name(&descriptor, "FontName");
    assert!(tagged.ends_with("+Test") && tagged.len() == 11, "{tagged}");
    assert_eq!(name(&dictionaries(&result.pdf, "BaseFont")[0], "BaseFont"), tagged);
    // The glyphs keep their numbers, and the others have no codes.
    let map = new.subtable(3, 1).unwrap();
    assert_eq!(map.get(&97).copied(), font.glyph_index('a'));
    assert!(map.contains_key(&98) && !map.contains_key(&100));
    assert!(new.num_glyphs() <= font.num_glyphs());
    // The same again.
    assert_eq!(optimize(&bytes, &OptimizeOptions::new()), result);
}

#[test]
fn fonts_can_stay_whole() {
    let content = "BT /F 20 Tf 20 100 Td (ab) Tj ET";
    let (font, bytes) = simple(content);
    let is_whole = |bytes: &[u8], options: &OptimizeOptions| {
        let result = optimize(bytes, options);
        assert_eq!(result.subset_fonts, 0);
        let (descriptor, program) = program(&result.pdf, "FontFile2");
        assert_eq!(name(&descriptor, "FontName"), "Test");
        assert_eq!(program.num_glyphs(), font.num_glyphs());
    };
    is_whole(&bytes, &OptimizeOptions::new().keep_fonts());

    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Type/Catalog/Pages 2 0 R"));
    let program = fixture("TelcharTestMarks.ttf");
    let widths = widths(&font, (b'a'..=b'x').map(char::from));
    let parts = || {
        let dict = format!(
            "<</Type/Font/Subtype/TrueType/BaseFont/Test/Encoding/WinAnsiEncoding/FirstChar 97/LastChar 120\
             /Widths[{widths}]/FontDescriptor 6 0 R>>"
        );
        vec![object(dict), descriptor("Test", 32, "FontFile2 7 0 R"), (String::new(), program.clone())]
    };
    // Somebody can type with the fonts of a form.
    let form = "/AcroForm<</Fields[]/DR<</Font<</F 5 0 R>>>>/DA(/F 0 Tf)>>";
    is_whole(&page(form, content, parts()), &OptimizeOptions::new());
    // Content of which no page knows.
    let mut more = parts();
    more.push((
        "/Type/XObject/Subtype/Form/BBox[0 0 9 9]/Resources<</Font<</F 5 0 R>>>>".into(),
        b"BT /F 9 Tf (x) Tj ET".to_vec(),
    ));
    let private = "/PieceInfo<</X<</LastModified(D:2026)/Private 8 0 R>>>>";
    is_whole(&page(private, content, more.clone()), &OptimizeOptions::new());
    let result = optimize(&page(private, content, more), &OptimizeOptions::new().discard_private_data());
    assert_eq!(result.subset_fonts, 1);
}

#[test]
fn damaged_fonts_stay() {
    let (_, bytes) = simple("BT /F 20 Tf 20 100 Td (ab) Tj ET");
    let program = fixture("TelcharTestMarks.ttf");
    let at = bytes.windows(program.len()).position(|w| w == program).unwrap();
    // Without a length for glyf, the glyphs are beyond its end.
    let table = program.windows(4).position(|w| w == b"glyf").unwrap();
    let mut damaged = bytes;
    damaged[at + table + 12..at + table + 16].fill(0);
    let result = Document::open(&damaged).unwrap().optimize(&OptimizeOptions::new()).unwrap();
    assert_eq!(result.subset_fonts, 0);
}

#[test]
fn cff_programs() {
    let font = Font::parse(fixture("TelcharTestCFF.otf")).unwrap();
    let cff = font.table(b"CFF ").unwrap().to_vec();
    let widths = widths(&font, "AB".chars());
    let dict = format!(
        "<</Type/Font/Subtype/Type1/BaseFont/Test/Encoding/WinAnsiEncoding/FirstChar 65/LastChar 66/Widths[{widths}]\
         /FontDescriptor 6 0 R>>"
    );
    let parts = vec![object(dict), descriptor("Test", 32, "FontFile3 7 0 R"), ("/Subtype/Type1C".into(), cff)];
    let result = optimize(&page("", "BT /F 20 Tf 20 100 Td (A) Tj ET", parts), &OptimizeOptions::new());
    assert_eq!(result.subset_fonts, 1);
    let (_, new) = program(&result.pdf, "FontFile3");
    assert_eq!(new.glyph_names().collect::<BTreeSet<_>>(), [".notdef", "A"].into());

    let cid = Font::parse(fixture("TelcharTestCID.otf")).unwrap();
    let cff = cid.table(b"CFF ").unwrap().to_vec();
    let old = EmbeddedProgram::parse(&cff).unwrap();
    let cids: Vec<u16> = (1..=u16::MAX).filter(|&cid| old.glyph_of_cid(cid).is_some()).collect();
    let shown = cids[0];
    let parts = vec![
        object("<</Type/Font/Subtype/Type0/BaseFont/Test-Identity-H/Encoding/Identity-H/DescendantFonts[6 0 R]>>"),
        object(format!(
            "<</Type/Font/Subtype/CIDFontType0/BaseFont/Test/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)\
             /Supplement 0>>/FontDescriptor 7 0 R/W[{shown}[{}]]>>",
            old.width(old.glyph_of_cid(shown).unwrap()).unwrap()
        )),
        descriptor("Test", 4, "FontFile3 8 0 R"),
        ("/Subtype/CIDFontType0C".into(), cff),
    ];
    let content = format!("BT /F 20 Tf 20 100 Td <{shown:04X}> Tj ET");
    let result = optimize(&page("", &content, parts), &OptimizeOptions::new());
    assert_eq!(result.subset_fonts, 1);
    let (descriptor, new) = program(&result.pdf, "FontFile3");
    assert!(new.glyph_of_cid(shown).is_some());
    assert!(cids[1..].iter().all(|&cid| new.glyph_of_cid(cid).is_none()));
    // The name of the CMap stays at the end.
    let names: Vec<String> = dictionaries(&result.pdf, "BaseFont").iter().map(|d| name(d, "BaseFont")).collect();
    let tagged = name(&descriptor, "FontName");
    assert!(names.contains(&tagged) && names.contains(&format!("{tagged}-Identity-H")), "{names:?}");
}

/// Several files with subsets of one font that became one: a Type 0 font for
/// each text.
fn with_subsets(texts: &[&str], same_font: bool) -> Vec<u8> {
    let font = Font::parse(fixture("TelcharTestMarks.ttf")).unwrap();
    let other = Font::parse(fixture("TelcharTestLayout.ttf")).unwrap();
    let (mut fonts, mut contents, mut parts) = (String::new(), String::new(), Vec::new());
    for (i, text) in texts.iter().enumerate() {
        let font = if same_font || i == 0 { &font } else { &other };
        let glyphs: Vec<u16> = text.chars().map(|c| font.glyph_index(c).unwrap()).collect();
        let first = 5 + i * 4;
        fonts.push_str(&format!("/F{i} {first} 0 R"));
        let codes: String = glyphs.iter().map(|g| format!("{g:04X}")).collect();
        contents.push_str(&format!("BT /F{i} 20 Tf 20 {} Td <{codes}> Tj ET\n", 20 + 30 * i));
        let widths: String = glyphs.iter().map(|&g| format!("{g}[{}]", font.advance(g))).collect();
        let tag = char::from(b'A' + i as u8).to_string().repeat(6);
        parts.extend([
            object(format!(
                "<</Type/Font/Subtype/Type0/BaseFont/{tag}+Test/Encoding/Identity-H/DescendantFonts[{} 0 R]>>",
                first + 1
            )),
            object(format!(
                "<</Type/Font/Subtype/CIDFontType2/BaseFont/{tag}+Test/CIDSystemInfo<</Registry(Adobe)\
                 /Ordering(Identity)/Supplement 0>>/CIDToGIDMap/Identity/FontDescriptor {} 0 R/W[{widths}]>>",
                first + 2
            )),
            descriptor(&format!("{tag}+Test"), 4, &format!("FontFile2 {} 0 R", first + 3)),
            (String::new(), subset(font, &glyphs.into_iter().collect()).unwrap()),
        ]);
    }
    let mut all = vec![
        object("<</Type/Catalog/Pages 2 0 R>>"),
        object("<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 300 300]>>"),
        object(format!("<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</Font<<{fonts}>>>>>>")),
        (String::new(), contents.into_bytes()),
    ];
    all.extend(parts);
    pdf(&all)
}

#[test]
fn subsets_of_the_same_font_become_one() {
    let result = optimize(&with_subsets(&["ab", "bd", "xéo"], true), &OptimizeOptions::new());
    assert_eq!((result.subset_fonts, result.merged_fonts), (3, 2));
    let (_, new) = program(&result.pdf, "FontFile2");
    let font = Font::parse(fixture("TelcharTestMarks.ttf")).unwrap();
    let widths = |c| new.width(font.glyph_index(c).unwrap()).unwrap_or(0.0);
    assert!("abdxéo".chars().all(|c| widths(c) > 0.0));
    assert_eq!(widths('V'), 0.0, "nobody shows it");
    let names: BTreeSet<String> = dictionaries(&result.pdf, "BaseFont").iter().map(|d| name(d, "BaseFont")).collect();
    assert_eq!(names.len(), 1);

    // Fonts with the same name can be different.
    let result = optimize(&with_subsets(&["ab", "ab"], false), &OptimizeOptions::new());
    assert_eq!(result.merged_fonts, 0);
    let files: BTreeSet<_> =
        dictionaries(&result.pdf, "FontFile2").iter().map(|d| d.get_reference("FontFile2")).collect();
    assert_eq!(files.len(), 2);
}

#[test]
fn lists_of_glyphs() {
    // PDF/A-1 requires CIDSet for subsets; otherwise it is left out.
    let bytes = with_subsets(&["ab", "bd"], true);
    for (part, has_list) in [(b'1', true), (b'3', false)] {
        let packet = format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
             <rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\
             <pdfaid:part>{}</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance></rdf:Description></rdf:RDF>\
             </x:xmpmeta>",
            char::from(part)
        );
        let file = telchar_file::PdfFile::parse(&bytes).unwrap();
        let mut update = telchar_file::IncrementalUpdate::new(&file);
        let dict = Dictionary::new().with("Type", Object::name("Metadata")).with("Subtype", Object::name("XML"));
        let metadata = update.add(telchar_syntax::Stream::new(dict, packet.into_bytes()));
        let catalog = ObjectId { number: 1, generation: 0 };
        update.set(catalog, file.get_dictionary(catalog).unwrap().with("Metadata", metadata)).unwrap();
        let bytes = update.write().unwrap();
        let result = optimize(&bytes, &OptimizeOptions::new());
        assert_eq!(result.merged_fonts, 1);
        let lists: Vec<_> = dictionaries(&result.pdf, "CIDSet").iter().map(|d| d.get_reference("CIDSet")).collect();
        assert_eq!(!lists.is_empty(), has_list);
        for list in lists {
            assert!(data(&result.pdf, list.unwrap())[0] & 0x80 != 0);
        }
    }
}

#[test]
fn own_forms_can_still_be_filled_in() {
    let mut doc = DocumentBuilder::new();
    let font = doc.add_font(fixture("Inter-Regular.ttf")).unwrap();
    let font = doc.add_field_font(font).unwrap();
    let field = TextField { value: "Max".into(), ..TextField::new(TextStyle::new(font, 10.0)) };
    let field = doc.add_field(Field::text("name", field)).unwrap();
    let mut page = PageBuilder::new(Rect::from_size(200.0, 200.0));
    page.add_widget(&mut doc, field, Widget::new(Rect::new(10.0, 10.0, 100.0, 30.0))).unwrap();
    doc.add_page(page).unwrap();
    let result = optimize(&doc.finish().unwrap(), &OptimizeOptions::new());
    assert_eq!(result.subset_fonts, 0);
    let doc = Document::open(&result.pdf).unwrap();
    let mut form = doc.fill_form().unwrap();
    form.set_text("name", "Zoë").unwrap();
    assert_eq!(Document::open(&form.finish().unwrap()).unwrap().check(), vec![]);
}
