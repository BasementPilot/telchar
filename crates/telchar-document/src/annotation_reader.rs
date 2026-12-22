//! Reading annotations, and adding them to existing documents (ISO 32000-2
//! 12.5) as incremental updates.

use crate::annotation::{Annotation, AnnotationBorder, AnnotationId, Point, Quad};
use crate::annotation_path::CurvedPath;
use crate::annotation_writer::check_reply;
use crate::appearance::{BorderStyle, DeviceColor};
use crate::artwork::{CommentedView, is_view_comment, markup_data};
use crate::builder::DocumentBuilder;
use crate::field_font::FieldFontEntry;
use crate::fields::form;
use crate::form_reader::rich_text;
use crate::geometry::Rect;
use crate::navigation::Targets;
use crate::reader::{Document, PageInfo, existing};
use crate::rich_text::RichText;
use crate::signature::AllowedChanges;
use crate::structure::{Resolved, err};
use crate::text::FontId;
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::{Access, IncrementalUpdate, PdfFile, Random};
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, ObjectId, PdfDate, Result, read_text_string};

/// An annotation as read from a page.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationInfo {
    /// Its identifier; `None` if the dictionary is directly in `Annots`.
    pub id: Option<AnnotationId>,
    /// `Subtype`, such as `Highlight` (Table 171).
    pub subtype: String,
    /// The rectangle.
    pub rect: Rect,
    /// `Contents`: the text or a description.
    pub contents: Option<String>,
    /// `RC`: the text with formats, if it can be read.
    pub rich: Option<RichText>,
    /// `T`: who added it.
    pub author: Option<String>,
    /// `Subj`
    pub subject: Option<String>,
    /// `NM`
    pub name: Option<String>,
    /// `CreationDate`, if it is valid.
    pub created: Option<PdfDate>,
    /// `M`, which may be any text. [`PdfDate::parse`] reads proper dates.
    pub modified: Option<String>,
    /// `C`
    pub color: Option<DeviceColor>,
    /// `CA`
    pub opacity: f64,
    /// `F` (Table 167).
    pub flags: i64,
    /// `IRT`: the annotation that this one answers or belongs to.
    pub reply_to: Option<AnnotationId>,
    /// Whether `reply_to` is the primary annotation of a group.
    pub grouped: bool,
    /// `State`, if this says what the author thinks of `reply_to`.
    pub state: Option<String>,
    /// `Popup`: the window of this annotation.
    pub popup: Option<AnnotationId>,
    /// Whether it has an appearance.
    pub has_appearance: bool,
    /// Whether it has another appearance while the cursor is above it, and
    /// while the mouse button is pressed.
    pub interaction: (bool, bool),
    /// `QuadPoints`: the areas of marked text.
    pub quads: Vec<Quad>,
    /// The points of lines, polygons and drawings. Curves are represented by
    /// several points.
    pub paths: Vec<Vec<Point>>,
    /// `Path`: the path of a polygon, polyline or drawing with curves.
    pub curve: Option<CurvedPath>,
    /// The border (`BS` or `Border`); a solid line of width 1 without an
    /// entry. Viewers ignore it if there is an appearance.
    pub border: AnnotationBorder,
    /// `BM`: the blend mode. Viewers that do not know the entry ignore it.
    pub blend_mode: Option<String>,
    /// `Name`: the icon of a note or file, or the name of a stamp.
    pub icon: Option<String>,
    /// `H`: what happens while the mouse button is pressed, such as `P`
    /// (Table 176).
    pub highlight: Option<String>,
    /// All entries.
    pub dict: Dictionary,
}

pub(crate) fn numbers_of(file: &PdfFile<'_>, object: Option<&Object>) -> Result<Option<Vec<f64>>> {
    let Some(Object::Array(items)) = object.map(|o| file.resolve(o)).transpose()? else { return Ok(None) };
    items.iter().map(|o| Ok(file.resolve(o)?.as_number())).collect()
}

pub(crate) fn points(values: &[f64]) -> Vec<Point> {
    values.as_chunks().0.iter().map(|&[x, y]| (x, y)).collect()
}

