//! Actions (ISO 32000-2 12.6, 12.7.6) and the events that trigger them
//! (12.6.3). Reading them is in [`crate::action_reader`].
//!
//! ```
//! use telchar_document::{Action, DocumentBuilder, NamedAction, PageBuilder, PageEvent, Rect, Target};
//!
//! let mut doc = DocumentBuilder::new();
//! let mut page = PageBuilder::new(Rect::a5());
//! page.add_link(Rect::new(50.0, 50.0, 90.0, 70.0), Action::Named(NamedAction::NextPage).into());
//! page.on(PageEvent::Open, Action::Script("app.beep();".into()));
//! doc.add_page(page).unwrap();
//! doc.set_open_action(Target::Uri("https://example.org/".into()));
//! let bytes = doc.finish().unwrap();
//!
//! let read = telchar_document::Document::open(&bytes).unwrap();
//! let kinds: Vec<String> = read.actions().unwrap().into_iter().map(|a| a.kind).collect();
//! assert_eq!(kinds, ["URI", "JavaScript", "Named"]);
//! ```

use crate::annotation::AnnotationId;
use crate::artwork::ViewList;
use crate::attachment::FileId;
use crate::fields::LockedFields as FieldSelection;
use crate::form::{SubmitFormat, SubmitOptions};
use crate::media::{RenditionAction, RenditionId};
use crate::navigation::{Destination, Target, Targets, target_entry, uri_ascii};
use crate::optional::LayerId;
use crate::part::PartId;
use crate::presentation::{ArticleId, Transition};
use crate::rich_media::RichMediaCommand;
use crate::structure::err;
use crate::view3d::ViewTarget;
use std::collections::{BTreeMap, BTreeSet};
use telchar_syntax::{Dictionary, Object, ObjectId, PdfString, Result, encode_text_string};

/// Something that happens when a link, a button or an outline item is
/// activated, or when an event occurs.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Action {
    /// Goes to a place in this document (12.6.4.2) or opens a URI (12.6.4.8).
    Go(Target),
    /// Opens a URI with the position of the mouse in the annotation appended,
    /// as `?x,y` (`IsMap`, Table 210). Only for links and other annotations.
    UriWithPosition(String),
    /// Goes to a place in another PDF file (12.6.4.3), which is not embedded.
    GoRemote {
        /// The file, from [`AttachedFile::external`](crate::AttachedFile::external)
        /// or [`AttachedFile::url`](crate::AttachedFile::url).
        file: FileId,
        /// The place.
        destination: RemoteDestination,
        /// Whether to open a new window; `None` leaves that to the viewer.
        new_window: Option<bool>,
    },
    /// Goes to a place in a PDF file that is embedded in this one, or that
    /// this one is embedded in (12.6.4.4).
    GoEmbedded {
        /// Where the path starts; `None` for this document.
        file: Option<FileId>,
        /// How to get from there to the file.
        path: Vec<EmbeddedStep>,
        /// The place. Structure elements are not possible here.
        destination: RemoteDestination,
        /// Whether to open a new window; `None` leaves that to the viewer.
        new_window: Option<bool>,
    },
    /// Goes to the first page of a document part (12.6.4.5), which shall not
    /// be a group. Acrobat Reader does not know this action; links to pages
    /// work everywhere.
    GoPart(PartId),
    /// Starts a program or opens a file (12.6.4.6). Most viewers ask first or
    /// refuse.
    Launch {
        /// The program or file.
        file: FileId,
        /// Whether to open a new window for a PDF file.
        new_window: Option<bool>,
    },
    /// Goes to an article of this document (12.6.4.7).
    Article {
        /// The article.
        article: ArticleId,
        /// The index of the part; `None` for the first.
        part: Option<usize>,
    },
    /// Goes to an article of another file (12.6.4.7).
    RemoteArticle {
        /// The file.
        file: FileId,
        /// The article.
        article: RemoteArticle,
        /// The index of the part; `None` for the first.
        part: Option<usize>,
    },
    /// Hides or shows annotations (12.6.4.11).
    Hide {
        /// Annotations and the widgets of form fields.
        targets: Vec<HideTarget>,
        /// Whether to hide them, not to show them.
        hide: bool,
    },
    /// Turns the page (12.6.4.12).
    Named(NamedAction),
    /// Switches layers (12.6.4.13), in this order.
    SetLayers {
        /// The changes.
        changes: Vec<LayerChange>,
        /// Whether layers that are alternatives to one that is switched on
        /// are switched off.
        keep_alternatives: bool,
    },
    /// Shows the effect of the preceding actions of a sequence with a
    /// transition (12.6.4.15).
    Transition(Transition),
    /// Runs an ECMAScript program (12.6.4.17).
    Script(EcmaScript),
    /// Sets fields to their default values (12.7.6.3).
    Reset(FieldSelection),
    /// Sends the values of fields to a server (12.7.6.2).
    Submit {
        /// The address of the script on the server.
        url: String,
        /// The fields.
        fields: FieldSelection,
        /// The format of the data.
        format: SubmitFormat,
        /// What else is sent, and how.
        options: SubmitOptions,
    },
    /// Reads values of form fields from an FDF or XFDF file (12.7.6.4).
    ImportData(FileId),
    /// Plays or stops a rendition in a screen annotation (12.6.4.14).
    Rendition(RenditionAction),
    /// Shows a view of the 3D model in a 3D or rich media annotation
    /// (12.6.4.16).
    GoToView {
        /// The annotation.
        annotation: AnnotationId,
        /// The view.
        view: ViewTarget,
    },
    /// Sends a command to a rich media annotation (12.6.4.18). Needs
    /// PDF 2.0.
    RichMediaCommand(RichMediaCommand),
    /// Several actions, one after the other (`Next`, 12.6.2).
    Sequence(Vec<Action>),
}

