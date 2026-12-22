//! What the content of pages uses where it paints: colours, fonts, graphics
//! states and XObjects. Every form XObject, pattern, glyph description and
//! soft mask is examined with the colours that it gets from its surroundings.
//! The rules of PDF/X-4 and PDF/A are implementations of [`Visitor`].

use crate::color::ColorSpace;
use crate::content::{Operation, parse_content};
use crate::function::Function;
use crate::icc::IccColorSpace;
use crate::reader::{Document, PageInfo};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use telchar_filters::{JpxColorSpace, JpxImage};
use telchar_syntax::{Dictionary, IndirectBody, Name, Object, ObjectId};

/// How many different graphics states one stream is examined with, for each
/// font and pattern: pages can have copies of their own of these.
const MAX_STATES: usize = 1000;
/// How much content is examined again with another graphics state, in bytes. A
/// small file can otherwise need years: a form has as many states as there are
/// combinations of the patterns, fonts and modes around it.
const MAX_REPEATED: usize = 1 << 28;
/// What examining a stream costs besides its data, in the same unit.
const STREAM_COST: usize = 1000;

/// A set of device colour spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Devices(u8);

pub(crate) const NONE: Devices = Devices(0);
pub(crate) const GRAY: Devices = Devices(1);
pub(crate) const RGB: Devices = Devices(2);
pub(crate) const CMYK: Devices = Devices(4);

/// What content uses. `place` is the page in all methods.
pub(crate) trait Visitor {
    /// The content of a page begins.
    fn page(&mut self, _number: usize, _page: &PageInfo) {}

    /// Something is painted with device colour spaces that no default colour
    /// space replaces. `blending` is the CIE-based space of the group around.
    fn devices(&mut self, _place: &str, _devices: Devices, _blending: Option<&ColorSpace>, _what: &str) {}

    /// The device colour spaces of a transparency group. `blending` is the
    /// CIE-based space of the group around it.
    fn group(&mut self, _place: &str, _devices: Devices, _blending: Option<&ColorSpace>) {}

    /// A colour space with which something is painted.
    fn space(&mut self, _place: &str, _space: &ColorSpace, _blending: Option<&ColorSpace>) {}

    /// A spot colour that looks different elsewhere.
    fn different_spot(&mut self, _name: &Name) {}

    /// Overprint mode 1 for colours with a CMYK profile.
    fn overprints_profile(&mut self, _place: &str, _what: &str) {}

    /// A graphics state parameter dictionary. All entries are as in the file.
    fn state(&mut self, _place: &str, _dict: &Dictionary) {}

    /// Text that is shown, with its font, rendering mode, and strings.
    fn text(&mut self, _place: &str, _id: Option<ObjectId>, _font: &Dictionary, _mode: i64, _strings: &[Object]) {}

    /// An image XObject, or an inline image.
    fn image(&mut self, _place: &str, _id: Option<ObjectId>, _dict: &Dictionary) {}

    /// A form XObject that is painted.
    fn form(&mut self, _place: &str, _id: ObjectId, _dict: &Dictionary) {}

    /// Something that needs the transparent imaging model.
    fn transparency(&mut self, _place: &str) {}

    /// A colour is chosen, whether something is painted with it or not.
    fn chosen(&mut self, _place: &str, _devices: Devices, _blending: Option<&ColorSpace>) {}

    /// An operator, and how many `q` are open before it.
    fn operation(&mut self, _place: &str, _operation: &Operation, _depth: usize) {}

    /// A name of a resource that is not in the resources that belong to the
    /// content. `is_inherited` if the surroundings define it.
    fn missing_resource(&mut self, _place: &str, _category: &str, _name: &Name, _is_inherited: bool) {}

    /// A stream with content that is not that of a page: a form XObject, a
    /// pattern, or a glyph description.
    fn stream(&mut self, _id: ObjectId) {}

    /// Content that can be read, before its operators.
    fn data(&mut self, _place: &str, _data: &[u8]) {}

    /// Content that cannot be read.
    fn unreadable(&mut self, _place: &str, _what: &str, _message: &str) {}

    /// A colour space cannot be read. [`Document::check`] reports it as well.
    fn unreadable_space(&mut self, _place: &str, _message: &str) {}
}

/// A colour space that is cheap to compare with itself.
#[derive(Debug, Clone)]
struct Shared(Rc<ColorSpace>);

impl PartialEq for Shared {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Devices {
    pub(crate) fn and(self, other: Devices) -> Devices {
        Devices(self.0 | other.0)
    }

