//! Finding changes that were made after signing and are not permitted
//! (ISO 32000-2 12.8.2.2.2).
//!
//! The signed revision and the current one are compared object by object,
//! starting from the catalog. Every difference is forbidden unless a rule
//! below says that it belongs to a permitted change, so that unknown kinds of
//! changes are never overlooked.

use crate::fields::{FormField, LockedFields, form};
use crate::navigation::read_tree;
use crate::reader::{Document, PageInfo};
use crate::signature::AllowedChanges;
use crate::standard::StandardType;
use crate::tags::{StructureKid, StructureTree};
use crate::template::{annotations_of, is_widget, widget_field};
use crate::verify::is_time_stamp;
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::{PdfFile, Version, XrefEntry};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result, decode_text_string};

/// Differences that are listed at most.
const MAX_CHANGES: usize = 50;
/// `Ff` bits (Tables 227 and 229).
const READ_ONLY: i64 = 1;
const PUSH_BUTTON: i64 = 1 << 16;

/// What an object of the signed revision is.
#[derive(Clone, Copy)]
enum Role {
    /// Page with this index.
    Page(usize),
    /// Annotation that is no form field.
    Annotation,
    /// Node of the field tree, or a widget of it.
    Field(usize),
    /// The root or an element of the logical structure, whose children are
    /// compared separately.
    Structure,
}

/// How an object was reached. Objects can have several roles, and what a rule
/// permits for one of them holds only where the object has this role.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Route {
    Document,
    /// Through an entry that names annotations.
    Annotation,
    /// As a part of what is painted, for which no role counts.
    Painted,
}

impl Route {
    /// The route to the value of an entry.
    fn below(self, key: &[u8]) -> Self {
        match key {
            _ if self == Self::Painted => self,
            b"Resources" | b"Contents" | b"AP" | b"MK" | b"OCProperties" => Self::Painted,
            // Object references of the logical structure (14.7.5.3), markup
            // annotations (12.5.6.2), actions (12.6.4) and 3D content.
            b"Obj" | b"IRT" | b"Popup" | b"T" | b"AN" | b"Annotation" | b"TA" | b"3DA" => Self::Annotation,
            _ => Self::Document,
        }
    }
}

/// Entries that a page inherits (Table 31), and those that differ between a
/// template and a page made from it.
const INHERITED: [&[u8]; 4] = [b"MediaBox", b"CropBox", b"Rotate", b"Resources"];
const INSTANTIATED: [&[u8]; 4] = [b"Type", b"Parent", b"TemplateInstantiated", b"Annots"];

struct Comparison<'x, 'a> {
    old: &'x PdfFile<'a>,
    new: &'x PdfFile<'a>,
    allowed: AllowedChanges,
    locked: Option<&'x LockedFields>,
    fields: Vec<FormField>,
    roles: BTreeMap<ObjectId, Role>,
    /// The route to the values that are compared now.
    route: Route,
    visited: BTreeSet<(Route, ObjectId, ObjectId)>,
    pending: Vec<(String, Route, ObjectId, ObjectId)>,
    changes: Vec<String>,
    /// Whether pages were made from templates, so that the page tree differs.
    grown: bool,
}

/// Lists the changes from `signed` to `current` that are not permitted.
pub(crate) fn forbidden_changes(
    signed: &Document<'_>,
    current: &Document<'_>,
    allowed: AllowedChanges,
    locked: Option<&LockedFields>,
) -> Result<Vec<String>> {
    let pages = signed.pages()?;
    let mut comparison = compare(signed, current, &pages, allowed, locked)?;
    comparison.run(signed, current, &pages)?;
    Ok(comparison.changes)
}

/// Counts the changes between two revisions for `Changes` (Table 255): pages
/// altered, fields altered and fields filled in.
pub(crate) fn count_changes(signed: &Document<'_>, current: &Document<'_>) -> Result<[i64; 3]> {
    let pages = signed.pages()?;
    let mut comparison = compare(signed, current, &pages, AllowedChanges::None, None)?;
    // Only the contents of the pages count.
    comparison.roles.clear();
    let old_pages: BTreeMap<ObjectId, &PageInfo> = pages.iter().map(|p| (p.id, p)).collect();
    let new_pages = current.pages()?;
    let mut common = 0;
    let mut altered = 0;
    for page in &new_pages {
        let Some(old) = old_pages.get(&page.id) else {
            altered += 1;
            continue;
        };
        common += 1;
        let before = comparison.visited.clone();
        comparison.page("", old, page);
        comparison.work();
        if !comparison.changes.is_empty() {
            altered += 1;
            comparison.changes.clear();
            comparison.visited = before;
        }
    }
    altered += pages.len() - common;

    let (old_fields, new_fields) = (signed.form_fields()?, current.form_fields()?);
    let old_fields: BTreeMap<ObjectId, &FormField> =
        old_fields.iter().filter(|f| f.terminal).map(|f| (f.id, f)).collect();
    let (mut common, mut changed, mut filled) = (0, 0, 0);
    for field in new_fields.iter().filter(|f| f.terminal) {
        let Some(old) = old_fields.get(&field.id) else {
            changed += 1;
            continue;
        };
        common += 1;
        comparison.visited.clear();
        let get = |v: &Option<Object>| v.clone().unwrap_or(Object::Null);
        comparison.values("", &get(&old.value), &get(&field.value));
        comparison.work();
        filled += usize::from(!comparison.changes.is_empty());
        comparison.changes.clear();
        comparison.dictionaries("", &old.dict, &field.dict, &|key| {
            matches!(key, b"V" | b"RV" | b"AP" | b"AS" | b"I" | b"M" | b"P" | b"Parent" | b"Kids")
        });
        comparison.work();
        changed += usize::from(!comparison.changes.is_empty());
        comparison.changes.clear();
    }
    changed += old_fields.len() - common;
    Ok([altered, changed, filled].map(|n| i64::try_from(n).unwrap_or(i64::MAX)))
}

