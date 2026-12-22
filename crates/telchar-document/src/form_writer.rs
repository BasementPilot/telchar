//! Writing the fields and widgets of a new document (ISO 32000-2 12.7.3,
//! 12.7.4, 12.5.6.19). The types are in [`crate::form`].

use crate::action::{Action, FieldEvent, WidgetEvent, additional_actions, script_action};
use crate::appearance::{
    DefaultAppearance, DeviceColor, Frame, Mark, Shown, VariableText, characteristics, draw_mark, rotated,
};
use crate::builder::{DocumentBuilder, ResourceKind};
use crate::button::{self, ButtonFace, CaptionPosition, WidgetLook};
use crate::field_font::FieldFontEntry;
use crate::form::{
    Alignment, CheckBox, ChoiceKind, ChoiceOption, Field, FieldId, FieldKind, Highlight, PushButton, RadioButtons,
    TextStyle, Widget, check_text, choice_value, flags,
};
use crate::geometry::Rect;
use crate::graphics::FormBuilder;
use crate::navigation::Targets;
use crate::rich_layout::{Face, RichFont, RichLayout};
use crate::rich_text::{DefaultStyle, ParagraphAlign, RichText, TextFormat};
use crate::signature::FieldLock;
use crate::structure::err;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use telchar_syntax::{Dictionary, Name, Object, ObjectId, PdfString, Result, encode_text_string};

/// The type of a field, as far as its widgets need it.
#[derive(Debug, Clone)]
enum Kind {
    Text { style: TextStyle, shown: Shown, no_scroll: bool },
    CheckBox(CheckBox),
    Radio(RadioButtons),
    Button(Box<PushButton>),
    Signature,
}

/// A widget that was added to a page.
#[derive(Debug, Clone)]
struct PlacedWidget {
    id: ObjectId,
    /// The entries of the annotation.
    dict: Dictionary,
    option: Option<String>,
    /// The appearance, if it has one.
    normal: Option<ObjectId>,
    /// The appearance of a button that is on.
    on: Option<ObjectId>,
    /// Other appearances (`R` and `D`) like `normal` and `on`.
    others: Vec<(&'static str, ObjectId, Option<ObjectId>)>,
    events: Vec<(WidgetEvent, Action)>,
    written: bool,
}

#[derive(Debug, Clone)]
struct FieldEntry {
    name: String,
    kind: Kind,
    dict: Dictionary,
    widgets: Vec<PlacedWidget>,
    /// Whether the field has a script that calculates its value.
    calculated: bool,
    place: Place,
}

/// What a field belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Form,
    /// The template with this index, as soon as it is known (12.7.7).
    Template(Option<usize>),
}

/// The form of the document being built.
#[derive(Debug, Default)]
pub(crate) struct FormState {
    pub(crate) fonts: Vec<FieldFontEntry>,
    /// Whether annotations that are no widgets refer to the default resources.
    pub(crate) fonts_in_use: bool,
    /// The number of the first font name that the document does not use.
    pub(crate) first_font: usize,
    fields: Vec<FieldEntry>,
    /// The order in which fields are calculated, as far as it was given.
    calculation_order: Vec<FieldId>,
    /// The fields' identifiers, assigned when the document is finished.
    ids: Vec<ObjectId>,
}

impl FormState {
    /// The fully qualified names of all fields.
    pub(crate) fn names(&self) -> Vec<String> {
        self.fields.iter().filter(|f| f.place == Place::Form).map(|f| f.name.clone()).collect()
    }
}

fn within(name: &str, other: &str) -> bool {
    name.strip_prefix(other).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Whether both cannot be names of fields with values in the same form.
pub(crate) fn names_conflict(a: &str, b: &str) -> bool {
    within(a, b) || within(b, a)
}

/// Identifies a widget of a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlacedId {
    field: usize,
    widget: usize,
}

/// Whether a name object can represent the state of a button without
/// confusing anybody.
fn is_plain_state(text: &str) -> bool {
    !text.is_empty() && text.len() <= 127 && text != "Off" && text.bytes().all(|b| (0x20..0x7F).contains(&b))
}

/// The names of the states of the widgets that are on, and `Opt` if the
/// names cannot represent them (Table 230).
fn button_states(options: &[String]) -> Result<(Vec<Name>, Option<Object>)> {
    if options.iter().all(|o| is_plain_state(o)) {
        let names = options.iter().map(|o| Name::new(o.clone().into_bytes())).collect::<Result<_>>()?;
        return Ok((names, None));
    }
    // Widgets with the same value are switched together.
    let position = |option: &String| options.iter().position(|o| o == option).unwrap_or(0);
    let names = options.iter().map(|o| Name::new(position(o).to_string().into_bytes())).collect::<Result<_>>()?;
    Ok((names, Some(Object::Array(options.iter().map(|o| encode_text_string(o).into()).collect()))))
}

/// Collects the flags of a field.
#[derive(Default)]
struct Flags(i64);

impl Flags {
    fn set(&mut self, set: bool, flag: i64) {
        self.0 |= if set { flag } else { 0 };
    }
}