/// An ECMAScript program (Table 221).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EcmaScript {
    /// The program itself.
    Text(String),
    /// A program in a stream of its own, which several actions can share.
    Stream(ScriptId),
}

impl From<&str> for EcmaScript {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for EcmaScript {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<ScriptId> for EcmaScript {
    fn from(id: ScriptId) -> Self {
        Self::Stream(id)
    }
}

/// An ECMAScript program in a stream, see
/// [`DocumentBuilder::add_script_stream`](crate::DocumentBuilder::add_script_stream).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScriptId(pub(crate) ObjectId);

/// A place in another PDF file.
#[derive(Debug, Clone, PartialEq)]
pub enum RemoteDestination {
    /// A page.
    Page(Destination),
    /// A named destination.
    Named(String),
    /// The structure element with this identifier (PDF 2.0, 12.3.2.3).
    Element {
        /// The identifier (`ID`) of the element.
        id: String,
        /// The place for viewers that do not support structure destinations;
        /// its view is also used for the element.
        otherwise: Destination,
    },
}

impl RemoteDestination {
    /// Writes `D` and `SD` (Table 203). Pages are numbers, from 0.
    fn write(&self, action: &mut Dictionary) {
        let page = |d: &Destination| d.view.destination(Object::from(d.page));
        match self {
            Self::Page(destination) => action.set("D", page(destination)),
            Self::Named(name) => action.set("D", encode_text_string(name)),
            Self::Element { id, otherwise } => {
                action.set("D", page(otherwise));
                action.set("SD", otherwise.view.destination(PdfString::literal(id.as_bytes().to_vec())));
            }
        }
    }
}

/// A step on the way to an embedded file (Table 205).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbeddedStep {
    /// To the file that the current one is embedded in.
    Parent,
    /// To an attachment of the document with this name, see
    /// [`DocumentBuilder::attach_file`](crate::DocumentBuilder::attach_file).
    Attachment(String),
    /// To the file of a file attachment annotation.
    Annotation {
        /// The index of the page.
        page: usize,
        /// The index among the annotations of the page.
        index: usize,
    },
}

/// An article of another file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteArticle {
    /// By its index in the document.
    Index(usize),
    /// By its title.
    Title(String),
}

/// What [`Action::Hide`] hides or shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HideTarget {
    /// An annotation.
    Annotation(AnnotationId),
    /// All widgets of the form field with this fully qualified name.
    Field(String),
}