pub(crate) fn text(file: &PdfFile<'_>, dict: &Dictionary, key: &str) -> Result<Option<String>> {
    match dict.get(key).map(|o| file.resolve(o)).transpose()? {
        Some(Object::String(s)) => Ok(Some(read_text_string(s.as_bytes()))),
        _ => Ok(None),
    }
}

/// The corners counterclockwise from the start of the text. Many programs
/// write them line by line: first the upper, then the lower corners.
pub(crate) fn points_of_quad(values: &[f64]) -> Option<Quad> {
    let [a, b, c, d] = points(values)[..] else { return None };
    // The edges from b to c and from d to a cross in that order.
    let side = |p: Point, q: Point, r: Point| (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0);
    let crossed = side(b, c, d) * side(b, c, a) < 0.0 && side(d, a, b) * side(d, a, c) < 0.0;
    Some(Quad(if crossed { [c, d, b, a] } else { [a, b, c, d] }))
}

/// The entries of `Annots` of a page.
pub(crate) fn annotation_list(file: &PdfFile<'_>, page: &PageInfo) -> Result<Vec<Object>> {
    let list = page.dict.get("Annots").map(|o| file.resolve(o)).transpose()?;
    Ok(list.as_ref().and_then(Object::as_array).unwrap_or_default().to_vec())
}

/// Changes the list of annotations of a page in an update. `added` also says
/// which annotations are comments on 3D views, which come last. `entries`
/// are set in the page as well.
pub(crate) fn update_annotations(
    file: &PdfFile<'_>,
    update: &mut IncrementalUpdate<'_, '_>,
    page: &PageInfo,
    removed: &BTreeSet<ObjectId>,
    added: &[(ObjectId, bool)],
    entries: Dictionary,
) -> Result<()> {
    let mut list = match page.dict.get("Annots").map(|o| file.resolve(o)).transpose()? {
        None | Some(Object::Null) => Vec::new(),
        Some(Object::Array(items)) => items,
        Some(_) => return Err(err("Annots shall be an array (Table 31)")),
    };
    list.retain(|o| !o.as_reference().is_some_and(|id| removed.contains(&id)));
    let is_comment =
        |o: &Object| file.resolve(o).is_ok_and(|o| o.as_dictionary().is_some_and(|d| is_view_comment(Some(file), d)));
    let end = list.iter().position(is_comment).unwrap_or(list.len());
    let of = |comments: bool| added.iter().filter(move |(_, c)| *c == comments).map(|(id, _)| Object::from(*id));
    list.splice(end..end, of(false));
    list.extend(of(true));
    let mut dict = page.dict.clone();
    match existing(file, page.dict.get("Annots")) {
        Some(id) => update.set(id, Object::Array(list))?,
        None => dict.set("Annots", Object::Array(list)),
    }
    for (key, value) in entries.iter() {
        dict.insert(key.clone(), value.clone());
    }
    if dict != page.dict {
        update.set(page.id, dict)?;
    }
    Ok(())
}

/// `Path` (Tables 181 and 185), if it is valid.
fn read_path(file: &PdfFile<'_>, dict: &Dictionary) -> Result<Option<CurvedPath>> {
    let Some(Object::Array(segments)) = dict.get("Path").map(|o| file.resolve(o)).transpose()? else { return Ok(None) };
    let segments = segments.iter().map(|s| numbers_of(file, Some(s))).collect::<Result<Option<Vec<_>>>>()?;
    Ok(segments.and_then(|s| CurvedPath::from_operands(&s)))
}

