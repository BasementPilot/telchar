//! Rich media (ISO 32000-2 13.7, PDF 2.0): annotations that play sound, video
//! and 3D artwork with scripts and other files.
//!
//! ```
//! use telchar_document::{
//!     Annotation, AttachedFile, Document, DocumentBuilder, FormBuilder, PageBuilder, Rect, RichMedia,
//!     RichMediaAnnotation, RichMediaConfiguration, RichMediaKind,
//! };
//!
//! # fn main() -> Result<(), telchar_syntax::Error> {
//! let mut doc = DocumentBuilder::new();
//! let video = AttachedFile::embedded("flight.mp4", b"...".to_vec()).with_media_type("video/mp4");
//! let video = doc.add_file(&video)?;
//! let media = RichMedia::new(RichMediaConfiguration::new(RichMediaKind::Video).with_instance(video));
//! let media = doc.add_rich_media(&media)?;
//!
//! let rect = Rect::new(50.0, 50.0, 250.0, 170.0);
//! let mut poster = FormBuilder::new(rect);
//! poster.content().rectangle(rect).stroke();
//! let poster = doc.add_form(poster)?;
//! let mut page = PageBuilder::new(Rect::from_size(300.0, 220.0));
//! let annotation = Annotation::rich_media(RichMediaAnnotation::new(rect, poster, media)).with_contents("A flight");
//! page.add_annotation(&mut doc, annotation)?;
//! doc.add_page(page)?;
//! let bytes = doc.finish()?;
//! assert_eq!(Document::open(&bytes)?.check(), []);
//! # Ok(())
//! # }
//! ```

use crate::annotation::{Annotation, AnnotationId, AnnotationKind};
use crate::artwork::{ActivateWhen, ActivePresentation, Animation, DeactivateWhen, ViewList};
use crate::attachment::FileId;
use crate::builder::DocumentBuilder;
use crate::geometry::{Rect, number};
use crate::media::{set, typed};
use crate::navigation::build_tree;
use crate::structure::err;
use crate::view3d::{InstanceIndex, View3D, ViewContext};
use std::collections::BTreeMap;
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result, encode_text_string};

/// The kind of rich media (Tables 342 and 343).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RichMediaKind {
    /// 3D artwork.
    Artwork,
    /// Sound.
    Sound,
    /// Video.
    Video,
}

impl RichMediaKind {
    pub(crate) const NAMES: [&'static str; 3] = ["3D", "Sound", "Video"];

    fn name(self) -> Object {
        Object::name(Self::NAMES[self as usize])
    }
}

/// A file that is played (Table 343).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RichMediaInstance {
    /// `Subtype`: what the file contains.
    pub kind: RichMediaKind,
    /// `Asset`: the embedded file.
    pub asset: FileId,
}

/// A scene: the files that are loaded together (Table 342).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichMediaConfiguration {
    /// `Subtype`: the main kind of content, for the user interface.
    pub kind: RichMediaKind,
    /// `Name`: a unique name for users.
    pub name: Option<String>,
    /// `Instances`
    pub instances: Vec<RichMediaInstance>,
}

impl RichMediaConfiguration {
    /// A scene without files.
    #[must_use]
    pub fn new(kind: RichMediaKind) -> Self {
        Self { kind, name: None, instances: Vec::new() }
    }

    /// Adds a file of the same kind as the scene.
    #[must_use]
    pub fn with_instance(mut self, asset: FileId) -> Self {
        self.instances.push(RichMediaInstance { kind: self.kind, asset });
        self
    }

    /// Sets the name.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

/// The content of rich media annotations (Table 341).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RichMedia {
    /// `Configurations`: the scenes. The first one is loaded unless the
    /// annotation selects another.
    pub configurations: Vec<RichMediaConfiguration>,
    /// `Assets`: further files that the media or scripts use. Those of the
    /// instances are added automatically.
    ///
    /// The name of a file is a relative URI of 1 to 255 characters, without
    /// any of `:*"<>|` and without a full stop at the end.
    pub assets: Vec<FileId>,
    /// `Views`: the views of 3D artwork.
    pub views: Vec<View3D>,
}

impl RichMedia {
    /// Content with one scene.
    #[must_use]
    pub fn new(configuration: RichMediaConfiguration) -> Self {
        Self { configurations: vec![configuration], assets: Vec::new(), views: Vec::new() }
    }

    /// Adds a scene.
    #[must_use]
    pub fn with_configuration(mut self, configuration: RichMediaConfiguration) -> Self {
        self.configurations.push(configuration);
        self
    }

    /// Adds a file that the media or scripts use.
    #[must_use]
    pub fn with_asset(mut self, asset: FileId) -> Self {
        self.assets.push(asset);
        self
    }

