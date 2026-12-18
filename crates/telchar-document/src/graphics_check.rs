//! Diagnostics for graphics state parameter dictionaries (ISO 32000-2
//! 8.4.5), patterns (8.7) and content without colours (8.6.8) in existing
//! files.

use crate::content::{Operation, parse_content};
use crate::reader::Document;
use crate::structure::err;
use crate::tags::Push;
use crate::type3::{COLOR_OPERATORS, COLOR_STATE, paints_inline_picture};
use std::collections::BTreeSet;
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result, Stream};

/// How many operations of one uncoloured pattern are examined.
const MAX_OPERATIONS: usize = 5_000_000;

impl Document<'_> {
    /// Checks the graphics state parameter dictionaries in all resources and
    /// shading patterns, and the patterns.
    pub(crate) fn check_graphics(&self, push: &mut Push<'_>) {
        let mut seen = BTreeSet::new();
        for id in self.file().object_ids() {
            let Ok(Some(body)) = self.file().get(id) else { continue };
            let Some(dict) = body.dictionary() else { continue };
            // Resources can be objects themselves.
            let own = self.resolved_dictionary(dict, "Resources").ok().flatten();
            for resources in own.iter().chain([dict]) {
                let Ok(Some(states)) = self.resolved_dictionary(resources, "ExtGState") else { continue };
                if dict.contains_key("PatternType") && std::ptr::eq(resources, dict) {
                    continue;
                }
                for (name, state) in states.iter() {
                    if state.as_reference().is_none_or(|id| seen.insert(id)) {
                        let place = match state.as_reference() {
                            Some(id) => format!("graphics state {id}"),
                            None => format!("graphics state {} of {id}", String::from_utf8_lossy(name.as_bytes())),
                        };
                        self.check_state(&place, state, push);
                    }
                }
            }
            if dict.contains_key("PatternType")
                && let Err(e) = self.check_pattern(id, &body, &mut seen, push)
            {
                push("8.7", format!("pattern {id}: {}", e.message));
            }
        }
    }

    /// Checks the types and values of Table 57.
    fn check_state(&self, place: &str, state: &Object, push: &mut Push<'_>) {
        let Ok(Object::Dictionary(d)) = self.file().resolve(state) else {
            return push("8.4.5", format!("{place} shall be a dictionary (Table 56)"));
        };
        let number = |o: &Object, low: f64, high: f64| o.as_number().is_some_and(|v| (low..=high).contains(&v));
        let whole = |o: &Object, high: i64| o.as_integer().is_some_and(|v| (0..=high).contains(&v));
        let numbers = |o: &Object| {
            let is_number = |o: &Object| self.file().resolve(o).is_ok_and(|o| o.as_number().is_some());
            o.as_array().is_some_and(|a| a.iter().all(is_number))
        };
        for (key, value) in d.iter() {
            let Ok(value) = self.file().resolve(value) else { continue };
            let (is_right, rule) = match key.as_bytes() {
                _ if value == Object::Null => continue,
                b"LW" => (number(&value, 0.0, f64::INFINITY), "a number that is not negative"),
                b"LC" | b"LJ" => (whole(&value, 2), "0, 1 or 2"),
                b"ML" => (value.as_number().is_some(), "a number"),
                b"D" => {
                    let dash = value.as_array().unwrap_or_default();
                    let resolved: Vec<Object> = dash.iter().filter_map(|o| self.file().resolve(o).ok()).collect();
                    let is_dash = |r: &[Object]| matches!(r, [a, b] if numbers(a) && b.as_number().is_some());
                    (is_dash(&resolved), "an array and a number")
                }
                b"RI" => (value.as_name().is_some(), "a name"),
                b"OP" | b"op" | b"SA" | b"AIS" | b"TK" => (matches!(value, Object::Boolean(_)), "a boolean"),
                b"OPM" => (whole(&value, 1), "0 or 1"),
                b"Font" => (self.is_font_and_size(&value), "a reference to a font, and a size"),
                b"FL" => (number(&value, 0.0, 100.0), "a number from 0 to 100"),
                b"SM" | b"CA" | b"ca" => (number(&value, 0.0, 1.0), "a number from 0 to 1"),
                b"HTO" => (numbers(&value) && value.as_array().is_some_and(|a| a.len() == 2), "two numbers"),
                b"BM" => (matches!(value, Object::Name(_) | Object::Array(_)), "a name or an array"),
                b"SMask" => {
                    let is_mask = match &value {
                        Object::Name(name) => *name == "None",
                        other => other.as_dictionary().is_some_and(|d| d.contains_key("G") && d.contains_key("S")),
                    };
                    (is_mask, "None or a soft-mask dictionary")
                }
                b"UseBlackPtComp" => {
                    let known = |name: &telchar_syntax::Name| ["ON", "OFF", "Default"].iter().any(|n| *name == **n);
                    (value.as_name().is_some_and(known), "ON, OFF or Default")
                }
                _ => continue,
            };
            if !is_right {
                let key = String::from_utf8_lossy(key.as_bytes());
                push("8.4.5", format!("{place}: {key} shall be {rule} (Table 57)"));
            }
        }
        self.check_device_state(&d, &mut |clause, message| push(clause, format!("{place}: {message}")));
    }

    fn is_font_and_size(&self, value: &Object) -> bool {
        let Some([font, size]) = value.as_array() else { return false };
        font.as_reference().is_some()
            && matches!(self.file().resolve(font), Ok(Object::Dictionary(d)) if d.has_type("Font"))
            && self.file().resolve(size).is_ok_and(|size| size.as_number().is_some())
    }

    fn check_pattern(
        &self,
        id: ObjectId,
        body: &IndirectBody,
        seen: &mut BTreeSet<ObjectId>,
        push: &mut Push<'_>,
    ) -> Result<()> {
        let mut report = |clause, message: String| push(clause, format!("pattern {id}: {message}"));
        let Some(dict) = body.dictionary() else { return Ok(()) };
        let get = |key: &str| dict.get(key).map_or(Ok(Object::Null), |o| self.file().resolve(o));
        let numbers = |key: &str| -> Result<Option<Vec<f64>>> {
            let Object::Array(items) = get(key)? else { return Ok(None) };
            items.iter().map(|o| Ok(self.file().resolve(o)?.as_number())).collect()
        };
        if dict.contains_key("Matrix") && numbers("Matrix")?.is_none_or(|m| m.len() != 6) {
            report("8.7.2", "Matrix shall consist of six numbers".into());
        }
        match get("PatternType")?.as_integer() {
            Some(1) => {}
            Some(2) => {
                let shading = match dict.get("Shading") {
                    Some(Object::Reference(id)) => self.file().get(*id)?.and_then(|b| b.dictionary().cloned()),
                    Some(Object::Dictionary(d)) => Some(d.clone()),
                    _ => None,
                };
                if shading.is_none_or(|d| !d.contains_key("ShadingType")) {
                    report("8.7.4.1", "Shading shall be a shading (Table 75)".into());
                }
                if let Some(state) = dict.get("ExtGState")
                    && state.as_reference().is_none_or(|id| seen.insert(id))
                {
                    self.check_state(&format!("pattern {id}, ExtGState"), state, push);
                }
                return Ok(());
            }
            _ => {
                report("8.7.2", "PatternType shall be 1 or 2".into());
                return Ok(());
            }
        }
        let IndirectBody::Stream(stream) = body else {
            return Err(err("a tiling pattern shall be a stream (8.7.3.1)"));
        };
        let paint = get("PaintType")?;
        for (key, value, high) in [("PaintType", &paint, 2), ("TilingType", &get("TilingType")?, 3)] {
            if !value.as_integer().is_some_and(|v| (1..=high).contains(&v)) {
                report("8.7.3.1", format!("{key} shall be an integer from 1 to {high} (Table 74)"));
            }
        }
        if numbers("BBox")?.is_none_or(|b| b.len() != 4) {
            report("8.7.3.1", "BBox shall be a rectangle (Table 74)".into());
        }
        for key in ["XStep", "YStep"] {
            if get(key)?.as_number().is_none_or(|v| v == 0.0) {
                report("8.7.3.1", format!("{key} shall be a number other than 0 (Table 74)"));
            }
        }
        if !matches!(get("Resources")?, Object::Dictionary(_)) {
            report("8.7.3.1", "Resources shall be a dictionary (Table 74)".into());
        }
        if paint.as_integer() == Some(2) {
            for what in self.colors_in(stream)? {
                report("8.7.3.3", format!("uncoloured content shall not have {what}; it is ignored"));
            }
        }
        Ok(())
    }

    /// What specifies colours in the content of `stream`, and in the forms
    /// that it paints (8.6.8): each kind once.
    fn colors_in(&self, stream: &Stream) -> Result<BTreeSet<String>> {
        let mut found = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut left = MAX_OPERATIONS;
        let mut stack = vec![(stream.clone(), Dictionary::new())];
        while let Some((stream, inherited)) = stack.pop() {
            let resources = self.resolved_dictionary(&stream.dict, "Resources")?.unwrap_or(inherited);
            let operations: Vec<Operation> = parse_content(&self.stream_data(&stream)?)?;
            left = left.checked_sub(operations.len()).ok_or_else(|| err("the content is too long to be examined"))?;
            for op in &operations {
                if COLOR_OPERATORS.contains(&op.operator.as_slice()) {
                    found.insert(format!("the operator {}", op.operator_str()));
                }
                if paints_inline_picture(op) {
                    found.insert("images other than stencil masks".into());
                }
                let category = match op.operator.as_slice() {
                    b"Do" => "XObject",
                    b"gs" => "ExtGState",
                    _ => continue,
                };
                let Some(Object::Name(name)) = op.operands.first() else { continue };
                let entries = self.resolved_dictionary(&resources, category)?.unwrap_or_default();
                let Some(entry) = entries.get_bytes(name.as_bytes()) else { continue };
                if category == "ExtGState" {
                    if let Object::Dictionary(state) = self.file().resolve(entry)? {
                        let colors = COLOR_STATE.iter().filter(|key| state.contains_key(key));
                        found.extend(colors.map(|key| format!("the graphics state parameter {key}")));
                    }
                    continue;
                }
                let Some(id) = entry.as_reference() else { continue };
                let object = self.file().get(id)?;
                if crate::image::is_image(object.as_ref()) {
                    if !crate::image::is_stencil(object.as_ref()) {
                        found.insert("images other than stencil masks".into());
                    }
                } else if let Some(IndirectBody::Stream(form)) = object
                    && seen.insert(id)
                {
                    stack.push((form, resources.clone()));
                }
            }
        }
        Ok(found)
    }
}
