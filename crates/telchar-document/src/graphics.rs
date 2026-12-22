//! Graphics state parameter dictionaries (ISO 32000-2 8.4.5) and form
//! XObjects (8.10).

use crate::builder::{DocumentBuilder, ResourceKind, Resources};
use crate::content::{ContentBuilder, LineCap, LineJoin};
use crate::geometry::{Matrix, Rect, number, numbers};
use crate::halftone::{CurrentHalftone, InkFunction, TransferFunctions};
use crate::optional::OptionalContent;
use crate::production::MarkDetails;
use crate::reference::PageReference;
use crate::structure::PageTags;
use crate::text::{FontId, ShapedText};
use crate::transparency::{SoftMask, TransparencyGroup};
use telchar_file::Version;
use telchar_syntax::{Dictionary, Error, ErrorKind, Name, Object, ObjectId, Result};

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// Blend modes (11.3.5, Tables 134 and 135).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    /// The blend mode name. (`Compatible` is deprecated in PDF 2.0 and not offered.)
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Multiply => "Multiply",
            Self::Screen => "Screen",
            Self::Overlay => "Overlay",
            Self::Darken => "Darken",
            Self::Lighten => "Lighten",
            Self::ColorDodge => "ColorDodge",
            Self::ColorBurn => "ColorBurn",
            Self::HardLight => "HardLight",
            Self::SoftLight => "SoftLight",
            Self::Difference => "Difference",
            Self::Exclusion => "Exclusion",
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Color => "Color",
            Self::Luminosity => "Luminosity",
        }
    }
}

/// Rendering intents (8.6.5.8, Table 69).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum RenderingIntent {
    AbsoluteColorimetric,
    RelativeColorimetric,
    Saturation,
    Perceptual,
}

impl RenderingIntent {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::AbsoluteColorimetric => "AbsoluteColorimetric",
            Self::RelativeColorimetric => "RelativeColorimetric",
            Self::Saturation => "Saturation",
            Self::Perceptual => "Perceptual",
        }
    }
}

/// A graphics state parameter dictionary (Table 57). Unset fields are omitted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtGState {
    /// `LW`
    pub line_width: Option<f64>,
    /// `LC`
    pub line_cap: Option<LineCap>,
    /// `LJ`
    pub line_join: Option<LineJoin>,
    /// `ML`
    pub miter_limit: Option<f64>,
    /// `D`: dash array and phase.
    pub dash: Option<(Vec<f64>, f64)>,
    /// `RI`
    pub rendering_intent: Option<RenderingIntent>,
    /// `OP` (stroking overprint).
    pub overprint_stroke: Option<bool>,
    /// `op` (non-stroking overprint).
    pub overprint_fill: Option<bool>,
    /// `OPM` (0 or 1).
    pub overprint_mode: Option<u8>,
    /// `FL`
    pub flatness: Option<f64>,
    /// `SM`
    pub smoothness: Option<f64>,
    /// `SA`
    pub stroke_adjustment: Option<bool>,
    /// `BM`
    pub blend_mode: Option<BlendMode>,
    /// `CA`: stroking alpha 0.0-1.0.
    pub stroke_alpha: Option<f64>,
    /// `ca`: non-stroking alpha 0.0-1.0.
    pub fill_alpha: Option<f64>,
    /// `AIS`
    pub alpha_is_shape: Option<bool>,
    /// `TK`
    pub text_knockout: Option<bool>,
    /// `SMask`: the current soft mask.
    pub soft_mask: Option<SoftMask>,
    /// `UseBlackPtComp`: black point compensation ON or OFF (8.6.5.9).
    pub black_point_compensation: Option<bool>,
    /// `Font`: a font object, for example from
    /// [`DocumentBuilder::font_object`], and its size, like the operator `Tf`.
    /// Better set the font with `Tf` after `gs`: the Windows PDF engine
    /// ignores this entry, and PDFium shows wrong characters with it.
    pub font: Option<(ObjectId, f64)>,
    /// `BG` or `BG2`: how much black ink replaces the others (10.4.2.4).
    pub black_generation: Option<InkFunction>,
    /// `UCR` or `UCR2`: by how much the other inks are reduced for it.
    pub undercolor_removal: Option<InkFunction>,
    /// `TR` or `TR2` (10.5). Deprecated since PDF 2.0.
    pub transfer: Option<TransferFunctions>,
    /// `HT` (10.6).
    pub halftone: Option<CurrentHalftone>,
    /// `HTO`: the origin of the halftone in the current coordinate system
    /// (PDF 2.0).
    pub halftone_origin: Option<(f64, f64)>,
}

