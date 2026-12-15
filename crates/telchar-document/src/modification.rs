//! Finding changes that were made after signing and are not permitted
//! (ISO 32000-2 12.8.2.2.2).
//!
//! The signed revision and the current one are compared object by object,
//! starting from the catalog. Every difference is forbidden unless a rule
//! below says that it belongs to a permitted change, so that unknown kinds of
//! changes are never overlooked.

use crate::fields::{FormField, LockedFields, form};
use crate::reader::{Document, PageInfo};
use crate::signature::AllowedChanges;
use crate::verify::is_time_stamp;
use telchar_file::{PdfFile, Version};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result};
use std::collections::{BTreeMap, BTreeSet};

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
}

struct Comparison<'x, 'a> {
    old: &'x PdfFile<'a>,
    new: &'x PdfFile<'a>,
    allowed: AllowedChanges,
    locked: Option<&'x LockedFields>,
    fields: Vec<FormField>,
    roles: BTreeMap<ObjectId, Role>,
    visited: BTreeSet<(ObjectId, ObjectId)>,
    pending: Vec<(String, ObjectId, ObjectId)>,
    changes: Vec<String>,
}

/// Lists the changes from `signed` to `current` that are not permitted.
pub(crate) fn forbidden_changes(
    signed: &Document<'_>,
    current: &Document<'_>,
    allowed: AllowedChanges,
    locked: Option<&LockedFields>,
) -> Result<Vec<String>> {
    let fields = signed.form_fields()?;
    let pages = signed.pages()?;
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
    let mut comparison = Comparison {
        old: signed.file(),
        new: current.file(),
        allowed,
        locked,
        fields,
        roles,
        visited: BTreeSet::new(),
        pending: Vec::new(),
        changes: Vec::new(),
    };
    comparison.run(signed, current, &pages)?;
    Ok(comparison.changes)
}

fn annotations(file: &PdfFile<'_>, page: &PageInfo) -> Result<Vec<Object>> {
    let list = page.dict.get("Annots").map(|o| file.resolve(o)).transpose()?;
    Ok(list.as_ref().and_then(Object::as_array).unwrap_or_default().to_vec())
}

fn dictionary(file: &PdfFile<'_>, object: Option<&Object>) -> Option<Dictionary> {
    file.resolve(object?).ok()?.as_dictionary().cloned()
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
        let added = self.added_fields(&new_fields);
        self.form(signed, current, &added)?;
        self.catalog(signed, current, &added);
        self.trailer();
        self.work();
        self.pages(pages, &current.pages()?, &added)?;
        self.inherited_values(&new_fields);
        self.work();
        Ok(())
    }

    /// Compares everything that was found so far.
    fn work(&mut self) {
        while let Some((what, old, new)) = self.pending.pop() {
            if self.changes.len() >= MAX_CHANGES {
                self.pending.clear();
                return;
            }
            self.bodies(&what, old, new);
        }
    }

    /// New fields are permitted for new signatures. Reports all others.
    fn added_fields<'n>(&mut self, new_fields: &'n [FormField]) -> Vec<&'n FormField> {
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
            if signed && !known && !active && (time_stamp || self.may(AllowedChanges::FillForms) && !locked) {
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
                    self.values("the resources of the form", old, new);
                }
            }
        }
        self.dictionaries("the form", &old_form, &new_form, &|key| match key {
            b"Fields" | b"SigFlags" => true,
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
                b"Perms" => certified,
                _ => false,
            };
            if !permitted {
                let what = format!("the catalog entry {}", String::from_utf8_lossy(key));
                let get = |d: &Dictionary| d.get_bytes(key).cloned().unwrap_or(Object::Null);
                self.values(&what, &get(old), &get(new));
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

    /// Compares the annotations of the pages. The page tree itself was
    /// compared before, so both lists have the same pages.
    fn pages(&mut self, old: &[PageInfo], new: &[PageInfo], added: &[&FormField]) -> Result<()> {
        if old.len() != new.len() {
            self.report("pages were added or removed");
            return Ok(());
        }
        for (i, (old_page, new_page)) in old.iter().zip(new).enumerate() {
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
            self.values(&what, &Object::Array(before), &Object::Array(after));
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
        self.dictionaries(&what, old, new, &|key| match key {
            b"V" => time_stamped || !fixed,
            b"RV" | b"AP" | b"AS" | b"I" | b"M" => !fixed,
            b"Ff" => flags,
            _ => false,
        });
    }

    fn bodies(&mut self, what: &str, old: ObjectId, new: ObjectId) {
        if !self.visited.insert((old, new)) {
            return;
        }
        let role = self.roles.get(&old).copied();
        if role.is_some() && old != new {
            self.report(format!("{what}: object {old} was replaced"));
            return;
        }
        if matches!(role, Some(Role::Annotation)) && self.may(AllowedChanges::Annotate) {
            return;
        }
        let (before, after) = match (self.old.get(old), self.new.get(new)) {
            (Ok(before), Ok(after)) => (before, after),
            (Err(_), Err(_)) if old == new && self.old.xref().get(&old.number) == self.new.xref().get(&new.number) => {
                return;
            }
            _ => {
                self.report(format!("{what}: object {new} cannot be read"));
                return;
            }
        };
        match (before, after) {
            (None, None) => {}
            (Some(IndirectBody::Object(before)), Some(IndirectBody::Object(after))) => match (role, &before, &after) {
                (Some(Role::Field(i)), Object::Dictionary(before), Object::Dictionary(after)) => {
                    self.field(i, before, after);
                }
                (Some(Role::Page(i)), Object::Dictionary(before), Object::Dictionary(after)) => {
                    self.dictionaries(&format!("page {}", i + 1), before, after, &|key| key == b"Annots");
                }
                _ => self.values(what, &before, &after),
            },
            (Some(IndirectBody::Stream(before)), Some(IndirectBody::Stream(after))) => {
                if before.data != after.data {
                    self.report(format!("{what} changed (stream {new})"));
                }
                self.dictionaries(what, &before.dict, &after.dict, &|_| false);
            }
            (None, Some(IndirectBody::Object(Object::Null))) | (Some(IndirectBody::Object(Object::Null)), None) => {}
            _ => self.report(format!("{what} changed (object {new})")),
        }
    }

    /// Compares two dictionaries except for the `permitted` entries.
    fn dictionaries(&mut self, what: &str, old: &Dictionary, new: &Dictionary, permitted: &dyn Fn(&[u8]) -> bool) {
        for (key, before) in old.iter() {
            if !permitted(key.as_bytes()) {
                self.values(what, before, new.get_bytes(key.as_bytes()).unwrap_or(&Object::Null));
            }
        }
        for (key, after) in new.iter() {
            if !permitted(key.as_bytes()) && old.get_bytes(key.as_bytes()).is_none() {
                self.values(what, &Object::Null, after);
            }
        }
    }

    fn values(&mut self, what: &str, old: &Object, new: &Object) {
        match (old, new) {
            (Object::Reference(a), Object::Reference(b)) => self.pending.push((what.to_owned(), *a, *b)),
            (Object::Reference(_), _) | (_, Object::Reference(_)) => {
                match (self.old.resolve(old), self.new.resolve(new)) {
                    (Ok(a), Ok(b)) if a.as_reference().is_none() && b.as_reference().is_none() => {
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
