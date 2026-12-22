//! Navigation: name and number trees (ISO 32000-2 7.9.6, 7.9.7),
//! destinations (12.3.2), document outline (12.3.3), page labels (12.4.2),
//! link annotations (12.5.6.5) with go-to and URI actions (12.6.4.2,
//! 12.6.4.8).

use crate::action::{Action, Known};
use crate::annotation::{AnnotationBorder, Appearances};
use crate::annotation_writer::{check_rect, flags};
use crate::appearance::{DeviceColor, Frame};
use crate::builder::DocumentBuilder;
use crate::form::Highlight;
use crate::geometry::{Rect, number, numbers};
use crate::graphics::FormBuilder;
use crate::optional::OptionalContent;
use crate::reader::MAX_OUTLINE_DEPTH;
use crate::structure::{ElementId, Resolved};
use std::collections::BTreeSet;
use telchar_file::PdfFile;
use telchar_syntax::{Dictionary, Error, ErrorKind, Object, ObjectId, PdfString, Result, encode_text_string};

/// Maximum entries per name/number tree node written by Telchar.
pub const TREE_FANOUT: usize = 64;

/// How a destination page is displayed (Table 149). `None` keeps the
/// current value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum View {
    /// `/XYZ left top zoom` (zoom 0 or `None` keeps the current zoom).
    Xyz {
        /// Left coordinate.
        left: Option<f64>,
        /// Top coordinate.
        top: Option<f64>,
        /// Magnification factor.
        zoom: Option<f64>,
    },
    /// `/Fit`.
    Fit,
    /// `/FitH top`.
    FitH(Option<f64>),
    /// `/FitV left`.
    FitV(Option<f64>),
    /// `/FitR left bottom right top`.
    FitR(Rect),
    /// `/FitB`.
    FitB,
    /// `/FitBH top`.
    FitBH(Option<f64>),
    /// `/FitBV left`.
    FitBV(Option<f64>),
}

/// An explicit destination: a page (by index) and a view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Destination {
    /// Zero-based page index.
    pub page: usize,
    /// How to display it.
    pub view: View,
}

impl Destination {
    /// The top-left of page `page` at the current zoom.
    #[must_use]
    pub fn page_top(page: usize, page_height: f64) -> Self {
        Self { page, view: View::Xyz { left: Some(0.0), top: Some(page_height), zoom: None } }
    }

    /// The destination array (Table 149) with the page resolved to `page_ref`.
    #[must_use]
    pub fn to_object(&self, page_ref: ObjectId) -> Object {
        self.view.destination(page_ref)
    }
}

impl View {
    /// The destination array for a page or, in a structure destination, a
    /// structure element (Table 149, 12.3.2.3). For another file, the first
    /// item is a page number or an element identifier.
    pub(crate) fn destination(&self, first: impl Into<Object>) -> Object {
        let opt = |v: Option<f64>| v.map_or(Object::Null, number);
        let mut a = vec![first.into()];
        match *self {
            View::Xyz { left, top, zoom } => {
                a.extend([Object::name("XYZ"), opt(left), opt(top), opt(zoom)]);
            }
            View::Fit => a.push(Object::name("Fit")),
            View::FitH(t) => a.extend([Object::name("FitH"), opt(t)]),
            View::FitV(l) => a.extend([Object::name("FitV"), opt(l)]),
            View::FitR(r) => {
                a.extend([Object::name("FitR"), number(r.llx), number(r.lly), number(r.urx), number(r.ury)]);
            }
            View::FitB => a.push(Object::name("FitB")),
            View::FitBH(t) => a.extend([Object::name("FitBH"), opt(t)]),
            View::FitBV(l) => a.extend([Object::name("FitBV"), opt(l)]),
        }
        Object::Array(a)
    }
}

/// What a link or outline item points to.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Target {
    /// An explicit destination in this document.
    Destination(Destination),
    /// A named destination (a key in the `Dests` name tree, 12.3.2.4).
    Named(String),
    /// A URI action (12.6.4.8).
    Uri(String),
    /// A structure element (12.3.2.3), written as a go-to action with both a
    /// page destination (`D`) and a structure destination (`SD`, Table 202).
    Element {
        /// The target element.
        element: ElementId,
        /// How its page is displayed.
        view: View,
    },
    /// Another action (12.6); `Target::from(action)` creates it.
    Action(Box<Action>),
}

