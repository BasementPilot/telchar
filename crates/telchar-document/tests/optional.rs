#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
//! Optional content in complete documents (ISO 32000-2 8.11).

use telchar_document::{
    BaseState, Document, DocumentBuilder, FillRule, FormBuilder, Intent, Layer, LayerConfiguration, LayerContext,
    LayerEvent, LayerId, LayerList, LayerUsage, Layers, Link, OptionalContent, PageBuilder, PageElement, Rect,
    ResourceKind, Target, UserKind, Visibility, VisibleContent, parse_content,
};
use telchar_file::{IncrementalUpdate, PdfFile, Version};
use telchar_syntax::{Dictionary, Object, ObjectId, PdfString};

fn page() -> PageBuilder {
    PageBuilder::new(Rect::from_size(100.0, 100.0))
}

fn finish(mut doc: DocumentBuilder) -> Vec<u8> {
    if doc.page_count() == 0 {
        doc.add_page(page()).unwrap();
    }
    let bytes = doc.finish().unwrap();
    assert_eq!(Document::open(&bytes).unwrap().check(), vec![]);
    bytes
}

fn id(layers: &Layers, name: &str) -> ObjectId {
    layers.groups().iter().find(|g| g.name == name).unwrap().id
}

#[test]
fn initial_states_and_content() {
    let mut doc = DocumentBuilder::new();
    let text = doc.add_layer(Layer::new("Text")).unwrap();
    let grid = doc.add_layer(Layer::new("Gitter – grob").hidden().locked()).unwrap();
    let mut p = page();
    p.begin_layer(text).begin_layer(grid).content().rect(1.0, 1.0, 2.0, 2.0).fill(FillRule::NonZero);
    p.end_layer().content().rect(3.0, 3.0, 4.0, 4.0).fill(FillRule::NonZero);
    p.end_layer().content().rect(5.0, 5.0, 6.0, 6.0).fill(FillRule::NonZero);
    doc.add_page(p).unwrap();
    let bytes = finish(doc);
    let doc = Document::open(&bytes).unwrap();
    let mut layers = doc.layers().unwrap().unwrap();
    assert!(layers.is_on(id(&layers, "Text")) && !layers.is_on(id(&layers, "Gitter – grob")));
    let default = doc.catalog().get_dictionary("OCProperties").unwrap().get_dictionary("D").unwrap().clone();
    assert_eq!(default.get_array("Order").unwrap().len(), 2, "all layers are listed");
    assert_eq!(default.get_array("Locked"), default.get_array("OFF"));

    let page = &doc.pages().unwrap()[0];
    let operations = parse_content(&doc.page_content(page).unwrap()).unwrap();
    let filled = |layers: &Layers| -> Vec<f64> {
        let visible = layers.visible_operations(&doc, &page.resources, &operations).unwrap();
        let shown = operations.iter().zip(visible).filter(|(o, v)| *v && o.operator == b"re");
        shown.map(|(o, _)| o.operands[0].as_number().unwrap()).collect()
    };
    assert_eq!(filled(&layers), [3.0, 5.0]);
    let (text, grid) = (id(&layers, "Text"), id(&layers, "Gitter – grob"));
    layers.set(grid, true);
    assert_eq!(filled(&layers), [1.0, 3.0, 5.0]);
    layers.set(text, false);
    assert_eq!(filled(&layers), [5.0], "a hidden layer hides the layers inside of it");
}

