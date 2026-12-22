//! New documents from the pages of existing ones: merging, splitting and
//! reordering (ISO 32000-2 7.7.3), with everything in the documents that
//! belongs to these pages (ADR 0038).

use crate::assembly_structure::Structure;
use crate::content::parse_content;
use crate::fields::{fields, form};
use crate::metadata::Metadata;
use crate::names::NameTree;
use crate::navigation::{LabelStyle, PageLabel, build_tree, read_tree};
use crate::reader::{Document, PageInfo};
use crate::redaction::remove_signatures;
use crate::rewrite::{Rewrite, renumbered, renumbered_entries};
use crate::structure::err;
use crate::xmp::Xmp;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hasher};
use telchar_file::{Access, DeveloperExtension, Encryption, FileWriter, SectionKind, TrailerInfo, Version, XrefMode};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result, Stream, decode_text_string,
    encode_text_string, to_vec,
};

/// The nesting of outlines and layer lists that is followed.
const MAX_DEPTH: usize = 64;
/// The outline items of a document that are read.
const MAX_ITEMS: usize = 1_000_000;
/// Kids of a node of the page tree.
const FANOUT: usize = 32;

/// Namespaces of metadata with which a file claims to follow a standard:
/// PDF/A, PDF/X, PDF/UA, PDF/E, PDF/VT, PDF declarations and ZUGFeRD.
const CLAIMS: [&str; 8] = [
    "http://www.aiim.org/pdfa/ns/id/",
    "http://www.npes.org/pdfx/ns/id/",
    "http://www.aiim.org/pdfua/ns/id/",
    "http://www.aiim.org/pdfe/ns/id/",
    "http://www.npes.org/pdfvt/ns/id/",
    "http://pdfa.org/declarations/",
    // An electronic invoice is a PDF/A file.
    crate::invoice::FACTUR_X,
    crate::invoice::ZUGFERD_2_0,
];

/// How a [`DocumentAssembly`] works.
#[derive(Debug, Clone, Default)]
pub struct AssemblyOptions {
    encryption: Option<Encryption>,
    decrypt: bool,
    remove_signatures: bool,
}

impl AssemblyOptions {
    /// Fails rather than lose a signature or the encryption.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Encrypts the new file, which requires PDF 2.0.
    #[must_use]
    pub fn encrypt(mut self, encryption: Encryption) -> Self {
        self.encryption = Some(encryption);
        self
    }

    /// Permits that pages of encrypted documents get into a file that is not
    /// encrypted.
    #[must_use]
    pub fn decrypt(mut self) -> Self {
        self.decrypt = true;
        self
    }

    /// Permits documents that are signed. The signatures are removed, because
    /// they cannot stay valid.
    #[must_use]
    pub fn remove_signatures(mut self) -> Self {
        self.remove_signatures = true;
        self
    }
}

/// The pages of a document for [`DocumentAssembly::append`], and what comes
/// with them.
#[derive(Debug, Clone, Default)]
pub struct PageSelection {
    pages: Option<Vec<usize>>,
    title: Option<String>,
    without_files: bool,
}

impl PageSelection {
    /// All pages.
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// These pages in this order, counted from 0.
    #[must_use]
    pub fn pages(pages: impl IntoIterator<Item = usize>) -> Self {
        Self { pages: Some(pages.into_iter().collect()), ..Self::default() }
    }

    /// Puts the outline of the document below a new item with this title,
    /// which leads to the first of the pages.
    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Leaves out the files that are attached to the document as a whole.
    /// Files at single pages and annotations stay.
    #[must_use]
    pub fn without_files(mut self) -> Self {
        self.without_files = true;
        self
    }
}

/// The result of [`DocumentAssembly::finish`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assembled {
    /// The new file.
    pub pdf: Vec<u8>,
    /// What is missing or has another name than before, such as links to pages
    /// that are not in the new file, for a person to read.
    pub notes: Vec<String>,
}

/// An outline item with its position in the new file still open.
#[derive(Debug)]
struct Item {
    dict: Dictionary,
    kids: Vec<Item>,
    is_open: bool,
}

/// A page label: style and prefix as in the file, and the number.
#[derive(Debug, Clone, PartialEq)]
struct Label {
    style: Option<LabelStyle>,
    prefix: Option<String>,
    number: u32,
}

/// Puts pages of existing documents together to a new one.
///
/// ```
/// # use telchar_document::{DocumentAssembly, DocumentBuilder, Document, PageBuilder, PageSelection, Rect};
/// # let mut doc = DocumentBuilder::new();
/// # for _ in 0..3 { doc.add_page(PageBuilder::new(Rect::a4()))?; }
/// # let (first, second) = (doc.finish()?, { let mut d = DocumentBuilder::new();
/// # d.add_page(PageBuilder::new(Rect::a5()))?; d.finish()? });
/// let (first, second) = (Document::open(&first)?, Document::open(&second)?);
/// let mut assembly = DocumentAssembly::new();
/// assembly.append(&first, &PageSelection::pages([2, 0]))?;
/// assembly.append(&second, &PageSelection::all().with_title("Appendix"))?;
/// let new = assembly.finish()?;
/// assert_eq!(Document::open(&new.pdf)?.pages()?.len(), 3);
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
#[derive(Debug)]
pub struct DocumentAssembly {
    options: AssemblyOptions,
    metadata: Option<Metadata>,
    objects: BTreeMap<ObjectId, IndirectBody>,
    next: u32,
    /// Resources by hash, so that none is in the file twice.
    shared: HashMap<u64, Vec<ObjectId>>,
    version: Version,
    uses_streams: bool,
    sources: usize,
    /// Whether a document was only added in part.
    is_damaged: bool,
    notes: Vec<String>,
    pages: Vec<ObjectId>,
    labels: Vec<Label>,
    has_labels: bool,
    outline: Vec<Item>,
    /// Entries of the catalog that come from the first document.
    catalog: Dictionary,
    info: Option<Dictionary>,
    /// Entries of name trees by tree and key.
    names: BTreeMap<&'static str, BTreeMap<Vec<u8>, Object>>,
    /// `AF`, `Threads` and `Requirements` of the catalog.
    lists: BTreeMap<&'static str, Vec<Object>>,
    form: Form,
    layers: Layers,
    pub(crate) structure: Structure,
    /// Output intents with the number of pages before them.
    intents: Vec<(usize, Vec<Object>)>,
    extensions: Vec<DeveloperExtension>,
}

#[derive(Debug, Default)]
struct Form {
    /// Names of the fields at the root.
    roots: BTreeSet<String>,
    fields: Vec<Object>,
    order: Vec<Object>,
    resources: Dictionary,
    /// `DA` and `Q` for all fields.
    defaults: Option<[Option<Object>; 2]>,
    needs_appearances: bool,
    has_signatures: bool,
}

#[derive(Debug, Default)]
struct Layers {
    groups: Vec<Object>,
    /// The default configuration, whose lists grow.
    default: Option<Dictionary>,
    configurations: Vec<Object>,
    sources: usize,
}

/// One document, while its pages are taken over. The changes are made in the
/// document; then all objects that can be reached get new numbers.
pub(crate) struct Part<'d, 'a> {
    pub(crate) doc: &'d Document<'a>,
    pub(crate) objects: Rewrite<'d, 'a>,
    pub(crate) all: Vec<PageInfo>,
    /// The chosen pages in their new order.
    chosen: Vec<PageInfo>,
    ids: BTreeSet<ObjectId>,
    /// Named destinations that stay, with their new names.
    names: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Fields at the root with other names.
    renamed: BTreeMap<String, String>,
    threads: Vec<Option<ObjectId>>,
    /// The parent tree of the structure, and the new one, which starts at
    /// another number.
    pub(crate) parents: Option<BTreeMap<i64, Object>>,
    pub(crate) new_parents: Vec<Object>,
    pub(crate) first_parent: i64,
    /// How many actions of lists and after dead actions were followed. Lists
    /// can name the same ones again and again.
    followed: usize,
    pub(crate) notes: Vec<String>,
}

/// Where a destination leads.
enum Place {
    /// To a page that stays. The destination, which can have a new name.
    Alive(Object),
    Dead,
}

impl Part<'_, '_> {
    /// The chosen pages are in the new file, and no others.
    pub(crate) fn is_chosen(&self, page: ObjectId) -> bool {
        self.ids.contains(&page)
    }

    fn explicit(&self, destination: &Object) -> Result<Place> {
        let object = self.objects.resolve(destination)?;
        let (dict, list) = match object {
            Object::Dictionary(dict) => {
                let list = self.objects.entry(&dict, "D")?;
                (Some(dict), list)
            }
            list => (None, list),
        };
        let Object::Array(mut items) = list else { return Ok(Place::Dead) };
        // Some programs write the number of the page, as for other files.
        if let Some(Object::Integer(number)) = items.first() {
            let page = usize::try_from(*number).ok().and_then(|i| self.all.get(i));
            match page {
                Some(page) => items[0] = page.id.into(),
                None => return Ok(Place::Dead),
            }
        }
        let is_alive = items.first().and_then(Object::as_reference).is_some_and(|page| self.is_chosen(page));
        Ok(match (is_alive, dict) {
            (false, _) => Place::Dead,
            (true, None) => Place::Alive(Object::Array(items)),
            (true, Some(dict)) => Place::Alive(dict.with("D", Object::Array(items)).into()),
        })
    }

    fn place(&self, destination: &Object) -> Result<Place> {
        let resolved = self.objects.resolve(destination)?;
        let name = match &resolved {
            Object::String(s) => s.as_bytes(),
            Object::Name(n) => n.as_bytes(),
            _ => return self.explicit(&resolved),
        };
        Ok(match self.names.get(name) {
            Some(new) => Place::Alive(PdfString::literal(new.clone()).into()),
            None => Place::Dead,
        })
    }

