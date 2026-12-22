//! Text (ISO 32000-2 9).

use super::*;
use crate::path::extent;

/// How deep the glyphs of Type 3 fonts can show other ones.
const MAX_GLYPH_DEPTH: usize = 4;
/// How many pairs of glyphs are compared to find whether some overlap.
const MOST_PAIRS: usize = 20_000_000;

impl Interpreter<'_, '_, '_> {
    pub(super) fn text(&mut self, run: &mut Run<'_>, op: &Operation, visible: bool) -> Result<()> {
        let text = &mut run.state.text;
        match op.operator.as_slice() {
            b"BT" => {
                self.end_text(run);
                run.in_text = true;
                (run.matrix, run.line) = (ONE, ONE);
                run.text_start = run.state.text_knockout.then_some(self.picture.items.len());
            }
            b"ET" => {
                self.end_text(run);
                run.in_text = false;
                if let Some(area) = run.text_clip.take() {
                    self.clip(&mut run.state, area);
                }
            }
            b"Tc" => [text.character_spacing] = numbers(op)?,
            b"Tw" => [text.word_spacing] = numbers(op)?,
            b"Tz" => {
                let [percent] = numbers(op)?;
                text.scale = percent / 100.0;
            }
            b"TL" => [text.leading] = numbers(op)?,
            b"Ts" => [text.rise] = numbers(op)?,
            b"Tr" => {
                let [mode] = numbers(op)?;
                text.mode = mode as i64;
            }
            b"Tf" => {
                let [Object::Name(name), size] = op.operands.as_slice() else {
                    return Err(bad("Tf needs a name and a number (Table 103)"));
                };
                text.size = size.as_number().unwrap_or(0.0);
                text.font = None;
                let font = self.resource(run.resources, "Font", name.as_bytes())?;
                run.state.text.font = self.font(&font)?;
            }
            b"Td" | b"TD" => {
                let [x, y] = numbers(op)?;
                if op.operator == b"TD" {
                    text.leading = -y;
                }
                next_line(run, x, y);
            }
            b"Tm" => {
                let [a, b, c, d, e, f] = numbers(op)?;
                run.line = Matrix { a, b, c, d, e, f };
                run.matrix = run.line;
            }
            b"T*" => {
                let leading = text.leading;
                next_line(run, 0.0, -leading);
            }
            _ => {
                if let (b"\"", [word, character, _]) = (op.operator.as_slice(), op.operands.as_slice()) {
                    text.word_spacing = word.as_number().unwrap_or(0.0);
                    text.character_spacing = character.as_number().unwrap_or(0.0);
                }
                if matches!(op.operator.as_slice(), b"'" | b"\"") {
                    let leading = text.leading;
                    next_line(run, 0.0, -leading);
                }
                match op.operands.last() {
                    Some(Object::Array(items)) => self.show(run, items, visible)?,
                    Some(item) => self.show(run, std::slice::from_ref(item), visible)?,
                    None => {}
                }
            }
        }
        Ok(())
    }

    /// Shows strings, and moves the text matrix (9.4.4).
    fn show(&mut self, run: &mut Run<'_>, items: &[Object], visible: bool) -> Result<()> {
        let Some(font) = run.state.text.font.clone() else {
            return Err(bad("text is shown without a font that can be read (9.3.1)"));
        };
        let is_vertical = font.font.is_vertical();
        let text = run.state.text.clone();
        let mut shown: Vec<(DrawnGlyph, Matrix)> = Vec::new();
        let mut failure = None;
        'items: for item in items {
            let mut advance = |by: f64| {
                let (x, y) = if is_vertical { (0.0, by) } else { (by * text.scale, 0.0) };
                run.matrix = Matrix::translate(x, y).then(&run.matrix);
            };
            if let Some(value) = item.as_number() {
                advance(-value / 1000.0 * text.size);
                continue;
            }
            let Object::String(string) = item else {
                return Err(bad("TJ needs strings and numbers (Table 107)"));
            };
            let mut rest = string.as_bytes();
            while !rest.is_empty() {
                if self.items + shown.len() > MAX_ITEMS {
                    failure = Some(Error::new(ErrorKind::LimitExceeded, "the page has too many glyphs"));
                    break 'items;
                }
                let glyph = match font.font.next(rest) {
                    Ok(Some(glyph)) => glyph,
                    Ok(None) => break,
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                };
                rest = rest.get(glyph.length.max(1)..).unwrap_or_default();
                let spacing = text.character_spacing + if glyph.is_space { text.word_spacing } else { 0.0 };
                let by = glyph.advance * text.size + spacing;
                let size = Matrix { a: text.size * text.scale, b: 0.0, c: 0.0, d: text.size, e: 0.0, f: text.rise };
                let matrix = size.then(&run.matrix);
                let (x, y) = if is_vertical { (0.0, by) } else { (by * text.scale, 0.0) };
                run.matrix = Matrix::translate(x, y).then(&run.matrix);
                shown.push((glyph, matrix));
            }
        }
        if font.font.is_type3() {
            if visible && !matches!(text.mode, 3 | 7) {
                self.descriptions(run, &font, &shown);
            }
        } else if text.mode != 3 && (visible || text.mode >= 4) {
            self.glyphs(run, &font, &shown, visible);
        }
        failure.map_or(Ok(()), Err)
    }

    /// Paints glyphs whose matrices are from glyph space to user space.
    fn glyphs(&mut self, run: &mut Run<'_>, font: &LoadedFont, shown: &[(DrawnGlyph, Matrix)], visible: bool) {
        if font.font.is_embedded() {
            load_outlines(font, shown);
        }
        let mode = run.state.text.mode;
        for (glyph, matrix) in shown {
            let is_blank = glyph.text.as_ref().is_some_and(|t| t.chars().all(char::is_whitespace));
            let drawn: Vec<(Rc<SharedPath>, Matrix)> = match (glyph.glyph, font.substitute) {
                // A space needs no box for missing glyphs.
                (Some(0), _) if is_blank => Vec::new(),
                (Some(number), _) => {
                    let path = font.outlines.borrow().get(&number).cloned().flatten();
                    if path.is_none() {
                        self.warn("9.9", format!("a glyph of the font {} is damaged", font.font.name()));
                    }
                    path.map(|p| (p, Matrix::translate(-glyph.origin.0, -glyph.origin.1))).into_iter().collect()
                }
                (None, Some(index)) => self.substituted(index, glyph),
                (None, None) => {
                    let area = (!is_blank).then(|| box_of(glyph));
                    if visible
                        && mode != 7
                        && let Some(area) = &area
                    {
                        self.mark(&run.state, area, matrix);
                    }
                    if mode >= 4 {
                        // What is painted through the text stays there.
                        self.items += 1;
                        let device = matrix.then(&run.state.ctm);
                        let clip = run.text_clip.get_or_insert_default();
                        clip.extend(area.map(|area| (area, device, Rule::NonZero)));
                    }
                    continue;
                }
            };
            if mode >= 4 {
                run.text_clip.get_or_insert_default();
            }
            for (path, position) in drawn.into_iter().filter(|(path, _)| !path.steps.is_empty()) {
                let user = position.then(matrix);
                let device = user.then(&run.state.ctm);
                let area = (visible && matches!(mode, 0 | 2 | 4 | 6))
                    .then(|| (Shape::Fill { path: Rc::clone(&path), rule: Rule::NonZero }, device));
                let line = (visible && matches!(mode, 1 | 2 | 5 | 6)).then(|| {
                    // The line width is in user space.
                    let path = path.transformed(&user).shared();
                    let (style, adjusted) = (Rc::clone(&run.state.style), run.state.adjusted);
                    (Shape::Stroke { path, style, adjusted }, run.state.ctm)
                });
                self.area_and_line(&run.state, area, line);
                if mode >= 4
                    && let Some(area) = &mut run.text_clip
                {
                    self.items += 1;
                    area.push((path, device, Rule::NonZero));
                }
            }
        }
    }

    /// The characters of a glyph in a font that the caller has supplied. They
    /// are narrowed if they are wider than the glyph.
    fn substituted(&mut self, index: usize, glyph: &DrawnGlyph) -> Vec<(Rc<SharedPath>, Matrix)> {
        let font = &self.supplied[index].font;
        let em = f64::from(font.metrics().units_per_em);
        let mut width = 0.0;
        let mut out = Vec::new();
        for c in glyph.text.iter().flat_map(|t| t.chars()).filter(|c| !c.is_whitespace()) {
            let number = font.glyph_index(c).unwrap_or(0);
            if let Ok(outline) = font.outline(number) {
                let position = Matrix { a: 1.0 / em, b: 0.0, c: 0.0, d: 1.0 / em, e: width, f: 0.0 };
                out.push((Path::glyph(&outline), position));
            }
            width += f64::from(font.advance(number)) / em;
        }
        let is_vertical = glyph.origin != (0.0, 0.0);
        let narrow = if is_vertical || width <= glyph.advance || width == 0.0 { 1.0 } else { glyph.advance / width };
        let fitted = Matrix { a: narrow, b: 0.0, c: 0.0, d: 1.0, e: -glyph.origin.0, f: -glyph.origin.1 };
        out.into_iter().map(|(path, position)| (path, position.then(&fitted))).collect()
    }

    /// A light box in place of a glyph whose shape is not known.
    fn mark(&mut self, state: &State, area: &Rc<SharedPath>, matrix: &Matrix) {
        let shape = Shape::Fill { path: Rc::clone(area), rule: Rule::NonZero };
        let mut light = state.clone();
        light.alpha[0] *= 0.3;
        self.add(&light, shape, matrix.then(&state.ctm), false);
    }

    /// Paints the glyphs of a Type 3 font (9.6.4).
    fn descriptions(&mut self, run: &Run<'_>, font: &LoadedFont, shown: &[(DrawnGlyph, Matrix)]) {
        if self.glyph_depth >= MAX_GLYPH_DEPTH {
            return self.warn("9.6.4", "glyphs of Type 3 fonts are nested too deeply");
        }
        let Some(glyphs) = font.font.descriptions() else { return };
        for (glyph, matrix) in shown {
            let Some(code) = glyph.glyph.and_then(|code| u8::try_from(code).ok()) else { continue };
            let known = font.operations.borrow().get(&code).cloned();
            let operations = known.unwrap_or_else(|| {
                let (operations, error) = parse_damaged_content(glyphs.content(code).unwrap_or_default());
                if let Some(error) = error {
                    self.damaged(&error);
                }
                let operations = Rc::new(operations);
                font.operations.borrow_mut().insert(code, Rc::clone(&operations));
                operations
            });
            let is_shape = operations.iter().find(|op| matches!(op.operator.as_slice(), b"d0" | b"d1"));
            let is_shape = is_shape.is_some_and(|op| op.operator == b"d1");
            let allowed = if is_shape { Allowed::Shapes } else { run.allowed };
            let mut state = run.state.clone();
            state.ctm = glyphs.matrix().then(matrix).then(&run.state.ctm);
            let resources = glyphs.resources().unwrap_or(run.resources);
            self.glyph_depth += 1;
            if run.state.is_transparent() {
                // Each glyph is one object (9.3.8).
                let state = state.without_transparency();
                self.group(&run.state, None, (false, false, None), |this| {
                    this.operations(&operations, resources, state, allowed);
                });
            } else {
                let start = self.picture.items.len();
                self.operations(&operations, resources, state, allowed);
                if self.picture.items[start..].iter().any(is_transparent) {
                    self.join(start, false);
                }
            }
            self.glyph_depth -= 1;
        }
    }

    /// Glyphs of a text object that overlap do not show through each other
    /// (9.3.8).
    pub(super) fn end_text(&mut self, run: &mut Run<'_>) {
        let Some(start) = run.text_start.take() else { return };
        let items = self.picture.items.get(start..).unwrap_or_default();
        if items.iter().any(is_transparent) && overlap(items) {
            self.join(start, true);
        }
    }
}

