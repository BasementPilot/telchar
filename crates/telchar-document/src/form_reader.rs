//! Reading and filling in existing forms (ISO 32000-2 12.7).
//!
//! Filling in is an incremental update: signatures remain valid as far as
//! they permit it. The new appearance streams follow 12.7.4.3.

use crate::appearance::{DefaultAppearance, Shown, VariableText, read_frame, rotated};
use crate::builder::DocumentBuilder;
use crate::button::NewButton;
use crate::content::{ContentBuilder, Operation, parse_content};
use crate::decode::decode_with;
use crate::field_font::{TextFont, check_program, read_field_font};
use crate::fields::{FormField, form, is_missing};
use crate::form::{ChoiceKind, ChoiceOption, FieldSelection, check_text, choice_value, flags};
use crate::geometry::Rect;
use crate::reader::Document;
use crate::rich_layout::{Face, RichFont, RichLayout};
use crate::rich_text::{DefaultStyle, RichText, TextFormat, TextRun};
use crate::signature::AllowedChanges;
use crate::structure::err;
use crate::text::base_font_name;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use telchar_file::{Access, IncrementalUpdate, PdfFile, Random};
use telchar_filters::flate_stream;
use telchar_fonts::Font;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result, encode_text_string, read_text_string,
};

/// Upper bound on the depth of the field tree when looking for inherited
/// attributes.
const MAX_DEPTH: usize = 64;

/// The form of a document, see [`Document::form`].
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// All fields with a type, in the order of the field tree.
    pub fields: Vec<FieldInfo>,
    /// Whether the form is defined a second time with XFA (Annex K,
    /// deprecated). Telchar does not read such definitions.
    pub has_xfa: bool,
}

impl Form {
    /// The field with this fully qualified name.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&FieldInfo> {
        self.fields.iter().find(|f| f.name == name)
    }
}

/// The type of an existing field.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FieldType {
    /// A text field.
    Text {
        /// Whether the text can have several lines.
        multiline: bool,
        /// Whether it is meant for passwords.
        password: bool,
        /// The greatest number of characters.
        max_length: Option<usize>,
    },
    /// A check box with the values that its widgets export.
    CheckBox {
        /// The values, usually one.
        options: Vec<String>,
    },
    /// Radio buttons.
    Radio {
        /// The options in the order of the buttons.
        options: Vec<String>,
        /// Whether one button is always on.
        always_one: bool,
    },
    /// A list box or combo box.
    Choice {
        /// How it is operated.
        kind: ChoiceKind,
        /// The options.
        options: Vec<ChoiceOption>,
    },
    /// A push-button, which has no value.
    Button,
    /// A signature field.
    Signature,
}

/// The value of a field.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FieldValue {
    /// No value. Check boxes and radio buttons are off.
    #[default]
    None,
    /// The text of a text field.
    Text(String),
    /// The selected options of a choice field, radio buttons, or a check
    /// box. Other text than the options is possible in editable combo boxes.
    Selected(Vec<String>),
}

impl From<&str> for FieldValue {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

/// A field of an existing form.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldInfo {
    /// The fully qualified name.
    pub name: String,
    /// The field dictionary.
    pub id: ObjectId,
    /// The type.
    pub field_type: FieldType,
    /// `V`.
    pub value: FieldValue,
    /// `RV`: the text of a rich text field with its formats, if it can be
    /// read.
    pub rich: Option<RichText>,
    /// `DV`: the value after the form is reset.
    pub default: FieldValue,
    /// `TU`: the name for users.
    pub description: Option<String>,
    /// `TM`: the name for exported data.
    pub export_name: Option<String>,
    /// Whether users shall not change the value.
    pub read_only: bool,
    /// Whether the field shall have a value when it is submitted.
    pub required: bool,
    /// Whether the field is never submitted.
    pub no_export: bool,
    /// Whether scripts format, check or calculate the value (12.6.3).
    /// Telchar does not run them.
    pub has_scripts: bool,
    /// The widget annotations.
    pub widgets: Vec<ObjectId>,
}

/// Looks up an attribute that fields inherit (12.7.4.1).
pub(crate) fn inherited(file: &PdfFile<'_>, dict: &Dictionary, key: &str) -> Result<Option<Object>> {
    let mut node: Rc<Dictionary>;
    let mut dict = dict;
    for _ in 0..MAX_DEPTH {
        if let Some(value) = dict.get(key) {
            // References to streams stay references.
            let value = file.resolve(value)?;
            if value != Object::Null {
                return Ok(Some(value));
            }
        }
        let Some(parent) = dict.get_reference("Parent") else { return Ok(None) };
        node = file.get_node(parent)?;
        dict = &node;
    }
    Err(Error::new(ErrorKind::LimitExceeded, "the field tree is too deep"))
}

/// The text of a string or stream object.
pub(crate) fn text_of(file: &PdfFile<'_>, object: &Object) -> Result<Option<String>> {
    if let Object::Reference(id) = object
        && let Some(IndirectBody::Stream(stream)) = file.get(*id)?
    {
        return Ok(Some(read_text_string(&decode_with(file, &stream)?)));
    }
    match file.resolve(object)? {
        Object::String(s) => Ok(Some(read_text_string(s.as_bytes()))),
        _ => Ok(None),
    }
}

/// The rich text of a string or stream object, if it can be read.
pub(crate) fn rich_text(file: &PdfFile<'_>, object: Option<&Object>) -> Result<Option<RichText>> {
    let text = object.map(|o| text_of(file, o)).transpose()?.flatten();
    Ok(text.and_then(|xml| RichText::parse(&xml).ok()))
}

/// The states of a button widget other than `Off`, from its appearances.
pub(crate) fn on_states(file: &PdfFile<'_>, widget: &Dictionary) -> Result<Vec<Name>> {
    let Some(Object::Dictionary(ap)) = widget.get("AP").map(|o| file.resolve(o)).transpose()? else {
        return Ok(Vec::new());
    };
    let mut states: Vec<Name> = Vec::new();
    for key in ["N", "D"] {
        // A stream does not define states.
        if let Some(object) = ap.get(key)
            && !matches!(object.as_reference().map(|id| file.get(id)).transpose()?, Some(Some(IndirectBody::Stream(_))))
            && let Object::Dictionary(appearances) = file.resolve(object)?
        {
            for (state, _) in appearances.iter() {
                if *state != "Off" && !states.contains(state) {
                    states.push(state.clone());
                }
            }
        }
    }
    Ok(states)
}

