//! Writing annotations and their appearances (ISO 32000-2 12.5.5, 12.5.6).
//! The types are in [`crate::annotation`].

use crate::annotation::{
    Annotation, AnnotationBlend, AnnotationBorder, AnnotationId, AnnotationKind, Appearances, Caption, CurveKind,
    CurvedShape, FreeText, Leaders, LineEnding, LineShape, Overlay, Point, Quad, Stamp, TextMarkup,
};
use crate::annotation_shapes::{
    EndingShape, NOTE_SIZE, bounds, caret, cloud, cloud_radius, direction, ellipse_points, ending, grown, mark_text,
    note_icon, offset, paint, pilcrow, polyline, union,
};
use crate::appearance::{DefaultAppearance, DeviceColor, Frame, Shown, VariableText, rounded};
use crate::builder::{DocumentBuilder, ResourceKind};
use crate::content::{ContentBuilder, LineCap, LineJoin};
use crate::geometry::{Matrix, Rect, number, numbers};
use crate::graphics::{BlendMode, ExtGState, FormBuilder};
use crate::structure::err;
use crate::text::FontId;
use crate::transparency::TransparencyGroup;
use telchar_file::Version;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, Result, encode_text_string};

/// Annotation flags (Table 167).
pub(crate) mod flags {
    pub(crate) const INVISIBLE: i64 = 1;
    pub(crate) const HIDDEN: i64 = 1 << 1;
    pub(crate) const PRINT: i64 = 1 << 2;
    pub(crate) const NO_ZOOM: i64 = 1 << 3;
    pub(crate) const NO_ROTATE: i64 = 1 << 4;
    pub(crate) const NO_VIEW: i64 = 1 << 5;
    pub(crate) const READ_ONLY: i64 = 1 << 6;
    pub(crate) const LOCKED: i64 = 1 << 7;
    pub(crate) const TOGGLE_NO_VIEW: i64 = 1 << 8;
    pub(crate) const ALL: i64 = (1 << 10) - 1;
}

/// An annotation that is ready to be written, except for `P` and
/// `StructParent`, and its popup window.
pub(crate) struct Built {
    pub(crate) dict: Dictionary,
    pub(crate) popup: Option<(ObjectId, Dictionary)>,
}

/// A drawing on the page and the entries that describe it.
struct Drawing {
    rect: Rect,
    form: FormBuilder,
    entries: Dictionary,
}

impl Drawing {
    /// A drawing in page coordinates.
    fn new(rect: Rect) -> Self {
        Self { rect, form: FormBuilder::new(rect), entries: Dictionary::new() }
    }
}

fn color_array(color: Option<DeviceColor>) -> Result<Object> {
    color.map_or(Ok(()), DeviceColor::check)?;
    Ok(numbers(&color.map(DeviceColor::components).unwrap_or_default()))
}

fn point_array(points: &[Point]) -> Object {
    Object::Array(points.iter().flat_map(|p| [number(p.0), number(p.1)]).collect())
}

fn quad_array(quads: &[Quad]) -> Object {
    Object::Array(quads.iter().flat_map(|q| q.0).flat_map(|p| [number(p.0), number(p.1)]).collect())
}

fn ending_names((start, end): (LineEnding, LineEnding)) -> Object {
    Object::Array(vec![Object::name(start.name()), Object::name(end.name())])
}

/// `RD`: the differences at the left, top, right and bottom.
fn differences(outer: Rect, inner: Rect) -> Object {
    numbers(&[inner.llx - outer.llx, outer.ury - inner.ury, outer.urx - inner.urx, inner.lly - outer.lly])
}

pub(crate) fn check_rect(rect: Rect) -> Result<()> {
    if !rect.is_finite() || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Err(err("the rectangle of an annotation shall be finite and not empty (12.5.2)"));
    }
    Ok(())
}

fn check_points(points: &[Point], least: usize) -> Result<()> {
    if points.len() < least {
        return Err(err(format!("the annotation needs at least {least} points")));
    }
    if points.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return Err(err("the points of an annotation shall be finite"));
    }
    Ok(())
}

fn check_cloud(cloud: Option<f64>) -> Result<()> {
    match cloud {
        Some(i) if !(i > 0.0 && i <= 2.0) => {
            Err(err("the intensity of a cloudy border shall be between 0 and 2 (Table 169)"))
        }
        _ => Ok(()),
    }
}

/// `BE` (Table 169).
fn cloud_effect(intensity: f64) -> Dictionary {
    Dictionary::new().with("S", Object::name("C")).with("I", number(intensity))
}

/// Whether a reply or group can refer to an annotation with this dictionary.
pub(crate) fn check_reply(annotation: &Annotation, target: Option<&Dictionary>) -> Result<()> {
    let Some(reply) = annotation.reply else { return Ok(()) };
    let target = target.ok_or_else(|| err("IRT shall refer to an annotation of the same page (Table 172)"))?;
    if reply.group && target.contains_key("IRT") {
        return Err(err("the primary annotation of a group shall not have an IRT entry (12.5.6.2)"));
    }
    Ok(())
}

impl AnnotationBorder {
    /// `BS`, or `Border` if the corners are round (Table 166).
    pub(crate) fn to_entry(&self) -> Result<(&'static str, Object)> {
        if !self.width.is_finite() || self.width < 0.0 {
            return Err(err("the line width of an annotation shall not be negative (Table 168)"));
        }
        let Some((horizontal, vertical)) = self.corners else {
            return Ok(("BS", self.style.to_dictionary(self.width)?.into()));
        };
        if self.style.needs_rectangle() {
            return Err(err("only solid and dashed borders have round corners (Border, Table 166)"));
        }
        if !(horizontal.is_finite() && vertical.is_finite() && horizontal >= 0.0 && vertical >= 0.0) {
            return Err(err("the radii of corners shall not be negative (Border, Table 166)"));
        }
        self.style.check()?;
        let mut entry = vec![number(horizontal), number(vertical), number(self.width)];
        if !self.style.dashes().is_empty() {
            entry.push(numbers(self.style.dashes()));
        }
        Ok(("Border", Object::Array(entry)))
    }
}

impl Annotation {
    /// Whether this is a markup annotation (Table 171).
    pub(crate) fn is_markup(&self) -> bool {
        !matches!(self.kind, AnnotationKind::Watermark { .. } | AnnotationKind::PrinterMark { .. })
            && !self.is_multimedia()
    }

