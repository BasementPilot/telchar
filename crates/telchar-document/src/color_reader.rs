//! Colour spaces in existing files (ISO 32000-2 8.6): reading them, and
//! diagnostics for all that a file contains.

use crate::color::{ColorSpace, DeviceN, DeviceNAttributes, MixingHints};
use crate::function::Tables;
use crate::icc::IccProfile;
use crate::reader::Document;
use crate::tags::Push;
use std::collections::BTreeMap;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, Result};

/// Upper bounds against malicious files.
const MAX_DEPTH: usize = 12;
const MAX_NESTING: usize = 64;

fn bad(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidDocument, m)
}

/// What has been read, so that shared objects are read once and cycles end.
#[derive(Default)]
struct Reading {
    /// `None` while the space is being read.
    spaces: BTreeMap<ObjectId, Option<Result<ColorSpace>>>,
    profiles: BTreeMap<ObjectId, Option<Result<IccProfile>>>,
    tables: Tables,
    /// Violations that do not prevent reading.
    notes: Vec<(&'static str, String)>,
}

impl Document<'_> {
    /// Reads a colour space: a name, an array, or a reference to one (8.6.3).
    /// The space is checked like one to be written. ICC profiles of versions
    /// this library does not know are errors of the kind
    /// [`ErrorKind::Unsupported`].
    ///
    /// Names of resources are not looked up: pass the entry of the
    /// `ColorSpace` resources instead.
    pub fn color_space(&self, object: &Object) -> Result<ColorSpace> {
        self.read_space(object, MAX_DEPTH, &mut Reading::default())
    }

    /// Reads the stream of an ICC profile with `Alternate` and `Metadata`
    /// (Table 65).
    pub fn icc_profile(&self, stream: ObjectId) -> Result<IccProfile> {
        self.read_profile(stream, MAX_DEPTH, &mut Reading::default())
    }

    fn read_space(&self, object: &Object, depth: usize, reading: &mut Reading) -> Result<ColorSpace> {
        let Some(id) = object.as_reference() else { return self.read_direct_space(object, depth, reading) };
        match reading.spaces.get(&id) {
            Some(Some(known)) => return known.clone(),
            Some(None) => return Err(bad("a colour space refers to itself (8.6)")),
            None => {}
        }
        reading.spaces.insert(id, None);
        let result = self.file().resolve(object).and_then(|o| self.read_direct_space(&o, depth, reading));
        reading.spaces.insert(id, Some(result.clone()));
        result
    }

