//! New documents from the pages of others (7.7.3, ADR 0038).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use telchar_document::{
    AssemblyOptions, Document, DocumentAssembly, DocumentBuilder, Encryption, Metadata, NameTree, PageBuilder,
    PageSelection, Permissions, Rect, StructureKid, StructureTree,
};
use telchar_file::Random;
use telchar_syntax::{Dictionary, Object, decode_text_string};

/// A file with these objects, whose numbers start at 1. The first one is the
/// catalog.
fn pdf_with_version(version: &str, objects: &[String], trailer: &str) -> Vec<u8> {
    let mut out = format!("%PDF-{version}\n").into_bytes();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
    }
    let start = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    let size = objects.len() + 1;
    out.extend(format!("trailer\n<</Size {size}/Root 1 0 R{trailer}>>\nstartxref\n{start}\n%%EOF\n").bytes());
    out
}

/// Three pages (3, 4 and 5) with entries of the catalog and the pages, and
/// more objects from 6 on.
fn pdf(catalog: &str, pages: [&str; 3], more: &[&str]) -> Vec<u8> {
    let mut objects = vec![
        format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"),
        "<</Type/Pages/Kids[3 0 R 4 0 R 5 0 R]/Count 3/MediaBox[0 0 100 200]/Resources<<>>/Rotate 90>>".into(),
    ];
    objects.extend(pages.map(|page| format!("<</Type/Page/Parent 2 0 R{page}>>")));
    objects.extend(more.iter().map(|s| (*s).to_owned()));
    pdf_with_version("1.7", &objects, "")
}

fn stream(entries: &str, data: &str) -> String {
    format!("<<{entries}/Length {}>>stream\n{data}\nendstream", data.len())
}

fn options() -> AssemblyOptions {
    AssemblyOptions::new()
}

/// The file with pages of several documents and what is missing in it. It
/// breaks no rule that Telchar knows.
fn assemble(parts: &[(&[u8], &[usize])]) -> (Vec<u8>, Vec<String>) {
    let mut assembly = DocumentAssembly::new();
    for (bytes, pages) in parts {
        assembly.append(&Document::open(bytes).unwrap(), &PageSelection::pages(pages.iter().copied())).unwrap();
    }
    let new = assembly.finish().unwrap();
    assert_eq!(Document::open(&new.pdf).unwrap().check(), []);
    (new.pdf, new.notes)
}

fn refused(bytes: &[u8], options: AssemblyOptions) -> String {
    let doc = Document::open(bytes).unwrap();
    DocumentAssembly::with_options(options).append(&doc, &PageSelection::all()).unwrap_err().message
}

fn resolved(doc: &Document<'_>, dict: &Dictionary, key: &str) -> Object {
    doc.file().resolve(dict.get(key).unwrap_or(&Object::Null)).unwrap()
}

fn dictionary(doc: &Document<'_>, object: &Object) -> Dictionary {
    doc.file().resolve(object).unwrap().as_dictionary().cloned().unwrap_or_default()
}

fn list(doc: &Document<'_>, dict: &Dictionary, key: &str) -> Vec<Object> {
    resolved(doc, dict, key).as_array().map(<[Object]>::to_vec).unwrap_or_default()
}

fn annotations(doc: &Document<'_>, page: usize) -> Vec<Dictionary> {
    let page = &doc.pages().unwrap()[page].dict;
    list(doc, page, "Annots").iter().map(|o| dictionary(doc, o)).collect()
}

fn text(object: Option<&Object>) -> String {
    let Some(Object::String(s)) = object else { panic!("no string: {object:?}") };
    decode_text_string(s.as_bytes()).unwrap().text
}

/// The index of the page to which an explicit destination leads.
fn target(doc: &Document<'_>, destination: &Object) -> Option<usize> {
    let destination = doc.file().resolve(destination).unwrap();
    let page = destination.as_array()?.first()?.as_reference()?;
    doc.pages().unwrap().iter().position(|p| p.id == page)
}

const LINK: &str = "/Type/Annot/Subtype/Link/Rect[0 0 9 9]/Border[0 0 0]";

#[test]
fn pages_are_chosen_and_reordered() {
    let file = pdf("", ["/Rotate 0", "/UserUnit 2", "/MediaBox[0 0 7 8]/CropBox[1 1 6 6]"], &[]);
    let (new, notes) = assemble(&[(&file, &[2, 0])]);
    let doc = Document::open(&new).unwrap();
    let pages = doc.pages().unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(
        (pages[0].media_box, pages[0].crop_box, pages[0].rotate),
        (Rect::new(0.0, 0.0, 7.0, 8.0), Rect::new(1.0, 1.0, 6.0, 6.0), 90)
    );
    // Inherited attributes belong to the page itself now.
    assert_eq!((pages[1].media_box, pages[1].rotate), (Rect::new(0.0, 0.0, 100.0, 200.0), 0));
    assert!(pages[1].dict.contains_key("MediaBox"));
    assert!(notes.is_empty(), "{notes:?}");
    // The same with the short way.
    let short = Document::open(&file).unwrap().with_pages([2, 0]).unwrap();
    assert_eq!(short.pdf, new);
}

#[test]
fn many_pages_have_a_balanced_tree() {
    let mut builder = DocumentBuilder::new();
    for i in 0..70 {
        builder.add_page(PageBuilder::new(Rect::new(0.0, 0.0, 100.0 + f64::from(i), 50.0))).unwrap();
    }
    let file = builder.finish().unwrap();
    let order: Vec<usize> = (0..70).rev().collect();
    let (new, _) = assemble(&[(&file, &order), (&file, &order)]);
    let doc = Document::open(&new).unwrap();
    let widths: Vec<f64> = doc.pages().unwrap().iter().map(|p| p.media_box.width()).collect();
    assert_eq!(widths.len(), 140);
    assert_eq!((widths[0], widths[69], widths[70]), (169.0, 100.0, 169.0));
    let root = dictionary(&doc, doc.catalog().get("Pages").unwrap());
    assert_eq!(list(&doc, &root, "Kids").len(), 5);
}

