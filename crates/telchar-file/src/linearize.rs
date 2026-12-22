//! Planning of linearized files (Annex F): which object belongs to which
//! part of the file. The assembly of the file is in `linearized`.
//!
//! The writer keeps to the recommended layout: catalog and hint stream, the
//! first page with everything it needs, the other pages, objects shared by
//! them, and then everything that no page needs (ADR 0008).

use crate::hints::DENOMINATOR;
use std::collections::{BTreeMap, BTreeSet};
use telchar_filters::{DecodeLimits, decode_stream};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result};

pub(crate) type Objects = BTreeMap<u32, IndirectBody>;

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, message)
}

/// The page objects in page order, and the other nodes of the page tree.
/// `visit` gets every page with the inheritable attributes of its ancestors.
pub(crate) struct PageTree {
    pub(crate) pages: Vec<ObjectId>,
    pub(crate) nodes: Vec<ObjectId>,
    /// Inherited attributes that a page does not have itself.
    inherited: Vec<Dictionary>,
}

impl PageTree {
    /// `get` finds the objects, except streams.
    pub(crate) fn read(root: Option<ObjectId>, get: &dyn Fn(ObjectId) -> Option<Object>) -> Result<Self> {
        let root = root.ok_or_else(|| bad("catalog Pages shall be an indirect reference"))?;
        let mut tree = Self { pages: Vec::new(), nodes: Vec::new(), inherited: Vec::new() };
        let mut seen = BTreeSet::new();
        let mut stack = vec![(root, Dictionary::new())];
        while let Some((id, above)) = stack.pop() {
            if !seen.insert(id) {
                return Err(bad(format!("page tree node {id} is referenced more than once (7.7.3.2)")));
            }
            let Some(Object::Dictionary(d)) = get(id) else {
                return Err(bad(format!("page tree node {id} is not a dictionary")));
            };
            // The values can be indirect objects (7.3.10).
            let value = |key: &str| match d.get(key) {
                Some(Object::Reference(id)) => get(*id),
                other => other.cloned(),
            };
            let mut attributes = Dictionary::new();
            for key in ["Resources", "MediaBox", "CropBox", "Rotate"] {
                if let Some(value) = d.get(key).or_else(|| above.get(key)) {
                    attributes.set(key, value.clone());
                }
            }
            if value("Type").is_some_and(|t| t.as_name().is_some_and(|t| *t == "Page")) {
                for (key, _) in d.iter() {
                    attributes.remove(key.as_bytes());
                }
                tree.pages.push(id);
                tree.inherited.push(attributes);
                continue;
            }
            tree.nodes.push(id);
            let Some(Object::Array(kids)) = value("Kids") else {
                return Err(bad(format!("page tree node {id} has no Kids array")));
            };
            for kid in kids.iter().rev() {
                let kid = kid.as_reference().ok_or_else(|| bad("Kids shall contain indirect references"))?;
                stack.push((kid, attributes.clone()));
            }
        }
        Ok(tree)
    }
}

/// The references in an object, in order.
pub(crate) fn references(body: &IndirectBody) -> Vec<u32> {
    let mut out = Vec::new();
    let mut stack: Vec<&Object> = Vec::new();
    match body {
        IndirectBody::Object(o) => stack.push(o),
        IndirectBody::Stream(s) => stack.extend(s.dict.iter().map(|(_, v)| v)),
    }
    if matches!(body, IndirectBody::Stream(_)) {
        stack.reverse();
    }
    while let Some(object) = stack.pop() {
        match object {
            Object::Reference(id) if id.generation == 0 => out.push(id.number),
            Object::Array(items) => stack.extend(items.iter().rev()),
            Object::Dictionary(d) => {
                let from = stack.len();
                stack.extend(d.iter().map(|(_, v)| v));
                stack[from..].reverse();
            }
            _ => {}
        }
    }
    out
}

/// Replaces the object numbers. References to objects that do not exist are
/// equivalent to null (7.3.10) and become null, so that they do not refer to
/// another object by accident.
pub(crate) fn renumber(object: &mut Object, numbers: &BTreeMap<u32, u32>) {
    match object {
        Object::Reference(id) => match numbers.get(&id.number) {
            Some(&number) if id.generation == 0 => id.number = number,
            _ => *object = Object::Null,
        },
        Object::Array(items) => items.iter_mut().for_each(|o| renumber(o, numbers)),
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, o)| renumber(o, numbers)),
        _ => {}
    }
}

/// Objects of the document that belong together in part 9 (F.3.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Category {
    PageTree,
    Thumbnails,
    SharedThumbnails,
    Outline,
    Threads,
    Destinations,
    Information,
    Form,
    Structure,
    PageLabels,
    Renditions,
    EmbeddedFiles,
    Other,
}

