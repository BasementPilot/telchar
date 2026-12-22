//! Annotations in XFDF files (ISO 19444-1, the element `annots`): attributes
//! and elements in place of the entries of ISO 32000-2 12.5.

use crate::content::format_number;
use crate::decode::decode_stream;
use crate::fdf::{Entries, Fdf, FdfAnnotation, MAX_PAGE, read_file};
use crate::geometry::{number, numbers};
use crate::rich_text::RichText;
use crate::structure::err;
use crate::xfdf::{Element, Output, from_hex, ignore, to_hex};
use crate::xfdf_object::{read_appearance, write_appearance};
use std::collections::{BTreeMap, BTreeSet};
use telchar_file::FdfFile;
use telchar_filters::flate_stream;
use telchar_syntax::{
    Dictionary, Error, IndirectBody, Name, Object, ObjectId, PdfString, Result, Stream, encode_text_string,
    read_text_string,
};

/// The elements for types of annotations. Links and sounds are missing:
/// FDF files shall not have links (Table 246), and PDF 2.0 deprecates sounds.
const TYPES: [(&str, &str); 17] = [
    ("text", "Text"),
    ("caret", "Caret"),
    ("freetext", "FreeText"),
    ("fileattachment", "FileAttachment"),
    ("highlight", "Highlight"),
    ("ink", "Ink"),
    ("line", "Line"),
    ("circle", "Circle"),
    ("square", "Square"),
    ("polygon", "Polygon"),
    ("polyline", "PolyLine"),
    ("squiggly", "Squiggly"),
    ("stamp", "Stamp"),
    ("strikeout", "StrikeOut"),
    ("underline", "Underline"),
    ("redact", "Redact"),
    ("projection", "Projection"),
];
/// The names of the annotation flags, from bit 1 (Table 167).
const FLAGS: [&str; 9] =
    ["invisible", "hidden", "print", "nozoom", "norotate", "noview", "readonly", "locked", "togglenoview"];
const STYLES: [(&str, &str); 5] =
    [("solid", "S"), ("dash", "D"), ("bevelled", "B"), ("inset", "I"), ("underline", "U")];
const JUSTIFICATIONS: [&str; 3] = ["left", "centered", "right"];
/// Attributes whose value is a text or date as it is in the PDF file.
const TEXTS: [(&str, &str); 7] = [
    ("name", "NM"),
    ("title", "T"),
    ("subject", "Subj"),
    ("date", "M"),
    ("creationdate", "CreationDate"),
    ("state", "State"),
    ("statemodel", "StateModel"),
];
/// Attributes whose value is one number.
const NUMBERS: [(&str, &str); 4] =
    [("opacity", "CA"), ("leaderLength", "LL"), ("leaderExtend", "LLE"), ("leaderOffset", "LLO")];
/// Attributes with several numbers.
const LISTS: [(&str, &str); 3] = [("coords", "QuadPoints"), ("fringe", "RD"), ("callout", "CL")];
/// Types that have a border.
pub(crate) const WITH_BORDER: [&str; 7] = ["FreeText", "Line", "Square", "Circle", "Polygon", "PolyLine", "Ink"];

fn join(numbers: &[f64]) -> String {
    numbers.iter().map(|&v| format_number(v)).collect::<Vec<_>>().join(",")
}

/// `x,y;x,y`
fn join_points(numbers: &[f64]) -> String {
    numbers.chunks(2).map(join).collect::<Vec<_>>().join(";")
}

/// The colour as `#RRGGBB`, and whether that is another colour space.
fn color_text(components: &[f64]) -> Option<(String, bool)> {
    let (rgb, changed) = match *components {
        [g] => ([g; 3], false),
        [r, g, b] => ([r, g, b], false),
        // 10.4.2.5
        [c, m, y, k] => ([c, m, y].map(|v| 1.0 - (v + k).min(1.0)), true),
        _ => return None,
    };
    let [r, g, b] = rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Some((format!("#{r:02X}{g:02X}{b:02X}"), changed))
}

fn boolean(object: &Object) -> Option<bool> {
    if let Object::Boolean(value) = object { Some(*value) } else { None }
}

