//! Building a PDF document: catalog (7.7.2), page tree (7.7.3), pages and
//! their resources (7.8.3).
//!
//! This is the low-level API that layout libraries can build on: it
//! accepts finished content streams and resources and takes care of the
//! document structure.

use crate::action::Known;
use crate::annotation::{Annotation, AnnotationId, AnnotationKind};
use crate::artwork::ArtworkState;
use crate::attachment::{FileAttachment, FileId, Files};
use crate::attributes::Attributes;
use crate::collection::CollectionParts;
use crate::color::{ColorSpace, EmbeddedColorSpace};
use crate::color_glyph::ColorNames;
use crate::content::ContentBuilder;
use crate::drawing::DrawnFont;
use crate::form::{FieldId, Widget};
use crate::form_writer::{FormState, PlacedId};
use crate::function::Function;
use crate::geometry::{Matrix, Rect, numbers};
use crate::icc::{IccColorSpace, IccProfile};
use crate::image::{AlternateImage, ImageOptions, ImageSource};
use crate::marked::Artifact;
use crate::media::MediaState;
use crate::names::Names;
use crate::navigation::{Destination, Link, OutlineItem, PageLabel, Target, Targets, View};
use crate::optional::{LayerSet, OptionalContent};
use crate::output_intent::OutputIntent;
use crate::page_piece::PagePiece;
use crate::part::Parts;
use crate::pdfa::PdfaLevel;
use crate::presentation::{DocumentView, PageBox, PageView};
use crate::reader::Document;
use crate::requirement::Requirement;
use crate::rich_media::RichMediaState;
use crate::signature::FieldLock;
use crate::standard::StandardType;
use crate::structure::{Element, ElementId, NamespaceId, PageRef, PageTags, Resolved, Structure, err};
use crate::text::{EmbeddedFont, FontId, ShapedText};
use crate::transparency::TransparencyGroup;
use crate::type3::Type3Entry;
use crate::xmp::Xmp;
use std::collections::BTreeMap;
use std::sync::Arc;
use telchar_file::{Encryption, FileWriter, IncrementalUpdate, PdfFile, TrailerInfo, Version, XrefMode};
use telchar_filters::Jbig2Image;
use telchar_filters::flate_stream;
use telchar_fonts::{Font, Shaping};
use telchar_images::StencilMask;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfDate, Result, Stream};

/// Maximum number of kids per page tree node; larger documents get a
/// balanced multi-level tree (7.7.3.1 NOTE).
pub const PAGE_TREE_FANOUT: usize = 32;

/// Resource categories of a resource dictionary (Table 34).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResourceKind {
    /// `ExtGState`
    ExtGState,
    /// `ColorSpace`
    ColorSpace,
    /// `Pattern`
    Pattern,
    /// `Shading`
    Shading,
    /// `XObject`
    XObject,
    /// `Font`
    Font,
    /// `Properties`
    Properties,
}

impl ResourceKind {
    fn key(self) -> &'static str {
        match self {
            Self::ExtGState => "ExtGState",
            Self::ColorSpace => "ColorSpace",
            Self::Pattern => "Pattern",
            Self::Shading => "Shading",
            Self::XObject => "XObject",
            Self::Font => "Font",
            Self::Properties => "Properties",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::ExtGState => "GS",
            Self::ColorSpace => "CS",
            Self::Pattern => "P",
            Self::Shading => "Sh",
            Self::XObject => "X",
            Self::Font => "F",
            Self::Properties => "MC",
        }
    }
}

/// A resource dictionary under construction (7.8.3).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Resources {
    entries: Vec<(ResourceKind, Name, Object)>,
}

impl Resources {
    /// Registers `value` under an automatically chosen name and returns the
    /// name. Registering the same value twice returns the same name.
    pub fn add(&mut self, kind: ResourceKind, value: impl Into<Object>) -> Name {
        let value = value.into();
        if let Some((_, n, _)) = self.entries.iter().find(|(k, _, v)| *k == kind && *v == value) {
            return n.clone();
        }
        let mut number = self.entries.iter().filter(|(k, _, _)| *k == kind).count() + 1;
        // The name can be one that was given explicitly.
        let name = loop {
            let name =
                Name::new(format!("{}{number}", kind.prefix()).into_bytes()).unwrap_or_else(|_| Name::from_static("R"));
            if !self.entries.iter().any(|(k, n, _)| *k == kind && *n == name) {
                break name;
            }
            number += 1;
        };
        self.entries.push((kind, name.clone(), value));
        name
    }

    /// Registers `value` under an explicit name. Fails if the name is taken.
    pub fn insert(&mut self, kind: ResourceKind, name: Name, value: impl Into<Object>) -> Result<()> {
        if self.entries.iter().any(|(k, n, _)| *k == kind && *n == name) {
            return Err(Error::new(ErrorKind::InvalidDocument, format!("resource name {name:?} already used")));
        }
        self.entries.push((kind, name, value.into()));
        Ok(())
    }

    /// Whether no resources are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The resource dictionary.
    #[must_use]
    pub fn to_dictionary(&self) -> Dictionary {
        let mut out = Dictionary::new();
        let mut kinds: Vec<ResourceKind> = self.entries.iter().map(|(k, _, _)| *k).collect();
        kinds.sort();
        kinds.dedup();
        for kind in kinds {
            let mut sub = Dictionary::new();
            for (_, name, value) in self.entries.iter().filter(|(k, _, _)| *k == kind) {
                sub.insert(name.clone(), value.clone());
            }
            out.set(kind.key(), sub);
        }
        out
    }
}

/// A page under construction.
#[derive(Debug, Clone)]
pub struct PageBuilder {
    media_box: Rect,
    rotate: i64,
    resources: Resources,
    content: ContentBuilder,
    extra: Dictionary,
    /// Annotations, and whether they belong to a structure element.
    links: Vec<(PageAnnotation, bool)>,
    tags: PageTags,
    group: Option<TransparencyGroup>,
    output_intents: Vec<ObjectId>,
    files: Vec<FileId>,
    pub(crate) metadata: Option<Xmp>,
    pub(crate) pieces: Vec<PagePiece>,
    pub(crate) last_modified: Option<PdfDate>,
    pub(crate) view: PageView,
}

/// An annotation that is written when the document is finished.
#[derive(Debug, Clone)]
enum PageAnnotation {
    Link(Box<Link>),
    File(FileAttachment),
    Widget(PlacedId),
    /// Complete except for `P` and `StructParent`.
    Ready(ObjectId, Dictionary),
}

impl PageBuilder {
    /// A page with the given media box (7.7.3.3, 14.11.2).
    #[must_use]
    pub fn new(media_box: Rect) -> Self {
        Self {
            media_box,
            rotate: 0,
            resources: Resources::default(),
            content: ContentBuilder::new(),
            extra: Dictionary::new(),
            links: Vec::new(),
            tags: PageTags::default(),
            group: None,
            output_intents: Vec::new(),
            files: Vec::new(),
            metadata: None,
            pieces: Vec::new(),
            last_modified: None,
            view: PageView::default(),
        }
    }

    /// Sets the attributes of the page group, in particular the colour space
    /// in which the page is composited (11.4.7).
    ///
    /// A page with transparency should have a group with a colour space.
    /// Without it, viewers choose the space: Adobe Acrobat may blend in CMYK,
    /// which makes RGB colours on the whole page duller.
    pub fn set_group(&mut self, group: TransparencyGroup) -> &mut Self {
        self.group = Some(group);
        self
    }

    /// Adds an output intent for this page only (PDF 2.0, 14.11.5), created
    /// with [`DocumentBuilder::create_output_intent`].
    pub fn add_output_intent(&mut self, intent: ObjectId) -> &mut Self {
        self.output_intents.push(intent);
        self
    }

    /// The page's media box.
    #[must_use]
    pub fn media_box(&self) -> Rect {
        self.media_box
    }

    /// Sets the crop box.
    pub fn set_crop_box(&mut self, crop_box: Rect) -> &mut Self {
        self.set_box(PageBox::Crop, crop_box)
    }

    /// Sets `Rotate`; shall be a multiple of 90 (Table 31).
    pub fn set_rotate(&mut self, degrees: i64) -> &mut Self {
        self.rotate = degrees;
        self
    }

    /// The content stream builder.
    pub fn content(&mut self) -> &mut ContentBuilder {
        &mut self.content
    }

    /// The resources and the content, both at once.
    pub(crate) fn parts(&mut self) -> (&mut Resources, &mut ContentBuilder) {
        (&mut self.resources, &mut self.content)
    }

    /// The page's resources.
    pub fn resources(&mut self) -> &mut Resources {
        &mut self.resources
    }

    /// Registers an XObject (image or form) and returns its resource name.
    pub fn add_xobject(&mut self, id: ObjectId) -> Name {
        self.resources.add(ResourceKind::XObject, id)
    }

    /// Registers a font and returns its resource name.
    pub fn add_font(&mut self, id: ObjectId) -> Name {
        self.resources.add(ResourceKind::Font, id)
    }

    /// Draws `text` with its baseline starting at (x, y) in a self-contained
    /// text object and returns the advance width (9.4). Glyphs are recorded
    /// for embedding.
    pub fn draw_text(
        &mut self,
        doc: &mut DocumentBuilder,
        font: FontId,
        size: f64,
        x: f64,
        y: f64,
        text: &str,
    ) -> Result<f64> {
        let shaped = doc.shape(font, text)?;
        self.draw_shaped_text(doc, font, size, x, y, &shaped)
    }

    /// Draws text that was shaped with `font`, like
    /// [`PageBuilder::draw_text`], for example with ligatures
    /// ([`DocumentBuilder::shape_with`]) or as a line of a justified
    /// paragraph ([`ShapedText::justified`]).
    pub fn draw_shaped_text(
        &mut self,
        doc: &mut DocumentBuilder,
        font: FontId,
        size: f64,
        x: f64,
        y: f64,
        text: &ShapedText,
    ) -> Result<f64> {
        doc.show_text(&mut self.resources, &mut self.content, font, size, (x, y), text)
    }

    /// Draws `text` from top to bottom in a self-contained text object and
    /// returns its height (9.7.4.3). The top of the first character, in the
    /// middle of the column, is at (x, y).
    ///
    /// Characters get their vertical forms from the font and stand upright,
    /// also those of scripts that are usually rotated.
    pub fn draw_vertical_text(
        &mut self,
        doc: &mut DocumentBuilder,
        font: FontId,
        size: f64,
        x: f64,
        y: f64,
        text: &str,
    ) -> Result<f64> {
        let shaped = doc.shape_vertical(font, text)?;
        self.draw_shaped_text(doc, font, size, x, y, &shaped)
    }

    /// Paints image XObject `image` into the rectangle (x, y, width, height)
    /// (8.9.4: the image is mapped to the unit square).
    pub fn draw_image(&mut self, image: ObjectId, x: f64, y: f64, width: f64, height: f64) -> &mut Self {
        let name = self.add_xobject(image);
        self.content.draw_image(&name, x, y, width, height);
        self
    }

    /// Adds a link annotation (12.5.6.5) covering `rect`. In tagged
    /// documents use [`PageBuilder::add_tagged_link`] instead.
    pub fn add_link(&mut self, rect: Rect, target: Target) -> &mut Self {
        self.add_link_annotation(Link::new(rect, target))
    }

    /// Adds a link annotation with all its properties, like
    /// [`PageBuilder::add_link`].
    pub fn add_link_annotation(&mut self, link: Link) -> &mut Self {
        self.links.push((PageAnnotation::Link(Box::new(link)), false));
        self
    }

    /// Adds a link annotation that belongs to `element`, a `Link` or
    /// `Reference` structure element (14.7.5.3).
    pub fn add_tagged_link(&mut self, doc: &mut DocumentBuilder, element: ElementId, link: Link) -> Result<&mut Self> {
        doc.structure.attach_link(element, &mut self.tags, self.links.len())?;
        self.links.push((PageAnnotation::Link(Box::new(link)), true));
        Ok(self)
    }

