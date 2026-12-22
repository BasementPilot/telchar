//! Reading document structure: catalog (7.7.2), page tree (7.7.3) with
//! inherited attributes (7.7.3.4) and page content (7.8.2).

use crate::content::{check_mark_nesting, check_nesting, parse_content};
use crate::drawing::{DrawnFont, RecentFonts};
use crate::geometry::Rect;
use crate::type3_check::sets_glyph_metrics;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use telchar_file::pki::envelope::Recipient;
use telchar_file::{Diagnostic, FileForThread, PdfFile, Version, check_file};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result};

/// Upper bound on page tree nodes visited, guarding against malicious files.
const MAX_PAGE_TREE_NODES: usize = 10_000_000;

/// A page with its inherited attributes resolved (7.7.3.4).
#[derive(Debug, Clone, PartialEq)]
pub struct PageInfo {
    /// The page object's identifier.
    pub id: ObjectId,
    /// The page dictionary as stored.
    pub dict: Dictionary,
    /// `MediaBox` (required; inheritable).
    pub media_box: Rect,
    /// `CropBox` (inheritable; defaults to the media box).
    pub crop_box: Rect,
    /// `Rotate` (inheritable; default 0).
    pub rotate: i64,
    /// `Resources` (required; inheritable).
    pub resources: Dictionary,
}

/// An outline item as read from a file.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlineEntry {
    /// The item's identifier.
    pub id: ObjectId,
    /// Decoded title.
    pub title: String,
    /// `Dest` or `A` value, if any.
    pub target: Option<Object>,
    /// The stored `Count`, if any.
    pub count: Option<i64>,
    /// Children in order.
    pub children: Vec<OutlineEntry>,
}

/// A link annotation as read from a page.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkEntry {
    /// The annotation rectangle.
    pub rect: Rect,
    /// `Dest` or `A` value.
    pub target: Option<Object>,
}

/// Upper bound on outline items, guarding against malicious files.
const MAX_OUTLINE_ITEMS: usize = 1_000_000;
/// Maximum outline nesting depth (the reader recurses per level).
pub(crate) const MAX_OUTLINE_DEPTH: usize = 256;

/// A PDF document opened for reading. It keeps fonts that were read for
/// drawing, so programs should open a file once for all of its pages.
#[derive(Debug, Clone)]
pub struct Document<'a> {
    file: PdfFile<'a>,
    catalog_id: ObjectId,
    catalog: Dictionary,
    /// Fonts of a page that is not written, without objects.
    fonts: BTreeMap<ObjectId, Arc<DrawnFont>>,
    pub(crate) recent_fonts: RefCell<RecentFonts>,
}

/// A document that can be moved to other threads and shared between them,
/// from [`Document::for_thread`]: several threads can work on one document
/// at the same time, each with its own [`Document`].
///
/// ```
/// use telchar_document::{Document, DocumentBuilder, PageBuilder, Rect};
///
/// let mut builder = DocumentBuilder::new();
/// for _ in 0..4 {
///     builder.add_page(PageBuilder::new(Rect::a4()))?;
/// }
/// let bytes = builder.finish()?;
/// let doc = Document::open(&bytes)?;
/// let copy = doc.for_thread();
/// let counts: Vec<usize> = std::thread::scope(|scope| {
///     let threads: Vec<_> = (0..2).map(|_| scope.spawn(|| copy.document().pages().map_or(0, |p| p.len()))).collect();
///     threads.into_iter().filter_map(|thread| thread.join().ok()).collect()
/// });
/// assert_eq!(counts, [4, 4]);
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct DocumentForThread<'a> {
    file: FileForThread<'a>,
    catalog_id: ObjectId,
    catalog: Dictionary,
    fonts: BTreeMap<ObjectId, Arc<DrawnFont>>,
}

