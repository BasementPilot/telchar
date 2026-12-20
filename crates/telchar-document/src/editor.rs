//! Changing parts of an existing document that are not fields or
//! annotations: attached files (ISO 32000-2 7.11.4), collections (12.3.5),
//! viewports (12.9), requirements (12.11), document parts (14.12), and
//! stamps on pages.

mod stamp;

pub use stamp::StampOptions;

use crate::attachment::{AttachedFile, FileId, Relationship};
use crate::builder::DocumentBuilder;
use crate::collection::{
    Collection, CollectionFieldKind, CollectionItem, CollectionView, Folder, FolderId, FolderNode, split_folder,
};
use crate::collection_reader::CollectionInfo;
use crate::measure::Viewport;
use crate::names::NameTree;
use crate::navigation::{Targets, build_tree};
use crate::part::{DocumentPart, PartId, PartInfo, Parts};
use crate::reader::{Document, PageInfo};
use crate::requirement::Requirement;
use crate::structure::{Resolved, err};
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::{Access, IncrementalUpdate, Random, Version};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, Name, Object, ObjectId, PdfString, Result, encode_text_string, read_text_string,
};

/// The keys of a collection dictionary that Telchar knows (Table 153).
const COLLECTION_KEYS: [&str; 9] = ["Type", "Schema", "D", "View", "Navigator", "Sort", "Colors", "Split", "Folders"];
/// The keys of a folder that its place and name determine (Table 159).
const FOLDER_KEYS: [&str; 7] = ["Type", "ID", "Name", "Parent", "Child", "Next", "Free"];
/// The keys of a document part that its place determines (Table 409).
const PART_KEYS: [&str; 5] = ["Type", "Parent", "DParts", "Start", "End"];

/// The fields of a collection for which something has values.
type Kinds = Vec<(String, Option<CollectionFieldKind>)>;

impl<'a> Document<'a> {
    /// Begins to change attached files, the collection, viewports, document
    /// parts and requirements, and to stamp pages. See [`DocumentEditor`].
    ///
    /// Fails if the document is signed or its encryption does not permit
    /// changes.
    pub fn edit(&self) -> Result<DocumentEditor<'_, 'a>> {
        self.edit_with_version(self.version())
    }

    /// Like [`Document::edit`], and raises the version of the document, for
    /// features that need a later one.
    pub fn edit_with_version(&self, version: Version) -> Result<DocumentEditor<'_, 'a>> {
        if version < self.version() {
            return Err(err(format!("the document has the version {}, which cannot be lowered", self.version())));
        }
        if let Some(encryption) = self.file().encryption()
            && encryption.access != Access::Owner
            && !encryption.permissions.modify
        {
            return Err(Error::new(
                ErrorKind::InvalidPassword,
                "the file does not permit changes; open it with the owner password (Table 22)",
            ));
        }
        if !self.signatures()?.is_empty() {
            return Err(err("the document is signed, which does not permit such changes (12.8.2.2)"));
        }
        Ok(DocumentEditor {
            document: self,
            pages: self.pages()?,
            builder: DocumentBuilder::with_version(version),
            existing: BTreeMap::new(),
            known: BTreeMap::new(),
            files: None,
            collection_changed: false,
            folders_changed: false,
            parts_changed: false,
            requirements_changed: false,
            random: None,
            stamps: BTreeMap::new(),
        })
    }
}

/// The attachments and the collection as they were.
struct ExistingFiles {
    attached: BTreeMap<Vec<u8>, FileId>,
    values: BTreeMap<FileId, Kinds>,
    folder_values: BTreeMap<usize, Kinds>,
}

