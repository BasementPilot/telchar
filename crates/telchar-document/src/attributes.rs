//! Structure attributes (ISO 32000-2 14.7.6, 14.8.5): the `Layout`, `List`,
//! `Table` and `Artifact` owners, the `FENote` owner of WTPDF, and custom
//! owners.

use crate::geometry::{Rect, number};
use crate::marked::{ArtifactSubtype, ArtifactType};
use crate::standard::StandardType;
use crate::structure::{ElementId, err};
use telchar_syntax::{Dictionary, Name, Object, PdfString, Result, encode_text_string};
use std::collections::BTreeMap;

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

/// Frequently used `Layout` attributes (Tables 378 to 380). Others can be
/// written with [`Attributes::Custom`] and owner `Layout`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    /// `Placement`.
    pub placement: Option<Placement>,
    /// `BBox`: Figure, Form, Formula, Artifact and Table elements.
    pub bbox: Option<Rect>,
    /// `Width`: Figure, Form, Formula, Table and table cells.
    pub width: Option<f64>,
    /// `Height`: as for `Width`.
    pub height: Option<f64>,
    /// `TextAlign`.
    pub text_align: Option<TextAlign>,
    /// `Color`: text colour in DeviceRGB.
    pub color: Option<[f64; 3]>,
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
pub enum Attributes {
    /// Owner `Layout`.
    Layout(Layout),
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
    /// Any other owner, for example `ARIA-1.1` (Table 376).
    Custom {
        /// The owner name.
        owner: String,
        /// The attributes; `O` and `NS` are reserved.
        entries: Dictionary,
    },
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
        Self::Layout(Layout { bbox: Some(bbox), ..Layout::default() })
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
                if illustration && l.placement == Some(Placement::Block) && l.height.is_none() {
                    return Err(err(format!("{name} with Placement Block shall have a Height (14.8.5.4.6)")));
                }
                if illustration && l.placement == Some(Placement::Inline) && l.width.is_none() {
                    return Err(err(format!("{name} with Placement Inline shall have a Width (14.8.5.4.6)")));
                }
                if l.color.is_some_and(|c| !c.iter().all(|v| (0.0..=1.0).contains(v))) {
                    return Err(err("Color components shall be 0.0 to 1.0 (Table 378)"));
                }
                Ok(())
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
            Self::Custom { entries, .. } => {
                require(!entries.contains_key("O") && !entries.contains_key("NS"), "a reserved entry (O or NS)")
            }
        }
    }

    /// The attribute object dictionary. `ids` holds the element identifiers.
    pub(crate) fn to_dictionary(&self, ids: &BTreeMap<usize, Vec<u8>>) -> Result<Dictionary> {
        let id_string = |e: &ElementId| -> Result<Object> {
            let id = ids.get(&e.0).ok_or_else(|| err("referenced structure element has no identifier"))?;
            Ok(PdfString::literal(id.clone()).into())
        };
        let mut d = Dictionary::new();
        match self {
            Self::Layout(l) => {
                d.set("O", Object::name("Layout"));
                if let Some(p) = l.placement {
                    d.set("Placement", p.object());
                }
                if let Some(b) = l.bbox {
                    d.set("BBox", b.to_object());
                }
                for (key, v) in [("Width", l.width), ("Height", l.height)] {
                    if let Some(v) = v {
                        d.set(key, number(v));
                    }
                }
                if let Some(t) = l.text_align {
                    d.set("TextAlign", t.object());
                }
                if let Some(c) = l.color {
                    d.set("Color", Object::Array(c.iter().map(|&v| number(v)).collect()));
                }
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
            Self::Custom { owner, entries } => {
                d.set("O", Name::new(owner.clone().into_bytes())?);
                for (k, v) in entries.iter() {
                    d.insert(k.clone(), v.clone());
                }
            }
        }
        Ok(d)
    }
}