/// Which object is where. All numbers are those before renumbering.
#[derive(Debug)]
pub(crate) struct Plan {
    /// Page number of the first page (`P`).
    pub(crate) first_page: usize,
    pub(crate) page_count: usize,
    /// Part 4; the catalog is the first object.
    pub(crate) document: Vec<u32>,
    /// Part 6 and 7: the first page, then the others in page order.
    pub(crate) pages: Vec<PagePlan>,
    /// Part 8.
    pub(crate) shared: Vec<u32>,
    /// Part 9.
    pub(crate) other: Vec<(Category, Vec<u32>)>,
    /// The number of objects of the outline that follow the page object of
    /// the first page, if the outline is shown on opening (F.3.5).
    pub(crate) first_outline: usize,
    /// The entries of the shared object hint table for the first page: the
    /// number of objects of each.
    pub(crate) first_groups: Vec<usize>,
    /// The shared objects that the form, the structure and the renditions
    /// refer to.
    pub(crate) category_references: BTreeMap<Category, Vec<u32>>,
    /// The categories that need a hint table although they have no objects
    /// of their own (Table F.2).
    pub(crate) required: Vec<Category>,
    /// The pages with thumbnail images in page order, and the number of
    /// objects of each image.
    pub(crate) thumbnails: Vec<(usize, usize)>,
}

#[derive(Debug, Default)]
pub(crate) struct PagePlan {
    /// The page object and the objects that only this page needs; for the
    /// first page all objects that it needs.
    pub(crate) objects: Vec<u32>,
    /// The content streams, which are adjacent.
    pub(crate) contents: Vec<u32>,
    /// Shared objects that the page needs, and where its contents first
    /// refer to them. Empty for the first page (Table F.4 item 3).
    pub(crate) shared: Vec<(u32, u32)>,
}

pub(crate) struct Planner<'o> {
    objects: &'o Objects,
    /// Objects that are not part of any page although one refers to them.
    outside: BTreeSet<u32>,
    /// The beads of articles, and the page of each.
    beads: BTreeMap<u32, u32>,
}

impl<'o> Planner<'o> {
    pub(crate) fn new(objects: &'o Objects, root: ObjectId, info: Option<ObjectId>, tree: &PageTree) -> Self {
        let mut planner = Self { objects, outside: BTreeSet::new(), beads: BTreeMap::new() };
        let empty = Dictionary::new();
        let catalog = planner.dictionary(root.number).unwrap_or(&empty);
        let parts = |b: &IndirectBody| {
            b.dictionary().is_some_and(|d| ["DPart", "DPartRoot", "EmbeddedFile"].iter().any(|t| d.has_type(t)))
        };
        let mut outside: BTreeSet<u32> = tree.pages.iter().chain(&tree.nodes).map(|id| id.number).collect();
        // Type is optional in document parts.
        let part = |page: &ObjectId| planner.dictionary(page.number)?.get_reference("DPart").map(|id| id.number);
        outside.extend(tree.pages.iter().filter_map(part));
        outside.extend(planner.document(root, catalog));
        outside.extend(planner.structure(catalog));
        outside.extend(info.map(|i| i.number));
        outside.extend(objects.iter().filter(|(_, b)| parts(b)).map(|(&n, _)| n));
        let beads = planner.beads(catalog, &tree.pages);
        // Nobody knows where the others are.
        let lost = |n: &u32| !beads.contains_key(n);
        outside.extend(planner.threads(catalog).into_iter().flat_map(|(_, beads)| beads).filter(lost));
        planner.outside = outside;
        planner.beads = beads;
        planner
    }

    /// The article threads (12.4.3) and their beads.
    fn threads(&self, catalog: &Dictionary) -> Vec<(u32, Vec<u32>)> {
        let mut seen = BTreeSet::new();
        let threads = self.entry(catalog, "Threads").as_array().map(refs).unwrap_or_default();
        let mut beads = |thread: &u32| {
            let mut beads = Vec::new();
            let mut next = self.dictionary(*thread).and_then(|d| d.get_reference("F"));
            while let Some((id, d)) = next.and_then(|id| Some((id, self.dictionary(id.number)?))) {
                if !seen.insert(id.number) {
                    break;
                }
                beads.push(id.number);
                next = d.get_reference("N");
            }
            beads
        };
        let known = threads.into_iter().filter(|&t| self.dictionary(t).is_some());
        known.map(|thread| (thread, beads(&thread))).collect()
    }

    /// The page of each bead, according to `P` of the bead or `B` of a page.
    fn beads(&self, catalog: &Dictionary, pages: &[ObjectId]) -> BTreeMap<u32, u32> {
        let mut out = BTreeMap::new();
        let threads = self.threads(catalog);
        if threads.is_empty() {
            return out;
        }
        let known: BTreeSet<u32> = pages.iter().map(|p| p.number).collect();
        for page in pages {
            let listed = self.dictionary(page.number).and_then(|d| self.entry(d, "B").as_array());
            out.extend(listed.map(refs).unwrap_or_default().into_iter().map(|bead| (bead, page.number)));
        }
        for bead in threads.into_iter().flat_map(|(_, beads)| beads) {
            let page = self.dictionary(bead).and_then(|d| d.get_reference("P")).map(|p| p.number);
            out.extend(page.filter(|p| known.contains(p)).map(|page| (bead, page)));
        }
        out
    }

