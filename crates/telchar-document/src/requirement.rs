//! Document requirements (ISO 32000-2 12.11): what a program has to support
//! so that the document works as its author intended.
//!
//! ```
//! use telchar_document::{Document, DocumentBuilder, PageBuilder, Rect, Requirement, RequirementKind};
//!
//! let mut doc = DocumentBuilder::new();
//! doc.add_page(PageBuilder::new(Rect::a5()))?;
//! doc.add_requirement(Requirement::new(RequirementKind::Transitions).with_penalty(20))?;
//! let bytes = doc.finish()?;
//!
//! let requirements = Document::open(&bytes)?.requirements()?;
//! assert_eq!((requirements[0].kind.as_str(), requirements[0].penalty), ("Transitions", 20));
//! # Ok::<(), telchar_syntax::Error>(())
//! ```

use crate::builder::DocumentBuilder;
use crate::reader::Document;
use crate::signature::SignatureFormat;
use crate::structure::err;
use crate::tags::Push;
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::{DeveloperExtension, Encryption, Version};
use telchar_syntax::{Dictionary, Name, Object, Result, decode_text_string, encode_text_string, read_text_string};

/// A feature that a document needs (Table 275).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::upper_case_acronyms)]
#[non_exhaustive]
pub enum RequirementKind {
    /// Showing the list of layers, and actions that switch them.
    Layers,
    /// Switching layers automatically, for example when printing.
    AutomaticLayers,
    /// Filling in forms.
    Forms,
    /// Links, the outline, and actions that go to a place or a URI.
    Navigation,
    /// Creating, changing and deleting markup annotations.
    Markup,
    /// Creating, changing and deleting comments on 3D objects.
    Markup3D,
    /// Screen annotations.
    Multimedia,
    /// 3D data in the format U3D.
    U3D,
    /// 3D data in the format PRC.
    PRC,
    /// Actions except those that other features cover.
    Actions,
    /// Running ECMAScript programs.
    Scripts,
    /// Listing and extracting attached files.
    Attachments,
    /// Adding, changing and deleting attached files.
    AttachmentEditing,
    /// Showing a collection of files.
    Collection,
    /// Changing a collection of files.
    CollectionEditing,
    /// Validating digital signatures.
    SignatureValidation,
    /// Signing.
    Signing,
    /// Detecting changes that a certified document does not permit.
    ModificationDetection,
    /// Rich media annotations.
    RichMedia,
    /// Geospatial information of pages.
    Geospatial2D,
    /// Geospatial information of 3D annotations.
    Geospatial3D,
    /// Showing the document parts and navigating with them.
    DocumentParts,
    /// Simulating separations ("overprint preview").
    SeparationSimulation,
    /// Transitions and presentations.
    Transitions,
    /// A method of encryption; see [`Requirement::encryption`].
    Encryption,
}

/// The names of Table 275 in the order of [`RequirementKind`].
const NAMES: [&str; 25] = [
    "OCInteract",
    "OCAutoStates",
    "AcroFormInteract",
    "Navigation",
    "Markup",
    "3DMarkup",
    "Multimedia",
    "U3D",
    "PRC",
    "Action",
    "EnableJavaScripts",
    "Attachment",
    "AttachmentEditing",
    "Collection",
    "CollectionEditing",
    "DigSigValidation",
    "DigSig",
    "DigSigMDP",
    "RichMedia",
    "Geospatial2D",
    "Geospatial3D",
    "DPartInteract",
    "SeparationSimulation",
    "Transitions",
    "Encryption",
];

/// A requirement of a document (Table 273).
#[derive(Debug, Clone, PartialEq)]
pub struct Requirement {
    /// `S`.
    name: String,
    version: Option<String>,
    extension: Option<DeveloperExtension>,
    penalty: u8,
    scripts: Vec<String>,
    no_op: bool,
    /// Other entries, and those of an existing requirement.
    entries: Dictionary,
    /// Whether the requirement comes from an existing document.
    pub(crate) existing: bool,
}

impl Requirement {
    /// A requirement without which the document does not work as intended
    /// (penalty 100).
    #[must_use]
    pub fn new(kind: RequirementKind) -> Self {
        Self::named(NAMES[kind as usize].into())
    }

    fn named(name: String) -> Self {
        Self {
            name,
            version: None,
            extension: None,
            penalty: 100,
            scripts: Vec::new(),
            no_op: false,
            entries: Dictionary::new(),
            existing: false,
        }
    }

    /// A feature of a vendor. The name begins with the prefix of the
    /// developer, four characters, and `_` or `:` (Annex E).
    #[must_use]
    pub fn vendor(name: impl Into<String>) -> Self {
        Self::named(name.into())
    }