fn compare<'x, 'a>(
    signed: &'x Document<'a>,
    current: &'x Document<'a>,
    pages: &[PageInfo],
    allowed: AllowedChanges,
    locked: Option<&'x LockedFields>,
) -> Result<Comparison<'x, 'a>> {
    let fields = signed.form_fields()?;
    let mut roles = BTreeMap::new();
    for (i, page) in pages.iter().enumerate() {
        for annotation in annotations(signed.file(), page)? {
            if let Some(id) = annotation.as_reference() {
                roles.insert(id, Role::Annotation);
            }
        }
        roles.insert(page.id, Role::Page(i));
    }
    for (i, field) in fields.iter().enumerate() {
        roles.extend(field.widgets.iter().chain([&field.id]).map(|&id| (id, Role::Field(i))));
    }
    Ok(Comparison {
        old: signed.file(),
        new: current.file(),
        allowed,
        locked,
        fields,
        roles,
        route: Route::Document,
        visited: BTreeSet::new(),
        pending: Vec::new(),
        changes: Vec::new(),
        grown: false,
    })
}

fn annotations(file: &PdfFile<'_>, page: &PageInfo) -> Result<Vec<Object>> {
    let list = page.dict.get("Annots").map(|o| file.resolve(o)).transpose()?;
    Ok(list.as_ref().and_then(Object::as_array).unwrap_or_default().to_vec())
}

fn dictionary(file: &PdfFile<'_>, object: Option<&Object>) -> Option<Dictionary> {
    file.resolve(object?).ok()?.as_dictionary().cloned()
}

const STRUCTURE: &str = "the logical structure";

/// The children of a structure element or of the root.
fn children(file: &PdfFile<'_>, element: &Dictionary) -> Result<Vec<Object>> {
    Ok(match element.get("K") {
        // A single child keeps its reference.
        Some(k) => match file.resolve(k)? {
            Object::Array(items) => items,
            Object::Null => Vec::new(),
            _ => vec![k.clone()],
        },
        None => Vec::new(),
    })
}

/// Whether a child of a structure element stands for some of these
/// annotations and for nothing else.
fn belongs(
    file: &PdfFile<'_>,
    tree: &StructureTree,
    index: &BTreeMap<ObjectId, usize>,
    kid: &Object,
    annotations: &BTreeSet<ObjectId>,
) -> bool {
    let Some(element) = kid.as_reference().and_then(|id| index.get(&id)) else {
        let dict = dictionary(file, Some(kid)).unwrap_or_default();
        return dict.has_type("OBJR") && dict.get_reference("Obj").is_some_and(|id| annotations.contains(&id));
    };
    let mut pending = vec![*element];
    while let Some(i) = pending.pop() {
        let element = &tree.elements[i];
        let suits = matches!(element.standard, Some(StandardType::Annot | StandardType::Link | StandardType::Form));
        if !suits || element.kids.is_empty() {
            return false;
        }
        for kid in &element.kids {
            match kid {
                StructureKid::Element(i) => pending.push(*i),
                StructureKid::Object { object, .. } if annotations.contains(object) => {}
                _ => return false,
            }
        }
    }
    true
}

impl Comparison<'_, '_> {
    fn report(&mut self, change: impl Into<String>) {
        let change = change.into();
        if self.changes.len() < MAX_CHANGES && !self.changes.contains(&change) {
            self.changes.push(change);
        }
    }

    fn may(&self, change: AllowedChanges) -> bool {
        self.allowed >= change
    }

    fn run(&mut self, signed: &Document<'_>, current: &Document<'_>, pages: &[PageInfo]) -> Result<()> {
        let new_fields = current.form_fields()?;
        let new_pages = current.pages()?;
        let templates = signed.templates().unwrap_or_default();
        let from_templates = self.template_fields(&templates, pages, &new_pages, &new_fields)?;
        let added = self.added_fields(&new_fields, &from_templates);
        self.grown = self.may(AllowedChanges::FillForms) && self.instantiated(&templates, pages, &new_pages, &added)?;
        if self.grown {
            // A reader that relies on a wrong number would not show all
            // signed pages.
            current.check_counts(&mut |_, message| self.report(message));
            self.hidden_attributes(&new_pages);
        }
        self.form(signed, current, &added)?;
        self.catalog(signed, current, &added);
        if !self.structure(signed, current, (pages, &new_pages), &added)? {
            let get = |d: &Document<'_>| d.catalog().get("StructTreeRoot").cloned().unwrap_or(Object::Null);
            self.values(STRUCTURE, &get(signed), &get(current));
        }
        self.trailer();
        self.work();
        self.pages(pages, &new_pages, &added)?;
        self.inherited_values(&new_fields);
        self.work();
        Ok(())
    }

