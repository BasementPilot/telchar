//! Output intents (ISO 32000-2 14.11.5).

use crate::builder::DocumentBuilder;
use crate::color::MixingHints;
use crate::icc::{IccClass, IccColorSpace, IccProfile, ProfileFacts};
use crate::navigation::uri_ascii;
use crate::reader::{Document, PageInfo};
use crate::tags::Push;
use crate::xml::{Token, XmlReader};
use std::sync::Arc;
use telchar_file::{Version, md5::md5};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result, encode_text_string,
    read_text_string,
};

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, m)
}

/// The output intent subtype (Table 401).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputIntentSubtype {
    /// `GTS_PDFX`: PDF/X, ISO 15930.
    PdfX,
    /// `GTS_PDFA1`: all parts of PDF/A, ISO 19005.
    PdfA,
    /// `ISO_PDFE1`: PDF/E, ISO 24517.
    PdfE,
    /// A subtype defined by an extension.
    Other(Name),
}

/// The intended output device or production condition of a document.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputIntent {
    /// Subtype (`S`).
    pub subtype: OutputIntentSubtype,
    /// `OutputConditionIdentifier`, for example a name from the ICC
    /// Characterization Data Registry, or `Custom`.
    pub identifier: String,
    /// `OutputCondition`: human-readable description.
    pub condition: Option<String>,
    /// `RegistryName`: where the identifier is defined.
    pub registry: Option<String>,
    /// `Info`: further human-readable information.
    pub info: Option<String>,
    /// `DestOutputProfile`: the profile of the output device.
    pub profile: Option<IccProfile>,
    /// `DestOutputProfileRef`: where to find the profile (PDF 2.0). PDF/A
    /// does not permit it.
    pub profile_reference: Option<ProfileReference>,
    /// `MixingHints`: characteristics of the inks, without dot gain
    /// (PDF 2.0).
    pub mixing_hints: Option<MixingHints>,
    /// `SpectralData`: spot colour characterisation data (PDF 2.0).
    pub spectral_data: Vec<SpectralData>,
}

/// Information about an ICC profile that is not in the file (Table 402).
/// Such a profile can have any number of colourants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileReference {
    /// `CheckSum`: the MD5 hash of the profile file.
    pub checksum: Option<[u8; 16]>,
    /// `ColorantTable`: the names in the colorantTableTag of the profile.
    pub colorants: Vec<Name>,
    /// `ICCVersion`: bytes 8 to 11 of the profile.
    pub version: Option<[u8; 4]>,
    /// `ProfileCS`: the signature of the colour space, such as `CMYK` or
    /// `6CLR`.
    pub color_space: Option<[u8; 4]>,
    /// `ProfileName`: the description in the profile.
    pub name: Option<String>,
    /// `URLs`: where the profile is available.
    pub urls: Vec<String>,
}

impl ProfileReference {
    /// Describes the profile with the bytes `data`, which is available at
    /// `urls`. Profiles of any class and number of colourants are possible.
    pub fn new(data: &[u8], urls: &[&str]) -> Result<Self> {
        let facts = ProfileFacts::read(data)?;
        Ok(Self {
            checksum: Some(md5(data)),
            colorants: facts.colorants,
            version: Some(facts.version),
            color_space: Some(facts.color_space),
            name: facts.description,
            urls: urls.iter().map(|&url| url.to_owned()).collect(),
        })
    }

    /// Whether `data` is the profile that this describes: by its checksum,
    /// or else by the other values. Without any value the answer is no.
    #[must_use]
    pub fn matches(&self, data: &[u8]) -> bool {
        if let Some(checksum) = self.checksum {
            return md5(data) == checksum;
        }
        let Ok(facts) = ProfileFacts::read(data) else { return false };
        let is_empty =
            self.version.is_none() && self.color_space.is_none() && self.name.is_none() && self.colorants.is_empty();
        !is_empty
            && self.version.is_none_or(|v| v == facts.version)
            && self.color_space.is_none_or(|c| c == facts.color_space)
            && self.name.as_ref().is_none_or(|n| facts.description.as_ref() == Some(n))
            && (self.colorants.is_empty() || self.colorants == facts.colorants)
    }

