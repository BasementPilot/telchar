//! Descriptions of XMP properties, which PDF/A-3 demands for all properties
//! that are not in its list of schemas, and the types of values
//! (ISO 19005-3 6.6.2.3, ISO 16684-1, the XMP Specification of 2005).
//!
//! The names of types are compared without regard to upper and lower case.

use crate::metadata::Metadata;
use crate::structure::err;
use crate::xmp::{Xmp, XmpItem, XmpProperty, XmpValue, namespace};
use telchar_syntax::{PdfDate, Result};
use std::collections::BTreeMap;

pub(crate) const EXTENSION: &str = "http://www.aiim.org/pdfa/ns/extension/";
pub(crate) const SCHEMA: &str = "http://www.aiim.org/pdfa/ns/schema#";
pub(crate) const PROPERTY: &str = "http://www.aiim.org/pdfa/ns/property#";
pub(crate) const TYPE: &str = "http://www.aiim.org/pdfa/ns/type#";
pub(crate) const FIELD: &str = "http://www.aiim.org/pdfa/ns/field#";

/// Whether the value of a property comes from the document or its author.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XmpCategory {
    /// Programs derive it from the document, for example a number of pages.
    Internal,
    /// A person or the surroundings decide on it.
    External,
}

impl XmpCategory {
    fn name(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::External => "external",
        }
    }
}

/// A description of a property for [`XmpSchema`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmpPropertyDescription {
    /// The name within the namespace.
    pub name: String,
    /// The type, such as `Text`, `Integer`, `Boolean`, `Date`, `URI`,
    /// `Lang Alt`, `bag Text`, `seq Date`, or one of the schema.
    pub value_type: String,
    /// Who decides on the value.
    pub category: XmpCategory,
    /// What the property means.
    pub description: String,
}

/// A structure that is the type of values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmpTypeDescription {
    /// The name for `value_type`.
    pub name: String,
    /// The namespace of the fields.
    pub namespace: String,
    /// The prefix for the namespace.
    pub prefix: String,
    /// What it is.
    pub description: String,
    /// The fields: name, type, and meaning.
    pub fields: Vec<(String, String, String)>,
}

/// A description of own metadata properties: an extension schema of PDF/A
/// (ISO 19005-3 6.6.2.3.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmpSchema {
    /// What the schema is for.
    pub name: String,
    /// The namespace of the properties.
    pub namespace: String,
    /// The prefix that the properties are written with.
    pub prefix: String,
    /// The properties.
    pub properties: Vec<XmpPropertyDescription>,
    /// Types of values that are structures of their own.
    pub types: Vec<XmpTypeDescription>,
}

/// Adds descriptions of properties to metadata.
pub(crate) fn describe(metadata: &mut Metadata, schemas: &[XmpSchema]) -> Result<()> {
    let container = XmpSchema::container(schemas);
    match metadata.properties.iter_mut().find(|p| p.is(EXTENSION, "schemas")) {
        None => metadata.properties.push(container),
        Some(own) => match (&mut own.value, container.value) {
            (XmpValue::Bag(items), XmpValue::Bag(added)) => items.extend(added),
            _ => return Err(err("pdfaExtension:schemas shall be a bag")),
        },
    }
    Ok(())
}

fn known(uri: &str, name: &str, value: impl Into<XmpValue>) -> XmpProperty {
    XmpProperty::known(uri, name, value.into())
}

impl XmpSchema {
    /// A schema without properties.
    #[must_use]
    pub fn new(name: impl Into<String>, namespace: impl Into<String>, prefix: impl Into<String>) -> Self {
        let (name, namespace, prefix) = (name.into(), namespace.into(), prefix.into());
        Self { name, namespace, prefix, properties: Vec::new(), types: Vec::new() }
    }

    /// Adds the description of a property.
    #[must_use]
    pub fn with(mut self, name: &str, value_type: &str, category: XmpCategory, description: &str) -> Self {
        self.properties.push(XmpPropertyDescription {
            name: name.into(),
            value_type: value_type.into(),
            category,
            description: description.into(),
        });
        self
    }

