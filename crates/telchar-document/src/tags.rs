//! Reading and checking the logical structure (ISO 32000-2 14.7, 14.8).

use crate::content::{Operation, parse_content};
use crate::navigation::read_tree;
use crate::reader::{Document, PageInfo};
use crate::standard::{
    NAMESPACE_MATHML, NAMESPACE_PDF_1_7, NAMESPACE_PDF_2_0, RuleKid, RuleNode, StandardType, check_rules,
};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result, decode_text_string};
use std::collections::{BTreeMap, BTreeSet};

/// Upper bound on structure elements, guarding against malicious files.
const MAX_ELEMENTS: usize = 10_000_000;
/// Maximum number of role mapping steps followed.
const MAX_ROLE_STEPS: usize = 64;

pub(crate) type Push<'p> = dyn FnMut(&'static str, String) + 'p;

/// A resource dictionary entry: its identifier, unless direct, and dictionary.
type Resource = (Option<ObjectId>, Dictionary);

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, m)
}

/// A child of a structure element (Table 355 `K`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructureKid {
    /// Another element, as an index into [`StructureTree::elements`].
    Element(usize),
    /// A marked-content sequence (Table 357).
    Content {
        /// The page it is rendered on.
        page: ObjectId,
        /// The content stream, if it is not the page's own (`Stm`).
        stream: Option<ObjectId>,
        /// The marked-content identifier.
        mcid: i64,
    },
    /// A whole PDF object such as an annotation (Table 358).
    Object {
        /// The page it is rendered on.
        page: Option<ObjectId>,
        /// The object.
        object: ObjectId,
    },
}

/// A structure element as read from a file (Table 355).
#[derive(Debug, Clone, PartialEq)]
pub struct StructureElement {
    /// The element's identifier, unless it is a direct object.
    pub id: Option<ObjectId>,
    /// The structure type as stored (`S`).
    pub name: String,
    /// The namespace name, if the element has an `NS` entry.
    pub namespace: Option<String>,
    /// The standard type after role mapping; `None` for MathML and for types
    /// without mapping.
    pub standard: Option<StandardType>,
    /// Index of the parent element; `None` for children of the root.
    pub parent: Option<usize>,
    /// Children in logical order.
    pub kids: Vec<StructureKid>,
    /// `T`.
    pub title: Option<String>,
    /// `Lang`.
    pub language: Option<String>,
    /// `Alt`.
    pub alt: Option<String>,
    /// `E`.
    pub expansion: Option<String>,
    /// `ActualText`.
    pub actual_text: Option<String>,
    /// `ID`.
    pub element_id: Option<Vec<u8>>,
    /// `Ref`.
    pub refs: Vec<ObjectId>,
    /// Attribute objects from the class map and `A`; later ones take
    /// precedence (14.7.6).
    pub attributes: Vec<Dictionary>,
    /// Whether the resolved type is in the PDF 2.0 namespace.
    in_pdf_2_0: bool,
    /// The stored `P` entry.
    stored_parent: Option<ObjectId>,
    /// The stored `NS` entry.
    stored_namespace: Option<ObjectId>,
}

impl StructureElement {
    /// The value of an attribute of `owner` (Table 360).
    #[must_use]
    pub fn attribute(&self, owner: &str, key: &str) -> Option<&Object> {
        let of_owner = |d: &&Dictionary| d.get_name("O").is_some_and(|o| *o == owner);
        self.attributes.iter().filter(of_owner).filter_map(|d| d.get(key)).next_back()
    }
}

/// The logical structure of a document.
#[derive(Debug, Clone, PartialEq)]
pub struct StructureTree {
    /// The structure tree root's identifier.
    pub root: ObjectId,
    /// All elements in logical (depth-first) order.
    pub elements: Vec<StructureElement>,
    /// Indices of the root's children.
    pub roots: Vec<usize>,
    /// The structure tree root dictionary.
    pub(crate) dict: Dictionary,
}