/// The border of an annotation: `BS`, otherwise `Border` (Table 166).
fn read_border(file: &PdfFile<'_>, dict: &Dictionary) -> Result<AnnotationBorder> {
    if let Some(Object::Dictionary(bs)) = dict.get("BS").map(|o| file.resolve(o)).transpose()? {
        let width = bs.get("W").map(|o| file.resolve(o)).transpose()?.and_then(|o| o.as_number()).unwrap_or(1.0);
        let style = bs.get("S").map(|o| file.resolve(o)).transpose()?;
        let style = style.as_ref().and_then(Object::as_name).map(Name::as_bytes);
        return Ok(AnnotationBorder::new(width, BorderStyle::from_entries(style, numbers_of(file, bs.get("D"))?)));
    }
    let Some(Object::Array(items)) = dict.get("Border").map(|o| file.resolve(o)).transpose()? else {
        return Ok(AnnotationBorder::default());
    };
    let value = |i: usize, default| {
        let value = items.get(i).map(|o| file.resolve(o)).transpose()?;
        Ok::<_, Error>(value.and_then(|o| o.as_number()).unwrap_or(default))
    };
    let (horizontal, vertical) = (value(0, 0.0)?, value(1, 0.0)?);
    let dashes = numbers_of(file, items.get(3))?.filter(|d| !d.is_empty());
    Ok(AnnotationBorder {
        width: value(2, 1.0)?,
        style: dashes.map_or(BorderStyle::Solid, BorderStyle::Dashed),
        corners: (horizontal > 0.0 && vertical > 0.0).then_some((horizontal, vertical)),
    })
}

impl Document<'_> {
    /// The annotations of a page in their order (12.5.2), including links,
    /// widgets and popup windows. Entries that are no annotations are
    /// skipped; [`Document::check`] reports them.
    pub fn annotations(&self, page: &PageInfo) -> Result<Vec<AnnotationInfo>> {
        let mut out = Vec::new();
        for object in annotation_list(self.file(), page)? {
            let Object::Dictionary(dict) = self.file().resolve(&object)? else { continue };
            if dict.get_name("Subtype").is_some() {
                out.push(self.annotation_info(object.as_reference(), dict)?);
            }
        }
        Ok(out)
    }

    pub(crate) fn annotation_info(&self, id: Option<ObjectId>, dict: Dictionary) -> Result<AnnotationInfo> {
        let file = self.file();
        let existing = |object| AnnotationId { object, existing: true };
        let get = |key: &str| dict.get(key).map(|o| file.resolve(o)).transpose();
        let name = |key: &str| Ok::<_, Error>(get(key)?.as_ref().and_then(Object::as_name).cloned());
        let numbers = |key: &str| numbers_of(file, dict.get(key));
        let shown = |key: &str| Ok::<_, Error>(name(key)?.map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()));
        let mut paths = Vec::new();
        // Vertices and InkList are ignored if there is a path.
        let curve = read_path(file, &dict)?;
        if let Some(curve) = &curve {
            paths.push(curve.points());
        } else {
            for key in ["L", "Vertices"] {
                paths.extend(numbers(key)?.map(|v| points(&v)));
            }
            if let Some(Object::Array(lines)) = get("InkList")? {
                for line in &lines {
                    paths.extend(numbers_of(file, Some(line))?.map(|v| points(&v)));
                }
            }
        }
        let ap = get("AP")?.and_then(|ap| ap.as_dictionary().cloned()).unwrap_or_default();
        let created = text(file, &dict, "CreationDate")?;
        Ok(AnnotationInfo {
            id: id.map(existing),
            subtype: name("Subtype")?.map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned()).unwrap_or_default(),
            rect: Rect::from_object(&get("Rect")?.unwrap_or(Object::Null))?,
            contents: text(file, &dict, "Contents")?,
            rich: rich_text(file, dict.get("RC"))?,
            author: text(file, &dict, "T")?,
            subject: text(file, &dict, "Subj")?,
            name: text(file, &dict, "NM")?,
            created: created.and_then(|d| PdfDate::parse(&d).ok()),
            modified: text(file, &dict, "M")?,
            color: numbers("C")?.and_then(|v| DeviceColor::from_components(&v)),
            opacity: get("CA")?.and_then(|o| o.as_number()).unwrap_or(1.0),
            flags: get("F")?.and_then(|o| o.as_integer()).unwrap_or(0),
            reply_to: dict.get_reference("IRT").map(existing),
            grouped: name("RT")?.is_some_and(|n| n == "Group"),
            state: text(file, &dict, "State")?,
            popup: dict.get_reference("Popup").map(existing),
            has_appearance: ap.contains_key("N"),
            interaction: (ap.contains_key("R"), ap.contains_key("D")),
            curve,
            border: read_border(file, &dict)?,
            blend_mode: shown("BM")?,
            icon: shown("Name")?,
            highlight: shown("H")?,
            quads: numbers("QuadPoints")?
                .unwrap_or_default()
                .as_chunks::<8>()
                .0
                .iter()
                .filter_map(|q| points_of_quad(q))
                .collect(),
            paths,
            dict: dict.clone(),
        })
    }

    /// Begins to add or remove annotations. See [`Annotator`].
    ///
    /// Fails if the encryption of the document or a signature does not
    /// permit that.
    pub fn annotate(&self) -> Result<Annotator<'_, '_>> {
        if let Some(encryption) = self.file().encryption()
            && encryption.access != Access::Owner
            && !encryption.permissions.annotate
        {
            return Err(Error::new(
                ErrorKind::InvalidPassword,
                "the file does not permit annotations; open it with the owner password (Table 22)",
            ));
        }
        if self.allowed_changes()? < AllowedChanges::Annotate {
            return Err(err("a signature does not permit annotations (12.8.2.2)"));
        }
        let mut builder = DocumentBuilder::with_version(self.version());
        builder.form.first_font = self.form_font_names()?;
        let pages = self.pages()?;
        Ok(Annotator {
            document: self,
            page_ids: vec![None; pages.len()],
            pages,
            builder,
            existing: BTreeMap::new(),
            added: Vec::new(),
            removed: BTreeSet::new(),
            tagged: Vec::new(),
            random: None,
            text_font: None,
        })
    }

    /// The default resources of the form (`DR`) and their fonts.
    fn form_fonts(&self, form: &Dictionary) -> Result<(Dictionary, Dictionary)> {
        let resources = self.resolved_dictionary(form, "DR")?.unwrap_or_default();
        let fonts = self.resolved_dictionary(&resources, "Font")?.unwrap_or_default();
        Ok((resources, fonts))
    }

    /// The highest number of a font `FF1`, `FF2`, … in the form.
    fn form_font_names(&self) -> Result<usize> {
        let Some(form) = form(self.file(), self.catalog())? else { return Ok(0) };
        let (_, fonts) = self.form_fonts(&form)?;
        let number = |name: &Name| std::str::from_utf8(name.as_bytes().strip_prefix(b"FF")?).ok()?.parse().ok();
        Ok(fonts.iter().filter_map(|(name, _)| number(name)).max().unwrap_or(0).min(1_000_000))
    }
}