impl Target {
    /// A structure destination showing the whole page of `element`.
    #[must_use]
    pub fn element(element: ElementId) -> Self {
        Self::Element { element, view: View::Fit }
    }
}

/// The objects that targets refer to.
#[derive(Clone, Copy)]
pub(crate) struct Targets<'t> {
    pub(crate) pages: &'t [ObjectId],
    pub(crate) structure: &'t Resolved,
    pub(crate) known: &'t Known,
}

impl Targets<'_> {
    pub(crate) fn page(&self, index: usize) -> Result<ObjectId> {
        self.pages
            .get(index)
            .copied()
            .ok_or_else(|| Error::new(ErrorKind::InvalidDocument, format!("destination page {index} does not exist")))
    }

    /// Adds `D` and `SD` entries for a structure destination to `d`.
    pub(crate) fn structure_destination(&self, d: &mut Dictionary, element: ElementId, view: View) -> Result<()> {
        let (Some(&id), Some(&page)) = (self.structure.ids.get(element.0), self.structure.pages.get(element.0)) else {
            return Err(Error::new(ErrorKind::InvalidDocument, "destination structure element does not exist"));
        };
        d.set("D", view.destination(self.page(page)?));
        if self.known.is_pdf_2 {
            d.set("SD", view.destination(id));
        }
        Ok(())
    }
}

/// Encodes a URI as the ASCII string Table 210 requires: UTF-8 bytes outside
/// printable ASCII (and spaces) are percent-encoded (RFC 3986).
#[must_use]
pub fn uri_ascii(uri: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(uri.len());
    for &b in uri.as_bytes() {
        if b.is_ascii_graphic() {
            out.push(b);
        } else {
            out.extend_from_slice(format!("%{b:02X}").as_bytes());
        }
    }
    out
}

/// Resolves a target to `(key, value)` for an outline item or link
/// annotation: `Dest` for destinations, `A` for actions.
pub(crate) fn target_entry(target: &Target, targets: Targets<'_>) -> Result<(&'static str, Object)> {
    match target {
        Target::Destination(d) => Ok(("Dest", d.to_object(targets.page(d.page)?))),
        Target::Element { element, view } => {
            let mut action = Dictionary::new().with("S", Object::name("GoTo"));
            targets.structure_destination(&mut action, *element, *view)?;
            Ok(("A", action.into()))
        }
        Target::Action(action) => Ok(("A", action.write(targets)?.into())),
        Target::Named(name) => Ok(("Dest", Object::String(encode_text_string(name)))),
        Target::Uri(uri) => Ok((
            "A",
            Object::Dictionary(
                Dictionary::new().with("S", Object::name("URI")).with("URI", PdfString::literal(uri_ascii(uri))),
            ),
        )),
    }
}

/// A link annotation request on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    /// The active area.
    pub rect: Rect,
    /// Where it leads.
    pub target: Target,
    /// `Contents`: a description of the link for assistive technology (14.9.3).
    pub contents: Option<String>,
    /// `QuadPoints`: the active areas of a link that wraps over several
    /// lines. They shall lie inside `rect` (Table 176).
    pub areas: Vec<Rect>,
    /// `OC`: when the link is active (8.11.3.3).
    pub visibility: Option<OptionalContent>,
    /// A visible border around the area, or around each of `areas`.
    pub border: Option<AnnotationBorder>,
    /// `C`: the colour of the border.
    pub color: DeviceColor,
    /// `H`: what happens while the mouse button is pressed. Viewers invert
    /// the area by default.
    pub highlight: Option<Highlight>,
    /// Own appearances. Links without border and appearances are invisible.
    pub appearances: Appearances,
    /// `PA`: the URI to which the link led before it got its target.
    pub former_uri: Option<String>,
}