impl<'a> DocumentForThread<'a> {
    /// The document for this thread. Fonts that were read for drawing are read
    /// again, except those of unwritten pages.
    #[must_use]
    pub fn document(&self) -> Document<'a> {
        Document {
            file: self.file.file(),
            catalog_id: self.catalog_id,
            catalog: self.catalog.clone(),
            fonts: self.fonts.clone(),
            recent_fonts: RefCell::default(),
        }
    }
}

#[derive(Clone)]
struct Inherited {
    media_box: Option<Object>,
    crop_box: Option<Object>,
    rotate: Option<Object>,
    resources: Option<Object>,
}

/// The object that the value of an entry refers to. If it is missing, the entry
/// is like none (7.3.7, 7.3.10).
pub(crate) fn existing(file: &PdfFile<'_>, value: Option<&Object>) -> Option<ObjectId> {
    let id = value?.as_reference()?;
    (!matches!(file.get(id), Ok(None))).then_some(id)
}

impl<'a> Document<'a> {
    /// Parses the file and its catalog. Encrypted files open if they have no
    /// user password; see [`PdfFile::encryption`] for the permissions.
    pub fn open(input: &'a [u8]) -> Result<Self> {
        Self::from_file(PdfFile::parse(input)?)
    }

    /// Opens an encrypted file with its user or owner password (7.6.4).
    pub fn open_with_password(input: &'a [u8], password: &str) -> Result<Self> {
        Self::from_file(PdfFile::parse_with_password(input, password)?)
    }

    /// Opens a file that is encrypted for the holders of certificates
    /// (7.6.5) with a private key. Other files open as with
    /// [`Document::open`].
    pub fn open_with_recipient(input: &'a [u8], recipient: &mut dyn Recipient) -> Result<Self> {
        Self::from_file(PdfFile::parse_with_recipient(input, recipient)?)
    }

    /// Wraps an already parsed file.
    pub fn from_file(file: PdfFile<'a>) -> Result<Self> {
        let catalog_id = file.root()?;
        let catalog = file.get_dictionary(catalog_id)?;
        Ok(Self { file, catalog_id, catalog, fonts: BTreeMap::new(), recent_fonts: RefCell::default() })
    }

