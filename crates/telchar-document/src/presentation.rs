//! How viewers present a document: viewer preferences (ISO 32000-2 12.2),
//! page layout and mode (Table 29), page boundaries (14.11.2), user units,
//! thumbnails (12.3.4), articles (12.4.3) and presentations (12.4.4).

use crate::action::{Action, DocumentEvent, EcmaScript, PageEvent, ScriptId, additional_actions, script_action};
use crate::builder::{DocumentBuilder, PageBuilder};
use crate::geometry::{Rect, number, numbers};
use crate::measure::Viewport;
use crate::navigation::{Target, Targets, uri_ascii};
use crate::structure::err;
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::Version;
use telchar_syntax::{
    Dictionary, IndirectBody, Object, ObjectId, PdfDate, PdfString, Result, Stream, encode_text_string,
};

/// How pages are arranged when the document is opened (`PageLayout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageLayout {
    /// One page at a time.
    #[default]
    SinglePage,
    /// The pages in one column.
    OneColumn,
    /// Two columns, with odd-numbered pages on the left.
    TwoColumnLeft,
    /// Two columns, with odd-numbered pages on the right.
    TwoColumnRight,
    /// Two pages at a time, with odd-numbered pages on the left.
    TwoPageLeft,
    /// Two pages at a time, with odd-numbered pages on the right.
    TwoPageRight,
}

impl PageLayout {
    pub(crate) const NAMES: [&'static str; 6] =
        ["SinglePage", "OneColumn", "TwoColumnLeft", "TwoColumnRight", "TwoPageLeft", "TwoPageRight"];
}

/// What is shown next to the pages when the document is opened (`PageMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageMode {
    /// Nothing.
    #[default]
    Pages,
    /// The document outline.
    Outline,
    /// The thumbnails.
    Thumbnails,
    /// The list of layers.
    Layers,
    /// Nothing: the page fills the whole screen.
    FullScreen,
    /// The attached files.
    Attachments,
}

impl PageMode {
    /// The first four are also values of `NonFullScreenPageMode`.
    pub(crate) const NAMES: [&'static str; 6] =
        ["UseNone", "UseOutlines", "UseThumbs", "UseOC", "FullScreen", "UseAttachments"];
}

/// The order in which facing pages are placed (`Direction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadingDirection {
    /// From left to right.
    LeftToRight,
    /// From right to left, also for vertical writing.
    RightToLeft,
}

/// Printing on one or both sides of the paper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Duplex {
    /// On one side.
    Simplex,
    /// On both sides, flipped on the short edge.
    FlipShortEdge,
    /// On both sides, flipped on the long edge.
    FlipLongEdge,
}

impl Duplex {
    pub(crate) const NAMES: [&'static str; 3] = ["Simplex", "DuplexFlipShortEdge", "DuplexFlipLongEdge"];
}

/// Whether pages are scaled to the paper when they are printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrintScaling {
    /// The viewer decides.
    #[default]
    ViewerDefault,
    /// Not scaled, unless the user chooses something else.
    ActualSize,
    /// Not scaled, and users cannot change that (`Enforce`, PDF 2.0).
    ActualSizeEnforced,
}

/// Wishes for the window of the viewer and for printing (Table 147).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ViewerPreferences {
    /// Hides the tool bars.
    pub hide_toolbar: bool,
    /// Hides the menu bar.
    pub hide_menu_bar: bool,
    /// Hides scroll bars and other controls of the window.
    pub hide_window_ui: bool,
    /// Makes the window as large as the first page.
    pub fit_window: bool,
    /// Puts the window in the centre of the screen.
    pub center_window: bool,
    /// Shows the title of the document instead of the file name.
    pub display_doc_title: bool,
    /// What is shown after leaving the full screen. Only possible with
    /// [`PageMode::FullScreen`].
    pub after_full_screen: Option<PageMode>,
    /// The order of facing pages.
    pub direction: Option<ReadingDirection>,
    /// Scaling when printing.
    pub print_scaling: PrintScaling,
    /// One or both sides when printing.
    pub duplex: Option<Duplex>,
    /// Whether the size of the page selects the paper tray.
    pub pick_tray_by_size: Option<bool>,
    /// Which pages to print: the indices of the first and last page of each
    /// range.
    pub print_ranges: Vec<(usize, usize)>,
    /// The number of copies to print.
    pub copies: Option<u32>,
}

