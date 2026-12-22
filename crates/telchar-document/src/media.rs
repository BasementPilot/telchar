//! Playing sound, video and other media (ISO 32000-2 13.2): renditions, and
//! the screen annotations that they play in (12.5.6.18).
//!
//! A rendition says what is played, how and where. An action
//! ([`Action::Rendition`]) starts it and ties it to a screen annotation.
//! Telchar embeds media as they are; it does not read or convert them.
//!
//! ```
//! use telchar_document::{
//!     Action, Annotation, AttachedFile, Document, DocumentBuilder, FormBuilder, MediaClip, PageBuilder, PlayOptions,
//!     Rect, Rendition, RenditionOperation, ScreenAnnotation,
//! };
//!
//! # fn main() -> Result<(), telchar_syntax::Error> {
//! let mut doc = DocumentBuilder::new();
//! let sound = doc.add_file(&AttachedFile::embedded("horn.wav", b"RIFF...".to_vec()))?;
//! let play = PlayOptions { volume: Some(80), ..PlayOptions::default() };
//! let horn = Rendition::media(MediaClip::file(sound, "audio/x-wav")).with_name("Horn").with_play(play);
//! let horn = doc.add_rendition(&horn)?;
//!
//! let rect = Rect::new(50.0, 50.0, 150.0, 90.0);
//! let mut look = FormBuilder::new(rect);
//! look.content().rectangle(rect).stroke();
//! let look = doc.add_form(look)?;
//! let mut page = PageBuilder::new(Rect::from_size(200.0, 200.0));
//! let screen = Annotation::screen(ScreenAnnotation::new(rect, look)).with_contents("Plays a horn");
//! let screen = page.add_annotation(&mut doc, screen)?;
//! doc.set_annotation_action(screen, Action::rendition(RenditionOperation::Play(horn), screen))?;
//! doc.add_page(page)?;
//! let bytes = doc.finish()?;
//! assert_eq!(Document::open(&bytes)?.check(), []);
//! # Ok(())
//! # }
//! ```

use crate::action::{Action, EcmaScript, WidgetEvent};
use crate::annotation::{Annotation, AnnotationId, AnnotationKind};
use crate::attachment::FileId;
use crate::builder::DocumentBuilder;
use crate::geometry::{Rect, number, numbers};
use crate::language::{MultiLanguageText, is_language_identifier};
use crate::structure::err;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::Version;
use telchar_syntax::{Dictionary, Name, Object, ObjectId, PdfString, Result, encode_text_string};

/// Options in the two groups of 13.2.2. If a viewer cannot honour a required
/// option, it does not play the media; it ignores preferred options that it
/// cannot honour. A required option takes precedence over the same preferred
/// one.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaOptions<T> {
    /// `MH`
    pub required: T,
    /// `BE`
    pub preferred: T,
}

impl<T: Default> MediaOptions<T> {
    /// Options that the viewer shall honour.
    #[must_use]
    pub fn required(options: T) -> Self {
        Self { required: options, preferred: T::default() }
    }

    /// Options that the viewer honours if it can.
    #[must_use]
    pub fn preferred(options: T) -> Self {
        Self { required: T::default(), preferred: options }
    }
}

impl<T: Default> From<T> for MediaOptions<T> {
    /// Preferred options.
    fn from(options: T) -> Self {
        Self::preferred(options)
    }
}

impl<T> MediaOptions<T> {
    /// Sets `MH` and `BE`.
    fn write(&self, d: &mut Dictionary, entries: impl Fn(&T) -> Result<Dictionary>) -> Result<()> {
        for (key, options) in [("MH", &self.required), ("BE", &self.preferred)] {
            let entries = entries(options)?;
            if !entries.is_empty() {
                d.set(key, entries);
            }
        }
        Ok(())
    }
}

/// Sets an entry if there is a value.
pub(crate) fn set<T: Into<Object>>(d: &mut Dictionary, key: &'static str, value: Option<T>) {
    if let Some(value) = value {
        d.set(key, value);
    }
}

/// A dictionary with a `Type`.
pub(crate) fn typed(name: &'static str) -> Dictionary {
    Dictionary::new().with("Type", Object::name(name))
}

/// The components of a `DeviceRGB` colour.
pub(crate) fn rgb(color: [f64; 3]) -> Result<Object> {
    if color.iter().all(|v| (0.0..=1.0).contains(v)) {
        Ok(numbers(&color))
    } else {
        Err(err("the components of a colour shall be between 0 and 1"))
    }
}

/// A text string in UTF-16BE, also if it is ASCII.
pub(crate) fn utf16(text: &str) -> PdfString {
    let mut bytes = vec![0xFE, 0xFF];
    text.encode_utf16().for_each(|unit| bytes.extend(unit.to_be_bytes()));
    PdfString::hex(bytes)
}

fn seconds(value: f64) -> Result<Dictionary> {
    if !value.is_finite() || value < 0.0 {
        return Err(err("a time span shall not be negative (Table 300)"));
    }
    Ok(typed("Timespan").with("S", Object::name("S")).with("V", number(value)))
}

