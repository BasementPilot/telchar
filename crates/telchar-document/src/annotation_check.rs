//! Conformance diagnostics for annotations (ISO 32000-2 12.5). Links and
//! widgets have further rules, which are checked with the navigation and the
//! form.

use crate::annotation::AnnotationState;
use crate::annotation_reader::{annotation_list, numbers_of};
use crate::annotation_writer::flags;
use crate::appearance::DefaultAppearance;
use crate::form_reader::text_of;
use crate::geometry::Rect;
use crate::graphics::BlendMode;
use crate::reader::{Document, PageInfo};
use crate::rich_text::RichText;
use crate::structure::err;
use crate::tags::Push;
use telchar_file::Version;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId, Result, decode_text_string};
use std::collections::{BTreeMap, BTreeSet};

/// The line endings of Table 179.
const ENDINGS: [&str; 10] =
    ["Square", "Circle", "Diamond", "OpenArrow", "ClosedArrow", "None", "Butt", "ROpenArrow", "RClosedArrow", "Slash"];

/// The intents that the standard defines, by type of annotation.
const INTENTS: [(&str, &[&str]); 5] = [
    ("FreeText", &["FreeText", "FreeTextCallout", "FreeTextTypeWriter"]),
    ("Line", &["Line", "LineArrow", "LineDimension"]),
    ("Polygon", &["Polygon", "PolygonCloud", "PolygonDimension"]),
    ("PolyLine", &["PolyLine", "PolyLineDimension"]),
    ("Stamp", &["Stamp", "StampSnapshot", "StampImage"]),
];

/// Tables 134 and 135.
const BLEND_MODES: [BlendMode; 16] = [
    BlendMode::Normal,
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::HardLight,
    BlendMode::SoftLight,
    BlendMode::Difference,
    BlendMode::Exclusion,
    BlendMode::Hue,
    BlendMode::Saturation,
    BlendMode::Color,
    BlendMode::Luminosity,
];

/// Markup annotations (Table 171).
const MARKUP: [&str; 18] = [
    "Text",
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
    "FileAttachment",
    "Sound",
    "Redact",
    "Projection",
];

/// One annotation being checked.
struct Checked<'c, 'a> {
    document: &'c Document<'a>,
    dict: &'c Dictionary,
    subtype: &'c Name,
    id: Option<ObjectId>,
    name: String,
}

impl Document<'_> {
    pub(crate) fn check_annotations(&self, pages: &[PageInfo], push: &mut Push<'_>) {
        let mut seen: BTreeMap<ObjectId, ObjectId> = BTreeMap::new();
        for page in pages {
            if let Err(e) = self.page_annotations(page, &mut seen, push) {
                push("12.5.2", format!("the annotations of page {}: {e}", page.id));
            }
        }
    }

    fn page_annotations(
        &self,
        page: &PageInfo,
        seen: &mut BTreeMap<ObjectId, ObjectId>,
        push: &mut Push<'_>,
    ) -> Result<()> {
        let file = self.file();
        if let Some(annotations) = page.dict.get("Annots")
            && !matches!(file.resolve(annotations)?, Object::Array(_) | Object::Null)
        {
            push("7.7.3.3", format!("Annots of page {} shall be an array (Table 31)", page.id));
        }
        let list = annotation_list(file, page)?;
        let ids: BTreeSet<ObjectId> = list.iter().filter_map(Object::as_reference).collect();
        let mut names = BTreeSet::new();
        for object in &list {
            let id = object.as_reference();
            let name =
                id.map_or_else(|| format!("a direct annotation of page {}", page.id), |id| format!("annotation {id}"));
            if let Some(id) = id
                && let Some(other) = seen.insert(id, page.id)
            {
                push(
                    "12.5.2",
                    format!("{name} shall be referenced from one page only, not from {other} and {}", page.id),
                );
                continue;
            }
            let dict = match file.resolve(object) {
                Ok(Object::Dictionary(dict)) => dict,
                Ok(_) => {
                    push("12.5.2", format!("{name} shall be a dictionary"));
                    continue;
                }
                Err(e) => {
                    push("12.5.2", format!("{name}: {e}"));
                    continue;
                }
            };
            let Some(subtype) = dict.get_name("Subtype") else {
                push("12.5.2", format!("{name} shall have a Subtype (Table 166)"));
                continue;
            };
            if let Some(Object::String(unique)) = dict.get("NM").map(|o| file.resolve(o)).transpose()?
                && !names.insert(decode_text_string(unique.as_bytes())?.text)
            {
                push("12.5.2", format!("the name NM of {name} shall be unique on the page (Table 166)"));
            }
            let name = format!("{} {name}", String::from_utf8_lossy(subtype.as_bytes()));
            let checked = Checked { document: self, dict: &dict, subtype, id, name };
            if let Err(e) = checked.run(page, &ids, push) {
                push("12.5.2", format!("{}: {e}", checked.name));
            }
        }
        Ok(())
    }
}

