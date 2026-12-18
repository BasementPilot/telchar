//! Creating interactive forms (ISO 32000-2 12.7): text fields, check boxes,
//! radio buttons, list and combo boxes, push-buttons.
//!
//! A [`Field`] holds the value and is added to the document with
//! [`DocumentBuilder::add_field`](crate::DocumentBuilder::add_field). Its
//! [`Widget`]s show it on pages, see
//! [`PageBuilder::add_widget`](crate::PageBuilder::add_widget). Names with
//! periods, such as `address.city`, form a hierarchy (12.7.4.2). Every
//! widget gets an appearance stream, so that all viewers show the form alike.
//!
//! Existing forms are read and filled in with
//! [`Document::form`](crate::Document::form) and
//! [`Document::fill_form`](crate::Document::fill_form).

use crate::action::{Action, EcmaScript, FieldEvent, WidgetEvent};
use crate::appearance::{BorderStyle, DeviceColor, Mark};
use crate::button::{ButtonFace, CaptionPosition, IconFit, WidgetLook};
use crate::field_font::FieldFont;
use crate::fields::LockedFields;
use crate::geometry::Rect;
use crate::optional::OptionalContent;
use crate::rich_text::RichText;
use crate::structure::err;
use telchar_syntax::{Object, ObjectId, Result, encode_text_string};

/// Flags of fields (Tables 227, 229, 231 and 233).
pub(crate) mod flags {
    pub(crate) const READ_ONLY: i64 = 1;
    pub(crate) const REQUIRED: i64 = 1 << 1;
    pub(crate) const NO_EXPORT: i64 = 1 << 2;
    pub(crate) const MULTILINE: i64 = 1 << 12;
    pub(crate) const PASSWORD: i64 = 1 << 13;
    pub(crate) const NO_TOGGLE_TO_OFF: i64 = 1 << 14;
    pub(crate) const RADIO: i64 = 1 << 15;
    pub(crate) const PUSH_BUTTON: i64 = 1 << 16;
    pub(crate) const COMBO: i64 = 1 << 17;
    pub(crate) const EDIT: i64 = 1 << 18;
    pub(crate) const SORT: i64 = 1 << 19;
    pub(crate) const FILE_SELECT: i64 = 1 << 20;
    pub(crate) const MULTI_SELECT: i64 = 1 << 21;
    pub(crate) const NO_SPELL_CHECK: i64 = 1 << 22;
    pub(crate) const NO_SCROLL: i64 = 1 << 23;
    pub(crate) const COMB: i64 = 1 << 24;
    pub(crate) const RICH_TEXT: i64 = 1 << 25;
    pub(crate) const UNISON: i64 = 1 << 25;
    pub(crate) const COMMIT: i64 = 1 << 26;
}

/// A selection of form fields by name: all, some, or all except some. A name
/// stands for its descendants as well.
pub type FieldSelection = LockedFields;

/// A field of the document being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FieldId(pub(crate) usize);

/// How the text of a field is aligned (`Q`, Table 228).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Alignment {
    /// To the left.
    #[default]
    Left = 0,
    /// In the middle.
    Center = 1,
    /// To the right.
    Right = 2,
}

/// How the text of a field looks (12.7.4.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// The font.
    pub font: FieldFont,
    /// The font size; 0 lets it depend on the size of the field and, where
    /// necessary, on the length of the text.
    pub size: f64,
    /// The colour.
    pub color: DeviceColor,
    /// The alignment.
    pub alignment: Alignment,
}

impl TextStyle {
    /// Black text, aligned to the left.
    #[must_use]
    pub fn new(font: FieldFont, size: f64) -> Self {
        Self { font, size, color: DeviceColor::BLACK, alignment: Alignment::Left }
    }
}

/// A text field (12.7.5.3).
#[derive(Debug, Clone, PartialEq)]
pub struct TextField {
    /// How the text looks.
    pub style: TextStyle,
    /// `V`: the text.
    pub value: String,
    /// `DV`: the text after the form is reset.
    pub default: String,
    /// `MaxLen`: the greatest number of characters.
    pub max_length: Option<usize>,
    /// Whether the text can have several lines.
    pub multiline: bool,
    /// Whether viewers hide what is typed. Such fields cannot have a value,
    /// because passwords shall not be stored in a file.
    pub password: bool,
    /// Whether the text is the path of a file to be submitted.
    pub file_select: bool,
    /// Whether spelling is not checked.
    pub no_spell_check: bool,
    /// Whether no more text can be entered than fits into the field.
    pub no_scroll: bool,
    /// Whether each character has a cell of its own. Requires `max_length`.
    pub comb: bool,
    /// Text with formats (`RV`) instead of `value`, which makes this a rich
    /// text field. Formats name fonts that were added with
    /// [`DocumentBuilder::add_field_font`](crate::DocumentBuilder::add_field_font).
    /// Bold and italic text without a font for it gets a thicker or slanted
    /// variant of another one.
    ///
    /// When a user edits the field, the viewer needs the font, too. Adobe
    /// Acrobat drops bold and italic if it does not know the family with
    /// these styles, for example because it is not installed. Text in
    /// Helvetica keeps them.
    pub rich: Option<RichText>,
}