    /// Adds an icon that opens a file (12.5.6.15). In tagged documents use
    /// [`PageBuilder::add_tagged_file_attachment`] instead.
    pub fn add_file_attachment(&mut self, attachment: FileAttachment) -> &mut Self {
        self.links.push((PageAnnotation::File(attachment), false));
        self
    }

    /// Adds an icon that opens a file and belongs to `element`, an `Annot`
    /// structure element (14.8.4.7.2).
    pub fn add_tagged_file_attachment(
        &mut self,
        doc: &mut DocumentBuilder,
        element: ElementId,
        attachment: FileAttachment,
    ) -> Result<&mut Self> {
        doc.structure.attach_annotation(element, &mut self.tags, self.links.len())?;
        self.links.push((PageAnnotation::File(attachment), true));
        Ok(self)
    }

    /// Adds an annotation, for example a note or a highlight (12.5.6), and
    /// returns its identifier, to which replies can refer. In tagged
    /// documents, an annotation that is added this way is an artifact; use
    /// [`PageBuilder::add_tagged_annotation`] for all others.
    pub fn add_annotation(&mut self, doc: &mut DocumentBuilder, annotation: Annotation) -> Result<AnnotationId> {
        let mut others = self.links.iter().filter_map(|(a, _)| match a {
            PageAnnotation::Ready(id, dict) => Some((*id, dict)),
            _ => None,
        });
        if let Some(name) = &annotation.name {
            let name = Object::from(telchar_syntax::encode_text_string(name));
            if others.clone().any(|(_, dict)| dict.get("NM") == Some(&name)) {
                return Err(err("the name NM of an annotation shall be unique on its page (Table 166)"));
            }
        }
        let target = annotation.reply.filter(|r| !r.to.existing);
        let target = target.and_then(|r| others.find(|(id, _)| *id == r.to.object)).map(|(_, dict)| dict);
        crate::annotation_writer::check_reply(&annotation, target)?;
        let id = doc.reserve();
        let built = doc.build_annotation(&annotation, id)?;
        doc.annotations.push(id);
        self.links.push((PageAnnotation::Ready(id, built.dict), false));
        if let Some((window, dict)) = built.popup {
            self.links.push((PageAnnotation::Ready(window, dict), false));
        }
        Ok(AnnotationId::new(id))
    }

    /// Adds an annotation that belongs to `element`, an `Annot` structure
    /// element (14.8.4.7.2).
    pub fn add_tagged_annotation(
        &mut self,
        doc: &mut DocumentBuilder,
        element: ElementId,
        annotation: Annotation,
    ) -> Result<AnnotationId> {
        if matches!(annotation.kind, AnnotationKind::PrinterMark { .. }) {
            return Err(err("printer's marks are artifacts (14.8.2.2, WTPDF 8.9.2.4.14)"));
        }
        doc.structure.check_annotation(element)?;
        let index = self.links.len();
        let id = self.add_annotation(doc, annotation)?;
        doc.structure.attach_annotation(element, &mut self.tags, index)?;
        self.links[index].1 = true;
        Ok(id)
    }

    /// Associates a file with the page (14.13.4).
    pub fn associate_file(&mut self, file: FileId) -> &mut Self {
        self.files.push(file);
        self
    }

    /// Begins content that files are associated with (14.13.5). In tagged
    /// documents, [`Element::with_file`] is preferred.
    pub fn begin_associated_files(&mut self, doc: &DocumentBuilder, files: &[FileId]) -> Result<&mut Self> {
        let list = self.resources.add(ResourceKind::Properties, doc.associations(files)?);
        self.content.begin_property_list(&Name::from_static("AF"), &list);
        Ok(self)
    }

    /// Ends the content begun by [`PageBuilder::begin_associated_files`].
    pub fn end_associated_files(&mut self) -> &mut Self {
        self.content.end_marked_content();
        self
    }

    /// Begins content that is only visible if the layer is on, or if the
    /// condition holds (8.11.3.2). Such content can be nested. In tagged
    /// documents it should be inside of [`PageBuilder::begin_tag`].
    pub fn begin_layer(&mut self, layer: impl Into<OptionalContent>) -> &mut Self {
        let list = self.resources.add(ResourceKind::Properties, layer.into().0);
        self.content.begin_property_list(&Name::from_static("OC"), &list);
        self
    }

    /// Begins a marked-content sequence whose property list is a resource
    /// (14.6.2), so that it can refer to objects. Close it with
    /// [`ContentBuilder::end_marked_content`].
    pub fn begin_properties(&mut self, tag: &Name, properties: Dictionary) -> Result<&mut Self> {
        crate::tagged_form::begin_properties(&mut self.content, &mut self.resources, tag, properties)?;
        Ok(self)
    }

    /// Ends the content begun by [`PageBuilder::begin_layer`].
    pub fn end_layer(&mut self) -> &mut Self {
        self.content.end_marked_content();
        self
    }

    /// Adds an empty signature field (12.7.5.5) with this name, to be signed
    /// later with [`Document::sign`]. `lock` says what signing it locks.
    ///
    /// The name shall be unique in the document. In tagged documents use
    /// [`PageBuilder::add_tagged_signature_field`], unless the field is
    /// invisible.
    ///
    /// [`Document::sign`]: crate::Document::sign
    pub fn add_signature_field(
        &mut self,
        doc: &mut DocumentBuilder,
        name: &str,
        rect: Rect,
        lock: Option<&FieldLock>,
    ) -> Result<&mut Self> {
        let widget = doc.place_signature(name, rect, None, lock)?;
        self.links.push((PageAnnotation::Widget(widget), false));
        Ok(self)
    }

    /// Adds an empty signature field that belongs to `element`, a `Form`
    /// structure element (14.8.4.7.2). `contents` describes it for assistive
    /// technology, unless an `Lbl` element does.
    pub fn add_tagged_signature_field(
        &mut self,
        doc: &mut DocumentBuilder,
        element: ElementId,
        name: &str,
        rect: Rect,
        contents: Option<&str>,
        lock: Option<&FieldLock>,
    ) -> Result<&mut Self> {
        doc.structure.check_widget(element)?;
        let widget = doc.place_signature(name, rect, contents, lock)?;
        self.links.push((PageAnnotation::Widget(widget), false));
        self.mark_tagged(doc, element)
    }

    /// Shows a form field, created with [`DocumentBuilder::add_field`], on
    /// this page. A field can have several widgets. In tagged documents use
    /// [`PageBuilder::add_tagged_widget`] instead.
    pub fn add_widget(&mut self, doc: &mut DocumentBuilder, field: FieldId, widget: Widget) -> Result<&mut Self> {
        let widget = doc.place_widget(field, widget)?;
        self.links.push((PageAnnotation::Widget(widget), false));
        Ok(self)
    }

    /// Shows a form field and makes the widget the content of `element`, a
    /// `Form` structure element (14.8.4.7.2). Each widget needs an element of
    /// its own; its label is an `Lbl` element inside of it.
    pub fn add_tagged_widget(
        &mut self,
        doc: &mut DocumentBuilder,
        element: ElementId,
        field: FieldId,
        widget: Widget,
    ) -> Result<&mut Self> {
        doc.structure.check_widget(element)?;
        self.add_widget(doc, field, widget)?;
        self.mark_tagged(doc, element)
    }

    /// Makes the last annotation, a widget, the content of `element`.
    fn mark_tagged(&mut self, doc: &mut DocumentBuilder, element: ElementId) -> Result<&mut Self> {
        doc.structure.attach_widget(element, &mut self.tags, self.links.len().saturating_sub(1))?;
        if let Some((_, tagged)) = self.links.last_mut() {
            *tagged = true;
        }
        Ok(self)
    }

    /// Begins a marked-content sequence that is a content item of `element`
    /// (14.7.5.2). Everything painted until [`PageBuilder::end_tag`] is real
    /// content of that element; content items do not nest. An element may
    /// receive any number of sequences, on one or several pages.
    pub fn begin_tag(&mut self, doc: &mut DocumentBuilder, element: ElementId) -> Result<&mut Self> {
        crate::tagged_form::begin_tag(doc, &mut self.content, &mut self.tags, element)?;
        Ok(self)
    }

    /// Ends the content item begun by [`PageBuilder::begin_tag`].
    pub fn end_tag(&mut self) -> &mut Self {
        crate::tagged_form::end_tag(&mut self.content);
        self
    }

    /// Draws a content item of `element`: what `draw` paints is between
    /// [`PageBuilder::begin_tag`] and [`PageBuilder::end_tag`].
    ///
    /// ```
    /// use telchar_document::{DocumentBuilder, PageBuilder, Rect, StandardType};
    ///
    /// # fn main() -> telchar_syntax::Result<()> {
    /// # let program = include_bytes!("../../../tests/fixtures/fonts/Inter-Regular.ttf");
    /// let mut doc = DocumentBuilder::new();
    /// let font = doc.add_font(&program[..])?;
    /// let root = doc.add_element(None, StandardType::Document)?;
    /// let paragraph = doc.add_element(Some(root), StandardType::P)?;
    /// let mut page = PageBuilder::new(Rect::a4());
    /// page.with_tag(&mut doc, paragraph, |page, doc| page.draw_text(doc, font, 11.0, 72.0, 700.0, "Text"))?;
    /// doc.add_page(page)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn with_tag<T>(
        &mut self,
        doc: &mut DocumentBuilder,
        element: ElementId,
        draw: impl FnOnce(&mut Self, &mut DocumentBuilder) -> Result<T>,
    ) -> Result<T> {
        self.begin_tag(doc, element)?;
        let drawn = draw(self, doc);
        self.end_tag();
        drawn
    }

    /// Draws an artifact (14.8.2.2): what `draw` paints is not part of the
    /// real content, such as page numbers and lines.
    pub fn with_artifact<T>(&mut self, artifact: &Artifact, draw: impl FnOnce(&mut Self) -> T) -> T {
        self.content.begin_artifact(artifact);
        let drawn = draw(self);
        self.content.end_marked_content();
        drawn
    }

    /// Sets an additional page dictionary entry (for example `UserUnit`).
    /// Structural entries are managed by the builder and rejected.
    pub fn set_entry(&mut self, key: &'static str, value: impl Into<Object>) -> Result<()> {
        if matches!(
            key,
            "Type"
                | "Parent"
                | "MediaBox"
                | "CropBox"
                | "Rotate"
                | "Resources"
                | "Contents"
                | "Annots"
                | "StructParents"
                | "Group"
                | "OutputIntents"
                | "AF"
        ) {
            return Err(Error::new(ErrorKind::InvalidDocument, format!("page entry {key} is managed by the builder")));
        }
        self.extra.set(key, value);
        Ok(())
    }

    /// The widgets of form fields.
    fn widgets(&self) -> Vec<PlacedId> {
        let widget = |(annotation, _): &(PageAnnotation, bool)| match annotation {
            PageAnnotation::Widget(widget) => Some(*widget),
            _ => None,
        };
        self.links.iter().filter_map(widget).collect()
    }

    /// An error if the page has something that a template cannot have.
    pub(crate) fn check_template(&self) -> Result<()> {
        if !self.tags.mcids.is_empty() || self.links.iter().any(|(_, tagged)| *tagged) {
            return Err(err("a template is not part of the document, so it has no tagged content (12.7.7)"));
        }
        if self.view.has_beads() || self.extra.contains_key("B") {
            return Err(err("a template shall have no parts of articles (12.7.7, Table 31)"));
        }
        Ok(())
    }
}

/// A font of the document being built.
enum FontEntry {
    Program(Box<EmbeddedFont>),
    Type3(Type3Entry),
}

fn type3_has_no(what: &str) -> Error {
    Error::new(ErrorKind::InvalidContent, format!("a Type 3 font has no {what} (9.6.4)"))
}

fn unknown_font(font: FontId) -> Error {
    Error::new(ErrorKind::InvalidDocument, format!("font {font:?} was not added to this document"))
}

