//! Optional content (8.11), which viewers call layers: writing groups,
//! membership dictionaries and configurations, and computing what is visible.
//!
//! ```
//! use telchar_document::{Document, DocumentBuilder, FillRule, Layer, PageBuilder, Rect};
//!
//! let mut doc = DocumentBuilder::new();
//! let grid = doc.add_layer(Layer::new("Grid").hidden()).unwrap();
//! let mut page = PageBuilder::new(Rect::a4());
//! page.begin_layer(grid).content().rect(0.0, 0.0, 10.0, 10.0).fill(FillRule::NonZero);
//! page.end_layer();
//! doc.add_page(page).unwrap();
//! let bytes = doc.finish().unwrap();
//!
//! let read = Document::open(&bytes).unwrap();
//! let layers = read.layers().unwrap().unwrap();
//! assert_eq!(layers.groups()[0].name, "Grid");
//! assert!(!layers.is_on(layers.groups()[0].id));
//! ```

use crate::builder::DocumentBuilder;
use crate::content::{Operation, parse_content};
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::Version;
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result, Stream, decode_text_string,
    encode_text_string, read_text_string,
};

/// The clause of optional content, for diagnostics.
const CLAUSE: &str = "8.11";

/// Upper bound for the nesting of visibility expressions and of `Order`.
const MAX_DEPTH: usize = 32;
/// Upper bound on the values of a usage dictionary, in which references can
/// lead to the same values again and again.
const MAX_VALUES: usize = 10_000;

/// A layer added with [`DocumentBuilder::add_layer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayerId(pub(crate) ObjectId);

impl LayerId {
    /// The optional content group dictionary.
    #[must_use]
    pub fn object(self) -> ObjectId {
        self.0
    }
}

/// What decides whether content is visible: a layer, or a combination of
/// layers created with [`DocumentBuilder::add_visibility`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OptionalContent(pub(crate) ObjectId);

impl From<LayerId> for OptionalContent {
    fn from(layer: LayerId) -> Self {
        Self(layer.0)
    }
}

/// A condition for the visibility of content (8.11.2.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Visibility {
    /// Visible if the layer is on.
    Layer(LayerId),
    /// Visible if the condition is false.
    Not(Box<Visibility>),
    /// Visible if all conditions are true.
    All(Vec<Visibility>),
    /// Visible if any condition is true.
    Any(Vec<Visibility>),
}

impl Visibility {
    /// Visible if the layer is off.
    #[must_use]
    pub fn unless(layer: LayerId) -> Self {
        Self::Not(Box::new(Self::Layer(layer)))
    }

    /// The equivalent policy of Table 97, if there is one: `P` and `OCGs`.
    fn policy(&self) -> Option<(&'static str, Vec<LayerId>)> {
        let on = |items: &[Self]| {
            let layer = |i: &Self| if let Self::Layer(l) = i { Some(*l) } else { None };
            items.iter().map(layer).collect::<Option<Vec<_>>>()
        };
        let off = |items: &[Self]| {
            let layer = |i: &Self| match i {
                Self::Not(inner) => match **inner {
                    Self::Layer(l) => Some(l),
                    _ => None,
                },
                _ => None,
            };
            items.iter().map(layer).collect::<Option<Vec<_>>>()
        };
        match self {
            Self::Layer(layer) => Some(("AnyOn", vec![*layer])),
            Self::Not(inner) => match &**inner {
                Self::Layer(layer) => Some(("AllOff", vec![*layer])),
                _ => None,
            },
            Self::All(items) => on(items).map(|l| ("AllOn", l)).or_else(|| off(items).map(|l| ("AllOff", l))),
            Self::Any(items) => on(items).map(|l| ("AnyOn", l)).or_else(|| off(items).map(|l| ("AnyOff", l))),
        }
    }

    fn expression(&self, depth: usize) -> Result<Object> {
        let depth = depth.checked_sub(1).ok_or_else(|| err("the visibility expression is nested too deeply"))?;
        let (operator, items) = match self {
            Self::Layer(layer) => return Ok(layer.0.into()),
            Self::Not(inner) => ("Not", std::slice::from_ref(&**inner)),
            Self::All(items) => ("And", items.as_slice()),
            Self::Any(items) => ("Or", items.as_slice()),
        };
        let mut out = vec![Object::name(operator)];
        for item in items {
            out.push(item.expression(depth)?);
        }
        Ok(Object::Array(out))
    }

    fn layers(&self, depth: usize, out: &mut Vec<LayerId>) -> Result<()> {
        let depth = depth.checked_sub(1).ok_or_else(|| err("the visibility expression is nested too deeply"))?;
        match self {
            Self::Layer(layer) => out.push(*layer),
            Self::Not(inner) => inner.layers(depth, out)?,
            Self::All(items) | Self::Any(items) => {
                if items.is_empty() {
                    return Err(err("a visibility expression needs at least one operand (8.11.2.2)"));
                }
                items.iter().try_for_each(|i| i.layers(depth, out))?;
            }
        }
        Ok(())
    }
}

/// The intended use of a layer (8.11.2.3). Viewers only use layers with the
/// intent `View`; the content of others is always visible for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    /// For viewers.
    View,
    /// The structure of the artwork, for design applications.
    Design,
    /// Another intent, which should be a second-class name (Annex E).
    Other(String),
}

impl Intent {
    fn name(&self) -> &str {
        match self {
            Self::View => "View",
            Self::Design => "Design",
            Self::Other(name) => name,
        }
    }
}

/// Whose content a layer is (`User`, Table 100).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserKind {
    /// An individual.
    Individual,
    /// A title or position.
    Title,
    /// An organisation.
    Organisation,
}

impl UserKind {
    fn name(self) -> &'static str {
        match self {
            Self::Individual => "Ind",
            Self::Title => "Ttl",
            Self::Organisation => "Org",
        }
    }
}

/// The kind of a pagination artifact in a layer (`PageElement`, Table 100).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageElement {
    /// Header or footer.
    HeaderFooter,
    /// Foreground image or graphics.
    Foreground,
    /// Background image or graphics.
    Background,
    /// A logo.
    Logo,
}

/// The nature of the content of a layer (Table 100).
///
/// `view`, `print`, `export`, `zoom` and `language` change the state of the
/// layer automatically in interactive viewers (8.11.4.4).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerUsage {
    /// The application that created the layer, and the type of its content,
    /// such as `Artwork` or `Technical`.
    pub creator: Option<(String, String)>,
    /// The language (BCP 47) of the content, and whether it is preferred if
    /// the language of the reader matches only in part: "de" for a reader
    /// with "de-DE", which is the usual case. A document in several
    /// languages should therefore mark one layer of each as preferred.
    pub language: Option<(String, bool)>,
    /// The state when the document is converted to a format without layers.
    pub export: Option<bool>,
    /// The layer is on from the first magnification (1 is 100 %) to below
    /// the second.
    pub zoom: Option<(Option<f64>, Option<f64>)>,
    /// The state when the document is printed.
    pub print: Option<bool>,
    /// The kind of printed content, such as `Watermark` or `PrintersMarks`.
    pub print_kind: Option<String>,
    /// The state when the document is opened in a viewer.
    pub view: Option<bool>,
    /// The people the content is for.
    pub user: Option<(UserKind, Vec<String>)>,
    /// The layer contains a pagination artifact.
    pub page_element: Option<PageElement>,
}

