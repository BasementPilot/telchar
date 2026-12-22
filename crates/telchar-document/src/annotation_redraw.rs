//! Appearances for annotations that come without one, which is usual in XFDF
//! files (ISO 32000-2 12.5.5): their entries become an [`Annotation`], which
//! the writer of annotations draws.

use crate::annotation::{
    Annotation, AnnotationKind, Callout, Caption, FreeText, Leaders, LineEnding, LineShape, NoteIcon, Point, Quad,
    Stamp, StampName, TextMarkup,
};
use crate::annotation_reader::{points, points_of_quad};
use crate::appearance::{BorderStyle, DefaultAppearance, DeviceColor};
use crate::attachment::AttachmentIcon;
use crate::builder::DocumentBuilder;
use crate::fdf::Entries;
use crate::field_font::FieldFont;
use crate::form::{Alignment, TextStyle};
use crate::geometry::Rect;
use crate::graphics::BlendMode;
use crate::text::FontId;
use crate::xfdf_annotation::{take_border, take_cloud, take_rich_text};
use telchar_file::FdfFile;
use telchar_syntax::{Dictionary, Object, ObjectId, Result};

/// The size of the text on lines, for which there is no entry.
const CAPTION_SIZE: f64 = 9.0;

fn ending(name: &str) -> Option<LineEnding> {
    [
        LineEnding::None,
        LineEnding::Square,
        LineEnding::Circle,
        LineEnding::Diamond,
        LineEnding::OpenArrow,
        LineEnding::ClosedArrow,
        LineEnding::Butt,
        LineEnding::ReverseOpenArrow,
        LineEnding::ReverseClosedArrow,
        LineEnding::Slash,
    ]
    .into_iter()
    .find(|ending| ending.name() == name)
}

fn endings(e: &mut Entries<'_>) -> (LineEnding, LineEnding) {
    let names = e.take("LE", |o| {
        let [start, end] = o.as_array()? else { return None };
        Some((ending(start.as_name()?.as_str()?)?, ending(end.as_name()?.as_str()?)?))
    });
    names.unwrap_or_default()
}

fn color(e: &mut Entries<'_>, key: &str) -> Option<DeviceColor> {
    e.take_if(key, |v| DeviceColor::from_components(&v).map(DeviceColor::clamped))
}

fn quads(e: &mut Entries<'_>) -> Vec<Quad> {
    let values = e.take_numbers("QuadPoints").unwrap_or_default();
    values.as_chunks::<8>().0.iter().filter_map(|q| points_of_quad(q)).collect()
}

/// The rectangle without the differences `RD`.
fn inner(rect: Rect, differences: Option<&[f64]>) -> Rect {
    let Some(&[left, top, right, bottom]) = differences else { return rect };
    Rect { llx: rect.llx + left, lly: rect.lly + bottom, urx: rect.urx - right, ury: rect.ury - top }
}

