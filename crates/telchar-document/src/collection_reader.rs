//! Reading and checking collections (ISO 32000-2 12.3.5, 7.11.6), navigators
//! (12.3.6) and unencrypted wrapper documents (7.6.7).

use crate::attachment::{FileEntry, Relationship};
use crate::collection::{
    CollectionColors, CollectionField, CollectionFieldKind, CollectionItem, CollectionLayout, CollectionSplit,
    CollectionValue, CollectionView, is_file_name, is_filter_version, normalize_case, split_folder,
};
use crate::navigation::walk_unsorted;
use crate::presentation_check::is_thumbnail;
use crate::reader::Document;
use crate::structure::err;
use crate::tags::Push;
use telchar_file::PdfFile;
use telchar_syntax::{Dictionary, Object, ObjectId, PdfDate, Result, decode_text_string};
use std::collections::{BTreeMap, BTreeSet};

/// The collection of an existing document.
#[derive(Debug, Clone, PartialEq)]
pub struct CollectionInfo {
    /// The fields with their keys, in the order in which they are shown.
    pub fields: Vec<(String, CollectionField)>,
    /// How the files are shown at first.
    pub view: CollectionView,
    /// The name in the list of attachments of the file that is shown at
    /// first; `None` for the document itself. If it does not exist, viewers
    /// show the first file.
    pub initial: Option<String>,
    /// The keys of the fields by which the files are sorted, and whether in
    /// ascending order.
    pub sort: Vec<(String, bool)>,
    /// The suggested colours.
    pub colors: Option<CollectionColors>,
    /// How the window is split.
    pub split: Option<CollectionSplit>,
    /// The folders, the root first and each one before its children. Empty
    /// if the collection has no folders.
    pub folders: Vec<FolderInfo>,
    /// The files, in the order of their names in the list of attachments.
    pub files: Vec<CollectionFile>,
    /// The collection dictionary.
    pub dict: Dictionary,
}

/// A folder of an existing collection.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderInfo {
    /// The folder dictionary.
    pub id: ObjectId,
    /// The number that connects files with the folder (`ID`).
    pub number: i64,
    /// The name. Never use it as a path without checks.
    pub name: String,
    /// The index of the parent in [`CollectionInfo::folders`].
    pub parent: Option<usize>,
    /// The values of the fields.
    pub items: BTreeMap<String, CollectionItem>,
    /// The dictionary.
    pub dict: Dictionary,
}

/// A file of an existing collection.
#[derive(Debug, Clone, PartialEq)]
pub struct CollectionFile {
    /// The name in the list of attachments, see
    /// [`Document::attachments`].
    pub key: String,
    /// The index in [`CollectionInfo::folders`]; `None` if there are no
    /// folders.
    pub folder: Option<usize>,
    /// The file.
    pub file: FileEntry,
    /// The values of the fields.
    pub items: BTreeMap<String, CollectionItem>,
}

/// The encrypted document in an unencrypted wrapper document (7.6.7).
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadInfo {
    /// The cryptographic filter that is needed to open it.
    pub filter: String,
    /// The version of the filter.
    pub version: Option<String>,
    /// The file, see [`Document::file_data`].
    pub file: FileEntry,
}

