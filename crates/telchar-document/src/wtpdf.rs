//! Machine-checkable requirements of Well-Tagged PDF (WTPDF) 1.0 beyond
//! ISO 32000-2 and ISO/TS 32005.
//!
//! Many requirements need human judgement (is the reading order correct, is
//! a description adequate, is content real or an artifact). An empty result
//! therefore never proves conformance; it only means that none of the rules
//! checked here is violated.

use crate::annotation_writer::flags;
use crate::attachment::Relationship;
use crate::font_check::{FontRule, FontRules, UnicodeRule, Uses};
use crate::form_reader::{rich_text, text_of};
use crate::geometry::Rect;
use crate::reader::{Document, PageInfo};
use crate::standard::{NAMESPACE_MATHML, NAMESPACE_PDF_2_0, StandardType as T};
use crate::tags::{Push, StructureElement, StructureKid, StructureTree, describe};
use std::collections::BTreeSet;
use telchar_file::Diagnostic;
use telchar_syntax::{Dictionary, Object, ObjectId, Result};

/// The conformance levels of WTPDF 1.0 (6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WtpdfLevel {
    /// Conformance level for reuse (6.1.2).
    Reuse,
    /// Conformance level for accessibility (6.1.3).
    Accessibility,
}

/// Markup annotations (WTPDF 8.9.2.3), and watermarks, to which the same
/// rules apply (8.9.2.4.16).
const MARKUP: [&str; 18] = [
    "Text",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "Polygon",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Caret",
    "Stamp",
    "Ink",
    "FileAttachment",
    "Redact",
    "Projection",
    "Watermark",
];

