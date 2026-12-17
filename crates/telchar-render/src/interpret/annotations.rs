//! Annotations and form fields (ISO 32000-2 12.5), which are painted on top
//! of the page.

use super::*;
use crate::path::extent;

/// The standard types (Table 171).
const TYPES: [&str; 28] = [
    "Text",
    "Link",
    "FreeText",
    "Line",
    "Square",
    "Circle",
    "Polygon",
    "PolyLine",
    "Highlight",
    "Underline",
    "Squiggly",
    "StrikeOut",
    "Caret",
    "Stamp",
    "Ink",
    "Popup",
    "FileAttachment",
    "Sound",
    "Movie",
    "Screen",
    "Widget",
    "PrinterMark",
    "TrapNet",
    "Watermark",
    "3D",
    "Redact",
    "Projection",
    "RichMedia",
];

// Table 167
const INVISIBLE: i64 = 1;
const HIDDEN: i64 = 1 << 1;
const PRINT: i64 = 1 << 2;
const NO_ZOOM: i64 = 1 << 3;
const NO_ROTATE: i64 = 1 << 4;
const NO_VIEW: i64 = 1 << 5;

/// How far circles are from their control points.
const ROUND: f64 = 0.552_284_75;

impl Interpreter<'_, '_, '_> {
    /// Paints the annotations of a page in their order.
    pub(super) fn annotations(&mut self, page: &PageInfo) {
        let list = self.entry(&page.dict, "Annots").unwrap_or_else(|error| {
            self.damaged(&error);
            Object::Null
        });
        for annotation in list.as_array().unwrap_or_default() {
            let painted = match self.doc.file().resolve(annotation) {
                Ok(Object::Dictionary(dict)) => self.annotation(page, &dict),
                Ok(Object::Null) => Ok(()),
                Ok(_) => Err(bad("an annotation shall be a dictionary (12.5.2)")),
                Err(error) => Err(error),
            };
            if let Err(error) = painted {
                self.damaged(&error);
            }
        }
    }

    fn annotation(&mut self, page: &PageInfo, dict: &Dictionary) -> Result<()> {
        let subtype = self.entry(dict, "Subtype")?;
        let subtype = subtype.as_name().map(|name| String::from_utf8_lossy(name.as_bytes()).into_owned());
        let subtype = subtype.unwrap_or_default();
        let flags = self.entry(dict, "F")?.as_integer().unwrap_or(0);
        let is = |flag: i64| flags & flag != 0;
        let is_printed = self.options.purpose == Purpose::Print;
        // Windows with comments belong to viewers.
        if subtype == "Popup"
            || is(HIDDEN)
            || (is(INVISIBLE) && !TYPES.contains(&subtype.as_str()))
            || (is(NO_VIEW) && !is_printed)
        {
            return Ok(());
        }
        if let Some(layers) = &self.layers
            && let Some(content) = dict.get("OC")
            && !layers.is_visible(self.doc, content)?
        {
            return Ok(());
        }
        let &[a, b, c, d] = self.numbers(dict, "Rect")?.as_slice() else {
            return Err(bad("an annotation shall have a Rect (Table 166)"));
        };
        let rect = Rect::new(a.min(c), b.min(d), a.max(c), b.max(d));
        // Notes always look as if both flags were set (12.5.6.4).
        let is_note = subtype == "Text";
        let around = self.around_corner(&rect, is(NO_ZOOM) || is_note, is(NO_ROTATE) || is_note);

        let has_appearances = match self.entry(dict, "AP")? {
            Object::Dictionary(appearances) => Some(appearances),
            _ => None,
        };
        let Some(appearances) = has_appearances else {
            // `Print` only matters for appearances.
            if subtype == "Link" {
                return if is_printed { Ok(()) } else { self.border_of_link(page, dict, &rect, &around) };
            }
            if rect.width() > 0.0 && rect.height() > 0.0 && subtype != "Projection" && (is(PRINT) || !is_printed) {
                let message = format!("an annotation of the type {subtype} has no appearance and is missing");
                self.warn("12.5.5", message);
            }
            return Ok(());
        };
        if is_printed && !is(PRINT) {
            return Ok(());
        }
        let Some(normal) = self.normal_appearance(dict, &appearances)? else { return Ok(()) };
        let id = normal.as_reference().ok_or_else(|| bad("an appearance shall be a stream (12.5.5)"))?;
        let form = match self.doc.file().get(id)? {
            Some(IndirectBody::Stream(form)) => form,
            None | Some(IndirectBody::Object(Object::Null)) => return Ok(()),
            _ => return Err(bad("an appearance shall be a stream (12.5.5)")),
        };
        if let Some(layers) = &self.layers
            && let Some(content) = form.dict.get("OC")
            && !layers.is_visible(self.doc, content)?
        {
            return Ok(());
        }
        let (rect, around) = match self.entry(dict, "FixedPrint")? {
            Object::Dictionary(fixed) if subtype == "Watermark" => self.fixed_print(page, &fixed, &rect)?,
            _ => (rect, around),
        };
        let Some(fitted) = self.fitted(&form.dict, &rect)? else { return Ok(()) };

        let mut state = self.state_of(page);
        match self.entry(dict, "BM")?.as_name() {
            None => {}
            Some(name) => match Mode::named(name.as_bytes()) {
                Some(mode) => state.mode = mode,
                None => self.warn("11.3.5", "a blend mode does not exist, Normal is used"),
            },
        }
        let mut inner = state.clone().without_transparency();
        inner.ctm = fitted.then(&around);
        // It is like a group, also if it does not say so (12.5.5).
        let mut painted = Ok(());
        self.group(&state, None, (false, false, None), |this| {
            let run = this.run(&page.resources, inner, Allowed::All);
            painted = this.form(&run, id, &form);
        });
        painted
    }

    /// The graphics state at the beginning of an appearance.
    fn state_of(&mut self, page: &PageInfo) -> State {
        let devices = self.devices(&page.resources);
        let black = self.colored(device_space(1), devices, vec![0.0], LIKE_PAGES);
        State::new(ONE, black, LIKE_PAGES)
    }

    /// `N`, or one of the states that it has. `None` if the state has no
    /// appearance.
    fn normal_appearance(&mut self, dict: &Dictionary, appearances: &Dictionary) -> Result<Option<Object>> {
        let Some(normal) = appearances.get("N") else { return Ok(None) };
        let Object::Dictionary(states) = self.doc.file().resolve(normal)? else { return Ok(Some(normal.clone())) };
        let state = self.entry(dict, "AS")?;
        let Some(state) = state.as_name() else {
            self.warn("12.5.5", "an annotation with several appearances does not say which one it has");
            return Ok(None);
        };
        Ok(states.get_bytes(state.as_bytes()).cloned())
    }

    /// The matrix A, which fits an appearance into a rectangle (12.5.5).
    /// `None` if nothing can be seen.
    fn fitted(&self, form: &Dictionary, rect: &Rect) -> Result<Option<Matrix>> {
        let &[a, b, c, d] = self.numbers(form, "BBox")?.as_slice() else {
            return Err(bad("an appearance shall have a BBox (Table 93)"));
        };
        let matrix = match self.numbers(form, "Matrix")?.as_slice() {
            &[a, b, c, d, e, f] => Matrix { a, b, c, d, e, f },
            _ => ONE,
        };
        let Some([left, bottom, right, top]) = around(&Rect::new(a, b, c, d), &matrix) else { return Ok(None) };
        let scale = |from: f64, to: f64| if from > 0.0 { to / from } else { f64::NAN };
        let (x, y) = (scale(right - left, rect.width()), scale(top - bottom, rect.height()));
        if !(x.is_finite() && y.is_finite()) {
            return Ok(None);
        }
        Ok(Some(Matrix { a: x, b: 0.0, c: 0.0, d: y, e: rect.llx - left * x, f: rect.lly - bottom * y }))
    }

    /// What keeps the upper left corner of an annotation in its place, while
    /// the rest is not magnified or turned (12.5.3).
    fn around_corner(&self, rect: &Rect, no_zoom: bool, no_rotate: bool) -> Matrix {
        let zoom = self.options.zoom;
        let scale = if no_zoom && zoom > 0.0 { 1.0 / zoom } else { 1.0 };
        // The page is turned clockwise, and this turns back.
        let (cos, sin) = match self.turns {
            1 if no_rotate => (0.0, 1.0),
            2 if no_rotate => (-1.0, 0.0),
            3 if no_rotate => (0.0, -1.0),
            _ => (1.0, 0.0),
        };
        let turned = Matrix { a: cos * scale, b: sin * scale, c: -sin * scale, d: cos * scale, e: 0.0, f: 0.0 };
        if turned == ONE {
            return ONE;
        }
        Matrix::translate(-rect.llx, -rect.ury).then(&turned).then(&Matrix::translate(rect.llx, rect.ury))
    }

    /// Where a watermark is that has the same place on all pages
    /// (12.5.6.22). The medium is as large as the page.
    fn fixed_print(&self, page: &PageInfo, fixed: &Dictionary, rect: &Rect) -> Result<(Rect, Matrix)> {
        let matrix = match self.numbers(fixed, "Matrix")?.as_slice() {
            &[a, b, c, d, e, f] => Matrix { a, b, c, d, e, f },
            _ => ONE,
        };
        let part = |key: &str| Result::Ok(self.entry(fixed, key)?.as_number().unwrap_or(0.0));
        let at_origin = Rect::new(0.0, 0.0, rect.width(), rect.height());
        let [left, bottom, right, top] = around(&at_origin, &matrix).unwrap_or_default();
        let media = &page.media_box;
        let (w, h) = (media.width(), media.height());
        // From the page as it is seen to default user space.
        let (seen, upright) = match self.turns {
            1 => ((h, w), Matrix { a: 0.0, b: 1.0, c: -1.0, d: 0.0, e: w, f: 0.0 }),
            2 => ((w, h), Matrix { a: -1.0, b: 0.0, c: 0.0, d: -1.0, e: w, f: h }),
            3 => ((h, w), Matrix { a: 0.0, b: -1.0, c: 1.0, d: 0.0, e: 0.0, f: h }),
            _ => ((w, h), ONE),
        };
        let place = Matrix::translate(part("H")? * seen.0, part("V")? * seen.1);
        let place = place.then(&upright).then(&Matrix::translate(media.llx, media.lly));
        Ok((Rect::new(left, bottom, right, top), place))
    }

    /// Links without an appearance have a border, unless they say something
    /// else (Tables 166 and 168).
    fn border_of_link(&mut self, page: &PageInfo, dict: &Dictionary, rect: &Rect, around: &Matrix) -> Result<()> {
        let mut style =
            Style { width: 1.0, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dashes: Vec::new(), phase: 0.0 };
        let mut radii = [0.0; 2];
        let mut is_underline = false;
        if let Object::Dictionary(border) = self.entry(dict, "BS")? {
            style.width = self.entry(&border, "W")?.as_number().unwrap_or(1.0);
            let kind = self.entry(&border, "S")?;
            is_underline = kind == Object::name("U");
            if kind == Object::name("D") {
                let dashes = self.entry(&border, "D")?;
                let dashes = dashes.as_array().map_or_else(|| vec![3.into()], <[Object]>::to_vec);
                set_dashes(&mut style, &dashes, &0.into())?;
            }
        } else if let Object::Array(border) = self.entry(dict, "Border")? {
            let border = border.iter().map(|o| self.doc.file().resolve(o)).collect::<Result<Vec<_>>>()?;
            let number = |i: usize| border.get(i).and_then(Object::as_number);
            radii = [number(0).unwrap_or(0.0), number(1).unwrap_or(0.0)];
            style.width = number(2).unwrap_or(1.0);
            if let Some(Object::Array(dashes)) = border.get(3) {
                // An empty one hides the border in viewers.
                if dashes.is_empty() {
                    return Ok(());
                }
                set_dashes(&mut style, dashes, &0.into())?;
            }
        }
        let color = match self.entry(dict, "C")? {
            Object::Null => vec![0.0],
            _ => self.numbers(dict, "C")?,
        };
        if style.width <= 0.0 || !matches!(color.len(), 1 | 3 | 4) {
            return Ok(());
        }
        let mut path = Path::default();
        // The line is inside of the rectangle.
        let half = style.width / 2.0;
        let (left, right) = (rect.llx + half, rect.urx - half);
        let (bottom, top) = (rect.lly + half, rect.ury - half);
        if is_underline {
            path.steps.extend([Step::Move((rect.llx, bottom)), Step::Line((rect.urx, bottom))]);
        } else if right <= left || top <= bottom {
            return Ok(());
        } else {
            let [x, y] = [radii[0].clamp(0.0, (right - left) / 2.0), radii[1].clamp(0.0, (top - bottom) / 2.0)];
            if x > 0.0 && y > 0.0 {
                let (dx, dy) = (x * (1.0 - ROUND), y * (1.0 - ROUND));
                path.steps.extend([
                    Step::Move((left + x, bottom)),
                    Step::Line((right - x, bottom)),
                    Step::Curve((right - dx, bottom), (right, bottom + dy), (right, bottom + y)),
                    Step::Line((right, top - y)),
                    Step::Curve((right, top - dy), (right - dx, top), (right - x, top)),
                    Step::Line((left + x, top)),
                    Step::Curve((left + dx, top), (left, top - dy), (left, top - y)),
                    Step::Line((left, bottom + y)),
                    Step::Curve((left, bottom + dy), (left + dx, bottom), (left + x, bottom)),
                    Step::Close,
                ]);
            } else {
                path.add_rect(left, bottom, right - left, top - bottom);
            }
        }
        let mut state = self.state_of(page);
        let devices = Rc::clone(&state.stroke.devices);
        state.stroke = self.colored(device_space(color.len()), devices, color, LIKE_PAGES);
        let shape = Shape::Stroke { path: path.shared(), style: Rc::new(style), adjusted: false };
        self.add(&state, shape, *around, true);
        Ok(())
    }
}

/// The smallest upright rectangle around a transformed one: left, bottom,
/// right and top.
fn around(rect: &Rect, matrix: &Matrix) -> Option<[f64; 4]> {
    let corners = [(rect.llx, rect.lly), (rect.urx, rect.lly), (rect.urx, rect.ury), (rect.llx, rect.ury)];
    extent(&corners.map(|(x, y)| matrix.apply(x, y))).filter(|e| e.iter().all(|v| v.is_finite()))
}