impl Checked<'_, '_> {
    fn is(&self, names: &[&str]) -> bool {
        names.iter().any(|n| *self.subtype == **n)
    }

    fn get(&self, key: &str) -> Result<Option<Object>> {
        let value = self.dict.get(key).map(|o| self.document.file().resolve(o)).transpose()?;
        Ok(value.filter(|v| *v != Object::Null))
    }

    fn numbers(&self, key: &str) -> Result<Option<Vec<f64>>> {
        numbers_of(self.document.file(), self.dict.get(key))
    }

    fn has_name(&self, key: &str, names: &[&str]) -> Result<bool> {
        Ok(self.get(key)?.as_ref().and_then(Object::as_name).is_some_and(|n| names.iter().any(|m| *n == **m)))
    }

    fn run(&self, page: &PageInfo, on_page: &BTreeSet<ObjectId>, push: &mut Push<'_>) -> Result<()> {
        self.common(page, push)?;
        if self.is(&MARKUP) {
            self.relations(on_page, push)?;
        }
        self.geometry(push)?;
        self.specific(push)
    }

    /// Table 166.
    fn common(&self, page: &PageInfo, push: &mut Push<'_>) -> Result<()> {
        let name = &self.name;
        let rect = match self.get("Rect")?.map(|r| Rect::from_object(&r)) {
            Some(Ok(rect)) => Some(rect),
            _ => {
                push("12.5.2", format!("{name} shall have a rectangle Rect (Table 166)"));
                None
            }
        };
        if let Some(p) = self.dict.get_reference("P")
            && p != page.id
        {
            push("12.5.2", format!("P of {name} shall refer to its page (Table 166)"));
        }
        let ap = self.get("AP")?;
        let normal = match &ap {
            Some(Object::Dictionary(ap)) => match ap.get("N") {
                // Whether there is a subdictionary of states.
                Some(Object::Reference(id)) => match self.document.file().get(*id)? {
                    Some(IndirectBody::Stream(_)) => Some(false),
                    Some(IndirectBody::Object(Object::Dictionary(_))) => Some(true),
                    _ => None,
                },
                Some(Object::Dictionary(_)) => Some(true),
                _ => None,
            },
            _ => None,
        };
        // Widgets are checked with the form. Earlier versions did not
        // require appearances.
        let exempt = self.is(&["Popup", "Projection", "Link", "Widget"])
            || rect.is_none_or(|r| r.width() == 0.0 && r.height() == 0.0)
            || self.document.version() < Version::PDF_2_0;
        if ap.is_none() && !exempt {
            push("12.5.2", format!("{name} shall have an appearance AP (Table 166)"));
        }
        if ap.is_some() {
            if let Some(Object::Dictionary(ap)) = &ap {
                for key in ["R", "D"].into_iter().filter(|key| ap.contains_key(key)) {
                    let valid = match ap.get(key) {
                        Some(Object::Reference(id)) => {
                            self.document.file().get(*id)?.is_none_or(|body| body.dictionary().is_some())
                        }
                        other => matches!(other, Some(Object::Dictionary(_) | Object::Null)),
                    };
                    if !valid {
                        push("12.5.5", format!("{key} of the appearances of {name} shall be a form or dictionary"));
                    }
                }
            }
            match normal {
                None => push("12.5.5", format!("the appearances of {name} shall have an entry N (Table 170)")),
                Some(states) if states && self.get("AS")?.is_none() => {
                    push("12.5.2", format!("{name} has several appearances and shall have AS (Table 166)"));
                }
                Some(_) => {}
            }
            if self.is(&["Popup"]) {
                push("12.5.6.14", format!("{name} shall have no appearance"));
            }
        }
        if let Some(bits) = self.get("F")?.and_then(|o| o.as_integer())
            && bits & !flags::ALL != 0
        {
            push("12.5.3", format!("the flags F of {name} have undefined bits (Table 167)"));
        }
        for key in ["C", "IC"] {
            let Some(values) = self.numbers(key)? else { continue };
            let count = if key == "IC" && self.is(&["Redact"]) {
                values.len() == 3
            } else {
                matches!(values.len(), 0 | 1 | 3 | 4)
            };
            if !count || values.iter().any(|v| !(0.0..=1.0).contains(v)) {
                push("12.5.2", format!("{key} of {name} shall be a colour with components from 0.0 to 1.0"));
            }
        }
        for key in ["CA", "ca"] {
            if self.get(key)?.is_some_and(|o| !o.as_number().is_some_and(|v| (0.0..=1.0).contains(&v))) {
                push("12.5.2", format!("the opacity {key} of {name} shall be between 0 and 1 (Table 166)"));
            }
        }
        self.border(push)?;
        if let Some(mode) = self.get("BM")?
            && !mode.as_name().is_some_and(|n| BLEND_MODES.iter().any(|m| *n == *m.name()))
        {
            push("12.5.2", format!("BM of {name} shall be a blend mode of Table 134 or 135 (Table 166)"));
        }
        if self.dict.contains_key("H") {
            if self.is(&["Link"]) && !self.has_name("H", &["N", "I", "O", "P"])? {
                push("12.5.6.5", format!("H of {name} shall be N, I, O or P (Table 176)"));
            }
            if self.is(&["Widget"]) && !self.has_name("H", &["N", "I", "O", "P", "T"])? {
                push("12.5.6.19", format!("H of {name} shall be N, I, O, P or T (Table 191)"));
            }
        }
        if let Some(Object::Dictionary(effect)) = self.get("BE")?
            && effect.get("I").and_then(Object::as_number).is_some_and(|i| !(0.0..=2.0).contains(&i))
        {
            push("12.5.4", format!("the intensity of the border effect of {name} shall be from 0 to 2 (Table 169)"));
        }
        Ok(())
    }