/// The predefined actions (Table 215).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedAction {
    /// Goes to the next page.
    NextPage,
    /// Goes to the previous page.
    PreviousPage,
    /// Goes to the first page.
    FirstPage,
    /// Goes to the last page.
    LastPage,
}

/// How [`Action::SetLayers`] changes a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerChange {
    /// Switches it on.
    On(LayerId),
    /// Switches it off.
    Off(LayerId),
    /// Reverses its state.
    Toggle(LayerId),
}

/// The events of a page (Table 198).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageEvent {
    /// The page is opened.
    Open,
    /// The page is closed.
    Close,
}

impl PageEvent {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Open => "O",
            Self::Close => "C",
        }
    }
}

/// The events of a document that can start scripts (Table 200).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentEvent {
    /// Before the document is closed.
    WillClose,
    /// Before it is saved.
    WillSave,
    /// After it was saved.
    DidSave,
    /// Before it is printed.
    WillPrint,
    /// After it was printed.
    DidPrint,
}

impl DocumentEvent {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::WillClose => "WC",
            Self::WillSave => "WS",
            Self::DidSave => "DS",
            Self::WillPrint => "WP",
            Self::DidPrint => "DP",
        }
    }
}

/// The events of a widget (Table 197).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetEvent {
    /// The cursor enters the widget.
    Enter,
    /// The cursor leaves it.
    Exit,
    /// The mouse button is pressed.
    Press,
    /// The mouse button is released. The action of a push-button takes
    /// precedence.
    Release,
    /// The widget receives the input focus.
    Focus,
    /// It loses the input focus.
    Blur,
    /// Its page is opened.
    PageOpen,
    /// Its page is closed.
    PageClose,
    /// Its page becomes visible.
    PageVisible,
    /// Its page is no longer visible.
    PageInvisible,
}

impl WidgetEvent {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Enter => "E",
            Self::Exit => "X",
            Self::Press => "D",
            Self::Release => "U",
            Self::Focus => "Fo",
            Self::Blur => "Bl",
            Self::PageOpen => "PO",
            Self::PageClose => "PC",
            Self::PageVisible => "PV",
            Self::PageInvisible => "PI",
        }
    }
}

/// The events of a form field that can start scripts (Table 199).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldEvent {
    /// The user changes a character or, in a list box, the selection.
    Keystroke,
    /// The value is about to be shown.
    Format,
    /// The value was changed.
    Validate,
    /// Another field was changed, so that this one may need a new value.
    Calculate,
}

impl FieldEvent {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Keystroke => "K",
            Self::Format => "F",
            Self::Validate => "V",
            Self::Calculate => "C",
        }
    }
}

/// The parts of the document that actions can refer to.
#[derive(Debug, Default)]
pub(crate) struct Known {
    /// The names of all form fields.
    pub(crate) fields: Vec<String>,
    /// The file specifications, and whether the file is embedded.
    pub(crate) files: Vec<(FileId, bool)>,
    pub(crate) layers: BTreeSet<LayerId>,
    pub(crate) annotations: BTreeSet<ObjectId>,
    /// The threads with their beads.
    pub(crate) articles: Vec<(ObjectId, Vec<ObjectId>)>,
    /// The document parts, and whether they have pages.
    pub(crate) parts: BTreeMap<PartId, bool>,
    pub(crate) scripts: BTreeSet<ScriptId>,
    pub(crate) renditions: BTreeSet<RenditionId>,
    /// The screen annotations.
    pub(crate) screens: BTreeSet<ObjectId>,
    /// The views of 3D and rich media annotations, with their names.
    pub(crate) views: BTreeMap<ObjectId, ViewList>,
    /// The instances of rich media annotations by configuration.
    pub(crate) instances: BTreeMap<ObjectId, Vec<Vec<ObjectId>>>,
    /// Whether the document has the version 2.0.
    pub(crate) is_pdf_2: bool,
}

impl Known {
    fn check_fields(&self, names: &[String]) -> Result<()> {
        for name in names {
            let selection = FieldSelection::Only(vec![name.clone()]);
            if !self.fields.iter().any(|f| selection.contains(f)) {
                return Err(err(format!("an action names a field that does not exist: {name:?}")));
            }
        }
        Ok(())
    }

