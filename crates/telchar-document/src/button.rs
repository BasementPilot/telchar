//! Push-buttons with icons (ISO 32000-2 12.7.5.2.2, 12.5.6.19): captions and
//! icons for the normal, rollover and down appearance, and how they share the
//! space of the widget (Tables 192 and 250).
//!
//! ```
//! use telchar_document::{CaptionPosition, DocumentBuilder, FormBuilder, FillRule, PushButton, Rect, TextStyle};
//! # fn example(doc: &mut DocumentBuilder, style: TextStyle) -> Result<PushButton, telchar_syntax::Error> {
//! let mut disc = FormBuilder::new(Rect::from_size(10.0, 10.0));
//! disc.content().fill_rgb(0.8, 0.0, 0.0).ellipse(5.0, 5.0, 5.0, 5.0).fill(FillRule::NonZero);
//! let disc = doc.add_form(disc)?;
//! Ok(PushButton::new(style, "Record", None).with_icon(disc, CaptionPosition::Right).with_down_caption("Recording"))
//! # }
//! ```

use crate::action::Action;
use crate::annotation::Quad;
use crate::annotation_shapes::bounds;
use crate::appearance::{DeviceColor, Frame, VariableText, read_frame, rotated};
use crate::content::{ContentBuilder, FillRule};
use crate::fdf::{FdfAppearance, FdfFace, define_copy};
use crate::form::{PushButton, TextStyle};
use crate::form_reader::{FormFiller, text_of};
use crate::geometry::{Matrix, Rect, number};
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use std::collections::BTreeMap;
use telchar_file::{FdfFile, IncrementalUpdate, PdfFile};
use telchar_filters::flate_stream;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, Result, Stream};

/// Where the caption of a push-button is (`TP`, Table 192).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptionPosition {
    /// There is no icon.
    #[default]
    NoIcon = 0,
    /// The caption is not shown, only the icon.
    NoCaption = 1,
    /// Below the icon.
    Below = 2,
    /// Above the icon.
    Above = 3,
    /// To the right of the icon.
    Right = 4,
    /// To the left of the icon.
    Left = 5,
    /// On the icon.
    Overlaid = 6,
}

impl CaptionPosition {
    fn from_number(number: i64) -> Option<Self> {
        let all = [Self::NoIcon, Self::NoCaption, Self::Below, Self::Above, Self::Right, Self::Left, Self::Overlaid];
        all.get(usize::try_from(number).ok()?).copied()
    }
}

/// When an icon is scaled (`SW`, Table 250).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconScaling {
    /// Always.
    #[default]
    Always,
    /// If it is bigger than its space.
    IfBigger,
    /// If it is smaller than its space.
    IfSmaller,
    /// Never.
    Never,
}

/// How the icon of a push-button fills its space (Table 250).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconFit {
    /// `SW`: when it is scaled.
    pub scaling: IconScaling,
    /// `S`: whether it keeps its proportions.
    pub proportional: bool,
    /// `A`: the parts of the remaining space at the left and at the bottom.
    pub position: (f64, f64),
    /// `FB`: whether it may cover the border.
    pub over_border: bool,
}

impl Default for IconFit {
    /// As large as possible, in the middle.
    fn default() -> Self {
        Self { scaling: IconScaling::Always, proportional: true, position: (0.5, 0.5), over_border: false }
    }
}

impl IconFit {
    pub(crate) fn check(&self) -> Result<()> {
        let valid = [self.position.0, self.position.1].iter().all(|v| (0.0..=1.0).contains(v));
        if valid { Ok(()) } else { Err(err("the position of an icon shall be between 0.0 and 1.0 (Table 250)")) }
    }

    /// The entries that differ from the defaults.
    pub(crate) fn to_dictionary(self) -> Dictionary {
        let mut d = Dictionary::new();
        match self.scaling {
            IconScaling::Always => {}
            IconScaling::IfBigger => d.set("SW", Object::name("B")),
            IconScaling::IfSmaller => d.set("SW", Object::name("S")),
            IconScaling::Never => d.set("SW", Object::name("N")),
        }
        if !self.proportional {
            d.set("S", Object::name("A"));
        }
        if self.position != (0.5, 0.5) {
            d.set("A", Object::Array(vec![number(self.position.0), number(self.position.1)]));
        }
        if self.over_border {
            d.set("FB", true);
        }
        d
    }