/// The states of the widgets of a check box or radio button field with the
/// options they stand for.
pub(crate) fn button_options(file: &PdfFile<'_>, field: &FormField) -> Result<Vec<(Name, String)>> {
    let names = match inherited(file, &field.dict, "Opt")? {
        Some(Object::Array(items)) => items,
        _ => Vec::new(),
    };
    // The order of `Kids` counts (Table 230).
    let order: Vec<ObjectId> = match field.dict.get("Kids").map(|o| file.resolve(o)).transpose()? {
        Some(Object::Array(kids)) => kids.iter().filter_map(Object::as_reference).collect(),
        _ => field.widgets.clone(),
    };
    let mut options = Vec::new();
    for (i, &widget) in order.iter().enumerate() {
        if is_missing(file, widget)? {
            continue;
        }
        for state in on_states(file, &file.get_dictionary(widget)?)? {
            let text = match names.get(i) {
                Some(name) => text_of(file, name)?,
                None => None,
            };
            let text = text.unwrap_or_else(|| String::from_utf8_lossy(state.as_bytes()).into_owned());
            options.push((state, text));
        }
    }
    Ok(options)
}

/// The options of a choice field (`Opt`, Table 234).
pub(crate) fn choice_options(file: &PdfFile<'_>, field: &FormField) -> Result<Vec<ChoiceOption>> {
    let items = match inherited(file, &field.dict, "Opt")? {
        None => return Ok(Vec::new()),
        Some(Object::Array(items)) => items,
        Some(_) => return Err(err("Opt shall be an array (Table 234)")),
    };
    let bad = || err("Opt shall contain text strings or pairs of them (Table 234)");
    let mut options = Vec::with_capacity(items.len());
    for item in &items {
        options.push(match file.resolve(item)? {
            Object::Array(pair) => match pair.as_slice() {
                [export, text] => ChoiceOption {
                    text: text_of(file, text)?.ok_or_else(bad)?,
                    export: Some(text_of(file, export)?.ok_or_else(bad)?),
                },
                _ => return Err(bad()),
            },
            other => ChoiceOption::new(text_of(file, &other)?.ok_or_else(bad)?),
        });
    }
    Ok(options)
}

fn unique(texts: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for text in texts {
        if !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

impl Document<'_> {
    /// The interactive form with all its fields, if there is one.
    pub fn form(&self) -> Result<Option<Form>> {
        let Some(dict) = form(self.file(), self.catalog())? else { return Ok(None) };
        let mut fields = Vec::new();
        for field in self.form_fields()? {
            if field.terminal && field.field_type.is_some() {
                fields.push(self.field_info(&field)?);
            }
        }
        Ok(Some(Form { fields, has_xfa: dict.contains_key("XFA") }))
    }

    pub(crate) fn field_info(&self, field: &FormField) -> Result<FieldInfo> {
        let file = self.file();
        let flag = |flag: i64| field.flags & flag != 0;
        let field_type = match field.field_type.as_ref().map(Name::as_bytes) {
            Some(b"Tx") => FieldType::Text {
                multiline: flag(flags::MULTILINE),
                password: flag(flags::PASSWORD),
                max_length: inherited(file, &field.dict, "MaxLen")?
                    .and_then(|o| o.as_integer())
                    .and_then(|max| usize::try_from(max).ok()),
            },
            Some(b"Btn") if flag(flags::PUSH_BUTTON) => FieldType::Button,
            Some(b"Btn") => {
                let options = button_options(file, field)?.into_iter().map(|(_, text)| text);
                if flag(flags::RADIO) {
                    FieldType::Radio { options: unique(options), always_one: flag(flags::NO_TOGGLE_TO_OFF) }
                } else {
                    FieldType::CheckBox { options: unique(options) }
                }
            }
            Some(b"Ch") => {
                let kind = if flag(flags::COMBO) {
                    ChoiceKind::ComboBox { editable: flag(flags::EDIT) }
                } else {
                    let top = inherited(file, &field.dict, "TI")?.and_then(|o| o.as_integer()).unwrap_or(0);
                    let top = usize::try_from(top).unwrap_or(0);
                    ChoiceKind::ListBox { multi_select: flag(flags::MULTI_SELECT), top }
                };
                FieldType::Choice { kind, options: choice_options(file, field)? }
            }
            Some(b"Sig") => FieldType::Signature,
            _ => return Err(err(format!("the field {} has no valid type FT (Table 226)", field.name))),
        };
        let default = inherited(file, &field.dict, "DV")?;
        let indices = file.resolve(field.dict.get("I").unwrap_or(&Object::Null))?;
        let mut has_scripts = false;
        for &id in field.widgets.iter().chain([&field.id]) {
            let actions = file.get_dictionary(id)?.get("AA").map(|o| file.resolve(o)).transpose()?;
            if let Some(Object::Dictionary(actions)) = actions {
                has_scripts |= ["K", "F", "V", "C"].iter().any(|key| actions.contains_key(key));
            }
        }
        let text = |key: &str| field.dict.get(key).map_or(Ok(None), |o| text_of(file, o));
        Ok(FieldInfo {
            value: self.field_value(field, &field_type, field.value.as_ref(), Some(&indices))?,
            rich: if flag(flags::RICH_TEXT) && matches!(field_type, FieldType::Text { .. }) {
                rich_text(file, inherited(file, &field.dict, "RV")?.as_ref())?
            } else {
                None
            },
            default: self.field_value(field, &field_type, default.as_ref(), None)?,
            name: field.name.clone(),
            id: field.id,
            field_type,
            description: text("TU")?,
            export_name: text("TM")?,
            read_only: flag(flags::READ_ONLY),
            required: flag(flags::REQUIRED),
            no_export: flag(flags::NO_EXPORT),
            has_scripts,
            widgets: field.widgets.clone(),
        })
    }

    pub(crate) fn field_value(
        &self,
        field: &FormField,
        field_type: &FieldType,
        value: Option<&Object>,
        indices: Option<&Object>,
    ) -> Result<FieldValue> {
        let file = self.file();
        let Some(value) = value else { return Ok(FieldValue::None) };
        let bad = || err(format!("the value of the field {} does not have the right type", field.name));
        Ok(match field_type {
            FieldType::Button | FieldType::Signature => FieldValue::None,
            FieldType::Text { .. } => match text_of(file, value)? {
                Some(text) if text.is_empty() => FieldValue::None,
                Some(text) => FieldValue::Text(text),
                None if file.resolve(value)? == Object::Null => FieldValue::None,
                None => return Err(bad()),
            },
            FieldType::CheckBox { .. } | FieldType::Radio { .. } => match file.resolve(value)? {
                Object::Null => FieldValue::None,
                Object::Name(state) if state == "Off" => FieldValue::None,
                Object::Name(state) => {
                    let options = button_options(file, field)?;
                    let text = options.into_iter().find(|(s, _)| *s == state).map(|(_, text)| text);
                    let text = text.unwrap_or_else(|| String::from_utf8_lossy(state.as_bytes()).into_owned());
                    FieldValue::Selected(vec![text])
                }
                _ => return Err(bad()),
            },
            FieldType::Choice { options, .. } => {
                let values = match file.resolve(value)? {
                    Object::Null => return Ok(FieldValue::None),
                    Object::Array(values) => values,
                    _ => vec![value.clone()],
                };
                let indices: Vec<usize> = indices
                    .and_then(Object::as_array)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|o| usize::try_from(o.as_integer()?).ok())
                    .collect();
                let mut selected = Vec::with_capacity(values.len());
                for value in &values {
                    let text = text_of(file, value)?.ok_or_else(bad)?;
                    // V holds the text of the option, but many programs
                    // write its export value. I tells which one is meant.
                    let matches = |o: &ChoiceOption| o.text == text || o.export.as_ref() == Some(&text);
                    let option = indices
                        .iter()
                        .filter_map(|&i| options.get(i))
                        .find(|o| matches(o))
                        .or_else(|| options.iter().find(|o| o.text == text))
                        .or_else(|| options.iter().find(|o| matches(o)));
                    selected.push(option.map_or(text, |o| o.text.clone()));
                }
                selected.retain(|text| !text.is_empty());
                if selected.is_empty() { FieldValue::None } else { FieldValue::Selected(selected) }
            }
        })
    }

    /// Begins to fill in the form. See [`FormFiller`].
    ///
    /// Fails if the document has no form, or if its encryption or an
    /// earlier signature does not permit filling it in.
    pub fn fill_form(&self) -> Result<FormFiller<'_, '_>> {
        let Some(form) = form(self.file(), self.catalog())? else {
            return Err(err("the document has no interactive form (12.7.3)"));
        };
        if let Some(encryption) = self.file().encryption() {
            let allowed = encryption.permissions;
            if encryption.access != Access::Owner && !(allowed.fill_forms || allowed.annotate || allowed.modify) {
                return Err(Error::new(
                    ErrorKind::InvalidPassword,
                    "the file does not permit filling in its form; open it with the owner password (Table 22)",
                ));
            }
        }
        if self.allowed_changes()? < AllowedChanges::FillForms {
            return Err(err("a signature does not permit filling in the form (12.8.2.2)"));
        }
        let locks = self.signatures()?.into_iter().filter_map(|s| s.lock).map(|lock| lock.fields).collect();
        Ok(FormFiller { fields: self.form_fields()?, locks, ..self.form_drawing(form)? })
    }

    /// Something that draws the appearances of widgets.
    pub(crate) fn form_drawing(&self, form: Dictionary) -> Result<FormFiller<'_, '_>> {
        let defaults = match form.get("DR").map(|o| self.file().resolve(o)).transpose()? {
            Some(Object::Dictionary(defaults)) => defaults,
            _ => Dictionary::new(),
        };
        Ok(FormFiller {
            document: self,
            fields: Vec::new(),
            form,
            defaults,
            locks: Vec::new(),
            changed: BTreeMap::new(),
            redraw: BTreeMap::new(),
            fallback: None,
            remove_xfa: false,
            random: None,
            buttons: Vec::new(),
        })
    }
}