    fn value(&self) -> XmpValue {
        let property = |p: &XmpPropertyDescription| {
            XmpValue::Structure(vec![
                known(PROPERTY, "name", p.name.as_str()),
                known(PROPERTY, "valueType", p.value_type.as_str()),
                known(PROPERTY, "category", p.category.name()),
                known(PROPERTY, "description", p.description.as_str()),
            ])
        };
        let field = |(name, value_type, description): &(String, String, String)| {
            XmpValue::Structure(vec![
                known(FIELD, "name", name.as_str()),
                known(FIELD, "valueType", value_type.as_str()),
                known(FIELD, "description", description.as_str()),
            ])
        };
        let kind = |t: &XmpTypeDescription| {
            XmpValue::Structure(vec![
                known(TYPE, "type", t.name.as_str()),
                known(TYPE, "namespaceURI", t.namespace.as_str()),
                known(TYPE, "prefix", t.prefix.as_str()),
                known(TYPE, "description", t.description.as_str()),
                known(TYPE, "field", XmpValue::Sequence(t.fields.iter().map(|f| XmpItem::from(field(f))).collect())),
            ])
        };
        let mut fields = vec![
            known(SCHEMA, "schema", self.name.as_str()),
            known(SCHEMA, "namespaceURI", self.namespace.as_str()),
            known(SCHEMA, "prefix", self.prefix.as_str()),
        ];
        if !self.properties.is_empty() {
            let list = self.properties.iter().map(|p| XmpItem::from(property(p))).collect();
            fields.push(known(SCHEMA, "property", XmpValue::Sequence(list)));
        }
        if !self.types.is_empty() {
            let list = self.types.iter().map(|t| XmpItem::from(kind(t))).collect();
            fields.push(known(SCHEMA, "valueType", XmpValue::Sequence(list)));
        }
        XmpValue::Structure(fields)
    }

    /// The property that describes schemas.
    #[must_use]
    pub fn container(schemas: &[Self]) -> XmpProperty {
        let list = schemas.iter().map(|s| XmpItem::from(s.value())).collect();
        known(EXTENSION, "schemas", XmpValue::Bag(list))
    }

    /// Descriptions of properties that Telchar writes and that PDF/A-3 does
    /// not know: `pdf:Trapped`, declarations, and the identifications of
    /// PDF/UA and PDF/X.
    pub(crate) fn well_known() -> Vec<Self> {
        use XmpCategory::{External, Internal};
        let mut declarations = Self::new("PDF Declarations", namespace::PDFD, "pdfd").with(
            "declarations",
            "bag declaration",
            External,
            "Statements that the document conforms to a specification",
        );
        declarations.types.push(XmpTypeDescription {
            name: "declaration".into(),
            namespace: namespace::PDFD.into(),
            prefix: "pdfd".into(),
            description: "A statement of conformance".into(),
            fields: vec![("conformsTo".into(), "URI".into(), "The specification".into())],
        });
        vec![
            Self::new("Adobe PDF", namespace::PDF, "pdf").with(
                "Trapped",
                "Text",
                Internal,
                "Whether the document includes traps",
            ),
            Self::new("PDF/UA identification", "http://www.aiim.org/pdfua/ns/id/", "pdfuaid")
                .with("part", "Integer", Internal, "The part of ISO 14289 that the document follows")
                .with("rev", "Integer", Internal, "The year of the part"),
            Self::new("PDF/X identification", "http://www.npes.org/pdfx/ns/id/", "pdfxid").with(
                "GTS_PDFXVersion",
                "Text",
                Internal,
                "The level of PDF/X that the document follows",
            ),
            declarations,
        ]
    }
}

/// The prefixes that PDF/A prescribes for descriptions.
pub(crate) const PREFIXES: [(&str, &str); 5] = [
    (EXTENSION, "pdfaExtension"),
    (SCHEMA, "pdfaSchema"),
    (PROPERTY, "pdfaProperty"),
    (TYPE, "pdfaType"),
    (FIELD, "pdfaField"),
];

/// A structure: its namespace, and the names and types of its fields.
type Structure = (String, BTreeMap<String, String>);

/// The types of properties and structures that metadata may use.
#[derive(Debug, Clone, Default)]
pub(crate) struct Schemas {
    /// By namespace and name.
    properties: BTreeMap<(String, String), String>,
    structures: BTreeMap<String, Structure>,
}

/// Simple types whose values can be any text.
const TEXTS: [&str; 10] =
    ["text", "propername", "agentname", "rational", "renditionclass", "uri", "url", "xpath", "locale", "gpscoordinate"];