    /// The structure elements and the nodes of the document parts.
    pub(crate) fn hierarchies(&self, catalog: &Dictionary) -> Vec<u32> {
        let parts = self.objects.iter().filter(|(_, b)| b.dictionary().is_some_and(crate::hybrid::is_part));
        let root = catalog.get_reference("StructTreeRoot").map(|r| r.number);
        self.structure(catalog).into_iter().chain(parts.map(|(&n, _)| n)).chain(root).collect()
    }

    /// Part 4: the catalog and what is needed to open the document (F.3.5).
    fn document(&self, root: ObjectId, catalog: &Dictionary) -> Vec<u32> {
        let mut document = vec![root.number];
        for key in ["ViewerPreferences", "PageMode", "OpenAction", "AcroForm"] {
            let number = catalog.get_reference(key).map(|r| r.number);
            document.extend(number.filter(|n| self.objects.contains_key(n) && !document.contains(n)));
        }
        let threads = catalog.get_reference("Threads").map(|r| r.number).filter(|n| self.objects.contains_key(n));
        for number in threads.into_iter().chain(self.threads(catalog).into_iter().map(|(thread, _)| thread)) {
            if !document.contains(&number) {
                document.push(number);
            }
        }
        document
    }

    /// A page object, followed by everything that the page needs.
    pub(crate) fn page(&self, page: u32) -> Vec<u32> {
        let mut closure = vec![page];
        // Thumbnail images belong to part 9 (F.3.10).
        let roots = self.dictionary(page).into_iter().flat_map(Dictionary::iter).filter(|(k, _)| *k != "Thumb");
        let roots: Vec<u32> = roots.flat_map(|(_, value)| references(&IndirectBody::Object(value.clone()))).collect();
        let elsewhere = |n: &u32| self.outside.contains(n) || self.beads.get(n).is_some_and(|p| *p != page);
        closure.extend(self.follow(roots, elsewhere));
        closure
    }

    fn dictionary(&self, number: u32) -> Option<&Dictionary> {
        self.objects.get(&number)?.dictionary()
    }

    /// Follows references to other objects; streams stay references.
    fn resolve<'s>(&'s self, object: &'s Object) -> &'s Object {
        let mut object = object;
        for _ in 0..32 {
            match object {
                Object::Reference(id) => match self.objects.get(&id.number) {
                    Some(IndirectBody::Object(next)) => object = next,
                    Some(IndirectBody::Stream(_)) => return object,
                    None => return &Object::Null,
                },
                _ => return object,
            }
        }
        &Object::Null
    }

    fn entry<'s>(&'s self, d: &'s Dictionary, key: &str) -> &'s Object {
        d.get(key).map_or(&Object::Null, |o| self.resolve(o))
    }

    /// Everything that the objects refer to, directly or indirectly, in the
    /// order in which it is found; without objects in `stop`.
    pub(crate) fn closure(&self, roots: impl IntoIterator<Item = u32>, stop: &BTreeSet<u32>) -> Vec<u32> {
        self.follow(roots, |n| stop.contains(n))
    }