/// Fills in the form of an existing document.
///
/// ```no_run
/// # fn example(pdf: &[u8]) -> Result<Vec<u8>, telchar_syntax::Error> {
/// let document = telchar_document::Document::open(pdf)?;
/// let mut form = document.fill_form()?;
/// form.set_text("name", "Erika Mustermann")?;
/// form.set_checked("newsletter", false)?;
/// form.select("country", &["Germany"])?;
/// form.finish()
/// # }
/// ```
///
/// Values are checked against the limits of the fields. The flag `ReadOnly`
/// does not matter, because it is about users, not programs (Table 227).
/// Scripts of the form are not run; see [`FieldInfo::has_scripts`].
pub struct FormFiller<'d, 'a> {
    pub(crate) document: &'d Document<'a>,
    form: Dictionary,
    /// The default resources (`DR`).
    defaults: Dictionary,
    pub(crate) fields: Vec<FormField>,
    /// Fields that signatures lock.
    locks: Vec<FieldSelection>,
    pub(crate) changed: BTreeMap<ObjectId, Dictionary>,
    /// Fields that need new appearances, by index, with what they show.
    redraw: BTreeMap<usize, Shown>,
    fallback: Option<Font>,
    remove_xfa: bool,
    random: Option<Random>,
    /// New appearances of push-buttons.
    buttons: Vec<NewButton>,
}

impl std::fmt::Debug for FormFiller<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FormFiller").field("fields", &self.fields.len()).finish_non_exhaustive()
    }
}

/// A font for a text, and its name in the resources of the appearance.
pub(crate) struct ChosenFont {
    name: Name,
    /// The font, if it has to be added to the resources.
    add: Option<Object>,
    text: TextFont,
}

impl<'d, 'a> FormFiller<'d, 'a> {
    /// Embeds this TrueType or OpenType font for values with characters that
    /// the font of a field does not have. Without it, such values are errors.
    pub fn set_fallback_font(&mut self, program: impl Into<Vec<u8>>) -> Result<&mut Self> {
        let font = Font::parse(program)?;
        if !font.permissions().allows_editing() {
            return Err(err("the font's licence (OS/2 fsType) does not permit editing"));
        }
        self.fallback = Some(font);
        Ok(self)
    }

    /// Removes the second definition of the form with XFA, which is
    /// deprecated. Otherwise such forms cannot be filled in, because both
    /// definitions would contradict each other.
    pub fn remove_xfa(&mut self) -> &mut Self {
        self.remove_xfa = true;
        self
    }

    /// Source of initialization vectors for encrypted files instead of the
    /// operating system. For reproducible tests only.
    pub fn set_random(&mut self, random: Random) -> &mut Self {
        self.random = Some(random);
        self
    }

    /// Sets the text of a rich text field (flag `RichText`, Table 231) with
    /// its formats, and its plain text as value. [`FormFiller::set_text`]
    /// sets such a field, too, with text in the default format.
    ///
    /// Fonts are those of the form whose names fit. Text that they do not
    /// cover gets the fallback font. Fails like [`FormFiller::set`].
    pub fn set_rich_text(&mut self, name: &str, text: &RichText) -> Result<&mut Self> {
        self.find(name)?;
        let same: Vec<usize> =
            (0..self.fields.len()).filter(|&i| self.fields[i].name == name && self.fields[i].terminal).collect();
        let mut changes = Vec::with_capacity(same.len());
        for index in same {
            changes.push((index, self.prepare_rich(&self.fields[index], text)?));
        }
        for (index, change) in changes {
            self.apply(index, change);
        }
        Ok(self)
    }

