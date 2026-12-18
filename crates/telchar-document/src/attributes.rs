//! Structure attributes (ISO 32000-2 14.7.6, 14.8.5): the standard owners,
//! the `FENote` owner of WTPDF, user properties, attributes of namespaces and
//! other owners.

use crate::geometry::{Rect, number};
use crate::marked::{ArtifactSubtype, ArtifactType};
use crate::standard::StandardType;
use crate::structure::{ElementId, NamespaceId, err};
use std::collections::BTreeMap;
use telchar_syntax::{Dictionary, Name, Object, ObjectId, PdfString, Result, encode_text_string};

macro_rules! name_enum {
    ($(#[$doc:meta])* $name:ident { $($variant:ident),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[allow(missing_docs)]
        pub enum $name {
            $($variant,)*
        }

        impl $name {
            fn object(self) -> Object {
                Object::name(match self {
                    $(Self::$variant => stringify!($variant),)*
                })
            }
        }
    };
}

name_enum! {
    /// `ListNumbering` values (Table 382).
    ListNumbering {
        None, Unordered, Description, Disc, Circle, Square, Ordered, Decimal, UpperRoman, LowerRoman, UpperAlpha,
        LowerAlpha,
    }
}
name_enum! {
    /// `Scope` values of header cells (Table 384).
    Scope { Row, Column, Both }
}
name_enum! {
    /// `Placement` values (Table 378).
    Placement { Block, Inline, Before, Start, End }
}
name_enum! {
    /// `TextAlign` values (Table 379).
    TextAlign { Start, Center, End, Justify }
}
name_enum! {
    /// `NoteType` values of the `FENote` owner (WTPDF 8.2.5.14.2).
    NoteType { Footnote, Endnote, None }
}
name_enum! {
    /// `WritingMode` values (Table 378): the direction of lines of text, and
    /// the direction in which the lines follow each other.
    WritingMode { LrTb, RlTb, TbRl, TbLr, LrBt, RlBt, BtRl, BtLr }
}
name_enum! {
    /// `BorderStyle` and `TBorderStyle` values (Table 378).
    EdgeStyle { None, Hidden, Dotted, Dashed, Solid, Double, Groove, Ridge, Inset, Outset }
}
name_enum! {
    /// `BlockAlign` values (Table 379).
    BlockAlign { Before, Middle, After, Justify }
}
name_enum! {
    /// `InlineAlign` values (Table 379).
    InlineAlign { Start, Center, End }
}
name_enum! {
    /// `TextPosition` values (Table 380): superscript, subscript or neither.
    TextPosition { Sup, Sub, Normal }
}
name_enum! {
    /// `TextDecorationType` values (Table 380).
    TextDecoration { None, Underline, Overline, LineThrough }
}
name_enum! {
    /// `RubyAlign` values (Table 380).
    RubyAlign { Start, Center, End, Justify, Distribute }
}
name_enum! {
    /// `RubyPosition` values (Table 380).
    RubyPosition { Before, After, Warichu, Inline }
}

/// A colour in DeviceRGB, as layout attributes have it.
pub type LayoutColor = [f64; 3];

/// A value for the edges of a rectangle (Table 378).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Edges<T> {
    /// The same value for all edges.
    All(T),
    /// Values for the before, after, start and end edges. Edges without
    /// value are permitted for borders, not for paddings.
    Each([Option<T>; 4]),
}

impl<T: Copy> Edges<T> {
    /// Values for the before, after, start and end edges.
    #[must_use]
    pub fn each(before: T, after: T, start: T, end: T) -> Self {
        Self::Each([Some(before), Some(after), Some(start), Some(end)])
    }

    fn to_object(self, value: impl Fn(T) -> Object) -> Object {
        match self {
            Self::All(v) => value(v),
            Self::Each(all) => Object::Array(all.into_iter().map(|v| v.map_or(Object::Null, &value)).collect()),
        }
    }
}

/// `Width` or `Height` (Table 379).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Extent {
    /// A size in default user space units.
    Size(f64),
    /// `Auto`: determined by the content.
    Auto,
}

impl From<f64> for Extent {
    fn from(size: f64) -> Self {
        Self::Size(size)
    }
}

