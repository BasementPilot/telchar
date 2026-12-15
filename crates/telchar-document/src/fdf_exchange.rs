//! Exchanging form data and annotations between documents and FDF files
//! (ISO 32000-2 12.7.8). [`crate::fdf`] has the files themselves.

use crate::annotation::AnnotationId;
use crate::annotation_reader::{AnnotationInfo, Annotator, annotation_list, text};
use crate::fdf::{Fdf, FdfAnnotation, FdfField, FdfValue, define_copy};
use crate::form::{FieldSelection, flags};
use crate::form_reader::{Change, FieldType, FieldValue, FormFiller, button_options, text_of};
use crate::reader::Document;
use crate::structure::err;
use telchar_file::Access;
use telchar_syntax::{Error, IndirectBody, Name, Object, ObjectId, Result, encode_text_string};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

/// Types of annotations that FDF files shall not have (Table 246).
const EXCLUDED: [&str; 6] = ["Link", "Movie", "Widget", "PrinterMark", "Screen", "TrapNet"];
/// Entries that make sense only in the document of the annotation, and
/// actions, which are not taken from other files.
const DROPPED: [&str; 5] = ["P", "StructParent", "A", "AA", "Page"];

/// What [`FormFiller::import`] did not use.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FdfReport {
    /// Fields that the form does not have.
    pub unknown: Vec<String>,
    /// Names of fields with keys of entries that were ignored.
    pub ignored: Vec<(String, String)>,
}

/// What [`Annotator::import`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportedAnnotations {
    /// The new annotations.
    pub added: Vec<AnnotationId>,
    /// The names of annotations that were on their pages already.
    pub skipped: Vec<String>,
}