    /// Reads an icon fit dictionary. `resolve` follows references.
    pub(crate) fn read(dict: &Dictionary, resolve: &dyn Fn(&Object) -> Result<Object>) -> Result<Self> {
        let get = |key: &str| dict.get(key).map_or(Ok(Object::Null), resolve);
        let name = |object: &Object| object.as_name().map(|n| n.as_bytes().to_vec());
        let bad = |key: &str| err(format!("{key} of an icon fit dictionary is not valid (Table 250)"));
        let mut out = Self::default();
        match get("SW")? {
            Object::Null => {}
            value => {
                out.scaling = match name(&value).as_deref() {
                    Some(b"A") => IconScaling::Always,
                    Some(b"B") => IconScaling::IfBigger,
                    Some(b"S") => IconScaling::IfSmaller,
                    Some(b"N") => IconScaling::Never,
                    _ => return Err(bad("SW")),
                }
            }
        }
        match get("S")? {
            Object::Null => {}
            value => {
                out.proportional = match name(&value).as_deref() {
                    Some(b"A") => false,
                    Some(b"P") => true,
                    _ => return Err(bad("S")),
                }
            }
        }
        match get("A")? {
            Object::Null => {}
            Object::Array(values) => {
                let values: Vec<Object> = values.iter().map(resolve).collect::<Result<_>>()?;
                let [Some(x), Some(y)] = values.iter().map(Object::as_number).collect::<Vec<_>>()[..] else {
                    return Err(bad("A"));
                };
                out.position = (x, y);
                out.check()?;
            }
            _ => return Err(bad("A")),
        }
        match get("FB")? {
            Object::Null => {}
            Object::Boolean(over) => out.over_border = over,
            _ => return Err(bad("FB")),
        }
        Ok(out)
    }

    /// Where an icon with the box `icon` goes within `space`.
    pub(crate) fn place(&self, icon: Rect, space: Rect) -> Matrix {
        let (w, h) = (icon.width(), icon.height());
        let (across, up) = (space.width() / w, space.height() / h);
        let is_scaled = match self.scaling {
            IconScaling::Always => true,
            IconScaling::IfBigger => across < 1.0 || up < 1.0,
            IconScaling::IfSmaller => across > 1.0 && up > 1.0,
            IconScaling::Never => false,
        };
        let (across, up) = match (is_scaled, self.proportional) {
            (false, _) => (1.0, 1.0),
            (true, false) => (across, up),
            (true, true) => (across.min(up), across.min(up)),
        };
        let x = space.llx + (space.width() - w * across) * self.position.0;
        let y = space.lly + (space.height() - h * up) * self.position.1;
        Matrix::translate(-icon.llx, -icon.lly).then(&Matrix::scale(across, up)).then(&Matrix::translate(x, y))
    }
}

/// What a push-button shows instead of its normal caption and icon.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ButtonFace {
    /// The caption; `None` is the normal one.
    pub caption: Option<String>,
    /// The icon; `None` is the normal one.
    pub icon: Option<ObjectId>,
}

impl PushButton {
    /// A button with a caption.
    #[must_use]
    pub fn new(style: TextStyle, caption: impl Into<String>, action: Option<Action>) -> Self {
        Self {
            style,
            caption: caption.into(),
            action,
            icon: None,
            rollover: ButtonFace::default(),
            down: ButtonFace::default(),
            position: CaptionPosition::NoIcon,
            fit: IconFit::default(),
        }
    }

    /// Sets the icon, a form XObject from
    /// [`DocumentBuilder::add_form`](crate::DocumentBuilder::add_form), and
    /// the place of the caption.
    #[must_use]
    pub fn with_icon(mut self, icon: ObjectId, position: CaptionPosition) -> Self {
        (self.icon, self.position) = (Some(icon), position);
        self
    }

    /// Sets how icons fill their space.
    #[must_use]
    pub fn with_fit(mut self, fit: IconFit) -> Self {
        self.fit = fit;
        self
    }

    /// Sets the caption while the cursor is over the button.
    #[must_use]
    pub fn with_rollover_caption(mut self, caption: impl Into<String>) -> Self {
        self.rollover.caption = Some(caption.into());
        self
    }