/// `LineHeight` (Table 380).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    /// A height in default user space units.
    Height(f64),
    /// `Normal`: suits the font size.
    Normal,
    /// `Auto`: like `Normal`, but does not take line shifts into account.
    Auto,
}

/// `GlyphOrientationVertical` (Table 380).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphOrientation {
    /// Clockwise rotation: a multiple of 90 from -180 to 360.
    Degrees(i32),
    /// `Auto`: depends on the character.
    Auto,
}

/// `Layout` attributes (Tables 378 to 381). Lengths are in default user
/// space units.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    /// `Placement`.
    pub placement: Option<Placement>,
    /// `WritingMode`.
    pub writing_mode: Option<WritingMode>,
    /// `BackgroundColor`.
    pub background_color: Option<LayoutColor>,
    /// `BorderColor`.
    pub border_color: Option<Edges<LayoutColor>>,
    /// `BorderStyle`.
    pub border_style: Option<Edges<EdgeStyle>>,
    /// `BorderThickness`.
    pub border_thickness: Option<Edges<f64>>,
    /// `Padding`: from the border to the content; negative outwards.
    pub padding: Option<Edges<f64>>,
    /// `SpaceBefore`.
    pub space_before: Option<f64>,
    /// `SpaceAfter`.
    pub space_after: Option<f64>,
    /// `StartIndent`.
    pub start_indent: Option<f64>,
    /// `EndIndent`.
    pub end_indent: Option<f64>,
    /// `TextIndent`: additional indent of the first line.
    pub text_indent: Option<f64>,
    /// `BBox`: Figure, Form, Formula, Artifact and Table elements.
    pub bbox: Option<Rect>,
    /// `Width`: Figure, Form, Formula, Table and table cells.
    pub width: Option<Extent>,
    /// `Height`: as for `Width`.
    pub height: Option<Extent>,
    /// `BlockAlign`: of the content of table cells.
    pub block_align: Option<BlockAlign>,
    /// `InlineAlign`: of the content of table cells.
    pub inline_align: Option<InlineAlign>,
    /// `TBorderStyle`: border style of table cells.
    pub cell_border_style: Option<Edges<EdgeStyle>>,
    /// `TPadding`: padding of table cells, in whole units.
    pub cell_padding: Option<Edges<i32>>,
    /// `BaselineShift`.
    pub baseline_shift: Option<f64>,
    /// `LineHeight`.
    pub line_height: Option<LineHeight>,
    /// `TextPosition` (PDF 2.0).
    pub text_position: Option<TextPosition>,
    /// `TextDecorationType`.
    pub decoration: Option<TextDecoration>,
    /// `TextDecorationColor`.
    pub decoration_color: Option<LayoutColor>,
    /// `TextDecorationThickness`.
    pub decoration_thickness: Option<f64>,
    /// `GlyphOrientationVertical`.
    pub glyph_orientation: Option<GlyphOrientation>,
    /// `RubyAlign`.
    pub ruby_align: Option<RubyAlign>,
    /// `RubyPosition`.
    pub ruby_position: Option<RubyPosition>,
    /// `ColumnCount`: grouping elements.
    pub column_count: Option<u32>,
    /// `ColumnGap`: one value for all gaps, or one for each.
    pub column_gap: Vec<f64>,
    /// `ColumnWidths`: one value for all columns, or one for each.
    pub column_widths: Vec<f64>,
    /// `TextAlign`.
    pub text_align: Option<TextAlign>,
    /// `Color`: text colour in DeviceRGB.
    pub color: Option<LayoutColor>,
}