    /// Adds a view of 3D artwork.
    #[must_use]
    pub fn with_view(mut self, view: View3D) -> Self {
        self.views.push(view);
        self
    }
}

/// Content that was added with [`DocumentBuilder::add_rich_media`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RichMediaId(pub(crate) ObjectId);

#[derive(Debug)]
struct Entry {
    configurations: Vec<ObjectId>,
    instances: Vec<Vec<ObjectId>>,
    assets: Vec<FileId>,
    views: ViewList,
}

/// What the builder knows about rich media.
#[derive(Debug, Default)]
pub(crate) struct RichMediaState {
    contents: BTreeMap<RichMediaId, Entry>,
    annotations: BTreeMap<ObjectId, RichMediaId>,
}

impl RichMediaState {
    /// The views of each annotation.
    pub(crate) fn views(&self) -> impl Iterator<Item = (ObjectId, &ViewList)> {
        self.annotations.iter().filter_map(|(id, media)| Some((*id, &self.contents.get(media)?.views)))
    }

    /// The instances of each annotation.
    pub(crate) fn instances(&self) -> impl Iterator<Item = (ObjectId, &Vec<Vec<ObjectId>>)> {
        self.annotations.iter().filter_map(|(id, media)| Some((*id, &self.contents.get(media)?.instances)))
    }
}

/// Why a string cannot be the name of an asset (13.7.2.3.2).
pub(crate) fn asset_name_problem(name: &str) -> Option<&'static str> {
    if !(1..=255).contains(&name.chars().count()) {
        Some("shall have 1 to 255 characters")
    } else if name.contains([':', '*', '"', '<', '>', '|', '\0']) {
        Some("shall not have any of the characters :*\"<>|")
    } else if name.ends_with('.') {
        Some("shall not end with a full stop")
    } else if !name.bytes().all(|b| b.is_ascii_graphic()) {
        Some("shall be a relative URI, with other characters and spaces as % and their code")
    } else {
        None
    }
}

/// How rich media are activated, shown and deactivated (Tables 334 to 338).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RichMediaSettings {
    /// `Condition` of `Activation`
    pub activate: ActivateWhen,
    /// `Condition` of `Deactivation`; explicitly without one.
    pub deactivate: Option<DeactivateWhen>,
    /// `Animation`: how animations of 3D artwork are played.
    pub animation: Option<Animation>,
    /// `View`: the index of the first view; 0 without one.
    pub view: Option<usize>,
    /// `Configuration`: the index of the scene; 0 without one.
    pub configuration: Option<usize>,
    /// `Scripts`: files with programs that run when the media are activated.
    /// They are also assets.
    pub scripts: Vec<FileId>,
    /// `Presentation`: how the media are shown.
    pub presentation: Option<ActivePresentation>,
    /// `PassContextClick`: whether the player gets clicks of the right mouse
    /// button.
    pub pass_context_click: bool,
}

/// Plays rich media on a page (13.7.2).
#[derive(Debug, Clone, PartialEq)]
pub struct RichMediaAnnotation {
    /// The area.
    pub rect: Rect,
    /// A form XObject that is shown until the media are activated, and by
    /// viewers that cannot play them.
    pub form: ObjectId,
    /// `RichMediaContent`: what is played. Several annotations can have the
    /// same content.
    pub content: RichMediaId,
    /// `RichMediaSettings`: when and how it is played.
    pub settings: Option<RichMediaSettings>,
}

impl RichMediaAnnotation {
    /// Plays media when a user activates them.
    #[must_use]
    pub fn new(rect: Rect, form: ObjectId, content: RichMediaId) -> Self {
        Self { rect, form, content, settings: None }
    }

    /// Sets when and how the media are played.
    #[must_use]
    pub fn with_settings(mut self, settings: RichMediaSettings) -> Self {
        self.settings = Some(settings);
        self
    }

    /// The entries of Table 333.
    pub(crate) fn entries(&self, doc: &mut DocumentBuilder, id: ObjectId) -> Result<Dictionary> {
        let Some(entry) = doc.rich_media.contents.get(&self.content) else {
            return Err(err("the rich media were not added to this document"));
        };
        let mut d =
            Dictionary::new().with("Subtype", Object::name("RichMedia")).with("RichMediaContent", self.content.0);
        set(&mut d, "RichMediaSettings", self.settings.as_ref().map(|s| s.to_dictionary(entry)).transpose()?);
        doc.rich_media.annotations.insert(id, self.content);
        Ok(d)
    }
}

