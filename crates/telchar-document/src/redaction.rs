//! Applying redaction annotations (ISO 32000-2 12.5.6.23): the marked
//! content is removed from a new file, not covered.

use crate::annotation::{Point, Quad};
use crate::annotation_reader::{annotation_list, points_of_quad, text};
use crate::appearance::{DefaultAppearance, Shown, VariableText};
use crate::content::{ContentBuilder, FillRule, parse_content};
use crate::field_font::read_field_font;
use crate::fields::{FormField, fields, form};
use crate::geometry::{Matrix, Rect, numbers};
use crate::marked::{Artifact, ArtifactSubtype};
use crate::names::NameTree;
use crate::reader::{Document, PageInfo};
use crate::redact_content::{Cleaner, Found, Fragments, State, TEXT_ENTRIES, used_resources};
use crate::redact_image::plain_stream;
use crate::redact_path::Region;
use crate::rewrite::{Rewrite, longer};
use crate::structure::err;
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::{Access, Encryption, SectionKind, Version, XrefMode};
use telchar_syntax::{
    Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result, Stream, decode_text_string,
    read_text_string,
};

/// The nesting of structure elements that is followed.
const MAX_STRUCTURE_DEPTH: usize = 256;
/// More places with removed text are not listed.
const MAX_TRACES: usize = 10_000;
/// Annotations that overlap an area by less stay.
const TOUCHING: f64 = 0.5;

/// How [`Document::apply_redactions`] works.
#[derive(Debug, Clone, Default)]
pub struct RedactionOptions {
    encryption: Option<Encryption>,
    decrypt: bool,
    remove_signatures: bool,
    remove_undecodable_images: bool,
}

impl RedactionOptions {
    /// Fails rather than lose a signature, the encryption or a whole image.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Encrypts the new file, which requires PDF 2.0.
    #[must_use]
    pub fn encrypt(mut self, encryption: Encryption) -> Self {
        self.encryption = Some(encryption);
        self
    }

    /// Permits that the new file of an encrypted document is not encrypted.
    #[must_use]
    pub fn decrypt(mut self) -> Self {
        self.decrypt = true;
        self
    }

    /// Permits to remove signatures. They cannot stay valid.
    #[must_use]
    pub fn remove_signatures(mut self) -> Self {
        self.remove_signatures = true;
        self
    }

    /// Removes images as a whole if an area covers a part of them and
    /// Telchar cannot decode them: damaged data, or features that it does not
    /// support.
    #[must_use]
    pub fn remove_undecodable_images(mut self) -> Self {
        self.remove_undecodable_images = true;
        self
    }
}

/// The result of [`Document::apply_redactions`].
#[derive(Debug, Clone, PartialEq)]
pub struct Redacted {
    /// The new file. It contains no earlier revisions.
    pub pdf: Vec<u8>,
    /// What was removed, and what a person should look at.
    pub report: RedactionReport,
}

/// What has been removed, and where more could be.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RedactionReport {
    /// The redaction annotations that were applied.
    pub marks: usize,
    /// The pages that had some.
    pub pages: Vec<RedactedPage>,
    /// Removed text that still occurs elsewhere in the new file. **This text
    /// was not marked, so it is still there.**
    pub traces: Vec<RedactionTrace>,
    /// Places that could not be searched: text without known characters and
    /// embedded files. Text in images is never searched.
    pub unsearched: Vec<String>,
    /// Places that still use the original of an image or form that was
    /// changed under a mark, such as another page.
    pub still_used: Vec<String>,
}

/// What was removed from a page.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RedactedPage {
    /// The number of the page, from 0.
    pub page: usize,
    /// The removed text, in pieces that stood together. A character that is
    /// not known is U+FFFD.
    pub text: Vec<String>,
    /// Images of which a part was destroyed.
    pub images_changed: usize,
    /// Images that were removed as a whole.
    pub images_removed: usize,
    /// Paths and shadings that were cut or removed.
    pub graphics: usize,
    /// Other annotations that were removed, also form fields.
    pub annotations: usize,
}

/// Removed text in another place of the new file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RedactionTrace {
    /// Where: the number of a page, such as `page 3`, the name of a template
    /// or appearance, such as `template Letter`, or the keys that lead
    /// to the text, such as `Outlines.First.Title`.
    pub place: String,
    /// The removed text.
    pub text: String,
}

/// An entry of `Annots`.
struct Annotation {
    /// `None` if it is a direct object.
    id: Option<ObjectId>,
    dict: Dictionary,
    position: usize,
}

struct Mark {
    dict: Dictionary,
    areas: Vec<Quad>,
}

/// What is removed or changed, over all pages.
#[derive(Default)]
struct Removal {
    annotations: BTreeSet<ObjectId>,
    /// Texts of removed annotations and fields.
    texts: Vec<String>,
    /// The content that the structure can refer to.
    marks: BTreeSet<(ObjectId, Option<ObjectId>, i64)>,
    replaced: BTreeMap<(ObjectId, ObjectId), Option<ObjectId>>,
    originals: BTreeSet<ObjectId>,
    /// The streams of removed glyphs of Type 3 fonts.
    glyphs: BTreeSet<ObjectId>,
}

fn quads_of(values: &[f64]) -> Vec<Quad> {
    values.as_chunks::<8>().0.iter().filter_map(|v| points_of_quad(v)).collect()
}

fn regions(areas: &[Quad]) -> Vec<Region> {
    areas.iter().filter_map(|q| Region::new(&q.0)).collect()
}

/// The area of an annotation: `QuadPoints`, or else `Rect`.
fn areas(objects: &Rewrite<'_, '_>, dict: &Dictionary) -> Result<Vec<Quad>> {
    if let Some(values) = objects.numbers(dict, "QuadPoints")? {
        let quads = quads_of(&values);
        if !quads.is_empty() {
            return Ok(quads);
        }
    }
    Ok(match objects.numbers(dict, "Rect")?.as_deref() {
        Some(&[a, b, c, d]) => vec![Quad::from(Rect::new(a, b, c, d))],
        _ => Vec::new(),
    })
}