impl Document<'_> {
    /// The values of form fields as form data. Fields without a value are
    /// empty or off there, so that importing the data restores that.
    ///
    /// Push-buttons, signatures, passwords, and fields that shall not be
    /// exported (`NoExport`) are left out. Fails for fields whose value is the name of
    /// a file (`FileSelect`) that would have to be read.
    ///
    /// The data are not encrypted, even if the document is.
    pub fn export_fields(&self, selection: &FieldSelection) -> Result<Fdf> {
        let mut fdf = Fdf::new();
        fdf.version = self.version();
        fdf.source_id = self.file_id();
        let mut names = BTreeSet::new();
        for field in self.form_fields()? {
            let is_data = field.terminal && field.field_type.is_some() && field.flags & flags::NO_EXPORT == 0;
            // Fields with the same name have the same value (12.7.4.2).
            if !is_data || !selection.contains(&field.name) || !names.insert(field.name.clone()) {
                continue;
            }
            let value = field.value.as_ref().map(|v| self.file().resolve(v)).transpose()?.unwrap_or(Object::Null);
            let string = |o: &Object| -> Result<String> {
                text_of(self.file(), o)?
                    .ok_or_else(|| err(format!("the value of the field {} does not have the right type", field.name)))
            };
            let info = self.field_info(&field)?;
            let value = match (info.field_type, value) {
                (FieldType::Button | FieldType::Signature | FieldType::Text { password: true, .. }, _) => continue,
                (FieldType::CheckBox { .. } | FieldType::Radio { .. }, Object::Name(state)) => FdfValue::State(state),
                (FieldType::CheckBox { .. } | FieldType::Radio { .. }, _) => FdfValue::State(Name::from_static("Off")),
                (_, Object::Null) => FdfValue::Text(String::new()),
                (FieldType::Text { .. }, value) => {
                    let value = string(&value)?;
                    if field.flags & flags::FILE_SELECT != 0 && !value.is_empty() {
                        return Err(Error::unsupported("12.7.6.2", "exporting fields that select a file"));
                    }
                    FdfValue::Text(value)
                }
                (FieldType::Choice { options, .. }, _) => {
                    // Options can have another value for exports (12.7.5.4).
                    let exported = |text: &String| {
                        let option = options.iter().find(|o| o.text == *text);
                        option.and_then(|o| o.export.clone()).unwrap_or_else(|| text.clone())
                    };
                    match info.value {
                        FieldValue::None => FdfValue::Text(String::new()),
                        FieldValue::Text(text) => FdfValue::Text(exported(&text)),
                        FieldValue::Selected(texts) => match &texts[..] {
                            [text] => FdfValue::Text(exported(text)),
                            _ => FdfValue::Selected(texts.iter().map(exported).collect()),
                        },
                    }
                }
            };
            let rich = info.rich;
            fdf.fields.push(FdfField { name: field.name.clone(), value: Some(value), rich, ..FdfField::default() });
        }
        Ok(fdf)
    }

    /// Adds the annotations for which `select` is true to form data, with
    /// their popup windows. It gets the page, counted from 0, and the
    /// annotation.
    ///
    /// Links, widgets and the other types that FDF files shall not have are
    /// left out, as are actions. Fails for annotations that belong to a
    /// layer, which the other document does not have.
    pub fn export_annotations(
        &self,
        fdf: &mut Fdf,
        mut select: impl FnMut(usize, &AnnotationInfo) -> bool,
    ) -> Result<()> {
        let file = self.file();
        let mut chosen: Vec<(usize, Option<ObjectId>, AnnotationInfo)> = Vec::new();
        for (index, page) in self.pages()?.iter().enumerate() {
            let mut popups = Vec::new();
            let before = chosen.len();
            for object in annotation_list(file, page)? {
                let Object::Dictionary(dict) = file.resolve(&object)? else {
                    return Err(err("an annotation shall be a dictionary (12.5.2)"));
                };
                let info = self.annotation_info(object.as_reference(), dict)?;
                if info.subtype == "Popup" {
                    popups.push((index, object.as_reference(), info));
                } else if !EXCLUDED.contains(&info.subtype.as_str()) && select(index, &info) {
                    chosen.push((index, object.as_reference(), info));
                }
            }
            // Windows belong to their annotation.
            let parents: BTreeSet<ObjectId> = chosen[before..].iter().filter_map(|c| c.1).collect();
            let windows: BTreeSet<ObjectId> =
                chosen[before..].iter().filter_map(|c| c.2.dict.get_reference("Popup")).collect();
            chosen.extend(popups.into_iter().filter(|(_, id, info)| {
                info.dict.get_reference("Parent").is_some_and(|id| parents.contains(&id))
                    || id.is_some_and(|id| windows.contains(&id))
            }));
        }

        // Replies name the other annotation (IRT, Table 172).
        let mut names: BTreeMap<ObjectId, String> = BTreeMap::new();
        for (page, _, info) in &chosen {
            let Some(target) = info.dict.get_reference("IRT") else { continue };
            let other = chosen.iter().find(|c| c.1 == Some(target)).map(|c| c.2.name.clone());
            let name = match other {
                Some(Some(name)) => name,
                Some(None) => format!("telchar-{page}-{}", target.number),
                None => text(file, &file.get_dictionary(target)?, "NM")?.ok_or_else(|| {
                    err("an annotation answers one that is not exported and has no name NM (Table 172)")
                })?,
            };
            names.insert(target, name);
        }

        let mut numbers = BTreeMap::new();
        for (_, id, _) in &chosen {
            if let Some(id) = *id {
                numbers.insert(id, fdf.objects.reserve()?);
            }
        }
        let source = |id: ObjectId| -> Result<Option<IndirectBody>> {
            let mut body = file.get(id)?;
            let dict = match &mut body {
                Some(IndirectBody::Object(Object::Dictionary(dict))) => dict,
                Some(IndirectBody::Stream(stream)) => &mut stream.dict,
                _ => return Ok(body),
            };
            if ["Page", "Pages", "Catalog"].iter().any(|kind| dict.has_type(kind)) {
                return Ok(None);
            }
            if dict.contains_key("OC") || dict.has_type("OCG") || dict.has_type("OCMD") {
                return Err(layered());
            }
            dict.remove(b"StructParent");
            dict.remove(b"StructParents");
            Ok(body)
        };
        for (page, id, info) in chosen {
            let mut dict = info.dict;
            if dict.contains_key("OC") {
                return Err(layered());
            }
            DROPPED.iter().for_each(|key| drop(dict.remove(key.as_bytes())));
            let mut name = info.name;
            if let Some(given) = id.and_then(|id| names.get(&id)) {
                dict.set("NM", encode_text_string(given));
                name = Some(given.clone());
            }
            let reply_to = dict.get_reference("IRT").and_then(|target| names.get(&target)).cloned();
            match &reply_to {
                Some(target) => dict.set("IRT", encode_text_string(target)),
                None => drop(dict.remove(b"IRT")),
            }
            dict.set("Page", Object::Integer(page as i64));
            let new = match id {
                Some(id) => numbers[&id],
                None => fdf.objects.reserve()?,
            };
            define_copy(&mut fdf.objects, new, dict.into(), &mut numbers, &source)?;
            let Some(IndirectBody::Object(Object::Dictionary(dict))) = fdf.objects.get(new).cloned() else {
                return Err(err("the annotation was not copied"));
            };
            fdf.annotations.push(FdfAnnotation {
                page,
                subtype: info.subtype,
                name,
                author: info.author,
                contents: info.contents,
                reply_to,
                dict,
                id: new,
            });
        }
        fdf.version = fdf.version.max(self.version());
        fdf.source_id = fdf.source_id.take().or_else(|| self.file_id());
        Ok(())
    }

    /// The file identifier (14.4).
    fn file_id(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        match self.file().trailer().get_array("ID")? {
            [Object::String(first), Object::String(second)] => {
                Some((first.as_bytes().to_vec(), second.as_bytes().to_vec()))
            }
            _ => None,
        }
    }
}

