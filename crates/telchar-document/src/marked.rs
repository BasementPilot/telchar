//! Marked content (ISO 32000-2 14.6): artifacts (14.8.2.2.2), `Span` property
//! lists (14.9.2-14.9.5) and generic marked-content sequences and points.

use crate::content::{ContentBuilder, Mark, MarkKind};
use crate::geometry::Rect;
use telchar_syntax::{Dictionary, Name, Object, encode_text_string};

/// Artifact types (Table 363, Table 385).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactType {
    /// Running heads, page numbers, Bates numbers.
    Pagination,
    /// Purely cosmetic elements such as rules.
    Layout,
    /// Production aids such as cut marks.
    Page,
    /// Background images, patterns or blocks (property lists only).
    Background,
    /// Artifacts with context in the structure (structure attributes only).
    Inline,
}

impl ArtifactType {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Pagination => "Pagination",
            Self::Layout => "Layout",
            Self::Page => "Page",
            Self::Background => "Background",
            Self::Inline => "Inline",
        }
    }
}

/// Artifact subtypes (Table 363, Table 385).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactSubtype {
    /// Running head.
    Header,
    /// Running foot.
    Footer,
    /// Watermark.
    Watermark,
    /// Page number.
    PageNum,
    /// Line number.
    LineNum,
    /// Redaction.
    Redaction,
    /// Bates number.
    Bates,
}

impl ArtifactSubtype {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Header => "Header",
            Self::Footer => "Footer",
            Self::Watermark => "Watermark",
            Self::PageNum => "PageNum",
            Self::LineNum => "LineNum",
            Self::Redaction => "Redaction",
            Self::Bates => "Bates",
        }
    }
}

/// Page edges an artifact is attached to (Table 363 `Attached`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// The property list of an artifact (Table 363).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Artifact {
    /// `Type`.
    pub kind: Option<ArtifactType>,
    /// `Subtype`.
    pub subtype: Option<ArtifactSubtype>,
    /// `BBox` in default user space.
    pub bbox: Option<Rect>,
    /// `Attached` (pagination and full-page background artifacts).
    pub attached: Vec<Edge>,
    /// `ActualText`, for example the page number as text.
    pub actual_text: Option<String>,
}

impl Artifact {
    /// A pagination artifact of the given subtype.
    #[must_use]
    pub fn pagination(subtype: ArtifactSubtype) -> Self {
        Self { kind: Some(ArtifactType::Pagination), subtype: Some(subtype), ..Self::default() }
    }

    /// A layout artifact (rules, ornaments).
    #[must_use]
    pub fn layout() -> Self {
        Self { kind: Some(ArtifactType::Layout), ..Self::default() }
    }

    fn properties(&self) -> Result<Dictionary, &'static str> {
        if self.kind == Some(ArtifactType::Inline) {
            return Err("Inline artifacts use the Artifact structure element, not a property list (Table 385)");
        }
        let pagination = self.kind == Some(ArtifactType::Pagination);
        if !self.attached.is_empty() && !pagination && self.kind != Some(ArtifactType::Background) {
            return Err("Attached applies to pagination and background artifacts only (Table 363)");
        }
        let mut d = Dictionary::new();
        if let Some(k) = self.kind {
            d.set("Type", Object::name(k.name()));
        }
        if let Some(s) = self.subtype {
            d.set("Subtype", Object::name(s.name()));
        }
        if let Some(b) = self.bbox {
            d.set("BBox", b.to_object());
        }
        if !self.attached.is_empty() {
            let edge = |e: &Edge| {
                Object::name(match e {
                    Edge::Top => "Top",
                    Edge::Bottom => "Bottom",
                    Edge::Left => "Left",
                    Edge::Right => "Right",
                })
            };
            d.set("Attached", Object::Array(self.attached.iter().map(edge).collect()));
        }
        if let Some(t) = &self.actual_text {
            d.set("ActualText", encode_text_string(t));
        }
        Ok(d)
    }
}

/// Properties of a `Span` marked-content sequence, which is independent of
/// the logical structure (14.9.2.1 NOTE 1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpanProperties {
    /// `Lang`: a BCP 47 language tag (14.9.2).
    pub language: Option<String>,
    /// `Alt`: alternate description (14.9.3).
    pub alt: Option<String>,
    /// `ActualText`: replacement text (14.9.4).
    pub actual_text: Option<String>,
    /// `E`: expansion of an abbreviation (14.9.5).
    pub expansion: Option<String>,
}

impl ContentBuilder {
    pub(crate) fn open_mark(&mut self, kind: MarkKind, tag: &Name, properties: Option<&Dictionary>) -> bool {
        if self.in_path() {
            self.fail("marked content is not allowed inside a path object (14.6.1)");
            return false;
        }
        if !self.direct_properties(properties) {
            return false;
        }
        self.name(tag);
        if let Some(p) = properties {
            self.raw(b" ");
            self.object(&Object::Dictionary(p.clone()));
            self.raw(b" BDC\n");
        } else {
            self.raw(b" BMC\n");
        }
        self.push_mark(kind);
        true
    }

