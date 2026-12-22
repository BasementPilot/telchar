//! Finding and checking the actions of an existing document (ISO 32000-2
//! 12.6). Nothing is ever executed.

use crate::form::SubmitOptions;
use crate::navigation::read_tree;
use crate::reader::{Document, PageInfo};
use crate::tags::Push;
use std::collections::BTreeSet;
use telchar_file::Version;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result, decode_text_string};

/// Upper bound on the actions of one sequence, against malicious files.
const MAX_SEQUENCE: usize = 10_000;
/// Upper bound on the number of actions of a document, besides a few for each
/// of its objects: places can share the same long sequence.
const MAX_ACTIONS: usize = 200_000;
const ACTIONS_PER_OBJECT: usize = 4;

/// What triggers an action.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ActionPlace {
    /// Opening the document (`OpenAction`).
    Open,
    /// Opening the document: an ECMAScript program with this name.
    Script(String),
    /// An event of the document, with its key in Table 200.
    Document(String),
    /// An event of a page, with its key in Table 198.
    Page {
        /// The index of the page.
        page: usize,
        /// The key.
        event: String,
    },
    /// Going to another state of a page in a presentation (12.4.4.2).
    Step {
        /// The index of the page.
        page: usize,
        /// Whether the user goes forward.
        forward: bool,
    },
    /// An annotation.
    Annotation {
        /// The index of the page.
        page: usize,
        /// The index of the annotation on the page.
        index: usize,
        /// The key of the event in Table 197, or in Table 199 if the
        /// annotation is also a form field; `None` when the annotation is
        /// activated.
        event: Option<String>,
    },
    /// An event of a form field, with its key in Table 199.
    Field {
        /// The fully qualified name.
        name: String,
        /// The key.
        event: String,
    },
    /// An item of the document outline.
    OutlineItem(ObjectId),
}

impl std::fmt::Display for ActionPlace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open => write!(f, "OpenAction"),
            Self::Script(name) => write!(f, "script {name:?}"),
            Self::Document(event) => write!(f, "document event {event}"),
            Self::Page { page, event } => write!(f, "event {event} of page index {page}"),
            Self::Step { page, .. } => write!(f, "presentation step of page index {page}"),
            Self::Annotation { page, index, event: None } => write!(f, "annotation {index} of page index {page}"),
            Self::Annotation { page, index, event: Some(event) } => {
                write!(f, "event {event} of annotation {index} of page index {page}")
            }
            Self::Field { name, event } => write!(f, "event {event} of field {name:?}"),
            Self::OutlineItem(id) => write!(f, "outline item {id}"),
        }
    }
}

/// An action of a document. The actions of a sequence (`Next`) follow each
/// other and have the same place.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionInfo {
    /// What triggers it.
    pub place: ActionPlace,
    /// The action type (`S`, Table 201), for example `URI` or `JavaScript`.
    pub kind: String,
    /// The action dictionary.
    pub dict: Dictionary,
}

impl ActionInfo {
    /// The program of an ECMAScript action.
    pub fn script(&self, doc: &Document<'_>) -> Result<Option<String>> {
        if self.kind != "JavaScript" {
            return Ok(None);
        }
        let Some(script) = self.dict.get("JS") else { return Ok(None) };
        let data = match (script.as_reference(), doc.file().resolve(script)) {
            (_, Ok(Object::String(text))) => text.as_bytes().to_vec(),
            (Some(id), _) => stream_data(doc, id)?,
            _ => return Ok(None),
        };
        Ok(Some(decode_text_string(&data)?.text))
    }
}

/// The clauses of the action types and the entries that they require.
const TYPES: [(&str, &str, &[&str]); 20] = [
    ("GoTo", "12.6.4.2", &["D"]),
    ("GoToR", "12.6.4.3", &["F", "D"]),
    ("GoToE", "12.6.4.4", &["D"]),
    ("GoToDp", "12.6.4.5", &["Dp"]),
    ("Launch", "12.6.4.6", &[]),
    ("Thread", "12.6.4.7", &["D"]),
    ("URI", "12.6.4.8", &["URI"]),
    ("Sound", "12.6.4.9", &["Sound"]),
    ("Movie", "12.6.4.10", &[]),
    ("Hide", "12.6.4.11", &["T"]),
    ("Named", "12.6.4.12", &["N"]),
    ("SetOCGState", "12.6.4.13", &["State"]),
    ("Rendition", "12.6.4.14", &[]),
    ("Trans", "12.6.4.15", &["Trans"]),
    ("GoTo3DView", "12.6.4.16", &["TA", "V"]),
    ("JavaScript", "12.6.4.17", &["JS"]),
    ("RichMediaExecute", "12.6.4.18", &["TA", "CMD"]),
    ("SubmitForm", "12.7.6.2", &["F"]),
    ("ResetForm", "12.7.6.3", &[]),
    ("ImportData", "12.7.6.4", &["F"]),
];

