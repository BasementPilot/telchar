//! Reading and checking the logical structure (ISO 32000-2 14.7, 14.8).

use crate::attachment::FileEntry;
use crate::attribute_rules::{Inheritance, default, inheritance, problems};
use crate::attributes::UserProperty;
use crate::content::{Operation, parse_content};
use crate::navigation::read_tree;
use crate::reader::{Document, PageInfo};
use crate::standard::{
    NAMESPACE_MATHML, NAMESPACE_PDF_1_7, NAMESPACE_PDF_2_0, RuleKid, RuleNode, StandardType, check_rules,
};
use crate::structure::PhoneticAlphabet;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result, decode_text_string, read_text_string,
};

/// Upper bound on structure elements, guarding against malicious files.
const MAX_ELEMENTS: usize = 10_000_000;
/// Maximum number of role mapping steps followed.
const MAX_ROLE_STEPS: usize = 64;

pub(crate) type Push<'p> = dyn FnMut(&'static str, String) + 'p;

/// What the elements refer to by name, read once for all of them.
#[derive(Default)]
struct Names {
    roles: Option<Dictionary>,
    classes: Option<Dictionary>,
    /// The namespaces and standard types of elements with a type and a
    /// namespace (the reference of `NS`).
    known: BTreeMap<(String, Option<ObjectId>), KnownType>,
}