impl ViewerPreferences {
    fn to_dictionary(&self, mode: PageMode, pages: usize, version: Version) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        for (key, set) in [
            ("HideToolbar", self.hide_toolbar),
            ("HideMenubar", self.hide_menu_bar),
            ("HideWindowUI", self.hide_window_ui),
            ("FitWindow", self.fit_window),
            ("CenterWindow", self.center_window),
            ("DisplayDocTitle", self.display_doc_title),
        ] {
            if set {
                d.set(key, true);
            }
        }
        if let Some(after) = self.after_full_screen {
            if mode != PageMode::FullScreen || matches!(after, PageMode::FullScreen | PageMode::Attachments) {
                return Err(err("NonFullScreenPageMode needs the page mode FullScreen, and cannot be FullScreen \
                                or show attachments (Table 147)"));
            }
            d.set("NonFullScreenPageMode", Object::name(PageMode::NAMES[after as usize]));
        }
        if let Some(direction) = self.direction {
            d.set("Direction", Object::name(if direction == ReadingDirection::LeftToRight { "L2R" } else { "R2L" }));
        }
        if self.print_scaling != PrintScaling::ViewerDefault {
            d.set("PrintScaling", Object::name("None"));
        }
        if self.print_scaling == PrintScaling::ActualSizeEnforced {
            if version < Version::PDF_2_0 {
                return Err(err("enforced viewer preferences require PDF 2.0 (Table 147)"));
            }
            d.set("Enforce", Object::Array(vec![Object::name("PrintScaling")]));
        }
        if let Some(duplex) = self.duplex {
            d.set("Duplex", Object::name(Duplex::NAMES[duplex as usize]));
        }
        if let Some(pick) = self.pick_tray_by_size {
            d.set("PickTrayByPDFSize", pick);
        }
        if !self.print_ranges.is_empty() {
            let mut ranges = Vec::with_capacity(self.print_ranges.len() * 2);
            for &(first, last) in &self.print_ranges {
                if first > last || last >= pages {
                    return Err(err(format!("the range of pages to print {first} to {last} does not exist")));
                }
                // Here the first page is 1.
                ranges.extend([Object::from(first + 1), Object::from(last + 1)]);
            }
            d.set("PrintPageRange", Object::Array(ranges));
        }
        if let Some(copies) = self.copies {
            if copies == 0 {
                return Err(err("the number of copies shall be positive"));
            }
            d.set("NumCopies", i64::from(copies));
        }
        Ok(d)
    }
}

/// The boundaries of a page besides the media box (14.11.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PageBox {
    /// What viewers show and print.
    Crop,
    /// What is imaged in production, including the bleed.
    Bleed,
    /// The finished page after trimming.
    Trim,
    /// The meaningful content.
    Art,
}