impl TextField {
    /// An empty field for a single line of text.
    #[must_use]
    pub fn new(style: TextStyle) -> Self {
        Self {
            style,
            value: String::new(),
            default: String::new(),
            max_length: None,
            multiline: false,
            password: false,
            file_select: false,
            no_spell_check: false,
            no_scroll: false,
            comb: false,
            rich: None,
        }
    }
}

/// Checks the text of a text field against its limits.
pub(crate) fn check_text(text: &str, flags: i64, max_length: Option<usize>) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    if flags & flags::PASSWORD != 0 {
        return Err(err("passwords shall not be stored in a file (Table 231)"));
    }
    if max_length.is_some_and(|max| text.chars().count() > max) {
        return Err(err("the text is longer than MaxLen permits (Table 232)"));
    }
    if flags & flags::MULTILINE == 0 && text.contains(['\r', '\n']) {
        return Err(err("the field is restricted to a single line (Table 231)"));
    }
    Ok(())
}

/// A check box (12.7.5.2.3). All its widgets are on or off together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckBox {
    /// Whether the box is checked.
    pub checked: bool,
    /// Whether it is checked after the form is reset.
    pub default: bool,
    /// The value that a checked box exports.
    pub export: String,
}

impl Default for CheckBox {
    fn default() -> Self {
        Self { checked: false, default: false, export: "Yes".into() }
    }
}

/// Radio buttons (12.7.5.2.4): each widget stands for one option, see
/// [`Widget::with_option`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RadioButtons {
    /// The selected option.
    pub value: Option<String>,
    /// The option selected after the form is reset.
    pub default: Option<String>,
    /// Whether one button is always on. Requires `value`.
    pub always_one: bool,
    /// Whether buttons of the same option are switched together.
    pub in_unison: bool,
}

/// An option of a choice field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceOption {
    /// The text that is shown.
    pub text: String,
    /// The value that is exported instead of the text.
    pub export: Option<String>,
}

impl ChoiceOption {
    /// An option that exports its text.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), export: None }
    }

    /// An option that exports something else.
    #[must_use]
    pub fn exporting(text: impl Into<String>, export: impl Into<String>) -> Self {
        Self { text: text.into(), export: Some(export.into()) }
    }

    pub(crate) fn to_object(&self) -> Object {
        let text = encode_text_string(&self.text).into();
        match &self.export {
            None => text,
            Some(export) => Object::Array(vec![encode_text_string(export).into(), text]),
        }
    }
}

/// How a choice field is operated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceKind {
    /// A list, of which several options are visible.
    ListBox {
        /// Whether several options can be selected.
        multi_select: bool,
        /// `TI`: the first visible option.
        top: usize,
    },
    /// A list that drops down.
    ComboBox {
        /// Whether other text can be typed as well.
        editable: bool,
    },
}

/// A list box or combo box (12.7.5.4).
#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceField {
    /// How the text looks.
    pub style: TextStyle,
    /// List box or combo box.
    pub kind: ChoiceKind,
    /// The options.
    pub options: Vec<ChoiceOption>,
    /// The texts of the selected options, or the typed text.
    pub selected: Vec<String>,
    /// The same after the form is reset.
    pub default: Vec<String>,
    /// Sorts the options by their texts. Viewers keep the order of the file,
    /// so this happens when the field is added.
    pub sort: bool,
    /// Whether a selection takes effect at once, not when leaving the field.
    pub commit_at_once: bool,
}

impl ChoiceField {
    /// A list that drops down, with nothing selected.
    #[must_use]
    pub fn combo_box(style: TextStyle, options: Vec<ChoiceOption>) -> Self {
        Self {
            style,
            kind: ChoiceKind::ComboBox { editable: false },
            options,
            selected: Vec::new(),
            default: Vec::new(),
            sort: false,
            commit_at_once: false,
        }
    }