    /// Whether this plays media or shows 3D artwork.
    fn is_multimedia(&self) -> bool {
        matches!(self.kind, AnnotationKind::Screen(_) | AnnotationKind::Artwork(_) | AnnotationKind::RichMedia(_))
    }

    /// `BS` (Table 168).
    fn border(&self) -> Result<Dictionary> {
        self.border_style.to_dictionary(self.line_width)
    }

    fn rectangular_border(&self) -> AnnotationBorder {
        AnnotationBorder { width: self.line_width, style: self.border_style.clone(), corners: self.corners }
    }

    /// Whether the border has a form that only rectangles have.
    fn needs_rectangle(&self) -> bool {
        self.border_style.needs_rectangle() || self.corners.is_some()
    }

    /// The border of a rectangle or text box with this area.
    fn frame(&self, area: Rect, background: Option<DeviceColor>, border: Option<DeviceColor>) -> Frame {
        let corners = self.corners.unwrap_or_default();
        let style = self.border_style.clone();
        Frame { area, background, border, width: self.line_width, style, round: false, corners }
    }

    /// The blend mode of the appearance, and the one for `BM`.
    fn blend_modes(&self) -> (BlendMode, Option<BlendMode>) {
        match self.blend {
            Some(AnnotationBlend::Appearance(mode)) => (mode, None),
            Some(AnnotationBlend::Entry(mode)) => (BlendMode::Normal, Some(mode)),
            // Text stays readable below the colour.
            None if matches!(self.kind, AnnotationKind::Markup { markup: TextMarkup::Highlight, .. }) => {
                (BlendMode::Multiply, None)
            }
            None => (BlendMode::Normal, None),
        }
    }

    /// Checks the own appearances and the name of an own icon.
    fn check_appearances(&self) -> Result<()> {
        let Appearances { normal, rollover, down } = self.appearances;
        let has_form = matches!(
            self.kind,
            AnnotationKind::Projection { .. }
                | AnnotationKind::Watermark { .. }
                | AnnotationKind::PrinterMark { .. }
                | AnnotationKind::Stamp { stamp: Stamp::Snapshot(_), .. }
        ) || self.is_multimedia();
        if normal.is_some() && has_form {
            return Err(err("the type of the annotation already has a form that it shows"));
        }
        let interacts = rollover.is_some() || down.is_some();
        match self.kind {
            AnnotationKind::State(_) if interacts || normal.is_some() => {
                return Err(err("states of annotations are invisible (12.5.6.3)"));
            }
            AnnotationKind::PrinterMark { .. } if interacts => {
                return Err(err("printer's marks do not respond to the user (14.11.3, Table 167)"));
            }
            AnnotationKind::Projection { form: None, .. } if interacts => {
                return Err(err("an annotation with appearances shall have a normal one (Table 170)"));
            }
            _ => {}
        }
        if let Some(name) = &self.icon_name {
            if !matches!(self.kind, AnnotationKind::Note { .. } | AnnotationKind::File(_)) || normal.is_none() {
                return Err(err("own icons need an appearance, and are for notes and files (Tables 175 and 187)"));
            }
            if name.is_empty() {
                return Err(err("the name of an icon shall not be empty"));
            }
        }
        Ok(())
    }

    /// Selects colours, line width and dashes. Returns whether lines are
    /// visible.
    fn pen(&self, content: &mut ContentBuilder) -> bool {
        content.line_width(self.line_width).line_join(LineJoin::Round);
        if !self.border_style.dashes().is_empty() {
            content.dash(self.border_style.dashes(), 0.0);
        }
        if let Some(color) = self.color {
            color.stroke(content);
        }
        self.color.is_some() && self.line_width > 0.0
    }
}

fn brush(content: &mut ContentBuilder, color: Option<DeviceColor>) -> bool {
    if let Some(color) = color {
        color.fill(content);
    }
    color.is_some()
}

impl DocumentBuilder {
    /// Checks an annotation and draws its appearance. If this fails, the
    /// reserved `id` is an unused null object, and the document can still be
    /// finished.
    pub(crate) fn build_annotation(&mut self, annotation: &Annotation, id: ObjectId) -> Result<Built> {
        let built = self.try_build_annotation(annotation, id);
        if built.is_err() {
            self.set_object(id, Object::Null)?;
        }
        built
    }