impl DocumentBuilder {
    pub(crate) fn field_font(&self, style: &TextStyle) -> Result<&FieldFontEntry> {
        self.form.fonts.get(style.font.0).ok_or_else(|| err("the field font was not added to this document"))
    }

    pub(crate) fn style_entries(&self, dict: &mut Dictionary, style: &TextStyle) -> Result<()> {
        if !style.size.is_finite() || style.size < 0.0 {
            return Err(err("the font size of a form field shall not be negative"));
        }
        style.color.check()?;
        let da = DefaultAppearance::to_bytes(&self.field_font(style)?.name, style.size, style.color)?;
        dict.set("DA", PdfString::literal(da));
        if style.alignment != Alignment::Left {
            dict.set("Q", style.alignment as i64);
        }
        Ok(())
    }

    /// The entries for rich text: the string itself, and `DS`.
    pub(crate) fn rich_entries(
        &self,
        dict: &mut Dictionary,
        style: &TextStyle,
        key: &'static str,
        text: &RichText,
    ) -> Result<()> {
        // The style string of DA in the other notation (Table 228).
        let base = &self.field_font(style)?.base;
        let mut format = TextFormat::new().family(base.split('-').next().unwrap_or(base));
        format.size = (style.size > 0.0).then_some(style.size);
        let component = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        match style.color {
            DeviceColor::Gray(g) => format = format.color(component(g), component(g), component(g)),
            DeviceColor::Rgb(r, g, b) => format = format.color(component(r), component(g), component(b)),
            DeviceColor::Cmyk(..) => {}
        }
        let align = match style.alignment {
            Alignment::Left => ParagraphAlign::Left,
            Alignment::Center => ParagraphAlign::Center,
            Alignment::Right => ParagraphAlign::Right,
        };
        let style = DefaultStyle { text: format, align: Some(align), ..DefaultStyle::default() };
        dict.set("DS", encode_text_string(&style.to_css()?));
        dict.set(key, encode_text_string(&text.to_xml()?));
        Ok(())
    }

    pub(crate) fn draw_rich_text(
        &self,
        form: &mut FormBuilder,
        area: Rect,
        margin: f64,
        style: &TextStyle,
        text: &RichText,
        multiline: bool,
    ) -> Result<bool> {
        let entries = &self.form.fonts;
        let faces: Vec<Face> = entries.iter().map(|entry| Face::new(&entry.base)).collect();
        let fonts: Vec<RichFont<'_>> = entries
            .iter()
            .zip(&faces)
            .map(|(entry, face)| RichFont { font: &entry.text, resource: &entry.name, face: face.clone() })
            .collect();
        self.field_font(style)?;
        let used = RefCell::new(BTreeSet::new());
        let pick = |format: &TextFormat, text: &str| {
            let text: String = text.chars().filter(|c| !c.is_control()).collect();
            let usable = |i: usize| entries[i].text.check(&text).is_ok();
            let Some(index) = Face::choose(&faces, Some(style.font.0), format, &usable) else {
                // Fails with the first character that the font does not have.
                entries[style.font.0].text.check(&text)?;
                return Err(err("no font for rich text"));
            };
            used.borrow_mut().insert(index);
            Ok(index)
        };
        let layout = RichLayout {
            fonts: &fonts,
            area,
            margin,
            multiline,
            size: style.size,
            color: style.color,
            alignment: style.alignment as i64,
            style: &DefaultStyle::default(),
        };
        let fits = layout.draw(form.content(), text, &pick)?;
        for index in used.into_inner() {
            entries[index].add_to(form)?;
        }
        Ok(fits)
    }

    /// Adds a form field. It is shown by its widgets, see
    /// [`PageBuilder::add_widget`](crate::PageBuilder::add_widget); a field
    /// without widgets only holds a value.
    ///
    /// Fails if the name is in use, or if the value does not fit the type.
    pub fn add_field(&mut self, field: Field) -> Result<FieldId> {
        self.create_field(field, Place::Form)
    }

    /// Adds a form field for a template
    /// ([`DocumentBuilder::add_template`], 12.7.7). All its widgets shall be
    /// on the same template. It is not part of the form, but pages made from
    /// the template get fields like it.
    ///
    /// The form and other templates may have fields of the same name; see
    /// [`PageTemplate::rename`](crate::PageTemplate::rename).
    pub fn add_template_field(&mut self, field: Field) -> Result<FieldId> {
        self.create_field(field, Place::Template(None))
    }