/// Changes an existing document.
///
/// ```no_run
/// # fn example(pdf: &[u8]) -> Result<Vec<u8>, telchar_syntax::Error> {
/// use telchar_document::{AttachedFile, Document, Folder, Requirement, RequirementKind};
///
/// let document = Document::open(pdf)?;
/// let mut editor = document.edit()?;
/// // A new file in a new folder of the collection.
/// let root = editor.root_folder()?;
/// let folder = editor.add_folder(root, Folder::new("Plans"))?;
/// let file = editor.add_file(&AttachedFile::embedded("plan.txt", "…"))?;
/// editor.attach_file_in(folder, file)?;
/// editor.remove_attachment("old.txt")?;
/// // One more requirement.
/// let mut requirements = editor.requirements()?;
/// requirements.push(Requirement::new(RequirementKind::Collection));
/// editor.set_requirements(requirements)?;
/// editor.finish()
/// # }
/// ```
///
/// Images, for thumbnails for example, are created with the builder that
/// [`DocumentEditor::builder`] returns. The result is an incremental update:
/// what was removed or replaced is still in the file.
pub struct DocumentEditor<'d, 'a> {
    document: &'d Document<'a>,
    pages: Vec<PageInfo>,
    /// Holds the new objects, and new versions of existing ones.
    builder: DocumentBuilder,
    /// Identifiers in the builder that stand for objects of the document.
    existing: BTreeMap<ObjectId, ObjectId>,
    /// The other direction.
    known: BTreeMap<ObjectId, ObjectId>,
    files: Option<ExistingFiles>,
    collection_changed: bool,
    folders_changed: bool,
    parts_changed: bool,
    requirements_changed: bool,
    random: Option<Random>,
    /// For each page, counted from 0.
    stamps: BTreeMap<usize, Vec<stamp::Placed>>,
}

impl std::fmt::Debug for DocumentEditor<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentEditor")
            .field("collection_changed", &self.collection_changed)
            .field("parts_changed", &self.parts_changed)
            .field("requirements_changed", &self.requirements_changed)
            .finish_non_exhaustive()
    }
}

impl DocumentEditor<'_, '_> {
    /// Creates images and other objects for the methods of the editor.
    /// Pages, forms and the rest of a document cannot be added with it.
    pub fn builder(&mut self) -> &mut DocumentBuilder {
        &mut self.builder
    }

    /// Supplies random numbers for encrypted documents instead of those of
    /// the operating system.
    pub fn set_random(&mut self, random: Random) -> &mut Self {
        self.random = Some(random);
        self
    }

    /// The identifier in the builder that stands for an object of the file.
    fn placeholder(&mut self, object: ObjectId) -> ObjectId {
        if let Some(id) = self.known.get(&object) {
            return *id;
        }
        let id = self.builder.reserve();
        self.known.insert(object, id);
        self.existing.insert(id, object);
        id
    }

    /// A value of the file with the references of the builder.
    fn adopt(&mut self, object: &Object) -> Object {
        match object {
            Object::Reference(id) => Object::Reference(self.placeholder(*id)),
            Object::Array(items) => Object::Array(items.iter().map(|o| self.adopt(o)).collect()),
            Object::Dictionary(d) => self.adopt_dictionary(d, &[]).into(),
            other => other.clone(),
        }
    }

    fn adopt_dictionary(&mut self, dict: &Dictionary, without: &[&str]) -> Dictionary {
        let mut out = Dictionary::new();
        for (key, value) in dict.iter().filter(|(key, _)| !without.iter().any(|w| **key == **w)) {
            out.insert(key.clone(), self.adopt(value));
        }
        out
    }

    /// The new version of a dictionary, given by its identifier in the
    /// builder.
    fn dictionary(&mut self, id: ObjectId) -> Result<&mut Dictionary> {
        if self.builder.object(id).is_none()
            && let Some(object) = self.existing.get(&id)
        {
            let dict = self.document.file().get_dictionary(*object)?;
            let dict = self.adopt_dictionary(&dict, &[]);
            self.builder.set_object(id, dict)?;
        }
        self.builder.object_dictionary(id)
    }

    // ----- Attached files and collections -----------------------------------

    /// Reads the attachments and the collection into the builder.
    fn files(&mut self) -> Result<&mut ExistingFiles> {
        if self.files.is_none() {
            let files = self.read_files()?;
            self.files = Some(files);
        }
        self.files.as_mut().ok_or_else(|| err("the attachments were not read"))
    }