impl Schemas {
    /// The schemas that PDF/A-3 refers to.
    pub(crate) fn predefined() -> Self {
        let mut schemas = Self::default();
        let pairs = |list: &str| -> Vec<(String, String)> {
            let pair = |entry: &str| entry.trim().split_once(' ').map(|(name, kind)| (name.into(), kind.into()));
            list.split(',').filter_map(pair).collect()
        };
        for (uri, list) in PROPERTIES {
            for (name, kind) in pairs(list) {
                schemas.properties.insert((uri.to_owned(), name), kind);
            }
        }
        for (kind, uri, list) in STRUCTURES {
            schemas.structures.insert(kind.to_owned(), (uri.to_owned(), pairs(list).into_iter().collect()));
        }
        schemas
    }

    /// Whether a property has a description.
    pub(crate) fn describes(&self, namespace: &str, name: &str) -> bool {
        self.properties.contains_key(&(namespace.to_owned(), name.to_owned()))
    }

    /// Adds the extension schemas of metadata. Returns what is wrong with
    /// their descriptions.
    pub(crate) fn extend(&mut self, xmp: &Xmp) -> Vec<String> {
        let mut problems = Vec::new();
        let Some(container) = xmp.get(EXTENSION, "schemas") else { return problems };
        let XmpValue::Bag(schemas) = &container.value else {
            return vec!["pdfaExtension:schemas shall be a bag".into()];
        };
        // Types can be used before they are described.
        let mut later = Vec::new();
        for (index, item) in schemas.iter().enumerate() {
            let place = format!("extension schema {}", index + 1);
            let fields = Fields { value: &item.value, uri: SCHEMA, prefix: "pdfaSchema", place };
            let name = "schema namespaceURI prefix property valueType";
            fields.only(name, &mut problems);
            fields.text("schema", &mut problems);
            let uri = fields.text("namespaceURI", &mut problems);
            fields.text("prefix", &mut problems);
            for (position, kind) in fields.list("valueType", &mut problems).iter().enumerate() {
                let place = format!("{}, type {}", fields.place, position + 1);
                let fields = Fields { value: &kind.value, uri: TYPE, prefix: "pdfaType", place };
                fields.only("type namespaceURI prefix description field", &mut problems);
                let name = fields.text("type", &mut problems);
                let uri = fields.text("namespaceURI", &mut problems);
                fields.text("prefix", &mut problems);
                fields.text("description", &mut problems);
                let mut members = BTreeMap::new();
                for (position, field) in fields.list("field", &mut problems).iter().enumerate() {
                    let place = format!("{}, field {}", fields.place, position + 1);
                    let fields = Fields { value: &field.value, uri: FIELD, prefix: "pdfaField", place };
                    fields.only("name valueType description", &mut problems);
                    fields.text("description", &mut problems);
                    let pair = (fields.text("name", &mut problems), fields.text("valueType", &mut problems));
                    if let (Some(name), Some(kind)) = pair {
                        later.push((fields.place.clone(), kind.to_owned()));
                        members.insert(name.to_owned(), kind.to_owned());
                    }
                }
                if let (Some(name), Some(uri)) = (name, uri) {
                    self.structures.insert(simplified(name), (uri.to_owned(), members));
                }
            }
            for (position, property) in fields.list("property", &mut problems).iter().enumerate() {
                let place = format!("{}, property {}", fields.place, position + 1);
                let fields = Fields { value: &property.value, uri: PROPERTY, prefix: "pdfaProperty", place };
                fields.only("name valueType category description", &mut problems);
                fields.text("description", &mut problems);
                let category = fields.text("category", &mut problems);
                if category.is_some_and(|c| c != "internal" && c != "external") {
                    problems.push(format!("{}: the category shall be internal or external", fields.place));
                }
                let pair = (fields.text("name", &mut problems), fields.text("valueType", &mut problems));
                if let (Some(uri), (Some(name), Some(kind))) = (uri, pair) {
                    later.push((fields.place.clone(), kind.to_owned()));
                    self.properties.entry((uri.to_owned(), name.to_owned())).or_insert_with(|| kind.to_owned());
                }
            }
        }
        for (place, kind) in later {
            if !self.is_known_type(&kind) {
                problems.push(format!("{place}: the type {kind:?} is not defined"));
            }
        }
        problems
    }