impl Layout {
    fn write(&self, d: &mut Dictionary) {
        let color = |c: LayoutColor| Object::Array(c.iter().map(|&v| number(v)).collect());
        let numbers = |v: &[f64]| match v {
            [] => None,
            [one] => Some(number(*one)),
            several => Some(Object::Array(several.iter().map(|&v| number(v)).collect())),
        };
        let extent = |e: Extent| match e {
            Extent::Size(v) => number(v),
            Extent::Auto => Object::name("Auto"),
        };
        let line_height = |h: LineHeight| match h {
            LineHeight::Height(v) => number(v),
            LineHeight::Normal => Object::name("Normal"),
            LineHeight::Auto => Object::name("Auto"),
        };
        let orientation = |o: GlyphOrientation| match o {
            GlyphOrientation::Degrees(v) => Object::Integer(v.into()),
            GlyphOrientation::Auto => Object::name("Auto"),
        };
        let entries = [
            ("Placement", self.placement.map(Placement::object)),
            ("WritingMode", self.writing_mode.map(WritingMode::object)),
            ("BackgroundColor", self.background_color.map(color)),
            ("BorderColor", self.border_color.map(|e| e.to_object(color))),
            ("BorderStyle", self.border_style.map(|e| e.to_object(EdgeStyle::object))),
            ("BorderThickness", self.border_thickness.map(|e| e.to_object(number))),
            ("Padding", self.padding.map(|e| e.to_object(number))),
            ("Color", self.color.map(color)),
            ("SpaceBefore", self.space_before.map(number)),
            ("SpaceAfter", self.space_after.map(number)),
            ("StartIndent", self.start_indent.map(number)),
            ("EndIndent", self.end_indent.map(number)),
            ("TextIndent", self.text_indent.map(number)),
            ("TextAlign", self.text_align.map(TextAlign::object)),
            ("BBox", self.bbox.map(|b| b.to_object())),
            ("Width", self.width.map(extent)),
            ("Height", self.height.map(extent)),
            ("BlockAlign", self.block_align.map(BlockAlign::object)),
            ("InlineAlign", self.inline_align.map(InlineAlign::object)),
            ("TBorderStyle", self.cell_border_style.map(|e| e.to_object(EdgeStyle::object))),
            ("TPadding", self.cell_padding.map(|e| e.to_object(|v| Object::Integer(v.into())))),
            ("BaselineShift", self.baseline_shift.map(number)),
            ("LineHeight", self.line_height.map(line_height)),
            ("TextPosition", self.text_position.map(TextPosition::object)),
            ("TextDecorationType", self.decoration.map(TextDecoration::object)),
            ("TextDecorationColor", self.decoration_color.map(color)),
            ("TextDecorationThickness", self.decoration_thickness.map(number)),
            ("GlyphOrientationVertical", self.glyph_orientation.map(orientation)),
            ("RubyAlign", self.ruby_align.map(RubyAlign::object)),
            ("RubyPosition", self.ruby_position.map(RubyPosition::object)),
            ("ColumnCount", self.column_count.map(Object::from)),
            ("ColumnGap", numbers(&self.column_gap)),
            ("ColumnWidths", numbers(&self.column_widths)),
        ];
        for (key, value) in entries {
            if let Some(value) = value {
                d.set(key, value);
            }
        }
    }
}

/// A user property (Table 362): information about an element that only the
/// producing program or its users know, such as the part number of a screw.
#[derive(Debug, Clone, PartialEq)]
pub struct UserProperty {
    /// `N`: the name.
    pub name: String,
    /// `V`: the value.
    pub value: Object,
    /// `F`: the value as it should be shown, for example with a unit.
    pub formatted: Option<String>,
    /// `H`: whether programs should not show the property.
    pub hidden: bool,
}

impl UserProperty {
    /// A property that is shown as it is.
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<Object>) -> Self {
        Self { name: name.into(), value: value.into(), formatted: None, hidden: false }
    }

    /// Sets the text to show.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.formatted = Some(text.into());
        self
    }

    fn to_dictionary(&self) -> Dictionary {
        let mut d = Dictionary::new().with("N", encode_text_string(&self.name)).with("V", self.value.clone());
        if let Some(text) = &self.formatted {
            d.set("F", encode_text_string(text));
        }
        if self.hidden {
            d.set("H", true);
        }
        d
    }
}

/// `Table` attributes (Table 384).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableAttributes {
    /// `RowSpan` (header and data cells).
    pub row_span: Option<u32>,
    /// `ColSpan` (header and data cells).
    pub col_span: Option<u32>,
    /// `Headers`: the header cells of this cell, row headers before column
    /// headers, each most specific first. Identifiers are assigned as needed.
    pub headers: Vec<ElementId>,
    /// `Scope` (header cells).
    pub scope: Option<Scope>,
    /// `Summary` (tables).
    pub summary: Option<String>,
    /// `Short` (header cells).
    pub short: Option<String>,
}