    fn read_files(&mut self) -> Result<ExistingFiles> {
        if !self.builder.files.attached.is_empty() || self.builder.collections.is_used() {
            return Err(err("attach files and set the collection with the methods of the editor"));
        }
        let document = self.document;
        let mut attached = BTreeMap::new();
        let mut names = BTreeMap::new();
        for (key, value) in document.name_tree(NameTree::EmbeddedFiles)? {
            let entry = document.file_entry(&value)?;
            if entry.relationship == Relationship::EncryptedPayload {
                return Err(err("an unencrypted wrapper document has no other attachments or collection (7.6.7)"));
            }
            let id = FileId(match self.adopt(&value) {
                Object::Reference(id) => id,
                direct => self.builder.add_object(direct),
            });
            if !self.builder.files.added.iter().any(|(other, _)| *other == id) {
                self.builder.files.added.push((id, entry.stream.is_none() || entry.modified.is_some()));
            }
            names.insert(read_text_string(&key), id);
            if attached.insert(key, id).is_some() {
                return Err(err("two attachments of the document have the same name (7.9.6)"));
            }
        }
        let mut files = ExistingFiles { attached, values: BTreeMap::new(), folder_values: BTreeMap::new() };
        self.builder.files.attached.clone_from(&files.attached);
        if let Some(info) = document.collection()? {
            let kinds = |items: &BTreeMap<String, CollectionItem>| -> Kinds {
                items.iter().filter_map(|(key, i)| Some((key.clone(), Some(i.value.as_ref()?.kind())))).collect()
            };
            for file in &info.files {
                files.values.extend(names.get(&file.key).map(|id| (*id, kinds(&file.items))));
            }
            for (index, folder) in info.folders.iter().enumerate() {
                files.folder_values.insert(index, kinds(&folder.items));
                let node = FolderNode {
                    parent: folder.parent,
                    folder: Folder::new(folder.name.clone()),
                    number: folder.number,
                    id: Some(self.placeholder(folder.id)),
                    entries: self.adopt_dictionary(&folder.dict, &FOLDER_KEYS),
                    removed: false,
                };
                self.builder.collections.folders.push(node);
            }
            self.builder.collections.collection = Some(self.read_collection(&info, &names));
        }
        Ok(files)
    }

    fn read_collection(&mut self, info: &CollectionInfo, names: &BTreeMap<String, FileId>) -> Collection {
        let mut collection = Collection::new().with_view(info.view.clone());
        for (key, field) in &info.fields {
            collection = collection.with_field(key.clone(), field.clone());
        }
        for (key, ascending) in &info.sort {
            collection = collection.sorted_by(key.clone(), *ascending);
        }
        if let Some(colors) = info.colors {
            collection = collection.with_colors(colors);
        }
        if let Some(split) = info.split {
            collection = collection.with_split(split);
        }
        if let Some(file) = info.initial.as_ref().and_then(|name| names.get(name)) {
            collection = collection.with_initial_file(*file);
        }
        collection.other = self.adopt_dictionary(&info.dict, &COLLECTION_KEYS);
        if let (CollectionView::Navigator(layouts), Some(navigator)) = (&info.view, info.dict.get("Navigator")) {
            collection.navigator = Some((layouts.clone(), self.adopt(navigator)));
        }
        collection
    }

    /// Adds a file to the document. By itself it is not visible anywhere;
    /// see [`DocumentBuilder::add_file`].
    pub fn add_file(&mut self, file: &AttachedFile) -> Result<FileId> {
        self.builder.add_file(file)
    }

    /// The name in the list of attachments, as it is stored.
    fn key(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        self.files()?;
        for key in self.builder.files.attached.keys() {
            if read_text_string(key) == name {
                return Ok(Some(key.clone()));
            }
        }
        Ok(None)
    }

    fn existing_key(&mut self, name: &str) -> Result<Vec<u8>> {
        self.key(name)?.ok_or_else(|| err(format!("the document has no attachment {name:?}")))
    }

    /// The attached file with this name in the list of attachments; see
    /// [`Document::attachments`].
    pub fn attachment(&mut self, name: &str) -> Result<FileId> {
        let key = self.existing_key(name)?;
        self.builder.files.attached.get(&key).copied().ok_or_else(|| err("the attachment does not exist"))
    }

    /// Lists a file among the attachments of the document (7.11.4). `name`
    /// identifies it there and shall be unique.
    pub fn attach_file(&mut self, name: &str, file: FileId) -> Result<()> {
        if self.key(name)?.is_some() {
            return Err(err(format!("there are two attachments with the name '{name}' (7.9.6)")));
        }
        if self.builder.files.attached.values().any(|other| *other == file) {
            // Under another name too.
            self.insert_attachment(name, file);
            return Ok(());
        }
        self.builder.attach_file(name, file)
    }

    fn insert_attachment(&mut self, name: &str, file: FileId) {
        let key = encode_text_string(name).as_bytes().to_vec();
        self.builder.files.attached.insert(key, file);
    }

