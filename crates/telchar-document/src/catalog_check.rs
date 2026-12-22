//! Checks of entries that no other module covers: those of the catalog
//! (ISO 32000-2 7.7.2) and of pages (7.7.3.3), developer extensions (7.12),
//! the form of name and number trees (7.9.6, 7.9.7) and languages (14.9.2).

use crate::builder::DocumentBuilder;
use crate::geometry::Rect;
use crate::language::is_language_identifier;
use crate::navigation::walk_tree;
use crate::reader::{Document, PageInfo};
use crate::tags::Push;
use telchar_file::{DeveloperExtension, Version};
use telchar_syntax::{Dictionary, IndirectBody, Object, Result, decode_text_string};

/// Entries that are text strings in all dictionaries that have them as a
/// string. `Lang` and others have checks of their own.
const TEXT_ENTRIES: [&str; 25] = [
    "ActualText",
    "Alt",
    "Author",
    "CA",
    "Contents",
    "Creator",
    "Desc",
    "E",
    "Info",
    "Keywords",
    "NM",
    "OutputCondition",
    "Phoneme",
    "Producer",
    "RC",
    "Reason",
    "Subj",
    "Subject",
    "T",
    "TM",
    "TU",
    "Title",
    "UF",
    "AC",
    "Location",
];

/// The type of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dictionary,
    Array,
    Text,
    Name,
    Boolean,
    Integer,
    Number,
    Rectangle,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Dictionary => "a dictionary",
            Self::Array => "an array",
            Self::Text => "a string",
            Self::Name => "a name",
            Self::Boolean => "a boolean",
            Self::Integer => "an integer",
            Self::Number => "a number",
            Self::Rectangle => "a rectangle",
        }
    }
}

/// Entries of Table 29 whose values no other check examines.
const CATALOG: [(&str, Kind); 9] = [
    ("Dests", Kind::Dictionary),
    ("Outlines", Kind::Dictionary),
    ("URI", Kind::Dictionary),
    ("MarkInfo", Kind::Dictionary),
    ("SpiderInfo", Kind::Dictionary),
    ("Perms", Kind::Dictionary),
    ("Legal", Kind::Dictionary),
    ("NeedsRendering", Kind::Boolean),
    ("DSS", Kind::Dictionary),
];

/// Entries of Table 31 whose values no other check examines.
const PAGE: [(&str, Kind); 8] = [
    ("BoxColorInfo", Kind::Dictionary),
    ("Group", Kind::Dictionary),
    ("B", Kind::Array),
    ("StructParents", Kind::Integer),
    ("ID", Kind::Text),
    ("PZ", Kind::Number),
    ("Tabs", Kind::Name),
    ("TemplateInstantiated", Kind::Name),
];

/// Entries of Table 31 that other checks examine, but only for the pages in
/// the page tree and not for templates.
const TEMPLATE: [(&str, Kind); 11] = [
    ("BleedBox", Kind::Rectangle),
    ("TrimBox", Kind::Rectangle),
    ("ArtBox", Kind::Rectangle),
    ("Trans", Kind::Dictionary),
    ("Dur", Kind::Number),
    ("Annots", Kind::Array),
    ("AA", Kind::Dictionary),
    ("PresSteps", Kind::Dictionary),
    ("UserUnit", Kind::Number),
    ("VP", Kind::Array),
    ("OutputIntents", Kind::Array),
];

impl DocumentBuilder {
    /// Declares an extension of PDF by a developer that the document uses
    /// (7.12). Extensions of ISO technical specifications that Telchar
    /// writes are declared without this.
    pub fn add_extension(&mut self, extension: &DeveloperExtension) -> Result<()> {
        let version = self.version();
        extension.declare(self.catalog_mut(), version)
    }
}

