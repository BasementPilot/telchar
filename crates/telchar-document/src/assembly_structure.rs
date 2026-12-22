//! The logical structure (ISO 32000-2 14.7) of documents whose pages are put
//! together to a new one.

use crate::assembly::{Part, unused};
use crate::navigation::{build_tree, walk_tree};
use crate::reader::Document;
use crate::standard::{NAMESPACE_PDF_1_7, NAMESPACE_PDF_2_0, StandardType};
use std::collections::{BTreeMap, BTreeSet};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result};

/// The nesting of structure elements that is followed.
const MAX_DEPTH: usize = 256;

/// How often new names of types are examined before all get names that no
/// other document has.
const MAX_ROUNDS: usize = 20;

/// The structure of the new document.
#[derive(Debug, Default)]
pub(crate) struct Structure {
    root: Option<ObjectId>,
    /// The root of the document whose pages are being added.
    old_root: Option<ObjectId>,
    kids: Vec<Object>,
    /// The values of the parent tree for the keys from 0.
    parents: Vec<Object>,
    roles: BTreeMap<Name, Object>,
    classes: BTreeMap<Name, Object>,
    ids: BTreeMap<Vec<u8>, Object>,
    namespaces: Vec<(Vec<u8>, ObjectId)>,
    /// Those of the document whose pages are being added.
    old_namespaces: Vec<(Vec<u8>, ObjectId)>,
    files: Vec<Object>,
    lexicons: Vec<Object>,
    /// Documents with a structure.
    trees: usize,
    /// Documents that are tagged PDF.
    marked: usize,
    /// Other entries of `MarkInfo` that are true somewhere.
    info: BTreeSet<&'static str>,
    language: Option<Object>,
}

/// What a structure element has in the new document.
#[derive(Clone, Copy, PartialEq)]
enum State {
    /// Some content.
    Alive,
    /// All its content is on other pages.
    Lost,
    /// It never had content, like an empty cell of a table.
    Empty,
}

impl State {
    fn and(self, other: State) -> State {
        match (self, other) {
            (State::Alive, _) | (_, State::Alive) => State::Alive,
            (State::Lost, _) | (_, State::Lost) => State::Lost,
            _ => State::Empty,
        }
    }
}

/// The changes to the elements, which are only made if all can be read.
#[derive(Default)]
struct Plan {
    changed: BTreeMap<ObjectId, Dictionary>,
    deleted: BTreeSet<ObjectId>,
    seen: BTreeSet<ObjectId>,
    order: Vec<ObjectId>,
    /// New names of types, classes and identifiers.
    roles: BTreeMap<Name, Name>,
    classes: BTreeMap<Name, Name>,
    ids: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The elements with their old identifiers.
    identified: Vec<(Vec<u8>, ObjectId)>,
    /// How many children were elements that occur earlier in the tree.
    repeated: usize,
}

/// The entries of the parent tree by key (14.7.5.4).
fn parent_tree(doc: &Document<'_>, root: &Dictionary) -> Result<BTreeMap<i64, Object>> {
    let Some(tree) = root.get("ParentTree") else { return Ok(BTreeMap::new()) };
    let entries = walk_tree(doc.file(), tree, true, &mut |_| {})?;
    Ok(entries.into_iter().filter_map(|(key, value)| Some((key.as_integer()?, value))).collect())
}

fn is_standard(name: &Name) -> bool {
    let name = String::from_utf8_lossy(name.as_bytes());
    [NAMESPACE_PDF_1_7, NAMESPACE_PDF_2_0].iter().any(|namespace| StandardType::from_name(&name, namespace).is_some())
}

impl Structure {
    /// The first key of the parent tree that is free.
    pub(crate) fn next_parent(&self) -> i64 {
        i64::try_from(self.parents.len()).unwrap_or(i64::MAX)
    }