impl Link {
    /// A link without description.
    #[must_use]
    pub fn new(rect: Rect, target: Target) -> Self {
        Self {
            rect,
            target,
            contents: None,
            areas: Vec::new(),
            visibility: None,
            border: None,
            color: DeviceColor::BLACK,
            highlight: None,
            appearances: Appearances::default(),
            former_uri: None,
        }
    }

    /// Sets the description.
    #[must_use]
    pub fn with_contents(mut self, contents: impl Into<String>) -> Self {
        self.contents = Some(contents.into());
        self
    }

    /// Shows a border in this colour.
    #[must_use]
    pub fn with_border(mut self, color: DeviceColor, border: AnnotationBorder) -> Self {
        (self.color, self.border) = (color, Some(border));
        self
    }

    /// Sets the effect while the mouse button is pressed.
    #[must_use]
    pub fn with_highlight(mut self, highlight: Highlight) -> Self {
        self.highlight = Some(highlight);
        self
    }
}

impl DocumentBuilder {
    /// The annotation of a link, with an appearance if it is visible.
    pub(crate) fn write_link(&mut self, link: &Link, page: ObjectId, targets: Targets<'_>) -> Result<Dictionary> {
        let mut d = link_annotation(link, page, targets)?;
        if let Some(normal) = self.link_look(link, &mut d)? {
            d.set("AP", self.appearance_dictionary(normal, &link.appearances)?);
        }
        if self.pdfa.is_some() {
            d.set("F", flags::PRINT);
        }
        Ok(d)
    }

    /// Adds what can be seen of a link to its annotation, and returns the
    /// normal appearance if it has one.
    pub(crate) fn link_look(&mut self, link: &Link, d: &mut Dictionary) -> Result<Option<ObjectId>> {
        if link.border.is_none() && link.appearances == Appearances::default() {
            return Ok(None);
        }
        check_rect(link.rect)?;
        let mut form = FormBuilder::new(link.rect);
        if let Some(border) = &link.border {
            let (key, value) = border.to_entry()?;
            d.remove(b"Border");
            d.set(key, value);
            link.color.check()?;
            d.set("C", numbers(&link.color.components()));
            let areas = if link.areas.is_empty() { std::slice::from_ref(&link.rect) } else { &link.areas };
            for &area in areas {
                let frame = Frame {
                    area,
                    background: None,
                    border: Some(link.color),
                    width: border.width,
                    style: border.style.clone(),
                    round: false,
                    corners: border.corners.unwrap_or_default(),
                };
                frame.draw(form.content());
            }
        }
        // Table 170 requires a normal appearance, even if nothing is visible.
        let normal = match link.appearances.normal {
            Some(own) => own,
            None => form.write(self)?,
        };
        d.set("F", flags::PRINT);
        Ok(Some(normal))
    }
}

/// Builds the link annotation dictionary (Table 166, Table 176).
pub(crate) fn link_annotation(link: &Link, page: ObjectId, targets: Targets<'_>) -> Result<Dictionary> {
    let (key, value) = target_entry(&link.target, targets)?;
    let mut d = Dictionary::new()
        .with("Type", Object::name("Annot"))
        .with("Subtype", Object::name("Link"))
        .with("Rect", link.rect.to_object())
        .with("P", page)
        // No visible border (the default is a 1 pt border).
        .with("Border", Object::Array(vec![0.into(), 0.into(), 0.into()]));
    d.set(key, value);
    if let Some(c) = &link.contents {
        d.set("Contents", encode_text_string(c));
    }
    if let Some(visibility) = link.visibility {
        d.set("OC", visibility.0);
    }
    if let Some(highlight) = link.highlight {
        d.set("H", Object::name(highlight.name()));
    }
    if let Some(uri) = &link.former_uri {
        d.set("PA", Dictionary::new().with("S", Object::name("URI")).with("URI", PdfString::literal(uri_ascii(uri))));
    }
    let outer = link.rect;
    let mut quads = Vec::with_capacity(link.areas.len() * 8);
    for a in &link.areas {
        if a.llx < outer.llx || a.lly < outer.lly || a.urx > outer.urx || a.ury > outer.ury {
            return Err(Error::new(
                ErrorKind::InvalidDocument,
                "link areas shall lie inside its rectangle (Table 176)",
            ));
        }
        // Counterclockwise, starting with the bottom edge.
        quads.extend([a.llx, a.lly, a.urx, a.lly, a.urx, a.ury, a.llx, a.ury].map(number));
    }
    if !quads.is_empty() {
        d.set("QuadPoints", Object::Array(quads));
    }
    Ok(d)
}