/// The type of a printed form field (Table 383).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintRole {
    /// `rb`: a radio button.
    RadioButton,
    /// `cb`: a check box.
    CheckBox,
    /// `pb`: a push-button.
    PushButton,
    /// `tv`: a field with text.
    Text,
    /// `lb`: a list box.
    ListBox,
}

/// The state of a printed radio button or check box (Table 383).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintState {
    /// On.
    On,
    /// Off.
    Off,
    /// Neither on nor off.
    Neutral,
}

/// An attribute object (14.7.6, 14.8.5).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Attributes {
    /// Owner `Layout`.
    Layout(Box<Layout>),
    /// Owner `List` (Table 382), for `L` elements.
    List {
        /// `ListNumbering`.
        numbering: Option<ListNumbering>,
        /// `ContinuedList` and `ContinuedFrom`: the list this one continues.
        continued_from: Option<ElementId>,
    },
    /// Owner `Table`.
    Table(TableAttributes),
    /// Owner `Artifact` (Table 385), for `Artifact` elements.
    Artifact {
        /// `Type`.
        kind: Option<ArtifactType>,
        /// `Subtype`.
        subtype: Option<ArtifactSubtype>,
        /// `BBox`.
        bbox: Option<Rect>,
    },
    /// Owner `FENote`, for `FENote` elements.
    Note(NoteType),
    /// Owner `PrintField` (Table 383), for `Form` elements that show a field
    /// of a form that is not interactive (12.7.9).
    PrintField {
        /// `Role`.
        role: PrintRole,
        /// `Checked`: the state of a radio button or check box.
        checked: Option<PrintState>,
        /// `Desc`: the name of the field.
        description: Option<String>,
    },
    /// Owner `UserProperties` (14.7.6.4).
    UserProperties(Vec<UserProperty>),
    /// Owner `NSO`: attributes that a namespace defines, for example those
    /// of MathML (Table 360).
    Namespace {
        /// The namespace that owns the attributes.
        namespace: NamespaceId,
        /// The attributes; `O` and `NS` are reserved.
        entries: Dictionary,
    },
    /// Any other owner, for example `ARIA-1.1` (Table 376).
    Custom {
        /// The owner name.
        owner: String,
        /// The attributes; `O` and `NS` are reserved.
        entries: Dictionary,
    },
}

impl From<Layout> for Attributes {
    fn from(layout: Layout) -> Self {
        Self::Layout(Box::new(layout))
    }
}

impl Attributes {
    /// A list numbering attribute.
    #[must_use]
    pub fn list(numbering: ListNumbering) -> Self {
        Self::List { numbering: Some(numbering), continued_from: None }
    }

    /// A header cell scope attribute.
    #[must_use]
    pub fn scope(scope: Scope) -> Self {
        Self::Table(TableAttributes { scope: Some(scope), ..TableAttributes::default() })
    }

    /// A bounding box attribute.
    #[must_use]
    pub fn bbox(bbox: Rect) -> Self {
        Layout { bbox: Some(bbox), ..Layout::default() }.into()
    }

    /// The namespace that owns the attributes.
    pub(crate) fn namespace(&self) -> Option<NamespaceId> {
        if let Self::Namespace { namespace, .. } = self { Some(*namespace) } else { None }
    }

    /// Elements referred to by identifier.
    pub(crate) fn referenced_elements(&self) -> Vec<ElementId> {
        match self {
            Self::Table(t) => t.headers.clone(),
            Self::List { continued_from: Some(l), .. } => vec![*l],
            _ => Vec::new(),
        }
    }

