//! Repairs of single objects for PDF/A (see [`crate::pdfa_convert`]).

use crate::geometry::{Rect, numbers};
use crate::pdfa::{MAX_NESTING, PdfaLevel, is_media_type, permits_action, permits_annotation, permits_event};
use crate::pdfa_content::{BLEND_MODES, INTENTS, is_one_of};
use crate::pdfa_convert::{Changes, dictionary_of};
use crate::reader::PageInfo;
use crate::rewrite::Rewrite;
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::Version;
use telchar_filters::{DecodeLimits, Level, encode_zlib, is_image_filter};
use telchar_syntax::{Dictionary, Error, IndirectBody, Name, Object, ObjectId, Result, Stream, encode_text_string};

/// The flags of annotations (Table 167).
const HIDDEN: i64 = 1 << 1;
const PRINT: i64 = 1 << 2;
const NO_VIEW: i64 = 1 << 5;
/// `Invisible`, `Hidden`, `NoView` and `ToggleNoView`.
const FORBIDDEN_FLAGS: i64 = 1 | HIDDEN | NO_VIEW | 1 << 8;

/// What stays of an annotation whose type PDF/A does not permit.
const COMMON_ENTRIES: [&str; 12] =
    ["Type", "Rect", "AP", "P", "Contents", "NM", "M", "OC", "StructParent", "Lang", "T", "AS"];

pub(crate) struct Repair<'r, 'f, 'a> {
    pub(crate) objects: Rewrite<'f, 'a>,
    pub(crate) level: PdfaLevel,
    pub(crate) changes: &'r mut Changes,
    /// The value of `DefaultRGB`, if the content needs it.
    pub(crate) default_rgb: Option<Object>,
    /// Direct font dictionaries with those that take their place.
    pub(crate) fonts: Vec<(Dictionary, Dictionary)>,
}

/// Files that are embedded, and those that something is associated with.
#[derive(Default)]
struct Files {
    embedded: BTreeSet<ObjectId>,
    associated: BTreeSet<ObjectId>,
}

/// The last two keys of a path with one more key. The rules do not depend on
/// the others. Names of resources can contain a full stop.
fn last_keys(path: &str, key: &[u8]) -> String {
    let key = String::from_utf8_lossy(key).replace('.', "_");
    format!("{}.{key}", path.rsplit('.').next().unwrap_or_default())
}

/// The last names of a path, from the end.
fn is_entry_of(path: &str, category: &str) -> bool {
    path.rsplit('.').nth(1) == Some(category)
}