#[test]
fn membership() {
    let mut doc = DocumentBuilder::new();
    let a = doc.add_layer(Layer::new("A")).unwrap();
    let b = doc.add_layer(Layer::new("B")).unwrap();
    let l = Visibility::Layer;
    let not = Visibility::unless;
    // The results for both on, only A, only B, none.
    let conditions = [
        (l(a), [true, true, false, false]),
        (not(a), [false, false, true, true]),
        (Visibility::All(vec![l(a), l(b)]), [true, false, false, false]),
        (Visibility::Any(vec![l(a), l(b)]), [true, true, true, false]),
        (Visibility::All(vec![not(a), not(b)]), [false, false, false, true]),
        (Visibility::Any(vec![not(a), not(b)]), [false, true, true, true]),
        (Visibility::All(vec![l(a), not(b)]), [false, true, false, false]),
        (Visibility::Not(Box::new(Visibility::Any(vec![l(a), not(b)]))), [false, false, true, false]),
    ];
    let mut p = page();
    for (condition, _) in &conditions {
        let content = doc.add_visibility(condition).unwrap();
        p.begin_layer(content).end_layer();
    }
    doc.add_page(p).unwrap();
    let bytes = finish(doc);
    let doc = Document::open(&bytes).unwrap();
    let mut layers = doc.layers().unwrap().unwrap();
    let lists = doc.pages().unwrap()[0].resources.get_dictionary("Properties").unwrap().clone();
    let (a, b) = (id(&layers, "A"), id(&layers, "B"));
    for (case, (on_a, on_b)) in [(true, true), (true, false), (false, true), (false, false)].into_iter().enumerate() {
        layers.set(a, on_a);
        layers.set(b, on_b);
        for (i, (condition, expected)) in conditions.iter().enumerate() {
            let list = lists.get_bytes(format!("MC{}", i + 1).as_bytes()).unwrap();
            assert_eq!(layers.is_visible(&doc, list).unwrap(), expected[case], "{condition:?} {on_a} {on_b}");
        }
    }
}

#[test]
fn radio_groups_lists_and_configurations() {
    let mut doc = DocumentBuilder::new();
    let [en, de, notes] = ["English", "Deutsch", "Notes"].map(|n| {
        let layer = Layer::new(n);
        doc.add_layer(if n == "English" { layer } else { layer.hidden() }).unwrap()
    });
    doc.add_layer_alternatives(vec![en, de]);
    doc.set_layer_list(vec![
        LayerList::Labelled("Languages".into(), vec![LayerList::Layer(en), LayerList::Layer(de)]),
        LayerList::Layer(notes),
        LayerList::Nested(vec![]),
    ]);
    doc.add_layer_configuration(LayerConfiguration {
        name: "Alles Deutsch".into(),
        creator: Some("Telchar".into()),
        base: BaseState::Off,
        on: vec![de],
        ..LayerConfiguration::default()
    });
    doc.add_layer_configuration(LayerConfiguration {
        name: "With notes".into(),
        base: BaseState::Unchanged,
        on: vec![notes],
        ..LayerConfiguration::default()
    });
    let bytes = finish(doc);
    let doc = Document::open(&bytes).unwrap();
    let mut layers = doc.layers().unwrap().unwrap();
    let [en, de, notes] = ["English", "Deutsch", "Notes"].map(|n| id(&layers, n));
    let on = |layers: &Layers| [en, de, notes].map(|l| layers.is_on(l));
    assert_eq!(on(&layers), [true, false, false]);
    layers.set(de, true);
    assert_eq!(on(&layers), [false, true, false], "the alternative is turned off");
    layers.set(de, false);
    assert_eq!(on(&layers), [false, false, false], "and not turned on again");
    let names = layers.configurations(&doc).unwrap();
    assert_eq!(names, [Some("Alles Deutsch".to_owned()), Some("With notes".to_owned())]);
    layers.select_configuration(&doc, 0).unwrap();
    assert_eq!(on(&layers), [false, true, false]);
    layers.select_configuration(&doc, 1).unwrap();
    assert_eq!(on(&layers), [false, true, true]);
    layers.set(en, true);
    assert_eq!(on(&layers), [true, false, true], "radio groups are inherited from the default configuration");
    assert!(layers.select_configuration(&doc, 2).is_err());
}

