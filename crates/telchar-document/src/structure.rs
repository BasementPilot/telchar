//! Writing the logical structure of tagged PDF (ISO 32000-2 14.7, 14.8):
//! structure elements, namespaces with role maps, and the parent tree. Files
//! before PDF 2.0 have no namespaces, but one role map for all types.
//!
//! Elements are created with [`crate::DocumentBuilder::add_element`]; page
//! content is attached with [`crate::PageBuilder::begin_tag`] and link
//! annotations with [`crate::PageBuilder::add_tagged_link`]. Children appear
//! in the structure in the order of these calls, which therefore is the
//! logical content order (14.8.2.5).

use crate::attachment::FileId;
use crate::attributes::Attributes;
use crate::navigation::build_tree;
use crate::standard::{
    NAMESPACE_MATHML, NAMESPACE_PDF_1_7, NAMESPACE_PDF_2_0, RuleKid, RuleNode, StandardType, check_rules,
};
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::{FileWriter, Version};
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, ObjectId, PdfString, Result, encode_text_string};

pub(crate) fn err(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, m)
}

/// A structure element of the document being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementId(pub(crate) usize);

/// A custom structure namespace of the document being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NamespaceId(usize);

/// The type of a structure element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElementType {
    /// A standard structure type.
    Standard(StandardType),
    /// A type of a custom namespace, role mapped with
    /// [`crate::DocumentBuilder::map_role`] (not needed for MathML, 14.8.6.3).
    Custom {
        /// The namespace.
        namespace: NamespaceId,
        /// The type name.
        name: String,
    },
}

/// A phonetic alphabet (Table 355).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneticAlphabet {
    /// `ipa`: the International Phonetic Alphabet, the default.
    Ipa,
    /// `x-sampa`: an ASCII notation of the International Phonetic Alphabet.
    XSampa,
    /// `zh-Latn-pinyin`: Pinyin for Mandarin.
    Pinyin,
    /// `zh-Latn-wadegile`: Wade-Giles for Mandarin.
    WadeGiles,
    /// Another alphabet.
    Other(String),
}

impl PhoneticAlphabet {
    /// The name in the file.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Ipa => "ipa",
            Self::XSampa => "x-sampa",
            Self::Pinyin => "zh-Latn-pinyin",
            Self::WadeGiles => "zh-Latn-wadegile",
            Self::Other(name) => name,
        }
    }

    /// The alphabet with this name.
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        for known in [Self::Ipa, Self::XSampa, Self::Pinyin, Self::WadeGiles] {
            if known.name() == name {
                return known;
            }
        }
        Self::Other(name.into())
    }
}

/// The description of a structure element (Table 355).
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// The structure type.
    pub kind: ElementType,
    /// `T`: a title for this specific element.
    pub title: Option<String>,
    /// `Lang`: a BCP 47 tag (14.9.2).
    pub language: Option<String>,
    /// `Alt`: alternate description (14.9.3).
    pub alt: Option<String>,
    /// `ActualText`: replacement text (14.9.4).
    pub actual_text: Option<String>,
    /// `E`: expansion of an abbreviation (14.9.5).
    pub expansion: Option<String>,
    /// `ID`: an identifier unique in the document.
    pub id: Option<String>,
    /// `Ref`: elements this one refers to (footnotes, targets).
    pub refs: Vec<ElementId>,
    /// `A`: attribute objects.
    pub attributes: Vec<Attributes>,
    /// `C`: classes of attributes (14.7.6.2). Later ones take precedence.
    pub classes: Vec<String>,
    /// `Phoneme`: the pronunciation (14.9.6).
    pub phoneme: Option<String>,
    /// `PhoneticAlphabet` of `phoneme`, also of the elements within this one.
    pub phonetic_alphabet: Option<PhoneticAlphabet>,
    /// `AF`: associated files (14.13.6).
    pub files: Vec<FileId>,
}

impl Element {
    /// An element of the given type.
    #[must_use]
    pub fn new(kind: StandardType) -> Self {
        Self::of(ElementType::Standard(kind))
    }

    /// An element of a custom type.
    #[must_use]
    pub fn custom(namespace: NamespaceId, name: impl Into<String>) -> Self {
        Self::of(ElementType::Custom { namespace, name: name.into() })
    }