#[test]
fn unfit_selections_are_errors() {
    let file = pdf("", [""; 3], &[]);
    let doc = Document::open(&file).unwrap();
    let error = |pages: &[usize]| doc.with_pages(pages.iter().copied()).unwrap_err().message;
    assert!(error(&[3]).contains("there is no page 3, only 3 pages"));
    assert!(error(&[1, 1]).contains("page 1 is chosen twice"));
    assert!(error(&[]).contains("no pages are chosen"));
    assert!(DocumentAssembly::new().finish().unwrap_err().message.contains("no pages"));
    // An unfit selection changes nothing.
    let mut assembly = DocumentAssembly::new();
    assembly.append(&doc, &PageSelection::pages([9])).unwrap_err();
    assembly.append(&doc, &PageSelection::pages([0])).unwrap();
    assert_eq!(Document::open(&assembly.finish().unwrap().pdf).unwrap().pages().unwrap().len(), 1);
}

#[test]
fn links_follow_their_pages() {
    let annotations = format!(
        "/Annots[<<{LINK}/Dest[4 0 R/Fit]>><<{LINK}/Dest[5 0 R/Fit]>><<{LINK}/Dest(b)>><<{LINK}/Dest(c)>>\
         <<{LINK}/A<</S/GoTo/D[4 0 R/Fit]>>>><<{LINK}/A<</S/URI/URI(https://example.org/)>>>>6 0 R]"
    );
    let link =
        format!("<<{LINK}/A<</S/GoTo/D[5 0 R/Fit]/Next[<</S/GoTo/D(c)>><</S/URI/URI(x:y)>><</S/Named/N/Print>>]>>>>");
    let names = "/Names<</Dests<</Names[(a)[3 0 R/Fit](b)<</D[4 0 R/XYZ 1 2 0]>>(c)[5 0 R/Fit]]>>>>";
    let file = pdf(names, [&annotations, "", ""], &[&link]);
    let (new, notes) = assemble(&[(&file, &[1, 0])]);
    let doc = Document::open(&new).unwrap();
    let links = self::annotations(&doc, 1);
    assert_eq!(links.len(), 5);
    assert_eq!(target(&doc, links[0].get("Dest").unwrap()), Some(0));
    assert_eq!(text(links[1].get("Dest")), "b");
    let action = |link: &Dictionary| dictionary(&doc, link.get("A").unwrap());
    assert_eq!(target(&doc, action(&links[2]).get("D").unwrap()), Some(0));
    assert_eq!(text(action(&links[3]).get("URI")), "https://example.org/");
    // Of the last one, the actions that still can be done are left.
    let last = action(&links[4]);
    assert_eq!(text(last.get("URI")), "x:y");
    let next = list(&doc, &last, "Next");
    assert_eq!(next.len(), 1);
    assert!(dictionary(&doc, &next[0]).get_name("N").is_some_and(|n| *n == "Print"));
    let names: Vec<Vec<u8>> = doc.named_destinations().unwrap().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, [b"a".to_vec(), b"b".to_vec()]);
    assert_eq!(notes, ["document 1: 2 links to pages that are not in the new document are missing"]);
}

#[test]
fn names_in_use_are_changed() {
    let annotation = format!("/Annots[<<{LINK}/Dest(a)>><<{LINK}/A<</S/GoTo/D(a)>>>>]");
    let names = "/Names<</Dests<</Names[(a)[4 0 R/Fit]]>>/JavaScript<</Names[(s)<</S/JavaScript/JS(1)>>]>>>>";
    let file = pdf(names, [&annotation, "", ""], &[]);
    // The old place of names, with a name as destination.
    let old = pdf("/Dests<</a[3 0 R/Fit]>>", [&format!("/Annots[<<{LINK}/Dest/a>>]"), "", ""], &[]);
    let (new, notes) = assemble(&[(&file, &[0, 1]), (&file, &[0, 1]), (&old, &[0])]);
    let doc = Document::open(&new).unwrap();
    for (page, name, to) in [(0, "a", 1), (2, "a_2", 3), (4, "a_3", 4)] {
        let links = annotations(&doc, page);
        assert_eq!(text(links[0].get("Dest")), name);
        if let Some(link) = links.get(1) {
            assert_eq!(text(dictionary(&doc, link.get("A").unwrap()).get("D")), name);
        }
        let all = doc.named_destinations().unwrap();
        let (_, destination) = all.iter().find(|(n, _)| n == name.as_bytes()).unwrap();
        assert_eq!(target(&doc, destination), Some(to));
    }
    assert!(!doc.catalog().contains_key("Dests"));
    let scripts: Vec<Vec<u8>> = doc.name_tree(NameTree::Scripts).unwrap().into_iter().map(|(n, _)| n).collect();
    assert_eq!(scripts, [b"s".to_vec(), b"s_2".to_vec()]);
    assert_eq!(notes.len(), 3, "{notes:?}");
    assert!(notes[0].contains("document 2: 1 named destinations have a new name"));
    assert!(notes[1].contains("JavaScript s has the name s_2 now"));
}