/// The example of 8.11.4.4, and the language rules.
#[test]
fn automatic_states() {
    let mut doc = DocumentBuilder::new();
    let mut add = |name: &str, usage: LayerUsage| doc.add_layer(Layer::new(name).with_usage(usage)).unwrap();
    add("20000", LayerUsage { zoom: Some((None, Some(1.0))), ..LayerUsage::default() });
    add("10000", LayerUsage { zoom: Some((Some(1.0), Some(2.0))), ..LayerUsage::default() });
    add("1000", LayerUsage { zoom: Some((Some(2.0), Some(20.0))), export: Some(false), ..LayerUsage::default() });
    add("print", LayerUsage { print: Some(false), print_kind: Some("Watermark".into()), ..LayerUsage::default() });
    for (language, preferred) in [("de-DE", true), ("de-AT", false), ("en", true)] {
        add(language, LayerUsage { language: Some((language.into(), preferred)), ..LayerUsage::default() });
    }
    let info = LayerUsage {
        creator: Some(("Telchar".into(), "Technical".into())),
        user: Some((UserKind::Organisation, vec!["A".into(), "B".into()])),
        page_element: Some(PageElement::Logo),
        view: Some(false),
        ..LayerUsage::default()
    };
    add("info", info);
    let bytes = finish(doc);
    let doc = Document::open(&bytes).unwrap();
    let initial = doc.layers().unwrap().unwrap();
    let off = |layers: &Layers| -> Vec<String> {
        layers.groups().iter().filter(|g| !layers.is_on(g.id)).map(|g| g.name.clone()).collect()
    };
    assert!(off(&initial).is_empty(), "nothing is applied automatically when reading");
    let after = |event, context: &LayerContext| {
        let mut layers = initial.clone();
        layers.apply_event(event, context);
        off(&layers)
    };
    let zoom = |zoom| LayerContext { zoom: Some(zoom), ..LayerContext::default() };
    assert_eq!(after(LayerEvent::View, &zoom(0.5)), ["10000", "1000", "info"]);
    assert_eq!(after(LayerEvent::View, &zoom(1.0)), ["20000", "1000", "info"]);
    assert_eq!(after(LayerEvent::View, &zoom(20.0)), ["20000", "10000", "1000", "info"]);
    assert_eq!(after(LayerEvent::View, &LayerContext::default()), ["info"]);
    assert_eq!(after(LayerEvent::Print, &zoom(1.0)), ["print"]);
    assert_eq!(after(LayerEvent::Export, &zoom(1.0)), ["1000"]);
    let language = |l: &str| LayerContext { language: Some(l.into()), ..LayerContext::default() };
    assert_eq!(after(LayerEvent::View, &language("de-at")), ["de-DE", "en", "info"], "exact match");
    assert_eq!(after(LayerEvent::View, &language("de-CH")), ["de-AT", "en", "info"], "preferred partial match");
    assert_eq!(after(LayerEvent::View, &language("fr")), ["de-DE", "de-AT", "en", "info"]);
}

#[test]
fn intents() {
    let mut doc = DocumentBuilder::new();
    let design = Layer { intents: vec![Intent::Design], ..Layer::new("Design").hidden() };
    let design = doc.add_layer(design).unwrap();
    let both = Layer { intents: vec![Intent::Design, Intent::View], ..Layer::new("Both").hidden() };
    let both = doc.add_layer(both).unwrap();
    let mixed = doc.add_visibility(&Visibility::Any(vec![Visibility::Layer(design), Visibility::Layer(both)])).unwrap();
    let mut p = page();
    for content in [design.into(), both.into(), mixed] {
        p.begin_layer(content).end_layer();
    }
    doc.add_page(p).unwrap();
    let bytes = finish(doc);
    let doc = Document::open(&bytes).unwrap();
    let layers = doc.layers().unwrap().unwrap();
    let lists = doc.pages().unwrap()[0].resources.get_dictionary("Properties").unwrap().clone();
    let visible = |name: &str| layers.is_visible(&doc, lists.get(name).unwrap()).unwrap();
    assert!(visible("MC1"), "viewers do not use groups with other intents");
    assert!(!visible("MC2"));
    assert!(!visible("MC3"), "only the group with a matching intent counts");
}