    fn of(kind: ElementType) -> Self {
        Self {
            kind,
            title: None,
            language: None,
            alt: None,
            actual_text: None,
            expansion: None,
            id: None,
            refs: Vec::new(),
            attributes: Vec::new(),
            classes: Vec::new(),
            phoneme: None,
            phonetic_alphabet: None,
            files: Vec::new(),
        }
    }

    /// Sets the title.
    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Sets the language.
    #[must_use]
    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = Some(language.into());
        self
    }

    /// Sets the alternate description.
    #[must_use]
    pub fn with_alt(mut self, alt: impl Into<String>) -> Self {
        self.alt = Some(alt.into());
        self
    }

    /// Sets the replacement text.
    #[must_use]
    pub fn with_actual_text(mut self, text: impl Into<String>) -> Self {
        self.actual_text = Some(text.into());
        self
    }

    /// Adds an attribute object.
    #[must_use]
    pub fn with_attributes(mut self, attributes: Attributes) -> Self {
        self.attributes.push(attributes);
        self
    }

    /// Adds the attributes of a class, which is defined with
    /// [`crate::DocumentBuilder::add_attribute_class`].
    #[must_use]
    pub fn with_class(mut self, class: impl Into<String>) -> Self {
        self.classes.push(class.into());
        self
    }

    /// Sets the pronunciation, an exact replacement of the content (14.9.6).
    #[must_use]
    pub fn with_phoneme(mut self, phoneme: impl Into<String>, alphabet: PhoneticAlphabet) -> Self {
        self.phoneme = Some(phoneme.into());
        self.phonetic_alphabet = Some(alphabet);
        self
    }

    /// Associates a file with the element, for example the data of a chart.
    #[must_use]
    pub fn with_file(mut self, file: FileId) -> Self {
        self.files.push(file);
        self
    }

    /// Adds a reference to another element.
    #[must_use]
    pub fn with_ref(mut self, target: ElementId) -> Self {
        self.refs.push(target);
        self
    }
}

impl From<StandardType> for Element {
    fn from(kind: StandardType) -> Self {
        Self::new(kind)
    }
}

/// A child of an element, in logical order.
#[derive(Debug, Clone, Copy)]
enum Kid {
    Element(usize),
    /// A marked-content sequence of a page or form (by tagging token).
    Marked {
        page: usize,
        mcid: usize,
    },
    /// A link annotation of a page (by tagging token and index).
    Link {
        page: usize,
        index: usize,
    },
}

#[derive(Debug, Clone)]
struct Node {
    element: Element,
    parent: Option<usize>,
    kids: Vec<Kid>,
}

#[derive(Debug, Clone)]
struct Namespace {
    uri: String,
    roles: BTreeMap<String, StandardType>,
}

/// The structure of a document under construction.
#[derive(Debug, Clone, Default)]
pub(crate) struct Structure {
    nodes: Vec<Node>,
    namespaces: Vec<Namespace>,
    tokens: usize,
    /// Form XObjects with content items, by tagging token.
    forms: BTreeMap<usize, (ObjectId, Vec<ElementId>)>,
    classes: BTreeMap<String, Vec<Attributes>>,
    lexicons: Vec<FileId>,
    /// Files associated with the structure tree root.
    files: Vec<FileId>,
}

/// Where the content items of a tagging token are.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// Index of the page.
    page: usize,
    /// The form XObject on it, if the items are not in the page's content.
    form: Option<ObjectId>,
}

/// Structure data of a page or form XObject.
#[derive(Debug, Clone, Default)]
pub(crate) struct PageTags {
    /// The tagging token, if anything on the page is tagged.
    token: Option<usize>,
    /// The element of each marked-content identifier.
    pub(crate) mcids: Vec<ElementId>,
}

/// Object identifiers and pages of all elements.
#[derive(Debug, Default)]
pub(crate) struct Resolved {
    pub(crate) ids: Vec<ObjectId>,
    /// The page a structure destination leads to (12.3.2.3), by index.
    pub(crate) pages: Vec<usize>,
    /// Form XObjects with content items, and the page each is painted on.
    pub(crate) forms: BTreeMap<ObjectId, usize>,
}