/// Collects the references in `object`.
pub(crate) fn references(object: &Object, out: &mut Vec<ObjectId>) {
    match object {
        Object::Reference(id) => out.push(*id),
        Object::Array(items) => items.iter().for_each(|o| references(o, out)),
        Object::Dictionary(d) => d.iter().for_each(|(_, o)| references(o, out)),
        _ => {}
    }
}

pub(crate) fn renumber(object: &mut Object, numbers: &std::collections::BTreeMap<ObjectId, ObjectId>) {
    match object {
        Object::Reference(id) => *id = numbers.get(id).copied().unwrap_or(*id),
        Object::Array(items) => items.iter_mut().for_each(|o| renumber(o, numbers)),
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, o)| renumber(o, numbers)),
        _ => {}
    }
}

struct FinishedPage {
    dict: Dictionary,
    links: Vec<(PageAnnotation, bool)>,
    tags: PageTags,
    view: PageView,
}

/// A name as links and actions write it (12.3.2.4).
fn name_key(name: &str) -> Vec<u8> {
    telchar_syntax::encode_text_string(name).as_bytes().to_vec()
}

/// What a name in the `Dests` name tree stands for.
enum NamedDestination {
    Page(Destination),
    Element(ElementId, View),
}

/// Builds a complete PDF document.
pub struct DocumentBuilder {
    writer: FileWriter,
    pages: Vec<FinishedPage>,
    /// Pages that are not shown.
    templates: Vec<FinishedPage>,
    pub(crate) names: Names,
    catalog: Dictionary,
    info: Option<ObjectId>,
    /// The metadata with their stream, as the application stated them.
    pub(crate) metadata: Option<(ObjectId, crate::metadata::Metadata)>,
    /// The information dictionary that belongs to the metadata.
    metadata_info: Option<ObjectId>,
    no_producer: bool,
    /// Whether the file has to follow the rules of PDF/X-4.
    pub(crate) pdfx: bool,
    /// The level of PDF/A that the file has to follow.
    pub(crate) pdfa: Option<PdfaLevel>,
    /// The part of PDF/UA that the file has to follow.
    pub(crate) pdfua: Option<u8>,
    /// The electronic invoice that is attached.
    pub(crate) invoice: Option<crate::invoice::Invoice>,
    outline: Vec<OutlineItem>,
    named_destinations: std::collections::BTreeMap<Vec<u8>, NamedDestination>,
    page_labels: Vec<(usize, PageLabel)>,
    compress: bool,
    kerning: bool,
    fonts: Vec<FontEntry>,
    pub(crate) structure: Structure,
    color_spaces: Vec<(ColorSpace, ObjectId)>,
    profiles: Vec<(IccProfile, ObjectId)>,
    /// Global segments of JBIG2 data.
    jbig2_globals: Vec<(Vec<u8>, ObjectId)>,
    pub(crate) separations: Vec<Vec<crate::production::PendingSeparation>>,
    output_intents: Vec<ObjectId>,
    /// Transparency groups among the form XObjects, for soft masks.
    pub(crate) form_groups: std::collections::BTreeMap<ObjectId, TransparencyGroup>,
    pub(crate) form: FormState,
    /// The annotations of all pages, also of those that are not added yet.
    annotations: Vec<ObjectId>,
    pub(crate) files: Files,
    pub(crate) layers: LayerSet,
    pub(crate) view: DocumentView,
    pub(crate) parts: Parts,
    pub(crate) collections: CollectionParts,
    pub(crate) requirements: Vec<Requirement>,
    pub(crate) media: MediaState,
    pub(crate) artwork: ArtworkState,
    pub(crate) rich_media: RichMediaState,
}

impl std::fmt::Debug for DocumentBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentBuilder").field("pages", &self.pages.len()).finish_non_exhaustive()
    }
}

impl Default for DocumentBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl DocumentBuilder {
    /// A PDF 2.0 document.
    #[must_use]
    pub fn new() -> Self {
        Self::with_version(Version::PDF_2_0)
    }

    /// A document with the given header version.
    #[must_use]
    pub fn with_version(version: Version) -> Self {
        Self {
            writer: FileWriter::new(version),
            pages: Vec::new(),
            templates: Vec::new(),
            names: Names::default(),
            catalog: Dictionary::new(),
            info: None,
            no_producer: false,
            pdfx: false,
            pdfa: None,
            pdfua: None,
            invoice: None,
            metadata: None,
            metadata_info: None,
            compress: true,
            kerning: true,
            fonts: Vec::new(),
            structure: Structure::default(),
            outline: Vec::new(),
            named_destinations: std::collections::BTreeMap::new(),
            page_labels: Vec::new(),
            color_spaces: Vec::new(),
            profiles: Vec::new(),
            jbig2_globals: Vec::new(),
            separations: Vec::new(),
            output_intents: Vec::new(),
            form_groups: std::collections::BTreeMap::new(),
            form: FormState::default(),
            annotations: Vec::new(),
            files: Files::default(),
            layers: LayerSet::default(),
            view: DocumentView::default(),
            parts: Parts::default(),
            collections: CollectionParts::default(),
            requirements: Vec::new(),
            media: MediaState::default(),
            artwork: ArtworkState::default(),
            rich_media: RichMediaState::default(),
        }
    }

    /// Extra bytes for the file identifier (see [`FileWriter::set_id_entropy`]).
    pub fn set_id_entropy(&mut self, entropy: impl Into<Vec<u8>>) {
        self.writer.set_id_entropy(entropy);
    }

    /// Encrypts the document (7.6). Requires PDF 2.0. Every file gets a new
    /// key, so the output is no longer reproducible.
    pub fn set_encryption(&mut self, encryption: Encryption) -> Result<()> {
        self.writer.set_encryption(encryption)
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        self.writer.is_encrypted()
    }

    /// Selects the cross-reference format (7.5.4 table, 7.5.8 stream, or
    /// stream with object streams, 7.5.7). Stream modes need PDF 1.5+.
    pub fn set_xref_mode(&mut self, mode: XrefMode) -> Result<()> {
        self.writer.set_xref_mode(mode)
    }

    /// Writes a linearized file (Annex F), which viewers can show from the
    /// beginning while the rest is still being transferred. See
    /// [`FileWriter::set_linearized`].
    ///
    /// A signature or any other incremental update added later makes the
    /// file an ordinary one again.
    pub fn set_linearized(&mut self, linearized: bool) {
        self.writer.set_linearized(linearized);
    }

    /// Uses a second hint stream at the end of a linearized file; see
    /// [`FileWriter::set_hint_overflow`].
    pub fn set_hint_overflow(&mut self, overflow: bool) {
        self.writer.set_hint_overflow(overflow);
    }

    /// Whether content streams are Flate-compressed (default: true).
    pub fn set_compress(&mut self, compress: bool) {
        self.compress = compress;
    }

    /// Whether content streams are Flate-compressed.
    #[must_use]
    pub fn compress(&self) -> bool {
        self.compress
    }

    /// Adds a stream, Flate-compressing `data` when compression is enabled
    /// and makes it smaller.
    pub fn add_stream(&mut self, dict: Dictionary, data: &[u8]) -> ObjectId {
        let stream = if self.compress { flate_stream(dict, data) } else { Stream::new(dict, data.to_vec()) };
        self.writer.add(stream)
    }

    /// Registers a TrueType or OpenType font program for embedding (9.6.3,
    /// 9.7, 9.9).
    /// Only the glyphs used through [`DocumentBuilder::shape`] are embedded.
    pub fn add_font(&mut self, program: impl Into<Vec<u8>>) -> Result<FontId> {
        self.add_parsed_font(Font::parse(program)?)
    }

    /// Registers an already parsed font.
    pub fn add_parsed_font(&mut self, font: Font) -> Result<FontId> {
        let id = self.writer.reserve();
        Ok(self.embed_font(EmbeddedFont::new(font, id)?))
    }

    /// Registers a font for embedding as a simple font (9.6), whose codes
    /// have one byte: as a TrueType font, or as a Type 1 font with a CFF
    /// program. Content streams are smaller than with
    /// [`DocumentBuilder::add_font`], and word spacing
    /// ([`ContentBuilder::word_spacing`]) applies to spaces, but the document
    /// can use at most 255 of its glyphs, and only for horizontal writing.
    ///
    /// ```
    /// use telchar_document::DocumentBuilder;
    /// use telchar_fonts::Font;
    ///
    /// # fn main() -> telchar_syntax::Result<()> {
    /// # let program = include_bytes!("../../../tests/fixtures/fonts/TelcharTestType1.pfb");
    /// let mut doc = DocumentBuilder::new();
    /// let font = doc.add_simple_font(Font::parse(&program[..])?)?;
    /// let text = doc.shape(font, "IÉO")?;
    /// assert_eq!(text.encoded().as_bytes(), b"I\xC9O");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`ContentBuilder::word_spacing`]: crate::ContentBuilder::word_spacing
    pub fn add_simple_font(&mut self, font: Font) -> Result<FontId> {
        let id = self.writer.reserve();
        Ok(self.embed_font(EmbeddedFont::simple(font, id)?))
    }

    pub(crate) fn embed_font(&mut self, font: EmbeddedFont) -> FontId {
        self.fonts.push(FontEntry::Program(Box::new(font)));
        FontId(self.fonts.len() - 1)
    }

    pub(crate) fn add_type3_entry(&mut self, font: Type3Entry) -> FontId {
        self.fonts.push(FontEntry::Type3(font));
        FontId(self.fonts.len() - 1)
    }

    /// Whether glyphs with colours of their own are shown with them.
    pub(crate) fn shows_colors(&self, font: FontId) -> Result<bool> {
        Ok(matches!(self.font_entry(font)?, FontEntry::Program(entry) if entry.color.is_some()))
    }

    fn font_entry(&self, font: FontId) -> Result<&FontEntry> {
        self.fonts.get(font.0).ok_or_else(|| unknown_font(font))
    }

    /// The parsed font, for metrics and measurement. Type 3 fonts have no
    /// font program, which is an error.
    pub fn font(&self, font: FontId) -> Result<&Font> {
        match self.font_entry(font)? {
            FontEntry::Program(entry) => Ok(&entry.font),
            FontEntry::Type3(_) => Err(type3_has_no("font program")),
        }
    }

    /// The font dictionary to register in a page's resources: a Type 0 font,
    /// a simple font or a Type 3 font.
    pub fn font_object(&self, font: FontId) -> Result<ObjectId> {
        Ok(match self.font_entry(font)? {
            FontEntry::Program(entry) => entry.id,
            FontEntry::Type3(entry) => entry.id,
        })
    }

    pub(crate) fn set_font_file_metadata(&mut self, font: FontId, metadata: ObjectId) -> Result<()> {
        match self.fonts.get_mut(font.0).ok_or_else(|| unknown_font(font))? {
            FontEntry::Program(entry) => entry.metadata = Some(metadata),
            FontEntry::Type3(_) => return Err(type3_has_no("font program")),
        }
        Ok(())
    }

    /// The Type 0 font dictionary of the same font for vertical writing. It
    /// uses the same font program.
    pub fn vertical_font_object(&mut self, font: FontId) -> Result<ObjectId> {
        let writer = &mut self.writer;
        match self.fonts.get_mut(font.0).ok_or_else(|| unknown_font(font))? {
            FontEntry::Program(entry) => {
                entry.require_vertical()?;
                Ok(entry.vertical_id(|| writer.reserve()))
            }
            FontEntry::Type3(_) => Err(type3_has_no("vertical writing mode")),
        }
    }

    /// Shows text at a place in a text object of its own.
    pub(crate) fn show_text(
        &mut self,
        resources: &mut Resources,
        content: &mut ContentBuilder,
        font: FontId,
        size: f64,
        (x, y): (f64, f64),
        text: &ShapedText,
    ) -> Result<f64> {
        let object = if text.vertical { self.vertical_font_object(font)? } else { self.font_object(font)? };
        let name = resources.add(ResourceKind::Font, object);
        let mut fonts = BTreeMap::new();
        if let FontEntry::Program(entry) = self.fonts.get_mut(font.0).ok_or_else(|| unknown_font(font))?
            && let Some(colors) = &mut entry.color
        {
            for number in text.colored.values().map(|code| code.font) {
                if let Some(id) = colors.id(number, || self.writer.reserve()) {
                    fonts.entry(number).or_insert_with(|| resources.add(ResourceKind::Font, id));
                }
            }
        }
        content.begin_text().font(&name, size).move_text(x, y);
        content.color_names = (!fonts.is_empty()).then_some(ColorNames { base: name, fonts });
        content.show(text).end_text();
        content.color_names = None;
        Ok(text.width(size))
    }