/// Adds annotations to an existing document, and removes them.
///
/// ```no_run
/// # fn example(pdf: &[u8]) -> Result<Vec<u8>, telchar_syntax::Error> {
/// use telchar_document::{Annotation, AnnotationState, Document, Rect, TextMarkup};
///
/// let document = Document::open(pdf)?;
/// let mut annotator = document.annotate()?;
/// let marked = Annotation::markup(TextMarkup::StrikeOut, [Rect::new(72.0, 700.0, 130.0, 712.0)]);
/// let marked = annotator.add(0, marked.with_author("Ada"))?;
/// annotator.add(0, Annotation::state(AnnotationState::Accepted, "Grace", marked))?;
/// annotator.finish()
/// # }
/// ```
///
/// Fonts, images and forms for annotations are created with the builder
/// that [`Annotator::builder`] returns. In tagged documents, annotations that
/// [`Annotator::add`] adds are artifacts; [`Annotator::add_tagged`] adds them
/// to the structure.
pub struct Annotator<'d, 'a> {
    pub(crate) document: &'d Document<'a>,
    pages: Vec<PageInfo>,
    /// Holds the new objects.
    pub(crate) builder: DocumentBuilder,
    /// Identifiers in the builder that stand for pages.
    page_ids: Vec<Option<ObjectId>>,
    /// Identifiers in the builder that stand for objects of the document.
    existing: BTreeMap<ObjectId, ObjectId>,
    /// New annotations with their page, and their popup windows.
    pub(crate) added: Vec<(usize, ObjectId)>,
    pub(crate) removed: BTreeSet<ObjectId>,
    /// New annotations that belong to the structure: page, annotation and
    /// structure element.
    pub(crate) tagged: Vec<(usize, ObjectId, ObjectId)>,
    random: Option<Random>,
    /// For the text of imported annotations without appearance.
    pub(crate) text_font: Option<FontId>,
}