impl RichMediaSettings {
    fn to_dictionary(&self, content: &Entry) -> Result<Dictionary> {
        let mut activation = typed("RichMediaActivation").with("Condition", self.activate.name());
        let keys = ["RichMediaAnimation", "PlayCount", "Speed"];
        set(&mut activation, "Animation", self.animation.map(|a| a.to_dictionary(keys)).transpose()?);
        if let Some(view) = self.view {
            let view = content.views.get(view);
            let (view, _) = view.ok_or_else(|| err("the rich media do not have this view (View, Table 335)"))?;
            activation.set("View", *view);
        }
        if let Some(configuration) = self.configuration {
            let configuration = content.configurations.get(configuration).copied();
            let missing = || err("the rich media do not have this configuration (Configuration, Table 335)");
            activation.set("Configuration", configuration.ok_or_else(missing)?);
        }
        if !self.scripts.is_empty() {
            if self.scripts.iter().any(|s| !content.assets.contains(s)) {
                return Err(err("the scripts of rich media shall also be assets (Scripts, Table 335)"));
            }
            activation.set("Scripts", Object::Array(self.scripts.iter().map(|s| s.0.into()).collect()));
        }
        if self.presentation.is_some() || self.pass_context_click {
            let shown = self.presentation.unwrap_or_default();
            let mut presentation = typed("RichMediaPresentation");
            shown.write_window(&mut presentation)?;
            set(&mut presentation, "NavigationPane", shown.navigation_pane);
            set(&mut presentation, "Toolbar", shown.toolbar);
            set(&mut presentation, "PassContextClick", self.pass_context_click.then_some(true));
            activation.set("Presentation", presentation);
        }
        let mut d = typed("RichMediaSettings").with("Activation", activation);
        if let Some(deactivate) = self.deactivate {
            d.set("Deactivation", typed("RichMediaDeactivation").with("Condition", deactivate.name()));
        }
        Ok(d)
    }
}

impl Annotation {
    /// Plays rich media.
    #[must_use]
    pub fn rich_media(media: RichMediaAnnotation) -> Self {
        Self::new(AnnotationKind::RichMedia(media))
    }
}

impl DocumentBuilder {
    /// The name of an asset, which is that of the embedded file.
    fn asset_name(&self, file: FileId) -> Result<String> {
        self.file(file)?;
        let spec = self.object(file.0).and_then(IndirectBody::dictionary);
        let spec = spec.filter(|d| d.contains_key("EF"));
        let name = spec.and_then(|d| match d.get("UF") {
            Some(Object::String(name)) => telchar_syntax::decode_text_string(name.as_bytes()).ok(),
            _ => None,
        });
        let name = name.ok_or_else(|| err("the assets of rich media shall be embedded files (Table 341)"))?.text;
        match asset_name_problem(&name) {
            Some(problem) => Err(err(format!("the name '{name}' of an asset {problem} (13.7.2.3.2)"))),
            // This is how names with a SOLIDUS are written.
            None if name.contains('\\') => Err(err(format!("the asset '{name}' shall not be in a folder"))),
            None => Ok(name),
        }
    }