    /// Support for the method with which `encryption` encrypts. Passwords
    /// and recipients are not stored.
    #[must_use]
    pub fn encryption(encryption: &Encryption) -> Self {
        let mut requirement = Self::new(RequirementKind::Encryption);
        requirement.entries.set("Encrypt", encryption.parameters());
        requirement
    }

    /// A requirement of an existing document. The references in `dict` are
    /// those of the document that is written.
    pub(crate) fn existing(info: RequirementInfo, dict: Dictionary) -> Self {
        Self { penalty: info.penalty, entries: dict, existing: true, ..Self::named(info.kind) }
    }

    /// The type of the requirement (`S`).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    fn is(&self, kind: RequirementKind) -> bool {
        self.name == NAMES[kind as usize]
    }

    /// Whether an unencrypted wrapper document should not have this
    /// requirement (Table 275).
    pub(crate) fn is_unfit_for_wrapper(&self) -> bool {
        self.is(RequirementKind::Collection) || self.is(RequirementKind::Encryption)
    }

    /// Sets how much is lost without the feature, from 0 (it is optional) to
    /// 100. Programs add up the values of what they do not support, and
    /// should not show a document with a sum above 100 (12.11.3).
    #[must_use]
    pub fn with_penalty(mut self, penalty: u8) -> Self {
        self.penalty = penalty;
        self
    }

    /// Sets the lowest version that is needed: of PDF, such as `2.0`, and for
    /// 3D data of the format, with three numbers.
    #[must_use]
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }

    /// Requires support for a vendor's extension of PDF instead of a version
    /// (12.11.4).
    #[must_use]
    pub fn with_extension(mut self, extension: DeveloperExtension) -> Self {
        self.extension = Some(extension);
        self
    }

    /// Names the format of the signatures that are to be validated or
    /// created (`DigSig`, Table 274). Only for the three requirements about
    /// signatures.
    #[must_use]
    pub fn with_signature_format(mut self, format: SignatureFormat) -> Self {
        let signature = Dictionary::new()
            .with("Type", Object::name("Sig"))
            .with("Filter", Object::name("Adobe.PPKLite"))
            .with("SubFilter", Object::name(format.name()));
        self.entries.set("DigSig", signature);
        self
    }

    /// Lets older programs ignore the requirement if they do not know it
    /// (the handler `NoOp`, Table 276).
    #[must_use]
    pub fn ignored_if_unknown(mut self) -> Self {
        self.no_op = true;
        self
    }

    /// Names a script of the document (see [`DocumentBuilder::add_script`])
    /// that checks the same requirement. Programs that check it themselves
    /// do not run the script (12.11.5).
    #[must_use]
    pub fn replaces_script(mut self, name: impl Into<String>) -> Self {
        self.scripts.push(name.into());
        self
    }
}