    /// A list for one selected option, with nothing selected.
    #[must_use]
    pub fn list_box(style: TextStyle, options: Vec<ChoiceOption>) -> Self {
        Self { kind: ChoiceKind::ListBox { multi_select: false, top: 0 }, ..Self::combo_box(style, options) }
    }
}

/// `V` and `I` of a choice field for the texts of the selected options.
pub(crate) fn choice_value(selected: &[String], options: &[ChoiceOption], flags: i64) -> Result<(Object, Object)> {
    let editable = flags & flags::COMBO != 0 && flags & flags::EDIT != 0;
    if selected.len() > 1 && flags & flags::MULTI_SELECT == 0 {
        return Err(err("the choice field does not permit several selected options (Table 233)"));
    }
    let mut indices = Vec::with_capacity(selected.len());
    for (i, text) in selected.iter().enumerate() {
        if selected[..i].contains(text) {
            return Err(err(format!("the option {text:?} is selected twice")));
        }
        match options.iter().position(|o| o.text == *text) {
            Some(index) => indices.push(index),
            None if editable => {}
            None => return Err(err(format!("the choice field has no option {text:?} (12.7.5.4)"))),
        }
    }
    indices.sort_unstable();
    let text = |t: &String| Object::from(encode_text_string(t));
    let value = match selected {
        [] => Object::Null,
        [one] => text(one),
        _ => Object::Array(indices.iter().map(|&i| text(&options[i].text)).collect()),
    };
    if indices.is_empty() {
        return Ok((value, Object::Null));
    }
    Ok((value, Object::Array(indices.into_iter().map(Object::from).collect())))
}

/// The format of submitted data (Table 240).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SubmitFormat {
    /// Forms data format (12.7.8).
    #[default]
    Fdf,
    /// Like an HTML form, with a POST request.
    Html,
    /// Like an HTML form, with a GET request. Acrobat Reader sends the request
    /// without the values of the fields.
    HtmlGet,
    /// The XML form of FDF.
    Xfdf,
    /// The whole document.
    Pdf,
}

/// The encoding of submitted data (`CharSet`, Table 239).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitCharset {
    /// UTF-8.
    Utf8,
    /// UTF-16.
    Utf16,
    /// Shift JIS, for Japanese.
    ShiftJis,
    /// Big Five, for traditional Chinese.
    BigFive,
    /// GBK, for simplified Chinese.
    Gbk,
    /// Unified Hangul Code, for Korean.
    Uhc,
}

impl SubmitCharset {
    fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16 => "utf-16",
            Self::ShiftJis => "Shift-JIS",
            Self::BigFive => "BigFive",
            Self::Gbk => "GBK",
            Self::Uhc => "UHC",
        }
    }
}

/// What else is submitted, and how (Table 240).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SubmitOptions {
    /// Whether names of fields without value are sent as well.
    pub include_empty: bool,
    /// Whether the position of the mouse in the button is sent. For HTML.
    pub coordinates: bool,
    /// Whether dates get the standard format of 7.9.4.
    pub canonical_dates: bool,
    /// Whether the markup annotations are sent. For FDF.
    pub annotations: bool,
    /// Whether these are only the annotations of the user. Requires
    /// `annotations`.
    pub own_annotations_only: bool,
    /// Whether all incremental updates of the document are sent, and thus
    /// its signatures. For FDF.
    pub updates: bool,
    /// Whether the name of the document is left out (`ExclFKey`). For FDF.
    pub without_source: bool,
    /// Whether the document itself is sent within the data. For FDF.
    pub embed_document: bool,
    /// The encoding (PDF 2.0).
    pub charset: Option<SubmitCharset>,
}

impl SubmitOptions {
    /// The flags of Table 240 that belong to FDF only.
    pub(crate) const FDF_ONLY: i64 = (1 << 6) | (1 << 7) | (1 << 10) | (1 << 11) | (1 << 13);