    fn push_mark(&mut self, kind: MarkKind) {
        let (in_text, depth) = (self.in_text(), self.state_depth());
        self.marks.push(Mark { kind, in_text, depth });
    }

    /// Whether a property list can be in the content stream; records an
    /// error if not.
    fn direct_properties(&mut self, properties: Option<&Dictionary>) -> bool {
        let mut found = Vec::new();
        if let Some(p) = properties {
            p.iter().for_each(|(_, o)| crate::builder::references(o, &mut found));
        }
        if !found.is_empty() {
            self.fail("a property list with references shall be a resource (14.6.2)");
        }
        found.is_empty()
    }

    /// Whether `AF` is used for something other than files (14.13.5).
    fn is_inline_association(&mut self, tag: &Name) -> bool {
        if *tag == "AF" {
            self.fail("files are associated with content by PageBuilder::begin_associated_files (14.13.5)");
        }
        *tag == "AF"
    }

    pub(crate) fn inside(&self, kind: MarkKind) -> bool {
        self.marks.iter().any(|m| m.kind == kind)
    }

    /// `/Artifact BMC` or `/Artifact <<...>> BDC` (14.8.2.2.2): content that
    /// is not part of the document's real content. Close it with
    /// [`ContentBuilder::end_marked_content`].
    pub fn begin_artifact(&mut self, artifact: &Artifact) -> &mut Self {
        if self.inside(MarkKind::Structure) {
            self.fail("an artifact inside tagged real content is ambiguous (14.8.2.2)");
            return self;
        }
        match artifact.properties() {
            Err(e) => self.fail(e),
            Ok(p) => {
                self.open_mark(MarkKind::Artifact, &Name::from_static("Artifact"), (!p.is_empty()).then_some(&p));
            }
        }
        self
    }

    /// `/Span <<...>> BDC`: language, alternate or replacement text for part
    /// of the content.
    pub fn begin_span(&mut self, properties: &SpanProperties) -> &mut Self {
        let mut d = Dictionary::new();
        for (key, value) in [
            ("Lang", &properties.language),
            ("Alt", &properties.alt),
            ("ActualText", &properties.actual_text),
            ("E", &properties.expansion),
        ] {
            if let Some(v) = value {
                if key == "Lang"
                    && let Err(e) = crate::language::require_identifier(v)
                {
                    self.fail(e.message);
                    return self;
                }
                d.set(key, encode_text_string(v));
            }
        }
        self.open_mark(MarkKind::Other, &Name::from_static("Span"), Some(&d));
        self
    }

    /// `BMC` / `BDC`: begins a generic marked-content sequence (14.6.1).
    /// `MCID` is reserved for [`crate::PageBuilder::begin_tag`].
    pub fn begin_marked_content(&mut self, tag: &Name, properties: Option<&Dictionary>) -> &mut Self {
        if properties.is_some_and(|p| p.contains_key("MCID")) {
            self.fail("MCID is assigned by PageBuilder::begin_tag");
            return self;
        }
        if self.is_inline_association(tag) {
            return self;
        }
        self.open_mark(MarkKind::Other, tag, properties);
        self
    }

    /// `BDC` with a property list in the `Properties` resources (14.6.2),
    /// given by its resource name.
    ///
    /// [`PageBuilder::begin_layer`](crate::PageBuilder::begin_layer) and
    /// similar methods register the property list as well.
    pub fn begin_property_list(&mut self, tag: &Name, properties: &Name) -> &mut Self {
        if self.in_path() {
            self.fail("marked content is not allowed inside a path object (14.6.1)");
            return self;
        }
        self.name(tag);
        self.raw(b" ");
        self.name(properties);
        self.raw(b" BDC\n");
        self.push_mark(MarkKind::Other);
        self
    }

    /// `EMC`: ends the innermost marked-content sequence opened by
    /// `begin_artifact`, `begin_span` or `begin_marked_content`.
    pub fn end_marked_content(&mut self) -> &mut Self {
        if self.marks.last().is_some_and(|m| m.kind == MarkKind::Structure) {
            self.fail("tagged content is closed with PageBuilder::end_tag");
            return self;
        }
        self.close_mark();
        self
    }

    pub(crate) fn close_mark(&mut self) {
        if self.in_path() {
            self.fail("EMC is not allowed inside a path object (14.6.1)");
            return;
        }
        match self.marks.pop() {
            None => self.fail("EMC without BMC or BDC (14.6.1)"),
            Some(m) if m.in_text != self.in_text() => {
                self.fail("marked-content sequences and text objects shall be properly nested (14.6.1)");
            }
            Some(m) if m.depth != self.state_depth() => {
                self.fail("marked-content sequences and q/Q shall be properly nested (14.6.1, with errata)");
            }
            Some(_) => self.op(&[], "EMC"),
        }
    }

