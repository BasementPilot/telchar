//! Annotations of existing files in the logical structure (ISO 32000-2
//! 14.7.5.3, 14.8.4.7.2): adding them to elements, and removing them.

use crate::annotation::{Annotation, AnnotationId, AnnotationKind};
use crate::annotation_reader::Annotator;
use crate::navigation::{build_tree, read_tree};
use crate::standard::{NAMESPACE_PDF_2_0, RuleKid, RuleNode, StandardType, check_rules};
use crate::structure::err;
use crate::tags::{StructureKid, StructureTree, describe};
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::{IncrementalUpdate, PdfFile};
use telchar_syntax::{Dictionary, Error, ErrorKind, Object, ObjectId, Result};

/// The elements of an array or a single value; nothing for null.
fn list(value: Object) -> Vec<Object> {
    match value {
        Object::Array(items) => items,
        Object::Null => Vec::new(),
        other => vec![other],
    }
}

impl Annotator<'_, '_> {
    /// Adds an annotation to a page, counted from 0, and to the logical
    /// structure of the document. `element` is a structure element, see
    /// [`StructureTree`]. If it is an `Annot` element, the annotation becomes
    /// a part of it; otherwise, the annotation gets an `Annot` element of its
    /// own, as the last child of `element`.
    pub fn add_tagged(&mut self, page: usize, annotation: Annotation, element: ObjectId) -> Result<AnnotationId> {
        if matches!(annotation.kind, AnnotationKind::PrinterMark { .. }) {
            return Err(err("printer's marks are artifacts (14.8.2.2, WTPDF 8.9.2.4.14)"));
        }
        let tree = self.structure_to_change()?;
        let index = tree
            .elements
            .iter()
            .position(|e| e.id == Some(element))
            .ok_or_else(|| err(format!("{element} is not a structure element of the document")))?;
        if tree.elements[index].standard != Some(StandardType::Annot) {
            let mut nodes = tree.rule_nodes();
            let before = check_rules(&nodes, &tree.roots).len();
            let new = nodes.len();
            nodes.push(RuleNode {
                standard: Some(StandardType::Annot),
                parent: Some(index),
                kids: vec![RuleKid::Content],
            });
            nodes[index].kids.push(RuleKid::Element(new));
            if check_rules(&nodes, &tree.roots).len() > before {
                return Err(err(format!("Annot shall not occur in {} (Annex L)", describe(&tree.elements[index]))));
            }
        }
        let id = self.add(page, annotation)?;
        self.tagged.push((page, id.object, element));
        Ok(id)
    }

    /// The structure.
    pub(crate) fn structure_to_change(&self) -> Result<StructureTree> {
        let tree = self.document.structure()?.ok_or_else(|| err("the document has no logical structure (14.7)"))?;
        match tree.problems.first() {
            Some(problem) => Err(err(problem)),
            None => Ok(tree),
        }
    }

    /// The structure that removed annotations with a key of the parent tree
    /// belong to. Without a structure, such a key means nothing.
    pub(crate) fn structure_of_removed(&self) -> Result<Option<StructureTree>> {
        if !self.document.catalog().contains_key("StructTreeRoot") {
            return Ok(None);
        }
        self.structure_to_change().map(Some)
    }

    /// Gives the new annotations that belong to elements their keys of the
    /// parent tree (14.7.5.4).
    pub(crate) fn number_tagged(&mut self) -> Result<Option<StructureChange>> {
        let mut removed = BTreeSet::new();
        for &id in &self.removed {
            if self.document.file().get_dictionary(id)?.contains_key("StructParent") {
                removed.insert(id);
            }
        }
        if self.tagged.is_empty() && removed.is_empty() {
            return Ok(None);
        }
        let file = self.document.file();
        let tree = if self.tagged.is_empty() {
            let Some(tree) = self.structure_of_removed()? else { return Ok(None) };
            tree
        } else {
            self.structure_to_change()?
        };
        let entries = match tree.dict.get("ParentTree") {
            Some(t) => read_tree(file, t, true)?,
            None => Vec::new(),
        };
        let last = entries.iter().filter_map(|(k, _)| k.as_integer()).max().unwrap_or(-1);
        let next = tree.dict.get_integer("ParentTreeNextKey").unwrap_or(0).max(last.saturating_add(1)).max(0);
        let mut key = next;
        for &(_, annotation, _) in &self.tagged {
            self.builder.object_dictionary(annotation)?.set("StructParent", key);
            key = key.checked_add(1).ok_or_else(|| err("the keys of the parent tree are used up"))?;
        }
        Ok(Some(StructureChange { tree, entries, next, removed }))
    }