    /// The flags and the encoding, without the selection of the fields.
    pub(crate) fn write(&self, format: SubmitFormat, is_pdf_2: bool) -> Result<(i64, Option<&'static str>)> {
        let mut flags = match format {
            SubmitFormat::Fdf => 0,
            SubmitFormat::Html => 1 << 2,
            SubmitFormat::HtmlGet => (1 << 2) | (1 << 3),
            SubmitFormat::Xfdf => 1 << 5,
            SubmitFormat::Pdf => 1 << 8,
        };
        for (set, bit) in [
            (self.include_empty, 1),
            (self.coordinates, 4),
            (self.updates, 6),
            (self.annotations, 7),
            (self.canonical_dates, 9),
            (self.own_annotations_only, 10),
            (self.without_source, 11),
            (self.embed_document, 13),
        ] {
            flags |= i64::from(set) << bit;
        }
        if self.coordinates && !matches!(format, SubmitFormat::Html | SubmitFormat::HtmlGet) {
            return Err(err("coordinates can only be submitted like an HTML form (Table 240)"));
        }
        if flags & Self::FDF_ONLY != 0 && format != SubmitFormat::Fdf {
            return Err(err("annotations, updates and the document can only be submitted as FDF (Table 240)"));
        }
        if self.own_annotations_only && !self.annotations {
            return Err(err("a submission with the annotations of the user shall include annotations (Table 240)"));
        }
        if self.without_source && self.embed_document {
            return Err(err("a submission cannot embed the document and leave it out (Table 240)"));
        }
        if self.charset.is_some() && !is_pdf_2 {
            return Err(err("the encoding of submitted data requires PDF 2.0 (Table 239)"));
        }
        Ok((flags, self.charset.map(SubmitCharset::name)))
    }
}

/// A push-button (12.7.5.2.2).
#[derive(Debug, Clone, PartialEq)]
pub struct PushButton {
    /// How the caption looks. It is always centred.
    pub style: TextStyle,
    /// The caption (`CA`, Table 192).
    pub caption: String,
    /// What the button does.
    pub action: Option<Action>,
    /// The icon (`I`), a form XObject.
    pub icon: Option<ObjectId>,
    /// What it shows while the cursor is over it (`RC`, `RI`).
    pub rollover: ButtonFace,
    /// What it shows while it is pressed (`AC`, `IX`).
    pub down: ButtonFace,
    /// Where the caption is (`TP`).
    pub position: CaptionPosition,
    /// How the icons fill their space (`IF`).
    pub fit: IconFit,
}

/// The type of a field with its value.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum FieldKind {
    /// Text.
    Text(TextField),
    /// A check box.
    CheckBox(CheckBox),
    /// A set of radio buttons.
    Radio(RadioButtons),
    /// A list box or combo box.
    Choice(ChoiceField),
    /// A push-button.
    Button(PushButton),
}

/// A form field (Table 226).
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The fully qualified name.
    pub name: String,
    /// The type and value.
    pub kind: FieldKind,
    /// `TU`: the name that viewers show, also read out by assistive
    /// technology.
    pub description: Option<String>,
    /// `TM`: the name that is used for exported data.
    pub export_name: Option<String>,
    /// Whether users cannot change the value.
    pub read_only: bool,
    /// Whether the field shall have a value when it is submitted.
    pub required: bool,
    /// Whether the field is never submitted.
    pub no_export: bool,
    /// ECMAScript programs that run at events (Table 199). Not for buttons,
    /// check boxes and radio buttons.
    pub scripts: Vec<(FieldEvent, EcmaScript)>,
}

impl Field {
    /// A field without special properties.
    #[must_use]
    pub fn new(name: impl Into<String>, kind: FieldKind) -> Self {
        Self {
            name: name.into(),
            kind,
            description: None,
            export_name: None,
            read_only: false,
            required: false,
            no_export: false,
            scripts: Vec::new(),
        }
    }

    /// A text field.
    #[must_use]
    pub fn text(name: impl Into<String>, text: TextField) -> Self {
        Self::new(name, FieldKind::Text(text))
    }

    /// A check box. Resetting the form restores the given state.
    #[must_use]
    pub fn check_box(name: impl Into<String>, checked: bool) -> Self {
        Self::new(name, FieldKind::CheckBox(CheckBox { checked, default: checked, ..CheckBox::default() }))
    }

    /// Radio buttons. Resetting the form restores the given value.
    #[must_use]
    pub fn radio(name: impl Into<String>, value: Option<&str>) -> Self {
        let value = value.map(str::to_owned);
        Self::new(name, FieldKind::Radio(RadioButtons { default: value.clone(), value, ..RadioButtons::default() }))
    }

    /// A list box or combo box.
    #[must_use]
    pub fn choice(name: impl Into<String>, choice: ChoiceField) -> Self {
        Self::new(name, FieldKind::Choice(choice))
    }

    /// A push-button.
    #[must_use]
    pub fn button(name: impl Into<String>, style: TextStyle, caption: &str, action: Option<Action>) -> Self {
        Self::new(name, FieldKind::Button(PushButton::new(style, caption, action)))
    }