    fn follow(&self, roots: impl IntoIterator<Item = u32>, stop: impl Fn(&u32) -> bool) -> Vec<u32> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack: Vec<u32> = roots.into_iter().collect();
        stack.reverse();
        while let Some(number) = stack.pop() {
            if stop(&number) || !seen.insert(number) {
                continue;
            }
            let Some(body) = self.objects.get(&number) else { continue };
            out.push(number);
            stack.extend(references(body).into_iter().rev());
        }
        out
    }

    /// The structure elements (14.7.2) and their root, which belong to the
    /// document even if a link of a page refers to one (F.3.10).
    fn structure(&self, catalog: &Dictionary) -> Vec<u32> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack: Vec<&Object> = catalog.get("StructTreeRoot").into_iter().collect();
        while let Some(kid) = stack.pop() {
            let d = match kid {
                Object::Reference(id) => {
                    if !seen.insert(id.number) {
                        continue;
                    }
                    match self.objects.get(&id.number) {
                        Some(IndirectBody::Object(o @ Object::Array(_))) => {
                            stack.push(o);
                            continue;
                        }
                        Some(IndirectBody::Object(Object::Dictionary(d))) => {
                            if d.has_type("OBJR") || d.has_type("MCR") {
                                continue;
                            }
                            out.push(id.number);
                            d
                        }
                        _ => continue,
                    }
                }
                Object::Array(items) => {
                    stack.extend(items.iter().rev());
                    continue;
                }
                Object::Dictionary(d) => d,
                _ => continue,
            };
            stack.extend(d.get("K"));
        }
        out
    }

    /// The page that is shown first: that of `OpenAction` (F.3.7).
    fn first_page(&self, catalog: &Dictionary, pages: &[ObjectId]) -> usize {
        let mut target = self.entry(catalog, "OpenAction");
        if let Object::Dictionary(action) = target {
            if action.get_name("S").is_some_and(|s| *s == "GoToDp") {
                let page = match self.entry(action, "Dp") {
                    Object::Dictionary(part) => part.get_reference("Start"),
                    _ => None,
                };
                return page.and_then(|page| pages.iter().position(|p| *p == page)).unwrap_or(0);
            }
            if !action.get_name("S").is_some_and(|s| *s == "GoTo") {
                return 0;
            }
            target = self.entry(action, "D");
        }
        let named = match target {
            Object::Name(name) => match self.entry(catalog, "Dests") {
                Object::Dictionary(d) => d.get_bytes(name.as_bytes()).map(|o| self.resolve(o)),
                _ => None,
            },
            Object::String(name) => match self.entry(catalog, "Names") {
                Object::Dictionary(names) => names.get("Dests").and_then(|t| self.find_name(t, name.as_bytes())),
                _ => None,
            },
            _ => None,
        };
        target = named.unwrap_or(target);
        if let Object::Dictionary(d) = target {
            target = self.entry(d, "D");
        }
        let page = target.as_array().and_then(<[Object]>::first).and_then(Object::as_reference);
        page.and_then(|page| pages.iter().position(|p| *p == page)).unwrap_or(0)
    }

    /// Looks up a name in a name tree (7.9.6).
    fn find_name<'s>(&'s self, root: &'s Object, name: &[u8]) -> Option<&'s Object> {
        let mut stack = vec![root];
        let mut visited = 0;
        while let Some(node) = stack.pop() {
            visited += 1;
            if visited > self.objects.len() + 1 {
                return None;
            }
            let Object::Dictionary(d) = self.resolve(node) else { continue };
            if let Object::Array(pairs) = self.entry(d, "Names") {
                let found = pairs
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .find(|p| matches!(&p[0], Object::String(s) if s.as_bytes() == name));
                if let Some(pair) = found {
                    return Some(self.resolve(&pair[1]));
                }
            }
            if let Object::Array(kids) = self.entry(d, "Kids") {
                stack.extend(kids);
            }
        }
        None
    }

    /// The content streams of a page.
    pub(crate) fn contents(&self, page: u32) -> Vec<u32> {
        match self.dictionary(page).and_then(|d| d.get("Contents")) {
            Some(Object::Reference(id)) => match self.objects.get(&id.number) {
                Some(IndirectBody::Object(Object::Array(items))) => refs(items),
                _ => vec![id.number],
            },
            Some(Object::Array(items)) => refs(items),
            _ => Vec::new(),
        }
    }

    /// Orders the objects of a page as F.3.7 recommends: what is needed to
    /// interact and to paint comes first, images and replaceable fonts last.
    fn order(&self, page: u32, mut objects: Vec<u32>) -> Vec<u32> {
        let Some(d) = self.dictionary(page) else { return objects };
        let mut ranks: BTreeMap<u32, u8> = BTreeMap::new();
        for &number in &objects {
            let Some(d) = self.dictionary(number) else { continue };
            if d.get_name("Subtype").is_some_and(|s| *s == "Image") && d.contains_key("Width") {
                ranks.insert(number, 5);
            }
            // Fonts with the Nonsymbolic flag can be substituted (Table 121).
            if d.has_type("FontDescriptor") && d.get_integer("Flags").is_some_and(|f| f & 32 != 0) {
                let files = ["FontFile", "FontFile2", "FontFile3"].iter().filter_map(|k| d.get_reference(k));
                ranks.extend(files.map(|f| (f.number, 6)));
            }
        }
        ranks.extend(d.get_reference("Annots").map(|a| (a.number, 1)));
        if let Object::Array(annotations) = self.entry(d, "Annots") {
            ranks.extend(refs(annotations).into_iter().map(|a| (a, 1)));
        }
        ranks.extend(d.get_reference("Resources").map(|r| (r.number, 2)));
        ranks.extend(d.get_reference("Contents").map(|c| (c.number, 2)));
        ranks.extend(self.contents(page).into_iter().map(|c| (c, 3)));
        // A damaged page can refer to itself.
        ranks.insert(page, 0);
        objects.sort_by_key(|n| ranks.get(n).copied().unwrap_or(4));
        objects
    }

    /// Where the contents of a page first refer to each of the `shared`
    /// objects, as the numerator of Table F.4 item 5.
    fn positions(&self, page: u32, shared: &BTreeSet<u32>) -> BTreeMap<u32, u32> {
        // Not referenced from the contents: needed after everything else.
        let mut out: BTreeMap<u32, u32> = shared.iter().map(|&s| (s, DENOMINATOR + 1)).collect();
        let Some(d) = self.dictionary(page) else { return out };
        let mut content = Vec::new();
        let mut readable = true;
        for number in self.contents(page) {
            out.entry(number).and_modify(|p| *p = 0);
            if let Some(IndirectBody::Stream(s)) = self.objects.get(&number) {
                match decode_stream(s, &DecodeLimits::default()) {
                    Ok(data) => content.extend(data),
                    Err(_) => readable = false,
                }
                content.push(b'\n');
            }
        }
        let mut place = |value: &Object, position: u32| {
            let roots = references(&IndirectBody::Object(value.clone()));
            for number in self.closure(roots, &self.outside) {
                out.entry(number).and_modify(|p| *p = position.min(*p));
            }
        };
        place(&Object::Array(d.get("Group").cloned().into_iter().collect()), 0);
        let direct = |o: Option<&Object>| o.and_then(Object::as_reference).map(|r| r.number);
        let mut dictionaries: Vec<u32> = direct(d.get("Resources")).into_iter().collect();
        if let Object::Dictionary(resources) = self.entry(d, "Resources") {
            for (_, category) in resources.iter() {
                dictionaries.extend(direct(Some(category)));
                let Object::Dictionary(category) = self.resolve(category) else { continue };
                for (name, value) in category.iter() {
                    let found = if readable { find_name_token(&content, name) } else { Some(0) };
                    if let Some(at) = found {
                        // Below the denominator, as `at` is inside of the contents.
                        place(value, (at as u64 * u64::from(DENOMINATOR) / content.len().max(1) as u64) as u32);
                    }
                }
            }
        }
        for number in dictionaries {
            out.entry(number).and_modify(|p| *p = 0);
        }
        out
    }

    /// The thumbnail images in page order: the pages that have one with the
    /// number of objects, the objects of the images, and the objects that
    /// several images but nothing else refers to.
    fn thumbnails(&self, pages: &[ObjectId], assigned: &BTreeSet<u32>) -> (Vec<(usize, usize)>, Vec<u32>, Vec<u32>) {
        let image = |page: &ObjectId| self.dictionary(page.number)?.get_reference("Thumb").map(|r| r.number);
        let images = pages.iter().enumerate().filter_map(|(index, page)| Some((index, image(page)?)));
        let groups: Vec<(usize, Vec<u32>)> = images
            .map(|(index, image)| (index, self.closure([image], assigned)))
            .filter(|(_, objects)| !objects.is_empty())
            .collect();
        if groups.is_empty() {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        let mut users: BTreeMap<u32, usize> = BTreeMap::new();
        groups.iter().flat_map(|(_, objects)| objects).for_each(|n| *users.entry(*n).or_default() += 1);
        let others = self.objects.iter().filter(|(n, _)| !users.contains_key(n));
        let pages: BTreeSet<u32> = pages.iter().map(|p| p.number).collect();
        let roots = others.flat_map(|(n, body)| {
            let thumbnail = body.dictionary().filter(|_| pages.contains(n)).and_then(|d| d.get_reference("Thumb"));
            references(body).into_iter().filter(move |r| thumbnail.is_none_or(|t| t.number != *r))
        });
        let elsewhere: BTreeSet<u32> = self.follow(roots, |n| !users.contains_key(n)).into_iter().collect();
        let mut common = Vec::new();
        let mut own = Vec::new();
        let mut counts = Vec::new();
        for (index, objects) in groups {
            let before = own.len();
            for number in objects {
                if users[&number] == 1 {
                    own.push(number);
                } else if !elsewhere.contains(&number) && !common.contains(&number) {
                    common.push(number);
                }
            }
            counts.push((index, own.len() - before));
        }
        (counts, own, common)
    }

    /// The outline items in the order of F.3.10: as displayed, and then the
    /// closed parts.
    fn outline(&self, root: u32) -> Vec<u32> {
        let mut out = vec![root];
        let mut seen = BTreeSet::from([root]);
        let mut levels: std::collections::VecDeque<u32> = [root].into();
        while let Some(parent) = levels.pop_front() {
            let first = |n: u32| self.dictionary(n).and_then(|d| d.get_reference("First")).map(|r| r.number);
            let mut stack: Vec<u32> = first(parent).into_iter().collect();
            while let Some(item) = stack.pop() {
                let Some(d) = self.dictionary(item) else { continue };
                if !seen.insert(item) {
                    continue;
                }
                out.push(item);
                stack.extend(d.get_reference("Next").map(|r| r.number));
                if d.get_integer("Count").is_some_and(|c| c < 0) {
                    levels.push_back(item);
                } else {
                    stack.extend(first(item));
                }
            }
        }
        out
    }
}