impl StructureTree {
    /// Nesting depth of an element; 0 for children of the root.
    #[must_use]
    pub fn depth(&self, index: usize) -> usize {
        let mut depth = 0;
        let mut current = self.elements.get(index).and_then(|e| e.parent);
        while let Some(p) = current {
            depth += 1;
            current = self.elements[p].parent;
        }
        depth
    }

    /// Element children of `index`.
    pub(crate) fn child_elements(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        self.elements[index].kids.iter().filter_map(|k| if let StructureKid::Element(i) = k { Some(*i) } else { None })
    }

    /// All descendants of `index` in logical order.
    pub(crate) fn descendants(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        // Elements are stored depth first: descendants follow directly and
        // their parents are not before `index`.
        (index + 1..self.elements.len()).take_while(move |&i| self.elements[i].parent.is_some_and(|p| p >= index))
    }
}

/// What marked content one content stream holds.
#[derive(Debug, Default)]
pub(crate) struct ContentScan {
    /// How often each MCID occurs.
    pub(crate) mcids: BTreeMap<i64, usize>,
    /// An MCID sequence contains another one.
    pub(crate) nested: bool,
    /// Painting operators that are neither in an MCID sequence nor in an
    /// artifact.
    pub(crate) unmarked: usize,
    /// Form XObjects painted outside of content items and artifacts; their
    /// own content decides whether it is marked (14.7.5.2).
    pub(crate) unmarked_forms: Vec<ObjectId>,
}

impl ContentScan {
    pub(crate) fn new(ops: &[Operation], resources: &dyn Fn(&str, &Name) -> Option<Resource>) -> Self {
        #[derive(PartialEq)]
        enum Open {
            Item,
            Artifact,
            Other,
        }
        let mut scan = Self::default();
        let mut open: Vec<Open> = Vec::new();
        for op in ops {
            match op.operator.as_slice() {
                b"BMC" | b"BDC" => {
                    let properties = match op.operands.get(1) {
                        Some(Object::Dictionary(d)) => Some(d.clone()),
                        Some(Object::Name(n)) => resources("Properties", n).map(|(_, d)| d),
                        _ => None,
                    };
                    let tag = op.operands.first().and_then(Object::as_name);
                    if let Some(mcid) = properties.as_ref().and_then(|p| p.get_integer("MCID")) {
                        scan.nested |= open.contains(&Open::Item);
                        *scan.mcids.entry(mcid).or_default() += 1;
                        open.push(Open::Item);
                    } else if tag.is_some_and(|t| *t == "Artifact") {
                        open.push(Open::Artifact);
                    } else {
                        open.push(Open::Other);
                    }
                }
                b"EMC" => {
                    open.pop();
                }
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"sh" | b"Tj" | b"TJ" | b"'"
                | b"\"" | b"Do" | b"BI"
                    if open.iter().all(|o| *o == Open::Other) =>
                {
                    let form = op
                        .operands
                        .first()
                        .and_then(Object::as_name)
                        .filter(|_| op.operator == b"Do")
                        .and_then(|n| resources("XObject", n))
                        .filter(|(_, d)| d.get_name("Subtype").is_some_and(|s| *s == "Form"));
                    match form.and_then(|(id, _)| id) {
                        Some(id) => scan.unmarked_forms.push(id),
                        None => scan.unmarked += 1,
                    }
                }
                _ => {}
            }
        }
        scan
    }
}