    fn try_build_annotation(&mut self, annotation: &Annotation, id: ObjectId) -> Result<Built> {
        let a = annotation;
        let markup = a.is_markup();
        if !markup && (a.author.is_some() || a.subject.is_some() || a.created.is_some() || a.reply.is_some()) {
            return Err(err("author, subject, creation date and replies are for markup annotations (Table 172)"));
        }
        if !a.line_width.is_finite() || a.line_width < 0.0 {
            return Err(err("the line width of an annotation shall not be negative (Table 168)"));
        }
        if !(0.0..=1.0).contains(&a.opacity) {
            return Err(err("the opacity of an annotation shall be between 0 and 1 (Table 166)"));
        }
        let no_window = matches!(a.kind, AnnotationKind::FreeText(_) | AnnotationKind::State(_));
        if a.popup.is_some() && (!markup || no_window) {
            return Err(err("this type of annotation has no popup window (12.5.6.2)"));
        }

        a.check_appearances()?;
        a.border_style.check()?;
        let rectangular = match &a.kind {
            AnnotationKind::FreeText(text) => text.cloud.is_none(),
            AnnotationKind::Rectangle { cloud, .. } => cloud.is_none(),
            _ => false,
        };
        if a.needs_rectangle() && !rectangular {
            return Err(err("only rectangles and text boxes without clouds have such borders (12.5.4)"));
        }

        let mut bits = if a.print { flags::PRINT } else { 0 }
            | if a.hidden { flags::HIDDEN } else { 0 }
            | if a.locked { flags::LOCKED } else { 0 };
        let mut dict = Dictionary::new().with("Type", Object::name("Annot"));
        let (rect, entries, appearance) = match &a.kind {
            AnnotationKind::File(file) => {
                let entries = self.file_annotation(file, a.appearances.normal)?;
                let icon = entries.get_dictionary("AP").and_then(|ap| ap.get_reference("N"));
                (file.rect, entries, icon)
            }
            AnnotationKind::State(state) => {
                if a.author.is_none() || a.reply.is_none_or(|r| r.group) {
                    return Err(err("a state needs an author and the annotation that it is about (12.5.6.3)"));
                }
                bits |= flags::HIDDEN | flags::NO_ZOOM | flags::NO_ROTATE;
                let entries = Dictionary::new()
                    .with("Subtype", Object::name("Text"))
                    .with("State", encode_text_string(state.name()))
                    .with("StateModel", encode_text_string(state.model()));
                // An empty rectangle needs no appearance (Table 166).
                (Rect::new(0.0, 0.0, 0.0, 0.0), entries, None)
            }
            AnnotationKind::Projection { rect, form } => {
                self.require_2_0("projection annotations (12.5.6.24)")?;
                if !rect.is_finite() {
                    return Err(err("the rectangle of an annotation shall be finite (12.5.2)"));
                }
                form.map_or(Ok(()), |form| self.form_box(form).map(|_| ()))?;
                (*rect, Dictionary::new().with("Subtype", Object::name("Projection")), *form)
            }
            AnnotationKind::Watermark { rect, form, fixed_print } => {
                let mut entries = Dictionary::new().with("Subtype", Object::name("Watermark"));
                if let Some(fixed) = fixed_print {
                    let values = fixed.matrix.to_array();
                    if !values.iter().chain([&fixed.horizontal, &fixed.vertical]).all(|v| v.is_finite()) {
                        return Err(err("the position of a watermark shall be finite (Table 194)"));
                    }
                    entries.set(
                        "FixedPrint",
                        Dictionary::new()
                            .with("Type", Object::name("FixedPrint"))
                            .with("Matrix", numbers(&values))
                            .with("H", number(fixed.horizontal))
                            .with("V", number(fixed.vertical)),
                    );
                }
                self.form_box(*form)?;
                (*rect, entries, Some(*form))
            }
            AnnotationKind::PrinterMark { rect, form, name, alternatives } => {
                if !a.print || a.hidden || a.locked {
                    return Err(err("printer's marks shall be printed and not hidden or locked (14.11.3)"));
                }
                bits = flags::PRINT | flags::READ_ONLY;
                let mut entries = Dictionary::new().with("Subtype", Object::name("PrinterMark"));
                if let Some(name) = name {
                    entries.set("MN", Name::new(name.clone().into_bytes())?);
                }
                for (i, (state, other)) in alternatives.iter().enumerate() {
                    if state.is_empty() || state == "Default" || alternatives[..i].iter().any(|(s, _)| s == state) {
                        return Err(err("the appearances of a printer's mark need different names (14.11.3)"));
                    }
                    self.form_box(*other)?;
                }
                self.form_box(*form)?;
                (*rect, entries, Some(*form))
            }
            AnnotationKind::Stamp { rect, stamp: Stamp::Snapshot(form) } => {
                self.require_2_0("the intent of stamps (Table 184)")?;
                self.form_box(*form)?;
                let entries =
                    Dictionary::new().with("Subtype", Object::name("Stamp")).with("IT", Object::name("StampSnapshot"));
                (*rect, entries, Some(*form))
            }
            AnnotationKind::Screen(screen) => (screen.rect, screen.entries(self, id)?, Some(screen.form)),
            AnnotationKind::Artwork(artwork) => (artwork.rect, artwork.entries(self, id)?, Some(artwork.form)),
            AnnotationKind::RichMedia(media) => (media.rect, media.entries(self, id)?, Some(media.form)),
            _ => {
                if matches!(a.kind, AnnotationKind::Note { .. }) {
                    bits |= flags::NO_ZOOM | flags::NO_ROTATE;
                }
                let drawing = self.draw_annotation(a)?;
                check_rect(drawing.rect)?;
                let form = match a.appearances.normal {
                    Some(own) => own,
                    None => drawing.form.write(self)?,
                };
                (drawing.rect, drawing.entries, Some(form))
            }
        };
        for (key, value) in entries.iter() {
            dict.insert(key.clone(), value.clone());
        }
        if let Some(name) = &a.icon_name {
            dict.set("Name", Name::new(name.clone().into_bytes())?);
        }
        if !dict.contains_key("BS") && !dict.contains_key("Border") {
            // Without any entry, there would be a border of width 1.
            let drawn = matches!(a.kind, AnnotationKind::Redaction { .. }) && a.color.is_some();
            let width = if drawn { a.line_width } else { 0.0 };
            let corners = Some((0.0, 0.0));
            let (key, value) = AnnotationBorder { width, corners, ..a.rectangular_border() }.to_entry()?;
            dict.set(key, value);
        }
        a.measure_entries(self.version(), &mut dict)?;
        dict.set("Rect", rect.to_object());
        dict.set("F", bits);
        if let Some(form) = appearance {
            check_rect(rect)?;
            let (blend, entry) = a.blend_modes();
            if let Some(mode) = entry {
                self.require_2_0("the blend mode of an annotation (BM, Table 166)")?;
                dict.set("BM", Object::name(mode.name()));
            }
            let mut normal: Object = self.composited(form, rect, a.opacity, blend)?.into();
            if let AnnotationKind::PrinterMark { alternatives, .. } = &a.kind {
                if a.opacity < 1.0 {
                    return Err(err("printer's marks are opaque: make a transparent form instead (14.11.3)"));
                }
                if !alternatives.is_empty() {
                    let mut states = Dictionary::new().with("Default", normal);
                    for (name, form) in alternatives {
                        states.insert(Name::new(name.as_str())?, *form);
                    }
                    normal = states.into();
                    dict.set("AS", Object::name("Default"));
                }
            }
            let mut others = a.appearances;
            for form in [&mut others.rollover, &mut others.down].into_iter().flatten() {
                *form = self.composited(*form, rect, a.opacity, blend)?;
            }
            dict.set("AP", self.appearance_dictionary(normal, &others)?);
        }
        self.common_entries(a, &mut dict)?;

        let popup = match a.popup {
            None => None,
            Some(popup) => {
                check_rect(popup.rect)?;
                let window = self.reserve();
                dict.set("Popup", window);
                let entries = Dictionary::new()
                    .with("Type", Object::name("Annot"))
                    .with("Subtype", Object::name("Popup"))
                    .with("Rect", popup.rect.to_object())
                    .with("F", flags::PRINT | flags::NO_ZOOM | flags::NO_ROTATE)
                    .with("Parent", id)
                    .with("Open", popup.open);
                Some((window, entries))
            }
        };
        self.external_data(a, id, &mut dict)?;
        Ok(Built { dict, popup })
    }