fn refs(items: &[Object]) -> Vec<u32> {
    items.iter().filter_map(Object::as_reference).map(|r| r.number).collect()
}

/// Finds `/name` as a complete token.
fn find_name_token(content: &[u8], name: &Name) -> Option<usize> {
    let mut token = Vec::new();
    telchar_syntax::serialize::write_name(&mut token, name);
    content.windows(token.len()).enumerate().find_map(|(at, w)| {
        let next = content.get(at + token.len()).copied();
        (w == token && next.is_none_or(|b| !telchar_syntax::chars::is_regular(b))).then_some(at)
    })
}

/// An object that is no stream. All of them have the generation 0.
pub(crate) fn object(objects: &Objects, id: ObjectId) -> Option<Object> {
    objects.get(&id.number).filter(|_| id.generation == 0)?.as_object().cloned()
}

/// Copies inherited attributes into the pages (F.3.7, F.3.10).
pub(crate) fn push_down_attributes(objects: &mut Objects, root: ObjectId) -> Result<PageTree> {
    let catalog = objects.get(&root.number).and_then(IndirectBody::dictionary);
    let tree = PageTree::read(catalog.and_then(|c| c.get_reference("Pages")), &|id| object(objects, id))?;
    for (page, inherited) in tree.pages.iter().zip(&tree.inherited) {
        if let Some(IndirectBody::Object(Object::Dictionary(d))) = objects.get_mut(&page.number) {
            for (key, value) in inherited.iter() {
                d.insert(key.clone(), value.clone());
            }
        }
    }
    complete_threads(objects, root, &tree);
    separate_thumbnails(objects, &tree);
    Ok(tree)
}

