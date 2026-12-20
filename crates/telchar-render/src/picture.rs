//! What a page shows, as a list of items from the back to the front.

use crate::changes::{hash_matrix, hash_numbers, hash_of};
use crate::color::{Blending, Converter};
use crate::path::SharedPath;
use crate::shade::Shade;
use std::collections::BTreeSet;
use std::hash::Hash;
use std::rc::Rc;
use telchar_document::coverage::blend::Mode;
use telchar_document::coverage::raster::Rule;
use telchar_document::coverage::stroke::Style;
use telchar_document::{DecodedImage, Matrix, Rect, RenderingIntent};

/// The shape of an item.
#[derive(Debug, Clone)]
pub(crate) enum Shape {
    Fill {
        path: Rc<SharedPath>,
        rule: Rule,
    },
    Stroke {
        path: Rc<SharedPath>,
        style: Rc<Style>,
        /// Whether thin lines are at least one pixel wide (10.7.5).
        adjusted: bool,
    },
    Image(Rc<SharedImage>, Rc<Converter>),
    /// The samples say where to paint with the current colour.
    Stencil(Rc<SharedImage>),
    /// Everything inside of the clipping path.
    All,
    Group(Rc<Group>),
}

/// An image that many items can have.
#[derive(Debug)]
pub(crate) struct SharedImage {
    pub(crate) image: DecodedImage,
    /// `Intent` (8.6.5.8).
    pub(crate) intent: Option<RenderingIntent>,
    /// Whether a device space takes the place of a profile that cannot be
    /// read.
    pub(crate) is_replaced: bool,
    /// Other images have other numbers.
    pub(crate) number: u64,
}

/// What an area is painted with. Images and groups have their own colours.
#[derive(Debug, Clone)]
pub(crate) enum Paint {
    /// A colour of the space where colours are mixed.
    Flat(Rc<[f32]>),
    /// The matrix is to default user space.
    Shading(Rc<Shade>, Matrix),
    Tiling(Rc<Tiling>),
}

#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub(crate) shape: Shape,
    /// To default user space.
    pub(crate) matrix: Matrix,
    pub(crate) paint: Paint,
    pub(crate) opacity: f64,
    /// The index of the clipping path.
    pub(crate) clip: Option<usize>,
    /// `None` if only the opacity is special.
    pub(crate) effect: Option<Rc<Effect>>,
}

/// The parameters of transparency (11.6).
#[derive(Debug, Clone, Default)]
pub(crate) struct Effect {
    pub(crate) mode: Mode,
    pub(crate) mask: Option<Rc<SoftMask>>,
    /// Whether opacity and soft mask are shape (`AIS`).
    pub(crate) is_shape: bool,
    /// The channels that keep the backdrop (11.7.4.3), one bit for each.
    pub(crate) keeps: u32,
}

/// Items that are composited with each other before all of them are painted
/// (11.4).
#[derive(Debug)]
pub(crate) struct Group {
    /// Their clipping paths are those of the same picture, but not that of
    /// the group itself.
    pub(crate) items: Vec<Item>,
    pub(crate) isolated: bool,
    pub(crate) knockout: bool,
    /// The channels, and the way to those of the group around, if they are
    /// others.
    pub(crate) blending: Blending,
    pub(crate) converter: Option<Rc<Converter>>,
}

/// A soft mask from a group (11.5).
#[derive(Debug)]
pub(crate) struct SoftMask {
    pub(crate) picture: Picture,
    /// The colour of the backdrop if the mask is a luminosity.
    pub(crate) backdrop: Option<Rc<[f32]>>,
    /// Calculates the luminosity of a CIE-based space.
    pub(crate) luminosity: Option<Rc<Converter>>,
    /// The transfer function at equal steps, if there is one.
    pub(crate) transfer: Option<Vec<f32>>,
    /// Equal masks have the same.
    pub(crate) hash: u64,
}

impl SoftMask {
    pub(crate) fn hashed(mut self) -> Self {
        self.hash = hash_of(|to| {
            self.picture.hash().hash(to);
            self.backdrop.iter().flat_map(|b| b.iter()).for_each(|v| v.to_bits().hash(to));
            (self.backdrop.is_some(), self.luminosity.as_ref().map(|l| l.key)).hash(to);
            self.transfer.iter().flatten().for_each(|v| v.to_bits().hash(to));
        });
        self
    }

    /// The mask value for an alpha or a luminosity.
    pub(crate) fn value(&self, v: f32) -> f32 {
        let v = v.clamp(0.0, 1.0);
        match &self.transfer {
            Some(table) => table[(v * (table.len() - 1) as f32 + 0.5) as usize],
            None => v,
        }
    }
}

/// A tiling pattern (8.7.3).
#[derive(Debug)]
pub(crate) struct Tiling {
    /// One cell, in pattern space.
    pub(crate) picture: Picture,
    /// From pattern space to default user space.
    pub(crate) matrix: Matrix,
    pub(crate) bbox: Rect,
    /// `XStep` and `YStep`, positive.
    pub(crate) steps: [f64; 2],
    /// Equal patterns have the same.
    pub(crate) hash: u64,
}

impl Tiling {
    pub(crate) fn hashed(mut self) -> Self {
        self.hash = hash_of(|to| {
            self.picture.hash().hash(to);
            hash_matrix(&self.matrix, to);
            let b = &self.bbox;
            hash_numbers(&[b.llx, b.lly, b.urx, b.ury, self.steps[0], self.steps[1]], to);
        });
        self
    }
}

/// An area of default user space: all of these paths together. The glyphs of
/// text are separate (9.3.6).
pub(crate) type Area = Vec<(Rc<SharedPath>, Matrix, Rule)>;

/// The intersection of another clipping path with an area (8.5.4).
#[derive(Debug, Clone)]
pub(crate) struct Clip {
    pub(crate) outer: Option<usize>,
    pub(crate) area: Area,
}

/// Everything that a page shows.
#[derive(Debug)]
pub(crate) struct Picture {
    pub(crate) items: Vec<Item>,
    pub(crate) clips: Vec<Clip>,
    /// The channels, and the way from there to sRGB, if they are others.
    pub(crate) blending: Blending,
    pub(crate) converter: Option<Rc<Converter>>,
    /// Whether an item has another blend mode than Normal or overprints, so
    /// that the colours depend on what is behind.
    pub(crate) uses_backdrop: bool,
}

impl Picture {
    pub(crate) fn new(blending: Blending) -> Self {
        Self { items: Vec::new(), clips: Vec::new(), blending, converter: None, uses_backdrop: false }
    }

    /// Whether the items can be painted one after the other with bytes.
    pub(crate) fn is_simple(&self) -> bool {
        let is_simple = |item: &Item| item.effect.is_none() && !matches!(item.shape, Shape::Group(_));
        self.blending.is_srgb()
            && self.blending.inks.is_none()
            && !self.uses_backdrop
            && self.items.iter().all(is_simple)
    }

    /// The numbers of all images.
    pub(crate) fn images(&self, out: &mut BTreeSet<u64>) {
        fn of_items(items: &[Item], out: &mut BTreeSet<u64>) {
            for item in items {
                match &item.shape {
                    Shape::Image(image, _) | Shape::Stencil(image) => {
                        out.insert(image.number);
                    }
                    Shape::Group(group) => of_items(&group.items, out),
                    _ => {}
                }
                if let Paint::Tiling(tiling) = &item.paint {
                    tiling.picture.images(out);
                }
                if let Some(mask) = item.effect.as_ref().and_then(|e| e.mask.as_ref()) {
                    mask.picture.images(out);
                }
            }
        }
        of_items(&self.items, out);
    }
}