impl PageBox {
    pub(crate) const ALL: [(&'static str, Self); 4] =
        [("CropBox", Self::Crop), ("BleedBox", Self::Bleed), ("TrimBox", Self::Trim), ("ArtBox", Self::Art)];

    pub(crate) fn key(self) -> &'static str {
        Self::ALL[self as usize].0
    }
}

/// How viewers draw the guidelines of a page boundary (Table 397).
#[derive(Debug, Clone, PartialEq)]
pub struct Guideline {
    /// The colour in DeviceRGB.
    pub color: [f64; 3],
    /// The width.
    pub width: f64,
    /// The lengths of dashes and gaps; empty for a solid line.
    pub dashes: Vec<f64>,
}

impl Guideline {
    fn to_dictionary(&self) -> Result<Dictionary> {
        let valid = self.color.iter().all(|c| (0.0..=1.0).contains(c))
            && self.width.is_finite()
            && self.width >= 0.0
            && self.dashes.iter().all(|d| d.is_finite() && *d >= 0.0)
            && (self.dashes.is_empty() || self.dashes.iter().any(|d| *d > 0.0));
        if !valid {
            return Err(err("the colour, width or dashes of a guideline are out of range (Table 397)"));
        }
        let mut d = Dictionary::new().with("C", numbers(&self.color)).with("W", number(self.width));
        if !self.dashes.is_empty() {
            d.set("S", Object::name("D"));
            d.set("D", numbers(&self.dashes));
        }
        Ok(d)
    }
}

/// The direction in which a transition moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    /// From left to right.
    Right,
    /// From bottom to top. Only for [`TransitionStyle::Wipe`].
    Up,
    /// From right to left. Only for [`TransitionStyle::Wipe`].
    Left,
    /// From top to bottom.
    Down,
    /// From the top left to the bottom right. Only for
    /// [`TransitionStyle::Glitter`].
    DownRight,
}

/// The effect when a page replaces another in a presentation (Table 164).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransitionStyle {
    /// No effect.
    Replace,
    /// Two lines sweep across the page.
    Split {
        /// Whether the lines are vertical.
        vertical: bool,
        /// Whether they move outward from the centre.
        outward: bool,
    },
    /// Many lines sweep across the page.
    Blinds {
        /// Whether the lines are vertical.
        vertical: bool,
    },
    /// A rectangle sweeps across the page.
    Box {
        /// Whether it moves outward from the centre.
        outward: bool,
    },
    /// A line sweeps across the page.
    Wipe(Motion),
    /// The old page dissolves.
    Dissolve,
    /// The old page dissolves in a band that moves across it.
    Glitter(Motion),
    /// The changes fly in or out.
    Fly {
        /// The direction; `None` to stay in place, with a scale other than 1.
        motion: Option<Motion>,
        /// Whether they fly out.
        outward: bool,
        /// The scale at the start, or at the end if they fly out.
        scale: f64,
        /// Whether a rectangular, opaque area flies.
        opaque: bool,
    },
    /// The new page pushes the old one away.
    Push(Motion),
    /// The new page slides over the old one.
    Cover(Motion),
    /// The old page slides away.
    Uncover(Motion),
    /// The new page becomes visible gradually.
    Fade,
}

/// A transition in a presentation (12.4.4).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    /// The effect.
    pub style: TransitionStyle,
    /// How long it takes, in seconds.
    pub duration: f64,
}

impl Transition {
    /// A transition that takes one second.
    #[must_use]
    pub fn new(style: TransitionStyle) -> Self {
        Self { style, duration: 1.0 }
    }

    /// Sets the duration in seconds.
    #[must_use]
    pub fn with_duration(mut self, seconds: f64) -> Self {
        self.duration = seconds;
        self
    }