    /// `ExData` (Tables 173, 324 and 332).
    fn external_data(&mut self, a: &Annotation, id: ObjectId, dict: &mut Dictionary) -> Result<()> {
        let kinds = [a.geographic, a.commented_view.is_some(), a.measurement.is_some()];
        match kinds.iter().filter(|used| **used).count() {
            0 => return Ok(()),
            1 if a.is_markup() => {}
            1 => return Err(err("only markup annotations have external data (Table 173)")),
            _ => return Err(err("an annotation belongs to geographic data, a 3D view or a measurement (Table 173)")),
        }
        let data = if let Some(view) = a.commented_view {
            self.commented_view(view)?
        } else if let Some(measurement) = a.measurement {
            if !matches!(a.kind, AnnotationKind::Projection { .. }) {
                return Err(err("the comment of a 3D measurement is a projection annotation (13.6.7.4)"));
            }
            self.measurement_comment(measurement, id)?
        } else {
            self.require_2_0("markup of geographic data (Table 173)")?;
            let data = Dictionary::new().with("Type", Object::name("ExData"));
            data.with("Subtype", Object::name("MarkupGeo"))
        };
        dict.set("ExData", data);
        Ok(())
    }

    /// An appearance dictionary (Table 170).
    pub(crate) fn appearance_dictionary(&self, normal: impl Into<Object>, others: &Appearances) -> Result<Dictionary> {
        let mut dict = Dictionary::new().with("N", normal);
        if let Some(Object::Reference(id)) = dict.get("N") {
            self.form_box(*id)?;
        }
        for (key, form) in [("R", others.rollover), ("D", others.down)] {
            if let Some(form) = form {
                self.form_box(form)?;
                dict.set(key, form);
            }
        }
        Ok(dict)
    }

    fn require_2_0(&self, what: &str) -> Result<()> {
        if self.version() < Version::PDF_2_0 { Err(err(format!("{what} requires PDF 2.0"))) } else { Ok(()) }
    }

    /// The entries of Tables 166 and 172.
    fn common_entries(&self, a: &Annotation, dict: &mut Dictionary) -> Result<()> {
        for (key, text) in
            [("Contents", &a.contents), ("T", &a.author), ("Subj", &a.subject), ("NM", &a.name), ("Lang", &a.language)]
        {
            let Some(text) = text else { continue };
            if key == "Lang" {
                self.require_2_0("the language of an annotation (Table 166)")?;
                crate::language::require_identifier(text)?;
            }
            // Paragraphs are separated by carriage returns (12.5.6.2).
            let text = text.replace("\r\n", "\r").replace('\n', "\r");
            dict.set(key, encode_text_string(&text));
        }
        for (key, date) in [("CreationDate", &a.created), ("M", &a.modified)] {
            if let Some(date) = date {
                dict.set(key, date.to_pdf_string());
            }
        }
        if let Some(rich) = &a.rich {
            if !a.is_markup() {
                return Err(err("only markup annotations have rich text (Table 172)"));
            }
            if a.contents.as_deref() != Some(&rich.plain_text()) {
                return Err(err("the contents of an annotation shall be the same as its rich text"));
            }
            match &a.kind {
                AnnotationKind::FreeText(text) => self.rich_entries(dict, &text.style, "RC", rich)?,
                _ => dict.set("RC", encode_text_string(&rich.to_xml()?)),
            }
        }
        match a.kind {
            AnnotationKind::Watermark { .. }
            | AnnotationKind::PrinterMark { .. }
            | AnnotationKind::Projection { .. }
            | AnnotationKind::State(_) => {}
            _ if a.color.is_none() && (a.is_multimedia() || matches!(a.kind, AnnotationKind::File(_))) => {}
            _ => dict.set("C", color_array(a.color)?),
        }
        if a.opacity < 1.0 && (a.is_markup() || self.version() >= Version::PDF_2_0) {
            dict.set("CA", number(a.opacity));
        }
        if let Some(reply) = a.reply {
            dict.set("IRT", reply.to.object);
            dict.set("RT", Object::name(if reply.group { "Group" } else { "R" }));
        }
        if let Some(visibility) = a.visibility {
            dict.set("OC", visibility.0);
        }
        Ok(())
    }

    /// The transformed bounding box of a form XObject (12.5.5).
    pub(crate) fn form_box(&self, id: ObjectId) -> Result<Rect> {
        let Some(IndirectBody::Stream(stream)) = self.object(id) else {
            return Err(err("the appearance of an annotation shall be a form XObject (12.5.5)"));
        };
        if !stream.dict.get_name("Subtype").is_some_and(|s| *s == "Form") {
            return Err(err("the appearance of an annotation shall be a form XObject (12.5.5)"));
        }
        let area = Rect::from_object(stream.dict.get("BBox").unwrap_or(&Object::Null))?;
        let matrix = match stream.dict.get("Matrix").and_then(Object::as_array) {
            Some([a, b, c, d, e, f]) => {
                let n = |o: &Object| o.as_number().unwrap_or(0.0);
                Matrix { a: n(a), b: n(b), c: n(c), d: n(d), e: n(e), f: n(f) }
            }
            _ => Matrix::translate(0.0, 0.0),
        };
        let corners = Quad::from(area).0.map(|(x, y)| matrix.apply(x, y));
        let area = bounds(corners).unwrap_or(area);
        check_rect(area)?;
        Ok(area)
    }

    /// An appearance that composites `form` as a whole with this opacity and
    /// blend mode. Viewers ignore `CA` and `BM` if there is an appearance.
    pub(crate) fn composited(
        &mut self,
        form: ObjectId,
        rect: Rect,
        opacity: f64,
        blend: BlendMode,
    ) -> Result<ObjectId> {
        if opacity >= 1.0 && blend == BlendMode::Normal {
            return Ok(form);
        }
        let inner = self.form_box(form)?;
        let state = self.add_ext_gstate(&ExtGState {
            blend_mode: Some(blend),
            stroke_alpha: Some(opacity),
            fill_alpha: Some(opacity),
            ..ExtGState::default()
        })?;
        // The form is composited as a whole if it is a group.
        let mut group = FormBuilder::new(rect);
        let content = group.resources().add(ResourceKind::XObject, form);
        let to = Matrix::translate(-inner.llx, -inner.lly)
            .then(&Matrix::scale(rect.width() / inner.width(), rect.height() / inner.height()))
            .then(&Matrix::translate(rect.llx, rect.lly));
        if inner != rect {
            group.content().transform(to);
        }
        group.content().draw_xobject(&content);
        group.set_group(TransparencyGroup { color_space: None, isolated: false, knockout: false });
        let group = group.write(self)?;

        let mut outer = FormBuilder::new(rect);
        let state = outer.resources().add(ResourceKind::ExtGState, state);
        let group = outer.resources().add(ResourceKind::XObject, group);
        outer.content().graphics_state(&state).draw_xobject(&group);
        outer.write(self)
    }