fn state(on: bool) -> Object {
    Object::name(if on { "ON" } else { "OFF" })
}

fn name(text: &str) -> Result<Name> {
    if text.is_empty() {
        return Err(err("a name in an optional content dictionary is empty"));
    }
    Name::new(text.as_bytes().to_vec())
}

impl LayerUsage {
    fn to_dictionary(&self) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        if let Some((creator, kind)) = &self.creator {
            let info = Dictionary::new().with("Creator", encode_text_string(creator)).with("Subtype", name(kind)?);
            d.set("CreatorInfo", info);
        }
        if let Some((language, preferred)) = &self.language {
            crate::language::require_identifier(language)?;
            let mut info = Dictionary::new().with("Lang", encode_text_string(language));
            if *preferred {
                info.set("Preferred", state(true));
            }
            d.set("Language", info);
        }
        if let Some(on) = self.export {
            d.set("Export", Dictionary::new().with("ExportState", state(on)));
        }
        if let Some((min, max)) = self.zoom {
            let (low, high) = (min.unwrap_or(0.0), max.unwrap_or(f64::INFINITY));
            if (min.is_none() && max.is_none()) || low.is_nan() || low < 0.0 || low.is_infinite() || low >= high {
                return Err(err("a zoom range needs a limit, and its minimum shall be below its maximum (Table 100)"));
            }
            let mut info = Dictionary::new();
            for (key, limit) in [("min", min), ("max", max)] {
                if let Some(limit) = limit.filter(|l| l.is_finite()) {
                    info.set(key, Object::Real(limit));
                }
            }
            d.set("Zoom", info);
        }
        if self.print.is_some() || self.print_kind.is_some() {
            let mut info = Dictionary::new();
            if let Some(kind) = &self.print_kind {
                info.set("Subtype", name(kind)?);
            }
            if let Some(on) = self.print {
                info.set("PrintState", state(on));
            }
            d.set("Print", info);
        }
        if let Some(on) = self.view {
            d.set("View", Dictionary::new().with("ViewState", state(on)));
        }
        if let Some((kind, names)) = &self.user {
            let mut names: Vec<Object> = names.iter().map(|n| encode_text_string(n).into()).collect();
            let names = match names.len() {
                0 => return Err(err("the users of a layer need names (Table 100)")),
                1 => names.remove(0),
                _ => Object::Array(names),
            };
            d.set("User", Dictionary::new().with("Type", Object::name(kind.name())).with("Name", names));
        }
        if let Some(element) = self.page_element {
            let subtype = match element {
                PageElement::HeaderFooter => "HF",
                PageElement::Foreground => "FG",
                PageElement::Background => "BG",
                PageElement::Logo => "L",
            };
            d.set("PageElement", Dictionary::new().with("Subtype", Object::name(subtype)));
        }
        Ok(d)
    }

    /// The events (Table 101) and categories that need usage application
    /// dictionaries.
    fn automatic(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        [
            ("View", "View", self.view.is_some()),
            ("View", "Zoom", self.zoom.is_some()),
            ("View", "Language", self.language.is_some()),
            ("Print", "Print", self.print.is_some()),
            ("Export", "Export", self.export.is_some()),
        ]
        .into_iter()
        .filter_map(|(event, category, used)| used.then_some((event, category)))
    }
}

/// An optional content group (Table 96) with its initial state.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// The name in the user interface.
    pub name: String,
    /// Whether the layer is on when the document is opened.
    pub visible: bool,
    /// Whether users cannot change the state.
    pub locked: bool,
    /// The intended use; empty for `View`.
    pub intents: Vec<Intent>,
    /// The nature of the content.
    pub usage: LayerUsage,
}

impl Layer {
    /// A layer that is initially visible.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), visible: true, locked: false, intents: Vec::new(), usage: LayerUsage::default() }
    }

    /// Hides the layer initially.
    #[must_use]
    pub fn hidden(mut self) -> Self {
        self.visible = false;
        self
    }

    /// Prevents users from changing the state.
    #[must_use]
    pub fn locked(mut self) -> Self {
        self.locked = true;
        self
    }

    /// Describes the content.
    #[must_use]
    pub fn with_usage(mut self, usage: LayerUsage) -> Self {
        self.usage = usage;
        self
    }
}

/// An entry of the list of layers in the user interface (`Order`, Table 99).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerList {
    /// A layer.
    Layer(LayerId),
    /// Layers under a label that cannot be selected itself.
    Labelled(String, Vec<LayerList>),
    /// Sublayers of the preceding layer.
    Nested(Vec<LayerList>),
}

/// The state that a configuration gives to the layers that it does not
/// mention (`BaseState`, Table 99).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BaseState {
    /// On.
    #[default]
    On,
    /// Off.
    Off,
    /// The state stays as it is.
    Unchanged,
}

/// An alternate configuration (`Configs`, Table 98).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerConfiguration {
    /// The name in the user interface.
    pub name: String,
    /// The application that created the configuration.
    pub creator: Option<String>,
    /// The state of the layers that `on` and `off` do not mention.
    pub base: BaseState,
    /// Layers to turn on.
    pub on: Vec<LayerId>,
    /// Layers to turn off.
    pub off: Vec<LayerId>,
    /// Which layers of the list are shown.
    pub list_mode: ListMode,
}

/// Which layers the user interface lists (`ListMode`, Table 99).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListMode {
    /// All layers of the list.
    #[default]
    AllPages,
    /// Those that are on one of the visible pages.
    VisiblePages,
}

impl ListMode {
    fn write(self, d: &mut Dictionary) {
        if self == Self::VisiblePages {
            d.set("ListMode", Object::name("VisiblePages"));
        }
    }
}

/// The optional content of a document that is being written.
#[derive(Debug, Clone, Default)]
pub(crate) struct LayerSet {
    layers: Vec<(LayerId, Layer)>,
    order: Option<Vec<LayerList>>,
    radio_groups: Vec<Vec<LayerId>>,
    configurations: Vec<LayerConfiguration>,
    /// The name of the default configuration.
    name: Option<String>,
    list_mode: ListMode,
}

impl LayerSet {
    pub(crate) fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = LayerId> {
        self.layers.iter().map(|(id, _)| *id)
    }

    fn get(&self, id: LayerId) -> Result<&Layer> {
        let layer = self.layers.iter().find(|(l, _)| *l == id).map(|(_, l)| l);
        layer.ok_or_else(|| err("the layer was not added to this document"))
    }

    fn references(&self, layers: &[LayerId]) -> Result<Object> {
        layers.iter().try_for_each(|l| self.get(*l).map(|_| ()))?;
        Ok(Object::Array(layers.iter().map(|l| l.0.into()).collect()))
    }