    /// The transition dictionary (Table 164).
    pub(crate) fn to_dictionary(self) -> Result<Dictionary> {
        if !self.duration.is_finite() || self.duration < 0.0 {
            return Err(err("the duration of a transition shall not be negative"));
        }
        let mut d = Dictionary::new().with("Type", Object::name("Trans"));
        let mut style = |name: &'static str| d.set("S", Object::name(name));
        let dimension = |vertical: bool| Object::name(if vertical { "V" } else { "H" });
        let motion = |outward: bool| Object::name(if outward { "O" } else { "I" });
        let direction = |motion: Motion| {
            let degrees = match (motion, self.style) {
                (Motion::Right, _) => 0,
                (Motion::Up, TransitionStyle::Wipe(_)) => 90,
                (Motion::Left, TransitionStyle::Wipe(_)) => 180,
                (Motion::Down, _) => 270,
                (Motion::DownRight, TransitionStyle::Glitter(_)) => 315,
                _ => return Err(err(format!("this transition cannot move {motion:?} (Di, Table 164)"))),
            };
            Ok(Object::from(degrees))
        };
        match self.style {
            TransitionStyle::Replace => style("R"),
            TransitionStyle::Dissolve => style("Dissolve"),
            TransitionStyle::Fade => style("Fade"),
            TransitionStyle::Split { vertical, outward } => {
                style("Split");
                d.set("Dm", dimension(vertical));
                d.set("M", motion(outward));
            }
            TransitionStyle::Blinds { vertical } => {
                style("Blinds");
                d.set("Dm", dimension(vertical));
            }
            TransitionStyle::Box { outward } => {
                style("Box");
                d.set("M", motion(outward));
            }
            TransitionStyle::Wipe(to) => {
                style("Wipe");
                d.set("Di", direction(to)?);
            }
            TransitionStyle::Glitter(to) => {
                style("Glitter");
                d.set("Di", direction(to)?);
            }
            TransitionStyle::Push(to) => {
                style("Push");
                d.set("Di", direction(to)?);
            }
            TransitionStyle::Cover(to) => {
                style("Cover");
                d.set("Di", direction(to)?);
            }
            TransitionStyle::Uncover(to) => {
                style("Uncover");
                d.set("Di", direction(to)?);
            }
            TransitionStyle::Fly { motion: to, outward, scale, opaque } => {
                if !scale.is_finite() || scale < 0.0 {
                    return Err(err("the scale of a transition shall not be negative"));
                }
                style("Fly");
                d.set("M", motion(outward));
                match to {
                    Some(to) => d.set("Di", direction(to)?),
                    None if scale == 1.0 => {
                        return Err(err("a transition that flies in place needs a scale other than 1 (Table 164)"));
                    }
                    None => d.set("Di", Object::name("None")),
                }
                d.set("SS", number(scale));
                d.set("B", opaque);
            }
        }
        if self.style != TransitionStyle::Replace {
            d.set("D", number(self.duration));
        }
        Ok(d)
    }
}

/// A state of a page in a presentation (a navigation node, Table 165). See
/// [`PageBuilder::add_step`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PresentationStep {
    /// `NA`: what happens when the user goes forward from this state.
    pub forward: Option<Action>,
    /// `PA`: what happens when the user goes backward from this state.
    pub backward: Option<Action>,
    /// After how many seconds the viewer goes forward by itself.
    pub duration: Option<f64>,
}

/// Identifies an article that was added to a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArticleId(pub(crate) usize);

/// What is known about an article (Table 162, 14.3.3).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Article {
    /// The title.
    pub title: String,
    /// The author.
    pub author: Option<String>,
    /// The subject.
    pub subject: Option<String>,
    /// Keywords.
    pub keywords: Option<String>,
    /// When it was created.
    pub created: Option<PdfDate>,
}

impl Article {
    /// An article with a title.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self { title: title.into(), ..Self::default() }
    }
}

#[derive(Debug)]
struct Thread {
    id: ObjectId,
    info: Dictionary,
    beads: Vec<Bead>,
}

#[derive(Debug)]
struct Bead {
    id: ObjectId,
    rect: Rect,
    page: Option<ObjectId>,
}

/// The settings of a page that are written with its dictionary.
#[derive(Debug, Clone, Default)]
pub(crate) struct PageView {
    pub(crate) boxes: BTreeMap<PageBox, Rect>,
    guides: BTreeMap<PageBox, Guideline>,
    user_unit: Option<f64>,
    duration: Option<f64>,
    transition: Option<Transition>,
    thumbnail: Option<ObjectId>,
    events: Vec<(PageEvent, Action)>,
    steps: Vec<PresentationStep>,
    /// Article and bead.
    beads: Vec<(usize, usize)>,
    pub(crate) viewports: Vec<Viewport>,
}

impl PageView {
    /// The entries that matter for the size of a picture of the page.
    pub(crate) fn write_boxes(&self, dict: &mut Dictionary) -> Result<()> {
        for (boundary, rect) in &self.boxes {
            dict.set(boundary.key(), rect.to_object());
        }
        if let Some(unit) = self.user_unit {
            dict.set("UserUnit", number(unit));
        }
        self.write_guides(dict)
    }