/// Every bead names its thread, every page its beads (F.3.7 b), and the
/// information dictionary of a thread is an object of its own (F.3.10).
fn complete_threads(objects: &mut Objects, root: ObjectId, tree: &PageTree) {
    let mut beads: BTreeMap<u32, u32> = BTreeMap::new();
    let mut lists: BTreeMap<u32, Vec<Object>> = BTreeMap::new();
    let mut information = Vec::new();
    {
        let planner = Planner { objects, outside: BTreeSet::new(), beads: BTreeMap::new() };
        let Some(catalog) = planner.dictionary(root.number) else { return };
        let pages = planner.beads(catalog, &tree.pages);
        for (thread, members) in planner.threads(catalog) {
            if let Some(Object::Dictionary(info)) = planner.dictionary(thread).and_then(|d| d.get("I")) {
                information.push((thread, info.clone()));
            }
            for bead in members {
                let page = pages.get(&bead).copied();
                beads.insert(bead, thread);
                let Some(page) = page else { continue };
                let listed = planner.dictionary(page).and_then(|d| planner.entry(d, "B").as_array());
                let list = lists.entry(page).or_insert_with(|| listed.unwrap_or_default().to_vec());
                let reference = Object::Reference(ObjectId { number: bead, generation: 0 });
                if !list.contains(&reference) {
                    list.push(reference);
                }
            }
        }
    }
    let mut set = |number: u32, key: &'static str, value: Object| {
        if let Some(IndirectBody::Object(Object::Dictionary(d))) = objects.get_mut(&number) {
            d.set(key, value);
        }
    };
    for (bead, thread) in beads {
        set(bead, "T", ObjectId { number: thread, generation: 0 }.into());
    }
    for (page, list) in lists {
        set(page, "B", Object::Array(list));
    }
    for (thread, info) in information {
        let number = add_object(objects, info.into());
        if let Some(IndirectBody::Object(Object::Dictionary(d))) = objects.get_mut(&thread) {
            d.set("I", ObjectId { number, generation: 0 });
        }
    }
}

fn add_object(objects: &mut Objects, body: IndirectBody) -> u32 {
    let number = objects.keys().next_back().copied().unwrap_or(0) + 1;
    objects.insert(number, body);
    number
}

/// The hint table describes one image for each page (F.4.4), so an image
/// that has another use, too, gets a copy as thumbnail image.
fn separate_thumbnails(objects: &mut Objects, tree: &PageTree) {
    let thumbnail = |objects: &Objects, page: &ObjectId| {
        let id = objects.get(&page.number)?.dictionary()?.get_reference("Thumb")?;
        (id.generation == 0 && objects.contains_key(&id.number)).then_some((page.number, id.number))
    };
    let used: Vec<(u32, u32)> = tree.pages.iter().filter_map(|p| thumbnail(objects, p)).collect();
    if used.is_empty() {
        return;
    }
    let mut uses: BTreeMap<u32, usize> = BTreeMap::new();
    objects.values().flat_map(references).for_each(|n| *uses.entry(n).or_default() += 1);
    for (page, image) in used {
        let left = uses.entry(image).or_default();
        if *left <= 1 {
            continue;
        }
        *left -= 1;
        let copy = objects[&image].clone();
        let number = add_object(objects, copy);
        if let Some(IndirectBody::Object(Object::Dictionary(d))) = objects.get_mut(&page) {
            d.set("Thumb", ObjectId { number, generation: 0 });
        }
    }
}