impl std::fmt::Debug for Annotator<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Annotator")
            .field("added", &self.added.len())
            .field("removed", &self.removed)
            .finish_non_exhaustive()
    }
}

impl Annotator<'_, '_> {
    /// Creates fonts, images and form XObjects for the new annotations.
    /// Pages and layers cannot be added.
    pub fn builder(&mut self) -> &mut DocumentBuilder {
        &mut self.builder
    }

    /// Supplies random numbers for encrypted documents instead of those of
    /// the operating system.
    pub fn set_random(&mut self, random: Random) -> &mut Self {
        self.random = Some(random);
        self
    }

    /// The font for the text boxes, stamps and captions that
    /// [`Annotator::import`] draws, from [`Annotator::builder`]. Its licence
    /// shall permit editing, see [`DocumentBuilder::add_field_font`].
    pub fn set_text_font(&mut self, font: FontId) -> &mut Self {
        self.text_font = Some(font);
        self
    }

    /// The identifier in the builder that stands for an object of the file.
    pub(crate) fn placeholder(&mut self, object: ObjectId) -> ObjectId {
        if let Some((&id, _)) = self.existing.iter().find(|(_, o)| **o == object) {
            return id;
        }
        let id = self.builder.reserve();
        self.existing.insert(id, object);
        id
    }

    /// The identifier in the builder that stands for a page.
    pub(crate) fn page_placeholder(&mut self, page: usize) -> Result<ObjectId> {
        let object = self.page(page)?.id;
        let id = self.page_ids[page].unwrap_or_else(|| self.placeholder(object));
        self.page_ids[page] = Some(id);
        Ok(id)
    }

    pub(crate) fn page(&self, page: usize) -> Result<&PageInfo> {
        self.pages.get(page).ok_or_else(|| err(format!("the document has no page {page}")))
    }

    /// Adds an annotation to a page, counted from 0.
    pub fn add(&mut self, page: usize, mut annotation: Annotation) -> Result<AnnotationId> {
        let file = self.document.file();
        let info = self.page(page)?;
        let on_page = annotation_list(file, info)?;
        if annotation.visibility.is_some() {
            return Err(err("annotations that are added to a document cannot use layers (8.11.4.2)"));
        }
        if let Some(name) = &annotation.name
            && self.names_on_page(page)?.iter().any(|(other, _)| other == name)
        {
            return Err(err("the name NM of an annotation shall be unique on its page (Table 166)"));
        }
        if let Some(mut reply) = annotation.reply {
            let target = if reply.to.existing {
                let id = reply.to.object;
                let found = !self.removed.contains(&id) && on_page.iter().any(|o| o.as_reference() == Some(id));
                let dict = found.then(|| file.get_dictionary(id)).transpose()?;
                reply.to.object = self.placeholder(id);
                dict
            } else if self.added.contains(&(page, reply.to.object)) {
                Some(self.builder.object_dictionary(reply.to.object)?.clone())
            } else {
                None
            };
            annotation.reply = Some(reply);
            check_reply(&annotation, target.as_ref())?;
        }
        // The model of a comment can be in the document already.
        let commented = annotation.commented_view.filter(|v| v.annotation.existing);
        let data = commented.map(|view| self.existing_view(view, &on_page)).transpose()?;
        if data.is_some() {
            annotation.commented_view = None;
            if !annotation.is_markup() || annotation.geographic || annotation.measurement.is_some() {
                return Err(err("only markup annotations are comments on 3D views, and nothing else (Table 173)"));
            }
        }
        let parent = self.page_placeholder(page)?;
        let id = self.builder.reserve();
        let mut built = self.builder.build_annotation(&annotation, id)?;
        if let Some(data) = data {
            built.dict.set("ExData", data);
        }
        self.builder.set_object(id, built.dict.with("P", parent))?;
        self.added.push((page, id));
        if let Some((window, dict)) = built.popup {
            self.builder.set_object(window, dict.with("P", parent))?;
            self.added.push((page, window));
        }
        Ok(AnnotationId::new(id))
    }

