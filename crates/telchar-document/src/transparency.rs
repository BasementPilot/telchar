//! Transparency groups (ISO 32000-2 11.4, 11.6.6) and soft-mask
//! dictionaries (11.6.5.1).

use crate::builder::DocumentBuilder;
use crate::color::ColorSpace;
use crate::function::Function;
use crate::geometry::numbers;
use telchar_syntax::{Dictionary, Error, ErrorKind, Object, ObjectId, Result};

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, m)
}

/// The attributes of a transparency group (Table 145), for a form XObject or
/// a page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TransparencyGroup {
    /// The group and blending colour space. If absent it is inherited.
    pub color_space: Option<ColorSpace>,
    /// Whether the group's objects are composited against a transparent
    /// backdrop instead of the group's backdrop (11.4.5).
    pub isolated: bool,
    /// Whether later objects replace earlier ones instead of being composited
    /// with them (11.4.6).
    pub knockout: bool,
}

impl TransparencyGroup {
    /// An isolated group with the given blending colour space.
    #[must_use]
    pub fn isolated(color_space: ColorSpace) -> Self {
        Self { color_space: Some(color_space), isolated: true, knockout: false }
    }

    /// The group attributes dictionary. `page` selects the rules for page
    /// groups, whose colour space does not depend on `I`.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder, page: bool) -> Result<Dictionary> {
        let mut d = Dictionary::new().with("S", Object::name("Transparency"));
        if let Some(space) = &self.color_space {
            check_blending_space(space)?;
            if !page && !self.isolated {
                return Err(bad("only isolated groups specify a colour space (Table 145)"));
            }
            d.set("CS", doc.color_space_object(space)?);
        }
        if self.isolated {
            d.set("I", true);
        }
        if self.knockout {
            d.set("K", true);
        }
        Ok(d)
    }
}

/// The blending colour spaces of 11.3.4.
fn check_blending_space(space: &ColorSpace) -> Result<()> {
    let allowed = match space {
        ColorSpace::IccBased(p) => !space.is_lab() && p.converts_from_cie(),
        _ => !space.is_lab() && !space.is_special(),
    };
    if allowed {
        Ok(())
    } else {
        Err(bad(
            "a group colour space shall be a device, CalGray, CalRGB or bi-directional GRAY, RGB or CMYK ICCBased space (11.3.4)",
        ))
    }
}

/// The current soft mask of a graphics state (Table 142).
#[derive(Debug, Clone, PartialEq)]
pub enum SoftMask {
    /// Removes the soft mask.
    None,
    /// The mask is the opacity of a transparency group (11.5.2).
    Alpha {
        /// A form XObject with a group, from [`DocumentBuilder::add_form`].
        group: ObjectId,
        /// Maps the opacity to the mask value.
        transfer: Option<Function>,
    },
    /// The mask is the luminosity of a transparency group composited with a
    /// backdrop colour (11.5.3).
    Luminosity {
        /// A form XObject with a group that specifies a colour space.
        group: ObjectId,
        /// Backdrop in the group's colour space (default: black).
        backdrop: Option<Vec<f64>>,
        /// Maps the luminosity to the mask value.
        transfer: Option<Function>,
    },
}