    /// Removes the elements without content on the chosen pages, and collects
    /// the rest.
    pub(crate) fn prepare(
        &mut self,
        part: &mut Part<'_, '_>,
        catalog: &Dictionary,
        holder: &mut Dictionary,
        is_first: bool,
    ) -> Result<()> {
        self.old_root = None;
        self.old_namespaces.clear();
        let language = part.objects.entry(catalog, "Lang").ok().filter(|o| matches!(o, Object::String(_)));
        if is_first {
            self.language.clone_from(&language);
        }
        let Some(root) = catalog.get_reference("StructTreeRoot") else { return Ok(()) };
        part.objects.deleted.insert(root);
        let language = language.filter(|language| self.language.as_ref() != Some(language));
        match self.collect(part, root, language, holder) {
            Ok(parents) => part.parents = Some(parents),
            Err(error) => {
                part.notes.push(format!("the logical structure cannot be read and is missing: {}", error.message));
                return Ok(());
            }
        }
        self.old_root = Some(root);
        self.trees += 1;
        let info = part.objects.dictionary(catalog, "MarkInfo")?;
        let is_true = |key: &str| info.get(key) == Some(&Object::Boolean(true));
        self.marked += usize::from(is_true("Marked"));
        self.info.extend(["UserProperties", "Suspects"].into_iter().filter(|key| is_true(key)));
        Ok(())
    }

    fn collect(
        &mut self,
        part: &mut Part<'_, '_>,
        id: ObjectId,
        language: Option<Object>,
        holder: &mut Dictionary,
    ) -> Result<BTreeMap<i64, Object>> {
        let root = part.doc.file().get_dictionary(id)?;
        let parents = parent_tree(part.doc, &root)?;
        let mut plan = Plan::default();
        let (roles, classes) = (self.roles(part, &root, &mut plan)?, self.classes(part, &root, &mut plan)?);

        let mut kids = Vec::new();
        for kid in kid_list(part, &root)? {
            kids.extend(self.kid(part, &mut plan, &kid, None, 0)?.0);
        }
        if plan.repeated > 0 {
            let count = plan.repeated;
            part.notes.push(format!(
                "{count} structure elements are in the tree more than once; their first place is kept (14.7.2)"
            ));
        }
        for kid in &mut kids {
            let set = |dict: &mut Dictionary| {
                dict.set("P", id);
                if let Some(language) = &language
                    && !dict.contains_key("Lang")
                {
                    dict.set("Lang", language.clone());
                }
            };
            match kid {
                Object::Dictionary(dict) => set(dict),
                Object::Reference(id) => {
                    if let Some(dict) = plan.changed.get_mut(id) {
                        set(dict);
                    }
                }
                _ => {}
            }
        }
        // Now all elements are known: references to others are removed, and new
        // identifiers can be different from all others.
        self.identifiers(&mut plan);
        let is_kept = |id: ObjectId| plan.seen.contains(&id) && !plan.deleted.contains(&id);
        for dict in plan.changed.values_mut() {
            finish_element(part, &is_kept, &plan.ids, dict)?;
            for (_, kid) in dict.iter_mut().filter(|(key, _)| **key == "K") {
                finish_direct(part, &is_kept, &plan.ids, kid)?;
            }
        }
        for kid in &mut kids {
            finish_direct(part, &is_kept, &plan.ids, kid)?;
        }

        let mut namespaces = Vec::new();
        let mut role_maps = Vec::new();
        for namespace in part.list(&root, "Namespaces")? {
            let (Some(id), Object::Dictionary(dict)) = (namespace.as_reference(), part.objects.resolve(&namespace)?)
            else {
                continue;
            };
            if let Object::String(name) = part.objects.entry(&dict, "NS")? {
                self.old_namespaces.push((name.as_bytes().to_vec(), id));
                role_maps.push(part.objects.dictionary(&dict, "RoleMapNS")?.into());
                namespaces.push(namespace);
            }
        }

        // Nothing can fail any more.
        for (id, dict) in plan.changed {
            part.objects.set(id, dict);
        }
        part.objects.deleted.extend(plan.deleted);
        let ids = plan.identified.into_iter().filter(|(_, id)| !part.objects.deleted.contains(id));
        let new_id = |name: Vec<u8>| plan.ids.get(&name).cloned().unwrap_or(name);
        let ids = ids.flat_map(|(name, id)| [PdfString::literal(new_id(name)).into(), id.into()]).collect();
        holder.set("Kids", Object::Array(kids));
        holder.set("RoleMap", roles);
        holder.set("ClassMap", classes);
        holder.set("Identifiers", Object::Array(ids));
        holder.set("Namespaces", Object::Array(namespaces));
        holder.set("RoleMaps", Object::Array(role_maps));
        holder.set("StructureFiles", Object::Array(part.list(&root, "AF")?));
        holder.set("Lexicons", Object::Array(part.list(&root, "PronunciationLexicon")?));
        Ok(parents)
    }