    /// Sets the text of a text field; an empty text removes it.
    pub fn set_text(&mut self, name: &str, text: &str) -> Result<&mut Self> {
        self.set(name, &FieldValue::Text(text.to_owned()))
    }

    /// Switches a check box on or off.
    pub fn set_checked(&mut self, name: &str, checked: bool) -> Result<&mut Self> {
        let index = self.find(name)?;
        let FieldType::CheckBox { options } = self.document.field_info(&self.fields[index])?.field_type else {
            return Err(err(format!("the field {name} is no check box")));
        };
        let value = match options.into_iter().next() {
            _ if !checked => FieldValue::None,
            Some(option) => FieldValue::Selected(vec![option]),
            None => return Err(err(format!("the check box {name} has no appearance for its state on (12.7.5.2.3)"))),
        };
        self.set(name, &value)
    }

    /// Selects options of a choice field or radio buttons by their texts; no
    /// options remove the selection.
    pub fn select(&mut self, name: &str, options: &[&str]) -> Result<&mut Self> {
        let value = match options {
            [] => FieldValue::None,
            _ => FieldValue::Selected(options.iter().map(|&o| o.to_owned()).collect()),
        };
        self.set(name, &value)
    }

    /// Sets the value of a field. Fails without any change if the field does
    /// not exist, is locked by a signature or does not permit the value.
    pub fn set(&mut self, name: &str, value: &FieldValue) -> Result<&mut Self> {
        self.find(name)?;
        // Fields with the same name have the same value (12.7.4.2).
        let same: Vec<usize> =
            (0..self.fields.len()).filter(|&i| self.fields[i].name == name && self.fields[i].terminal).collect();
        let mut changes = Vec::with_capacity(same.len());
        for index in same {
            changes.push((index, self.prepare(index, value, false)?));
        }
        for (index, change) in changes {
            self.apply(index, change);
        }
        Ok(self)
    }

    /// Sets fields to their default values, like a reset-form action
    /// (12.7.6.3). Fields without default value are emptied.
    pub fn reset(&mut self, selection: &FieldSelection) -> Result<&mut Self> {
        let mut changes = Vec::new();
        for index in 0..self.fields.len() {
            let field = &self.fields[index];
            if !field.terminal || field.field_type.is_none() || !selection.contains(&field.name) {
                continue;
            }
            let info = self.document.field_info(field)?;
            if !matches!(info.field_type, FieldType::Button | FieldType::Signature) {
                changes.push((index, self.prepare(index, &info.default, true)?));
            }
        }
        for (index, change) in changes {
            self.apply(index, change);
        }
        Ok(self)
    }

    fn find(&self, name: &str) -> Result<usize> {
        self.fields
            .iter()
            .position(|f| f.name == name && f.terminal && f.field_type.is_some())
            .ok_or_else(|| err(format!("the form has no field {name}")))
    }

    pub(crate) fn check_permitted(&self, name: &str) -> Result<()> {
        if self.form.contains_key("XFA") && !self.remove_xfa {
            return Err(Error::unsupported("Annex K", "filling in forms that are also defined with XFA"));
        }
        if self.locks.iter().any(|lock| lock.contains(name)) {
            return Err(err(format!("a signature locks the field {name} (12.8.2.4)")));
        }
        Ok(())
    }

    /// Like [`FormFiller::prepare_field`] for rich text.
    pub(crate) fn prepare_rich(&self, field: &FormField, text: &RichText) -> Result<Change> {
        self.check_permitted(&field.name)?;
        let FieldType::Text { max_length, .. } = self.document.field_info(field)?.field_type else {
            return Err(err(format!("{} is no text field", field.name)));
        };
        if field.flags & flags::RICH_TEXT == 0 {
            return Err(err(format!("the field {} does not permit rich text (RichText, Table 231)", field.name)));
        }
        let plain = text.plain_text();
        check_text(&plain, field.flags, max_length)?;
        for &widget in &field.widgets {
            self.needs_fallback(&self.document.file().get_dictionary(widget)?, text)?;
        }
        let (value, rich) = if plain.is_empty() {
            (Object::Null, Object::Null)
        } else {
            (encode_text_string(&plain).into(), encode_text_string(&text.to_xml()?).into())
        };
        let shown = Some(Shown::Rich(text.clone(), field.flags & flags::MULTILINE != 0));
        Ok(Change { value, rich: Some(rich), indices: None, states: Vec::new(), shown })
    }

    /// `DS` of a widget or its field.
    fn default_style(&self, widget: &Dictionary) -> Result<DefaultStyle> {
        let file = self.document.file();
        let style = inherited(file, widget, "DS")?.map(|o| text_of(file, &o)).transpose()?.flatten();
        Ok(style.map(|css| DefaultStyle::parse(&css).0).unwrap_or_default())
    }

    /// The fonts for the rich text of a widget.
    fn rich_fonts(&self, widget: &Dictionary, resources: &Dictionary) -> Result<RichFonts> {
        let file = self.document.file();
        let wanted = self.default_appearance(widget)?.font;
        let dictionary = |object: Option<&Object>| -> Result<Dictionary> {
            let object = object.map(|o| file.resolve(o)).transpose()?;
            Ok(object.and_then(|o| o.as_dictionary().cloned()).unwrap_or_default())
        };
        let own = dictionary(resources.get("Font"))?;
        let defaults = dictionary(self.defaults.get("Font"))?;
        // The existing appearance may have subsets under the same names.
        let hidden = defaults.iter().filter(|(name, font)| own.get_bytes(name.as_bytes()) != Some(*font));
        let mut out = RichFonts { fonts: Vec::new(), faces: Vec::new(), default: None };
        for (name, font, is_hidden) in own.iter().map(|(n, f)| (n, f, false)).chain(hidden.map(|(n, f)| (n, f, true))) {
            let dict = dictionary(Some(font))?;
            // Fonts that cannot show text are no candidates.
            let Ok(mut text) = read_field_font(file, font, &dict, &self.defaults) else { continue };
            let base = dict.get("BaseFont").map(|o| file.resolve(o)).transpose()?;
            let base = base.as_ref().and_then(Object::as_name).unwrap_or(name);
            if *name == wanted && (out.default.is_none() || is_hidden) {
                out.default = Some(out.fonts.len());
            }
            out.faces.push(Face::new(&String::from_utf8_lossy(base.as_bytes())));
            let resource =
                if is_hidden { Name::new(format!("TelcharDR{}", out.fonts.len()).into_bytes())? } else { name.clone() };
            text.set_name(&resource)?;
            out.fonts.push(ChosenFont { name: resource, add: is_hidden.then(|| font.clone()), text });
        }
        Ok(out)
    }