impl Document<'_> {
    /// Whether the document claims to be a tagged PDF (`Marked`, 14.8.1).
    pub fn is_tagged(&self) -> Result<bool> {
        let info = self.catalog().get("MarkInfo").map(|m| self.file().resolve(m)).transpose()?;
        Ok(info.as_ref().and_then(Object::as_dictionary).and_then(|d| d.get("Marked")) == Some(&Object::Boolean(true)))
    }

    /// The logical structure (14.7.2), or `None` if the document has none.
    pub fn structure(&self) -> Result<Option<StructureTree>> {
        let Some(entry) = self.catalog().get("StructTreeRoot") else { return Ok(None) };
        let root =
            entry.as_reference().ok_or_else(|| bad("StructTreeRoot shall be an indirect reference (Table 355 P)"))?;
        let dict = self.file().get_dictionary(root)?;
        let mut tree = StructureTree { root, elements: Vec::new(), roots: Vec::new(), dict };
        let mut seen = BTreeSet::new();
        // (element, parent, position among the parent's children); the stack
        // is filled in reverse so that elements are stored depth first.
        let mut stack: Vec<(Object, Option<usize>, usize)> = Vec::new();
        let top = self.kid_list(tree.dict.get("K"))?;
        tree.roots = vec![0; top.len()];
        stack.extend(top.into_iter().enumerate().rev().map(|(i, o)| (o, None, i)));
        while let Some((object, parent, position)) = stack.pop() {
            let id = object.as_reference();
            if id.is_some_and(|i| !seen.insert(i)) || tree.elements.len() >= MAX_ELEMENTS {
                return Err(bad(format!("structure element {object:?} occurs more than once in the tree (14.7.2)")));
            }
            let Object::Dictionary(d) = self.file().resolve(&object)? else {
                return Err(bad(format!("structure element {object:?} is not a dictionary (Table 355)")));
            };
            let index = tree.elements.len();
            match parent {
                None => tree.roots[position] = index,
                Some(p) => tree.elements[p].kids[position] = StructureKid::Element(index),
            }
            let mut element = self.read_element(id, &d, parent, &tree.dict)?;
            let pg = d.get_reference("Pg");
            let mut children = Vec::new();
            for (i, kid) in self.kid_list(d.get("K"))?.into_iter().enumerate() {
                match self.content_kid(&kid, pg)? {
                    Some(k) => element.kids.push(k),
                    None => {
                        // Replaced when the child is read.
                        element.kids.push(StructureKid::Element(usize::MAX));
                        children.push((kid, Some(index), i));
                    }
                }
            }
            tree.elements.push(element);
            stack.extend(children.into_iter().rev());
        }
        Ok(Some(tree))
    }

    /// The elements of a `K` entry: a single value or an array.
    fn kid_list(&self, k: Option<&Object>) -> Result<Vec<Object>> {
        let Some(k) = k else { return Ok(Vec::new()) };
        match self.file().resolve(k)? {
            Object::Array(items) => Ok(items),
            Object::Null => Ok(Vec::new()),
            _ => Ok(vec![k.clone()]),
        }
    }

    /// Interprets a child as a content item; `None` for structure elements.
    fn content_kid(&self, kid: &Object, pg: Option<ObjectId>) -> Result<Option<StructureKid>> {
        let no_page = || bad("a content item has no page: Pg is missing (Table 355, Table 357)");
        match self.file().resolve(kid)? {
            Object::Integer(mcid) => {
                Ok(Some(StructureKid::Content { page: pg.ok_or_else(no_page)?, stream: None, mcid }))
            }
            Object::Dictionary(d) if d.has_type("MCR") => {
                let mcid = d.get_integer("MCID").ok_or_else(|| bad("MCID is required (Table 357)"))?;
                let page = d.get_reference("Pg").or(pg).ok_or_else(no_page)?;
                Ok(Some(StructureKid::Content { page, stream: d.get_reference("Stm"), mcid }))
            }
            Object::Dictionary(d) if d.has_type("OBJR") => {
                let object = d.get_reference("Obj").ok_or_else(|| bad("Obj shall be a reference (Table 358)"))?;
                Ok(Some(StructureKid::Object { page: d.get_reference("Pg").or(pg), object }))
            }
            Object::Dictionary(_) => Ok(None),
            other => {
                Err(bad(format!("a {} is not a valid child of a structure element (Table 355)", other.type_name())))
            }
        }
    }

    fn read_element(
        &self,
        id: Option<ObjectId>,
        d: &Dictionary,
        parent: Option<usize>,
        root: &Dictionary,
    ) -> Result<StructureElement> {
        let text = |key: &str| -> Result<Option<String>> {
            match d.get(key).map(|o| self.file().resolve(o)).transpose()? {
                None | Some(Object::Null) => Ok(None),
                Some(Object::String(s)) => Ok(Some(decode_text_string(s.as_bytes())?.text)),
                Some(_) => Err(bad(format!("structure element entry {key} shall be a text string (Table 355)"))),
            }
        };
        let name = d.get_name("S").ok_or_else(|| bad("a structure element shall have a type S (Table 355)"))?;
        let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
        let namespace = match d.get("NS") {
            None => None,
            Some(ns) => Some(self.namespace(ns)?),
        };
        let role = self.standard_type(&name, namespace.as_ref(), root)?;
        let mut attributes = Vec::new();
        if let Some(Object::Dictionary(classes)) = root.get("ClassMap").map(|c| self.file().resolve(c)).transpose()? {
            for class in self.kid_list(d.get("C"))? {
                // Integers are revision numbers (14.7.6.3).
                if let Object::Name(class) = class {
                    self.read_attributes(classes.get_bytes(class.as_bytes()), &mut attributes)?;
                }
            }
        }
        self.read_attributes(d.get("A"), &mut attributes)?;
        let element_id = match d.get("ID").map(|o| self.file().resolve(o)).transpose()? {
            Some(Object::String(s)) => Some(s.as_bytes().to_vec()),
            None => None,
            Some(_) => return Err(bad("ID shall be a byte string (Table 355)")),
        };
        Ok(StructureElement {
            id,
            namespace: namespace.map(|(uri, _)| uri),
            standard: role.map(|(t, _)| t),
            in_pdf_2_0: role.is_some_and(|(_, ns)| ns == NAMESPACE_PDF_2_0),
            parent,
            kids: Vec::new(),
            title: text("T")?,
            language: text("Lang")?,
            alt: text("Alt")?,
            expansion: text("E")?,
            actual_text: text("ActualText")?,
            element_id,
            refs: self.kid_list(d.get("Ref"))?.iter().filter_map(Object::as_reference).collect(),
            attributes,
            stored_parent: d.get_reference("P"),
            stored_namespace: d.get_reference("NS"),
            name,
        })
    }

    fn read_attributes(&self, a: Option<&Object>, out: &mut Vec<Dictionary>) -> Result<()> {
        for o in self.kid_list(a)? {
            match self.file().resolve(&o)? {
                Object::Dictionary(d) => out.push(d),
                // An attribute stream keeps its entries in the stream dictionary.
                Object::Reference(r) => out.push(self.file().get_dictionary(r)?),
                Object::Integer(_) => {} // revision number (14.7.6.3)
                _ => return Err(bad("attribute objects shall be dictionaries or streams (14.7.6.1)")),
            }
        }
        Ok(())
    }

    /// Name and dictionary of a namespace (Table 356).
    fn namespace(&self, ns: &Object) -> Result<(String, Dictionary)> {
        let Object::Dictionary(d) = self.file().resolve(ns)? else {
            return Err(bad("NS shall refer to a namespace dictionary (Table 355)"));
        };
        match d.get("NS").map(|n| self.file().resolve(n)).transpose()? {
            Some(Object::String(s)) => Ok((decode_text_string(s.as_bytes())?.text, d)),
            _ => Err(bad("a namespace dictionary shall have a text string NS (Table 356)")),
        }
    }

    /// Follows the role maps to a standard type and its namespace (14.7.3,
    /// 14.8.6.2). `None` if the type is not mapped.
    fn standard_type(
        &self,
        name: &str,
        namespace: Option<&(String, Dictionary)>,
        root: &Dictionary,
    ) -> Result<Option<(StandardType, &'static str)>> {
        let mut name = name.to_owned();
        let mut namespace = namespace.cloned();
        let role_map = root.get("RoleMap").map(|r| self.file().resolve(r)).transpose()?;
        let role_map = role_map.as_ref().and_then(Object::as_dictionary);
        let text = |n: &Name| String::from_utf8_lossy(n.as_bytes()).into_owned();
        let mut seen = BTreeSet::new();
        for _ in 0..MAX_ROLE_STEPS {
            match &namespace {
                None => match role_map.and_then(|m| m.get_name(&name)) {
                    // Circular chains are permitted; stop at the first repetition.
                    Some(next) if seen.insert(name.clone()) => name = text(next),
                    _ => return Ok(StandardType::from_name(&name, NAMESPACE_PDF_1_7).map(|t| (t, NAMESPACE_PDF_1_7))),
                },
                Some((uri, d)) => {
                    for standard in [NAMESPACE_PDF_2_0, NAMESPACE_PDF_1_7] {
                        if uri == standard {
                            return Ok(StandardType::from_name(&name, standard).map(|t| (t, standard)));
                        }
                    }
                    let roles = d.get("RoleMapNS").map(|r| self.file().resolve(r)).transpose()?;
                    match roles.as_ref().and_then(Object::as_dictionary).and_then(|r| r.get(&name)) {
                        // A single name is a type of the default namespace.
                        Some(Object::Name(n)) => {
                            let n = text(n);
                            return Ok(StandardType::from_name(&n, NAMESPACE_PDF_1_7).map(|t| (t, NAMESPACE_PDF_1_7)));
                        }
                        Some(Object::Array(a)) => {
                            let [Object::Name(n), ns] = a.as_slice() else {
                                return Err(bad("RoleMapNS arrays shall hold a name and a namespace (Table 356)"));
                            };
                            name = text(n);
                            namespace = Some(self.namespace(ns)?);
                        }
                        _ => return Ok(None),
                    }
                }
            }
        }
        Ok(None)
    }

    /// Scans the marked content of a page or of a form XObject on it.
    pub(crate) fn scan_content(&self, page: &PageInfo, stream: Option<ObjectId>) -> Result<ContentScan> {
        let (data, resources) = match stream {
            None => (self.page_content(page)?, page.resources.clone()),
            Some(id) => {
                let Some(IndirectBody::Stream(s)) = self.file().get(id)? else {
                    return Err(bad(format!("Stm {id} is not a stream (Table 357)")));
                };
                let own = s.dict.get("Resources").map(|r| self.file().resolve(r)).transpose()?;
                let resources = own.as_ref().and_then(Object::as_dictionary).unwrap_or(&page.resources).clone();
                (crate::decode::decode_stream(&s)?, resources)
            }
        };
        let lookup = |category: &str, name: &Name| -> Option<Resource> {
            let sub = self.file().resolve(resources.get(category)?).ok()?;
            let value = sub.as_dictionary()?.get_bytes(name.as_bytes())?;
            match value {
                Object::Reference(id) => Some((Some(*id), self.file().get_dictionary(*id).ok()?)),
                other => Some((None, other.as_dictionary()?.clone())),
            }
        };
        Ok(ContentScan::new(&parse_content(&data)?, &lookup))
    }

    /// The number of painting operators on a page, including its form
    /// XObjects, that are neither in a content item nor in an artifact.
    pub(crate) fn unmarked_painting(&self, page: &PageInfo) -> Result<usize> {
        let scan = self.scan_content(page, None)?;
        let mut count = scan.unmarked;
        let mut seen = BTreeSet::new();
        let mut forms = scan.unmarked_forms;
        while let Some(form) = forms.pop() {
            if seen.insert(form) {
                let scan = self.scan_content(page, Some(form))?;
                count += scan.unmarked;
                forms.extend(scan.unmarked_forms);
            }
        }
        Ok(count)
    }

    /// Structure diagnostics (14.7, 14.8, Annex L, ISO/TS 32005).
    pub(crate) fn check_structure(&self, pages: &[PageInfo], push: &mut Push<'_>) {
        let tagged = self.is_tagged().unwrap_or(false);
        let tree = match self.structure() {
            Ok(Some(t)) => t,
            Ok(None) => {
                if tagged {
                    push("14.8.1", "Marked is true, but the document has no structure tree".into());
                }
                return;
            }
            Err(e) => return push("14.7.2", e.to_string()),
        };
        if !tree.dict.has_type("StructTreeRoot") {
            push("14.7.2", "the structure tree root shall have Type StructTreeRoot".into());
        }
        self.check_elements(&tree, tagged, push);
        if let Err(e) = self.check_identifiers(&tree, push) {
            push("14.7.2", e.to_string());
        }
        if let Err(e) = self.check_content_items(&tree, pages, push) {
            push("14.7.5.4", e.to_string());
        }
    }

    fn check_elements(&self, tree: &StructureTree, tagged: bool, push: &mut Push<'_>) {
        let namespaces: Vec<ObjectId> = self
            .kid_list(tree.dict.get("Namespaces"))
            .unwrap_or_default()
            .iter()
            .filter_map(Object::as_reference)
            .collect();
        let mut missing_namespaces = BTreeSet::new();
        let ids: BTreeSet<ObjectId> = tree.elements.iter().filter_map(|e| e.id).collect();
        for e in &tree.elements {
            let label = describe(e);
            let parent = match e.parent {
                None => Some(tree.root),
                Some(p) => tree.elements[p].id,
            };
            if e.stored_parent != parent {
                push("14.7.2", format!("P of {label} shall refer to its parent (Table 355)"));
            }
            if let Some(ns) = e.stored_namespace
                && !namespaces.contains(&ns)
                && missing_namespaces.insert(ns)
            {
                push("14.7.2", format!("namespace {ns} is not listed in Namespaces (Table 354)"));
            }
            for r in e.refs.iter().filter(|r| !ids.contains(r)) {
                push("14.7.2", format!("Ref of {label} refers to {r}, which is not in the structure (Table 355)"));
            }
            if tagged && e.standard.is_none() && e.namespace.as_deref() != Some(NAMESPACE_MATHML) {
                push("14.8.4.1", format!("the type of {label} is neither standard nor role mapped"));
            }
            if e.attributes.iter().any(|a| !a.contains_key("O")) {
                push("14.7.6.1", format!("an attribute object of {label} has no owner O"));
            }
        }
        // The nesting rules cover documents that use the PDF 2.0 namespace
        // (ISO/TS 32005 5.2).
        if !tree.elements.iter().any(|e| e.in_pdf_2_0) {
            return;
        }
        let nodes: Vec<RuleNode> = tree
            .elements
            .iter()
            .map(|e| {
                let kid = |k: &StructureKid| match k {
                    StructureKid::Element(i) => RuleKid::Element(*i),
                    _ => RuleKid::Content,
                };
                RuleNode { standard: e.standard, parent: e.parent, kids: e.kids.iter().map(kid).collect() }
            })
            .collect();
        for v in check_rules(&nodes, &tree.roots) {
            let place = v.element.map_or_else(String::new, |i| format!(" at {}", describe(&tree.elements[i])));
            push(v.clause, format!("{}{place}", v.message));
        }
    }

    /// Element identifiers are unique and listed in the IDTree (Table 354).
    fn check_identifiers(&self, tree: &StructureTree, push: &mut Push<'_>) -> Result<()> {
        let mut ids: BTreeMap<&[u8], &StructureElement> = BTreeMap::new();
        for e in &tree.elements {
            if let Some(id) = &e.element_id
                && ids.insert(id, e).is_some()
            {
                push("14.7.2", format!("the ID of {} is not unique (Table 355)", describe(e)));
            }
        }
        let listed = match tree.dict.get("IDTree") {
            Some(t) => read_tree(self.file(), t, false)?,
            None => Vec::new(),
        };
        for (id, e) in ids {
            let found = listed.iter().find(|(k, _)| matches!(k, Object::String(s) if s.as_bytes() == id));
            if found.map(|(_, v)| v.as_reference()) != Some(e.id) {
                push("14.7.2", format!("the IDTree does not lead to {} (Table 354)", describe(e)));
            }
        }
        Ok(())
    }

    /// Content items exist, are used once, and the parent tree leads back to
    /// their elements (14.7.5).
    fn check_content_items(&self, tree: &StructureTree, pages: &[PageInfo], push: &mut Push<'_>) -> Result<()> {
        let parents: BTreeMap<i64, Object> = match tree.dict.get("ParentTree") {
            Some(t) => {
                let entries = read_tree(self.file(), t, true)?;
                entries.into_iter().filter_map(|(k, v)| k.as_integer().map(|k| (k, v))).collect()
            }
            None => BTreeMap::new(),
        };
        if let (Some(next), Some((last, _))) = (tree.dict.get_integer("ParentTreeNextKey"), parents.last_key_value())
            && next <= *last
        {
            push("14.7.5.4", "ParentTreeNextKey shall be greater than every key in use".into());
        }
        let pages: BTreeMap<ObjectId, &PageInfo> = pages.iter().map(|p| (p.id, p)).collect();
        let mut scans: BTreeMap<(ObjectId, Option<ObjectId>), ContentScan> = BTreeMap::new();
        let mut used = BTreeSet::new();
        for e in &tree.elements {
            let label = describe(e);
            for kid in &e.kids {
                match *kid {
                    StructureKid::Element(_) => {}
                    StructureKid::Content { page, stream, mcid } => {
                        let Some(info) = pages.get(&page) else {
                            push("14.7.5.2", format!("{label} refers to {page}, which is not a page"));
                            continue;
                        };
                        if !used.insert((stream.unwrap_or(page), mcid)) {
                            push("14.7.5.4", format!("MCID {mcid} on page {page} belongs to several elements"));
                        }
                        if let std::collections::btree_map::Entry::Vacant(slot) = scans.entry((page, stream)) {
                            let scan = self.scan_content(info, stream)?;
                            if scan.nested {
                                push("14.7.5.1.1", format!("content items on page {page} are nested"));
                            }
                            if let Some((m, _)) = scan.mcids.iter().find(|(_, n)| **n > 1) {
                                push("14.7.5.2", format!("MCID {m} is not unique in the content of page {page}"));
                            }
                            slot.insert(scan);
                        }
                        if !scans.get(&(page, stream)).is_some_and(|s| s.mcids.contains_key(&mcid)) {
                            push("14.7.5.2", format!("{label}: page {page} has no marked content with MCID {mcid}"));
                        }
                        let holder = match stream {
                            Some(s) => self.file().get_dictionary(s)?,
                            None => info.dict.clone(),
                        };
                        let entry = holder.get_integer("StructParents").and_then(|k| parents.get(&k));
                        let entry = entry.map(|o| self.file().resolve(o)).transpose()?;
                        let back = entry
                            .as_ref()
                            .and_then(Object::as_array)
                            .and_then(|a| a.get(usize::try_from(mcid).ok()?))
                            .and_then(Object::as_reference);
                        if back.is_none() || back != e.id {
                            push("14.7.5.4", format!("the parent tree does not lead from MCID {mcid} to {label}"));
                        }
                    }
                    StructureKid::Object { object, .. } => {
                        if !used.insert((object, -1)) {
                            push("14.7.5.4", format!("object {object} belongs to several elements"));
                        }
                        let Ok(d) = self.file().get_dictionary(object) else {
                            push("14.7.5.3", format!("{label} refers to missing object {object}"));
                            continue;
                        };
                        let back = d.get_integer("StructParent").and_then(|k| parents.get(&k));
                        if back.is_none() || back.and_then(Object::as_reference) != e.id {
                            push("14.7.5.4", format!("the parent tree does not lead from object {object} to {label}"));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// A short description for messages.
pub(crate) fn describe(e: &StructureElement) -> String {
    match e.id {
        Some(id) => format!("{} {id}", e.name),
        None => e.name.clone(),
    }
}