/// An outline item (bookmark), Table 151.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlineItem {
    /// Displayed text.
    pub title: String,
    /// Where it leads.
    pub target: Option<Target>,
    /// Children.
    pub children: Vec<OutlineItem>,
    /// Whether the item is initially open (shows its children).
    pub open: bool,
    /// Text colour in DeviceRGB (default black).
    pub color: Option<[f64; 3]>,
    /// Bold text (flag bit 2).
    pub bold: bool,
    /// Italic text (flag bit 1).
    pub italic: bool,
}

impl OutlineItem {
    /// An open item with a target and no children.
    #[must_use]
    pub fn new(title: impl Into<String>, target: Target) -> Self {
        Self {
            title: title.into(),
            target: Some(target),
            children: Vec::new(),
            open: true,
            color: None,
            bold: false,
            italic: false,
        }
    }

    /// Adds a child and returns `self`.
    #[must_use]
    pub fn with_child(mut self, child: OutlineItem) -> Self {
        self.children.push(child);
        self
    }

    /// Visible descendants when open (the 12.3.3 Count procedure).
    fn visible_descendants(&self) -> i64 {
        self.children.iter().map(|c| 1 + if c.open { c.visible_descendants() } else { 0 }).sum()
    }
}

/// Writes the outline hierarchy through `add`/`reserve` and returns the
/// outline dictionary's identifier.
pub(crate) fn write_outline(
    items: &[OutlineItem],
    targets: Targets<'_>,
    reserve: &mut dyn FnMut() -> ObjectId,
    set: &mut dyn FnMut(ObjectId, Dictionary) -> Result<()>,
) -> Result<ObjectId> {
    let root = reserve();
    let mut root_dict = Dictionary::new().with("Type", Object::name("Outlines"));
    if !items.is_empty() {
        let ids = write_level(items, root, 0, targets, reserve, set)?;
        root_dict.set("First", ids[0]);
        root_dict.set("Last", ids[ids.len() - 1]);
        // Top-level items are always visible; open items add their descendants.
        let count: i64 = items.iter().map(|i| 1 + if i.open { i.visible_descendants() } else { 0 }).sum();
        root_dict.set("Count", count);
    }
    set(root, root_dict)?;
    Ok(root)
}

fn write_level(
    items: &[OutlineItem],
    parent: ObjectId,
    depth: usize,
    targets: Targets<'_>,
    reserve: &mut dyn FnMut() -> ObjectId,
    set: &mut dyn FnMut(ObjectId, Dictionary) -> Result<()>,
) -> Result<Vec<ObjectId>> {
    if depth >= MAX_OUTLINE_DEPTH {
        return Err(Error::new(ErrorKind::LimitExceeded, "the outline is nested too deeply"));
    }
    let ids: Vec<ObjectId> = items.iter().map(|_| reserve()).collect();
    for (i, item) in items.iter().enumerate() {
        let mut d = Dictionary::new().with("Title", encode_text_string(&item.title)).with("Parent", parent);
        if i > 0 {
            d.set("Prev", ids[i - 1]);
        }
        if i + 1 < ids.len() {
            d.set("Next", ids[i + 1]);
        }
        if !item.children.is_empty() {
            let kids = write_level(&item.children, ids[i], depth + 1, targets, reserve, set)?;
            d.set("First", kids[0]);
            d.set("Last", kids[kids.len() - 1]);
            let visible = item.visible_descendants();
            d.set("Count", if item.open { visible } else { -visible });
        }
        if let Some(t) = &item.target {
            let (key, value) = target_entry(t, targets)?;
            d.set(key, value);
        }
        if let Some([r, g, b]) = item.color {
            if ![r, g, b].iter().all(|v| (0.0..=1.0).contains(v)) {
                return Err(Error::new(ErrorKind::InvalidDocument, "outline colour components shall be 0.0 to 1.0"));
            }
            d.set("C", Object::Array(vec![number(r), number(g), number(b)]));
        }
        let flags = i64::from(item.italic) | (i64::from(item.bold) << 1);
        if flags != 0 {
            d.set("F", flags);
        }
        set(ids[i], d)?;
    }
    Ok(ids)
}