pub(crate) fn write_annotations(fdf: &Fdf, out: &mut Output) -> Result<()> {
    let popups = || fdf.annotations.iter().filter(|p| p.subtype == "Popup");
    let (mut by_id, mut by_parent) = (BTreeMap::new(), BTreeMap::new());
    for popup in popups() {
        by_id.entry(popup.id).or_insert(popup);
        if let Some(parent) = popup.dict.get_reference("Parent") {
            by_parent.entry(parent).or_insert(popup);
        }
    }
    let popup_of = |a: &FdfAnnotation| {
        let named = a.dict.get_reference("Popup").and_then(|id| by_id.get(&id));
        named.or_else(|| by_parent.get(&a.id)).copied()
    };
    let mut written = BTreeSet::new();
    for annotation in fdf.annotations.iter().filter(|a| a.subtype != "Popup") {
        let name = annotation.name.as_ref().map_or_else(String::new, |name| format!(" {name}"));
        let what = format!("{}{name} on page {}", annotation.subtype, annotation.page + 1);
        let Some((element, _)) = TYPES.iter().find(|(_, subtype)| *subtype == annotation.subtype) else {
            out.left_out.push(what);
            continue;
        };
        // Without its line or file, the annotation could not be read.
        let missing = match annotation.subtype.as_str() {
            "Line" => {
                let line = Entries::new(&fdf.objects, annotation.dict.clone()).take_numbers("L");
                line.is_none_or(|line| line.len() != 4).then_some("line L (Table 178)")
            }
            "FileAttachment" => {
                let file = annotation.dict.get("FS").map(|o| read_file(&fdf.objects, o)).transpose()?.flatten();
                file.is_none_or(|(name, _)| name.trim().is_empty()).then_some("file FS (Table 187)")
            }
            _ => None,
        };
        if let Some(missing) = missing {
            out.left_out.push(format!("{what}, which has no valid {missing}"));
            continue;
        }
        let popup = popup_of(annotation).filter(|p| written.insert(p.id));
        write_annotation(&fdf.objects, annotation, popup, element, &what, out)?;
    }
    let alone = popups().filter(|p| !written.contains(&p.id));
    out.left_out.extend(alone.map(|p| format!("Popup on page {}", p.page + 1)));
    Ok(())
}

/// Attributes that all annotations have, also popup windows.
fn write_common(e: &mut Entries<'_>, page: usize, what: &str, out: &mut Output) -> Result<()> {
    out.attribute("page", &page.to_string(), what);
    let rect = e.take_numbers("Rect").filter(|r| r.len() == 4);
    let rect = rect.ok_or_else(|| err(format!("{what} has no rectangle Rect (Table 166)")))?;
    out.attribute("rect", &join(&rect), what);
    for (attribute, key) in [("color", "C"), ("interior-color", "IC")] {
        if let Some((color, changed)) = e.take_if(key, |v| color_text(&v)) {
            out.attribute(attribute, &color, what);
            if changed {
                out.left_out.push(format!("{what}: {key} in CMYK, which became RGB"));
            }
        } else {
            // No components mean no colour, as does a missing attribute.
            e.take_if(key, |v| v.is_empty().then_some(()));
        }
    }
    let flags = e.take("F", Object::as_integer).unwrap_or(0);
    let names: Vec<&str> = FLAGS.iter().enumerate().filter(|(i, _)| flags & (1 << i) != 0).map(|(_, n)| *n).collect();
    if !names.is_empty() {
        out.attribute("flags", &names.join(","), what);
    }
    if flags >> FLAGS.len() != 0 {
        out.left_out.push(format!("{what}: flags after bit 9 (F)"));
    }
    for (attribute, key) in TEXTS {
        if let Some(text) = e.take_text(key) {
            out.attribute(attribute, &text, what);
        }
    }
    Ok(())
}

