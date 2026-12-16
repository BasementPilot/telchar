//! What the content of the pages of a PDF/X-4 file uses: colours, fonts and
//! graphics states. Every form XObject, pattern, glyph description and soft
//! mask is examined with the colours that it gets from its surroundings.

use crate::color::ColorSpace;
use crate::content::{Operation, parse_content};
use crate::field_font::FontReader;
use crate::function::Function;
use crate::icc::IccColorSpace;
use crate::reader::{Document, PageInfo};
use crate::tags::Push;
use crate::wtpdf_fonts::is_embedded;
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

const COLOR: &str = "PDF/X-4 colour";
const FONTS: &str = "PDF/X-4 fonts";
const STATES: &str = "PDF/X-4 graphics states";
const CONTENT: &str = "PDF/X-4 content";
const FORBIDDEN: &str = "PDF/X-4 forbidden features";

/// A set of device colour spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Devices(u8);

const NONE: Devices = Devices(0);
const GRAY: Devices = Devices(1);
const RGB: Devices = Devices(2);
const CMYK: Devices = Devices(4);

impl Devices {
    fn without(self, other: Devices) -> Devices {
        Devices(self.0 & !other.0)
    }

    fn names(self) -> impl Iterator<Item = &'static str> {
        let all = [(GRAY, "DeviceGray"), (RGB, "DeviceRGB"), (CMYK, "DeviceCMYK")];
        all.into_iter().filter(move |(d, _)| self.0 & d.0 != 0).map(|(_, name)| name)
    }
}

/// The colour for filling or for stroking.
#[derive(Debug, Clone, PartialEq)]
struct Paint {
    devices: Devices,
    pattern: Option<Object>,
}