    /// `BoxColorInfo` (14.11.2.2).
    fn write_guides(&self, dict: &mut Dictionary) -> Result<()> {
        let mut guides = Dictionary::new();
        for (boundary, guide) in &self.guides {
            if !self.boxes.contains_key(boundary) {
                return Err(err(format!("a page without {} cannot have guidelines for it", boundary.key())));
            }
            guides.set(boundary.key(), guide.to_dictionary()?);
        }
        if !guides.is_empty() {
            dict.set("BoxColorInfo", guides);
        }
        Ok(())
    }

    pub(crate) fn has_beads(&self) -> bool {
        !self.beads.is_empty()
    }
}

/// The settings of a document that are written with its catalog.
#[derive(Debug, Default)]
pub(crate) struct DocumentView {
    mode: PageMode,
    layout: Option<PageLayout>,
    preferences: ViewerPreferences,
    open: Option<Target>,
    events: Vec<(DocumentEvent, EcmaScript)>,
    pub(crate) scripts: BTreeMap<Vec<u8>, EcmaScript>,
    pub(crate) script_streams: BTreeSet<ScriptId>,
    base_uri: Option<String>,
    threads: Vec<Thread>,
}

impl DocumentView {
    /// The threads with their beads, for actions.
    pub(crate) fn articles(&self) -> Vec<(ObjectId, Vec<ObjectId>)> {
        self.threads.iter().map(|t| (t.id, t.beads.iter().map(|b| b.id).collect())).collect()
    }
}

/// Sets an entry that the page or catalog does not have yet.
fn set_once(d: &mut Dictionary, key: &'static str, value: impl Into<Object>) -> Result<()> {
    if d.contains_key(key) {
        return Err(err(format!("{key} is set twice")));
    }
    d.set(key, value);
    Ok(())
}

/// Whether a colour space is allowed for thumbnails (12.3.4).
pub(crate) fn is_thumbnail_space<'o>(space: &'o Object, resolve: impl Fn(&'o Object) -> &'o Object) -> bool {
    let device = |o: &Object| o.as_name().is_some_and(|n| *n == "DeviceGray" || *n == "DeviceRGB");
    match resolve(space) {
        Object::Array(items) => {
            items.first().and_then(Object::as_name).is_some_and(|n| *n == "Indexed")
                && items.get(1).is_some_and(|base| device(resolve(base)))
        }
        other => device(other),
    }
}

impl PageBuilder {
    /// Sets a boundary of the page (14.11.2).
    pub fn set_box(&mut self, boundary: PageBox, rect: Rect) -> &mut Self {
        self.view.boxes.insert(boundary, rect);
        self
    }

    /// Sets how viewers draw guidelines for a boundary (14.11.2.2), which the
    /// page shall have.
    pub fn set_guideline(&mut self, boundary: PageBox, guideline: Guideline) -> &mut Self {
        self.view.guides.insert(boundary, guideline);
        self
    }

    /// Sets the size of a unit of this page in 1/72 inch, for very large
    /// pages (`UserUnit`, PDF 1.6). All coordinates of the page use it.
    pub fn set_user_unit(&mut self, unit: f64) -> &mut Self {
        self.view.user_unit = Some(unit);
        self
    }

    /// Sets how long the page is shown in a presentation, in seconds (`Dur`).
    /// Without it, only the user turns the page.
    pub fn set_duration(&mut self, seconds: f64) -> &mut Self {
        self.view.duration = Some(seconds);
        self
    }

    /// Sets the effect with which this page appears in a presentation.
    ///
    /// Acrobat Reader 26.3 can stop responding in full-screen mode when pages
    /// have transitions, whatever program made the file.
    pub fn set_transition(&mut self, transition: Transition) -> &mut Self {
        self.view.transition = Some(transition);
        self
    }