#[test]
fn xobjects_and_annotations() {
    let mut doc = DocumentBuilder::new();
    let layer = doc.add_layer(Layer::new("L").hidden()).unwrap();
    let mut form = FormBuilder::new(Rect::from_size(10.0, 10.0));
    form.begin_layer(layer).end_layer();
    let form = doc.add_form(form).unwrap();
    doc.set_visibility(form, layer).unwrap();
    let condition: OptionalContent = doc.add_visibility(&Visibility::unless(layer)).unwrap();
    let mut p = page();
    let name = p.add_xobject(form);
    p.content().draw_xobject(&name);
    let mut link = Link::new(Rect::from_size(10.0, 10.0), Target::Uri("https://example.com".into()));
    link.visibility = Some(condition);
    p.add_link_annotation(link);
    doc.add_page(p).unwrap();
    let bytes = finish(doc);
    let doc = Document::open(&bytes).unwrap();
    let layers = doc.layers().unwrap().unwrap();
    let page = &doc.pages().unwrap()[0];
    let link = doc.file().resolve(&page.dict.get_array("Annots").unwrap()[0]).unwrap();
    assert!(layers.is_visible(&doc, link.as_dictionary().unwrap().get("OC").unwrap()).unwrap());
    let form = page.resources.get_dictionary("XObject").unwrap().get_reference("X1").unwrap();
    let form = doc.file().get_dictionary(form).unwrap();
    assert!(!layers.is_visible(&doc, form.get("OC").unwrap()).unwrap());
}

#[test]
fn requirements_for_writing() {
    let mut old = DocumentBuilder::with_version(Version { major: 1, minor: 4 });
    assert!(old.add_layer(Layer::new("a")).is_err());
    let mut old = DocumentBuilder::with_version(Version { major: 1, minor: 5 });
    assert!(old.add_layer(Layer::new("a").locked()).is_err());
    let a = old.add_layer(Layer::new("a")).unwrap();
    let b = old.add_layer(Layer::new("b")).unwrap();
    let mixed = Visibility::All(vec![Visibility::Layer(a), Visibility::unless(b)]);
    assert!(old.add_visibility(&mixed).is_err(), "VE requires PDF 1.6");
    assert!(old.add_visibility(&Visibility::Any(vec![])).is_err());

    // A layer of another document, which has more objects.
    let mut other = DocumentBuilder::new();
    for _ in 0..5 {
        other.add_object(Dictionary::new());
    }
    let foreign = other.add_layer(Layer::new("x")).unwrap();
    let fails = |change: &dyn Fn(&mut DocumentBuilder, [LayerId; 2])| {
        let mut doc = DocumentBuilder::new();
        let layers = ["a", "b"].map(|n| doc.add_layer(Layer::new(n)).unwrap());
        change(&mut doc, layers);
        doc.add_page(PageBuilder::new(Rect::a4())).unwrap();
        doc.finish().is_err()
    };
    assert!(!fails(&|_, _| {}));
    assert!(fails(&|d, [a, b]| d.add_layer_alternatives(vec![a, b])), "both are visible");
    assert!(fails(&|d, _| d.add_layer_alternatives(vec![foreign])));
    assert!(fails(&|d, [a, _]| d.set_layer_list(vec![LayerList::Layer(a), LayerList::Layer(a)])));
    assert!(fails(&|d, _| d.set_layer_list(vec![LayerList::Layer(foreign)])));
    let both = |l| LayerConfiguration { on: vec![l], off: vec![l], ..LayerConfiguration::default() };
    assert!(fails(&|d, [a, _]| d.add_layer_configuration(both(a))));
    assert!(fails(&|d, _| d.set_catalog_entry("OCProperties", Dictionary::new()).unwrap()));
    let mut doc = DocumentBuilder::new();
    assert!(doc.add_visibility(&Visibility::unless(foreign)).is_err());
    assert!(doc.set_visibility(foreign.object(), foreign).is_err());
    let mut deep = Visibility::Layer(foreign);
    for _ in 0..100 {
        deep = Visibility::Not(Box::new(deep));
    }
    assert!(doc.add_visibility(&deep).is_err());

    let mut base = DocumentBuilder::new();
    base.add_page(PageBuilder::new(Rect::a4())).unwrap();
    let base = finish(base);
    let file = PdfFile::parse(&base).unwrap();
    let mut source = DocumentBuilder::new();
    let layer = source.add_layer(Layer::new("a")).unwrap();
    assert!(source.copy_to_update(layer.object(), &mut IncrementalUpdate::new(&file)).is_err());
}