fn write_annotation(
    file: &FdfFile,
    a: &FdfAnnotation,
    popup: Option<&FdfAnnotation>,
    element: &str,
    what: &str,
    out: &mut Output,
) -> Result<()> {
    let mut e = Entries::new(file, a.dict.clone());
    out.xml.push_str(&format!("<{element}"));
    write_common(&mut e, a.page, what, out)?;
    write_attributes(&mut e, &a.subtype, what, out);
    let data = if a.subtype == "FileAttachment" { write_file(&mut e, what, out)? } else { None };
    out.xml.push('>');

    let rich = take_rich_text(&mut e);
    if let Some(contents) = e.take_text("Contents") {
        out.element("contents", &contents, what);
    }
    if let Some(rich) = rich {
        out.rich("contents-richtext", &rich)?;
    }
    for (element, key) in [("defaultappearance", "DA"), ("defaultstyle", "DS")] {
        if let Some(text) = e.take_text(key) {
            out.element(element, &text, what);
        }
    }
    // Everything has to be in a form in which it can be read again. The rest
    // is reported.
    if let Some(vertices) = e.take_if("Vertices", |v| (v.len().is_multiple_of(2)).then_some(v)) {
        out.element("vertices", &join_points(&vertices), what);
    }
    if let Some(Object::Array(lines)) = e.get("InkList")
        && let Some(lines) = lines.iter().map(|line| e.numbers_of(line)).collect::<Option<Vec<_>>>()
        && lines.iter().all(|line| line.len().is_multiple_of(2))
    {
        out.xml.push_str("<inklist>");
        lines.iter().for_each(|line| out.element("gesture", &join_points(line), what));
        out.xml.push_str("</inklist>");
        e.dict.remove(b"InkList");
    }
    out.xml.push_str(&data.unwrap_or_default());
    if let Some(appearance) = e.dict.remove(b"AP")
        && a.subtype == "Stamp"
    {
        match write_appearance(file, &appearance) {
            Ok(xml) => out.xml.push_str(&format!("<appearance>{xml}</appearance>")),
            Err(error) => out.left_out.push(format!("{what}: AP ({})", error.message)),
        }
    }
    if let Some(popup) = popup {
        let what = format!("the window of {what}");
        let mut e = Entries::new(file, popup.dict.clone());
        out.xml.push_str("<popup");
        write_common(&mut e, popup.page, &what, out)?;
        let open = e.take("Open", boolean) == Some(true);
        out.attribute("open", if open { "yes" } else { "no" }, &what);
        out.xml.push_str("/>");
        // Windows do not show the others.
        report_rest(&e, &["Parent", "AP", "Contents", "Border", "BS"], &what, out);
    }
    out.xml.push_str(&format!("</{element}>"));
    // Notes are closed unless something else is said.
    e.take("Open", |o| (boolean(o) == Some(false)).then_some(()));
    report_rest(&e, &["Popup", "AS"], what, out);
    Ok(())
}

/// Says which entries were not written.
fn report_rest(e: &Entries<'_>, known: &[&str], what: &str, out: &mut Output) {
    for (key, _) in e.dict.iter() {
        let key = String::from_utf8_lossy(key.as_bytes());
        if !["Type", "Subtype", "Page"].contains(&key.as_ref()) && !known.contains(&key.as_ref()) {
            out.left_out.push(format!("{what}: {key}"));
        }
    }
}

fn write_attributes(e: &mut Entries<'_>, subtype: &str, what: &str, out: &mut Output) {
    for (attribute, key) in NUMBERS {
        let valid = |v: &f64| key != "CA" || (0.0..=1.0).contains(v);
        if let Some(number) = e.take(key, |o| o.as_number().filter(valid)) {
            out.attribute(attribute, &format_number(number), what);
        }
    }
    for (attribute, key) in LISTS {
        if let Some(numbers) = e.take_if(key, |v| is_valid_list(key, &v).then_some(v)) {
            out.attribute(attribute, &join(&numbers), what);
        }
    }
    if let Some(target) = e.take_text("IRT") {
        out.attribute("inreplyto", &target, what);
        let group = e.take_name("RT").is_some_and(|kind| kind == "Group");
        out.attribute("replyType", if group { "group" } else { "reply" }, what);
    }
    for (attribute, key) in [("intent", "IT"), ("icon", "Name"), ("caption-style", "CP")] {
        if let Some(name) = e.take_name(key) {
            out.attribute(attribute, &name, what);
        }
    }
    write_border(e, subtype, what, out);
    let justification = |o: &Object| JUSTIFICATIONS.get(usize::try_from(o.as_integer()?).ok()?);
    if let Some(justification) = e.take("Q", justification) {
        out.attribute("justification", justification, what);
    }
    if let Some(rotation) = e.take("Rotate", Object::as_integer) {
        out.attribute("rotation", &rotation.to_string(), what);
    }
    if let Some(symbol) = e.take_name("Sy") {
        out.attribute("symbol", if symbol == "P" { "paragraph" } else { "none" }, what);
    }
    if let Some(points) = e.take_if("L", |v| (v.len() == 4).then_some(v)) {
        out.attribute("start", &join(&points[..2]), what);
        out.attribute("end", &join(&points[2..]), what);
    }
    // One name for text boxes, two for lines.
    let pair = |o: &Object| {
        let [Object::Name(head), Object::Name(tail)] = o.as_array()? else { return None };
        Some([head.as_str()?.to_owned(), tail.as_str()?.to_owned()])
    };
    if let Some(head) = e.take_name("LE") {
        out.attribute("head", &head, what);
    } else if let Some([head, tail]) = e.take("LE", pair) {
        out.attribute("head", &head, what);
        out.attribute("tail", &tail, what);
    }
    if let Some(caption) = e.take("Cap", boolean) {
        out.attribute("caption", if caption { "yes" } else { "no" }, what);
    }
    if let Some(offset) = e.take_if("CO", |v| (v.len() == 2).then_some(v)) {
        out.attribute("caption-offset-h", &format_number(offset[0]), what);
        out.attribute("caption-offset-v", &format_number(offset[1]), what);
    }
}