impl Paint {
    fn device(devices: Devices) -> Self {
        Self { devices, pattern: None }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct State {
    fill: Paint,
    stroke: Paint,
    /// The text rendering mode (9.3.6).
    mode: i64,
    font: Option<Object>,
}

impl State {
    fn new(paint: Paint) -> Self {
        Self { fill: paint.clone(), stroke: paint, mode: 0, font: None }
    }
}

/// Content that is still to be examined.
struct Pending {
    stream: ObjectId,
    state: State,
    /// The resources for content without its own.
    resources: Rc<Dictionary>,
}

struct Walk<'w, 'd> {
    doc: &'w Document<'d>,
    /// `None` if the output intent is not known.
    allowed: Option<Devices>,
    place: String,
    pending: Vec<Pending>,
    seen: BTreeMap<ObjectId, Vec<State>>,
    spaces: BTreeMap<ObjectId, Option<Rc<ColorSpace>>>,
    spots: BTreeMap<Name, (ColorSpace, Function)>,
    /// Every message once; `true` if only the standard can decide.
    messages: BTreeSet<(bool, &'static str, String)>,
    found: Vec<(bool, &'static str, String)>,
}

impl Document<'_> {
    pub(crate) fn pdfx_content(
        &self,
        pages: &[PageInfo],
        device: Option<IccColorSpace>,
        push: &mut Push<'_>,
        ask: &mut Push<'_>,
    ) {
        let allowed = device.map(|d| match d {
            IccColorSpace::Gray => GRAY,
            IccColorSpace::Rgb => RGB,
            // Gray is printed with black ink.
            _ => Devices(CMYK.0 | GRAY.0),
        });
        let mut walk = Walk {
            doc: self,
            allowed,
            place: String::new(),
            pending: Vec::new(),
            seen: BTreeMap::new(),
            spaces: BTreeMap::new(),
            spots: BTreeMap::new(),
            messages: BTreeSet::new(),
            found: Vec::new(),
        };
        for (index, page) in pages.iter().enumerate() {
            walk.place = format!("page {}", index + 1);
            walk.page(page);
        }
        for (unsettled, clause, message) in walk.found {
            if unsettled { ask(clause, message) } else { push(clause, message) }
        }
    }
}

impl Walk<'_, '_> {
    fn add(&mut self, unsettled: bool, clause: &'static str, message: String) {
        let entry = (unsettled, clause, message);
        if self.messages.insert(entry.clone()) {
            self.found.push(entry);
        }
    }

    fn report(&mut self, clause: &'static str, message: String) {
        self.add(false, clause, message);
    }

    fn question(&mut self, clause: &'static str, message: String) {
        self.add(true, clause, message);
    }

    fn page(&mut self, page: &PageInfo) {
        let resources = Rc::new(page.resources.clone());
        let state = State::new(Paint::device(self.mapped(GRAY, &resources)));
        self.group(&page.dict, &resources);
        match self.doc.page_content(page) {
            Ok(data) => self.content(&data, &resources, state),
            Err(e) => self.report(CONTENT, format!("{}: the content cannot be read: {}", self.place, e.message)),
        }
        while let Some(next) = self.pending.pop() {
            let states = self.seen.entry(next.stream).or_default();
            if states.contains(&next.state) {
                continue;
            }
            states.push(next.state.clone());
            let Ok(Some(IndirectBody::Stream(stream))) = self.doc.file().get(next.stream) else { continue };
            let own = self.doc.resolved_dictionary(&stream.dict, "Resources").ok().flatten();
            let resources = own.map_or(next.resources, Rc::new);
            self.group(&stream.dict, &resources);
            match self.doc.stream_data(&stream) {
                Ok(data) => self.content(&data, &resources, next.state),
                Err(e) => {
                    self.report(CONTENT, format!("{}: {} cannot be read: {}", self.place, next.stream, e.message));
                }
            }
        }
    }

    /// The blending colour space of a transparency group.
    fn group(&mut self, owner: &Dictionary, resources: &Dictionary) {
        let Ok(Some(group)) = self.doc.resolved_dictionary(owner, "Group") else { return };
        let (Some(space), Some(allowed)) = (group.get("CS"), self.allowed) else { return };
        for name in self.devices(space, resources).without(allowed).names() {
            let message = format!("{}: a transparency group blends in {name}, unlike the output intent", self.place);
            self.question(COLOR, message);
        }
    }

    fn resource(&self, resources: &Dictionary, category: &str, name: &[u8]) -> Option<Object> {
        self.doc.resolved_dictionary(resources, category).ok()??.get_bytes(name).cloned()
    }

    /// What is left of a device colour space after the default colour spaces
    /// are applied (8.6.5.6).
    fn mapped(&self, device: Devices, resources: &Dictionary) -> Devices {
        let (key, name) = match device {
            GRAY => ("DefaultGray", "DeviceGray"),
            RGB => ("DefaultRGB", "DeviceRGB"),
            _ => ("DefaultCMYK", "DeviceCMYK"),
        };
        let default = self.resource(resources, "ColorSpace", key.as_bytes());
        match default.and_then(|o| self.doc.file().resolve(&o).ok()) {
            None | Some(Object::Null) => device,
            Some(Object::Name(n)) if n == *name => device,
            Some(_) => NONE,
        }
    }

    /// The device colour spaces on which a colour space depends.
    fn devices(&mut self, object: &Object, resources: &Dictionary) -> Devices {
        match object.as_name().map(Name::as_bytes) {
            Some(b"DeviceGray" | b"G") => return self.mapped(GRAY, resources),
            Some(b"DeviceRGB" | b"RGB") => return self.mapped(RGB, resources),
            Some(b"DeviceCMYK" | b"CMYK") => return self.mapped(CMYK, resources),
            _ => {}
        }
        let read = || self.doc.color_space(object).ok().map(Rc::new);
        let space = match object.as_reference() {
            Some(id) => self.spaces.entry(id).or_insert_with(read).clone(),
            None => read(),
        };
        // `Document::check` reports spaces that cannot be read.
        let Some(space) = space else { return NONE };
        self.spots(&space);
        let mut space = &*space;
        loop {
            space = match space {
                ColorSpace::DeviceGray => return self.mapped(GRAY, resources),
                ColorSpace::DeviceRgb => return self.mapped(RGB, resources),
                ColorSpace::DeviceCmyk => return self.mapped(CMYK, resources),
                ColorSpace::Indexed { base, .. } => base,
                ColorSpace::Separation { name, .. } if *name == "None" => return NONE,
                ColorSpace::Separation { alternate, .. } => alternate,
                ColorSpace::DeviceN(inks) => &inks.alternate,
                ColorSpace::Pattern(Some(underlying)) => underlying,
                _ => return NONE,
            };
        }
    }

    /// Every spot colour shall always have the same alternate.
    fn spots(&mut self, space: &ColorSpace) {
        let space = match space {
            ColorSpace::Indexed { base: inner, .. } | ColorSpace::Pattern(Some(inner)) => inner,
            other => other,
        };
        let colorants: Vec<&ColorSpace> = match space {
            ColorSpace::DeviceN(inks) => inks.attributes.iter().flat_map(|a| &a.colorants).collect(),
            other => vec![other],
        };
        for colorant in colorants {
            let ColorSpace::Separation { name, alternate, tint } = colorant else { continue };
            if *name == "All" || *name == "None" {
                continue;
            }
            match self.spots.get(name) {
                None => _ = self.spots.insert(name.clone(), ((**alternate).clone(), tint.clone())),
                Some(known) if known.0 == **alternate && known.1 == *tint => {}
                Some(_) => self.report(COLOR, format!("the spot colour {name:?} has different alternate colours")),
            }
        }
    }

    fn use_devices(&mut self, devices: Devices, what: &str) {
        let Some(allowed) = self.allowed else { return };
        for name in devices.without(allowed).names() {
            let message = format!("{}: {what} uses {name}, which does not fit the output intent", self.place);
            self.report(COLOR, message);
        }
    }

    fn paint(&mut self, stroke: bool, state: &State, resources: &Rc<Dictionary>, what: &str) {
        let paint = if stroke { &state.stroke } else { &state.fill };
        self.use_devices(paint.devices, what);
        let Some(pattern) = &paint.pattern else { return };
        let Some(dict) = self.dictionary(pattern) else { return };
        if dict.get_integer("PatternType") == Some(2) {
            if let Some(shading) = dict.get("Shading") {
                self.shading(shading, resources);
            }
            if let Some(parameters) = dict.get("ExtGState").and_then(|o| self.dictionary(o)) {
                self.parameters(&parameters, state, resources);
            }
        } else if let Some(stream) = pattern.as_reference() {
            // Uncoloured patterns are painted with the colour beside their name.
            let is_uncolored = dict.get_integer("PaintType") == Some(2);
            let own = self.doc.resolved_dictionary(&dict, "Resources").ok().flatten().unwrap_or_default();
            let devices = if is_uncolored { paint.devices } else { self.mapped(GRAY, &own) };
            let state = State::new(Paint::device(devices));
            self.pending.push(Pending { stream, state, resources: resources.clone() });
        }
    }

    /// The dictionary of an object or of a stream.
    fn dictionary(&self, object: &Object) -> Option<Dictionary> {
        match object.as_reference() {
            Some(id) => self.doc.file().get_dictionary(id).ok(),
            None => object.as_dictionary().cloned(),
        }
    }

    fn shading(&mut self, shading: &Object, resources: &Dictionary) {
        if let Some(space) = self.dictionary(shading).and_then(|d| d.get("ColorSpace").cloned()) {
            let devices = self.devices(&space, resources);
            self.use_devices(devices, "a shading");
        }
    }

    /// The entries of a graphics state parameter dictionary.
    fn parameters(&mut self, dict: &Dictionary, state: &State, resources: &Rc<Dictionary>) {
        let get =
            |key: &str| dict.get(key).and_then(|o| self.doc.file().resolve(o).ok()).filter(|o| *o != Object::Null);
        let is_default = |o: &Object| o.as_name().is_some_and(|n| *n == "Default");
        let transfer = get("TR").is_some() || get("TR2").is_some_and(|o| !is_default(&o));
        let halftone = get("HT").is_some_and(|o| !is_default(&o));
        let mask = get("SMask").and_then(|o| o.as_dictionary()?.get_reference("G"));
        if transfer {
            self.report(STATES, format!("{}: there shall be no transfer functions", self.place));
        }
        if halftone {
            self.question(STATES, format!("{}: a graphics state sets a halftone", self.place));
        }
        if let Some(stream) = mask {
            self.pending.push(Pending { stream, state: state.clone(), resources: resources.clone() });
        }
    }

    fn image(&mut self, dict: &Dictionary, state: &State, resources: &Rc<Dictionary>) {
        let entry = |long: &str, short: &str| dict.get(long).or_else(|| dict.get(short)).cloned();
        if entry("ImageMask", "IM") == Some(Object::Boolean(true)) {
            return self.paint(false, state, resources, "a stencil mask");
        }
        // JPEG 2000 images can have their own colour space.
        let Some(mut space) = entry("ColorSpace", "CS") else { return };
        if let Some(named) = space.as_name().and_then(|n| self.resource(resources, "ColorSpace", n.as_bytes())) {
            space = named;
        }
        let devices = self.devices(&space, resources);
        self.use_devices(devices, "an image");
    }

    fn text(&mut self, state: &State, resources: &Rc<Dictionary>) {
        let dict = state.font.as_ref().and_then(|o| self.dictionary(o)).unwrap_or_default();
        if dict.get_name("Subtype").is_some_and(|s| *s == "Type3") {
            let own = self.doc.resolved_dictionary(&dict, "Resources").ok().flatten();
            let own = own.map_or_else(|| resources.clone(), Rc::new);
            let glyphs = self.doc.resolved_dictionary(&dict, "CharProcs").ok().flatten().unwrap_or_default();
            for stream in glyphs.iter().filter_map(|(_, o)| o.as_reference()) {
                let state = State { font: None, mode: 0, ..state.clone() };
                self.pending.push(Pending { stream, state, resources: own.clone() });
            }
            return;
        }
        if matches!(state.mode, 0 | 2 | 4 | 6) {
            self.paint(false, state, resources, "text");
        }
        if matches!(state.mode, 1 | 2 | 5 | 6) {
            self.paint(true, state, resources, "text");
        }
        if state.font.is_none() {
            return;
        }
        let reader = FontReader { file: self.doc.file(), dict: &dict };
        let is_composite = dict.get_name("Subtype").is_some_and(|s| *s == "Type0");
        let owner = if is_composite { reader.cid_font().unwrap_or_default() } else { dict.clone() };
        if reader.dictionary(&owner, "FontDescriptor").is_ok_and(|d| is_embedded(&d)) {
            return;
        }
        let name = dict.get_name("BaseFont").map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
        let name = name.unwrap_or_else(|| "without a name".into());
        if state.mode == 3 {
            self.question(FONTS, format!("the font {name}, used for invisible text, is not embedded"));
        } else {
            self.report(FONTS, format!("the font {name} shall be embedded"));
        }
    }

    fn content(&mut self, data: &[u8], resources: &Rc<Dictionary>, mut state: State) {
        let operations = match parse_content(data) {
            Ok(operations) => operations,
            Err(e) => {
                return self.report(CONTENT, format!("{}: the content cannot be read: {}", self.place, e.message));
            }
        };
        let mut stack = Vec::new();
        for operation in &operations {
            let resource = |walk: &Self, category: &str, name: Option<&Object>| {
                walk.resource(resources, category, name?.as_name()?.as_bytes())
            };
            let (first, last) = (operation.operands.first(), operation.operands.last());
            match operation.operator.as_slice() {
                b"q" => stack.push(state.clone()),
                b"Q" => state = stack.pop().unwrap_or(state),
                b"g" => state.fill = Paint::device(self.mapped(GRAY, resources)),
                b"G" => state.stroke = Paint::device(self.mapped(GRAY, resources)),
                b"rg" => state.fill = Paint::device(self.mapped(RGB, resources)),
                b"RG" => state.stroke = Paint::device(self.mapped(RGB, resources)),
                b"k" => state.fill = Paint::device(self.mapped(CMYK, resources)),
                b"K" => state.stroke = Paint::device(self.mapped(CMYK, resources)),
                operator @ (b"cs" | b"CS") => {
                    let Some(space) = resource(self, "ColorSpace", first).or_else(|| first.cloned()) else { continue };
                    let paint = Paint::device(self.devices(&space, resources));
                    *(if operator == b"cs" { &mut state.fill } else { &mut state.stroke }) = paint;
                }
                b"scn" => state.fill.pattern = resource(self, "Pattern", last),
                b"SCN" => state.stroke.pattern = resource(self, "Pattern", last),
                b"Tr" => state.mode = first.and_then(Object::as_integer).unwrap_or(0),
                b"Tf" => state.font = resource(self, "Font", first),
                b"gs" => {
                    let dict = resource(self, "ExtGState", first).and_then(|o| self.dictionary(&o));
                    let Some(dict) = dict else { continue };
                    if let Some(font) = dict.get_array("Font").and_then(|a| a.first()) {
                        state.font = Some(font.clone());
                    }
                    self.parameters(&dict, &state, resources);
                }
                b"f" | b"F" | b"f*" => self.paint(false, &state, resources, "a path"),
                b"S" | b"s" => self.paint(true, &state, resources, "a path"),
                b"B" | b"B*" | b"b" | b"b*" => {
                    self.paint(false, &state, resources, "a path");
                    self.paint(true, &state, resources, "a path");
                }
                b"Tj" | b"'" | b"\"" | b"TJ" => self.text(&state, resources),
                b"sh" => {
                    if let Some(shading) = resource(self, "Shading", first) {
                        self.shading(&shading, resources);
                    }
                }
                b"BI" => self.inline_image(operation, &state, resources),
                b"Do" => {
                    let Some(object) = resource(self, "XObject", first) else { continue };
                    let (Some(stream), Some(dict)) = (object.as_reference(), self.dictionary(&object)) else {
                        continue;
                    };
                    match dict.get_name("Subtype").map(Name::as_bytes) {
                        Some(b"Image") => self.image(&dict, &state, resources),
                        Some(b"Form") => {
                            self.pending.push(Pending { stream, state: state.clone(), resources: resources.clone() });
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn inline_image(&mut self, operation: &Operation, state: &State, resources: &Rc<Dictionary>) {
        let Some(image) = operation.inline_image() else { return };
        let filter = image.dict.get("Filter").or_else(|| image.dict.get("F"));
        let filters = filter.map(|f| f.as_array().unwrap_or(std::slice::from_ref(f))).unwrap_or_default();
        if filters.iter().filter_map(Object::as_name).any(|n| *n == "LZW" || *n == "LZWDecode") {
            self.report(FORBIDDEN, format!("{}: an inline image uses the filter LZWDecode", self.place));
        }
        self.image(&image.dict, state, resources);
    }
}