    fn create_field(&mut self, field: Field, place: Place) -> Result<FieldId> {
        let mut dict = Dictionary::new();
        let mut ff = Flags::default();
        ff.set(field.read_only, flags::READ_ONLY);
        ff.set(field.required, flags::REQUIRED);
        ff.set(field.no_export, flags::NO_EXPORT);
        let kind = match field.kind {
            FieldKind::Text(mut text) => {
                ff.set(text.multiline, flags::MULTILINE);
                ff.set(text.password, flags::PASSWORD);
                ff.set(text.file_select, flags::FILE_SELECT);
                ff.set(text.no_spell_check, flags::NO_SPELL_CHECK);
                ff.set(text.no_scroll, flags::NO_SCROLL);
                ff.set(text.comb, flags::COMB);
                ff.set(text.rich.is_some(), flags::RICH_TEXT);
                if let Some(rich) = &text.rich {
                    if text.comb || text.password || text.file_select {
                        return Err(err("a comb, password or file field cannot have rich text (Table 231)"));
                    }
                    let plain = rich.plain_text();
                    if !text.value.is_empty() && text.value != plain {
                        return Err(err("the value of a rich text field shall be its text (Table 231)"));
                    }
                    text.value = plain;
                    self.rich_entries(&mut dict, &text.style, "RV", rich)?;
                }
                if text.comb && (text.multiline || text.password || text.file_select || text.max_length.is_none()) {
                    return Err(err(
                        "a comb field needs a maximum length and cannot be a multiline, password or file field \
                         (Table 231)",
                    ));
                }
                if text.max_length == Some(0) {
                    return Err(err("the maximum length of a text field shall be positive"));
                }
                dict.set("FT", Object::name("Tx"));
                self.style_entries(&mut dict, &text.style)?;
                for (key, value) in [("V", &text.value), ("DV", &text.default)] {
                    check_text(value, ff.0, text.max_length)?;
                    if !value.is_empty() {
                        dict.set(key, encode_text_string(value));
                    }
                }
                if let Some(max) = text.max_length {
                    dict.set("MaxLen", max);
                }
                let shown = match text.max_length {
                    _ if text.rich.is_some() => Shown::Rich(text.rich.unwrap_or_default(), text.multiline),
                    Some(cells) if text.comb => Shown::Comb(text.value, cells),
                    _ if text.multiline => Shown::Paragraphs(text.value),
                    _ => Shown::Line(text.value),
                };
                Kind::Text { style: text.style, shown, no_scroll: text.no_scroll }
            }
            FieldKind::CheckBox(check_box) => {
                if check_box.export.is_empty() {
                    return Err(err("a check box shall have an export value"));
                }
                dict.set("FT", Object::name("Btn"));
                Kind::CheckBox(check_box)
            }
            FieldKind::Radio(radio) => {
                ff.set(true, flags::RADIO);
                ff.set(radio.always_one, flags::NO_TOGGLE_TO_OFF);
                ff.set(radio.in_unison, flags::UNISON);
                if radio.always_one && radio.value.is_none() {
                    return Err(err("one of the radio buttons shall be on (NoToggleToOff, Table 229)"));
                }
                dict.set("FT", Object::name("Btn"));
                Kind::Radio(radio)
            }
            FieldKind::Choice(mut choice) => {
                let mut first = 0;
                match choice.kind {
                    ChoiceKind::ListBox { multi_select, top } => {
                        ff.set(multi_select, flags::MULTI_SELECT);
                        if top != 0 && top >= choice.options.len() {
                            return Err(err("the first visible option does not exist (TI, Table 234)"));
                        }
                        first = top;
                    }
                    ChoiceKind::ComboBox { editable } => {
                        ff.set(true, flags::COMBO);
                        ff.set(editable, flags::EDIT);
                    }
                }
                ff.set(choice.sort, flags::SORT);
                ff.set(choice.commit_at_once, flags::COMMIT);
                if choice.sort {
                    choice.options.sort_by_cached_key(|o| (o.text.to_lowercase(), o.text.clone()));
                }
                let texts: Vec<&String> = choice.options.iter().map(|o| &o.text).collect();
                if let Some((_, text)) = texts.iter().enumerate().find(|(i, t)| texts[..*i].contains(t)) {
                    return Err(err(format!("the choice field has two options {text:?}")));
                }
                dict.set("FT", Object::name("Ch"));
                self.style_entries(&mut dict, &choice.style)?;
                dict.set("Opt", Object::Array(choice.options.iter().map(ChoiceOption::to_object).collect()));
                if first != 0 {
                    dict.set("TI", first);
                }
                let (value, indices) = choice_value(&choice.selected, &choice.options, ff.0)?;
                let (default, _) = choice_value(&choice.default, &choice.options, ff.0)?;
                for (key, value) in [("V", value), ("I", indices), ("DV", default)] {
                    if value != Object::Null {
                        dict.set(key, value);
                    }
                }
                // Every option may be shown at some time.
                let font = &self.field_font(&choice.style)?.text;
                texts.iter().try_for_each(|t| font.check(t))?;
                let shown = match choice.kind {
                    ChoiceKind::ComboBox { .. } => Shown::Line(choice.selected.first().cloned().unwrap_or_default()),
                    ChoiceKind::ListBox { .. } => {
                        Shown::List(texts[first..].iter().map(|&t| (t.clone(), choice.selected.contains(t))).collect())
                    }
                };
                Kind::Text { style: choice.style, shown, no_scroll: false }
            }
            FieldKind::Button(button) => {
                ff.set(true, flags::PUSH_BUTTON);
                dict.set("FT", Object::name("Btn"));
                self.style_entries(&mut dict, &button.style)?;
                Kind::Button(Box::new(button))
            }
        };
        if ff.0 != 0 {
            dict.set("Ff", ff.0);
        }
        for (key, text) in [("TU", &field.description), ("TM", &field.export_name)] {
            if let Some(text) = text {
                dict.set(key, encode_text_string(text));
            }
        }
        let mut scripts = Dictionary::new();
        for (event, script) in &field.scripts {
            if matches!(kind, Kind::CheckBox(_) | Kind::Radio(_) | Kind::Button(_)) {
                return Err(err(format!("the button field {} has no events (12.6.3 NOTE 2)", field.name)));
            }
            if scripts.contains_key(event.key()) {
                return Err(err(format!("the field {} has two scripts for an event", field.name)));
            }
            scripts.set(event.key(), script_action(script, &self.view.script_streams)?);
        }
        let calculated = scripts.contains_key(FieldEvent::Calculate.key());
        if !scripts.is_empty() {
            dict.set("AA", scripts);
        }
        let id = self.add_entry(field.name, kind, dict, place)?;
        self.form.fields[id.0].calculated = calculated;
        Ok(id)
    }