    pub(crate) fn without(self, other: Devices) -> Devices {
        Devices(self.0 & !other.0)
    }

    pub(crate) fn names(self) -> impl Iterator<Item = &'static str> {
        let all = [(GRAY, "DeviceGray"), (RGB, "DeviceRGB"), (CMYK, "DeviceCMYK")];
        all.into_iter().filter(move |(d, _)| self.0 & d.0 != 0).map(|(_, name)| name)
    }
}

/// The colour for filling or for stroking.
#[derive(Debug, Clone, PartialEq)]
struct Paint {
    devices: Devices,
    pattern: Option<Object>,
    space: Option<Shared>,
}

impl Paint {
    fn device(devices: Devices) -> Self {
        Self { devices, pattern: None, space: None }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct State {
    fill: Paint,
    stroke: Paint,
    /// The text rendering mode (9.3.6).
    mode: i64,
    font: Option<Object>,
    /// `op`, `OP` and `OPM` (11.7.4).
    overprint: [bool; 2],
    overprint_mode: i64,
    /// The CIE-based space in which the group around blends.
    blending: Option<Shared>,
}

impl State {
    fn blending(&self) -> Option<&ColorSpace> {
        self.blending.as_ref().map(|s| &*s.0)
    }

    /// The font and the patterns.
    fn references(&self) -> [Option<ObjectId>; 3] {
        [&self.font, &self.fill.pattern, &self.stroke.pattern].map(|o| o.as_ref().and_then(Object::as_reference))
    }

    fn new(paint: Paint) -> Self {
        Self {
            fill: paint.clone(),
            stroke: paint,
            mode: 0,
            font: None,
            overprint: [false; 2],
            overprint_mode: 0,
            blending: None,
        }
    }
}

/// Content that is still to be examined.
struct Pending {
    stream: ObjectId,
    state: State,
    /// The resources of the font to which a glyph description belongs.
    font_resources: Option<Rc<Dictionary>>,
    /// The resources for content without its own.
    resources: Rc<Dictionary>,
}

/// The resources of content, and those around it.
struct Scope {
    own: Option<Rc<Dictionary>>,
    around: Rc<Dictionary>,
}

impl Scope {
    /// The resources that apply.
    fn resources(&self) -> &Rc<Dictionary> {
        self.own.as_ref().unwrap_or(&self.around)
    }
}

struct Walk<'w, 'd> {
    doc: &'w Document<'d>,
    visitor: &'w mut dyn Visitor,
    place: String,
    pending: Vec<Pending>,
    /// The states in which streams were examined, by [`State::references`].
    seen: BTreeMap<(ObjectId, [Option<ObjectId>; 3]), Vec<State>>,
    examined: BTreeSet<ObjectId>,
    /// The states in which text with a Type 3 font was shown. Their glyph
    /// descriptions were examined.
    shown: Vec<State>,
    /// What is left of [`MAX_REPEATED`].
    budget: usize,
    /// Streams of which not all states are examined.
    skipped: BTreeSet<ObjectId>,
    fonts: BTreeMap<ObjectId, Rc<Dictionary>>,
    spaces: BTreeMap<ObjectId, Option<Rc<ColorSpace>>>,
    spots: BTreeMap<Name, (ColorSpace, Function)>,
}

impl Document<'_> {
    /// Examines the content of pages, and, if wanted, the appearance streams
    /// of their annotations.
    pub(crate) fn visit_content(&self, pages: &[PageInfo], with_annotations: bool, visitor: &mut dyn Visitor) {
        let mut walk = Walk {
            doc: self,
            visitor,
            place: String::new(),
            pending: Vec::new(),
            seen: BTreeMap::new(),
            examined: BTreeSet::new(),
            shown: Vec::new(),
            budget: MAX_REPEATED,
            skipped: BTreeSet::new(),
            fonts: BTreeMap::new(),
            spaces: BTreeMap::new(),
            spots: BTreeMap::new(),
        };
        for (index, page) in pages.iter().enumerate() {
            walk.place = format!("page {}", index + 1);
            walk.visitor.page(index + 1, page);
            walk.page(page);
            if with_annotations {
                walk.annotations(page);
            }
        }
    }
}

/// The device colour space that stands for a CIE-based one.
pub(crate) fn profile_devices(space: &ColorSpace) -> Devices {
    match space {
        ColorSpace::IccBased(profile) => match profile.color_space() {
            IccColorSpace::Gray => GRAY,
            IccColorSpace::Rgb => RGB,
            IccColorSpace::Cmyk => CMYK,
            IccColorSpace::Lab => NONE,
        },
        ColorSpace::CalRgb { .. } => RGB,
        ColorSpace::CalGray { .. } => GRAY,
        _ => NONE,
    }
}

impl Walk<'_, '_> {
    fn page(&mut self, page: &PageInfo) {
        let resources = Rc::new(page.resources.clone());
        let mut state = State::new(Paint::device(self.mapped(GRAY, &resources)));
        self.group(&page.dict, &resources, &mut state);
        match self.doc.page_content(page) {
            Ok(data) => {
                // Inherited ones are not those of the page itself.
                let own = page.dict.contains_key("Resources").then(|| resources.clone());
                self.content(&data, &Scope { own, around: resources }, state);
            }
            Err(e) => self.visitor.unreadable(&self.place, "the content", &e.message),
        }
        self.finish();
    }