    fn is_known_type(&self, kind: &str) -> bool {
        let kind = simplified(kind);
        let item = array(&kind).map_or(kind.as_str(), |(_, item)| item);
        TEXTS.contains(&item)
            || ["any", "boolean", "integer", "real", "date", "mimetype", "lang alt"].contains(&item)
            || self.structures.contains_key(item)
    }

    /// What is wrong with the properties: those that are not described, and
    /// values of another type.
    pub(crate) fn check(&self, xmp: &Xmp) -> Vec<String> {
        let mut problems = Vec::new();
        for property in &xmp.properties {
            let (uri, name) = (property.namespace(), property.name());
            if uri == EXTENSION && name == "schemas" {
                continue;
            }
            match self.properties.get(&(uri.to_owned(), name.to_owned())) {
                None => problems.push(format!("the property {name} of the namespace {uri} is not described")),
                Some(kind) if !self.fits(&property.value, kind, 8) => {
                    problems.push(format!("the property {name} of the namespace {uri} shall have the type {kind:?}"));
                }
                Some(_) => {}
            }
        }
        problems
    }

    fn fits(&self, value: &XmpValue, kind: &str, depth: usize) -> bool {
        let kind = simplified(kind);
        if kind == "any" || depth == 0 {
            return true;
        }
        if kind == "lang alt" {
            return matches!(value, XmpValue::Alternatives(items) if items.iter().all(|i| i.language().is_some()));
        }
        if let Some((list, item)) = array(&kind) {
            let items = match (list, value) {
                ("bag", XmpValue::Bag(items)) | ("seq", XmpValue::Sequence(items)) => items,
                ("alt", XmpValue::Alternatives(items)) => items,
                _ => return false,
            };
            return items.iter().all(|i| self.fits(&i.value, item, depth - 1));
        }
        if let Some((uri, fields)) = self.structures.get(&kind) {
            let XmpValue::Structure(members) = value else { return false };
            let fit = |m: &XmpProperty| {
                m.namespace() == uri && fields.get(m.name()).is_some_and(|kind| self.fits(&m.value, kind, depth - 1))
            };
            return members.iter().all(fit);
        }
        let Some(text) = value.as_text() else { return false };
        let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
        let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
        match kind.as_str() {
            "boolean" => text == "True" || text == "False",
            "integer" => !unsigned.is_empty() && digits(unsigned),
            "real" => {
                let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
                digits(whole) && digits(fraction) && !(whole.is_empty() && fraction.is_empty())
            }
            "date" => PdfDate::parse_iso8601(text).is_ok(),
            "mimetype" => {
                let part =
                    |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-+.".contains(&b));
                text.split_once('/').is_some_and(|(a, b)| part(a) && part(b))
            }
            _ => TEXTS.contains(&kind.as_str()),
        }
    }
}

/// The name of a type in lower case and without statements about the choice
/// of values, such as in `open Choice of Text`.
fn simplified(kind: &str) -> String {
    let kind = kind.trim().to_lowercase();
    let mut words: Vec<&str> = kind.split_whitespace().collect();
    while let Some(at) = words.iter().position(|w| *w == "choice") {
        let end = if words.get(at + 1) == Some(&"of") { at + 2 } else { at + 1 };
        let start = if at > 0 && ["open", "closed"].contains(&words[at - 1]) { at - 1 } else { at };
        words.drain(start..end);
    }
    // A choice is one of texts unless it says more.
    if words.is_empty() || (words.len() == 1 && ["bag", "seq", "alt"].contains(&words[0])) {
        words.push("text");
    }
    words.join(" ")
}

fn array(kind: &str) -> Option<(&str, &str)> {
    kind.split_once(' ').filter(|(list, _)| ["bag", "seq", "alt"].contains(list))
}

/// The fields of a description.
struct Fields<'x> {
    value: &'x XmpValue,
    uri: &'static str,
    prefix: &'static str,
    place: String,
}

impl<'x> Fields<'x> {
    fn only(&self, names: &str, problems: &mut Vec<String>) {
        let XmpValue::Structure(fields) = self.value else {
            return problems.push(format!("{} shall be a structure", self.place));
        };
        for field in fields {
            if field.namespace() != self.uri || !names.split(' ').any(|n| n == field.name()) {
                problems.push(format!("{} shall not have the field {}", self.place, field.name()));
            }
        }
    }