    /// Sets the order in which the scripts for [`FieldEvent::Calculate`] run
    /// (`CO`, Table 224). Fields that are not named follow in the order in
    /// which they were added.
    pub fn set_calculation_order(&mut self, fields: &[FieldId]) -> Result<()> {
        for (index, field) in fields.iter().enumerate() {
            let is_calculated = |f: &FieldEntry| f.calculated && f.place == Place::Form;
            if !self.form.fields.get(field.0).is_some_and(is_calculated) || fields[..index].contains(field) {
                return Err(err("the calculation order shall name fields with a calculation script, each once"));
            }
        }
        self.form.calculation_order = fields.to_vec();
        Ok(())
    }

    fn add_entry(&mut self, name: String, kind: Kind, dict: Dictionary, place: Place) -> Result<FieldId> {
        if name.split('.').any(str::is_empty) {
            return Err(err(format!("the field name {name:?} has an empty part (12.7.4.2)")));
        }
        let mut others = self.form.fields.iter().filter(|f| f.place == place && place == Place::Form);
        if let Some(other) = others.find(|f| names_conflict(&f.name, &name)) {
            let message = format!("the field name {name:?} conflicts with the field {:?} (12.7.4.2)", other.name);
            return Err(err(message));
        }
        self.form.fields.push(FieldEntry { name, kind, dict, widgets: Vec::new(), calculated: false, place });
        Ok(FieldId(self.form.fields.len() - 1))
    }

    /// Checks that the widgets of a page belong to fields of the form, or
    /// those of a template to fields of their own.
    pub(crate) fn assign_widgets(&mut self, widgets: &[PlacedId], template: Option<usize>) -> Result<()> {
        for (i, widget) in widgets.iter().enumerate() {
            // Only templates need them, and pages can have many widgets.
            let before = if template.is_some() { &widgets[..i] } else { &[] };
            let others: Vec<String> = before
                .iter()
                .filter(|w| w.field != widget.field)
                .map(|w| self.form.fields[w.field].name.clone())
                .collect();
            let entry = &mut self.form.fields[widget.field];
            let name = &entry.name;
            match (template, entry.place) {
                (None, Place::Form) => {}
                (None, Place::Template(_)) => {
                    return Err(err(format!("the field {name} is for a template and cannot be on a page (12.7.7)")));
                }
                // Signature fields have one widget, which shows where they are.
                (Some(_), Place::Form) if matches!(entry.kind, Kind::Signature) => {
                    entry.place = Place::Template(template)
                }
                (Some(_), Place::Form) => {
                    let message = format!(
                        "the field {name} is part of the form; a template needs fields from add_template_field"
                    );
                    return Err(err(message));
                }
                (Some(_), Place::Template(None)) => entry.place = Place::Template(template),
                (Some(_), Place::Template(known)) if known == template => {}
                (Some(_), Place::Template(_)) => {
                    return Err(err(format!("the field {name} has widgets on two templates")));
                }
            }
            if template.is_some()
                && let Some(other) = others.iter().find(|other| names_conflict(other, &entry.name))
            {
                let message = format!("the field name {:?} conflicts with the field {other:?} (12.7.4.2)", entry.name);
                return Err(err(message));
            }
        }
        Ok(())
    }

    /// Adds an empty signature field and its widget.
    pub(crate) fn place_signature(
        &mut self,
        name: &str,
        rect: Rect,
        contents: Option<&str>,
        lock: Option<&FieldLock>,
    ) -> Result<PlacedId> {
        if !rect.is_finite() {
            return Err(err("the rectangle of a signature field shall be finite"));
        }
        let mut dict = Dictionary::new().with("FT", Object::name("Sig"));
        if let Some(lock) = lock {
            dict.set("Lock", self.add_object(lock.to_dictionary()));
        }
        let field = self.add_entry(name.to_owned(), Kind::Signature, dict, Place::Form)?;
        self.place_widget(field, Widget { contents: contents.map(str::to_owned), ..Widget::new(rect) })
    }

    /// Sets an entry of a signature field that was added before.
    pub(crate) fn set_signature_entry(
        &mut self,
        name: &str,
        key: &'static str,
        value: impl Into<Object>,
    ) -> Result<()> {
        let field = self.form.fields.iter_mut().find(|f| f.name == name && matches!(f.kind, Kind::Signature));
        let field = field.ok_or_else(|| err(format!("there is no signature field {name:?}")))?;
        field.dict.set(key, value);
        Ok(())
    }