    fn draw_annotation(&mut self, a: &Annotation) -> Result<Drawing> {
        match &a.kind {
            AnnotationKind::Note { position, icon, open } => {
                let (x, y) = *position;
                let (width, height) = match a.appearances.normal {
                    None => (NOTE_SIZE, NOTE_SIZE),
                    Some(own) => self.form_box(own).map(|area| (area.width(), area.height()))?,
                };
                let rect = Rect { llx: x, lly: y - height, urx: x + width, ury: y };
                let mut d = Drawing::new(rect);
                d.form = FormBuilder::new(Rect::from_size(NOTE_SIZE, NOTE_SIZE));
                note_icon(d.form.content(), *icon, a.color);
                d.entries = Dictionary::new()
                    .with("Subtype", Object::name("Text"))
                    .with("Name", Object::name(icon.name()))
                    .with("Open", *open);
                Ok(d)
            }
            AnnotationKind::FreeText(text) => self.draw_free_text(a, text),
            AnnotationKind::Line(line) => self.draw_line(a, line),
            AnnotationKind::Rectangle { rect, interior, cloud } => {
                draw_shape(a, "Square", *rect, *interior, *cloud, false)
            }
            AnnotationKind::Ellipse { rect, interior, cloud } => {
                draw_shape(a, "Circle", *rect, *interior, *cloud, true)
            }
            AnnotationKind::Polygon { vertices, interior, cloud: intensity } => {
                check_points(vertices, 3)?;
                check_cloud(*intensity)?;
                let radius = intensity.map_or(0.0, cloud_radius);
                let around = bounds(vertices.iter().copied()).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                let mut d = Drawing::new(grown(around, radius + (a.line_width / 2.0).max(0.5)));
                d.entries.set("Subtype", Object::name("Polygon"));
                d.entries.set("Vertices", point_array(vertices));
                d.entries.set("BS", a.border()?);
                d.entries.set("IC", color_array(*interior)?);
                let content = d.form.content();
                let (stroked, filled) = (a.pen(content), brush(content, *interior));
                if let Some(intensity) = intensity {
                    d.entries.set("BE", cloud_effect(*intensity));
                    d.entries.set("IT", Object::name("PolygonCloud"));
                    cloud(content, vertices, radius);
                } else {
                    polyline(content, vertices);
                    content.close_path();
                }
                paint(content, stroked, filled);
                Ok(d)
            }
            AnnotationKind::PolyLine { vertices, endings, interior } => {
                check_points(vertices, 2)?;
                let (shapes, points) = with_endings(vertices, *endings, a.line_width);
                let mut d = Drawing::new(drawn_area(&shapes, vertices, a.line_width)?);
                d.entries.set("Subtype", Object::name("PolyLine"));
                d.entries.set("Vertices", point_array(vertices));
                d.entries.set("LE", ending_names(*endings));
                d.entries.set("BS", a.border()?);
                d.entries.set("IC", color_array(*interior)?);
                draw_path(d.form.content(), a, &points, &shapes, *interior);
                Ok(d)
            }
            AnnotationKind::Curve(shape) => self.draw_curve(a, shape),
            AnnotationKind::Markup { markup, quads } => {
                let corners: Vec<Point> = quads.iter().flat_map(|q| q.0).collect();
                check_points(&corners, 4)?;
                let area = bounds(corners).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                let mut d = Drawing::new(area);
                d.entries.set("Subtype", Object::name(markup.name()));
                d.entries.set("QuadPoints", quad_array(quads));
                let content = d.form.content();
                if let Some(color) = a.color {
                    color.fill(content);
                    color.stroke(content);
                    quads.iter().for_each(|q| mark_text(content, *markup, q));
                }
                Ok(d)
            }
            AnnotationKind::Caret { rect, paragraph } => {
                check_rect(*rect)?;
                let mut d = Drawing::new(*rect);
                d.entries.set("Subtype", Object::name("Caret"));
                let mut mark = *rect;
                if *paragraph {
                    mark.urx = rect.llx + rect.width() * 0.6;
                    d.entries.set("RD", differences(*rect, mark));
                    d.entries.set("Sy", Object::name("P"));
                }
                let content = d.form.content();
                if let Some(color) = a.color {
                    color.fill(content);
                    color.stroke(content);
                    caret(content, mark);
                    if *paragraph {
                        pilcrow(content, Rect { llx: rect.llx + rect.width() * 0.65, ..*rect });
                    }
                }
                Ok(d)
            }
            AnnotationKind::Stamp { rect, stamp } => self.draw_stamp(a, *rect, stamp),
            AnnotationKind::Ink { lines } => {
                if lines.is_empty() {
                    return Err(err("a drawing needs at least one line (InkList, Table 185)"));
                }
                lines.iter().try_for_each(|line| check_points(line, 1))?;
                let around = bounds(lines.iter().flatten().copied()).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                let mut d = Drawing::new(grown(around, (a.line_width / 2.0).max(0.5)));
                d.entries.set("Subtype", Object::name("Ink"));
                d.entries.set("InkList", Object::Array(lines.iter().map(|line| point_array(line)).collect()));
                d.entries.set("BS", a.border()?);
                let content = d.form.content();
                if a.pen(content) {
                    content.line_cap(LineCap::Round);
                    for line in lines {
                        polyline(content, line);
                        if let [(x, y)] = line[..] {
                            // A dot.
                            content.line_to(x, y);
                        }
                    }
                    content.stroke();
                }
                Ok(d)
            }
            AnnotationKind::Redaction { areas, interior, overlay, form } => {
                let corners: Vec<Point> = areas.iter().flat_map(|q| q.0).collect();
                check_points(&corners, 4)?;
                let around = bounds(corners).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                let mut d = Drawing::new(grown(around, (a.line_width / 2.0).max(0.5)));
                d.entries.set("Subtype", Object::name("Redact"));
                d.entries.set("QuadPoints", quad_array(areas));
                if let Some([r, g, b]) = interior {
                    d.entries.set("IC", color_array(Some(DeviceColor::Rgb(*r, *g, *b)))?);
                }
                if let Some(overlay) = overlay {
                    self.overlay_entries(overlay, &mut d.entries)?;
                }
                if let Some(form) = form {
                    self.form_box(*form)?;
                    d.entries.set("RO", *form);
                }
                let content = d.form.content();
                if a.pen(content) {
                    for area in areas {
                        polyline(content, &area.0);
                        content.close_path();
                    }
                    content.stroke();
                }
                Ok(d)
            }
            // Built without a drawing.
            AnnotationKind::State(_)
            | AnnotationKind::File(_)
            | AnnotationKind::Projection { .. }
            | AnnotationKind::Watermark { .. }
            | AnnotationKind::PrinterMark { .. }
            | AnnotationKind::Screen(_)
            | AnnotationKind::Artwork(_)
            | AnnotationKind::RichMedia(_) => Err(err("this type of annotation is not drawn")),
        }
    }