    fn order_object(&self, items: &[LayerList], depth: usize, seen: &mut BTreeSet<LayerId>) -> Result<Vec<Object>> {
        let depth = depth.checked_sub(1).ok_or_else(|| err("the list of layers is nested too deeply"))?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            out.push(match item {
                LayerList::Layer(layer) => {
                    self.get(*layer)?;
                    if !seen.insert(*layer) {
                        return Err(err("a layer appears twice in the list of layers"));
                    }
                    layer.0.into()
                }
                LayerList::Labelled(label, items) => {
                    let mut nested = vec![encode_text_string(label).into()];
                    nested.extend(self.order_object(items, depth, seen)?);
                    Object::Array(nested)
                }
                LayerList::Nested(items) => Object::Array(self.order_object(items, depth, seen)?),
            });
        }
        Ok(out)
    }

    /// The optional content properties dictionary (Table 98); `None`
    /// without layers.
    /// PDF/A demands a name of every configuration.
    pub(crate) fn write(&self, needs_name: bool) -> Result<Option<Dictionary>> {
        if self.layers.is_empty() {
            return Ok(None);
        }
        let all: Vec<LayerId> = self.layers.iter().map(|(id, _)| *id).collect();
        let select = |test: fn(&Layer) -> bool| -> Vec<LayerId> {
            self.layers.iter().filter(|(_, l)| test(l)).map(|(id, _)| *id).collect()
        };
        let mut default = Dictionary::new();
        if let Some(name) = self.name.as_deref().or(needs_name.then_some("Default")) {
            default.set("Name", encode_text_string(name));
        }
        self.list_mode.write(&mut default);
        for (key, layers) in [("OFF", select(|l| !l.visible)), ("Locked", select(|l| l.locked))] {
            if !layers.is_empty() {
                default.set(key, self.references(&layers)?);
            }
        }
        // Without Order, viewers show no layers at all.
        let flat: Vec<LayerList> = all.iter().map(|&l| LayerList::Layer(l)).collect();
        let order = self.order.as_ref().unwrap_or(&flat);
        default.set("Order", Object::Array(self.order_object(order, MAX_DEPTH, &mut BTreeSet::new())?));

        let mut groups = Vec::with_capacity(self.radio_groups.len());
        for group in &self.radio_groups {
            groups.push(self.references(group)?);
            if group.iter().filter(|l| self.get(**l).is_ok_and(|l| l.visible)).count() > 1 {
                return Err(err("at most one layer of a radio group shall be visible (Table 99)"));
            }
        }
        if !groups.is_empty() {
            default.set("RBGroups", Object::Array(groups));
        }

        // One dictionary per event and category; a layer is on if all agree.
        let mut automatic: BTreeMap<(&str, &'static str), Vec<LayerId>> = BTreeMap::new();
        for (id, layer) in &self.layers {
            for key in layer.usage.automatic() {
                automatic.entry(key).or_default().push(*id);
            }
        }
        let mut applications = Vec::with_capacity(automatic.len());
        for ((event, category), layers) in automatic {
            let d = Dictionary::new()
                .with("Event", name(event)?)
                .with("OCGs", self.references(&layers)?)
                .with("Category", Object::Array(vec![Object::name(category)]));
            applications.push(Object::Dictionary(d));
        }
        if !applications.is_empty() {
            default.set("AS", Object::Array(applications));
        }

        let mut properties = Dictionary::new().with("OCGs", self.references(&all)?).with("D", default);
        let mut configurations = Vec::with_capacity(self.configurations.len());
        for c in &self.configurations {
            if c.on.iter().any(|l| c.off.contains(l)) {
                return Err(err("a layer is both on and off in a configuration (Table 99)"));
            }
            let mut d = Dictionary::new().with("Name", encode_text_string(&c.name));
            if let Some(creator) = &c.creator {
                d.set("Creator", encode_text_string(creator));
            }
            c.list_mode.write(&mut d);
            match c.base {
                BaseState::On => {}
                BaseState::Off => d.set("BaseState", Object::name("OFF")),
                BaseState::Unchanged => d.set("BaseState", Object::name("Unchanged")),
            }
            for (key, layers) in [("ON", &c.on), ("OFF", &c.off)] {
                if !layers.is_empty() {
                    d.set(key, self.references(layers)?);
                }
            }
            configurations.push(Object::Dictionary(d));
        }
        if !configurations.is_empty() {
            properties.set("Configs", Object::Array(configurations));
        }
        Ok(Some(properties))
    }
}

impl DocumentBuilder {
    /// Adds a layer. Requires PDF 1.5, or PDF 1.6 if it is locked.
    pub fn add_layer(&mut self, layer: Layer) -> Result<LayerId> {
        let needed = Version { major: 1, minor: if layer.locked { 6 } else { 5 } };
        if self.version() < needed {
            return Err(err(format!("this layer requires PDF {needed} (8.11)")));
        }
        let mut d = Dictionary::new().with("Type", Object::name("OCG")).with("Name", encode_text_string(&layer.name));
        let mut intents = Vec::with_capacity(layer.intents.len());
        for intent in &layer.intents {
            intents.push(Object::Name(name(intent.name())?));
        }
        match intents.len() {
            0 => {}
            1 => d.set("Intent", intents.remove(0)),
            _ => d.set("Intent", Object::Array(intents)),
        }
        let usage = layer.usage.to_dictionary()?;
        if !usage.is_empty() {
            d.set("Usage", usage);
        }
        let id = LayerId(self.add_object(d));
        self.layers.layers.push((id, layer));
        Ok(id)
    }

    /// Adds a condition that combines layers (an optional content membership
    /// dictionary, Table 97).
    pub fn add_visibility(&mut self, visibility: &Visibility) -> Result<OptionalContent> {
        let mut layers = Vec::new();
        visibility.layers(MAX_DEPTH, &mut layers)?;
        layers.iter().try_for_each(|l| self.layers.get(*l).map(|_| ()))?;
        if let Visibility::Layer(layer) = visibility {
            return Ok((*layer).into());
        }
        let mut d = Dictionary::new().with("Type", Object::name("OCMD"));
        if let Some((policy, layers)) = visibility.policy() {
            d.set("OCGs", self.layers.references(&layers)?);
            d.set("P", Object::name(policy));
        } else {
            if self.version() < (Version { major: 1, minor: 6 }) {
                return Err(err("visibility expressions require PDF 1.6 (Table 97)"));
            }
            d.set("VE", visibility.expression(MAX_DEPTH)?);
        }
        Ok(OptionalContent(self.add_object(d)))
    }

    /// Makes an image or form XObject, or an annotation that was added as an
    /// object, optional (8.11.3.3).
    pub fn set_visibility(&mut self, object: ObjectId, visibility: impl Into<OptionalContent>) -> Result<()> {
        let visibility = visibility.into();
        self.object_dictionary(object)?.set("OC", visibility.0);
        Ok(())
    }

    /// Sets how the user interface lists the layers. The default is a flat
    /// list of all layers; layers that are not in the list are not shown.
    pub fn set_layer_list(&mut self, list: Vec<LayerList>) {
        self.layers.order = Some(list);
    }

    /// Sets which layers of the list the user interface shows. The default is
    /// all of them.
    pub fn set_layer_list_mode(&mut self, mode: ListMode) {
        self.layers.list_mode = mode;
    }