    /// Lists a new file in a folder of the collection; see
    /// [`DocumentBuilder::attach_file_in`].
    pub fn attach_file_in(&mut self, folder: FolderId, file: FileId) -> Result<()> {
        self.files()?;
        if self.builder.files.attached.values().any(|other| *other == file) {
            return Err(err("the file is attached already; see DocumentEditor::move_file"));
        }
        self.builder.attach_file_in(folder, file)
    }

    /// Removes a file from the list of attachments. If something else
    /// refers to it, such as an annotation, then it is still there.
    pub fn remove_attachment(&mut self, name: &str) -> Result<()> {
        let key = self.existing_key(name)?;
        let file = self.builder.files.attached.remove(&key);
        let still = self.builder.files.attached.values().any(|other| Some(*other) == file);
        if let Some(collection) = &mut self.builder.collections.collection
            && collection.initial().is_some()
            && collection.initial() == file
        {
            self.collection_changed = true;
            if !still {
                *collection = std::mem::take(collection).without_initial_file();
            }
        }
        Ok(())
    }

    /// Moves an attached file to a folder of the collection, or with `None`
    /// out of all folders, and returns its new name in the list of
    /// attachments. Actions that refer to the old name (12.6.4.4) are not
    /// changed.
    pub fn move_file(&mut self, name: &str, folder: Option<FolderId>) -> Result<String> {
        let key = self.existing_key(name)?;
        let own = split_folder(name).map_or(name, |(_, own)| own);
        let moved = match folder {
            None => own.to_owned(),
            Some(_) if !crate::collection::is_file_name(own) => {
                return Err(err(format!("{own:?} is not a valid name for a file in a folder (12.3.5.2)")));
            }
            Some(folder) => format!("<{}>{own}", self.builder.collections.folder(folder)?.number),
        };
        if moved == name {
            return Ok(moved);
        }
        if self.key(&moved)?.is_some() {
            return Err(err(format!("there are two attachments with the name '{moved}' (7.9.6)")));
        }
        if let Some(file) = self.builder.files.attached.remove(&key) {
            let initial = self.builder.collections.collection.as_ref().and_then(Collection::initial);
            self.collection_changed |= initial == Some(file);
            self.insert_attachment(&moved, file);
        }
        Ok(moved)
    }

    /// Replaces the values that a file has for the fields of the collection.
    pub fn set_items<K: Into<String>, V: Into<CollectionItem>>(
        &mut self,
        file: FileId,
        items: impl IntoIterator<Item = (K, V)>,
    ) -> Result<()> {
        self.files()?.values.remove(&file);
        self.builder.file(file)?;
        let items: Vec<(String, CollectionItem)> = items.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
        let values = self.builder.add_collection_items(&items)?;
        let dict = self.dictionary(file.0)?;
        match values {
            Some(values) => dict.set("CI", values),
            None => drop(dict.remove(b"CI")),
        }
        Ok(())
    }

    /// The collection as it is now, to change it and set it again. `None` if
    /// the document has none.
    pub fn collection(&mut self) -> Result<Option<Collection>> {
        self.files()?;
        Ok(self.builder.collections.collection.clone())
    }

    /// Replaces the collection, except its folders. Fails at the end if a
    /// file or folder has a value for a field that the collection does not
    /// have; see [`DocumentEditor::set_items`] and
    /// [`DocumentEditor::set_folder`].
    pub fn set_collection(&mut self, collection: Collection) -> Result<()> {
        self.files()?;
        self.builder.set_collection(collection)?;
        self.collection_changed = true;
        Ok(())
    }

    /// Removes the collection with its folders. The files are still attached;
    /// the names of those in folders still begin with the number of the
    /// folder unless they are moved before.
    pub fn remove_collection(&mut self) -> Result<()> {
        self.files()?;
        self.builder.collections.collection = None;
        self.builder.collections.folders.clear();
        self.collection_changed = true;
        Ok(())
    }

    /// The folder that contains all others, if there are folders.
    pub fn root_folder(&mut self) -> Result<Option<FolderId>> {
        self.files()?;
        Ok((!self.builder.collections.folders.is_empty()).then_some(FolderId(0)))
    }

    /// The folder with this number; see
    /// [`FolderInfo::number`](crate::FolderInfo::number).
    pub fn folder(&mut self, number: i64) -> Result<FolderId> {
        self.files()?;
        let found = self.builder.collections.folders.iter().position(|f| f.number == number && !f.removed);
        found.map(FolderId).ok_or_else(|| err(format!("the collection has no folder with the number {number}")))
    }