/// A monitor of the computer (Table 304).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Monitor {
    /// The one with the largest part of the document window.
    #[default]
    Document,
    /// The one with the smallest part of the document window.
    OtherThanDocument,
    /// The primary one.
    Primary,
    /// The one with the greatest colour depth.
    Deepest,
    /// The one with the greatest area.
    Largest,
    /// The one with the greatest height.
    Tallest,
    /// The one with the greatest width.
    Widest,
}

/// A range of versions of a program (Table 303).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoftwareIdentifier {
    /// The name, such as `ADBE_Acrobat`. Names are registered like other
    /// second-class names (Annex E).
    pub name: String,
    /// `L`: the lowest version, with the major version first. An empty list
    /// is higher than any version.
    pub from: Vec<u32>,
    /// `LI`: whether that version is included.
    pub including_from: bool,
    /// `H`: the highest version; an empty list for any.
    pub to: Vec<u32>,
    /// `HI`: whether that version is included.
    pub including_to: bool,
    /// `OS`: operating systems by their names in SMIL; none for all.
    pub systems: Vec<String>,
}

/// Compares version arrays (13.2.7.4.4).
pub(crate) fn compare_versions(a: &[i64], b: &[i64]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => {
            let at = |v: &[i64], i: usize| v.get(i).copied().unwrap_or(0);
            (0..a.len().max(b.len())).map(|i| at(a, i).cmp(&at(b, i))).find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
        }
    }
}

fn wide(version: &[u32]) -> Vec<i64> {
    version.iter().copied().map(i64::from).collect()
}

impl SoftwareIdentifier {
    /// The scheme of the URIs of programs (13.2.7.4.3).
    pub(crate) const SCHEME: &'static str = "vnd.adobe.swname:";

    /// All versions of a program on all systems.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            from: vec![0],
            including_from: true,
            to: Vec::new(),
            including_to: true,
            systems: Vec::new(),
        }
    }

    /// Only this version and later ones.
    #[must_use]
    pub fn since(mut self, version: impl Into<Vec<u32>>) -> Self {
        self.from = version.into();
        self
    }

    /// Only this version and earlier ones.
    #[must_use]
    pub fn up_to(mut self, version: impl Into<Vec<u32>>) -> Self {
        self.to = version.into();
        self
    }

    /// Whether a version of the program on an operating system matches
    /// (13.2.7.4.2).
    #[must_use]
    pub fn matches(&self, name: &str, version: &[u32], system: &str) -> bool {
        let version = wide(version);
        let above = match compare_versions(&version, &wide(&self.from)) {
            Ordering::Greater => true,
            Ordering::Equal => self.including_from,
            Ordering::Less => false,
        };
        let below = match compare_versions(&version, &wide(&self.to)) {
            Ordering::Less => true,
            Ordering::Equal => self.including_to,
            Ordering::Greater => false,
        };
        self.name == name && above && below && (self.systems.is_empty() || self.systems.iter().any(|s| s == system))
    }

    fn to_dictionary(&self) -> Result<Dictionary> {
        if self.name.is_empty() {
            return Err(err("a program needs a name (U, Table 303)"));
        }
        if compare_versions(&wide(&self.from), &wide(&self.to)) == Ordering::Greater {
            return Err(err("the highest version shall not be less than the lowest one (13.2.7.4.4)"));
        }
        let mut uri = Self::SCHEME.as_bytes().to_vec();
        for byte in self.name.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                uri.push(byte);
            } else {
                uri.extend_from_slice(format!("%{byte:02X}").as_bytes());
            }
        }
        let version = |v: &[u32]| Object::Array(v.iter().map(|&n| Object::from(n)).collect());
        let mut d = typed("SoftwareIdentifier").with("U", PdfString::literal(uri));
        if self.from != [0] {
            d.set("L", version(&self.from));
        }
        if !self.to.is_empty() {
            d.set("H", version(&self.to));
        }
        set(&mut d, "LI", (!self.including_from).then_some(false));
        set(&mut d, "HI", (!self.including_to).then_some(false));
        if !self.systems.is_empty() {
            let unique: BTreeSet<&String> = self.systems.iter().collect();
            if unique.len() != self.systems.len() || self.systems.iter().any(|s| s.is_empty() || !s.is_ascii()) {
                return Err(err("operating systems have different ASCII names (OS, Table 303)"));
            }
            let names = self.systems.iter().map(|s| PdfString::literal(s.clone().into_bytes()).into());
            d.set("OS", Object::Array(names.collect()));
        }
        Ok(d)
    }
}

/// Which programs play the media (Table 301).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaPlayers {
    /// `MU`: one of these shall be used, if there are any.
    pub required: Vec<SoftwareIdentifier>,
    /// `A`: these can be used. Ignored if there are required ones.
    pub allowed: Vec<SoftwareIdentifier>,
    /// `NU`: these shall not be used.
    pub forbidden: Vec<SoftwareIdentifier>,
}

impl MediaPlayers {
    fn names_players(&self) -> bool {
        !self.required.is_empty() || !self.allowed.is_empty()
    }

    fn to_dictionary(&self) -> Result<Dictionary> {
        let mut d = typed("MediaPlayers");
        for (key, players) in [("MU", &self.required), ("A", &self.allowed), ("NU", &self.forbidden)] {
            if !players.is_empty() {
                let player =
                    |p: &SoftwareIdentifier| Ok(typed("MediaPlayerInfo").with("PID", p.to_dictionary()?).into());
                d.set(key, Object::Array(players.iter().map(player).collect::<Result<_>>()?));
            }
        }
        Ok(d)
    }
}