fn layered() -> Error {
    Error::unsupported("8.11", "exporting annotations that belong to layers")
}

impl Fdf {
    /// Whether the data come from this document or one of its other
    /// versions, according to its file identifier (14.4). `None` if the FDF
    /// file or the document has none.
    #[must_use]
    pub fn is_from(&self, document: &Document<'_>) -> Option<bool> {
        // The first part stays the same when a document is updated.
        Some(self.source_id.as_ref()?.0 == document.file_id()?.0)
    }
}

impl FormFiller<'_, '_> {
    /// Sets the values and flags that form data have for the fields of the
    /// form. Fails without any change if a field does not permit its value,
    /// or if a signature locks it.
    ///
    /// Fields that the form does not have, and entries that Telchar does
    /// not apply, such as actions and icons, are in the report. Nothing
    /// checks whether the data are for this document, see [`Fdf::is_from`].
    pub fn import(&mut self, fdf: &Fdf) -> Result<FdfReport> {
        let mut report = FdfReport::default();
        let mut changes: Vec<(usize, i64, Option<Change>)> = Vec::new();
        let mut widgets: Vec<(ObjectId, i64)> = Vec::new();
        let mut names = BTreeSet::new();
        for data in &fdf.fields {
            if !names.insert(data.name.as_str()) {
                return Err(err(format!("the form data have the field {} twice", data.name)));
            }
            let same: Vec<usize> = (0..self.fields.len())
                .filter(|&i| {
                    let field = &self.fields[i];
                    field.name == data.name && field.terminal && field.field_type.is_some()
                })
                .collect();
            if same.is_empty() {
                report.unknown.push(data.name.clone());
                continue;
            }
            report.ignored.extend(data.ignored.iter().map(|key| (data.name.clone(), key.clone())));
            for index in same {
                let (flags, change) = self.prepare_import(index, data, &mut report)?;
                changes.push((index, flags, change));
                for &widget in &self.fields[index].widgets {
                    let old = self.current(widget)?.get_integer("F").unwrap_or(0);
                    let new = data.widget_flags.apply(old);
                    if new != old {
                        self.check_flag_changes(&data.name)?;
                        widgets.push((widget, new));
                    }
                }
            }
        }
        for (index, flags, change) in changes {
            if flags != self.fields[index].flags {
                self.fields[index].flags = flags;
                let id = self.fields[index].id;
                self.object(id)?.set("Ff", flags);
            }
            if let Some(change) = change {
                self.apply(index, change);
            }
        }
        for (widget, flags) in widgets {
            self.object(widget)?.set("F", flags);
        }
        Ok(report)
    }