    /// The role map (14.7.3). A type that another document uses otherwise gets
    /// a new name. So does a standard type that is mapped to another one, as it
    /// would change the meaning in the other documents.
    fn roles(&self, part: &Part<'_, '_>, root: &Dictionary, plan: &mut Plan) -> Result<Dictionary> {
        let map = part.objects.dictionary(root, "RoleMap")?;
        let mut roles: BTreeMap<Name, Object> = BTreeMap::new();
        for (name, value) in map.iter() {
            let value = part.objects.resolve(value)?;
            if value.as_name() != Some(name) {
                roles.insert(name.clone(), value);
            }
        }
        let renamed = |value: &Object, new: &BTreeMap<Name, Name>| {
            value.as_name().and_then(|value| new.get(value)).cloned().map_or_else(|| value.clone(), Object::Name)
        };
        // A new name changes the values that refer to it, which can then differ
        // from those of the other documents as well.
        for round in 0.. {
            let mut is_changed = false;
            for (name, value) in &roles {
                let value = renamed(value, &plan.roles);
                let is_taken = |n: &[u8]| {
                    Name::new(n.to_vec()).is_ok_and(|n| {
                        let is_other = self.roles.get(&n).is_some_and(|known| *known != value || round >= MAX_ROUNDS);
                        is_other || if n == *name { is_standard(name) } else { map.get_bytes(n.as_bytes()).is_some() }
                    })
                };
                let old = plan.roles.get(name).unwrap_or(name);
                if is_taken(old.as_bytes()) {
                    let new = Name::new(unused(name.as_bytes(), is_taken))?;
                    is_changed |= new != *old;
                    plan.roles.insert(name.clone(), new);
                }
            }
            if !is_changed {
                break;
            }
        }
        let mut out = Dictionary::new();
        for (name, value) in &roles {
            out.insert(plan.roles.get(name).unwrap_or(name).clone(), renamed(value, &plan.roles));
        }
        Ok(out)
    }

    /// The class map (14.7.6.2).
    fn classes(&self, part: &Part<'_, '_>, root: &Dictionary, plan: &mut Plan) -> Result<Dictionary> {
        let map = part.objects.dictionary(root, "ClassMap")?;
        let mut out = Dictionary::new();
        for (name, value) in map.iter() {
            let new = unused(name.as_bytes(), |n| {
                Name::new(n.to_vec()).is_ok_and(|n| {
                    self.classes.contains_key(&n) || (n != *name && map.get_bytes(n.as_bytes()).is_some())
                })
            });
            let new = Name::new(new)?;
            if new != *name {
                plan.classes.insert(name.clone(), new.clone());
            }
            out.insert(new, value.clone());
        }
        Ok(out)
    }