    fn write(&self) -> Result<Dictionary> {
        let mut d = Dictionary::new();
        if let Some(checksum) = self.checksum {
            d.set("CheckSum", PdfString::hex(checksum));
        }
        if !self.colorants.is_empty() {
            d.set("ColorantTable", Object::Array(self.colorants.iter().cloned().map(Object::from).collect()));
        }
        if let Some(version) = self.version {
            d.set("ICCVersion", PdfString::hex(version));
        }
        if let Some(space) = self.color_space {
            d.set("ProfileCS", PdfString::literal(space));
        }
        if let Some(name) = &self.name {
            d.set("ProfileName", encode_text_string(name));
        }
        if !self.urls.is_empty() {
            let mut files = Vec::new();
            for url in &self.urls {
                if !url.contains(':') {
                    return Err(bad(format!("{url:?} is not a URL (Table 402, RFC 3986)")));
                }
                let file = Dictionary::new()
                    .with("Type", Object::name("Filespec"))
                    .with("FS", Object::name("URL"))
                    .with("F", PdfString::literal(uri_ascii(url)));
                files.push(file.into());
            }
            d.set("URLs", Object::Array(files));
        }
        if d.is_empty() {
            return Err(bad("the reference to a profile says nothing about it (Table 402)"));
        }
        Ok(d)
    }
}

/// Measurements of spot colours: CxF/X-4 data (ISO 17972-4), an XML format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpectralData {
    /// The colourant that the data describe.
    pub colorant: Name,
    /// The XML document. It can describe several colourants: the same data
    /// for more than one colourant are written once.
    pub cxf: Arc<[u8]>,
}

impl SpectralData {
    /// Data for one colourant.
    pub fn new(colorant: &str, cxf: impl Into<Arc<[u8]>>) -> Result<Self> {
        let data = Self { colorant: Name::new(colorant)?, cxf: cxf.into() };
        data.validate()?;
        Ok(data)
    }

    /// The data shall contain "exactly one SpotInkCharacterisation element
    /// whose SpotInkName matches" (Table 401). The other rules of ISO 17972-4
    /// are not checked.
    fn validate(&self) -> Result<()> {
        let names = spot_inks(&self.cxf)?;
        match names.iter().filter(|n| n.as_bytes() == self.colorant.as_bytes()).count() {
            1 => Ok(()),
            n => Err(bad(format!("the spectral data describe {:?} {n} times, not once (Table 401)", self.colorant))),
        }
    }
}

/// The values of `SpotInkName` in CxF/X-4 data. ISO 32000-2 does not say
/// whether this is an attribute or an element, so both count.
fn spot_inks(data: &[u8]) -> Result<Vec<String>> {
    let xml = std::str::from_utf8(data).map_err(|_| {
        Error::new(ErrorKind::Unsupported("14.11.5"), "spectral data in another encoding than UTF-8 cannot be checked")
    })?;
    let mut reader = XmlReader::new(xml, "spectral data", "14.11.5");
    let mut names = Vec::new();
    // For each open element: its name, the text in it, and the ink it names.
    let mut open: Vec<(String, String, Option<String>)> = Vec::new();
    while let Some(token) = reader.next()? {
        match token {
            Token::Start(name, attributes) => {
                let ink = attributes.into_iter().find(|(key, _)| key == "SpotInkName").map(|(_, value)| value);
                open.push((name, String::new(), ink));
            }
            Token::Text(text) => {
                if let Some((name, value, _)) = open.last_mut()
                    && name == "SpotInkName"
                {
                    value.push_str(&text);
                }
            }
            Token::End => {
                let Some((name, text, ink)) = open.pop() else { continue };
                if name == "SpotInkName"
                    && let Some((_, _, parent)) = open.last_mut()
                {
                    parent.get_or_insert_with(|| text.trim().to_owned());
                } else if name == "SpotInkCharacterisation" {
                    names.extend(ink);
                }
            }
        }
    }
    if !reader.seen_root() {
        return Err(bad("spectral data shall be an XML document (Table 401)"));
    }
    Ok(names)
}