    fn text(&self, name: &str, problems: &mut Vec<String>) -> Option<&'x str> {
        let text = self.value.field(self.uri, name).and_then(XmpValue::as_text);
        if text.is_none() {
            problems.push(format!("{} shall have {}:{name}", self.place, self.prefix));
        }
        text
    }

    /// An ordered array, which may be missing.
    fn list(&self, name: &str, problems: &mut Vec<String>) -> &'x [XmpItem] {
        match self.value.field(self.uri, name) {
            None => &[],
            Some(XmpValue::Sequence(items)) => items,
            Some(_) => {
                problems.push(format!("{}: {}:{name} shall be an ordered array", self.place, self.prefix));
                &[]
            }
        }
    }
}

/// The properties of the schemas, with their types.
const PROPERTIES: [(&str, &str); 14] = [
    ("http://www.aiim.org/pdfa/ns/id/", "part integer, amd text, conformance text, corr text"),
    (
        "http://purl.org/dc/elements/1.1/",
        "contributor bag propername, coverage text, creator seq propername, date seq date, description lang alt, \
         format mimetype, identifier text, language bag locale, publisher bag propername, relation bag text, \
         rights lang alt, source text, subject bag text, title lang alt, type bag text",
    ),
    (
        "http://ns.adobe.com/xap/1.0/",
        "Advisory bag text, BaseURL url, CreateDate date, CreatorTool agentname, Identifier bag text, \
         MetadataDate date, ModifyDate date, Nickname text, Thumbnails alt thumbnail, Label text, Rating real",
    ),
    (
        "http://ns.adobe.com/xap/1.0/rights/",
        "Certificate url, Marked boolean, Owner bag propername, UsageTerms lang alt, WebStatement url",
    ),
    (
        "http://ns.adobe.com/xap/1.0/mm/",
        "DerivedFrom resourceref, DocumentID uri, History seq resourceevent, InstanceID uri, ManagedFrom \
         resourceref, Manager agentname, ManageTo uri, ManageUI uri, ManagerVariant text, RenditionClass \
         renditionclass, RenditionParams text, VersionID text, Versions seq version, LastURL url, RenditionOf \
         resourceref, SaveID integer",
    ),
    ("http://ns.adobe.com/xap/1.0/bj/", "JobRef bag job"),
    (
        "http://ns.adobe.com/xap/1.0/t/pg/",
        "MaxPageSize dimensions, NPages integer, Fonts bag font, Colorants seq colorant, PlateNames seq text",
    ),
    ("http://ns.adobe.com/pdf/1.3/", "Keywords text, PDFVersion text, Producer agentname"),
    (
        "http://ns.adobe.com/photoshop/1.0/",
        "AuthorsPosition text, CaptionWriter propername, Category text, City text, Country text, Credit text, \
         DateCreated date, Headline text, Instructions text, Source text, State text, TransmissionReference text, \
         Urgency integer, SupplementalCategories bag text",
    ),
    (
        "http://ns.adobe.com/tiff/1.0/",
        "ImageWidth integer, ImageLength integer, BitsPerSample seq integer, SamplesPerPixel integer, XResolution \
         rational, YResolution rational, TransferFunction seq integer, WhitePoint seq rational, \
         PrimaryChromaticities seq rational, YCbCrCoefficients seq rational, ReferenceBlackWhite seq rational, \
         DateTime date, ImageDescription lang alt, Make propername, Model propername, Software agentname, Artist \
         propername, Copyright lang alt, Compression integer, PhotometricInterpretation integer, Orientation \
         integer, PlanarConfiguration integer, YCbCrPositioning integer, ResolutionUnit integer, YCbCrSubSampling \
         seq integer",
    ),
    (
        "http://ns.adobe.com/exif/1.0/",
        "CompressedBitsPerPixel rational, PixelXDimension integer, PixelYDimension integer, UserComment lang alt, \
         RelatedSoundFile text, DateTimeOriginal date, DateTimeDigitized date, ExposureTime rational, FNumber \
         rational, SpectralSensitivity text, ISOSpeedRatings seq integer, OECF oecf/sfr, ShutterSpeedValue \
         rational, ApertureValue rational, BrightnessValue rational, ExposureBiasValue rational, MaxApertureValue \
         rational, SubjectDistance rational, Flash flash, FocalLength rational, SubjectArea seq integer, \
         FlashEnergy rational, SpatialFrequencyResponse oecf/sfr, FocalPlaneXResolution rational, \
         FocalPlaneYResolution rational, SubjectLocation seq integer, ExposureIndex rational, CFAPattern \
         cfapattern, DigitalZoomRatio rational, FocalLengthIn35mmFilm integer, DeviceSettingDescription \
         devicesettings, ImageUniqueID text, GPSVersionID text, GPSLatitude gpscoordinate, GPSLongitude \
         gpscoordinate, GPSAltitude rational, GPSTimeStamp date, GPSSatellites text, GPSDOP rational, GPSSpeed \
         rational, GPSTrack rational, GPSImgDirection rational, GPSMapDatum text, GPSDestLatitude gpscoordinate, \
         GPSDestLongitude gpscoordinate, GPSDestBearing rational, GPSDestDistance rational, GPSProcessingMethod \
         text, GPSAreaInformation text, ExposureProgram integer, MeteringMode integer, FocalPlaneResolutionUnit \
         integer, SensingMethod integer, FileSource integer, SceneType integer, CustomRendered integer, \
         ExposureMode integer, WhiteBalance integer, SceneCaptureType integer, GainControl integer, Contrast \
         integer, Saturation integer, Sharpness integer, SubjectDistanceRange integer, GPSAltitudeRef integer, \
         GPSStatus text, GPSSpeedRef text, GPSTrackRef text, GPSImgDirectionRef text, GPSDestBearingRef text, \
         GPSDestDistanceRef text, GPSDifferential integer, ExifVersion text, FlashpixVersion text, GPSMeasureMode \
         text, ColorSpace integer, LightSource integer, ComponentsConfiguration seq integer",
    ),
    (
        "http://ns.adobe.com/xmp/1.0/DynamicMedia/",
        "projectRef projectlink, videoFrameRate text, videoFrameSize dimensions, videoPixelAspectRatio rational, \
         videoAlphaUnityIsTransparent boolean, videoAlphaPremultipleColor colorant, videoCompressor text, \
         audioSampleRate integer, audioCompressor text, speakerPlacement text, fileDataRate rational, tapeName \
         text, altTapeName text, startTimecode timecode, altTimecode timecode, duration time, scene text, \
         shotName text, shotDate date, shotLocation text, logComment text, markers seq marker, contributedMedia \
         bag media, absPeakAudioFilePath uri, relativePeakAudioFilePath uri, videoModDate date, audioModDate \
         date, metadataModDate date, artist text, album text, trackNumber integer, genre text, copyright text, \
         releaseDate date, composer text, engineer text, tempo real, instrument text, introTime time, outCue \
         time, relativeTimestamp time, loop boolean, numberOfBeats real, timeScaleParams timescalestretch, \
         resampleParams resamplestretch, beatSpliceParams beatsplicestretch, videoPixelDepth text, \
         videoColorSpace text, videoAlphaMode text, videoFieldOrder text, pullDown text, audioSampleType text, \
         audioChannelType text, key text, stretchMode text, timeSignature text, scaleType text",
    ),
    (
        "http://ns.adobe.com/camera-raw-settings/1.0/",
        "AutoBrightness boolean, AutoContrast boolean, AutoExposure boolean, AutoShadows boolean, BlueHue \
         integer, BlueSaturation integer, Brightness integer, CameraProfile text, ChromaticAberrationB integer, \
         ChromaticAberrationR integer, ColorNoiseReduction integer, Contrast integer, CropTop real, CropLeft \
         real, CropBottom real, CropRight real, CropAngle real, CropWidth real, CropHeight real, CropUnits \
         integer, Exposure real, GreenHue integer, GreenSaturation integer, HasCrop boolean, HasSettings boolean, \
         LuminanceSmoothing integer, RawFileName text, RedHue integer, RedSaturation integer, Saturation integer, \
         Shadows integer, ShadowTint integer, Sharpness integer, Temperature integer, Tint integer, ToneCurveName \
         text, Version text, VignetteAmount integer, VignetteMidpoint integer, WhiteBalance text, ToneCurve seq \
         text",
    ),
    ("http://ns.adobe.com/exif/1.0/aux/", "Lens text, SerialNumber text"),
];