/// `RC`, a string or stream.
pub(crate) fn take_rich_text(e: &mut Entries<'_>) -> Option<RichText> {
    let text = match e.get("RC")? {
        Object::String(s) => read_text_string(s.as_bytes()),
        Object::Reference(id) => read_text_string(&decode_stream(e.file.get(id)?.as_stream()?).ok()?),
        _ => return None,
    };
    let rich = RichText::parse(&text).ok()?;
    e.dict.remove(b"RC");
    Some(rich)
}

/// The border of an annotation.
pub(crate) struct Border {
    pub(crate) width: f64,
    /// The name of the style (Table 168).
    pub(crate) style: String,
    pub(crate) dashes: Option<Vec<f64>>,
    /// The radii of round corners.
    pub(crate) corners: Option<(f64, f64)>,
}

/// `BS`, or `Border`, which only counts without it (Table 166). Dashes that
/// cannot be drawn count as missing (8.4.3.6).
pub(crate) fn take_border(e: &mut Entries<'_>) -> Option<Border> {
    let can_draw = |d: &Vec<f64>| d.iter().all(|v| *v >= 0.0) && d.iter().any(|v| *v > 0.0);
    if let Some(Object::Dictionary(dict)) = e.get("BS") {
        let mut dict = Entries::new(e.file, dict);
        ["BS", "Border"].iter().for_each(|key| drop(e.dict.remove(key.as_bytes())));
        return Some(Border {
            width: dict.take("W", Object::as_number).unwrap_or(1.0).max(0.0),
            style: dict.take_name("S").unwrap_or_else(|| "S".to_owned()),
            dashes: dict.take_numbers("D").filter(can_draw),
            corners: None,
        });
    }
    let Object::Array(items) = e.get("Border")? else { return None };
    let number = |i: usize| items.get(i).and_then(|o| e.file.resolve(o).ok()?.as_number());
    let dashes = items.get(3).and_then(|d| e.numbers_of(d)).filter(can_draw);
    let radii = (number(0).unwrap_or(0.0), number(1).unwrap_or(0.0));
    let border = Border {
        width: number(2).unwrap_or(1.0).max(0.0),
        style: if dashes.is_some() { "D" } else { "S" }.to_owned(),
        dashes,
        corners: (radii.0 > 0.0 && radii.1 > 0.0).then_some(radii),
    };
    e.dict.remove(b"Border");
    Some(border)
}

/// `BE`: the intensity of a cloudy border (Table 169).
pub(crate) fn take_cloud(e: &mut Entries<'_>) -> Option<f64> {
    let Object::Dictionary(effect) = e.get("BE")? else { return None };
    e.dict.remove(b"BE");
    let mut effect = Entries::new(e.file, effect);
    let intensity = effect.take("I", Object::as_number).unwrap_or(0.0);
    (effect.take_name("S")? == "C").then_some(intensity)
}

fn write_border(e: &mut Entries<'_>, subtype: &str, what: &str, out: &mut Output) {
    let (border, cloud) = (take_border(e), take_cloud(e));
    if !WITH_BORDER.contains(&subtype) {
        if border.is_some_and(|b| b.width > 0.0) && subtype == "Redact" {
            out.left_out.push(format!("{what}: the border"));
        }
        return;
    }
    if let Some(border) = &border {
        out.attribute("width", &format_number(border.width), what);
        if border.corners.is_some() && border.width > 0.0 {
            out.left_out.push(format!("{what}: the round corners of the border"));
        }
    }
    if let Some(intensity) = cloud {
        out.attribute("style", "cloudy", what);
        out.attribute("intensity", &format_number(intensity), what);
        if border.is_some_and(|b| b.style != "S") {
            out.left_out.push(format!("{what}: the style of the cloudy border"));
        }
    } else if let Some(border) = border {
        let name = STYLES.iter().find(|(_, s)| *s == border.style).map_or("solid", |(name, _)| name);
        out.attribute("style", name, what);
        if border.style == "D" {
            out.attribute("dashes", &join(&border.dashes.unwrap_or_else(|| vec![3.0])), what);
        }
    }
}