impl SoftMask {
    /// The value of `SMask` in a graphics state parameter dictionary.
    pub(crate) fn write(&self, doc: &mut DocumentBuilder) -> Result<Object> {
        let (subtype, group, backdrop, transfer) = match self {
            Self::None => return Ok(Object::name("None")),
            Self::Alpha { group, transfer } => ("Alpha", *group, None, transfer),
            Self::Luminosity { group, backdrop, transfer } => ("Luminosity", *group, backdrop.as_ref(), transfer),
        };
        let Some(attributes) = doc.form_groups.get(&group) else {
            return Err(bad("the group of a soft mask shall be a transparency group XObject (Table 142)"));
        };
        let mut d =
            Dictionary::new().with("Type", Object::name("Mask")).with("S", Object::name(subtype)).with("G", group);
        if subtype == "Luminosity" {
            let Some(space) = &attributes.color_space else {
                return Err(bad("the group of a luminosity mask shall specify a colour space (Table 142)"));
            };
            if let Some(b) = backdrop {
                space.check_color(b, "BC")?;
                d.set("BC", numbers(b));
            }
        }
        if let Some(f) = transfer {
            if f.domain().len() != 1 || f.outputs() != 1 {
                return Err(bad("the transfer function of a soft mask maps one value to one value (Table 142)"));
            }
            d.set("TR", f.write(doc)?);
        }
        Ok(d.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::WHITE_D50;
    use crate::geometry::Rect;
    use crate::graphics::{ExtGState, FormBuilder};
    use crate::icc::{IccProfile, tests::synthetic};

    fn form(group: Option<TransparencyGroup>) -> FormBuilder {
        let mut f = FormBuilder::new(Rect::from_size(10.0, 10.0));
        if let Some(g) = group {
            f.set_group(g);
        }
        f
    }

    fn state(mask: SoftMask) -> ExtGState {
        ExtGState { soft_mask: Some(mask), ..ExtGState::default() }
    }

    #[test]
    fn group_attributes() {
        let mut doc = DocumentBuilder::new();
        let g = TransparencyGroup { knockout: true, ..TransparencyGroup::isolated(ColorSpace::DeviceCmyk) };
        let d = g.write(&mut doc, false).unwrap();
        assert_eq!(d.get_name("S").unwrap(), "Transparency");
        assert_eq!(d.get_name("CS").unwrap(), "DeviceCMYK");
        assert_eq!((d.get("I"), d.get("K")), (Some(&Object::Boolean(true)), Some(&Object::Boolean(true))));
        assert_eq!(TransparencyGroup::default().write(&mut doc, false).unwrap().len(), 1, "defaults are omitted");
        let open = TransparencyGroup { color_space: Some(ColorSpace::DeviceRgb), ..TransparencyGroup::default() };
        assert!(open.write(&mut doc, false).is_err(), "CS needs an isolated group");
        assert!(open.write(&mut doc, true).is_ok(), "except for pages");
    }

    #[test]
    fn blending_spaces_11_3_4() {
        let icc = |class, space, tags: &[&[u8; 4]]| {
            ColorSpace::IccBased(IccProfile::parse(synthetic(class, space, tags)).unwrap())
        };
        for ok in [
            ColorSpace::DeviceGray,
            ColorSpace::cal_gray(WHITE_D50, 2.2),
            ColorSpace::srgb().unwrap(),
            icc(b"prtr", b"CMYK", &[b"A2B0", b"B2A0"]),
        ] {
            assert!(check_blending_space(&ok).is_ok(), "{ok:?}");
        }
        for wrong in [
            ColorSpace::lab(WHITE_D50),
            ColorSpace::Pattern(None),
            ColorSpace::spot("X", ColorSpace::DeviceGray, &[0.0]).unwrap(),
            icc(b"scnr", b"RGB ", &[b"A2B0"]),
            icc(b"spac", b"Lab ", &[b"A2B0", b"B2A0"]),
        ] {
            assert!(check_blending_space(&wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn soft_mask_dictionaries() {
        let mut doc = DocumentBuilder::new();
        let plain = doc.add_form(form(None)).unwrap();
        let no_space = doc.add_form(form(Some(TransparencyGroup::default()))).unwrap();
        let rgb = doc.add_form(form(Some(TransparencyGroup::isolated(ColorSpace::DeviceRgb)))).unwrap();
        let invert = Function::linear(&[1.0], &[0.0]);

        let full =
            SoftMask::Luminosity { group: rgb, backdrop: Some(vec![1.0, 1.0, 1.0]), transfer: Some(invert.clone()) };
        let Object::Dictionary(d) = full.write(&mut doc).unwrap() else { panic!() };
        assert_eq!(d.get_name("S").unwrap(), "Luminosity");
        assert_eq!(d.get_reference("G"), Some(rgb));
        assert!(d.contains_key("BC") && d.contains_key("TR"));
        assert!(doc.add_ext_gstate(&state(SoftMask::Alpha { group: no_space, transfer: None })).is_ok());
        assert!(doc.add_ext_gstate(&state(SoftMask::None)).is_ok());

        let luminosity = |group, backdrop| SoftMask::Luminosity { group, backdrop, transfer: None };
        for wrong in [
            SoftMask::Alpha { group: plain, transfer: None },
            luminosity(no_space, None),
            luminosity(rgb, Some(vec![1.0])),
            luminosity(rgb, Some(vec![2.0, 0.0, 0.0])),
            SoftMask::Alpha { group: rgb, transfer: Some(Function::linear(&[0.0, 0.0], &[1.0, 1.0])) },
        ] {
            assert!(doc.add_ext_gstate(&state(wrong)).is_err());
        }
    }
}