/// Whether the version has the form that a requirement needs (12.11.4).
fn is_version(text: &str, kind: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    let length = match kind {
        "U3D" | "PRC" => parts.len() == 3,
        _ if NAMES.contains(&kind) => parts.len() == 2,
        // That depends on the technique.
        _ => parts.len() >= 2,
    };
    length && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

impl DocumentBuilder {
    /// Adds a requirement (12.11). It only concerns programs that support
    /// document requirements, which is not common.
    pub fn add_requirement(&mut self, requirement: Requirement) -> Result<&mut Self> {
        let name = requirement.name.as_str();
        if self.version() < Version::PDF_2_0
            && (self.version() < Version::PDF_1_7
                || !requirement.is(RequirementKind::Scripts)
                || requirement.penalty != 100
                || requirement.version.is_some()
                || requirement.extension.is_some()
                || requirement.no_op)
            && !requirement.existing
        {
            return Err(err("this requirement needs PDF 2.0 (12.11)"));
        }
        if !NAMES.contains(&name) && !requirement.existing {
            let separator = name.as_bytes().get(4).is_some_and(|b| b"_:".contains(b));
            if !separator || name.len() < 6 || !name.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(err(format!("{name:?} has no prefix of a developer (Annex E)")));
            }
        }
        if requirement.penalty > 100 {
            return Err(err("the penalty of a requirement shall be 0 to 100 (Table 273)"));
        }
        if let Some(version) = &requirement.version
            && !is_version(version, name)
        {
            return Err(err(format!("{version:?} is not a version for the requirement {name} (12.11.4)")));
        }
        if requirement.extension.is_some() && (requirement.version.is_some() || matches!(name, "U3D" | "PRC")) {
            return Err(err("an extension takes the place of a version of PDF (12.11.4)"));
        }
        let signatures = [RequirementKind::SignatureValidation, RequirementKind::Signing];
        let signatures = signatures.into_iter().chain([RequirementKind::ModificationDetection]);
        if requirement.entries.contains_key("DigSig") && !signatures.into_iter().any(|kind| requirement.is(kind)) {
            return Err(err(format!("the requirement {name} is not about signatures (Table 274)")));
        }
        if requirement.is(RequirementKind::Encryption) && !requirement.entries.contains_key("Encrypt") {
            return Err(err("the requirement needs the method of encryption, see Requirement::encryption (Table 274)"));
        }
        self.requirements.push(requirement);
        Ok(self)
    }

    /// `has_script` tells whether the document has a script with the name.
    pub(crate) fn write_requirements(
        &mut self,
        catalog: &mut Dictionary,
        has_script: &dyn Fn(&[u8]) -> bool,
    ) -> Result<()> {
        if self.requirements.is_empty() {
            return Ok(());
        }
        let mut out = Vec::new();
        for requirement in &self.requirements {
            let mut d = Dictionary::new()
                .with("Type", Object::name("Requirement"))
                .with("S", Name::new(requirement.name.clone().into_bytes())?);
            for (key, value) in requirement.entries.iter() {
                d.insert(key.clone(), value.clone());
            }
            if let Some(version) = &requirement.version {
                d.set("V", Name::new(version.clone().into_bytes())?);
            }
            if let Some(extension) = &requirement.extension {
                let mut declared = Dictionary::new();
                extension.declare(&mut declared, self.version())?;
                let mut extensions = declared.get_dictionary("Extensions").cloned().unwrap_or_default();
                // Exactly one entry (12.11.4).
                extensions.remove(b"Type");
                d.set("V", extensions);
            }
            let mut handlers = match d.remove(b"RH") {
                None => Vec::new(),
                Some(Object::Array(handlers)) => handlers,
                Some(handler) => vec![handler],
            };
            let handler = |kind: &'static str| {
                Dictionary::new().with("Type", Object::name("ReqHandler")).with("S", Object::name(kind))
            };
            for script in &requirement.scripts {
                let name = encode_text_string(script);
                if !has_script(name.as_bytes()) {
                    return Err(err(format!("a requirement names a script that does not exist: {script:?}")));
                }
                handlers.push(handler("JS").with("Script", name).into());
            }
            if requirement.no_op {
                handlers.push(handler("NoOp").into());
            }
            match handlers.len() {
                0 => {}
                1 => d.set("RH", handlers.remove(0)),
                _ => d.set("RH", Object::Array(handlers)),
            }
            if requirement.penalty == 100 {
                d.remove(b"Penalty");
            } else {
                d.set("Penalty", i64::from(requirement.penalty));
            }
            out.push(d.into());
        }
        catalog.set("Requirements", Object::Array(out));
        Ok(())
    }
}

/// A requirement of an existing document.
#[derive(Debug, Clone, PartialEq)]
pub struct RequirementInfo {
    /// The feature (`S`), a name of Table 275 or of a vendor.
    pub kind: String,
    /// The lowest version.
    pub version: Option<String>,
    /// The vendor's extension of PDF that is needed, instead of a version.
    pub extension: Option<DeveloperExtension>,
    /// How much is lost without the feature, 0 to 100.
    pub penalty: u8,
    /// The scripts that check the same requirement.
    pub scripts: Vec<String>,
    /// The requirement dictionary.
    pub dict: Dictionary,
}