    /// The new flags of a field, and the change of its value.
    fn prepare_import(&self, index: usize, data: &FdfField, report: &mut FdfReport) -> Result<(i64, Option<Change>)> {
        let mut field = self.fields[index].clone();
        let old = field.flags;
        field.flags = data.flags.apply(old);
        let info = self.document.field_info(&field)?;
        if field.flags != old {
            self.check_flag_changes(&data.name)?;
            let before = self.document.field_info(&self.fields[index])?.field_type;
            if std::mem::discriminant(&before) != std::mem::discriminant(&info.field_type) {
                return Err(err(format!("flags cannot change the type of the field {}", data.name)));
            }
        }
        // The common flags do not change how the field looks (Table 227).
        let redraw = (field.flags ^ old) & !(flags::READ_ONLY | flags::REQUIRED | flags::NO_EXPORT) != 0;
        let untouched = !self.changed.contains_key(&field.id);
        if let Some(rich) = &data.rich {
            // Without the flag, only the plain text can be used (Table 231).
            let same = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n") == rich.plain_text();
            let fits = match &data.value {
                None => true,
                Some(FdfValue::Text(text)) => same(text),
                Some(_) => false,
            };
            if fits && field.flags & flags::RICH_TEXT != 0 && matches!(info.field_type, FieldType::Text { .. }) {
                if info.rich.as_ref() == Some(rich) && untouched && !redraw {
                    return Ok((field.flags, None));
                }
                if !rich.ignored.is_empty() {
                    report.ignored.push((data.name.clone(), "RV".to_owned()));
                }
                return Ok((field.flags, Some(self.prepare_rich(&field, rich)?)));
            }
            report.ignored.push((data.name.clone(), "RV".to_owned()));
        }
        let mut state = None;
        let value = match (&info.field_type, &data.value) {
            (FieldType::Button | FieldType::Signature, value) => {
                if value.is_some() {
                    report.ignored.push((data.name.clone(), "V".to_owned()));
                }
                return Ok((field.flags, None));
            }
            (_, None) if redraw && untouched => info.value.clone(),
            (_, None) if redraw => {
                return Err(err(format!("the flags of {} shall change before its value", data.name)));
            }
            (_, None) => return Ok((field.flags, None)),
            (kind, Some(value)) => {
                let is_button = matches!(kind, FieldType::CheckBox { .. } | FieldType::Radio { .. });
                // Export values come first, then the texts of the options.
                let option = |text: &String| {
                    let FieldType::Choice { options, .. } = kind else { return text.clone() };
                    let option = options.iter().find(|o| o.export.as_ref() == Some(text));
                    option.map_or_else(|| text.clone(), |o| o.text.clone())
                };
                let object = match value {
                    FdfValue::State(state) if is_button => Object::Name(state.clone()),
                    // Some programs write the state as text.
                    FdfValue::Text(state) if is_button && !state.is_empty() => {
                        Object::Name(Name::new(state.clone().into_bytes())?)
                    }
                    FdfValue::Text(_) if is_button => Object::Null,
                    FdfValue::Text(text) if text.is_empty() => Object::Null,
                    FdfValue::Text(text) => encode_text_string(&option(text)).into(),
                    FdfValue::State(_) => {
                        return Err(err(format!("the value of {} shall be text (12.7.5)", data.name)));
                    }
                    FdfValue::Selected(texts) => {
                        Object::Array(texts.iter().map(|t| encode_text_string(&option(t)).into()).collect())
                    }
                };
                if let Object::Name(name) = &object {
                    state = button_options(self.document.file(), &field)?.into_iter().map(|o| o.0).find(|s| s == name);
                }
                self.document.field_value(&field, kind, Some(&object), None)?
            }
        };
        // Fields that stay the same can be locked.
        let current = field.value.as_ref().map(|v| self.document.file().resolve(v)).transpose()?;
        let same_state = state.is_none() || state.as_ref() == current.as_ref().and_then(Object::as_name);
        if value == info.value && same_state && untouched && !redraw {
            return Ok((field.flags, None));
        }
        let is_reset = value == FieldValue::None;
        Ok((field.flags, Some(self.prepare_field(&field, &value, state.as_ref(), is_reset)?)))
    }

    /// Flags are not values: neither signatures nor the permission to fill
    /// in forms cover them.
    fn check_flag_changes(&self, name: &str) -> Result<()> {
        if !self.document.signatures()?.is_empty() {
            return Err(err(format!("the document is signed, the flags of {name} cannot change (12.8.2.2)")));
        }
        match self.document.file().encryption() {
            Some(e) if e.access != Access::Owner && !e.permissions.modify => {
                Err(err(format!("the file does not permit changing the flags of {name} (Table 22)")))
            }
            _ => Ok(()),
        }
    }
}

