//! Output intents (ISO 32000-2 14.11.5).

use crate::builder::DocumentBuilder;
use crate::icc::{IccClass, IccColorSpace, IccProfile};
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, ObjectId, Result, encode_text_string};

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
}

impl OutputIntent {
    /// A PDF/A output intent for sRGB with an embedded generated profile.
    pub fn srgb() -> Result<Self> {
        Ok(Self {
            subtype: OutputIntentSubtype::PdfA,
            identifier: "sRGB IEC61966-2.1".into(),
            condition: None,
            registry: None,
            info: Some("sRGB IEC61966-2.1".into()),
            profile: Some(IccProfile::srgb()?),
        })
    }

    /// Writes the output intent dictionary (Table 401). Without a profile the
    /// identifier has to name a registered production condition.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder) -> Result<ObjectId> {
        let bad = |m: &str| Err(Error::new(ErrorKind::InvalidDocument, m));
        if self.identifier.is_empty() {
            return bad("OutputConditionIdentifier is required (Table 401)");
        }
        if self.identifier == "Custom" && (self.info.is_none() || self.profile.is_none()) {
            return bad("a custom output condition needs Info and DestOutputProfile (Table 401)");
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
            // The output transformation uses the "from CIE" direction.
            if !p.converts_from_cie()
                || !matches!(p.class(), IccClass::Output | IccClass::Display)
                || p.color_space() == IccColorSpace::Lab
            {
                return bad("DestOutputProfile shall be an output or display profile converting from CIE (14.11.5)");
            }
            d.set("DestOutputProfile", doc.icc_stream(p));
        }
        Ok(doc.add_object(d))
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
            subtype: OutputIntentSubtype::PdfX,
            identifier: "FOGRA39".into(),
            registry: Some("http://www.color.org".into()),
            profile: None,
            info: None,
            condition: None,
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