/// The attributes of an attached file. Returns the element with its data.
fn write_file(e: &mut Entries<'_>, what: &str, out: &mut Output) -> Result<Option<String>> {
    let Some(object) = e.dict.get("FS").cloned() else { return Ok(None) };
    let Some((name, data)) = read_file(e.file, &object)? else { return Ok(None) };
    e.dict.remove(b"FS");
    out.attribute("file", &name, what);
    let Object::Dictionary(spec) = e.file.resolve(&object)? else { return Ok(None) };
    let mut spec = Entries::new(e.file, spec);
    if spec.take_text("Desc").is_some() {
        out.left_out.push(format!("{what}: the description of the file"));
    }
    let Some(data) = data else {
        if spec.dict.contains_key("EF") {
            out.left_out.push(format!("{what}: the contents of the file"));
        }
        return Ok(None);
    };
    out.attribute("size", &data.len().to_string(), what);
    if let Some(Object::Dictionary(embedded)) = spec.get("EF")
        && let Some(id) = embedded.get_reference("UF").or_else(|| embedded.get_reference("F"))
        && let Some(dict) = e.file.get(id).and_then(IndirectBody::dictionary)
    {
        let mut stream = Entries::new(e.file, dict.clone());
        if let Some(kind) = stream.take_name("Subtype") {
            out.attribute("mimetype", &kind, what);
        }
        if let Some(Object::Dictionary(params)) = stream.get("Params") {
            let mut params = Entries::new(e.file, params);
            for (attribute, key) in [("creation", "CreationDate"), ("modification", "ModDate")] {
                if let Some(date) = params.take_text(key) {
                    out.attribute(attribute, &date, what);
                }
            }
            if let Some(Object::String(sum)) = params.get("CheckSum") {
                out.attribute("checksum", &to_hex(sum.as_bytes()), what);
            }
        }
    }
    // Small files are not compressed.
    let stream = flate_stream(Dictionary::new(), &data);
    let filter = if stream.has_filter() { " filter=\"FlateDecode\"" } else { "" };
    let length = stream.data.len();
    Ok(Some(format!("<data MODE=\"raw\" encoding=\"hex\" length=\"{length}\"{filter}>{}</data>", to_hex(&stream.data))))
}

/// An element with the attributes and children that were not read yet.
struct Source<'e> {
    element: Element,
    ignored: &'e mut Vec<String>,
}

impl Source<'_> {
    fn text(&mut self, name: &str) -> Option<String> {
        self.element.attributes.remove(name)
    }

    /// The value without white space around it. Empty ones are like none.
    fn value(&mut self, name: &str) -> Option<String> {
        let value = self.text(name)?;
        Some(value.trim().to_owned()).filter(|v| !v.is_empty())
    }

    fn bad(&self, name: &str) -> Error {
        err(format!("the {name} of a {} in an XFDF file is invalid (ISO 19444-1)", self.element.name))
    }

    /// Numbers with commas, semicolons or spaces between them.
    fn numbers_in(&self, name: &str, text: &str) -> Result<Vec<f64>> {
        let parts = text.split(|c: char| matches!(c, ',' | ';') || c.is_whitespace()).filter(|part| !part.is_empty());
        let numbers = parts.map(|part| part.parse::<f64>().ok().filter(|v| v.is_finite()));
        numbers.collect::<Option<Vec<f64>>>().ok_or_else(|| self.bad(name))
    }

    /// Pairs of numbers.
    fn points_in(&self, name: &str, text: &str) -> Result<Object> {
        let values = self.numbers_in(name, text)?;
        if values.len() % 2 == 0 { Ok(numbers(&values)) } else { Err(self.bad(name)) }
    }

    fn numbers(&mut self, name: &str) -> Result<Option<Vec<f64>>> {
        self.value(name).map(|text| self.numbers_in(name, &text)).transpose()
    }

    fn number(&mut self, name: &str) -> Result<Option<f64>> {
        match self.numbers(name)?.as_deref() {
            None => Ok(None),
            Some(&[number]) => Ok(Some(number)),
            Some(_) => Err(self.bad(name)),
        }
    }

    fn color(&mut self, name: &str) -> Result<Option<Object>> {
        let Some(text) = self.value(name) else { return Ok(None) };
        let digits =
            text.strip_prefix('#').filter(|d| d.len() == 6 && !d.contains(char::is_whitespace)).and_then(from_hex);
        let components = digits.ok_or_else(|| self.bad(name))?;
        Ok(Some(numbers(&components.iter().map(|&c| f64::from(c) / 255.0).collect::<Vec<_>>())))
    }

    fn flag(&mut self, name: &str) -> Option<bool> {
        self.value(name).map(|v| matches!(v.to_ascii_lowercase().as_str(), "yes" | "true" | "1"))
    }

    /// Mentions the attributes and elements that nothing used.
    fn finish(self) {
        let Element { name, attributes, children, .. } = self.element;
        attributes.into_keys().for_each(|key| ignore(self.ignored, format!("{name}/{key}")));
        children.into_iter().for_each(|child| ignore(self.ignored, format!("{name}/{}", child.name)));
    }
}