    /// Makes layers alternatives of which at most one is on (`RBGroups`).
    pub fn add_layer_alternatives(&mut self, layers: Vec<LayerId>) {
        self.layers.radio_groups.push(layers);
    }

    /// Adds an alternate configuration.
    pub fn add_layer_configuration(&mut self, configuration: LayerConfiguration) {
        self.layers.configurations.push(configuration);
    }

    /// Sets the name of the default configuration (Table 99). WTPDF 8.7
    /// requires one if there are alternative configurations.
    pub fn set_layer_configuration_name(&mut self, name: impl Into<String>) {
        self.layers.name = Some(name.into());
    }
}

/// A layer as read from a document.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerInfo {
    /// The optional content group dictionary.
    pub id: ObjectId,
    /// The name.
    pub name: String,
    /// The intents; `View` is the default.
    pub intents: Vec<String>,
    /// The usage dictionary (Table 100) with resolved values.
    pub usage: Dictionary,
}

/// A situation in which layers change automatically (Table 101).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerEvent {
    /// The document is viewed.
    View,
    /// The document is printed.
    Print,
    /// The document is converted to a format without layers.
    Export,
}

/// What automatic changes of layers depend on. Categories without a value
/// here are not applied.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerContext {
    /// The magnification; 1 is 100 %.
    pub zoom: Option<f64>,
    /// The language of the user (BCP 47).
    pub language: Option<String>,
    /// Names, titles and organisations of the user.
    pub user: Option<Vec<(UserKind, String)>>,
}

/// The layers of a document and their current states.
#[derive(Debug, Clone, PartialEq)]
pub struct Layers {
    groups: Vec<LayerInfo>,
    default: Dictionary,
    configurations: Vec<Dictionary>,
    /// The intents of the current configuration; `None` for `All`.
    intents: Option<Vec<String>>,
    radio_groups: Vec<Vec<ObjectId>>,
    applications: Vec<Dictionary>,
    list_mode: ListMode,
    states: BTreeMap<ObjectId, bool>,
}

fn text(doc: &Document<'_>, d: &Dictionary, key: &str) -> Result<Option<String>> {
    match d.get(key).map(|o| doc.file().resolve(o)).transpose()? {
        Some(Object::String(s)) => Ok(Some(read_text_string(s.as_bytes()))),
        _ => Ok(None),
    }
}

fn names(doc: &Document<'_>, value: Option<&Object>, default: &str) -> Result<Vec<String>> {
    let shown = |n: &Name| String::from_utf8_lossy(n.as_bytes()).into_owned();
    Ok(match value.map(|o| doc.file().resolve(o)).transpose()? {
        Some(Object::Name(n)) => vec![shown(&n)],
        Some(Object::Array(items)) => items.iter().filter_map(Object::as_name).map(shown).collect(),
        _ => vec![default.to_owned()],
    })
}

fn array(doc: &Document<'_>, d: &Dictionary, key: &str) -> Result<Vec<Object>> {
    match d.get(key).map(|o| doc.file().resolve(o)).transpose()? {
        None | Some(Object::Null) => Ok(Vec::new()),
        Some(Object::Array(items)) => Ok(items),
        Some(_) => Err(err(format!("{key} of an optional content dictionary shall be an array (8.11.4)"))),
    }
}

fn references(doc: &Document<'_>, d: &Dictionary, key: &str) -> Result<Vec<ObjectId>> {
    Ok(array(doc, d, key)?.iter().filter_map(Object::as_reference).collect())
}

/// Replaces references to values by the values, for dictionaries that
/// contain no graphics. `left` is how many values there may be.
fn resolved(doc: &Document<'_>, value: &Object, depth: usize, left: &mut usize) -> Result<Object> {
    let (Some(depth), Some(rest)) = (depth.checked_sub(1), left.checked_sub(1)) else {
        return Err(Error::new(ErrorKind::LimitExceeded, "an optional content dictionary is nested too deeply"));
    };
    *left = rest;
    Ok(match doc.file().resolve(value)? {
        Object::Dictionary(mut d) => {
            for (_, v) in d.iter_mut() {
                *v = resolved(doc, v, depth, left)?;
            }
            Object::Dictionary(d)
        }
        Object::Array(items) => {
            Object::Array(items.iter().map(|i| resolved(doc, i, depth, left)).collect::<Result<_>>()?)
        }
        other => other,
    })
}

impl Layers {
    fn read(doc: &Document<'_>, properties: &Dictionary) -> Result<Self> {
        let mut groups = Vec::new();
        for id in references(doc, properties, "OCGs")? {
            let Object::Dictionary(d) = doc.file().resolve(&id.into())? else { continue };
            let usage = match d.get("Usage").map(|u| resolved(doc, u, MAX_DEPTH, &mut { MAX_VALUES })).transpose()? {
                Some(Object::Dictionary(d)) => d,
                _ => Dictionary::new(),
            };
            groups.push(LayerInfo {
                id,
                name: text(doc, &d, "Name")?.unwrap_or_default(),
                intents: names(doc, d.get("Intent"), "View")?,
                usage,
            });
        }
        let Some(Object::Dictionary(default)) = properties.get("D").map(|d| doc.file().resolve(d)).transpose()? else {
            return Err(err("the default configuration D of OCProperties is missing (Table 98)"));
        };
        let mut configurations = Vec::new();
        for c in array(doc, properties, "Configs")? {
            if let Object::Dictionary(c) = doc.file().resolve(&c)? {
                configurations.push(c);
            }
        }
        let states = groups.iter().map(|g| (g.id, true)).collect();
        let mut layers = Self {
            groups,
            default: default.clone(),
            configurations,
            intents: None,
            radio_groups: Vec::new(),
            applications: Vec::new(),
            list_mode: ListMode::AllPages,
            states,
        };
        layers.apply(doc, &default)?;
        Ok(layers)
    }

    /// Applies a configuration (Table 99).
    fn apply(&mut self, doc: &Document<'_>, configuration: &Dictionary) -> Result<()> {
        let base = configuration.get_name("BaseState").map(Name::as_bytes);
        for state in self.states.values_mut() {
            match base {
                Some(b"OFF") => *state = false,
                Some(b"Unchanged") => {}
                _ => *state = true,
            }
        }
        for (key, on) in [("ON", true), ("OFF", false)] {
            for id in references(doc, configuration, key)? {
                if let Some(state) = self.states.get_mut(&id) {
                    *state = on;
                }
            }
        }
        let intents = names(doc, configuration.get("Intent"), "View")?;
        self.intents = (!intents.iter().any(|i| i == "All")).then_some(intents);
        let source = if configuration.contains_key("RBGroups") { configuration } else { &self.default };
        let mut groups = Vec::new();
        for group in array(doc, source, "RBGroups")? {
            if let Object::Array(layers) = doc.file().resolve(&group)? {
                groups.push(layers.iter().filter_map(Object::as_reference).collect());
            }
        }
        self.radio_groups = groups;
        let mode = configuration.get("ListMode").map(|o| doc.file().resolve(o)).transpose()?;
        let visible = mode.as_ref().and_then(Object::as_name).is_some_and(|n| *n == "VisiblePages");
        self.list_mode = if visible { ListMode::VisiblePages } else { ListMode::AllPages };
        self.applications.clear();
        for application in array(doc, configuration, "AS")? {
            if let Object::Dictionary(d) = resolved_shallow(doc, &application)? {
                self.applications.push(d);
            }
        }
        Ok(())
    }