    /// Sets the ECMAScript program that runs at an event.
    #[must_use]
    pub fn with_script(mut self, event: FieldEvent, script: impl Into<EcmaScript>) -> Self {
        self.scripts.push((event, script.into()));
        self
    }

    /// Sets the name that viewers show.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// The visual effect while a widget or link is pressed (Tables 176 and 191).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Highlight {
    /// None.
    None,
    /// Inverts the colours.
    Invert,
    /// Inverts the border.
    Outline,
    /// Looks pushed into the page.
    Push,
}

impl Highlight {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::None => "N",
            Self::Invert => "I",
            Self::Outline => "O",
            Self::Push => "P",
        }
    }
}

/// The place where a field is shown (12.5.6.19).
#[derive(Debug, Clone, PartialEq)]
pub struct Widget {
    /// The rectangle on the page.
    pub rect: Rect,
    /// `Contents`: a description for assistive technology, needed if no
    /// label in the structure describes the widget.
    pub contents: Option<String>,
    /// The option of a radio button.
    pub option: Option<String>,
    /// The mark of a check box or radio button; by default a tick or circle.
    pub mark: Option<Mark>,
    /// The colour of the mark.
    pub mark_color: DeviceColor,
    /// The colour of the background.
    pub background: Option<DeviceColor>,
    /// The colour of the border.
    pub border: Option<DeviceColor>,
    /// The width of the border.
    pub border_width: f64,
    /// The style of the border.
    pub border_style: BorderStyle,
    /// `R`: the angle by which the content is rotated counterclockwise, a
    /// multiple of 90. Useful on rotated pages.
    pub rotation: i64,
    /// The effect while the widget is pressed. By default, push-buttons look
    /// pushed and other widgets are inverted.
    pub highlight: Option<Highlight>,
    /// Whether the widget is printed.
    pub print: bool,
    /// Whether the widget is neither shown nor printed.
    pub hidden: bool,
    /// `OC`: when the widget is visible (8.11.3.3).
    pub visibility: Option<OptionalContent>,
    /// What happens at events (Table 197).
    pub events: Vec<(WidgetEvent, Action)>,
    /// The colours while the cursor is over the widget. Not for fields with
    /// text, whose other appearances would show an old value.
    pub rollover: Option<WidgetLook>,
    /// The colours while the widget is pressed.
    pub down: Option<WidgetLook>,
}

impl Widget {
    /// A widget with a thin black border.
    #[must_use]
    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            contents: None,
            option: None,
            mark: None,
            mark_color: DeviceColor::BLACK,
            background: None,
            border: Some(DeviceColor::BLACK),
            border_width: 1.0,
            border_style: BorderStyle::Solid,
            rotation: 0,
            highlight: None,
            print: true,
            hidden: false,
            visibility: None,
            events: Vec::new(),
            rollover: None,
            down: None,
        }
    }

    /// Sets the colours while the cursor is over the widget.
    #[must_use]
    pub fn with_rollover(mut self, look: WidgetLook) -> Self {
        self.rollover = Some(look);
        self
    }

    /// Sets the colours while the widget is pressed.
    #[must_use]
    pub fn with_down(mut self, look: WidgetLook) -> Self {
        self.down = Some(look);
        self
    }

    /// Sets what happens at an event.
    #[must_use]
    pub fn on(mut self, event: WidgetEvent, action: Action) -> Self {
        self.events.push((event, action));
        self
    }

    /// The button for this option of a radio button field.
    #[must_use]
    pub fn with_option(mut self, option: impl Into<String>) -> Self {
        self.option = Some(option.into());
        self
    }

    /// Sets the description.
    #[must_use]
    pub fn with_contents(mut self, contents: impl Into<String>) -> Self {
        self.contents = Some(contents.into());
        self
    }

    /// Sets the background colour.
    #[must_use]
    pub fn with_background(mut self, color: DeviceColor) -> Self {
        self.background = Some(color);
        self
    }

    /// Sets the border; `None` removes it.
    #[must_use]
    pub fn with_border(mut self, color: Option<DeviceColor>, width: f64, style: BorderStyle) -> Self {
        (self.border, self.border_width, self.border_style) = (color, width, style);
        self
    }

    /// Sets the mark of a check box or radio button.
    #[must_use]
    pub fn with_mark(mut self, mark: Mark, color: DeviceColor) -> Self {
        (self.mark, self.mark_color) = (Some(mark), color);
        self
    }
}