    fn file(&self, file: FileId, may_be_embedded: bool) -> Result<ObjectId> {
        match self.files.iter().find(|(f, _)| *f == file) {
            None => Err(err("the file of an action was not added to this document")),
            Some((_, true)) if !may_be_embedded => {
                Err(err("this action cannot refer to an embedded file; see Action::GoEmbedded (12.6.4.3)"))
            }
            Some(_) => Ok(file.0),
        }
    }
}

fn action(s: &'static str) -> Dictionary {
    Dictionary::new().with("Type", Object::name("Action")).with("S", Object::name(s))
}

/// An ECMAScript action (Table 221).
pub(crate) fn script_action(script: &EcmaScript, known: &BTreeSet<ScriptId>) -> Result<Dictionary> {
    Ok(match script {
        EcmaScript::Text(text) => action("JavaScript").with("JS", encode_text_string(text)),
        EcmaScript::Stream(id) if known.contains(id) => action("JavaScript").with("JS", id.0),
        EcmaScript::Stream(_) => return Err(err("the script was not added to this document")),
    })
}

/// `Fields` and the flag Include/Exclude (Tables 239 to 242).
fn select(mut d: Dictionary, selection: &FieldSelection, known: &Known) -> Result<(Dictionary, i64)> {
    let (names, flag) = match selection {
        FieldSelection::All => return Ok((d, 0)),
        FieldSelection::Only(names) => (names, 0),
        FieldSelection::AllExcept(names) => (names, 1),
    };
    known.check_fields(names)?;
    d.set("Fields", Object::Array(names.iter().map(|n| encode_text_string(n).into()).collect()));
    Ok((d, flag))
}

fn embedded_path(path: &[EmbeddedStep]) -> Option<Dictionary> {
    let mut inner: Option<Dictionary> = None;
    for step in path.iter().rev() {
        let mut d = match step {
            EmbeddedStep::Parent => Dictionary::new().with("R", Object::name("P")),
            EmbeddedStep::Attachment(name) => {
                Dictionary::new().with("R", Object::name("C")).with("N", encode_text_string(name))
            }
            EmbeddedStep::Annotation { page, index } => {
                Dictionary::new().with("R", Object::name("C")).with("P", *page).with("A", *index)
            }
        };
        if let Some(inner) = inner {
            d.set("T", inner);
        }
        inner = Some(d);
    }
    inner
}

fn layer_states(changes: &[LayerChange], known: &Known) -> Result<Object> {
    let mut states = Vec::new();
    let mut current = "";
    for change in changes {
        let (name, layer) = match change {
            LayerChange::On(layer) => ("ON", layer),
            LayerChange::Off(layer) => ("OFF", layer),
            LayerChange::Toggle(layer) => ("Toggle", layer),
        };
        if !known.layers.contains(layer) {
            return Err(err("the layer was not added to this document"));
        }
        if name != current {
            states.push(Object::name(name));
            current = name;
        }
        states.push(layer.0.into());
    }
    if states.is_empty() { Err(err("an action that switches layers needs a layer")) } else { Ok(Object::Array(states)) }
}

impl Action {
    /// Several actions, one after the other.
    #[must_use]
    pub fn then(self, next: Action) -> Self {
        match self {
            Self::Sequence(mut actions) => {
                actions.push(next);
                Self::Sequence(actions)
            }
            first => Self::Sequence(vec![first, next]),
        }
    }