/// The type of an annotation with these entries; `None` if it cannot be
/// drawn. `font` is for annotations with text.
fn kind(e: &mut Entries<'_>, subtype: &str, rect: Rect, font: Option<(FontId, FieldFont)>) -> Option<AnnotationKind> {
    let cloud = take_cloud(e).filter(|i| *i > 0.0);
    let differences = e.take_numbers("RD");
    Some(match subtype {
        "Text" => {
            let icons = [
                NoteIcon::Comment,
                NoteIcon::Key,
                NoteIcon::Note,
                NoteIcon::Help,
                NoteIcon::NewParagraph,
                NoteIcon::Paragraph,
                NoteIcon::Insert,
            ];
            // Viewers show the icon Note for unknown names as well.
            let icon = e.take_name("Name").and_then(|name| icons.into_iter().find(|icon| icon.name() == name));
            AnnotationKind::Note { position: (rect.llx, rect.ury), icon: icon.unwrap_or_default(), open: false }
        }
        "FreeText" => {
            let style = DefaultAppearance::parse(e.take_text("DA")?.as_bytes()).ok()?;
            let mut text = TextStyle::new(font?.1, style.size);
            text.color = style.color();
            text.alignment = match e.take("Q", Object::as_integer) {
                Some(1) => Alignment::Center,
                Some(2) => Alignment::Right,
                _ => Alignment::Left,
            };
            let typewriter = e.take_name("IT").is_some_and(|it| it == "FreeTextTypeWriter");
            let line = e.take_numbers("CL").map(|v| points(&v)).filter(|_| !typewriter);
            let end = e.take_name("LE").and_then(|name| ending(&name)).unwrap_or_default();
            let callout = match line.as_deref() {
                Some(&[target, end_point]) => Some(Callout { target, knee: None, end: end_point, ending: end }),
                Some(&[target, knee, end_point]) => {
                    Some(Callout { target, knee: Some(knee), end: end_point, ending: end })
                }
                _ => None,
            };
            let rect = if cloud.is_some() && callout.is_none() { rect } else { inner(rect, differences.as_deref()) };
            AnnotationKind::FreeText(FreeText { rect, style: text, callout, cloud, typewriter })
        }
        "Line" => {
            let line = points(&e.take_numbers("L")?);
            let &[start, end] = line.as_slice() else { return None };
            let mut number = |key: &str| e.take(key, Object::as_number).unwrap_or(0.0);
            let leaders = Leaders { length: number("LL"), extension: number("LLE"), offset: number("LLO") };
            let caption = if e.get("Cap") == Some(Object::Boolean(true)) {
                let mut caption = Caption::new(font?.0, CAPTION_SIZE);
                caption.above = e.take_name("CP").is_some_and(|place| place == "Top");
                caption.offset = e.take_numbers("CO").and_then(|v| points(&v).first().copied()).unwrap_or_default();
                Some(caption)
            } else {
                None
            };
            AnnotationKind::Line(LineShape {
                start,
                end,
                endings: endings(e),
                interior: color(e, "IC"),
                leaders: (leaders.length != 0.0).then_some(leaders),
                caption,
                dimension: false,
            })
        }
        "Square" | "Circle" => {
            let rect = if cloud.is_some() { rect } else { inner(rect, differences.as_deref()) };
            let interior = color(e, "IC");
            if subtype == "Square" {
                AnnotationKind::Rectangle { rect, interior, cloud }
            } else {
                AnnotationKind::Ellipse { rect, interior, cloud }
            }
        }
        "Polygon" => {
            AnnotationKind::Polygon { vertices: points(&e.take_numbers("Vertices")?), interior: color(e, "IC"), cloud }
        }
        "PolyLine" => AnnotationKind::PolyLine {
            vertices: points(&e.take_numbers("Vertices")?),
            endings: endings(e),
            interior: color(e, "IC"),
        },
        "Ink" => {
            let Object::Array(lines) = e.get("InkList")? else { return None };
            let lines: Option<Vec<Vec<Point>>> = lines.iter().map(|o| Some(points(&e.numbers_of(o)?))).collect();
            AnnotationKind::Ink { lines: lines? }
        }
        "Highlight" | "Underline" | "Squiggly" | "StrikeOut" => {
            let kinds = [TextMarkup::Highlight, TextMarkup::Underline, TextMarkup::Squiggly, TextMarkup::StrikeOut];
            let markup = kinds.into_iter().find(|markup| markup.name() == subtype)?;
            AnnotationKind::Markup { markup, quads: quads(e) }
        }
        "Caret" => AnnotationKind::Caret { rect, paragraph: e.take_name("Sy").is_some_and(|symbol| symbol == "P") },
        "Stamp" => {
            let name = e.take_name("Name").unwrap_or_else(|| "Draft".to_owned());
            let AnnotationKind::Stamp { stamp: Stamp::Text { text, font, .. }, .. } =
                Annotation::stamp(rect, StampName::Custom(name.clone()), font?.0).kind
            else {
                return None;
            };
            AnnotationKind::Stamp { rect, stamp: Stamp::Text { name: StampName::Custom(name), text, font } }
        }
        "Redact" => {
            let mut areas = quads(e);
            if areas.is_empty() {
                areas.push(rect.into());
            }
            AnnotationKind::Redaction { areas, interior: None, overlay: None, form: None }
        }
        _ => return None,
    })
}