    /// The font for a run; `None` is the fallback font.
    fn rich_font(&self, fonts: &RichFonts, format: &TextFormat, text: &str) -> Result<Option<usize>> {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        let usable = |i: usize| fonts.fonts[i].text.check(&text).is_ok();
        if let Some(index) = Face::choose(&fonts.faces, fonts.default, format, &usable) {
            return Ok(Some(index));
        }
        match &self.fallback {
            Some(fallback) => match check_program(fallback, &text) {
                Ok(()) => Ok(None),
                Err(error) => Err(Error::new(
                    error.kind.clone(),
                    format!(
                        "no font of the form can show {text:?}, and neither can the fallback font: {}",
                        error.message
                    ),
                )),
            },
            None => Err(Error::new(
                ErrorKind::InvalidContent,
                format!("no font of the form can show {text:?}; set a fallback font"),
            )),
        }
    }

    /// The text that needs the fallback font.
    fn needs_fallback(&self, widget: &Dictionary, text: &RichText) -> Result<Option<String>> {
        let resources = self.resources(self.existing(widget)?.as_ref())?;
        let fonts = self.rich_fonts(widget, &resources)?;
        let style = self.default_style(widget)?;
        let mut out: Option<String> = None;
        let default = TextRun::default();
        let runs = text
            .paragraphs
            .iter()
            .flat_map(|p| if p.runs.is_empty() { std::slice::from_ref(&default) } else { &p.runs });
        for run in runs {
            if self.rich_font(&fonts, &run.format.or(&style.text), &run.text)?.is_none() {
                out.get_or_insert_default().push_str(&run.text);
            }
        }
        Ok(out)
    }

    /// Checks a value and returns the entries that change, and what the
    /// field shows if it contains text.
    fn prepare(&self, index: usize, value: &FieldValue, reset: bool) -> Result<Change> {
        self.prepare_field(&self.fields[index], value, None, reset)
    }

    /// `state` tells which button is meant if several have the same option.
    pub(crate) fn prepare_field(
        &self,
        field: &FormField,
        value: &FieldValue,
        state: Option<&Name>,
        reset: bool,
    ) -> Result<Change> {
        let name = &field.name;
        let file = self.document.file();
        self.check_permitted(name)?;
        let wrong = || err(format!("the field {name} cannot have the value {value:?}"));
        let info = self.document.field_info(field)?;
        let change = match &info.field_type {
            FieldType::Button => return Err(err(format!("the push-button {name} cannot have a value (12.7.5.2.2)"))),
            FieldType::Signature => return Err(err(format!("{name} is a signature field; use Document::sign"))),
            FieldType::Text { max_length, .. } => {
                let text = match value {
                    FieldValue::None => "",
                    FieldValue::Text(text) => text,
                    FieldValue::Selected(_) => return Err(wrong()),
                };
                if field.flags & flags::RICH_TEXT != 0 {
                    return self.prepare_rich(field, &RichText::from(text));
                }
                check_text(text, field.flags, *max_length)?;
                let shown = match max_length {
                    Some(cells) if field.flags & flags::COMB != 0 => Shown::Comb(text.to_owned(), *cells),
                    _ if field.flags & flags::MULTILINE != 0 => Shown::Paragraphs(text.to_owned()),
                    _ => Shown::Line(text.to_owned()),
                };
                let value = if text.is_empty() { Object::Null } else { encode_text_string(text).into() };
                // Rich text of the old value would contradict the new one.
                Change { value, rich: Some(Object::Null), indices: None, states: Vec::new(), shown: Some(shown) }
            }
            FieldType::CheckBox { .. } | FieldType::Radio { .. } => {
                let selected = match value {
                    FieldValue::None => None,
                    FieldValue::Selected(options) if options.len() == 1 => options.first(),
                    _ => return Err(wrong()),
                };
                if selected.is_none() && !reset && matches!(info.field_type, FieldType::Radio { always_one: true, .. })
                {
                    return Err(err(format!("one button of {name} shall always be on (NoToggleToOff, Table 229)")));
                }
                let off = Name::from_static("Off");
                let state = match selected {
                    None => off.clone(),
                    Some(text) => button_options(file, field)?
                        .into_iter()
                        .find(|(name, option)| option == text && state.is_none_or(|state| state == name))
                        .map(|(state, _)| state)
                        .ok_or_else(|| err(format!("the field {name} has no option {text:?}")))?,
                };
                let mut states = Vec::with_capacity(field.widgets.len());
                for &widget in &field.widgets {
                    let is_on = on_states(file, &file.get_dictionary(widget)?)?.contains(&state);
                    states.push((widget, if is_on { state.clone() } else { off.clone() }));
                }
                Change { value: state.into(), rich: None, indices: None, states, shown: None }
            }
            FieldType::Choice { kind, options } => {
                let selected = match value {
                    FieldValue::None => Vec::new(),
                    FieldValue::Selected(texts) => texts.clone(),
                    FieldValue::Text(text) => vec![text.clone()],
                };
                let (value, indices) = choice_value(&selected, options, field.flags)?;
                let shown = match kind {
                    ChoiceKind::ComboBox { .. } => Shown::Line(selected.first().cloned().unwrap_or_default()),
                    ChoiceKind::ListBox { top, .. } => {
                        let visible = options.iter().skip(*top);
                        Shown::List(visible.map(|o| (o.text.clone(), selected.contains(&o.text))).collect())
                    }
                };
                Change { value, rich: None, indices: Some(indices), states: Vec::new(), shown: Some(shown) }
            }
        };
        if let Some(shown) = &change.shown {
            let text = shown_text(shown);
            for &widget in &field.widgets {
                let widget = file.get_dictionary(widget)?;
                let appearance = self.default_appearance(&widget)?;
                let existing = self.existing(&widget)?;
                self.choose_font(&appearance, &self.resources(existing.as_ref())?, &text)?;
            }
        }
        Ok(change)
    }