    /// The appearance streams are painted like forms.
    fn annotations(&mut self, page: &PageInfo) {
        let resources = Rc::new(page.resources.clone());
        let annotations = page.dict.get("Annots").and_then(|o| self.doc.file().resolve(o).ok());
        for annotation in annotations.iter().filter_map(Object::as_array).flatten() {
            let Ok(Object::Dictionary(dict)) = self.doc.file().resolve(annotation) else { continue };
            for stream in self.doc.appearance_streams(&dict) {
                let state = State::new(Paint::device(self.mapped(GRAY, &resources)));
                if let Ok(Some(IndirectBody::Stream(form))) = self.doc.file().get(stream) {
                    self.visitor.form(&self.place, stream, &form.dict);
                }
                self.pending.push(Pending { stream, state, font_resources: None, resources: resources.clone() });
            }
        }
        self.finish();
    }

    fn finish(&mut self) {
        while let Some(mut next) = self.pending.pop() {
            let states = self.seen.entry((next.stream, next.state.references())).or_default();
            if states.contains(&next.state) {
                continue;
            }
            let is_repeated = !self.examined.insert(next.stream);
            if is_repeated && (states.len() >= MAX_STATES || self.budget == 0) {
                if self.skipped.insert(next.stream) {
                    let what = "it is used in too many different graphics states";
                    self.visitor.unreadable(&self.place, &next.stream.to_string(), what);
                }
                continue;
            }
            states.push(next.state.clone());
            self.visitor.stream(next.stream);
            let Ok(Some(IndirectBody::Stream(stream))) = self.doc.file().get(next.stream) else { continue };
            if is_repeated {
                self.budget = self.budget.saturating_sub(stream.data.len() + STREAM_COST);
            }
            let own = self.doc.resolved_dictionary(&stream.dict, "Resources").ok().flatten();
            let scope = Scope { own: own.map(Rc::new).or(next.font_resources), around: next.resources };
            self.group(&stream.dict, scope.resources(), &mut next.state);
            match self.doc.stream_data(&stream) {
                Ok(data) => self.content(&data, &scope, next.state),
                Err(e) => self.visitor.unreadable(&self.place, &next.stream.to_string(), &e.message),
            }
        }
    }

    /// The blending colour space of a transparency group.
    fn group(&mut self, owner: &Dictionary, resources: &Dictionary, state: &mut State) {
        let Ok(Some(group)) = self.doc.resolved_dictionary(owner, "Group") else { return };
        self.visitor.transparency(&self.place);
        let Some(space) = group.get("CS") else { return };
        let (devices, read) = self.devices(space, resources);
        self.visitor.group(&self.place, devices, state.blending());
        if let Some(read) = read {
            self.visitor.space(&self.place, &read, None);
            state.blending = Some(Shared(read));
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

    /// The device colour spaces on which a colour space depends, and the
    /// space if it is not a device one.
    fn devices(&mut self, object: &Object, resources: &Dictionary) -> (Devices, Option<Rc<ColorSpace>>) {
        match object.as_name().map(Name::as_bytes) {
            Some(b"DeviceGray" | b"G") => return (self.mapped(GRAY, resources), None),
            Some(b"DeviceRGB" | b"RGB") => return (self.mapped(RGB, resources), None),
            Some(b"DeviceCMYK" | b"CMYK") => return (self.mapped(CMYK, resources), None),
            _ => {}
        }
        let (doc, visitor, place) = (self.doc, &mut *self.visitor, &self.place);
        let mut read = || match doc.color_space(object) {
            Ok(space) => Some(Rc::new(space)),
            Err(e) => {
                visitor.unreadable_space(place, &e.message);
                None
            }
        };
        let space = match object.as_reference() {
            Some(id) => self.spaces.entry(id).or_insert_with(read).clone(),
            None => read(),
        };
        let Some(space) = space else { return (NONE, None) };
        self.spots(&space);
        let devices = self.underlying(&space, resources);
        (devices, Some(space))
    }

    fn underlying(&self, space: &ColorSpace, resources: &Dictionary) -> Devices {
        let mut space = space;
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
                Some(_) => self.visitor.different_spot(name),
            }
        }
    }