    /// Whether glyphs that have colours of their own, such as emoji, are shown
    /// with them (default: true) or in the colour of the text, if the font has
    /// outlines for that, too. This is for the text that is shaped afterwards.
    ///
    /// The colours come from the tables `COLR`, `sbix` and `CBDT` of the font,
    /// and are written as a Type 3 font with device colours (RGB).
    /// [`PageBuilder::draw_text`], [`PageBuilder::draw_vertical_text`] and
    /// [`PageBuilder::draw_shaped_text`] show them, and the same of forms, and the
    /// fonts of form fields that are added afterwards; [`ContentBuilder::show`]
    /// shows the outlines.
    pub fn set_color_glyphs(&mut self, font: FontId, colors: bool) -> Result<()> {
        match self.fonts.get_mut(font.0).ok_or_else(|| unknown_font(font))? {
            FontEntry::Program(entry) => entry.set_color(colors),
            FontEntry::Type3(_) => return Err(type3_has_no("other way to show its glyphs")),
        }
        Ok(())
    }

    /// Whether shaping applies the font's pair kerning (default: true).
    pub fn set_kerning(&mut self, kerning: bool) {
        self.kerning = kerning;
    }

    /// Maps `text` to glyphs of `font` and marks them for embedding.
    /// Characters the font does not cover are an error. Pair kerning is
    /// applied unless disabled with [`DocumentBuilder::set_kerning`].
    ///
    /// Every character has its own glyph; for ligatures and other rules of the
    /// font, use [`DocumentBuilder::shape_with`]. Text that would be wrong
    /// without rules is shaped with them here, too: scripts whose letters join
    /// or change places, such as Arabic and Devanagari, text from right to
    /// left, and marks on letters. It has to be a run with one direction and
    /// one such script; others are an error, and
    /// [`telchar_fonts::bidi`] divides them into runs.
    pub fn shape(&mut self, font: FontId, text: &str) -> Result<ShapedText> {
        let kern = self.kerning;
        match self.fonts.get_mut(font.0).ok_or_else(|| unknown_font(font))? {
            FontEntry::Program(entry) => entry.shape_plain(text, kern),
            FontEntry::Type3(entry) => entry.shape(text),
        }
    }

    /// Maps `text` to glyphs with the substitutions of the font, such as
    /// ligatures, contextual alternates, the forms of Arabic letters and the
    /// syllables of scripts such as Devanagari and Khmer, and marks them for
    /// embedding. Accents, vowel signs and other marks get the
    /// places that the font defines. The text is a run with one direction. Text
    /// from right to left is marked as `ReversedChars` (14.8.2.5.3).
    ///
    /// ```
    /// use telchar_document::DocumentBuilder;
    /// use telchar_fonts::Shaping;
    ///
    /// # fn main() -> telchar_syntax::Result<()> {
    /// # let program = include_bytes!("../../../tests/fixtures/fonts/TelcharTestLayout.ttf");
    /// let mut doc = DocumentBuilder::new();
    /// let font = doc.add_font(&program[..])?;
    /// // A ligature for three letters.
    /// assert_eq!(doc.shape_with(font, "affix", &Shaping::default())?.glyphs.len(), 3);
    /// // Letters of another form, if the font has them.
    /// let small = Shaping::default().with_feature(b"smcp", 1).with_feature(b"liga", 0);
    /// assert_eq!(doc.shape_with(font, "affix", &small)?.glyphs.len(), 5);
    /// # Ok(())
    /// # }
    /// ```
    pub fn shape_with(&mut self, font: FontId, text: &str, shaping: &Shaping) -> Result<ShapedText> {
        let kern = self.kerning;
        match self.fonts.get_mut(font.0).ok_or_else(|| unknown_font(font))? {
            FontEntry::Program(entry) => entry.shape_with(text, shaping, kern),
            FontEntry::Type3(_) => Err(type3_has_no("substitutions")),
        }
    }

    /// Maps `text` to glyphs for vertical writing: with the vertical forms of
    /// punctuation and others, if the font has them, and with vertical
    /// metrics. Show it with [`DocumentBuilder::vertical_font_object`].
    pub fn shape_vertical(&mut self, font: FontId, text: &str) -> Result<ShapedText> {
        let kern = self.kerning;
        match self.fonts.get_mut(font.0).ok_or_else(|| unknown_font(font))? {
            FontEntry::Program(entry) => entry.shape_vertical(text, kern),
            FontEntry::Type3(_) => Err(type3_has_no("vertical writing mode")),
        }
    }

    /// Height of vertical `text` at `size` in text space units, without
    /// marking glyphs.
    pub fn measure_vertical(&self, font: FontId, text: &str, size: f64) -> Result<f64> {
        match self.font_entry(font)? {
            FontEntry::Program(entry) => Ok(entry.measure_vertical(text, self.kerning)? * size / 1000.0),
            FontEntry::Type3(_) => Err(type3_has_no("vertical writing mode")),
        }
    }

    /// Width of `text` at `size` in text space units, without marking glyphs.
    /// Returns an error for characters the font does not cover.
    pub fn measure(&self, font: FontId, text: &str, size: f64) -> Result<f64> {
        let f = match self.font_entry(font)? {
            FontEntry::Program(entry) => entry,
            FontEntry::Type3(entry) => return Ok(entry.shape(text)?.width(size)),
        };
        Ok(f.measure(text, self.kerning)? * size / 1000.0)
    }

    /// Embeds an image as an image XObject (8.9.5), with its soft mask
    /// (11.6.5.2) if it has alpha. Returns the XObject to register in a
    /// page's resources.
    ///
    /// If the image has an ICC profile, its colours are given in that colour
    /// space. A profile that does not fit the image or the standard is an
    /// error; [`ImageSource::without_icc_profile`] removes it. Other
    /// statements of PNG files about their colours (code points, sRGB, gamma
    /// and primaries) become a profile.
    ///
    /// [`ImageSource::without_icc_profile`]: crate::ImageSource::without_icc_profile
    pub fn add_image(&mut self, image: &ImageSource) -> Result<ObjectId> {
        self.add_image_with(image, &ImageOptions::default())
    }

    /// Embeds an image with more control over how it is painted.
    ///
    /// ```
    /// use telchar_document::{AlternateImage, DocumentBuilder, ImageOptions, ImageSource};
    /// use telchar_images::{ColorSpace, Image};
    ///
    /// # fn main() -> telchar_syntax::Result<()> {
    /// let mut doc = DocumentBuilder::new();
    /// let fine = ImageSource::Raw(Image::new(4, 1, ColorSpace::Gray, 8, vec![0, 80, 160, 240])?);
    /// let coarse = ImageSource::Raw(Image::new(2, 1, ColorSpace::Gray, 8, vec![40, 200])?);
    /// let fine = doc.add_image(&fine)?;
    /// // Smooth on the screen, and with all details on paper.
    /// let image = doc.add_image_with(
    ///     &coarse,
    ///     &ImageOptions {
    ///         interpolate: true,
    ///         alternates: vec![AlternateImage::for_printing(fine)],
    ///         ..ImageOptions::default()
    ///     },
    /// )?;
    /// # let _ = image;
    /// # Ok(())
    /// # }
    /// ```
    pub fn add_image_with(&mut self, image: &ImageSource, options: &ImageOptions) -> Result<ObjectId> {
        let bad = |m: &str| Error::new(ErrorKind::InvalidContent, m);
        if options.mask.is_some() && image.is_transparent() {
            return Err(bad(
                "the image has transparent parts already; it cannot have an explicit mask as well (Table 87)",
            ));
        }
        if options.mask.is_some_and(|mask| !crate::image::is_stencil(self.object(mask))) {
            return Err(bad("an explicit mask shall be a stencil mask (8.9.6.3)"));
        }
        let embedded = if options.space.is_none() { image.embedded_space()? } else { None };
        let space = options.space.as_ref().or(embedded.as_ref());
        let ranges = match space {
            Some(space) => space.ranges(),
            None => vec![[0.0, 1.0]; image.color_components()],
        };
        let samples = space.map(|space| crate::image::sample_space(image, space)).transpose()?;
        if matches!(image, ImageSource::Jpeg2000 { info, .. } if !info.color_spaces.is_empty())
            && space.is_none()
            && options.decode.is_some()
        {
            return Err(bad(
                "Decode has no effect on JPEG 2000 data without a colour space of the document (Table 87)",
            ));
        }
        let matte = options.matte(image, &ranges)?;
        let decode = options.decode.as_ref();
        let decode = decode.map(|d| crate::image::decode_array(d, image.sample_components())).transpose()?;
        let soft_mask = options.soft_mask_stream(image, self.compress)?;
        let alternates = self.alternates(&options.alternates)?;
        let space = samples.map(|space| self.color_space_object(&space)).transpose()?;

        let compress = self.compress;
        let writer = &mut self.writer;
        let mut mask = soft_mask.map(|mask| writer.add(mask));
        let mut stream = crate::image::image_streams(image, space, compress, |smask| {
            let id = writer.add(smask);
            mask = Some(id);
            id
        })?;
        self.set_jbig2_globals(image, &mut stream.dict);
        if let Some(id) = mask {
            stream.dict.set("SMask", id);
            let dict = self.object_dictionary(id)?;
            if let Some(matte) = matte {
                dict.set("Matte", matte);
            }
            if options.interpolate {
                dict.set("Interpolate", true);
            }
        }
        if let Some(mask) = options.mask {
            stream.dict.set("Mask", mask);
        }
        if let Some(decode) = decode {
            stream.dict.set("Decode", decode);
        }
        // An intent in the file belongs to the colours in the file.
        let stated = if options.space.is_none() { image.stated_intent() } else { None };
        if let Some(intent) = options.intent.or(stated) {
            stream.dict.set("Intent", Object::name(intent.name()));
        }
        if options.interpolate {
            stream.dict.set("Interpolate", true);
        }
        if let Some(alternates) = alternates {
            stream.dict.set("Alternates", alternates);
        }
        Ok(self.writer.add(stream))
    }

    /// The parameters of JBIG2Decode (Table 12); equal segments are written
    /// once.
    fn set_jbig2_globals(&mut self, image: &ImageSource, dict: &mut Dictionary) {
        let ImageSource::Jbig2(Jbig2Image { globals: Some(globals), .. }) = image else { return };
        let known = self.jbig2_globals.iter().find(|(data, _)| data == globals).map(|(_, id)| *id);
        let id = known.unwrap_or_else(|| {
            let id = self.writer.add(Stream::new(Dictionary::new(), globals.clone()));
            self.jbig2_globals.push((globals.clone(), id));
            id
        });
        dict.set("DecodeParms", Dictionary::new().with("JBIG2Globals", id));
    }

    /// The entry `Alternates` (Table 89).
    fn alternates(&self, alternates: &[AlternateImage]) -> Result<Option<Object>> {
        let bad = |m: &str| Err(Error::new(ErrorKind::InvalidContent, m));
        if alternates.iter().filter(|a| a.for_printing).count() > 1 {
            return bad("at most one version of an image is for printing (Table 89)");
        }
        let mut out = Vec::new();
        for alternate in alternates {
            let object = self.object(alternate.image);
            if !crate::image::is_image(object) {
                return bad("another version of an image shall be an image (Table 89)");
            }
            if object.and_then(IndirectBody::dictionary).is_some_and(|d| d.contains_key("Alternates")) {
                return bad("a version of an image shall not have versions itself (Table 87)");
            }
            let mut dict = Dictionary::new().with("Image", alternate.image);
            if alternate.for_printing {
                dict.set("DefaultForPrinting", true);
            }
            if let Some(content) = alternate.visibility {
                dict.set("OC", content.0);
            }
            out.push(dict.into());
        }
        Ok((!out.is_empty()).then_some(Object::Array(out)))
    }