    /// Adds a folder; see [`DocumentBuilder::add_folder`]. If the collection
    /// has no folders, then the first one is the root, without a parent.
    pub fn add_folder(&mut self, parent: impl Into<Option<FolderId>>, folder: Folder) -> Result<FolderId> {
        self.files()?;
        self.folders_changed = true;
        self.builder.add_folder(parent.into(), folder)
    }

    /// Replaces the name and all other properties of a folder, but not its
    /// place and what it contains.
    pub fn set_folder(&mut self, id: FolderId, folder: Folder) -> Result<()> {
        self.files()?.folder_values.remove(&id.0);
        self.builder.check_folder(&folder)?;
        let node = self.builder.collections.folder_mut(id)?;
        node.entries = Dictionary::new();
        node.folder = folder;
        self.folders_changed = true;
        Ok(())
    }

    /// Renames a folder.
    pub fn rename_folder(&mut self, id: FolderId, name: &str) -> Result<()> {
        self.files()?;
        self.builder.check_folder(&Folder::new(name))?;
        name.clone_into(&mut self.builder.collections.folder_mut(id)?.folder.name);
        self.folders_changed = true;
        Ok(())
    }

    /// Moves a folder with all its contents into another one.
    pub fn move_folder(&mut self, id: FolderId, parent: FolderId) -> Result<()> {
        self.files()?;
        let collections = &mut self.builder.collections;
        collections.folder(id)?;
        collections.folder(parent)?;
        let mut above = Some(parent.0);
        while let Some(index) = above {
            if index == id.0 {
                return Err(err("a folder cannot be moved into itself (12.3.5.2)"));
            }
            above = collections.folders[index].parent;
        }
        collections.folder_mut(id)?.parent = Some(parent.0);
        self.folders_changed = true;
        Ok(())
    }

    /// Removes an empty folder, but not the one that contains all others.
    pub fn remove_folder(&mut self, id: FolderId) -> Result<()> {
        self.files()?;
        let number = self.builder.collections.folder(id)?.number;
        let folders = &self.builder.collections.folders;
        let mut used = folders.iter().any(|f| f.parent == Some(id.0) && !f.removed);
        for key in self.builder.files.attached.keys() {
            used |= split_folder(&read_text_string(key)).is_some_and(|(n, _)| n == number);
        }
        if used || id.0 == 0 {
            return Err(err("only empty folders can be removed, and not the one that contains all others"));
        }
        self.builder.collections.folder_mut(id)?.removed = true;
        self.files()?.folder_values.remove(&id.0);
        self.folders_changed = true;
        Ok(())
    }

    /// Writes the attachments and the collection.
    fn write_files(&mut self, catalog: &mut Dictionary) -> Result<()> {
        let Some(files) = self.files.take() else {
            if !self.builder.files.attached.is_empty() || self.builder.collections.is_used() {
                return Err(err("attach files and set the collection with the methods of the editor"));
            }
            return Ok(());
        };
        let attached = self.builder.files.attached.clone();
        let files_changed = attached != files.attached;
        let collections = &mut self.builder.collections;
        let in_folders = files_changed && !collections.folders.is_empty();
        if self.collection_changed || self.folders_changed || in_folders || !collections.values.is_empty() {
            if self.collection_changed && collections.collection.is_some() {
                let still: BTreeSet<FileId> = attached.values().copied().collect();
                let values = files.values.into_iter().filter(|(file, _)| still.contains(file)).map(|(_, v)| v);
                collections.values.extend(values.chain(files.folder_values.into_values()).flatten());
            }
            let mut written = Dictionary::new();
            self.builder.write_collection(&mut written)?;
            match written.remove(b"Collection") {
                None => drop(catalog.remove(b"Collection")),
                Some(new) if self.collection_changed => catalog.set("Collection", new),
                Some(new) => {
                    // Only the folders are different.
                    let folders = new.as_dictionary().and_then(|d| d.get("Folders")).cloned();
                    let mut dict = self.entry(catalog, "Collection")?.unwrap_or_default();
                    if let Some(folders) = folders {
                        dict.set("Folders", folders);
                    }
                    catalog.set("Collection", dict);
                }
            }
        }
        if files_changed {
            let mut names = self.entry(catalog, "Names")?.unwrap_or_default();
            names.remove(b"EmbeddedFiles");
            if !attached.is_empty() {
                let entry = |(key, file): (Vec<u8>, FileId)| (PdfString::literal(key).into(), file.0.into());
                let entries = attached.into_iter().map(entry).collect();
                let builder = &mut self.builder;
                let tree = build_tree(entries, false, &mut |d| builder.add_object(d));
                names.set("EmbeddedFiles", self.builder.add_object(tree));
            }
            catalog.set("Names", names);
        }
        Ok(())
    }