    /// `BS` and `Border` (Tables 166 and 168).
    fn border(&self, push: &mut Push<'_>) -> Result<()> {
        let name = &self.name;
        let file = self.document.file();
        let is_length = |v: &f64| *v >= 0.0;
        match self.get("BS")? {
            None => {}
            Some(Object::Dictionary(bs)) => {
                let get = |key: &str| bs.get(key).map(|o| file.resolve(o)).transpose();
                if bs.contains_key("Type") && !bs.has_type("Border") {
                    push("12.5.4", format!("the Type of BS of {name} shall be Border (Table 168)"));
                }
                if get("W")?.is_some_and(|w| !w.as_number().is_some_and(|w| is_length(&w))) {
                    push("12.5.4", format!("the width W of the border of {name} shall not be negative (Table 168)"));
                }
                if get("S")?.is_some_and(|s| s.as_name().is_none()) {
                    push("12.5.4", format!("the style S of the border of {name} shall be a name (Table 168)"));
                }
                if bs.contains_key("D")
                    && !numbers_of(file, bs.get("D"))?.is_some_and(|dashes| dashes.iter().all(is_length))
                {
                    push("12.5.4", format!("D of the border of {name} shall be an array of lengths (Table 168)"));
                }
            }
            Some(_) => push("12.5.4", format!("BS of {name} shall be a dictionary (Table 168)")),
        }
        if let Some(border) = self.get("Border")? {
            let items = border.as_array().unwrap_or_default();
            let numbers = numbers_of(file, Some(&Object::Array(items.iter().take(3).cloned().collect())))?;
            let mut valid = matches!(items.len(), 3 | 4) && numbers.is_some_and(|n| n.iter().all(is_length));
            if let Some(dashes) = items.get(3) {
                valid &= numbers_of(file, Some(dashes))?.is_some_and(|d| d.iter().all(is_length));
            }
            if !valid {
                let expected = "two radii, a width and optionally an array of dashes";
                push("12.5.2", format!("Border of {name} shall be {expected} (Table 166)"));
            }
        }
        Ok(())
    }