/// Builds a balanced name tree (7.9.6) or number tree (7.9.7) from entries
/// sorted by key, and returns the root dictionary. Leaves and intermediate
/// nodes are stored through `add`.
pub(crate) fn build_tree(
    entries: Vec<(Object, Object)>,
    number_tree: bool,
    add: &mut dyn FnMut(Dictionary) -> ObjectId,
) -> Dictionary {
    let key = if number_tree { "Nums" } else { "Names" };
    let flat = |e: &[(Object, Object)]| Object::Array(e.iter().flat_map(|(k, v)| [k.clone(), v.clone()]).collect());
    if entries.len() <= TREE_FANOUT {
        return Dictionary::new().with(key, flat(&entries));
    }
    // Leaves, then intermediate levels, each node with Limits.
    let mut level: Vec<(ObjectId, Object, Object)> = entries
        .chunks(TREE_FANOUT)
        .map(|c| {
            let (lo, hi) = (c[0].0.clone(), c[c.len() - 1].0.clone());
            let id =
                add(Dictionary::new().with(key, flat(c)).with("Limits", Object::Array(vec![lo.clone(), hi.clone()])));
            (id, lo, hi)
        })
        .collect();
    while level.len() > TREE_FANOUT {
        level = level
            .chunks(TREE_FANOUT)
            .map(|c| {
                let (lo, hi) = (c[0].1.clone(), c[c.len() - 1].2.clone());
                let kids = Object::Array(c.iter().map(|(id, _, _)| Object::Reference(*id)).collect());
                let id = add(Dictionary::new()
                    .with("Kids", kids)
                    .with("Limits", Object::Array(vec![lo.clone(), hi.clone()])));
                (id, lo, hi)
            })
            .collect();
    }
    Dictionary::new().with("Kids", Object::Array(level.into_iter().map(|(id, _, _)| Object::Reference(id)).collect()))
}

/// Numbering style of a page label range (Table 161).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelStyle {
    /// `D`: decimal Arabic numerals.
    Decimal,
    /// `R`: uppercase Roman numerals.
    UpperRoman,
    /// `r`: lowercase Roman numerals.
    LowerRoman,
    /// `A`: uppercase letters.
    UpperLetters,
    /// `a`: lowercase letters.
    LowerLetters,
}

impl LabelStyle {
    fn name(self) -> &'static str {
        match self {
            Self::Decimal => "D",
            Self::UpperRoman => "R",
            Self::LowerRoman => "r",
            Self::UpperLetters => "A",
            Self::LowerLetters => "a",
        }
    }

    fn from_name(n: &[u8]) -> Option<Self> {
        match n {
            b"D" => Some(Self::Decimal),
            b"R" => Some(Self::UpperRoman),
            b"r" => Some(Self::LowerRoman),
            b"A" => Some(Self::UpperLetters),
            b"a" => Some(Self::LowerLetters),
            _ => None,
        }
    }

    /// Formats `n` (>= 1) in this style.
    #[must_use]
    pub fn format(self, n: u32) -> String {
        match self {
            // There are no letters for zero, as in Roman numerals.
            Self::UpperLetters | Self::LowerLetters if n == 0 => String::new(),
            Self::Decimal => n.to_string(),
            Self::UpperRoman => roman(n),
            Self::LowerRoman => roman(n).to_lowercase(),
            // A..Z, then AA..ZZ, AAA..ZZZ (the letter repeated).
            Self::UpperLetters | Self::LowerLetters => {
                let base = if self == Self::UpperLetters { b'A' } else { b'a' };
                let letter = char::from(base + ((n - 1) % 26) as u8);
                std::iter::repeat_n(letter, ((n - 1) / 26 + 1) as usize).collect()
            }
        }
    }
}