    /// Whether an action cannot do anything in the new file.
    fn is_dead(&self, action: &Dictionary) -> Result<bool> {
        let is_gone = |o: Option<ObjectId>| o.is_some_and(|id| self.objects.deleted.contains(&id));
        Ok(match action.get_name("S").map(Name::as_bytes) {
            Some(b"GoTo") => match action.get("D") {
                Some(destination) => matches!(self.place(destination)?, Place::Dead),
                None => false,
            },
            Some(b"Thread") if !action.contains_key("F") => {
                match self.doc.file().resolve(action.get("D").unwrap_or(&Object::Null))? {
                    Object::Integer(i) => self.thread(i).is_none(),
                    _ => is_gone(action.get_reference("D")),
                }
            }
            Some(b"Hide") => {
                let target = action.get("T").cloned().unwrap_or(Object::Null);
                let targets = match self.doc.file().resolve(&target)? {
                    Object::Array(items) => items,
                    _ => vec![target],
                };
                !targets.is_empty() && targets.iter().all(|o| is_gone(o.as_reference()))
            }
            // The new file has no document parts.
            Some(b"GoToDp") => true,
            Some(b"Rendition") => is_gone(action.get_reference("AN")),
            Some(b"GoTo3DView" | b"RichMediaExecute") => is_gone(action.get_reference("TA")),
            _ => false,
        })
    }

    /// The thread of the new file instead of its number in the old one.
    fn thread(&self, number: i64) -> Option<ObjectId> {
        *self.threads.get(usize::try_from(number).ok()?)?
    }

    fn follow(&mut self, actions: usize) -> Result<()> {
        self.followed += actions;
        if self.followed > MAX_ITEMS {
            return Err(Error::new(ErrorKind::LimitExceeded, "there are too many lists of actions"));
        }
        Ok(())
    }

    /// What is left of an action or a list of actions: without those that are
    /// dead, but with those that follow them (12.6.1). They are read from the
    /// file, because they can be changed already.
    fn actions(&mut self, value: &Object, depth: usize) -> Result<Vec<Object>> {
        if depth > MAX_DEPTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "actions are nested too deeply"));
        }
        Ok(match self.doc.file().resolve(value)? {
            Object::Array(items) => {
                self.follow(items.len())?;
                let mut out = Vec::new();
                for item in &items {
                    out.extend(self.actions(item, depth + 1)?);
                }
                out
            }
            Object::Dictionary(action) if self.is_dead(&action)? => {
                self.follow(1)?;
                match action.get("Next") {
                    Some(next) => self.actions(next, depth + 1)?,
                    None => Vec::new(),
                }
            }
            Object::Dictionary(action) if value.as_reference().is_none() => {
                vec![self.adjusted_entries(action, depth + 1)?.into()]
            }
            Object::Null => Vec::new(),
            _ => vec![value.clone()],
        })
    }

    /// One action that does what is left of the given one.
    fn action(&mut self, value: &Object, depth: usize) -> Result<Option<Object>> {
        let mut left = self.actions(value, depth)?;
        if left.len() < 2 {
            return Ok(left.pop());
        }
        let rest = left.split_off(1);
        let mut first = match left.remove(0) {
            Object::Reference(id) => self.adjusted_entries(self.doc.file().get_dictionary(id)?, depth + 1)?,
            Object::Dictionary(dict) => dict,
            _ => return Ok(None),
        };
        let mut next = match first.remove(b"Next") {
            Some(Object::Array(items)) => items,
            next => next.into_iter().collect(),
        };
        next.extend(rest);
        Ok(Some(first.with("Next", Object::Array(next)).into()))
    }

    /// Changes what refers to pages, names and the structure.
    fn adjusted(&mut self, object: Object, depth: usize) -> Result<Object> {
        if depth > MAX_DEPTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "an object is nested too deeply"));
        }
        Ok(match object {
            Object::Dictionary(dict) => self.adjusted_entries(dict, depth)?.into(),
            Object::Array(items) => {
                Object::Array(items.into_iter().map(|o| self.adjusted(o, depth + 1)).collect::<Result<_>>()?)
            }
            other => other,
        })
    }

    fn adjusted_entries(&mut self, dict: Dictionary, depth: usize) -> Result<Dictionary> {
        // Structure elements have S, too.
        let kind = dict.get_name("S").filter(|_| !dict.contains_key("P"));
        let kind = kind.map(|s| s.as_bytes().to_vec()).unwrap_or_default();
        let mut out = Dictionary::new();
        for (key, value) in dict.iter() {
            let value = match (kind.as_slice(), key.as_bytes()) {
                (b"GoTo", b"D") => match self.place(value)? {
                    Place::Alive(place) => place,
                    Place::Dead => continue,
                },
                (b"GoTo", b"SD") => {
                    // The structure element can be missing. `D` stays.
                    let place = self.doc.file().resolve(value)?;
                    let element = place.as_array().and_then(|a| a.first()).and_then(Object::as_reference);
                    if self.parents.is_none() || element.is_none_or(|id| self.objects.deleted.contains(&id)) {
                        continue;
                    }
                    value.clone()
                }
                (b"Thread", b"D") if !dict.contains_key("F") => match self.doc.file().resolve(value)? {
                    Object::Integer(i) => match self.thread(i) {
                        Some(thread) => thread.into(),
                        None => continue,
                    },
                    _ => value.clone(),
                },
                (b"SubmitForm" | b"ResetForm", b"Fields") | (b"Hide", b"T") => self.field_names(value)?,
                (_, b"A") => match self.single(value, depth)? {
                    Some(value) => value,
                    None => continue,
                },
                (kind, b"Next") if !kind.is_empty() => {
                    let mut left = self.actions(value, depth + 1)?;
                    match left.len() {
                        0 => continue,
                        1 => left.remove(0),
                        _ => Object::Array(left),
                    }
                }
                (_, b"AA") => match self.doc.file().resolve(value)? {
                    Object::Dictionary(events) => {
                        let mut left = Dictionary::new();
                        for (event, action) in events.iter() {
                            if let Some(action) = self.action(action, depth + 1)? {
                                left.insert(event.clone(), action);
                            }
                        }
                        if left.is_empty() {
                            continue;
                        }
                        left.into()
                    }
                    _ => value.clone(),
                },
                (_, b"StructParents") => match self.parent(value, true)? {
                    Some(number) => number,
                    None => continue,
                },
                (_, b"StructParent") => match self.parent(value, false)? {
                    Some(number) => number,
                    None => continue,
                },
                _ => self.adjusted(value.clone(), depth + 1)?,
            };
            out.insert(key.clone(), value);
        }
        Ok(out)
    }

    /// `A` of an annotation or outline item. In structure elements, it has
    /// attributes, in resources anything.
    fn single(&mut self, value: &Object, depth: usize) -> Result<Option<Object>> {
        match self.doc.file().resolve(value)? {
            Object::Dictionary(dict) if dict.contains_key("S") => self.action(value, depth + 1),
            _ => self.adjusted(value.clone(), depth + 1).map(Some),
        }
    }

    /// Names of fields, which can have changed at the root.
    fn field_names(&self, value: &Object) -> Result<Object> {
        Ok(match self.objects.resolve(value)? {
            Object::String(name) => {
                let name = decode_text_string(name.as_bytes())?.text;
                let (root, rest) =
                    name.split_once('.').map_or((name.as_str(), None), |(root, rest)| (root, Some(rest)));
                let root = self.renamed.get(root).map_or(root, String::as_str);
                encode_text_string(&rest.map_or_else(|| root.to_owned(), |rest| format!("{root}.{rest}"))).into()
            }
            Object::Array(items) => {
                let one = |item: &Object| match item {
                    Object::Array(_) => Ok(item.clone()),
                    _ => self.field_names(item),
                };
                let items =
                    items.iter().filter(|o| !o.as_reference().is_some_and(|id| self.objects.deleted.contains(&id)));
                Object::Array(items.map(one).collect::<Result<_>>()?)
            }
            _ => value.clone(),
        })
    }

    /// A new key of the parent tree (14.7.5.4). `None` if there is nothing.
    fn parent(&mut self, key: &Object, is_list: bool) -> Result<Option<Object>> {
        let key = self.objects.resolve(key)?.as_integer();
        let Some(entry) = self.parents.as_ref().and_then(|parents| parents.get(&key?)).cloned() else {
            return Ok(None);
        };
        let is_gone = |o: &Object| o.as_reference().is_none_or(|id| self.objects.deleted.contains(&id));
        let entry = if is_list {
            let Object::Array(items) = self.objects.resolve(&entry)? else { return Ok(None) };
            if items.iter().all(is_gone) {
                return Ok(None);
            }
            Object::Array(items)
        } else {
            if is_gone(&entry) {
                return Ok(None);
            }
            entry
        };
        let number = self.first_parent + i64::try_from(self.new_parents.len()).unwrap_or(0);
        self.new_parents.push(entry);
        Ok(Some(number.into()))
    }

    pub(crate) fn list(&self, dict: &Dictionary, key: &str) -> Result<Vec<Object>> {
        Ok(match self.objects.entry(dict, key)? {
            Object::Array(items) => items,
            _ => Vec::new(),
        })
    }

    /// The entries of a name tree; nothing if it cannot be read.
    fn tree(&mut self, tree: NameTree) -> Vec<(Vec<u8>, Object)> {
        self.doc.name_tree(tree).unwrap_or_else(|error| {
            self.notes.push(format!("the names {} cannot be read and are missing: {}", tree.key(), error.message));
            Vec::new()
        })
    }
}