/// What a viewer and its user need so that a rendition is played (Table 279).
/// `None` and empty lists mean that it does not matter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaCriteria {
    /// `A`: whether the user wants audio descriptions.
    pub audio_descriptions: Option<bool>,
    /// `C`: whether the user wants text captions.
    pub captions: Option<bool>,
    /// `O`: whether the user wants audio overdubs.
    pub overdubs: Option<bool>,
    /// `S`: whether the user wants subtitles.
    pub subtitles: Option<bool>,
    /// `R`: the least bandwidth in bits per second.
    pub bandwidth: Option<u32>,
    /// `D`: the least colour depth of a monitor, in bits.
    pub color_depth: Option<(u32, Monitor)>,
    /// `Z`: the least width and height of a monitor, in pixels.
    pub screen_size: Option<(u32, u32, Monitor)>,
    /// `V`: the viewer is one of these programs.
    pub viewers: Vec<SoftwareIdentifier>,
    /// `P`: the lowest and the highest PDF version that the viewer supports.
    pub versions: Option<(Version, Option<Version>)>,
    /// `L`: the language of the viewer is one of these.
    pub languages: Vec<String>,
}

impl MediaCriteria {
    /// `C` of `MH` or `BE` (Table 278).
    fn entries(&self) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        set(&mut d, "A", self.audio_descriptions);
        set(&mut d, "C", self.captions);
        set(&mut d, "O", self.overdubs);
        set(&mut d, "S", self.subtitles);
        set(&mut d, "R", self.bandwidth);
        if let Some((bits, monitor)) = self.color_depth {
            if bits == 0 {
                return Err(err("the colour depth shall be positive (Table 280)"));
            }
            d.set("D", typed("MinBitDepth").with("V", bits).with("M", monitor as i64));
        }
        if let Some((width, height, monitor)) = self.screen_size {
            let size = Object::Array(vec![width.into(), height.into()]);
            d.set("Z", typed("MinScreenSize").with("V", size).with("M", monitor as i64));
        }
        if !self.viewers.is_empty() {
            let viewers = self.viewers.iter().map(|v| Ok(v.to_dictionary()?.into()));
            d.set("V", Object::Array(viewers.collect::<Result<_>>()?));
        }
        if let Some((from, to)) = self.versions {
            if to.is_some_and(|to| to < from) {
                return Err(err("the highest PDF version shall not be less than the lowest one (P, Table 279)"));
            }
            let versions = [Some(from), to].into_iter().flatten();
            let name = |v: Version| Ok(Name::new(v.to_string().into_bytes())?.into());
            d.set("P", Object::Array(versions.map(name).collect::<Result<_>>()?));
        }
        if !self.languages.is_empty() {
            if let Some(bad) = self.languages.iter().find(|l| l.is_empty() || !is_language_identifier(l)) {
                return Err(err(format!("'{bad}' is not a language identifier (14.9.2.2)")));
            }
            d.set("L", Object::Array(self.languages.iter().map(|l| encode_text_string(l).into()).collect()));
        }
        if d.is_empty() {
            return Ok(d);
        }
        d.set("Type", Object::name("MediaCriteria"));
        Ok(Dictionary::new().with("C", d))
    }
}

/// When a viewer may write media into a temporary file (Table 286).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TemporaryFiles {
    /// Never. Media that need such a file are not played then.
    #[default]
    Never,
    /// If the document permits extracting its content.
    IfExtractable,
    /// If the document permits extracting its content, or that for
    /// accessibility.
    IfAccessible,
    /// Always.
    Always,
}

impl TemporaryFiles {
    pub(crate) const NAMES: [&'static str; 4] = ["TEMPNEVER", "TEMPEXTRACT", "TEMPACCESS", "TEMPALWAYS"];
}

/// A place in a medium (13.2.6.2).
#[derive(Debug, Clone, PartialEq)]
pub enum MediaOffset {
    /// After this number of seconds.
    Time(f64),
    /// A frame, counted from 0.
    Frame(u32),
    /// A named place.
    Marker(String),
}

impl MediaOffset {
    fn to_dictionary(&self) -> Result<Dictionary> {
        let d = typed("MediaOffset");
        Ok(match self {
            Self::Time(time) => d.with("S", Object::name("T")).with("T", seconds(*time)?),
            Self::Frame(frame) => d.with("S", Object::name("F")).with("F", *frame),
            Self::Marker(marker) => d.with("S", Object::name("M")).with("M", encode_text_string(marker)),
        })
    }
}

/// The part of a clip that is played (Table 289).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaRange {
    /// `B`: the begin; the start of the clip without one.
    pub begin: Option<MediaOffset>,
    /// `E`: the end; the end of the clip without one.
    pub end: Option<MediaOffset>,
}

impl MediaRange {
    fn entries(&self) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        set(&mut d, "B", self.begin.as_ref().map(MediaOffset::to_dictionary).transpose()?);
        set(&mut d, "E", self.end.as_ref().map(MediaOffset::to_dictionary).transpose()?);
        Ok(d)
    }
}

