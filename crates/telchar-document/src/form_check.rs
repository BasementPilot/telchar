//! Conformance diagnostics for interactive forms (ISO 32000-2 12.7.3 to
//! 12.7.5).

use crate::appearance::DefaultAppearance;
use crate::fields::{FormField, form, is_missing};
use crate::form::{ChoiceKind, flags};
use crate::form_reader::{FieldType, FieldValue, inherited, on_states, text_of};
use crate::geometry::Rect;
use crate::reader::Document;
use crate::rich_text::RichText;
use crate::structure::err;
use crate::tags::Push;
use crate::template::{annotations_of, is_widget, widget_field};
use std::collections::BTreeMap;
use telchar_syntax::{Dictionary, Name, Object, ObjectId, Result};

impl Document<'_> {
    pub(crate) fn check_form(&self, push: &mut Push<'_>) {
        if let Err(e) = self.form_rules(push) {
            push("12.7.3", e.to_string());
        }
    }

    fn form_rules(&self, push: &mut Push<'_>) -> Result<()> {
        let file = self.file();
        let Some(form) = form(file, self.catalog())? else { return Ok(()) };
        match form.get("Fields").map(|o| file.resolve(o)).transpose()? {
            Some(Object::Array(_)) => {}
            _ => push("12.7.3", "the interactive form dictionary shall have an array Fields (Table 224)".into()),
        }
        let fields = self.form_fields()?;
        let missing = |dict: &Dictionary, key: &str, push: &mut Push<'_>| -> Result<()> {
            if let Some(Object::Array(items)) = dict.get(key).map(|o| file.resolve(o)).transpose()? {
                let mut is_whole = true;
                for item in &items {
                    let id = item.as_reference();
                    is_whole &= *item != Object::Null && id.map(|id| is_missing(file, id)).transpose()? != Some(true);
                }
                if !is_whole {
                    push("12.7.4.1", format!("{key} of the form refers to fields that do not exist"));
                }
            }
            Ok(())
        };
        missing(&form, "Fields", push)?;
        let mut names: BTreeMap<&str, &FormField> = BTreeMap::new();
        for field in &fields {
            missing(&field.dict, "Kids", push)?;
            let name = format!("field {:?} ({})", field.name, field.id);
            match field.dict.get("T").map(|o| file.resolve(o)).transpose()? {
                Some(Object::String(partial)) => {
                    if telchar_syntax::read_text_string(partial.as_bytes()).contains('.') {
                        push("12.7.4.2", format!("the partial name of {name} shall not contain a period"));
                    }
                }
                _ => push("12.7.4.1", format!("{name} shall have a partial name T (Table 226)")),
            }
            if !field.terminal {
                continue;
            }
            if let Some(other) = names.insert(&field.name, field) {
                let same = other.field_type == field.field_type
                    && other.value == field.value
                    && inherited(file, &other.dict, "DV")? == inherited(file, &field.dict, "DV")?;
                if !same {
                    push("12.7.4.2", format!("{name} has another type or value than field {} of that name", other.id));
                }
            }
            if let Err(e) = self.field_rules(&form, field, &name, push) {
                push("12.7.4.1", format!("{name}: {e}"));
            }
        }
        // Templates have fields that are not in the form (12.7.7).
        for (template, page) in self.templates().unwrap_or_default() {
            let mut known = std::collections::BTreeSet::new();
            for (id, widget) in annotations_of(file, &page)? {
                if !is_widget(&widget) {
                    continue;
                }
                let Some(field) = widget_field(file, id, &widget)? else {
                    push("12.7.4.1", format!("a widget of the template {template:?} has no field"));
                    continue;
                };
                if !known.insert(field.id) || fields.iter().any(|f| f.id == field.id) {
                    continue;
                }
                let name = format!("field {:?} ({}) of the template {template:?}", field.name, field.id);
                let mut widgets: Vec<ObjectId> = Vec::new();
                if let Some(Object::Array(kids)) = field.dict.get("Kids").map(|o| file.resolve(o)).transpose()? {
                    widgets.extend(kids.iter().filter_map(Object::as_reference));
                } else {
                    widgets.extend(id);
                }
                let field = FormField {
                    name: field.name.clone(),
                    id: field.id,
                    field_type: field.dict.get_name("FT").cloned(),
                    value: field.dict.get("V").cloned(),
                    flags: field.dict.get_integer("Ff").unwrap_or(0),
                    dict: field.dict,
                    terminal: true,
                    widgets,
                };
                if let Err(e) = self.field_rules(&form, &field, &name, push) {
                    push("12.7.4.1", format!("{name}: {e}"));
                }
            }
        }
        Ok(())
    }

    fn field_rules(&self, form: &Dictionary, field: &FormField, name: &str, push: &mut Push<'_>) -> Result<()> {
        let file = self.file();
        for &widget in &field.widgets {
            let widget = file.get_dictionary(widget)?;
            let rect = Rect::from_object(&file.resolve(widget.get("Rect").unwrap_or(&Object::Null))?);
            let visible = rect.is_ok_and(|r| r.width() > 0.0 && r.height() > 0.0);
            if visible && !widget.contains_key("AP") {
                push("12.5.2", format!("a widget of {name} shall have an appearance AP (Table 166)"));
            }
            let mk = self.resolved_dictionary(&widget, "MK")?.unwrap_or_default();
            let is_button = field.field_type.as_ref().is_some_and(|t| *t == "Btn");
            if !(is_button && field.flags & flags::PUSH_BUTTON != 0) {
                for key in ["RC", "AC", "I", "RI", "IX", "IF"].into_iter().filter(|key| mk.contains_key(key)) {
                    push("12.5.6.19", format!("{key} in MK of {name} is only for push-buttons (Table 192)"));
                }
            }
        }
        let info = match self.field_info(field) {
            Ok(info) => info,
            Err(e) => {
                push("12.7.5.1", e.to_string());
                return Ok(());
            }
        };
        let flag = |flag: i64| field.flags & flag != 0;
        match &info.field_type {
            FieldType::Button => {
                if flag(flags::RADIO) {
                    push("12.7.5.2.1", format!("{name} shall not have both flags Radio and Pushbutton (Table 229)"));
                }
                if field.value.is_some() || inherited(file, &field.dict, "DV")?.is_some() {
                    push("12.7.5.2.2", format!("{name} is a push-button and shall not have V or DV"));
                }
                for &widget in &field.widgets {
                    if let Err(e) = self.button_look(widget) {
                        push("12.5.6.19", format!("{name}: {}", e.message));
                    }
                }
            }
            FieldType::CheckBox { .. } | FieldType::Radio { .. } => {
                self.check_button(field, name, push)?;
                if flag(flags::NO_TOGGLE_TO_OFF) && !flag(flags::RADIO) {
                    push("12.7.5.2.1", format!("the flag NoToggleToOff of {name} is for radio buttons (Table 229)"));
                }
            }
            FieldType::Text { max_length, .. } => {
                if flag(flags::COMB)
                    && (max_length.is_none() || flag(flags::MULTILINE | flags::PASSWORD | flags::FILE_SELECT))
                {
                    push("12.7.5.3", format!("{name} shall not have the flag Comb with these settings (Table 231)"));
                }
                if let (FieldValue::Text(text), Some(max)) = (&info.value, max_length)
                    && text.chars().count() > *max
                {
                    push("12.7.5.3", format!("the value of {name} is longer than MaxLen (Table 232)"));
                }
                if flag(flags::RICH_TEXT)
                    && info.value != FieldValue::None
                    && inherited(file, &field.dict, "RV")?.is_none()
                {
                    push("12.7.5.3", format!("{name} has the flag RichText and shall have RV (Table 231)"));
                }
                let rich = inherited(file, &field.dict, "RV")?;
                if let Some(rich) = rich.map(|o| text_of(file, &o)).transpose()?
                    && let Err(e) = rich.ok_or_else(|| err("shall be text")).and_then(|xml| RichText::parse(&xml))
                {
                    push("12.7.4.3", format!("RV of {name}: {}", e.message));
                }
                self.check_appearance_string(form, field, name, push)?;
            }
            FieldType::Choice { kind, options } => {
                if flag(flags::EDIT) && !flag(flags::COMBO) {
                    push("12.7.5.4", format!("the flag Edit of {name} requires Combo (Table 233)"));
                }
                if flag(flags::NO_SPELL_CHECK) && !(flag(flags::COMBO) && flag(flags::EDIT)) {
                    push("12.7.5.4", format!("the flag DoNotSpellCheck of {name} requires Edit (Table 233)"));
                }
                if let FieldValue::Selected(selected) = &info.value {
                    if selected.len() > 1 && !flag(flags::MULTI_SELECT) {
                        push("12.7.5.4", format!("several options of {name} are selected without MultiSelect"));
                    }
                    let editable = matches!(kind, ChoiceKind::ComboBox { editable: true });
                    for text in selected.iter().filter(|t| !editable && !options.iter().any(|o| o.text == **t)) {
                        push("12.7.5.4", format!("the value {text:?} of {name} is none of its options"));
                    }
                }
                self.check_indices(field, name, options.len(), push)?;
                self.check_appearance_string(form, field, name, push)?;
            }
            // Checked with the signatures.
            FieldType::Signature => {}
        }
        Ok(())
    }

    fn check_button(&self, field: &FormField, name: &str, push: &mut Push<'_>) -> Result<()> {
        let file = self.file();
        let value = field.value.as_ref().map(|v| file.resolve(v)).transpose()?;
        let value = value.as_ref().and_then(Object::as_name);
        let off = Name::from_static("Off");
        let mut shown = false;
        for &id in &field.widgets {
            let widget = file.get_dictionary(id)?;
            let states = on_states(file, &widget)?;
            let state = widget.get_name("AS").unwrap_or(&off);
            if *state != off && !states.contains(state) {
                push("12.5.5", format!("widget {id} of {name} has no appearance for its state AS {state:?}"));
            }
            if !states.is_empty() && !widget.contains_key("AS") {
                push("12.5.5", format!("widget {id} of {name} has several appearances and shall have AS (Table 166)"));
            }
            let expected = value.filter(|v| states.contains(v)).unwrap_or(&off);
            shown |= expected != &off;
            if state != expected {
                push(
                    "12.7.5.2.3",
                    format!("the state AS {state:?} of widget {id} does not match the value V of {name}"),
                );
            }
        }
        if let Some(value) = value.filter(|v| **v != off && !shown && !field.widgets.is_empty()) {
            push("12.7.5.2.3", format!("no widget of {name} has an appearance for its value {value:?}"));
        }
        if let Some(Object::Array(options)) = inherited(file, &field.dict, "Opt")?
            && options.len() != field.widgets.len()
        {
            let (have, need) = (options.len(), field.widgets.len());
            push("12.7.5.2.3", format!("Opt of {name} has {have} entries for {need} widgets (Table 230)"));
        }
        Ok(())
    }

    fn check_indices(&self, field: &FormField, name: &str, options: usize, push: &mut Push<'_>) -> Result<()> {
        let file = self.file();
        let indices = match field.dict.get("I").map(|o| file.resolve(o)).transpose()? {
            Some(Object::Array(items)) => {
                let items = items.iter().map(|o| file.resolve(o)).collect::<Result<Vec<Object>>>()?;
                items.iter().map(Object::as_integer).collect::<Option<Vec<i64>>>()
            }
            None | Some(Object::Null) => {
                let value = field.value.as_ref().map(|v| file.resolve(v)).transpose()?;
                if matches!(value, Some(Object::Array(_))) {
                    push("12.7.5.4", format!("{name} has several selected options and shall have I (Table 234)"));
                }
                return Ok(());
            }
            Some(_) => None,
        };
        let valid = indices.is_some_and(|indices| {
            indices.windows(2).all(|pair| pair[0] < pair[1])
                && indices.iter().all(|&i| usize::try_from(i).is_ok_and(|i| i < options))
        });
        if !valid {
            push("12.7.5.4", format!("I of {name} shall contain indices of options in ascending order (Table 234)"));
        }
        Ok(())
    }

    fn check_appearance_string(
        &self,
        form: &Dictionary,
        field: &FormField,
        name: &str,
        push: &mut Push<'_>,
    ) -> Result<()> {
        let file = self.file();
        let own = match field.widgets.first() {
            Some(&widget) => inherited(file, &file.get_dictionary(widget)?, "DA")?,
            None => inherited(file, &field.dict, "DA")?,
        };
        let da = match own {
            Some(da) => da,
            None => form.get("DA").map_or(Ok(Object::Null), |o| file.resolve(o))?,
        };
        let Object::String(da) = da else {
            push("12.7.4.3", format!("{name} shall have a default appearance DA (Table 228)"));
            return Ok(());
        };
        let da = match DefaultAppearance::parse(da.as_bytes()) {
            Ok(da) => da,
            Err(e) => {
                push("12.7.4.3", format!("{name}: {e}"));
                return Ok(());
            }
        };
        let resolve = |dict: Option<&Object>| -> Result<Dictionary> {
            let dict = dict.map(|o| file.resolve(o)).transpose()?;
            Ok(dict.and_then(|d| d.as_dictionary().cloned()).unwrap_or_default())
        };
        let fonts = resolve(resolve(form.get("DR"))?.get("Font"))?;
        if fonts.get_bytes(da.font.as_bytes()).is_none() {
            push("12.7.4.3", format!("{name} uses the font {:?}, which is not in DR", da.font));
        }
        Ok(())
    }
}