#[test]
fn outlines_are_joined() {
    let catalog = "/Outlines 6 0 R/PageMode/UseOutlines";
    let outline = [
        "<</Type/Outlines/First 7 0 R/Last 9 0 R/Count 3>>",
        "<</Title(One)/Parent 6 0 R/Next 8 0 R/Dest[3 0 R/Fit]/C[1 0 0]>>",
        "<</Title(Two)/Parent 6 0 R/Prev 7 0 R/Next 9 0 R/Dest[4 0 R/Fit]/First 10 0 R/Last 10 0 R/Count -1>>",
        "<</Title(Web)/Parent 6 0 R/Prev 8 0 R/A<</S/URI/URI(x:y)>>>>",
        "<</Title(Two a)/Parent 8 0 R/Dest[5 0 R/Fit]>>",
    ];
    let file = pdf(catalog, [""; 3], &outline);
    let source = Document::open(&file).unwrap();
    let mut assembly = DocumentAssembly::new();
    assembly.append(&source, &PageSelection::pages([2])).unwrap();
    assembly.append(&source, &PageSelection::all().with_title("Änhang")).unwrap();
    let new = assembly.finish().unwrap();
    let doc = Document::open(&new.pdf).unwrap();
    assert_eq!(doc.check(), []);
    let outline = doc.outline().unwrap();
    let titles: Vec<&str> = outline.iter().map(|o| o.title.as_str()).collect();
    // Two has no page any more, but one below it has.
    assert_eq!(titles, ["Two", "Web", "Änhang"]);
    assert_eq!((outline[0].target.clone(), outline[0].count), (None, Some(-1)));
    assert_eq!(target(&doc, outline[0].children[0].target.as_ref().unwrap()), Some(0));
    assert_eq!(target(&doc, outline[2].target.as_ref().unwrap()), Some(1));
    let inner: Vec<&str> = outline[2].children.iter().map(|o| o.title.as_str()).collect();
    assert_eq!((inner, outline[2].count), (vec!["One", "Two", "Web"], Some(-3)));
    assert!(doc.file().get_dictionary(outline[2].children[0].id).unwrap().contains_key("C"));
    // A damaged outline is left out.
    let circle =
        pdf("/Outlines 6 0 R", [""; 3], &["<</First 7 0 R/Last 7 0 R>>", "<</Title(x)/Next 7 0 R/Parent 6 0 R>>"]);
    let (_, notes) = assemble(&[(&circle, &[0])]);
    assert!(notes[0].contains("the outline cannot be read and is missing: the outline item 7 0 R occurs twice"));
}

#[test]
fn page_labels_stay_with_their_pages() {
    let file = pdf("/PageLabels<</Nums[0<</S/r>>2<</S/D/P(A-)/St 5>>]>>", [""; 3], &[]);
    let plain = pdf("", [""; 3], &[]);
    let (new, _) = assemble(&[(&file, &[0, 1, 2]), (&plain, &[1, 2]), (&file, &[2, 1])]);
    let labels = Document::open(&new).unwrap().page_labels().unwrap().unwrap();
    assert_eq!(labels, ["i", "ii", "A-5", "2", "3", "A-5", "ii"]);
    let (new, _) = assemble(&[(&plain, &[2])]);
    assert_eq!(Document::open(&new).unwrap().page_labels().unwrap(), None);
    let damaged = pdf("/PageLabels 2 0 R", [""; 3], &[]);
    let (_, notes) = assemble(&[(&damaged, &[0])]);
    assert!(notes[0].contains("the page labels cannot be read"), "{notes:?}");
}

/// A form with the fields a.b (pages 1 and 2), c (page 1), d (page 2) and
/// the buttons r with the states x (page 1) and y (page 2).
fn form(font: &str, size: &str) -> Vec<u8> {
    let widget = "/Type/Annot/Subtype/Widget/F 4/Rect[0 0 0 0]";
    let objects = [
        "<</T(a)/Kids[7 0 R]>>".to_owned(),
        "<</T(b)/Parent 6 0 R/FT/Tx/Kids[8 0 R 9 0 R]>>".into(),
        format!("<<{widget}/Parent 7 0 R/P 3 0 R>>"),
        format!("<<{widget}/Parent 7 0 R/P 4 0 R>>"),
        format!("<<{widget}/T(c)/FT/Tx/DA(0 g /F 7 Tf)/V(v)/P 3 0 R>>"),
        format!("<<{widget}/T(d)/FT/Tx/P 4 0 R>>"),
        "<</T(r)/FT/Btn/Ff 49152/V/y/Kids[13 0 R 14 0 R]>>".into(),
        format!("<<{widget}/Parent 12 0 R/AS/Off/AP<</N<</x 16 0 R/Off 16 0 R>>>>/P 3 0 R>>"),
        format!("<<{widget}/Parent 12 0 R/AS/y/AP<</N<</y 16 0 R/Off 16 0 R>>>>/P 4 0 R>>"),
        format!("<</Type/Font/Subtype/Type1/BaseFont/{font}/Encoding/WinAnsiEncoding>>"),
        stream("/Type/XObject/Subtype/Form/BBox[0 0 0 0]/Resources<<>>", ""),
    ];
    let form = format!(
        "/AcroForm<</Fields[6 0 R 10 0 R 11 0 R 12 0 R]/CO[10 0 R 11 0 R]/DA(0 g /F {size} Tf)/DR<</Font<</F 15 0 R>>>>>>"
    );
    let reset = "<</S/ResetForm/Fields[(c)(a.b)11 0 R]>>";
    let pages = [
        format!("/Annots[8 0 R 10 0 R 13 0 R<<{LINK}/A{reset}>>]"),
        "/Annots[9 0 R 11 0 R 14 0 R]".to_owned(),
        String::new(),
    ];
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    pdf(&form, [&pages[0], &pages[1], &pages[2]], &objects)
}

#[test]
fn form_fields_follow_their_widgets() {
    let file = form("Helvetica", "9");
    let (new, notes) = assemble(&[(&file, &[0])]);
    let doc = Document::open(&new).unwrap();
    let names: Vec<String> = doc.form_fields().unwrap().iter().map(|f| f.name.clone()).collect();
    assert_eq!(names, ["a", "a.b", "c", "r"]);
    let fields = doc.form_fields().unwrap();
    assert_eq!(fields[1].widgets.len(), 1);
    // The button that was on is on the other page.
    assert_eq!(fields[3].value, Some(Object::name("Off")));
    let form = dictionary(&doc, doc.catalog().get("AcroForm").unwrap());
    assert_eq!(list(&doc, &form, "CO").len(), 1);
    assert_eq!(notes, Vec::<String>::new());
    // The action does not reset the field that is missing.
    let action = dictionary(&doc, annotations(&doc, 0)[3].get("A").unwrap());
    assert_eq!(list(&doc, &action, "Fields").len(), 2);
    // Without any widget, there is no form.
    let (new, _) = assemble(&[(&file, &[2])]);
    assert!(!Document::open(&new).unwrap().catalog().contains_key("AcroForm"));
}