/// A name that is not in use, like the old one.
pub(crate) fn unused(name: &[u8], is_used: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    if !is_used(name) {
        return name.to_vec();
    }
    let is_wide = name.starts_with(&[0xFE, 0xFF]);
    let numbered = |number: u32| {
        let mut new = name.to_vec();
        for byte in format!("_{number}").bytes() {
            new.extend(is_wide.then_some(0));
            new.push(byte);
        }
        new
    };
    (2..).map(numbered).find(|new| !is_used(new)).unwrap_or_default()
}

impl Default for DocumentAssembly {
    fn default() -> Self {
        Self::with_options(AssemblyOptions::new())
    }
}

impl Document<'_> {
    /// A new document with these pages of this one in this order, counted from
    /// 0, for splitting and reordering. [`DocumentAssembly`] has more options.
    pub fn with_pages(&self, pages: impl IntoIterator<Item = usize>) -> Result<Assembled> {
        let mut assembly = DocumentAssembly::new();
        assembly.append(self, &PageSelection::pages(pages))?;
        assembly.finish()
    }
}

impl DocumentAssembly {
    /// Without any pages yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Without any pages yet.
    #[must_use]
    pub fn with_options(options: AssemblyOptions) -> Self {
        Self {
            options,
            metadata: None,
            objects: BTreeMap::new(),
            next: 1,
            shared: HashMap::new(),
            version: Version { major: 1, minor: 4 },
            uses_streams: false,
            sources: 0,
            is_damaged: false,
            notes: Vec::new(),
            pages: Vec::new(),
            labels: Vec::new(),
            has_labels: false,
            outline: Vec::new(),
            catalog: Dictionary::new(),
            info: None,
            names: BTreeMap::new(),
            lists: BTreeMap::new(),
            form: Form::default(),
            layers: Layers::default(),
            structure: Structure::default(),
            intents: Vec::new(),
            extensions: Vec::new(),
        }
    }

    /// The title and other metadata of the new document. Without them, it has
    /// those of the first document.
    pub fn set_metadata(&mut self, metadata: Metadata) -> &mut Self {
        self.metadata = Some(metadata);
        self
    }

    /// Adds pages of a document after those that are there already.
    ///
    /// Everything that belongs to the pages comes with them: resources,
    /// annotations, form fields, layers, articles, and their part of the
    /// outline, the named destinations, the page labels and the logical
    /// structure. Links to pages that are not chosen are removed. Names that
    /// are in use already get a number. What concerns a document as a whole,
    /// such as the title and the way it opens, comes from the first one.
    ///
    /// The new document claims no standard such as PDF/A, also if the others
    /// do: use [`Document::check_pdfa`] and similar functions. Fails if the
    /// document is signed or encrypted and the options do not permit that, and
    /// if its encryption does not permit to take pages out of it. After an error
    /// because of damaged data, the assembly cannot be used any more.
    pub fn append(&mut self, doc: &Document<'_>, selection: &PageSelection) -> Result<()> {
        self.permit(doc)?;
        let all = doc.pages()?;
        let indices = selection.pages.clone().unwrap_or_else(|| (0..all.len()).collect());
        let mut seen = BTreeSet::new();
        let mut chosen = Vec::with_capacity(indices.len());
        for &index in &indices {
            let page =
                all.get(index).ok_or_else(|| err(format!("there is no page {index}, only {} pages", all.len())))?;
            if !seen.insert(index) {
                return Err(err(format!("page {index} is chosen twice; append the document again for a copy")));
            }
            chosen.push(page.clone());
        }
        if chosen.is_empty() {
            return Err(err("no pages are chosen"));
        }
        self.require_sound()?;
        let is_complete = chosen.len() == all.len();
        self.sources += 1;
        self.is_damaged = true;
        let mut part = Part {
            doc,
            objects: Rewrite::new(doc.file()),
            all,
            ids: chosen.iter().map(|page| page.id).collect(),
            chosen,
            names: BTreeMap::new(),
            renamed: BTreeMap::new(),
            threads: Vec::new(),
            parents: None,
            new_parents: Vec::new(),
            followed: 0,
            first_parent: self.structure.next_parent(),
            notes: Vec::new(),
        };
        let holder = self.prepare(&mut part, &indices, selection, is_complete)?;
        let mapped = self.adopt(&mut part, holder)?;
        self.merge(&mut part, mapped)?;
        self.is_damaged = false;
        let number = self.sources;
        self.notes.extend(part.notes.into_iter().map(|note| format!("document {number}: {note}")));
        Ok(())
    }

    fn require_sound(&self) -> Result<()> {
        if self.is_damaged { Err(err("an earlier document could not be added completely")) } else { Ok(()) }
    }

    fn permit(&self, doc: &Document<'_>) -> Result<()> {
        if let Some(encryption) = doc.file().encryption() {
            let permissions = &encryption.permissions;
            if encryption.access == Access::Locked {
                return Err(Error::new(
                    ErrorKind::InvalidPassword,
                    "the attached files are encrypted; open the file with the password",
                ));
            }
            if encryption.access != Access::Owner && !permissions.modify && !permissions.assemble {
                return Err(Error::new(
                    ErrorKind::InvalidPassword,
                    "the file does not permit to assemble its pages; open it with the owner password (Table 22)",
                ));
            }
            if self.options.encryption.is_none() && !self.options.decrypt {
                return Err(Error::new(
                    ErrorKind::InvalidEncryption,
                    "a document is encrypted; choose an encryption for the new file, or permit to decrypt it",
                ));
            }
        }
        if doc.catalog().get("NeedsRendering") == Some(&Object::Boolean(true)) {
            return Err(Error::unsupported("Annex K", "pages of forms that XFA generates"));
        }
        if matches!(doc.encrypted_payload(), Ok(Some(_))) {
            return Err(err("the document only contains an encrypted one; append that one (7.6.7)"));
        }
        let is_signed =
            !doc.signatures()?.is_empty() || doc.catalog().contains_key("Perms") || doc.catalog().contains_key("DSS");
        if is_signed && !self.options.remove_signatures {
            return Err(err("a document is signed; its pages are only available without the signatures (12.8)"));
        }
        Ok(())
    }

    /// Removes from the document what does not belong to the pages, and
    /// collects the rest in a dictionary.
    fn prepare(
        &mut self,
        part: &mut Part<'_, '_>,
        indices: &[usize],
        selection: &PageSelection,
        is_complete: bool,
    ) -> Result<ObjectId> {
        let mut catalog = part.doc.catalog().clone();
        let mut holder = Dictionary::new();
        part.objects.deleted.insert(part.doc.catalog_id());
        for page in &part.all {
            if !part.is_chosen(page.id) {
                part.objects.deleted.insert(page.id);
            }
            part.objects.deleted.extend(page.dict.get_reference("Parent"));
        }
        self.destinations(part, &mut holder)?;
        threads(part, &catalog, &mut holder)?;
        let annotations = annotations(part)?;
        self.fields(part, &mut catalog, &mut holder)?;
        self.structure.prepare(part, &catalog, &mut holder, self.sources == 1)?;
        pages(part, annotations, &mut holder)?;

        let mut outline = match outline(part, &catalog, is_complete) {
            Ok(outline) => outline,
            Err(error) => {
                part.notes.push(format!("the outline cannot be read and is missing: {}", error.message));
                Vec::new()
            }
        };
        if let Some(title) = &selection.title {
            let first = Object::Array(vec![part.chosen[0].id.into(), Object::name("Fit")]);
            let dict = Dictionary::new().with("Title", encode_text_string(title)).with("Dest", first);
            outline = vec![Item { dict, kids: outline, is_open: false }];
        }
        holder.set("Outlines", Object::Array(outline.into_iter().map(packed).collect()));
        self.labels(part, indices);
        self.name_trees(part, &catalog, &mut holder, !selection.without_files)?;
        self.document_entries(part, &catalog, &mut holder, is_complete)?;
        Ok(part.objects.add(holder))
    }

    fn destinations(&mut self, part: &mut Part<'_, '_>, holder: &mut Dictionary) -> Result<()> {
        let mut all = part.tree(NameTree::Destinations);
        let old = part.objects.dictionary(part.doc.catalog(), "Dests")?;
        all.extend(old.iter().map(|(name, value)| (name.as_bytes().to_vec(), value.clone())));
        let taken = self.names.entry(NameTree::Destinations.key()).or_default();
        let mut kept: Vec<Object> = Vec::new();
        let mut used: BTreeSet<Vec<u8>> = taken.keys().cloned().collect();
        let mut renamed = 0;
        for (name, destination) in all {
            let Place::Alive(place) = part.explicit(&destination)? else { continue };
            if part.names.contains_key(&name) {
                continue;
            }
            let new = unused(&name, |n| used.contains(n));
            renamed += usize::from(new != name);
            used.insert(new.clone());
            kept.extend([PdfString::literal(new.clone()).into(), place]);
            part.names.insert(name, new);
        }
        if renamed > 0 {
            part.notes.push(format!("{renamed} named destinations have a new name"));
        }
        holder.set("Dests", Object::Array(kept));
        Ok(())
    }