fn stream_data(doc: &Document<'_>, id: ObjectId) -> Result<Vec<u8>> {
    match doc.file().get(id)? {
        Some(IndirectBody::Stream(stream)) => doc.stream_data(&stream),
        _ => Err(crate::structure::err(format!("object {id} is not a stream"))),
    }
}

fn text(name: &Name) -> String {
    String::from_utf8_lossy(name.as_bytes()).into_owned()
}

struct Walker<'w, 'p, 'd> {
    doc: &'w Document<'d>,
    out: Vec<ActionInfo>,
    /// How many actions there can be in `out`.
    most: usize,
    /// Whether there are more actions than that.
    too_many: bool,
    push: &'w mut Push<'p>,
}

impl Walker<'_, '_, '_> {
    fn dictionary(&mut self, object: Option<&Object>, what: &str) -> Option<Dictionary> {
        match self.doc.file().resolve(object?) {
            Ok(Object::Dictionary(d)) => Some(d),
            Ok(Object::Null) => None,
            Ok(_) => {
                (self.push)("12.6.3", format!("{what} shall be a dictionary"));
                None
            }
            Err(e) => {
                (self.push)("12.6.3", format!("{what}: {e}"));
                None
            }
        }
    }

    /// Adds an action and those that follow it, in the order in which they
    /// run.
    fn action(&mut self, object: &Object, place: &ActionPlace) {
        let mut seen = BTreeSet::new();
        let mut stack = vec![object.clone()];
        let mut count = 0;
        while let Some(object) = stack.pop() {
            if self.out.len() >= self.most {
                if !std::mem::replace(&mut self.too_many, true) {
                    (self.push)("12.6.2", "the document has too many actions to look at all of them".into());
                }
                return;
            }
            if let Object::Reference(id) = object
                && !seen.insert(id)
            {
                (self.push)("12.6.2", format!("{place}: the action {id} occurs twice in a sequence"));
                continue;
            }
            count += 1;
            if count > MAX_SEQUENCE {
                (self.push)("12.6.2", format!("{place}: the sequence of actions is too long"));
                return;
            }
            let dict = match self.doc.file().resolve(&object) {
                Ok(Object::Dictionary(dict)) => dict,
                Ok(_) => {
                    (self.push)("12.6.2", format!("{place}: an action shall be a dictionary"));
                    continue;
                }
                Err(e) => {
                    (self.push)("12.6.2", format!("{place}: {e}"));
                    continue;
                }
            };
            match dict.get("Next") {
                None => {}
                Some(next) => match self.doc.file().resolve(next) {
                    Ok(Object::Array(items)) => stack.extend(items.into_iter().rev()),
                    _ => stack.push(next.clone()),
                },
            }
            self.check(&dict, place);
            let kind = dict.get_name("S").map(text).unwrap_or_default();
            self.out.push(ActionInfo { place: place.clone(), kind, dict });
        }
    }

    fn check(&mut self, dict: &Dictionary, place: &ActionPlace) {
        let Some(kind) = dict.get_name("S") else {
            (self.push)("12.6.2", format!("{place}: an action shall have a type S (Table 196)"));
            return;
        };
        if dict.contains_key("Type") && !dict.has_type("Action") {
            (self.push)("12.6.2", format!("{place}: the Type of an action shall be Action (Table 196)"));
        }
        let Some((name, clause, required)) = TYPES.iter().find(|(name, ..)| kind == name) else {
            (self.push)("12.6.4.1", format!("{place}: unknown action type {} (Table 201)", text(kind)));
            return;
        };
        for key in *required {
            if matches!(dict.get(key), None | Some(Object::Null)) {
                (self.push)(clause, format!("{place}: a {name} action shall have the entry {key}"));
                return;
            }
        }
        for message in self.problems(name, dict) {
            (self.push)(clause, format!("{place}: {message}"));
        }
        if matches!(*name, "Sound" | "Movie") && self.doc.version() >= Version::PDF_2_0 {
            (self.push)(clause, format!("{place}: {name} actions are deprecated in PDF 2.0 (Table 201)"));
        }
    }

    /// The rules of the entries that an action has.
    fn problems(&self, name: &str, dict: &Dictionary) -> Vec<&'static str> {
        let file = self.doc.file();
        let value = |key: &str| dict.get(key).and_then(|o| file.resolve(o).ok()).unwrap_or(Object::Null);
        let page = || value("D").as_array().and_then(|a| a.first()).cloned();
        let mut out = Vec::new();
        match name {
            "GoTo" if page().is_some_and(|page| page.as_reference().is_none()) => {
                out.push("the page of a destination in this document shall be a reference (12.3.2.2)");
            }
            "GoToR" if page().is_some_and(|page| page.as_integer().is_none_or(|p| p < 0)) => {
                out.push("the page of a destination in another file shall be a number (Table 203)");
            }
            "GoToE" => {
                let mut target = value("T");
                if target == Object::Null && value("F") == Object::Null {
                    out.push("a GoToE action shall have F or T (Table 204)");
                }
                let mut steps = 0;
                while let Object::Dictionary(d) = &target {
                    let child = d.get_name("R").is_some_and(|r| *r == "C");
                    if !child && !d.get_name("R").is_some_and(|r| *r == "P") {
                        out.push("R of a target shall be P or C (Table 205)");
                    }
                    let by_name = d.contains_key("N");
                    let by_annotation = d.contains_key("P") && d.contains_key("A");
                    if child && by_name == by_annotation || !child && (by_name || by_annotation) {
                        out.push("a child shall be named by N or by P and A, and a parent by neither (Table 205)");
                    }
                    steps += 1;
                    if steps > 64 {
                        return vec!["the path to an embedded file does not end (12.6.4.4)"];
                    }
                    let next = d.get("T").and_then(|o| file.resolve(o).ok()).unwrap_or(Object::Null);
                    target = next;
                }
            }
            "GoToDp" => {
                let part = dict.get_reference("Dp").and_then(|id| file.get_dictionary(id).ok());
                if !part.is_some_and(|d| d.contains_key("Start")) {
                    out.push("Dp shall refer to a document part that has pages (Table 206)");
                }
            }
            "Launch" if !["F", "Win", "Mac", "Unix"].iter().any(|key| dict.contains_key(key)) => {
                out.push("a Launch action shall have the entry F (Table 207)");
            }
            "URI" if !matches!(value("URI"), Object::String(s) if s.as_bytes().is_ascii()) => {
                out.push("the URI shall be an ASCII string (Table 210)");
            }
            "Launch" => {
                let windows = value("Win");
                let has_file =
                    |d: &Dictionary| matches!(d.get("F").map(|o| file.resolve(o)), Some(Ok(Object::String(_))));
                if windows != Object::Null && !windows.as_dictionary().is_some_and(has_file) {
                    out.push("Win shall be a dictionary with a string F (Table 208)");
                }
                if self.doc.version() >= Version::PDF_2_0
                    && ["Win", "Mac", "Unix"].iter().any(|key| dict.contains_key(key))
                {
                    out.push("Win, Mac and Unix are deprecated in PDF 2.0 (Table 207)");
                }
            }
            "SubmitForm" => {
                let flags = value("Flags").as_integer().unwrap_or(0);
                let has = |bit: u32| flags & (1 << (bit - 1)) != 0;
                let (html, xfdf, pdf) = (has(3), has(6), has(9));
                if flags < 0 || flags & !0x2FFF != 0 {
                    out.push("the undefined flags of a SubmitForm action shall be 0 (12.7.6.2)");
                }
                if !pdf && !html && (has(4) || has(5)) {
                    out.push("the flags GetMethod and SubmitCoordinates require ExportFormat (Table 240)");
                }
                if !pdf && (html || xfdf) && flags & SubmitOptions::FDF_ONLY != 0 {
                    out.push("IncludeAppendSaves, IncludeAnnotations, ExclNonUserAnnots, ExclFKey and EmbedForm are for FDF only (Table 240)");
                }
                if has(11) && !has(8) {
                    out.push("the flag ExclNonUserAnnots requires IncludeAnnotations (Table 240)");
                }
            }
            "Named" if value("N").as_name().is_none() => out.push("N shall be a name (Table 216)"),
            "SetOCGState" => {
                // The number of layers since the last name.
                let mut layers = None;
                let state = value("State");
                let valid = state.as_array().unwrap_or_default().iter().all(|item| {
                    let follows = match (item, layers) {
                        (Object::Name(n), None | Some(1..)) if *n == "ON" || *n == "OFF" || *n == "Toggle" => 0usize,
                        // Null stands for a layer that was deleted.
                        (Object::Reference(_) | Object::Null, Some(n)) => n + 1,
                        _ => return false,
                    };
                    layers = Some(follows);
                    true
                });
                if !valid || matches!(layers, None | Some(0)) {
                    out.push("State shall consist of ON, OFF or Toggle, each followed by layers (Table 217)");
                }
            }
            "Trans" => match value("Trans") {
                Object::Dictionary(d) => out.extend(crate::presentation_check::transition_rules(&d).err()),
                _ => out.push("Trans shall be a transition dictionary (Table 219)"),
            },
            "JavaScript" if !matches!(value("JS"), Object::String(_)) => {
                let stream = dict.get_reference("JS").is_some_and(|id| stream_data(self.doc, id).is_ok());
                if !stream {
                    out.push("JS shall be a text string or stream (Table 221)");
                }
            }
            _ => {}
        }
        out
    }

    /// Adds the actions of an additional-actions dictionary.
    fn events(&mut self, owner: &Dictionary, keys: &[&str], place: impl Fn(String) -> ActionPlace) {
        let Some(events) = self.dictionary(owner.get("AA"), "AA") else { return };
        for (key, action) in events.iter() {
            let place = place(text(key));
            if !keys.iter().any(|k| key == k) {
                (self.push)("12.6.3", format!("{place}: this event does not exist"));
            }
            let first = self.out.len();
            self.action(action, &place);
            // Events of documents and fields run scripts only.
            let scripts = match place {
                ActionPlace::Document(_) | ActionPlace::Field { .. } => true,
                ActionPlace::Annotation { .. } => FIELD_EVENTS.iter().any(|k| key == k),
                _ => false,
            };
            if scripts && self.out.get(first).is_some_and(|a| a.kind != "JavaScript") {
                (self.push)("12.6.3", format!("{place}: the action shall be an ECMAScript action"));
            }
        }
    }

    /// The navigation nodes of a page (12.4.4.2).
    fn steps(&mut self, page: usize, info: &PageInfo) {
        let mut next = info.dict.get("PresSteps").cloned();
        let mut previous: Option<ObjectId> = None;
        let mut seen = BTreeSet::new();
        while let Some(object) = next {
            let id = object.as_reference();
            // A node that others refer to is an indirect object.
            if !id.is_some_and(|id| seen.insert(id)) && (id.is_some() || previous.is_some()) {
                (self.push)("12.4.4.2", format!("the steps of page index {page} are no list (Table 165)"));
                return;
            }
            let Ok(Object::Dictionary(node)) = self.doc.file().resolve(&object) else {
                (self.push)("12.4.4.2", format!("a step of page index {page} shall be a dictionary (Table 165)"));
                return;
            };
            if node.get_reference("Prev") != previous {
                (self.push)("12.4.4.2", format!("Prev of a step of page index {page} is wrong (Table 165)"));
            }
            for (key, forward) in [("NA", true), ("PA", false)] {
                if let Some(action) = node.get(key) {
                    self.action(action, &ActionPlace::Step { page, forward });
                }
            }
            if id.is_none() {
                return;
            }
            previous = id;
            next = node.get("Next").cloned();
        }
    }
}