    /// Checks that the attributes apply to an element of type `t` (14.8.5).
    pub(crate) fn check(
        &self,
        t: Option<StandardType>,
        standard: &dyn Fn(ElementId) -> Result<Option<StandardType>>,
    ) -> Result<()> {
        use StandardType as T;
        let name = t.map_or_else(|| "this element".into(), StandardType::name);
        let require = |ok: bool, what: &str| {
            if ok { Ok(()) } else { Err(err(format!("{what} does not apply to {name} (14.8.5)"))) }
        };
        match self {
            Self::Layout(l) => {
                let illustration = matches!(t, Some(T::Figure | T::Form | T::Formula));
                // Table 377.
                let boxed = illustration || matches!(t, Some(T::Artifact | T::Table));
                require(l.bbox.is_none() || boxed, "the layout attribute BBox")?;
                let sized = illustration || matches!(t, Some(T::Table | T::Th | T::Td));
                require((l.width.is_none() && l.height.is_none()) || sized, "the layout attribute Width or Height")?;
                // 14.8.5.4.6.
                let given = |e: Option<Extent>| matches!(e, Some(Extent::Size(_)));
                if illustration && l.placement == Some(Placement::Block) && !given(l.height) {
                    return Err(err(format!("{name} with Placement Block shall have a Height (14.8.5.4.6)")));
                }
                if illustration && l.placement == Some(Placement::Inline) && !given(l.width) {
                    return Err(err(format!("{name} with Placement Inline shall have a Width (14.8.5.4.6)")));
                }
                let columns = l.column_count.is_some() || !l.column_gap.is_empty() || !l.column_widths.is_empty();
                require(!columns || t.is_some_and(is_grouping), "a layout attribute for columns")
            }
            Self::List { continued_from, .. } => {
                require(t == Some(T::L), "a List attribute")?;
                match continued_from {
                    Some(l) if standard(*l)? != Some(T::L) => {
                        Err(err("ContinuedFrom shall identify a list (Table 382)"))
                    }
                    _ => Ok(()),
                }
            }
            Self::Table(a) => {
                let cell = matches!(t, Some(T::Th | T::Td));
                let spans = a.row_span.is_some() || a.col_span.is_some();
                require(cell || (!spans && a.headers.is_empty()), "RowSpan, ColSpan or Headers")?;
                require(t == Some(T::Th) || (a.scope.is_none() && a.short.is_none()), "Scope or Short")?;
                require(t == Some(T::Table) || a.summary.is_none(), "Summary")?;
                if a.row_span == Some(0) || a.col_span == Some(0) {
                    return Err(err("RowSpan and ColSpan shall be at least 1 (Table 384)"));
                }
                for h in &a.headers {
                    if standard(*h)? != Some(T::Th) {
                        return Err(err("Headers shall identify TH elements (Table 384)"));
                    }
                }
                Ok(())
            }
            Self::Artifact { kind, .. } => {
                require(t == Some(T::Artifact), "an Artifact attribute")?;
                // Background exists in property lists only (Tables 363, 385).
                require(*kind != Some(ArtifactType::Background), "the artifact type Background")
            }
            Self::Note(_) => require(t == Some(T::FENote), "NoteType"),
            Self::PrintField { role, checked, .. } => {
                require(t == Some(T::Form), "a PrintField attribute")?;
                let button = matches!(role, PrintRole::RadioButton | PrintRole::CheckBox);
                if checked.is_some() && !button {
                    return Err(err("Checked describes radio buttons and check boxes only (Table 383)"));
                }
                Ok(())
            }
            Self::UserProperties(properties) => {
                if properties.is_empty() {
                    return Err(err("user properties shall not be empty (Table 361)"));
                }
                Ok(())
            }
            Self::Custom { owner, .. } if matches!(owner.as_str(), "NSO" | "UserProperties") => {
                Err(err(format!("the attribute owner {owner} has a variant of its own")))
            }
            Self::Custom { entries, .. } | Self::Namespace { entries, .. } => {
                require(!entries.contains_key("O") && !entries.contains_key("NS"), "a reserved entry (O or NS)")
            }
        }
    }