    pub(crate) fn apply(&mut self, index: usize, change: Change) {
        let (id, dict) = (self.fields[index].id, self.fields[index].dict.clone());
        let inherits = dict
            .get_reference("Parent")
            .and_then(|parent| self.document.file().get_node(parent).ok())
            .is_some_and(|parent| matches!(inherited(self.document.file(), &parent, "V"), Ok(Some(_))));
        let dict = self.changed.entry(id).or_insert(dict);
        if change.value != Object::Null {
            dict.set("V", change.value);
        } else if inherits {
            // Hides the value of the parent.
            dict.set("V", encode_text_string(""));
        } else {
            dict.remove(b"V");
        }
        match change.rich {
            Some(Object::Null) => {
                dict.remove(b"RV");
            }
            Some(rich) => dict.set("RV", rich),
            None => {}
        }
        match change.indices {
            Some(Object::Null) => {
                dict.remove(b"I");
            }
            Some(indices) => dict.set("I", indices),
            None => {}
        }
        for (widget, state) in change.states {
            if let Ok(dict) = self.object(widget) {
                dict.set("AS", state);
            }
        }
        if let Some(shown) = change.shown {
            self.redraw.insert(index, shown);
        }
    }

    /// A dictionary with the changes so far.
    pub(crate) fn current(&self, id: ObjectId) -> Result<Dictionary> {
        self.changed.get(&id).map_or_else(|| self.document.file().get_dictionary(id), |dict| Ok(dict.clone()))
    }

    /// An object that is changed.
    pub(crate) fn object(&mut self, id: ObjectId) -> Result<&mut Dictionary> {
        let dict = match self.changed.remove(&id) {
            Some(dict) => dict,
            None => self.document.file().get_dictionary(id)?,
        };
        Ok(self.changed.entry(id).or_insert(dict))
    }

    /// `DA` of a widget: its own, that of its field, or that of the form.
    fn default_appearance(&self, widget: &Dictionary) -> Result<DefaultAppearance> {
        let file = self.document.file();
        let da = match inherited(file, widget, "DA")? {
            Some(da) => da,
            None => file.resolve(self.form.get("DA").unwrap_or(&Object::Null))?,
        };
        match da {
            Object::String(da) => DefaultAppearance::parse(da.as_bytes()),
            _ => Err(err("a field with text shall have a default appearance DA (Table 228)")),
        }
    }

    /// The normal appearance of a widget, if it is a stream.
    fn existing(&self, widget: &Dictionary) -> Result<Option<telchar_syntax::Stream>> {
        let file = self.document.file();
        let Some(Object::Dictionary(ap)) = widget.get("AP").map(|o| file.resolve(o)).transpose()? else {
            return Ok(None);
        };
        match ap.get_reference("N").map(|id| file.get(id)).transpose()?.flatten() {
            Some(IndirectBody::Stream(stream)) => Ok(Some(stream)),
            _ => Ok(None),
        }
    }

    /// The default resources, with those of the existing appearance taking
    /// precedence (12.7.4.3). Categories are resolved.
    fn resources(&self, existing: Option<&telchar_syntax::Stream>) -> Result<Dictionary> {
        let file = self.document.file();
        let own = existing.and_then(|s| s.dict.get("Resources")).map(|o| file.resolve(o)).transpose()?;
        let own = own.and_then(|o| o.as_dictionary().cloned()).unwrap_or_default();
        let mut out = Dictionary::new();
        for source in [&self.defaults, &own] {
            for (kind, entries) in source.iter() {
                let entries = file.resolve(entries)?;
                let merged = match (out.get_bytes(kind.as_bytes()), &entries) {
                    (Some(Object::Dictionary(old)), Object::Dictionary(new)) => {
                        let mut old = old.clone();
                        for (name, value) in new.iter() {
                            old.insert(name.clone(), value.clone());
                        }
                        old.into()
                    }
                    _ => entries,
                };
                out.insert(kind.clone(), merged);
            }
        }
        Ok(out)
    }

    /// The font of `DA` if it has all characters, or else the fallback font.
    /// `None` means the latter.
    fn choose_font(&self, da: &DefaultAppearance, resources: &Dictionary, text: &str) -> Result<Option<ChosenFont>> {
        let file = self.document.file();
        let find = |resources: &Dictionary| -> Result<Option<Object>> {
            let fonts = resources.get("Font").map(|o| file.resolve(o)).transpose()?;
            Ok(fonts.and_then(|f| f.as_dictionary().and_then(|f| f.get_bytes(da.font.as_bytes()).cloned())))
        };
        let mut problem = None;
        // The existing appearance may have a subset under the same name.
        for (is_default, resources) in [(false, resources), (true, &self.defaults)] {
            let Some(font) = find(resources)? else { continue };
            let Object::Dictionary(dict) = file.resolve(&font)? else { continue };
            match read_field_font(file, &font, &dict, &self.defaults) {
                Err(error) => problem = Some(error),
                Ok(mut chosen) => match chosen.check(text) {
                    Ok(()) => {
                        let name = if is_default { Name::from_static("TelcharDR") } else { da.font.clone() };
                        chosen.set_name(&name)?;
                        return Ok(Some(ChosenFont { name, add: is_default.then_some(font), text: chosen }));
                    }
                    Err(error) => {
                        problem =
                            Some(Error::new(error.kind.clone(), format!("{}; set a fallback font", error.message)));
                    }
                },
            }
        }
        if let Some(fallback) = &self.fallback {
            return match check_program(fallback, text) {
                Ok(()) => Ok(None),
                Err(error) => Err(Error::new(
                    error.kind.clone(),
                    format!("the fallback font cannot show the text, either: {}", error.message),
                )),
            };
        }
        Err(problem.unwrap_or_else(|| err(format!("DA names the font {:?}, which is not in DR (12.7.4.3)", da.font))))
    }

    /// The font of a caption: `DA`, the font, its name in the resources, and
    /// its object.
    pub(crate) fn caption_font(
        &self,
        widget: &Dictionary,
        caption: &str,
    ) -> Result<(DefaultAppearance, TextFont, Name, Object)> {
        let appearance = self.default_appearance(widget)?;
        let resources = self.resources(self.existing(widget)?.as_ref())?;
        let text = shown_text(&Shown::Line(caption.to_owned()));
        let chosen = self.choose_font(&appearance, &resources, &text)?;
        let chosen =
            chosen.ok_or_else(|| err("the font of a push-button does not have the characters of its caption"))?;
        let object = match chosen.add {
            Some(object) => object,
            None => resources
                .get_dictionary("Font")
                .and_then(|fonts| fonts.get_bytes(chosen.name.as_bytes()).cloned())
                .ok_or_else(|| err("the font of a push-button is missing"))?,
        };
        Ok((appearance, chosen.text, chosen.name, object))
    }