const FIELD_EVENTS: [&str; 4] = ["K", "F", "V", "C"];
/// The events of a widget, which can be a field at the same time.
const WIDGET_EVENTS: [&str; 14] = ["E", "X", "D", "U", "PO", "PC", "PV", "PI", "Fo", "Bl", "K", "F", "V", "C"];
/// The number of those that other annotations have as well (Table 197).
const COMMON_EVENTS: usize = 8;

impl Document<'_> {
    /// All actions of the document, in the order: opening, scripts, events,
    /// pages, form fields, outline. Damaged actions are skipped; see
    /// [`Document::check`] for them.
    ///
    /// This shows, for example, whether a document runs programs
    /// (`JavaScript`, `Launch`) or sends data (`SubmitForm`, `URI`).
    pub fn actions(&self) -> Result<Vec<ActionInfo>> {
        let pages = self.pages()?;
        let (actions, too_many) = self.find_actions(&pages, &mut |_, _| {});
        if too_many {
            return Err(Error::new(ErrorKind::LimitExceeded, "the document has too many actions"));
        }
        Ok(actions)
    }

    pub(crate) fn check_actions(&self, pages: &[PageInfo], push: &mut Push<'_>) {
        self.find_actions(pages, push);
    }

    fn find_actions(&self, pages: &[PageInfo], push: &mut Push<'_>) -> (Vec<ActionInfo>, bool) {
        let file = self.file();
        let catalog = self.catalog();
        let most = MAX_ACTIONS + ACTIONS_PER_OBJECT * self.file().xref().len();
        let mut walker = Walker { doc: self, out: Vec::new(), most, too_many: false, push };
        if let Some(open) = catalog.get("OpenAction") {
            match file.resolve(open) {
                Ok(Object::Array(_) | Object::Null) => {}
                Ok(Object::Dictionary(_)) => walker.action(open, &ActionPlace::Open),
                _ => (walker.push)("7.7.2", "OpenAction shall be an array or an action dictionary (Table 29)".into()),
            }
        }
        if let Some(names) = walker.dictionary(catalog.get("Names"), "Names")
            && let Some(tree) = names.get("JavaScript")
        {
            match read_tree(file, tree, false) {
                Ok(scripts) => {
                    for (name, action) in scripts {
                        let name = match name {
                            Object::String(s) => decode_text_string(s.as_bytes()).map(|t| t.text).unwrap_or_default(),
                            _ => String::new(),
                        };
                        walker.action(&action, &ActionPlace::Script(name));
                    }
                }
                Err(e) => (walker.push)("7.9.6", format!("JavaScript: {e}")),
            }
        }
        walker.events(catalog, &["WC", "WS", "DS", "WP", "DP"], ActionPlace::Document);
        let mut seen = BTreeSet::new();
        for (page, info) in pages.iter().enumerate() {
            walker.events(&info.dict, &["O", "C"], |event| ActionPlace::Page { page, event });
            walker.steps(page, info);
            let annotations = info.dict.get("Annots").and_then(|o| file.resolve(o).ok()).unwrap_or(Object::Null);
            for (index, object) in annotations.as_array().unwrap_or_default().iter().enumerate() {
                let Ok(Object::Dictionary(d)) = file.resolve(object) else { continue };
                seen.extend(object.as_reference());
                if let Some(action) = d.get("A") {
                    walker.action(action, &ActionPlace::Annotation { page, index, event: None });
                }
                let is_widget = d.get_name("Subtype").is_some_and(|s| *s == "Widget");
                let events = if is_widget { &WIDGET_EVENTS[..] } else { &WIDGET_EVENTS[..COMMON_EVENTS] };
                walker.events(&d, events, |event| ActionPlace::Annotation { page, index, event: Some(event) });
            }
        }
        // Damaged fields are reported elsewhere.
        for field in self.form_fields().unwrap_or_default() {
            if !seen.contains(&field.id) {
                walker
                    .events(&field.dict, &FIELD_EVENTS, |event| ActionPlace::Field { name: field.name.clone(), event });
            }
        }
        let mut items = self.outline().unwrap_or_default();
        items.reverse();
        while let Some(item) = items.pop() {
            if let Ok(d) = file.get_dictionary(item.id)
                && let Some(action) = d.get("A")
            {
                walker.action(action, &ActionPlace::OutlineItem(item.id));
            }
            items.extend(item.children.into_iter().rev());
        }
        (walker.out, walker.too_many)
    }
}