impl ExtGState {
    /// The dictionary, validating ranges.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder) -> Result<Dictionary> {
        let mut d = Dictionary::new().with("Type", Object::name("ExtGState"));
        let unit = |v: f64, what: &str| {
            if (0.0..=1.0).contains(&v) { Ok(number(v)) } else { Err(bad(format!("{what} shall be 0.0 to 1.0"))) }
        };
        if let Some(v) = self.line_width {
            if v < 0.0 || !v.is_finite() {
                return Err(bad("LW shall be a non-negative number"));
            }
            d.set("LW", number(v));
        }
        if let Some(v) = self.line_cap {
            d.set("LC", v as i64);
        }
        if let Some(v) = self.line_join {
            d.set("LJ", v as i64);
        }
        if let Some(v) = self.miter_limit {
            if v < 1.0 {
                return Err(bad("ML shall be at least 1"));
            }
            d.set("ML", number(v));
        }
        if let Some((array, phase)) = &self.dash {
            // As for the operator d (8.4.3.6).
            let sum: f64 = array.iter().sum();
            if array.iter().any(|&x| x < 0.0) || !sum.is_finite() || !array.is_empty() && sum == 0.0 {
                return Err(bad("dash lengths shall be non-negative, and not all zero"));
            }
            d.set("D", Object::Array(vec![numbers(array), number(*phase)]));
        }
        if let Some(v) = self.rendering_intent {
            d.set("RI", Object::name(v.name()));
        }
        if let Some(v) = self.overprint_stroke {
            d.set("OP", v);
        }
        if let Some(v) = self.overprint_fill {
            d.set("op", v);
        }
        if let Some(v) = self.overprint_mode {
            if v > 1 {
                return Err(bad("OPM shall be 0 or 1"));
            }
            d.set("OPM", i64::from(v));
        }
        if let Some(v) = self.flatness {
            if !(0.0..=100.0).contains(&v) {
                return Err(bad("flatness shall be 0 to 100 (10.7.2)"));
            }
            d.set("FL", number(v));
        }
        if let Some(v) = self.smoothness {
            d.set("SM", unit(v, "SM")?);
        }
        if let Some(v) = self.stroke_adjustment {
            d.set("SA", v);
        }
        if let Some(v) = self.blend_mode {
            d.set("BM", Object::name(v.name()));
        }
        if let Some(v) = self.stroke_alpha {
            d.set("CA", unit(v, "CA")?);
        }
        if let Some(v) = self.fill_alpha {
            d.set("ca", unit(v, "ca")?);
        }
        if let Some(v) = self.alpha_is_shape {
            d.set("AIS", v);
        }
        if let Some(v) = self.text_knockout {
            d.set("TK", v);
        }
        if let Some(mask) = &self.soft_mask {
            d.set("SMask", mask.write(doc)?);
        }
        if let Some(v) = self.black_point_compensation {
            d.set("UseBlackPtComp", Object::name(if v { "ON" } else { "OFF" }));
        }
        if let Some((font, size)) = self.font {
            // Fonts of the builder are only written at the end.
            if doc.object(font).is_some_and(|o| o.dictionary().is_none_or(|d| !d.has_type("Font"))) {
                return Err(bad("Font shall be a font object (Table 57)"));
            }
            if !size.is_finite() {
                return Err(bad("the font size shall be finite"));
            }
            d.set("Font", Object::Array(vec![font.into(), number(size)]));
        }
        if let Some(f) = &self.black_generation {
            f.write(doc, &mut d, true)?;
        }
        if let Some(f) = &self.undercolor_removal {
            f.write(doc, &mut d, false)?;
        }
        if let Some(f) = &self.transfer {
            f.write(doc, &mut d)?;
        }
        if let Some(halftone) = self.halftone {
            d.set("HT", halftone.write(doc)?);
        }
        if let Some((x, y)) = self.halftone_origin {
            if doc.version() < Version::PDF_2_0 {
                return Err(bad("HTO requires PDF 2.0 (Table 57)"));
            }
            if !(x.is_finite() && y.is_finite()) {
                return Err(bad("the halftone origin shall be finite"));
            }
            d.set("HTO", numbers(&[x, y]));
        }
        Ok(d)
    }
}

/// A form XObject under construction (8.10).
#[derive(Debug, Clone)]
pub struct FormBuilder {
    bbox: Rect,
    matrix: Option<Matrix>,
    group: Option<TransparencyGroup>,
    reference: Option<PageReference>,
    mark: Option<MarkDetails>,
    pub(crate) tags: PageTags,
    pub(crate) resources: Resources,
    pub(crate) content: ContentBuilder,
}

impl FormBuilder {
    /// A form with bounding box `bbox` in form space.
    #[must_use]
    pub fn new(bbox: Rect) -> Self {
        Self {
            bbox,
            matrix: None,
            group: None,
            reference: None,
            mark: None,
            tags: PageTags::default(),
            resources: Resources::default(),
            content: ContentBuilder::new(),
        }
    }

    /// Sets the form matrix (form space to user space).
    pub fn set_matrix(&mut self, matrix: Matrix) -> &mut Self {
        self.matrix = Some(matrix);
        self
    }