    /// Writes the changed structure elements and the parent tree. `numbers`
    /// has the object numbers of the new annotations.
    pub(crate) fn write_structure(
        &self,
        change: StructureChange,
        numbers: &BTreeMap<ObjectId, ObjectId>,
        update: &mut IncrementalUpdate<'_, '_>,
    ) -> Result<()> {
        let StructureChange { tree, entries, next, removed } = change;
        let file = self.document.file();
        // Children of the elements that change.
        let mut kids: BTreeMap<ObjectId, Vec<Object>> = BTreeMap::new();
        let kids_of = |id: ObjectId| -> Result<Vec<Object>> {
            let dict = file.get_dictionary(id)?;
            Ok(match dict.get("K") {
                // A single child keeps its reference.
                Some(k) => match file.resolve(k)? {
                    Object::Array(items) => items,
                    Object::Null => Vec::new(),
                    _ => vec![k.clone()],
                },
                None => Vec::new(),
            })
        };
        let mut root = tree.dict.clone();
        let mut gone: BTreeSet<ObjectId> = BTreeSet::new();
        for (index, element) in tree.elements.iter().enumerate() {
            let holds = |k: &StructureKid| matches!(k, StructureKid::Object { object, .. } if removed.contains(object));
            if !element.kids.iter().any(holds) {
                continue;
            }
            let Some(id) = element.id else {
                let what = "removing an annotation from a structure element that is a direct object";
                return Err(Error::new(ErrorKind::Unsupported("14.7.5.3"), what));
            };
            let mut items = kids_of(id)?;
            let mut kept = Vec::with_capacity(items.len());
            for item in items.drain(..) {
                let object = file.resolve(&item)?.as_dictionary().and_then(|d| d.get_reference("Obj"));
                if !object.is_some_and(|o| removed.contains(&o)) {
                    kept.push(item);
                }
            }
            // An Annot element without content goes as well, unless something
            // refers to it.
            let used = element.element_id.is_some() || tree.elements.iter().any(|e| e.refs.contains(&id));
            let new = self.tagged.iter().any(|(_, _, e)| *e == id);
            let parent = tree.elements[index].parent.and_then(|p| tree.elements[p].id);
            if kept.is_empty()
                && !used
                && !new
                && element.standard == Some(StandardType::Annot)
                && let Some(parent) = parent
            {
                let siblings = match kids.remove(&parent) {
                    Some(items) => items,
                    None => kids_of(parent)?,
                };
                kids.insert(parent, siblings.into_iter().filter(|o| o.as_reference() != Some(id)).collect());
                gone.insert(id);
            } else {
                kids.insert(id, kept);
            }
        }
        let annot_namespace = tree
            .elements
            .iter()
            .filter(|e| e.namespace.as_deref() == Some(NAMESPACE_PDF_2_0))
            .find_map(|e| e.stored_namespace);
        let mut parents: Vec<(Object, Object)> = Vec::new();
        for (&(page, annotation, element), key) in self.tagged.iter().zip(next..) {
            let page = self.page(page)?.id;
            let annotation = *numbers.get(&annotation).ok_or_else(|| err("a new annotation is missing"))?;
            let objr = Dictionary::new().with("Type", Object::name("OBJR")).with("Pg", page).with("Obj", annotation);
            let is_annot =
                tree.elements.iter().any(|e| e.id == Some(element) && e.standard == Some(StandardType::Annot));
            let (child, owner) = if is_annot {
                (Object::Dictionary(objr), element)
            } else {
                let mut d = Dictionary::new()
                    .with("Type", Object::name("StructElem"))
                    .with("S", Object::name("Annot"))
                    .with("P", element)
                    .with("Pg", page)
                    .with("K", objr);
                if let Some(namespace) = annot_namespace {
                    d.set("NS", namespace);
                }
                let id = update.allocate();
                update.set(id, d)?;
                (id.into(), id)
            };
            let mut items = match kids.remove(&element) {
                Some(items) => items,
                None => kids_of(element)?,
            };
            items.push(child);
            kids.insert(element, items);
            parents.push((Object::Integer(key), owner.into()));
        }
        for (id, items) in kids {
            if !gone.contains(&id) {
                let mut dict = file.get_dictionary(id)?;
                dict.set("K", Object::Array(items));
                update.set(id, dict)?;
            }
        }
        for id in gone {
            update.delete(id)?;
        }

        root.set("ParentTreeNextKey", next.saturating_add(i64::try_from(parents.len()).unwrap_or(i64::MAX)));
        if removed.is_empty() {
            // New keys are greater than all others, so they can follow.
            let old = file.resolve(root.get("ParentTree").unwrap_or(&Object::Null))?;
            append_to_tree(file, old, parents, update, &mut root)?;
        } else {
            let keys: BTreeSet<i64> = removed
                .iter()
                .filter_map(|id| file.get_dictionary(*id).ok().and_then(|d| d.get_integer("StructParent")))
                .collect();
            let mut all: BTreeMap<i64, Object> = BTreeMap::new();
            for (key, value) in entries.into_iter().chain(parents) {
                if let Some(key) = key.as_integer().filter(|k| !keys.contains(k)) {
                    all.insert(key, value);
                }
            }
            let mut objects = Vec::new();
            let entries = all.into_iter().map(|(k, v)| (Object::Integer(k), v)).collect();
            let top = build_tree(entries, true, &mut |d| {
                let id = update.allocate();
                objects.push((id, d));
                id
            });
            for (id, d) in objects {
                update.set(id, d)?;
            }
            set_tree(top, update, &mut root)?;
        }
        update.set(tree.root, root)
    }
}