impl OutputIntent {
    /// An output intent for a registered production condition, such as
    /// `FOGRA39`, without further information.
    #[must_use]
    pub fn new(subtype: OutputIntentSubtype, identifier: &str) -> Self {
        Self {
            subtype,
            identifier: identifier.into(),
            condition: None,
            registry: None,
            info: None,
            profile: None,
            profile_reference: None,
            mixing_hints: None,
            spectral_data: Vec::new(),
        }
    }

    /// A PDF/A output intent for sRGB with an embedded generated profile.
    pub fn srgb() -> Result<Self> {
        Ok(Self {
            info: Some("sRGB IEC61966-2.1".into()),
            profile: Some(IccProfile::srgb()?),
            ..Self::new(OutputIntentSubtype::PdfA, "sRGB IEC61966-2.1")
        })
    }

    /// Checks the rules of Table 401 for the values.
    pub(crate) fn validate(&self) -> Result<()> {
        if self.identifier.is_empty() {
            return Err(bad("OutputConditionIdentifier is required (Table 401)"));
        }
        if self.identifier == "Custom" && (self.info.is_none() || self.profile.is_none()) {
            return Err(bad("a custom output condition needs Info and DestOutputProfile (Table 401)"));
        }
        // The output transformation uses the "from CIE" direction.
        if let Some(p) = &self.profile
            && (!p.converts_from_cie()
                || !matches!(p.class(), IccClass::Output | IccClass::Display)
                || p.color_space() == IccColorSpace::Lab)
        {
            return Err(bad("DestOutputProfile shall be an output or display profile converting from CIE (14.11.5)"));
        }
        if let Some(hints) = &self.mixing_hints {
            hints.validate(&[])?;
            if !hints.dot_gain.is_empty() {
                return Err(bad("MixingHints of an output intent shall not contain DotGain (Table 401)"));
            }
        }
        for (i, data) in self.spectral_data.iter().enumerate() {
            let name = &data.colorant;
            if self.spectral_data[..i].iter().any(|d| d.colorant == *name) {
                return Err(bad(format!("SpectralData has {name:?} twice (Table 401)")));
            }
            let mut solidities = self.mixing_hints.iter().flat_map(|h| &h.solidities);
            if solidities.any(|(other, _)| other == name) {
                return Err(bad(format!("{name:?} shall not be in both Solidities and SpectralData (Table 401)")));
            }
            data.validate()?;
        }
        Ok(())
    }

    /// Writes the output intent dictionary (Table 401). Without a profile the
    /// identifier has to name a registered production condition.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder) -> Result<ObjectId> {
        self.validate()?;
        if doc.version() < Version::PDF_2_0
            && (self.profile_reference.is_some() || self.mixing_hints.is_some() || !self.spectral_data.is_empty())
        {
            return Err(bad("DestOutputProfileRef, MixingHints and SpectralData require PDF 2.0 (Table 401)"));
        }
        let subtype = match &self.subtype {
            OutputIntentSubtype::PdfX => Object::name("GTS_PDFX"),
            OutputIntentSubtype::PdfA => Object::name("GTS_PDFA1"),
            OutputIntentSubtype::PdfE => Object::name("ISO_PDFE1"),
            OutputIntentSubtype::Other(n) => n.clone().into(),
        };
        let mut d = Dictionary::new()
            .with("Type", Object::name("OutputIntent"))
            .with("S", subtype)
            .with("OutputConditionIdentifier", encode_text_string(&self.identifier));
        for (key, value) in
            [("OutputCondition", &self.condition), ("RegistryName", &self.registry), ("Info", &self.info)]
        {
            if let Some(v) = value {
                d.set(key, encode_text_string(v));
            }
        }
        if let Some(p) = &self.profile {
            d.set("DestOutputProfile", doc.icc_stream(p)?);
        }
        if let Some(reference) = &self.profile_reference {
            if self.subtype == OutputIntentSubtype::PdfA {
                return Err(bad("PDF/A does not permit DestOutputProfileRef (ISO 19005-4 6.2.3)"));
            }
            d.set("DestOutputProfileRef", reference.write()?);
        }
        if let Some(hints) = &self.mixing_hints {
            d.set("MixingHints", hints.write(doc)?);
        }
        if !self.spectral_data.is_empty() {
            let mut written: Vec<(&[u8], ObjectId)> = Vec::new();
            let mut entries = Dictionary::new();
            for data in &self.spectral_data {
                let known = written.iter().find(|(cxf, _)| **cxf == *data.cxf).map(|(_, id)| *id);
                let id = known.unwrap_or_else(|| doc.add_stream(Dictionary::new(), &data.cxf));
                written.push((&data.cxf, id));
                entries.insert(data.colorant.clone(), id);
            }
            d.set("SpectralData", entries);
        }
        Ok(doc.add_object(d))
    }
}