/// The structures that are types of values: name, namespace, and fields.
const STRUCTURES: [(&str, &str, &str); 20] = [
    (
        "colorant",
        "http://ns.adobe.com/xap/1.0/g/",
        "swatchName text, mode text, type text, cyan real, magenta real, yellow real, black real, red integer, \
         green integer, blue integer, L real, A integer, B integer",
    ),
    ("thumbnail", "http://ns.adobe.com/xap/1.0/g/img/", "height integer, width integer, image text, format text"),
    (
        "marker",
        "http://ns.adobe.com/xmp/1.0/DynamicMedia/",
        "startTime any, duration any, comment text, name text, location uri, target text, type text",
    ),
    ("projectlink", "http://ns.adobe.com/xmp/1.0/DynamicMedia/", "path uri, type text"),
    ("resamplestretch", "http://ns.adobe.com/xmp/1.0/DynamicMedia/", "quality text"),
    ("timecode", "http://ns.adobe.com/xmp/1.0/DynamicMedia/", "timeValue text, timeFormat text"),
    (
        "timescalestretch",
        "http://ns.adobe.com/xmp/1.0/DynamicMedia/",
        "frameSize real, frameOverlappingPercentage real, quality text",
    ),
    (
        "flash",
        "http://ns.adobe.com/exif/1.0/",
        "Fired boolean, Function boolean, RedEyeMode boolean, Return text, Mode text",
    ),
    ("dimensions", "http://ns.adobe.com/xap/1.0/sType/Dimensions#", "w real, h real, unit text"),
    (
        "font",
        "http://ns.adobe.com/xap/1.0/sType/Font#",
        "fontName text, fontFamily text, fontFace text, fontType text, versionString text, composite boolean, \
         fontFileName text, childFontFiles seq text",
    ),
    (
        "resourceevent",
        "http://ns.adobe.com/xap/1.0/sType/ResourceEvent#",
        "action text, instanceID uri, parameters text, softwareAgent agentname, when date",
    ),
    (
        "resourceref",
        "http://ns.adobe.com/xap/1.0/sType/ResourceRef#",
        "instanceID uri, documentID uri, versionID text, renditionClass renditionclass, renditionParams text, \
         manager agentname, managerVariant text, manageTo uri, manageUI uri",
    ),
    (
        "version",
        "http://ns.adobe.com/xap/1.0/sType/Version#",
        "comments text, event resourceevent, modifyDate date, modifier propername, version text",
    ),
    ("job", "http://ns.adobe.com/xap/1.0/sType/Job#", "name text, id text, url url"),
    (
        "beatsplicestretch",
        "http://ns.adobe.com/xmp/1.0/DynamicMedia/",
        "useFileBeatsMarker boolean, riseInDecibel real, riseInTimeDuration time",
    ),
    (
        "media",
        "http://ns.adobe.com/xmp/1.0/DynamicMedia/",
        "path uri, track text, startTime time, duration time, managed boolean, webStatement uri",
    ),
    ("time", "http://ns.adobe.com/xmp/1.0/DynamicMedia/", "value integer, scale rational"),
    ("oecf/sfr", "http://ns.adobe.com/exif/1.0/", "Columns integer, Rows integer, Names seq text, Values seq rational"),
    ("cfapattern", "http://ns.adobe.com/exif/1.0/", "Columns integer, Rows integer, Values seq integer"),
    ("devicesettings", "http://ns.adobe.com/exif/1.0/", "Columns integer, Rows integer, Settings seq text"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn value(kind: &str, value: impl Into<XmpValue>) -> bool {
        Schemas::predefined().fits(&value.into(), kind, 8)
    }

    #[test]
    fn simple_types() {
        for (kind, good, bad) in [
            ("Boolean", "True", "true"),
            ("Integer", "-12", "1.5"),
            ("Integer", "+0", ""),
            ("Real", "1.", "."),
            ("Real", ".5", "1e3"),
            ("Date", "2026-12-17", "17.12.2026"),
            ("Date", "2026-12-17T10:00:00+01:00", "yesterday"),
            ("MIMEType", "application/pdf", "pdf"),
            ("closed Choice of Integer", "3", "three"),
        ] {
            assert!(value(kind, good), "{kind} {good}");
            assert!(!value(kind, bad), "{kind} {bad}");
        }
        assert!(value("open Choice", "any text") && value("Text", "") && value("URI", "a b"));
        assert!(!value("Text", XmpValue::bag(["a"])) && !value("Unknown", "a"));
    }

    #[test]
    fn arrays_and_structures() {
        assert!(value("bag Text", XmpValue::bag(["a", "b"])));
        assert!(!value("bag Text", XmpValue::sequence(["a"])) && !value("seq Integer", XmpValue::sequence(["1", "x"])));
        assert!(value("Lang Alt", XmpValue::localized([("x-default", "a")])));
        assert!(!value("Lang Alt", XmpValue::Alternatives(vec!["a".into()])) && !value("Lang Alt", "a"));
        assert!(value("bag closed Choice of Text", XmpValue::bag(["a"])));
        let reference = "http://ns.adobe.com/xap/1.0/sType/ResourceRef#";
        let structure = |name: &str| XmpValue::Structure(vec![known(reference, name, "uuid:1")]);
        assert!(value("ResourceRef", structure("documentID")) && !value("ResourceRef", structure("other")));
        assert!(!value("ResourceRef", "uuid:1"));
    }

    #[test]
    fn own_schemas() {
        let uri = "https://example.com/ns/";
        let mut schema = XmpSchema::new("Orders", uri, "ex").with("Number", "Integer", XmpCategory::External, "Order");
        schema = schema.with("Lines", "seq Line", XmpCategory::Internal, "What was ordered");
        schema.types.push(XmpTypeDescription {
            name: "Line".into(),
            namespace: uri.into(),
            prefix: "ex".into(),
            description: "One line".into(),
            fields: vec![("Amount".into(), "Real".into(), "How much".into())],
        });
        let line = |amount: &str| XmpItem::from(XmpValue::Structure(vec![known(uri, "Amount", amount)]));
        let xmp = |number: &str, amount: &str| {
            Xmp::new()
                .with(XmpSchema::container(std::slice::from_ref(&schema)))
                .with(known(uri, "Number", number))
                .with(known(uri, "Lines", XmpValue::Sequence(vec![line(amount)])))
        };
        let check = |xmp: &Xmp| {
            // What is written can be read.
            let xmp = Xmp::parse(&xmp.to_xml()).unwrap();
            let mut schemas = Schemas::predefined();
            let mut problems = schemas.extend(&xmp);
            problems.extend(schemas.check(&xmp));
            problems
        };
        assert_eq!(check(&xmp("12", "1.5")), Vec::<String>::new());
        assert_eq!(check(&xmp("twelve", "1.5")).len(), 1);
        assert_eq!(check(&xmp("12", "much")).len(), 1);
        let mut without = xmp("12", "1.5");
        without.properties.remove(0);
        assert_eq!(check(&without).len(), 2);
        schema.types.clear();
        let container = Xmp::new().with(XmpSchema::container(&[schema]));
        assert!(check(&container)[0].contains("\"seq Line\" is not defined"));
    }

    #[test]
    fn damaged_descriptions() {
        let problems = |value: XmpValue| {
            let xmp = Xmp::new().with(known(EXTENSION, "schemas", value));
            Schemas::predefined().extend(&xmp)
        };
        assert_eq!(problems("text".into()).len(), 1);
        assert!(problems(XmpValue::bag(["text"])).len() > 1);
        let fields = |category: &str| {
            let property = XmpValue::Structure(vec![
                known(PROPERTY, "name", "a"),
                known(PROPERTY, "valueType", "Text"),
                known(PROPERTY, "category", category),
                known(PROPERTY, "description", "b"),
            ]);
            vec![
                known(SCHEMA, "schema", "a"),
                known(SCHEMA, "namespaceURI", "urn:a"),
                known(SCHEMA, "prefix", "a"),
                known(SCHEMA, "property", XmpValue::Sequence(vec![property.into()])),
            ]
        };
        let bag = |fields: Vec<XmpProperty>| XmpValue::Bag(vec![XmpValue::Structure(fields).into()]);
        assert_eq!(problems(bag(fields("internal"))), Vec::<String>::new());
        assert_eq!(problems(bag(fields("none"))).len(), 1);
        let mut other = fields("internal");
        other.push(known(SCHEMA, "note", "a"));
        assert_eq!(problems(bag(other)).len(), 1);
        for missing in 0..3 {
            let mut fields = fields("external");
            fields.remove(missing);
            assert_eq!(problems(bag(fields)).len(), 1, "{missing}");
        }
    }
}