    /// Sets the caption while the button is pressed.
    #[must_use]
    pub fn with_down_caption(mut self, caption: impl Into<String>) -> Self {
        self.down.caption = Some(caption.into());
        self
    }

    /// Sets the icon while the cursor is over the button.
    #[must_use]
    pub fn with_rollover_icon(mut self, icon: ObjectId) -> Self {
        self.rollover.icon = Some(icon);
        self
    }

    /// Sets the icon while the button is pressed.
    #[must_use]
    pub fn with_down_icon(mut self, icon: ObjectId) -> Self {
        self.down.icon = Some(icon);
        self
    }
}

/// Other colours of a widget while the cursor is over it, or while it is
/// pressed. `None` is the normal colour.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WidgetLook {
    /// The background.
    pub background: Option<DeviceColor>,
    /// The border, if the widget has one.
    pub border: Option<DeviceColor>,
    /// The caption, or the mark of a check box or radio button.
    pub text: Option<DeviceColor>,
}

/// The spaces of the caption and of the icon in a button. `room` is the space
/// that the caption takes next to the icon: width and height.
pub(crate) fn spaces(
    frame: &Frame,
    position: CaptionPosition,
    fit: &IconFit,
    room: (f64, f64),
) -> (Option<Rect>, Option<Rect>) {
    let by = frame.margin();
    let a = frame.area;
    let inner =
        Rect { llx: a.llx + by, lly: a.lly + by, urx: (a.urx - by).max(a.llx + by), ury: (a.ury - by).max(a.lly + by) };
    let outer = if fit.over_border { a } else { inner };
    let (w, h) = (room.0.min(inner.width()), room.1.min(inner.height()));
    match position {
        CaptionPosition::NoIcon => (Some(a), None),
        CaptionPosition::NoCaption => (None, Some(outer)),
        CaptionPosition::Overlaid => (Some(a), Some(outer)),
        CaptionPosition::Below => {
            (Some(Rect { ury: inner.lly + h, ..inner }), Some(Rect { lly: inner.lly + h, ..outer }))
        }
        CaptionPosition::Above => {
            (Some(Rect { lly: inner.ury - h, ..inner }), Some(Rect { ury: inner.ury - h, ..outer }))
        }
        CaptionPosition::Right => {
            (Some(Rect { llx: inner.urx - w, ..inner }), Some(Rect { urx: inner.urx - w, ..outer }))
        }
        CaptionPosition::Left => {
            (Some(Rect { urx: inner.llx + w, ..inner }), Some(Rect { llx: inner.llx + w, ..outer }))
        }
    }
}

impl VariableText<'_> {
    /// The font size of a caption next to an icon, and the space it needs.
    pub(crate) fn caption_room(&self, caption: &str, position: CaptionPosition) -> (f64, (f64, f64)) {
        let (width, leading) = (self.font.width(caption), self.font.line_height());
        let (w, h) = (self.area.width() - 2.0 * self.margin, self.area.height() - 2.0 * self.margin);
        let beside = matches!(position, CaptionPosition::Left | CaptionPosition::Right);
        let size = if self.appearance.size > 0.0 {
            self.appearance.size
        } else {
            // The icon gets at least half of the space.
            let (w, h) = if beside { (w / 2.0 - 4.0, h - 2.0) } else { (w - 4.0, h / 2.0 - 2.0) };
            let widest = if width > 0.0 { w / width } else { 12.0 };
            12.0f64.min(h / leading).min(widest).max(4.0)
        };
        (size, (width * size + 4.0, leading * size + 2.0))
    }
}

/// Draws an icon into its space.
pub(crate) fn draw_icon(content: &mut ContentBuilder, name: &Name, area: Rect, space: Rect, fit: &IconFit) {
    content.save().rectangle(space).clip(FillRule::NonZero).end_path();
    content.transform(fit.place(area, space)).draw_xobject(name).restore();
}

/// The captions and icons of a push-button in an existing file, see
/// [`Document::button_look`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ButtonLook {
    /// `CA`: the caption.
    pub caption: Option<String>,
    /// `I`: the icon, a form XObject.
    pub icon: Option<ObjectId>,
    /// `RC` and `RI`: while the cursor is over the button.
    pub rollover: ButtonFace,
    /// `AC` and `IX`: while it is pressed.
    pub down: ButtonFace,
    /// `TP`: the place of the caption.
    pub position: CaptionPosition,
    /// `IF`: how the icons fill their space.
    pub fit: IconFit,
}