    fn read_direct_space(&self, object: &Object, depth: usize, reading: &mut Reading) -> Result<ColorSpace> {
        let depth = depth.checked_sub(1).ok_or_else(|| bad("a colour space is nested too deeply (8.6)"))?;
        let (family, items): (_, &[Object]) = match object {
            Object::Name(family) => (family.clone(), &[]),
            Object::Array(items) => match items.first().map(|o| self.file().resolve(o)).transpose()? {
                Some(Object::Name(family)) => (family, &items[1..]),
                _ => return Err(bad("the first element of a colour space shall be the name of its family (8.6.3)")),
            },
            _ => return Err(bad("a colour space shall be a name or an array (8.6.3)")),
        };
        let item = |i: usize| items.get(i).unwrap_or(&Object::Null);
        let get = |i: usize| self.file().resolve(item(i));
        let space = match family.as_bytes() {
            b"DeviceGray" => ColorSpace::DeviceGray,
            b"DeviceRGB" => ColorSpace::DeviceRgb,
            b"DeviceCMYK" => ColorSpace::DeviceCmyk,
            b"CalGray" | b"CalRGB" | b"Lab" => self.read_cie_space(&family, &get(0)?)?,
            b"ICCBased" => {
                let id = item(0).as_reference().ok_or_else(|| bad("ICCBased needs a profile stream (8.6.5.5)"))?;
                ColorSpace::IccBased(self.read_profile(id, depth, reading)?)
            }
            b"Indexed" => {
                let base = self.read_space(item(0), depth, reading)?;
                let hival = get(1)?.as_integer().and_then(|v| usize::try_from(v).ok()).filter(|v| *v <= 255);
                let hival = hival.ok_or_else(|| bad("hival of an Indexed space shall be 0 to 255 (8.6.6.3)"))?;
                let wrong = || bad("the table of an Indexed space shall be a stream or a string (8.6.6.3)");
                let mut lookup = match item(2) {
                    Object::Reference(id) => match self.file().get(*id)? {
                        Some(IndirectBody::Stream(table)) => self.stream_data(&table)?,
                        Some(IndirectBody::Object(Object::String(table))) => table.as_bytes().to_vec(),
                        _ => return Err(wrong()),
                    },
                    Object::String(table) => table.as_bytes().to_vec(),
                    _ => return Err(wrong()),
                };
                let needed = base.components() * (hival + 1);
                if lookup.len() != needed {
                    let message = format!("the table of an Indexed space has {} bytes, not {needed}", lookup.len());
                    if lookup.len() < needed {
                        return Err(bad(format!("{message} (8.6.6.3)")));
                    }
                    // Many files have a line end after the table.
                    reading.notes.push(("8.6.6.3", message));
                    lookup.truncate(needed);
                }
                ColorSpace::Indexed { base: Box::new(base), lookup }
            }
            b"Separation" => {
                let Object::Name(name) = get(0)? else {
                    return Err(bad("a Separation space needs a colourant name (8.6.6.4)"));
                };
                let alternate = Box::new(self.read_space(item(1), depth, reading)?);
                ColorSpace::Separation { name, alternate, tint: self.shared_function(item(2), &mut reading.tables)? }
            }
            b"DeviceN" => {
                let names = self.read_names(item(0)).ok_or_else(|| bad("DeviceN needs colourant names (8.6.6.5)"))?;
                let alternate = self.read_space(item(1), depth, reading)?;
                let tint = self.shared_function(item(2), &mut reading.tables)?;
                let attributes = match get(3)? {
                    Object::Null => None,
                    Object::Dictionary(d) => Some(self.read_inks(&d, depth, reading)?),
                    _ => return Err(bad("the attributes of DeviceN shall be a dictionary (8.6.6.5)")),
                };
                ColorSpace::DeviceN(Box::new(DeviceN { names, alternate, tint, attributes }))
            }
            b"Pattern" => ColorSpace::Pattern(match get(0)? {
                Object::Null => None,
                _ => Some(Box::new(self.read_space(item(0), depth, reading)?)),
            }),
            _ => return Err(bad(format!("{family:?} is not a colour space family (Table 61)"))),
        };
        space.validate()?;
        Ok(space)
    }

    fn read_cie_space(&self, family: &Name, parameters: &Object) -> Result<ColorSpace> {
        let Object::Dictionary(d) = parameters else {
            return Err(bad(format!("{family:?} needs a dictionary (8.6.5)")));
        };
        let white = self.fixed::<3>(d, "WhitePoint")?;
        let white_point = white.ok_or_else(|| bad("a CIE-based space needs a WhitePoint (Table 62)"))?;
        let black_point = self.fixed::<3>(d, "BlackPoint")?.unwrap_or_default();
        Ok(match family.as_bytes() {
            b"CalGray" => {
                let gamma = match d.get("Gamma").map(|o| self.file().resolve(o)).transpose()? {
                    None | Some(Object::Null) => 1.0,
                    Some(o) => o.as_number().ok_or_else(|| bad("Gamma shall be a number (Table 62)"))?,
                };
                ColorSpace::CalGray { white_point, black_point, gamma }
            }
            b"CalRGB" => ColorSpace::CalRgb {
                white_point,
                black_point,
                gamma: self.fixed(d, "Gamma")?.unwrap_or([1.0; 3]),
                matrix: self.fixed(d, "Matrix")?.unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
            },
            _ => {
                let [a0, a1, b0, b1] = self.fixed(d, "Range")?.unwrap_or([-100.0, 100.0, -100.0, 100.0]);
                ColorSpace::Lab { white_point, black_point, range: [[a0, a1], [b0, b1]] }
            }
        })
    }