    /// Creates the widget annotation of a field with its appearances.
    pub(crate) fn place_widget(&mut self, field: FieldId, widget: Widget) -> Result<PlacedId> {
        let rect = widget.rect;
        let entry = self.form.fields.get(field.0).ok_or_else(|| err("the form field was not added"))?;
        let (name, kind) = (entry.name.clone(), entry.kind.clone());
        let signature = matches!(kind, Kind::Signature);
        let empty = rect.width() <= 0.0 || rect.height() <= 0.0;
        if !rect.is_finite() || !signature && empty {
            return Err(err(format!("the rectangle of the form field {name} shall be finite and not empty")));
        }
        if widget.rotation % 90 != 0 {
            return Err(err("the rotation of a widget shall be a multiple of 90 (Table 192)"));
        }
        if !widget.border_width.is_finite() || widget.border_width < 0.0 {
            return Err(err("the border of a widget shall not have a negative width (Table 168)"));
        }
        // The flags Hidden and Print (Table 167).
        let annotation_flags = if widget.hidden { 1 << 1 } else { 0 } | if widget.print { 1 << 2 } else { 0 };
        let mut dict = Dictionary::new()
            .with("Type", Object::name("Annot"))
            .with("Subtype", Object::name("Widget"))
            .with("Rect", rect.to_object())
            .with("F", annotation_flags);
        if let Some(contents) = &widget.contents {
            dict.set("Contents", encode_text_string(contents));
        }
        if let Some(visibility) = widget.visibility {
            dict.set("OC", visibility.0);
        }
        let button = if let Kind::Button(button) = &kind { Some(button) } else { None };
        let has_down = widget.down.is_some() || button.is_some_and(|b| b.down != ButtonFace::default());
        if has_down && widget.highlight.is_some_and(|h| h != Highlight::Push) {
            return Err(err("the down appearance of a widget is only shown with Highlight::Push (Table 191)"));
        }
        let highlight = widget.highlight.or((button.is_some() || has_down).then_some(Highlight::Push));
        if let Some(highlight) = highlight {
            dict.set("H", Object::name(highlight.name()));
        }
        let events = widget.events.clone();
        let mut placed = PlacedWidget {
            id: self.reserve(),
            dict,
            option: None,
            normal: None,
            on: None,
            others: Vec::new(),
            events,
            written: false,
        };
        if signature {
            // Nothing is visible before signing, but there shall be an
            // appearance unless the rectangle is empty (Table 166).
            if !empty {
                placed.normal = Some(FormBuilder::new(Rect::from_size(rect.width(), rect.height())).write(self)?);
            }
        } else if let Err(error) = self.draw_widget(&name, &kind, field, &widget, &mut placed) {
            // The document can still be finished without the widget.
            self.set_object(placed.id, Object::Null)?;
            return Err(error);
        }
        let widgets = &mut self.form.fields[field.0].widgets;
        widgets.push(placed);
        Ok(PlacedId { field: field.0, widget: widgets.len() - 1 })
    }

    fn draw_widget(
        &mut self,
        name: &str,
        kind: &Kind,
        field: FieldId,
        widget: &Widget,
        placed: &mut PlacedWidget,
    ) -> Result<()> {
        let (area, matrix) = rotated(widget.rect, widget.rotation);
        let is_radio = matches!(kind, Kind::Radio(_));
        let mark = widget.mark.unwrap_or(if is_radio { Mark::Circle } else { Mark::Check });
        let frame = Frame {
            area,
            background: widget.background,
            border: widget.border,
            width: widget.border_width,
            style: widget.border_style.clone(),
            round: is_radio && mark == Mark::Circle,
            corners: (0.0, 0.0),
        };
        let (mut mk, bs) = characteristics(&frame, widget.rotation)?;
        let empty = |frame: &Frame| {
            let mut form = FormBuilder::new(area);
            if let Some(matrix) = matrix {
                form.set_matrix(matrix);
            }
            frame.draw(form.content());
            form
        };
        let mut form = empty(&frame);
        let looks = [("R", widget.rollover), ("D", widget.down)];
        let recolored = |look: Option<WidgetLook>| -> Result<(Frame, WidgetLook)> {
            let look = look.unwrap_or_default();
            [look.background, look.border, look.text].into_iter().flatten().try_for_each(DeviceColor::check)?;
            let border = frame.border.map(|border| look.border.unwrap_or(border));
            Ok((Frame { background: look.background.or(frame.background), border, ..frame.clone() }, look))
        };
        match kind {
            Kind::Signature => {}
            Kind::Text { style, shown, no_scroll } => {
                if looks.iter().any(|(_, look)| look.is_some()) {
                    return Err(err(format!(
                        "the field {name} has a variable text, so it cannot have other appearances (12.7.4.3)"
                    )));
                }
                let fits = self.draw_field_text(&mut form, &frame, style, shown, true)?;
                if *no_scroll && !fits {
                    return Err(err(format!("the text of the field {name} does not fit (DoNotScroll, Table 231)")));
                }
            }
            Kind::Button(button) => {
                self.button_entries(button, &mut mk)?;
                self.draw_button(&mut form, &frame, button, &ButtonFace::default(), None)?;
                for ((key, look), face) in looks.into_iter().zip([&button.rollover, &button.down]) {
                    if look.is_some() || *face != ButtonFace::default() {
                        let (frame, look) = recolored(look)?;
                        let mut form = empty(&frame);
                        self.draw_button(&mut form, &frame, button, face, look.text)?;
                        placed.others.push((key, form.write(self)?, None));
                    }
                }
            }
            Kind::CheckBox(check_box) => placed.option = Some(check_box.export.clone()),
            Kind::Radio(radio) => {
                let value = widget.option.clone().ok_or_else(|| err("a radio button needs an option"))?;
                let used = self.form.fields[field.0].widgets.iter().any(|w| w.option.as_ref() == Some(&value));
                if used && !radio.in_unison {
                    return Err(err(format!("two radio buttons of {name} have the option {value:?}")));
                }
                placed.option = Some(value);
            }
        }
        if placed.option.is_some() {
            widget.mark_color.check()?;
            let by = frame.margin();
            let inner = Rect { llx: area.llx + by, lly: area.lly + by, urx: area.urx - by, ury: area.ury - by };
            let mut marked = form.clone();
            draw_mark(marked.content(), mark, inner, widget.mark_color);
            placed.on = Some(marked.write(self)?);
            for (key, look) in looks {
                if look.is_some() {
                    let (frame, look) = recolored(look)?;
                    let off = empty(&frame);
                    let mut on = off.clone();
                    draw_mark(on.content(), mark, inner, look.text.unwrap_or(widget.mark_color));
                    let on = on.write(self)?;
                    placed.others.push((key, off.write(self)?, Some(on)));
                }
            }
        }
        placed.dict.set("BS", bs);
        if !mk.is_empty() {
            placed.dict.set("MK", mk);
        }
        placed.normal = Some(form.write(self)?);
        Ok(())
    }