impl Document<'_> {
    /// The collection (12.3.5), or `None` if the document has none.
    pub fn collection(&self) -> Result<Option<CollectionInfo>> {
        self.read_collection(&mut |_, _| {})
    }

    /// The encrypted document that should be shown instead of this one
    /// (7.6.7), if this is an unencrypted wrapper document.
    pub fn encrypted_payload(&self) -> Result<Option<PayloadInfo>> {
        let found = self.attachments()?.into_iter().find(|(_, f)| f.relationship == Relationship::EncryptedPayload);
        let Some((_, file)) = found else { return Ok(None) };
        let specification = file.id.map(|id| self.file().get_dictionary(id)).transpose()?.unwrap_or_default();
        let payload = self.resolved_dictionary(&specification, "EP")?;
        let payload =
            payload.ok_or_else(|| err("the file specification of an encrypted payload has no EP (Table 43)"))?;
        let name = |key: &str| match payload.get(key).map(|o| self.file().resolve(o)).transpose()? {
            Some(Object::Name(n)) => Ok(Some(String::from_utf8_lossy(n.as_bytes()).into_owned())),
            None | Some(Object::Null) => Ok(None),
            Some(_) => Err(err(format!("{key} of an encrypted payload shall be a name (Table 28)"))),
        };
        let filter = name("Subtype")?.ok_or_else(|| err("an encrypted payload shall have a Subtype (Table 28)"))?;
        Ok(Some(PayloadInfo { filter, version: name("Version")?, file }))
    }

    fn value_of(&self, dict: &Dictionary, key: &str) -> Result<Object> {
        dict.get(key).map_or(Ok(Object::Null), |o| self.file().resolve(o))
    }

    fn text_of(&self, dict: &Dictionary, key: &str) -> Result<Option<String>> {
        match self.value_of(dict, key)? {
            Object::String(s) => Ok(Some(decode_text_string(s.as_bytes())?.text)),
            _ => Ok(None),
        }
    }

    fn read_collection(&self, push: &mut Push<'_>) -> Result<Option<CollectionInfo>> {
        let Some(dict) = self.resolved_dictionary(self.catalog(), "Collection")? else { return Ok(None) };
        check_type(&dict, "Collection", push);
        let fields = self.read_schema(&dict, push)?;
        let view = self.read_view(&dict, push)?;
        let initial = match self.value_of(&dict, "D")? {
            Object::Null => None,
            Object::String(s) => Some(decode_text_string(s.as_bytes())?.text),
            _ => {
                push("12.3.5.1", "D of the collection shall be a string (Table 153)".into());
                None
            }
        };
        let sort = self.read_sort(&dict, &fields, push)?;
        let colors = self.read_colors(&dict, push)?;
        let split = self.read_split(&dict, push)?;
        let folders = self.read_folders(&dict, &fields, push)?;
        let files = self.read_collection_files(&fields, &folders, push)?;
        Ok(Some(CollectionInfo { fields, view, initial, sort, colors, split, folders, files, dict }))
    }

    fn read_schema(&self, dict: &Dictionary, push: &mut Push<'_>) -> Result<Vec<(String, CollectionField)>> {
        let Some(schema) = self.resolved_dictionary(dict, "Schema")? else { return Ok(Vec::new()) };
        check_type(&schema, "CollectionSchema", push);
        let mut fields = Vec::new();
        for (key, value) in schema.iter().filter(|(k, _)| **k != "Type") {
            let key = String::from_utf8_lossy(key.as_bytes()).into_owned();
            let mut report = |message: &str| push("12.3.5.1", format!("collection field {key}: {message} (Table 155)"));
            let Object::Dictionary(field) = self.file().resolve(value)? else {
                report("a field shall be a dictionary");
                continue;
            };
            if field.contains_key("Type") && !field.has_type("CollectionField") {
                report("Type shall be CollectionField");
            }
            let subtype = self.value_of(&field, "Subtype")?;
            let kind = CollectionFieldKind::ALL.iter().find(|(n, _)| subtype.as_name().is_some_and(|s| s == n));
            let Some(&(_, kind)) = kind else {
                report("Subtype shall be one of the kinds of fields");
                continue;
            };
            let name = self.text_of(&field, "N")?;
            if name.is_none() {
                report("N shall be a text string");
            }
            let order = self.value_of(&field, "O")?;
            if order != Object::Null && order.as_integer().is_none() {
                report("O shall be an integer");
            }
            let mut flag = |entry: &str, default| match self.value_of(&field, entry)? {
                Object::Boolean(v) => Ok::<_, telchar_syntax::Error>(v),
                Object::Null => Ok(default),
                _ => {
                    report("V and E shall be booleans");
                    Ok(default)
                }
            };
            let (visible, editable) = (flag("V", true)?, flag("E", false)?);
            let name = name.unwrap_or_else(|| key.clone());
            fields.push((order.as_integer(), key, CollectionField { kind, name, visible, editable }));
        }
        // Fields without an order follow the others.
        fields.sort_by_key(|(order, ..)| order.unwrap_or(i64::MAX));
        Ok(fields.into_iter().map(|(_, key, field)| (key, field)).collect())
    }

    fn read_view(&self, dict: &Dictionary, push: &mut Push<'_>) -> Result<CollectionView> {
        let navigator = self.resolved_dictionary(dict, "Navigator")?;
        let mut layouts = Vec::new();
        if let Some(navigator) = &navigator {
            if dict.get_reference("Navigator").is_none() {
                push("12.3.6", "Navigator shall be an indirect reference (Table 153)".into());
            }
            check_type(navigator, "Navigator", push);
            let names = match self.value_of(navigator, "Layout")? {
                Object::Array(names) => names,
                name => vec![name],
            };
            for name in names {
                let name = self.file().resolve(&name)?;
                let name = name.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
                layouts.extend(name.map(|n| CollectionLayout::from_name(&n)));
            }
            if matches!(layouts.last(), None | Some(CollectionLayout::Custom(_))) {
                push("12.3.6", "Layout shall end with one of the layouts of Table 160".into());
            }
        }
        let view = self.value_of(dict, "View")?;
        Ok(match view.as_name().map(|n| n.as_bytes()) {
            Some(b"D") => CollectionView::Details,
            Some(b"T") => CollectionView::Tiles,
            Some(b"H") => CollectionView::Hidden,
            Some(b"C") => {
                if navigator.is_none() {
                    push("12.3.5.1", "a collection with the View C shall have a Navigator (Table 153)".into());
                }
                CollectionView::Navigator(layouts)
            }
            other => {
                if other.is_some() || view != Object::Null {
                    push("12.3.5.1", "View shall be D, T, H or C (Table 153)".into());
                }
                CollectionView::Details
            }
        })
    }

    fn read_sort(
        &self,
        dict: &Dictionary,
        fields: &[(String, CollectionField)],
        push: &mut Push<'_>,
    ) -> Result<Vec<(String, bool)>> {
        let Some(sort) = self.resolved_dictionary(dict, "Sort")? else { return Ok(Vec::new()) };
        check_type(&sort, "CollectionSort", push);
        let mut report = |message: String| push("12.3.5.1", format!("{message} (Table 156)"));
        let (keys, one) = match self.value_of(&sort, "S")? {
            Object::Array(keys) => (keys, false),
            key => (vec![key], true),
        };
        let orders = match self.value_of(&sort, "A")? {
            Object::Null => Vec::new(),
            Object::Boolean(order) if one => vec![order.into()],
            // One value for all of them.
            Object::Boolean(order) => vec![order.into(); keys.len()],
            Object::Array(orders) => orders,
            _ => {
                report("A of the sort dictionary shall be a boolean or an array".into());
                Vec::new()
            }
        };
        let mut out = Vec::new();
        for (index, key) in keys.iter().enumerate() {
            let key = self.file().resolve(key)?;
            let Some(key) = key.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()) else {
                report("S of the sort dictionary shall be a name or an array of names".into());
                continue;
            };
            if !fields.iter().any(|(k, _)| *k == key) {
                report(format!("the collection is sorted by {key:?}, which is not a field"));
            }
            let ascending = match orders.get(index).map(|o| self.file().resolve(o)).transpose()? {
                None => true,
                Some(Object::Boolean(ascending)) => ascending,
                Some(_) => {
                    report("A of the sort dictionary shall contain booleans".into());
                    true
                }
            };
            out.push((key, ascending));
        }
        Ok(out)
    }

    fn read_colors(&self, dict: &Dictionary, push: &mut Push<'_>) -> Result<Option<CollectionColors>> {
        let Some(colors) = self.resolved_dictionary(dict, "Colors")? else { return Ok(None) };
        check_type(&colors, "CollectionColors", push);
        let mut values = [None; 5];
        for (key, out) in CollectionColors::KEYS.into_iter().zip(&mut values) {
            let value = self.value_of(&colors, key)?;
            if value == Object::Null {
                continue;
            }
            let mut color = Vec::new();
            for component in value.as_array().unwrap_or_default() {
                color.extend(self.file().resolve(component)?.as_number().filter(|v| (0.0..=1.0).contains(v)));
            }
            match <[f64; 3]>::try_from(color) {
                Ok(color) if value.as_array().is_some_and(|a| a.len() == 3) => *out = Some(color),
                _ => push("12.3.5.1", format!("{key} shall be three numbers from 0 to 1 (Table 157)")),
            }
        }
        Ok(Some(CollectionColors::from_values(values)))
    }

    fn read_split(&self, dict: &Dictionary, push: &mut Push<'_>) -> Result<Option<CollectionSplit>> {
        let Some(split) = self.resolved_dictionary(dict, "Split")? else { return Ok(None) };
        check_type(&split, "CollectionSplit", push);
        let position = match self.value_of(&split, "Position")? {
            Object::Null => None,
            value => {
                let position = value.as_number().filter(|p| (0.0..=100.0).contains(p));
                if position.is_none() {
                    push("12.3.5.1", "Position shall be a number from 0 to 100 (Table 158)".into());
                }
                position
            }
        };
        let direction = self.value_of(&split, "Direction")?;
        Ok(match direction.as_name().map(|n| n.as_bytes()) {
            Some(b"H") => Some(CollectionSplit::Horizontal(position)),
            Some(b"V") => Some(CollectionSplit::Vertical(position)),
            Some(b"N") => Some(CollectionSplit::Unsplit),
            _ => {
                if direction != Object::Null {
                    push("12.3.5.1", "Direction shall be H, V or N (Table 158)".into());
                }
                None
            }
        })
    }

    /// The values of a file or folder (Tables 46 and 47).
    fn read_items(
        &self,
        owner: &Dictionary,
        what: &str,
        fields: &[(String, CollectionField)],
        push: &mut Push<'_>,
    ) -> Result<BTreeMap<String, CollectionItem>> {
        let Some(dict) = self.resolved_dictionary(owner, "CI")? else { return Ok(BTreeMap::new()) };
        check_type(&dict, "CollectionItem", push);
        let mut report = |message: String| push("7.11.6", format!("{what}: {message}"));
        let mut out = BTreeMap::new();
        for (key, value) in dict.iter().filter(|(k, _)| **k != "Type") {
            let key = String::from_utf8_lossy(key.as_bytes()).into_owned();
            let kind = fields.iter().find(|(k, _)| *k == key).map(|(_, field)| field.kind);
            let mut value = self.file().resolve(value)?;
            let mut prefix = None;
            if let Object::Dictionary(item) = &value {
                if item.contains_key("Type") && !item.has_type("CollectionSubitem") {
                    report(format!("the Type of the item {key} shall be CollectionSubitem (Table 47)"));
                }
                prefix = self.text_of(item, "P")?;
                value = self.value_of(item, "D")?;
            }
            let value = match value {
                Object::Null => None,
                Object::Integer(v) => Some(CollectionValue::Integer(v)),
                Object::Real(v) => Some(CollectionValue::Real(v)),
                Object::String(s) => {
                    let text = decode_text_string(s.as_bytes())?.text;
                    let date = PdfDate::parse(&text).ok().filter(|_| kind == Some(CollectionFieldKind::Date));
                    Some(date.map_or(CollectionValue::Text(text), CollectionValue::Date))
                }
                _ => {
                    report(format!("the item {key} shall be a string, a number or a dictionary (Table 46)"));
                    continue;
                }
            };
            // The other kinds of fields show properties of the file.
            let typed = [CollectionFieldKind::Text, CollectionFieldKind::Date, CollectionFieldKind::Number];
            if let (Some(kind), Some(value)) = (kind.filter(|k| typed.contains(k)), &value)
                && value.kind() != kind
            {
                report(format!("the item {key} has another type than its field (Table 46)"));
            }
            out.insert(key, CollectionItem { value, prefix });
        }
        Ok(out)
    }

    fn read_folders(
        &self,
        dict: &Dictionary,
        fields: &[(String, CollectionField)],
        push: &mut Push<'_>,
    ) -> Result<Vec<FolderInfo>> {
        const CLAUSE: &str = "12.3.5.2";
        if self.value_of(dict, "Folders")? == Object::Null {
            return Ok(Vec::new());
        }
        let root = dict.get_reference("Folders");
        let root = root.ok_or_else(|| err("Folders shall be an indirect reference (Table 153)"))?;
        let mut folders: Vec<FolderInfo> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut numbers = BTreeSet::new();
        // Depth first; each entry brings its next sibling.
        let mut stack = vec![(root, None::<usize>)];
        while let Some((id, parent)) = stack.pop() {
            if !seen.insert(id) {
                return Err(err(format!("folder {id} is in the hierarchy twice (12.3.5.2)")));
            }
            let dict = self.file().get_dictionary(id)?;
            check_type(&dict, "Folder", push);
            let number = self.value_of(&dict, "ID")?.as_integer().filter(|n| *n >= 0);
            let number = number.ok_or_else(|| err(format!("ID of folder {id} shall be a non-negative integer")))?;
            if !numbers.insert(number) {
                push(CLAUSE, format!("two folders have the ID {number} (Table 159)"));
            }
            let name = self.text_of(&dict, "Name")?.unwrap_or_default();
            if !is_file_name(&name) {
                push(CLAUSE, format!("folder {id} has no valid name (Table 159)"));
            }
            if dict.get_reference("Parent") != parent.map(|p| folders[p].id)
                || parent.is_none() && dict.contains_key("Parent")
            {
                push(CLAUSE, format!("Parent of folder {id} is wrong (Table 159)"));
            }
            for (key, reference) in [("Child", dict.get_reference("Child")), ("Next", dict.get_reference("Next"))] {
                if dict.contains_key(key) && reference.is_none() {
                    push(CLAUSE, format!("{key} of folder {id} shall be an indirect reference (Table 159)"));
                }
            }
            match (parent, dict.get_reference("Next")) {
                (None, Some(_)) => push(CLAUSE, "the root folder shall have no siblings (12.3.5.2)".into()),
                (Some(_), Some(next)) => stack.push((next, parent)),
                _ => {}
            }
            let index = folders.len();
            stack.extend(dict.get_reference("Child").map(|child| (child, Some(index))));
            for key in ["CreationDate", "ModDate"] {
                let valid = match self.value_of(&dict, key)? {
                    Object::Null => true,
                    Object::String(s) => {
                        decode_text_string(s.as_bytes()).is_ok_and(|t| PdfDate::parse(&t.text).is_ok())
                    }
                    _ => false,
                };
                if !valid {
                    push(CLAUSE, format!("{key} of folder {id} shall be a date (Table 159)"));
                }
            }
            if dict.contains_key("Thumb") && !is_thumbnail(self.file(), &dict)? {
                push("12.3.4", format!("Thumb of folder {id} shall be an image in a permitted colour space"));
            }
            let items = self.read_items(&dict, &format!("folder {id}"), fields, push)?;
            folders.push(FolderInfo { id, number, name, parent, items, dict });
        }
        // Table 159: pairs of numbers that are not in use.
        let free = match folders.first() {
            Some(root) => self.value_of(&root.dict, "Free")?,
            None => Object::Null,
        };
        if free != Object::Null {
            let mut values = Vec::new();
            for value in free.as_array().unwrap_or_default() {
                values.push(self.file().resolve(value)?.as_integer());
            }
            let (pairs, rest) = values.as_chunks::<2>();
            let valid = free.as_array().is_some() && rest.is_empty();
            let used = |low: i64, high: i64| numbers.range(low..=high).next().is_some();
            if !valid
                || !pairs.iter().all(|p| matches!(p, [Some(low), Some(high)] if low <= high && !used(*low, *high)))
            {
                push(CLAUSE, "Free of the root folder shall consist of ranges of unused IDs (Table 159)".into());
            }
        }
        if folders.iter().skip(1).any(|f| f.dict.contains_key("Free")) {
            push(CLAUSE, "only the root folder shall have the entry Free (Table 159)".into());
        }
        Ok(folders)
    }

    fn read_collection_files(
        &self,
        fields: &[(String, CollectionField)],
        folders: &[FolderInfo],
        push: &mut Push<'_>,
    ) -> Result<Vec<CollectionFile>> {
        let names = self.resolved_dictionary(self.catalog(), "Names")?.unwrap_or_default();
        let tree =
            names.get("EmbeddedFiles").map(|tree| walk_unsorted(self.file(), tree, false, &mut |_| {})).transpose()?;
        let mut used: BTreeSet<(Option<usize>, String)> = BTreeSet::new();
        for folder in folders.iter().skip(1) {
            if !used.insert((folder.parent, normalize_case(&folder.name))) {
                push("12.3.5.2", format!("a folder contains {:?} twice", folder.name));
            }
        }
        let mut files = Vec::new();
        for (key, value) in tree.unwrap_or_default() {
            let Object::String(key) = key else { continue };
            let key = decode_text_string(key.as_bytes())?.text;
            let mut folder = (!folders.is_empty()).then_some(0);
            if let Some((number, name)) = split_folder(&key)
                && !folders.is_empty()
            {
                match folders.iter().position(|f| f.number == number) {
                    Some(index) => folder = Some(index),
                    None => push("12.3.5.2", format!("the file {key:?} is in a folder that does not exist")),
                }
                if !used.insert((folder, normalize_case(name))) {
                    push("12.3.5.2", format!("a folder contains {name:?} twice"));
                }
            }
            let Object::Dictionary(specification) = self.file().resolve(&value)? else { continue };
            if specification.contains_key("CI") && specification.get_reference("CI").is_none() {
                push("7.11.3", format!("CI of the file {key:?} shall be an indirect reference (Table 43)"));
            }
            let items = self.read_items(&specification, &format!("file {key:?}"), fields, push)?;
            files.push(CollectionFile { file: self.file_entry(&value)?, key, folder, items });
        }
        Ok(files)
    }

    pub(crate) fn check_collection(&self, push: &mut Push<'_>) {
        let collection = match self.read_collection(push) {
            Ok(collection) => collection,
            Err(e) => return push("12.3.5", e.message),
        };
        // Damaged attachments are reported elsewhere.
        let attachments = self.attachments().unwrap_or_default();
        let associated = self.associated_files(self.catalog()).unwrap_or_default();
        let is_payload = |f: &FileEntry| f.relationship == Relationship::EncryptedPayload;
        let listed = attachments.iter().find(|(_, f)| is_payload(f));
        if listed.is_none() && !associated.iter().any(is_payload) {
            return;
        }
        let mut report = |message: &str| push("7.6.7", format!("unencrypted wrapper document: {message}"));
        if attachments.len() != 1 || listed.is_none() {
            report("the encrypted payload shall be the only attachment");
        }
        if !associated.iter().any(is_payload) {
            report("the encrypted payload shall be in AF of the catalog");
        }
        let name = listed.map(|(name, _)| name);
        let shown = collection.is_some_and(|c| c.view == CollectionView::Hidden && c.initial.as_ref() == name);
        if !shown {
            report("a collection with the View H shall have the encrypted payload as the initial document");
        }
        if self.file().trailer().contains_key("Encrypt") {
            report("the document is encrypted");
        }
        // Damaged requirements are reported elsewhere.
        let requirements = self.requirements().unwrap_or_default();
        if requirements.iter().any(|r| r.kind == "Collection" || r.kind == "Encryption") {
            report("Collection and Encryption should not be required (Table 275)");
        }
        if listed.is_some() {
            match self.encrypted_payload() {
                Ok(Some(payload)) if payload.version.as_deref().is_some_and(|v| !is_filter_version(v)) => {
                    report("the Version of the filter shall consist of integers and periods (Table 28)");
                }
                Ok(Some(payload)) => {
                    let Ok(Some(data)) = self.file_data(&payload.file) else {
                        return report("the encrypted payload cannot be read");
                    };
                    match PdfFile::security_handler_name(&data) {
                        Ok(None) => report("the payload is not encrypted"),
                        Ok(Some(handler)) if handler != payload.filter => report(&format!(
                            "the payload needs the security handler {handler}, but its Subtype is {} (Table 28)",
                            payload.filter
                        )),
                        Ok(Some(_)) => {}
                        Err(e) => report(&format!("the payload is not a valid PDF file: {}", e.message)),
                    }
                }
                Ok(None) => {}
                Err(e) => report(&e.message),
            }
        }
    }
}

fn check_type(dict: &Dictionary, name: &str, push: &mut Push<'_>) {
    if dict.contains_key("Type") && !dict.has_type(name) {
        let clause = match name {
            "CollectionItem" => "7.11.6",
            "Navigator" => "12.3.6",
            "Folder" => "12.3.5.2",
            _ => "12.3.5.1",
        };
        push(clause, format!("the Type of this dictionary shall be {name}"));
    }
}