impl Document<'_> {
    /// The captions and icons in the appearance characteristics (`MK`) of
    /// the widget of a push-button, for example one of
    /// [`FieldInfo::widgets`](crate::FieldInfo::widgets).
    pub fn button_look(&self, widget: ObjectId) -> Result<ButtonLook> {
        self.look_of(&self.file().get_dictionary(widget)?)
    }

    fn look_of(&self, widget: &Dictionary) -> Result<ButtonLook> {
        let file = self.file();
        let mk = self.resolved_dictionary(widget, "MK")?.unwrap_or_default();
        let caption = |key: &str| mk.get(key).map_or(Ok(None), |o| text_of(file, o));
        let icon = |key: &str| read_icon(file, &mk, key);
        let position = match mk.get("TP").map(|o| file.resolve(o)).transpose()? {
            None | Some(Object::Null) => CaptionPosition::NoIcon,
            Some(position) => position
                .as_integer()
                .and_then(CaptionPosition::from_number)
                .ok_or_else(|| err("TP of a widget shall be an integer from 0 to 6 (Table 192)"))?,
        };
        let fit = self.resolved_dictionary(&mk, "IF")?.unwrap_or_default();
        Ok(ButtonLook {
            caption: caption("CA")?,
            icon: icon("I")?,
            rollover: ButtonFace { caption: caption("RC")?, icon: icon("RI")? },
            down: ButtonFace { caption: caption("AC")?, icon: icon("IX")? },
            position,
            fit: IconFit::read(&fit, &|o| file.resolve(o))?,
        })
    }
}

fn read_icon(file: &PdfFile<'_>, mk: &Dictionary, key: &str) -> Result<Option<ObjectId>> {
    let Some(object) = mk.get(key).filter(|o| **o != Object::Null) else { return Ok(None) };
    let id = object.as_reference();
    match id.map(|id| file.get(id)).transpose()?.flatten() {
        Some(IndirectBody::Stream(stream)) if stream.dict.get_name("Subtype").is_some_and(|s| *s == "Form") => Ok(id),
        _ => Err(err(format!("{key} of a widget shall refer to a form XObject (Table 192)"))),
    }
}

/// The box of a form XObject in the space where it is painted.
fn form_area(dict: &Dictionary, resolve: &dyn Fn(&Object) -> Result<Object>) -> Result<Rect> {
    let get = |key: &str| dict.get(key).map_or(Ok(Object::Null), resolve);
    let area = Rect::from_object(&get("BBox")?)?;
    let matrix = match get("Matrix")? {
        Object::Array(values) => {
            let values =
                values.iter().map(|o| Ok(resolve(o)?.as_number().unwrap_or(0.0))).collect::<Result<Vec<_>>>()?;
            match values[..] {
                [a, b, c, d, e, f] => Matrix { a, b, c, d, e, f },
                _ => return Err(err("the Matrix of a form XObject shall have six numbers (Table 93)")),
            }
        }
        _ => Matrix::translate(0.0, 0.0),
    };
    let area = bounds(Quad::from(area).0.map(|(x, y)| matrix.apply(x, y))).unwrap_or(area);
    crate::annotation_writer::check_rect(area)?;
    Ok(area)
}

/// The place of an icon, and the form XObject with its box.
type Icon = (ObjectId, Rect);

/// Where a new appearance of a push-button comes from.
enum Source {
    /// An object of the form data.
    Form(ObjectId),
    /// The contents of a page of this document.
    Page(Box<PageInfo>),
}

/// The new appearances of a push-button.
pub(crate) struct NewButton {
    index: usize,
    /// Normal, rollover and down.
    faces: [Option<(Source, Rect)>; 3],
    fit: Option<IconFit>,
    /// The form data.
    objects: FdfFile,
}

impl NewButton {
    /// The index of the field.
    pub(crate) fn index(&self) -> usize {
        self.index
    }
}