    /// A copy for other threads: see [`DocumentForThread`].
    #[must_use]
    pub fn for_thread(&self) -> DocumentForThread<'a> {
        DocumentForThread {
            file: self.file.for_thread(),
            catalog_id: self.catalog_id,
            catalog: self.catalog.clone(),
            fonts: self.fonts.clone(),
        }
    }

    pub(crate) fn with_fonts(self, fonts: BTreeMap<ObjectId, Arc<DrawnFont>>) -> Self {
        Self { fonts, ..self }
    }

    /// A font of [`crate::DocumentBuilder::unwritten_page`], whose objects do not
    /// exist. It is the same one as long as no further glyphs are used.
    #[must_use]
    pub fn unwritten_font(&self, id: ObjectId) -> Option<&Arc<DrawnFont>> {
        self.fonts.get(&id)
    }

    /// The underlying file.
    #[must_use]
    pub fn file(&self) -> &PdfFile<'a> {
        &self.file
    }

    /// The catalog dictionary.
    #[must_use]
    pub fn catalog(&self) -> &Dictionary {
        &self.catalog
    }

    /// The catalog's identifier.
    #[must_use]
    pub fn catalog_id(&self) -> ObjectId {
        self.catalog_id
    }

    /// The document version: the catalog `Version` entry when it is later
    /// than the header version, otherwise the header version (7.7.2).
    #[must_use]
    pub fn version(&self) -> Version {
        let header = self.file.header_version();
        match self.catalog.get_name("Version").and_then(|n| Version::parse(n.as_bytes()).ok()) {
            Some(v) if v > header => v,
            _ => header,
        }
    }

    fn resolve(&self, o: &Object) -> Result<Object> {
        self.file.resolve(o)
    }

    fn is_null(&self, value: &Object) -> bool {
        match value {
            Object::Reference(_) => matches!(self.resolve(value), Ok(Object::Null)),
            _ => *value == Object::Null,
        }
    }

    /// All pages in document order.
    ///
    /// The traversal is iterative and detects page tree cycles and nodes that
    /// are referenced more than once (7.7.3.2).
    pub fn pages(&self) -> Result<Vec<PageInfo>> {
        let root = self
            .catalog
            .get_reference("Pages")
            .ok_or_else(|| Error::new(ErrorKind::InvalidDocument, "catalog Pages shall be an indirect reference"))?;
        let mut pages = Vec::new();
        let mut visited = BTreeSet::new();
        let empty = Inherited { media_box: None, crop_box: None, rotate: None, resources: None };
        // Stack of (node, inherited attributes, expected parent).
        let mut stack = vec![(root, empty, None::<ObjectId>)];
        while let Some((id, inherited, parent)) = stack.pop() {
            if !visited.insert(id) || visited.len() > MAX_PAGE_TREE_NODES {
                return Err(Error::new(
                    ErrorKind::InvalidDocument,
                    format!("page tree node {id} is referenced more than once or the tree is cyclic (7.7.3.2)"),
                ));
            }
            let dict = self.file.get_dictionary(id)?;
            let is_page = dict.has_type("Page");
            let mut inherited = inherited;
            for (key, slot) in [
                ("MediaBox", &mut inherited.media_box),
                ("CropBox", &mut inherited.crop_box),
                ("Rotate", &mut inherited.rotate),
                ("Resources", &mut inherited.resources),
            ] {
                let Some(value) = dict.get(key) else { continue };
                // Reading an object twice for each page takes time.
                match self.resolve(value) {
                    Ok(Object::Null) => {}
                    Ok(value) if is_page => *slot = Some(value),
                    _ => *slot = Some(value.clone()),
                }
            }
            let actual_parent = dict.get_reference("Parent");
            if actual_parent != parent {
                return Err(Error::new(
                    ErrorKind::InvalidDocument,
                    format!("Parent of {id} is {actual_parent:?}, expected {parent:?} (Table 30, Table 31)"),
                ));
            }
            match dict.get_name("Type").map(Name::as_bytes) {
                Some(b"Pages") => {
                    let kids = match self.resolve(dict.get("Kids").unwrap_or(&Object::Null))? {
                        Object::Array(k) => k,
                        _ => {
                            return Err(Error::new(ErrorKind::InvalidDocument, format!("node {id} has no Kids array")));
                        }
                    };
                    // Some programs delete a page, but not the reference to it.
                    for kid in kids.iter().rev().filter(|kid| **kid != Object::Null) {
                        let Object::Reference(kid_id) = kid else {
                            return Err(Error::new(
                                ErrorKind::InvalidDocument,
                                "Kids shall contain indirect references",
                            ));
                        };
                        stack.push((*kid_id, inherited.clone(), Some(id)));
                    }
                }
                Some(b"Page") => pages.push(self.page_info(id, dict, &inherited)?),
                _ => {
                    return Err(Error::new(
                        ErrorKind::InvalidDocument,
                        format!("page tree node {id} has Type other than Pages or Page"),
                    ));
                }
            }
        }
        Ok(pages)
    }

    fn page_info(&self, id: ObjectId, dict: Dictionary, inherited: &Inherited) -> Result<PageInfo> {
        let media_box = match &inherited.media_box {
            Some(o) => Rect::from_object(&self.resolve(o)?)?,
            None => return Err(Error::new(ErrorKind::InvalidDocument, format!("page {id} has no MediaBox"))),
        };
        let crop_box = match &inherited.crop_box {
            Some(o) => Rect::from_object(&self.resolve(o)?)?,
            None => media_box,
        };
        let rotate = match &inherited.rotate {
            Some(o) => self.resolve(o)?.as_integer().ok_or_else(|| {
                Error::new(ErrorKind::InvalidDocument, format!("Rotate of page {id} is not an integer"))
            })?,
            None => 0,
        };
        let resources = match &inherited.resources {
            Some(o) => match self.resolve(o)? {
                Object::Dictionary(d) => d,
                _ => return Err(Error::new(ErrorKind::InvalidDocument, format!("Resources of page {id}"))),
            },
            // Reported by `check`, as content that uses none is complete.
            None => Dictionary::new(),
        };
        Ok(PageInfo { id, dict, media_box, crop_box, rotate, resources })
    }

    /// A page that is not in the page tree, so that it inherits nothing.
    pub(crate) fn standalone_page(&self, id: ObjectId) -> Result<PageInfo> {
        let dict = self.file.get_dictionary(id)?;
        let get = |key| dict.get(key).filter(|v| !self.is_null(v)).cloned();
        let own = Inherited {
            media_box: get("MediaBox"),
            crop_box: get("CropBox"),
            rotate: get("Rotate"),
            resources: get("Resources"),
        };
        self.page_info(id, dict, &own)
    }

    /// The streams making up a page's `Contents`, in order.
    pub fn content_streams(&self, page: &PageInfo) -> Result<Vec<telchar_syntax::Stream>> {
        let refs: Vec<ObjectId> = match page.dict.get("Contents") {
            None | Some(Object::Null) => return Ok(Vec::new()),
            Some(Object::Reference(r)) => match self.file.get(*r)? {
                Some(IndirectBody::Stream(s)) => return Ok(vec![s]),
                Some(IndirectBody::Object(Object::Array(items))) => refs_of(&items)?,
                None | Some(IndirectBody::Object(Object::Null)) => return Ok(Vec::new()),
                Some(IndirectBody::Object(_)) => {
                    return Err(Error::new(ErrorKind::InvalidDocument, "Contents shall be a stream or an array"));
                }
            },
            Some(Object::Array(items)) => refs_of(items)?,
            Some(_) => return Err(Error::new(ErrorKind::InvalidDocument, "Contents shall be a stream or an array")),
        };
        let mut out = Vec::new();
        for r in refs {
            match self.file.get(r)? {
                Some(IndirectBody::Stream(s)) => out.push(s),
                None | Some(IndirectBody::Object(Object::Null)) => {}
                Some(_) => {
                    return Err(Error::new(
                        ErrorKind::InvalidDocument,
                        format!("Contents element {r} is not a stream"),
                    ));
                }
            }
        }
        Ok(out)
    }

    /// The page's decoded content: all `Contents` streams concatenated with a
    /// white-space byte between them (Table 31).
    pub fn page_content(&self, page: &PageInfo) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        for (i, s) in self.content_streams(page)?.iter().enumerate() {
            if i > 0 {
                data.push(b'\n');
            }
            data.extend_from_slice(&self.stream_data(s)?);
        }
        Ok(data)
    }

    /// The document information dictionary (14.3.3) with text strings decoded.
    /// Values that are not valid text strings are reported as errors.
    pub fn info(&self) -> Result<Vec<(String, String)>> {
        let Some(info) = self.file.trailer().get("Info") else { return Ok(Vec::new()) };
        let Object::Dictionary(d) = self.file.resolve(info)? else {
            return Err(Error::new(ErrorKind::InvalidDocument, "Info shall be a dictionary"));
        };
        let mut out = Vec::new();
        for (k, v) in d.iter() {
            let key = String::from_utf8_lossy(k.as_bytes()).into_owned();
            if let Object::String(s) = self.file.resolve(v)? {
                out.push((key, telchar_syntax::read_text_string(s.as_bytes())));
            }
        }
        Ok(out)
    }

    /// The document outline (12.3.3), checking the linked-list structure:
    /// `Parent`, `Prev`/`Next`, `First`/`Last`, `Count` and cycles.
    pub fn outline(&self) -> Result<Vec<OutlineEntry>> {
        let Some(root) = self.catalog.get_reference("Outlines") else { return Ok(Vec::new()) };
        let root_dict = self.file.get_dictionary(root)?;
        let mut seen = BTreeSet::from([root]);
        let items = self.outline_level(root, &root_dict, &mut seen, 0)?;
        let visible: i64 = items.iter().map(|i| 1 + visible_count(i)).sum();
        match root_dict.get_integer("Count") {
            Some(c) if c != visible => {
                return Err(outline_error(format!("outline Count is {c}, but {visible} items are visible")));
            }
            None if !items.is_empty() && items.iter().any(|i| i.count.is_some_and(|c| c > 0)) => {
                return Err(outline_error("outline Count is missing although items are open".into()));
            }
            _ => {}
        }
        Ok(items)
    }

    fn outline_level(
        &self,
        parent: ObjectId,
        parent_dict: &Dictionary,
        seen: &mut BTreeSet<ObjectId>,
        depth: usize,
    ) -> Result<Vec<OutlineEntry>> {
        if depth > MAX_OUTLINE_DEPTH {
            return Err(outline_error("outline nesting is too deep".into()));
        }
        let mut items = Vec::new();
        let Some(first) = parent_dict.get_reference("First") else {
            if parent_dict.contains_key("Last") {
                return Err(outline_error(format!("{parent} has Last without First")));
            }
            return Ok(items);
        };
        let mut current = Some(first);
        let mut prev: Option<ObjectId> = None;
        while let Some(id) = current {
            if !seen.insert(id) || seen.len() > MAX_OUTLINE_ITEMS {
                return Err(outline_error(format!("outline item {id} is visited twice (cycle)")));
            }
            let d = self.file.get_dictionary(id)?;
            if d.get_reference("Parent") != Some(parent) {
                return Err(outline_error(format!("Parent of outline item {id} is wrong")));
            }
            if d.get_reference("Prev") != prev {
                return Err(outline_error(format!("Prev of outline item {id} is wrong")));
            }
            let title = match d.get("Title").map(|t| self.file.resolve(t)).transpose()? {
                Some(Object::String(s)) => telchar_syntax::read_text_string(s.as_bytes()),
                _ => return Err(outline_error(format!("outline item {id} has no text string Title"))),
            };
            if d.contains_key("Dest") && d.contains_key("A") {
                return Err(outline_error(format!("outline item {id} has both Dest and A")));
            }
            let target = d.get("Dest").or_else(|| d.get("A")).cloned();
            let children = self.outline_level(id, &d, seen, depth + 1)?;
            let count = d.get_integer("Count");
            if !children.is_empty() {
                let visible: i64 = children.iter().map(|c| 1 + visible_count(c)).sum();
                if count.map(i64::unsigned_abs) != u64::try_from(visible).ok() {
                    return Err(outline_error(format!(
                        "Count of outline item {id} should be ±{visible}, found {count:?}"
                    )));
                }
            }
            items.push(OutlineEntry { id, title, target, count, children });
            prev = Some(id);
            current = d.get_reference("Next");
        }
        if parent_dict.get_reference("Last") != prev {
            return Err(outline_error(format!("Last of {parent} is not the final item")));
        }
        Ok(items)
    }

    /// Named destinations from the `Dests` name tree (12.3.2.4) and the
    /// PDF 1.1 catalog `Dests` dictionary.
    pub fn named_destinations(&self) -> Result<Vec<(Vec<u8>, Object)>> {
        let mut out = Vec::new();
        if let Some(names) = self.catalog.get("Names").map(|n| self.file.resolve(n)).transpose()?
            && let Some(dests) = names.as_dictionary().and_then(|d| d.get("Dests"))
        {
            for (k, v) in crate::navigation::read_tree(&self.file, dests, false)? {
                if let Object::String(s) = k {
                    out.push((s.as_bytes().to_vec(), self.file.resolve(&v)?));
                }
            }
        }
        if let Some(Object::Dictionary(d)) = self.catalog.get("Dests").map(|d| self.file.resolve(d)).transpose()? {
            for (k, v) in d.iter() {
                out.push((k.as_bytes().to_vec(), self.file.resolve(v)?));
            }
        }
        Ok(out)
    }

    /// The label of every page (12.4.2), or `None` without `PageLabels`.
    pub fn page_labels(&self) -> Result<Option<Vec<String>>> {
        let Some(tree) = self.catalog.get("PageLabels") else { return Ok(None) };
        let count = self.pages()?.len();
        crate::navigation::page_labels(&self.file, tree, count).map(Some)
    }

    /// The link annotations of a page (12.5.6.5).
    pub fn links(&self, page: &PageInfo) -> Result<Vec<LinkEntry>> {
        let mut out = Vec::new();
        let Some(annots) = page.dict.get("Annots").map(|a| self.file.resolve(a)).transpose()? else { return Ok(out) };
        for a in annots.as_array().unwrap_or_default() {
            let Object::Dictionary(d) = self.file.resolve(a)? else { continue };
            if d.get_name("Subtype").is_some_and(|s| *s == "Link") {
                let rect = Rect::from_object(&self.file.resolve(d.get("Rect").unwrap_or(&Object::Null))?)?;
                out.push(LinkEntry { rect, target: d.get("Dest").or_else(|| d.get("A")).cloned() });
            }
        }
        Ok(out)
    }

    /// File-structure and document-structure diagnostics.
    #[must_use]
    pub fn check(&self) -> Vec<Diagnostic> {
        let mut out = check_file(&self.file);
        let mut push = |clause: &'static str, message: String| out.push(Diagnostic { clause, message });
        self.check_text_strings(&mut push);
        self.check_metadata(&mut push);
        self.check_pieces(&mut push);
        self.check_signatures(&mut push);
        self.check_attestation(&mut push);
        self.check_form(&mut push);
        self.check_layers(&mut push);
        self.check_images(&mut push);
        self.check_functions(&mut push);
        self.check_graphics(&mut push);
        self.check_color_spaces(&mut push);
        self.check_output_intents(&mut push);
        self.check_production(&mut push);
        self.check_page_references(&mut push);
        self.check_type3_fonts(&mut push);
        if let Err(e) = self.outline() {
            push("12.3.3", e.to_string());
        }
        if let Err(e) = self.named_destinations() {
            push("7.9.6", e.to_string());
        }
        if let Err(e) = self.page_labels() {
            push("12.4.2", e.to_string());
        }
        if !self.catalog.has_type("Catalog") {
            push("7.7.2", "catalog Type shall be Catalog".into());
        }
        if let Some(v) = self.catalog.get("Version")
            && !v.as_name().is_some_and(|n| Version::parse(n.as_bytes()).is_ok())
        {
            push("7.7.2", "catalog Version shall be a name such as /2.0".into());
        }
        match self.pages() {
            Err(e) => push("7.7.3", e.to_string()),
            Ok(pages) => {
                self.check_counts(&mut push);
                self.check_entries(&pages, &mut push);
                self.check_annotations(&pages, &mut push);
                for page in &pages {
                    if page.rotate % 90 != 0 {
                        push("7.7.3.3", format!("Rotate of page {} shall be a multiple of 90", page.id));
                    }
                    if page.resources.is_empty() && !self.has_resources(&page.dict) {
                        push("7.7.3.3", format!("page {} has no Resources (Table 31)", page.id));
                    }
                    if let Some(Object::Array(a)) = page.dict.get("Contents")
                        && a.is_empty()
                    {
                        push("7.7.3.3", format!("page {} has an empty Contents array", page.id));
                    }
                    if let Some(Object::Array(a)) = page.dict.get("Contents")
                        && a.contains(&Object::Null)
                    {
                        let message = format!("page {}: Contents array elements shall be indirect streams", page.id);
                        push("7.7.3.3", message);
                    }
                    match self.page_content(page) {
                        Ok(data) => match parse_content(&data).and_then(|ops| check_nesting(&ops).map(|()| ops)) {
                            Ok(ops) => {
                                if sets_glyph_metrics(&ops) {
                                    let message = format!("page {}: d0 and d1 belong to glyph descriptions", page.id);
                                    push("9.6.4", message);
                                }
                                if self.version() >= Version::PDF_2_0
                                    && let Err(e) = check_mark_nesting(&ops)
                                {
                                    push("14.6.1", format!("page {}: {}", page.id, e.message));
                                }
                            }
                            Err(e) => push("7.8.2", format!("page {}: {e}", page.id)),
                        },
                        Err(e) => push("7.8.2", format!("page {}: {e}", page.id)),
                    }
                }
                self.check_presentation(&pages, &mut push);
                self.check_actions(&pages, &mut push);
                self.check_multimedia(&pages, &mut push);
                self.check_parts(&pages, &mut push);
                self.check_requirements(&mut push);
                self.check_collection(&mut push);
                self.check_measures(&pages, &mut push);
                self.check_structure(&pages, &mut push);
                self.check_files(&pages, &mut push);
                self.check_marked_properties(&pages, &mut push);
            }
        }
        out
    }

    /// Whether a page or a node above it has `Resources`.
    fn has_resources(&self, page: &Dictionary) -> bool {
        let mut seen = BTreeSet::new();
        let mut parent = page.get_reference("Parent");
        let mut has = page.contains_key("Resources");
        while let Some(id) = parent.filter(|id| !has && seen.insert(*id)) {
            let Ok(node) = self.file.get_node(id) else { break };
            has = node.contains_key("Resources");
            parent = node.get_reference("Parent");
        }
        has
    }

    /// Verifies every page tree node's `Count` against its descendants (Table 30).
    pub(crate) fn check_counts(&self, push: &mut impl FnMut(&'static str, String)) {
        let Some(root) = self.catalog.get_reference("Pages") else { return };
        // Post-order traversal computing leaf counts.
        let mut stack = vec![(root, false)];
        let mut counts: std::collections::BTreeMap<ObjectId, i64> = std::collections::BTreeMap::new();
        while let Some((id, expanded)) = stack.pop() {
            let Ok(dict) = self.file.get_dictionary(id) else { return };
            if !dict.has_type("Pages") {
                counts.insert(id, 1);
                continue;
            }
            let kids = dict.get("Kids").and_then(|kids| self.file.resolve(kids).ok());
            let kids = kids.as_ref().and_then(Object::as_array).unwrap_or_default();
            let has_missing = kids.contains(&Object::Null);
            let kids: Vec<ObjectId> = kids.iter().filter_map(Object::as_reference).collect();
            if expanded {
                if has_missing {
                    push("7.7.3.2", format!("Kids of {id} refers to pages that do not exist (Table 30)"));
                }
                if kids.is_empty() {
                    push("7.7.3.2", format!("Kids of {id} shall have at least one element (Table 30)"));
                }
                let total: i64 = kids.iter().map(|k| counts.get(k).copied().unwrap_or(0)).sum();
                if dict.get_integer("Count") != Some(total) {
                    push(
                        "7.7.3.2",
                        format!("Count of {id} is {:?}, but it has {total} descendant pages", dict.get("Count")),
                    );
                }
                counts.insert(id, total);
            } else {
                stack.push((id, true));
                stack.extend(kids.into_iter().map(|k| (k, false)));
            }
        }
    }
}

fn visible_count(item: &OutlineEntry) -> i64 {
    if item.count.is_some_and(|c| c > 0) { item.children.iter().map(|c| 1 + visible_count(c)).sum() } else { 0 }
}

fn outline_error(m: String) -> Error {
    Error::new(ErrorKind::InvalidDocument, m)
}

/// The parts of `Contents`. A null has the meaning of a reference to an object
/// that does not exist (7.3.10), which damaged files have.
fn refs_of(items: &[Object]) -> Result<Vec<ObjectId>> {
    items
        .iter()
        .filter(|o| **o != Object::Null)
        .map(|o| {
            o.as_reference().ok_or_else(|| {
                Error::new(ErrorKind::InvalidDocument, "Contents array elements shall be indirect streams")
            })
        })
        .collect()
}