impl Annotator<'_, '_> {
    /// Adds the annotations of form data to the pages that they name.
    /// Annotations whose name is on the page already are skipped.
    ///
    /// Actions and layers of annotations are not taken over. Annotations
    /// without an appearance get none; [`Document::check`] reports them in
    /// PDF 2.0 files. Fails without any change if a page does not exist, or
    /// a type of annotation is not allowed in FDF files.
    pub fn import(&mut self, fdf: &Fdf) -> Result<ImportedAnnotations> {
        let mut out = ImportedAnnotations::default();
        let mut on_pages: BTreeMap<usize, Vec<(String, Option<AnnotationId>)>> = BTreeMap::new();
        let mut new: Vec<&FdfAnnotation> = Vec::new();
        // Annotations of the FDF file that are in the document already.
        let mut present: BTreeMap<ObjectId, Option<AnnotationId>> = BTreeMap::new();
        for annotation in &fdf.annotations {
            let (page, subtype) = (annotation.page, annotation.subtype.as_str());
            if EXCLUDED.contains(&subtype) {
                return Err(err(format!("annotations of the type {subtype} shall not be in FDF files (Table 246)")));
            }
            let rect = annotation.dict.get("Rect").map(|o| fdf.objects.resolve(o)).transpose()?;
            let rect = rect.as_ref().and_then(Object::as_array).unwrap_or_default();
            if rect.len() != 4 || !rect.iter().all(|v| fdf.objects.resolve(v).is_ok_and(|v| v.as_number().is_some())) {
                return Err(err(format!("an annotation {subtype} has no rectangle Rect (Table 166)")));
            }
            if let Entry::Vacant(entry) = on_pages.entry(page) {
                entry.insert(self.names_on_page(page)?);
            }
            let Some(name) = &annotation.name else {
                new.push(annotation);
                continue;
            };
            if new.iter().any(|a| a.page == page && a.name.as_ref() == Some(name)) {
                return Err(err(format!("the form data have two annotations {name:?} on page {page} (Table 166)")));
            }
            match on_pages[&page].iter().find(|(other, _)| other == name) {
                Some((_, id)) => {
                    present.insert(annotation.id, *id);
                    out.skipped.push(name.clone());
                }
                None => new.push(annotation),
            }
        }
        // The windows of annotations that are skipped.
        new.retain(|a| {
            a.subtype != "Popup" || !a.dict.get_reference("Parent").is_some_and(|p| present.contains_key(&p))
        });

        // What the annotations answer.
        enum Target {
            New(ObjectId),
            Existing(AnnotationId),
        }
        let mut targets = Vec::with_capacity(new.len());
        for annotation in &new {
            let target = match (&annotation.reply_to, annotation.dict.get_reference("IRT")) {
                (Some(name), _) => {
                    let added = new.iter().find(|a| a.page == annotation.page && a.name.as_ref() == Some(name));
                    let existing = on_pages[&annotation.page].iter().find(|(other, _)| other == name);
                    added.map(|a| Target::New(a.id)).or(existing.and_then(|(_, id)| *id).map(Target::Existing))
                }
                (None, Some(id)) => new.iter().find(|a| a.id == id).map(|a| Target::New(a.id)),
                (None, None) => {
                    targets.push(None);
                    continue;
                }
            };
            let missing = || err("an annotation answers one that does not exist (IRT, Table 172)");
            targets.push(Some(target.ok_or_else(missing)?));
        }

        let mut numbers = BTreeMap::new();
        for (&id, existing) in &present {
            if let Some(existing) = existing {
                let id_here = if existing.existing { self.placeholder(existing.object) } else { existing.object };
                numbers.insert(id, id_here);
            }
        }
        for annotation in &new {
            numbers.insert(annotation.id, self.builder.reserve());
        }
        let source = |id: ObjectId| Ok(fdf.objects.get(id).cloned());
        for (annotation, target) in new.iter().zip(targets) {
            let mut dict = annotation.dict.clone();
            DROPPED.iter().chain(&["OC", "IRT"]).for_each(|key| drop(dict.remove(key.as_bytes())));
            if target.is_none() {
                dict.remove(b"RT");
            }
            let id = numbers[&annotation.id];
            define_copy(&mut self.builder, id, dict.into(), &mut numbers, &source)?;
            let parent = self.page_placeholder(annotation.page)?;
            let target = target.map(|target| match target {
                Target::New(id) => numbers[&id],
                Target::Existing(id) if id.existing => self.placeholder(id.object),
                Target::Existing(id) => id.object,
            });
            let dict = self.builder.object_dictionary(id)?;
            dict.set("P", parent);
            if let Some(target) = target {
                dict.set("IRT", target);
            }
            self.added.push((annotation.page, id));
            out.added.push(AnnotationId::new(id));
        }
        Ok(out)
    }

    /// The names `NM` of the annotations on a page.
    pub(crate) fn names_on_page(&self, page: usize) -> Result<Vec<(String, Option<AnnotationId>)>> {
        let file = self.document.file();
        let mut names = Vec::new();
        for object in annotation_list(file, self.page(page)?)? {
            let id = object.as_reference();
            if id.is_some_and(|id| self.removed.contains(&id)) {
                continue;
            }
            if let Object::Dictionary(dict) = file.resolve(&object)?
                && let Some(name) = text(file, &dict, "NM")?
            {
                names.push((name, id.map(|object| AnnotationId { object, existing: true })));
            }
        }
        for &(_, id) in self.added.iter().filter(|(on, _)| *on == page) {
            if let Some(IndirectBody::Object(Object::Dictionary(dict))) = self.builder.object(id)
                && let Some(Object::String(name)) = dict.get("NM")
            {
                let name = telchar_syntax::decode_text_string(name.as_bytes())?.text;
                names.push((name, Some(AnnotationId::new(id))));
            }
        }
        Ok(names)
    }
}