    fn draw_curve(&self, a: &Annotation, shape: &CurvedShape) -> Result<Drawing> {
        self.require_2_0("the entry Path (Tables 181 and 185)")?;
        let CurvedShape { kind, path, endings, interior } = shape;
        path.check()?;
        if *kind != CurveKind::PolyLine && *endings != (LineEnding::None, LineEnding::None) {
            return Err(err("only polylines have line endings (Table 181)"));
        }
        if *kind == CurveKind::Ink && interior.is_some() {
            return Err(err("drawings have no interior colour (Table 185)"));
        }
        let (shapes, line) = path.with_endings(*endings, a.line_width);
        let area = shapes.iter().filter_map(EndingShape::bounds).fold(path.bounds(), union);
        let mut d = Drawing::new(grown(area, (a.line_width / 2.0).max(0.5)));
        d.entries.set("Path", path.to_object());
        d.entries.set("BS", a.border()?);
        let content = d.form.content();
        match kind {
            CurveKind::Polygon => {
                d.entries.set("Subtype", Object::name("Polygon"));
                d.entries.set("Vertices", point_array(&path.points()));
                d.entries.set("IC", color_array(*interior)?);
                let (stroked, filled) = (a.pen(content), brush(content, *interior));
                path.draw(content);
                content.close_path();
                paint(content, stroked, filled);
            }
            CurveKind::PolyLine => {
                d.entries.set("Subtype", Object::name("PolyLine"));
                d.entries.set("Vertices", point_array(&path.points()));
                d.entries.set("LE", ending_names(*endings));
                d.entries.set("IC", color_array(*interior)?);
                let (stroked, filled) = (a.pen(content), brush(content, *interior));
                if stroked {
                    line.draw(content);
                    content.stroke();
                }
                if !a.border_style.dashes().is_empty() {
                    content.dash(&[], 0.0);
                }
                shapes.iter().for_each(|s| s.draw(content, stroked, filled));
            }
            CurveKind::Ink => {
                d.entries.set("Subtype", Object::name("Ink"));
                d.entries.set("InkList", Object::Array(vec![point_array(&path.points())]));
                if a.pen(content) {
                    content.line_cap(LineCap::Round);
                    path.draw(content);
                    content.stroke();
                }
            }
        }
        Ok(d)
    }

    fn overlay_entries(&mut self, overlay: &Overlay, entries: &mut Dictionary) -> Result<()> {
        self.field_font(&overlay.style)?.text.encode(&overlay.text)?;
        self.style_entries(entries, &overlay.style)?;
        self.form.fonts_in_use = true;
        entries.set("OverlayText", encode_text_string(&overlay.text));
        if overlay.repeat {
            entries.set("Repeat", true);
        }
        Ok(())
    }

    fn draw_free_text(&mut self, a: &Annotation, text: &FreeText) -> Result<Drawing> {
        check_rect(text.rect)?;
        check_cloud(text.cloud)?;
        if text.typewriter && text.callout.is_some() {
            return Err(err("typed text has no callout line (IT, Table 177)"));
        }
        let mut entries = Dictionary::new().with("Subtype", Object::name("FreeText"));
        self.style_entries(&mut entries, &text.style)?;
        self.form.fonts_in_use = true;
        let (key, value) = a.rectangular_border().to_entry()?;
        entries.set(key, value);
        let width = a.line_width;

        // The box with the text, inside of the arcs of a cloud.
        let mut inner = text.rect;
        let mut radius = 0.0;
        if let Some(intensity) = text.cloud {
            radius = cloud_radius(intensity).min(text.rect.width().min(text.rect.height()) / 6.0);
            inner = grown(text.rect, -(radius + width / 2.0));
            check_rect(inner)?;
            entries.set("BE", cloud_effect(intensity));
        }
        let mut rect = text.rect;
        let mut line = None;
        if let Some(callout) = &text.callout {
            let mut points = vec![callout.target];
            points.extend(callout.knee);
            points.push(callout.end);
            check_points(&points, 2)?;
            let (shapes, shortened) = with_endings(&points, (callout.ending, LineEnding::None), width);
            rect = union(rect, drawn_area(&shapes, &points, width)?);
            entries.set("CL", point_array(&points));
            entries.set("LE", Object::name(callout.ending.name()));
            line = Some((shapes, shortened));
        }
        let intent = match (text.typewriter, &text.callout) {
            (true, _) => "FreeTextTypeWriter",
            (_, Some(_)) => "FreeTextCallout",
            _ => "FreeText",
        };
        entries.set("IT", Object::name(intent));
        if inner != rect {
            entries.set("RD", differences(rect, inner));
        }

        let mut d = Drawing { entries, ..Drawing::new(rect) };
        let content = d.form.content();
        if let Some((shapes, points)) = line {
            let pen = Annotation { color: Some(text.style.color), ..Annotation::new(a.kind.clone()) };
            draw_path(content, &Annotation { line_width: width, ..pen }, &points, &shapes, None);
        }
        let border = (width > 0.0).then_some(text.style.color);
        let frame = a.frame(inner, a.color, border);
        // Inside of round corners: 1 - cos 45° of the radius.
        let round = (frame.corners.0.min(inner.width() / 2.0)).max(frame.corners.1.min(inner.height() / 2.0)) * 0.293;
        let margin = if text.cloud.is_none() { frame.margin().max(round) } else { 0.0 };
        if text.cloud.is_some() {
            content.save();
            let filled = brush(content, a.color);
            let stroked = Annotation { color: border, ..a.clone() }.pen(content);
            cloud(content, &Quad::from(inner).0, radius);
            paint(content, stroked, filled);
            content.restore();
        } else {
            frame.draw(content);
        }

        if let Some(rich) = &a.rich {
            if !self.draw_rich_text(&mut d.form, inner, margin, &text.style, rich, true)? {
                return Err(err("the text does not fit into the rectangle of the annotation"));
            }
            return Ok(d);
        }
        let shown = a.contents.clone().unwrap_or_default();
        let font = self.field_font(&text.style)?;
        let da = DefaultAppearance::to_bytes(&font.name, text.style.size, text.style.color)?;
        let variable = VariableText {
            appearance: &DefaultAppearance::parse(&da)?,
            font: &font.text,
            resource: &font.name,
            area: inner,
            margin,
            alignment: text.style.alignment as i64,
        };
        if !variable.draw(d.form.content(), &Shown::Paragraphs(shown))? {
            return Err(err("the text does not fit into the rectangle of the annotation"));
        }
        d.form.resources().insert(ResourceKind::Font, font.name.clone(), font.id)?;
        Ok(d)
    }

