//! Conformance diagnostics for renditions, 3D artwork and rich media
//! (ISO 32000-2 clause 13) and for the actions that control them.

use crate::annotation_reader::{annotation_list, numbers_of, text};
use crate::artwork::ArtworkFormat;
use crate::language::MultiLanguageText;
use crate::media::{SoftwareIdentifier, TemporaryFiles, compare_versions, is_absolute_url, is_content_type};
use crate::multimedia::{KnownArtworks, MAX_RENDITIONS, SUBTYPES, SharedArtwork, ViewInfo};
use crate::names::NameTree;
use crate::reader::{Document, PageInfo};
use crate::rich_media::{RichMediaKind, asset_name_problem};
use crate::tags::Push;
use crate::view3d::{Lighting, RenderStyle};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result, decode_text_string, read_text_string};

/// What a value shall be.
#[derive(Clone, Copy)]
enum Kind {
    /// Examined elsewhere.
    Any,
    Name(&'static [&'static str]),
    /// An integer in this range.
    Integer(i64, i64),
    /// A number in this range.
    Number(f64, f64),
    /// A number greater than zero.
    Positive,
    Boolean,
    Text,
    /// A string of ASCII characters.
    Ascii,
    TextOrStream,
    /// This many numbers.
    Numbers(usize),
    /// Three numbers between 0 and 1.
    Rgb,
    /// An array with a colour space and components.
    SpaceAndColor,
    /// A multi-language text array.
    Languages,
    /// An array of integers that are not negative.
    Version,
    Dictionary(&'static Table),
    Dictionaries(&'static Table),
    /// A form XObject.
    Form,
    /// An image XObject.
    Image,
}

struct Entry {
    key: &'static str,
    kind: Kind,
    required: bool,
}

const fn required(key: &'static str, kind: Kind) -> Entry {
    Entry { key, kind, required: true }
}

const fn optional(key: &'static str, kind: Kind) -> Entry {
    Entry { key, kind, required: false }
}

/// A type of dictionary.
struct Table {
    /// What messages call it.
    what: &'static str,
    /// `Type`, and whether it is required.
    name: Option<(&'static str, bool)>,
    clause: &'static str,
    /// The number of the table in the standard.
    number: u32,
    entries: &'static [Entry],
    /// Entries in `MH` and `BE` (13.2.2).
    options: &'static [Entry],
}

const MAX: i64 = i64::MAX;
const ANY_NUMBER: Kind = Kind::Number(f64::NEG_INFINITY, f64::INFINITY);
const NOT_NEGATIVE: Kind = Kind::Number(0.0, f64::INFINITY);
const FRACTION: Kind = Kind::Number(0.0, 1.0);
const MONITOR: Kind = Kind::Integer(0, 6);

static SOFTWARE: Table = Table {
    what: "a software identifier",
    name: Some(("SoftwareIdentifier", false)),
    clause: "13.2.7.4",
    number: 303,
    entries: &[
        required("U", Kind::Ascii),
        optional("L", Kind::Version),
        optional("LI", Kind::Boolean),
        optional("H", Kind::Version),
        optional("HI", Kind::Boolean),
        optional("OS", Kind::Any),
    ],
    options: &[],
};

static PLAYER: Table = Table {
    what: "a media player info dictionary",
    name: Some(("MediaPlayerInfo", false)),
    clause: "13.2.7.3",
    number: 302,
    entries: &[required("PID", Kind::Dictionary(&SOFTWARE))],
    options: &[],
};

static PLAYERS: Table = Table {
    what: "a media players dictionary",
    name: Some(("MediaPlayers", false)),
    clause: "13.2.7.2",
    number: 301,
    entries: &[
        optional("MU", Kind::Dictionaries(&PLAYER)),
        optional("A", Kind::Dictionaries(&PLAYER)),
        optional("NU", Kind::Dictionaries(&PLAYER)),
    ],
    options: &[],
};

static BIT_DEPTH: Table = Table {
    what: "a minimum bit depth dictionary",
    name: Some(("MinBitDepth", false)),
    clause: "13.2.3.1",
    number: 280,
    entries: &[required("V", Kind::Integer(1, MAX)), optional("M", MONITOR)],
    options: &[],
};

static SCREEN_SIZE: Table = Table {
    what: "a minimum screen size dictionary",
    name: Some(("MinScreenSize", false)),
    clause: "13.2.3.1",
    number: 281,
    entries: &[required("V", Kind::Version), optional("M", MONITOR)],
    options: &[],
};

static CRITERIA: Table = Table {
    what: "a media criteria dictionary",
    name: Some(("MediaCriteria", false)),
    clause: "13.2.3.1",
    number: 279,
    entries: &[
        optional("A", Kind::Boolean),
        optional("C", Kind::Boolean),
        optional("O", Kind::Boolean),
        optional("S", Kind::Boolean),
        optional("R", Kind::Integer(0, MAX)),
        optional("D", Kind::Dictionary(&BIT_DEPTH)),
        optional("Z", Kind::Dictionary(&SCREEN_SIZE)),
        optional("V", Kind::Dictionaries(&SOFTWARE)),
        optional("P", Kind::Any),
        optional("L", Kind::Any),
    ],
    options: &[],
};

static RENDITION: Table = Table {
    what: "a rendition",
    name: Some(("Rendition", false)),
    clause: "13.2.3",
    number: 277,
    entries: &[required("S", Kind::Name(&["MR", "SR"])), optional("N", Kind::Text)],
    options: &[optional("C", Kind::Dictionary(&CRITERIA))],
};

static PERMISSIONS: Table = Table {
    what: "a media permissions dictionary",
    name: Some(("MediaPermissions", false)),
    clause: "13.2.4.2",
    number: 286,
    entries: &[optional("TF", Kind::Ascii)],
    options: &[],
};

static CLIP: Table = Table {
    what: "a media clip",
    name: Some(("MediaClip", false)),
    clause: "13.2.4",
    number: 284,
    entries: &[
        required("S", Kind::Name(&["MCD", "MCS"])),
        optional("N", Kind::Text),
        optional("Alt", Kind::Languages),
        required("D", Kind::Any),
    ],
    options: &[],
};

static CLIP_DATA: Table = Table {
    what: "media clip data",
    name: None,
    clause: "13.2.4.2",
    number: 285,
    entries: &[
        optional("CT", Kind::Ascii),
        optional("P", Kind::Dictionary(&PERMISSIONS)),
        optional("PL", Kind::Dictionary(&PLAYERS)),
    ],
    options: &[optional("BU", Kind::Ascii)],
};

static CLIP_SECTION: Table = Table {
    what: "a media clip section",
    name: None,
    clause: "13.2.4.3",
    number: 288,
    entries: &[],
    options: &[optional("B", Kind::Dictionary(&OFFSET)), optional("E", Kind::Dictionary(&OFFSET))],
};

static TIMESPAN: Table = Table {
    what: "a timespan",
    name: Some(("Timespan", false)),
    clause: "13.2.6.3",
    number: 300,
    entries: &[required("S", Kind::Name(&["S"])), required("V", NOT_NEGATIVE)],
    options: &[],
};

static OFFSET: Table = Table {
    what: "a media offset",
    name: Some(("MediaOffset", false)),
    clause: "13.2.6.2",
    number: 296,
    entries: &[
        required("S", Kind::Name(&["T", "F", "M"])),
        optional("T", Kind::Dictionary(&TIMESPAN)),
        optional("F", Kind::Integer(0, MAX)),
        optional("M", Kind::Text),
    ],
    options: &[],
};

static DURATION: Table = Table {
    what: "a media duration",
    name: Some(("MediaDuration", false)),
    clause: "13.2.5",
    number: 292,
    entries: &[required("S", Kind::Name(&["I", "F", "T"])), optional("T", Kind::Dictionary(&TIMESPAN))],
    options: &[],
};

static PLAY: Table = Table {
    what: "a media play parameters dictionary",
    name: Some(("MediaPlayParams", false)),
    clause: "13.2.5",
    number: 290,
    entries: &[optional("PL", Kind::Dictionary(&PLAYERS))],
    options: &[
        optional("V", Kind::Integer(0, MAX)),
        optional("C", Kind::Boolean),
        optional("F", Kind::Integer(0, 5)),
        optional("D", Kind::Dictionary(&DURATION)),
        optional("A", Kind::Boolean),
        optional("RC", NOT_NEGATIVE),
    ],
};

static FLOATING: Table = Table {
    what: "a floating window parameters dictionary",
    name: Some(("FWParams", false)),
    clause: "13.2.6.1",
    number: 295,
    entries: &[
        required("D", Kind::Version),
        optional("RT", Kind::Integer(0, 3)),
        optional("P", Kind::Integer(0, 8)),
        optional("O", Kind::Integer(0, 2)),
        optional("T", Kind::Boolean),
        optional("UC", Kind::Boolean),
        optional("R", Kind::Integer(0, 2)),
        optional("TT", Kind::Languages),
    ],
    options: &[],
};

static SCREEN: Table = Table {
    what: "a media screen parameters dictionary",
    name: Some(("MediaScreenParams", false)),
    clause: "13.2.6.1",
    number: 293,
    entries: &[],
    options: &[
        optional("W", Kind::Integer(0, 3)),
        optional("B", Kind::Rgb),
        optional("O", FRACTION),
        optional("M", MONITOR),
        optional("F", Kind::Dictionary(&FLOATING)),
    ],
};

static EXTENT: Table = Table {
    what: "the size of a rich media window",
    name: None,
    clause: "13.7.2.2.6",
    number: 339,
    entries: &[optional("Default", NOT_NEGATIVE), optional("Max", NOT_NEGATIVE), optional("Min", NOT_NEGATIVE)],
    options: &[],
};

const ALIGNMENTS: Kind = Kind::Name(&crate::artwork::WindowAlignment::NAMES);

static POSITION: Table = Table {
    what: "a rich media position",
    name: Some(("RichMediaPosition", false)),
    clause: "13.7.2.2.7",
    number: 340,
    entries: &[
        optional("HAlign", ALIGNMENTS),
        optional("VAlign", ALIGNMENTS),
        optional("HOffset", ANY_NUMBER),
        optional("VOffset", ANY_NUMBER),
    ],
    options: &[],
};

static WINDOW: Table = Table {
    what: "a rich media window",
    name: Some(("RichMediaWindow", false)),
    clause: "13.7.2.2.6",
    number: 339,
    entries: &[
        optional("Width", Kind::Dictionary(&EXTENT)),
        optional("Height", Kind::Dictionary(&EXTENT)),
        optional("Position", Kind::Dictionary(&POSITION)),
    ],
    options: &[],
};

const STYLE: Entry = optional("Style", Kind::Name(&["Embedded", "Windowed"]));

static ARTWORK_ACTIVATION: Table = Table {
    what: "the 3D activation dictionary",
    name: None,
    clause: "13.6.2",
    number: 310,
    entries: &[
        optional("A", Kind::Name(&["PO", "PV", "XA"])),
        optional("AIS", Kind::Name(&["I", "L"])),
        optional("D", Kind::Name(&["PC", "PI", "XD"])),
        optional("DIS", Kind::Name(&["U", "I", "L"])),
        optional("TB", Kind::Boolean),
        optional("NP", Kind::Boolean),
        STYLE,
        optional("Window", Kind::Dictionary(&WINDOW)),
        optional("Transparent", Kind::Boolean),
    ],
    options: &[],
};

static UNITS: Table = Table {
    what: "the 3D units dictionary",
    name: None,
    clause: "13.6.7.2",
    number: 325,
    entries: &[
        optional("TSm", ANY_NUMBER),
        optional("TSn", ANY_NUMBER),
        optional("TU", Kind::Text),
        optional("USm", ANY_NUMBER),
        optional("USn", ANY_NUMBER),
        optional("UU", Kind::Text),
        optional("DSm", ANY_NUMBER),
        optional("DSn", ANY_NUMBER),
        optional("DU", Kind::Text),
    ],
    options: &[],
};

static ARTWORK_ANNOTATION: Table = Table {
    what: "the 3D annotation",
    name: None,
    clause: "13.6.2",
    number: 309,
    entries: &[
        required("3DD", Kind::Any),
        optional("3DA", Kind::Dictionary(&ARTWORK_ACTIVATION)),
        optional("3DI", Kind::Boolean),
        optional("3DB", Kind::Numbers(4)),
        optional("3DU", Kind::Dictionary(&UNITS)),
    ],
    options: &[],
};

const ANIMATIONS: Kind = Kind::Name(&crate::artwork::AnimationStyle::NAMES);

static ARTWORK_ANIMATION: Table = Table {
    what: "a 3D animation style dictionary",
    name: Some(("3DAnimationStyle", false)),
    clause: "13.6.3.2",
    number: 312,
    entries: &[
        optional("Subtype", ANIMATIONS),
        optional("PC", Kind::Integer(i64::MIN, MAX)),
        optional("TM", Kind::Positive),
    ],
    options: &[],
};

static PROJECTION: Table = Table {
    what: "a projection dictionary",
    name: None,
    clause: "13.6.4.2",
    number: 316,
    entries: &[
        required("Subtype", Kind::Name(&["O", "P"])),
        optional("CS", Kind::Name(&["XNF", "ANF"])),
        optional("F", ANY_NUMBER),
        optional("N", NOT_NEGATIVE),
        optional("FOV", Kind::Number(0.0, 180.0)),
        optional("PS", Kind::Any),
        optional("OS", Kind::Positive),
        optional("OB", Kind::Name(&["W", "H", "Min", "Max", "Absolute"])),
    ],
    options: &[],
};

static BACKGROUND: Table = Table {
    what: "a 3D background dictionary",
    name: Some(("3DBG", false)),
    clause: "13.6.4.3",
    number: 317,
    entries: &[
        optional("Subtype", Kind::Name(&["SC"])),
        optional("CS", Kind::Name(&["DeviceRGB"])),
        optional("C", Kind::Rgb),
        optional("EA", Kind::Boolean),
    ],
    options: &[],
};

static RENDER_MODE: Table = Table {
    what: "a 3D render mode dictionary",
    name: Some(("3DRenderMode", false)),
    clause: "13.6.4.4",
    number: 318,
    entries: &[
        required("Subtype", Kind::Name(&RenderStyle::NAMES)),
        optional("AC", Kind::SpaceAndColor),
        optional("FC", Kind::Any),
        optional("O", FRACTION),
        optional("CV", ANY_NUMBER),
    ],
    options: &[],
};

static LIGHTING: Table = Table {
    what: "a 3D lighting scheme dictionary",
    name: Some(("3DLightingScheme", false)),
    clause: "13.6.4.5",
    number: 320,
    entries: &[required("Subtype", Kind::Name(&Lighting::NAMES))],
    options: &[],
};

static CROSS_SECTION: Table = Table {
    what: "a 3D cross section dictionary",
    name: Some(("3DCrossSection", false)),
    clause: "13.6.4.6",
    number: 322,
    entries: &[
        optional("C", Kind::Numbers(3)),
        required("O", Kind::Any),
        optional("PV", Kind::Boolean),
        optional("PO", FRACTION),
        optional("PC", Kind::SpaceAndColor),
        optional("IV", Kind::Boolean),
        optional("IC", Kind::SpaceAndColor),
        optional("ST", Kind::Boolean),
        optional("SC", Kind::Boolean),
    ],
    options: &[],
};

static NODE: Table = Table {
    what: "a 3D node dictionary",
    name: Some(("3DNode", false)),
    clause: "13.6.4.7",
    number: 323,
    entries: &[
        required("N", Kind::Text),
        optional("O", FRACTION),
        optional("V", Kind::Boolean),
        optional("M", Kind::Numbers(12)),
        optional("Data", Kind::TextOrStream),
        optional("RM", Kind::Dictionary(&RENDER_MODE)),
    ],
    options: &[],
};

static PARAMETERS: Table = Table {
    what: "a view params dictionary",
    name: None,
    clause: "13.7.2.3.6",
    number: 345,
    entries: &[required("Instance", Kind::Any), required("Data", Kind::TextOrStream)],
    options: &[],
};

static VIEW: Table = Table {
    what: "a 3D view",
    name: Some(("3DView", false)),
    clause: "13.6.4",
    number: 315,
    entries: &[
        required("XN", Kind::Text),
        optional("IN", Kind::Text),
        optional("MS", Kind::Name(&["M", "U3D"])),
        optional("MA", Kind::Any),
        optional("CO", NOT_NEGATIVE),
        optional("P", Kind::Dictionary(&PROJECTION)),
        optional("O", Kind::Form),
        optional("BG", Kind::Dictionary(&BACKGROUND)),
        optional("RM", Kind::Dictionary(&RENDER_MODE)),
        optional("LS", Kind::Dictionary(&LIGHTING)),
        optional("SA", Kind::Dictionaries(&CROSS_SECTION)),
        optional("NA", Kind::Dictionaries(&NODE)),
        optional("NR", Kind::Boolean),
        optional("Snapshot", Kind::Image),
        optional("Params", Kind::Dictionaries(&PARAMETERS)),
    ],
    options: &[],
};

const POINT: Kind = Kind::Numbers(3);

static MEASUREMENT: Table = Table {
    what: "a 3D measurement",
    name: Some(("3DMeasure", false)),
    clause: "13.6.7.3",
    number: 326,
    entries: &[
        required("Subtype", Kind::Name(&["LD3", "PD3", "AD3", "RD3", "3DC"])),
        optional("TRL", Kind::Text),
        // Common to Tables 327 to 331.
        required("A1", POINT),
        required("TP", POINT),
        optional("N1", Kind::Text),
        optional("N2", Kind::Text),
        optional("TS", Kind::Positive),
        optional("C", Kind::Rgb),
        optional("P", Kind::Integer(0, MAX)),
        optional("UT", Kind::Text),
    ],
    options: &[],
};

const PLANE: Entry = required("AP", POINT);
const SECOND: Entry = required("A2", POINT);
const TEXT_UP: Entry = required("TY", POINT);
const TEXT_DIRECTION: Entry = required("TX", POINT);
const FIRST_LINE: Entry = required("D1", POINT);
const VALUE: Entry = required("V", ANY_NUMBER);
const UNIT: Entry = required("U", Kind::Text);

/// The entries of the types of measurements.
static MEASUREMENTS: [(&str, Table); 5] = [
    ("LD3", measurement("a 3D linear measurement", "13.6.7.3.2", 327, &[PLANE, SECOND, TEXT_UP, VALUE, UNIT])),
    (
        "PD3",
        measurement(
            "a 3D perpendicular measurement",
            "13.6.7.3.3",
            328,
            &[PLANE, SECOND, FIRST_LINE, TEXT_UP, VALUE, UNIT],
        ),
    ),
    (
        "AD3",
        measurement(
            "a 3D angular measurement",
            "13.6.7.3.4",
            329,
            &[
                PLANE,
                SECOND,
                FIRST_LINE,
                required("D2", POINT),
                TEXT_DIRECTION,
                TEXT_UP,
                VALUE,
                optional("DR", Kind::Boolean),
            ],
        ),
    ),
    (
        "RD3",
        measurement(
            "a 3D radial measurement",
            "13.6.7.3.5",
            330,
            &[
                PLANE,
                SECOND,
                optional("A3", POINT),
                optional("A4", POINT),
                TEXT_DIRECTION,
                TEXT_UP,
                VALUE,
                UNIT,
                optional("EL", NOT_NEGATIVE),
                optional("SC", Kind::Boolean),
                optional("R", Kind::Boolean),
            ],
        ),
    ),
    ("3DC", measurement("a 3D comment note", "13.6.7.3.6", 331, &[optional("TB", Kind::Version)])),
];

const fn measurement(what: &'static str, clause: &'static str, number: u32, entries: &'static [Entry]) -> Table {
    Table { what, name: None, clause, number, entries, options: &[] }
}

static PRESENTATION: Table = Table {
    what: "a rich media presentation",
    name: Some(("RichMediaPresentation", false)),
    clause: "13.7.2.2.5",
    number: 338,
    entries: &[
        STYLE,
        optional("Window", Kind::Dictionary(&WINDOW)),
        optional("Transparent", Kind::Boolean),
        optional("NavigationPane", Kind::Boolean),
        optional("Toolbar", Kind::Boolean),
        optional("PassContextClick", Kind::Boolean),
    ],
    options: &[],
};

static RICH_ANIMATION: Table = Table {
    what: "a rich media animation",
    name: Some(("RichMediaAnimation", false)),
    clause: "13.7.2.2.4",
    number: 337,
    entries: &[
        optional("Subtype", ANIMATIONS),
        optional("PlayCount", Kind::Integer(i64::MIN, MAX)),
        optional("Speed", Kind::Positive),
    ],
    options: &[],
};

static RICH_ACTIVATION: Table = Table {
    what: "a rich media activation",
    name: Some(("RichMediaActivation", false)),
    clause: "13.7.2.2.2",
    number: 335,
    entries: &[
        optional("Condition", Kind::Name(&["XA", "PO", "PV"])),
        optional("Animation", Kind::Dictionary(&RICH_ANIMATION)),
        optional("Presentation", Kind::Dictionary(&PRESENTATION)),
    ],
    options: &[],
};

static RICH_DEACTIVATION: Table = Table {
    what: "a rich media deactivation",
    name: Some(("RichMediaDeactivation", false)),
    clause: "13.7.2.2.3",
    number: 336,
    entries: &[optional("Condition", Kind::Name(&["XD", "PC", "PI"]))],
    options: &[],
};

static RICH_SETTINGS: Table = Table {
    what: "the rich media settings",
    name: Some(("RichMediaSettings", false)),
    clause: "13.7.2.2",
    number: 334,
    entries: &[
        optional("Activation", Kind::Dictionary(&RICH_ACTIVATION)),
        optional("Deactivation", Kind::Dictionary(&RICH_DEACTIVATION)),
    ],
    options: &[],
};

const RICH_KINDS: Kind = Kind::Name(&RichMediaKind::NAMES);

static RICH_INSTANCE: Table = Table {
    what: "a rich media instance",
    name: Some(("RichMediaInstance", false)),
    clause: "13.7.2.3.4",
    number: 343,
    entries: &[required("Subtype", RICH_KINDS), required("Asset", Kind::Any)],
    options: &[],
};

static RICH_CONFIGURATION: Table = Table {
    what: "a rich media configuration",
    name: Some(("RichMediaConfiguration", false)),
    clause: "13.7.2.3.3",
    number: 342,
    entries: &[
        optional("Subtype", RICH_KINDS),
        optional("Name", Kind::Text),
        optional("Instances", Kind::Dictionaries(&RICH_INSTANCE)),
    ],
    options: &[],
};

static RICH_CONTENT: Table = Table {
    what: "the rich media content",
    name: Some(("RichMediaContent", false)),
    clause: "13.7.2.3",
    number: 341,
    entries: &[optional("Configurations", Kind::Dictionaries(&RICH_CONFIGURATION))],
    options: &[],
};

static COMMAND: Table = Table {
    what: "a rich media command",
    name: Some(("RichMediaCommand", false)),
    clause: "12.6.4.18",
    number: 223,
    entries: &[required("C", Kind::Text), optional("A", Kind::Any)],
    options: &[],
};

static RENDITION_ACTION: Table = Table {
    what: "a rendition action",
    name: None,
    clause: "12.6.4.14",
    number: 218,
    entries: &[optional("OP", Kind::Integer(0, 4)), optional("JS", Kind::TextOrStream)],
    options: &[],
};

static COMMENT: Table = Table {
    what: "the external data of a comment on 3D artwork",
    name: Some(("ExData", true)),
    clause: "13.6.6",
    number: 324,
    entries: &[required("3DA", Kind::Any), required("3DV", Kind::Any)],
    options: &[],
};

/// The multimedia annotations of the document, by subtype.
#[derive(Default)]
struct Annotations {
    subtypes: BTreeMap<ObjectId, String>,
    /// The instances of rich media annotations.
    instances: BTreeMap<ObjectId, BTreeSet<ObjectId>>,
    /// The 3D streams of 3D annotations.
    artworks: BTreeMap<ObjectId, Rc<SharedArtwork>>,
    /// The views of rich media annotations.
    views: BTreeMap<ObjectId, Vec<ViewInfo>>,
    /// The 3D streams, which many annotations can show.
    shared: KnownArtworks,
    /// The assets of each `RichMediaContent`.
    assets: BTreeMap<ObjectId, Rc<BTreeSet<ObjectId>>>,
}

impl Annotations {
    fn is(&self, id: Option<ObjectId>, subtypes: &[&str]) -> bool {
        id.and_then(|id| self.subtypes.get(&id)).is_some_and(|s| subtypes.contains(&s.as_str()))
    }

    /// The views that a 3D or rich media annotation can show.
    fn views(&self, id: ObjectId) -> &[ViewInfo] {
        match self.artworks.get(&id) {
            Some(artwork) => &artwork.views,
            None => self.views.get(&id).map_or(&[], Vec::as_slice),
        }
    }
}

/// Checks the objects at one place of the document.
struct Checker<'c, 'a, 'p> {
    document: &'c Document<'a>,
    push: &'c mut Push<'p>,
    place: String,
    /// Objects that were checked already.
    seen: &'c mut BTreeSet<ObjectId>,
}

impl Checker<'_, '_, '_> {
    fn report(&mut self, clause: &'static str, message: impl AsRef<str>) {
        (self.push)(clause, format!("{}: {}", self.place, message.as_ref()));
    }

    /// Reports an error of `table`.
    fn wrong(&mut self, table: &Table, message: impl AsRef<str>) {
        self.report(table.clause, format!("{} {} (Table {})", table.what, message.as_ref(), table.number));
    }

    fn body(&self, object: &Object) -> Result<IndirectBody> {
        Ok(match object {
            Object::Reference(id) => self.document.file().get(*id)?.unwrap_or_else(|| Object::Null.into()),
            other => other.clone().into(),
        })
    }

    fn get(&self, dict: &Dictionary, key: &str) -> Result<Option<Object>> {
        let value = dict.get(key).map(|o| self.document.file().resolve(o)).transpose()?;
        Ok(value.filter(|v| *v != Object::Null))
    }

    fn dictionary(&self, dict: &Dictionary, key: &str) -> Result<Option<Dictionary>> {
        Ok(self.get(dict, key)?.and_then(|v| v.as_dictionary().cloned()))
    }

    /// Whether an object is seen for the first time.
    fn is_new(&mut self, object: &Object) -> bool {
        object.as_reference().is_none_or(|id| self.seen.insert(id))
    }

    /// Checks the entries of a dictionary.
    fn table(&mut self, dict: &Dictionary, table: &Table) -> Result<()> {
        if let Some((name, required)) = table.name
            && !dict.has_type(name)
            && (required || dict.contains_key("Type"))
        {
            self.wrong(table, format!("shall have the Type {name}"));
        }
        for entry in table.entries {
            self.entry(dict, entry, table)?;
        }
        if table.options.is_empty() {
            return Ok(());
        }
        for key in ["MH", "BE"] {
            match self.get(dict, key)? {
                None => {}
                Some(Object::Dictionary(options)) => {
                    for entry in table.options {
                        self.entry(&options, entry, table)?;
                    }
                }
                Some(_) => self.wrong(table, format!("shall have a dictionary as {key}")),
            }
        }
        Ok(())
    }

    fn entry(&mut self, dict: &Dictionary, entry: &Entry, table: &Table) -> Result<()> {
        let Some(object) = dict.get(entry.key) else {
            if entry.required {
                self.wrong(table, format!("shall have the entry {}", entry.key));
            }
            return Ok(());
        };
        // The reader leaves out entries whose value is null. Streams that many
        // annotations share take long to read.
        if matches!(entry.kind, Kind::Any) && *object != Object::Null {
            return Ok(());
        }
        let body = self.body(object)?;
        let key = entry.key;
        let value = body.as_object();
        if value == Some(&Object::Null) {
            if entry.required {
                self.wrong(table, format!("shall have the entry {key}"));
            }
            return Ok(());
        }
        let number = value.and_then(Object::as_number);
        let string = match value {
            Some(Object::String(s)) => Some(s.as_bytes()),
            _ => None,
        };
        let expected = match entry.kind {
            Kind::Any => return Ok(()),
            Kind::Name(names) if value.and_then(Object::as_name).is_some_and(|n| names.iter().any(|m| *n == **m)) => {
                return Ok(());
            }
            Kind::Name(names) => format!("one of the names {}", names.join(", ")),
            Kind::Integer(least, greatest) => {
                if value.and_then(Object::as_integer).is_some_and(|v| (least..=greatest).contains(&v)) {
                    return Ok(());
                }
                match (least, greatest) {
                    (i64::MIN, _) => "an integer".into(),
                    (_, i64::MAX) => format!("an integer of at least {least}"),
                    _ => format!("an integer from {least} to {greatest}"),
                }
            }
            Kind::Number(least, greatest) => {
                if number.is_some_and(|v| (least..=greatest).contains(&v)) {
                    return Ok(());
                }
                if least.is_infinite() {
                    "a number".into()
                } else if greatest.is_infinite() {
                    format!("a number of at least {least}")
                } else {
                    format!("a number from {least} to {greatest}")
                }
            }
            Kind::Positive if number.is_some_and(|v| v > 0.0) => return Ok(()),
            Kind::Positive => "a positive number".into(),
            Kind::Boolean if matches!(value, Some(Object::Boolean(_))) => return Ok(()),
            Kind::Boolean => "a boolean".into(),
            Kind::Text if string.is_some_and(|s| decode_text_string(s).is_ok()) => return Ok(()),
            Kind::Text => "a text string".into(),
            Kind::Ascii if string.is_some_and(<[u8]>::is_ascii) => return Ok(()),
            Kind::Ascii => "an ASCII string".into(),
            Kind::TextOrStream if string.is_some() || body.as_stream().is_some() => return Ok(()),
            Kind::TextOrStream => "a text string or stream".into(),
            Kind::Numbers(count) => {
                if numbers_of(self.document.file(), value)?.is_some_and(|v| v.len() == count) {
                    return Ok(());
                }
                format!("an array of {count} numbers")
            }
            Kind::Rgb => {
                let color = numbers_of(self.document.file(), value)?;
                if color.is_some_and(|v| v.len() == 3 && v.iter().all(|c| (0.0..=1.0).contains(c))) {
                    return Ok(());
                }
                "an array of three numbers from 0 to 1".into()
            }
            Kind::SpaceAndColor => {
                let items = value.and_then(Object::as_array).unwrap_or_default();
                let space = items.first().map(|s| self.document.file().resolve(s)).transpose()?;
                let is_rgb = space.as_ref().and_then(Object::as_name).is_some_and(|n| *n == "DeviceRGB");
                let color = items.get(1..).map(|c| Object::Array(c.to_vec()));
                let color = numbers_of(self.document.file(), color.as_ref())?;
                if is_rgb && color.is_some_and(|v| v.len() == 3 && v.iter().all(|c| (0.0..=1.0).contains(c))) {
                    return Ok(());
                }
                "an array with DeviceRGB and three numbers from 0 to 1".into()
            }
            Kind::Languages => {
                let items = value.and_then(Object::as_array).unwrap_or_default().iter();
                let items = items.map(|o| self.document.file().resolve(o)).collect::<Result<Vec<_>>>()?;
                if MultiLanguageText::from_object(&Object::Array(items)).is_ok() {
                    return Ok(());
                }
                "a multi-language text array (14.9.2.4)".into()
            }
            Kind::Version => {
                if self.version(dict, key)?.is_some() {
                    return Ok(());
                }
                "an array of integers that are not negative".into()
            }
            Kind::Dictionary(inner) => {
                if let Some(Object::Dictionary(d)) = value {
                    return self.table(d, inner);
                }
                "a dictionary".into()
            }
            Kind::Dictionaries(inner) => {
                if let Some(Object::Array(items)) = value {
                    for item in items {
                        match self.document.file().resolve(item)? {
                            Object::Dictionary(d) => self.table(&d, inner)?,
                            _ => self.wrong(table, format!("shall have an array of dictionaries as {key}")),
                        }
                    }
                    return Ok(());
                }
                "an array".into()
            }
            Kind::Form | Kind::Image => {
                let name = if matches!(entry.kind, Kind::Form) { "Form" } else { "Image" };
                let subtype = body.as_stream().and_then(|s| s.dict.get_name("Subtype"));
                if subtype.is_some_and(|s| *s == *name) {
                    return Ok(());
                }
                format!("an XObject with the Subtype {name}")
            }
        };
        self.wrong(table, format!("has a wrong {key}: it shall be {expected}"));
        Ok(())
    }

    /// An array of integers that are not negative.
    fn version(&self, dict: &Dictionary, key: &str) -> Result<Option<Vec<i64>>> {
        let Some(Object::Array(items)) = self.get(dict, key)? else { return Ok(None) };
        let items = items.iter().map(|o| Ok(self.document.file().resolve(o)?.as_integer().filter(|v| *v >= 0)));
        items.collect()
    }

    /// The value of an entry in `MH`, or else in `BE`.
    fn option(&self, dict: &Dictionary, key: &str) -> Result<Option<Object>> {
        for group in ["MH", "BE"] {
            if let Some(options) = self.dictionary(dict, group)?
                && let Some(value) = self.get(&options, key)?
            {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    // Renditions (13.2).

    fn rendition(&mut self, object: &Object) -> Result<()> {
        let mut stack = vec![object.clone()];
        let mut count = 0;
        while let Some(object) = stack.pop() {
            count += 1;
            if count > MAX_RENDITIONS {
                self.report("13.2.3.3", "there are too many renditions");
                return Ok(());
            }
            if !self.is_new(&object) {
                continue;
            }
            let Object::Dictionary(dict) = self.document.file().resolve(&object)? else {
                self.report("13.2.3", "a rendition shall be a dictionary (Table 277)");
                continue;
            };
            self.table(&dict, &RENDITION)?;
            for key in ["MH", "BE"] {
                let options = self.dictionary(&dict, key)?.unwrap_or_default();
                if let Some(criteria) = self.dictionary(&options, "C")? {
                    self.criteria(&criteria)?;
                }
            }
            if dict.get_name("S").is_some_and(|s| *s == "SR") {
                match self.get(&dict, "R")? {
                    Some(Object::Array(items)) => stack.extend(items.into_iter().rev()),
                    _ => self.report("13.2.3.3", "a selector rendition shall have an array R (Table 283)"),
                }
            } else {
                self.media_rendition(&dict)?;
            }
        }
        Ok(())
    }

    fn criteria(&mut self, criteria: &Dictionary) -> Result<()> {
        if let Some(size) = self.dictionary(criteria, "Z")?
            && self.version(&size, "V")?.is_some_and(|v| v.len() != 2)
        {
            self.wrong(&SCREEN_SIZE, "shall have a width and a height in V");
        }
        if let Some(value) = self.get(criteria, "P")? {
            let mut versions = Vec::new();
            for item in value.as_array().unwrap_or_default() {
                let name = self.document.file().resolve(item)?;
                versions.push(name.as_name().and_then(|n| telchar_file::Version::parse(n.as_bytes()).ok()));
            }
            let versions: Option<Vec<_>> = versions.into_iter().collect();
            if !versions.is_some_and(|v| matches!(v.len(), 1 | 2) && v.is_sorted()) {
                self.wrong(&CRITERIA, "shall have one or two names of versions in P, the lower one first");
            }
        }
        if let Some(value) = self.get(criteria, "L")? {
            let mut valid = value.as_array().is_some();
            for item in value.as_array().unwrap_or_default() {
                let Object::String(text) = self.document.file().resolve(item)? else {
                    valid = false;
                    break;
                };
                let text = read_text_string(text.as_bytes());
                valid &= crate::language::is_language_identifier(&text);
            }
            if !valid {
                self.wrong(&CRITERIA, "shall have an array of language identifiers as L");
            }
        }
        if let Some(Object::Array(viewers)) = self.get(criteria, "V")? {
            for viewer in &viewers {
                self.software(viewer)?;
            }
        }
        Ok(())
    }

    fn software(&mut self, object: &Object) -> Result<()> {
        let Object::Dictionary(dict) = self.document.file().resolve(object)? else { return Ok(()) };
        if let Some(uri) = text(self.document.file(), &dict, "U")?
            && !uri.strip_prefix(SoftwareIdentifier::SCHEME).is_some_and(|name| !name.is_empty())
        {
            self.wrong(&SOFTWARE, "shall have a URI with the scheme vnd.adobe.swname and a name as U");
        }
        if let (Some(low), Some(high)) = (self.version(&dict, "L")?, self.version(&dict, "H")?)
            && compare_versions(&low, &high) == Ordering::Greater
        {
            self.wrong(&SOFTWARE, "shall not have a version L that is higher than H");
        }
        if let Some(systems) = self.get(&dict, "OS")? {
            let mut seen = BTreeSet::new();
            let mut valid = systems.as_array().is_some();
            for system in systems.as_array().unwrap_or_default() {
                valid &= match self.document.file().resolve(system)? {
                    Object::String(name) => seen.insert(name.as_bytes().to_vec()),
                    _ => false,
                };
            }
            if !valid {
                self.wrong(&SOFTWARE, "shall have an array of different strings as OS");
            }
        }
        Ok(())
    }

    /// Checks the players of a clip or of play parameters. Returns whether
    /// they name one that can be used.
    fn players(&mut self, dict: &Dictionary) -> Result<bool> {
        let players = self.dictionary(dict, "PL")?.unwrap_or_default();
        let mut found = false;
        for key in ["MU", "A", "NU"] {
            let Some(Object::Array(items)) = self.get(&players, key)? else { continue };
            found |= key != "NU" && !items.is_empty();
            for item in &items {
                if let Object::Dictionary(player) = self.document.file().resolve(item)? {
                    self.software(player.get("PID").unwrap_or(&Object::Null))?;
                }
            }
        }
        Ok(found)
    }

    fn media_rendition(&mut self, dict: &Dictionary) -> Result<()> {
        let play = self.dictionary(dict, "P")?;
        let mut has_players = false;
        if let Some(play) = &play {
            self.table(play, &PLAY)?;
            has_players = self.players(play)?;
            if let Some(duration) = self.option(play, "D")?
                && let Some(duration) = duration.as_dictionary()
                && duration.get_name("S").is_some_and(|s| *s == "T")
                && !duration.contains_key("T")
            {
                self.wrong(&DURATION, "with the type T shall have the entry T");
            }
        } else if dict.contains_key("P") {
            self.report("13.2.3.2", "the play parameters P of a rendition shall be a dictionary (Table 282)");
        }
        match self.get(dict, "SP")? {
            None => {}
            Some(Object::Dictionary(screen)) => {
                self.table(&screen, &SCREEN)?;
                let floating = self.option(&screen, "F")?;
                if self.option(&screen, "W")? == Some(Object::Integer(0)) && floating.is_none() {
                    self.wrong(&SCREEN, "with a floating window shall have the entry F");
                }
                if let Some(Object::Dictionary(floating)) = floating
                    && self.version(&floating, "D")?.is_some_and(|d| d.len() != 2)
                {
                    self.wrong(&FLOATING, "shall have a width and a height in D");
                }
            }
            Some(_) => {
                self.report("13.2.3.2", "the screen parameters SP of a rendition shall be a dictionary (Table 282)");
            }
        }
        match self.get(dict, "C")? {
            Some(Object::Dictionary(_)) => self.clip(dict.get("C").unwrap_or(&Object::Null)),
            Some(_) => {
                self.report("13.2.3.2", "the clip C of a rendition shall be a dictionary (Table 282)");
                Ok(())
            }
            None => {
                if !has_players {
                    self.report("13.2.3.2", "a media rendition shall have a clip C or players (Table 282)");
                }
                Ok(())
            }
        }
    }

    fn clip(&mut self, object: &Object) -> Result<()> {
        let mut object = object.clone();
        let mut chain = BTreeSet::new();
        loop {
            if object.as_reference().is_some_and(|id| !chain.insert(id)) || chain.len() > MAX_RENDITIONS {
                self.report("13.2.4.3", "the sections of a media clip shall end in media clip data (D, Table 288)");
                return Ok(());
            }
            if !self.is_new(&object) {
                return Ok(());
            }
            let Object::Dictionary(dict) = self.document.file().resolve(&object)? else {
                self.report("13.2.4.3", "a media clip section shall have a media clip as D (Table 288)");
                return Ok(());
            };
            self.table(&dict, &CLIP)?;
            let data = dict.get("D").cloned().unwrap_or(Object::Null);
            if data == Object::Null {
                return Ok(());
            }
            if !dict.get_name("S").is_some_and(|s| *s == "MCS") {
                return self.clip_data(&dict, &data);
            }
            self.table(&dict, &CLIP_SECTION)?;
            for key in ["MH", "BE"] {
                let options = self.dictionary(&dict, key)?.unwrap_or_default();
                for key in ["B", "E"] {
                    let Some(offset) = self.dictionary(&options, key)? else { continue };
                    if let Some(kind) = offset.get_name("S")
                        && ["T", "F", "M"].iter().any(|k| *kind == **k)
                        && offset.get_bytes(kind.as_bytes()).is_none()
                    {
                        self.wrong(&OFFSET, format!("with the type {kind:?} shall have that entry"));
                    }
                }
            }
            object = data;
        }
    }

    fn clip_data(&mut self, dict: &Dictionary, data: &Object) -> Result<()> {
        self.table(dict, &CLIP_DATA)?;
        let has_players = self.players(dict)?;
        let body = self.body(data)?;
        if let Some(stream) = body.as_stream() {
            if !stream.dict.get_name("Subtype").is_some_and(|s| *s == "Form") {
                self.wrong(&CLIP_DATA, "shall have a file specification or a form XObject as D");
            }
            if dict.contains_key("CT") {
                self.wrong(&CLIP_DATA, "from a form XObject shall not have a media type CT");
            }
        } else {
            // The rest is checked with the other file specifications.
            if !body.dictionary().is_some_and(|d| d.has_type("Filespec")) {
                self.wrong(&CLIP_DATA, "shall have a full file specification with a Type as D");
            }
            if !dict.contains_key("CT") && !has_players {
                self.wrong(&CLIP_DATA, "shall have a media type CT or players");
            }
        }
        if let Some(media_type) = text(self.document.file(), dict, "CT")?
            && !is_content_type(&media_type)
        {
            self.wrong(&CLIP_DATA, format!("has the media type {media_type:?}, which is not valid (RFC 2045)"));
        }
        if let Some(permissions) = self.dictionary(dict, "P")?
            && let Some(allowed) = text(self.document.file(), &permissions, "TF")?
            && !TemporaryFiles::NAMES.contains(&allowed.as_str())
        {
            self.wrong(&PERMISSIONS, format!("shall have one of {} as TF", TemporaryFiles::NAMES.join(", ")));
        }
        if let Some(Object::String(url)) = self.option(dict, "BU")?
            && !std::str::from_utf8(url.as_bytes()).is_ok_and(is_absolute_url)
        {
            self.wrong(&CLIP_DATA, "shall have an absolute URL as BU (Table 287)");
        }
        Ok(())
    }

    // 3D artwork (13.6).

    /// Checks `Style` and `Window`, which have the same rules in Tables 310
    /// and 338.
    fn presentation(&mut self, dict: &Dictionary, table: &Table) -> Result<()> {
        let Some(window) = self.dictionary(dict, "Window")? else { return Ok(()) };
        if !dict.get_name("Style").is_some_and(|s| *s == "Windowed") {
            self.wrong(table, "with a Window shall have the Style Windowed");
        }
        for (key, greatest) in [("Width", 576.0), ("Height", 432.0)] {
            let extent = self.dictionary(&window, key)?.unwrap_or_default();
            let value = |key: &str, otherwise: f64| {
                Ok::<_, telchar_syntax::Error>(self.get(&extent, key)?.and_then(|v| v.as_number()).unwrap_or(otherwise))
            };
            if value("Min", 72.0)? > value("Max", greatest)? {
                self.wrong(&EXTENT, format!("shall not have a Min that is greater than Max ({key})"));
            }
        }
        Ok(())
    }

    fn artwork_annotation(&mut self, dict: &Dictionary, known: &mut Annotations) -> Result<()> {
        self.table(dict, &ARTWORK_ANNOTATION)?;
        if let Some(activation) = self.dictionary(dict, "3DA")? {
            self.presentation(&activation, &ARTWORK_ACTIVATION)?;
        }
        if let (Some(view_box), Some(rect)) =
            (numbers_of(self.document.file(), dict.get("3DB"))?, numbers_of(self.document.file(), dict.get("Rect"))?)
            && let ([a, b, c, d], [e, f, g, h]) = (&view_box[..], &rect[..])
        {
            let (width, height) = ((g - e).abs() / 2.0, (h - f).abs() / 2.0);
            // Numbers in files are rounded.
            let inside =
                [a, c].iter().all(|v| v.abs() <= width + 0.01) && [b, d].iter().all(|v| v.abs() <= height + 0.01);
            if !inside {
                self.wrong(&ARTWORK_ANNOTATION, "shall have a view box 3DB inside of Rect, relative to its centre");
            }
        }
        if let Some(units) = self.dictionary(dict, "3DU")? {
            for (label, scales) in [("TU", ["TSm", "TSn"]), ("UU", ["USm", "USn"]), ("DU", ["DSm", "DSn"])] {
                if !units.contains_key(label) && scales.iter().any(|s| units.contains_key(s)) {
                    self.wrong(&UNITS, format!("with a scale shall have the label {label}"));
                }
            }
        }
        if let Some(position) = self.get(dict, "GEO")? {
            self.position(&position)?;
        }
        if dict.get_reference("3DD").is_none_or(|id| !known.shared.contains_key(&id))
            && let Some(reference) = self.dictionary(dict, "3DD")?
            && !reference.has_type("3DRef")
        {
            self.report("13.6.3.3", "a 3D reference dictionary shall have the Type 3DRef (Table 314)");
        }
        let Some((id, artwork)) = self.document.shared_artwork(dict, &mut known.shared)? else {
            self.wrong(&ARTWORK_ANNOTATION, "shall have a 3D stream, or a reference to one, as 3DD");
            return Ok(());
        };
        let SharedArtwork { dict: stream_dict, views, .. } = &*artwork;
        if let Some(view) = dict.get("3DV") {
            self.view_reference(view, views, "3DV of the 3D annotation", "13.6.2")?;
        }
        if !self.is_new(&id.into()) {
            return Ok(());
        }
        self.artwork(stream_dict, views)?;
        let Some((_, stream)) = self.document.artwork_stream(dict)? else { return Ok(()) };
        let data = self.document.stream_data(&stream)?;
        let formats = [ArtworkFormat::U3d, ArtworkFormat::Prc];
        let format = formats.into_iter().find(|f| stream_dict.get_name("Subtype").is_some_and(|s| *s == *f.name()));
        if let Some(format) = format
            && !data.starts_with(format.signature())
        {
            self.report("13.6.3", format!("the data of the 3D stream {id} are not in the format {}", format.name()));
        }
        Ok(())
    }

    fn position(&mut self, position: &Object) -> Result<()> {
        let clause = "12.10.2";
        let Some(dict) = position.as_dictionary() else {
            self.report(clause, "GEO of a 3D annotation shall be a measure dictionary (Table 309)");
            return Ok(());
        };
        if !dict.get_name("Subtype").is_some_and(|s| *s == "GEO") {
            self.report(clause, "GEO of a 3D annotation shall have the Subtype GEO (Table 266)");
        }
        if self.dictionary(dict, "GCS")?.is_none() {
            self.report(clause, "GEO of a 3D annotation shall have a coordinate system GCS (Table 269)");
        }
        let numbers = |key: &str| -> Result<usize> {
            Ok(numbers_of(self.document.file(), dict.get(key))?.map_or(0, |v| v.len()))
        };
        let (positions, locals) = (numbers("GPTS")?, numbers("LPTS")?);
        if positions == 0 || !positions.is_multiple_of(3) {
            self.report(clause, "GPTS of a 3D annotation shall have points with three numbers (Table 269)");
        } else if locals != positions {
            self.report(clause, "LPTS and GPTS of a 3D annotation shall have the same number of points (Table 269)");
        }
        Ok(())
    }

    /// Checks a value that selects a view.
    fn view_reference(&mut self, value: &Object, views: &[ViewInfo], what: &str, clause: &'static str) -> Result<()> {
        let resolved = self.document.file().resolve(value)?;
        let valid = match &resolved {
            Object::Null => true,
            // Not one of the list, although it should be.
            Object::Dictionary(dict) => {
                if self.document.view_index(value, views)?.is_none() && self.is_new(value) {
                    self.view(dict, false)?;
                }
                true
            }
            Object::Name(name) => ["F", "L", "D"].iter().any(|n| *name == **n),
            _ => self.document.view_index(value, views)?.is_some(),
        };
        if !valid {
            self.report(clause, format!("{what} shall be a view, its index or name, or F, L or D"));
        }
        Ok(())
    }

    fn artwork(&mut self, dict: &Dictionary, views: &[ViewInfo]) -> Result<()> {
        let clause = "13.6.3";
        if dict.contains_key("Type") && !dict.has_type("3D") {
            self.report(clause, "the Type of a 3D stream shall be 3D (Table 311)");
        }
        let subtype = dict.get_name("Subtype");
        let is_prc = subtype.is_some_and(|s| *s == "PRC");
        if !is_prc && !subtype.is_some_and(|s| *s == "U3D") {
            self.report(clause, "the Subtype of a 3D stream shall be U3D or PRC (Table 311)");
        }
        match self.get(dict, "VA")? {
            None | Some(Object::Array(_)) => {}
            Some(_) => self.report(clause, "the views VA of a 3D stream shall be an array (Table 311)"),
        }
        for view in views {
            if view.id.is_none_or(|id| self.seen.insert(id)) {
                self.view(&view.dict, is_prc)?;
            }
        }
        if let Some(default) = dict.get("DV") {
            self.view_reference(default, views, "the default view DV of a 3D stream", clause)?;
        }
        if let Some(script) = dict.get("OnInstantiate")
            && self.body(script)?.as_stream().is_none()
        {
            self.report(clause, "OnInstantiate of a 3D stream shall be a stream (Table 311)");
        }
        self.entry(dict, &optional("AN", Kind::Dictionary(&ARTWORK_ANIMATION)), &ARTWORK_STREAM)?;
        if let Some(space) = self.get(dict, "ColorSpace")? {
            let family = match &space {
                Object::Array(items) => items.first().map(|o| self.document.file().resolve(o)).transpose()?,
                other => Some(other.clone()),
            };
            let family = family.as_ref().and_then(Object::as_name);
            if !family.is_some_and(|f| ["DeviceRGB", "CalRGB", "ICCBased"].iter().any(|n| *f == **n)) {
                self.report(clause, "the ColorSpace of a 3D stream shall be DeviceRGB, CalRGB or ICCBased (Table 311)");
            }
        }
        Ok(())
    }

    fn view(&mut self, dict: &Dictionary, is_prc: bool) -> Result<()> {
        self.table(dict, &VIEW)?;
        let source = dict.get_name("MS");
        let needs = if source.is_some_and(|s| *s == "M") {
            let matrix = numbers_of(self.document.file(), dict.get("C2W"))?;
            (!matrix.is_some_and(|m| m.len() == 12)).then_some("with the MS M shall have twelve numbers in C2W")
        } else if source.is_some_and(|s| *s == "U3D") {
            if is_prc {
                self.wrong(&VIEW, "of PRC artwork shall not have the MS U3D");
            }
            let path = self.get(dict, "U3DPath")?;
            let is_path = matches!(&path, Some(Object::String(_)))
                || matches!(&path, Some(Object::Array(items)) if !items.is_empty());
            (!is_path).then_some("with the MS U3D shall have the U3DPath of a node")
        } else {
            None
        };
        if let Some(message) = needs {
            self.wrong(&VIEW, message);
        }
        if let Some(projection) = self.dictionary(dict, "P")? {
            self.projection(&projection)?;
        }
        if dict.contains_key("O") && (source.is_none() || !dict.contains_key("P")) {
            self.wrong(&VIEW, "with an overlay O shall also have MS and P");
        }
        let modes = self.dictionary(dict, "RM")?;
        if let Some(mode) = &modes {
            self.face_color(mode)?;
        }
        let Some(nodes) = self.get(dict, "NA")? else { return self.view_parts(dict) };
        let mut names = BTreeSet::new();
        for node in nodes.as_array().unwrap_or_default() {
            let Object::Dictionary(node) = self.document.file().resolve(node)? else { continue };
            if let Some(name) = text(self.document.file(), &node, "N")?
                && !names.insert(name.clone())
            {
                self.wrong(&NODE, format!("shall have a unique name N, not {name:?}"));
            }
            if node.contains_key("Data") && node.get_reference("Instance").is_none() {
                self.wrong(&NODE, "with Data shall have a reference to an Instance");
            }
            if let Some(mode) = self.dictionary(&node, "RM")? {
                self.face_color(&mode)?;
            }
        }
        self.view_parts(dict)
    }

    /// Cross sections and measurements of a view.
    fn view_parts(&mut self, dict: &Dictionary) -> Result<()> {
        if let Some(Object::Array(sections)) = self.get(dict, "SA")? {
            for section in &sections {
                let Object::Dictionary(section) = self.document.file().resolve(section)? else { continue };
                let Some(orientation) = self.get(&section, "O")? else { continue };
                let items = orientation.as_array().unwrap_or_default().iter();
                let items = items.map(|o| self.document.file().resolve(o)).collect::<Result<Vec<_>>>()?;
                let empty = items.iter().filter(|o| **o == Object::Null).count();
                let numbers = items.iter().filter(|o| o.as_number().is_some()).count();
                if (empty, numbers) != (1, 2) {
                    self.wrong(&CROSS_SECTION, "shall have two numbers and one null in O");
                }
            }
        }
        let Some(list) = self.get(dict, "MA")? else { return Ok(()) };
        let Object::Array(measurements) = list else {
            self.wrong(&VIEW, "shall have an array of measurements as MA");
            return Ok(());
        };
        for object in &measurements {
            if !self.is_new(object) {
                continue;
            }
            match self.document.file().resolve(object)? {
                Object::Dictionary(dict) => self.measurement(&dict, object.as_reference())?,
                _ => self.wrong(&VIEW, "shall have dictionaries in MA"),
            }
        }
        Ok(())
    }

    fn face_color(&mut self, mode: &Dictionary) -> Result<()> {
        match self.get(mode, "FC")? {
            Some(Object::Name(name)) if name == "BG" => Ok(()),
            Some(Object::Name(_)) => {
                self.wrong(&RENDER_MODE, "shall have the name BG or a colour as FC");
                Ok(())
            }
            _ => self.entry(mode, &optional("FC", Kind::SpaceAndColor), &RENDER_MODE),
        }
    }

    fn projection(&mut self, dict: &Dictionary) -> Result<()> {
        let is_perspective = dict.get_name("Subtype").is_some_and(|s| *s == "P");
        let near = self.get(dict, "N")?.and_then(|v| v.as_number());
        if is_perspective && !dict.contains_key("FOV") {
            self.wrong(&PROJECTION, "of a perspective shall have the field of view FOV");
        }
        // Also with CS ANF, where its value has no meaning.
        if is_perspective && !near.is_some_and(|n| n > 0.0) {
            self.wrong(&PROJECTION, "of a perspective shall have a positive N");
        }
        let size = self.get(dict, "PS")?;
        let valid = match &size {
            Some(Object::Name(name)) => ["W", "H", "Min", "Max"].iter().any(|n| *name == **n),
            Some(size) => size.as_number().is_some_and(|v| v > 0.0),
            None => true,
        };
        if !valid {
            self.wrong(&PROJECTION, "shall have a positive number or W, H, Min or Max as PS");
        }
        Ok(())
    }

    fn measurement(&mut self, dict: &Dictionary, id: Option<ObjectId>) -> Result<()> {
        self.table(dict, &MEASUREMENT)?;
        let subtype = dict.get_name("Subtype");
        if let Some((_, table)) = MEASUREMENTS.iter().find(|(name, _)| subtype.is_some_and(|s| *s == **name)) {
            self.table(dict, table)?;
        }
        if dict.contains_key("A3") != dict.contains_key("A4") {
            self.report("13.6.7.3.5", "a 3D measurement of an arc shall have both A3 and A4 (Table 330)");
        }
        if let Some(size) = self.version(dict, "TB")?
            && size.len() != 2
        {
            self.report("13.6.7.3.6", "a 3D comment note shall have two integers in TB (Table 331)");
        }
        let Some(comment) = dict.get("S").filter(|o| **o != Object::Null) else { return Ok(()) };
        let annotation = self.document.file().resolve(comment)?;
        let annotation = annotation.as_dictionary();
        let data = annotation.map(|a| self.dictionary(a, "ExData")).transpose()?.flatten();
        if comment.as_reference().is_none()
            || !annotation.and_then(|a| a.get_name("Subtype")).is_some_and(|s| *s == "Projection")
        {
            self.wrong(&MEASUREMENT, "shall have a reference to a projection annotation as S");
        } else if id.is_some() && data.and_then(|d| d.get_reference("M3DREF")) != id {
            self.report("13.6.7.4", "the projection annotation of a 3D measurement shall refer to it (Table 332)");
        }
        Ok(())
    }

    // Rich media (13.7).

    fn rich_media_annotation(&mut self, dict: &Dictionary, known: &mut Annotations) -> Result<()> {
        let Some(content) = self.dictionary(dict, "RichMediaContent")? else {
            self.report("13.7.2", "a rich media annotation shall have a dictionary RichMediaContent (Table 333)");
            return Ok(());
        };
        let references = |key: &str| -> Result<Vec<Object>> {
            Ok(match self.get(&content, key)? {
                Some(Object::Array(items)) => items,
                _ => Vec::new(),
            })
        };
        let (views, configurations) = (references("Views")?, references("Configurations")?);
        if self.is_new(dict.get("RichMediaContent").unwrap_or(&Object::Null)) {
            self.rich_media_content(&content, &views, &configurations)?;
        }
        let settings = match dict.get("RichMediaSettings").map(|o| self.document.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => return Ok(()),
            Some(Object::Dictionary(settings)) => settings,
            Some(_) => {
                self.report("13.7.2", "RichMediaSettings shall be a dictionary (Table 333)");
                return Ok(());
            }
        };
        if !self.is_new(dict.get("RichMediaSettings").unwrap_or(&Object::Null)) {
            self.report("13.7.2", "each rich media annotation shall have its own RichMediaSettings (Table 333)");
            return Ok(());
        }
        self.table(&settings, &RICH_SETTINGS)?;
        let Some(activation) = self.dictionary(&settings, "Activation")? else { return Ok(()) };
        if let Some(presentation) = self.dictionary(&activation, "Presentation")? {
            self.presentation(&presentation, &PRESENTATION)?;
        }
        for (key, list, of) in [("View", &views, "Views"), ("Configuration", &configurations, "Configurations")] {
            if let Some(object) = activation.get(key)
                && (object.as_reference().is_none() || !list.contains(object))
            {
                self.wrong(&RICH_ACTIVATION, format!("shall have a reference from {of} as {key}"));
            }
        }
        if let Some(scripts) = self.get(&activation, "Scripts")? {
            let id = dict.get_reference("RichMediaContent");
            let assets = match id.and_then(|id| known.assets.get(&id)) {
                Some(assets) => Rc::clone(assets),
                None => {
                    let tree = content.get("Assets");
                    let entries = tree.map(|t| crate::navigation::read_tree(self.document.file(), t, false));
                    let entries = entries.transpose()?.unwrap_or_default();
                    let assets = Rc::new(entries.iter().filter_map(|(_, value)| value.as_reference()).collect());
                    if let Some(id) = id {
                        known.assets.insert(id, Rc::clone(&assets));
                    }
                    assets
                }
            };
            let listed = |o: &Object| o.as_reference().is_some_and(|id| assets.contains(&id));
            if !scripts.as_array().is_some_and(|s| s.iter().all(listed)) {
                self.wrong(&RICH_ACTIVATION, "shall have an array of references to assets as Scripts");
            }
        }
        Ok(())
    }

    fn rich_media_content(&mut self, content: &Dictionary, views: &[Object], configurations: &[Object]) -> Result<()> {
        self.table(content, &RICH_CONTENT)?;
        match self.document.rich_media_assets(content) {
            Err(e) => self.report("13.7.2.3.2", format!("the assets of rich media: {}", e.message)),
            Ok(assets) => {
                for (name, file) in assets {
                    if let Some(problem) = asset_name_problem(&name) {
                        self.report("13.7.2.3.2", format!("the name {name:?} of an asset {problem}"));
                    }
                    if file.stream.is_none() {
                        self.report("13.7.2.3.1", format!("the asset {name:?} shall be an embedded file (Table 341)"));
                    }
                    if file.name != name {
                        let message =
                            format!("the asset {name:?} shall have that name in F and UF, not {:?}", file.name);
                        self.report("13.7.2.3.2", message);
                    }
                }
            }
        }
        let mut names = BTreeSet::new();
        let mut instances = BTreeSet::new();
        for object in configurations {
            if object.as_reference().is_none() {
                self.wrong(&RICH_CONTENT, "shall have references in Configurations");
            }
            let Object::Dictionary(dict) = self.document.file().resolve(object)? else { continue };
            if let Some(name) = text(self.document.file(), &dict, "Name")?
                && !names.insert(name.clone())
            {
                self.wrong(&RICH_CONFIGURATION, format!("shall have a unique Name, not {name:?}"));
            }
            let Some(Object::Array(items)) = self.get(&dict, "Instances")? else { continue };
            for item in &items {
                match item.as_reference() {
                    Some(id) => drop(instances.insert(id)),
                    None => self.wrong(&RICH_CONFIGURATION, "shall have references in Instances"),
                }
                let Object::Dictionary(instance) = self.document.file().resolve(item)? else { continue };
                if instance.get_reference("Asset").is_none() {
                    self.wrong(&RICH_INSTANCE, "shall have a reference to a file specification as Asset");
                }
            }
        }
        for object in views {
            if object.as_reference().is_none() {
                self.wrong(&RICH_CONTENT, "shall have references in Views");
            }
            let Object::Dictionary(view) = self.document.file().resolve(object)? else {
                self.wrong(&RICH_CONTENT, "shall have 3D views in Views");
                continue;
            };
            if self.is_new(object) {
                self.view(&view, false)?;
            }
            let mut users = Vec::new();
            for key in ["NA", "Params"] {
                let Some(Object::Array(items)) = self.get(&view, key)? else { continue };
                for item in &items {
                    let item = self.document.file().resolve(item)?;
                    users.extend(item.as_dictionary().and_then(|d| d.get("Instance")).cloned());
                }
            }
            if !users.iter().all(|o| o.as_reference().is_some_and(|id| instances.contains(&id))) {
                self.wrong(&PARAMETERS, "shall have a reference from Instances as Instance");
            }
        }
        Ok(())
    }

    // Actions and comments.

    fn action(&mut self, kind: &str, dict: &Dictionary, known: &Annotations) -> Result<()> {
        match kind {
            "Rendition" => self.rendition_action(dict, known),
            "GoTo3DView" => {
                let clause = "12.6.4.16";
                let target = dict.get_reference("TA");
                if !known.is(target, &["3D", "RichMedia"]) {
                    self.report(clause, "TA of a GoTo3DView action shall be a 3D or rich media annotation (Table 220)");
                    return Ok(());
                }
                let views = target.map_or(&[][..], |id| known.views(id));
                let value = dict.get("V").unwrap_or(&Object::Null);
                // Also relative to the current view.
                let resolved = self.document.file().resolve(value)?;
                if resolved.as_name().is_some_and(|n| *n == "N" || *n == "P") {
                    return Ok(());
                }
                self.view_reference(value, views, "V of a GoTo3DView action", clause)
            }
            "RichMediaExecute" => {
                let clause = "12.6.4.18";
                let target = dict.get_reference("TA");
                if !known.is(target, &["RichMedia"]) {
                    self.report(clause, "TA of a RichMediaExecute action shall be a rich media annotation (Table 222)");
                }
                if let Some(instance) = dict.get("TI") {
                    let instances = target.and_then(|id| known.instances.get(&id));
                    let instance = instance.as_reference();
                    if !instance.is_some_and(|id| instances.is_some_and(|i| i.contains(&id))) {
                        self.report(clause, "TI of a RichMediaExecute action shall be an instance of TA (Table 222)");
                    }
                }
                let Some(command) = self.dictionary(dict, "CMD")? else {
                    self.report(clause, "CMD of a RichMediaExecute action shall be a dictionary (Table 222)");
                    return Ok(());
                };
                self.table(&command, &COMMAND)?;
                let arguments = match self.get(&command, "A")? {
                    None => Vec::new(),
                    Some(Object::Array(items)) => {
                        items.iter().map(|o| self.document.file().resolve(o)).collect::<Result<_>>()?
                    }
                    Some(other) => vec![other],
                };
                let valid = |o: &Object| matches!(o, Object::String(_) | Object::Boolean(_)) || o.as_number().is_some();
                if !arguments.iter().all(valid) {
                    self.wrong(&COMMAND, "shall have text, numbers or booleans as A");
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn rendition_action(&mut self, dict: &Dictionary, known: &Annotations) -> Result<()> {
        self.table(dict, &RENDITION_ACTION)?;
        let operation = self.get(dict, "OP")?.and_then(|o| o.as_integer());
        if operation.is_none() && !dict.contains_key("JS") {
            self.wrong(&RENDITION_ACTION, "shall have an operation OP or a script JS");
        }
        let annotation = dict.get_reference("AN");
        if (operation.is_some() || dict.contains_key("AN")) && !known.is(annotation, &["Screen"]) {
            self.wrong(&RENDITION_ACTION, "shall have a screen annotation of a page as AN");
        } else if let Some(id) = annotation
            && self.document.file().get_dictionary(id)?.get_reference("P").is_none()
        {
            self.report(
                "12.5.6.18",
                format!("the screen annotation {id} of a rendition action shall have P (Table 190)"),
            );
        }
        match dict.get("R").filter(|o| **o != Object::Null) {
            Some(rendition) => self.rendition(rendition),
            None => {
                if matches!(operation, Some(0 | 4)) {
                    self.wrong(&RENDITION_ACTION, "that plays shall have a rendition R");
                }
                Ok(())
            }
        }
    }

    /// `ExData` of a markup annotation.
    fn external_data(
        &mut self,
        dict: &Dictionary,
        known: &Annotations,
        names: &BTreeMap<String, ObjectId>,
    ) -> Result<()> {
        let Some(data) = self.dictionary(dict, "ExData")? else { return Ok(()) };
        let subtype = data.get_name("Subtype");
        if subtype.is_some_and(|s| *s == "Markup3D") {
            self.table(&data, &COMMENT)?;
            let annotation = match self.get(&data, "3DA")? {
                None => return Ok(()),
                Some(Object::String(name)) => names.get(&read_text_string(name.as_bytes())).copied(),
                Some(_) => data.get_reference("3DA"),
            };
            // In practice, comments also belong to artwork in rich media.
            if !known.is(annotation, &["3D", "RichMedia"]) {
                self.wrong(&COMMENT, "shall have a 3D annotation, or the name of one on the same page, as 3DA");
            }
            match data.get("3DV").map(|v| self.document.file().resolve(v)).transpose()? {
                Some(Object::Dictionary(view)) => {
                    if self.is_new(data.get("3DV").unwrap_or(&Object::Null)) {
                        self.view(&view, false)?;
                    }
                }
                Some(Object::Null) | None => {}
                Some(_) => self.wrong(&COMMENT, "shall have a 3D view as 3DV"),
            }
            if let Some(checksum) = self.get(&data, "MD5")?
                && !matches!(&checksum, Object::String(s) if s.as_bytes().len() == 16)
            {
                self.wrong(&COMMENT, "shall have a string of 16 bytes as MD5");
            }
        } else if subtype.is_some_and(|s| *s == "3DM") {
            let measurement = data.get_reference("M3DREF").map(|id| self.document.file().resolve(&id.into()));
            let measurement = measurement.transpose()?;
            let kind = measurement.as_ref().and_then(Object::as_dictionary).and_then(|d| d.get_name("Subtype"));
            if !kind.is_some_and(|k| MEASUREMENTS.iter().any(|(name, _)| *k == **name)) {
                self.report("13.6.7.4", "M3DREF of a projection annotation shall be a 3D measurement (Table 332)");
            }
        }
        Ok(())
    }
}

/// The entry `AN` of 3D streams; the others have rules of their own.
static ARTWORK_STREAM: Table =
    Table { what: "a 3D stream", name: None, clause: "13.6.3", number: 311, entries: &[], options: &[] };

impl Document<'_> {
    /// Checks renditions, 3D artwork and rich media, and what refers to them.
    pub(crate) fn check_multimedia(&self, pages: &[PageInfo], push: &mut Push<'_>) {
        // The annotations first, because actions on other pages refer to them.
        let mut known = Annotations::default();
        let mut all = Vec::new();
        for (index, page) in pages.iter().enumerate() {
            // Damaged annotations are reported elsewhere.
            for object in annotation_list(self.file(), page).unwrap_or_default() {
                let Ok(Object::Dictionary(dict)) = self.file().resolve(&object) else { continue };
                let Some(subtype) = dict.get_name("Subtype") else { continue };
                let subtype = String::from_utf8_lossy(subtype.as_bytes()).into_owned();
                if let Some(id) = object.as_reference()
                    && SUBTYPES.contains(&subtype.as_str())
                {
                    self.collect(id, &subtype, &dict, &mut known);
                }
                all.push((index, object.as_reference(), subtype, dict));
            }
        }
        let mut names: BTreeMap<usize, BTreeMap<String, ObjectId>> = BTreeMap::new();
        for (page, id, _, dict) in &all {
            if let (Some(id), Ok(Some(name))) = (id, text(self.file(), dict, "NM")) {
                names.entry(*page).or_default().insert(name, *id);
            }
        }
        let mut seen = BTreeSet::new();
        let none = BTreeMap::new();
        for (page, id, subtype, dict) in &all {
            let place = match id {
                Some(id) => format!("{subtype} annotation {id}"),
                None => format!("{subtype} annotation on page {}", page + 1),
            };
            let mut checker = Checker { document: self, push, place, seen: &mut seen };
            let result = match subtype.as_str() {
                "3D" => checker.artwork_annotation(dict, &mut known),
                "RichMedia" => checker.rich_media_annotation(dict, &mut known),
                _ => Ok(()),
            };
            let result = result.and_then(|()| checker.external_data(dict, &known, names.get(page).unwrap_or(&none)));
            if let Err(e) = result {
                checker.report("13", e.message);
            }
        }
        // Damaged actions are reported elsewhere.
        for action in self.actions().unwrap_or_default() {
            let place = action.place.to_string();
            let mut checker = Checker { document: self, push, place, seen: &mut seen };
            if let Err(e) = checker.action(&action.kind, &action.dict, &known) {
                checker.report("13", e.message);
            }
        }
        for (name, value) in self.name_tree(NameTree::Renditions).unwrap_or_default() {
            let name = decode_text_string(&name).map(|t| t.text).unwrap_or_default();
            let place = format!("rendition {name:?}");
            let mut checker = Checker { document: self, push, place, seen: &mut seen };
            // What is not a dictionary is reported with the name dictionary.
            if !matches!(self.file().resolve(&value), Ok(Object::Dictionary(_))) {
                continue;
            }
            if let Err(e) = checker.rendition(&value) {
                checker.report("13.2.3", e.message);
            }
        }
    }

    /// What actions can refer to in an annotation.
    fn collect(&self, id: ObjectId, subtype: &str, dict: &Dictionary, known: &mut Annotations) {
        known.subtypes.insert(id, subtype.to_owned());
        match subtype {
            "3D" => {
                if let Ok(Some((_, artwork))) = self.shared_artwork(dict, &mut known.shared) {
                    known.artworks.insert(id, artwork);
                }
            }
            "RichMedia" => {
                let Ok(Some(content)) = self.resolved_dictionary(dict, "RichMediaContent") else { return };
                let mut instances = BTreeSet::new();
                let list = |dict: &Dictionary, key: &str| {
                    let list = dict.get(key).and_then(|o| self.file().resolve(o).ok());
                    list.as_ref().and_then(Object::as_array).unwrap_or_default().to_vec()
                };
                for configuration in list(&content, "Configurations") {
                    if let Ok(Object::Dictionary(configuration)) = self.file().resolve(&configuration) {
                        instances.extend(list(&configuration, "Instances").iter().filter_map(Object::as_reference));
                    }
                }
                known.instances.insert(id, instances);
                known.views.insert(id, self.view_list(&content, "Views").unwrap_or_default());
            }
            _ => {}
        }
    }
}