fn roman(mut n: u32) -> String {
    const TABLE: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut s = String::new();
    for &(v, r) in &TABLE {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

/// A page labelling range (Table 161).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageLabel {
    /// Numbering style; `None` means prefix only.
    pub style: Option<LabelStyle>,
    /// Label prefix.
    pub prefix: Option<String>,
    /// First number of the range (>= 1, default 1).
    pub start: u32,
}

/// Upper bound on the length of all page labels of a document together.
const MAX_LABELS: usize = 1 << 26;

impl PageLabel {
    /// The label dictionary.
    pub(crate) fn to_dictionary(&self) -> Result<Dictionary> {
        if self.start < 1 {
            return Err(Error::new(ErrorKind::InvalidDocument, "page label St shall be at least 1 (Table 161)"));
        }
        // Type is optional (Table 161) and omitted: some readers mistake the
        // name /PageLabel for a /P (prefix) entry.
        let mut d = Dictionary::new();
        if let Some(s) = self.style {
            d.set("S", Object::name(s.name()));
        }
        if let Some(p) = &self.prefix {
            d.set("P", encode_text_string(p));
        }
        if self.start != 1 {
            d.set("St", self.start);
        }
        Ok(d)
    }

    /// The label of the `offset`-th page (0-based) in this range.
    #[must_use]
    pub fn label(&self, offset: u32) -> String {
        let mut s = self.prefix.clone().unwrap_or_default();
        if let Some(style) = self.style {
            s.push_str(&style.format(self.start.saturating_add(offset)));
        }
        s
    }

    /// About how many bytes the label of a page has: letters and Roman
    /// numerals of large numbers are very long.
    fn length(&self, offset: u32) -> usize {
        let number = self.start.saturating_add(offset) as usize;
        let digits = match self.style {
            None => 0,
            Some(LabelStyle::Decimal) => 10,
            Some(LabelStyle::UpperRoman | LabelStyle::LowerRoman) => number / 1000 + 12,
            Some(LabelStyle::UpperLetters | LabelStyle::LowerLetters) => number / 26 + 1,
        };
        digits + self.prefix.as_ref().map_or(0, String::len)
    }

    pub(crate) fn from_dictionary(file: &PdfFile<'_>, d: &Dictionary) -> Result<Self> {
        let style = match d.get_name("S") {
            None => None,
            Some(n) => Some(
                LabelStyle::from_name(n.as_bytes())
                    .ok_or_else(|| Error::new(ErrorKind::InvalidDocument, format!("unknown page label style {n:?}")))?,
            ),
        };
        let prefix = match d.get("P").map(|p| file.resolve(p)).transpose()? {
            Some(Object::String(s)) => Some(telchar_syntax::read_text_string(s.as_bytes())),
            _ => None,
        };
        let start = match d.get("St") {
            None => 1,
            Some(o) => o
                .as_integer()
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v >= 1)
                .ok_or_else(|| Error::new(ErrorKind::InvalidDocument, "page label St shall be an integer >= 1"))?,
        };
        Ok(Self { style, prefix, start })
    }
}

/// Reads all key/value pairs of a name or number tree in order, checking
/// that the keys are sorted (7.9.6, 7.9.7). Iterative, cycle-checked.
///
/// Errors in the entries that only speed up the search, such as `Limits`, and
/// keys in a wrong order do not prevent reading: names are in the order of the
/// file then, and numbers are sorted. A number repeated with another value is
/// an error. [`Document::check`](crate::Document::check) reports them.
pub fn read_tree(file: &PdfFile<'_>, root: &Object, number_tree: bool) -> Result<Vec<(Object, Object)>> {
    walk_tree(file, root, number_tree, &mut |_| {})
}