type Edit<'e> = &'e dyn Fn(&mut IncrementalUpdate<'_, '_>, &mut Dictionary, &mut Dictionary);

/// Changes the optional content properties and the default configuration.
fn findings(base: &[u8], change: Edit<'_>) -> Vec<String> {
    let file = PdfFile::parse(base).unwrap();
    let root = file.root().unwrap();
    let mut catalog = file.get_dictionary(root).unwrap();
    let mut properties = catalog.get_dictionary("OCProperties").unwrap().clone();
    let mut default = properties.get_dictionary("D").unwrap().clone();
    let mut update = IncrementalUpdate::new(&file);
    change(&mut update, &mut properties, &mut default);
    if properties.contains_key("D") {
        properties.set("D", default);
    }
    catalog.set("OCProperties", properties);
    update.set(root, catalog).unwrap();
    let bytes = update.write().unwrap();
    Document::open(&bytes).unwrap().check().iter().map(ToString::to_string).collect()
}

#[test]
fn diagnostics() {
    let mut doc = DocumentBuilder::new();
    for name in ["a", "b"] {
        doc.add_layer(Layer::new(name)).unwrap();
    }
    let base = finish(doc);
    let groups: Vec<ObjectId> =
        Document::open(&base).unwrap().layers().unwrap().unwrap().groups().iter().map(|g| g.id).collect();
    let refs = |ids: &[ObjectId]| Object::Array(ids.iter().map(|&i| i.into()).collect());
    let one = |text: &str, change: Edit<'_>| {
        let found = findings(&base, change);
        assert!(found.iter().any(|m| m.contains(text)), "{text}: {found:?}");
    };
    assert_eq!(findings(&base, &|_, _, _| {}), Vec::<String>::new());
    one("BaseState of the default", &|_, _, d| d.set("BaseState", Object::name("OFF")));
    one("Intent of the default", &|_, _, d| d.set("Intent", Object::name("All")));
    one("both in ON and OFF", &|_, _, d| {
        d.set("ON", refs(&groups));
        d.set("OFF", refs(&groups[..1]));
    });
    one("more than one group", &|_, _, d| d.set("RBGroups", Object::Array(vec![refs(&groups)])));
    one("Order contains", &|_, _, d| d.set("Order", Object::Array(vec![1.into()])));
    one("usage application dictionary", &|_, _, d| {
        d.set("AS", Object::Array(vec![Dictionary::new().with("Event", Object::name("Zoom")).into()]));
    });
    one("configuration D", &|_, p, _| {
        p.remove(b"D");
    });
    one("not listed in OCProperties", &|_, p, _| p.set("OCGs", refs(&groups[..1])));
    one("shall have a Name", &|u, p, _| {
        let group = u.add(Dictionary::new().with("Type", Object::name("OCG")));
        p.set("OCGs", refs(&[groups[0], groups[1], group]));
    });
    one("shall be an array", &|_, p, _| p.set("OCGs", PdfString::literal("x")));

    let ocmd = || Dictionary::new().with("Type", Object::name("OCMD"));
    let expression = |items: Vec<Object>| ocmd().with("VE", Object::Array(items));
    one("invalid policy", &|u, _, _| {
        u.add(ocmd().with("P", Object::name("Some")));
    });
    one("Not shall have one", &|u, _, _| {
        u.add(expression(vec![Object::name("Not"), groups[0].into(), groups[1].into()]));
    });
    one("operands are missing", &|u, _, _| {
        u.add(expression(vec![Object::name("And")]));
    });
    one("operator shall be", &|u, _, _| {
        u.add(expression(vec![Object::name("Xor"), groups[0].into()]));
    });
    one("OC of object", &|u, _, _| {
        let annotation = Dictionary::new().with("Rect", Rect::from_size(1.0, 1.0).to_object());
        let wrong = u.add(Dictionary::new());
        u.add(annotation.with("OC", wrong));
    });
    one("nested too deeply", &|u, _, _| {
        let cycle = u.allocate();
        u.set(cycle, Object::Array(vec![Object::name("Not"), cycle.into()])).unwrap();
        u.add(ocmd().with("VE", cycle));
    });
    let deleted = ObjectId { number: 999, generation: 0 };
    let found = findings(&base, &|u, _, d| {
        d.set("OFF", refs(&[groups[0], deleted]));
        u.add(ocmd().with("OCGs", Object::Array(vec![Object::Null, deleted.into()])));
    });
    assert_eq!(found, Vec::<String>::new(), "references to deleted groups are ignored");
}