    /// `MP` / `DP`: a marked-content point (14.6.1).
    pub fn marked_point(&mut self, tag: &Name, properties: Option<&Dictionary>) -> &mut Self {
        if self.in_path() {
            self.fail("marked content is not allowed inside a path object (14.6.1)");
            return self;
        }
        if !self.direct_properties(properties) || self.is_inline_association(tag) {
            return self;
        }
        self.name(tag);
        if let Some(p) = properties {
            self.raw(b" ");
            self.object(&Object::Dictionary(p.clone()));
            self.raw(b" DP\n");
        } else {
            self.raw(b" MP\n");
        }
        self
    }

    /// `DP` with a property list in the `Properties` resources (14.6.2),
    /// given by its resource name.
    pub fn marked_point_with(&mut self, tag: &Name, properties: &Name) -> &mut Self {
        if self.in_path() {
            self.fail("marked content is not allowed inside a path object (14.6.1)");
            return self;
        }
        if self.is_inline_association(tag) {
            return self;
        }
        self.name(tag);
        self.raw(b" ");
        self.name(properties);
        self.raw(b" DP\n");
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(c: ContentBuilder) -> String {
        String::from_utf8(c.finish().unwrap()).unwrap()
    }

    #[test]
    fn artifacts_and_spans() {
        let mut c = ContentBuilder::new();
        c.begin_artifact(&Artifact::default()).rect(0.0, 0.0, 1.0, 1.0).stroke().end_marked_content();
        assert_eq!(text(c), "/Artifact BMC\n0 0 1 1 re\nS\nEMC\n");
        let mut c = ContentBuilder::new();
        let footer = Artifact { attached: vec![Edge::Bottom], ..Artifact::pagination(ArtifactSubtype::Footer) };
        c.begin_artifact(&footer).end_marked_content();
        assert_eq!(text(c), "/Artifact <</Type /Pagination /Subtype /Footer /Attached [/Bottom]>> BDC\nEMC\n");
        let mut c = ContentBuilder::new();
        c.begin_text().begin_span(&SpanProperties { expansion: Some("Doctor".into()), ..Default::default() });
        c.end_marked_content().end_text();
        assert_eq!(text(c), "BT\n/Span <</E (Doctor)>> BDC\nEMC\nET\n");
    }

    /// 14.6.1: the two valid and two invalid orders of BMC/EMC and BT/ET.
    #[test]
    fn nesting_with_text_objects() {
        let tag = Name::from_static("X");
        let mut c = ContentBuilder::new();
        c.begin_marked_content(&tag, None).begin_text().end_text().end_marked_content();
        assert!(c.finish().is_ok());
        let mut c = ContentBuilder::new();
        c.begin_text().begin_marked_content(&tag, None).end_marked_content().end_text();
        assert!(c.finish().is_ok());
        let mut c = ContentBuilder::new();
        c.begin_marked_content(&tag, None).begin_text().end_marked_content().end_text();
        assert!(c.finish().is_err());
        let mut c = ContentBuilder::new();
        c.begin_text().begin_marked_content(&tag, None).end_text().end_marked_content();
        assert!(c.finish().is_err());
    }

    #[test]
    fn errors() {
        let tag = Name::from_static("X");
        let failing: [fn(&mut ContentBuilder, &Name); 11] = [
            // A reference cannot be in a content stream (14.6.2).
            |c, t| {
                let reference = Object::Array(vec![telchar_syntax::ObjectId::new(4, 0).unwrap().into()]);
                c.begin_marked_content(t, Some(&Dictionary::new().with("A", reference))).end_marked_content();
            },
            |c, _| {
                c.begin_marked_content(&Name::from_static("AF"), None).end_marked_content();
            },
            |c, t| {
                c.marked_point_with(&Name::from_static("AF"), t);
            },
            |c, t| {
                c.save().begin_marked_content(t, None).restore().end_marked_content();
            },
            |c, t| {
                c.begin_marked_content(t, None).save().end_marked_content().restore();
            },
            |c, _| {
                c.end_marked_content();
            },
            |c, t| {
                c.begin_marked_content(t, None);
            },
            |c, t| {
                c.move_to(0.0, 0.0).begin_marked_content(t, None);
            },
            |c, t| {
                c.begin_marked_content(t, Some(&Dictionary::new().with("MCID", 0)));
            },
            |c, _| {
                c.begin_artifact(&Artifact { attached: vec![Edge::Top], ..Artifact::layout() });
            },
            |c, _| {
                c.begin_artifact(&Artifact { kind: Some(ArtifactType::Inline), ..Default::default() });
            },
        ];
        for (i, f) in failing.iter().enumerate() {
            let mut c = ContentBuilder::new();
            f(&mut c, &tag);
            assert!(c.finish().is_err(), "case {i}");
        }
    }
}