    /// Takes over the new appearances of push-buttons.
    pub(crate) fn add_buttons(&mut self, buttons: Vec<NewButton>) -> Result<()> {
        for button in buttons {
            // The widgets change, even if nothing else does.
            for widget in self.fields[button.index()].widgets.clone() {
                self.object(widget)?;
            }
            self.buttons.push(button);
        }
        Ok(())
    }

    /// Writes the changed fields and returns the new file.
    ///
    /// Fails if a text does not fit into a field that does not scroll
    /// (`DoNotScroll`, Table 231).
    pub fn finish(mut self) -> Result<Vec<u8>> {
        let file = self.document.file();
        if self.changed.is_empty() && !self.remove_xfa {
            return Ok(file.input().to_vec());
        }
        let mut update = IncrementalUpdate::new(file);
        if let Some(random) = self.random.take() {
            update.set_random(random);
        }
        let fallback = self.embed_fallback(&mut update)?;
        for (index, shown) in std::mem::take(&mut self.redraw) {
            let field = self.fields[index].clone();
            for &widget in &field.widgets {
                let dict = file.get_dictionary(widget)?;
                let Some(appearance) = self.appearance(&field, &dict, &shown, fallback.as_ref())? else { continue };
                let stream = update.add(appearance);
                self.object(widget)?.set("AP", Dictionary::new().with("N", stream));
            }
        }
        for button in std::mem::take(&mut self.buttons) {
            self.write_button(button, &mut update)?;
        }
        if self.remove_xfa && self.form.contains_key("XFA") {
            let mut form = self.form.clone();
            form.remove(b"XFA");
            match self.document.catalog().get("AcroForm") {
                Some(Object::Reference(id)) => update.set(*id, form)?,
                _ => {
                    let mut catalog = self.document.catalog().clone();
                    catalog.set("AcroForm", form);
                    update.set(self.document.catalog_id(), catalog)?;
                }
            }
        }
        for (id, dict) in self.changed {
            update.set(id, dict)?;
        }
        update.write()
    }

    /// Embeds the fallback font with the characters that need it.
    fn embed_fallback(&self, update: &mut IncrementalUpdate<'_, '_>) -> Result<Option<ChosenFont>> {
        let Some(font) = &self.fallback else { return Ok(None) };
        let mut characters = BTreeSet::new();
        let mut used = false;
        for (&index, shown) in &self.redraw {
            let text = shown_text(shown);
            for &widget in &self.fields[index].widgets {
                let widget = self.document.file().get_dictionary(widget)?;
                if let Shown::Rich(rich, _) = shown {
                    if let Some(text) = self.needs_fallback(&widget, rich)? {
                        used = true;
                        characters.extend(text.chars().filter(|c| !c.is_control()));
                    }
                    continue;
                }
                let resources = self.resources(self.existing(&widget)?.as_ref())?;
                if self.choose_font(&self.default_appearance(&widget)?, &resources, &text)?.is_none() {
                    used = true;
                    characters.extend(text.chars().filter(|c| !c.is_control()));
                }
            }
        }
        if !used {
            return Ok(None);
        }
        let mut doc = DocumentBuilder::new();
        let font = doc.add_parsed_font(font.clone())?;
        let font = doc.add_field_font_with(font, &characters.iter().collect::<String>())?;
        let mut entry = doc.form.fonts[font.0].clone();
        let objects: Vec<ObjectId> = entry.objects().into_iter().map(|(_, id)| id).collect();
        let copies = doc.copy_all(&objects, &BTreeMap::new(), update)?;
        let name = Name::from_static("TelcharFB");
        entry.text.set_name(&name)?;
        entry.text.set_color_fonts(&copies[1..]);
        Ok(Some(ChosenFont { name, add: copies.first().map(|id| (*id).into()), text: entry.text }))
    }

    /// A new appearance stream for a widget, or nothing if it has no area.
    pub(crate) fn appearance(
        &self,
        field: &FormField,
        widget: &Dictionary,
        shown: &Shown,
        fallback: Option<&ChosenFont>,
    ) -> Result<Option<telchar_syntax::Stream>> {
        let file = self.document.file();
        let resolve = |o: &Object| file.resolve(o);
        let rect = Rect::from_object(&file.resolve(widget.get("Rect").unwrap_or(&Object::Null))?)?;
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return Ok(None);
        }
        let existing = self.existing(widget)?;
        let mut resources = self.resources(existing.as_ref())?;
        let appearance = self.default_appearance(widget)?;
        let no_fallback = || err("the fallback font was not embedded");
        let add_font = |resources: &mut Dictionary, font: &ChosenFont| {
            let own = font.add.iter().map(|object| (&font.name, object));
            for (name, object) in own.chain(font.text.color_fonts()) {
                let mut fonts = resources.get_dictionary("Font").cloned().unwrap_or_default();
                fonts.insert(name.clone(), object.clone());
                resources.set("Font", fonts);
            }
        };
        let chosen = match shown {
            Shown::Rich(..) => None,
            _ => self.choose_font(&appearance, &resources, &shown_text(shown))?,
        };
        if !matches!(shown, Shown::Rich(..)) {
            add_font(&mut resources, chosen.as_ref().or(fallback).ok_or_else(no_fallback)?);
        }