    /// All layers of the document.
    #[must_use]
    pub fn groups(&self) -> &[LayerInfo] {
        &self.groups
    }

    /// Which layers the user interface lists in the current configuration.
    #[must_use]
    pub fn list_mode(&self) -> ListMode {
        self.list_mode
    }

    /// The names of the alternate configurations.
    pub fn configurations(&self, doc: &Document<'_>) -> Result<Vec<Option<String>>> {
        self.configurations.iter().map(|c| text(doc, c, "Name")).collect()
    }

    /// Applies the alternate configuration with this index.
    pub fn select_configuration(&mut self, doc: &Document<'_>, index: usize) -> Result<()> {
        let configuration = self.configurations.get(index).cloned();
        let missing = || Error::new(ErrorKind::OutOfRange, format!("there is no layer configuration {index}"));
        self.apply(doc, &configuration.ok_or_else(missing)?)
    }

    /// Whether a layer is on. Unknown layers are.
    #[must_use]
    pub fn is_on(&self, layer: ObjectId) -> bool {
        self.states.get(&layer).copied().unwrap_or(true)
    }

    /// Turns a layer on or off. Turning on a layer turns off the others of
    /// its radio groups.
    pub fn set(&mut self, layer: ObjectId, on: bool) {
        if on {
            for other in self.radio_groups.iter().filter(|g| g.contains(&layer)).flatten() {
                if let Some(state) = self.states.get_mut(other) {
                    *state = false;
                }
            }
        }
        if let Some(state) = self.states.get_mut(&layer) {
            *state = on;
        }
    }

    /// Applies the automatic changes for an event (8.11.4.4).
    pub fn apply_event(&mut self, event: LayerEvent, context: &LayerContext) {
        let event = match event {
            LayerEvent::View => "View",
            LayerEvent::Print => "Print",
            LayerEvent::Export => "Export",
        };
        let mut recommended: BTreeMap<ObjectId, bool> = BTreeMap::new();
        for application in self.applications.iter().filter(|a| a.get_name("Event").is_some_and(|n| *n == event)) {
            let ids: Vec<ObjectId> =
                application.get_array("OCGs").unwrap_or_default().iter().filter_map(Object::as_reference).collect();
            let groups: Vec<&LayerInfo> = self.groups.iter().filter(|g| ids.contains(&g.id)).collect();
            for category in application.get_array("Category").unwrap_or_default().iter().filter_map(Object::as_name) {
                for (id, on) in recommendations(category.as_bytes(), &groups, context) {
                    *recommended.entry(id).or_insert(true) &= on;
                }
            }
        }
        for (id, on) in recommended {
            if let Some(state) = self.states.get_mut(&id) {
                *state = on;
            }
        }
    }

    /// Whether content with this `OC` entry or property list is visible: a
    /// layer or a membership dictionary (8.11.2.2).
    ///
    /// Content inside other optional content is visible only if that is.
    pub fn is_visible(&self, doc: &Document<'_>, content: &Object) -> Result<bool> {
        let Object::Dictionary(d) = doc.file().resolve(content)? else { return Ok(true) };
        if !d.has_type("OCMD") {
            return Ok(content.as_reference().and_then(|id| self.effective(id)).unwrap_or(true));
        }
        if let Some(expression) = d.get("VE") {
            return Ok(self.evaluate(doc, expression, MAX_DEPTH, &mut BTreeMap::new())?.unwrap_or(true));
        }
        let ids = match d.get("OCGs") {
            Some(Object::Reference(id)) => match doc.file().resolve(&(*id).into())? {
                Object::Array(items) => items.iter().filter_map(Object::as_reference).collect(),
                _ => vec![*id],
            },
            Some(Object::Array(items)) => items.iter().filter_map(Object::as_reference).collect(),
            _ => Vec::new(),
        };
        let mut states = ids.into_iter().filter_map(|id| self.effective(id)).peekable();
        if states.peek().is_none() {
            return Ok(true);
        }
        Ok(match d.get_name("P").map(Name::as_bytes) {
            Some(b"AllOn") => states.all(|on| on),
            Some(b"AnyOff") => states.any(|on| !on),
            Some(b"AllOff") => states.all(|on| !on),
            _ => states.any(|on| on),
        })
    }

    /// The state of a layer, if its intent lets it affect the visibility
    /// (8.11.2.3).
    fn effective(&self, id: ObjectId) -> Option<bool> {
        let group = self.groups.iter().find(|g| g.id == id)?;
        let used = self.intents.as_ref().is_none_or(|used| group.intents.iter().any(|i| used.contains(i)));
        used.then(|| self.is_on(id))
    }

    /// The value of a visibility expression. `known` has the values of those
    /// that are objects of their own, as many expressions can name the same.
    fn evaluate(
        &self,
        doc: &Document<'_>,
        expression: &Object,
        depth: usize,
        known: &mut BTreeMap<ObjectId, Option<bool>>,
    ) -> Result<Option<bool>> {
        let id = expression.as_reference();
        if let Some(value) = id.and_then(|id| known.get(&id)) {
            return Ok(*value);
        }
        let value = self.evaluate_anew(doc, expression, depth, known)?;
        known.extend(id.map(|id| (id, value)));
        Ok(value)
    }

    fn evaluate_anew(
        &self,
        doc: &Document<'_>,
        expression: &Object,
        depth: usize,
        known: &mut BTreeMap<ObjectId, Option<bool>>,
    ) -> Result<Option<bool>> {
        let bad = |message: &str| err(format!("visibility expression: {message} (8.11.2.2)"));
        let depth = depth.checked_sub(1).ok_or_else(|| bad("nested too deeply"))?;
        let items = match doc.file().resolve(expression)? {
            Object::Array(items) => items,
            Object::Dictionary(_) => return Ok(expression.as_reference().and_then(|id| self.effective(id))),
            Object::Null => return Ok(None),
            _ => return Err(bad("operands shall be groups or expressions")),
        };
        let operator = items.first().and_then(Object::as_name).map(Name::as_bytes);
        let operands = items.get(1..).filter(|o| !o.is_empty()).ok_or_else(|| bad("operands are missing"))?;
        let mut values = Vec::with_capacity(operands.len());
        for operand in operands {
            values.extend(self.evaluate(doc, operand, depth, known)?);
        }
        let some = !values.is_empty();
        match operator {
            Some(b"Not") if operands.len() == 1 => Ok(values.first().map(|v| !v)),
            Some(b"Not") => Err(bad("Not shall have one operand")),
            Some(b"And") => Ok(some.then(|| values.iter().all(|&v| v))),
            Some(b"Or") => Ok(some.then(|| values.iter().any(|&v| v))),
            _ => Err(bad("the operator shall be And, Or or Not")),
        }
    }