    /// Form fields stay if they have a widget on a chosen page, and fields
    /// without any widget.
    fn fields(&mut self, part: &mut Part<'_, '_>, catalog: &mut Dictionary, holder: &mut Dictionary) -> Result<()> {
        let all = fields(part.doc.file(), catalog)?;
        if self.options.remove_signatures {
            remove_signatures(&mut part.objects, catalog, &all)?;
        }
        let Some(original) = form(part.doc.file(), catalog)? else { return Ok(()) };
        if original.contains_key("XFA") {
            part.notes.push("the description of the form with XFA is missing (Annex K)".into());
        }
        // Children stand after their parents.
        for field in all.iter().rev() {
            let Some(IndirectBody::Object(Object::Dictionary(mut dict))) = part.objects.get(field.id)? else {
                continue;
            };
            let Object::Array(mut kids) = part.objects.entry(&dict, "Kids")? else { continue };
            let before = kids.len();
            kids.retain(|o| o.as_reference().is_some_and(|id| !part.objects.deleted.contains(&id)));
            if kids.len() == before {
                continue;
            }
            if kids.is_empty() {
                part.objects.deleted.insert(field.id);
                continue;
            }
            for id in field.widgets.iter().filter(|id| part.objects.deleted.contains(id)) {
                // A button that was selected there has no value now.
                let widget = part.doc.file().get_dictionary(*id)?;
                if let (Some(state), Some(value)) = (widget.get_name("AS"), dict.get_name("V"))
                    && state == value
                {
                    dict.set("V", Object::name("Off"));
                }
            }
            dict.set("Kids", Object::Array(kids));
            part.objects.set(field.id, dict);
        }
        let kept = |part: &Part<'_, '_>, key| -> Result<Vec<Object>> {
            let items = part.list(&original, key)?.into_iter();
            let is_there = |o: &Object| o.as_reference().is_some_and(|id| !part.objects.deleted.contains(&id));
            Ok(items.filter(is_there).collect())
        };
        let roots = kept(part, "Fields")?;
        let defaults = ["DA", "Q"].map(|key| part.objects.entry(&original, key).ok().filter(|o| *o != Object::Null));
        let common = self.form.defaults.get_or_insert_with(|| defaults.clone()).clone();
        for id in roots.iter().filter_map(Object::as_reference) {
            let Some(IndirectBody::Object(Object::Dictionary(mut dict))) = part.objects.get(id)? else { continue };
            for ((key, own), common) in ["DA", "Q"].into_iter().zip(&defaults).zip(&common) {
                if own != common && !dict.contains_key(key) {
                    let fallback = if key == "Q" { Some(Object::from(0)) } else { None };
                    if let Some(value) = own.clone().or(fallback) {
                        dict.set(key, value);
                    }
                }
            }
            if let Object::String(name) = part.objects.entry(&dict, "T")? {
                let name = decode_text_string(name.as_bytes())?.text;
                let mut new = name.clone();
                let mut number = 2;
                while self.form.roots.contains(&new) {
                    new = format!("{name}_{number}");
                    number += 1;
                }
                self.form.roots.insert(new.clone());
                if new != name {
                    part.notes.push(format!("the form field {name} has the name {new} now"));
                    dict.set("T", encode_text_string(&new));
                    part.renamed.insert(name, new);
                }
            }
            part.objects.set(id, dict);
        }
        let is_there = |id: ObjectId| !part.objects.deleted.contains(&id);
        self.form.has_signatures |= all.iter().any(|f| f.is_signature() && is_there(f.id));
        if !roots.is_empty() {
            let needs = part.objects.entry(&original, "NeedAppearances")? == Object::Boolean(true);
            self.form.needs_appearances |= needs;
        }
        // Whose `DA` can name a font of the form.
        let with_text: Vec<Object> = all
            .iter()
            .flat_map(|f| f.widgets.iter().copied().chain([f.id]))
            .filter(|id| is_there(*id))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(Object::from)
            .collect();
        holder.set("CO", Object::Array(kept(part, "CO")?));
        if !roots.is_empty() {
            let mut resources = part.objects.dictionary(&original, "DR")?;
            for (_, category) in resources.iter_mut() {
                *category = part.objects.resolve(category)?;
            }
            holder.set("DR", resources);
        }
        holder.set("Fields", Object::Array(roots));
        holder.set("FieldsWithText", Object::Array(with_text));
        Ok(())
    }

    fn labels(&mut self, part: &mut Part<'_, '_>, indices: &[usize]) {
        let ranges = match part.doc.catalog().get("PageLabels") {
            None => None,
            Some(tree) => match label_ranges(part.doc, tree) {
                Ok(ranges) => Some(ranges),
                Err(error) => {
                    part.notes.push(format!("the page labels cannot be read and are missing: {}", error.message));
                    None
                }
            },
        };
        self.has_labels |= ranges.is_some();
        for &index in indices {
            let number = |from: usize| u32::try_from(index - from).unwrap_or(u32::MAX);
            let label = match &ranges {
                // Programs show the number of the page.
                None => Label { style: Some(LabelStyle::Decimal), prefix: None, number: number(0).saturating_add(1) },
                Some(ranges) => match ranges.iter().rev().find(|(start, _)| *start <= index) {
                    Some((start, label)) => Label {
                        style: label.style,
                        prefix: label.prefix.clone(),
                        number: label.start.saturating_add(number(*start)),
                    },
                    None => Label { style: None, prefix: None, number: 1 },
                },
            };
            self.labels.push(label);
        }
    }

    fn name_trees(
        &mut self,
        part: &mut Part<'_, '_>,
        catalog: &Dictionary,
        holder: &mut Dictionary,
        with_files: bool,
    ) -> Result<()> {
        use NameTree::{Appearances, EmbeddedFiles, Pages, Renditions, Scripts, Templates};
        for tree in [Appearances, Scripts, EmbeddedFiles, Renditions, Pages] {
            if tree == EmbeddedFiles && !with_files {
                continue;
            }
            let mut kept: Vec<Object> = Vec::new();
            let mut used: BTreeSet<Vec<u8>> = self.names.entry(tree.key()).or_default().keys().cloned().collect();
            for (name, value) in part.tree(tree) {
                if value.as_reference().is_some_and(|id| part.objects.deleted.contains(&id)) {
                    continue;
                }
                let new = unused(&name, |n| used.contains(n));
                if new != name {
                    let shown = |name: &[u8]| decode_text_string(name).map(|t| t.text).unwrap_or_default();
                    part.notes.push(format!("{} {} has the name {} now", tree.key(), shown(&name), shown(&new)));
                }
                used.insert(new.clone());
                kept.extend([PdfString::literal(new).into(), value]);
            }
            holder.set(tree.key(), Object::Array(kept));
        }
        if !part.tree(Templates).is_empty() {
            part.notes.push("the templates for pages are missing (12.7.7)".into());
        }
        let mut lists = vec!["Requirements"];
        if with_files {
            lists.push("AF");
        }
        for key in lists {
            let mut items: Vec<Object> = Vec::new();
            for item in part.list(catalog, key)? {
                // Some programs name a file twice.
                if !items.contains(&item) {
                    items.push(item);
                }
            }
            holder.set(if key == "AF" { "Files" } else { key }, Object::Array(items));
        }
        Ok(())
    }

    /// What concerns the document as a whole.
    fn document_entries(
        &mut self,
        part: &mut Part<'_, '_>,
        catalog: &Dictionary,
        holder: &mut Dictionary,
        is_complete: bool,
    ) -> Result<()> {
        let doc = part.doc;
        self.version = self.version.max(doc.version());
        self.uses_streams |= doc.file().sections().iter().any(|s| matches!(s.kind, SectionKind::Stream(_)));
        for extension in
            DeveloperExtension::read(&part.objects.entry(catalog, "Extensions")?, &|o| part.objects.resolve(o))
                .unwrap_or_default()
        {
            if !self.extensions.contains(&extension) {
                self.extensions.push(extension);
            }
        }
        for (key, what) in [
            ("Collection", "the description of the document as a collection (12.3.5)"),
            ("DPartRoot", "the document parts (14.12)"),
            ("SpiderInfo", "the information about captured web pages (14.10)"),
            ("Legal", "the legal attestation (12.8.7)"),
        ] {
            if catalog.contains_key(key) {
                part.notes.push(format!("missing in the new document: {what}"));
            }
        }
        holder.set("OutputIntents", Object::Array(part.list(catalog, "OutputIntents")?));
        let base = part.objects.dictionary(catalog, "URI")?.get("Base").cloned();
        if self.sources > 1 {
            let first = self.catalog.get("URI").and_then(Object::as_dictionary).and_then(|uri| uri.get("Base"));
            if first != base.as_ref() {
                part.notes.push("links without a full address can lead to other places (12.6.4.8)".into());
            }
            return Ok(());
        }
        let mut first = Dictionary::new();
        for key in ["PageMode", "PageLayout", "Lang", "URI"] {
            match part.objects.entry(catalog, key)? {
                Object::Null => {}
                value => first.set(key, value),
            }
        }
        if let Object::Dictionary(mut preferences) = part.objects.entry(catalog, "ViewerPreferences")? {
            if !is_complete {
                // It has numbers of pages.
                preferences.remove(b"PrintPageRange");
            }
            first.set("ViewerPreferences", preferences);
        }
        if let Some(open) = catalog.get("OpenAction") {
            let action = match part.doc.file().resolve(open)? {
                Object::Array(items) => match part.place(&Object::Array(items))? {
                    Place::Alive(place) => Some(place),
                    Place::Dead => None,
                },
                _ => part.action(open, 0)?,
            };
            if let Some(action) = action {
                first.set("OpenAction", action);
            }
        }
        let events =
            part.adjusted_entries(Dictionary::new().with("AA", catalog.get("AA").cloned().unwrap_or(Object::Null)), 0)?;
        if let Some(events @ Object::Dictionary(_)) = events.get("AA") {
            first.set("AA", events.clone());
        }
        holder.set("Catalog", first);
        self.document_metadata(part, catalog, holder)
    }