/// Where the data of a clip are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaSource {
    /// A file: embedded, next to the document or on a server.
    File(FileId),
    /// A form XObject, which the viewer draws itself.
    Form(ObjectId),
}

/// The data of a clip, or a part of another clip (13.2.4).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MediaClipKind {
    /// Media clip data (Table 285).
    Data {
        /// The data.
        source: MediaSource,
        /// `CT`: the media type, such as `video/mp4`. Not for form XObjects.
        media_type: Option<String>,
        /// `P`: whether the viewer may write a temporary file.
        temporary_files: TemporaryFiles,
        /// `PL`: which programs play it.
        players: Option<MediaPlayers>,
        /// `BU`: an absolute URL to which relative ones in the data refer.
        base_url: MediaOptions<Option<String>>,
    },
    /// A media clip section (Table 288).
    Section {
        /// The other clip.
        of: Box<MediaClip>,
        /// The part of it.
        range: MediaOptions<MediaRange>,
    },
}

/// What a rendition plays (13.2.4).
#[derive(Debug, Clone, PartialEq)]
pub struct MediaClip {
    /// `N`: a name for users.
    pub name: Option<String>,
    /// `Alt`: descriptions for users who cannot see or hear it.
    pub description: Option<MultiLanguageText>,
    /// The data.
    pub kind: MediaClipKind,
}

impl MediaClip {
    /// How often a clip can be a section of another one. The standard has no
    /// limit.
    pub(crate) const MAX_SECTIONS: usize = 32;

    fn data(source: MediaSource, media_type: Option<String>) -> Self {
        let kind = MediaClipKind::Data {
            source,
            media_type,
            temporary_files: TemporaryFiles::Never,
            players: None,
            base_url: MediaOptions::default(),
        };
        Self { name: None, description: None, kind }
    }

    /// A clip from a file with this media type. The type in the file
    /// specification is not used (13.2.4.2).
    #[must_use]
    pub fn file(file: FileId, media_type: impl Into<String>) -> Self {
        Self::data(MediaSource::File(file), Some(media_type.into()))
    }

    /// A clip that shows a form XObject.
    #[must_use]
    pub fn form(form: ObjectId) -> Self {
        Self::data(MediaSource::Form(form), None)
    }

    /// A part of this clip. Viewers that do not support the offsets play
    /// the whole clip, unless the range is
    /// [required](MediaOptions::required).
    #[must_use]
    pub fn section(self, range: impl Into<MediaOptions<MediaRange>>) -> Self {
        let kind = MediaClipKind::Section { of: Box::new(self), range: range.into() };
        Self { name: None, description: None, kind }
    }

    /// Sets the name.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Describes the clip.
    #[must_use]
    pub fn with_description(mut self, description: MultiLanguageText) -> Self {
        self.description = Some(description);
        self
    }

    /// Sets when the viewer may write a temporary file. Most players of
    /// sound and video need one: without this, Acrobat Reader refuses to play
    /// the clip.
    #[must_use]
    pub fn with_temporary_files(mut self, allowed: TemporaryFiles) -> Self {
        let mut kind = &mut self.kind;
        loop {
            match kind {
                MediaClipKind::Section { of, .. } => kind = &mut of.kind,
                MediaClipKind::Data { temporary_files, .. } => {
                    *temporary_files = allowed;
                    break;
                }
            }
        }
        self
    }

    fn to_dictionary(&self, doc: &DocumentBuilder, depth: usize) -> Result<Dictionary> {
        let mut d = typed("MediaClip");
        match &self.kind {
            MediaClipKind::Data { source, media_type, temporary_files, players, base_url } => {
                d.set("S", Object::name("MCD"));
                match source {
                    MediaSource::File(file) => {
                        doc.file(*file)?;
                        d.set("D", file.0);
                        if media_type.is_none() && !players.as_ref().is_some_and(MediaPlayers::names_players) {
                            return Err(err("a media clip needs its media type or players (13.2.4.2)"));
                        }
                    }
                    MediaSource::Form(form) => {
                        doc.form_box(*form)?;
                        d.set("D", *form);
                        if media_type.is_some() {
                            return Err(err("a form XObject has no media type (CT, Table 285)"));
                        }
                    }
                }
                if let Some(media_type) = media_type {
                    if !is_content_type(media_type) {
                        return Err(err(format!("'{media_type}' is not a media type such as video/mp4 (Table 285)")));
                    }
                    d.set("CT", PdfString::literal(media_type.clone().into_bytes()));
                }
                if *temporary_files != TemporaryFiles::Never {
                    let name = TemporaryFiles::NAMES[*temporary_files as usize];
                    d.set("P", typed("MediaPermissions").with("TF", PdfString::literal(name.as_bytes().to_vec())));
                }
                set(&mut d, "PL", players.as_ref().map(MediaPlayers::to_dictionary).transpose()?);
                base_url.write(&mut d, |url| {
                    let Some(url) = url else { return Ok(Dictionary::new()) };
                    if !is_absolute_url(url) {
                        return Err(err(format!("'{url}' is not an absolute URL in ASCII (BU, Table 287)")));
                    }
                    Ok(Dictionary::new().with("BU", PdfString::literal(url.clone().into_bytes())))
                })?;
            }
            MediaClipKind::Section { of, range } => {
                if depth >= Self::MAX_SECTIONS {
                    return Err(err("too many sections of sections of media clips"));
                }
                d.set("S", Object::name("MCS"));
                d.set("D", of.to_dictionary(doc, depth + 1)?);
                range.write(&mut d, MediaRange::entries)?;
            }
        }
        set(&mut d, "N", self.name.as_deref().map(encode_text_string));
        set(&mut d, "Alt", self.description.as_ref().map(MultiLanguageText::to_object).transpose()?);
        Ok(d)
    }
}