    fn draw_line(&mut self, a: &Annotation, line: &LineShape) -> Result<Drawing> {
        check_points(&[line.start, line.end], 2)?;
        let towards = direction(line.start, line.end);
        let width = a.line_width;
        let mut entries = Dictionary::new()
            .with("Subtype", Object::name("Line"))
            .with("L", point_array(&[line.start, line.end]))
            .with("LE", ending_names(line.endings))
            .with("BS", a.border()?)
            .with("IC", color_array(line.interior)?);

        // The line proper and its leader lines (Figure 80).
        let mut ends = [line.start, line.end];
        let mut leaders = Vec::new();
        if let Some(Leaders { length, extension, offset: gap }) = line.leaders {
            if !(length.is_finite() && extension >= 0.0 && extension.is_finite() && gap >= 0.0 && gap.is_finite()) {
                return Err(err("the lengths of leader lines shall not be negative (Table 178)"));
            }
            let sign = if length < 0.0 { -1.0 } else { 1.0 };
            for end in &mut ends {
                let at = |across: f64| offset(*end, towards, 0.0, across * sign);
                leaders.push([at(gap), at(gap + length.abs() + extension)]);
                *end = at(gap + length.abs());
            }
            for (key, value) in [("LL", length), ("LLE", extension), ("LLO", gap)] {
                entries.set(key, number(value));
            }
        }
        let is_arrow = |e| {
            matches!(
                e,
                LineEnding::OpenArrow
                    | LineEnding::ClosedArrow
                    | LineEnding::ReverseOpenArrow
                    | LineEnding::ReverseClosedArrow
            )
        };
        if line.dimension {
            entries.set("IT", Object::name("LineDimension"));
        } else if is_arrow(line.endings.0) || is_arrow(line.endings.1) {
            entries.set("IT", Object::name("LineArrow"));
        }

        let (shapes, mut points) = with_endings(&ends, line.endings, width);
        let mut rect = drawn_area(&shapes, &ends, width)?;
        if let Some(area) = bounds(leaders.iter().flatten().copied()) {
            rect = union(rect, grown(area, width / 2.0));
        }
        let caption = match &line.caption {
            None => None,
            Some(caption) => {
                let text = a.contents.as_deref().unwrap_or_default();
                if text.trim().is_empty() {
                    return Err(err("a caption shows the contents of the annotation, which are missing (Table 178)"));
                }
                entries.set("Cap", true);
                entries.set("CP", Object::name(if caption.above { "Top" } else { "Inline" }));
                if caption.offset != (0.0, 0.0) {
                    entries.set("CO", numbers(&[caption.offset.0, caption.offset.1]));
                }
                let placed = self.place_caption(caption, text, ends, width)?;
                rect = union(rect, placed.area.bounds());
                Some(placed)
            }
        };

        let mut d = Drawing { entries, ..Drawing::new(rect) };
        if let Some(Placed { gap: Some(gap), .. }) = &caption
            && let [first, last] = points[..]
        {
            points = vec![first, gap[0], gap[1], last];
        }
        let content = d.form.content();
        content.save();
        draw_path(content, a, &points, &shapes, line.interior);
        if a.color.is_some() && width > 0.0 {
            for [from, to] in leaders {
                content.move_to(from.0, from.1).line_to(to.0, to.1).stroke();
            }
        }
        content.restore();
        if let Some(Placed { matrix, text, font, size, .. }) = caption {
            let shaped = self.shape(font, &text)?;
            let name = d.form.resources().add(ResourceKind::Font, self.font_object(font)?);
            let content = d.form.content();
            a.color.unwrap_or(DeviceColor::BLACK).fill(content);
            content.begin_text().font(&name, size).text_matrix(matrix).show(&shaped).end_text();
        }
        Ok(d)
    }

    fn place_caption(&self, caption: &Caption, text: &str, ends: [Point; 2], line_width: f64) -> Result<Placed> {
        let (along, across) = caption.offset;
        if !(caption.size > 0.0 && caption.size.is_finite() && along.is_finite() && across.is_finite()) {
            return Err(err("the size of a caption shall be positive and its offset finite"));
        }
        let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let size = caption.size;
        let width = self.measure(caption.font, &text, size)?;
        let metrics = self.font(caption.font)?.metrics();
        let em = f64::from(metrics.units_per_em);
        let scale = |v: i16| f64::from(v) / em * size;
        let towards = direction(ends[0], ends[1]);
        let length = (ends[1].0 - ends[0].0).hypot(ends[1].1 - ends[0].1);
        let space = size * 0.3;
        let above = caption.above || width + 2.0 * space > length;
        let base = if above {
            line_width / 2.0 + 1.0 - scale(metrics.descent.min(0))
        } else {
            -scale(metrics.cap_height) / 2.0
        };
        let start = offset(ends[0], towards, (length - width) / 2.0 + along, base + across);
        let angle = towards.1.atan2(towards.0);
        let corner = offset(start, towards, 0.0, scale(metrics.descent.min(0)));
        let height = scale(metrics.ascent) - scale(metrics.descent.min(0));
        let gap = (!above && across == 0.0).then(|| {
            let from = ((length - width) / 2.0 + along - space).clamp(0.0, length);
            let to = ((length + width) / 2.0 + along + space).clamp(0.0, length);
            [offset(ends[0], towards, from, 0.0), offset(ends[0], towards, to, 0.0)]
        });
        Ok(Placed {
            matrix: Matrix::rotate(angle).then(&Matrix::translate(start.0, start.1)),
            area: Quad::rotated(corner.0, corner.1, width, height, angle),
            gap,
            text,
            font: caption.font,
            size,
        })
    }