    /// The metadata of the first document without claims that nobody has
    /// checked for the new one.
    fn document_metadata(
        &mut self,
        part: &mut Part<'_, '_>,
        catalog: &Dictionary,
        holder: &mut Dictionary,
    ) -> Result<()> {
        if let Some(stream) = catalog.get("Metadata") {
            let xml = part.doc.metadata_xml();
            let known = xml.as_ref().ok().and_then(|xml| xml.as_deref());
            let claims = |xml: &str| CLAIMS.iter().any(|namespace| xml.contains(namespace));
            match known.map(|xml| (claims(xml), Xmp::parse(xml))) {
                Some((false, Ok(_))) => holder.set("Metadata", stream.clone()),
                Some((true, Ok(mut xmp))) => {
                    xmp.properties.retain(|p| !CLAIMS.contains(&p.namespace()));
                    let dict = crate::metadata_reader::stream_entries();
                    let stream = part.objects.add(Stream::new(dict, xmp.to_xml().into_bytes()));
                    holder.set("Metadata", stream);
                    part.notes.push("the metadata do not claim a standard such as PDF/A any more".into());
                }
                _ => part.notes.push("the metadata cannot be read and are missing (14.3.2)".into()),
            }
        }
        if let Some(Object::Dictionary(info)) =
            part.doc.file().trailer().get("Info").map(|o| part.objects.resolve(o)).transpose()?
        {
            let mut kept = Dictionary::new();
            for (key, value) in info.iter().filter(|(key, _)| !key.as_bytes().starts_with(b"GTS_PDF")) {
                kept.insert(key.clone(), part.objects.resolve(value)?);
            }
            holder.set("Info", kept);
        }
        Ok(())
    }

    /// Gives all objects that can be reached numbers of the new file and
    /// returns the collected entries with them.
    fn adopt(&mut self, part: &mut Part<'_, '_>, holder: ObjectId) -> Result<Dictionary> {
        // Pages that are in no page tree, such as templates, and other trees.
        let reach = loop {
            let reach = part.objects.reachable_ids(&[("", holder)])?;
            let mut strays = Vec::new();
            for id in &reach {
                let body = part.objects.get(*id)?;
                let dict = body.as_ref().and_then(IndirectBody::dictionary);
                let is_outside =
                    |d: &Dictionary| ["Page", "Pages", "Template", "Catalog"].iter().any(|t| d.has_type(t));
                if dict.is_some_and(is_outside) && !part.is_chosen(*id) {
                    strays.push(*id);
                }
            }
            if strays.is_empty() {
                break reach;
            }
            part.objects.deleted.extend(strays);
        };
        for id in reach.iter().filter(|id| **id != holder) {
            match part.objects.get(*id)? {
                Some(IndirectBody::Stream(mut stream)) => {
                    let dict = std::mem::take(&mut stream.dict);
                    stream.dict = part.adjusted_entries(dict, 0)?;
                    part.objects.set(*id, stream);
                }
                Some(IndirectBody::Object(object @ (Object::Dictionary(_) | Object::Array(_)))) => {
                    let object = part.adjusted(object, 0)?;
                    part.objects.set(*id, object);
                }
                _ => {}
            }
        }
        let mut holding = part.objects.get(holder)?.and_then(|b| b.dictionary().cloned()).unwrap_or_default();
        holding.set("Parents", Object::Array(std::mem::take(&mut part.new_parents)));
        let mut groups = Vec::new();
        for id in &reach {
            let body = part.objects.get(*id)?;
            if body.as_ref().and_then(IndirectBody::dictionary).is_some_and(|d| d.has_type("OCG")) {
                groups.push(*id);
            }
        }
        self.layer_configuration(part, &groups, &mut holding)?;
        part.objects.set(holder, holding.clone());

        // After the changes, less can be reached, or a layer more.
        let reach: Vec<ObjectId> =
            part.objects.reachable_ids(&[("", holder)])?.into_iter().filter(|id| *id != holder).collect();
        let mut numbers: BTreeMap<ObjectId, ObjectId> = BTreeMap::new();
        let next = &mut self.next;
        numbers.extend(self.structure.numbers(&mut || take_number(next)));
        let mut resources = Vec::new();
        references(holding.get("DR").unwrap_or(&Object::Null), &mut resources);
        self.share(part, &reach, resources, &mut numbers)?;
        for id in &reach {
            if !numbers.contains_key(id) {
                let new = self.reserve();
                numbers.insert(*id, new);
            }
        }
        for id in &reach {
            let new = numbers[id];
            if !self.objects.contains_key(&new)
                && let Some(body) = part.objects.get(*id)?
            {
                self.objects.insert(new, with_numbers(&body, &numbers));
            }
        }
        Ok(renumbered_entries(&holding, &numbers))
    }

    fn reserve(&mut self) -> ObjectId {
        take_number(&mut self.next)
    }

    fn add(&mut self, body: impl Into<IndirectBody>) -> ObjectId {
        let id = self.reserve();
        self.objects.insert(id, body.into());
        id
    }

    /// Finds resources that are in the new file already: fonts, images and
    /// others on which nothing depends but how they look.
    fn share(
        &mut self,
        part: &Part<'_, '_>,
        reach: &[ObjectId],
        mut roots: Vec<ObjectId>,
        numbers: &mut BTreeMap<ObjectId, ObjectId>,
    ) -> Result<()> {
        for id in reach {
            let Some(body) = part.objects.get(*id)? else { continue };
            if let Some(resources) = body.dictionary().and_then(|d| d.get("Resources")) {
                references(resources, &mut roots);
            }
        }
        // Whether an object can be shared; `None` while its parts are examined.
        let mut known: BTreeMap<ObjectId, Option<bool>> = BTreeMap::new();
        let mut stack: Vec<(ObjectId, bool)> = roots.into_iter().map(|id| (id, false)).collect();
        while let Some((id, is_finished)) = stack.pop() {
            if !is_finished && known.contains_key(&id) {
                continue;
            }
            let Some(body) = part.objects.get(id)? else {
                known.insert(id, Some(false));
                continue;
            };
            let mut inner = Vec::new();
            match &body {
                IndirectBody::Object(object) => references(object, &mut inner),
                IndirectBody::Stream(stream) => stream.dict.iter().for_each(|(_, o)| references(o, &mut inner)),
            }
            if !is_finished {
                if body.dictionary().is_some_and(has_identity) {
                    known.insert(id, Some(false));
                    continue;
                }
                known.insert(id, None);
                stack.push((id, true));
                stack.extend(inner.into_iter().filter(|id| !known.contains_key(id)).map(|id| (id, false)));
                continue;
            }
            // Objects that refer to each other in a circle stay apart.
            let can_share = inner.iter().all(|id| known.get(id) == Some(&Some(true)));
            known.insert(id, Some(can_share));
            if !can_share {
                continue;
            }
            let body = with_numbers(&body, numbers);
            let hash = hash_of(&body)?;
            let same = self.shared.get(&hash).into_iter().flatten().find(|id| self.objects.get(id) == Some(&body));
            let new = match same.copied() {
                Some(same) => same,
                None => {
                    let new = self.add(body);
                    self.shared.entry(hash).or_default().push(new);
                    new
                }
            };
            numbers.insert(id, new);
        }
        Ok(())
    }

    /// The layers with content on the pages, and their part of the default
    /// configuration (8.11.4).
    fn layer_configuration(
        &mut self,
        part: &mut Part<'_, '_>,
        groups: &[ObjectId],
        holding: &mut Dictionary,
    ) -> Result<()> {
        if groups.is_empty() {
            return Ok(());
        }
        let layers = match part.doc.layers() {
            Ok(Some(layers)) => layers,
            Ok(None) => return Ok(()),
            Err(error) => {
                part.notes.push(format!("the properties of layers cannot be read and are missing: {}", error.message));
                return Ok(());
            }
        };
        let groups: Vec<ObjectId> = layers.groups().iter().map(|g| g.id).filter(|id| groups.contains(id)).collect();
        if groups.is_empty() {
            return Ok(());
        }
        let properties = part.objects.dictionary(part.doc.catalog(), "OCProperties")?;
        let mut default = part.objects.dictionary(&properties, "D")?;
        let hidden = groups.iter().filter(|id| !layers.is_on(**id)).map(|id| (*id).into()).collect();
        default.remove(b"BaseState");
        default.remove(b"ON");
        default.set("OFF", Object::Array(hidden));
        self.layers.sources += 1;
        self.only_layers(part, &groups, &mut default)?;
        let mut configurations = Vec::new();
        for configuration in part.list(&properties, "Configs")? {
            if let Object::Dictionary(mut configuration) = part.objects.resolve(&configuration)? {
                self.only_layers(part, &groups, &mut configuration)?;
                configurations.push(configuration.into());
            }
        }
        holding.set("OCGs", Object::Array(groups.into_iter().map(Object::from).collect()));
        holding.set("Layers", default);
        holding.set("Configs", Object::Array(configurations));
        Ok(())
    }

    /// Removes all other layers from the lists of a configuration.
    fn only_layers(&self, part: &Part<'_, '_>, groups: &[ObjectId], configuration: &mut Dictionary) -> Result<()> {
        for key in ["ON", "OFF", "Locked", "Order", "RBGroups"] {
            if configuration.contains_key(key) {
                let list = part.list(configuration, key)?;
                configuration.set(key, Object::Array(only(part, groups, &list, 0, &mut 0)?));
            }
        }
        if configuration.contains_key("AS") {
            let mut applications = Vec::new();
            for application in part.list(configuration, "AS")? {
                if let Object::Dictionary(mut application) = part.objects.resolve(&application)? {
                    let list = only(part, groups, &part.list(&application, "OCGs")?, 0, &mut 0)?;
                    if !list.is_empty() {
                        application.set("OCGs", Object::Array(list));
                        applications.push(application.into());
                    }
                }
            }
            configuration.set("AS", Object::Array(applications));
        }
        Ok(())
    }