    fn paint(&mut self, stroke: bool, state: &State, scope: &Scope, what: &str) {
        let paint = if stroke { &state.stroke } else { &state.fill };
        self.visitor.devices(&self.place, paint.devices, state.blending(), what);
        if let Some(Shared(space)) = &paint.space {
            self.visitor.space(&self.place, space, state.blending());
            let is_cmyk = matches!(&**space, ColorSpace::IccBased(p) if p.color_space() == IccColorSpace::Cmyk);
            if is_cmyk && state.overprint[usize::from(stroke)] && state.overprint_mode == 1 {
                self.visitor.overprints_profile(&self.place, what);
            }
        }
        let Some(pattern) = &paint.pattern else { return };
        let Some(dict) = self.dictionary(pattern) else { return };
        if dict.get_integer("PatternType") == Some(2) {
            if let Some(shading) = dict.get("Shading") {
                self.shading(shading, state, scope.resources());
            }
            if let Some(parameters) = dict.get("ExtGState").and_then(|o| self.dictionary(o)) {
                self.parameters(&parameters, state, scope.resources());
            }
        } else if let Some(stream) = pattern.as_reference() {
            // Uncoloured patterns are painted with the colour beside their name.
            let is_uncolored = dict.get_integer("PaintType") == Some(2);
            let own = self.doc.resolved_dictionary(&dict, "Resources").ok().flatten().unwrap_or_default();
            let devices = if is_uncolored { paint.devices } else { self.mapped(GRAY, &own) };
            let state = State { blending: state.blending.clone(), ..State::new(Paint::device(devices)) };
            self.pending.push(Pending { stream, state, font_resources: None, resources: scope.resources().clone() });
        }
    }

    /// The dictionary of an object or of a stream.
    fn dictionary(&self, object: &Object) -> Option<Dictionary> {
        match object.as_reference() {
            Some(id) => self.doc.file().get_dictionary(id).ok(),
            None => object.as_dictionary().cloned(),
        }
    }

    fn shading(&mut self, shading: &Object, state: &State, resources: &Dictionary) {
        if let Some(space) = self.dictionary(shading).and_then(|d| d.get("ColorSpace").cloned()) {
            let (devices, space) = self.devices(&space, resources);
            self.visitor.devices(&self.place, devices, state.blending(), "a shading");
            if let Some(space) = space {
                self.visitor.space(&self.place, &space, state.blending());
            }
        }
    }

    /// The entries of a graphics state parameter dictionary.
    fn parameters(&mut self, dict: &Dictionary, state: &State, resources: &Rc<Dictionary>) {
        self.visitor.state(&self.place, dict);
        let get = |key: &str| dict.get(key).and_then(|o| self.doc.file().resolve(o).ok());
        let mask = get("SMask").filter(|o| o.as_dictionary().is_some());
        let is_opaque = |key: &str| get(key).and_then(|o| o.as_number()).is_none_or(|v| v >= 1.0);
        let first = |o: Object| o.as_array().and_then(|a| a.first().cloned()).unwrap_or(o);
        let is_normal =
            get("BM").map(first).is_none_or(|o| o.as_name().is_some_and(|n| *n == "Normal" || *n == "Compatible"));
        if mask.is_some() || !is_normal || !is_opaque("ca") || !is_opaque("CA") {
            self.visitor.transparency(&self.place);
        }
        if let Some(stream) = mask.and_then(|o| o.as_dictionary()?.get_reference("G")) {
            self.pending.push(Pending {
                stream,
                state: state.clone(),
                font_resources: None,
                resources: resources.clone(),
            });
        }
    }