#[test]
fn forms_are_joined() {
    let (first, second) = (form("Helvetica", "9"), form("Times-Roman", "12"));
    let (new, notes) = assemble(&[(&first, &[0, 1]), (&second, &[0, 1])]);
    let doc = Document::open(&new).unwrap();
    let fields = doc.form_fields().unwrap();
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["a", "a.b", "c", "d", "r", "a_2", "a_2.b", "c_2", "d_2", "r_2"]);
    assert!(notes.contains(&"document 2: the form field a has the name a_2 now".to_owned()));
    // The default appearance of the second form, and its font.
    let default = |name: &str| {
        let field = fields.iter().find(|f| f.name == name).unwrap();
        field.dict.get("DA").map(|da| text(Some(da)))
    };
    assert_eq!(default("a"), None);
    assert_eq!(default("a_2").unwrap(), "0 g /F_2 12 Tf");
    assert_eq!(default("c_2").unwrap(), "0 g /F_2 7 Tf");
    let form = dictionary(&doc, doc.catalog().get("AcroForm").unwrap());
    let fonts = dictionary(&doc, dictionary(&doc, form.get("DR").unwrap()).get("Font").unwrap());
    let font = |name: &str| dictionary(&doc, fonts.get(name).unwrap()).get_name("BaseFont").unwrap().clone();
    assert!(font("F") == "Helvetica" && font("F_2") == "Times-Roman");
    let action = dictionary(&doc, annotations(&doc, 2)[3].get("A").unwrap());
    let reset = list(&doc, &action, "Fields");
    assert_eq!((text(reset.first()), text(reset.get(1))), ("c_2".into(), "a_2.b".into()));
    // The same font twice is one font.
    let (new, _) = assemble(&[(&first, &[0]), (&first, &[0])]);
    let count = String::from_utf8_lossy(&new).matches("/BaseFont").count();
    assert_eq!(count, 1);
}

#[test]
fn layers_are_joined() {
    let layers = |name: &str| {
        let properties = format!(
            "/OCProperties<</OCGs[6 0 R 7 0 R 8 0 R]/D<</Name({name})/BaseState/OFF/ON[6 0 R]/Locked[7 0 R]\
             /Order[(Group)[6 0 R 7 0 R][(Third)8 0 R]]/RBGroups[[6 0 R 7 0 R]]\
             /AS[<</Event/Print/Category[/Print]/OCGs[6 0 R 8 0 R]>>]>>/Configs[<</Name(other)/OFF[8 0 R 6 0 R]>>]>>"
        );
        let page = |layer: u32| format!("/Resources<</Properties<</L {layer} 0 R>>>>");
        let groups = ["<</Type/OCG/Name(one)>>", "<</Type/OCG/Name(two)>>", "<</Type/OCG/Name(three)>>"];
        pdf(&properties, [&page(6), &page(7), &page(8)], &groups)
    };
    let (first, second) = (layers("first"), layers("second"));
    let (new, _) = assemble(&[(&first, &[0, 1])]);
    let doc = Document::open(&new).unwrap();
    let states = |doc: &Document<'_>| -> Vec<(String, bool)> {
        let layers = doc.layers().unwrap().unwrap();
        layers.groups().iter().map(|g| (g.name.clone(), layers.is_on(g.id))).collect()
    };
    assert_eq!(states(&doc), [("one".into(), true), ("two".into(), false)]);
    let properties = dictionary(&doc, doc.catalog().get("OCProperties").unwrap());
    let default = dictionary(&doc, properties.get("D").unwrap());
    assert_eq!(list(&doc, &default, "Order").len(), 2);
    assert_eq!(list(&doc, &default, "AS").len(), 1);
    assert_eq!(list(&doc, &properties, "Configs").len(), 1);

    let (new, notes) = assemble(&[(&first, &[1]), (&second, &[0, 2])]);
    let doc = Document::open(&new).unwrap();
    assert_eq!(states(&doc), [("two".into(), false), ("one".into(), true), ("three".into(), false)]);
    assert!(notes[0].contains("the alternative configurations of the layers are missing"), "{notes:?}");
    // A page without layers has no properties of them.
    let (new, _) =
        assemble(&[(&pdf("/OCProperties<</OCGs[6 0 R]/D<<>>>>", [""; 3], &["<</Type/OCG/Name(x)>>"]), &[0])]);
    assert!(!Document::open(&new).unwrap().catalog().contains_key("OCProperties"));
}

/// Two sections on the pages 1 and 2, and a paragraph on both.
fn tagged(language: &str) -> Vec<u8> {
    let content = stream("", "/P<</MCID 0>>BDC EMC /P<</MCID 1>>BDC EMC");
    let page = |parents: u32| format!("/Contents 6 0 R/StructParents {parents}/Tabs/S");
    let objects = [
        content.as_str(),
        "<</Type/StructTreeRoot/K 8 0 R/ParentTree 9 0 R/ParentTreeNextKey 4/IDTree<</Names[(h)14 0 R]>>\
         /RoleMap<</Absatz/P>>/ClassMap<</C<</O/Layout/TextAlign/End>>>>>>",
        "<</Type/StructElem/S/Document/P 7 0 R/K[10 0 R 11 0 R 12 0 R]>>",
        "<</Nums[0[10 0 R 12 0 R]1[14 0 R 12 0 R]3 10 0 R]>>",
        "<</Type/StructElem/S/Absatz/C/C/P 8 0 R/Pg 3 0 R/K[0<</Type/OBJR/Obj 16 0 R>>]>>",
        "<</Type/StructElem/S/Table/P 8 0 R/K 13 0 R>>",
        "<</Type/StructElem/S/P/P 8 0 R/Pg 3 0 R/K[1<</Type/MCR/Pg 4 0 R/MCID 1>>]/Ref[10 0 R 14 0 R]>>",
        "<</Type/StructElem/S/TR/P 11 0 R/K[14 0 R 15 0 R]>>",
        "<</Type/StructElem/S/TH/P 13 0 R/Pg 4 0 R/K 0/ID(h)/A<</O/Table/Scope/Row>>>>",
        "<</Type/StructElem/S/TD/P 13 0 R/A<</O/Table/Headers[(h)]>>>>",
        "<</Type/Annot/Subtype/Link/Rect[0 0 9 9]/Contents(x)/Border[0 0 0]/StructParent 3/A<</S/URI/URI(x:y)>>>>",
    ];
    let catalog = format!("/StructTreeRoot 7 0 R/MarkInfo<</Marked true>>/Lang({language})");
    pdf(&catalog, [&(page(0) + "/Annots[16 0 R]"), &page(1), ""], &objects)
}