    /// Compares values that were reached in this way.
    fn along(&mut self, route: Route, compare: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.route, route);
        compare(self);
        self.route = outer;
    }

    /// Compares everything that was found so far.
    fn work(&mut self) {
        while let Some((what, route, old, new)) = self.pending.pop() {
            if self.changes.len() >= MAX_CHANGES {
                self.pending.clear();
                return;
            }
            self.along(route, |this| this.bodies(&what, old, new));
        }
    }

    /// The template from which a new page was made, according to its name.
    fn template_of<'t>(templates: &'t [(String, PageInfo)], page: &PageInfo) -> Option<&'t (String, PageInfo)> {
        let name = page.dict.get_name("TemplateInstantiated")?;
        let name = decode_text_string(name.as_bytes()).ok()?.text;
        templates.iter().find(|(known, _)| *known == name)
    }

    /// The new fields that belong to the widgets of pages made from
    /// templates (12.7.7), and those above them.
    fn template_fields(
        &mut self,
        templates: &[(String, PageInfo)],
        old: &[PageInfo],
        new: &[PageInfo],
        new_fields: &[FormField],
    ) -> Result<BTreeSet<ObjectId>> {
        let mut accepted = BTreeSet::new();
        if !self.may(AllowedChanges::FillForms) {
            return Ok(accepted);
        }
        // New widgets that are copies of those of a template.
        let mut widgets = BTreeSet::new();
        for page in new.iter().filter(|p| !old.iter().any(|o| o.id == p.id)) {
            let Some((_, template)) = Self::template_of(templates, page) else { continue };
            let mut candidates = annotations_of(self.new, page)?.into_iter().filter(|(_, d)| is_widget(d));
            for (id, widget) in annotations_of(self.old, template)?.into_iter().filter(|(_, d)| is_widget(d)) {
                for (other, copy) in candidates.by_ref() {
                    if self.is_copy((id, &widget), (other, &copy))? {
                        widgets.extend(other);
                        break;
                    }
                }
            }
        }
        // Parents come before their children.
        for field in new_fields.iter().rev().filter(|f| !matches!(self.roles.get(&f.id), Some(Role::Field(_)))) {
            let locked = self.locked.is_some_and(|l| l.contains(&field.name));
            let known = self.fields.iter().any(|f| f.name == field.name);
            let valid = if field.terminal {
                !field.widgets.is_empty() && field.widgets.iter().all(|id| widgets.contains(id))
            } else {
                let kids = field.dict.get("Kids").map(|o| self.new.resolve(o)).transpose()?;
                let kids = kids.as_ref().and_then(Object::as_array).unwrap_or_default();
                field.dict.iter().all(|(key, _)| matches!(key.as_bytes(), b"T" | b"Kids" | b"Parent"))
                    && kids.iter().all(|kid| kid.as_reference().is_some_and(|id| accepted.contains(&id)))
            };
            if valid && !locked && !known {
                accepted.insert(field.id);
            }
        }
        Ok(accepted)
    }

    /// Whether a widget and its field are copies of those of a template,
    /// except for what filling in a form changes.
    fn is_copy(
        &mut self,
        (old_id, old): (Option<ObjectId>, &Dictionary),
        (new_id, new): (Option<ObjectId>, &Dictionary),
    ) -> Result<bool> {
        let fields = (widget_field(self.old, old_id, old)?, widget_field(self.new, new_id, new)?);
        let (Some(old_field), Some(new_field)) = fields else { return Ok(false) };
        if is_widget(&old_field.dict) != is_widget(&new_field.dict) {
            return Ok(false);
        }
        let type_of = |d: &Dictionary| d.get_name("FT").map(|t| t.as_bytes().to_vec());
        let kind = type_of(&old_field.dict);
        let button =
            kind.as_deref() == Some(b"Btn") && old_field.dict.get_integer("Ff").unwrap_or(0) & PUSH_BUTTON != 0;
        let signature = kind.as_deref() == Some(b"Sig");
        let permitted = |key: &[u8]| match key {
            b"T" | b"Parent" | b"Kids" | b"P" | b"StructParent" => true,
            b"V" | b"RV" | b"AP" | b"AS" | b"I" | b"M" => !button,
            // A signer may lock fields, which only forbids more.
            b"Lock" => signature && !old_field.dict.contains_key("Lock"),
            _ => false,
        };
        let outer = (std::mem::take(&mut self.changes), std::mem::take(&mut self.pending), self.visited.clone());
        self.dictionaries("", old, new, &permitted);
        self.dictionaries("", &old_field.dict, &new_field.dict, &permitted);
        self.work();
        let same = self.changes.is_empty();
        (self.changes, self.pending, self.visited) = outer;
        Ok(same)
    }

    /// New fields are permitted for new signatures and on pages made from
    /// templates. Reports all others.
    fn added_fields<'n>(
        &mut self,
        new_fields: &'n [FormField],
        from_templates: &BTreeSet<ObjectId>,
    ) -> Vec<&'n FormField> {
        let mut added = Vec::new();
        for field in new_fields {
            if matches!(self.roles.get(&field.id), Some(Role::Field(_))) {
                continue;
            }
            let value = dictionary(self.new, field.value.as_ref());
            let signed = field.is_signature()
                && !field.dict.contains_key("Parent")
                && value.as_ref().is_some_and(|v| v.contains_key("ByteRange"));
            let time_stamp = value.as_ref().is_some_and(is_time_stamp) && self.is_invisible(field);
            let locked = self.locked.is_some_and(|l| l.contains(&field.name));
            // A signature does not need actions, which could run scripts.
            let active = field
                .widgets
                .iter()
                .chain([&field.id])
                .any(|&id| self.new.get_dictionary(id).is_ok_and(|d| d.contains_key("A") || d.contains_key("AA")));
            let known = self.fields.iter().any(|f| f.name == field.name);
            if from_templates.contains(&field.id)
                || signed && !known && !active && (time_stamp || self.may(AllowedChanges::FillForms) && !locked)
            {
                added.push(field);
            } else {
                self.report(format!("the form field {} was added", field.name));
            }
        }
        added
    }

    fn is_invisible(&self, field: &FormField) -> bool {
        field.widgets.iter().all(|&id| {
            let Ok(widget) = self.new.get_dictionary(id) else { return false };
            let rect = widget.get("Rect").and_then(|o| self.new.resolve(o).ok());
            rect.and_then(|r| crate::Rect::from_object(&r).ok()).is_some_and(|r| r.width() == 0.0 && r.height() == 0.0)
        })
    }

    fn form(&mut self, signed: &Document<'_>, current: &Document<'_>, added: &[&FormField]) -> Result<()> {
        let old_form = form(signed.file(), signed.catalog())?;
        let Some(new_form) = form(current.file(), current.catalog())? else {
            if old_form.is_some() {
                self.report("the form was removed");
            }
            return Ok(());
        };
        let existed = old_form.is_some();
        let old_form = old_form.unwrap_or_default();
        // New signature fields do not count as changes of the list.
        let list = |file: &PdfFile<'_>, form: &Dictionary| -> Result<Vec<Object>> {
            let list = form.get("Fields").map(|o| file.resolve(o)).transpose()?;
            Ok(list.as_ref().and_then(Object::as_array).unwrap_or_default().to_vec())
        };
        let old_list = list(self.old, &old_form)?;
        let mut new_list = list(self.new, &new_form)?;
        new_list.retain(|o| !o.as_reference().is_some_and(|id| added.iter().any(|f| f.id == id)));
        self.values("the list of form fields", &Object::Array(old_list), &Object::Array(new_list));

        let (old_flags, new_flags) = (old_form.get_integer("SigFlags"), new_form.get_integer("SigFlags"));
        if old_flags.unwrap_or(0) & !new_flags.unwrap_or(0) != 0 {
            self.report("the signature flags of the form were removed");
        }
        let fill = self.may(AllowedChanges::FillForms);
        if fill {
            // Filling in may need more fonts, but not other ones.
            let old = dictionary(self.old, old_form.get("DR")).unwrap_or_default();
            let new = dictionary(self.new, new_form.get("DR")).unwrap_or_default();
            for (kind, old) in old.iter() {
                let old = dictionary(self.old, Some(old)).unwrap_or_default();
                let new = dictionary(self.new, new.get_bytes(kind.as_bytes())).unwrap_or_default();
                for (name, old) in old.iter() {
                    let new = new.get_bytes(name.as_bytes()).unwrap_or(&Object::Null);
                    self.along(Route::Painted, |this| this.values("the resources of the form", old, new));
                }
            }
        }
        if fill {
            // New fields may calculate their values.
            let mut order = new_form.get("CO").map(|o| self.new.resolve(o)).transpose()?.unwrap_or(Object::Null);
            if let Object::Array(items) = &mut order {
                items.retain(|o| !o.as_reference().is_some_and(|id| added.iter().any(|f| f.id == id)));
                if items.is_empty() && !old_form.contains_key("CO") {
                    order = Object::Null;
                }
            }
            self.values("the calculation order", old_form.get("CO").unwrap_or(&Object::Null), &order);
        }
        self.dictionaries("the form", &old_form, &new_form, &|key| match key {
            b"Fields" | b"SigFlags" => true,
            b"CO" => fill,
            b"DR" | b"NeedAppearances" => fill,
            b"DA" => fill && !existed,
            _ => false,
        });
        Ok(())
    }

    fn catalog(&mut self, signed: &Document<'_>, current: &Document<'_>, added: &[&FormField]) {
        let version = |document: &Document<'_>| {
            document.catalog().get_name("Version").and_then(|n| Version::parse(n.as_bytes()).ok())
        };
        if version(current) < version(signed) {
            self.report("the version of the document was lowered");
        }
        // A certification after a document time-stamp.
        let permissions = dictionary(self.new, current.catalog().get("Perms"));
        let certified = !signed.catalog().contains_key("Perms")
            && self.may(AllowedChanges::FillForms)
            && permissions.is_some_and(|p| {
                let signature = p.get_reference("DocMDP");
                p.len() == 1
                    && signature.is_some()
                    && added.iter().any(|f| f.value.as_ref().and_then(Object::as_reference) == signature)
            });
        let fill = self.may(AllowedChanges::FillForms);
        let (old, new) = (signed.catalog(), current.catalog());
        let names: BTreeSet<&[u8]> = old.iter().chain(new.iter()).map(|(k, _)| k.as_bytes()).collect();
        for key in names {
            let permitted = match key {
                // Compared above.
                b"AcroForm" | b"Version" => true,
                // Not shown, and needed for long-term validation (12.8.2.2).
                b"DSS" | b"Extensions" => true,
                // Programs update the metadata when they save a document.
                b"Metadata" => fill,
                b"Perms" | b"Legal" => certified,
                // Compared separately.
                b"StructTreeRoot" => true,
                b"Pages" => self.grown,
                _ => false,
            };
            if !permitted {
                let what = format!("the catalog entry {}", String::from_utf8_lossy(key));
                let get = |d: &Dictionary| d.get_bytes(key).cloned().unwrap_or(Object::Null);
                self.along(Route::Document.below(key), |this| this.values(&what, &get(old), &get(new)));
            }
        }
    }

    fn trailer(&mut self) {
        for (key, what) in [("Encrypt", "the encryption"), ("Info", "the document information")] {
            if key == "Info" && self.may(AllowedChanges::FillForms) {
                continue;
            }
            let get = |file: &PdfFile<'_>| file.trailer().get(key).cloned().unwrap_or(Object::Null);
            self.values(what, &get(self.old), &get(self.new));
        }
    }

    /// Compares a page except for its annotations and its place in the page
    /// tree.
    fn page(&mut self, what: &str, old: &PageInfo, new: &PageInfo) {
        self.attributes(what, old, new);
        self.dictionaries(what, &old.dict, &new.dict, &|key| {
            matches!(key, b"Annots" | b"Parent") || INHERITED.contains(&key)
        });
    }

    /// Reports attributes of pages, own or inherited ones, that only some
    /// viewers find. Without new pages, the whole page tree is compared.
    fn hidden_attributes(&mut self, pages: &[PageInfo]) {
        let mut seen = BTreeSet::new();
        for page in pages {
            let mut node = Some(page.dict.clone());
            while let Some(dict) = node {
                if INHERITED.iter().any(|key| dict.get_bytes(key).is_some_and(|value| self.is_hidden(value))) {
                    self.report("the attributes of the pages changed");
                }
                let parent = dict.get_reference("Parent").filter(|id| seen.insert(*id));
                node = parent.and_then(|id| self.new.get_dictionary(id).ok());
            }
        }
    }

    /// Compares the attributes of pages that can be inherited.
    fn attributes(&mut self, what: &str, old: &PageInfo, new: &PageInfo) {
        if (old.media_box, old.crop_box, old.rotate) != (new.media_box, new.crop_box, new.rotate) {
            self.report(format!("{what} changed"));
        }
        self.along(Route::Painted, |this| this.dictionaries(what, &old.resources, &new.resources, &|_| false));
    }

    /// Whether the new pages are the old ones and others that were made from
    /// templates of the signed revision (12.7.7). If so, compares them all.
    fn instantiated(
        &mut self,
        templates: &[(String, PageInfo)],
        old: &[PageInfo],
        new: &[PageInfo],
        added: &[&FormField],
    ) -> Result<bool> {
        let known: BTreeSet<ObjectId> = old.iter().map(|p| p.id).collect();
        let kept = new.iter().filter(|p| known.contains(&p.id));
        if new.len() <= old.len() || !kept.clone().map(|p| p.id).eq(old.iter().map(|p| p.id)) {
            return Ok(false);
        }
        let mut pairs = Vec::new();
        for page in new.iter().filter(|p| !known.contains(&p.id)) {
            let Some((name, template)) = Self::template_of(templates, page) else { return Ok(false) };
            pairs.push((format!("the page made from the template {name}"), template, page));
        }
        for (what, template, page) in pairs {
            self.attributes(&what, template, page);
            self.dictionaries(&what, &template.dict, &page.dict, &|key| {
                INSTANTIATED.contains(&key) || INHERITED.contains(&key)
            });
            self.instantiated_annotations(&what, template, page, added)?;
        }
        for (i, (old, new)) in old.iter().zip(kept).enumerate() {
            self.page(&format!("page {}", i + 1), old, new);
        }
        Ok(true)
    }

    /// Compares the annotations of a page with those of its template.
    fn instantiated_annotations(
        &mut self,
        what: &str,
        template: &PageInfo,
        page: &PageInfo,
        added: &[&FormField],
    ) -> Result<()> {
        let mut before = annotations(self.old, template)?;
        let mut after = annotations(self.new, page)?;
        // Widgets of added fields were compared before, but none may be
        // missing.
        let widgets = |file: &PdfFile<'_>, list: &mut Vec<Object>| {
            let all = list.len();
            list.retain(|o| !dictionary(file, Some(o)).is_some_and(|d| is_widget(&d)));
            all - list.len()
        };
        let is_added = |o: &Object| o.as_reference().is_some_and(|id| added.iter().any(|f| f.widgets.contains(&id)));
        let known = after.iter().filter(|o| is_added(o)).count();
        let all = widgets(self.new, &mut after);
        if known != all || widgets(self.old, &mut before) > all {
            self.report(format!("the form fields of {what} changed"));
        }
        if self.may(AllowedChanges::Annotate) {
            // Widgets belong to fields, which were examined before.
            return Ok(());
        }
        if before.len() != after.len() {
            self.report(format!("the annotations of {what} changed"));
            return Ok(());
        }
        for (before, after) in before.iter().zip(&after) {
            match (dictionary(self.old, Some(before)), dictionary(self.new, Some(after))) {
                (Some(before), Some(after)) => self.dictionaries(what, &before, &after, &|key| {
                    // The page, and links between these annotations.
                    matches!(key, b"P" | b"Popup" | b"Parent" | b"IRT")
                }),
                _ => self.report(format!("the annotations of {what} changed")),
            }
        }
        Ok(())
    }

    /// Compares the logical structure (14.7) if annotations or signature
    /// fields may have been added to it or annotations removed from it.
    /// Returns `false` if it shall not have changed at all.
    fn structure(
        &mut self,
        signed: &Document<'_>,
        current: &Document<'_>,
        (old_pages, new_pages): (&[PageInfo], &[PageInfo]),
        added: &[&FormField],
    ) -> Result<bool> {
        let annotate = self.may(AllowedChanges::Annotate);
        if !annotate && added.is_empty() {
            return Ok(false);
        }
        let (Ok(Some(old)), Ok(Some(new))) = (signed.structure(), current.structure()) else { return Ok(false) };
        if !old.problems.is_empty() || !new.problems.is_empty() {
            return Ok(false);
        }
        if old.root != new.root {
            return Ok(false);
        }
        let comments = |file: &PdfFile<'_>, pages: &[PageInfo]| -> Result<BTreeSet<ObjectId>> {
            let mut out = BTreeSet::new();
            for page in pages {
                out.extend(annotations(file, page)?.iter().filter_map(Object::as_reference).filter(|&id| {
                    file.get_dictionary(id).is_ok_and(|d| d.get_name("Subtype").is_some_and(|s| *s != "Widget"))
                }));
            }
            Ok(out)
        };
        // Objects that only one of the revisions has.
        let (mut fresh, mut gone) = (BTreeSet::new(), BTreeSet::new());
        if annotate {
            let (before, after) = (comments(self.old, old_pages)?, comments(self.new, new_pages)?);
            fresh.extend(after.difference(&before).copied());
            gone.extend(before.difference(&after).copied());
        }
        fresh.extend(added.iter().flat_map(|f| f.widgets.iter().copied()));

        let index = |tree: &StructureTree| -> BTreeMap<ObjectId, usize> {
            tree.elements.iter().enumerate().filter_map(|(i, e)| Some((e.id?, i))).collect()
        };
        let (old_index, new_index) = (index(&old), index(&new));
        for id in old_index.keys().chain([&old.root]) {
            self.roles.entry(*id).or_insert(Role::Structure);
        }
        self.pending.push((STRUCTURE.to_owned(), Route::Document, old.root, new.root));
        let mut pending = vec![(old.dict.clone(), new.dict.clone())];
        while let Some((before, after)) = pending.pop() {
            let before = children(self.old, &before)?;
            let after = children(self.new, &after)?;
            let mut next = 0;
            let mut kept = vec![false; after.len()];
            for kid in &before {
                if let Some(at) = after[next..].iter().position(|other| other == kid) {
                    next += at + 1;
                    kept[next - 1] = true;
                    // The objects that it refers to may differ.
                    self.values(STRUCTURE, kid, kid);
                    if let Some(id) = kid.as_reference().filter(|id| old_index.contains_key(id)) {
                        pending.push((self.old.get_dictionary(id)?, self.new.get_dictionary(id)?));
                    } else if let Object::Dictionary(element) = kid {
                        pending.push((element.clone(), element.clone()));
                    }
                } else if !belongs(self.old, &old, &old_index, kid, &gone) {
                    self.report(format!("{STRUCTURE} changed"));
                }
            }
            for (kid, _) in after.iter().zip(&kept).filter(|(_, kept)| !**kept) {
                let known = kid.as_reference().is_some_and(|id| old_index.contains_key(&id));
                if known || !belongs(self.new, &new, &new_index, kid, &fresh) {
                    self.report(format!("{STRUCTURE} changed"));
                }
            }
        }

        let parents = |file: &PdfFile<'_>, tree: &StructureTree| -> Result<BTreeMap<i64, Object>> {
            let Some(root) = tree.dict.get("ParentTree") else { return Ok(BTreeMap::new()) };
            Ok(read_tree(file, root, true)?.into_iter().filter_map(|(k, v)| Some((k.as_integer()?, v))).collect())
        };
        let (before, after) = (parents(self.old, &old)?, parents(self.new, &new)?);
        let keys: BTreeSet<i64> =
            gone.iter().filter_map(|id| self.old.get_dictionary(*id).ok()?.get_integer("StructParent")).collect();
        for (key, value) in &before {
            if !keys.contains(key) || after.contains_key(key) {
                self.values(STRUCTURE, value, after.get(key).unwrap_or(&Object::Null));
            }
        }
        // Keys of content streams would have arrays.
        if after.iter().any(|(key, value)| !before.contains_key(key) && value.as_reference().is_none()) {
            self.report(format!("{STRUCTURE} changed"));
        }
        Ok(true)
    }

    /// Compares the annotations of the pages. The page tree itself was
    /// compared before, so both lists have the same pages, except for those
    /// made from templates.
    fn pages(&mut self, old: &[PageInfo], new: &[PageInfo], added: &[&FormField]) -> Result<()> {
        let mut new = new.to_vec();
        if self.grown {
            new.retain(|page| old.iter().any(|o| o.id == page.id));
        }
        if old.len() != new.len() {
            self.report("pages were added or removed");
            return Ok(());
        }
        for (i, (old_page, new_page)) in old.iter().zip(&new).enumerate() {
            let mut before = annotations(self.old, old_page)?;
            let mut after = annotations(self.new, new_page)?;
            after.retain(|o| !o.as_reference().is_some_and(|id| added.iter().any(|f| f.widgets.contains(&id))));
            if self.may(AllowedChanges::Annotate) {
                let is_field = |file: &PdfFile<'_>, o: &Object| {
                    dictionary(file, Some(o)).is_none_or(|d| d.get_name("Subtype").is_none_or(|s| *s == "Widget"))
                };
                before.retain(|o| is_field(self.old, o));
                after.retain(|o| is_field(self.new, o));
            }
            let what = format!("the annotations of page {}", i + 1);
            let (old_list, new_list) = (old_page.dict.get("Annots"), new_page.dict.get("Annots"));
            let same =
                old_list == new_list && new_list.and_then(Object::as_reference).is_none_or(|id| self.is_untouched(id));
            if !same && new_list.is_some_and(|list| self.is_hidden(list)) {
                self.report(format!("{what} changed"));
            }
            self.along(Route::Annotation, |this| this.values(&what, &Object::Array(before), &Object::Array(after)));
        }
        Ok(())
    }

    /// Whether the value of a field may change.
    fn is_final(&self, index: usize) -> bool {
        let field = &self.fields[index];
        let signed = field.is_signature()
            && field.value.as_ref().is_some_and(|v| !matches!(self.old.resolve(v), Ok(Object::Null)));
        signed
            || !self.may(AllowedChanges::FillForms)
            || self.locked.is_some_and(|l| l.contains(&field.name))
            || field.flags & PUSH_BUTTON != 0 && field.field_type.as_ref().is_some_and(|t| *t == "Btn")
    }

    /// A locked field may inherit its value from one that is not locked.
    fn inherited_values(&mut self, new_fields: &[FormField]) {
        for i in 0..self.fields.len() {
            let field = self.fields[i].clone();
            if !field.terminal || !self.is_final(i) {
                continue;
            }
            if let Some(new) = new_fields.iter().find(|f| f.id == field.id) {
                if self.is_time_stamped(&field, &new.dict) {
                    continue;
                }
                let get = |v: &Option<Object>| v.clone().unwrap_or(Object::Null);
                self.values(&format!("the form field {}", field.name), &get(&field.value), &get(&new.value));
            }
        }
    }

    /// Whether an empty signature field received a document time-stamp,
    /// which is always permitted.
    fn is_time_stamped(&self, field: &FormField, new: &Dictionary) -> bool {
        field.is_signature()
            && field.value.as_ref().is_none_or(|v| matches!(self.old.resolve(v), Ok(Object::Null)))
            && dictionary(self.new, new.get("V")).is_some_and(|v| is_time_stamp(&v))
    }

    fn field(&mut self, index: usize, old: &Dictionary, new: &Dictionary) {
        let name = self.fields[index].name.clone();
        let what = format!("the form field {name}");
        let time_stamped = self.is_time_stamped(&self.fields[index], new);
        let fixed = self.is_final(index);
        let (old_flags, new_flags) = (old.get_integer("Ff").unwrap_or(0), new.get_integer("Ff").unwrap_or(0));
        let flags = old_flags == new_flags || self.may(AllowedChanges::FillForms) && old_flags | READ_ONLY == new_flags;
        // A signer may lock fields, which only forbids more.
        let locks = !fixed
            && self.fields[index].is_signature()
            && !old.contains_key("Lock")
            && dictionary(self.new, new.get("V")).is_some_and(|v| v.contains_key("ByteRange"));
        self.dictionaries(&what, old, new, &|key| match key {
            b"Lock" => locks,
            b"V" => time_stamped || !fixed,
            b"RV" | b"AP" | b"AS" | b"I" | b"M" => !fixed,
            b"Ff" => flags,
            _ => false,
        });
    }

    /// Whether no update contains an object with this number.
    fn is_untouched(&self, id: ObjectId) -> bool {
        let same = |number: u32| self.old.xref().get(&number) == self.new.xref().get(&number);
        let container = match self.old.xref().get(&id.number) {
            Some(XrefEntry::Compressed { stream, .. }) => Some(*stream),
            _ => None,
        };
        same(id.number) && container.is_none_or(same)
    }

    /// Whether `object` leads to an object that does not exist according to
    /// the standard, but which viewers may find that ignore generation numbers
    /// or `Size`.
    fn is_hidden(&self, object: &Object) -> bool {
        let mut next = object.as_reference();
        let mut seen = BTreeSet::new();
        while let Some(id) = next.filter(|id| seen.insert(*id)) {
            next = match self.new.get(id) {
                Ok(None) => return !matches!(self.new.xref().get(&id.number), None | Some(XrefEntry::Free { .. })),
                Ok(Some(IndirectBody::Object(object))) => object.as_reference(),
                _ => None,
            };
        }
        false
    }

    fn bodies(&mut self, what: &str, old: ObjectId, new: ObjectId) {
        if !self.visited.insert((self.route, old, new)) {
            return;
        }
        let role = self.roles.get(&old).copied();
        if role.is_some() && old != new {
            self.report(format!("{what}: object {old} was replaced"));
            return;
        }
        let role = role.filter(|_| self.route != Route::Painted);
        if matches!(role, Some(Role::Annotation))
            && self.route == Route::Annotation
            && self.may(AllowedChanges::Annotate)
        {
            return;
        }
        let (before, after) = match (self.old.get(old), self.new.get(new)) {
            (Ok(before), Ok(after)) => (before, after),
            (Err(_), Err(_)) if old == new && self.is_untouched(old) => return,
            _ => {
                self.report(format!("{what}: object {new} cannot be read"));
                return;
            }
        };
        match (before, after) {
            (None | Some(IndirectBody::Object(Object::Null)), None) => {
                if (old != new || !self.is_untouched(old)) && self.is_hidden(&new.into()) {
                    self.report(format!("{what} changed (object {new})"));
                }
            }
            (Some(IndirectBody::Object(before)), Some(IndirectBody::Object(after))) => match (role, &before, &after) {
                (Some(Role::Field(i)), Object::Dictionary(before), Object::Dictionary(after)) => {
                    self.field(i, before, after);
                }
                (Some(Role::Page(i)), Object::Dictionary(before), Object::Dictionary(after)) => {
                    let grown = self.grown;
                    self.dictionaries(&format!("page {}", i + 1), before, after, &|key| {
                        key == b"Annots" || grown && (key == b"Parent" || INHERITED.contains(&key))
                    });
                }
                (Some(Role::Structure), Object::Dictionary(before), Object::Dictionary(after)) => {
                    self.dictionaries(what, before, after, &|key| {
                        matches!(key, b"K" | b"ParentTree" | b"ParentTreeNextKey")
                    });
                }
                _ => self.values(what, &before, &after),
            },
            (Some(IndirectBody::Stream(before)), Some(IndirectBody::Stream(after))) => {
                if before.data != after.data {
                    self.report(format!("{what} changed (stream {new})"));
                }
                self.dictionaries(what, &before.dict, &after.dict, &|_| false);
            }
            (None, Some(IndirectBody::Object(Object::Null))) => {}
            _ => self.report(format!("{what} changed (object {new})")),
        }
    }

    /// Compares two dictionaries except for the `permitted` entries.
    fn dictionaries(&mut self, what: &str, old: &Dictionary, new: &Dictionary, permitted: &dyn Fn(&[u8]) -> bool) {
        for (key, before) in old.iter() {
            if !permitted(key.as_bytes()) {
                let after = new.get_bytes(key.as_bytes()).unwrap_or(&Object::Null);
                self.along(self.route.below(key.as_bytes()), |this| this.values(what, before, after));
            }
        }
        for (key, after) in new.iter() {
            if !permitted(key.as_bytes()) && old.get_bytes(key.as_bytes()).is_none() {
                self.along(self.route.below(key.as_bytes()), |this| this.values(what, &Object::Null, after));
            }
        }
    }

    fn values(&mut self, what: &str, old: &Object, new: &Object) {
        match (old, new) {
            (Object::Reference(a), Object::Reference(b)) => self.pending.push((what.to_owned(), self.route, *a, *b)),
            (Object::Reference(_), _) | (_, Object::Reference(_)) => {
                match (self.old.resolve(old), self.new.resolve(new)) {
                    (Ok(a), Ok(b))
                        if a.as_reference().is_none() && b.as_reference().is_none() && !self.is_hidden(new) =>
                    {
                        self.values(what, &a, &b);
                    }
                    _ => self.report(format!("{what} changed")),
                }
            }
            (Object::Dictionary(a), Object::Dictionary(b)) => self.dictionaries(what, a, b, &|_| false),
            (Object::Array(a), Object::Array(b)) if a.len() == b.len() => {
                for (a, b) in a.iter().zip(b) {
                    self.values(what, a, b);
                }
            }
            _ => {
                if old != new && (old.as_number().is_none() || old.as_number() != new.as_number()) {
                    self.report(format!("{what} changed"));
                }
            }
        }
    }
}