fn name_object(text: String) -> Result<Object> {
    Ok(Object::Name(Name::new(text.into_bytes())?))
}

pub(crate) fn read_annotations(annots: Element, fdf: &mut Fdf) -> Result<()> {
    for element in annots.children {
        let Some((_, subtype)) = TYPES.iter().find(|(name, _)| *name == element.name) else {
            ignore(&mut fdf.ignored, format!("annots/{}", element.name));
            continue;
        };
        read_annotation(element, subtype, fdf)?;
    }
    Ok(())
}

/// Attributes that all annotations have, also popup windows.
fn read_common(s: &mut Source<'_>, subtype: &'static str, parent: Option<usize>) -> Result<(usize, Dictionary)> {
    let page = match s.value("page") {
        Some(page) => page.parse().ok().filter(|page| *page < MAX_PAGE),
        None => parent,
    };
    let page = page.ok_or_else(|| s.bad("page"))?;
    let rect = s.numbers("rect")?.filter(|r| r.len() == 4).ok_or_else(|| s.bad("rect"))?;
    let mut dict = Dictionary::new()
        .with("Type", Object::name("Annot"))
        .with("Subtype", Object::name(subtype))
        .with("Page", Object::Integer(page as i64))
        .with("Rect", numbers(&rect));
    for (attribute, key) in [("color", "C"), ("interior-color", "IC")] {
        if let Some(color) = s.color(attribute)? {
            dict.set(key, color);
        }
    }
    let mut flags = 0;
    for name in s.value("flags").unwrap_or_default().split([',', ' ']).filter(|name| !name.is_empty()) {
        match FLAGS.iter().position(|flag| name.eq_ignore_ascii_case(flag)) {
            Some(bit) => flags |= 1 << bit,
            None => ignore(s.ignored, format!("the flag {name}")),
        }
    }
    if flags != 0 {
        dict.set("F", Object::Integer(flags));
    }
    for (attribute, key) in TEXTS {
        if let Some(text) = s.text(attribute).filter(|text| !text.is_empty()) {
            dict.set(key, encode_text_string(&text));
        }
    }
    Ok((page, dict))
}

fn read_annotation(element: Element, subtype: &'static str, fdf: &mut Fdf) -> Result<()> {
    let mut s = Source { element, ignored: &mut fdf.ignored };
    let (page, mut dict) = read_common(&mut s, subtype, None)?;
    let reply_to = s.text("inreplyto").filter(|name| !name.is_empty());
    let kind = s.value("replyType");
    if let Some(target) = &reply_to {
        dict.set("IRT", encode_text_string(target));
        if let Some(kind) = kind {
            dict.set("RT", Object::name(if kind.eq_ignore_ascii_case("group") { "Group" } else { "R" }));
        }
    }
    read_attributes(&mut s, subtype, &mut dict)?;
    if !WITH_BORDER.contains(&subtype) {
        // Without any entry, there would be a border of width 1 (Table 166).
        dict.set("Border", numbers(&[0.0; 3]));
    }

    let contents = s.element.take("contents").map(|c| c.text);
    let rich = s.element.take("contents-richtext").map(|c| c.rich_text()).transpose()?.flatten();
    if let Some(contents) = contents.or_else(|| rich.as_ref().map(RichText::plain_text)) {
        // Carriage returns separate paragraphs (12.5.6.2).
        dict.set("Contents", encode_text_string(&contents.replace("\r\n", "\r").replace('\n', "\r")));
    }
    if let Some(rich) = &rich {
        dict.set("RC", encode_text_string(&rich.to_xml()?));
    }
    for (element, key) in [("defaultappearance", "DA"), ("defaultstyle", "DS")] {
        if let Some(element) = s.element.take(element) {
            dict.set(key, encode_text_string(element.text.trim()));
        }
    }
    if let Some(vertices) = s.element.take("vertices") {
        dict.set("Vertices", s.points_in("vertices", &vertices.text)?);
    }
    if let Some(list) = s.element.take("inklist") {
        let lines = list.children.iter().filter(|g| g.name == "gesture");
        let lines = lines.map(|line| s.points_in("gesture", &line.text)).collect::<Result<_>>()?;
        dict.set("InkList", Object::Array(lines));
    }
    if subtype == "FileAttachment" {
        dict.set("FS", read_attachment(&mut s, &mut fdf.objects)?);
    }
    if let Some(appearance) = s.element.take("appearance") {
        match read_appearance(&mut fdf.objects, &appearance.text) {
            Ok(appearance) => dict.set("AP", appearance),
            Err(error) => ignore(s.ignored, format!("{}/appearance ({})", s.element.name, error.message)),
        }
    }
    let popup = s.element.take("popup");
    s.finish();

    let id = fdf.objects.reserve()?;
    let mut window = None;
    if let Some(element) = popup {
        let mut s = Source { element, ignored: &mut fdf.ignored };
        // Without a place, the window is where viewers want it.
        if s.element.attributes.contains_key("rect") {
            let (page, mut entries) = read_common(&mut s, "Popup", Some(page))?;
            entries.set("Parent", id);
            entries.set("Open", s.flag("open").unwrap_or(false));
            let popup = fdf.objects.reserve()?;
            dict.set("Popup", popup);
            window = Some((popup, page, entries));
        }
        s.finish();
    }
    add(fdf, id, page, subtype, dict, reply_to);
    if let Some((id, page, dict)) = window {
        add(fdf, id, page, "Popup", dict, None);
    }
    Ok(())
}