/// The types of the elements with their content, such as `P(#0 #1)`.
fn tree(bytes: &[u8]) -> String {
    let doc = Document::open(bytes).unwrap();
    fn show(tree: &StructureTree, index: usize) -> String {
        let element = &tree.elements[index];
        let kids = element.kids.iter().map(|kid| match kid {
            StructureKid::Element(index) => show(tree, *index),
            StructureKid::Content { mcid, .. } => format!("#{mcid}"),
            StructureKid::Object { .. } => "obj".into(),
        });
        format!("{}({})", element.name, kids.collect::<Vec<_>>().join(" "))
    }
    let tree = doc.structure().unwrap();
    tree.map(|tree| tree.roots.iter().map(|i| show(&tree, *i)).collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

#[test]
fn structure_follows_the_content() {
    let file = tagged("de");
    assert_eq!(tree(&file), "Document(Absatz(#0 obj) Table(TR(TH(#0) TD())) P(#1 #1))");
    let (first, _) = assemble(&[(&file, &[0])]);
    assert_eq!(tree(&first), "Document(Absatz(#0 obj) P(#1))");
    let (second, _) = assemble(&[(&file, &[1])]);
    assert_eq!(tree(&second), "Document(Table(TR(TH(#0) TD())) P(#1))");
    // A page without content that has tags.
    let (third, _) = assemble(&[(&file, &[2])]);
    assert_eq!(tree(&third), "");
    let doc = Document::open(&first).unwrap();
    let root = dictionary(&doc, doc.catalog().get("StructTreeRoot").unwrap());
    assert!(!root.contains_key("IDTree"), "the header cell is missing");
    assert_eq!(resolved(&doc, &root, "ParentTreeNextKey"), Object::from(2));
    assert_eq!(text(doc.catalog().get("Lang")), "de");
}

#[test]
fn structures_are_joined() {
    let (first, second) = (tagged("de"), tagged("en"));
    let (new, notes) = assemble(&[(&first, &[0, 1]), (&second, &[1, 0])]);
    let one = "Document(Absatz(#0 obj) Table(TR(TH(#0) TD())) P(#1 #1))";
    assert_eq!(tree(&new), format!("Document({one} {one})"));
    let doc = Document::open(&new).unwrap();
    let root = dictionary(&doc, doc.catalog().get("StructTreeRoot").unwrap());
    let ids = dictionary(&doc, root.get("IDTree").unwrap());
    let ids = list(&doc, &ids, "Names");
    assert_eq!((text(ids.first()), text(ids.get(2))), ("h".into(), "h_2".into()));
    // The second cell names its own header, and has its own class.
    let file = String::from_utf8_lossy(&new);
    assert!(file.contains("/Headers [(h_2)]") && file.contains("/Headers [(h)]"), "{file}");
    assert!(file.contains("/C /C_2"), "{file}");
    // The language of the second document differs from that of the catalog.
    assert_eq!(file.matches("/Lang (en)").count(), 1);
    assert_eq!(file.matches("/Marked true").count(), 1);
    assert_eq!(notes, Vec::<String>::new());
    // One without tags.
    let (new, notes) = assemble(&[(&first, &[0]), (&pdf("", [""; 3], &[]), &[0])]);
    assert!(!String::from_utf8_lossy(&new).contains("/Marked"));
    assert!(notes[0].contains("only a part of the pages has tags"), "{notes:?}");
}

#[test]
fn types_with_another_role_get_a_new_name() {
    let one = tagged("de");
    let other = String::from_utf8(one.clone()).unwrap().replace("/Absatz/P>>", "/Absatz/H>>").into_bytes();
    let (new, _) = assemble(&[(&one, &[0]), (&other, &[0])]);
    assert_eq!(tree(&new), "Document(Document(Absatz(#0 obj) P(#1)) Document(Absatz_2(#0 obj) P(#1)))");
    let file = String::from_utf8_lossy(&new);
    assert!(file.contains("/Absatz /P") && file.contains("/Absatz_2 /H"), "{file}");
}

#[test]
fn damaged_structures_are_left_out() {
    // An element in two places is kept in the first.
    let file = String::from_utf8(tagged("de")).unwrap().replace("/K[10 0 R 11 0 R 12 0 R]", "/K[10 0 R 10 0 R 12 0 R]");
    let (new, notes) = assemble(&[(file.as_bytes(), &[0, 1])]);
    assert!(notes[0].contains("1 structure elements are in the tree more than once"), "{notes:?}");
    assert!(!tree(&new).is_empty());
    let doc = Document::open(&new).unwrap();
    assert!(doc.check().iter().all(|d| !d.clause.starts_with("14.7")), "{:?}", doc.check());

    // A number of the parent tree with two meanings.
    let file = String::from_utf8(tagged("de")).unwrap().replace("1[14 0 R 12 0 R]3", "0[14 0 R 12 0 R]3");
    let (new, notes) = assemble(&[(file.as_bytes(), &[0, 1])]);
    assert_eq!(tree(&new), "");
    assert!(notes[0].contains("the logical structure cannot be read and is missing"), "{notes:?}");
    let doc = Document::open(&new).unwrap();
    assert!(!doc.pages().unwrap()[0].dict.contains_key("StructParents"));
}

#[test]
fn articles_are_linked_again() {
    let bead =
        |n: u32, v: u32, page: u32| format!("<</Type/Bead/T 6 0 R/N {n} 0 R/V {v} 0 R/P {page} 0 R/R[0 0 1 1]>>");
    let objects = ["<</Type/Thread/F 7 0 R>>".to_owned(), bead(8, 9, 3), bead(9, 7, 4), bead(7, 8, 5)];
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    let action = format!("/B[7 0 R]/Annots[<<{LINK}/A<</S/Thread/D 0>>>>]");
    let file = pdf("/Threads[6 0 R]", [&action, "/B[8 0 R]", "/B[9 0 R]"], &objects);
    let (new, _) = assemble(&[(&file, &[0, 2]), (&file, &[1])]);
    let doc = Document::open(&new).unwrap();
    let articles = doc.articles().unwrap();
    let pages: Vec<Vec<usize>> = articles.iter().map(|a| a.parts.iter().map(|(page, _)| *page).collect()).collect();
    assert_eq!(pages, [vec![0, 1], vec![2]]);
    let action = dictionary(&doc, annotations(&doc, 0)[0].get("A").unwrap());
    let threads = list(&doc, doc.catalog(), "Threads");
    assert_eq!(action.get("D"), threads.first());
}

#[test]
fn files_come_with_the_document() {
    let names = "/Names<</EmbeddedFiles<</Names[(b)6 0 R(a)7 0 R]>>>>/AF[6 0 R 6 0 R]";
    let file_of = |name: &str| format!("<</Type/Filespec/F({name})/UF({name})/AFRelationship/Data/EF<</F 8 0 R>>>>");
    let data = stream("/Type/EmbeddedFile/Subtype/text#2Fplain", "data");
    let file = pdf(names, [""; 3], &[&file_of("b.txt"), &file_of("a.txt"), &data]);
    let source = Document::open(&file).unwrap();
    let mut assembly = DocumentAssembly::new();
    assembly.append(&source, &PageSelection::pages([0])).unwrap();
    assembly.append(&source, &PageSelection::pages([0])).unwrap();
    assembly.append(&source, &PageSelection::pages([0]).without_files()).unwrap();
    let new = assembly.finish().unwrap();
    let doc = Document::open(&new.pdf).unwrap();
    let names: Vec<(String, String)> = doc.attachments().unwrap().into_iter().map(|(n, f)| (n, f.name)).collect();
    let expected = [("a", "a.txt"), ("a_2", "a.txt"), ("b", "b.txt"), ("b_2", "b.txt")];
    assert_eq!(names, expected.map(|(n, f)| (n.to_owned(), f.to_owned())));
    assert_eq!(doc.associated_files(doc.catalog()).unwrap().len(), 2);
    assert!(new.notes.iter().any(|n| n == "document 2: EmbeddedFiles b has the name b_2 now"), "{:?}", new.notes);
}

#[test]
fn the_first_document_decides_how_the_new_one_opens() {
    let entries = "/PageMode/UseThumbs/Lang(de)/ViewerPreferences<</DisplayDocTitle true/PrintPageRange[1 1]>>";
    let open =
        "/OpenAction<</S/GoTo/D[4 0 R/Fit]>>/AA<</WC<</S/JavaScript/JS(1)>>>>/URI<</Base(https://example.org/)>>";
    let first = pdf(&format!("{entries}{open}"), [""; 3], &[]);
    let second = pdf("/PageMode/FullScreen/Lang(en)", [""; 3], &[]);
    let (new, notes) = assemble(&[(&first, &[0, 1, 2]), (&second, &[0])]);
    let doc = Document::open(&new).unwrap();
    let catalog = doc.catalog();
    assert!(catalog.get_name("PageMode").is_some_and(|m| *m == "UseThumbs"));
    let action = dictionary(&doc, catalog.get("OpenAction").unwrap());
    assert_eq!(target(&doc, action.get("D").unwrap()), Some(1));
    assert!(catalog.contains_key("AA") && catalog.contains_key("URI"));
    assert!(dictionary(&doc, catalog.get("ViewerPreferences").unwrap()).contains_key("PrintPageRange"));
    assert!(notes[0].contains("links without a full address"), "{notes:?}");
    // The page that is opened is missing, and so are the numbers of pages.
    let (new, _) = assemble(&[(&first, &[0])]);
    let doc = Document::open(&new).unwrap();
    assert!(!doc.catalog().contains_key("OpenAction"));
    let preferences = dictionary(&doc, doc.catalog().get("ViewerPreferences").unwrap());
    assert!(preferences.contains_key("DisplayDocTitle") && !preferences.contains_key("PrintPageRange"));
}

#[test]
fn what_cannot_be_kept_is_named() {
    let template = "/Names<</Templates<</Names[(t)6 0 R]>>>>/DPartRoot 7 0 R";
    let objects = [
        "<</Type/Template/MediaBox[0 0 9 9]/Resources<<>>>>",
        "<</Type/DPartRoot/DPartRootNode 8 0 R>>",
        "<</Type/DPart/Parent 7 0 R/DParts[[9 0 R]]>>",
        "<</Type/DPart/Parent 8 0 R/Start 3 0 R/End 5 0 R>>",
    ];
    let page = format!("/DPart 9 0 R/Annots[<<{LINK}/A<</S/GoToDp/Dp 9 0 R>>>>]");
    let file = pdf(template, [&page, "/DPart 9 0 R", "/DPart 9 0 R"], &objects);
    let (new, notes) = assemble(&[(&file, &[0, 1, 2])]);
    assert!(notes.iter().any(|n| n.contains("the templates for pages are missing")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("the document parts")), "{notes:?}");
    let text = String::from_utf8_lossy(&new);
    assert!(!text.contains("DPart") && !text.contains("Template"), "{text}");
}

#[test]
fn claims_of_standards_are_removed() {
    let mut metadata = Metadata { title: Some("Archive".into()), ..Metadata::default() };
    metadata.language = Some("de".into());
    let mut builder = DocumentBuilder::pdf_a(telchar_document::PdfaLevel::A3b, &metadata, None).unwrap();
    builder.add_page(PageBuilder::new(Rect::a4())).unwrap();
    let file = builder.finish().unwrap();
    let source = Document::open(&file).unwrap();
    let new = source.with_pages([0]).unwrap();
    let doc = Document::open(&new.pdf).unwrap();
    assert_eq!(doc.check(), []);
    assert_eq!(doc.pdfa_level(), None);
    assert_eq!(doc.xmp().unwrap().unwrap().to_metadata().title.as_deref(), Some("Archive"));
    assert!(new.notes[0].contains("do not claim a standard"), "{:?}", new.notes);
    // Own metadata.
    let mut assembly = DocumentAssembly::new();
    assembly.append(&source, &PageSelection::all()).unwrap();
    assembly.set_metadata(Metadata { title: Some("Other".into()), ..Metadata::default() });
    let new = assembly.finish().unwrap().pdf;
    let doc = Document::open(&new).unwrap();
    assert_eq!(doc.xmp().unwrap().unwrap().to_metadata().title.as_deref(), Some("Other"));
    assert_eq!(doc.info().unwrap(), []);
    // Metadata that cannot be read.
    let damaged = pdf("/Metadata 6 0 R", [""; 3], &[&stream("/Type/Metadata/Subtype/XML", "<x")]);
    let (new, notes) = assemble(&[(&damaged, &[0])]);
    assert!(!Document::open(&new).unwrap().catalog().contains_key("Metadata"));
    assert!(notes[0].contains("the metadata cannot be read"), "{notes:?}");
}

#[test]
fn output_intents_that_differ_belong_to_the_pages() {
    let intent = |name: &str| format!("/OutputIntents[<</S/GTS_PDFX/OutputConditionIdentifier({name})>>]");
    let (one, other) = (pdf(&intent("A"), [""; 3], &[]), pdf(&intent("B"), [""; 3], &[]));
    let (new, _) = assemble(&[(&one, &[0]), (&one, &[1])]);
    let doc = Document::open(&new).unwrap();
    assert_eq!(list(&doc, doc.catalog(), "OutputIntents").len(), 1);
    let (new, notes) = assemble(&[(&one, &[0]), (&other, &[1])]);
    let doc = Document::open(&new).unwrap();
    assert!(!doc.catalog().contains_key("OutputIntents"));
    assert_eq!((doc.version().major, notes.len()), (2, 1));
    let names: Vec<String> = doc
        .pages()
        .unwrap()
        .iter()
        .map(|page| {
            let intent = dictionary(&doc, &list(&doc, &page.dict, "OutputIntents")[0]);
            text(intent.get("OutputConditionIdentifier"))
        })
        .collect();
    assert_eq!(names, ["A", "B"]);
}

#[test]
fn extensions_are_declared() {
    let extension = |level: u32| format!("/Extensions<</ADBE<</BaseVersion/1.7/ExtensionLevel {level}>>>>");
    let (one, other) = (pdf(&extension(3), [""; 3], &[]), pdf(&extension(8), [""; 3], &[]));
    let (new, notes) = assemble(&[(&one, &[0]), (&other, &[0]), (&one, &[0])]);
    let doc = Document::open(&new).unwrap();
    let extension = dictionary(&doc, dictionary(&doc, doc.catalog().get("Extensions").unwrap()).get("ADBE").unwrap());
    assert_eq!(extension.get_integer("ExtensionLevel"), Some(8));
    assert_eq!(notes, ["the extension ADBE with the level 3 is not declared (7.12)"]);
}

#[test]
fn encryption_is_not_lost_unnoticed() {
    let locked = |permissions: Permissions| {
        Encryption::new("user", "owner").with_random(Random::from_seed(b"assembly")).with_permissions(permissions)
    };
    let encrypt = |permissions: Permissions| {
        let mut builder = DocumentBuilder::new();
        builder.add_page(PageBuilder::new(Rect::a5())).unwrap();
        builder.set_encryption(locked(permissions)).unwrap();
        builder.finish().unwrap()
    };
    let file = encrypt(Permissions { modify: false, assemble: false, ..Permissions::ALL });
    let try_with = |file: &[u8], password: &str, options: AssemblyOptions| {
        let doc = Document::open_with_password(file, password).unwrap();
        let mut assembly = DocumentAssembly::with_options(options);
        assembly.append(&doc, &PageSelection::all()).map(|()| assembly.finish().unwrap().pdf).map_err(|e| e.message)
    };
    assert!(try_with(&file, "user", options().decrypt()).unwrap_err().contains("does not permit to assemble"));
    assert!(try_with(&file, "owner", options()).unwrap_err().contains("choose an encryption"));
    let open = try_with(&file, "owner", options().decrypt()).unwrap();
    assert_eq!(Document::open(&open).unwrap().check(), []);
    // The permission to assemble is enough.
    let file = encrypt(Permissions { modify: false, assemble: true, ..Permissions::ALL });
    let again = try_with(&file, "user", options().encrypt(locked(Permissions::ALL))).unwrap();
    assert!(Document::open(&again).is_err());
    assert_eq!(Document::open_with_password(&again, "user").unwrap().pages().unwrap().len(), 1);
}

#[test]
fn signatures_are_not_lost_unnoticed() {
    let signature = "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/adbe.pkcs7.detached/Contents<00>/ByteRange[0 1 2 3]>>";
    let field = "<</Type/Annot/Subtype/Widget/F 4/Rect[0 0 0 0]/T(s)/FT/Sig/V 7 0 R/P 3 0 R>>";
    let catalog = "/AcroForm<</Fields[6 0 R]/SigFlags 3>>/Perms<</DocMDP 7 0 R>>";
    let file = pdf(catalog, ["/Annots[6 0 R]", "", ""], &[field, signature]);
    assert!(refused(&file, options()).contains("a document is signed"));
    let mut assembly = DocumentAssembly::with_options(options().remove_signatures());
    assembly.append(&Document::open(&file).unwrap(), &PageSelection::all()).unwrap();
    let new = assembly.finish().unwrap().pdf;
    let doc = Document::open(&new).unwrap();
    assert_eq!(doc.check(), []);
    assert!(doc.signatures().unwrap().is_empty() && !doc.catalog().contains_key("Perms"));
    // The empty field can be signed again.
    assert_eq!(doc.form_fields().unwrap().len(), 1);
}

#[test]
fn special_documents_are_refused() {
    assert!(refused(&pdf("/NeedsRendering true", [""; 3], &[]), options()).contains("XFA"));
    let payload = "<</Type/Filespec/F(p.pdf)/UF(p.pdf)/AFRelationship/EncryptedPayload/EF<</F 7 0 R>>\
                   /EP<</Type/EncryptedPayload/Subtype/X>>>>";
    let file = pdf("/Names<</EmbeddedFiles<</Names[(p)6 0 R]>>>>", [""; 3], &[payload, &stream("", "x")]);
    assert!(refused(&file, options()).contains("only contains an encrypted one"));
}

#[test]
fn resources_are_not_written_twice() {
    let font = "<</Type/Font/Subtype/Type3/FontBBox[0 0 1 1]/FontMatrix[1 0 0 1 0 0]/CharProcs<</a 8 0 R>>\
                /Encoding<</Type/Encoding/Differences[97/a]>>/FirstChar 97/LastChar 97/Widths[1]/Resources 9 0 R>>";
    let resources = "<</Font<</F 7 0 R>>/XObject<</X 10 0 R>>>>";
    let objects = [
        resources,
        font,
        &stream("", "1 0 d0 0 0 1 1 re f"),
        "<<>>",
        &stream("/Type/XObject/Subtype/Form/BBox[0 0 1 1]/Resources<<>>", "0 0 1 1 re f"),
    ];
    let file = pdf("", ["/Resources 6 0 R", "/Resources<</Font<</G 7 0 R>>>>", ""], &objects);
    let (once, _) = assemble(&[(&file, &[0, 1])]);
    let (often, _) = assemble(&[(&file, &[0, 1]), (&file, &[1, 0]), (&file, &[0])]);
    let count = |bytes: &[u8], what: &str| String::from_utf8_lossy(bytes).matches(what).count();
    for what in ["/CharProcs", "/BBox", "/Differences"] {
        assert_eq!((count(&once, what), count(&often, what)), (1, 1), "{what}");
    }
}

#[test]
fn an_error_leaves_no_half_document() {
    // The form XObject of the second page cannot be read.
    let file = pdf("", ["", "/Contents 6 0 R", ""], &["<</A [[[ >>"]);
    let good = pdf("", [""; 3], &[]);
    let mut assembly = DocumentAssembly::new();
    let doc = Document::open(&file).unwrap();
    assembly.append(&doc, &PageSelection::pages([1])).unwrap_err();
    let message = assembly.append(&Document::open(&good).unwrap(), &PageSelection::all()).unwrap_err().message;
    assert!(message.contains("an earlier document could not be added completely"), "{message}");
    assert!(assembly.finish().is_err());
    // The other pages are sound.
    assemble(&[(&file, &[0, 2])]);
}

/// The file after a change in one place.
fn changed(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert_eq!(text.matches(from).count(), 1, "{from}");
    let text = text.replace(from, to);
    let bodies = text.split(" 0 obj\n").skip(1);
    let objects: Vec<String> = bodies.map(|body| body.split("\nendobj").next().unwrap().to_owned()).collect();
    pdf_with_version("1.7", &objects, "")
}

#[test]
fn new_identifiers_differ_from_all_others() {
    let first = tagged("de");
    // The data cell precedes its header, and the document has the name that
    // the header would get.
    let second = changed(&first, "/K[14 0 R 15 0 R]", "/K[15 0 R 14 0 R]");
    let second = changed(&second, "/P 8 0 R/Pg 3 0 R/K[1", "/P 8 0 R/ID(h_2)/Pg 3 0 R/K[1");
    let (new, _) = assemble(&[(&first, &[0, 1]), (&second, &[0, 1])]);
    let doc = Document::open(&new).unwrap();
    let root = dictionary(&doc, doc.catalog().get("StructTreeRoot").unwrap());
    let ids = list(&doc, &dictionary(&doc, root.get("IDTree").unwrap()), "Names");
    let names: Vec<String> = ids.iter().step_by(2).map(|name| text(Some(name))).collect();
    assert_eq!(names, ["h", "h_2", "h_3"]);
    let file = String::from_utf8_lossy(&new);
    assert!(file.contains("/Headers [(h)]") && file.contains("/Headers [(h_3)]"), "{file}");
}

#[test]
fn continued_lists_keep_their_beginning() {
    let list = |own: &str| {
        let file = changed(&tagged("de"), "/S/TD/P 13 0 R/A<</O/Table/Headers[(h)]>>", own);
        changed(&file, "/S/TH/P", "/S/L/P")
    };
    let file = list("/S/L/P 13 0 R/A<</O/List/ContinuedList true/ContinuedFrom(h)>>");
    let mut assembly = DocumentAssembly::new();
    for _ in 0..2 {
        assembly.append(&Document::open(&file).unwrap(), &PageSelection::pages([0, 1])).unwrap();
    }
    let new = assembly.finish().unwrap().pdf;
    let file = String::from_utf8_lossy(&new);
    assert!(file.contains("/ContinuedFrom (h)") && file.contains("/ContinuedFrom (h_2)"), "{file}");
}

#[test]
fn roles_of_roles_stay_the_same() {
    // Absatz has the same role in both documents, but that role has another.
    let map =
        |role: &str| changed(&tagged("de"), "/RoleMap<</Absatz/P>>", &format!("/RoleMap<</Absatz/Text/Text/{role}>>"));
    let (new, _) = assemble(&[(&map("P"), &[0]), (&map("H"), &[0])]);
    assert_eq!(tree(&new), "Document(Document(Absatz(#0 obj) P(#1)) Document(Absatz_2(#0 obj) P(#1)))");
    let file = String::from_utf8_lossy(&new);
    for entry in ["/Absatz /Text", "/Text /P", "/Absatz_2 /Text_2", "/Text_2 /H"] {
        assert!(file.contains(entry), "{entry}: {file}");
    }
}

#[test]
fn parts_of_articles_keep_their_order_on_the_page() {
    // The first part of the article is the second in natural reading order.
    let bead = |n: u32, x: u32| format!("<</Type/Bead/T 6 0 R/N {n} 0 R/V {n} 0 R/P 3 0 R/R[{x} 0 99 1]>>");
    let objects = ["<</Type/Thread/F 7 0 R>>".to_owned(), bead(8, 1), bead(7, 2)];
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    let file = pdf("/Threads[6 0 R]", ["/B[8 0 R 7 0 R]", "", ""], &objects);
    let (new, _) = assemble(&[(&file, &[0])]);
    let doc = Document::open(&new).unwrap();
    let beads = list(&doc, &doc.pages().unwrap()[0].dict, "B");
    let left = |bead: &Object| list(&doc, &dictionary(&doc, bead), "R")[0].as_integer();
    assert_eq!(beads.iter().map(left).collect::<Vec<_>>(), [Some(2), Some(1)]);
}