/// [`read_tree`] with reports of errors that do not prevent reading.
pub(crate) fn walk_tree(
    file: &PdfFile<'_>,
    root: &Object,
    number_tree: bool,
    report: &mut dyn FnMut(String),
) -> Result<Vec<(Object, Object)>> {
    let mut out = walk_unsorted(file, root, number_tree, report)?;
    let bad = |m: &str| Error::new(ErrorKind::InvalidDocument, m);
    // Keys sorted ascending: bytes for name trees, integers for number trees.
    for w in out.windows(2) {
        let ordered = match (&w[0].0, &w[1].0) {
            (Object::Integer(a), Object::Integer(b)) if number_tree => a < b,
            (Object::String(a), Object::String(b)) if !number_tree => a.as_bytes() < b.as_bytes(),
            _ => return Err(bad("tree keys have the wrong type")),
        };
        if ordered {
            continue;
        }
        let message = "tree keys shall be sorted and unique";
        report(message.into());
        if number_tree {
            // Each number still means one thing unless it is repeated with
            // another value, which could give pages or elements what is not
            // theirs.
            out.sort_by_key(|(key, _)| key.as_integer());
            out.dedup();
            if out.windows(2).any(|w| w[0].0 == w[1].0) {
                return Err(bad(message));
            }
        }
        break;
    }
    Ok(out)
}

/// The entries of a tree whose keys can be in a wrong order or repeated, as
/// some programs write them, in the order of the file.
pub(crate) fn walk_unsorted(
    file: &PdfFile<'_>,
    root: &Object,
    number_tree: bool,
    report: &mut dyn FnMut(String),
) -> Result<Vec<(Object, Object)>> {
    enum Step {
        Node(Object, bool),
        /// The limits of a node whose first entry has the given index.
        Limits(String, Option<Object>, usize),
    }
    let key = if number_tree { "Nums" } else { "Names" };
    let bad = |m: String| Error::new(ErrorKind::InvalidDocument, m);
    let mut out: Vec<(Object, Object)> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![Step::Node(root.clone(), true)];
    while let Some(step) = stack.pop() {
        let (node, is_root) = match step {
            Step::Node(node, is_root) => (node, is_root),
            Step::Limits(name, limits, start) => {
                let (Some(first), Some(last)) = (out.get(start), out.last()) else {
                    report(format!("{name} has no entries"));
                    continue;
                };
                match limits.map(|l| file.resolve(&l)).transpose()? {
                    None => report(format!("{name} shall have Limits")),
                    Some(Object::Array(limits)) if limits.len() == 2 => {
                        if file.resolve(&limits[0])? != first.0 || file.resolve(&limits[1])? != last.0 {
                            report(format!("Limits of {name} are not its least and greatest keys"));
                        }
                    }
                    Some(_) => report(format!("Limits of {name} shall be an array of two keys")),
                }
                continue;
            }
        };
        if let Object::Reference(id) = node
            && !seen.insert(id)
        {
            return Err(bad(format!("tree node {id} appears twice")));
        }
        let Object::Dictionary(d) = file.resolve(&node)? else {
            return Err(bad("tree nodes shall be dictionaries".into()));
        };
        if is_root {
            if d.contains_key("Limits") {
                report("the root of a name or number tree shall not have Limits".into());
            }
        } else {
            let name = node.as_reference().map_or_else(|| "a direct node".to_owned(), |id| format!("node {id}"));
            if node.as_reference().is_none() {
                report("Kids shall be an array of indirect references".into());
            }
            stack.push(Step::Limits(name, d.get("Limits").cloned(), out.len()));
        }
        match (d.get(key), d.get("Kids")) {
            (Some(pairs), None) => {
                let Object::Array(pairs) = file.resolve(pairs)? else {
                    return Err(bad(format!("{key} shall be an array")));
                };
                if pairs.len() % 2 != 0 {
                    return Err(bad(format!("{key} shall contain key/value pairs")));
                }
                for pair in pairs.chunks(2) {
                    out.push((file.resolve(&pair[0])?, pair[1].clone()));
                }
            }
            (None, Some(kids)) => {
                let Object::Array(kids) = file.resolve(kids)? else { return Err(bad("Kids shall be an array".into())) };
                stack.extend(kids.into_iter().rev().map(|k| Step::Node(k, false)));
            }
            (None, None) if !number_tree => report(format!("a tree node has neither {key} nor Kids")),
            _ => return Err(bad(format!("a tree node shall have exactly one of {key} and Kids"))),
        }
    }
    Ok(out)
}