    /// Embeds a stencil mask (8.9.6.2). Painted like an image, it applies
    /// the current non-stroking colour or pattern through the mask.
    pub fn add_stencil_mask(&mut self, mask: &StencilMask) -> Result<ObjectId> {
        self.add_stencil_mask_with(mask, false, &[])
    }

    /// Embeds a stencil mask that can ask for smooth edges when it is
    /// enlarged (8.9.5.3) and can have other versions (8.9.5.4).
    pub fn add_stencil_mask_with(
        &mut self,
        mask: &StencilMask,
        interpolate: bool,
        alternates: &[AlternateImage],
    ) -> Result<ObjectId> {
        let mut stream = crate::image::stencil_stream(mask, self.compress)?;
        if interpolate {
            stream.dict.set("Interpolate", true);
        }
        if let Some(alternates) = self.alternates(alternates)? {
            stream.dict.set("Alternates", alternates);
        }
        Ok(self.writer.add(stream))
    }

    /// Embeds facsimile, JBIG2 or JPEG 2000 data as a stencil mask (8.9.6.2), which
    /// paints the black pixels in the current colour and leaves the others
    /// transparent: for scanned text, also over a photograph. Few readers can
    /// do that with JPEG 2000 data.
    pub fn add_stencil_image(&mut self, image: &ImageSource, interpolate: bool) -> Result<ObjectId> {
        let mut stream = crate::image::stencil_image_stream(image)?;
        self.set_jbig2_globals(image, &mut stream.dict);
        if interpolate {
            stream.dict.set("Interpolate", true);
        }
        Ok(self.writer.add(stream))
    }

    /// Embeds an image that is only painted where `mask` is (8.9.6.3). The
    /// mask comes from [`DocumentBuilder::add_stencil_mask`], covers the
    /// whole image and may have another resolution. Its `painted` samples
    /// show the image. `space` is the colour space of the samples as for
    /// [`DocumentBuilder::add_image_in`], if it is not the one of the image.
    ///
    /// Images with alpha or a colour key have a mask already and are errors.
    pub fn add_masked_image(
        &mut self,
        image: &ImageSource,
        space: Option<&ColorSpace>,
        mask: ObjectId,
    ) -> Result<ObjectId> {
        self.add_image_with(image, &ImageOptions { space: space.cloned(), mask: Some(mask), ..ImageOptions::default() })
    }

    /// Embeds an image whose samples are colours of `space`, for example an
    /// RGB image with an ICC profile or a gray image as tints of a spot
    /// colour. The space shall have as many components as the image; for a
    /// palette image it replaces the palette's base space.
    pub fn add_image_in(&mut self, image: &ImageSource, space: &ColorSpace) -> Result<ObjectId> {
        self.add_image_with(image, &ImageOptions { space: Some(space.clone()), ..ImageOptions::default() })
    }

    /// Writes a colour space (8.6); equal colour spaces are written once.
    /// Register it with [`Resources::add_color_space`] to paint with it.
    pub fn add_color_space(&mut self, space: &ColorSpace) -> Result<EmbeddedColorSpace> {
        Ok(EmbeddedColorSpace { object: self.color_space_object(space)?, space: space.clone() })
    }

    /// The name of a device space or a reference to any other space.
    pub(crate) fn color_space_object(&mut self, space: &ColorSpace) -> Result<Object> {
        if let Some((_, id)) = self.color_spaces.iter().find(|(s, _)| s == space) {
            return Ok((*id).into());
        }
        let object = space.write(self)?;
        if matches!(object, Object::Name(_)) {
            return Ok(object);
        }
        let id = self.writer.add(object);
        self.color_spaces.push((space.clone(), id));
        Ok(id.into())
    }

    /// The profile stream (Table 65); equal profiles are written once.
    pub(crate) fn icc_stream(&mut self, profile: &IccProfile) -> Result<ObjectId> {
        if let Some((_, id)) = self.profiles.iter().find(|(p, _)| p == profile) {
            return Ok(*id);
        }
        let mut dict = Dictionary::new().with("N", profile.components());
        if profile.color_space() == IccColorSpace::Lab {
            dict.set("Range", Object::Array([0, 100, -128, 127, -128, 127].map(Object::Integer).to_vec()));
        }
        if let Some(alternate) = profile.alternate() {
            dict.set("Alternate", self.color_space_object(alternate)?);
        }
        if let Some(xmp) = profile.metadata() {
            let entries = Dictionary::new().with("Type", Object::name("Metadata")).with("Subtype", Object::name("XML"));
            dict.set("Metadata", self.writer.add(Stream::new(entries, xmp.into())));
        }
        let id = self.add_stream(dict, profile.data());
        self.profiles.push((profile.clone(), id));
        Ok(id)
    }

    /// Writes a function object (7.10), for example for a transfer function.
    /// Types 0 and 4 are returned as references to streams.
    pub fn add_function(&mut self, function: &Function) -> Result<Object> {
        function.write(self)
    }

    /// Adds an output intent to the document catalog (14.11.5).
    pub fn add_output_intent(&mut self, intent: &OutputIntent) -> Result<ObjectId> {
        let id = intent.write(self)?;
        self.output_intents.push(id);
        Ok(id)
    }

    /// Writes an output intent without adding it to the catalog, for
    /// [`PageBuilder::add_output_intent`].
    pub fn create_output_intent(&mut self, intent: &OutputIntent) -> Result<ObjectId> {
        intent.write(self)
    }

    /// Adds a graphics state parameter dictionary (8.4.5); register it on a
    /// page with [`ResourceKind::ExtGState`] and select it with `gs`.
    pub fn add_ext_gstate(&mut self, state: &crate::graphics::ExtGState) -> Result<ObjectId> {
        let dict = state.write(self)?;
        Ok(self.writer.add(dict))
    }

    /// Adds a shading (8.7.4.3) for use with `sh`.
    pub fn add_shading(&mut self, shading: &crate::shading::Shading) -> Result<ObjectId> {
        shading.write(self)
    }

    /// Adds a tiling pattern (8.7.3) for use as a fill or stroke colour.
    pub fn add_tiling_pattern(&mut self, pattern: crate::pattern::TilingPattern) -> Result<ObjectId> {
        pattern.write(self)
    }

    /// Adds a shading pattern (PatternType 2, 8.7.4) for use as a fill or
    /// stroke colour.
    pub fn add_shading_pattern(
        &mut self,
        shading: &crate::shading::Shading,
        matrix: Option<Matrix>,
    ) -> Result<ObjectId> {
        self.add_shading_pattern_with_state(shading, matrix, &crate::graphics::ExtGState::default())
    }

    /// Adds a shading pattern that is painted with parameters of its own.
    ///
    /// Only those have an effect that apply to the operator `sh`, such as the
    /// rendering intent, the smoothness, overprinting and black point
    /// compensation. Blend mode, alpha and soft mask are those in effect
    /// where the pattern is used (11.6.7); they are errors here.
    pub fn add_shading_pattern_with_state(
        &mut self,
        shading: &crate::shading::Shading,
        matrix: Option<Matrix>,
        state: &crate::graphics::ExtGState,
    ) -> Result<ObjectId> {
        let mut d = Dictionary::new()
            .with("Type", Object::name("Pattern"))
            .with("PatternType", 2)
            .with("Shading", shading.write(self)?);
        if *state != crate::graphics::ExtGState::default() {
            let state = state.write(self)?;
            if let Some(key) = ["BM", "CA", "ca", "AIS", "SMask"].iter().find(|key| state.contains_key(key)) {
                let message =
                    format!("{key} has no effect in a shading pattern; set it where the pattern is used (11.6.7)");
                return Err(Error::new(ErrorKind::InvalidContent, message));
            }
            d.set("ExtGState", state);
        }
        if let Some(m) = matrix {
            d.set("Matrix", numbers(&m.to_array()));
        }
        Ok(self.writer.add(d))
    }

    /// Adds a form XObject (8.10) and returns it for use with `Do`.
    pub fn add_form(&mut self, form: crate::graphics::FormBuilder) -> Result<ObjectId> {
        form.write(self)
    }

    /// Adds an arbitrary indirect object (image, font, annotation, ...).
    pub fn add_object(&mut self, body: impl Into<IndirectBody>) -> ObjectId {
        self.writer.add(body)
    }

    /// The dictionaries of the pages added so far.
    pub(crate) fn page_dictionaries(&self) -> impl Iterator<Item = &Dictionary> {
        self.pages.iter().map(|p| &p.dict)
    }

    /// The header version.
    #[must_use]
    pub fn version(&self) -> Version {
        self.writer.version()
    }

    /// A defined object.
    pub(crate) fn object(&self, id: ObjectId) -> Option<&IndirectBody> {
        self.writer.get(id)
    }

    pub(crate) fn object_mut(&mut self, id: ObjectId) -> Option<&mut IndirectBody> {
        self.writer.get_mut(id)
    }

    /// The dictionary of a defined dictionary or stream object.
    pub(crate) fn has_pages(&self) -> bool {
        !self.pages.is_empty() || !self.templates.is_empty()
    }

    pub(crate) fn object_dictionary(&mut self, id: ObjectId) -> Result<&mut Dictionary> {
        match self.writer.get_mut(id) {
            Some(IndirectBody::Object(Object::Dictionary(d))) => Ok(d),
            Some(IndirectBody::Stream(s)) => Ok(&mut s.dict),
            _ => Err(err(format!("object {id} is not a dictionary or stream of this document"))),
        }
    }

    /// Reserves an object number for a forward reference.
    pub fn reserve(&mut self) -> ObjectId {
        self.writer.reserve()
    }

    /// Defines a reserved object.
    pub fn set_object(&mut self, id: ObjectId, body: impl Into<IndirectBody>) -> Result<()> {
        self.writer.set(id, body)
    }

    /// Sets an additional catalog entry (for example `Lang`, `Metadata`).
    pub fn set_catalog_entry(&mut self, key: &'static str, value: impl Into<Object>) -> Result<()> {
        if matches!(key, "Type" | "Pages") {
            return Err(Error::new(
                ErrorKind::InvalidDocument,
                format!("catalog entry {key} is managed by the builder"),
            ));
        }
        self.catalog.set(key, value);
        Ok(())
    }

    pub(crate) fn catalog_entry(&self, key: &str) -> Option<&Object> {
        self.catalog.get(key)
    }

    pub(crate) fn catalog_mut(&mut self) -> &mut Dictionary {
        &mut self.catalog
    }

    /// Sets the document metadata: an XMP metadata stream referenced from the
    /// catalog (14.3.2), the catalog `Lang` entry, and an information
    /// dictionary holding only CreationDate and ModDate (14.3.3), and before
    /// PDF 2.0 `Trapped`.
    ///
    /// Without this, the metadata only name Telchar as the producer, see
    /// [`DocumentBuilder::omit_producer`]. For files of
    /// [`DocumentBuilder::pdf_a`], [`DocumentBuilder::pdf_ua1`] and
    /// [`DocumentBuilder::pdf_ua2`], the identification is added, and PDF/A-4
    /// has no information dictionary. Metadata that were set before are
    /// replaced.
    pub fn set_metadata(&mut self, metadata: &crate::metadata::Metadata) -> Result<()> {
        if let Some(language) = &metadata.language {
            crate::language::require_identifier(language)?;
        }
        let stated = metadata;
        let with_invoice = self.invoice.as_ref().map(|invoice| invoice.identified(metadata)).transpose()?;
        let metadata = with_invoice.as_ref().unwrap_or(metadata);
        let accessible = self.pdfua.map(|part| crate::pdfua::identified(metadata, part)).transpose()?;
        let metadata = accessible.as_ref().unwrap_or(metadata);
        let identified = self.pdfa.map(|level| crate::pdfa::identified(metadata, level)).transpose()?;
        let metadata = identified.as_ref().unwrap_or(metadata);
        // The metadata stream stays unfiltered so that tools that do not
        // understand PDF can still find the XMP packet.
        let stream = Stream::new(crate::metadata_reader::stream_entries(), metadata.to_xmp().into_bytes());
        let id = match &self.metadata {
            Some((id, _)) => {
                self.writer.set(*id, stream)?;
                *id
            }
            None => self.writer.add(stream),
        };
        let before = self.metadata.replace((id, stated.clone())).and_then(|(_, before)| before.lang());
        self.catalog.set("Metadata", id);
        if let Some(lang) = metadata.lang() {
            self.catalog.set("Lang", lang);
        } else if before.is_some() && self.catalog.get("Lang") == before.as_ref() {
            self.catalog.remove(b"Lang");
        }
        let mut info = metadata.info_dictionary();
        if let Some(trapped) = metadata.trapped
            && self.version() < Version::PDF_2_0
        {
            info.get_or_insert_default().set("Trapped", Object::name(trapped.name()));
        }
        let info = info.filter(|_| self.pdfa.is_none_or(|level| level.is_old()));
        if let Some(old) = self.metadata_info.take() {
            self.writer.set(old, Object::Null)?;
            self.info = self.info.filter(|id| *id != old);
        }
        if let Some(info) = info {
            self.set_info(info);
            self.metadata_info = self.info;
        }
        Ok(())
    }