impl Document<'_> {
    /// What the document requires of programs (12.11). A program should not
    /// show the document if the penalties of the features that it does not
    /// support add up to more than 100.
    pub fn requirements(&self) -> Result<Vec<RequirementInfo>> {
        self.read_requirements(&mut |_, _| {})
    }

    fn read_requirements(&self, push: &mut Push<'_>) -> Result<Vec<RequirementInfo>> {
        let file = self.file();
        let list = match self.catalog().get("Requirements").map(|o| file.resolve(o)).transpose()? {
            None | Some(Object::Null) => return Ok(Vec::new()),
            Some(Object::Array(list)) => list,
            Some(_) => return Err(err("Requirements shall be an array (Table 29)")),
        };
        let mut out = Vec::with_capacity(list.len());
        for item in &list {
            let Object::Dictionary(dict) = file.resolve(item)? else {
                return Err(err("Requirements shall contain dictionaries (12.11.1)"));
            };
            let value = |key: &str| dict.get(key).map_or(Ok(Object::Null), |o| file.resolve(o));
            let name = |o: &Object| o.as_name().map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
            let kind = name(&value("S")?).ok_or_else(|| err("a requirement shall have a type S (Table 273)"))?;
            let mut report = |clause, message: &str| push(clause, format!("requirement {kind}: {message}"));
            if dict.contains_key("Type") && !dict.has_type("Requirement") {
                report("12.11.1", "Type shall be Requirement (Table 273)");
            }
            // Names of vendors have a prefix (Annex E).
            if !NAMES.contains(&kind.as_str()) && !kind.contains(['_', ':']) {
                report("12.11.2", "this type does not exist (Table 275)");
            }
            let value_of_version = value("V")?;
            let mut extension = None;
            if let Object::Dictionary(_) = &value_of_version {
                let mut found = DeveloperExtension::read(&value_of_version, &|o| file.resolve(o)).unwrap_or_default();
                extension = found.pop().filter(|_| found.is_empty());
            }
            let version = match value_of_version {
                Object::Null => None,
                Object::Dictionary(_) if extension.is_some() => {
                    if matches!(kind.as_str(), "U3D" | "PRC") {
                        report("12.11.4", "an extension of PDF in V has no meaning for this requirement");
                    }
                    None
                }
                other => {
                    let version = name(&other).filter(|v| is_version(v, &kind));
                    // The versions of other techniques are not known.
                    if version.is_none() && NAMES.contains(&kind.as_str()) {
                        report("12.11.4", "V shall be a version number as a name, or an extension");
                    }
                    version.or_else(|| name(&other))
                }
            };
            let penalty = match value("Penalty")? {
                Object::Null => 100,
                other => match other.as_integer().and_then(|p| u8::try_from(p).ok()).filter(|p| *p <= 100) {
                    Some(penalty) => penalty,
                    None => {
                        report("12.11.1", "Penalty shall be an integer from 0 to 100 (Table 273)");
                        100
                    }
                },
            };
            match value("Encrypt")? {
                Object::Dictionary(d) if d.get_name("Filter").is_none() || d.get_integer("V").is_none() => {
                    report("12.11.1", "Encrypt shall be an encryption dictionary with Filter and V (Table 20)");
                }
                Object::Dictionary(_) => {}
                Object::Null if kind != "Encryption" => {}
                _ => report("12.11.1", "an encryption dictionary Encrypt is required (Table 274)"),
            }
            match value("DigSig")? {
                Object::Null => {}
                Object::Dictionary(d) if d.get_name("Filter").is_some() => {
                    if !kind.starts_with("DigSig") {
                        report("12.11.1", "DigSig is only for requirements about signatures (Table 274)");
                    }
                }
                _ => report("12.11.1", "DigSig shall be a signature dictionary with a Filter (Table 255)"),
            }
            let mut scripts = Vec::new();
            let handlers = match value("RH")? {
                Object::Null => Vec::new(),
                Object::Array(handlers) => handlers,
                other => vec![other],
            };
            for handler in &handlers {
                let Object::Dictionary(handler) = file.resolve(handler)? else {
                    report("12.11.5", "RH shall be a dictionary or an array of dictionaries (Table 273)");
                    continue;
                };
                // Other types shall be ignored.
                if handler.get_name("S").is_none() {
                    report("12.11.5", "a requirement handler shall have a type S (Table 276)");
                }
                if handler.get_name("S").is_some_and(|s| *s == "JS")
                    && let Some(Object::String(script)) = handler.get("Script").map(|o| file.resolve(o)).transpose()?
                {
                    scripts.push(read_text_string(script.as_bytes()));
                }
            }
            out.push(RequirementInfo { kind, version, extension, penalty, scripts, dict });
        }
        Ok(out)
    }

    pub(crate) fn check_requirements(&self, push: &mut Push<'_>) {
        let requirements = match self.read_requirements(push) {
            Ok(requirements) => requirements,
            Err(e) => return push("12.11.1", e.message),
        };
        if requirements.iter().all(|r| r.scripts.is_empty()) {
            return;
        }
        let names = self.resolved_dictionary(self.catalog(), "Names").ok().flatten().unwrap_or_default();
        let tree = names.get("JavaScript").map(|tree| crate::navigation::read_tree(self.file(), tree, false));
        // Damaged trees are reported elsewhere.
        let existing: BTreeSet<String> = tree
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(name, _)| match name {
                Object::String(s) => decode_text_string(s.as_bytes()).ok().map(|t| t.text),
                _ => None,
            })
            .collect();
        let used: BTreeMap<&String, &String> =
            requirements.iter().flat_map(|r| r.scripts.iter().map(move |s| (s, &r.kind))).collect();
        for (script, kind) in used {
            if !existing.contains(script) {
                push("12.11.5", format!("requirement {kind}: the document has no script {script:?} (Table 276)"));
            }
        }
    }
}