fn add(fdf: &mut Fdf, id: ObjectId, page: usize, subtype: &str, dict: Dictionary, reply_to: Option<String>) {
    fdf.objects.set(id, dict.clone());
    let mut e = Entries::new(&fdf.objects, dict.clone());
    let (name, author, contents) = (e.take_text("NM"), e.take_text("T"), e.take_text("Contents"));
    let subtype = subtype.to_owned();
    fdf.annotations.push(FdfAnnotation { page, subtype, name, author, contents, reply_to, dict, id });
}

/// Whether an entry with numbers has the right number of them.
fn is_valid_list(key: &str, list: &[f64]) -> bool {
    match key {
        "QuadPoints" => list.len().is_multiple_of(8),
        "RD" => list.len() == 4,
        _ => list.len() == 4 || list.len() == 6,
    }
}

fn read_attributes(s: &mut Source<'_>, subtype: &str, dict: &mut Dictionary) -> Result<()> {
    // Names that some programs use instead.
    for (other, name) in [("leaderExtended", "leaderExtend"), ("leader-offset", "leaderOffset"), ("IT", "intent")] {
        if let Some(value) = s.element.attributes.remove(other) {
            s.element.attributes.entry(name.to_owned()).or_insert(value);
        }
    }
    for (attribute, key) in NUMBERS {
        if let Some(value) = s.number(attribute)? {
            if key == "CA" && !(0.0..=1.0).contains(&value) {
                return Err(s.bad(attribute));
            }
            dict.set(key, number(value));
        }
    }
    for (attribute, key) in LISTS {
        let Some(list) = s.numbers(attribute)? else { continue };
        if !is_valid_list(key, &list) {
            return Err(s.bad(attribute));
        }
        dict.set(key, numbers(&list));
    }
    for (attribute, key) in [("intent", "IT"), ("icon", "Name"), ("caption-style", "CP")] {
        if let Some(value) = s.value(attribute) {
            dict.set(key, name_object(value)?);
        }
    }
    read_border(s, dict)?;
    if let Some(justification) = s.value("justification") {
        let at = JUSTIFICATIONS.iter().position(|j| justification.eq_ignore_ascii_case(j));
        dict.set("Q", at.ok_or_else(|| s.bad("justification"))? as i64);
    }
    if let Some(rotation) = s.number("rotation")? {
        dict.set("Rotate", rotation as i64);
    }
    if let Some(symbol) = s.value("symbol") {
        let is_paragraph = ["paragraph", "P"].iter().any(|name| symbol.eq_ignore_ascii_case(name));
        dict.set("Sy", Object::name(if is_paragraph { "P" } else { "None" }));
    }
    if subtype == "Line" {
        let mut line = Vec::new();
        for end in ["start", "end"] {
            line.extend(s.numbers(end)?.filter(|p| p.len() == 2).ok_or_else(|| s.bad(end))?);
        }
        dict.set("L", numbers(&line));
    }
    if subtype == "FreeText" {
        if let Some(head) = s.value("head") {
            dict.set("LE", name_object(head)?);
        }
    } else if ["Line", "PolyLine"].contains(&subtype) {
        let ends = [s.value("head"), s.value("tail")];
        if ends.iter().any(Option::is_some) {
            let ends = ends.into_iter().map(|end| name_object(end.unwrap_or_else(|| "None".to_owned())));
            dict.set("LE", Object::Array(ends.collect::<Result<_>>()?));
        }
    }
    if let Some(caption) = s.flag("caption") {
        dict.set("Cap", caption);
    }
    let offset = (s.number("caption-offset-h")?, s.number("caption-offset-v")?);
    if offset != (None, None) {
        dict.set("CO", numbers(&[offset.0.unwrap_or(0.0), offset.1.unwrap_or(0.0)]));
    }
    Ok(())
}