    fn image(&mut self, id: Option<ObjectId>, dict: &Dictionary, state: &State, scope: &Scope) {
        self.visitor.image(&self.place, id, dict);
        let entry = |long: &str, short: &str| dict.get(long).or_else(|| dict.get(short)).cloned();
        if dict.get("SMask").and_then(Object::as_reference).is_some() || dict.get_integer("SMaskInData") > Some(0) {
            self.visitor.transparency(&self.place);
        }
        if entry("ImageMask", "IM") == Some(Object::Boolean(true)) {
            return self.paint(false, state, scope, "a stencil mask");
        }
        let Some(mut space) = entry("ColorSpace", "CS") else {
            // JPEG 2000 images can have their own colour space.
            if id.is_some_and(|id| self.is_cmyk_jpeg2000(id)) {
                let devices = self.mapped(CMYK, scope.resources());
                self.visitor.devices(&self.place, devices, state.blending(), "an image");
            }
            return;
        };
        if let Some(named) = space.as_name().and_then(|n| self.resource(scope.resources(), "ColorSpace", n.as_bytes()))
        {
            space = named;
        }
        let (devices, space) = self.devices(&space, scope.resources());
        self.visitor.devices(&self.place, devices, state.blending(), "an image");
        if let Some(space) = space {
            self.visitor.space(&self.place, &space, state.blending());
        }
    }

    /// Whether JPEG 2000 data are for CMYK without a profile. The other colour
    /// spaces with a number do not depend on a device.
    fn is_cmyk_jpeg2000(&self, id: ObjectId) -> bool {
        let Ok(Some(IndirectBody::Stream(stream))) = self.doc.file().get(id) else { return false };
        let Ok(Some(data)) = self.doc.jpeg2000_data(&stream) else { return false };
        let image = JpxImage::read(&data);
        image.is_ok_and(|image| image.color_spaces.first() == Some(&JpxColorSpace::Enumerated(12)))
    }

    fn text(&mut self, strings: &[Object], state: &State, scope: &Scope) {
        let dict = match state.font.as_ref().and_then(Object::as_reference) {
            // Read once, as text is shown with few fonts, but very often.
            Some(id) => match self.fonts.get(&id) {
                Some(known) => known.clone(),
                None => {
                    let dict = Rc::new(self.doc.file().get_dictionary(id).unwrap_or_default());
                    self.fonts.insert(id, dict.clone());
                    dict
                }
            },
            None => Rc::new(state.font.as_ref().and_then(Object::as_dictionary).cloned().unwrap_or_default()),
        };
        if let Some(font) = &state.font {
            self.visitor.text(&self.place, font.as_reference(), &dict, state.mode, strings);
        }
        if dict.get_name("Subtype").is_some_and(|s| *s == "Type3") {
            if self.shown.contains(state) {
                return;
            }
            if self.shown.len() < MAX_STATES {
                self.shown.push(state.clone());
            }
            let own = self.doc.resolved_dictionary(&dict, "Resources").ok().flatten();
            let own = own.map(Rc::new);
            let glyphs = self.doc.resolved_dictionary(&dict, "CharProcs").ok().flatten().unwrap_or_default();
            for stream in glyphs.iter().filter_map(|(_, o)| o.as_reference()) {
                let state = State { font: None, mode: 0, ..state.clone() };
                let resources = scope.resources().clone();
                self.pending.push(Pending { stream, state, font_resources: own.clone(), resources });
            }
            return;
        }
        if matches!(state.mode, 0 | 2 | 4 | 6) {
            self.paint(false, state, scope, "text");
        }
        if matches!(state.mode, 1 | 2 | 5 | 6) {
            self.paint(true, state, scope, "text");
        }
    }

    /// A resource of the content, and a message if it is not in its own
    /// resources.
    fn named(&mut self, scope: &Scope, category: &str, name: Option<&Object>) -> Option<Object> {
        let name = name?.as_name()?;
        let find = |resources: &Dictionary| self.resource(resources, category, name.as_bytes());
        let found = scope.own.as_ref().and_then(|own| find(own));
        if found.is_some() {
            return found;
        }
        let around = find(&scope.around);
        self.visitor.missing_resource(&self.place, category, name, around.is_some());
        // Content with resources of its own does not see those around it.
        around.filter(|_| scope.own.is_none())
    }

    /// A colour space by its name in an operand.
    fn named_space(&mut self, scope: &Scope, operand: Option<&Object>) -> Option<Object> {
        let name = operand?.as_name()?;
        match name.as_bytes() {
            b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern" | b"G" | b"RGB" | b"CMYK" => operand.cloned(),
            _ => self.named(scope, "ColorSpace", operand),
        }
    }