    /// Leaves out the name of the producer, which documents without other
    /// metadata have otherwise.
    pub fn omit_producer(&mut self) {
        self.no_producer = true;
    }

    /// Names Telchar as the producer if the document has neither metadata
    /// nor an information dictionary.
    fn write_producer(&mut self) -> Result<()> {
        if self.no_producer || self.info.is_some() || self.catalog.contains_key("Metadata") {
            return Ok(());
        }
        if self.version() < (Version { major: 1, minor: 4 }) {
            // Metadata streams are newer (14.3.2).
            let producer = telchar_syntax::encode_text_string(crate::metadata::PRODUCER);
            self.set_info(Dictionary::new().with("Producer", Object::String(producer)));
            return Ok(());
        }
        self.set_metadata(&crate::metadata::Metadata::default())
    }

    /// Sets the (deprecated in PDF 2.0, 14.3.3) document information dictionary.
    pub fn set_info(&mut self, info: Dictionary) {
        self.info = Some(self.writer.add(info));
    }

    /// Number of pages added.
    #[must_use]
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Finishes `page` and appends it. Returns the page index.
    pub fn add_page(&mut self, page: PageBuilder) -> Result<usize> {
        self.assign_widgets(&page.widgets(), None)?;
        let page = self.finish_page(page)?;
        self.pages.push(page);
        Ok(self.pages.len() - 1)
    }

    pub(crate) fn template_count(&self) -> usize {
        self.templates.len()
    }

    pub(crate) fn finish_template(&mut self, page: PageBuilder) -> Result<()> {
        self.assign_widgets(&page.widgets(), Some(self.templates.len()))?;
        let mut page = self.finish_page(page)?;
        page.dict.set("Type", Object::name("Template"));
        self.templates.push(page);
        Ok(())
    }

    fn finish_page(&mut self, page: PageBuilder) -> Result<FinishedPage> {
        if !page.media_box.is_finite() || page.media_box.width() <= 0.0 || page.media_box.height() <= 0.0 {
            return Err(Error::new(ErrorKind::InvalidDocument, "MediaBox shall have a positive width and height"));
        }
        if page.rotate % 90 != 0 {
            return Err(Error::new(ErrorKind::InvalidDocument, "Rotate shall be a multiple of 90 (Table 31)"));
        }
        let data = page.content.finish()?;
        let mut dict =
            Dictionary::new().with("Type", Object::name("Page")).with("MediaBox", page.media_box.to_object());
        self.write_page_view(&page.view, page.media_box, &mut dict)?;
        if page.rotate != 0 {
            dict.set("Rotate", page.rotate);
        }
        // Resources is required; an empty dictionary when none are used (Table 31).
        dict.set("Resources", page.resources.to_dictionary());
        if !data.is_empty() {
            let contents = self.add_stream(Dictionary::new(), &data);
            dict.set("Contents", contents);
        }
        if let Some(group) = &page.group {
            dict.set("Group", group.write(self, true)?);
        }
        if !page.output_intents.is_empty() {
            if self.writer.version() < Version::PDF_2_0 {
                return Err(err("output intents of a page require PDF 2.0 (Table 31)"));
            }
            dict.set("OutputIntents", Object::Array(page.output_intents.iter().map(|&i| i.into()).collect()));
        }
        if !page.files.is_empty() {
            dict.set("AF", self.associations(&page.files)?);
        }
        if let Some(xmp) = &page.metadata {
            dict.set("Metadata", self.add_metadata_stream(xmp)?);
        }
        crate::page_piece::write_page(&page.pieces, page.last_modified, &mut dict)?;
        for (k, v) in page.extra.iter() {
            if dict.get_bytes(k.as_bytes()).is_some() {
                return Err(err(format!("the page entry {} is set twice", String::from_utf8_lossy(k.as_bytes()))));
            }
            dict.insert(k.clone(), v.clone());
        }
        Ok(FinishedPage { dict, links: page.links, tags: page.tags, view: page.view })
    }

    /// Writes the document, which shall have at least one page.
    pub fn finish(self) -> Result<Vec<u8>> {
        let (pdfx, pdfa, pdfua, has_invoice) = (self.pdfx, self.pdfa, self.pdfua, self.invoice.is_some());
        let mut bytes = self.write_file()?;
        if pdfx {
            bytes = crate::pdfx::complete(bytes)?;
        }
        if let Some(level) = pdfa {
            crate::pdfa::require(&bytes, level)?;
        }
        if let Some(part) = pdfua {
            crate::pdfua::require(&bytes, part)?;
        }
        if has_invoice {
            crate::invoice::require(&bytes)?;
        }
        Ok(bytes)
    }

    fn write_file(mut self) -> Result<Vec<u8>> {
        if self.pages.is_empty() {
            return Err(err("a document shall have at least one page (Table 30, with errata)"));
        }
        let page_ids: Vec<ObjectId> = (0..self.pages.len()).map(|_| self.writer.reserve()).collect();
        let template_ids: Vec<ObjectId> = self.templates.iter().map(|_| self.writer.reserve()).collect();
        let resolved = self.resolve_structure()?;
        // Templates are written like the pages up to their annotations.
        self.pages.append(&mut self.templates);
        let all_ids = [page_ids.as_slice(), &template_ids].concat();
        let mut annotations = std::collections::BTreeSet::new();
        for (annotation, _) in self.pages.iter().flat_map(|p| &p.links) {
            if let PageAnnotation::Ready(id, _) = annotation
                && !annotations.insert(*id)
            {
                return Err(err("a copy of a page has the same annotations, which can only be on one page (12.5.2)"));
            }
        }
        if self.annotations.iter().any(|id| !annotations.contains(id)) {
            return Err(err("a page with an annotation was not added to the document"));
        }
        let known = self.known(annotations, self.form.names());
        let targets = Targets { pages: &page_ids, structure: &resolved, known: &known };
        self.number_fields();
        for (index, &id) in all_ids.iter().enumerate() {
            let view = std::mem::take(&mut self.pages[index].view);
            let mut dict = std::mem::take(&mut self.pages[index].dict);
            self.write_page_actions(&view, id, targets, &mut dict)?;
            self.pages[index].dict = dict;
        }
        let structure_root = self.write_links(targets, &all_ids)?;
        for (page, id) in self.pages.split_off(page_ids.len()).into_iter().zip(&template_ids) {
            self.writer.set(*id, page.dict)?;
        }
        let mut catalog = Dictionary::new().with("Type", Object::name("Catalog"));
        for (page, part) in self.write_parts(targets, &mut catalog)?.into_iter().enumerate() {
            let dict = &mut self.pages[page].dict;
            if dict.contains_key("DPart") {
                return Err(err("the page entry DPart is set twice"));
            }
            dict.set("DPart", part);
        }
        for (page, dictionary) in self.separation_dictionaries(&page_ids) {
            let dict = &mut self.pages[page].dict;
            if dict.contains_key("SeparationInfo") {
                return Err(err("the page entry SeparationInfo is set twice"));
            }
            dict.set("SeparationInfo", dictionary);
        }
        let scripts: std::collections::BTreeSet<Vec<u8>> = self.view.scripts.keys().cloned().collect();
        self.write_requirements(&mut catalog, &|name| scripts.contains(name))?;
        self.write_collection(&mut catalog)?;
        catalog.set("Pages", self.build_page_tree(&page_ids)?);
        if let Some(root) = structure_root {
            // 14.8.1: tagged PDF requires Marked true.
            let mut info = Dictionary::new().with("Marked", true);
            if self.structure.has_user_properties() {
                info.set("UserProperties", true);
            }
            catalog.set("MarkInfo", info);
            catalog.set("StructTreeRoot", root);
        }
        self.write_navigation(targets, &template_ids, &mut catalog)?;
        self.write_view(targets, &mut catalog)?;
        for key in [
            "Outlines",
            "PageLabels",
            "PageMode",
            "PageLayout",
            "ViewerPreferences",
            "OpenAction",
            "AA",
            "URI",
            "Threads",
            "DPartRoot",
            "Requirements",
            "Collection",
        ] {
            if catalog.contains_key(key) && self.catalog.contains_key(key) {
                return Err(err(format!("the catalog entry {key} is set twice")));
            }
        }
        if let Some(properties) = self.layers.write(self.pdfa.is_some())? {
            if self.catalog.contains_key("OCProperties") {
                return Err(err("OCProperties is managed by the builder"));
            }
            catalog.set("OCProperties", properties);
        }
        if !self.files.document.is_empty() {
            if self.catalog.contains_key("AF") {
                return Err(err("AF is managed by the builder"));
            }
            catalog.set("AF", self.associations(&self.files.document)?);
        }
        if let Some(form) = self.write_form()? {
            if self.catalog.contains_key("AcroForm") {
                return Err(err("AcroForm is managed by the builder"));
            }
            catalog.set("AcroForm", self.writer.add(form));
        }
        if !self.output_intents.is_empty() {
            if self.catalog.contains_key("OutputIntents") {
                return Err(err("OutputIntents is managed by the builder"));
            }
            catalog.set("OutputIntents", Object::Array(self.output_intents.iter().map(|&i| i.into()).collect()));
        }
        self.write_producer()?;
        for (k, v) in self.catalog.iter() {
            catalog.insert(k.clone(), v.clone());
        }
        let root = self.writer.add(catalog);
        self.write_fonts()?;
        self.writer.write(&TrailerInfo { root, info: self.info })
    }