    /// The actions of nested sequences in the order in which they run.
    fn flatten<'a>(&'a self, out: &mut Vec<&'a Action>) {
        match self {
            Self::Sequence(actions) => actions.iter().for_each(|a| a.flatten(out)),
            Self::Go(Target::Action(action)) => action.flatten(out),
            other => out.push(other),
        }
    }

    pub(crate) fn write(&self, targets: Targets<'_>) -> Result<Dictionary> {
        let mut actions = Vec::new();
        self.flatten(&mut actions);
        let mut written = actions.iter().map(|a| a.write_one(targets)).collect::<Result<Vec<_>>>()?.into_iter();
        let Some(mut first) = written.next() else { return Err(err("a sequence of actions shall not be empty")) };
        let mut next: Vec<Object> = written.map(Object::from).collect();
        match next.len() {
            0 => {}
            1 => first.set("Next", next.remove(0)),
            _ => first.set("Next", Object::Array(next)),
        }
        Ok(first)
    }

    fn write_one(&self, targets: Targets<'_>) -> Result<Dictionary> {
        let known = targets.known;
        let window = |mut d: Dictionary, new_window: &Option<bool>| {
            if let Some(new) = new_window {
                d.set("NewWindow", *new);
            }
            d
        };
        Ok(match self {
            Self::Go(target) => match target_entry(target, targets)? {
                ("Dest", destination) => action("GoTo").with("D", destination),
                (_, Object::Dictionary(action)) => action,
                _ => return Err(err("an action cannot have this target")),
            },
            Self::UriWithPosition(uri) => {
                action("URI").with("URI", PdfString::literal(uri_ascii(uri))).with("IsMap", true)
            }
            Self::GoRemote { file, destination, new_window } => {
                let mut d = action("GoToR").with("F", known.file(*file, false)?);
                destination.write(&mut d);
                window(d, new_window)
            }
            Self::GoEmbedded { file, path, destination, new_window } => {
                if matches!(destination, RemoteDestination::Element { .. }) {
                    return Err(err("structure destinations in embedded files are not possible (Table 204)"));
                }
                let mut d = action("GoToE");
                if let Some(file) = file {
                    d.set("F", known.file(*file, false)?);
                }
                destination.write(&mut d);
                match embedded_path(path) {
                    Some(target) => d.set("T", target),
                    None if file.is_none() => {
                        return Err(err("an embedded go-to action needs a file or a path (Table 204)"));
                    }
                    None => {}
                }
                window(d, new_window)
            }
            Self::GoPart(part) => match known.parts.get(part) {
                Some(true) => action("GoToDp").with("Dp", part.0),
                Some(false) => return Err(err("an action cannot go to a group of document parts (12.6.4.5)")),
                None => return Err(err("the document part was not added to this document")),
            },
            Self::Launch { file, new_window } => {
                window(action("Launch").with("F", known.file(*file, true)?), new_window)
            }
            Self::Article { article, part } => {
                let Some((thread, beads)) = known.articles.get(article.0) else {
                    return Err(err("the article was not added to this document"));
                };
                let mut d = action("Thread").with("D", *thread);
                if let Some(part) = part {
                    let bead = beads.get(*part).ok_or_else(|| err(format!("the article has no part {part}")))?;
                    d.set("B", *bead);
                }
                d
            }
            Self::RemoteArticle { file, article, part } => {
                let mut d = action("Thread").with("F", known.file(*file, true)?);
                match article {
                    RemoteArticle::Index(index) => d.set("D", *index),
                    RemoteArticle::Title(title) => d.set("D", encode_text_string(title)),
                }
                if let Some(part) = part {
                    d.set("B", *part);
                }
                d
            }
            Self::Hide { targets, hide } => {
                let mut list = Vec::with_capacity(targets.len());
                for target in targets {
                    list.push(match target {
                        HideTarget::Field(name) => {
                            known.check_fields(std::slice::from_ref(name))?;
                            encode_text_string(name).into()
                        }
                        HideTarget::Annotation(id) if known.annotations.contains(&id.object) => id.object.into(),
                        HideTarget::Annotation(_) => return Err(err("a hidden annotation is on no page")),
                    });
                }
                let targets = match list.len() {
                    0 => return Err(err("an action that hides annotations needs one")),
                    1 => list.remove(0),
                    _ => Object::Array(list),
                };
                action("Hide").with("T", targets).with("H", *hide)
            }
            Self::Named(named) => action("Named").with(
                "N",
                Object::name(match named {
                    NamedAction::NextPage => "NextPage",
                    NamedAction::PreviousPage => "PrevPage",
                    NamedAction::FirstPage => "FirstPage",
                    NamedAction::LastPage => "LastPage",
                }),
            ),
            Self::SetLayers { changes, keep_alternatives } => {
                let mut d = action("SetOCGState").with("State", layer_states(changes, known)?);
                if !keep_alternatives {
                    d.set("PreserveRB", false);
                }
                d
            }
            Self::Transition(transition) => action("Trans").with("Trans", transition.to_dictionary()?),
            Self::Script(script) => script_action(script, &known.scripts)?,
            Self::Reset(selection) => {
                let (d, flags) = select(action("ResetForm"), selection, known)?;
                d.with("Flags", flags)
            }
            Self::Submit { url, fields, format, options } => {
                let file = Dictionary::new()
                    .with("Type", Object::name("Filespec"))
                    .with("FS", Object::name("URL"))
                    .with("F", PdfString::literal(uri_ascii(url)));
                let (format, charset) = options.write(*format, known.is_pdf_2)?;
                let (mut d, flags) = select(action("SubmitForm").with("F", file), fields, known)?;
                if let Some(charset) = charset {
                    d.set("CharSet", PdfString::literal(charset.as_bytes().to_vec()));
                }
                d.with("Flags", flags | format)
            }
            Self::ImportData(file) => action("ImportData").with("F", known.file(*file, true)?),
            Self::Rendition(rendition) => {
                let screen = rendition.annotation.object;
                if !known.screens.contains(&screen) || !known.annotations.contains(&screen) {
                    return Err(err("a rendition plays in a screen annotation of a page (AN, Table 218)"));
                }
                let (operation, of) = rendition.operation.entries();
                let mut d = action("Rendition").with("OP", operation).with("AN", screen);
                if let Some(of) = of {
                    if !known.renditions.contains(&of) {
                        return Err(err("the rendition was not added to this document"));
                    }
                    d.set("R", of.0);
                }
                if let Some(script) = &rendition.script
                    && let Some(script) = script_action(script, &known.scripts)?.get("JS")
                {
                    d.set("JS", script.clone());
                }
                d
            }
            Self::GoToView { annotation, view } => {
                let views = known.views.get(&annotation.object);
                let views = views.filter(|_| known.annotations.contains(&annotation.object));
                let views = views.ok_or_else(|| err("the view belongs to no 3D annotation of a page (Table 220)"))?;
                let exists = match view {
                    ViewTarget::Index(index) => *index < views.len(),
                    ViewTarget::Name(name) => views.iter().any(|(_, other)| other == name),
                    _ => true,
                };
                if !exists {
                    return Err(err(format!("the 3D artwork does not have the view {view:?} (V, Table 220)")));
                }
                action("GoTo3DView").with("TA", annotation.object).with("V", view.to_object())
            }
            Self::RichMediaCommand(command) => {
                let annotation = command.annotation.object;
                let instances = known.instances.get(&annotation);
                let instances = instances.filter(|_| known.annotations.contains(&annotation));
                let instances =
                    instances.ok_or_else(|| err("a command needs a rich media annotation of a page (Table 222)"))?;
                let mut d = action("RichMediaExecute").with("TA", annotation).with("CMD", command.to_dictionary()?);
                if let Some(index) = command.instance {
                    let instance = instances.get(index.configuration).and_then(|c| c.get(index.instance));
                    let missing = || err("the rich media do not have this instance (TI, Table 222)");
                    d.set("TI", *instance.ok_or_else(missing)?);
                }
                d
            }
            Self::Sequence(_) => return Err(err("nested sequences are written as one")),
        })
    }
}

impl From<Action> for Target {
    fn from(action: Action) -> Self {
        match action {
            Action::Go(target) => target,
            other => Self::Action(Box::new(other)),
        }
    }
}

impl From<Target> for Action {
    fn from(target: Target) -> Self {
        match target {
            Target::Action(action) => *action,
            other => Self::Go(other),
        }
    }
}

/// An additional-actions dictionary (12.6.3).
pub(crate) fn additional_actions<'a>(
    events: impl Iterator<Item = (&'static str, &'a Action)>,
    targets: Targets<'_>,
) -> Result<Dictionary> {
    let mut d = Dictionary::new();
    for (key, action) in events {
        if d.contains_key(key) {
            return Err(err(format!("there are two actions for the event {key}; use Action::Sequence (12.6.3)")));
        }
        d.set(key, action.write(targets)?);
    }
    Ok(d)
}