    /// Adds the entries of a document, which have numbers of the new file.
    fn merge(&mut self, part: &mut Part<'_, '_>, mut mapped: Dictionary) -> Result<()> {
        let mut take = |key: &str| match mapped.remove(key.as_bytes()) {
            Some(Object::Array(items)) => items,
            _ => Vec::new(),
        };
        let before = self.pages.len();
        self.pages.extend(take("PageList").iter().filter_map(Object::as_reference));
        self.intents.push((before, take("OutputIntents")));
        self.outline.extend(take("Outlines").into_iter().filter_map(unpacked));
        for tree in ["Dests", "AP", "JavaScript", "EmbeddedFiles", "Renditions", "Pages"] {
            let entries = take(tree);
            let names = self.names.entry(tree).or_default();
            for [name, value] in entries.as_chunks::<2>().0 {
                if let Object::String(name) = name {
                    names.insert(name.as_bytes().to_vec(), value.clone());
                }
            }
        }
        for (key, entry) in [("Files", "AF"), ("Threads", "Threads"), ("Requirements", "Requirements")] {
            let items = take(key);
            let list = self.lists.entry(entry).or_default();
            for item in items {
                if !list.contains(&item) {
                    list.push(item);
                }
            }
        }
        self.form.fields.extend(take("Fields"));
        self.form.order.extend(take("CO"));
        let with_text = take("FieldsWithText");
        let parents = take("Parents");
        let groups = take("OCGs");
        let configurations = take("Configs");
        if let Some(Object::Dictionary(resources)) = mapped.remove(b"DR") {
            self.form_resources(&resources, &with_text)?;
        }
        if let Some(Object::Dictionary(catalog)) = mapped.remove(b"Catalog") {
            self.catalog = catalog;
            if let Some(metadata) = mapped.remove(b"Metadata") {
                self.catalog.set("Metadata", metadata);
            }
        }
        if let Some(Object::Dictionary(info)) = mapped.remove(b"Info") {
            self.info = Some(info);
        }
        if let Some(Object::Dictionary(default)) = mapped.remove(b"Layers") {
            self.layers.groups.extend(groups);
            if self.layers.sources == 1 {
                self.layers.configurations = configurations;
            } else if !configurations.is_empty() || !self.layers.configurations.is_empty() {
                self.layers.configurations.clear();
                part.notes.push("the alternative configurations of the layers are missing (8.11.4.2)".into());
            }
            self.layers.default = Some(match self.layers.default.take() {
                None => default,
                Some(first) => joined(first, default),
            });
        }
        self.structure.merge(&mut self.objects, &mut mapped, parents, part);
        Ok(())
    }

    /// Adds default resources of the form (12.7.3). Fonts with the name of
    /// another one get a new name, also where a field uses them.
    fn form_resources(&mut self, resources: &Dictionary, with_text: &[Object]) -> Result<()> {
        let mut renamed: BTreeMap<Name, Name> = BTreeMap::new();
        for (category, entries) in resources.iter() {
            let Some(entries) = entries.as_dictionary() else {
                // `ProcSet`, which nobody needs.
                continue;
            };
            let known = self.form.resources.get_bytes(category.as_bytes()).and_then(Object::as_dictionary);
            let mut known = known.cloned().unwrap_or_default();
            for (name, value) in entries.iter() {
                let is_used = |n: &[u8]| known.get_bytes(n).is_some_and(|other| other != value);
                let new = Name::new(unused(name.as_bytes(), is_used))?;
                if new != *name && *category == "Font" {
                    renamed.insert(name.clone(), new.clone());
                }
                known.insert(new, value.clone());
            }
            self.form.resources.insert(category.clone(), known);
        }
        if renamed.is_empty() {
            return Ok(());
        }
        for id in with_text.iter().filter_map(Object::as_reference) {
            let Some(IndirectBody::Object(Object::Dictionary(dict))) = self.objects.get_mut(&id) else { continue };
            let Some(Object::String(appearance)) = dict.get("DA") else { continue };
            if let Some(new) = with_fonts(appearance.as_bytes(), &renamed)? {
                dict.set("DA", PdfString::literal(new));
            }
        }
        Ok(())
    }

    /// Writes the new document.
    pub fn finish(mut self) -> Result<Assembled> {
        self.require_sound()?;
        if self.pages.is_empty() {
            return Err(err("the new document has no pages"));
        }
        let mut catalog = std::mem::take(&mut self.catalog).with("Type", Object::name("Catalog"));
        if self.options.encryption.is_some() {
            self.version = self.version.max(Version::PDF_2_0);
        }
        self.output_intents(&mut catalog);
        catalog.set("Pages", self.page_tree());
        self.page_labels(&mut catalog)?;
        if let Some(outline) = self.write_outline() {
            catalog.set("Outlines", outline);
        }

        let mut names = Dictionary::new();
        for (key, entries) in std::mem::take(&mut self.names) {
            if !entries.is_empty() {
                let entries = entries.into_iter().map(|(k, v)| (PdfString::literal(k).into(), v)).collect();
                let tree = build_tree(entries, false, &mut |node| self.add(node));
                names.set(key, self.add(tree));
            }
        }
        if !names.is_empty() {
            catalog.set("Names", names);
        }
        for (key, items) in std::mem::take(&mut self.lists) {
            if !items.is_empty() {
                catalog.set(key, Object::Array(items));
            }
        }
        let form = std::mem::take(&mut self.form);
        if !form.fields.is_empty() {
            let mut dict = Dictionary::new().with("Fields", Object::Array(form.fields));
            if !form.order.is_empty() {
                dict.set("CO", Object::Array(form.order));
            }
            if !form.resources.is_empty() {
                dict.set("DR", form.resources);
            }
            for (key, value) in ["DA", "Q"].into_iter().zip(form.defaults.unwrap_or_default()) {
                if let Some(value) = value {
                    dict.set(key, value);
                }
            }
            if form.needs_appearances {
                dict.set("NeedAppearances", Object::Boolean(true));
            }
            if form.has_signatures {
                dict.set("SigFlags", 1);
            }
            catalog.set("AcroForm", self.add(dict));
        }
        let layers = std::mem::take(&mut self.layers);
        if let Some(default) = layers.default {
            let mut dict = Dictionary::new().with("OCGs", Object::Array(layers.groups)).with("D", default);
            if !layers.configurations.is_empty() {
                dict.set("Configs", Object::Array(layers.configurations));
            }
            catalog.set("OCProperties", dict);
        }
        let mut structure = std::mem::take(&mut self.structure);
        if structure.needs_document() {
            let document = self.reserve();
            structure.unite(&mut self.objects, document);
        }
        let sources = self.sources;
        if structure.is_mixed(sources) {
            self.notes.push("only a part of the pages has tags, so that the document is no tagged PDF (14.8)".into());
        }
        structure.write(sources, &mut catalog, &mut |id, dict| {
            let id = id.unwrap_or_else(|| self.reserve());
            self.objects.insert(id, dict.into());
            id
        });
        self.declare_extensions(&mut catalog);
        if let Some(metadata) = self.metadata.take() {
            let dict = crate::metadata_reader::stream_entries();
            let stream = self.add(Stream::new(dict, metadata.to_xmp().into_bytes()));
            catalog.set("Metadata", stream);
            self.info = metadata.info_dictionary();
            if let Some(trapped) = metadata.trapped
                && self.version < Version::PDF_2_0
            {
                self.info.get_or_insert_default().set("Trapped", Object::name(trapped.name()));
            }
            if let Some(language) = metadata.lang() {
                catalog.set("Lang", language);
            }
        }
        let root = self.add(catalog);
        let info = self.info.take().filter(|info| !info.is_empty()).map(|info| self.add(info));
        self.write(root, info)
    }

    /// Before PDF 2.0, there is one extension of each developer.
    fn declare_extensions(&mut self, catalog: &mut Dictionary) {
        self.extensions.sort_by_key(|e| std::cmp::Reverse((e.base_version, e.level)));
        for extension in &self.extensions {
            if extension.declare(catalog, self.version).is_err() {
                let (prefix, level) = (&extension.prefix, extension.level);
                self.notes.push(format!("the extension {prefix} with the level {level} is not declared (7.12)"));
            }
        }
    }

    fn write(mut self, root: ObjectId, info: Option<ObjectId>) -> Result<Assembled> {
        let mut writer = FileWriter::new(self.version);
        let has_streams = self.version >= (Version { major: 1, minor: 5 });
        writer.set_xref_mode(if self.uses_streams && has_streams {
            XrefMode::ObjectStreams
        } else {
            XrefMode::Table
        })?;
        if let Some(encryption) = self.options.encryption.take() {
            writer.set_encryption(encryption)?;
        }
        // Some objects are not needed any more.
        let numbers: BTreeMap<ObjectId, ObjectId> = self.objects.keys().map(|id| (*id, writer.reserve())).collect();
        for (id, body) in std::mem::take(&mut self.objects) {
            writer.set(numbers[&id], with_numbers(&body, &numbers))?;
        }
        let trailer = TrailerInfo { root: numbers[&root], info: info.map(|id| numbers[&id]) };
        Ok(Assembled { pdf: writer.write(&trailer)?, notes: self.notes })
    }

    /// The same output intents are those of the document; different ones
    /// belong to the pages (14.11.5), which requires PDF 2.0.
    fn output_intents(&mut self, catalog: &mut Dictionary) {
        let intents = std::mem::take(&mut self.intents);
        let Some((_, first)) = intents.first() else { return };
        let simple = |list: &[Object]| -> Vec<Object> {
            let value = |o: &Object| match o.as_reference().and_then(|id| self.objects.get(&id)) {
                Some(IndirectBody::Object(object)) => object.clone(),
                _ => o.clone(),
            };
            list.iter().map(value).collect()
        };
        if intents.iter().all(|(_, other)| self.same_intents(&simple(first), &simple(other))) {
            if !first.is_empty() {
                catalog.set("OutputIntents", Object::Array(first.clone()));
            }
            return;
        }
        self.version = self.version.max(Version::PDF_2_0);
        self.notes.push("the output intents differ and belong to the pages now (14.11.5)".into());
        let ends = intents.iter().skip(1).map(|(start, _)| *start).chain([self.pages.len()]);
        for ((start, list), end) in intents.iter().zip(ends) {
            for page in self.pages.get(*start..end).unwrap_or_default() {
                if let Some(IndirectBody::Object(Object::Dictionary(dict))) = self.objects.get_mut(page)
                    && !list.is_empty()
                    && !dict.contains_key("OutputIntents")
                {
                    dict.set("OutputIntents", Object::Array(list.clone()));
                }
            }
        }
    }