    /// A page as a document of its own that exists only in memory, with the
    /// fonts, images, colour spaces and layers of this one, for example to
    /// draw it. Nothing is written or copied, and this document stays as it
    /// is. Annotations and form fields are there with their appearances, but
    /// without actions. Tags and everything else that cannot be seen are
    /// missing. Fonts with a font program are only in
    /// [`Document::unwritten_font`].
    pub fn unwritten_page(&self, page: &PageBuilder) -> Result<Document<'_>> {
        let mut copy = self.addition();
        copy.layers = self.layers.clone();
        let mut fonts = BTreeMap::new();
        for font in &self.fonts {
            match font {
                FontEntry::Program(font) => {
                    fonts.extend(self.drawn_font(font)?.iter().cloned());
                    if let Some(colors) = &font.color {
                        colors.write(&mut copy, &font.font)?;
                    }
                }
                FontEntry::Type3(font) => font.clone().write(&mut copy)?,
            }
        }
        for font in self.form.fonts.iter().filter(|font| font.simple.is_some()) {
            if font.drawn.get().is_none() {
                let mut addition = self.addition();
                font.write(&mut addition, &mut Vec::new())?;
                for (_, drawn) in self.read_fonts(addition, [font.id])? {
                    font.drawn.get_or_init(|| drawn);
                }
            }
            fonts.extend(font.drawn.get().map(|drawn| (font.id, Arc::clone(drawn))));
        }
        let data = page.content.clone().finish()?;
        let contents = copy.add_stream(Dictionary::new(), &data);
        let mut dict = Dictionary::new()
            .with("Type", Object::name("Page"))
            .with("MediaBox", page.media_box.to_object())
            .with("Rotate", page.rotate)
            .with("Resources", page.resources.to_dictionary())
            .with("Contents", contents);
        page.view.write_boxes(&mut dict)?;
        let annotations = self.unwritten_annotations(page, &mut copy)?;
        if !annotations.is_empty() {
            dict.set("Annots", Object::Array(annotations));
        }
        if !page.output_intents.is_empty() {
            dict.set("OutputIntents", Object::Array(page.output_intents.iter().map(|&i| i.into()).collect()));
        }
        if let Some(group) = &page.group {
            dict.set("Group", group.write(&mut copy, true)?);
        }
        let (tree, id) = (copy.writer.reserve(), copy.writer.add(dict.clone()));
        copy.writer.set(id, dict.with("Parent", tree))?;
        let kids = Object::Array(vec![id.into()]);
        copy.writer
            .set(tree, Dictionary::new().with("Type", Object::name("Pages")).with("Kids", kids).with("Count", 1))?;
        let mut catalog = Dictionary::new().with("Type", Object::name("Catalog")).with("Pages", tree);
        if let Some(properties) = copy.layers.write(copy.pdfa.is_some())? {
            catalog.set("OCProperties", properties);
        }
        if !self.output_intents.is_empty() {
            catalog.set("OutputIntents", Object::Array(self.output_intents.iter().map(|&i| i.into()).collect()));
        }
        let root = copy.writer.add(catalog);
        Ok(Document::from_file(PdfFile::from_writers(&self.writer, copy.writer, root)?)?.with_fonts(fonts))
    }

    /// What can be seen of the annotations of a page. New objects go into
    /// `copy`.
    fn unwritten_annotations(&self, page: &PageBuilder, copy: &mut Self) -> Result<Vec<Object>> {
        let mut out = Vec::with_capacity(page.links.len());
        for (annotation, _) in &page.links {
            out.push(match annotation {
                PageAnnotation::Link(link) => {
                    let mut dict = Dictionary::new()
                        .with("Type", Object::name("Annot"))
                        .with("Subtype", Object::name("Link"))
                        .with("Rect", link.rect.to_object())
                        .with("Border", Object::Array(vec![0.into(), 0.into(), 0.into()]));
                    if let Some(visibility) = link.visibility {
                        dict.set("OC", visibility.0);
                    }
                    if let Some(normal) = copy.link_look(link, &mut dict)? {
                        dict.set("AP", Dictionary::new().with("N", normal));
                    }
                    dict
                }
                PageAnnotation::File(file) => {
                    let icon = match self.known_icon(file.icon) {
                        Some(icon) => icon,
                        None => file.icon.form().write(copy)?,
                    };
                    self.file_look(file, icon)?
                }
                PageAnnotation::Ready(_, dict) => dict.clone(),
                PageAnnotation::Widget(widget) => self.widget_look(*widget)?,
            });
        }
        // Like in the file, comments on 3D views come last.
        out.sort_by_key(|dict| crate::artwork::is_view_comment(None, dict));
        Ok(out.into_iter().map(|dict| copy.writer.add(dict).into()).collect())
    }

    /// Copies `object` and everything it refers to into an update of an
    /// existing file, with new object numbers, and returns the new
    /// identifier. Pages of this builder are not written.
    ///
    /// This is the way to add text with embedded fonts, images and other
    /// content to an existing file: create it here, for example as a form
    /// XObject, and refer to it in the update.
    pub fn copy_to_update(self, object: ObjectId, update: &mut IncrementalUpdate<'_, '_>) -> Result<ObjectId> {
        let ids = self.copy_all(&[object], &std::collections::BTreeMap::new(), update)?;
        ids.first().copied().ok_or_else(|| err("nothing was copied"))
    }

    /// Copies several objects. `existing` maps reserved identifiers of this
    /// builder to objects that are in the updated file already, and get a
    /// new value if they have one in the builder.
    pub(crate) fn copy_all(
        mut self,
        roots: &[ObjectId],
        existing: &std::collections::BTreeMap<ObjectId, ObjectId>,
        update: &mut IncrementalUpdate<'_, '_>,
    ) -> Result<Vec<ObjectId>> {
        if !self.layers.is_empty() {
            return Err(err("layers cannot be copied to another document, which has its own (8.11.4.2)"));
        }
        self.write_fonts()?;
        if !self.structure.is_empty() {
            return Err(err("structure elements cannot be copied to another document"));
        }
        // Placeholders need a body.
        let mut changed = std::collections::BTreeSet::new();
        for &id in existing.keys() {
            if self.writer.get(id).is_some() {
                changed.insert(id);
            } else {
                self.writer.set(id, Object::Null)?;
            }
        }
        let mut objects = self.writer.into_objects()?;
        let mut numbers = existing.clone();
        let mut pending = roots.to_vec();
        pending.extend(&changed);
        let mut copied = Vec::new();
        while let Some(id) = pending.pop() {
            if numbers.contains_key(&id) && !changed.contains(&id) {
                continue;
            }
            let Some(body) = objects.remove(&id.number) else {
                if numbers.contains_key(&id) {
                    continue;
                }
                return Err(err(format!("object {id} does not exist")));
            };
            numbers.entry(id).or_insert_with(|| update.allocate());
            match &body {
                IndirectBody::Object(o) => references(o, &mut pending),
                IndirectBody::Stream(s) => s.dict.iter().for_each(|(_, o)| references(o, &mut pending)),
            }
            copied.push((id, body));
        }
        for (id, mut body) in copied {
            match &mut body {
                IndirectBody::Object(o) => renumber(o, &numbers),
                IndirectBody::Stream(s) => s.dict.iter_mut().for_each(|(_, o)| renumber(o, &numbers)),
            }
            update.set(numbers[&id], body)?;
        }
        Ok(roots.iter().map(|id| numbers[id]).collect())
    }

    /// Validates the logical structure and assigns its object numbers.
    fn resolve_structure(&mut self) -> Result<Resolved> {
        if self.structure.is_empty() {
            if !self.structure.has_root_entries() {
                return Ok(Resolved::default());
            }
            return Err(err("attribute classes, files and lexicons of the structure need structure elements"));
        }
        if self.writer.version() < (Version { major: 1, minor: 4 }) {
            return Err(err("tagged PDF requires PDF 1.4 (14.8)"));
        }
        if self.catalog.contains_key("StructTreeRoot") || self.catalog.contains_key("MarkInfo") {
            return Err(err("StructTreeRoot and MarkInfo are managed by the builder"));
        }
        self.structure.files().try_for_each(|f| self.check_association(f))?;
        self.structure.lexicons().try_for_each(|f| self.file(f).map(drop))?;
        let forms = self.tagged_form_pages()?;
        let tags: Vec<&PageTags> = self.pages.iter().map(|p| &p.tags).collect();
        self.structure.resolve(&mut self.writer, &tags, forms)
    }

    /// What actions can refer to.
    pub(crate) fn known(&self, annotations: std::collections::BTreeSet<ObjectId>, fields: Vec<String>) -> Known {
        Known {
            annotations,
            fields,
            files: self.known_files(),
            layers: self.layers.ids().collect(),
            articles: self.view.articles(),
            parts: self.parts.known(),
            scripts: self.view.script_streams.clone(),
            renditions: self.media.renditions.clone(),
            screens: self.media.actions.keys().copied().collect(),
            views: self.artwork.views().chain(self.rich_media.views()).map(|(id, v)| (id, v.clone())).collect(),
            instances: self.rich_media.instances().map(|(id, i)| (id, i.clone())).collect(),
            is_pdf_2: self.version() >= Version::PDF_2_0,
        }
    }

    /// `A` and `AA` of a screen annotation.
    pub(crate) fn write_annotation_actions(
        &self,
        annotation: ObjectId,
        targets: Targets<'_>,
        dict: &mut Dictionary,
    ) -> Result<()> {
        let Some(actions) = self.media.actions.get(&annotation) else { return Ok(()) };
        if let Some(action) = &actions.activate {
            dict.set("A", action.write(targets)?);
        }
        if !actions.events.is_empty() {
            let events = actions.events.iter().map(|(event, action)| (event.key(), action));
            dict.set("AA", crate::action::additional_actions(events, targets)?);
        }
        Ok(())
    }

    /// Writes each page's link annotations, assigns the parent tree keys
    /// (14.7.5.4) and writes the structure tree, if there is one.
    fn write_links(&mut self, targets: Targets<'_>, ids: &[ObjectId]) -> Result<Option<ObjectId>> {
        let tagged = !self.structure.is_empty();
        let mut next_key = 0i64;
        let mut key = || {
            next_key += 1;
            next_key - 1
        };
        let mut placed = Vec::with_capacity(self.pages.len());
        let mut pages = std::mem::take(&mut self.pages);
        for (page, &id) in pages.iter_mut().zip(ids) {
            let page_key = (!page.tags.mcids.is_empty()).then(&mut key);
            if let Some(k) = page_key {
                page.dict.set("StructParents", k);
            }
            let mut links = Vec::with_capacity(page.links.len());
            for (link, in_structure) in &page.links {
                let link_key = in_structure.then(&mut key);
                let mut d = match link {
                    PageAnnotation::Link(link) => self.write_link(link, id, targets)?,
                    PageAnnotation::File(file) => self.file_annotation(file, None)?.with("P", id),
                    PageAnnotation::Ready(annotation, dict) => {
                        let mut dict = dict.clone().with("P", id);
                        self.write_annotation_actions(*annotation, targets, &mut dict)?;
                        if let Some(k) = link_key {
                            dict.set("StructParent", k);
                        }
                        self.writer.set(*annotation, dict)?;
                        links.push((*annotation, link_key));
                        continue;
                    }
                    PageAnnotation::Widget(widget) => {
                        links.push((self.write_widget(*widget, id, link_key, targets)?, link_key));
                        continue;
                    }
                };
                if let Some(k) = link_key {
                    d.set("StructParent", k);
                }
                links.push((self.writer.add(d), link_key));
            }
            let mut annotations: Vec<ObjectId> = links.iter().map(|(a, _)| *a).collect();
            let comments: std::collections::BTreeSet<ObjectId> = page
                .links
                .iter()
                .filter_map(|(link, _)| match link {
                    PageAnnotation::Ready(id, dict) if crate::artwork::is_view_comment(None, dict) => Some(*id),
                    _ => None,
                })
                .collect();
            annotations.sort_by_key(|id| comments.contains(id));
            let annotations: Vec<Object> = annotations.into_iter().map(Object::from).collect();
            if !annotations.is_empty() {
                page.dict.set("Annots", Object::Array(annotations));
                // Structure order for keyboard navigation (Table 31).
                if tagged && !page.dict.contains_key("Tabs") {
                    page.dict.set("Tabs", Object::name("S"));
                }
            }
            placed.push((page_key, links));
        }
        self.pages = pages;
        if !tagged {
            return Ok(None);
        }
        let mut form_keys = std::collections::BTreeMap::new();
        for &form in targets.structure.forms.keys() {
            let k = key();
            self.object_dictionary(form)?.set("StructParents", k);
            form_keys.insert(form, k);
        }
        let refs: Vec<PageRef<'_>> = placed
            .into_iter()
            .zip(&self.pages)
            .zip(targets.pages)
            .map(|(((key, links), page), &id)| PageRef { id, tags: &page.tags, links, key })
            .collect();
        self.structure.write(&mut self.writer, targets.structure, &refs, &form_keys).map(Some)
    }

    /// Adds a structure element (14.7.2) as the last child of `parent`, or
    /// of the structure tree root. The document becomes a tagged PDF; the
    /// only element without parent shall be a `Document` (Annex L).
    ///
    /// The whole structure is checked against the nesting rules of Annex L
    /// and ISO/TS 32005 when the document is finished.
    ///
    /// Files before PDF 2.0 have no structure namespaces. There, types that
    /// PDF 2.0 introduced are mapped to the nearest older one, for example
    /// `Title` to `P`, and what cannot be expressed is an error.
    pub fn add_element(&mut self, parent: Option<ElementId>, element: impl Into<Element>) -> Result<ElementId> {
        self.structure.add(parent, element.into())
    }

    /// Changes an element, for example to add references to later elements.
    pub fn element_mut(&mut self, element: ElementId) -> Result<&mut Element> {
        self.structure.element_mut(element)
    }

    /// Defines a class of attributes (14.7.6.2) that elements get with
    /// [`Element::with_class`]. Attributes of the element itself take
    /// precedence over those of its classes.
    pub fn add_attribute_class(&mut self, name: impl Into<String>, attributes: Vec<Attributes>) -> Result<()> {
        self.structure.add_class(name.into(), attributes)
    }

    /// Adds a file with the pronunciation of words, in the Pronunciation
    /// Lexicon Specification format of the W3C (Table 354, 14.9.6). If there
    /// are several, the first one that has a word applies.
    pub fn add_pronunciation_lexicon(&mut self, lexicon: FileId) -> &mut Self {
        self.structure.add_lexicon(lexicon);
        self
    }

    /// Associates a file with the structure as a whole (Table 354, 14.13.6).
    pub fn associate_file_with_structure(&mut self, file: FileId) -> &mut Self {
        self.structure.associate(file);
        self
    }

    /// Declares a custom structure namespace (14.7.4); its types need a role
    /// mapping, except for MathML ([`crate::standard::NAMESPACE_MATHML`]),
    /// which requires PDF 2.0. Files before PDF 2.0 only have the types and
    /// their roles.
    pub fn add_namespace(&mut self, uri: &str) -> NamespaceId {
        self.structure.add_namespace(uri)
    }

    /// Maps a custom structure type to a standard type (14.8.6.2).
    pub fn map_role(&mut self, namespace: NamespaceId, name: &str, role: StandardType) -> Result<()> {
        self.structure.map_role(namespace, name, role)
    }

    /// Writes the outline, the name trees and `PageLabels`.
    fn write_navigation(
        &mut self,
        targets: Targets<'_>,
        templates: &[ObjectId],
        catalog: &mut Dictionary,
    ) -> Result<()> {
        if !self.outline.is_empty() {
            let items = std::mem::take(&mut self.outline);
            let writer = std::cell::RefCell::new(&mut self.writer);
            let mut reserve = || writer.borrow_mut().reserve();
            let mut set = |id: ObjectId, d: Dictionary| writer.borrow_mut().set(id, d);
            let root = crate::navigation::write_outline(&items, targets, &mut reserve, &mut set)?;
            catalog.set("Outlines", root);
        }
        let mut trees = self.write_names(targets.pages, templates)?;
        if !self.named_destinations.is_empty() {
            let mut entries = Vec::new();
            for (name, dest) in &self.named_destinations {
                // Values should be indirect (7.9.6); destinations are small, keep them direct.
                let value = match dest {
                    NamedDestination::Page(d) => d.to_object(targets.page(d.page)?),
                    NamedDestination::Element(element, view) => {
                        let mut d = Dictionary::new();
                        targets.structure_destination(&mut d, *element, *view)?;
                        d.into()
                    }
                };
                entries.push((Object::String(telchar_syntax::PdfString::literal(name.clone())), value));
            }
            let writer = &mut self.writer;
            let tree = crate::navigation::build_tree(entries, false, &mut |d| writer.add(d));
            trees.push(("Dests", self.writer.add(tree)));
        }
        if !self.files.attached.is_empty() {
            let files = std::mem::take(&mut self.files.attached);
            let key = |name: Vec<u8>| Object::String(telchar_syntax::PdfString::literal(name));
            let entries = files.into_iter().map(|(name, file)| (key(name), file.0.into())).collect();
            let writer = &mut self.writer;
            let tree = crate::navigation::build_tree(entries, false, &mut |d| writer.add(d));
            trees.push(("EmbeddedFiles", self.writer.add(tree)));
        }
        if !self.view.scripts.is_empty() {
            let script = |(name, script): (&Vec<u8>, &crate::action::EcmaScript)| {
                let action = crate::action::script_action(script, &self.view.script_streams)?;
                Ok((Object::String(telchar_syntax::PdfString::literal(name.clone())), action.into()))
            };
            let entries = self.view.scripts.iter().map(script).collect::<Result<_>>()?;
            let writer = &mut self.writer;
            let tree = crate::navigation::build_tree(entries, false, &mut |d| writer.add(d));
            trees.push(("JavaScript", self.writer.add(tree)));
        }
        if !trees.is_empty() {
            let mut names = match self.catalog.remove(b"Names") {
                None => Dictionary::new(),
                Some(Object::Dictionary(names)) => names,
                Some(_) => return Err(err("Names shall be a direct dictionary to be completed by the builder")),
            };
            for (key, tree) in trees {
                if names.contains_key(key) {
                    return Err(err(format!("{key} in Names is managed by the builder")));
                }
                names.set(key, tree);
            }
            catalog.set("Names", names);
        }
        if !self.page_labels.is_empty() {
            let mut labels = std::mem::take(&mut self.page_labels);
            labels.sort_by_key(|(i, _)| *i);
            if labels[0].0 != 0 {
                return Err(Error::new(ErrorKind::InvalidDocument, "page labels shall start at page index 0 (12.4.2)"));
            }
            if labels.windows(2).any(|w| w[0].0 == w[1].0)
                || labels.iter().any(|(i, _)| *i >= targets.pages.len().max(1))
            {
                return Err(Error::new(
                    ErrorKind::InvalidDocument,
                    "page label ranges shall be distinct existing pages",
                ));
            }
            let mut entries = Vec::new();
            for (i, label) in &labels {
                entries.push((Object::from(*i), Object::Dictionary(label.to_dictionary()?)));
            }
            let writer = &mut self.writer;
            let tree = crate::navigation::build_tree(entries, true, &mut |d| writer.add(d));
            catalog.set("PageLabels", self.writer.add(tree));
        }
        Ok(())
    }

    /// Sets the document outline (bookmarks, 12.3.3).
    pub fn set_outline(&mut self, items: Vec<OutlineItem>) {
        self.outline = items;
    }

    /// Defines a named destination (12.3.2.4) in the `Dests` name tree.
    pub fn add_named_destination(&mut self, name: &str, destination: Destination) {
        self.named_destinations.insert(name_key(name), NamedDestination::Page(destination));
    }

    /// Defines a named destination that leads to a structure element
    /// (12.3.2.3, 12.3.2.4).
    pub fn add_named_element(&mut self, name: &str, element: ElementId, view: View) {
        self.named_destinations.insert(name_key(name), NamedDestination::Element(element, view));
    }

    /// Starts a page labelling range at page index `first_page` (12.4.2).
    pub fn add_page_labels(&mut self, first_page: usize, label: PageLabel) {
        self.page_labels.push((first_page, label));
    }

    /// Writes every registered font (9.7.6, 9.8, 9.9, 9.10.3).
    fn write_fonts(&mut self) -> Result<()> {
        let fonts = std::mem::take(&mut self.fonts);
        let mut tags: Vec<String> = Vec::new();
        for entry in fonts {
            let f = match entry {
                FontEntry::Program(f) => f,
                FontEntry::Type3(f) => {
                    f.write(self)?;
                    continue;
                }
            };
            self.write_font(&f, &mut tags)?;
            if let Some(colors) = &f.color {
                colors.write(self, &f.font)?;
            }
        }
        let fonts = std::mem::take(&mut self.form.fonts);
        fonts.iter().try_for_each(|f| f.write(self, &mut tags))
    }

    fn write_font(&mut self, f: &EmbeddedFont, tags: &mut Vec<String>) -> Result<()> {
        if let Some(simple) = f.as_simple() {
            return simple.write(self, f.id, tags);
        }
        let mut salt = 0u64;
        let mut tag = f.subset_tag(salt);
        // Different subsets in one file need different tags (9.9.2).
        while tags.contains(&tag) {
            salt += 1;
            tag = f.subset_tag(salt);
        }
        tags.push(tag.clone());
        let writer = &mut self.writer;
        for (id, dict) in f.finish(&tag, self.compress, |body| writer.add(body))? {
            self.writer.set(id, dict)?;
        }
        Ok(())
    }

    /// A builder for objects that are added to those of this one only in
    /// memory.
    fn addition(&self) -> Self {
        Self { writer: self.writer.addition(), compress: false, ..Self::with_version(self.version()) }
    }

    /// The font as it is drawn from the finished file. It is kept until
    /// further glyphs are used.
    fn drawn_font<'f>(&self, font: &'f EmbeddedFont) -> Result<&'f [(ObjectId, Arc<DrawnFont>)]> {
        if let Some(fonts) = font.drawn.get() {
            return Ok(fonts);
        }
        let mut addition = self.addition();
        addition.write_font(font, &mut Vec::new())?;
        let fonts = self.read_fonts(addition, font.ids())?;
        Ok(font.drawn.get_or_init(|| fonts))
    }

    /// Reads the fonts that are in `addition`.
    fn read_fonts(
        &self,
        mut addition: Self,
        ids: impl IntoIterator<Item = ObjectId>,
    ) -> Result<Vec<(ObjectId, Arc<DrawnFont>)>> {
        let root = addition.writer.add(Dictionary::new());
        let doc = Document::from_file(PdfFile::from_writers(&self.writer, addition.writer, root)?)?;
        let read = |id| Ok((id, Arc::new(DrawnFont::read(&doc, &doc.file().get_dictionary(id)?)?)));
        ids.into_iter().map(read).collect()
    }

    /// Builds a balanced page tree bottom-up and returns the root node.
    fn build_page_tree(&mut self, page_ids: &[ObjectId]) -> Result<ObjectId> {
        #[derive(Clone, Copy)]
        enum Child {
            Page(usize),
            Node(usize),
        }
        struct Node {
            id: ObjectId,
            kids: Vec<ObjectId>,
            count: usize,
            parent: Option<ObjectId>,
        }
        let mut page_parent: Vec<Option<ObjectId>> = vec![None; page_ids.len()];
        let mut nodes: Vec<Node> = Vec::new();
        let mut level: Vec<(ObjectId, usize, Child)> =
            page_ids.iter().enumerate().map(|(i, &id)| (id, 1, Child::Page(i))).collect();
        loop {
            let groups: Vec<&[(ObjectId, usize, Child)]> =
                if level.is_empty() { vec![&[]] } else { level.chunks(PAGE_TREE_FANOUT).collect() };
            let mut next = Vec::with_capacity(groups.len());
            for group in groups {
                let id = self.writer.reserve();
                let count = group.iter().map(|(_, c, _)| c).sum();
                for (_, _, child) in group {
                    match *child {
                        Child::Page(i) => page_parent[i] = Some(id),
                        Child::Node(j) => nodes[j].parent = Some(id),
                    }
                }
                nodes.push(Node { id, kids: group.iter().map(|(k, _, _)| *k).collect(), count, parent: None });
                next.push((id, count, Child::Node(nodes.len() - 1)));
            }
            if next.len() == 1 {
                break;
            }
            level = next;
        }
        let root = nodes.last().map(|n| n.id).ok_or_else(|| Error::new(ErrorKind::InvalidDocument, "no page tree"))?;
        for node in &nodes {
            let mut d = Dictionary::new()
                .with("Type", Object::name("Pages"))
                .with("Kids", Object::Array(node.kids.iter().map(|&k| k.into()).collect()))
                .with("Count", node.count);
            if let Some(p) = node.parent {
                d.set("Parent", p);
            }
            self.writer.set(node.id, d)?;
        }
        for ((page, id), parent) in self.pages.drain(..).zip(page_ids).zip(page_parent) {
            let mut dict = page.dict;
            let parent = parent.ok_or_else(|| Error::new(ErrorKind::InvalidDocument, "page without parent"))?;
            dict.set("Parent", parent);
            self.writer.set(*id, dict)?;
        }
        Ok(root)
    }
}