impl Plan {
    pub(crate) fn new(objects: &Objects, root: ObjectId, info: Option<ObjectId>, tree: &PageTree) -> Result<Self> {
        let empty = Dictionary::new();
        let planner = Planner::new(objects, root, info, tree);
        let catalog = planner.dictionary(root.number).unwrap_or(&empty);
        if tree.pages.is_empty() {
            return Err(bad("a linearized file needs at least one page"));
        }
        let names = match planner.entry(catalog, "Names") {
            Object::Dictionary(names) => names,
            _ => &empty,
        };
        // Every object has one place, even if a damaged document uses it in
        // two ways, such as a page as a structure element.
        let mut taken: BTreeSet<u32> = tree.pages.iter().map(|id| id.number).collect();
        let nodes: Vec<u32> = tree.nodes.iter().map(|id| id.number).filter(|&n| taken.insert(n)).collect();
        let mut document = planner.document(root, catalog);
        document.retain(|&n| taken.insert(n));
        let mut structure = planner.structure(catalog);
        structure.retain(|&n| taken.insert(n));
        let info = info.filter(|i| taken.insert(i.number));
        let embedded: Vec<u32> = objects
            .iter()
            .filter(|(_, b)| matches!(b, IndirectBody::Stream(s) if s.dict.has_type("EmbeddedFile")))
            .map(|(&n, _)| n)
            .filter(|&n| taken.insert(n))
            .collect();

        // The objects that each page needs.
        let first_page = planner.first_page(catalog, &tree.pages);
        let mut order: Vec<usize> = (0..tree.pages.len()).filter(|&i| i != first_page).collect();
        order.insert(0, first_page);
        let closures: Vec<Vec<u32>> = order.iter().map(|&i| planner.page(tree.pages[i].number)).collect();
        let mut users: BTreeMap<u32, usize> = BTreeMap::new();
        for number in closures.iter().skip(1).flatten() {
            *users.entry(*number).or_default() += 1;
        }

        let mut first = planner.order(closures[0][0], closures[0].clone());
        let outline = catalog.get_reference("Outlines").filter(|o| objects.contains_key(&o.number));
        let mut assigned = planner.outside.clone();
        assigned.extend(&first);
        let mut outline_objects = Vec::new();
        if let Some(outline) = outline {
            outline_objects = planner.outline(outline.number);
            assigned.extend(closures.iter().flatten());
            let rest = planner.closure(outline_objects.iter().flat_map(|n| references(&objects[n])), &assigned);
            let known: BTreeSet<u32> = outline_objects.iter().copied().collect();
            outline_objects.extend(rest.into_iter().filter(|n| !known.contains(n)));
            outline_objects.retain(|n| !assigned.contains(n));
        }
        let mut first_outline = 0;
        if planner.entry(catalog, "PageMode").as_name().is_some_and(|m| *m == "UseOutlines") {
            first_outline = outline_objects.len();
            first.splice(1..1, outline_objects.drain(..));
        }
        let first_set: BTreeSet<u32> = first.iter().copied().collect();
        let mut shared = Vec::new();
        let mut shared_set = BTreeSet::new();
        for &number in closures.iter().skip(1).flatten() {
            if !first_set.contains(&number) && users[&number] > 1 && shared_set.insert(number) {
                shared.push(number);
            }
        }

        let mut pages = Vec::with_capacity(closures.len());
        for (index, closure) in closures.into_iter().enumerate() {
            let page = closure[0];
            let contents = planner.contents(page);
            if index == 0 {
                let contents = contents.into_iter().filter(|c| first_set.contains(c)).collect();
                pages.push(PagePlan { objects: first.clone(), contents, shared: Vec::new() });
                continue;
            }
            let (common, own): (Vec<u32>, Vec<u32>) =
                closure.into_iter().partition(|n| first_set.contains(n) || shared_set.contains(n));
            let positions = planner.positions(page, &common.iter().copied().collect());
            let shared = common.into_iter().map(|n| (n, positions.get(&n).copied().unwrap_or(0))).collect();
            let own_set: BTreeSet<u32> = own.iter().copied().collect();
            pages.push(PagePlan {
                objects: planner.order(page, own),
                contents: contents.into_iter().filter(|c| own_set.contains(c)).collect(),
                shared,
            });
        }

        // Part 9, in categories.
        assigned.extend(pages.iter().flat_map(|p| &p.objects).chain(&shared).chain(&outline_objects));
        let (thumbnails, images, common) = planner.thumbnails(&tree.pages, &assigned);
        assigned.extend(images.iter().chain(&common));
        let mut other = vec![
            (Category::PageTree, nodes),
            (Category::Thumbnails, images),
            (Category::SharedThumbnails, common),
            (Category::Outline, outline_objects),
        ];
        let mut required = Vec::new();
        let number = |o: Option<&Object>| o.and_then(Object::as_reference).map(|r| r.number);
        let nested = |o: Option<&Object>| o.map(|o| references(&IndirectBody::Object(o.clone()))).unwrap_or_default();
        let mut add = |category: Category, start: Vec<u32>, roots: Vec<u32>, assigned: &mut BTreeSet<u32>| {
            let mut objects: Vec<u32> = start;
            assigned.extend(&objects);
            objects.extend(planner.closure(roots, assigned));
            assigned.extend(&objects);
            other.push((category, objects));
        };
        let threads = planner.threads(catalog);
        if !threads.is_empty() {
            required.push(Category::Threads);
            let roots = threads.iter().filter_map(|(t, _)| planner.dictionary(*t)?.get_reference("I"));
            add(Category::Threads, Vec::new(), roots.map(|r| r.number).collect(), &mut assigned);
        }
        if catalog.contains_key("Dests") || names.contains_key("Dests") {
            required.push(Category::Destinations);
            let start = number(catalog.get("Names")).filter(|n| objects.contains_key(n) && !assigned.contains(n));
            let roots = [nested(catalog.get("Dests")), nested(names.get("Dests"))].concat();
            add(Category::Destinations, start.into_iter().collect(), roots, &mut assigned);
        }
        if let Some(info) = info {
            add(Category::Information, vec![info.number], nested_of(objects, info.number), &mut assigned);
        }
        if let Object::Dictionary(form) = planner.entry(catalog, "AcroForm") {
            required.push(Category::Form);
            let roots = references(&IndirectBody::Object(form.clone().into()));
            add(Category::Form, Vec::new(), roots, &mut assigned);
        }
        if !structure.is_empty() {
            let roots = structure.iter().flat_map(|&n| nested_of(objects, n)).collect();
            add(Category::Structure, structure, roots, &mut assigned);
        }
        if let Some(labels) = catalog.get("PageLabels") {
            add(Category::PageLabels, Vec::new(), nested(Some(labels)), &mut assigned);
        }
        if let Some(renditions) = names.get("Renditions") {
            required.push(Category::Renditions);
            add(Category::Renditions, Vec::new(), nested(Some(renditions)), &mut assigned);
        }
        // Every stream is a group of its own (Table F.12); objects that it
        // refers to are found through the cross-reference table.
        if !embedded.is_empty() {
            add(Category::EmbeddedFiles, embedded, Vec::new(), &mut assigned);
        }
        // What is left, beginning with what the catalog refers to. Objects
        // in `outside` without a place yet are parts of the document.
        let placed: BTreeSet<u32> = document
            .iter()
            .chain(pages.iter().flat_map(|p| &p.objects))
            .chain(&shared)
            .chain(other.iter().flat_map(|(_, o)| o))
            .copied()
            .collect();
        let mut rest = planner.closure(nested_of(objects, root.number), &placed);
        let reached: BTreeSet<u32> = rest.iter().copied().collect();
        rest.extend(objects.keys().filter(|n| !placed.contains(n) && !reached.contains(n)));
        other.push((Category::Other, rest));
        other.retain(|(_, objects)| !objects.is_empty());

        // Shared objects that the form, the structure and the renditions
        // need (Table F.10).
        let table: BTreeSet<u32> = first.iter().skip(1).chain(&shared).copied().collect();
        let mut category_references = BTreeMap::new();
        for (category, start) in [
            (Category::Form, catalog.get("AcroForm")),
            (Category::Structure, None),
            (Category::Renditions, names.get("Renditions")),
        ] {
            let members = other.iter().filter(|(c, _)| *c == category).flat_map(|(_, members)| members);
            let mut found = BTreeSet::new();
            let mut pending: Vec<u32> = members.flat_map(|&n| nested_of(objects, n)).collect();
            let start = start.map(|o| references(&IndirectBody::Object(planner.resolve(o).clone())));
            pending.extend(start.unwrap_or_default());
            while let Some(number) = pending.pop() {
                if table.contains(&number) && found.insert(number) {
                    pending.extend(nested_of(objects, number));
                }
            }
            category_references.insert(category, found.into_iter().collect::<Vec<_>>());
        }
        // The initial objects that only the first page needs share an entry
        // (F.4.3), and so do later ones between shared objects. With a
        // single page all of them count as shared.
        let needed =
            |n: &u32| pages.len() == 1 || users.contains_key(n) || category_references.values().any(|r| r.contains(n));
        let mut first_groups: Vec<usize> = vec![1];
        let mut open = true;
        let mut complete = 1;
        for number in first.iter().skip(1) {
            if needed(number) {
                first_groups.push(1);
                complete = first_groups.len();
                open = false;
            } else if open {
                if let Some(last) = first_groups.last_mut() {
                    *last += 1;
                }
            } else {
                first_groups.push(1);
                open = true;
            }
        }
        // Nothing is listed after the last shared object.
        first_groups.truncate(complete);

        Ok(Self {
            first_page,
            page_count: tree.pages.len(),
            document,
            pages,
            shared,
            other,
            first_outline,
            first_groups,
            category_references,
            required,
            thumbnails,
        })
    }