impl Document<'_> {
    /// The extensions of PDF that the document declares (7.12).
    pub fn extensions(&self) -> Result<Vec<DeveloperExtension>> {
        let resolved = self.file().resolve(self.catalog().get("Extensions").unwrap_or(&Object::Null))?;
        DeveloperExtension::read(&resolved, &|o| self.file().resolve(o))
    }

    fn has_kind(&self, value: &Object, kind: Kind) -> bool {
        let Ok(value) = self.file().resolve(value) else { return false };
        match kind {
            // Null is the same as a missing entry (7.3.7).
            _ if value == Object::Null => true,
            Kind::Dictionary => value.as_dictionary().is_some(),
            Kind::Array => value.as_array().is_some(),
            Kind::Text => matches!(value, Object::String(_)),
            Kind::Name => value.as_name().is_some(),
            Kind::Boolean => matches!(value, Object::Boolean(_)),
            Kind::Integer => value.as_integer().is_some(),
            Kind::Number => value.as_number().is_some(),
            Kind::Rectangle => Rect::from_object(&value).is_ok(),
        }
    }

    pub(crate) fn check_entries(&self, pages: &[PageInfo], push: &mut Push<'_>) {
        for (key, kind) in CATALOG {
            if self.catalog().get(key).is_some_and(|value| !self.has_kind(value, kind)) {
                push("7.7.2", format!("the catalog entry {key} shall be {} (Table 29)", kind.name()));
            }
        }
        for (owner, key, kind) in [
            ("MarkInfo", "Marked", Kind::Boolean),
            ("MarkInfo", "UserProperties", Kind::Boolean),
            ("MarkInfo", "Suspects", Kind::Boolean),
            ("URI", "Base", Kind::Text),
        ] {
            if let Ok(Some(dict)) = self.resolved_dictionary(self.catalog(), owner)
                && dict.get(key).is_some_and(|value| !self.has_kind(value, kind))
            {
                push("7.7.2", format!("{key} in {owner} of the catalog shall be {}", kind.name()));
            }
        }
        self.check_extensions(push);
        self.check_trees(push);
        self.check_languages(push);
        self.check_names(pages, push);
        let templates = self.templates().unwrap_or_default();
        let templates = templates.iter().map(|(_, page)| (page, &TEMPLATE[..]));
        for (page, more) in pages.iter().map(|page| (page, &[][..])).chain(templates) {
            let id = page.id;
            for &(key, kind) in PAGE.iter().chain(more) {
                if page.dict.get(key).is_some_and(|value| !self.has_kind(value, kind)) {
                    push("7.7.3.3", format!("{key} of page {id} shall be {} (Table 31)", kind.name()));
                }
            }
            if let Some(Object::Name(tabs)) = page.dict.get("Tabs").and_then(|o| self.file().resolve(o).ok())
                && !["R", "C", "S", "A", "W"].iter().any(|order| tabs == **order)
            {
                push("7.7.3.3", format!("Tabs of page {id} shall be R, C, S, A or W (Table 31)"));
            }
        }
    }

    fn check_extensions(&self, push: &mut Push<'_>) {
        if !self.catalog().contains_key("Extensions") {
            return;
        }
        let stored = self.file().get_stored(self.catalog_id()).ok().flatten();
        let stored = stored.as_ref().and_then(IndirectBody::dictionary);
        if stored.and_then(|catalog| catalog.get("Extensions")).is_some_and(contains_reference) {
            push("7.12.1", "Extensions and everything in it shall be direct objects".into());
        }
        let extensions = match self.extensions() {
            Ok(extensions) => extensions,
            Err(e) => return push("7.12", e.message),
        };
        for extension in extensions {
            let name = format!("the extension {} {}", extension.prefix, extension.level);
            if extension.base_version > self.version() {
                let message =
                    format!("{name} of PDF {} is in a file of PDF {}", extension.base_version, self.version());
                push("7.12.4", message);
            }
            // Required by the errata, and new in PDF 2.0.
            if extension.url.is_empty() && self.version() >= Version::PDF_2_0 {
                push("7.12.3", format!("{name} shall have a URL (Table 49)"));
            }
        }
    }

    /// Checks the nodes of the trees that are not in the name dictionary.
    fn check_trees(&self, push: &mut Push<'_>) {
        let structure = self.resolved_dictionary(self.catalog(), "StructTreeRoot").ok().flatten().unwrap_or_default();
        for (key, root, number_tree) in [
            ("PageLabels", self.catalog().get("PageLabels"), true),
            ("IDTree", structure.get("IDTree"), false),
            ("ParentTree", structure.get("ParentTree"), true),
        ] {
            let Some(root) = root else { continue };
            let clause = if number_tree { "7.9.7" } else { "7.9.6" };
            // Trees that cannot be read are reported by those who need them.
            let _ = walk_tree(self.file(), root, number_tree, &mut |note| push(clause, format!("{key}: {note}")));
        }
    }

    /// Text strings (7.9.2.2) that cannot be decoded completely. The names of
    /// the entries say that they are text wherever they occur as a string.
    pub(crate) fn check_text_strings(&self, push: &mut Push<'_>) {
        let mut look = |place: &str, object: &Object| {
            let mut open = vec![object];
            while let Some(object) = open.pop() {
                let dict = match object {
                    Object::Array(items) => {
                        open.extend(items);
                        continue;
                    }
                    Object::Dictionary(dict) => dict,
                    _ => continue,
                };
                for (key, value) in dict.iter() {
                    let Object::String(text) = value else {
                        open.push(value);
                        continue;
                    };
                    let is_signature = *key == "Contents" && dict.contains_key("ByteRange");
                    if TEXT_ENTRIES.iter().any(|name| *key == **name)
                        && !is_signature
                        && let Err(error) = decode_text_string(text.as_bytes())
                    {
                        push("7.9.2.2", format!("{key:?} of {place}: {}", error.message));
                    }
                }
            }
        };
        look("the trailer", &Object::Dictionary(self.file().trailer().clone()));
        for id in self.file().object_ids() {
            match self.file().get(id) {
                Ok(Some(IndirectBody::Object(object))) => look(&format!("object {id}"), &object),
                Ok(Some(IndirectBody::Stream(stream))) => {
                    look(&format!("object {id}"), &Object::Dictionary(stream.dict));
                }
                _ => {}
            }
        }
    }

    /// Checks the `Lang` entries of the catalog, structure elements,
    /// annotations, CIDFonts and optional content. Those in content streams
    /// are checked with other marked content.
    fn check_languages(&self, push: &mut Push<'_>) {
        self.check_language("the catalog", self.catalog(), push);
        for id in self.file().object_ids() {
            let Ok(Some(IndirectBody::Object(Object::Dictionary(d)))) = self.file().get(id) else { continue };
            let place = || format!("object {id}");
            if ["StructElem", "FontDescriptor", "Annot"].iter().any(|t| d.has_type(t))
                || d.contains_key("Rect") && d.contains_key("Subtype")
            {
                self.check_language(&place(), &d, push);
            }
            if let Ok(Some(usage)) = self.resolved_dictionary(&d, "Usage")
                && let Ok(Some(language)) = self.resolved_dictionary(&usage, "Language")
            {
                self.check_language(&place(), &language, push);
            }
        }
    }

    pub(crate) fn check_language(&self, place: &str, dict: &Dictionary, push: &mut Push<'_>) {
        let language = match dict.get("Lang").map(|o| self.file().resolve(o)) {
            None | Some(Ok(Object::Null)) => return,
            Some(Ok(Object::String(s))) => decode_text_string(s.as_bytes()).map(|t| t.text).ok(),
            // Font descriptors have names (Table 122).
            Some(Ok(Object::Name(n))) if dict.has_type("FontDescriptor") => n.as_str().map(str::to_owned),
            _ => None,
        };
        match language {
            None => push("14.9.2.2", format!("Lang of {place} shall be a text string")),
            Some(language) if !is_language_identifier(&language) => {
                push("14.9.2.2", format!("Lang of {place} is '{language}', which is not a language tag (BCP 47)"));
            }
            Some(_) => {}
        }
    }
}

fn contains_reference(object: &Object) -> bool {
    match object {
        Object::Reference(_) => true,
        Object::Array(items) => items.iter().any(contains_reference),
        Object::Dictionary(d) => d.iter().any(|(_, value)| contains_reference(value)),
        _ => false,
    }
}