/// A media type with optional parameters (RFC 2045).
pub(crate) fn is_content_type(text: &str) -> bool {
    let token =
        |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?=".contains(&b));
    let (media_type, _) = text.split_once(';').unwrap_or((text, ""));
    let valid = media_type.trim_end().split_once('/').is_some_and(|(a, b)| token(a) && token(b));
    valid && text.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
}

/// Whether this begins with a scheme, in ASCII.
pub(crate) fn is_absolute_url(url: &str) -> bool {
    let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme);
    url.bytes().all(|b| b.is_ascii_graphic())
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
}

/// How media fill the rectangle in which they play (`F`, Table 291).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaFit {
    /// As large as possible without cutting anything off.
    Meet,
    /// The rectangle is full, and what does not fit is cut off.
    Slice,
    /// The rectangle is full, and the proportions change.
    Fill,
    /// The original size, with scroll bars if necessary.
    Scroll,
    /// The original size; what does not fit is cut off.
    Hidden,
    /// As the player does it by default.
    Default,
}

/// How long media play (Table 292).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaDuration {
    /// As long as they are.
    Intrinsic,
    /// Until they are stopped.
    Infinite,
    /// This number of seconds. The last picture stays if they are shorter.
    Seconds(f64),
}

/// How media are played (Table 291). `None` is the default of the standard.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlayOptions {
    /// `V`: the volume in percent of the recorded one.
    pub volume: Option<u32>,
    /// `C`: whether the player shows its controls.
    pub controls: Option<bool>,
    /// `F`: how the media fill the rectangle.
    pub fit: Option<MediaFit>,
    /// `D`: how long they play.
    pub duration: Option<MediaDuration>,
    /// `A`: whether they start by themselves.
    pub auto_play: Option<bool>,
    /// `RC`: how often they play; 0 for ever.
    pub repeat: Option<f64>,
}

impl PlayOptions {
    fn entries(&self) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        set(&mut d, "V", self.volume);
        set(&mut d, "C", self.controls);
        set(&mut d, "F", self.fit.map(|fit| fit as i64));
        if let Some(duration) = self.duration {
            let dict = typed("MediaDuration");
            let dict = match duration {
                MediaDuration::Intrinsic => dict.with("S", Object::name("I")),
                MediaDuration::Infinite => dict.with("S", Object::name("F")),
                MediaDuration::Seconds(time) => dict.with("S", Object::name("T")).with("T", seconds(time)?),
            };
            d.set("D", dict);
        }
        set(&mut d, "A", self.auto_play);
        if let Some(count) = self.repeat {
            if !count.is_finite() || count < 0.0 {
                return Err(err("the number of repetitions shall not be negative (RC, Table 291)"));
            }
            d.set("RC", number(count));
        }
        Ok(d)
    }
}

/// Where a floating window is relative to another one (`P`, Table 295).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowPlace {
    /// At the upper left corner.
    UpperLeft,
    /// At the middle of the upper edge.
    Upper,
    /// At the upper right corner.
    UpperRight,
    /// At the middle of the left edge.
    Left,
    /// In the middle.
    #[default]
    Center,
    /// At the middle of the right edge.
    Right,
    /// At the lower left corner.
    LowerLeft,
    /// At the middle of the lower edge.
    Lower,
    /// At the lower right corner.
    LowerRight,
}

/// What the place of a floating window refers to (`RT`, Table 295).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowOrigin {
    /// The window of the document.
    #[default]
    Document,
    /// The window of the program.
    Application,
    /// All monitors together.
    Desktop,
    /// The monitor in [`ScreenOptions::monitor`].
    Monitor,
}

/// What happens if a floating window is not on the screen (`O`, Table 295).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OffScreen {
    /// Nothing.
    Allow,
    /// It is moved or made smaller.
    #[default]
    Move,
    /// The media are not played.
    Refuse,
}

/// How users can change the size of a floating window (`R`, Table 295).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Resizing {
    /// Not at all.
    #[default]
    Never,
    /// Only with the same proportions.
    Proportional,
    /// Freely.
    Free,
}

/// A window of its own for media (Table 295).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatingWindow {
    /// `D`: the width and height of the media in pixels.
    pub size: (u32, u32),
    /// `RT`: what its place refers to.
    pub origin: WindowOrigin,
    /// `P`: its place.
    pub place: WindowPlace,
    /// `O`: what happens if it is not on the screen.
    pub off_screen: OffScreen,
    /// `T`: whether it has a title bar.
    pub title_bar: bool,
    /// `UC`: whether the title bar has a button to close it.
    pub closable: bool,
    /// `R`: whether users can change the size.
    pub resizing: Resizing,
    /// `TT`: the title. It should tell users that the window only shows
    /// media, because windows can imitate those of other programs.
    pub title: Option<MultiLanguageText>,
}