    /// For every operation of a content stream, whether it is inside visible
    /// content (8.11.3.2). `resources` is the resource dictionary of the
    /// stream. Hidden operations still change the graphics state.
    ///
    /// `Do` is also hidden if the XObject has an `OC` entry that hides it
    /// (8.11.3.3). [`Layers::visible_content`] also looks into forms.
    pub fn visible_operations(
        &self,
        doc: &Document<'_>,
        resources: &Dictionary,
        operations: &[Operation],
    ) -> Result<Vec<bool>> {
        // Whether the content of each open sequence is visible.
        let mut open: Vec<bool> = Vec::new();
        let mut out = Vec::with_capacity(operations.len());
        let lists = property_lists(doc, resources);
        for operation in operations {
            let visible = open.last().copied().unwrap_or(true);
            match operation.operator_str() {
                "BMC" => open.push(visible),
                "BDC" => {
                    let own = match property_list(&lists, operation, "OC")? {
                        Some(content) => self.is_visible(doc, &content)?,
                        None => true,
                    };
                    open.push(visible && own);
                }
                "EMC" => {
                    open.pop();
                }
                "Do" => {
                    let own = match x_object(doc, resources, operation)?.as_ref().and_then(|x| x.stream.dict.get("OC"))
                    {
                        Some(content) => self.is_visible(doc, content)?,
                        None => true,
                    };
                    out.push(visible && own);
                    continue;
                }
                _ => {}
            }
            out.push(visible);
        }
        Ok(out)
    }

    /// The operations of a page and of the form XObjects that it paints, at
    /// any depth, with their visibility: what is in a hidden place is hidden,
    /// wherever it is (8.11.3).
    pub fn visible_content(&self, doc: &Document<'_>, page: &PageInfo) -> Result<VisibleContent> {
        let mut left = MAX_OPERATIONS;
        let operations = parse_content(&doc.page_content(page)?)?;
        self.content(doc, &page.resources, operations, true, &mut Vec::new(), &mut left)
    }

    fn content(
        &self,
        doc: &Document<'_>,
        resources: &Dictionary,
        operations: Vec<Operation>,
        is_visible: bool,
        active: &mut Vec<ObjectId>,
        left: &mut usize,
    ) -> Result<VisibleContent> {
        let limit = |message: &str| Error::new(ErrorKind::LimitExceeded, message);
        *left = left.checked_sub(operations.len()).ok_or_else(|| limit("the page has too many operations"))?;
        let mut visible = self.visible_operations(doc, resources, &operations)?;
        visible.iter_mut().for_each(|v| *v &= is_visible);
        let mut forms = Vec::new();
        for (index, operation) in operations.iter().enumerate() {
            let Some(form) = x_object(doc, resources, operation)? else { continue };
            if form.stream.dict.get_name("Subtype").is_none_or(|n| *n != "Form") {
                continue;
            }
            if active.contains(&form.id) {
                return Err(err(format!("the form XObject {} contains itself (8.10.1)", form.id)));
            }
            active.push(form.id);
            if active.len() > MAX_DEPTH {
                return Err(limit("form XObjects are nested too deeply"));
            }
            // Old files let forms use the resources of the page.
            let own = match form.stream.dict.get("Resources").map(|r| doc.file().resolve(r)).transpose()? {
                Some(Object::Dictionary(own)) => own,
                _ => resources.clone(),
            };
            let inner = parse_content(&doc.stream_data(&form.stream)?)?;
            let shown = visible.get(index).copied().unwrap_or(true);
            forms.push((index, self.content(doc, &own, inner, shown, active, left)?));
            active.pop();
        }
        Ok(VisibleContent { operations, visible, forms })
    }
}

/// How many operations [`Layers::visible_content`] returns at most.
const MAX_OPERATIONS: usize = 5_000_000;

/// The operations of a content stream, and which ones are visible.
#[derive(Debug, Clone, PartialEq)]
pub struct VisibleContent {
    /// All operations, also the hidden ones, as they can change the graphics
    /// state.
    pub operations: Vec<Operation>,
    /// For each operation, whether it is visible.
    pub visible: Vec<bool>,
    /// The form XObjects, with the index of the operation `Do` that paints
    /// each one.
    pub forms: Vec<(usize, VisibleContent)>,
}

struct XObject {
    id: ObjectId,
    stream: Stream,
}

/// The XObject that an operation paints.
fn x_object(doc: &Document<'_>, resources: &Dictionary, operation: &Operation) -> Result<Option<XObject>> {
    let (b"Do", [Object::Name(name)]) = (operation.operator.as_slice(), operation.operands.as_slice()) else {
        return Ok(None);
    };
    let Some(objects) = doc.resolved_dictionary(resources, "XObject")? else { return Ok(None) };
    let Some(id) = objects.get_bytes(name.as_bytes()).and_then(Object::as_reference) else { return Ok(None) };
    Ok(match doc.file().get(id)? {
        Some(IndirectBody::Stream(stream)) => Some(XObject { id, stream }),
        _ => None,
    })
}

/// Resolves the arrays of a usage application dictionary.
fn resolved_shallow(doc: &Document<'_>, object: &Object) -> Result<Object> {
    let mut object = doc.file().resolve(object)?;
    if let Object::Dictionary(d) = &mut object {
        for (_, value) in d.iter_mut() {
            *value = doc.file().resolve(value)?;
        }
    }
    Ok(object)
}

/// The recommended states for one category (8.11.4.4). Groups without the
/// category get none.
fn recommendations(category: &[u8], groups: &[&LayerInfo], context: &LayerContext) -> Vec<(ObjectId, bool)> {
    let entry = |g: &LayerInfo, key: &str| g.usage.get_dictionary(key).cloned();
    let by_state = |key: &str, state: &str| {
        let on = |g: &&LayerInfo| Some((g.id, *entry(g, key)?.get_name(state)? == "ON"));
        groups.iter().filter_map(on).collect::<Vec<_>>()
    };
    let string = |o: &Object| match o {
        Object::String(s) => decode_text_string(s.as_bytes()).ok().map(|t| t.text),
        _ => None,
    };
    match category {
        b"View" => by_state("View", "ViewState"),
        b"Print" => by_state("Print", "PrintState"),
        b"Export" => by_state("Export", "ExportState"),
        b"Zoom" => {
            let Some(zoom) = context.zoom else { return Vec::new() };
            let on = |g: &&LayerInfo| {
                let range = entry(g, "Zoom")?;
                let limit = |key: &str, default: f64| range.get(key).and_then(Object::as_number).unwrap_or(default);
                Some((g.id, zoom >= limit("min", 0.0) && zoom < limit("max", f64::INFINITY)))
            };
            groups.iter().filter_map(on).collect()
        }
        b"User" => {
            let Some(user) = &context.user else { return Vec::new() };
            let on = |g: &&LayerInfo| {
                let info = entry(g, "User")?;
                let names: Vec<String> = match info.get("Name")? {
                    Object::Array(names) => names.iter().filter_map(string).collect(),
                    name => string(name).into_iter().collect(),
                };
                let kind = info.get_name("Type")?;
                Some((g.id, user.iter().any(|(k, n)| *kind == k.name() && names.contains(n))))
            };
            groups.iter().filter_map(on).collect()
        }
        b"Language" => {
            let Some(wanted) = &context.language else { return Vec::new() };
            let languages: Vec<(ObjectId, String, bool)> = groups
                .iter()
                .filter_map(|g| {
                    let info = entry(g, "Language")?;
                    let preferred = info.get_name("Preferred").is_some_and(|n| *n == "ON");
                    Some((g.id, string(info.get("Lang")?)?, preferred))
                })
                .collect();
            let exact = languages.iter().any(|(_, l, _)| l.eq_ignore_ascii_case(wanted));
            let primary = |l: &str| l.split('-').next().unwrap_or_default().to_ascii_lowercase();
            let on = |language: &str, preferred: bool| {
                if exact {
                    language.eq_ignore_ascii_case(wanted)
                } else {
                    preferred && primary(language) == primary(wanted)
                }
            };
            languages.iter().map(|(id, l, preferred)| (*id, on(l, *preferred))).collect()
        }
        _ => Vec::new(),
    }
}