impl FormFiller<'_, '_> {
    /// Checks the appearances that form data have for a push-button. `None`
    /// if they are in other documents.
    pub(crate) fn prepare_button(
        &self,
        index: usize,
        appearance: &FdfAppearance,
        objects: &FdfFile,
    ) -> Result<Option<NewButton>> {
        let field = &self.fields[index];
        self.check_permitted(&field.name)?;
        let mut faces = [None, None, None];
        for (face, new) in faces.iter_mut().zip(&appearance.faces) {
            *face = match new {
                None => None,
                Some(FdfFace::Form(id)) => {
                    let Some(IndirectBody::Stream(stream)) = objects.get(*id) else {
                        return Err(err("the form data do not have the appearance of a button (Table 249)"));
                    };
                    if !stream.dict.get_name("Subtype").is_some_and(|s| *s == "Form") {
                        return Err(err("the appearance of a button shall be a form XObject (12.5.5)"));
                    }
                    Some((Source::Form(*id), form_area(&stream.dict, &|o| objects.resolve(o))?))
                }
                Some(FdfFace::Page(_, Some(_))) => return Ok(None),
                Some(FdfFace::Page(name, None)) => {
                    let named = self.document.named_pages()?.into_iter().find(|(other, _)| other == name);
                    let page = match named {
                        Some((_, index)) => self.document.pages()?.into_iter().nth(index),
                        None => {
                            let templates = self.document.templates()?;
                            templates.into_iter().find(|(other, _)| other == name).map(|(_, page)| page)
                        }
                    };
                    let page = page.ok_or_else(|| err(format!("the document has no page {name:?} (APRef)")))?;
                    let dict = page_form(&page);
                    let area = form_area(&dict, &|o| Ok(o.clone()))?;
                    Some((Source::Page(Box::new(page)), area))
                }
            };
        }
        for &widget in &field.widgets {
            let widget = self.document.file().get_dictionary(widget)?;
            let look = self.document.look_of(&widget)?;
            if appearance.fit.is_some() && look.position != CaptionPosition::NoCaption {
                for caption in [&look.caption, &look.rollover.caption, &look.down.caption].into_iter().flatten() {
                    self.caption_font(&widget, caption)?;
                }
            }
        }
        Ok(Some(NewButton { index, faces, fit: appearance.fit, objects: objects.clone() }))
    }

    /// Writes the appearances of a push-button.
    pub(crate) fn write_button(&mut self, button: NewButton, update: &mut IncrementalUpdate<'_, '_>) -> Result<()> {
        let mut numbers = BTreeMap::new();
        // Layers of other documents do not count here.
        let source = |id: ObjectId| {
            Ok(button.objects.get(id).filter(|b| b.dictionary().is_none_or(|d| !d.has_type("OCG"))).cloned())
        };
        let mut icons: [Option<Icon>; 3] = [None; 3];
        for (icon, face) in icons.iter_mut().zip(&button.faces) {
            let Some((face, area)) = face else { continue };
            let new = match face {
                Source::Page(page) => {
                    let data = self.document.page_content(page)?;
                    update.add(flate_stream(page_form(page), &data))
                }
                Source::Form(id) => match numbers.get(id) {
                    Some(&new) => new,
                    None => {
                        let new = update.allocate();
                        numbers.insert(*id, new);
                        let body = source(*id)?.ok_or_else(|| err("the appearance of a button is missing"))?;
                        define_copy(update, new, body, &mut numbers, &source)?;
                        new
                    }
                },
            };
            *icon = Some((new, *area));
        }
        for widget in self.fields[button.index].widgets.clone() {
            let dict = self.current(widget)?;
            let mut appearances = Dictionary::new();
            if let Some(fit) = &button.fit {
                let (mk, looks) = self.with_icons(&dict, icons, fit)?;
                for (key, look) in looks {
                    if let Some(stream) = self.draw_button(&dict, &look, fit)? {
                        appearances.set(key, update.add(stream));
                    }
                }
                self.object(widget)?.set("MK", mk);
            } else {
                for (key, icon) in ["N", "R", "D"].into_iter().zip(icons) {
                    if let Some((form, _)) = icon {
                        appearances.set(key, form);
                    }
                }
                if !appearances.contains_key("N")
                    && let Some(old) =
                        self.document.resolved_dictionary(&dict, "AP")?.and_then(|ap| ap.get("N").cloned())
                {
                    appearances.set("N", old);
                }
            }
            if appearances.contains_key("N") {
                self.object(widget)?.set("AP", appearances);
            }
        }
        Ok(())
    }