impl Document<'_> {
    /// The output intents of the document (14.11.5). Those of a page, if it
    /// has any, replace them for that page: see
    /// [`Document::page_output_intents`].
    pub fn output_intents(&self) -> Result<Vec<OutputIntent>> {
        self.intents_in(self.catalog())
    }

    /// The output intents of a page (PDF 2.0).
    pub fn page_output_intents(&self, page: &PageInfo) -> Result<Vec<OutputIntent>> {
        self.intents_in(&page.dict)
    }

    fn intents_in(&self, owner: &Dictionary) -> Result<Vec<OutputIntent>> {
        self.intent_objects(owner)?.iter().map(|o| self.read_intent(o)).collect()
    }

    fn intent_objects(&self, owner: &Dictionary) -> Result<Vec<Object>> {
        match owner.get("OutputIntents").map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => Ok(Vec::new()),
            Some(Object::Array(items)) => Ok(items),
            Some(_) => Err(bad("OutputIntents shall be an array (14.11.5)")),
        }
    }

    fn intent_text(&self, d: &Dictionary, key: &str) -> Result<Option<String>> {
        match d.get(key).map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => Ok(None),
            Some(Object::String(s)) => Ok(Some(read_text_string(s.as_bytes()))),
            Some(_) => Err(bad(format!("{key} shall be a text string (Tables 401, 402)"))),
        }
    }

    fn read_intent(&self, object: &Object) -> Result<OutputIntent> {
        let Object::Dictionary(d) = self.file().resolve(object)? else {
            return Err(bad("an output intent shall be a dictionary (14.11.5)"));
        };
        let subtype = match d.get("S").map(|o| self.file().resolve(o)).transpose()? {
            Some(Object::Name(n)) => match n.as_bytes() {
                b"GTS_PDFX" => OutputIntentSubtype::PdfX,
                b"GTS_PDFA1" => OutputIntentSubtype::PdfA,
                b"ISO_PDFE1" => OutputIntentSubtype::PdfE,
                _ => OutputIntentSubtype::Other(n),
            },
            _ => return Err(bad("S of an output intent shall be a name (Table 401)")),
        };
        let mut intent = OutputIntent::new(subtype, "");
        intent.identifier = self.intent_text(&d, "OutputConditionIdentifier")?.unwrap_or_default();
        intent.condition = self.intent_text(&d, "OutputCondition")?;
        intent.registry = self.intent_text(&d, "RegistryName")?;
        intent.info = self.intent_text(&d, "Info")?;
        intent.profile = d.get_reference("DestOutputProfile").map(|id| self.icc_profile(id)).transpose()?;
        let reference = self.resolved_dictionary(&d, "DestOutputProfileRef")?;
        intent.profile_reference = reference.map(|r| self.read_profile_reference(&r)).transpose()?;
        let hints = self.resolved_dictionary(&d, "MixingHints")?;
        intent.mixing_hints = hints.map(|h| self.read_mixing_hints(&h)).transpose()?;
        // Colourants can share their data.
        let mut read: Vec<(ObjectId, Arc<[u8]>)> = Vec::new();
        for (colorant, value) in self.resolved_dictionary(&d, "SpectralData")?.unwrap_or_default().iter() {
            let wrong = || bad("SpectralData shall contain streams (Table 401)");
            let id = value.as_reference().ok_or_else(wrong)?;
            let cxf = match read.iter().find(|(other, _)| *other == id) {
                Some((_, known)) => known.clone(),
                None => match self.file().get(id)? {
                    Some(IndirectBody::Stream(stream)) => self.stream_data(&stream)?.into(),
                    _ => return Err(wrong()),
                },
            };
            read.push((id, cxf.clone()));
            intent.spectral_data.push(SpectralData { colorant: colorant.clone(), cxf });
        }
        Ok(intent)
    }

    fn read_profile_reference(&self, d: &Dictionary) -> Result<ProfileReference> {
        let urls = match d.get("URLs").map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => Vec::new(),
            Some(Object::Array(items)) if !items.is_empty() => {
                items.iter().map(|o| self.profile_url(o)).collect::<Result<_>>()?
            }
            Some(_) => return Err(bad("URLs shall be an array with at least one element (Table 402)")),
        };
        let colorants = match d.get("ColorantTable") {
            None => Vec::new(),
            Some(o) => self.read_names(o).ok_or_else(|| bad("ColorantTable shall be an array of names (Table 402)"))?,
        };
        Ok(ProfileReference {
            checksum: self.string_of(d, "CheckSum")?,
            colorants,
            version: self.string_of(d, "ICCVersion")?,
            color_space: self.string_of(d, "ProfileCS")?,
            name: self.intent_text(d, "ProfileName")?,
            urls,
        })
    }

    /// A byte string of `N` bytes.
    fn string_of<const N: usize>(&self, d: &Dictionary, key: &str) -> Result<Option<[u8; N]>> {
        let wrong = || bad(format!("{key} shall be a string of {N} bytes (Table 402)"));
        match d.get(key).map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => Ok(None),
            Some(Object::String(s)) => s.as_bytes().try_into().map(Some).map_err(|_| wrong()),
            Some(_) => Err(wrong()),
        }
    }

    fn profile_url(&self, item: &Object) -> Result<String> {
        let wrong = || bad("URLs shall contain file specification dictionaries for URLs (Table 402)");
        let Object::Dictionary(file) = self.file().resolve(item)? else { return Err(wrong()) };
        if file.get("FS").map(|o| self.file().resolve(o)).transpose()? != Some(Object::name("URL")) {
            return Err(wrong());
        }
        self.intent_text(&file, "F")?.ok_or_else(wrong)
    }

    pub(crate) fn check_output_intents(&self, push: &mut Push<'_>) {
        let mut check = |place: &str, owner: &Dictionary| match self.intent_objects(owner) {
            Err(e) => push("14.11.5", format!("{place}: {}", e.message)),
            Ok(objects) => {
                for (i, object) in objects.iter().enumerate() {
                    if let Err(e) = self.read_intent(object).and_then(|intent| intent.validate())
                        && !matches!(e.kind, ErrorKind::Unsupported(_))
                    {
                        push("14.11.5", format!("output intent {i} of {place}: {}", e.message));
                    }
                }
            }
        };
        check("the document", self.catalog());
        for (i, page) in self.pages().unwrap_or_default().iter().enumerate() {
            check(&format!("page {i}"), &page.dict);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icc::tests::synthetic;

    #[test]
    fn output_intent_rules() {
        let mut doc = DocumentBuilder::new();
        let srgb = OutputIntent::srgb().unwrap();
        assert!(srgb.write(&mut doc).is_ok());
        let registered = OutputIntent {
            registry: Some("http://www.color.org".into()),
            ..OutputIntent::new(OutputIntentSubtype::PdfX, "FOGRA39")
        };
        assert!(registered.write(&mut doc).is_ok());
        let wrong = [
            OutputIntent { identifier: String::new(), ..srgb.clone() },
            OutputIntent { identifier: "Custom".into(), ..registered },
            OutputIntent {
                profile: Some(IccProfile::parse(synthetic(b"scnr", b"RGB ", &[b"A2B0"])).unwrap()),
                ..srgb.clone()
            },
            OutputIntent { profile: Some(IccProfile::parse(synthetic(b"prtr", b"CMYK", &[b"A2B0"])).unwrap()), ..srgb },
        ];
        for w in wrong {
            assert!(w.write(&mut doc).is_err(), "{w:?}");
        }
    }
}