    /// Profiles are compared by their content.
    fn same_intents(&self, one: &[Object], other: &[Object]) -> bool {
        let value = |o: &Object| match o {
            Object::Reference(id) => self.objects.get(id).cloned().unwrap_or(IndirectBody::Object(Object::Null)),
            other => IndirectBody::Object(other.clone()),
        };
        one.len() == other.len()
            && one.iter().zip(other).all(|pair| match pair {
                (Object::Dictionary(a), Object::Dictionary(b)) => {
                    a.len() == b.len()
                        && a.iter().all(|(key, v)| b.get_bytes(key.as_bytes()).is_some_and(|w| value(v) == value(w)))
                }
                (a, b) => a == b,
            })
    }

    /// A balanced page tree (7.7.3.2).
    fn page_tree(&mut self) -> ObjectId {
        let mut level: Vec<(ObjectId, usize)> = self.pages.iter().map(|id| (*id, 1)).collect();
        loop {
            let mut above = Vec::with_capacity(level.len() / FANOUT + 1);
            for kids in level.chunks(FANOUT) {
                let count: usize = kids.iter().map(|(_, count)| count).sum();
                let dict = Dictionary::new()
                    .with("Type", Object::name("Pages"))
                    .with("Kids", Object::Array(kids.iter().map(|(id, _)| (*id).into()).collect()))
                    .with("Count", i64::try_from(count).unwrap_or(i64::MAX));
                let node = self.add(dict);
                for (kid, _) in kids {
                    if let Some(IndirectBody::Object(Object::Dictionary(dict))) = self.objects.get_mut(kid) {
                        dict.set("Parent", node);
                    }
                }
                above.push((node, count));
            }
            if let [(root, _)] = above.as_slice() {
                return *root;
            }
            level = above;
        }
    }

    fn page_labels(&mut self, catalog: &mut Dictionary) -> Result<()> {
        if !self.has_labels {
            return Ok(());
        }
        let mut ranges: Vec<(Object, Object)> = Vec::new();
        let mut last: Option<Label> = None;
        for (index, label) in self.labels.iter().enumerate() {
            let follows = last.as_ref().is_some_and(|last| {
                (&last.style, &last.prefix) == (&label.style, &label.prefix)
                    && (label.style.is_none() || last.number.checked_add(1) == Some(label.number))
            });
            if !follows {
                let range = PageLabel { style: label.style, prefix: label.prefix.clone(), start: label.number };
                ranges.push((i64::try_from(index).unwrap_or(0).into(), range.to_dictionary()?.into()));
            }
            last = Some(label.clone());
        }
        let tree = build_tree(ranges, true, &mut |node| self.add(node));
        catalog.set("PageLabels", tree);
        Ok(())
    }

    fn write_outline(&mut self) -> Option<ObjectId> {
        let items = std::mem::take(&mut self.outline);
        if items.is_empty() {
            return None;
        }
        let root = self.reserve();
        let (first, last, count) = self.outline_level(items, root)?;
        let dict = Dictionary::new()
            .with("Type", Object::name("Outlines"))
            .with("First", first)
            .with("Last", last)
            .with("Count", count);
        self.objects.insert(root, dict.into());
        Some(root)
    }

    /// Returns the first and the last item and the number of visible ones.
    fn outline_level(&mut self, items: Vec<Item>, parent: ObjectId) -> Option<(ObjectId, ObjectId, i64)> {
        let ids: Vec<ObjectId> = items.iter().map(|_| self.reserve()).collect();
        let mut visible = 0;
        for (i, item) in items.into_iter().enumerate() {
            let mut dict = item.dict.with("Parent", parent);
            if let Some(previous) = i.checked_sub(1) {
                dict.set("Prev", ids[previous]);
            }
            if let Some(next) = ids.get(i + 1) {
                dict.set("Next", *next);
            }
            visible += 1;
            if let Some((first, last, count)) = self.outline_level(item.kids, ids[i]) {
                dict.set("First", first);
                dict.set("Last", last);
                dict.set("Count", if item.is_open { count } else { -count });
                visible += if item.is_open { count } else { 0 };
            }
            self.objects.insert(ids[i], dict.into());
        }
        Some((*ids.first()?, *ids.last()?, visible))
    }
}

fn take_number(next: &mut u32) -> ObjectId {
    let id = ObjectId { number: *next, generation: 0 };
    *next += 1;
    id
}

/// Objects that stand for something, which equal ones do not.
fn has_identity(dict: &Dictionary) -> bool {
    ["OCG", "Page", "Annot", "StructElem", "Thread", "Bead", "Filespec", "EmbeddedFile"]
        .iter()
        .any(|kind| dict.has_type(kind))
        || ["StructParent", "StructParents", "P", "Parent", "Pg", "FT"].iter().any(|key| dict.contains_key(key))
}

fn hash_of(body: &IndirectBody) -> Result<u64> {
    let mut hasher = DefaultHasher::new();
    match body {
        IndirectBody::Object(object) => hasher.write(&to_vec(object)?),
        IndirectBody::Stream(stream) => {
            hasher.write(&to_vec(&stream.dict.clone().into())?);
            hasher.write(&stream.data);
        }
    }
    Ok(hasher.finish())
}

fn references(object: &Object, out: &mut Vec<ObjectId>) {
    match object {
        Object::Reference(id) => out.push(*id),
        Object::Array(items) => items.iter().for_each(|o| references(o, out)),
        Object::Dictionary(dict) => dict.iter().for_each(|(_, o)| references(o, out)),
        _ => {}
    }
}

fn with_numbers(body: &IndirectBody, numbers: &BTreeMap<ObjectId, ObjectId>) -> IndirectBody {
    match body {
        IndirectBody::Object(object) => renumbered(object, numbers).unwrap_or(Object::Null).into(),
        IndirectBody::Stream(stream) => {
            Stream { dict: renumbered_entries(&stream.dict, numbers), data: stream.data.clone() }.into()
        }
    }
}

/// A default appearance (12.7.4.3) with other names of fonts, if it has one
/// of them.
fn with_fonts(appearance: &[u8], renamed: &BTreeMap<Name, Name>) -> Result<Option<Vec<u8>>> {
    let Ok(mut operations) = parse_content(appearance) else { return Ok(None) };
    let mut has_changed = false;
    for operation in operations.iter_mut().filter(|o| o.operator == b"Tf") {
        if let Some(Object::Name(name)) = operation.operands.first_mut()
            && let Some(new) = renamed.get(name)
        {
            *name = new.clone();
            has_changed = true;
        }
    }
    let mut out = Vec::new();
    for operation in &operations {
        for operand in &operation.operands {
            out.extend(to_vec(operand)?);
            out.push(b' ');
        }
        out.extend(&operation.operator);
        out.push(b' ');
    }
    out.pop();
    Ok(has_changed.then_some(out))
}

/// The lists of a layer configuration with the given layers only. Lists that
/// become empty are left out. `count` is the number of items so far.
fn only(
    part: &Part<'_, '_>,
    groups: &[ObjectId],
    items: &[Object],
    depth: usize,
    count: &mut usize,
) -> Result<Vec<Object>> {
    let mut out = Vec::new();
    for item in items {
        *count += 1;
        if *count > MAX_ITEMS {
            return Err(Error::new(ErrorKind::LimitExceeded, "a list of layers is too long"));
        }
        if let Some(id) = item.as_reference()
            && groups.contains(&id)
        {
            out.push(item.clone());
            continue;
        }
        match part.objects.resolve(item)? {
            Object::Array(inner) if depth < MAX_DEPTH => {
                let inner = only(part, groups, &inner, depth + 1, count)?;
                if inner.iter().any(|o| !matches!(o, Object::String(_))) {
                    out.push(Object::Array(inner));
                }
            }
            label @ Object::String(_) => out.push(label),
            _ => {}
        }
    }
    Ok(out)
}

/// Adds the lists of a default configuration to those of another one.
fn joined(mut first: Dictionary, other: Dictionary) -> Dictionary {
    for key in ["OFF", "Locked", "Order", "RBGroups", "AS"] {
        let Some(Object::Array(items)) = other.get(key) else { continue };
        let known = first.get(key).and_then(Object::as_array).unwrap_or_default();
        first.set(key, Object::Array([known, items.as_slice()].concat()));
    }
    // Only layers with one of the intents count (8.11.2.3).
    let intents = |dict: &Dictionary| match dict.get("Intent") {
        Some(Object::Array(items)) => items.clone(),
        Some(intent) => vec![intent.clone()],
        None => vec![Object::name("View")],
    };
    let mut all = intents(&first);
    for intent in intents(&other) {
        if !all.contains(&intent) {
            all.push(intent);
        }
    }
    if all != [Object::name("View")] {
        first.set("Intent", Object::Array(all));
    }
    first
}

