//! Guidelines for page boundaries (ISO 32000-2 14.11.2.2).

use crate::color::Blending;
use crate::path::Path;
use crate::path::PathExt as _;
use crate::picture::{Item, Paint, Picture, Shape};
use std::rc::Rc;
use telchar_document::coverage::stroke::{Cap, Join, Style};
use telchar_document::{Document, Matrix, PageInfo, Rect};
use telchar_syntax::{Dictionary, Object};

/// The line around a page boundary.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Guide {
    area: Rect,
    /// DeviceRGB.
    color: [f64; 3],
    width: f64,
    dashes: Vec<f64>,
}

/// The guidelines for the boundaries that a page states. What `BoxColorInfo`
/// does not say is as in Table 397.
pub(crate) fn of_page(doc: &Document<'_>, page: &PageInfo) -> Vec<Guide> {
    let entry = |dict: &Dictionary, key: &str| doc.file().resolve(dict.get(key)?).ok();
    let numbers = |dict: &Dictionary, key: &str| -> Option<Vec<f64>> {
        let Object::Array(items) = entry(dict, key)? else { return None };
        items.iter().map(|o| doc.file().resolve(o).ok()?.as_number().filter(|v| v.is_finite())).collect()
    };
    let info = match entry(&page.dict, "BoxColorInfo") {
        Some(Object::Dictionary(info)) => info,
        _ => Dictionary::new(),
    };
    let guide = |key: &str| {
        // CropBox can be inherited.
        let is_crop = key == "CropBox" && page.crop_box != page.media_box;
        let area = match entry(&page.dict, key) {
            Some(area) => Rect::from_object(&area).ok()?,
            None => is_crop.then_some(page.crop_box)?,
        };
        let style = match entry(&info, key) {
            Some(Object::Dictionary(style)) => style,
            _ => Dictionary::new(),
        };
        let color = numbers(&style, "C").and_then(|c| <[f64; 3]>::try_from(c).ok()).unwrap_or_default();
        let width = entry(&style, "W").and_then(|w| w.as_number()).filter(|w| *w >= 0.0).unwrap_or(1.0);
        let is_dashed = entry(&style, "S").is_some_and(|s| s == Object::name("D"));
        let is_right = |d: &Vec<f64>| d.iter().all(|v| *v >= 0.0) && d.iter().any(|v| *v > 0.0);
        let dashes = is_dashed.then(|| numbers(&style, "D").filter(is_right).unwrap_or_else(|| vec![3.0]));
        Some(Guide { area, color, width, dashes: dashes.unwrap_or_default() })
    };
    ["CropBox", "BleedBox", "TrimBox", "ArtBox"].into_iter().filter_map(guide).collect()
}

/// The lines as a picture that is painted over that of the page.
pub(crate) fn picture(guides: &[Guide]) -> Option<Picture> {
    let item = |guide: &Guide| {
        let style = Style {
            width: guide.width,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 10.0,
            dashes: guide.dashes.clone(),
            phase: 0.0,
        };
        let shape = Shape::Stroke { path: Path::rect(&guide.area).shared(), style: Rc::new(style), adjusted: true };
        let paint = Paint::Flat(guide.color.map(|v| v.clamp(0.0, 1.0) as f32).into());
        Item { shape, matrix: Matrix::IDENTITY, paint, opacity: 1.0, clip: None, effect: None }
    };
    let items: Vec<Item> = guides.iter().map(item).collect();
    (!items.is_empty()).then(|| Picture { items, ..Picture::new(Blending::srgb()) })
}