    /// Replies, groups, states and popup windows (12.5.6.2, 12.5.6.3).
    fn relations(&self, on_page: &BTreeSet<ObjectId>, push: &mut Push<'_>) -> Result<()> {
        let name = &self.name;
        let file = self.document.file();
        let reply = self.dict.get_reference("IRT");
        if self.dict.contains_key("IRT") {
            match reply {
                Some(id) if on_page.contains(&id) && self.id != Some(id) => {
                    if self.has_name("RT", &["Group"])? && file.get_dictionary(id)?.contains_key("IRT") {
                        push("12.5.6.2", format!("{name} is grouped with {id}, which shall not have IRT"));
                    }
                }
                _ => {
                    push("12.5.6.2", format!("IRT of {name} shall refer to an annotation of the same page (Table 172)"))
                }
            }
        } else if self.dict.contains_key("RT") {
            push("12.5.6.2", format!("{name} has RT and shall have IRT (Table 172)"));
        }
        if self.dict.contains_key("RT") && !self.has_name("RT", &["R", "Group"])? {
            push("12.5.6.2", format!("RT of {name} shall be R or Group (Table 172)"));
        }
        if let Some(window) = self.dict.get_reference("Popup") {
            let window = file.get_dictionary(window).unwrap_or_default();
            if !window.get_name("Subtype").is_some_and(|s| *s == "Popup") {
                push("12.5.6.2", format!("Popup of {name} shall refer to a popup annotation (Table 172)"));
            }
        }
        if self.is(&["Text"]) && (self.dict.contains_key("State") || self.dict.contains_key("StateModel")) {
            let text = |key: &str| -> Result<Option<String>> {
                match self.get(key)? {
                    Some(Object::String(s)) => Ok(Some(decode_text_string(s.as_bytes())?.text)),
                    _ => Ok(None),
                }
            };
            let (state, model) = (text("State")?, text("StateModel")?);
            match (&state, &model) {
                (Some(_), None) => push("12.5.6.4", format!("{name} has State and shall have StateModel (Table 175)")),
                (Some(state), Some(model))
                    if (model == "Marked" || model == "Review")
                        && !AnnotationState::ALL.iter().any(|s| s.name() == state && s.model() == model) =>
                {
                    push("12.5.6.3", format!("{state:?} is not a state of the model {model} (Table 174)"));
                }
                _ => {}
            }
            if reply.is_none() || !self.dict.contains_key("T") {
                push("12.5.6.3", format!("{name} sets a state and shall have T and IRT"));
            }
        }
        Ok(())
    }

    /// Points, rectangles and line endings.
    fn geometry(&self, push: &mut Push<'_>) -> Result<()> {
        let name = &self.name;
        let quads = self.numbers("QuadPoints")?;
        let marks_text = self.is(&["Highlight", "Underline", "Squiggly", "StrikeOut"]);
        if marks_text && quads.is_none() || quads.as_ref().is_some_and(|q| q.is_empty() || q.len() % 8 != 0) {
            push("12.5.6.10", format!("{name} shall have QuadPoints with 8 numbers for each area (Table 182)"));
        }
        if self.is(&["Line"]) {
            if self.numbers("L")?.is_none_or(|l| l.len() != 4) {
                push("12.5.6.7", format!("{name} shall have four coordinates L (Table 178)"));
            }
            if self.dict.contains_key("LLE") && !self.dict.contains_key("LL") {
                push("12.5.6.7", format!("{name} has LLE and shall have LL (Table 178)"));
            }
            for key in ["LLE", "LLO"] {
                if self.get(key)?.and_then(|o| o.as_number()).is_some_and(|v| v < 0.0) {
                    push("12.5.6.7", format!("{key} of {name} shall not be negative (Table 178)"));
                }
            }
        }
        if self.is(&["Polygon", "PolyLine"]) {
            match (self.numbers("Vertices")?, self.dict.contains_key("Path")) {
                // Vertices is ignored then.
                (_, true) => {}
                (None, false) => push("12.5.6.9", format!("{name} shall have Vertices or Path (Table 181)")),
                (Some(v), false) if v.len() % 2 != 0 || v.len() < 4 => {
                    push("12.5.6.9", format!("Vertices of {name} shall be pairs of coordinates (Table 181)"));
                }
                _ => {}
            }
        }
        if self.is(&["Ink"]) {
            let lines = match self.get("InkList")? {
                Some(Object::Array(lines)) => lines,
                _ => Vec::new(),
            };
            let mut valid = !lines.is_empty();
            for line in &lines {
                valid &= numbers_of(self.document.file(), Some(line))?.is_some_and(|l| l.len() % 2 == 0);
            }
            if !valid {
                push("12.5.6.13", format!("{name} shall have an array InkList of lines (Table 185)"));
            }
        }
        if self.is(&["Polygon", "PolyLine", "Ink"])
            && let Some(Object::Array(segments)) = self.get("Path")?
        {
            for (i, segment) in segments.iter().enumerate() {
                let count = numbers_of(self.document.file(), Some(segment))?.map_or(0, |s| s.len());
                if count != 2 && (i == 0 || count != 6) {
                    push("12.5.6.9", format!("Path of {name} shall contain operands of m, l and c (Table 181)"));
                    break;
                }
            }
        }
        if let Some(difference) = self.numbers("RD")? {
            let rect = self.get("Rect")?.and_then(|r| Rect::from_object(&r).ok());
            let valid = match (&difference[..], rect) {
                ([left, top, right, bottom], Some(r)) => {
                    difference.iter().all(|d| *d >= 0.0) && left + right < r.width() && top + bottom < r.height()
                }
                _ => false,
            };
            if !valid {
                push("12.5.6.8", format!("RD of {name} shall leave a part of the rectangle Rect"));
            }
        }
        if let Some(endings) = self.get("LE")? {
            let file = self.document.file();
            let is_ending = |o: &Object| {
                file.resolve(o).is_ok_and(|o| o.as_name().is_some_and(|n| ENDINGS.iter().any(|e| *n == **e)))
            };
            let valid = match &endings {
                Object::Array(items) => items.len() == 2 && items.iter().all(is_ending),
                other => self.is(&["FreeText"]) && is_ending(other),
            };
            if !valid {
                push("12.5.6.7", format!("LE of {name} shall name line endings of Table 179"));
            }
        }
        Ok(())
    }