impl Repair<'_, '_, '_> {
    fn is_old(&self) -> bool {
        self.level.is_old()
    }

    /// Stores a changed entry where it was: in its own object or directly.
    fn store(&mut self, owner: &mut Dictionary, key: &'static str, value: Dictionary) {
        match owner.get_reference(key) {
            Some(id) => self.objects.set(id, value),
            None => owner.set(key, value),
        }
    }

    pub(crate) fn catalog(&mut self, catalog: &mut Dictionary) -> Result<()> {
        catalog.remove(b"Version");
        if catalog.remove(b"Requirements").is_some() {
            self.changes.lost("the requirements for viewers were removed");
        }
        if self.is_old() {
            self.extensions(catalog)?;
        }
        let mut names = self.objects.dictionary(catalog, "Names")?;
        let count = names.len();
        if names.remove(b"AlternatePresentations").is_some() {
            self.changes.lost("alternate presentations were removed");
        }
        if self.is_old() && names.remove(b"JavaScript").is_some() {
            self.changes.lost("the scripts of the document were removed");
        }
        if names.len() < count {
            self.store(catalog, "Names", names);
        }
        // A destination is an array, or a name.
        if let Object::Dictionary(_) = self.objects.entry(catalog, "OpenAction")? {
            self.action(catalog, "OpenAction")?;
        }
        self.events(catalog, true)?;
        self.form(catalog)?;
        self.layers(catalog)
    }

    /// Files of PDF 1.7 cannot have extensions of PDF 2.0 (7.12.4).
    fn extensions(&mut self, catalog: &mut Dictionary) -> Result<()> {
        let all = self.objects.dictionary(catalog, "Extensions")?;
        let mut kept = Dictionary::new();
        for (prefix, value) in all.iter() {
            let is_new = |o: &Object| {
                let entry = self.objects.resolve(o)?;
                let base = entry.as_dictionary().and_then(|d| d.get_name("BaseVersion"));
                let version = base.and_then(|name| Version::parse(name.as_bytes()).ok());
                Ok::<bool, Error>(version.is_some_and(|version| version >= Version::PDF_2_0))
            };
            let mut entries = match self.objects.resolve(value)? {
                Object::Array(entries) => entries,
                _ => vec![value.clone()],
            };
            let count = entries.len();
            for i in (0..count).rev() {
                if is_new(&entries[i])? {
                    entries.remove(i);
                }
            }
            match entries.len() {
                same if same == count => kept.insert(prefix.clone(), value.clone()),
                0 => {}
                _ => kept.insert(prefix.clone(), Object::Array(entries)),
            }
        }
        if kept != all {
            self.changes.lost("the names of extensions of PDF 2.0 were removed");
            catalog.remove(b"Extensions");
            if kept.iter().any(|(prefix, _)| *prefix != "Type") {
                catalog.set("Extensions", kept);
            }
        }
        Ok(())
    }

    fn form(&mut self, catalog: &mut Dictionary) -> Result<()> {
        let mut form = self.objects.dictionary(catalog, "AcroForm")?;
        let count = form.len();
        form.remove(b"NeedAppearances");
        // The pages of such files are not those of the document.
        let is_dynamic = self.objects.entry(catalog, "NeedsRendering")? == Object::Boolean(true);
        if !is_dynamic {
            catalog.remove(b"NeedsRendering");
            if form.remove(b"XFA").is_some() {
                self.changes.lost("the XFA version of the form was removed");
            }
        }
        if form.len() < count {
            self.store(catalog, "AcroForm", form);
        }
        Ok(())
    }

    fn layers(&mut self, catalog: &mut Dictionary) -> Result<()> {
        let mut properties = self.objects.dictionary(catalog, "OCProperties")?;
        if properties.is_empty() {
            return Ok(());
        }
        let groups: Vec<ObjectId> = match self.objects.entry(&properties, "OCGs")? {
            Object::Array(list) => list.iter().filter_map(Object::as_reference).collect(),
            _ => Vec::new(),
        };
        let mut names = BTreeMap::new();
        let mut standard = self.objects.dictionary(&properties, "D")?;
        self.configuration(&mut standard, &groups, &mut names)?;
        self.store(&mut properties, "D", standard);
        if let Object::Array(list) = self.objects.entry(&properties, "Configs")? {
            let mut out = Vec::new();
            for item in &list {
                let Object::Dictionary(mut dict) = self.objects.resolve(item)? else { continue };
                self.configuration(&mut dict, &groups, &mut names)?;
                out.push(dict.into());
            }
            properties.set("Configs", Object::Array(out));
        }
        self.store(catalog, "OCProperties", properties);
        Ok(())
    }

    fn configuration(
        &mut self,
        dict: &mut Dictionary,
        groups: &[ObjectId],
        names: &mut BTreeMap<String, u32>,
    ) -> Result<()> {
        let stated = match self.objects.entry(dict, "Name")? {
            Object::String(s) => telchar_syntax::read_text_string(s.as_bytes()),
            _ => String::new(),
        };
        let base = if stated.is_empty() { "Layers".to_owned() } else { stated.clone() };
        let mut name = base.clone();
        while names.contains_key(&name) {
            // Many configurations can have the same name.
            let number = names.entry(base.clone()).or_insert(2);
            name = format!("{base} {number}");
            *number += 1;
        }
        names.insert(name.clone(), 2);
        if name != stated {
            dict.set("Name", encode_text_string(&name));
            self.changes.fixed("a configuration of layers got a name");
        }
        if self.is_old() && dict.remove(b"AS").is_some() {
            self.changes.lost("layers no longer change automatically, for example for printing");
        }
        if let Object::Array(mut order) = self.objects.entry(dict, "Order")? {
            let mut listed = BTreeSet::new();
            self.listed(&order, MAX_NESTING, &mut listed)?;
            let count = order.len();
            order.extend(groups.iter().filter(|id| !listed.contains(id)).map(|&id| Object::from(id)));
            if order.len() > count {
                self.changes.fixed("layers that viewers did not list are listed now");
                dict.set("Order", Object::Array(order));
            }
        }
        Ok(())
    }

    fn listed(&self, order: &[Object], depth: usize, out: &mut BTreeSet<ObjectId>) -> Result<()> {
        let Some(depth) = depth.checked_sub(1) else { return Ok(()) };
        for item in order {
            // Each list once, however often others name it.
            if item.as_reference().is_some_and(|id| !out.insert(id)) {
                continue;
            }
            if let Object::Array(nested) = self.objects.resolve(item)? {
                self.listed(&nested, depth, out)?;
            }
        }
        Ok(())
    }

    /// Removes additional actions (`AA`) that PDF/A does not permit.
    /// `is_restricted` for those of which the standard names the events.
    fn events(&mut self, owner: &mut Dictionary, is_restricted: bool) -> Result<()> {
        if !owner.contains_key("AA") {
            return Ok(());
        }
        let events = self.objects.dictionary(owner, "AA")?;
        let mut kept = Dictionary::new();
        for (key, value) in events.iter() {
            let is_permitted = !is_restricted || (!self.is_old() && permits_event(key));
            if is_permitted {
                if let Some(action) = self.permitted(value)? {
                    kept.insert(key.clone(), action);
                }
            } else {
                self.changes.lost("actions for an event were removed");
            }
        }
        if kept == events {
            return Ok(());
        }
        owner.remove(b"AA");
        if !kept.is_empty() {
            owner.set("AA", kept);
        }
        Ok(())
    }

    /// Removes the action of an entry if PDF/A does not permit it.
    fn action(&mut self, owner: &mut Dictionary, key: &'static str) -> Result<()> {
        let Some(value) = owner.get(key).cloned() else { return Ok(()) };
        match self.permitted(&value)? {
            Some(kept) => owner.set(key, kept),
            None => drop(owner.remove(key.as_bytes())),
        }
        Ok(())
    }

    /// An action without those that PDF/A does not permit, or nothing. What
    /// follows an action (`Next`) stays.
    fn permitted(&mut self, action: &Object) -> Result<Option<Object>> {
        let (mut chain, mut seen) = (Vec::new(), BTreeSet::new());
        let mut pending = vec![(action.clone(), MAX_NESTING)];
        while let Some((object, depth)) = pending.pop() {
            let Some(depth) = depth.checked_sub(1) else { continue };
            if object.as_reference().is_some_and(|id| !seen.insert(id)) {
                continue;
            }
            match self.objects.resolve(&object)? {
                Object::Array(items) => pending.extend(items.into_iter().rev().map(|o| (o, depth))),
                Object::Dictionary(dict) => {
                    pending.extend(dict.get("Next").cloned().map(|o| (o, depth)));
                    chain.push((object, dict));
                }
                _ => {}
            }
        }
        let count = chain.len();
        chain.retain(|(_, dict)| {
            let kind =
                dict.get_name("S").map(|s| String::from_utf8_lossy(s.as_bytes()).into_owned()).unwrap_or_default();
            let is_permitted = permits_action(self.level, &kind, dict);
            if !is_permitted {
                self.changes.lost(&match kind.as_str() {
                    "JavaScript" => "a script was removed".to_owned(),
                    _ => format!("an action of the type {kind} was removed"),
                });
            }
            is_permitted
        });
        if chain.len() == count {
            return Ok(Some(action.clone()));
        }
        // The order in which they are performed stays the same.
        let mut next: Option<Object> = None;
        for (_, mut dict) in chain.into_iter().rev() {
            dict.remove(b"Next");
            if let Some(next) = next {
                dict.set("Next", next);
            }
            next = Some(dict.into());
        }
        Ok(next)
    }

    /// Repairs pages and their annotations.
    pub(crate) fn pages(&mut self, pages: &[PageInfo]) -> Result<()> {
        for page in pages {
            let mut dict = self.objects.get(page.id)?.and_then(dictionary_of).unwrap_or_else(|| page.dict.clone());
            if !dict.contains_key("Resources") {
                dict.set("Resources", page.resources.clone());
            }
            self.form_resources(&page.resources)?;
            if dict.remove(b"PresSteps").is_some() {
                self.changes.lost("the steps of a presentation were removed");
            }
            self.events(&mut dict, true)?;
            if let Object::Array(list) = self.objects.entry(&dict, "Annots")? {
                let mut annotations = Vec::with_capacity(list.len());
                for item in list {
                    let Object::Dictionary(old) = self.objects.resolve(&item)? else {
                        self.changes.fixed("an entry that is no annotation was removed");
                        continue;
                    };
                    let mut new = old.clone();
                    self.annotation(&mut new)?;
                    annotations.push(match item.as_reference() {
                        Some(id) => {
                            if new != old {
                                self.objects.set(id, new);
                            }
                            item
                        }
                        None => self.objects.add(new).into(),
                    });
                }
                dict.set("Annots", Object::Array(annotations));
            }
            self.objects.set(page.id, dict);
        }
        Ok(())
    }

    /// Form XObjects without resources use those of the page (Table 93),
    /// which PDF/A does not permit.
    fn form_resources(&mut self, page: &Dictionary) -> Result<()> {
        // One object for all of them, as there can be many.
        let mut shared = None;
        // Such a form paints forms of the page as well, which are in the same list.
        for (_, object) in self.objects.dictionary(page, "XObject")?.iter() {
            let Some((id, mut stream)) = self.objects.stream(object)? else { continue };
            if !stream.dict.get_name("Subtype").is_some_and(|s| *s == "Form") || stream.dict.contains_key("Resources") {
                continue;
            }
            let shared = *shared.get_or_insert_with(|| self.objects.add(page.clone()));
            stream.dict.set("Resources", shared);
            self.objects.set(id, stream);
            self.changes.fixed("a part of a page got resources of its own");
        }
        Ok(())
    }

    fn annotation(&mut self, dict: &mut Dictionary) -> Result<()> {
        let kind = dict.get_name("Subtype").map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
        let mut kind = kind.unwrap_or_default();
        // PDF/A-4 without embedded files: there is another level for them.
        let is_file = kind == "FileAttachment";
        if !permits_annotation(self.level, &kind) && !is_file {
            self.changes.lost(&format!("an annotation of the type {kind} was replaced by its picture"));
            let old = std::mem::take(dict);
            for key in COMMON_ENTRIES {
                if let Some(value) = old.get(key) {
                    dict.set(key, value.clone());
                }
            }
            if let Some(flags) = old.get("F") {
                dict.set("F", flags.clone());
            }
            dict.set("Subtype", Object::name("Stamp"));
            "Stamp".clone_into(&mut kind);
            if !self.objects.dictionary(dict, "AP")?.contains_key("N") {
                self.set_empty_look(dict, false)?;
            }
        }
        let field = crate::form_reader::inherited(self.objects.file, dict, "FT")?;
        let field = if kind == "Widget" { field.and_then(|o| o.as_name().cloned()) } else { None };
        let is_button = field.as_ref().is_some_and(|n| *n == "Btn");
        self.flags(dict, &kind, is_button)?;
        self.look(dict, &kind, is_button, field.is_some_and(|n| n == "Sig"))?;
        if kind == "Widget" {
            if dict.remove(b"A").is_some() {
                self.changes.lost("the action of a form field was removed");
            }
            self.field_events(dict)?;
        } else {
            self.events(dict, !self.is_old())?;
        }
        Ok(())
    }

    /// PDF/A-3 permits no scripts of fields.
    fn field_events(&mut self, dict: &mut Dictionary) -> Result<()> {
        if !self.is_old() {
            return self.events(dict, false);
        }
        if dict.remove(b"AA").is_some() {
            self.changes.lost("the scripts and actions of a form field were removed");
        }
        Ok(())
    }

    fn flags(&mut self, dict: &mut Dictionary, kind: &str, is_button: bool) -> Result<()> {
        let stated = self.objects.entry(dict, "F")?.as_integer();
        if kind == "Popup" {
            dict.remove(b"F");
            return Ok(());
        }
        let flags = stated.unwrap_or(0);
        let new = (flags | PRINT) & !FORBIDDEN_FLAGS;
        if stated == Some(new) {
            return Ok(());
        }
        dict.set("F", new);
        if flags & HIDDEN != 0 || flags & (NO_VIEW | PRINT) == NO_VIEW {
            // Such annotations shall not be hidden, but can be empty.
            self.set_empty_look(dict, is_button)?;
            self.changes.lost("a hidden annotation is empty now");
        } else if flags & NO_VIEW != 0 {
            self.changes.fixed("an annotation for printing is also shown on the screen now");
        } else if kind == "Link" {
            self.changes.fixed("a link got the flag for printing");
        } else {
            self.changes.fixed("an annotation is also printed now");
        }
        Ok(())
    }

    /// An appearance that shows nothing, for buttons with the same states.
    fn set_empty_look(&mut self, dict: &mut Dictionary, is_button: bool) -> Result<()> {
        let area = Rect::from_object(&self.objects.entry(dict, "Rect")?).unwrap_or(Rect::from_size(0.0, 0.0));
        let empty = Dictionary::new()
            .with("Type", Object::name("XObject"))
            .with("Subtype", Object::name("Form"))
            .with("BBox", numbers(&[0.0, 0.0, area.width(), area.height()]))
            .with("Resources", Dictionary::new());
        let empty = self.objects.add(Stream::new(empty, Vec::new()));
        let looks = self.objects.dictionary(dict, "AP")?;
        let mut states = Dictionary::new();
        if is_button {
            for (state, _) in self.objects.dictionary(&looks, "N")?.iter() {
                states.insert(state.clone(), empty);
            }
            if states.is_empty() {
                states.set("Off", empty);
            }
            dict.set("AP", Dictionary::new().with("N", states));
        } else {
            dict.set("AP", Dictionary::new().with("N", empty));
        }
        Ok(())
    }

    fn look(&mut self, dict: &mut Dictionary, kind: &str, is_button: bool, is_signature: bool) -> Result<()> {
        if !dict.contains_key("AP") {
            if is_signature {
                self.set_empty_look(dict, false)?;
                self.changes.fixed("an empty signature field got an appearance");
            }
            return Ok(());
        }
        let looks = self.objects.dictionary(dict, "AP")?;
        let Some(mut normal) = looks.get("N").cloned() else {
            if kind == "Link" {
                dict.remove(b"AP");
            }
            return Ok(());
        };
        let mut is_changed = looks.len() > 1;
        if is_changed {
            self.changes.lost("the looks of an annotation under the mouse were removed");
        }
        let is_stream = self.objects.stream(&normal)?.is_some();
        if is_button && is_stream {
            normal = Dictionary::new().with("Default", normal).into();
            dict.set("AS", Object::name("Default"));
            self.changes.fixed("the appearance of a button got a state");
            is_changed = true;
        } else if !is_button && !is_stream {
            let states = self.objects.dictionary(&looks, "N")?;
            let chosen =
                self.objects.entry(dict, "AS")?.as_name().and_then(|s| states.get_bytes(s.as_bytes()).cloned());
            if let Some(chosen) = chosen {
                normal = chosen;
                dict.remove(b"AS");
                self.changes.fixed("the states of an annotation were replaced by the current one");
                is_changed = true;
            }
        }
        if is_changed {
            dict.set("AP", Dictionary::new().with("N", normal));
        }
        Ok(())
    }

    /// Repairs all other objects.
    pub(crate) fn everything(&mut self, root: ObjectId) -> Result<()> {
        let mut files = Files::default();
        for (id, path) in self.objects.reachable_by(&[("", root)], &last_keys)? {
            match self.objects.get(id)? {
                Some(IndirectBody::Object(mut object)) => {
                    let old = object.clone();
                    self.object(&mut object, &path, Some(id), &mut files, MAX_NESTING)?;
                    if object != old {
                        self.objects.set(id, object);
                    }
                }
                Some(IndirectBody::Stream(mut stream)) => {
                    let old = stream.dict.clone();
                    self.entries(&mut stream.dict, &path, &mut files, MAX_NESTING)?;
                    self.dictionary(&mut stream.dict, &path, Some(id), &mut files)?;
                    self.stream_entries(&mut stream.dict);
                    if let Some(recoded) = self.recoded(&stream)? {
                        self.changes
                            .fixed("data with a filter that PDF/A does not permit were stored with another one");
                        self.objects.set(id, recoded);
                    } else if stream.dict != old {
                        self.objects.set(id, stream);
                    }
                }
                None => {}
            }
        }
        let missing: Vec<Object> = files.embedded.difference(&files.associated).map(|&id| id.into()).collect();
        if self.is_old() && !missing.is_empty() {
            let mut catalog = self.objects.get(root)?.and_then(dictionary_of).unwrap_or_default();
            let mut list = match self.objects.entry(&catalog, "AF")? {
                Object::Array(list) => list,
                _ => Vec::new(),
            };
            missing.iter().for_each(|_| self.changes.fixed("an attached file is associated with the document now"));
            list.extend(missing);
            catalog.set("AF", Object::Array(list));
            self.objects.set(root, catalog);
        }
        Ok(())
    }

    fn object(
        &mut self,
        object: &mut Object,
        path: &str,
        id: Option<ObjectId>,
        files: &mut Files,
        depth: usize,
    ) -> Result<()> {
        let Some(depth) = depth.checked_sub(1) else { return Ok(()) };
        match object {
            Object::Array(items) => {
                for item in items {
                    self.object(item, path, None, files, depth)?;
                }
            }
            Object::Dictionary(dict) => {
                self.entries(dict, path, files, depth)?;
                self.dictionary(dict, path, id, files)?;
                // Only objects of their own can be associated.
                if id.is_none() && dict.contains_key("EF") {
                    let id = self.objects.add(std::mem::take(dict));
                    files.embedded.insert(id);
                    *object = id.into();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn entries(&mut self, dict: &mut Dictionary, path: &str, files: &mut Files, depth: usize) -> Result<()> {
        let keys: Vec<Name> = dict.iter().map(|(key, _)| key.clone()).collect();
        for key in keys {
            let Some(old @ (Object::Array(_) | Object::Dictionary(_))) = dict.get_bytes(key.as_bytes()) else {
                continue;
            };
            let mut value = old.clone();
            self.object(&mut value, &last_keys(path, key.as_bytes()), None, files, depth)?;
            dict.insert(key, value);
        }
        Ok(())
    }

    fn dictionary(&mut self, dict: &mut Dictionary, path: &str, id: Option<ObjectId>, files: &mut Files) -> Result<()> {
        // PDF/A-3 does not know document parts, which are new in PDF 2.0.
        if !(self.is_old() && dict.has_type("DPart"))
            && let Object::Array(list) = self.objects.entry(dict, "AF")?
        {
            files.associated.extend(list.iter().filter_map(Object::as_reference));
        }
        if dict.contains_key("EF") {
            files.embedded.extend(id);
            self.embedded_file(dict)?;
        } else if self.is_old() && dict.has_type("Filespec") {
            // Optional for files that are elsewhere, and PDF/A-3 has rules for
            // all that are named so.
            dict.remove(b"Type");
        }
        if path.rsplit('.').next() == Some("Resources") && !dict.contains_key("EF") {
            self.default_colors(dict)?;
        }
        if dict.has_type("ExtGState") || is_entry_of(path, "ExtGState") {
            self.state(dict)?;
        }
        if dict.has_type("Font") || is_entry_of(path, "Font") {
            self.font(dict)?;
        }
        if dict.has_type("FontDescriptor") {
            for key in ["CIDSet", "CharSet"] {
                if dict.remove(key.as_bytes()).is_some() {
                    self.changes.fixed("an optional list of the glyphs in a font was removed");
                }
            }
        }
        if dict.contains_key("FT") || dict.contains_key("T") && dict.contains_key("Kids") {
            self.field_events(dict)?;
        }
        // Structure elements have attributes there, with an owner (O).
        if let Object::Dictionary(action) = self.objects.entry(dict, "A")?
            && action.get_name("S").is_some()
            && !action.contains_key("O")
        {
            self.action(dict, "A")?;
        }
        if dict.contains_key("DestOutputProfile") && dict.remove(b"DestOutputProfileRef").is_some() {
            self.changes.fixed("a reference to a profile outside the file was removed");
        }
        Ok(())
    }

    fn embedded_file(&mut self, dict: &mut Dictionary) -> Result<()> {
        let names = (dict.get("F").cloned(), dict.get("UF").cloned());
        match names {
            (Some(name), None) => dict.set("UF", name),
            (None, Some(name)) => dict.set("F", name),
            (None, None) => {
                for key in ["F", "UF"] {
                    dict.set(key, encode_text_string("attachment"));
                }
            }
            _ => {}
        }
        if self.objects.entry(dict, "AFRelationship")?.as_name().is_none() {
            dict.set("AFRelationship", Object::name("Unspecified"));
            self.changes.fixed("an attached file states now that its relationship is not known");
        }
        let embedded = self.objects.dictionary(dict, "EF")?;
        for (_, object) in embedded.iter() {
            let Some((id, mut stream)) = self.objects.stream(object)? else { continue };
            if !is_media_type(stream.dict.get_name("Subtype").map(Name::as_bytes).unwrap_or_default()) {
                stream.dict.set("Subtype", Object::name("application/octet-stream"));
                self.objects.set(id, stream);
                self.changes.fixed("an attached file of unknown type is marked as data");
            }
        }
        Ok(())
    }

    fn default_colors(&mut self, resources: &mut Dictionary) -> Result<()> {
        let Some(default) = self.default_rgb.clone() else { return Ok(()) };
        let mut spaces = self.objects.dictionary(resources, "ColorSpace")?;
        if !spaces.contains_key("DefaultRGB") {
            spaces.set("DefaultRGB", default);
            resources.set("ColorSpace", spaces);
        }
        Ok(())
    }

    fn state(&mut self, dict: &mut Dictionary) -> Result<()> {
        let is_identity = |object: &Object| {
            let list = object.as_array().unwrap_or(std::slice::from_ref(object));
            list.iter().all(|o| o.as_name().is_some_and(|n| *n == "Identity"))
        };
        // TR2 takes precedence (Table 57).
        if dict.contains_key("TR2") || is_identity(&self.objects.entry(dict, "TR")?) {
            dict.remove(b"TR");
        }
        if is_identity(&self.objects.entry(dict, "TR2")?) {
            dict.remove(b"TR2");
        }
        for key in ["HTP", "HTO"] {
            dict.remove(key.as_bytes());
        }
        let halftone = match self.objects.entry(dict, "HT")? {
            Object::Dictionary(halftone) => Some(halftone),
            Object::Reference(id) => match self.objects.get(id)? {
                Some(IndirectBody::Stream(stream)) => Some(stream.dict),
                _ => None,
            },
            _ => None,
        };
        let is_plain = |d: &Dictionary| {
            d.get("HalftoneType").and_then(Object::as_integer) == Some(1)
                && !d.contains_key("HalftoneName")
                && !d.contains_key("TransferFunction")
        };
        if halftone.is_some_and(|d| !is_plain(&d)) {
            dict.remove(b"HT");
            self.changes.lost("a halftone for a certain printer was removed");
        }
        let mode = self.objects.entry(dict, "BM")?;
        if mode != Object::Null {
            let list = mode.as_array().unwrap_or(std::slice::from_ref(&mode));
            let is_known = |o: &&Object| o.as_name().is_some_and(|n| is_one_of(n, &BLEND_MODES));
            if !list.iter().all(|o| is_known(&o)) {
                // Viewers take the first one that they know (11.3.5).
                let known = list.iter().find(is_known).cloned();
                dict.set("BM", known.unwrap_or_else(|| Object::name("Normal")));
                self.changes.fixed("an unknown blend mode was replaced by the one that viewers use instead");
            }
        }
        self.intent(dict, "RI")
    }

    /// Unknown rendering intents mean `RelativeColorimetric` (8.6.5.8).
    fn intent(&mut self, dict: &mut Dictionary, key: &'static str) -> Result<()> {
        let is_unknown = self.objects.entry(dict, key)?.as_name().is_some_and(|n| !is_one_of(n, &INTENTS));
        if is_unknown {
            dict.set(key, Object::name("RelativeColorimetric"));
            self.changes.fixed("an unknown rendering intent was replaced by the one that viewers use instead");
        }
        Ok(())
    }

    fn font(&mut self, dict: &mut Dictionary) -> Result<()> {
        if let Some((_, new)) = self.fonts.iter().find(|(old, _)| old == dict) {
            *dict = new.clone();
        }
        let kind = dict.get_name("Subtype").cloned();
        let is_font = |n: &Name| is_one_of(n, &["Type0", "Type1", "MMType1", "TrueType", "Type3"]);
        if kind.as_ref().is_some_and(is_font) && !dict.contains_key("Type") {
            dict.set("Type", Object::name("Font"));
        }
        // Identity is the default (Table 115).
        let is_embedded = self.objects.dictionary(dict, "FontDescriptor")?.contains_key("FontFile2");
        if kind.is_some_and(|n| n == "CIDFontType2") && is_embedded && !dict.contains_key("CIDToGIDMap") {
            dict.set("CIDToGIDMap", Object::name("Identity"));
            self.changes.fixed("a font states now how its glyphs are numbered");
        }
        if dict.get_name("Subtype").is_some_and(|n| *n == "Type3") {
            self.missing_procedures(dict)?;
        }
        Ok(())
    }

    /// A glyph of a Type 3 font without a procedure shows nothing (9.6.4), as
    /// one whose procedure is empty.
    fn missing_procedures(&mut self, dict: &mut Dictionary) -> Result<()> {
        let mut procedures = self.objects.dictionary(dict, "CharProcs")?;
        let encoding = self.objects.dictionary(dict, "Encoding")?;
        let widths = self.objects.numbers(dict, "Widths")?.unwrap_or_default();
        let first = dict.get_integer("FirstChar").unwrap_or(0);
        let (mut code, mut added) = (0i64, false);
        for item in self.objects.entry(&encoding, "Differences")?.as_array().unwrap_or_default() {
            match item {
                Object::Integer(number) => code = *number,
                Object::Name(name) => {
                    let index = code.checked_sub(first).and_then(|i| usize::try_from(i).ok());
                    code = code.saturating_add(1);
                    let Some(width) = index.and_then(|i| widths.get(i)) else { continue };
                    if *name != ".notdef" && procedures.get_bytes(name.as_bytes()).is_none() {
                        let empty = Stream::new(Dictionary::new(), format!("{width} 0 d0").into_bytes());
                        procedures.insert(name.clone(), self.objects.add(empty));
                        added = true;
                    }
                }
                _ => {}
            }
        }
        if added {
            dict.set("CharProcs", procedures);
            self.changes.fixed("glyphs of a font that show nothing have a procedure now");
        }
        Ok(())
    }

    fn stream_entries(&mut self, dict: &mut Dictionary) {
        let is = |dict: &Dictionary, name: &str| dict.get_name("Subtype").is_some_and(|n| *n == name);
        if is(dict, "Image") {
            if dict.get("Interpolate") == Some(&Object::Boolean(true)) {
                dict.remove(b"Interpolate");
                self.changes.fixed("an image no longer asks viewers to smooth it");
            }
            if dict.remove(b"Alternates").is_some() {
                self.changes.lost("other versions of an image were removed");
            }
            // This cannot fail for direct names; others are very unusual.
            _ = self.intent(dict, "Intent");
        }
        if is(dict, "Form") && dict.remove(b"Ref").is_some() {
            self.changes.lost("a reference to a page of another file was removed; its picture stays");
        }
        if (is(dict, "Form") || is(dict, "Image")) && dict.remove(b"OPI").is_some() {
            self.changes.lost("information about better images elsewhere (OPI) was removed");
        }
    }

    /// The stream without filters that PDF/A does not permit.
    fn recoded(&self, stream: &Stream) -> Result<Option<Stream>> {
        if stream.is_external() || !stream.dict.contains_key("Filter") {
            return Ok(None);
        }
        let Ok(pipeline) = crate::decode::resolved_pipeline(&self.objects, &stream.dict, ["Filter", "DecodeParms"])
        else {
            return Ok(None);
        };
        if !pipeline.iter().any(|spec| matches!(spec.name.as_bytes(), b"LZWDecode" | b"Crypt")) {
            return Ok(None);
        }
        let general = pipeline.iter().take_while(|spec| !is_image_filter(&spec.name)).count();
        let pipeline: Vec<_> = pipeline.into_iter().enumerate().filter(|(_, s)| s.name != "Crypt").collect();
        let before: Vec<_> = pipeline.iter().filter(|(i, _)| *i < general).map(|(_, s)| s.clone()).collect();
        let Ok(data) = telchar_filters::decode_data(&stream.data, &before, &DecodeLimits::default()) else {
            return Ok(None);
        };
        let mut dict = stream.dict.clone();
        let parameters = match self.objects.entry(&dict, "DecodeParms")? {
            Object::Array(items) => items,
            one => vec![one],
        };
        for key in ["Filter", "DecodeParms", "DL", "Length"] {
            dict.remove(key.as_bytes());
        }
        // Data of images stay as they are.
        let images: Vec<_> = pipeline.into_iter().filter(|(i, _)| *i >= general).collect();
        if images.is_empty() {
            dict.set("Filter", Object::name("FlateDecode"));
            return Ok(Some(Stream::new(dict, encode_zlib(&data, Level::Best))));
        }
        let own = images.iter().map(|(i, _)| parameters.get(*i).cloned().unwrap_or(Object::Null)).collect();
        dict.set("Filter", Object::Array(images.into_iter().map(|(_, s)| Object::Name(s.name)).collect()));
        dict.set("DecodeParms", Object::Array(own));
        Ok(Some(Stream::new(dict, data)))
    }
}