/// The box in place of a glyph whose shape is not known.
fn box_of(glyph: &DrawnGlyph) -> Rc<SharedPath> {
    let area = &glyph.area;
    let (low, high) = if glyph.origin == (0.0, 0.0) { (0.0, 0.5) } else { (area.lly, area.ury) };
    let space = area.width() * 0.05;
    let rect = Rect { llx: area.llx + space, lly: low, urx: area.urx - space, ury: high };
    Path::rect(&rect).shared()
}

fn is_transparent(item: &Item) -> bool {
    let is_special = |effect: &Rc<Effect>| effect.mode != Mode::Normal || effect.mask.is_some() || effect.is_shape;
    item.opacity < 1.0 || item.effect.as_ref().is_some_and(is_special) || matches!(item.shape, Shape::Group(_))
}

/// Whether the rectangles around two items have a common part. If there are
/// too many to tell, they could have one.
fn overlap(items: &[Item]) -> bool {
    let mut boxes: Vec<[f64; 4]> = Vec::with_capacity(items.len());
    for item in items {
        let Shape::Fill { path, .. } = &item.shape else { return true };
        let Some([left, bottom, right, top]) = path.extent else { continue };
        let corners = [(left, bottom), (right, bottom), (right, top), (left, top)];
        boxes.extend(extent(&corners.map(|(x, y)| item.matrix.apply(x, y))));
    }
    boxes.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut left = MOST_PAIRS;
    boxes.iter().enumerate().any(|(i, a)| {
        let near = boxes[i + 1..].iter().take_while(|b| b[0] < a[2]);
        near.into_iter().any(|b| {
            left -= 1;
            left == 0 || (b[1] < a[3] && b[3] > a[1])
        })
    })
}

fn next_line(run: &mut Run<'_>, x: f64, y: f64) {
    run.line = Matrix::translate(x, y).then(&run.line);
    run.matrix = run.line;
}

/// Reads the outlines that are missing for some glyphs, all at once.
fn load_outlines(font: &LoadedFont, shown: &[(DrawnGlyph, Matrix)]) {
    let mut outlines = font.outlines.borrow_mut();
    let used: BTreeSet<u16> = shown.iter().filter_map(|(g, _)| g.glyph).collect();
    let missing: Vec<u16> = used.into_iter().filter(|g| !outlines.contains_key(g)).collect();
    if !missing.is_empty() {
        let found = font.font.outlines(&missing);
        outlines.extend(missing.into_iter().zip(found.iter().map(|o| Some(Path::glyph(o.as_ref()?)))));
    }
}
