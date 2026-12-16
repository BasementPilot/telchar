//! Legal attestations: how much of a document can look different on other
//! systems or at other times (ISO 32000-2 12.8.7).

use crate::reader::Document;
use crate::tags::Push;
use telchar_file::{IncrementalUpdate, PdfFile};
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result, decode_text_string, encode_text_string};
use std::collections::{BTreeMap, BTreeSet};

/// Contents that are counted in a legal attestation dictionary (Table 264).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LegalContent {
    /// ECMAScript actions.
    JavaScriptActions,
    /// Launch actions.
    LaunchActions,
    /// URI actions.
    UriActions,
    /// Movie actions.
    MovieActions,
    /// Sound actions.
    SoundActions,
    /// Hide actions.
    HideActions,
    /// Remote go-to actions.
    RemoteGoToActions,
    /// Alternate images.
    AlternateImages,
    /// Streams whose data is in other files.
    ExternalStreams,
    /// Simple TrueType fonts.
    TrueTypeFonts,
    /// Reference XObjects.
    ReferenceXObjects,
    /// OPI dictionaries.
    OpiDictionaries,
    /// Fonts that are not embedded.
    NonEmbeddedFonts,
    /// Graphics states with an overprint parameter.
    Overprint,
    /// Graphics states with a halftone.
    Halftones,
    /// Graphics states with a transfer function.
    TransferFunctions,
    /// Graphics states with undercolour removal.
    UndercolorRemoval,
    /// Graphics states with black generation.
    BlackGeneration,
    /// Graphics states with a flatness tolerance.
    Flatness,
    /// Annotations.
    Annotations,
}

impl LegalContent {
    /// All kinds of contents.
    pub const ALL: [Self; 20] = [
        Self::JavaScriptActions,
        Self::LaunchActions,
        Self::UriActions,
        Self::MovieActions,
        Self::SoundActions,
        Self::HideActions,
        Self::RemoteGoToActions,
        Self::AlternateImages,
        Self::ExternalStreams,
        Self::TrueTypeFonts,
        Self::ReferenceXObjects,
        Self::OpiDictionaries,
        Self::NonEmbeddedFonts,
        Self::Overprint,
        Self::Halftones,
        Self::TransferFunctions,
        Self::UndercolorRemoval,
        Self::BlackGeneration,
        Self::Flatness,
        Self::Annotations,
    ];

    /// The entry of Table 264.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::JavaScriptActions => "JavaScriptActions",
            Self::LaunchActions => "LaunchActions",
            Self::UriActions => "URIActions",
            Self::MovieActions => "MovieActions",
            Self::SoundActions => "SoundActions",
            Self::HideActions => "HideAnnotationActions",
            Self::RemoteGoToActions => "GoToRemoteActions",
            Self::AlternateImages => "AlternateImages",
            Self::ExternalStreams => "ExternalStreams",
            Self::TrueTypeFonts => "TrueTypeFonts",
            Self::ReferenceXObjects => "ExternalRefXobjects",
            Self::OpiDictionaries => "ExternalOPIdicts",
            Self::NonEmbeddedFonts => "NonEmbeddedFonts",
            Self::Overprint => "DevDepGS_OP",
            Self::Halftones => "DevDepGS_HT",
            Self::TransferFunctions => "DevDepGS_TR",
            Self::UndercolorRemoval => "DevDepGS_UCR",
            Self::BlackGeneration => "DevDepGS_BG",
            Self::Flatness => "DevDepGS_FL",
            Self::Annotations => "Annotations",
        }
    }

    /// The kind of an action (Table 201).
    fn of_action(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"JavaScript" => Self::JavaScriptActions,
            b"Launch" => Self::LaunchActions,
            b"URI" => Self::UriActions,
            b"Movie" => Self::MovieActions,
            b"Sound" => Self::SoundActions,
            b"Hide" => Self::HideActions,
            b"GoToR" => Self::RemoteGoToActions,
            _ => return None,
        })
    }
}

/// Parameters of graphics states and their entries in Table 57.
const GRAPHICS: [(LegalContent, &[&str]); 6] = [
    (LegalContent::Overprint, &["OP"]),
    (LegalContent::Halftones, &["HT"]),
    (LegalContent::TransferFunctions, &["TR", "TR2"]),
    (LegalContent::UndercolorRemoval, &["UCR", "UCR2"]),
    (LegalContent::BlackGeneration, &["BG", "BG2"]),
    (LegalContent::Flatness, &["FL"]),
];

/// A legal attestation (Table 264).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegalAttestation {
    /// How often the kinds of content occur. Those that do not occur are
    /// not listed.
    pub contents: BTreeMap<LegalContent, u64>,
    /// Whether the document has optional content.
    pub optional_content: bool,
    /// The author's explanation.
    pub attestation: Option<String>,
}