    /// `ExData` for a comment on a view of a 3D annotation of the document
    /// (Table 324).
    fn existing_view(&mut self, comment: CommentedView, on_page: &[Object]) -> Result<Dictionary> {
        let file = self.document.file();
        let id = comment.annotation.object;
        if self.removed.contains(&id) || !on_page.iter().any(|o| o.as_reference() == Some(id)) {
            return Err(err("the comment and the 3D annotation shall be on the same page (3DA, Table 324)"));
        }
        let Some((stream, artwork)) = self.document.artwork_stream(&file.get_dictionary(id)?)? else {
            return Err(err("the comment is not about a 3D annotation (3DA, Table 324)"));
        };
        let views = artwork.dict.get("VA").map(|o| file.resolve(o)).transpose()?;
        let view = views.as_ref().and_then(Object::as_array).and_then(|v| v.get(comment.view));
        // Viewers only show the comment while this very object is shown.
        let view = view.and_then(Object::as_reference).ok_or_else(|| {
            err(format!("the 3D artwork {stream} has no view {} that a comment can refer to", comment.view))
        })?;
        let checksum = telchar_file::md5::md5(&self.document.stream_data(&artwork)?);
        Ok(markup_data(self.placeholder(id), self.placeholder(view), checksum))
    }

    /// Removes an annotation of the document, its window, all replies to it,
    /// and the members of its group.
    ///
    /// Widgets belong to form fields and cannot be removed. An annotation
    /// that belongs to the logical structure is removed from it, along with
    /// its `Annot` element if nothing else is in it.
    pub fn remove(&mut self, annotation: AnnotationId) -> Result<&mut Self> {
        if !annotation.existing {
            return Err(err("only annotations of the original document can be removed"));
        }
        let file = self.document.file();
        let mut on_page = Vec::new();
        for page in &self.pages {
            let list: Vec<ObjectId> = annotation_list(file, page)?.iter().filter_map(Object::as_reference).collect();
            if list.contains(&annotation.object) {
                on_page = list;
                break;
            }
        }
        if on_page.is_empty() {
            return Err(err(format!("{} is not an annotation of the document", annotation.object)));
        }
        // Replies and windows go together with their annotation.
        let mut followers: BTreeMap<ObjectId, Vec<ObjectId>> = BTreeMap::new();
        for &id in &on_page {
            // Some files list annotations that do not exist.
            let Object::Dictionary(dict) = file.resolve(&id.into())? else { continue };
            let is_window = dict.get_name("Subtype").is_some_and(|s| *s == "Popup");
            let parent = dict.get_reference("Parent").filter(|_| is_window);
            for other in [dict.get_reference("IRT"), parent].into_iter().flatten() {
                followers.entry(other).or_default().push(id);
            }
        }
        let mut removed = BTreeSet::new();
        let mut next = vec![annotation.object];
        while let Some(id) = next.pop() {
            if removed.insert(id) {
                next.extend(followers.remove(&id).unwrap_or_default());
            }
        }
        for &id in &removed {
            let dict = file.get_dictionary(id)?;
            if dict.get_name("Subtype").is_some_and(|s| *s == "Widget") {
                return Err(err("widget annotations belong to form fields and cannot be removed (12.5.6.19)"));
            }
            if dict.contains_key("StructParent") {
                self.structure_of_removed()?;
            }
        }
        if self.existing.iter().any(|(_, object)| removed.contains(object)) {
            return Err(err("the annotation has a new reply"));
        }
        self.removed.append(&mut removed);
        Ok(self)
    }

    /// The actions of new screen annotations, which can refer to everything
    /// that is new and to the pages and fields of the document.
    fn write_actions(&mut self) -> Result<()> {
        if self.builder.names.has_renditions() {
            return Err(err("renditions with a name cannot be added to an existing document (Renditions, 7.7.4)"));
        }
        let used = self.builder.media.actions.values().any(|a| a.activate.is_some() || !a.events.is_empty());
        if !used {
            return Ok(());
        }
        let pages = (0..self.pages.len()).map(|page| self.page_placeholder(page)).collect::<Result<Vec<_>>>()?;
        let fields = self.document.form()?.map(|f| f.fields).unwrap_or_default();
        let fields = fields.into_iter().map(|f| f.name).collect();
        let added: BTreeSet<ObjectId> = self.added.iter().map(|(_, id)| *id).collect();
        let (structure, known) = (Resolved::default(), self.builder.known(added.clone(), fields));
        let targets = Targets { pages: &pages, structure: &structure, known: &known };
        for id in added {
            let mut dict = self.builder.object_dictionary(id)?.clone();
            self.builder.write_annotation_actions(id, targets, &mut dict)?;
            *self.builder.object_dictionary(id)? = dict;
        }
        Ok(())
    }