impl FloatingWindow {
    /// A window with the default options.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            size: (width, height),
            origin: WindowOrigin::default(),
            place: WindowPlace::default(),
            off_screen: OffScreen::default(),
            title_bar: true,
            closable: true,
            resizing: Resizing::default(),
            title: None,
        }
    }

    /// Sets the title.
    #[must_use]
    pub fn with_title(mut self, title: MultiLanguageText) -> Self {
        self.title = Some(title);
        self
    }

    fn to_dictionary(&self) -> Result<Dictionary> {
        if !self.title_bar && self.title.is_some() {
            return Err(err("a window without a title bar has no title (TT, Table 295)"));
        }
        let mut d = typed("FWParams").with("D", Object::Array(vec![self.size.0.into(), self.size.1.into()]));
        d.set("RT", self.origin as i64);
        d.set("P", self.place as i64);
        d.set("O", self.off_screen as i64);
        d.set("T", self.title_bar);
        if self.title_bar {
            d.set("UC", self.closable);
        }
        d.set("R", self.resizing as i64);
        set(&mut d, "TT", self.title.as_ref().map(MultiLanguageText::to_object).transpose()?);
        Ok(d)
    }
}

/// The window in which media play (`W`, Table 294).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaWindow {
    /// A window of its own.
    Floating(FloatingWindow),
    /// The whole screen.
    FullScreen,
    /// None, for sound.
    Hidden,
    /// The rectangle of the screen annotation.
    Annotation,
}

/// Where media are played (Table 294).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScreenOptions {
    /// `W` and `F`: the window; that of the annotation without one.
    pub window: Option<MediaWindow>,
    /// `B`: the colour, in `DeviceRGB`, where the media do not cover the
    /// window.
    pub background: Option<[f64; 3]>,
    /// `O`: the opacity of that colour.
    pub opacity: Option<f64>,
    /// `M`: the monitor for floating windows and the whole screen.
    pub monitor: Option<Monitor>,
}

impl ScreenOptions {
    fn entries(&self) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        if let Some(window) = &self.window {
            let kind = match window {
                MediaWindow::Floating(floating) => {
                    d.set("F", floating.to_dictionary()?);
                    0
                }
                MediaWindow::FullScreen => 1,
                MediaWindow::Hidden => 2,
                MediaWindow::Annotation => 3,
            };
            d.set("W", Object::Integer(kind));
        }
        set(&mut d, "B", self.background.map(rgb).transpose()?);
        if let Some(opacity) = self.opacity {
            if !(0.0..=1.0).contains(&opacity) {
                return Err(err("the opacity of a background shall be between 0 and 1 (O, Table 294)"));
            }
            d.set("O", number(opacity));
        }
        set(&mut d, "M", self.monitor.map(|m| m as i64));
        Ok(d)
    }
}

/// A single medium (Table 282).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaRendition {
    /// `C`: what is played. Only players that need no input can do without.
    pub clip: Option<MediaClip>,
    /// `PL` of `P`: which programs play it.
    pub players: Option<MediaPlayers>,
    /// `P`: how it is played.
    pub play: MediaOptions<PlayOptions>,
    /// `SP`: where it is played.
    pub screen: MediaOptions<ScreenOptions>,
}

/// A single medium, or a choice (13.2.3).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RenditionKind {
    /// A media rendition (Table 282).
    Media(Box<MediaRendition>),
    /// A selector rendition (Table 283): the first of these that the viewer
    /// can play.
    Selector(Vec<RenditionId>),
}

/// What is played, how and where (13.2.3).
#[derive(Debug, Clone, PartialEq)]
pub struct Rendition {
    /// `N`: the name, by which scripts find it (`Renditions`, 7.7.4).
    pub name: Option<String>,
    /// `C`: what the viewer and the user need so that this is played. All of
    /// them have to be met in both groups; the difference is that a viewer
    /// ignores preferred ones that it does not know.
    pub criteria: MediaOptions<MediaCriteria>,
    /// What is played.
    pub kind: RenditionKind,
}

/// A rendition that was added with [`DocumentBuilder::add_rendition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RenditionId(pub(crate) ObjectId);

impl Rendition {
    /// Plays a clip in the rectangle of the screen annotation.
    #[must_use]
    pub fn media(clip: MediaClip) -> Self {
        let media = MediaRendition { clip: Some(clip), ..MediaRendition::default() };
        let kind = RenditionKind::Media(Box::new(media));
        Self { name: None, criteria: MediaOptions::default(), kind }
    }

    /// Plays the first of several renditions that the viewer can play.
    #[must_use]
    pub fn first_of(renditions: impl Into<Vec<RenditionId>>) -> Self {
        Self { name: None, criteria: MediaOptions::default(), kind: RenditionKind::Selector(renditions.into()) }
    }

    /// Sets the name.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets what the viewer and the user need.
    #[must_use]
    pub fn with_criteria(mut self, criteria: MediaCriteria) -> Self {
        self.criteria = MediaOptions::required(criteria);
        self
    }

    /// Sets how it is played. This has no effect on a selector.
    #[must_use]
    pub fn with_play(mut self, options: impl Into<MediaOptions<PlayOptions>>) -> Self {
        if let RenditionKind::Media(media) = &mut self.kind {
            media.play = options.into();
        }
        self
    }

