//! Hybrid-reference files (7.5.8.4): which objects a program that knows no
//! cross-reference streams will not see.

use crate::linearize::{Objects, PageTree, Planner, references};
use crate::writer::is_compressible;
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result};
use std::collections::BTreeSet;

/// Entries of the catalog that such programs do not need: the logical
/// structure, as in the example of the standard, and what is newer than the
/// cross-reference streams themselves.
const HIDDEN: [&str; 5] = ["StructTreeRoot", "OCProperties", "Collection", "Requirements", "DPartRoot"];

/// The objects that only these entries lead to, and that an object stream
/// can contain.
pub(crate) fn hidden_objects(objects: &Objects, root: ObjectId, info: Option<ObjectId>) -> Result<BTreeSet<u32>> {
    let empty = Dictionary::new();
    let catalog = objects.get(&root.number).and_then(IndirectBody::dictionary).unwrap_or(&empty);
    let get = |id: ObjectId| objects.get(&id.number)?.dictionary().cloned();
    let tree = PageTree::read(catalog.get_reference("Pages"), &get)?;
    let planner = Planner::new(objects, root, info, &tree);

    let values = |hidden: bool| {
        let entries = catalog.iter().filter(move |(k, _)| HIDDEN.iter().any(|h| *k == h) == hidden);
        entries.flat_map(|(_, value)| references(&IndirectBody::Object(value.clone()))).collect::<Vec<u32>>()
    };
    let candidates = planner.closure(values(true), &BTreeSet::from([root.number]));
    // A link or a page can name a part of these hierarchies; without it
    // nothing else of the document is lost.
    let hierarchy: BTreeSet<u32> = planner.hierarchies(catalog).into_iter().chain([root.number]).collect();
    let mut visible: BTreeSet<u32> = hierarchy_free(&planner, values(false), info, &hierarchy);
    // Objects that nothing refers to stay visible, too.
    let known: BTreeSet<u32> = candidates.iter().chain(&visible).copied().collect();
    visible.extend(objects.keys().filter(|n| !known.contains(n)));
    visible.insert(root.number);
    Ok(candidates.into_iter().filter(|n| !visible.contains(n) && is_compressible(&objects[n])).collect())
}

fn hierarchy_free(
    planner: &Planner<'_>,
    roots: Vec<u32>,
    info: Option<ObjectId>,
    hierarchy: &BTreeSet<u32>,
) -> BTreeSet<u32> {
    planner.closure(roots.into_iter().chain(info.map(|i| i.number)), hierarchy).into_iter().collect()
}

/// Whether the object is part of the hierarchy of document parts. `Type` is
/// optional there.
pub(crate) fn is_part(d: &Dictionary) -> bool {
    d.has_type("DPart")
        || d.has_type("DPartRoot")
        || (d.contains_key("DParts") && !matches!(d.get("DParts"), Some(Object::Null)))
}