/// The name of the namespace, and the standard type with its own.
type KnownType = (Option<String>, Option<(StandardType, &'static str)>);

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
        /// The object that uses this stream, for example the annotation
        /// whose appearance it is (`StmOwn`).
        owner: Option<ObjectId>,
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

/// An attribute object as read from a file (14.7.6.1).
#[derive(Debug, Clone, PartialEq)]
pub struct AttributeObject {
    /// The owner `O`, `NS` for attributes of a namespace, and the attributes.
    pub entries: Dictionary,
    /// The class that the object comes from (14.7.6.2).
    pub class: Option<String>,
    /// The revision number (14.7.6.3, deprecated in PDF 2.0). If it is less
    /// than the one of the element, the content may have changed since.
    pub revision: i64,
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
    pub attributes: Vec<AttributeObject>,
    /// `C`: the classes of attributes.
    pub classes: Vec<String>,
    /// `R`: the revision number (14.7.6.3, deprecated in PDF 2.0).
    pub revision: i64,
    /// `Phoneme`: the pronunciation (14.9.6), in the alphabet that
    /// [`StructureTree::phonetic_alphabet`] returns.
    pub phoneme: Option<String>,
    /// `PhoneticAlphabet` of this element.
    pub phonetic_alphabet: Option<String>,
    /// Entries with an array that contains null.
    nulls: Vec<&'static str>,
    /// Whether the resolved type is in the PDF 2.0 namespace.
    in_pdf_2_0: bool,
    /// The stored `P` entry.
    pub(crate) stored_parent: Option<ObjectId>,
    /// The stored `NS` entry.
    pub(crate) stored_namespace: Option<ObjectId>,
}

impl StructureElement {
    /// The value of an attribute of `owner` (Table 360) that the element or
    /// one of its classes has. [`StructureTree::attribute_value`] also
    /// returns inherited and default values.
    #[must_use]
    pub fn attribute(&self, owner: &str, key: &str) -> Option<&Object> {
        self.owned_by(owner).filter_map(|d| d.get(key)).next_back()
    }

    fn owned_by(&self, owner: &str) -> impl DoubleEndedIterator<Item = &Dictionary> {
        let entries = self.attributes.iter().map(|a| &a.entries);
        entries.filter(move |d| d.get_name("O").is_some_and(|o| *o == *owner))
    }

    /// The user properties (14.7.6.4).
    #[must_use]
    pub fn user_properties(&self) -> Vec<UserProperty> {
        let text = |o: Option<&Object>| match o {
            Some(Object::String(s)) => decode_text_string(s.as_bytes()).ok().map(|t| t.text),
            _ => None,
        };
        let lists = self.owned_by("UserProperties").filter_map(|d| d.get("P")?.as_array());
        let property = |o: &Object| {
            let d = o.as_dictionary()?;
            Some(UserProperty {
                name: text(d.get("N"))?,
                value: d.get("V")?.clone(),
                formatted: text(d.get("F")),
                hidden: d.get("H") == Some(&Object::Boolean(true)),
            })
        };
        lists.flatten().filter_map(property).collect()
    }

    /// Whether the element is an inline-level element unless its attributes
    /// say otherwise (14.8.4.7).
    fn is_inline(&self) -> bool {
        use StandardType as T;
        match self.attribute("Layout", "Placement").and_then(Object::as_name) {
            Some(placement) => *placement == "Inline",
            None => matches!(
                self.standard,
                Some(
                    T::Span
                        | T::Em
                        | T::Strong
                        | T::Quote
                        | T::Link
                        | T::Reference
                        | T::Annot
                        | T::Form
                        | T::Sub
                        | T::Lbl
                        | T::Code
                        | T::BibEntry
                        | T::Ruby
                        | T::Rb
                        | T::Rt
                        | T::Rp
                        | T::Warichu
                        | T::Wt
                        | T::Wp
                )
            ),
        }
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
    /// Children that were left out, and why.
    pub(crate) problems: Vec<String>,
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

    /// The value that an attribute has for an element (14.8.5.3): its own
    /// one, that of a class, that of a parent if children inherit the
    /// attribute (Table 377), or the default. `None` if there is none of
    /// these, or the element does not exist.
    #[must_use]
    pub fn attribute_value(&self, index: usize, owner: &str, key: &str) -> Option<Object> {
        let mut current = self.elements.get(index)?;
        if let Some(value) = current.attribute(owner, key) {
            return Some(value.clone());
        }
        let passed = inheritance(owner, key);
        while let Some(parent) = current.parent.map(|p| &self.elements[p]) {
            if passed == Inheritance::No
                || passed == Inheritance::Inline && !(current.is_inline() && parent.is_inline())
            {
                break;
            }
            if let Some(value) = parent.attribute(owner, key) {
                return Some(value.clone());
            }
            current = parent;
        }
        match (owner, key) {
            ("Layout", "Placement") => {
                Some(Object::name(if self.elements[index].is_inline() { "Inline" } else { "Block" }))
            }
            // The colour of the text (Tables 378, 380).
            ("Layout", "BorderColor" | "TextDecorationColor") => self.attribute_value(index, owner, "Color"),
            _ => default(owner, key),
        }
    }

    /// The alphabet that the pronunciation of an element is written in
    /// (Table 355): its own one, that of a parent, or the International
    /// Phonetic Alphabet.
    #[must_use]
    pub fn phonetic_alphabet(&self, index: usize) -> PhoneticAlphabet {
        let mut current = self.elements.get(index);
        while let Some(element) = current {
            if let Some(name) = &element.phonetic_alphabet {
                return PhoneticAlphabet::from_name(name);
            }
            current = element.parent.map(|p| &self.elements[p]);
        }
        PhoneticAlphabet::Ipa
    }

    /// The elements as the nesting rules need them.
    pub(crate) fn rule_nodes(&self) -> Vec<RuleNode> {
        let kid = |k: &StructureKid| match k {
            StructureKid::Element(i) => RuleKid::Element(*i),
            _ => RuleKid::Content,
        };
        let node = |e: &StructureElement| RuleNode {
            standard: e.standard,
            parent: e.parent,
            kids: e.kids.iter().map(kid).collect(),
        };
        self.elements.iter().map(node).collect()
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

/// What a painting operator is within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Surroundings {
    /// Neither of these.
    None,
    Item,
    Artifact,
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
    /// The form XObjects that are painted. If they are neither in a content
    /// item nor in an artifact, their own content decides whether it is
    /// marked (14.7.5.2).
    pub(crate) forms: Vec<(ObjectId, Surroundings)>,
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
                | b"\"" | b"Do" | b"BI" => {
                    let within = match () {
                        () if open.contains(&Open::Item) => Surroundings::Item,
                        () if open.contains(&Open::Artifact) => Surroundings::Artifact,
                        () => Surroundings::None,
                    };
                    let form = op
                        .operands
                        .first()
                        .and_then(Object::as_name)
                        .filter(|_| op.operator == b"Do")
                        .and_then(|n| resources("XObject", n))
                        .filter(|(_, d)| d.get_name("Subtype").is_some_and(|s| *s == "Form"));
                    match form.and_then(|(id, _)| id) {
                        Some(id) => scan.forms.push((id, within)),
                        None => scan.unmarked += usize::from(within == Surroundings::None),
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

    /// The logical structure (14.7.2), or `None` if the document has none. An
    /// element that has two parents belongs to the first one, and children
    /// that are no elements are left out; [`Document::check`] reports both.
    pub fn structure(&self) -> Result<Option<StructureTree>> {
        let Some(entry) = self.catalog().get("StructTreeRoot") else { return Ok(None) };
        let root =
            entry.as_reference().ok_or_else(|| bad("StructTreeRoot shall be an indirect reference (Table 355 P)"))?;
        let dict = self.file().get_dictionary(root)?;
        let mut tree = StructureTree { root, elements: Vec::new(), roots: Vec::new(), dict, problems: Vec::new() };
        let mut names = Names::default();
        for (key, map) in [("RoleMap", &mut names.roles), ("ClassMap", &mut names.classes)] {
            match tree.dict.get(key).map(|o| self.file().resolve(o)).transpose() {
                Ok(Some(Object::Dictionary(dict))) => *map = Some(dict),
                Ok(_) => {}
                Err(e) => tree.problems.push(format!("{key} cannot be read: {}", e.message)),
            }
        }
        let mut seen = BTreeSet::new();
        // (element, parent, position among the parent's children); the stack
        // is filled in reverse so that elements are stored depth first.
        let mut stack: Vec<(Object, Option<usize>, usize)> = Vec::new();
        let top = self.kid_list(tree.dict.get("K"))?;
        tree.roots = vec![usize::MAX; top.len()];
        stack.extend(top.into_iter().enumerate().rev().map(|(i, o)| (o, None, i)));
        while let Some((object, parent, position)) = stack.pop() {
            let id = object.as_reference();
            if tree.elements.len() >= MAX_ELEMENTS {
                return Err(Error::new(ErrorKind::LimitExceeded, "too many structure elements"));
            }
            let name = id.map_or_else(|| "a direct object".to_owned(), |id| id.to_string());
            if id.is_some_and(|i| !seen.insert(i)) {
                tree.problems.push(format!("structure element {name} occurs more than once in the tree (14.7.2)"));
                continue;
            }
            let Object::Dictionary(d) = self.file().resolve(&object)? else {
                tree.problems.push(format!("structure element {name} is not a dictionary (Table 355)"));
                continue;
            };
            let mut element = match self.read_element(id, &d, parent, &mut names) {
                Ok(element) => element,
                Err(error) => {
                    tree.problems.push(format!("structure element {name} cannot be read: {}", error.message));
                    continue;
                }
            };
            let index = tree.elements.len();
            match parent {
                None => tree.roots[position] = index,
                Some(p) => tree.elements[p].kids[position] = StructureKid::Element(index),
            }
            let pg = d.get_reference("Pg");
            let mut children = Vec::new();
            for kid in self.kid_list(d.get("K"))? {
                if self.file().resolve(&kid)? == Object::Null {
                    continue;
                }
                match self.content_kid(&kid, pg)? {
                    Some(k) => element.kids.push(k),
                    None => {
                        let i = element.kids.len();
                        // Replaced when the child is read.
                        element.kids.push(StructureKid::Element(usize::MAX));
                        children.push((kid, Some(index), i));
                    }
                }
            }
            tree.elements.push(element);
            stack.extend(children.into_iter().rev());
        }
        if !tree.problems.is_empty() {
            tree.roots.retain(|&root| root != usize::MAX);
            for element in &mut tree.elements {
                element.kids.retain(|kid| *kid != StructureKid::Element(usize::MAX));
            }
        }
        Ok(Some(tree))
    }

    /// The files with the pronunciation of words (Table 354, 14.9.6).
    pub fn pronunciation_lexicons(&self) -> Result<Vec<FileEntry>> {
        self.root_files("PronunciationLexicon")
    }

    /// The files associated with the structure as a whole (Table 354).
    pub fn structure_files(&self) -> Result<Vec<FileEntry>> {
        self.root_files("AF")
    }

    fn root_files(&self, key: &str) -> Result<Vec<FileEntry>> {
        let root = self.catalog().get("StructTreeRoot").map(|o| self.file().resolve(o)).transpose()?;
        match root.as_ref().and_then(Object::as_dictionary).and_then(|d| d.get(key)) {
            Some(files) => self.associated_files(&Dictionary::new().with("AF", files.clone())),
            None => Ok(Vec::new()),
        }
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
                Ok(Some(StructureKid::Content { page: pg.ok_or_else(no_page)?, stream: None, owner: None, mcid }))
            }
            Object::Dictionary(d) if d.has_type("MCR") => {
                let mcid = d.get_integer("MCID").ok_or_else(|| bad("MCID is required (Table 357)"))?;
                let page = d.get_reference("Pg").or(pg).ok_or_else(no_page)?;
                let (stream, owner) = (d.get_reference("Stm"), d.get_reference("StmOwn"));
                Ok(Some(StructureKid::Content { page, stream, owner, mcid }))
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
        names: &mut Names,
    ) -> Result<StructureElement> {
        let text = |key: &str| -> Result<Option<String>> {
            match d.get(key).map(|o| self.file().resolve(o)).transpose()? {
                None | Some(Object::Null) => Ok(None),
                Some(Object::String(s)) => Ok(Some(read_text_string(s.as_bytes()))),
                Some(_) => Err(bad(format!("structure element entry {key} shall be a text string (Table 355)"))),
            }
        };
        let name = d.get_name("S").ok_or_else(|| bad("a structure element shall have a type S (Table 355)"))?;
        let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
        let place = d.get("NS").map(Object::as_reference);
        let key = (name.clone(), place.flatten());
        let (namespace, role) = match names.known.get(&key) {
            Some(known) if place != Some(None) => known.clone(),
            _ => {
                let namespace = d.get("NS").map(|ns| self.namespace(ns)).transpose()?;
                let role = self.standard_type(&name, namespace.as_ref(), names.roles.as_ref())?;
                let found = (namespace.map(|(uri, _)| uri), role);
                // Not for namespaces that are direct objects.
                if place != Some(None) {
                    names.known.insert(key, found.clone());
                }
                found
            }
        };
        let mut attributes = Vec::new();
        let mut classes = Vec::new();
        let mut first = 0;
        for class in self.kid_list(d.get("C"))? {
            match self.file().resolve(&class)? {
                Object::Name(class) => {
                    first = attributes.len();
                    let name = String::from_utf8_lossy(class.as_bytes()).into_owned();
                    // A class that the map does not have is empty (errata).
                    let definition = names.classes.as_ref().and_then(|m| m.get_bytes(class.as_bytes()));
                    self.read_attributes(definition, Some(&name), &mut attributes)?;
                    classes.push(name);
                }
                // The revision number of the class before (14.7.6.3).
                Object::Integer(revision) => attributes[first..].iter_mut().for_each(|a| a.revision = revision),
                _ => {}
            }
        }
        self.read_attributes(d.get("A"), None, &mut attributes)?;
        let mut nulls = Vec::new();
        for key in ["K", "A", "C", "Ref"] {
            if let Some(Object::Array(items)) = d.get(key).map(|o| self.file().resolve(o)).transpose()?
                && items.iter().any(|o| matches!(self.file().resolve(o), Ok(Object::Null)))
            {
                nulls.push(key);
            }
        }
        let phonetic_alphabet = d.get("PhoneticAlphabet").map(|o| self.file().resolve(o)).transpose()?;
        let phonetic_alphabet = phonetic_alphabet.as_ref().and_then(Object::as_name);
        let element_id = match d.get("ID").map(|o| self.file().resolve(o)).transpose()? {
            Some(Object::String(s)) => Some(s.as_bytes().to_vec()),
            None => None,
            Some(_) => return Err(bad("ID shall be a byte string (Table 355)")),
        };
        Ok(StructureElement {
            id,
            namespace,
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
            classes,
            revision: d.get_integer("R").unwrap_or(0),
            phoneme: text("Phoneme")?,
            phonetic_alphabet: phonetic_alphabet.map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()),
            nulls,
            stored_parent: d.get_reference("P"),
            stored_namespace: d.get_reference("NS"),
            name,
        })
    }

    fn read_attributes(
        &self,
        a: Option<&Object>,
        class: Option<&String>,
        out: &mut Vec<AttributeObject>,
    ) -> Result<()> {
        let before = out.len();
        for o in self.kid_list(a)? {
            let entries = match self.file().resolve(&o)? {
                Object::Dictionary(d) => d,
                // An attribute stream keeps its entries in the stream dictionary.
                Object::Reference(r) => self.file().get_dictionary(r)?,
                Object::Integer(revision) => {
                    // That of the object before (14.7.6.3).
                    if let Some(last) = out[before..].last_mut() {
                        last.revision = revision;
                    }
                    continue;
                }
                Object::Null => continue,
                _ => return Err(bad("attribute objects shall be dictionaries or streams (14.7.6.1)")),
            };
            out.push(AttributeObject { entries: self.direct_values(entries)?, class: class.cloned(), revision: 0 });
        }
        Ok(())
    }

    /// The attributes with their values, and those in arrays, as direct
    /// objects; `NS` stays a reference.
    fn direct_values(&self, mut entries: Dictionary) -> Result<Dictionary> {
        let item = |o: &Object| {
            let mut item = self.file().resolve(o)?;
            // User properties (Table 362).
            if let Object::Dictionary(property) = &mut item {
                for (_, value) in property.iter_mut() {
                    *value = self.file().resolve(value)?;
                }
            }
            Ok(item)
        };
        for (key, value) in entries.clone().iter() {
            if *key == "NS" {
                continue;
            }
            let resolved = match self.file().resolve(value)? {
                Object::Array(items) => Object::Array(items.iter().map(item).collect::<Result<_>>()?),
                other => other,
            };
            if resolved != *value {
                entries.insert(key.clone(), resolved);
            }
        }
        Ok(entries)
    }

    /// Name and dictionary of a namespace (Table 356).
    fn namespace(&self, ns: &Object) -> Result<(String, Dictionary)> {
        let Object::Dictionary(d) = self.file().resolve(ns)? else {
            return Err(bad("NS shall refer to a namespace dictionary (Table 355)"));
        };
        match d.get("NS").map(|n| self.file().resolve(n)).transpose()? {
            Some(Object::String(s)) => Ok((read_text_string(s.as_bytes()), d)),
            _ => Err(bad("a namespace dictionary shall have a text string NS (Table 356)")),
        }
    }

    /// Follows the role maps to a standard type and its namespace (14.7.3,
    /// 14.8.6.2). `None` if the type is not mapped.
    fn standard_type(
        &self,
        name: &str,
        namespace: Option<&(String, Dictionary)>,
        role_map: Option<&Dictionary>,
    ) -> Result<Option<(StandardType, &'static str)>> {
        let mut name = name.to_owned();
        let mut namespace = namespace.cloned();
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
                (self.stream_data(&s)?, resources)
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
        let mut forms = scan.forms;
        while let Some((form, within)) = forms.pop() {
            if within == Surroundings::None && seen.insert(form) {
                let scan = self.scan_content(page, Some(form))?;
                count += scan.unmarked;
                forms.extend(scan.forms);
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
        tree.problems.iter().for_each(|problem| push("14.7.2", problem.clone()));
        self.check_elements(&tree, tagged, push);
        if let Err(e) = self.check_root(&tree, push) {
            push("14.7.2", e.to_string());
        }
        if let Err(e) = self.check_identifiers(&tree, push) {
            push("14.7.2", e.to_string());
        }
        if let Err(e) = self.check_content_items(&tree, pages, push) {
            push("14.7.5.4", e.to_string());
        }
        self.check_forms_with_items(&tree, pages, push);
    }

    /// Entries of the structure tree root (Table 354) besides the trees.
    fn check_root(&self, tree: &StructureTree, push: &mut Push<'_>) -> Result<()> {
        match tree.dict.get("ClassMap").map(|c| self.file().resolve(c)).transpose()? {
            None | Some(Object::Null) => {}
            Some(Object::Dictionary(classes)) => {
                for (name, class) in classes.iter() {
                    let name = String::from_utf8_lossy(name.as_bytes());
                    let mut attributes = Vec::new();
                    self.read_attributes(Some(class), None, &mut attributes)?;
                    for (clause, problem) in attributes.iter().flat_map(|a| problems(&a.entries)) {
                        push(clause, format!("the attribute class {name}: {problem}"));
                    }
                }
            }
            Some(_) => push("14.7.6.2", "ClassMap shall be a dictionary (Table 354)".into()),
        }
        for key in ["AF", "PronunciationLexicon"] {
            let Some(files) = tree.dict.get(key) else { continue };
            if key == "AF" {
                self.check_associations("AF of the structure tree root", Some(files), push);
                continue;
            }
            let files = self.file().resolve(files)?;
            let indirect = |o: &Object| {
                let file = self.file().resolve(o);
                o.as_reference().is_some() && matches!(file, Ok(Object::Dictionary(_) | Object::String(_)))
            };
            if !files.as_array().is_some_and(|a| a.iter().all(indirect)) {
                let what = "PronunciationLexicon shall be an array of references to file specifications (Table 354)";
                push("14.7.2", what.into());
            }
        }
        // 14.7.6.4.
        let has = tree.elements.iter().flat_map(|e| &e.attributes);
        if has.into_iter().any(|a| a.entries.get_name("O").is_some_and(|o| *o == "UserProperties")) {
            let info = self.catalog().get("MarkInfo").map(|m| self.file().resolve(m)).transpose()?;
            let info = info.as_ref().and_then(Object::as_dictionary);
            if info.and_then(|d| d.get("UserProperties")) != Some(&Object::Boolean(true)) {
                push("14.7.6.4", "there are user properties, so UserProperties of MarkInfo shall be true".into());
            }
        }
        Ok(())
    }

    /// A form XObject is either part of a content item as a whole, or has
    /// content items of its own (14.7.5.2).
    pub(crate) fn check_forms_with_items(&self, tree: &StructureTree, pages: &[PageInfo], push: &mut Push<'_>) {
        let mut items: BTreeMap<ObjectId, usize> = BTreeMap::new();
        for kid in tree.elements.iter().flat_map(|e| &e.kids) {
            if let StructureKid::Content { stream: Some(stream), .. } = kid {
                items.insert(*stream, 0);
            }
        }
        if items.is_empty() {
            return;
        }
        let mut within_item = BTreeSet::new();
        for page in pages {
            let mut pending = vec![(None, false)];
            let mut seen = BTreeSet::new();
            while let Some((stream, inside)) = pending.pop() {
                // Other checks report content that cannot be read.
                let Ok(scan) = self.scan_content(page, stream) else { continue };
                for (form, within) in scan.forms {
                    let inside = inside || within == Surroundings::Item;
                    if let Some(count) = items.get_mut(&form) {
                        *count += 1;
                        if inside {
                            within_item.insert(form);
                        }
                    }
                    if seen.insert((form, inside)) {
                        pending.push((Some(form), inside));
                    }
                }
            }
        }
        for form in within_item {
            let what = "has content items of its own, so it shall not be painted within a content item";
            push("14.7.5.2", format!("the form {form} {what}"));
        }
        for (form, _) in items.into_iter().filter(|(_, count)| *count > 1) {
            let what = "has content items of its own, so it can only be painted once";
            push("14.7.5.2", format!("the form {form} {what}"));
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
            for key in &e.nulls {
                push("14.7.2", format!("{key} of {label} shall not contain null (Table 355, with errata)"));
            }
            for a in &e.attributes {
                // Those of classes are reported once.
                if a.class.is_none() {
                    for (clause, problem) in problems(&a.entries) {
                        push(clause, format!("{label}: {problem}"));
                    }
                }
                if let Some(ns) = a.entries.get_reference("NS")
                    && !namespaces.contains(&ns)
                    && missing_namespaces.insert(ns)
                {
                    push("14.7.2", format!("namespace {ns} is not listed in Namespaces (Table 354)"));
                }
            }
            if matches!(e.standard, Some(StandardType::Figure | StandardType::Form | StandardType::Formula)) {
                let is =
                    |key, name: &str| e.attribute("Layout", key).and_then(Object::as_name).is_some_and(|n| *n == *name);
                for (placement, size) in [("Block", "Height"), ("Inline", "Width")] {
                    if is("Placement", placement) && (is(size, "Auto") || e.attribute("Layout", size).is_none()) {
                        push("14.8.5.4.6", format!("{label} with Placement {placement} shall have a numeric {size}"));
                    }
                }
            }
        }
        // The nesting rules cover documents that use the PDF 2.0 namespace
        // (ISO/TS 32005 5.2).
        if !tree.elements.iter().any(|e| e.in_pdf_2_0) {
            return;
        }
        for v in check_rules(&tree.rule_nodes(), &tree.roots) {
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
        for e in &tree.elements {
            let is = |id: &Object, t: StandardType| match id {
                Object::String(id) => ids.get(id.as_bytes()).is_some_and(|e| e.standard == Some(t)),
                _ => true,
            };
            let headers = e.attribute("Table", "Headers").and_then(Object::as_array).unwrap_or_default();
            if headers.iter().any(|id| !is(id, StandardType::Th)) {
                push("14.8.5", format!("Headers of {} shall identify TH elements (Table 384)", describe(e)));
            }
            if e.attribute("List", "ContinuedFrom").is_some_and(|id| !is(id, StandardType::L)) {
                push("14.8.5", format!("ContinuedFrom of {} shall identify a list (Table 382)", describe(e)));
            }
        }
        let listed = match tree.dict.get("IDTree") {
            Some(t) => read_tree(self.file(), t, false)?,
            None => Vec::new(),
        };
        let mut leads_to: BTreeMap<&[u8], &Object> = BTreeMap::new();
        for (key, value) in &listed {
            if let Object::String(s) = key {
                leads_to.entry(s.as_bytes()).or_insert(value);
            }
        }
        for (id, e) in ids {
            if leads_to.get(id).map(|v| v.as_reference()) != Some(e.id) {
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
        // Of each content stream, whether it has StructParent, and its entry of
        // the parent tree.
        let mut holders: BTreeMap<ObjectId, (bool, Object)> = BTreeMap::new();
        let mut used = BTreeSet::new();
        for e in &tree.elements {
            let label = describe(e);
            for kid in &e.kids {
                match *kid {
                    StructureKid::Element(_) => {}
                    StructureKid::Content { page, stream, owner, mcid } => {
                        let Some(info) = pages.get(&page) else {
                            push("14.7.5.2", format!("{label} refers to {page}, which is not a page"));
                            continue;
                        };
                        if !used.insert((stream.unwrap_or(page), mcid)) {
                            push("14.7.5.4", format!("MCID {mcid} on page {page} belongs to several elements"));
                        }
                        if let Entry::Vacant(slot) = scans.entry((page, stream)) {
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
                        let holder = match holders.entry(stream.unwrap_or(page)) {
                            Entry::Occupied(known) => known.into_mut(),
                            Entry::Vacant(slot) => {
                                let of_stream = stream.map(|s| self.file().get_dictionary(s)).transpose()?;
                                let holder = of_stream.as_ref().unwrap_or(&info.dict);
                                let entry = holder.get_integer("StructParents").and_then(|k| parents.get(&k));
                                let entry = entry.map(|o| self.file().resolve(o)).transpose()?;
                                slot.insert((holder.contains_key("StructParent"), entry.unwrap_or(Object::Null)))
                            }
                        };
                        if holder.0 {
                            let what = "shall not have both StructParent and StructParents";
                            push("14.7.5.4", format!("object {} {what}", stream.unwrap_or(page)));
                        }
                        if let Some(owner) = owner
                            && self.file().resolve(&owner.into())? == Object::Null
                        {
                            push("14.7.5.2", format!("{label}: StmOwn refers to missing object {owner} (Table 357)"));
                        }
                        let back = holder
                            .1
                            .as_array()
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