    /// The captions and icons in `MK` (Table 192).
    fn button_entries(&self, button: &PushButton, mk: &mut Dictionary) -> Result<()> {
        button.fit.check()?;
        let (normal, position) = (button.icon, button.position);
        let all = [&button.rollover, &button.down];
        if position == CaptionPosition::NoIcon {
            if normal.is_some() || all.iter().any(|f| f.icon.is_some()) {
                return Err(err("the position of the caption says that the button has no icon (TP, Table 192)"));
            }
        } else if normal.is_none() {
            return Err(err("the position of the caption requires an icon of the button (TP, Table 192)"));
        }
        mk.set("CA", encode_text_string(&button.caption));
        for (key, face) in [("RC", all[0]), ("AC", all[1])] {
            if let Some(caption) = &face.caption {
                mk.set(key, encode_text_string(caption));
            }
        }
        for (key, icon) in [("I", normal), ("RI", all[0].icon), ("IX", all[1].icon)] {
            if let Some(icon) = icon {
                self.form_box(icon)?;
                mk.set(key, icon);
            }
        }
        if position != CaptionPosition::NoIcon {
            mk.set("TP", position as i64);
            let fit = button.fit.to_dictionary();
            if !fit.is_empty() {
                mk.set("IF", fit);
            }
        }
        Ok(())
    }

    /// Draws the icon and the caption of a push-button.
    fn draw_button(
        &self,
        form: &mut FormBuilder,
        frame: &Frame,
        button: &PushButton,
        face: &ButtonFace,
        color: Option<DeviceColor>,
    ) -> Result<()> {
        let caption = face.caption.as_ref().unwrap_or(&button.caption);
        let mut style = TextStyle { alignment: Alignment::Center, ..button.style };
        style.color = color.unwrap_or(style.color);
        let mut room = (0.0, 0.0);
        if !matches!(button.position, CaptionPosition::NoIcon | CaptionPosition::NoCaption | CaptionPosition::Overlaid)
        {
            let font = self.field_font(&style)?;
            let appearance = DefaultAppearance::to_bytes(&font.name, style.size, style.color)?;
            let text = VariableText {
                appearance: &DefaultAppearance::parse(&appearance)?,
                font: &font.text,
                resource: &font.name,
                area: frame.area,
                margin: frame.margin(),
                alignment: style.alignment as i64,
            };
            (style.size, room) = text.caption_room(caption, button.position);
        }
        let (for_caption, for_icon) = button::spaces(frame, button.position, &button.fit, room);
        if let (Some(icon), Some(space)) = (face.icon.or(button.icon), for_icon) {
            if space.width() <= 0.0 || space.height() <= 0.0 {
                return Err(err("the push-button has no space for its icon next to the caption"));
            }
            let name = form.resources().add(ResourceKind::XObject, icon);
            button::draw_icon(form.content(), &name, self.form_box(icon)?, space, &button.fit);
        }
        if let Some(area) = for_caption {
            // The border is around the whole button, not the caption.
            let frame = if area == frame.area { frame } else { &Frame { area, border: None, ..frame.clone() } };
            self.draw_field_text(form, frame, &style, &Shown::Line(caption.clone()), false)?;
        }
        Ok(())
    }