    /// Adds the content of rich media annotations.
    pub fn add_rich_media(&mut self, media: &RichMedia) -> Result<RichMediaId> {
        self.require_version(2, 0, "rich media (13.7)")?;
        let mut assets: BTreeMap<Vec<u8>, FileId> = BTreeMap::new();
        let instances = media.configurations.iter().flat_map(|c| &c.instances).map(|i| i.asset);
        for file in instances.chain(media.assets.iter().copied()) {
            let name = self.asset_name(file)?;
            if assets.insert(encode_text_string(&name).as_bytes().to_vec(), file).is_some_and(|other| other != file) {
                return Err(err(format!("two assets of rich media have the name '{name}' (13.7.2.3.2)")));
            }
        }
        for (i, configuration) in media.configurations.iter().enumerate() {
            if configuration.instances.is_empty() {
                return Err(err("a configuration of rich media needs an instance (Instances, Table 342)"));
            }
            let name = &configuration.name;
            if name.is_some() && media.configurations[..i].iter().any(|c| c.name == *name) {
                return Err(err("the names of rich media configurations shall be unique (Name, Table 342)"));
            }
        }
        for (i, view) in media.views.iter().enumerate() {
            if media.views[..i].iter().any(|v| v.reference() == view.reference()) {
                return Err(err(format!("two 3D views have the name '{}' (IN, Table 315)", view.reference())));
            }
        }

        // The views refer to instances, which are written after all checks.
        let instances: Vec<Vec<ObjectId>> =
            media.configurations.iter().map(|c| c.instances.iter().map(|_| self.reserve()).collect()).collect();
        let context = ViewContext { doc: self, instances: Some(&instances), is_prc: false };
        let views = media.views.iter().map(|v| v.to_dictionary(&context)).collect::<Result<Vec<_>>>();
        for (configuration, ids) in media.configurations.iter().zip(&instances) {
            for (instance, &id) in configuration.instances.iter().zip(ids) {
                let d = typed("RichMediaInstance").with("Subtype", instance.kind.name());
                self.set_object(id, d.with("Asset", instance.asset.0))?;
            }
        }
        let names = media.views.iter().map(|v| v.reference().to_owned());
        let views: ViewList = views?.into_iter().map(|v| self.add_object(v)).zip(names).collect();
        let mut configurations = Vec::with_capacity(instances.len());
        for (configuration, ids) in media.configurations.iter().zip(&instances) {
            let mut d = typed("RichMediaConfiguration").with("Subtype", configuration.kind.name());
            set(&mut d, "Name", configuration.name.as_deref().map(encode_text_string));
            d.set("Instances", Object::Array(ids.iter().map(|id| (*id).into()).collect()));
            configurations.push(self.add_object(d));
        }

        let mut d = typed("RichMediaContent");
        if !assets.is_empty() {
            let entries = assets
                .iter()
                .map(|(name, file)| (Object::String(telchar_syntax::PdfString::literal(name.clone())), file.0.into()));
            let tree = build_tree(entries.collect(), false, &mut |d| self.add_object(d));
            d.set("Assets", tree);
        }
        if !configurations.is_empty() {
            d.set("Configurations", Object::Array(configurations.iter().map(|id| (*id).into()).collect()));
        }
        if !views.is_empty() {
            d.set("Views", Object::Array(views.iter().map(|(id, _)| (*id).into()).collect()));
        }
        let id = RichMediaId(self.add_object(d));
        let assets = assets.into_values().collect();
        self.rich_media.contents.insert(id, Entry { configurations, instances, assets, views });
        Ok(id)
    }
}

/// A value for [`RichMediaCommand::arguments`] (Table 223).
#[derive(Debug, Clone, PartialEq)]
pub enum CommandArgument {
    /// Text.
    Text(String),
    /// An integer.
    Integer(i64),
    /// A number.
    Number(f64),
    /// A truth value.
    Boolean(bool),
}

/// Sends a command to rich media (12.6.4.18, PDF 2.0).
#[derive(Debug, Clone, PartialEq)]
pub struct RichMediaCommand {
    /// `TA`: the annotation.
    pub annotation: AnnotationId,
    /// `TI`: the instance; the first one without one.
    pub instance: Option<InstanceIndex>,
    /// `C`: the name of the function or command.
    pub command: String,
    /// `A`: its arguments.
    pub arguments: Vec<CommandArgument>,
}

impl RichMediaCommand {
    /// A command without arguments.
    #[must_use]
    pub fn new(annotation: AnnotationId, command: impl Into<String>) -> Self {
        Self { annotation, instance: None, command: command.into(), arguments: Vec::new() }
    }

    /// Adds an argument.
    #[must_use]
    pub fn with_argument(mut self, argument: CommandArgument) -> Self {
        self.arguments.push(argument);
        self
    }

    /// `CMD` (Table 223).
    pub(crate) fn to_dictionary(&self) -> Result<Dictionary> {
        if self.command.is_empty() {
            return Err(err("a command to rich media needs a name (C, Table 223)"));
        }
        let mut d = typed("RichMediaCommand").with("C", encode_text_string(&self.command));
        let mut arguments = Vec::with_capacity(self.arguments.len());
        for argument in &self.arguments {
            arguments.push(match argument {
                CommandArgument::Text(text) => encode_text_string(text).into(),
                CommandArgument::Integer(value) => Object::Integer(*value),
                CommandArgument::Number(value) if value.is_finite() => number(*value),
                CommandArgument::Number(_) => {
                    return Err(err("the arguments of a command shall be finite (Table 223)"));
                }
                CommandArgument::Boolean(value) => (*value).into(),
            });
        }
        match arguments.len() {
            0 => {}
            1 => d.set("A", arguments.remove(0)),
            _ => d.set("A", Object::Array(arguments)),
        }
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_assets() {
        for good in ["3D.prc", "a", "my%20film.mp4", &"x".repeat(255)] {
            assert_eq!(asset_name_problem(good), None, "{good}");
        }
        for bad in ["", "a:b", "a*", "\"", "<", ">", "a|b", "end.", "my film.mp4", "ü", "\0", &"x".repeat(256)] {
            assert!(asset_name_problem(bad).is_some(), "{bad}");
        }
    }
}