/// Removes annotations that lead nowhere, and all of other pages. Returns
/// the lists of the chosen pages.
fn annotations(part: &mut Part<'_, '_>) -> Result<Vec<Vec<Object>>> {
    let mut lists = Vec::with_capacity(part.chosen.len());
    let mut kept = BTreeSet::new();
    for page in &part.chosen {
        kept.extend(part.list(&page.dict, "Annots")?.iter().filter_map(Object::as_reference));
    }
    for page in part.all.iter().filter(|page| !part.ids.contains(&page.id)) {
        let others = part.list(&page.dict, "Annots")?;
        part.objects.deleted.extend(others.iter().filter_map(Object::as_reference).filter(|id| !kept.contains(id)));
    }
    let mut dead = 0;
    for page in part.chosen.clone() {
        let mut list = Vec::new();
        for annotation in part.list(&page.dict, "Annots")? {
            let dict = part.objects.resolve(&annotation)?.as_dictionary().cloned().unwrap_or_default();
            if dict.get_name("Subtype").is_some_and(|s| *s == "Link") {
                let is_dead = match (dict.get("Dest"), dict.get("A")) {
                    (Some(destination), _) => matches!(part.place(destination)?, Place::Dead),
                    (None, Some(action)) => part.actions(action, 0)?.is_empty(),
                    (None, None) => false,
                };
                if is_dead {
                    part.objects.deleted.extend(annotation.as_reference());
                    dead += 1;
                    continue;
                }
                if let Some(Place::Alive(place)) = dict.get("Dest").map(|d| part.place(d)).transpose()? {
                    let dict = dict.with("Dest", place);
                    match annotation.as_reference() {
                        Some(id) => {
                            part.objects.set(id, dict);
                            list.push(annotation);
                        }
                        None => list.push(dict.into()),
                    }
                    continue;
                }
            }
            list.push(annotation);
        }
        lists.push(list);
    }
    if dead > 0 {
        part.notes.push(format!("{dead} links to pages that are not in the new document are missing"));
    }
    Ok(lists)
}

/// Makes the pages independent of the page tree.
fn pages(part: &mut Part<'_, '_>, annotations: Vec<Vec<Object>>, holder: &mut Dictionary) -> Result<()> {
    let mut shared: Vec<(Dictionary, ObjectId)> = Vec::new();
    let mut list = Vec::with_capacity(part.chosen.len());
    for (page, annotations) in part.chosen.clone().into_iter().zip(annotations) {
        // Articles have changed some of them.
        let mut dict = match part.objects.get(page.id)? {
            Some(IndirectBody::Object(Object::Dictionary(dict))) => dict,
            _ => page.dict.clone(),
        };
        for key in ["Parent", "DPart", "TemplateInstantiated"] {
            dict.remove(key.as_bytes());
        }
        if !dict.contains_key("MediaBox") {
            dict.set("MediaBox", page.media_box.to_object());
        }
        if !dict.contains_key("CropBox") && page.crop_box != page.media_box {
            dict.set("CropBox", page.crop_box.to_object());
        }
        if !dict.contains_key("Rotate") && page.rotate != 0 {
            dict.set("Rotate", page.rotate);
        }
        if !dict.contains_key("Resources") {
            let known = shared.iter().find(|(known, _)| *known == page.resources).map(|(_, id)| *id);
            let id = known.unwrap_or_else(|| {
                let id = part.objects.add(page.resources.clone());
                shared.push((page.resources.clone(), id));
                id
            });
            dict.set("Resources", id);
        }
        if annotations.is_empty() {
            dict.remove(b"Annots");
        } else {
            dict.set("Annots", Object::Array(annotations));
        }
        if let Object::Dictionary(separation) = part.objects.entry(&dict, "SeparationInfo")? {
            let pages = part.list(&separation, "Pages")?;
            if !pages.iter().all(|o| o.as_reference().is_some_and(|id| part.is_chosen(id))) {
                dict.remove(b"SeparationInfo");
                part.notes.push("a page was one of several plates, of which some are missing (14.11.4)".into());
            }
        }
        part.objects.set(page.id, dict);
        list.push(page.id.into());
    }
    holder.set("PageList", Object::Array(list));
    Ok(())
}

/// Links the beads of each article on the chosen pages (12.4.3).
fn threads(part: &mut Part<'_, '_>, catalog: &Dictionary, holder: &mut Dictionary) -> Result<()> {
    let all: Vec<Object> = part.list(catalog, "Threads")?;
    let mut beads_of: BTreeMap<ObjectId, BTreeSet<ObjectId>> = BTreeMap::new();
    let mut kept = Vec::new();
    let is_readable = part.doc.articles();
    if let Err(error) = &is_readable {
        part.notes.push(format!("the articles cannot be read and are missing: {}", error.message));
    }
    for thread in &all {
        let Some(id) = thread.as_reference() else { continue };
        let dict = part.doc.file().get_dictionary(id).unwrap_or_default();
        let first = dict.get_reference("F");
        let mut beads: Vec<(ObjectId, Dictionary)> = Vec::new();
        let mut next = first;
        while let (Some(bead), Ok(_)) = (next, &is_readable) {
            let dict = part.doc.file().get_dictionary(bead)?;
            next = dict.get_reference("N").filter(|n| Some(*n) != first);
            beads.push((bead, dict));
        }
        let (alive, gone): (Vec<_>, Vec<_>) =
            beads.into_iter().partition(|(_, d)| d.get_reference("P").is_some_and(|page| part.is_chosen(page)));
        part.objects.deleted.extend(gone.iter().map(|(bead, _)| *bead));
        if alive.is_empty() {
            part.objects.deleted.insert(id);
            part.threads.push(None);
            continue;
        }
        let ids: Vec<ObjectId> = alive.iter().map(|(bead, _)| *bead).collect();
        for (i, (bead, mut dict)) in alive.into_iter().enumerate() {
            beads_of.entry(dict.get_reference("P").unwrap_or(bead)).or_default().insert(bead);
            dict.set("N", ids[(i + 1) % ids.len()]);
            dict.set("V", ids[(i + ids.len() - 1) % ids.len()]);
            dict.set("T", id);
            part.objects.set(bead, dict);
        }
        part.objects.set(id, dict.with("F", ids[0]));
        part.threads.push(Some(id));
        kept.push(thread.clone());
    }
    for page in part.chosen.clone() {
        if page.dict.contains_key("B") {
            let mut dict = page.dict.clone();
            // They stay in the order in which they are read (Table 31), which
            // is not that of the articles.
            let mut left = beads_of.remove(&page.id).unwrap_or_default();
            let mut beads = part.list(&page.dict, "B")?;
            beads.retain(|bead| bead.as_reference().is_some_and(|bead| left.remove(&bead)));
            beads.extend(left.into_iter().map(Object::from));
            if beads.is_empty() {
                dict.remove(b"B");
            } else {
                dict.set("B", Object::Array(beads));
            }
            part.objects.set(page.id, dict);
        }
    }
    holder.set("Threads", Object::Array(kept));
    Ok(())
}

/// The outline items that lead to a chosen page, or have such items below
/// them. Others lead out of the document, which still is possible.
fn outline(part: &mut Part<'_, '_>, catalog: &Dictionary, is_complete: bool) -> Result<Vec<Item>> {
    let root = part.objects.dictionary(catalog, "Outlines")?;
    let mut seen = BTreeSet::new();
    outline_level(part, root.get_reference("First"), is_complete, &mut seen, 0)
}

fn outline_level(
    part: &mut Part<'_, '_>,
    first: Option<ObjectId>,
    is_complete: bool,
    seen: &mut BTreeSet<ObjectId>,
    depth: usize,
) -> Result<Vec<Item>> {
    if depth > MAX_DEPTH {
        return Err(Error::new(ErrorKind::LimitExceeded, "the outline is nested too deeply"));
    }
    let mut out = Vec::new();
    let mut next = first;
    while let Some(id) = next {
        if !seen.insert(id) || seen.len() > MAX_ITEMS {
            return Err(err(format!("the outline item {id} occurs twice (12.3.3)")));
        }
        let mut dict = part.doc.file().get_dictionary(id)?;
        next = dict.get_reference("Next");
        let kids = outline_level(part, dict.get_reference("First"), is_complete, seen, depth + 1)?;
        let is_open = dict.get_integer("Count").unwrap_or(0) > 0;
        for key in ["Parent", "Prev", "Next", "First", "Last", "Count"] {
            dict.remove(key.as_bytes());
        }
        let mut is_alive = is_complete && !dict.contains_key("Dest") && !dict.contains_key("A");
        if let Some(destination) = dict.remove(b"Dest") {
            if let Place::Alive(place) = part.place(&destination)? {
                is_alive = true;
                dict.set("Dest", place);
            }
        } else if let Some(action) = dict.remove(b"A")
            && let Some(action) = part.action(&action, 0)?
        {
            is_alive = true;
            dict.set("A", action);
        }
        if dict.get_reference("SE").is_some_and(|id| part.objects.deleted.contains(&id)) {
            dict.remove(b"SE");
        }
        if is_alive || !kids.is_empty() {
            out.push(Item { dict, kids, is_open });
        }
    }
    Ok(out)
}

/// An outline item as an object, so that its references can get new numbers.
fn packed(item: Item) -> Object {
    let kids = Object::Array(item.kids.into_iter().map(packed).collect());
    Object::Array(vec![item.dict.into(), kids, Object::Boolean(item.is_open)])
}

fn unpacked(object: Object) -> Option<Item> {
    let Object::Array(items) = object else { return None };
    let Ok([Object::Dictionary(dict), Object::Array(kids), Object::Boolean(is_open)]) = <[Object; 3]>::try_from(items)
    else {
        return None;
    };
    Some(Item { dict, kids: kids.into_iter().filter_map(unpacked).collect(), is_open })
}

fn label_ranges(doc: &Document<'_>, tree: &Object) -> Result<Vec<(usize, PageLabel)>> {
    let mut out = Vec::new();
    for (key, value) in read_tree(doc.file(), tree, true)? {
        let start = key.as_integer().and_then(|i| usize::try_from(i).ok()).unwrap_or(0);
        let dict = doc.file().resolve(&value)?;
        let dict = dict.as_dictionary().ok_or_else(|| err("page label values shall be dictionaries (12.4.2)"))?;
        out.push((start, PageLabel::from_dictionary(doc.file(), dict)?));
    }
    Ok(out)
}