    fn draw_stamp(&mut self, a: &Annotation, rect: Rect, stamp: &Stamp) -> Result<Drawing> {
        check_rect(rect)?;
        let mut d = Drawing::new(rect);
        d.entries.set("Subtype", Object::name("Stamp"));
        match stamp {
            Stamp::Image(image) => {
                self.require_2_0("the intent of stamps (Table 184)")?;
                if !crate::image::is_image(self.object(*image)) {
                    return Err(err("the stamp shall show an image XObject"));
                }
                d.entries.set("IT", Object::name("StampImage"));
                let name = d.form.resources().add(ResourceKind::XObject, *image);
                d.form.content().draw_image(&name, rect.llx, rect.lly, rect.width(), rect.height());
            }
            Stamp::Text { name, text, font } => {
                d.entries.set("Name", Name::new(name.name().as_bytes().to_vec())?);
                let border = (rect.height() * 0.06).min(rect.width() * 0.06);
                let shaped = self.shape(*font, text)?;
                let metrics = self.font(*font)?.metrics();
                let em = f64::from(metrics.units_per_em);
                let cap = f64::from(metrics.cap_height.max(1)) / em;
                let width = shaped.width(1.0);
                let free = grown(rect, -2.5 * border);
                let size = (free.height() * 0.75 / cap).min(if width > 0.0 { free.width() / width } else { 1.0 });
                let resource = d.form.resources().add(ResourceKind::Font, self.font_object(*font)?);
                let content = d.form.content();
                let Some(color) = a.color else { return Err(err("a stamp with text needs a colour")) };
                color.stroke(content);
                color.fill(content);
                content.line_width(border);
                rounded(content, grown(rect, -border), border * 2.5, border * 2.5);
                content.stroke();
                if size > 0.0 && width > 0.0 {
                    let x = (rect.llx + rect.urx - width * size) / 2.0;
                    let y = (rect.lly + rect.ury - cap * size) / 2.0;
                    content.begin_text().font(&resource, size).move_text(x, y).show(&shaped).end_text();
                }
            }
            Stamp::Snapshot(_) => return Err(err("this stamp is not drawn")),
        }
        Ok(d)
    }
}

/// A caption in its place.
struct Placed {
    matrix: Matrix,
    area: Quad,
    /// Where the line is interrupted.
    gap: Option<[Point; 2]>,
    text: String,
    font: FontId,
    size: f64,
}

fn draw_shape(
    a: &Annotation,
    subtype: &'static str,
    rect: Rect,
    interior: Option<DeviceColor>,
    intensity: Option<f64>,
    round: bool,
) -> Result<Drawing> {
    check_rect(rect)?;
    check_cloud(intensity)?;
    let mut d = Drawing::new(rect);
    d.entries.set("Subtype", Object::name(subtype));
    let (key, value) = a.rectangular_border().to_entry()?;
    d.entries.set(key, value);
    d.entries.set("IC", color_array(interior)?);
    if a.needs_rectangle() {
        a.frame(rect, interior, a.color).draw(d.form.content());
        return Ok(d);
    }
    let content = d.form.content();
    let (stroked, filled) = (a.pen(content), brush(content, interior));
    let half = if stroked { a.line_width / 2.0 } else { 0.0 };
    if let Some(intensity) = intensity {
        let radius = cloud_radius(intensity).min(rect.width().min(rect.height()) / 6.0);
        let inner = grown(rect, -(radius + half));
        check_rect(inner)?;
        d.entries.set("BE", cloud_effect(intensity));
        d.entries.set("RD", differences(rect, inner));
        if round {
            cloud(content, &ellipse_points(inner, 1.95 * radius), radius);
        } else {
            cloud(content, &Quad::from(inner).0, radius);
        }
    } else {
        let inner = grown(rect, -half);
        check_rect(inner)?;
        if round {
            let (x, y) = ((inner.llx + inner.urx) / 2.0, (inner.lly + inner.ury) / 2.0);
            content.ellipse(x, y, inner.width() / 2.0, inner.height() / 2.0);
        } else {
            content.rectangle(inner);
        }
    }
    paint(content, stroked, filled);
    Ok(d)
}

/// The endings of a line, and the line between them.
fn with_endings(points: &[Point], endings: (LineEnding, LineEnding), width: f64) -> ([EndingShape; 2], Vec<Point>) {
    let mut line = points.to_vec();
    let mut end = |style, at: usize, from: usize| {
        let towards = direction(points[from], points[at]);
        let (shape, shorter) = ending(style, points[at], towards, width);
        let length = (points[at].0 - points[from].0).hypot(points[at].1 - points[from].1);
        line[at] = offset(points[at], towards, -shorter.min(length), 0.0);
        shape
    };
    let last = points.len() - 1;
    let shapes = [end(endings.0, 0, 1), end(endings.1, last, last - 1)];
    (shapes, line)
}

/// The area of a line with its endings.
fn drawn_area(shapes: &[EndingShape; 2], points: &[Point], width: f64) -> Result<Rect> {
    let area = bounds(points.iter().copied()).ok_or_else(|| err("the annotation has no points"))?;
    let area = shapes.iter().filter_map(EndingShape::bounds).fold(area, union);
    Ok(grown(area, (width / 2.0).max(0.5)))
}

/// Draws a line with its endings. Points that come in pairs after a caption
/// was cut out are separate lines.
fn draw_path(
    content: &mut ContentBuilder,
    a: &Annotation,
    points: &[Point],
    shapes: &[EndingShape; 2],
    interior: Option<DeviceColor>,
) {
    let stroked = a.pen(content);
    let filled = brush(content, interior);
    if stroked {
        let is_cut = matches!(&a.kind, AnnotationKind::Line(_)) && points.len() == 4;
        if is_cut {
            polyline(content, &points[..2]);
            polyline(content, &points[2..]);
        } else {
            polyline(content, points);
        }
        content.stroke();
    }
    if !a.border_style.dashes().is_empty() {
        content.dash(&[], 0.0);
    }
    shapes.iter().for_each(|s| s.draw(content, stroked, filled));
}

impl AnnotationId {
    pub(crate) fn new(object: ObjectId) -> Self {
        Self { object, existing: false }
    }
}