/// Computes the label of every page from a `PageLabels` number tree.
pub fn page_labels(file: &PdfFile<'_>, tree: &Object, page_count: usize) -> Result<Vec<String>> {
    let entries = read_tree(file, tree, true)?;
    if entries.first().and_then(|(k, _)| k.as_integer()) != Some(0) {
        return Err(Error::new(ErrorKind::InvalidDocument, "PageLabels shall include page index 0 (12.4.2)"));
    }
    let ranges: Vec<(usize, PageLabel)> = entries
        .iter()
        .map(|(k, v)| {
            let start = k.as_integer().and_then(|i| usize::try_from(i).ok()).unwrap_or(0);
            let Object::Dictionary(d) = file.resolve(v)? else {
                return Err(Error::new(ErrorKind::InvalidDocument, "page label values shall be dictionaries"));
            };
            Ok((start, PageLabel::from_dictionary(file, &d)?))
        })
        .collect::<Result<_>>()?;
    let mut length = 0;
    (0..page_count)
        .map(|i| {
            // The ranges are sorted.
            let range = ranges.partition_point(|(start, _)| *start <= i).checked_sub(1).and_then(|r| ranges.get(r));
            let Some((start, label)) = range else { return Ok(String::new()) };
            let offset = u32::try_from(i - start).unwrap_or(u32::MAX);
            length += label.length(offset);
            if length > MAX_LABELS {
                return Err(Error::new(ErrorKind::LimitExceeded, "the page labels are too long"));
            }
            Ok(label.label(offset))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_styles_table_161() {
        assert_eq!(LabelStyle::LowerRoman.format(4), "iv");
        assert_eq!(LabelStyle::UpperRoman.format(1994), "MCMXCIV");
        assert_eq!(LabelStyle::UpperLetters.format(1), "A");
        assert_eq!(LabelStyle::UpperLetters.format(26), "Z");
        assert_eq!(LabelStyle::UpperLetters.format(27), "AA");
        assert_eq!(LabelStyle::LowerLetters.format(53), "aaa");
        let appendix = PageLabel { style: Some(LabelStyle::Decimal), prefix: Some("A-".into()), start: 8 };
        assert_eq!(appendix.label(0), "A-8");
        assert_eq!(appendix.label(1), "A-9");
        let contents = PageLabel { style: None, prefix: Some("Contents".into()), start: 1 };
        assert_eq!(contents.label(5), "Contents");
    }

    #[test]
    fn uri_encoding() {
        assert_eq!(uri_ascii("https://example.org/a?b=c"), b"https://example.org/a?b=c");
        assert_eq!(uri_ascii("https://example.org/Grüße x"), b"https://example.org/Gr%C3%BC%C3%9Fe%20x");
    }

    #[test]
    fn outline_counts_12_3_3() {
        let leaf = |t: &str| OutlineItem::new(t, Target::Named(t.into()));
        let mut closed = leaf("closed").with_child(leaf("a")).with_child(leaf("b"));
        closed.open = false;
        let open = leaf("open").with_child(leaf("x")).with_child(closed);
        // open: x, closed (its children hidden) = 2.
        assert_eq!(open.visible_descendants(), 2);
    }

    #[test]
    fn destination_arrays() {
        let p = ObjectId::new(3, 0).unwrap();
        let d = Destination { page: 0, view: View::Xyz { left: Some(0.0), top: Some(792.0), zoom: None } };
        assert_eq!(
            d.to_object(p),
            Object::Array(vec![p.into(), Object::name("XYZ"), 0.into(), 792.into(), Object::Null])
        );
        let d = Destination { page: 0, view: View::FitR(Rect::new(1.0, 2.0, 3.0, 4.0)) };
        assert_eq!(d.to_object(p).as_array().unwrap().len(), 6);
    }
}