/// What the structure writer needs to know about one page.
pub(crate) struct PageRef<'p> {
    pub(crate) id: ObjectId,
    pub(crate) tags: &'p PageTags,
    /// Each link annotation with its parent tree key (`None` if untagged).
    pub(crate) links: Vec<(ObjectId, Option<i64>)>,
    /// Parent tree key of the page, if it has tagged content.
    pub(crate) key: Option<i64>,
}

impl Structure {
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Whether something needs a structure tree root besides elements.
    pub(crate) fn has_root_entries(&self) -> bool {
        !self.classes.is_empty() || !self.lexicons.is_empty() || !self.files.is_empty()
    }

    pub(crate) fn has_user_properties(&self) -> bool {
        self.all_attributes().any(|a| matches!(a, Attributes::UserProperties(_)))
    }

    /// The attributes of all elements and classes.
    fn all_attributes(&self) -> impl Iterator<Item = &Attributes> {
        self.nodes.iter().flat_map(|n| &n.element.attributes).chain(self.classes.values().flatten())
    }

    pub(crate) fn add_class(&mut self, name: String, attributes: Vec<Attributes>) -> Result<()> {
        if attributes.is_empty() || self.classes.contains_key(&name) {
            return Err(err(format!("the attribute class {name:?} is empty or already defined")));
        }
        self.classes.insert(name, attributes);
        Ok(())
    }

    pub(crate) fn add_lexicon(&mut self, file: FileId) {
        self.lexicons.push(file);
    }