    /// A dictionary in the catalog, with the references of the builder.
    fn entry(&mut self, catalog: &Dictionary, key: &str) -> Result<Option<Dictionary>> {
        match catalog.get(key) {
            None | Some(Object::Null) => Ok(None),
            Some(Object::Dictionary(d)) => Ok(Some(d.clone())),
            Some(Object::Reference(id)) => {
                let object = self.existing.get(id).copied().unwrap_or(*id);
                let dict = self.document.file().get_dictionary(object)?;
                Ok(Some(self.adopt_dictionary(&dict, &[])))
            }
            Some(_) => Err(err(format!("{key} of the catalog shall be a dictionary (Table 29)"))),
        }
    }

    // ----- Viewports --------------------------------------------------------

    /// Replaces the regions of a page, counted from 0, that have their own
    /// scale (12.9.1); later ones are in front of earlier ones.
    /// [`Document::viewports`] returns the current ones.
    pub fn set_viewports(&mut self, page: usize, viewports: &[Viewport]) -> Result<()> {
        let page = self.pages.get(page).ok_or_else(|| err(format!("the document has no page {page}")))?.id;
        let mut written = Dictionary::new();
        self.builder.write_viewports(viewports, &mut written)?;
        let id = self.placeholder(page);
        let dict = self.dictionary(id)?;
        match written.remove(b"VP") {
            Some(list) => dict.set("VP", list),
            None => drop(dict.remove(b"VP")),
        }
        Ok(())
    }

    // ----- Document parts ---------------------------------------------------

    /// Removes all document parts, so that others can be added.
    pub fn clear_parts(&mut self) -> &mut Self {
        let existing = std::mem::take(&mut self.builder.parts.existing);
        self.builder.parts = Parts::default();
        self.builder.parts.existing = existing;
        self.parts_changed = true;
        self
    }

    /// An existing document part, to add it again with
    /// [`DocumentEditor::add_part`]: with the same pages, metadata and
    /// associated files. New entries replace those with the same names.
    /// Actions that lead to the part stay valid.
    pub fn part(&mut self, info: &PartInfo) -> Result<DocumentPart> {
        let id = self.placeholder(info.id);
        self.builder.parts.existing.insert(id);
        let mut entries = self.adopt_dictionary(&info.dict, &PART_KEYS);
        if entries.contains_key("DPM") {
            let metadata = self.adopt_dictionary(&info.metadata, &[]);
            entries.set("DPM", metadata);
        }
        if let Some(files) = info.dict.get("AF") {
            let files = self.document.file().resolve(files)?;
            entries.set("AF", self.adopt(&files));
        }
        let mut part = if info.is_group { DocumentPart::group() } else { DocumentPart::pages(info.pages.clone()) };
        part.existing = Some((id, entries));
        Ok(part)
    }

    /// Adds a document part; see [`DocumentBuilder::add_part`]. The new parts
    /// take the place of all existing ones, which
    /// [`DocumentEditor::clear_parts`] removes first.
    pub fn add_part(&mut self, parent: Option<PartId>, part: DocumentPart) -> Result<PartId> {
        if !self.parts_changed && self.document.catalog().contains_key("DPartRoot") {
            return Err(err("the document has parts; remove them with clear_parts, and add them again"));
        }
        self.parts_changed = true;
        self.builder.add_part(parent, part)
    }

    /// Names the levels of the new document parts; see
    /// [`DocumentBuilder::set_part_level_names`].
    pub fn set_part_level_names<S: Into<String>>(&mut self, names: impl IntoIterator<Item = S>) -> &mut Self {
        self.builder.set_part_level_names(names);
        self
    }

    /// States on which level the new parts are separate documents; see
    /// [`DocumentBuilder::set_record_level`].
    pub fn set_record_level(&mut self, level: usize) -> &mut Self {
        self.builder.set_record_level(level);
        self
    }