    /// `MK` with new icons, and what the button shows then.
    fn with_icons(
        &self,
        widget: &Dictionary,
        new: [Option<Icon>; 3],
        fit: &IconFit,
    ) -> Result<(Dictionary, Vec<(&'static str, Shown)>)> {
        let file = self.document.file();
        let look = self.document.look_of(widget)?;
        let mut mk = self.document.resolved_dictionary(widget, "MK")?.unwrap_or_default();
        let mut icons = new;
        for ((icon, old), key) in
            icons.iter_mut().zip([look.icon, look.rollover.icon, look.down.icon]).zip(["I", "RI", "IX"])
        {
            match (&icon, old) {
                (Some((id, _)), _) => mk.set(key, *id),
                (None, Some(old)) => {
                    if let Some(IndirectBody::Stream(stream)) = file.get(old)? {
                        *icon = Some((old, form_area(&stream.dict, &|o| file.resolve(o))?));
                    }
                }
                (None, None) => {}
            }
        }
        // The button needs a place for its first icon.
        let position = match look.position {
            CaptionPosition::NoIcon if look.caption.as_ref().is_none_or(String::is_empty) => CaptionPosition::NoCaption,
            CaptionPosition::NoIcon => CaptionPosition::Right,
            position => position,
        };
        mk.set("TP", position as i64);
        mk.set("IF", fit.to_dictionary());
        let caption = look.caption.unwrap_or_default();
        let mut shown = vec![("N", Shown { caption: caption.clone(), icon: icons[0], position })];
        for (key, face, icon) in [("R", look.rollover.caption, icons[1]), ("D", look.down.caption, icons[2])] {
            if face.is_some() || icon.is_some() {
                let caption = face.unwrap_or_else(|| caption.clone());
                shown.push((key, Shown { caption, icon: icon.or(icons[0]), position }));
            }
        }
        Ok((mk, shown))
    }

    /// Like the appearances of new buttons. Nothing if the widget has no area.
    fn draw_button(&self, widget: &Dictionary, look: &Shown, fit: &IconFit) -> Result<Option<Stream>> {
        let file = self.document.file();
        let resolve = |o: &Object| file.resolve(o);
        let rect = Rect::from_object(&file.resolve(widget.get("Rect").unwrap_or(&Object::Null))?)?;
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return Ok(None);
        }
        let (area, matrix) = rotated(rect, read_frame(widget, rect, &resolve)?.1);
        let frame = read_frame(widget, area, &resolve)?.0;
        let mut content = ContentBuilder::new();
        frame.draw(&mut content);
        let mut resources = Dictionary::new();
        let font = if look.caption.is_empty() || look.position == CaptionPosition::NoCaption {
            None
        } else {
            Some(self.caption_font(widget, &look.caption)?)
        };
        let mut room = (0.0, 0.0);
        let text = font.as_ref().map(|(appearance, font, name, _)| VariableText {
            appearance,
            font,
            resource: name,
            area,
            margin: frame.margin(),
            alignment: 1,
        });
        let mut size = 0.0;
        if let Some(text) = &text
            && !matches!(look.position, CaptionPosition::NoIcon | CaptionPosition::Overlaid)
        {
            (size, room) = text.caption_room(&look.caption, look.position);
        }
        let (for_caption, for_icon) = spaces(&frame, look.position, fit, room);
        if let (Some((icon, icon_area)), Some(space)) = (look.icon, for_icon)
            && space.width() > 0.0
            && space.height() > 0.0
        {
            let name = Name::from_static("Icon");
            draw_icon(&mut content, &name, icon_area, space, fit);
            resources.set("XObject", Dictionary::new().with("Icon", icon));
        }
        if let (Some((appearance, font, name, object)), Some(area)) = (&font, for_caption) {
            let mut appearance = appearance.clone();
            if size > 0.0 {
                appearance.size = size;
            }
            let text = VariableText {
                appearance: &appearance,
                font,
                resource: name,
                area,
                margin: if area == frame.area { frame.margin() } else { 0.0 },
                alignment: 1,
            };
            text.draw_text(&mut content, &crate::appearance::Shown::Line(look.caption.clone()))?;
            let mut fonts = Dictionary::new();
            fonts.insert(name.clone(), object.clone());
            font.color_fonts().for_each(|(name, font)| {
                fonts.insert(name.clone(), font.clone());
            });
            resources.set("Font", fonts);
        }
        let mut dict = Dictionary::new()
            .with("Type", Object::name("XObject"))
            .with("Subtype", Object::name("Form"))
            .with("BBox", area.to_object())
            .with("Resources", resources);
        if let Some(matrix) = matrix {
            dict.set("Matrix", crate::geometry::numbers(&matrix.to_array()));
        }
        Ok(Some(flate_stream(dict, &content.finish()?)))
    }
}