    /// A child of an element: what stays of it.
    fn kid(
        &self,
        part: &Part<'_, '_>,
        plan: &mut Plan,
        kid: &Object,
        page: Option<ObjectId>,
        depth: usize,
    ) -> Result<(Option<Object>, State)> {
        let alive = |is_alive: bool| {
            if is_alive { (Some(kid.clone()), State::Alive) } else { (None, State::Lost) }
        };
        let is_there = |page: Option<ObjectId>| page.is_some_and(|page| part.is_chosen(page));
        let mut dict = match part.objects.resolve(kid)? {
            Object::Integer(_) => return Ok(alive(is_there(page))),
            Object::Dictionary(dict) => dict,
            _ => return Ok((None, State::Empty)),
        };
        let own_page = dict.get_reference("Pg").or(page);
        if dict.has_type("MCR") {
            return Ok(alive(is_there(own_page)));
        }
        if dict.has_type("OBJR") {
            let object = dict.get_reference("Obj");
            let is_gone = object.is_none_or(|id| part.objects.deleted.contains(&id));
            return Ok(alive(!is_gone && own_page.is_none_or(|page| part.is_chosen(page))));
        }
        if depth >= MAX_DEPTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "structure elements are nested too deeply"));
        }
        let id = kid.as_reference();
        let start = plan.order.len();
        if let Some(id) = id {
            // An element has one parent (14.7.2); like the reader, only its
            // first place counts.
            if !plan.seen.insert(id) {
                plan.repeated += 1;
                return Ok((None, State::Empty));
            }
            plan.order.push(id);
        }
        let mut state = State::Empty;
        let mut kids = Vec::new();
        for kid in kid_list(part, &dict)? {
            let (kid, of_kid) = self.kid(part, plan, &kid, own_page, depth + 1)?;
            kids.extend(kid);
            state = state.and(of_kid);
        }
        if state == State::Lost {
            plan.deleted.extend(plan.order[start..].iter().copied());
            return Ok((None, State::Lost));
        }
        // The parent where an element is kept, also if it named another one.
        if let Some(id) = id {
            for kid in kids.iter().filter_map(Object::as_reference) {
                if let Some(kid) = plan.changed.get_mut(&kid) {
                    kid.set("P", id);
                }
            }
        }
        match kids.len() {
            0 => drop(dict.remove(b"K")),
            1 => dict.set("K", kids.remove(0)),
            _ => dict.set("K", Object::Array(kids)),
        }
        if dict.get_reference("Pg").is_some_and(|page| !part.is_chosen(page)) {
            dict.remove(b"Pg");
        }
        if !dict.contains_key("NS")
            && let Some(new) = dict.get_name("S").and_then(|s| plan.roles.get(s)).cloned()
        {
            dict.set("S", new);
        }
        if let Some(classes) = dict.get("C").filter(|_| !plan.classes.is_empty()) {
            let renamed = |o: &Object| match o.as_name().and_then(|name| plan.classes.get(name)) {
                Some(new) => Object::Name(new.clone()),
                None => o.clone(),
            };
            let classes = match part.objects.resolve(classes)? {
                Object::Array(items) => Object::Array(items.iter().map(renamed).collect()),
                one => renamed(&one),
            };
            dict.set("C", classes);
        }
        if let (Some(id), Object::String(name)) = (id, part.objects.entry(&dict, "ID")?) {
            plan.identified.push((name.as_bytes().to_vec(), id));
        }
        Ok(match id {
            Some(id) => {
                plan.changed.insert(id, dict);
                (Some(kid.clone()), state)
            }
            None => (Some(dict.into()), state),
        })
    }

    /// New identifiers for those that other documents have already.
    fn identifiers(&self, plan: &mut Plan) {
        let own: BTreeSet<&Vec<u8>> = plan.identified.iter().map(|(name, _)| name).collect();
        for old in &own {
            let is_taken = |n: &[u8]| self.ids.contains_key(n) || (n != old.as_slice() && own.contains(&n.to_vec()));
            let new = unused(old, is_taken);
            if new != **old {
                plan.ids.insert((*old).clone(), new);
            }
        }
        for (name, id) in &plan.identified {
            if let (Some(new), Some(dict)) = (plan.ids.get(name), plan.changed.get_mut(id)) {
                dict.set("ID", PdfString::literal(new.clone()));
            }
        }
    }

    /// Numbers of the new file for the root and for namespaces that it has
    /// already.
    pub(crate) fn numbers(&mut self, reserve: &mut dyn FnMut() -> ObjectId) -> Vec<(ObjectId, ObjectId)> {
        let Some(old) = self.old_root else { return Vec::new() };
        let root = *self.root.get_or_insert_with(reserve);
        let known = self.old_namespaces.iter().filter_map(|(name, old)| {
            let (_, new) = self.namespaces.iter().find(|(known, _)| known == name)?;
            Some((*old, *new))
        });
        known.chain([(old, root)]).collect()
    }

    /// Adds what [`Structure::prepare`] has collected, with the numbers of the
    /// new file.
    pub(crate) fn merge(
        &mut self,
        objects: &mut BTreeMap<ObjectId, IndirectBody>,
        mapped: &mut Dictionary,
        parents: Vec<Object>,
        part: &mut Part<'_, '_>,
    ) {
        let mut take = |key: &str| match mapped.remove(key.as_bytes()) {
            Some(Object::Array(items)) => items,
            _ => Vec::new(),
        };
        self.kids.extend(take("Kids"));
        self.parents.extend(parents);
        self.files.extend(take("StructureFiles"));
        self.lexicons.extend(take("Lexicons"));
        for [name, element] in take("Identifiers").as_chunks::<2>().0 {
            if let Object::String(name) = name {
                self.ids.insert(name.as_bytes().to_vec(), element.clone());
            }
        }
        let maps = take("RoleMaps");
        let mut has_conflict = false;
        for (((name, _), new), map) in self.old_namespaces.iter().zip(take("Namespaces")).zip(maps) {
            let (Some(new), Object::Dictionary(map)) = (new.as_reference(), map) else { continue };
            if !self.namespaces.iter().any(|(known, _)| known == name) {
                self.namespaces.push((name.clone(), new));
                continue;
            }
            let Some(IndirectBody::Object(Object::Dictionary(dict))) = objects.get_mut(&new) else { continue };
            let mut known = dict.get("RoleMapNS").and_then(Object::as_dictionary).cloned().unwrap_or_default();
            for (kind, value) in map.iter() {
                match known.get_bytes(kind.as_bytes()) {
                    Some(other) => has_conflict |= other != value,
                    None => known.insert(kind.clone(), value.clone()),
                }
            }
            if !known.is_empty() {
                dict.set("RoleMapNS", known);
            }
        }
        if has_conflict {
            part.notes.push("a namespace of structure types has other roles now, those of an earlier document".into());
        }
        for (key, map) in [("RoleMap", &mut self.roles), ("ClassMap", &mut self.classes)] {
            if let Some(Object::Dictionary(dict)) = mapped.remove(key.as_bytes()) {
                map.extend(dict.iter().map(|(name, value)| (name.clone(), value.clone())));
            }
        }
    }

    /// Whether some, but not all documents are tagged PDF.
    pub(crate) fn is_mixed(&self, sources: usize) -> bool {
        self.marked > 0 && self.marked < sources
    }

    /// Whether the elements of several documents are next to each other.
    pub(crate) fn needs_document(&self) -> bool {
        self.trees > 1 && self.kids.len() > 1
    }

    /// Puts all elements into a new one: there shall be exactly one `Document`
    /// at the top (Annex L), which can contain others.
    pub(crate) fn unite(&mut self, objects: &mut BTreeMap<ObjectId, IndirectBody>, document: ObjectId) {
        let Some(root) = self.root else { return };
        let namespace = self.namespaces.iter().find(|(name, _)| name == NAMESPACE_PDF_2_0.as_bytes());
        let namespace = namespace.map(|(_, id)| *id);
        let mut is_new = false;
        let mut join = |dict: &mut Dictionary| {
            is_new |= namespace.is_some() && dict.get_reference("NS") == namespace;
            dict.set("P", document);
        };
        for kid in &mut self.kids {
            match kid {
                Object::Dictionary(dict) => join(dict),
                Object::Reference(id) => {
                    if let Some(IndirectBody::Object(Object::Dictionary(dict))) = objects.get_mut(id) {
                        join(dict);
                    }
                }
                _ => {}
            }
        }
        let mut dict = Dictionary::new()
            .with("Type", Object::name("StructElem"))
            .with("S", Object::name("Document"))
            .with("P", root)
            .with("K", Object::Array(std::mem::take(&mut self.kids)));
        if let Some(namespace) = namespace.filter(|_| is_new) {
            dict.set("NS", namespace);
        }
        objects.insert(document, dict.into());
        self.kids = vec![document.into()];
    }

    /// Writes the structure tree root. The document is tagged PDF if all its
    /// sources are.
    pub(crate) fn write(
        self,
        sources: usize,
        catalog: &mut Dictionary,
        add: &mut dyn FnMut(Option<ObjectId>, Dictionary) -> ObjectId,
    ) {
        let Some(root) = self.root else { return };
        let mut dict = Dictionary::new().with("Type", Object::name("StructTreeRoot"));
        if !self.kids.is_empty() {
            dict.set("K", Object::Array(self.kids));
        }
        if !self.parents.is_empty() {
            dict.set("ParentTreeNextKey", i64::try_from(self.parents.len()).unwrap_or(i64::MAX));
            let entries = (0i64..).zip(self.parents).map(|(key, value)| (key.into(), value)).collect();
            let tree = build_tree(entries, true, &mut |node| add(None, node));
            dict.set("ParentTree", add(None, tree));
        }
        if !self.ids.is_empty() {
            let entries = self.ids.into_iter().map(|(name, id)| (PdfString::literal(name).into(), id)).collect();
            let tree = build_tree(entries, false, &mut |node| add(None, node));
            dict.set("IDTree", add(None, tree));
        }
        for (key, map) in [("RoleMap", self.roles), ("ClassMap", self.classes)] {
            if !map.is_empty() {
                let mut entries = Dictionary::new();
                map.into_iter().for_each(|(name, value)| entries.insert(name, value));
                dict.set(key, entries);
            }
        }
        let namespaces = self.namespaces.into_iter().map(|(_, id)| id.into()).collect();
        for (key, items) in [("Namespaces", namespaces), ("AF", self.files), ("PronunciationLexicon", self.lexicons)] {
            if !items.is_empty() {
                dict.set(key, Object::Array(items));
            }
        }
        add(Some(root), dict);
        catalog.set("StructTreeRoot", root);
        let mut info = Dictionary::new();
        if self.marked == sources {
            info.set("Marked", Object::Boolean(true));
        }
        self.info.iter().for_each(|key| info.set(key, Object::Boolean(true)));
        if !info.is_empty() {
            catalog.set("MarkInfo", info);
        }
    }
}