    pub(crate) fn lexicons(&self) -> impl Iterator<Item = FileId> + '_ {
        self.lexicons.iter().copied()
    }

    pub(crate) fn associate(&mut self, file: FileId) {
        self.files.push(file);
    }

    /// Keeps what belongs to a form XObject with content items.
    pub(crate) fn add_form(&mut self, form: ObjectId, tags: PageTags) {
        if let Some(token) = tags.token {
            self.forms.insert(token, (form, tags.mcids));
        }
    }

    /// The form XObjects with content items.
    pub(crate) fn forms(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.forms.values().map(|(id, _)| *id)
    }

    fn node(&self, id: ElementId) -> Result<&Node> {
        self.nodes.get(id.0).ok_or_else(|| err("structure element does not belong to this document"))
    }

    pub(crate) fn element_mut(&mut self, id: ElementId) -> Result<&mut Element> {
        let node = self.nodes.get_mut(id.0);
        Ok(&mut node.ok_or_else(|| err("structure element does not belong to this document"))?.element)
    }

    pub(crate) fn add(&mut self, parent: Option<ElementId>, element: Element) -> Result<ElementId> {
        if let Some(p) = parent {
            self.node(p)?;
        }
        if element.kind == ElementType::Standard(StandardType::Heading(0)) {
            return Err(err("heading levels start at 1 (Table 366)"));
        }
        let index = self.nodes.len();
        self.nodes.push(Node { element, parent: parent.map(|p| p.0), kids: Vec::new() });
        if let Some(p) = parent {
            self.nodes[p.0].kids.push(Kid::Element(index));
        }
        Ok(ElementId(index))
    }

    pub(crate) fn add_namespace(&mut self, uri: &str) -> NamespaceId {
        if let Some(i) = self.namespaces.iter().position(|n| n.uri == uri) {
            return NamespaceId(i);
        }
        self.namespaces.push(Namespace { uri: uri.into(), roles: BTreeMap::new() });
        NamespaceId(self.namespaces.len() - 1)
    }

    pub(crate) fn map_role(&mut self, namespace: NamespaceId, name: &str, role: StandardType) -> Result<()> {
        let ns = self.namespaces.get_mut(namespace.0).ok_or_else(|| err("unknown structure namespace"))?;
        if ns.uri == NAMESPACE_PDF_1_7 || ns.uri == NAMESPACE_PDF_2_0 {
            return Err(err("types of the standard structure namespaces are not role mapped"));
        }
        ns.roles.insert(name.into(), role);
        Ok(())
    }

    /// The standard type of an element after role mapping (14.8.6.2);
    /// `None` only for MathML.
    pub(crate) fn standard(&self, id: ElementId) -> Result<Option<StandardType>> {
        match &self.node(id)?.element.kind {
            ElementType::Standard(t) => Ok(Some(*t)),
            ElementType::Custom { namespace, name } => {
                let ns = self.namespaces.get(namespace.0).ok_or_else(|| err("unknown structure namespace"))?;
                match ns.roles.get(name) {
                    Some(t) => Ok(Some(*t)),
                    None if ns.uri == NAMESPACE_MATHML => Ok(None),
                    None => Err(err(format!("structure type {name} is not role mapped to a standard type (14.8.4.1)"))),
                }
            }
        }
    }

    /// The role map of a file before PDF 2.0, which has no namespaces: types
    /// of custom ones, and those that are new in PDF 2.0 (Annex M).
    fn role_map(&self) -> Result<Dictionary> {
        let mut roles: BTreeMap<String, StandardType> = BTreeMap::new();
        for (i, node) in self.nodes.iter().enumerate() {
            let what = match &node.element.kind {
                ElementType::Standard(t) => t.name().into_owned(),
                ElementType::Custom { name, .. } => name.clone(),
            };
            if node.element.phoneme.is_some() || node.element.phonetic_alphabet.is_some() {
                return Err(err(format!("the pronunciation of {what} requires PDF 2.0 (Table 355)")));
            }
            if !node.element.refs.is_empty() {
                return Err(err(format!("Ref of {what} requires PDF 2.0 (Table 355)")));
            }
            let Some(standard) = self.standard(ElementId(i))? else {
                return Err(err(format!("the type {what} of MathML requires PDF 2.0 (14.8.6.3)")));
            };
            let Some(role) = standard.in_pdf_1_7() else {
                return Err(err(format!("the structure type {} requires PDF 2.0 (Annex M)", standard.name())));
            };
            if let Some(known) = StandardType::from_name(&what, NAMESPACE_PDF_1_7) {
                if known != role {
                    let message = format!("{what} is a standard type, so it cannot stand for {}", role.name());
                    return Err(err(format!("{message} before PDF 2.0, where types have no namespaces")));
                }
            } else if roles.insert(what.clone(), role).is_some_and(|other| other != role) {
                return Err(err(format!("{what} has several roles, which requires the namespaces of PDF 2.0")));
            }
        }
        let mut map = Dictionary::new();
        for (name, role) in roles {
            map.insert(Name::new(name.into_bytes())?, Object::Name(Name::new(role.name().into_owned().into_bytes())?));
        }
        Ok(map)
    }

    pub(crate) fn type_name(&self, id: ElementId) -> Result<Name> {
        Name::new(match &self.node(id)?.element.kind {
            ElementType::Standard(t) => t.name().into_owned().into_bytes(),
            ElementType::Custom { name, .. } => name.clone().into_bytes(),
        })
    }

    fn token(&mut self, tags: &mut PageTags) -> usize {
        *tags.token.get_or_insert_with(|| {
            self.tokens += 1;
            self.tokens - 1
        })
    }

    /// Attaches the next marked-content sequence of a page to `id` and
    /// returns its marked-content identifier.
    pub(crate) fn attach_content(&mut self, id: ElementId, tags: &mut PageTags) -> Result<usize> {
        self.node(id)?;
        let page = self.token(tags);
        let mcid = tags.mcids.len();
        tags.mcids.push(id);
        self.nodes[id.0].kids.push(Kid::Marked { page, mcid });
        Ok(mcid)
    }

    /// Attaches link number `index` of a page to `id`.
    pub(crate) fn attach_link(&mut self, id: ElementId, tags: &mut PageTags, index: usize) -> Result<()> {
        // WTPDF 8.2.5.20 allows Reference besides Link (Table 368).
        match self.standard(id)? {
            Some(StandardType::Link | StandardType::Reference) => {}
            _ => return Err(err("link annotations belong in Link or Reference elements (14.8.4.7.2)")),
        }
        let page = self.token(tags);
        self.nodes[id.0].kids.push(Kid::Link { page, index });
        Ok(())
    }

    /// Fails if no annotation other than links and widgets can be attached
    /// to `id`.
    pub(crate) fn check_annotation(&self, id: ElementId) -> Result<()> {
        if self.standard(id)? != Some(StandardType::Annot) {
            return Err(err("annotations other than links belong in Annot elements (14.8.4.7.2)"));
        }
        Ok(())
    }

    /// Attaches annotation number `index` of a page, which is not a link,
    /// to `id`.
    pub(crate) fn attach_annotation(&mut self, id: ElementId, tags: &mut PageTags, index: usize) -> Result<()> {
        self.check_annotation(id)?;
        let page = self.token(tags);
        self.nodes[id.0].kids.push(Kid::Link { page, index });
        Ok(())
    }

    /// Fails if no widget annotation can be attached to `id`.
    pub(crate) fn check_widget(&self, id: ElementId) -> Result<()> {
        if self.standard(id)? != Some(StandardType::Form) {
            return Err(err("widget annotations belong in Form elements (14.8.4.7.2)"));
        }
        if self.nodes[id.0].kids.iter().any(|k| matches!(k, Kid::Link { .. })) {
            return Err(err("a Form element shall enclose at most one widget annotation (WTPDF 8.10.1)"));
        }
        Ok(())
    }

    /// Attaches a widget annotation, number `index` of a page, to `id`.
    pub(crate) fn attach_widget(&mut self, id: ElementId, tags: &mut PageTags, index: usize) -> Result<()> {
        self.check_widget(id)?;
        let page = self.token(tags);
        self.nodes[id.0].kids.push(Kid::Link { page, index });
        Ok(())
    }

    /// All files associated with elements and the structure as a whole.
    pub(crate) fn files(&self) -> impl Iterator<Item = FileId> + '_ {
        self.nodes.iter().flat_map(|n| n.element.files.iter().copied()).chain(self.files.iter().copied())
    }

    /// Validates the tree and assigns object identifiers. `forms` has the
    /// page that each form XObject with content items is painted on.
    pub(crate) fn resolve(
        &self,
        writer: &mut FileWriter,
        pages: &[&PageTags],
        forms: BTreeMap<ObjectId, usize>,
    ) -> Result<Resolved> {
        if writer.version() < Version::PDF_2_0 {
            self.role_map()?;
            if !self.lexicons.is_empty() || self.all_attributes().any(|a| a.namespace().is_some()) {
                return Err(err("pronunciation lexicons and attributes of namespaces require PDF 2.0 (14.7)"));
            }
        }
        let places = self.places(pages, &forms)?;
        let mut rule_nodes = Vec::with_capacity(self.nodes.len());
        for (i, n) in self.nodes.iter().enumerate() {
            let standard = self.standard(ElementId(i))?;
            for a in &n.element.attributes {
                a.check(standard, &|e| self.standard(e))?;
            }
            for class in &n.element.classes {
                let Some(attributes) = self.classes.get(class) else {
                    return Err(err(format!("the attribute class {class:?} is not defined (14.7.6.2)")));
                };
                attributes.iter().try_for_each(|a| a.check(standard, &|e| self.standard(e)))?;
            }
            let kid = |k: &Kid| if let Kid::Element(e) = k { RuleKid::Element(*e) } else { RuleKid::Content };
            rule_nodes.push(RuleNode { standard, parent: n.parent, kids: n.kids.iter().map(kid).collect() });
        }
        let roots: Vec<usize> = self.roots().collect();
        if let Some(v) = check_rules(&rule_nodes, &roots).first() {
            return Err(err(format!("structure: {} ({})", v.message, v.clause)));
        }
        // Children have larger indices than their parents, so one backward
        // pass finds the first page of every subtree (12.3.2.3).
        let mut first: Vec<Option<usize>> = vec![None; self.nodes.len()];
        for (i, n) in self.nodes.iter().enumerate().rev() {
            first[i] = n.kids.iter().find_map(|k| match k {
                Kid::Element(e) => first[*e],
                Kid::Marked { page, .. } | Kid::Link { page, .. } => places.get(page).map(|p| p.page),
            });
        }
        Ok(Resolved {
            ids: self.nodes.iter().map(|_| writer.reserve()).collect(),
            pages: first.into_iter().map(|p| p.unwrap_or(0)).collect(),
            forms,
        })
    }

    fn roots(&self) -> impl Iterator<Item = usize> + '_ {
        self.nodes.iter().enumerate().filter(|(_, n)| n.parent.is_none()).map(|(i, _)| i)
    }

    /// Maps tagging tokens to pages and form XObjects.
    fn places(&self, pages: &[&PageTags], forms: &BTreeMap<ObjectId, usize>) -> Result<BTreeMap<usize, Place>> {
        let mut map = BTreeMap::new();
        for (i, p) in pages.iter().enumerate() {
            if let Some(t) = p.token
                && map.insert(t, Place { page: i, form: None }).is_some()
            {
                return Err(err("a page with tagged content was added twice"));
            }
        }
        for (token, (id, _)) in &self.forms {
            let &page = forms.get(id).ok_or_else(|| err("a form XObject with tagged content is not painted"))?;
            if map.insert(*token, Place { page, form: Some(*id) }).is_some() {
                return Err(err("a form XObject with tagged content was added twice"));
            }
        }
        if map.len() != self.tokens {
            return Err(err("a page or form XObject with tagged content was not added to the document"));
        }
        Ok(map)
    }

    /// Element identifiers: the given ones, and generated ones for elements
    /// that `Headers` or `ContinuedFrom` refer to, and, if wanted, for notes.
    fn element_ids(&self, of_notes: bool) -> Result<BTreeMap<usize, Vec<u8>>> {
        let mut ids = BTreeMap::new();
        let mut taken = BTreeSet::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if let Some(id) = &n.element.id {
                if !taken.insert(id.clone().into_bytes()) {
                    return Err(err(format!("element identifier {id:?} is not unique (Table 355)")));
                }
                ids.insert(i, id.clone().into_bytes());
            }
        }
        let mut wanted: Vec<usize> =
            self.all_attributes().flat_map(Attributes::referenced_elements).map(|e| e.0).collect();
        if of_notes {
            let is_note =
                |i: &usize| matches!(self.standard(ElementId(*i)), Ok(Some(StandardType::Note | StandardType::FENote)));
            wanted.extend((0..self.nodes.len()).filter(is_note));
        }
        for i in wanted {
            if ids.contains_key(&i) {
                continue;
            }
            let mut id = format!("e{i}");
            while !taken.insert(id.clone().into_bytes()) {
                id.push('_');
            }
            ids.insert(i, id.into_bytes());
        }
        Ok(ids)
    }

    /// Writes all elements, namespaces, the identifier tree and the parent
    /// tree, and returns the structure tree root.
    pub(crate) fn write(
        &self,
        writer: &mut FileWriter,
        resolved: &Resolved,
        pages: &[PageRef<'_>],
        form_keys: &BTreeMap<ObjectId, i64>,
    ) -> Result<ObjectId> {
        let tags: Vec<&PageTags> = pages.iter().map(|p| p.tags).collect();
        let places = self.places(&tags, &resolved.forms)?;
        let page_of = |token: &usize| {
            let place = places.get(token);
            let page = place.and_then(|p| pages.get(p.page)).ok_or_else(|| err("tagged page is missing"))?;
            Ok::<_, Error>((page, place.and_then(|p| p.form)))
        };
        let root_id = writer.reserve();
        let has_namespaces = writer.version() >= Version::PDF_2_0;
        // PDF/UA-1, which follows PDF 1.7, demands identifiers of notes.
        let element_ids = self.element_ids(!has_namespaces)?;
        let mut namespace_ids: BTreeMap<&str, ObjectId> = BTreeMap::new();
        let uri = |n: &Node| match &n.element.kind {
            ElementType::Standard(t) => Ok(t.namespace()),
            ElementType::Custom { namespace, .. } => self.namespace_name(*namespace),
        };
        for n in self.nodes.iter().filter(|_| has_namespaces) {
            namespace_ids.entry(uri(n)?).or_insert_with(|| writer.reserve());
        }
        for namespace in self.all_attributes().filter_map(Attributes::namespace) {
            namespace_ids.entry(self.namespace_name(namespace)?).or_insert_with(|| writer.reserve());
        }
        // Targets of role maps need namespace dictionaries as well (Table 356).
        for ns in &self.namespaces {
            if namespace_ids.contains_key(ns.uri.as_str()) {
                for role in ns.roles.values() {
                    namespace_ids.entry(role.namespace()).or_insert_with(|| writer.reserve());
                }
            }
        }
        let namespace_object = |namespace: NamespaceId| Ok(namespace_ids[self.namespace_name(namespace)?]);
        let attribute_list = |attributes: &[Attributes]| -> Result<Vec<Object>> {
            attributes.iter().map(|a| Ok(a.to_dictionary(&element_ids, &namespace_object)?.into())).collect()
        };

        for (i, n) in self.nodes.iter().enumerate() {
            let ns = namespace_ids.get(uri(n)?).copied();
            let parent = n.parent.map_or(root_id, |p| resolved.ids[p]);
            let mut d = self.element_dictionary(i, parent, ns, resolved, &element_ids)?;
            set_one_or_many(&mut d, "A", attribute_list(&n.element.attributes)?);

            // Pg is the page of the first content item; items on other pages
            // name their page themselves (Tables 355, 357, 358).
            let mut pg = None;
            let mut kids = Vec::with_capacity(n.kids.len());
            for k in &n.kids {
                kids.push(match k {
                    Kid::Element(c) => Object::Reference(resolved.ids[*c]),
                    Kid::Marked { page, mcid } => {
                        let (page, form) = page_of(page)?;
                        let same = *pg.get_or_insert(page.id) == page.id;
                        if same && form.is_none() {
                            Object::from(*mcid)
                        } else {
                            let mut mcr = Dictionary::new().with("Type", Object::name("MCR"));
                            if !same {
                                mcr.set("Pg", page.id);
                            }
                            if let Some(form) = form {
                                mcr.set("Stm", form);
                            }
                            Object::Dictionary(mcr.with("MCID", *mcid))
                        }
                    }
                    Kid::Link { page, index } => {
                        let (page, _) = page_of(page)?;
                        let &(annotation, _) = page.links.get(*index).ok_or_else(|| err("tagged link is missing"))?;
                        let mut objr = Dictionary::new().with("Type", Object::name("OBJR")).with("Obj", annotation);
                        if *pg.get_or_insert(page.id) != page.id {
                            objr.set("Pg", page.id);
                        }
                        Object::Dictionary(objr)
                    }
                });
            }
            if let Some(pg) = pg {
                d.set("Pg", pg);
            }
            set_one_or_many(&mut d, "K", kids);
            writer.set(resolved.ids[i], d)?;
        }

        let mut classes = Dictionary::new();
        for (name, attributes) in &self.classes {
            let mut entry = Dictionary::new();
            set_one_or_many(&mut entry, "A", attribute_list(attributes)?);
            if let Some(value) = entry.get("A") {
                classes.insert(Name::new(name.clone().into_bytes())?, value.clone());
            }
        }
        for (uri, id) in &namespace_ids {
            let mut roles = Dictionary::new();
            for (name, role) in self.namespaces.iter().filter(|n| n.uri == *uri).flat_map(|n| &n.roles) {
                let target = vec![
                    Name::new(role.name().into_owned().into_bytes())?.into(),
                    Object::Reference(namespace_ids[role.namespace()]),
                ];
                roles.insert(Name::new(name.clone().into_bytes())?, Object::Array(target));
            }
            let mut d = Dictionary::new().with("Type", Object::name("Namespace")).with("NS", encode_text_string(uri));
            if !roles.is_empty() {
                d.set("RoleMapNS", roles);
            }
            writer.set(*id, d)?;
        }

        let mut root = Dictionary::new().with("Type", Object::name("StructTreeRoot"));
        if has_namespaces {
            root.set("Namespaces", Object::Array(namespace_ids.values().map(|&i| i.into()).collect()));
        } else {
            let roles = self.role_map()?;
            if !roles.is_empty() {
                root.set("RoleMap", roles);
            }
        }
        set_one_or_many(&mut root, "K", self.roots().map(|r| Object::Reference(resolved.ids[r])).collect());

        if !classes.is_empty() {
            root.set("ClassMap", classes);
        }
        for (key, files) in [("PronunciationLexicon", &self.lexicons), ("AF", &self.files)] {
            if !files.is_empty() {
                root.set(key, Object::Array(files.iter().map(|f| f.0.into()).collect()));
            }
        }

        // The parent tree (14.7.5.4): an array per page or form, a reference
        // per link.
        let mut parents: BTreeMap<i64, Object> = BTreeMap::new();
        for (form, mcids) in self.forms.values() {
            let elements = mcids.iter().map(|e| Object::Reference(resolved.ids[e.0])).collect();
            let key = form_keys.get(form).ok_or_else(|| err("tagged form is missing"))?;
            parents.insert(*key, Object::Array(elements));
        }
        for p in pages {
            if let Some(key) = p.key {
                let elements = p.tags.mcids.iter().map(|e| Object::Reference(resolved.ids[e.0])).collect();
                parents.insert(key, Object::Array(elements));
            }
        }
        for (i, n) in self.nodes.iter().enumerate() {
            for k in &n.kids {
                if let Kid::Link { page, index } = k
                    && let Some((_, Some(key))) = page_of(page)?.0.links.get(*index)
                {
                    parents.insert(*key, resolved.ids[i].into());
                }
            }
        }
        if let Some(last) = parents.keys().next_back().copied() {
            root.set("ParentTreeNextKey", last + 1);
            let entries = parents.into_iter().map(|(k, v)| (Object::Integer(k), v)).collect();
            let tree = build_tree(entries, true, &mut |d| writer.add(d));
            root.set("ParentTree", writer.add(tree));
        }
        if !element_ids.is_empty() {
            let mut sorted: Vec<(Vec<u8>, usize)> = element_ids.into_iter().map(|(i, id)| (id, i)).collect();
            sorted.sort();
            let entries =
                sorted.into_iter().map(|(id, i)| (PdfString::literal(id).into(), resolved.ids[i].into())).collect();
            let tree = build_tree(entries, false, &mut |d| writer.add(d));
            root.set("IDTree", writer.add(tree));
        }
        writer.set(root_id, root)?;
        Ok(root_id)
    }

    fn namespace_name(&self, id: NamespaceId) -> Result<&str> {
        Ok(&self.namespaces.get(id.0).ok_or_else(|| err("unknown structure namespace"))?.uri)
    }

    /// The structure element dictionary without `Pg`, `K` and `A` (Table
    /// 355).
    fn element_dictionary(
        &self,
        index: usize,
        parent: ObjectId,
        namespace: Option<ObjectId>,
        resolved: &Resolved,
        element_ids: &BTreeMap<usize, Vec<u8>>,
    ) -> Result<Dictionary> {
        let e = &self.nodes[index].element;
        let mut d = Dictionary::new()
            .with("Type", Object::name("StructElem"))
            .with("S", self.type_name(ElementId(index))?)
            .with("P", parent);
        if let Some(namespace) = namespace {
            d.set("NS", namespace);
        }
        for (key, v) in [
            ("T", &e.title),
            ("Lang", &e.language),
            ("Alt", &e.alt),
            ("E", &e.expansion),
            ("ActualText", &e.actual_text),
            ("Phoneme", &e.phoneme),
        ] {
            if let Some(v) = v {
                if key == "Lang" {
                    crate::language::require_identifier(v)?;
                }
                d.set(key, encode_text_string(v));
            }
        }
        if let Some(id) = element_ids.get(&index) {
            d.set("ID", PdfString::literal(id.clone()));
        }
        if !e.refs.is_empty() {
            let mut refs = Vec::with_capacity(e.refs.len());
            for r in &e.refs {
                self.node(*r)?;
                refs.push(Object::Reference(resolved.ids[r.0]));
            }
            d.set("Ref", Object::Array(refs));
        }
        let classes = e.classes.iter().map(|c| Ok(Name::new(c.clone().into_bytes())?.into()));
        set_one_or_many(&mut d, "C", classes.collect::<Result<_>>()?);
        if let Some(alphabet) = &e.phonetic_alphabet {
            d.set("PhoneticAlphabet", Name::new(alphabet.name().to_owned().into_bytes())?);
        }
        if !e.files.is_empty() {
            d.set("AF", Object::Array(e.files.iter().map(|f| f.0.into()).collect()));
        }
        Ok(d)
    }
}

/// Sets `key` to the only value, or to an array of several; nothing if empty.
fn set_one_or_many(d: &mut Dictionary, key: &'static str, mut values: Vec<Object>) {
    match values.len() {
        0 => {}
        1 => d.set(key, values.remove(0)),
        _ => d.set(key, Object::Array(values)),
    }
}