/// The named property list of a `BDC` or `DP` operation with this tag, as
/// it is in the resource dictionary.
fn property_list(lists: &Result<Object>, operation: &Operation, tag: &str) -> Result<Option<Object>> {
    let [Object::Name(found), Object::Name(name)] = operation.operands.as_slice() else { return Ok(None) };
    if *found != tag {
        return Ok(None);
    }
    let lists = lists.as_ref().map_err(Clone::clone)?;
    Ok(lists.as_dictionary().and_then(|lists| lists.get_bytes(name.as_bytes())).cloned())
}

/// The named property lists of a resource dictionary, which are read once for
/// all operations.
fn property_lists(doc: &Document<'_>, resources: &Dictionary) -> Result<Object> {
    resources.get("Properties").map_or(Ok(Object::Null), |lists| doc.file().resolve(lists))
}

impl Document<'_> {
    /// The layers with the states they have when the document is opened
    /// (8.11.4.5), without automatic changes; `None` if there are none.
    pub fn layers(&self) -> Result<Option<Layers>> {
        match self.catalog().get("OCProperties").map(|p| self.file().resolve(p)).transpose()? {
            None | Some(Object::Null) => Ok(None),
            Some(Object::Dictionary(properties)) => Layers::read(self, &properties).map(Some),
            Some(_) => Err(err("OCProperties shall be a dictionary (8.11.4.2)")),
        }
    }

    /// Checks the optional content properties and everything that refers to
    /// optional content in dictionaries.
    pub(crate) fn check_layers(&self, push: &mut impl FnMut(&'static str, String)) {
        let layers = match self.layers() {
            Ok(layers) => layers,
            Err(e) => return push(CLAUSE, e.message),
        };
        let known: BTreeSet<ObjectId> = layers.iter().flat_map(|l| &l.groups).map(|g| g.id).collect();
        for id in self.file().object_ids() {
            let Ok(Some(body)) = self.file().get(id) else { continue };
            let Some(d) = body.dictionary() else { continue };
            if d.has_type("OCG") {
                if !known.contains(&id) {
                    push(CLAUSE, format!("optional content group {id} is not listed in OCProperties (Table 98)"));
                }
                if !matches!(d.get("Name").map(|n| self.file().resolve(n)), Some(Ok(Object::String(_)))) {
                    push(CLAUSE, format!("optional content group {id} shall have a Name (Table 96)"));
                }
            } else if d.has_type("OCMD") {
                self.check_membership(id, d, layers.as_ref(), push);
            }
            let is_drawn = matches!(&body, IndirectBody::Stream(_)) || d.contains_key("Rect");
            if let Some(content) = d.get("OC").filter(|_| is_drawn) {
                self.check_optional(&format!("OC of object {id}"), content, &known, push);
            }
        }
        let Some(layers) = layers else { return };
        for (what, c) in std::iter::once(("the default configuration", &layers.default))
            .chain(layers.configurations.iter().map(|c| ("a configuration", c)))
        {
            if let Err(e) = self.check_configuration(what, c, &layers, &known, push) {
                push(CLAUSE, format!("{what}: {}", e.message));
            }
        }
    }

    fn check_configuration(
        &self,
        what: &str,
        c: &Dictionary,
        layers: &Layers,
        known: &BTreeSet<ObjectId>,
        push: &mut impl FnMut(&'static str, String),
    ) -> Result<()> {
        let is_default = std::ptr::eq(c, &layers.default);
        let name_is = |key: &str, value: &str| match c.get(key) {
            None => true,
            Some(Object::Name(n)) => *n == value,
            Some(_) => false,
        };
        if is_default && !name_is("BaseState", "ON") {
            push(CLAUSE, "BaseState of the default configuration shall be ON (Table 99)".into());
        }
        if is_default && !name_is("Intent", "View") {
            push(CLAUSE, "Intent of the default configuration shall be View (Table 99)".into());
        }
        if !name_is("ListMode", "AllPages") && !name_is("ListMode", "VisiblePages") {
            push(CLAUSE, format!("{what}: ListMode shall be AllPages or VisiblePages (Table 99)"));
        }
        let (on, off) = (references(self, c, "ON")?, references(self, c, "OFF")?);
        if on.iter().any(|id| off.contains(id)) {
            push(CLAUSE, format!("{what}: a group is both in ON and OFF (Table 99)"));
        }
        let mut mentioned = [on, off, references(self, c, "Locked")?].concat();
        // Iterative, as Order can be nested arbitrarily.
        let mut pending = vec![(Object::Array(array(self, c, "Order")?), 0)];
        let mut seen = BTreeSet::new();
        while let Some((item, depth)) = pending.pop() {
            match item {
                Object::Array(items) if depth <= MAX_DEPTH => {
                    pending.extend(items.into_iter().map(|i| (i, depth + 1)));
                }
                Object::Reference(id) if !seen.insert(id) => {}
                Object::Reference(id) => match self.file().resolve(&id.into())? {
                    nested @ Object::Array(_) => pending.push((nested, depth + 1)),
                    Object::String(_) => {}
                    _ => mentioned.push(id),
                },
                // Null stands for a layer that was deleted, which is harmless.
                Object::String(_) | Object::Null => {}
                _ => push(CLAUSE, format!("{what}: Order contains an invalid element (Table 99)")),
            }
        }
        for group in array(self, c, "RBGroups")? {
            let Object::Array(members) = self.file().resolve(&group)? else {
                push(CLAUSE, format!("{what}: RBGroups shall contain arrays (Table 99)"));
                continue;
            };
            let ids: Vec<ObjectId> = members.iter().filter_map(Object::as_reference).collect();
            if is_default && ids.iter().filter(|id| layers.is_on(**id)).count() > 1 {
                push(CLAUSE, format!("{what}: more than one group of a radio button collection is ON (Table 99)"));
            }
            mentioned.extend(ids);
        }
        for application in array(self, c, "AS")? {
            let Object::Dictionary(d) = resolved_shallow(self, &application)? else { continue };
            let event = d.get_name("Event").map(Name::as_bytes);
            if !matches!(event, Some(b"View" | b"Print" | b"Export")) || d.get_array("Category").is_none() {
                push(CLAUSE, format!("{what}: AS contains an invalid usage application dictionary (Table 101)"));
            }
            mentioned.extend(references(self, &d, "OCGs")?);
        }
        for id in mentioned {
            // References to deleted groups are harmless.
            if !known.contains(&id) && self.file().get(id)?.is_some() {
                push(CLAUSE, format!("{what} refers to {id}, which is not listed in OCProperties (Table 98)"));
            }
        }
        Ok(())
    }

    fn check_membership(
        &self,
        id: ObjectId,
        d: &Dictionary,
        layers: Option<&Layers>,
        push: &mut impl FnMut(&'static str, String),
    ) {
        if let Some(policy) = d.get("P")
            && !policy.as_name().is_some_and(|p| matches!(p.as_bytes(), b"AllOn" | b"AnyOn" | b"AnyOff" | b"AllOff"))
        {
            push(CLAUSE, format!("membership dictionary {id} has an invalid policy P (Table 97)"));
        }
        if let Some(Err(e)) = layers.map(|l| l.is_visible(self, &id.into())) {
            push(CLAUSE, format!("membership dictionary {id}: {}", e.message));
        }
    }

    /// Checks that `content` is a listed group or a membership dictionary.
    fn check_optional(
        &self,
        place: &str,
        content: &Object,
        known: &BTreeSet<ObjectId>,
        push: &mut impl FnMut(&'static str, String),
    ) {
        let membership = matches!(self.file().resolve(content), Ok(Object::Dictionary(d)) if d.has_type("OCMD"));
        if !membership && !content.as_reference().is_some_and(|id| known.contains(&id)) {
            push(CLAUSE, format!("{place} is neither a listed optional content group nor a membership dictionary"));
        }
    }

    /// Checks the property lists of optional content (8.11.3.2) and
    /// associated files (14.13.5) in a content stream.
    pub(crate) fn check_property_lists(
        &self,
        place: &str,
        resources: &Dictionary,
        operations: &[Operation],
        known: &BTreeSet<ObjectId>,
        push: &mut impl FnMut(&'static str, String),
    ) {
        let lists = property_lists(self, resources);
        for operation in operations {
            let operator = operation.operator_str();
            if !matches!(operator, "BDC" | "DP") {
                continue;
            }
            // Other uses of the tags are not precluded; only named lists
            // that exist are checked.
            if let Ok(Some(content)) = property_list(&lists, operation, "OC")
                && !known.is_empty()
            {
                self.check_optional(&format!("{place}: the property list of OC"), &content, known, push);
            }
            let span = match operation.operands.as_slice() {
                [Object::Name(tag), Object::Dictionary(list)] if *tag == "Span" => Some(list.clone()),
                _ => property_list(&lists, operation, "Span")
                    .ok()
                    .flatten()
                    .and_then(|list| self.file().resolve(&list).ok()?.as_dictionary().cloned()),
            };
            if let Some(span) = span {
                self.check_language(&format!("{place}: a marked-content sequence"), &span, push);
            }
            if let Ok(Some(files)) = property_list(&lists, operation, "AF") {
                if operator == "DP" {
                    push("14.13.5", format!("{place}: AF shall not be used with DP"));
                }
                self.check_associations(&format!("{place}: the property list of AF"), Some(&files), push);
            }
        }
    }

    /// Checks the property lists and inline images of the pages, form
    /// XObjects and tiling patterns.
    pub(crate) fn check_marked_properties(&self, pages: &[PageInfo], push: &mut impl FnMut(&'static str, String)) {
        let known: BTreeSet<ObjectId> =
            self.layers().ok().flatten().iter().flat_map(|l| &l.groups).map(|g| g.id).collect();
        for page in pages {
            let operations = self.page_content(page).and_then(|data| crate::content::parse_content(&data));
            if let Ok(operations) = operations {
                let place = format!("page {}", page.id);
                self.check_property_lists(&place, &page.resources, &operations, &known, push);
                self.check_inline_images(&place, Some(&page.resources), &operations, push);
            }
        }
        for id in self.file().object_ids() {
            let Ok(Some(IndirectBody::Stream(s))) = self.file().get(id) else { continue };
            let is_form = s.dict.get_name("Subtype").is_some_and(|n| *n == "Form");
            if !is_form && s.dict.get_integer("PatternType") != Some(1) {
                continue;
            }
            let Some(Ok(Object::Dictionary(resources))) = s.dict.get("Resources").map(|r| self.file().resolve(r))
            else {
                continue;
            };
            let operations = self.stream_data(&s).and_then(|data| crate::content::parse_content(&data));
            if let Ok(operations) = operations {
                let place = format!("{} {id}", if is_form { "form" } else { "pattern" });
                self.check_property_lists(&place, &resources, &operations, &known, push);
                self.check_inline_images(&place, Some(&resources), &operations, push);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(number: u32) -> LayerId {
        LayerId(ObjectId { number, generation: 0 })
    }

    fn layer(number: u32) -> Visibility {
        Visibility::Layer(id(number))
    }

    #[test]
    fn policies_replace_simple_expressions() {
        let policy = |v: Visibility| v.policy().map(|(p, l)| (p, l.len()));
        assert_eq!(policy(Visibility::unless(id(1))), Some(("AllOff", 1)));
        assert_eq!(policy(Visibility::All(vec![layer(1), layer(2)])), Some(("AllOn", 2)));
        assert_eq!(policy(Visibility::Any(vec![layer(1), layer(2)])), Some(("AnyOn", 2)));
        let off = || vec![Visibility::unless(id(1)), Visibility::unless(id(2))];
        assert_eq!(policy(Visibility::All(off())), Some(("AllOff", 2)));
        assert_eq!(policy(Visibility::Any(off())), Some(("AnyOff", 2)));
        assert_eq!(policy(Visibility::Any(vec![layer(1), Visibility::unless(id(2))])), None);
    }

    /// Example 3 of 8.11.2.2.
    #[test]
    fn expression_of_the_standard() {
        let v = Visibility::Any(vec![
            layer(1),
            Visibility::unless(id(2)),
            Visibility::All(vec![layer(3), layer(4), layer(5)]),
        ]);
        assert_eq!(v.policy(), None);
        let text = telchar_syntax::serialize::to_vec(&v.expression(MAX_DEPTH).unwrap()).unwrap();
        assert_eq!(String::from_utf8(text).unwrap(), "[/Or 1 0 R [/Not 2 0 R] [/And 3 0 R 4 0 R 5 0 R]]");
    }

    #[test]
    fn invalid_usage() {
        let zoom = |min, max| LayerUsage { zoom: Some((min, max)), ..LayerUsage::default() }.to_dictionary();
        assert!(zoom(None, None).is_err());
        assert!(zoom(Some(2.0), Some(1.0)).is_err());
        assert!(zoom(Some(f64::NAN), None).is_err());
        assert!(zoom(Some(-1.0), None).is_err());
        assert!(zoom(None, Some(1.0)).is_ok());
        let user = LayerUsage { user: Some((UserKind::Title, vec![])), ..LayerUsage::default() };
        assert!(user.to_dictionary().is_err());
        let print = LayerUsage { print_kind: Some(String::new()), ..LayerUsage::default() };
        assert!(print.to_dictionary().is_err());
    }
}