    /// Sets the miniature that viewers show for this page (12.3.4): an image
    /// in DeviceGray, DeviceRGB or an indexed colour space based on them. Its
    /// masks are ignored.
    pub fn set_thumbnail(&mut self, image: ObjectId) -> &mut Self {
        self.view.thumbnail = Some(image);
        self
    }

    /// Sets what happens when the page is opened or closed (Table 198).
    pub fn on(&mut self, event: PageEvent, action: Action) -> &mut Self {
        self.view.events.push((event, action));
        self
    }

    /// Adds a state of the page for presentations (12.4.4.2), for example one
    /// for each item of a list that appears after the other, each on a layer.
    ///
    /// Viewers go through the states one after the other before they turn the
    /// page. A viewer that arrives at the page starts with the first state,
    /// runs its action `forward` at once and continues with the second state,
    /// or the other way round if the user goes backward. The first state is
    /// therefore the place for the initial visibility of layers.
    pub fn add_step(&mut self, step: PresentationStep) -> &mut Self {
        self.view.steps.push(step);
        self
    }

    /// Adds a part of an article (12.4.3), in reading order.
    pub fn add_article_part(&mut self, doc: &mut DocumentBuilder, article: ArticleId, rect: Rect) -> Result<&mut Self> {
        if !rect.is_finite() || rect.width() <= 0.0 || rect.height() <= 0.0 {
            return Err(err("a part of an article shall have a positive width and height"));
        }
        if article.0 >= doc.view.threads.len() {
            return Err(err("the article is of another document"));
        }
        let id = doc.reserve();
        let thread = &mut doc.view.threads[article.0];
        thread.beads.push(Bead { id, rect, page: None });
        self.view.beads.push((article.0, thread.beads.len() - 1));
        Ok(self)
    }
}

impl DocumentBuilder {
    /// Sets the wishes for the window of the viewer and for printing (12.2).
    pub fn set_viewer_preferences(&mut self, preferences: ViewerPreferences) {
        self.view.preferences = preferences;
    }

    /// Shows the document title instead of the file name in the window title
    /// (`DisplayDocTitle`, Table 147).
    pub fn set_display_doc_title(&mut self) {
        self.view.preferences.display_doc_title = true;
    }

    /// Sets what is shown next to the pages when the document is opened.
    pub fn set_page_mode(&mut self, mode: PageMode) {
        self.view.mode = mode;
    }

    /// Sets how pages are arranged when the document is opened.
    pub fn set_page_layout(&mut self, layout: PageLayout) {
        self.view.layout = Some(layout);
    }

    /// Sets where the document opens, or what happens then (`OpenAction`).
    pub fn set_open_action(&mut self, target: impl Into<Target>) {
        self.view.open = Some(target.into());
    }

    /// Sets the ECMAScript program that runs at an event (Table 200).
    pub fn set_event_script(&mut self, event: DocumentEvent, script: impl Into<EcmaScript>) {
        self.view.events.retain(|(e, _)| *e != event);
        self.view.events.push((event, script.into()));
    }

    /// Adds an ECMAScript program that runs when the document is opened, for
    /// example to define functions (12.6.4.17). Programs run in the order of
    /// their names, which have no other meaning.
    pub fn add_script(&mut self, name: &str, script: impl Into<EcmaScript>) -> Result<()> {
        let key = encode_text_string(name).as_bytes().to_vec();
        if self.view.scripts.contains_key(&key) {
            return Err(err(format!("there are two scripts with the name {name:?} (7.9.6)")));
        }
        self.view.scripts.insert(key, script.into());
        Ok(())
    }

    /// Adds an ECMAScript program as a stream, for long programs and for those
    /// that several actions share. It does not run by itself, see
    /// [`EcmaScript::Stream`].
    pub fn add_script_stream(&mut self, script: &str) -> ScriptId {
        let id = ScriptId(self.add_stream(Dictionary::new(), encode_text_string(script).as_bytes()));
        self.view.script_streams.insert(id);
        id
    }