    /// An array of `N` numbers, or `None` if there is no such entry.
    fn fixed<const N: usize>(&self, d: &Dictionary, key: &str) -> Result<Option<[f64; N]>> {
        let wrong = || bad(format!("{key} shall be an array of {N} numbers (8.6.5)"));
        let items = match d.get(key).map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => return Ok(None),
            Some(Object::Array(items)) => items,
            Some(_) => return Err(wrong()),
        };
        let values = items.iter().map(|o| self.file().resolve(o)?.as_number().ok_or_else(wrong));
        values.collect::<Result<Vec<f64>>>()?.try_into().map(Some).map_err(|_| wrong())
    }

    /// An array of names.
    pub(crate) fn read_names(&self, object: &Object) -> Option<Vec<Name>> {
        let Object::Array(items) = self.file().resolve(object).ok()? else { return None };
        items.iter().map(|o| self.file().resolve(o).ok()?.as_name().cloned()).collect()
    }

    /// `Colorants` of DeviceN attributes and printer's marks: Separation
    /// spaces under the names of their colourants.
    fn read_colorants(&self, d: &Dictionary, depth: usize, reading: &mut Reading) -> Result<Vec<ColorSpace>> {
        let mut out = Vec::new();
        for (key, value) in self.resolved_dictionary(d, "Colorants")?.unwrap_or_default().iter() {
            let space = self.read_space(value, depth, reading)?;
            match &space {
                ColorSpace::Separation { name, .. } if name == key => out.push(space),
                ColorSpace::Separation { .. } => {
                    return Err(bad(format!(
                        "the key {key:?} in Colorants shall be the name of the colourant (Tables 70, 399)"
                    )));
                }
                _ => return Err(bad("Colorants shall be described by Separation spaces (Tables 70, 399)")),
            }
        }
        Ok(out)
    }

    pub(crate) fn colorants(&self, d: &Dictionary) -> Result<Vec<ColorSpace>> {
        self.read_colorants(d, MAX_DEPTH, &mut Reading::default())
    }

    fn read_inks(&self, d: &Dictionary, depth: usize, reading: &mut Reading) -> Result<DeviceNAttributes> {
        let nchannel = match d.get("Subtype").map(|o| self.file().resolve(o)).transpose()? {
            None | Some(Object::Null) => false,
            Some(Object::Name(n)) if n == *"NChannel" => true,
            Some(Object::Name(n)) if n == *"DeviceN" => false,
            Some(_) => return Err(bad("Subtype shall be DeviceN or NChannel (Table 70)")),
        };
        let process = match self.resolved_dictionary(d, "Process")? {
            None => None,
            Some(p) => {
                let space = self.read_space(p.get("ColorSpace").unwrap_or(&Object::Null), depth, reading)?;
                let names = p.get("Components").and_then(|o| self.read_names(o));
                Some((space, names.ok_or_else(|| bad("Components shall be an array of names (Table 71)"))?))
            }
        };
        let hints = self.resolved_dictionary(d, "MixingHints")?;
        Ok(DeviceNAttributes {
            nchannel,
            colorants: self.read_colorants(d, depth, reading)?,
            process,
            mixing_hints: hints.map(|h| self.read_mixing_hints(&h)).transpose()?,
        })
    }

    /// Reads ink characteristics (Table 72).
    pub(crate) fn read_mixing_hints(&self, d: &Dictionary) -> Result<MixingHints> {
        let mut hints = MixingHints::default();
        for (name, value) in self.resolved_dictionary(d, "Solidities")?.unwrap_or_default().iter() {
            let value = self.file().resolve(value)?.as_number();
            hints.solidities.push((name.clone(), value.ok_or_else(|| bad("solidities shall be numbers (Table 72)"))?));
        }
        if let Some(order) = d.get("PrintingOrder") {
            let names = self.read_names(order);
            hints.printing_order = names.ok_or_else(|| bad("PrintingOrder shall be an array of names (Table 72)"))?;
        }
        for (name, value) in self.resolved_dictionary(d, "DotGain")?.unwrap_or_default().iter() {
            hints.dot_gain.push((name.clone(), self.function(value)?));
        }
        Ok(hints)
    }

    fn read_profile(&self, id: ObjectId, depth: usize, reading: &mut Reading) -> Result<IccProfile> {
        match reading.profiles.get(&id) {
            Some(Some(known)) => return known.clone(),
            Some(None) => return Err(bad("the alternate space of a profile is based on the same profile (Table 65)")),
            None => {}
        }
        reading.profiles.insert(id, None);
        let result = self.read_new_profile(id, depth, reading);
        reading.profiles.insert(id, Some(result.clone()));
        result
    }

    fn read_new_profile(&self, id: ObjectId, depth: usize, reading: &mut Reading) -> Result<IccProfile> {
        let Some(IndirectBody::Stream(stream)) = self.file().get(id)? else {
            return Err(bad("ICCBased needs a profile stream (8.6.5.5)"));
        };
        let mut profile = IccProfile::parse(self.stream_data(&stream)?)?;
        let count = profile.components();
        let n = stream.dict.get("N").map(|o| self.file().resolve(o)).transpose()?.and_then(|o| o.as_integer());
        if n.and_then(|n| usize::try_from(n).ok()) != Some(count) {
            return Err(bad(format!("N shall be {count}, as in the profile (Table 65)")));
        }
        if let Some(range) = stream.dict.get("Range") {
            let items = self.file().resolve(range)?;
            let number = |o: &Object| self.file().resolve(o).ok().and_then(|o| o.as_number());
            let numbers: Option<Vec<f64>> = items.as_array().and_then(|items| items.iter().map(number).collect());
            let is_range = |v: &Vec<f64>| v.len() == 2 * count && v.as_chunks::<2>().0.iter().all(|[a, b]| a <= b);
            if !numbers.as_ref().is_some_and(is_range) {
                return Err(bad("Range of a profile shall have two numbers for each component (Table 65)"));
            }
        }
        if let Some(alternate) = stream.dict.get("Alternate")
            && self.file().resolve(alternate)? != Object::Null
        {
            profile = profile.with_alternate(self.read_space(alternate, depth, reading)?)?;
        }
        if let Some(metadata) = stream.dict.get_reference("Metadata") {
            let Some(IndirectBody::Stream(xmp)) = self.file().get(metadata)? else {
                return Err(bad("Metadata of a profile shall be a stream (Table 65)"));
            };
            profile = profile.with_metadata(&String::from_utf8_lossy(&self.stream_data(&xmp)?))?;
        }
        Ok(profile)
    }

    /// Checks all colour spaces: in resources, images, shadings, groups and
    /// descriptions of colourants.
    pub(crate) fn check_color_spaces(&self, push: &mut Push<'_>) {
        let mut reading = Reading::default();
        for id in self.file().object_ids() {
            let Ok(Some(body)) = self.file().get(id) else { continue };
            let mut found = Vec::new();
            match &body {
                IndirectBody::Stream(s) => s.dict.iter().for_each(|(k, v)| collect(k, v, MAX_NESTING, &mut found)),
                IndirectBody::Object(o) => collect_in(o, MAX_NESTING, &mut found),
            }
            for space in found {
                let Some(shared) = space.as_reference() else {
                    self.check_space(&format!("in object {id}"), space, &mut reading, push);
                    continue;
                };
                // Every shared space is reported once.
                if reading.spaces.contains_key(&shared) {
                    continue;
                }
                // `ColorSpace` can also refer to a dictionary of resources.
                if let Ok(Object::Dictionary(entries)) = self.file().resolve(space) {
                    reading.spaces.insert(shared, Some(Err(bad("a colour space shall not be a dictionary (8.6.3)"))));
                    for (_, entry) in entries.iter() {
                        self.check_space(&format!("in object {shared}"), entry, &mut reading, push);
                    }
                    continue;
                }
                self.check_space(&shared.to_string(), space, &mut reading, push);
            }
        }
    }

    fn check_space(&self, place: &str, space: &Object, reading: &mut Reading, push: &mut Push<'_>) {
        if space.as_reference().is_some_and(|id| reading.spaces.contains_key(&id)) {
            return;
        }
        // Names can be those of resources.
        if !matches!(self.file().resolve(space), Ok(Object::Array(_))) {
            return;
        }
        if let Err(e) = self.read_space(space, MAX_DEPTH, reading)
            && !matches!(e.kind, ErrorKind::Unsupported(_))
        {
            push("8.6", format!("colour space {place}: {}", e.message));
        }
        for (clause, note) in reading.notes.drain(..) {
            push(clause, format!("colour space {place}: {note}"));
        }
    }
}

/// Finds the values that are colour spaces in an object.
fn collect_in<'o>(object: &'o Object, depth: usize, found: &mut Vec<&'o Object>) {
    let Some(depth) = depth.checked_sub(1) else { return };
    match object {
        Object::Array(items) => items.iter().for_each(|o| collect_in(o, depth, found)),
        Object::Dictionary(d) => d.iter().for_each(|(k, v)| collect(k, v, depth, found)),
        _ => {}
    }
}

fn collect<'o>(key: &Name, value: &'o Object, depth: usize, found: &mut Vec<&'o Object>) {
    match (key.as_bytes(), value) {
        // A category of resources.
        (b"ColorSpace", Object::Dictionary(entries)) => found.extend(entries.iter().map(|(_, v)| v)),
        // An image, a shading or a process dictionary.
        (b"ColorSpace", _) => found.push(value),
        // A transparency group. Other dictionaries use CS for names.
        (b"CS", Object::Array(_) | Object::Reference(_)) => found.push(value),
        _ => collect_in(value, depth, found),
    }
}