impl LegalAttestation {
    pub(crate) fn to_dictionary(&self) -> Dictionary {
        let mut dict = Dictionary::new();
        for (kind, count) in &self.contents {
            dict.set(kind.key(), i64::try_from(*count).unwrap_or(i64::MAX));
        }
        if self.optional_content {
            dict.set("OptionalContent", true);
        }
        if let Some(text) = &self.attestation {
            dict.set("Attestation", encode_text_string(text));
        }
        dict
    }
}

/// Objects nested deeper are not examined.
const MAX_DEPTH: usize = 64;

/// What the place of a dictionary says about it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Other,
    /// The value of this is a graphics state.
    GraphicsState,
    /// The entries of this are graphics states.
    GraphicsStates,
}

struct Counter<'x> {
    get: &'x dyn Fn(ObjectId) -> Option<IndirectBody>,
    contents: BTreeMap<LegalContent, u64>,
    visited: BTreeSet<ObjectId>,
    states: BTreeSet<ObjectId>,
    pending: Vec<(ObjectId, Place)>,
}

impl Counter<'_> {
    fn add(&mut self, kind: LegalContent, count: usize) {
        if count > 0 {
            *self.contents.entry(kind).or_default() += count as u64;
        }
    }

    fn resolve(&self, object: Option<&Object>) -> Object {
        let mut object = object.cloned().unwrap_or(Object::Null);
        for _ in 0..8 {
            let Object::Reference(id) = object else { break };
            object = match (self.get)(id) {
                Some(IndirectBody::Object(o)) => o,
                Some(IndirectBody::Stream(s)) => Object::Dictionary(s.dict),
                None => Object::Null,
            };
        }
        object
    }

    fn run(&mut self, root: &Dictionary) {
        self.dictionary(root, false, Place::Other, 0);
        while let Some((id, place)) = self.pending.pop() {
            // The same object can occur in several places.
            let state = place == Place::GraphicsState && self.states.insert(id);
            if !self.visited.insert(id) {
                if state && let Object::Dictionary(dict) = self.resolve(Some(&Object::Reference(id))) {
                    self.graphics_state(&dict);
                }
                continue;
            }
            match (self.get)(id) {
                Some(IndirectBody::Object(object)) => self.object(&object, place, 0),
                Some(IndirectBody::Stream(stream)) => {
                    if stream.dict.contains_key("F") {
                        self.add(LegalContent::ExternalStreams, 1);
                    }
                    self.dictionary(&stream.dict, true, place, 0);
                }
                None => {}
            }
        }
    }

    fn object(&mut self, object: &Object, place: Place, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match object {
            Object::Reference(id) => self.pending.push((*id, place)),
            Object::Array(items) => items.iter().for_each(|o| self.object(o, Place::Other, depth + 1)),
            Object::Dictionary(dict) => self.dictionary(dict, false, place, depth),
            _ => {}
        }
    }

    fn graphics_state(&mut self, dict: &Dictionary) {
        for (kind, keys) in GRAPHICS {
            self.add(kind, usize::from(keys.iter().any(|key| dict.contains_key(key))));
        }
    }

    fn dictionary(&mut self, dict: &Dictionary, stream: bool, place: Place, depth: usize) {
        if place == Place::GraphicsState {
            self.graphics_state(dict);
        }
        // Structure elements have an entry S as well (Table 355).
        if let Some(name) = dict.get_name("S")
            && !dict.has_type("StructElem")
            && !dict.contains_key("P")
            && let Some(kind) = LegalContent::of_action(name.as_bytes())
        {
            self.add(kind, 1);
        }
        if stream && dict.get_name("Subtype").is_some_and(|s| *s == "Image" || *s == "Form") {
            let alternates = self.resolve(dict.get("Alternates"));
            self.add(LegalContent::AlternateImages, alternates.as_array().map_or(0, <[Object]>::len));
            self.add(LegalContent::ReferenceXObjects, usize::from(dict.contains_key("Ref")));
            self.add(LegalContent::OpiDictionaries, usize::from(dict.contains_key("OPI")));
        }
        if dict.has_type("Font") {
            self.font(dict);
        }
        if dict.has_type("Page") {
            let annotations = self.resolve(dict.get("Annots"));
            self.add(LegalContent::Annotations, annotations.as_array().map_or(0, <[Object]>::len));
        }
        // Resources, and shading patterns.
        let pattern = dict.contains_key("PatternType");
        for (key, value) in dict.iter() {
            let place = match place {
                Place::GraphicsStates => Place::GraphicsState,
                _ if *key == "ExtGState" && pattern => Place::GraphicsState,
                _ if *key == "ExtGState" => Place::GraphicsStates,
                _ => Place::Other,
            };
            self.object(value, place, depth + 1);
        }
    }

    fn font(&mut self, dict: &Dictionary) {
        let kind = dict.get_name("Subtype").map(|n| n.as_bytes().to_vec()).unwrap_or_default();
        self.add(LegalContent::TrueTypeFonts, usize::from(kind == b"TrueType"));
        // Type 0 fonts count with their descendants; Type 3 fonts have no
        // font program.
        if kind != b"Type0" && kind != b"Type3" {
            let descriptor = self.resolve(dict.get("FontDescriptor"));
            let embedded = descriptor
                .as_dictionary()
                .is_some_and(|d| ["FontFile", "FontFile2", "FontFile3"].iter().any(|key| d.contains_key(key)));
            self.add(LegalContent::NonEmbeddedFonts, usize::from(!embedded));
        }
    }
}