    /// The attribute object dictionary. `ids` holds the element identifiers,
    /// `namespace` returns the dictionary of a custom namespace.
    pub(crate) fn to_dictionary(
        &self,
        ids: &BTreeMap<usize, Vec<u8>>,
        namespace_object: &dyn Fn(NamespaceId) -> Result<ObjectId>,
    ) -> Result<Dictionary> {
        let id_string = |e: &ElementId| -> Result<Object> {
            let id = ids.get(&e.0).ok_or_else(|| err("referenced structure element has no identifier"))?;
            Ok(PdfString::literal(id.clone()).into())
        };
        let mut d = Dictionary::new();
        match self {
            Self::Layout(l) => {
                d.set("O", Object::name("Layout"));
                l.write(&mut d);
            }
            Self::List { numbering, continued_from } => {
                d.set("O", Object::name("List"));
                if let Some(n) = numbering {
                    d.set("ListNumbering", n.object());
                }
                if let Some(from) = continued_from {
                    d.set("ContinuedList", true);
                    d.set("ContinuedFrom", id_string(from)?);
                }
            }
            Self::Table(t) => {
                d.set("O", Object::name("Table"));
                for (key, v) in [("RowSpan", t.row_span), ("ColSpan", t.col_span)] {
                    if let Some(v) = v {
                        d.set(key, v);
                    }
                }
                if !t.headers.is_empty() {
                    d.set("Headers", Object::Array(t.headers.iter().map(id_string).collect::<Result<_>>()?));
                }
                if let Some(s) = t.scope {
                    d.set("Scope", s.object());
                }
                for (key, v) in [("Summary", &t.summary), ("Short", &t.short)] {
                    if let Some(v) = v {
                        d.set(key, encode_text_string(v));
                    }
                }
            }
            Self::Artifact { kind, subtype, bbox } => {
                d.set("O", Object::name("Artifact"));
                if let Some(k) = kind {
                    d.set("Type", Object::name(k.name()));
                }
                if let Some(s) = subtype {
                    d.set("Subtype", Object::name(s.name()));
                }
                if let Some(b) = bbox {
                    d.set("BBox", b.to_object());
                }
            }
            Self::Note(n) => {
                d.set("O", Object::name("FENote"));
                d.set("NoteType", n.object());
            }
            Self::PrintField { role, checked, description } => {
                d.set("O", Object::name("PrintField"));
                d.set(
                    "Role",
                    Object::name(match role {
                        PrintRole::RadioButton => "rb",
                        PrintRole::CheckBox => "cb",
                        PrintRole::PushButton => "pb",
                        PrintRole::Text => "tv",
                        PrintRole::ListBox => "lb",
                    }),
                );
                if let Some(state) = checked {
                    d.set(
                        "Checked",
                        Object::name(match state {
                            PrintState::On => "on",
                            PrintState::Off => "off",
                            PrintState::Neutral => "neutral",
                        }),
                    );
                }
                if let Some(text) = description {
                    d.set("Desc", encode_text_string(text));
                }
            }
            Self::UserProperties(properties) => {
                d.set("O", Object::name("UserProperties"));
                d.set("P", Object::Array(properties.iter().map(|p| p.to_dictionary().into()).collect()));
            }
            Self::Namespace { namespace, entries } => {
                d.set("O", Object::name("NSO"));
                d.set("NS", namespace_object(*namespace)?);
                for (k, v) in entries.iter() {
                    d.insert(k.clone(), v.clone());
                }
            }
            Self::Custom { owner, entries } => {
                d.set("O", Name::new(owner.clone().into_bytes())?);
                for (k, v) in entries.iter() {
                    d.insert(k.clone(), v.clone());
                }
            }
        }
        // Values that the types above do not exclude, such as colours out of
        // range, and those of `Custom`.
        match crate::attribute_rules::problems(&d).into_iter().next() {
            Some((clause, problem)) => Err(err(format!("{problem} ({clause})"))),
            None => Ok(d),
        }
    }
}

/// Elements whose content can be in columns (Table 377).
fn is_grouping(t: StandardType) -> bool {
    use StandardType as T;
    matches!(
        t,
        T::Document
            | T::DocumentFragment
            | T::Part
            | T::Art
            | T::Sect
            | T::Div
            | T::Aside
            | T::BlockQuote
            | T::NonStruct
            | T::Private
            | T::Toc
            | T::Index
            | T::Caption
            | T::Figure
            | T::Formula
            | T::Artifact
    )
}