    fn write_parts(&mut self, catalog: &mut Dictionary) -> Result<()> {
        if !self.parts_changed {
            if self.builder.parts.is_used() {
                return Err(err("levels of document parts were given, but there are no new parts"));
            }
            return Ok(());
        }
        catalog.remove(b"DPartRoot");
        let objects: Vec<ObjectId> = self.pages.iter().map(|p| p.id).collect();
        let ids: Vec<ObjectId> = objects.into_iter().map(|id| self.placeholder(id)).collect();
        let (structure, known) = (Resolved::default(), crate::action::Known::default());
        let owners =
            self.builder.write_parts(Targets { pages: &ids, structure: &structure, known: &known }, catalog)?;
        for (index, id) in ids.into_iter().enumerate() {
            let before = self.pages[index].dict.get("DPart").cloned();
            match owners.get(index) {
                None if before.is_some() => drop(self.dictionary(id)?.remove(b"DPart")),
                Some(owner) => {
                    let before = before.and_then(|o| self.known.get(&o.as_reference()?));
                    if before != Some(owner) {
                        self.dictionary(id)?.set("DPart", *owner);
                    }
                }
                None => {}
            }
        }
        Ok(())
    }

    // ----- Requirements -----------------------------------------------------

    /// The requirements as they are now, with all their entries.
    pub fn requirements(&mut self) -> Result<Vec<Requirement>> {
        if self.requirements_changed {
            return Ok(self.builder.requirements.clone());
        }
        let mut out = Vec::new();
        for info in self.document.requirements()? {
            let mut dict = self.adopt_dictionary(&info.dict, &[]);
            if let Some(handlers) = info.dict.get("RH") {
                // Direct, so that others can be added.
                let handlers = self.document.file().resolve(handlers)?;
                dict.set("RH", self.adopt(&handlers));
            }
            out.push(Requirement::existing(info, dict));
        }
        Ok(out)
    }

    /// Replaces all requirements (12.11).
    pub fn set_requirements(&mut self, requirements: impl IntoIterator<Item = Requirement>) -> Result<()> {
        self.builder.requirements.clear();
        self.requirements_changed = true;
        requirements.into_iter().try_for_each(|r| self.builder.add_requirement(r).map(drop))
    }

    fn write_requirements(&mut self, catalog: &mut Dictionary) -> Result<()> {
        if !self.requirements_changed {
            if !self.builder.requirements.is_empty() {
                return Err(err("add requirements with DocumentEditor::set_requirements"));
            }
            return Ok(());
        }
        let wrapper = self.document.encrypted_payload()?.is_some();
        if let Some(unfit) = self.builder.requirements.iter().find(|r| wrapper && r.is_unfit_for_wrapper()) {
            let name = unfit.name();
            return Err(err(format!("an unencrypted wrapper document should not require {name} (Table 275)")));
        }
        let scripts = self.document.name_tree(NameTree::Scripts)?;
        let scripts: BTreeSet<Vec<u8>> = scripts.into_iter().map(|(name, _)| name).collect();
        catalog.remove(b"Requirements");
        self.builder.write_requirements(catalog, &|name| scripts.contains(name))
    }

    /// Writes the document with the changes as an incremental update.
    pub fn finish(mut self) -> Result<Vec<u8>> {
        let file = self.document.file();
        if self.builder.has_pages() {
            return Err(err("pages cannot be added with the editor; see Document::insert_pages"));
        }
        self.write_stamps()?;
        let before = self.adopt_dictionary(self.document.catalog(), &[]);
        let mut catalog = before.clone();
        self.write_files(&mut catalog)?;
        self.write_parts(&mut catalog)?;
        self.write_requirements(&mut catalog)?;
        if self.builder.version() > self.document.version() {
            catalog.set("Version", Name::new(self.builder.version().to_string().into_bytes())?);
        }
        if catalog != before {
            let id = self.placeholder(self.document.catalog_id());
            self.builder.set_object(id, catalog)?;
        }
        if self.existing.keys().all(|id| self.builder.object(*id).is_none()) {
            return Ok(file.input().to_vec());
        }
        let mut update = IncrementalUpdate::new(file);
        if let Some(random) = self.random.take() {
            update.set_random(random);
        }
        self.builder.copy_all(&[], &self.existing, &mut update)?;
        update.write()
    }
}