        // Everything but the text of the existing appearance is kept.
        let kept = existing.and_then(|stream| {
            let area = Rect::from_object(&file.resolve(stream.dict.get("BBox")?).ok()?).ok()?;
            let parts = split_appearance(&decode_with(file, &stream).ok()?)?;
            (area.width() > 0.0 && area.height() > 0.0).then_some((stream.dict, area, parts))
        });
        let mut content = ContentBuilder::new();
        let (mut dict, area, after) = match kept {
            Some((dict, area, (before, after))) => {
                before.iter().for_each(|op| write_operation(&mut content, op));
                (dict, area, after)
            }
            None => {
                let rotation = read_frame(widget, rect, &resolve)?.1;
                let (area, matrix) = rotated(rect, rotation);
                let (frame, _) = read_frame(widget, area, &resolve)?;
                frame.draw(&mut content);
                let mut dict = Dictionary::new().with("BBox", area.to_object());
                if let Some(matrix) = matrix {
                    dict.set("Matrix", crate::geometry::numbers(&matrix.to_array()));
                }
                (dict, area, Vec::new())
            }
        };
        let (frame, _) = read_frame(widget, area, &resolve)?;
        let alignment = match inherited(file, widget, "Q")? {
            Some(q) => q.as_integer(),
            None => file.resolve(self.form.get("Q").unwrap_or(&Object::Null))?.as_integer(),
        };
        let (margin, alignment) = (frame.margin(), alignment.unwrap_or(0));
        let fits = if let Shown::Rich(text, multiline) = shown {
            let chosen = self.rich_fonts(widget, &resources)?;
            let mut fonts: Vec<RichFont<'_>> = chosen
                .fonts
                .iter()
                .zip(&chosen.faces)
                .map(|(font, face)| RichFont { font: &font.text, resource: &font.name, face: face.clone() })
                .collect();
            if let (Some(font), Some(program)) = (fallback, &self.fallback) {
                let face = Face::new(&base_font_name(program));
                fonts.push(RichFont { font: &font.text, resource: &font.name, face });
            }
            let used = RefCell::new(BTreeSet::new());
            let pick = |format: &TextFormat, text: &str| {
                let index = self.rich_font(&chosen, format, text)?.unwrap_or(chosen.fonts.len());
                used.borrow_mut().insert(index);
                if index < fonts.len() { Ok(index) } else { Err(no_fallback()) }
            };
            let layout = RichLayout {
                fonts: &fonts,
                area,
                margin,
                multiline: *multiline,
                size: appearance.size,
                color: appearance.color(),
                alignment,
                style: &self.default_style(widget)?,
            };
            let fits = layout.draw(&mut content, text, &pick)?;
            for index in used.into_inner() {
                add_font(&mut resources, chosen.fonts.get(index).or(fallback).ok_or_else(no_fallback)?);
            }
            fits
        } else {
            let font = chosen.as_ref().or(fallback).ok_or_else(no_fallback)?;
            let text = VariableText {
                appearance: &appearance,
                font: &font.text,
                resource: &font.name,
                area,
                margin,
                alignment,
            };
            text.draw(&mut content, shown)?
        };
        if !fits
            && field.flags & flags::NO_SCROLL != 0
            && matches!(shown, Shown::Line(_) | Shown::Paragraphs(_) | Shown::Rich(..))
        {
            return Err(err(format!("the text of the field {} does not fit (DoNotScroll, Table 231)", field.name)));
        }
        after.iter().for_each(|op| write_operation(&mut content, op));
        for key in ["Length", "Filter", "DecodeParms", "DL"] {
            dict.remove(key.as_bytes());
        }
        dict.set("Type", Object::name("XObject"));
        dict.set("Subtype", Object::name("Form"));
        dict.set("Resources", resources);
        Ok(Some(flate_stream(dict, &content.finish()?)))
    }
}

/// Fonts that rich text can use.
struct RichFonts {
    fonts: Vec<ChosenFont>,
    faces: Vec<Face>,
    /// The font of `DA`.
    default: Option<usize>,
}

/// The entries of a field that change.
pub(crate) struct Change {
    value: Object,
    /// `RV`, or nothing if the field has no text.
    rich: Option<Object>,
    /// `I`, or nothing if the field has no options.
    indices: Option<Object>,
    /// `AS` of the widgets.
    states: Vec<(ObjectId, Name)>,
    shown: Option<Shown>,
}

/// All characters that are shown, for choosing a font.
fn shown_text(shown: &Shown) -> String {
    let text = match shown {
        Shown::Line(text) | Shown::Paragraphs(text) | Shown::Comb(text, _) => text.clone(),
        Shown::Rich(text, _) => text.plain_text(),
        Shown::List(options) => options.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>().join("\n"),
    };
    // Control characters become spaces, except for those between lines.
    let shown = |c: char| {
        if matches!(c, '\r' | '\n') {
            '\n'
        } else if c.is_control() {
            ' '
        } else {
            c
        }
    };
    text.chars().map(shown).collect()
}

/// The operations before and after the marked content `Tx` of an appearance
/// (12.7.4.3). Nothing if the appearance cannot be updated: it is damaged,
/// or shows text without marking it, which would remain visible.
fn split_appearance(data: &[u8]) -> Option<(Vec<Operation>, Vec<Operation>)> {
    let mut before = parse_content(data).ok()?;
    let is_text = |op: &Operation| matches!(op.operator.as_slice(), b"Tj" | b"TJ" | b"'" | b"\"" | b"Do" | b"BI");
    let begins = |op: &Operation| {
        matches!(op.operator.as_slice(), b"BMC" | b"BDC")
            && op.operands.first().and_then(Object::as_name).is_some_and(|tag| *tag == "Tx")
    };
    let Some(start) = before.iter().position(begins) else {
        return (!before.iter().any(is_text) && crate::content::check_nesting(&before).is_ok())
            .then_some((before, Vec::new()));
    };
    let mut depth = 0usize;
    let mut end = None;
    for (i, op) in before.iter().enumerate().skip(start) {
        match op.operator.as_slice() {
            b"BMC" | b"BDC" => depth += 1,
            b"EMC" => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let after = before.split_off(end? + 1);
    before.truncate(start);
    let whole: Vec<Operation> = before.iter().chain(&after).cloned().collect();
    (!whole.iter().any(is_text) && crate::content::check_nesting(&whole).is_ok()).then_some((before, after))
}

fn write_operation(content: &mut ContentBuilder, operation: &Operation) {
    if let Some(image) = operation.inline_image() {
        return crate::inline_image::write(content, &image.dict, &image.data);
    }
    for operand in &operation.operands {
        content.object(operand);
        content.raw(b" ");
    }
    content.raw(&operation.operator);
    content.raw(b"\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operators(ops: &[Operation]) -> String {
        ops.iter().map(Operation::operator_str).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn appearances_are_split_at_the_marked_content() {
        let data = b"q 0 g 0 0 9 9 re f Q /Tx BMC q /Span BMC BT (a) Tj ET EMC Q EMC 0 0 1 1 re s";
        let (before, after) = split_appearance(data).unwrap();
        assert_eq!((operators(&before).as_str(), operators(&after).as_str()), ("q g re f Q", "re s"));
        let (before, after) = split_appearance(b"0 0 1 1 re s").unwrap();
        assert_eq!((operators(&before).as_str(), after.len()), ("re s", 0));
        assert_eq!(split_appearance(b"").unwrap(), (Vec::new(), Vec::new()));
        for broken in [
            &b"BT (old) Tj ET"[..],
            b"/Tx BMC BT (a) Tj ET",
            b"q /Tx BMC Q EMC",
            b"(old) BT Tj ET /Tx BMC EMC",
            b"1 0 0",
        ] {
            assert!(split_appearance(broken).is_none(), "{}", String::from_utf8_lossy(broken));
        }
    }
}