    fn content(&mut self, data: &[u8], scope: &Scope, mut state: State) {
        let operations = match parse_content(data) {
            Ok(operations) => operations,
            Err(e) => return self.visitor.unreadable(&self.place, "the content", &e.message),
        };
        self.visitor.data(&self.place, data);
        let resources = scope.resources();
        let mut stack = Vec::new();
        for operation in &operations {
            let (first, last) = (operation.operands.first(), operation.operands.last());
            self.visitor.operation(&self.place, operation, stack.len());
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
                    let Some(space) = self.named_space(scope, first) else { continue };
                    let (devices, space) = self.devices(&space, resources);
                    let paint = Paint { devices, pattern: None, space: space.map(Shared) };
                    *(if operator == b"cs" { &mut state.fill } else { &mut state.stroke }) = paint;
                    self.visitor.chosen(&self.place, devices, state.blending());
                }
                b"scn" if last.and_then(Object::as_name).is_some() => {
                    state.fill.pattern = self.named(scope, "Pattern", last);
                }
                b"SCN" if last.and_then(Object::as_name).is_some() => {
                    state.stroke.pattern = self.named(scope, "Pattern", last);
                }
                b"scn" | b"sc" => state.fill.pattern = None,
                b"SCN" | b"SC" => state.stroke.pattern = None,
                b"Tr" => state.mode = first.and_then(Object::as_integer).unwrap_or(0),
                b"Tf" => state.font = self.named(scope, "Font", first),
                b"gs" => {
                    let dict = self.named(scope, "ExtGState", first).and_then(|o| self.dictionary(&o));
                    let Some(dict) = dict else { continue };
                    if let Some(font) = dict.get_array("Font").and_then(|a| a.first()) {
                        state.font = Some(font.clone());
                    }
                    let get = |key: &str| dict.get(key).and_then(|o| self.doc.file().resolve(o).ok());
                    let flag = |key: &str| get(key).map(|o| o == Object::Boolean(true));
                    if let Some(stroke) = flag("OP") {
                        // `OP` is for both unless there is `op` (Table 57).
                        state.overprint = [flag("op").unwrap_or(stroke), stroke];
                    } else if let Some(fill) = flag("op") {
                        state.overprint[0] = fill;
                    }
                    if let Some(mode) = get("OPM").and_then(|o| o.as_integer()) {
                        state.overprint_mode = mode;
                    }
                    self.parameters(&dict, &state, resources);
                }
                b"f" | b"F" | b"f*" => self.paint(false, &state, scope, "a path"),
                b"S" | b"s" => self.paint(true, &state, scope, "a path"),
                b"B" | b"B*" | b"b" | b"b*" => {
                    self.paint(false, &state, scope, "a path");
                    self.paint(true, &state, scope, "a path");
                }
                b"Tj" | b"'" | b"\"" | b"TJ" => {
                    let strings = last.map(std::slice::from_ref).unwrap_or_default();
                    let strings = strings.first().and_then(Object::as_array).unwrap_or(strings);
                    self.text(strings, &state, scope);
                }
                b"sh" => {
                    if let Some(shading) = self.named(scope, "Shading", first) {
                        self.shading(&shading, &state, resources);
                    }
                }
                b"BDC" | b"DP" if last.and_then(Object::as_name).is_some() => {
                    self.named(scope, "Properties", last);
                }
                b"BI" => {
                    if let Some(image) = operation.inline_image() {
                        self.image(None, &image.dict, &state, scope);
                    }
                }
                b"Do" => {
                    let Some(object) = self.named(scope, "XObject", first) else { continue };
                    let (Some(stream), Some(dict)) = (object.as_reference(), self.dictionary(&object)) else {
                        continue;
                    };
                    match dict.get_name("Subtype").map(Name::as_bytes) {
                        Some(b"Image") => self.image(Some(stream), &dict, &state, scope),
                        Some(b"Form") => {
                            self.visitor.form(&self.place, stream, &dict);
                            let resources = resources.clone();
                            self.pending.push(Pending {
                                stream,
                                state: state.clone(),
                                font_resources: None,
                                resources,
                            });
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            if let b"g" | b"rg" | b"k" = operation.operator.as_slice() {
                self.visitor.chosen(&self.place, state.fill.devices, state.blending());
            } else if let b"G" | b"RG" | b"K" = operation.operator.as_slice() {
                self.visitor.chosen(&self.place, state.stroke.devices, state.blending());
            }
        }
    }
}