/// The annotation that these entries describe, as far as its appearance
/// needs it.
fn described(
    file: &FdfFile,
    dict: &Dictionary,
    subtype: &str,
    rect: Rect,
    font: Option<(FontId, FieldFont)>,
) -> Option<Annotation> {
    let mut e = Entries::new(file, dict.clone());
    let mut annotation = Annotation::new(kind(&mut e, subtype, rect, font)?);
    annotation.color = match color(&mut e, "C") {
        // Stamps have a colour even if the file does not say which.
        None if subtype == "Stamp" => annotation.color,
        color => color,
    };
    annotation.opacity = e.take("CA", Object::as_number).unwrap_or(1.0);
    let has_text = matches!(annotation.kind, AnnotationKind::FreeText(_))
        || matches!(&annotation.kind, AnnotationKind::Line(line) if line.caption.is_some());
    if has_text {
        annotation.contents = e.take_text("Contents").map(|text| text.replace("\r\n", "\n").replace('\r', "\n"));
        // Contents and rich text have to be the same.
        annotation.rich =
            take_rich_text(&mut e).filter(|rich| annotation.contents.as_deref() == Some(&rich.plain_text()));
    }
    if let Some(border) = take_border(&mut e) {
        annotation.line_width = border.width;
        let style = BorderStyle::from_entries(Some(border.style.as_bytes()), border.dashes);
        let rectangular = match &annotation.kind {
            AnnotationKind::FreeText(text) => text.cloud.is_none(),
            AnnotationKind::Rectangle { cloud, .. } => cloud.is_none(),
            _ => false,
        };
        if rectangular {
            annotation.corners = border.corners.filter(|_| !style.needs_rectangle());
            annotation.border_style = style;
        } else if !style.needs_rectangle() {
            annotation.border_style = style;
        }
    }
    Some(annotation)
}

impl DocumentBuilder {
    /// Draws an annotation of an FDF file without appearance, whose object
    /// in this document is `id`. Returns whether that was possible.
    pub(crate) fn draw_missing(
        &mut self,
        file: &FdfFile,
        dict: &Dictionary,
        subtype: &str,
        id: ObjectId,
        font: Option<(FontId, FieldFont)>,
    ) -> Result<bool> {
        let rect = match dict.get("Rect").map(|o| file.resolve(o)).transpose()? {
            Some(rect) => Rect::from_object(&rect)?,
            None => return Ok(false),
        };
        let mut e = Entries::new(file, dict.clone());
        if subtype == "FileAttachment" {
            let name = e.take_name("Name");
            let icons =
                [AttachmentIcon::Graph, AttachmentIcon::PushPin, AttachmentIcon::Paperclip, AttachmentIcon::Tag];
            let icon = icons.into_iter().find(|icon| Some(icon.name()) == name.as_deref()).unwrap_or_default();
            if rect.width() <= 0.0 || rect.height() <= 0.0 {
                return Ok(false);
            }
            let form = self.icon_form(icon)?;
            let opacity = e.take("CA", Object::as_number).unwrap_or(1.0).clamp(0.0, 1.0);
            let form = self.composited(form, rect, opacity, BlendMode::Normal)?;
            self.object_dictionary(id)?.set("AP", Dictionary::new().with("N", form));
            return Ok(true);
        }
        let Some(annotation) = described(file, dict, subtype, rect, font) else { return Ok(false) };
        // The entries stay if the annotation cannot be drawn, for example
        // because its text is too long.
        let copied = self.object_dictionary(id)?.clone();
        let built = self.build_annotation(&annotation, id).ok().map(|built| built.dict);
        let drawn = built.is_some();
        let mut entries = copied;
        if let Some(built) = built {
            let mut keys = vec!["AP", "Rect", "RD"];
            if subtype == "FreeText" {
                // The font has another name in this document.
                keys.push("DA");
            }
            if !entries.contains_key("BS") && !entries.contains_key("Border") {
                keys.extend(["BS", "Border"]);
            }
            for key in keys {
                entries.remove(key.as_bytes());
                if let Some(value) = built.get(key) {
                    entries.insert(telchar_syntax::Name::new(key)?, value.clone());
                }
            }
        }
        self.set_object(id, entries)?;
        Ok(drawn)
    }
}