fn read_border(s: &mut Source<'_>, dict: &mut Dictionary) -> Result<()> {
    let (width, style, dashes) = (s.number("width")?, s.value("style"), s.numbers("dashes")?);
    let intensity = s.number("intensity")?;
    if width.is_some_and(|w| w < 0.0) {
        return Err(s.bad("width"));
    }
    if dashes.iter().flatten().any(|d| *d < 0.0) {
        return Err(s.bad("dashes"));
    }
    let style = style.map(|style| style.to_ascii_lowercase());
    if style.as_deref() == Some("cloudy") {
        let effect = Dictionary::new().with("S", Object::name("C"));
        dict.set("BE", effect.with("I", number(intensity.unwrap_or(0.0))));
    }
    if width.is_none() && style.is_none() {
        return Ok(());
    }
    let name = match style.as_deref() {
        None | Some("cloudy") => "S",
        Some(style) => {
            // Programs spell them in several ways: bevelled, beveled.
            let found = STYLES.iter().find(|(name, _)| style.get(..3) == name.get(..3));
            found.ok_or_else(|| s.bad("style"))?.1
        }
    };
    let mut border = Dictionary::new().with("W", number(width.unwrap_or(1.0))).with("S", Object::name(name));
    if name == "D"
        && let Some(dashes) = dashes
    {
        border.set("D", numbers(&dashes));
    }
    dict.set("BS", border);
    Ok(())
}

/// The file specification of an attached file (7.11.3).
fn read_attachment(s: &mut Source<'_>, file: &mut FdfFile) -> Result<Object> {
    let name = s.value("file").ok_or_else(|| s.bad("file"))?;
    let mut spec = Dictionary::new()
        .with("Type", Object::name("Filespec"))
        .with("F", PdfString::literal(name.as_bytes().to_vec()))
        .with("UF", encode_text_string(&name));
    let kind = s.value("mimetype");
    let dates = [("CreationDate", s.text("creation")), ("ModDate", s.text("modification"))];
    // The size and checksum will be those of the data, whatever the file says.
    let _ = (s.text("size"), s.text("checksum"));
    let Some(data) = s.element.take("data") else { return Ok(spec.into()) };
    let attribute = |name: &str| data.attributes.get(name).map(|v| v.trim().to_ascii_lowercase());
    let bytes = match attribute("encoding").as_deref() {
        Some("hex") => from_hex(&data.text).ok_or_else(|| s.bad("data"))?,
        None | Some("ascii") => data.text.clone().into_bytes(),
        Some(_) => return Err(s.bad("encoding")),
    };
    let filter = data.attributes.get("filter").map(|f| f.trim()).filter(|f| !f.is_empty());
    let bytes = match (attribute("MODE").as_deref(), filter) {
        (None | Some("raw"), Some(filters)) => {
            let names = filters.split([',', ' ']).filter(|name| !name.is_empty());
            let names =
                names.map(|name| name_object(name.trim_start_matches('/').to_owned())).collect::<Result<_>>()?;
            decode_stream(&Stream::new(Dictionary::new().with("Filter", Object::Array(names)), bytes))?
        }
        (None | Some("raw" | "filtered"), _) => bytes,
        _ => return Err(s.bad("MODE")),
    };
    let sum = PdfString::hex(telchar_file::md5::md5(&bytes).to_vec());
    let mut params = Dictionary::new().with("Size", bytes.len()).with("CheckSum", sum);
    for (key, date) in dates {
        if let Some(date) = date.filter(|d| !d.is_empty()) {
            params.set(key, encode_text_string(&date));
        }
    }
    let mut dict = Dictionary::new().with("Type", Object::name("EmbeddedFile")).with("Params", params);
    if let Some(kind) = kind {
        dict.set("Subtype", name_object(kind)?);
    }
    let id = file.add(flate_stream(dict, &bytes))?;
    spec.set("EF", Dictionary::new().with("F", id).with("UF", id));
    Ok(spec.into())
}