    /// Sets the address that relative URIs of the document refer to
    /// (Table 211). Without it, they refer to the place of the file.
    pub fn set_base_uri(&mut self, uri: impl Into<String>) {
        self.view.base_uri = Some(uri.into());
    }

    /// Adds an article: text that continues in several places, which viewers
    /// can follow (12.4.3). Its parts are added with
    /// [`PageBuilder::add_article_part`].
    pub fn add_article(&mut self, article: Article) -> ArticleId {
        let mut info = Dictionary::new().with("Title", encode_text_string(&article.title));
        for (key, text) in [("Author", &article.author), ("Subject", &article.subject), ("Keywords", &article.keywords)]
        {
            if let Some(text) = text {
                info.set(key, encode_text_string(text));
            }
        }
        if let Some(date) = article.created {
            info.set("CreationDate", date.to_pdf_string());
        }
        let id = self.reserve();
        self.view.threads.push(Thread { id, info, beads: Vec::new() });
        ArticleId(self.view.threads.len() - 1)
    }

    /// Writes the entries of a page that refer to no other page.
    pub(crate) fn write_page_view(&self, view: &PageView, media_box: Rect, dict: &mut Dictionary) -> Result<()> {
        for (&boundary, rect) in &view.boxes {
            let key = boundary.key();
            let overlap = rect.urx.min(media_box.urx) > rect.llx.max(media_box.llx)
                && rect.ury.min(media_box.ury) > rect.lly.max(media_box.lly);
            if !rect.is_finite() || !overlap {
                return Err(err(format!("{key} shall not be empty or outside of MediaBox (14.11.2)")));
            }
            dict.set(key, rect.to_object());
        }
        view.write_guides(dict)?;
        if let Some(unit) = view.user_unit {
            if !unit.is_finite() || unit <= 0.0 {
                return Err(err("UserUnit shall be positive (Table 31)"));
            }
            if self.version() < (Version { major: 1, minor: 6 }) {
                return Err(err("UserUnit requires PDF 1.6 (Table 31)"));
            }
            dict.set("UserUnit", number(unit));
        }
        if let Some(seconds) = view.duration {
            if !seconds.is_finite() || seconds < 0.0 {
                return Err(err("the duration of a page shall not be negative"));
            }
            dict.set("Dur", number(seconds));
        }
        if let Some(transition) = view.transition {
            dict.set("Trans", transition.to_dictionary()?);
        }
        if let Some(image) = view.thumbnail {
            self.check_thumbnail(image)?;
            dict.set("Thumb", image);
        }
        self.write_viewports(&view.viewports, dict)
    }

    pub(crate) fn check_thumbnail(&self, image: ObjectId) -> Result<()> {
        let Some(IndirectBody::Stream(Stream { dict, .. })) = self.object(image) else {
            return Err(err("a thumbnail shall be an image of this document (12.3.4)"));
        };
        let resolve = |o| match o {
            &Object::Reference(id) => self.object(id).and_then(IndirectBody::as_object).unwrap_or(&Object::Null),
            other => other,
        };
        let is_image = dict.get_name("Subtype").is_some_and(|s| *s == "Image");
        if !is_image || !dict.get("ColorSpace").is_some_and(|space| is_thumbnail_space(space, resolve)) {
            return Err(err("a thumbnail shall be an image in DeviceGray, DeviceRGB or an indexed colour space \
                            based on them (12.3.4)"));
        }
        Ok(())
    }