fn has_subtype(dict: &Dictionary, name: &str) -> bool {
    dict.get_name("Subtype").is_some_and(|s| *s == *name)
}

impl Document<'_> {
    /// Applies all redaction annotations (12.5.6.23) and returns a new file.
    ///
    /// Under the marks, this removes text, vector graphics, images (their
    /// samples are destroyed), and annotations with their form fields, also
    /// within form XObjects, patterns and soft masks. Texts in the structure
    /// and in marked content that describe removed content go as well:
    /// `ActualText`, `Alt`, `E`, `T` and `Phoneme`. Then the overlays of the
    /// marks are drawn and the marks are removed. The new file has no earlier
    /// revisions, unused objects or XFA data.
    ///
    /// Removed text can occur in other places, such as the title or an
    /// outline item. [`RedactionReport::traces`] lists them; they are not
    /// changed. Embedded fonts still contain the glyphs of removed text,
    /// without its order, except for Type 3 fonts, whose glyphs can be whole
    /// words. The width of the gaps remains.
    ///
    /// Fails if there are no marks, if the encryption does not permit
    /// changes, and if something would have to stay that cannot be
    /// interpreted.
    pub fn apply_redactions(&self, options: &RedactionOptions) -> Result<Redacted> {
        self.permit_redactions(options)?;
        let file = self.file();
        let mut objects = Rewrite::new(file);
        let mut catalog = self.catalog().clone();
        let fields = fields(file, &catalog)?;
        let pages = self.pages()?;
        let mut report = RedactionReport::default();
        let mut removal = Removal::default();
        let mut marked = Vec::new();

        for (number, page) in pages.iter().enumerate() {
            let annotations = annotations(&objects, &annotation_list(file, page)?)?;
            let mut marks = Vec::new();
            for a in annotations.iter().filter(|a| has_subtype(&a.dict, "Redact")) {
                let areas = areas(&objects, &a.dict)?;
                if regions(&areas).is_empty() {
                    return Err(err(format!("a redaction of page {} has no area (Table 195)", number + 1)));
                }
                marks.push(Mark { dict: a.dict.clone(), areas });
            }
            if marks.is_empty() {
                continue;
            }
            report.marks += marks.len();
            let context = |e: Error| Error { message: format!("page {}: {}", number + 1, e.message), ..e };
            let page_report = self
                .redact_page(&mut objects, page, number, &annotations, &marks, options, &mut removal)
                .map_err(context)?;
            report.pages.push(page_report);
            marked.push(page.id);
        }
        for (_, template) in self.name_tree(NameTree::Templates).unwrap_or_default() {
            let Object::Dictionary(template) = objects.resolve(&template)? else { continue };
            let list = objects.entry(&template, "Annots")?;
            let annotations = annotations(&objects, list.as_array().unwrap_or_default())?;
            if annotations.iter().any(|a| has_subtype(&a.dict, "Redact")) {
                return Err(Error::new(ErrorKind::Unsupported("12.7.7"), "redactions of a template"));
            }
        }
        if report.marks == 0 {
            return Err(err("the document has no redaction annotations (12.5.6.23)"));
        }

        clean_fields(&mut objects, &mut catalog, &fields, &mut removal)?;
        if options.remove_signatures {
            remove_signatures(&mut objects, &mut catalog, &fields)?;
        }
        if let Some(root) = catalog.get_reference("StructTreeRoot") {
            clean_structure(&mut objects, root, &removal)?;
        }
        catalog.remove(b"PieceInfo");
        objects.set(self.catalog_id(), catalog);
        prune_pages(self, &mut objects, &pages, &marked, &removal.originals)?;

        let info = file.trailer().get_reference("Info");
        prune_streams(&mut objects, self.catalog_id(), &removal.originals)?;
        self.search(&mut objects, &pages, info, &removal, &mut report)?;

        let version = self.version();
        let uses_streams = file.sections().iter().any(|s| matches!(s.kind, SectionKind::Stream(_)));
        let mode = if uses_streams { XrefMode::ObjectStreams } else { XrefMode::Table };
        let pdf = objects.write(version, mode, options.encryption.clone(), self.catalog_id(), info)?;
        Ok(Redacted { pdf, report })
    }

    fn permit_redactions(&self, options: &RedactionOptions) -> Result<()> {
        if let Some(encryption) = self.file().encryption() {
            if encryption.access != Access::Owner && !encryption.permissions.modify {
                return Err(Error::new(
                    ErrorKind::InvalidPassword,
                    "the file does not permit changes; open it with the owner password (Table 22)",
                ));
            }
            if options.encryption.is_none() && !options.decrypt {
                return Err(Error::new(
                    ErrorKind::InvalidEncryption,
                    "the document is encrypted; choose an encryption for the new file, or permit to decrypt it",
                ));
            }
        }
        if self.catalog().get("NeedsRendering") == Some(&Object::Boolean(true)) {
            return Err(Error::unsupported("Annex K", "redacting forms whose pages XFA generates"));
        }
        let is_signed = !self.signatures()?.is_empty()
            || self.catalog().contains_key("Perms")
            || self.catalog().contains_key("DSS");
        if is_signed && !options.remove_signatures {
            return Err(err("the document is signed; redactions are only possible without the signatures (12.8)"));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn redact_page(
        &self,
        objects: &mut Rewrite<'_, '_>,
        page: &PageInfo,
        number: usize,
        annotations: &[Annotation],
        marks: &[Mark],
        options: &RedactionOptions,
        removal: &mut Removal,
    ) -> Result<RedactedPage> {
        let regions: Vec<Region> = marks.iter().flat_map(|m| regions(&m.areas)).collect();
        let removed = removed_annotations(objects, annotations, &regions)?;
        let mut other = 0;
        for a in annotations.iter().filter(|a| removed.contains(&a.position)) {
            removal.annotations.extend(a.id);
            objects.deleted.extend(a.id);
            if !has_subtype(&a.dict, "Redact") && !has_subtype(&a.dict, "Popup") {
                other += 1;
                for key in ["Contents", "V"] {
                    removal.texts.extend(text(self.file(), &a.dict, key)?);
                }
            }
        }

        let content = self.page_content(page)?;
        let mut cleaner = Cleaner::new(objects, regions);
        let cleaned = cleaner.content(&content, &page.resources, State::new(Matrix::IDENTITY), None)?;
        let found: Found = cleaner.finish();
        if found.undecodable > 0 && !options.remove_undecodable_images {
            return Err(Error::unsupported(
                "7.4",
                "a redaction covers a part of an image that cannot be decoded; it can only be removed as a whole",
            ));
        }
        removal.marks.extend(found.marks.iter().map(|&(stream, mcid)| (page.id, stream, mcid)));
        removal.originals.extend(found.replaced.keys().copied());
        removal.glyphs.extend(&found.glyphs);
        removal.replaced.extend(found.replaced.iter().map(|(&old, &new)| ((page.id, old), new)));

        let mut resources = cleaned.resources;
        let mut data = b"q\n".to_vec();
        data.extend(cleaned.data);
        data.extend_from_slice(b"Q\n");
        data.extend(self.overlays(objects, marks, &mut resources)?);

        let mut dict = page.dict.clone();
        for key in ["Thumb", "PieceInfo", "Metadata", "LastModified"] {
            dict.remove(key.as_bytes());
        }
        dict.set("Contents", objects.add(plain_stream(Dictionary::new(), &data)));
        dict.set("Resources", resources);
        let mut list = annotation_list(self.file(), page)?;
        let mut position = 0;
        list.retain(|_| {
            position += 1;
            !removed.contains(&(position - 1))
        });
        if list.is_empty() {
            dict.remove(b"Annots");
        } else {
            dict.set("Annots", Object::Array(list));
        }
        objects.set(page.id, dict);
        Ok(RedactedPage {
            page: number,
            text: found.text,
            images_changed: found.images_changed,
            images_removed: found.images_removed,
            graphics: found.graphics,
            annotations: other,
        })
    }

    /// What the marks show after the removal (Table 195).
    fn overlays(&self, objects: &mut Rewrite<'_, '_>, marks: &[Mark], resources: &mut Dictionary) -> Result<Vec<u8>> {
        let mut content = ContentBuilder::new();
        let artifact = if self.version() >= (Version { major: 2, minor: 0 }) {
            Artifact::pagination(ArtifactSubtype::Redaction)
        } else {
            Artifact::default()
        };
        for mark in marks {
            let interior = objects.numbers(&mark.dict, "IC")?;
            let overlay = text(self.file(), &mark.dict, "OverlayText")?.filter(|t| !t.trim().is_empty());
            let form = mark.dict.get("RO").map(|o| objects.stream(o)).transpose()?.flatten();
            if form.is_none() && interior.is_none() && overlay.is_none() {
                continue;
            }
            content.begin_artifact(&artifact);
            content.save();
            if let Some((id, _)) = form {
                let Some(&[a, b, c, d]) = objects.numbers(&mark.dict, "Rect")?.as_deref() else {
                    return Err(err("a redaction has no Rect (Table 166)"));
                };
                let corner = Rect::new(a, b, c, d);
                let name = add_resource(objects, resources, "XObject", id.into())?;
                content.transform(Matrix::translate(corner.llx, corner.lly)).draw_xobject(&name);
            } else {
                if let Some(&[r, g, b]) = interior.as_deref() {
                    content.fill_rgb(r, g, b);
                    for Quad([a, b, c, d]) in &mark.areas {
                        content.move_to(a.0, a.1).line_to(b.0, b.1).line_to(c.0, c.1).line_to(d.0, d.1);
                        content.close_path();
                    }
                    content.fill(FillRule::NonZero);
                }
                if let Some(text) = overlay {
                    self.overlay_text(objects, mark, &text, resources, &mut content)?;
                }
            }
            content.restore();
            content.end_marked_content();
        }
        content.finish()
    }

    fn overlay_text(
        &self,
        objects: &mut Rewrite<'_, '_>,
        mark: &Mark,
        text: &str,
        resources: &mut Dictionary,
        content: &mut ContentBuilder,
    ) -> Result<()> {
        let appearance = match objects.entry(&mark.dict, "DA")? {
            Object::String(s) => DefaultAppearance::parse(s.as_bytes())?,
            _ => return Err(err("a redaction with OverlayText shall have DA (Table 195)")),
        };
        let form = form(self.file(), self.catalog())?.unwrap_or_default();
        let fonts = objects.dictionary(&objects.dictionary(&form, "DR")?, "Font")?;
        let font = match fonts.get_bytes(appearance.font.as_bytes()) {
            Some(font) => font.clone(),
            // Some programs name a standard font without a resource.
            None => Dictionary::new()
                .with("Type", Object::name("Font"))
                .with("Subtype", Object::name("Type1"))
                .with("BaseFont", Object::name("Helvetica"))
                .with("Encoding", Object::name("WinAnsiEncoding"))
                .into(),
        };
        let dict = objects.resolve(&font)?.as_dictionary().cloned().unwrap_or_default();
        let name = add_resource(objects, resources, "Font", font.clone())?;
        let mut font = read_field_font(self.file(), &font, &dict, &objects.dictionary(&form, "DR")?)?;
        font.set_name(&name)?;
        let mut all = objects.dictionary(resources, "Font")?;
        font.color_fonts().for_each(|(name, font)| {
            all.insert(name.clone(), font.clone());
        });
        resources.set("Font", all);
        let alignment = objects.entry(&mark.dict, "Q")?.as_integer().unwrap_or(0);
        let repeat = objects.entry(&mark.dict, "Repeat")? == Object::Boolean(true);
        for Quad([a, b, _, d]) in &mark.areas {
            let length = |p: &Point, q: &Point| (q.0 - p.0).hypot(q.1 - p.1);
            let (width, height) = (length(a, b), length(a, d));
            if width <= 0.0 || height <= 0.0 {
                continue;
            }
            let along = ((b.0 - a.0) / width, (b.1 - a.1) / width);
            let turned = Matrix { a: along.0, b: along.1, c: -along.1, d: along.0, e: a.0, f: a.1 };
            let area = Rect::new(0.0, 0.0, width, height);
            let mut appearance = appearance.clone();
            let mut text = text.to_owned();
            if repeat {
                if appearance.size == 0.0 {
                    appearance.size = 12.0f64.min(height / font.line_height());
                }
                let size = appearance.size.max(0.1);
                let once = (font.width(&text) + font.width(" ")) * size;
                let lines = (height / (font.line_height() * size)).ceil();
                // Lines do not become full, because they break at words.
                let count = (lines * (width / once.max(size / 10.0) + 2.0)).ceil().clamp(1.0, 10_000.0);
                text = vec![text; count as usize].join(" ");
            }
            let size = if appearance.size > 0.0 { appearance.size } else { 4.0 };
            let is_short = !repeat && !text.contains(['\n', '\r']) && font.width(&text) * size <= width - 4.0;
            let shown = if is_short { Shown::Line(text) } else { Shown::Paragraphs(text) };
            content.save();
            content.transform(turned).rectangle(area).clip(FillRule::NonZero).end_path();
            let variable =
                VariableText { appearance: &appearance, font: &font, resource: &name, area, margin: 0.0, alignment };
            variable.draw_text(content, &shown)?;
            content.restore();
        }
        Ok(())
    }

    /// Looks for removed text in everything that is left.
    fn search(
        &self,
        objects: &mut Rewrite<'_, '_>,
        pages: &[PageInfo],
        info: Option<ObjectId>,
        removal: &Removal,
        report: &mut RedactionReport,
    ) -> Result<()> {
        let removed = report.pages.iter().flat_map(|p| &p.text).chain(&removal.texts);
        let mut needles: BTreeMap<String, String> = BTreeMap::new();
        for text in removed {
            let plain = normalized(text);
            if plain.chars().filter(|c| !c.is_whitespace()).count() >= 3 && !plain.contains('\u{FFFD}') {
                needles.entry(plain).or_insert_with(|| text.clone());
            }
        }
        let mut traces: BTreeSet<RedactionTrace> = BTreeSet::new();
        let mut look = |place: &str, text: &str| {
            let plain = normalized(text);
            for (needle, text) in &needles {
                if traces.len() < MAX_TRACES && plain.contains(needle) {
                    traces.insert(RedactionTrace { place: place.to_owned(), text: text.clone() });
                }
            }
        };

        let names: Vec<String> = (1..=pages.len()).map(|n| format!("page {n}")).collect();
        let mut roots = vec![("", self.catalog_id())];
        roots.extend(info.map(|id| ("Info", id)));
        roots.extend(names.iter().zip(pages).map(|(name, page)| (name.as_str(), page.id)));
        for (id, path) in objects.reachable(&roots)? {
            if removal.originals.contains(&id) {
                report.still_used.push(path.clone());
            }
            match objects.get(id)? {
                None => {}
                Some(IndirectBody::Object(object)) => strings(&object, &path, &mut look),
                Some(IndirectBody::Stream(stream)) => {
                    strings(&stream.dict.clone().into(), &path, &mut look);
                    // `Type` of an embedded file is optional, and the private
                    // data of applications can have any form.
                    let unknown = [".EF.", ".RF.", ".PieceInfo."].iter().any(|key| format!(".{path}").contains(key));
                    if unknown || stream.dict.has_type("EmbeddedFile") {
                        report.unsearched.push(path);
                    } else if stream.dict.has_type("Metadata") || has_text(&path) {
                        match objects.decode(&stream) {
                            Ok(data) => look(&path, &plain_xml(&data)),
                            Err(_) => report.unsearched.push(path),
                        }
                    } else if path.contains('…') {
                        // Not all keys are known.
                        report.unsearched.push(path);
                    }
                }
            }
        }

        // Pages, and what looks like a page but is not shown (7.7.4).
        let mut places: Vec<(String, ObjectId)> = names.iter().cloned().zip(pages.iter().map(|page| page.id)).collect();
        for (tree, place) in [(NameTree::Templates, "template"), (NameTree::Appearances, "appearance")] {
            let Ok(entries) = self.name_tree(tree) else {
                report.unsearched.push(format!("Names.{}", tree.key()));
                continue;
            };
            for (name, value) in entries {
                let name = decode_text_string(&name).map_or_else(|_| format!("{name:?}"), |text| text.text);
                places.extend(value.as_reference().map(|id| (format!("{place} {name}"), id)));
            }
        }
        // Glyphs of Type 3 fonts can be pictures of whole words, so that they go
        // if they are not shown any more.
        let mut glyphs = removal.glyphs.clone();
        for (name, id) in &places {
            let mut cleaner = Cleaner::new(objects, Vec::new());
            let mut is_complete = true;
            for (data, resources, matrix) in page_contents(cleaner.objects, *id)? {
                cleaner.all_text = Some(Fragments::default());
                let state = State::new(matrix);
                is_complete &= data.is_ok_and(|data| cleaner.content(&data, &resources, state, None).is_ok());
                if let Some(mut all) = cleaner.all_text.take() {
                    all.flush();
                    look(name, &all.lines.join(" "));
                }
            }
            glyphs.retain(|glyph| !cleaner.glyphs.contains(glyph));
            if !is_complete || cleaner.unreadable {
                report.unsearched.push(name.clone());
                glyphs.clear();
            }
        }
        if !glyphs.is_empty() {
            remove_glyphs(objects, &roots, glyphs)?;
        }
        report.traces = traces.into_iter().collect();
        report.unsearched.sort();
        report.unsearched.dedup();
        Ok(())
    }
}

type Content = (Result<Vec<u8>>, Dictionary, Matrix);

/// The content of a page and of the appearances of its annotations, or of a
/// form XObject.
fn page_contents(objects: &Rewrite<'_, '_>, page: ObjectId) -> Result<Vec<Content>> {
    let page = match objects.get(page)? {
        Some(IndirectBody::Object(Object::Dictionary(page))) => page,
        Some(IndirectBody::Stream(form)) => {
            return Ok(vec![(objects.decode(&form), objects.dictionary(&form.dict, "Resources")?, Matrix::IDENTITY)]);
        }
        _ => return Ok(Vec::new()),
    };
    let mut out: Vec<Content> = Vec::new();
    let mut form = |stream: &Stream| -> Result<()> {
        let resources = objects.dictionary(&stream.dict, "Resources")?;
        out.push((objects.decode(stream), resources, Matrix::IDENTITY));
        Ok(())
    };
    for annotation in objects.entry(&page, "Annots")?.as_array().unwrap_or_default() {
        let Object::Dictionary(annotation) = objects.resolve(annotation)? else { continue };
        let appearances = objects.dictionary(&annotation, "AP")?;
        for (_, appearance) in appearances.iter() {
            if let Some((_, stream)) = objects.stream(appearance)? {
                form(&stream)?;
            } else if let Object::Dictionary(states) = objects.resolve(appearance)? {
                for (_, state) in states.iter() {
                    if let Some((_, stream)) = objects.stream(state)? {
                        form(&stream)?;
                    }
                }
            }
        }
    }
    let contents = objects.entry(&page, "Contents")?;
    let parts = match &contents {
        Object::Array(items) => items.clone(),
        other => vec![other.clone()],
    };
    let mut data = Ok(Vec::new());
    for part in &parts {
        if let Some((_, stream)) = objects.stream(part)? {
            data = data.and_then(|mut data: Vec<u8>| {
                data.extend(objects.decode(&stream)?);
                data.push(b'\n');
                Ok(data)
            });
        }
    }
    out.push((data, inherited_resources(objects, &page)?, Matrix::IDENTITY));
    Ok(out)
}

/// `Resources` of a page or of the next node above that has them.
fn inherited_resources(objects: &Rewrite<'_, '_>, page: &Dictionary) -> Result<Dictionary> {
    let mut node = page.clone();
    for _ in 0..64 {
        if let Object::Dictionary(resources) = objects.entry(&node, "Resources")? {
            return Ok(resources);
        }
        match objects.entry(&node, "Parent")? {
            Object::Dictionary(parent) => node = parent,
            _ => break,
        }
    }
    Ok(Dictionary::new())
}

/// Lower case, with single spaces.
fn normalized(text: &str) -> String {
    let lower = text.to_lowercase();
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Streams with scripts, rich text and long values of fields.
fn has_text(path: &str) -> bool {
    [".JS", ".RC", ".RV", ".V"].iter().any(|key| path.ends_with(key))
}

/// XML or other text without its tags and with the usual characters.
fn plain_xml(data: &[u8]) -> String {
    let text = match decode_text_string(data) {
        Ok(text) if data.starts_with(&[0xFE, 0xFF]) || data.starts_with(&[0xFF, 0xFE]) => text.text,
        _ => String::from_utf8_lossy(data).into_owned(),
    };
    // Attributes contain text as well, so that only the brackets go.
    let out = text.replace(['<', '>'], " ");
    [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")]
        .iter()
        .fold(out, |text, (entity, c)| text.replace(entity, c))
}

/// Shows all strings within an object, with the keys that lead to them.
fn strings(object: &Object, path: &str, look: &mut dyn FnMut(&str, &str)) {
    match object {
        Object::String(s) => {
            if let Ok(text) = decode_text_string(s.as_bytes()) {
                look(path, &text.text);
            }
        }
        Object::Array(items) => items.iter().for_each(|o| strings(o, path, look)),
        Object::Dictionary(dict) => {
            dict.iter().for_each(|(key, o)| strings(o, &longer(path, key.as_bytes()), look));
        }
        _ => {}
    }
}

/// Adds a resource under a name that is not in use.
fn add_resource(
    objects: &Rewrite<'_, '_>,
    resources: &mut Dictionary,
    category: &'static str,
    object: Object,
) -> Result<Name> {
    let mut dict = objects.dictionary(resources, category)?;
    let mut number = 1;
    let name = loop {
        let name = format!("RdO{number}");
        match dict.get(&name) {
            Some(other) if *other != object => number += 1,
            _ => break Name::new(name)?,
        }
    };
    dict.insert(name.clone(), object);
    resources.set(category, dict);
    Ok(name)
}

fn annotations(objects: &Rewrite<'_, '_>, list: &[Object]) -> Result<Vec<Annotation>> {
    let mut out = Vec::new();
    for (position, object) in list.iter().enumerate() {
        if let Object::Dictionary(dict) = objects.resolve(object)? {
            out.push(Annotation { id: object.as_reference(), dict, position });
        }
    }
    Ok(out)
}

/// The positions of the marks, of the annotations under them, and of what
/// belongs to those: windows and replies.
fn removed_annotations(
    objects: &Rewrite<'_, '_>,
    annotations: &[Annotation],
    marks: &[Region],
) -> Result<BTreeSet<usize>> {
    let mut removed = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for a in annotations {
        let is_hit = if has_subtype(&a.dict, "Redact") {
            true
        } else if has_subtype(&a.dict, "Popup") {
            // Windows are not at the place of the content.
            false
        } else {
            let mut areas = areas(objects, &a.dict)?;
            // Its appearance is in `Rect`, wherever `QuadPoints` are.
            if let Some(&[a, b, c, d]) = objects.numbers(&a.dict, "Rect")?.as_deref() {
                let rect = Rect::new(a, b, c, d);
                let is_inside = |&(x, y): &(f64, f64)| {
                    (rect.llx - 2.0..=rect.urx + 2.0).contains(&x) && (rect.lly - 2.0..=rect.ury + 2.0).contains(&y)
                };
                if !areas.iter().all(|quad| quad.0.iter().all(is_inside)) {
                    areas.push(Quad::from(rect));
                }
            }
            let regions = regions(&areas);
            regions.iter().any(|r| marks.iter().any(|m| m.overlaps(r, TOUCHING)))
        };
        if is_hit {
            removed.insert(a.position);
            ids.extend(a.id);
            ids.extend(a.dict.get_reference("Popup"));
        }
    }
    // What goes together with an annotation.
    let mut followers: BTreeMap<ObjectId, Vec<&Annotation>> = BTreeMap::new();
    for a in annotations {
        let parent = a.dict.get_reference("Parent").filter(|_| has_subtype(&a.dict, "Popup"));
        for id in [a.id, a.dict.get_reference("IRT"), parent].into_iter().flatten() {
            followers.entry(id).or_default().push(a);
        }
    }
    let mut next: Vec<ObjectId> = ids.into_iter().collect();
    while let Some(id) = next.pop() {
        for a in followers.remove(&id).unwrap_or_default() {
            removed.insert(a.position);
            next.extend(a.id);
            next.extend(a.dict.get_reference("Popup"));
        }
    }
    Ok(removed)
}

/// Removes widgets from the field tree, and fields without any widgets left.
fn clean_fields(
    objects: &mut Rewrite<'_, '_>,
    catalog: &mut Dictionary,
    fields: &[FormField],
    removal: &mut Removal,
) -> Result<()> {
    let Some(mut form) = form(objects.file, catalog)? else { return Ok(()) };
    let mut gone = removal.annotations.clone();
    let remaining = |objects: &Rewrite<'_, '_>, dict: &Dictionary, key: &str, gone: &BTreeSet<ObjectId>| {
        Ok::<_, Error>(match objects.entry(dict, key)? {
            Object::Array(mut items) => {
                let before = items.len();
                items.retain(|o| !o.as_reference().is_some_and(|id| gone.contains(&id)));
                (items.len() != before).then_some(items)
            }
            _ => None,
        })
    };
    // Children stand after their parents.
    for field in fields.iter().rev() {
        let lost: Vec<ObjectId> = field.widgets.iter().copied().filter(|id| gone.contains(id)).collect();
        let kids = remaining(objects, &field.dict, "Kids", &gone)?;
        let is_empty = kids.as_ref().is_some_and(Vec::is_empty);
        // Other widgets may still show the value.
        if !lost.is_empty()
            && let Some(value) = &field.value
        {
            let values = value.as_array().unwrap_or(std::slice::from_ref(value));
            let strings = values.iter().filter_map(|v| if let Object::String(s) = v { Some(s) } else { None });
            removal.texts.extend(strings.map(|s| read_text_string(s.as_bytes())));
        }
        if is_empty || gone.contains(&field.id) {
            gone.insert(field.id);
            objects.deleted.insert(field.id);
            continue;
        }
        let Some(kids) = kids else { continue };
        let mut dict = field.dict.clone();
        dict.set("Kids", Object::Array(kids));
        for id in lost {
            // A button that was selected here has no value now.
            let widget = objects.file.get_dictionary(id)?;
            if let (Some(state), Some(value)) = (widget.get_name("AS"), dict.get_name("V"))
                && state == value
            {
                dict.set("V", Object::name("Off"));
            }
        }
        objects.set(field.id, dict);
    }
    for key in ["Fields", "CO"] {
        if let Some(items) = remaining(objects, &form, key, &gone)? {
            form.set(key, Object::Array(items));
        }
    }
    // It repeats the values and the form in its own format.
    form.remove(b"XFA");
    set_entry(objects, catalog, "AcroForm", form);
    Ok(())
}

/// Changes a dictionary that is an entry, whether direct or not.
fn set_entry(objects: &mut Rewrite<'_, '_>, parent: &mut Dictionary, key: &'static str, dict: Dictionary) {
    match parent.get_reference(key) {
        Some(id) => objects.set(id, dict),
        None => parent.set(key, dict),
    }
}

pub(crate) fn remove_signatures(
    objects: &mut Rewrite<'_, '_>,
    catalog: &mut Dictionary,
    fields: &[FormField],
) -> Result<()> {
    catalog.remove(b"Perms");
    catalog.remove(b"DSS");
    // It belongs to a certification, and counts what was there (12.8.7).
    catalog.remove(b"Legal");
    for field in fields.iter().filter(|f| f.is_signature() && f.value.is_some()) {
        for id in field.widgets.iter().copied().chain([field.id]) {
            let Some(IndirectBody::Object(Object::Dictionary(mut dict))) = objects.get(id)? else { continue };
            dict.remove(b"V");
            if let Some(&[a, b, c, d]) = objects.numbers(&dict, "Rect")?.as_deref()
                && dict.contains_key("AP")
            {
                // Widgets with an area need an appearance (Table 166).
                let area = Rect::new(a, b, c, d);
                let empty = Dictionary::new()
                    .with("Type", Object::name("XObject"))
                    .with("Subtype", Object::name("Form"))
                    .with("BBox", numbers(&[0.0, 0.0, area.width(), area.height()]))
                    .with("Resources", Dictionary::new());
                let empty = objects.add(Stream::new(empty, Vec::new()));
                dict.set("AP", Dictionary::new().with("N", empty));
            }
            objects.set(id, dict);
        }
    }
    let mut form = objects.dictionary(catalog, "AcroForm")?;
    if form.remove(b"SigFlags").is_some() {
        set_entry(objects, catalog, "AcroForm", form);
    }
    Ok(())
}

/// Removes descriptions of removed content from the structure (14.7).
fn clean_structure(objects: &mut Rewrite<'_, '_>, root: ObjectId, removal: &Removal) -> Result<()> {
    let Some(IndirectBody::Object(Object::Dictionary(mut dict))) = objects.get(root)? else { return Ok(()) };
    let mut walk = Walk { objects, removal, seen: BTreeMap::new() };
    if walk.kids(&mut dict, None, 0)?.1 {
        objects.set(root, dict);
    }
    Ok(())
}

struct Walk<'w, 'f, 'a> {
    objects: &'w mut Rewrite<'f, 'a>,
    removal: &'w Removal,
    /// Elements with the page that they inherit, and whether they have lost
    /// content. Those that are not finished yet have `None`. Some programs
    /// list an element twice, which is wrong, but no reason to refuse a file.
    seen: BTreeMap<(ObjectId, Option<ObjectId>), Option<bool>>,
}

/// A child of a structure element: what becomes of it, whether that is a
/// change, and whether content below it was removed.
type Kid = (Option<Object>, bool, bool);

impl Walk<'_, '_, '_> {
    /// Returns whether content was removed, and whether `dict` has changed.
    fn kids(&mut self, dict: &mut Dictionary, page: Option<ObjectId>, depth: usize) -> Result<(bool, bool)> {
        let page = dict.get_reference("Pg").or(page);
        let (mut removed, mut changed) = (false, false);
        let kids = match self.objects.entry(dict, "K")? {
            Object::Null => return Ok((false, false)),
            Object::Array(items) => items,
            _ => dict.get("K").cloned().into_iter().collect(),
        };
        let mut out = Vec::new();
        for kid in &kids {
            let (kid, is_new, lost) = self.kid(kid, page, depth)?;
            out.extend(kid);
            removed |= lost;
            changed |= is_new;
        }
        if changed {
            match out.len() {
                0 => {
                    dict.remove(b"K");
                }
                _ => dict.set("K", Object::Array(out)),
            }
        }
        Ok((removed, changed))
    }

    /// Attributes without the texts that repeat the content of a cell or
    /// describe a table (Table 384); `None` if there are none.
    fn attributes(&self, attributes: &Object) -> Result<Option<Object>> {
        let items = match self.objects.resolve(attributes)? {
            Object::Array(items) => items,
            _ => vec![attributes.clone()],
        };
        let mut changed = false;
        let mut out = Vec::new();
        for item in items {
            // Attribute objects can be streams, which are only for producers.
            if let Object::Dictionary(mut dict) = self.objects.resolve(&item)?
                && ["Short", "Summary"].iter().filter(|key| dict.remove(key.as_bytes()).is_some()).count() > 0
            {
                changed = true;
                out.push(dict.into());
            } else {
                out.push(item);
            }
        }
        Ok(changed.then(|| if out.len() == 1 { out.remove(0) } else { Object::Array(out) }))
    }

    fn kid(&mut self, kid: &Object, page: Option<ObjectId>, depth: usize) -> Result<Kid> {
        let same = |lost| Ok((Some(kid.clone()), false, lost));
        let content = |page: Option<ObjectId>, stream, mcid| {
            page.is_some_and(|page| self.removal.marks.contains(&(page, stream, mcid)))
        };
        let mut dict = match self.objects.resolve(kid)? {
            Object::Integer(mcid) => return same(content(page, None, mcid)),
            Object::Dictionary(dict) => dict,
            _ => return same(false),
        };
        let own_page = dict.get_reference("Pg").or(page);
        let replaced = |id: ObjectId| own_page.and_then(|page| self.removal.replaced.get(&(page, id)).copied());
        if dict.has_type("MCR") {
            let stream = dict.get_reference("Stm");
            let lost = dict.get_integer("MCID").is_some_and(|mcid| content(own_page, stream, mcid));
            if let Some(Some(new)) = stream.and_then(replaced) {
                dict.set("Stm", new);
                return Ok((Some(dict.into()), true, lost));
            }
            return same(lost);
        }
        if dict.has_type("OBJR") {
            let Some(object) = dict.get_reference("Obj") else { return same(false) };
            if self.removal.annotations.contains(&object) {
                return Ok((None, true, true));
            }
            return Ok(match replaced(object) {
                None => (Some(kid.clone()), false, false),
                Some(None) => (None, true, true),
                Some(Some(new)) => {
                    dict.set("Obj", new);
                    (Some(dict.into()), true, true)
                }
            });
        }
        if depth >= MAX_STRUCTURE_DEPTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "structure elements are nested too deeply"));
        }
        let id = kid.as_reference();
        if let Some(id) = id {
            match self.seen.insert((id, page), None) {
                None => {}
                Some(Some(lost)) => {
                    self.seen.insert((id, page), Some(lost));
                    return same(lost);
                }
                Some(None) => {
                    return Err(err(format!("structure element {id:?} contains itself (14.7.2)")));
                }
            }
        }
        let (lost, mut changed) = self.kids(&mut dict, page, depth + 1)?;
        if lost {
            let keys = TEXT_ENTRIES.iter().copied().chain([&b"T"[..]]);
            changed |= keys.filter(|key| dict.remove(key).is_some()).count() > 0;
            if let Some(attributes) = dict.get("A")
                && let Some(attributes) = self.attributes(attributes)?
            {
                dict.set("A", attributes);
                changed = true;
            }
        }
        Ok(match id {
            Some(id) => {
                self.seen.insert((id, page), Some(lost));
                if changed {
                    self.objects.set(id, dict);
                }
                (Some(kid.clone()), false, lost)
            }
            None => (Some(dict.into()), changed, lost),
        })
    }
}