    /// Sets where it is played. This has no effect on a selector.
    #[must_use]
    pub fn with_screen(mut self, options: impl Into<MediaOptions<ScreenOptions>>) -> Self {
        if let RenditionKind::Media(media) = &mut self.kind {
            media.screen = options.into();
        }
        self
    }
}

/// What the builder knows about renditions and the actions of annotations.
#[derive(Debug, Default)]
pub(crate) struct MediaState {
    pub(crate) renditions: BTreeSet<RenditionId>,
    /// The actions of screen annotations.
    pub(crate) actions: BTreeMap<ObjectId, AnnotationActions>,
}

/// `A` and `AA` of an annotation.
#[derive(Debug, Clone, Default)]
pub(crate) struct AnnotationActions {
    pub(crate) activate: Option<Action>,
    pub(crate) events: Vec<(WidgetEvent, Action)>,
}

impl DocumentBuilder {
    /// Requires a version of PDF for `what`.
    pub(crate) fn require_version(&self, major: u8, minor: u8, what: &str) -> Result<()> {
        if self.version() < (Version { major, minor }) {
            return Err(err(format!("{what} requires PDF {major}.{minor}")));
        }
        Ok(())
    }

    /// Adds a rendition. Those with a name are listed in the `Renditions`
    /// name tree, where each name shall be unique.
    pub fn add_rendition(&mut self, rendition: &Rendition) -> Result<RenditionId> {
        self.require_version(1, 5, "a rendition (13.2)")?;
        let mut d = typed("Rendition");
        match &rendition.kind {
            RenditionKind::Media(media) => {
                let MediaRendition { clip, players, play, screen } = &**media;
                d.set("S", Object::name("MR"));
                set(&mut d, "C", clip.as_ref().map(|clip| clip.to_dictionary(self, 0)).transpose()?);
                if clip.is_none() && !players.as_ref().is_some_and(MediaPlayers::names_players) {
                    return Err(err("a rendition without a clip needs players (13.2.3.2)"));
                }
                let mut p = typed("MediaPlayParams");
                set(&mut p, "PL", players.as_ref().map(MediaPlayers::to_dictionary).transpose()?);
                play.write(&mut p, PlayOptions::entries)?;
                let mut sp = typed("MediaScreenParams");
                screen.write(&mut sp, ScreenOptions::entries)?;
                for (key, parameters) in [("P", p), ("SP", sp)] {
                    if parameters.len() > 1 {
                        d.set(key, parameters);
                    }
                }
            }
            RenditionKind::Selector(renditions) => {
                d.set("S", Object::name("SR"));
                if renditions.iter().any(|r| !self.media.renditions.contains(r)) {
                    return Err(err("a rendition was not added to this document"));
                }
                d.set("R", Object::Array(renditions.iter().map(|r| r.0.into()).collect()));
            }
        }
        rendition.criteria.write(&mut d, MediaCriteria::entries)?;
        // Scripts compare the name with that in the tree, which shall be in
        // this encoding (Tables 32 and 277, with errata).
        set(&mut d, "N", rendition.name.as_deref().map(utf16));
        let id = self.reserve();
        if let Some(name) = &rendition.name {
            let added = self.names.add_rendition(name, id);
            if added.is_err() {
                self.set_object(id, Object::Null)?;
            }
            added?;
        }
        self.set_object(id, d)?;
        self.media.renditions.insert(RenditionId(id));
        Ok(RenditionId(id))
    }

    /// Sets what happens when a screen annotation is activated (`A`,
    /// Table 190).
    pub fn set_annotation_action(&mut self, annotation: AnnotationId, action: Action) -> Result<()> {
        self.annotation_actions(annotation)?.activate = Some(action);
        Ok(())
    }

    /// Sets what happens on an event of a screen annotation (`AA`, Tables 190
    /// and 197). Only widgets get the input focus, so that
    /// [`WidgetEvent::Focus`] and [`WidgetEvent::Blur`] are errors.
    pub fn on_annotation(&mut self, annotation: AnnotationId, event: WidgetEvent, action: Action) -> Result<()> {
        if matches!(event, WidgetEvent::Focus | WidgetEvent::Blur) {
            return Err(err("only widget annotations have the events Fo and Bl (Table 197)"));
        }
        let actions = self.annotation_actions(annotation)?;
        if actions.events.iter().any(|(e, _)| *e == event) {
            return Err(err(format!("there are two actions for the event {}; use Action::Sequence", event.key())));
        }
        actions.events.push((event, action));
        Ok(())
    }

    fn annotation_actions(&mut self, annotation: AnnotationId) -> Result<&mut AnnotationActions> {
        let actions = (!annotation.existing).then(|| self.media.actions.get_mut(&annotation.object)).flatten();
        actions.ok_or_else(|| err("only new screen annotations get actions this way (Table 190)"))
    }
}

/// A region of a page where media play, and which starts actions
/// (12.5.6.18). See the [module](self) for an example.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenAnnotation {
    /// The area.
    pub rect: Rect,
    /// A form XObject that is printed, and shown while nothing is played.
    pub form: ObjectId,
    /// `T`: a title.
    pub title: Option<String>,
    /// `MK`, `I`: a form XObject, the icon that `form` was made from.
    pub icon: Option<ObjectId>,
}