/// What changes in the structure.
pub(crate) struct StructureChange {
    tree: StructureTree,
    /// The parent tree.
    entries: Vec<(Object, Object)>,
    /// The first new key.
    next: i64,
    /// Annotations that belong to elements and go.
    removed: BTreeSet<ObjectId>,
}

/// Replaces the parent tree, in its object if it has one.
fn set_tree(tree: Dictionary, update: &mut IncrementalUpdate<'_, '_>, root: &mut Dictionary) -> Result<()> {
    match root.get_reference("ParentTree") {
        Some(id) => update.set(id, tree),
        None => {
            root.set("ParentTree", tree);
            Ok(())
        }
    }
}

fn append_to_tree(
    file: &PdfFile<'_>,
    tree: Object,
    entries: Vec<(Object, Object)>,
    update: &mut IncrementalUpdate<'_, '_>,
    root: &mut Dictionary,
) -> Result<()> {
    let mut tree = match tree {
        Object::Dictionary(d) => d,
        Object::Null => Dictionary::new(),
        _ => return Err(err("ParentTree shall be a number tree (Table 354)")),
    };
    let (Some((first, _)), Some((last, _))) = (entries.first(), entries.last()) else { return Ok(()) };
    let limits = Object::Array(vec![first.clone(), last.clone()]);
    let flat: Vec<Object> = entries.into_iter().flat_map(|(k, v)| [k, v]).collect();
    if let Some(kids) = tree.get("Kids") {
        let mut kids = list(file.resolve(kids)?);
        let id = update.allocate();
        update.set(id, Dictionary::new().with("Limits", limits).with("Nums", Object::Array(flat)))?;
        kids.push(id.into());
        tree.set("Kids", Object::Array(kids));
    } else {
        let mut nums = match tree.get("Nums") {
            Some(nums) => list(file.resolve(nums)?),
            None => Vec::new(),
        };
        nums.extend(flat);
        tree.set("Nums", Object::Array(nums));
    }
    set_tree(tree, update, root)
}