/// Whether resources mention one of the objects.
fn mentions(objects: &Rewrite<'_, '_>, resources: &Dictionary, originals: &BTreeSet<ObjectId>) -> Result<bool> {
    for category in ["XObject", "Pattern"] {
        let dict = objects.dictionary(resources, category)?;
        if dict.iter().any(|(_, o)| o.as_reference().is_some_and(|id| originals.contains(&id))) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Resources without those of the originals that the content does not use.
/// Many files list all images for every page.
fn pruned(
    objects: &Rewrite<'_, '_>,
    resources: &Dictionary,
    content: &[u8],
    originals: &BTreeSet<ObjectId>,
) -> Result<Dictionary> {
    let Ok(ops) = parse_content(content) else { return Ok(resources.clone()) };
    let used = used_resources(&ops);
    let mut out = resources.clone();
    for category in ["XObject", "Pattern"] {
        let dict = objects.dictionary(resources, category)?;
        let mut kept = Dictionary::new();
        for (name, object) in dict.iter() {
            let is_original = object.as_reference().is_some_and(|id| originals.contains(&id));
            if !is_original || used.contains(&(category, name.clone())) {
                kept.insert(name.clone(), object.clone());
            }
        }
        if kept.len() != dict.len() {
            out.set(category, kept);
        }
    }
    Ok(out)
}

/// Gives every page its own resources. `marked` pages have them already.
fn prune_pages(
    document: &Document<'_>,
    objects: &mut Rewrite<'_, '_>,
    pages: &[PageInfo],
    marked: &[ObjectId],
    originals: &BTreeSet<ObjectId>,
) -> Result<()> {
    let mut shared: Vec<(Dictionary, ObjectId)> = Vec::new();
    for page in pages.iter().filter(|p| !marked.contains(&p.id)) {
        let is_inherited = !page.dict.contains_key("Resources");
        let mut resources = page.resources.clone();
        if mentions(objects, &resources, originals)? {
            let content = document.page_content(page)?;
            resources = pruned(objects, &resources, &content, originals)?;
        } else if !is_inherited {
            continue;
        }
        let known = shared.iter().find(|(dict, _)| *dict == resources).map(|(_, id)| *id);
        let id = match known {
            Some(id) => id,
            None => {
                let id = objects.add(resources.clone());
                shared.push((resources, id));
                id
            }
        };
        let mut dict = page.dict.clone();
        dict.set("Resources", id);
        objects.set(page.id, dict);
    }
    // The nodes above.
    let mut next: Vec<ObjectId> = pages.iter().filter_map(|p| p.dict.get_reference("Parent")).collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = next.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(IndirectBody::Object(Object::Dictionary(mut node))) = objects.get(id)? else { continue };
        next.extend(node.get_reference("Parent"));
        if node.remove(b"Resources").is_some() {
            objects.set(id, node);
        }
    }
    Ok(())
}

/// Removes the streams of glyphs of Type 3 fonts, and the resources that only
/// they used.
fn remove_glyphs(objects: &mut Rewrite<'_, '_>, roots: &[(&str, ObjectId)], glyphs: BTreeSet<ObjectId>) -> Result<()> {
    let reachable = objects.reachable_ids(roots)?;
    objects.deleted.extend(&glyphs);
    for id in reachable {
        let Some(mut body) = objects.get(id)? else { continue };
        let changed = match &mut body {
            IndirectBody::Object(object) => remove_from_fonts(objects, object, &glyphs)?,
            IndirectBody::Stream(stream) => remove_from_entries(objects, &mut stream.dict, &glyphs)?,
        };
        if changed {
            objects.set(id, body);
        }
    }
    Ok(())
}

fn remove_from_fonts(objects: &Rewrite<'_, '_>, object: &mut Object, glyphs: &BTreeSet<ObjectId>) -> Result<bool> {
    match object {
        Object::Array(items) => {
            items.iter_mut().try_fold(false, |changed, o| Ok(remove_from_fonts(objects, o, glyphs)? || changed))
        }
        Object::Dictionary(dict) => remove_from_entries(objects, dict, glyphs),
        _ => Ok(false),
    }
}

fn remove_from_entries(objects: &Rewrite<'_, '_>, dict: &mut Dictionary, glyphs: &BTreeSet<ObjectId>) -> Result<bool> {
    let mut changed = false;
    for (_, value) in dict.iter_mut() {
        changed |= remove_from_fonts(objects, value, glyphs)?;
    }
    if !dict.contains_key("CharProcs") || !dict.contains_key("Resources") {
        return Ok(changed);
    }
    let procedures = objects.dictionary(dict, "CharProcs")?;
    if !procedures.iter().any(|(_, o)| o.as_reference().is_some_and(|id| glyphs.contains(&id))) {
        return Ok(changed);
    }
    let mut used = BTreeSet::new();
    for (_, procedure) in procedures.iter() {
        if let Some((_, stream)) = objects.stream(procedure)? {
            // What the resources of a damaged glyph are for is not known, but
            // it shows nothing.
            let ops = objects.decode(&stream).and_then(|content| parse_content(&content)).unwrap_or_default();
            used.extend(used_resources(&ops));
        }
    }
    let mut resources = objects.dictionary(dict, "Resources")?;
    for (category, value) in resources.iter_mut() {
        if let Object::Dictionary(entries) = objects.resolve(value)? {
            let mut kept = Dictionary::new();
            for (name, object) in entries.iter() {
                let is_used = used.iter().any(|(c, n)| c.as_bytes() == category.as_bytes() && n == name);
                if is_used || name.as_bytes().starts_with(b"Default") {
                    kept.insert(name.clone(), object.clone());
                }
            }
            *value = kept.into();
        }
    }
    dict.set("Resources", resources);
    Ok(true)
}

/// The same for form XObjects, patterns and appearances.
fn prune_streams(objects: &mut Rewrite<'_, '_>, root: ObjectId, originals: &BTreeSet<ObjectId>) -> Result<()> {
    if originals.is_empty() {
        return Ok(());
    }
    for (id, _) in objects.reachable(&[("", root)])? {
        let Some(IndirectBody::Stream(mut stream)) = objects.get(id)? else { continue };
        if !stream.dict.contains_key("Resources") {
            continue;
        }
        let resources = objects.dictionary(&stream.dict, "Resources")?;
        if mentions(objects, &resources, originals)?
            && let Ok(content) = objects.decode(&stream)
        {
            stream.dict.set("Resources", pruned(objects, &resources, &content, originals)?);
            objects.set(id, stream);
        }
    }
    Ok(())
}