/// Forms inside of layers, with layers inside of forms and entries `OC`.
#[test]
fn visibility_across_nested_forms() {
    let mut doc = DocumentBuilder::new();
    let outer = doc.add_layer(Layer::new("Outer")).unwrap();
    let inner = doc.add_layer(Layer::new("Inner")).unwrap();
    let whole = doc.add_layer(Layer::new("Whole")).unwrap();
    let area = Rect::from_size(9.0, 9.0);
    let mut small = FormBuilder::new(area);
    small.content().rect(3.0, 0.0, 1.0, 1.0).fill(FillRule::NonZero);
    let small = doc.add_form(small).unwrap();
    doc.set_visibility(small, whole).unwrap();
    let mut large = FormBuilder::new(area);
    large.begin_layer(inner).content().rect(2.0, 0.0, 1.0, 1.0).fill(FillRule::NonZero);
    let name = large.end_layer().resources().add(ResourceKind::XObject, small);
    large.content().draw_xobject(&name).rect(4.0, 0.0, 1.0, 1.0).fill(FillRule::NonZero);
    let large = doc.add_form(large).unwrap();
    let mut p = page();
    let name = p.resources().add(ResourceKind::XObject, large);
    p.content().rect(1.0, 0.0, 1.0, 1.0).fill(FillRule::NonZero);
    p.begin_layer(outer).content().draw_xobject(&name);
    p.end_layer();
    doc.add_page(p).unwrap();
    let bytes = finish(doc);
    let doc = Document::open(&bytes).unwrap();
    let page = &doc.pages().unwrap()[0];
    let mut layers = doc.layers().unwrap().unwrap();

    fn filled(content: &VisibleContent, out: &mut Vec<f64>) {
        for (index, operation) in content.operations.iter().enumerate() {
            if content.visible[index] && operation.operator == b"re" {
                out.push(operation.operands[0].as_number().unwrap());
            }
            content.forms.iter().filter(|(at, _)| *at == index).for_each(|(_, form)| filled(form, out));
        }
    }
    let mut check = |on: [&str; 3], expected: &[f64]| {
        for name in ["Outer", "Inner", "Whole"] {
            let layer = id(&layers, name);
            layers.set(layer, on.contains(&name));
        }
        let mut found = Vec::new();
        filled(&layers.visible_content(&doc, page).unwrap(), &mut found);
        assert_eq!(found, expected, "{on:?}");
    };
    check(["Outer", "Inner", "Whole"], &[1.0, 2.0, 3.0, 4.0]);
    check(["Outer", "", "Whole"], &[1.0, 3.0, 4.0]);
    check(["Outer", "Inner", ""], &[1.0, 2.0, 4.0]);
    check(["", "Inner", "Whole"], &[1.0]);
}
