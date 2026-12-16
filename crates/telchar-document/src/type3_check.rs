//! Diagnostics for Type 3 fonts in existing files (ISO 32000-2 9.6.4).

use crate::annotation::Point;
use crate::content::{Operation, check_nesting, parse_content};
use crate::geometry::{Matrix, Rect};
use crate::reader::Document;
use crate::redact_path::{Subpath, construct, values};
use crate::structure::err;
use crate::tags::Push;
use crate::type3::paints_inline_picture;
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result};
use std::collections::BTreeMap;

/// Whether the operations contain `d0` or `d1`, which only belong to the
/// start of glyph descriptions (Table 111).
pub(crate) fn sets_glyph_metrics(operations: &[Operation]) -> bool {
    operations.iter().any(|op| matches!(op.operator.as_slice(), b"d0" | b"d1"))
}

/// What a glyph description is checked against.
struct Font {
    /// `None` for a direct object.
    id: Option<ObjectId>,
    /// Thousandths of text space units for one unit of glyph space.
    scale: f64,
    /// The bounding box, unless it makes no statement.
    bbox: Option<Rect>,
    resources: Option<Dictionary>,
}

impl Document<'_> {
    pub(crate) fn check_type3_fonts(&self, push: &mut Push<'_>) {
        for id in self.file().object_ids() {
            // Errors of the object itself are reported by the file checks.
            let object = match self.file().get(id) {
                Ok(Some(IndirectBody::Object(object))) => object,
                Ok(Some(IndirectBody::Stream(stream))) => Object::Dictionary(stream.dict),
                _ => continue,
            };
            let mut pending = vec![(&object, Some(id))];
            while let Some((object, own)) = pending.pop() {
                match object {
                    Object::Array(items) => pending.extend(items.iter().map(|o| (o, None))),
                    Object::Dictionary(dict) if is_type3(dict) => {
                        // Fonts can be direct objects in resources.
                        let label = match own {
                            Some(id) => format!("Type 3 font {id}"),
                            None => format!("Type 3 font in the object {id}"),
                        };
                        let mut report = |clause: &'static str, m: String| push(clause, format!("{label}: {m}"));
                        if let Err(e) = self.check_type3_font(own, dict, &mut report) {
                            report("9.6.4", e.message);
                        }
                    }
                    Object::Dictionary(dict) => pending.extend(dict.iter().map(|(_, o)| (o, None))),
                    _ => {}
                }
            }
        }
    }

    fn check_type3_font(&self, id: Option<ObjectId>, dict: &Dictionary, report: &mut Push<'_>) -> Result<()> {
        let get = |key: &str| dict.get(key).map_or(Ok(Object::Null), |o| self.file().resolve(o));
        let list = |key: &str| -> Result<Option<Vec<f64>>> {
            let Object::Array(items) = get(key)? else { return Ok(None) };
            items.iter().map(|o| Ok(self.file().resolve(o)?.as_number())).collect()
        };
        let scale = match list("FontMatrix")?.as_deref() {
            Some([a, b, c, d, _, _]) if a * d != b * c => a * 1000.0,
            _ => {
                return Err(err("FontMatrix shall be an array of six numbers that can be inverted (Table 110)"));
            }
        };
        let bbox = match list("FontBBox")?.as_deref() {
            Some([0.0, 0.0, 0.0, 0.0]) => None,
            Some(&[a, b, c, d]) => Some(Rect::new(a, b, c, d)),
            _ => {
                report("9.6.4", "FontBBox shall be a rectangle (Table 110)".into());
                None
            }
        };
        let widths = list("Widths")?.ok_or_else(|| err("Widths shall be an array of numbers (Table 110)"))?;
        let code =
            |key: &str| Ok::<_, telchar_syntax::Error>(get(key)?.as_integer().and_then(|n| u8::try_from(n).ok()));
        let (Some(first), Some(last)) = (code("FirstChar")?, code("LastChar")?) else {
            return Err(err("FirstChar and LastChar shall be character codes (Table 110)"));
        };
        if i64::from(last) - i64::from(first) + 1 != widths.len() as i64 {
            report("9.6.4", "the length of Widths does not fit FirstChar and LastChar (Table 110)".into());
        }
        // The widths of each glyph, by name.
        let mut expected: BTreeMap<Vec<u8>, Vec<f64>> = BTreeMap::new();
        let differences = match get("Encoding")? {
            Object::Dictionary(encoding) => {
                self.file().resolve(encoding.get("Differences").unwrap_or(&Object::Null))?
            }
            _ => Object::Null,
        };
        let differences =
            differences.as_array().ok_or_else(|| err("Encoding shall have the entry Differences (Table 110)"))?;
        let mut next: Option<i64> = None;
        for item in differences {
            match (self.file().resolve(item)?, next) {
                (Object::Integer(code @ 0..=255), _) => next = Some(code),
                (Object::Name(name), Some(code @ 0..=255)) => {
                    let index = usize::try_from(code - i64::from(first)).ok();
                    let width = index.and_then(|i| widths.get(i)).copied().unwrap_or(0.0);
                    expected.entry(name.as_bytes().to_vec()).or_default().push(width);
                    next = Some(code + 1);
                }
                _ => {
                    report("9.6.5.1", "Differences shall consist of codes from 0 to 255 and names (Table 112)".into());
                    break;
                }
            }
        }
        let resources = match get("Resources")? {
            Object::Null => None,
            Object::Dictionary(d) => Some(d),
            _ => return Err(err("Resources shall be a dictionary (Table 110)")),
        };
        let tagged = self
            .resolved_dictionary(self.catalog(), "MarkInfo")?
            .is_some_and(|d| d.get("Marked") == Some(&Object::Boolean(true)));
        match dict.get("FontDescriptor") {
            None if tagged => {
                report("9.6.4", "FontDescriptor is required in tagged documents (Table 110)".into());
            }
            Some(o) if o.as_reference().is_none() => {
                report("9.6.4", "FontDescriptor shall be an indirect reference (Table 110)".into());
            }
            _ => {}
        }
        let Object::Dictionary(procedures) = get("CharProcs")? else {
            return Err(err("CharProcs shall be a dictionary (Table 110)"));
        };
        let font = Font { id, scale, bbox, resources };
        for (name, procedure) in procedures.iter() {
            let mut report = |clause, message: String| {
                report(clause, format!("glyph {}: {message}", String::from_utf8_lossy(name.as_bytes())));
            };
            let widths = expected.get(name.as_bytes()).map_or(&[][..], Vec::as_slice);
            if let Err(e) = self.check_glyph(&font, procedure, widths, &mut report) {
                report("9.6.4", e.message);
            }
        }
        Ok(())
    }

    fn check_glyph(&self, font: &Font, procedure: &Object, widths: &[f64], push: &mut Push<'_>) -> Result<()> {
        let stream = match procedure.as_reference().map(|id| self.file().get(id)).transpose()?.flatten() {
            Some(IndirectBody::Stream(stream)) => stream,
            _ => return Err(err("the description shall be a content stream (Table 110)")),
        };
        let operations = parse_content(&crate::decode::decode_stream(&stream)?)?;
        check_nesting(&operations)?;
        let Some((metrics, rest)) =
            operations.split_first().filter(|(first, _)| matches!(first.operator.as_slice(), b"d0" | b"d1"))
        else {
            return Err(err("the description shall begin with d0 or d1 (Table 110)"));
        };
        if sets_glyph_metrics(rest) {
            push("9.6.4", "d0 and d1 shall only be the first operator (Table 111)".into());
        }
        let colored = metrics.operator == b"d0";
        let operands: Option<Vec<f64>> = metrics.operands.iter().map(Object::as_number).collect();
        let operands = operands.ok_or_else(|| err("the operands of d0 and d1 shall be numbers (Table 111)"))?;
        // Rounding up to a thousandth of the font size is not visible.
        if widths.iter().any(|w| ((w - operands[0]) * font.scale).abs() > 1.0) {
            push("9.6.4", format!("the width {} is not the one in Widths (Table 111)", operands[0]));
        }
        if operands[1] != 0.0 {
            push("9.6.4", "the vertical displacement shall be 0 (Table 111)".into());
        }
        let tolerance = 1.0 / font.scale.abs().max(f64::MIN_POSITIVE);
        let is_within = |inner: &Rect, outer: &Rect, tolerance: f64| {
            inner.llx >= outer.llx - tolerance
                && inner.lly >= outer.lly - tolerance
                && inner.urx <= outer.urx + tolerance
                && inner.ury <= outer.ury + tolerance
        };
        let stated = match operands[..] {
            [_, _, a, b, c, d] => Some(Rect::new(a, b, c, d)),
            _ => None,
        };
        let has_area = |r: &Rect| r.width() > 0.0 && r.height() > 0.0;
        if let (Some(bbox), Some(all)) = (&stated, &font.bbox)
            && has_area(bbox)
            && !is_within(bbox, all, tolerance)
        {
            push("9.6.4", "the bounding box is not within FontBBox (Table 110)".into());
        }
        // With the hundredth of the font size as tolerance, only what can be
        // cut off visibly counts. A box without an area says nothing.
        let marks = self.marks(rest, font.resources.as_ref());
        if let (Some(marks), Some(bbox)) = (&marks, stated.filter(has_area).or(font.bbox))
            && !is_within(marks, &bbox, 10.0 * tolerance)
        {
            let name = if operands.len() == 6 { "the bounding box (Table 111)" } else { "FontBBox (Table 110)" };
            let [a, b, c, d] = [marks.llx, marks.lly, marks.urx, marks.ury].map(|v| (v * 100.0).round() / 100.0);
            push("9.6.4", format!("there are marks outside of {name}: they cover [{a} {b} {c} {d}]"));
        }
        self.check_inline_images("the description", font.resources.as_ref(), rest, push);
        // Colours in a description with d1 are ignored, but not forbidden.
        for op in rest {
            if !colored && paints_inline_picture(op) {
                push("9.6.4", "a description with d1 shall not include an image (Table 111)".into());
            }
            let key = match op.operator.as_slice() {
                b"Do" => "XObject",
                b"Tf" => "Font",
                b"gs" => "ExtGState",
                b"sh" => "Shading",
                _ => continue,
            };
            let Some(Object::Name(name)) = op.operands.first() else { continue };
            let found = match &font.resources {
                Some(resources) => self.resolved_dictionary(resources, key)?,
                None => None,
            };
            let Some(resource) = found.as_ref().and_then(|d| d.get_bytes(name.as_bytes())) else {
                let name = String::from_utf8_lossy(name.as_bytes());
                push("7.8.3", format!("the resource {name} is not in the Resources of the font"));
                continue;
            };
            let Some(id) = resource.as_reference() else { continue };
            if Some(id) == font.id {
                push("9.6.4", "the description uses its own font".into());
            }
            if key == "XObject" && !colored {
                let object = self.file().get(id)?;
                if crate::image::is_image(object.as_ref()) && !crate::image::is_stencil(object.as_ref()) {
                    push("9.6.4", "a description with d1 shall not include an image (Table 111)".into());
                }
            }
        }
        Ok(())
    }

    /// A rectangle around marks that the operations certainly make: filled
    /// paths, lines without their ends and corners, and images. Text, forms
    /// and what a clipping path can hide do not count.
    fn marks(&self, operations: &[Operation], resources: Option<&Dictionary>) -> Option<Rect> {
        /// The transformation, the line width if it is known, and whether
        /// something can hide marks.
        #[derive(Clone)]
        struct State(Matrix, Option<f64>, bool);
        let mut state = State(Matrix::IDENTITY, Some(1.0), false);
        let mut stack = Vec::new();
        let (mut path, mut at): (Vec<Subpath>, Point) = (Vec::new(), (0.0, 0.0));
        let mut clips = false;
        let mut points: Vec<Point> = Vec::new();
        for op in operations {
            let operator = op.operator.as_slice();
            let State(matrix, width, hidden) = &mut state;
            let mut mark = |p: Point| points.extend((!*hidden).then(|| matrix.apply(p.0, p.1)));
            match operator {
                b"q" => stack.push(state.clone()),
                b"Q" => state = stack.pop().unwrap_or(state),
                b"cm" => {
                    let [a, b, c, d, e, f] = values(op).ok()?;
                    *matrix = Matrix { a, b, c, d, e, f }.then(matrix);
                }
                b"w" => *width = values::<1>(op).ok().map(|[w]| w),
                // It can contain a line width, a soft mask or a constant alpha.
                b"gs" => (*width, *hidden) = (None, true),
                // Dashes leave gaps.
                b"d" => *width = None,
                b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h" => construct(op, &mut path, &mut at).ok()?,
                b"W" | b"W*" => clips = true,
                b"f" | b"F" | b"f*" | b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                    let half = match (operator, &width) {
                        (b"f" | b"F" | b"f*" | b"n", _) => None,
                        (_, width) => width.map(|w| w / 2.0),
                    };
                    for subpath in &mut path {
                        subpath.closed |= matches!(operator, b"s" | b"b" | b"b*");
                        let mut line = subpath.flattened(1.0 / 64.0);
                        if operator != b"n" && !operator.eq_ignore_ascii_case(b"s") && line.len() > 2 {
                            line.iter().for_each(|&p| mark(p));
                        }
                        let Some(half) = half else { continue };
                        if subpath.closed {
                            line.push(subpath.start);
                        }
                        for pair in line.windows(2) {
                            let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
                            let length = dx.hypot(dy);
                            if length > 0.0 {
                                let (x, y) = (-dy / length * half, dx / length * half);
                                for p in pair {
                                    mark((p.0 + x, p.1 + y));
                                    mark((p.0 - x, p.1 - y));
                                }
                            }
                        }
                    }
                    path.clear();
                    *hidden |= std::mem::take(&mut clips);
                }
                b"BI" => [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].into_iter().for_each(mark),
                b"Do" => {
                    let name = op.operands.first().and_then(Object::as_name)?;
                    let list = self.resolved_dictionary(resources?, "XObject").ok().flatten();
                    let id = list.as_ref().and_then(|d| d.get_bytes(name.as_bytes())).and_then(Object::as_reference);
                    let object = id.and_then(|id| self.file().get(id).ok().flatten());
                    if crate::image::is_image(object.as_ref()) {
                        [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].into_iter().for_each(mark);
                    }
                }
                // Text can become a clipping path.
                b"Tr" => *hidden = true,
                _ => {}
            }
        }
        crate::redact_path::bounds(points.into_iter().filter(|p| p.0.is_finite() && p.1.is_finite()))
    }
}

/// Whether a dictionary is a Type 3 font.
fn is_type3(dict: &Dictionary) -> bool {
    dict.has_type("Font") && dict.get_name("Subtype").is_some_and(|s| *s == "Type3")
}