    fn draw_field_text(
        &self,
        form: &mut FormBuilder,
        frame: &Frame,
        style: &TextStyle,
        shown: &Shown,
        variable: bool,
    ) -> Result<bool> {
        if let Shown::Rich(text, multiline) = shown {
            return self.draw_rich_text(form, frame.area, frame.margin(), style, text, *multiline);
        }
        let font = self.field_font(style)?;
        font.add_to(form)?;
        let text = VariableText {
            appearance: &DefaultAppearance::parse(&DefaultAppearance::to_bytes(&font.name, style.size, style.color)?)?,
            font: &font.text,
            resource: &font.name,
            area: frame.area,
            margin: frame.margin(),
            alignment: style.alignment as i64,
        };
        if variable { text.draw(form.content(), shown) } else { text.draw_text(form.content(), shown) }
    }

    /// Assigns the identifiers of all fields, before widgets are written.
    pub(crate) fn number_fields(&mut self) {
        let merged: Vec<Option<ObjectId>> = self
            .form
            .fields
            .iter()
            .map(|f| if let [widget] = f.widgets.as_slice() { Some(widget.id) } else { None })
            .collect();
        self.form.ids = merged.into_iter().map(|id| id.unwrap_or_else(|| self.reserve())).collect();
    }

    /// The entries of a widget annotation that decide how it looks.
    pub(crate) fn widget_look(&self, placed: PlacedId) -> Result<Dictionary> {
        let entry = &self.form.fields[placed.field];
        let widget = &entry.widgets[placed.widget];
        let mut dict = widget.dict.clone();
        if let (Some(normal), Some(on)) = (widget.normal, widget.on) {
            let (states, _) = button_states(&entry.options())?;
            let state = states[placed.widget].clone();
            let both = |off: ObjectId, on: ObjectId| {
                let mut appearances = Dictionary::new();
                appearances.insert(state.clone(), on);
                appearances.with("Off", off)
            };
            let mut ap = Dictionary::new().with("N", both(normal, on));
            for &(key, off, on) in &widget.others {
                if let Some(on) = on {
                    ap.set(key, both(off, on));
                }
            }
            dict.set("AP", ap);
            let is_on = match &entry.kind {
                Kind::CheckBox(check_box) => check_box.checked,
                Kind::Radio(radio) => radio.value == widget.option,
                _ => false,
            };
            dict.set("AS", if is_on { state.into() } else { Object::name("Off") });
        } else if let Some(normal) = widget.normal {
            let mut ap = Dictionary::new().with("N", normal);
            if self.pdfa.is_some() && matches!(entry.kind, Kind::Button(_)) {
                // PDF/A demands states of all buttons.
                ap.set("N", Dictionary::new().with("Default", normal));
                dict.set("AS", Object::name("Default"));
            }
            widget.others.iter().for_each(|&(key, form, _)| ap.set(key, form));
            dict.set("AP", ap);
        }
        Ok(dict)
    }

    /// Writes a widget annotation that is on a page, merged with its field
    /// if there are no others.
    pub(crate) fn write_widget(
        &mut self,
        placed: PlacedId,
        page: ObjectId,
        struct_parent: Option<i64>,
        targets: Targets<'_>,
    ) -> Result<ObjectId> {
        let entry = &self.form.fields[placed.field];
        let widget = &entry.widgets[placed.widget];
        if widget.written {
            return Err(err(format!("a page with the form field {} was added twice", entry.name)));
        }
        let mut dict = self.widget_look(placed)?.with("P", page);
        if let Some(key) = struct_parent {
            dict.set("StructParent", key);
        }
        if let Kind::Button(button) = &entry.kind
            && let Some(action) = &button.action
        {
            dict.set("A", action.write(targets)?);
        }
        let events = widget.events.iter().map(|(event, action)| (event.key(), action));
        let mut events = additional_actions(events, targets)?;
        if entry.widgets.len() == 1 {
            for (key, value) in entry.dictionary()?.iter() {
                // The events of the widget and of the field have different keys.
                if *key == "AA"
                    && let Object::Dictionary(scripts) = value
                {
                    scripts.iter().for_each(|(k, v)| events.insert(k.clone(), v.clone()));
                } else {
                    dict.insert(key.clone(), value.clone());
                }
            }
        } else {
            dict.set("Parent", self.form.ids[placed.field]);
        }
        if !events.is_empty() {
            dict.set("AA", events);
        }
        let id = widget.id;
        self.set_object(id, dict)?;
        self.form.fields[placed.field].widgets[placed.widget].written = true;
        Ok(id)
    }