/// What a button shows in one of its states.
struct Shown {
    caption: String,
    icon: Option<Icon>,
    position: CaptionPosition,
}

/// The dictionary of a form XObject that shows a page.
pub(crate) fn page_form(page: &PageInfo) -> Dictionary {
    let area = page.crop_box;
    // The page turns clockwise (Table 31).
    let quarter = match page.rotate.rem_euclid(360) {
        90 => Some(Matrix { a: 0.0, b: -1.0, c: 1.0, d: 0.0, e: 0.0, f: 0.0 }),
        180 => Some(Matrix { a: -1.0, b: 0.0, c: 0.0, d: -1.0, e: 0.0, f: 0.0 }),
        270 => Some(Matrix { a: 0.0, b: 1.0, c: -1.0, d: 0.0, e: 0.0, f: 0.0 }),
        _ => None,
    };
    let mut dict = Dictionary::new()
        .with("Type", Object::name("XObject"))
        .with("Subtype", Object::name("Form"))
        .with("BBox", area.to_object())
        .with("Resources", page.resources.clone());
    if let Some(matrix) = quarter {
        dict.set("Matrix", crate::geometry::numbers(&matrix.to_array()));
    }
    if let Some(group) = page.dict.get("Group") {
        dict.set("Group", group.clone());
    }
    dict
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(fit: &IconFit, icon: Rect, space: Rect) -> [f64; 4] {
        let m = fit.place(icon, space);
        let ((a, b), (c, d)) = (m.apply(icon.llx, icon.lly), m.apply(icon.urx, icon.ury));
        [a, b, c, d]
    }

    #[test]
    fn icons_fill_their_space() {
        let (icon, space) = (Rect::new(10.0, 10.0, 30.0, 20.0), Rect::new(0.0, 0.0, 40.0, 40.0));
        let fit = IconFit::default();
        assert_eq!(placed(&fit, icon, space), [0.0, 10.0, 40.0, 30.0]);
        assert_eq!(placed(&IconFit { position: (0.0, 0.0), ..fit }, icon, space), [0.0, 0.0, 40.0, 20.0]);
        assert_eq!(placed(&IconFit { proportional: false, ..fit }, icon, space), [0.0, 0.0, 40.0, 40.0]);
        let never = [10.0, 15.0, 30.0, 25.0];
        assert_eq!(placed(&IconFit { scaling: IconScaling::Never, ..fit }, icon, space), never);
        assert_eq!(placed(&IconFit { scaling: IconScaling::IfBigger, ..fit }, icon, space), never);
        let small = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert_eq!(placed(&IconFit { scaling: IconScaling::IfBigger, ..fit }, icon, small), [0.0, 2.5, 10.0, 7.5]);
        let smaller = IconFit { scaling: IconScaling::IfSmaller, ..fit };
        assert_eq!(placed(&smaller, icon, space), [0.0, 10.0, 40.0, 30.0]);
        assert_eq!(placed(&smaller, icon, small), [-5.0, 0.0, 15.0, 10.0]);
    }

    #[test]
    fn icon_fit_dictionaries() {
        let read = |d: &Dictionary| IconFit::read(d, &|o| Ok(o.clone()));
        assert_eq!(read(&Dictionary::new()).unwrap(), IconFit::default());
        for scaling in [IconScaling::Always, IconScaling::IfBigger, IconScaling::IfSmaller, IconScaling::Never] {
            let fit = IconFit { scaling, proportional: false, position: (0.0, 0.25), over_border: true };
            assert_eq!(read(&fit.to_dictionary()).unwrap(), fit);
        }
        for (key, value) in [
            ("SW", Object::name("X")),
            ("S", 1.into()),
            ("A", Object::Array(vec![0.into()])),
            ("A", Object::Array(vec![0.into(), 2.into()])),
            ("FB", 0.into()),
        ] {
            assert!(read(&Dictionary::new().with(key, value)).is_err(), "{key}");
        }
    }
}