    /// Whether there are hint tables besides those of the pages.
    pub(crate) fn has_document_tables(&self) -> bool {
        let without = |c: &Category| matches!(c, Category::PageTree | Category::SharedThumbnails | Category::Other);
        self.first_outline > 0 || !self.required.is_empty() || self.other.iter().any(|(c, _)| !without(c))
    }
}

fn nested_of(objects: &Objects, number: u32) -> Vec<u32> {
    objects.get(&number).map(references).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_tokens() {
        let find = |content: &[u8], name: &'static str| find_name_token(content, &Name::from_static(name));
        assert_eq!(find(b"/F10 1 Tf /F1 1 Tf", "F1"), Some(10));
        assert_eq!(find(b"/F1(x)", "F1"), Some(0));
        assert_eq!(find(b"/F1", "F1"), Some(0));
        assert_eq!(find(b"F1 /F", "F1"), None);
    }

    #[test]
    fn missing_objects_become_null() {
        let reference = |number, generation| Object::Reference(ObjectId { number, generation });
        let mut o = Object::Array(vec![reference(1, 0), reference(2, 0), reference(1, 1)]);
        renumber(&mut o, &BTreeMap::from([(1, 5)]));
        assert_eq!(o, Object::Array(vec![reference(5, 0), Object::Null, Object::Null]));
    }
}