    fn specific(&self, push: &mut Push<'_>) -> Result<()> {
        let name = &self.name;
        let is_2_0 = self.document.version() >= Version::PDF_2_0;
        for (subtype, intents) in INTENTS {
            if *self.subtype == *subtype && self.dict.contains_key("IT") && !self.has_name("IT", intents)? {
                push("12.5.6.2", format!("IT of {name} shall be one of {}", intents.join(", ")));
            }
        }
        if let Some(rich) = self.dict.get("RC") {
            let text = text_of(self.document.file(), rich)?;
            if let Err(e) = text.ok_or_else(|| err("shall be text")).and_then(|xml| RichText::parse(&xml)) {
                push("12.5.6.2", format!("RC of {name}: {}", e.message));
            }
        }
        if let Some(data) = self.get("ExData")? {
            let data = data.as_dictionary().cloned().unwrap_or_default();
            let subtypes = ["Markup3D", "3DM", "MarkupGeo"];
            if !data.has_type("ExData") || !data.get_name("Subtype").is_some_and(|s| subtypes.iter().any(|t| *s == **t))
            {
                push(
                    "12.5.6.2",
                    format!("ExData of {name} shall have the Type ExData and a valid Subtype (Table 173)"),
                );
            }
        }
        let appearance_string = |push: &mut Push<'_>, clause: &'static str| -> Result<()> {
            match self.get("DA")? {
                Some(Object::String(da)) => {
                    if let Err(e) = DefaultAppearance::parse(da.as_bytes()) {
                        push("12.7.4.3", format!("DA of {name}: {e}"));
                    }
                }
                _ => push(clause, format!("{name} shall have an appearance string DA")),
            }
            Ok(())
        };
        if self.is(&["FreeText"]) {
            appearance_string(push, "12.5.6.6")?;
            if let Some(line) = self.numbers("CL")?
                && !matches!(line.len(), 4 | 6)
            {
                push("12.5.6.6", format!("CL of {name} shall have four or six numbers (Table 177)"));
            }
        }
        if self.is(&["Stamp"])
            && self.dict.contains_key("Name")
            && self.dict.contains_key("IT")
            && !self.has_name("IT", &["Stamp"])?
        {
            push("12.5.6.12", format!("{name} with this IT shall not have Name (Table 184)"));
        }
        if self.is(&["Redact"]) && self.dict.contains_key("OverlayText") && !self.dict.contains_key("RO") {
            appearance_string(push, "12.5.6.23")?;
        }
        if self.is(&["Watermark"])
            && let Some(fixed) = self.get("FixedPrint")?
            && !fixed.as_dictionary().is_some_and(|d| d.has_type("FixedPrint"))
        {
            push("12.5.6.22", format!("FixedPrint of {name} shall have the type FixedPrint (Table 194)"));
        }
        if self.is(&["PrinterMark"]) {
            let bits = self.get("F")?.and_then(|o| o.as_integer()).unwrap_or(0);
            if bits != flags::PRINT | flags::READ_ONLY {
                push("14.11.3", format!("{name} shall have the flags Print and ReadOnly and no others"));
            }
        }
        if self.is(&["FileAttachment"]) && !self.dict.contains_key("FS") {
            push("12.5.6.15", format!("{name} shall have a file FS (Table 187)"));
        }
        if self.is(&["Projection"]) && !is_2_0 {
            push("12.5.6.24", format!("{name} requires PDF 2.0"));
        }
        Ok(())
    }
}