    /// Writes the document with the changes as an incremental update.
    pub fn finish(mut self) -> Result<Vec<u8>> {
        let file = self.document.file();
        if self.added.is_empty() && self.removed.is_empty() {
            return Ok(file.input().to_vec());
        }
        let structure = self.number_tagged()?;
        self.write_actions()?;
        let mut update = IncrementalUpdate::new(file);
        if let Some(random) = self.random.take() {
            update.set_random(random);
        }
        let mut roots: Vec<ObjectId> = self.added.iter().map(|(_, id)| *id).collect();
        let fonts: Vec<(Name, ObjectId)> = if self.builder.form.fonts_in_use {
            self.builder.form.fonts.iter().flat_map(FieldFontEntry::objects).collect()
        } else {
            Vec::new()
        };
        roots.extend(fonts.iter().map(|(_, id)| *id));
        let mut comments = Vec::with_capacity(self.added.len());
        for (_, id) in &self.added {
            comments.push(is_view_comment(None, self.builder.object_dictionary(*id)?));
        }
        let builder = std::mem::take(&mut self.builder);
        let ids = builder.copy_all(&roots, &self.existing, &mut update)?;
        let (annotations, font_ids) = ids.split_at(self.added.len());
        if let Some(change) = structure {
            let numbers = self.added.iter().map(|(_, id)| *id).zip(annotations.iter().copied()).collect();
            self.write_structure(change, &numbers, &mut update)?;
        }

        let mut catalog = self.document.catalog().clone();
        if !fonts.is_empty() {
            let mut form = form(file, &catalog)?.unwrap_or_default();
            let (mut resources, mut all) = self.document.form_fonts(&form)?;
            for ((name, _), id) in fonts.iter().zip(font_ids) {
                all.insert(name.clone(), *id);
            }
            resources.set("Font", all);
            form.set("DR", resources);
            if !form.contains_key("Fields") {
                form.set("Fields", Object::Array(Vec::new()));
            }
            match existing(file, catalog.get("AcroForm")) {
                Some(id) => update.set(id, form)?,
                None => {
                    catalog.set("AcroForm", form);
                    update.set(self.document.catalog_id(), catalog)?;
                }
            }
        }

        // Structure order for keyboard navigation (Table 31), as far as no
        // signature covers the page.
        let tagged = self.document.is_tagged()? && self.document.signatures()?.is_empty();
        for (index, page) in self.pages.iter().enumerate() {
            let on_page = self.added.iter().zip(annotations.iter().zip(&comments)).filter(|((on, _), _)| *on == index);
            let added: Vec<(ObjectId, bool)> = on_page.map(|(_, (id, comment))| (*id, *comment)).collect();
            let touched = annotation_list(file, page)?
                .iter()
                .any(|o| o.as_reference().is_some_and(|id| self.removed.contains(&id)));
            if added.is_empty() && !touched {
                continue;
            }
            let mut entries = Dictionary::new();
            if tagged && !page.dict.contains_key("Tabs") {
                entries.set("Tabs", Object::name("S"));
            }
            update_annotations(file, &mut update, page, &self.removed, &added, entries)?;
        }
        for &id in &self.removed {
            update.delete(id)?;
        }
        update.write()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quads_in_other_orders() {
        let expected = Quad::from(Rect::new(1.0, 2.0, 11.0, 6.0));
        // The order of the standard, and the one of many programs.
        assert_eq!(points_of_quad(&[1.0, 2.0, 11.0, 2.0, 11.0, 6.0, 1.0, 6.0]), Some(expected));
        assert_eq!(points_of_quad(&[1.0, 6.0, 11.0, 6.0, 1.0, 2.0, 11.0, 2.0]), Some(expected));
        assert_eq!(points_of_quad(&[1.0, 2.0]), None);
    }
}