    /// Makes the form a transparency group XObject: it is composited as a
    /// whole when painted (11.6.6).
    pub fn set_group(&mut self, group: TransparencyGroup) -> &mut Self {
        self.group = Some(group);
        self
    }

    /// Makes the form a reference XObject: a program that supports this and
    /// has the other file shows the page instead of the content of the form,
    /// in the same place (8.10.4). Most programs show the content.
    pub fn set_reference(&mut self, reference: PageReference) -> &mut Self {
        self.reference = Some(reference);
        self
    }

    /// Describes the printer's mark that the form shows (Table 399); for
    /// [`AnnotationKind::PrinterMark`](crate::AnnotationKind::PrinterMark).
    pub fn set_mark_details(&mut self, details: MarkDetails) -> &mut Self {
        self.mark = Some(details);
        self
    }

    /// The form's content stream.
    pub fn content(&mut self) -> &mut ContentBuilder {
        &mut self.content
    }

    /// The form's own resources (an independent form XObject, 8.10.1).
    pub fn resources(&mut self) -> &mut Resources {
        &mut self.resources
    }

    /// The resources and the content, both at once.
    pub(crate) fn parts(&mut self) -> (&mut Resources, &mut ContentBuilder) {
        (&mut self.resources, &mut self.content)
    }

    /// Draws `text` like [`PageBuilder::draw_text`](crate::PageBuilder::draw_text).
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
    /// [`PageBuilder::draw_shaped_text`](crate::PageBuilder::draw_shaped_text).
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

    /// Paints an image into a rectangle like
    /// [`PageBuilder::draw_image`](crate::PageBuilder::draw_image).
    pub fn draw_image(&mut self, image: ObjectId, x: f64, y: f64, width: f64, height: f64) -> &mut Self {
        let name = self.resources.add(ResourceKind::XObject, image);
        self.content.draw_image(&name, x, y, width, height);
        self
    }

    /// Begins content that is only visible if the layer is on, like
    /// [`PageBuilder::begin_layer`](crate::PageBuilder::begin_layer). To make
    /// the whole form optional, use [`DocumentBuilder::set_visibility`].
    pub fn begin_layer(&mut self, layer: impl Into<OptionalContent>) -> &mut Self {
        let list = self.resources.add(ResourceKind::Properties, layer.into().0);
        self.content.begin_property_list(&Name::from_static("OC"), &list);
        self
    }

    /// Ends the content begun by [`FormBuilder::begin_layer`].
    pub fn end_layer(&mut self) -> &mut Self {
        self.content.end_marked_content();
        self
    }

    /// Writes the form with the entries of Table 93.
    pub(crate) fn write(self, doc: &mut DocumentBuilder) -> Result<ObjectId> {
        if !self.bbox.is_finite() {
            return Err(bad("BBox shall be finite"));
        }
        let mut d = Dictionary::new()
            .with("Type", Object::name("XObject"))
            .with("Subtype", Object::name("Form"))
            .with("BBox", self.bbox.to_object())
            .with("Resources", self.resources.to_dictionary());
        if let Some(m) = self.matrix {
            d.set("Matrix", numbers(&m.to_array()));
        }
        if let Some(g) = &self.group {
            d.set("Group", g.write(doc, false)?);
        }
        if let Some(reference) = &self.reference {
            d.set("Ref", reference.write(doc)?);
        }
        if let Some(mark) = &self.mark {
            mark.write(doc, &mut d)?;
        }
        let data = self.content.finish()?;
        let id = doc.add_stream(d, &data);
        doc.structure.add_form(id, self.tags);
        if let Some(g) = self.group {
            doc.form_groups.insert(id, g);
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ext_gstate_validation() {
        let g = ExtGState { fill_alpha: Some(0.5), blend_mode: Some(BlendMode::Multiply), ..ExtGState::default() };
        let d = g.write(&mut DocumentBuilder::new()).unwrap();
        assert_eq!(d.get_name("BM").unwrap(), "Multiply");
        assert_eq!(d.get("ca"), Some(&Object::Real(0.5)));
        assert!(
            ExtGState { fill_alpha: Some(1.5), ..ExtGState::default() }.write(&mut DocumentBuilder::new()).is_err()
        );
        assert!(
            ExtGState { miter_limit: Some(0.5), ..ExtGState::default() }.write(&mut DocumentBuilder::new()).is_err()
        );
        assert!(
            ExtGState { overprint_mode: Some(2), ..ExtGState::default() }.write(&mut DocumentBuilder::new()).is_err()
        );
        for (dash, is_right) in
            [(vec![], true), (vec![0.0, 3.0], true), (vec![0.0, 0.0], false), (vec![f64::NAN], false)]
        {
            let state = ExtGState { dash: Some((dash, 0.0)), ..ExtGState::default() };
            assert_eq!(state.write(&mut DocumentBuilder::new()).is_ok(), is_right);
        }
    }
}