fn count(catalog: &Dictionary, get: &dyn Fn(ObjectId) -> Option<IndirectBody>) -> LegalAttestation {
    let mut counter = Counter {
        get,
        contents: BTreeMap::new(),
        visited: BTreeSet::new(),
        states: BTreeSet::new(),
        pending: Vec::new(),
    };
    counter.run(catalog);
    LegalAttestation {
        contents: counter.contents,
        optional_content: catalog.contains_key("OCProperties"),
        attestation: None,
    }
}

/// The contents of a document with the changes of an update.
pub(crate) fn count_update(catalog: &Dictionary, update: &IncrementalUpdate<'_, '_>) -> LegalAttestation {
    count(catalog, &|id| update.get(id).ok().flatten())
}

fn body(file: &PdfFile<'_>, id: ObjectId) -> Option<IndirectBody> {
    file.get(id).ok().flatten()
}

impl Document<'_> {
    /// Counts the contents that can make the document look different on other
    /// systems or at other times (12.8.7).
    #[must_use]
    pub fn legal_contents(&self) -> LegalAttestation {
        count(self.catalog(), &|id| body(self.file(), id))
    }

    /// The legal attestation in the document (`Legal` in the catalog), if it
    /// has one. [`Document::legal_contents`] tells whether it is correct.
    pub fn legal_attestation(&self) -> Result<Option<LegalAttestation>> {
        let Some(dict) = self.resolved_dictionary(self.catalog(), "Legal")? else { return Ok(None) };
        let get = |key: &str| dict.get(key).and_then(|o| self.file().resolve(o).ok());
        let count = |kind: LegalContent| {
            let value = get(kind.key())?.as_integer().and_then(|n| u64::try_from(n).ok())?;
            (value > 0).then_some((kind, value))
        };
        Ok(Some(LegalAttestation {
            contents: LegalContent::ALL.into_iter().filter_map(count).collect(),
            optional_content: get("OptionalContent") == Some(Object::Boolean(true)),
            attestation: match get("Attestation") {
                Some(Object::String(s)) => Some(decode_text_string(s.as_bytes())?.text),
                _ => None,
            },
        }))
    }

    pub(crate) fn check_attestation(&self, push: &mut Push<'_>) {
        let Ok(Some(dict)) = self.resolved_dictionary(self.catalog(), "Legal") else { return };
        let resolved = |key: &str| dict.get(key).and_then(|o| self.file().resolve(o).ok());
        for kind in LegalContent::ALL {
            let key = kind.key();
            if resolved(key).is_some_and(|o| o != Object::Null && o.as_integer().is_none_or(|n| n < 0)) {
                push("12.8.7", format!("{key} of the legal attestation shall be a number of objects (Table 264)"));
            }
        }
        let wrong =
            |key: &str, fits: fn(&Object) -> bool| resolved(key).is_some_and(|o| o != Object::Null && !fits(&o));
        if wrong("OptionalContent", |o| matches!(o, Object::Boolean(_))) {
            push("12.8.7", "OptionalContent of the legal attestation shall be a boolean (Table 264)".into());
        }
        if wrong("Attestation", |o| matches!(o, Object::String(_))) {
            push("12.8.7", "Attestation shall be a text string (Table 264)".into());
        }
        // The attestation is about the document that was certified.
        let certified = self.signatures().ok().and_then(|signatures| {
            let certification = signatures.into_iter().find(|s| s.certifies.is_some())?;
            self.revision(certification.range.ok()?.end).ok()
        });
        let document = certified.as_ref().unwrap_or(self);
        let Ok(Some(stated)) = document.legal_attestation() else { return };
        let found = document.legal_contents();
        for (kind, count) in &found.contents {
            let known = stated.contents.get(kind).copied().unwrap_or(0);
            if known < *count {
                let message = format!("the legal attestation states {} {known}, but there are {count}", kind.key());
                push("12.8.7", message);
            }
        }
        if found.optional_content && !stated.optional_content {
            push("12.8.7", "the legal attestation does not mention the optional content".into());
        }
    }
}