/// `K` as a list.
fn kid_list(part: &Part<'_, '_>, dict: &Dictionary) -> Result<Vec<Object>> {
    Ok(match part.objects.entry(dict, "K")? {
        Object::Null => Vec::new(),
        Object::Array(items) => items,
        _ => dict.get("K").cloned().into_iter().collect(),
    })
}

/// Finishes the elements among the children that are direct objects.
fn finish_direct(
    part: &Part<'_, '_>,
    is_kept: &dyn Fn(ObjectId) -> bool,
    ids: &BTreeMap<Vec<u8>, Vec<u8>>,
    kid: &mut Object,
) -> Result<()> {
    match kid {
        Object::Dictionary(dict) => {
            finish_element(part, is_kept, ids, dict)?;
            let mut kids = dict.iter_mut().filter(|(key, _)| **key == "K");
            kids.try_for_each(|(_, kid)| finish_direct(part, is_kept, ids, kid))
        }
        Object::Array(kids) => kids.iter_mut().try_for_each(|kid| finish_direct(part, is_kept, ids, kid)),
        _ => Ok(()),
    }
}

/// Removes references to other elements that are missing, and changes the
/// identifiers of header cells and of lists that are continued.
fn finish_element(
    part: &Part<'_, '_>,
    is_kept: &dyn Fn(ObjectId) -> bool,
    ids: &BTreeMap<Vec<u8>, Vec<u8>>,
    dict: &mut Dictionary,
) -> Result<()> {
    if dict.contains_key("Ref") {
        let mut items = part.list(dict, "Ref")?;
        items.retain(|o| o.as_reference().is_none_or(is_kept));
        if items.is_empty() {
            dict.remove(b"Ref");
        } else {
            dict.set("Ref", Object::Array(items));
        }
    }
    if ids.is_empty() || !dict.contains_key("A") {
        return Ok(());
    }
    let renamed = |object: &Object| -> Result<Object> {
        let Object::Dictionary(mut attributes) = part.objects.resolve(object)? else { return Ok(object.clone()) };
        if !attributes.contains_key("Headers") && !attributes.contains_key("ContinuedFrom") {
            return Ok(object.clone());
        }
        let header = |o: &Object| match o {
            Object::String(s) => match ids.get(s.as_bytes()) {
                Some(new) => PdfString::literal(new.clone()).into(),
                None => o.clone(),
            },
            _ => o.clone(),
        };
        if attributes.contains_key("Headers") {
            let headers = part.list(&attributes, "Headers")?.iter().map(header).collect();
            attributes.set("Headers", Object::Array(headers));
        }
        if attributes.contains_key("ContinuedFrom") {
            attributes.set("ContinuedFrom", header(&part.objects.entry(&attributes, "ContinuedFrom")?));
        }
        Ok(attributes.into())
    };
    let attributes = match part.objects.entry(dict, "A")? {
        Object::Array(items) => Object::Array(items.iter().map(renamed).collect::<Result<_>>()?),
        _ => renamed(dict.get("A").unwrap_or(&Object::Null))?,
    };
    dict.set("A", attributes);
    Ok(())
}