    /// Writes the entries of a page that can refer to other pages.
    pub(crate) fn write_page_actions(
        &mut self,
        view: &PageView,
        page: ObjectId,
        targets: Targets<'_>,
        dict: &mut Dictionary,
    ) -> Result<()> {
        if !view.events.is_empty() {
            let events = view.events.iter().map(|(event, action)| (event.key(), action));
            set_once(dict, "AA", additional_actions(events, targets)?)?;
        }
        if !view.steps.is_empty() {
            let ids: Vec<ObjectId> = view.steps.iter().map(|_| self.reserve()).collect();
            for (index, step) in view.steps.iter().enumerate() {
                let mut d = Dictionary::new().with("Type", Object::name("NavNode"));
                for (key, action) in [("NA", &step.forward), ("PA", &step.backward)] {
                    if let Some(action) = action {
                        d.set(key, action.write(targets)?);
                    }
                }
                if let Some(seconds) = step.duration {
                    if !seconds.is_finite() || seconds < 0.0 {
                        return Err(err("the duration of a step shall not be negative"));
                    }
                    d.set("Dur", number(seconds));
                }
                if let Some(next) = ids.get(index + 1) {
                    d.set("Next", *next);
                }
                if index > 0 {
                    d.set("Prev", ids[index - 1]);
                }
                self.set_object(ids[index], d)?;
            }
            set_once(dict, "PresSteps", ids[0])?;
        }
        if !view.beads.is_empty() {
            let mut beads = Vec::with_capacity(view.beads.len());
            for &(thread, bead) in &view.beads {
                let bead = &mut self.view.threads[thread].beads[bead];
                if bead.page.replace(page).is_some() {
                    return Err(err("a page with a part of an article was added twice"));
                }
                beads.push(bead.id.into());
            }
            set_once(dict, "B", Object::Array(beads))?;
        }
        Ok(())
    }

    /// Writes the entries of the catalog.
    pub(crate) fn write_view(&mut self, targets: Targets<'_>, catalog: &mut Dictionary) -> Result<()> {
        let view = std::mem::take(&mut self.view);
        if view.mode != PageMode::default() {
            set_once(catalog, "PageMode", Object::name(PageMode::NAMES[view.mode as usize]))?;
        }
        if let Some(layout) = view.layout {
            set_once(catalog, "PageLayout", Object::name(PageLayout::NAMES[layout as usize]))?;
        }
        let preferences = view.preferences.to_dictionary(view.mode, targets.pages.len(), self.version())?;
        if !preferences.is_empty() {
            set_once(catalog, "ViewerPreferences", preferences)?;
        }
        match &view.open {
            None => {}
            Some(Target::Destination(destination)) => {
                set_once(catalog, "OpenAction", destination.to_object(targets.page(destination.page)?))?;
            }
            // Names of destinations are only allowed within actions.
            Some(target) => {
                set_once(catalog, "OpenAction", Action::from(target.clone()).write(targets)?)?;
            }
        }
        if !view.events.is_empty() {
            let mut d = Dictionary::new();
            for (event, script) in &view.events {
                d.set(event.key(), script_action(script, &targets.known.scripts)?);
            }
            set_once(catalog, "AA", d)?;
        }
        if let Some(uri) = &view.base_uri {
            set_once(catalog, "URI", Dictionary::new().with("Base", PdfString::literal(uri_ascii(uri))))?;
        }
        if view.threads.is_empty() {
            return Ok(());
        }
        let mut threads = Vec::with_capacity(view.threads.len());
        for thread in view.threads {
            let ids: Vec<ObjectId> = thread.beads.iter().map(|b| b.id).collect();
            let Some(&first) = ids.first() else { return Err(err("an article shall have at least one part (12.4.3)")) };
            for (index, bead) in thread.beads.iter().enumerate() {
                let page = bead.page.ok_or_else(|| err("a page with a part of an article was not added"))?;
                let d = Dictionary::new()
                    .with("Type", Object::name("Bead"))
                    .with("T", thread.id)
                    .with("N", ids[(index + 1) % ids.len()])
                    .with("V", ids[(index + ids.len() - 1) % ids.len()])
                    .with("P", page)
                    .with("R", bead.rect.to_object());
                self.set_object(bead.id, d)?;
            }
            let d = Dictionary::new().with("Type", Object::name("Thread")).with("F", first).with("I", thread.info);
            self.set_object(thread.id, d)?;
            threads.push(thread.id.into());
        }
        let threads = self.add_object(Object::Array(threads));
        set_once(catalog, "Threads", threads)
    }
}