    /// Writes the field hierarchy and returns the interactive form
    /// dictionary (Table 224).
    pub(crate) fn write_form(&mut self) -> Result<Option<Dictionary>> {
        // The fonts of text annotations are in the form, too (12.7.4.3).
        if self.form.fields.is_empty() && !self.form.fonts_in_use {
            return Ok(None);
        }
        for entry in &self.form.fields {
            if entry.widgets.iter().any(|w| !w.written) {
                return Err(err(format!("a page with the form field {} was not added to the document", entry.name)));
            }
            if entry.place == Place::Template(None) {
                return Err(err(format!("the field {} for a template is not on any", entry.name)));
            }
        }
        let mut groups: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
        for (index, entry) in self.form.fields.iter().enumerate() {
            let template = if let Place::Template(template) = entry.place { template } else { None };
            groups.entry(template).or_default().push(index);
        }
        let roots = self.write_hierarchy(&groups.remove(&None).unwrap_or_default())?;
        for fields in groups.into_values() {
            // Only the widgets lead to these fields.
            self.write_hierarchy(&fields)?;
        }
        let mut form = Dictionary::new().with("Fields", Object::Array(roots));
        if let Some(first) = self.form.fonts.first() {
            form.set("DA", PdfString::literal(DefaultAppearance::to_bytes(&first.name, 0.0, DeviceColor::BLACK)?));
            let mut fonts = Dictionary::new();
            for font in &self.form.fonts {
                font.objects().into_iter().for_each(|(name, id)| {
                    fonts.insert(name, id);
                });
            }
            form.set("DR", Dictionary::new().with("Font", fonts));
        }
        let mut order: Vec<usize> = self.form.calculation_order.iter().map(|f| f.0).collect();
        let rest = (0..self.form.fields.len()).filter(|i| {
            let field = &self.form.fields[*i];
            field.calculated && field.place == Place::Form && !order.contains(i)
        });
        let rest: Vec<usize> = rest.collect();
        order.extend(rest);
        if !order.is_empty() {
            form.set("CO", Object::Array(order.into_iter().map(|i| self.form.ids[i].into()).collect()));
        }
        if self.form.fields.iter().any(|f| f.place == Place::Form && matches!(f.kind, Kind::Signature)) {
            // SignaturesExist (Table 225).
            form.set("SigFlags", 1);
        }
        Ok(Some(form))
    }

    /// Writes these fields and those above them, and returns the roots.
    fn write_hierarchy(&mut self, fields: &[usize]) -> Result<Vec<Object>> {
        // Non-terminal fields by name, and the kids of every node. The kids
        // of "" are the root fields.
        let mut nodes: BTreeMap<String, ObjectId> = BTreeMap::new();
        let mut kids: BTreeMap<String, Vec<Object>> = BTreeMap::new();
        for &index in fields {
            let id = self.form.ids[index];
            let name = self.form.fields[index].name.clone();
            let (mut child, mut path) = (id, name.as_str());
            let mut parent = None;
            loop {
                let above = path.rsplit_once('.').map_or("", |(above, _)| above);
                kids.entry(above.to_owned()).or_default().push(child.into());
                if above.is_empty() {
                    break;
                }
                let known = nodes.get(above).copied();
                let node = known.unwrap_or_else(|| self.reserve());
                parent.get_or_insert(node);
                if known.is_some() {
                    break;
                }
                nodes.insert(above.to_owned(), node);
                (child, path) = (node, above);
            }
            let entry = &self.form.fields[index];
            if entry.widgets.len() != 1 {
                let mut dict = entry.dictionary()?;
                if !entry.widgets.is_empty() {
                    dict.set("Kids", Object::Array(entry.widgets.iter().map(|w| w.id.into()).collect()));
                }
                self.set_object(id, dict)?;
            }
            if let Some(parent) = parent {
                self.object_dictionary(id)?.set("Parent", parent);
            }
        }
        for (path, id) in &nodes {
            let (above, partial) = path.rsplit_once('.').unwrap_or(("", path));
            let children = kids.remove(path).unwrap_or_default();
            let mut dict =
                Dictionary::new().with("T", encode_text_string(partial)).with("Kids", Object::Array(children));
            if let Some(&parent) = nodes.get(above) {
                dict.set("Parent", parent);
            }
            self.set_object(*id, dict)?;
        }
        Ok(kids.remove("").unwrap_or_default())
    }
}

impl FieldEntry {
    fn options(&self) -> Vec<String> {
        self.widgets.iter().filter_map(|w| w.option.clone()).collect()
    }

    /// The entries of the field without `Parent` and `Kids`.
    fn dictionary(&self) -> Result<Dictionary> {
        let mut dict = self.dict.clone();
        let partial = self.name.rsplit('.').next().unwrap_or_default();
        dict.set("T", encode_text_string(partial));
        let options = self.options();
        let (states, opt) = button_states(&options)?;
        let state = |option: Option<&String>| match option {
            None => Ok(Object::name("Off")),
            Some(option) => match options.iter().position(|o| o == option) {
                Some(i) => Ok(states[i].clone().into()),
                None => Err(err(format!("no button of the field {} has the option {option:?}", self.name))),
            },
        };
        let (value, default) = match &self.kind {
            // States are defined by widgets only (12.7.5.2.3).
            Kind::CheckBox(c) if !options.is_empty() => {
                (state(c.checked.then_some(&c.export))?, state(c.default.then_some(&c.export))?)
            }
            Kind::Radio(r) => (state(r.value.as_ref())?, state(r.default.as_ref())?),
            _ => return Ok(dict),
        };
        dict.set("V", value);
        dict.set("DV", default);
        if let Some(opt) = opt {
            dict.set("Opt", opt);
        }
        Ok(dict)
    }
}