impl ScreenAnnotation {
    /// A screen annotation that looks like a form XObject.
    #[must_use]
    pub fn new(rect: Rect, form: ObjectId) -> Self {
        Self { rect, form, title: None, icon: None }
    }

    /// Sets the title.
    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The entries of Table 190, except for the actions.
    pub(crate) fn entries(&self, doc: &mut DocumentBuilder, id: ObjectId) -> Result<Dictionary> {
        doc.require_version(1, 5, "a screen annotation (12.5.6.18)")?;
        let mut d = Dictionary::new().with("Subtype", Object::name("Screen"));
        set(&mut d, "T", self.title.as_deref().map(encode_text_string));
        if let Some(icon) = self.icon {
            doc.form_box(icon)?;
            d.set("MK", Dictionary::new().with("I", icon));
        }
        doc.media.actions.insert(id, AnnotationActions::default());
        Ok(d)
    }
}

impl Annotation {
    /// A region where media play.
    #[must_use]
    pub fn screen(screen: ScreenAnnotation) -> Self {
        Self::new(AnnotationKind::Screen(screen))
    }
}

/// What a rendition action does (`OP`, Table 218).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenditionOperation {
    /// Plays a rendition, and stops the one that is played in the same
    /// annotation.
    Play(RenditionId),
    /// Stops what is played.
    Stop,
    /// Pauses it.
    Pause,
    /// Continues it.
    Resume,
    /// Plays a rendition, or continues the paused one.
    PlayOrResume(RenditionId),
}

impl RenditionOperation {
    /// `OP` and `R`.
    pub(crate) fn entries(self) -> (i64, Option<RenditionId>) {
        match self {
            Self::Play(rendition) => (0, Some(rendition)),
            Self::Stop => (1, None),
            Self::Pause => (2, None),
            Self::Resume => (3, None),
            Self::PlayOrResume(rendition) => (4, Some(rendition)),
        }
    }
}

/// Controls what is played in a screen annotation (12.6.4.14).
#[derive(Debug, Clone, PartialEq)]
pub struct RenditionAction {
    /// What happens.
    pub operation: RenditionOperation,
    /// The screen annotation.
    pub annotation: AnnotationId,
    /// `JS`: a program that viewers run instead, if they can.
    pub script: Option<EcmaScript>,
}

impl Action {
    /// Controls what is played in a screen annotation.
    #[must_use]
    pub fn rendition(operation: RenditionOperation, annotation: AnnotationId) -> Self {
        Self::Rendition(RenditionAction { operation, annotation, script: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_like_in_the_standard() {
        assert_eq!(compare_versions(&[5, 1, 2, 3, 4], &[5]), Ordering::Greater);
        assert_eq!(compare_versions(&[5], &[5, 0, 0]), Ordering::Equal);
        assert_eq!(compare_versions(&[4, 9], &[5]), Ordering::Less);
        assert_eq!(compare_versions(&[], &[99]), Ordering::Greater);
        assert_eq!(compare_versions(&[99], &[]), Ordering::Less);
        assert_eq!(compare_versions(&[], &[]), Ordering::Equal);
    }

    #[test]
    fn software_matches() {
        let mut software = SoftwareIdentifier::new("ADBE_Acrobat").since([7]).up_to([9, 5]);
        assert!(software.matches("ADBE_Acrobat", &[7], "win32"));
        assert!(software.matches("ADBE_Acrobat", &[9, 5, 0], "win32"));
        assert!(!software.matches("ADBE_Acrobat", &[9, 5, 1], "win32"));
        assert!(!software.matches("ADBE_Acrobat", &[6, 9], "win32"));
        assert!(!software.matches("adbe_acrobat", &[8], "win32"));
        software.including_from = false;
        software.systems.push("win32".into());
        assert!(!software.matches("ADBE_Acrobat", &[7], "win32"));
        assert!(!software.matches("ADBE_Acrobat", &[8], "linux"));
        assert!(SoftwareIdentifier::new("X").matches("X", &[99, 1], ""));
    }

    #[test]
    fn software_uris_are_escaped() {
        let d = SoftwareIdentifier::new("Käse Player").to_dictionary().unwrap();
        let Some(Object::String(uri)) = d.get("U") else { panic!() };
        assert_eq!(uri.as_bytes(), b"vnd.adobe.swname:K%C3%A4se%20Player");
        assert!(SoftwareIdentifier::new("X").since([3]).up_to([2]).to_dictionary().is_err());
        assert!(SoftwareIdentifier::new("").to_dictionary().is_err());
    }

    #[test]
    fn media_types_and_urls() {
        for good in ["video/mp4", "audio/mpeg; codecs=mp3", "application/x-shockwave-flash"] {
            assert!(is_content_type(good), "{good}");
        }
        for bad in ["video", "video/", "/mp4", "vidéo/mp4", "a b/c", "video/mp4\n"] {
            assert!(!is_content_type(bad), "{bad}");
        }
        assert!(is_absolute_url("https://example.org/media/"));
        for bad in ["media/", "//example.org", "1x:y", "https://example.org/ü", ""] {
            assert!(!is_absolute_url(bad), "{bad}");
        }
    }
}