fn is_private_use(c: char) -> bool {
    matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

impl Document<'_> {
    /// Checks the document against the machine-checkable rules of WTPDF 1.0,
    /// in addition to [`Document::check`].
    #[must_use]
    pub fn check_wtpdf(&self, level: WtpdfLevel) -> Vec<Diagnostic> {
        let mut out = self.check();
        let mut push = |clause: &'static str, message: String| out.push(Diagnostic { clause, message });
        match self.is_tagged() {
            Ok(true) => {}
            _ => push("WTPDF 6.2", "MarkInfo Marked shall be true (ISO 32000-2 14.8.1)".into()),
        }
        // Errors in the tree and pages themselves are reported by `check`.
        let (Ok(Some(tree)), Ok(pages)) = (self.structure(), self.pages()) else {
            push("WTPDF 6.2", "the document has no readable structure tree".into());
            return out;
        };
        if let Err(e) = self.wtpdf_rules(&tree, &pages, level, &mut push) {
            push("WTPDF 6.2", e.to_string());
        }
        out
    }

    fn wtpdf_rules(
        &self,
        tree: &StructureTree,
        pages: &[PageInfo],
        level: WtpdfLevel,
        push: &mut Push<'_>,
    ) -> Result<()> {
        let accessibility = level == WtpdfLevel::Accessibility;
        if let [root] = tree.roots.as_slice()
            && tree.elements[*root].namespace.as_deref() != Some(NAMESPACE_PDF_2_0)
        {
            push("WTPDF 8.2.5.2", "the Document element shall be in the PDF 2.0 namespace".into());
        }
        for i in 0..tree.elements.len() {
            self.wtpdf_element(tree, i, level, push);
        }

        // 8.3.1: everything painted is tagged or an artifact.
        let items: BTreeSet<(ObjectId, i64)> = tree
            .elements
            .iter()
            .flat_map(|e| &e.kids)
            .filter_map(|k| match k {
                StructureKid::Content { page, stream: None, mcid, .. } => Some((*page, *mcid)),
                _ => None,
            })
            .collect();
        for page in pages {
            let marked = self.scan_content(page, None)?.mcids;
            let lost = marked.keys().filter(|mcid| !items.contains(&(page.id, **mcid))).count();
            if lost > 0 {
                push("WTPDF 8.3.1", format!("page {}: {lost} content items belong to no structure element", page.id));
            }
            let n = self.unmarked_painting(page)?;
            if n > 0 {
                push(
                    "WTPDF 8.3.1",
                    format!("page {}: {n} painting operators are neither tagged nor artifacts", page.id),
                );
            }
        }

        // 8.4.4, 8.11.
        let resolved = |key: &str| self.catalog().get(key).map(|o| self.file().resolve(o)).transpose();
        if !matches!(resolved("Lang")?, Some(Object::String(s)) if !s.as_bytes().is_empty()) {
            push("WTPDF 8.4.4", "the catalog shall have a non-empty Lang entry".into());
        }
        // Any prefix can stand for the namespace. Metadata that cannot be read
        // have a message of their own.
        let has_title = match self.xmp() {
            Ok(xmp) => xmp.is_some_and(|xmp| xmp.get(crate::xmp::namespace::DC, "title").is_some()),
            Err(_) => self.metadata_xml()?.is_some_and(|x| x.contains("<dc:title")),
        };
        if !has_title {
            push("WTPDF 8.11.1", "the document metadata shall include dc:title".into());
        }
        let shows_title = resolved("ViewerPreferences")?
            .as_ref()
            .and_then(Object::as_dictionary)
            .is_some_and(|d| d.get("DisplayDocTitle") == Some(&Object::Boolean(true)));
        if accessibility && !shows_title {
            push("WTPDF 8.11.2", "ViewerPreferences shall contain DisplayDocTitle true".into());
        }

        self.wtpdf_annotations(tree, pages, level, push)?;
        self.wtpdf_form(push)?;
        let mut fonts = Uses::default();
        self.visit_content(pages, true, &mut fonts);
        let rules =
            FontRules { is_smaller_supplement: false, permits_other_subtables: false, unicode: UnicodeRule::Complete };
        self.check_fonts(&fonts, rules, &mut |rule, message| {
            let clause = match rule {
                FontRule::Characters => "WTPDF 8.4.5.3.1",
                FontRule::CidToGidMap => "WTPDF 8.4.5.3.2",
                FontRule::CMap => "WTPDF 8.4.5.4",
                FontRule::Embedding => "WTPDF 8.4.5.5.1",
                FontRule::Widths => "WTPDF 8.4.5.6",
                FontRule::TrueType => "WTPDF 8.4.5.7",
                FontRule::Unicode => "WTPDF 8.4.5.8",
                FontRule::NotDef | FontRule::Missing => "WTPDF 8.4.5.9",
            };
            push(clause, message);
        })?;
        if accessibility {
            self.wtpdf_layers(push)?;
        }

        // 8.14.1: files in the name tree have descriptions.
        for (name, file) in self.attachments()? {
            if file.description.is_none_or(|d| d.trim().is_empty()) {
                push("WTPDF 8.14.1", format!("the file specification of attachment {name:?} shall have Desc"));
            }
        }

        // 8.8: outline and named destinations.
        let mut entries = self.outline()?;
        while let Some(e) = entries.pop() {
            if e.target.as_ref().is_some_and(|t| self.is_page_destination(t)) {
                push("WTPDF 8.8", format!("outline item {:?} shall use a structure destination", e.title));
            }
            entries.extend(e.children);
        }
        for (name, d) in self.named_destinations()? {
            if d.as_dictionary().is_none_or(|d| !d.contains_key("SD")) {
                let name = String::from_utf8_lossy(&name).into_owned();
                push("WTPDF 8.8", format!("named destination {name:?} shall be a structure destination"));
            }
        }
        Ok(())
    }

    /// Whether a `Dest` value or action leads to a page of this document
    /// without naming a structure element. Named destinations are checked
    /// where they are defined.
    fn is_page_destination(&self, target: &Object) -> bool {
        match self.file().resolve(target) {
            Ok(Object::Array(a)) => {
                // The first entry of a structure destination is an element.
                let first = a.first().and_then(Object::as_reference).and_then(|r| self.file().get_dictionary(r).ok());
                first.is_none_or(|d| !d.contains_key("S"))
            }
            Ok(Object::Dictionary(d)) => {
                d.get_name("S").is_some_and(|s| *s == "GoTo")
                    && !d.contains_key("SD")
                    && d.get("D").is_none_or(|t| matches!(t, Object::Array(_)))
            }
            _ => false,
        }
    }

    /// Whether MathML is associated with a formula (8.2.5.29.1).
    fn has_mathml(&self, element: &StructureElement, label: &str, push: &mut Push<'_>) -> Result<bool> {
        let Some(id) = element.id else { return Ok(false) };
        let files = self.associated_files(&self.file().get_dictionary(id)?)?;
        let mathml = |f: &&crate::attachment::FileEntry| {
            f.media_type.as_deref().is_some_and(|t| t.starts_with("application/mathml"))
        };
        for file in files.iter().filter(mathml).filter(|f| f.relationship != Relationship::Supplement) {
            let what = format!("AFRelationship of {:?}, the MathML of {label}, shall be Supplement", file.name);
            push("WTPDF 8.2.5.29.1", what);
        }
        Ok(files.iter().any(|f| mathml(&f)))
    }

    /// 8.7: names of layer configurations, and no automatic states.
    fn wtpdf_layers(&self, push: &mut Push<'_>) -> Result<()> {
        let Some(properties) = self.resolved_dictionary(self.catalog(), "OCProperties")? else { return Ok(()) };
        let others = properties.get("Configs").map(|o| self.file().resolve(o)).transpose()?;
        let others = others.as_ref().and_then(Object::as_array).unwrap_or_default();
        for configuration in properties.get("D").into_iter().chain(others) {
            let Object::Dictionary(d) = self.file().resolve(configuration)? else { continue };
            let name = d.get("Name").map(|o| text_of(self.file(), o)).transpose()?.flatten();
            if !others.is_empty() && name.is_none_or(|n| n.is_empty()) {
                push("WTPDF 8.7", "every layer configuration shall have a Name, as there are several".into());
            }
            if d.contains_key("AS") {
                push("WTPDF 8.7", "AS shall not appear in a layer configuration".into());
            }
        }
        Ok(())
    }

    fn wtpdf_annotations(
        &self,
        tree: &StructureTree,
        pages: &[PageInfo],
        level: WtpdfLevel,
        push: &mut Push<'_>,
    ) -> Result<()> {
        // Annotation -> enclosing element.
        let mut owners = std::collections::BTreeMap::new();
        for (i, e) in tree.elements.iter().enumerate() {
            for k in &e.kids {
                if let StructureKid::Object { object, .. } = k {
                    owners.insert(*object, i);
                }
            }
        }
        // 8.9.2.1: annotations are in the structure as a whole.
        let parts: BTreeSet<ObjectId> = tree
            .elements
            .iter()
            .flat_map(|e| &e.kids)
            .filter_map(|k| if let StructureKid::Content { stream, .. } = k { *stream } else { None })
            .collect();
        for page in pages {
            let Some(annots) = page.dict.get("Annots").map(|a| self.file().resolve(a)).transpose()? else { continue };
            let annots = annots.as_array().unwrap_or_default();
            if !annots.is_empty() && !page.dict.get_name("Tabs").is_some_and(|t| *t == "A" || *t == "W" || *t == "S") {
                push("WTPDF 8.9.3.3", format!("page {} has annotations, so Tabs shall be A, W or S", page.id));
            }
            for a in annots {
                let Object::Dictionary(d) = self.file().resolve(a)? else { continue };
                let owner_index = a.as_reference().and_then(|r| owners.get(&r)).copied();
                let owner = owner_index.map(|i| &tree.elements[i]);
                let Some(subtype) = d.get_name("Subtype") else { continue };
                let name = a.as_reference().map_or_else(|| "a direct annotation".into(), |r| format!("annotation {r}"));
                if !parts.is_empty() && self.appearance_streams(&d).iter().any(|s| parts.contains(s)) {
                    push("WTPDF 8.9.2.1", format!("parts of the appearance of {name} shall not be content items"));
                }
                if let (Some(rich), Some(plain)) = (
                    rich_text(self.file(), d.get("RC"))?,
                    d.get("Contents").map(|o| text_of(self.file(), o)).transpose()?,
                ) && !same_text(&rich.plain_text(), plain.as_deref().unwrap_or_default())
                {
                    push("WTPDF 8.9.2.3", format!("RC and Contents of {name} shall be the same text"));
                }
                // Annotations outside the structure tree are artifacts (8.9.2.2).
                if let Some(element) = owner.filter(|e| e.standard != Some(T::Artifact)) {
                    self.wtpdf_real_annotation(&d, element.alt.as_deref(), level, &name, push)?;
                }
                for (deprecated, clause) in
                    [("Sound", "WTPDF 8.9.2.4.11"), ("Movie", "WTPDF 8.9.2.4.11"), ("TrapNet", "WTPDF 8.9.2.4.15")]
                {
                    if *subtype == deprecated {
                        push(clause, format!("{name} has the deprecated type {deprecated}"));
                    }
                }
                if *subtype == "Popup" && owner.is_some() {
                    push("WTPDF 8.9.2.4.9", format!("{name} is a popup window and shall not be in the structure"));
                }
                if MARKUP.iter().any(|m| *subtype == *m) {
                    if owner.is_some_and(|e| !matches!(e.standard, Some(T::Annot | T::Artifact))) {
                        push("WTPDF 8.9.2.3", format!("{name} shall be enclosed in an Annot element"));
                    }
                    let file = d.get("FS").map(|fs| self.file().resolve(fs)).transpose()?;
                    if *subtype == "FileAttachment"
                        && let Some(Object::Dictionary(file)) = file
                        && !file.contains_key("AFRelationship")
                    {
                        push("WTPDF 8.9.2.4.10", format!("the file specification of {name} shall have AFRelationship"));
                    }
                }
                if *subtype == "Widget"
                    && let Some(index) = owner_index
                {
                    self.wtpdf_widget(tree, index, &d, push)?;
                }
                if *subtype != "Link" {
                    continue;
                }
                let name = a.as_reference().map_or_else(|| "a direct link".into(), |r| format!("link {r}"));
                // Annotations outside the structure tree are artifacts (8.9.2.2).
                if owner.is_some_and(|e| !matches!(e.standard, Some(T::Link | T::Reference | T::Artifact))) {
                    push("WTPDF 8.2.5.20", format!("{name} shall be enclosed in a Link or Reference element"));
                }
                if d.get("Dest").or_else(|| d.get("A")).is_some_and(|t| self.is_page_destination(t)) {
                    push("WTPDF 8.8", format!("{name} shall use a structure destination"));
                }
            }
        }
        Ok(())
    }

    /// An annotation that is real content, whatever its type.
    fn wtpdf_real_annotation(
        &self,
        annotation: &Dictionary,
        alt: Option<&str>,
        level: WtpdfLevel,
        name: &str,
        push: &mut Push<'_>,
    ) -> Result<()> {
        let is = |names: &[&str]| annotation.get_name("Subtype").is_some_and(|s| names.iter().any(|n| *s == **n));
        let contents = match annotation.get("Contents").map(|o| self.file().resolve(o)).transpose()? {
            Some(Object::String(text)) => Some(telchar_syntax::read_text_string(text.as_bytes())),
            _ => None,
        };
        let described = contents.as_ref().is_some_and(|c| !c.trim().is_empty());
        if let (Some(contents), Some(alt)) = (&contents, alt)
            && contents != alt
        {
            push("WTPDF 8.9.4.2", format!("Contents of {name} and Alt of its element shall be identical"));
        }
        let bits = annotation.get_integer("F").unwrap_or(0);
        if bits & flags::INVISIBLE != 0 || bits & flags::NO_VIEW != 0 && bits & flags::TOGGLE_NO_VIEW == 0 {
            push("WTPDF 8.9.2.2", format!("{name} has the flag Invisible or NoView and shall be an artifact"));
        }
        if is(&["PrinterMark"]) {
            push("WTPDF 8.9.2.4.14", format!("{name} is a printer's mark and shall be an artifact"));
        }
        if is(&["Screen"]) && contents.is_none() {
            push("WTPDF 8.9.2.4.12", format!("{name} is a screen annotation and shall have Contents"));
        }
        if level == WtpdfLevel::Accessibility && !described {
            if is(&["Ink"]) {
                push("WTPDF 8.9.2.4.8", format!("{name} is a drawing and shall have Contents"));
            }
            if is(&["3D", "RichMedia"]) {
                push("WTPDF 8.9.2.4.19", format!("{name} shall have an alternate description in Contents"));
            }
        }
        Ok(())
    }

    /// A widget annotation that belongs to a structure element (8.10).
    fn wtpdf_widget(&self, tree: &StructureTree, owner: usize, widget: &Dictionary, push: &mut Push<'_>) -> Result<()> {
        let element = &tree.elements[owner];
        if element.standard == Some(T::Artifact) {
            return Ok(());
        }
        let label = describe(element);
        if element.standard != Some(T::Form) {
            push("WTPDF 8.10.1", format!("the widget annotation in {label} shall be enclosed in a Form element"));
            return Ok(());
        }
        let rect = Rect::from_object(&self.file().resolve(widget.get("Rect").unwrap_or(&Object::Null))?)?;
        if rect.width() == 0.0 && rect.height() == 0.0 {
            push("WTPDF 8.9.2.4.13", format!("the invisible widget annotation in {label} shall be an artifact"));
        }
        let mut widgets = 0;
        for kid in &element.kids {
            if let StructureKid::Object { object, .. } = kid {
                let is_widget =
                    self.file().get_dictionary(*object)?.get_name("Subtype").is_some_and(|s| *s == "Widget");
                widgets += usize::from(is_widget);
            }
        }
        if widgets > 1 {
            push("WTPDF 8.10.1", format!("{label} shall enclose at most one widget annotation"));
        }
        let described = match widget.get("Contents").map(|o| self.file().resolve(o)).transpose()? {
            Some(Object::String(text)) => !telchar_syntax::read_text_string(text.as_bytes()).trim().is_empty(),
            _ => false,
        };
        let labelled = tree.child_elements(owner).any(|i| tree.elements[i].standard == Some(T::Lbl));
        if !described && (!labelled || widget.contains_key("AA")) {
            let reason = if labelled { "has additional actions" } else { "has no Lbl element" };
            push("WTPDF 8.10.2.3", format!("the widget annotation in {label} {reason}, so it shall have Contents"));
        }
        Ok(())
    }

    fn wtpdf_form(&self, push: &mut Push<'_>) -> Result<()> {
        let Some(form) = crate::fields::form(self.file(), self.catalog())? else { return Ok(()) };
        if form.contains_key("XFA") {
            push("WTPDF 8.10.1", "XFA forms shall not be present".into());
        }
        for field in self.form_fields()? {
            if field.dict.contains_key("RV") && field.value.is_none() {
                push("WTPDF 8.10.3.3", format!("the field {:?} has RV, so it shall have V", field.name));
            }
            if let (Some(rich), Some(value)) = (rich_text(self.file(), field.dict.get("RV"))?, &field.value)
                && let Some(plain) = text_of(self.file(), value)?
                && !same_text(&rich.plain_text(), &plain)
            {
                push("WTPDF 8.10.3.3", format!("RV and V of the field {:?} shall be the same text", field.name));
            }
        }
        Ok(())
    }

    fn wtpdf_element(&self, tree: &StructureTree, index: usize, level: WtpdfLevel, push: &mut Push<'_>) {
        let e = &tree.elements[index];
        let label = describe(e);
        for (key, text) in [("T", &e.title), ("Alt", &e.alt), ("ActualText", &e.actual_text), ("E", &e.expansion)] {
            if text.as_ref().is_some_and(|t| t.chars().any(is_private_use)) {
                push("WTPDF 8.6", format!("{key} of {label} shall not use private use characters"));
            }
        }
        let has_ref = |i: usize| !tree.elements[i].refs.is_empty();
        match e.standard {
            Some(T::H) => push("WTPDF 8.2.5.12", format!("{label}: headings shall use H1 to Hn instead of H")),
            Some(T::Note) => push("WTPDF 8.2.5.14.1", format!("{label}: Note shall not be used; use FENote")),
            Some(T::Toci) if !has_ref(index) && !tree.descendants(index).any(has_ref) => {
                push("WTPDF 8.2.5.8", format!("{label} shall identify its target with a Ref entry"));
            }
            Some(T::FENote) => {
                // Citations and note refer to each other.
                let citations: Vec<&ObjectId> = e.refs.iter().collect();
                let mutual = |r: &&ObjectId| {
                    tree.elements.iter().any(|c| c.id == Some(**r) && e.id.is_some_and(|id| c.refs.contains(&id)))
                };
                if citations.is_empty() || !citations.iter().all(mutual) {
                    push("WTPDF 8.2.5.14.1", format!("{label} and its citations shall refer to each other with Ref"));
                }
            }
            Some(T::Figure) if level == WtpdfLevel::Accessibility && e.alt.is_none() && e.actual_text.is_none() => {
                push("WTPDF 8.2.5.28.2", format!("{label} shall have Alt or ActualText"));
            }
            Some(T::Li) if e.kids.iter().any(|k| !matches!(k, StructureKid::Element(_))) => {
                push("WTPDF 8.2.5.25", format!("content of {label} shall be enclosed in Lbl or LBody"));
            }
            Some(T::L) => {
                let labelled = tree
                    .child_elements(index)
                    .filter(|&i| tree.elements[i].standard == Some(T::Li))
                    .any(|i| tree.child_elements(i).any(|c| tree.elements[c].standard == Some(T::Lbl)));
                let numbering = e.attribute("List", "ListNumbering").and_then(Object::as_name);
                if labelled && numbering.is_none_or(|n| *n == "None") {
                    push("WTPDF 8.2.5.25", format!("{label} has labels, so ListNumbering shall be given"));
                }
                let continued = e.attribute("List", "ContinuedList") == Some(&Object::Boolean(true));
                let from = e.attribute("List", "ContinuedFrom");
                if from.is_some() && !continued {
                    push("WTPDF 8.2.5.25", format!("{label} has ContinuedFrom, so ContinuedList shall be true"));
                }
                let id = e.element_id.as_deref();
                let goes_on = id.is_some()
                    && tree.elements.iter().any(|l| {
                        let from = l.attribute("List", "ContinuedFrom");
                        matches!(from, Some(Object::String(s)) if Some(s.as_bytes()) == id)
                    });
                if level == WtpdfLevel::Reuse && (from.is_some() || goes_on) && e.refs.is_empty() {
                    push("WTPDF 8.2.5.25", format!("{label} is a part of a list, so Ref shall lead to the others"));
                }
            }
            Some(T::Formula) => {
                let mathematical = tree.child_elements(index).any(|i| is_math(&tree.elements[i]))
                    || self.has_mathml(e, &label, push).unwrap_or(false);
                let described = e.alt.is_some() || e.actual_text.is_some();
                if level == WtpdfLevel::Accessibility && !mathematical && !described {
                    push("WTPDF 8.2.5.29.2", format!("{label} shall have Alt, ActualText or MathML"));
                }
            }
            Some(T::Form) => {
                let interactive = std::iter::once(index)
                    .chain(tree.descendants(index))
                    .flat_map(|i| &tree.elements[i].kids)
                    .any(|k| matches!(k, StructureKid::Object { .. }));
                if !interactive && e.attribute("PrintField", "Role").is_none() {
                    push("WTPDF 8.10.4", format!("{label} has no widget annotation, so it shall have PrintField Role"));
                }
            }
            None if is_math(e) => {
                let parent = e.parent.map(|p| tree.elements[p].standard);
                if parent != Some(Some(T::Formula)) {
                    push("WTPDF 8.2.5.29.1", format!("{label} shall be a child of a Formula element"));
                }
            }
            Some(T::Table) => {
                for problem in crate::wtpdf_table::problems(tree, index) {
                    push("WTPDF 8.2.5.26", format!("{label} {problem}"));
                }
            }
            _ => {}
        }
    }
}

/// Whether an element is the root of a formula in MathML (ISO 32000-2
/// 14.8.6.3).
fn is_math(e: &StructureElement) -> bool {
    e.name == "math" && e.namespace.as_deref() == Some(NAMESPACE_MATHML)
}

/// Whether two texts are the same apart from white space.
fn same_text(a: &str, b: &str) -> bool {
    a.split_whitespace().flat_map(str::chars).eq(b.split_whitespace().flat_map(str::chars))
}
